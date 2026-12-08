//! The tests of lane booleans split where their paths meet. The node every
//! path to an end passes last is found for a region's condition joined to
//! a write's, by and and by or, and for none where no node but the top is
//! passed so; over random functions each split is its whole in every
//! assignment. The guards of a region share the region's part, so a
//! program selecting by four of them makes fewer joins, and every lane
//! selects as its own tests give, split or whole, on WARP and on the card,
//! tidied and untidied. `RAVANA_LANE_SPLIT` at `0` turns it off.

use std::collections::BTreeMap;

use super::LowerInput;
use super::attempt::Attempt;
use super::card::{
    LANES, STORED, UAV_VIEW, gpus, lane_program, lanes_ran, validated_with, viewing,
};
use super::checks::{A, B, C, D};
use super::options::{HostFacts, LowerModes, LowerSwitches};
use super::split::{last_passed, split_place};
use crate::dxil::{Binary, Op, Passes};
use crate::emit::console_signature::ConsoleSignatures;
use crate::emit::switches::lower_switches;
use crate::encode::{Random, int, sop2, vop3, vop3_three};
use crate::lanes::bdd::{Atom, Node, Store};
use crate::native;
use crate::prepare::prepare;

/// The atoms of the random functions.
const ATOMS: u32 = 10;

/// The SGPRs of the lane tests: a < b, c not 0, d is 1 and a is not d.
const TESTS: [u32; 4] = [20, 21, 22, 23];

/// The SGPR of the region's condition: a < b and c not 0.
const REGION: u32 = 24;

/// The SGPRs of the guards: the region's condition and d is 1, and a is
/// not d, or d is 1, and d is not 1.
const GUARDS: [u32; 4] = [25, 26, 27, 28];

/// Whether `node` is true where the atoms set in `set` are.
fn holds(store: &Store, mut node: Node, set: u32) -> bool {
    while !node.is_constant() {
        let variable = store.variable(node);
        let (low, high) = store.cofactors(node, variable);
        node = if (set >> variable) & 1 == 1 {
            high
        } else {
            low
        };
    }
    node == Node::TRUE
}

/// Whether `node`, with the node `last` taken as `end`, is true where the
/// atoms set in `set` are.
fn rest_holds(store: &Store, mut node: Node, (last, end): (Node, Node), set: u32) -> bool {
    while !node.is_constant() && node != last {
        let variable = store.variable(node);
        let (low, high) = store.cofactors(node, variable);
        node = if (set >> variable) & 1 == 1 {
            high
        } else {
            low
        };
    }
    let reached = if node == last { end } else { node };
    reached == Node::TRUE
}

/// A store of [`ATOMS`] atoms and the atoms' nodes.
fn atoms() -> (Store, Vec<Node>) {
    let mut store = Store::new();
    let atoms = (0..ATOMS)
        .map(|index| store.atom(Atom::Constant(u64::from(index)), 0))
        .collect();
    (store, atoms)
}

/// A random function of `atoms`, of up to `depth` joins.
fn random_function(store: &mut Store, atoms: &[Node], random: &mut Random, depth: u32) -> Node {
    if depth == 0 || random.below(4) == 0 {
        let atom = atoms[random.below(atoms.len())];
        return if random.below(2) == 0 {
            atom
        } else {
            store.not(atom)
        };
    }
    let a = random_function(store, atoms, random, depth - 1);
    let b = random_function(store, atoms, random, depth - 1);
    match random.below(3) {
        0 => store.and(a, b),
        1 => store.or(a, b),
        _ => store.xor(a, b),
    }
}

/// A region's condition joined to a write's, by and and by or, and one
/// joined to the write's negation, each split at the write's node; a
/// chain of two, an exclusive or of three and a region's condition alone
/// do not split.
#[test]
fn finds_the_node_every_path_passes_last() {
    let (mut store, atoms) = atoms();
    let [p, q, x, y] = [atoms[0], atoms[1], atoms[2], atoms[3]];
    let region = store.and(p, q);
    let written = store.and(region, x);
    let either = store.or(region, x);
    let not_x = store.not(x);
    let unwritten = store.and(region, not_x);
    assert_eq!(last_passed(&store, written, Node::TRUE), Some(x));
    assert_eq!(split_place(&store, written), Some((x, Node::TRUE)));
    assert_eq!(last_passed(&store, either, Node::TRUE), None);
    assert_eq!(split_place(&store, either), Some((x, Node::FALSE)));
    assert_eq!(split_place(&store, unwritten), Some((not_x, Node::TRUE)));
    let three = store.and(written, y);
    assert_eq!(split_place(&store, three), Some((y, Node::TRUE)));
    let pair = store.and(p, x);
    assert_eq!(split_place(&store, pair), None);
    let crossed = store.xor(p, q);
    let crossed = store.xor(crossed, x);
    assert_eq!(split_place(&store, crossed), None);
    assert_eq!(split_place(&store, region), None);
}

/// Over random functions of ten atoms, and random regions' conditions
/// joined to random writes' below them, every split is its whole in all
/// 1,024 assignments, and every joined one splits.
#[test]
fn split_booleans_are_their_whole() {
    let (mut store, atoms) = atoms();
    let mut random = Random(0x5EED_0F5B_117A_11CE);
    let mut split = 0;
    for round in 0..600 {
        let node = if round % 2 == 0 {
            random_function(&mut store, &atoms, &mut random, 5)
        } else {
            let region = random_function(&mut store, &atoms[..6], &mut random, 3);
            let write = random_function(&mut store, &atoms[6..], &mut random, 2);
            if node_count(&store, region) + node_count(&store, write) < 3 {
                continue;
            }
            let joined = if random.below(2) == 0 {
                store.and(region, write)
            } else {
                store.or(region, write)
            };
            if !joined.is_constant() && joined != write && joined != region {
                assert!(split_place(&store, joined).is_some(), "round {round}");
            }
            joined
        };
        let Some((last, end)) = split_place(&store, node) else {
            continue;
        };
        split += 1;
        for set in 0..1 << ATOMS {
            let rest = rest_holds(&store, node, (last, end), set);
            let below = holds(&store, last, set);
            let joined = if end == Node::TRUE {
                rest && below
            } else {
                rest || below
            };
            assert_eq!(
                holds(&store, node, set),
                joined,
                "round {round}, set {set:#b}"
            );
        }
    }
    assert!(split > 250, "{split} split");
}

/// The nodes of `node`'s diagram.
fn node_count(store: &Store, node: Node) -> usize {
    let mut seen = vec![node];
    let mut at = 0;
    while let Some(&current) = seen.get(at) {
        at += 1;
        let (low, high) = store.cofactors(current, store.variable(current));
        for child in [low, high] {
            if !child.is_constant() && !seen.contains(&child) {
                seen.push(child);
            }
        }
    }
    seen.len() - usize::from(node.is_constant())
}

/// The program: the four lane tests into [`TESTS`], the region's condition
/// into [`REGION`], the four guards into [`GUARDS`], and a select of 1 or 0
/// by each guard into the stored VGPRs.
fn guarded() -> native::Program {
    let [p, q, x, y] = TESTS;
    let body = [
        vop3("v_cmp_lt_u32", p, A, B).to_vec(),
        vop3("v_cmp_ne_u32", q, C, int(0)).to_vec(),
        vop3("v_cmp_eq_u32", x, D, int(1)).to_vec(),
        vop3("v_cmp_ne_u32", y, A, D).to_vec(),
        vec![
            sop2("s_and_b32", REGION, p, q),
            sop2("s_and_b32", GUARDS[0], REGION, x),
            sop2("s_and_b32", GUARDS[1], REGION, y),
            sop2("s_or_b32", GUARDS[2], REGION, x),
            sop2("s_andn2_b32", GUARDS[3], REGION, x),
        ],
        (0..)
            .zip(GUARDS)
            .flat_map(|(at, guard)| vop3_three("v_cndmask_b32", STORED + at, int(0), int(1), guard))
            .collect(),
    ]
    .concat();
    viewing(&lane_program(&body, &[STORED], None), UAV_VIEW, LANES)
}

/// The switches with lane booleans split where `split`.
fn switches(split: bool) -> LowerSwitches {
    LowerSwitches {
        lane_split: split,
        ..LowerSwitches::default()
    }
}

/// The ands, ors and selects of booleans `native` makes lowered with
/// `switches`, tidied.
fn joins(native: &native::Program, switches: LowerSwitches) -> usize {
    let prepared = prepare(native).unwrap();
    let input = LowerInput {
        program: 0,
        native,
        prepared: &prepared,
        signatures: &ConsoleSignatures::default(),
        host: HostFacts::default(),
        switches,
        modes: LowerModes::default(),
    };
    let missing = BTreeMap::new();
    let mut attempt = Attempt::new(&input, &missing, false).unwrap();
    attempt.walk().unwrap();
    let module = &mut attempt.out.module;
    module.tidy(Passes::FOLD | Passes::REUSE | Passes::DEAD);
    module
        .blocks
        .iter()
        .flat_map(|block| &block.instructions)
        .filter(|&&at| {
            matches!(
                module.instructions[at as usize].op,
                Op::Binary(Binary::And | Binary::Or, ..) | Op::Select(..)
            )
        })
        .count()
}

/// Split, the four guards share the region's part: one and for it and one
/// join a guard, where made whole each guard makes the region's chain
/// again.
#[test]
fn guards_of_a_region_share_its_part() {
    let native = guarded();
    let split = joins(&native, switches(true));
    let whole = joins(&native, switches(false));
    assert!(split < whole, "split {split}, whole {whole}");
}

/// Every lane selects by each guard as its own tests give, split or
/// whole.
#[test]
fn split_guards_select_as_whole_ones() {
    let native = guarded();
    let lanes: Vec<[u32; 4]> = (0..LANES)
        .map(|lane| [lane & 3, (lane >> 2) & 3, (lane >> 4) & 1, lane % 3])
        .collect();
    for split in [true, false] {
        let output = validated_with(&native, HostFacts::default(), switches(split));
        for mut gpu in gpus() {
            let ran = lanes_ran(&mut gpu, &output, [0; 4], &lanes, 1);
            for (got, &[a, b, c, d]) in ran.iter().zip(&lanes) {
                let region = a < b && c != 0;
                let want = [
                    region && d == 1,
                    region && a != d,
                    region || d == 1,
                    region && d != 1,
                ]
                .map(u32::from);
                assert_eq!(got.as_slice(), &want, "split {split}, lane {a} {b} {c} {d}");
            }
        }
    }
}

/// Lane booleans split unless `RAVANA_LANE_SPLIT` is `0`.
#[test]
fn lane_split_is_on_unless_switched_off() {
    assert!(LowerSwitches::default().lane_split);
    assert!(lower_switches(|_| None).lane_split);
    let off = lower_switches(|name| (name == "RAVANA_LANE_SPLIT").then(|| String::from("0")));
    assert!(!off.lane_split);
}
