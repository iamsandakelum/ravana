//! The pacing of the ray-tracing structure work submissions carry, the
//! card's time their lists' builds, refits, top levels and copies are
//! estimated to take as they record them. Submissions are prepared
//! together only while their work stays within [`CAP`] and neither holds
//! an item that goes to the card only alone; and before its lists go, a
//! submission waits for the flights in the air to land while their work
//! and its own pass the cap, one holding an item that goes alone waiting
//! for all of them, so the card never holds more structure work queued
//! than the cap beside one submission's own. On unless
//! `RAVANA_STRUCTURE_PACING=0`. A line a second tells the most work found
//! in the air, the waits with their milliseconds and the longest, those
//! for an item alone, and the submissions not prepared together.

use std::sync::Once;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use ravana_core::switches::{Flag, Rule};

/// Whether structure work is paced: `RAVANA_STRUCTURE_PACING`, on unless
/// 0.
static PACING: Flag = Flag::new("RAVANA_STRUCTURE_PACING", Rule::OnUnlessZero);

/// The most estimated structure work, in nanoseconds, of submissions
/// prepared together, and of the flights in the air beside a submission's
/// own: 50 ms, past which one item goes to the card alone.
pub const CAP: u64 = 50_000_000;

/// The most work found in the air before a submission since the last
/// line, in nanoseconds.
static MOST: AtomicU64 = AtomicU64::new(0);

/// Waits for room since the last line.
static WAITS: AtomicU64 = AtomicU64::new(0);

/// Their microseconds.
static WAITED: AtomicU64 = AtomicU64::new(0);

/// The longest one's microseconds.
static LONGEST: AtomicU64 = AtomicU64::new(0);

/// Waits of submissions holding an item that goes alone, since the last
/// line.
static ALONE: AtomicU64 = AtomicU64::new(0);

/// Submissions not prepared together with the one before them for their
/// structure work, since the last line.
static CUT: AtomicU64 = AtomicU64::new(0);

/// Gives the line to the meter, once.
static TELLING: Once = Once::new();

#[cfg(test)]
thread_local! {
    /// A test's word on pacing, for its own thread alone, whatever the
    /// switch says; none as it says.
    static FORCED: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Whether a submission waits for room now, for a test that lets the
/// flights land only once one does.
#[cfg(test)]
static WAITING: std::sync::Mutex<bool> = std::sync::Mutex::new(false);

/// Woken as a wait for room begins or ends.
#[cfg(test)]
static WAITING_MOVED: std::sync::Condvar = std::sync::Condvar::new();

/// Has the calling test's submissions pace structure work or not,
/// whatever the switch says; none goes back to it.
#[cfg(test)]
pub fn force(on: Option<bool>) {
    FORCED.set(on);
}

/// Waits until a submission waits for room, at most `within`; whether one
/// does.
#[cfg(test)]
pub fn wait_until_waiting(within: std::time::Duration) -> bool {
    let began = Instant::now();
    let mut waiting = WAITING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    while !*waiting {
        let left = within.saturating_sub(began.elapsed());
        if left.is_zero() {
            break;
        }
        waiting = WAITING_MOVED
            .wait_timeout(waiting, left)
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .0;
    }
    *waiting
}

/// Marks a wait for room begun, `true`, or ended, and wakes a test
/// waiting for one.
#[cfg(test)]
fn note_waiting(waiting: bool) {
    *WAITING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = waiting;
    WAITING_MOVED.notify_all();
}

/// Marks a wait for room begun or ended: nothing outside tests.
#[cfg(not(test))]
const fn note_waiting(_waiting: bool) {}

/// Whether structure work is paced, a test's word first.
pub fn on() -> bool {
    #[cfg(test)]
    if let Some(forced) = FORCED.get() {
        return forced;
    }
    PACING.on()
}

/// Whether a submission whose structure work is `work`, its nanoseconds
/// and whether it holds an item that goes alone, finds the card too full
/// with `in_air` nanoseconds of it in the air: always when it holds such an
/// item, else when the two pass the cap.
pub const fn crowds(in_air: u64, (nanos, alone): (u64, bool)) -> bool {
    alone || in_air.saturating_add(nanos) > CAP
}

/// Whether submissions whose structure work is `first` and `next`, as
/// [`crowds`] takes it, may be prepared together: neither holding an item
/// that goes alone and the two within the cap, or no work in either; any
/// with pacing off. Counted when they may not.
pub fn joins(first: (u64, bool), next: (u64, bool)) -> bool {
    if !on() || (first == (0, false) && next == (0, false)) {
        return true;
    }
    let together = !first.1 && !crowds(first.0, next);
    if !together {
        CUT.fetch_add(1, Ordering::Relaxed);
        tell();
    }
    together
}

/// With pacing on and a submission's structure work `work` crowding the
/// card beside what is in the air, [`crowds`], runs `wait`, a wait for
/// the flights in the air to land while the test it is given says it
/// still crowds it, the line ending that wait once nothing is left in the
/// air; counted for the line with its time when it waited. Whether it
/// waited.
pub fn make_room(work: (u64, bool), wait: impl FnOnce(&dyn Fn() -> bool) -> bool) -> bool {
    if work == (0, false) || !on() {
        return false;
    }
    let in_air = super::flights::structure();
    MOST.fetch_max(in_air, Ordering::Relaxed);
    tell();
    if !crowds(in_air, work) {
        return false;
    }
    note_waiting(true);
    let began = Instant::now();
    let waited = wait(&|| crowds(super::flights::structure(), work));
    note_waiting(false);
    if waited {
        let micros = u64::try_from(began.elapsed().as_micros()).unwrap_or(u64::MAX);
        WAITS.fetch_add(1, Ordering::Relaxed);
        WAITED.fetch_add(micros, Ordering::Relaxed);
        LONGEST.fetch_max(micros, Ordering::Relaxed);
        if work.1 {
            ALONE.fetch_add(1, Ordering::Relaxed);
        }
    }
    waited
}

/// Gives the line to the meter, once.
fn tell() {
    TELLING.call_once(|| crate::output::meter::add_speaker(speak));
}

/// Tells, once a second when anything was paced: the most structure work
/// found in the air before a submission, the waits for room a frame with
/// their milliseconds a frame and the longest, those of submissions
/// holding an item alone, and the submissions not prepared together a
/// frame; the most in the air and the time waited handed to Ravana's
/// panels while one shows.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's counts and microseconds are far below 2^52"
)]
fn speak(frames: u64, _long: bool) {
    let most = MOST.swap(0, Ordering::Relaxed);
    let waits = WAITS.swap(0, Ordering::Relaxed);
    let waited = WAITED.swap(0, Ordering::Relaxed);
    let longest = LONGEST.swap(0, Ordering::Relaxed);
    let alone = ALONE.swap(0, Ordering::Relaxed);
    let cut = CUT.swap(0, Ordering::Relaxed);
    let frames = frames.max(1) as f64;
    crate::output::overlay::pacing_second(most as f64 / 1e6, waited as f64 / 1e3 / frames);
    if most == 0 && waits == 0 && cut == 0 {
        return;
    }
    tracing::info!(
        target: "host",
        most_in_air_ms = format_args!("{:.1}", most as f64 / 1e6),
        waits = format_args!("{:.2}", waits as f64 / frames),
        waited_ms = format_args!("{:.1}", waited as f64 / 1e3 / frames),
        longest_ms = format_args!("{:.1}", longest as f64 / 1e3),
        alone,
        joins_cut = format_args!("{:.2}", cut as f64 / frames),
        "ray-tracing structure work paced on the submission line (RAVANA_STRUCTURE_PACING), a frame"
    );
}

#[cfg(test)]
mod tests;
