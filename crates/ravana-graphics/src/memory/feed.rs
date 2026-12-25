//! The title's graphics heap as one buffer on the card, fed from title
//! memory at the moments the title states a range of it written. Title
//! memory stays what the title reads and writes; the heap, the reservations
//! the title makes with its graphics heap's flags, gets one buffer on the
//! card, the only copy of it shaders bind, which every title buffer lying
//! in it shares. Its whole range goes up once when it is made. After that
//! the title-side hooks tell each range the title announces: its bytes are
//! taken from title memory into upload memory at once, on the caller's
//! thread, and a copy of them into the card buffer is queued; ahead of
//! every submission the copies queued so far go to the copy queue, behind
//! which the host's queue waits. Nothing comes back from the card and
//! nothing is compared: the card's own writes live in the card buffer
//! alone, the ranges only the card writes are never a copy's destination,
//! no list refreshes the heap or declares its shaders' writes there, and
//! the write log is not asked of it. Ravana's own writes into title memory
//! there go up as an announcement does. Without the hooks, all in, the
//! heap is not fed, nor with `RAVANA_HEAP_FEED=0`; it is fed by default,
//! on in every combined run since combined-27 and cleared of combined-22's
//! card removal. The view heaps' images go up with its sends: each send
//! takes what they were marked for before it takes the copies cut, the
//! slots of one in the heap announced, those of one outside it copied in
//! the same send (`crate::descriptor::heap_image`).
//!
//! The feed's lock holds what the feed holds; upload memory is made with
//! no lock held, as every submission takes the lock, and a range waiting
//! for it is worked out again under the lock before it is cut. An
//! announcement cuts its pieces and queues their copies under the lock, in
//! the order cut, then takes the bytes into them with the lock let go and
//! marks them taken, so the title's threads announcing together wait for
//! none of one another's bytes; a submission sends every copy cut before
//! it began, waiting for the bytes of those still being taken, so copies
//! go up in the order cut and none before its bytes. A copy cut later
//! takes bytes no older than its own announcement, which comes after every
//! write it announces, so the card ends with the newest. The marks go on a
//! ring of bits with no lock (`marks`, `RAVANA_FEED_MARKS`), where they
//! went under the lock again, the title's threads meeting on it twice an
//! announcement; and an announcement keeps its pieces and its copies in
//! place (`few`), allocating nothing. A range of at most 4 KiB goes on its
//! thread's own lane instead, taking no lock the threads share (`lanes`,
//! `RAVANA_FEED_LANES`): numbered from the same counter, its bytes taken
//! into a block of the small writes' memory the thread holds, joined to the
//! copies queued in number order by the send that takes it.
//!
//! Small writes, of 4 KiB or less, are merged before upload (the `merge`
//! module). Their bytes go into cached memory at the announcement. A send
//! sorts them by address and uploads each run of overlapping or touching
//! writes as one copy. Gaps are never filled from title memory. The sender
//! thread can hold small writes until the next submission's send, up to
//! 4 MiB, so more of them merge, where it does not keep up with the cuts
//! (`RAVANA_SENDER_KEEPS_UP`). Past 65,536 waiting writes or 16 MiB of
//! cached memory, a small write uses upload memory as before.
//! `RAVANA_FEED_MERGE=0` turns merging off and `RAVANA_FEED_HOLD=0` turns
//! holding off. A cut that brings the copies waiting to 256 or a mebibyte
//! rings the sender for a pass, where it keeps up with the cuts; such a
//! pass leaves the turn of sends to a submission's send that wants it.
//!
//! A submission sent apart (`list::send`) sends none of the copies while
//! it is prepared: it notes how far the cuts reach, and the thread that
//! sends it puts every copy cut before that on the copy queue ahead of its
//! first lists, sending itself what the sender's passes have not, unless
//! `RAVANA_FEED_SENT_APART=0`.
//!
//! Where the fed heap's passes are promised to submissions
//! (`RAVANA_FEED_PROMISED`, decided once as the sender starts), every send
//! of the heap is a pass of the copy queue's lane of its own, made in the
//! turn of sends from the handing of its value to its signal, so the
//! lane's values are signalled in the order handed out, and no pass holds
//! small writes. A submission sent apart is promised the next pass, which
//! takes every copy cut before the promise, and its lists wait on the card
//! for exactly that pass; its preparing thread makes the pass itself where
//! the one promised before was not begun or more than 32 MiB wait, and
//! promises nothing where nothing waits. A thread about to wait for the
//! card makes a pass owed and not begun itself where no other thread has
//! the turn, and else leaves it to the thread that has it or to the
//! sender, which every promise wakes, so nothing the card runs waits on a
//! pass no thread makes and no waiting thread waits for the turn. Upload
//! memory is free again past the lane's own fence.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError, TryLockError};

use ravana_core::switches::{Flag, Rule};

use super::arena::{Arenas, Made, Piece, Want};
use super::copy::Copy;
use super::copy_queue::{self, Lane, Up};
use super::factory::{self, Kind};
use crate::host::Host;

mod few;
mod lanes;
mod marks;
mod merge;
mod seen;

use few::Few;
use marks::Marks;

/// The number the next copy cut takes, on lines of memory of its own, as
/// every announcing thread takes numbers from it.
#[derive(Debug)]
#[repr(align(128))]
struct Numbers(AtomicU64);

/// The numbers of the process's feed, its lanes' too.
static NEXT: Numbers = Numbers(AtomicU64::new(0));

/// Whether the heap may be fed: `RAVANA_HEAP_FEED`, on unless 0.
static HEAP_FEED: Flag = Flag::new("RAVANA_HEAP_FEED", Rule::OnUnlessZero);

/// Whether announcements mark their copies taken on the ring with no lock:
/// `RAVANA_FEED_MARKS`, on unless 0.
static MARKS_ON: Flag = Flag::new("RAVANA_FEED_MARKS", Rule::OnUnlessZero);

/// A test's word on the marks, for the threads it announces on: 0 as
/// `RAVANA_FEED_MARKS` says, 1 off, 2 on.
#[cfg(test)]
pub(crate) static MARKS_FORCED: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// Whether announcements mark their copies on the ring,
/// `RAVANA_FEED_MARKS`, a test's word first.
fn marks_on() -> bool {
    #[cfg(test)]
    match MARKS_FORCED.load(Ordering::Relaxed) {
        1 => return false,
        2 => return true,
        _ => {}
    }
    MARKS_ON.on()
}

/// The ring the feed's copies are marked on.
static MARKS: Marks = Marks::new();

/// The pieces of an announcement kept in place.
const FEW_PIECES: usize = 8;

/// Whether small writes are merged before upload: `RAVANA_FEED_MERGE`, on
/// unless 0.
static MERGE: Flag = Flag::new("RAVANA_FEED_MERGE", Rule::OnUnlessZero);

/// Whether the sender thread holds small writes until the next
/// submission's send: `RAVANA_FEED_HOLD`, on unless 0.
static HOLD: Flag = Flag::new("RAVANA_FEED_HOLD", Rule::OnUnlessZero);

/// Whether a submission sent apart leaves its copies to the thread that
/// sends it: `RAVANA_FEED_SENT_APART`, on unless 0.
static APART: Flag = Flag::new("RAVANA_FEED_SENT_APART", Rule::OnUnlessZero);

/// Size of one cached-memory chunk for small writes, in bytes.
const CHUNK: usize = 1 << 20;

/// Maximum number of chunks (16 MiB). When all are in use, a small write
/// uses upload memory instead.
const CHUNKS: usize = 16;

/// Maximum number of small writes waiting, queued or held. Beyond it, a
/// small write uses upload memory instead.
const MOST_SMALL: usize = 65_536;

/// Maximum bytes of small writes the sender thread holds. Beyond it, the
/// sender's pass uploads them.
const MOST_HELD: u64 = 4 << 20;

/// The copies waiting at which the sender is rung for a pass before its
/// time, where it keeps up with the cuts.
const RING_COPIES: u32 = 256;

/// The bytes of copies waiting at which the sender is rung, as
/// [`RING_COPIES`].
const RING_BYTES: u64 = 1 << 20;

/// The most copies a sender pass that keeps up with the cuts takes, the
/// rest left queued for the next, so a submission's send never waits out
/// a long pass.
const PASS_COPIES: usize = 1_024;

/// The most bytes of copies such a pass takes, its first copy whatever its
/// size.
const PASS_BYTES: u64 = 4 << 20;

/// The bytes waiting at which a submission's thread makes a pass of the
/// fed heap's lane itself rather than promise one.
const HELP_BYTES: u64 = 32 << 20;

/// Since the line last spoke, of the fed heap's lane: the passes a
/// submission's thread made itself, the submissions that found a pass
/// promised before owed, the passes threads about to wait for the card
/// made, those the threads that land flights made, and the waits for the
/// card that found a pass owed while another thread had the turn of sends.
static LANE_COUNTS: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];

/// Where [`LANE_COUNTS`] counts the passes a submission's thread made
/// itself.
const HELPS: usize = 0;

/// Where it counts the submissions that found a pass promised before owed.
const OWED: usize = 1;

/// Where it counts the passes threads about to wait for the card made,
/// but the threads that land flights.
const SETTLES: usize = 2;

/// Where it counts the passes the threads that land flights, the relay and
/// the lander, made before they waited for the card.
const RELAY_SETTLES: usize = 3;

/// Where it counts the waits that left a pass owed to the thread that had
/// the turn of sends, or to the sender.
const SETTLES_LEFT: usize = 4;

/// Whether the tests feed the heap whatever the switch says.
#[cfg(test)]
pub(crate) static TESTED: AtomicBool = AtomicBool::new(false);

/// Whether the switch lets the heap be fed: [`HEAP_FEED`], or a test that
/// turned the feed on.
fn switched_on() -> bool {
    #[cfg(test)]
    if TESTED.load(Ordering::Relaxed) {
        return true;
    }
    HEAP_FEED.on()
}

/// The XMem flags of the title's reservations that make up its graphics
/// heap: its transient pool and frame heaps, with the pools and record
/// regions beside them.
pub const HEAP_FLAGS: u64 = 0x27;

/// The lane of the copy queue the fed heap's copies go in: their own where
/// its passes are promised to submissions, decided once as the sender
/// starts, else the shared one.
fn lane() -> Lane {
    if super::sender::promised() {
        Lane::Fed
    } else {
        Lane::Shared
    }
}

/// The value of the fence of the fed heap's lane the card has passed:
/// upload memory noted taken by a value of that lane is free again past it.
fn done() -> u64 {
    copy_queue::finished_on(lane())
}

/// What the title's announcement was, for the counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// A cache write-back of cached heap memory.
    WriteBack,
    /// The frame heaps' flip: what was allocated after the write-back.
    Flip,
    /// A transient page given back.
    TransientRelease,
    /// A transient page kept at a mid-frame enqueue, up to its cursor.
    TransientKick,
    /// A transient page its context retired and still holds, at the
    /// enqueue of lists that read it.
    TransientRetired,
    /// The material constants pool.
    Material,
    /// The record pool.
    RecordPool,
    /// The instance lists a view's finish fills.
    InstanceLists,
    /// A write of Ravana's own into title memory.
    Layer,
    /// Slots of a view heap's image here, which a send took from their
    /// marks (`crate::descriptor::heap_image`).
    Images,
}

/// How many kinds of [`Event`] there are.
const EVENTS: usize = 10;

/// Whether the title-side hooks are all in.
static HOOKED: AtomicBool = AtomicBool::new(false);

/// Whether the heap is not fed, said once at the first ask that finds it
/// cannot be.
static NOT_FED: AtomicBool = AtomicBool::new(false);

/// The heap's title range `[start, end)` once its card buffer is made;
/// (0, 0) before.
static RANGE: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// The heap's copy once made, held for the run.
static FED: OnceLock<Arc<Copy>> = OnceLock::new();

/// Title address ranges `[from, to)`, sorted and apart, shared.
pub type Ranges = Arc<Vec<(u64, u64)>>;

/// The ranges only the card writes as the last flip told them, by title
/// address, for readers off the feed's lock; none while there are none.
static CARDS: Mutex<Option<Ranges>> = Mutex::new(None);

/// Whether copies wait for a submission.
static QUEUED: AtomicBool = AtomicBool::new(false);

/// Since the meter last spoke, per [`Event`] the copies queued and their
/// bytes; then the ranges refused in the card's own memory and their
/// bytes, those dropped before the card buffer was made and their bytes,
/// and the reads of title memory that could not read every byte.
static COUNTS: [AtomicU64; 2 * EVENTS + 5] = [const { AtomicU64::new(0) }; 2 * EVENTS + 5];

/// Where [`COUNTS`] counts ranges refused, then their bytes.
const REFUSED: usize = 2 * EVENTS;

/// Where it counts ranges dropped, then their bytes.
const DROPPED: usize = 2 * EVENTS + 2;

/// Where it counts reads that could not read every byte.
const PARTLY_READ: usize = 2 * EVENTS + 4;

/// Whether the line was given to the meter.
static SPEAKING: AtomicBool = AtomicBool::new(false);

/// Counts since the last meter line: copies taken by sends, copies
/// uploaded after merging, small writes merged, and small writes that
/// used upload memory because the caps were reached.
static MERGES: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// Where a queued copy's bytes are kept until upload.
#[derive(Debug)]
enum Source {
    /// Upload memory, uploaded as its own copy.
    Piece(Piece),
    /// Cached memory, for a small write that is merged before upload.
    Scratch {
        /// Index of the chunk holding the bytes.
        chunk: usize,
        /// Address of the bytes.
        bytes: usize,
    },
}

/// A queued copy of `length` bytes from `source` to offset `at` of the GPU
/// buffer, numbered in cut order.
#[derive(Debug)]
struct Queued {
    /// Where its bytes are kept.
    source: Source,
    /// Where they go in the card buffer.
    at: u64,
    /// How many.
    length: u64,
    /// Its number, in the order pieces are cut.
    number: u64,
    /// Whether its bytes are in its piece, marked under the lock: an
    /// announcement takes them with the lock let go once the piece is cut.
    taken: bool,
    /// Whether it was cut onto the ring of marks, where its announcement
    /// marks it with no lock.
    ringed: bool,
}

/// A small write taken out of the queue or a lane, with the index of its
/// chunk.
#[derive(Debug, Clone, Copy, Default)]
struct Held {
    /// The write.
    small: merge::Small,
    /// Index of the chunk holding its bytes.
    chunk: usize,
    /// Whether it was taken on a lane, its bytes in a lane's block, not
    /// counted among the small writes waiting.
    laned: bool,
}

/// One chunk of cached memory for small writes. Chunks are never freed.
#[derive(Debug)]
struct Chunk {
    /// Address of the first byte.
    address: usize,
    /// Bytes handed out since the chunk was last reset.
    used: usize,
    /// Small writes in the chunk that are not uploaded yet.
    live: u32,
}

/// Cached memory for small writes. Space is handed out from the start of
/// each chunk. A chunk is reset once no live write is left in it. There
/// are at most [`CHUNKS`] chunks.
#[derive(Debug)]
struct Scratch {
    /// The chunks.
    chunks: Vec<Chunk>,
    /// Index of the chunk space is handed out from.
    current: Option<usize>,
}

impl Scratch {
    /// No chunks yet.
    const fn new() -> Self {
        Self {
            chunks: Vec::new(),
            current: None,
        }
    }

    /// Reserves `length` bytes, rounded up to 16. Returns the chunk index
    /// and the address, or `None` when all [`CHUNKS`] chunks are in use.
    fn cut(&mut self, length: usize) -> Option<(usize, usize)> {
        self.take(length.max(1).next_multiple_of(16), 1)
    }

    /// Reserves a block of [`lanes::BLOCK`] bytes for a lane, counted as
    /// [`lanes::BLOCK_WRITES`] writes until [`Scratch::retire`]: the chunk index
    /// and the address, or `None` when all [`CHUNKS`] chunks are in use.
    fn reserve(&mut self) -> Option<(usize, usize)> {
        self.take(lanes::BLOCK, lanes::BLOCK_WRITES)
    }

    /// A lane's block in chunk `place` holds the `cut` writes cut from it
    /// and no more.
    fn retire(&mut self, place: usize, cut: u32) {
        if let Some(chunk) = self.chunks.get_mut(place) {
            chunk.live = chunk
                .live
                .saturating_sub(lanes::BLOCK_WRITES.saturating_sub(cut));
        }
    }

    /// Reserves `step` bytes, a multiple of 16, counted as `writes` live
    /// writes: the chunk index and the address, or `None` when all
    /// [`CHUNKS`] chunks are in use.
    fn take(&mut self, step: usize, writes: u32) -> Option<(usize, usize)> {
        let room = self.current.filter(|&place| {
            self.chunks
                .get(place)
                .is_some_and(|chunk| chunk.used + step <= CHUNK)
        });
        let place = if let Some(place) = room {
            place
        } else {
            let place = if let Some(free) = self.chunks.iter().position(|chunk| chunk.live == 0) {
                free
            } else if self.chunks.len() < CHUNKS {
                let memory: &'static mut [u8] = Box::leak(vec![0_u8; CHUNK].into_boxed_slice());
                self.chunks.push(Chunk {
                    address: memory.as_mut_ptr().expose_provenance(),
                    used: 0,
                    live: 0,
                });
                self.chunks.len() - 1
            } else {
                return None;
            };
            self.current = Some(place);
            let chunk = self.chunks.get_mut(place)?;
            chunk.used = 0;
            place
        };
        let chunk = self.chunks.get_mut(place)?;
        let address = chunk.address + chunk.used;
        chunk.used += step;
        chunk.live += writes;
        Some((place, address))
    }

    /// Marks one small write in chunk `place` as uploaded.
    fn give_back(&mut self, place: usize) {
        if let Some(chunk) = self.chunks.get_mut(place) {
            chunk.live = chunk.live.saturating_sub(1);
        }
    }
}

/// A copy an announcement cut and queued, whose bytes it takes with the
/// feed's lock let go: its number, the title address its bytes come from,
/// where they go in upload memory, how many, and whether it is marked on
/// the ring.
#[derive(Debug, Clone, Copy, Default)]
struct Cut {
    /// The copy's number.
    number: u64,
    /// The title address of its first byte.
    from: usize,
    /// Where its bytes go in upload memory.
    into: usize,
    /// How many bytes.
    length: usize,
    /// Whether it was cut onto the ring of marks.
    ringed: bool,
}

/// The card buffer's title range.
#[derive(Debug, Clone, Copy)]
struct Heap {
    /// The title address of its first byte.
    start: usize,
    /// The title address past its end.
    end: usize,
}

/// What the feed holds, under one lock: an announcement cuts its pieces
/// and queues their copies under it, so copies are queued in the order
/// cut, whatever threads announce, and takes their bytes after.
#[derive(Debug)]
struct Feed {
    /// The card buffer's range, once made.
    heap: Option<Heap>,
    /// The copies waiting for a submission, in the order cut.
    queued: Vec<Queued>,
    /// The upload memory the bytes are taken into.
    arenas: Arenas,
    /// The ranges only the card writes, `[from, to)`, sorted and apart.
    cards_own: Vec<(usize, usize)>,
    /// The number the next copy cut takes, shared with the lanes.
    next: &'static AtomicU64,
    /// The number of the first copy queued; the next's while none is.
    front: u64,
    /// The sends waiting for the bytes of copies cut before them.
    waiting: u32,
    /// Cached memory for small writes.
    scratch: Scratch,
    /// Small writes the sender thread holds, in cut order.
    held: Vec<Held>,
    /// Number of small writes queued or held.
    smalls: usize,
    /// The copies queued and their bytes, for the sender's bell.
    backlog: (u32, u64),
    /// Whether the sender was rung for the copies queued.
    rung: bool,
    /// The ring its copies are marked on with no lock.
    marks: &'static Marks,
}

/// The feed.
static FEED: Mutex<Feed> = Mutex::new(Feed {
    heap: None,
    queued: Vec::new(),
    arenas: Arenas::new(),
    cards_own: Vec::new(),
    next: &NEXT.0,
    front: 0,
    waiting: 0,
    scratch: Scratch::new(),
    held: Vec::new(),
    smalls: 0,
    backlog: (0, 0),
    rung: false,
    marks: &MARKS,
});

/// Told, while a send waits, when an announcement has taken its copies'
/// bytes.
static TAKEN: Condvar = Condvar::new();

/// The feed, its lock taken.
fn feed() -> MutexGuard<'static, Feed> {
    FEED.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Counts `amount` at `at` of [`COUNTS`].
fn count(at: usize, amount: u64) {
    COUNTS[at].fetch_add(amount, Ordering::Relaxed);
}

/// Whether the heap may be fed at all, `RAVANA_HEAP_FEED`: at 0 the
/// title-side hooks are not even put in, and the game's heap is copied as
/// the rest of its memory.
pub fn wanted() -> bool {
    switched_on()
}

/// The title-side hooks are all in: announcements will come.
pub fn hooked() {
    HOOKED.store(true, Ordering::Relaxed);
}

/// Whether the heap is fed, or is to be once a title buffer in it is
/// asked for.
pub fn on() -> bool {
    switched_on() && HOOKED.load(Ordering::Relaxed) && !NOT_FED.load(Ordering::Acquire)
}

/// The title's graphics heap as runs of title addresses `[start, end)`,
/// in order, reservations that touch joined.
pub fn heap() -> Vec<(usize, usize)> {
    ravana_watch::reservations::with_flags(HEAP_FLAGS)
}

/// Sends the whole heap up again from title memory, as Ravana's own write
/// of every byte, the card's own ranges left as the card wrote them.
pub fn written_whole() {
    for (start, end) in heap() {
        written(start, end.saturating_sub(start), Event::Layer);
    }
}

/// The run of the heap holding `[at, end)`, if one does.
pub fn heap_holding(at: usize, end: usize) -> Option<(usize, usize)> {
    heap()
        .into_iter()
        .find(|&(start, stop)| start <= at && end <= stop)
}

/// Whether the title buffer `[start, start + length)` of the heap is fed
/// or to be: not where the hooks are not all in or the switch is off, said
/// once.
pub fn feeding(start: u64, length: u64) -> bool {
    if NOT_FED.load(Ordering::Acquire) {
        return false;
    }
    if made() {
        return true;
    }
    if !switched_on() {
        refused(start, length, "RAVANA_HEAP_FEED is 0");
        return false;
    }
    if !HOOKED.load(Ordering::Relaxed) {
        refused(
            start,
            length,
            "the hooks of the title's statements that a range of the heap is written are not all in",
        );
        return false;
    }
    true
}

/// The heap is not fed from now on, for `why`: each title buffer in it has
/// a copy of its own, as other title memory; said once.
pub fn refused(start: u64, length: u64, why: &str) {
    if !NOT_FED.swap(true, Ordering::AcqRel) {
        super::table::answers_moved();
        tracing::info!(target: "d3d12", start = format_args!("{start:#x}"), length, why, "the title's graphics heap is not fed, its buffers have copies of their own");
    }
}

/// Whether the card buffer is made.
pub fn made() -> bool {
    RANGE[1].load(Ordering::Acquire) != 0
}

/// The bytes of the card buffer, 0 before it is made.
pub fn card_bytes() -> u64 {
    FED.get().map_or(0, |copy| copy.buffer().size)
}

/// Whether title memory `[at, at + length)` lies in the fed heap.
pub fn holds(at: u64, length: u64) -> bool {
    let end = RANGE[1].load(Ordering::Acquire);
    end != 0 && at >= RANGE[0].load(Ordering::Acquire) && at.saturating_add(length) <= end
}

/// The heap's copy, when title memory `[at, at + length)` lies in it.
pub fn copy_holding(at: u64, length: u64) -> Option<&'static Arc<Copy>> {
    if !holds(at, length) {
        return None;
    }
    FED.get()
}

/// The heap's copy, once made.
pub fn heap_copy() -> Option<&'static Arc<Copy>> {
    FED.get()
}

/// The ranges `[from, to)` of the heap only the card writes, by title
/// address, sorted and apart, as the last flip told them; none while there
/// are none.
pub fn card_owned() -> Option<Ranges> {
    CARDS.lock().unwrap_or_else(PoisonError::into_inner).clone()
}

/// The heap's copy for the title buffer `[start, start + length)`, made
/// and filled on `host` when it is not yet, over the run of the heap
/// holding the buffer; none where the heap is not fed, no run holds the
/// buffer, or the card buffer is made and does not hold it. A card buffer
/// or the upload memory of its first fill that cannot be made leaves the
/// heap unfed, said.
pub fn fed_for(host: &Host, start: u64, length: u64) -> Option<Arc<Copy>> {
    static MAKING: Mutex<()> = Mutex::new(());
    if !on() {
        return None;
    }
    if let Some(fed) = copy_holding(start, length) {
        return Some(Arc::clone(fed));
    }
    let (Ok(from), Ok(to)) = (
        usize::try_from(start),
        usize::try_from(start.saturating_add(length)),
    ) else {
        return None;
    };
    if made() {
        return None;
    }
    let (first, end) = heap_holding(from, to)?;
    let making = MAKING.lock().unwrap_or_else(PoisonError::into_inner);
    if !feeding(start, length) {
        return None;
    }
    if let Some(fed) = copy_holding(start, length) {
        return Some(Arc::clone(fed));
    }
    if made() {
        return None;
    }
    let bytes = u64::try_from(end - first).ok()?;
    let Some(buffer) = factory::make(host, Kind::Unordered, bytes) else {
        refused(start, length, "its card buffer could not be made");
        return None;
    };
    crate::removal::name(&buffer.resource, || {
        format!("the title's graphics heap at {first:#x}, {bytes} bytes, fed on the card")
    });
    let base = u64::try_from(first).ok()?;
    let copy = Arc::new_cyclic(|myself| Copy::fed(base, bytes, buffer, myself.clone()));
    if !fill(host, &copy) {
        refused(
            start,
            length,
            "no upload memory could be had for its first fill",
        );
        return None;
    }
    drop(making);
    Some(copy)
}

/// The bytes of the first fill each upload buffer of its own takes.
const FILL_PIECE: usize = 64 << 20;

/// The heap's copy `copy` is made: its whole range goes up from title
/// memory in pieces of 64 MiB under one section of the feed's lock, so an
/// announcement is either before it, and inside it, or after it, and
/// queued; then it is the fed heap. Its upload memory is all made first on
/// `host` with no lock held. False where some could not be made, or
/// another fill came first.
fn fill(host: &Host, copy: &Arc<Copy>) -> bool {
    let (start, length) = copy.range();
    let (Ok(from), Ok(to)) = (
        usize::try_from(start),
        usize::try_from(start.saturating_add(length)),
    ) else {
        return false;
    };
    let pieces: Vec<(usize, usize)> = (from..to)
        .step_by(FILL_PIECE)
        .map(|low| (low, low.saturating_add(FILL_PIECE).min(to)))
        .collect();
    let made: Option<Vec<Made>> = pieces
        .iter()
        .map(|&(low, high)| {
            Want {
                length: u64::try_from(high - low).ok()?,
                own: true,
            }
            .make(host)
        })
        .collect();
    let Some(made) = made else {
        return false;
    };
    let mut held = feed();
    if held.heap.is_some() {
        return false;
    }
    for (&range, piece) in pieces.iter().zip(made) {
        if held.queue(from, range, &mut Some(piece)).is_err() {
            return false;
        }
    }
    held.heap = Some(Heap {
        start: from,
        end: to,
    });
    let _ = FED.set(Arc::clone(copy));
    RANGE[0].store(start, Ordering::Release);
    RANGE[1].store(start.saturating_add(length), Ordering::Release);
    super::table::answers_moved();
    drop(held);
    if !SPEAKING.swap(true, Ordering::Relaxed) {
        crate::output::meter::add_speaker(speak);
    }
    tracing::info!(target: "d3d12", start = format_args!("{start:#x}"), length, "the title's graphics heap is one buffer on the card, fed from title memory at the title's statements through the copy queue; nothing compared, nothing fetched back, nothing asked of the write log");
    seen::filled(from, to - from);
    true
}

/// The fed heap's use for the ledger, counted while allocations are: its
/// bytes and the bytes of its 64 KiB tiles the title stated written since
/// the start, those holding a byte other than zero at the first fill,
/// those only the card writes, and all of them together; none before the
/// heap was filled so.
pub fn used() -> Option<[u64; 5]> {
    seen::used()
}

impl Feed {
    /// The copy of title bytes `[from, to)` of the heap, whose card buffer
    /// starts at title address `start`, queued with the next number, its
    /// bytes not taken yet, cut onto the ring of marks with its bit
    /// cleared where the marks are on and the ring has room. A small write
    /// gets cached memory. Other writes get upload memory, taking `made`
    /// first if the caller made some with the lock released. The feed is
    /// marked queued where it is not yet: a send clears the mark before it
    /// takes the lock, so a cut after its take finds the mark cleared, and
    /// the line of memory holding it stays shared between cuts.
    ///
    /// # Errors
    ///
    /// What is wanted where the range needs upload memory not made yet;
    /// nothing was cut or queued.
    fn cut(
        &mut self,
        start: usize,
        (from, to): (usize, usize),
        made: &mut Option<Made>,
    ) -> Result<Cut, Want> {
        let length = u64::try_from(to - from).unwrap_or(u64::MAX);
        let source = match self.small_room(to - from) {
            Some((chunk, bytes)) => Source::Scratch { chunk, bytes },
            None => Source::Piece(self.arenas.cut_from(length, made, done())?),
        };
        let into = match &source {
            Source::Piece(piece) => piece.cpu(),
            Source::Scratch { bytes, .. } => *bytes,
        };
        let number = self.next.fetch_add(1, Ordering::SeqCst);
        let ringed = marks_on() && Marks::room(number, self.front);
        if ringed {
            self.marks.cleared(number);
        }
        let cut = Cut {
            number,
            from,
            into,
            length: to - from,
            ringed,
        };
        self.queued.push(Queued {
            source,
            at: u64::try_from(from - start).unwrap_or(0),
            length,
            number,
            taken: false,
            ringed,
        });
        self.backlog.0 = self.backlog.0.saturating_add(1);
        self.backlog.1 = self.backlog.1.saturating_add(length);
        if !QUEUED.load(Ordering::Acquire) {
            QUEUED.store(true, Ordering::Release);
        }
        Ok(cut)
    }

    /// Whether the copies queued just reached [`RING_COPIES`] or
    /// [`RING_BYTES`]: true once until a send takes the queue.
    fn bell(&mut self) -> bool {
        let due = !self.rung && (self.backlog.0 >= RING_COPIES || self.backlog.1 >= RING_BYTES);
        self.rung |= due;
        due
    }

    /// Reserves cached memory for a small write of `length` bytes. Returns
    /// the chunk index and the address, or `None` when merging is off, the
    /// write is not small, or a cap is reached (counted).
    fn small_room(&mut self, length: usize) -> Option<(usize, usize)> {
        if !MERGE.on() || u64::try_from(length).unwrap_or(u64::MAX) > merge::SMALL {
            return None;
        }
        let room = (self.smalls < MOST_SMALL)
            .then(|| self.scratch.cut(length))
            .flatten();
        if room.is_none() {
            MERGES[3].fetch_add(1, Ordering::Relaxed);
            return None;
        }
        self.smalls += 1;
        room
    }

    /// The copies `cuts` have their bytes: marked so, and a send waiting
    /// for them told. A copy is found by its number, as the lanes take
    /// numbers between those queued.
    fn mark(&mut self, cuts: &[Cut]) {
        for cut in cuts {
            if let Ok(place) = self
                .queued
                .binary_search_by_key(&cut.number, |queued| queued.number)
                && let Some(queued) = self.queued.get_mut(place)
            {
                queued.taken = true;
            }
        }
        if self.waiting > 0 {
            TAKEN.notify_all();
        }
    }

    /// Title bytes `[from, to)` of the heap, whose card buffer starts at
    /// title address `start`, taken into upload memory and their copy
    /// queued, in this one section of the lock, as the first fill does;
    /// upload memory `made` with the lock let go taken first.
    ///
    /// # Errors
    ///
    /// What is wanted where the range needs upload memory not made yet;
    /// nothing was taken or queued.
    fn queue(
        &mut self,
        start: usize,
        range: (usize, usize),
        made: &mut Option<Made>,
    ) -> Result<(), Want> {
        let cut = self.cut(start, range, made)?;
        take(cut);
        self.mark(&[cut]);
        Ok(())
    }

    /// The number below which the copies queued from the first come to at
    /// most [`PASS_COPIES`] copies and [`PASS_BYTES`] bytes, the first
    /// whatever its size; the next number where they all do.
    fn capped_until(&self) -> u64 {
        let mut bytes = 0_u64;
        for (count, queued) in self.queued.iter().enumerate() {
            bytes = bytes.saturating_add(queued.length);
            if count >= PASS_COPIES || (count > 0 && bytes > PASS_BYTES) {
                return queued.number;
            }
        }
        self.next.load(Ordering::SeqCst)
    }

    /// Whether every copy numbered below `until` has its bytes: marked
    /// under the lock, or on the ring where it was cut onto it.
    fn taken_before(&self, until: u64) -> bool {
        self.queued
            .iter()
            .take_while(|queued| queued.number < until)
            .all(|queued| queued.taken || (queued.ringed && self.marks.is_set(queued.number)))
    }

    /// The copies numbered below `until`, each with its bytes, taken out of
    /// the queue in the order cut; the feed still marked queued where copies
    /// cut since are left.
    fn take_before(&mut self, until: u64) -> Vec<Queued> {
        let ready = self
            .queued
            .iter()
            .take_while(|queued| queued.number < until)
            .count();
        let queued: Vec<Queued> = self.queued.drain(..ready).collect();
        self.front = self
            .queued
            .first()
            .map_or_else(|| self.next.load(Ordering::SeqCst), |left| left.number);
        if !self.queued.is_empty() {
            QUEUED.store(true, Ordering::Release);
        }
        self.backlog = (
            u32::try_from(self.queued.len()).unwrap_or(u32::MAX),
            self.queued.iter().map(|left| left.length).sum(),
        );
        self.rung = false;
        queued
    }
}

/// Copies the bytes of title memory the copy `cut` takes into its upload
/// memory, as a title read does: what cannot be read goes up as zeros,
/// counted.
fn take(cut: Cut) {
    let into = std::ptr::with_exposed_provenance_mut::<u8>(cut.into);
    let place = unsafe { std::slice::from_raw_parts_mut(into, cut.length) };
    if !super::copy::read_whole(cut.from, place) {
        count(PARTLY_READ, 1);
    }
}

/// The copies `cuts` an announcement cut have their bytes: on the ring
/// with no lock where every one was cut onto it, a send counted in woken
/// once the lock was taken and let go; else all under the lock, as before.
fn marked(cuts: &[Cut]) {
    if !cuts.iter().all(|cut| cut.ringed) {
        feed().mark(cuts);
        return;
    }
    for cut in cuts {
        MARKS.set(cut.number);
    }
    if MARKS.watched() {
        drop(feed());
        TAKEN.notify_all();
    }
}

/// `[from, to)` without the ranges in `skip`, sorted and apart, in order,
/// kept in place while they are few.
fn outside(from: usize, to: usize, skip: &[(usize, usize)]) -> Few<(usize, usize), FEW_PIECES> {
    let mut out = Few::new();
    let mut at = from;
    for &(start, stop) in skip
        .iter()
        .filter(|&&(start, stop)| start < to && stop > from)
    {
        if start > at {
            out.push((at, start));
        }
        at = at.max(stop);
    }
    if at < to {
        out.push((at, to));
    }
    out
}

/// The bytes of title memory `[address, address + length)` are final now,
/// as `event` announced: cut to the heap's range, their copy into the card
/// buffer is queued ahead of the next submission, its piece of upload
/// memory cut under the feed's lock and the bytes as they are now taken
/// into it with the lock let go, then marked taken, the sender rung after
/// where enough copies wait, `Feed::bell`; what lies in the card's own
/// ranges is refused, counted. Before the card buffer is made
/// they are dropped, counted, as its first fill carries them. Called from
/// any title thread. Where a range needs upload memory not yet made, the
/// lock is let go while it is made on `host` and the announcement goes on
/// from that range with the lock taken again, the card's own ranges as
/// they are then. A range of the heap of at most a small write's bytes
/// goes on the thread's lane instead, where it can (`lanes`).
pub fn written(address: usize, length: usize, event: Event) {
    if length == 0 || !on() {
        return;
    }
    let end = address.saturating_add(length);
    let (first, last) = (
        usize::try_from(RANGE[0].load(Ordering::Acquire)).unwrap_or(0),
        usize::try_from(RANGE[1].load(Ordering::Acquire)).unwrap_or(0),
    );
    if last != 0 && (address >= last || end <= first) {
        return;
    }
    if super::ledger::on() {
        seen::stated(address, end);
    }
    if last != 0 && lanes::on() {
        let (from, to) = (address.max(first), end.min(last));
        if u64::try_from(to - from).is_ok_and(|bytes| bytes <= merge::SMALL)
            && lanes::written(first, (from, to), event)
        {
            return;
        }
    }
    let mut at = address;
    let mut made: Option<Made> = None;
    let mut refused_once = false;
    loop {
        let mut held = feed();
        let Some(heap) = held.heap else {
            drop(held);
            count(DROPPED, 1);
            count(DROPPED + 1, u64::try_from(length).unwrap_or(0));
            return;
        };
        let (from, to) = (at.max(heap.start), end.min(heap.end));
        let mut wanted: Option<(Want, usize)> = None;
        let mut cuts: Few<Cut, FEW_PIECES> = Few::new();
        let mut ring = false;
        let (mut kept, mut refused) = (0, 0);
        if from < to {
            let pieces = outside(from, to, &held.cards_own);
            for &(low, high) in pieces.as_slice() {
                match held.cut(heap.start, (low, high), &mut made) {
                    Ok(cut) => {
                        cuts.push(cut);
                        kept += high - low;
                    }
                    Err(want) => {
                        wanted = Some((want, low));
                        break;
                    }
                }
            }
            let passed = wanted.as_ref().map_or(to, |&(_, low)| low) - from;
            refused = passed.saturating_sub(kept);
            ring = held.bell();
        }
        drop(held);
        drop(made.take());
        if !cuts.is_empty() {
            let copies = cuts.as_slice().len();
            count(2 * event as usize, u64::try_from(copies).unwrap_or(0));
            count(2 * event as usize + 1, u64::try_from(kept).unwrap_or(0));
            cuts.as_slice().iter().copied().for_each(take);
            marked(cuts.as_slice());
        }
        if refused > 0 {
            if !refused_once {
                count(REFUSED, 1);
                refused_once = true;
            }
            count(REFUSED + 1, u64::try_from(refused).unwrap_or(0));
        }
        if ring {
            super::sender::ring();
        }
        let Some((want, low)) = wanted else {
            return;
        };
        let Some(host) = crate::host::made() else {
            return;
        };
        match want.make(host) {
            Some(fresh) => made = Some(fresh),
            None => return,
        }
        at = low;
    }
}

/// Ravana wrote title memory `[at, at + length)` itself, on the processor:
/// what of it lies in the fed heap goes up as an announcement does, as
/// title memory holds the truth of every byte the processor writes there.
pub fn layer_wrote(at: usize, length: usize) {
    let start = usize::try_from(RANGE[0].load(Ordering::Acquire)).unwrap_or(0);
    let end = usize::try_from(RANGE[1].load(Ordering::Acquire)).unwrap_or(0);
    if end != 0 && at < end && at.saturating_add(length) > start {
        written(at, length, Event::Layer);
    }
}

/// The title address ranges `[from, to)` only the card writes are now
/// `ranges`: what an announcement holds there is refused, and fills of
/// their bytes are copied out of the card's buffer, as title memory never
/// holds what the card wrote there. Announcements take the feed's lock
/// while they change, the lanes' too.
pub fn cards_own(ranges: &[(usize, usize)]) {
    let mut own: Vec<(usize, usize)> = ranges
        .iter()
        .copied()
        .filter(|&(from, to)| from < to)
        .collect();
    own.sort_unstable();
    let mut joined: Vec<(usize, usize)> = Vec::with_capacity(own.len());
    for (from, to) in own {
        match joined.last_mut() {
            Some(last) if from <= last.1 => last.1 = last.1.max(to),
            _ => joined.push((from, to)),
        }
    }
    seen::cards_own(&joined);
    lanes::own_begin(&joined);
    let told: Vec<(u64, u64)> = joined
        .iter()
        .map(|&(from, to)| {
            (
                u64::try_from(from).unwrap_or(u64::MAX),
                u64::try_from(to).unwrap_or(u64::MAX),
            )
        })
        .collect();
    *CARDS.lock().unwrap_or_else(PoisonError::into_inner) =
        (!told.is_empty()).then(|| Arc::new(told));
    feed().cards_own = joined;
    lanes::own_end();
}

/// Whether copies wait for a submission.
pub fn queued() -> bool {
    QUEUED.load(Ordering::Acquire)
}

/// Slots of a view heap's image were marked after their bytes: the next
/// send takes them with the copies queued, as a send looks at the images
/// once it cleared the mark that tells copies wait
/// (`crate::descriptor::heap_image`).
pub(crate) fn wake() {
    if !QUEUED.load(Ordering::SeqCst) {
        QUEUED.store(true, Ordering::SeqCst);
    }
}

/// The turn of sends: one at a time, from taking the copies to their
/// send's fence, so copies cut earlier never go up after later ones and a
/// submission's send waits for one the sender has begun; with the grains
/// the sends' plans mark.
static SEND_TURN: Mutex<merge::Grains> = Mutex::new(merge::Grains::new());

/// The submissions' sends waiting for the turn of sends, which a sender
/// pass that keeps up with the cuts leaves it to.
static WANTING: AtomicU32 = AtomicU32::new(0);

/// The microseconds the submissions' sends waited for the turn of sends,
/// held by a sender pass, since the last ask.
static TURN_WAITED: AtomicU64 = AtomicU64::new(0);

/// The number below which every copy cut went up in a send now on the
/// copy queue, its fence signalled behind it: raised as each send ends,
/// never past a small write held for the next.
static SENT_THROUGH: AtomicU64 = AtomicU64::new(0);

/// The sends the threads that send submissions apart made, for the tests.
#[cfg(test)]
static SENT_APART: AtomicU64 = AtomicU64::new(0);

/// The thread that took the turn of sends last, by its id; 0 before any.
static TURN_TAKER: AtomicU32 = AtomicU32::new(0);

/// When it took it, in microseconds of the card waits' clock.
static TURN_TAKEN_AT: AtomicU64 = AtomicU64::new(0);

/// Notes this thread taking the turn of sends now.
fn taken() {
    TURN_TAKER.store(crate::card_waits::thread_id(), Ordering::Relaxed);
    TURN_TAKEN_AT.store(crate::card_waits::now_micros(), Ordering::Relaxed);
}

/// The turn of sends, waited for.
fn turn() -> MutexGuard<'static, merge::Grains> {
    let turn = SEND_TURN.lock().unwrap_or_else(PoisonError::into_inner);
    taken();
    turn
}

/// The fed heap's turn of sends as a wait for the card that stands long
/// tells it: held or free, the thread that took it last and how long ago,
/// the sends wanting it, the number below which every copy cut is on the
/// copy queue, and of the feed the sends waiting for copies' bytes, the
/// next copy's number and the copies queued with their bytes. No lock
/// waited for.
pub(crate) fn turn_told() -> String {
    let held = match SEND_TURN.try_lock() {
        Ok(_) | Err(TryLockError::Poisoned(_)) => "free",
        Err(TryLockError::WouldBlock) => "held",
    };
    let taker = TURN_TAKER.load(Ordering::Relaxed);
    let last = if taker == 0 {
        String::from("never taken")
    } else {
        format!(
            "taken last by thread {} {} ms ago",
            crate::card_waits::thread_told(taker),
            crate::card_waits::millis_since(TURN_TAKEN_AT.load(Ordering::Relaxed))
        )
    };
    let fed = crate::card_waits::unless_busy(
        &FEED,
        |feed| {
            format!(
                "sends waiting for copies' bytes {}, next copy {}, queued {} copies of {} KiB",
                feed.waiting,
                feed.next.load(Ordering::SeqCst),
                feed.backlog.0,
                feed.backlog.1 >> 10
            )
        },
        String::from("the feed's lock held"),
    );
    format!(
        "{held}, {last}, {} sends wanting it, sent through copy {}, {fed}",
        WANTING.load(Ordering::Acquire),
        SENT_THROUGH.load(Ordering::Acquire)
    )
}

/// The turn of sends for a sender pass that keeps up with the cuts, never
/// waited for: none while a submission's send wants it or another send has
/// it, as that send takes the copies.
fn free_turn() -> Option<MutexGuard<'static, merge::Grains>> {
    if WANTING.load(Ordering::Acquire) > 0 {
        return None;
    }
    let turn = match SEND_TURN.try_lock() {
        Ok(turn) => turn,
        Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
        Err(TryLockError::WouldBlock) => return None,
    };
    taken();
    (WANTING.load(Ordering::Acquire) == 0).then_some(turn)
}

/// Sends every copy cut so far to the copy queue on `host`, ahead of a
/// submission's lists.
///
/// The send waits for a sender pass that has the turn of sends, counted,
/// then until announcements still copying their bytes finish, counted as
/// the submitting thread's own wait. Small writes, including those the
/// sender thread held, are merged. The host queue waits behind the copies.
/// Arena pieces are marked as taken by this send, and dedicated buffers are
/// kept until it completes. Copies cut during the wait go in the next send.
/// Returns whether anything was sent.
pub fn send(host: &Host) -> bool {
    WANTING.fetch_add(1, Ordering::AcqRel);
    let began = std::time::Instant::now();
    let mut turn = turn();
    TURN_WAITED.fetch_add(
        u64::try_from(began.elapsed().as_micros()).unwrap_or(u64::MAX),
        Ordering::Relaxed,
    );
    WANTING.fetch_sub(1, Ordering::AcqRel);
    if lane() == Lane::Fed {
        return fed_pass(&mut turn, false, &WAITED, host).0;
    }
    send_cut(&mut turn, (false, false), &WAITED, |ups, own| {
        copy_queue::send(host, ups, own)
    })
}

/// Whether a submission sent apart leaves the fed heap's copies to the
/// thread that sends it, [`send_through`]: `RAVANA_FEED_SENT_APART`, but
/// not while `RAVANA_RACED_CONSTANTS=1` takes the constants' bytes as a
/// submission's own send goes.
pub fn sent_apart() -> bool {
    APART.on() && !crate::list::raced::on()
}

/// The number the next copy cut takes: every copy a submission prepared
/// now may need lies below it. A send that takes it waits for the copies
/// below it still taking their bytes, under the lock or on a lane.
pub fn cut_until() -> u64 {
    NEXT.0.load(Ordering::SeqCst)
}

/// Makes sure every copy cut before the one numbered `needed` is on
/// `host`'s copy queue, ahead of a submission sent apart whose lists come
/// next: at once where sends took them all, else, in the turn of sends
/// once a sender pass that has it is done, by a send of every copy cut so
/// far, as [`send`], its wait for bytes counted as another thread's than
/// the submitting thread's. Where view heaps have images, whose marks
/// carry no number, it looks in the turn of sends, which no send holds
/// while it takes marks, and sends where any wait; nothing where no copy is
/// needed, `needed` 0. Returns whether it sent anything.
pub fn send_through(host: &Host, needed: u64) -> bool {
    let images = crate::descriptor::heap_image::any();
    if needed == 0 || (!images && SENT_THROUGH.load(Ordering::Acquire) >= needed) {
        return false;
    }
    WANTING.fetch_add(1, Ordering::AcqRel);
    let mut turn = turn();
    WANTING.fetch_sub(1, Ordering::AcqRel);
    if SENT_THROUGH.load(Ordering::Acquire) >= needed && !crate::descriptor::heap_image::pending() {
        return false;
    }
    let sent = if lane() == Lane::Fed {
        fed_pass(&mut turn, false, &OTHERS_WAITED, host).0
    } else {
        send_cut(&mut turn, (false, false), &OTHERS_WAITED, |ups, own| {
            copy_queue::send(host, ups, own)
        })
    };
    #[cfg(test)]
    if sent {
        SENT_APART.fetch_add(1, Ordering::Relaxed);
    }
    sent
}

/// [`send`] for the sender thread's passes. The trailing small writes are
/// held for the next send while they total at most 4 MiB, unless
/// `RAVANA_FEED_HOLD=0` or the sender keeps up with the cuts
/// (`RAVANA_SENDER_KEEPS_UP`), when a pass sends nothing where a
/// submission's send wants the turn or another send has it,
/// `free_turn`, and else every small write of the first 1,024 copies or
/// 4 MiB queued, ringing the sender again where 256 copies or a mebibyte
/// are left. Where the fed heap's passes are promised to submissions, a
/// pass of their lane, `fed_pass`, holding nothing, which waits for the
/// turn while a promised pass is owed. Its waits for bytes count as another
/// thread's than the submitting thread's.
pub fn send_early(host: &Host) -> bool {
    let keeps_up = super::sender::keeps_up();
    let promised = lane() == Lane::Fed;
    let owed = promised && copy_queue::owed_fed() != 0;
    let mut turn = if keeps_up && !owed {
        let Some(turn) = free_turn() else {
            return false;
        };
        turn
    } else {
        turn()
    };
    let sent = if promised {
        fed_pass(&mut turn, keeps_up, &OTHERS_WAITED, host).0
    } else {
        let holding = HOLD.on() && !keeps_up;
        send_cut(
            &mut turn,
            (holding, keeps_up),
            &OTHERS_WAITED,
            |ups, own| copy_queue::send(host, ups, own),
        )
    };
    drop(turn);
    if keeps_up && feed().bell() {
        super::sender::ring();
    }
    sent
}

/// [`send`] for a sender pass promised to submissions: the copies go in
/// `pass`, and the pieces are marked with its value.
pub fn send_in(pass: &mut copy_queue::Pass, host: &Host) -> bool {
    send_cut(&mut turn(), (false, false), &OTHERS_WAITED, |ups, own| {
        copy_queue::send_in(pass, host, ups, own).then(|| pass.value())
    })
}

/// One pass of the fed heap's own lane on `host`, in the turn of sends
/// `turn` holds from its beginning to its signal, as every pass of that
/// lane is made, by the sender, a submission's thread or a thread about to
/// wait for the card: its value handed as it begins, the one promised to
/// the next pass where one is owed, then every copy cut so far taken, or
/// with `capped` and nothing promised those of the first [`PASS_COPIES`]
/// or [`PASS_BYTES`], laid out with no small write held and put in the
/// lane, its fence signalled behind them, or with nothing sent signalled
/// only where the value was promised; the pieces noted taken by the value,
/// the wait for bytes counted in `waits`. Whether anything was sent, and
/// the value signalled.
fn fed_pass(
    turn: &mut MutexGuard<'static, merge::Grains>,
    capped: bool,
    waits: &AtomicU64,
    host: &Host,
) -> (bool, Option<u64>) {
    let Some(begun) = copy_queue::begin_fed(host) else {
        return (false, None);
    };
    let mut signalled = None;
    let sent = send_cut(turn, (false, capped && !begun.owed()), waits, |ups, own| {
        signalled = copy_queue::put_fed(host, begun, ups, own);
        signalled
    });
    if signalled.is_none() && begun.owed() {
        signalled = copy_queue::put_fed(host, begun, &[], Vec::new());
    }
    (sent, signalled)
}

/// The turn of sends where no other thread has it, never waited for.
fn try_turn() -> Option<MutexGuard<'static, merge::Grains>> {
    let turn = match SEND_TURN.try_lock() {
        Ok(turn) => turn,
        Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
        Err(TryLockError::WouldBlock) => return None,
    };
    taken();
    Some(turn)
}

/// The value of the fed heap's lane a submission prepared on `host` now
/// waits for on the card, where its passes are promised to submissions:
/// every copy cut so far goes up in a pass of that value or below. Where
/// no other thread has the turn of sends: with nothing queued and nothing
/// owed, the lane's last value signalled; where a pass promised before is
/// owed, not begun, or more than 32 MiB wait, the pass this thread makes
/// itself, nothing more promised. Else the value promised to the next
/// pass, the one owed while one is, the sender woken for it. Never waits
/// for the turn; the submissions that found a pass owed and the passes made
/// here are counted, and a pass's wait for bytes as the submitting
/// thread's own.
pub fn promised_for(host: &Host) -> u64 {
    if copy_queue::owed_fed() != 0 {
        LANE_COUNTS[OWED].fetch_add(1, Ordering::Relaxed);
    }
    if let Some(mut turn) = try_turn() {
        let owed = copy_queue::owed_fed() != 0;
        if !owed && !QUEUED.load(Ordering::Acquire) && !crate::descriptor::heap_image::pending() {
            return copy_queue::sent_on(Lane::Fed);
        }
        if owed || feed().backlog.1 > HELP_BYTES {
            LANE_COUNTS[HELPS].fetch_add(1, Ordering::Relaxed);
            let (_, signalled) = fed_pass(&mut turn, false, &WAITED, host);
            return signalled.unwrap_or_else(|| copy_queue::sent_on(Lane::Fed));
        }
    }
    super::sender::promise_fed(host).unwrap_or(0)
}

/// Makes the fed heap's promised pass, where one is owed and not begun,
/// before a thread waits for the card on `host`, so nothing the card runs
/// waits on a pass no thread makes: on this thread where no other thread
/// has the turn of sends, unless another thread made it meanwhile, counted
/// apart for the threads that land flights, its wait for bytes in
/// `OTHERS_WAITED`, as no submission's preparing. Where another thread
/// has the turn, the pass is left to it, counted: its pass takes the one
/// owed where it began after the promise, and else the sender makes it, as
/// every promise wakes the sender and its passes wait for the turn while
/// one is owed, so the thread waiting never waits for the turn of sends.
/// Nothing where the fed heap's passes are not promised to submissions or
/// none is owed.
pub fn settle(host: &Host) {
    if lane() != Lane::Fed || copy_queue::owed_fed() == 0 {
        return;
    }
    let Some(mut turn) = try_turn() else {
        LANE_COUNTS[SETTLES_LEFT].fetch_add(1, Ordering::Relaxed);
        return;
    };
    if copy_queue::owed_fed() == 0 {
        return;
    }
    let made_by = if crate::list::flights::lands_here() {
        RELAY_SETTLES
    } else {
        SETTLES
    };
    LANE_COUNTS[made_by].fetch_add(1, Ordering::Relaxed);
    let _ = fed_pass(&mut turn, false, &OTHERS_WAITED, host);
}

/// [`settle`] on the process's host, where a pass is owed and the host is
/// made.
pub fn settle_made() {
    if copy_queue::owed_fed() == 0 {
        return;
    }
    if let Some(host) = crate::host::made() {
        settle(host);
    }
}

/// Takes the held small writes and every copy cut so far, or with `capped`
/// those of the first [`PASS_COPIES`] or [`PASS_BYTES`] queued, plans them
/// with [`lay_out`] and passes them to `send` with their dedicated
/// buffers, in the turn of sends `turn` holds, which the caller keeps.
/// Arena pieces are marked with the value `send` returns. With `holding`,
/// the small writes [`lay_out`] keeps are held again. Every copy cut
/// before those taken, or before the first held again, is then sent,
/// [`SENT_THROUGH`]. The wait for bytes is counted in `waits`, [`WAITED`]
/// for the submitting thread's sends while it prepares a submission, else
/// [`OTHERS_WAITED`]. First it takes what the view heaps' images were
/// marked for: the runs in the heap announced, cut before the mark that
/// copies wait is cleared and so before the send's cut, and the copies
/// into images of their own, read now, put in the same send
/// (`crate::descriptor::heap_image::flush`). Returns whether anything was
/// sent.
fn send_cut(
    turn: &mut MutexGuard<'static, merge::Grains>,
    (holding, capped): (bool, bool),
    waits: &AtomicU64,
    send: impl FnOnce(&[Up<'_>], Vec<factory::Buffer>) -> Option<u64>,
) -> bool {
    let images = crate::descriptor::heap_image::flush();
    for &(at, length) in images.fed() {
        written(at, length, Event::Images);
    }
    if !QUEUED.swap(false, Ordering::SeqCst) && images.is_empty() {
        return false;
    }
    let (entries, until) = take_until_now(capped, waits);
    let fed = FED.get();
    if fed.is_none() && images.is_empty() {
        SENT_THROUGH.fetch_max(until, Ordering::AcqRel);
        return false;
    }
    let taken = entries.len();
    let (outs, kept) = if fed.is_some() {
        lay_out(entries, holding, turn)
    } else {
        (Vec::new(), Vec::new())
    };
    let through = kept
        .iter()
        .map(|held| held.small.number)
        .fold(until, u64::min);
    MERGES[0].fetch_add(
        u64::try_from(taken - kept.len()).unwrap_or(0),
        Ordering::Relaxed,
    );
    MERGES[1].fetch_add(u64::try_from(outs.len()).unwrap_or(0), Ordering::Relaxed);
    if !kept.is_empty() {
        feed().held.extend(kept);
        QUEUED.store(true, Ordering::Release);
    }
    let image_piece = image_piece(&images);
    let mut ups: Vec<Up<'_>> = Vec::with_capacity(outs.len());
    if let Some(copy) = fed {
        let to = &copy.shader_buffer().resource;
        let base = copy.shader_buffer().at;
        ups.extend(outs.iter().map(|(at, length, piece)| Up {
            to,
            at: base + *at,
            from: &piece.buffer.resource,
            offset: piece.offset,
            length: *length,
        }));
    }
    if let Some(piece) = &image_piece {
        ups.extend(images.ups(piece));
    }
    let mut own: Vec<factory::Buffer> = outs
        .iter()
        .filter(|(_, _, piece)| piece.arena.is_none())
        .map(|(_, _, piece)| piece.buffer.clone())
        .collect();
    if let Some(piece) = image_piece.as_ref().filter(|piece| piece.arena.is_none()) {
        own.push(piece.buffer.clone());
    }
    let value = send(&ups, own).unwrap_or(u64::MAX);
    let mut held = feed();
    for (_, _, piece) in &outs {
        held.arenas.taken(piece.arena, value);
    }
    if let Some(piece) = &image_piece {
        held.arenas.taken(piece.arena, value);
    }
    drop(held);
    SENT_THROUGH.fetch_max(through, Ordering::AcqRel);
    !outs.is_empty() || image_piece.is_some()
}

/// Upload memory from the feed's arenas with the bytes of `images` laid
/// in, the copies a send makes into view heaps' images of their own; none
/// where there are none, or where none could be made, their slots then
/// marked for the next send.
fn image_piece(images: &crate::descriptor::heap_image::Flushed) -> Option<Piece> {
    if images.is_empty() {
        return None;
    }
    let Some(piece) = span_pieces(&[images.length()]).pop() else {
        images.unsent();
        return None;
    };
    images.lay(&piece);
    Some(piece)
}

/// A copy taken by a send, as seen by the planner.
#[derive(Debug)]
enum Entry {
    /// A small write.
    Small(Held),
    /// A large copy: destination offset, length, and its upload piece.
    Alone(u64, u64, Piece),
}

/// A copy to upload: destination offset, length, and its upload piece.
type Out = (u64, u64, Piece);

/// One planned upload step, before spans get their upload pieces.
#[derive(Debug)]
enum Planned {
    /// A large copy.
    Alone(Out),
    /// Merged small writes: the writes sorted by [`merge::spans`], and the
    /// spans built from them.
    Merged(Vec<merge::Small>, Vec<merge::Span>),
}

/// Plans the upload of `entries` with [`merge::plan`], over `grains` with
/// `RAVANA_COPY_PLANS_SORTED`, else over ranges. `holding` applies only
/// while the held writes total at most [`MOST_HELD`] bytes. Returns the
/// steps in order, the held writes, and the chunk of each uploaded small
/// write with whether a lane took it.
fn plan_entries(
    entries: Vec<Entry>,
    holding: bool,
    grains: &mut merge::Grains,
) -> (Vec<Planned>, Vec<Held>, Vec<(usize, bool)>) {
    let shape: Vec<(bool, u64, u64)> = entries
        .iter()
        .map(|entry| match entry {
            Entry::Small(held) => (true, held.small.at, held.small.length),
            Entry::Alone(at, length, _) => (false, *at, *length),
        })
        .collect();
    let mut spans = copy_queue::Spans::default();
    let mut plan = |hold: bool| {
        if copy_queue::sorted_plans() {
            merge::plan(&shape, hold, grains)
        } else {
            merge::plan(&shape, hold, &mut spans)
        }
    };
    let (mut steps, mut left) = plan(holding);
    let kept_bytes: u64 = left
        .iter()
        .filter_map(|&index| shape.get(index).map(|&(_, _, length)| length))
        .sum();
    if kept_bytes > MOST_HELD {
        (steps, left) = plan(false);
    }
    let mut slots: Vec<Option<Entry>> = entries.into_iter().map(Some).collect();
    let mut take = |index: usize| slots.get_mut(index).and_then(Option::take);
    let kept: Vec<Held> = left
        .iter()
        .filter_map(|&index| match take(index)? {
            Entry::Small(held) => Some(held),
            Entry::Alone(..) => None,
        })
        .collect();
    let mut chunks = Vec::new();
    let mut planned = Vec::with_capacity(steps.len());
    for step in steps {
        match step {
            merge::Step::Alone(index) => {
                if let Some(Entry::Alone(at, length, piece)) = take(index) {
                    planned.push(Planned::Alone((at, length, piece)));
                }
            }
            merge::Step::Merged(indexes) => {
                let mut writes = Vec::with_capacity(indexes.len());
                for index in indexes {
                    if let Some(Entry::Small(held)) = take(index) {
                        chunks.push((held.chunk, held.laned));
                        writes.push(held.small);
                    }
                }
                let spans = merge::spans(&mut writes, merge::MOST_SPAN);
                planned.push(Planned::Merged(writes, spans));
            }
        }
    }
    (planned, kept, chunks)
}

/// Turns `entries`, in cut order, into copies in upload order.
///
/// Large copies pass through. Small writes are merged into spans
/// ([`plan_entries`], marking `grains`). Each span gets an upload piece,
/// and its bytes are copied there with the lock released. The merged
/// writes' cached memory is then released. Returns the copies and the held
/// small writes. A span whose upload memory cannot be made is dropped and
/// counted, as for an announcement.
fn lay_out(
    entries: Vec<Entry>,
    holding: bool,
    grains: &mut merge::Grains,
) -> (Vec<Out>, Vec<Held>) {
    let (planned, kept, chunks) = plan_entries(entries, holding, grains);
    let lengths: Vec<u64> = planned
        .iter()
        .filter_map(|planned| match planned {
            Planned::Alone(_) => None,
            Planned::Merged(_, spans) => Some(spans.iter().map(|span| span.length)),
        })
        .flatten()
        .collect();
    let mut pieces = span_pieces(&lengths).into_iter();
    let mut outs = Vec::with_capacity(planned.len());
    for planned in planned {
        match planned {
            Planned::Alone(out) => outs.push(out),
            Planned::Merged(writes, spans) => {
                MERGES[2].fetch_add(u64::try_from(writes.len()).unwrap_or(0), Ordering::Relaxed);
                for span in spans {
                    let Some(piece) = pieces.next() else {
                        count(DROPPED, 1);
                        count(DROPPED + 1, span.length);
                        continue;
                    };
                    let length = usize::try_from(span.length).unwrap_or(0);
                    let into = std::ptr::with_exposed_provenance_mut::<u8>(piece.cpu());
                    let into = unsafe { std::slice::from_raw_parts_mut(into, length) };
                    merge::lay(&span, &writes, into);
                    outs.push((span.at, span.length, piece));
                }
            }
        }
    }
    let mut held = feed();
    let locked = chunks.iter().filter(|&&(_, laned)| !laned).count();
    held.smalls = held.smalls.saturating_sub(locked);
    for (chunk, _) in chunks {
        held.scratch.give_back(chunk);
    }
    (outs, kept)
}

/// Cuts upload pieces of `lengths` bytes, in order, from the feed's
/// arenas. New upload memory is made on the host with the lock released.
/// Returns fewer pieces if memory cannot be made.
fn span_pieces(lengths: &[u64]) -> Vec<Piece> {
    let mut pieces = Vec::with_capacity(lengths.len());
    let mut made: Option<Made> = None;
    while pieces.len() < lengths.len() {
        let mut held = feed();
        let mut wanted = None;
        for &length in lengths.get(pieces.len()..).unwrap_or_default() {
            match held.arenas.cut_from(length, &mut made, done()) {
                Ok(piece) => pieces.push(piece),
                Err(want) => {
                    wanted = Some(want);
                    break;
                }
            }
        }
        drop(held);
        drop(made.take());
        let Some(want) = wanted else {
            break;
        };
        match crate::host::made().and_then(|host| want.make(host)) {
            Some(fresh) => made = Some(fresh),
            None => break,
        }
    }
    pieces
}

/// Takes the held small writes, then every copy cut so far, or with
/// `capped` those of the first [`PASS_COPIES`] or [`PASS_BYTES`] queued,
/// once all of them have their bytes, with the number below which every
/// copy is taken. Counted in on the ring of marks before each look, waits
/// with the lock released, and counts the wait in `waits`. The lanes'
/// writes below that number join the copies queued in number order, once
/// no lane takes bytes for one, the wait counted too. The feed stays
/// marked queued if copies remain.
fn take_until_now(capped: bool, waits: &AtomicU64) -> (Vec<Entry>, u64) {
    let mut held = feed();
    let until = if capped {
        held.capped_until()
    } else {
        held.next.load(Ordering::SeqCst)
    };
    let marks = held.marks;
    let began = std::time::Instant::now();
    loop {
        marks.look();
        if held.taken_before(until) {
            marks.looked();
            break;
        }
        held.waiting += 1;
        held = TAKEN.wait(held).unwrap_or_else(PoisonError::into_inner);
        held.waiting -= 1;
        marks.looked();
    }
    waits.fetch_add(
        u64::try_from(began.elapsed().as_micros()).unwrap_or(u64::MAX),
        Ordering::Relaxed,
    );
    let queued = held.take_before(until);
    let mut entries: Vec<Entry> = std::mem::take(&mut held.held)
        .into_iter()
        .map(Entry::Small)
        .collect();
    drop(held);
    let laned = lanes::take_below(until, waits);
    entries.reserve(queued.len() + laned.len());
    let mut laned = laned.into_iter().peekable();
    for queued in queued {
        while let Some(held) = laned.next_if(|held| held.small.number < queued.number) {
            entries.push(Entry::Small(held));
        }
        entries.push(entry_of(queued));
    }
    entries.extend(laned.map(Entry::Small));
    (entries, until)
}

/// The copy `queued` as the planner sees it.
fn entry_of(queued: Queued) -> Entry {
    match queued.source {
        Source::Piece(piece) => Entry::Alone(queued.at, queued.length, piece),
        Source::Scratch { chunk, bytes } => Entry::Small(Held {
            small: merge::Small {
                number: queued.number,
                at: queued.at,
                length: queued.length,
                bytes,
            },
            chunk,
            laned: false,
        }),
    }
}

/// The microseconds the submitting thread's own sends and passes, made
/// while it prepares a submission, waited for copies' bytes an announcement
/// was still taking, since the last ask.
static WAITED: AtomicU64 = AtomicU64::new(0);

/// The microseconds every other send and pass of the fed heap waited for
/// copies' bytes an announcement was still taking, since the last ask: the
/// sender's, the thread's that sends a submission apart and those made
/// before a wait for the card on whichever thread, the submitting thread's
/// waits for flights to land among them.
static OTHERS_WAITED: AtomicU64 = AtomicU64::new(0);

/// The microseconds the submitting thread's own sends and passes made
/// while it prepares a submission waited for copies' bytes an announcement
/// was still taking since the last ask, taken.
pub fn waited_micros() -> u64 {
    WAITED.swap(0, Ordering::Relaxed)
}

/// The microseconds every other send and pass of the fed heap waited for
/// copies' bytes an announcement was still taking since the last ask,
/// `OTHERS_WAITED`, taken.
pub fn others_waited_micros() -> u64 {
    OTHERS_WAITED.swap(0, Ordering::Relaxed)
}

/// The microseconds the submissions' sends waited for the turn of sends a
/// sender pass held since the last ask, taken.
pub fn turn_waited_micros() -> u64 {
    TURN_WAITED.swap(0, Ordering::Relaxed)
}

/// Tells what the feed queued in the last second, when the heap is fed:
/// copies and kibibytes by announcement, ranges refused in the card's own
/// memory and dropped before the card buffer was made, with their
/// kibibytes, and reads that could not read every byte. Then calls
/// [`merged`].
fn speak(frames: u64, _long: bool) {
    merged(frames);
    let counts: [u64; 2 * EVENTS + 5] =
        std::array::from_fn(|at| COUNTS[at].swap(0, Ordering::Relaxed));
    if counts.iter().all(|&amount| amount == 0) {
        return;
    }
    let event = |kind: Event| {
        let at = 2 * kind as usize;
        format!("{} ({} KiB)", counts[at], counts[at + 1] >> 10)
    };
    tracing::info!(
        target: "d3d12",
        write_backs = event(Event::WriteBack),
        flips = event(Event::Flip),
        transient_releases = event(Event::TransientRelease),
        transient_kicks = event(Event::TransientKick),
        transient_retired = event(Event::TransientRetired),
        materials = event(Event::Material),
        record_pool = event(Event::RecordPool),
        instance_lists = event(Event::InstanceLists),
        ours = event(Event::Layer),
        images = event(Event::Images),
        refused = counts[REFUSED],
        refused_kib = counts[REFUSED + 1] >> 10,
        dropped = counts[DROPPED],
        dropped_kib = counts[DROPPED + 1] >> 10,
        partly_read = counts[PARTLY_READ],
        "the fed graphics heap's copies queued in the last second, by announcement"
    );
}

/// Logs the last second's merge counts over `frames` frames: copies taken
/// by sends, copies uploaded, small writes merged, and small writes over
/// the caps; and of the heap's own lane the passes submissions' threads
/// made themselves, the submissions that found a promised pass owed, the
/// passes threads about to wait for the card made, apart those the threads
/// that land flights made, and the waits for the card that left a pass
/// owed to the thread that had the turn of sends or to the sender. Copies
/// taken and uploaded per frame also go to the panels. Then, where any
/// were, the threads' lanes' counts, `lanes::told`.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's copies are far below 2^52"
)]
fn merged(frames: u64) {
    let [taken, sent, merged, past] = MERGES
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed));
    let lane = LANE_COUNTS
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed));
    let [helps, owed, settles, relay_settles, settles_left] = lane;
    let per = frames.max(1) as f64;
    crate::output::overlay::fed_second(taken as f64 / per, sent as f64 / per);
    let [laned, no_block, changing, waits, waited, let_go, made] = lanes::told();
    if laned + no_block + changing + waits > 0 {
        tracing::info!(target: "d3d12", laned, no_block, changing, waits, waited_us = waited, let_go, lanes = made, "fed heap small writes in the last second taken on their threads' own lanes (RAVANA_FEED_LANES): the writes, the small announcements that took the feed's lock for want of a block of cached memory and while the card's own ranges changed, the sends that waited for a lane still taking bytes below their cut and their microseconds, the blocks of idle lanes sends let go, and the lanes made");
    }
    if taken == 0 && past == 0 && lane.iter().all(|&count| count == 0) {
        return;
    }
    tracing::info!(target: "d3d12", taken, sent, merged, past_caps = past, helps, owed, settles, relay_settles, settles_left, "fed heap copies in the last second: taken by sends and uploaded after merging small writes (RAVANA_FEED_MERGE); and of its passes promised to submissions (RAVANA_FEED_PROMISED) those the submitting thread made itself, the submissions that found one promised before still owed, those threads about to wait for the card made, the threads that land flights apart, and the waits for the card that left one owed to the thread that had the turn of sends or to the sender");
}

#[cfg(test)]
mod tests;
