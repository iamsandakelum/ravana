//! The parts of a round that need no card: the slots of told tables, those
//! a round leaves to the draws, the tables told while it reads, and the
//! last seen keys cut by piece.

use std::sync::PoisonError;

use super::{FillTables, Shape, carried, leave_told, slot_ranges, split_keys};
use crate::descriptor::aside::hold_off;
use crate::descriptor::fills::{describe, take_described};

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

/// Tells the rounds of the table of `count` slots at `table`, as a bind
/// does once it took its fill's note: the layout it reads the count from
/// is made here.
fn tell(table: u64, count: u16) {
    let mut layout = [0_u8; 16];
    layout[8..10].copy_from_slice(&count.to_le_bytes());
    describe(table, layout.as_ptr().expose_provenance() as u64);
}

/// A table told after a round took the told tables, as by a fill done
/// while the round reads, is taken after the reads and left to the draws
/// with those taken before, then carried to the next round, which leaves
/// it too and carries it no further. It holds the card's turn and keeps
/// unasked rounds off, as other rounds take every told table.
#[test]
fn tables_told_while_a_round_reads_are_carried() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let _calm = hold_off();
    drop(take_described());
    carried().clear();
    tell(at(4), 2);
    let mut first = FillTables::begin();
    tell(at(40), 3);
    assert_eq!(first.slots(SHAPE), vec![(4, 6)]);
    first.after_reads();
    assert_eq!(first.slots(SHAPE), vec![(4, 6), (40, 43)]);
    first.end();
    let mut second = FillTables::begin();
    second.after_reads();
    assert_eq!(second.slots(SHAPE), vec![(40, 43)]);
    second.end();
    let third = FillTables::begin();
    assert_eq!(third.slots(SHAPE), Vec::new());
    third.end();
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
