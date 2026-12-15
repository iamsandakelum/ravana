//! Gates over work no lane takes. A run of selects on one condition whose
//! chosen side is the only use of a cone of work before them, work that
//! reads and computes and does nothing else, gets a block of its own the
//! cone moves into, entered only when a lane of the wave takes that side,
//! as `WaveActiveAnyTrue` tells; the selects stay inside it, so each lane
//! of a mixed wave still takes its own side, and phis join the results
//! after. The console's work under a lane mask comes out of the
//! translation as work every lane computes and a select of its result, so
//! a host wave did all of it even where every console lane had it masked
//! off: such a wave now steps over it. Exact: the cone's instructions write
//! nothing, read no other lane's value and take no derivative, nothing
//! writes between where they stood and the selects, and their values reach
//! nothing but the selects. A pixel program takes none, as the vote leaves
//! out the helper lanes the quad's derivatives read.

use std::collections::{HashMap, HashSet};

use super::live::Effect;
use super::module::{Binary, Block, Instruction, Module, Op, Terminator, TypeDef, Value};
use super::op::Operation;

#[cfg(test)]
mod tests;

/// The most selects on one condition a gate takes.
const MOST_SELECTS: usize = 16;

/// How many instructions before its selects a gate looks back through for
/// the work they take.
const MOST_LOOKED: usize = 192;

/// The most gates a program takes.
const MOST_GATES: usize = 16;

/// The most blocks a program may have for gates to be looked for in it.
const MOST_BLOCKS: usize = 2048;

/// The least weight of work a gate steps over.
const LEAST_WEIGHT: u32 = 24;

/// The least instructions of work that samples no texture a gate steps
/// over, unless it reads memory [`LEAST_READS`] times.
const LEAST_PLAIN: usize = 18;

/// The least reads of memory of work that samples no texture and is
/// shorter than [`LEAST_PLAIN`] a gate steps over.
const LEAST_READS: u32 = 3;

/// The operations a gate may move, each with its weight and what it reads:
/// reads of textures at a level or a texel, of buffers and of constant
/// rows, and arithmetic.
const MOVABLE: [(Operation, u32, Reads); 37] = [
    (Operation::SampleLevel, 10, Reads::Texture),
    (Operation::SampleGrad, 10, Reads::Texture),
    (Operation::SampleCmpLevelZero, 10, Reads::Texture),
    (Operation::TextureLoad, 10, Reads::Texture),
    (Operation::TextureGather, 10, Reads::Texture),
    (Operation::TextureGatherCmp, 10, Reads::Texture),
    (Operation::BufferLoad, 4, Reads::Memory),
    (Operation::RawBufferLoad, 4, Reads::Memory),
    (Operation::CBufferLoadLegacy, 2, Reads::Memory),
    (Operation::FMad, 2, Reads::Nothing),
    (Operation::Fma, 2, Reads::Nothing),
    (Operation::Cos, 2, Reads::Nothing),
    (Operation::Sin, 2, Reads::Nothing),
    (Operation::Exp, 2, Reads::Nothing),
    (Operation::Log, 2, Reads::Nothing),
    (Operation::Sqrt, 2, Reads::Nothing),
    (Operation::Rsqrt, 2, Reads::Nothing),
    (Operation::FAbs, 1, Reads::Nothing),
    (Operation::Saturate, 1, Reads::Nothing),
    (Operation::IsNaN, 1, Reads::Nothing),
    (Operation::IsInf, 1, Reads::Nothing),
    (Operation::Frc, 1, Reads::Nothing),
    (Operation::RoundNe, 1, Reads::Nothing),
    (Operation::RoundNi, 1, Reads::Nothing),
    (Operation::RoundPi, 1, Reads::Nothing),
    (Operation::RoundZ, 1, Reads::Nothing),
    (Operation::Bfrev, 1, Reads::Nothing),
    (Operation::Countbits, 1, Reads::Nothing),
    (Operation::FirstbitLo, 1, Reads::Nothing),
    (Operation::FirstbitHi, 1, Reads::Nothing),
    (Operation::FirstbitSHi, 1, Reads::Nothing),
    (Operation::FMax, 1, Reads::Nothing),
    (Operation::FMin, 1, Reads::Nothing),
    (Operation::IMax, 1, Reads::Nothing),
    (Operation::IMin, 1, Reads::Nothing),
    (Operation::UMax, 1, Reads::Nothing),
    (Operation::UMin, 1, Reads::Nothing),
];

/// The operations a gate may move that cost next to nothing: conversions
/// of doubles and halves, sizes and handles.
const LIGHT: [Operation; 8] = [
    Operation::MakeDouble,
    Operation::SplitDouble,
    Operation::LegacyF32ToF16,
    Operation::LegacyF16ToF32,
    Operation::GetDimensions,
    Operation::AnnotateHandle,
    Operation::CreateHandleFromBinding,
    Operation::CreateHandleFromHeap,
];

/// What an instruction a gate may move reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reads {
    /// Nothing.
    Nothing,
    /// A texture.
    Texture,
    /// A buffer or constants.
    Memory,
}

/// A gate found: the block of its selects, where the run of them starts
/// and ends, their condition, the side the work is taken on, the work in
/// its order, and its weight.
#[derive(Debug)]
struct Gate {
    /// The block.
    block: usize,
    /// The first select's place in the block.
    start: usize,
    /// The place after the last.
    end: usize,
    /// Their condition.
    condition: Value,
    /// Whether the work is taken where the condition holds.
    taken: bool,
    /// The instructions of the work, in their order.
    work: Vec<u32>,
    /// Its weight.
    weight: u32,
}

impl Module {
    /// Gives the work no lane takes gates of their own, as the module's
    /// documentation says: in each block the run of selects whose work
    /// weighs most, [`MOST_GATES`] in all at most, in a module of
    /// [`MOST_BLOCKS`] blocks or fewer; how many were made.
    pub(crate) fn gate(&mut self) -> usize {
        if self.blocks.is_empty() || self.blocks.len() > MOST_BLOCKS {
            return 0;
        }
        let reads = self.reads();
        let mut made = 0;
        for block in 0..self.blocks.len() {
            if made == MOST_GATES {
                break;
            }
            if self.blocks[block].terminator.is_none() {
                continue;
            }
            if let Some(gate) = self.heaviest(block, &reads) {
                self.split(gate);
                made += 1;
            }
        }
        made
    }

    /// How many times each instruction's value is read, by the blocks'
    /// instructions and terminators.
    fn reads(&self) -> Vec<u32> {
        let mut reads = vec![0_u32; self.instructions.len()];
        let mut count = |value: Value| {
            if let Value::Instruction(at) = value
                && let Some(count) = reads.get_mut(at as usize)
            {
                *count += 1;
            }
        };
        for data in &self.blocks {
            for &at in &data.instructions {
                self.instructions[at as usize]
                    .op
                    .for_each_operand(&mut count);
            }
            match &data.terminator {
                Some(Terminator::Branch(condition, ..)) => count(*condition),
                Some(Terminator::Switch(value, ..)) => count(*value),
                _ => {}
            }
        }
        reads
    }

    /// Whether the select `at` gives a value a phi may join: an integer or
    /// a float.
    fn joinable(&self, at: u32) -> bool {
        matches!(
            self.definition(self.instructions[at as usize].ty),
            TypeDef::Int(_) | TypeDef::Half | TypeDef::Float | TypeDef::Double
        )
    }

    /// The gate whose work weighs most among the runs of selects on one
    /// condition of `block`, each side of each run looked at as
    /// [`Module::work`] does with the instructions' `reads`; none where no
    /// run's work is worth a gate.
    fn heaviest(&self, block: usize, reads: &[u32]) -> Option<Gate> {
        let instructions = &self.blocks[block].instructions;
        let mut best: Option<Gate> = None;
        let mut start = 0;
        while start < instructions.len() {
            let Op::Select(condition @ Value::Instruction(_), ..) =
                self.instructions[instructions[start] as usize].op
            else {
                start += 1;
                continue;
            };
            let mut end = start + 1;
            while end < instructions.len()
                && end - start < MOST_SELECTS
                && matches!(self.instructions[instructions[end] as usize].op,
                    Op::Select(other, ..) if other == condition)
            {
                end += 1;
            }
            if instructions[start..end].iter().all(|&at| self.joinable(at)) {
                for taken in [true, false] {
                    let Some((work, weight)) = self.work(block, (start, end), taken, reads) else {
                        continue;
                    };
                    if best.as_ref().is_none_or(|gate| weight > gate.weight) {
                        best = Some(Gate {
                            block,
                            start,
                            end,
                            condition,
                            taken,
                            work,
                            weight,
                        });
                    }
                }
            }
            start = end;
        }
        best
    }

    /// What instruction `at` weighs and reads where a gate may move it:
    /// arithmetic, conversions, comparisons, fields, choices and the
    /// operations [`MOVABLE`] and [`LIGHT`] name; none for anything else,
    /// whatever writes, reads another lane's value, takes a derivative or
    /// samples with the quad's, and every load and address.
    fn movable(&self, at: u32) -> Option<(u32, Reads)> {
        let op = &self.instructions[at as usize].op;
        if matches!(self.effect(op), Effect::Writes | Effect::Lanes) {
            return None;
        }
        match op {
            Op::Binary(
                Binary::UDiv
                | Binary::SDiv
                | Binary::URem
                | Binary::SRem
                | Binary::FDiv
                | Binary::FRem,
                ..,
            ) => Some((2, Reads::Nothing)),
            Op::Binary(..) | Op::Cast(..) | Op::Compare(..) | Op::Extract(..) | Op::Select(..) => {
                Some((1, Reads::Nothing))
            }
            Op::Call(_, arguments) => {
                let code = self.int_value(*arguments.first()?)?;
                if LIGHT.iter().any(|&light| light as i64 == code) {
                    return Some((1, Reads::Nothing));
                }
                MOVABLE
                    .iter()
                    .find(|(operation, ..)| *operation as i64 == code)
                    .map(|&(_, weight, reads)| (weight, reads))
            }
            _ => None,
        }
    }

    /// The work of `block` the selects between `start` and `end` take on
    /// side `taken` and nothing else reads, by the instructions' `reads`:
    /// the instructions before the selects, [`MOST_LOOKED`] at most and
    /// none before one a gate may not move, every read of which is by the
    /// selects' side or by work found, in their order; and its weight.
    /// None where a select reads another of the run, or the work is too
    /// light for a gate.
    fn work(
        &self,
        block: usize,
        (start, end): (usize, usize),
        taken: bool,
        reads: &[u32],
    ) -> Option<(Vec<u32>, u32)> {
        let instructions = &self.blocks[block].instructions;
        let run = &instructions[start..end];
        let mut wanted: HashMap<u32, u32> = HashMap::new();
        for &at in run {
            let Op::Select(_, if_true, if_false) = self.instructions[at as usize].op else {
                return None;
            };
            let within =
                |value: Value| matches!(value, Value::Instruction(read) if run.contains(&read));
            if within(if_true) || within(if_false) {
                return None;
            }
            if let Value::Instruction(chosen) = if taken { if_true } else { if_false } {
                *wanted.entry(chosen).or_default() += 1;
            }
        }
        let mut work = Vec::new();
        let (mut weight, mut textures, mut memory) = (0_u32, 0_u32, 0_u32);
        for &at in instructions[..start].iter().rev().take(MOST_LOOKED) {
            let Some((cost, read)) = self.movable(at) else {
                break;
            };
            if wanted.get(&at) != reads.get(at as usize) {
                continue;
            }
            work.push(at);
            weight = weight.saturating_add(cost);
            textures += u32::from(read == Reads::Texture);
            memory += u32::from(read != Reads::Nothing);
            self.instructions[at as usize].op.for_each_operand(|value| {
                if let Value::Instruction(read) = value {
                    *wanted.entry(read).or_default() += 1;
                }
            });
        }
        let worth = weight >= LEAST_WEIGHT
            && (textures > 0 || memory >= LEAST_READS || work.len() >= LEAST_PLAIN);
        worth.then(|| {
            work.reverse();
            (work, weight)
        })
    }

    /// Appends an instruction of type `ty` doing `op` to `block` as it is.
    fn append(&mut self, block: Block, ty: super::module::Type, op: Op) -> Value {
        let at = u32::try_from(self.instructions.len()).unwrap_or(u32::MAX);
        self.instructions.push(Instruction { ty, op });
        self.blocks[block.0 as usize].instructions.push(at);
        Value::Instruction(at)
    }

    /// Gives `gate`'s work a block of its own, entered when a lane of the
    /// wave takes the gate's side, the selects there and phis after them:
    /// the instructions after the selects and the terminator go to a block
    /// after both, which the phis of the blocks it goes to name in the
    /// gate's block's place.
    fn split(&mut self, gate: Gate) {
        let here = Block(u32::try_from(gate.block).unwrap_or(u32::MAX));
        let inside = self.block();
        let after = self.block();
        let mut instructions = std::mem::take(&mut self.blocks[gate.block].instructions);
        let later = instructions.split_off(gate.end);
        let selects = instructions.split_off(gate.start);
        let moved: HashSet<u32> = gate.work.iter().copied().collect();
        instructions.retain(|at| !moved.contains(at));
        self.blocks[gate.block].instructions = instructions;
        self.blocks[inside.0 as usize].instructions = gate.work;
        let terminator = self.blocks[gate.block].terminator.take();
        let mut successors: Vec<Block> = match &terminator {
            Some(Terminator::Jump(to)) => vec![*to],
            Some(Terminator::Branch(_, if_true, if_false)) => vec![*if_true, *if_false],
            Some(Terminator::Switch(_, default, cases)) => std::iter::once(*default)
                .chain(cases.iter().map(|&(_, to)| to))
                .collect(),
            Some(Terminator::Return | Terminator::Unreachable) | None => Vec::new(),
        };
        successors.sort_unstable();
        successors.dedup();
        for successor in successors {
            let leading: Vec<u32> = self.blocks[successor.0 as usize]
                .instructions
                .iter()
                .copied()
                .take_while(|&at| matches!(self.instructions[at as usize].op, Op::Phi(_)))
                .collect();
            for at in leading {
                if let Op::Phi(incoming) = &mut self.instructions[at as usize].op {
                    for (_, from) in incoming.iter_mut().filter(|(_, from)| *from == here) {
                        *from = after;
                    }
                }
            }
        }
        self.blocks[after.0 as usize].terminator = terminator;
        let side = if gate.taken {
            gate.condition
        } else {
            let truth = self.bool(true);
            self.binary(here, Binary::Xor, gate.condition, truth)
        };
        let bit = self.int(1);
        let vote = self.operation(Operation::WaveAnyTrue, bit, bit, &[bit]);
        let any = self.call_operation(here, vote, Operation::WaveAnyTrue, &[side]);
        self.branch(here, any, inside, after);
        for &at in &selects {
            let Instruction { ty, op } = self.instructions[at as usize].clone();
            let Op::Select(condition, if_true, if_false) = op else {
                continue;
            };
            let chosen = self.append(inside, ty, Op::Select(condition, if_true, if_false));
            let skipped = if gate.taken { if_false } else { if_true };
            self.instructions[at as usize].op = Op::Phi(vec![(chosen, inside), (skipped, here)]);
        }
        self.jump(inside, after);
        let mut joined = selects;
        joined.extend(later);
        self.blocks[after.0 as usize].instructions = joined;
    }
}
