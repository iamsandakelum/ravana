//! The checks of the structures' memory:
//! - each walk starts from its listed view: in the 64-bit form the node
//!   test's node address, in the 32-bit form its descriptor's base, comes
//!   from the view load's words;
//! - every memory access in the code kept (outside the walks, and the
//!   bodies) whose address comes from a structure view, a node pointer a
//!   walk leaves, a candidate's node pointer or a loaded base is a listed
//!   load, from its own walk's view or pointers;
//! - a node pointer's value is read only by the status test, by address
//!   arithmetic, by a compare of its three low bits, its node's kind, below
//!   4 (a triangle, as every pointer a walk leaves and the query's values
//!   are), and by compares whose results only choose between values;
//! - a field load whose value has bits the query does not give is used only
//!   by an AND with a constant, a right shift by a constant or a bit-field
//!   extract of constants that drops them, or by an add or subtract whose
//!   result's uses drop every bit from the lowest of them up.
//!
//! Values are followed through joins and the data operands of ALU
//! instructions; a compare's result and a select's condition carry nothing,
//! and a walk, taken as its query, passes on what enters E in a register it
//! does not give as an output.

use std::collections::{BTreeMap, BTreeSet};

use super::checks::{
    Range, block_at, body_value_at_j, constant, data_sources, is_vector_alu, op_at, operand_reads,
    plain, reads_of, registers_of, status_test, unique_op,
};
use super::lanes::{Lanes, TOO_LARGE};
use super::{Listed, Meaning, NodeField, Walk};
use crate::front::graph::reverse_postorder;
use crate::front::ir::{Block, Op, Program, Value};
use crate::hash::{FastMap, FastSet};
use crate::isa::Encoding;
use crate::isa::effects::Register;
use crate::isa::fields::Field;
use crate::lanes::bdd::Node;

/// The steps a reason's trail names at most.
const TRAIL: usize = 32;

/// A listed load: of a structure's root, or of a field of the committed
/// hit after X or of the candidate inside a body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Loaded {
    /// A root pointer.
    Root,
    /// A committed hit's field.
    Committed(NodeField),
    /// A candidate's field.
    Candidate(NodeField),
}

impl Loaded {
    /// The field it loads; none for a root.
    const fn field(self) -> Option<NodeField> {
        match self {
            Self::Root => None,
            Self::Committed(field) | Self::Candidate(field) => Some(field),
        }
    }
}

/// A listed load where the checks found it: its walk, what it loads, its
/// block and place.
type Found = (usize, Loaded, usize, usize);

/// One step of following `tainted` forward through `block`: joins, then
/// ALU results by [`data_sources`]; whether anything was added.
fn follow(block: &Block, tainted: &mut FastSet<Value>) -> bool {
    let mut changed = false;
    for phi in &block.phis {
        if !tainted.contains(&phi.value)
            && phi
                .arguments
                .iter()
                .any(|argument| tainted.contains(argument))
        {
            tainted.insert(phi.value);
            changed = true;
        }
    }
    for op in &block.ops {
        let Some(data) = data_sources(op) else {
            continue;
        };
        if op
            .reads
            .iter()
            .any(|(register, value)| data.contains(register) && tainted.contains(value))
        {
            for &(_, value) in &op.writes {
                changed |= tainted.insert(value);
            }
        }
    }
    changed
}

/// The values the view load at `offset` writes: its descriptor's dwords.
fn view_words(program: &Program, offset: u32) -> Result<FastSet<Value>, String> {
    let (_, view) = op_at(program, offset)
        .ok_or_else(|| format!("no instruction at the view load {offset:#x}"))?;
    if view.machine.name() != "s_load_dwordx4" {
        return Err(format!(
            "the view load at {offset:#x} is not s_load_dwordx4"
        ));
    }
    Ok(view.writes.iter().map(|&(_, value)| value).collect())
}

/// The listed loads of a program's walks: offset, walk and what it loads.
fn listed_loads(walks: &[Walk]) -> Vec<(u32, usize, Loaded)> {
    let mut out = Vec::new();
    for (place, walk) in walks.iter().enumerate() {
        out.extend(
            walk.roots
                .iter()
                .map(|&offset| (offset, place, Loaded::Root)),
        );
        out.extend(
            walk.loads
                .iter()
                .map(|&(offset, field)| (offset, place, Loaded::Committed(field))),
        );
        if let Some(body) = &walk.body {
            out.extend(
                body.loads
                    .iter()
                    .map(|&(offset, field)| (offset, place, Loaded::Candidate(field))),
            );
        }
    }
    out
}

/// The code a replacement keeps, for following values through it:
/// everything outside the walks, and the bodies, each walk taken as its
/// query.
struct Kept<'a> {
    /// The program form.
    program: &'a Program,
    /// The listed walks.
    walks: &'a [Walk],
    /// Each walk's blocks.
    sets: &'a [Vec<bool>],
    /// Each walk's body.
    ranges: &'a [Option<Range>],
    /// The blocks in reverse postorder.
    order: Vec<usize>,
    /// Per block, per instruction: whether it is kept.
    instructions: Vec<Vec<bool>>,
    /// Per block: whether its joins are kept.
    joined: Vec<bool>,
}

impl<'a> Kept<'a> {
    /// The code `program` keeps around its walks `walks`, each walk's
    /// blocks in `sets` and body in `ranges`.
    fn new(
        program: &'a Program,
        walks: &'a [Walk],
        sets: &'a [Vec<bool>],
        ranges: &'a [Option<Range>],
    ) -> Self {
        let (order, _) = reverse_postorder(program);
        let inside = |block: usize| sets.iter().any(|set| set[block]);
        let bodies = || ranges.iter().flatten();
        let instructions = program
            .blocks
            .iter()
            .enumerate()
            .map(|(block, held)| {
                let walked = inside(block);
                (0..held.ops.len())
                    .map(|op| !walked || bodies().any(|range| range.contains(block, op)))
                    .collect()
            })
            .collect();
        let joined = (0..program.blocks.len())
            .map(|block| !inside(block) || bodies().any(|range| range.joins(block)))
            .collect();
        Self {
            program,
            walks,
            sets,
            ranges,
            order,
            instructions,
            joined,
        }
    }

    /// Whether the instruction at place `op` of block `block` is kept.
    fn op(&self, block: usize, op: usize) -> bool {
        self.instructions[block][op]
    }

    /// Whether block `block`'s joins are kept.
    fn joins(&self, block: usize) -> bool {
        self.joined[block]
    }

    /// The kept instructions, by block and place.
    fn ops(&self) -> Vec<(usize, usize)> {
        self.order
            .iter()
            .flat_map(|&block| {
                (0..self.program.blocks[block].ops.len())
                    .filter(move |&op| self.op(block, op))
                    .map(move |op| (block, op))
            })
            .collect()
    }

    /// The values a walk, taken as its query, passes on: each value
    /// entering E from outside in a register the query does not write
    /// reaches every write of that register in the walk, and so does, with a
    /// body, the value the body leaves in it at J. With each, the lanes in
    /// which a value it passes on carries what `of` follows.
    fn through(&self, lanes: &mut Lanes<'_>, of: &FastMap<Value, Node>) -> Vec<(Value, Node)> {
        let mut out = Vec::new();
        for (place, (walk, set)) in self.walks.iter().zip(self.sets).enumerate() {
            let Some(e) = block_at(self.program, walk.entry) else {
                continue;
            };
            let block = &self.program.blocks[e];
            for phi in &block.phis {
                if !walk.meaning(phi.register).is_none_or(Meaning::reads_entry)
                    || walk.candidate(phi.register)
                {
                    continue;
                }
                let mut node = Node::FALSE;
                for (nth, (&from, argument)) in
                    block.predecessors.iter().zip(&phi.arguments).enumerate()
                {
                    if let Some(&carried) = of.get(argument).filter(|_| !set[from]) {
                        let defined = lanes.defs.get(argument).copied();
                        let carried = lanes.carry_forward(carried, e, nth, defined);
                        node = lanes.or(node, carried);
                    }
                }
                if let Some(range) = &self.ranges[place]
                    && let Some(value) = body_value_at_j(self.program, range, phi.register)
                    && let Some(&carried) = of.get(&value)
                {
                    let carried = lanes.forget_walk(carried, place, &[]);
                    node = lanes.or(node, carried);
                }
                if node == Node::FALSE {
                    continue;
                }
                for (inner, held) in self
                    .program
                    .blocks
                    .iter()
                    .enumerate()
                    .filter(|(inner, _)| set[*inner])
                {
                    if !self.joins(inner) {
                        out.extend(
                            held.phis
                                .iter()
                                .filter(|other| other.register == phi.register)
                                .map(|other| (other.value, node)),
                        );
                    }
                    let walked = held
                        .ops
                        .iter()
                        .enumerate()
                        .filter(|(op, _)| !self.op(inner, *op));
                    out.extend(walked.filter_map(|(_, op)| {
                        super::checks::written(op, phi.register).map(|value| (value, node))
                    }));
                }
            }
        }
        out
    }

    /// The lanes in which each value of the kept code comes from `seeds`,
    /// followed forward until nothing changes: through joins, the data
    /// operands of ALU instructions, the old value of a vector register
    /// written under a guard, and the walks.
    fn derive(&self, lanes: &mut Lanes<'_>, seeds: &FastSet<Value>) -> FastMap<Value, Node> {
        let mut of: FastMap<Value, Node> = seeds.iter().map(|&value| (value, Node::TRUE)).collect();
        let mut changed = true;
        while changed && !lanes.overflowed() {
            changed = false;
            for &block in &self.order {
                let held = &self.program.blocks[block];
                if self.joins(block) {
                    for phi in &held.phis {
                        let node = lanes.phi(&of, block, phi);
                        changed |= raise(lanes, &mut of, phi.value, node);
                    }
                }
                for (place, op) in held
                    .ops
                    .iter()
                    .enumerate()
                    .filter(|(place, _)| self.op(block, *place))
                {
                    if !reads_followed(op, &of) {
                        continue;
                    }
                    let new = match data_sources(op) {
                        Some(data) => lanes.sources(&of, op, block, &data),
                        None => Node::FALSE,
                    };
                    for &(register, value) in &op.writes {
                        let node = lanes.written(&of, op, (block, place), register, new);
                        changed |= raise(lanes, &mut of, value, node);
                    }
                }
            }
            for (value, node) in self.through(lanes, &of) {
                changed |= raise(lanes, &mut of, value, node);
            }
        }
        of
    }

    /// Whether the instruction at place `op` of block `block` reads as an
    /// operand a value `of` gives, where some lane can run it so.
    fn reads(
        &self,
        lanes: &mut Lanes<'_>,
        of: &FastMap<Value, Node>,
        block: usize,
        op: usize,
    ) -> bool {
        let held = &self.program.blocks[block].ops[op];
        if !reads_followed(held, of) {
            return false;
        }
        let operands = operand_reads(self.program, held);
        let used = lanes.used(of, held, block, &operands);
        let node = used
            .iter()
            .fold(Node::FALSE, |all, &(_, node)| lanes.or(all, node));
        lanes.runs(block, op, node)
    }
}

/// Whether `op` reads a value `of` follows, which holds only values some
/// lane carries what it follows in: an instruction reading none passes
/// nothing on.
fn reads_followed(op: &Op, of: &FastMap<Value, Node>) -> bool {
    op.reads.iter().any(|(_, value)| of.contains_key(value))
}

/// `of` with the lanes `node` added to `value`'s; whether that changed it.
fn raise(lanes: &mut Lanes<'_>, of: &mut FastMap<Value, Node>, value: Value, node: Node) -> bool {
    if node == Node::FALSE {
        return false;
    }
    let old = of.get(&value).copied().unwrap_or(Node::FALSE);
    let new = lanes.or(old, node);
    if new == old {
        return false;
    }
    of.insert(value, new);
    true
}

/// The values the part of a walk outside its body writes to `registers`.
fn walk_values(
    program: &Program,
    set: &[bool],
    body: Option<&Range>,
    registers: &[Register],
) -> FastSet<Value> {
    let mut out = FastSet::default();
    let ours = |register: Register| registers.contains(&register);
    for (block, held) in program
        .blocks
        .iter()
        .enumerate()
        .filter(|(block, _)| set[*block])
    {
        if body.is_none_or(|range| !range.joins(block)) {
            out.extend(
                held.phis
                    .iter()
                    .filter(|phi| ours(phi.register))
                    .map(|phi| phi.value),
            );
        }
        for (_, op) in held
            .ops
            .iter()
            .enumerate()
            .filter(|(place, _)| body.is_none_or(|range| !range.contains(block, *place)))
        {
            out.extend(
                op.writes
                    .iter()
                    .filter(|(register, _)| ours(*register))
                    .map(|&(_, value)| value),
            );
        }
    }
    out
}

/// Whether `op` reads one of `values` as an operand.
fn reads_any(program: &Program, op: &Op, values: &FastSet<Value>) -> bool {
    let operands = operand_reads(program, op);
    op.reads
        .iter()
        .any(|(register, value)| values.contains(value) && operands.contains(register))
}

/// The registers of `list` holding node pointers: VGPRs, or scalar
/// registers where `scalar`.
fn pointer_registers(list: &[(u8, Meaning)], scalar: bool) -> Vec<Register> {
    list.iter()
        .filter(|(_, meaning)| meaning.pointer())
        .map(|&(code, _)| {
            if scalar {
                Register::scalar(u16::from(code))
            } else {
                super::vector(code)
            }
        })
        .collect()
}

/// The node pointers a program's walks leave and the bases loaded through
/// them, the values the structure memory's checks follow.
struct Pointers {
    /// Per walk: what its part outside its body leaves in its pointer
    /// outputs.
    committed: Vec<FastSet<Value>>,
    /// Per walk: what it leaves in its body's candidate pointer registers.
    candidate: Vec<FastSet<Value>>,
    /// The values of the listed loads of bases.
    bases: FastSet<Value>,
}

/// The values the listed loads in `at` that `pick` takes write.
fn loaded(
    program: &Program,
    at: &BTreeMap<u32, Found>,
    pick: &dyn Fn(usize, Loaded) -> bool,
) -> FastSet<Value> {
    at.values()
        .filter(|&&(walk, what, _, _)| pick(walk, what))
        .filter_map(|&(_, _, block, place)| {
            program.blocks[block].ops[place]
                .writes
                .first()
                .map(|&(_, value)| value)
        })
        .collect()
}

/// The structure memory's checks on `program`, whose walks `listed` lists,
/// each walk's blocks in `sets` and body in `ranges`.
pub(super) fn check(
    listed: &Listed,
    program: &Program,
    lanes: &mut Lanes<'_>,
    sets: &[Vec<bool>],
    ranges: &[Option<Range>],
) -> Result<(), String> {
    let walks = listed.walks;
    let kept = Kept::new(program, walks, sets, ranges);
    let views = walk_views(program, walks, &kept.order)?;
    let at = found_loads(program, walks, sets, ranges)?;
    let pointers = Pointers {
        committed: walks
            .iter()
            .enumerate()
            .map(|(place, walk)| {
                walk_values(
                    program,
                    &sets[place],
                    ranges[place].as_ref(),
                    &pointer_registers(walk.outputs, false),
                )
            })
            .collect(),
        candidate: walks
            .iter()
            .enumerate()
            .map(|(place, walk)| {
                let registers = walk.body.as_ref().map_or_else(Vec::new, |body| {
                    let mut registers = pointer_registers(body.candidates, false);
                    registers.extend(pointer_registers(body.scalars, true));
                    registers
                });
                walk_values(program, &sets[place], ranges[place].as_ref(), &registers)
            })
            .collect(),
        bases: loaded(program, &at, &|_, what| {
            what.field() == Some(NodeField::Base)
        }),
    };
    let mark = lanes.mark();
    unlisted_accesses(program, &kept, lanes, (&views, &pointers), &at)?;
    lanes.rollback(mark);
    load_sources(program, &kept, lanes, (&views, &pointers), &at)?;
    let mark = lanes.mark();
    pointer_uses(program, &kept, lanes, &at, &pointers)?;
    lanes.rollback(mark);
    unknown_bits(program, &kept, lanes, &at)
}

/// Each walk's view words, checked to feed its node test: in the 64-bit
/// form its node address, in the 32-bit form its descriptor's base. What
/// a view load's words reach is followed once, for every walk tracing it.
fn walk_views(
    program: &Program,
    walks: &[Walk],
    order: &[usize],
) -> Result<Vec<FastSet<Value>>, String> {
    let mut views = Vec::new();
    let mut reached: FastMap<u32, FastSet<Value>> = FastMap::default();
    for walk in walks {
        let words = view_words(program, walk.view)?;
        let from = reached.entry(walk.view).or_insert_with(|| {
            let mut from = words.clone();
            while order.iter().fold(false, |changed, &block| {
                follow(&program.blocks[block], &mut from) | changed
            }) {}
            from
        });
        let (_, test) = op_at(program, walk.test).ok_or("the node test is gone")?;
        let memory = test.fields.memory.unwrap_or_default();
        let fed = |register: Register| {
            test.read(register)
                .is_some_and(|value| from.contains(&value))
        };
        let feeds = match walk.bottom {
            None => memory
                .address
                .iter()
                .flatten()
                .flat_map(|&field| registers_of(field))
                .take(2)
                .any(fed),
            Some(_) => memory
                .rsrc
                .map(registers_of)
                .and_then(|registers| registers.first().copied())
                .is_some_and(fed),
        };
        if !feeds {
            return Err(format!(
                "the node test at {:#x} does not take its nodes from the view loaded at {:#x}",
                walk.test, walk.view
            ));
        }
        views.push(words);
    }
    Ok(views)
}

/// The listed loads, each found once where its kind must be: a root
/// outside the walks, a committed field outside the walks, a candidate's
/// field in its walk's body.
fn found_loads(
    program: &Program,
    walks: &[Walk],
    sets: &[Vec<bool>],
    ranges: &[Option<Range>],
) -> Result<BTreeMap<u32, Found>, String> {
    let inside = |block: usize| sets.iter().any(|set| set[block]);
    let mut at: BTreeMap<u32, Found> = BTreeMap::new();
    for (offset, walk, what) in listed_loads(walks) {
        let (block, place) = unique_op(program, offset)
            .ok_or_else(|| format!("no single instruction at the listed load {offset:#x}"))?;
        let load = &program.blocks[block].ops[place];
        let name = load.machine.name();
        let fits = match what {
            Loaded::Root => !inside(block) && matches!(name, "global_load_dword" | "s_load_dword"),
            Loaded::Committed(field) => !inside(block) && name == field.load(),
            Loaded::Candidate(field) => {
                ranges[walk]
                    .as_ref()
                    .is_some_and(|range| range.contains(block, place))
                    && name == field.load()
            }
        };
        if !fits {
            return Err(match what {
                Loaded::Root => format!(
                    "the root load at {offset:#x} is not a global_load_dword or s_load_dword outside the walk"
                ),
                Loaded::Committed(field) => format!(
                    "the field load at {offset:#x} is not a {} outside the walks",
                    field.load()
                ),
                Loaded::Candidate(field) => format!(
                    "the candidate's field load at {offset:#x} is not a {} in its body",
                    field.load()
                ),
            });
        }
        if let Some(field) = what.field()
            && (load.writes.len() != usize::from(field.dwords())
                || load
                    .writes
                    .iter()
                    .any(|&(register, _)| !register.is_vector()))
        {
            return Err(format!(
                "the field load at {offset:#x} writes other than its field's {} VGPRs",
                field.dwords()
            ));
        }
        if at.insert(offset, (walk, what, block, place)).is_some() {
            return Err(format!("the load at {offset:#x} is listed twice"));
        }
    }
    Ok(at)
}

/// Every memory access of the code kept whose address comes from a view
/// or a pointer is a listed load, and no export holds such an address.
fn unlisted_accesses(
    program: &Program,
    kept: &Kept<'_>,
    lanes: &mut Lanes<'_>,
    (views, pointers): (&[FastSet<Value>], &Pointers),
    at: &BTreeMap<u32, Found>,
) -> Result<(), String> {
    let mut seeds: FastSet<Value> = views.iter().flatten().copied().collect();
    seeds.extend(pointers.committed.iter().flatten());
    seeds.extend(pointers.candidate.iter().flatten());
    seeds.extend(pointers.bases.iter());
    let tainted = kept.derive(lanes, &seeds);
    if lanes.overflowed() {
        return Err(String::from(TOO_LARGE));
    }
    for (block, place) in kept.ops() {
        if !kept.reads(lanes, &tainted, block, place) {
            continue;
        }
        let op = &program.blocks[block].ops[place];
        let memory = matches!(
            op.machine.encoding,
            Encoding::Smem
                | Encoding::Flat
                | Encoding::Global
                | Encoding::Scratch
                | Encoding::Mubuf
                | Encoding::Mtbuf
                | Encoding::Mimg
                | Encoding::Ds
        );
        if memory && !at.contains_key(&op.machine.offset) {
            let trail = trail(kept, lanes, &tainted, &seeds, (block, place));
            return Err(format!(
                "an unlisted access at {:#x} ({}) through an address from a structure view or a node pointer: {trail}",
                op.machine.offset,
                op.machine.name()
            ));
        }
        if op.machine.encoding == Encoding::Exp {
            return Err(format!(
                "an export at {:#x} of a structure address",
                op.machine.offset
            ));
        }
    }
    Ok(())
}

/// The way a value `of` follows came to an operand of the instruction at
/// place `op` of block `block`, back to the view or pointer it began at:
/// each step the instruction or join that passed it on, for the reason a
/// program keeps its walks.
fn trail(
    kept: &Kept<'_>,
    lanes: &mut Lanes<'_>,
    of: &FastMap<Value, Node>,
    seeds: &FastSet<Value>,
    (block, op): (usize, usize),
) -> String {
    let program = kept.program;
    let followed = |value: &Value| of.get(value).is_some_and(|&node| node != Node::FALSE);
    let held = &program.blocks[block].ops[op];
    let operands = operand_reads(program, held);
    let Some(&(register, first)) = held
        .reads
        .iter()
        .find(|(register, value)| operands.contains(register) && followed(value))
    else {
        return String::new();
    };
    let mut steps = vec![super::live::named(register)];
    let (mut value, mut seen) = (first, FastSet::default());
    while seen.insert(value) && steps.len() < TRAIL {
        if seeds.contains(&value) {
            steps.push(String::from("a view or pointer"));
            break;
        }
        let Some(&at) = lanes.defs.get(&value) else {
            break;
        };
        let block = &program.blocks[at];
        if let Some(phi) = block.phis.iter().find(|phi| phi.value == value) {
            let mut next = None;
            for (nth, argument) in phi.arguments.iter().enumerate() {
                let Some(&carried) = of.get(argument) else {
                    continue;
                };
                let defined = lanes.defs.get(argument).copied();
                if lanes.carry_forward(carried, at, nth, defined) != Node::FALSE {
                    next = Some(*argument);
                    break;
                }
            }
            steps.push(format!("join {:#x}", block.offset));
            match next {
                Some(argument) => value = argument,
                None => break,
            }
            continue;
        }
        let Some(writer) = block
            .ops
            .iter()
            .find(|op| op.writes.iter().any(|&(_, written)| written == value))
        else {
            break;
        };
        let data = data_sources(writer).unwrap_or_default();
        let source = writer
            .reads
            .iter()
            .find(|(register, read)| data.contains(register) && followed(read))
            .map(|&(_, read)| read);
        let old = writer
            .writes
            .iter()
            .find(|&&(_, written)| written == value)
            .and_then(|&(register, _)| writer.read(register))
            .filter(|read| followed(read));
        let (how, next) = match (source, old) {
            (Some(read), _) => ("", Some(read)),
            (None, Some(read)) => (" kept", Some(read)),
            (None, None) => (" walked", None),
        };
        steps.push(format!("{:#x}{how}", writer.machine.offset));
        match next {
            Some(read) => value = read,
            None => break,
        }
    }
    steps.join(" < ")
}

/// The committed node pointers of the walks of `members` and the bases
/// their listed loads read through them.
fn group_pointers(
    program: &Program,
    pointers: &Pointers,
    at: &BTreeMap<u32, Found>,
    members: &[usize],
) -> FastSet<Value> {
    let mut from: FastSet<Value> = members
        .iter()
        .flat_map(|&member| pointers.committed[member].iter().copied())
        .collect();
    from.extend(loaded(program, at, &|member, loaded| {
        members.contains(&member) && loaded == Loaded::Committed(NodeField::Base)
    }));
    from
}

/// Each listed load takes its address from its own walk: a root from its
/// view, followed outside the walks once for each view load; a field from
/// the pointers of its walk's group and the bases loaded through them, and
/// in no lane from another walk's, whose committed fields its group's
/// registers do not hold; a candidate's field from its walk's candidate
/// pointers. The conditions each group's or walk's loads take are given
/// back after them.
fn load_sources(
    program: &Program,
    kept: &Kept<'_>,
    lanes: &mut Lanes<'_>,
    (views, pointers): (&[FastSet<Value>], &Pointers),
    at: &BTreeMap<u32, Found>,
) -> Result<(), String> {
    let walks = kept.walks;
    let inside = |block: usize| kept.sets.iter().any(|set| set[block]);
    let mut reached: FastMap<u32, FastSet<Value>> = FastMap::default();
    for (&offset, &(walk, what, block, place)) in at {
        if what != Loaded::Root {
            continue;
        }
        let from = reached.entry(walks[walk].view).or_insert_with(|| {
            let mut from = views[walk].clone();
            while kept
                .order
                .iter()
                .filter(|&&block| !inside(block))
                .fold(false, |changed, &block| {
                    follow(&program.blocks[block], &mut from) | changed
                })
            {}
            from
        });
        if !reads_any(program, &program.blocks[block].ops[place], from) {
            return Err(format!(
                "the root load at {offset:#x} does not take its address from its walk's view"
            ));
        }
    }
    let mut groups: Vec<Vec<usize>> = Vec::new();
    for &(walk, what, _, _) in at.values() {
        if let Loaded::Committed(_) = what {
            let mut members = super::group(walks, walk);
            members.sort_unstable();
            if !groups.contains(&members) {
                groups.push(members);
            }
        }
    }
    for members in groups {
        let others: Vec<usize> = (0..walks.len())
            .filter(|other| !members.contains(other))
            .collect();
        let mark = lanes.mark();
        let own = group_pointers(program, pointers, at, &members);
        let own = kept.derive(lanes, &own);
        let foreign = group_pointers(program, pointers, at, &others);
        let foreign = kept.derive(lanes, &foreign);
        for (&offset, &(walk, what, block, place)) in at {
            if !matches!(what, Loaded::Committed(_)) || !members.contains(&walk) {
                continue;
            }
            if kept.reads(lanes, &foreign, block, place) {
                return Err(format!(
                    "the load at {offset:#x} may take its address from the pointers of a walk outside its walk's group"
                ));
            }
            if !kept.reads(lanes, &own, block, place) {
                return Err(format!(
                    "the load at {offset:#x} does not take its address from its walk's committed pointers"
                ));
            }
        }
        lanes.rollback(mark);
    }
    for (walk, candidates) in pointers.candidate.iter().enumerate() {
        let loads: Vec<(u32, usize, usize)> = at
            .iter()
            .filter(|&(_, &(owner, what, _, _))| {
                owner == walk && matches!(what, Loaded::Candidate(_))
            })
            .map(|(&offset, &(_, _, block, place))| (offset, block, place))
            .collect();
        if loads.is_empty() {
            continue;
        }
        let mark = lanes.mark();
        let mut from = candidates.clone();
        from.extend(loaded(program, at, &|member, loaded| {
            member == walk && loaded == Loaded::Candidate(NodeField::Base)
        }));
        let from = kept.derive(lanes, &from);
        for (offset, block, place) in loads {
            if !kept.reads(lanes, &from, block, place) {
                return Err(format!(
                    "the load at {offset:#x} does not take its address from its walk's candidate's pointers"
                ));
            }
        }
        lanes.rollback(mark);
    }
    Ok(())
}

/// Whether `op` is a compare.
fn is_compare(op: &Op) -> bool {
    let name = op.machine.name();
    name.starts_with("v_cmp") || name.starts_with("s_cmp") || name.starts_with("s_bitcmp")
}

/// Whether `register` is the condition `op`, a select, chooses by.
fn select_condition(op: &Op, register: Register) -> bool {
    op.machine.name() == "v_cndmask_b32"
        && data_sources(op).is_some_and(|data| !data.contains(&register))
}

/// The union of the lanes of `all`.
fn union(lanes: &mut Lanes<'_>, all: &[(Register, Node)]) -> Node {
    all.iter()
        .fold(Node::FALSE, |union, &(_, node)| lanes.or(union, node))
}

/// What comes from the node pointers' values: each value made from one
/// with its lanes, those of them that are not the pointer itself, the
/// compare results that only choose, and a pointer's kind.
#[derive(Default)]
struct Derived {
    /// Values made from a pointer.
    made: FastMap<Value, Node>,
    /// Those that are not the pointer itself.
    inexact: FastMap<Value, Node>,
    /// Compare results of a pointer's value.
    chooser: FastMap<Value, Node>,
    /// A pointer's three low bits, its node's kind: below 4, a triangle,
    /// for every pointer a walk leaves and for the query's 1 and 0 alike.
    kinds: FastMap<Value, Node>,
}

impl Derived {
    /// Whether `op` reads a value any of the maps follows.
    fn follows(&self, op: &Op) -> bool {
        [&self.made, &self.inexact, &self.chooser, &self.kinds]
            .into_iter()
            .any(|map| reads_followed(op, map))
    }
}

/// Whether `op` takes the three low bits of `register` alone.
fn kind_bits(op: &Op, register: Register) -> bool {
    let Some(vgpr) = super::vgpr_of(register) else {
        return false;
    };
    let this = Some(Field::Vector {
        register: vgpr,
        dwords: 1,
    });
    let seven = Some(Field::Inline(135));
    let sources = [op.fields.sources[0], op.fields.sources[1]];
    op.machine.name() == "v_and_b32"
        && is_vector_alu(op)
        && plain(op)
        && op.fields.sources[2].is_none()
        && (sources == [seven, this] || sources == [this, seven])
}

/// Whether `op` compares `register` below 4: the kind test, a triangle.
fn below_four(op: &Op, register: Register) -> bool {
    let Some(vgpr) = super::vgpr_of(register) else {
        return false;
    };
    let this = Some(Field::Vector {
        register: vgpr,
        dwords: 1,
    });
    let four = Some(Field::Inline(132));
    let sources = [op.fields.sources[0], op.fields.sources[1]];
    let ordered = match op.machine.name() {
        "v_cmp_gt_u32" | "v_cmpx_gt_u32" => [four, this],
        "v_cmp_lt_u32" | "v_cmpx_lt_u32" => [this, four],
        _ => return false,
    };
    is_vector_alu(op) && plain(op) && op.fields.sources[2].is_none() && sources == ordered
}

/// The values made from `pointers`, followed until nothing changes.
fn follow_pointers(
    program: &Program,
    kept: &Kept<'_>,
    lanes: &mut Lanes<'_>,
    pointers: &Pointers,
) -> Derived {
    let mut found = Derived {
        made: pointers
            .committed
            .iter()
            .chain(&pointers.candidate)
            .flatten()
            .chain(&pointers.bases)
            .map(|&value| (value, Node::TRUE))
            .collect(),
        inexact: pointers
            .bases
            .iter()
            .map(|&value| (value, Node::TRUE))
            .collect(),
        chooser: FastMap::default(),
        kinds: FastMap::default(),
    };
    let mut changed = true;
    while changed && !lanes.overflowed() {
        changed = false;
        for &block in &kept.order {
            let held = &program.blocks[block];
            if kept.joins(block) {
                for phi in &held.phis {
                    for map in [
                        &mut found.made,
                        &mut found.inexact,
                        &mut found.chooser,
                        &mut found.kinds,
                    ] {
                        let node = lanes.phi(map, block, phi);
                        changed |= raise(lanes, map, phi.value, node);
                    }
                }
            }
            for (place, op) in held
                .ops
                .iter()
                .enumerate()
                .filter(|(place, _)| kept.op(block, *place))
            {
                if found.follows(op) {
                    changed |= follow_op(program, lanes, &mut found, op, (block, place));
                }
            }
        }
        for map in [
            &mut found.made,
            &mut found.inexact,
            &mut found.chooser,
            &mut found.kinds,
        ] {
            for (value, node) in kept.through(lanes, map) {
                changed |= raise(lanes, map, value, node);
            }
        }
    }
    found
}

/// One step of [`follow_pointers`] over `op`, place `place` of block
/// `block`; whether anything changed.
fn follow_op(
    program: &Program,
    lanes: &mut Lanes<'_>,
    found: &mut Derived,
    op: &Op,
    (block, place): (usize, usize),
) -> bool {
    let mut changed = false;
    let operands = reads_of(program, op);
    let read = lanes.used(&found.made, op, block, &operands);
    let conditions: Vec<(Register, Node)> = lanes
        .used(&found.chooser, op, block, &operands)
        .into_iter()
        .filter(|&(register, _)| select_condition(op, register))
        .collect();
    let chosen = union(lanes, &conditions);
    let kinds = lanes.used(&found.kinds, op, block, &operands);
    let tested = |register: Register, node: Node| {
        status_test(op, register)
            || below_four(op, register)
                && kinds
                    .iter()
                    .any(|&(kind, held)| kind == register && held == node)
    };
    let not_pointers: Vec<Register> = lanes
        .used(&found.inexact, op, block, &operands)
        .into_iter()
        .map(|(register, _)| register)
        .collect();
    let kind = read
        .iter()
        .find(|&&(register, _)| kind_bits(op, register) && !not_pointers.contains(&register))
        .map(|&(_, node)| node);
    let (mut new_made, mut new_inexact) = (Node::FALSE, Node::FALSE);
    if !read.is_empty()
        && is_compare(op)
        && !read.iter().all(|&(register, node)| tested(register, node))
    {
        let node = union(lanes, &read);
        let node = match lanes.guards[block][place] {
            Some(guard) => lanes.and(guard, node),
            None => node,
        };
        for &(_, value) in &op.writes {
            changed |= raise(lanes, &mut found.chooser, value, node);
        }
    } else if read.iter().any(|&(register, _)| !status_test(op, register))
        && data_sources(op)
            .is_some_and(|data| read.iter().any(|(register, _)| data.contains(register)))
        || chosen != Node::FALSE
    {
        let copy = op.machine.name() == "v_mov_b32"
            && is_vector_alu(op)
            && op.fields.modifiers.sdwa.is_none()
            && op.fields.modifiers.dpp.is_none();
        let all = union(lanes, &read);
        new_made = lanes.or(all, chosen);
        let not_itself = if copy {
            let from = lanes.used(&found.inexact, op, block, &operands);
            union(lanes, &from)
        } else {
            all
        };
        new_inexact = lanes.or(not_itself, chosen);
    }
    for &(register, value) in &op.writes {
        let node = lanes.written(&found.made, op, (block, place), register, new_made);
        changed |= raise(lanes, &mut found.made, value, node);
        let node = lanes.written(&found.inexact, op, (block, place), register, new_inexact);
        changed |= raise(lanes, &mut found.inexact, value, node);
        let new_kind = kind.unwrap_or(Node::FALSE);
        let node = lanes.written(&found.kinds, op, (block, place), register, new_kind);
        changed |= raise(lanes, &mut found.kinds, value, node);
    }
    changed
}

/// The uses of the node pointers' values and of the bases loaded through
/// them: a use counts only where some lane can run it with its condition
/// holding, and each must be the status test, address arithmetic, or a
/// compare that only chooses between values.
fn pointer_uses(
    program: &Program,
    kept: &Kept<'_>,
    lanes: &mut Lanes<'_>,
    at: &BTreeMap<u32, Found>,
    pointers: &Pointers,
) -> Result<(), String> {
    let found = follow_pointers(program, kept, lanes, pointers);
    if lanes.overflowed() {
        return Err(String::from(TOO_LARGE));
    }
    for (block, place) in kept.ops() {
        let op = &program.blocks[block].ops[place];
        if !reads_followed(op, &found.chooser) && !reads_followed(op, &found.made) {
            continue;
        }
        let operands = reads_of(program, op);
        let offset = op.machine.offset;
        for (register, node) in lanes.used(&found.chooser, op, block, &operands) {
            if !select_condition(op, register) && lanes.runs(block, place, node) {
                return Err(format!(
                    "a compare of a node pointer's value chooses other than between values: {register:?} at {offset:#x} ({})",
                    op.machine.name()
                ));
            }
        }
        for (register, node) in lanes.used(&found.made, op, block, &operands) {
            if !lanes.runs(block, place, node) {
                continue;
            }
            let fits = if status_test(op, register) {
                let node = lanes
                    .used(&found.inexact, op, block, &[register])
                    .first()
                    .map_or(Node::FALSE, |&(_, node)| node);
                !lanes.runs(block, place, node)
            } else {
                is_compare(op)
                    || data_sources(op).is_some_and(|data| data.contains(&register))
                    || at
                        .get(&offset)
                        .is_some_and(|&(_, what, _, _)| what != Loaded::Root)
            };
            if !fits {
                let seeds: FastSet<Value> = pointers
                    .committed
                    .iter()
                    .chain(&pointers.candidate)
                    .flatten()
                    .chain(&pointers.bases)
                    .copied()
                    .collect();
                let trail = trail(kept, lanes, &found.made, &seeds, (block, place));
                return Err(format!(
                    "a node pointer's value is used other than by the status test or as a listed load's address: {register:?} at {offset:#x} ({}): {trail}",
                    op.machine.name()
                ));
            }
        }
    }
    Ok(())
}

/// No use of a field load keeps bits the query does not give: the loaded
/// value is followed as it is, into joins and through guarded vector writes
/// in the lanes outside the guard and through the walks, and every
/// instruction computing from it is a use, which must drop those bits or
/// keep a part of them in a value whose own uses are followed the same way.
fn unknown_bits(
    program: &Program,
    kept: &Kept<'_>,
    lanes: &mut Lanes<'_>,
    at: &BTreeMap<u32, Found>,
) -> Result<(), String> {
    for (&offset, &(_, what, load_block, load_place)) in at {
        let Some(field) = what.field() else {
            continue;
        };
        let unknown = field.unknown();
        if unknown == 0 {
            continue;
        }
        let mark = lanes.mark();
        derived_uses(program, kept, lanes, ((load_block, load_place), unknown, 0)).map_err(
            |refused| match refused {
                Refused::TooLarge => String::from(TOO_LARGE),
                Refused::Use(at, name) => format!(
                    "the field load at {offset:#x} ({field:?}): its use at {at:#x} ({name}) may keep bits the query does not give"
                ),
            },
        )?;
        lanes.rollback(mark);
    }
    Ok(())
}

/// Why [`derived_uses`] refused.
enum Refused {
    /// The lane conditions outgrew their store.
    TooLarge,
    /// A use at this offset, of this instruction, may keep the bits.
    Use(u32, &'static str),
}

/// The deepest chain of derived values [`derived_uses`] follows.
const DERIVED: u8 = 4;

/// Every use of what the instruction at `seed` writes, followed as
/// [`held_from`] holds it, drops the bits of it `unknown` marks, or keeps a
/// part of them in a value whose own uses do, `depth` values from the load
/// and [`DERIVED`] at most.
fn derived_uses(
    program: &Program,
    kept: &Kept<'_>,
    lanes: &mut Lanes<'_>,
    (seed, unknown, depth): ((usize, usize), u32, u8),
) -> Result<(), Refused> {
    let holds = held_from(program, kept, lanes, seed).ok_or(Refused::TooLarge)?;
    for (block, place) in kept.ops() {
        let op = &program.blocks[block].ops[place];
        if !reads_followed(op, &holds) {
            continue;
        }
        let operands = reads_of(program, op);
        let mut read: BTreeSet<Register> = BTreeSet::new();
        for (register, node) in lanes.used(&holds, op, block, &operands) {
            if lanes.runs(block, place, node) {
                read.insert(register);
            }
        }
        for register in read {
            match kept_unknown(op, register, unknown) {
                Some(0) => {}
                Some(left) if depth < DERIVED => {
                    derived_uses(program, kept, lanes, ((block, place), left, depth + 1))?;
                }
                _ => return Err(Refused::Use(op.machine.offset, op.machine.name())),
            }
        }
    }
    Ok(())
}

/// The lanes in which each value holds what the instruction at `seed`
/// writes, followed into joins, through guarded vector writes in the lanes
/// outside the guard and through the walks; none when the lane conditions
/// outgrew their store.
fn held_from(
    program: &Program,
    kept: &Kept<'_>,
    lanes: &mut Lanes<'_>,
    seed: (usize, usize),
) -> Option<FastMap<Value, Node>> {
    let mut holds: FastMap<Value, Node> = FastMap::default();
    let mut changed = true;
    while changed && !lanes.overflowed() {
        changed = false;
        for &block in &kept.order {
            let held = &program.blocks[block];
            if kept.joins(block) {
                for phi in &held.phis {
                    let node = lanes.phi(&holds, block, phi);
                    changed |= raise(lanes, &mut holds, phi.value, node);
                }
            }
            for (place, op) in held
                .ops
                .iter()
                .enumerate()
                .filter(|(place, _)| kept.op(block, *place))
            {
                if (block, place) != seed && !reads_followed(op, &holds) {
                    continue;
                }
                let new = if (block, place) == seed {
                    Node::TRUE
                } else {
                    Node::FALSE
                };
                for &(register, value) in &op.writes {
                    let node = lanes.written(&holds, op, (block, place), register, new);
                    changed |= raise(lanes, &mut holds, value, node);
                }
            }
        }
        for (value, node) in kept.through(lanes, &holds) {
            changed |= raise(lanes, &mut holds, value, node);
        }
    }
    (!lanes.overflowed()).then_some(holds)
}

/// The bits of `unknown` that `op`, reading `register`, keeps in what it
/// writes: an AND with a constant those under it, a right shift by a
/// constant those past it moved down, a bit-field extract of constants
/// those inside it moved down, an add or subtract every bit from the
/// lowest of them up, as a carry or borrow only moves upward; none for
/// any other use.
fn kept_unknown(op: &Op, register: Register, unknown: u32) -> Option<u32> {
    if !is_vector_alu(op) || !plain(op) {
        return None;
    }
    let this = |field: Option<Field>| {
        field.and_then(|field| registers_of(field).first().copied()) == Some(register)
    };
    let sources = op.fields.sources;
    let value = |place: usize| sources.get(place).copied().flatten().and_then(constant);
    match op.machine.name() {
        "v_and_b32" if this(sources[0]) => value(1).map(|mask| mask & unknown),
        "v_and_b32" if this(sources[1]) => value(0).map(|mask| mask & unknown),
        "v_lshrrev_b32" if this(sources[1]) => value(0)
            .filter(|&shift| shift < 32)
            .map(|shift| unknown >> shift),
        "v_add_nc_u32" | "v_sub_nc_u32" | "v_subrev_nc_u32"
            if this(sources[0]) || this(sources[1]) =>
        {
            Some(if unknown == 0 {
                0
            } else {
                u32::MAX << unknown.trailing_zeros()
            })
        }
        "v_bfe_u32" if this(sources[0]) => match (value(1), value(2)) {
            (Some(offset), Some(width)) if offset < 32 && width < 32 => {
                Some((unknown >> offset) & ((1_u32 << width) - 1))
            }
            _ => None,
        },
        _ => None,
    }
}
