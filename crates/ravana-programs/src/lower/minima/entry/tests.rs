//! The values a compare passes, signed and unsigned, either source the
//! constant, the dwords ranges leave out, and whether every lane of a
//! diagram sets one atom.

use super::{Order, Relation, complement, disjoint, holds_in};
use crate::front::ir::Value;
use crate::lanes::bdd::{Atom, Store};

/// A signed dword's bits.
const fn bits(value: i32) -> u32 {
    value.cast_unsigned()
}

/// An unsigned compare's values, its constant on either side, and their
/// complements.
#[test]
fn takes_unsigned_values() {
    let at_least = Order {
        relation: Relation::AtLeast,
        signed: false,
    };
    assert_eq!(at_least.taking(0, false), [(0, 0)]);
    assert_eq!(at_least.taking(5, true), [(5, u32::MAX)]);
    let unequal = Order {
        relation: Relation::Unequal,
        signed: false,
    };
    assert_eq!(unequal.taking(0, false), [(1, u32::MAX)]);
    assert_eq!(unequal.taking(u32::MAX, true), [(0, u32::MAX - 1)]);
    let less = Order {
        relation: Relation::Less,
        signed: false,
    };
    assert_eq!(less.taking(0, true), [] as [(u32, u32); 0]);
    assert_eq!(less.taking(3, false), [(4, u32::MAX)]);
    assert_eq!(complement(&[(1, u32::MAX)]), [(0, 0)]);
    assert_eq!(complement(&[]), [(0, u32::MAX)]);
    assert_eq!(
        complement(&[(4, 9), (2, 5), (20, 20)]),
        [(0, 1), (10, 19), (21, u32::MAX)]
    );
    assert!(disjoint(&[(1, u32::MAX)], &[(0, 0)]));
    assert!(!disjoint(&[(0, 4)], &[(4, 9)]));
}

/// A signed compare's values as dwords: below 0 the high half, at or above
/// it the low half, and a range across 0 split in two.
#[test]
fn takes_signed_values() {
    let less = Order {
        relation: Relation::Less,
        signed: true,
    };
    assert_eq!(less.taking(0, true), [(bits(i32::MIN), u32::MAX)]);
    let at_least = Order {
        relation: Relation::AtLeast,
        signed: true,
    };
    assert_eq!(at_least.taking(0, true), [(0, bits(i32::MAX))]);
    let at_most = Order {
        relation: Relation::AtMost,
        signed: true,
    };
    assert_eq!(
        at_most.taking(2, true),
        [(bits(i32::MIN), u32::MAX), (0, 2)]
    );
    assert!(at_most.holds(bits(-1), 2));
    assert!(!at_most.holds(3, bits(-1)));
}

/// Every lane of a diagram sets an atom it is and-ed with, not one it is
/// or-ed with, nor the other way.
#[test]
fn finds_atoms_every_lane_sets() {
    let mut store = Store::new();
    let first = store.atom(Atom::Lane(Value(1)), 0);
    let second = store.atom(Atom::Lane(Value(2)), 0);
    let both = store.and(first, second);
    let either = store.or(first, second);
    let variable = store.variable(first);
    assert!(holds_in(&store, both, variable, true));
    assert!(!holds_in(&store, both, variable, false));
    assert!(!holds_in(&store, either, variable, true));
    let neither = store.not(either);
    assert!(holds_in(&store, neither, variable, false));
}
