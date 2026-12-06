//! Tests of the mip streaming's counts: which way a swap goes, when a swap
//! reverses the last, and what a job entry's add answered.

use super::{Count, Direction, direction, outcome, reversed};

/// A job entry's first qword holding `held` levels and wanting `wanted`.
fn levels(held: u64, wanted: u64) -> u64 {
    held | wanted << 61 | 0x0000_1234_5678_9AB0
}

/// A swap loads when it wants more levels than it held, drops when fewer,
/// and keeps as many otherwise, whatever the texinfo bits between.
#[test]
fn swaps_go_by_the_levels_held_and_wanted() {
    assert_eq!(direction(levels(2, 4)), Direction::Load);
    assert_eq!(direction(levels(4, 2)), Direction::Drop);
    assert_eq!(direction(levels(3, 3)), Direction::Same);
    assert_eq!(direction(levels(0, 7)), Direction::Load);
}

/// A swap the other way within 120 frames of the slot's last is a reversal;
/// later, the same way or with no last swap, it is not.
#[test]
fn reversals_are_the_other_way_within_120_frames() {
    let load = Some((Direction::Load, 100));
    assert!(reversed(load, Direction::Drop, 220));
    assert!(!reversed(load, Direction::Drop, 221));
    assert!(!reversed(load, Direction::Load, 150));
    assert!(reversed(Some((Direction::Drop, 10)), Direction::Load, 20));
    assert!(!reversed(None, Direction::Drop, 5));
}

/// A job entry's add answers 0 added, 1 past the job's pages, 2 its ring
/// full, from its low byte.
#[test]
fn entry_answers_count_by_their_low_byte() {
    assert_eq!(outcome(0), Count::Added);
    assert_eq!(outcome(1), Count::PastPages);
    assert_eq!(outcome(2), Count::RingFull);
    assert_eq!(outcome(0xFFFF_FF00), Count::Added);
}
