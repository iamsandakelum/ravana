//! The view table's entries and patterns as decoding reads them, with no
//! lock: decoding a record is asked dozens of times a bind, by every
//! thread recording lists, and the table's lock was the line they all met
//! on. Each entry is kept here again in words, written under the table's
//! lock alone by whoever changes it, with a count odd while it is written,
//! so a reader that finds the count moved or odd reads again; a pattern,
//! never changed once numbered, is written whole before it is marked set.
//! Pages of them are made as the table grows to them; an entry or pattern
//! past the last page, or one read while written too often in a row, is
//! read under the table's lock instead.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering, fence};

use crate::descriptor::view::TitleView;

/// The words a view takes: its kind, then its fields.
pub(super) const VIEW_WORDS: usize = 32;

/// A pattern's words: whether unordered, the resource's 14 words, the
/// view's 16.
const PATTERN_WORDS: usize = 31;

/// Entries or patterns a page holds.
const PAGE: usize = 4096;

/// Pages there can be, for entries and patterns alike.
const PAGES: usize = 1024;

/// Reads of an entry while it was written before the lock is taken.
const TRIES: usize = 4;

/// The kinds of view, as their first word says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
enum Kind {
    /// A constant view.
    Constant = 1,
    /// A shader-resource view of a resource object.
    Resource = 2,
    /// An unordered-access view of a resource object.
    Unordered = 3,
    /// A sampler in the PC's description.
    PcSampler = 4,
    /// A sampler in the console's description.
    ConsoleSampler = 5,
    /// A view of placed memory.
    Placed = 6,
}

/// The low and high words of `value`.
fn halves(value: u64) -> [u32; 2] {
    [
        u32::try_from(value & u64::from(u32::MAX)).unwrap_or(0),
        u32::try_from(value >> 32).unwrap_or(0),
    ]
}

/// The value of the low and high words `low`, `high`.
fn joined(low: u32, high: u32) -> u64 {
    u64::from(high) << 32 | u64::from(low)
}

/// `view` in words.
pub(super) fn to_words(view: &TitleView) -> [u32; VIEW_WORDS] {
    let mut words = [0; VIEW_WORDS];
    let mut put = |at: usize, values: &[u32]| words[at..at + values.len()].copy_from_slice(values);
    match *view {
        TitleView::Constant { address, size } => {
            put(0, &[Kind::Constant as u32]);
            put(1, &halves(address));
            put(3, &[size]);
        }
        TitleView::Resource {
            resource,
            description,
        } => {
            put(0, &[Kind::Resource as u32]);
            put(1, &halves(u64::try_from(resource).unwrap_or(0)));
            put(3, &[u32::from(description.is_some())]);
            put(4, &description.unwrap_or_default());
        }
        TitleView::Unordered {
            resource,
            counter,
            description,
        } => {
            put(0, &[Kind::Unordered as u32]);
            put(1, &halves(u64::try_from(resource).unwrap_or(0)));
            put(3, &halves(u64::try_from(counter).unwrap_or(0)));
            put(5, &[u32::from(description.is_some())]);
            put(6, &description.unwrap_or_default());
        }
        TitleView::PcSampler(sampler) => {
            put(0, &[Kind::PcSampler as u32]);
            put(1, &sampler);
        }
        TitleView::ConsoleSampler(sampler) => {
            put(0, &[Kind::ConsoleSampler as u32]);
            put(1, &sampler);
        }
        TitleView::Placed {
            unordered,
            resource,
            view,
        } => {
            put(0, &[Kind::Placed as u32, u32::from(unordered)]);
            put(2, &resource);
            put(16, &view);
        }
    }
    words
}

/// The `N` words of `words` from `at`.
fn taken<const N: usize>(words: &[u32; VIEW_WORDS], at: usize) -> [u32; N] {
    let mut taken = [0; N];
    taken.copy_from_slice(&words[at..at + N]);
    taken
}

/// The view `words` hold, as [`to_words`] put it; none for words of no
/// kind.
pub(super) fn from_words(words: &[u32; VIEW_WORDS]) -> Option<TitleView> {
    let address = |at: usize| usize::try_from(joined(words[at], words[at + 1])).ok();
    let description = |at: usize| (words[at] != 0).then(|| taken(words, at + 1));
    Some(match words[0] {
        1 => TitleView::Constant {
            address: joined(words[1], words[2]),
            size: words[3],
        },
        2 => TitleView::Resource {
            resource: address(1)?,
            description: description(3),
        },
        3 => TitleView::Unordered {
            resource: address(1)?,
            counter: address(3)?,
            description: description(5),
        },
        4 => TitleView::PcSampler(taken(words, 1)),
        5 => TitleView::ConsoleSampler(taken(words, 1)),
        6 => TitleView::Placed {
            unordered: words[1] != 0,
            resource: taken(words, 2),
            view: taken(words, 16),
        },
        _ => return None,
    })
}

/// An entry as decoding reads it: a count odd while it is written, its
/// generation and its view's words.
struct EntrySlot {
    /// Odd while written.
    count: AtomicU32,
    /// Its generation; 0 before it was first written.
    generation: AtomicU32,
    /// Its view's words.
    words: [AtomicU32; VIEW_WORDS],
}

/// A pattern as decoding reads it: whether it is written, and its words.
struct PatternSlot {
    /// Whether its words are written.
    set: AtomicBool,
    /// Its words.
    words: [AtomicU32; PATTERN_WORDS],
}

/// Pages of `T`, made when first written.
struct Pages<T: 'static> {
    /// The pages.
    pages: [OnceLock<Box<[T]>>; PAGES],
}

impl<T> Pages<T> {
    /// The slot of `index`, its page made of `make`'s slots when it has
    /// none.
    fn slot(&self, index: u32, make: fn() -> T) -> Option<&T> {
        let index = usize::try_from(index).ok()?;
        let page = self.pages.get(index / PAGE)?;
        let slots = match page.get() {
            Some(slots) => slots,
            None => page.get_or_init(|| (0..PAGE).map(|_| make()).collect()),
        };
        slots.get(index % PAGE)
    }

    /// The slot of `index`, when its page is made.
    fn made(&self, index: u32) -> Option<&T> {
        let index = usize::try_from(index).ok()?;
        self.pages.get(index / PAGE)?.get()?.get(index % PAGE)
    }
}

/// The entries.
static ENTRIES: Pages<EntrySlot> = Pages {
    pages: [const { OnceLock::new() }; PAGES],
};

/// The patterns.
static PATTERNS: Pages<PatternSlot> = Pages {
    pages: [const { OnceLock::new() }; PAGES],
};

/// An entry slot never written.
fn blank_entry() -> EntrySlot {
    EntrySlot {
        count: AtomicU32::new(0),
        generation: AtomicU32::new(0),
        words: [const { AtomicU32::new(0) }; VIEW_WORDS],
    }
}

/// A pattern slot never written.
fn blank_pattern() -> PatternSlot {
    PatternSlot {
        set: AtomicBool::new(false),
        words: [const { AtomicU32::new(0) }; PATTERN_WORDS],
    }
}

/// Writes entry `index` at `generation` showing `view`, under the table's
/// lock, which keeps any other writer out.
pub(super) fn write_entry(index: u32, generation: u32, view: &TitleView) {
    let Some(slot) = ENTRIES.slot(index, blank_entry) else {
        return;
    };
    let count = slot.count.load(Ordering::Relaxed);
    slot.count.store(count.wrapping_add(1), Ordering::Relaxed);
    fence(Ordering::Release);
    slot.generation.store(generation, Ordering::Relaxed);
    for (word, value) in slot.words.iter().zip(to_words(view)) {
        word.store(value, Ordering::Relaxed);
    }
    slot.count.store(count.wrapping_add(2), Ordering::Release);
}

/// What an entry read with no lock says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Read {
    /// The entry's view, at the generation asked.
    View(TitleView),
    /// The entry is at another generation.
    Gone,
    /// It cannot be read without the table's lock.
    Locked,
}

/// What entry `index` at `generation` reads as with no lock.
pub(super) fn read_entry(index: u32, generation: u32) -> Read {
    let Some(slot) = ENTRIES.made(index) else {
        return Read::Locked;
    };
    for _ in 0..TRIES {
        let before = slot.count.load(Ordering::Acquire);
        if before % 2 == 1 {
            std::hint::spin_loop();
            continue;
        }
        let found = slot.generation.load(Ordering::Relaxed);
        let words = slot
            .words
            .each_ref()
            .map(|word| word.load(Ordering::Relaxed));
        fence(Ordering::Acquire);
        if slot.count.load(Ordering::Relaxed) != before {
            continue;
        }
        if found == 0 {
            return Read::Locked;
        }
        if found != generation {
            return Read::Gone;
        }
        return from_words(&words).map_or(Read::Gone, Read::View);
    }
    Read::Locked
}

/// Writes pattern `number`, never changed once numbered, under the
/// table's lock.
pub(super) fn write_pattern(
    number: u32,
    (unordered, resource, view): (bool, [u32; 14], [u32; 16]),
) {
    let Some(slot) = PATTERNS.slot(number, blank_pattern) else {
        return;
    };
    let mut words = [0; PATTERN_WORDS];
    words[0] = u32::from(unordered);
    words[1..15].copy_from_slice(&resource);
    words[15..].copy_from_slice(&view);
    for (word, value) in slot.words.iter().zip(words) {
        word.store(value, Ordering::Relaxed);
    }
    slot.set.store(true, Ordering::Release);
}

/// Pattern `number`, when it is written.
pub(super) fn read_pattern(number: u32) -> Option<(bool, [u32; 14], [u32; 16])> {
    let slot = PATTERNS.made(number)?;
    if !slot.set.load(Ordering::Acquire) {
        return None;
    }
    let words = slot
        .words
        .each_ref()
        .map(|word| word.load(Ordering::Relaxed));
    let mut resource = [0; 14];
    resource.copy_from_slice(&words[1..15]);
    let mut view = [0; 16];
    view.copy_from_slice(&words[15..]);
    Some((words[0] != 0, resource, view))
}

#[cfg(test)]
mod tests;
