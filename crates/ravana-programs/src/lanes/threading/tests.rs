//! Constant-edge jump threading, the cases of spec 12 8.7: a diamond on a
//! root constant whose one arm sets the flag the join's per-lane branch
//! tests gives the edge whose flag is a constant, and copying the join for
//! it sends that edge straight on; a flag from a register, or a fork on a
//! lane's own condition, gives none.

use std::collections::BTreeSet;

use super::{Edge, constant_edges};
use crate::encode::{built, int, sop1, sop2, sopc, sopp, vgpr, vop1, vopc};
use crate::front::forms::threaded;
use crate::front::ir::{Exit, Program};
use crate::lanes::form::LaneForm;

/// The SGPR code of VCC's low dword.
const VCC_LOW: u32 = 106;

/// The SGPR code of `EXEC`'s low dword.
const EXEC_LOW: u32 = 126;

/// The words of a diamond whose fork runs `fork` and branches past the arm
/// by `branch`, the arm setting v1 by `flag`; the join compares v1 with 0,
/// and the lanes where it is store, past a skip where none is.
fn diamond(fork: &[u32], branch: &str, flag: u32) -> Vec<u32> {
    [
        fork.to_vec(),
        vec![
            sopp(branch, 2),
            sop1("s_mov_b32", 8, int(5)),
            vop1("v_mov_b32", 1, flag),
            vopc("v_cmp_eq_u32", int(0), 1),
            sop1("s_and_saveexec_b32", 10, VCC_LOW),
            sopp("s_cbranch_execz", 1),
            vop1("v_mov_b32", 2, 8),
            sop2("s_or_b32", EXEC_LOW, EXEC_LOW, 10),
            sopp("s_endpgm", 0),
        ],
    ]
    .concat()
}

/// The program of `words` in waves of 32 lanes and its lane form.
fn formed(words: &[u32]) -> (Program, LaneForm) {
    let program = built(words, false, 8);
    let lanes = LaneForm::of(&program, &BTreeSet::new(), &BTreeSet::new()).unwrap();
    (program, lanes)
}

/// The block whose instructions start with `name`.
fn starting(program: &Program, name: &str) -> usize {
    program
        .blocks
        .iter()
        .position(|block| {
            block
                .ops
                .first()
                .is_some_and(|op| op.machine.name() == name)
        })
        .unwrap()
}

/// Spec 12 8.7.1: in a diamond on a root constant whose arm sets v1 to 1
/// and whose entry left it 0, the join branching on v1 being 0, the entry's
/// edge is the one: there every lane goes to the store. Copying the join
/// for it sends the entry to the copy, which runs the join's compare and
/// jumps to the store.
#[test]
fn finds_the_edge_a_flag_fixes() {
    let fork = [
        vop1("v_mov_b32", 1, int(0)),
        sopc("s_cmp_eq_u32", 0, int(0)),
    ];
    let (program, lanes) = formed(&diamond(&fork, "s_cbranch_scc1", int(1)));
    let join = starting(&program, "v_cmp_eq_u32");
    let store = program
        .blocks
        .iter()
        .position(|block| block.ops.len() == 1 && block.ops[0].machine.name() == "v_mov_b32")
        .unwrap();
    let edges = constant_edges(&program, &lanes);
    assert_eq!(
        edges,
        [Edge {
            from: 0,
            join,
            to: store,
        }]
    );
    let rewritten = threaded(&program, &[(0, join, store)]).unwrap();
    assert_eq!(rewritten.blocks.len(), program.blocks.len() + 1);
    let copy = rewritten.blocks.len() - 1;
    assert!(matches!(rewritten.blocks[0].exit, Exit::Branch { taken, .. } if taken == copy));
    assert_eq!(rewritten.blocks[copy].exit, Exit::Jump(store));
    let names: Vec<&str> = rewritten.blocks[copy]
        .ops
        .iter()
        .map(|op| op.machine.name())
        .collect();
    assert_eq!(names, ["v_cmp_eq_u32", "s_and_saveexec_b32"]);
}

/// Spec 12 8.7.2: a flag set from a register on both ways in, or a fork on
/// each lane's own condition, gives no edge.
#[test]
fn finds_no_edge_without_a_constant_flag_or_a_shared_fork() {
    let from_register = [
        vop1("v_mov_b32", 1, vgpr(0)),
        sopc("s_cmp_eq_u32", 0, int(0)),
    ];
    let (program, lanes) = formed(&diamond(&from_register, "s_cbranch_scc1", vgpr(3)));
    assert_eq!(constant_edges(&program, &lanes), [] as [Edge; 0]);
    let per_lane = [
        vop1("v_mov_b32", 1, int(0)),
        vopc("v_cmp_gt_u32", int(5), 0),
        sop1("s_and_saveexec_b32", 12, VCC_LOW),
    ];
    let (program, lanes) = formed(&diamond(&per_lane, "s_cbranch_execz", int(1)));
    assert_eq!(constant_edges(&program, &lanes), [] as [Edge; 0]);
}
