//! Whole-wave sections: the console compiler's expansion of a wave
//! reduction or prefix sum. A section starts at an `s_or_saveexec` of -1,
//! or an `s_nand_saveexec` of 0, that saves `EXEC` in an SGPR and runs every
//! lane of the wave, and ends at the first later instruction of its block
//! that writes `EXEC` back from the saved mask. Inside, the console puts
//! each lane's value where a mask within the saved one holds, an identity
//! elsewhere, and combines lanes by DPP, permlanes and lane reads, which
//! host lanes on other paths cannot follow; it may narrow `EXEC` to
//! constants on the way. The section is run over the console's lanes on
//! symbols, each lane holding which lanes' values a reduction has
//! combined, and each value leaving it is lowered by what it turned out to
//! be: a constant, a value from before, a lane's own masked value, a
//! reduction over the wave, the high dword of a 64-bit integer sum or a
//! prefix sum, as the host wave's operations, and a sum of 16-bit floats
//! as the console's balanced tree in lane order;
//! the two host waves of a console wave of 64 exchange theirs, a mesh
//! program's, which takes only minima and maxima, at a meeting of the two
//! on their own where every lane of the console wave runs the section's
//! block. A lane read after the section of a lane holding
//! the whole reduction takes it. A compute program's section the run does
//! not follow, in a block every lane runs, is lowered as it is, but in the
//! last resort, where its values without a shape are missing as elsewhere.

use super::attempt::{Attempt, Form};
use super::cross::keeps_old;
use super::halves::Halves;
use super::operand::inline;
use super::own_bits::prove_own_bits;
use crate::dxil::op::Operation;
use crate::dxil::{self, Binary, Predicate};
use crate::front::ir::{Op, Program, Site, Value};
use crate::hash::{FastMap, FastSet};
use crate::isa::Encoding;
use crate::isa::effects::{Register, effects};
use crate::isa::fields::{Dpp, Field};
use crate::lanes::bdd::Node;
use crate::native::Stage;

/// Why a value a section leaves no shape for is missing.
pub(super) const UNFOLLOWED: &str = "a whole-wave section step the simulation does not follow";

/// What a compute program's section the run does not follow, in a block
/// every lane runs, gives in the last resort, where it is not lowered as it
/// stands: its values without a shape are missing, and 0 where a later
/// write keeps them in some lanes.
pub(super) const SECTION_LEFT: &str =
    "values of a whole-wave section the run does not follow, 0 where a later write keeps them";

/// Why a mesh program's wave reduction other than a minimum or maximum,
/// or its prefix, is refused.
const MESH_REDUCTION: &str = "a wave reduction in a mesh shader";

/// Why a wave prefix of anything but a sum is refused.
const PREFIX_OPERATION: &str = "a wave prefix of an operation other than a sum";

/// Why a reduction the halves of a console wave would exchange where not
/// every lane runs is refused.
const WHERE_NOT_EVERY: &str = "a wave reduction where not every lane runs";

/// Why a wave sum of 16-bit floats on host waves of neither 32 lanes nor
/// the 64 of a whole console wave of 64 is refused.
const HALF_SUM: &str = "a wave sum of 16-bit floats";

/// The lanes of the host waves the 16-bit float tree sum is made for.
const HALF_LANES: u32 = 32;

/// The lanes of a console wave of 64 a host wave runs whole.
const WHOLE_LANES: u32 = 64;

/// The source code of the inline constant -1.
const MINUS_ONE: u16 = 193;

/// The source code of the inline constant 0.
const ZERO: u16 = 128;

/// The SGPR code of `EXEC`'s low dword.
const EXEC_LOW: u16 = 126;

/// The SGPR code of `EXEC`'s high dword.
const EXEC_HIGH: u16 = 127;

/// The SGPR code that reads as 0.
const NULL: u8 = 125;

/// The lanes of a DPP row, less one.
const ROW: u32 = 15;

/// A reduction a section combines lanes by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Reduction {
    /// An integer sum.
    Add,
    /// A sum of 32-bit floats.
    AddFloat,
    /// A sum of the 16-bit floats in the low halves, rounded at each step.
    AddHalf,
    /// The unsigned minimum.
    MinU,
    /// The unsigned maximum.
    MaxU,
    /// The signed minimum.
    MinI,
    /// The signed maximum.
    MaxI,
    /// The minimum of 32-bit floats.
    MinFloat,
    /// The maximum of 32-bit floats.
    MaxFloat,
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
            "add_f32" if name.starts_with("v_") => Self::AddFloat,
            "add_f16" if name.starts_with("v_") => Self::AddHalf,
            "min_u32" => Self::MinU,
            "max_u32" => Self::MaxU,
            "min_i32" => Self::MinI,
            "max_i32" => Self::MaxI,
            "min_f32" if name.starts_with("v_") => Self::MinFloat,
            "max_f32" if name.starts_with("v_") => Self::MaxFloat,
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
            Self::AddFloat => bits == 0 || bits == 0x8000_0000,
            Self::AddHalf => bits.trailing_zeros() >= 15,
            Self::MinU | Self::And => bits == u32::MAX,
            Self::MinI => bits == 0x7FFF_FFFF,
            Self::MaxI => bits == 0x8000_0000,
            Self::MinFloat => bits == 0x7F80_0000,
            Self::MaxFloat => bits == 0xFF80_0000,
        }
    }

    /// Whether combining a lane twice gives the same.
    const fn idempotent(self) -> bool {
        !matches!(self, Self::Add | Self::AddFloat | Self::AddHalf | Self::Xor)
    }

    /// Whether it is a minimum or a maximum.
    const fn bounds(self) -> bool {
        matches!(
            self,
            Self::MinU | Self::MaxU | Self::MinI | Self::MaxI | Self::MinFloat | Self::MaxFloat
        )
    }

    /// Whether it combines 32-bit floats.
    const fn float(self) -> bool {
        matches!(self, Self::AddFloat | Self::MinFloat | Self::MaxFloat)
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
    /// The high dword of the 64-bit sum over the lanes `lanes` of the
    /// values whose low and high dwords the masked terms `low` and `high`
    /// put in.
    Wide {
        /// The low dwords' term.
        low: usize,
        /// The high dwords' term.
        high: usize,
        /// The lanes summed, a bit each.
        lanes: u64,
    },
    /// A dword, the high one where `upper`, of the 64-bit float sum over
    /// the lanes `lanes` of the doubles whose low and high dwords the
    /// masked terms `low` and `high` put in.
    Double {
        /// The low dwords' term.
        low: usize,
        /// The high dwords' term.
        high: usize,
        /// The lanes summed, a bit each.
        lanes: u64,
        /// Whether it is the high dword.
        upper: bool,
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
    /// The reduction of a term over each lane's lanes below it, and the
    /// lane itself where inclusive.
    Prefix(Reduction, usize, bool),
    /// The high dword of the 64-bit sum over every lane of the wave of the
    /// values whose dwords two terms put in, the low's then the high's.
    WideSum(usize, usize),
    /// A dword, the high one where the flag says so, of the 64-bit float
    /// sum over every lane of the wave of the doubles whose dwords two
    /// terms put in, the low's then the high's.
    DoubleSum(usize, usize, bool),
}

/// What the idiom check learns of a value a whole-wave section writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Simulated {
    /// The same constant in every lane.
    Constant,
    /// A value from before the section.
    Own(Value),
    /// A reduction over every lane of a masked term: the reduction, the
    /// term's value from before, and the mask its lanes come from.
    Active(Reduction, Value, Option<Value>),
    /// A prefix of a masked term, as [`Simulated::Active`] gives it.
    Prefix(Reduction, Value, Option<Value>),
    /// Anything else.
    Other,
}

/// What each value the whole-wave section of `program` from instruction
/// `start` to `end` of `block` writes turned out to be.
pub(super) fn simulated(
    program: &Program,
    block: usize,
    start: usize,
    end: usize,
) -> Vec<(Value, Simulated)> {
    let ops = &program.blocks[block].ops;
    let lanes = if program.wave64 { 64 } else { 32 };
    let Some(Field::Scalar { code: saved, .. }) = ops[start].fields.destination else {
        return Vec::new();
    };
    let mut run = Run::new(lanes, u16::from(saved));
    for (place, op) in ops.iter().enumerate().take(end).skip(start + 1) {
        run.step(op, Site { block, op: place });
    }
    let term_of = |index: usize| -> Option<(Value, Option<Value>)> {
        let term = run.terms.get(index)?;
        let op = program.blocks.get(term.site.block)?.ops.get(term.site.op)?;
        let mask = match term.mask {
            Field::Scalar { code, .. } => op.read(Register::scalar(u16::from(code))),
            _ => None,
        };
        Some((term.source, mask))
    };
    run.written
        .keys()
        .map(|&value| {
            let made = match run.shape(value) {
                Some(Shape::Constant(_)) => Simulated::Constant,
                Some(Shape::Own(own)) => Simulated::Own(own),
                Some(Shape::Active(reduction, term)) => term_of(term)
                    .map_or(Simulated::Other, |(source, mask)| {
                        Simulated::Active(reduction, source, mask)
                    }),
                Some(Shape::Prefix(reduction, term, _)) => term_of(term)
                    .map_or(Simulated::Other, |(source, mask)| {
                        Simulated::Prefix(reduction, source, mask)
                    }),
                Some(Shape::Masked(_) | Shape::WideSum(..) | Shape::DoubleSum(..)) | None => {
                    Simulated::Other
                }
            };
            (value, made)
        })
        .collect()
}

/// Where the whole-wave section starting at instruction `start` of `ops`
/// ends: the first later instruction writing `EXEC` from the mask the
/// start saved; none where `start` starts no section or it does not end
/// among `ops`.
pub(crate) fn section_end_in(ops: &[Op], start: usize) -> Option<usize> {
    let op = ops.get(start)?;
    if !starts_section(op) {
        return None;
    }
    let Some(Field::Scalar { code, .. }) = op.fields.destination else {
        return None;
    };
    let saved = op
        .writes
        .iter()
        .find(|&&(register, _)| register == Register::scalar(u16::from(code)))
        .map(|&(_, value)| value)?;
    let exec = Register::scalar(EXEC_LOW);
    ops.iter()
        .enumerate()
        .skip(start + 1)
        .find(|(_, op)| {
            op.writes.iter().any(|&(register, _)| register == exec)
                && op.reads.iter().any(|&(_, value)| value == saved)
        })
        .map(|(end, _)| end)
}

/// What lowering the values leaving one section has made so far.
#[derive(Debug, Default)]
struct Made {
    /// Each term's masked value, by its place among the run's terms.
    terms: FastMap<usize, dxil::Value>,
}

/// The low dwords of a 64-bit add whose carry the high dwords' add may
/// take next.
#[derive(Debug, Clone)]
struct Carried {
    /// The carry the low add wrote.
    carry: Value,
    /// Each lane's first low operand as its DPP moves it, none where the
    /// lane does not write.
    first: Vec<Option<Held>>,
    /// Each lane's second low operand.
    second: Vec<Held>,
    /// The low add's DPP shuffle.
    dpp: Option<Dpp>,
}

/// What a value written in a section holds.
#[derive(Debug, Clone)]
enum Written {
    /// A VGPR's lanes.
    Vector(Vec<Held>),
    /// A scalar's value.
    Scalar(Held),
    /// A pair of VGPRs' lanes, the low one's then the high one's, as a
    /// 64-bit step writes them.
    Pair(Vec<Held>, Vec<Held>),
}

/// A section's run over the console's lanes.
struct Run {
    /// The console wave's lanes.
    lanes: u32,
    /// The lanes `EXEC` holds, a bit each; none once a write the run does
    /// not follow ends it.
    exec: Option<u64>,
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
    /// The low dwords of the 64-bit add the last step began.
    carried: Option<Carried>,
}

impl Run {
    /// A run over a console wave of `lanes` lanes, the start having saved
    /// `EXEC` in the SGPR `saved`.
    fn new(lanes: u32, saved: u16) -> Self {
        let every = if lanes >= 64 {
            u64::MAX
        } else {
            (1 << lanes) - 1
        };
        Self {
            lanes,
            exec: Some(every),
            within: FastSet::from_iter([saved]),
            vectors: FastMap::default(),
            scalars: FastMap::default(),
            terms: Vec::new(),
            written: FastMap::default(),
            carried: None,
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
    /// made, in the lanes `EXEC` holds, anything else nothing the run
    /// follows. A write of `EXEC` sets it, or ends the run.
    fn step(&mut self, op: &Op, site: Site) {
        let name = op.machine.name();
        let exec_written = op
            .writes
            .iter()
            .any(|&(register, _)| matches!(register.0, EXEC_LOW | EXEC_HIGH));
        if exec_written {
            self.exec = self.exec.and_then(|exec| self.exec_after(op, name, exec));
        }
        let plain = op.fields.modifiers.sdwa.is_none()
            && op.fields.modifiers.abs == 0
            && op.fields.modifiers.neg == 0
            && !op.fields.modifiers.clamp
            && op.fields.modifiers.omod == 0;
        let vector = matches!(
            op.machine.encoding,
            Encoding::Vop1 | Encoding::Vop2 | Encoding::Vop3
        );
        let result = if !plain || exec_written || self.exec.is_none() {
            None
        } else if vector {
            self.vector_step(op, site, name)
                .map(|written| self.within_exec(op, written))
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
                Some(Written::Pair(low, high)) if place < 2 && register.is_vector() => {
                    Written::Vector(if place == 0 {
                        low.clone()
                    } else {
                        high.clone()
                    })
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
                Written::Pair(..) => {}
            }
            self.written.insert(value, here);
        }
    }

    /// `EXEC` after `op`, named `name`, writes it, from `exec` before: a
    /// move of a constant into both dwords or either; none for any other
    /// write, which ends the run. A 64-bit move takes an inline integer
    /// sign-extended and no inline float; a 32-bit one either as its bits.
    fn exec_after(&self, op: &Op, name: &str, exec: u64) -> Option<u64> {
        let Some(Field::Scalar { code, .. }) = op.fields.destination else {
            return None;
        };
        let wide = match name {
            "s_mov_b64" => true,
            "s_mov_b32" => false,
            _ => return None,
        };
        let value = moved_mask(op.fields.sources[0]?, wide)?;
        let low = u64::from(u32::MAX);
        let made = match (wide, u16::from(code)) {
            (true, EXEC_LOW) => value,
            (false, EXEC_LOW) => (exec & !low) | (value & low),
            (false, EXEC_HIGH) => (exec & low) | (value << 32),
            _ => return None,
        };
        Some(made & self.every())
    }

    /// `written`, what a vector step of `op` made in every lane, kept only
    /// in the lanes `EXEC` holds: the others keep the destination's old
    /// value.
    fn within_exec(&self, op: &Op, written: Written) -> Written {
        let (Written::Vector(lanes), Some(exec)) = (&written, self.exec) else {
            return written;
        };
        let Some(Field::Vector { register, .. }) = op.fields.destination else {
            return written;
        };
        if exec == self.every() {
            return written;
        }
        let register = Register::vector(u16::from(register));
        let old = self.vectors.get(&register).cloned().unwrap_or_else(|| {
            vec![op.read(register).map_or(Held::Unknown, Held::Own); lanes.len()]
        });
        Written::Vector(
            (0..)
                .zip(lanes.iter().zip(old))
                .map(|(lane, (&new, old))| if (exec >> lane) & 1 == 1 { new } else { old })
                .collect(),
        )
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
            "v_add_co_ci_u32" => self.wide_step(op),
            "v_add_f64" => self.double_step(op),
            "v_bfrev_b32" => Some(Written::Vector(
                self.source(op, 0)
                    .into_iter()
                    .map(|held| match held {
                        Held::Constant(bits) => Held::Constant(bits.reverse_bits()),
                        _ => Held::Unknown,
                    })
                    .collect(),
            )),
            "v_sub_nc_u32" | "v_sub_co_u32" => {
                let [ahead, behind] = [0, 1].map(|index| self.source(op, index));
                Some(Written::Vector(
                    ahead
                        .into_iter()
                        .zip(behind)
                        .map(|(ahead, behind)| difference(ahead, behind))
                        .collect(),
                ))
            }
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
                if name == "v_add_co_u32" {
                    self.carried = op
                        .writes
                        .iter()
                        .find(|&&(register, _)| !register.is_vector())
                        .map(|&(_, carry)| Carried {
                            carry,
                            first: moved.iter().map(|&(read, _)| read).collect(),
                            second: other.clone(),
                            dpp: op.fields.modifiers.dpp,
                        });
                }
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

    /// What `v_add_co_ci_u32` `op` writes where it adds the high dwords of
    /// the 64-bit add whose low dwords the step before added, taking that
    /// add's carry with the same DPP shuffle: in each lane the high dword of
    /// the 64-bit sum of two runs of one pair of terms over lanes apart, or
    /// of one where the other is 0 in both dwords; nothing the run follows
    /// otherwise.
    fn wide_step(&mut self, op: &Op) -> Option<Written> {
        let carried = self.carried.take()?;
        let Some(Field::Scalar { code, .. }) = op.fields.carry else {
            return None;
        };
        if op.read(Register::scalar(u16::from(code))) != Some(carried.carry)
            || op.fields.modifiers.dpp != carried.dpp
        {
            return None;
        }
        let moved = self.moved(op)?;
        let second = self.source(op, 1);
        Some(Written::Vector(
            moved
                .into_iter()
                .zip(second)
                .enumerate()
                .map(|(lane, ((read, old), high_b))| {
                    let Some(high_a) = read else {
                        return old;
                    };
                    let low_a = carried.first.get(lane).copied().flatten();
                    let low_b = carried.second.get(lane).copied();
                    match (low_a, low_b) {
                        (Some(low_a), Some(low_b)) => {
                            self.wide_sum((low_a, high_a), (low_b, high_b))
                        }
                        _ => Held::Unknown,
                    }
                })
                .collect(),
        ))
    }

    /// What `v_add_f64` `op`, without DPP and with `EXEC` full, writes in
    /// each lane: the low and high dwords of the 64-bit float sum of its two
    /// doubles, each a lane's own pair of terms or a sum of one pair, over
    /// lanes apart; one as it is where the other is 0; nothing the run
    /// follows otherwise.
    fn double_step(&self, op: &Op) -> Option<Written> {
        if op.fields.modifiers.dpp.is_some() || self.exec != Some(self.every()) {
            return None;
        }
        let first = self.pair_source(op, 0)?;
        let second = self.pair_source(op, 1)?;
        let (low, high) = first
            .into_iter()
            .zip(second)
            .map(|(a, b)| self.double_sum(a, b))
            .unzip();
        Some(Written::Pair(low, high))
    }

    /// What each lane holds of the 64-bit source `index` of `op`, its low
    /// and high dwords: a pair of VGPRs, a pair of SGPRs alike in every
    /// lane, or the constant 0; none for another operand.
    fn pair_source(&self, op: &Op, index: usize) -> Option<Vec<(Held, Held)>> {
        let lanes = self.lanes as usize;
        match op.fields.sources.get(index).copied().flatten()? {
            Field::Vector {
                register,
                dwords: 2,
            } => {
                let [low, high] = [0, 1].map(|at| {
                    let register = Register::vector(u16::from(register) + at);
                    self.vectors.get(&register).cloned().unwrap_or_else(|| {
                        vec![op.read(register).map_or(Held::Unknown, Held::Own); lanes]
                    })
                });
                Some(low.into_iter().zip(high).collect())
            }
            Field::Scalar { code, dwords: 2 } => {
                let code = u16::from(code);
                let pair = (self.scalar(op, code), self.scalar(op, code + 1));
                Some(vec![pair; lanes])
            }
            Field::Inline(0x80) => Some(vec![(Held::Constant(0), Held::Constant(0)); lanes]),
            _ => None,
        }
    }

    /// What the two dwords of the 64-bit float sum of a lane's doubles `a`
    /// and `b`, each its low and high dwords, hold: one as it is where the
    /// other is 0 in both; the sum over the lanes of both of one pair of
    /// terms where they are apart; nothing the run follows otherwise.
    fn double_sum(&self, a: (Held, Held), b: (Held, Held)) -> (Held, Held) {
        let zero = (Held::Constant(0), Held::Constant(0));
        if b == zero {
            return a;
        }
        if a == zero {
            return b;
        }
        match (self.double_pair(a), self.double_pair(b)) {
            (Some((low, high, first)), Some((other_low, other_high, second)))
                if low == other_low && high == other_high && first & second == 0 =>
            {
                let lanes = first | second;
                (
                    Held::Double {
                        low,
                        high,
                        lanes,
                        upper: false,
                    },
                    Held::Double {
                        low,
                        high,
                        lanes,
                        upper: true,
                    },
                )
            }
            _ => (Held::Unknown, Held::Unknown),
        }
    }

    /// The pair of terms, low then high, and the lanes a lane's double
    /// holds of a 64-bit float sum: one lane's own two terms, put in alike,
    /// or a sum's two dwords.
    fn double_pair(&self, (low, high): (Held, Held)) -> Option<(usize, usize, u64)> {
        match (low, high) {
            (
                Held::Lanes {
                    term: low,
                    reduction: None,
                    lanes,
                },
                Held::Lanes {
                    term: high,
                    reduction: None,
                    lanes: other,
                },
            ) if lanes == other && self.paired(low, high) => Some((low, high, lanes)),
            (
                Held::Double {
                    low,
                    high,
                    lanes,
                    upper: false,
                },
                Held::Double {
                    low: other_low,
                    high: other_high,
                    lanes: other,
                    upper: true,
                },
            ) if low == other_low && high == other_high && lanes == other => {
                Some((low, high, lanes))
            }
            _ => None,
        }
    }

    /// What the high dword of the 64-bit sum of a lane's two values, each
    /// its low and high dwords, holds: one as it is where the other is 0 in
    /// both; the sum over the lanes of both of one pair of terms where they
    /// are apart; nothing the run follows otherwise.
    fn wide_sum(&self, a: (Held, Held), b: (Held, Held)) -> Held {
        let zero = (Held::Constant(0), Held::Constant(0));
        if b == zero {
            return a.1;
        }
        if a == zero {
            return b.1;
        }
        match (self.wide_pair(a), self.wide_pair(b)) {
            (Some((low, high, first)), Some((other_low, other_high, second)))
                if low == other_low && high == other_high && first & second == 0 =>
            {
                Held::Wide {
                    low,
                    high,
                    lanes: first | second,
                }
            }
            _ => Held::Unknown,
        }
    }

    /// The pair of terms, low then high, and the lanes a lane's low and
    /// high dwords hold of a 64-bit sum: one lane's own two terms, put in
    /// alike, or a sum's two dwords.
    fn wide_pair(&self, (low, high): (Held, Held)) -> Option<(usize, usize, u64)> {
        match (low, high) {
            (
                Held::Lanes {
                    term: low,
                    reduction: None,
                    lanes,
                },
                Held::Lanes {
                    term: high,
                    reduction: None,
                    lanes: other,
                },
            ) if lanes == other && self.paired(low, high) => Some((low, high, lanes)),
            (
                Held::Lanes {
                    term: low,
                    reduction: Some(Reduction::Add),
                    lanes,
                },
                Held::Wide {
                    low: other,
                    high,
                    lanes: wide,
                },
            ) if low == other && lanes == wide => Some((low, high, lanes)),
            _ => None,
        }
    }

    /// Whether the terms `low` and `high` put in the two dwords of one
    /// value: both with identity 0, by one mask.
    fn paired(&self, low: usize, high: usize) -> bool {
        match (self.terms.get(low), self.terms.get(high)) {
            (Some(low), Some(high)) => {
                low.identity == 0 && high.identity == 0 && low.mask == high.mask
            }
            _ => false,
        }
    }

    /// Each lane's source 0 of `op` as its DPP moves it, none where the
    /// lane does not write, with the destination's old value; nothing the
    /// run follows for a DPP read with `EXEC` not full.
    fn moved(&self, op: &Op) -> Option<Vec<(Option<Held>, Held)>> {
        if op.fields.modifiers.dpp.is_some() && self.exec != Some(self.every()) {
            return None;
        }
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

    /// The constant every lane holds of source `index` of `op`, a VGPR the
    /// run set to it.
    fn held_constant(&self, op: &Op, index: usize) -> Option<u32> {
        let lanes = self.source(op, index);
        let Held::Constant(bits) = *lanes.first()? else {
            return None;
        };
        lanes
            .iter()
            .all(|&held| held == Held::Constant(bits))
            .then_some(bits)
    }

    /// The lanes of `v_cndmask_b32` `op` at `site` putting each lane's own
    /// value of source 1 where a mask within the saved one holds in it, else
    /// source 0, a constant or a VGPR the run set to one: a masked term, one
    /// lane each.
    fn masked(&mut self, op: &Op, site: Site) -> Option<Vec<Held>> {
        if op.fields.modifiers.dpp.is_some() {
            return None;
        }
        let identity = Self::constant(op, 0).or_else(|| self.held_constant(op, 0))?;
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
            Written::Pair(..) => None,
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
            Held::Wide { low, high, lanes } if lanes == self.every() && self.paired(low, high) => {
                Some(Shape::WideSum(low, high))
            }
            Held::Double {
                low,
                high,
                lanes,
                upper,
            } if lanes == self.every() && self.paired(low, high) => {
                Some(Shape::DoubleSum(low, high, upper))
            }
            _ => None,
        }
    }

    /// The shape of a VGPR whose lanes hold `lanes`: the same constant,
    /// value from before or reduction over every lane in each, each lane's
    /// own masked term, or a prefix.
    fn vector_shape(&self, lanes: &[Held]) -> Option<Shape> {
        let first = *lanes.first()?;
        if lanes.iter().all(|&held| held == first) {
            return self.scalar_shape(first);
        }
        if let Held::Lanes { term, .. } = first
            && (0..).zip(lanes).all(|(lane, &held)| {
                held == Held::Lanes {
                    term,
                    reduction: None,
                    lanes: 1 << lane,
                }
            })
        {
            return Some(Shape::Masked(term));
        }
        self.prefix_shape(lanes)
    }

    /// The prefix the lanes `lanes` hold: each lane the reduction of one
    /// term over the lanes below it and itself, lane 0 its own one-lane
    /// term; or over the lanes below it, lane 0 the identity and lane 1 a
    /// one-lane term. One reduction throughout, its identity the term's.
    fn prefix_shape(&self, lanes: &[Held]) -> Option<Shape> {
        let one = |held: Held| match held {
            Held::Lanes {
                term,
                reduction: None,
                lanes: 1,
            } => Some(term),
            _ => None,
        };
        let (inclusive, term) = match *lanes.first()? {
            Held::Constant(_) => (false, one(*lanes.get(1)?)?),
            held => (true, one(held)?),
        };
        let mut reduction = None;
        for (lane, &held) in (0_u32..).zip(lanes) {
            let count = if inclusive { lane + 1 } else { lane };
            let below = if count >= 64 {
                u64::MAX
            } else {
                (1 << count) - 1
            };
            let fits = match held {
                Held::Constant(bits) => {
                    count == 0 && reduction.is_none_or(|r: Reduction| r.takes(bits))
                }
                Held::Lanes {
                    term: found,
                    reduction: None,
                    lanes,
                } => found == term && lanes == below && count == 1,
                Held::Lanes {
                    term: found,
                    reduction: Some(made),
                    lanes,
                } => {
                    found == term
                        && lanes == below
                        && count > 1
                        && *reduction.get_or_insert(made) == made
                }
                Held::Unknown | Held::Own(_) | Held::Wide { .. } | Held::Double { .. } => false,
            };
            if !fits {
                return None;
            }
        }
        let reduction = reduction?;
        if let Some(&Held::Constant(bits)) = lanes.first()
            && !reduction.takes(bits)
        {
            return None;
        }
        self.identity_fits(term, reduction)
            .then_some(Shape::Prefix(reduction, term, inclusive))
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
            && (reduction.idempotent() || low & high == 0)
            && (reduction != Reduction::AddHalf || buddies(low, high)) =>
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

/// Whether the lanes `a` and `b` are two runs the balanced tree in lane
/// order joins: of one power-of-two size below 64, each aligned to it, the
/// lower starting at a multiple of twice the size and the higher right
/// after it.
fn buddies(a: u64, b: u64) -> bool {
    let (low, high) = if a.trailing_zeros() < b.trailing_zeros() {
        (a, b)
    } else {
        (b, a)
    };
    let size = low.count_ones();
    let start = low.trailing_zeros();
    let run = |from: u32| (u64::MAX >> (64 - size)) << from;
    size == high.count_ones()
        && size.is_power_of_two()
        && size < 64
        && start % (2 * size) == 0
        && low == run(start)
        && high == run(start + size)
}

/// What a lane holds of `ahead` less `behind`: two sums of one term, the
/// second's lanes among the first's, give the sum over the lanes between,
/// 0 for none; less 0, the first as it is.
fn difference(ahead: Held, behind: Held) -> Held {
    match (ahead, behind) {
        (held, Held::Constant(0)) => held,
        (
            Held::Lanes {
                term,
                reduction: first,
                lanes: all,
            },
            Held::Lanes {
                term: other,
                reduction: second,
                lanes: some,
            },
        ) if term == other
            && first.is_none_or(|first| first == Reduction::Add)
            && second.is_none_or(|second| second == Reduction::Add)
            && some & !all == 0 =>
        {
            let left = all & !some;
            match left.count_ones() {
                0 => Held::Constant(0),
                1 => Held::Lanes {
                    term,
                    reduction: None,
                    lanes: left,
                },
                _ => Held::Lanes {
                    term,
                    reduction: Some(Reduction::Add),
                    lanes: left,
                },
            }
        }
        _ => Held::Unknown,
    }
}

/// The lanes a move into `EXEC` of the operand `field` sets, a 64-bit one
/// when `wide`: an inline integer, sign-extended for 64 bits; an inline
/// float as its bits, for 32 bits only; a literal as it is; the null SGPR
/// as none. None for anything else.
fn moved_mask(field: Field, wide: bool) -> Option<u64> {
    match field {
        Field::Scalar { code: NULL, .. } => Some(0),
        Field::Inline(code @ 128..=208) => {
            let bits = inline(code)?;
            Some(if wide {
                i64::from(bits.cast_signed()).cast_unsigned()
            } else {
                u64::from(bits)
            })
        }
        Field::Inline(code) if !wide => inline(code).map(u64::from),
        Field::Literal(literal) => Some(u64::from(literal)),
        _ => None,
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

/// Whether `op` starts a whole-wave section: an `s_or_saveexec` of -1, or
/// an `s_nand_saveexec` of 0, saving `EXEC` in an SGPR.
pub(super) fn starts_section(op: &Op) -> bool {
    let name = op.machine.name();
    let all = match op.fields.sources[0] {
        Some(Field::Inline(MINUS_ONE)) => name.starts_with("s_or_saveexec_"),
        Some(Field::Inline(ZERO)) => name.starts_with("s_nand_saveexec_"),
        _ => false,
    };
    all && matches!(op.fields.destination, Some(Field::Scalar { .. }))
}

impl Attempt<'_> {
    /// Where the whole-wave section starting at instruction `start` of
    /// `block` ends: the first later instruction of the block writing
    /// `EXEC` from the mask the start saved; none where `start` starts no
    /// section or the section does not end in its block.
    pub(super) fn section_end(&self, block: usize, start: usize) -> Option<usize> {
        section_end_in(&self.ir.blocks.get(block)?.ops, start)
    }

    /// Lowers the instructions of `block` between the section's start and
    /// its `end`, after the start: every value that leaves the section,
    /// read by an instruction outside it or a join, made from its shape in
    /// the current block, the rest missing; and a later lane read in the
    /// block of a lane a reduction left whole. Where some value leaving a
    /// compute program's section has no shape, but every lane of its console
    /// wave runs the block, the section is left to be lowered as it is, and
    /// false given; in the last resort it is not, its values without a shape
    /// missing as elsewhere, named inexact.
    ///
    /// # Errors
    ///
    /// Refuses an effect inside the section.
    pub(super) fn section(
        &mut self,
        block: usize,
        start: usize,
        end: usize,
    ) -> Result<bool, &'static str> {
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
        let reads = self.reads_after(&run, block, end);
        let followed = leaving.iter().all(|&value| {
            run.shape(value).is_some() || reads.iter().any(|&(_, read, _)| read == value)
        });
        if !followed
            && self.native.stage == Stage::Cs
            && self.console_lanes
            && self.every_lane(block)
        {
            if !self.modes.last_resort {
                return Ok(false);
            }
            self.out.inexact.insert(SECTION_LEFT);
        }
        let mut made = Made::default();
        let at = Site { block, op: start };
        for &value in &written {
            let form = if leaving.contains(&value) {
                match run.shape(value) {
                    Some(shape) => match self.shaped(at, shape, Some(value), &run.terms, &mut made)
                    {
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
        for (site, _, shape) in reads {
            let or = self.ir.op(site).writes.first().map(|&(_, value)| value);
            let form = match self.shaped(at, shape, or, &run.terms, &mut made) {
                Ok(number) => Form::Number(number),
                Err(reason) => Form::Missing(reason),
            };
            self.section_reads.insert(site, form);
        }
        Ok(true)
    }

    /// The lane reads after `end` in `block` of a VGPR the section `run`
    /// left, at a constant lane holding a whole wave's reduction, a
    /// constant or a value from before: each read's site, the value it
    /// reads and that lane's shape.
    fn reads_after(&self, run: &Run, block: usize, end: usize) -> Vec<(Site, Value, Shape)> {
        let ops = &self.ir.blocks[block].ops;
        let mut found = Vec::new();
        for (place, op) in ops.iter().enumerate().skip(end + 1) {
            if op.machine.name() != "v_readlane_b32" {
                continue;
            }
            let Some(Field::Vector { register, .. }) = op.fields.sources[0] else {
                continue;
            };
            let Some(value) = op.read(Register::vector(u16::from(register))) else {
                continue;
            };
            let Some(Written::Vector(lanes)) = run.written.get(&value) else {
                continue;
            };
            let Some(lane) = Run::constant(op, 1) else {
                continue;
            };
            let held = lanes.get((lane % run.lanes) as usize).copied();
            if let Some(shape) = held.and_then(|held| run.scalar_shape(held)) {
                found.push((Site { block, op: place }, value, shape));
            }
        }
        found
    }

    /// The values of `written` that an instruction outside the range
    /// `inside` of `block`'s instructions reads, or a join something reads
    /// takes: a join nothing reads takes no value out of the section, unless
    /// `RAVANA_SECTION_JOINS=0` counts every join.
    fn leaving(
        &self,
        block: usize,
        inside: std::ops::Range<usize>,
        written: &FastSet<Value>,
    ) -> FastSet<Value> {
        let joins = self.switches.section_joins.then(|| self.joins_read());
        let mut found = FastSet::default();
        for (at, here) in self.ir.blocks.iter().enumerate() {
            for phi in here
                .phis
                .iter()
                .filter(|phi| joins.is_none_or(|joins| joins.contains(&phi.value)))
            {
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
                found.extend(
                    self.genuine_reads(at, place, op)
                        .filter(|value| written.contains(value)),
                );
            }
        }
        found
    }

    /// The values `op`, instruction `place` of block `at`, reads: those of
    /// the registers it reads, all it is given where its reads are not
    /// known. A register's old value it writes over counts only where a
    /// guard keeps it in some lanes or it adds into it or keeps a half of
    /// it.
    fn genuine_reads<'o>(
        &self,
        at: usize,
        place: usize,
        op: &'o Op,
    ) -> impl Iterator<Item = Value> + use<'o> {
        let ir = self.ir;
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
        op.reads
            .iter()
            .filter(move |(register, _)| {
                keeps
                    || genuine
                        .as_ref()
                        .is_none_or(|reads| reads.contains(register))
            })
            .map(|&(_, value)| value)
    }

    /// The values of the program's joins something reads: those an
    /// instruction reads, as [`Attempt::genuine_reads`] counts them, and
    /// those a join so read takes, found once an attempt.
    fn joins_read(&self) -> &FastSet<Value> {
        self.joins_read.get_or_init(|| {
            let ir = self.ir;
            let mut read = FastSet::default();
            for (at, here) in ir.blocks.iter().enumerate() {
                for (place, op) in here.ops.iter().enumerate() {
                    read.extend(self.genuine_reads(at, place, op));
                }
            }
            let joins: FastMap<Value, &[Value]> = ir
                .blocks
                .iter()
                .flat_map(|here| &here.phis)
                .map(|phi| (phi.value, phi.arguments.as_slice()))
                .collect();
            let mut pending: Vec<Value> = joins
                .keys()
                .copied()
                .filter(|value| read.contains(value))
                .collect();
            let mut live = FastSet::default();
            while let Some(value) = pending.pop() {
                if !live.insert(value) {
                    continue;
                }
                if let Some(arguments) = joins.get(&value) {
                    pending.extend(
                        arguments
                            .iter()
                            .copied()
                            .filter(|argument| joins.contains_key(argument)),
                    );
                }
            }
            live
        })
    }

    /// The dword the shape `shape` gives, in the current block, which is
    /// that of the section starting at `at`, over the run's `terms`, each
    /// term's masked value made once in `made`: a reduction or prefix over
    /// the host wave, its halves' combined where a console wave of 64 runs
    /// as two that exchange, but for a wave OR `or` the own-bit proof shows
    /// only steers a loop over each lane's own bits, the host wave's own.
    ///
    /// # Errors
    ///
    /// Returns why a value from before or a mask's lane boolean is
    /// missing; refuses a mesh program's reduction other than a minimum or
    /// maximum and its prefixes, a prefix of anything but a sum, the 16-bit
    /// float sum, and a reduction the halves would exchange where not every
    /// lane runs, its block needed.
    fn shaped(
        &mut self,
        at: Site,
        shape: Shape,
        or: Option<Value>,
        terms: &[Term],
        made: &mut Made,
    ) -> Result<dxil::Value, &'static str> {
        let mut term = |attempt: &mut Self, index: usize| -> Result<dxil::Value, &'static str> {
            if let Some(&known) = made.terms.get(&index) {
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
            made.terms.insert(index, value);
            Ok(value)
        };
        Ok(match shape {
            Shape::Constant(bits) => self.int(bits),
            Shape::Own(value) => self.number(value)?,
            Shape::Masked(index) => term(self, index)?,
            Shape::Active(reduction, index) => {
                if self.mesh.is_some() && !reduction.bounds() {
                    return Err(MESH_REDUCTION);
                }
                if reduction == Reduction::AddHalf {
                    let x = term(self, index)?;
                    let identity = terms.get(index).map_or(0, |term| term.identity);
                    return self.half_summed(at.block, x, identity);
                }
                let x = term(self, index)?;
                let reduced = self.wave_reduced(reduction, x);
                let own = reduction == Reduction::Or
                    && or.is_some_and(|or| self.own_bits(at.block, or, terms.get(index)));
                if own {
                    reduced
                } else {
                    self.halves_combined(at, reduction, reduced)?
                }
            }
            Shape::WideSum(low, high) => {
                if self.mesh.is_some() {
                    return Err(MESH_REDUCTION);
                }
                let low = term(self, low)?;
                let high = term(self, high)?;
                self.wide_summed(at.block, low, high)?
            }
            Shape::DoubleSum(low, high, upper) => {
                if self.mesh.is_some() {
                    return Err(MESH_REDUCTION);
                }
                let low = term(self, low)?;
                let high = term(self, high)?;
                self.double_summed(at.block, [low, high], upper)?
            }
            Shape::Prefix(reduction, index, inclusive) => {
                if self.mesh.is_some() {
                    return Err(MESH_REDUCTION);
                }
                if !matches!(reduction, Reduction::Add | Reduction::AddFloat) {
                    return Err(PREFIX_OPERATION);
                }
                let x = term(self, index)?;
                self.prefixed(at.block, reduction, x, inclusive)?
            }
        })
    }

    /// Whether the wave OR `or`, which the section's term `term` leaves in
    /// `block`, a block not every lane of a console wave run as two host
    /// waves that exchange runs, only steers a loop over each lane's own
    /// bits (spec 12 3.25), so the host wave's own OR is final; the loop's
    /// alike values are kept for its first-lane reads.
    fn own_bits(&mut self, block: usize, or: Value, term: Option<&Term>) -> bool {
        let exchanging = !self.modes.local && self.halves.as_ref().is_some_and(Halves::exchanging);
        let Some(term) = term else {
            return false;
        };
        if !exchanging || self.every_lane(block) {
            return false;
        }
        let Field::Scalar { code, .. } = term.mask else {
            return false;
        };
        let Some(mask) = self
            .ir
            .op(term.site)
            .read(Register::scalar(u16::from(code)))
        else {
            return false;
        };
        match prove_own_bits(self.ir, self.lanes, &self.defs, (or, term.source, mask)) {
            Ok(found) => {
                self.own_alike.extend(found.alike);
                true
            }
            Err(_) => false,
        }
    }

    /// The reduction `reduction` the console wave takes of `mine`, its host
    /// wave's, in the section starting at `at`: as it is unless a console
    /// wave of 64 runs as two host waves that exchange, which then exchange
    /// their halves' and combine them. A mesh program's console wave of 64
    /// exchanges its halves' at a meeting of the two on their own, or where
    /// every thread of the group may not run alike takes its host wave's
    /// own unsigned minimum where that is a minimum waterfall's.
    ///
    /// # Errors
    ///
    /// Refuses where not every lane of the console wave runs the section's
    /// block, a compute program's block needed; a mesh program's where not
    /// every thread of the group runs it alike, or whose halves have no
    /// shared dwords to meet in.
    fn halves_combined(
        &mut self,
        at: Site,
        reduction: Reduction,
        mine: dxil::Value,
    ) -> Result<dxil::Value, &'static str> {
        if self.mesh.is_some() {
            if !self.ir.wave64 {
                return Ok(mine);
            }
            if !self.group_runs_alike(at.block) {
                if reduction == Reduction::MinU && self.proven_minimum(at) {
                    return Ok(mine);
                }
                return Err(WHERE_NOT_EVERY);
            }
            let [lower, upper] = self.mesh_halves(mine).ok_or(WHERE_NOT_EVERY)?;
            return Ok(self.combined(reduction, lower, upper));
        }
        let exchanging = !self.modes.local && self.halves.as_ref().is_some_and(Halves::exchanging);
        if !exchanging {
            return Ok(mine);
        }
        if !self.every_lane(at.block) {
            return Err(self.need(at.block, WHERE_NOT_EVERY));
        }
        let [lower, upper] = self.exchange(mine);
        Ok(self.combined(reduction, lower, upper))
    }

    /// The high dword of the 64-bit sum over the console wave of each
    /// lane's value whose dwords are `low` and `high`: the host wave's sum,
    /// and where a console wave of 64 runs as two host waves that
    /// exchange, the halves' sums exchanged a dword at a time and added.
    ///
    /// # Errors
    ///
    /// Refuses where not every lane of the console wave runs `block`, its
    /// block needed.
    fn wide_summed(
        &mut self,
        block: usize,
        low: dxil::Value,
        high: dxil::Value,
    ) -> Result<dxil::Value, &'static str> {
        let value = self.join(low, high);
        let long = self.out.module.int(64);
        let byte = self.out.types.byte;
        let function =
            self.out
                .module
                .operation(Operation::WaveActiveOp, long, long, &[long, byte, byte]);
        let kind = self.out.module.i8(0);
        let unsigned = self.out.module.i8(1);
        let sum = self.out.module.call_operation(
            self.current,
            function,
            Operation::WaveActiveOp,
            &[value, kind, unsigned],
        );
        let exchanging = !self.modes.local && self.halves.as_ref().is_some_and(Halves::exchanging);
        if !exchanging {
            return Ok(self.split(sum)[1]);
        }
        if !self.every_lane(block) {
            return Err(self.need(block, WHERE_NOT_EVERY));
        }
        let [low, high] = self.split(sum);
        let [lower_low, upper_low] = self.exchange(low);
        let [lower_high, upper_high] = self.exchange(high);
        let lower = self.join(lower_low, lower_high);
        let upper = self.join(upper_low, upper_high);
        let total = self.binary(Binary::Add, lower, upper);
        Ok(self.split(total)[1])
    }

    /// A dword, the high one where `upper`, of the 64-bit float sum over
    /// the console wave of each lane's double whose dwords are `low` and
    /// `high`: the host wave's sum, and where a console wave of 64 runs as
    /// two host waves that exchange, the halves' sums exchanged a dword at a
    /// time, made doubles again and added, the lower half's first.
    ///
    /// # Errors
    ///
    /// Refuses where not every lane of the console wave runs `block`, its
    /// block needed.
    fn double_summed(
        &mut self,
        block: usize,
        [low, high]: [dxil::Value; 2],
        upper: bool,
    ) -> Result<dxil::Value, &'static str> {
        let value = self.made_double(low, high);
        let double = self.out.module.double();
        let byte = self.out.types.byte;
        let function = self.out.module.operation(
            Operation::WaveActiveOp,
            double,
            double,
            &[double, byte, byte],
        );
        let kind = self.out.module.i8(0);
        let signed = self.out.module.i8(0);
        let mut sum = self.out.module.call_operation(
            self.current,
            function,
            Operation::WaveActiveOp,
            &[value, kind, signed],
        );
        let exchanging = !self.modes.local && self.halves.as_ref().is_some_and(Halves::exchanging);
        if exchanging {
            if !self.every_lane(block) {
                return Err(self.need(block, WHERE_NOT_EVERY));
            }
            let [low, high] = self.split_double(sum);
            let [lower_low, upper_low] = self.exchange(low);
            let [lower_high, upper_high] = self.exchange(high);
            let lower = self.made_double(lower_low, lower_high);
            let higher = self.made_double(upper_low, upper_high);
            sum = self.binary(Binary::FAdd, lower, higher);
        }
        Ok(self.split_double(sum)[usize::from(upper)])
    }

    /// The double whose low and high dwords are `low` and `high`.
    fn made_double(&mut self, low: dxil::Value, high: dxil::Value) -> dxil::Value {
        let double = self.out.module.double();
        let int = self.out.types.int;
        let function =
            self.out
                .module
                .operation(Operation::MakeDouble, double, double, &[int, int]);
        self.out
            .module
            .call_operation(self.current, function, Operation::MakeDouble, &[low, high])
    }

    /// The low and high dwords of the double `x`.
    fn split_double(&mut self, x: dxil::Value) -> [dxil::Value; 2] {
        let double = self.out.module.double();
        let int = self.out.types.int;
        let pair = self
            .out
            .module
            .structure(Some("dx.types.splitdouble"), &[int, int]);
        let function = self
            .out
            .module
            .operation(Operation::SplitDouble, double, pair, &[double]);
        let split =
            self.out
                .module
                .call_operation(self.current, function, Operation::SplitDouble, &[x]);
        let block = self.current;
        [0, 1].map(|field| self.out.module.extract(block, split, field))
    }

    /// The sum the console's balanced tree in lane order makes of the
    /// 16-bit floats in the low halves of `x` over every lane of the console
    /// wave, the lanes elsewhere giving `identity`'s low half, each addition
    /// rounded to the nearest even: over the host wave's lanes, each of five
    /// steps adds to each lane's part the part of the aligned group beside
    /// its own, read from that group's lowest running lane; a console wave
    /// of 64 run as two host waves adds the lower half's sum and the
    /// upper's, and one a host wave of 64 runs whole takes a sixth step over
    /// the two halves of the wave. The high half is the console wave's lane
    /// 0's, the identity's where that lane is elsewhere.
    ///
    /// # Errors
    ///
    /// Refuses the sum where the host's waves are of neither 32 lanes nor
    /// the 64 of a whole console wave of 64, and where a console wave of 64
    /// runs as two host waves that exchange but not every lane runs
    /// `block`, its block needed.
    fn half_summed(
        &mut self,
        block: usize,
        x: dxil::Value,
        identity: u32,
    ) -> Result<dxil::Value, &'static str> {
        let exchanging = !self.modes.local && self.halves.as_ref().is_some_and(Halves::exchanging);
        let halves = self.halves.is_some();
        let whole = self.ir.wave64 && !halves && self.out.wave_size == Some(WHOLE_LANES);
        if whole {
            return Ok(self.half_summed_whole(x, identity));
        }
        let narrow = self.host.widest_wave == HALF_LANES || self.out.wave_size == Some(HALF_LANES);
        if (self.ir.wave64 && !halves) || !narrow {
            return Err(HALF_SUM);
        }
        if exchanging && !self.every_lane(block) {
            return Err(self.need(block, WHERE_NOT_EVERY));
        }
        let every = self.out.module.bool(true);
        let [running, _] = self.ballot_words(every);
        let lane = self.lane_index();
        let low_half = self.int(0xFFFF);
        let whole = self.int(identity);
        let identity = self.int(identity & 0xFFFF);
        let zero = self.int(0);
        let one = self.int(1);
        let mut sum = self.binary(Binary::And, x, low_half);
        for step in 0..5_u32 {
            let shift = self.int(step);
            let group = self.binary(Binary::LShr, lane, shift);
            let partner = self.binary(Binary::Xor, group, one);
            let start = self.binary(Binary::Shl, partner, shift);
            let ones = self.int((1_u32 << (1_u32 << step)) - 1);
            let span = self.binary(Binary::Shl, ones, start);
            let present = self.binary(Binary::And, running, span);
            let any = self.compare(Predicate::Ne, present, zero);
            let lowest = self.unary(Operation::FirstbitLo, present);
            let from = self.select(any, lowest, lane);
            let read = self.read_at(sum, from);
            let part = self.select(any, read, identity);
            sum = self.half_added(sum, part);
        }
        let lane_zero = self.masked(running, 1);
        let zero_runs = self.compare(Predicate::Ne, lane_zero, zero);
        let first = self.read_at(x, zero);
        let first = self.select(zero_runs, first, whole);
        let high_half = self.int(0xFFFF_0000);
        let mut top = self.binary(Binary::And, first, high_half);
        if exchanging {
            let [lower, upper] = self.exchange(sum);
            sum = self.half_added(lower, upper);
            top = self.exchange(top)[0];
        }
        Ok(self.binary(Binary::Or, top, sum))
    }

    /// [`Attempt::half_summed`] over a console wave of 64 a host wave of 64
    /// runs whole: six steps over the wave's two ballot dwords, each lane
    /// adding the part of the aligned group beside its own, read from that
    /// group's lowest running lane, the identity where none runs; the high
    /// half lane 0's, the identity's where it does not run.
    fn half_summed_whole(&mut self, x: dxil::Value, identity: u32) -> dxil::Value {
        let every = self.out.module.bool(true);
        let [low, high] = self.ballot_words(every);
        let lane = self.lane_index();
        let low_half = self.int(0xFFFF);
        let whole = self.int(identity);
        let identity = self.int(identity & 0xFFFF);
        let zero = self.int(0);
        let one = self.int(1);
        let word_lanes = self.int(HALF_LANES);
        let within_word = self.int(HALF_LANES - 1);
        let mut sum = self.binary(Binary::And, x, low_half);
        for step in 0..6_u32 {
            let shift = self.int(step);
            let group = self.binary(Binary::LShr, lane, shift);
            let partner = self.binary(Binary::Xor, group, one);
            let start = self.binary(Binary::Shl, partner, shift);
            let upper = self.compare(Predicate::UGe, start, word_lanes);
            let word = self.select(upper, high, low);
            let ones = self.int(u32::MAX >> (HALF_LANES - (1_u32 << step)));
            let at = self.binary(Binary::And, start, within_word);
            let span = self.binary(Binary::Shl, ones, at);
            let present = self.binary(Binary::And, word, span);
            let any = self.compare(Predicate::Ne, present, zero);
            let lowest = self.unary(Operation::FirstbitLo, present);
            let base = self.select(upper, word_lanes, zero);
            let lowest = self.binary(Binary::Add, lowest, base);
            let from = self.select(any, lowest, lane);
            let read = self.read_at(sum, from);
            let part = self.select(any, read, identity);
            sum = self.half_added(sum, part);
        }
        let lane_zero = self.masked(low, 1);
        let zero_runs = self.compare(Predicate::Ne, lane_zero, zero);
        let first = self.read_at(x, zero);
        let first = self.select(zero_runs, first, whole);
        let high_half = self.int(0xFFFF_0000);
        let top = self.binary(Binary::And, first, high_half);
        self.binary(Binary::Or, top, sum)
    }

    /// The 16-bit float sum of the halves in the low bits of `a` and `b`,
    /// added as floats and rounded to the nearest even half, in the low
    /// bits.
    fn half_added(&mut self, a: dxil::Value, b: dxil::Value) -> dxil::Value {
        let [a, b] = [a, b].map(|half| self.widened(half));
        let added = self.binary(Binary::FAdd, a, b);
        self.nearest_half(added)
    }

    /// `a` and `b` combined by `reduction`.
    fn combined(&mut self, reduction: Reduction, a: dxil::Value, b: dxil::Value) -> dxil::Value {
        let float_operation = match reduction {
            Reduction::MinFloat => Some(Operation::FMin),
            Reduction::MaxFloat => Some(Operation::FMax),
            _ => None,
        };
        if let Some(operation) = float_operation {
            let [a, b] = [a, b].map(|bits| self.float_of(bits));
            let made = self.float_binary(operation, a, b);
            return self.bits_of(made);
        }
        match reduction {
            Reduction::AddFloat => {
                let [a, b] = [a, b].map(|bits| self.float_of(bits));
                let made = self.binary(Binary::FAdd, a, b);
                self.bits_of(made)
            }
            Reduction::Or => self.binary(Binary::Or, a, b),
            Reduction::And => self.binary(Binary::And, a, b),
            Reduction::Xor => self.binary(Binary::Xor, a, b),
            Reduction::MinU => self.integer_binary(Operation::UMin, a, b),
            Reduction::MaxU => self.integer_binary(Operation::UMax, a, b),
            Reduction::MinI => self.integer_binary(Operation::IMin, a, b),
            Reduction::MaxI => self.integer_binary(Operation::IMax, a, b),
            _ => self.binary(Binary::Add, a, b),
        }
    }

    /// The prefix sum `reduction` makes of `x` below each lane, and of the
    /// lane itself where `inclusive`, over the host wave; where a console
    /// wave of 64 runs as two host waves that exchange, the upper half's
    /// lanes add the lower half's total.
    ///
    /// # Errors
    ///
    /// Refuses where not every lane of the console wave runs `block`, its
    /// block needed.
    fn prefixed(
        &mut self,
        block: usize,
        reduction: Reduction,
        x: dxil::Value,
        inclusive: bool,
    ) -> Result<dxil::Value, &'static str> {
        let below = self.wave_summed(Operation::WavePrefixOp, reduction, x);
        let mine = if inclusive {
            self.combined(reduction, below, x)
        } else {
            below
        };
        let exchanging = !self.modes.local && self.halves.as_ref().is_some_and(Halves::exchanging);
        if !exchanging {
            return Ok(mine);
        }
        if !self.every_lane(block) {
            return Err(self.need(block, WHERE_NOT_EVERY));
        }
        let total = self.wave_summed(Operation::WaveActiveOp, reduction, x);
        let [lower, _] = self.exchange(total);
        let half = self.numbers().map(|numbers| numbers.half);
        let Some(half) = half else {
            return Ok(mine);
        };
        let carried = self.combined(reduction, mine, lower);
        let zero = self.int(0);
        let upper = self.compare(Predicate::Ne, half, zero);
        Ok(self.select(upper, carried, mine))
    }

    /// The sum `operation`, a wave's sum or its prefix, makes of the dword
    /// `x`, a 32-bit float's bits for a float sum.
    fn wave_summed(
        &mut self,
        operation: Operation,
        reduction: Reduction,
        x: dxil::Value,
    ) -> dxil::Value {
        let byte = self.out.types.byte;
        let (ty, value, sign) = if reduction.float() {
            (self.out.types.float, self.float_of(x), 0)
        } else {
            (self.out.types.int, x, 1)
        };
        let function = self
            .out
            .module
            .operation(operation, ty, ty, &[ty, byte, byte]);
        let kind = self.out.module.i8(0);
        let sign = self.out.module.i8(sign);
        let made =
            self.out
                .module
                .call_operation(self.current, function, operation, &[value, kind, sign]);
        if reduction.float() {
            self.bits_of(made)
        } else {
            made
        }
    }

    /// The host wave's `reduction` of the dword `x` over its active lanes,
    /// of 32-bit floats' bits for a float reduction.
    fn wave_reduced(&mut self, reduction: Reduction, x: dxil::Value) -> dxil::Value {
        let int = self.out.types.int;
        let byte = self.out.types.byte;
        let (operation, kinds): (Operation, &[u8]) = match reduction {
            Reduction::And => (Operation::WaveActiveBit, &[0]),
            Reduction::Or => (Operation::WaveActiveBit, &[1]),
            Reduction::Xor => (Operation::WaveActiveBit, &[2]),
            Reduction::Add | Reduction::AddHalf => (Operation::WaveActiveOp, &[0, 1]),
            Reduction::MinU => (Operation::WaveActiveOp, &[2, 1]),
            Reduction::MaxU => (Operation::WaveActiveOp, &[3, 1]),
            Reduction::MinI | Reduction::MinFloat => (Operation::WaveActiveOp, &[2, 0]),
            Reduction::MaxI | Reduction::MaxFloat => (Operation::WaveActiveOp, &[3, 0]),
            Reduction::AddFloat => (Operation::WaveActiveOp, &[0, 0]),
        };
        let (ty, value) = if reduction.float() {
            (self.out.types.float, self.float_of(x))
        } else {
            (int, x)
        };
        let mut parameters = vec![ty];
        parameters.extend(kinds.iter().map(|_| byte));
        let function = self.out.module.operation(operation, ty, ty, &parameters);
        let mut arguments = vec![value];
        arguments.extend(kinds.iter().map(|&kind| self.out.module.i8(kind)));
        let made = self
            .out
            .module
            .call_operation(self.current, function, operation, &arguments);
        if reduction.float() {
            self.bits_of(made)
        } else {
            made
        }
    }
}

#[cfg(test)]
mod tests;
