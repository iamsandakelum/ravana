//! Forms of a program the emitter tries when the program as built needs
//! waves of 64 on a host of 32: without the branches that leave when no
//! lane is left, and without the skips of regions no lane runs. A console
//! wave run as two host waves needs a body every lane walks, for the
//! barriers of its exchanges and LDS accesses. Lanes that would have left
//! walk on with EXEC clear, which masks every vector effect as on the
//! console, and scalar code has no effects. Each form is rebuilt from the
//! program's blocks: blocks no longer reached dropped, phis cleared, edges
//! relinked, loops split again and every value renamed from scratch. Every
//! decision is taken on the input program, so skips are judged
//! independently of one another. A marked form keeps each branch it leaves
//! out as a mark ([`super::marks`]), puts back those that must stay
//! branches, and leaves out a skip whose loops a wave with no lane left
//! would go round, as such a wave leaves them by their ways.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::hash::{Hash, Hasher};

use super::FrontError;
use super::graph::reverse_postorder;
use super::ir::{Block, Exit, Op, Program, Value};
use super::marks::unfit;
use crate::isa::Encoding;
use crate::isa::effects::Register;
use crate::isa::fields::EXEC;

/// Steps the stall simulation takes before it answers that nothing
/// stalls.
const STALL_STEPS: usize = 20_000;

/// The scalar register codes end here; SCC and the VGPRs follow.
const SCALARS: usize = 256;

/// The program without its early-outs: each `s_cbranch_execz` whose taken
/// block ends the program running only program control is dropped, its
/// block jumping to the not-taken one. None when there is no such branch
/// or the flow cannot be made reducible again.
pub fn without_early_outs(program: &Program) -> Option<Program> {
    early_outs_dropped(program, false)
}

/// The program without its early-outs as [`without_early_outs`] makes it,
/// each branch left out kept as a mark and those that must stay branches
/// put back; none when none is left out.
pub fn without_early_outs_marked(program: &Program) -> Option<Program> {
    early_outs_dropped(program, true)
}

/// The program without its early-outs, each kept as a mark where `marked`;
/// none when there is none or the flow cannot be made reducible again.
fn early_outs_dropped(program: &Program, marked: bool) -> Option<Program> {
    let dropped: Vec<usize> = (0..program.blocks.len())
        .filter(|&block| early_out(program, block))
        .collect();
    stripped(program, dropped, marked)
}

/// The program without skips: each `s_cbranch_execz` jumping over a region
/// that rejoins at its taken block is dropped when nothing after the join
/// could tell that the region ran with no lane left and no loop in the
/// region would then go round for ever; early-outs are dropped too. `deep`
/// compares values through copies and passes over joins nothing reads.
/// Returns the form, none when nothing changes or the flow cannot be made
/// reducible again, and the offsets of the skips kept because a loop
/// behind them would not end, each the lower of its two targets'.
pub fn without_skips(program: &Program, deep: bool) -> (Option<Program>, Vec<u32>) {
    skips_dropped(program, deep, false)
}

/// The program without skips as [`without_skips`] makes it, each branch
/// left out kept as a mark and those that must stay branches put back: a
/// skip whose region a wave with no lane left would go round is left out
/// too, as such a wave leaves its loops by their ways. None when nothing
/// changes.
pub fn without_skips_marked(program: &Program, deep: bool) -> Option<Program> {
    skips_dropped(program, deep, true).0
}

/// The program without skips, each kept as a mark where `marked`, and the
/// offsets of the skips kept for loops that would not end, which only an
/// unmarked form keeps.
fn skips_dropped(program: &Program, deep: bool, marked: bool) -> (Option<Program>, Vec<u32>) {
    let live = live_values(program);
    let copies = copies(program);
    let mut simulation = None;
    let mut dropped = Vec::new();
    let mut stalled = Vec::new();
    for block in 0..program.blocks.len() {
        if early_out(program, block) {
            dropped.push(block);
            continue;
        }
        let Some((taken, not_taken, region)) = skipped(program, block) else {
            continue;
        };
        if !joins_unchanged(program, block, taken, &region, deep, &live, &copies) {
            continue;
        }
        if !marked
            && cyclic(program, &region)
            && simulation
                .get_or_insert_with(|| Simulation::new(program))
                .stalls(block, taken, not_taken, &region)
        {
            stalled.push(
                program.blocks[taken]
                    .offset
                    .min(program.blocks[not_taken].offset),
            );
            continue;
        }
        dropped.push(block);
    }
    (stripped(program, dropped, marked), stalled)
}

/// `program` rebuilt with the branches closing `dropped` left out; where
/// `marked`, each kept as a mark and those [`unfit`] names put back, until
/// none is. None when none is left out or the flow cannot be made
/// reducible again.
fn stripped(program: &Program, mut dropped: Vec<usize>, marked: bool) -> Option<Program> {
    loop {
        if dropped.is_empty() {
            return None;
        }
        let form = rebuild(program, &dropped, marked).ok()?;
        if !marked {
            return Some(form);
        }
        let bad = unfit(&form);
        if bad.is_empty() {
            return Some(form);
        }
        let before = dropped.len();
        dropped.retain(|&block| {
            program.blocks[block]
                .ops
                .last()
                .is_none_or(|op| !bad.contains(&op.machine.offset))
        });
        if dropped.len() == before {
            return None;
        }
    }
}

/// Whether `block` closes with an `s_cbranch_execz` whose taken block ends
/// the program running only program control.
fn early_out(program: &Program, block: usize) -> bool {
    let Some(closing) = program.blocks.get(block) else {
        return false;
    };
    let Exit::Branch { taken, .. } = closing.exit else {
        return false;
    };
    closes_with(closing, "s_cbranch_execz")
        && program.blocks.get(taken).is_some_and(|target| {
            target.exit == Exit::End
                && target
                    .ops
                    .iter()
                    .all(|op| op.machine.encoding == Encoding::Sopp)
        })
}

/// Whether `block`'s last instruction is `name`.
fn closes_with(block: &Block, name: &str) -> bool {
    block.ops.last().is_some_and(|op| op.machine.name() == name)
}

/// What the `s_cbranch_execz` closing `block` skips: its taken and not
/// taken blocks, and the region of blocks reached from the not-taken one
/// without passing the taken one. None when the block closes otherwise,
/// when the region reaches the block again or a block that ends or jumps
/// indirectly, or when it can be entered from elsewhere.
fn skipped(program: &Program, block: usize) -> Option<(usize, usize, BTreeSet<usize>)> {
    let closing = program.blocks.get(block)?;
    let Exit::Branch { taken, not_taken } = closing.exit else {
        return None;
    };
    if !closes_with(closing, "s_cbranch_execz") {
        return None;
    }
    let mut region = BTreeSet::new();
    let mut waiting = vec![not_taken];
    while let Some(at) = waiting.pop() {
        if at == taken || !region.insert(at) {
            continue;
        }
        let exit = program.blocks.get(at)?.exit;
        if at == block || matches!(exit, Exit::End | Exit::Indirect) {
            return None;
        }
        waiting.extend(exit.successors());
    }
    let closed = region.iter().all(|&at| {
        program.blocks[at]
            .predecessors
            .iter()
            .all(|from| *from == block || region.contains(from))
    });
    closed.then_some((taken, not_taken, region))
}

/// Whether the join `taken` cannot tell that the region the branch closing
/// `block` skips ran: every scalar and SCC phi but EXEC's takes from the
/// region only values it also takes from `block`. In `deep` mode values
/// are compared through copies and phis nothing needs are passed over;
/// otherwise the join may be entered only from `block` and the region.
fn joins_unchanged(
    program: &Program,
    block: usize,
    taken: usize,
    region: &BTreeSet<usize>,
    deep: bool,
    live: &[bool],
    copies: &HashMap<Value, Value>,
) -> bool {
    let join = &program.blocks[taken];
    if !deep
        && join
            .predecessors
            .iter()
            .any(|from| *from != block && !region.contains(from))
    {
        return false;
    }
    let seen = |value: Value| if deep { root(copies, value) } else { value };
    join.phis.iter().all(|phi| {
        let needed = live.get(phi.value.0 as usize).copied().unwrap_or(false);
        if phi.register.index() > Register::SCC.index()
            || is_exec(phi.register)
            || (deep && !needed)
        {
            return true;
        }
        let edges = || join.predecessors.iter().zip(&phi.arguments);
        let from_block: Vec<Value> = edges()
            .filter(|(from, _)| **from == block)
            .map(|(_, value)| seen(*value))
            .collect();
        edges()
            .filter(|(from, _)| region.contains(from))
            .all(|(_, value)| from_block.contains(&seen(*value)))
    })
}

/// Where a value is defined.
#[derive(Debug, Clone, Copy)]
enum Definition {
    /// On entry.
    Input,
    /// By a phi: its block and place.
    Phi(usize, usize),
    /// By an instruction: its block and place.
    Op(usize, usize),
}

/// Which values something needs, by value: those an instruction that is
/// not idle reads, and the arguments of phis something needs. Idle is a
/// scalar ALU instruction, other than one changing the flow, a relative
/// move or a subvector loop, none of whose writes is needed.
fn live_values(program: &Program) -> Vec<bool> {
    let count = program.values as usize;
    let mut definitions = vec![Definition::Input; count];
    for (index, block) in program.blocks.iter().enumerate() {
        for (place, phi) in block.phis.iter().enumerate() {
            if let Some(slot) = definitions.get_mut(phi.value.0 as usize) {
                *slot = Definition::Phi(index, place);
            }
        }
        for (place, op) in block.ops.iter().enumerate() {
            for (_, value) in &op.writes {
                if let Some(slot) = definitions.get_mut(value.0 as usize) {
                    *slot = Definition::Op(index, place);
                }
            }
        }
    }
    let mut live = vec![false; count];
    let mut waiting = Vec::new();
    for op in program.blocks.iter().flat_map(|block| &block.ops) {
        if !may_idle(op) {
            for (_, value) in &op.reads {
                need(&mut live, &mut waiting, *value);
            }
        }
    }
    let mut ran = HashSet::new();
    while let Some(value) = waiting.pop() {
        match definitions.get(value.0 as usize) {
            Some(&Definition::Phi(block, place)) => {
                for argument in &program.blocks[block].phis[place].arguments {
                    need(&mut live, &mut waiting, *argument);
                }
            }
            Some(&Definition::Op(block, place)) if ran.insert((block, place)) => {
                for (_, read) in &program.blocks[block].ops[place].reads {
                    need(&mut live, &mut waiting, *read);
                }
            }
            _ => {}
        }
    }
    live
}

/// Marks `value` needed, and queues it when it was not.
fn need(live: &mut [bool], waiting: &mut Vec<Value>, value: Value) {
    if let Some(slot) = live.get_mut(value.0 as usize)
        && !*slot
    {
        *slot = true;
        waiting.push(value);
    }
}

/// Whether `op` is idle when none of its writes is needed: a scalar ALU
/// instruction other than one changing the flow, a relative move or a
/// subvector loop.
fn may_idle(op: &Op) -> bool {
    let name = op.machine.name();
    matches!(
        op.machine.encoding,
        Encoding::Sop1 | Encoding::Sop2 | Encoding::Sopc | Encoding::Sopk
    ) && !["setpc", "swappc", "call", "rfe"]
        .iter()
        .any(|part| name.contains(part))
        && !name.starts_with("s_movrel")
        && !name.starts_with("s_subvector")
}

/// Each value an `s_mov_b32` or `s_mov_b64` between scalar registers
/// writes, with the value it copies.
fn copies(program: &Program) -> HashMap<Value, Value> {
    program
        .blocks
        .iter()
        .flat_map(|block| &block.ops)
        .filter_map(scalar_copy)
        .flatten()
        .collect()
}

/// The dwords `op` writes paired with those it copies, when it is an
/// `s_mov_b32` or `s_mov_b64` reading and writing only scalar registers,
/// as many of each.
pub(crate) fn scalar_copy(op: &Op) -> Option<impl Iterator<Item = (Value, Value)> + '_> {
    let scalar = |list: &[(Register, Value)]| {
        !list.is_empty() && list.iter().all(|(register, _)| register.index() < SCALARS)
    };
    (matches!(op.machine.name(), "s_mov_b32" | "s_mov_b64")
        && op.reads.len() == op.writes.len()
        && scalar(&op.reads)
        && scalar(&op.writes))
    .then(|| {
        op.writes
            .iter()
            .zip(&op.reads)
            .map(|((_, written), (_, read))| (*written, *read))
    })
}

/// The value `value` copies through every copy.
fn root(copies: &HashMap<Value, Value>, value: Value) -> Value {
    let mut at = value;
    for _ in 0..=copies.len() {
        match copies.get(&at) {
            Some(&from) => at = from,
            None => break,
        }
    }
    at
}

/// Whether `register` is a dword of EXEC.
fn is_exec(register: Register) -> bool {
    let exec = usize::from(EXEC);
    (exec..=exec + 1).contains(&register.index())
}

/// What the simulation knows of values at a point: the values known to be
/// an empty mask and the SCC values whose bit is known, each kept in order,
/// with the sum of their entries' hashes kept as they change.
#[derive(Debug, Clone, Default)]
struct Facts {
    /// Values known to be an empty mask, in order.
    empty: Vec<Value>,
    /// SCC values whose bit is known, in order of value.
    scc: Vec<(Value, bool)>,
    /// The sum of the hashes of the entries.
    sum: u64,
}

impl PartialEq for Facts {
    fn eq(&self, other: &Self) -> bool {
        self.sum == other.sum && self.empty == other.empty && self.scc == other.scc
    }
}

impl Eq for Facts {}

impl Hash for Facts {
    fn hash<H: Hasher>(&self, state: &mut H) {
        state.write_u64(self.sum);
    }
}

impl Facts {
    /// Facts knowing only that the values `empty` are empty masks.
    fn of_empty(empty: impl IntoIterator<Item = Value>) -> Self {
        let mut facts = Self::default();
        for value in empty {
            facts.set(value, true, None);
        }
        facts
    }

    /// Whether `value` is known to be an empty mask.
    fn is_empty(&self, value: Value) -> bool {
        self.empty.binary_search(&value).is_ok()
    }

    /// The bit of the SCC value `value`, if known.
    fn bit(&self, value: Value) -> Option<bool> {
        self.scc
            .binary_search_by_key(&value, |&(known, _)| known)
            .ok()
            .map(|at| self.scc[at].1)
    }

    /// Records whether `value` is known empty and its SCC bit if known.
    fn set(&mut self, value: Value, empty: bool, scc: Option<bool>) {
        match (self.empty.binary_search(&value), empty) {
            (Err(at), true) => {
                self.empty.insert(at, value);
                self.sum = self.sum.wrapping_add(spread(value, 0));
            }
            (Ok(at), false) => {
                self.empty.remove(at);
                self.sum = self.sum.wrapping_sub(spread(value, 0));
            }
            _ => {}
        }
        let found = self.scc.binary_search_by_key(&value, |&(known, _)| known);
        if let Ok(at) = found {
            let (_, old) = self.scc.remove(at);
            self.sum = self.sum.wrapping_sub(spread(value, 1 + u64::from(old)));
        }
        if let Some(bit) = scc {
            let (Ok(at) | Err(at)) = found;
            self.scc.insert(at, (value, bit));
            self.sum = self.sum.wrapping_add(spread(value, 1 + u64::from(bit)));
        }
    }
}

/// A well-spread hash of an entry of facts: `value` with `kind` 0 for an
/// empty mask, 1 and 2 for an SCC bit of 0 and 1.
fn spread(value: Value, kind: u64) -> u64 {
    let mut x = ((u64::from(value.0) << 2) | kind).wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

/// A point of the simulation: a block, the block it was entered from, and
/// the number of what was known on entering.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct State {
    /// The block.
    block: usize,
    /// The block it was entered from.
    from: usize,
    /// The number of what was known on entering.
    facts: usize,
}

/// Where a block of the simulation goes on.
#[derive(Debug, Clone, Copy)]
enum Onward {
    /// To this block.
    To(usize),
    /// To either block: the branch is not decided.
    Either(usize, usize),
    /// Nowhere: the program ends or jumps indirectly.
    Nowhere,
}

/// The stall simulation of one program. A value can only become known when
/// an instruction reads it as EXEC, a `saveexec` or `v_cmpx` writes it, or
/// it is a copy or phi of a value that can; each block keeps only the
/// phis and instructions writing such a value, the others leaving what is
/// known as it was. Each set of facts met is numbered, so states compare
/// by number.
struct Simulation<'a> {
    /// The program.
    program: &'a Program,
    /// For each block, the places of the phis whose value can be known.
    phis: Vec<Vec<usize>>,
    /// For each block, the places of the instructions that can make a value
    /// known or forget it.
    ops: Vec<Vec<usize>>,
    /// Each set of facts met, by number.
    facts: Vec<Facts>,
    /// The number of each set of facts met.
    numbers: HashMap<Facts, usize>,
}

impl<'a> Simulation<'a> {
    /// The simulation of `program`, with the phis and instructions of each
    /// block that can change what is known.
    fn new(program: &'a Program) -> Self {
        let mut knowable = vec![false; program.values as usize];
        let mut waiting = Vec::new();
        let mut follows: HashMap<Value, Vec<Value>> = HashMap::new();
        for op in program.blocks.iter().flat_map(|block| &block.ops) {
            for value in exec_reads(op) {
                need(&mut knowable, &mut waiting, value);
            }
            if let Some(pairs) = scalar_copy(op) {
                for (written, read) in pairs {
                    follows.entry(read).or_default().push(written);
                }
            } else if masks(op) {
                for (_, value) in &op.writes {
                    need(&mut knowable, &mut waiting, *value);
                }
            }
        }
        for phi in program.blocks.iter().flat_map(|block| &block.phis) {
            for argument in &phi.arguments {
                follows.entry(*argument).or_default().push(phi.value);
            }
        }
        while let Some(value) = waiting.pop() {
            for &next in follows.get(&value).into_iter().flatten() {
                need(&mut knowable, &mut waiting, next);
            }
        }
        let known = |value: &Value| knowable.get(value.0 as usize).copied().unwrap_or(false);
        let phis = program
            .blocks
            .iter()
            .map(|block| {
                (0..block.phis.len())
                    .filter(|&place| known(&block.phis[place].value))
                    .collect()
            })
            .collect();
        let ops = program
            .blocks
            .iter()
            .map(|block| {
                (0..block.ops.len())
                    .filter(|&place| {
                        let op = &block.ops[place];
                        masks(op) || op.writes.iter().any(|(_, value)| known(value))
                    })
                    .collect()
            })
            .collect();
        Self {
            program,
            phis,
            ops,
            facts: Vec::new(),
            numbers: HashMap::new(),
        }
    }

    /// Whether the region the branch closing `block` skips, run as the
    /// console would have run it had the branch not skipped it, with no
    /// lane left, holds a loop that never ends: a chain of decided steps
    /// coming back to a state it was in. Steps leave the region and the
    /// join `taken` alone; past [`STALL_STEPS`] steps, nothing stalls.
    fn stalls(
        &mut self,
        block: usize,
        taken: usize,
        not_taken: usize,
        region: &BTreeSet<usize>,
    ) -> bool {
        let program = self.program;
        let Some(branch) = program
            .blocks
            .get(block)
            .and_then(|closing| closing.ops.last())
        else {
            return false;
        };
        let first = Facts::of_empty(exec_reads(branch));
        if first.empty.is_empty() || !region.contains(&not_taken) {
            return false;
        }
        let follow = |to: usize| to != taken && region.contains(&to);
        let mut steps = STALL_STEPS;
        let mut seen: HashMap<State, usize> = HashMap::new();
        let mut walks = 0;
        let mut work = vec![State {
            block: not_taken,
            from: block,
            facts: self.number(first),
        }];
        while let Some(start) = work.pop() {
            if seen.contains_key(&start) {
                continue;
            }
            walks += 1;
            let mut state = start;
            loop {
                if steps == 0 {
                    return false;
                }
                steps -= 1;
                seen.insert(state, walks);
                let (facts, onward) = self.run(state);
                match onward {
                    Onward::To(to) if follow(to) => {
                        let next = State {
                            block: to,
                            from: state.block,
                            facts,
                        };
                        match seen.get(&next) {
                            Some(&walk) if walk == walks => return true,
                            Some(_) => break,
                            None => state = next,
                        }
                    }
                    Onward::Either(first, second) => {
                        for to in [first, second] {
                            if follow(to) {
                                work.push(State {
                                    block: to,
                                    from: state.block,
                                    facts,
                                });
                            }
                        }
                        break;
                    }
                    Onward::To(_) | Onward::Nowhere => break,
                }
            }
        }
        false
    }

    /// Runs the block of `state`: its phis take the arguments of the edge
    /// it was entered by, then each instruction makes known what it can of
    /// its writes. Returns the number of what is known at the block's end
    /// and where it goes.
    fn run(&mut self, state: State) -> (usize, Onward) {
        let program = self.program;
        let Some(block) = program.blocks.get(state.block) else {
            return (state.facts, Onward::Nowhere);
        };
        let number = match self.changed(block, state) {
            Some(facts) => self.number(facts),
            None => state.facts,
        };
        let onward = match block.exit {
            Exit::Jump(to) => Onward::To(to),
            Exit::Branch { taken, not_taken } => {
                decide(block, &self.facts[number], taken, not_taken)
            }
            Exit::End | Exit::Indirect => Onward::Nowhere,
        };
        (number, onward)
    }

    /// What is known after the phis and instructions of `block`, entered
    /// as `state` says; none when that is what was known on entering.
    fn changed(&self, block: &Block, state: State) -> Option<Facts> {
        let phis = &self.phis[state.block];
        let ops = &self.ops[state.block];
        if phis.is_empty() && ops.is_empty() {
            return None;
        }
        let before = &self.facts[state.facts];
        let mut facts = before.clone();
        let edge = block
            .predecessors
            .iter()
            .position(|from| *from == state.from);
        let entering: Vec<(Value, bool, Option<bool>)> = phis
            .iter()
            .map(|&place| {
                let phi = &block.phis[place];
                match edge.and_then(|edge| phi.arguments.get(edge)) {
                    Some(&argument) => (phi.value, facts.is_empty(argument), facts.bit(argument)),
                    None => (phi.value, false, None),
                }
            })
            .collect();
        for (value, empty, scc) in entering {
            facts.set(value, empty, scc);
        }
        for &place in ops {
            apply(&block.ops[place], &mut facts);
        }
        (facts != *before).then_some(facts)
    }

    /// The number of `facts`, numbering them when first met.
    fn number(&mut self, facts: Facts) -> usize {
        if let Some(&number) = self.numbers.get(&facts) {
            return number;
        }
        let number = self.facts.len();
        self.facts.push(facts.clone());
        self.numbers.insert(facts, number);
        number
    }
}

/// Whether the edges between the blocks of `region` close a cycle: without
/// one, no chain of steps can come back to a state.
fn cyclic(program: &Program, region: &BTreeSet<usize>) -> bool {
    let mut done = HashSet::new();
    let mut open = HashSet::new();
    for &start in region {
        if done.contains(&start) {
            continue;
        }
        open.insert(start);
        let mut stack = vec![(start, program.blocks[start].exit.successors())];
        while let Some((at, successors)) = stack.last_mut() {
            let at = *at;
            let next = successors.find(|to| region.contains(to) && !done.contains(to));
            match next {
                Some(to) if open.contains(&to) => return true,
                Some(to) => {
                    open.insert(to);
                    stack.push((to, program.blocks[to].exit.successors()));
                }
                None => {
                    open.remove(&at);
                    done.insert(at);
                    stack.pop();
                }
            }
        }
    }
    false
}

/// Whether `op` is a `saveexec` or a `v_cmpx`, which write masks known
/// when no lane is left.
fn masks(op: &Op) -> bool {
    let name = op.machine.name();
    name.contains("saveexec") || name.starts_with("v_cmpx")
}

/// Makes known what `op` writes: a scalar copy's dwords are empty when
/// their sources are; with no lane left, a narrowing `saveexec` leaves EXEC
/// empty and SCC 0, any `saveexec` saves an empty EXEC, and a `v_cmpx`
/// writes nothing but empty masks; every other write is not known.
fn apply(op: &Op, facts: &mut Facts) {
    let name = op.machine.name();
    let none_left = none_left(op, facts);
    if let Some(pairs) = scalar_copy(op) {
        let known: Vec<(Value, bool)> = pairs
            .map(|(written, read)| (written, facts.is_empty(read)))
            .collect();
        for (value, empty) in known {
            facts.set(value, empty, None);
        }
    } else if none_left && name.contains("saveexec") {
        let narrowing = name.starts_with("s_and_saveexec") || name.starts_with("s_andn1_saveexec");
        for &(register, value) in &op.writes {
            if is_exec(register) {
                facts.set(value, narrowing, None);
            } else if register == Register::SCC {
                facts.set(value, false, narrowing.then_some(false));
            } else {
                facts.set(value, register.index() < SCALARS, None);
            }
        }
    } else if none_left && name.starts_with("v_cmpx") {
        for &(_, value) in &op.writes {
            facts.set(value, true, None);
        }
    } else {
        for &(_, value) in &op.writes {
            facts.set(value, false, None);
        }
    }
}

/// Where the branch closing `block` goes with what `facts` knows: decided
/// by `s_cbranch_execz` or `s_cbranch_execnz` with no lane left, or by
/// `s_cbranch_scc0` or `s_cbranch_scc1` on a known SCC; otherwise either
/// way.
fn decide(block: &Block, facts: &Facts, taken: usize, not_taken: usize) -> Onward {
    let Some(branch) = block.ops.last() else {
        return Onward::Either(taken, not_taken);
    };
    let none_left = none_left(branch, facts);
    let scc = branch
        .reads
        .iter()
        .find(|(register, _)| *register == Register::SCC)
        .and_then(|&(_, value)| facts.bit(value));
    let jumps = match branch.machine.name() {
        "s_cbranch_execz" if none_left => Some(true),
        "s_cbranch_execnz" if none_left => Some(false),
        "s_cbranch_scc0" => scc.map(|bit| !bit),
        "s_cbranch_scc1" => scc,
        _ => None,
    };
    match jumps {
        Some(true) => Onward::To(taken),
        Some(false) => Onward::To(not_taken),
        None => Onward::Either(taken, not_taken),
    }
}

/// Whether `op` runs with no lane left: it reads EXEC, and every EXEC
/// dword it reads is known empty.
fn none_left(op: &Op, facts: &Facts) -> bool {
    let mut reads = exec_reads(op).peekable();
    reads.peek().is_some() && reads.all(|value| facts.is_empty(value))
}

/// The values of EXEC `op` reads.
fn exec_reads(op: &Op) -> impl Iterator<Item = Value> + '_ {
    op.reads
        .iter()
        .filter(|(register, _)| is_exec(*register))
        .map(|(_, value)| *value)
}

/// `program` with the branches closing the blocks `dropped` left out, each
/// block jumping to its not-taken block, the branch kept as its last
/// instruction where `marked`, rebuilt: blocks no longer reached dropped,
/// phis cleared, edges relinked, loops split again and values renamed from
/// scratch.
///
/// # Errors
///
/// Returns the loop split's refusal when the flow cannot be made reducible.
fn rebuild(program: &Program, dropped: &[usize], marked: bool) -> Result<Program, FrontError> {
    let mut form = program.clone();
    for &index in dropped {
        if let Some(block) = form.blocks.get_mut(index)
            && let Exit::Branch { not_taken, .. } = block.exit
        {
            if !marked {
                block.ops.pop();
            }
            block.exit = Exit::Jump(not_taken);
        }
    }
    prune(&mut form);
    for block in &mut form.blocks {
        block.phis.clear();
    }
    super::loops::split(&mut form)?;
    super::ssa::rename(&mut form);
    Ok(form)
}

/// The program with each join of `edges`, given as (the block an edge
/// leaves, the join, the block the join's branch then goes to), copied for
/// that edge: the copy runs the join's instructions but its branch and
/// jumps on, and the edge enters the copy instead. Rebuilt as the other
/// forms are; none when there is no edge or the flow cannot be made
/// reducible again.
pub fn threaded(program: &Program, edges: &[(usize, usize, usize)]) -> Option<Program> {
    if edges.is_empty() {
        return None;
    }
    let mut form = program.clone();
    for &(from, join, to) in edges {
        let mut copy = form.blocks.get(join)?.clone();
        if matches!(copy.exit, Exit::Branch { .. }) {
            copy.ops.pop();
        }
        copy.exit = Exit::Jump(to);
        let made = form.blocks.len();
        form.blocks.push(copy);
        let leaving = form.blocks.get_mut(from)?;
        leaving.exit = leaving
            .exit
            .retargeted(|target| if target == join { made } else { target });
    }
    prune(&mut form);
    for block in &mut form.blocks {
        block.phis.clear();
    }
    super::loops::split(&mut form).ok()?;
    super::ssa::rename(&mut form);
    Some(form)
}

/// Drops the blocks the entry no longer reaches, keeping the others in
/// order, and relinks.
fn prune(program: &mut Program) {
    let (order, place) = reverse_postorder(program);
    if order.len() < program.blocks.len() {
        let mut renumbered = vec![usize::MAX; program.blocks.len()];
        let mut next = 0;
        for (slot, &at) in renumbered.iter_mut().zip(&place) {
            if at != usize::MAX {
                *slot = next;
                next += 1;
            }
        }
        let blocks = std::mem::take(&mut program.blocks);
        program.blocks = blocks
            .into_iter()
            .zip(&renumbered)
            .filter(|(_, index)| **index != usize::MAX)
            .map(|(mut block, _)| {
                block.exit = block
                    .exit
                    .retargeted(|to| renumbered.get(to).copied().unwrap_or(to));
                block
            })
            .collect();
    }
    program.link();
}
