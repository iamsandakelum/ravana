//! Building the program form: blocks from the decoded code, scalars parked
//! in VGPR lanes taken back to scalar moves, an instruction for every
//! machine instruction that changes a result, and the exits; then loops
//! entered at more than one block are split and the registers renamed.

use super::FrontError;
use super::ir::{Block, Exit, Op, Program, Value};
use crate::isa::effects::{Access, Unusable, effects};
use crate::isa::fields::{Fields, fields};
use crate::isa::{self, Encoding, Flow, Instruction};

/// The instructions that save a scalar in a VGPR lane or restore it: a
/// program without them parks nothing.
const LANE: [&str; 2] = ["v_writelane_b32", "v_readlane_b32"];

/// One instruction's fields and register effects; none for an unknown
/// opcode.
pub(super) type Decoded = Option<(Fields, Result<Option<Access>, Unusable>)>;

/// The program form of the machine code `code`, which runs 64 lanes to a
/// wave when `wave64` and uses `vgprs` VGPRs.
///
/// # Errors
///
/// Returns [`FrontError::Isa`] when the code contradicts itself and
/// [`FrontError::Refusal`] when it does what the translation does not take.
pub fn build(code: &[u8], wave64: bool, vgprs: u16) -> Result<Program, FrontError> {
    let mut instructions = isa::decode(code).map_err(|error| FrontError::Isa {
        offset: u32::try_from(error.offset()).unwrap_or(u32::MAX),
        reason: error.reason(),
    })?;
    let flows: Vec<Flow> = (0..instructions.len())
        .map(|at| isa::flow_in(&instructions, at))
        .collect();
    let leaders = leaders(&instructions, &flows);
    let mut decoded: Option<Vec<Decoded>> = instructions
        .iter()
        .any(|instruction| LANE.contains(&instruction.name()))
        .then(|| {
            instructions
                .iter()
                .map(|instruction| decode(instruction, wave64, vgprs))
                .collect()
        });
    if let Some(list) = &mut decoded {
        super::park::park(&mut instructions, list, &flows, &leaders, wave64, vgprs);
    }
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
    for at in 0..instructions.len() {
        let entry = match &mut decoded {
            Some(list) => list.get_mut(at).and_then(Option::take),
            None => instructions
                .get(at)
                .and_then(|instruction| decode(instruction, wave64, vgprs)),
        };
        place(&mut program, &instructions, &flows, &leaders, at, entry)?;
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

/// The fields and register effects of `instruction`.
fn decode(instruction: &Instruction, wave64: bool, vgprs: u16) -> Decoded {
    instruction.op()?;
    let read = fields(instruction, wave64);
    let access = effects(instruction, &read, wave64, vgprs);
    Some((read, access))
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
const fn invalid(offset: u32, reason: &'static str) -> FrontError {
    FrontError::Isa { offset, reason }
}

/// Whether instruction `at` is a scalar conditional branch to the next
/// instruction: a plain jump, the instruction dropped.
fn to_next(instructions: &[Instruction], flows: &[Flow], at: usize) -> bool {
    let next = instructions.get(at + 1).map(|next| next.offset as usize);
    instructions
        .get(at)
        .is_some_and(|instruction| instruction.encoding == Encoding::Sopp)
        && matches!(flows.get(at), Some(Flow::Branch(target)) if usize::try_from(*target).ok() == next)
}

/// The exit of the block that instruction `at` ends; none when the block
/// goes on after it.
///
/// # Errors
///
/// Returns an invalid-code error when the code falls off its end or jumps
/// into a block.
pub(super) fn exit(
    instructions: &[Instruction],
    flows: &[Flow],
    leaders: &[usize],
    at: usize,
) -> Result<Option<Exit>, FrontError> {
    let Some(instruction) = instructions.get(at) else {
        return Ok(None);
    };
    let offset = instruction.offset;
    let next = instructions.get(at + 1);
    let next_block = next.and_then(|next| block_at(leaders, next.offset as usize));
    let flow = flows.get(at).copied().unwrap_or(Flow::Stop);
    if flow == Flow::Next && next.is_some() && next_block.is_none() {
        return Ok(None);
    }
    let falls_through = || next_block.ok_or_else(|| invalid(offset, "falls off the code"));
    let target_block = |target: isize| {
        usize::try_from(target)
            .ok()
            .and_then(|target| block_at(leaders, target))
            .ok_or_else(|| invalid(offset, "jump into a block"))
    };
    let exit = if to_next(instructions, flows, at) {
        Exit::Jump(falls_through()?)
    } else {
        match flow {
            Flow::Next => Exit::Jump(falls_through()?),
            Flow::Jump(target) => Exit::Jump(target_block(target)?),
            Flow::Branch(target) => Exit::Branch {
                taken: target_block(target)?,
                not_taken: falls_through()?,
            },
            Flow::Stop if instruction.name() == "s_setpc_b64" => Exit::Indirect,
            Flow::Stop => Exit::End,
        }
    };
    Ok(Some(exit))
}

/// Puts instruction `at`, decoded as `entry`, into its block: the block's
/// exit when the block ends with it, then its effects.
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
    entry: Decoded,
) -> Result<(), FrontError> {
    let Some(instruction) = instructions.get(at) else {
        return Ok(());
    };
    let offset = instruction.offset;
    let Some((read, access)) = entry else {
        return Err(FrontError::Refusal {
            offset,
            what: "unknown opcode",
        });
    };
    let block = block_of(leaders, offset as usize);
    let exit = exit(instructions, flows, leaders, at)?;
    if !to_next(instructions, flows, at) {
        match access {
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
    if let (Some(exit), Some(target)) = (exit, program.blocks.get_mut(block)) {
        target.exit = exit;
    }
    Ok(())
}
