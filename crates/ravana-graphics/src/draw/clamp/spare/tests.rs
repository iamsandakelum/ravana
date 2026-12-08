//! Clamps' buffers lists gave back, with values of their own: the smallest
//! that fits is taken, and what is kept stays within 64 MiB.

use super::{MOST, fitting, room_for};

/// The smallest buffer of the asked bytes or more is taken, the first of
/// equal ones; none when none is that large, or none is kept.
#[test]
fn takes_the_smallest_that_fits() {
    let kept = [512 << 10, 64 << 10, 128 << 10, 64 << 10];
    assert_eq!(fitting(kept, 64 << 10), Some(1));
    assert_eq!(fitting(kept, 100 << 10), Some(2));
    assert_eq!(fitting(kept, 129 << 10), Some(0));
    assert_eq!(fitting(kept, 1 << 20), None);
    assert_eq!(fitting([], 1), None);
}

/// A buffer is kept while what is kept stays within 64 MiB, to the byte.
#[test]
fn keeps_at_most_64_mib() {
    assert!(room_for(0, MOST));
    assert!(room_for(MOST - (64 << 10), 64 << 10));
    assert!(!room_for(MOST - (64 << 10), (64 << 10) + 1));
    assert!(!room_for(MOST, 1));
}
