//! Lane pairs: a module written for waves of 64 lanes rewritten so that
//! every thread carries two of those lanes, for a host whose waves have
//! 32. Host lane n holds console lanes n and n + 32 of one console wave,
//! so a host wave is a whole console wave and nothing crosses between host
//! waves: a ballot is the first lanes' with the second lanes' above it, a
//! reduction the two lanes' combined, a lane read the half holding the
//! lane. A group of several console waves counts its host waves in one
//! dword of the memory it shares.
//!
//! The module must be the program as the console runs it, every branch on
//! a lane mask taken by the whole console wave, so that a lane takes a
//! branch alone only around a guarded effect. A value every lane of the
//! wave computes alike is computed once: constants, what is made of such
//! values alone, and the wave's reductions, ballots and first-lane reads.
//! Every other value, and every effect, is computed once a lane. A branch
//! on a value of the lane must open a region of one way in and one join,
//! which runs twice in a row, under each lane's condition, the values it
//! joins joined once a lane. Memory the group shares is read and written
//! once a lane, the first lane's access before the second's, and a barrier
//! is met once, as the console's wave meets it. A wave operation or a
//! barrier inside such a region, memory the group shares read and written
//! or written twice there, a lane ending there, a loop a lane goes round
//! alone, a switch on a value of the lane and stack memory are refused,
//! each with its reason: a region runs its first lane's pass before its
//! second's, so one lane's write there would reach the other's reads, or
//! outlast its later writes, in an order the console's wave never has.
//! Updates of that memory alone are taken there, atomics but exchanges
//! whose old values nothing reads, which leave the same memory in either
//! lane's order and show neither lane the other's; so are writes alone,
//! each at a constant place of that memory no other write there takes,
//! which leave each place as one write alone does.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use super::live::Effect;
use super::module::{
    Atomic, Binary, Block, Instruction, Module, Op, Predicate, Terminator, Type, TypeDef, Value,
};
use super::op::Operation;

/// Why a program with a wave or thread operation the pairing does not know
/// is refused.
const UNKNOWN: &str = "lane pairs: a wave or thread operation the pairing does not know";

/// Why a program with a wave operation inside a branch a lane takes alone
/// is refused.
const IN_REGION: &str = "lane pairs: a wave operation inside a branch a lane takes alone";

/// Why a program a lane may leave inside a branch it takes alone is
/// refused.
const LEAVES: &str = "lane pairs: a lane leaving the program inside a branch it takes alone";

/// Why a program whose branch a lane takes alone opens a region entered
/// other than through it is refused.
const ENTERED: &str = "lane pairs: a branch a lane takes alone entered from elsewhere";

/// Why a program whose branch a lane takes alone joins other paths is
/// refused.
const JOINED: &str = "lane pairs: a branch a lane takes alone joining other paths";

/// Why a program with a loop a lane goes round alone is refused.
const LOOPS: &str = "lane pairs: a loop a lane goes round alone";

/// Why a program switching on a value of the lane is refused.
const SWITCHED: &str = "lane pairs: a switch on a value of the lane";

/// Why a program using memory the group shares, stack memory or a barrier
/// is refused.
const MEMORY: &str = "lane pairs: stack memory";

/// Why a program with a barrier inside a branch a lane takes alone is
/// refused.
const BARRIER_IN_REGION: &str = "lane pairs: a barrier inside a branch a lane takes alone";

/// Why a program reading and writing memory the group shares, or writing
/// it twice, inside a branch a lane takes alone is refused.
const SHARED_IN_REGION: &str = "lane pairs: memory the group shares read and written, or written twice, inside a branch a lane takes alone";

/// The address space of the memory a group shares.
const GROUP_SHARED: u32 = 3;

/// The code of [`Operation::Barrier`].
const BARRIER: u32 = Operation::Barrier as u32;

/// Why a program reading a ballot other than by its two low dwords is
/// refused.
const BALLOT_USE: &str = "lane pairs: a ballot read other than by its two low dwords";

/// Why a program with a wave reduction the pairing does not combine is
/// refused.
const REDUCTION: &str = "lane pairs: a wave reduction the pairing does not combine";

/// Why a pairing that broke the module is refused.
const MALFORMED: &str = "lane pairs: the paired module is not well formed";

/// The console lanes a thread's second lane is past its first, the lanes
/// of a host wave.
const SECOND: u32 = 32;

/// The lanes of a console wave, the step its host waves count by.
const WAVE: u32 = 64;

/// The code of [`Operation::WaveGetLaneIndex`].
const LANE_INDEX: u32 = Operation::WaveGetLaneIndex as u32;

/// The code of [`Operation::FlattenedThreadIdInGroup`].
const FLAT: u32 = Operation::FlattenedThreadIdInGroup as u32;

/// The code of [`Operation::WaveAnyTrue`].
const ANY: u32 = Operation::WaveAnyTrue as u32;

/// The code of [`Operation::WaveAllTrue`].
const ALL: u32 = Operation::WaveAllTrue as u32;

/// The code of [`Operation::WaveActiveBallot`].
const BALLOT: u32 = Operation::WaveActiveBallot as u32;

/// The code of [`Operation::WaveReadLaneAt`].
const READ_AT: u32 = Operation::WaveReadLaneAt as u32;

/// The code of [`Operation::WaveReadLaneFirst`].
const READ_FIRST: u32 = Operation::WaveReadLaneFirst as u32;

/// The code of [`Operation::WaveActiveOp`].
const ACTIVE: u32 = Operation::WaveActiveOp as u32;

/// The code of [`Operation::WaveActiveBit`].
const ACTIVE_BIT: u32 = Operation::WaveActiveBit as u32;

/// The code of [`Operation::WavePrefixOp`].
const PREFIX: u32 = Operation::WavePrefixOp as u32;

/// The codes of the operations the pairing refuses: the thread's ids other
/// than its flat one, the wave's lane count, quad reads and bit counts over
/// the wave.
const REFUSED: [u32; 7] = [
    Operation::ThreadId as u32,
    Operation::ThreadIdInGroup as u32,
    Operation::WaveGetLaneCount as u32,
    Operation::QuadReadLaneAt as u32,
    Operation::QuadOp as u32,
    Operation::WaveAllBitCount as u32,
    Operation::WavePrefixBitCount as u32,
];

/// The dword of the memory a group of several console waves shares from
/// which its host waves take their console wave's first thread.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Counter {
    /// The memory the group shares, an array of dwords.
    pub(crate) shared: Value,
    /// The dword's index in it.
    pub(crate) dword: u32,
    /// The mode of the barrier the group meets at before counting.
    pub(crate) mode: u32,
}

/// The body's graph: the blocks control reaches in reverse postorder, each
/// block's successors and predecessors, and its immediate post-dominator,
/// the count of blocks standing for the end of the program.
struct Graph {
    /// The reached blocks in reverse postorder, the entry first.
    order: Vec<usize>,
    /// Each block's successors.
    successors: Vec<Vec<usize>>,
    /// Each reached block's predecessors, each once.
    predecessors: Vec<Vec<usize>>,
    /// Each block's immediate post-dominator; `usize::MAX` for a block no
    /// end is reached from.
    post: Vec<usize>,
}

impl Graph {
    /// The graph of `module`'s body.
    fn of(module: &Module) -> Self {
        let order = module.layout();
        let count = module.blocks.len();
        let successors: Vec<Vec<usize>> = module
            .blocks
            .iter()
            .map(|block| targets(block.terminator.as_ref()))
            .collect();
        let mut predecessors = vec![Vec::new(); count];
        let mut reversed = vec![Vec::new(); count + 1];
        for &block in &order {
            if successors[block].is_empty() {
                reversed[count].push(block);
            }
            for &to in &successors[block] {
                if !predecessors[to].contains(&block) {
                    predecessors[to].push(block);
                }
                reversed[to].push(block);
            }
        }
        let post = dominators(&reversed, count);
        Self {
            order,
            successors,
            predecessors,
            post,
        }
    }
}

/// The blocks of one region's two runs.
struct Copies {
    /// Each block of the region's second run, by the block it copies.
    blocks: HashMap<usize, Block>,
    /// The block whose branch opens the region.
    opener: usize,
    /// The block the region joins at.
    end: usize,
    /// The block the first run joins at, which opens the second.
    first_join: Block,
}

impl Copies {
    /// Where the first run goes for `block`: the first run's join for the
    /// region's end, else the block itself.
    fn first(&self, block: Block) -> Block {
        if block.0 as usize == self.end {
            self.first_join
        } else {
            block
        }
    }

    /// Where the second run goes for `block`: the block's copy, or the
    /// block itself outside the region.
    fn second(&self, block: Block) -> Block {
        self.blocks
            .get(&(block.0 as usize))
            .copied()
            .unwrap_or(block)
    }

    /// Where an edge from `block` comes from in the second run: the first
    /// run's join for the opener, else the block's copy.
    fn incoming_second(&self, block: Block) -> Block {
        if block.0 as usize == self.opener {
            self.first_join
        } else {
            self.second(block)
        }
    }
}

/// What the pairing knows of the module while it rewrites it.
struct Pairing<'m> {
    /// The module.
    module: &'m mut Module,
    /// Per instruction of the module as it came, whether its value may
    /// differ between the lanes of a wave.
    varying: Vec<bool>,
    /// Per block, the block opening the region of a branch a lane takes
    /// alone that holds it.
    head: Vec<Option<usize>>,
    /// Per block opening such a region, where the region joins.
    join: BTreeMap<usize, usize>,
    /// The blocks regions join at.
    joins: BTreeSet<usize>,
    /// Each instruction's values in the thread's first and second lanes,
    /// where they are not the instruction itself.
    twins: HashMap<u32, [Value; 2]>,
    /// The first and second lanes' ballots, by the ballot of 64 lanes.
    ballots: HashMap<u32, [Value; 2]>,
    /// The phis whose incoming values are named once every block is done,
    /// each with the lane it is for.
    later: Vec<(u32, usize)>,
}

impl Module {
    /// Rewrites the module, written for waves of 64 lanes as the module
    /// notes say, for host waves of 32 whose threads each run console
    /// lanes n and n + 32; `counter` the dword a group of several console
    /// waves counts its host waves in, none for a group of one console
    /// wave.
    ///
    /// # Errors
    ///
    /// Returns why the module cannot be paired, the module then left part
    /// rewritten where the pairing had begun.
    pub(crate) fn pair_lanes(&mut self, counter: Option<Counter>) -> Result<(), &'static str> {
        let graph = Graph::of(self);
        let Apart {
            varying,
            head,
            join,
        } = apart(self, &graph)?;
        checked(self, &graph, &head)?;
        memory_checked(self, &graph, &head)?;
        let (prologue, lane, flat) = prologue(self, counter);
        let mut twins = HashMap::new();
        for &block in &graph.order {
            for &at in &self.blocks[block].instructions {
                match operation_code(self, at) {
                    Some(LANE_INDEX) => {
                        twins.insert(at, lane);
                    }
                    Some(FLAT) => {
                        twins.insert(at, flat);
                    }
                    _ => {}
                }
            }
        }
        let joins = join.values().copied().collect();
        let mut pairing = Pairing {
            module: self,
            varying,
            head,
            join,
            joins,
            twins,
            ballots: HashMap::new(),
            later: Vec::new(),
        };
        let entry = graph.order.first().copied();
        let mut prologue = Some(prologue);
        for &block in &graph.order {
            if pairing.head[block].is_some() {
                continue;
            }
            let start = if Some(block) == entry {
                prologue.take().unwrap_or_default()
            } else {
                Vec::new()
            };
            pairing.block(block, start)?;
        }
        pairing.name_later();
        self.well_formed()
    }

    /// Whether every value read is defined where it is read, in a block
    /// dominating the reader or, for a phi, its incoming block; every phi
    /// leads its block and names each predecessor; every instruction stands
    /// in one block and every reached block ends.
    ///
    /// # Errors
    ///
    /// Returns [`MALFORMED`] where not.
    fn well_formed(&self) -> Result<(), &'static str> {
        let graph = Graph::of(self);
        let Some(&entry) = graph.order.first() else {
            return Ok(());
        };
        let dominator = dominators(&graph.successors, entry);
        let mut place: Vec<Option<(usize, usize)>> = vec![None; self.instructions.len()];
        for &block in &graph.order {
            for (at, &instruction) in self.blocks[block].instructions.iter().enumerate() {
                if place[instruction as usize].replace((block, at)).is_some() {
                    return Err(MALFORMED);
                }
            }
        }
        let dominates = |above: usize, mut below: usize| loop {
            if above == below {
                return true;
            }
            if below == entry || dominator[below] == usize::MAX {
                return false;
            }
            below = dominator[below];
        };
        let at_end = |value: Value, block: usize| match value {
            Value::Instruction(at) => {
                place[at as usize].is_some_and(|(defined, _)| dominates(defined, block))
            }
            _ => true,
        };
        for &block in &graph.order {
            let data = &self.blocks[block];
            let leading = data
                .instructions
                .iter()
                .take_while(|&&at| matches!(self.instructions[at as usize].op, Op::Phi(_)))
                .count();
            for (position, &at) in data.instructions.iter().enumerate() {
                let instruction = &self.instructions[at as usize];
                if let Op::Phi(incoming) = &instruction.op {
                    let mut from: Vec<usize> =
                        incoming.iter().map(|&(_, from)| from.0 as usize).collect();
                    from.sort_unstable();
                    from.dedup();
                    let mut wanted = graph.predecessors[block].clone();
                    wanted.sort_unstable();
                    let fits = incoming.iter().all(|&(value, from)| {
                        at_end(value, from.0 as usize) && self.type_of(value) == instruction.ty
                    });
                    if position >= leading || from != wanted || !fits {
                        return Err(MALFORMED);
                    }
                    continue;
                }
                let mut defined = true;
                instruction.op.for_each_operand(|value| {
                    defined &= match value {
                        Value::Instruction(of) => match place[of as usize] {
                            Some((there, earlier)) if there == block => earlier < position,
                            Some((there, _)) => dominates(there, block),
                            None => false,
                        },
                        _ => true,
                    };
                });
                if !defined {
                    return Err(MALFORMED);
                }
            }
            match &data.terminator {
                Some(Terminator::Branch(condition, ..)) if !at_end(*condition, block) => {
                    return Err(MALFORMED);
                }
                Some(Terminator::Switch(value, ..)) if !at_end(*value, block) => {
                    return Err(MALFORMED);
                }
                None => return Err(MALFORMED),
                _ => {}
            }
        }
        Ok(())
    }
}

impl Pairing<'_> {
    /// `value` in the thread's lane `lane`, 0 its first and 1 its second.
    fn at(&self, value: Value, lane: usize) -> Value {
        lane_value(&self.twins, value, lane)
    }

    /// `value` in the thread's second lane inside a region whose copied
    /// instructions `local` maps.
    fn second(&self, value: Value, local: &HashMap<u32, Value>) -> Value {
        match value {
            Value::Instruction(at) => local.get(&at).copied().unwrap_or_else(|| self.at(value, 1)),
            _ => value,
        }
    }

    /// `op` as lane `lane` runs it: each operand its value in that lane,
    /// taken first from `local` where given, and a dword of a ballot of 64
    /// lanes taken from that lane's half.
    fn for_lane(&self, mut op: Op, lane: usize, local: Option<&HashMap<u32, Value>>) -> Op {
        if let Op::Extract(Value::Instruction(ballot), field) = op
            && let Some(halves) = self.ballots.get(&ballot)
        {
            return Op::Extract(halves[usize::from(field != 0)], 0);
        }
        let twins = &self.twins;
        op.operands_mut(&|value| match value {
            Value::Instruction(at) => local
                .and_then(|local| local.get(&at).copied())
                .unwrap_or_else(|| lane_value(twins, value, lane)),
            _ => value,
        });
        op
    }

    /// One block every lane of the wave runs together, `start` put after
    /// its phis; and, where its branch is one a lane takes alone, the region
    /// behind it.
    ///
    /// # Errors
    ///
    /// As [`Pairing::instruction`].
    fn block(&mut self, block: usize, start: Vec<u32>) -> Result<(), &'static str> {
        let instructions = std::mem::take(&mut self.module.blocks[block].instructions);
        let leading = instructions
            .iter()
            .take_while(|&&at| matches!(self.module.instructions[at as usize].op, Op::Phi(_)))
            .count();
        let mut placed = Vec::with_capacity(instructions.len() + start.len());
        for &phi in &instructions[..leading] {
            placed.push(phi);
            if self.joins.contains(&block) {
                continue;
            }
            self.later.push((phi, 0));
            if self.varying.get(phi as usize).copied().unwrap_or(false) {
                let copy = self.module.instructions[phi as usize].clone();
                let second = make(self.module, &mut placed, copy.ty, copy.op);
                if let Value::Instruction(made) = second {
                    self.later.push((made, 1));
                }
                self.twins.insert(phi, [Value::Instruction(phi), second]);
            }
        }
        placed.extend(start);
        for &at in &instructions[leading..] {
            self.instruction(at, &mut placed)?;
        }
        self.module.blocks[block].instructions = placed;
        match self.module.blocks[block].terminator.clone() {
            Some(Terminator::Branch(condition, if_true, if_false)) => {
                if let Some(&end) = self.join.get(&block) {
                    self.region(block, end, condition, (if_true, if_false));
                } else {
                    let condition = self.at(condition, 0);
                    self.module.blocks[block].terminator =
                        Some(Terminator::Branch(condition, if_true, if_false));
                }
            }
            Some(Terminator::Switch(value, default, cases)) => {
                let value = self.at(value, 0);
                self.module.blocks[block].terminator =
                    Some(Terminator::Switch(value, default, cases));
            }
            _ => {}
        }
        Ok(())
    }

    /// The region between the branch closing `opener`, on `condition` to
    /// `targets`, and its join `end`, twice: its blocks as they are for the
    /// first lane, joining in a new block that branches on the second
    /// lane's condition into a copy of them for the second lane, which
    /// joins at `end`. Each value the region joins is joined once a lane,
    /// and each value made in it has both lanes' afterwards.
    fn region(&mut self, opener: usize, end: usize, condition: Value, targets: (Block, Block)) {
        let members: Vec<usize> = (0..self.head.len())
            .filter(|&block| self.head[block] == Some(opener))
            .collect();
        let first_join = self.module.block();
        let copies = Copies {
            blocks: members
                .iter()
                .map(|&member| (member, self.module.block()))
                .collect(),
            opener,
            end,
            first_join,
        };
        let local = self.copied(&members, &copies);
        for &member in &members {
            self.second_copy(member, &copies, &local);
            self.first_copy(member, &copies);
        }
        let (if_true, if_false) = targets;
        let first_condition = self.at(condition, 0);
        let second_condition = self.at(condition, 1);
        self.module.blocks[opener].terminator = Some(Terminator::Branch(
            first_condition,
            copies.first(if_true),
            copies.first(if_false),
        ));
        self.module.blocks[first_join.0 as usize].terminator = Some(Terminator::Branch(
            second_condition,
            copies.second(if_true),
            copies.second(if_false),
        ));
        self.joined_per_lane(&copies, &local);
        for (&at, &copy) in &local {
            self.twins.insert(at, [Value::Instruction(at), copy]);
        }
    }

    /// The instructions of the region's `members` copied into their blocks
    /// of `copies` as they came, by the instruction each copies; the
    /// lanes' numbers and flat ids left out of both, their uses taking the
    /// thread's own.
    fn copied(&mut self, members: &[usize], copies: &Copies) -> HashMap<u32, Value> {
        let mut local = HashMap::new();
        for &member in members {
            let kept: Vec<u32> = self.module.blocks[member]
                .instructions
                .iter()
                .copied()
                .filter(|&at| !matches!(operation_code(self.module, at), Some(LANE_INDEX | FLAT)))
                .collect();
            let mut body = Vec::with_capacity(kept.len());
            for &at in &kept {
                let instruction = self.module.instructions[at as usize].clone();
                local.insert(
                    at,
                    make(self.module, &mut body, instruction.ty, instruction.op),
                );
            }
            let copy = copies.second(Block(index(member)));
            self.module.blocks[copy.0 as usize].instructions = body;
            self.module.blocks[member].instructions = kept;
        }
        local
    }

    /// The second lane's copy of the region's block `member`: its
    /// instructions reading the second lane's values, the copies' where
    /// `local` has them, its phis coming from the copies and from the first
    /// lane's join where they came from the opener, and its exit to the
    /// copies.
    fn second_copy(&mut self, member: usize, copies: &Copies, local: &HashMap<u32, Value>) {
        let copy = copies.second(Block(index(member)));
        for at in self.module.blocks[copy.0 as usize].instructions.clone() {
            let op = self.module.instructions[at as usize].op.clone();
            let mut op = self.for_lane(op, 1, Some(local));
            if let Op::Phi(incoming) = &mut op {
                for (_, from) in incoming.iter_mut() {
                    *from = copies.incoming_second(*from);
                }
            }
            self.module.instructions[at as usize].op = op;
        }
        let terminator = match self.module.blocks[member].terminator.clone() {
            Some(Terminator::Jump(to)) => Some(Terminator::Jump(copies.second(to))),
            Some(Terminator::Branch(test, a, b)) => Some(Terminator::Branch(
                self.second(test, local),
                copies.second(a),
                copies.second(b),
            )),
            Some(Terminator::Switch(value, default, cases)) => Some(Terminator::Switch(
                self.second(value, local),
                copies.second(default),
                cases
                    .iter()
                    .map(|&(case, to)| (case, copies.second(to)))
                    .collect(),
            )),
            other => other,
        };
        self.module.blocks[copy.0 as usize].terminator = terminator;
    }

    /// The first lane's run of the region's block `member`: its
    /// instructions reading the first lane's values, and its exit to the
    /// region's end going to the first lane's join instead.
    fn first_copy(&mut self, member: usize, copies: &Copies) {
        for at in self.module.blocks[member].instructions.clone() {
            let op = self.module.instructions[at as usize].op.clone();
            self.module.instructions[at as usize].op = self.for_lane(op, 0, None);
        }
        let terminator = match self.module.blocks[member].terminator.clone() {
            Some(Terminator::Jump(to)) => Some(Terminator::Jump(copies.first(to))),
            Some(Terminator::Branch(test, a, b)) => Some(Terminator::Branch(
                self.at(test, 0),
                copies.first(a),
                copies.first(b),
            )),
            Some(Terminator::Switch(value, default, cases)) => Some(Terminator::Switch(
                self.at(value, 0),
                copies.first(default),
                cases
                    .iter()
                    .map(|&(case, to)| (case, copies.first(to)))
                    .collect(),
            )),
            other => other,
        };
        self.module.blocks[member].terminator = terminator;
    }

    /// The phis of the region's end, once a lane: the first lane's in the
    /// first lane's join, from the opener and the region's blocks; the
    /// second lane's where they were, from the first lane's join and the
    /// copies, `local` naming the copies' values.
    fn joined_per_lane(&mut self, copies: &Copies, local: &HashMap<u32, Value>) {
        let joined: Vec<u32> = self.module.blocks[copies.end]
            .instructions
            .iter()
            .copied()
            .take_while(|&at| matches!(self.module.instructions[at as usize].op, Op::Phi(_)))
            .collect();
        let mut first_phis = Vec::with_capacity(joined.len());
        for phi in joined {
            let instruction = self.module.instructions[phi as usize].clone();
            let Op::Phi(incoming) = instruction.op else {
                continue;
            };
            let first: Vec<(Value, Block)> = incoming
                .iter()
                .map(|&(value, from)| (self.at(value, 0), from))
                .collect();
            let second: Vec<(Value, Block)> = incoming
                .iter()
                .map(|&(value, from)| (self.second(value, local), copies.incoming_second(from)))
                .collect();
            let made = make(self.module, &mut first_phis, instruction.ty, Op::Phi(first));
            self.module.instructions[phi as usize].op = Op::Phi(second);
            self.twins.insert(phi, [made, Value::Instruction(phi)]);
        }
        self.module.blocks[copies.first_join.0 as usize].instructions = first_phis;
    }

    /// One instruction where every lane of the wave is: once where it gives
    /// both lanes one value and writes nothing, else once a lane; a wave
    /// operation as the wave of 64 lanes does it; a ballot's dword from its
    /// lane's half.
    ///
    /// # Errors
    ///
    /// As [`Pairing::wave`].
    fn instruction(&mut self, at: u32, out: &mut Vec<u32>) -> Result<(), &'static str> {
        let code = operation_code(self.module, at);
        if matches!(code, Some(LANE_INDEX | FLAT)) {
            return Ok(());
        }
        if code == Some(BARRIER) {
            out.push(at);
            return Ok(());
        }
        let instruction = self.module.instructions[at as usize].clone();
        if let Op::Extract(Value::Instruction(ballot), _) = instruction.op
            && self.ballots.contains_key(&ballot)
        {
            self.module.instructions[at as usize].op = self.for_lane(instruction.op, 0, None);
            out.push(at);
            return Ok(());
        }
        if let (Some(code), Op::Call(function, arguments)) = (code, &instruction.op)
            && matches!(
                code,
                ANY | ALL | BALLOT | READ_AT | READ_FIRST | ACTIVE | ACTIVE_BIT | PREFIX
            )
        {
            return self.wave(at, code, (*function, arguments), instruction.ty, out);
        }
        let first = self.for_lane(instruction.op.clone(), 0, None);
        let second = self.for_lane(instruction.op, 1, None);
        let twice = self.module.effect(&first) == Effect::Writes || first != second;
        self.module.instructions[at as usize].op = first;
        out.push(at);
        if twice {
            let made = make(self.module, out, instruction.ty, second);
            self.twins.insert(at, [Value::Instruction(at), made]);
        }
        Ok(())
    }

    /// The wave operation `at`, of code `code`, calling `function` with
    /// `arguments` and giving `ty`, as the wave of 64 lanes does it where
    /// every lane is:
    /// - a ballot: the first lanes' and the second lanes', the dwords of
    ///   the first;
    /// - some lane, every lane: of the thread's two lanes joined;
    /// - the first lane's value: host lane 0's first lane's;
    /// - the value at a lane: read in the half that holds the lane;
    /// - a reduction: the first lanes' and the second lanes' combined;
    /// - a prefix sum: the first lanes' for a first lane, for a second lane
    ///   the sum of every first lane and the second lanes' prefix.
    ///
    /// # Errors
    ///
    /// Refuses an operation of a kind the pairing does not combine.
    fn wave(
        &mut self,
        at: u32,
        code: u32,
        (function, arguments): (Value, &[Value]),
        ty: Type,
        out: &mut Vec<u32>,
    ) -> Result<(), &'static str> {
        let value = arguments.get(1).copied().ok_or(UNKNOWN)?;
        let (first, second) = (self.at(value, 0), self.at(value, 1));
        let with = |operand: Value| {
            let mut all = arguments.to_vec();
            all[1] = operand;
            Op::Call(function, all)
        };
        let own = Value::Instruction(at);
        match code {
            BALLOT => {
                self.module.instructions[at as usize].op = with(first);
                out.push(at);
                let other = if first == second {
                    own
                } else {
                    make(self.module, out, ty, with(second))
                };
                self.ballots.insert(at, [own, other]);
            }
            ANY | ALL => {
                let both = if first == second {
                    first
                } else {
                    let bit = self.module.int(1);
                    let joined = if code == ANY { Binary::Or } else { Binary::And };
                    make(self.module, out, bit, Op::Binary(joined, first, second))
                };
                self.module.instructions[at as usize].op = with(both);
                out.push(at);
            }
            READ_FIRST => {
                self.module.instructions[at as usize].op = with(first);
                out.push(at);
            }
            READ_AT => {
                let lane = arguments.get(2).copied().ok_or(UNKNOWN)?;
                let read = (function, arguments[0], first, second, ty);
                self.read_lanes(at, read, lane, out);
            }
            ACTIVE | ACTIVE_BIT => {
                self.module.instructions[at as usize].op = with(first);
                out.push(at);
                let other = if first == second {
                    own
                } else {
                    make(self.module, out, ty, with(second))
                };
                let kind = arguments
                    .get(2)
                    .and_then(|&kind| self.module.int_value(kind))
                    .ok_or(REDUCTION)?;
                let unsigned = arguments
                    .get(3)
                    .and_then(|&sign| self.module.int_value(sign))
                    == Some(1);
                let both = self.combined((code, kind, unsigned), (own, other), ty, out)?;
                self.twins.insert(at, [both, both]);
            }
            PREFIX => {
                self.module.instructions[at as usize].op = with(first);
                out.push(at);
                let sign = arguments.get(3).copied().ok_or(UNKNOWN)?;
                let below = make(self.module, out, ty, with(second));
                let after = self.past_first_lanes((first, sign), below, ty, out);
                self.twins.insert(at, [own, after]);
            }
            _ => return Err(UNKNOWN),
        }
        Ok(())
    }

    /// The values at the console lane `lane` names of the value whose first
    /// and second lanes `read` gives, with the function and code reading a
    /// lane and the type, made for the wave read `at` at the end of `out`:
    /// the value itself where both lanes hold it, else read in the half
    /// holding each lane's lane.
    fn read_lanes(
        &mut self,
        at: u32,
        read: (Value, Value, Value, Value, Type),
        lane: Value,
        out: &mut Vec<u32>,
    ) {
        let (_, _, first, second, _) = read;
        if first == second {
            self.twins.insert(at, [first, first]);
            return;
        }
        let (lane_first, lane_second) = (self.at(lane, 0), self.at(lane, 1));
        let from_first = self.read_at(read, lane_first, out);
        let from_second = if lane_first == lane_second {
            from_first
        } else {
            self.read_at(read, lane_second, out)
        };
        self.twins.insert(at, [from_first, from_second]);
    }

    /// A second lane's prefix sum of type `ty`, made at the end of `out`:
    /// the sum over the wave of the first lanes' values, `first` with
    /// `sign` as the prefix took it, plus `below`, the second lanes' prefix.
    fn past_first_lanes(
        &mut self,
        (first, sign): (Value, Value),
        below: Value,
        ty: Type,
        out: &mut Vec<u32>,
    ) -> Value {
        let byte = self.module.int(8);
        let active = self
            .module
            .operation(Operation::WaveActiveOp, ty, ty, &[ty, byte, byte]);
        let code = self.module.i32(ACTIVE);
        let sum = self.module.i8(0);
        let total = make(
            self.module,
            out,
            ty,
            Op::Call(active, vec![code, first, sum, sign]),
        );
        let add = self.adding(ty);
        make(self.module, out, ty, Op::Binary(add, total, below))
    }

    /// The addition of values of type `ty`: a float's for floats, else an
    /// integer's.
    fn adding(&self, ty: Type) -> Binary {
        match self.module.definition(ty) {
            TypeDef::Half | TypeDef::Float | TypeDef::Double => Binary::FAdd,
            _ => Binary::Add,
        }
    }

    /// The reduction of kind `kind` an operation of code `code` makes,
    /// `unsigned` for an unsigned minimum or maximum, of the first lanes'
    /// result and the second lanes', `results`, of type `ty`.
    ///
    /// # Errors
    ///
    /// Refuses a kind the pairing does not combine.
    fn combined(
        &mut self,
        (code, kind, unsigned): (u32, i64, bool),
        (first, second): (Value, Value),
        ty: Type,
        out: &mut Vec<u32>,
    ) -> Result<Value, &'static str> {
        let float = matches!(
            self.module.definition(ty),
            TypeDef::Half | TypeDef::Float | TypeDef::Double
        );
        let binary = |operation: Binary| Op::Binary(operation, first, second);
        let op = match (code, kind) {
            (ACTIVE, 0) => binary(self.adding(ty)),
            (ACTIVE, 2 | 3) => {
                let operation = match (float, unsigned, kind == 3) {
                    (true, _, true) => Operation::FMax,
                    (true, _, false) => Operation::FMin,
                    (false, false, true) => Operation::IMax,
                    (false, false, false) => Operation::IMin,
                    (false, true, true) => Operation::UMax,
                    (false, true, false) => Operation::UMin,
                };
                let function = self.module.operation(operation, ty, ty, &[ty, ty]);
                let code = self.module.i32(operation as u32);
                Op::Call(function, vec![code, first, second])
            }
            (ACTIVE_BIT, 0) => binary(Binary::And),
            (ACTIVE_BIT, 1) => binary(Binary::Or),
            (ACTIVE_BIT, 2) => binary(Binary::Xor),
            _ => return Err(REDUCTION),
        };
        Ok(make(self.module, out, ty, op))
    }

    /// The value at console lane `lane` of the value whose first and second
    /// lanes are `first` and `second`, read by `function` of code `code`
    /// giving `ty`: read at the lane's host lane in both halves, the half
    /// holding the lane chosen.
    fn read_at(
        &mut self,
        (function, code, first, second, ty): (Value, Value, Value, Value, Type),
        lane: Value,
        out: &mut Vec<u32>,
    ) -> Value {
        let int = self.module.int(32);
        let bit = self.module.int(1);
        let below = self.module.i32(SECOND - 1);
        let half = self.module.i32(SECOND);
        let within = make(self.module, out, int, Op::Binary(Binary::And, lane, below));
        let from_first = make(
            self.module,
            out,
            ty,
            Op::Call(function, vec![code, first, within]),
        );
        let from_second = make(
            self.module,
            out,
            ty,
            Op::Call(function, vec![code, second, within]),
        );
        let low = make(
            self.module,
            out,
            bit,
            Op::Compare(Predicate::ULt, lane, half),
        );
        make(
            self.module,
            out,
            ty,
            Op::Select(low, from_first, from_second),
        )
    }

    /// Names the incoming values of the phis left for when every block is
    /// done, each in its lane.
    fn name_later(&mut self) {
        for (at, lane) in std::mem::take(&mut self.later) {
            let op = self.module.instructions[at as usize].op.clone();
            self.module.instructions[at as usize].op = self.for_lane(op, lane, None);
        }
    }
}

/// What differs between the lanes of a wave: values, and the regions of
/// the branches each lane takes alone.
struct Apart {
    /// Per instruction, whether its value may differ between lanes.
    varying: Vec<bool>,
    /// Per block, the block opening the region that holds it.
    head: Vec<Option<usize>>,
    /// Per block opening a region, where the region joins.
    join: BTreeMap<usize, usize>,
}

/// Which values of `module` may differ between the lanes of a wave, each
/// block's region opener and each opener's join, both taken until they
/// settle: a region's values and the values joined behind it differ, which
/// may make more branches open regions. A region is every block reached
/// from a branch on a value of the lane before its immediate
/// post-dominator, outermost first.
///
/// # Errors
///
/// Refuses a branch whose region holds the end of the program, a loop back
/// to it, a way in from elsewhere or a join with other paths, and a switch
/// on a value of the lane.
fn apart(module: &Module, graph: &Graph) -> Result<Apart, &'static str> {
    let count = module.blocks.len();
    let mut varying = vec![false; module.instructions.len()];
    let mut head: Vec<Option<usize>> = vec![None; count];
    let mut join = BTreeMap::new();
    loop {
        let mut changed = false;
        loop {
            let joins: BTreeSet<usize> = join.values().copied().collect();
            let mut more = false;
            for &block in &graph.order {
                let regional = head[block].is_some();
                let joined = joins.contains(&block);
                for &at in &module.blocks[block].instructions {
                    if varying[at as usize] {
                        continue;
                    }
                    let phi = matches!(module.instructions[at as usize].op, Op::Phi(_));
                    if regional || (joined && phi) || differs(module, at, &varying) {
                        varying[at as usize] = true;
                        more = true;
                    }
                }
            }
            changed |= more;
            if !more {
                break;
            }
        }
        let was = std::mem::take(&mut join);
        head.fill(None);
        let is_varying =
            |value: Value| matches!(value, Value::Instruction(at) if varying[at as usize]);
        for &opener in &graph.order {
            if head[opener].is_some() {
                continue;
            }
            match &module.blocks[opener].terminator {
                Some(Terminator::Switch(value, ..)) if is_varying(*value) => return Err(SWITCHED),
                &Some(Terminator::Branch(condition, if_true, if_false))
                    if if_true != if_false && is_varying(condition) =>
                {
                    let end = graph.post[opener];
                    if end >= count {
                        return Err(LEAVES);
                    }
                    let mut region = Vec::new();
                    let mut waiting = vec![if_true.0 as usize, if_false.0 as usize];
                    while let Some(at) = waiting.pop() {
                        if at == end || head[at] == Some(opener) {
                            continue;
                        }
                        if at == opener {
                            return Err(LOOPS);
                        }
                        if head[at].is_some() {
                            return Err(ENTERED);
                        }
                        head[at] = Some(opener);
                        region.push(at);
                        waiting.extend(&graph.successors[at]);
                    }
                    let inside = |block: usize| block == opener || head[block] == Some(opener);
                    let entered = region
                        .iter()
                        .any(|&at| !graph.predecessors[at].iter().all(|&from| inside(from)));
                    if entered {
                        return Err(ENTERED);
                    }
                    if !graph.predecessors[end].iter().all(|&from| inside(from)) {
                        return Err(JOINED);
                    }
                    join.insert(opener, end);
                }
                _ => {}
            }
        }
        if !changed && was == join {
            break;
        }
    }
    Ok(Apart {
        varying,
        head,
        join,
    })
}

/// Whether instruction `at` of `module` may give a value that differs
/// between the lanes of a wave, `varying` saying so of the values it reads:
/// a lane's number, its flat thread id, a prefix over the wave, an effect,
/// or a value made of one that does; not the wave's own reductions,
/// ballots and first-lane reads, nor a read at a lane every lane names
/// alike.
fn differs(module: &Module, at: u32, varying: &[bool]) -> bool {
    let is_varying = |value: Value| matches!(value, Value::Instruction(of) if varying[of as usize]);
    let instruction = &module.instructions[at as usize];
    match (operation_code(module, at), &instruction.op) {
        (Some(LANE_INDEX | FLAT | PREFIX), _) => return true,
        (Some(ANY | ALL | BALLOT | READ_FIRST | ACTIVE | ACTIVE_BIT), _) => return false,
        (Some(READ_AT), Op::Call(_, arguments)) => {
            return arguments.get(2).is_some_and(|&lane| is_varying(lane));
        }
        _ => {}
    }
    let mut any = module.effect(&instruction.op) == Effect::Writes;
    instruction
        .op
        .for_each_operand(|value| any |= is_varying(value));
    any
}

/// Whether the barrier called with `arguments` waits for the group: its
/// mode is no constant, or one with the bit that waits. A fence alone,
/// which no thread waits at, runs in each lane's run of a region.
fn waits(module: &Module, arguments: &[Value]) -> bool {
    arguments
        .get(1)
        .and_then(|&mode| module.int_value(mode))
        .is_none_or(|mode| mode & 1 != 0)
}

/// Checks that the pairing can carry every instruction control reaches in
/// `module`, whose regions `head` gives: no wave or thread operation it
/// does not know, nor a wave operation or barrier inside a region;
/// reductions it combines; and ballots read by their two low dwords alone.
///
/// # Errors
///
/// Returns why not.
fn checked(module: &Module, graph: &Graph, head: &[Option<usize>]) -> Result<(), &'static str> {
    let mut ballots = BTreeSet::new();
    for &block in &graph.order {
        for &at in &module.blocks[block].instructions {
            let instruction = &module.instructions[at as usize];
            let (Some(code), Op::Call(_, arguments)) =
                (operation_code(module, at), &instruction.op)
            else {
                continue;
            };
            let known = matches!(
                code,
                LANE_INDEX
                    | ANY
                    | ALL
                    | BALLOT
                    | READ_AT
                    | READ_FIRST
                    | ACTIVE
                    | ACTIVE_BIT
                    | PREFIX
            );
            if code == BARRIER {
                if head[block].is_some() && waits(module, arguments) {
                    return Err(BARRIER_IN_REGION);
                }
                continue;
            }
            if REFUSED.contains(&code)
                || (module.effect(&instruction.op) == Effect::Lanes && !known)
            {
                return Err(UNKNOWN);
            }
            if known && code != LANE_INDEX && head[block].is_some() {
                return Err(IN_REGION);
            }
            let kind = arguments.get(2).and_then(|&kind| module.int_value(kind));
            let ty = module.definition(instruction.ty);
            let plain = matches!(ty, TypeDef::Int(32) | TypeDef::Float | TypeDef::Double);
            let combined = match code {
                ACTIVE => match kind {
                    Some(0) => plain,
                    Some(2 | 3) => plain && *ty != TypeDef::Double,
                    _ => false,
                },
                PREFIX => kind == Some(0) && plain,
                ACTIVE_BIT => matches!(kind, Some(0..=2)),
                _ => true,
            };
            if !combined {
                return Err(REDUCTION);
            }
            if code == BALLOT {
                ballots.insert(at);
            }
        }
    }
    for &block in &graph.order {
        for &at in &module.blocks[block].instructions {
            let op = &module.instructions[at as usize].op;
            let low = matches!(op, Op::Extract(_, 0 | 1));
            let mut misread = false;
            op.for_each_operand(|value| {
                misread |= matches!(value, Value::Instruction(of) if ballots.contains(&of)) && !low;
            });
            if misread {
                return Err(BALLOT_USE);
            }
        }
    }
    Ok(())
}

/// Checks the memory `module` reaches through pointers, whose regions
/// `head` gives: no stack memory, and writes to the memory the group shares
/// alone; inside each region, what [`Tally::in_order`] takes of that
/// memory.
///
/// # Errors
///
/// Returns why not.
fn memory_checked(
    module: &Module,
    graph: &Graph,
    head: &[Option<usize>],
) -> Result<(), &'static str> {
    let read = results_read(module, graph);
    let mut tallies: BTreeMap<usize, Tally> = BTreeMap::new();
    for &block in &graph.order {
        for &at in &module.blocks[block].instructions {
            let (pointer, access) = match module.instructions[at as usize].op {
                Op::Alloca(..) => return Err(MEMORY),
                Op::Load(pointer, _) => (pointer, Access::Read),
                Op::Store(pointer, _) => (pointer, Access::Write),
                Op::Atomic(kind, pointer, _) if kind != Atomic::Exchange && !read.contains(&at) => {
                    (pointer, Access::Update)
                }
                Op::Atomic(_, pointer, _) | Op::CompareExchange(pointer, ..) => {
                    (pointer, Access::Both)
                }
                _ => continue,
            };
            let shared = matches!(
                module.definition(module.type_of(pointer)),
                &TypeDef::Pointer(_, GROUP_SHARED)
            );
            if !shared {
                if access != Access::Read {
                    return Err(MEMORY);
                }
                continue;
            }
            if let Some(opener) = head[block] {
                let place = place(module, pointer);
                tallies.entry(opener).or_default().add(access, place);
            }
        }
    }
    if tallies.values().any(|tally| !tally.in_order()) {
        return Err(SHARED_IN_REGION);
    }
    Ok(())
}

/// How an instruction reaches memory through a pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Access {
    /// It reads.
    Read,
    /// It writes.
    Write,
    /// It updates: an atomic but an exchange whose old value nothing reads.
    Update,
    /// It reads and writes: an atomic whose old value is read, or a
    /// compare-exchange.
    Both,
}

/// A place in memory: the memory and its constant indices there.
type Place = (Value, Vec<i64>);

/// What a region of a branch a lane takes alone does to the memory the
/// group shares.
#[derive(Debug, Default)]
struct Tally {
    /// Its reads.
    reads: usize,
    /// The place of each of its writes, none where an index varies.
    writes: Vec<Option<Place>>,
    /// Its updates.
    updates: usize,
}

impl Tally {
    /// Counts `access` at `place`.
    fn add(&mut self, access: Access, place: Option<Place>) {
        match access {
            Access::Read => self.reads += 1,
            Access::Write => self.writes.push(place),
            Access::Update => self.updates += 1,
            Access::Both => {
                self.reads += 1;
                self.writes.push(place);
            }
        }
    }

    /// Whether the region's two runs, the first lane's then the second's,
    /// leave the memory as the console's wave leaves it and show neither
    /// lane what the other wrote: reads alone, one write alone, writes
    /// alone each at a constant place no other takes, or updates alone.
    fn in_order(&self) -> bool {
        match (self.reads, self.writes.len(), self.updates) {
            (_, 0, 0) | (0, 1, 0) | (0, 0, _) => true,
            (0, _, 0) => {
                let mut taken = BTreeSet::new();
                self.writes
                    .iter()
                    .all(|place| place.as_ref().is_some_and(|place| taken.insert(place)))
            }
            _ => false,
        }
    }
}

/// The memory `pointer` points into and its indices there, where every
/// index is a constant; none else.
fn place(module: &Module, pointer: Value) -> Option<Place> {
    let Value::Instruction(at) = pointer else {
        return None;
    };
    let Op::Element(_, memory, indices) = &module.instructions[at as usize].op else {
        return None;
    };
    let indices = indices
        .iter()
        .map(|&index| module.int_value(index))
        .collect::<Option<Vec<_>>>()?;
    Some((*memory, indices))
}

/// The instructions of `module` whose results an instruction that matters,
/// or the way out of a block, reads.
fn results_read(module: &Module, graph: &Graph) -> BTreeSet<u32> {
    let live = module.live();
    let mut read = BTreeSet::new();
    for &block in &graph.order {
        for &at in &module.blocks[block].instructions {
            if live.get(at as usize).copied().unwrap_or(false) {
                module.instructions[at as usize]
                    .op
                    .for_each_operand(|value| {
                        if let Value::Instruction(of) = value {
                            read.insert(of);
                        }
                    });
            }
        }
        if let Some(Terminator::Branch(value, ..) | Terminator::Switch(value, ..)) =
            &module.blocks[block].terminator
            && let Value::Instruction(of) = value
        {
            read.insert(*of);
        }
    }
    read
}

/// The instructions that start the entry block of a paired module, with the
/// console lanes of the thread's two lanes and their flat thread ids: the
/// host lane and that plus 32, each plus the first thread of the thread's
/// console wave, which `counter` gives a group of several console waves
/// and is 0 in a group of one.
fn prologue(module: &mut Module, counter: Option<Counter>) -> (Vec<u32>, [Value; 2], [Value; 2]) {
    let int = module.int(32);
    let mut out = Vec::new();
    let index = module.operation(Operation::WaveGetLaneIndex, int, int, &[]);
    let code = module.i32(LANE_INDEX);
    let first = make(module, &mut out, int, Op::Call(index, vec![code]));
    let past = module.i32(SECOND);
    let second = make(module, &mut out, int, Op::Binary(Binary::Add, first, past));
    let base = match counter {
        Some(counter) => counted(module, &mut out, counter, first),
        None => module.i32(0),
    };
    let flat_first = make(module, &mut out, int, Op::Binary(Binary::Add, base, first));
    let flat_second = make(
        module,
        &mut out,
        int,
        Op::Binary(Binary::Add, flat_first, past),
    );
    (out, [first, second], [flat_first, flat_second])
}

/// The first thread of the host wave's console wave, counted at the end of
/// `out` in `counter`'s dword, `lane` the host lane: every thread zeroes the
/// dword, the group meets, each host wave's lane 0 adds 64 and the others
/// 0, and the host wave takes its first lane's old value. A host need not
/// give a host wave consecutive thread ids, so the waves count themselves.
fn counted(module: &mut Module, out: &mut Vec<u32>, counter: Counter, lane: Value) -> Value {
    let int = module.int(32);
    let bit = module.int(1);
    let void = module.void();
    let shared_type = module.type_of(counter.shared);
    let (array, space) = match module.definition(shared_type) {
        &TypeDef::Pointer(to, space) => (to, space),
        _ => (int, 0),
    };
    let pointer_type = module.pointer(int, space);
    let zero = module.i32(0);
    let dword = module.i32(counter.dword);
    let pointer = make(
        module,
        out,
        pointer_type,
        Op::Element(array, counter.shared, vec![zero, dword]),
    );
    make(module, out, void, Op::Store(pointer, zero));
    let barrier = module.operation(Operation::Barrier, void, void, &[int]);
    let barrier_code = module.i32(Operation::Barrier as u32);
    let mode = module.i32(counter.mode);
    make(
        module,
        out,
        void,
        Op::Call(barrier, vec![barrier_code, mode]),
    );
    let lead = make(module, out, bit, Op::Compare(Predicate::Eq, lane, zero));
    let step = module.i32(WAVE);
    let added = make(module, out, int, Op::Select(lead, step, zero));
    let old = make(module, out, int, Op::Atomic(Atomic::Add, pointer, added));
    let read = module.operation(Operation::WaveReadLaneFirst, int, int, &[int]);
    let read_code = module.i32(READ_FIRST);
    make(module, out, int, Op::Call(read, vec![read_code, old]))
}

/// The DXIL operation instruction `at` of `module` calls, by its code; none
/// for another instruction.
pub(super) fn operation_code(module: &Module, at: u32) -> Option<u32> {
    let Op::Call(Value::Function(function), arguments) = &module.instructions[at as usize].op
    else {
        return None;
    };
    let named = module
        .functions
        .get(*function as usize)
        .is_some_and(|function| function.name.starts_with("dx.op."));
    if !named {
        return None;
    }
    arguments
        .first()
        .and_then(|&code| module.int_value(code))
        .and_then(|code| u32::try_from(code).ok())
}

/// `value` in lane `lane` as `twins` gives the values of instructions
/// computed once a lane.
fn lane_value(twins: &HashMap<u32, [Value; 2]>, value: Value, lane: usize) -> Value {
    match value {
        Value::Instruction(at) => twins.get(&at).map_or(value, |pair| pair[lane]),
        _ => value,
    }
}

/// A new instruction of type `ty` doing `op`, at the end of `out`.
fn make(module: &mut Module, out: &mut Vec<u32>, ty: Type, op: Op) -> Value {
    let at = index(module.instructions.len());
    module.instructions.push(Instruction { ty, op });
    out.push(at);
    Value::Instruction(at)
}

/// The blocks `terminator` goes to, in its order.
pub(super) fn targets(terminator: Option<&Terminator>) -> Vec<usize> {
    match terminator {
        Some(Terminator::Jump(to)) => vec![to.0 as usize],
        Some(Terminator::Branch(_, if_true, if_false)) => {
            vec![if_true.0 as usize, if_false.0 as usize]
        }
        Some(Terminator::Switch(_, default, cases)) => std::iter::once(default)
            .chain(cases.iter().map(|(_, to)| to))
            .map(|to| to.0 as usize)
            .collect(),
        Some(Terminator::Return | Terminator::Unreachable) | None => Vec::new(),
    }
}

/// The immediate dominator of each node of the graph `successors` from
/// `root`, found by meeting those of each node's predecessors in reverse
/// postorder until none changes; `usize::MAX` for a node not reached.
pub(super) fn dominators(successors: &[Vec<usize>], root: usize) -> Vec<usize> {
    let count = successors.len();
    let order = reverse_postorder(successors, root);
    let mut place = vec![usize::MAX; count];
    for (at, &node) in order.iter().enumerate() {
        place[node] = at;
    }
    let mut predecessors = vec![Vec::new(); count];
    for &node in &order {
        for &to in &successors[node] {
            predecessors[to].push(node);
        }
    }
    let mut dominator = vec![usize::MAX; count];
    dominator[root] = root;
    let mut changed = true;
    while changed {
        changed = false;
        for &node in order.iter().skip(1) {
            let mut found = usize::MAX;
            for &from in &predecessors[node] {
                if dominator[from] == usize::MAX {
                    continue;
                }
                found = if found == usize::MAX {
                    from
                } else {
                    meet(&dominator, &place, from, found)
                };
            }
            if found != dominator[node] {
                dominator[node] = found;
                changed = true;
            }
        }
    }
    dominator
}

/// The nearest node dominating both `a` and `b`, walking up from whichever
/// comes later in reverse postorder.
fn meet(dominator: &[usize], place: &[usize], mut a: usize, mut b: usize) -> usize {
    while a != b {
        while place[a] > place[b] {
            a = dominator[a];
        }
        while place[b] > place[a] {
            b = dominator[b];
        }
    }
    a
}

/// The nodes of the graph `successors` reached from `root`, in reverse
/// postorder.
pub(super) fn reverse_postorder(successors: &[Vec<usize>], root: usize) -> Vec<usize> {
    let mut seen = vec![false; successors.len()];
    let mut order = Vec::with_capacity(successors.len());
    let mut stack = vec![(root, 0_usize)];
    seen[root] = true;
    while let Some(top) = stack.last_mut() {
        let (node, next) = *top;
        top.1 += 1;
        match successors[node].get(next) {
            Some(&to) if !seen[to] => {
                seen[to] = true;
                stack.push((to, 0));
            }
            Some(_) => {}
            None => {
                order.push(node);
                stack.pop();
            }
        }
    }
    order.reverse();
    order
}

/// `at` as an index of the module's tables, which stay far below 2^32.
fn index(at: usize) -> u32 {
    u32::try_from(at).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests;
