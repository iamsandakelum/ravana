//! What lanes read of what the walks leave: check four, that what a walk
//! defines and a lane may read after its X is only its listed outputs and
//! what a body reads of the walk only its candidate registers; that the
//! node pointers a walk leaves are read after X only by the status test
//! and, where fields are loaded, by address arithmetic; and that the code
//! kept outside the walks runs under no condition a walk makes.

use std::collections::BTreeSet;

use super::Listed;
use super::checks::{End, Range, data_sources, reads_of, status_test, walk_defs};
use super::lanes::{ANYWHERE, Lanes, Live, Reads, TOO_LARGE, other_lanes};
use super::{Meaning, vector};
use crate::front::ir::{Exit, Op, Program};
use crate::isa::effects::Register;
use crate::isa::fields::EXEC;
use crate::lanes::bdd::Node;

/// EXEC's low dword.
const EXEC_LOW: Register = Register::scalar(EXEC as u16);

/// Which reads the live analysis passes over: an instruction's read of a
/// register.
type Skip<'a> = &'a dyn Fn(&Op, Register) -> bool;

/// Which registers the live analysis follows.
type Tracked<'a> = &'a dyn Fn(Register) -> bool;

/// EXEC's high dword, the upper lanes of a wave of 64.
const EXEC_HIGH: Register = Register::scalar(EXEC as u16 + 1);

/// Whether `register` is a dword of EXEC: the lanes a walk's query runs,
/// left as at E where the checks of EXEC at X hold, and those a body
/// runs under, the candidate's.
fn exec_dword(register: Register) -> bool {
    register == EXEC_LOW || register == EXEC_HIGH
}

/// Adds `nodes`' lanes to `reads` at block `at`.
fn add_read(lanes: &mut Lanes<'_>, live: &mut Live, register: Register, at: usize, node: Node) {
    if node == Node::FALSE {
        return;
    }
    let entry = live
        .entry(register)
        .or_default()
        .entry(at)
        .or_insert(Node::FALSE);
    *entry = lanes.or(*entry, node);
}

/// The checks made on the lane conditions: check four, the reads of the
/// node pointers the walks leave, and the structure memory's. Each walk's
/// registers are followed apart from the others', as no register's reads
/// change another's, and the conditions a walk's check makes are given
/// back after it, so a program of many walks needs no more room than its
/// largest walk.
pub(super) fn lane_checks(
    listed: &Listed,
    program: &Program,
    lanes: &mut Lanes<'_>,
    walks: &[Vec<bool>],
    ends: &[End<'_>],
    ranges: &[Option<Range>],
) -> Result<(), String> {
    for block in 0..program.blocks.len() {
        if lanes.walk_of[block].is_some() || lanes.index[block] == usize::MAX {
            continue;
        }
        let mark = lanes.mark();
        for place in 0..program.blocks[block].ops.len() {
            if let Some(guard) = lanes.guards[block][place]
                && lanes.forget_walks(guard) != guard
            {
                return Err(format!(
                    "the code at {:#x} outside the walks runs under a condition a walk makes",
                    program.blocks[block].ops[place].machine.offset
                ));
            }
        }
        lanes.rollback(mark);
    }
    for (walk, (inside, end)) in walks.iter().zip(ends).enumerate() {
        let defined = walk_defs(program, inside, end.body.as_ref(), end.vcc_kept);
        let mark = lanes.mark();
        let tracked = |register: Register| defined.contains(&register);
        let starts: Vec<usize> = std::iter::once(end.x)
            .chain(end.body.as_ref().map(|range| range.c.0))
            .collect();
        let domain = reached_from(program, &starts);
        let (live, at_c) = lane_live_in(
            program,
            lanes,
            ends,
            (&|_, _| false, &tracked),
            Some(&domain),
        )?;
        let x = x_reach(lanes, walk, end.x);
        let read = live[end.x].iter().find(|&(register, reads)| {
            !exec_dword(*register)
                && defined.contains(register)
                && !end.walk.output(*register)
                && may_read(lanes, x, reads)
        });
        if let Some((register, reads)) = read {
            return Err(format!(
                "walk {walk} (E {:#x}): live out: {}, which the walk defines (at {}), may be read after X (in the blocks at {}; by other lanes at {}) and is not listed",
                end.walk.entry,
                named(*register),
                offsets(&writers(program, inside, *register)),
                offsets(&read_blocks(program, reads)),
                offsets(&across(program, lanes, *register)),
            ));
        }
        if let Some(range) = &end.body {
            let across = across_body(program, lanes, range);
            let into = at_c[walk].iter().find(|&(register, reads)| {
                !exec_dword(*register)
                    && defined.contains(register)
                    && !end.walk.candidate(*register)
                    && reads.keys().any(|&block| {
                        if block == ANYWHERE {
                            across.contains(register)
                        } else {
                            range.blocks[block]
                        }
                    })
            });
            if let Some((register, _)) = into {
                return Err(format!(
                    "walk {walk} (E {:#x}): live into the body: {register:?}, which the walk defines, is read in the body and is not a candidate register",
                    end.walk.entry
                ));
            }
        }
        lanes.rollback(mark);
    }
    let mark = lanes.mark();
    pointer_reads(listed, program, lanes, ends)?;
    lanes.rollback(mark);
    super::memory::check(listed, program, lanes, walks, ranges)
        .map_err(|why| format!("structure memory: {why}"))
}

/// The blocks reached from `starts`, themselves among them.
fn reached_from(program: &Program, starts: &[usize]) -> Vec<bool> {
    let mut reached = vec![false; program.blocks.len()];
    let mut waiting: Vec<usize> = starts.to_vec();
    while let Some(block) = waiting.pop() {
        if !std::mem::replace(&mut reached[block], true) {
            waiting.extend(program.blocks[block].exit.successors());
        }
    }
    reached
}

/// The VGPRs the instructions of the body `range` read from other lanes:
/// what another lane holds while the body runs, which for a lane still at
/// C is what the walk left it. A read of other lanes outside the body runs
/// while no lane stands in it, and sees what the walk leaves after X.
fn across_body(program: &Program, lanes: &Lanes<'_>, range: &Range) -> BTreeSet<Register> {
    let mut read = BTreeSet::new();
    for (block, held) in program.blocks.iter().enumerate() {
        for (place, op) in held.ops.iter().enumerate() {
            if range.contains(block, place)
                && other_lanes(op, &lanes.own)
                && !op.machine.name().starts_with("v_readfirstlane")
            {
                read.extend(
                    reads_of(program, op)
                        .into_iter()
                        .filter(|register| register.is_vector()),
                );
            }
        }
    }
    read
}

/// A node pointer a walk leaves is read after X only by the status test
/// and, in a program that loads fields, by address arithmetic.
fn pointer_reads(
    listed: &Listed,
    program: &Program,
    lanes: &mut Lanes<'_>,
    ends: &[End<'_>],
) -> Result<(), String> {
    let fields = listed
        .walks
        .iter()
        .any(|walk| !walk.loads.is_empty() || walk.body.is_some());
    let pointers: Vec<Register> = listed
        .walks
        .iter()
        .flat_map(|walk| {
            walk.outputs
                .iter()
                .filter(|(_, meaning)| meaning.pointer())
                .map(|&(output, _)| vector(output))
        })
        .collect();
    let skip = |op: &Op, register: Register| {
        pointers.contains(&register)
            && (status_test(op, register)
                || fields && data_sources(op).is_some_and(|data| data.contains(&register)))
    };
    let tracked = |register: Register| pointers.contains(&register);
    let other = lane_live_in(program, lanes, ends, (&skip, &tracked), None)?.0;
    for (walk, end) in ends.iter().enumerate() {
        let held = end.walk;
        let hits = held
            .outputs
            .iter()
            .filter(|&&(_, meaning)| meaning == Meaning::Hit)
            .count();
        if hits != 1 {
            return Err(format!(
                "walk {walk} (E {:#x}): not exactly one hit output",
                held.entry
            ));
        }
        let distances = held
            .outputs
            .iter()
            .filter(|&&(_, meaning)| meaning == Meaning::Distance)
            .count();
        if distances > 1 {
            return Err(format!(
                "walk {walk} (E {:#x}): more than one committed distance output",
                held.entry
            ));
        }
        let x = x_reach(lanes, walk, end.x);
        for &(output, meaning) in held.outputs.iter().filter(|(_, meaning)| meaning.pointer()) {
            let read = other[end.x]
                .get(&vector(output))
                .is_some_and(|reads| may_read(lanes, x, reads));
            if read {
                let what = if meaning == Meaning::Hit {
                    "hit"
                } else {
                    "instance"
                };
                return Err(format!(
                    "walk {walk} (E {:#x}): {what} output v{output} may be read after X other than by the status test",
                    held.entry
                ));
            }
        }
    }
    Ok(())
}

/// The registers live into each block as one lane runs the program with
/// each walk a query: E reads the query's inputs and EXEC and goes to the
/// loop head, which goes to the committed step and X, and with a body to
/// the candidate step and C; the body's instruction before J goes back to
/// the head, and J reads the decision register in the lanes J runs in, as
/// the commit step reads it there alone. Each read keeps the lanes
/// in which it still sees the value: a vector write under a guard takes the
/// guard's lanes out of them, any other write ends it. A read `skip` holds
/// for does not count, and only the registers `tracked` holds are followed,
/// each register's reads being followed apart from the others'; where a
/// `domain` is given, only its blocks are, which must take in every
/// successor of each of them, as what is live at a block comes from its
/// successors alone. Also, per walk, what is live at its body's C.
pub(super) fn lane_live_in(
    program: &Program,
    lanes: &mut Lanes<'_>,
    ends: &[End<'_>],
    (skip, tracked): (Skip<'_>, Tracked<'_>),
    domain: Option<&[bool]>,
) -> Result<(Vec<Live>, Vec<Live>), String> {
    let skip = |op: &Op, register: Register| skip(op, register) || !tracked(register);
    let guarded: Vec<bool> = ends
        .iter()
        .map(|end| entry_guarded(program, &lanes.guards, end.e))
        .collect();
    let mut live: Vec<Live> = vec![Live::default(); program.blocks.len()];
    let mut at_c: Vec<Live> = vec![Live::default(); ends.len()];
    let mut changed = true;
    while changed {
        if lanes.overflowed() {
            return Err(String::from(TOO_LARGE));
        }
        changed = false;
        for block in (0..program.blocks.len()).rev() {
            if domain.is_some_and(|domain| !domain[block]) {
                continue;
            }
            if let Some(walk) = ends.iter().position(|end| end.e == block) {
                let mut now = head(lanes, ends, &guarded, &live, &at_c, walk);
                for register in ends[walk].walk.inputs().into_iter().chain([EXEC_LOW]) {
                    if tracked(register) {
                        add_read(lanes, &mut now, register, block, Node::TRUE);
                    }
                }
                if now != live[block] {
                    live[block] = now;
                    changed = true;
                }
                continue;
            }
            let in_body = ends.iter().enumerate().find_map(|(walk, end)| {
                end.body
                    .as_ref()
                    .filter(|range| range.blocks[block])
                    .map(|range| (walk, range.clone()))
            });
            if let Some((walk, range)) = in_body {
                let from = if block == range.c.0 { range.c.1 } else { 0 };
                let (to, mut now) = if block == range.j.0 {
                    let mut after = head(lanes, ends, &guarded, &live, &at_c, walk);
                    let decision = ends[walk]
                        .walk
                        .body
                        .as_ref()
                        .map_or(0, |body| body.decision);
                    let at_j = lanes.guards[block][range.j.1].unwrap_or(Node::TRUE);
                    if tracked(vector(decision)) {
                        add_read(lanes, &mut after, vector(decision), block, at_j);
                    }
                    (range.j.1, after)
                } else {
                    (
                        program.blocks[block].ops.len(),
                        successors(program, lanes, &live, block)?,
                    )
                };
                backward(program, lanes, block, from..to, &mut now, &skip);
                let into = if block == range.c.0 {
                    &mut at_c[walk]
                } else {
                    &mut live[block]
                };
                if now != *into {
                    *into = now;
                    changed = true;
                }
                continue;
            }
            if lanes.walk_of[block].is_some() {
                continue;
            }
            let mut now = successors(program, lanes, &live, block)?;
            backward(
                program,
                lanes,
                block,
                0..program.blocks[block].ops.len(),
                &mut now,
                &skip,
            );
            if now != live[block] {
                live[block] = now;
                changed = true;
            }
        }
    }
    Ok((live, at_c))
}

/// What is live at the end of `block`: what its successors read, each read
/// carried back over its edge.
fn successors(
    program: &Program,
    lanes: &mut Lanes<'_>,
    live: &[Live],
    block: usize,
) -> Result<Live, String> {
    let edges = match program.blocks[block].exit {
        Exit::Jump(to) => vec![(to, true)],
        Exit::Branch { taken, not_taken } => vec![(taken, true), (not_taken, false)],
        Exit::End => Vec::new(),
        Exit::Indirect => return Err(String::from("live out: an indirect branch")),
    };
    let mut now = Live::new();
    for (to, taken) in edges {
        let Some(nth) = lanes.incoming[to]
            .iter()
            .position(|&edge| edge == (block, taken))
        else {
            continue;
        };
        for (register, reads) in &live[to] {
            for (&at, &node) in reads {
                let node = if at == ANYWHERE {
                    Node::TRUE
                } else {
                    lanes.carry_back(node, to, nth)
                };
                add_read(lanes, &mut now, *register, at, node);
            }
        }
    }
    Ok(now)
}

/// What is live at walk `walk`'s loop head, as E and J see it: what X and
/// the body's C leave live, with what the walk's atoms said forgotten.
fn head(
    lanes: &mut Lanes<'_>,
    ends: &[End<'_>],
    guarded: &[bool],
    live: &[Live],
    at_c: &[Live],
    walk: usize,
) -> Live {
    let end = &ends[walk];
    let mut now = live[end.x].clone();
    if !guarded[walk] {
        now.retain(|register, _| !end.walk.output(*register));
    }
    if end.body.is_some() {
        for (register, reads) in &at_c[walk] {
            if guarded[walk] || !end.walk.candidate(*register) {
                for (&at, &node) in reads {
                    add_read(lanes, &mut now, *register, at, node);
                }
            }
        }
    }
    for reads in now.values_mut() {
        for (&at, node) in reads.iter_mut() {
            if at != ANYWHERE {
                *node = lanes.forget_walk(*node, walk, &[]);
            }
        }
    }
    now
}

/// [`lane_live_in`] over the instructions `range` of block `block`, from
/// `now`, live after them, to live before them. A read of other lanes'
/// registers sees them wherever those lanes are, but a first-lane read
/// reads a lane that runs it, at this place, so it sees what that lane's
/// own way left: a read in the lanes that run it, as any other.
fn backward(
    program: &Program,
    lanes: &mut Lanes<'_>,
    block: usize,
    range: std::ops::Range<usize>,
    now: &mut Live,
    skip: &dyn Fn(&Op, Register) -> bool,
) {
    let held = &program.blocks[block];
    for place in range.rev() {
        let op = &held.ops[place];
        let guard = lanes.guards[block][place];
        for (register, _) in &op.writes {
            let Some(reads) = now.get_mut(register) else {
                continue;
            };
            match guard {
                Some(guard) if register.is_vector() => {
                    let outside = lanes.not(guard);
                    for (&at, node) in reads.iter_mut() {
                        if at != ANYWHERE {
                            *node = lanes.and(*node, outside);
                        }
                    }
                    reads.retain(|_, node| *node != Node::FALSE);
                }
                _ => reads.retain(|&at, _| at == ANYWHERE),
            }
            if reads.is_empty() {
                now.remove(register);
            }
        }
        let anywhere =
            other_lanes(op, &lanes.own) && !op.machine.name().starts_with("v_readfirstlane");
        for register in reads_of(program, op) {
            if skip(op, register) {
                continue;
            }
            if anywhere && register.is_vector() {
                add_read(lanes, now, register, ANYWHERE, Node::TRUE);
            } else {
                add_read(lanes, now, register, block, guard.unwrap_or(Node::TRUE));
            }
        }
    }
}

/// Whether one of `reads` may see a value a lane holds entering X: some
/// lane can enter X, `x` saying what holds there, and the read's block with
/// what is left of the read's condition holding.
pub(super) fn may_read(lanes: &mut Lanes<'_>, x: Node, reads: &Reads) -> bool {
    reads.iter().any(|(&at, &node)| {
        at == ANYWHERE || {
            let reach = lanes.reach[at];
            lanes.meet(&[(x, true), (reach, true), (node, true)])
        }
    })
}

/// What holds in every lane entering walk `walk`'s X, block `x`, with what
/// the walk and the loops around X say forgotten.
pub(super) fn x_reach(lanes: &mut Lanes<'_>, walk: usize, x: usize) -> Node {
    let reach = lanes.reach[x];
    let around = lanes.within[x].clone();
    lanes.forget_walk(reach, walk, &around)
}

/// Whether a lane may reach block `e` outside EXEC, where the query would
/// keep its outputs' old values: the guard of E's first vector instruction
/// if nothing before it writes EXEC; otherwise taken as guarded.
fn entry_guarded(program: &Program, guards: &[Vec<Option<Node>>], e: usize) -> bool {
    for (place, op) in program.blocks[e].ops.iter().enumerate() {
        if op.writes.iter().any(|&(register, _)| exec_dword(register)) || guards[e][place].is_some()
        {
            return true;
        }
        let scalar = matches!(
            op.machine.encoding,
            crate::isa::Encoding::Sop1
                | crate::isa::Encoding::Sop2
                | crate::isa::Encoding::Sopc
                | crate::isa::Encoding::Sopk
                | crate::isa::Encoding::Sopp
                | crate::isa::Encoding::Smem
        );
        if !scalar {
            return false;
        }
    }
    true
}

/// `register` as the listings name it: `v<n>`, `s<n>` or SCC.
pub(super) fn named(register: Register) -> String {
    match super::vgpr_of(register) {
        Some(vgpr) => format!("v{vgpr}"),
        None if register == Register::SCC => String::from("SCC"),
        None => format!("s{}", register.0),
    }
}

/// The offsets of the instructions in the walk whose blocks are `inside`
/// that write `register`.
fn writers(program: &Program, inside: &[bool], register: Register) -> Vec<u32> {
    program
        .blocks
        .iter()
        .enumerate()
        .filter(|(block, _)| inside[*block])
        .flat_map(|(_, held)| held.ops.iter())
        .filter(|op| op.writes.iter().any(|&(written, _)| written == register))
        .map(|op| op.machine.offset)
        .collect()
}

/// The offsets of the blocks `reads` names, the reads of other lanes as
/// none.
fn read_blocks(program: &Program, reads: &Reads) -> Vec<u32> {
    reads
        .keys()
        .filter_map(|&block| program.blocks.get(block).map(|held| held.offset))
        .collect()
}

/// The offsets of the instructions that read `register` from other lanes.
fn across(program: &Program, lanes: &Lanes<'_>, register: Register) -> Vec<u32> {
    program
        .blocks
        .iter()
        .flat_map(|held| held.ops.iter())
        .filter(|op| other_lanes(op, &lanes.own) && op.read(register).is_some())
        .map(|op| op.machine.offset)
        .collect()
}

/// `offsets` as a short list of hex numbers.
fn offsets(offsets: &[u32]) -> String {
    let shown: Vec<String> = offsets
        .iter()
        .take(6)
        .map(|offset| format!("{offset:#x}"))
        .collect();
    if offsets.len() > shown.len() {
        format!(
            "{} and {} more",
            shown.join(", "),
            offsets.len() - shown.len()
        )
    } else {
        shown.join(", ")
    }
}
