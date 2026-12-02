//! Building the program form: blocks from the decoded code, an
//! instruction for every machine instruction that changes a result, and
//! the exits; then loops entered at more than one block are split and the
//! registers renamed.

use super::FrontError;
use super::ir::{Block, Exit, Op, Program, Value};
use crate::isa::effects::{Unusable, effects};
use crate::isa::fields::fields;
use crate::isa::{self, Encoding, Flow, Instruction};

/// The program form of the machine code `code`, which runs 64 lanes to a
/// wave when `wave64` and uses `vgprs` VGPRs.
///
/// # Errors
///
/// Returns [`FrontError::Isa`] when the code contradicts itself and
/// [`FrontError::Refusal`] when it does what the translation does not take.
pub fn build(code: &[u8], wave64: bool, vgprs: u16) -> Result<Program, FrontError> {
    let instructions = isa::decode(code).map_err(|error| FrontError::Isa {
        offset: 0,
        reason: error.to_string(),
    })?;
    let flows: Vec<Flow> = (0..instructions.len())
        .map(|at| isa::flow_in(&instructions, at))
        .collect();
    let leaders = leaders(&instructions, &flows);
    let mut program = Program {
        wave64,
        vgprs,
        blocks: leaders
            .iter()
            .map(|&offset| Block {
                offset: u32::try_from(offset).unwrap_or(u32::MAX),
                predecessors: Vec::new(),
                phis: Vec::new(),
                ops: Vec::new(),
                exit: Exit::End,
            })
            .collect(),
        inputs: Vec::new(),
        values: 0,
    };
    for (at, instruction) in instructions.iter().enumerate() {
        place(
            &mut program,
            &instructions,
            &flows,
            &leaders,
            at,
            instruction,
        )?;
    }
    program.link();
    if program
        .blocks
        .first()
        .is_some_and(|block| !block.predecessors.is_empty())
    {
        return Err(FrontError::Refusal {
            offset: 0,
            what: "a branch to the program entry",
        });
    }
    super::loops::split(&mut program)?;
    super::ssa::rename(&mut program);
    Ok(program)
}

/// The offsets blocks start at, sorted: the entry, every target, and the
/// instruction after any that does not simply go on.
fn leaders(instructions: &[Instruction], flows: &[Flow]) -> Vec<usize> {
    let mut leaders = vec![0];
    for (at, flow) in flows.iter().enumerate() {
        if let Flow::Jump(target) | Flow::Branch(target) = flow
            && let Ok(target) = usize::try_from(*target)
        {
            leaders.push(target);
        }
        if *flow != Flow::Next
            && let Some(next) = instructions.get(at + 1)
        {
            leaders.push(next.offset as usize);
        }
    }
    leaders.sort_unstable();
    leaders.dedup();
    leaders
}

/// The block that starts at `offset`.
fn block_at(leaders: &[usize], offset: usize) -> Option<usize> {
    leaders.binary_search(&offset).ok()
}

/// The block the instruction at `offset` lies in: that of the last leader
/// at or before it.
fn block_of(leaders: &[usize], offset: usize) -> usize {
    match leaders.binary_search(&offset) {
        Ok(index) => index,
        Err(index) => index.saturating_sub(1),
    }
}

/// An invalid-code error at `offset`.
fn invalid(offset: u32, reason: &str) -> FrontError {
    FrontError::Isa {
        offset,
        reason: reason.to_owned(),
    }
}

/// Puts the instruction `at`, `instruction`, into its block: its effects,
/// and the block's exit when the block ends with it.
///
/// # Errors
///
/// Returns the instruction's refusal or invalid code.
fn place(
    program: &mut Program,
    instructions: &[Instruction],
    flows: &[Flow],
    leaders: &[usize],
    at: usize,
    instruction: &Instruction,
) -> Result<(), FrontError> {
    let offset = instruction.offset;
    if instruction.op().is_none() {
        return Err(FrontError::Refusal {
            offset,
            what: "unknown opcode",
        });
    }
    let block = block_of(leaders, offset as usize);
    let next = instructions.get(at + 1);
    let next_block = next.and_then(|next| block_at(leaders, next.offset as usize));
    let flow = flows.get(at).copied().unwrap_or(Flow::Stop);
    let target_block = |target: isize| {
        usize::try_from(target)
            .ok()
            .and_then(|target| block_at(leaders, target))
            .ok_or_else(|| invalid(offset, "jump into a block"))
    };
    let falls_through =
        |next_block: Option<usize>| next_block.ok_or_else(|| invalid(offset, "falls off the code"));
    let to_next = matches!(flow, Flow::Branch(target) if usize::try_from(target).ok() == next.map(|next| next.offset as usize))
        && instruction.encoding == Encoding::Sopp;
    let ends = flow != Flow::Next
        || next.is_none_or(|next| block_at(leaders, next.offset as usize).is_some());
    let wave64 = program.wave64;
    let vgprs = program.vgprs;
    if !to_next {
        let read = fields(instruction, wave64);
        match effects(instruction, &read, wave64, vgprs) {
            Ok(Some(access)) => {
                let mut reads = access.reads;
                for register in &access.writes {
                    if register.is_vector() && !reads.contains(register) {
                        reads.push(*register);
                    }
                }
                if let Some(target) = program.blocks.get_mut(block) {
                    target.ops.push(Op {
                        machine: *instruction,
                        fields: read,
                        reads: reads
                            .into_iter()
                            .map(|register| (register, Value::UNSET))
                            .collect(),
                        writes: access
                            .writes
                            .into_iter()
                            .map(|register| (register, Value::UNSET))
                            .collect(),
                    });
                }
            }
            Ok(None) => {}
            Err(Unusable::Refused(what)) => return Err(FrontError::Refusal { offset, what }),
            Err(Unusable::Invalid(reason)) => return Err(invalid(offset, reason)),
        }
    }
    if !ends {
        return Ok(());
    }
    let exit = if to_next {
        Exit::Jump(falls_through(next_block)?)
    } else {
        match flow {
            Flow::Next => Exit::Jump(falls_through(next_block)?),
            Flow::Jump(target) => Exit::Jump(target_block(target)?),
            Flow::Branch(target) => Exit::Branch {
                taken: target_block(target)?,
                not_taken: falls_through(next_block)?,
            },
            Flow::Stop if instruction.name() == "s_setpc_b64" => Exit::Indirect,
            Flow::Stop => Exit::End,
        }
    };
    if let Some(target) = program.blocks.get_mut(block) {
        target.exit = exit;
    }
    Ok(())
}
