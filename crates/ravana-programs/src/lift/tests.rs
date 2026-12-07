//! Tests of the lift's table and query steps.

use super::checks::meanings;
use super::query::{LANE_VIEW, QueryOp, Step};
use super::table::{ROOTED, TABLE};
use super::{
    STRUCTURE_VIEWS, key, keys, listed, pair_view, program_views, vector, view_slot, walk,
};
use crate::isa::effects::Register;

/// Every listed walk gives what its query can give, and each pair names
/// the other.
#[test]
fn listed_walks_give_what_queries_can() {
    for listed in TABLE {
        for (place, held) in listed.walks.iter().enumerate() {
            assert_eq!(meanings(held), Ok(()), "{:016x} walk {place}", listed.key);
            if let Some(other) = held.pair {
                assert_ne!(other, place);
                assert_eq!(listed.walks[other].pair, Some(place));
            }
        }
        assert!(program_views(listed.walks).len() <= STRUCTURE_VIEWS as usize);
    }
}

/// Keys are distinct, and a program is listed by its own key alone.
#[test]
fn keys_name_one_program_each() {
    let all: Vec<u64> = keys().collect();
    for (place, &one) in all.iter().enumerate() {
        assert!(!all[..place].contains(&one));
        assert!(listed(one));
    }
    assert!(!listed(key(b"not a container")));
}

/// The programs whose roots alone are known are not listed, their keys
/// are distinct, and each names its loads of roots in code order.
#[test]
fn rooted_programs_stand_apart_from_the_listed() {
    let keys: Vec<u64> = ROOTED.iter().map(|known| known.key).collect();
    for (place, known) in ROOTED.iter().enumerate() {
        assert!(!listed(known.key));
        assert!(!keys[..place].contains(&known.key));
        assert_ne!(known.roots, []);
        assert!(known.roots.windows(2).all(|pair| pair[0] < pair[1]));
    }
}

/// A key is the BLAKE3's first eight bytes read big-endian, as a short
/// hash prints them.
#[test]
fn keys_read_as_short_hashes() {
    let data = b"a container's bytes";
    let printed = blake3::hash(data).to_hex()[..16].to_string();
    assert_eq!(format!("{:016x}", key(data)), printed);
}

/// Walks share a structure register exactly when they trace one view,
/// ordinals count through the table, and a walk of a pair knows the other
/// walk's view where it is another.
#[test]
fn views_take_registers_in_order() {
    let mut ordinal = 0;
    for listed in TABLE {
        let views = program_views(listed.walks);
        let first = ordinal;
        for held in listed.walks {
            let slot = view_slot(ordinal).unwrap();
            assert_eq!(views[slot as usize], held.view);
            assert_eq!(walk(ordinal).map(|found| found.entry), Some(held.entry));
            let other = held
                .pair
                .map(|place| view_slot(first + u32::try_from(place).unwrap()).unwrap());
            assert_eq!(pair_view(ordinal), other.filter(|&view| view != slot));
            ordinal += 1;
        }
    }
    assert_eq!(walk(ordinal).map(|found| found.entry), None);
}

/// A query step reads back from its op, and says what it reads and
/// writes: a walk without a body writes its outputs and reads its ray and
/// EXEC.
#[test]
fn query_steps_read_back() {
    let step = QueryOp {
        step: Step::Query,
        walk: 0,
        spare: 64,
        fields: 70,
        target: 0,
    };
    let op = step.op(0x438, false);
    assert_eq!(QueryOp::of(&op), Some(step));
    let held = walk(0).unwrap();
    for &(output, _) in held.outputs {
        assert!(
            op.writes
                .iter()
                .any(|&(register, _)| register == vector(output))
        );
        assert!(
            op.reads
                .iter()
                .any(|&(register, _)| register == vector(output))
        );
    }
    for &vgpr in &held.ray {
        assert!(
            op.reads
                .iter()
                .any(|&(register, _)| register == vector(vgpr))
        );
    }
    let init = QueryOp {
        step: Step::Init,
        ..step
    };
    let (reads, writes) = init.effects(false);
    assert_eq!(reads, Vec::new());
    assert_eq!(writes.len(), 16);
}

/// A field step reads back from its op with its field registers, code and
/// target; it reads the instance's index, the geometry and the primitive
/// and writes a transform's row's four VGPRs or a corner's three, which it
/// reads too for the lanes that keep them.
#[test]
fn field_steps_read_back() {
    let row = QueryOp::field(0, 70, 1, 30);
    let op = row.op(0x1ee0, false);
    assert_eq!(QueryOp::of(&op), Some(row));
    let written: Vec<Register> = op.writes.iter().map(|&(register, _)| register).collect();
    assert_eq!(written, (30..34).map(vector).collect::<Vec<_>>());
    for source in [72, 73, 74].map(vector).into_iter().chain(written) {
        assert!(op.reads.iter().any(|&(register, _)| register == source));
    }
    let corner = QueryOp::field(0, 70, 5, 40);
    assert_eq!(corner.targets(), (40..43).map(vector).collect::<Vec<_>>());
    assert_eq!(corner.view_source(), None);
    let paired = QueryOp::field(0, 70, 1 | LANE_VIEW, 30);
    let op = paired.op(0x7874, false);
    assert_eq!(QueryOp::of(&op), Some(paired));
    assert_eq!(paired.code(), 1);
    assert_eq!(paired.targets(), (30..34).map(vector).collect::<Vec<_>>());
    assert_eq!(paired.view_source(), Some(vector(75)));
    assert!(op.reads.iter().any(|&(register, _)| register == vector(75)));
}
