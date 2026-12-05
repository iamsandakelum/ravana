//! The pool's free ranges and kept blocks, with values of its own.

use super::{PC_KEPT, Ranges, SPARE, SPARE_KEPT, kept_for, pc_grows};

/// Ranges are cut at their alignment where least is left over, an exact
/// fit first, counted, and join their neighbours again as they come back,
/// until the block is whole.
#[test]
fn ranges_are_cut_tightly_and_join_again() {
    let mut ranges = Ranges::new(1024);
    assert_eq!(ranges.take(100, 64), Some(0));
    assert_eq!(ranges.take(100, 64), Some(128));
    assert_eq!(ranges.take(28, 4), Some(100));
    assert_eq!(ranges.take(2000, 4), None);
    assert_eq!(ranges.bytes, 1024 - 228);
    ranges.give(0, 100);
    assert_eq!(ranges.take(100, 1), Some(0));
    ranges.give(0, 100);
    ranges.give(128, 100);
    assert!(!ranges.whole(1024));
    ranges.give(100, 28);
    assert!(ranges.whole(1024));
    assert_eq!(ranges.bytes, 1024);
}

/// Of a free range of 300 bytes and one of 120, 100 bytes are cut from
/// the 120, which leaves less; an exact fit is taken over both.
#[test]
fn the_tightest_range_is_taken() {
    let mut ranges = Ranges::new(1024);
    assert_eq!(ranges.take(1024, 1), Some(0));
    ranges.give(0, 300);
    ranges.give(500, 120);
    assert_eq!(ranges.take(100, 4), Some(500));
    ranges.give(500, 100);
    assert_eq!(ranges.take(120, 4), Some(500));
}

/// The PC's pool makes blocks up to 64, a GiB, and none while the PC is
/// short of memory or upload buffers are refused.
#[test]
fn pc_blocks_stop_at_a_gib() {
    assert!(pc_grows(0, false, false));
    assert!(pc_grows(63, false, false));
    assert!(!pc_grows(64, false, false));
    assert!(!pc_grows(10, true, false));
    assert!(!pc_grows(10, false, true));
}

/// The card keeps 64 empty blocks while it uses under 85 % of its budget,
/// else 2, and 2 with no figures read; the PC keeps at most 8, 1 while
/// short and none while its commit is critical.
#[test]
fn blocks_kept_follow_the_cards_use() {
    assert_eq!(
        kept_for(Some((80, 100)), false, false),
        (SPARE_KEPT, PC_KEPT)
    );
    assert_eq!(kept_for(Some((90, 100)), false, false), (SPARE, SPARE));
    assert_eq!(kept_for(None, false, false), (SPARE, SPARE));
    assert_eq!(kept_for(Some((10, 100)), true, false), (SPARE_KEPT, 1));
    assert_eq!(kept_for(Some((10, 100)), true, true), (SPARE_KEPT, 0));
}
