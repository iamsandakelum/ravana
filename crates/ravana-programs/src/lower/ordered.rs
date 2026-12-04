//! The primitive-ordered section of a pixel program. The console's compiler
//! makes rasterizer-ordered views into primitive-ordered pixel shading:
//! from the `s_setreg_b32` that writes hardware register 25, the packer,
//! along every path, to the `s_sendmsg` that ends the section or the
//! program's end, a wave waits until the waves holding earlier primitives'
//! samples of its pixels have left their sections. A host's rasterizer-
//! ordered views wait by themselves at their first access, so the section's
//! image accesses for writing become such views, the operand naming the
//! wave that left reads 0, and so does the collision-id input where the
//! program only takes its fields apart.

use std::collections::BTreeSet;

use crate::front::ir::{Program, Site, Value};
use crate::isa::fields::Field;

/// The hardware register `s_setreg_b32` writes to start the section: the
/// packer.
const PACKER: u16 = 25;

/// The bits of `s_setreg_b32`'s immediate naming the hardware register.
const REGISTER_ID: u16 = 0x3F;

/// The message id of `s_sendmsg` that ends the section.
const ORDERED_DONE: u16 = 7;

/// The bits of `s_sendmsg`'s immediate naming the message.
const MESSAGE_ID: u16 = 0xF;

/// The field `s_bfe_u32` takes of the collision id: two bits from bit 28,
/// which packer.
const PACKER_FIELD: u32 = 0x0002_001C;

/// The operand that names the wave that left its section.
pub(super) const EXITING_WAVE: u16 = 239;

/// Whether `op`, of a pixel program, starts the ordered section.
fn starts(name: &str, immediate: u16) -> bool {
    name == "s_setreg_b32" && immediate & REGISTER_ID == PACKER
}

/// Whether `op`, of a pixel program, ends the ordered section.
fn ends(name: &str, immediate: u16) -> bool {
    name == "s_sendmsg" && immediate & MESSAGE_ID == ORDERED_DONE
}

/// The instructions inside the ordered sections of `program`, walked
/// forward from each start: the start's block from the start on until an
/// end message; where none is met, every block it may go to, each entered
/// once, from its first instruction, likewise.
pub(super) fn ordered_section(program: &Program) -> BTreeSet<Site> {
    let mut inside = BTreeSet::new();
    let mut entered = vec![false; program.blocks.len()];
    let mut pending: Vec<(usize, usize)> = Vec::new();
    for (block, code) in program.blocks.iter().enumerate() {
        for (place, op) in code.ops.iter().enumerate() {
            if starts(op.machine.name(), op.fields.immediate) {
                pending.push((block, place));
            }
        }
    }
    while let Some((block, from)) = pending.pop() {
        let Some(code) = program.blocks.get(block) else {
            continue;
        };
        let mut ended = false;
        for (place, op) in code.ops.iter().enumerate().skip(from) {
            if ends(op.machine.name(), op.fields.immediate) {
                ended = true;
                break;
            }
            inside.insert(Site { block, op: place });
        }
        if ended {
            continue;
        }
        for next in code.exit.successors() {
            if let Some(seen) = entered.get_mut(next)
                && !*seen
            {
                *seen = true;
                pending.push((next, 0));
            }
        }
    }
    inside
}

/// Whether the input `value` of `program` is the collision id a program
/// only takes its fields apart from: no join
/// reads it, every instruction reading it is `s_bfe_u32` or `s_lshr_b32`,
/// and some `s_bfe_u32` takes the packer's field.
pub(super) fn only_taken_apart(program: &Program, value: Value) -> bool {
    let joined = program
        .blocks
        .iter()
        .flat_map(|block| &block.phis)
        .any(|phi| phi.arguments.contains(&value));
    if joined {
        return false;
    }
    let mut readers = program
        .blocks
        .iter()
        .flat_map(|block| &block.ops)
        .filter(|op| op.reads.iter().any(|&(_, read)| read == value))
        .peekable();
    if readers.peek().is_none() {
        return false;
    }
    let mut packer = false;
    for op in readers {
        match op.machine.name() {
            "s_lshr_b32" => {}
            "s_bfe_u32" => {
                packer |= op
                    .fields
                    .sources
                    .iter()
                    .any(|source| matches!(source, Some(Field::Literal(PACKER_FIELD))));
            }
            _ => return false,
        }
    }
    packer
}
