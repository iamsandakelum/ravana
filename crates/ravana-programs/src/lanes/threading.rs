//! Constant-edge jump threading. In a diamond on a condition every lane
//! shares, one arm may set a flag in a VGPR that fixes the per-lane branch
//! after the join; the registers that arm recycles never reach the other
//! successor, yet a join of their values merges them. Along such an edge
//! the join's branch goes one way for every lane, so the join is copied
//! for that edge, its copy jumping on, and the false merge goes.

use super::bdd::{Atom, Node, Store};
use super::form::{LaneExit, LaneForm};
use crate::front::ir::{Op, Program, Value};
use crate::hash::FastMap;
use crate::isa::Encoding;
use crate::isa::effects::Register;
use crate::isa::fields::Field;

/// An edge into a join along which the join's branch takes one way for
/// every lane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Edge {
    /// The block the edge leaves.
    pub from: usize,
    /// The join it enters.
    pub join: usize,
    /// The block the join's branch then goes to.
    pub to: usize,
}

/// The edges of `program`, whose lane form is `lanes`, along which a
/// join's per-lane branch goes one way for every lane: for each join of a
/// diamond on a condition every lane shares, running only scalar code,
/// branches and vector compares, the first of its two incoming edges on
/// which the compares its branch tests come out constant.
pub fn constant_edges(program: &Program, lanes: &LaneForm) -> Vec<Edge> {
    let constants = constants(program, lanes);
    let mut edges = Vec::new();
    for (join, body) in program.blocks.iter().enumerate() {
        let Some(LaneExit::Branch {
            when,
            taken,
            not_taken,
        }) = lanes.exits.get(join).copied()
        else {
            continue;
        };
        if when.is_constant() || !body.ops.iter().all(threadable) {
            continue;
        }
        let [first, second] = body.predecessors[..] else {
            continue;
        };
        if first == second || fork(program, lanes, join, [first, second]).is_none() {
            continue;
        }
        for (place, &from) in body.predecessors.iter().enumerate() {
            let known = known_lanes(program, join, place, &constants);
            if let Some(holds) = evaluated(&lanes.store, when, &known) {
                let to = if holds { taken } else { not_taken };
                edges.push(Edge { from, join, to });
                break;
            }
        }
    }
    edges
}

/// Whether `op` may run in a join that is copied: scalar code, a branch or
/// a vector compare.
fn threadable(op: &Op) -> bool {
    let name = op.machine.name();
    matches!(
        op.machine.encoding,
        Encoding::Sop1 | Encoding::Sop2 | Encoding::Sopc | Encoding::Sopk
    ) || name.starts_with("s_cbranch_")
        || name.starts_with("v_cmp_")
}

/// The fork of the diamond whose join `join`, entered from `preds`, closes:
/// the block both arms leave, or the predecessor the other arm leaves; none
/// where there is no such block, it is the join, or its branch tests more
/// than conditions every lane shares.
fn fork(program: &Program, lanes: &LaneForm, join: usize, preds: [usize; 2]) -> Option<usize> {
    let arm = |block: usize| -> Option<usize> {
        let body = program.blocks.get(block)?;
        let [only] = body.predecessors[..] else {
            return None;
        };
        matches!(lanes.exits.get(block), Some(LaneExit::Jump(to)) if *to == join).then_some(only)
    };
    let found = match (arm(preds[0]), arm(preds[1])) {
        (Some(a), Some(b)) if a == b => a,
        (Some(a), _) if a == preds[1] => a,
        (_, Some(b)) if b == preds[0] => b,
        _ => return None,
    };
    if found == join {
        return None;
    }
    let Some(LaneExit::Branch { when, .. }) = lanes.exits.get(found) else {
        return None;
    };
    lanes
        .store
        .support(*when)
        .into_iter()
        .all(|variable| matches!(lanes.store.atom_of(variable), Some((Atom::Uniform(_), _))))
        .then_some(found)
}

/// The VGPR values an unguarded `v_mov_b32` without modifiers writes from
/// an inline constant or a literal, with the constant.
fn constants(program: &Program, lanes: &LaneForm) -> FastMap<Value, u32> {
    let mut found = FastMap::default();
    for (block, body) in program.blocks.iter().enumerate() {
        for (place, op) in body.ops.iter().enumerate() {
            let unguarded = lanes
                .guards
                .get(block)
                .and_then(|guards| guards.get(place))
                .copied()
                .flatten()
                .is_none_or(|node| node == Node::TRUE);
            if !unguarded || op.machine.name() != "v_mov_b32" || !plain(op) {
                continue;
            }
            let Some(bits) = op.fields.sources[0].and_then(constant) else {
                continue;
            };
            for &(register, value) in &op.writes {
                if register.is_vector() {
                    found.insert(value, bits);
                }
            }
        }
    }
    found
}

/// Whether `op` has no modifier changing what it reads or writes.
fn plain(op: &Op) -> bool {
    let modifiers = &op.fields.modifiers;
    modifiers.sdwa.is_none()
        && modifiers.dpp.is_none()
        && modifiers.abs == 0
        && modifiers.neg == 0
        && !modifiers.clamp
        && modifiers.omod == 0
}

/// The constant the operand `field` gives: a literal, or an inline
/// integer.
fn constant(field: Field) -> Option<u32> {
    match field {
        Field::Literal(bits) => Some(bits),
        Field::Inline(code @ 128..=192) => Some(u32::from(code - 128)),
        Field::Inline(code @ 193..=208) => Some(0_u32.wrapping_sub(u32::from(code - 192))),
        _ => None,
    }
}

/// The lane atoms of the compares in `join` known on its incoming edge
/// `place`: each `v_cmp_eq` or `v_cmp_ne` of 32-bit integers without
/// modifiers whose operands are constants, or VGPR values constant on that
/// edge, the argument of a join of the block for its value there, with
/// whether it holds.
fn known_lanes(
    program: &Program,
    join: usize,
    place: usize,
    constants: &FastMap<Value, u32>,
) -> FastMap<Value, bool> {
    let body = &program.blocks[join];
    let on_edge = |value: Value| -> Option<u32> {
        let value = body
            .phis
            .iter()
            .find(|phi| phi.value == value)
            .and_then(|phi| phi.arguments.get(place).copied())
            .unwrap_or(value);
        constants.get(&value).copied()
    };
    let mut known = FastMap::default();
    for op in &body.ops {
        let name = op.machine.name();
        let equal = match name {
            "v_cmp_eq_u32" | "v_cmp_eq_i32" => true,
            "v_cmp_ne_u32" | "v_cmp_ne_i32" => false,
            _ => continue,
        };
        if !plain(op) {
            continue;
        }
        let operand = |index: usize| -> Option<u32> {
            match op.fields.sources.get(index).copied().flatten()? {
                Field::Vector { register, .. } => {
                    on_edge(op.read(Register::vector(u16::from(register)))?)
                }
                field => constant(field),
            }
        };
        let (Some(a), Some(b)) = (operand(0), operand(1)) else {
            continue;
        };
        let Some(&(_, result)) = op.writes.first() else {
            continue;
        };
        known.insert(result, (a == b) == equal);
    }
    known
}

/// Whether `node` holds with the lane atoms `known` fixed, following the
/// diagram from its root; none where it meets an atom not known.
fn evaluated(store: &Store, mut node: Node, known: &FastMap<Value, bool>) -> Option<bool> {
    loop {
        if node == Node::TRUE {
            return Some(true);
        }
        if node == Node::FALSE {
            return Some(false);
        }
        let variable = store.variable(node);
        let Some((Atom::Lane(value), _)) = store.atom_of(variable) else {
            return None;
        };
        let (low, high) = store.cofactors(node, variable);
        node = if *known.get(&value)? { high } else { low };
    }
}

#[cfg(test)]
mod tests;
