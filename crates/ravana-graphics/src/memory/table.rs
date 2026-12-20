//! The tables of copies. Buffer objects register their ranges as the
//! title makes them, keyed by start address and the object, as several
//! may share a start; a range is found in the buffer object holding it
//! that starts last at or before it, looking back at no more than 64
//! entries, and that object's
//! copy is made when first asked for. Memory outside buffer objects is
//! copied in windows: from the ask's start rounded down to a 4 MiB line
//! to its end rounded up to one; a window stood idle long enough, held by
//! the table alone, goes at the sweep, and its memory is copied again at
//! its next use. A window is made by one thread with no lock of the table
//! held, those asking for it meanwhile waiting for it alone, as making it
//! may wait for the card. A copy is made only when the PC's memory has room for it
//! as the room's account says; otherwise it waits and is made at a later
//! ask. Every change of the buffer table moves a change counter. A range
//! in the title's graphics heap fed on the card is the heap's one copy,
//! `super::feed`, whatever buffer objects lie there, and one in a buffer
//! object the processor writes and the card reads is that object's copy,
//! `super::uploaded`. Each change of what a lookup answers moves a count
//! of the answers' moves, kept also against each 64 KiB region of title
//! memory the change touches, by a hash of the region into 65,536 places;
//! a buffer object made or forgotten moves it over its memory and up to
//! the end of any object holding its start that lookups look back over
//! with it, a change of the fed heap moves it everywhere. A move is kept
//! against its regions before the count takes its value, so a reader that
//! sees the count at a value sees every move up to it, and an answer found
//! standing by its regions at that value may be kept from it on. The moves
//! over ranges are kept too, the newest 4,096, for a reader that looks
//! again only where answers moved. An answer kept since a
//! count stands while it stands, and with `RAVANA_ANSWERS_BY_REGION=1`
//! while no move came over the regions of its own memory; a line a second
//! tells the answers kept by their regions alone and, with
//! `RAVANA_ANSWERS_BY_REGION_CHECK=1`, those found again and those that
//! differed. A copy that cannot be made for a take or a read-back object
//! for want of memory moves the answers over its memory, as the next ask
//! may make it.

use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, OnceLock, PoisonError, RwLock};

use ravana_core::switches::{Flag, Rule};

use super::copy::Copy;
use super::factory::{self, Kind};
use crate::host::Host;

/// The grid windows are cut on.
pub const WINDOW: u64 = 4 << 20;

/// The entries looked back at for the buffer object holding a range.
const LOOK_BACK: usize = 64;

/// A buffer object's entry: where it ends and its copy, once made.
#[derive(Debug, Clone)]
struct Entry {
    /// The title address past its end.
    end: u64,
    /// Its copy, once asked for.
    copy: Option<Arc<Copy>>,
}

/// Buffer objects by (start, object).
type Buffers = BTreeMap<(u64, usize), Entry>;

/// Windows by (start, length).
type Windows = BTreeMap<(u64, u64), Arc<Copy>>;

/// The buffer objects.
static BUFFERS: LazyLock<RwLock<Buffers>> = LazyLock::new(|| RwLock::new(BTreeMap::new()));

/// The windows.
static WINDOWS: LazyLock<RwLock<Windows>> = LazyLock::new(|| RwLock::new(BTreeMap::new()));

/// Moved whenever the buffer table changes.
static CHANGES: AtomicU64 = AtomicU64::new(0);

/// The buffer table's changes so far.
pub fn changes() -> u64 {
    CHANGES.load(Ordering::SeqCst)
}

/// Moved right after every change of what [`find`] may answer for an
/// address is seen: buffer objects registered or forgotten, windows made
/// or let go, objects of the other classes made, released or leaving
/// their class, the fed heap made or ended.
static ANSWERS: AtomicU64 = AtomicU64::new(0);

/// The bits of a region of title memory whose answers' moves are kept
/// apart: 64 KiB.
const REGION_BITS: u32 = 16;

/// The places the regions' moves are kept in, a region hashed to one.
const PLACES: usize = 1 << 16;

/// A move over more regions than this is kept as a move everywhere.
const MOST_REGIONS: u64 = 4096;

/// For each place, the value [`ANSWERS`] took at the last move over a
/// region hashed there.
static OVER: [AtomicU64; PLACES] = [const { AtomicU64::new(0) }; PLACES];

/// The value [`ANSWERS`] took at the last move over all title memory.
static EVERYWHERE: AtomicU64 = AtomicU64::new(0);

/// The moves of the answers over ranges of title memory, and the value of
/// the newest let out of them; locked as [`ANSWERS`] moves, so a reader
/// of both under the lock misses none.
static MOVES: Mutex<Moves> = Mutex::new(Moves {
    kept: VecDeque::new(),
    lost: 0,
});

/// The most moves over ranges kept.
const MOVES_KEPT: usize = 4096;

/// The moves of the answers over ranges of title memory, oldest first.
#[derive(Debug)]
struct Moves {
    /// Each move's value of [`ANSWERS`], its start and its bytes.
    kept: VecDeque<(u64, u64, u64)>,
    /// The value of the newest move let out of them, 0 for none.
    lost: u64,
}

/// The moves locked.
fn moves() -> std::sync::MutexGuard<'static, Moves> {
    MOVES.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The place region `region` is kept in.
fn place(region: u64) -> usize {
    usize::try_from(region.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> (64 - PLACES.trailing_zeros()))
        .unwrap_or(0)
}

/// The first and last regions `[start, start + length)` touches.
fn regions(start: u64, length: u64) -> (u64, u64) {
    let last = start.saturating_add(length.max(1) - 1);
    (start >> REGION_BITS, last >> REGION_BITS)
}

/// The moves of the answers over all memory since the buffer pass's line
/// last took them.
static MOVES_EVERYWHERE: AtomicU64 = AtomicU64::new(0);

/// Notes that what [`find`] answers may have changed anywhere, right after
/// the change is seen, which it orders before itself; counted. The move
/// over all memory is kept before the count takes its value, so a reader
/// that sees the count at a value sees every move up to it.
pub fn answers_moved() {
    let _moves = moves();
    let moved = ANSWERS.load(Ordering::Acquire) + 1;
    EVERYWHERE.fetch_max(moved, Ordering::Release);
    MOVES_EVERYWHERE.fetch_add(1, Ordering::Relaxed);
    ANSWERS.store(moved, Ordering::Release);
}

/// The moves of the answers over all memory since the last take, those
/// over more regions than are kept apart among them.
pub fn moves_everywhere() -> u64 {
    MOVES_EVERYWHERE.swap(0, Ordering::Relaxed)
}

/// Notes that what [`find`] answers may have changed for title memory
/// within `[start, start + length)` alone, right after the change is
/// seen: a move of the answers, kept against each region the range
/// touches and among the moves over ranges, or everywhere for a range over
/// more than `MOST_REGIONS` (4096). The move is kept before the count
/// takes its value, so a reader that sees the count at a value sees every
/// move up to it against its regions.
pub fn answers_moved_over(start: u64, length: u64) {
    let mut kept = moves();
    let moved = ANSWERS.load(Ordering::Acquire) + 1;
    let (first, last) = regions(start, length);
    if last - first >= MOST_REGIONS {
        EVERYWHERE.fetch_max(moved, Ordering::Release);
        MOVES_EVERYWHERE.fetch_add(1, Ordering::Relaxed);
        ANSWERS.store(moved, Ordering::Release);
        return;
    }
    for region in first..=last {
        OVER[place(region)].fetch_max(moved, Ordering::Release);
    }
    kept.kept.push_back((moved, start, length));
    if kept.kept.len() > MOVES_KEPT
        && let Some((oldest, ..)) = kept.kept.pop_front()
    {
        kept.lost = kept.lost.max(oldest);
    }
    ANSWERS.store(moved, Ordering::Release);
}

/// The ranges of title memory the answers moved over since the move whose
/// value was `since`, as `(start, bytes)`, oldest first, and the value of
/// the newest move now; none in place of the ranges when a move over all
/// memory came since, or one over a range was let out of those kept, so
/// a reader must look everywhere.
pub fn moves_since(since: u64) -> (Option<Vec<(u64, u64)>>, u64) {
    let moves = moves();
    let now = ANSWERS.load(Ordering::Acquire);
    if EVERYWHERE.load(Ordering::Acquire) > since || moves.lost > since {
        return (None, now);
    }
    let ranges = moves
        .kept
        .iter()
        .filter(|&&(moved, ..)| moved > since)
        .map(|&(_, start, bytes)| (start, bytes))
        .collect();
    (Some(ranges), now)
}

/// [`answers_moved_over`] for the title memory `[start, end)` given as
/// processor addresses.
pub fn answers_moved_between(start: usize, end: usize) {
    let (Ok(start), Ok(end)) = (u64::try_from(start), u64::try_from(end)) else {
        answers_moved();
        return;
    };
    answers_moved_over(start, end.saturating_sub(start));
}

/// The last move of the answers that may have changed what [`find`]
/// answers for `[start, start + length)`: over all memory or over a region
/// the range touches; the last of all for a range over more regions than
/// are kept apart.
pub fn answers_over(start: u64, length: u64) -> u64 {
    let (first, last) = regions(start, length);
    if last - first >= MOST_REGIONS {
        return answers();
    }
    (first..=last).fold(EVERYWHERE.load(Ordering::Acquire), |moved, region| {
        moved.max(OVER[place(region)].load(Ordering::Acquire))
    })
}

/// Whether answers are trusted while no move came over their own memory:
/// `RAVANA_ANSWERS_BY_REGION`, on unless 0.
#[cfg_attr(
    test,
    expect(
        dead_code,
        reason = "tests keep answers by region only as each test says"
    )
)]
static ANSWERS_BY_REGION: Flag = Flag::new("RAVANA_ANSWERS_BY_REGION", Rule::OnUnlessZero);

/// Whether an answer kept by its regions alone is found again and
/// compared: `RAVANA_ANSWERS_BY_REGION_CHECK`, only with 1.
#[cfg_attr(
    test,
    expect(
        dead_code,
        reason = "tests check answers by region only as each test says"
    )
)]
static ANSWERS_BY_REGION_CHECK: Flag = Flag::new("RAVANA_ANSWERS_BY_REGION_CHECK", Rule::OnlyIfOne);

#[cfg(test)]
thread_local! {
    /// The finds asked of the table on this thread, for the tests.
    static FINDS_TESTED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// The finds asked of the table on this thread so far, for the tests.
#[cfg(test)]
pub(crate) fn finds_tested() -> u64 {
    FINDS_TESTED.get()
}

#[cfg(test)]
thread_local! {
    /// What the tests take [`by_region`] and [`checks_by_region`] to say on
    /// their thread.
    pub(crate) static BY_REGION_TESTED: std::cell::Cell<(bool, bool)> =
        const { std::cell::Cell::new((false, false)) };
}

/// Whether answers are trusted while no move came over their own memory,
/// `RAVANA_ANSWERS_BY_REGION=1`; in tests only as the test on the thread
/// says.
pub fn by_region() -> bool {
    #[cfg(test)]
    {
        BY_REGION_TESTED.get().0
    }
    #[cfg(not(test))]
    {
        ANSWERS_BY_REGION.on()
    }
}

/// Whether an answer kept by its regions alone is found again and
/// compared, `RAVANA_ANSWERS_BY_REGION_CHECK=1`; in tests only as the test
/// on the thread says.
pub fn checks_by_region() -> bool {
    #[cfg(test)]
    {
        BY_REGION_TESTED.get().1
    }
    #[cfg(not(test))]
    {
        ANSWERS_BY_REGION_CHECK.on()
    }
}

/// How an answer kept since the answers' moves were at a value stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kept {
    /// The answers moved: it may be another now.
    Moved,
    /// No move came since.
    Still,
    /// Moves came, none over the regions of its memory.
    ByRegion,
}

/// How an answer for `[start, start + length)` found after the answers'
/// moves were `at` stands: still, while none came since; by its regions,
/// with `RAVANA_ANSWERS_BY_REGION=1`, while none came over its memory,
/// but at an allotment's address, whose copy changes with no move; else
/// moved.
pub fn kept(at: u64, memory: (u64, u64)) -> Kept {
    kept_with(at, memory, by_region())
}

/// [`kept`] with the answers trusted by their regions or not as
/// `by_region` says, read once by a caller that keeps many answers.
pub fn kept_with(at: u64, (start, length): (u64, u64), by_region: bool) -> Kept {
    if answers() == at {
        Kept::Still
    } else if by_region && !super::allotted::holds(start) && answers_over(start, length) <= at {
        Kept::ByRegion
    } else {
        Kept::Moved
    }
}

/// Answers kept by their regions alone and used, those found again, and
/// those a check found to differ, by [`USED`], [`CHECKED`] and
/// [`DIFFERED`].
static REGION_COUNTS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// The place in [`REGION_COUNTS`] of answers kept by their regions alone
/// and used.
const USED: usize = 0;

/// The place in [`REGION_COUNTS`] of those found again.
const CHECKED: usize = 1;

/// The place in [`REGION_COUNTS`] of those a check found to differ.
const DIFFERED: usize = 2;

thread_local! {
    /// This thread's counts not yet added to [`REGION_COUNTS`].
    static REGION_HELD: crate::output::tally::Held<3> = const { crate::output::tally::Held::new() };
}

#[cfg(test)]
thread_local! {
    /// What this thread counted, for the tests.
    static REGION_COUNTED: std::cell::Cell<[u64; 3]> = const { std::cell::Cell::new([0; 3]) };
}

/// Whether the regions' line was given to the meter.
static REGION_SPEAKING: AtomicBool = AtomicBool::new(false);

/// Differences said so far.
static REGION_SAID: AtomicU64 = AtomicU64::new(0);

/// Counts one at `which` of [`REGION_COUNTS`], the line given to the meter
/// the first time.
fn count_region(which: usize) {
    if !REGION_SPEAKING.load(Ordering::Relaxed) && !REGION_SPEAKING.swap(true, Ordering::Relaxed) {
        crate::output::meter::add_speaker(speak_regions);
    }
    crate::output::tally::add(&REGION_HELD, &REGION_COUNTS, which);
    #[cfg(test)]
    REGION_COUNTED.with(|counted| {
        let mut now = counted.get();
        now[which] += 1;
        counted.set(now);
    });
}

/// What this thread counted so far: answers kept by their regions alone
/// and used, found again, and found to differ, for the tests.
#[cfg(test)]
pub(crate) fn region_counted() -> [u64; 3] {
    REGION_COUNTED.get()
}

/// An answer kept by its regions alone was used.
pub fn region_used() {
    count_region(USED);
}

/// An answer kept by its regions alone for `[start, start + length)` was
/// found again: `same` when the one found is the one kept; a difference
/// counted and said, 16 times at most.
pub fn region_checked(same: bool, (start, length): (u64, u64)) {
    count_region(CHECKED);
    if same {
        return;
    }
    count_region(DIFFERED);
    if REGION_SAID.fetch_add(1, Ordering::Relaxed) < 16 {
        tracing::warn!(target: "d3d12", start = format_args!("{start:#x}"), length, "an answer kept by its regions differs from the one the table gives now");
    }
}

/// The regions' line each meter second: answers kept by their regions
/// alone and used a frame, those found again and those that differed.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's counts are far below 2^52"
)]
fn speak_regions(frames: u64, _long: bool) {
    let frames = frames.max(1) as f64;
    let [used, checked, differed] = REGION_COUNTS
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed));
    if used + checked == 0 {
        return;
    }
    tracing::info!(target: "d3d12", used = format_args!("{:.1}", used as f64 / frames), checked, differed, "answers of the memory table kept by their regions alone, a frame (RAVANA_ANSWERS_BY_REGION)");
}

/// The moves of what [`find`] answers so far, read before an answer kept
/// since is trusted: an answer kept while this stands is still the one
/// [`find`] gives.
pub fn answers() -> u64 {
    ANSWERS.load(Ordering::Acquire)
}

/// Copies that waited for room in the PC's memory so far.
static WAITED: AtomicU64 = AtomicU64::new(0);

/// Whether the PC's memory has room for a copy of `size` bytes, the room's
/// account taking them when it has; a copy that waits is counted and
/// said, the first time and at powers of two.
fn room_for(size: u64) -> bool {
    if crate::resource::room::take_pc(size) {
        return true;
    }
    let waited = WAITED.fetch_add(1, Ordering::Relaxed) + 1;
    if waited.is_power_of_two() {
        let [_, pc] = crate::resource::room::accounts();
        tracing::info!(target: "d3d12", waited, kib = size >> 10, pc_mib = pc.0 >> 20, pc_line_mib = pc.1 >> 20, short = crate::resource::room::short(), "a copy of title memory waits for room in the PC's memory");
    }
    false
}

/// How many copies of buffer objects there are and their bytes, then the
/// same for windows.
pub fn totals() -> [(u64, u64); 2] {
    let buffers = BUFFERS.read().unwrap_or_else(PoisonError::into_inner);
    let copies = buffers.values().filter_map(|entry| entry.copy.as_ref());
    let objects = copies.fold((0, 0), |(count, bytes), copy| {
        (count + 1, bytes + copy.buffer().size)
    });
    drop(buffers);
    let windows = WINDOWS.read().unwrap_or_else(PoisonError::into_inner);
    let windows = windows.values().fold((0, 0), |(count, bytes), copy| {
        (count + 1, bytes + copy.buffer().size)
    });
    [objects, windows]
}

/// Registers the buffer object `object` over `[start, start + width)`.
pub fn register(start: u64, width: u64, object: usize) {
    let mut buffers = BUFFERS.write().unwrap_or_else(PoisonError::into_inner);
    CHANGES.fetch_add(1, Ordering::SeqCst);
    let end = start.saturating_add(width);
    buffers.insert((start, object), Entry { end, copy: None });
    let reach = reach(&buffers, start, end);
    answers_moved_over(start, reach - start);
}

/// Forgets the buffer object `object` at `start`; lists and slots that
/// hold its copy keep it until they let go.
pub fn unregister(start: u64, object: usize) {
    let mut buffers = BUFFERS.write().unwrap_or_else(PoisonError::into_inner);
    CHANGES.fetch_add(1, Ordering::SeqCst);
    let Some(entry) = buffers.remove(&(start, object)) else {
        return;
    };
    let reach = reach(&buffers, start, entry.end);
    answers_moved_over(start, reach - start);
}

/// The title address past the last whose lookup a buffer object at
/// `start` ending at `end`, made or forgotten, may change: its own end, or
/// that of an object holding `start` among the entries a lookup from
/// there looks back over, one more for an entry that comes back into
/// view, as such a lookup's look-back shifts by the object.
fn reach(buffers: &Buffers, start: u64, end: u64) -> u64 {
    buffers
        .range(..=(start, usize::MAX))
        .rev()
        .take(LOOK_BACK + 1)
        .map(|(_, entry)| entry.end)
        .filter(|&holds| holds > start)
        .fold(end.max(start.saturating_add(1)), u64::max)
}

/// The key of the buffer object in `buffers` holding `[address, end)`
/// that starts last at or before `address`, looking back at 64 entries at
/// most.
fn holder(buffers: &Buffers, address: u64, end: u64) -> Option<(u64, usize)> {
    buffers
        .range(..=(address, usize::MAX))
        .rev()
        .take(LOOK_BACK)
        .find(|(_, entry)| entry.end >= end)
        .map(|(&key, _)| key)
}

/// Whether a buffer object the device made a resource for shares a byte
/// with `[start, end)`, looking back at 64 entries at most.
pub fn meets_buffer(start: u64, end: u64) -> bool {
    let buffers = BUFFERS.read().unwrap_or_else(PoisonError::into_inner);
    buffers
        .range(..(end, 0))
        .rev()
        .take(LOOK_BACK)
        .any(|(&(at, _), entry)| at < end && entry.end > start)
}

/// The extents `(start, end)` of the buffer objects sharing a byte with
/// `[start, end)`, looking back at 64 entries at most, in order, objects of
/// one extent given once, as the table answers them all from one copy.
pub fn extents_meeting(start: u64, end: u64) -> Vec<(u64, u64)> {
    let mut found: Vec<(u64, u64)> = {
        let buffers = BUFFERS.read().unwrap_or_else(PoisonError::into_inner);
        buffers
            .range(..(end, 0))
            .rev()
            .take(LOOK_BACK)
            .filter(|&(&(at, _), entry)| at < end && entry.end > start)
            .map(|(&(at, _), entry)| (at, entry.end))
            .collect()
    };
    found.sort_unstable();
    found.dedup();
    found
}

/// The buffer object holding `[address, address + length)`, as its start,
/// end and object, without making a copy.
pub fn containing(address: u64, length: u64) -> Option<(u64, u64, usize)> {
    let end = address.checked_add(length.max(1))?;
    let buffers = BUFFERS.read().unwrap_or_else(PoisonError::into_inner);
    let key = holder(&buffers, address, end)?;
    buffers.get(&key).map(|entry| (key.0, entry.end, key.1))
}

/// The copy of the buffer object, of the buffer taken as the card's or of
/// the read-back object holding `[address, address + length)` when one was
/// made, the fed heap's for a range in it; never makes one.
pub fn peek(address: u64, length: u64) -> Option<Arc<Copy>> {
    if let Some(fed) = super::feed::copy_holding(address, length.max(1)) {
        return Some(Arc::clone(fed));
    }
    if let Some(object) = super::uploaded::copy_holding(address, length.max(1)) {
        return Some(object);
    }
    if let Some(taken) = super::taken::copy_holding(address, length.max(1)) {
        return Some(taken);
    }
    if let Some(read_back) = super::readbacks::copy_holding(address, length.max(1)) {
        return Some(read_back);
    }
    let end = address.checked_add(length.max(1))?;
    let buffers = BUFFERS.read().unwrap_or_else(PoisonError::into_inner);
    let key = holder(&buffers, address, end)?;
    buffers.get(&key).and_then(|entry| entry.copy.clone())
}

/// The copy [`find`] would give for `[address, address + length)` when
/// one was made: in the fed heap, its copy; inside a buffer object, a
/// buffer taken as the card's or a read-back object, its copy; outside,
/// the window holding the range; never makes one.
pub fn existing(address: u64, length: u64) -> Option<Arc<Copy>> {
    if let Some(fed) = super::feed::copy_holding(address, length.max(1)) {
        return Some(Arc::clone(fed));
    }
    if let Some(object) = super::uploaded::copy_holding(address, length.max(1)) {
        return Some(object);
    }
    if let Some(taken) = super::taken::copy_holding(address, length.max(1)) {
        return Some(taken);
    }
    if let Some(read_back) = super::readbacks::copy_holding(address, length.max(1)) {
        return Some(read_back);
    }
    let end = address.checked_add(length.max(1))?;
    {
        let buffers = BUFFERS.read().unwrap_or_else(PoisonError::into_inner);
        if let Some(key) = holder(&buffers, address, end) {
            return buffers.get(&key).and_then(|entry| entry.copy.clone());
        }
    }
    WINDOWS
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&window_of(address, end))
        .cloned()
}

/// The copy [`find`] would give for `[address, address + length)` when one
/// was made, an allotment's first, as [`find`] looks there first; never
/// makes one.
pub fn answering(address: u64, length: u64) -> Option<Arc<Copy>> {
    if let Some(allotted) = super::allotted::answer(address, length.max(1)) {
        return Some(allotted);
    }
    existing(address, length)
}

/// The window holding `[address, end)` on the grid: its start and length.
pub const fn window_of(address: u64, end: u64) -> (u64, u64) {
    let from = address / WINDOW * WINDOW;
    let to = end.div_ceil(WINDOW) * WINDOW;
    (from, to - from)
}

/// The copy for `[address, address + length)`, asked for the same way
/// every time: a length of 0 or 1 reads from the address to the end of
/// its copy. At a streamed buffer's allotment, the copy of the buffer
/// holding it (`super::allotted`). In the title's graphics heap while it
/// is fed, its one copy,
/// made and filled when there is none; inside a buffer object, a buffer
/// taken as the card's or a read-back object, its copy, made when it has
/// none, one in the alias pool with a copy on the card alone
/// (`super::owned`); outside, the window holding the range, made when
/// there is none.
/// `None` when the range overflows or no buffer can be made.
pub fn find(host: &Host, address: u64, length: u64) -> Option<Arc<Copy>> {
    #[cfg(test)]
    FINDS_TESTED.set(FINDS_TESTED.get() + 1);
    if let Some(allotted) = super::allotted::answer(address, length.max(1)) {
        return Some(allotted);
    }
    if let Some(fed) = super::feed::fed_for(host, address, length.max(1)) {
        return Some(fed);
    }
    if let Some(object) = super::uploaded::copy_for(host, address, length.max(1)) {
        return Some(object);
    }
    if let Some(taken) = super::taken::copy_for(host, address, length.max(1)) {
        return Some(taken);
    }
    if let Some(read_back) = super::readbacks::copy_for(host, address, length.max(1)) {
        return Some(read_back);
    }
    let end = address.checked_add(length.max(1))?;
    let found = {
        let buffers = BUFFERS.read().unwrap_or_else(PoisonError::into_inner);
        holder(&buffers, address, end)
            .map(|key| buffers.get(&key).and_then(|entry| entry.copy.clone()))
    };
    match found {
        None => return window(host, address, end),
        Some(Some(copy)) => return Some(copy),
        Some(None) => {}
    }
    let mut buffers = BUFFERS.write().unwrap_or_else(PoisonError::into_inner);
    CHANGES.fetch_add(1, Ordering::SeqCst);
    let Some(key) = holder(&buffers, address, end) else {
        drop(buffers);
        return window(host, address, end);
    };
    let entry = buffers.get_mut(&key)?;
    if let Some(copy) = &entry.copy {
        return Some(Arc::clone(copy));
    }
    let length = entry.end - key.0;
    if let Some(copy) = super::owned::made(host, key.0, length) {
        entry.copy = Some(Arc::clone(&copy));
        return Some(copy);
    }
    let size = length.div_ceil(super::copy::PAGE) * super::copy::PAGE;
    if !room_for(size) {
        return None;
    }
    let buffer = factory::make(host, Kind::Shared, size)?;
    crate::removal::name(&buffer.resource, || {
        format!(
            "copy of the title's buffer object at {:#x}, {length} bytes",
            key.0
        )
    });
    let copy = made(host, key.0, length, buffer, false);
    if size >= 16 << 20 {
        tracing::info!(target: "d3d12", start = format_args!("{:#x}", key.0), length, "a copy of a buffer object");
    } else {
        tracing::debug!(target: "d3d12", start = format_args!("{:#x}", key.0), length, "a copy of a buffer object");
    }
    entry.copy = Some(Arc::clone(&copy));
    Some(copy)
}

/// A copy of `length` bytes from `start` in `buffer`, a window when
/// `window`, given a card side when the card has room; one given a card
/// side waits for the card in the first-show meter until that side is
/// first sent to, as one without a side is shown from its PC buffer.
fn made(host: &Host, start: u64, length: u64, buffer: factory::Buffer, window: bool) -> Arc<Copy> {
    let card = super::card::grant(host, buffer.size, window);
    let sided = card.is_some();
    let copy =
        Arc::new_cyclic(|myself| Copy::new(start, length, (buffer, card), window, myself.clone()));
    if sided {
        super::meter::requested(copy.serial());
    }
    copy
}

/// The window holding `[address, end)`, made when there is none; its use
/// noted either way.
fn window(host: &Host, address: u64, end: u64) -> Option<Arc<Copy>> {
    let copy = window_copy(host, window_of(address, end))?;
    copy.touch(crate::resource::room::now_ms(), crate::queue::presents());
    Some(copy)
}

/// A window being made: the cell the thread making it fills, and the
/// threads asking for it meanwhile wait on.
type Making = Arc<OnceLock<Option<Arc<Copy>>>>;

/// The windows being made, by (start, length).
static MAKING: Mutex<BTreeMap<(u64, u64), Making>> = Mutex::new(BTreeMap::new());

/// The window `key` names, made when there is none: by one thread, with
/// no lock of the table held, as making its buffer and card side may wait
/// for the card a long while and every thread looking up a copy would
/// wait behind it, the threads asking for the same window meanwhile
/// waiting for that one alone; put in the table once made.
fn window_copy(host: &Host, key: (u64, u64)) -> Option<Arc<Copy>> {
    if let Some(copy) = WINDOWS
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&key)
    {
        return Some(Arc::clone(copy));
    }
    let cell = Arc::clone(
        MAKING
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(key)
            .or_default(),
    );
    let copy = cell.get_or_init(|| new_window(host, key)).clone();
    let mut making = MAKING.lock().unwrap_or_else(PoisonError::into_inner);
    if making
        .get(&key)
        .is_some_and(|kept| Arc::ptr_eq(kept, &cell))
    {
        making.remove(&key);
    }
    copy
}

/// The window `key` names, the one in the table when another thread put
/// it there since it was looked for, else made and put there: in the
/// card's mapped memory where it goes there, `super::mapped`, else in the
/// PC's; none when the PC's memory has no room for it or no buffer can be
/// made.
fn new_window(host: &Host, key: (u64, u64)) -> Option<Arc<Copy>> {
    if let Some(copy) = WINDOWS
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&key)
    {
        return Some(Arc::clone(copy));
    }
    let copy = if let Some(mapped) = super::mapped::window(host, key) {
        mapped
    } else {
        if !room_for(key.1) {
            return None;
        }
        let buffer = factory::make_for(host, Kind::Shared, key.1, crate::residency::Maker::Window)?;
        crate::removal::name(&buffer.resource, || {
            format!("window on title memory at {:#x}, {} bytes", key.0, key.1)
        });
        made(host, key.0, key.1, buffer, true)
    };
    WINDOWS
        .write()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(key, Arc::clone(&copy));
    answers_moved_over(key.0, key.1);
    super::uploaded::window_made(key.0, key.0.saturating_add(key.1));
    Some(copy)
}

/// The frames a window must also have stood idle before it goes.
const IDLE_FRAMES: u64 = 4;

/// How many times spec 03's term windows stand idle under 12 GiB of the
/// PC's memory free: a window let go after two seconds was as often as not
/// made again at the next look back, with two committed buffers, their
/// residency and mapping waits and a whole refresh, about ten a second in
/// the last story run.
const LONGER: u64 = 3;

/// How long windows stand idle before they go with `available` bytes of
/// the PC's memory free, spec 01 3.18: five minutes with 12 GiB or more;
/// under that three times spec 03's term, thirty seconds, fifteen under 4
/// GiB and six under 2 GiB.
pub const fn idle_ms(available: u64) -> u64 {
    if available >= 12 << 30 {
        return 300_000;
    }
    let term = if available >= 4 << 30 {
        10_000
    } else if available >= 2 << 30 {
        5_000
    } else {
        2_000
    };
    term * LONGER
}

/// Lets go of the windows idle `idle` milliseconds and four frames at time
/// `now` and frame `frame`, spec 01 3.18: those only the table holds, so no
/// list not yet reset, no slot, pass or submission reads or writes them,
/// each dropped on the releasing thread. The windows let go and their
/// bytes; a game that presents no frames has
/// none idle, and none has stood idle `idle` milliseconds before the clock
/// has run that long, a window asked for at its first millisecond among
/// them.
pub fn sweep_windows(now: u64, frame: u64, idle: u64) -> (u64, u64) {
    sweep_where(now, frame, idle, |_| true)
}

/// Lets go of the windows in the card's mapped memory idle `idle`
/// milliseconds and four frames at time `now` and frame `frame` that the
/// table alone holds, as the sweep does while the card is over its line,
/// so the textures that need the card have it back; they are made again
/// in the PC's memory at their next use. The windows let go and their
/// bytes.
pub fn sweep_mapped(now: u64, frame: u64, idle: u64) -> (u64, u64) {
    let mapped = super::mapped::keys();
    if mapped.is_empty() {
        return (0, 0);
    }
    sweep_where(now, frame, idle, |key| mapped.contains(key))
}

/// [`sweep_windows`] for the windows whose (start, length) `wanted` takes.
fn sweep_where(
    now: u64,
    frame: u64,
    idle: u64,
    wanted: impl Fn(&(u64, u64)) -> bool,
) -> (u64, u64) {
    let Some(before) = now.checked_sub(idle) else {
        return (0, 0);
    };
    let gone: Vec<Arc<Copy>> = {
        let mut windows = WINDOWS.write().unwrap_or_else(PoisonError::into_inner);
        let mut gone = Vec::new();
        windows.retain(|key, copy| {
            let idle = wanted(key)
                && Arc::strong_count(copy) == 1
                && copy.idle(before, frame, IDLE_FRAMES);
            if idle {
                gone.push(Arc::clone(copy));
            }
            !idle
        });
        gone
    };
    for copy in &gone {
        let (start, length) = copy.range();
        answers_moved_over(start, length);
    }
    let bytes = gone.iter().map(|copy| copy.range().1).sum();
    let count = u64::try_from(gone.len()).unwrap_or(u64::MAX);
    super::mapped::let_go(&gone);
    crate::resource::release::elsewhere(gone);
    (count, bytes)
}

/// Whether a window holds title address `address`.
pub fn has_window(address: u64) -> bool {
    let key = window_of(address, address.saturating_add(1));
    WINDOWS
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .contains_key(&key)
}

/// A side of a copy as a lost card's report tells it: where it starts on
/// the card, its bytes, the title memory it copies, start and length, and
/// which side it is.
pub type Side = (u64, u64, u64, u64, &'static str);

/// The PC and card sides of `copy`.
fn sides_of(copy: &Copy) -> Vec<Side> {
    let (start, length) = copy.range();
    let pc = copy.buffer();
    let mut sides = vec![(pc.gpu, pc.size, start, length, "PC side")];
    if let Some(card) = copy.card() {
        sides.push((card.card.gpu, card.card.size, start, length, "card side"));
    }
    sides
}

/// The copies of title memory nearest card address `address`, for the
/// report of a page the card faulted on, a line each: the side starting
/// nearest at or below it, with how far in the address lies and whether
/// inside it, and the side starting nearest above it, among the sides of
/// buffer objects' copies and of windows. A table another thread holds
/// is said to be busy, as the report may be made while it is held.
pub fn near(address: u64) -> Vec<String> {
    let (Ok(buffers), Ok(windows)) = (BUFFERS.try_read(), WINDOWS.try_read()) else {
        return vec![String::from(
            "the copies of title memory were busy, so none is named near it",
        )];
    };
    let sides: Vec<Side> = buffers
        .values()
        .filter_map(|entry| entry.copy.as_deref())
        .chain(windows.values().map(Arc::as_ref))
        .flat_map(sides_of)
        .collect();
    drop((buffers, windows));
    nearest(&sides, address)
}

/// The lines [`near`] gives for card address `address` among `sides`.
pub fn nearest(sides: &[Side], address: u64) -> Vec<String> {
    let below = sides
        .iter()
        .filter(|side| side.0 <= address)
        .max_by_key(|side| side.0);
    let above = sides
        .iter()
        .filter(|side| side.0 > address)
        .min_by_key(|side| side.0);
    let mut lines = vec![match below {
        Some(&(gpu, bytes, start, length, side)) => {
            let into = address - gpu;
            let place = if into < bytes {
                "inside it"
            } else {
                "past its end"
            };
            format!(
                "the copy of title memory nearest at or below it: the {side} of {start:#x}+{length:#x} at card address {gpu:#x}, {into:#x} in, {place}"
            )
        }
        None => String::from("no copy of title memory lies at or below it"),
    }];
    if let Some(&(gpu, _, start, length, side)) = above {
        lines.push(format!(
            "the copy nearest above it: the {side} of {start:#x}+{length:#x} at card address {gpu:#x}, {:#x} on, of {} sides in all",
            gpu - address,
            sides.len()
        ));
    }
    lines
}

/// How many buffer objects and windows the tables hold.
pub fn sizes() -> (usize, usize) {
    let buffers = BUFFERS.read().unwrap_or_else(PoisonError::into_inner).len();
    let windows = WINDOWS.read().unwrap_or_else(PoisonError::into_inner).len();
    (buffers, windows)
}
