//! Buffers the card writes and the processor reads back, with
//! `RAVANA_READBACKS=1`: a buffer whose making allocates it all in the
//! write-combined heap or in one reservation the card reads coherently,
//! bound for unordered access, marked as read back by the processor and
//! no texture, as the members of the game's read-back rings are. The card
//! owns it from its making to its release: its copy in the card's memory
//! is the buffer, and nothing asks the write log about it, brings it up,
//! compares it or merges it back. What a submission's lists declare their
//! shaders write in one is copied behind them, from the lowest declared
//! byte to the highest, into a read-back buffer of the object's, at most
//! four kept, each free again once its copy has landed, and lands at the
//! title address once the submission has run, as Ravana's own write. A
//! read lock waits for nothing: the game reads two or three frames after
//! it recorded the write and finds what landed, counted by what it finds.
//! Its title bytes go up once when its copy is made. The processor writes
//! some of them while it holds a lock, a read lock among them, so every
//! close is judged: where title memory differs from what Ravana last left
//! there, the making's bytes, the last upload or the last landing, the
//! processor wrote it, and the whole object goes up ahead of the next
//! submission, or when its copy is made. With `RAVANA_READBACKS_WIDE`,
//! on unless 0, the copies of a submission land side by side on the
//! landing helpers, an object's on one of them, the write log told of them
//! all at once after; the line a second tells what a landing's parts
//! took: the write, the notes and the digest. With
//! `RAVANA_READBACKS_LIGHT`, on unless 0, a landing asks nothing of
//! Windows: it writes through Ravana's own view of the object's memory
//! where one view shows all of it, so no guard opens and nothing faults,
//! the log told of those pages together as the card's landings tell it,
//! and a landing of a whole object takes its digest of the bytes it
//! landed, reading neither title memory nor its protection; a landing of
//! part of one digests a copy of its title memory that a fault ends.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};

use ravana_core::switches::{Flag, Rule};

use super::copy::Copy;
use super::factory::{self, Buffer, Kind};
use super::finals::Lock;
use super::uploaded::Creating;
use crate::host::Host;
use crate::list::host::HostList;

/// Whether read-back objects are the card's: `RAVANA_READBACKS`, only at
/// 1, as each landing on the relay holds the signals behind it.
#[cfg_attr(
    test,
    expect(
        dead_code,
        reason = "tests make read-back objects only as each test says"
    )
)]
static READBACKS: Flag = Flag::new("RAVANA_READBACKS", Rule::OnlyIfOne);

/// Whether a submission's copies land side by side on the landing helpers:
/// `RAVANA_READBACKS_WIDE`, on unless 0.
static WIDE: Flag = Flag::new("RAVANA_READBACKS_WIDE", Rule::OnUnlessZero);

/// Whether a landing asks nothing of Windows: `RAVANA_READBACKS_LIGHT`, on
/// unless 0.
static LIGHT: Flag = Flag::new("RAVANA_READBACKS_LIGHT", Rule::OnUnlessZero);

/// Whether a landing written at the title's address goes unnoted in the
/// write log, as nothing asks the log about an object's memory:
/// `RAVANA_READBACKS_UNNOTED`, on unless 0.
static UNNOTED: Flag = Flag::new("RAVANA_READBACKS_UNNOTED", Rule::OnUnlessZero);

/// A test's word on light landings: 0 as the switch says, 1 off, 2 on.
#[cfg(test)]
pub(crate) static LIGHT_TESTED: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// Whether a landing asks nothing of Windows, a test's word first.
fn light() -> bool {
    #[cfg(test)]
    match LIGHT_TESTED.load(Ordering::Relaxed) {
        1 => return false,
        2 => return true,
        _ => {}
    }
    LIGHT.on()
}

/// A test's word on landing side by side: 0 as the switch says, 1 one at a
/// time, 2 side by side.
#[cfg(test)]
pub(crate) static WIDE_TESTED: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// Whether a submission's copies land side by side, a test's word first.
fn wide() -> bool {
    #[cfg(test)]
    match WIDE_TESTED.load(Ordering::Relaxed) {
        1 => return false,
        2 => return true,
        _ => {}
    }
    WIDE.on()
}

#[cfg(test)]
thread_local! {
    /// Whether a test on this thread makes read-back objects, whatever the
    /// switch says, kept to its own thread so other tests' buffers stay
    /// theirs.
    pub(crate) static TESTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The XMem flags and protection of the game's write-combined heap.
const WRITE_COMBINED_HEAP: (u64, u32) = (0x283, 0x2404);

/// The label in a reservation's protection of memory the card reads
/// coherently.
const COHERENT: u32 = 0x2_0000;

/// The step a copy's bytes are made on.
const COPY_STEP: u64 = 64 << 10;

/// The most read-back buffers an object keeps.
const KEPT: usize = 4;

/// A read-back buffer an object keeps, and whether a copy not landed yet
/// is in it.
#[derive(Debug)]
struct Kept {
    /// The buffer.
    buffer: Buffer,
    /// True from its copy's recording to its landing.
    busy: bool,
}

/// A read-back object.
#[derive(Debug)]
pub struct Object {
    /// Its first byte.
    start: usize,
    /// Its bytes.
    length: usize,
    /// False once released: copies in the air land nowhere.
    alive: AtomicBool,
    /// Its copy, once made.
    copy: Mutex<Option<Arc<Copy>>>,
    /// Its read-back buffers.
    buffers: Mutex<Vec<Kept>>,
    /// Copies sent behind submissions.
    sent: AtomicU64,
    /// Copies landed.
    landed: AtomicU64,
    /// Odd while a landing writes its title memory, two more after each.
    seq: AtomicU64,
    /// The digest of its title memory as Ravana last left it; 0 when not
    /// known.
    digest: AtomicU64,
    /// Whether its title memory is to go up when its copy is made: from
    /// its making until then.
    pending: AtomicBool,
}

/// The objects by start; they never overlap.
static OBJECTS: RwLock<BTreeMap<usize, Arc<Object>>> = RwLock::new(BTreeMap::new());

/// The span the objects cover, for lookups outside it to answer with no
/// lock.
static SPAN: super::span::Span = super::span::Span::new();

/// Whether any was made.
static ANY: AtomicBool = AtomicBool::new(false);

/// A span a list declared its shaders write in an object, as offsets.
#[derive(Debug, Clone)]
pub struct Span {
    /// The object.
    object: Arc<Object>,
    /// Its copy.
    copy: Arc<Copy>,
    /// The first byte declared.
    from: u64,
    /// One past the last.
    to: u64,
}

/// A copy behind a submission waiting to land.
#[derive(Debug)]
pub struct Landing {
    /// The object.
    object: Arc<Object>,
    /// The read-back buffer its bytes are in.
    buffer: Buffer,
    /// The span, as offsets.
    from: u64,
    /// See [`Landing::from`].
    to: u64,
}

/// What [`COUNTS`] counts, in order.
#[derive(Debug, Clone, Copy)]
enum Counted {
    /// Objects made.
    Made = 0,
    /// Their bytes.
    MadeBytes = 1,
    /// Objects released.
    Released = 2,
    /// Objects let go at a making over them.
    Stale = 3,
    /// Objects given back by a making that failed.
    Failed = 4,
    /// Spans copied behind submissions.
    Copies = 5,
    /// Their bytes.
    CopyBytes = 6,
    /// Copies landed in title memory.
    Landed = 7,
    /// Their bytes.
    LandedBytes = 8,
    /// Copies with no read-back buffer or list to be had.
    NoBuffer = 9,
    /// Read locks finding every copy sent landed.
    ReadCurrent = 10,
    /// Read locks finding a copy still in the air.
    ReadInAir = 11,
    /// Read locks finding nothing ever copied.
    ReadNever = 12,
    /// Locks that may write.
    WriteLocks = 13,
    /// Closes finding title memory as Ravana left it.
    CloseUnchanged = 14,
    /// Closes finding a write of the processor's, sent up whole.
    CpuWrites = 15,
    /// Closes not judged: a landing writing title memory, or title memory
    /// not readable.
    CloseNotJudged = 16,
    /// Uploads that could not be had.
    NoMemory = 17,
    /// Microseconds landings took writing title memory.
    WriteMicros = 18,
    /// Microseconds they took telling the fed heap, the final ranges, the
    /// buffer objects and the write log.
    NotesMicros = 19,
    /// Microseconds they took digesting title memory.
    DigestMicros = 20,
    /// Submissions whose copies landed side by side.
    WideLandings = 21,
    /// Landings written through Ravana's own view of the object's memory.
    OwnView = 22,
    /// Digests taken of the bytes a landing of a whole object landed.
    DigestLanded = 23,
    /// Microseconds the game's threads spent judging their closes of
    /// locks on objects.
    CloseMicros = 24,
}

/// How many kinds [`COUNTS`] counts.
const COUNTED: usize = 25;

/// What was counted since the meter last spoke.
static COUNTS: [AtomicU64; COUNTED] = [const { AtomicU64::new(0) }; COUNTED];

/// Whether the line was given to the meter.
static SPEAKING: AtomicBool = AtomicBool::new(false);

/// Counts `amount` of `what`.
fn tally(what: Counted, amount: u64) {
    COUNTS[what as usize].fetch_add(amount, Ordering::Relaxed);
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

/// Whether read-back objects are the card's: `RAVANA_READBACKS` only at
/// 1; in tests only as the test on the thread says.
pub fn wanted() -> bool {
    #[cfg(test)]
    {
        TESTED.get()
    }
    #[cfg(not(test))]
    {
        READBACKS.on()
    }
}

/// Whether a making as `asked` says, all of its memory in the reservation
/// of flags and protection `holder`, makes a read-back object.
pub fn decide(asked: Creating, holder: Option<(u64, u32)>) -> bool {
    asked.allocates
        && asked.bind & 0x80 != 0
        && (asked.flags >> 3) & 2 != 0
        && !asked.texture()
        && holder.is_some_and(|(flags, protect)| {
            (flags, protect) == WRITE_COMBINED_HEAP || protect & COHERENT != 0
        })
}

/// The objects sharing a byte with `[at, end)`.
fn meeting(
    map: &BTreeMap<usize, Arc<Object>>,
    (at, end): (usize, usize),
) -> impl Iterator<Item = &Arc<Object>> {
    map.range(..end)
        .rev()
        .take_while(move |(_, object)| object.start + object.length > at)
        .map(|(_, object)| object)
}

/// The object holding all of `[at, at + length)` in `map`.
fn holding_in(map: &BTreeMap<usize, Arc<Object>>, at: usize, length: usize) -> Option<Arc<Object>> {
    map.range(..=at)
        .next_back()
        .map(|(_, object)| object)
        .filter(|object| at + length.max(1) <= object.start + object.length)
        .cloned()
}

/// The device makes a buffer resource over `[start, start + length)` as the
/// first inside a making that asked `asked`: whether it is a read-back
/// object, in place of every object sharing a byte with it.
pub fn registering(asked: Creating, start: usize, length: usize) -> bool {
    if !wanted() || length == 0 {
        return false;
    }
    if !decide(asked, ravana_watch::reservations::holding(start, length)) {
        return false;
    }
    let object = Arc::new(Object {
        start,
        length,
        alive: AtomicBool::new(true),
        copy: Mutex::new(None),
        buffers: Mutex::new(Vec::new()),
        sent: AtomicU64::new(0),
        landed: AtomicU64::new(0),
        seq: AtomicU64::new(0),
        digest: AtomicU64::new(title_digest(start, length).unwrap_or(0)),
        pending: AtomicBool::new(true),
    });
    let (stale, span) = {
        let mut map = objects_mut();
        let over: Vec<usize> = meeting(&map, (start, start + length))
            .map(|known| known.start)
            .collect();
        let mut span = (start, start + length);
        for gone in &over {
            if let Some(old) = map.remove(*gone) {
                old.alive.store(false, Ordering::Release);
                span = (span.0.min(old.start), span.1.max(old.start + old.length));
            }
        }
        map.insert(start, object);
        (over.len(), span)
    };
    ANY.store(true, Ordering::Release);
    super::table::answers_moved_between(span.0, span.1);
    tally(Counted::Stale, u64::try_from(stale).unwrap_or(0));
    tally(Counted::Made, 1);
    tally(Counted::MadeBytes, u64::try_from(length).unwrap_or(0));
    if !SPEAKING.swap(true, Ordering::Relaxed) {
        crate::output::meter::add_speaker(speak);
    }
    true
}

/// Lets go of the objects sharing a byte with `[start, start + length)`,
/// a making of another class over their memory: their copies in the air
/// land nowhere, counted as stale.
pub fn let_go_over(start: usize, length: usize) {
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
            old.alive.store(false, Ordering::Release);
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

/// Takes the object at `memory` out, its copies in the air landing
/// nowhere; whether one was there.
fn take_out(memory: usize) -> bool {
    if memory == 0 || !ANY.load(Ordering::Acquire) {
        return false;
    }
    let Some(object) = objects_mut().remove(memory) else {
        return false;
    };
    object.alive.store(false, Ordering::Release);
    super::table::answers_moved_between(object.start, object.start + object.length);
    true
}

/// The game gives back the memory at `memory`: the object there, if any,
/// leaves.
pub fn released(memory: usize) {
    if take_out(memory) {
        tally(Counted::Released, 1);
    }
}

/// A making that registered an object at `memory` failed: the object
/// leaves, as the game never had the buffer.
pub fn failed(memory: usize) {
    if take_out(memory) {
        tally(Counted::Failed, 1);
    }
}

/// The object `lock` is on.
fn lock_object(lock: &Lock) -> Option<Arc<Object>> {
    if !ANY.load(Ordering::Acquire) || lock.pointer == 0 || lock.size == 0 {
        return None;
    }
    let map = objects();
    lock.buffer
        .and_then(|buffer| map.get(&buffer.memory).cloned())
        .or_else(|| holding_in(&map, lock.pointer, 1))
}

/// The digest of title memory `[start, start + length)` now, never 0;
/// none where it cannot be read in place.
fn title_digest(start: usize, length: usize) -> Option<u64> {
    crate::resource::copies::digest_in_place(start, length).map(|digest| digest.max(1))
}

/// The digest of an object's title memory at `at` once a landing wrote
/// `bytes`, all of it, there, never 0: taken of the bytes landed, reading
/// neither title memory nor its protection; none where book views show
/// any of it, as the digest in place gives none there.
fn landed_digest(at: usize, bytes: &[u8]) -> Option<u64> {
    let mut runs = Vec::new();
    ravana_watch::hooks::book_runs(at, bytes.len(), &mut runs);
    runs.is_empty()
        .then(|| crate::resource::copies::digest_of(bytes).max(1))
}

/// The digest of title memory `[start, start + length)` now, never 0,
/// taken of a copy of it that a fault ends, so nothing asks Windows
/// whether it is readable; none where book views show any of it, a change
/// of mapping is under way, or the copy faulted, as the digest in place
/// gives none there.
fn read_digest(start: usize, length: usize) -> Option<u64> {
    let mut runs = Vec::new();
    ravana_watch::hooks::book_runs(start, length, &mut runs);
    if !runs.is_empty() {
        return None;
    }
    let _steady = ravana_watch::mapping::try_read_in_place()?;
    let mut held = vec![0_u8; length];
    ravana_sys::safe::read(start, &mut held)
        .then(|| crate::resource::copies::digest_of(&held).max(1))
}

/// The game opened `lock`: on an object, a read lock waits for nothing and
/// is counted by what it finds; a lock that may write is counted. Whether
/// the lock was on an object.
pub fn locked(lock: &Lock) -> bool {
    let Some(object) = lock_object(lock) else {
        return false;
    };
    if lock.mode != 1 {
        tally(Counted::WriteLocks, 1);
        return true;
    }
    let (sent, landed) = (
        object.sent.load(Ordering::Acquire),
        object.landed.load(Ordering::Acquire),
    );
    tally(
        match (sent, landed >= sent) {
            (0, _) => Counted::ReadNever,
            (_, true) => Counted::ReadCurrent,
            (_, false) => Counted::ReadInAir,
        },
        1,
    );
    true
}

/// The game is about to close `lock`, of any mode: on an object, title
/// memory differing from what Ravana last left there is a write of the
/// processor's, and the whole object goes up ahead of the next submission,
/// or when its copy is made; a close while a landing writes title memory,
/// or where it cannot be read, is not judged. Whether the lock was on an
/// object.
pub fn unlocking(lock: &Lock) -> bool {
    let Some(object) = lock_object(lock) else {
        return false;
    };
    let seq = object.seq.load(Ordering::Acquire);
    let judging = std::time::Instant::now();
    let now = (seq % 2 == 0)
        .then(|| title_digest(object.start, object.length))
        .flatten()
        .filter(|_| object.seq.load(Ordering::Acquire) == seq);
    tally(Counted::CloseMicros, micros_since(judging));
    let Some(now) = now else {
        tally(Counted::CloseNotJudged, 1);
        return true;
    };
    if now == object.digest.load(Ordering::Acquire) {
        tally(Counted::CloseUnchanged, 1);
        return true;
    }
    object.digest.store(now, Ordering::Release);
    tally(Counted::CpuWrites, 1);
    let held = object.copy.lock().unwrap_or_else(PoisonError::into_inner);
    match held.as_ref() {
        Some(copy) => {
            if !super::uploaded::queue_range(object.start, object.length, copy) {
                tally(Counted::NoMemory, 1);
            }
        }
        None => object.pending.store(true, Ordering::Release),
    }
    true
}

/// Whether an object holds all of `[at, at + length)`.
pub fn holds(at: u64, length: u64) -> bool {
    if !ANY.load(Ordering::Acquire) {
        return false;
    }
    let (Ok(at), Ok(length)) = (usize::try_from(at), usize::try_from(length)) else {
        return false;
    };
    SPAN.may_meet(at, length) && holding_in(&objects(), at, length).is_some()
}

/// The copy of the object holding all of `[at, at + length)`, when made.
pub fn copy_holding(at: u64, length: u64) -> Option<Arc<Copy>> {
    if !ANY.load(Ordering::Acquire) {
        return None;
    }
    let (at, length) = (usize::try_from(at).ok()?, usize::try_from(length).ok()?);
    if !SPAN.may_meet(at, length) {
        return None;
    }
    let object = holding_in(&objects(), at, length)?;
    object
        .copy
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

/// The copy of the object holding all of `[at, at + length)`, made on
/// `host` when it has none, title memory queued to go up first and its
/// digest kept as what Ravana left; none where no object holds the range
/// or the card gives no buffer or upload memory.
pub fn copy_for(host: &Host, at: u64, length: u64) -> Option<Arc<Copy>> {
    if !ANY.load(Ordering::Acquire) {
        return None;
    }
    let (start, bytes) = (usize::try_from(at).ok()?, usize::try_from(length).ok()?);
    if !SPAN.may_meet(start, bytes) {
        return None;
    }
    let object = holding_in(&objects(), start, bytes)?;
    let mut held = object.copy.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(copy) = held.as_ref() {
        return Some(Arc::clone(copy));
    }
    let size = u64::try_from(object.length)
        .ok()?
        .next_multiple_of(COPY_STEP);
    let Some(buffer) = factory::make(host, Kind::Unordered, size) else {
        tally(Counted::NoMemory, 1);
        super::table::answers_moved_between(object.start, object.start + object.length);
        return None;
    };
    crate::removal::name(&buffer.resource, || {
        format!(
            "the card's buffer the processor reads back at {:#x}, {} bytes",
            object.start, object.length
        )
    });
    let base = u64::try_from(object.start).ok()?;
    let length = u64::try_from(object.length).ok()?;
    let copy = Arc::new_cyclic(|myself| Copy::fed(base, length, buffer, myself.clone()));
    if object.pending.swap(false, Ordering::AcqRel) {
        if !super::uploaded::queue_range(object.start, object.length, &copy) {
            object.pending.store(true, Ordering::Release);
            tally(Counted::NoMemory, 1);
            super::table::answers_moved_between(object.start, object.start + object.length);
            return None;
        }
        let left = title_digest(object.start, object.length).unwrap_or(0);
        object.digest.store(left, Ordering::Release);
    }
    *held = Some(Arc::clone(&copy));
    drop(held);
    Some(copy)
}

/// The span of `[address, address + length)` a list declared its shaders
/// write in `copy`, when `copy` is an object's.
pub fn declared(copy: &Arc<Copy>, address: u64, length: u64) -> Option<Span> {
    if !ANY.load(Ordering::Acquire) {
        return None;
    }
    let (start, _) = copy.range();
    let object = holding_in(&objects(), usize::try_from(start).ok()?, 1)?;
    let mine = object
        .copy
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .is_some_and(|mine| Arc::ptr_eq(mine, copy));
    if !mine {
        return None;
    }
    let (from, to) = copy.cut(address, length)?;
    Some(Span {
        object,
        copy: Arc::clone(copy),
        from,
        to,
    })
}

/// A read-back buffer of `object`'s length on `host` no copy is in, noted
/// busy; a new one is kept while fewer than [`KEPT`] are.
fn buffer_for(host: &Host, object: &Object) -> Option<Buffer> {
    let mut buffers = object
        .buffers
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if let Some(kept) = buffers.iter_mut().find(|kept| !kept.busy) {
        kept.busy = true;
        return Some(kept.buffer.clone());
    }
    let length = u64::try_from(object.length).ok()?;
    let buffer = factory::make(host, Kind::ReadBack, length)?;
    crate::removal::name(&buffer.resource, || {
        format!(
            "the read-back of the buffer at {:#x}, {} bytes",
            object.start, object.length
        )
    });
    if buffers.len() < KEPT {
        buffers.push(Kept {
            buffer: buffer.clone(),
            busy: true,
        });
    }
    Some(buffer)
}

/// Notes `buffer` of `object` free again.
fn free(object: &Object, buffer: &Buffer) {
    let mut buffers = object
        .buffers
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if let Some(kept) = buffers
        .iter_mut()
        .find(|kept| kept.buffer.cpu == buffer.cpu)
    {
        kept.busy = false;
    }
}

/// The list on `host` that copies `spans` into read-back buffers, each
/// object's joined from its lowest declared byte to its highest, and the
/// first level of each of `textures` into its own
/// (`crate::resource::read_backs`), after a barrier on every write of
/// unordered access, for a queue call of its own behind a submission's
/// lists, and the copies to land once it has run with the textures,
/// held until then; none when there is nothing to copy or no list can be
/// had.
pub fn behind(
    host: &Host,
    spans: &[Span],
    textures: Vec<crate::resource::read_backs::Behind>,
) -> Option<(
    HostList,
    Vec<Landing>,
    Vec<crate::resource::read_backs::Behind>,
)> {
    if spans.is_empty() && textures.is_empty() {
        return None;
    }
    let mut joined: Vec<Span> = Vec::new();
    for span in spans {
        match joined
            .iter_mut()
            .find(|known| Arc::ptr_eq(&known.object, &span.object))
        {
            Some(known) => {
                known.from = known.from.min(span.from);
                known.to = known.to.max(span.to);
            }
            None => joined.push(span.clone()),
        }
    }
    let Ok(mut list) = HostList::fresh(host) else {
        tally(Counted::NoBuffer, u64::try_from(joined.len()).unwrap_or(0));
        return None;
    };
    list.time_work(host, crate::output::card_times::Program::Own("read-backs"));
    unsafe {
        list.list()
            .ResourceBarrier(&[crate::draw::clamp::all_written()]);
    }
    let mut landings = Vec::new();
    for span in joined {
        let Some(buffer) = buffer_for(host, &span.object) else {
            tally(Counted::NoBuffer, 1);
            continue;
        };
        unsafe {
            list.list().CopyBufferRegion(
                &buffer.resource,
                span.from,
                &span.copy.shader_buffer().resource,
                span.copy.shader_buffer().at + span.from,
                span.to - span.from,
            );
        }
        landings.push(Landing {
            object: span.object,
            buffer,
            from: span.from,
            to: span.to,
        });
    }
    crate::resource::read_backs::record(list.list(), &textures);
    if (landings.is_empty() && textures.is_empty()) || list.close().is_err() {
        for landing in &landings {
            free(&landing.object, &landing.buffer);
        }
        tally(
            Counted::NoBuffer,
            u64::try_from(landings.len()).unwrap_or(0),
        );
        list.recycle();
        return None;
    }
    for landing in &landings {
        landing.object.sent.fetch_add(1, Ordering::AcqRel);
        tally(Counted::Copies, 1);
        tally(Counted::CopyBytes, landing.to - landing.from);
    }
    Some((list, landings, textures))
}

/// Lands `landings` once their submission has run: each object still
/// alive takes its span at its title address as Ravana's own write, told to
/// the write log, the fed heap, the final ranges and the buffer objects,
/// and its digest is taken anew; each read-back buffer is free again. With
/// more than one and `RAVANA_READBACKS_WIDE`, they land side by side on the
/// landing helpers and this thread, each object's on one as a submission's
/// copies are of distinct objects, the write log told of every span written
/// once they all have, under one hold of its lock, and of the pages written
/// through Ravana's own views under one stamp.
pub fn land(landings: Vec<Landing>) {
    if landings.len() < 2 || !wide() {
        for landing in landings {
            if let Some(written) = land_one(&landing) {
                tell_log(&[written]);
            }
            release_landing(&landing);
        }
        return;
    }
    tally(Counted::WideLandings, 1);
    let written: Arc<Mutex<Vec<Written>>> = Arc::new(Mutex::new(Vec::new()));
    let jobs: Vec<crate::memory::wide::Job> = landings
        .into_iter()
        .map(|landing| {
            let written = Arc::clone(&written);
            Box::new(move || {
                if let Some(span) = land_one(&landing) {
                    written
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push(span);
                }
                release_landing(&landing);
            }) as crate::memory::wide::Job
        })
        .collect();
    crate::memory::wide::run_landing(jobs);
    let spans = std::mem::take(&mut *written.lock().unwrap_or_else(PoisonError::into_inner));
    tell_log(&spans);
}

/// A title span a landing wrote, `(at, length)`, and whether through
/// Ravana's own view of its memory.
type Written = ((usize, usize), bool);

/// Tells the write log of the spans landings wrote, timed as their notes:
/// those written at the title's address as our own writes, under one hold
/// of its lock, unless with `RAVANA_READBACKS_UNNOTED` they go unnoted, as
/// nothing asks the log about an object's memory and a window over it at
/// most copies them once more; the pages of those written through Ravana's
/// own views as landed, under one stamp, as no guard saw them.
fn tell_log(written: &[Written]) {
    let noting = std::time::Instant::now();
    if !UNNOTED.on() {
        let direct: Vec<(usize, usize)> = written
            .iter()
            .filter(|(_, own)| !own)
            .map(|&(span, _)| span)
            .collect();
        if !direct.is_empty() {
            ravana_watch::ask::our_writes_all(&direct);
        }
    }
    let pages: Vec<u64> = written
        .iter()
        .filter(|(_, own)| *own)
        .flat_map(|&((at, length), _)| pages_of(at, length))
        .collect();
    if !pages.is_empty() {
        ravana_watch::guards::landed_pages(&pages, crate::queue::presents());
    }
    tally(Counted::NotesMicros, micros_since(noting));
}

/// The 4 KiB pages of `[at, at + length)`, numbered by address over 4 KiB.
fn pages_of(at: usize, length: usize) -> std::ops::Range<u64> {
    let first = u64::try_from(at / 0x1000).unwrap_or(0);
    let last = u64::try_from(at.saturating_add(length).div_ceil(0x1000)).unwrap_or(first);
    first..last
}

/// Lands `landing` when its object is still alive, as [`land`] says, but
/// for the write log's note: the title span written and whether through
/// Ravana's own view, which the log is still to be told of; none when
/// nothing was written.
fn land_one(landing: &Landing) -> Option<Written> {
    landing
        .object
        .alive
        .load(Ordering::Acquire)
        .then(|| write_back(landing))
        .flatten()
}

/// Notes the read-back buffer of `landing` free again and its copy landed.
fn release_landing(landing: &Landing) {
    free(&landing.object, &landing.buffer);
    landing.object.landed.fetch_add(1, Ordering::AcqRel);
}

/// The microseconds since `since`.
fn micros_since(since: std::time::Instant) -> u64 {
    u64::try_from(since.elapsed().as_micros()).unwrap_or(u64::MAX)
}

/// Writes the span of `landing` from its read-back buffer into its
/// object's title memory, told to the fed heap, the final ranges and the
/// buffer objects, the object's digest taken anew, each part timed for the
/// line; with `RAVANA_READBACKS_LIGHT` through Ravana's own view where one
/// shows the span, a whole object's digest taken of the bytes landed and
/// another's of a copy of its title memory that a fault ends.
/// The title span written and whether through an own view, which the write
/// log is still to be told of; none when it could not be written.
fn write_back(landing: &Landing) -> Option<Written> {
    let object = &landing.object;
    let (Ok(from), Ok(to)) = (usize::try_from(landing.from), usize::try_from(landing.to)) else {
        return None;
    };
    let bytes = unsafe {
        std::slice::from_raw_parts(
            std::ptr::with_exposed_provenance::<u8>(landing.buffer.cpu + from),
            to - from,
        )
    };
    let at = object.start + from;
    let light = light();
    object.seq.fetch_add(1, Ordering::AcqRel);
    let writing = std::time::Instant::now();
    let (wrote, own) = if light {
        write_light(at, bytes)
    } else {
        (ravana_sys::safe::write(at, bytes), false)
    };
    tally(Counted::WriteMicros, micros_since(writing));
    if wrote && own {
        tally(Counted::OwnView, 1);
    }
    if wrote {
        let noting = std::time::Instant::now();
        super::feed::layer_wrote(at, bytes.len());
        super::finals::written(at, bytes.len(), true);
        super::uploaded::our_write(at, bytes.len());
        tally(Counted::NotesMicros, micros_since(noting));
        tally(Counted::Landed, 1);
        tally(
            Counted::LandedBytes,
            u64::try_from(bytes.len()).unwrap_or(0),
        );
    }
    let digesting = std::time::Instant::now();
    let whole = from == 0 && to == object.length;
    let left = match (light && wrote, whole) {
        (true, true) => {
            tally(Counted::DigestLanded, 1);
            landed_digest(at, bytes)
        }
        (true, false) => read_digest(object.start, object.length),
        (false, _) => title_digest(object.start, object.length),
    };
    tally(Counted::DigestMicros, micros_since(digesting));
    object.digest.store(left.unwrap_or(0), Ordering::Release);
    object.seq.fetch_add(1, Ordering::AcqRel);
    wrote.then_some(((at, bytes.len()), own))
}

/// Writes `bytes` at title address `at` through Ravana's own view of its
/// memory where one view shows all of it, the mapping held still, so no
/// guard opens and nothing faults; else at the title's address. Whether
/// they went in, and whether through an own view.
fn write_light(at: usize, bytes: &[u8]) -> (bool, bool) {
    if let Some(_steady) = ravana_watch::mapping::try_read_in_place()
        && let Some(own) = ravana_watch::views::own_address(at, bytes.len())
    {
        return (ravana_sys::safe::write(own, bytes), true);
    }
    (ravana_sys::safe::write(at, bytes), false)
}

/// Tells the read-back objects of the last second, of `frames` frames,
/// when there are any; the landings a frame and their milliseconds, and the
/// closes judged a frame and their milliseconds on the game's threads,
/// handed to Ravana's panels too while one shows.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's landings and microseconds are far below 2^52"
)]
fn speak(frames: u64, _long: bool) {
    let counts: [u64; COUNTED] = std::array::from_fn(|at| COUNTS[at].swap(0, Ordering::Relaxed));
    let per_frame = |amount: u64| amount as f64 / frames.max(1) as f64;
    let spent = counts[Counted::WriteMicros as usize]
        + counts[Counted::NotesMicros as usize]
        + counts[Counted::DigestMicros as usize];
    let closes = counts[Counted::CloseUnchanged as usize]
        + counts[Counted::CpuWrites as usize]
        + counts[Counted::CloseNotJudged as usize];
    crate::output::overlay::landings_second(
        (
            per_frame(counts[Counted::Landed as usize]),
            per_frame(spent) / 1000.0,
        ),
        (
            per_frame(closes),
            per_frame(counts[Counted::CloseMicros as usize]) / 1000.0,
        ),
    );
    let (mut alive, mut bytes) = (0_u64, 0_u64);
    for object in objects().values() {
        alive += 1;
        bytes += u64::try_from(object.length).unwrap_or(0);
    }
    if alive == 0 && counts.iter().all(|&amount| amount == 0) {
        return;
    }
    let at = |what: Counted| counts[what as usize];
    tracing::info!(
        target: "d3d12",
        alive,
        kib = bytes >> 10,
        made = at(Counted::Made),
        made_kib = at(Counted::MadeBytes) >> 10,
        released = at(Counted::Released),
        stale = at(Counted::Stale),
        failed = at(Counted::Failed),
        copies = at(Counted::Copies),
        copy_kib = at(Counted::CopyBytes) >> 10,
        landed = at(Counted::Landed),
        landed_kib = at(Counted::LandedBytes) >> 10,
        no_buffer = at(Counted::NoBuffer),
        read_current = at(Counted::ReadCurrent),
        read_in_air = at(Counted::ReadInAir),
        read_never = at(Counted::ReadNever),
        write_locks = at(Counted::WriteLocks),
        close_unchanged = at(Counted::CloseUnchanged),
        cpu_writes = at(Counted::CpuWrites),
        close_not_judged = at(Counted::CloseNotJudged),
        no_memory = at(Counted::NoMemory),
        write_us = at(Counted::WriteMicros) / at(Counted::Landed).max(1),
        notes_us = at(Counted::NotesMicros) / at(Counted::Landed).max(1),
        digest_us = at(Counted::DigestMicros) / at(Counted::Landed).max(1),
        wide = at(Counted::WideLandings),
        own_view = at(Counted::OwnView),
        digest_landed = at(Counted::DigestLanded),
        close_us = at(Counted::CloseMicros) / (at(Counted::CloseUnchanged) + at(Counted::CpuWrites) + at(Counted::CloseNotJudged)).max(1),
        "read-back objects in the last second, a landing's write, notes and digest in microseconds on average, the submissions whose copies landed side by side (RAVANA_READBACKS_WIDE), the landings through Ravana's own views and the digests taken of the bytes landed (RAVANA_READBACKS_LIGHT), and a close's judging on the game's thread in microseconds on average"
    );
}

#[cfg(test)]
mod tests;
