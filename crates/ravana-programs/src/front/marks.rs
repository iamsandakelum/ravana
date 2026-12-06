//! Marks of the branches a stripped form leaves out. The console takes an
//! `s_cbranch_execz` only when no lane of its wave is left, and then runs
//! nothing of what the branch skips; a stripped form walks every lane
//! through it. Kept as the last instruction of a block that now only goes
//! on, the branch marks where the lowering asks whether the wave has a lane
//! left: a wave with none ends at an early-out, or walks the region behind
//! a skip inert, leaving each loop of the region at the loop's next test by
//! the way a lane with no part in it takes. A branch whose region is not
//! all behind it, or holds a loop such a wave could go round, stays a
//! branch.

use super::graph::{dominates, dominators, reverse_postorder};
use super::ir::{Exit, Program};
use crate::isa::Encoding;

/// The branch marks keep.
pub const MARK: &str = "s_cbranch_execz";

/// A distance no way covers: a block from which no way leads out of a loop
/// without going round it.
const NEVER: usize = usize::MAX;

/// A branch a stripped form left out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Left {
    /// The block the branch closed, which now only goes on.
    pub block: usize,
    /// Per block, whether the console runs it only when some lane of the
    /// wave is left at the branch: the blocks reached from the branch's
    /// block without passing its target.
    pub region: Vec<bool>,
    /// Whether the branch left the program, an early-out; else it skipped
    /// to where its region ends up anyway.
    pub ends: bool,
}

/// The way out of a loop for a lane with no part in it: see [`ways`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Way {
    /// The successor to take.
    pub to: usize,
    /// The header of the innermost loop around the block.
    pub header: usize,
    /// Whether the branch tests a lane mask and this is not the way of a
    /// lane outside the mask: the only way out of the loop lies behind code
    /// for lanes in the mask.
    pub against: bool,
}

/// The branches a stripped form of `program` left out, in block order: each
/// block ending in [`MARK`] that only goes on. Its region runs to the
/// branch's target; it is an early-out where the region reaches the end of
/// the program, its target dropped, or the target ends the program running
/// only program control.
pub fn left(program: &Program) -> Vec<Left> {
    let count = program.blocks.len();
    let mut found = Vec::new();
    for (block, body) in program.blocks.iter().enumerate() {
        let (Exit::Jump(first), Some(last)) = (body.exit, body.ops.last()) else {
            continue;
        };
        if last.machine.name() != MARK {
            continue;
        }
        let target = last.machine.branch_target();
        let at_target = |at: usize| {
            isize::try_from(program.blocks[at].offset).is_ok_and(|offset| offset == target)
        };
        let mut region = vec![false; count];
        let mut waiting = vec![first];
        while let Some(at) = waiting.pop() {
            if at >= count || at_target(at) || region[at] {
                continue;
            }
            region[at] = true;
            waiting.extend(program.blocks[at].exit.successors());
        }
        let ends = (0..count).any(|at| {
            let end = program.blocks[at].exit == Exit::End;
            let control = program.blocks[at]
                .ops
                .iter()
                .all(|op| op.machine.encoding == Encoding::Sopp);
            end && (region[at] || (at_target(at) && control))
        });
        found.push(Left {
            block,
            region,
            ends,
        });
    }
    found
}

/// Per block closed by a conditional branch inside a loop, the successor a
/// lane takes that was out of EXEC at a branch a stripped form left out,
/// whatever the branch tests, so that it leaves every loop of the region at
/// the loop's next test, having run none of its body twice. Distances
/// count blocks along edges that go on, a back edge never leading out:
/// - a test of a lane mask: the way of a lane outside the mask, where that
///   leads out of the loop; else the other where only that does
///   ([`Way::against`]);
/// - any other test: the way from which the loop's end is nearer.
///
/// None where neither way leads out without a back edge or both are as
/// long, the lane doing nothing on either, or the block is in no loop.
pub fn ways(program: &Program) -> Vec<Option<Way>> {
    let count = program.blocks.len();
    let (order, place) = reverse_postorder(program);
    let loops = natural_loops(program, &order, &place);
    let size = |body: &[bool]| body.iter().filter(|&&inside| inside).count();
    let inner: Vec<Option<usize>> = (0..count)
        .map(|block| {
            (0..loops.len())
                .filter(|&index| loops[index].1[block])
                .min_by_key(|&index| size(&loops[index].1))
        })
        .collect();
    let mut found = vec![None; count];
    for (index, (header, body)) in loops.iter().enumerate() {
        let step = |far: &[usize], from: usize, to: usize| {
            if !body[to] {
                0
            } else if place[to] <= place[from] {
                NEVER
            } else {
                far[to]
            }
        };
        let mut far = vec![NEVER; count];
        for &block in order.iter().rev().filter(|&&block| body[block]) {
            let nearest = program.blocks[block]
                .exit
                .successors()
                .map(|to| step(&far, block, to))
                .min();
            far[block] = nearest.map_or(NEVER, |distance| distance.saturating_add(1));
        }
        for block in (0..count).filter(|&block| inner[block] == Some(index)) {
            let Exit::Branch { taken, not_taken } = program.blocks[block].exit else {
                continue;
            };
            let (to_taken, to_other) = (step(&far, block, taken), step(&far, block, not_taken));
            let way = |to: usize, against: bool| {
                Some(Way {
                    to,
                    header: *header,
                    against,
                })
            };
            let masked = match program.blocks[block].ops.last().map(|op| op.machine.name()) {
                Some("s_cbranch_execz" | "s_cbranch_vccz") => {
                    Some((taken, to_taken, not_taken, to_other))
                }
                Some("s_cbranch_execnz" | "s_cbranch_vccnz") => {
                    Some((not_taken, to_other, taken, to_taken))
                }
                _ => None,
            };
            found[block] = match masked {
                Some((own, distance, _, _)) if distance != NEVER => way(own, false),
                Some((_, _, other, distance)) if distance != NEVER => way(other, true),
                Some(_) => None,
                None => match to_taken.cmp(&to_other) {
                    std::cmp::Ordering::Less => way(taken, false),
                    std::cmp::Ordering::Greater => way(not_taken, false),
                    std::cmp::Ordering::Equal => None,
                },
            };
        }
    }
    found
}

/// The offsets of the marks of `program` that must stay branches after
/// all: one whose region is not all behind it, where the answer to whether
/// the wave has a lane left, taken at the branch, would not be known in
/// every block of the region; and one whose region holds a loop a wave
/// with no lane left could go round, [`ways`] sending it out of the
/// region's loops at their conditional branches.
pub fn unfit(program: &Program) -> Vec<u32> {
    let sites = left(program);
    if sites.is_empty() {
        return Vec::new();
    }
    let count = program.blocks.len();
    let (order, place) = reverse_postorder(program);
    let dominator = dominators(program, &order, &place);
    let ways = ways(program);
    let mut bad = Vec::new();
    for site in &sites {
        let behind = (0..count)
            .filter(|&at| site.region[at])
            .all(|at| dominates(&dominator, site.block, at));
        if (!behind || goes_round(program, site, &ways))
            && let Some(mark) = program.blocks[site.block].ops.last()
        {
            bad.push(mark.machine.offset);
        }
    }
    bad
}

/// Whether a wave with no lane left at `site`'s branch could go round a
/// loop of its region: some cycle of the ways it may take inside the
/// region, which are the way out of the region's loops where [`ways`]
/// gives one, else every successor.
fn goes_round(program: &Program, site: &Left, ways: &[Option<Way>]) -> bool {
    let count = program.blocks.len();
    let next = |at: usize| -> Vec<usize> {
        let all: Vec<usize> = match ways[at] {
            Some(way) if site.region[way.header] => vec![way.to],
            _ => program.blocks[at].exit.successors().collect(),
        };
        all.into_iter()
            .filter(|&to| to < count && site.region[to])
            .collect()
    };
    let mut state = vec![0_u8; count];
    for start in (0..count).filter(|&at| site.region[at]) {
        if state[start] != 0 {
            continue;
        }
        let mut stack = vec![(start, 0_usize)];
        state[start] = 1;
        while let Some(top) = stack.last_mut() {
            let (at, taken) = *top;
            top.1 += 1;
            match next(at).get(taken) {
                Some(&to) if state[to] == 1 => return true,
                Some(&to) if state[to] == 0 => {
                    state[to] = 1;
                    stack.push((to, 0));
                }
                Some(_) => {}
                None => {
                    state[at] = 2;
                    stack.pop();
                }
            }
        }
    }
    false
}

/// The natural loops of `program`, whose reverse postorder is `order` with
/// places `place`: per header, whether each block is in its loop, the
/// header and every block that reaches one of its back edges without
/// passing it.
fn natural_loops(program: &Program, order: &[usize], place: &[usize]) -> Vec<(usize, Vec<bool>)> {
    let count = program.blocks.len();
    let mut found: Vec<(usize, Vec<bool>)> = Vec::new();
    for &latch in order {
        for header in program.blocks[latch].exit.successors() {
            if place.get(header).is_none_or(|&at| at > place[latch]) {
                continue;
            }
            let index = if let Some(index) = found.iter().position(|(known, _)| *known == header) {
                index
            } else {
                let mut body = vec![false; count];
                body[header] = true;
                found.push((header, body));
                found.len() - 1
            };
            let body = &mut found[index].1;
            let mut waiting = vec![latch];
            while let Some(at) = waiting.pop() {
                if body[at] || place[at] == usize::MAX {
                    continue;
                }
                body[at] = true;
                waiting.extend(program.blocks[at].predecessors.iter().copied());
            }
        }
    }
    found
}

#[cfg(test)]
mod tests;
