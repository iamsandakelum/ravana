//! Lane booleans split where their paths meet. A guard in a region the
//! whole console wave takes is the region's condition and the guarded
//! write's own, its diagram the region's variables above the write's, so
//! no two guards of a region share a node and each made the region's
//! chain again. Where every path of a boolean to true passes last through
//! one node, the boolean is that node's and the rest's, the node taken as
//! true; where every path to false does, their or, the node taken as
//! false. The rest is then the same chain for every guard of the region,
//! made once a block, and the clean-up keeps one of each.

use super::attempt::Attempt;
use crate::dxil::{self, Binary, Block};
use crate::hash::{FastMap, FastSet};
use crate::lanes::bdd::{Node, Store};

/// The fewest nodes a diagram has for a split to pay.
const LEAST_NODES: usize = 3;

/// The most nodes of a diagram looked through for a split.
const MOST_NODES: usize = 4_096;

/// The lane booleans made, whole and split.
#[derive(Debug, Default)]
pub(super) struct Booleans {
    /// Each made, by the block made in and the boolean.
    pub(super) made: FastMap<(Block, Node), dxil::Value>,
    /// The node each boolean splits at and the end it splits for, by the
    /// boolean; none where it does not split.
    places: FastMap<Node, Option<(Node, Node)>>,
    /// The rests of the booleans split, by the block made in, the boolean,
    /// the node taken as a constant and the constant.
    rests: FastMap<(Block, Node, Node, Node), dxil::Value>,
}

impl Attempt<'_> {
    /// `node` made as the node every path of it to one end passes through
    /// last, joined with the rest, that node taken as the end: by and for
    /// true, by or for false; none where no node is passed so.
    ///
    /// # Errors
    ///
    /// Returns why a fact either part tests cannot be had.
    pub(super) fn split_lane(&mut self, node: Node) -> Result<Option<dxil::Value>, &'static str> {
        let lanes = self.lanes;
        let place = *self
            .booleans
            .places
            .entry(node)
            .or_insert_with(|| split_place(&lanes.store, node));
        let Some((last, end)) = place else {
            return Ok(None);
        };
        let rest = self.rest(node, (last, end))?;
        let below = self.lane(last)?;
        let join = if end == Node::TRUE {
            Binary::And
        } else {
            Binary::Or
        };
        Ok(Some(self.out.module.binary(
            self.current,
            join,
            rest,
            below,
        )))
    }

    /// The lane boolean `node` with the node `last` taken as the constant
    /// `end`, in the current block, made once a block.
    ///
    /// # Errors
    ///
    /// Returns why a fact it tests cannot be had.
    fn rest(&mut self, node: Node, (last, end): (Node, Node)) -> Result<dxil::Value, &'static str> {
        let node = if node == last { end } else { node };
        if node.is_constant() {
            return Ok(self.out.module.bool(node == Node::TRUE));
        }
        let key = (self.current, node, last, end);
        if let Some(&made) = self.booleans.rests.get(&key) {
            return Ok(made);
        }
        let lanes = self.lanes;
        let [low, high] =
            children(&lanes.store, node).map(|child| if child == last { end } else { child });
        let variable = lanes.store.variable(node);
        let fact = self.fact(variable)?;
        let block = self.current;
        let made = match (low, high) {
            (Node::FALSE, Node::TRUE) => fact,
            (Node::TRUE, Node::FALSE) => self.not(fact),
            (Node::FALSE, high) => {
                let high = self.rest(high, (last, end))?;
                self.out.module.binary(block, Binary::And, fact, high)
            }
            (low, Node::TRUE) => {
                let low = self.rest(low, (last, end))?;
                self.out.module.binary(block, Binary::Or, fact, low)
            }
            (low, high) => {
                let high = self.rest(high, (last, end))?;
                let low = self.rest(low, (last, end))?;
                self.out.module.select(block, fact, high, low)
            }
        };
        self.booleans.rests.insert(key, made);
        Ok(made)
    }
}

/// Where `node` splits: the node every path of it to true passes through
/// last, else the one every path to false does, with that end; none where
/// neither is a node other than `node`.
pub(super) fn split_place(store: &Store, node: Node) -> Option<(Node, Node)> {
    [Node::TRUE, Node::FALSE]
        .into_iter()
        .find_map(|end| last_passed(store, node, end).map(|last| (last, end)))
}

/// The node of `node`'s diagram, `node` aside, that every path from it to
/// the constant `end` passes through last: the nearest dominator of `end`
/// over the edges to all but the other constant, found in the order of
/// the nodes' variables, which every edge climbs. None where only `node`
/// is passed so, or where the diagram has fewer than [`LEAST_NODES`] or
/// more than [`MOST_NODES`] nodes.
pub(super) fn last_passed(store: &Store, node: Node, end: Node) -> Option<Node> {
    let other = if end == Node::TRUE {
        Node::FALSE
    } else {
        Node::TRUE
    };
    let mut nodes = vec![node];
    let mut seen = FastSet::default();
    seen.insert(node);
    let mut at = 0;
    while let Some(&current) = nodes.get(at) {
        at += 1;
        for child in children(store, current) {
            if !child.is_constant() && seen.insert(child) {
                if nodes.len() == MOST_NODES {
                    return None;
                }
                nodes.push(child);
            }
        }
    }
    if nodes.len() < LEAST_NODES {
        return None;
    }
    nodes.sort_by_key(|&each| store.variable(each));
    let place: FastMap<Node, usize> = nodes
        .iter()
        .enumerate()
        .map(|(at, &each)| (each, at))
        .collect();
    let mut over = vec![0; nodes.len()];
    let mut depth = vec![0; nodes.len()];
    let mut reached = vec![false; nodes.len()];
    let mut last = None;
    for (at, &current) in nodes.iter().enumerate() {
        if at > 0 {
            depth[at] = depth[over[at]] + 1;
        }
        for child in children(store, current) {
            if child == other {
                continue;
            }
            if child == end {
                last = Some(last.map_or(at, |before| over_both(&over, &depth, before, at)));
            } else if let Some(&to) = place.get(&child) {
                over[to] = if reached[to] {
                    over_both(&over, &depth, over[to], at)
                } else {
                    at
                };
                reached[to] = true;
            }
        }
    }
    last.filter(|&found| found != 0).map(|found| nodes[found])
}

/// The children of `node`: where its variable is false, then where true.
fn children(store: &Store, node: Node) -> [Node; 2] {
    let (low, high) = store.cofactors(node, store.variable(node));
    [low, high]
}

/// The nearest node over both `a` and `b` in the tree of nearest
/// dominators `over` gives, by their depths there.
fn over_both(over: &[usize], depth: &[usize], mut a: usize, mut b: usize) -> usize {
    while a != b {
        if depth[a] >= depth[b] {
            a = over[a];
        } else {
            b = over[b];
        }
    }
    a
}
