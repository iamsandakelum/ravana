//! Buffers of the game's write-combined heap the card writes, taken as the
//! card's from their making to their release, behind
//! `RAVANA_TAKEN_BUFFERS=1`: a buffer whose making allocates it all in
//! that heap, bound for a write of the card's (unordered access, or exactly
//! a copy's destination; a member of the ring of buffer objects is judged
//! without its copy-destination bit), of processor kind 0 or 1, no
//! texture, not marked as read back by the processor, and no ring's member
//! unless one of the functions that make rings whose members the card
//! writes is making it. It is decided where the device makes its resource
//! inside the making, so whatever the making sets up there finds it taken.
//! Its copy is made in the card's memory at its first use, a piece of the
//! takes' shelf when it is small (`super::shelf`), zeros where no initial
//! data goes up, and is the buffer: nothing asks the write log about it,
//! brings it up, compares it or brings it back, and what shaders write
//! stays there, as the console's card keeps it. The processor's bytes go up
//! whole only from its initial
//! data and at each close of a write lock seen open on it, on the copy
//! queue ahead of the next submission, the first queued before the copy
//! can be found. The processor reading its title memory reads bytes the
//! card never wrote back: a fill or a title copy over a take goes on the
//! card instead, reading its copy there, `crate::list::card_steps`; a
//! refresh of another copy over a take, a window or an exact copy of a
//! view, leaves the take's bytes alone, and a submission whose lists asked
//! it first copies them into that copy from the take's copy on the card,
//! `crate::list::handoff`, counted; a read lock on one takes it out of
//! the class for good, as a buffer the processor reads back is no
//! card-only memory, its copy's bytes brought into title memory behind
//! every submission on the queue before the lock returns; and each of
//! Ravana's own reads of title memory there still made are counted by
//! reader, expected none. A
//! making over a take whose release was not heard gives the old one back,
//! counted as stale. Its release gives the range back, as does a making
//! that took it and then failed, counted as failed; lists holding its copy
//! keep it.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock, Weak};
use std::time::Instant;

use ravana_core::switches::{Flag, Rule};

use super::copy::Copy;
use super::factory;
use super::finals::Lock;
use super::shelf::Shelf;
use super::uploaded::Creating;
use crate::host::Host;

/// Whether card-written buffers are taken: `RAVANA_TAKEN_BUFFERS`, on
/// unless 0.
#[cfg_attr(
    test,
    expect(dead_code, reason = "tests take buffers only where a test turns it on")
)]
static TAKEN_BUFFERS: Flag = Flag::new("RAVANA_TAKEN_BUFFERS", Rule::OnUnlessZero);

#[cfg(test)]
thread_local! {
    /// Whether a test on this thread takes buffers whatever the switch
    /// says, kept to its own thread so other tests' buffers stay theirs.
    pub(crate) static TESTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The XMem flags and protection of the game's write-combined heap.
const WRITE_COMBINED_HEAP: (u64, u32) = (0x283, 0x2404);

/// The step a copy's bytes are made on.
const COPY_STEP: u64 = 64 << 10;

/// The shelves the takes' small copies are cut from: in the card's memory,
/// and in the PC's memory the card reads for those the card has no room
/// for.
static SHELVES: [Shelf; 2] = [
    Shelf::new(factory::Kind::Unordered),
    Shelf::new(factory::Kind::Shared),
];

/// Why a buffer the game made is not taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Out {
    /// Its making was handed its memory.
    Borrowed = 0,
    /// It is bound for no write of the card's.
    NotCardWritten = 1,
    /// Its processor kind is a coherent heap's.
    ProcessorKind = 2,
    /// It is a texture.
    Texture = 3,
    /// It is marked as read back by the processor.
    ReadBack = 4,
    /// Its memory lies outside the write-combined heap, or partly.
    Elsewhere = 5,
    /// It is a ring's member no maker of card-written rings makes.
    Ring = 6,
}

/// How many [`Out`] there are.
const OUTS: usize = 7;

/// Who read title memory of a taken buffer on the processor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reader {
    /// A fill of a list's scratch.
    Fill = 0,
    /// A title copy done on the processor.
    TitleCopy = 1,
    /// A refresh of a copy that is no take's, a window or an exact copy of
    /// a view.
    Refresh = 2,
}

/// How many [`Reader`] there are.
pub(crate) const READERS: usize = 3;

/// A buffer taken as the card's.
#[derive(Debug)]
pub struct Taken {
    /// Its first byte.
    start: usize,
    /// Its bytes.
    length: usize,
    /// Whether the processor's bytes are to go up when its copy is made:
    /// initial data, or a write lock closed before the copy.
    pending: AtomicBool,
    /// The write locks open on it now.
    open: AtomicU32,
    /// Its copy, once made.
    copy: Mutex<Option<Arc<Copy>>>,
}

/// The takes by start; they never overlap.
static TAKEN: RwLock<BTreeMap<usize, Arc<Taken>>> = RwLock::new(BTreeMap::new());

/// The span the takes cover, for lookups outside it to answer with no
/// lock.
static SPAN: super::span::Span = super::span::Span::new();

/// Whether any buffer was taken, asked first on the busy paths.
static ANY: AtomicBool = AtomicBool::new(false);

/// What [`COUNTS`] counts, in order.
#[derive(Debug, Clone, Copy)]
enum Counted {
    /// Buffers taken.
    Taken = 0,
    /// Their bytes.
    TakenBytes = 1,
    /// Of them, ring members.
    RingMembers = 2,
    /// Takes given back at a making over them.
    Stale = 3,
    /// Takes released.
    Released = 4,
    /// Uploads at a copy's making.
    FirstUploads = 5,
    /// Uploads at a close.
    CloseUploads = 6,
    /// The uploads' bytes.
    UploadBytes = 7,
    /// Closes before the copy was made.
    ClosesBeforeUse = 8,
    /// Closes of a write lock not seen open.
    ClosesUnseen = 9,
    /// Read locks on taken buffers.
    ReadLocks = 10,
    /// Copies or uploads that could not be had.
    NoMemory = 11,
    /// Takes given back by a making that failed.
    Failed = 12,
    /// Copies of a take's bytes into another copy refreshed over it.
    Overlays = 13,
    /// Their bytes.
    OverlayBytes = 14,
    /// Takes a read lock took out of the class.
    Untaken = 15,
    /// Of them, those whose copy's bytes came into title memory before the
    /// lock returned.
    Fetched = 16,
    /// Of them, those whose copy's bytes could not come: a write lock was
    /// open on it or an upload of a write lock's bytes waited for a
    /// submission, or no list or read-back memory could be had.
    Unfetched = 17,
    /// The microseconds their bytes took to come.
    FetchMicros = 18,
    /// Buffers not taken, by [`Out`], from here, then reads of taken
    /// title memory, by [`Reader`].
    Out = 19,
}

/// Where [`COUNTS`] counts buffers not taken.
const OUT: usize = Counted::Out as usize;

/// Where [`COUNTS`] counts reads of taken title memory.
const READ: usize = OUT + OUTS;

/// Where [`COUNTS`] counts copies placed in the PC's memory the card
/// reads, the card past four fifths of its budget.
const IN_PC: usize = READ + READERS;

/// How many kinds [`COUNTS`] counts.
const COUNTED: usize = IN_PC + 1;

/// What was counted since the meter last spoke.
static COUNTS: [AtomicU64; COUNTED] = [const { AtomicU64::new(0) }; COUNTED];

/// Whether the line was given to the meter.
static SPEAKING: AtomicBool = AtomicBool::new(false);

/// The copies of takes a read lock took out of the class, whose slots are
/// to be made again.
static LEFT: Mutex<Vec<Weak<Copy>>> = Mutex::new(Vec::new());

/// Counts `amount` at `at` of [`COUNTS`].
fn count(at: usize, amount: u64) {
    COUNTS[at].fetch_add(amount, Ordering::Relaxed);
}

/// Counts `amount` of `what`.
fn tally(what: Counted, amount: u64) {
    count(what as usize, amount);
}

/// The takes, read.
fn taken() -> std::sync::RwLockReadGuard<'static, BTreeMap<usize, Arc<Taken>>> {
    TAKEN.read().unwrap_or_else(PoisonError::into_inner)
}

/// The takes, to change.
fn taken_mut() -> super::span::Changing<'static, Taken> {
    super::span::Changing::new(TAKEN.write().unwrap_or_else(PoisonError::into_inner), &SPAN)
}

impl super::span::Spanned for Taken {
    /// The address past its last byte.
    fn end(&self) -> usize {
        self.start + self.length
    }
}

/// Whether card-written buffers are taken: `RAVANA_TAKEN_BUFFERS`, on
/// unless 0; in tests only where a test turned them on.
pub fn wanted() -> bool {
    #[cfg(test)]
    {
        TESTED.get()
    }
    #[cfg(not(test))]
    {
        TAKEN_BUFFERS.on()
    }
}

/// The takes sharing a byte with `[at, end)`.
fn meeting(
    map: &BTreeMap<usize, Arc<Taken>>,
    (at, end): (usize, usize),
) -> impl Iterator<Item = &Arc<Taken>> {
    map.range(..end)
        .rev()
        .take_while(move |(_, take)| take.start + take.length > at)
        .map(|(_, take)| take)
}

/// The rule for a making as `asked` says, `holder` the flags and
/// protection of the reservation holding all of its memory: none when it
/// is taken, else why not.
///
/// # Errors
///
/// Why it is not taken.
pub fn decide(asked: Creating, holder: Option<(u64, u32)>) -> Result<(), Out> {
    let bind = asked.class_bind();
    if !asked.allocates {
        return Err(Out::Borrowed);
    }
    if bind & 0x80 == 0 && bind != 0x104 && bind != 0x108 {
        return Err(Out::NotCardWritten);
    }
    if asked.flags & 3 > 1 {
        return Err(Out::ProcessorKind);
    }
    if asked.texture() {
        return Err(Out::Texture);
    }
    if (asked.flags >> 3) & 2 != 0 {
        return Err(Out::ReadBack);
    }
    if holder != Some(WRITE_COMBINED_HEAP) {
        return Err(Out::Elsewhere);
    }
    if asked.ring && !asked.taken_ring {
        return Err(Out::Ring);
    }
    Ok(())
}

/// The device makes a buffer resource over `[start, start + length)` as
/// the first inside a making that asked `asked`: whether it is taken, in
/// place of every take sharing a byte with it, whose release was not heard
/// and whose copies lists keep.
pub fn registering(asked: Creating, start: usize, length: usize) -> bool {
    if !wanted() || length == 0 {
        return false;
    }
    let holder = ravana_watch::reservations::holding(start, length);
    if let Err(why) = decide(asked, holder) {
        count(OUT + why as usize, 1);
        return false;
    }
    let take = Arc::new(Taken {
        start,
        length,
        pending: AtomicBool::new(asked.initial_data),
        open: AtomicU32::new(0),
        copy: Mutex::new(None),
    });
    let (stale, span) = {
        let mut map = taken_mut();
        let over: Vec<usize> = meeting(&map, (start, start + length))
            .map(|known| known.start)
            .collect();
        let mut span = (start, start + length);
        for gone in &over {
            if let Some(old) = map.remove(*gone) {
                span = (span.0.min(old.start), span.1.max(old.start + old.length));
            }
        }
        map.insert(start, take);
        (over.len(), span)
    };
    ANY.store(true, Ordering::Release);
    super::table::answers_moved_between(span.0, span.1);
    tally(Counted::Stale, u64::try_from(stale).unwrap_or(0));
    tally(Counted::Taken, 1);
    tally(Counted::TakenBytes, u64::try_from(length).unwrap_or(0));
    if asked.ring {
        tally(Counted::RingMembers, 1);
    }
    if !SPEAKING.swap(true, Ordering::Relaxed) {
        crate::output::meter::add_speaker(speak);
    }
    true
}

/// Lets go of the takes sharing a byte with `[start, start + length)`, a
/// making of another class over their memory: their copies let go, which
/// lists keep, counted as stale.
pub fn let_go_over(start: usize, length: usize) {
    if length == 0 || !ANY.load(Ordering::Acquire) {
        return;
    }
    let mut map = taken_mut();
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

/// Takes the take at `memory` out, its copy let go, which lists keep;
/// whether one was there.
fn take_out(memory: usize) -> bool {
    if memory == 0 || !ANY.load(Ordering::Acquire) {
        return false;
    }
    let Some(take) = taken_mut().remove(memory) else {
        return false;
    };
    super::table::answers_moved_between(take.start, take.start + take.length);
    true
}

/// The game gives back the memory at `memory`: the take there, if any,
/// gives its range back.
pub fn released(memory: usize) {
    if take_out(memory) {
        tally(Counted::Released, 1);
    }
}

/// A making that took the buffer at `memory` failed: the take gives its
/// range back, as the game never had the buffer.
pub fn failed(memory: usize) {
    if take_out(memory) {
        tally(Counted::Failed, 1);
    }
}

/// The take holding all of `[at, at + length)` in `map`.
fn holding_in(map: &BTreeMap<usize, Arc<Taken>>, at: usize, length: usize) -> Option<Arc<Taken>> {
    map.range(..=at)
        .next_back()
        .map(|(_, take)| take)
        .filter(|take| at + length.max(1) <= take.start + take.length)
        .cloned()
}

/// The take `lock` is on: the one at its buffer's memory, else the one
/// holding its pointer.
fn lock_take(lock: &Lock) -> Option<Arc<Taken>> {
    if !ANY.load(Ordering::Acquire) || lock.pointer == 0 || lock.size == 0 {
        return None;
    }
    let map = taken();
    lock.buffer
        .and_then(|buffer| map.get(&buffer.memory).cloned())
        .or_else(|| holding_in(&map, lock.pointer, 1))
}

/// The game opened `lock`: on a take, a read lock is counted and takes it
/// out of the class, as `untake` does, and any other is noted open.
/// Whether the lock was on a take, so nothing else is made of it.
pub fn locked(lock: &Lock) -> bool {
    let Some(take) = lock_take(lock) else {
        return false;
    };
    if lock.mode == 1 {
        tally(Counted::ReadLocks, 1);
        untake(&take);
    } else {
        take.open.fetch_add(1, Ordering::AcqRel);
    }
    true
}

/// Takes `take`, which a read lock reached, out of the class for good: it
/// leaves the registry, so the next bind finds an ordinary copy whose
/// shaders' writes land, the slots made on its copy are made again at the
/// next submission, and its copy's bytes come into title memory before
/// the lock returns, as [`fetch`] brings them, counted with their time.
/// Nothing when another took it out first.
fn untake(take: &Taken) {
    if !take_out(take.start) {
        return;
    }
    tally(Counted::Untaken, 1);
    let copy = take
        .copy
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    let Some(copy) = copy else {
        return;
    };
    LEFT.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(Arc::downgrade(&copy));
    let started = Instant::now();
    let fetched = fetch(take, &copy);
    tally(
        Counted::FetchMicros,
        u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX),
    );
    tally(
        if fetched {
            Counted::Fetched
        } else {
            Counted::Unfetched
        },
        1,
    );
}

/// Brings the bytes of `copy`, the copy of `take`, into title memory
/// behind every submission on the queue: copied into read-back memory on
/// the card and waited for, then each dword that differs from title memory
/// put there as a landing puts what shaders wrote, as title memory holds
/// the processor's bytes, which went up whole at the copy's making and at
/// each write lock's close. Whether they came: not while a write lock is
/// open on it or an upload of a write lock's bytes waits for a submission,
/// as title memory is newer there, nor without a host, a list or read-back
/// memory.
fn fetch(take: &Taken, copy: &Copy) -> bool {
    if take.open.load(Ordering::Acquire) > 0 || super::uploaded::waiting_into(copy) {
        return false;
    }
    let (Some(host), Ok(length)) = (crate::host::host(), u64::try_from(take.length)) else {
        return false;
    };
    let Some(back) = factory::make(host, factory::Kind::ReadBack, length) else {
        return false;
    };
    let Ok(mut list) = crate::list::host::HostList::fresh(host) else {
        return false;
    };
    list.time_work(
        host,
        crate::output::card_times::Program::Own("taken buffers read"),
    );
    unsafe {
        list.list().CopyBufferRegion(
            &back.resource,
            0,
            &copy.shader_buffer().resource,
            copy.shader_buffer().at,
            length,
        );
    }
    let ran = list.close().is_ok() && host.run_now(&[list.command_list()]).is_ok();
    list.recycle();
    if !ran || back.cpu == 0 {
        return false;
    }
    let card = unsafe {
        std::slice::from_raw_parts(
            std::ptr::with_exposed_provenance::<u8>(back.cpu),
            take.length,
        )
    };
    let mut held = vec![0; take.length];
    super::copy::read_title(take.start, &mut held);
    land_card_bytes(take.start, card, &mut held, copy.serial());
    true
}

/// Puts the bytes of `card`, a take's copy as the card holds it from title
/// address `title`, that differ from `held`, title memory as it stands,
/// into title memory, within the first and last byte that differ, as a
/// landing puts what shaders wrote, `serial` naming the copy; noted as
/// Ravana's own write.
fn land_card_bytes(title: usize, card: &[u8], held: &mut [u8], serial: u64) {
    let differs = |at: &usize| card.get(*at) != held.get(*at);
    let Some(first) = (0..card.len()).find(differs) else {
        return;
    };
    let last = (0..card.len()).rev().find(differs).unwrap_or(first);
    let frame = crate::queue::presents();
    let mut landings = ravana_watch::merge::Landings::default();
    let landed = ravana_watch::merge::land(
        title,
        card,
        held,
        &[(first, last + 1)],
        false,
        serial,
        frame,
        &mut landings,
    );
    if landed.bytes > 0 && !landed.own_view {
        let (at, bytes) = (title + first, last + 1 - first);
        ravana_watch::ask::our_writes(at, bytes);
        super::feed::layer_wrote(at, bytes);
        super::finals::written(at, bytes, true);
        super::uploaded::our_write(at, bytes);
    }
    landings.flush(frame);
}

/// The copies of takes a read lock took out of the class since this was
/// last asked, whose slots are to be made again.
pub fn take_left() -> Vec<Arc<Copy>> {
    let mut left = LEFT.lock().unwrap_or_else(PoisonError::into_inner);
    if left.is_empty() {
        return Vec::new();
    }
    left.drain(..).filter_map(|copy| copy.upgrade()).collect()
}

/// The game is about to close `lock`: on a take, a write lock's close seen
/// open takes the whole buffer from title memory now for its copy, or
/// marks it to go up when its copy is made. Whether the lock was on a
/// take.
pub fn unlocking(lock: &Lock) -> bool {
    let Some(take) = lock_take(lock) else {
        return false;
    };
    if lock.mode == 1 {
        return true;
    }
    let seen = take
        .open
        .try_update(Ordering::AcqRel, Ordering::Acquire, |open| {
            open.checked_sub(1)
        })
        .is_ok();
    if !seen {
        tally(Counted::ClosesUnseen, 1);
        return true;
    }
    let held = take.copy.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(copy) = held.as_ref() {
        if super::uploaded::queue_range(take.start, take.length, copy) {
            tally(Counted::CloseUploads, 1);
            tally(
                Counted::UploadBytes,
                u64::try_from(take.length).unwrap_or(0),
            );
        } else {
            tally(Counted::NoMemory, 1);
        }
    } else {
        take.pending.store(true, Ordering::Release);
        tally(Counted::ClosesBeforeUse, 1);
    }
    true
}

/// Whether a take holds any byte of `[at, at + length)`.
pub fn meets(at: u64, length: u64) -> bool {
    if !ANY.load(Ordering::Acquire) {
        return false;
    }
    let (Ok(at), Ok(length)) = (usize::try_from(at), usize::try_from(length)) else {
        return false;
    };
    SPAN.may_meet(at, length)
        && meeting(&taken(), (at, at.saturating_add(length.max(1))))
            .next()
            .is_some()
}

/// Whether a take holds all of `[at, at + length)`.
pub fn holds(at: u64, length: u64) -> bool {
    if !ANY.load(Ordering::Acquire) {
        return false;
    }
    let (Ok(at), Ok(length)) = (usize::try_from(at), usize::try_from(length)) else {
        return false;
    };
    SPAN.may_meet(at, length) && holding_in(&taken(), at, length).is_some()
}

/// Counts a read of `reader`'s of title memory `[at, at + length)` when a
/// take holds any of it.
pub fn note_read(reader: Reader, at: u64, length: u64) {
    if meets(at, length) {
        count(READ + reader as usize, 1);
    }
}

/// The takes sharing a byte with `[at, at + length)` whose copies are
/// made: each take's start and bytes, with its copy, which holds what the
/// card wrote there.
pub fn copies_meeting(at: u64, length: u64) -> Vec<(u64, u64, Arc<Copy>)> {
    if !ANY.load(Ordering::Acquire) {
        return Vec::new();
    }
    let (Ok(at), Ok(length)) = (usize::try_from(at), usize::try_from(length)) else {
        return Vec::new();
    };
    if !SPAN.may_meet(at, length) {
        return Vec::new();
    }
    meeting(&taken(), (at, at.saturating_add(length.max(1))))
        .filter_map(|take| {
            let copy = take
                .copy
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone()?;
            Some((
                u64::try_from(take.start).ok()?,
                u64::try_from(take.length).ok()?,
                copy,
            ))
        })
        .collect()
}

/// Counts `count` copies of takes' bytes into other copies refreshed over
/// them, of `bytes` bytes in all.
pub fn overlaid(count: u64, bytes: u64) {
    tally(Counted::Overlays, count);
    tally(Counted::OverlayBytes, bytes);
}

/// The copy of the take holding all of `[at, at + length)`, when made.
pub fn copy_holding(at: u64, length: u64) -> Option<Arc<Copy>> {
    if !ANY.load(Ordering::Acquire) {
        return None;
    }
    let (at, length) = (usize::try_from(at).ok()?, usize::try_from(length).ok()?);
    if !SPAN.may_meet(at, length) {
        return None;
    }
    let take = holding_in(&taken(), at, length)?;
    take.copy
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

/// The copy of the take holding all of `[at, at + length)`, made on
/// `host` when it has none: the processor's bytes, when they are to go up,
/// are queued for the next submission before the copy can be found. None
/// where no take holds the range or the card gives no buffer or no upload
/// memory, which is counted.
pub fn copy_for(host: &Host, at: u64, length: u64) -> Option<Arc<Copy>> {
    if !ANY.load(Ordering::Acquire) {
        return None;
    }
    let (start, bytes) = (usize::try_from(at).ok()?, usize::try_from(length).ok()?);
    if !SPAN.may_meet(start, bytes) {
        return None;
    }
    let take = holding_in(&taken(), start, bytes)?;
    let mut held = take.copy.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(copy) = held.as_ref() {
        return Some(Arc::clone(copy));
    }
    let length = u64::try_from(take.length).ok()?;
    let Some((buffer, on_card, zeroed)) = copy_buffer(host, length) else {
        tally(Counted::NoMemory, 1);
        super::table::answers_moved_between(take.start, take.start + take.length);
        return None;
    };
    if !on_card {
        count(IN_PC, 1);
    }
    if buffer.lease.is_none() {
        crate::removal::name(&buffer.resource, || {
            format!(
                "the card's own buffer at {:#x}, {} bytes, taken",
                take.start, take.length
            )
        });
    }
    let base = u64::try_from(take.start).ok()?;
    let copy = Arc::new_cyclic(|myself| Copy::fed(base, length, buffer, myself.clone()));
    if !zeroed && !super::uploaded::queue_zeros(&copy, 0, copy.shader_buffer().size) {
        tally(Counted::NoMemory, 1);
        super::table::answers_moved_between(take.start, take.start + take.length);
        return None;
    }
    if take.pending.swap(false, Ordering::AcqRel) {
        if !super::uploaded::queue_range(take.start, take.length, &copy) {
            take.pending.store(true, Ordering::Release);
            tally(Counted::NoMemory, 1);
            super::table::answers_moved_between(take.start, take.start + take.length);
            return None;
        }
        tally(Counted::FirstUploads, 1);
        tally(Counted::UploadBytes, length);
    }
    *held = Some(Arc::clone(&copy));
    drop(held);
    Some(copy)
}

/// A buffer on `host` for a take's copy of `length` bytes, whether it lies
/// in the card's memory and whether it holds zeros: where the copy is
/// small enough (`super::shelf`), a piece of the takes' shelf in the
/// card's memory while the card's room allows, else of the one in the PC's
/// memory the card reads, counted there; else a buffer of its own, placed
/// as `factory::placeable` places one, holding the zeros it was made with.
fn copy_buffer(host: &Host, length: u64) -> Option<(factory::Buffer, bool, bool)> {
    if super::shelf::takes(length) {
        let on_card = crate::resource::room::may_place(length);
        let shelf = &SHELVES[usize::from(!on_card)];
        if let Some((piece, zeroed)) = shelf.cut(host, length) {
            if !on_card {
                crate::resource::room::count_pc(piece.size);
            }
            return Some((piece, on_card, zeroed));
        }
    }
    let (buffer, on_card) = factory::placeable(host, length.next_multiple_of(COPY_STEP))?;
    Some((buffer, on_card, true))
}

/// Tells the card-written buffers of the last second when there are any:
/// those taken with their kibibytes, the copies made and the kibibytes
/// they take, the takes' shelves' buffers with the kibibytes their pieces
/// hold and rest in, what was counted, by [`Counted`], and the copies
/// placed in the PC's memory the card reads.
fn speak(_frames: u64, _long: bool) {
    let counts: [u64; COUNTED] = std::array::from_fn(|at| COUNTS[at].swap(0, Ordering::Relaxed));
    let (mut alive, mut bytes, mut copies, mut copy_bytes) = (0_u64, 0_u64, 0_u64, 0_u64);
    for take in taken().values() {
        let length = u64::try_from(take.length).unwrap_or(0);
        alive += 1;
        bytes += length;
        if let Some(copy) = take
            .copy
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
        {
            copies += 1;
            copy_bytes += copy.shader_buffer().size;
        }
    }
    if alive == 0 && counts.iter().all(|&amount| amount == 0) {
        return;
    }
    let at = |what: Counted| counts[what as usize];
    let [card, pc] = [SHELVES[0].figures(), SHELVES[1].figures()];
    tracing::info!(
        target: "d3d12",
        alive,
        kib = bytes >> 10,
        copies,
        copy_kib = copy_bytes >> 10,
        shelf_buffers = card[0] + pc[0],
        shelf_kib = (card[1] + pc[1]) >> 10,
        shelf_resting_kib = (card[2] + pc[2]) >> 10,
        taken = at(Counted::Taken),
        taken_kib = at(Counted::TakenBytes) >> 10,
        ring_members = at(Counted::RingMembers),
        stale = at(Counted::Stale),
        released = at(Counted::Released),
        failed = at(Counted::Failed),
        first_uploads = at(Counted::FirstUploads),
        close_uploads = at(Counted::CloseUploads),
        upload_kib = at(Counted::UploadBytes) >> 10,
        closes_before_use = at(Counted::ClosesBeforeUse),
        closes_unseen = at(Counted::ClosesUnseen),
        read_locks = at(Counted::ReadLocks),
        untaken = at(Counted::Untaken),
        untaken_fetched = at(Counted::Fetched),
        untaken_unfetched = at(Counted::Unfetched),
        untaken_fetch_ms = at(Counted::FetchMicros) / 1000,
        no_memory = at(Counted::NoMemory),
        out_borrowed = counts[OUT],
        out_not_card_written = counts[OUT + 1],
        out_processor_kind = counts[OUT + 2],
        out_texture = counts[OUT + 3],
        out_read_back = counts[OUT + 4],
        out_elsewhere = counts[OUT + 5],
        out_ring = counts[OUT + 6],
        overlays = at(Counted::Overlays),
        overlay_kib = at(Counted::OverlayBytes) >> 10,
        read_by_fills = counts[READ],
        read_by_title_copies = counts[READ + 1],
        read_by_refreshes = counts[READ + 2],
        copies_in_pc = counts[IN_PC],
        "card-written buffers taken in the last second"
    );
}

#[cfg(test)]
mod tests;
