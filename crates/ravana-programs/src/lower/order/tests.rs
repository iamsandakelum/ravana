//! The order of LDS accesses between host waves: what needs no meeting, what
//! may read differently in the two halves, the atomics of loops, and where
//! the halves meet around regions.

use std::collections::BTreeSet;

use super::{Atomics, lds_order, meeting_plan};
use crate::encode::{built, ds, int, sop1, sop2, sopp, vop1, vopc};
use crate::front::ir::{Program, Site};
use crate::hash::FastSet;
use crate::lanes::form::LaneForm;
use crate::lanes::regions::{Regions, Variant};

/// The SGPR code of VCC's low dword.
const VCC: u32 = 106;

/// The SGPR code of `EXEC`'s low dword.
const EXEC: u32 = 126;

/// The program of `words` in waves of 64 lanes and its lane exits.
fn formed(words: &[u32]) -> (Program, LaneForm) {
    let program = built(words, true, 8);
    let lanes = LaneForm::of(&program, &BTreeSet::new(), &BTreeSet::new()).unwrap();
    (program, lanes)
}

/// Spec 12 8.10.12: a read after the last plain write, past a barrier, and
/// an atomic add beside it need no meeting, nor does the write alone before
/// the barrier; the read may see the halves differ, an atomic near it.
#[test]
fn reads_past_the_last_write_need_no_meeting() {
    let words = [
        &ds("ds_write_b32", 0, 1, 0)[..],
        &[sopp("s_barrier", 0)],
        &ds("ds_read_b32", 2, 1, 0),
        &ds("ds_add_u32", 0, 1, 4),
        &[sopp("s_endpgm", 0)],
    ]
    .concat();
    let (program, lanes) = formed(&words);
    let order = lds_order(&program, &lanes.exits);
    let at = |op| Site { block: 0, op };
    let unordered: BTreeSet<Site> = order.unordered.iter().copied().collect();
    assert_eq!(unordered, BTreeSet::from([at(0), at(2), at(3)]));
    let unstable: Vec<Site> = order.unstable.iter().copied().collect();
    assert_eq!(unstable, [at(2)]);
    assert!(order.looped.is_empty());
}

/// A read and a write between the same barriers need meetings.
#[test]
fn a_read_beside_a_write_needs_meetings() {
    let words = [
        &ds("ds_write_b32", 0, 1, 0)[..],
        &ds("ds_read_b32", 2, 1, 4),
        &[sopp("s_endpgm", 0)],
    ]
    .concat();
    let (program, lanes) = formed(&words);
    assert!(lds_order(&program, &lanes.exits).unordered.is_empty());
}

/// Atomics alone in a loop are looped; a plain read before the loop, with
/// no barrier between, makes them meet again.
#[test]
fn atomics_of_a_loop_take_fences() {
    let looped = |before: &[u32]| {
        [
            before,
            &[sop1("s_mov_b64", 20, EXEC)],
            &ds("ds_add_u32", 0, 1, 0),
            &[
                vopc("v_cmp_le_u32", 0, 1),
                sop2("s_andn2_b64", EXEC, EXEC, VCC),
                sopp("s_cbranch_execnz", -5),
                sop1("s_mov_b64", EXEC, 20),
                sopp("s_endpgm", 0),
            ],
        ]
        .concat()
    };
    let (program, lanes) = formed(&looped(&[]));
    let order = lds_order(&program, &lanes.exits);
    assert_eq!(order.looped.len(), 1);
    let read = ds("ds_read_b32", 2, 1, 4);
    let (program, lanes) = formed(&looped(&read));
    assert!(lds_order(&program, &lanes.exits).looped.is_empty());
}

/// The words of a branch the lanes below 16 take, running `inside`, then a
/// block every lane runs.
fn skipping(inside: &[u32]) -> Vec<u32> {
    [
        &[
            vopc("v_cmp_gt_u32", int(16), 0),
            sop1("s_and_saveexec_b64", 22, VCC),
            sopp("s_cbranch_execz", i16::try_from(inside.len()).unwrap()),
        ][..],
        inside,
        &[
            sop2("s_or_b64", EXEC, EXEC, 22),
            vop1("v_mov_b32", 3, int(0)),
            sopp("s_endpgm", 0),
        ],
    ]
    .concat()
}

/// Whether every lane runs each block of `program`, whose lane form is
/// `lanes`.
fn every_lane_of(program: &Program, lanes: &LaneForm) -> Vec<bool> {
    let regions = Regions::of(program, lanes, Variant::default()).unwrap();
    (0..program.blocks.len())
        .map(|block| regions.every_lane(block))
        .collect()
}

/// A branch some lanes skip that only reads gets meetings around it, every
/// access counted as without pair meetings: before the exit of the block
/// branching into it and at the start of the block after; one that reads
/// and writes cannot be planned.
#[test]
fn halves_meet_around_regions_that_only_read() {
    let read = ds("ds_read_b32", 2, 1, 0);
    let (program, lanes) = formed(&skipping(&read));
    let every = every_lane_of(&program, &lanes);
    let counted = FastSet::default();
    let plan = meeting_plan(&program, &lanes.exits, &every, &counted, Atomics::Both).unwrap();
    assert_eq!(plan.exit, [true, false, false]);
    assert_eq!(plan.start, [false, false, true]);
    let both = [read, ds("ds_write_b32", 0, 1, 8)].concat();
    let (program, lanes) = formed(&skipping(&both));
    let every = every_lane_of(&program, &lanes);
    assert_eq!(
        meeting_plan(&program, &lanes.exits, &every, &counted, Atomics::Both),
        None
    );
}

/// A branch some lanes skip whose only LDS accesses are an atomic add and
/// a plain write cannot be planned while the atomic counts as a read and a
/// write; counted as a write alone, the halves meet around it as around a
/// region that only writes. A plain read beside them leaves it unplanned
/// either way.
#[test]
fn atomics_counted_as_writes_meet_around_their_region() {
    let written = [ds("ds_add_u32", 0, 1, 0), ds("ds_write_b32", 0, 1, 8)].concat();
    let (program, lanes) = formed(&skipping(&written));
    let every = every_lane_of(&program, &lanes);
    let counted = FastSet::default();
    assert_eq!(
        meeting_plan(&program, &lanes.exits, &every, &counted, Atomics::Both),
        None
    );
    let plan = meeting_plan(&program, &lanes.exits, &every, &counted, Atomics::Writes).unwrap();
    assert_eq!(plan.exit, [true, false, false]);
    assert_eq!(plan.start, [false, false, true]);
    let read = [written.as_slice(), &ds("ds_read_b32", 2, 1, 12)].concat();
    let (program, lanes) = formed(&skipping(&read));
    let every = every_lane_of(&program, &lanes);
    assert_eq!(
        meeting_plan(&program, &lanes.exits, &every, &counted, Atomics::Writes),
        None
    );
}
