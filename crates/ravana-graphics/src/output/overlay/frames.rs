//! The frame times the panels show, from the presents' intervals: the rate,
//! the mean frame time and the longest frame over the last second, beside
//! the session's lows of play the meter keeps.

use std::collections::VecDeque;

/// The microseconds the figures are taken over.
const SECOND_US: u64 = 1_000_000;

/// The frames of the last second.
#[derive(Debug, Default)]
pub(super) struct Frames {
    /// The last second's intervals, in microseconds, oldest first.
    second: VecDeque<u32>,
    /// Their sum.
    second_us: u64,
}

/// What the frames come to.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Summary {
    /// Frames a second over the last second, and the mean frame time in
    /// milliseconds; none before a frame.
    pub rate: Option<(f64, f64)>,
    /// The last second's longest frame in milliseconds; none before a
    /// frame.
    pub longest: Option<f64>,
    /// The session's 1% and 0.2% lows of play, frames a second; none
    /// before a frame of play.
    pub lows: Option<(f64, f64)>,
}

/// Microseconds as milliseconds.
fn ms(us: u64) -> f64 {
    f64::from(u32::try_from(us).unwrap_or(u32::MAX)) / 1_000.0
}

impl Frames {
    /// Takes in `intervals`, in microseconds, oldest first, letting go of
    /// those older than a second, the newest always kept.
    pub(super) fn add(&mut self, intervals: &[u32]) {
        for &interval in intervals {
            self.second.push_back(interval);
            self.second_us += u64::from(interval);
        }
        while self.second.len() > 1
            && self.second_us - self.second.front().map_or(0, |&front| u64::from(front))
                >= SECOND_US
        {
            if let Some(front) = self.second.pop_front() {
                self.second_us -= u64::from(front);
            }
        }
    }

    /// Forgets every frame.
    pub(super) fn clear(&mut self) {
        self.second.clear();
        self.second_us = 0;
    }

    /// What the frames come to now, with the session's lows of play as
    /// the meter keeps them.
    pub(super) fn summary(&self) -> Summary {
        let count = u32::try_from(self.second.len()).unwrap_or(u32::MAX);
        let rate = (count > 0 && self.second_us > 0).then(|| {
            let mean = ms(self.second_us) / f64::from(count);
            (1_000.0 / mean, mean)
        });
        let longest = self
            .second
            .iter()
            .max()
            .map(|&longest| ms(u64::from(longest)));
        let lows = crate::output::meter::session_lows().map(|told| (told.low_1, told.low_0_2));
        Summary {
            rate,
            longest,
            lows,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Frames;

    /// Thirty frames a second, every fiftieth one four times as long: the
    /// rate, mean and longest frame of the last second; nothing before a
    /// frame and nothing kept once cleared.
    #[test]
    fn sums_up_frames() {
        let mut frames = Frames::default();
        assert_eq!(frames.summary().rate, None);
        assert_eq!(frames.summary().longest, None);
        frames.add(&[33_333; 50]);
        let even = frames.summary();
        let (rate, mean) = even.rate.unwrap();
        assert!((rate - 30.0).abs() < 0.01 && (mean - 33.333).abs() < 0.001);
        assert!((even.longest.unwrap() - 33.333).abs() < 0.001);
        frames.clear();
        let intervals: Vec<u32> = (0..2_700)
            .map(|frame| if frame % 50 == 49 { 133_332 } else { 33_333 })
            .collect();
        frames.add(&intervals);
        let summary = frames.summary();
        assert!((summary.longest.unwrap() - 133.332).abs() < 0.001);
        let (rate, _) = summary.rate.unwrap();
        assert!(rate > 25.0 && rate < 30.0, "{rate}");
        assert!(frames.second_us <= 1_000_000 + 133_332);
        frames.clear();
        assert_eq!(frames.summary().rate, None);
    }
}
