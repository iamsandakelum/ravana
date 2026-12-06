//! The pool's free ranges and kept blocks, with values of its own.

use super::{
    PACKED_KEPT, PC_KEPT, Ranges, SPARE, SPARE_KEPT, block_fits, chosen, kept_for, order, pc_grows,
};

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

/// With the pool's budget a card block is made only while the card's use
/// with it stays at or under its line, or with no line known; without the
/// budget whatever the use.
#[test]
fn card_blocks_stay_under_the_line() {
    let mib = 1_u64 << 20;
    let block = 64 * mib;
    assert!(block_fits(true, (6_000 * mib, 6_410 * mib), block));
    assert!(block_fits(true, (6_346 * mib, 6_410 * mib), block));
    assert!(!block_fits(true, (6_347 * mib, 6_410 * mib), block));
    assert!(!block_fits(true, (9_000 * mib, 6_410 * mib), block));
    assert!(block_fits(true, (9_000 * mib, 0), block));
    assert!(block_fits(false, (9_000 * mib, 6_410 * mib), block));
}

/// The blocks given back are those holding something whose every held
/// byte an idle copy holds, emptiest first and no more than asked; a block
/// a copy still in use shares is kept.
#[test]
fn emptiest_idle_blocks_are_given_back() {
    let held = [
        ((0, 0), 40),
        ((0, 1), 10),
        ((0, 2), 30),
        ((1, 0), 5),
        ((0, 3), 0),
    ];
    let idle = std::collections::HashMap::from([
        ((0, 0), 40),
        ((0, 1), 10),
        ((0, 2), 20),
        ((1, 0), 5),
        ((0, 3), 0),
    ]);
    assert_eq!(chosen(&held, &idle, 2), [(1, 0), (0, 1)]);
    assert_eq!(chosen(&held, &idle, 9), [(1, 0), (0, 1), (0, 0)]);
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
/// else 2, and 2 with no figures read, or packed one, none at its budget;
/// the PC keeps at most 8, 1 while short and none while its commit is
/// critical, packed or not.
#[test]
fn blocks_kept_follow_the_cards_use() {
    assert_eq!(
        kept_for(Some((80, 100)), false, false, false),
        (SPARE_KEPT, PC_KEPT)
    );
    assert_eq!(
        kept_for(Some((90, 100)), false, false, false),
        (SPARE, SPARE)
    );
    assert_eq!(kept_for(None, false, false, false), (SPARE, SPARE));
    assert_eq!(
        kept_for(Some((10, 100)), true, false, false),
        (SPARE_KEPT, 1)
    );
    assert_eq!(
        kept_for(Some((10, 100)), true, true, false),
        (SPARE_KEPT, 0)
    );
    assert_eq!(
        kept_for(Some((80, 100)), false, false, true),
        (PACKED_KEPT, PC_KEPT)
    );
    assert_eq!(kept_for(Some((100, 100)), false, false, true), (0, SPARE));
    assert_eq!(kept_for(None, false, false, true), (PACKED_KEPT, SPARE));
}

/// Blocks are tried by their place, or packed the fullest first, a block
/// with too little free passed over and a tie taken by place; a block
/// let go is never tried.
#[test]
fn packed_pieces_come_from_the_fullest_block() {
    let free = [Some(30), Some(10), None, Some(50), Some(5), Some(10)];
    assert_eq!(order(&free, 8, false), [0, 1, 3, 4, 5]);
    assert_eq!(order(&free, 8, true), [1, 5, 0, 3]);
    assert_eq!(order(&free, 40, true), [3]);
    assert_eq!(order(&[None, None], 1, true), [] as [usize; 0]);
}
