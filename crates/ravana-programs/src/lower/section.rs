//! Whole-wave sections: the console compiler's expansion of a wave
//! reduction. A section starts at an `s_or_saveexec` of -1, or an
//! `s_nand_saveexec` of 0, that saves `EXEC` in an SGPR and runs every lane
//! of the wave, and ends at the next instruction of its block that writes
//! `EXEC` back from the saved mask. Inside, the console puts each lane's
//! value where a mask within the saved one holds, an identity elsewhere,
//! and combines lanes by DPP, permlanes and lane reads, which host lanes on
//! other paths cannot follow. The section is run over the console's lanes
//! on symbols, each lane holding which lanes' values a reduction has
//! combined, and each value leaving it is lowered by what it turned out to
//! be: a constant, a value from before, a lane's own masked value or a
//! reduction over the wave, as the host wave's operations. Reductions are
//! those of integers, which no order of the lanes changes.

use super::attempt::{Attempt, Form};
use super::cross::keeps_old;
use super::operand::inline;
use crate::dxil;
use crate::dxil::op::Operation;
use crate::front::ir::{Op, Site, Value};
use crate::hash::{FastMap, FastSet};
use crate::isa::Encoding;
use crate::isa::effects::{Register, effects};
use crate::isa::fields::{Dpp, Field};
use crate::lanes::bdd::Node;
use crate::native::Stage;

/// Why a value a section leaves no shape for is missing.
pub(super) const UNFOLLOWED: &str = "a whole-wave section step the simulation does not follow";

/// The source code of the inline constant -1.
const MINUS_ONE: u16 = 193;

/// The source code of the inline constant 0.
const ZERO: u16 = 128;

/// The SGPR code of `EXEC`'s low dword.
const EXEC_LOW: u16 = 126;

/// The lanes of a DPP row, less one.
const ROW: u32 = 15;

/// A reduction a section combines lanes by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reduction {
    /// An integer sum.
    Add,
    /// The unsigned minimum.
    MinU,
    /// The unsigned maximum.
    MaxU,
    /// The signed minimum.
    MinI,
    /// The signed maximum.
    MaxI,
    /// Bitwise or.
    Or,
    /// Bitwise and.
    And,
    /// Bitwise exclusive or.
    Xor,
}

impl Reduction {
    /// The reduction the instruction `name` combines its sources by.
    fn of(name: &str) -> Option<Self> {
        let body = name
            .strip_prefix("v_")
            .or_else(|| name.strip_prefix("s_"))?;
        Some(match body {
            "add_nc_u32" | "add_co_u32" | "add_u32" | "add_i32" => Self::Add,
            "min_u32" => Self::MinU,
            "max_u32" => Self::MaxU,
            "min_i32" => Self::MinI,
            "max_i32" => Self::MaxI,
            "or_b32" => Self::Or,
            "and_b32" => Self::And,
            "xor_b32" => Self::Xor,
            _ => return None,
        })
    }

    /// Whether `bits` leaves a value as it is: the reduction's identity.
    const fn takes(self, bits: u32) -> bool {
        match self {
            Self::Add | Self::MaxU | Self::Or | Self::Xor => bits == 0,
            Self::MinU | Self::And => bits == u32::MAX,
            Self::MinI => bits == 0x7FFF_FFFF,
            Self::MaxI => bits == 0x8000_0000,
        }
    }

    /// Whether combining a lane twice gives the same.
    const fn idempotent(self) -> bool {
        !matches!(self, Self::Add | Self::Xor)
    }
}

/// What a lane holds in a section.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Held {
    /// Nothing the run follows.
    Unknown,
    /// A constant.
    Constant(u32),
    /// The lane's own value of a value from before the section.
    Own(Value),
    /// The reduction, or for one lane none, of the lanes `lanes` of the
    /// masked term `term`.
    Lanes {
        /// The term, by its place in the run's terms.
        term: usize,
        /// The reduction, none for one lane's own value.
        reduction: Option<Reduction>,
        /// The lanes combined, a bit each.
        lanes: u64,
    },
}

/// A masked term: each lane's value of `source` where the mask that the
/// instruction at `site` reads through `mask` holds in the lane, else
/// `identity`.
#[derive(Debug, Clone, Copy)]
struct Term {
    /// The value from before the section.
    source: Value,
    /// The instruction reading the mask.
    site: Site,
    /// The field it reads the mask through.
    mask: Field,
    /// What a lane the mask leaves out holds.
    identity: u32,
}

/// What a value leaving a section turned out to be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shape {
    /// The same constant in every lane.
    Constant(u32),
    /// A value from before the section.
    Own(Value),
    /// The lane's own masked term.
    Masked(usize),
    /// The reduction of a term over every lane of the wave.
    Active(Reduction, usize),
}

/// What a value written in a section holds.
#[derive(Debug, Clone)]
enum Written {
    /// A VGPR's lanes.
    Vector(Vec<Held>),
    /// A scalar's value.
    Scalar(Held),
}

/// A section's run over the console's lanes.
struct Run {
    /// The console wave's lanes.
    lanes: u32,
    /// The SGPRs, by their mask's low dword, holding a mask within the one
    /// the start saved: the lanes outside that one run elsewhere on the
    /// host, so a term takes no lane outside it.
    within: FastSet<u16>,
    /// The VGPRs written so far, by lane.
    vectors: FastMap<Register, Vec<Held>>,
    /// The scalars written so far.
    scalars: FastMap<Register, Held>,
    /// The masked terms met.
    terms: Vec<Term>,
    /// What each value written holds.
    written: FastMap<Value, Written>,
}

impl Run {
    /// A run over a console wave of `lanes` lanes, the start having saved
    /// `EXEC` in the SGPR `saved`.
    fn new(lanes: u32, saved: u16) -> Self {
        Self {
            lanes,
            within: FastSet::from_iter([saved]),
            vectors: FastMap::default(),
            scalars: FastMap::default(),
            terms: Vec::new(),
            written: FastMap::default(),
        }
    }

    /// Every lane of the wave, a bit each.
    const fn every(&self) -> u64 {
        if self.lanes >= 64 {
            u64::MAX
        } else {
            (1 << self.lanes) - 1
        }
    }

    /// What each lane holds of source `index` of `op`.
    fn source(&self, op: &Op, index: usize) -> Vec<Held> {
        let lanes = self.lanes as usize;
        let held = match op.fields.sources.get(index).copied().flatten() {
            Some(Field::Vector {
                register,
                dwords: 1,
            }) => {
                let register = Register::vector(u16::from(register));
                if let Some(found) = self.vectors.get(&register) {
                    return found.clone();
                }
                op.read(register).map_or(Held::Unknown, Held::Own)
            }
            Some(Field::Scalar { code, dwords: 1 }) => self.scalar(op, u16::from(code)),
            Some(Field::Inline(code)) => inline(code).map_or(Held::Unknown, Held::Constant),
            Some(Field::Literal(literal)) => Held::Constant(literal),
            _ => Held::Unknown,
        };
        vec![held; lanes]
    }

    /// What the scalar `code` `op` reads holds.
    fn scalar(&self, op: &Op, code: u16) -> Held {
        let register = Register::scalar(code);
        if let Some(&found) = self.scalars.get(&register) {
            return found;
        }
        op.read(register).map_or(Held::Unknown, Held::Own)
    }

    /// The constant source `index` of `op` gives, if it is one.
    fn constant(op: &Op, index: usize) -> Option<u32> {
        match op.fields.sources.get(index).copied().flatten()? {
            Field::Inline(code) => inline(code),
            Field::Literal(literal) => Some(literal),
            _ => None,
        }
    }

    /// Runs `op`, at `site`, over the lanes, recording what each value it
    /// writes holds: its destination, its first write, what the step
    /// made, anything else nothing the run follows.
    fn step(&mut self, op: &Op, site: Site) {
        let name = op.machine.name();
        let plain = op.fields.modifiers.sdwa.is_none()
            && op.fields.modifiers.abs == 0
            && op.fields.modifiers.neg == 0
            && !op.fields.modifiers.clamp
            && op.fields.modifiers.omod == 0;
        let vector = matches!(
            op.machine.encoding,
            Encoding::Vop1 | Encoding::Vop2 | Encoding::Vop3
        );
        let result = if !plain {
            None
        } else if vector {
            self.vector_step(op, site, name)
        } else if matches!(op.machine.encoding, Encoding::Sop1 | Encoding::Sop2) {
            self.scalar_step(op, name).map(Written::Scalar)
        } else {
            None
        };
        let within = self.within_made(op, name);
        for &(register, _) in &op.writes {
            if register.0 < Register::SCC.0 {
                self.within.remove(&register.0);
                if self.lanes >= 64 {
                    self.within.remove(&register.0.wrapping_sub(1));
                }
            }
        }
        self.within.extend(within);
        for (place, &(register, value)) in op.writes.iter().enumerate() {
            let here = match &result {
                Some(Written::Vector(lanes)) if place == 0 && register.is_vector() => {
                    Written::Vector(lanes.clone())
                }
                Some(Written::Scalar(held)) if place == 0 && !register.is_vector() => {
                    Written::Scalar(*held)
                }
                _ if register.is_vector() => {
                    Written::Vector(vec![Held::Unknown; self.lanes as usize])
                }
                _ => Written::Scalar(Held::Unknown),
            };
            match &here {
                Written::Vector(lanes) => {
                    self.vectors.insert(register, lanes.clone());
                }
                Written::Scalar(held) => {
                    self.scalars.insert(register, *held);
                }
            }
            self.written.insert(value, here);
        }
    }

    /// The SGPR the scalar instruction `op` writes a mask within the saved
    /// one to, a mask of the wave's width: a move of one, an and with one,
    /// or one and not another.
    fn within_made(&self, op: &Op, name: &str) -> Option<u16> {
        let width = if self.lanes >= 64 { "_b64" } else { "_b32" };
        let body = name.strip_prefix("s_")?.strip_suffix(width)?;
        let Some(Field::Scalar { code, .. }) = op.fields.destination else {
            return None;
        };
        let inside = |index: usize| {
            matches!(
                op.fields.sources.get(index).copied().flatten(),
                Some(Field::Scalar { code, .. }) if self.within.contains(&u16::from(code))
            )
        };
        let made = match body {
            "mov" | "andn2" => inside(0),
            "and" => inside(0) || inside(1),
            _ => false,
        };
        made.then_some(u16::from(code))
    }

    /// What a vector instruction `op` at `site` writes: its VGPR's lanes,
    /// or for a lane read its scalar.
    fn vector_step(&mut self, op: &Op, site: Site, name: &str) -> Option<Written> {
        match name {
            "v_readlane_b32" | "v_readfirstlane_b32" => {
                let lane = if name == "v_readfirstlane_b32" {
                    0
                } else {
                    Self::constant(op, 1)?
                };
                let lanes = self.source(op, 0);
                let at = (lane % self.lanes) as usize;
                Some(Written::Scalar(lanes.get(at).copied()?))
            }
            "v_permlane16_b32" | "v_permlanex16_b32" => {
                let [low, high] = [1, 2].map(|index| Self::constant(op, index));
                let (low, high) = (low?, high?);
                let lanes = self.source(op, 0);
                let crossed = name == "v_permlanex16_b32";
                Some(Written::Vector(
                    (0..self.lanes)
                        .map(|lane| {
                            let position = lane & ROW;
                            let word = if position < 8 { low } else { high };
                            let pick = (word >> (4 * (position & 7))) & ROW;
                            let row = (lane & !ROW) ^ if crossed { ROW + 1 } else { 0 };
                            lanes[(row | pick) as usize]
                        })
                        .collect(),
                ))
            }
            "v_cndmask_b32" => self.masked(op, site).map(Written::Vector),
            "v_mov_b32" => {
                let moved = self.moved(op)?;
                Some(Written::Vector(
                    moved
                        .into_iter()
                        .map(|(read, old)| read.unwrap_or(old))
                        .collect(),
                ))
            }
            _ => {
                let reduction = Reduction::of(name)?;
                let moved = self.moved(op)?;
                let other = self.source(op, 1);
                Some(Written::Vector(
                    moved
                        .into_iter()
                        .zip(other)
                        .map(|((read, old), other)| match read {
                            Some(read) => combine(read, other, reduction),
                            None => old,
                        })
                        .collect(),
                ))
            }
        }
    }

    /// Each lane's source 0 of `op` as its DPP moves it, none where the
    /// lane does not write, with the destination's old value.
    fn moved(&self, op: &Op) -> Option<Vec<(Option<Held>, Held)>> {
        let lanes = self.source(op, 0);
        let old = match op.fields.destination {
            Some(Field::Vector { register, .. }) => {
                let register = Register::vector(u16::from(register));
                self.vectors.get(&register).cloned().unwrap_or_else(|| {
                    vec![op.read(register).map_or(Held::Unknown, Held::Own); self.lanes as usize]
                })
            }
            _ => return None,
        };
        let Some(dpp) = op.fields.modifiers.dpp else {
            return Some(lanes.into_iter().map(Some).zip(old).collect());
        };
        (0..self.lanes)
            .map(|lane| {
                let (source, enabled, bound) = dpp_source(dpp, lane)?;
                let read = if !enabled {
                    None
                } else if let Some(source) = source {
                    Some(lanes[source as usize])
                } else if bound {
                    Some(Held::Constant(0))
                } else {
                    None
                };
                Some((read, old[lane as usize]))
            })
            .collect()
    }

    /// The lanes of `v_cndmask_b32` `op` at `site` putting each lane's own
    /// value of source 1 where a mask within the saved one holds in it, else
    /// the constant source 0: a masked term, one lane each.
    fn masked(&mut self, op: &Op, site: Site) -> Option<Vec<Held>> {
        if op.fields.modifiers.dpp.is_some() {
            return None;
        }
        let identity = Self::constant(op, 0)?;
        let mask @ Field::Scalar { code, .. } = op.fields.sources.get(2).copied().flatten()? else {
            return None;
        };
        if !self.within.contains(&u16::from(code)) {
            return None;
        }
        let Held::Own(source) = *self.source(op, 1).first()? else {
            return None;
        };
        self.terms.push(Term {
            source,
            site,
            mask,
            identity,
        });
        let term = self.terms.len() - 1;
        Some(
            (0..self.lanes)
                .map(|lane| Held::Lanes {
                    term,
                    reduction: None,
                    lanes: 1 << lane,
                })
                .collect(),
        )
    }

    /// What a scalar instruction `op` writes to its destination: a move,
    /// or a reduction of its two sources.
    fn scalar_step(&self, op: &Op, name: &str) -> Option<Held> {
        let source = |index: usize| match op.fields.sources.get(index).copied().flatten() {
            Some(Field::Scalar { code, dwords: 1 }) => Some(self.scalar(op, u16::from(code))),
            Some(Field::Inline(code)) => inline(code).map(Held::Constant),
            Some(Field::Literal(literal)) => Some(Held::Constant(literal)),
            _ => None,
        };
        if name == "s_mov_b32" {
            return source(0);
        }
        let reduction = Reduction::of(name)?;
        Some(combine(source(0)?, source(1)?, reduction))
    }

    /// The shape of the value `value` the run wrote, where it has one.
    fn shape(&self, value: Value) -> Option<Shape> {
        match self.written.get(&value)? {
            Written::Scalar(held) => self.scalar_shape(*held),
            Written::Vector(lanes) => self.vector_shape(lanes),
        }
    }

    /// The shape of a scalar holding `held`.
    fn scalar_shape(&self, held: Held) -> Option<Shape> {
        match held {
            Held::Constant(bits) => Some(Shape::Constant(bits)),
            Held::Own(value) => Some(Shape::Own(value)),
            Held::Lanes {
                term,
                reduction: Some(reduction),
                lanes,
            } if lanes == self.every() && self.identity_fits(term, reduction) => {
                Some(Shape::Active(reduction, term))
            }
            _ => None,
        }
    }

    /// The shape of a VGPR whose lanes hold `lanes`: the same constant,
    /// value from before or reduction over every lane in each, or each
    /// lane's own masked term.
    fn vector_shape(&self, lanes: &[Held]) -> Option<Shape> {
        let first = *lanes.first()?;
        if lanes.iter().all(|&held| held == first) {
            return self.scalar_shape(first);
        }
        let Held::Lanes { term, .. } = first else {
            return None;
        };
        (0..)
            .zip(lanes)
            .all(|(lane, &held)| {
                held == Held::Lanes {
                    term,
                    reduction: None,
                    lanes: 1 << lane,
                }
            })
            .then_some(Shape::Masked(term))
    }

    /// Whether the identity term `term` puts in the lanes its mask leaves
    /// out leaves `reduction`'s results as they are.
    fn identity_fits(&self, term: usize, reduction: Reduction) -> bool {
        self.terms
            .get(term)
            .is_some_and(|term| reduction.takes(term.identity))
    }
}

/// What `a` combined with `b` by `reduction` holds in a lane: an identity
/// leaves the other as it is; two runs of one term's lanes join, without
/// a lane twice where the reduction counts it twice.
fn combine(a: Held, b: Held, reduction: Reduction) -> Held {
    match (a, b) {
        (Held::Constant(bits), other) | (other, Held::Constant(bits)) if reduction.takes(bits) => {
            other
        }
        (
            Held::Lanes {
                term,
                reduction: first,
                lanes: low,
            },
            Held::Lanes {
                term: other,
                reduction: second,
                lanes: high,
            },
        ) if term == other
            && first.is_none_or(|first| first == reduction)
            && second.is_none_or(|second| second == reduction)
            && (reduction.idempotent() || low & high == 0) =>
        {
            Held::Lanes {
                term,
                reduction: Some(reduction),
                lanes: low | high,
            }
        }
        _ => Held::Unknown,
    }
}

/// The lane `lane` reads by the DPP shuffle `dpp`, none where the read is
/// out of its row; whether the lane writes; and whether an invalid read
/// gives 0. None for a pattern the run does not follow.
fn dpp_source(dpp: Dpp, lane: u32) -> Option<(Option<u32>, bool, bool)> {
    match dpp {
        Dpp::Rows {
            ctrl,
            bound_ctrl,
            bank_mask,
            row_mask,
            ..
        } => {
            let control = u32::from(ctrl);
            let (row, position, count) = (lane & !ROW, lane & ROW, control & ROW);
            let source = match control {
                0x000..=0x0FF => Some((lane & !3) | ((control >> (2 * (lane & 3))) & 3)),
                0x101..=0x10F => (position + count <= ROW).then_some(lane + count),
                0x111..=0x11F => (position >= count).then(|| lane - count),
                0x121..=0x12F => Some(row | (position.wrapping_sub(count) & ROW)),
                0x140 => Some(lane ^ ROW),
                0x141 => Some(lane ^ 7),
                0x150..=0x15F => Some(row | count),
                0x160..=0x16F => Some(lane ^ count),
                _ => return None,
            };
            let enabled = (u32::from(row_mask) >> ((lane >> 4) & 3)) & 1 == 1
                && (u32::from(bank_mask) >> ((lane >> 2) & 3)) & 1 == 1;
            Some((source, enabled, bound_ctrl))
        }
        Dpp::Eights { selects, .. } => Some((
            Some((lane & !7) | ((selects >> (3 * (lane & 7))) & 7)),
            true,
            true,
        )),
    }
}

impl Attempt<'_> {
    /// Where the whole-wave section starting at instruction `start` of
    /// `block` ends: the next instruction of the block writing `EXEC` from
    /// the mask the start saved; none where `start` starts no section or a
    /// vertex or pixel program's does not end in its block.
    pub(super) fn section_end(&self, block: usize, start: usize) -> Option<usize> {
        if !matches!(self.native.stage, Stage::Vs | Stage::Ps) {
            return None;
        }
        let ops = &self.ir.blocks.get(block)?.ops;
        let op = ops.get(start)?;
        let name = op.machine.name();
        let all = match op.fields.sources[0] {
            Some(Field::Inline(MINUS_ONE)) => name.starts_with("s_or_saveexec_"),
            Some(Field::Inline(ZERO)) => name.starts_with("s_nand_saveexec_"),
            _ => false,
        };
        let Some(Field::Scalar { code, .. }) = op.fields.destination else {
            return None;
        };
        let saved = op
            .writes
            .iter()
            .find(|&&(register, _)| register == Register::scalar(u16::from(code)))
            .map(|&(_, value)| value)?;
        if !all {
            return None;
        }
        let exec = Register::scalar(EXEC_LOW);
        ops.iter()
            .enumerate()
            .skip(start + 1)
            .find(|(_, op)| op.writes.iter().any(|&(register, _)| register == exec))
            .filter(|(_, op)| op.reads.iter().any(|&(_, value)| value == saved))
            .map(|(end, _)| end)
    }

    /// Lowers the instructions of `block` between the section's start and
    /// its `end`, after the start: every value that leaves the section,
    /// read by an instruction outside it or a join, made from its shape in
    /// the current block, the rest missing.
    ///
    /// # Errors
    ///
    /// Refuses an effect inside the section.
    pub(super) fn section(
        &mut self,
        block: usize,
        start: usize,
        end: usize,
    ) -> Result<(), &'static str> {
        let ir = self.ir;
        let ops = &ir.blocks[block].ops;
        let lanes = if ir.wave64 { 64 } else { 32 };
        let Some(Field::Scalar { code: saved, .. }) = ops[start].fields.destination else {
            return Err(UNFOLLOWED);
        };
        let mut run = Run::new(lanes, u16::from(saved));
        for (place, op) in ops.iter().enumerate().take(end).skip(start + 1) {
            if super::attempt::has_effect(op) {
                return Err(UNFOLLOWED);
            }
            run.step(op, Site { block, op: place });
        }
        let written: FastSet<Value> = run.written.keys().copied().collect();
        let leaving = self.leaving(block, start + 1..end, &written);
        let mut made = FastMap::default();
        for &value in &written {
            let form = if leaving.contains(&value) {
                match run.shape(value) {
                    Some(shape) => match self.shaped(shape, &run.terms, &mut made) {
                        Ok(number) => Form::Number(number),
                        Err(reason) => Form::Missing(reason),
                    },
                    None => Form::Missing(UNFOLLOWED),
                }
            } else {
                Form::Missing(UNFOLLOWED)
            };
            self.set(value, form);
        }
        Ok(())
    }

    /// The values of `written` that an instruction outside the range
    /// `inside` of `block`'s instructions reads, or a join takes. A
    /// register's old value an instruction writes over counts only where a
    /// guard keeps it in some lanes or the instruction adds into it or keeps
    /// a half of it.
    fn leaving(
        &self,
        block: usize,
        inside: std::ops::Range<usize>,
        written: &FastSet<Value>,
    ) -> FastSet<Value> {
        let ir = self.ir;
        let mut found = FastSet::default();
        for (at, here) in ir.blocks.iter().enumerate() {
            for phi in &here.phis {
                found.extend(
                    phi.arguments
                        .iter()
                        .filter(|&value| written.contains(value)),
                );
            }
            for (place, op) in here.ops.iter().enumerate() {
                if at == block && inside.contains(&place) {
                    continue;
                }
                if !op.reads.iter().any(|(_, value)| written.contains(value)) {
                    continue;
                }
                let genuine = effects(&op.machine, &op.fields, ir.wave64, ir.vgprs)
                    .ok()
                    .flatten()
                    .map(|access| access.reads);
                let guarded = self
                    .lanes
                    .guards
                    .get(at)
                    .and_then(|guards| guards.get(place))
                    .copied()
                    .flatten()
                    .is_some_and(|node| node != Node::TRUE);
                let keeps = guarded || keeps_old(op.machine.name());
                for &(register, value) in &op.reads {
                    let used = keeps
                        || genuine
                            .as_ref()
                            .is_none_or(|reads| reads.contains(&register));
                    if used && written.contains(&value) {
                        found.insert(value);
                    }
                }
            }
        }
        found
    }

    /// The dword the shape `shape` gives, in the current block, over the
    /// run's `terms`, each term's masked value made once in `made`.
    ///
    /// # Errors
    ///
    /// Returns why a value from before or a mask's lane boolean is
    /// missing.
    fn shaped(
        &mut self,
        shape: Shape,
        terms: &[Term],
        made: &mut FastMap<usize, dxil::Value>,
    ) -> Result<dxil::Value, &'static str> {
        let mut term = |attempt: &mut Self, index: usize| -> Result<dxil::Value, &'static str> {
            if let Some(&known) = made.get(&index) {
                return Ok(known);
            }
            let term = terms.get(index).ok_or(UNFOLLOWED)?;
            let source = attempt.number(term.source)?;
            let ir = attempt.ir;
            let op = ir
                .blocks
                .get(term.site.block)
                .and_then(|block| block.ops.get(term.site.op))
                .ok_or(UNFOLLOWED)?;
            let set = attempt.mask_lane(op, term.mask)?;
            let identity = attempt.int(term.identity);
            let value = attempt.select(set, source, identity);
            made.insert(index, value);
            Ok(value)
        };
        Ok(match shape {
            Shape::Constant(bits) => self.int(bits),
            Shape::Own(value) => self.number(value)?,
            Shape::Masked(index) => term(self, index)?,
            Shape::Active(reduction, index) => {
                let x = term(self, index)?;
                self.wave_reduced(reduction, x)
            }
        })
    }

    /// The host wave's `reduction` of the dword `x` over its active lanes.
    fn wave_reduced(&mut self, reduction: Reduction, x: dxil::Value) -> dxil::Value {
        let int = self.out.types.int;
        let byte = self.out.types.byte;
        let (operation, kinds): (Operation, &[u8]) = match reduction {
            Reduction::And => (Operation::WaveActiveBit, &[0]),
            Reduction::Or => (Operation::WaveActiveBit, &[1]),
            Reduction::Xor => (Operation::WaveActiveBit, &[2]),
            Reduction::Add => (Operation::WaveActiveOp, &[0, 1]),
            Reduction::MinU => (Operation::WaveActiveOp, &[2, 1]),
            Reduction::MaxU => (Operation::WaveActiveOp, &[3, 1]),
            Reduction::MinI => (Operation::WaveActiveOp, &[2, 0]),
            Reduction::MaxI => (Operation::WaveActiveOp, &[3, 0]),
        };
        let mut parameters = vec![int];
        parameters.extend(kinds.iter().map(|_| byte));
        let function = self.out.module.operation(operation, int, int, &parameters);
        let mut arguments = vec![x];
        arguments.extend(kinds.iter().map(|&kind| self.out.module.i8(kind)));
        self.out
            .module
            .call_operation(self.current, function, operation, &arguments)
    }
}
