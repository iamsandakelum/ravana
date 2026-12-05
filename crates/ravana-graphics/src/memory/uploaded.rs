//! Buffer objects of the game's write-combined and coherent heaps that its
//! processor writes and the card only reads. Which buffers are such
//! objects is decided as the game makes them: the making allocated the
//! object's memory, all of it lies in the write-combined heap or in a
//! reservation labelled coherent, it is bound for no write of the card's
//! (unordered access, or a copy's destination; a member of a ring of buffer
//! objects is judged without its copy-destination bit), and it is not
//! marked as read back by the processor. An object is registered once and
//! its copy is made at its first use, in the card's memory, the whole
//! object going up from title memory ahead of the next submission and again
//! at each close of a write lock on it; nothing asks the write log about
//! it, brings it up, compares it or brings it back. A list that reads it
//! while a write lock on it is open is noted, and its bytes as they are
//! then go up ahead of that list's submission. A read lock on it, shader
//! writes declared on its copy, a title copy into it or a write of
//! Ravana's into its title memory take it out of the class: from then on
//! it is copied as any other buffer. Its release takes it out of the
//! registry; lists holding its copy keep it. `RAVANA_BUFFER_OBJECTS=0`
//! registers none.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};

use ravana_core::switches::{Flag, Rule};

use super::arena::{Arenas, Made, Piece};
use super::copy::Copy;
use super::copy_queue::{self, Up};
use super::factory::{self, Kind};
use super::finals::{Buffer, Lock};
use crate::host::Host;

/// Whether buffer objects are registered: `RAVANA_BUFFER_OBJECTS`, on
/// unless 0.
static BUFFER_OBJECTS: Flag = Flag::new("RAVANA_BUFFER_OBJECTS", Rule::OnUnlessZero);

/// The XMem flags and protection of the game's write-combined heap.
const WRITE_COMBINED_HEAP: (u64, u32) = (0x283, 0x2404);

/// The label in a reservation's protection of memory the card reads
/// coherently.
const COHERENT: u32 = 0x2_0000;

/// The step a copy's bytes are made on.
const COPY_STEP: u64 = 64 << 10;

/// The heap an object lies in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Heap {
    /// The write-combined heap.
    WriteCombined,
    /// A reservation labelled coherent.
    Coherent,
}

/// Why a buffer the game made is not an object of the class.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Out {
    /// Bound for a write of the card's.
    CardWrites,
    /// Marked as read back by the processor.
    ReadBack,
    /// Its memory lies outside both heaps, or partly.
    Elsewhere,
}

/// Why an object left the class.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Leave {
    /// A read lock on it: the processor reads there.
    ReadLock = 1,
    /// A list declared shader writes on its copy.
    ShaderWrites = 2,
    /// A title copy wrote into it.
    CopyDestination = 3,
    /// Ravana wrote its title memory.
    OurWrite = 4,
}

/// What the game said of a buffer as it made it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Making {
    /// The buffer as made.
    pub buffer: Buffer,
    /// Its bind flags.
    pub bind: u16,
    /// Whether the making allocated its memory.
    pub allocated: bool,
    /// Whether it is a member of a ring of buffer objects.
    pub object_ring: bool,
}

/// A buffer object of the class, or one that left it.
#[derive(Debug)]
pub struct Object {
    /// Its first byte.
    start: usize,
    /// Its bytes.
    length: usize,
    /// 0 while in the class, else the [`Leave`] it left by.
    left: AtomicU8,
    /// The write locks open on it now.
    open: AtomicU32,
    /// Its copy, once made.
    copy: Mutex<Option<Arc<Copy>>>,
}

impl Object {
    /// Its title range, start and bytes.
    pub fn range(&self) -> (usize, usize) {
        (self.start, self.length)
    }

    /// Whether it is in the class still.
    pub fn in_class(&self) -> bool {
        self.left.load(Ordering::Relaxed) == 0
    }

    /// Whether a write lock on it is open now.
    pub fn lock_open(&self) -> bool {
        self.open.load(Ordering::Relaxed) > 0
    }

    /// It leaves the class for `why`, the first reason alone counted.
    pub fn leave(&self, why: Leave) {
        if self
            .left
            .compare_exchange(0, why as u8, Ordering::Relaxed, Ordering::Relaxed)
            .is_ok()
        {
            count(LEFT + why as usize - 1, 1);
        }
    }

    /// Its copy, once made.
    fn copy(&self) -> Option<Arc<Copy>> {
        self.copy
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// The objects by start; they never overlap.
static OBJECTS: RwLock<BTreeMap<usize, Arc<Object>>> = RwLock::new(BTreeMap::new());

/// Whether any object was registered, asked first on the busy paths.
static ANY: AtomicBool = AtomicBool::new(false);

/// Since the meter last spoke: objects registered and their bytes, those
/// let go at a making over them, uploads at first use, at a close and at a
/// submission under an open lock with their bytes, uses under an open lock,
/// asks in the two heaps that found no object, then objects left by why
/// and buffers left out by why.
static COUNTS: [AtomicU64; 15] = [const { AtomicU64::new(0) }; 15];

/// Where [`COUNTS`] counts objects registered.
const REGISTERED: usize = 0;

/// Where it counts their bytes.
const REGISTERED_BYTES: usize = 1;

/// Where it counts objects let go at a making over them.
const STALE: usize = 2;

/// Where it counts uploads, at first use, at a close and at a
/// submission, then their bytes together.
const UPLOADS: usize = 3;

/// Where it counts the uploads' bytes.
const UPLOAD_BYTES: usize = 6;

/// Where it counts uses under an open lock.
const OPEN_USES: usize = 7;

/// Where it counts asks that found no object.
const MISSES: usize = 8;

/// Where it counts objects left, by [`Leave`].
const LEFT: usize = 9;

/// Where it counts buffers left out, by [`Out`].
const OUT: usize = 12;

/// Whether the line was given to the meter.
static SPEAKING: AtomicBool = AtomicBool::new(false);

/// Counts `amount` at `at` of [`COUNTS`].
fn count(at: usize, amount: u64) {
    COUNTS[at].fetch_add(amount, Ordering::Relaxed);
}

/// The objects, read.
fn objects() -> std::sync::RwLockReadGuard<'static, BTreeMap<usize, Arc<Object>>> {
    OBJECTS.read().unwrap_or_else(PoisonError::into_inner)
}

/// The objects, to change.
fn objects_mut() -> std::sync::RwLockWriteGuard<'static, BTreeMap<usize, Arc<Object>>> {
    OBJECTS.write().unwrap_or_else(PoisonError::into_inner)
}

/// Whether buffer objects are registered at all.
pub fn wanted() -> bool {
    BUFFER_OBJECTS.on()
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

/// The game made the buffer `making` says: one of the class is registered,
/// in place of any object over its memory whose release was not seen; one
/// that allocated its memory and is not of the class lets those go too.
/// Nothing while buffer objects are not wanted, for a texture, or for a
/// buffer on memory it did not allocate.
pub fn created(making: Making) {
    let buffer = making.buffer;
    if !wanted()
        || !making.allocated
        || buffer.memory == 0
        || buffer.length == 0
        || buffer.flags & 0x1F80 == 0x980
    {
        return;
    }
    let bind = if making.object_ring && making.bind & 0x80 == 0 {
        making.bind & !0x100
    } else {
        making.bind
    };
    let range = (buffer.memory, buffer.memory + buffer.length);
    let decided = decide(bind, buffer.flags, (buffer.memory, buffer.length));
    let mut map = objects_mut();
    let over: Vec<usize> = meeting(&map, range).map(|object| object.start).collect();
    let stale = over.len();
    for start in over {
        map.remove(&start);
    }
    match decided {
        Ok(_) => {
            map.insert(
                buffer.memory,
                Arc::new(Object {
                    start: buffer.memory,
                    length: buffer.length,
                    left: AtomicU8::new(0),
                    open: AtomicU32::new(0),
                    copy: Mutex::new(None),
                }),
            );
            ANY.store(true, Ordering::Release);
            drop(map);
            count(REGISTERED, 1);
            count(REGISTERED_BYTES, u64::try_from(buffer.length).unwrap_or(0));
            if !SPEAKING.swap(true, Ordering::Relaxed) {
                crate::output::meter::add_speaker(speak);
            }
        }
        Err(why) => {
            drop(map);
            count(OUT + why as usize, 1);
        }
    }
    count(STALE, u64::try_from(stale).unwrap_or(0));
}

/// The game gives back the memory at `memory`: the object there, if any,
/// leaves the registry.
pub fn released(memory: usize) {
    if memory == 0 || !ANY.load(Ordering::Acquire) {
        return;
    }
    objects_mut().remove(&memory);
}

/// The object `lock` is on: the one at its buffer's memory, else the one
/// holding its pointer.
fn lock_object(lock: &Lock) -> Option<Arc<Object>> {
    if !ANY.load(Ordering::Acquire) {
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

/// The game opened `lock`: on an object of the class, a read lock takes it
/// out of the class and any other is noted open on it. Whether the lock
/// was on an object of the class, so nothing else is made of it.
pub fn locked(lock: &Lock) -> bool {
    let Some(object) = lock_object(lock).filter(|object| object.in_class()) else {
        return false;
    };
    if lock.mode == 1 {
        object.leave(Leave::ReadLock);
    } else {
        object.open.fetch_add(1, Ordering::AcqRel);
    }
    true
}

/// The game is about to close `lock`: on an object of the class, a write
/// lock's close, seen opened or not, sends the whole object up to its copy
/// when it has one, as its first use reads title memory otherwise. Whether
/// the lock was on an object of the class.
pub fn unlocking(lock: &Lock) -> bool {
    if lock.mode == 1 {
        return false;
    }
    let Some(object) = lock_object(lock).filter(|object| object.in_class()) else {
        return false;
    };
    let mut open = object.open.load(Ordering::Acquire);
    while open > 0 {
        match object
            .open
            .compare_exchange_weak(open, open - 1, Ordering::AcqRel, Ordering::Acquire)
        {
            Ok(_) => break,
            Err(now) => open = now,
        }
    }
    if let Some(copy) = object.copy() {
        queue_whole(&object, &copy, 1);
    }
    true
}

/// The object of the class holding all of `[at, at + length)`, if any.
fn holding(at: usize, length: usize) -> Option<Arc<Object>> {
    if !ANY.load(Ordering::Acquire) {
        return None;
    }
    let map = objects();
    map.range(..=at)
        .next_back()
        .map(|(_, object)| object)
        .filter(|object| object.in_class() && at + length.max(1) <= object.start + object.length)
        .cloned()
}

/// The copy of the object of the class holding title memory `[at, at +
/// length)`, when it was made.
pub fn copy_holding(at: u64, length: u64) -> Option<Arc<Copy>> {
    let (at, length) = (usize::try_from(at).ok()?, usize::try_from(length).ok()?);
    holding(at, length)?.copy()
}

/// The copy of the object of the class holding title memory `[at, at +
/// length)`, made on `host` when it has none, the whole object then sent up
/// ahead of the next submission; none where no object holds the range,
/// counted where it lies in one of the two heaps, or the card gives no
/// buffer.
pub fn copy_for(host: &Host, at: u64, length: u64) -> Option<Arc<Copy>> {
    if !ANY.load(Ordering::Acquire) {
        return None;
    }
    let (start, bytes) = (usize::try_from(at).ok()?, usize::try_from(length).ok()?);
    let Some(object) = holding(start, bytes) else {
        if heap_of(start, 1).is_some() {
            count(MISSES, 1);
        }
        return None;
    };
    let mut held = object.copy.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(copy) = held.as_ref() {
        return Some(Arc::clone(copy));
    }
    let size = u64::try_from(object.length)
        .ok()?
        .next_multiple_of(COPY_STEP);
    let buffer = factory::make(host, Kind::Unordered, size)?;
    crate::removal::name(&buffer.resource, || {
        format!(
            "the copy of the buffer object at {:#x}, {} bytes",
            object.start, object.length
        )
    });
    let base = u64::try_from(object.start).ok()?;
    let length = u64::try_from(object.length).ok()?;
    let weak = Arc::downgrade(&object);
    let copy = Arc::new_cyclic(|myself| Copy::uploaded(base, length, buffer, weak, myself.clone()));
    *held = Some(Arc::clone(&copy));
    drop(held);
    queue_whole(&object, &copy, 0);
    Some(copy)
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

/// A title copy writes `[at, at + length)`: the objects of the class there
/// leave it before the copy finds a copy of it.
pub fn destination(at: u64, length: u64) {
    if let (Ok(at), Ok(length)) = (usize::try_from(at), usize::try_from(length)) {
        leave_over(at, length, Leave::CopyDestination);
    }
}

/// A list used an object while a write lock on it was open: counted.
pub fn used_open() {
    count(OPEN_USES, 1);
}

/// The objects a list used under an open lock are being submitted: each
/// still in the class sends its bytes as they are now up ahead of the
/// list.
pub fn submitting(used: &[Arc<Object>]) {
    for object in used.iter().filter(|object| object.in_class()) {
        if let Some(copy) = object.copy() {
            queue_whole(object, &copy, 2);
        }
    }
}

/// An upload waiting for a submission: `length` bytes of `piece` to `at`
/// of `to`.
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
}

/// The uploads waiting and the upload memory they are taken into.
#[derive(Debug)]
struct Sends {
    /// The uploads waiting, in the order their bytes were taken.
    waiting: Vec<Waiting>,
    /// The upload memory.
    arenas: Arenas,
}

/// The uploads.
static SENDS: Mutex<Sends> = Mutex::new(Sends {
    waiting: Vec::new(),
    arenas: Arenas::new(),
});

/// Whether uploads wait for a submission.
static QUEUED: AtomicBool = AtomicBool::new(false);

/// The whole of `object` taken from title memory now, and its copy into
/// `copy` queued ahead of the next submission, counted as upload `kind`:
/// 0 a first use, 1 a close, 2 a submission under an open lock. Where it
/// needs upload memory not made yet, the lock is let go while it is made.
fn queue_whole(object: &Object, copy: &Copy, kind: usize) {
    let length = u64::try_from(object.length).unwrap_or(0);
    let to = copy.shader_buffer().resource.clone();
    let mut made: Option<Made> = None;
    loop {
        let mut sends = SENDS.lock().unwrap_or_else(PoisonError::into_inner);
        match sends
            .arenas
            .cut_from(length, &mut made, copy_queue::finished())
        {
            Ok(piece) => {
                let into = std::ptr::with_exposed_provenance_mut::<u8>(piece.cpu());
                let place = unsafe { std::slice::from_raw_parts_mut(into, object.length) };
                super::copy::read_title(object.start, place);
                sends.waiting.push(Waiting {
                    piece,
                    to,
                    at: 0,
                    length,
                });
                QUEUED.store(true, Ordering::Release);
                drop(sends);
                count(UPLOADS + kind, 1);
                count(UPLOAD_BYTES, length);
                return;
            }
            Err(want) => {
                drop(sends);
                drop(made.take());
                let Some(host) = crate::host::made() else {
                    return;
                };
                let Some(fresh) = want.make(host) else {
                    return;
                };
                made = Some(fresh);
            }
        }
    }
}

/// Ahead of a submission's lists on `host`: every upload waiting goes to
/// the copy queue in the order taken, the host's queue behind them, the
/// pieces of arenas noted taken by that send and buffers of their own
/// kept until it has run.
pub fn send(host: &Host) {
    if !QUEUED.swap(false, Ordering::AcqRel) {
        return;
    }
    let waiting = std::mem::take(&mut SENDS.lock().unwrap_or_else(PoisonError::into_inner).waiting);
    let ups: Vec<Up> = waiting
        .iter()
        .map(|upload| Up {
            to: upload.to.clone(),
            at: upload.at,
            from: upload.piece.buffer.resource.clone(),
            offset: upload.piece.offset,
            length: upload.length,
        })
        .collect();
    let own: Vec<factory::Buffer> = waiting
        .iter()
        .filter(|upload| upload.piece.arena.is_none())
        .map(|upload| upload.piece.buffer.clone())
        .collect();
    let value = copy_queue::send(host, &ups, own).unwrap_or(u64::MAX);
    let mut sends = SENDS.lock().unwrap_or_else(PoisonError::into_inner);
    for upload in &waiting {
        sends.arenas.taken(upload.piece.arena, value);
    }
}

/// Tells the buffer objects of the last second when there are any: the
/// objects in the class and their kibibytes, those that left, the copies
/// made and their kibibytes, the objects registered, the uploads at first
/// use, at a close and at a submission under an open lock with their
/// kibibytes, the uses under an open lock, the asks that found no object,
/// the objects left by why, the buffers left out by why and the objects let
/// go at a making over them.
fn speak(_frames: u64, _long: bool) {
    let counts: [u64; 15] = std::array::from_fn(|at| COUNTS[at].swap(0, Ordering::Relaxed));
    let (alive, alive_bytes, left, copies, copy_bytes) = {
        let map = objects();
        map.values().fold(
            (0, 0, 0, 0, 0_u64),
            |(alive, bytes, left, copies, copy_bytes), object| {
                let length = u64::try_from(object.length).unwrap_or(0);
                let made = object.copy().is_some();
                if object.in_class() {
                    (
                        alive + 1,
                        bytes + length,
                        left,
                        copies + u64::from(made),
                        copy_bytes
                            + if made {
                                length.next_multiple_of(COPY_STEP)
                            } else {
                                0
                            },
                    )
                } else {
                    (alive, bytes, left + 1, copies, copy_bytes)
                }
            },
        )
    };
    if alive + left == 0 && counts.iter().all(|&amount| amount == 0) {
        return;
    }
    tracing::info!(
        target: "d3d12",
        alive,
        alive_kib = alive_bytes >> 10,
        left,
        copies,
        copy_kib = copy_bytes >> 10,
        registered = counts[REGISTERED],
        registered_kib = counts[REGISTERED_BYTES] >> 10,
        first_uploads = counts[UPLOADS],
        close_uploads = counts[UPLOADS + 1],
        open_uploads = counts[UPLOADS + 2],
        upload_kib = counts[UPLOAD_BYTES] >> 10,
        open_uses = counts[OPEN_USES],
        misses = counts[MISSES],
        left_read_lock = counts[LEFT],
        left_shader_writes = counts[LEFT + 1],
        left_copy_destination = counts[LEFT + 2],
        left_our_write = counts[LEFT + 3],
        out_card_writes = counts[OUT],
        out_read_back = counts[OUT + 1],
        out_elsewhere = counts[OUT + 2],
        stale = counts[STALE],
        "buffer objects in the last second"
    );
}

#[cfg(test)]
mod tests;
