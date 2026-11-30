//! Timings for the periodic log lines: a histogram of microseconds that
//! threads add to without locks, read and cleared at each line.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

/// Buckets of one microsecond each, from zero.
const LINEAR: usize = 64;

/// Buckets doubling from [`LINEAR`] microseconds on.
const DOUBLING: usize = 26;

/// How many times fell in each bucket.
#[derive(Debug)]
pub struct Histogram {
    /// The counts.
    buckets: [AtomicU64; LINEAR + DOUBLING],
    /// The largest time seen.
    largest: AtomicU64,
    /// The sum of the times.
    total: AtomicU64,
}

/// What a histogram held: how many times, their sum, and the median, 99th
/// percentile and largest, in microseconds.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Summary {
    /// How many times.
    pub count: u64,
    /// Their sum.
    pub total: u64,
    /// The median.
    pub p50: u64,
    /// The 99th percentile.
    pub p99: u64,
    /// The largest.
    pub largest: u64,
}

impl Default for Histogram {
    /// An empty histogram.
    fn default() -> Self {
        Self::new()
    }
}

impl Histogram {
    /// An empty histogram.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            buckets: [const { AtomicU64::new(0) }; LINEAR + DOUBLING],
            largest: AtomicU64::new(0),
            total: AtomicU64::new(0),
        }
    }

    /// The bucket of `micros`.
    fn bucket(micros: u64) -> usize {
        match usize::try_from(micros) {
            Ok(small) if small < LINEAR => small,
            _ => {
                let doublings = (micros / LINEAR as u64).ilog2() as usize;
                (LINEAR + doublings).min(LINEAR + DOUBLING - 1)
            }
        }
    }

    /// The smallest time in bucket `index`.
    fn floor(index: usize) -> u64 {
        if index < LINEAR {
            index as u64
        } else {
            (LINEAR as u64) << (index - LINEAR)
        }
    }

    /// Adds a time of `micros`.
    pub fn add(&self, micros: u64) {
        if let Some(count) = self.buckets.get(Self::bucket(micros)) {
            count.fetch_add(1, Ordering::Relaxed);
        }
        self.largest.fetch_max(micros, Ordering::Relaxed);
        self.total.fetch_add(micros, Ordering::Relaxed);
    }

    /// Adds the time since `started`.
    pub fn since(&self, started: Instant) {
        self.add(u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX));
    }

    /// What it held, emptying it.
    #[must_use]
    pub fn take(&self) -> Summary {
        let counts: Vec<u64> = self
            .buckets
            .iter()
            .map(|count| count.swap(0, Ordering::Relaxed))
            .collect();
        let count: u64 = counts.iter().sum();
        let rank = |fraction: u64| {
            let wanted = (count * fraction).div_ceil(100).max(1);
            let mut seen = 0;
            counts
                .iter()
                .position(|&in_bucket| {
                    seen += in_bucket;
                    seen >= wanted
                })
                .map_or(0, Self::floor)
        };
        Summary {
            count,
            total: self.total.swap(0, Ordering::Relaxed),
            p50: rank(50),
            p99: rank(99),
            largest: self.largest.swap(0, Ordering::Relaxed),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Histogram;

    /// Medians and percentiles land in the right buckets; taking empties
    /// it.
    #[test]
    fn summaries() {
        let histogram = Histogram::new();
        for micros in 1..=100 {
            histogram.add(micros);
        }
        histogram.add(5000);
        let summary = histogram.take();
        assert_eq!(summary.count, 101);
        assert_eq!(summary.p50, 51);
        assert_eq!(summary.p99, 64);
        assert_eq!(summary.largest, 5000);
        assert_eq!(summary.total, 5050 + 5000);
        assert_eq!(histogram.take().count, 0);
    }
}
