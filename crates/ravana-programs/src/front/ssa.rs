//! Renaming into values written once. Values are numbered in one counter
//! as the walk meets them: entry inputs, phis and writes, blocks in
//! reverse postorder, live-in registers in register order. The numbering
//! and the order matter later: the lane form's search budgets depend on
//! the order of variables made from them.

use super::graph::reverse_postorder;
use super::ir::{Phi, Program, Value};
use crate::isa::effects::Register;

/// The 64-bit words of a set of all registers.
const WORDS: usize = Register::COUNT.div_ceil(64);

/// A set of registers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Set([u64; WORDS]);

impl Set {
    /// Adds `register`.
    fn insert(&mut self, register: Register) {
        let index = register.index();
        if let Some(word) = self.0.get_mut(index / 64) {
            *word |= 1 << (index % 64);
        }
    }

    /// Whether it holds `register`.
    fn contains(&self, register: Register) -> bool {
        let index = register.index();
        self.0
            .get(index / 64)
            .is_some_and(|word| word & (1 << (index % 64)) != 0)
    }

    /// Its registers in register order.
    fn registers(&self) -> impl Iterator<Item = Register> + '_ {
        (0..Register::COUNT)
            .filter_map(|index| u16::try_from(index).ok().map(Register))
            .filter(|register| self.contains(*register))
    }

    /// `uses ∪ (out − defs)`.
    fn transfer(uses: &Self, out: &Self, defs: &Self) -> Self {
        let mut result = Self::default();
        for (index, word) in result.0.iter_mut().enumerate() {
            *word = uses.0[index] | (out.0[index] & !defs.0[index]);
        }
        result
    }

    /// Adds every register of `other`.
    fn union(&mut self, other: &Self) {
        for (word, more) in self.0.iter_mut().zip(other.0) {
            *word |= more;
        }
    }
}

/// Renames the program's registers into values.
pub(super) fn rename(program: &mut Program) {
    let (order, _) = reverse_postorder(program);
    let (live_in, live_out) = liveness(program, &order);
    let count = program.blocks.len();
    let mut next = 0_u32;
    let mut fresh = || {
        let value = Value(next);
        next += 1;
        value
    };
    let mut outgoing: Vec<Vec<(Register, Value)>> = vec![Vec::new(); count];
    let mut inputs = Vec::new();
    for &block in &order {
        let mut current: Vec<(Register, Value)> = Vec::new();
        let predecessors = program.blocks[block].predecessors.clone();
        for register in live_in[block].registers() {
            let value = if block == 0 {
                let value = fresh();
                inputs.push((register, value));
                value
            } else if let [only] = predecessors.as_slice() {
                lookup(&outgoing[*only], register)
            } else {
                let value = fresh();
                program.blocks[block].phis.push(Phi {
                    register,
                    value,
                    arguments: Vec::new(),
                });
                value
            };
            set(&mut current, register, value);
        }
        for op in &mut program.blocks[block].ops {
            for (register, value) in &mut op.reads {
                *value = lookup(&current, *register);
            }
            for (register, value) in &mut op.writes {
                *value = fresh();
                set(&mut current, *register, *value);
            }
        }
        outgoing[block] = live_out[block]
            .registers()
            .map(|register| (register, lookup(&current, register)))
            .collect();
    }
    for block in &mut program.blocks {
        let predecessors = block.predecessors.clone();
        for phi in &mut block.phis {
            phi.arguments = predecessors
                .iter()
                .map(|&predecessor| lookup(&outgoing[predecessor], phi.register))
                .collect();
        }
    }
    program.inputs = inputs;
    program.values = next;
    remove_trivial_phis(program);
}

/// The value `register` has in `current`, or none yet.
fn lookup(current: &[(Register, Value)], register: Register) -> Value {
    current
        .iter()
        .find(|(known, _)| *known == register)
        .map_or(Value::UNSET, |(_, value)| *value)
}

/// Makes `value` the current value of `register`.
fn set(current: &mut Vec<(Register, Value)>, register: Register, value: Value) {
    if let Some(slot) = current.iter_mut().find(|(known, _)| *known == register) {
        slot.1 = value;
    } else {
        current.push((register, value));
    }
}

/// The registers live into and out of each block: a backward fixpoint over
/// the blocks of `order`.
fn liveness(program: &Program, order: &[usize]) -> (Vec<Set>, Vec<Set>) {
    let count = program.blocks.len();
    let mut uses = vec![Set::default(); count];
    let mut defs = vec![Set::default(); count];
    for (index, block) in program.blocks.iter().enumerate() {
        for op in &block.ops {
            for (register, _) in &op.reads {
                if !defs[index].contains(*register) {
                    uses[index].insert(*register);
                }
            }
            for (register, _) in &op.writes {
                defs[index].insert(*register);
            }
        }
    }
    let mut live_in = vec![Set::default(); count];
    let mut live_out = vec![Set::default(); count];
    let mut changed = true;
    while changed {
        changed = false;
        for &block in order.iter().rev() {
            let mut out = Set::default();
            for successor in program.blocks[block].exit.successors() {
                if let Some(incoming) = live_in.get(successor) {
                    out.union(incoming);
                }
            }
            let incoming = Set::transfer(&uses[block], &out, &defs[block]);
            if incoming != live_in[block] || out != live_out[block] {
                live_in[block] = incoming;
                live_out[block] = out;
                changed = true;
            }
        }
    }
    (live_in, live_out)
}

/// The representative of `value` through the replacements, compressing the
/// path.
fn find(replaced: &mut [u32], value: Value) -> Value {
    if value == Value::UNSET {
        return value;
    }
    let mut root = value.0;
    while let Some(&parent) = replaced.get(root as usize) {
        if parent == root {
            break;
        }
        root = parent;
    }
    let mut at = value.0;
    while let Some(&parent) = replaced.get(at as usize) {
        if parent == at {
            break;
        }
        if let Some(slot) = replaced.get_mut(at as usize) {
            *slot = root;
        }
        at = parent;
    }
    Value(root)
}

/// Replaces every phi whose arguments are one value or itself by that
/// value, until none is left, then rewrites the reads.
fn remove_trivial_phis(program: &mut Program) {
    let mut replaced: Vec<u32> = (0..program.values).collect();
    let mut changed = true;
    while changed {
        changed = false;
        for block in &mut program.blocks {
            let mut kept = Vec::with_capacity(block.phis.len());
            for phi in std::mem::take(&mut block.phis) {
                let own = find(&mut replaced, phi.value);
                let mut only: Option<Value> = None;
                let mut trivial = true;
                for argument in &phi.arguments {
                    let argument = find(&mut replaced, *argument);
                    if argument == own {
                        continue;
                    }
                    match only {
                        None => only = Some(argument),
                        Some(known) if known == argument => {}
                        Some(_) => {
                            trivial = false;
                            break;
                        }
                    }
                }
                match (trivial, only) {
                    (true, Some(value)) if value != Value::UNSET => {
                        if let Some(slot) = replaced.get_mut(phi.value.0 as usize) {
                            *slot = value.0;
                        }
                        changed = true;
                    }
                    _ => kept.push(phi),
                }
            }
            block.phis = kept;
        }
    }
    for block in &mut program.blocks {
        for phi in &mut block.phis {
            for argument in &mut phi.arguments {
                *argument = find(&mut replaced, *argument);
            }
        }
        for op in &mut block.ops {
            for (_, value) in &mut op.reads {
                *value = find(&mut replaced, *value);
            }
        }
    }
}
