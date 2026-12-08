//! Writes that leave some of a VGPR's old bits. The program form gives
//! every VGPR an instruction writes as one it reads too: the word the
//! lanes it skips, and the bits it does not write, keep. A write keeps it
//! where a lane may skip the instruction, under a guard the lane form gives
//! or in the region of a mark, or where it writes part of the register:
//! through a lane shuffle's masks, sub-dword addressing, a destination half
//! select, a 16-bit result or a 16-bit load, or as a lane write or a
//! relative move.

use super::attempt::Attempt;
use crate::front::ir::{Op, Site};
use crate::isa::Ty;
use crate::lanes::bdd::Node;

/// The vector instructions that write one lane, or one register of
/// several, of what they name.
const PART_WRITERS: [&str; 5] = [
    "v_writelane_b32",
    "v_movreld_b32",
    "v_movrelsd_b32",
    "v_movrelsd_2_b32",
    "v_swaprel_b32",
];

/// The operand select bit that picks the half of the destination written.
const DESTINATION_HALF: u8 = 8;

/// Whether `op` writes only part of a VGPR it names in a lane that runs
/// it.
pub(super) fn writes_part(op: &Op) -> bool {
    let modifiers = op.fields.modifiers;
    let name = op.machine.name();
    let sixteen = op
        .machine
        .op()
        .is_some_and(|code| matches!(code.defs.first(), Some(Ty::F16 | Ty::U16)));
    modifiers.dpp.is_some()
        || modifiers.sdwa.is_some()
        || modifiers.opsel & DESTINATION_HALF != 0
        || sixteen
        || name.contains("d16")
        || PART_WRITERS.contains(&name)
}

impl Attempt<'_> {
    /// Whether `op`, at `site`, may leave some of a VGPR's old bits in
    /// what it writes: it writes part of the register, or a lane may skip
    /// it.
    pub(super) fn keeps_old(&self, site: Site, op: &Op) -> bool {
        let guarded = self
            .lanes
            .guards
            .get(site.block)
            .and_then(|guards| guards.get(site.op))
            .copied()
            .flatten()
            .is_some_and(|node| node != Node::TRUE);
        guarded || self.behind_mark(site.block) || writes_part(op)
    }
}
