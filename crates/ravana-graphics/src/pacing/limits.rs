//! How far the title's frames run behind its frame interval, as a scale of
//! its per-frame limits on texture streaming (`RAVANA_LEVEL_PACE`). The
//! title lets a frame's mip jobs take so many fresh loads and entries,
//! limits made for frames at its interval: a frame twice as long gets no
//! more, so a PC running at half the frame rate streams levels at half the
//! rate and textures stay blurred longer. Each frame begun is measured
//! against the interval: once two frames in a row ran past it, the scale is
//! the last one's length over the interval, to the nearest quarter, from
//! one to four times the title's limits. A frame at the interval, a gap of
//! a quarter of a second or more, a change of the interval, the PC short of
//! memory or the card's use past the kept textures' target bring the
//! title's own limits back. Nothing is scaled until the runtime's check
//! stands in front of the title's and [`start`] is called.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

/// The title's own limits, in quarters.
pub const OWN: u32 = 4;

/// The most quarters: four times the title's limits.
pub const MOST: u32 = 16;

/// A gap between two frames that counts as a pause, not a slow frame.
const PAUSE_GAP: Duration = Duration::from_millis(250);

/// The scale now, in quarters: 0 until [`start`].
static QUARTERS: AtomicU32 = AtomicU32::new(0);

/// The last frame begun, once one was.
static LAST: Mutex<Option<Frame>> = Mutex::new(None);

/// A frame begun.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Frame {
    /// When it began.
    at: Instant,
    /// The interval frames took then.
    interval: Duration,
    /// Whether it began past the interval after the frame before.
    slow: bool,
}

/// Starts the scale: the runtime's check stands in front of the title's.
pub fn start() {
    QUARTERS.store(OWN, Ordering::Relaxed);
}

/// Takes in a frame begun at `at` while frames take `interval`.
pub(crate) fn frame(at: Instant, interval: Duration) {
    if QUARTERS.load(Ordering::Relaxed) == 0 {
        return;
    }
    let pressed = pressed();
    let mut last = LAST.lock().unwrap_or_else(PoisonError::into_inner);
    let (now, quarters) = next(*last, at, interval, pressed);
    *last = Some(now);
    drop(last);
    QUARTERS.store(quarters, Ordering::Relaxed);
}

/// Whether memory is pressed: the PC short of it, or the card's use past
/// the kept textures' target, at the last sweep.
fn pressed() -> bool {
    crate::resource::room::short() || crate::resource::room::past_target()
}

/// The scale of the title's limits in quarters, while it stands above the
/// title's own and memory is not pressed.
pub fn quarters() -> Option<u32> {
    let quarters = QUARTERS.load(Ordering::Relaxed);
    (quarters > OWN && !pressed()).then_some(quarters)
}

/// The frame begun at `at` at `interval` after `last`, and the scale after
/// it, in quarters: the title's own for the first frame, under pressure,
/// with no interval or another than `last`'s, after a pause, or for a frame
/// no longer than the interval to the nearest quarter; else the frame's
/// length over the interval to the nearest quarter, at most [`MOST`], when
/// `last` was slow too, and the title's own otherwise.
fn next(last: Option<Frame>, at: Instant, interval: Duration, pressed: bool) -> (Frame, u32) {
    let mut now = Frame {
        at,
        interval,
        slow: false,
    };
    let Some(last) = last else {
        return (now, OWN);
    };
    let gap = at.saturating_duration_since(last.at);
    if pressed || interval.is_zero() || interval != last.interval || gap >= PAUSE_GAP {
        return (now, OWN);
    }
    let step = interval.as_nanos();
    let quarters = ((gap.as_nanos() * 4 + step / 2) / step).min(u128::from(MOST));
    let quarters = u32::try_from(quarters).unwrap_or(MOST);
    if quarters <= OWN {
        return (now, OWN);
    }
    now.slow = true;
    (now, if last.slow { quarters } else { OWN })
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::{Frame, OWN, next};

    /// The scales after a first frame and frames `gaps` µs apart at an
    /// interval of `interval` µs, memory not pressed.
    fn series(interval: u64, gaps: &[u64]) -> Vec<u32> {
        let interval = Duration::from_micros(interval);
        let mut at = Instant::now();
        let (first, quarters) = next(None, at, interval, false);
        assert_eq!(quarters, OWN);
        let mut last = Some(first);
        gaps.iter()
            .map(|&gap| {
                at += Duration::from_micros(gap);
                let (now, quarters) = next(last, at, interval, false);
                last = Some(now);
                quarters
            })
            .collect()
    }

    /// Frames at the interval, a little off it either way, or with no
    /// interval keep the title's limits.
    #[test]
    fn frames_at_the_interval_keep_the_titles_limits() {
        for interval in [33_333, 25_000, 16_667] {
            assert_eq!(
                series(
                    interval,
                    &[
                        interval,
                        interval,
                        interval + 500,
                        interval + 500,
                        interval - 500
                    ]
                ),
                [OWN; 5]
            );
        }
        assert_eq!(series(0, &[50_000; 3]), [OWN; 3]);
    }

    /// The second slow frame in a row scales the limits by its length over
    /// the interval to the nearest quarter, four times at most, until a
    /// frame at the interval or a pause of a quarter of a second.
    #[test]
    fn two_slow_frames_scale_the_limits_until_a_fast_frame_or_a_pause() {
        assert_eq!(
            series(
                16_667,
                &[50_000, 16_667, 50_000, 50_000, 62_500, 100_000, 16_667]
            ),
            [4, 4, 4, 12, 15, 16, 4]
        );
        assert_eq!(
            series(
                16_667,
                &[249_999, 249_999, 250_000, 50_000, 500_000, 50_000, 50_000]
            ),
            [4, 16, 4, 4, 4, 4, 12]
        );
        assert_eq!(series(25_000, &[50_000; 2]), [4, 8]);
        assert_eq!(series(33_333, &[50_000; 2]), [4, 6]);
        assert_eq!(series(33_333, &[58_824; 3]), [4, 7, 7]);
    }

    /// Pressed memory and a change of the interval end a run of slow frames.
    #[test]
    fn pressure_and_a_new_interval_end_a_slow_run() {
        let mut last: Option<Frame> = None;
        let mut at = Instant::now();
        let mut step = |interval_ms: u64, pressed: bool| {
            at += Duration::from_millis(50);
            let (now, quarters) = next(last, at, Duration::from_millis(interval_ms), pressed);
            last = Some(now);
            quarters
        };
        assert_eq!(step(25, false), 4);
        assert_eq!(step(25, false), 4);
        assert_eq!(step(25, false), 8);
        assert_eq!(step(25, true), 4);
        assert_eq!(step(25, false), 4);
        assert_eq!(step(25, false), 8);
        assert_eq!(step(20, false), 4);
        assert_eq!(step(20, false), 4);
        assert_eq!(step(20, false), 10);
    }
}
