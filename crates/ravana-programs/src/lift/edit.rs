//! The replacement itself, on the program form the checks passed: a walk
//! without a body becomes one query step at E, which goes straight to X,
//! its listed field loads after X copies of the committed field registers
//! the step fills; a
//! walk with a body becomes a loop of query steps around the body, which
//! stays as it is: E traces the ray and goes to the loop's head, the head
//! steps the query and, where it has a candidate, goes through the
//! candidate step to C, the body goes from J through the commit step back
//! to the head, and where the query is done the head goes through the
//! committed step to X. In the 32-bit form, where the whole wave walks the
//! top level together so that every lane in a body stands at one instance,
//! the candidate step goes on to a loop that runs the body for the lanes of
//! one candidate instance a pass, the first lane's, until none is left, and
//! then back to the head. Every listed load of a root becomes the constant
//! 1, and every listed field load a copy of its field's register. The form is
//! then made again. Where the walks stay, as the structures are not built,
//! only the listed loads of the roots change, each to one constant.

use super::checks::{Plan, Planned, Range};
use super::query::{LANE_VIEW, QueryOp, Step};
use super::{CANDIDATE_FIELDS, NodeField, PROCEED};
use crate::front::ir::{Block, Exit, Op, Program, Value};
use crate::front::rebuild::rebuilt;
use crate::isa::effects::effects;
use crate::isa::fields::{VCC, fields};
use crate::isa::{self, Instruction};

/// The VOP1 dword of `v_mov_b32` with no registers named.
const V_MOV: u32 = 0x7E00_0000 | (1 << 9);

/// The SOP1 dword of `s_mov_b32` with no registers named.
const S_MOV: u32 = 0xBE80_0000 | (3 << 8);

/// The SOP1 dword of `s_mov_b64` with no registers named.
const S_MOV_64: u32 = 0xBE80_0000 | (4 << 8);

/// The VOPC dword of `v_cmp_ne_u32` with no registers named.
const V_CMP_NE: u32 = 0x7C00_0000 | (0xC5 << 17);

/// The SOPP dword of `s_cbranch_vccz`.
const BRANCH_VCCZ: u32 = 0xBF80_0000 | (6 << 16);

/// The SOPP dword of `s_cbranch_execnz`.
const BRANCH_EXECNZ: u32 = 0xBF80_0000 | (9 << 16);

/// The VOP1 dword of `v_readfirstlane_b32` with no registers named.
const READ_FIRST_LANE: u32 = 0x7E00_0000 | (2 << 9);

/// The VOPC dword of `v_cmpx_eq_u32` with no registers named.
const V_CMPX_EQ: u32 = 0x7C00_0000 | (0xD2 << 17);

/// The SOP2 dword of `s_andn2_b32` with no registers named.
const S_ANDN2: u32 = 0x8000_0000 | (20 << 23);

/// The SOP2 dword of `s_andn2_b64` with no registers named.
const S_ANDN2_64: u32 = 0x8000_0000 | (21 << 23);

/// The scalar source code of EXEC's low dword.
const EXEC_LOW: u32 = 126;

/// The source code of the first VGPR.
const FIRST_VGPR: u32 = 256;

/// The source code of an inline constant 0.
const ZERO: u32 = 128;

/// What a listed load becomes.
#[derive(Debug, Clone, Copy)]
enum Source {
    /// An inline constant, 0 to 64.
    Constant(u8),
    /// A VGPR.
    Register(u8),
}

/// `program` with the replacement `plan` was checked for, in the program
/// form anew.
pub(super) fn apply(plan: &Plan, program: &Program) -> Result<Program, String> {
    let (wave64, vgprs) = (program.wave64, program.vgprs);
    rebuilt(program, |blocks| edit(plan, blocks, wave64, vgprs)).map_err(|error| error.to_string())
}

/// `program` with the loads of walks' roots at `offsets` made the
/// constant `root`, 0 to 64, the walks kept, in the program form anew.
pub(super) fn roots(offsets: &[u32], program: &Program, root: u8) -> Result<Program, String> {
    let (wave64, vgprs) = (program.wave64, program.vgprs);
    rebuilt(program, |blocks| {
        offsets.iter().try_for_each(|&offset| {
            replace_load(blocks, offset, Source::Constant(root), wave64, vgprs)
        })
    })
    .map_err(|error| error.to_string())
}

/// The replacement on the blocks, their joins and values taken out; the
/// program's start makes each set of spares and committed fields walks
/// with a body take 0 once, walks sharing a set sharing its step.
fn edit(
    plan: &Plan,
    blocks: &mut Vec<Block>,
    wave64: bool,
    vgprs: u16,
) -> Result<(), &'static str> {
    let mut zeroed: Vec<(u8, u8)> = Vec::new();
    for planned in &plan.walks {
        let walk = planned.walk;
        if let Some(range) = &planned.body {
            for &root in walk.roots {
                replace_load(blocks, root, Source::Constant(1), wave64, vgprs)?;
            }
            body_loop(planned, range, blocks, wave64, vgprs)?;
            if !zeroed.contains(&(planned.spare, planned.fields)) {
                zeroed.push((planned.spare, planned.fields));
                let init = planned.query(Step::Init);
                let start = blocks.first().map_or(0, |block| block.offset);
                if let Some(first) = blocks.first_mut() {
                    first.ops.insert(0, init.op(start, wave64));
                }
            }
        } else {
            let e = position(blocks, walk.entry).ok_or("E")?;
            let x = position(blocks, walk.exit).ok_or("X")?;
            blocks[e].ops = vec![planned.query(Step::Query).op(walk.entry, wave64)];
            blocks[e].exit = Exit::Jump(x);
            field_loads(planned, blocks, wave64, vgprs)?;
            for &root in walk.roots {
                replace_load(blocks, root, Source::Constant(1), wave64, vgprs)?;
            }
        }
    }
    Ok(())
}

/// The first block at `offset`.
fn position(blocks: &[Block], offset: u32) -> Option<usize> {
    blocks.iter().position(|block| block.offset == offset)
}

/// The op of the machine instruction `machine`, its values not yet named.
fn op_of(machine: Instruction, wave64: bool, vgprs: u16) -> Result<Op, &'static str> {
    let read = fields(&machine, wave64);
    let access = effects(&machine, &read, wave64, vgprs)
        .ok()
        .flatten()
        .ok_or("an instruction the replacement makes has no effects")?;
    let mut reads = access.reads;
    for register in &access.writes {
        if register.is_vector() && !reads.contains(register) {
            reads.push(*register);
        }
    }
    Ok(Op {
        machine,
        fields: read,
        reads: reads
            .into_iter()
            .map(|register| (register, Value::UNSET))
            .collect(),
        writes: access
            .writes
            .into_iter()
            .map(|register| (register, Value::UNSET))
            .collect(),
    })
}

/// The op of the one-dword instruction `word` at `offset`, checked to
/// decode as `name`.
fn encoded(
    word: u32,
    name: &str,
    offset: u32,
    wave64: bool,
    vgprs: u16,
) -> Result<Op, &'static str> {
    let mut machine = isa::instruction(&word.to_le_bytes(), 0)
        .map_err(|_| "an instruction the replacement makes does not decode")?;
    if machine.name() != name {
        return Err("an instruction the replacement makes decodes otherwise");
    }
    machine.offset = offset;
    op_of(machine, wave64, vgprs)
}

/// The listed load at `offset`, in every block holding it, replaced by a
/// copy of `from` into its destination: `v_mov_b32` or `s_mov_b32`.
fn replace_load(
    blocks: &mut [Block],
    offset: u32,
    from: Source,
    wave64: bool,
    vgprs: u16,
) -> Result<(), &'static str> {
    let mut found = false;
    for block in blocks.iter_mut() {
        for op in block
            .ops
            .iter_mut()
            .filter(|op| op.machine.offset == offset)
        {
            found = true;
            let source = match from {
                Source::Constant(value) if value <= 64 => ZERO + u32::from(value),
                Source::Register(vgpr) => 256 + u32::from(vgpr),
                Source::Constant(_) => return Err("a listed load's replacement"),
            };
            let destination = op.writes.first().map(|&(register, _)| register);
            let replaced = match (destination.and_then(super::vgpr_of), destination, from) {
                (Some(vgpr), _, _) => encoded(
                    V_MOV | (u32::from(vgpr) << 17) | source,
                    "v_mov_b32",
                    offset,
                    wave64,
                    vgprs,
                )?,
                (None, Some(register), Source::Constant(_)) if register.0 < u16::from(VCC) => {
                    encoded(
                        S_MOV | (u32::from(register.0) << 16) | source,
                        "s_mov_b32",
                        offset,
                        wave64,
                        vgprs,
                    )?
                }
                _ => return Err("a listed load's destination"),
            };
            *op = replaced;
        }
    }
    if found { Ok(()) } else { Err("a listed load") }
}

/// The listed field loads of the walk `planned`, after X and in its body,
/// each made a copy of its field's register, 0 for a base and the other
/// constants, or a field step for a field the host's copies hold; after X
/// of a group whose walks trace two views, one that reads the lane's view.
fn field_loads(
    planned: &Planned,
    blocks: &mut [Block],
    wave64: bool,
    vgprs: u16,
) -> Result<(), &'static str> {
    let walk = planned.walk;
    let candidate = planned.query(Step::Candidate);
    let first = candidate.spare + CANDIDATE_FIELDS;
    let views = if super::group_view(planned.ordinal).is_some() {
        LANE_VIEW
    } else {
        0
    };
    let loads = walk
        .loads
        .iter()
        .map(|&(offset, field)| (offset, field, planned.fields, views))
        .chain(
            walk.body
                .iter()
                .flat_map(|body| body.loads)
                .map(|&(offset, field)| (offset, field, first, 0)),
        );
    for (offset, field, fields, views) in loads {
        if let Some(code) = field.copied() {
            let step = QueryOp::field(planned.ordinal, fields, code | views, 0);
            field_step(blocks, offset, step, wave64)?;
            continue;
        }
        let from = field
            .slot()
            .map_or(Source::Constant(0), |slot| Source::Register(fields + slot));
        replace_load(blocks, offset, from, wave64, vgprs)?;
    }
    Ok(())
}

/// The listed load at `offset`, in every block holding it, replaced by the
/// field step `step` writing the VGPRs it wrote.
fn field_step(
    blocks: &mut [Block],
    offset: u32,
    step: QueryOp,
    wave64: bool,
) -> Result<(), &'static str> {
    let mut found = false;
    for block in blocks.iter_mut() {
        for op in block
            .ops
            .iter_mut()
            .filter(|op| op.machine.offset == offset)
        {
            let target = op
                .writes
                .first()
                .and_then(|&(register, _)| super::vgpr_of(register))
                .ok_or("a listed load's destination")?;
            *op = QueryOp { target, ..step }.op(offset, wave64);
            found = true;
        }
    }
    if found { Ok(()) } else { Err("a listed load") }
}

/// The instructions of the loop that runs a body in the 32-bit form for
/// the lanes of one candidate instance a pass.
struct Serving {
    /// After the candidate step: the lanes entering kept.
    enter: Vec<Op>,
    /// A pass's start, before C: the lanes not yet served kept, the first
    /// one's instance read, and only the lanes at it left running.
    pass: Vec<Op>,
    /// After the commit step: the served lanes taken out, and round
    /// again while lanes are left.
    after: Vec<Op>,
    /// On the way back to the head: the lanes entering running again.
    leave: Vec<Op>,
}

/// The serving loop's instructions for its scalar registers, those of the
/// lanes entering, of the lanes not yet served and of the instance a pass
/// serves, and the VGPR `index` holding each lane's candidate instance's
/// index, at C and J's offsets `at`.
fn serving(
    [entering, left, instance]: [u8; 3],
    index: u8,
    at: (u32, u32),
    wave64: bool,
    vgprs: u16,
) -> Result<Serving, &'static str> {
    let (c, j) = at;
    let (mov, mov_name, andn2, andn2_name) = if wave64 {
        (S_MOV_64, "s_mov_b64", S_ANDN2_64, "s_andn2_b64")
    } else {
        (S_MOV, "s_mov_b32", S_ANDN2, "s_andn2_b32")
    };
    let (entering, left, instance, index) = (
        u32::from(entering),
        u32::from(left),
        u32::from(instance),
        u32::from(index),
    );
    let copy = |to: u32, from: u32, offset: u32| {
        encoded(mov | (to << 16) | from, mov_name, offset, wave64, vgprs)
    };
    Ok(Serving {
        enter: vec![copy(entering, EXEC_LOW, c)?],
        pass: vec![
            encoded(
                READ_FIRST_LANE | (instance << 17) | (FIRST_VGPR + index),
                "v_readfirstlane_b32",
                c,
                wave64,
                vgprs,
            )?,
            copy(left, EXEC_LOW, c)?,
            encoded(
                V_CMPX_EQ | (index << 9) | instance,
                "v_cmpx_eq_u32",
                c,
                wave64,
                vgprs,
            )?,
        ],
        after: vec![
            encoded(
                andn2 | (EXEC_LOW << 16) | (EXEC_LOW << 8) | left,
                andn2_name,
                j,
                wave64,
                vgprs,
            )?,
            encoded(BRANCH_EXECNZ, "s_cbranch_execnz", j, wave64, vgprs)?,
        ],
        leave: vec![copy(EXEC_LOW, entering, j)?],
    })
}

/// The moves of the register that keeps VCC around the loop replacing
/// the walk `planned`: into it at E, back out of it at the committed
/// step; none where the walk writes VCC itself.
fn vcc_moves(
    planned: &Planned,
    wave64: bool,
    vgprs: u16,
) -> Result<(Vec<Op>, Vec<Op>), &'static str> {
    let Some(keeper) = planned.vcc else {
        return Ok((Vec::new(), Vec::new()));
    };
    let (vcc, keeper, walk) = (u32::from(VCC), u32::from(keeper), planned.walk);
    let (mov, name) = if wave64 {
        (S_MOV_64, "s_mov_b64")
    } else {
        (S_MOV, "s_mov_b32")
    };
    Ok((
        vec![encoded(
            mov | (keeper << 16) | vcc,
            name,
            walk.entry,
            wave64,
            vgprs,
        )?],
        vec![encoded(
            mov | (vcc << 16) | keeper,
            name,
            walk.exit,
            wave64,
            vgprs,
        )?],
    ))
}

/// The head of the loop replacing the walk `planned`: the proceed step,
/// the test of its flag and the branch out where no lane has a
/// candidate.
fn head_ops(planned: &Planned, wave64: bool, vgprs: u16) -> Result<Vec<Op>, &'static str> {
    let entry = planned.walk.entry;
    let flag = u32::from(planned.query(Step::Proceed).spare + PROCEED);
    Ok(vec![
        planned.query(Step::Proceed).op(entry, wave64),
        encoded(
            V_CMP_NE | (flag << 9) | ZERO,
            "v_cmp_ne_u32",
            entry,
            wave64,
            vgprs,
        )?,
        encoded(BRANCH_VCCZ, "s_cbranch_vccz", entry, wave64, vgprs)?,
    ])
}

/// The loop that replaces a walk with a body, as the module says.
fn body_loop(
    planned: &Planned,
    range: &Range,
    blocks: &mut Vec<Block>,
    wave64: bool,
    vgprs: u16,
) -> Result<(), &'static str> {
    let walk = planned.walk;
    let body = walk.body.as_ref().ok_or("a body")?;
    let x = planned.x;
    let e = planned.e;
    let candidate = planned.query(Step::Candidate);
    field_loads(planned, blocks, wave64, vgprs)?;
    let count = blocks.len();
    let (head, step, commit, out) = (count, count + 1, count + 2, count + 3);
    let block = |offset: u32, ops: Vec<Op>, exit: Exit| Block {
        offset,
        predecessors: Vec::new(),
        phis: Vec::new(),
        ops,
        exit,
    };
    let (c, j) = (range.c, range.j);
    let into = if c.1 == 0 {
        c.0
    } else {
        let end = if c.0 == j.0 {
            j.1
        } else {
            blocks[c.0].ops.len()
        };
        let tail = blocks[c.0].ops.get(c.1..end).ok_or("C's block")?.to_vec();
        let exit = if c.0 == j.0 {
            Exit::Jump(commit)
        } else {
            blocks[c.0].exit
        };
        blocks.push(block(body.c, tail, exit));
        count + 4
    };
    if c.1 == 0 || c.0 != j.0 {
        blocks[j.0].ops.truncate(j.1);
        blocks[j.0].exit = Exit::Jump(commit);
    }
    let (save, restore) = vcc_moves(planned, wave64, vgprs)?;
    blocks[e].ops = vec![planned.query(Step::Trace).op(walk.entry, wave64)];
    blocks[e].ops.extend(save);
    blocks[e].exit = Exit::Jump(head);
    let mut committed = vec![planned.query(Step::Committed).op(walk.exit, wave64)];
    committed.extend(restore);
    let index = NodeField::InstanceIndex
        .slot()
        .map(|slot| candidate.spare + CANDIDATE_FIELDS + slot)
        .ok_or("the instance index's field register")?;
    let served = planned
        .serve
        .map(|registers| serving(registers, index, (body.c, body.j), wave64, vgprs))
        .transpose()?;
    let (serve, leave) = (
        count + 4 + usize::from(c.1 != 0),
        count + 5 + usize::from(c.1 != 0),
    );
    let mut step_ops = vec![candidate.op(body.c, wave64)];
    let mut commit_ops = vec![planned.query(Step::Commit).op(body.j, wave64)];
    let (step_exit, commit_exit) = match &served {
        Some(served) => {
            step_ops.extend(served.enter.iter().cloned());
            commit_ops.extend(served.after.iter().cloned());
            (
                Exit::Jump(serve),
                Exit::Branch {
                    taken: serve,
                    not_taken: leave,
                },
            )
        }
        None => (Exit::Jump(into), Exit::Jump(head)),
    };
    let mut added = vec![
        block(
            walk.entry,
            head_ops(planned, wave64, vgprs)?,
            Exit::Branch {
                taken: out,
                not_taken: step,
            },
        ),
        block(body.c, step_ops, step_exit),
        block(body.j, commit_ops, commit_exit),
        block(walk.exit, committed, Exit::Jump(x)),
    ];
    let tail: Vec<Block> = blocks.drain(count..).collect();
    blocks.append(&mut added);
    blocks.extend(tail);
    if let Some(served) = served {
        blocks.push(block(body.c, served.pass, Exit::Jump(into)));
        blocks.push(block(body.j, served.leave, Exit::Jump(head)));
    }
    Ok(())
}
