//! The lane form's behaviour cases, numbered after the spec's.

use std::collections::BTreeSet;

use super::bdd::{Atom, Meet, MeetCache, Node, Store};
use super::form::{Decision, LaneExit, LaneForm};
use crate::encode::{
    LITERAL, Random, built, int, sop1, sop2, sopc, sopp, vgpr, vop1, vop2, vop3, vopc,
};
use crate::front::FrontError;
use crate::front::forms::without_early_outs_marked;
use crate::front::ir::{Block, Exit, Op, Program, Value};
use crate::isa::effects::Register;

/// Twelve atoms and 120 functions made from them and from each other by
/// and, or, exclusive or and and-not, in a store of their own.
fn random_functions(random: &mut Random) -> (Store, Vec<Node>) {
    let mut store = Store::new();
    let mut functions: Vec<Node> = (0..12)
        .map(|index| store.atom(Atom::Constant(index), 0))
        .collect();
    for _ in 0..120 {
        let a = functions[random.below(functions.len())];
        let b = functions[random.below(functions.len())];
        let made = match random.below(4) {
            0 => store.and(a, b),
            1 => store.or(a, b),
            2 => store.xor(a, b),
            _ => {
                let not_b = store.not(b);
                store.and(a, not_b)
            }
        };
        functions.push(made);
    }
    functions.drain(..12);
    (store, functions)
}

/// Case 62: over random functions of twelve atoms, 1,500 random condition
/// sets at eleven budgets each: the search with a remembered set gives the
/// plain search's answer and leaves it the same splits, the cache grows
/// past 100 sets, and each answer comes over 100 times.
#[test]
fn remembered_meets_answer_as_plain_ones() {
    let mut random = Random(0x9E37_79B9_7F4A_7C15);
    let (store, functions) = random_functions(&mut random);
    let budgets = [0, 1, 2, 3, 5, 9, 20, 60, 250, 1_000, 65_536];
    let mut cache = MeetCache::default();
    let mut answers = [0; 3];
    for _ in 0..1_500 {
        let conditions: Vec<(Node, bool)> = (0..=random.below(6))
            .map(|_| {
                (
                    functions[random.below(functions.len())],
                    random.below(2) == 1,
                )
            })
            .collect();
        for budget in budgets {
            let plain = store.meet_inside(&conditions, budget, None);
            let remembered = store.meet_inside(&conditions, budget, Some(&mut cache));
            assert_eq!(plain, remembered, "{conditions:?} within {budget}");
            answers[match plain.0 {
                Meet::Never => 0,
                Meet::Lane => 1,
                Meet::GaveUp => 2,
            }] += 1;
        }
    }
    assert!(cache.len() > 100, "{} sets", cache.len());
    assert!(answers.iter().all(|&count| count > 100), "{answers:?}");
}

/// The store's operations agree with truth tables over four atoms.
#[test]
fn operations_follow_truth_tables() {
    let mut store = Store::new();
    let atoms: Vec<Node> = (0..4)
        .map(|index| store.atom(Atom::Constant(index), usize::try_from(index).unwrap()))
        .collect();
    let table = |store: &Store, node: Node| -> u16 {
        (0..16).fold(0, |bits, lanes: u16| {
            let mut at = node;
            while !at.is_constant() {
                let variable = store.variable(at);
                let (low, high) = store.cofactors(at, variable);
                at = if lanes >> variable & 1 == 1 {
                    high
                } else {
                    low
                };
            }
            bits | (u16::from(at == Node::TRUE) << lanes)
        })
    };
    let a = store.and(atoms[0], atoms[1]);
    let b = store.or(atoms[2], atoms[3]);
    let c = store.xor(a, b);
    assert_eq!(table(&store, a), 0x8888);
    assert_eq!(table(&store, b), 0xFFF0);
    assert_eq!(table(&store, c), 0x7778);
    let not_c = store.not(c);
    assert_eq!(table(&store, not_c), 0x8887);
    assert!(store.implies(a, atoms[0]));
    assert!(!store.implies(atoms[0], a));
    let forgotten = store.forget(c, 2);
    assert_eq!(table(&store, forgotten), 0xFFFF);
    let kept = store.forget(a, 2);
    assert_eq!(kept, a);
    let restricted = store.restrict(c, 2, true);
    assert_eq!(table(&store, restricted), 0x7777);
    let given = store.given(c, atoms[2]);
    assert_eq!(given, restricted);
    let given_first = store.given(c, atoms[0]);
    let first_set = store.restrict(c, 0, true);
    assert_eq!(given_first, first_set);
    let given_nothing = store.given(c, Node::TRUE);
    assert_eq!(given_nothing, c);
    assert_eq!(store.support(c), vec![0, 1, 2, 3]);
}

/// A store gone back to a mark holds the nodes it held there and no more,
/// each of them keeping its function and its place, and functions made
/// again after it are the same functions: random functions made past the
/// mark, forgotten and made again, have the same truth over every lane, a
/// function held before the mark is found again in its own place, and the
/// searches the cache still remembers once it forgets those past the mark
/// answer as plain ones.
#[test]
fn stores_go_back_to_a_mark() {
    let mut random = Random(0x2545_F491_4F6C_DD1D);
    let (mut store, held) = random_functions(&mut random);
    let truth = |store: &Store, node: Node| -> u16 {
        (0..4096_u16).fold(0_u16, |bits, lanes| {
            let mut at = node;
            while !at.is_constant() {
                let variable = store.variable(at);
                let (low, high) = store.cofactors(at, variable);
                at = if lanes >> variable & 1 == 1 {
                    high
                } else {
                    low
                };
            }
            bits.rotate_left(1) ^ u16::from(at == Node::TRUE) ^ (lanes & 0xFF)
        })
    };
    let before: Vec<u16> = held.iter().map(|&node| truth(&store, node)).collect();
    let nodes = store.nodes();
    let mark = store.mark();
    let mut cache = MeetCache::default();
    let mut made: Vec<(usize, usize, u16)> = Vec::new();
    for _ in 0..60 {
        let (a, b) = (random.below(held.len()), random.below(held.len()));
        let both = store.xor(held[a], held[b]);
        let either = store.or(both, held[a]);
        let _ = store.meet(&[(either, true), (held[b], false)], &mut cache);
        made.push((a, b, truth(&store, either)));
    }
    assert!(store.nodes() > nodes);
    let remembered = cache.len();
    store.rollback(mark);
    cache.forget_from(mark.first());
    assert_eq!(store.nodes(), nodes);
    assert!(cache.len() <= remembered);
    for (&node, &bits) in held.iter().zip(&before) {
        assert_eq!(truth(&store, node), bits);
        let variable = store.variable(node);
        let (low, high) = store.cofactors(node, variable);
        assert_eq!(store.make(variable, low, high), node);
    }
    for (a, b, bits) in made {
        let both = store.xor(held[a], held[b]);
        let either = store.or(both, held[a]);
        assert_eq!(truth(&store, either), bits);
        let conditions = [(either, true), (held[b], false)];
        for budget in [1, 5, 60, 1_000] {
            assert_eq!(
                store.meet_inside(&conditions, budget, None),
                store.meet_inside(&conditions, budget, Some(&mut cache))
            );
        }
    }
}

/// A store kept to what some roots reach holds fewer nodes, each root
/// becoming a node of the same function, and functions made again from the
/// atoms find the kept nodes: half of a set of random functions kept, their
/// truth over every lane unchanged, and each made again from its operands
/// the node it became.
#[test]
fn stores_keep_what_their_roots_reach() {
    let mut random = Random(0x6A09_E667_F3BC_C909);
    let mut store = Store::new();
    let atoms: Vec<Node> = (0..10)
        .map(|index| store.atom(Atom::Constant(index), 0))
        .collect();
    let mut made: Vec<(usize, usize, Node)> = Vec::new();
    for _ in 0..200 {
        let (a, b) = (random.below(atoms.len()), random.below(atoms.len()));
        let both = store.and(atoms[a], atoms[b]);
        let node = store.xor(both, atoms[(a + b) % atoms.len()]);
        made.push((a, b, node));
    }
    let truth = |store: &Store, node: Node| -> Vec<bool> {
        (0..1024_u32)
            .map(|lanes| {
                let mut at = node;
                while !at.is_constant() {
                    let variable = store.variable(at);
                    let (low, high) = store.cofactors(at, variable);
                    at = if lanes >> variable & 1 == 1 {
                        high
                    } else {
                        low
                    };
                }
                at == Node::TRUE
            })
            .collect()
    };
    let kept: Vec<(usize, usize, Node)> = made.iter().copied().step_by(2).collect();
    let before: Vec<Vec<bool>> = kept
        .iter()
        .map(|&(_, _, node)| truth(&store, node))
        .collect();
    let nodes = store.nodes();
    let renamed = store.compact(
        kept.iter()
            .map(|&(_, _, node)| node)
            .chain(atoms.iter().copied()),
    );
    assert!(store.nodes() <= nodes);
    for ((a, b, node), bits) in kept.into_iter().zip(before) {
        let now = renamed.of(node);
        assert_eq!(truth(&store, now), bits);
        let (first, second) = (renamed.of(atoms[a]), renamed.of(atoms[b]));
        let both = store.and(first, second);
        let third = renamed.of(atoms[(a + b) % atoms.len()]);
        assert_eq!(store.xor(both, third), now);
    }
}

/// A store set to hold a number of nodes makes no more: the parity of 16
/// atoms, which needs more, makes the store full and overflowed, while a
/// function made before keeps its node and its function, and one the store
/// holds is still found.
#[test]
fn stores_hold_the_nodes_set() {
    let mut store = Store::new();
    store.set_limit(48);
    let atoms: Vec<Node> = (0..16)
        .map(|index| store.atom(Atom::Constant(index), 0))
        .collect();
    let both = store.and(atoms[0], atoms[1]);
    assert!(!store.overflowed());
    let mut parity = Node::FALSE;
    for &atom in &atoms {
        parity = store.xor(parity, atom);
    }
    assert!(store.overflowed());
    assert_eq!(store.nodes(), 48);
    assert_eq!(store.and(atoms[0], atoms[1]), both);
    assert_eq!(store.cofactors(both, 0), (Node::FALSE, atoms[1]));
}

/// Scalar register `code`.
const fn s(code: u16) -> Register {
    Register::scalar(code)
}

/// VCC's low dword.
const VCC_LOW: u32 = 106;

/// VCC's high dword.
const VCC_HIGH: u32 = 107;

/// EXEC's high dword.
const EXEC_HIGH: u32 = 127;

/// The inline constant -1.
const MINUS_ONE: u32 = 193;

/// EXEC's low dword.
const EXEC_LOW: u32 = 126;

/// The value `op` writes to `register`.
fn written(op: &Op, register: Register) -> Value {
    op.writes
        .iter()
        .find(|(known, _)| *known == register)
        .map(|(_, value)| *value)
        .unwrap()
}

/// The program form of `words` and its plain lane form.
fn lane_form(words: &[u32], wave64: bool) -> (Program, LaneForm) {
    let program = built(words, wave64, 16);
    let form = LaneForm::of(&program, &BTreeSet::new(), &BTreeSet::new()).unwrap();
    (program, form)
}

/// The lane atom of the compare or carry whose result's low dword is
/// `value`.
fn lane(form: &mut LaneForm, value: Value) -> Node {
    form.store.atom(Atom::Lane(value), 0)
}

/// The value of the phi of `register` at the entry of `block`.
fn phi(program: &Program, block: usize, register: Register) -> Value {
    program.blocks[block]
        .phis
        .iter()
        .find(|phi| phi.register == register)
        .unwrap()
        .value
}

/// Whether no instruction of the lane form is guarded.
fn unguarded(form: &LaneForm) -> bool {
    form.guards.iter().flatten().all(Option::is_none)
}

/// Case 63: in a wave of 32, a compare saved into EXEC and branched around
/// when EXEC is empty: block 0 takes the branch to block 2 in lanes whose
/// compare bit is clear and goes to block 1 in the others; nothing is
/// guarded.
#[test]
fn branches_where_the_compare_is_clear() {
    let words = [
        vopc("v_cmp_lt_f32", vgpr(0), 1),
        sop1("s_and_saveexec_b32", 0, VCC_LOW),
        sopp("s_cbranch_execz", 1),
        vop1("v_mov_b32", 2, vgpr(3)),
        sop2("s_or_b32", EXEC_LOW, EXEC_LOW, 0),
        vop1("v_mov_b32", 4, vgpr(5)),
        sopp("s_endpgm", 0),
    ];
    let (program, mut form) = lane_form(&words, false);
    let compare = lane(&mut form, written(&program.blocks[0].ops[0], s(106)));
    let clear = form.store.not(compare);
    assert_eq!(
        form.exits[0],
        LaneExit::Branch {
            when: clear,
            taken: 2,
            not_taken: 1
        }
    );
    assert_eq!(form.decisions.get(&0), Some(&Decision::All));
    assert!(unguarded(&form));
}

/// Case 64: in a wave of 64, `v_cmpx` runs unguarded and the move after it
/// is guarded by the compare's lane atom.
#[test]
fn guards_after_a_compare_into_exec() {
    let words = [
        vopc("v_cmpx_lt_f32", vgpr(0), 1),
        vop1("v_mov_b32", 2, vgpr(3)),
        sopp("s_endpgm", 0),
    ];
    let (program, mut form) = lane_form(&words, true);
    let compare = lane(&mut form, written(&program.blocks[0].ops[0], s(126)));
    assert_eq!(form.guards, vec![vec![None, Some(compare), None]]);
}

/// Case 65: guards follow EXEC and what holds entering the block: block 0
/// [none, a, a, none] and block 1 [none, none, b, none, b], a and b the two
/// `v_cmpx` lane bits.
#[test]
fn guards_follow_exec_and_reach() {
    let words = [
        vopc("v_cmpx_lt_f32", vgpr(0), 1),
        vop1("v_mov_b32", 2, vgpr(3)),
        vop1("v_mov_b32", 4, vgpr(5)),
        sopp("s_cbranch_execz", 5),
        vop1("v_mov_b32", 6, vgpr(7)),
        vopc("v_cmpx_gt_f32", vgpr(0), 1),
        vop1("v_mov_b32", 8, vgpr(9)),
        sop1("s_mov_b32", 0, int(0)),
        vop1("v_mov_b32", 10, vgpr(11)),
        sopp("s_endpgm", 0),
    ];
    let (program, mut form) = lane_form(&words, true);
    let a = Some(lane(&mut form, written(&program.blocks[0].ops[0], s(126))));
    let b = Some(lane(&mut form, written(&program.blocks[1].ops[1], s(126))));
    assert_eq!(form.guards[0], vec![None, a, a, None]);
    assert_eq!(form.guards[1], vec![None, None, b, None, b]);
}

/// Case 66: a loop each lane leaves on its own, exits gathered by `s_or_b64`
/// and taken out of EXEC by `s_andn2_b64` before `s_cbranch_execnz`: no
/// guards, and a lane stays in the loop where its compare bit is clear.
#[test]
fn leaves_a_loop_by_lane() {
    let words = [
        sop1("s_mov_b64", 0, int(0)),
        vop2("v_add_nc_u32", 0, int(1), 0),
        vopc("v_cmp_ge_u32", vgpr(0), 1),
        sop2("s_or_b64", 0, VCC_LOW, 0),
        sop2("s_andn2_b64", EXEC_LOW, EXEC_LOW, 0),
        sopp("s_cbranch_execnz", -5),
        sop2("s_or_b64", EXEC_LOW, EXEC_LOW, 0),
        sopp("s_endpgm", 0),
    ];
    let (program, mut form) = lane_form(&words, true);
    let compare = lane(&mut form, written(&program.blocks[1].ops[1], s(106)));
    let stay = form.store.not(compare);
    assert_eq!(
        form.exits[1],
        LaneExit::Branch {
            when: stay,
            taken: 1,
            not_taken: 2
        }
    );
    assert_eq!(form.decisions.get(&1), Some(&Decision::Any));
    assert!(unguarded(&form));
}

/// Case 67: `s_cselect_b64` on the SCC an `s_andn2_wrexec_b64` loop ended
/// with selects its second mask, here none.
#[test]
fn selects_after_a_loop_by_its_cleared_scc() {
    let words = [
        vop1("v_mov_b32", 2, int(0)),
        vopc("v_cmp_eq_u32", vgpr(0), 1),
        sop1("s_andn2_wrexec_b64", 2, VCC_LOW),
        sopp("s_cbranch_execnz", -3),
        sop2("s_cselect_b64", 6, VCC_LOW, int(0)),
        sopp("s_endpgm", 0),
    ];
    let (program, form) = lane_form(&words, true);
    let selected = written(&program.blocks[2].ops[0], s(6));
    assert_eq!(form.masks.get(&selected), Some(&Node::FALSE));
}

/// Case 68: a branch on a scalar compare is taken on the SCC's uniform atom,
/// with no decision kind and no guards.
#[test]
fn branches_on_a_uniform_scc() {
    let words = [
        sopc("s_cmp_eq_u32", 0, int(0)),
        sopp("s_cbranch_scc1", 1),
        vop1("v_mov_b32", 0, int(1)),
        vop1("v_mov_b32", 1, int(2)),
        sopp("s_endpgm", 0),
    ];
    let (program, mut form) = lane_form(&words, true);
    let scc = written(&program.blocks[0].ops[0], Register::SCC);
    let uniform = form.store.atom(Atom::Uniform(scc), 0);
    assert_eq!(
        form.exits[0],
        LaneExit::Branch {
            when: uniform,
            taken: 2,
            not_taken: 1
        }
    );
    assert!(form.decisions.is_empty());
    assert!(unguarded(&form));
}

/// Case 69: a compare to VCC whose high dword is then rewritten: what
/// `v_cndmask_b32` and `v_add_co_ci_u32` read is not the compare's lane
/// atom, so the low dword alone names no mask, also when the rewritten high
/// dword is joined over a back edge.
#[test]
fn splits_a_mask_whose_high_dword_changes() {
    let straight = [
        vopc("v_cmp_eq_u32", vgpr(0), 1),
        sop1("s_mov_b32", VCC_HIGH, int(0)),
        vop2("v_cndmask_b32", 2, vgpr(3), 4),
        vop2("v_add_co_ci_u32", 5, vgpr(6), 7),
        sopp("s_endpgm", 0),
    ];
    let looped = [
        vopc("v_cmp_eq_u32", vgpr(0), 1),
        vop2("v_cndmask_b32", 2, vgpr(3), 4),
        sop1("s_mov_b32", VCC_HIGH, int(0)),
        sopp("s_cbranch_scc1", -3),
        sopp("s_endpgm", 0),
    ];
    for words in [&straight[..], &looped[..]] {
        let (program, mut form) = lane_form(words, true);
        let compare = &program.blocks[0].ops[0];
        let pair = (written(compare, s(106)), written(compare, s(107)));
        let atom = lane(&mut form, pair.0);
        assert_eq!(form.masks.get(&pair.0), None);
        assert!(!form.active.contains(&pair.0));
        assert_eq!(form.pairs.get(&pair), Some(&atom));
    }
}

/// Case 70: `s_cmp; s_cbranch_scc1 +1; s_add_u32; s_cbranch_scc0 -2;
/// s_endpgm` enters a loop at two blocks: block 1 is copied as block 4 at
/// offset 8 jumping to block 2, block 0 goes to 2 or 4, block 1 is entered
/// from 2 alone, and the lane form builds.
#[test]
fn builds_a_split_loop() {
    let words = [
        sopc("s_cmp_eq_u32", 0, int(0)),
        sopp("s_cbranch_scc1", 1),
        sop2("s_add_u32", 1, 1, int(1)),
        sopp("s_cbranch_scc0", -2),
        sopp("s_endpgm", 0),
    ];
    let program = built(&words, true, 16);
    assert_eq!(program.blocks.len(), 5);
    assert_eq!(program.blocks[4].offset, 8);
    assert_eq!(program.blocks[4].exit, Exit::Jump(2));
    assert_eq!(
        program.blocks[0].exit.successors().collect::<Vec<_>>(),
        vec![2, 4]
    );
    assert_eq!(program.blocks[1].predecessors, vec![2]);
    assert!(LaneForm::of(&program, &BTreeSet::new(), &BTreeSet::new()).is_ok());
}

/// Case 71: a mask joined from a constant none and a compare is a phi
/// atom, none coming in over the first edge and the lane atom over the
/// second.
#[test]
fn joins_none_and_a_compare() {
    let [compare_low, compare_high] = vop3("v_cmp_eq_u32", 0, vgpr(0), vgpr(1));
    let words = [
        sop1("s_mov_b64", 0, int(0)),
        sopp("s_cbranch_scc1", 2),
        compare_low,
        compare_high,
        sop2("s_and_b64", EXEC_LOW, EXEC_LOW, 0),
        sopp("s_endpgm", 0),
    ];
    let (program, mut form) = lane_form(&words, true);
    let compare = lane(&mut form, written(&program.blocks[1].ops[0], s(0)));
    let id = phi(&program, 2, s(0));
    assert_eq!(form.joins.len(), 1);
    assert_eq!(form.joins.get(&id), Some(&vec![Node::FALSE, compare]));
}

/// Case 72: a loop gathering VCC into a mask from none makes the mask a
/// phi atom, none coming in first and the phi atom or the lane atom over
/// the back edge; a loop setting the mask to none on the back edge brings
/// the lane atom first and none second.
#[test]
fn joins_loop_masks() {
    let gathering = [
        sop1("s_mov_b64", 0, int(0)),
        vopc("v_cmp_eq_u32", vgpr(0), 1),
        sop2("s_or_b64", 0, 0, VCC_LOW),
        sop2("s_add_u32", 4, 4, int(1)),
        sopc("s_cmp_lt_u32", 4, int(8)),
        sopp("s_cbranch_scc1", -5),
        sop2("s_and_b64", EXEC_LOW, EXEC_LOW, 0),
        sopp("s_endpgm", 0),
    ];
    let (program, mut form) = lane_form(&gathering, true);
    let id = phi(&program, 1, s(0));
    let compare = lane(&mut form, written(&program.blocks[1].ops[0], s(106)));
    let join = form.store.atom(Atom::Join(id), 0);
    let either = form.store.or(join, compare);
    assert_eq!(form.joins.get(&id), Some(&vec![Node::FALSE, either]));
    let clearing = [
        vopc("v_cmp_eq_u32", vgpr(0), 1),
        sop1("s_mov_b64", 0, VCC_LOW),
        sop2("s_and_b64", 2, 0, EXEC_LOW),
        sop1("s_mov_b64", 0, int(0)),
        sop2("s_add_u32", 4, 4, int(1)),
        sopc("s_cmp_lt_u32", 4, int(8)),
        sopp("s_cbranch_scc1", -5),
        sopp("s_endpgm", 0),
    ];
    let (program, mut form) = lane_form(&clearing, true);
    let id = phi(&program, 1, s(0));
    let compare = lane(&mut form, written(&program.blocks[0].ops[0], s(106)));
    assert_eq!(form.joins.get(&id), Some(&vec![compare, Node::FALSE]));
}

/// A loop entered other than at its head is refused at the source of the
/// edge that enters it.
#[test]
fn refuses_a_loop_entered_twice() {
    let mut program = Program {
        wave64: true,
        vgprs: 0,
        blocks: vec![
            empty_block(0, &[1, 2]),
            empty_block(4, &[2]),
            empty_block(8, &[1]),
        ],
        inputs: Vec::new(),
        values: 0,
    };
    program.link();
    let refused = LaneForm::of(&program, &BTreeSet::new(), &BTreeSet::new()).unwrap_err();
    assert!(matches!(
        refused,
        FrontError::Refusal {
            what: "irreducible control flow",
            ..
        }
    ));
}

/// A block at `offset` with no instructions, going to `successors`.
fn empty_block(offset: u32, successors: &[usize]) -> Block {
    Block {
        offset,
        predecessors: Vec::new(),
        phis: Vec::new(),
        ops: Vec::new(),
        exit: match *successors {
            [] => Exit::End,
            [to] => Exit::Jump(to),
            [taken, not_taken, ..] => Exit::Branch { taken, not_taken },
        },
    }
}

/// Spec 10 3.15.1 (amended 2026-12-04): in a wave of 64 lanes, EXEC moved
/// in a dword at a time from constants, as a whole-wave section narrows it,
/// is the constant set of lanes its dwords spell, so the vector
/// instructions under it are guarded by those sets and not by a mask the
/// lane form cannot follow.
#[test]
fn takes_exec_moved_a_dword_at_a_time_for_its_lanes() {
    let words = [
        sop1("s_or_saveexec_b64", 2, MINUS_ONE),
        sop1("s_mov_b32", EXEC_LOW, LITERAL),
        0xFFFF_0000,
        sop1("s_mov_b32", EXEC_HIGH, LITERAL),
        0xFFFF_0000,
        vop1("v_mov_b32", 1, int(0)),
        sop1("s_mov_b32", EXEC_LOW, int(0)),
        sop1("s_mov_b32", EXEC_HIGH, MINUS_ONE),
        vop1("v_mov_b32", 1, int(1)),
        sop1("s_mov_b64", EXEC_LOW, 2),
        sopp("s_endpgm", 0),
    ];
    let (program, mut form) = lane_form(&words, true);
    let ops = &program.blocks[0].ops;
    let moved = |name: &str, after: usize| {
        ops.iter()
            .enumerate()
            .skip(after)
            .find(|(_, op)| op.machine.name() == name)
            .map(|(at, _)| at)
            .unwrap()
    };
    let first = moved("v_mov_b32", 0);
    let second = moved("v_mov_b32", first + 1);
    let alternate = form.store.atom(Atom::Constant(0xFFFF_0000_FFFF_0000), 0);
    let upper = form.store.atom(Atom::Constant(0xFFFF_FFFF_0000_0000), 0);
    assert_eq!(form.guards[0][first], Some(alternate));
    assert_eq!(form.guards[0][second], Some(upper));
}

/// A mark keeps EXEC at its branch, the lanes the saveexec left, and its
/// region, which narrows EXEC no further, wakes no lane; one that sets
/// every lane of EXEC before a vector instruction wakes the lanes the
/// saveexec left out.
#[test]
fn marks_keep_the_lanes_left_at_their_branch() {
    let words = |inside: &[u32]| {
        [
            vec![
                vopc("v_cmp_gt_u32", 0, 0),
                sop1("s_and_saveexec_b64", 2, 106),
                sopp("s_cbranch_execz", i16::try_from(inside.len() + 1).unwrap()),
            ],
            inside.to_vec(),
            vec![sopp("s_endpgm", 0), sopp("s_endpgm", 0)],
        ]
        .concat()
    };
    for (inside, wakes) in [
        (vec![vop1("v_mov_b32", 1, int(1))], false),
        (
            vec![sop1("s_mov_b64", 126, 193), vop1("v_mov_b32", 1, int(1))],
            true,
        ),
    ] {
        let program = built(&words(&inside), true, 4);
        let form = without_early_outs_marked(&program).unwrap();
        let lanes = LaneForm::of(&form, &BTreeSet::new(), &BTreeSet::new()).unwrap();
        let mark = lanes.marks.get(&0).copied().unwrap();
        assert_ne!(mark.exec, Node::TRUE);
        assert_eq!(mark.wakes, wakes);
    }
}
