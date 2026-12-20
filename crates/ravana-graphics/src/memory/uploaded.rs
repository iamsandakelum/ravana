//! Buffer objects of the game's write-combined and coherent heaps that its
//! processor writes and the card only reads. Which buffers are such
//! objects is decided as the game makes them, at the moment the making
//! asks the device for a resource at the buffer's memory, so whatever the
//! making itself sets up there already finds the object, or at the
//! making's return when it asked for none: the making allocated the
//! object's memory, or was handed memory no other buffer holds, all of it
//! in the write-combined heap or in a reservation labelled coherent; it is
//! bound for no write of the card's (unordered access, or a copy's
//! destination; a member of the ring of buffer objects is judged without
//! its copy-destination bit); and it is not marked as read back by the
//! processor. An object's copy is made in the card's memory at its first
//! use, a piece of the objects' shelf when it is small (`super::shelf`),
//! the whole object then taken from title memory and queued before the
//! copy can be found, and taken again at every close of a write lock on it;
//! the uploads go up on the copy queue ahead of the next submission, and
//! nothing asks the write log about the object, brings it up, compares it
//! or brings it back. A list that reads it while a write lock on it is
//! open is noted, and its bytes as they are then go up ahead of that
//! list's submission, taken on the helpers and the submitting thread
//! together, a megabyte a piece of work. Programs reading it through a
//! record by address name it to no list: while the address map's places
//! are kept current for them, an object is listed as a write lock on it
//! opens, and each submission keeping them current sends up so the listed
//! ones still open whose copies the map names (`super::address::keep`).
//! Every upload's piece of upload memory is cut and its copy queued under
//! the uploads' lock and its bytes taken with the lock let go, so the
//! threads taking objects' bytes wait for none of one another's, and a
//! send waits for the bytes of every upload cut before it. A read lock on
//! it, shader writes declared on its copy, a title copy into it, or a
//! write of Ravana's into its title memory take it out of the class for
//! good: the slots made on its copy are made
//! again at their next use, and from then on it is copied as any other
//! buffer. A copy or upload memory that cannot be had takes it out too,
//! so no copy is ever read before its bytes are there. Its release takes
//! it out of the registry; lists holding its copy keep it.
//! The class is on unless `RAVANA_BUFFER_OBJECTS=0`. With
//! `RAVANA_BUFFER_OBJECTS_CHECK=1`
//! each object's bytes are digested at its registration, at every upload
//! and at a close before its first use, and a sweep digests up to 16 MiB of
//! objects with no lock open each frame: one whose bytes changed with no
//! event between is a write of the title's outside its locks, counted and
//! told. With `RAVANA_LOCKED_PARTS=1` an upload after the first takes only
//! the parts of the object its write locks reached since the last, the
//! rest of its copy standing as it was, where a write lock's close and a
//! use under an open lock took the whole object; never with the check.
//! With `RAVANA_WRITTEN_PARTS=1` an upload after the first takes only the
//! 4 KiB parts of the object the write log found written since the last,
//! asked over the object alone, the whole object where the log cannot say;
//! never with the check. With `RAVANA_CLOSES_ASIDE` a write lock's close
//! hands its upload to a helper, taken before the object's next lock or
//! release and before a submission's sends; never with the check.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError, RwLock, Weak};

use ravana_core::switches::{Flag, Rule};

use super::arena::{Arenas, Made, Piece};
use super::copy::Copy;
use super::copy_queue::{self, Up};
use super::factory::{self, Kind};
use super::finals::{Buffer, Lock};
use super::shelf::Shelf;
use crate::host::Host;

/// Whether buffer objects are registered: `RAVANA_BUFFER_OBJECTS`, on
/// unless 0.
static BUFFER_OBJECTS: Flag = Flag::new("RAVANA_BUFFER_OBJECTS", Rule::OnUnlessZero);

/// Whether the tests register objects whatever the switch says.
#[cfg(test)]
pub(crate) static TESTED: AtomicBool = AtomicBool::new(false);

/// Whether objects are swept for writes with no event:
/// `RAVANA_BUFFER_OBJECTS_CHECK`, only with 1.
static CHECK: Flag = Flag::new("RAVANA_BUFFER_OBJECTS_CHECK", Rule::OnlyIfOne);

/// Whether the tests sweep objects whatever the switch says.
#[cfg(test)]
pub(crate) static CHECK_TESTED: AtomicBool = AtomicBool::new(false);

/// Whether an object's uploads after its first take only the parts its
/// write locks wrote since its last: `RAVANA_LOCKED_PARTS`, on unless 0.
static LOCKED_PARTS: Flag = Flag::new("RAVANA_LOCKED_PARTS", Rule::OnUnlessZero);

/// Whether the tests upload the parts locks wrote whatever the switch
/// says.
#[cfg(test)]
pub(crate) static PARTS_TESTED: AtomicBool = AtomicBool::new(false);

/// Whether a write lock's close on an object hands its upload to a
/// helper, the game's thread only listing it: `RAVANA_CLOSES_ASIDE`, on
/// unless 0.
#[cfg_attr(
    test,
    expect(dead_code, reason = "tests hand closes aside only as each test says")
)]
static CLOSES_ASIDE: Flag = Flag::new("RAVANA_CLOSES_ASIDE", Rule::OnUnlessZero);

/// Whether the tests hand closes' uploads to a helper.
#[cfg(test)]
pub(crate) static ASIDE_TESTED: AtomicBool = AtomicBool::new(false);

/// Whether an object's uploads after its first take only the 4 KiB parts
/// of it the write log found written since its last:
/// `RAVANA_WRITTEN_PARTS`, on unless 0.
static WRITTEN_PARTS: Flag = Flag::new("RAVANA_WRITTEN_PARTS", Rule::OnUnlessZero);

/// Whether the tests upload the parts the write log found written
/// whatever the switch says.
#[cfg(test)]
pub(crate) static WRITTEN_TESTED: AtomicBool = AtomicBool::new(false);

/// Whether uploads take only the parts the write log found written:
/// `RAVANA_WRITTEN_PARTS=1` or a test's word, and never with the check.
fn written_wanted() -> bool {
    #[cfg(test)]
    if WRITTEN_TESTED.load(Ordering::Relaxed) {
        return !checking();
    }
    WRITTEN_PARTS.on() && !checking()
}

/// The bytes of one of the write log's parts of a page.
const LOG_PART: usize = ravana_watch::BLOCK / 16;

/// Whether uploads take only the parts write locks wrote:
/// `RAVANA_LOCKED_PARTS=1` or a test's word, and never with the check,
/// which digests whole objects.
fn parts_wanted() -> bool {
    #[cfg(test)]
    if PARTS_TESTED.load(Ordering::Relaxed) {
        return !checking();
    }
    LOCKED_PARTS.on() && !checking()
}

/// Whether write locks' closes hand their uploads to a helper:
/// `RAVANA_CLOSES_ASIDE`, in tests as a test says, and never with the
/// check.
fn closes_aside() -> bool {
    #[cfg(test)]
    {
        ASIDE_TESTED.load(Ordering::Relaxed) && !checking()
    }
    #[cfg(not(test))]
    {
        CLOSES_ASIDE.on() && !checking()
    }
}

/// The bytes of objects the sweep digests in a frame, at most.
const SWEEP_BYTES: usize = 16 << 20;

/// One past the frame the sweep last ran in.
static SWEPT: AtomicU64 = AtomicU64::new(0);

/// Where the sweep goes on from: past the last object it digested.
static CURSOR: AtomicUsize = AtomicUsize::new(0);

/// The XMem flags and protection of the game's write-combined heap.
const WRITE_COMBINED_HEAP: (u64, u32) = (0x283, 0x2404);

/// The label in a reservation's protection of memory the card reads
/// coherently.
const COHERENT: u32 = 0x2_0000;

/// The step a copy's bytes are made on.
const COPY_STEP: u64 = 64 << 10;

/// The shelf the objects' small copies are cut from, in the card's memory.
static SHELF: Shelf = Shelf::new(Kind::Unordered);

/// The bit of a buffer's memory flags its making sets when it allocated
/// the memory.
const ALLOCATED: u16 = 4;

/// The heap an object lies in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Heap {
    /// The write-combined heap.
    WriteCombined = 0,
    /// A reservation labelled coherent.
    Coherent = 1,
}

/// Why a buffer the game made is not an object of the class.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Out {
    /// Bound for a write of the card's.
    CardWrites = 0,
    /// Marked as read back by the processor.
    ReadBack = 1,
    /// Its memory lies outside both heaps, or partly.
    Elsewhere = 2,
    /// Its memory was handed to it and another buffer holds part of it.
    Over = 3,
    /// Its memory was handed to it and the device made a resource there
    /// as it was made.
    Api = 4,
    /// The card writes it and the processor reads it back: another class.
    ReadBackObject = 5,
}

/// Why an object left the class.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Leave {
    /// A read lock on it: the processor reads there.
    ReadLock = 1,
    /// A list declared shader writes on its copy.
    ShaderWrites = 2,
    /// A title copy, a resolve or a write of the card's into title memory
    /// wrote into it.
    CopyDestination = 3,
    /// Ravana wrote its title memory.
    OurWrite = 4,
    /// Its copy or upload memory could not be had.
    NoMemory = 5,
}

/// What the game asks of a buffer as it starts making it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "four answers the game's making gives apart"
)]
pub struct Creating {
    /// Its bind flags.
    pub bind: u16,
    /// Its memory flags as they stand before the making.
    pub flags: u16,
    /// Whether the making allocates its memory.
    pub allocates: bool,
    /// Whether the making is given initial data.
    pub initial_data: bool,
    /// Whether it is made by a ring's fill.
    pub ring: bool,
    /// Whether that ring is the ring of buffer objects.
    pub object_ring: bool,
    /// Whether that ring is one whose members the card writes,
    /// `super::taken`.
    pub taken_ring: bool,
}

impl Creating {
    /// The bind flags the class judges it by: a member of the ring of
    /// buffer objects without its copy-destination bit, where unordered
    /// access is not bound.
    pub(crate) const fn class_bind(self) -> u16 {
        if self.object_ring && self.bind & 0x80 == 0 {
            self.bind & !0x100
        } else {
            self.bind
        }
    }

    /// Whether it is a texture.
    pub(crate) const fn texture(self) -> bool {
        self.flags & 0x1F80 == 0x980
    }
}

/// A making under way on a thread: what it asked, the first resource the
/// device made inside it, the object registered then and what was decided.
#[derive(Debug)]
struct Making {
    /// What it asked.
    asked: Creating,
    /// The first range the device made a buffer resource over inside it.
    registered: Option<(usize, usize)>,
    /// The object registered then.
    object: Option<Arc<Object>>,
    /// Why it was left out, when it was.
    out: Option<Out>,
    /// Whether it was made the card's: a read-back object,
    /// `super::readbacks`, or taken, `super::taken`.
    owned: bool,
}

thread_local! {
    /// The making under way on this thread.
    static MAKING: RefCell<Option<Making>> = const { RefCell::new(None) };
}

/// A buffer object of the class, or one that left it.
#[derive(Debug)]
pub struct Object {
    /// Its first byte.
    start: usize,
    /// Its bytes.
    length: usize,
    /// The heap it lies in.
    heap: Heap,
    /// Whether its memory was handed to its making.
    borrowed: bool,
    /// 0 while in the class, else the [`Leave`] it left by.
    left: AtomicU8,
    /// The write locks open on it now.
    open: AtomicU32,
    /// Its opens, closes and uploads so far.
    events: AtomicU64,
    /// With the check, the digest of the bytes its copy holds, or of its
    /// title memory before its first use; 0 when not known.
    hash: AtomicU64,
    /// Its copy, once made.
    copy: Mutex<Option<Arc<Copy>>>,
    /// What its write locks did since its last upload, with
    /// `RAVANA_LOCKED_PARTS=1`.
    parts: Mutex<Parts>,
    /// With `RAVANA_WRITTEN_PARTS=1`, the write log's answer its last
    /// upload was taken after; 0 for none known.
    stamp: AtomicU64,
    /// Whether the upload of its last write lock's close waits for a
    /// helper; held while that upload is taken, so a lock on it waits for
    /// it.
    closing: Mutex<bool>,
    /// Whether it is among the objects listed open, [`OPEN_OBJECTS`].
    listed: AtomicBool,
}

/// What an object's write locks did since its last upload: the title
/// ranges they wrote, in order and apart, and those of the write locks
/// open now, which may write more.
#[derive(Debug, Default)]
struct Parts {
    /// The ranges written since the last upload.
    written: Vec<(usize, usize)>,
    /// The ranges of the write locks open now, one per lock.
    open: Vec<(usize, usize)>,
}

/// `ranges` with `[from, to)` joined in, in order and apart.
fn joined(ranges: &mut Vec<(usize, usize)>, (from, to): (usize, usize)) {
    ranges.push((from, to));
    ranges.sort_unstable();
    let mut out: Vec<(usize, usize)> = Vec::with_capacity(ranges.len());
    for &(low, high) in ranges.iter() {
        match out.last_mut() {
            Some(last) if low <= last.1 => last.1 = last.1.max(high),
            _ => out.push((low, high)),
        }
    }
    *ranges = out;
}

impl Parts {
    /// The ranges written since the last upload, taken for an upload now:
    /// from then on those of the locks open still, as they may write more.
    fn take(&mut self) -> Vec<(usize, usize)> {
        let mut still = Vec::new();
        for &range in &self.open {
            joined(&mut still, range);
        }
        std::mem::replace(&mut self.written, still)
    }
}

/// The part of `object` that `lock` reaches; none where it reaches none.
fn lock_range(object: &Object, lock: &Lock) -> Option<(usize, usize)> {
    let from = lock.pointer.max(object.start);
    let to = lock
        .pointer
        .saturating_add(lock.size)
        .min(object.start + object.length);
    (from < to).then_some((from, to))
}

impl Object {
    /// Its title range, start and bytes.
    pub fn range(&self) -> (usize, usize) {
        (self.start, self.length)
    }

    /// Whether it is in the class still.
    pub fn in_class(&self) -> bool {
        self.left.load(Ordering::Acquire) == 0
    }

    /// Whether a write lock on it is open now.
    pub fn lock_open(&self) -> bool {
        self.open.load(Ordering::Acquire) > 0
    }

    /// Its opens, closes and uploads so far.
    pub fn events(&self) -> u64 {
        self.events.load(Ordering::Acquire)
    }

    /// It leaves the class for `why`, the first reason alone counted; the
    /// slots made on its copy are made again at their next use.
    pub fn leave(&self, why: Leave) {
        if self
            .left
            .compare_exchange(0, why as u8, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        super::table::answers_moved_between(self.start, self.start + self.length);
        count(LEFT + why as usize - 1, 1);
        if let Some(copy) = self.copy() {
            LEFT_COPIES
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(Arc::downgrade(&copy));
        }
    }

    /// Its copy, once made.
    fn copy(&self) -> Option<Arc<Copy>> {
        self.copy
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// An object of the class over the `length` bytes at `start` of the
    /// write-combined heap, registered nowhere and with no copy, `open`
    /// write locks open on it, for the tests.
    #[cfg(test)]
    pub(crate) fn tested(start: usize, length: usize, open: u32) -> Arc<Self> {
        Arc::new(Self {
            start,
            length,
            heap: Heap::WriteCombined,
            borrowed: false,
            left: AtomicU8::new(0),
            open: AtomicU32::new(open),
            events: AtomicU64::new(0),
            hash: AtomicU64::new(0),
            copy: Mutex::new(None),
            parts: Mutex::new(Parts::default()),
            stamp: AtomicU64::new(0),
            closing: Mutex::new(false),
            listed: AtomicBool::new(false),
        })
    }
}

/// The objects by start; they never overlap.
static OBJECTS: RwLock<BTreeMap<usize, Arc<Object>>> = RwLock::new(BTreeMap::new());

/// The span the objects cover, for lookups outside it to answer with no
/// lock.
static SPAN: super::span::Span = super::span::Span::new();

/// Whether any object was registered, asked first on the busy paths.
static ANY: AtomicBool = AtomicBool::new(false);

/// The write locks opened on objects of the class since the start.
static OPENED: AtomicU64 = AtomicU64::new(0);

/// Whether the release of buffers on memory handed to them is heard, which
/// objects on such memory need.
static BORROWED_RELEASES: AtomicBool = AtomicBool::new(false);

/// The copies of objects that left the class, whose slots are to be made
/// again.
static LEFT_COPIES: Mutex<Vec<Weak<Copy>>> = Mutex::new(Vec::new());

/// The objects of the class a write lock opened on while they are listed
/// (`super::address::lists_open_objects`), each once, until a submission
/// that keeps the address map's places current finds every lock on one
/// closed, the object out of the class or its memory released.
static OPEN_OBJECTS: Mutex<Vec<Arc<Object>>> = Mutex::new(Vec::new());

/// What [`COUNTS`] counts, in order.
#[derive(Debug, Clone, Copy)]
enum Counted {
    /// Objects registered, in the write-combined heap.
    Registered = 0,
    /// Objects registered in a coherent reservation.
    RegisteredCoherent = 1,
    /// Their bytes.
    RegisteredBytes = 2,
    /// Objects registered as the device made their resource.
    ByDevice = 3,
    /// Objects registered at their making's return.
    AtReturn = 4,
    /// Objects on memory handed to their making.
    Borrowed = 5,
    /// Objects let go at a making over them.
    Stale = 6,
    /// Objects released.
    Released = 7,
    /// Write locks opened.
    Opened = 8,
    /// Closes of a write lock seen open.
    Closes = 9,
    /// Closes of a write lock not seen open.
    ClosesUnseen = 10,
    /// Closes before the object's first use, which reads title memory.
    ClosesBeforeUse = 11,
    /// Uploads at first use.
    FirstUploads = 12,
    /// Uploads at a close.
    CloseUploads = 13,
    /// Uploads ahead of a submission that read the object under an open
    /// lock.
    OpenUploads = 14,
    /// The uploads' bytes.
    UploadBytes = 15,
    /// Uses under an open lock.
    OpenUses = 16,
    /// Objects submitted with a lock open still.
    SubmittedOpen = 17,
    /// Copies of title memory made over the two heaps by the windows.
    Windows = 18,
    /// Objects the sweep digested.
    Swept = 19,
    /// Their bytes.
    SweptBytes = 20,
    /// Objects the sweep found changed with no event.
    ChangedUnseen = 21,
    /// Objects left, by [`Leave`], from here.
    Left = 22,
    /// Buffers left out, by [`Out`], from here.
    Out = 27,
}

/// Where [`COUNTS`] counts objects left, by [`Leave`].
const LEFT: usize = Counted::Left as usize;

/// Where [`COUNTS`] counts buffers left out, by [`Out`].
const OUT: usize = Counted::Out as usize;

/// Where [`COUNTS`] counts the bytes uploads left out as no write lock
/// wrote them since the last, with `RAVANA_LOCKED_PARTS=1`, or the write
/// log found none of them written, with `RAVANA_WRITTEN_PARTS=1`.
const SAVED: usize = OUT + 6;

/// Where [`COUNTS`] counts the write locks opened on objects that reach
/// all of their object, then those that reach only part of it.
const LOCK_SHAPES: usize = OUT + 7;

/// Where [`COUNTS`] counts the uploads that went whole as the write log
/// could not say what was written, with `RAVANA_WRITTEN_PARTS=1`.
const WRITTEN_UNKNOWN: usize = OUT + 9;

/// How many kinds [`COUNTS`] counts.
const COUNTED: usize = OUT + 10;

/// What was counted since the meter last spoke, in the order of
/// [`Counted`].
static COUNTS: [AtomicU64; COUNTED] = [const { AtomicU64::new(0) }; COUNTED];

/// Whether the line was given to the meter.
static SPEAKING: AtomicBool = AtomicBool::new(false);

/// Counts `amount` at `at` of [`COUNTS`].
fn count(at: usize, amount: u64) {
    COUNTS[at].fetch_add(amount, Ordering::Relaxed);
}

/// Counts `amount` of `what`.
fn tally(what: Counted, amount: u64) {
    count(what as usize, amount);
}

/// The objects, read.
fn objects() -> std::sync::RwLockReadGuard<'static, BTreeMap<usize, Arc<Object>>> {
    OBJECTS.read().unwrap_or_else(PoisonError::into_inner)
}

/// The objects, to change, their span set as the change ends.
fn objects_mut() -> super::span::Changing<'static, Object> {
    super::span::Changing::new(
        OBJECTS.write().unwrap_or_else(PoisonError::into_inner),
        &SPAN,
    )
}

impl super::span::Spanned for Object {
    /// The address past its last byte.
    fn end(&self) -> usize {
        self.start + self.length
    }
}

/// Whether buffer objects are registered at all: `RAVANA_BUFFER_OBJECTS`,
/// or a test that turned them on.
pub fn wanted() -> bool {
    #[cfg(test)]
    if TESTED.load(Ordering::Relaxed) {
        return true;
    }
    BUFFER_OBJECTS.on()
}

/// Whether objects are swept for writes with no event:
/// `RAVANA_BUFFER_OBJECTS_CHECK`, or a test that turned the sweep on.
fn checking() -> bool {
    #[cfg(test)]
    if CHECK_TESTED.load(Ordering::Relaxed) {
        return true;
    }
    CHECK.on()
}

/// The digest of title memory `[start, start + length)` now, never 0; 0
/// where it cannot be read in place.
fn digest_now(start: usize, length: usize) -> u64 {
    crate::resource::copies::digest_in_place(start, length).map_or(0, |digest| digest.max(1))
}

/// Once a frame, with the check: up to 16 MiB of objects of the class
/// with no lock open digested, in address order from where the last sweep
/// stopped.
fn sweep() {
    if !checking() || !ANY.load(Ordering::Acquire) {
        return;
    }
    let frame = crate::queue::presents();
    if SWEPT.swap(frame + 1, Ordering::AcqRel) == frame + 1 {
        return;
    }
    let next = sweep_from(CURSOR.load(Ordering::Relaxed));
    CURSOR.store(next, Ordering::Relaxed);
}

/// Digests up to 16 MiB of objects of the class with no lock open, in
/// address order from `cursor` and round from the lowest: one whose bytes
/// differ from those it was last known to hold, with no event since, is a
/// write of the title's outside its locks, counted, told the first 16
/// times and then at powers of two, and known to hold them from then on;
/// one an event or a lock met while it was digested is left for the next
/// sweep. Where the next sweep goes on from.
fn sweep_from(cursor: usize) -> usize {
    let picked: Vec<Arc<Object>> = {
        let map = objects();
        let mut bytes = 0;
        let mut picked = Vec::new();
        for (_, object) in map.range(cursor..).chain(map.range(..cursor)) {
            if bytes >= SWEEP_BYTES {
                break;
            }
            if object.in_class() && !object.lock_open() {
                bytes += object.length;
                picked.push(Arc::clone(object));
            }
        }
        picked
    };
    let mut next = cursor;
    for object in &picked {
        next = object.start + object.length;
        let events = object.events();
        let now = digest_now(object.start, object.length);
        if now == 0 || object.events() != events || object.lock_open() {
            continue;
        }
        tally(Counted::Swept, 1);
        tally(
            Counted::SweptBytes,
            u64::try_from(object.length).unwrap_or(0),
        );
        let before = object.hash.swap(now, Ordering::AcqRel);
        if before != 0 && before != now {
            static TOLD: AtomicU64 = AtomicU64::new(0);
            tally(Counted::ChangedUnseen, 1);
            let told = TOLD.fetch_add(1, Ordering::Relaxed) + 1;
            if told <= 16 || told.is_power_of_two() {
                tracing::warn!(target: "d3d12", told, start = format_args!("{:#x}", object.start), bytes = object.length, heap = ?object.heap, used = object.copy().is_some(), "a buffer object's bytes changed with no lock or upload between: the title wrote it outside its locks");
            }
        }
    }
    next
}

/// The release of buffers on memory handed to them is heard from now on,
/// so objects may be registered on such memory.
pub fn hear_borrowed_releases() {
    BORROWED_RELEASES.store(true, Ordering::Release);
}

/// The objects of `map` sharing a byte with `[at, end)`.
fn meeting(
    map: &BTreeMap<usize, Arc<Object>>,
    (at, end): (usize, usize),
) -> impl Iterator<Item = &Arc<Object>> {
    map.range(..end)
        .rev()
        .take_while(move |(_, object)| object.start + object.length > at)
        .map(|(_, object)| object)
}

/// The heap `[start, start + length)` lies in, all of it, when one holds it.
fn heap_of(start: usize, length: usize) -> Option<Heap> {
    let (flags, protect) = ravana_watch::reservations::holding(start, length)?;
    if (flags, protect) == WRITE_COMBINED_HEAP {
        Some(Heap::WriteCombined)
    } else if protect & COHERENT != 0 {
        Some(Heap::Coherent)
    } else {
        None
    }
}

/// The class's rule for a buffer bound `bind`, of memory flags `flags`,
/// over `[start, start + length)`: the heap it lies in, or why it is left
/// out.
///
/// # Errors
///
/// Why it is not of the class.
pub fn decide(bind: u16, flags: u16, (start, length): (usize, usize)) -> Result<Heap, Out> {
    if bind & 0x80 != 0 || bind == 0x104 || bind == 0x108 {
        return Err(Out::CardWrites);
    }
    if (flags >> 3) & 2 != 0 {
        return Err(Out::ReadBack);
    }
    heap_of(start, length).ok_or(Out::Elsewhere)
}

/// Registers an object over `[start, start + length)` in `heap`, borrowed
/// when its memory was handed to its making, in place of every object
/// sharing a byte with it, whose release was not seen and whose copies
/// lists keep, and of every take and read-back object there: the object.
fn register(start: usize, length: usize, heap: Heap, borrowed: bool) -> Arc<Object> {
    let object = Arc::new(Object {
        start,
        length,
        heap,
        borrowed,
        left: AtomicU8::new(0),
        open: AtomicU32::new(0),
        events: AtomicU64::new(0),
        hash: AtomicU64::new(if checking() {
            digest_now(start, length)
        } else {
            0
        }),
        copy: Mutex::new(None),
        parts: Mutex::new(Parts::default()),
        stamp: AtomicU64::new(0),
        closing: Mutex::new(false),
        listed: AtomicBool::new(false),
    });
    let (stale, span) = {
        let mut map = objects_mut();
        let over: Vec<usize> = meeting(&map, (start, start + length))
            .map(|known| known.start)
            .collect();
        let mut span = (start, start + length);
        for gone in &over {
            if let Some(old) = map.remove(*gone) {
                span = (span.0.min(old.start), span.1.max(old.start + old.length));
            }
        }
        map.insert(start, Arc::clone(&object));
        (over.len(), span)
    };
    ANY.store(true, Ordering::Release);
    super::table::answers_moved_between(span.0, span.1);
    tally(Counted::Stale, u64::try_from(stale).unwrap_or(0));
    super::taken::let_go_over(start, length);
    super::readbacks::let_go_over(start, length);
    tally(
        match heap {
            Heap::WriteCombined => Counted::Registered,
            Heap::Coherent => Counted::RegisteredCoherent,
        },
        1,
    );
    tally(Counted::RegisteredBytes, u64::try_from(length).unwrap_or(0));
    if borrowed {
        tally(Counted::Borrowed, 1);
    }
    if !SPEAKING.swap(true, Ordering::Relaxed) {
        crate::output::meter::add_speaker(speak);
    }
    object
}

/// Lets go of the objects sharing a byte with `[start, start + length)`, a
/// making over them whose memory they held: counted as stale.
fn let_go_over(start: usize, length: usize) {
    if length == 0 || !ANY.load(Ordering::Acquire) {
        return;
    }
    let mut map = objects_mut();
    let over: Vec<usize> = meeting(&map, (start, start + length))
        .map(|known| known.start)
        .collect();
    let mut span: Option<(usize, usize)> = None;
    for gone in &over {
        if let Some(old) = map.remove(*gone) {
            let (from, to) = span.unwrap_or((old.start, old.start + old.length));
            span = Some((from.min(old.start), to.max(old.start + old.length)));
        }
    }
    drop(map);
    if let Some((from, to)) = span {
        super::table::answers_moved_between(from, to);
    }
    tally(Counted::Stale, u64::try_from(over.len()).unwrap_or(0));
}

/// The game starts making a buffer as `asked` says: this thread's making
/// under way, until [`create_ended`].
pub fn creating(asked: Creating) {
    if !wanted() && !super::taken::wanted() && !super::readbacks::wanted() {
        return;
    }
    MAKING.with(|making| {
        *making.borrow_mut() = Some(Making {
            asked,
            registered: None,
            object: None,
            out: None,
            owned: false,
        });
    });
}

/// The device makes a buffer resource over `[start, start + width)`: when
/// it is the first one inside a making under way on this thread that
/// allocates the memory, the making is decided now, so whatever it sets up
/// there already finds the object. A buffer the card writes and the
/// processor reads back is a read-back object, `super::readbacks`, when
/// they are on, else another class's. One made the card's, a read-back
/// object or a take, lets go of the objects, and of the other class of the
/// card's, over its memory, as any other making over them does, so no
/// stale copy stands in front of its own.
pub fn registering(start: u64, width: u64) {
    let (Ok(start), Ok(length)) = (usize::try_from(start), usize::try_from(width)) else {
        return;
    };
    MAKING.with(|making| {
        let mut making = making.borrow_mut();
        let Some(making) = making.as_mut() else {
            return;
        };
        if making.registered.is_some() {
            return;
        }
        making.registered = Some((start, length));
        let asked = making.asked;
        if !asked.allocates || length == 0 || asked.texture() {
            return;
        }
        if super::readbacks::registering(asked, start, length) {
            making.owned = true;
            let_go_over(start, length);
            super::taken::let_go_over(start, length);
            return;
        }
        if asked.bind & 0x80 != 0 && (asked.flags >> 3) & 2 != 0 && heap_of(start, 1).is_some() {
            making.out = Some(Out::ReadBackObject);
            return;
        }
        if super::taken::registering(asked, start, length) {
            making.owned = true;
            let_go_over(start, length);
            super::readbacks::let_go_over(start, length);
            return;
        }
        if !wanted() {
            return;
        }
        match decide(asked.class_bind(), asked.flags, (start, length)) {
            Ok(heap) => {
                making.object = Some(register(start, length, heap, false));
                tally(Counted::ByDevice, 1);
            }
            Err(why) => making.out = Some(why),
        }
    });
}

/// The making under way on this thread returned, having made `made`: an
/// object registered inside it stands; else one that allocated its memory
/// and asked the device for no resource is decided now, over its count of
/// elements times their stride, and one on memory handed to it is
/// registered when nothing holds that memory and the device made no
/// resource there, its release heard. A making that allocated and made no
/// object lets go of the objects over its memory. Whether an object, a
/// read-back object or a take as the card's holds the buffer, so nothing
/// else is made of it.
pub fn created(made: Buffer) -> bool {
    let Some(making) = MAKING.with(|making| making.borrow_mut().take()) else {
        return false;
    };
    if making.owned {
        return true;
    }
    if !wanted() || made.memory == 0 || made.length == 0 || making.asked.texture() {
        return false;
    }
    let allocated = made.flags & ALLOCATED != 0;
    if let Some(object) = making.object {
        if object.start != made.memory {
            static SAID: AtomicBool = AtomicBool::new(false);
            if !SAID.swap(true, Ordering::Relaxed) {
                tracing::warn!(target: "d3d12", resource = format_args!("{:#x}", object.start), memory = format_args!("{:#x}", made.memory), "a buffer object's resource does not start at its memory");
            }
        }
        return true;
    }
    let decided = if allocated {
        match (making.out, making.registered) {
            (Some(why), _) => Some(Err(why)),
            (None, Some(_)) => None,
            (None, None) => Some(decide(
                making.asked.class_bind(),
                made.flags,
                (made.memory, made.length),
            )),
        }
    } else {
        if !BORROWED_RELEASES.load(Ordering::Acquire) || heap_of(made.memory, 1).is_none() {
            return false;
        }
        Some(if making.registered.is_some() {
            Err(Out::Api)
        } else {
            decide(
                making.asked.class_bind(),
                made.flags,
                (made.memory, made.length),
            )
            .and_then(|heap| held_elsewhere(made.memory, made.length).map_or(Ok(heap), Err))
        })
    };
    match decided {
        Some(Ok(heap)) => {
            register(made.memory, made.length, heap, !allocated);
            if allocated {
                tally(Counted::AtReturn, 1);
            }
            true
        }
        Some(Err(why)) => {
            count(OUT + why as usize, 1);
            if allocated {
                let_go_over(made.memory, made.length);
            }
            false
        }
        None => {
            let_go_over(made.memory, made.length);
            false
        }
    }
}

/// Why memory `[start, start + length)` handed to a making cannot be an
/// object's: another object, or a buffer the device made a resource for,
/// holds part of it.
fn held_elsewhere(start: usize, length: usize) -> Option<Out> {
    let end = start + length;
    let object = ANY.load(Ordering::Acquire) && meeting(&objects(), (start, end)).next().is_some();
    let resource = super::table::meets_buffer(u64::try_from(start).ok()?, u64::try_from(end).ok()?);
    (object || resource).then_some(Out::Over)
}

/// The making under way on this thread is over, made or not: one still
/// under way here failed, as a made buffer's return takes it, and gives
/// back the buffer it made the card's.
pub fn create_ended() {
    let Some(making) = MAKING.with(|making| making.borrow_mut().take()) else {
        return;
    };
    if let (true, Some((start, _))) = (making.owned, making.registered) {
        super::readbacks::failed(start);
        super::taken::failed(start);
    }
}

/// The game gives back the memory at `memory` it allocated for a buffer:
/// the upload of a close of the object there still waiting for a helper
/// taken first, and the object, unless on memory handed to its making,
/// leaves the registry.
pub fn released(memory: usize) {
    if memory == 0 || !ANY.load(Ordering::Acquire) {
        return;
    }
    let found = objects().get(&memory).cloned();
    if let Some(object) = found {
        closing::before_use(&object);
    }
    let mut map = objects_mut();
    if map.get(&memory).is_some_and(|object| !object.borrowed)
        && let Some(object) = map.remove(memory)
    {
        drop(map);
        super::table::answers_moved_between(object.start, object.start + object.length);
        tally(Counted::Released, 1);
    }
}

/// The game lets go of `buffer`: the upload of a close of the object at
/// its memory still waiting for a helper taken first, and when its memory
/// was handed to it, the object there on such memory leaves the registry.
pub fn buffer_released(buffer: Buffer) {
    if buffer.memory == 0 || buffer.flags & ALLOCATED != 0 || !ANY.load(Ordering::Acquire) {
        return;
    }
    let found = objects().get(&buffer.memory).cloned();
    if let Some(object) = found {
        closing::before_use(&object);
    }
    let mut map = objects_mut();
    if map
        .get(&buffer.memory)
        .is_some_and(|object| object.borrowed)
        && let Some(object) = map.remove(buffer.memory)
    {
        drop(map);
        super::table::answers_moved_between(object.start, object.start + object.length);
        tally(Counted::Released, 1);
    }
}

/// The object `lock` is on: the one at its buffer's memory, else the one
/// holding its pointer.
fn lock_object(lock: &Lock) -> Option<Arc<Object>> {
    if !ANY.load(Ordering::Acquire) || lock.pointer == 0 || lock.size == 0 {
        return None;
    }
    let map = objects();
    lock.buffer
        .and_then(|buffer| map.get(&buffer.memory).cloned())
        .or_else(|| {
            map.range(..=lock.pointer)
                .next_back()
                .map(|(_, object)| object)
                .filter(|object| lock.pointer < object.start + object.length)
                .cloned()
        })
}

/// The game opened `lock`: on an object of the class, the upload of a
/// close still waiting for a helper taken first; a read lock takes it out
/// of the class and any other is noted open on it, with
/// `RAVANA_LOCKED_PARTS=1` the part of it the lock reaches noted written,
/// and the object listed open at its first lock open while such objects
/// are listed, a lock opened over another finding it listed by then.
/// Whether the lock was on an object of the class, so nothing else is
/// made of it.
pub fn locked(lock: &Lock) -> bool {
    let Some(object) = lock_object(lock).filter(|object| object.in_class()) else {
        return false;
    };
    closing::before_use(&object);
    if lock.mode == 1 {
        object.leave(Leave::ReadLock);
    } else {
        let range = lock_range(&object, lock);
        let whole = range == Some((object.start, object.start + object.length));
        count(LOCK_SHAPES + usize::from(!whole), 1);
        if parts_wanted()
            && let Some(range) = range
        {
            let mut parts = object.parts.lock().unwrap_or_else(PoisonError::into_inner);
            parts.open.push(range);
            joined(&mut parts.written, range);
        }
        let before = object.open.fetch_add(1, Ordering::SeqCst);
        if before == 0 && super::address::lists_open_objects() {
            note_open(&object);
        }
        object.events.fetch_add(1, Ordering::AcqRel);
        OPENED.fetch_add(1, Ordering::Release);
        tally(Counted::Opened, 1);
    }
    true
}

/// Lists `object`, a write lock on it open, among the objects listed
/// open, once.
fn note_open(object: &Arc<Object>) {
    let mut open = OPEN_OBJECTS.lock().unwrap_or_else(PoisonError::into_inner);
    if !object.listed.swap(true, Ordering::AcqRel) {
        open.push(Arc::clone(object));
    }
}

/// Lists every object of the class with a write lock open now among the
/// objects listed open, as the listing begins; a lock opening meanwhile
/// is listed by its opening or found here, as its count is moved before
/// the opening looks whether objects are listed.
pub fn note_open_now() {
    if !ANY.load(Ordering::Acquire) {
        return;
    }
    let open: Vec<Arc<Object>> = objects()
        .values()
        .filter(|object| object.in_class() && object.open.load(Ordering::SeqCst) > 0)
        .cloned()
        .collect();
    for object in &open {
        note_open(object);
    }
}

/// The objects of the class with a write lock open now whose copies
/// `named` takes, by the copy's serial, for a submission that keeps the
/// address map's places current to send up ahead of its lists; the
/// objects listed open whose locks are all closed, that left the class or
/// whose memory went are let go of first, to be listed again at their
/// next lock.
pub fn open_named(named: impl Fn(u64) -> bool) -> Vec<Arc<Object>> {
    let mut open = OPEN_OBJECTS.lock().unwrap_or_else(PoisonError::into_inner);
    if open.is_empty() {
        return Vec::new();
    }
    {
        let registered = objects();
        open.retain(|object| {
            let still = object.in_class()
                && object.lock_open()
                && registered
                    .get(&object.start)
                    .is_some_and(|known| Arc::ptr_eq(known, object));
            if !still {
                object.listed.store(false, Ordering::Release);
            }
            still
        });
    }
    open.iter()
        .filter(|object| object.copy().is_some_and(|copy| named(copy.serial())))
        .cloned()
        .collect()
}

/// The game is about to close `lock`: on an object of the class, a write
/// lock's close, seen opened or not, takes what the object holds new since
/// its last upload from title memory for its copy when it has one, as
/// the close's upload takes it, on a helper with `RAVANA_CLOSES_ASIDE`, else
/// now; its first use reads title memory otherwise. Whether the lock was
/// on an object of the class.
pub fn unlocking(lock: &Lock) -> bool {
    if lock.mode == 1 {
        return false;
    }
    let Some(object) = lock_object(lock).filter(|object| object.in_class()) else {
        return false;
    };
    let mut open = object.open.load(Ordering::Acquire);
    loop {
        if open == 0 {
            tally(Counted::ClosesUnseen, 1);
            break;
        }
        match object
            .open
            .compare_exchange_weak(open, open - 1, Ordering::AcqRel, Ordering::Acquire)
        {
            Ok(_) => {
                tally(Counted::Closes, 1);
                break;
            }
            Err(now) => open = now,
        }
    }
    object.events.fetch_add(1, Ordering::AcqRel);
    if parts_wanted()
        && let Some(range) = lock_range(&object, lock)
    {
        let mut parts = object.parts.lock().unwrap_or_else(PoisonError::into_inner);
        joined(&mut parts.written, range);
        if let Some(at) = parts.open.iter().position(|&open| open == range) {
            parts.open.swap_remove(at);
        }
    }
    let held = object.copy.lock().unwrap_or_else(PoisonError::into_inner);
    if held.is_some() {
        drop(held);
        if closes_aside() {
            closing::hand(object);
        } else {
            close_upload(&object);
        }
        return true;
    }
    tally(Counted::ClosesBeforeUse, 1);
    if checking() {
        object
            .hash
            .store(digest_now(object.start, object.length), Ordering::Release);
    }
    true
}

/// The upload a write lock's close on `object` makes: what it holds new
/// since its last upload taken from title memory and queued for its copy,
/// as [`queue_written`] takes it, the object out of the class where no
/// upload memory could be had.
fn close_upload(object: &Object) {
    let held = object.copy.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(copy) = held.as_ref()
        && !queue_written(object, copy, Counted::CloseUploads)
    {
        drop(held);
        object.leave(Leave::NoMemory);
    }
}

/// Ahead of a submission's sends: the uploads of every write lock's close
/// made so far taken, those waiting for a helper on this thread and those
/// a helper is at waited for.
pub fn closes_ahead() {
    closing::before_sends();
}

/// The object of the class holding all of `[at, at + length)`, if any.
fn holding(at: usize, length: usize) -> Option<Arc<Object>> {
    if !ANY.load(Ordering::Acquire) || !SPAN.may_meet(at, length) {
        return None;
    }
    let map = objects();
    map.range(..=at)
        .next_back()
        .map(|(_, object)| object)
        .filter(|object| object.in_class() && at + length.max(1) <= object.start + object.length)
        .cloned()
}

/// Whether an object of the class shares a byte with `[start, end)`: the
/// last one starting before `end`, as objects never share a byte.
pub fn meets_object(start: usize, end: usize) -> bool {
    if start >= end || !ANY.load(Ordering::Acquire) || !SPAN.may_meet(start, end - start) {
        return false;
    }
    objects()
        .range(..end)
        .next_back()
        .is_some_and(|(_, object)| object.in_class() && start < object.start + object.length)
}

/// Whether a write lock is open on the object of the class holding all of
/// title memory `[at, at + length)`; none where no object holds it or
/// objects are not registered. Nothing is made.
pub fn held(at: u64, length: u64) -> Option<bool> {
    if !wanted() {
        return None;
    }
    let (at, length) = (usize::try_from(at).ok()?, usize::try_from(length).ok()?);
    holding(at, length).map(|object| object.lock_open())
}

/// The copy of the object of the class holding title memory `[at, at +
/// length)`, when it was made and objects are registered.
pub fn copy_holding(at: u64, length: u64) -> Option<Arc<Copy>> {
    if !wanted() {
        return None;
    }
    let (at, length) = (usize::try_from(at).ok()?, usize::try_from(length).ok()?);
    holding(at, length)?.copy()
}

/// The copy of the object of the class holding title memory `[at, at +
/// length)`, made on `host` when it has none, cut from the objects' shelf
/// where it is small enough (`super::shelf`), else a buffer of its own:
/// the whole object is taken from title memory and queued for the next
/// submission before the copy can be found, so no list reads it before its
/// bytes are there, the bytes of a piece past the object's end zeroed with
/// it where another piece held them, and a close on another thread queues
/// behind it. None where no object holds the range, objects are not
/// registered, or the card gives no buffer or no upload memory, when the
/// object leaves the class.
pub fn copy_for(host: &Host, at: u64, length: u64) -> Option<Arc<Copy>> {
    if !ANY.load(Ordering::Acquire) || !wanted() {
        return None;
    }
    let (start, bytes) = (usize::try_from(at).ok()?, usize::try_from(length).ok()?);
    let object = holding(start, bytes)?;
    let mut held = object.copy.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(copy) = held.as_ref() {
        return Some(Arc::clone(copy));
    }
    let length = u64::try_from(object.length).ok()?;
    let made = SHELF.cut(host, length).or_else(|| {
        let size = length.next_multiple_of(COPY_STEP);
        Some((factory::make(host, Kind::Unordered, size)?, true))
    });
    let Some((buffer, zeroed)) = made else {
        drop(held);
        object.leave(Leave::NoMemory);
        return None;
    };
    if buffer.lease.is_none() {
        crate::removal::name(&buffer.resource, || {
            format!(
                "the copy of the buffer object at {:#x}, {} bytes",
                object.start, object.length
            )
        });
    }
    let base = u64::try_from(object.start).ok()?;
    let weak = Arc::downgrade(&object);
    let copy = Arc::new_cyclic(|myself| Copy::uploaded(base, length, buffer, weak, myself.clone()));
    if !queue_whole(&object, &copy, Counted::FirstUploads) || (!zeroed && !zero_tail(&copy, length))
    {
        drop(held);
        object.leave(Leave::NoMemory);
        return None;
    }
    *held = Some(Arc::clone(&copy));
    drop(held);
    Some(copy)
}

/// Zeros queued into the bytes of `copy`'s piece of a shelf past its
/// object's `length`, ahead of the next submission, as a buffer of its own
/// holds zeros there when made: a constant view rounded up to 256 bytes
/// past the object's end reads them. Whether they were queued, or none
/// were wanted: not without a host or upload memory.
fn zero_tail(copy: &Copy, length: u64) -> bool {
    let size = copy.shader_buffer().size;
    size <= length || queue_zeros(copy, length, size - length)
}

/// Zeros queued into `copy` from its offset `at` for `length` bytes ahead
/// of the next submission, on the queue of the objects' uploads: a piece
/// of a shelf another piece held, made to hold the zeros a buffer of its
/// own holds when made. Whether they were queued: not without a host or
/// upload memory.
pub(crate) fn queue_zeros(copy: &Copy, at: u64, length: u64) -> bool {
    let Ok(bytes) = usize::try_from(length) else {
        return false;
    };
    if bytes == 0 {
        return true;
    }
    let Some(cut) = cut_read(0, bytes, (copy, at)) else {
        return false;
    };
    let into = std::ptr::with_exposed_provenance_mut::<u8>(cut.into);
    unsafe { into.write_bytes(0, cut.length) };
    mark_taken(&[cut]);
    true
}

/// The objects of the class sharing a byte with `[at, at + length)` leave
/// it for `why`.
pub fn leave_over(at: usize, length: usize, why: Leave) {
    if length == 0 || !ANY.load(Ordering::Acquire) {
        return;
    }
    let hit: Vec<Arc<Object>> = meeting(&objects(), (at, at.saturating_add(length)))
        .filter(|object| object.in_class())
        .cloned()
        .collect();
    for object in hit {
        object.leave(why);
    }
}

/// Ravana writes title memory `[at, at + length)` itself: the objects of
/// the class there leave it.
pub fn our_write(at: usize, length: usize) {
    leave_over(at, length, Leave::OurWrite);
}

/// A title copy, a resolve or another write of the card's into title
/// memory writes `[at, at + length)`: the objects of the class there leave
/// it before the copy finds a copy of it.
pub fn destination(at: u64, length: u64) {
    if let (Ok(at), Ok(length)) = (usize::try_from(at), usize::try_from(length)) {
        leave_over(at, length, Leave::CopyDestination);
    }
}

/// A list used an object while a write lock on it was open: counted.
pub fn used_open() {
    tally(Counted::OpenUses, 1);
}

/// The write locks opened on objects of the class since the start: a list
/// that saw the same value has noted every object open since.
pub fn opened() -> u64 {
    OPENED.load(Ordering::Acquire)
}

/// The objects a list used under an open lock are being submitted: each
/// still in the class takes its bytes as they are now from title memory,
/// with `RAVANA_LOCKED_PARTS=1` those its write locks reached since its
/// last upload, to go up ahead of the list.
pub fn submitting(used: &[Arc<Object>]) {
    let mut cuts = Vec::new();
    for object in used.iter().filter(|object| object.in_class()) {
        if object.lock_open() {
            tally(Counted::SubmittedOpen, 1);
        }
        object.events.fetch_add(1, Ordering::AcqRel);
        let held = object.copy.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(copy) = held.as_ref() else {
            continue;
        };
        let whole = if checking() {
            queue_written(object, copy, Counted::OpenUploads)
        } else {
            let (found, whole) = cut_written(object, copy, Counted::OpenUploads);
            cuts.extend(found);
            whole
        };
        if !whole {
            drop(held);
            object.leave(Leave::NoMemory);
        }
    }
    take_together(cuts);
}

/// The copies of objects that left the class since this was last asked,
/// whose slots are to be made again.
pub fn take_left() -> Vec<Arc<Copy>> {
    let mut left = LEFT_COPIES.lock().unwrap_or_else(PoisonError::into_inner);
    if left.is_empty() {
        return Vec::new();
    }
    left.drain(..).filter_map(|copy| copy.upgrade()).collect()
}

/// A window, a copy of title memory over `[start, end)` for asks that
/// found no buffer, was made: counted when it lies in either heap, as such
/// asks need no window once the buffers there are objects.
pub fn window_made(start: u64, end: u64) {
    if !wanted() {
        return;
    }
    let (Ok(start), Ok(end)) = (usize::try_from(start), usize::try_from(end)) else {
        return;
    };
    if end > start && heap_of(start, 1).is_some() {
        tally(Counted::Windows, 1);
    }
}

/// An upload waiting for a submission: `length` bytes of `piece` to `at`
/// of `to`, its number among the uploads cut and whether its bytes are in.
#[derive(Debug)]
struct Waiting {
    /// The upload memory its bytes lie in.
    piece: Piece,
    /// The copy's buffer.
    to: windows::Win32::Graphics::Direct3D12::ID3D12Resource,
    /// Where in it.
    at: u64,
    /// How many bytes.
    length: u64,
    /// Its number, in the order uploads are cut.
    number: u64,
    /// Whether its bytes are in its piece: they are taken with the lock let
    /// go once the piece is cut.
    taken: bool,
}

/// The uploads waiting, the upload memory they are taken into and the
/// number the next upload cut takes.
#[derive(Debug)]
struct Sends {
    /// The uploads waiting, in the order they were cut.
    waiting: Vec<Waiting>,
    /// The upload memory.
    arenas: Arenas,
    /// The number the next upload cut takes.
    next: u64,
}

/// The uploads.
static SENDS: Mutex<Sends> = Mutex::new(Sends {
    waiting: Vec::new(),
    arenas: Arenas::new(),
    next: 0,
});

/// Woken as uploads' bytes are taken, for a send waiting for them.
static TAKEN: Condvar = Condvar::new();

/// The microseconds sends waited for uploads' bytes another thread was
/// still taking, since the last ask.
static WAITED: AtomicU64 = AtomicU64::new(0);

/// The microseconds sends waited for uploads' bytes another thread was
/// still taking since the last ask, taken.
pub fn waited_micros() -> u64 {
    WAITED.swap(0, Ordering::Relaxed)
}

/// An upload cut and queued whose bytes are still to be taken: its number,
/// the title memory it reads, and where its piece lies for the processor.
#[derive(Debug, Clone, Copy)]
struct Cut {
    /// Its number, in the order uploads are cut.
    number: u64,
    /// The title address its bytes come from.
    from: usize,
    /// How many.
    length: usize,
    /// Where its piece lies for the processor.
    into: usize,
}

/// The bytes the submitting thread's snapshots are taken in at most, each a
/// piece of work of the helpers: an object of many megabytes is taken by
/// several together.
const TAKE_STEP: usize = 1 << 20;

/// Whether uploads wait for a submission.
static QUEUED: AtomicBool = AtomicBool::new(false);

/// Title memory `[start, start + length)` taken now, unreadable pages as
/// zeros, into upload memory, and its copy into the start of `copy` queued
/// ahead of the next submission, `seen` shown the bytes as they were read;
/// where it needs upload memory not made yet, the lock is let go while it
/// is made. Whether it was queued: not without a host or upload memory.
fn queue_read(start: usize, length: usize, copy: &Copy, seen: impl Fn(&[u8])) -> bool {
    queue_read_at(start, length, (copy, 0), seen)
}

/// [`queue_read`] into `copy` at its offset `at`: the piece cut and the
/// copy queued under the lock, the bytes taken with it let go.
fn queue_read_at(
    start: usize,
    length: usize,
    (copy, at): (&Copy, u64),
    seen: impl Fn(&[u8]),
) -> bool {
    let Some(cut) = cut_read(start, length, (copy, at)) else {
        return false;
    };
    take_bytes(&cut, 0, cut.length);
    seen(piece_bytes(&cut));
    mark_taken(&[cut]);
    true
}

/// The bytes of `cut`'s piece of upload memory, as they were taken.
fn piece_bytes(cut: &Cut) -> &[u8] {
    let from = std::ptr::with_exposed_provenance::<u8>(cut.into);
    unsafe { std::slice::from_raw_parts(from, cut.length) }
}

/// Upload memory for title memory `[start, start + length)` cut and its
/// copy into `copy` at `at` queued ahead of the next submission under the
/// lock, its bytes not taken yet: the cut, which [`take_bytes`] fills and
/// [`mark_taken`] marks; where it needs upload memory not made yet, the
/// lock is let go while it is made. None without a host or upload memory.
fn cut_read(start: usize, length: usize, (copy, at): (&Copy, u64)) -> Option<Cut> {
    let bytes = u64::try_from(length).unwrap_or(0);
    let to = copy.shader_buffer().resource.clone();
    let at = copy.shader_buffer().at + at;
    let mut made: Option<Made> = None;
    loop {
        let mut sends = SENDS.lock().unwrap_or_else(PoisonError::into_inner);
        match sends
            .arenas
            .cut_from(bytes, &mut made, copy_queue::finished())
        {
            Ok(piece) => {
                let number = sends.next;
                sends.next += 1;
                let into = piece.cpu();
                sends.waiting.push(Waiting {
                    piece,
                    to,
                    at,
                    length: bytes,
                    number,
                    taken: false,
                });
                QUEUED.store(true, Ordering::Release);
                return Some(Cut {
                    number,
                    from: start,
                    length,
                    into,
                });
            }
            Err(want) => {
                drop(sends);
                drop(made.take());
                let host = crate::host::made()?;
                made = Some(want.make(host)?);
            }
        }
    }
}

/// Takes the `length` bytes from `offset` of what `cut` reads from title
/// memory into its piece, as a title read does, unreadable pages as zeros.
fn take_bytes(cut: &Cut, offset: usize, length: usize) {
    let into = std::ptr::with_exposed_provenance_mut::<u8>(cut.into.saturating_add(offset));
    let place = unsafe { std::slice::from_raw_parts_mut(into, length) };
    super::copy::read_title(cut.from.saturating_add(offset), place);
}

/// Marks the bytes of `cuts` taken, waking a send waiting for them.
fn mark_taken(cuts: &[Cut]) {
    if cuts.is_empty() {
        return;
    }
    let mut sends = SENDS.lock().unwrap_or_else(PoisonError::into_inner);
    for cut in cuts {
        if let Ok(at) = sends
            .waiting
            .binary_search_by_key(&cut.number, |upload| upload.number)
            && let Some(upload) = sends.waiting.get_mut(at)
        {
            upload.taken = true;
        }
    }
    drop(sends);
    TAKEN.notify_all();
}

/// Takes the bytes of `cuts` from title memory on the helpers and this
/// thread together, a megabyte a piece of work at most, then marks them
/// taken: the snapshots a submission takes of the objects its lists used
/// under open locks, many and large, which one thread took in turn.
fn take_together(cuts: Vec<Cut>) {
    let pieces: Vec<(usize, usize, usize)> = cuts
        .iter()
        .enumerate()
        .flat_map(|(index, cut)| {
            (0..cut.length)
                .step_by(TAKE_STEP)
                .map(move |offset| (index, offset, TAKE_STEP.min(cut.length - offset)))
        })
        .collect();
    if pieces.len() < 2 {
        for &(index, offset, length) in &pieces {
            if let Some(cut) = cuts.get(index) {
                take_bytes(cut, offset, length);
            }
        }
        mark_taken(&cuts);
        return;
    }
    let shared = Arc::new((cuts, pieces));
    let each = Arc::clone(&shared);
    crate::memory::wide::each(shared.1.len(), move |at| {
        let (cuts, pieces) = &*each;
        if let Some(&(index, offset, length)) = pieces.get(at)
            && let Some(cut) = cuts.get(index)
        {
            take_bytes(cut, offset, length);
        }
    });
    mark_taken(&shared.0);
}

/// Title memory `[start, start + length)` taken now into upload memory and
/// queued for the start of `copy` ahead of the next submission, on the
/// same queue as the objects' uploads, for a buffer taken as the card's,
/// `super::taken`. Whether it was queued: not without a host or upload
/// memory.
pub(crate) fn queue_range(start: usize, length: usize, copy: &Copy) -> bool {
    queue_read(start, length, copy, |_| {})
}

/// Whether an upload into `copy` waits for a submission: one into its
/// buffer's bytes, not those of another piece of the same shelf buffer.
pub(crate) fn waiting_into(copy: &Copy) -> bool {
    let buffer = copy.shader_buffer();
    let bytes = buffer.at..buffer.at + buffer.size;
    SENDS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .waiting
        .iter()
        .any(|upload| upload.to == buffer.resource && bytes.contains(&upload.at))
}

/// What `object` holds new since its last upload taken from title memory
/// now and queued for the same places of `copy`, counted as `kind`, the
/// bytes of the rest counted as saved: with `RAVANA_WRITTEN_PARTS=1` the
/// parts the write log found written, as [`written_runs`] finds them;
/// else, or where the log cannot say, with `RAVANA_LOCKED_PARTS=1` what
/// its write locks reached, the whole object where they reached nothing
/// known; else the whole object. What the locks reached is taken at every
/// upload either way. With the check the whole object goes, digested as it
/// is taken. Whether it was queued: not without a host or upload memory.
fn queue_written(object: &Object, copy: &Copy, kind: Counted) -> bool {
    if checking() {
        return queue_whole(object, copy, kind);
    }
    let (cuts, whole) = cut_written(object, copy, kind);
    for cut in &cuts {
        take_bytes(cut, 0, cut.length);
    }
    mark_taken(&cuts);
    whole
}

/// The uploads of what `object` holds new since its last upload cut and
/// queued as [`queue_written`] takes them, their bytes not taken yet: the
/// cuts, and whether every one was cut, not without a host or upload
/// memory; those cut before one that was not are cut all the same and
/// taken like the rest. Not with the check.
fn cut_written(object: &Object, copy: &Copy, kind: Counted) -> (Vec<Cut>, bool) {
    let locked = parts_wanted().then(|| {
        object
            .parts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    });
    if written_wanted()
        && let Some(runs) = written_runs(object)
    {
        return cut_runs(object, copy, kind, &runs);
    }
    match locked {
        Some(ranges) if !ranges.is_empty() => cut_runs(object, copy, kind, &ranges),
        _ => {
            if written_wanted() {
                let _ = ask_log(object);
            }
            let whole = [(object.start, object.start.saturating_add(object.length))];
            cut_runs(object, copy, kind, &whole)
        }
    }
}

/// The `runs` of `object`, title ranges in order and apart, cut and queued
/// for the same places of `copy`, their bytes not taken yet, counted as
/// `kind`, the bytes of the rest counted as saved: the cuts, and whether
/// every run was cut, not without a host or upload memory.
fn cut_runs(
    object: &Object,
    copy: &Copy,
    kind: Counted,
    runs: &[(usize, usize)],
) -> (Vec<Cut>, bool) {
    let mut cuts = Vec::new();
    let mut bytes = 0;
    for &(from, to) in runs {
        let at = u64::try_from(from - object.start).unwrap_or(0);
        let Some(cut) = cut_read(from, to - from, (copy, at)) else {
            return (cuts, false);
        };
        cuts.push(cut);
        bytes += to - from;
    }
    object.events.fetch_add(1, Ordering::AcqRel);
    tally(kind, 1);
    tally(Counted::UploadBytes, u64::try_from(bytes).unwrap_or(0));
    count(
        SAVED,
        u64::try_from(object.length.saturating_sub(bytes)).unwrap_or(0),
    );
    (cuts, true)
}

/// The write log's answer over all of `object` now, the kernel asked
/// whatever a submission query covers, as the game's writes inside a lock
/// may postdate it, noted in it for its next upload, and the pages found
/// written with their stamps; none where the log cannot say.
fn ask_log(object: &Object) -> Option<(u64, Vec<(u64, u64)>)> {
    let _caller = ravana_watch::ask::asking_for("uploaded");
    let mut found = Vec::new();
    let end = object.start.saturating_add(object.length);
    let answer = ravana_watch::ask::query_now(object.start, end, &mut found);
    object.stamp.store(answer.unwrap_or(0), Ordering::Release);
    answer.map(|stamp| (stamp, found))
}

/// The runs of `object` in the write log's 4 KiB parts written since its
/// last upload, in order and apart, the log asked over the object alone
/// and its answer kept for the next; none, counted, where the log cannot
/// say or knows no upload of it before, so the whole object goes up.
fn written_runs(object: &Object) -> Option<Vec<(usize, usize)>> {
    let since = object.stamp.load(Ordering::Acquire);
    let found = ask_log(object).map(|(_, found)| found);
    let (Some(found), true) = (found, since != 0) else {
        count(WRITTEN_UNKNOWN, 1);
        return None;
    };
    let end = object.start.saturating_add(object.length);
    let reading = ravana_watch::reading();
    let mut runs: Vec<(usize, usize)> = Vec::new();
    for (page, _) in found.into_iter().filter(|&(_, stamp)| stamp > since) {
        let parts = reading.parts_after(page, since);
        let base = usize::try_from(page)
            .ok()?
            .checked_mul(ravana_watch::BLOCK)?;
        for part in (0..16).filter(|&part| parts & (1 << part) != 0) {
            let low = base + part * LOG_PART;
            let (from, to) = (low.max(object.start), (low + LOG_PART).min(end));
            if from < to {
                joined(&mut runs, (from, to));
            }
        }
    }
    Some(runs)
}

/// The whole of `object` taken from title memory now and its copy into
/// `copy` queued ahead of the next submission, counted as `kind`, its
/// digest kept with the check. Whether it was queued: not without a host
/// or upload memory.
fn queue_whole(object: &Object, copy: &Copy, kind: Counted) -> bool {
    if written_wanted() {
        let _ = ask_log(object);
    }
    let queued = queue_read(object.start, object.length, copy, |place| {
        if checking() {
            let digest = crate::resource::copies::digest_of(place).max(1);
            object.hash.store(digest, Ordering::Release);
        }
    });
    if queued {
        object.events.fetch_add(1, Ordering::AcqRel);
        tally(kind, 1);
        tally(
            Counted::UploadBytes,
            u64::try_from(object.length).unwrap_or(0),
        );
    }
    queued
}

/// Ahead of a submission's lists on `host`: the frame's sweep, with the
/// check; then every upload waiting goes up, [`send_queued`].
pub fn send(host: &Host) {
    sweep();
    send_queued(host);
}

/// Ahead of a submission's lists whose uploads the sender sends, the line
/// promised its pass: the frame's sweep alone.
pub fn ahead() {
    sweep();
}

/// The turn of sends: one at a time, from taking the uploads to their
/// send's fence, so uploads cut earlier never go up after later ones and a
/// submission's send waits for one another thread has begun.
static SEND_TURN: Mutex<()> = Mutex::new(());

/// The turn of sends, held for a test that keeps the uploads' sends
/// waiting for it.
#[cfg(test)]
pub(crate) fn turn_tested() -> std::sync::MutexGuard<'static, ()> {
    SEND_TURN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Every upload waiting on `host` goes to the copy queue in the order cut
/// once its bytes are in, the host's queue behind them, the pieces of
/// arenas noted taken by that send and buffers of their own kept until it
/// has run, in the turn of sends; the sender's passes call it between
/// submissions. Whether anything went.
pub fn send_queued(host: &Host) -> bool {
    send_waiting(|ups, own| copy_queue::send(host, ups, own))
}

/// What [`send_queued`] does, the uploads put on the copy queue in `pass`,
/// the sender's pass of sends, whose value the pieces are noted taken by.
pub fn send_in(pass: &mut copy_queue::Pass, host: &Host) -> bool {
    send_waiting(|ups, own| copy_queue::send_in(pass, host, ups, own).then(|| pass.value()))
}

/// Every upload waiting, once its bytes are in, given to `send` in the
/// order cut with the buffers of their own, in the turn of sends, the
/// pieces of arenas noted taken by the value `send` gives. Whether
/// anything went.
fn send_waiting(send: impl FnOnce(&[Up<'_>], Vec<factory::Buffer>) -> Option<u64>) -> bool {
    let _turn = SEND_TURN.lock().unwrap_or_else(PoisonError::into_inner);
    if !QUEUED.swap(false, Ordering::AcqRel) {
        return false;
    }
    let waiting = take_until_now();
    let ups: Vec<Up<'_>> = waiting
        .iter()
        .map(|upload| Up {
            to: &upload.to,
            at: upload.at,
            from: &upload.piece.buffer.resource,
            offset: upload.piece.offset,
            length: upload.length,
        })
        .collect();
    let own: Vec<factory::Buffer> = waiting
        .iter()
        .filter(|upload| upload.piece.arena.is_none())
        .map(|upload| upload.piece.buffer.clone())
        .collect();
    let value = send(&ups, own).unwrap_or(u64::MAX);
    let mut sends = SENDS.lock().unwrap_or_else(PoisonError::into_inner);
    for upload in &waiting {
        sends.arenas.taken(upload.piece.arena, value);
    }
    !waiting.is_empty()
}

/// The uploads cut before now, taken out of the queue in the order cut once
/// every one of them has its bytes, waiting meanwhile with the lock let go,
/// the wait counted; still marked queued where uploads cut since are left
/// for the next send.
fn take_until_now() -> Vec<Waiting> {
    let mut sends = SENDS.lock().unwrap_or_else(PoisonError::into_inner);
    let until = sends.next;
    let began = std::time::Instant::now();
    while sends
        .waiting
        .iter()
        .take_while(|upload| upload.number < until)
        .any(|upload| !upload.taken)
    {
        sends = TAKEN.wait(sends).unwrap_or_else(PoisonError::into_inner);
    }
    WAITED.fetch_add(
        u64::try_from(began.elapsed().as_micros()).unwrap_or(u64::MAX),
        Ordering::Relaxed,
    );
    let ready = sends
        .waiting
        .iter()
        .take_while(|upload| upload.number < until)
        .count();
    let taken: Vec<Waiting> = sends.waiting.drain(..ready).collect();
    if !sends.waiting.is_empty() {
        QUEUED.store(true, Ordering::Release);
    }
    taken
}

/// Tells the buffer objects of the last second when there are any: the
/// objects in the class by heap with their kibibytes, those that left, the
/// copies made and their kibibytes, what was counted, by [`Counted`], and
/// what write locks' closes handed to helpers cost, [`closing::spent`].
/// Sends the closes per frame of `frames`, with the milliseconds of the
/// game's threads and the submissions, to the overlay while it shows.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's counts and microseconds are far below 2^52"
)]
fn speak(frames: u64, _long: bool) {
    let counts: [u64; COUNTED] = std::array::from_fn(|at| COUNTS[at].swap(0, Ordering::Relaxed));
    let [aside, held, held_us, helper_us, line_us] = closing::spent();
    let frames = frames.max(1) as f64;
    let ms = |micros: u64| micros as f64 / 1000.0 / frames;
    crate::output::overlay::closes_second(aside as f64 / frames, (ms(held_us), ms(line_us)));
    let mut alive = [0_u64; 2];
    let mut alive_bytes = [0_u64; 2];
    let (mut left, mut copies, mut copy_bytes) = (0_u64, 0_u64, 0_u64);
    for object in objects().values() {
        let length = u64::try_from(object.length).unwrap_or(0);
        if !object.in_class() {
            left += 1;
            continue;
        }
        alive[object.heap as usize] += 1;
        alive_bytes[object.heap as usize] += length;
        if let Some(copy) = object.copy() {
            copies += 1;
            copy_bytes += copy.shader_buffer().size;
        }
    }
    if alive.iter().sum::<u64>() + left == 0 && counts.iter().all(|&amount| amount == 0) {
        return;
    }
    let at = |what: Counted| counts[what as usize];
    let shelf = SHELF.figures();
    tracing::info!(
        target: "d3d12",
        combined = alive[0],
        combined_kib = alive_bytes[0] >> 10,
        coherent = alive[1],
        coherent_kib = alive_bytes[1] >> 10,
        left,
        copies,
        copy_kib = copy_bytes >> 10,
        shelf_buffers = shelf[0],
        shelf_kib = shelf[1] >> 10,
        shelf_resting_kib = shelf[2] >> 10,
        registered = at(Counted::Registered),
        registered_coherent = at(Counted::RegisteredCoherent),
        registered_kib = at(Counted::RegisteredBytes) >> 10,
        by_device = at(Counted::ByDevice),
        at_return = at(Counted::AtReturn),
        borrowed = at(Counted::Borrowed),
        released = at(Counted::Released),
        stale = at(Counted::Stale),
        opened = at(Counted::Opened),
        closes = at(Counted::Closes),
        closes_unseen = at(Counted::ClosesUnseen),
        closes_before_use = at(Counted::ClosesBeforeUse),
        first_uploads = at(Counted::FirstUploads),
        close_uploads = at(Counted::CloseUploads),
        open_uploads = at(Counted::OpenUploads),
        upload_kib = at(Counted::UploadBytes) >> 10,
        open_uses = at(Counted::OpenUses),
        submitted_open = at(Counted::SubmittedOpen),
        windows = at(Counted::Windows),
        swept = at(Counted::Swept),
        swept_kib = at(Counted::SweptBytes) >> 10,
        changed_unseen = at(Counted::ChangedUnseen),
        left_read_lock = counts[LEFT],
        left_shader_writes = counts[LEFT + 1],
        left_copy_destination = counts[LEFT + 2],
        left_our_write = counts[LEFT + 3],
        left_no_memory = counts[LEFT + 4],
        out_card_writes = counts[OUT],
        out_read_back = counts[OUT + 1],
        out_elsewhere = counts[OUT + 2],
        out_over = counts[OUT + 3],
        out_device = counts[OUT + 4],
        out_read_back_object = counts[OUT + 5],
        parts_saved_kib = counts[SAVED] >> 10,
        whole_locks = counts[LOCK_SHAPES],
        part_locks = counts[LOCK_SHAPES + 1],
        written_unknown = counts[WRITTEN_UNKNOWN],
        closes_aside = aside,
        closes_held = held,
        closes_held_ms = held_us / 1000,
        closes_helper_ms = helper_us / 1000,
        closes_line_ms = line_us / 1000,
        "buffer objects in the last second"
    );
}

mod closing;

#[cfg(test)]
mod tests;
