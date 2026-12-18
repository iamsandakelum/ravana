//! Small announcements taken on the announcing thread's own lane
//! (`RAVANA_FEED_LANES`, on unless 0), where every announcement took the
//! feed's lock to cut its copies and the game's threads announcing
//! write-backs at once met on it. An announcement whose range in the heap
//! is at most 4 KiB takes its numbers from the counter every copy takes
//! one from, then cuts room for its bytes from a block of the small
//! writes' cached memory its lane holds, keeps its writes in its lane and
//! takes the bytes, the lane telling the number it is taking all the
//! while. A send takes the copies queued below its cut as before, waits
//! for every lane still taking a number below it, takes every lane's
//! writes below it, and plans them all in number order: the card ends with
//! the bytes of the copy numbered last, read after its number was taken.
//! A block is cut from the cached memory under the feed's lock, 64 KiB at
//! a time, and counts as holding every write it could hold until it is
//! let go, so its chunk is never reset under it; a send lets go the block
//! of a lane idle that cut nothing from it since the send before, so a
//! thread that stops announcing holds no chunk. Where no block can be had,
//! the card's own ranges are being changed, or small writes are not
//! merged, the announcement takes the lock as before.

use std::cell::RefCell;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use ravana_core::switches::{Flag, Rule};
use windows::Win32::System::Threading::{WaitOnAddress, WakeByAddressAll};

#[cfg(test)]
mod tests;

use super::few::Few;
use super::{COUNTS, Cut, EVENTS, Event, FEW_PIECES, Held, QUEUED, REFUSED, merge};
use crate::output::tally;

/// Whether small announcements go on their thread's lane:
/// `RAVANA_FEED_LANES`, on unless 0.
static LANES_ON: Flag = Flag::new("RAVANA_FEED_LANES", Rule::OnUnlessZero);

/// A test's word on the lanes, for the threads it announces on: 0 as
/// `RAVANA_FEED_LANES` says, 1 off, 2 on.
#[cfg(test)]
pub(crate) static LANES_FORCED: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// The bytes of a block a lane cuts its writes from.
pub(super) const BLOCK: usize = 64 << 10;

/// The writes a block counts as holding until it is let go: more than it
/// can hold, every write taking 16 bytes or more.
pub(super) const BLOCK_WRITES: u32 = 4_097;

const _: () = assert!(BLOCK_WRITES as usize == BLOCK / 16 + 1);

/// What a lane's busy word holds while it takes its numbers.
const PENDING: u64 = u64::MAX;

/// The times an announcement tries again where the card's own ranges
/// changed while it took its numbers, before it takes the lock.
const ATTEMPTS: usize = 4;

/// The looks at a busy lane a send spins through before it yields.
const SPINS: u32 = 512;

/// The yields before it sleeps on the lane's busy word.
const YIELDS: u32 = 64;

/// The longest a sleep on a lane's busy word lasts, in milliseconds.
const NAP_MS: u32 = 1;

/// Whether small announcements go on their lanes: `RAVANA_FEED_LANES`
/// with small writes merged, a test's word first.
pub(super) fn on() -> bool {
    #[cfg(test)]
    match LANES_FORCED.load(Ordering::Relaxed) {
        1 => return false,
        2 => return super::MERGE.on(),
        _ => {}
    }
    LANES_ON.on() && super::MERGE.on()
}

/// A thread's lane: the number it takes bytes for, and under its lock its
/// writes no send took yet with the block it cuts them from, on lines of
/// memory of its own.
#[derive(Debug)]
#[repr(align(128))]
pub(super) struct Lane {
    /// 0 while idle, [`PENDING`] while taking its numbers, else its first
    /// number and one while it cuts and takes the bytes.
    busy: AtomicU64,
    /// The sends sleeping on `busy`.
    sleepers: AtomicU32,
    /// Whether its thread ended.
    gone: AtomicBool,
    /// Its writes and its block.
    state: Mutex<State>,
}

/// A lane's writes no send took yet, in number order, the block it cuts
/// them from, and whether it cut from it since a send last took its
/// writes.
#[derive(Debug)]
struct State {
    /// The writes.
    writes: Vec<Held>,
    /// The block, while it has one.
    block: Option<Block>,
    /// Whether it cut from the block since a send last took its writes.
    carved: bool,
}

impl Lane {
    /// An idle lane with no writes and no block.
    const fn new() -> Self {
        Self {
            busy: AtomicU64::new(0),
            sleepers: AtomicU32::new(0),
            gone: AtomicBool::new(false),
            state: Mutex::new(State {
                writes: Vec::new(),
                block: None,
                carved: false,
            }),
        }
    }

    /// Its state, its lock taken.
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Idle again: a send sleeping on it woken.
    fn idle(&self) {
        self.busy.store(0, Ordering::SeqCst);
        if self.sleepers.load(Ordering::SeqCst) != 0 {
            unsafe { WakeByAddressAll(std::ptr::from_ref(&self.busy).cast::<c_void>()) };
        }
    }
}

impl State {
    /// Room for `wanted` bytes of `writes` writes cut from the block, a new
    /// block cut under the feed's lock where it has none or too little, the
    /// old one let go: the chunk and the address of the room, none where no
    /// block could be had; and whether the sender's bell rang, a new block's
    /// bytes counted among those waiting for it as cuts under the lock are.
    fn carve(&mut self, wanted: usize, writes: u32) -> (Option<(usize, usize)>, bool) {
        let mut ring = false;
        if self.block.is_none_or(|block| block.used + wanted > BLOCK) {
            let mut held = super::feed();
            if let Some(old) = self.block.take() {
                held.scratch.retire(old.chunk, old.cut);
            }
            self.block = held.scratch.reserve().map(|(chunk, at)| Block {
                chunk,
                at,
                used: 0,
                cut: 0,
            });
            if self.block.is_some() {
                held.backlog.1 = held
                    .backlog
                    .1
                    .saturating_add(u64::try_from(BLOCK).unwrap_or(u64::MAX));
                ring = held.bell();
            }
        }
        let Some(block) = self.block.as_mut() else {
            return (None, ring);
        };
        let at = block.at + block.used;
        block.used += wanted;
        block.cut += writes;
        self.carved = true;
        (Some((block.chunk, at)), ring)
    }

    /// Lets the block go, its chunk free of it once its writes are sent:
    /// whether it had one.
    fn let_go(&mut self) -> bool {
        let Some(old) = self.block.take() else {
            return false;
        };
        super::feed().scratch.retire(old.chunk, old.cut);
        true
    }
}

/// Whether a lane whose busy word holds `busy` may still take bytes for a
/// number below `until`.
const fn blocks(busy: u64, until: u64) -> bool {
    busy == PENDING || (busy != 0 && busy - 1 < until)
}

/// Every lane made, for the sends; a lane whose thread ended is taken
/// again by a new thread once it is idle and empty.
static LANES: Mutex<Vec<&'static Lane>> = Mutex::new(Vec::new());

/// The card's own ranges, sorted and apart, as the lanes read them.
type Owned = Arc<[(usize, usize)]>;

/// The card's own ranges as the lanes read them, none while there are
/// none.
static OWN: Mutex<Option<Owned>> = Mutex::new(None);

/// The generation of [`OWN`], raised as a change begins and again as it
/// ends: odd while they are being changed.
static GENERATION: AtomicU64 = AtomicU64::new(0);

/// A block of cached memory a lane cuts its writes from.
#[derive(Debug, Clone, Copy)]
struct Block {
    /// The chunk it lies in.
    chunk: usize,
    /// Its first byte's address.
    at: usize,
    /// The bytes cut from it.
    used: usize,
    /// The writes cut from it.
    cut: u32,
}

/// What a thread holds of its lane: the lane, and the card's own ranges
/// it last read with their generation.
#[derive(Debug)]
struct Hold {
    /// The lane.
    lane: &'static Lane,
    /// The generation of `own`.
    generation: u64,
    /// The card's own ranges it read.
    own: Option<Owned>,
}

impl Hold {
    /// A lane for this thread: a gone one idle and empty, else a new one.
    fn new() -> Self {
        let mut lanes = LANES.lock().unwrap_or_else(PoisonError::into_inner);
        let free = lanes.iter().copied().find(|lane| {
            lane.gone.load(Ordering::Acquire)
                && lane.busy.load(Ordering::SeqCst) == 0
                && lane
                    .state
                    .try_lock()
                    .is_ok_and(|state| state.writes.is_empty())
        });
        let lane = free.unwrap_or_else(|| {
            let lane: &'static Lane = Box::leak(Box::new(Lane::new()));
            lanes.push(lane);
            lane
        });
        lane.gone.store(false, Ordering::Release);
        Self {
            lane,
            generation: u64::MAX,
            own: None,
        }
    }

    /// The card's own ranges as of `generation`, read again where its
    /// own are older.
    fn own(&mut self, generation: u64) -> Option<Owned> {
        if self.generation != generation {
            self.own
                .clone_from(&OWN.lock().unwrap_or_else(PoisonError::into_inner));
            self.generation = generation;
        }
        self.own.clone()
    }
}

impl Drop for Hold {
    /// Lets the block go and leaves the lane to a new thread.
    fn drop(&mut self) {
        self.lane.state().let_go();
        self.lane.gone.store(true, Ordering::Release);
    }
}

thread_local! {
    /// This thread's lane, once it announced on it.
    static MINE: RefCell<Option<Hold>> = const { RefCell::new(None) };

    /// This thread's counts of [`COUNTS`] not yet added to them.
    static COUNTED: tally::Held<{ 2 * EVENTS + 5 }> = const { tally::Held::new() };

    /// This thread's counts of [`TALLIED`] not yet added to them.
    static LANE_COUNTED: tally::Held<TALLIES> = const { tally::Held::new() };
}

/// The kinds [`TALLIED`] counts.
const TALLIES: usize = 3;

/// Since the line last spoke: the writes taken on lanes, and the small
/// announcements that took the lock for want of a block or while the
/// card's own ranges changed.
static TALLIED: [AtomicU64; TALLIES] = [const { AtomicU64::new(0) }; TALLIES];

/// Where [`TALLIED`] counts the writes taken on lanes.
const LANED: usize = 0;

/// Where it counts the announcements that found no block.
const NO_BLOCK: usize = 1;

/// Where it counts those that met the card's own ranges changing.
const CHANGING: usize = 2;

/// Since the line last spoke: the sends that waited for a lane, the
/// microseconds they waited, and the blocks of idle lanes they let go.
static WAITS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// What an attempt at an announcement came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Taken {
    /// Taken on the lane.
    Done,
    /// The card's own ranges changed meanwhile: to be tried again.
    Again,
    /// To be taken under the feed's lock.
    Locked,
}

/// Takes the announcement of title bytes `[from, to)` of the heap whose
/// card buffer starts at title address `start`, at most a small write's
/// bytes, on this thread's lane, as `event` announced: whether it did,
/// else the caller takes the feed's lock as before.
pub(super) fn written(start: usize, range: (usize, usize), event: Event) -> bool {
    MINE.try_with(|hold| {
        let Ok(mut hold) = hold.try_borrow_mut() else {
            return false;
        };
        let hold = hold.get_or_insert_with(Hold::new);
        for _ in 0..ATTEMPTS {
            match announce(hold, start, range, event) {
                Taken::Done => return true,
                Taken::Locked => return false,
                Taken::Again => {}
            }
        }
        tally::add(&LANE_COUNTED, &TALLIED, CHANGING);
        false
    })
    .unwrap_or(false)
}

/// One attempt at [`written`] on `hold`'s lane: the pieces outside the
/// card's own ranges as of their generation, the numbers taken while the
/// lane says so, another attempt where the ranges changed meanwhile, then
/// room cut for the bytes in the lane's block and the writes kept in the
/// lane, the bytes taken, and the lane idle again.
fn announce(hold: &mut Hold, start: usize, (from, to): (usize, usize), event: Event) -> Taken {
    let generation = GENERATION.load(Ordering::SeqCst);
    if generation % 2 == 1 {
        tally::add(&LANE_COUNTED, &TALLIED, CHANGING);
        return Taken::Locked;
    }
    let own = hold.own(generation);
    let pieces = super::outside(from, to, own.as_deref().unwrap_or_default());
    let pieces = pieces.as_slice();
    let kept: usize = pieces.iter().map(|&(low, high)| high - low).sum();
    let refused = (to - from) - kept;
    if pieces.is_empty() {
        count(event, (0, 0), refused);
        return Taken::Done;
    }
    let wanted = pieces
        .iter()
        .map(|&(low, high)| (high - low).next_multiple_of(16))
        .sum();
    if wanted > BLOCK {
        return Taken::Locked;
    }
    let lane = hold.lane;
    let copies = u32::try_from(pieces.len()).unwrap_or(u32::MAX);
    lane.busy.store(PENDING, Ordering::SeqCst);
    let first = super::NEXT.0.fetch_add(u64::from(copies), Ordering::SeqCst);
    lane.busy.store(first + 1, Ordering::SeqCst);
    if GENERATION.load(Ordering::SeqCst) != generation {
        lane.idle();
        return Taken::Again;
    }
    let mut took: Few<Held, FEW_PIECES> = Few::new();
    let ring = {
        let mut state = lane.state();
        let (room, ring) = state.carve(wanted, copies);
        let Some((chunk, mut into)) = room else {
            drop(state);
            lane.idle();
            tally::add(&LANE_COUNTED, &TALLIED, NO_BLOCK);
            if ring {
                crate::memory::sender::ring();
            }
            return Taken::Locked;
        };
        for (&(low, high), number) in pieces.iter().zip(first..) {
            took.push(Held {
                small: merge::Small {
                    number,
                    at: u64::try_from(low - start).unwrap_or(0),
                    length: u64::try_from(high - low).unwrap_or(0),
                    bytes: into,
                },
                chunk,
                laned: true,
            });
            into += (high - low).next_multiple_of(16);
        }
        state.writes.extend_from_slice(took.as_slice());
        ring
    };
    for held in took.as_slice() {
        super::take(Cut {
            number: held.small.number,
            from: start + usize::try_from(held.small.at).unwrap_or(0),
            into: held.small.bytes,
            length: usize::try_from(held.small.length).unwrap_or(0),
            ringed: false,
        });
    }
    lane.idle();
    if ring {
        crate::memory::sender::ring();
    }
    if !QUEUED.load(Ordering::SeqCst) {
        QUEUED.store(true, Ordering::SeqCst);
    }
    count(event, (pieces.len(), kept), refused);
    tally::add_many(
        &LANE_COUNTED,
        &TALLIED,
        LANED,
        u64::try_from(pieces.len()).unwrap_or(0),
    );
    Taken::Done
}

/// Counts an announcement taken on a lane as `event`, its copies and
/// their bytes, then the bytes `refused` in the card's own ranges, held on
/// this thread first.
fn count(event: Event, (copies, kept): (usize, usize), refused: usize) {
    let add = |which: usize, amount: usize| {
        if amount > 0 {
            tally::add_many(
                &COUNTED,
                &COUNTS,
                which,
                u64::try_from(amount).unwrap_or(u64::MAX),
            );
        }
    };
    add(2 * event as usize, copies);
    add(2 * event as usize + 1, kept);
    if refused > 0 {
        add(REFUSED, 1);
        add(REFUSED + 1, refused);
    }
}

/// Waits until `lane` takes bytes for no number below `until`: spinning,
/// then yielding, then sleeping on its busy word, woken as it goes idle.
/// Whether it waited.
fn wait_for(lane: &Lane, until: u64) -> bool {
    let (mut spun, mut yielded) = (0_u32, 0_u32);
    let mut waited = false;
    loop {
        let busy = lane.busy.load(Ordering::SeqCst);
        if !blocks(busy, until) {
            return waited;
        }
        waited = true;
        if spun < SPINS {
            std::hint::spin_loop();
            spun += 1;
        } else if yielded < YIELDS {
            std::thread::yield_now();
            yielded += 1;
        } else {
            lane.sleepers.fetch_add(1, Ordering::SeqCst);
            let busy = lane.busy.load(Ordering::SeqCst);
            if blocks(busy, until) {
                let address = std::ptr::from_ref(&lane.busy).cast::<c_void>();
                let compared = std::ptr::from_ref(&busy).cast::<c_void>();
                let _ = unsafe { WaitOnAddress(address, compared, size_of::<u64>(), Some(NAP_MS)) };
            }
            lane.sleepers.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

/// Every lane's writes numbered below `until`, in number order, once no
/// lane takes bytes for a number below it; the microseconds waited added
/// to `waits` and to the lanes' line. The block of a lane idle that cut
/// nothing from it since the send before is let go.
pub(super) fn take_below(until: u64, waits: &AtomicU64) -> Vec<Held> {
    let lanes: Vec<&'static Lane> = LANES.lock().unwrap_or_else(PoisonError::into_inner).clone();
    let began = Instant::now();
    let waited = lanes.iter().filter(|lane| wait_for(lane, until)).count();
    if waited > 0 {
        let micros = u64::try_from(began.elapsed().as_micros()).unwrap_or(u64::MAX);
        waits.fetch_add(micros, Ordering::Relaxed);
        WAITS[0].fetch_add(u64::try_from(waited).unwrap_or(0), Ordering::Relaxed);
        WAITS[1].fetch_add(micros, Ordering::Relaxed);
    }
    let mut taken = Vec::new();
    for lane in lanes {
        let mut state = lane.state();
        let below = state
            .writes
            .partition_point(|held| held.small.number < until);
        taken.extend(state.writes.drain(..below));
        if !state.carved && lane.busy.load(Ordering::SeqCst) == 0 && state.let_go() {
            WAITS[2].fetch_add(1, Ordering::Relaxed);
        }
        state.carved = false;
    }
    taken.sort_unstable_by_key(|held| held.small.number);
    taken
}

/// The card's own ranges are about to become `ranges`: lanes take the
/// feed's lock until [`own_end`].
pub(super) fn own_begin(ranges: &[(usize, usize)]) {
    GENERATION.fetch_add(1, Ordering::SeqCst);
    *OWN.lock().unwrap_or_else(PoisonError::into_inner) =
        (!ranges.is_empty()).then(|| Arc::from(ranges));
}

/// The card's own ranges are changed: lanes read them again.
pub(super) fn own_end() {
    GENERATION.fetch_add(1, Ordering::SeqCst);
}

/// Since the last ask: the writes taken on lanes, the small announcements
/// that took the lock for want of a block and while the card's own ranges
/// changed, the sends that waited for a lane and their microseconds, the
/// blocks of idle lanes sends let go, and the lanes made; taken.
pub(super) fn told() -> [u64; 7] {
    let [laned, no_block, changing] = TALLIED
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed));
    let [waits, waited, let_go] = WAITS
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed));
    let made = LANES.lock().unwrap_or_else(PoisonError::into_inner).len();
    [
        laned,
        no_block,
        changing,
        waits,
        waited,
        let_go,
        u64::try_from(made).unwrap_or(u64::MAX),
    ]
}
