//! The ranges a list writes, joined, and the fills of a submission counted
//! by whether a write of their bytes came before them in it.

use super::{COUNTS, Own, READERS, Spans, count, short_number};
use std::sync::atomic::Ordering;
use std::sync::{Mutex, PoisonError};

/// Holds the counts for one test at a time, as they are shared.
static TURN: Mutex<()> = Mutex::new(());

/// Ranges that meet or touch are joined, and a range meets only what it
/// overlaps.
#[test]
fn ranges_join_and_meet() {
    let mut spans = Spans::default();
    spans.add(0x100, 0x200);
    spans.add(0x300, 0x400);
    spans.add(0x200, 0x280);
    assert!(spans.meets(0x27F, 0x281));
    assert!(!spans.meets(0x280, 0x300));
    assert!(spans.meets(0x2FF, 0x301));
    spans.add(0x280, 0x300);
    assert_eq!(spans.0.len(), 1);
    assert!(spans.meets(0x150, 0x160));
    assert!(!spans.meets(0x400, 0x500));
    assert!(!spans.meets(0x50, 0x100));
    let mut other = Spans::default();
    other.add(0x600, 0x700);
    spans.join(&other);
    assert!(spans.meets(0x6FF, 0x800));
    assert!(!Spans::default().meets(0, 0x1000));
    assert!(!spans.meets(0x150, 0x150));
}

/// A fill after a write of its own bytes in its list is noted, one before
/// it or of other bytes is not, and the reader of each piece is kept.
#[test]
fn own_fills_after_a_write_are_noted() {
    let mut own = Own::default();
    own.filled((0x1000, 0x100), 1, 7);
    own.written.add(0x1000, 0x1010);
    own.filled((0x2000, 0x100), 2, 8);
    own.filled((0x1000, 0x100), 3, 9);
    assert!(!own.after.contains(&1));
    assert!(!own.after.contains(&2));
    assert!(own.after.contains(&3));
    assert_eq!(own.reader.get(&3), Some(&9));
}

/// A submission's fill whose bytes an earlier list writes counts as after
/// a list, one after its own list's write as after its own, and neither
/// counts a fill whose bytes only a later list writes; the readers are
/// counted by their short hashes.
#[test]
fn fills_after_writes_are_counted_by_kind() {
    let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
    let before = COUNTS.each_ref().map(|count| count.load(Ordering::Relaxed));
    let mut writer = Own::default();
    writer.written.add(0x5000, 0x5100);
    let mut reader = Own::default();
    reader.filled((0x9000, 0x40), 21, 0xAB);
    reader.written.add(0x9000, 0x9040);
    reader.filled((0x9000, 0x40), 22, 0xCD);
    reader.filled((0x5080, 0x40), 23, 0xEF);
    let mut late = Own::default();
    late.written.add(0x7000, 0x7100);
    count([
        (vec![(0x7000, 0x40, 11)], &writer),
        (
            vec![(0x9000, 0x40, 21), (0x9000, 0x40, 22), (0x5080, 0x40, 23)],
            &reader,
        ),
        (Vec::new(), &late),
    ]);
    let after = COUNTS.each_ref().map(|count| count.load(Ordering::Relaxed));
    assert_eq!([after[0] - before[0], after[1] - before[1]], [1, 1]);
    let readers = READERS.lock().unwrap_or_else(PoisonError::into_inner);
    assert!(readers.get(&0xEF).is_some_and(|&fills| fills >= 1));
    assert!(readers.get(&0xCD).is_some_and(|&fills| fills >= 1));
    assert!(!readers.contains_key(&0xAB));
}

/// The short hash is the hash's first eight bytes, most significant first.
#[test]
fn short_hashes_read_the_first_bytes() {
    let mut hash = [0; 32];
    hash[..8].copy_from_slice(&[0x5C, 0xF0, 0x0D, 0xC3, 0x90, 0x42, 0xED, 0xAF]);
    hash[8] = 0xFF;
    assert_eq!(short_number(&hash), 0x5CF0_0DC3_9042_EDAF);
}
