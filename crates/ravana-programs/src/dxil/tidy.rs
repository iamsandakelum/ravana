//! Clean-up passes over a built module. Each is exact: the module computes
//! the same values and has the same effects for every input. A set of
//! [`Passes`] says which run:
//!
//! - dead: in the blocks control reaches, what neither writes nor is read
//!   goes; the other blocks are emptied;
//! - fold: integer arithmetic and comparisons of constants, identities,
//!   phis of one value and branches on constants; never float arithmetic,
//!   as `x + 0.0` and `x × 1.0` are not `x` for every `x`;
//! - reuse: an instruction without effect gives the result of an alike one
//!   every path to it passes, and alike phis of a block merge, an
//!   instruction kept apart ([`Module::keep_apart`]) neither taking one
//!   nor giving its own;
//! - facts: in the blocks only one side of a branch leads to, its
//!   condition and the conditions it is made of are known;
//! - loads: a read of a place its block read before, or a wave operation
//!   it ran before, gives that result while nothing writes between;
//! - fixed: in a module that writes no view, a read without derivatives
//!   through a view for reading alone gives the result of an alike one
//!   every path to it passes;
//! - gates: work no lane of a wave takes steps behind a vote of its own
//!   (`super::gates`), run apart from the others by the program's emitter,
//!   which knows its stage.

use std::cell::Cell;
use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::hash::Hash;
use std::ops::BitOr;

use super::live::Effect;
use super::module::{Binary, Block, Module, Op, Predicate, Terminator, Type, Value};
use super::op::{Operation, properties};

#[cfg(test)]
mod tests;

/// The most rounds of merging and pruning.
const ROUNDS: usize = 4;

/// How many levels of a branch's condition are taken apart into facts.
const FACT_DEPTH: u32 = 8;

/// The operations that write views.
const VIEW_WRITES: [Operation; 5] = [
    Operation::RawBufferStore,
    Operation::BufferStore,
    Operation::TextureStore,
    Operation::AtomicBinOp,
    Operation::AtomicCompareExchange,
];

/// The operations that read views without derivatives.
const VIEW_READS: [Operation; 3] = [
    Operation::RawBufferLoad,
    Operation::BufferLoad,
    Operation::TextureLoad,
];

/// A set of clean-up passes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Passes(u32);

impl Passes {
    /// No pass.
    pub const NONE: Self = Self(0);
    /// Drops what neither writes nor is read, and empties the blocks
    /// control never reaches.
    pub const DEAD: Self = Self(1);
    /// Folds constants and identities and prunes branches on constants.
    pub const FOLD: Self = Self(2);
    /// Gives an instruction without effect the result of an alike one
    /// that dominates it, and merges alike phis.
    pub const REUSE: Self = Self(4);
    /// Knows a branch's condition where one side alone leads.
    pub const FACTS: Self = Self(8);
    /// Gives a read the result of an alike one earlier in its block with
    /// no write between.
    pub const LOADS: Self = Self(16);
    /// Gives a read through a view for reading alone the result of an
    /// alike one that dominates it, in a module that writes no view.
    pub const FIXED: Self = Self(256);
    /// Puts work no lane of a wave takes behind a vote of its own.
    pub const GATES: Self = Self(512);
    /// Every pass.
    pub const ALL: Self = Self(799);

    /// The passes `bits` names, a bit each as the constants above have
    /// them; other bits are not passes.
    pub const fn from_bits(bits: u32) -> Self {
        Self(bits & Self::ALL.0)
    }

    /// The bits naming the passes.
    pub const fn bits(self) -> u32 {
        self.0
    }

    /// Whether every pass of `other` is in the set.
    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    /// Whether some pass of `other` is in the set.
    const fn intersects(self, other: Self) -> bool {
        self.0 & other.0 != 0
    }
}

impl BitOr for Passes {
    type Output = Self;

    /// The passes of either set.
    fn bitor(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

/// A map whose insertions are taken back when the part of the walk that
/// made them is left.
#[derive(Debug)]
struct Scoped<K, V> {
    /// The entries.
    map: HashMap<K, V>,
    /// Each insertion's key and what it replaced, to take it back.
    undo: Vec<(K, Option<V>)>,
}

impl<K: Hash + Eq + Clone, V: Copy> Scoped<K, V> {
    /// An empty map.
    fn new() -> Self {
        Self {
            map: HashMap::new(),
            undo: Vec::new(),
        }
    }

    /// What `key` maps to.
    fn get(&self, key: &K) -> Option<V> {
        self.map.get(key).copied()
    }

    /// Maps `key` to `value` until taken back.
    fn insert(&mut self, key: K, value: V) {
        let old = self.map.insert(key.clone(), value);
        self.undo.push((key, old));
    }

    /// The point [`Scoped::undo`] takes the map back to.
    fn mark(&self) -> usize {
        self.undo.len()
    }

    /// Takes back the insertions made since `mark`.
    fn undo(&mut self, mark: usize) {
        for (key, old) in self.undo.drain(mark..).rev() {
            match old {
                Some(value) => {
                    self.map.insert(key, value);
                }
                None => {
                    self.map.remove(&key);
                }
            }
        }
    }
}

/// The dominator tree of the blocks control reaches.
#[derive(Debug)]
struct Tree {
    /// The reached blocks in reverse postorder from the entry.
    order: Vec<usize>,
    /// For each block, the blocks of its incoming edges, one per edge.
    predecessors: Vec<Vec<usize>>,
    /// For each block, the blocks it immediately dominates, in reverse
    /// postorder.
    children: Vec<Vec<usize>>,
}

/// What an instruction computes, for finding alike ones: its type and its
/// operation.
type Key = (Type, Op);

/// What a walk of the dominator tree knows and has done.
#[derive(Debug)]
struct Walk {
    /// The passes that run.
    passes: Passes,
    /// The constants false and true.
    truth: [Value; 2],
    /// What each replaced instruction stands for.
    replaced: HashMap<Value, Value>,
    /// The results of instructions without effect in the blocks that
    /// dominate the one walked, by what they compute.
    computed: Scoped<Key, Value>,
    /// The values known to hold or not there.
    bits: Scoped<Value, bool>,
    /// The comparisons known to hold or not there, by predicate and
    /// operands.
    compares: Scoped<(Predicate, Value, Value), bool>,
    /// The reads and wave operations of the block walked since its last
    /// write, by what they compute.
    read: HashMap<Key, Value>,
    /// Whether reads through views for reading alone are reused like
    /// instructions without effect: the fixed pass runs and the module
    /// writes no view.
    fixed: bool,
    /// Whether the walk changed the module.
    changed: bool,
}

impl Walk {
    /// What `value` stands for now.
    fn follow(&self, value: Value) -> Value {
        follow(&self.replaced, value)
    }

    /// Replaces the instruction `value` by `by`.
    fn replace(&mut self, value: Value, by: Value) {
        self.replaced.insert(value, by);
        self.changed = true;
    }

    /// The constant for `holds`.
    fn truth(&self, holds: bool) -> Value {
        self.truth[usize::from(holds)]
    }
}

/// A step of the walk over the dominator tree.
#[derive(Debug, Clone, Copy)]
enum Step {
    /// Visits a block, then the blocks it dominates.
    Enter(usize),
    /// Leaves a subtree, taking back what it learned: the marks of the
    /// computed results, the bits and the comparisons.
    Leave([usize; 3]),
}

impl Module {
    /// Runs the clean-up `passes`: rounds of merging, each followed by
    /// pruning when folding, until a round changes nothing or the fourth
    /// is done, then dropping what is dead.
    pub fn tidy(&mut self, passes: Passes) {
        if passes.intersects(
            Passes::FOLD | Passes::REUSE | Passes::FACTS | Passes::LOADS | Passes::FIXED,
        ) {
            for _ in 0..ROUNDS {
                let merged = self.merge(passes);
                let pruned = passes.contains(Passes::FOLD) && self.prune();
                if !merged && !pruned {
                    break;
                }
            }
        }
        if passes.contains(Passes::DEAD) {
            self.dead();
        }
    }

    /// The dominator tree of the reached blocks: each block's immediate
    /// dominator found by meeting those of its predecessors, until none
    /// changes.
    fn tree(&self) -> Tree {
        let order = self.layout();
        let count = self.blocks.len();
        let mut position = vec![usize::MAX; count];
        let mut predecessors = vec![Vec::new(); count];
        for (at, &block) in order.iter().enumerate() {
            position[block] = at;
            for successor in self.successors(block) {
                predecessors[successor].push(block);
            }
        }
        let mut children = vec![Vec::new(); count];
        let Some((&entry, rest)) = order.split_first() else {
            return Tree {
                order,
                predecessors,
                children,
            };
        };
        let mut dominator = vec![usize::MAX; count];
        dominator[entry] = entry;
        let mut changed = true;
        while changed {
            changed = false;
            for &block in rest {
                let mut found = usize::MAX;
                for &from in &predecessors[block] {
                    if dominator[from] == usize::MAX {
                        continue;
                    }
                    found = if found == usize::MAX {
                        from
                    } else {
                        meet(&dominator, &position, from, found)
                    };
                }
                if dominator[block] != found {
                    dominator[block] = found;
                    changed = true;
                }
            }
        }
        for &block in rest {
            if let Some(parent) = children.get_mut(dominator[block]) {
                parent.push(block);
            }
        }
        Tree {
            order,
            predecessors,
            children,
        }
    }

    /// The instructions of `block` that lead it: its phis.
    pub(super) fn phis(&self, block: usize) -> &[u32] {
        let instructions = &self.blocks[block].instructions;
        let count = instructions
            .iter()
            .take_while(|&&at| matches!(self.instructions[at as usize].op, Op::Phi(_)))
            .count();
        &instructions[..count]
    }

    /// One walk over the dominator tree, folding, reusing and learning as
    /// `passes` has it; whether it changed anything. Replaced instructions
    /// leave their blocks and every operand is resolved.
    fn merge(&mut self, passes: Passes) -> bool {
        let tree = self.tree();
        let Some(&entry) = tree.order.first() else {
            return false;
        };
        let mut walk = Walk {
            passes,
            truth: [self.bool(false), self.bool(true)],
            replaced: HashMap::new(),
            computed: Scoped::new(),
            bits: Scoped::new(),
            compares: Scoped::new(),
            read: HashMap::new(),
            fixed: passes.contains(Passes::FIXED) && self.writes_no_view(),
            changed: false,
        };
        if passes.contains(Passes::FOLD) {
            self.fold_phis(&tree.order, &mut walk);
        }
        let mut steps = vec![Step::Enter(entry)];
        while let Some(step) = steps.pop() {
            match step {
                Step::Enter(block) => {
                    steps.push(Step::Leave([
                        walk.computed.mark(),
                        walk.bits.mark(),
                        walk.compares.mark(),
                    ]));
                    self.visit(block, &tree, &mut walk);
                    steps.extend(
                        tree.children[block]
                            .iter()
                            .rev()
                            .map(|&child| Step::Enter(child)),
                    );
                }
                Step::Leave([computed, bits, compares]) => {
                    walk.computed.undo(computed);
                    walk.bits.undo(bits);
                    walk.compares.undo(compares);
                }
            }
        }
        if walk.changed {
            for block in &mut self.blocks {
                block
                    .instructions
                    .retain(|&at| !walk.replaced.contains_key(&Value::Instruction(at)));
            }
            self.substitute(&walk.replaced);
        }
        walk.changed
    }

    /// Replaces each phi of the reached blocks whose incoming values,
    /// besides itself, are one value by that value, until none is left.
    fn fold_phis(&mut self, order: &[usize], walk: &mut Walk) {
        loop {
            let mut again = false;
            for &block in order {
                for at in self.phis(block).to_vec() {
                    let value = Value::Instruction(at);
                    if walk.replaced.contains_key(&value) {
                        continue;
                    }
                    let replaced = &walk.replaced;
                    self.instructions[at as usize]
                        .op
                        .operands_mut(&|operand| follow(replaced, operand));
                    if let Some(one) = self.refold(at)
                        && one != value
                    {
                        walk.replace(value, one);
                        again = true;
                    }
                }
            }
            if !again {
                return;
            }
        }
    }

    /// Visits `block`: learns what its one incoming edge says, merges its
    /// alike phis, then folds, reuses and learns through its body and its
    /// branch.
    fn visit(&mut self, block: usize, tree: &Tree, walk: &mut Walk) {
        if walk.passes.contains(Passes::FACTS) {
            self.learn_edge(block, tree, walk);
        }
        walk.read.clear();
        let phis = self.phis(block).to_vec();
        if walk.passes.contains(Passes::REUSE) {
            self.merge_phis(&phis, walk);
        }
        let body = self.blocks[block].instructions[phis.len()..].to_vec();
        for at in body {
            self.visit_instruction(at, walk);
        }
        if let Some(Terminator::Branch(condition, ..)) = &mut self.blocks[block].terminator
            && let Some(holds) = walk.bits.get(&walk.follow(*condition))
        {
            *condition = walk.truth(holds);
            walk.changed = true;
        }
    }

    /// Replaces each of `phis` whose incoming blocks and values are those
    /// of an earlier one by that one.
    fn merge_phis(&self, phis: &[u32], walk: &mut Walk) {
        let mut seen: HashMap<(Type, Vec<(Block, Value)>), Value> = HashMap::new();
        for &at in phis {
            let value = Value::Instruction(at);
            let instruction = &self.instructions[at as usize];
            let Op::Phi(incoming) = &instruction.op else {
                continue;
            };
            if walk.replaced.contains_key(&value) {
                continue;
            }
            let mut pairs: Vec<(Block, Value)> = incoming
                .iter()
                .map(|&(incoming, from)| (from, walk.follow(incoming)))
                .collect();
            pairs.sort_unstable();
            match seen.entry((instruction.ty, pairs)) {
                Entry::Occupied(first) => walk.replace(value, *first.get()),
                Entry::Vacant(slot) => {
                    slot.insert(value);
                }
            }
        }
    }

    /// Visits the instruction `at`: its operands resolved and known bits
    /// put in, then replaced by a comparison's known outcome, by what it
    /// folds to, or by an alike result before it.
    fn visit_instruction(&mut self, at: u32, walk: &mut Walk) {
        let value = Value::Instruction(at);
        let learned = Cell::new(false);
        let (replaced, bits, truth) = (&walk.replaced, &walk.bits, walk.truth);
        self.instructions[at as usize].op.operands_mut(&|operand| {
            let operand = follow(replaced, operand);
            bits.get(&operand).map_or(operand, |holds| {
                learned.set(true);
                truth[usize::from(holds)]
            })
        });
        walk.changed |= learned.get();
        if self.apart.contains(&at) {
            if matches!(
                self.effect(&self.instructions[at as usize].op),
                Effect::Writes
            ) {
                walk.read.clear();
            }
            return;
        }
        if let Op::Compare(predicate, a, b) = self.instructions[at as usize].op
            && let Some(holds) = walk.compares.get(&(predicate, a, b))
        {
            walk.replace(value, walk.truth(holds));
            return;
        }
        if walk.passes.contains(Passes::FOLD)
            && let Some(folded) = self.simplify(at, walk)
        {
            walk.replace(value, folded);
            return;
        }
        match self.effect(&self.instructions[at as usize].op) {
            Effect::Pure => self.reuse(at, walk.passes.contains(Passes::REUSE), walk),
            Effect::Reads if walk.fixed && self.reads_unwritten_view(at) => {
                self.reuse(at, true, walk);
            }
            Effect::Reads | Effect::Lanes => {
                if walk.passes.contains(Passes::LOADS)
                    && let Some(key) = self.key(at)
                {
                    match walk.read.get(&key) {
                        Some(&earlier) => walk.replace(value, earlier),
                        None => {
                            walk.read.insert(key, value);
                        }
                    }
                }
            }
            Effect::Writes => walk.read.clear(),
        }
    }

    /// Gives the instruction `at` the result of an alike one that
    /// dominates it, where `reused`, or keeps it for those it dominates.
    fn reuse(&self, at: u32, reused: bool, walk: &mut Walk) {
        let Some(key) = self.key(at).filter(|_| reused) else {
            return;
        };
        let value = Value::Instruction(at);
        match walk.computed.get(&key) {
            Some(earlier) => walk.replace(value, earlier),
            None => walk.computed.insert(key, value),
        }
    }

    /// Whether the instruction `at` calls one of the DXIL `operations`.
    fn calls_one_of(&self, at: u32, operations: &[Operation]) -> bool {
        self.calls_one_of_value(Value::Instruction(at), operations)
    }

    /// Whether `value` is a call of one of the DXIL `operations`.
    fn calls_one_of_value(&self, value: Value, operations: &[Operation]) -> bool {
        let Some(Op::Call(Value::Function(function), arguments)) = self.op_of(value) else {
            return false;
        };
        let named = self
            .functions
            .get(*function as usize)
            .is_some_and(|function| function.name.starts_with("dx.op."));
        named
            && arguments
                .first()
                .and_then(|&code| self.int_value(code))
                .is_some_and(|code| operations.iter().any(|&operation| operation as i64 == code))
    }

    /// Whether the instruction `at` reads a view without derivatives
    /// through a handle annotated as a view for reading alone.
    fn reads_unwritten_view(&self, at: u32) -> bool {
        let Op::Call(_, arguments) = &self.instructions[at as usize].op else {
            return false;
        };
        let Some(&handle) = arguments.get(1) else {
            return false;
        };
        let Some(Op::Call(_, annotation)) = self.op_of(handle) else {
            return false;
        };
        self.calls_one_of(at, &VIEW_READS)
            && self.calls_one_of_value(handle, &[Operation::AnnotateHandle])
            && self
                .properties_kind(annotation)
                .is_some_and(|kind| kind & i64::from(properties::WRITABLE) == 0)
    }

    /// Whether no instruction of the module writes a view.
    fn writes_no_view(&self) -> bool {
        !self
            .blocks
            .iter()
            .flat_map(|block| &block.instructions)
            .any(|&at| self.calls_one_of(at, &VIEW_WRITES))
    }

    /// What the instruction `at` folds to, a choice's arms that are
    /// choices by its own condition first taken through.
    fn simplify(&mut self, at: u32, walk: &mut Walk) -> Option<Value> {
        if let Op::Select(condition, if_true, if_false) = self.instructions[at as usize].op {
            let arms = [
                self.arm(condition, if_true, true, walk),
                self.arm(condition, if_false, false, walk),
            ];
            if arms != [if_true, if_false] {
                self.instructions[at as usize].op = Op::Select(condition, arms[0], arms[1]);
                walk.changed = true;
            }
        }
        let folded = walk.follow(self.refold(at)?);
        (folded != Value::Instruction(at)).then_some(folded)
    }

    /// What `arm` gives when `condition` is `side`, through choices by the
    /// same condition.
    fn arm(&self, condition: Value, mut arm: Value, side: bool, walk: &Walk) -> Value {
        while let Some(&Op::Select(inner, if_true, if_false)) = self.op_of(arm)
            && walk.follow(inner) == condition
        {
            arm = walk.follow(if side { if_true } else { if_false });
        }
        arm
    }

    /// What the instruction `at` computes, for finding alike ones: the
    /// operands of a commutative integer operation in order; none for
    /// what is never alike another, as phis, stack memory, volatile loads
    /// and writes.
    fn key(&self, at: u32) -> Option<Key> {
        let instruction = &self.instructions[at as usize];
        let op = match instruction.op {
            Op::Phi(_)
            | Op::Alloca(..)
            | Op::Load(_, true)
            | Op::Store(..)
            | Op::Atomic(..)
            | Op::CompareExchange(..) => return None,
            Op::Binary(
                op @ (Binary::Add | Binary::Mul | Binary::And | Binary::Or | Binary::Xor),
                a,
                b,
            ) => Op::Binary(op, a.min(b), a.max(b)),
            ref op => op.clone(),
        };
        Some((instruction.ty, op))
    }

    /// Learns, in `block`, the condition of the branch its one incoming
    /// edge comes from, as the side taken says.
    fn learn_edge(&self, block: usize, tree: &Tree, walk: &mut Walk) {
        let [from] = tree.predecessors[block][..] else {
            return;
        };
        let Some(&Terminator::Branch(condition, if_true, if_false)) =
            self.blocks[from].terminator.as_ref()
        else {
            return;
        };
        if if_true == if_false || tree.order.first() == Some(&block) {
            return;
        }
        let holds = if_true.0 as usize == block;
        self.learn(walk.follow(condition), holds, FACT_DEPTH, walk);
    }

    /// Records that `value` holds or not, and, `depth` levels down, what
    /// that says of the values it is made of: both sides of an `and` that
    /// holds hold, neither of an `or` that does not; the other side of an
    /// `xor` with a bit is known; a comparison's opposite is.
    fn learn(&self, value: Value, holds: bool, depth: u32, walk: &mut Walk) {
        if depth == 0 || !matches!(value, Value::Instruction(_)) {
            return;
        }
        walk.bits.insert(value, holds);
        match self.op_of(value) {
            Some(&Op::Binary(Binary::And, a, b)) if holds => {
                self.learn(walk.follow(a), true, depth - 1, walk);
                self.learn(walk.follow(b), true, depth - 1, walk);
            }
            Some(&Op::Binary(Binary::Or, a, b)) if !holds => {
                self.learn(walk.follow(a), false, depth - 1, walk);
                self.learn(walk.follow(b), false, depth - 1, walk);
            }
            Some(&Op::Binary(Binary::Xor, a, b)) => {
                let (other, bit) = match (self.bit(a), self.bit(b)) {
                    (_, Some(bit)) => (a, bit),
                    (Some(bit), None) => (b, bit),
                    (None, None) => return,
                };
                self.learn(walk.follow(other), holds != bit, depth - 1, walk);
            }
            Some(&Op::Compare(predicate, a, b)) => {
                let (a, b) = (walk.follow(a), walk.follow(b));
                walk.compares.insert((predicate, a, b), holds);
                walk.compares.insert((opposite(predicate), a, b), !holds);
            }
            _ => {}
        }
    }

    /// The bit `value` is, when it is a 1-bit constant.
    fn bit(&self, value: Value) -> Option<bool> {
        if self.width_of(value) != Some(1) {
            return None;
        }
        self.int_value(value).map(|bit| bit != 0)
    }

    /// Turns each branch on a constant into a jump, the side not taken
    /// losing its phis' entries from it, then drops the entries of the
    /// reached blocks' phis from blocks control no longer reaches; whether
    /// anything changed.
    fn prune(&mut self) -> bool {
        let mut changed = false;
        for from in 0..self.blocks.len() {
            let Some(&Terminator::Branch(condition, if_true, if_false)) =
                self.blocks[from].terminator.as_ref()
            else {
                continue;
            };
            let Some(constant) = self.int_value(condition) else {
                continue;
            };
            if if_true == if_false {
                continue;
            }
            let (taken, dropped) = if constant == 0 {
                (if_false, if_true)
            } else {
                (if_true, if_false)
            };
            self.blocks[from].terminator = Some(Terminator::Jump(taken));
            let source = Block(u32::try_from(from).unwrap_or(u32::MAX));
            for at in self.phis(dropped.0 as usize).to_vec() {
                if let Op::Phi(incoming) = &mut self.instructions[at as usize].op {
                    incoming.retain(|&(_, block)| block != source);
                }
            }
            changed = true;
        }
        let mut reached = vec![false; self.blocks.len()];
        let order = self.layout();
        for &block in &order {
            reached[block] = true;
        }
        for block in order {
            for at in self.phis(block).to_vec() {
                if let Op::Phi(incoming) = &mut self.instructions[at as usize].op {
                    let before = incoming.len();
                    incoming.retain(|&(_, from)| reached[from.0 as usize]);
                    changed |= incoming.len() != before;
                }
            }
        }
        changed
    }

    /// Keeps, in the blocks control reaches, the instructions that matter,
    /// and empties the other blocks.
    fn dead(&mut self) {
        let live = self.live();
        let mut reached = vec![false; self.blocks.len()];
        for block in self.layout() {
            reached[block] = true;
        }
        for (data, reached) in self.blocks.iter_mut().zip(reached) {
            if reached {
                data.instructions.retain(|&at| live[at as usize]);
            } else {
                data.instructions.clear();
            }
        }
    }
}

/// The nearest block dominating both `a` and `b`, found by walking up from
/// whichever comes later in reverse postorder.
fn meet(dominator: &[usize], position: &[usize], mut a: usize, mut b: usize) -> usize {
    while a != b {
        while position[a] > position[b] {
            a = dominator[a];
        }
        while position[b] > position[a] {
            b = dominator[b];
        }
    }
    a
}

/// What `value` stands for after the replacements in `replaced`.
fn follow(replaced: &HashMap<Value, Value>, mut value: Value) -> Value {
    while let Some(&next) = replaced.get(&value) {
        value = next;
    }
    value
}

/// The predicate that holds exactly when `predicate` does not: a float
/// one's code taken from 15, an integer one's partner.
const fn opposite(predicate: Predicate) -> Predicate {
    match predicate {
        Predicate::Oeq => Predicate::Une,
        Predicate::Une => Predicate::Oeq,
        Predicate::Ogt => Predicate::Ule,
        Predicate::Ule => Predicate::Ogt,
        Predicate::Oge => Predicate::Ult,
        Predicate::Ult => Predicate::Oge,
        Predicate::Olt => Predicate::Uge,
        Predicate::Uge => Predicate::Olt,
        Predicate::Ole => Predicate::Ugt,
        Predicate::Ugt => Predicate::Ole,
        Predicate::One => Predicate::Ueq,
        Predicate::Ueq => Predicate::One,
        Predicate::Ord => Predicate::Uno,
        Predicate::Uno => Predicate::Ord,
        Predicate::Eq => Predicate::Ne,
        Predicate::Ne => Predicate::Eq,
        Predicate::UGt => Predicate::ULe,
        Predicate::ULe => Predicate::UGt,
        Predicate::UGe => Predicate::ULt,
        Predicate::ULt => Predicate::UGe,
        Predicate::SGt => Predicate::SLe,
        Predicate::SLe => Predicate::SGt,
        Predicate::SGe => Predicate::SLt,
        Predicate::SLt => Predicate::SGe,
    }
}
