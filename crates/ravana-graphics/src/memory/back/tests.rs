//! Wide snapshots and compares, and the order landings merge their pieces
//! in, with values of our own.

use super::{
    WIDE_PIECE, drain_snapshots, give_back_snapshot, give_snapshots, keeps, move_wide,
    pieces_of_range, snapshots_most_for,
};

/// The snapshot buffers kept hold 512 MiB at most, or 64 MiB with 16 GiB
/// of memory or less, a switch set winning; a buffer is kept only while
/// the kept ones and it stay within that.
#[test]
fn snapshots_held_to_tier() {
    use ravana_sys::memory::Tier;
    let mib = 1_usize << 20;
    assert_eq!(snapshots_most_for(Tier::Large, None), 512 * mib);
    assert_eq!(snapshots_most_for(Tier::Limited, None), 512 * mib);
    assert_eq!(snapshots_most_for(Tier::Small, None), 64 * mib);
    assert_eq!(snapshots_most_for(Tier::Small, Some(256)), 256 * mib);
    let small = snapshots_most_for(Tier::Small, None);
    let held = (0..40).fold(0, |holding, _| {
        if keeps(holding, 16 * mib, small) {
            holding + 16 * mib
        } else {
            holding
        }
    });
    assert_eq!(held, 64 * mib);
}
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

/// A landing's pieces are cut where 64 KiB blocks of title memory end,
/// each part's bytes found as far into the fetch as into its piece, and
/// put in order of their blocks, those of one block in the order given.
#[test]
fn landings_are_cut_and_ordered_by_block() {
    let spots = [
        (0x1_0000_8000, 0, 0x1_8000),
        (0x2_0000_0000, 0x3_0000, 0x3_0100),
        (0x1_0001_0000, 0x10, 0x20),
    ];
    let parts = super::landing_order(&spots, &[0, 0x1_8000, 0x1_8100]);
    assert_eq!(
        parts,
        [
            (0, 0, 0x8000, 0),
            (0, 0x8000, 0x1_8000, 0x8000),
            (2, 0x10, 0x20, 0x1_8100),
            (1, 0x3_0000, 0x3_0100, 0x1_8000),
        ]
    );
}

/// Jobs take about 256 KiB of parts and end where a block ends, so a
/// block's parts are never split between two jobs.
#[test]
fn landing_jobs_end_at_blocks() {
    let spots: Vec<(u64, u64, u64)> = (0..8_u64).map(|block| (block << 16, 0, 1 << 16)).collect();
    let places: Vec<u64> = (0..8_u64).map(|block| block << 16).collect();
    let parts = super::landing_order(&spots, &places);
    assert_eq!(super::landing_jobs(&spots, &parts), [0..4, 4..8]);
    let shared = [(0, 0, 0x4_0000), (0x3_0000, 0, 0x100)];
    let parts = super::landing_order(&shared, &[0, 0x4_0000]);
    assert_eq!(parts.len(), 5);
    assert_eq!(
        parts[3..],
        [(0, 0x3_0000, 0x4_0000, 0x3_0000), (1, 0, 0x100, 0x4_0000)]
    );
    let jobs = super::landing_jobs(&shared, &parts);
    assert_eq!((jobs.len(), jobs.first()), (1, Some(&(0..5))));
}

/// Every snapshot buffer kept goes as Windows refuses the game a commit,
/// whatever the PC's memory, where a PC not short of it keeps them; the
/// card's turn is held, as the card's tests take and keep buffers too.
#[test]
fn a_refused_commit_lets_the_snapshot_buffers_go() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    give_back_snapshot(Vec::with_capacity(1 << 20));
    give_back_snapshot(Vec::with_capacity(1 << 20));
    assert_eq!(drain_snapshots(false), 0);
    assert!(give_snapshots() >= 2 << 20);
}
