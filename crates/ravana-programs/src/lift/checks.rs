//! The checks a listed program's walks pass before any is replaced, each
//! named in the reason a program keeps its walks: one entry and one exit,
//! the node tests exactly the listed ones naming the listed ray, a walk
//! that stores, exports and sends nothing (its stack in LDS aside), EXEC at
//! X as at E, what each walk gives as the query can give it, and a body
//! entered only at C and left only to J that tests no node, touches no LDS,
//! loads no scalar, reads no other lane and writes no output, its walk
//! committing exactly where its decision register says. The checks on what
//! lanes read follow ([`super::live`], [`super::memory`]).

use std::collections::BTreeSet;

use super::lanes::Lanes;
use super::query::{QueryOp, Step};
use super::{
    Body, COMMITTED_FIELDS, Commit, FIELD_REGISTERS, Listed, Mask, Meaning, Minimum, SPARES,
    STRUCTURE_VIEWS, Walk, first_ordinal, group, program_views, reloads, vector, view_slot,
};
use crate::front::graph::reverse_postorder;
use crate::front::ir::{Op, Program, Site, Value};
use crate::isa::Encoding;
use crate::isa::effects::{Register, effects};
use crate::isa::fields::{EXEC, Field, VCC};
use crate::prepare::Prepared;

/// The prefixes of the vector instructions that add into their
/// destination.
const ACCUMULATING: [&str; 6] = [
    "v_fmac",
    "v_mac",
    "v_pk_fmac",
    "v_dot2c",
    "v_dot4c",
    "v_dot8c",
];

/// A body's instructions in the program form: from C, by block and place,
/// up to J, which is not one of them.
#[derive(Debug, Clone)]
pub(super) struct Range {
    /// C's block and place.
    pub(super) c: (usize, usize),
    /// J's block and place.
    pub(super) j: (usize, usize),
    /// The blocks holding body instructions, C's and J's among them.
    pub(super) blocks: Vec<bool>,
}

impl Range {
    /// Whether the instruction at place `op` of block `block` is the body's.
    pub(super) fn contains(&self, block: usize, op: usize) -> bool {
        self.blocks.get(block).copied().unwrap_or(false)
            && (block != self.c.0 || op >= self.c.1)
            && (block != self.j.0 || op < self.j.1)
    }

    /// Whether the joins of `block` are the body's: C's block is entered
    /// from the walk.
    pub(super) fn joins(&self, block: usize) -> bool {
        self.blocks.get(block).copied().unwrap_or(false) && block != self.c.0
    }
}

/// One walk as the checks took it.
#[derive(Debug)]
pub(super) struct Planned {
    /// Its ordinal through the table.
    pub(super) ordinal: u32,
    /// The walk.
    pub(super) walk: &'static Walk,
    /// The first of its spare VGPRs.
    pub(super) spare: u8,
    /// The first committed field VGPR it writes: its own, or for the second
    /// walk of a pair the first walk's.
    pub(super) fields: u8,
    /// E's block.
    pub(super) e: usize,
    /// X's block.
    pub(super) x: usize,
    /// Its body's instructions.
    pub(super) body: Option<Range>,
    /// The scalar register that keeps VCC from E to the committed step.
    pub(super) vcc: Option<u8>,
    /// In the 32-bit form with a body, the scalar registers of the loop
    /// that runs the body for one instance at a time: the lanes entering
    /// it, those not yet served, and the instance a pass serves.
    pub(super) serve: Option<[u8; 3]>,
    /// Whether it steps through its candidates ([`super::stepped`]).
    pub(super) stepped: bool,
    /// Whether it walks its candidates capped ([`super::capped`]).
    pub(super) capped: bool,
}

impl Planned {
    /// Its query step `step`.
    pub(super) const fn query(&self, step: Step) -> QueryOp {
        QueryOp {
            step,
            walk: self.ordinal,
            spare: self.spare,
            fields: self.fields,
            target: 0,
            stepped: self.stepped,
            capped: self.capped,
        }
    }
}

/// The walks the checks took.
#[derive(Debug)]
pub(super) struct Plan {
    /// Each walk, in table order.
    pub(super) walks: Vec<Planned>,
}

impl Plan {
    /// How many walks are replaced.
    pub(super) fn len(&self) -> usize {
        self.walks.len()
    }
}

/// A walk in the program form: its E and X blocks and its body.
#[derive(Debug)]
pub(super) struct End<'a> {
    /// E's block.
    pub(super) e: usize,
    /// X's block.
    pub(super) x: usize,
    /// The walk.
    pub(super) walk: &'a Walk,
    /// Its body's instructions.
    pub(super) body: Option<Range>,
    /// Whether the replacement keeps VCC around its loop.
    pub(super) vcc_kept: bool,
}

/// The walks of `listed` checked against `prepared`, a readied program:
/// the plan, or the first check that failed.
pub(super) fn plan(listed: &Listed, prepared: &Prepared) -> Result<Plan, String> {
    let program = &prepared.program;
    let first = first_ordinal(listed.key);
    let blocks = spare_blocks(listed, spare_start(program))?;
    let mut planned: Vec<Planned> = Vec::new();
    let mut walks: Vec<Vec<bool>> = Vec::new();
    let mut ranges: Vec<Option<Range>> = Vec::new();
    reloaded(listed, prepared)?;
    for ((place, walk), &(spare, fields)) in listed.walks.iter().enumerate().zip(&blocks) {
        let at = |why: String| format!("walk {place} (E {:#x}): {why}", walk.entry);
        let inside = check_walk(walk, program).map_err(at)?;
        meanings(walk).map_err(at)?;
        grouped(listed, place).map_err(at)?;
        let range = match &walk.body {
            Some(body) => Some(check_body(walk, body, program, &inside).map_err(at)?),
            None => None,
        };
        let (vcc, serve) = loop_registers(walk, program, &inside, range.as_ref()).map_err(at)?;
        planned.push(Planned {
            ordinal: first + u32::try_from(place).unwrap_or(u32::MAX),
            walk,
            spare,
            fields,
            e: block_at(program, walk.entry).unwrap_or(0),
            x: block_at(program, walk.exit).unwrap_or(0),
            body: range.clone(),
            vcc,
            serve,
            stepped: false,
            capped: false,
        });
        walks.push(inside);
        ranges.push(range);
    }
    for (a, first_walk) in walks.iter().enumerate() {
        for (b, second_walk) in walks.iter().enumerate().skip(a + 1) {
            if first_walk.iter().zip(second_walk).any(|(x, y)| *x && *y) {
                return Err(format!("walks {a} and {b}: the walks overlap"));
            }
        }
    }
    let ends: Vec<End<'_>> = planned
        .iter()
        .map(|walk| End {
            e: walk.e,
            x: walk.x,
            walk: walk.walk,
            body: walk.body.clone(),
            vcc_kept: walk.vcc.is_some(),
        })
        .collect();
    for (place, (inside, end)) in walks.iter().zip(&ends).enumerate() {
        if !exec_kept(program, inside, end.e, end.x) {
            return Err(format!(
                "walk {place} (E {:#x}): EXEC at X: X does not set it and the walk may leave it other than at E",
                end.walk.entry
            ));
        }
    }
    if program_views(listed).len() > STRUCTURE_VIEWS as usize {
        return Err(format!(
            "more structure views than the {STRUCTURE_VIEWS} structure registers"
        ));
    }
    copies_viewed(listed)?;
    let mut lanes = Lanes::new(prepared)?;
    lanes.set_walks(&walks);
    let checked = super::live::lane_checks(listed, program, &mut lanes, &walks, &ends, &ranges);
    if lanes.overflowed() {
        return Err(String::from(super::lanes::TOO_LARGE));
    }
    checked?;
    Ok(Plan { walks: planned })
}

/// The first VGPR above every register `program` names.
fn spare_start(program: &Program) -> u16 {
    program
        .vgprs
        .max(highest_vgpr(program).map_or(0, |vgpr| u16::from(vgpr) + 1))
}

/// The first spare VGPR and the first committed field VGPR of each walk
/// of `listed`, its spares starting at `first`: where they fit below 256,
/// [`SPARES`] of its own for each walk, a group's later walks writing the
/// committed fields of its first; else, as a lane runs a program's walks
/// one after another and reads a walk's other spares only inside it, one
/// set of [`SPARES`] for every walk, the committed fields of the first
/// group among them and those of each later group, with the view after
/// them, past them. None where neither fits.
pub(super) fn spare_blocks(listed: &Listed, first: u16) -> Result<Vec<(u8, u8)>, String> {
    let walks = listed.walks;
    let spares = u16::from(SPARES);
    let needs = |walk: &Walk| walk.body.is_some() || !walk.loads.is_empty();
    let own = walks.iter().enumerate().all(|(place, walk)| {
        let spare = first + spares * u16::try_from(place).unwrap_or(u16::MAX);
        spare < 256 && (!needs(walk) || spare + spares <= 256)
    });
    let narrow = |value: u16| u8::try_from(value).ok();
    let mut blocks: Vec<(u8, u8)> = Vec::with_capacity(walks.len());
    if own {
        for place in 0..walks.len() {
            let spare = first + spares * u16::try_from(place).unwrap_or(u16::MAX);
            let fields = match group(walks, place).into_iter().min() {
                Some(earlier) if earlier < place => blocks.get(earlier).map(|&(_, fields)| fields),
                _ => narrow(spare + u16::from(COMMITTED_FIELDS)),
            };
            let block = narrow(spare).zip(fields);
            blocks.push(block.ok_or("no spare VGPRs for the queries")?);
        }
        return Ok(blocks);
    }
    let firsts: Vec<usize> = (0..walks.len())
        .filter_map(|place| group(walks, place).into_iter().min())
        .fold(Vec::new(), |mut found, earliest| {
            if !found.contains(&earliest) {
                found.push(earliest);
            }
            found
        });
    let held = u16::from(FIELD_REGISTERS) + 1;
    let groups = u16::try_from(firsts.len()).unwrap_or(u16::MAX);
    if first + spares + held * groups.saturating_sub(1) > 256 {
        return Err(String::from("no spare VGPRs for the queries"));
    }
    for place in 0..walks.len() {
        let earliest = group(walks, place).into_iter().min().unwrap_or(place);
        let rank = firsts
            .iter()
            .position(|&found| found == earliest)
            .unwrap_or(0);
        let rank = u16::try_from(rank).unwrap_or(u16::MAX);
        let fields = if rank == 0 {
            first + u16::from(COMMITTED_FIELDS)
        } else {
            first + spares + held * (rank - 1)
        };
        let block = narrow(first).zip(narrow(fields));
        blocks.push(block.ok_or("no spare VGPRs for the queries")?);
    }
    Ok(blocks)
}

/// The check of the walk at `place` of `listed` against its group: a walk
/// of no group is named by none; a walk of a group names another, and
/// following each walk's next from it comes round to it, each walk named
/// by one.
fn grouped(listed: &Listed, place: usize) -> Result<(), String> {
    let walks = listed.walks;
    let named = walks.iter().filter(|walk| walk.pair == Some(place)).count();
    let members = group(walks, place);
    let fits = if walks.get(place).and_then(|walk| walk.pair).is_some() {
        let last = members.last().copied().unwrap_or(place);
        named == 1 && members.len() > 1 && walks[last].pair == Some(place)
    } else {
        named == 0
    };
    if fits {
        Ok(())
    } else {
        Err(String::from(
            "group: following each walk's next does not come round to this one, each named once",
        ))
    }
}

/// The check of the loads of `listed` that load a view again: each and the
/// earlier load it is listed with are the one `s_load_dwordx4` at their
/// offsets, and the trace finds both reading one place, a constant offset
/// of one base.
fn reloaded(listed: &Listed, prepared: &Prepared) -> Result<(), String> {
    let program = &prepared.program;
    let place = |offset: u32| {
        let (block, op) = unique_op(program, offset)?;
        (program.blocks[block].ops[op].machine.name() == "s_load_dwordx4")
            .then(|| prepared.trace.accesses.get(&Site { block, op }))
            .flatten()
            .filter(|address| address.computed.is_none())
            .map(|address| (address.base, address.offset))
    };
    for &(again, earlier) in reloads(listed.key) {
        let same = again != earlier && place(again).is_some() && place(again) == place(earlier);
        if !same {
            return Err(format!(
                "views: the load at {again:#x} does not load the view the load at {earlier:#x} loads"
            ));
        }
    }
    Ok(())
}

/// The check of the groups of `listed` whose loads read the host's copies:
/// the walks of each trace at most two views, as a field step reads the
/// copies of its own walk's view or of the one other view a lane's walk
/// traced.
fn copies_viewed(listed: &Listed) -> Result<(), String> {
    let first = first_ordinal(listed.key);
    for (place, walk) in listed.walks.iter().enumerate() {
        let copied = walk.loads.iter().any(|(_, field)| field.copied().is_some());
        if !copied {
            continue;
        }
        let mut views: Vec<u32> = Vec::new();
        for member in group(listed.walks, place) {
            let ordinal = first + u32::try_from(member).unwrap_or(u32::MAX);
            if let Some(slot) = view_slot(ordinal)
                && !views.contains(&slot)
            {
                views.push(slot);
            }
        }
        if views.len() > 2 {
            return Err(format!(
                "walk {place} (E {:#x}): its group traces more than two views and reads the host's copies",
                walk.entry
            ));
        }
    }
    Ok(())
}

/// The scalar registers the replacement of a walk with a body takes: the
/// one that keeps VCC around its loop, and in the 32-bit form the
/// serving loop's; none for a walk without a body.
fn loop_registers(
    walk: &Walk,
    program: &Program,
    inside: &[bool],
    range: Option<&Range>,
) -> Result<(Option<u8>, Option<[u8; 3]>), String> {
    let Some(range) = range else {
        return Ok((None, None));
    };
    let vcc = vcc_keeper(program, inside, range)?;
    let serve = match walk.bottom {
        Some(_) => Some(serve_registers(program, inside, range, vcc)?),
        None => None,
    };
    Ok((vcc, serve))
}

/// What a walk may give: a walk without a body what its committed hit
/// holds and a front distance, no candidate's; a body's candidate registers
/// no committed distance and exactly one candidate triangle pointer. Each
/// register has one meaning, but for a candidate register the code after X
/// writes before its own lanes read it, a zero output too, and the decision
/// register is no output.
pub(super) fn meanings(walk: &Walk) -> Result<(), String> {
    let bad = match &walk.body {
        None => walk
            .outputs
            .iter()
            .find(|(_, meaning)| {
                matches!(
                    meaning,
                    Meaning::CandidateDistance | Meaning::Offset | Meaning::Facing
                )
            })
            .map(|&(_, meaning)| meaning),
        Some(body) => walk
            .outputs
            .iter()
            .find(|&&(_, meaning)| {
                matches!(
                    meaning,
                    Meaning::CandidateDistance
                        | Meaning::FrontDistance
                        | Meaning::Offset
                        | Meaning::Facing
                )
            })
            .or_else(|| {
                body.candidates.iter().find(|&&(_, meaning)| {
                    matches!(
                        meaning,
                        Meaning::Distance | Meaning::FrontDistance | Meaning::Offset
                    )
                })
            })
            .or_else(|| {
                body.scalars.iter().find(|&&(_, meaning)| {
                    !matches!(meaning, Meaning::Instance | Meaning::Offset | Meaning::Zero)
                })
            })
            .map(|&(_, meaning)| meaning),
    };
    let fronts = walk
        .outputs
        .iter()
        .filter(|&&(_, meaning)| meaning == Meaning::FrontDistance)
        .count();
    if fronts > 1 {
        return Err(String::from("meanings: two front distances"));
    }
    if let Some(meaning) = bad {
        return Err(format!(
            "meanings: {meaning:?} where this walk cannot give it"
        ));
    }
    let twice = |list: &[(u8, Meaning)]| {
        list.iter()
            .enumerate()
            .any(|(place, a)| list[..place].iter().any(|b| b.0 == a.0))
    };
    if twice(walk.outputs) {
        return Err(String::from("meanings: an output listed twice"));
    }
    scalar_registers(walk)?;
    if let Some(body) = &walk.body {
        if twice(body.candidates) {
            return Err(String::from("meanings: a candidate register listed twice"));
        }
        if let Some(&(held, _)) = body.candidates.iter().find(|&&(held, _)| {
            walk.meaning(vector(held))
                .is_some_and(|meaning| meaning != Meaning::Zero)
        }) {
            return Err(format!(
                "meanings: v{held} is both an output and a candidate register"
            ));
        }
        if walk.output(vector(body.decision)) {
            return Err(String::from("meanings: the decision register is an output"));
        }
        let pointers = body
            .candidates
            .iter()
            .filter(|&&(_, meaning)| meaning == Meaning::Hit)
            .count();
        if pointers != 1 {
            return Err(String::from(
                "meanings: not exactly one candidate triangle pointer",
            ));
        }
    }
    Ok(())
}

/// What a walk's scalar registers may be: each copied ray register one of
/// the ray's, listed once; a body's scalar candidate registers each
/// listed once, and only in the 32-bit form.
fn scalar_registers(walk: &Walk) -> Result<(), String> {
    if walk.copies.iter().enumerate().any(|(place, &(vgpr, _))| {
        !walk.ray.contains(&vgpr) || walk.copies[..place].iter().any(|&(other, _)| other == vgpr)
    }) {
        return Err(String::from(
            "meanings: a copied register not of the ray, or listed twice",
        ));
    }
    let Some(body) = &walk.body else {
        return Ok(());
    };
    let scalars = body.scalars;
    if scalars
        .iter()
        .enumerate()
        .any(|(place, &(held, _))| scalars[..place].iter().any(|&(other, _)| other == held))
    {
        return Err(String::from(
            "meanings: a scalar candidate register listed twice",
        ));
    }
    if walk.bottom.is_none() && !scalars.is_empty() {
        return Err(String::from(
            "meanings: scalar candidate registers outside the 32-bit form",
        ));
    }
    Ok(())
}

/// The source code of the inline constant 48, the byte of a structure's
/// header that holds its root.
const ROOT_BYTE: u16 = 128 + 48;

/// How many copies a value of an address is followed back through to the
/// OR that made it.
const COPIES: usize = 4;

/// The check of a listed program's loads of its roots where another check
/// fails: each load in `roots` is the one instruction at its offset, a
/// load of one dword, scalar or global, and a register of its address was
/// made, through at most [`COPIES`] copies of their source, EXEC aside, by
/// an OR with 48, the root's byte in a structure's header.
pub(super) fn root_loads(program: &Program, roots: &[u32]) -> Result<(), String> {
    let mut makers: Vec<Option<&Op>> = vec![None; program.values as usize];
    for op in program.blocks.iter().flat_map(|block| block.ops.iter()) {
        for &(_, value) in &op.writes {
            if let Some(maker) = makers.get_mut(value.0 as usize) {
                *maker = Some(op);
            }
        }
    }
    let ored = |value: Value| -> bool {
        let mut value = value;
        for _ in 0..=COPIES {
            let Some(maker) = makers.get(value.0 as usize).copied().flatten() else {
                return false;
            };
            match maker.machine.name() {
                "s_or_b32" | "v_or_b32" => {
                    return maker
                        .fields
                        .sources()
                        .any(|field| field == Field::Inline(ROOT_BYTE));
                }
                "s_mov_b32" | "v_mov_b32" => {
                    let exec = Register::scalar(u16::from(EXEC));
                    match maker.reads.iter().find(|&&(register, _)| register != exec) {
                        Some(&(_, read)) => value = read,
                        None => return false,
                    }
                }
                _ => return false,
            }
        }
        false
    };
    for &offset in roots {
        let (block, place) = unique_op(program, offset)
            .ok_or_else(|| format!("no single instruction at the root load {offset:#x}"))?;
        let load = &program.blocks[block].ops[place];
        if !matches!(load.machine.name(), "global_load_dword" | "s_load_dword") {
            return Err(format!(
                "the root load at {offset:#x} is not a load of one dword"
            ));
        }
        if !load.reads.iter().any(|&(_, value)| ored(value)) {
            return Err(format!(
                "the root load at {offset:#x} reads no header's root"
            ));
        }
    }
    Ok(())
}

/// The block and place of the one instruction at `offset`; none where no
/// instruction or more than one has it.
pub(super) fn unique_op(program: &Program, offset: u32) -> Option<(usize, usize)> {
    let mut found = program.blocks.iter().enumerate().flat_map(|(block, body)| {
        body.ops
            .iter()
            .enumerate()
            .filter(move |(_, op)| op.machine.offset == offset)
            .map(move |(place, _)| (block, place))
    });
    let first = found.next()?;
    found.next().is_none().then_some(first)
}

/// A body's checks: from C to J it is entered only at C and left only to
/// J, inside the walk; its instructions pass [`body_ops`]; it writes its
/// decision register. Its instructions.
fn check_body(
    walk: &Walk,
    body: &Body,
    program: &Program,
    inside: &[bool],
) -> Result<Range, String> {
    let at = |offset: u32| {
        unique_op(program, offset).or_else(|| block_at(program, offset).map(|block| (block, 0)))
    };
    let c = at(body.c).ok_or("body: no single instruction or block at C")?;
    let j = at(body.j).ok_or("body: no single instruction or block at J")?;
    if !inside[c.0] || !inside[j.0] {
        return Err(String::from("body: C or J outside the walk"));
    }
    if block_at(program, walk.entry).is_some_and(|e| e == c.0 || e == j.0) {
        return Err(String::from("body: C or J in E's block"));
    }
    let mut blocks = vec![false; program.blocks.len()];
    blocks[c.0] = true;
    if c.0 == j.0 {
        if j.1 <= c.1 {
            return Err(String::from("body: J before C in one block"));
        }
    } else {
        let mut waiting: Vec<usize> = program.blocks[c.0].exit.successors().collect();
        while let Some(block) = waiting.pop() {
            if block == c.0 {
                return Err(String::from("body: a way back to C inside the body"));
            }
            if !blocks[block] {
                blocks[block] = true;
                if block != j.0 {
                    waiting.extend(program.blocks[block].exit.successors());
                }
            }
        }
        if !blocks[j.0] {
            return Err(String::from("body: J is not reached from C"));
        }
        for (block, held) in program
            .blocks
            .iter()
            .enumerate()
            .filter(|(block, _)| blocks[*block])
        {
            if !inside[block] {
                return Err(String::from("body: it leaves the walk"));
            }
            if block != c.0 && held.predecessors.iter().any(|&from| !blocks[from]) {
                return Err(String::from("body: entered other than at C"));
            }
        }
    }
    let range = Range { c, j, blocks };
    body_ops(walk, program, &range)?;
    if !range_ops(program, &range).any(|op| written(op, vector(body.decision)).is_some()) {
        return Err(String::from(
            "body: it does not write its decision register",
        ));
    }
    commit_check(body, program, &range)?;
    Ok(range)
}

/// The instructions of the body `range` of `walk` in `program` checked:
/// no node test, no LDS access, no output written and no cross-lane
/// operation but a first-lane read. A first-lane read takes a running
/// lane's value as the console's does: in a loop serving one descriptor a
/// pass each lane's own; elsewhere, for a descriptor's index or a stride
/// the console takes as one for the wave, a lane's the console might have
/// read, as the lanes running the body together are others on the host,
/// or in a walk stepping through its triangles each lane's own while the
/// lowering's switch for it holds, as stepping shows every lane its next
/// triangle at once, and in a walk of the 64-bit form walking its
/// candidates capped each lane's own, as the card shows every lane its
/// next candidate at once too.
fn body_ops(walk: &Walk, program: &Program, range: &Range) -> Result<(), String> {
    for op in range_ops(program, range) {
        let offset = op.machine.offset;
        let name = op.machine.name();
        if name.starts_with("image_bvh") {
            return Err(format!("body: a node test at {offset:#x}"));
        }
        if op.machine.encoding == Encoding::Ds {
            return Err(format!("body: an LDS access at {offset:#x}"));
        }
        if across_lanes(op) && name != "v_readfirstlane_b32" {
            return Err(format!(
                "body: a cross-lane operation at {offset:#x} ({name})"
            ));
        }
        if let Some(&(register, _)) = op
            .writes
            .iter()
            .find(|(register, _)| walk.output(*register))
        {
            return Err(format!(
                "body: it writes the output {register:?} at {offset:#x}"
            ));
        }
    }
    Ok(())
}

/// Whether `op` is a vector ALU instruction.
pub(super) const fn is_vector_alu(op: &Op) -> bool {
    matches!(
        op.machine.encoding,
        Encoding::Vop1 | Encoding::Vop2 | Encoding::Vop3 | Encoding::Vop3p | Encoding::Vopc
    )
}

/// Whether `op` is a scalar ALU instruction.
pub(super) const fn is_scalar_alu(op: &Op) -> bool {
    matches!(
        op.machine.encoding,
        Encoding::Sop1 | Encoding::Sop2 | Encoding::Sopc | Encoding::Sopk
    )
}

/// The registers whose values an ALU instruction's results carry as data:
/// its sources, but a compare's, whose result is a lane mask, and a
/// select's condition, and a scalar add's or subtract's carry in SCC;
/// none for an instruction of another kind.
pub(super) fn data_sources(op: &Op) -> Option<Vec<Register>> {
    let name = op.machine.name();
    let sources: Vec<Field> = if is_vector_alu(op) {
        if name.starts_with("v_cmp") {
            return Some(Vec::new());
        }
        let taken = if name == "v_cndmask_b32" { 2 } else { 4 };
        op.fields.sources().take(taken).collect()
    } else if is_scalar_alu(op) {
        if name.starts_with("s_cmp") || name.starts_with("s_bitcmp") {
            return Some(Vec::new());
        }
        op.fields.sources().collect()
    } else {
        return None;
    };
    let carry = matches!(name, "s_addc_u32" | "s_subb_u32").then_some(Register::SCC);
    Some(
        sources
            .into_iter()
            .flat_map(registers_of)
            .chain(carry)
            .collect(),
    )
}

/// Whether `op` makes a lane's value from other lanes': a cross-lane read
/// (DPP, lane reads and writes, permutes, a lane count), a lane mask turned
/// into a number, a sample whose level comes from neighbouring lanes.
fn across_lanes(op: &Op) -> bool {
    let name = op.machine.name();
    if is_vector_alu(op) {
        return op.fields.modifiers.dpp.is_some()
            || [
                "v_readlane",
                "v_readfirstlane",
                "v_writelane",
                "v_permlane",
                "v_mbcnt",
            ]
            .iter()
            .any(|prefix| name.starts_with(prefix));
    }
    if is_scalar_alu(op) {
        return [
            "s_bcnt",
            "s_ff0",
            "s_ff1",
            "s_flbit",
            "s_quadmask",
            "s_wqm",
            "s_bitreplicate",
        ]
        .iter()
        .any(|prefix| name.starts_with(prefix));
    }
    if op.machine.encoding == Encoding::Mimg {
        let parts: Vec<&str> = name.split('_').collect();
        return (name.starts_with("image_sample") || name.starts_with("image_gather4"))
            && !parts
                .iter()
                .any(|part| matches!(*part, "l" | "lz" | "d" | "cd"));
    }
    false
}

/// The value `op` writes to `register`, if it writes it.
pub(super) fn written(op: &Op, register: Register) -> Option<Value> {
    op.writes
        .iter()
        .find(|(held, _)| *held == register)
        .map(|&(_, value)| value)
}

/// Whether a vector instruction's modifiers are all off.
pub(super) const fn plain(op: &Op) -> bool {
    !op.fields.has_modifiers()
}

/// The value of an integer constant source.
pub(super) fn constant(field: Field) -> Option<u32> {
    match field {
        Field::Inline(code @ 128..=192) => Some(u32::from(code - 128)),
        Field::Inline(code @ 193..=208) => Some((192 - i32::from(code)).cast_unsigned()),
        Field::Literal(value) => Some(value),
        _ => None,
    }
}

/// The select in J's block, from J on, that takes the candidate's
/// triangle pointer `candidate`, with its place; refused where an
/// instruction before it writes the pointer or EXEC.
fn commit_select<'a>(
    program: &'a Program,
    range: &Range,
    candidate: u8,
) -> Result<(usize, &'a Op), String> {
    let this = Some(Field::Vector {
        register: candidate,
        dwords: 1,
    });
    let (jb, ji) = range.j;
    for (place, op) in program.blocks[jb].ops.iter().enumerate().skip(ji) {
        if op.machine.name() == "v_cndmask_b32" && op.fields.sources[..2].contains(&this) {
            return Ok((place, op));
        }
        if written(op, vector(candidate)).is_some()
            || written(op, Register::scalar(u16::from(EXEC))).is_some()
        {
            return Err(format!(
                "commit: J's block writes the candidate pointer or EXEC at {:#x} before its select",
                op.machine.offset
            ));
        }
    }
    Err(String::from(
        "commit: no select of the candidate's triangle pointer in J's block from J on",
    ))
}

/// The instruction writing `value`, with its block and place.
fn writer_of(program: &Program, value: Value) -> Option<(usize, usize, &Op)> {
    program.blocks.iter().enumerate().find_map(|(block, held)| {
        held.ops
            .iter()
            .enumerate()
            .find(|(_, op)| op.writes.iter().any(|&(_, written)| written == value))
            .map(|(place, op)| (block, place, op))
    })
}

/// A body's commit: the walk after J takes the candidate's triangle
/// pointer by a select whose mask is a compare of the decision register's
/// value at J with a constant; the select's side and the compare's kind
/// give the values that commit, which must be the table's. The candidate's
/// pointer is the one the edge into the body gives.
fn commit_check(body: &Body, program: &Program, range: &Range) -> Result<(), String> {
    let Some(&(candidate, _)) = body
        .candidates
        .iter()
        .find(|&&(_, meaning)| meaning == Meaning::Hit)
    else {
        return Err(String::from("commit: no candidate triangle pointer"));
    };
    let this = Field::Vector {
        register: candidate,
        dwords: 1,
    };
    let (jb, ji) = range.j;
    let ops = &program.blocks[jb].ops;
    let (at, select) = commit_select(program, range, candidate)?;
    if !plain(select) || select.fields.sources[0] == select.fields.sources[1] {
        return Err(format!(
            "commit: the select at {:#x} is not a plain choice of the candidate's pointer",
            select.machine.offset
        ));
    }
    let on_set = select.fields.sources[1] == Some(this);
    let mask = match select.fields.sources[2] {
        Some(Field::Scalar { code, .. }) => Register::scalar(u16::from(code)),
        _ => Register::scalar(u16::from(VCC)),
    };
    let read = select
        .read(mask)
        .ok_or("commit: the select's mask is not read")?;
    let (cb, ci, compare) = writer_of(program, read).ok_or_else(|| {
        format!(
            "commit: the mask of the select at {:#x} is not an instruction's",
            select.machine.offset
        )
    })?;
    if !is_vector_alu(compare) {
        return Err(String::from("commit: the select's mask is not a compare"));
    }
    let equal = match compare.machine.name() {
        "v_cmp_eq_u32" | "v_cmp_eq_i32" => true,
        "v_cmp_ne_u32" | "v_cmp_ne_i32" => false,
        other => {
            return Err(format!(
                "commit: the select's mask comes from {other} at {:#x}, not an equality compare",
                compare.machine.offset
            ));
        }
    };
    let decision = Some(Field::Vector {
        register: body.decision,
        dwords: 1,
    });
    let sources = [compare.fields.sources[0], compare.fields.sources[1]];
    let value = match sources {
        [a, Some(c)] | [Some(c), a] if a == decision && plain(compare) => constant(c),
        _ => None,
    };
    let Some(value) = value else {
        return Err(format!(
            "commit: the compare at {:#x} is not of the decision register with a constant",
            compare.machine.offset
        ));
    };
    let decided = compare
        .read(vector(body.decision))
        .ok_or("commit: the compare does not read the decision register")?;
    let at_j = if (cb, ci) == range.j {
        true
    } else if cb == jb && ci > ji && ci < at {
        !ops[ji..ci]
            .iter()
            .any(|op| written(op, vector(body.decision)).is_some())
    } else {
        range.contains(cb, ci)
            && body_value_at_j(program, range, vector(body.decision)) == Some(decided)
    };
    if !at_j {
        return Err(format!(
            "commit: the compare at {:#x} does not read the decision register's value at J",
            compare.machine.offset
        ));
    }
    if range_ops(program, range).any(|op| written(op, vector(candidate)).is_some()) {
        return Err(String::from(
            "commit: the body writes the candidate's triangle pointer",
        ));
    }
    let commit = if equal == on_set {
        Commit::When(value)
    } else {
        Commit::Unless(value)
    };
    if commit != body.commit {
        return Err(format!(
            "commit: the walk commits where the decision register is {commit:?}, the table says {:?}",
            body.commit
        ));
    }
    Ok(())
}

/// The value register `register` holds at a body's J where the body wrote
/// it on the way from C; none where it holds what entered C.
pub(super) fn body_value_at_j(
    program: &Program,
    range: &Range,
    register: Register,
) -> Option<Value> {
    let (mut block, mut end) = range.j;
    for _ in 0..program.blocks.len() {
        let from = if block == range.c.0 { range.c.1 } else { 0 };
        let ops = program.blocks.get(block)?.ops.get(from..end.max(from))?;
        if let Some(value) = ops.iter().rev().find_map(|op| written(op, register)) {
            return Some(value);
        }
        if !range.joins(block) {
            return None;
        }
        if let Some(phi) = program.blocks[block]
            .phis
            .iter()
            .find(|phi| phi.register == register)
        {
            return Some(phi.value);
        }
        block = *program.blocks[block].predecessors.first()?;
        end = program.blocks[block].ops.len();
    }
    None
}

/// The body's instructions.
pub(super) fn range_ops<'a>(
    program: &'a Program,
    range: &'a Range,
) -> impl Iterator<Item = &'a Op> + 'a {
    program
        .blocks
        .iter()
        .enumerate()
        .flat_map(move |(block, body)| {
            body.ops
                .iter()
                .enumerate()
                .filter(move |(place, _)| range.contains(block, *place))
                .map(|(_, op)| op)
        })
}

/// The registers a walk's blocks `inside` define: joins and writes. With a
/// body, those its part outside the body writes, and VCC, which the
/// replacement's loop test writes, unless the replacement keeps VCC around
/// its loop (`vcc_kept`); not the joins, which join what the body left with
/// what came into E.
pub(super) fn walk_defs(
    program: &Program,
    inside: &[bool],
    body: Option<&Range>,
    vcc_kept: bool,
) -> BTreeSet<Register> {
    let mut defined = BTreeSet::new();
    for (block, held) in program
        .blocks
        .iter()
        .enumerate()
        .filter(|(block, _)| inside[*block])
    {
        if body.is_none() {
            defined.extend(held.phis.iter().map(|phi| phi.register));
        }
        for (place, op) in held.ops.iter().enumerate() {
            if body.is_none_or(|range| !range.contains(block, place)) {
                defined.extend(op.writes.iter().map(|&(register, _)| register));
            }
        }
    }
    if body.is_some() && !vcc_kept {
        defined.insert(Register::scalar(u16::from(VCC)));
    }
    defined
}

/// For a walk with a body that never writes VCC: the scalar register that
/// keeps VCC from E to the committed step around the replacement's loop,
/// whose test writes VCC; none where the walk writes VCC itself. It is the
/// lowest SGPR the walk outside the body writes and the body neither reads
/// nor writes.
fn vcc_keeper(program: &Program, inside: &[bool], range: &Range) -> Result<Option<u8>, String> {
    let vcc = Register::scalar(u16::from(VCC));
    let walk = || {
        program
            .blocks
            .iter()
            .enumerate()
            .filter(|(block, _)| inside[*block])
            .flat_map(|(block, held)| {
                held.ops
                    .iter()
                    .enumerate()
                    .map(move |(place, op)| (block, place, op))
            })
    };
    if walk().any(|(_, _, op)| written(op, vcc).is_some()) {
        return Ok(None);
    }
    if range_ops(program, range).any(|op| op.read(vcc).is_some()) {
        return Err(String::from(
            "VCC: the body reads VCC, which the replacement's loop test writes",
        ));
    }
    let by_walk = |register: Register| {
        walk().any(|(block, place, op)| {
            !range.contains(block, place) && written(op, register).is_some()
        })
    };
    let in_body = |register: Register| {
        range_ops(program, range)
            .any(|op| op.read(register).is_some() || written(op, register).is_some())
    };
    let free = |code: u8| {
        let register = Register::scalar(u16::from(code));
        by_walk(register) && !in_body(register)
    };
    (0..VCC)
        .find(|&code| {
            if program.wave64 {
                code % 2 == 0 && free(code) && free(code + 1)
            } else {
                free(code)
            }
        })
        .map(Some)
        .ok_or_else(|| {
            String::from(
                "VCC: no scalar register the walk defines and the body leaves alone to keep VCC around the loop",
            )
        })
}

/// For a walk with a body in the 32-bit form: the scalar registers of the
/// loop that runs the body for one instance at a time, the lanes entering
/// it, those not yet served and the instance a pass serves, in a wave of
/// 64 lanes the first two pairs. Each is one the walk outside the body
/// writes and the body neither reads nor writes, so nothing after X
/// reads it, and not the one that keeps VCC.
fn serve_registers(
    program: &Program,
    inside: &[bool],
    range: &Range,
    keeper: Option<u8>,
) -> Result<[u8; 3], String> {
    let walked = |register: Register| {
        program
            .blocks
            .iter()
            .enumerate()
            .filter(|(block, _)| inside[*block])
            .any(|(block, held)| {
                held.ops.iter().enumerate().any(|(place, op)| {
                    !range.contains(block, place) && written(op, register).is_some()
                })
            })
    };
    let in_body = |register: Register| {
        range_ops(program, range)
            .any(|op| op.read(register).is_some() || written(op, register).is_some())
    };
    let wide = u8::from(program.wave64);
    let kept = keeper.map(|code| code..=code + wide);
    let free = |code: u8| {
        let register = Register::scalar(u16::from(code));
        code < VCC
            && walked(register)
            && !in_body(register)
            && kept.as_ref().is_none_or(|kept| !kept.contains(&code))
    };
    let mut taken: Vec<u8> = Vec::with_capacity(5);
    let mut found = [0_u8; 3];
    for (place, slot) in found.iter_mut().enumerate() {
        let width = if place < 2 { wide } else { 0 };
        *slot = (0..VCC)
            .find(|&code| {
                (width == 0 || code % 2 == 0)
                    && (code..=code + width).all(|each| free(each) && !taken.contains(&each))
            })
            .ok_or_else(|| {
                String::from(
                    "serving: not enough scalar registers the walk defines and the body leaves alone for the loop over instances",
                )
            })?;
        taken.extend(*slot..=*slot + width);
    }
    Ok(found)
}

/// The highest VGPR any instruction names.
fn highest_vgpr(program: &Program) -> Option<u8> {
    program
        .blocks
        .iter()
        .flat_map(|block| &block.ops)
        .flat_map(|op| op.reads.iter().chain(&op.writes))
        .filter_map(|&(register, _)| super::vgpr_of(register))
        .max()
}

/// The one block at `offset`; none where no block or more than one, as
/// copies of a block share its offset, has it.
pub(super) fn block_at(program: &Program, offset: u32) -> Option<usize> {
    let mut found = program
        .blocks
        .iter()
        .enumerate()
        .filter(|(_, block)| block.offset == offset)
        .map(|(block, _)| block);
    let first = found.next()?;
    found.next().is_none().then_some(first)
}

/// The first instruction at `offset`, with its block.
pub(super) fn op_at(program: &Program, offset: u32) -> Option<(usize, &Op)> {
    program.blocks.iter().enumerate().find_map(|(block, held)| {
        held.ops
            .iter()
            .find(|op| op.machine.offset == offset)
            .map(|op| (block, op))
    })
}

/// The registers of a source or memory field, scalars and VGPRs only.
pub(super) fn registers_of(field: Field) -> Vec<Register> {
    match field {
        Field::Scalar { code, dwords } => (0..dwords)
            .map(|dword| Register::scalar(u16::from(code) + u16::from(dword)))
            .collect(),
        Field::Vector { register, dwords } => (0..dwords)
            .map(|dword| Register::vector(u16::from(register) + u16::from(dword)))
            .collect(),
        _ => Vec::new(),
    }
}

/// Whether the vector instruction `name` keeps part of its destination's
/// old value: it adds into it, or writes a 16-bit half of it.
fn keeps_half(name: &str) -> bool {
    if ACCUMULATING.iter().any(|prefix| name.starts_with(prefix)) || name.contains("_d16") {
        return true;
    }
    if name.starts_with("v_pk_") || name.contains("_pk") || name.starts_with("v_pack") {
        return false;
    }
    name.split('_')
        .skip(2)
        .find(|part| {
            let mut characters = part.chars();
            matches!(characters.next(), Some('f' | 'i' | 'u' | 'b'))
                && !characters.as_str().is_empty()
                && characters.all(|digit| digit.is_ascii_digit())
        })
        .is_some_and(|part| part.ends_with("16"))
}

/// The VGPRs whose old value `op` reads in the lanes it writes, as the
/// lowering reads it: an accumulator, `v_writelane_b32`, and a write of
/// part of a register.
pub(super) fn old_reads(op: &Op) -> Vec<Register> {
    let name = op.machine.name();
    let keeps = if is_vector_alu(op) {
        name == "v_writelane_b32"
            || match op.fields.modifiers.sdwa {
                Some(sdwa) => sdwa.dst_sel < 6 && sdwa.dst_unused == 2,
                None => keeps_half(name),
            }
    } else {
        (name.contains("load") || name.contains("read"))
            && (name.ends_with("_d16") || name.ends_with("_d16_hi"))
    };
    if !keeps {
        return Vec::new();
    }
    op.writes
        .iter()
        .map(|&(register, _)| register)
        .filter(|register| register.is_vector())
        .collect()
}

/// The registers `op` reads as operands, without the old values of the
/// registers it only writes.
pub(super) fn operand_reads(program: &Program, op: &Op) -> Vec<Register> {
    if let Some(query) = QueryOp::of(op) {
        return query.operand_reads(program.wave64);
    }
    match effects(&op.machine, &op.fields, program.wave64, program.vgprs) {
        Ok(Some(access)) => access.reads,
        _ => op.reads.iter().map(|&(register, _)| register).collect(),
    }
}

/// The registers `op` reads as operands, with the old values
/// [`old_reads`] names.
pub(super) fn reads_of(program: &Program, op: &Op) -> Vec<Register> {
    let mut registers = operand_reads(program, op);
    for register in old_reads(op) {
        if !registers.contains(&register) {
            registers.push(register);
        }
    }
    registers
}

/// Checks one, two and three of a walk, its ray and least distance: its
/// blocks.
fn check_walk(walk: &Walk, program: &Program) -> Result<Vec<bool>, String> {
    let inside = walk_blocks(walk, program)?;
    node_tests(walk, program, &inside)?;
    side_effects(program, &inside)?;
    Ok(inside)
}

/// Check one of a walk: its blocks, reachable from E without passing X,
/// entered only at E and left only to X.
fn walk_blocks(walk: &Walk, program: &Program) -> Result<Vec<bool>, String> {
    let e = block_at(program, walk.entry).ok_or("entry: no single block at E")?;
    let x = block_at(program, walk.exit).ok_or("exit: no single block at X")?;
    let mut inside = vec![false; program.blocks.len()];
    let mut waiting = vec![e];
    inside[e] = true;
    let mut reaches_x = false;
    while let Some(block) = waiting.pop() {
        for next in program.blocks[block].exit.successors() {
            if next == x {
                reaches_x = true;
                continue;
            }
            if !inside[next] {
                inside[next] = true;
                waiting.push(next);
            }
        }
    }
    if !reaches_x {
        return Err(String::from("exit: X is not reached from E"));
    }
    let (order, _) = reverse_postorder(program);
    let mut reached = vec![false; program.blocks.len()];
    for block in order {
        reached[block] = true;
    }
    if !reached[e] {
        return Err(String::from(
            "entry: E is not reached from the program's entry",
        ));
    }
    for (block, held) in program
        .blocks
        .iter()
        .enumerate()
        .filter(|(block, _)| inside[*block])
    {
        if block != e
            && held
                .predecessors
                .iter()
                .any(|&from| !inside[from] && reached[from])
        {
            return Err(String::from(
                "one entry: an edge from outside enters the walk past E",
            ));
        }
        if held
            .exit
            .successors()
            .any(|next| !inside[next] && next != x)
        {
            return Err(String::from(
                "one exit: an edge leaves the walk elsewhere than to X",
            ));
        }
    }
    let entered = program.blocks[e]
        .predecessors
        .iter()
        .any(|&from| !inside[from] && reached[from]);
    if !entered {
        return Err(String::from(
            "entry: E is not entered from outside the walk",
        ));
    }
    Ok(inside)
}

/// The instructions of the walk whose blocks are `inside`.
fn walk_ops<'a>(program: &'a Program, inside: &'a [bool]) -> impl Iterator<Item = &'a Op> + 'a {
    program
        .blocks
        .iter()
        .enumerate()
        .filter(|(block, _)| inside[*block])
        .flat_map(|(_, held)| held.ops.iter())
}

/// Check two of a walk, its ray and least distance: the node tests in it
/// are exactly the listed ones, the first naming the listed ray.
fn node_tests(walk: &Walk, program: &Program, inside: &[bool]) -> Result<(), String> {
    let walk_ops = || walk_ops(program, inside);
    let tests: Vec<&Op> = walk_ops()
        .filter(|op| op.machine.name().starts_with("image_bvh"))
        .collect();
    let (name, node_dwords) = match walk.bottom {
        None => ("image_bvh64_intersect_ray", 2),
        Some(_) => ("image_bvh_intersect_ray", 1),
    };
    let listed: Vec<u32> = std::iter::once(walk.test).chain(walk.bottom).collect();
    if tests.len() != listed.len()
        || listed.iter().any(|&offset| {
            !tests
                .iter()
                .any(|test| test.machine.offset == offset && test.machine.name() == name)
        })
    {
        return Err(format!(
            "node tests: not exactly the listed ones in the walk, as {name}"
        ));
    }
    let test = tests
        .iter()
        .find(|test| test.machine.offset == walk.test)
        .ok_or("node tests: the listed one is gone")?;
    copied_ray(walk, program, inside, test)?;
    let memory = test
        .fields
        .memory
        .ok_or("node tests: not an image instruction")?;
    let vgprs: Vec<u8> = memory
        .address
        .iter()
        .flatten()
        .flat_map(|&field| registers_of(field))
        .filter_map(super::vgpr_of)
        .collect();
    if vgprs.len() != node_dwords + 10 || vgprs[node_dwords..node_dwords + 7] != walk.ray {
        return Err(String::from(
            "ray: the node test names other registers than the listed ones",
        ));
    }
    if let Minimum::Register { register, test } = walk.minimum {
        if walk_ops().any(|op| written(op, vector(register)).is_some()) {
            return Err(String::from("least distance: the walk writes its register"));
        }
        if !walk_ops().any(|op| op.machine.offset == test && op.read(vector(register)).is_some()) {
            return Err(String::from(
                "least distance: the listed triangle test is not in the walk or does not read it",
            ));
        }
    }
    if let Mask::Register(sgpr) = walk.mask {
        let register = Register::scalar(u16::from(sgpr));
        if walk_ops().any(|op| written(op, register).is_some()) {
            return Err(String::from("instance mask: the walk writes its register"));
        }
        if !walk_ops().any(|op| op.read(register).is_some()) {
            return Err(String::from(
                "instance mask: the walk does not read its register",
            ));
        }
    }
    if let Some(vgpr) = walk.lane_flags {
        let register = vector(vgpr);
        if walk_ops().any(|op| written(op, register).is_some()) {
            return Err(String::from("lane flags: the walk writes their register"));
        }
        if !walk_ops().any(|op| op.read(register).is_some()) {
            return Err(String::from(
                "lane flags: the walk does not read their register",
            ));
        }
    }
    Ok(())
}

/// Check two of a walk's copied ray registers: the value the node test
/// reads in each was written in the walk by a plain copy of its scalar
/// register, which the walk does not write, so the scalar register holds
/// it at E.
fn copied_ray(walk: &Walk, program: &Program, inside: &[bool], test: &Op) -> Result<(), String> {
    for &(vgpr, sgpr) in walk.copies {
        let copy = test
            .read(vector(vgpr))
            .and_then(|value| writer_of(program, value))
            .is_some_and(|(block, _, op)| {
                inside[block]
                    && op.machine.name() == "v_mov_b32"
                    && plain(op)
                    && op.fields.sources[0]
                        == Some(Field::Scalar {
                            code: sgpr,
                            dwords: 1,
                        })
            });
        if !copy {
            return Err(format!(
                "ray: v{vgpr} is not a copy of s{sgpr} the walk makes for its node test"
            ));
        }
        let scalar = Register::scalar(u16::from(sgpr));
        if walk_ops(program, inside).any(|op| written(op, scalar).is_some()) {
            return Err(format!("ray: the walk writes s{sgpr}, which it copies"));
        }
    }
    Ok(())
}

/// Check three of a walk: it stores, exports and sends nothing, and holds
/// no LDS atomic but the exchange that pops its stack.
fn side_effects(program: &Program, inside: &[bool]) -> Result<(), String> {
    for op in walk_ops(program, inside) {
        let name = op.machine.name();
        let memory = matches!(
            op.machine.encoding,
            Encoding::Smem
                | Encoding::Flat
                | Encoding::Global
                | Encoding::Scratch
                | Encoding::Mubuf
                | Encoding::Mtbuf
                | Encoding::Mimg
        );
        if op.machine.encoding == Encoding::Exp
            || memory && (name.contains("store") || name.contains("atomic"))
            || name == "s_sendmsg"
        {
            return Err(String::from(
                "side effects: the walk stores, exports or sends",
            ));
        }
        if op.machine.encoding == Encoding::Ds {
            let gds = op.fields.memory.is_some_and(|memory| memory.flags.gds);
            let plain = [
                "ds_read",
                "ds_write",
                "ds_swizzle",
                "ds_permute",
                "ds_bpermute",
            ]
            .iter()
            .any(|prefix| name.starts_with(prefix));
            if gds || !(plain || name == "ds_wrxchg_rtn_b32") {
                return Err(format!(
                    "side effects: the walk holds an LDS atomic ({name})"
                ));
            }
        }
    }
    Ok(())
}

/// Whether EXEC at X is EXEC at E as the query leaves it: X's first
/// instruction sets EXEC from a register without reading it, or every edge
/// from the walk into X carries E's EXEC. The latter by a must-analysis
/// over the walk of the registers holding E's EXEC, in a wave of 64 lanes
/// the SGPR pairs by their low dwords: a copy carries it, a save of EXEC
/// its old value, an AND or OR of two such registers is it again, and any
/// other write, of either dword of a pair, ends it.
fn exec_kept(program: &Program, inside: &[bool], e: usize, x: usize) -> bool {
    let exec = Register::scalar(u16::from(EXEC));
    let width = if program.wave64 { "_b64" } else { "_b32" };
    let (mov, and, or) = (
        format!("s_mov{width}"),
        format!("s_and{width}"),
        format!("s_or{width}"),
    );
    if let Some(first) = program.blocks[x].ops.first()
        && first.machine.name() == mov
        && written(first, exec).is_some()
        && first.read(exec).is_none()
    {
        return true;
    }
    let low = |registers: &[Register]| match *registers {
        [register] => Some(register),
        [register, _] if program.wave64 => Some(register),
        _ => None,
    };
    let transfer = |held: &mut BTreeSet<Register>, op: &Op| {
        let name = op.machine.name();
        let before = held.clone();
        let sources: Vec<Vec<Register>> = if is_scalar_alu(op) {
            op.fields.sources().map(registers_of).collect()
        } else {
            Vec::new()
        };
        let single = |place: usize| sources.get(place).and_then(|registers| low(registers));
        let destination = if is_scalar_alu(op) {
            op.fields
                .destination
                .map(registers_of)
                .and_then(|registers| low(&registers))
        } else {
            None
        };
        let carried = if name == mov {
            single(0).is_some_and(|source| before.contains(&source))
        } else if name == and || name == or {
            single(0).is_some_and(|source| before.contains(&source))
                && single(1).is_some_and(|source| before.contains(&source))
        } else {
            name.contains("saveexec") && before.contains(&exec)
        };
        for (register, _) in &op.writes {
            held.remove(register);
            if program.wave64 && !register.is_vector() && register.0 % 2 == 1 {
                held.remove(&Register(register.0 - 1));
            }
        }
        if carried && let Some(destination) = destination {
            held.insert(destination);
        }
    };
    let (order, _) = reverse_postorder(program);
    let mut out: Vec<Option<BTreeSet<Register>>> = vec![None; program.blocks.len()];
    let mut changed = true;
    while changed {
        changed = false;
        for &block in order.iter().filter(|&&block| inside[block]) {
            let mut held: Option<BTreeSet<Register>> = (block == e).then(|| BTreeSet::from([exec]));
            for &from in program.blocks[block]
                .predecessors
                .iter()
                .filter(|&&from| inside[from])
            {
                if let Some(left) = &out[from] {
                    held = Some(match held {
                        None => left.clone(),
                        Some(now) => now.intersection(left).copied().collect(),
                    });
                }
            }
            let Some(mut held) = held else {
                continue;
            };
            for op in &program.blocks[block].ops {
                transfer(&mut held, op);
            }
            if out[block].as_ref() != Some(&held) {
                out[block] = Some(held);
                changed = true;
            }
        }
    }
    program.blocks[x]
        .predecessors
        .iter()
        .filter(|&&from| inside[from])
        .all(|&from| out[from].as_ref().is_some_and(|left| left.contains(&exec)))
}

/// Whether `op` reads `register` only as the committed-status test reads a
/// node pointer: a compare of it with 0 for equality, or its bit 2, which
/// gives the same for the walk's pointer and the query's value.
pub(super) fn status_test(op: &Op, register: Register) -> bool {
    let Some(vgpr) = super::vgpr_of(register) else {
        return scalar_status_test(op, register);
    };
    if !is_vector_alu(op) || !plain(op) {
        return false;
    }
    let constant = match op.machine.name() {
        "v_cmp_eq_u32" | "v_cmp_ne_u32" | "v_cmpx_eq_u32" | "v_cmpx_ne_u32" | "v_cmp_eq_i32"
        | "v_cmp_ne_i32" | "v_cmpx_eq_i32" | "v_cmpx_ne_i32" => 128,
        "v_and_b32" => 132,
        _ => return false,
    };
    let this = Some(Field::Vector {
        register: vgpr,
        dwords: 1,
    });
    let value = Some(Field::Inline(constant));
    let sources = [op.fields.sources[0], op.fields.sources[1]];
    op.fields.sources[2].is_none() && (sources == [value, this] || sources == [this, value])
}

/// Whether `op` reads the scalar register `register` only as the status
/// test reads a scalar node pointer: a scalar compare of it with 0 for
/// equality.
fn scalar_status_test(op: &Op, register: Register) -> bool {
    let Ok(code) = u8::try_from(register.0) else {
        return false;
    };
    if op.machine.encoding != Encoding::Sopc
        || !matches!(
            op.machine.name(),
            "s_cmp_eq_u32" | "s_cmp_lg_u32" | "s_cmp_eq_i32" | "s_cmp_lg_i32"
        )
    {
        return false;
    }
    let this = Some(Field::Scalar { code, dwords: 1 });
    let zero = Some(Field::Inline(128));
    let sources = [op.fields.sources[0], op.fields.sources[1]];
    sources == [zero, this] || sources == [this, zero]
}
