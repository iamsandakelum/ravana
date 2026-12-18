//! The copies an announcement cut, marked taken once their bytes are in
//! their upload memory with no lock taken (`RAVANA_FEED_MARKS`, on unless
//! 0): a bit a copy, by its number around a ring of 65,536, cleared as the
//! copy is cut under the feed's lock and set by the announcing thread. A
//! copy is cut onto the ring only while fewer than that many wait before
//! it, so no two copies waiting share a bit; past that, and with the
//! switch at 0, its mark goes under the lock as before. A send waiting
//! for marks counts itself in before it looks, and a thread that marks
//! looks after it marks: one that finds a send counted in takes and lets
//! go the feed's lock before it wakes it, so the send either sees the
//! mark or sleeps before the wake.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

/// The words of the ring.
const WORDS: usize = 1024;

/// The copies the ring tells apart.
const BITS: u64 = 64 * WORDS as u64;

/// The ring of marks and the sends waiting for them.
#[derive(Debug)]
pub(super) struct Marks {
    /// A bit a copy, by its number modulo [`BITS`].
    bits: [AtomicU64; WORDS],
    /// The sends counted in, looking at marks or waiting for them.
    looking: AtomicU32,
}

/// The word and the bit of copy `number`.
fn place(number: u64) -> (usize, u64) {
    let at = number % BITS;
    (usize::try_from(at / 64).unwrap_or(0), 1 << (at % 64))
}

impl Marks {
    /// No mark set, no send counted in.
    pub(super) const fn new() -> Self {
        Self {
            bits: [const { AtomicU64::new(0) }; WORDS],
            looking: AtomicU32::new(0),
        }
    }

    /// Whether copy `next`, cut while copy `front` is the first waiting,
    /// may take its bit: fewer than [`BITS`] wait before it.
    pub(super) const fn room(next: u64, front: u64) -> bool {
        next.saturating_sub(front) < BITS
    }

    /// Clears the bit of copy `number`, cut onto the ring under the feed's
    /// lock.
    pub(super) fn cleared(&self, number: u64) {
        let (word, bit) = place(number);
        if let Some(word) = self.bits.get(word) {
            word.fetch_and(!bit, Ordering::SeqCst);
        }
    }

    /// Sets the bit of copy `number`, whose bytes are taken.
    pub(super) fn set(&self, number: u64) {
        let (word, bit) = place(number);
        if let Some(word) = self.bits.get(word) {
            word.fetch_or(bit, Ordering::SeqCst);
        }
    }

    /// Whether the bit of copy `number` is set.
    pub(super) fn is_set(&self, number: u64) -> bool {
        let (word, bit) = place(number);
        self.bits
            .get(word)
            .is_some_and(|word| word.load(Ordering::SeqCst) & bit != 0)
    }

    /// Counts a send in, before it looks at the marks under the feed's
    /// lock.
    pub(super) fn look(&self) {
        self.looking.fetch_add(1, Ordering::SeqCst);
    }

    /// Counts a send out, done looking or waking.
    pub(super) fn looked(&self) {
        self.looking.fetch_sub(1, Ordering::SeqCst);
    }

    /// Whether a send is counted in, asked after marks are set.
    pub(super) fn watched(&self) -> bool {
        self.looking.load(Ordering::SeqCst) > 0
    }
}

#[cfg(test)]
mod tests {
    use super::{BITS, Marks};

    /// A copy's bit is set and cleared alone, the ring wrapping at its
    /// size, and a copy takes a bit only while fewer than the ring's size
    /// wait before it.
    #[test]
    fn bits_go_by_number_around_the_ring() {
        let marks = Marks::new();
        marks.set(5);
        assert!(marks.is_set(5) && !marks.is_set(4) && !marks.is_set(6));
        assert!(marks.is_set(5 + BITS));
        marks.cleared(5 + BITS);
        assert!(!marks.is_set(5));
        marks.set(BITS - 1);
        assert!(marks.is_set(BITS - 1) && !marks.is_set(0));
        assert!(Marks::room(10, 10) && Marks::room(BITS - 1, 0));
        assert!(!Marks::room(BITS, 0) && !Marks::room(BITS + 7, 7));
        marks.look();
        assert!(marks.watched());
        marks.looked();
        assert!(!marks.watched());
    }
}
