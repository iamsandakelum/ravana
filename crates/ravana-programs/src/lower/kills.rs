//! The kills of the pixel programs `RAVANA_AMD_KILLS_LEAVE` names on an
//! AMD card: a lane whose compare decides that every last export of the
//! program leaves its pixel out is discarded where the compare is made,
//! rather than running on to the export as every other program's killed
//! lanes do. Only compares made once a lane, outside every loop, are taken.

use super::LowerInput;
use super::attempt::Attempt;
use crate::dxil::op::Operation;
use crate::front::ir::{Def, Op, Program, Value};
use crate::hash::FastMap;
use crate::lanes::bdd::{Atom, Node, Store};
use crate::lanes::form::LaneForm;
use crate::native::Stage;
use crate::stage_io::Io;

/// Whether `f` with the variable `variable` set to `value` is false
/// whatever every other variable is: each path of `f` to true takes
/// `variable`'s other way. `memo` holds the nodes answered so far.
pub(super) fn falls(
    store: &Store,
    f: Node,
    (variable, value): (u32, bool),
    memo: &mut FastMap<Node, bool>,
) -> bool {
    if f == Node::FALSE {
        return true;
    }
    if f == Node::TRUE {
        return false;
    }
    let tested = store.variable(f);
    if tested > variable {
        return false;
    }
    let (low, high) = store.cofactors(f, tested);
    if tested == variable {
        return if value { high } else { low } == Node::FALSE;
    }
    if let Some(&known) = memo.get(&f) {
        return known;
    }
    let fell =
        falls(store, low, (variable, value), memo) && falls(store, high, (variable, value), memo);
    memo.insert(f, fell);
    fell
}

/// Whether `block` of `ir` lies in a loop: whether it is reached again from
/// its own exit.
fn looped(ir: &Program, block: usize) -> bool {
    let mut seen = vec![false; ir.blocks.len()];
    let mut waiting: Vec<usize> = ir
        .blocks
        .get(block)
        .map_or_else(Vec::new, |body| body.exit.successors().collect());
    while let Some(next) = waiting.pop() {
        if next == block {
            return true;
        }
        if let Some(slot) = seen.get_mut(next)
            && !*slot
        {
            *slot = true;
            if let Some(body) = ir.blocks.get(next) {
                waiting.extend(body.exit.successors());
            }
        }
    }
    false
}

/// The compare results of a pixel program `ir` of lane form `lanes`, stage
/// I/O `io` and definitions `defs`, by the values naming their lane bits,
/// whose bit set to the value given leaves the pixel out at every last
/// export whatever else holds there, each made by an instruction outside
/// every loop: the lanes to discard where each is made. A last export
/// leaves a pixel out where the guard of the export, or what holds on
/// entering its block, is false. None for a program with no last export.
fn kill_bits(ir: &Program, lanes: &LaneForm, io: &Io, defs: &[Def]) -> FastMap<Value, bool> {
    let ends: Vec<[Node; 2]> = io
        .exports
        .iter()
        .filter(|export| export.done)
        .map(|export| {
            let site = export.site;
            let guard = lanes
                .guards
                .get(site.block)
                .and_then(|guards| guards.get(site.op))
                .copied()
                .flatten()
                .unwrap_or(Node::TRUE);
            let reach = lanes.reach.get(site.block).copied().unwrap_or(Node::TRUE);
            [guard, reach]
        })
        .collect();
    let mut kills = FastMap::default();
    let mut memo = FastMap::default();
    let mut variables: Vec<u32> = ends
        .iter()
        .flatten()
        .flat_map(|&node| lanes.store.support(node))
        .collect();
    variables.sort_unstable();
    variables.dedup();
    for variable in variables {
        let Some((Atom::Lane(value), _)) = lanes.store.atom_of(variable) else {
            continue;
        };
        let Some(&Def::Op { site: made, .. }) = defs.get(value.0 as usize) else {
            continue;
        };
        if ends.is_empty() || looped(ir, made.block) {
            continue;
        }
        for killing in [true, false] {
            let out = ends.iter().all(|ends| {
                ends.iter().any(|&end| {
                    memo.clear();
                    falls(&lanes.store, end, (variable, killing), &mut memo)
                })
            });
            if out {
                kills.insert(value, killing);
            }
        }
    }
    kills
}

/// The lanes `input`'s program discards at its kills, by the values naming
/// their compares' lane bits, where it is a pixel program on an AMD card
/// that `RAVANA_AMD_KILLS_LEAVE` names, its definitions `defs`: those
/// [`kill_bits`] finds; none for any other program.
pub(super) fn kills_of(input: &LowerInput<'_>, defs: &[Def]) -> FastMap<Value, bool> {
    if input.native.stage == Stage::Ps
        && input.host.amd
        && input.switches.kills_leave.holds(input.program)
    {
        kill_bits(
            &input.prepared.program,
            &input.prepared.lanes,
            &input.prepared.io,
            defs,
        )
    } else {
        FastMap::default()
    }
}

impl Attempt<'_> {
    /// Discards the lanes whose bit of a compare `op` wrote leaves their
    /// pixel out at the last export, in a program that leaves at its kills.
    pub(super) fn leave_at_kills(&mut self, op: &Op) {
        if self.kills.is_empty() {
            return;
        }
        for &(_, value) in &op.writes {
            let (Some(&killing), Some(&bit)) = (self.kills.get(&value), self.lane_bits.get(&value))
            else {
                continue;
            };
            let gone = if killing { bit } else { self.not(bit) };
            let types = self.out.types;
            let function =
                self.out
                    .module
                    .operation(Operation::Discard, types.void, types.void, &[types.bit]);
            self.out
                .module
                .call_operation(self.current, function, Operation::Discard, &[gone]);
        }
    }
}
