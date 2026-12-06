//! The presents' moments while a panel of frame times shows: each present
//! stores its moment, in microseconds from the overlay's start, into a
//! ring of fixed size with one atomic step to claim a slot and one to fill
//! it, on the presenting thread; the overlay's thread reads the moments as
//! intervals, oldest first, a few times a second.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

/// Slots in the ring: some 8 seconds of presents at 240 a second, far
/// more than pass between two readings.
const SLOTS: usize = 2048;

/// A ring of presents' moments.
#[derive(Debug)]
pub(super) struct Ring {
    /// The moments, in microseconds from the overlay's start, 0 where none
    /// was stored.
    stamps: [AtomicU64; SLOTS],
    /// Presents stored so far.
    next: AtomicUsize,
}

impl Ring {
    /// An empty ring.
    pub(super) const fn new() -> Self {
        Self {
            stamps: [const { AtomicU64::new(0) }; SLOTS],
            next: AtomicUsize::new(0),
        }
    }

    /// Stores a present's moment `stamp`, in microseconds, at least 1.
    pub(super) fn note(&self, stamp: u64) {
        let at = self.next.fetch_add(1, Ordering::Relaxed);
        self.stamps[at % SLOTS].store(stamp.max(1), Ordering::Release);
    }

    /// The presents stored so far.
    pub(super) fn stored(&self) -> usize {
        self.next.load(Ordering::Acquire)
    }
}

/// A reader of a ring: the next present it reads and the last moment it
/// read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Reading {
    /// The next present to read.
    next: usize,
    /// The last moment read, 0 before the first.
    last: u64,
}

impl Reading {
    /// A reader of `ring` from the next present on.
    pub(super) fn from_now(ring: &Ring) -> Self {
        Self {
            next: ring.stored(),
            last: 0,
        }
    }

    /// Adds to `intervals` the microseconds between the presents of `ring`
    /// stored since the last reading, oldest first. A slot not filled yet,
    /// whose moment is older than the last read, ends the reading, to be
    /// read the next time; a reader left a whole ring behind starts again
    /// from the newest.
    pub(super) fn read(&mut self, ring: &Ring, intervals: &mut Vec<u32>) {
        let end = ring.stored();
        if end.wrapping_sub(self.next) > SLOTS {
            self.next = end - SLOTS / 2;
            self.last = 0;
        }
        while self.next != end {
            let stamp = ring.stamps[self.next % SLOTS].load(Ordering::Acquire);
            if stamp == 0 || stamp < self.last {
                break;
            }
            if self.last != 0 {
                intervals.push(u32::try_from(stamp - self.last).unwrap_or(u32::MAX));
            }
            self.last = stamp;
            self.next = self.next.wrapping_add(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Reading, Ring, SLOTS};

    /// Presents read as the intervals between them, oldest first, each
    /// once; a slot not filled yet waits for the next reading; a reader a
    /// whole ring behind starts again from the newest.
    #[test]
    fn reads_intervals_once() {
        let ring = Box::new(Ring::new());
        let mut reading = Reading::from_now(&ring);
        let mut intervals = Vec::new();
        reading.read(&ring, &mut intervals);
        assert_eq!(intervals, Vec::<u32>::new());
        for stamp in [1_000, 34_333, 67_666, 117_666] {
            ring.note(stamp);
        }
        reading.read(&ring, &mut intervals);
        assert_eq!(intervals, [33_333, 33_333, 50_000]);
        reading.read(&ring, &mut intervals);
        assert_eq!(intervals.len(), 3);
        let claimed = ring.next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        reading.read(&ring, &mut intervals);
        assert_eq!(intervals.len(), 3, "a claimed slot not filled waits");
        ring.stamps[claimed % SLOTS].store(150_999, std::sync::atomic::Ordering::Release);
        reading.read(&ring, &mut intervals);
        assert_eq!(intervals[3], 33_333);
        for stamp in 0..u64::try_from(SLOTS * 2).unwrap() {
            ring.note(200_000 + stamp * 10);
        }
        intervals.clear();
        reading.read(&ring, &mut intervals);
        assert_eq!(intervals.len(), SLOTS / 2 - 1);
        assert!(intervals.iter().all(|&interval| interval == 10));
    }
}
