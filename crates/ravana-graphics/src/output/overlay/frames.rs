//! The frame times the status panel shows, from the presents' intervals:
//! the rate and the mean frame time over the last second, the last frames
//! one by one for the graph, and over the last minute the slowest
//! hundredth and thousandth of the frames, each as the mean of those
//! frames' times, and the longest frame.

use std::collections::VecDeque;

/// The frames the graph holds.
pub(super) const GRAPH: usize = 120;

/// The microseconds the rate and the mean frame time are taken over.
const SECOND_US: u64 = 1_000_000;

/// The microseconds the lows and the longest frame are taken over.
const MINUTE_US: u64 = 60_000_000;

/// The frames there must be before the lows are given.
const LOWS_LEAST: usize = 100;

/// The frames of the last minute and the last ones for the graph.
#[derive(Debug, Default)]
pub(super) struct Frames {
    /// The last minute's intervals, in microseconds, oldest first.
    minute: VecDeque<u32>,
    /// Their sum.
    minute_us: u64,
    /// Room for sorting the minute's intervals.
    sorted: Vec<u32>,
}

/// What the frames come to.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct Summary {
    /// Frames a second over the last second, and the mean frame time in
    /// milliseconds; none before a frame.
    pub rate: Option<(f64, f64)>,
    /// The last frames' times in milliseconds, oldest first.
    pub graph: Vec<f64>,
    /// The slowest hundredth's and thousandth's mean frame times and the
    /// longest frame, in milliseconds; none before a hundred frames.
    pub lows: Option<[f64; 3]>,
}

/// Microseconds as milliseconds.
fn ms(us: u64) -> f64 {
    f64::from(u32::try_from(us).unwrap_or(u32::MAX)) / 1_000.0
}

impl Frames {
    /// Takes in `intervals`, in microseconds, oldest first, letting go of
    /// those older than a minute.
    pub(super) fn add(&mut self, intervals: &[u32]) {
        for &interval in intervals {
            self.minute.push_back(interval);
            self.minute_us += u64::from(interval);
        }
        while self.minute.len() > 1
            && self.minute_us - self.minute.front().map_or(0, |&front| u64::from(front))
                >= MINUTE_US
        {
            if let Some(front) = self.minute.pop_front() {
                self.minute_us -= u64::from(front);
            }
        }
    }

    /// Forgets every frame.
    pub(super) fn clear(&mut self) {
        self.minute.clear();
        self.minute_us = 0;
    }

    /// What the frames come to now.
    pub(super) fn summary(&mut self) -> Summary {
        let mut count = 0_u32;
        let mut span = 0_u64;
        for &interval in self.minute.iter().rev() {
            if span >= SECOND_US {
                break;
            }
            count += 1;
            span += u64::from(interval);
        }
        let rate = (count > 0 && span > 0).then(|| {
            let mean = ms(span) / f64::from(count);
            (1_000.0 / mean, mean)
        });
        let skip = self.minute.len().saturating_sub(GRAPH);
        let graph = self
            .minute
            .iter()
            .skip(skip)
            .map(|&interval| ms(u64::from(interval)))
            .collect();
        let lows = (self.minute.len() >= LOWS_LEAST).then(|| self.lows());
        Summary { rate, graph, lows }
    }

    /// The slowest hundredth's and thousandth's mean frame times, each over
    /// at least one frame, and the longest frame, in milliseconds.
    fn lows(&mut self) -> [f64; 3] {
        self.sorted.clear();
        self.sorted.extend(self.minute.iter().copied());
        self.sorted.sort_unstable_by(|a, b| b.cmp(a));
        let count = self.sorted.len();
        let mean_of_slowest = |share: usize| {
            let taken = count.div_ceil(share).max(1);
            let sum: u64 = self.sorted[..taken]
                .iter()
                .map(|&interval| u64::from(interval))
                .sum();
            ms(sum) / f64::from(u32::try_from(taken).unwrap_or(u32::MAX))
        };
        [
            mean_of_slowest(100),
            mean_of_slowest(1_000),
            ms(u64::from(self.sorted[0])),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::{Frames, GRAPH};

    /// Thirty frames a second for a minute and a half, every fiftieth one
    /// four times as long: the rate and mean of the last second, the graph
    /// of the last frames, and over the last minute the slowest hundredth's
    /// and thousandth's means and the longest; nothing before a frame, no
    /// lows before a hundred.
    #[test]
    fn sums_up_frames() {
        let mut frames = Frames::default();
        assert_eq!(frames.summary().rate, None);
        frames.add(&[33_333; 50]);
        let early = frames.summary();
        assert_eq!(early.lows, None);
        let (rate, mean) = early.rate.unwrap();
        assert!((rate - 30.0).abs() < 0.01 && (mean - 33.333).abs() < 0.001);
        frames.clear();
        let intervals: Vec<u32> = (0..2_700)
            .map(|frame| if frame % 50 == 49 { 133_332 } else { 33_333 })
            .collect();
        frames.add(&intervals);
        let summary = frames.summary();
        assert_eq!(summary.graph.len(), GRAPH);
        assert!((summary.graph[GRAPH - 1] - 133.332).abs() < 0.001);
        let [hundredth, thousandth, longest] = summary.lows.unwrap();
        assert!((longest - 133.332).abs() < 0.001);
        assert!((thousandth - 133.332).abs() < 0.001);
        assert!(hundredth > 100.0 && hundredth <= 133.332, "{hundredth}");
        let (rate, _) = summary.rate.unwrap();
        assert!(rate > 25.0 && rate < 30.0, "{rate}");
        assert!(frames.minute_us <= 60_000_000 + 133_332);
    }
}
