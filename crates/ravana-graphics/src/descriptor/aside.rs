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
//! The round thread runs above normal on the fast cores, as the line's
//! thread does, and its helpers at the helper priority, on the fast cores
//! from `RAVANA_FAST_CORES=2`.
//!
//! With `RAVANA_HEAP_SYNC_AT_SUBMIT` (on unless 0) the round is asked as
//! the title submits, before the line takes the submission, spec 05's
//! marks: the submission is given the number of a round that begins after
//! its submit, asked when none waits to begin, and waits for that round,
//! or a later one where a wait its queue went past was met in memory or a
//! submission prepared before it wrote a placed heap's memory, so the
//! round runs while it waits in the line. A record the title writes after
//! submitting is left to a later round, as the console's card could miss
//! it too.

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

/// Whether rounds are asked at the title's submit:
/// `RAVANA_HEAP_SYNC_AT_SUBMIT`, on unless 0.
static AT_SUBMIT: Flag = Flag::new("RAVANA_HEAP_SYNC_AT_SUBMIT", Rule::OnUnlessZero);

/// Since the meter last spoke: rounds asked at a submit, preparings that
/// found theirs asked earlier, preparings that asked theirs late, those
/// with no mark, and preparings whose copies wrote a placed heap's memory.
static MARKS: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];

/// The round every submission prepared from now on waits for at least: one
/// begun after a submission's copies wrote a placed heap's memory.
static LOWEST_ROUND: AtomicU64 = AtomicU64::new(0);

/// Whether the marks' line was given to the meter.
static MARKS_SPEAKING: AtomicBool = AtomicBool::new(false);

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
    /// The round begun last: every round asked up to it has begun.
    running: u64,
    /// When the last asked round began.
    began: Option<Instant>,
}

/// The rounds asked and done.
static COUNTS: Mutex<Counts> = Mutex::new(Counts {
    asked: 0,
    done: 0,
    running: 0,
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

/// Whether marks are taken: rounds asked at the title's submit, rounds
/// aside and their thread started, and a round asked before.
fn marking(counts: &Counts) -> bool {
    AT_SUBMIT.on()
        && ASIDE.on()
        && STARTED.get() == Some(&true)
        && (counts.asked != 0 || counts.done != 0)
}

/// The number of a round that begins after now, asked when none waits to
/// begin, as the title submits, spec 05's mark: the round asked last when
/// it has not begun, else the next, asked here; 0 when marks are not
/// taken.
pub fn round_after_now() -> u64 {
    if !AT_SUBMIT.on() {
        return 0;
    }
    let mut counts = counts();
    if !marking(&counts) {
        return 0;
    }
    let (mark, ask) = round_after(counts.asked, counts.running);
    if !ask {
        return mark;
    }
    counts.asked = mark;
    drop(counts);
    CHANGED.notify_all();
    MARKS[0].fetch_add(1, Ordering::Relaxed);
    mark
}

/// With rounds `asked` asked and round `running` begun last, each round
/// run in the order asked: the number of a round that begins after now,
/// and whether it must be asked, the round asked last when it has not
/// begun, else the next.
pub const fn round_after(asked: u64, running: u64) -> (u64, bool) {
    if asked > running {
        (asked, false)
    } else {
        (asked + 1, true)
    }
}

/// Whether rounds are asked at the title's submit,
/// `RAVANA_HEAP_SYNC_AT_SUBMIT`.
pub fn marks_on() -> bool {
    AT_SUBMIT.on()
}

/// The round a submission about to be prepared with `mark` waits for:
/// asked when it was not, at least the round begun after the last
/// preparing whose copies wrote a placed heap's memory; none without a
/// mark, when the submission asks its round as it is prepared.
pub fn after(mark: u64) -> Option<Ticket> {
    if !AT_SUBMIT.on() {
        return None;
    }
    if mark == 0 {
        MARKS[3].fetch_add(1, Ordering::Relaxed);
        return None;
    }
    if !MARKS_SPEAKING.swap(true, Ordering::Relaxed) {
        crate::output::meter::add_speaker(speak);
    }
    let mark = mark.max(LOWEST_ROUND.load(Ordering::Relaxed));
    let mut counts = counts();
    if !marking(&counts) {
        return None;
    }
    let late = counts.asked < mark;
    counts.asked = counts.asked.max(mark);
    drop(counts);
    if late {
        CHANGED.notify_all();
        MARKS[2].fetch_add(1, Ordering::Relaxed);
    } else {
        MARKS[1].fetch_add(1, Ordering::Relaxed);
    }
    Some(Ticket(mark))
}

/// A submission's copies of title memory wrote a placed heap's memory:
/// every submission prepared after it waits for a round begun after now.
pub fn copies_wrote_heaps() {
    let next = counts().asked + 1;
    LOWEST_ROUND.fetch_max(next, Ordering::Relaxed);
    MARKS[4].fetch_add(1, Ordering::Relaxed);
}

/// Tells what the marks did a frame in the last second, when rounds were
/// asked at the title's submit.
fn speak(frames: u64, _long: bool) {
    let [asked, earlier, late, unmarked, wrote] = MARKS
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed));
    if asked + earlier + late + unmarked == 0 {
        return;
    }
    let frames = frames.max(1);
    tracing::info!(target: "d3d12", asked_at_submit = asked / frames, found_earlier = earlier / frames, asked_late = late / frames, no_mark = unmarked / frames, copies_wrote_heaps = wrote / frames, "record rounds asked at the title's submit, a frame");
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
            counts.running = counts.asked;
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
    ravana_watch::place_round();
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

/// The record rounds as a wait for the card that stands long tells them:
/// those asked, begun and done, and how long ago the last asked began; no
/// lock waited for.
pub(crate) fn told() -> String {
    crate::card_waits::unless_busy(
        &COUNTS,
        |counts| {
            let began = counts.began.map_or_else(String::new, |began| {
                format!(
                    ", the last asked begun {} ms ago",
                    began.elapsed().as_millis()
                )
            });
            format!(
                "asked {}, begun {}, done {}{began}",
                counts.asked, counts.running, counts.done
            )
        },
        String::from("the rounds' lock held"),
    )
}

/// Microseconds submissions waited for their rounds, and unasked rounds
/// run, so far.
pub fn counted() -> (u64, u64) {
    (
        WAITED.load(Ordering::Relaxed),
        EARLY_RUN.load(Ordering::Relaxed),
    )
}
