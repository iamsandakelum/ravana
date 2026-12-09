//! Per-frame counts of the title's barriers, for the log and F3.
//!
//! The title's barrier calls are counted by kind: UAV waits, transitions,
//! aliasing barriers and full barriers. Ravana's handling is counted too:
//! calls merged into barriers already held, entries dropped because they
//! order nothing, and the barrier calls recorded on the PC lists. Held
//! barriers that met a state call before any work are counted apart, with
//! the calls merged into them after it. Each list thread keeps its counts
//! and adds them to the totals in batches, [`crate::output::tally`]. The
//! counts are logged once a second and passed to F3.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crate::output::tally::{self, Held};

/// What is counted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Counted {
    /// Barrier calls and syncs of the title's.
    Calls = 0,
    /// Entries or waits that order unordered-access writes.
    Uav = 1,
    /// Entries that move a resource to another state or layout.
    Transitions = 2,
    /// Aliasing barriers.
    Aliasing = 3,
    /// Full barriers, the title's own and those made full.
    Full = 4,
    /// Calls merged into barriers already held.
    Merged = 5,
    /// Entries dropped because they order nothing, and cache syncs passed
    /// over.
    Dropped = 6,
    /// Barrier calls recorded on the PC lists for the title's barriers.
    Recorded = 7,
    /// Held barriers that met a state call before any work: kept held
    /// with `RAVANA_BARRIERS_PAST_STATE` on, recorded there with it off.
    AfterState = 8,
    /// Calls merged into held barriers after a state call.
    PastState = 9,
}

/// How many things are counted.
pub(crate) const COUNTED: usize = 10;

/// The counts since the last log line.
static COUNTS: [AtomicU64; COUNTED] = [const { AtomicU64::new(0) }; COUNTED];

/// Whether the log line was registered with the meter.
static SPEAKING: AtomicBool = AtomicBool::new(false);

thread_local! {
    /// This thread's counts not yet added to [`COUNTS`].
    static HELD: Held<COUNTED> = const { Cell::new(([0; COUNTED], 0)) };
}

/// Adds `amount` to the count of `what`, through this thread's held
/// counts.
pub(crate) fn count(what: Counted, amount: u64) {
    if amount == 0 {
        return;
    }
    if !SPEAKING.load(Ordering::Relaxed) && !SPEAKING.swap(true, Ordering::Relaxed) {
        crate::output::meter::add_speaker(speak);
    }
    tally::add_many(&HELD, &COUNTS, what as usize, amount);
}

/// The counts per frame over `frames` frames, taking them.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's counts are far below 2^52"
)]
fn take(frames: u64) -> [f64; COUNTED] {
    let frames = frames.max(1) as f64;
    std::array::from_fn(|at| COUNTS[at].swap(0, Ordering::Relaxed) as f64 / frames)
}

/// Logs the last second's counts per frame over `frames` frames and
/// passes them to F3; nothing in a second without title barriers.
fn speak(frames: u64, _long: bool) {
    let per = take(frames);
    if per.iter().all(|&count| count == 0.0) {
        return;
    }
    crate::output::overlay::barriers_second(per);
    let shown = |what: Counted| format!("{:.1}", per[what as usize]);
    tracing::info!(
        target: "host",
        calls = %shown(Counted::Calls),
        uav = %shown(Counted::Uav),
        transitions = %shown(Counted::Transitions),
        aliasing = %shown(Counted::Aliasing),
        full = %shown(Counted::Full),
        merged = %shown(Counted::Merged),
        dropped = %shown(Counted::Dropped),
        recorded = %shown(Counted::Recorded),
        after_state = %shown(Counted::AfterState),
        past_state = %shown(Counted::PastState),
        "title barriers per frame: calls, by kind, merged, dropped and recorded"
    );
}

#[cfg(test)]
mod tests {
    use super::{COUNTED, Counted};

    /// The kinds count in their own places, one after another.
    #[test]
    fn kinds_have_their_own_places() {
        let places = [
            Counted::Calls,
            Counted::Uav,
            Counted::Transitions,
            Counted::Aliasing,
            Counted::Full,
            Counted::Merged,
            Counted::Dropped,
            Counted::Recorded,
            Counted::AfterState,
            Counted::PastState,
        ]
        .map(|what| what as usize);
        assert_eq!(places, std::array::from_fn::<usize, COUNTED, _>(|at| at));
    }
}
