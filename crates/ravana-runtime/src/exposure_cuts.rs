//! A diagnostic, `RAVANA_EXPOSURE_CUTS=1`, off by default: each time the
//! game asks its auto exposure to drop its averaged history and take its
//! target at once, the counter `crate::phone` knows rising, a line tells
//! the game's frame, the counter and the largest turn the mouse gave the
//! camera in the frames just before, so steps of the whole scene's
//! brightness can be laid beside fast turns. A line every ten seconds
//! counts the requests, those after a turn of more than
//! [`FAST_DEGREES`] in a frame, and the largest turn.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use ravana_core::switches::{Flag, Rule};

/// Whether the requests are told: `RAVANA_EXPOSURE_CUTS`, only with 1.
static WATCH: Flag = Flag::new("RAVANA_EXPOSURE_CUTS", Rule::OnlyIfOne);

/// The frames whose turns a request is laid beside.
const RECENT: usize = 4;

/// A turn in a frame counted as fast, in degrees.
const FAST_DEGREES: f32 = 10.0;

/// The most request lines a run tells.
const MOST_TOLD: u64 = 300;

/// How often the counts are told.
const EVERY: Duration = Duration::from_secs(10);

/// The counter as last read.
static LAST: AtomicU32 = AtomicU32::new(0);

/// Request lines told.
static TOLD: AtomicU64 = AtomicU64::new(0);

/// What the watch holds between frames.
#[derive(Debug)]
struct Watch {
    /// The largest turn of each recent frame, in degrees, by the frame's
    /// number modulo [`RECENT`], with that number.
    turns: [(u32, f32); RECENT],
    /// Since the last counts: the requests, those after a fast turn and
    /// the largest turn, in degrees.
    counts: (u64, u64, f32),
    /// When the counts were last told.
    told: Option<Instant>,
}

/// The watch.
static STATE: Mutex<Watch> = Mutex::new(Watch {
    turns: [(0, 0.0); RECENT],
    counts: (0, 0, 0.0),
    told: None,
});

/// The size of a turn of `heading` and `pitch` radians, in degrees.
fn degrees(heading: f32, pitch: f32) -> f32 {
    heading.hypot(pitch).to_degrees()
}

/// The largest turn in `turns` of the frames up to [`RECENT`] before
/// `frame`, `frame` among them.
fn recent_turn(turns: &[(u32, f32); RECENT], frame: u32) -> f32 {
    turns
        .iter()
        .filter(|&&(at, _)| usize::try_from(frame.wrapping_sub(at)).is_ok_and(|age| age < RECENT))
        .map(|&(_, turn)| turn)
        .fold(0.0, f32::max)
}

/// Notes the turn `turned`, heading and pitch in radians, the mouse gave a
/// camera in the game's frame `frame`, and tells a request of the auto
/// exposure that came since the last call.
pub(crate) fn frame(frame: Option<u32>, turned: Option<(f32, f32)>) {
    if !WATCH.on() {
        return;
    }
    let Some(frame) = frame else {
        return;
    };
    let mut state = STATE.lock().unwrap_or_else(PoisonError::into_inner);
    let turn = turned.map_or(0.0, |(heading, pitch)| degrees(heading, pitch));
    let place = frame as usize % RECENT;
    let (at, largest) = state.turns[place];
    state.turns[place] = (frame, if at == frame { largest.max(turn) } else { turn });
    state.counts.2 = state.counts.2.max(turn);
    if let Some(count) = crate::phone::exposure_count() {
        let last = LAST.swap(count, Ordering::Relaxed);
        if count > last {
            let recent = recent_turn(&state.turns, frame);
            state.counts.0 += 1;
            state.counts.1 += u64::from(recent > FAST_DEGREES);
            if TOLD.fetch_add(1, Ordering::Relaxed) < MOST_TOLD {
                tracing::info!(target: "host", frame, count, recent_turn_degrees = format_args!("{recent:.1}"), "the auto exposure was asked to take its target at once (RAVANA_EXPOSURE_CUTS)");
            }
        }
    }
    let now = Instant::now();
    if state
        .told
        .is_none_or(|told| now.duration_since(told) >= EVERY)
    {
        let (requests, fast, largest) = state.counts;
        if state.told.is_some() {
            tracing::info!(target: "host", requests, after_fast_turns = fast, largest_turn_degrees = format_args!("{largest:.1}"), fast_degrees = FAST_DEGREES, "the auto exposure's requests to take its target at once in ten seconds (RAVANA_EXPOSURE_CUTS)");
        }
        state.counts = (0, 0, 0.0);
        state.told = Some(now);
    }
}

#[cfg(test)]
mod tests {
    use super::{RECENT, degrees, recent_turn};

    /// A turn's size is the length of its heading and pitch, in degrees.
    #[test]
    fn measures_a_turn_in_degrees() {
        assert!((degrees(std::f32::consts::FRAC_PI_2, 0.0) - 90.0).abs() < 1e-3);
        assert!((degrees(0.3, 0.4) - 0.5_f32.to_degrees()).abs() < 1e-3);
    }

    /// The recent turn is the largest of the frames up to four before,
    /// older frames left out.
    #[test]
    fn takes_the_largest_recent_turn() {
        let turns: [(u32, f32); RECENT] = [(100, 2.0), (101, 30.0), (98, 50.0), (103, 5.0)];
        assert!((recent_turn(&turns, 103) - 30.0).abs() < f32::EPSILON);
        assert!((recent_turn(&turns, 101) - 50.0).abs() < f32::EPSILON);
        assert!((recent_turn(&turns, 110) - 0.0).abs() < f32::EPSILON);
    }
}
