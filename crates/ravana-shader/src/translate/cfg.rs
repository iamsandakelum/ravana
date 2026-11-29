//! A program's basic blocks: runs of instructions entered only at their
//! start, each ending at a branch, at the end of the program, or before an
//! instruction a branch lands on.

use std::collections::BTreeSet;

use crate::isa::{Flow, Instruction};

/// How a basic block ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Exit {
    /// Into the next block.
    Fall(usize),
    /// To a block, unconditionally.
    Jump(usize),
    /// To `taken` when the last instruction's condition holds, else to
    /// `fall`.
    Branch {
        /// The branch's target.
        taken: usize,
        /// The next block.
        fall: usize,
    },
    /// The program ends.
    End,
}

/// A basic block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BasicBlock {
    /// Its first instruction's index.
    pub(crate) start: usize,
    /// The index after its last instruction.
    pub(crate) end: usize,
    /// How it ends.
    pub(crate) exit: Exit,
    /// The blocks that come to it.
    pub(crate) predecessors: Vec<usize>,
}

impl BasicBlock {
    /// The blocks it goes to.
    pub(crate) fn successors(&self) -> Vec<usize> {
        match self.exit {
            Exit::Fall(next) | Exit::Jump(next) => vec![next],
            Exit::Branch { taken, fall } => vec![taken, fall],
            Exit::End => Vec::new(),
        }
    }
}

/// The blocks of `instructions`, decoded and ordered by offset; the first
/// block is the entry.
pub(crate) fn blocks(instructions: &[Instruction]) -> Vec<BasicBlock> {
    let index_of = |target: isize| {
        instructions
            .binary_search_by_key(&target, |instruction| {
                (instruction.offset as usize).cast_signed()
            })
            .ok()
    };
    let mut leaders = BTreeSet::from([0]);
    for (at, instruction) in instructions.iter().enumerate() {
        match instruction.flow() {
            Flow::Jump(target) | Flow::Branch(target) => {
                leaders.extend(index_of(target));
                leaders.insert(at + 1);
            }
            Flow::Stop => {
                leaders.insert(at + 1);
            }
            Flow::Next => {
                let contiguous = instructions
                    .get(at + 1)
                    .is_none_or(|next| next.offset as usize == instruction.next());
                if !contiguous {
                    leaders.insert(at + 1);
                }
            }
        }
    }
    let starts: Vec<usize> = leaders
        .into_iter()
        .filter(|&at| at < instructions.len())
        .collect();
    let block_of = |at: usize| starts.binary_search(&at).ok();
    let mut found: Vec<BasicBlock> = Vec::with_capacity(starts.len());
    for (number, &start) in starts.iter().enumerate() {
        let end = starts
            .get(number + 1)
            .copied()
            .unwrap_or(instructions.len());
        let last = &instructions[end - 1];
        let following = (end < instructions.len()
            && instructions[end].offset as usize == last.next())
        .then_some(number + 1);
        let exit = match last.flow() {
            Flow::Next => following.map_or(Exit::End, Exit::Fall),
            Flow::Stop => Exit::End,
            Flow::Jump(target) => index_of(target)
                .and_then(block_of)
                .map_or(Exit::End, Exit::Jump),
            Flow::Branch(target) => match (index_of(target).and_then(block_of), following) {
                (Some(taken), Some(fall)) => Exit::Branch { taken, fall },
                (Some(taken), None) => Exit::Jump(taken),
                (None, Some(fall)) => Exit::Fall(fall),
                (None, None) => Exit::End,
            },
        };
        found.push(BasicBlock {
            start,
            end,
            exit,
            predecessors: Vec::new(),
        });
    }
    for number in 0..found.len() {
        for successor in found[number].successors() {
            found[successor].predecessors.push(number);
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::{Exit, blocks};
    use crate::isa::decode;

    /// A conditional branch splits the program into a diamond's blocks.
    #[test]
    fn splits_at_branches() {
        let words = [
            0xBF88_0002_u32,
            0x7E00_0280,
            0xBF82_0001,
            0x7E00_0281,
            0xBF81_0000,
        ];
        let code: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
        let found = blocks(&decode(&code).unwrap());
        let exits: Vec<Exit> = found.iter().map(|block| block.exit).collect();
        assert_eq!(
            exits,
            [
                Exit::Branch { taken: 2, fall: 1 },
                Exit::Jump(3),
                Exit::Fall(3),
                Exit::End
            ]
        );
        assert_eq!(found[3].predecessors, [1, 2]);
    }
}
