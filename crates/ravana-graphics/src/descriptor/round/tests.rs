//! The parts of a round that need no card: the slots of told tables, those
//! a round leaves to the draws, and the last seen keys cut by piece.

use super::{Shape, leave_told, slot_ranges, split_keys};

/// A view heap of 32-byte slots at 1 MiB, over 8 pages of 64 KiB.
const SHAPE: Shape = Shape {
    start: 0x10_0000,
    step: 32,
    count: 8 * 2048,
};

/// The address of slot `slot` of [`SHAPE`].
const fn at(slot: u64) -> u64 {
    SHAPE.start + slot * 32
}

/// Told tables lay out the slots they hold in the heap, sorted, those that
/// meet or touch joined; an empty table, and slots outside the mirrored
/// ones, lay out nothing.
#[test]
fn told_tables_lay_out_their_slots() {
    let tables = [
        (at(10), 3),
        (at(2), 2),
        (at(12), 4),
        (at(16), 1),
        (at(40), 0),
        (0x1000, 4),
        (SHAPE.end() - 64, 9),
    ];
    assert_eq!(
        slot_ranges(SHAPE, tables.iter()),
        vec![(2, 4), (10, 17), (SHAPE.count - 2, SHAPE.count)]
    );
}

/// Of the changed slots a round found, those of the told tables are left
/// to the draws and counted; the rest stay, in order.
#[test]
fn leaves_the_told_slots_to_the_draws() {
    let changed = vec![(1, 11), (2, 12), (3, 0), (10, 5), (16, 6), (17, 7)];
    let told = [(2, 4), (10, 17)];
    assert_eq!(
        leave_told(changed.clone(), &told),
        (4, vec![(1, 11), (17, 7)])
    );
    assert_eq!(leave_told(changed.clone(), &[]), (0, changed));
}

/// The last seen keys are cut into the pieces' parts in order: a piece
/// reaching into the one before it starts where that one ends, an empty one
/// takes nothing, and one reaching past the keys ends at their end.
#[test]
fn cuts_the_last_seen_keys_by_piece() {
    let mut last: Vec<u64> = (0..20).collect();
    let parts = split_keys(&[(2, 5), (4, 8), (8, 8), (12, 30)], &mut last);
    let cut: Vec<(u32, Vec<u64>)> = parts
        .iter()
        .map(|(first, keys)| (*first, keys.lock().unwrap().to_vec()))
        .collect();
    assert_eq!(
        cut,
        vec![
            (2, vec![2, 3, 4]),
            (5, vec![5, 6, 7]),
            (12, (12..20).collect())
        ]
    );
}
