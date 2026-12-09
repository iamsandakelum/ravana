//! The uploads of write locks' closes on buffer objects, handed to a
//! helper with `RAVANA_CLOSES_ASIDE`: the game's thread lists the object
//! and goes on, where it asked the write log and took the written parts
//! itself. Helpers take the closes in the order made. A lock on the object
//! or its release takes its close first on the game's thread when no
//! helper has, waiting for one at it, so the game never writes the object
//! before its bytes are taken; a submission's sends take or wait for every
//! close made before them.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, TryLockError};
use std::time::Instant;

use super::Object;

/// The closes waiting for a helper and those being taken.
#[derive(Debug)]
struct Closes {
    /// The objects whose closes wait, each with its close's number, in the
    /// order made.
    waiting: VecDeque<(u64, Arc<Object>)>,
    /// The numbers of the closes being taken now.
    taking: Vec<u64>,
    /// The number the next close takes.
    next: u64,
}

/// The closes.
static CLOSES: Mutex<Closes> = Mutex::new(Closes {
    waiting: VecDeque::new(),
    taking: Vec::new(),
    next: 0,
});

/// Woken as a close is taken, for a submission waiting for it.
static TAKEN: Condvar = Condvar::new();

/// Whether a helper is taking closes.
static BUSY: AtomicBool = AtomicBool::new(false);

/// What the closes cost since the line last asked: those handed over,
/// those the game's thread took or waited for at a lock or a release and
/// its microseconds, the helpers' microseconds, and the submissions'
/// microseconds taking or waiting for them.
static SPENT: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];

/// The closes locked.
fn closes() -> MutexGuard<'static, Closes> {
    CLOSES.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The microseconds since `began`.
fn micros(began: Instant) -> u64 {
    u64::try_from(began.elapsed().as_micros()).unwrap_or(u64::MAX)
}

/// Hands the close of a write lock on `object` to a helper: noted waiting
/// on the object, listed, and a helper begun when none is at it.
pub(super) fn hand(object: Arc<Object>) {
    *object
        .closing
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = true;
    {
        let mut held = closes();
        let number = held.next;
        held.next += 1;
        held.waiting.push_back((number, object));
    }
    SPENT[0].fetch_add(1, Ordering::Relaxed);
    if !BUSY.swap(true, Ordering::AcqRel) {
        drop(crate::memory::wide::later(take_on_helper));
    }
}

/// Takes the closes waiting on a helper until none is left, then lets go
/// of being busy, taking up again what was handed over meanwhile unless
/// another helper did.
fn take_on_helper() {
    let began = Instant::now();
    loop {
        if let Some((number, object)) = next_below(u64::MAX) {
            take(number, &object);
            continue;
        }
        BUSY.store(false, Ordering::Release);
        if closes().waiting.is_empty() || BUSY.swap(true, Ordering::AcqRel) {
            break;
        }
    }
    SPENT[3].fetch_add(micros(began), Ordering::Relaxed);
}

/// The first close waiting when its number is below `until`, taken out of
/// the list and noted being taken.
fn next_below(until: u64) -> Option<(u64, Arc<Object>)> {
    let mut held = closes();
    if held
        .waiting
        .front()
        .is_none_or(|&(number, _)| number >= until)
    {
        return None;
    }
    let (number, object) = held.waiting.pop_front()?;
    held.taking.push(number);
    Some((number, object))
}

/// Takes close `number` of `object` when it still waits, then notes it
/// taken and wakes a submission waiting for it.
fn take(number: u64, object: &Object) {
    let mut waiting = object
        .closing
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    taken_here(&mut waiting, object);
    drop(waiting);
    closes().taking.retain(|&taking| taking != number);
    TAKEN.notify_all();
}

/// Takes `object`'s close, its object's close held as `waiting`, when it
/// waits: whether it did.
fn taken_here(waiting: &mut bool, object: &Object) -> bool {
    if !std::mem::replace(waiting, false) {
        return false;
    }
    super::close_upload(object);
    true
}

/// Before a lock on `object` or its release, on the game's thread: its
/// close taken here when one waits, or waited for while a helper takes
/// it, counted with the time that took.
pub(super) fn before_use(object: &Object) {
    let began = Instant::now();
    match object.closing.try_lock() {
        Ok(mut waiting) => {
            if !taken_here(&mut waiting, object) {
                return;
            }
        }
        Err(TryLockError::Poisoned(poisoned)) => {
            if !taken_here(&mut poisoned.into_inner(), object) {
                return;
            }
        }
        Err(TryLockError::WouldBlock) => {
            let mut waiting = object
                .closing
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            taken_here(&mut waiting, object);
        }
    }
    SPENT[1].fetch_add(1, Ordering::Relaxed);
    SPENT[2].fetch_add(micros(began), Ordering::Relaxed);
}

/// Before a submission's sends: every close made so far taken, those still
/// waiting on this thread and those a helper is at waited for, the time
/// counted.
pub(super) fn before_sends() {
    let began = Instant::now();
    let until = closes().next;
    loop {
        if let Some((number, object)) = next_below(until) {
            take(number, &object);
            continue;
        }
        let mut held = closes();
        while held.taking.iter().any(|&taking| taking < until) {
            held = TAKEN.wait(held).unwrap_or_else(PoisonError::into_inner);
        }
        if held
            .waiting
            .front()
            .is_none_or(|&(number, _)| number >= until)
        {
            break;
        }
    }
    SPENT[4].fetch_add(micros(began), Ordering::Relaxed);
}

/// What the closes cost since the last take, taken: those handed over,
/// those the game's thread took or waited for and its microseconds, the
/// helpers' microseconds and the submissions' microseconds.
pub(super) fn spent() -> [u64; 5] {
    std::array::from_fn(|at| SPENT[at].swap(0, Ordering::Relaxed))
}

/// Whether a close of `object` waits for its upload, for tests.
#[cfg(test)]
pub(super) fn waits(object: &Object) -> bool {
    *object
        .closing
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}
