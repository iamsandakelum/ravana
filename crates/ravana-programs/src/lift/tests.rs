//! Tests of the lift's table and query steps.

use super::checks::meanings;
use super::query::{LANE_VIEW, QueryOp, Step};
use super::table::{OPAQUE, ROOTED, TABLE};
use super::{
    CULL_NON_OPAQUE, FORCE_NON_OPAQUE, FORCE_OPAQUE, Meaning, OPACITY, STRUCTURE_VIEWS, key, keys,
    listed, made_flags, pair_view, program_views, query_flags, vector, view_slot, walk,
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

/// Every listed walk names its loads of its root, in code order.
#[test]
fn listed_walks_name_their_roots() {
    for listed in TABLE {
        for held in listed.walks {
            assert_ne!(held.roots, [], "{:016x}", listed.key);
            assert!(held.roots.windows(2).all(|pair| pair[0] < pair[1]));
        }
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

/// The ordinal through the table of the first walk `pick` takes.
fn ordinal_of(pick: impl Fn(&super::Walk) -> bool) -> u32 {
    let place = TABLE
        .iter()
        .flat_map(|listed| listed.walks.iter())
        .position(pick)
        .unwrap();
    u32::try_from(place).unwrap()
}

/// A walk whose ray the walk copies from scalar registers has its query
/// read those registers at E in place of the copies.
#[test]
fn copied_rays_are_read_from_their_scalars() {
    let ordinal = ordinal_of(|held| !held.copies.is_empty());
    let held = walk(ordinal).unwrap();
    let step = QueryOp {
        step: Step::Query,
        walk: ordinal,
        spare: 96,
        fields: 102,
        target: 0,
    };
    let op = step.op(held.entry, false);
    let read = |register: Register| op.reads.iter().any(|&(read, _)| read == register);
    for &(vgpr, sgpr) in held.copies {
        assert!(read(Register::scalar(u16::from(sgpr))));
        assert!(!read(vector(vgpr)));
        assert_eq!(held.ray_register(vgpr), Register::scalar(u16::from(sgpr)));
    }
    for &vgpr in &held.ray {
        assert!(read(held.ray_register(vgpr)));
    }
}

/// A body's scalar registers are its candidate registers too: the
/// candidate step writes them without reading what they held, and only
/// a walk of the 32-bit form has them.
#[test]
fn candidate_steps_write_body_scalars() {
    let ordinal = ordinal_of(|held| {
        held.body
            .as_ref()
            .is_some_and(|body| !body.scalars.is_empty())
    });
    let held = walk(ordinal).unwrap();
    let body = held.body.as_ref().unwrap();
    assert!(held.bottom.is_some());
    let step = QueryOp {
        step: Step::Candidate,
        walk: ordinal,
        spare: 96,
        fields: 102,
        target: 0,
    };
    let op = step.op(body.c, false);
    for &(sgpr, _) in body.scalars {
        let register = Register::scalar(u16::from(sgpr));
        assert!(op.writes.iter().any(|&(written, _)| written == register));
        assert!(!op.reads.iter().any(|&(read, _)| read == register));
        assert!(held.candidate(register));
    }
    for listed in TABLE {
        for held in listed.walks {
            if let Some(body) = &held.body
                && !body.scalars.is_empty()
            {
                assert!(held.bottom.is_some(), "{:016x}", listed.key);
            }
        }
    }
}

/// The ray flag that skips opaque triangles, which no listed walk takes.
const CULL_OPAQUE: u32 = 0x40;

/// The queries of the programs whose walks of candidates not opaque hang
/// the card take every triangle as opaque with the switch on, never with
/// a second flag of opacity, a query that culls triangles not opaque
/// keeping its own; every other query, and every query with the switch
/// off, keeps its walk's flags.
#[test]
fn opaque_queries_take_one_flag_of_opacity() {
    let opacity = FORCE_OPAQUE | FORCE_NON_OPAQUE | CULL_OPAQUE | CULL_NON_OPAQUE;
    let mut ordinal = 0_u32;
    let mut forced = 0;
    for listed in TABLE {
        let named = OPAQUE.contains(&listed.key);
        for held in listed.walks {
            let flags = query_flags(ordinal, held.flags, true);
            assert_eq!(query_flags(ordinal, held.flags, false), held.flags);
            assert!((flags & opacity).count_ones() <= 1, "{:016x}", listed.key);
            if named && held.flags & CULL_NON_OPAQUE == 0 {
                assert_eq!(flags, (held.flags & !FORCE_NON_OPAQUE) | FORCE_OPAQUE);
                forced += 1;
            } else {
                assert_eq!(flags, held.flags, "{:016x}", listed.key);
            }
            ordinal += 1;
        }
    }
    assert!(forced > 0);
    for key in OPAQUE {
        assert!(listed(*key), "{key:016x}");
    }
}

/// The rooted list names the programs the table lists first, in its
/// order, and none after them: those keep their walks' roots unless the
/// lift is on, so ray tracing off translates them as before.
#[test]
fn programs_listed_later_keep_their_roots() {
    let first: Vec<u64> = TABLE
        .iter()
        .take(ROOTED.len())
        .map(|listed| listed.key)
        .collect();
    assert_eq!(first, ROOTED);
    assert!(TABLE.len() > ROOTED.len());
}

/// A whole query of a walk without a body that has field loads after X
/// writes the committed field registers and the committed view besides
/// its outputs, as a body's committed step does, and reads the entry
/// values of the outputs it keeps on a miss; one without field loads
/// writes its outputs alone.
#[test]
fn whole_queries_fill_the_fields_their_loads_read() {
    let loaded = ordinal_of(|held| held.body.is_none() && !held.loads.is_empty());
    let step = QueryOp {
        step: Step::Query,
        walk: loaded,
        spare: 64,
        fields: 70,
        target: 0,
    };
    let (reads, writes) = step.effects(false);
    let held = walk(loaded).unwrap();
    for register in step
        .committed_fields()
        .into_iter()
        .chain([step.committed_view()])
    {
        assert!(writes.contains(&register));
    }
    for &(output, meaning) in held.outputs {
        assert!(writes.contains(&vector(output)));
        if matches!(
            meaning,
            Meaning::HitKind | Meaning::WeightI | Meaning::WeightJ
        ) {
            assert!(reads.contains(&vector(output)));
        }
    }
    let bare = ordinal_of(|held| held.body.is_none() && held.loads.is_empty());
    let step = QueryOp { walk: bare, ..step };
    let outputs: Vec<Register> = walk(bare)
        .unwrap()
        .outputs
        .iter()
        .map(|&(output, _)| vector(output))
        .collect();
    assert_eq!(step.effects(false).1, outputs);
}

/// A walk that takes each lane's ray flags from a register reads it with
/// the ray in the step that traces, and its query is made without an
/// opacity flag, which a lane may name; every other walk's query is made
/// with the flags it traces with.
#[test]
fn lane_flags_are_read_with_the_ray() {
    let mut ordinal = 0_u32;
    let mut taken = 0;
    for listed in TABLE {
        for held in listed.walks {
            let made = made_flags(ordinal, held.flags, true);
            let traced = query_flags(ordinal, held.flags, true);
            if let Some(vgpr) = held.lane_flags {
                taken += 1;
                assert_eq!(made, traced & !OPACITY);
                let step = QueryOp {
                    step: if held.body.is_some() {
                        Step::Trace
                    } else {
                        Step::Query
                    },
                    walk: ordinal,
                    spare: 64,
                    fields: 70,
                    target: 0,
                };
                assert!(step.operand_reads(false).contains(&vector(vgpr)));
            } else {
                assert_eq!(made, traced);
            }
            ordinal += 1;
        }
    }
    assert!(taken > 0);
}

/// A body that takes a candidate's face from a register's sign and the
/// instance's winding bit from a scalar register has both written by its
/// candidate step, the scalar alike in every lane.
#[test]
fn candidate_steps_write_the_face_and_winding() {
    let facing = ordinal_of(|held| {
        held.body.as_ref().is_some_and(|body| {
            body.candidates
                .iter()
                .any(|&(_, meaning)| meaning == Meaning::Facing)
        })
    });
    let held = walk(facing).unwrap();
    let body = held.body.as_ref().unwrap();
    let step = QueryOp {
        step: Step::Candidate,
        walk: facing,
        spare: 64,
        fields: 70,
        target: 0,
    };
    let (_, writes) = step.effects(false);
    for &(register, meaning) in body.candidates {
        if meaning == Meaning::Facing {
            assert!(writes.contains(&vector(register)));
        }
    }
    for &(register, meaning) in body.scalars {
        if meaning == Meaning::Zero {
            assert!(writes.contains(&Register::scalar(u16::from(register))));
        }
    }
    assert!(meanings(held).is_ok());
}
