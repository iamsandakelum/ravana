//! The entries of the tables read through lists, with the tables' census,
//! `RAVANA_TABLE_CENSUS=1`: a line a second telling, a frame, the entries
//! the programs read by what their records show, those of the lists made
//! and, of those, the entries whose record is not the one the same root
//! slot's list held when the PC list last made it; the lists made with
//! no list made before at their root slot, with every entry as before,
//! and with only constants and raw or structured buffers changed; where the
//! memory of the constants and placed buffers read lies (the fed heap, a
//! buffer object, a window of title memory, elsewhere) and where the
//! tables' own records lie; and how many entries and patterns the view
//! table holds against the slots of the card's view heap. It sizes what
//! the card would read and resolve itself were tables made there.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crate::descriptor::heap::DescriptorHeap;
use crate::descriptor::pc::PcHeap;
use crate::descriptor::record::{self, VIEW_TAG};
use crate::descriptor::view::{Shown, TitleView, placed_address};

/// What an entry's record shows, as the census sorts them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// No record.
    Null,
    /// A record that decodes to nothing.
    Other,
    /// What a decoded view shows.
    View(Shown),
}

/// The kinds counted, in the line's order.
const KINDS: [Kind; 12] = [
    Kind::Null,
    Kind::View(Shown::Texture),
    Kind::View(Shown::TypedBuffer),
    Kind::View(Shown::RawBuffer),
    Kind::View(Shown::Constant),
    Kind::View(Shown::PlacedTexture),
    Kind::View(Shown::PlacedTyped),
    Kind::View(Shown::PlacedRaw),
    Kind::View(Shown::Token),
    Kind::View(Shown::Written),
    Kind::View(Shown::Sampler),
    Kind::Other,
];

/// The kinds' names in the line.
const NAMES: [&str; 12] = [
    "null",
    "texture",
    "typed",
    "raw",
    "constant",
    "placed_texture",
    "placed_typed",
    "placed_raw",
    "token",
    "written",
    "sampler",
    "other",
];

/// The places memory lies, in the line's order.
const PLACES: [&str; 4] = ["fed", "object", "window", "elsewhere"];

/// The first count of entries read, by kind.
const READ: usize = 0;

/// The first count of entries of lists made, by kind.
const MADE: usize = READ + KINDS.len();

/// The first count of entries of lists made whose record changed, by kind.
const CHANGED: usize = MADE + KINDS.len();

/// The first count of constants and placed buffers read, by where their
/// memory lies.
const MEMORY: usize = CHANGED + KINDS.len();

/// The first count of tables read, by where their records lie.
const TABLES: usize = MEMORY + PLACES.len();

/// The count of lists made.
const LISTS_MADE: usize = TABLES + PLACES.len();

/// The count of lists made with no list made before at their root slot.
const FIRST: usize = LISTS_MADE + 1;

/// The count of lists made with every entry's record as before.
const SAME: usize = FIRST + 1;

/// The count of lists made whose changed entries are all constants or
/// raw or structured buffers.
const MEMORY_ONLY: usize = SAME + 1;

/// The counts kept.
const COUNTED: usize = MEMORY_ONLY + 1;

/// The counts, by the places above.
static COUNTS: [AtomicU64; COUNTED] = [const { AtomicU64::new(0) }; COUNTED];

/// The slots of the card's view heap and the title slots it mirrors, as
/// the last table counted saw them.
static HEAP: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// The most root slots' lists kept on a thread before they are let go.
const LAST_KEPT: usize = 8192;

/// This thread's counts not yet added to [`COUNTS`], and the tables
/// counted since.
#[derive(Debug)]
struct Held {
    /// The counts.
    counts: [u64; COUNTED],
    /// The tables counted since they were added.
    since: u32,
    /// The records of each root slot's list made last, by the PC list's
    /// number and the slot.
    last: HashMap<(u64, u8), Vec<u64>>,
    /// What this thread counted, for the tests.
    #[cfg(test)]
    tested: [u64; COUNTED],
}

thread_local! {
    /// This thread's counts and lists.
    static HELD: RefCell<Held> = RefCell::new(Held {
        counts: [0; COUNTED],
        since: 0,
        last: HashMap::new(),
        #[cfg(test)]
        tested: [0; COUNTED],
    });
}

/// A table read through a list, as [`table`] counts it.
#[derive(Clone, Copy)]
pub struct Listed<'a> {
    /// The title address of its first record.
    pub handle: u64,
    /// Its root slot.
    pub slot: u8,
    /// Its title slots in `heap` from the first, and how many lie there.
    pub slots: (u32, u32),
    /// Which of its entries the program reads, by number.
    pub reads: &'a dyn Fn(u32) -> bool,
}

impl std::fmt::Debug for Listed<'_> {
    /// The table's address, root slot and title slots; the entries read
    /// are told by nothing.
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Listed")
            .field("handle", &self.handle)
            .field("slot", &self.slot)
            .field("slots", &self.slots)
            .finish_non_exhaustive()
    }
}

/// Counts a table read through a list on the PC list numbered `number`,
/// its records in `heap` and its list made when `made`: each entry read by
/// kind, and where its memory lies for a constant or a placed buffer; for
/// a list made, its entries by kind, those whose record changed since the
/// slot's last list made, and the list by what changed.
pub fn table(
    (pc, heap): (&PcHeap, &DescriptorHeap),
    listed: &Listed<'_>,
    (number, made): (u64, bool),
) {
    speak_once();
    let sizing = pc.sizing();
    HEAP[0].store(u64::from(sizing.slots), Ordering::Relaxed);
    HEAP[1].store(u64::from(sizing.mirrored), Ordering::Relaxed);
    let (first, inside) = listed.slots;
    let mut counts = [0_u64; COUNTED];
    counts[TABLES + place_of(listed.handle, 32)] += 1;
    let mut keys = Vec::with_capacity(usize::try_from(inside).unwrap_or(0));
    let mut kinds = Vec::with_capacity(keys.capacity());
    for entry in 0..inside {
        let record = heap
            .handle(first + entry)
            .and_then(|handle| unsafe { record::read(handle, VIEW_TAG) });
        keys.push(record.map_or(0, |(i, g)| u64::from(g) << 32 | u64::from(i)));
        let (kind, memory) = kind_of(record);
        kinds.push(kind);
        if !(listed.reads)(entry) {
            continue;
        }
        let at = index_of(kind);
        counts[READ + at] += 1;
        if made {
            counts[MADE + at] += 1;
        }
        if let Some((address, bytes)) = memory {
            counts[MEMORY + place_of(address, bytes)] += 1;
        }
    }
    HELD.with_borrow_mut(|held| {
        if made {
            let last = held.last.get(&(number, listed.slot));
            changes(&mut counts, (&keys, &kinds), (last, listed.reads));
            if held.last.len() >= LAST_KEPT {
                held.last.clear();
            }
            held.last.insert((number, listed.slot), keys);
        }
        #[cfg(test)]
        for (count, added) in held.tested.iter_mut().zip(counts) {
            *count += added;
        }
        for (count, added) in held.counts.iter_mut().zip(counts) {
            *count += added;
        }
        held.since += 1;
        if held.since >= crate::output::tally::batch() {
            for (total, count) in COUNTS.iter().zip(&mut held.counts) {
                if *count != 0 {
                    total.fetch_add(*count, Ordering::Relaxed);
                    *count = 0;
                }
            }
            held.since = 0;
        }
    });
}

/// What this thread counted so far, for the tests.
#[cfg(test)]
fn counted() -> [u64; COUNTED] {
    HELD.with_borrow(|held| held.tested)
}

/// Counts into `counts` a list made of the records `keys` showing `kinds`
/// against `last`, the records of the list made last at its root slot,
/// the entries `reads` says the program reads.
fn changes(
    counts: &mut [u64; COUNTED],
    (keys, kinds): (&[u64], &[Kind]),
    (last, reads): (Option<&Vec<u64>>, &dyn Fn(u32) -> bool),
) {
    counts[LISTS_MADE] += 1;
    let Some(last) = last else {
        counts[FIRST] += 1;
        return;
    };
    let mut changed = 0;
    let mut memory_only = true;
    for (entry, (&key, &kind)) in (0_u32..).zip(keys.iter().zip(kinds)) {
        let place = usize::try_from(entry).unwrap_or(usize::MAX);
        if !reads(entry) || last.get(place) == Some(&key) {
            continue;
        }
        changed += 1;
        counts[CHANGED + index_of(kind)] += 1;
        memory_only &= matches!(
            kind,
            Kind::View(Shown::Constant | Shown::PlacedRaw | Shown::RawBuffer)
        );
    }
    if changed == 0 {
        counts[SAME] += 1;
    } else if memory_only {
        counts[MEMORY_ONLY] += 1;
    }
}

/// What the record `record` shows, with the title memory a constant or a
/// placed buffer reads, as address and bytes.
fn kind_of(record: Option<(u32, u32)>) -> (Kind, Option<(u64, u64)>) {
    let Some((i, g)) = record else {
        return (Kind::Null, None);
    };
    if let Some((address, size)) = record::named_constant(i, g) {
        return (
            Kind::View(Shown::Constant),
            Some((address, u64::from(size))),
        );
    }
    let Some(view) = crate::descriptor::table::decode(i, g) else {
        return (Kind::Other, None);
    };
    let shown = view.shown();
    let memory = match (&view, shown) {
        (TitleView::Placed { view, .. }, Shown::PlacedRaw | Shown::PlacedTyped) => {
            Some((placed_address(view), 1))
        }
        _ => None,
    };
    (Kind::View(shown), memory)
}

/// Where `kind` is counted among [`KINDS`].
fn index_of(kind: Kind) -> usize {
    KINDS
        .iter()
        .position(|&each| each == kind)
        .unwrap_or(KINDS.len() - 1)
}

/// Where the `bytes` of title memory at `address` lie, by [`PLACES`]: the
/// fed heap, a buffer object, a window, elsewhere.
fn place_of(address: u64, bytes: u64) -> usize {
    if crate::memory::feed::on() && crate::memory::feed::holds(address, bytes.max(1)) {
        0
    } else if crate::memory::table::containing(address, 1).is_some() {
        1
    } else if crate::memory::table::has_window(address) {
        2
    } else {
        3
    }
}

/// Whether the line was given to the meter.
static SPEAKING: AtomicBool = AtomicBool::new(false);

/// Gives the line to the meter, the first time.
fn speak_once() {
    if !SPEAKING.load(Ordering::Relaxed) && !SPEAKING.swap(true, Ordering::Relaxed) {
        crate::output::meter::add_speaker(speak);
    }
}

/// `counts` from `first` a frame, by `names`, each `name value` where not
/// 0, joined by spaces.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's counts are far below 2^52"
)]
fn by_name(counts: &[u64; COUNTED], first: usize, names: &[&str], frames: f64) -> String {
    names
        .iter()
        .zip(&counts[first..])
        .filter(|&(_, &count)| count > 0)
        .map(|(name, &count)| format!("{name} {:.1}", count as f64 / frames))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The line each meter second, as the module says.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's counts are far below 2^52"
)]
fn speak(frames: u64, _long: bool) {
    let counts = COUNTS
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed));
    let tables: u64 = counts[TABLES..TABLES + PLACES.len()].iter().sum();
    if tables == 0 {
        return;
    }
    let frames = frames.max(1) as f64;
    let each = |which: usize| format!("{:.1}", counts[which] as f64 / frames);
    let (entries, free, patterns) = crate::descriptor::table::standing();
    tracing::info!(
        target: "d3d12",
        tables = format_args!("{:.1}", tables as f64 / frames),
        read = %by_name(&counts, READ, &NAMES, frames),
        made_lists = %each(LISTS_MADE),
        made_first = %each(FIRST),
        made_same = %each(SAME),
        made_memory_only = %each(MEMORY_ONLY),
        made = %by_name(&counts, MADE, &NAMES, frames),
        changed = %by_name(&counts, CHANGED, &NAMES, frames),
        memory_at = %by_name(&counts, MEMORY, &PLACES, frames),
        records_at = %by_name(&counts, TABLES, &PLACES, frames),
        view_entries = entries,
        view_entries_free = free,
        view_patterns = patterns,
        heap_slots = HEAP[0].load(Ordering::Relaxed),
        heap_mirrored = HEAP[1].load(Ordering::Relaxed),
        "the entries of the tables read through lists, a frame, by what their records show: read, of the lists made, and of those changed since the root slot's last list; the lists made first at their slot, as before, and with only memory changed; where constants' and placed buffers' memory and the tables' records lie; the view table against the card's heap (RAVANA_TABLE_CENSUS)"
    );
}

#[cfg(test)]
mod tests;
