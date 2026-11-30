//! Which blocks every wave of a group runs alike: the same number of times,
//! in the same order, so that a barrier there finds every wave. A branch
//! every wave takes alike tests scalars every wave holds alike: what the
//! group starts with alike, what is loaded from where that points, and what
//! is made of them outside the blocks only some waves run.

use super::cfg::{BasicBlock, Exit, join, region};
use crate::isa::{Encoding, Instruction};

/// Scalar register fields, a bit each, the condition code in the place of
/// `NULL`.
type Set = u128;

/// Whether `instruction`, reading and writing the scalars `read` and
/// `written`, `held` alike before it, leaves what it writes alike: a scalar
/// instruction reading only scalars held alike, not of the wave's own
/// state, in a block every wave runs alike, as `apart` says it is not.
fn stays_alike(instruction: &Instruction, read: Set, held: Set, apart: bool) -> bool {
    let scalar = matches!(
        instruction.encoding,
        Encoding::Sop1 | Encoding::Sop2 | Encoding::Sopk | Encoding::Sopc | Encoding::Smem
    );
    let name = instruction.name();
    let own = name.starts_with("s_getreg")
        || name.starts_with("s_memtime")
        || name.starts_with("s_memrealtime")
        || name.contains("atomic");
    scalar && !apart && !own && read & !held == 0
}

/// The scalars every wave holds alike where each block starts, `None`
/// where nothing comes, `alike` held where the program starts, `reads` and
/// `writes` what each instruction reads and may write, in blocks only some
/// waves run as `apart` says.
fn holding(
    instructions: &[Instruction],
    blocks: &[BasicBlock],
    (reads, writes): (&[Set], &[Set]),
    alike: Set,
    apart: &[bool],
) -> Vec<Option<Set>> {
    let mut entries: Vec<Option<Set>> = vec![None; blocks.len()];
    if let Some(first) = entries.first_mut() {
        *first = Some(alike);
    }
    let mut pending = vec![0_usize];
    while let Some(at) = pending.pop() {
        let Some(mut held) = entries[at] else {
            continue;
        };
        for index in blocks[at].start..blocks[at].end {
            held = if stays_alike(&instructions[index], reads[index], held, apart[at]) {
                held | writes[index]
            } else {
                held & !writes[index]
            };
        }
        for next in blocks[at].successors() {
            let merged = entries[next].map_or(held, |known| known & held);
            if entries[next] != Some(merged) {
                entries[next] = Some(merged);
                pending.push(next);
            }
        }
    }
    entries
}

/// The blocks a branch from block `at` with ways `taken` and `fall` lets
/// waves run apart: until both ways meet, or everything after where a way
/// may end the program.
fn diverging(blocks: &[BasicBlock], taken: usize, fall: usize) -> Vec<bool> {
    let stop = join(blocks, taken, fall).unwrap_or(usize::MAX);
    let (a, b) = (region(blocks, taken, stop), region(blocks, fall, stop));
    a.into_iter().zip(b).map(|(a, b)| a || b).collect()
}

/// The blocks every wave of a group runs alike, running `instructions` in
/// `blocks`, `reads` and `writes` the scalars each instruction reads and
/// may write, `alike` the scalars every wave starts with alike, `grouped`
/// the blocks whose branches every wave takes alike whatever they test:
/// blocks no branch on scalars some waves may hold otherwise lets waves run
/// apart in.
pub(super) fn converged(
    instructions: &[Instruction],
    blocks: &[BasicBlock],
    (reads, writes): (&[Set], &[Set]),
    (alike, grouped): (Set, &[bool]),
) -> Vec<bool> {
    let mut apart = vec![false; blocks.len()];
    loop {
        let entries = holding(instructions, blocks, (reads, writes), alike, &apart);
        let mut next = apart.clone();
        for (at, block) in blocks.iter().enumerate() {
            let (Exit::Branch { taken, fall }, Some(mut held)) = (block.exit, entries[at]) else {
                continue;
            };
            for index in block.start..block.end - 1 {
                held = if stays_alike(&instructions[index], reads[index], held, apart[at]) {
                    held | writes[index]
                } else {
                    held & !writes[index]
                };
            }
            if grouped[at] || reads[block.end - 1] & !held == 0 || taken == fall {
                continue;
            }
            for (block, within) in diverging(blocks, taken, fall).into_iter().enumerate() {
                next[block] |= within;
            }
        }
        if next == apart {
            return apart.into_iter().map(|apart| !apart).collect();
        }
        apart = next;
    }
}
