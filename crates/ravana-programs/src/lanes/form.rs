//! The lane form: the program seen from one lane. The masks a wave keeps
//! in scalar registers become functions of facts about lanes. Each block
//! gets what holds in every lane entering it, each branch the condition a
//! lane takes it on and when the console's wave does, and each vector
//! instruction the guard a lane runs it under where entering the block does
//! not already say. A mask joined at a block may be taken for a constant
//! while the paths are not yet known; once they are, a pass that took one
//! wrongly, or met a join derived from EXEC that it did not treat as such,
//! is made again knowing it, until a pass finds nothing new.

use std::collections::{BTreeMap, BTreeSet};

use super::bdd::{Atom, Node, Store};
use super::regions::kept_with_their_wave;
use crate::front::FrontError;
use crate::front::graph::{dominates, dominators, reverse_postorder};
use crate::front::ir::{Block, Exit, Op, Program, Value};
use crate::front::marks::{Left, left};
use crate::hash::{FastMap, FastSet};
use crate::isa::Encoding;
use crate::isa::effects::Register;
use crate::isa::fields::{EXEC, Field, NULL, VCC};
use crate::lower::section::section_end_in;

/// The rounds the paths may take to settle.
const PATH_ROUNDS: usize = 256;

/// Why a lane form is refused where a per-lane branch of a loop must be
/// taken with its wave and has no known meaning for the whole wave.
const UNKEPT: &str = "a per-lane branch round a loop's whole-wave way out, with no wave meaning";

/// EXEC's low dword.
const EXEC_LOW: Register = Register::scalar(EXEC as u16);

/// EXEC's high dword.
const EXEC_HIGH: Register = Register::scalar(EXEC as u16 + 1);

/// A lane mask by the values of its low and high dwords; a wave of 32
/// lanes names its one dword twice.
pub type Key = (Value, Value);

/// Where a lane goes when it leaves a block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaneExit {
    /// The program ends.
    End,
    /// To this block.
    Jump(usize),
    /// To `taken` in a lane where `when` holds, else to `not_taken`.
    Branch {
        /// Where a lane takes the branch.
        when: Node,
        /// The block a taken branch goes to.
        taken: usize,
        /// The block otherwise.
        not_taken: usize,
    },
    /// To an address in registers.
    Indirect,
}

/// When the console's wave takes a branch on a lane condition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// When the condition holds in some lane.
    Any,
    /// When it holds in every lane.
    All,
}

/// The program seen from one lane.
#[derive(Debug)]
pub struct LaneForm {
    /// The functions everything here names.
    pub store: Store,
    /// Each block's lane exit.
    pub exits: Vec<LaneExit>,
    /// Each instruction's guard: where a lane runs it; `None` where every
    /// lane entering the block does.
    pub guards: Vec<Vec<Option<Node>>>,
    /// What holds in every lane entering each block.
    pub reach: Vec<Node>,
    /// The masks derived from EXEC or vector results, by low dword.
    pub masks: BTreeMap<Value, Node>,
    /// In a wave of 64 lanes, the same by both dwords.
    pub pairs: BTreeMap<Key, Node>,
    /// In a wave of 64 lanes, each such mask's low dword by its high one.
    pub highs: BTreeMap<Value, Value>,
    /// The masks set only in lanes whose EXEC bit was set where they were
    /// written, by low dword.
    pub active: BTreeSet<Value>,
    /// Each mask joined at a block's entry by a phi atom, by its id: what
    /// comes in over each edge, in predecessor order.
    pub joins: BTreeMap<Value, Vec<Node>>,
    /// The blocks whose branch the whole console wave takes together.
    pub wide: BTreeSet<usize>,
    /// The blocks whose branch each host wave takes for its own lanes.
    pub host: BTreeSet<usize>,
    /// When the console takes each branch on a lane condition.
    pub decisions: BTreeMap<usize, Decision>,
    /// The SCC values set when some lane of a mask result is, with that
    /// lane boolean.
    pub some_lane: BTreeMap<Value, Node>,
    /// Each block a stripped form keeps a branch it left out in as a mark.
    pub marks: BTreeMap<usize, Mark>,
}

/// A branch a stripped form left out, kept as the last instruction of its
/// block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mark {
    /// EXEC at the branch: the lanes the console's wave had left there.
    pub exec: Node,
    /// Whether the branch's region may run a lane that was out of EXEC at
    /// the branch, outside a whole-wave section, or hand one on: a wave the
    /// console takes through the region would then run lanes it does not.
    pub wakes: bool,
}

impl LaneForm {
    /// The lane form of `program`, whose blocks in `wide` branch as the
    /// whole console wave and those in `host` as each host wave; a block in
    /// both counts as wide. With them branch the per-lane branches of the
    /// loops their branches close or leave that a lane could otherwise go
    /// round without reaching them ([`kept_with_their_wave`]), the form made
    /// again until no more are found.
    ///
    /// # Errors
    ///
    /// Returns [`FrontError::Refusal`] at the source of an edge into a loop
    /// other than at its head, and at a branch that must be taken with its
    /// wave whose meaning for the whole console wave is not known; and
    /// [`FrontError::Isa`] at offset 0 when the lane conditions outgrow the
    /// store or do not settle.
    pub fn of(
        program: &Program,
        wide: &BTreeSet<usize>,
        host: &BTreeSet<usize>,
    ) -> Result<Self, FrontError> {
        let mut wide = wide.clone();
        let mut host = host.clone();
        loop {
            let form = Self::formed(program, &wide, &host)?;
            let (more_wide, more_host) =
                kept_with_their_wave(program, &form).map_err(|block| FrontError::Refusal {
                    offset: program.blocks[block].offset,
                    what: UNKEPT,
                })?;
            if more_wide.is_empty() && more_host.is_empty() {
                return Ok(form);
            }
            wide.extend(more_wide);
            host.extend(more_host);
        }
    }

    /// The lane form of `program` with the blocks of `wide` and `host`
    /// branching as [`Self::of`] says, and no others.
    fn formed(
        program: &Program,
        wide: &BTreeSet<usize>,
        host: &BTreeSet<usize>,
    ) -> Result<Self, FrontError> {
        let shape = Shape::of(program, wide, host)?;
        let mut store = Store::new();
        let mut unresolved = BTreeSet::new();
        let mut derived_phis = BTreeSet::new();
        loop {
            store.clear();
            let mut pass = Pass::new(&shape, store, &unresolved, &derived_phis);
            pass.masks_in_order();
            pass.paths()?;
            let (wrong, derived) = pass.check_joins();
            if pass.store.overflowed() {
                return Err(too_large());
            }
            if wrong.is_empty() && derived.is_empty() {
                return pass.finish();
            }
            store = pass.into_store();
            unresolved.extend(wrong);
            derived_phis.extend(derived);
        }
    }

    /// The nodes of its store, the constants included.
    pub fn nodes(&self) -> usize {
        self.store.nodes()
    }

    /// The atoms of its store.
    pub fn atoms(&self) -> usize {
        self.store.atoms()
    }
}

/// The error for a store that ran out of room.
const fn too_large() -> FrontError {
    FrontError::Isa {
        offset: 0,
        reason: "lane conditions too large",
    }
}

/// Where a value is made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Site {
    /// Nowhere the program form says.
    Unknown,
    /// At the entry, as an input.
    Input,
    /// By phi `index` of `block`.
    Phi {
        /// The block.
        block: usize,
        /// The phi.
        index: usize,
    },
    /// By instruction `op` of `block`, into `register`.
    Op {
        /// The block.
        block: usize,
        /// The instruction.
        op: usize,
        /// The register.
        register: Register,
    },
}

/// A block's closing branch on a lane condition or SCC.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Branch {
    /// Taken when EXEC is empty.
    ExecZero,
    /// Taken when it is not.
    ExecNonZero,
    /// Taken when VCC is empty.
    VccZero,
    /// Taken when it is not.
    VccNonZero,
    /// Taken when SCC is clear.
    SccClear,
    /// Taken when it is set.
    SccSet,
}

impl Branch {
    /// The branch `block` closes with, if any.
    fn of(block: &Block) -> Option<Self> {
        if !matches!(block.exit, Exit::Branch { .. }) {
            return None;
        }
        match block.ops.last()?.machine.name() {
            "s_cbranch_execz" => Some(Self::ExecZero),
            "s_cbranch_execnz" => Some(Self::ExecNonZero),
            "s_cbranch_vccz" => Some(Self::VccZero),
            "s_cbranch_vccnz" => Some(Self::VccNonZero),
            "s_cbranch_scc0" => Some(Self::SccClear),
            "s_cbranch_scc1" => Some(Self::SccSet),
            _ => None,
        }
    }
}

/// A function of two masks the scalar unit has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Logic {
    /// Both.
    And,
    /// Either.
    Or,
    /// One but not both.
    Xor,
    /// The first and not the second.
    Andn2,
    /// The first or not the second.
    Orn2,
    /// Not the first and the second.
    Andn1,
    /// Not the first or the second.
    Orn1,
    /// Not both.
    Nand,
    /// Neither.
    Nor,
    /// Both or neither.
    Xnor,
}

impl Logic {
    /// The function an opcode's name token stands for.
    fn of(token: &str) -> Option<Self> {
        Some(match token {
            "and" => Self::And,
            "or" => Self::Or,
            "xor" => Self::Xor,
            "andn2" => Self::Andn2,
            "orn2" => Self::Orn2,
            "andn1" => Self::Andn1,
            "orn1" => Self::Orn1,
            "nand" => Self::Nand,
            "nor" => Self::Nor,
            "xnor" => Self::Xnor,
            _ => return None,
        })
    }

    /// The function of `a` and `b` in `store`.
    fn apply(self, store: &mut Store, a: Node, b: Node) -> Node {
        match self {
            Self::And => store.and(a, b),
            Self::Or => store.or(a, b),
            Self::Xor => store.xor(a, b),
            Self::Andn2 => {
                let not_b = store.not(b);
                store.and(a, not_b)
            }
            Self::Orn2 => {
                let not_b = store.not(b);
                store.or(a, not_b)
            }
            Self::Andn1 => {
                let not_a = store.not(a);
                store.and(not_a, b)
            }
            Self::Orn1 => {
                let not_a = store.not(a);
                store.or(not_a, b)
            }
            Self::Nand => {
                let both = store.and(a, b);
                store.not(both)
            }
            Self::Nor => {
                let either = store.or(a, b);
                store.not(either)
            }
            Self::Xnor => {
                let one = store.xor(a, b);
                store.not(one)
            }
        }
    }
}

/// A scalar operation on whole lane masks: `s_<op>_b64` in a wave of 64
/// lanes, `s_<op>_b32` in one of 32.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MaskOp {
    /// EXEC becomes the function of the source and EXEC; the destination
    /// gets the EXEC before.
    SaveExec(Logic),
    /// The same, the destination getting the new EXEC.
    WriteExec(Logic),
    /// The source.
    Move,
    /// Not the source.
    Not,
    /// The source widened to whole quads.
    WholeQuad,
    /// The first source where SCC is set, else the second.
    Select,
    /// The function of the two sources.
    Logic(Logic),
}

impl MaskOp {
    /// The mask operation `op` is in a wave of 64 lanes when `wave64`.
    fn of(op: &Op, wave64: bool) -> Option<Self> {
        if !matches!(op.machine.encoding, Encoding::Sop1 | Encoding::Sop2) {
            return None;
        }
        let width = if wave64 { "_b64" } else { "_b32" };
        let body = op.machine.name().strip_prefix("s_")?.strip_suffix(width)?;
        if let Some(token) = body.strip_suffix("_saveexec") {
            return Logic::of(token).map(Self::SaveExec);
        }
        if let Some(token) = body.strip_suffix("_wrexec") {
            return Logic::of(token).map(Self::WriteExec);
        }
        match body {
            "mov" => Some(Self::Move),
            "not" => Some(Self::Not),
            "wqm" => Some(Self::WholeQuad),
            "cselect" => Some(Self::Select),
            other => Logic::of(other).map(Self::Logic),
        }
    }

    /// Whether it reads two masks.
    const fn binary(self) -> bool {
        matches!(self, Self::Select | Self::Logic(_))
    }
}

/// What a mask operation writes, as lane booleans.
#[derive(Debug, Clone, Copy, Default)]
struct Outcome {
    /// Its destination's key and mask.
    destination: Option<(Key, Node)>,
    /// The EXEC it leaves, when it writes EXEC.
    exec: Option<(Key, Node)>,
    /// The SCC it writes and the lane boolean that SCC means.
    scc: Option<(Value, Node)>,
}

impl Outcome {
    /// The mask it gives the key `key`.
    fn mask_of(&self, key: Key) -> Option<Node> {
        [self.destination, self.exec]
            .into_iter()
            .flatten()
            .find(|&(known, _)| known == key)
            .map(|(_, node)| node)
    }
}

/// A mask joined at a block's entry.
#[derive(Debug, Clone, Copy)]
struct Join {
    /// The mask's key there.
    key: Key,
    /// The block.
    block: usize,
    /// Its id: the low dword's phi, else the high one's.
    id: Value,
    /// Whether it was taken for derived from EXEC or vector results.
    derived: bool,
    /// The constant it was taken for, for a join to check.
    value: bool,
}

/// What every pass shares: the program, its order and edges, and where
/// each value is made.
struct Shape<'a> {
    /// The program.
    program: &'a Program,
    /// Whether it runs 64 lanes to a wave.
    wave64: bool,
    /// The reachable blocks in reverse postorder.
    order: Vec<usize>,
    /// Each block's place in `order`; `usize::MAX` for one not reached.
    place: Vec<usize>,
    /// Each block's incoming edges in predecessor order: the predecessor,
    /// and whether the edge is its taken one (a jump's counts as taken).
    incoming: Vec<Vec<(usize, bool)>>,
    /// Where each value is made.
    sites: Vec<Site>,
    /// Whether each block's branch is taken by a whole wave.
    wide: Vec<bool>,
    /// The blocks whose branch the whole console wave takes.
    wide_blocks: BTreeSet<usize>,
    /// The other blocks whose branch each host wave takes.
    host_blocks: BTreeSet<usize>,
    /// Each block's closing branch.
    branches: Vec<Option<Branch>>,
}

impl<'a> Shape<'a> {
    /// The shape of `program` with its wide and host-wide blocks.
    fn of(
        program: &'a Program,
        wide: &BTreeSet<usize>,
        host: &BTreeSet<usize>,
    ) -> Result<Self, FrontError> {
        let (order, place) = reverse_postorder(program);
        let dominator = dominators(program, &order, &place);
        for &from in &order {
            let block = &program.blocks[from];
            for to in block.exit.successors() {
                let retreating = place.get(to).is_some_and(|&at| at <= place[from]);
                if retreating && !dominates(&dominator, to, from) {
                    return Err(FrontError::Refusal {
                        offset: block.offset,
                        what: "irreducible control flow",
                    });
                }
            }
        }
        let incoming = program
            .blocks
            .iter()
            .enumerate()
            .map(|(index, block)| edges_into(program, index, block))
            .collect();
        let count = program.blocks.len();
        Ok(Self {
            program,
            wave64: program.wave64,
            order,
            place,
            incoming,
            sites: sites(program),
            wide: (0..count)
                .map(|block| wide.contains(&block) || host.contains(&block))
                .collect(),
            wide_blocks: wide.clone(),
            host_blocks: host.difference(wide).copied().collect(),
            branches: program.blocks.iter().map(Branch::of).collect(),
        })
    }

    /// The dwords of a lane mask.
    const fn mask_dwords(&self) -> u8 {
        if self.wave64 { 2 } else { 1 }
    }

    /// Where `value` is made.
    fn site(&self, value: Value) -> Site {
        self.sites
            .get(value.0 as usize)
            .copied()
            .unwrap_or(Site::Unknown)
    }

    /// The block whose phi makes `value`, if a phi does.
    fn phi_block(&self, value: Value) -> Option<usize> {
        match self.site(value) {
            Site::Phi { block, .. } => Some(block),
            _ => None,
        }
    }

    /// Whether a phi makes `value`.
    fn is_phi(&self, value: Value) -> bool {
        self.phi_block(value).is_some()
    }

    /// `block`'s place in reverse postorder; 0 for one not reached.
    fn rank(&self, block: usize) -> usize {
        self.place
            .get(block)
            .copied()
            .filter(|&at| at != usize::MAX)
            .unwrap_or(0)
    }

    /// The place of the block that makes `value`; 0 for an input.
    fn born(&self, value: Value) -> usize {
        match self.site(value) {
            Site::Phi { block, .. } | Site::Op { block, .. } => self.rank(block),
            Site::Input | Site::Unknown => 0,
        }
    }

    /// Whether `register` is a dword of EXEC.
    const fn is_exec(&self, register: Register) -> bool {
        register.0 == EXEC_LOW.0 || (self.wave64 && register.0 == EXEC_HIGH.0)
    }

    /// Whether `op` reads or writes a dword of EXEC.
    fn touches_exec(&self, op: &Op) -> bool {
        op.reads
            .iter()
            .chain(&op.writes)
            .any(|&(register, _)| self.is_exec(register))
    }

    /// Whether `op` writes a dword of EXEC.
    fn writes_exec(&self, op: &Op) -> bool {
        op.writes
            .iter()
            .any(|&(register, _)| self.is_exec(register))
    }

    /// Whether the instruction making either dword of `key` writes it to
    /// EXEC.
    fn exec_written(&self, key: Key) -> bool {
        [key.0, key.1].into_iter().any(|value| {
            matches!(self.site(value), Site::Op { register, .. }
                if register == EXEC_LOW || register == EXEC_HIGH)
        })
    }

    /// The key of the mask `op` reads from scalar code `code`.
    fn read_key(&self, op: &Op, code: u8) -> Option<Key> {
        let low = read(op, Register::scalar(u16::from(code)))?;
        let high = if self.wave64 {
            read(op, Register::scalar(u16::from(code) + 1))?
        } else {
            low
        };
        Some((low, high))
    }

    /// The key of the mask `op` writes to scalar code `code`.
    fn written_key(&self, op: &Op, code: u8) -> Option<Key> {
        let low = written(op, Register::scalar(u16::from(code)))?;
        let high = if self.wave64 {
            written(op, Register::scalar(u16::from(code) + 1))?
        } else {
            low
        };
        Some((low, high))
    }

    /// The key of the mask `op` reads through `field`, when it is a scalar
    /// range of a mask's width.
    fn source_key(&self, op: &Op, field: Field) -> Option<Key> {
        match field {
            Field::Scalar { code, dwords } if code != NULL && dwords == self.mask_dwords() => {
                self.read_key(op, code)
            }
            _ => None,
        }
    }

    /// The key of the mask `op` writes through `field`, when it is a scalar
    /// range of a mask's width.
    fn destination_key(&self, op: &Op, field: Field) -> Option<Key> {
        match field {
            Field::Scalar { code, dwords } if code != NULL && dwords == self.mask_dwords() => {
                self.written_key(op, code)
            }
            _ => None,
        }
    }

    /// The key EXEC enters the program with, when it is an input.
    fn input_exec(&self) -> Option<Key> {
        let input = |register: Register| {
            self.program
                .inputs
                .iter()
                .find(|&&(known, _)| known == register)
                .map(|&(_, value)| value)
        };
        let low = input(EXEC_LOW)?;
        let high = if self.wave64 { input(EXEC_HIGH)? } else { low };
        Some((low, high))
    }

    /// The block `key` is joined at: the block whose phis make both its
    /// dwords, or one of them.
    fn join_block(&self, key: Key) -> Option<usize> {
        match (self.phi_block(key.0), self.phi_block(key.1)) {
            (Some(low), Some(high)) => (low == high).then_some(low),
            (Some(block), None) | (None, Some(block)) => Some(block),
            (None, None) => None,
        }
    }

    /// The key coming into `block` over its incoming edge `edge` for a key
    /// joined there.
    fn argument(&self, key: Key, block: usize, edge: usize) -> Key {
        let through = |value: Value| match self.site(value) {
            Site::Phi { block: at, index } if at == block => self.program.blocks[block].phis[index]
                .arguments
                .get(edge)
                .copied()
                .unwrap_or(value),
            _ => value,
        };
        let low = through(key.0);
        (low, if self.wave64 { through(key.1) } else { low })
    }

    /// The mask operation making both dwords of `key`, with its block.
    fn mask_op(&self, key: Key) -> Option<(usize, &'a Op, MaskOp)> {
        let Site::Op { block, op, .. } = self.site(key.0) else {
            return None;
        };
        if self.wave64 {
            let Site::Op {
                block: high_block,
                op: high_op,
                ..
            } = self.site(key.1)
            else {
                return None;
            };
            if (high_block, high_op) != (block, op) {
                return None;
            }
        }
        let program: &'a Program = self.program;
        let instruction = program.blocks.get(block)?.ops.get(op)?;
        MaskOp::of(instruction, self.wave64).map(|kind| (block, instruction, kind))
    }

    /// In a wave of 64 lanes, the lanes of the mask `key` when each of its
    /// dwords was moved in from a constant by an `s_mov_b32` of its own, as
    /// the console compiler narrows EXEC a dword at a time inside a
    /// whole-wave section: the null SGPR as 0, an inline integer as its 32
    /// bits, a literal as it is.
    fn moved_lanes(&self, key: Key) -> Option<u64> {
        if !self.wave64 {
            return None;
        }
        let dword = |value: Value| {
            let Site::Op { block, op, .. } = self.site(value) else {
                return None;
            };
            let program: &'a Program = self.program;
            let instruction = program.blocks.get(block)?.ops.get(op)?;
            if instruction.machine.name() != "s_mov_b32" {
                return None;
            }
            match instruction.fields.sources.first().copied().flatten()? {
                Field::Scalar { code: NULL, .. } => Some(0),
                Field::Inline(code @ 128..=192) => Some(u32::from(code - 128)),
                Field::Inline(code @ 193..=208) => Some((192 - i32::from(code)).cast_unsigned()),
                Field::Literal(literal) => Some(literal),
                _ => None,
            }
        };
        let (low, high) = (dword(key.0)?, dword(key.1)?);
        Some((u64::from(high) << 32) | u64::from(low))
    }
}

/// The value `op` reads from `register`.
fn read(op: &Op, register: Register) -> Option<Value> {
    op.reads
        .iter()
        .find(|&&(known, _)| known == register)
        .map(|&(_, value)| value)
}

/// The value `op` leaves in `register`.
fn written(op: &Op, register: Register) -> Option<Value> {
    op.writes
        .iter()
        .rev()
        .find(|&&(known, _)| known == register)
        .map(|&(_, value)| value)
}

/// The edges into `block`, which is block `index` of `program`.
fn edges_into(program: &Program, index: usize, block: &Block) -> Vec<(usize, bool)> {
    block
        .predecessors
        .iter()
        .enumerate()
        .map(|(at, &from)| {
            let taken = match program.blocks.get(from).map(|from| from.exit) {
                Some(Exit::Branch { taken, not_taken }) if taken == index && not_taken == index => {
                    !block.predecessors[..at].contains(&from)
                }
                Some(Exit::Branch { taken, .. }) => taken == index,
                _ => true,
            };
            (from, taken)
        })
        .collect()
}

/// Where each value of `program` is made.
fn sites(program: &Program) -> Vec<Site> {
    let mut sites = vec![Site::Unknown; program.values as usize];
    let mut set = |value: Value, site: Site| {
        if let Some(slot) = sites.get_mut(value.0 as usize) {
            *slot = site;
        }
    };
    for &(_, value) in &program.inputs {
        set(value, Site::Input);
    }
    for (block, code) in program.blocks.iter().enumerate() {
        for (index, phi) in code.phis.iter().enumerate() {
            set(phi.value, Site::Phi { block, index });
        }
        for (op, instruction) in code.ops.iter().enumerate() {
            for &(register, value) in &instruction.writes {
                set(
                    value,
                    Site::Op {
                        block,
                        op,
                        register,
                    },
                );
            }
        }
    }
    sites
}

/// One pass: the masks in order, the paths and the check of the joins,
/// with the store and the caches they fill.
struct Pass<'a> {
    /// What passes share.
    shape: &'a Shape<'a>,
    /// The boolean store.
    store: Store,
    /// The joins earlier passes found wrongly taken for constants, by id.
    unresolved: &'a BTreeSet<Value>,
    /// The phis earlier passes found derived from EXEC or vector results.
    derived_phis: &'a BTreeSet<Value>,
    /// The masks derived from EXEC or vector results, by key.
    derived: FastMap<Key, Node>,
    /// The other masks, by key.
    other: FastMap<Key, Node>,
    /// The keys being made, so that a key met inside its own making stays
    /// opaque.
    open: FastSet<Key>,
    /// Keys met but not made: arguments over back edges and carries read.
    seen: Vec<Key>,
    /// The SCC values that mean a lane boolean, with it.
    lane_scc: FastMap<Value, Node>,
    /// Of those, the ones set when it holds in every lane, not in some.
    every: FastSet<Value>,
    /// The joins taken for constants, to check.
    constants: Vec<Join>,
    /// The joins made phi atoms.
    phis: Vec<Join>,
    /// The ids in `phis`.
    joined: FastSet<Value>,
    /// What holds entering each block over the edges from blocks before it.
    knowledge: Vec<Node>,
    /// Each block's branch condition.
    conditions: Vec<Option<Node>>,
    /// When the console takes each block's branch.
    decisions: Vec<Option<Decision>>,
    /// EXEC at each instruction that reads it.
    exec_at: Vec<Vec<Option<Node>>>,
    /// The masks set only in lanes whose EXEC bit was set where written,
    /// by low dword.
    active: FastSet<Value>,
    /// What holds entering each block over every edge.
    paths: Vec<Node>,
    /// EXEC at the instruction being stepped, when known.
    exec: Option<Node>,
}

impl<'a> Pass<'a> {
    /// A pass over `shape` filling `store`.
    fn new(
        shape: &'a Shape<'a>,
        store: Store,
        unresolved: &'a BTreeSet<Value>,
        derived_phis: &'a BTreeSet<Value>,
    ) -> Self {
        let count = shape.program.blocks.len();
        Self {
            shape,
            store,
            unresolved,
            derived_phis,
            derived: FastMap::default(),
            other: FastMap::default(),
            open: FastSet::default(),
            seen: Vec::new(),
            lane_scc: FastMap::default(),
            every: FastSet::default(),
            constants: Vec::new(),
            phis: Vec::new(),
            joined: FastSet::default(),
            knowledge: vec![Node::FALSE; count],
            conditions: vec![None; count],
            decisions: vec![None; count],
            exec_at: shape
                .program
                .blocks
                .iter()
                .map(|block| vec![None; block.ops.len()])
                .collect(),
            active: FastSet::default(),
            paths: vec![Node::FALSE; count],
            exec: None,
        }
    }

    /// The store, for the next pass.
    fn into_store(self) -> Store {
        self.store
    }

    /// The mask `key` holds, when made already.
    fn cached(&self, key: Key) -> Option<Node> {
        self.derived
            .get(&key)
            .or_else(|| self.other.get(&key))
            .copied()
    }

    /// The masks of the program in reverse postorder: EXEC at each
    /// instruction that reads it, every mask the instructions make, and
    /// each block's branch condition.
    fn masks_in_order(&mut self) {
        let shape = self.shape;
        if let Some(key) = shape.input_exec() {
            self.derived.insert(key, Node::TRUE);
            self.active.insert(key.0);
        }
        for (rank, &block) in shape.order.iter().enumerate() {
            self.knowledge[block] = if rank == 0 {
                Node::TRUE
            } else {
                self.entry_knowledge(block)
            };
            let code = &shape.program.blocks[block];
            for phi in &code.phis {
                if phi.register == EXEC_LOW {
                    self.active.insert(phi.value);
                }
            }
            self.exec = None;
            for (index, op) in code.ops.iter().enumerate() {
                if let Some(key) = shape.read_key(op, EXEC) {
                    let exec = self.mask(key);
                    self.exec_at[block][index] = Some(exec);
                    self.exec = Some(exec);
                }
                self.step(block, op);
                if shape.writes_exec(op) {
                    self.exec = shape.written_key(op, EXEC).and_then(|key| self.cached(key));
                }
            }
            self.close(block);
        }
    }

    /// What holds entering `block` over the edges from blocks before it.
    fn entry_knowledge(&mut self, block: usize) -> Node {
        let shape = self.shape;
        let here = shape.place[block];
        let mut knowledge = Node::FALSE;
        for &(from, taken) in &shape.incoming[block] {
            if shape.place[from] < here {
                let edge = self.edge(self.knowledge[from], from, taken);
                knowledge = self.store.or(knowledge, edge);
            }
        }
        knowledge
    }

    /// What holds after leaving `block`, where `knowledge` held, over its
    /// taken edge or the other: a wide block's branch tells a lane nothing
    /// about itself.
    fn edge(&mut self, knowledge: Node, block: usize, taken: bool) -> Node {
        if self.shape.wide[block] {
            return knowledge;
        }
        match self.conditions[block] {
            Some(condition) if taken => self.store.and(knowledge, condition),
            Some(condition) => {
                let not = self.store.not(condition);
                self.store.and(knowledge, not)
            }
            None => knowledge,
        }
    }

    /// Records the lane condition of `block`'s closing branch and when the
    /// console takes it.
    fn close(&mut self, block: usize) {
        let shape = self.shape;
        let Some(branch) = shape.branches[block] else {
            return;
        };
        let Some(last) = shape.program.blocks[block].ops.last() else {
            return;
        };
        let exec = self.exec.unwrap_or(Node::TRUE);
        let (condition, decision) = match branch {
            Branch::ExecZero => (self.store.not(exec), Some(Decision::All)),
            Branch::ExecNonZero => (exec, Some(Decision::Any)),
            Branch::VccZero | Branch::VccNonZero => {
                let any = match shape.read_key(last, VCC).and_then(|key| self.cached(key)) {
                    Some(vcc) => self.store.and(vcc, exec),
                    None => Node::FALSE,
                };
                if branch == Branch::VccNonZero {
                    (any, Some(Decision::Any))
                } else {
                    (self.store.not(any), Some(Decision::All))
                }
            }
            Branch::SccClear | Branch::SccSet => {
                let Some(scc) = read(last, Register::SCC) else {
                    return;
                };
                let lane = self.lane_scc.get(&scc).copied();
                let set = match lane {
                    Some(node) => node,
                    None => self.uniform(scc),
                };
                let decision = lane.map(|_| {
                    if self.every.contains(&scc) == (branch == Branch::SccClear) {
                        Decision::Any
                    } else {
                        Decision::All
                    }
                });
                if branch == Branch::SccSet {
                    (set, decision)
                } else {
                    (self.store.not(set), decision)
                }
            }
        };
        self.conditions[block] = Some(condition);
        self.decisions[block] = decision;
    }

    /// The atom of the SCC value `scc`, the same in every lane.
    fn uniform(&mut self, scc: Value) -> Node {
        let born = self.shape.born(scc);
        self.store.atom(Atom::Uniform(scc), born)
    }

    /// The atom of a mask not followed, named by its low dword.
    fn opaque(&mut self, key: Key) -> Node {
        let born = self.shape.born(key.0);
        self.store.atom(Atom::Opaque(key.0), born)
    }

    /// The mask `key` holds: made once and kept with the derived masks or
    /// the others.
    fn mask(&mut self, key: Key) -> Node {
        if let Some(node) = self.cached(key) {
            return node;
        }
        if !self.open.insert(key) {
            return self.opaque(key);
        }
        let shape = self.shape;
        let (node, derived) = if let Some(block) = shape.join_block(key) {
            self.join(key, block)
        } else {
            let made = shape.mask_op(key).and_then(|(block, op, kind)| {
                self.operate(block, op, kind)
                    .and_then(|outcome| outcome.mask_of(key))
            });
            let node = match (made, shape.moved_lanes(key)) {
                (Some(node), _) => node,
                (None, Some(lanes)) => self.constant(lanes),
                (None, None) => self.opaque(key),
            };
            (node, shape.exec_written(key))
        };
        self.open.remove(&key);
        if derived {
            self.derived.insert(key, node);
        } else {
            self.other.insert(key, node);
        }
        node
    }

    /// The mask `key`, joined at `block`, holds and whether it is derived:
    /// the one mask every edge brings when every edge comes from before the
    /// block, a constant every edge from before brings as far as a lane
    /// there can tell (kept to check once the paths are known), else the
    /// join's own atom.
    fn join(&mut self, key: Key, block: usize) -> (Node, bool) {
        let shape = self.shape;
        let id = if shape.is_phi(key.0) { key.0 } else { key.1 };
        let here = shape.place[block];
        let mut forward = Vec::new();
        let mut all_forward = true;
        for (edge, &(from, taken)) in shape.incoming[block].iter().enumerate() {
            let argument = shape.argument(key, block, edge);
            if shape.place[from] < here {
                let mask = self.mask(argument);
                let derived = self.derived.contains_key(&argument);
                let knowledge = self.edge(self.knowledge[from], from, taken);
                forward.push((mask, knowledge, derived));
            } else {
                all_forward = false;
                self.seen.push(argument);
            }
        }
        let derived =
            self.derived_phis.contains(&id) || forward.iter().any(|&(_, _, derived)| derived);
        if all_forward
            && let Some(&(first, _, _)) = forward.first()
            && forward.iter().all(|&(mask, _, _)| mask == first)
        {
            return (first, derived);
        }
        if !self.unresolved.contains(&id) {
            let value = if forward
                .iter()
                .all(|&(mask, knowledge, _)| self.store.implies(knowledge, mask))
            {
                Some(true)
            } else if forward.iter().all(|&(mask, knowledge, _)| {
                let not = self.store.not(mask);
                self.store.implies(knowledge, not)
            }) {
                Some(false)
            } else {
                None
            };
            if let Some(value) = value {
                self.constants.push(Join {
                    key,
                    block,
                    id,
                    derived,
                    value,
                });
                return (if value { Node::TRUE } else { Node::FALSE }, derived);
            }
        }
        let atom = self.store.atom(Atom::Join(id), shape.rank(block));
        if self.joined.insert(id) {
            self.phis.push(Join {
                key,
                block,
                id,
                derived,
                value: false,
            });
        }
        (atom, derived)
    }

    /// The mask the operand `field` of `op` is, when it can be one.
    fn operand(&mut self, op: &Op, field: Field) -> Option<Node> {
        let value = match field {
            Field::Scalar { code: NULL, .. } => 0,
            Field::Scalar { .. } => {
                let key = self.shape.source_key(op, field)?;
                return Some(self.mask(key));
            }
            Field::Inline(code @ 128..=192) => u64::from(code - 128),
            Field::Inline(code @ 193..=208) => (192 - i64::from(code)).cast_unsigned(),
            Field::Literal(literal) => u64::from(literal),
            _ => return None,
        };
        Some(self.constant(value))
    }

    /// The mask of the constant `value`.
    fn constant(&mut self, value: u64) -> Node {
        let every = if self.shape.wave64 {
            u64::MAX
        } else {
            u64::from(u32::MAX)
        };
        match value & every {
            0 => Node::FALSE,
            all if all == every => Node::TRUE,
            other => self.store.atom(Atom::Constant(other), 0),
        }
    }

    /// What the mask operation `op` of kind `kind` in `block` writes, its
    /// operands' masks made as needed; `None` for an operand that cannot
    /// be a mask.
    fn operate(&mut self, block: usize, op: &Op, kind: MaskOp) -> Option<Outcome> {
        let shape = self.shape;
        let first = self.operand(op, op.fields.sources[0]?)?;
        let second = if kind.binary() {
            self.operand(op, op.fields.sources[1]?)?
        } else {
            Node::FALSE
        };
        let destination = op
            .fields
            .destination
            .and_then(|field| shape.destination_key(op, field));
        let exec_key = shape.written_key(op, EXEC);
        let (result, exec, scc) = match kind {
            MaskOp::SaveExec(logic) | MaskOp::WriteExec(logic) => {
                let old = self.mask(shape.read_key(op, EXEC)?);
                let new = logic.apply(&mut self.store, first, old);
                let kept = if matches!(kind, MaskOp::SaveExec(_)) {
                    old
                } else {
                    new
                };
                (kept, Some(new), Some(new))
            }
            MaskOp::Move => (first, None, None),
            MaskOp::Not => {
                let result = self.store.not(first);
                (result, None, Some(result))
            }
            MaskOp::WholeQuad => {
                let quad = self
                    .store
                    .atom(Atom::Quad(destination?.0), shape.rank(block));
                let result = self.store.or(first, quad);
                (result, None, Some(result))
            }
            MaskOp::Select => {
                let condition = read(op, Register::SCC)?;
                let result = if self.loop_left_empty(condition) {
                    second
                } else {
                    let set = self.uniform(condition);
                    self.store.ite(set, first, second)
                };
                (result, None, None)
            }
            MaskOp::Logic(logic) => {
                let result = logic.apply(&mut self.store, first, second);
                (result, None, Some(result))
            }
        };
        let exec = match exec {
            Some(node) => exec_key.map(|key| (key, node)),
            None => destination
                .filter(|&key| Some(key) == exec_key)
                .map(|key| (key, result)),
        };
        Some(Outcome {
            destination: destination.map(|key| (key, result)),
            exec,
            scc: written(op, Register::SCC).zip(scc),
        })
    }

    /// Whether the SCC value `scc` is clear wherever it is read: the
    /// instruction just before a block's closing `s_cbranch_execnz` back
    /// into a loop wrote it with EXEC, and the branch reads that EXEC, so
    /// the wave leaves the loop with EXEC empty and SCC clear.
    fn loop_left_empty(&self, scc: Value) -> bool {
        let shape = self.shape;
        let Site::Op { block, op, .. } = shape.site(scc) else {
            return false;
        };
        let code = &shape.program.blocks[block];
        let Exit::Branch { taken, .. } = code.exit else {
            return false;
        };
        let back = shape
            .place
            .get(taken)
            .is_some_and(|&at| at <= shape.place[block]);
        if op + 2 != code.ops.len() || shape.branches[block] != Some(Branch::ExecNonZero) || !back {
            return false;
        }
        let exec = shape.written_key(&code.ops[op], EXEC);
        exec.is_some() && shape.read_key(&code.ops[op + 1], EXEC) == exec
    }

    /// Records the masks `op` of `block` makes.
    fn step(&mut self, block: usize, op: &Op) {
        match op.machine.encoding {
            Encoding::Sop1 | Encoding::Sop2 | Encoding::Sopc | Encoding::Sopk => {
                self.step_scalar(block, op);
            }
            Encoding::Vop1 | Encoding::Vop2 | Encoding::Vopc | Encoding::Vop3 | Encoding::Vop3p => {
                self.step_vector(block, op);
            }
            _ => {}
        }
    }

    /// Records the masks a scalar instruction makes when it takes a derived
    /// mask or touches EXEC: a mask operation's destination, EXEC and SCC,
    /// a compare of masks' SCC and a count of a mask's lanes' SCC.
    fn step_scalar(&mut self, block: usize, op: &Op) {
        let shape = self.shape;
        let mut takes = false;
        for field in op.fields.sources() {
            let Some(key) = shape.source_key(op, field) else {
                continue;
            };
            if self.derived.contains_key(&key) {
                takes = true;
            } else if shape.is_phi(key.0) || shape.is_phi(key.1) {
                self.mask(key);
                takes |= self.derived.contains_key(&key);
            }
        }
        if !takes && !shape.touches_exec(op) {
            return;
        }
        if let Some(kind) = MaskOp::of(op, shape.wave64) {
            if let Some(outcome) = self.operate(block, op, kind) {
                self.record(outcome);
            }
        } else if takes {
            self.compare(op);
            self.count(op);
        }
    }

    /// Records a mask operation's outcome as derived: the destination
    /// active when it is EXEC or within EXEC, EXEC active, and the lane
    /// boolean its SCC means.
    fn record(&mut self, outcome: Outcome) {
        let current = self.exec.unwrap_or(Node::TRUE);
        if let Some((key, node)) = outcome.destination {
            self.derived.insert(key, node);
            let is_exec = outcome.exec.is_some_and(|(exec, _)| exec == key);
            if is_exec || self.store.implies(node, current) {
                self.active.insert(key.0);
            }
        }
        if let Some((key, node)) = outcome.exec {
            self.derived.insert(key, node);
            self.active.insert(key.0);
        }
        if let Some((scc, node)) = outcome.scc {
            self.lane_scc.insert(scc, node);
        }
    }

    /// Records the SCC of an equality compare of two masks: set when every
    /// lane's bits agree, or for the inequality when some lane's differ.
    fn compare(&mut self, op: &Op) {
        let equal = match (op.machine.name(), self.shape.wave64) {
            ("s_cmp_eq_u64", true) | ("s_cmp_eq_u32", false) => true,
            ("s_cmp_lg_u64", true) | ("s_cmp_lg_u32", false) => false,
            _ => return,
        };
        let (Some(first), Some(second), Some(scc)) = (
            op.fields.sources[0],
            op.fields.sources[1],
            written(op, Register::SCC),
        ) else {
            return;
        };
        let Some(a) = self.operand(op, first) else {
            return;
        };
        let Some(b) = self.operand(op, second) else {
            return;
        };
        let differ = self.store.xor(a, b);
        if equal {
            let same = self.store.not(differ);
            self.lane_scc.insert(scc, same);
            self.every.insert(scc);
        } else {
            self.lane_scc.insert(scc, differ);
        }
    }

    /// Records the SCC of a count of a derived mask's lanes when, as far as
    /// EXEC tells, the mask depends on SCCs alone: set where the mask is.
    fn count(&mut self, op: &Op) {
        let shape = self.shape;
        let counts = matches!(
            (op.machine.name(), shape.wave64),
            ("s_bcnt1_i32_b64", true) | ("s_bcnt1_i32_b32", false)
        );
        if !counts {
            return;
        }
        let Some(key) = op.fields.sources[0].and_then(|field| shape.source_key(op, field)) else {
            return;
        };
        let (Some(&mask), Some(scc)) = (self.derived.get(&key), written(op, Register::SCC)) else {
            return;
        };
        let exec = self.exec.unwrap_or(Node::TRUE);
        let own = self.store.given(mask, exec);
        let uniform =
            self.store.support(own).into_iter().all(|variable| {
                matches!(self.store.atom_of(variable), Some((Atom::Uniform(_), _)))
            });
        if self.store.implies(mask, exec) && uniform {
            self.lane_scc.insert(scc, own);
        }
    }

    /// Records the masks a vector instruction makes or reads: a compare's
    /// or carry's lane atom within EXEC, active, and the masks a select or
    /// carry-in reads.
    fn step_vector(&mut self, block: usize, op: &Op) {
        let shape = self.shape;
        let name = op.machine.name();
        let carry_in = name.contains("_co_ci_");
        if name == "v_cndmask_b32" || carry_in {
            let key = op.fields.sources[2].and_then(|field| shape.source_key(op, field));
            match key {
                Some(key) if carry_in => self.seen.push(key),
                Some(key) => {
                    self.mask(key);
                }
                None => {}
            }
        }
        if name.starts_with("v_div_fmas_")
            && let Some(key) = shape.read_key(op, VCC)
        {
            self.mask(key);
        }
        let exec = self.exec.unwrap_or(Node::TRUE);
        let compare = if name.starts_with("v_cmpx") {
            shape.written_key(op, EXEC)
        } else if name.starts_with("v_cmp") {
            op.fields
                .destination
                .and_then(|field| shape.destination_key(op, field))
        } else {
            None
        };
        let carry = op
            .fields
            .carry
            .and_then(|field| shape.destination_key(op, field));
        for key in [compare, carry].into_iter().flatten() {
            let lane = self.store.atom(Atom::Lane(key.0), shape.rank(block));
            let node = self.store.and(lane, exec);
            self.derived.insert(key, node);
            self.active.insert(key.0);
        }
    }

    /// What holds entering each block over every path: the entry's every
    /// lane, then rounds over the blocks in order until nothing changes,
    /// forgetting over a back edge what the loop makes again.
    fn paths(&mut self) -> Result<(), FrontError> {
        let shape = self.shape;
        if let Some(&entry) = shape.order.first() {
            self.paths[entry] = Node::TRUE;
        }
        for _ in 0..PATH_ROUNDS {
            let mut changed = false;
            for &block in shape.order.iter().skip(1) {
                let here = shape.place[block];
                let mut knowledge = Node::FALSE;
                for &(from, taken) in &shape.incoming[block] {
                    let mut edge = self.edge(self.paths[from], from, taken);
                    if shape.place[from] >= here {
                        edge = self.store.forget(edge, here);
                    }
                    knowledge = self.store.or(knowledge, edge);
                }
                if knowledge != self.paths[block] {
                    self.paths[block] = knowledge;
                    changed = true;
                }
            }
            if self.store.overflowed() {
                return Err(too_large());
            }
            if !changed {
                return Ok(());
            }
        }
        Err(FrontError::Isa {
            offset: 0,
            reason: "lane conditions do not settle",
        })
    }

    /// Checks the joins with the paths known: the ones taken for constants
    /// that some edge contradicts, and the ones some argument shows derived
    /// though they were not taken for it. Making a mask can add joins, so
    /// both lists are run until neither grows.
    fn check_joins(&mut self) -> (Vec<Value>, Vec<Value>) {
        let mut wrong = Vec::new();
        let mut found = Vec::new();
        let mut reported = FastSet::default();
        let (mut constant, mut phi) = (0, 0);
        while constant < self.constants.len() || phi < self.phis.len() {
            while let Some(&join) = self.constants.get(constant) {
                constant += 1;
                if !self.holds(join) {
                    wrong.push(join.id);
                }
                self.derives(join, &mut reported, &mut found);
            }
            while let Some(&join) = self.phis.get(phi) {
                phi += 1;
                self.derives(join, &mut reported, &mut found);
            }
        }
        (wrong, found)
    }

    /// Whether every edge into a join taken for a constant brings it, as
    /// far as a lane coming that way can tell.
    fn holds(&mut self, join: Join) -> bool {
        let shape = self.shape;
        for (edge, &(from, taken)) in shape.incoming[join.block].iter().enumerate() {
            let knowledge = self.edge(self.paths[from], from, taken);
            let mask = self.mask(shape.argument(join.key, join.block, edge));
            let target = if join.value {
                mask
            } else {
                self.store.not(mask)
            };
            if !self.store.implies(knowledge, target) {
                return false;
            }
        }
        true
    }

    /// Reports `join` in `found`, once, when it was not taken for derived
    /// and some argument is.
    fn derives(&mut self, join: Join, reported: &mut FastSet<Value>, found: &mut Vec<Value>) {
        if join.derived || self.derived_phis.contains(&join.id) || reported.contains(&join.id) {
            return;
        }
        let shape = self.shape;
        for edge in 0..shape.incoming[join.block].len() {
            let argument = shape.argument(join.key, join.block, edge);
            self.mask(argument);
            if self.derived.contains_key(&argument) {
                reported.insert(join.id);
                found.push(join.id);
                return;
            }
        }
    }

    /// The lane form from a pass that found nothing new.
    fn finish(mut self) -> Result<LaneForm, FrontError> {
        let shape = self.shape;
        let mut joins = BTreeMap::new();
        let mut at = 0;
        while let Some(&join) = self.phis.get(at) {
            at += 1;
            let incoming = self.incoming(join);
            joins.insert(join.id, incoming);
        }
        let count = shape.program.blocks.len();
        let mut guards = Vec::with_capacity(count);
        let mut exits = Vec::with_capacity(count);
        for block in 0..count {
            guards.push(self.guards(block));
            exits.push(self.exit(block));
        }
        let kept = self.marks();
        if self.store.overflowed() {
            return Err(too_large());
        }
        let split = self.split();
        let mut derived: Vec<(Key, Node)> = self.derived.iter().map(|(&k, &n)| (k, n)).collect();
        derived.sort_unstable_by_key(|&(key, _)| key);
        let mut masks = BTreeMap::new();
        let mut pairs = BTreeMap::new();
        let mut highs = BTreeMap::new();
        for (key, node) in derived {
            if !split.contains(&key.0) {
                masks.insert(key.0, node);
            }
            if shape.wave64 {
                pairs.insert(key, node);
                highs.insert(key.1, key.0);
            }
        }
        Ok(LaneForm {
            exits,
            guards,
            masks,
            pairs,
            highs,
            active: self
                .active
                .iter()
                .filter(|low| !split.contains(low))
                .copied()
                .collect(),
            joins,
            wide: shape.wide_blocks.clone(),
            host: shape.host_blocks.clone(),
            decisions: self
                .decisions
                .iter()
                .enumerate()
                .filter_map(|(block, decision)| decision.map(|decision| (block, decision)))
                .collect(),
            some_lane: self
                .lane_scc
                .iter()
                .filter(|(scc, _)| !self.every.contains(scc))
                .map(|(&scc, &node)| (scc, node))
                .collect(),
            reach: self.paths,
            marks: kept,
            store: self.store,
        })
    }

    /// Each reached block a stripped form kept a branch it left out in as
    /// its mark, with EXEC at the branch and whether the branch's region
    /// wakes lanes.
    fn marks(&mut self) -> BTreeMap<usize, Mark> {
        let shape = self.shape;
        let mut found = BTreeMap::new();
        for site in left(shape.program) {
            let ops = &shape.program.blocks[site.block].ops;
            let Some(last) = ops.len().checked_sub(1) else {
                continue;
            };
            let Some(exec) = self.exec_at[site.block][last] else {
                continue;
            };
            let known = self.tame(&site, exec);
            let wakes = self.revives(&site, exec, known) || self.hands_on(&site, exec, known);
            found.insert(site.block, Mark { exec, wakes });
        }
        found
    }

    /// What holds of the masks joined inside `site`'s region: such a join
    /// holds only lanes of `stayed` where every edge brings only such
    /// lanes, taking the same of the other joins, for the largest set of
    /// joins for which that holds, found by dropping those that fail.
    fn tame(&mut self, site: &Left, stayed: Node) -> Node {
        let mut tame: Vec<Join> = self
            .phis
            .iter()
            .copied()
            .filter(|join| site.region[join.block])
            .collect();
        loop {
            let mut known = Node::TRUE;
            for join in &tame {
                let atom = self
                    .store
                    .atom(Atom::Join(join.id), self.shape.rank(join.block));
                let not = self.store.not(atom);
                let within = self.store.or(not, stayed);
                known = self.store.and(known, within);
            }
            let before = tame.len();
            let mut kept = Vec::with_capacity(before);
            for join in tame {
                if self.brings_only(join, stayed, known) {
                    kept.push(join);
                }
            }
            tame = kept;
            if tame.len() == before {
                return known;
            }
        }
    }

    /// Whether every edge into `join` brings only lanes of `stayed`, as far
    /// as a lane coming that way can tell and `known` says.
    fn brings_only(&mut self, join: Join, stayed: Node, known: Node) -> bool {
        let shape = self.shape;
        for (edge, &(from, taken)) in shape.incoming[join.block].iter().enumerate() {
            let mask = self.mask(shape.argument(join.key, join.block, edge));
            let knowledge = self.edge(self.paths[from], from, taken);
            let brought = self.store.and(mask, knowledge);
            let brought = self.store.and(brought, known);
            if !self.store.implies(brought, stayed) {
                return false;
            }
        }
        true
    }

    /// Whether an instruction of `site`'s region outside a whole-wave
    /// section may run a lane out of `stayed`, as far as entering its
    /// block and `known` tell.
    fn revives(&mut self, site: &Left, stayed: Node, known: Node) -> bool {
        let shape = self.shape;
        for block in 0..shape.program.blocks.len() {
            if !site.region[block] || shape.place[block] == usize::MAX {
                continue;
            }
            let ops = &shape.program.blocks[block].ops;
            let mut place = 0;
            while place < ops.len() {
                if let Some(end) = section_end_in(ops, place) {
                    place = end;
                    continue;
                }
                if let Some(exec) = self.exec_at[block][place] {
                    let runs = self.store.and(exec, self.paths[block]);
                    let runs = self.store.and(runs, known);
                    if !self.store.implies(runs, stayed) {
                        return true;
                    }
                }
                place += 1;
            }
        }
        false
    }

    /// Whether `site`'s region may hand on an EXEC with lanes out of
    /// `stayed`: joined after the region from one of its blocks, or written
    /// in it and read after it, as far as `known` tells.
    fn hands_on(&mut self, site: &Left, stayed: Node, known: Node) -> bool {
        let shape = self.shape;
        let program = shape.program;
        let mut handed: Vec<(Key, Node)> = Vec::new();
        for (target, block) in program.blocks.iter().enumerate() {
            if site.region[target] || shape.place[target] == usize::MAX {
                continue;
            }
            let joined = |register: Register, edge: usize| {
                block
                    .phis
                    .iter()
                    .find(|phi| phi.register == register)
                    .and_then(|phi| phi.arguments.get(edge).copied())
            };
            for (edge, &(from, taken)) in shape.incoming[target].iter().enumerate() {
                if !site.region[from] {
                    continue;
                }
                let Some(low) = joined(EXEC_LOW, edge) else {
                    continue;
                };
                let high = if shape.wave64 {
                    joined(EXEC_HIGH, edge).unwrap_or(low)
                } else {
                    low
                };
                let knowledge = self.edge(self.paths[from], from, taken);
                handed.push(((low, high), knowledge));
            }
            for op in &block.ops {
                let Some(key) = shape.read_key(op, EXEC) else {
                    continue;
                };
                let made = match shape.site(key.0) {
                    Site::Op { block, .. } | Site::Phi { block, .. } => Some(block),
                    Site::Input | Site::Unknown => None,
                };
                if made.is_some_and(|at| site.region[at]) {
                    handed.push((key, Node::TRUE));
                }
            }
        }
        for (key, edge) in handed {
            let Some(mask) = self.cached(key) else {
                continue;
            };
            let lanes = self.store.and(mask, edge);
            let lanes = self.store.and(lanes, known);
            if !self.store.implies(lanes, stayed) {
                return true;
            }
        }
        false
    }

    /// What a phi atom's join brings over each edge, as far as a lane
    /// coming that way can tell.
    fn incoming(&mut self, join: Join) -> Vec<Node> {
        let shape = self.shape;
        let mut incoming = Vec::new();
        for (edge, &(from, taken)) in shape.incoming[join.block].iter().enumerate() {
            let mask = self.mask(shape.argument(join.key, join.block, edge));
            let knowledge = self.edge(self.paths[from], from, taken);
            incoming.push(self.store.given(mask, knowledge));
        }
        incoming
    }

    /// The guards of `block`'s instructions: none for scalar ones and ones
    /// that do not read EXEC, none where entering the block implies EXEC,
    /// else EXEC as far as entering tells. A run under one EXEC node shares
    /// one guard.
    fn guards(&mut self, block: usize) -> Vec<Option<Node>> {
        let shape = self.shape;
        let reach = self.paths[block];
        let ops = &shape.program.blocks[block].ops;
        let mut last: Option<(Node, Option<Node>)> = None;
        let mut guards = Vec::with_capacity(ops.len());
        for (index, op) in ops.iter().enumerate() {
            let scalar = matches!(
                op.machine.encoding,
                Encoding::Sop1
                    | Encoding::Sop2
                    | Encoding::Sopc
                    | Encoding::Sopk
                    | Encoding::Sopp
                    | Encoding::Smem
            );
            let guard = match self.exec_at[block][index] {
                Some(exec) if !scalar => match last {
                    Some((known, guard)) if known == exec => guard,
                    _ => {
                        let guard = if self.store.implies(reach, exec) {
                            None
                        } else {
                            Some(self.store.given(exec, reach))
                        };
                        last = Some((exec, guard));
                        guard
                    }
                },
                _ => None,
            };
            guards.push(guard);
        }
        guards
    }

    /// `block`'s lane exit: a branch taken where its condition holds, as
    /// far as entering the block tells.
    fn exit(&mut self, block: usize) -> LaneExit {
        match self.shape.program.blocks[block].exit {
            Exit::End => LaneExit::End,
            Exit::Jump(to) => LaneExit::Jump(to),
            Exit::Indirect => LaneExit::Indirect,
            Exit::Branch { taken, not_taken } => {
                let condition = self.conditions[block].unwrap_or(Node::FALSE);
                LaneExit::Branch {
                    when: self.store.given(condition, self.paths[block]),
                    taken,
                    not_taken,
                }
            }
        }
    }

    /// The low dwords met with two different high dwords, which alone do
    /// not name a mask.
    fn split(&self) -> FastSet<Value> {
        let mut highs: FastMap<Value, Value> = FastMap::default();
        let mut split = FastSet::default();
        for &(low, high) in self
            .derived
            .keys()
            .chain(self.other.keys())
            .chain(&self.seen)
        {
            if *highs.entry(low).or_insert(high) != high {
                split.insert(low);
            }
        }
        split
    }
}
