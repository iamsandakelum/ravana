//! A key's place in one of the game's indexes, in the place of its
//! `find(index, key, found) -> bool`. An index with no entries is a run of
//! numbers: a key below its length is its own place, and a run of one
//! also finds its item's key, at place 0. Otherwise its entries are a
//! table of open addressing, a power of two of pairs of a key and its
//! place, probed from the pair the key's low bits name, one pair on at a
//! time, until the key or an empty pair, whose key is all ones; a key of
//! all ones is never found. The place found is written to `found`, and
//! nothing is written for a key not found.

use super::{half_word, pointer, put_word, word};

/// Where an index counts its table's pairs, a power of two.
const CAPACITY_AT: usize = 0x18;

/// Where an index counts its entries; none makes it a run of numbers.
const ENTRIES_AT: usize = 0x1C;

/// Where an index keeps the address of its table's pairs.
const PAIRS_AT: usize = 0x20;

/// Where an index keeps the address of its item, whose key a run of one
/// finds.
const ITEM_AT: usize = 0x28;

/// Where an index keeps its run's length, a half-word.
const RUN_AT: usize = 0x6C;

/// Where an item keeps its key.
const ITEM_KEY_AT: usize = 0x1C;

/// The bytes of a pair: its key, then its place.
const PAIR_BYTES: usize = 8;

/// Where a pair keeps its place.
const PLACE_AT: usize = 4;

/// The key of an empty pair, which is never found.
const EMPTY: u32 = u32::MAX;

/// In the place of the game's `find(index, key, found)`: 1 with the key's
/// place written to `found`, else 0 with nothing written. The whole of
/// `eax` is given, though the game's callers read its low byte.
///
/// # Safety
///
/// As the game's: `index` is an index of the game's, whose table, where
/// it has entries, holds an empty pair, and `found` four bytes it may
/// write.
pub(super) unsafe extern "system" fn find(index: usize, key: u32, found: usize) -> u32 {
    let place = if unsafe { word(index + ENTRIES_AT) } == 0 {
        unsafe { in_run(index, key) }
    } else {
        unsafe { in_table(index, key) }
    };
    let Some(place) = place else {
        return 0;
    };
    unsafe { put_word(found, place) };
    1
}

/// The place of `key` in the run of numbers of `index`: the key where it
/// is below the run's length, else 0 where the run is of one and its
/// item's key is `key`.
///
/// # Safety
///
/// `index` is an index of the game's with no entries.
unsafe fn in_run(index: usize, key: u32) -> Option<u32> {
    let run = u32::from(unsafe { half_word(index + RUN_AT) });
    if key < run {
        return Some(key);
    }
    if run != 1 {
        return None;
    }
    let item = unsafe { pointer(index + ITEM_AT) };
    (unsafe { word(item + ITEM_KEY_AT) } == key).then_some(0)
}

/// The place of `key` in the table of `index`, probed from the pair its
/// low bits name until the key or an empty pair.
///
/// # Safety
///
/// `index` is an index of the game's with entries, whose table holds an
/// empty pair.
unsafe fn in_table(index: usize, key: u32) -> Option<u32> {
    let capacity = unsafe { word(index + CAPACITY_AT) };
    if key == EMPTY || capacity == 0 {
        return None;
    }
    let mask = capacity - 1;
    let pairs = unsafe { pointer(index + PAIRS_AT) };
    let mut at = key & mask;
    loop {
        let pair = pairs + at as usize * PAIR_BYTES;
        let held = unsafe { word(pair) };
        if held == key {
            return Some(unsafe { word(pair + PLACE_AT) });
        }
        if held == EMPTY {
            return None;
        }
        at = (at + 1) & mask;
    }
}
