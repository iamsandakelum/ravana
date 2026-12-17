//! The program's lane conditions as the lowering takes them, on a copy of
//! the lane form's store in which the checks build their own. A condition
//! names lanes by the lane form's atoms, each a lane's bit of a mask that
//! is a function of one value. Outside loops an atom has one value a lane;
//! a value made in a loop has one a pass, so a condition carried from one
//! pass to another, or between a pass and code outside the loop that does
//! not see it, forgets its atoms born in the loop. It then holds for any
//! value of them and takes in every lane it took in before: that errs
//! toward "live" and "derived", never away from them. The lane form's
//! conditions are taken with the decided atoms set at once, and the store
//! then keeps only what they reach, as it does again once the walks' atoms
//! are forgotten and after each flag decided; each check gives back the
//! conditions it made, so a program of many walks needs room for one check
//! at a time.

use std::collections::{BTreeMap, BTreeSet};

use super::checks::{is_vector_alu, old_reads, written};
use crate::front::graph::reverse_postorder;
use crate::front::ir::{Exit, Op, Phi, Program, Value};
use crate::hash::{FastMap, FastSet};
use crate::isa::Encoding;
use crate::isa::Operand;
use crate::isa::effects::Register;
use crate::isa::fields::{EXEC, Field};
use crate::lanes::bdd::{Atom, Mark, MeetCache, Node, Renamed, Store};
use crate::lanes::form::LaneExit;
use crate::prepare::Prepared;

/// Why a check gave up: a condition outgrew the store, after which every
/// condition made is wrong.
pub(super) const TOO_LARGE: &str = "lane conditions too large";

/// The most nodes the store of the checks holds: four times a lane form's,
/// about 300 MiB at its fullest. The largest trace programs, of 36 walks,
/// keep up to 1.5 million nodes of conditions while the constants their
/// VGPRs hold are followed, and the store grows to twice what it keeps
/// before it is compacted ([`CROWDED`]); a program that outgrows even this
/// keeps its walks.
const NODE_ROOM: usize = 1 << 23;

/// The block of a read by an instruction that reads other lanes'
/// registers: no write on the reading lane's way ends it, and it always
/// counts.
pub(super) const ANYWHERE: usize = usize::MAX;

/// The reads that may see a register's value: per block holding such
/// reads, the lanes in which one of them still sees it.
pub(super) type Reads = BTreeMap<usize, Node>;

/// Live registers with the reads that may see them.
pub(super) type Live = BTreeMap<Register, Reads>;

/// A mask joined at a block: its atom and what each predecessor brings.
type Join = (Node, Vec<Node>);

/// The lane conditions of a program form.
#[derive(Debug)]
pub(super) struct Lanes<'a> {
    /// The program form.
    pub(super) program: &'a Program,
    /// The store the conditions live in.
    store: Store,
    /// The searches for a meeting lane shown to find none.
    meets: MeetCache,
    /// Each block's place in reverse postorder; `usize::MAX` for one not
    /// reached.
    pub(super) index: Vec<usize>,
    /// Per block, in predecessor order: the predecessor and whether over
    /// its taken edge.
    pub(super) incoming: Vec<Vec<(usize, bool)>>,
    /// Per loop header: its loop's blocks, by place in reverse postorder.
    loops: FastMap<usize, Vec<bool>>,
    /// Per block: the headers of the loops holding it.
    pub(super) within: Vec<Vec<usize>>,
    /// Per block: its mask joins, each its atom and what each predecessor
    /// brings.
    joins: Vec<Vec<Join>>,
    /// Each instruction's guard, by block and place.
    pub(super) guards: Vec<Vec<Option<Node>>>,
    /// What holds in every lane entering each block.
    pub(super) reach: Vec<Node>,
    /// Per block closed by a branch on a lane condition: when a lane takes
    /// it.
    when: Vec<Option<Node>>,
    /// The block defining each value.
    pub(super) defs: FastMap<Value, usize>,
    /// The first-lane reads that give each lane its own value: those of
    /// the proven per-lane resource loops, and of the loops that keep the
    /// lanes still to serve in an SGPR, and those of descriptor words every
    /// lane holds alike.
    pub(super) own: FastSet<Value>,
    /// Per block: the walk holding it.
    pub(super) walk_of: Vec<Option<usize>>,
    /// Per walk: its blocks, by place in reverse postorder.
    walk_sets: Vec<Vec<bool>>,
}

impl<'a> Lanes<'a> {
    /// The conditions of `prepared`, the compares of the per-lane resource
    /// loops its trace proved, and of the console compiler's loops that
    /// keep the lanes still to serve in an SGPR, taken as true in every
    /// lane: each lane entering such a loop runs its body once, with its
    /// own descriptor.
    ///
    /// # Errors
    ///
    /// Returns [`TOO_LARGE`] when the store overflowed.
    pub(super) fn new(prepared: &'a Prepared) -> Result<Self, String> {
        let program = &prepared.program;
        let form = &prepared.lanes;
        let mut store = form.store.clone();
        store.set_limit(NODE_ROOM);
        let (order, index) = reverse_postorder(program);
        let served = served(program, &order);
        let decided = decided(prepared, &served, &mut store);
        let mut lowering = Lowering::of(&decided, &store);
        let mut lowered = |store: &mut Store, node: Node| lowering.lower(store, node);
        let mut guards: Vec<Vec<Option<Node>>> = form
            .guards
            .iter()
            .map(|block| {
                block
                    .iter()
                    .map(|guard| guard.map(|guard| lowered(&mut store, guard)))
                    .collect()
            })
            .collect();
        let mut reach: Vec<Node> = form
            .reach
            .iter()
            .map(|&reach| lowered(&mut store, reach))
            .collect();
        let mut when: Vec<Option<Node>> = form
            .exits
            .iter()
            .map(|exit| match *exit {
                LaneExit::Branch { when, .. } => Some(lowered(&mut store, when)),
                _ => None,
            })
            .collect();
        let count = program.blocks.len();
        let defs = definitions(program);
        let gone: FastSet<Value> = served.iter().flat_map(|served| served.joins).collect();
        let mut joins: Vec<Vec<Join>> = vec![Vec::new(); count];
        for (id, brought) in form.joins.iter().filter(|(id, _)| !gone.contains(id)) {
            if let (Some(&block), Some(atom)) = (defs.get(id), store.existing(Atom::Join(*id))) {
                let brought = brought
                    .iter()
                    .map(|&node| lowered(&mut store, node))
                    .collect();
                joins[block].push((atom, brought));
            }
        }
        let mut incoming = vec![Vec::new(); count];
        for (from, held) in program.blocks.iter().enumerate() {
            for (place, next) in held.exit.successors().enumerate() {
                if let Some(list) = incoming.get_mut(next) {
                    list.push((from, place == 0));
                }
            }
        }
        let loops = natural_loops(program, &order, &index);
        let within = loops_within(&loops, &index);
        if !store.overflowed() {
            compacted(
                &mut store,
                &mut guards,
                &mut reach,
                &mut when,
                (&mut joins, &[]),
            );
        }
        if store.overflowed() {
            return Err(String::from(TOO_LARGE));
        }
        Ok(Self {
            program,
            store,
            meets: MeetCache::default(),
            index,
            incoming,
            loops,
            within,
            joins,
            guards,
            reach,
            when,
            defs,
            own: prepared
                .trace
                .waterfall
                .reads
                .iter()
                .chain(&prepared.trace.kept_reads)
                .chain(served.iter().flat_map(|served| &served.reads))
                .copied()
                .collect(),
            walk_of: vec![None; count],
            walk_sets: Vec::new(),
        })
    }

    /// Whether the store overflowed.
    pub(super) const fn overflowed(&self) -> bool {
        self.store.overflowed()
    }

    /// The store kept to what the lanes' conditions, the pairs `pairs` and
    /// the nodes `nodes` reach, each renamed, and the remembered searches
    /// forgotten, as the nodes they name take other places; nothing once
    /// the store has overflowed.
    fn compact(&mut self, pairs: &mut [(Node, Node)], nodes: &mut [Node]) {
        if self.store.overflowed() {
            return;
        }
        let kept: Vec<Node> = pairs
            .iter()
            .flat_map(|&(atom, by)| [atom, by])
            .chain(nodes.iter().copied())
            .collect();
        let renamed = compacted(
            &mut self.store,
            &mut self.guards,
            &mut self.reach,
            &mut self.when,
            (&mut self.joins, &kept),
        );
        for (atom, by) in pairs.iter_mut() {
            *atom = renamed.of(*atom);
            *by = renamed.of(*by);
        }
        for node in nodes.iter_mut() {
            *node = renamed.of(*node);
        }
        self.meets = MeetCache::default();
    }

    /// The store's place now, for [`Self::rollback`].
    pub(super) fn mark(&self) -> Mark {
        self.store.mark()
    }

    /// The conditions as they were at `mark`: those made since forgotten,
    /// with the searches that named them. Every condition the lanes keep
    /// was made before any mark a check takes.
    pub(super) fn rollback(&mut self, mark: Mark) {
        self.store.rollback(mark);
        self.meets.forget_from(mark.first());
    }

    /// Takes the walks, each the blocks of one; what lanes reach of the code
    /// kept outside them holds then for any value of the walks' atoms. Then
    /// the compares of a VGPR with a constant that a flag kept in the VGPR
    /// answers in every lane running them are decided.
    pub(super) fn set_walks(&mut self, walks: &[Vec<bool>]) {
        let reached = self
            .index
            .iter()
            .filter(|&&place| place != usize::MAX)
            .count();
        self.walk_sets = walks
            .iter()
            .map(|inside| {
                let mut set = vec![false; reached];
                for (block, _) in inside.iter().enumerate().filter(|(_, held)| **held) {
                    if let Some(slot) = self.index.get(block).and_then(|&place| set.get_mut(place))
                    {
                        *slot = true;
                    }
                }
                set
            })
            .collect();
        for (walk, inside) in walks.iter().enumerate() {
            for (block, _) in inside.iter().enumerate().filter(|(_, held)| **held) {
                self.walk_of[block] = Some(walk);
            }
        }
        for block in 0..self.reach.len() {
            if self.walk_of[block].is_none() {
                self.reach[block] = self.forget_walks(self.reach[block]);
            }
        }
        self.compact(&mut [], &mut []);
        let (order, _) = reverse_postorder(self.program);
        self.decide_flags(&order);
    }

    /// `node` with the atoms born in any walk forgotten.
    pub(super) fn forget_walks(&mut self, node: Node) -> Node {
        if node.is_constant() {
            return node;
        }
        let walks = &self.walk_sets;
        self.store.forget_where(node, &|place| {
            walks
                .iter()
                .any(|set| set.get(place).copied().unwrap_or(false))
        })
    }

    /// `a` or `b`.
    pub(super) fn or(&mut self, a: Node, b: Node) -> Node {
        self.store.or(a, b)
    }

    /// `a` and `b`.
    pub(super) fn and(&mut self, a: Node, b: Node) -> Node {
        self.store.and(a, b)
    }

    /// Not `a`.
    pub(super) fn not(&mut self, a: Node) -> Node {
        self.store.not(a)
    }

    /// Whether some lane meets every one of `conditions`, each a function
    /// and whether it holds.
    pub(super) fn meet(&mut self, conditions: &[(Node, bool)]) -> bool {
        self.store.meet(conditions, &mut self.meets).possible()
    }

    /// What holds in a lane leaving block `from` over its taken edge, or
    /// the other.
    fn edge(&mut self, from: usize, taken: bool) -> Node {
        match (
            self.when.get(from).copied().flatten(),
            self.program.blocks[from].exit,
        ) {
            (
                Some(when),
                Exit::Branch {
                    taken: to,
                    not_taken,
                },
            ) if to != not_taken => {
                if taken {
                    when
                } else {
                    self.store.not(when)
                }
            }
            _ => Node::TRUE,
        }
    }

    /// Whether the block at reverse-postorder place `place` lies in the
    /// loop of `header`.
    fn in_loop(loops: &FastMap<usize, Vec<bool>>, header: usize, place: usize) -> bool {
        loops
            .get(&header)
            .is_some_and(|set| set.get(place).copied().unwrap_or(false))
    }

    /// `node` with the atoms born in the loops of `headers` forgotten.
    fn forget_loops(&mut self, node: Node, headers: &[usize]) -> Node {
        if headers.is_empty() || node.is_constant() {
            return node;
        }
        let loops = &self.loops;
        self.store.forget_where(node, &|place| {
            headers
                .iter()
                .any(|&header| Self::in_loop(loops, header, place))
        })
    }

    /// `node` with the atoms born in walk `walk`'s blocks, and in the loops
    /// of `headers`, forgotten.
    pub(super) fn forget_walk(&mut self, node: Node, walk: usize, headers: &[usize]) -> Node {
        if node.is_constant() {
            return node;
        }
        let (loops, set) = (&self.loops, self.walk_sets.get(walk));
        self.store.forget_where(node, &|place| {
            set.is_some_and(|set| set.get(place).copied().unwrap_or(false))
                || headers
                    .iter()
                    .any(|&header| Self::in_loop(loops, header, place))
        })
    }

    /// The headers of the loops holding `from` or `also` and not `to`.
    pub(super) fn left(&self, from: usize, also: Option<usize>, to: usize) -> Vec<usize> {
        let mut headers: BTreeSet<usize> = self.within[from].iter().copied().collect();
        if let Some(also) = also {
            headers.extend(self.within[also].iter().copied());
        }
        headers
            .into_iter()
            .filter(|header| !self.within[to].contains(header))
            .collect()
    }

    /// Backwards over the edge into `to` from its `nth` predecessor: of the
    /// lanes at that predecessor's end, those that go to `to` and for which
    /// `node` then holds there.
    pub(super) fn carry_back(&mut self, node: Node, to: usize, nth: usize) -> Node {
        if node == Node::FALSE {
            return node;
        }
        let (from, taken) = self.incoming[to][nth];
        let node = if self.index[to] <= self.index[from] {
            self.forget_loops(node, &[to])
        } else {
            let mut node = node;
            for join in 0..self.joins[to].len() {
                let (atom, brought) = (self.joins[to][join].0, self.joins[to][join].1[nth]);
                node = self.store.compose(node, atom, brought);
            }
            if self.loops.contains_key(&to) {
                self.forget_loops(node, &[to])
            } else {
                node
            }
        };
        let edge = self.edge(from, taken);
        self.store.and(node, edge)
    }

    /// Forwards over the same edge: of the lanes at the predecessor's end
    /// in which `node` holds, about a value defined in block `defined`,
    /// those arriving at `to` over it.
    pub(super) fn carry_forward(
        &mut self,
        node: Node,
        to: usize,
        nth: usize,
        defined: Option<usize>,
    ) -> Node {
        if node == Node::FALSE {
            return node;
        }
        let (from, taken) = self.incoming[to][nth];
        if let Some(walk) = self.walk_of[from].filter(|&walk| self.walk_of[to] != Some(walk)) {
            let out = self.left(from, defined, to);
            return self.forget_walk(node, walk, &out);
        }
        let edge = self.edge(from, taken);
        let node = self.store.and(node, edge);
        let reach = self.reach[from];
        let node = self.store.and(node, reach);
        if self.index[to] <= self.index[from] {
            return self.forget_loops(node, &[to]);
        }
        let out = self.left(from, defined, to);
        let mut node = self.forget_loops(node, &out);
        for join in 0..self.joins[to].len() {
            let (atom, brought) = (self.joins[to][join].0, self.joins[to][join].1[nth]);
            let differ = self.store.xor(atom, brought);
            let same = self.store.not(differ);
            node = self.store.and(node, same);
        }
        node
    }

    /// `node`, which says in which lanes value `value` is so, where block
    /// `user` reads it: out of the loops holding its definition and not
    /// `user`.
    pub(super) fn at_use(&mut self, node: Node, value: Value, user: usize) -> Node {
        match self.defs.get(&value) {
            Some(&defined) if node != Node::FALSE => {
                let out = self.left(defined, None, user);
                self.forget_loops(node, &out)
            }
            _ => node,
        }
    }

    /// Whether some lane can run instruction `op` of block `block` with
    /// `node` holding.
    pub(super) fn runs(&mut self, block: usize, op: usize, node: Node) -> bool {
        if node == Node::FALSE {
            return false;
        }
        let mut all = vec![(self.reach[block], true), (node, true)];
        if let Some(guard) = self.guards[block][op] {
            all.push((guard, true));
        }
        self.meet(&all)
    }

    /// The lanes in which what `op` (place `place` of block `block`) writes
    /// to `register` carries what `of` follows, where its new value carries
    /// it in `new`: a vector write under a guard is a choice per lane, a
    /// write that keeps part of the old value carries the old value in
    /// every lane, and only lanes reaching the block hold what it writes.
    pub(super) fn written(
        &mut self,
        of: &FastMap<Value, Node>,
        op: &Op,
        (block, place): (usize, usize),
        register: Register,
        new: Node,
    ) -> Node {
        let old = |lanes: &mut Self| match op
            .read(register)
            .and_then(|value| of.get(&value).map(|&node| (value, node)))
        {
            Some((value, node)) => lanes.at_use(node, value, block),
            None => Node::FALSE,
        };
        let node = match self.guards[block][place] {
            _ if old_reads(op).contains(&register) => {
                let old = old(self);
                self.store.or(new, old)
            }
            Some(guard) if register.is_vector() => {
                let old = old(self);
                let ran = self.store.and(guard, new);
                let outside = self.store.not(guard);
                let kept = self.store.and(outside, old);
                self.store.or(ran, kept)
            }
            _ => new,
        };
        let reach = self.reach[block];
        self.store.and(node, reach)
    }

    /// The lanes in which the registers `data` that `op`, in block
    /// `block`, reads carry what `of` follows; every lane where it reads
    /// other lanes' registers and some lane's does.
    pub(super) fn sources(
        &mut self,
        of: &FastMap<Value, Node>,
        op: &Op,
        block: usize,
        data: &[Register],
    ) -> Node {
        let mut node = Node::FALSE;
        for &(register, value) in &op.reads {
            if let Some(&carried) = of.get(&value).filter(|_| data.contains(&register)) {
                let carried = self.at_use(carried, value, block);
                node = self.store.or(node, carried);
            }
        }
        if node != Node::FALSE && other_lanes(op, &self.own) {
            Node::TRUE
        } else {
            node
        }
    }

    /// The registers among `operands` through which `op`, in block
    /// `block`, reads a value `of` gives, each with the lanes it does.
    pub(super) fn used(
        &mut self,
        of: &FastMap<Value, Node>,
        op: &Op,
        block: usize,
        operands: &[Register],
    ) -> Vec<(Register, Node)> {
        let anywhere = other_lanes(op, &self.own);
        let mut out = Vec::new();
        for &(register, value) in op
            .reads
            .iter()
            .filter(|(register, _)| operands.contains(register))
        {
            if let Some(&node) = of.get(&value).filter(|&&node| node != Node::FALSE) {
                let lanes = if anywhere {
                    Node::TRUE
                } else {
                    self.at_use(node, value, block)
                };
                out.push((register, lanes));
            }
        }
        out
    }

    /// The lanes in which join `phi` of block `block` carries what `of`
    /// follows.
    pub(super) fn phi(&mut self, of: &FastMap<Value, Node>, block: usize, phi: &Phi) -> Node {
        let mut node = Node::FALSE;
        for (nth, argument) in phi.arguments.iter().enumerate() {
            if let Some(&carried) = of.get(argument) {
                let defined = self.defs.get(argument).copied();
                let carried = self.carry_forward(carried, block, nth, defined);
                node = self.store.or(node, carried);
            }
        }
        node
    }

    /// Takes `atom` as `by` in every condition kept.
    fn decide(&mut self, atom: Node, by: Node) {
        let store = &mut self.store;
        for guard in self.guards.iter_mut().flatten().flatten() {
            *guard = store.compose(*guard, atom, by);
        }
        for reach in &mut self.reach {
            *reach = store.compose(*reach, atom, by);
        }
        for when in self.when.iter_mut().flatten() {
            *when = store.compose(*when, atom, by);
        }
        for (_, brought) in self.joins.iter_mut().flatten() {
            for node in brought.iter_mut() {
                *node = store.compose(*node, atom, by);
            }
        }
    }

    /// The lanes in which each VGPR value of `feeding` holds a constant
    /// `from` takes, as the moves of constants into VGPRs give them under
    /// their guards and the joins carry them, the blocks taken in reverse
    /// postorder `order`; none where they did not settle within [`PASSES`]
    /// passes or the store overflowed. A value of `feeding` takes in only
    /// values of it, so each comes out as it would with every VGPR value
    /// followed. Each step takes in what the moves give in a union of lanes,
    /// so the lanes of constants taken apart, once each settled, are those
    /// of them taken together. Where the store grows past [`CROWDED`] it is
    /// kept to what the lanes' conditions, the values so far, the pairs
    /// `pairs` and the nodes `nodes` reach, each renamed.
    fn constant_lanes(
        &mut self,
        order: &[usize],
        (from, feeding): (&dyn Fn(u32) -> bool, &FastSet<Value>),
        (pairs, nodes): (&mut [(Node, Node)], &mut [Node]),
    ) -> Option<FastMap<Value, Node>> {
        let program = self.program;
        let mut of: FastMap<Value, Node> = FastMap::default();
        let mut room = CROWDED.max(2 * self.store.nodes());
        for _ in 0..PASSES {
            let mut changed = false;
            for &block in order {
                let held = &program.blocks[block];
                for phi in held
                    .phis
                    .iter()
                    .filter(|phi| phi.register.is_vector() && feeding.contains(&phi.value))
                {
                    let node = self.phi(&of, block, phi);
                    changed |= of.insert(phi.value, node) != Some(node);
                }
                for (place, op) in held.ops.iter().enumerate() {
                    let new = match moved_constant(op) {
                        Some(held) if from(held) => Node::TRUE,
                        _ => Node::FALSE,
                    };
                    for &(register, value) in &op.writes {
                        if register.is_vector() && feeding.contains(&value) {
                            let node = self.written(&of, op, (block, place), register, new);
                            changed |= of.insert(value, node) != Some(node);
                        }
                    }
                }
                if self.store.nodes() > room {
                    self.compact_values(&mut of, (pairs, nodes));
                    room = CROWDED.max(2 * self.store.nodes());
                }
            }
            if self.store.overflowed() {
                return None;
            }
            if !changed {
                return Some(of);
            }
        }
        None
    }

    /// [`Self::compact`] keeping the pairs `pairs`, the nodes `nodes` and
    /// the values of `of`, each renamed.
    fn compact_values(
        &mut self,
        of: &mut FastMap<Value, Node>,
        (pairs, nodes): (&mut [(Node, Node)], &mut [Node]),
    ) {
        let mut all: Vec<Node> = nodes.to_vec();
        all.extend(of.values().copied());
        self.compact(pairs, &mut all);
        nodes.copy_from_slice(&all[..nodes.len()]);
        for (node, &renamed) in of.values_mut().zip(&all[nodes.len()..]) {
            *node = renamed;
        }
    }

    /// Per group of the constants moved into VGPRs, each of `constants`
    /// alone and then every other one, the lanes in which the VGPR value of
    /// each flag of `found` holds one of the group's, as
    /// [`Self::constant_lanes`] finds them over `feeding`, the blocks taken
    /// in reverse postorder `order`: group after group, each flag's in the
    /// order of `found`; with whether each group's settled. Between groups
    /// the store keeps only these lanes.
    fn held_at_flags(
        &mut self,
        order: &[usize],
        (constants, found): (&[u32], &[Flag]),
        feeding: &FastSet<Value>,
    ) -> (Vec<Node>, Vec<bool>) {
        let mut held = Vec::with_capacity((constants.len() + 1) * found.len());
        let mut settled = Vec::with_capacity(constants.len() + 1);
        for group in 0..=constants.len() {
            let from = |moved: u32| match constants.get(group) {
                Some(&constant) => moved == constant,
                None => constants.binary_search(&moved).is_err(),
            };
            let of = self.constant_lanes(order, (&from, feeding), (&mut [], &mut held));
            settled.push(of.is_some());
            held.extend(found.iter().map(|flag| {
                of.as_ref()
                    .and_then(|of| of.get(&flag.value))
                    .copied()
                    .unwrap_or(Node::FALSE)
            }));
            self.compact(&mut [], &mut held);
        }
        (held, settled)
    }

    /// Decides the compares of a VGPR with a constant in which every lane
    /// running one holds there a constant the moves into the VGPR and the
    /// joins it passes give, as a flag kept in a VGPR is: each lane bit of
    /// such a compare becomes the lanes in which the VGPR holds the
    /// constant it is compared with, or another, as the compare asks, the
    /// blocks taken in reverse postorder `order`. A compare where a lane
    /// running it may hold a value no move gave, or two, or whose lanes
    /// name an atom born in a walk, stays a lane condition of its own. The
    /// lanes holding each constant compared, and any other constant moved,
    /// are found once each; those holding a constant other than one
    /// compared are the union of the other groups' lanes, or, where one of
    /// those did not settle, found with all of them as one group.
    fn decide_flags(&mut self, order: &[usize]) {
        let found = flags(self.program);
        let moved: BTreeSet<u32> = self
            .program
            .blocks
            .iter()
            .flat_map(|block| block.ops.iter())
            .filter_map(moved_constant)
            .collect();
        let constants: Vec<u32> = found
            .iter()
            .map(|flag| flag.constant)
            .filter(|constant| moved.contains(constant))
            .collect::<BTreeSet<u32>>()
            .into_iter()
            .collect();
        let found: Vec<Flag> = found
            .into_iter()
            .filter(|flag| constants.binary_search(&flag.constant).is_ok())
            .collect();
        let feeding = feeding(self.program, &found);
        let (mut held, settled) = self.held_at_flags(order, (&constants, &found), &feeding);
        if self.store.overflowed() {
            return;
        }
        let count = found.len();
        let mut decided: Vec<(Node, Node)> = Vec::new();
        for (group, &constant) in constants.iter().enumerate() {
            if !settled[group] {
                continue;
            }
            let apart = settled
                .iter()
                .enumerate()
                .all(|(other, &done)| done || other == group);
            let mut other = vec![Node::FALSE; count];
            if apart {
                for (index, flag) in found.iter().enumerate() {
                    if flag.constant != constant {
                        continue;
                    }
                    for rest in (0..settled.len()).filter(|&rest| rest != group) {
                        other[index] = self.store.or(other[index], held[rest * count + index]);
                    }
                }
            } else {
                let Some(of) = self.constant_lanes(
                    order,
                    (&|moved| moved != constant, &feeding),
                    (&mut decided, &mut held),
                ) else {
                    continue;
                };
                for (index, flag) in found.iter().enumerate() {
                    other[index] = of.get(&flag.value).copied().unwrap_or(Node::FALSE);
                }
            }
            for (index, flag) in found
                .iter()
                .enumerate()
                .filter(|(_, flag)| flag.constant == constant)
            {
                let Some(atom) = self.store.existing(Atom::Lane(flag.mask)) else {
                    continue;
                };
                let is = self.at_use(held[group * count + index], flag.value, flag.block);
                let not = self.at_use(other[index], flag.value, flag.block);
                let run = match self.guards[flag.block][flag.place] {
                    Some(guard) => self.store.and(self.reach[flag.block], guard),
                    None => self.reach[flag.block],
                };
                let known = self.store.or(is, not);
                let unknown = self.store.not(known);
                let gaps = self.store.and(run, unknown);
                let both = self.store.and(is, not);
                let clash = self.store.and(run, both);
                if gaps != Node::FALSE || clash != Node::FALSE {
                    continue;
                }
                let lanes = if flag.equal { is } else { not };
                if self.forget_walks(lanes) != lanes {
                    continue;
                }
                let lanes = decided.iter().fold(lanes, |node, &(atom, by)| {
                    self.store.compose(node, atom, by)
                });
                decided.push((atom, lanes));
            }
            self.compact(&mut decided, &mut held);
        }
        while !decided.is_empty() {
            let (atom, by) = decided.remove(0);
            self.decide(atom, by);
            self.compact(&mut decided, &mut []);
        }
    }
}

/// The block defining each value of `program`.
fn definitions(program: &Program) -> FastMap<Value, usize> {
    let mut defs = FastMap::default();
    for (block, held) in program.blocks.iter().enumerate() {
        defs.extend(held.phis.iter().map(|phi| (phi.value, block)));
        defs.extend(
            held.ops
                .iter()
                .flat_map(|op| op.writes.iter())
                .map(|&(_, value)| (value, block)),
        );
    }
    defs
}

/// The passes [`Lanes::constant_lanes`] takes at most to settle.
const PASSES: usize = 8;

/// The nodes past which [`Lanes::constant_lanes`] keeps the store to what
/// it still needs, and then again past twice what that left: a pass over a
/// large program makes many conditions on the way to the few it keeps.
const CROWDED: usize = 1 << 20;

/// A compare of a VGPR with a constant, as a flag kept in a VGPR is
/// tested.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Flag {
    /// Its block.
    block: usize,
    /// Its place in the block.
    place: usize,
    /// The VGPR's value it reads.
    value: Value,
    /// The constant.
    constant: u32,
    /// Whether it asks equal, else not equal.
    equal: bool,
    /// The lane mask it writes, EXEC's for a `v_cmpx`.
    mask: Value,
}

/// The dword a constant source `field` gives an integer compare: an inline
/// integer, an inline float's bits, or the literal; none for another.
fn constant_of(field: Field) -> Option<u32> {
    match field {
        Field::Literal(value) => Some(value),
        Field::Inline(code) => match Operand::source(code, 0) {
            Operand::Int(value) => Some(i32::from(value).cast_unsigned()),
            Operand::Float(value) => Some(value.value().to_bits()),
            _ => None,
        },
        _ => None,
    }
}

/// The constant a plain `v_mov_b32` of one writes; none for any other
/// instruction.
fn moved_constant(op: &Op) -> Option<u32> {
    let plain = op.fields.modifiers.sdwa.is_none() && op.fields.modifiers.dpp.is_none();
    if op.machine.name() != "v_mov_b32" || !plain {
        return None;
    }
    constant_of(op.fields.sources[0]?)
}

/// The compares of `program` of a single VGPR with a constant, integer
/// equality or inequality, that write a lane mask.
fn flags(program: &Program) -> Vec<Flag> {
    let mut found = Vec::new();
    for (block, held) in program.blocks.iter().enumerate() {
        for (place, op) in held.ops.iter().enumerate() {
            let name = op.machine.name();
            let equal = match name
                .trim_start_matches("v_cmpx_")
                .trim_start_matches("v_cmp_")
            {
                "eq_u32" | "eq_i32" => true,
                "ne_u32" | "ne_i32" => false,
                _ => continue,
            };
            if op.fields.modifiers.sdwa.is_some() {
                continue;
            }
            let [Some(first), Some(second)] = [op.fields.sources[0], op.fields.sources[1]] else {
                continue;
            };
            let (constant, vgpr) = match (constant_of(first), constant_of(second)) {
                (Some(constant), None) => (constant, second),
                (None, Some(constant)) => (constant, first),
                _ => continue,
            };
            let Field::Vector {
                register,
                dwords: 1,
            } = vgpr
            else {
                continue;
            };
            let Some(value) = op.read(Register::vector(u16::from(register))) else {
                continue;
            };
            let mask = if name.starts_with("v_cmpx") {
                written(op, Register::scalar(u16::from(EXEC)))
            } else {
                op.writes
                    .iter()
                    .find(|(register, _)| !register.is_vector() && *register != Register::SCC)
                    .map(|&(_, value)| value)
            };
            if let Some(mask) = mask {
                found.push(Flag {
                    block,
                    place,
                    value,
                    constant,
                    equal,
                    mask,
                });
            }
        }
    }
    found
}

/// The VGPR values whose lanes holding a constant decide those of the
/// values `flags` compare: those values, and over and over the arguments of
/// a join making one and the value of its register a write making one
/// reads, the only values [`Lanes::constant_lanes`] takes in.
fn feeding(program: &Program, flags: &[Flag]) -> FastSet<Value> {
    let mut from: FastMap<Value, Vec<Value>> = FastMap::default();
    for held in &program.blocks {
        for phi in held.phis.iter().filter(|phi| phi.register.is_vector()) {
            from.insert(phi.value, phi.arguments.clone());
        }
        for op in &held.ops {
            for &(register, value) in op
                .writes
                .iter()
                .filter(|(register, _)| register.is_vector())
            {
                from.insert(value, op.read(register).into_iter().collect());
            }
        }
    }
    let mut feeding = FastSet::default();
    let mut waiting: Vec<Value> = flags.iter().map(|flag| flag.value).collect();
    while let Some(value) = waiting.pop() {
        if feeding.insert(value) {
            waiting.extend(from.get(&value).into_iter().flatten().copied());
        }
    }
    feeding
}

/// The atoms, in `store`, of the lane bits of the compares of the per-lane
/// resource loops `prepared`'s trace proved.
fn proven_atoms(prepared: &Prepared, store: &mut Store) -> Vec<Node> {
    let mut proven = Vec::new();
    for &site in &prepared.trace.waterfall.compares {
        let Some(op) = prepared
            .program
            .blocks
            .get(site.block)
            .and_then(|block| block.ops.get(site.op))
        else {
            continue;
        };
        let mask = if op.machine.name().starts_with("v_cmpx") {
            written(op, Register::scalar(u16::from(EXEC)))
        } else {
            op.writes
                .iter()
                .find(|(register, _)| !register.is_vector() && *register != Register::SCC)
                .map(|&(_, value)| value)
        };
        if let Some(atom) = mask.and_then(|value| store.existing(Atom::Lane(value))) {
            proven.push(atom);
        }
    }
    proven
}

/// The lane form's conditions taken with the decided atoms: those decided
/// constant set at once, then each decided by a condition composed in.
struct Lowering {
    /// The variables of the atoms decided as constants, with their values.
    fixed: FastMap<u32, bool>,
    /// The atoms decided by conditions, in order, with those conditions.
    joined: Vec<(Node, Node)>,
    /// The results of setting the constants so far.
    memo: FastMap<Node, Node>,
}

impl Lowering {
    /// The lowering of the decided atoms `decided`, of `store`: those it
    /// decides as constants come first.
    fn of(decided: &[(Node, Node)], store: &Store) -> Self {
        Self {
            fixed: decided
                .iter()
                .filter(|(atom, by)| !atom.is_constant() && by.is_constant())
                .map(|&(atom, by)| (store.variable(atom), by == Node::TRUE))
                .collect(),
            joined: decided
                .iter()
                .copied()
                .filter(|(_, by)| !by.is_constant())
                .collect(),
            memo: FastMap::default(),
        }
    }

    /// `node` with the decided atoms taken in.
    fn lower(&mut self, store: &mut Store, node: Node) -> Node {
        let node = store.restrict_all(node, &self.fixed, &mut self.memo);
        self.joined
            .iter()
            .fold(node, |node, &(atom, by)| store.compose(node, atom, by))
    }
}

/// `store` kept to what the conditions `guards`, `reach`, `when`, the
/// joins' atoms and conditions and the nodes `kept` reach, each condition
/// renamed as its node was; what became of each node.
fn compacted(
    store: &mut Store,
    guards: &mut [Vec<Option<Node>>],
    reach: &mut [Node],
    when: &mut [Option<Node>],
    (joins, kept): (&mut [Vec<Join>], &[Node]),
) -> Renamed {
    let roots: Vec<Node> = guards
        .iter()
        .flatten()
        .flatten()
        .chain(reach.iter())
        .chain(when.iter().flatten())
        .copied()
        .chain(
            joins
                .iter()
                .flatten()
                .flat_map(|(atom, brought)| std::iter::once(*atom).chain(brought.iter().copied())),
        )
        .chain(kept.iter().copied())
        .collect();
    let renamed = store.compact(roots);
    for node in guards
        .iter_mut()
        .flatten()
        .flatten()
        .chain(reach.iter_mut())
        .chain(when.iter_mut().flatten())
    {
        *node = renamed.of(*node);
    }
    for (atom, brought) in joins.iter_mut().flatten() {
        *atom = renamed.of(*atom);
        for node in brought {
            *node = renamed.of(*node);
        }
    }
    renamed
}

/// The atoms of `store` whose value the checks know, each with what it is:
/// the compares of the per-lane resource loops `prepared`'s trace proved
/// and of the `served` loops, true in every lane, and the joins at each
/// served loop's head, which then hold what the edge from before brings,
/// as nothing comes round again.
fn decided(prepared: &Prepared, served: &[Served], store: &mut Store) -> Vec<(Node, Node)> {
    let mut decided: Vec<(Node, Node)> = proven_atoms(prepared, store)
        .into_iter()
        .map(|atom| (atom, Node::TRUE))
        .collect();
    for &mask in served.iter().flat_map(|served| &served.compares) {
        if let Some(atom) = store.existing(Atom::Lane(mask)) {
            decided.push((atom, Node::TRUE));
        }
    }
    for served in served {
        let Some(&entry) = prepared
            .lanes
            .joins
            .get(&served.joins[0])
            .and_then(|brought| brought.get(served.entry))
        else {
            continue;
        };
        let entry = decided
            .iter()
            .fold(entry, |node, &(atom, by)| store.compose(node, atom, by));
        for id in served.joins {
            if let Some(atom) = store.existing(Atom::Join(id)) {
                decided.push((atom, entry));
            }
        }
    }
    decided
}

/// A loop of the console compiler's that serves one descriptor a pass and
/// keeps the lanes still to serve in an SGPR set before it, a pair in a
/// wave of 64 lanes, named as masks are by its low dword: one block,
/// closing in `s_andn2_wrexec` of that SGPR into itself and
/// `s_cbranch_execnz` back to itself, its EXEC narrowed only by
/// equality compares of first-lane reads with the VGPRs they read. Each
/// lane entering it runs it once, in the pass of its own descriptor, as in
/// the loops the trace proves; the SGPR joined at its head is EXEC joined
/// there.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Served {
    /// The lane masks its compares write.
    compares: Vec<Value>,
    /// Its first-lane reads.
    reads: Vec<Value>,
    /// The joins of EXEC and of the SGPR at its head.
    joins: [Value; 2],
    /// The place, among its predecessors, of the edge from before it.
    entry: usize,
}

/// The loops of `program` of [`Served`]'s form, by block in reverse
/// postorder `order`.
fn served(program: &Program, order: &[usize]) -> Vec<Served> {
    order
        .iter()
        .filter_map(|&block| served_at(program, block))
        .collect()
}

/// Block `block` of `program` as a loop of [`Served`]'s form, if it is one.
fn served_at(program: &Program, block: usize) -> Option<Served> {
    let exec = Register::scalar(u16::from(EXEC));
    let (wrexec_name, copy_name) = if program.wave64 {
        ("s_andn2_wrexec_b64", "s_mov_b64")
    } else {
        ("s_andn2_wrexec_b32", "s_mov_b32")
    };
    let held = &program.blocks[block];
    let Exit::Branch { taken, not_taken } = held.exit else {
        return None;
    };
    let [ops @ .., wrexec, closing] = held.ops.as_slice() else {
        return None;
    };
    if taken != block
        || not_taken == block
        || held.predecessors.len() != 2
        || closing.machine.name() != "s_cbranch_execnz"
        || wrexec.machine.name() != wrexec_name
    {
        return None;
    }
    let (Some(Field::Scalar { code, .. }), Some(Field::Scalar { code: source, .. })) =
        (wrexec.fields.destination, wrexec.fields.sources[0])
    else {
        return None;
    };
    if code != source || code == EXEC {
        return None;
    }
    let carried = Register::scalar(u16::from(code));
    let left = written(wrexec, carried)?;
    let narrowed = written(wrexec, exec)?;
    let entry = held.predecessors.iter().position(|&from| from != block)?;
    let back = 1 - entry;
    let exec_join = held.phis.iter().find(|phi| phi.register == exec)?;
    let carried_join = held.phis.iter().find(|phi| phi.register == carried)?;
    if exec_join.arguments.get(back) != Some(&narrowed)
        || carried_join.arguments.get(back) != Some(&left)
    {
        return None;
    }
    let copied = *carried_join.arguments.get(entry)?;
    let copy = program
        .blocks
        .iter()
        .flat_map(|block| block.ops.iter())
        .find(|op| op.writes.iter().any(|&(_, value)| value == copied))?;
    if copy.machine.name() != copy_name
        || copy.read(exec) != exec_join.arguments.get(entry).copied()
    {
        return None;
    }
    let (compares, reads) = narrowing(ops, exec, carried)?;
    Some(Served {
        compares,
        reads,
        joins: [exec_join.value, carried_join.value],
        entry,
    })
}

/// The lane masks and first-lane reads of `ops`, a [`Served`] loop's
/// instructions before its close, where EXEC is written only by equality
/// compares of a first-lane read with the VGPR it read and `carried` not
/// at all.
fn narrowing(ops: &[Op], exec: Register, carried: Register) -> Option<(Vec<Value>, Vec<Value>)> {
    let mut read_from: FastMap<Value, Value> = FastMap::default();
    let (mut compares, mut reads) = (Vec::new(), Vec::new());
    for op in ops {
        let name = op.machine.name();
        if op.writes.iter().any(|&(register, _)| register == carried) {
            return None;
        }
        if name == "v_readfirstlane_b32" {
            let (Some(Field::Vector { register, .. }), Some(&(_, value))) =
                (op.fields.sources[0], op.writes.first())
            else {
                return None;
            };
            read_from.insert(value, op.read(Register::vector(u16::from(register)))?);
            continue;
        }
        let Some(mask) = written(op, exec) else {
            continue;
        };
        if !matches!(name, "v_cmpx_eq_u32" | "v_cmpx_eq_i32") || op.fields.has_modifiers() {
            return None;
        }
        let (Some(Field::Scalar { code, .. }), Some(Field::Vector { register, .. })) =
            (op.fields.sources[0], op.fields.sources[1])
        else {
            return None;
        };
        let first = op.read(Register::scalar(u16::from(code)))?;
        let lane = op.read(Register::vector(u16::from(register)))?;
        if read_from.get(&first) != Some(&lane) {
            return None;
        }
        compares.push(mask);
        reads.push(first);
    }
    (!compares.is_empty()).then_some((compares, reads))
}

/// Per block, by `index`, its place in reverse postorder: the headers of
/// the `loops` holding it, sorted.
fn loops_within(loops: &FastMap<usize, Vec<bool>>, index: &[usize]) -> Vec<Vec<usize>> {
    index
        .iter()
        .map(|&place| {
            let mut headers: Vec<usize> = loops
                .iter()
                .filter(|(_, set)| place != usize::MAX && set.get(place).copied().unwrap_or(false))
                .map(|(&header, _)| header)
                .collect();
            headers.sort_unstable();
            headers
        })
        .collect()
}

/// The natural loops of `program`: each back edge's header with the blocks
/// reaching the edge's source without passing the header, by place in the
/// reverse postorder `order` with places `index`.
fn natural_loops(program: &Program, order: &[usize], index: &[usize]) -> FastMap<usize, Vec<bool>> {
    let mut loops: FastMap<usize, Vec<bool>> = FastMap::default();
    for &from in order {
        for header in program.blocks[from].exit.successors() {
            if index[header] > index[from] {
                continue;
            }
            let set = loops
                .entry(header)
                .or_insert_with(|| vec![false; order.len()]);
            set[index[header]] = true;
            let mut waiting = vec![from];
            while let Some(block) = waiting.pop() {
                let place = index[block];
                if place == usize::MAX || std::mem::replace(&mut set[place], true) {
                    continue;
                }
                waiting.extend(program.blocks[block].predecessors.iter().copied());
            }
        }
    }
    loops
}

/// Whether `op` reads other lanes' registers: a lane read, a first-lane
/// read other than one of `own`, which give each lane its own value, DPP,
/// a permute.
pub(super) fn other_lanes(op: &Op, own: &FastSet<Value>) -> bool {
    let name = op.machine.name();
    if is_vector_alu(op) {
        return op.fields.modifiers.dpp.is_some()
            || name.starts_with("v_readlane")
            || name.starts_with("v_permlane")
            || name.starts_with("v_readfirstlane")
                && !op.writes.iter().any(|(_, value)| own.contains(value));
    }
    op.machine.encoding == Encoding::Ds
        && matches!(
            name,
            "ds_swizzle_b32" | "ds_permute_b32" | "ds_bpermute_b32"
        )
}
