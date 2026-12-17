//! Tests of the lift's table and query steps.

use super::checks::meanings;
use super::checks::spare_blocks;
use super::query::{LANE_VIEW, QueryOp, Step};
use super::table::{OPAQUE, RELOADS, ROOTED, SEE_THROUGH, STEPS, SWITCHED, TABLE};
use super::{
    COMMITTED_FIELDS, CULL_BACK_FACING_TRIANGLES, CULL_FRONT_FACING_TRIANGLES, CULL_NON_OPAQUE,
    FIELD_REGISTERS, FORCE_NON_OPAQUE, FORCE_OPAQUE, Lift, Lifted, Meaning, OPACITY,
    SKIP_PROCEDURAL_PRIMITIVES, SPARES, STEP, STRUCTURE_VIEWS, SeeThrough, Steps, bound_flags,
    bounded, capped, first_ordinal, group, group_view, key, keys, listed, made_flags,
    program_views, query_flags, step_flags, stepped, taken, vector, view_slot, viewed, walk,
};
use crate::emit::switches::{LadderSwitches, host_float};
use crate::emit::translate::{Options, translate_lifted};
use crate::isa::effects::Register;
use crate::lower::options::{HostFacts, LowerSwitches};

/// Every listed walk gives what its query can give, and the walks of each
/// group name the next round to the first, a walk of a pair the other.
#[test]
fn listed_walks_give_what_queries_can() {
    for listed in TABLE {
        for (place, held) in listed.walks.iter().enumerate() {
            assert_eq!(meanings(held), Ok(()), "{:016x} walk {place}", listed.key);
            let members = group(listed.walks, place);
            if let Some(next) = held.pair {
                assert_ne!(next, place);
                assert_eq!(members[1], next);
                let last = *members.last().unwrap();
                assert_eq!(listed.walks[last].pair, Some(place));
            } else {
                assert_eq!(members, [place]);
            }
        }
        assert!(program_views(listed).len() <= STRUCTURE_VIEWS as usize);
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

/// Walks share a structure register exactly when they trace one view, a
/// load of a view again standing for the earlier load of it, ordinals count
/// through the table, and a walk of a group knows the one other view its
/// group's walks trace.
#[test]
fn views_take_registers_in_order() {
    let mut ordinal = 0;
    for listed in TABLE {
        let views = program_views(listed);
        let first = ordinal;
        for (place, held) in listed.walks.iter().enumerate() {
            let slot = view_slot(ordinal).unwrap();
            assert_eq!(views[slot as usize], viewed(listed.key, held.view));
            assert_eq!(walk(ordinal).map(|found| found.entry), Some(held.entry));
            let mut others: Vec<u32> = group(listed.walks, place)
                .into_iter()
                .map(|member| view_slot(first + u32::try_from(member).unwrap()).unwrap())
                .filter(|&view| view != slot)
                .collect();
            others.dedup();
            let other = (others.len() == 1).then(|| others[0]);
            assert_eq!(group_view(ordinal), other);
            ordinal += 1;
        }
    }
    assert_eq!(walk(ordinal).map(|found| found.entry), None);
}

/// A program's loads of a view again each name an earlier load of its
/// walks' views, which is no load again itself, and the reload list names
/// listed programs once each.
#[test]
fn reloads_name_earlier_views() {
    for (place, &(key, pairs)) in RELOADS.iter().enumerate() {
        assert!(RELOADS[..place].iter().all(|&(other, _)| other != key));
        let listed = TABLE.iter().find(|listed| listed.key == key).unwrap();
        for &(again, earlier) in pairs {
            assert!(earlier < again, "{key:016x} {again:#x}");
            assert!(listed.walks.iter().any(|held| held.view == again));
            assert!(listed.walks.iter().any(|held| held.view == earlier));
            assert!(pairs.iter().all(|&(other, _)| other != earlier));
        }
    }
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
        stepped: false,
        capped: false,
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
        stepped: false,
        capped: false,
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
        stepped: false,
        capped: false,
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
/// the card take every triangle as opaque with the switch on and no
/// program skipping them, never with a second flag of opacity, a query
/// that culls triangles not opaque keeping its own; every other query,
/// and every query with the switch off, keeps its walk's flags.
#[test]
fn opaque_queries_take_one_flag_of_opacity() {
    let opacity = FORCE_OPAQUE | FORCE_NON_OPAQUE | CULL_OPAQUE | CULL_NON_OPAQUE;
    let mut ordinal = 0_u32;
    let mut forced = 0;
    for listed in TABLE {
        let named = OPAQUE.contains(&listed.key);
        for held in listed.walks {
            let flags = query_flags(ordinal, held.flags, true, SeeThrough::NONE);
            assert_eq!(
                query_flags(ordinal, held.flags, false, SeeThrough::NONE),
                held.flags
            );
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

/// The ray flag that skips triangles, which no listed walk takes.
const SKIP_TRIANGLES: u32 = 0x100;

/// Whether D3D12 takes `flags` for a query: at most one flag of a
/// triangle's opacity, one of culling either face and skipping triangles,
/// and one of skipping triangles and skipping procedural primitives.
fn d3d12_takes(flags: u32) -> bool {
    let faces = CULL_BACK_FACING_TRIANGLES | CULL_FRONT_FACING_TRIANGLES | SKIP_TRIANGLES;
    let skips = SKIP_TRIANGLES | SKIP_PROCEDURAL_PRIMITIVES;
    [OPACITY, faces, skips]
        .iter()
        .all(|&group| (flags & group).count_ones() <= 1)
}

/// With the opaque switch on, the walks with a body of the programs the
/// see-through switch holds by default skip the triangles not opaque, each
/// keeping its other flags, its culling of faces among them, with no flag
/// taking every triangle as opaque; their walks without a body, which
/// split their candidates by facing, still take every triangle as opaque,
/// and every walk of another program traces as with no program held. With
/// the opaque switch off every walk keeps its flags. D3D12 takes every
/// query's flags, and a walk not taking each lane's flags makes its query
/// with the flags it traces with.
#[test]
fn see_through_walks_skip_triangles_not_opaque() {
    let held = SeeThrough::default();
    let (mut ordinal, mut skipping, mut split) = (0_u32, Vec::new(), 0);
    for listed in TABLE {
        let named = SEE_THROUGH.contains(&listed.key);
        for walked in listed.walks {
            let flags = query_flags(ordinal, walked.flags, true, held);
            let forced = query_flags(ordinal, walked.flags, true, SeeThrough::NONE);
            let off = query_flags(ordinal, walked.flags, false, held);
            assert_eq!(off, walked.flags, "{:016x}", listed.key);
            assert!(d3d12_takes(flags), "{:016x}: {flags:#x}", listed.key);
            if walked.lane_flags.is_none() {
                assert_eq!(made_flags(ordinal, walked.flags, true, held), flags);
            }
            match (named, walked.body.is_some()) {
                (true, true) => {
                    assert_eq!(flags, (walked.flags & !OPACITY) | CULL_NON_OPAQUE);
                    assert_eq!(flags & !OPACITY, walked.flags & !OPACITY);
                    assert_eq!(flags & FORCE_OPAQUE, 0);
                    assert_eq!(forced & FORCE_OPAQUE, FORCE_OPAQUE);
                    skipping.push(listed.key);
                }
                (true, false) => {
                    assert_eq!(flags, forced);
                    assert_eq!(flags & FORCE_OPAQUE, FORCE_OPAQUE);
                    assert!(walked.front_distance().is_some());
                    split += 1;
                }
                (false, _) => assert_eq!(flags, forced, "{:016x}", listed.key),
            }
            ordinal += 1;
        }
    }
    for key in SEE_THROUGH {
        assert!(OPAQUE.contains(key) && skipping.contains(key), "{key:016x}");
    }
    assert_eq!((skipping.len(), split), (12, 2));
}

/// The see-through switch unset holds its default programs; set, the
/// programs of the opaque list whose keys it names, 16 hex digits each,
/// commas between, case and spaces around each aside, other words and the
/// keys of programs off that list left out, so `0` holds none.
#[test]
fn see_through_reads_program_keys() {
    assert_eq!(SeeThrough::parse(None), SeeThrough::default());
    for key in OPAQUE {
        let held = SeeThrough::default().holds(*key);
        assert_eq!(held, SEE_THROUGH.contains(key), "{key:016x}");
    }
    let probe_shadows = 0xf607_780a_a8e5_02d0;
    assert!(listed(probe_shadows) && !OPAQUE.contains(&probe_shadows));
    for text in ["0", "", "none", "1", "41d943415588", "f607780aa8e502d0"] {
        assert_eq!(SeeThrough::parse(Some(text)), SeeThrough::NONE, "{text}");
    }
    let named = SeeThrough::parse(Some(
        " 41D9434155880E8A ,other,f22a76fcb967ee59,f607780aa8e502d0",
    ));
    let (reflections, probes) = (0x41d9_4341_5588_0e8a, 0xf22a_76fc_b967_ee59);
    assert_eq!(named, SeeThrough::of([reflections, probes]));
    assert!(named.holds(reflections) && named.holds(probes));
    assert!(!named.holds(0x6d7f_e774_5ab9_c6d8) && !named.holds(probe_shadows));
}

/// The grid gather lighting see-through surfaces, whose stepped bodies read
/// no lane but their own.
const GRID_GATHER: u64 = 0x36f0_4a4e_d0ad_1d9b;

/// The programs the see-through switch holds by default, read from the
/// game's archive and translated for a card of 32-lane waves without the
/// switch of candidate walks, lift every walk and lower to programs the
/// validator takes, with the switch's default stepping and skipping and
/// with it at `0`, the three differing;
/// stepping with the bodies' first-lane reads giving the first lane's
/// value, the reflections' two V-buffers, whose bodies read the buffer of
/// their triangles' texture coordinates so, lower otherwise, and the grid
/// gather, whose bodies read no lane but their own, the same. Skipped
/// without `RAVANA_GAME_DIR`.
#[test]
fn see_through_programs_lift_and_validate() {
    let Some(archive) = crate::pack::tests::game_archive() else {
        return;
    };
    let found: std::collections::BTreeMap<u64, Vec<u8>> = crate::archive::records(&archive)
        .filter_map(|record| record.unpack().ok())
        .map(|data| (key(&data), data))
        .filter(|(short, _)| SEE_THROUGH.contains(short))
        .collect();
    assert_eq!(found.len(), SEE_THROUGH.len());
    let host = HostFacts {
        float_forms: host_float(None),
        widest_wave: 32,
        ..HostFacts::default()
    };
    for (short, data) in found {
        let walks = TABLE
            .iter()
            .find(|entry| entry.key == short)
            .map(|entry| u32::try_from(entry.walks.len()).unwrap());
        let made = |see_through, see_through_steps, steps_own_lanes| {
            let options = Options {
                host,
                switches: LowerSwitches {
                    candidates: false,
                    see_through,
                    see_through_steps,
                    steps_own_lanes,
                    ..LowerSwitches::default()
                },
                ladder: LadderSwitches::default(),
            };
            let program = translate_lifted(&data, &options, Lift::On).0.unwrap();
            assert_eq!(program.lift, walks.map(Lifted::Walks), "{short:016x}");
            crate::dxil::tests::signed(&program.finished.container)
        };
        let stepping = made(SeeThrough::default(), true, true);
        let skipping = made(SeeThrough::default(), false, true);
        let forced = made(SeeThrough::NONE, true, true);
        assert_ne!(stepping, skipping, "{short:016x}");
        assert_ne!(stepping, forced, "{short:016x}");
        assert_ne!(skipping, forced, "{short:016x}");
        assert_eq!(forced, made(SeeThrough::NONE, false, true), "{short:016x}");
        let first_lanes = made(SeeThrough::default(), true, false);
        assert_eq!(
            first_lanes == stepping,
            short == GRID_GATHER,
            "{short:016x}"
        );
        assert_eq!(
            skipping,
            made(SeeThrough::default(), false, false),
            "{short:016x}"
        );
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
        stepped: false,
        capped: false,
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
            let made = made_flags(ordinal, held.flags, true, SeeThrough::default());
            let traced = query_flags(ordinal, held.flags, true, SeeThrough::default());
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
                    stepped: false,
                    capped: false,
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
        stepped: false,
        capped: false,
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

/// With the opaque switch on and the default programs, the walks with a
/// body that take every triangle as not opaque of the four programs the
/// steps switch holds step through their candidates, twenty in all, each
/// of the 64-bit form, its lanes naming no flags of their own, and traced
/// with every triangle opaque and no other flag; none with the switch
/// holding none, with the opaque switch off, or, with the see-through
/// programs skipping, for a program the see-through switch holds, whose
/// walks skip triangles not opaque instead. The grid gather, named by the
/// steps switch, steps through its walks of every triangle only once the
/// see-through switch lets it go.
#[test]
fn stepped_walks_are_the_gathers_walks_of_every_triangle() {
    let held = Steps::default();
    let (mut ordinal, mut stepping) = (0_u32, 0);
    for listed in TABLE {
        for walked in listed.walks {
            let steps = stepped(ordinal, true, SeeThrough::default(), held, (false, false));
            let wanted = STEPS.contains(&listed.key)
                && walked.body.is_some()
                && walked.flags & FORCE_NON_OPAQUE != 0;
            assert_eq!(steps, wanted, "{:016x}, ordinal {ordinal}", listed.key);
            if steps {
                stepping += 1;
                assert!(walked.bottom.is_none() && walked.lane_flags.is_none());
                assert_eq!(step_flags(walked.flags), FORCE_OPAQUE);
                assert!(d3d12_takes(step_flags(walked.flags)));
            }
            assert!(!stepped(
                ordinal,
                false,
                SeeThrough::default(),
                held,
                (false, false)
            ));
            assert!(!stepped(
                ordinal,
                true,
                SeeThrough::default(),
                Steps::NONE,
                (false, false)
            ));
            let seen_through = SeeThrough::of(STEPS.iter().copied());
            assert!(!stepped(ordinal, true, seen_through, held, (false, false)));
            ordinal += 1;
        }
    }
    assert_eq!(stepping, 20);
    let grid = 0x36f0_4a4e_d0ad_1d9b;
    let walks = TABLE
        .iter()
        .find(|listed| listed.key == grid)
        .unwrap()
        .walks;
    for (place, walked) in (first_ordinal(grid)..).zip(walks) {
        assert!(!stepped(
            place,
            true,
            SeeThrough::default(),
            Steps::of([grid]),
            (false, false)
        ));
        assert_eq!(
            stepped(
                place,
                true,
                SeeThrough::NONE,
                Steps::of([grid]),
                (false, false)
            ),
            walked.flags & FORCE_NON_OPAQUE != 0
        );
    }
}

/// With the see-through programs stepping, every walk of the three
/// programs the see-through switch holds by default steps besides the
/// gathers' walks of every triangle: the grid gather's walks of every
/// triangle as the gathers' do, the walks with a body that cull back faces
/// and keep each triangle's own opacity bounded by the nearest opaque
/// triangle, found culling the triangles not opaque, and the two far walks
/// splitting every triangle by facing; their steps' queries take every
/// triangle as opaque and keep their culling of faces, and D3D12 takes
/// every flag they trace with. None of them with the opaque switch off,
/// with the see-through switch holding none, or with the see-through
/// programs skipping.
#[test]
fn see_through_walks_step_with_their_own_opacity() {
    let (mut stepping, mut bounded_walks, mut split) = (0, 0, 0);
    for listed in TABLE {
        let through = SEE_THROUGH.contains(&listed.key);
        for (place, walked) in (first_ordinal(listed.key)..).zip(listed.walks) {
            let steps = stepped(
                place,
                true,
                SeeThrough::default(),
                Steps::default(),
                (true, false),
            );
            let gathers = STEPS.contains(&listed.key)
                && walked.body.is_some()
                && walked.flags & FORCE_NON_OPAQUE != 0;
            assert_eq!(steps, through || gathers, "{:016x} {place}", listed.key);
            if !through {
                continue;
            }
            stepping += 1;
            for (opaque, held, seen) in [
                (false, SeeThrough::default(), true),
                (true, SeeThrough::NONE, true),
                (true, SeeThrough::default(), false),
            ] {
                assert!(!stepped(place, opaque, held, Steps::NONE, (seen, false)));
            }
            let traced = step_flags(walked.flags);
            assert!(d3d12_takes(traced));
            assert_eq!(traced & OPACITY, FORCE_OPAQUE);
            assert_eq!(traced & !OPACITY, walked.flags & !OPACITY);
            match walked.body {
                Some(_) if bounded(walked.flags) => {
                    assert_eq!(walked.flags, CULL_BACK_FACING_TRIANGLES);
                    let bound = bound_flags(walked.flags);
                    assert_eq!(bound, CULL_BACK_FACING_TRIANGLES | CULL_NON_OPAQUE);
                    assert!(d3d12_takes(bound));
                    bounded_walks += 1;
                }
                Some(_) => assert_eq!(walked.flags & OPACITY, FORCE_NON_OPAQUE),
                None => {
                    assert_eq!(walked.flags, FORCE_NON_OPAQUE);
                    assert!(walked.front_distance().is_some());
                    split += 1;
                }
            }
        }
    }
    assert_eq!((stepping, bounded_walks, split), (14, 9, 2));
}

/// With the bounded switch, the walks with a body that cull back faces
/// and keep each triangle's own opacity of the programs the steps switch
/// holds step too, bounded by the nearest opaque triangle: the screen
/// probes' three walks of their near and far structures and the other
/// build's one; every other walk steps as without it. Their steps take
/// every triangle as opaque and keep the culling of back faces, the bound
/// culls the triangles not opaque, and D3D12 takes both. None with the
/// switch off, with the steps switch holding none, or with the opaque
/// switch off.
#[test]
fn the_screen_probes_walks_step_bounded() {
    let screen_probes = [0xf22a_76fc_b967_ee59_u64, 0x9ac4_b1d1_24bf_5473];
    let mut bounded_walks = Vec::new();
    for listed in TABLE {
        for (place, walked) in (first_ordinal(listed.key)..).zip(listed.walks) {
            let with = stepped(
                place,
                true,
                SeeThrough::default(),
                Steps::default(),
                (true, true),
            );
            let without = stepped(
                place,
                true,
                SeeThrough::default(),
                Steps::default(),
                (true, false),
            );
            let own = STEPS.contains(&listed.key)
                && walked.body.is_some()
                && bounded(walked.flags)
                && walked.bottom.is_none()
                && walked.lane_flags.is_none();
            assert_eq!(with, without || own, "{:016x} {place}", listed.key);
            if !own {
                continue;
            }
            assert!(!without, "{:016x} {place}", listed.key);
            bounded_walks.push((listed.key, walked.entry));
            assert_eq!(walked.flags, CULL_BACK_FACING_TRIANGLES);
            let traced = step_flags(walked.flags);
            assert_eq!(traced, CULL_BACK_FACING_TRIANGLES | FORCE_OPAQUE);
            let bound = bound_flags(walked.flags);
            assert_eq!(bound, CULL_BACK_FACING_TRIANGLES | CULL_NON_OPAQUE);
            assert!(d3d12_takes(traced) && d3d12_takes(bound));
            for (opaque, held) in [(true, Steps::NONE), (false, Steps::default())] {
                assert!(!stepped(
                    place,
                    opaque,
                    SeeThrough::default(),
                    held,
                    (true, true)
                ));
            }
        }
    }
    assert_eq!(
        bounded_walks,
        [
            (screen_probes[0], 0x8b0),
            (screen_probes[0], 0x1738),
            (screen_probes[0], 0x22e8),
            (screen_probes[1], 0x8d0),
        ]
    );
}

/// A stepped walk's steps read back with their mark, which an unstepped
/// step's dwords never hold; its trace, head and commit read and write its
/// step word, among its spares past the committed fields and their view,
/// besides what an unstepped step does, and its other steps do as an
/// unstepped walk's.
#[test]
fn stepped_steps_keep_a_step_word() {
    let ordinal = first_ordinal(0x3592_426e_3e91_42d8);
    let steps = [
        Step::Init,
        Step::Trace,
        Step::Proceed,
        Step::Candidate,
        Step::Commit,
        Step::Committed,
    ];
    for step in steps {
        let plain = QueryOp {
            step,
            walk: ordinal,
            spare: 64,
            fields: 70,
            target: 0,
            stepped: false,
            capped: false,
        };
        let marked = QueryOp {
            stepped: true,
            ..plain
        };
        assert_eq!(QueryOp::of(&marked.op(0x1494, false)), Some(marked));
        let op = plain.op(0x1494, false);
        assert_eq!(QueryOp::of(&op), Some(plain));
        assert_eq!(op.machine.words()[4] >> 24, 0);
        let word = marked.step_word();
        assert_eq!(word, vector(64 + STEP));
        let (reads, writes) = plain.effects(false);
        let (marked_reads, marked_writes) = marked.effects(false);
        if matches!(step, Step::Trace | Step::Proceed | Step::Commit) {
            assert_eq!(marked_writes, [writes, vec![word]].concat(), "{step:?}");
            assert!(marked_reads.contains(&word), "{step:?}");
            let others: Vec<Register> = marked_reads
                .into_iter()
                .filter(|&read| read != word)
                .collect();
            assert_eq!(others, reads, "{step:?}");
        } else {
            assert_eq!((marked_reads, marked_writes), (reads, writes), "{step:?}");
        }
    }
}

/// The steps switch unset holds its default programs, all on the opaque
/// list; set, the programs of that list whose keys it names, 16 hex
/// digits each, commas between, case and spaces around each aside, other
/// words and the keys of programs off that list left out, so `0` holds
/// none.
#[test]
fn steps_read_program_keys() {
    assert_eq!(Steps::parse(None), Steps::default());
    for key in OPAQUE {
        assert_eq!(
            Steps::default().holds(*key),
            STEPS.contains(key),
            "{key:016x}"
        );
    }
    for key in STEPS {
        assert!(OPAQUE.contains(key), "{key:016x}");
    }
    for text in ["0", "", "none", "3592426e3e91", "f607780aa8e502d0"] {
        assert_eq!(Steps::parse(Some(text)), Steps::NONE, "{text}");
    }
    let named = Steps::parse(Some(" 3592426E3E9142D8 ,f607780aa8e502d0,other"));
    assert_eq!(named, Steps::of([0x3592_426e_3e91_42d8]));
    assert!(!named.holds(0xb58e_b3ca_6ee4_6427));
}

/// The programs the steps switch holds by default, read from the game's
/// archive and translated for a card of 32-lane waves without the switch
/// of candidate walks, lift every walk and lower to programs the validator
/// takes with the switch's default and at
/// `0`, the two differing; the reflections' V-buffer, which it does not
/// hold, lowers to the same bytes either way. With the bounded switch at
/// `0` the screen probes' two programs lower otherwise than with it on,
/// their walks culling back faces taking every triangle as opaque, and
/// the two gathers to the same bytes, as they have no such walk. Their
/// stepped bodies read no lane but their own, so they lower the same with
/// those bodies' first-lane reads giving the first lane's value, where
/// the V-buffer's do not. Skipped without `RAVANA_GAME_DIR`.
#[test]
fn stepped_programs_lift_and_validate() {
    let Some(archive) = crate::pack::tests::game_archive() else {
        return;
    };
    let unheld = 0x6d7f_e774_5ab9_c6d8;
    let found: std::collections::BTreeMap<u64, Vec<u8>> = crate::archive::records(&archive)
        .filter_map(|record| record.unpack().ok())
        .map(|data| (key(&data), data))
        .filter(|(short, _)| STEPS.contains(short) || *short == unheld)
        .collect();
    assert_eq!(found.len(), STEPS.len() + 1);
    let host = HostFacts {
        float_forms: host_float(None),
        widest_wave: 32,
        ..HostFacts::default()
    };
    for (short, data) in found {
        let walks = TABLE
            .iter()
            .find(|entry| entry.key == short)
            .map(|entry| u32::try_from(entry.walks.len()).unwrap());
        let made = |steps, (steps_bounded, steps_own_lanes)| {
            let options = Options {
                host,
                switches: LowerSwitches {
                    candidates: false,
                    steps,
                    steps_bounded,
                    steps_own_lanes,
                    ..LowerSwitches::default()
                },
                ladder: LadderSwitches::default(),
            };
            let program = translate_lifted(&data, &options, Lift::On).0.unwrap();
            assert_eq!(program.lift, walks.map(Lifted::Walks), "{short:016x}");
            crate::dxil::tests::signed(&program.finished.container)
        };
        let (on, off) = (
            made(Steps::default(), (true, true)),
            made(Steps::NONE, (true, true)),
        );
        let forced = made(Steps::default(), (false, true));
        if short == unheld {
            assert_eq!(on, off, "{short:016x}");
            assert_eq!(on, forced, "{short:016x}");
        } else {
            assert_ne!(on, off, "{short:016x}");
            let screen_probes = [0xf22a_76fc_b967_ee59, 0x9ac4_b1d1_24bf_5473];
            assert_eq!(on != forced, screen_probes.contains(&short), "{short:016x}");
        }
        let first_lanes = made(Steps::default(), (true, false));
        assert_eq!(first_lanes == on, short != unheld, "{short:016x}");
    }
}

/// With the switch of candidate walks, the walks capped are those whose
/// queries decide candidates: every walk with a body and every walk without
/// one that splits its candidates by facing, 362 through the table; none
/// without the switch. Under the default switches no query is made opaque
/// and no walk steps, whatever the opaque, see-through and steps switches
/// say: each traces with its walk's own flags, which D3D12 takes.
#[test]
fn capped_walks_trace_with_their_own_flags() {
    let switches = LowerSwitches::default();
    let opaque = switches.opaque_queries();
    assert!(switches.candidates && switches.opaque_rays && !opaque);
    let held_steps = (switches.see_through_steps, switches.steps_bounded);
    let (mut ordinal, mut capping) = (0_u32, 0);
    for listed in TABLE {
        for held in listed.walks {
            let decides = held.body.is_some() || held.front_distance().is_some();
            assert_eq!(
                capped(ordinal, true),
                decides,
                "{:016x} {ordinal}",
                listed.key
            );
            assert!(!capped(ordinal, false));
            let traced = query_flags(ordinal, held.flags, opaque, switches.see_through);
            assert_eq!(traced, held.flags, "{:016x} {ordinal}", listed.key);
            assert!(d3d12_takes(traced), "{:016x}: {traced:#x}", listed.key);
            assert!(!stepped(
                ordinal,
                opaque,
                switches.see_through,
                switches.steps,
                held_steps
            ));
            capping += usize::from(decides);
            ordinal += 1;
        }
    }
    assert_eq!(capping, 362);
}

/// A capped walk's steps read back with their mark, apart from a stepped
/// walk's and with it; its trace and head read and write its step word,
/// the count of its candidates, besides what an uncapped step does, and its
/// other steps do as an uncapped walk's. A capped whole query counts in a
/// loop of its own and writes no step word.
#[test]
fn capped_steps_keep_a_count() {
    let ordinal = first_ordinal(0x3592_426e_3e91_42d8);
    let steps = [
        Step::Init,
        Step::Trace,
        Step::Proceed,
        Step::Candidate,
        Step::Commit,
        Step::Committed,
    ];
    for step in steps {
        let plain = QueryOp {
            step,
            walk: ordinal,
            spare: 64,
            fields: 70,
            target: 0,
            stepped: false,
            capped: false,
        };
        let marked = QueryOp {
            capped: true,
            ..plain
        };
        let op = marked.op(0x1494, false);
        assert_eq!(QueryOp::of(&op), Some(marked));
        assert_ne!(op.machine.words(), plain.op(0x1494, false).machine.words());
        let both = QueryOp {
            stepped: true,
            ..marked
        };
        assert_eq!(QueryOp::of(&both.op(0x1494, false)), Some(both));
        let word = marked.step_word();
        assert_eq!(word, vector(64 + STEP));
        let (reads, writes) = plain.effects(false);
        let (marked_reads, marked_writes) = marked.effects(false);
        if matches!(step, Step::Trace | Step::Proceed) {
            assert_eq!(marked_writes, [writes, vec![word]].concat(), "{step:?}");
            assert!(marked_reads.contains(&word), "{step:?}");
            let others: Vec<Register> = marked_reads
                .into_iter()
                .filter(|&read| read != word)
                .collect();
            assert_eq!(others, reads, "{step:?}");
        } else {
            assert_eq!((marked_reads, marked_writes), (reads, writes), "{step:?}");
        }
    }
    let split = ordinal_of(|held| held.front_distance().is_some());
    let whole = QueryOp {
        step: Step::Query,
        walk: split,
        spare: 64,
        fields: 70,
        target: 0,
        stepped: false,
        capped: true,
    };
    assert_eq!(QueryOp::of(&whole.op(0x4d20, false)), Some(whole));
    assert_eq!(
        whole.effects(false),
        QueryOp {
            capped: false,
            ..whole
        }
        .effects(false)
    );
}

/// Every listed program found in the game's archive, translated for a card
/// of 32-lane waves with the switch of candidate walks, lifts as it does
/// without it, but for those [`SWITCHED`] lists, which keep their walks
/// without it, and every program lifted lowers to one the validator takes;
/// a lifted program holding a walk the switch caps, or one of those, lowers
/// otherwise than with the switch at `0`, every other the same. The eleven
/// programs whose queries were made opaque are among those lifted. Skipped
/// without `RAVANA_GAME_DIR`.
#[test]
fn capped_programs_lift_and_validate() {
    let Some(archive) = crate::pack::tests::game_archive() else {
        return;
    };
    let found: std::collections::BTreeMap<u64, Vec<u8>> = crate::archive::records(&archive)
        .filter_map(|record| record.unpack().ok())
        .map(|data| (key(&data), data))
        .filter(|(short, _)| listed(*short))
        .collect();
    let host = HostFacts {
        float_forms: host_float(None),
        widest_wave: 32,
        ..HostFacts::default()
    };
    let made = |data: &[u8], candidates| {
        let options = Options {
            host,
            switches: LowerSwitches {
                candidates,
                ..LowerSwitches::default()
            },
            ladder: LadderSwitches::default(),
        };
        translate_lifted(data, &options, Lift::On).0.unwrap()
    };
    let mut lifted = Vec::new();
    for (&short, data) in &found {
        let walks = TABLE
            .iter()
            .find(|entry| entry.key == short)
            .map_or(0, |entry| entry.walks.len());
        let holds = (first_ordinal(short)..)
            .take(walks)
            .any(|ordinal| capped(ordinal, true));
        let (on, off) = (made(data, true), made(data, false));
        let switched = SWITCHED.contains(&short);
        if switched {
            assert_eq!(off.lift, None, "{short:016x}");
        } else {
            assert_eq!(on.lift, off.lift, "{short:016x}");
        }
        let whole = matches!(on.lift, Some(Lifted::Walks(_)));
        if whole {
            lifted.push(short);
        }
        let [on, off] =
            [on, off].map(|program| crate::dxil::tests::signed(&program.finished.container));
        assert_eq!(on != off, whole && (holds || switched), "{short:016x}");
    }
    for key in OPAQUE {
        assert!(lifted.contains(key), "{key:016x}");
    }
}

/// The programs the switch of the traced shadows and V-buffers covers are
/// listed, each named once, and taken only while that switch and the switch
/// of candidate walks are on; every other listed program is taken whatever
/// they say.
#[test]
fn switched_programs_need_their_switches() {
    let on = LowerSwitches::default();
    let off = LowerSwitches {
        lift_traces: false,
        ..LowerSwitches::default()
    };
    let uncapped = LowerSwitches {
        candidates: false,
        ..LowerSwitches::default()
    };
    for (place, &short) in SWITCHED.iter().enumerate() {
        assert!(listed(short), "{short:016x}");
        assert!(!SWITCHED[..place].contains(&short));
        assert!(taken(short, &on));
        assert!(!taken(short, &off));
        assert!(!taken(short, &uncapped));
    }
    for short in keys().filter(|short| !SWITCHED.contains(short)) {
        assert!(taken(short, &on) && taken(short, &off) && taken(short, &uncapped));
    }
    assert_eq!(SWITCHED.len(), 24);
}

/// Each listed walk's spares and committed fields: below 256 for every
/// walk of every listed program whose own registers end at 128; a set of
/// [`SPARES`] for each walk where they fit, a group's walks writing the
/// fields of its first; else one set for every walk, and the committed
/// fields of each group apart from every other group's and from the
/// registers a walk keeps for itself, a group's walks sharing them.
#[test]
fn walks_share_spares_where_their_own_run_out() {
    let mut shared = 0;
    for listed in TABLE {
        let blocks = spare_blocks(listed, 128).unwrap();
        assert_eq!(blocks.len(), listed.walks.len());
        let own = 128 + usize::from(SPARES) * listed.walks.len() <= 256;
        for (place, &(spare, fields)) in blocks.iter().enumerate() {
            let first = *group(listed.walks, place).iter().min().unwrap();
            assert_eq!(fields, blocks[first].1, "{:016x} {place}", listed.key);
            assert!(usize::from(fields) + usize::from(FIELD_REGISTERS) < 256);
            if own {
                let at = 128 + usize::from(SPARES) * place;
                assert_eq!(usize::from(spare), at);
                if first == place {
                    assert_eq!(fields, spare + COMMITTED_FIELDS);
                }
            } else {
                assert_eq!(spare, 128);
                let kept =
                    |register: u8| (0..=FIELD_REGISTERS).any(|field| fields + field == register);
                assert!(!kept(spare) && !kept(spare + STEP));
            }
        }
        if !own {
            shared += 1;
            for (place, &(_, fields)) in blocks.iter().enumerate() {
                for (other, &(_, theirs)) in blocks.iter().enumerate() {
                    let apart = !group(listed.walks, place).contains(&other);
                    assert!(
                        !apart || fields.abs_diff(theirs) > FIELD_REGISTERS,
                        "{:016x} {place} {other}",
                        listed.key
                    );
                }
            }
        }
    }
    assert!(shared >= 11, "{shared}");
}

/// The programs the switch of the traced shadows and V-buffers covers, read
/// from the game's archive and translated for a card of 32-lane waves under
/// the default switches, lift every walk and lower to programs the
/// validator takes; with the switch at `0` they keep their walks as
/// programs the lift does not list do. Skipped without `RAVANA_GAME_DIR`.
#[test]
fn switched_programs_lift_and_validate() {
    let Some(archive) = crate::pack::tests::game_archive() else {
        return;
    };
    let found: std::collections::BTreeMap<u64, Vec<u8>> = crate::archive::records(&archive)
        .filter_map(|record| record.unpack().ok())
        .map(|data| (key(&data), data))
        .filter(|(short, _)| SWITCHED.contains(short))
        .collect();
    assert_eq!(found.len(), SWITCHED.len());
    let host = HostFacts {
        float_forms: host_float(None),
        widest_wave: 32,
        ..HostFacts::default()
    };
    let options = |lift_traces| Options {
        host,
        switches: LowerSwitches {
            lift_traces,
            ..LowerSwitches::default()
        },
        ladder: LadderSwitches::default(),
    };
    for (short, data) in found {
        let walks = TABLE
            .iter()
            .find(|entry| entry.key == short)
            .map(|entry| u32::try_from(entry.walks.len()).unwrap());
        let program = translate_lifted(&data, &options(true), Lift::On).0.unwrap();
        assert_eq!(program.lift, walks.map(Lifted::Walks), "{short:016x}");
        crate::dxil::tests::signed(&program.finished.container);
        let kept = translate_lifted(&data, &options(false), Lift::On)
            .0
            .unwrap();
        assert_eq!(kept.lift, None, "{short:016x}");
    }
}
