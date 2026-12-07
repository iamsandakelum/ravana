//! Lane regions of small programs: a branch some lanes skip, one on an SCC,
//! one the whole wave takes, a loop each lane leaves on its own, and a loop
//! whose only way out lies in a block some lanes pass by each round, whose
//! head's branch goes with the wave where the way out does.

use std::collections::BTreeSet;

use super::{Regions, Variant, kept_with_their_wave, loop_branches};
use crate::encode::{built, int, sop1, sop2, sopc, sopp, vgpr, vop1, vop2, vopc};
use crate::front::ir::Program;
use crate::lanes::form::LaneForm;

/// The SGPR code of VCC's low dword.
const VCC: u32 = 106;

/// The SGPR code of `EXEC`'s low dword.
const EXEC: u32 = 126;

/// A program of waves of 64 lanes: block 0 branches over block 1 where no
/// lane below 16 is left, both reaching block 2, which ends.
fn skipping() -> Program {
    built(
        &[
            vopc("v_cmp_gt_u32", int(16), 0),
            sop1("s_and_saveexec_b64", 22, VCC),
            sopp("s_cbranch_execz", 1),
            vop1("v_mov_b32", 1, int(5)),
            sop2("s_or_b64", EXEC, EXEC, 22),
            sopp("s_endpgm", 0),
        ],
        true,
        8,
    )
}

/// A program whose block 0 branches over block 1 on an SCC of s0.
fn on_scc() -> Program {
    built(
        &[
            sopc("s_cmp_eq_u32", 0, int(0)),
            sopp("s_cbranch_scc1", 1),
            vop1("v_mov_b32", 1, int(5)),
            sopp("s_endpgm", 0),
        ],
        true,
        8,
    )
}

/// A program whose block 1 is a loop each lane leaves once v1 reaches v0.
fn looping() -> Program {
    built(
        &[
            sop1("s_mov_b64", 20, EXEC),
            vop2("v_add_nc_u32", 1, int(1), vgpr(1)),
            vopc("v_cmp_le_u32", 0, vgpr(1)),
            sop2("s_andn2_b64", EXEC, EXEC, VCC),
            sopp("s_cbranch_execnz", -4),
            sop1("s_mov_b64", EXEC, 20),
            sopp("s_endpgm", 0),
        ],
        true,
        8,
    )
}

/// The plain lane form of `program`.
fn plain(program: &Program) -> LaneForm {
    LaneForm::of(program, &BTreeSet::new(), &BTreeSet::new()).unwrap()
}

/// Spec 11 3.14.11: the skipped block lies in the region of the branch
/// over it, the blocks before and after are run by every lane, and the
/// branch is the one around the skipped block, its meaning for the whole
/// wave known.
#[test]
fn a_skipped_block_is_in_its_branchs_region() {
    let program = skipping();
    let lanes = plain(&program);
    let regions = Regions::of(&program, &lanes, Variant::default()).unwrap();
    let every: Vec<bool> = (0..3).map(|block| regions.every_lane(block)).collect();
    assert_eq!(every, [true, false, true]);
    assert_eq!(regions.around(&BTreeSet::from([1]), &lanes), [0]);
    assert_eq!(regions.around(&BTreeSet::from([2]), &lanes), []);
}

/// A branch on an SCC alone, which every lane takes alike, has no region.
#[test]
fn a_branch_on_an_scc_has_no_region() {
    let program = on_scc();
    let lanes = plain(&program);
    let regions = Regions::of(&program, &lanes, Variant::default()).unwrap();
    assert!((0..3).all(|block| regions.every_lane(block)));
}

/// A branch the whole console wave takes has no region, unless two console
/// waves of a group may take it differently.
#[test]
fn a_branch_the_whole_wave_takes_has_a_region_only_for_groups() {
    let program = skipping();
    let lanes = LaneForm::of(&program, &BTreeSet::from([0]), &BTreeSet::new()).unwrap();
    let wave = Regions::of(&program, &lanes, Variant::default()).unwrap();
    assert!(wave.every_lane(1));
    let group = Variant {
        group: true,
        ..Variant::default()
    };
    let groups = Regions::of(&program, &lanes, group).unwrap();
    assert!(!groups.every_lane(1));
}

/// A loop's latch lies in its own region only where the halves meet on
/// their own, and is the loop branch the driver may take per host wave.
#[test]
fn a_loops_latch_lies_in_its_region_with_pairs() {
    let program = looping();
    let lanes = plain(&program);
    let plain_regions = Regions::of(&program, &lanes, Variant::default()).unwrap();
    assert!(plain_regions.every_lane(1));
    let pairs = Variant {
        pairs: true,
        ..Variant::default()
    };
    let paired = Regions::of(&program, &lanes, pairs).unwrap();
    assert!(!paired.every_lane(1) && paired.every_lane(2));
    assert_eq!(loop_branches(&program, &lanes), [1]);
    let taken = LaneForm::of(&program, &BTreeSet::new(), &BTreeSet::from([1])).unwrap();
    assert_eq!(loop_branches(&program, &taken), []);
}

/// A block past the join of a branch some lanes skip, in an arm of a
/// branch on an SCC there, lies in the first branch's region as reached
/// from it, the join post-dominating the branch but the arm not; with
/// regions ending at the join, the last resort's, every lane runs it.
#[test]
fn bounded_regions_end_where_the_lanes_join() {
    let program = built(
        &[
            vopc("v_cmp_gt_u32", int(16), 0),
            sop1("s_and_saveexec_b64", 22, VCC),
            sopp("s_cbranch_execz", 1),
            vop1("v_mov_b32", 1, int(5)),
            sop2("s_or_b64", EXEC, EXEC, 22),
            sopc("s_cmp_eq_u32", 0, int(0)),
            sopp("s_cbranch_scc1", 1),
            vop1("v_mov_b32", 2, int(5)),
            sopp("s_endpgm", 0),
        ],
        true,
        8,
    );
    let lanes = plain(&program);
    let every = |variant| {
        let regions = Regions::of(&program, &lanes, variant).unwrap();
        (0..5)
            .map(|block| regions.every_lane(block))
            .collect::<Vec<bool>>()
    };
    assert_eq!(every(Variant::default()), [true, false, true, false, true]);
    let bounded = Variant {
        bounded: true,
        ..Variant::default()
    };
    assert_eq!(every(bounded), [true, false, true, true, true]);
}

/// The inline constant -1.
const MINUS_ONE: u32 = 193;

/// A program of waves of 64 lanes walking a loop as the console's compiler
/// flattens two nested ones: EXEC is kept in s[20:21] and the lanes still
/// walking in s[22:23]; each round the head keeps EXEC in s[24:25] and
/// sends the lanes with no item left to the block that moves them on, the
/// others to the block that works an item; the mover counts a word in v2,
/// drops the lanes past their second from s[22:23], leaves the loop once no
/// lane is left in it and else goes on to the worker; the worker works one
/// item of v1 and goes back to the head; after the loop EXEC is given back.
fn walking() -> Program {
    built(
        &[
            vop2("v_and_b32", 1, int(3), 0),
            vop1("v_mov_b32", 2, int(0)),
            sop1("s_mov_b64", 20, EXEC),
            sop1("s_mov_b64", 22, EXEC),
            sopp("s_branch", 1),
            sop2("s_and_b64", EXEC, 24, 22),
            sop1("s_mov_b64", 24, EXEC),
            vopc("v_cmpx_eq_u32", int(0), 1),
            sopp("s_cbranch_execz", 1),
            sopp("s_branch", 5),
            sop2("s_andn2_b64", EXEC, 24, EXEC),
            sop2("s_and_b64", EXEC, EXEC, 22),
            sopp("s_cbranch_execz", -8),
            vop2("v_add_nc_u32", 1, MINUS_ONE, 1),
            sopp("s_branch", -10),
            vop2("v_add_nc_u32", 2, int(1), 2),
            sop1("s_mov_b64", 26, EXEC),
            vopc("v_cmpx_lt_u32", int(1), 2),
            sop2("s_andn2_b64", 22, 22, EXEC),
            sopp("s_cbranch_scc0", 2),
            sop2("s_and_b64", EXEC, 26, 22),
            sopp("s_branch", -12),
            sop1("s_mov_b64", EXEC, 20),
            vop1("v_mov_b32", 3, vgpr(2)),
            sopp("s_endpgm", 0),
        ],
        true,
        8,
    )
}

/// The block of `program` holding an instruction named `name`.
fn holding(program: &Program, name: &str) -> usize {
    program
        .blocks
        .iter()
        .position(|block| block.ops.iter().any(|op| op.machine.name() == name))
        .unwrap()
}

/// The block holding a loop's only way out lies in the region of the
/// loop's head, whose lanes with an item left pass it by round after round,
/// though it post-dominates the head over the whole program: not every lane
/// runs it, and the head's branch is the one branch around it.
#[test]
fn a_way_out_some_lanes_pass_by_lies_in_the_heads_region() {
    let program = walking();
    let lanes = plain(&program);
    let head = holding(&program, "v_cmpx_eq_u32");
    let mover = holding(&program, "v_cmpx_lt_u32");
    for bounded in [false, true] {
        let variant = Variant {
            bounded,
            ..Variant::default()
        };
        let regions = Regions::of(&program, &lanes, variant).unwrap();
        assert!(!regions.every_lane(mover), "bounded {bounded}");
        assert_eq!(
            regions.around(&BTreeSet::from([mover]), &lanes),
            [head],
            "bounded {bounded}"
        );
    }
}

/// Where the whole console wave, or each host wave, takes the loop's way
/// out, the head's branch, round which a lane out of EXEC would go every
/// round without reaching it, is taken the same way; the branch before the
/// worker, whose lanes go back to the head either way, stays each lane's.
#[test]
fn branches_round_a_whole_wave_way_out_go_with_the_wave() {
    let program = walking();
    let head = holding(&program, "v_cmpx_eq_u32");
    let mover = holding(&program, "v_cmpx_lt_u32");
    let worker = holding(&program, "s_andn2_b64");
    assert_eq!(
        kept_with_their_wave(&program, &plain(&program)),
        Ok((BTreeSet::new(), BTreeSet::new()))
    );
    let wide = LaneForm::of(&program, &BTreeSet::from([mover]), &BTreeSet::new()).unwrap();
    assert!(wide.wide.contains(&head) && wide.wide.contains(&mover));
    assert!(!wide.wide.contains(&worker) && wide.host.is_empty());
    let host = LaneForm::of(&program, &BTreeSet::new(), &BTreeSet::from([mover])).unwrap();
    assert!(host.host.contains(&head) && host.host.contains(&mover));
    assert!(!host.host.contains(&worker) && host.wide.is_empty());
}
