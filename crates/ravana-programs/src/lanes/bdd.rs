//! The boolean store: reduced ordered binary decision diagrams over facts
//! of the lanes, and a search for a lane that meets a set of conditions.
//! A variable stands for an atom, a fact the lane form names: a lane's bit
//! of a compare, an SCC, a mask joined at a block, and so on. Variables are
//! ordered as their atoms were made, so the lane form makes atoms in a
//! fixed order and its budgeted searches answer the same every time.

use std::collections::BTreeSet;

use crate::front::ir::Value;
use crate::hash::{FastMap, FastSet};

/// The most nodes a store holds. Past it a new node is FALSE and the store
/// records that it overflowed.
pub(crate) const NODE_LIMIT: usize = 1 << 21;

/// The if-then-else results kept before the memo starts again. The unique
/// table keeps every node, so starting again changes no answer.
const MEMO_LIMIT: usize = 1 << 20;

/// The variable of the constants, past every real one.
const NO_VARIABLE: u32 = u32::MAX;

/// What [`Store::compact`] made of each node of the store before it.
#[derive(Debug)]
pub(crate) struct Renamed(Vec<Node>);

impl Renamed {
    /// The node `node` became; FALSE for one no root reached.
    pub(crate) fn of(&self, node: Node) -> Node {
        self.0.get(node.index()).copied().unwrap_or(Node::FALSE)
    }
}

/// A place in a store: how many nodes it held, those made later forgotten
/// when the store goes back to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Mark(usize);

/// A function of the store, by node: 0 is FALSE and 1 is TRUE.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Node(u32);

impl Node {
    /// False in every lane.
    pub const FALSE: Self = Self(0);
    /// True in every lane.
    pub const TRUE: Self = Self(1);

    /// Whether it is TRUE or FALSE.
    pub(crate) const fn is_constant(self) -> bool {
        self.0 < 2
    }

    /// Its place in the node table.
    const fn index(self) -> usize {
        self.0 as usize
    }
}

/// What a variable stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Atom {
    /// A lane's bit of a vector compare or carry result before EXEC masks
    /// it, named by the result's low dword.
    Lane(Value),
    /// An SCC: the same in every lane.
    Uniform(Value),
    /// A lane mask joined at a block's entry, named by its low dword's phi.
    Join(Value),
    /// Whether some lane of the quad is in the source mask of an `s_wqm`,
    /// named by the destination's or EXEC's low dword.
    Quad(Value),
    /// A mask the lane form does not follow, named by its low dword.
    Opaque(Value),
    /// A constant mask other than every lane or none.
    Constant(u64),
}

/// A node of the table: the variable it tests, and the functions where
/// that variable is false and where it is true.
#[derive(Debug, Clone, Copy)]
struct Test {
    /// The variable.
    variable: u32,
    /// The function where it is false.
    low: Node,
    /// The function where it is true.
    high: Node,
}

/// The test of a constant, or of a node the store does not hold.
const CONSTANT: Test = Test {
    variable: NO_VARIABLE,
    low: Node::FALSE,
    high: Node::FALSE,
};

/// The boolean store: the node table with its unique and if-then-else
/// tables, and the atoms with the reverse-postorder index of the block
/// each was born in.
#[derive(Debug, Clone)]
pub struct Store {
    /// The nodes; 0 and 1 are the constants.
    nodes: Vec<Test>,
    /// Each node by its test.
    unique: FastMap<(u32, Node, Node), Node>,
    /// If-then-else results by their operands.
    memo: FastMap<(Node, Node, Node), Node>,
    /// Each variable's atom and the block it was born in.
    atoms: Vec<(Atom, usize)>,
    /// Each atom's variable.
    variables: FastMap<Atom, u32>,
    /// Whether a node was refused for want of room.
    overflow: bool,
    /// The most nodes it holds: [`NODE_LIMIT`] unless set otherwise.
    limit: usize,
}

impl Default for Store {
    fn default() -> Self {
        Self::new()
    }
}

impl Store {
    /// An empty store.
    pub(crate) fn new() -> Self {
        Self {
            nodes: vec![CONSTANT, CONSTANT],
            unique: FastMap::default(),
            memo: FastMap::default(),
            atoms: Vec::new(),
            variables: FastMap::default(),
            overflow: false,
            limit: NODE_LIMIT,
        }
    }

    /// Sets the most nodes it holds to `limit`.
    pub(crate) const fn set_limit(&mut self, limit: usize) {
        self.limit = limit;
    }

    /// The store's place now, to come back to with [`Self::rollback`]: how
    /// many nodes it holds.
    pub(crate) fn mark(&self) -> Mark {
        Mark(self.nodes.len())
    }

    /// The store as it was at `mark`: the nodes made since forgotten with
    /// the if-then-else results, every node made before keeping its
    /// function, so a node of a later function may take a forgotten one's
    /// place. The atoms made since keep their variables; whether it
    /// overflowed stays.
    pub(crate) fn rollback(&mut self, mark: Mark) {
        if self.nodes.len() <= mark.0 {
            return;
        }
        for test in self.nodes.drain(mark.0..) {
            self.unique.remove(&(test.variable, test.low, test.high));
        }
        self.memo.clear();
    }

    /// Keeps only the nodes `roots` reach, the constants and the atoms'
    /// variables kept, each kept node renumbered in the order it was made,
    /// so its children still come before it; the if-then-else results are
    /// forgotten. What became of each old node.
    pub(crate) fn compact(&mut self, roots: impl IntoIterator<Item = Node>) -> Renamed {
        let mut reached = vec![false; self.nodes.len()];
        let mut waiting: Vec<Node> = roots.into_iter().collect();
        while let Some(node) = waiting.pop() {
            let Some(seen) = reached.get_mut(node.index()) else {
                continue;
            };
            if *seen {
                continue;
            }
            *seen = true;
            if !node.is_constant() {
                let test = self.test(node);
                waiting.push(test.low);
                waiting.push(test.high);
            }
        }
        let mut renamed = vec![Node::FALSE; self.nodes.len()];
        let mut kept: Vec<Test> = vec![CONSTANT, CONSTANT];
        renamed[1] = Node::TRUE;
        for (place, test) in self.nodes.iter().enumerate().skip(2) {
            if reached[place] {
                renamed[place] = Node(u32::try_from(kept.len()).unwrap_or(0));
                kept.push(Test {
                    variable: test.variable,
                    low: renamed[test.low.index()],
                    high: renamed[test.high.index()],
                });
            }
        }
        self.unique = (2..kept.len())
            .map(|place| {
                let test = kept[place];
                let node = Node(u32::try_from(place).unwrap_or(0));
                ((test.variable, test.low, test.high), node)
            })
            .collect();
        self.nodes = kept;
        self.memo.clear();
        Renamed(renamed)
    }

    /// Empties the store for another program, keeping its tables' room.
    pub(crate) fn clear(&mut self) {
        self.nodes.truncate(2);
        self.unique.clear();
        self.memo.clear();
        self.atoms.clear();
        self.variables.clear();
        self.overflow = false;
    }

    /// Whether a node was refused for want of room since the store was
    /// made or cleared.
    pub(crate) const fn overflowed(&self) -> bool {
        self.overflow
    }

    /// How many nodes the store holds, the constants included.
    pub(crate) fn nodes(&self) -> usize {
        self.nodes.len()
    }

    /// How many atoms it has made.
    pub(crate) fn atoms(&self) -> usize {
        self.atoms.len()
    }

    /// The function true where `atom` holds. Its variable is made the
    /// first time the atom is asked for, born in the block at `born` in
    /// reverse postorder.
    pub(crate) fn atom(&mut self, atom: Atom, born: usize) -> Node {
        let next = u32::try_from(self.atoms.len()).unwrap_or(NO_VARIABLE - 1);
        let variable = *self.variables.entry(atom).or_insert(next);
        if variable == next {
            self.atoms.push((atom, born));
        }
        self.make(variable, Node::FALSE, Node::TRUE)
    }

    /// The atom `variable` stands for and the block it was born in.
    pub(crate) fn atom_of(&self, variable: u32) -> Option<(Atom, usize)> {
        self.atoms.get(variable as usize).copied()
    }

    /// The variable `node` tests; past every variable for a constant.
    pub(crate) fn variable(&self, node: Node) -> u32 {
        self.test(node).variable
    }

    /// The test of `node`.
    fn test(&self, node: Node) -> Test {
        self.nodes.get(node.index()).copied().unwrap_or(CONSTANT)
    }

    /// The node testing `variable`, `low` where it is false and `high`
    /// where it is true.
    pub(crate) fn make(&mut self, variable: u32, low: Node, high: Node) -> Node {
        if low == high {
            return low;
        }
        if let Some(&node) = self.unique.get(&(variable, low, high)) {
            return node;
        }
        if self.nodes.len() >= self.limit {
            self.overflow = true;
            return Node::FALSE;
        }
        let node = Node(u32::try_from(self.nodes.len()).unwrap_or(0));
        self.nodes.push(Test {
            variable,
            low,
            high,
        });
        self.unique.insert((variable, low, high), node);
        node
    }

    /// The functions `node` is where `variable` is false and where it is
    /// true: its children when it tests `variable`, else itself twice.
    pub(crate) fn cofactors(&self, node: Node, variable: u32) -> (Node, Node) {
        let test = self.test(node);
        if test.variable == variable && !node.is_constant() {
            (test.low, test.high)
        } else {
            (node, node)
        }
    }

    /// If `f` then `g` else `h`.
    pub(crate) fn ite(&mut self, f: Node, g: Node, h: Node) -> Node {
        if f == Node::TRUE {
            return g;
        }
        if f == Node::FALSE {
            return h;
        }
        if g == h {
            return g;
        }
        if g == Node::TRUE && h == Node::FALSE {
            return f;
        }
        if let Some(&node) = self.memo.get(&(f, g, h)) {
            return node;
        }
        let top = self.variable(f).min(self.variable(g)).min(self.variable(h));
        let (f_low, f_high) = self.cofactors(f, top);
        let (g_low, g_high) = self.cofactors(g, top);
        let (h_low, h_high) = self.cofactors(h, top);
        let low = self.ite(f_low, g_low, h_low);
        let high = self.ite(f_high, g_high, h_high);
        let node = self.make(top, low, high);
        if self.memo.len() >= MEMO_LIMIT {
            self.memo.clear();
        }
        self.memo.insert((f, g, h), node);
        node
    }

    /// Not `a`.
    pub(crate) fn not(&mut self, a: Node) -> Node {
        self.ite(a, Node::FALSE, Node::TRUE)
    }

    /// `a` and `b`.
    pub(crate) fn and(&mut self, a: Node, b: Node) -> Node {
        self.ite(a, b, Node::FALSE)
    }

    /// `a` or `b`.
    pub(crate) fn or(&mut self, a: Node, b: Node) -> Node {
        self.ite(a, Node::TRUE, b)
    }

    /// `a` or `b` but not both.
    pub(crate) fn xor(&mut self, a: Node, b: Node) -> Node {
        let not_b = self.not(b);
        self.ite(a, not_b, b)
    }

    /// Whether `a` implies `b`: `a` and not `b` is FALSE.
    pub(crate) fn implies(&mut self, a: Node, b: Node) -> bool {
        let not_b = self.not(b);
        self.and(a, not_b) == Node::FALSE
    }

    /// What may still hold of `f` once every atom born in the block at
    /// `from` in reverse postorder or later is made again, as a loop
    /// does: `f` with those atoms quantified away.
    pub(crate) fn forget(&mut self, f: Node, from: usize) -> Node {
        let mut memo = FastMap::default();
        self.forget_in(f, from, &mut memo)
    }

    /// [`Self::forget`] with the results of this call so far.
    fn forget_in(&mut self, f: Node, from: usize, memo: &mut FastMap<Node, Node>) -> Node {
        if f.is_constant() {
            return f;
        }
        if let Some(&node) = memo.get(&f) {
            return node;
        }
        let test = self.test(f);
        let low = self.forget_in(test.low, from, memo);
        let high = self.forget_in(test.high, from, memo);
        let born = self.atom_of(test.variable).map_or(0, |(_, born)| born);
        let node = if born >= from {
            self.or(low, high)
        } else {
            self.make(test.variable, low, high)
        };
        memo.insert(f, node);
        node
    }

    /// What may still hold of `f` once every atom born in a block whose
    /// reverse-postorder place `gone` holds for is made again: `f` with
    /// those atoms quantified away.
    pub(crate) fn forget_where(&mut self, f: Node, gone: &dyn Fn(usize) -> bool) -> Node {
        let mut memo = FastMap::default();
        self.forget_where_in(f, gone, &mut memo)
    }

    /// [`Self::forget_where`] with the results of this call so far.
    fn forget_where_in(
        &mut self,
        f: Node,
        gone: &dyn Fn(usize) -> bool,
        memo: &mut FastMap<Node, Node>,
    ) -> Node {
        if f.is_constant() {
            return f;
        }
        if let Some(&node) = memo.get(&f) {
            return node;
        }
        let test = self.test(f);
        let low = self.forget_where_in(test.low, gone, memo);
        let high = self.forget_where_in(test.high, gone, memo);
        let born = self.atom_of(test.variable).map_or(0, |(_, born)| born);
        let node = if gone(born) {
            self.or(low, high)
        } else {
            self.make(test.variable, low, high)
        };
        memo.insert(f, node);
        node
    }

    /// The function true where `atom` holds, when the store already has
    /// its variable; none otherwise, and none is made.
    pub(crate) fn existing(&mut self, atom: Atom) -> Option<Node> {
        let variable = *self.variables.get(&atom)?;
        Some(self.make(variable, Node::FALSE, Node::TRUE))
    }

    /// `f` with the variable `atom` tests, an atom's function, replaced by
    /// the function `by`.
    pub(crate) fn compose(&mut self, f: Node, atom: Node, by: Node) -> Node {
        if atom.is_constant() {
            return f;
        }
        let variable = self.variable(atom);
        if by.is_constant() {
            return self.restrict(f, variable, by == Node::TRUE);
        }
        let high = self.restrict(f, variable, true);
        let low = self.restrict(f, variable, false);
        self.ite(by, high, low)
    }

    /// `f` with each variable `fixed` holds set to its value, the results
    /// kept in `memo` for later calls with the same `fixed`.
    pub(crate) fn restrict_all(
        &mut self,
        f: Node,
        fixed: &FastMap<u32, bool>,
        memo: &mut FastMap<Node, Node>,
    ) -> Node {
        if f.is_constant() {
            return f;
        }
        if let Some(&node) = memo.get(&f) {
            return node;
        }
        let test = self.test(f);
        let node = match fixed.get(&test.variable) {
            Some(&true) => self.restrict_all(test.high, fixed, memo),
            Some(&false) => self.restrict_all(test.low, fixed, memo),
            None => {
                let low = self.restrict_all(test.low, fixed, memo);
                let high = self.restrict_all(test.high, fixed, memo);
                self.make(test.variable, low, high)
            }
        };
        memo.insert(f, node);
        node
    }

    /// `f` with `variable` set to `value`.
    pub(crate) fn restrict(&mut self, f: Node, variable: u32, value: bool) -> Node {
        let mut memo = FastMap::default();
        self.restrict_in(f, variable, value, &mut memo)
    }

    /// [`Self::restrict`] with the results of this call so far.
    fn restrict_in(
        &mut self,
        f: Node,
        variable: u32,
        value: bool,
        memo: &mut FastMap<Node, Node>,
    ) -> Node {
        let test = self.test(f);
        if f.is_constant() || test.variable > variable {
            return f;
        }
        if test.variable == variable {
            return if value { test.high } else { test.low };
        }
        if let Some(&node) = memo.get(&f) {
            return node;
        }
        let low = self.restrict_in(test.low, variable, value, memo);
        let high = self.restrict_in(test.high, variable, value, memo);
        let node = self.make(test.variable, low, high);
        memo.insert(f, node);
        node
    }

    /// The variables `f` tests, in order.
    pub(crate) fn support(&self, f: Node) -> Vec<u32> {
        let mut seen = FastSet::default();
        let mut variables = BTreeSet::new();
        let mut waiting = vec![f];
        while let Some(node) = waiting.pop() {
            if node.is_constant() || !seen.insert(node) {
                continue;
            }
            let test = self.test(node);
            variables.insert(test.variable);
            waiting.push(test.low);
            waiting.push(test.high);
        }
        variables.into_iter().collect()
    }

    /// `b` as far as `known` decides it: each variable of `b` whose atom
    /// `known` implies, or implies false, set to that value.
    pub(crate) fn given(&mut self, b: Node, known: Node) -> Node {
        let mut result = b;
        for variable in self.support(b) {
            let atom = self.make(variable, Node::FALSE, Node::TRUE);
            if self.implies(known, atom) {
                result = self.restrict(result, variable, true);
            } else {
                let not_atom = self.not(atom);
                if self.implies(known, not_atom) {
                    result = self.restrict(result, variable, false);
                }
            }
        }
        result
    }
}

/// The search for a lane that meets a set of conditions, with the sets
/// known to have none. A query of the resource trace may make 65,536
/// splits and its cache keeps 262,144 sets.
mod meet {
    use super::{NO_VARIABLE, Node, Store};
    use crate::hash::FastMap;

    /// The condition sets a meet cache keeps; past it, nothing is added.
    const MEET_SETS: usize = 1 << 18;

    /// The splits one query of the resource trace may make.
    const MEET_SPLITS: u32 = 1 << 16;

    impl Node {
        /// The node and whether it must hold, as one number: node × 2 +
        /// holds.
        fn condition(self, holds: bool) -> u32 {
            self.0 * 2 + u32::from(holds)
        }
    }

    impl Store {
        /// Whether some lane meets every condition at once, each a function
        /// and whether it holds, within a query's splits, the sets `cache`
        /// remembers to have no lane spared.
        pub(crate) fn meet(&self, conditions: &[(Node, bool)], cache: &mut MeetCache) -> Meet {
            self.meet_inside(conditions, MEET_SPLITS, Some(cache)).0
        }

        /// Whether some lane meets every condition at once, each a function
        /// and whether it holds, in at most `splits` splits, with or without
        /// the sets a cache remembers to have no lane: what the search came
        /// to and the splits it left.
        pub(crate) fn meet_inside(
            &self,
            conditions: &[(Node, bool)],
            splits: u32,
            mut cache: Option<&mut MeetCache>,
        ) -> (Meet, u32) {
            let mut work: Vec<u32> = conditions
                .iter()
                .map(|&(node, holds)| node.condition(holds))
                .collect();
            let mut budget = splits;
            let found = self.search(&mut work, 0, &mut budget, &mut cache);
            (found, budget)
        }

        /// The search of the conditions from `start` of `work`: constants
        /// dropped, a false one ending it; the rest sorted and made unique; a
        /// set remembered to have no lane charged the splits it took; else one
        /// split on the lowest variable they test, false first. A set found to
        /// have no lane is remembered with the splits it took. The levels below
        /// put their sets after this one's and take them off again.
        fn search(
            &self,
            work: &mut Vec<u32>,
            start: usize,
            budget: &mut u32,
            cache: &mut Option<&mut MeetCache>,
        ) -> Meet {
            let mut kept = start;
            for at in start..work.len() {
                let condition = work[at];
                let node = Node(condition >> 1);
                if node.is_constant() {
                    if (node == Node::TRUE) != (condition & 1 == 1) {
                        work.truncate(start);
                        return Meet::Never;
                    }
                } else {
                    work[kept] = condition;
                    kept += 1;
                }
            }
            work.truncate(kept);
            if kept == start {
                return Meet::Lane;
            }
            if *budget == 0 {
                return Meet::GaveUp;
            }
            work[start..].sort_unstable();
            let mut unique = start + 1;
            for at in start + 1..kept {
                if work[at] != work[unique - 1] {
                    work[unique] = work[at];
                    unique += 1;
                }
            }
            work.truncate(unique);
            if let Some(&splits) = cache
                .as_deref()
                .and_then(|cache| cache.sets.get(&work[start..]))
            {
                let fit = splits <= *budget;
                *budget = budget.saturating_sub(splits);
                return if fit { Meet::Never } else { Meet::GaveUp };
            }
            let before = *budget;
            *budget -= 1;
            let end = work.len();
            let variable = work[start..end]
                .iter()
                .map(|&condition| self.variable(Node(condition >> 1)))
                .min()
                .unwrap_or(NO_VARIABLE);
            for value in [false, true] {
                for at in start..end {
                    let condition = work[at];
                    let (low, high) = self.cofactors(Node(condition >> 1), variable);
                    let child = if value { high } else { low };
                    work.push(child.condition(condition & 1 == 1));
                }
                let found = self.search(work, end, budget, cache);
                work.truncate(end);
                if found != Meet::Never {
                    return found;
                }
            }
            if let Some(cache) = cache.as_deref_mut()
                && cache.sets.len() < MEET_SETS
            {
                cache.sets.insert(work[start..end].into(), before - *budget);
            }
            Meet::Never
        }
    }

    /// What a meet search came to.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Meet {
        /// No lane meets every condition.
        Never,
        /// Some lane does.
        Lane,
        /// The search ran out of splits, which counts as a lane that does.
        GaveUp,
    }

    impl Meet {
        /// Whether a lane may meet the conditions: found, or not ruled out.
        pub(crate) fn possible(self) -> bool {
            self != Self::Never
        }
    }

    /// Condition sets shown to have no lane, each with the splits it took,
    /// shared by the queries of one resource trace.
    #[derive(Debug, Default)]
    pub struct MeetCache {
        /// The sets, sorted and unique, each condition node × 2 + holds.
        sets: FastMap<Box<[u32]>, u32>,
    }

    impl MeetCache {
        /// How many sets it remembers.
        #[cfg(test)]
        pub(crate) fn len(&self) -> usize {
            self.sets.len()
        }

        /// The sets naming a node at or past `first` forgotten, as a store
        /// going back to that place forgets those nodes.
        pub(crate) fn forget_from(&mut self, first: Node) {
            self.sets
                .retain(|set, _| set.iter().all(|&condition| condition >> 1 < first.0));
        }
    }
}

pub use meet::{Meet, MeetCache};

impl Mark {
    /// The first node made after it.
    pub(crate) fn first(self) -> Node {
        Node(u32::try_from(self.0).unwrap_or(u32::MAX))
    }
}
