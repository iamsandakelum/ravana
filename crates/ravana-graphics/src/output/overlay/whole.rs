//! The figures the extended panel shows, published whole by the lines that
//! count them once a second, while that panel shows, and read whole by the
//! overlay's thread: each set behind a sequence, odd while it is written,
//! so a reader that finds it moved reads again and never takes half of one
//! second and half of the next, and a writer never waits.

use std::sync::atomic::{AtomicU64, Ordering, fence};

/// A set of `N` figures read and written whole.
#[derive(Debug)]
pub(super) struct Whole<const N: usize> {
    /// Odd while a set is being written; 0 before the first.
    sequence: AtomicU64,
    /// The figures, as f64 bits.
    values: [AtomicU64; N],
}

impl<const N: usize> Whole<N> {
    /// A set never written.
    pub(super) const fn new() -> Self {
        Self {
            sequence: AtomicU64::new(0),
            values: [const { AtomicU64::new(0) }; N],
        }
    }

    /// Writes `values` whole.
    pub(super) fn write(&self, values: &[f64; N]) {
        self.sequence.fetch_add(1, Ordering::Relaxed);
        fence(Ordering::Release);
        for (slot, value) in self.values.iter().zip(values) {
            slot.store(value.to_bits(), Ordering::Relaxed);
        }
        self.sequence.fetch_add(1, Ordering::Release);
    }

    /// The last set written whole; none before the first, or when every
    /// one of a few tries found it being written.
    pub(super) fn read(&self) -> Option<[f64; N]> {
        for _ in 0..8 {
            let before = self.sequence.load(Ordering::Acquire);
            if before == 0 {
                return None;
            }
            if before % 2 == 1 {
                std::hint::spin_loop();
                continue;
            }
            let values =
                std::array::from_fn(|at| f64::from_bits(self.values[at].load(Ordering::Relaxed)));
            fence(Ordering::Acquire);
            if self.sequence.load(Ordering::Relaxed) == before {
                return Some(values);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

    use super::Whole;

    /// Nothing reads before a write; a set written reads back whole; sets
    /// written on one thread while another reads are never torn, the
    /// writer going on until the reader has read a thousand of them however
    /// busy the machine, and the reader until it has read one after the
    /// last write, which is that last set.
    #[test]
    fn reads_sets_whole() {
        let whole = Arc::new(Whole::<16>::new());
        assert_eq!(whole.read(), None);
        whole.write(&[2.5; 16]);
        assert_eq!(whole.read(), Some([2.5; 16]));
        let done = Arc::new(AtomicBool::new(false));
        let seen = Arc::new(AtomicU32::new(0));
        let reader = {
            let (whole, done, seen) = (Arc::clone(&whole), Arc::clone(&done), Arc::clone(&seen));
            std::thread::spawn(move || {
                loop {
                    let finished = done.load(Ordering::Acquire);
                    if let Some(values) = whole.read() {
                        assert!(
                            values
                                .iter()
                                .all(|value| value.to_bits() == values[0].to_bits()),
                            "torn"
                        );
                        seen.fetch_add(1, Ordering::Relaxed);
                        if finished {
                            return values[0];
                        }
                    }
                }
            })
        };
        let mut set = 0_u32;
        while set < 100_000 || seen.load(Ordering::Relaxed) < 1_000 {
            whole.write(&[f64::from(set); 16]);
            set += 1;
        }
        done.store(true, Ordering::Release);
        let last = f64::from(set - 1);
        assert_eq!(reader.join().unwrap(), last);
        assert_eq!(whole.read(), Some([last; 16]));
    }
}
