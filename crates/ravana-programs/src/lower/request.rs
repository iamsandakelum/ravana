//! The counts a mesh program's allocation request asks for. One thread of
//! the console's group sends the request, M0 holding the vertices in its
//! low bits and the primitives from bit 12, and the console draws only
//! those. Where both are constants, the program sets them before its body;
//! where each is a constant or a value alike over the group, made in a
//! block every thread runs once before any output, at that block's end.
//! Each is set at most its maximum and only the primitive slots below the
//! count are culled first; no lane writes a vertex or primitive past them,
//! and a primitive naming a vertex past them is culled. Otherwise the
//! program sets its maxima before its body and culls every slot.
//!
//! A value is alike over the group where every thread holds it the same:
//! user data and the group's id; scalar work on such values in blocks the
//! group runs alike; loads at such addresses where the program writes no
//! memory, which another wave could change between two waves' loads; joins
//! of such values in blocks the group runs alike, entered from such blocks;
//! and first-lane reads of a VGPR holding such a value in every lane its
//! block enters with, made by plain vector work on such values under masks
//! whose bits there test only such SCCs. The console's compiler sends the
//! request from the group's first thread, each count read back from a VGPR
//! it chose between the count and 1 by such a mask.

use std::collections::BTreeSet;

use super::alike::{
    ALIKE_IMAGE_LOADS, ALIKE_LOADS, ALIKE_PAIRS, ALIKE_VALUES, EXEC_DWORDS, GUARD_SPLITS,
};
use super::attempt::Attempt;
use super::ballot::reads_mask_number;
use super::cross::keeps_old;
use super::group::PER_WAVE;
use super::lds::{ALLOCATION, MESSAGE_ID};
use super::operand::inline;
use crate::dxil::op::Operation;
use crate::dxil::{self, Binary, Predicate};
use crate::front::graph::{dominates, dominators, reverse_postorder};
use crate::front::ir::{Def, Exit, Op, Program, Site, Value};
use crate::hash::FastMap;
use crate::isa::Encoding;
use crate::isa::effects::{Register, effects};
use crate::isa::fields::{Field, M0};
use crate::lanes::bdd::{Atom, Meet, Node, Store};
use crate::lanes::form::LaneForm;
use crate::stage_io::{Export, Io, Meaning};

/// Why a program sending no allocation request, or several, keeps its
/// maxima.
pub(super) const NOT_ONE: &str = "not one allocation request";

/// Why a program whose request is made otherwise keeps its maxima.
pub(super) const SHAPE: &str = "an allocation request of another shape";

/// Why a program whose counts may differ between its threads keeps its
/// maxima.
pub(super) const DIFFER: &str = "counts that may differ in the group";

/// Why a program whose counts no block every thread runs once before its
/// outputs holds keeps its maxima.
pub(super) const NO_BLOCK: &str = "counts no block every thread runs once before the outputs holds";

/// The bit of M0 the primitives start at.
const PRIMITIVES: u32 = 12;

/// The bits of M0 each count takes, from its first.
const FIELD: u32 = 0x7FF;

/// How many moves a count is followed back through.
const MOVES: usize = 64;

/// How many makings down the test of values alike over the group follows
/// a value.
const DEPTH: u32 = 256;

/// A count the request asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Count {
    /// A value the program makes.
    Made(Value),
    /// A constant.
    Fixed(u32),
}

/// The counts a mesh program sets as its allocation request asks, and
/// where.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Request {
    /// The block at whose end they are set; none where both are constants,
    /// set before the body.
    pub(super) block: Option<usize>,
    /// The vertices.
    pub(super) vertices: Count,
    /// The primitives.
    pub(super) primitives: Count,
    /// Whether each block runs after the counts are set: one the counts
    /// block strictly dominates, or any reached where they are set before
    /// the body.
    pub(super) after: Vec<bool>,
}

/// The counts the one allocation request of `ir`, whose values `defs`
/// defines, asks for and where they are set, its lane form `lanes` and
/// stage I/O `io`, `every` saying which blocks the group runs alike and
/// `entry` which entry values every thread holds alike: both constants
/// before the body; else, each a constant or alike over the group, at the
/// end of the block [`placed`] finds.
///
/// # Errors
///
/// Returns why the program keeps its maxima: no request or several, a
/// request of another shape, counts that may differ in the group, or no
/// block every thread runs once before its outputs where they are made.
pub(super) fn requested(
    (ir, defs): (&Program, &[Def]),
    lanes: &LaneForm,
    io: &Io,
    every: &[bool],
    entry: &dyn Fn(Value) -> bool,
) -> Result<Request, &'static str> {
    let (order, place) = reverse_postorder(ir);
    let reached = |block: usize| place.get(block).is_some_and(|&at| at != usize::MAX);
    let mut requests = ir
        .blocks
        .iter()
        .enumerate()
        .filter(|&(block, _)| reached(block))
        .flat_map(|(block, body)| {
            body.ops
                .iter()
                .enumerate()
                .filter(|(_, op)| requests_allocation(op))
                .map(move |(op, _)| Site { block, op })
        });
    let (Some(site), None) = (requests.next(), requests.next()) else {
        return Err(NOT_ONE);
    };
    let [vertices, primitives] = asked(ir, defs, site).ok_or(SHAPE)?;
    let blocks = ir.blocks.len();
    if let (Count::Fixed(_), Count::Fixed(_)) = (vertices, primitives) {
        return Ok(Request {
            block: None,
            vertices,
            primitives,
            after: (0..blocks).map(reached).collect(),
        });
    }
    let mut group = Group {
        ir,
        lanes,
        io,
        defs,
        every,
        entry,
        writes: writes_memory(ir),
        weighed: FastMap::default(),
    };
    let alike = [vertices, primitives].into_iter().all(|count| match count {
        Count::Made(value) => group.alike(value, Node::TRUE, 0),
        Count::Fixed(_) => true,
    });
    if !alike {
        return Err(DIFFER);
    }
    let dominator = dominators(ir, &order, &place);
    let block = placed(
        (ir, defs),
        &io.exports,
        &dominator,
        site.block,
        [vertices, primitives],
    )?;
    let after = (0..blocks)
        .map(|other| other != block && reached(other) && dominates(&dominator, block, other))
        .collect();
    Ok(Request {
        block: Some(block),
        vertices,
        primitives,
        after,
    })
}

/// Whether `op` sends a mesh program's allocation request.
fn requests_allocation(op: &Op) -> bool {
    op.machine.name() == "s_sendmsg" && op.fields.immediate & MESSAGE_ID == ALLOCATION
}

/// The vertices and primitives the request at `site` asks for, through
/// moves: M0 a constant holding both, or the or of the vertices and the
/// primitives shifted up to their bit ([`shifted`]); none for any other
/// shape.
fn asked(ir: &Program, defs: &[Def], site: Site) -> Option<[Count; 2]> {
    let m0 = ir.op(site).read(Register::scalar(u16::from(M0)))?;
    let value = match through_moves(ir, defs, Count::Made(m0)) {
        Count::Fixed(word) => {
            return Some([
                Count::Fixed(word & FIELD),
                Count::Fixed(word >> PRIMITIVES & FIELD),
            ]);
        }
        Count::Made(value) => value,
    };
    let or = maker(ir, defs, value).filter(|op| op.machine.name() == "s_or_b32")?;
    let first = through_moves(ir, defs, operand(or, 0)?);
    let second = through_moves(ir, defs, operand(or, 1)?);
    match (shifted(ir, defs, first), shifted(ir, defs, second)) {
        (None, Some(primitives)) => Some([first, primitives]),
        (Some(primitives), None) => Some([second, primitives]),
        _ => None,
    }
}

/// The primitives `count` holds where it holds them shifted up to their
/// bit of M0: a value `s_lshl_b32` makes of a count by 12, through moves,
/// or a constant with no vertex bits; none otherwise.
fn shifted(ir: &Program, defs: &[Def], count: Count) -> Option<Count> {
    match count {
        Count::Fixed(word) => (word > FIELD && word.trailing_zeros() >= PRIMITIVES)
            .then_some(Count::Fixed(word >> PRIMITIVES)),
        Count::Made(value) => {
            let shift = maker(ir, defs, value).filter(|op| op.machine.name() == "s_lshl_b32")?;
            if operand(shift, 1)? != Count::Fixed(PRIMITIVES) {
                return None;
            }
            Some(through_moves(ir, defs, operand(shift, 0)?))
        }
    }
}

/// `count` followed back through `s_mov_b32` and `s_movk_i32` to what they
/// move, at most [`MOVES`] of them.
fn through_moves(ir: &Program, defs: &[Def], count: Count) -> Count {
    let mut count = count;
    for _ in 0..MOVES {
        let Count::Made(value) = count else {
            break;
        };
        let moved = maker(ir, defs, value).and_then(|op| match op.machine.name() {
            "s_mov_b32" => operand(op, 0),
            "s_movk_i32" => Some(Count::Fixed(
                i32::from(op.fields.immediate.cast_signed()).cast_unsigned(),
            )),
            _ => None,
        });
        let Some(moved) = moved else {
            break;
        };
        count = moved;
    }
    count
}

/// The instruction making `value`; none for an entry value or a join's.
fn maker<'p>(ir: &'p Program, defs: &[Def], value: Value) -> Option<&'p Op> {
    match defs.get(value.0 as usize)? {
        &Def::Op { site, .. } => Some(ir.op(site)),
        _ => None,
    }
}

/// The count source `place` of `op` holds: the value one scalar register
/// holds, an inline integer or the literal; none for any other source.
fn operand(op: &Op, place: usize) -> Option<Count> {
    match op.fields.sources.get(place).copied().flatten()? {
        Field::Scalar { code, dwords: 1 } => {
            op.read(Register::scalar(u16::from(code))).map(Count::Made)
        }
        Field::Inline(code @ 128..=208) => inline(code).map(Count::Fixed),
        Field::Literal(word) => Some(Count::Fixed(word)),
        _ => None,
    }
}

/// Whether `ir` writes memory a load could read: a store or an atomic of
/// buffer, image, global, flat or scalar memory.
fn writes_memory(ir: &Program) -> bool {
    ir.blocks.iter().flat_map(|block| &block.ops).any(|op| {
        let name = op.machine.name();
        matches!(
            op.machine.encoding,
            Encoding::Mubuf
                | Encoding::Mtbuf
                | Encoding::Mimg
                | Encoding::Global
                | Encoding::Flat
                | Encoding::Smem
        ) && (name.contains("store") || name.contains("atomic"))
    })
}

/// Whether the source `field` differs between waves whatever the program
/// does: the exiting wave's id of an ordered section, whether VCC or EXEC
/// is zero, and the LDS dword M0 names.
const fn per_wave_operand(field: Field) -> bool {
    matches!(field, Field::Inline(239 | 251 | 252 | 254))
}

/// The block the counts `counts`, of values `defs` defines in `ir`, are set
/// at the end of: from the request's block `asked` up its chain of
/// `dominator`s, the first every thread runs once before any of `exports`
/// ([`runs_once_first`]), so long as every block making a count dominates
/// it.
///
/// # Errors
///
/// Refuses counts made below every block every thread runs once before
/// the outputs.
fn placed(
    (ir, defs): (&Program, &[Def]),
    exports: &[Export],
    dominator: &[usize],
    asked: usize,
    counts: [Count; 2],
) -> Result<usize, &'static str> {
    let makers: Vec<usize> = counts
        .iter()
        .filter_map(|&count| match count {
            Count::Made(value) => Some(match defs.get(value.0 as usize) {
                Some(&Def::Op { site, .. }) => site.block,
                Some(&Def::Phi { block, .. }) => block,
                _ => 0,
            }),
            Count::Fixed(_) => None,
        })
        .collect();
    let exported: BTreeSet<usize> = exports.iter().map(|export| export.site.block).collect();
    let mut block = asked;
    loop {
        if !makers
            .iter()
            .all(|&making| dominates(dominator, making, block))
        {
            return Err(NO_BLOCK);
        }
        if runs_once_first(ir, &exported, block) {
            return Ok(block);
        }
        let up = dominator.get(block).copied().unwrap_or(usize::MAX);
        if up == usize::MAX || up == block {
            return Err(NO_BLOCK);
        }
        block = up;
    }
}

/// Whether every thread of `ir` runs `block` once before any export of the
/// blocks `exported`: none in it, no export and no end reached from the
/// entry without passing it, and no way back into it once left.
fn runs_once_first(ir: &Program, exported: &BTreeSet<usize>, block: usize) -> bool {
    let before = reached_from(ir, [0], block);
    let ends = |at: usize| matches!(ir.blocks[at].exit, Exit::End | Exit::Indirect);
    let again = ir
        .blocks
        .get(block)
        .is_none_or(|body| reached_from(ir, body.exit.successors(), usize::MAX)[block]);
    !again
        && !exported.contains(&block)
        && !exported
            .iter()
            .any(|&at| before.get(at).copied().unwrap_or(false))
        && !(0..ir.blocks.len()).any(|at| before[at] && ends(at))
}

/// The blocks of `ir` reached from `starts` along their exits without
/// entering `avoid`.
pub(super) fn reached_from(
    ir: &Program,
    starts: impl IntoIterator<Item = usize>,
    avoid: usize,
) -> Vec<bool> {
    let mut seen = vec![false; ir.blocks.len()];
    let mut pending: Vec<usize> = starts.into_iter().filter(|&at| at != avoid).collect();
    while let Some(at) = pending.pop() {
        let Some(slot) = seen.get_mut(at) else {
            continue;
        };
        if std::mem::replace(slot, true) {
            continue;
        }
        pending.extend(
            ir.blocks[at]
                .exit
                .successors()
                .filter(|&next| next != avoid),
        );
    }
    seen
}

/// Whether the lane boolean `node` may differ between two lanes where
/// `known` holds by a fact of the lane other than an SCC, `tested` gaining
/// each SCC it tests there, `weighed` keeping the pairs weighed; past a
/// bound of them it may.
fn varies(
    store: &Store,
    (node, known): (Node, Node),
    tested: &mut Vec<Value>,
    weighed: &mut FastMap<(Node, Node), bool>,
) -> bool {
    if known == Node::FALSE || node.is_constant() {
        return false;
    }
    if let Some(&found) = weighed.get(&(node, known)) {
        return found;
    }
    if weighed.len() > ALIKE_PAIRS {
        return true;
    }
    let variable = store.variable(node).min(store.variable(known));
    let (low, high) = store.cofactors(node, variable);
    let (outside, inside) = store.cofactors(known, variable);
    let scc = match store.atom_of(variable) {
        Some((Atom::Uniform(scc), _)) => Some(scc),
        _ => None,
    };
    let found = if scc.is_some() || low == high {
        if let Some(scc) = scc
            && low != high
        {
            tested.push(scc);
        }
        varies(store, (low, outside), tested, weighed)
            || varies(store, (high, inside), tested, weighed)
    } else if outside == Node::FALSE {
        varies(store, (high, inside), tested, weighed)
    } else if inside == Node::FALSE {
        varies(store, (low, outside), tested, weighed)
    } else {
        true
    };
    weighed.insert((node, known), found);
    found
}

/// What the test of values alike over a mesh program's group reads.
struct Group<'a> {
    /// The program form.
    ir: &'a Program,
    /// Its lane form.
    lanes: &'a LaneForm,
    /// Its stage I/O.
    io: &'a Io,
    /// What defines each value.
    defs: &'a [Def],
    /// Whether the group runs each block alike.
    every: &'a [bool],
    /// Whether every thread enters with an entry value alike.
    entry: &'a dyn Fn(Value) -> bool,
    /// Whether the program writes memory a load could read.
    writes: bool,
    /// The values weighed, each with the lanes present where it is read,
    /// and whether alike; one being weighed counts as not.
    weighed: FastMap<(Value, Node), bool>,
}

impl Group<'_> {
    /// Whether every thread of the group holds `value` alike in the lanes
    /// `known` holds, `depth` makings down from the count; past
    /// [`DEPTH`] makings or [`ALIKE_VALUES`] values weighed it is not.
    fn alike(&mut self, value: Value, known: Node, depth: u32) -> bool {
        if let Some(&found) = self.weighed.get(&(value, known)) {
            return found;
        }
        if depth > DEPTH || self.weighed.len() > ALIKE_VALUES {
            return false;
        }
        self.weighed.insert((value, known), false);
        let alike = match self.defs.get(value.0 as usize) {
            Some(&Def::Input(register)) => self.input(register, value),
            Some(&Def::Phi { block, index }) => self.join((block, index), known, depth),
            Some(&Def::Op { site, .. }) => self.made(site, known, depth),
            _ => false,
        };
        self.weighed.insert((value, known), alike);
        alike
    }

    /// Whether every thread enters with `value` alike in the input register
    /// `register`: in an SGPR other than SCC, user data or the group's id as
    /// `entry` says; in a VGPR, the mesh group's, or one the stage loads
    /// nothing into, which starts at 0.
    fn input(&self, register: Register, value: Value) -> bool {
        if register.is_vector() {
            return matches!(self.io.inputs.get(&value), None | Some(Meaning::MeshGroup));
        }
        register != Register::SCC && (self.entry)(value)
    }

    /// Whether the join `index` of `block` is alike where `known` holds: the
    /// group runs its block and every block entering it alike, so all its
    /// threads come in one way, and every argument is alike.
    fn join(&mut self, (block, index): (usize, usize), known: Node, depth: u32) -> bool {
        let ir = self.ir;
        let Some(join) = ir.blocks.get(block) else {
            return false;
        };
        let Some(phi) = join.phis.get(index) else {
            return false;
        };
        let runs = |at: usize| self.every.get(at).copied().unwrap_or(false);
        if !runs(block) || !join.predecessors.iter().all(|&from| runs(from)) {
            return false;
        }
        phi.arguments
            .iter()
            .all(|&argument| self.alike(argument, known, depth + 1))
    }

    /// Whether the value the instruction at `site` makes is alike where
    /// `known` holds, in a block the group runs alike: a scalar operation's
    /// on alike values with no operand that differs between waves; a scalar
    /// load's at an alike address where the program writes no memory; a
    /// first-lane read's of a VGPR alike in every lane its block enters
    /// with; or a plain vector operation's or load's ([`Group::vector`]).
    fn made(&mut self, site: Site, known: Node, depth: u32) -> bool {
        let ir = self.ir;
        let op = ir.op(site);
        if !self.every.get(site.block).copied().unwrap_or(false) {
            return false;
        }
        let name = op.machine.name();
        match op.machine.encoding {
            Encoding::Sop1 | Encoding::Sop2 | Encoding::Sopc | Encoding::Sopk => {
                !PER_WAVE.contains(&name)
                    && !op.fields.sources().any(per_wave_operand)
                    && self.reads_alike(op, known, depth)
            }
            Encoding::Smem => {
                !self.writes
                    && (name.starts_with("s_load") || name.starts_with("s_buffer_load"))
                    && self.reads_alike(op, known, depth)
            }
            _ if name == "v_readfirstlane_b32" => {
                let present = self
                    .lanes
                    .reach
                    .get(site.block)
                    .copied()
                    .unwrap_or(Node::FALSE);
                match op.fields.sources[0] {
                    Some(Field::Vector { register, .. }) => op
                        .read(Register::vector(u16::from(register)))
                        .is_some_and(|read| self.alike(read, present, depth + 1)),
                    _ => self.reads_alike(op, known, depth),
                }
            }
            _ => self.vector(op, site, known, depth),
        }
    }

    /// Whether every value `op` reads is alike where `known` holds.
    fn reads_alike(&mut self, op: &Op, known: Node, depth: u32) -> bool {
        op.reads
            .iter()
            .all(|&(_, read)| self.alike(read, known, depth + 1))
    }

    /// Whether the plain vector operation or load `op` at `site` makes a
    /// value alike over the lanes `known` holds: no lane shuffle, part-dword
    /// selection, lane count, write of EXEC or mask read as a number, a load
    /// only where the program writes no memory; every lane present written,
    /// its guard holding wherever `known` does; and the VGPRs it reads for
    /// its result, its other registers but EXEC and the SCCs the bits of
    /// each mask it reads test there alike.
    fn vector(&mut self, op: &Op, site: Site, known: Node, depth: u32) -> bool {
        let ir = self.ir;
        let name = op.machine.name();
        let plain = match op.machine.encoding {
            Encoding::Vop1 | Encoding::Vop2 | Encoding::Vop3 | Encoding::Vop3p => {
                op.fields.modifiers.dpp.is_none()
                    && op.fields.modifiers.sdwa.is_none()
                    && !name.starts_with("v_mbcnt")
                    && !name.starts_with("v_cmpx")
                    && !name.contains("lane")
                    && !reads_mask_number(op, self.lanes)
            }
            Encoding::Mubuf | Encoding::Mtbuf | Encoding::Global => {
                !self.writes && ALIKE_LOADS.iter().any(|load| name.starts_with(load))
            }
            Encoding::Mimg => !self.writes && ALIKE_IMAGE_LOADS.contains(&name),
            _ => false,
        };
        let guard = self
            .lanes
            .guards
            .get(site.block)
            .and_then(|guards| guards.get(site.op))
            .copied()
            .flatten();
        let whole = guard.is_none_or(|node| node == Node::TRUE || self.holds_within(node, known));
        if !plain || !whole {
            return false;
        }
        let Ok(Some(access)) = effects(&op.machine, &op.fields, ir.wave64, ir.vgprs) else {
            return false;
        };
        let keeps = keeps_old(name);
        op.reads.iter().all(|&(register, read)| {
            if register.is_vector() {
                !(keeps || access.reads.contains(&register)) || self.alike(read, known, depth + 1)
            } else if EXEC_DWORDS.contains(&register) {
                true
            } else if self.lanes.masks.contains_key(&read) || self.lanes.highs.contains_key(&read) {
                self.mask(read, known, depth)
            } else {
                self.alike(read, known, depth + 1)
            }
        })
    }

    /// Whether the mask dword `value` has its bit alike in every lane of
    /// every wave where `known` holds: its lane boolean tests there no fact
    /// of the lane but SCCs, each alike.
    fn mask(&mut self, value: Value, known: Node, depth: u32) -> bool {
        let lanes = self.lanes;
        let low = lanes.highs.get(&value).copied().unwrap_or(value);
        let Some(&node) = lanes.masks.get(&low) else {
            return false;
        };
        let mut tested = Vec::new();
        if varies(
            &lanes.store,
            (node, known),
            &mut tested,
            &mut FastMap::default(),
        ) {
            return false;
        }
        tested
            .into_iter()
            .all(|scc| self.alike(scc, known, depth + 1))
    }

    /// Whether `guard` holds in every lane where `known` does: no lane meets
    /// `known` without it, within a bound of splits.
    fn holds_within(&self, guard: Node, known: Node) -> bool {
        self.lanes
            .store
            .meet_inside(&[(known, true), (guard, false)], GUARD_SPLITS, None)
            .0
            == Meet::Never
    }
}

impl Attempt<'_> {
    /// The counts the program's allocation request asks for and where they
    /// are set, as [`requested`] finds them, user data and the group's id
    /// alike on entry.
    ///
    /// # Errors
    ///
    /// As [`requested`]; counts that may differ where a block leaves by an
    /// address in registers.
    pub(super) fn request(&self) -> Result<Request, &'static str> {
        let every = self.group_alike_blocks().ok_or(DIFFER)?;
        let entry = |value: Value| self.entered_alike(value);
        requested((self.ir, &self.defs), self.lanes, self.io, every, &entry)
    }

    /// At the end of `block`, the counts the request asks for where they are
    /// set there: each at most its maximum, then the primitive slots below
    /// the primitives culled, a group's worth of slots a pass.
    ///
    /// # Errors
    ///
    /// Returns why a count's value is missing.
    pub(super) fn counts_at_end(&mut self, block: usize) -> Result<(), &'static str> {
        let (Some(outputs), Some(Ok(request))) = (self.mesh, &self.request) else {
            return Ok(());
        };
        if request.block != Some(block) {
            return Ok(());
        }
        let (vertices, primitives) = (request.vertices, request.primitives);
        let counts = self.counts_operation();
        let vertices = self.count(vertices, outputs.vertices)?;
        let primitives = self.count(primitives, outputs.primitives)?;
        self.call_counts(counts, vertices, primitives);
        self.cull_slots(
            outputs.threads[0].max(1),
            outputs.primitives,
            Some(primitives),
        );
        self.asked = Some((vertices, primitives));
        Ok(())
    }

    /// The count `count` asks for, as a dword at most `most`.
    ///
    /// # Errors
    ///
    /// Returns why its value is missing.
    fn count(&mut self, count: Count, most: u32) -> Result<dxil::Value, &'static str> {
        match count {
            Count::Fixed(asked) => Ok(self.int(asked.min(most))),
            Count::Made(value) => {
                let asked = self.number(value)?;
                let most = self.int(most);
                Ok(self.integer_binary(Operation::UMin, asked, most))
            }
        }
    }

    /// `held` narrowed, where the counts are set as asked, to the threads
    /// whose flat id is below the primitives where `primitive`, else the
    /// vertices, so that no lane writes past them.
    pub(super) fn within_asked(
        &mut self,
        held: Option<dxil::Value>,
        primitive: bool,
    ) -> Option<dxil::Value> {
        let Some((vertices, primitives)) = self.asked else {
            return held;
        };
        let count = if primitive { primitives } else { vertices };
        let flat = self.flat_id();
        let inside = self.compare(Predicate::ULt, flat, count);
        Some(match held {
            Some(held) => self.binary(Binary::And, held, inside),
            None => inside,
        })
    }

    /// `culled` widened, where the counts are set as asked, to a primitive
    /// one of whose `indices` names a vertex past them.
    pub(super) fn culled_past_asked(
        &mut self,
        culled: dxil::Value,
        indices: [dxil::Value; 3],
    ) -> dxil::Value {
        let Some((vertices, _)) = self.asked else {
            return culled;
        };
        let mut culled = culled;
        for index in indices {
            let past = self.compare(Predicate::UGe, index, vertices);
            culled = self.binary(Binary::Or, culled, past);
        }
        culled
    }
}
