//! The shapes of a body the D3D12-to-Vulkan layer's translator needs,
//! given under the compatibility layer that runs Windows programs on
//! Linux: every return made in one block, and every loop gone back to from
//! one block, its latch, as the PC's compiler writes a body. Some builds of
//! the layer's translator write a loop left both by returning and by going
//! on to code reached from outside it so that it is left by neither of the
//! ways out they declare, end the process on a block going back to two
//! loops' headers, or never finish a loop gone back to from two blocks.
//! Each change is exact: the body computes the same values and has the
//! same effects.

use super::module::{Block, Module, Op, Terminator};
use super::pairs::{dominators, reverse_postorder, targets};

#[cfg(test)]
mod tests;

/// The blocks each block of `module` goes to, in its terminator's order.
fn graph(module: &Module) -> Vec<Vec<usize>> {
    module
        .blocks
        .iter()
        .map(|block| targets(block.terminator.as_ref()))
        .collect()
}

/// Whether `a` dominates `b`, by the immediate dominators `dominator`.
fn dominates(dominator: &[usize], a: usize, mut b: usize) -> bool {
    loop {
        if a == b {
            return true;
        }
        let up = dominator[b];
        if up == usize::MAX || up == b {
            return false;
        }
        b = up;
    }
}

impl Module {
    /// Sends every return to one block of its own that returns, where two
    /// or more blocks control reaches return. Whether it did.
    pub(crate) fn one_return(&mut self) -> bool {
        let successors = graph(self);
        let returning: Vec<usize> = reverse_postorder(&successors, 0)
            .into_iter()
            .filter(|&block| matches!(self.blocks[block].terminator, Some(Terminator::Return)))
            .collect();
        if returning.len() < 2 {
            return false;
        }
        let exit = self.block();
        self.ret(exit);
        for block in returning {
            self.jump(Block(index(block)), exit);
        }
        true
    }

    /// Gives every loop one latch: a block going back to the headers of
    /// two or more loops goes back to each but the innermost through a
    /// latch of its own, then a header gone back to from two or more
    /// blocks is gone back to through one latch they all go to, its phis'
    /// values along those edges joined there. Whether anything changed.
    pub(crate) fn one_latch(&mut self) -> bool {
        let split = self.split_shared_latches();
        let joined = self.join_latches();
        split || joined
    }

    /// Gives a block going back to two or more loops' headers a latch of
    /// its own for each but the innermost, whose header every other one
    /// dominates. Whether any was given.
    fn split_shared_latches(&mut self) -> bool {
        let successors = graph(self);
        let dominator = dominators(&successors, 0);
        let mut changed = false;
        for block in reverse_postorder(&successors, 0) {
            let mut headers: Vec<usize> = successors[block]
                .iter()
                .copied()
                .filter(|&to| dominates(&dominator, to, block))
                .collect();
            headers.sort_unstable();
            headers.dedup();
            if headers.len() < 2 {
                continue;
            }
            let inner = headers.iter().copied().find(|&header| {
                headers
                    .iter()
                    .all(|&other| dominates(&dominator, other, header))
            });
            for header in headers.into_iter().filter(|&header| Some(header) != inner) {
                let latch = self.block();
                self.jump(latch, Block(index(header)));
                self.retarget(block, header, latch);
                self.come_from(header, block, latch);
                changed = true;
            }
        }
        changed
    }

    /// Gives a header gone back to from two or more blocks one latch they
    /// all go back through: each of its phis takes, from the latch, the
    /// one value those blocks give, or a phi of the latch joining theirs.
    /// Whether any was given.
    fn join_latches(&mut self) -> bool {
        let successors = graph(self);
        let dominator = dominators(&successors, 0);
        let order = reverse_postorder(&successors, 0);
        let mut predecessors = vec![Vec::new(); successors.len()];
        for &block in &order {
            for &to in &successors[block] {
                if !predecessors[to].contains(&block) {
                    predecessors[to].push(block);
                }
            }
        }
        let mut changed = false;
        for &header in &order {
            let back: Vec<usize> = predecessors[header]
                .iter()
                .copied()
                .filter(|&from| dominates(&dominator, header, from))
                .collect();
            if back.len() < 2 {
                continue;
            }
            let latch = self.block();
            self.jump(latch, Block(index(header)));
            for phi in self.phis(header).to_vec() {
                let Op::Phi(incoming) = &self.instructions[phi as usize].op else {
                    continue;
                };
                let (round, mut kept): (Vec<_>, Vec<_>) = incoming
                    .iter()
                    .copied()
                    .partition(|&(_, from)| back.contains(&(from.0 as usize)));
                let Some(&(first, _)) = round.first() else {
                    continue;
                };
                let value = if round.iter().all(|&(value, _)| value == first) {
                    first
                } else {
                    let joined = self.phi(latch, self.instructions[phi as usize].ty);
                    for (value, from) in round {
                        self.incoming(joined, value, from);
                    }
                    joined
                };
                kept.push((value, latch));
                self.instructions[phi as usize].op = Op::Phi(kept);
            }
            for &from in &back {
                self.retarget(from, header, latch);
            }
            changed = true;
        }
        changed
    }

    /// Makes `block` go to `to` wherever it went to `from`.
    fn retarget(&mut self, block: usize, from: usize, to: Block) {
        let moved = |target: &mut Block| {
            if target.0 as usize == from {
                *target = to;
            }
        };
        match &mut self.blocks[block].terminator {
            Some(Terminator::Jump(target)) => moved(target),
            Some(Terminator::Branch(_, if_true, if_false)) => {
                moved(if_true);
                moved(if_false);
            }
            Some(Terminator::Switch(_, default, cases)) => {
                moved(default);
                for (_, target) in cases {
                    moved(target);
                }
            }
            Some(Terminator::Return | Terminator::Unreachable) | None => {}
        }
    }

    /// Makes the phis of `block` take from `now` what they took from
    /// `was`.
    fn come_from(&mut self, block: usize, was: usize, now: Block) {
        for phi in self.phis(block).to_vec() {
            if let Op::Phi(incoming) = &mut self.instructions[phi as usize].op {
                for (_, from) in incoming.iter_mut() {
                    if from.0 as usize == was {
                        *from = now;
                    }
                }
            }
        }
    }
}

/// `at` as a block's index, which stays far below 2^32.
fn index(at: usize) -> u32 {
    u32::try_from(at).unwrap_or(u32::MAX)
}
