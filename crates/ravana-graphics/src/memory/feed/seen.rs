//! The fed heap's use, counted for the ledger while allocations are
//! counted (`RAVANA_CARD_LEDGER=1`): the heap's 64 KiB tiles the title
//! stated written since the start, those holding a byte other than zero
//! at the first fill, those only the card writes as the title last told
//! them, and all of these together, so the ledger tells how much of the
//! heap's one card buffer is ever used. Nothing here changes what is fed.

use std::sync::{Mutex, PoisonError};

/// The bytes of a tile counted.
const TILE: usize = 64 << 10;

/// The bytes of a tile counted, as the ledger adds them.
const TILE_BYTES: u64 = 64 << 10;

/// The heap's tiles seen, a bit each, from the heap's first byte.
#[derive(Debug)]
struct Seen {
    /// The heap's first byte.
    start: usize,
    /// The heap's bytes.
    length: usize,
    /// The tiles the title stated written.
    stated: Vec<u64>,
    /// The tiles holding a byte other than zero at the first fill.
    filled: Vec<u64>,
    /// The tiles only the card writes.
    cards: Vec<u64>,
}

/// The tiles seen, once the heap is filled while allocations are counted.
static SEEN: Mutex<Option<Seen>> = Mutex::new(None);

/// The words of a set of the tiles of `length` bytes.
const fn words(length: usize) -> usize {
    length.div_ceil(TILE).div_ceil(64)
}

/// Marks in `set`, of a heap from `start` of `length` bytes, the tiles
/// `[from, to)` reaches.
fn mark(set: &mut [u64], (start, length): (usize, usize), (from, to): (usize, usize)) {
    let (low, high) = (from.max(start), to.min(start.saturating_add(length)));
    if low >= high {
        return;
    }
    for tile in (low - start) / TILE..=(high - 1 - start) / TILE {
        if let Some(word) = set.get_mut(tile / 64) {
            *word |= 1 << (tile % 64);
        }
    }
}

/// The heap `[start, start + length)` was filled: its tiles holding a byte
/// other than zero are counted, read from title memory, where each site
/// is told.
pub(super) fn filled(start: usize, length: usize) {
    if !crate::memory::ledger::on() {
        return;
    }
    let mut filled = vec![0_u64; words(length)];
    let mut bytes = vec![0_u8; TILE];
    for (tile, at) in (start..start.saturating_add(length))
        .step_by(TILE)
        .enumerate()
    {
        let take = TILE.min(start + length - at);
        let Some(read) = bytes.get_mut(..take) else {
            continue;
        };
        let held = !crate::memory::copy::read_whole(at, read) || read.iter().any(|&byte| byte != 0);
        if held && let Some(word) = filled.get_mut(tile / 64) {
            *word |= 1 << (tile % 64);
        }
    }
    *SEEN.lock().unwrap_or_else(PoisonError::into_inner) = Some(Seen {
        start,
        length,
        stated: vec![0; words(length)],
        filled,
        cards: vec![0; words(length)],
    });
}

/// The title stated `[from, to)` written.
pub(super) fn stated(from: usize, to: usize) {
    if let Some(seen) = SEEN.lock().unwrap_or_else(PoisonError::into_inner).as_mut() {
        let heap = (seen.start, seen.length);
        mark(&mut seen.stated, heap, (from, to));
    }
}

/// The ranges only the card writes are now `ranges`.
pub(super) fn cards_own(ranges: &[(usize, usize)]) {
    if let Some(seen) = SEEN.lock().unwrap_or_else(PoisonError::into_inner).as_mut() {
        let heap = (seen.start, seen.length);
        seen.cards.fill(0);
        for &range in ranges {
            mark(&mut seen.cards, heap, range);
        }
    }
}

/// The fed heap's use for the ledger: its bytes and the bytes of its tiles
/// the title stated written, those holding a byte other than zero at the
/// first fill, those only the card writes, and all of them together; none
/// before it was filled while allocations were counted.
pub(super) fn used() -> Option<[u64; 5]> {
    let held = SEEN.lock().unwrap_or_else(PoisonError::into_inner);
    let seen = held.as_ref()?;
    let bytes = |set: &[u64]| -> u64 {
        set.iter()
            .map(|word| u64::from(word.count_ones()))
            .sum::<u64>()
            * TILE_BYTES
    };
    let any: Vec<u64> = seen
        .stated
        .iter()
        .zip(&seen.filled)
        .zip(&seen.cards)
        .map(|((stated, filled), cards)| stated | filled | cards)
        .collect();
    Some([
        u64::try_from(seen.length).unwrap_or(u64::MAX),
        bytes(&seen.stated),
        bytes(&seen.filled),
        bytes(&seen.cards),
        bytes(&any),
    ])
}

#[cfg(test)]
mod tests {
    use super::{TILE, mark, words};

    /// A range marks every tile it reaches inside the heap and none
    /// outside it.
    #[test]
    fn a_range_marks_the_tiles_it_reaches() {
        let heap = (0x1000_0000, 3 * TILE + 100);
        let mut set = vec![0_u64; words(heap.1)];
        assert_eq!(set.len(), 1);
        mark(&mut set, heap, (heap.0 + TILE - 1, heap.0 + TILE + 1));
        assert_eq!(set[0], 0b11);
        mark(&mut set, heap, (heap.0 + 3 * TILE, heap.0 + 10 * TILE));
        assert_eq!(set[0], 0b1011);
        mark(&mut set, heap, (0, heap.0));
        assert_eq!(set[0], 0b1011);
    }
}
