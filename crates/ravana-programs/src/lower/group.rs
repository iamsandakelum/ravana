//! The blocks every thread of a group runs alike: those in no region of a
//! branch whose condition may differ between the group's console waves. A
//! branch is taken alike when its condition tests SCCs alike over the
//! group alone; a value is alike when it is user data or the group's id, a
//! scalar instruction's result over alike values in a block run alike, or
//! a join's whose arguments are alike and whose block and every block
//! coming in are run alike, narrowed from every value alike to a fixpoint.
//! A mesh program's halves meet on their own only in such blocks: on the
//! RTX 5070 a mesh workgroup's warps run a region whose branch may differ
//! between them one after another, so a meeting inside never meets.

use super::attempt::Attempt;
use crate::front::ir::{Program, Value};
use crate::lanes::bdd::Atom;
use crate::lanes::form::{LaneExit, LaneForm};
use crate::lanes::regions::Regions;
use crate::stage_io::Meaning;

/// Scalar instructions whose results differ between waves whatever they
/// read: hardware registers and clocks.
pub(super) const PER_WAVE: [&str; 3] = ["s_getreg_b32", "s_memtime", "s_memrealtime"];

impl Attempt<'_> {
    /// Whether every thread of the group runs `block` alike, as
    /// [`alike_blocks`] finds once over the program, with user data and
    /// the group's id alike on entry; never where a block leaves by an
    /// address in registers.
    pub(super) fn group_runs_alike(&self, block: usize) -> bool {
        self.group_alike_blocks()
            .is_some_and(|every| every.get(block).copied().unwrap_or(false))
    }

    /// Whether every thread of the group runs each block alike, as
    /// [`alike_blocks`] finds once over the program, with user data and the
    /// group's id alike on entry; none where a block leaves by an address in
    /// registers.
    pub(super) fn group_alike_blocks(&self) -> Option<&[bool]> {
        self.group_alike
            .get_or_init(|| alike_blocks(self.ir, self.lanes, |value| self.entered_alike(value)))
            .as_deref()
    }

    /// Whether every thread of the group enters with `value` alike: user
    /// data or the group's id.
    pub(super) fn entered_alike(&self, value: Value) -> bool {
        self.trace.params.contains_key(&value)
            || matches!(
                self.io.inputs.get(&value),
                Some(Meaning::GroupId(_) | Meaning::MeshGroup)
            )
    }
}

/// Whether every thread of the group runs each block of `program`, whose
/// lane form is `lanes`, alike, the entry values `alike_input` says alike:
/// every branch taken alike to begin with, narrowed until the branches
/// taken alike over the values alike in the blocks run alike are those
/// assumed; none where a block leaves by an address in registers.
pub(super) fn alike_blocks(
    program: &Program,
    lanes: &LaneForm,
    alike_input: impl Fn(Value) -> bool,
) -> Option<Vec<bool>> {
    let count = program.blocks.len();
    let mut taken_alike = vec![true; count];
    loop {
        let regions = Regions::of_group(program, lanes, &taken_alike)?;
        let every: Vec<bool> = (0..count).map(|block| regions.every_lane(block)).collect();
        let values = alike_values(program, &every, &alike_input);
        let next: Vec<bool> = (0..count)
            .map(|block| taken_alike[block] && branch_alike(lanes, block, &values))
            .collect();
        if next == taken_alike {
            return Some(every);
        }
        taken_alike = next;
    }
}

/// Whether the branch ending `block`, if it ends in one to two blocks, is
/// taken alike by every thread of the group: the whole console wave does
/// not take it by its lanes, and its condition tests SCCs `values` holds
/// alike, and nothing else.
fn branch_alike(lanes: &LaneForm, block: usize, values: &[bool]) -> bool {
    let Some(&LaneExit::Branch {
        when,
        taken,
        not_taken,
    }) = lanes.exits.get(block)
    else {
        return true;
    };
    if taken == not_taken {
        return true;
    }
    if lanes.wide.contains(&block) {
        return false;
    }
    let store = &lanes.store;
    store.support(when).into_iter().all(|variable| {
        matches!(
            store.atom_of(variable),
            Some((Atom::Uniform(value), _)) if holds(values, value)
        )
    })
}

/// Whether each value of `program` is alike over the group, `every`
/// saying which blocks every thread runs alike: narrowed from every value
/// alike, the entry values as `alike_input` says, until nothing changes.
fn alike_values(
    program: &Program,
    every: &[bool],
    alike_input: impl Fn(Value) -> bool,
) -> Vec<bool> {
    let mut alike = vec![true; program.values as usize];
    for &(_, value) in &program.inputs {
        if !alike_input(value) {
            mark(&mut alike, value);
        }
    }
    let runs = |block: usize| every.get(block).copied().unwrap_or(false);
    let mut changed = true;
    while changed {
        changed = false;
        for (index, block) in program.blocks.iter().enumerate() {
            let joined = runs(index) && block.predecessors.iter().all(|&from| runs(from));
            for phi in &block.phis {
                let kept = joined
                    && phi
                        .arguments
                        .iter()
                        .all(|&argument| holds(&alike, argument));
                if !kept && holds(&alike, phi.value) {
                    mark(&mut alike, phi.value);
                    changed = true;
                }
            }
            for op in &block.ops {
                let name = op.machine.name();
                let kept = runs(index)
                    && name.starts_with("s_")
                    && !PER_WAVE.contains(&name)
                    && op.reads.iter().all(|&(_, value)| holds(&alike, value));
                if kept {
                    continue;
                }
                for &(_, value) in &op.writes {
                    if holds(&alike, value) {
                        mark(&mut alike, value);
                        changed = true;
                    }
                }
            }
        }
    }
    alike
}

/// Whether `values` holds `value` alike.
fn holds(values: &[bool], value: Value) -> bool {
    values.get(value.0 as usize).copied().unwrap_or(false)
}

/// Marks `value` not alike in `values`.
fn mark(values: &mut [bool], value: Value) {
    if let Some(slot) = values.get_mut(value.0 as usize) {
        *slot = false;
    }
}
