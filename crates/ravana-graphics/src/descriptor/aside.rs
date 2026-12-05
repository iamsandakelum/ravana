//! Record rounds aside, spec 05 3.24. A submission's round makes the
//! descriptors the card reads from the records the title copied into its
//! placed heaps, which the spec measured at 13 ms a frame of the
//! submitting thread. Here it runs on a thread of its own,
//! `ravana-heap-sync`: a submission asks for a round as the title submits
//! it, so the round runs while the submission waits its turn and prepares,
//! asks a fresh one only where its own copies of title memory wrote a
//! placed heap's memory, and waits for its round before its lists go to
//! the queue. While rounds are being asked, the thread also runs an
//! unasked round each `RAVANA_HEAP_SYNC_EARLY` milliseconds it stands idle
//! (4; 0 none), so the round a submission waits for finds only what was
//! written since; a submission keeps such rounds off while its own copies
//! may write records, and while copies grown for more levels are shown.
//! `RAVANA_HEAP_SYNC_ASIDE=0` runs every round on the submitting thread.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, OnceLock, PoisonError, TryLockError};
use std::time::{Duration, Instant};

use ravana_core::switches::{Flag, Number, Rule};

use crate::host::Host;

/// Whether rounds run on their own thread: `RAVANA_HEAP_SYNC_ASIDE`, on
/// unless 0.
static ASIDE: Flag = Flag::new("RAVANA_HEAP_SYNC_ASIDE", Rule::OnUnlessZero);

/// How long the round thread stands idle before an unasked round, in
/// milliseconds: `RAVANA_HEAP_SYNC_EARLY`.
static EARLY: Number = Number::new("RAVANA_HEAP_SYNC_EARLY");

/// [`EARLY`] when the switch is unset.
const EARLY_DEFAULT: i64 = 4;

/// How recently a round must have been asked for unasked rounds to run.
const EARLY_WITHIN: Duration = Duration::from_millis(500);

/// The rounds asked and done, and when the last asked round began.
#[derive(Debug)]
struct Counts {
    /// Rounds asked.
    asked: u64,
    /// Rounds done: every round asked up to this one has run.
    done: u64,
    /// When the last asked round began.
    began: Option<Instant>,
}

/// The rounds asked and done.
static COUNTS: Mutex<Counts> = Mutex::new(Counts {
    asked: 0,
    done: 0,
    began: None,
});

/// Told when a round is asked or done.
static CHANGED: Condvar = Condvar::new();

/// Held by an unasked round while it runs, and by a submission keeping
/// them off.
static IDLE: Mutex<()> = Mutex::new(());

/// Whether the round thread runs, once started.
static STARTED: OnceLock<bool> = OnceLock::new();

/// Microseconds submissions waited for their rounds.
static WAITED: AtomicU64 = AtomicU64::new(0);

/// Unasked rounds run.
static EARLY_RUN: AtomicU64 = AtomicU64::new(0);

/// Whether a round that panicked was said.
static PANIC_SAID: AtomicBool = AtomicBool::new(false);

/// The counts, locked.
fn counts() -> MutexGuard<'static, Counts> {
    COUNTS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What a submission waits on: the round it asked for, 0 for one run
/// inline. Dropping it waits as [`Ticket::wait`] does, so lists never go
/// to the queue ahead of their round.
#[derive(Debug)]
#[must_use]
pub struct Ticket(u64);

impl Ticket {
    /// Waits until the round asked for has run, the wait counted.
    pub fn wait(self) {
        drop(self);
    }

    /// `later`, a round asked after this one, in its place: rounds run in
    /// the order asked, so waiting for `later` waits for this one too, and
    /// this one is let go without a wait of its own.
    pub fn superseded(mut self, later: Self) -> Self {
        self.0 = 0;
        later
    }
}

impl Drop for Ticket {
    /// Waits until the round asked for has run, the wait counted.
    fn drop(&mut self) {
        if self.0 == 0 {
            return;
        }
        let started = Instant::now();
        let mut counts = counts();
        while counts.done < self.0 {
            counts = CHANGED.wait(counts).unwrap_or_else(PoisonError::into_inner);
        }
        let micros = u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);
        WAITED.fetch_add(micros, Ordering::Relaxed);
    }
}

/// Unasked rounds kept off while it is held: one running is waited for,
/// and none starts until it is dropped.
#[derive(Debug)]
#[must_use]
pub struct Calm {
    /// The gate unasked rounds take, held until the guard is dropped.
    _gate: MutexGuard<'static, ()>,
}

/// Keeps unasked rounds off, once one running has ended, until the guard
/// is dropped: while a submission's own copies may write records, and
/// while it shows copies grown for more levels.
pub fn hold_off() -> Calm {
    Calm {
        _gate: IDLE.lock().unwrap_or_else(PoisonError::into_inner),
    }
}

/// Asks for a round before a submission's lists run, once its own copies
/// of title memory are done: on the round thread with the process's host,
/// started the first time, or on `host` here at once when rounds are not
/// aside or the thread cannot start.
pub fn ask(host: &Host) -> Ticket {
    ask_early().unwrap_or_else(|| {
        super::round::round(host);
        Ticket(0)
    })
}

/// Asks for a round on the round thread as a submission comes, before it
/// waits its turn, so the round runs meanwhile; none where rounds do not
/// run aside, as a round run here belongs to the submission's turn.
pub fn ask_early() -> Option<Ticket> {
    if !ASIDE.on() || !started() {
        return None;
    }
    let mut counts = counts();
    counts.asked += 1;
    let ticket = counts.asked;
    drop(counts);
    CHANGED.notify_all();
    Some(Ticket(ticket))
}

/// Whether the round thread runs, starting it the first time with the
/// process's host; not without one.
fn started() -> bool {
    *STARTED.get_or_init(|| {
        let Some(host) = crate::host::host() else {
            return false;
        };
        std::thread::Builder::new()
            .name("ravana-heap-sync".into())
            .spawn(move || serve(host))
            .is_ok()
    })
}

/// How long the round thread stands idle before an unasked round.
fn early() -> Duration {
    Duration::from_millis(u64::try_from(EARLY.or(EARLY_DEFAULT)).unwrap_or(0))
}

/// The round to run next: the newest asked, or none for an unasked one
/// after standing idle while rounds are being asked.
fn next() -> Option<u64> {
    let early = early();
    let mut counts = counts();
    loop {
        if counts.asked > counts.done {
            counts.began = Some(Instant::now());
            return Some(counts.asked);
        }
        let lately = counts
            .began
            .is_some_and(|began| began.elapsed() < EARLY_WITHIN);
        if early.is_zero() || !lately {
            counts = CHANGED.wait(counts).unwrap_or_else(PoisonError::into_inner);
            continue;
        }
        let (waited, timeout) = CHANGED
            .wait_timeout(counts, early)
            .unwrap_or_else(PoisonError::into_inner);
        counts = waited;
        if timeout.timed_out() && counts.asked == counts.done {
            return None;
        }
    }
}

/// Runs a round on `host`, said once if it panics.
fn round(host: &Host) {
    if catch_unwind(AssertUnwindSafe(|| super::round::round(host))).is_err()
        && !PANIC_SAID.swap(true, Ordering::Relaxed)
    {
        tracing::error!(target: "d3d12", "a record round panicked: the slots it was making may show what they showed");
    }
}

/// The round thread on `host`: each round asked, the newest standing for
/// every one asked before it, told to the waiting submissions, and an
/// unasked one while idle unless they are kept off; a round that panics
/// still counts as run.
fn serve(host: &'static Host) {
    loop {
        let Some(asked) = next() else {
            let calm = match IDLE.try_lock() {
                Ok(calm) => Some(calm),
                Err(TryLockError::Poisoned(poisoned)) => Some(poisoned.into_inner()),
                Err(TryLockError::WouldBlock) => None,
            };
            if calm.is_some() {
                round(host);
                EARLY_RUN.fetch_add(1, Ordering::Relaxed);
            }
            continue;
        };
        round(host);
        let mut counts = counts();
        counts.done = counts.done.max(asked);
        drop(counts);
        CHANGED.notify_all();
    }
}

/// Microseconds submissions waited for their rounds, and unasked rounds
/// run, so far.
pub fn counted() -> (u64, u64) {
    (
        WAITED.load(Ordering::Relaxed),
        EARLY_RUN.load(Ordering::Relaxed),
    )
}
