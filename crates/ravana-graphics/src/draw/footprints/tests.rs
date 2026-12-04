//! Spec 05 cases 45 to 52: packed neighbours, the shared start rule,
//! slots moving between spans, the slots a range or a write names, views
//! of smaller levels, starts inside a span and the lowest level viewed,
//! and the rules never and any overlap.

use super::{Footprints, Levels, Rule, within_noted};

/// A texture start well inside title memory.
const AT: u64 = 0x2_0000_0000;

/// The length of the packed neighbours at full size.
const PACKED: u64 = 0x2_c000;

/// The starts of three packed neighbours.
const NEIGHBOURS: [u64; 3] = [AT, AT + 0x2000, AT + 0x6000];

/// Footprints under the shared start rule holding the packed neighbours,
/// slots 1, 2 and 3, each holding its first 0x2000 bytes.
fn packed() -> Footprints {
    let mut footprints = Footprints::new(Rule::SharedStart);
    for (slot, start) in (1..).zip(NEIGHBOURS) {
        assert_eq!(footprints.note(slot, start, start + PACKED, true).len(), 0);
        footprints.note_levels(
            slot,
            Levels {
                first: 0,
                end: start + 0x2000,
            },
        );
    }
    footprints
}

/// `slots` sorted.
fn sorted(mut slots: Vec<u32>) -> Vec<u32> {
    slots.sort_unstable();
    slots
}

/// Spec 05 case 45: packed neighbours written in any order, and again,
/// leave each other alone; another view of the same span joins it, and so
/// does a view a draw made.
#[test]
fn leaves_packed_neighbours_alone() {
    for order in [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ] {
        let mut footprints = Footprints::new(Rule::SharedStart);
        for _ in 0..2 {
            for place in order {
                let start = NEIGHBOURS[place];
                let slot = u32::try_from(place).unwrap() + 1;
                assert_eq!(footprints.note(slot, start, start + PACKED, true).len(), 0);
            }
        }
        for (slot, start) in (1..).zip(NEIGHBOURS) {
            assert_eq!(footprints.start_of(slot), Some(start));
        }
    }
    let mut footprints = packed();
    let second = NEIGHBOURS[1];
    assert_eq!(footprints.note(4, second, second + PACKED, true).len(), 0);
    assert_eq!(footprints.note(5, second, second + PACKED, false).len(), 0);
    assert_eq!(footprints.slots_at(second), [2, 4, 5]);
    assert!(within_noted(AT, AT + 1));
}

/// Spec 05 case 46: under the shared start rule a texture at the same
/// start with another end replaces the one there, one 0x800 on replaces
/// that, one 0x1800 on replaces the span 0x800 from it but not the one
/// exactly 4 KiB from it, one 0x2800 on replaces nothing, and a view a
/// draw made 0x100 from a span is left out; three slots stay noted.
#[test]
fn replaces_shared_starts() {
    let mut footprints = Footprints::new(Rule::SharedStart);
    footprints.note(1, AT, AT + PACKED, true);
    footprints.note(2, AT + 0x2000, AT + 0x2000 + PACKED, true);
    assert_eq!(footprints.note(3, AT, AT + 0xb000, true), [1]);
    assert_eq!(footprints.note(4, AT + 0x800, AT + 0xb800, true), [3]);
    assert_eq!(footprints.note(5, AT + 0x1800, AT + 0xc800, true), [2]);
    assert_eq!(footprints.note(6, AT + 0x2800, AT + 0xd800, true).len(), 0);
    assert_eq!(footprints.note(7, AT + 0x900, AT + 0xb900, false).len(), 0);
    let noted: Vec<u32> = (1..=7)
        .filter(|&slot| footprints.start_of(slot).is_some())
        .collect();
    assert_eq!(noted, [4, 5, 6]);
}

/// Spec 05 case 47: a slot written again leaves its old span, which goes
/// once empty, and joins the new one.
#[test]
fn moves_slots() {
    let mut footprints = Footprints::new(Rule::SharedStart);
    footprints.note(1, AT, AT + 0x1_0000, true);
    footprints.note(1, AT + 0x4_0000, AT + 0x5_0000, true);
    assert_eq!(footprints.slots_at(AT).len(), 0);
    assert_eq!(footprints.slots_at(AT + 0x4_0000), [1]);
    footprints.note(2, AT + 0x4_0000, AT + 0x5_0000, true);
    footprints.note(1, AT, AT + 0x1_0000, true);
    assert_eq!(footprints.slots_at(AT + 0x4_0000), [2]);
    assert_eq!(footprints.slots_at(AT), [1]);
}

/// Spec 05 case 48: ranges under packed neighbours name the texture whose
/// held levels hold them; a range from the first start names all three;
/// past the last end, none.
#[test]
fn names_slots_in_ranges() {
    let footprints = packed();
    assert_eq!(footprints.slots_in(AT + 0x1000, AT + 0x1100), [1]);
    assert_eq!(footprints.slots_in(AT + 0x2100, AT + 0x2200), [2]);
    assert_eq!(footprints.slots_in(AT + 0x6100, AT + 0x6200), [3]);
    assert_eq!(sorted(footprints.slots_in(AT, AT + 0x7000)), [1, 2, 3]);
    assert_eq!(footprints.slots_in(AT + 0x4_0000, AT + 0x4_1000).len(), 0);
}

/// Spec 05 case 49: a write starting where a texture starts names it
/// alone, not the neighbour before; a write across both names both; an
/// empty write names none.
#[test]
fn names_slots_written() {
    let footprints = packed();
    assert_eq!(footprints.slots_written(AT + 0x2000, AT + 0x2100), [2]);
    assert_eq!(
        sorted(footprints.slots_written(AT + 0x1f00, AT + 0x2100)),
        [1, 2]
    );
    assert_eq!(footprints.slots_written(AT + 0x2000, AT + 0x2000).len(), 0);
}

/// Spec 05 case 50: a view of smaller levels, reading to 0x12000 of a span
/// to 0x50000, is named by writes below its read end and not past it.
#[test]
fn names_views_of_smaller_levels() {
    let mut footprints = Footprints::new(Rule::SharedStart);
    footprints.note(10, AT, AT + 0x5_0000, true);
    footprints.note_levels(
        10,
        Levels {
            first: 2,
            end: AT + 0x1_2000,
        },
    );
    assert_eq!(footprints.slots_written(AT + 0x1_1000, AT + 0x1_1100), [10]);
    assert_eq!(
        footprints.slots_written(AT + 0x1_3000, AT + 0x1_3100).len(),
        0
    );
}

/// Spec 05 case 51: the next start inside a span past its first 4 KiB;
/// the lowest first level viewed, 1, then 3 once the slot viewing level 1
/// is forgotten; none without a level noted.
#[test]
fn finds_starts_and_levels() {
    let mut footprints = packed();
    assert_eq!(footprints.next_start(AT, AT + PACKED), Some(AT + 0x2000));
    assert_eq!(footprints.next_start(AT + 0x6000, AT + 0x7000), None);
    let start = AT + 0x10_0000;
    footprints.note(20, start, start + PACKED, true);
    footprints.note(21, start, start + PACKED, true);
    assert_eq!(footprints.lowest_level_at(start), None);
    footprints.note_levels(
        20,
        Levels {
            first: 1,
            end: start + 0x1000,
        },
    );
    footprints.note_levels(
        21,
        Levels {
            first: 3,
            end: start + 0x100,
        },
    );
    assert_eq!(footprints.lowest_level_at(start), Some(1));
    footprints.forget(20);
    assert_eq!(footprints.lowest_level_at(start), Some(3));
}

/// Spec 05 case 52: under never overlapping views are left out; under any
/// overlap a newer view of other memory makes the older stale, views of
/// one span are one texture, a view a draw made that clashes is left out,
/// and a slot moving to a span there joins it.
#[test]
fn keeps_the_other_rules() {
    let mut never = Footprints::new(Rule::Never);
    never.note(1, AT, AT + PACKED, true);
    assert_eq!(
        never.note(2, AT + 0x2000, AT + 0x2000 + PACKED, true).len(),
        0
    );
    assert_eq!(never.start_of(2), None);
    let mut overlap = Footprints::new(Rule::AnyOverlap);
    overlap.note(1, AT, AT + PACKED, true);
    assert_eq!(
        overlap.note(2, AT + 0x2000, AT + 0x2000 + PACKED, true),
        [1]
    );
    assert_eq!(
        overlap
            .note(3, AT + 0x2000, AT + 0x2000 + PACKED, true)
            .len(),
        0
    );
    assert_eq!(
        overlap.note(4, AT + 0x1_0000, AT + 0x2_0000, false).len(),
        0
    );
    assert_eq!(overlap.start_of(4), None);
    overlap.note(5, AT + 0x10_0000, AT + 0x11_0000, true);
    assert_eq!(
        overlap
            .note(5, AT + 0x2000, AT + 0x2000 + PACKED, true)
            .len(),
        0
    );
    assert_eq!(overlap.slots_at(AT + 0x2000), [2, 3, 5]);
    assert_eq!(overlap.slots_at(AT + 0x10_0000).len(), 0);
}
