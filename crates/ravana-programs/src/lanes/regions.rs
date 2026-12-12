//! Lane regions: the blocks a branch each lane takes its own way sends
//! some lanes of a console wave to and not others. A branch's region is
//! every block reached from it that does not post-dominate it; bounded, as
//! in the last resort's second climb, only those reached without passing
//! one that does. Inside a loop it also holds the loop's blocks reached
//! from it within a round that do not post-dominate it there, a round
//! ending where a lane goes back to the loop's header or leaves the loop:
//! a block holding a loop's only way out post-dominates every branch of the
//! loop, yet a lane may pass round after round without it. A block in no
//! region is run by every lane of the console wave that runs the program.
//! Branches on SCCs alone have no region, nor do branches the whole console
//! wave takes together, unless two console waves of one group may take
//! them differently; a branch each host wave takes for its own lanes has
//! one. The driver asks which branches enclose the blocks a lowering
//! needed every lane in, and which close or leave a loop; the lane form,
//! which per-lane branches of a loop a branch taken together closes or
//! leaves keeps with their wave.

use std::collections::{BTreeMap, BTreeSet};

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
    /// wave's halves meeting on their own, and with their meetings at the
    /// group's barriers where the lowering's switch for loops each lane
    /// leaves on its own is on, as a host wave whose lanes all left would
    /// pass the meetings of later rounds.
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
    /// `lanes`, that `counted` says have one, each with the round regions
    /// of the loops it lies in, a branch that closes a loop lying in its
    /// own region where `pairs`, each ending at its branch's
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
        let rounds = Round::all(&lanes.exits, &order, &place);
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
            for round in rounds.iter().filter(|round| round.holds(block)) {
                region.extend(round.region(&lanes.exits, block, bounded));
            }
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

/// The per-lane branches of `program`, whose lane form is `lanes`, that
/// must be taken with their wave, those the whole console wave takes first
/// and those each host wave takes second: in a loop that a branch taken by
/// a whole wave closes or leaves, a lane out of `EXEC` stays until its wave
/// leaves, and at a per-lane branch of the loop its own condition may lead
/// it round the loop past that branch's block every round, so that it
/// never leaves with its wave and the loop's limit cuts it off; every
/// per-lane branch of such a loop whose round region holds that block is
/// taken as its branch is, by the whole console wave or by each host wave.
/// Nothing where no branch is taken by a whole wave or a block leaves by
/// an address in registers.
///
/// # Errors
///
/// Returns the block of a branch that must be taken with its wave whose
/// meaning for the whole console wave is not known.
pub fn kept_with_their_wave(
    program: &Program,
    lanes: &LaneForm,
) -> Result<(BTreeSet<usize>, BTreeSet<usize>), usize> {
    let mut wide = BTreeSet::new();
    let mut host = BTreeSet::new();
    if (lanes.wide.is_empty() && lanes.host.is_empty())
        || lanes
            .exits
            .iter()
            .any(|exit| matches!(exit, LaneExit::Indirect))
    {
        return Ok((wide, host));
    }
    let (order, place) = reverse_postorder(program);
    for round in Round::all(&lanes.exits, &order, &place) {
        let deciding: Vec<usize> = order
            .iter()
            .copied()
            .filter(|&block| {
                round.holds(block)
                    && (lanes.wide.contains(&block) || lanes.host.contains(&block))
                    && round.left_by(&lanes.exits[block])
            })
            .collect();
        if deciding.is_empty() {
            continue;
        }
        for &block in &order {
            if !round.holds(block)
                || lanes.host.contains(&block)
                || per_lane(lanes, block, false).is_none()
            {
                continue;
            }
            let region = round.region(&lanes.exits, block, false);
            for &decider in deciding
                .iter()
                .filter(|&&decider| region.contains(&decider))
            {
                if !lanes.decisions.contains_key(&block) {
                    return Err(block);
                }
                if lanes.wide.contains(&decider) {
                    wide.insert(block);
                } else {
                    host.insert(block);
                }
            }
        }
    }
    host.retain(|block| !wide.contains(block));
    Ok((wide, host))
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
    let mut sets: Vec<Vec<u64>> = (0..count)
        .map(|block| {
            if successors(&exits[block]).is_empty() {
                only(block, words)
            } else {
                all_of(count)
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
            let mut set = all_of(count);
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

/// Every one of `count` blocks, a bit a block.
fn all_of(count: usize) -> Vec<u64> {
    let mut set = vec![u64::MAX; count.div_ceil(64)];
    if let Some(last) = set.last_mut()
        && !count.is_multiple_of(64)
    {
        *last = (1 << (count % 64)) - 1;
    }
    set
}

/// `block` alone, in a set of `words` words, a bit a block.
fn only(block: usize, words: usize) -> Vec<u64> {
    let mut set = vec![0; words];
    set[block / 64] |= 1 << (block % 64);
    set
}

/// A loop's round: the blocks of the natural loops one header heads, and
/// what post-dominates each of them within a round, which ends where a
/// lane goes back to the header or leaves the loop.
struct Round {
    /// The loop's header.
    header: usize,
    /// Whether each block lies in the loop, a bit a block.
    body: Vec<u64>,
    /// Each block's post-dominators within a round, a bit a block; empty
    /// for a block outside the loop.
    after: Vec<Vec<u64>>,
}

impl Round {
    /// The rounds of the loops along `exits`, the reached blocks `order`ed
    /// in reverse postorder and `place`d there: one for each block an edge
    /// goes back to, the natural loops of its edges joined.
    fn all(exits: &[LaneExit], order: &[usize], place: &[usize]) -> Vec<Self> {
        let predecessors = predecessors(exits);
        let mut bodies: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();
        for &latch in order {
            for header in successors(&exits[latch]) {
                if place.get(header).is_some_and(|&at| at <= place[latch]) {
                    bodies.entry(header).or_default().extend(natural_loop(
                        &predecessors,
                        header,
                        latch,
                    ));
                }
            }
        }
        bodies
            .into_iter()
            .map(|(header, body)| Self::of(exits, order, header, &body))
            .collect()
    }

    /// The round of the loop headed by `header` whose blocks are `body`,
    /// the reached blocks `order`ed in reverse postorder: a block with an
    /// edge back to the header or out of the loop, or with none,
    /// post-dominates only itself; another, itself and what all its
    /// successors do; iterated until nothing changes.
    fn of(exits: &[LaneExit], order: &[usize], header: usize, body: &BTreeSet<usize>) -> Self {
        let count = exits.len();
        let words = count.div_ceil(64);
        let mut inside = vec![0; words];
        for &block in body {
            inside[block / 64] |= 1 << (block % 64);
        }
        let ends = |block: usize| {
            let next = successors(&exits[block]);
            next.is_empty()
                || next
                    .into_iter()
                    .any(|to| to == header || !contains(&inside, to))
        };
        let mut after = vec![Vec::new(); count];
        for &block in body {
            after[block] = if ends(block) {
                only(block, words)
            } else {
                all_of(count)
            };
        }
        loop {
            let mut changed = false;
            for &block in order.iter().rev() {
                if !contains(&inside, block) || ends(block) {
                    continue;
                }
                let mut set = all_of(count);
                for to in successors(&exits[block]) {
                    for (word, theirs) in set.iter_mut().zip(&after[to]) {
                        *word &= theirs;
                    }
                }
                set[block / 64] |= 1 << (block % 64);
                if set != after[block] {
                    after[block] = set;
                    changed = true;
                }
            }
            if !changed {
                return Self {
                    header,
                    body: inside,
                    after,
                };
            }
        }
    }

    /// Whether `block` lies in the loop.
    fn holds(&self, block: usize) -> bool {
        contains(&self.body, block)
    }

    /// Whether a lane leaving a block of the loop by `exit` may go back to
    /// the header or out of the loop.
    fn left_by(&self, exit: &LaneExit) -> bool {
        successors(exit)
            .into_iter()
            .any(|to| to == self.header || !self.holds(to))
    }

    /// The blocks of the loop a lane leaving `block`, one of them, may
    /// reach within the round that do not post-dominate it there; where
    /// `bounded`, only those reached without passing one that does.
    fn region(&self, exits: &[LaneExit], block: usize, bounded: bool) -> BTreeSet<usize> {
        let after = &self.after[block];
        let mut seen = BTreeSet::new();
        let mut pending = successors(&exits[block]);
        while let Some(at) = pending.pop() {
            if at == self.header
                || !self.holds(at)
                || (bounded && contains(after, at))
                || !seen.insert(at)
            {
                continue;
            }
            pending.extend(successors(&exits[at]));
        }
        seen.retain(|&at| !contains(after, at));
        seen
    }
}

#[cfg(test)]
mod tests;
