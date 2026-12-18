//! Ravana's waits for the card that stand long (`RAVANA_CARD_WAIT_LIMIT`).
//! Each wait for a value of a submit fence stands here, with its thread,
//! while it waits. Once one has stood 5 seconds, one line tells the state
//! of everything the card and Ravana's threads wait on:
//!
//! - the submit fences: the values the card set them to, the highest
//!   signalled and handed out, and the submission lock;
//! - the waits standing, each marked where its value's signal is not on
//!   the queue, which no card can reach until a thread puts it there;
//! - the submissions published and not yet sent, and what the thread
//!   sending them does;
//! - the record rounds;
//! - each lane of the copy queue: values handed out, promised or owed,
//!   sent and finished, and what the host's queues were told to wait for;
//! - what the sender of the fed heap's copies does, and who has the fed
//!   heap's turn of sends;
//! - the release line.
//!
//! The line is told again only a minute later. Nothing here waits for a
//! lock another thread may hold while it waits.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError, TryLockError};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, HLOCAL, LocalFree};
use windows::Win32::System::Threading::{
    GetCurrentThreadId, GetThreadDescription, OpenThread, THREAD_QUERY_LIMITED_INFORMATION,
};

use crate::host::{Host, HostQueue};

/// How long after one line the next may be told.
const AGAIN: Duration = Duration::from_secs(60);

/// A wait standing: its own number, the waiting thread's id, the queue and
/// the value it waits for, and when it began, in microseconds of
/// [`now_micros`].
type Wait = (u64, u32, HostQueue, u64, u64);

/// The waits standing, in the order begun.
static STANDING: Mutex<Vec<Wait>> = Mutex::new(Vec::new());

/// The number the next wait takes.
static NEXT: AtomicU64 = AtomicU64::new(1);

/// When the last line was told; none before the first.
static TOLD: Mutex<Option<Instant>> = Mutex::new(None);

/// A wait standing, gone from the waits standing as it is dropped.
#[derive(Debug)]
#[must_use]
pub(crate) struct Standing(u64);

impl Drop for Standing {
    /// Takes the wait out of the waits standing.
    fn drop(&mut self) {
        STANDING
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|wait| wait.0 != self.0);
    }
}

/// Notes this thread waiting for `value` of `which`'s fence until the
/// guard is dropped.
pub(crate) fn stand(which: HostQueue, value: u64) -> Standing {
    let number = NEXT.fetch_add(1, Ordering::Relaxed);
    let thread = thread_id();
    STANDING
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push((number, thread, which, value, now_micros()));
    Standing(number)
}

/// The id Windows gives the calling thread.
pub(crate) fn thread_id() -> u32 {
    unsafe { GetCurrentThreadId() }
}

/// Microseconds since the first ask, a clock the waits and the threads
/// they wait on share.
pub(crate) fn now_micros() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    u64::try_from(START.get_or_init(Instant::now).elapsed().as_micros()).unwrap_or(u64::MAX)
}

/// Milliseconds from `micros`, a time of [`now_micros`], to now.
pub(crate) fn millis_since(micros: u64) -> u64 {
    now_micros().saturating_sub(micros) / 1_000
}

/// The thread of id `id` as a line tells it: its id and the name it was
/// given, where it has one.
pub(crate) fn thread_told(id: u32) -> String {
    let name = unsafe { OpenThread(THREAD_QUERY_LIMITED_INFORMATION, false, id) }
        .ok()
        .map_or_else(String::new, |thread| {
            let name = unsafe { GetThreadDescription(thread) }.map_or_else(
                |_| String::new(),
                |text| {
                    let named = unsafe { text.to_string() }.unwrap_or_default();
                    let _ = unsafe { LocalFree(Some(HLOCAL(text.0.cast()))) };
                    named
                },
            );
            let _ = unsafe { CloseHandle(thread) };
            name
        });
    format!("{id} '{name}'")
}

/// `guarded` read with `read` where no other thread holds its lock, else
/// `busy`.
pub(crate) fn unless_busy<T, R>(guarded: &Mutex<T>, read: impl FnOnce(&T) -> R, busy: R) -> R {
    match guarded.try_lock() {
        Ok(held) => read(&*held),
        Err(TryLockError::Poisoned(poisoned)) => read(&*poisoned.into_inner()),
        Err(TryLockError::WouldBlock) => busy,
    }
}

/// The waits standing as the line tells them: each one's thread, the
/// value and queue it waits for and for how long, marked where its signal
/// is not on the queue, past `signalled`.
fn standing_told(signalled: u64) -> String {
    let waits = STANDING
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    if waits.is_empty() {
        return String::from("none");
    }
    waits
        .iter()
        .map(|&(_, thread, which, value, since)| {
            let unsent = if which == HostQueue::Main && value > signalled {
                ", its signal not on the queue"
            } else {
                ""
            };
            format!(
                "thread {} waits for {value} of the {} queue {} ms{unsent}",
                thread_told(thread),
                which.word(),
                millis_since(since)
            )
        })
        .collect::<Vec<String>>()
        .join("; ")
}

/// Tells, once a wait for `what` has stood 5 seconds, the state of every
/// wait on the card and of the threads they wait on, unless told within
/// the last minute or being told on another thread now.
pub(crate) fn tell(host: &Host, what: &str) {
    if !due() {
        return;
    }
    let state = State::of(host);
    tracing::warn!(target: "d3d12", what, fences = state.fences, standing = state.standing, sends = state.sends, rounds = state.rounds, lanes = state.lanes, sender = state.sender, turn = state.turn, release = state.release, "a wait of Ravana's for the card stands: what every wait on the card and the threads it waits on stand at (RAVANA_CARD_WAIT_LIMIT)");
}

/// Whether the line is due, none told within the last minute and none
/// being told now; the time noted where it is.
fn due() -> bool {
    let mut told = match TOLD.try_lock() {
        Ok(told) => told,
        Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
        Err(TryLockError::WouldBlock) => return false,
    };
    if told.is_some_and(|at| at.elapsed() < AGAIN) {
        return false;
    }
    *told = Some(Instant::now());
    true
}

/// What every wait on the card and the threads it waits on stand at, each
/// part as the line tells it.
#[derive(Debug)]
pub(crate) struct State {
    /// The submit fences and the submission lock.
    pub(crate) fences: String,
    /// The waits standing.
    pub(crate) standing: String,
    /// The submissions published and not yet sent and the thread that
    /// sends them.
    pub(crate) sends: String,
    /// The record rounds.
    pub(crate) rounds: String,
    /// The copy queue's lanes.
    pub(crate) lanes: String,
    /// The sender of the fed heap's copies.
    pub(crate) sender: String,
    /// The fed heap's turn of sends.
    pub(crate) turn: String,
    /// The release line.
    pub(crate) release: String,
}

impl State {
    /// The state on `host` now.
    pub(crate) fn of(host: &Host) -> Self {
        Self {
            fences: host.fences_told(),
            standing: standing_told(crate::host::signalled()),
            sends: crate::list::send::told(),
            rounds: crate::descriptor::aside::told(),
            lanes: crate::memory::copy_queue::told(),
            sender: crate::memory::sender::told(),
            turn: crate::memory::feed::turn_told(),
            release: crate::resource::release::backlog(),
        }
    }
}

#[cfg(test)]
mod tests;
