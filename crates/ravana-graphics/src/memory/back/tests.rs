//! Wide snapshots and compares, with values of our own.

use super::{WIDE_PIECE, move_wide, pieces_of_range};
use crate::memory::pieces::PIECE;

/// Moves land whole however they are cut into work: one of two and a half
/// pieces of work, cut, and thirty short ones grouped.
#[test]
fn moves_land_whole_however_they_are_cut() {
    let long = WIDE_PIECE * 5 / 2;
    let source: Vec<u8> = (0..long + 3_000)
        .map(|at| u8::try_from(at % 251).unwrap())
        .collect();
    let mut target = vec![0_u8; source.len()];
    let from = source.as_ptr().expose_provenance();
    let to = target.as_mut_ptr().expose_provenance();
    let mut moves = vec![(from, to, long)];
    for at in 0..30 {
        moves.push((from + long + at * 100, to + long + at * 100, 100));
    }
    move_wide(moves);
    assert_eq!(target, source);
}

/// A range's pieces follow each other from its start to its end, each
/// within one 64 KiB block of title memory, for a copy starting off a
/// block; an empty range has none.
#[test]
fn a_ranges_pieces_cover_it_block_by_block() {
    let (start, length) = (0x1_8000_u64, 0x3_0000_u64);
    let pieces = pieces_of_range(start, length, (0x100, 0x2_0000));
    assert_eq!(pieces.first().map(|piece| piece.0), Some(0x100));
    assert_eq!(pieces.last().map(|piece| piece.1), Some(0x2_0000));
    assert!(pieces.windows(2).all(|pair| pair[0].1 == pair[1].0));
    assert!(
        pieces
            .iter()
            .all(|&(low, high)| (start + low) / PIECE == (start + high - 1) / PIECE)
    );
    assert_eq!(pieces_of_range(start, length, (0x500, 0x500)), []);
}
