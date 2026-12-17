//! The tables' census, `RAVANA_TABLE_CENSUS=1`, a line a second, for
//! sizing tables bound as lists of slots. Of the tables made afresh: the
//! constant entries whose bytes lie in the fed heap and those elsewhere,
//! and the tables whose constants all lie there against those with some
//! elsewhere; the records their other entries name, distinct in a frame
//! and in the second, each counted by a bit for its hash in a map of 2^22
//! bits and the set bits taken for a count, with the most in a frame so
//! far. Of the programs: the table entries read other than whole as a
//! descriptor of a known kind, and the programs reading them. Per bound
//! call: the tables bound made afresh, mirrored and read where they lie
//! for want of room, the slots of those made afresh, and the descriptors
//! the programs read from tables and pick from them by a root constant,
//! each a load a list would add one more to. The entries of the tables
//! read through lists are told on a line of their own (`entries`).

use std::cell::Cell;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex, PoisonError};

use ravana_core::switches::{Flag, Rule};

use ravana_programs::native::ResourceKind;

use super::plan::{DESCRIPTOR_DWORDS, SlotPlan};
use crate::descriptor::heap::DescriptorHeap;
use crate::descriptor::pc::constant_view;
use crate::descriptor::record::{self, VIEW_TAG};

/// Whether the census is taken: `RAVANA_TABLE_CENSUS`, only with 1.
#[cfg_attr(
    test,
    expect(dead_code, reason = "tests take the census only as each test says")
)]
static TABLE_CENSUS: Flag = Flag::new("RAVANA_TABLE_CENSUS", Rule::OnlyIfOne);

#[cfg(test)]
thread_local! {
    /// What the tests take [`on`] to say on their thread.
    pub(crate) static TESTED: Cell<bool> = const { Cell::new(false) };
}

/// Whether the census is taken, `RAVANA_TABLE_CENSUS=1`; in tests only as
/// the test on the thread says.
pub fn on() -> bool {
    #[cfg(test)]
    {
        TESTED.get()
    }
    #[cfg(not(test))]
    {
        TABLE_CENSUS.on()
    }
}

/// The place in [`COUNTS`] of bound calls.
const CALLS: usize = 0;

/// The place in [`COUNTS`] of tables made afresh or found made in their
/// list.
const FRESH: usize = 1;

/// The place in [`COUNTS`] of tables read where the title put them.
const MIRRORED: usize = 2;

/// The place in [`COUNTS`] of tables read where they lie for want of room.
const SKIPPED: usize = 3;

/// The place in [`COUNTS`] of the slots of tables made afresh.
const SLOTS: usize = 4;

/// The place in [`COUNTS`] of descriptors programs read from tables.
const READS: usize = 5;

/// The place in [`COUNTS`] of views programs pick from tables by a root
/// constant.
const PICKED: usize = 6;

/// The place in [`COUNTS`] of constant entries in the fed heap.
const CONSTANTS_FED: usize = 7;

/// The place in [`COUNTS`] of constant entries elsewhere.
const CONSTANTS_ELSEWHERE: usize = 8;

/// The place in [`COUNTS`] of tables with constants all in the fed heap.
const TABLES_FED: usize = 9;

/// The place in [`COUNTS`] of tables with constants elsewhere.
const TABLES_ELSEWHERE: usize = 10;

/// The place in [`COUNTS`] of entries read other than whole.
const WORDS: usize = 11;

/// The kinds counted.
const KINDS: usize = 12;

/// The counts, by the places above.
static COUNTS: [AtomicU64; KINDS] = [const { AtomicU64::new(0) }; KINDS];

thread_local! {
    /// This thread's counts not yet added to [`COUNTS`], and how many
    /// times it counted since.
    static HELD: Cell<([u64; KINDS], u32)> = const { Cell::new(([0; KINDS], 0)) };
}

#[cfg(test)]
thread_local! {
    /// What this thread counted, for the tests.
    static COUNTED: Cell<[u64; KINDS]> = const { Cell::new([0; KINDS]) };
}

/// What this thread counted so far, by the places above, for the tests.
#[cfg(test)]
pub(crate) fn counted() -> [u64; KINDS] {
    COUNTED.get()
}

/// Counts `amount` at `which`, held on this thread a while.
fn add(which: usize, amount: u64) {
    if amount == 0 {
        return;
    }
    speak_once();
    #[cfg(test)]
    COUNTED.with(|counted| {
        let mut now = counted.get();
        now[which] += amount;
        counted.set(now);
    });
    HELD.with(|cell| {
        let (mut counts, mut since) = cell.get();
        if let Some(count) = counts.get_mut(which) {
            *count += amount;
        }
        since += 1;
        if since >= crate::output::tally::batch() {
            for (total, count) in COUNTS.iter().zip(&mut counts) {
                if *count != 0 {
                    total.fetch_add(*count, Ordering::Relaxed);
                    *count = 0;
                }
            }
            since = 0;
        }
        cell.set((counts, since));
    });
}

/// The bits of each map of records' hashes.
const BITS: usize = 1 << 22;

/// The maps of records' hashes: one for each of two frames in turn, and
/// the second's.
struct Maps {
    /// The frames' maps, the frame's number picking one.
    frames: [Box<[AtomicU64]>; 2],
    /// The second's map.
    second: Box<[AtomicU64]>,
}

/// The maps, made at the first record.
static MAPS: LazyLock<Maps> = LazyLock::new(|| {
    let map = || (0..BITS / 64).map(|_| AtomicU64::new(0)).collect();
    Maps {
        frames: [map(), map()],
        second: map(),
    }
});

/// The frame whose map records go to; `u64::MAX` before the first.
static TURNED: AtomicU64 = AtomicU64::new(u64::MAX);

/// The distinct records of the last frame counted.
static LAST: AtomicU64 = AtomicU64::new(0);

/// The most distinct records in a frame since the line last spoke.
static SECOND_MOST: AtomicU64 = AtomicU64::new(0);

/// The most distinct records in a frame so far.
static MOST: AtomicU64 = AtomicU64::new(0);

/// The word and bit of `record`'s hash in a map.
fn place(record: u64) -> (usize, u64) {
    let hash = record.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> (64 - BITS.trailing_zeros());
    let bit = usize::try_from(hash).unwrap_or(0);
    (bit / 64, 1 << (bit % 64))
}

/// The distinct records a map's `set` bits stand for, by linear counting:
/// the bits a hash leaves clear tell how many hashes fell.
#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "counts far below 2^52, the estimate positive and below 2^63"
)]
fn distinct(set: u64) -> u64 {
    let bits = BITS as f64;
    let clear = (bits - set as f64).max(1.0);
    (-bits * (clear / bits).ln()).round() as u64
}

/// The distinct records `map` stands for, the map cleared.
fn taken(map: &[AtomicU64]) -> u64 {
    let set = map
        .iter()
        .map(|word| u64::from(word.swap(0, Ordering::Relaxed).count_ones()))
        .sum();
    distinct(set)
}

/// Turns the maps to `frame` when it is a new one: the map of the frame
/// before counted and cleared, by the one thread that turns them.
fn turn(maps: &Maps, frame: u64) {
    let seen = TURNED.load(Ordering::Acquire);
    if seen == frame
        || TURNED
            .compare_exchange(seen, frame, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        || seen == u64::MAX
    {
        return;
    }
    let counted = taken(&maps.frames[usize::from(seen % 2 == 1)]);
    LAST.store(counted, Ordering::Relaxed);
    SECOND_MOST.fetch_max(counted, Ordering::Relaxed);
    MOST.fetch_max(counted, Ordering::Relaxed);
}

/// Notes that a table made in `frame` names the record `record`.
fn record_in(record: u64, frame: u64) {
    let maps = &*MAPS;
    turn(maps, frame);
    let (word, bit) = place(record);
    maps.frames[usize::from(frame % 2 == 1)][word].fetch_or(bit, Ordering::Relaxed);
    maps.second[word].fetch_or(bit, Ordering::Relaxed);
}

/// Notes a table made afresh over the `count` title slots of `heap` from
/// `first`: each constant entry in the fed heap or elsewhere, and the
/// record of each other entry.
pub fn table(heap: &DescriptorHeap, first: u32, count: u32) {
    let frame = crate::frames_begun();
    let (mut fed, mut elsewhere) = (0, 0);
    for slot in first..first.saturating_add(count) {
        let Some(handle) = heap.handle(slot) else {
            continue;
        };
        if let Some((address, size)) = unsafe { constant_view(handle) } {
            let inside = crate::memory::feed::on()
                && crate::memory::feed::holds(address, u64::from(size).max(1));
            if inside {
                fed += 1;
            } else {
                elsewhere += 1;
            }
            continue;
        }
        if let Some((i, g)) = unsafe { record::read(handle, VIEW_TAG) } {
            record_in(u64::from(g) << 32 | u64::from(i), frame);
        }
    }
    add(CONSTANTS_FED, fed);
    add(CONSTANTS_ELSEWHERE, elsewhere);
    if elsewhere > 0 {
        add(TABLES_ELSEWHERE, 1);
    } else if fed > 0 {
        add(TABLES_FED, 1);
    }
}

/// What one stage's bind met of tables.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stage {
    /// Tables made afresh, or found made in their list.
    pub fresh: u64,
    /// Tables read where the title put them.
    pub mirrored: u64,
    /// Tables read where they lie for want of room.
    pub skipped: u64,
    /// The slots of the tables made afresh.
    pub slots: u64,
    /// Descriptors the program reads from tables.
    pub reads: u64,
    /// Views the program picks from tables by a root constant.
    pub picked: u64,
    /// Entries the program reads other than whole as a descriptor of a
    /// known kind.
    pub words: u64,
}

/// The entries of `slot` its program reads other than whole as a
/// descriptor of a known kind: of no known kind, or from a dword inside a
/// descriptor.
pub fn read_as_words(slot: &SlotPlan) -> u64 {
    let count = slot
        .entries
        .iter()
        .filter(|entry| {
            let dwords = if entry.kind == ResourceKind::Sampler {
                4
            } else {
                DESCRIPTOR_DWORDS
            };
            matches!(entry.kind, ResourceKind::Other(_)) || entry.offset % dwords != 0
        })
        .count();
    u64::try_from(count).unwrap_or(u64::MAX)
}

/// The programs that read table entries other than whole, by their
/// hashes' first digits, with the entries read so.
static PROGRAMS: Mutex<BTreeMap<String, u64>> = Mutex::new(BTreeMap::new());

/// Notes what the bind of a stage of program `program` met, `stage`.
pub fn stage(program: &str, stage: Stage) {
    add(FRESH, stage.fresh);
    add(MIRRORED, stage.mirrored);
    add(SKIPPED, stage.skipped);
    add(SLOTS, stage.slots);
    add(READS, stage.reads);
    add(PICKED, stage.picked);
    if stage.words > 0 {
        add(WORDS, stage.words);
        *PROGRAMS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(program.to_owned())
            .or_insert(0) += stage.words;
    }
}

/// Notes a bound call.
pub fn call() {
    add(CALLS, 1);
}

/// Whether the line was given to the meter.
static SPEAKING: AtomicBool = AtomicBool::new(false);

/// Gives the line to the meter, the first time.
fn speak_once() {
    if !SPEAKING.load(Ordering::Relaxed) && !SPEAKING.swap(true, Ordering::Relaxed) {
        crate::output::meter::add_speaker(speak);
    }
}

/// The programs that read table entries other than whole, the four that
/// read most first, as `hash:entries`, and how many there are.
fn programs() -> (usize, String) {
    let programs = PROGRAMS.lock().unwrap_or_else(PoisonError::into_inner);
    let mut most: Vec<(&String, &u64)> = programs.iter().collect();
    most.sort_by(|one, other| other.1.cmp(one.1));
    let told: Vec<String> = most
        .iter()
        .take(4)
        .map(|(program, entries)| format!("{program}:{entries}"))
        .collect();
    (programs.len(), told.join(" "))
}

/// The line each meter second: per frame the calls, the tables bound by
/// how, the slots made afresh, the descriptors read from tables and those
/// picked; the constant entries and tables by where the constants lie;
/// the distinct records of the last frame, the most in a frame this
/// second and so far, and those of the second; the entries read other
/// than whole and the programs reading them.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's counts are far below 2^52"
)]
fn speak(frames: u64, _long: bool) {
    let frames = frames.max(1) as f64;
    let counts = COUNTS
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed));
    let second = if TURNED.load(Ordering::Acquire) == u64::MAX {
        0
    } else {
        taken(&MAPS.second)
    };
    if counts[CALLS] == 0 && second == 0 {
        return;
    }
    let calls = counts[CALLS].max(1) as f64;
    let each = |which: usize| format!("{:.1}", counts[which] as f64 / frames);
    let per_call = |which: usize| format!("{:.2}", counts[which] as f64 / calls);
    let (programs, most) = programs();
    tracing::info!(
        target: "d3d12",
        calls = %each(CALLS),
        fresh = %each(FRESH),
        mirrored = %each(MIRRORED),
        read_in_place = %each(SKIPPED),
        fresh_slots = %each(SLOTS),
        reads = %each(READS),
        picked = %each(PICKED),
        tables_a_call = format_args!("{:.2}", (counts[FRESH] + counts[MIRRORED] + counts[SKIPPED]) as f64 / calls),
        reads_a_call = %per_call(READS),
        slots_a_call = %per_call(SLOTS),
        constants_fed = %each(CONSTANTS_FED),
        constants_elsewhere = %each(CONSTANTS_ELSEWHERE),
        tables_fed = %each(TABLES_FED),
        tables_elsewhere = %each(TABLES_ELSEWHERE),
        records_last_frame = LAST.load(Ordering::Relaxed),
        records_most_this_second = SECOND_MOST.swap(0, Ordering::Relaxed),
        records_most = MOST.load(Ordering::Relaxed),
        records_this_second = second,
        words = %each(WORDS),
        word_programs = programs,
        most_words = %most,
        "the tables the binds met, a frame (RAVANA_TABLE_CENSUS)"
    );
}

pub mod entries;

#[cfg(test)]
mod tests;
