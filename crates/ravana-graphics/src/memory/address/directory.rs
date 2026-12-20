//! The address map's directory, in memory the card reads and the
//! processor writes, with the processor's own copy, read with no lock.
//!
//! The card's buffer holds an entry of eight bytes for each page, then a
//! slot of [`SPLIT_BYTES`] for each split value, the first split value's
//! first: its 16 entries of eight bytes, entry 0 naming nothing, then a
//! nibble for each 16-byte sub-page of its page, sub-page `s` at bits `4 *
//! (s % 8)` of the dword `s / 8` past the entries, naming the entry its
//! bytes read through. The processor keeps each page's entry, and for
//! each slot its entries and the runs of sub-pages that name one entry,
//! whether a sub-page holds bytes of two pieces, which reads one of them
//! wrongly, and so is never exact.

use std::sync::atomic::{AtomicU64, Ordering};

use super::{READ_ONLY, both_halves, halves, store_entry, zeroed};
use crate::host::Host;
use crate::memory::factory::{self, Buffer, Kind};

/// The bytes of a sub-page of a split page.
pub const SUB_PAGE: u64 = 16;

/// The sub-pages of a page.
pub(super) const SUB_PAGES: u64 = super::PAGE / SUB_PAGE;

/// The entries of a split slot, entry 0 naming nothing.
pub(super) const SLOT_COPIES: usize = 16;

/// The bytes of a split slot on the card: its entries, then a nibble for
/// each sub-page.
pub const SPLIT_BYTES: u64 = SLOT_COPIES as u64 * 8 + SUB_PAGES / 2;

/// The eight-byte words of a split slot on the card.
const SLOT_WORDS: usize = (SPLIT_BYTES / 8) as usize;

/// The runs of sub-pages a split slot keeps at most.
pub(super) const MOST_RUNS: usize = 64;

/// A run of sub-pages of a split page naming one entry of its slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Run {
    /// The first sub-page.
    pub(super) first: u16,
    /// The last sub-page.
    pub(super) last: u16,
    /// The entry its bytes read through, 0 for none.
    pub(super) index: u8,
    /// Whether its sub-pages hold bytes of two pieces.
    pub(super) mixed: bool,
}

impl Run {
    /// It as one word.
    const fn packed(self) -> u64 {
        self.first as u64
            | (self.last as u64) << 16
            | (self.index as u64) << 32
            | (self.mixed as u64) << 40
    }

    /// The run `word` packs.
    const fn unpacked(word: u64) -> Self {
        Self {
            first: (word & 0xFFFF) as u16,
            last: (word >> 16 & 0xFFFF) as u16,
            index: (word >> 32 & 0xFF) as u8,
            mixed: word >> 40 & 1 == 1,
        }
    }
}

/// A split page's slot as written: each entry's value, with its guard,
/// and the page's offset in what the value shows, entry 0 naming nothing;
/// and the runs of its sub-pages, in order, covering the page.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Spec {
    /// The entries, at most [`SLOT_COPIES`], the first `(0, 0)`.
    pub(super) copies: Vec<(u32, u32)>,
    /// The runs, at most [`MOST_RUNS`].
    pub(super) runs: Vec<Run>,
}

/// The card's words of the slot `spec` describes: its entries, then its
/// sub-pages' nibbles.
pub(super) fn slot_words(spec: &Spec) -> Vec<u64> {
    let mut words = vec![0; SLOT_WORDS];
    for (word, &(value, offset)) in words.iter_mut().zip(&spec.copies) {
        *word = both_halves(value, offset);
    }
    for run in &spec.runs {
        for sub in run.first..=run.last {
            let at = SLOT_COPIES + usize::from(sub / 16);
            let shift = u32::from(sub % 16) * 4;
            if let Some(word) = words.get_mut(at) {
                *word |= u64::from(run.index & 0xF) << shift;
            }
        }
    }
    words
}

/// A split slot as the processor keeps it.
#[derive(Debug)]
pub(super) struct Slot {
    /// Its entries.
    copies: [AtomicU64; SLOT_COPIES],
    /// Its runs, packed.
    runs: [AtomicU64; MOST_RUNS],
    /// How many runs it holds.
    count: AtomicU64,
}

impl Slot {
    /// Empty.
    const fn new() -> Self {
        Self {
            copies: [const { AtomicU64::new(0) }; SLOT_COPIES],
            runs: [const { AtomicU64::new(0) }; MOST_RUNS],
            count: AtomicU64::new(0),
        }
    }

    /// Takes `spec` in; no reader reaches it meanwhile, as no entry names
    /// it until it is written. Past [`MOST_RUNS`] runs, the last kept
    /// reaches the page's end and counts as mixed, so no range there is
    /// exact; the card's nibbles keep every run.
    fn hold(&self, spec: &Spec) {
        for (index, word) in self.copies.iter().enumerate() {
            let (value, offset) = spec.copies.get(index).copied().unwrap_or((0, 0));
            word.store(both_halves(value, offset), Ordering::Relaxed);
        }
        for (word, run) in self.runs.iter().zip(&spec.runs) {
            word.store(run.packed(), Ordering::Relaxed);
        }
        let count = spec.runs.len().min(MOST_RUNS);
        if spec.runs.len() > MOST_RUNS
            && let (Some(word), Some(&run)) = (self.runs.last(), spec.runs.get(MOST_RUNS - 1))
        {
            let tail = Run {
                last: u16::try_from(SUB_PAGES - 1).unwrap_or(u16::MAX),
                mixed: true,
                ..run
            };
            word.store(tail.packed(), Ordering::Relaxed);
        }
        self.count
            .store(u64::try_from(count).unwrap_or(0), Ordering::Release);
    }

    /// The value, with its guard, every byte of sub-pages `first` to `last`
    /// reads through: one run holds them all, none of its sub-pages mixed,
    /// naming an entry with a value; none otherwise.
    pub(super) fn holding(&self, first: u64, last: u64) -> Option<u32> {
        let count = usize::try_from(self.count.load(Ordering::Acquire))
            .unwrap_or(0)
            .min(MOST_RUNS);
        let runs = &self.runs[..count];
        let after = runs.partition_point(|word| {
            u64::from(Run::unpacked(word.load(Ordering::Relaxed)).first) <= first
        });
        let run = Run::unpacked(runs.get(after.checked_sub(1)?)?.load(Ordering::Relaxed));
        if u64::from(run.last) < last || run.mixed || run.index == 0 {
            return None;
        }
        let entry = self.copies.get(usize::from(run.index))?;
        let (value, _) = halves(entry.load(Ordering::Relaxed));
        (value & !READ_ONLY != 0).then_some(value)
    }

    /// Its entries' values, with their guards, the first entry's left out.
    #[cfg(test)]
    pub(super) fn values(&self) -> Vec<u32> {
        self.copies
            .iter()
            .skip(1)
            .map(|word| halves(word.load(Ordering::Relaxed)).0)
            .filter(|&value| value & !READ_ONLY != 0)
            .collect()
    }
}

/// The directory: the card's buffer, when there is one, and the
/// processor's copy of its pages' entries and its split slots.
#[derive(Debug)]
pub(super) struct Directory {
    /// The card's buffer; none in the tests that keep the processor's side
    /// alone.
    card: Option<Buffer>,
    /// Whether the card's buffer lies in the card's own memory.
    on_card: bool,
    /// Each page's entry.
    pages: Box<[AtomicU64]>,
    /// Each split slot.
    slots: Box<[Slot]>,
}

impl Directory {
    /// The processor's side alone, of `pages` pages and `slots` split
    /// slots, every entry empty.
    pub(super) fn bare(pages: u64, slots: u32) -> Self {
        Self {
            card: None,
            on_card: false,
            pages: (0..pages).map(|_| AtomicU64::new(0)).collect(),
            slots: (0..slots).map(|_| Slot::new()).collect(),
        }
    }

    /// A directory on `host` of `pages` pages and `slots` split slots,
    /// zeroed: the card's buffer in the card's memory the processor maps
    /// when `on_card` and the card has it, else in upload memory; none
    /// when the host gives no memory.
    pub(super) fn make(host: &Host, on_card: bool, pages: u64, slots: u32) -> Option<Self> {
        let bytes = pages * 8 + u64::from(slots) * SPLIT_BYTES;
        let carded = (on_card && host.card_mapped())
            .then(|| factory::make(host, Kind::CardMapped, bytes))
            .flatten()
            .filter(|buffer| buffer.cpu != 0);
        let on_card = carded.is_some();
        let card = match carded {
            Some(buffer) => buffer,
            None => factory::make(host, Kind::Upload, bytes).filter(|buffer| buffer.cpu != 0)?,
        };
        zeroed(&card);
        crate::removal::name(&card.resource, || {
            format!("the directory of title memory by address, {bytes} bytes")
        });
        Some(Self {
            card: Some(card),
            on_card,
            ..Self::bare(pages, slots)
        })
    }

    /// The pages it holds an entry for.
    pub(super) fn pages(&self) -> u64 {
        u64::try_from(self.pages.len()).unwrap_or(0)
    }

    /// Whether the card's buffer lies in the card's own memory.
    pub(super) const fn on_card(&self) -> bool {
        self.on_card
    }

    /// The card's address of the card's buffer; 0 without one.
    pub(super) fn gpu(&self) -> u64 {
        self.card.as_ref().map_or(0, |card| card.gpu)
    }

    /// The card's buffer, for the tests that copy it back.
    #[cfg(test)]
    pub(crate) const fn card(&self) -> Option<&Buffer> {
        self.card.as_ref()
    }

    /// Page `page`'s eight bytes; 0 past the directory.
    pub(super) fn entry(&self, page: u64) -> u64 {
        usize::try_from(page)
            .ok()
            .and_then(|index| self.pages.get(index))
            .map_or(0, |entry| entry.load(Ordering::Acquire))
    }

    /// Split slot `index`.
    pub(super) fn slot(&self, index: u32) -> Option<&Slot> {
        self.slots.get(usize::try_from(index).ok()?)
    }

    /// Writes page `page`'s entry, `value` and `offset`, where the card
    /// reads it as one eight-byte store and in the processor's copy;
    /// nothing past the directory.
    pub(super) fn write(&self, page: u64, value: u32, offset: u32) {
        let Some(index) = usize::try_from(page).ok().filter(|_| page < self.pages()) else {
            return;
        };
        if let Some(card) = &self.card {
            unsafe { store_entry(card.cpu + index * 8, value, offset) };
        }
        if let Some(entry) = self.pages.get(index) {
            entry.store(both_halves(value, offset), Ordering::Release);
        }
    }

    /// Writes split slot `index` as `spec` says, where the card reads it
    /// and in the processor's copy; nothing past the slots.
    pub(super) fn write_slot(&self, index: u32, spec: &Spec) {
        let Some(slot) = self.slot(index) else {
            return;
        };
        if let Some(card) = &self.card {
            let start = self.pages() * 8 + u64::from(index) * SPLIT_BYTES;
            let Ok(start) = usize::try_from(start) else {
                return;
            };
            for (place, word) in slot_words(spec).into_iter().enumerate() {
                let at = card.cpu + start + place * 8;
                unsafe { std::ptr::with_exposed_provenance_mut::<u64>(at).write_volatile(word) };
            }
        }
        slot.hold(spec);
    }
}
