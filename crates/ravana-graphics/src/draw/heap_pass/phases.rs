//! What the heap buffer passes take, by their phases, on whichever thread
//! ran them: a line a second tells the passes that looked, the slots they
//! looked at, and the milliseconds a frame of choosing those slots, of the
//! looks, of noting what they found, of joining it by copy, and of the
//! passes whole; and, a pass looking by events, the slots the memory
//! table's moves named and, with their check, the changes found that no
//! event named, the first 32 said.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Instant;

/// The counts a pass's phases go to: the passes that looked, the slots
/// they looked at and the nanoseconds of each phase and of the passes
/// whole, by the places below.
type Counts = [AtomicU64; 7];

/// What the passes took since the line last spoke.
static COUNTS: Counts = [const { AtomicU64::new(0) }; 7];

/// The place in [`Counts`] of the passes that looked.
const PASSES: usize = 0;

/// The place in [`Counts`] of the slots looked at.
const SLOTS: usize = 1;

/// The place in [`Counts`] of the nanoseconds choosing the slots to look
/// at.
const CHOOSING: usize = 2;

/// The place in [`Counts`] of the nanoseconds of the looks.
const LOOKING: usize = 3;

/// The place in [`Counts`] of the nanoseconds noting what they found.
const NOTING: usize = 4;

/// The place in [`Counts`] of the nanoseconds joining it by copy.
const JOINING: usize = 5;

/// The place in [`Counts`] of the nanoseconds of the passes whole.
const WHOLE: usize = 6;

/// Whether the line was given to the meter.
static SPEAKING: AtomicBool = AtomicBool::new(false);

/// Since the line last spoke: the slots the memory table's moves named,
/// and the changes the check of the events found that no event named.
static EVENTS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// The changes found that no event named, said so far.
static UNHEARD_SAID: AtomicU64 = AtomicU64::new(0);

/// The most such changes said.
const UNHEARD_SAID_MOST: u64 = 32;

/// The slots the memory table's moves named and the changes no event
/// named, counted since the line last spoke.
#[cfg(test)]
pub(crate) fn events_counted() -> [u64; 2] {
    EVENTS.each_ref().map(|count| count.load(Ordering::Relaxed))
}

/// Counts the `slots` the memory table's moves named for a pass.
pub(super) fn named(slots: usize) {
    EVENTS[0].fetch_add(u64::try_from(slots).unwrap_or(u64::MAX), Ordering::Relaxed);
}

/// Counts slot `slot`, which the check of the events found changed though
/// no event named it; the first 32 said.
pub(super) fn unheard(slot: u32) {
    EVENTS[1].fetch_add(1, Ordering::Relaxed);
    if UNHEARD_SAID.fetch_add(1, Ordering::Relaxed) < UNHEARD_SAID_MOST {
        tracing::warn!(target: "d3d12", slot, "the check of the buffer pass's events found a slot changed that no event named (the first 32 are said)");
    }
}

/// A pass's phases timed as it goes, each ended where the next begins.
#[derive(Debug)]
pub(super) struct Phases {
    /// Where its times go.
    counts: &'static Counts,
    /// When the pass began.
    began: Instant,
    /// When the phase going on began.
    at: Instant,
}

impl Phases {
    /// Begins timing a pass and its first phase for the line, given to
    /// the meter at the first pass.
    pub(super) fn begin() -> Self {
        if !SPEAKING.swap(true, Ordering::Relaxed) {
            crate::output::meter::add_speaker(speak);
        }
        Self::counted_in(&COUNTS)
    }

    /// Begins timing a pass and its first phase, its times going to
    /// `counts`.
    fn counted_in(counts: &'static Counts) -> Self {
        let now = Instant::now();
        Self {
            counts,
            began: now,
            at: now,
        }
    }

    /// Ends the phase at `place` of its counts, the next beginning.
    fn end(&mut self, place: usize) {
        let now = Instant::now();
        self.counts[place].fetch_add(nanos(now.duration_since(self.at)), Ordering::Relaxed);
        self.at = now;
    }

    /// Ends choosing the `slots` slots to look at.
    pub(super) fn chosen(&mut self, slots: usize) {
        self.counts[SLOTS].fetch_add(u64::try_from(slots).unwrap_or(u64::MAX), Ordering::Relaxed);
        self.end(CHOOSING);
    }

    /// Ends the looks.
    pub(super) fn looked(&mut self) {
        self.end(LOOKING);
    }

    /// Ends noting what they found.
    pub(super) fn noted(&mut self) {
        self.end(NOTING);
    }

    /// Ends joining it by copy, and the pass, counted.
    pub(super) fn joined(mut self) {
        self.end(JOINING);
        self.counts[WHOLE].fetch_add(nanos(self.began.elapsed()), Ordering::Relaxed);
        self.counts[PASSES].fetch_add(1, Ordering::Relaxed);
    }
}

/// What the passes took since the line last spoke or a bench last asked,
/// by the places of [`Counts`], taken.
#[cfg(test)]
pub(crate) fn taken() -> [u64; 7] {
    COUNTS
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed))
}

/// The nanoseconds of `span`.
fn nanos(span: std::time::Duration) -> u64 {
    u64::try_from(span.as_nanos()).unwrap_or(u64::MAX)
}

/// The line each meter second while passes look, a frame of `frames`:
/// the passes that looked, the slots they looked at a frame, and the
/// milliseconds a frame choosing them, looking, noting what they found,
/// joining it by copy, and of the passes whole; the slots the moves named
/// a frame, the changes no event named and the moves of the memory table's
/// answers over all memory in the second; the whole, the slots and the
/// moves over all memory handed to Ravana's panels too while one shows.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's counts and nanoseconds are far below 2^52"
)]
fn speak(frames: u64, _long: bool) {
    let frames = frames.max(1) as f64;
    let [passes, slots, choosing, looking, noting, joining, whole] = COUNTS
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed));
    let [named, unheard] = EVENTS
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed));
    let everywhere = crate::memory::table::moves_everywhere();
    crate::output::overlay::passes_second(
        whole as f64 / 1e6 / frames,
        slots as f64 / frames,
        everywhere as f64,
    );
    if passes == 0 {
        return;
    }
    let ms = |nanos: u64| format!("{:.2}", nanos as f64 / 1e6 / frames);
    tracing::info!(target: "d3d12", passes, slots = format_args!("{:.0}", slots as f64 / frames), choose_ms = %ms(choosing), look_ms = %ms(looking), note_ms = %ms(noting), join_ms = %ms(joining), pass_ms = %ms(whole), named = format_args!("{:.0}", named as f64 / frames), unheard, moves_everywhere = everywhere, "the heap buffer passes a frame, on whichever thread ran them: the passes that looked, the slots they looked at, the milliseconds choosing them, looking, noting what they found and joining it by copy, and the passes whole; the slots the memory table's moves named a frame, the changes in the last second the check of the events found that no event named (RAVANA_PASS_EVENTS), and the moves of the memory table's answers over all memory in the last second, after each of which a pass by events looks at a sixteenth in turn");
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::{Counts, Phases};

    /// A pass timed through its phases counts once, with the slots it
    /// chose, its phases' times together within the pass's whole.
    #[test]
    fn passes_are_timed_by_their_phases() {
        static COUNTED: Counts = [const { AtomicU64::new(0) }; 7];
        let mut phases = Phases::counted_in(&COUNTED);
        phases.chosen(42);
        phases.looked();
        phases.noted();
        phases.joined();
        let [passes, slots, choosing, looking, noting, joining, whole] = COUNTED
            .each_ref()
            .map(|count| count.load(Ordering::Relaxed));
        assert_eq!((passes, slots), (1, 42));
        assert!(choosing + looking + noting + joining <= whole);
    }
}
