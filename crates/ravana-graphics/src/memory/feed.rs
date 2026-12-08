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
//! card removal.
//!
//! The feed's lock holds what the feed holds; upload memory is made with
//! no lock held, as every submission takes the lock, and a range waiting
//! for it is worked out again under the lock before it is cut. An
//! announcement cuts its pieces and queues their copies under the lock, in
//! the order cut, then takes the bytes into them with the lock let go and
//! marks them taken under it again, so the title's threads announcing
//! together wait for none of one another's bytes; a submission sends every
//! copy cut before it began, waiting for the bytes of those still being
//! taken, so copies go up in the order cut and none before its bytes. A
//! copy cut later takes bytes no older than its own announcement, which
//! comes after every write it announces, so the card ends with the newest.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, PoisonError};

use ravana_core::switches::{Flag, Rule};

use super::arena::{Arenas, Made, Piece, Want};
use super::copy::Copy;
use super::copy_queue::{self, Up};
use super::factory::{self, Kind};
use crate::host::Host;

/// Whether the heap may be fed: `RAVANA_HEAP_FEED`, on unless 0.
static HEAP_FEED: Flag = Flag::new("RAVANA_HEAP_FEED", Rule::OnUnlessZero);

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
}

/// How many kinds of [`Event`] there are.
const EVENTS: usize = 9;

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

/// A copy queued: `length` bytes of `piece` to `at` in the card buffer,
/// numbered in the order the pieces were cut.
#[derive(Debug)]
struct Queued {
    /// The upload memory its bytes lie in.
    piece: Piece,
    /// Where they go in the card buffer.
    at: u64,
    /// How many.
    length: u64,
    /// Its number, in the order pieces are cut.
    number: u64,
    /// Whether its bytes are in its piece: an announcement takes them with
    /// the lock let go once the piece is cut.
    taken: bool,
}

/// A copy an announcement cut and queued, whose bytes it takes with the
/// feed's lock let go: its number, the title address its bytes come from,
/// where they go in upload memory and how many.
#[derive(Debug, Clone, Copy)]
struct Cut {
    /// The copy's number.
    number: u64,
    /// The title address of its first byte.
    from: usize,
    /// Where its bytes go in upload memory.
    into: usize,
    /// How many bytes.
    length: usize,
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
    /// The number the next copy cut takes.
    next: u64,
    /// The number of the first copy queued; the next's while none is.
    front: u64,
    /// The sends waiting for the bytes of copies cut before them.
    waiting: u32,
}

/// The feed.
static FEED: Mutex<Feed> = Mutex::new(Feed {
    heap: None,
    queued: Vec::new(),
    arenas: Arenas::new(),
    cards_own: Vec::new(),
    next: 0,
    front: 0,
    waiting: 0,
});

/// Told, while a send waits, when an announcement has taken its copies'
/// bytes.
static TAKEN: Condvar = Condvar::new();

/// The feed, its lock taken.
fn feed() -> std::sync::MutexGuard<'static, Feed> {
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
    true
}

impl Feed {
    /// The copy of title bytes `[from, to)` of the heap, whose card buffer
    /// starts at title address `start`, queued with the next number, its
    /// piece of upload memory cut and its bytes not taken yet; upload
    /// memory `made` with the lock let go taken first.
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
        let piece = self.arenas.cut_from(length, made, copy_queue::finished())?;
        let number = self.next;
        self.next += 1;
        let cut = Cut {
            number,
            from,
            into: piece.cpu(),
            length: to - from,
        };
        self.queued.push(Queued {
            piece,
            at: u64::try_from(from - start).unwrap_or(0),
            length,
            number,
            taken: false,
        });
        QUEUED.store(true, Ordering::Release);
        Ok(cut)
    }

    /// The copies `cuts` have their bytes: marked so, and a send waiting
    /// for them told.
    fn mark(&mut self, cuts: &[Cut]) {
        for cut in cuts {
            let place = cut
                .number
                .checked_sub(self.front)
                .and_then(|place| usize::try_from(place).ok());
            if let Some(queued) = place.and_then(|place| self.queued.get_mut(place)) {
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

    /// Whether every copy numbered below `until` has its bytes.
    fn taken_before(&self, until: u64) -> bool {
        self.queued
            .iter()
            .take_while(|queued| queued.number < until)
            .all(|queued| queued.taken)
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
        self.front = self.queued.first().map_or(self.next, |left| left.number);
        if !self.queued.is_empty() {
            QUEUED.store(true, Ordering::Release);
        }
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

/// `[from, to)` without the ranges in `skip`, sorted and apart, in order.
fn outside(from: usize, to: usize, skip: &[(usize, usize)]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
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
/// into it with the lock let go, then marked taken; what lies in the
/// card's own ranges is refused, counted. Before the card buffer is made
/// they are dropped, counted, as its first fill carries them. Called from
/// any title thread. Where a range needs upload memory not yet made, the
/// lock is let go while it is made on `host` and the announcement goes on
/// from that range with the lock taken again, the card's own ranges as
/// they are then.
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
        let mut cuts = Vec::new();
        if from < to {
            let pieces = outside(from, to, &held.cards_own);
            let mut kept = 0;
            for (low, high) in pieces {
                match held.cut(heap.start, (low, high), &mut made) {
                    Ok(cut) => {
                        cuts.push(cut);
                        kept += high - low;
                        count(2 * event as usize, 1);
                        count(
                            2 * event as usize + 1,
                            u64::try_from(high - low).unwrap_or(0),
                        );
                    }
                    Err(want) => {
                        wanted = Some((want, low));
                        break;
                    }
                }
            }
            let passed = wanted.as_ref().map_or(to, |&(_, low)| low) - from;
            if kept < passed {
                if !refused_once {
                    count(REFUSED, 1);
                    refused_once = true;
                }
                count(REFUSED + 1, u64::try_from(passed - kept).unwrap_or(0));
            }
        }
        drop(held);
        drop(made.take());
        if !cuts.is_empty() {
            cuts.iter().copied().for_each(take);
            feed().mark(&cuts);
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
/// `ranges`: what an announcement holds there is refused.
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
    feed().cards_own = joined;
}

/// Whether copies wait for a submission.
pub fn queued() -> bool {
    QUEUED.load(Ordering::Acquire)
}

/// The turn of sends: one at a time, from taking the copies to their
/// send's fence, so copies cut earlier never go up after later ones and a
/// submission's send waits for one the sender has begun.
static SEND_TURN: Mutex<()> = Mutex::new(());

/// Ahead of a submission's lists on `host`, and at the sender's passes
/// between submissions: every copy cut so far goes to the copy queue in
/// the order cut, once the bytes of those an announcement is still taking
/// are in, the host's queue behind them where the lists go to it, and the
/// pieces of arenas they read noted taken by that send; buffers of their
/// own are kept until it has run. Copies cut while it waits are left for
/// the next send. In the turn of sends; whether anything went.
pub fn send(host: &Host) -> bool {
    send_cut(|ups, own| copy_queue::send(host, ups, own))
}

/// What [`send`] does, the copies put on the copy queue in `pass`, the
/// sender's pass of sends, whose value the pieces are noted taken by.
pub fn send_in(pass: &mut copy_queue::Pass, host: &Host) -> bool {
    send_cut(|ups, own| copy_queue::send_in(pass, host, ups, own).then(|| pass.value()))
}

/// Every copy cut so far, once its bytes are in, given to `send` in the
/// order cut with the buffers of their own, in the turn of sends, the
/// pieces of arenas noted taken by the value `send` gives. Whether
/// anything went.
fn send_cut(send: impl FnOnce(&[Up], Vec<factory::Buffer>) -> Option<u64>) -> bool {
    let _turn = SEND_TURN.lock().unwrap_or_else(PoisonError::into_inner);
    if !QUEUED.swap(false, Ordering::AcqRel) {
        return false;
    }
    let queued = take_until_now();
    let Some(copy) = FED.get() else {
        return false;
    };
    let to = copy.shader_buffer().resource.clone();
    let ups: Vec<Up> = queued
        .iter()
        .map(|waiting| Up {
            to: to.clone(),
            at: waiting.at,
            from: waiting.piece.buffer.resource.clone(),
            offset: waiting.piece.offset,
            length: waiting.length,
        })
        .collect();
    let own: Vec<factory::Buffer> = queued
        .iter()
        .filter(|waiting| waiting.piece.arena.is_none())
        .map(|waiting| waiting.piece.buffer.clone())
        .collect();
    let value = send(&ups, own).unwrap_or(u64::MAX);
    let mut held = feed();
    for waiting in &queued {
        held.arenas.taken(waiting.piece.arena, value);
    }
    !queued.is_empty()
}

/// The copies cut before now, taken out of the queue in the order cut once
/// every one of them has its bytes, waiting meanwhile with the lock let go,
/// the wait counted; the feed still marked queued where copies cut since
/// are left.
fn take_until_now() -> Vec<Queued> {
    let mut held = feed();
    let until = held.next;
    let began = std::time::Instant::now();
    while !held.taken_before(until) {
        held.waiting += 1;
        held = TAKEN.wait(held).unwrap_or_else(PoisonError::into_inner);
        held.waiting -= 1;
    }
    WAITED.fetch_add(
        u64::try_from(began.elapsed().as_micros()).unwrap_or(u64::MAX),
        Ordering::Relaxed,
    );
    held.take_before(until)
}

/// The microseconds sends waited for copies' bytes an announcement was
/// still taking, since the last ask.
static WAITED: AtomicU64 = AtomicU64::new(0);

/// The microseconds sends waited for copies' bytes an announcement was
/// still taking since the last ask, taken.
pub fn waited_micros() -> u64 {
    WAITED.swap(0, Ordering::Relaxed)
}

/// Tells what the feed queued in the last second, when the heap is fed:
/// copies and kibibytes by announcement, ranges refused in the card's own
/// memory and dropped before the card buffer was made, with their
/// kibibytes, and reads that could not read every byte.
fn speak(_frames: u64, _long: bool) {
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
        refused = counts[REFUSED],
        refused_kib = counts[REFUSED + 1] >> 10,
        dropped = counts[DROPPED],
        dropped_kib = counts[DROPPED + 1] >> 10,
        partly_read = counts[PARTLY_READ],
        "the fed graphics heap's copies queued in the last second, by announcement"
    );
}

#[cfg(test)]
mod tests;
