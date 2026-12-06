//! The render phases' tallies told, without the game.

use super::{NONE, PHASES, slot, told};

/// Phases are told most calls first, each with its calls, draws,
/// dispatches and card milliseconds a frame, calls made outside every
/// phase as `-`, and phases with no calls left out.
#[test]
fn phases_are_told_most_calls_first() {
    let mut taken = [[0_u64; 4]; PHASES + 1];
    taken[21] = [60, 30, 0, 2_000];
    taken[36] = [300, 0, 150, 0];
    taken[PHASES] = [6, 0, 0, 0];
    assert_eq!(
        told(&taken, 30, 1_000.0),
        "36:10/0/5/0.00 21:2/1/0/0.07 -:0/0/0/0.00"
    );
}

/// A phase number keeps its own tally; none and numbers out of range share
/// the last.
#[test]
fn phases_out_of_range_share_the_last_tally() {
    assert_eq!(slot(21), 21);
    assert_eq!(slot(NONE), PHASES);
    assert_eq!(slot(500), PHASES);
}
