//! Streamed chunks final, at addresses of the tests' own far from any other
//! test's: made at their placement, ended at their release, taken again
//! after a fill.

use super::{filled, placed, released};
use crate::memory::finals::{self, Class, Held};

/// The first address these tests use.
const BASE: usize = 0xD8_0000_0000;

/// The bytes a copy holding what `held` holds takes of `[from, to)`'s final
/// ranges now.
fn taken(held: &Held, from: usize, to: usize) -> u64 {
    finals::refresh(held, (from, to), |start, end| {
        u64::try_from(end - start).unwrap_or(0)
    })
    .map_or(0, |(_, taken)| taken)
}

/// A placement makes each of its chunks final, one with no bytes or at
/// address 0 none, and a copy takes a chunk's bytes once; a fill over a
/// chunk has the copy take them again, one over nothing final changes
/// nothing; a release ends the chunk it names and leaves the others final.
#[test]
fn chunks_are_final_from_placement_to_release() {
    placed(&[
        (BASE, 0x1_0000),
        (BASE + 0x2_0000, 0x8000),
        (0, 0x1000),
        (BASE + 0x4_0000, 0),
    ]);
    assert!(finals::in_class(Class::Streamed, BASE));
    assert!(finals::in_class(Class::Streamed, BASE + 0x2_7FFF));
    assert!(!finals::in_class(Class::Streamed, BASE + 0x1_0000));
    assert!(!finals::in_class(Class::Streamed, BASE + 0x4_0000));
    let held = Held::new();
    let chunk = (BASE + 0x2_0000, BASE + 0x2_8000);
    assert_eq!(taken(&held, chunk.0, chunk.1), 0x8000);
    assert_eq!(taken(&held, chunk.0, chunk.1), 0);
    filled(BASE + 0x2_0100, 0x40);
    assert_eq!(taken(&held, chunk.0, chunk.1), 0x8000);
    filled(BASE + 0x6_0000, 0x40);
    assert_eq!(taken(&held, chunk.0, chunk.1), 0);
    released(BASE, 0x1_0000);
    assert!(!finals::in_class(Class::Streamed, BASE));
    assert!(finals::in_class(Class::Streamed, BASE + 0x2_0000));
    released(BASE + 0x2_0000, 0x8000);
    assert!(!finals::in_class(Class::Streamed, BASE + 0x2_0000));
}

/// Streamed chunks are final only with final ranges kept, and then when the
/// switch asks for them or Ravana's arena, in the pager's place, does not
/// refuse them.
#[test]
fn chunks_are_final_with_the_switch_or_the_arena() {
    assert!(super::finals_wanted(true, true, false));
    assert!(super::finals_wanted(true, false, true));
    assert!(!super::finals_wanted(true, false, false));
    assert!(!super::finals_wanted(false, true, true));
}
