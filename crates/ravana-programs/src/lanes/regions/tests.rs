//! Lane regions of small programs: a branch some lanes skip, one on an SCC,
//! one the whole wave takes, and a loop each lane leaves on its own.

use std::collections::BTreeSet;

use super::{Regions, Variant, loop_branches};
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
