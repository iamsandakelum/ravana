//! Runs of free blocks across an arena's words, with values of our own.

use super::{Arena, BLOCK};

/// Runs of free blocks are found across the words of an arena of 130
/// blocks, taken blocks breaking them, and blocks given back are found
/// again.
#[test]
fn free_runs_cross_words() {
    let mut arena = Arena::new(0, 130 * BLOCK);
    arena.mark(0, 63, true);
    assert_eq!(arena.free_run(3), Some(63));
    arena.mark(64, 2, true);
    assert_eq!(arena.free_run(2), Some(66));
    assert_eq!(arena.free_run(64), Some(66));
    assert_eq!(arena.free_run(65), None);
    arena.mark(0, 63, false);
    assert_eq!(arena.free_run(64), Some(0));
}
