//! Tests of the lift's table and query steps.

use super::checks::meanings;
use super::query::{QueryOp, Step};
use super::table::TABLE;
use super::{STRUCTURE_VIEWS, key, keys, listed, program_views, vector, view_slot, walk};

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

/// A key is the BLAKE3's first eight bytes read big-endian, as a short
/// hash prints them.
#[test]
fn keys_read_as_short_hashes() {
    let data = b"a container's bytes";
    let printed = blake3::hash(data).to_hex()[..16].to_string();
    assert_eq!(format!("{:016x}", key(data)), printed);
}

/// Walks share a structure register exactly when they trace one view, and
/// ordinals count through the table.
#[test]
fn views_take_registers_in_order() {
    let mut ordinal = 0;
    for listed in TABLE {
        let views = program_views(listed.walks);
        for held in listed.walks {
            let slot = view_slot(ordinal).unwrap();
            assert_eq!(views[slot as usize], held.view);
            assert_eq!(walk(ordinal).map(|found| found.entry), Some(held.entry));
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
