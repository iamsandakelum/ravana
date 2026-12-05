//! Lock-free bits per 64 KiB block of the 128 TiB user address space, for
//! the questions asked on every refresh and every fault without a lock:
//! whether a block is read-only by us, quiet, written beside its guard,
//! being opened or opened, written through another view while opened, or
//! guarded together with other views of its page. Each bitmap is made of
//! 8 KiB pieces covering 4 GiB, made the first time a bit in them is set
//! and never freed.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

/// Bytes of a block, the unit of guards and of the write log.
pub(crate) const BLOCK: usize = 1 << 16;

/// The block number of `address`.
pub(crate) const fn block_of(address: usize) -> u64 {
    (address >> 16) as u64
}

/// The address of block `block`.
pub(crate) fn address_of(block: u64) -> usize {
    usize::try_from(block << 16).unwrap_or(usize::MAX)
}

/// Blocks in the user address space (2^47 bytes).
pub(crate) const BLOCKS: u64 = 1 << 31;

/// Words of one piece.
const PIECE_WORDS: usize = 1024;

/// Blocks of one piece (4 GiB).
const PIECE_BLOCKS: u64 = 65_536;

/// Pieces of one bitmap.
const PIECES: usize = 32_768;

/// One piece of a bitmap.
type Piece = Box<[AtomicU64]>;

/// A bit per block, set and read without a lock.
#[derive(Debug)]
pub(crate) struct Bits {
    /// The pieces, made when a bit in them is first set.
    pieces: [OnceLock<Piece>; PIECES],
}

/// A bitmap with no bit set, for statics.
macro_rules! no_bits {
    () => {
        $crate::quiet::Bits {
            pieces: [const { ::std::sync::OnceLock::new() }; $crate::quiet::PIECES],
        }
    };
}

impl Bits {
    /// The word holding `block`'s bit and the bit's mask, when its piece
    /// exists.
    fn word(&self, block: u64) -> Option<(&AtomicU64, u64)> {
        let piece = self
            .pieces
            .get(usize::try_from(block / PIECE_BLOCKS).ok()?)?;
        let index = usize::try_from(block % PIECE_BLOCKS).ok()?;
        Some((piece.get()?.get(index / 64)?, 1 << (index % 64)))
    }

    /// The word holding `block`'s bit and the bit's mask, its piece made
    /// when missing; `None` outside the address space.
    fn word_made(&self, block: u64) -> Option<(&AtomicU64, u64)> {
        let piece = self
            .pieces
            .get(usize::try_from(block / PIECE_BLOCKS).ok()?)?;
        let index = usize::try_from(block % PIECE_BLOCKS).ok()?;
        let words = piece.get_or_init(new_piece);
        Some((words.get(index / 64)?, 1 << (index % 64)))
    }

    /// Whether `block`'s bit is set.
    pub(crate) fn test(&self, block: u64) -> bool {
        self.word(block)
            .is_some_and(|(word, mask)| word.load(Ordering::SeqCst) & mask != 0)
    }

    /// Sets `block`'s bit; whether it was set already.
    pub(crate) fn set(&self, block: u64) -> bool {
        self.word_made(block)
            .is_some_and(|(word, mask)| word.fetch_or(mask, Ordering::SeqCst) & mask != 0)
    }

    /// Clears `block`'s bit; whether it was set.
    pub(crate) fn clear(&self, block: u64) -> bool {
        self.word(block)
            .is_some_and(|(word, mask)| word.fetch_and(!mask, Ordering::SeqCst) & mask != 0)
    }

    /// The bits of blocks `[64 word, 64 word + 64)`, a bit each: none set
    /// where the piece was never made.
    pub(crate) fn word_of(&self, word: u64) -> u64 {
        self.word(word * 64)
            .map_or(0, |(bits, _)| bits.load(Ordering::SeqCst))
    }

    /// Sets the bits `mask` of blocks `[64 word, 64 word + 64)`, the piece
    /// made when missing.
    pub(crate) fn set_in_word(&self, word: u64, mask: u64) {
        if let Some((bits, _)) = self.word_made(word * 64) {
            bits.fetch_or(mask, Ordering::SeqCst);
        }
    }

    /// Clears the bits `mask` of blocks `[64 word, 64 word + 64)`.
    pub(crate) fn clear_in_word(&self, word: u64, mask: u64) {
        if let Some((bits, _)) = self.word(word * 64) {
            bits.fetch_and(!mask, Ordering::SeqCst);
        }
    }

    /// Whether every bit of blocks `[first, last)` is set: never for an
    /// empty range or one outside the address space.
    pub(crate) fn all_set(&self, first: u64, last: u64) -> bool {
        if first >= last || last > BLOCKS {
            return false;
        }
        let mut block = first;
        while block < last {
            let Some((word, _)) = self.word(block) else {
                return false;
            };
            let (mask, next) = run_mask(block, last);
            if word.load(Ordering::SeqCst) & mask != mask {
                return false;
            }
            block = next;
        }
        true
    }

    /// Whether any bit of blocks `[first, last)` is set.
    pub(crate) fn any_set(&self, first: u64, last: u64) -> bool {
        let mut block = first;
        let last = last.min(BLOCKS);
        while block < last {
            let (mask, next) = run_mask(block, last);
            if self
                .word(block)
                .is_some_and(|(word, _)| word.load(Ordering::SeqCst) & mask != 0)
            {
                return true;
            }
            block = next;
        }
        false
    }

    /// Sets every bit of blocks `[first, last)`.
    pub(crate) fn set_range(&self, first: u64, last: u64) {
        let mut block = first;
        let last = last.min(BLOCKS);
        while block < last {
            let (mask, next) = run_mask(block, last);
            if let Some((word, _)) = self.word_made(block) {
                word.fetch_or(mask, Ordering::SeqCst);
            }
            block = next;
        }
    }

    /// Clears every bit of blocks `[first, last)`.
    pub(crate) fn clear_range(&self, first: u64, last: u64) {
        let mut block = first;
        let last = last.min(BLOCKS);
        while block < last {
            let (mask, next) = run_mask(block, last);
            if let Some((word, _)) = self.word(block) {
                word.fetch_and(!mask, Ordering::SeqCst);
            }
            block = next;
        }
    }
}

/// The mask of the bits from `block` to the end of its word or to `last`,
/// whichever comes first, and the block after them.
fn run_mask(block: u64, last: u64) -> (u64, u64) {
    let word_end = (block | 63) + 1;
    let end = word_end.min(last);
    let low = block % 64;
    let count = end - block;
    let mask = if count == 64 {
        u64::MAX
    } else {
        ((1_u64 << count) - 1) << low
    };
    (mask, end)
}

/// A piece with no bit set.
fn new_piece() -> Piece {
    (0..PIECE_WORDS).map(|_| AtomicU64::new(0)).collect()
}

/// Blocks read-only by us, or about to be.
pub(crate) static READ_ONLY: Bits = no_bits!();

/// Blocks quiet: read-only by us, not written since, with every earlier
/// write in the log, so a query over them is answered from the log alone.
pub(crate) static QUIET: Bits = no_bits!();

/// Blocks whose bytes went in beside their guard since a query took them.
pub(crate) static BESIDE: Bits = no_bits!();

/// Blocks a fault is opening without the guard lock.
pub(crate) static OPENING: Bits = no_bits!();

/// Blocks whose protection such a fault has changed already.
pub(crate) static OPENED: Bits = no_bits!();

/// Blocks another view of whose page is being opened without the lock.
pub(crate) static ALIAS_WRITTEN: Bits = no_bits!();

/// Blocks guarded together with other views of their page.
pub(crate) static SHARED: Bits = no_bits!();

/// Whether blocks `[first, last)` are quiet: every quiet bit set and no
/// beside bit.
pub(crate) fn quiet(first: u64, last: u64) -> bool {
    QUIET.all_set(first, last) && !BESIDE.any_set(first, last)
}

#[cfg(test)]
mod tests {
    use super::{BLOCKS, Bits, PIECE_BLOCKS};

    /// Case 8.9.87: "all set" over ranges crossing word and 4 GiB-piece
    /// lines is true exactly when every bit is set, never for an empty
    /// range or outside the address space; clearing a range clears exactly
    /// it; setting a bit reports whether it was set.
    #[test]
    fn bits_of_ranges() {
        static TESTED: Bits = no_bits!();
        let bits = &TESTED;
        let first = PIECE_BLOCKS - 70;
        let last = PIECE_BLOCKS + 90;
        assert!(!bits.all_set(first, last));
        bits.set_range(first, last);
        assert!(bits.all_set(first, last));
        assert!(!bits.all_set(first - 1, last));
        assert!(!bits.all_set(first, last + 1));
        assert!(!bits.all_set(first, first));
        assert!(!bits.all_set(BLOCKS - 1, BLOCKS + 1));
        bits.clear_range(first + 10, first + 75);
        assert!(bits.test(first + 9) && !bits.test(first + 10));
        assert!(!bits.test(first + 74) && bits.test(first + 75));
        assert!(bits.any_set(first + 10, first + 76));
        assert!(!bits.any_set(first + 10, first + 75));
        assert!(!bits.set(first + 10));
        assert!(bits.set(first + 10));
        assert!(bits.clear(first + 10));
        assert!(!bits.clear(first + 10));
        assert!(!bits.set(BLOCKS));
        assert!(!bits.test(BLOCKS));
    }
}
