//! The title's own writes into its placed shader-visible descriptor heaps,
//! spec 05 3.23. The title copies descriptor records into a heap placed in
//! its own memory as bytes, with no call, so the card side never hears of
//! them. Before each submission's lists run, a round asks the write log
//! which pages of every such heap with a card side were written since the
//! round before, reads them in pieces of 8 pages over up to six threads,
//! and compares each slot's record on them with the one it held when last
//! looked at, the thread that reads a piece comparing it as it reads with
//! `RAVANA_SYNC_COMPARE_AS_READ`; only a record that changed is looked at
//! further. A record that went is made null where its slot shows one. A
//! new record is made again on the card, over up to six threads, except
//! where draws make it: a slot a draw read through a table within 8 frames
//! is left to the draws (spec 05 3.16), as the title builds each draw's
//! tables by copying records, tens of thousands a frame, and a draw makes
//! each slot it reads whose record is not the one it shows; a slot of a
//! table the game's fills told (`super::fills`) is the draws' as well; and
//! a constant or placed view waits 4 frames for a draw, after which a round
//! makes it unless a draw reads it through a table by then. A run of pages
//! that cannot be read is left for the round after its next write, and
//! memory the write log cannot answer for is looked at whole every round,
//! said once. Each second the meter is told, a frame, the pages and slots
//! looked at, the slots made, left to the draws, put to wait and made after
//! it, and the time spent asking, comparing and making. A heap with an
//! image is looked at whole, past the slots its card side mirrors too, and
//! every slot found with a new record is marked in the image, and with the
//! tables the fills told cut out, those tables whole
//! (`super::heap_image`); a round that marked any has a pass promised for
//! its marks. With `RAVANA_IMAGE_HANDLES=1` each such slot is named with
//! its record's image handle first, its words written again where they
//! name another (`super::image_handles`).

use std::cell::RefCell;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Instant;

use ravana_core::switches::{Flag, Rule};

use super::heap::{self, DescriptorHeap};
use super::helpers;
use super::pc::{self, PcHeap};
use super::record::VIEW_TAG;
use crate::draw::heap_pass;
use crate::draw::stamps::{READ, Stamps, now};
use crate::host::Host;
use crate::memory::copy::{Notes, PAGE as NOTE_PAGE};

/// Whether a heap the write log cannot answer for was said.
static UNWATCHED_SAID: AtomicBool = AtomicBool::new(false);

/// Whether the first slot a round made again was said.
static FIRST_SAID: AtomicBool = AtomicBool::new(false);

/// Whether the rounds' line was given to the meter.
static SPEAKING: AtomicBool = AtomicBool::new(false);

/// Slots rounds looked at.
static LOOKED: AtomicU64 = AtomicU64::new(0);

/// Slots rounds made again on the card.
static ASKED: AtomicU64 = AtomicU64::new(0);

/// What rounds counted since the meter last spoke, in the order of
/// [`Told`].
static TOLD: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];

/// Microseconds rounds spent since the meter last spoke, in the order of
/// [`Spent`].
static SPENT: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// What a round counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Told {
    /// Pages of 64 KiB looked at.
    Pages,
    /// Slots looked at.
    Looked,
    /// Slots made again.
    Made,
    /// Slots left to the draws.
    Left,
    /// Slots put to wait for a draw.
    Waiting,
    /// Slots made after waiting.
    WaitedMade,
}

/// Where a round's time goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Spent {
    /// Asking the write log.
    Asking,
    /// Reading the records and comparing them.
    Comparing,
    /// Making slots and leaving them to the draws.
    Making,
}

/// The frames after a draw's read through a table that a new record of
/// its slot is left to the draws.
const LEFT_FRAMES: u32 = 8;

/// The frames a constant or placed view's new record waits for a draw
/// before a round makes it.
const WAIT_FRAMES: u64 = 4;

/// Whether a round reads the slots of the tables the game's fills told
/// with the rest of their pages and takes their records as seen,
/// `RAVANA_TABLE_FILLS_SEEN`: on unless 0. Without it a round cuts them out
/// of its runs, and the next round to read their pages finds them new.
static FILLS_SEEN: Flag = Flag::new("RAVANA_TABLE_FILLS_SEEN", Rule::OnUnlessZero);

/// Whether the thread that reads a piece of 32-byte records in place
/// compares them with the ones last seen as it reads,
/// `RAVANA_SYNC_COMPARE_AS_READ`: on unless 0. Without it the keys are read
/// into a list first and compared on the round's thread after.
static COMPARE_AS_READ: Flag = Flag::new("RAVANA_SYNC_COMPARE_AS_READ", Rule::OnUnlessZero);

/// Whether a round reads the slots of every table the game's fills wrote
/// into a placed heap: unless rounds leave the tables the fills told to the
/// draws without reading them, `RAVANA_TABLE_FILLS_SEEN=0`.
pub fn fills_read() -> bool {
    !super::fills::rounds_leave() || FILLS_SEEN.on()
}

/// The tables the game's fills told that the next round leaves to the
/// draws besides those told since: those told while a round read. By
/// address and slot count.
static CARRIED: Mutex<Vec<(u64, u32)>> = Mutex::new(Vec::new());

/// The tables carried to the next round, locked.
fn carried() -> MutexGuard<'static, Vec<(u64, u32)>> {
    CARRIED.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The tables the game's fills told, by address and slot count, as one
/// round leaves them to the draws (`super::fills`). A record the title
/// copies over a told slot before the round reads it is left to the draws
/// with the fill's, as nothing tells the two apart: only a read of that
/// slot outside the table would miss it.
#[derive(Debug, Default)]
struct FillTables {
    /// Whether their slots are read with the rest and taken as seen,
    /// `RAVANA_TABLE_FILLS_SEEN`; else they are cut out of the runs.
    seen: bool,
    /// Those told before the round began, carried ones among them.
    before: Vec<(u64, u32)>,
    /// Those told while the round ran, taken after each heap's reads.
    during: Vec<(u64, u32)>,
}

impl FillTables {
    /// The tables a round begins with: none when rounds leave no tables to
    /// the draws; every one told since the round before, with those it
    /// carried when they are taken as seen.
    fn begin() -> Self {
        if !super::fills::rounds_leave() {
            return Self::default();
        }
        let seen = FILLS_SEEN.on();
        let mut before = if seen {
            std::mem::take(&mut *carried())
        } else {
            Vec::new()
        };
        before.extend(super::fills::take_described());
        Self {
            seen,
            before,
            ..Self::default()
        }
    }

    /// Takes the tables told since the round began, after a heap's reads,
    /// when they are taken as seen: a fill that wrote before a read took
    /// its slots has told its table by now, and one that wrote after it is
    /// read by the next round, which these tables are carried to.
    fn after_reads(&mut self) {
        if self.seen {
            self.during.extend(super::fills::take_described());
        }
    }

    /// The slots of `shape` the tables lay out, as sorted ranges
    /// `[first, end)` none of which touch, when they are taken as seen;
    /// none else, as they were cut out of the runs.
    fn slots(&self, shape: Shape) -> Vec<(u32, u32)> {
        if !self.seen {
            return Vec::new();
        }
        slot_ranges(shape, self.before.iter().chain(&self.during))
    }

    /// Carries to the next round the tables told while this one ran, when
    /// they are taken as seen, beside any a round run meanwhile on another
    /// thread carried.
    fn end(self) {
        if self.seen {
            carried().extend(self.during);
        }
    }
}

/// The slots of `shape` the tables `tables`, by address and slot count,
/// lay out, as sorted ranges `[first, end)`, those that meet or touch
/// joined.
fn slot_ranges<'a>(shape: Shape, tables: impl Iterator<Item = &'a (u64, u32)>) -> Vec<(u32, u32)> {
    let mut ranges: Vec<(u32, u32)> = tables
        .map(|&(at, count)| {
            shape.slots((
                at,
                at.saturating_add(u64::from(count).saturating_mul(shape.step)),
            ))
        })
        .filter(|&(first, end)| first < end)
        .collect();
    ranges.sort_unstable();
    let mut joined: Vec<(u32, u32)> = Vec::with_capacity(ranges.len());
    for (first, end) in ranges {
        match joined.last_mut() {
            Some(last) if first <= last.1 => last.1 = last.1.max(end),
            _ => joined.push((first, end)),
        }
    }
    joined
}

/// `changed`, slots with their new keys, less those the sorted ranges
/// `told` hold, which the round leaves to the draws: how many those were,
/// and the rest in order.
fn leave_told(changed: Vec<(u32, u64)>, told: &[(u32, u32)]) -> (u64, Vec<(u32, u64)>) {
    if told.is_empty() {
        return (0, changed);
    }
    let mut left = 0;
    let rest = changed
        .into_iter()
        .filter(|&(slot, _)| {
            let at = told.partition_point(|&(_, end)| end <= slot);
            let inside = told.get(at).is_some_and(|&(first, _)| first <= slot);
            left += u64::from(inside);
            !inside
        })
        .collect();
    (left, rest)
}

/// Adds `count` to what a round told of `told`.
fn tell(told: Told, count: u64) {
    if count != 0 {
        TOLD[told as usize].fetch_add(count, Ordering::Relaxed);
    }
}

/// Adds the time since `since` to what rounds spent on `spent`.
fn spend(spent: Spent, since: Instant) {
    let micros = u64::try_from(since.elapsed().as_micros()).unwrap_or(u64::MAX);
    SPENT[spent as usize].fetch_add(micros, Ordering::Relaxed);
}

/// Tells, a frame over the second's `frames`, what rounds looked at, made,
/// left to the draws and put to wait, and the time they spent, when any
/// round looked at anything.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's slots and microseconds are far below 2^52"
)]
fn speak(frames: u64, _long: bool) {
    let told = TOLD
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed));
    let spent = SPENT
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed));
    if told.iter().all(|&count| count == 0) {
        return;
    }
    let frames = frames.max(1) as f64;
    let per = |count: u64| count as f64 / frames;
    let ms = |micros: u64| micros as f64 / 1_000.0 / frames;
    tracing::info!(
        target: "d3d12",
        pages = format_args!("{:.1}", per(told[Told::Pages as usize])),
        looked = format_args!("{:.0}", per(told[Told::Looked as usize])),
        made = format_args!("{:.1}", per(told[Told::Made as usize])),
        left_to_draws = format_args!("{:.1}", per(told[Told::Left as usize])),
        waiting = format_args!("{:.1}", per(told[Told::Waiting as usize])),
        made_after_waiting = format_args!("{:.1}", per(told[Told::WaitedMade as usize])),
        asking_ms = format_args!("{:.2}", ms(spent[Spent::Asking as usize])),
        comparing_ms = format_args!("{:.2}", ms(spent[Spent::Comparing as usize])),
        making_ms = format_args!("{:.2}", ms(spent[Spent::Making as usize])),
        "records the title copied into its placed descriptor heaps, a frame"
    );
}

/// What rounds keep of one heap: the pages last looked at, whether the
/// write log cannot answer for the heap's memory, the record each mirrored
/// slot held when last looked at, and the slots whose new record was left
/// to the draws, each with the frame it was found in, oldest first.
#[derive(Debug, Default)]
pub struct Seen {
    /// Per page of the heap: the write log's stamp it was last looked at
    /// after.
    notes: Notes,
    /// Whether the write log cannot answer for the heap's memory.
    unwatched: bool,
    /// Per mirrored slot, the key of the record it held when last looked
    /// at; 0 for none.
    last: Vec<u64>,
    /// The slots of constant and placed views whose new records wait for a
    /// draw, by the frame they were found in, oldest first.
    waiting: VecDeque<(u64, Vec<u32>)>,
}

impl Seen {
    /// The runs of `[from, to)` written since they were last looked at;
    /// the whole range when the write log cannot answer, from then on.
    fn stale(&mut self, (from, to): (u64, u64)) -> Vec<(u64, u64)> {
        if !self.unwatched {
            let _caller = ravana_watch::ask::asking_for("round");
            let mut written = Vec::new();
            let asked = ravana_watch::ask::query(
                usize::try_from(from).unwrap_or(0),
                usize::try_from(to).unwrap_or(0),
                true,
                &mut written,
            );
            if let Some(now) = asked {
                return self.written_since((from, to), &written, now);
            }
            self.unwatched = true;
            if !UNWATCHED_SAID.swap(true, Ordering::Relaxed) {
                tracing::warn!(target: "d3d12", from = format_args!("{from:#x}"), "the write log cannot answer for a placed descriptor heap's memory: it is looked at whole each submission");
            }
        }
        vec![(from, to)]
    }

    /// The runs of the heap's range `[from, to)` whose pages the write
    /// log's stamps `written` (page, stamp), answered at `now`, show
    /// written since they were last looked at, those pages then noted
    /// looked at; the notes hold every page of the range from first use, so
    /// a page no write touched since stays out. With `RAVANA_ROUND_PARTS`,
    /// a page looked at before gives only its 4 KiB parts written since
    /// then, cut as title copies cut their stale runs.
    pub fn written_since(
        &mut self,
        (from, to): (u64, u64),
        written: &[(u64, u64)],
        now: u64,
    ) -> Vec<(u64, u64)> {
        if from >= to {
            return Vec::new();
        }
        let pages = usize::try_from((to - 1) / NOTE_PAGE - from / NOTE_PAGE + 1).unwrap_or(0);
        if self.notes.taken.len() < pages {
            self.notes.taken.resize(pages, 0);
        }
        let runs = self
            .notes
            .stale((from, to), (from, to), written, now, false);
        let runs = if ROUND_PARTS.on() && !self.notes.again.is_empty() {
            let reading = ravana_watch::reading();
            let masks: Vec<u16> = self
                .notes
                .again
                .iter()
                .map(|&(page, taken)| reading.parts_after(page, taken))
                .collect();
            crate::memory::copy::cut_to_parts(runs, &self.notes.again, &masks)
        } else {
            runs
        };
        runs.iter().map(|run| (run.from, run.to)).collect()
    }

    /// The slots of `shape` from `first` whose record in `bytes`, which
    /// hold those slots whole from `first` on, is not the one last seen,
    /// with the new record's key, 0 for none; the last seen ones become
    /// these, made room for on first use.
    pub fn changed(&mut self, shape: Shape, first: u32, bytes: &[u8]) -> Vec<(u32, u64)> {
        self.fit(shape.count);
        changed_records(shape, first, bytes, &mut self.last)
    }

    /// As [`Seen::changed`] for the records' keys `keys`, those of the
    /// slots from `first` on, of a heap of `count` mirrored slots.
    pub fn changed_keys(&mut self, count: u32, first: u32, keys: &[u64]) -> Vec<(u32, u64)> {
        self.fit(count);
        changed_against(first, keys, &mut self.last)
    }

    /// Makes room for the last seen records of `count` mirrored slots,
    /// first use.
    fn fit(&mut self, count: u32) {
        let count = usize::try_from(count).unwrap_or(0);
        if self.last.len() < count {
            self.last.resize(count, 0);
        }
    }

    /// Puts `slots`, found in `frame`, to wait for a draw.
    pub fn wait(&mut self, frame: u64, slots: Vec<u32>) {
        self.waiting.push_back((frame, slots));
    }

    /// Takes the slots that have waited 4 frames or more by `frame`, in
    /// order, each once.
    pub fn take_waited(&mut self, frame: u64) -> Vec<u32> {
        let mut done = Vec::new();
        while self
            .waiting
            .front()
            .is_some_and(|&(found, _)| found + WAIT_FRAMES <= frame)
        {
            if let Some((_, slots)) = self.waiting.pop_front() {
                done.extend(slots);
            }
        }
        done.sort_unstable();
        done.dedup();
        done
    }
}

/// A heap's slots as a round looks at them: where slot 0 lies, the bytes
/// between slots and how many are mirrored on the card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shape {
    /// The address of slot 0.
    pub start: u64,
    /// The bytes between slots.
    pub step: u64,
    /// The slots mirrored.
    pub count: u32,
}

impl Shape {
    /// The address past the last mirrored slot.
    pub const fn end(self) -> u64 {
        self.start + self.step * self.count as u64
    }

    /// The slots `[from, to)` of memory touches, whole: the first and the
    /// one past the last, within the mirrored slots; none outside them.
    pub fn slots(self, (from, to): (u64, u64)) -> (u32, u32) {
        let (from, to) = (from.max(self.start), to.min(self.end()));
        if from >= to || self.step == 0 {
            return (0, 0);
        }
        let first = (from - self.start) / self.step;
        let last = (to - self.start).div_ceil(self.step);
        (
            u32::try_from(first).unwrap_or(u32::MAX),
            u32::try_from(last).unwrap_or(u32::MAX).min(self.count),
        )
    }
}

/// The slots of `shape` from `first` that hold a record, read from
/// `bytes`, which hold those slots whole from `first` on.
pub fn with_records(shape: Shape, first: u32, bytes: &[u8]) -> Vec<(u32, bool)> {
    let step = usize::try_from(shape.step).unwrap_or(0).max(4);
    (first..)
        .zip(bytes.chunks_exact(step))
        .map(|(slot, words)| {
            let tag = words
                .first_chunk::<4>()
                .is_some_and(|tag| u32::from_le_bytes(*tag) == VIEW_TAG);
            (slot, tag)
        })
        .collect()
}

/// The key of the record a slot's bytes `words` hold, as a slot made from
/// it keeps it: `g` above `i`; 0 when they hold none.
fn key_of(words: &[u8]) -> u64 {
    let word = |at: usize| {
        words
            .get(at..at + 4)
            .and_then(|bytes| <[u8; 4]>::try_from(bytes).ok())
            .map_or(0, u32::from_le_bytes)
    };
    if word(0) == VIEW_TAG {
        u64::from(word(8)) << 32 | u64::from(word(4))
    } else {
        0
    }
}

/// The slots of `shape` from `first`, read from `bytes`, whose record's
/// words are not those `last` holds for them, spec 05 3.23 step 5.2, with
/// the new record's key, 0 for none; `last` takes the new keys. A slot past
/// `last` is passed by.
pub fn changed_records(
    shape: Shape,
    first: u32,
    bytes: &[u8],
    last: &mut [u64],
) -> Vec<(u32, u64)> {
    changed_against(first, &keys_of(shape, bytes), last)
}

/// The keys of the records in `bytes`, slot by slot of `shape`.
fn keys_of(shape: Shape, bytes: &[u8]) -> Vec<u64> {
    let step = usize::try_from(shape.step).unwrap_or(0).max(12);
    bytes.chunks_exact(step).map(key_of).collect()
}

/// The slots from `first` whose record's key in `keys` is not the one
/// `last` holds for it, with the new key; `last` takes the new keys. A
/// slot past `last` is passed by.
fn changed_against(first: u32, keys: &[u64], last: &mut [u64]) -> Vec<(u32, u64)> {
    let mut changed = Vec::new();
    for (slot, &key) in (first..).zip(keys) {
        let Some(seen) = usize::try_from(slot)
            .ok()
            .and_then(|slot| last.get_mut(slot))
        else {
            break;
        };
        if key != *seen {
            *seen = key;
            changed.push((slot, key));
        }
    }
    changed
}

/// Whether a round reads only the 4 KiB parts of a page written since it
/// last looked at the page: `RAVANA_ROUND_PARTS`, on unless 0.
static ROUND_PARTS: Flag = Flag::new("RAVANA_ROUND_PARTS", Rule::OnUnlessZero);

/// Whether rounds read and make their records in fine jobs, the spec's
/// `RAVANA_SYNC_FINE`: on unless 0, so a round of a dozen pages and a few
/// hundred slots spreads over the round's threads.
static SYNC_FINE: Flag = Flag::new("RAVANA_SYNC_FINE", Rule::OnUnlessZero);

/// The 64 KiB pages a thread reads and keys at a time: 2 in fine jobs,
/// else 8.
fn read_pages() -> u64 {
    if SYNC_FINE.on() { 2 } else { 8 }
}

/// The slots a thread makes at a time: 64 in fine jobs, else 256.
fn make_batch() -> usize {
    if SYNC_FINE.on() { 64 } else { 256 }
}

/// The pieces a round reads of the written runs `runs` of `shape`: slot
/// ranges of `pages` 64 KiB pages at most, each within its run.
pub fn pieces(shape: Shape, runs: &[(u64, u64)], pages: u64) -> Vec<(u32, u32)> {
    let mut pieces = Vec::new();
    for &(from, to) in runs {
        let mut at = from;
        while at < to {
            let end = ((at / NOTE_PAGE + pages) * NOTE_PAGE).min(to);
            let (first, last) = shape.slots((at, end));
            if first < last {
                pieces.push((first, last));
            }
            at = end;
        }
    }
    pieces
}

/// Whether rounds read a piece's records where they lie, each once, the
/// spec's `RAVANA_SYNC_IN_PLACE`: on unless 0. A copy of the piece first
/// and a pass over the copy were each a pass over all of it while the
/// submission waited for the round.
static SYNC_IN_PLACE: Flag = Flag::new("RAVANA_SYNC_IN_PLACE", Rule::OnUnlessZero);

/// The bytes of a view record a round reads in place.
const RECORD_BYTES: u64 = 32;

/// The keys of the records of slots `[first, last)` of `shape`, read from
/// title memory: where they lie, each once, for records of 32 bytes with
/// the switch on, those before a page that cannot be read kept; else from
/// a copy of the piece, none where a page of it cannot be read.
fn read_keys(shape: Shape, (first, last): (u32, u32)) -> Option<Vec<u64>> {
    let at = usize::try_from(shape.start + u64::from(first) * shape.step).ok()?;
    if shape.step == RECORD_BYTES && SYNC_IN_PLACE.on() {
        let mut keys = vec![0_u64; usize::try_from(last - first).ok()?];
        let read = ravana_sys::safe::record_keys(at, VIEW_TAG, &mut keys);
        keys.truncate(read);
        return Some(keys);
    }
    let length = usize::try_from(u64::from(last - first) * shape.step).ok()?;
    let mut bytes = vec![0_u8; length];
    ravana_sys::safe::read(at, &mut bytes).then(|| keys_of(shape, &bytes))
}

/// The keys of each of `pieces` of `shape`, in order, read over the
/// threads kept for rounds and this one; none for a piece that cannot be
/// read.
fn read_all(shape: Shape, pieces: &[(u32, u32)]) -> Vec<Option<Vec<u64>>> {
    let found: Vec<OnceLock<Vec<u64>>> = pieces.iter().map(|_| OnceLock::new()).collect();
    helpers::each(pieces.len(), &|index| {
        if let (Some(&piece), Some(place)) = (pieces.get(index), found.get(index))
            && let Some(keys) = read_keys(shape, piece)
        {
            let _ = place.set(keys);
        }
    });
    found.into_iter().map(OnceLock::into_inner).collect()
}

/// The slots of `pieces` of `shape` whose record's key is not the one
/// `seen` last saw, with the new key, 0 for none, in order of the pieces;
/// `seen` takes the new keys and the slots read count as looked at. With
/// `RAVANA_SYNC_COMPARE_AS_READ`, pieces of 32-byte records read in place
/// are compared by the threads that read them; else their keys are read
/// first, and compared here after.
fn compare(shape: Shape, pieces: &[(u32, u32)], seen: &mut Seen) -> Vec<(u32, u64)> {
    seen.fit(shape.count);
    if shape.step == RECORD_BYTES && SYNC_IN_PLACE.on() && COMPARE_AS_READ.on() {
        let (changed, looked) = changed_as_read(shape, pieces, &mut seen.last);
        tell(Told::Looked, looked);
        LOOKED.fetch_add(looked, Ordering::Relaxed);
        return changed;
    }
    let mut changed = Vec::new();
    for (&(first, last), keys) in pieces.iter().zip(read_all(shape, pieces)) {
        let Some(keys) = keys else {
            continue;
        };
        tell(Told::Looked, u64::from(last - first));
        LOOKED.fetch_add(u64::from(last - first), Ordering::Relaxed);
        changed.extend(seen.changed_keys(shape.count, first, &keys));
    }
    changed
}

/// The last seen keys of one piece a round compares as it reads: its first
/// slot and the keys of its slots from there.
type PieceKeys<'a> = (u32, Mutex<&'a mut [u64]>);

/// The slots of `pieces` of `shape`, of 32-byte records, whose key is not
/// the one `last` holds, with the new key, in order of slot, and the
/// records read: each piece read where it lies and compared by the thread
/// that reads it, over the threads kept for rounds and this one, its part
/// of `last` taking the new keys. A piece reaching into the one before it
/// starts where that one ends; a page that cannot be read ends its piece.
fn changed_as_read(
    shape: Shape,
    pieces: &[(u32, u32)],
    last: &mut [u64],
) -> (Vec<(u32, u64)>, u64) {
    let mut pieces = pieces.to_vec();
    pieces.sort_unstable();
    let parts = split_keys(&pieces, last);
    let found: Vec<OnceLock<(u64, Vec<u32>)>> = parts.iter().map(|_| OnceLock::new()).collect();
    helpers::each(parts.len(), &|index| {
        if let (Some((first, keys)), Some(place)) = (parts.get(index), found.get(index)) {
            let mut keys = keys.lock().unwrap_or_else(PoisonError::into_inner);
            let at = shape.start + u64::from(*first) * shape.step;
            let _ = place.set(compare_piece(at, &mut keys));
        }
    });
    let mut changed = Vec::new();
    let mut looked = 0;
    for ((first, keys), found) in parts.iter().zip(found) {
        let Some((read, places)) = found.into_inner() else {
            continue;
        };
        looked += read;
        let keys = keys.lock().unwrap_or_else(PoisonError::into_inner);
        for place in places {
            if let Some(&key) = usize::try_from(place).ok().and_then(|at| keys.get(at)) {
                changed.push((first + place, key));
            }
        }
    }
    (changed, looked)
}

/// `last` cut into the parts `pieces` read, each with its first slot, in
/// order: a piece reaching into the one before it starts where that one
/// ends, and one past `last` is cut at its end.
fn split_keys<'a>(pieces: &[(u32, u32)], last: &'a mut [u64]) -> Vec<PieceKeys<'a>> {
    let mut parts = Vec::with_capacity(pieces.len());
    let mut rest = last;
    let mut at = 0_u32;
    for &(first, end) in pieces {
        let first = first.max(at);
        let past = u32::try_from(rest.len())
            .unwrap_or(u32::MAX)
            .saturating_add(at);
        let end = end.min(past);
        if first >= end {
            continue;
        }
        let skip = usize::try_from(first - at).unwrap_or(usize::MAX);
        let take = usize::try_from(end - first).unwrap_or(usize::MAX);
        let Some((_, tail)) = std::mem::take(&mut rest).split_at_mut_checked(skip) else {
            break;
        };
        let Some((mine, tail)) = tail.split_at_mut_checked(take) else {
            break;
        };
        parts.push((first, Mutex::new(mine)));
        rest = tail;
        at = end;
    }
    parts
}

thread_local! {
    /// The places a compare found in the last piece this thread read.
    static PLACES: RefCell<Vec<u32>> = const { RefCell::new(Vec::new()) };
}

/// Compares the 32-byte records at title address `at`, one for each of
/// `keys`, with them: the records read and the places among them whose key
/// changed, in order, `keys` taking the new ones.
fn compare_piece(at: u64, keys: &mut [u64]) -> (u64, Vec<u32>) {
    let Ok(at) = usize::try_from(at) else {
        return (0, Vec::new());
    };
    PLACES.with_borrow_mut(|places| {
        if places.len() < keys.len() {
            places.resize(keys.len(), 0);
        }
        let (read, found) = ravana_sys::safe::changed_keys(at, VIEW_TAG, keys, places);
        let found = places.get(..found).map_or_default(<[u32]>::to_vec);
        (u64::try_from(read).unwrap_or(u64::MAX), found)
    })
}

/// Whether a new record of `slot` is left to the draws in `frame`: a draw
/// made or read it through a table within 8 frames, spec 05 3.16.
pub fn left_to_draws(stamps: &Stamps, slot: u32, frame: u64) -> bool {
    let stamp = stamps.of(slot);
    stamp != 0 && now(frame).wrapping_sub(stamp & !READ) & !READ <= LEFT_FRAMES
}

/// Whether a record's key names a constant or a placed view, which waits
/// for a draw.
const fn waits_for_a_draw(key: u64) -> bool {
    matches!(key >> 62, 1 | 2)
}

/// Makes `slots` of `title` again on `card`, on `host`, not for a draw,
/// in batches of [`make_batch`] over the threads kept for rounds and this
/// one.
fn make_all(host: &Host, title: &DescriptorHeap, card: &PcHeap, slots: &[u32]) {
    let batches: Vec<&[u32]> = slots.chunks(make_batch()).collect();
    helpers::each(batches.len(), &|batch| {
        for &slot in batches.get(batch).copied().unwrap_or_default() {
            pc::rebuild_slot(host, card, title, slot, false);
        }
    });
}

/// Looks at the slots of `title` on the pages written since the round
/// before, in `frame`, on `host`, spec 05 3.23: each record not the one
/// last seen is made again on `card`, unless it is a draw's table's,
/// which the draw makes, one of `told_tables`, the game's fills told, or
/// a constant or placed view's, which waits 4 frames for a draw; then
/// made, with those that waited, unless a draw reads them through a table
/// by then. Each slot found with a new record is named with its image
/// handle where slots name them; a heap with an image is looked at whole,
/// each such slot marked in it, `marked` set where any was. Whether any
/// was made.
fn round_of(
    host: &Host,
    (title, card): (&DescriptorHeap, &PcHeap),
    frame: u64,
    (told_tables, marked): (&mut FillTables, &mut bool),
) -> bool {
    let mirrored = title.count().min(card.sizing().mirrored);
    let image = title.image();
    let shape = Shape {
        start: title.start() as u64,
        step: u64::from(title.increment()),
        count: if image.is_some() {
            title.count()
        } else {
            mirrored
        },
    };
    if shape.step == 0 || shape.count == 0 {
        return false;
    }
    let state = heap_pass::state_of(title);
    let tabled = |slot: u32| {
        state
            .as_ref()
            .is_some_and(|state| left_to_draws(&state.stamps, slot, frame))
    };
    let asking = Instant::now();
    let mut seen = title.seen();
    let runs = seen.stale((shape.start, shape.end()));
    let waited = seen.take_waited(frame);
    let runs = if told_tables.seen {
        runs
    } else {
        if let Some(image) = image {
            *marked |= image.tables(&told_tables.before);
        }
        left_to_their_draws(shape, runs, &told_tables.before)
    };
    spend(Spent::Asking, asking);
    let mut make = Vec::new();
    for slot in waited.into_iter().filter(|&slot| slot < mirrored) {
        if tabled(slot) {
            tell(Told::Left, 1);
        } else {
            make.push(slot);
            tell(Told::WaitedMade, 1);
        }
    }
    let mut waiting = Vec::new();
    let comparing = Instant::now();
    tell(Told::Pages, distinct_pages(&runs));
    let pieces = pieces(shape, &runs, read_pages());
    let changed = compare(shape, &pieces, &mut seen);
    drop(seen);
    if let Some(images) = super::image_handles::active() {
        images.round_changed(title, &changed);
    }
    if let Some(buffers) = super::buffer_handles::active() {
        buffers.round_changed(title, &changed);
    }
    let changed = match image {
        Some(image) => {
            *marked |= image.changed(&changed);
            changed
                .into_iter()
                .filter(|&(slot, _)| slot < mirrored)
                .collect()
        }
        None => changed,
    };
    told_tables.after_reads();
    let (left, changed) = leave_told(changed, &told_tables.slots(shape));
    super::fills::left(left);
    for (slot, key) in changed {
        if state.is_some() && key != 0 {
            if tabled(slot) {
                tell(Told::Left, 1);
                continue;
            }
            if waits_for_a_draw(key) {
                waiting.push(slot);
                continue;
            }
        }
        if key == 0 && !card.shows(slot) {
            continue;
        }
        make.push(slot);
        tell(Told::Made, 1);
    }
    spend(Spent::Comparing, comparing);
    tell(
        Told::Waiting,
        u64::try_from(waiting.len()).unwrap_or(u64::MAX),
    );
    if !waiting.is_empty() {
        title.seen().wait(frame, waiting);
    }
    let making = Instant::now();
    make_all(host, title, card, &make);
    spend(Spent::Making, making);
    ASKED.fetch_add(
        u64::try_from(make.len()).unwrap_or(u64::MAX),
        Ordering::Relaxed,
    );
    !make.is_empty()
}

/// The 64 KiB pages the sorted `runs` touch, each counted once.
fn distinct_pages(runs: &[(u64, u64)]) -> u64 {
    let mut counted = 0;
    let mut last = None;
    for &(from, to) in runs.iter().filter(|&&(from, to)| from < to) {
        let (first, end) = (from / NOTE_PAGE, (to - 1) / NOTE_PAGE);
        let first = last.map_or(first, |last: u64| first.max(last + 1));
        if first <= end {
            counted += end - first + 1;
        }
        last = Some(last.map_or(end, |last| last.max(end)));
    }
    counted
}

/// The written runs `runs` of `shape` less the slots of the tables the
/// game's fills told since the last round, `described` by address and slot
/// count, which the draws that read them make (`super::fills`); those
/// slots counted.
fn left_to_their_draws(
    shape: Shape,
    runs: Vec<(u64, u64)>,
    described: &[(u64, u32)],
) -> Vec<(u64, u64)> {
    if described.is_empty() || runs.is_empty() {
        return runs;
    }
    let tables: Vec<(u64, u64)> = described
        .iter()
        .map(|&(at, count)| (at, at + u64::from(count) * shape.step))
        .filter(|&(from, to)| to > shape.start && from < shape.end())
        .collect();
    let (left, bytes) = super::fills::cut(&runs, &tables);
    super::fills::left(bytes / shape.step.max(1));
    left
}

/// Runs a round on `host` over every placed shader-visible heap with a
/// card side, before a submission's lists run, leaving to their draws the
/// slots of the tables the game's fills told since the round before when
/// rounds do so; the first slot made is said once, with the slots looked
/// at so far, and the rounds' line is given to the meter. Where it marked
/// slots in a heap's image, the images are told, for the pass their marks
/// go in.
pub fn round(host: &Host) {
    if !SPEAKING.swap(true, Ordering::Relaxed) {
        crate::output::meter::add_speaker(speak);
    }
    let frame = crate::frames_begun();
    let mut tables = FillTables::begin();
    let mut asked = false;
    let mut marked = false;
    heap::each_visible(|title| {
        if !title.placed() {
            return;
        }
        if let Some(card) = title.made_card_side() {
            asked |= round_of(host, (title, &card), frame, (&mut tables, &mut marked));
        }
    });
    tables.end();
    if marked {
        super::heap_image::round_marked(host);
    }
    if asked && !FIRST_SAID.swap(true, Ordering::Relaxed) {
        tracing::info!(
            target: "d3d12",
            looked = LOOKED.load(Ordering::Relaxed),
            asked = ASKED.load(Ordering::Relaxed),
            "the title's own writes into its placed descriptor heaps are followed at each submission"
        );
    }
    heap::make_copied(host);
}

/// Slots rounds looked at, and slots they made again on the card.
pub fn counts() -> (u64, u64) {
    (
        LOOKED.load(Ordering::Relaxed),
        ASKED.load(Ordering::Relaxed),
    )
}

#[cfg(test)]
mod tests;
