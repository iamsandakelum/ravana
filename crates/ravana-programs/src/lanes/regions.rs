//! Lane regions: the blocks a branch each lane takes its own way sends
//! some lanes of a console wave to and not others. A branch's region is
//! every block reached from it that does not post-dominate it; bounded, as
//! in the last resort's second climb, only those reached without passing
//! one that does. A block in no region is run by every lane of the console
//! wave that runs the program. Branches on SCCs alone have no region, nor
//! do branches the whole console wave takes together, unless two console
//! waves of one group may take them differently; a branch each host wave
//! takes for its own lanes has one. The driver asks which branches enclose
//! the blocks a lowering needed every lane in, and which close or leave a
//! loop.

use std::collections::BTreeSet;

use super::bdd::{Atom, Node};
use super::form::{LaneExit, LaneForm};
use crate::front::graph::reverse_postorder;
use crate::front::ir::Program;

/// Which branches the analysis counts as taken by each lane.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Variant {
    /// Whether branches the whole console wave takes count too, as two
    /// console waves of one group may take them differently.
    pub group: bool,
    /// Whether a branch that closes a loop lies in its own region, as a
    /// lane that left the loop does not run it again; so with each console
    /// wave's halves meeting on their own.
    pub pairs: bool,
    /// Whether a region ends at the blocks that post-dominate its branch,
    /// what lies past them left to the branches there, as in the last
    /// resort's second climb.
    pub bounded: bool,
}

/// The regions of a program's per-lane branches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Regions {
    /// Each per-lane branch's block, with its region.
    regions: Vec<(usize, BTreeSet<usize>)>,
    /// Whether each block lies in no region; a block not reached lies in
    /// none.
    every: Vec<bool>,
}

impl Regions {
    /// The regions of the branches of `program`, whose lane form is
    /// `lanes`, counted as `variant` says; none where a block leaves by an
    /// address in registers.
    pub fn of(program: &Program, lanes: &LaneForm, variant: Variant) -> Option<Self> {
        Self::counting(
            program,
            lanes,
            |block| per_lane(lanes, block, variant.group).is_some(),
            (variant.pairs, variant.bounded),
        )
    }

    /// The regions of every branch of `program`, whose lane form is
    /// `lanes`, to two blocks but those `alike` marks as taken alike by
    /// every thread of the group, a branch that closes a loop lying in its
    /// own region; none where a block leaves by an address in registers.
    pub fn of_group(program: &Program, lanes: &LaneForm, alike: &[bool]) -> Option<Self> {
        Self::counting(
            program,
            lanes,
            |block| {
                matches!(lanes.exits[block], LaneExit::Branch { taken, not_taken, .. } if taken != not_taken)
                    && !alike.get(block).copied().unwrap_or(false)
            },
            (true, false),
        )
    }

    /// The regions of the branches of `program`, whose lane form is
    /// `lanes`, that `counted` says have one, a branch that closes a loop
    /// lying in its own region where `pairs`, each ending at its branch's
    /// post-dominators where `bounded`; none where a block leaves by an
    /// address in registers.
    fn counting(
        program: &Program,
        lanes: &LaneForm,
        counted: impl Fn(usize) -> bool,
        (pairs, bounded): (bool, bool),
    ) -> Option<Self> {
        if lanes
            .exits
            .iter()
            .any(|exit| matches!(exit, LaneExit::Indirect))
        {
            return None;
        }
        let (order, place) = reverse_postorder(program);
        let after = post_dominators(&lanes.exits, &order);
        let mut regions = Vec::new();
        for &block in &order {
            if !counted(block) {
                continue;
            }
            let closes = successors(&lanes.exits[block])
                .into_iter()
                .any(|to| place.get(to).is_some_and(|&at| at <= place[block]));
            let mut region: BTreeSet<usize> = if bounded {
                reached_within(&lanes.exits, block, &after[block])
            } else {
                reached_from(&lanes.exits, block)
                    .into_iter()
                    .filter(|&reached| !contains(&after[block], reached))
                    .collect()
            };
            if pairs && closes {
                region.insert(block);
            }
            regions.push((block, region));
        }
        let mut every = vec![true; lanes.exits.len()];
        for (_, region) in &regions {
            for &block in region {
                every[block] = false;
            }
        }
        Some(Self { regions, every })
    }

    /// Whether every lane of the console wave runs `block`.
    pub fn every_lane(&self, block: usize) -> bool {
        self.every.get(block).copied().unwrap_or(false)
    }

    /// Whether `block` ends in a per-lane branch.
    pub fn branches_at(&self, block: usize) -> bool {
        self.regions.iter().any(|&(branch, _)| branch == block)
    }

    /// The per-lane branches whose regions hold a block of `needed`, in
    /// block order; none when one of them has no known meaning for the
    /// whole console wave in `lanes`.
    pub fn around(&self, needed: &BTreeSet<usize>, lanes: &LaneForm) -> Vec<usize> {
        let found: BTreeSet<usize> = self
            .regions
            .iter()
            .filter(|(_, region)| !region.is_disjoint(needed))
            .map(|&(block, _)| block)
            .collect();
        if found
            .iter()
            .any(|block| !lanes.decisions.contains_key(block))
        {
            return Vec::new();
        }
        found.into_iter().collect()
    }
}

/// The blocks of `lanes` whose branch each lane takes its own way, each
/// with a known meaning for the whole console wave: those lane pairs take
/// by the whole wave.
pub fn lane_branches(lanes: &LaneForm) -> Vec<usize> {
    (0..lanes.exits.len())
        .filter(|block| lanes.decisions.contains_key(block))
        .filter(|&block| per_lane(lanes, block, false).is_some())
        .collect()
}

/// The per-lane branches of `program`, whose lane form is `lanes`, that
/// close or leave a natural loop, not taken by whole waves already, each
/// with a known meaning for the whole console wave, in block order: the
/// latch of each loop, and every branch of its body with a target outside
/// it.
pub fn loop_branches(program: &Program, lanes: &LaneForm) -> Vec<usize> {
    let (order, place) = reverse_postorder(program);
    let predecessors = predecessors(&lanes.exits);
    let mut found = BTreeSet::new();
    for &latch in &order {
        for header in successors(&lanes.exits[latch]) {
            if place.get(header).is_none_or(|&at| at > place[latch]) {
                continue;
            }
            let body = natural_loop(&predecessors, header, latch);
            for &block in &body {
                let leaves = block == latch
                    || successors(&lanes.exits[block])
                        .into_iter()
                        .any(|to| !body.contains(&to));
                let known = lanes.decisions.contains_key(&block);
                let wide = lanes.wide.contains(&block) || lanes.host.contains(&block);
                if leaves && known && !wide && per_lane(lanes, block, false).is_some() {
                    found.insert(block);
                }
            }
        }
    }
    found.into_iter().collect()
}

/// The condition of `block`'s branch when each lane takes it its own way:
/// a branch to two blocks whose condition tests a fact of the lane, not
/// SCCs alone, and that the whole console wave does not take together
/// unless `group` counts such branches.
fn per_lane(lanes: &LaneForm, block: usize, group: bool) -> Option<Node> {
    let LaneExit::Branch {
        when,
        taken,
        not_taken,
    } = *lanes.exits.get(block)?
    else {
        return None;
    };
    if taken == not_taken || (lanes.wide.contains(&block) && !group) {
        return None;
    }
    let store = &lanes.store;
    let uniform = store
        .support(when)
        .into_iter()
        .all(|variable| matches!(store.atom_of(variable), Some((Atom::Uniform(_), _))));
    (!uniform).then_some(when)
}

/// The blocks a lane leaving by `exit` may go to.
fn successors(exit: &LaneExit) -> Vec<usize> {
    match *exit {
        LaneExit::Jump(to) => vec![to],
        LaneExit::Branch {
            taken, not_taken, ..
        } => vec![taken, not_taken],
        LaneExit::End | LaneExit::Indirect => Vec::new(),
    }
}

/// Each block's predecessors along `exits`.
fn predecessors(exits: &[LaneExit]) -> Vec<Vec<usize>> {
    let mut found = vec![Vec::new(); exits.len()];
    for (from, exit) in exits.iter().enumerate() {
        for to in successors(exit) {
            if let Some(list) = found.get_mut(to)
                && !list.contains(&from)
            {
                list.push(from);
            }
        }
    }
    found
}

/// The body of the natural loop of the back edge from `latch` to
/// `header`: the header and every block that reaches the latch without
/// passing the header, along `predecessors`.
fn natural_loop(predecessors: &[Vec<usize>], header: usize, latch: usize) -> BTreeSet<usize> {
    let mut body = BTreeSet::from([header]);
    let mut pending = vec![latch];
    while let Some(block) = pending.pop() {
        if body.insert(block)
            && let Some(list) = predecessors.get(block)
        {
            pending.extend(list.iter().copied());
        }
    }
    body
}

/// The blocks reached from `block` by leaving it along `exits`, itself
/// only where a path comes back to it.
fn reached_from(exits: &[LaneExit], block: usize) -> BTreeSet<usize> {
    let mut seen = BTreeSet::new();
    let mut pending = exits.get(block).map_or_default(successors);
    while let Some(at) = pending.pop() {
        if at < exits.len() && seen.insert(at) {
            pending.extend(successors(&exits[at]));
        }
    }
    seen
}

/// The blocks reached from `block` by leaving it along `exits` without
/// passing a block of `after`, its post-dominators, itself among them.
fn reached_within(exits: &[LaneExit], block: usize, after: &[u64]) -> BTreeSet<usize> {
    let mut seen = BTreeSet::new();
    let mut pending = exits.get(block).map_or_default(successors);
    while let Some(at) = pending.pop() {
        if at < exits.len() && !contains(after, at) && seen.insert(at) {
            pending.extend(successors(&exits[at]));
        }
    }
    seen
}

/// Whether the set of blocks `set`, a bit a block, holds `block`.
fn contains(set: &[u64], block: usize) -> bool {
    set.get(block / 64)
        .is_some_and(|word| (word >> (block % 64)) & 1 == 1)
}

/// The post-dominators of each block along `exits`, a bit a block, the
/// reached blocks `order`ed in reverse postorder: a block without
/// successors post-dominates only itself; another, itself and what all its
/// successors' do; iterated until nothing changes.
fn post_dominators(exits: &[LaneExit], order: &[usize]) -> Vec<Vec<u64>> {
    let count = exits.len();
    let words = count.div_ceil(64);
    let mut every = vec![u64::MAX; words];
    if let Some(last) = every.last_mut()
        && !count.is_multiple_of(64)
    {
        *last = (1 << (count % 64)) - 1;
    }
    let only = |block: usize| {
        let mut set = vec![0; words];
        set[block / 64] |= 1 << (block % 64);
        set
    };
    let mut sets: Vec<Vec<u64>> = (0..count)
        .map(|block| {
            if successors(&exits[block]).is_empty() {
                only(block)
            } else {
                every.clone()
            }
        })
        .collect();
    loop {
        let mut changed = false;
        for &block in order.iter().rev() {
            let next = successors(&exits[block]);
            if next.is_empty() {
                continue;
            }
            let mut set = every.clone();
            for to in next {
                if let Some(theirs) = sets.get(to) {
                    for (word, their) in set.iter_mut().zip(theirs) {
                        *word &= their;
                    }
                }
            }
            set[block / 64] |= 1 << (block % 64);
            if set != sets[block] {
                sets[block] = set;
                changed = true;
            }
        }
        if !changed {
            return sets;
        }
    }
}

#[cfg(test)]
mod tests;
