//! The vector ALU's 16-bit and packed operations. A 16-bit source is the
//! low half of its dword, or the high half `op_sel` or an SDWA word selection
//! picks, a float inline constant being a half there. A float half is
//! widened exactly and computed in floats, its absolute value taken and
//! negated first as the modifiers say; the result is scaled and clamped,
//! then rounded once to a half by the host's conversion, or to nearest even
//! where the switch says so. A product of halves is exact in floats, and a
//! float holds twice a half's bits and two more, so a sum or difference
//! rounded to a float first still rounds to nearest even as it would at
//! once. A 16-bit result goes to the destination's
//! low half, or to the high half `op_sel`'s destination bit or an SDWA word
//! selection picks, the other half kept unless SDWA clears it. A packed
//! operation makes both halves of its result, each source's half picked by
//! `op_sel` for the low one and by `op_sel_hi` for the high one, float halves
//! rounded by the host's conversion.

use super::attempt::Attempt;
use super::float::ONE;
use super::operand::UNREAD;
use super::scalar::{Made, field};
use super::vector::{INTEGER_MODIFIERS, INTEGER_RESULT, KEEP_FILL, Produced, as_integer};
use crate::dxil::op::Operation;
use crate::dxil::{self, Binary, Cast, Predicate};
use crate::front::ir::Op;
use crate::isa::effects::Register;
use crate::isa::fields::{Field, Modifiers};

/// Why an SDWA selection of a byte of a 16-bit operand is refused.
const BYTE_OPERAND: &str = "a byte of a 16-bit operand";

/// Why an SDWA destination of a byte of a 16-bit result is refused.
const BYTE_RESULT: &str = "a byte of a 16-bit result";

/// The SDWA selection of a dword's low word.
const LOW_WORD: u8 = 4;

/// The SDWA selection of a dword's high word.
const HIGH_WORD: u8 = 5;

/// The SDWA selection of the whole dword.
const DWORD: u8 = 6;

/// The `op_sel` bit that puts a 16-bit result in the destination's high half.
pub(super) const HIGH_RESULT: u8 = 1 << 3;

/// A dword's low half.
pub(super) const LOW: u32 = 0xFFFF;

/// A dword's high half.
const HIGH: u32 = 0xFFFF_0000;

/// The bit of a half's sign.
const HALF_SIGN: u32 = 0x8000;

/// The bits of a half but its sign.
const HALF_MAGNITUDE: u32 = 0x7FFF;

/// The bits of a half's mantissa.
const HALF_MANTISSA: u32 = 0x3FF;

/// The bit a normal half's mantissa stands below.
const HALF_IMPLICIT: u32 = 0x400;

/// The bits of a half's 1.0.
const HALF_ONE: u32 = 0x3C00;

/// The bits of a half's infinity.
const HALF_INFINITY: u32 = 0x7C00;

/// The bits of -32768.0.
const SHORT_LEAST: u32 = 0xC700_0000;

/// The bits of 32767.0.
const SHORT_MOST: u32 = 0x46FF_FE00;

/// The bits of 65535.0.
const UNSIGNED_SHORT_MOST: u32 = 0x477F_FF00;

/// A 16-bit or packed operation the table takes, by what it does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Narrow {
    /// A float operation of halves, its result a half.
    Float(Halves),
    /// A 16-bit integer as a half, signed or not.
    FromShort {
        /// Whether the integer is signed.
        signed: bool,
    },
    /// A half widened to a float: `v_cvt_f32_f16`.
    Widen,
    /// A float rounded to a half: `v_cvt_f16_f32`.
    Round,
    /// A half as a 16-bit integer, signed or not, saturating, a NaN as 0.
    Whole {
        /// Whether the integer is signed.
        signed: bool,
    },
    /// A half scaled to a normalized 16-bit integer, signed or not.
    Normalized {
        /// Whether the integer is signed.
        signed: bool,
    },
    /// A 16-bit integer operation.
    Integer(Short),
    /// A packed operation on both halves.
    Packed(Each),
    /// A multiply-add of floats and halves, its result a float, or a half
    /// in the low or the high half: `v_fma_mix_f32`, `v_fma_mixlo_f16` and
    /// `v_fma_mixhi_f16`.
    Mix(Option<bool>),
    /// Two halves packed: `v_pack_b32_f16`.
    Pack,
}

/// A float operation of halves, computed on them widened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Halves {
    /// `a op b`, or `b op a` when reversed.
    Arithmetic(Binary, bool),
    /// The maximum or minimum of two, or of three.
    Extreme {
        /// Whether it is the maximum.
        max: bool,
        /// Whether it takes three operands.
        three: bool,
    },
    /// The median of three.
    Median,
    /// `a × b + c` by the host's multiply-add.
    MultiplyAdd {
        /// Whether `c` is the destination's half.
        accumulates: bool,
    },
    /// 1 / a.
    Reciprocal,
    /// The DXIL operation of one float.
    Unary(Operation),
    /// The fraction, below 1 as a half.
    Fraction,
    /// The sine or cosine of an angle in turns.
    Turns {
        /// Whether it is the cosine.
        cosine: bool,
    },
}

/// A 16-bit integer operation, on operands in a dword's low half.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Short {
    /// `a op b`.
    Arithmetic(Binary),
    /// `b` shifted by `a`'s low four bits, extended by its sign for an
    /// arithmetic shift right.
    Shift(Binary),
    /// The larger or smaller, signed or not.
    Extreme {
        /// Whether it is the larger.
        max: bool,
        /// Whether the operands are signed.
        signed: bool,
    },
    /// `a × b + c`.
    MultiplyAdd,
}

/// What a packed operation does with each half of its operands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Each {
    /// A float operation of halves.
    Float(Halves),
    /// A 16-bit integer operation.
    Integer(Short),
}

impl Narrow {
    /// What `name` is, if the table takes it.
    fn of(name: &str) -> Option<Self> {
        if let Some(packed) = name.strip_prefix("v_pk_") {
            return Each::of(packed).map(Self::Packed);
        }
        if let Some(halves) = Halves::of(name) {
            return Some(Self::Float(halves));
        }
        if let Some(short) = Short::of(name) {
            return Some(Self::Integer(short));
        }
        Some(match name {
            "v_cvt_f16_u16" | "v_cvt_f16_i16" => Self::FromShort {
                signed: name == "v_cvt_f16_i16",
            },
            "v_cvt_f32_f16" => Self::Widen,
            "v_cvt_f16_f32" => Self::Round,
            "v_cvt_u16_f16" | "v_cvt_i16_f16" => Self::Whole {
                signed: name == "v_cvt_i16_f16",
            },
            "v_cvt_norm_u16_f16" | "v_cvt_norm_i16_f16" => Self::Normalized {
                signed: name == "v_cvt_norm_i16_f16",
            },
            "v_fma_mix_f32" => Self::Mix(None),
            "v_fma_mixlo_f16" => Self::Mix(Some(false)),
            "v_fma_mixhi_f16" => Self::Mix(Some(true)),
            "v_pack_b32_f16" => Self::Pack,
            _ => return None,
        })
    }
}

impl Halves {
    /// What the 16-bit float operation `name` is, if it is one.
    fn of(name: &str) -> Option<Self> {
        Some(match name {
            "v_add_f16" => Self::Arithmetic(Binary::FAdd, false),
            "v_sub_f16" => Self::Arithmetic(Binary::FSub, false),
            "v_subrev_f16" => Self::Arithmetic(Binary::FSub, true),
            "v_mul_f16" => Self::Arithmetic(Binary::FMul, false),
            "v_max_f16" | "v_min_f16" | "v_max3_f16" | "v_min3_f16" => Self::Extreme {
                max: name.starts_with("v_max"),
                three: name.ends_with("3_f16"),
            },
            "v_med3_f16" => Self::Median,
            "v_fma_f16" => Self::MultiplyAdd { accumulates: false },
            "v_fmac_f16" => Self::MultiplyAdd { accumulates: true },
            "v_rcp_f16" => Self::Reciprocal,
            "v_sqrt_f16" => Self::Unary(Operation::Sqrt),
            "v_rsq_f16" => Self::Unary(Operation::Rsqrt),
            "v_log_f16" => Self::Unary(Operation::Log),
            "v_exp_f16" => Self::Unary(Operation::Exp),
            "v_trunc_f16" => Self::Unary(Operation::RoundZ),
            "v_floor_f16" => Self::Unary(Operation::RoundNi),
            "v_ceil_f16" => Self::Unary(Operation::RoundPi),
            "v_rndne_f16" => Self::Unary(Operation::RoundNe),
            "v_fract_f16" => Self::Fraction,
            "v_sin_f16" | "v_cos_f16" => Self::Turns {
                cosine: name == "v_cos_f16",
            },
            _ => return None,
        })
    }

    /// How many of the instruction's sources the operation reads.
    const fn sources(self) -> usize {
        match self {
            Self::Arithmetic(..)
            | Self::Extreme { three: false, .. }
            | Self::MultiplyAdd { accumulates: true } => 2,
            Self::Extreme { three: true, .. }
            | Self::Median
            | Self::MultiplyAdd { accumulates: false } => 3,
            Self::Reciprocal | Self::Unary(_) | Self::Fraction | Self::Turns { .. } => 1,
        }
    }
}

impl Short {
    /// What the 16-bit integer operation `name` is, if it is one.
    fn of(name: &str) -> Option<Self> {
        Some(match name {
            "v_add_nc_u16" => Self::Arithmetic(Binary::Add),
            "v_sub_nc_u16" => Self::Arithmetic(Binary::Sub),
            "v_mul_lo_u16" => Self::Arithmetic(Binary::Mul),
            _ => return Self::shared(name.strip_prefix("v_")?),
        })
    }

    /// What the integer operation `name`, without its prefix, is where the
    /// 16-bit and the packed tables share it.
    fn shared(name: &str) -> Option<Self> {
        Some(match name {
            "lshlrev_b16" => Self::Shift(Binary::Shl),
            "lshrrev_b16" => Self::Shift(Binary::LShr),
            "ashrrev_i16" => Self::Shift(Binary::AShr),
            "max_u16" | "min_u16" | "max_i16" | "min_i16" => Self::Extreme {
                max: name.starts_with("max"),
                signed: name.ends_with("_i16"),
            },
            _ => return None,
        })
    }
}

impl Each {
    /// What the packed operation `name`, without `v_pk_`, is, if the table
    /// takes it.
    fn of(name: &str) -> Option<Self> {
        Some(match name {
            "fma_f16" => Self::Float(Halves::MultiplyAdd { accumulates: false }),
            "fmac_f16" => Self::Float(Halves::MultiplyAdd { accumulates: true }),
            "add_f16" => Self::Float(Halves::Arithmetic(Binary::FAdd, false)),
            "mul_f16" => Self::Float(Halves::Arithmetic(Binary::FMul, false)),
            "max_f16" | "min_f16" => Self::Float(Halves::Extreme {
                max: name == "max_f16",
                three: false,
            }),
            "add_u16" | "add_i16" => Self::Integer(Short::Arithmetic(Binary::Add)),
            "sub_u16" | "sub_i16" => Self::Integer(Short::Arithmetic(Binary::Sub)),
            "mul_lo_u16" => Self::Integer(Short::Arithmetic(Binary::Mul)),
            "mad_u16" | "mad_i16" => Self::Integer(Short::MultiplyAdd),
            _ => return Short::shared(name).map(Self::Integer),
        })
    }

    /// How many operands each half reads.
    const fn operands(self) -> usize {
        match self {
            Self::Float(Halves::MultiplyAdd { .. }) | Self::Integer(Short::MultiplyAdd) => 3,
            _ => 2,
        }
    }
}

impl Attempt<'_> {
    /// Lowers `op` if the 16-bit and packed table takes it: what it gives
    /// each lane, written under the guard.
    ///
    /// # Errors
    ///
    /// Returns why a source, the destination's old value or the guard is
    /// missing, and refuses modifiers the operation cannot take, a byte
    /// selection and a destination other than a VGPR.
    pub(super) fn narrow(&mut self, op: &Op, name: &str) -> Option<Result<(), &'static str>> {
        let narrow = Narrow::of(name)?;
        Some(self.narrow_taken(op, narrow))
    }

    /// Lowers `op`, the operation `narrow`.
    ///
    /// # Errors
    ///
    /// As [`Attempt::narrow`].
    fn narrow_taken(&mut self, op: &Op, narrow: Narrow) -> Result<(), &'static str> {
        let modifiers = op.fields.modifiers;
        match narrow {
            Narrow::Float(halves) => {
                let operands = self.half_operands(op, halves)?;
                let made = self.halves_made(halves, operands);
                let half = self.half_result(op, made);
                self.write_half(op, half)
            }
            Narrow::FromShort { signed } => {
                as_integer(modifiers, 0)?;
                let short = self.half_source(op, 0)?;
                let whole = if signed {
                    self.short_signed(short)
                } else {
                    short
                };
                let cast = if signed { Cast::SiToFp } else { Cast::UiToFp };
                let float = self.out.types.float;
                let made = self.out.module.cast(self.current, cast, whole, float);
                let half = self.half_result(op, made);
                self.write_half(op, half)
            }
            Narrow::Widen => {
                let wide = self.half_float_source(op, 0)?;
                let bits = self.finished(op, wide);
                let guard = self.guard()?;
                self.produce(op, Produced::one(bits), guard)
            }
            Narrow::Round => {
                let float = self.float_source(op, 0)?;
                let half = self.half_result(op, float);
                self.write_half(op, half)
            }
            Narrow::Whole { signed } => {
                whole_result(modifiers)?;
                let wide = self.half_float_source(op, 0)?;
                let whole = self.whole(wide, signed);
                self.write_half(op, whole)
            }
            Narrow::Normalized { signed } => {
                whole_result(modifiers)?;
                let half = self.half_source(op, 0)?;
                let signs = self.half_signs(op, half, 0);
                let made = self.normalized(signs, signed);
                self.write_half(op, made)
            }
            Narrow::Integer(short) => {
                plain_integers(modifiers)?;
                let a = self.half_source(op, 0)?;
                let b = self.half_source(op, 1)?;
                let made = self.short_made(short, [a, b, a]);
                self.write_half(op, made)
            }
            Narrow::Packed(each) => self.packed(op, each),
            Narrow::Mix(place) => self.mix(op, place),
            Narrow::Pack => self.pack(op),
        }
    }

    /// Source `index` of `op` as a 16-bit operand in a dword's low half, 0
    /// above: the low half, or the high half `op_sel` or an SDWA word
    /// selection picks; a float inline constant is a half.
    ///
    /// # Errors
    ///
    /// Refuses an SDWA selection of a byte, and returns why the source is
    /// missing.
    pub(super) fn half_source(&mut self, op: &Op, index: usize) -> Made {
        let modifiers = op.fields.modifiers;
        let mut high = modifiers.opsel & (1 << index) != 0;
        if let Some(sdwa) = modifiers.sdwa {
            let select = match index {
                0 => sdwa.src0_sel,
                1 => sdwa.src1_sel,
                _ => DWORD,
            };
            match select {
                HIGH_WORD => high = true,
                LOW_WORD | DWORD => {}
                _ => return Err(BYTE_OPERAND),
            }
        }
        let dword = self.half_dword(op, field(op, index)?)?;
        Ok(self.half_of(dword, high))
    }

    /// Source `index` of `op` as a half widened to a float: its absolute
    /// value, then negated, as the modifiers say.
    ///
    /// # Errors
    ///
    /// As [`Attempt::half_source`].
    pub(super) fn half_float_source(&mut self, op: &Op, index: usize) -> Made {
        let half = self.half_source(op, index)?;
        let wide = self.widened(half);
        Ok(self.signed(wide, op.fields.modifiers, index))
    }

    /// The operands a 16-bit float `op` gives the operation `halves`,
    /// widened; the first again in place of those it does not take.
    ///
    /// # Errors
    ///
    /// As [`Attempt::half_source`], and returns why the destination's old
    /// value is missing for an accumulator.
    fn half_operands(&mut self, op: &Op, halves: Halves) -> Result<[dxil::Value; 3], &'static str> {
        let count = halves.sources();
        let a = self.half_float_source(op, 0)?;
        let b = if count > 1 {
            self.half_float_source(op, 1)?
        } else {
            a
        };
        let c = match halves {
            Halves::MultiplyAdd { accumulates: true } => self.half_accumulator(op)?,
            _ if count > 2 => self.half_float_source(op, 2)?,
            _ => a,
        };
        Ok([a, b, c])
    }

    /// What a 16-bit `op` accumulates into: its destination's low half, or
    /// the high one `op_sel`'s destination bit picks, widened.
    ///
    /// # Errors
    ///
    /// Returns why the destination's old value is missing.
    fn half_accumulator(&mut self, op: &Op) -> Made {
        let destination = op.fields.destination.ok_or(UNREAD)?;
        let dword = self.dword(op, destination, 0)?;
        let high = op.fields.modifiers.opsel & HIGH_RESULT != 0;
        let half = self.half_of(dword, high);
        Ok(self.widened(half))
    }

    /// The low half of `dword`, or its high half when `high`, in a dword's
    /// low half.
    fn half_of(&mut self, dword: dxil::Value, high: bool) -> dxil::Value {
        let moved = if high {
            let sixteen = self.int(16);
            self.binary(Binary::LShr, dword, sixteen)
        } else {
            dword
        };
        self.masked(moved, LOW)
    }

    /// What the float operation `halves` gives for the widened operands
    /// `[a, b, c]`, those it does not take unread.
    fn halves_made(&mut self, halves: Halves, [a, b, c]: [dxil::Value; 3]) -> dxil::Value {
        match halves {
            Halves::Arithmetic(operation, reversed) => {
                if reversed {
                    self.binary(operation, b, a)
                } else {
                    self.binary(operation, a, b)
                }
            }
            Halves::Extreme { max, three } => {
                let two = self.extreme(max, a, b);
                if three {
                    self.extreme(max, two, c)
                } else {
                    two
                }
            }
            Halves::Median => self.median(a, b, c),
            Halves::MultiplyAdd { .. } => self.mad(a, b, c),
            Halves::Reciprocal => {
                let one = self.float_constant(ONE);
                self.binary(Binary::FDiv, one, a)
            }
            Halves::Unary(operation) => self.float_unary(operation, a),
            Halves::Fraction => self.half_fraction(a),
            Halves::Turns { cosine } => self.turns(a, cosine),
        }
    }

    /// The float `made`, scaled by `op`'s output modifier and clamped where
    /// it says, rounded to a half in a dword's low half: by the host's
    /// conversion, or to nearest even where the switch says so.
    pub(super) fn half_result(&mut self, op: &Op, made: dxil::Value) -> dxil::Value {
        let modified = self.modified(op, made);
        self.rounded_half(modified)
    }

    /// The float `x` rounded to a half in a dword's low half: by the
    /// host's conversion, or to nearest even where the switch says so.
    pub(super) fn rounded_half(&mut self, x: dxil::Value) -> dxil::Value {
        if self.switches.f16_nearest {
            self.nearest_half(x)
        } else {
            self.narrowed(x)
        }
    }

    /// Writes the half in the low half of `made` to `op`'s destination
    /// under the guard: to its low half, or to its high half where `op_sel`'s
    /// destination bit or an SDWA word selection says; the other half
    /// kept, or 0 where SDWA's fill is not to keep it.
    ///
    /// # Errors
    ///
    /// Refuses an SDWA destination of a byte and a destination other than
    /// a VGPR, and returns why the guard is missing.
    fn write_half(&mut self, op: &Op, made: dxil::Value) -> Result<(), &'static str> {
        let modifiers = op.fields.modifiers;
        let mut high = modifiers.opsel & HIGH_RESULT != 0;
        let mut keep = true;
        if let Some(sdwa) = modifiers.sdwa {
            match (sdwa.dst_sel, sdwa.dst_unused) {
                (LOW_WORD, KEEP_FILL) => {}
                (HIGH_WORD, KEEP_FILL) => high = true,
                (LOW_WORD | DWORD, _) => keep = false,
                (HIGH_WORD, _) => (high, keep) = (true, false),
                _ => return Err(BYTE_RESULT),
            }
        }
        self.half_written(op, made, high, keep)
    }

    /// Writes the half in the low half of `made` to the high half of `op`'s
    /// destination when `high`, else to its low half, under the guard; the
    /// other half kept when `keep`, else 0.
    ///
    /// # Errors
    ///
    /// Refuses a destination other than a VGPR, by the instruction's name,
    /// and returns why the guard is missing.
    fn half_written(
        &mut self,
        op: &Op,
        made: dxil::Value,
        high: bool,
        keep: bool,
    ) -> Result<(), &'static str> {
        let Some(Field::Vector { register, .. }) = op.fields.destination else {
            return Err(op.machine.name());
        };
        let register = Register::vector(u16::from(register));
        let old = if keep {
            self.kept(op, register)
        } else {
            self.int(0)
        };
        let placed = self.half_placed(old, made, high);
        let guard = self.guard()?;
        self.write_vgpr(op, register, placed, guard);
        Ok(())
    }

    /// The dword `old` with its high half where `high`, else its low half,
    /// replaced by the half in the low half of `made`.
    pub(super) fn half_placed(
        &mut self,
        old: dxil::Value,
        made: dxil::Value,
        high: bool,
    ) -> dxil::Value {
        let half = self.masked(made, LOW);
        if high {
            let rest = self.masked(old, LOW);
            let sixteen = self.int(16);
            let raised = self.binary(Binary::Shl, half, sixteen);
            self.binary(Binary::Or, rest, raised)
        } else {
            let rest = self.masked(old, HIGH);
            self.binary(Binary::Or, rest, half)
        }
    }

    /// The widened half `x` as a 16-bit integer, signed or not: clamped to
    /// the integer's range by the host's maximum and minimum, converted
    /// toward zero, and 0 for a NaN.
    fn whole(&mut self, x: dxil::Value, signed: bool) -> dxil::Value {
        let (least, most) = if signed {
            (SHORT_LEAST, SHORT_MOST)
        } else {
            (0, UNSIGNED_SHORT_MOST)
        };
        let [least, most] = [least, most].map(|bits| self.float_constant(bits));
        let raised = self.float_binary(Operation::FMax, x, least);
        let capped = self.float_binary(Operation::FMin, raised, most);
        let int = self.out.types.int;
        let whole = self
            .out
            .module
            .cast(self.current, Cast::FpToSi, capped, int);
        let nan = self.compare(Predicate::Uno, x, x);
        let zero = self.int(0);
        self.select(nan, zero, whole)
    }

    /// The half `half`, its absolute value and then its negation taken on
    /// its bits as source `index`'s modifiers in `op` say.
    pub(super) fn half_signs(&mut self, op: &Op, half: dxil::Value, index: usize) -> dxil::Value {
        let modifiers = op.fields.modifiers;
        let bit = 1 << index;
        let size = if modifiers.abs & bit == 0 {
            half
        } else {
            self.masked(half, HALF_MAGNITUDE)
        };
        if modifiers.neg & bit == 0 {
            size
        } else {
            let sign = self.int(HALF_SIGN);
            self.binary(Binary::Xor, size, sign)
        }
    }

    /// The half `half` scaled to a normalized 16-bit integer, signed or
    /// not, in integers, as the product of its significand and the scale
    /// would round as a float before the rounding to an integer: the
    /// product shifted down by the half's exponent, rounded to nearest
    /// even; the scale from 1.0 up, 0 for a NaN; negated where the half is
    /// negative, or 0 for an unsigned integer.
    fn normalized(&mut self, half: dxil::Value, signed: bool) -> dxil::Value {
        let zero = self.int(0);
        let one = self.int(1);
        let magnitude = self.masked(half, HALF_MAGNITUDE);
        let sign = self.masked(half, HALF_SIGN);
        let negative = self.compare(Predicate::Ne, sign, zero);
        let ten = self.int(10);
        let exponent = self.binary(Binary::LShr, magnitude, ten);
        let mantissa = self.masked(magnitude, HALF_MANTISSA);
        let implicit = self.int(HALF_IMPLICIT);
        let normal = self.binary(Binary::Or, mantissa, implicit);
        let subnormal = self.compare(Predicate::Eq, exponent, zero);
        let significand = self.select(subnormal, mantissa, normal);
        let top = self.int(25);
        let normal_shift = self.binary(Binary::Sub, top, exponent);
        let least = self.int(24);
        let shift = self.select(subnormal, least, normal_shift);
        let scale = self.int(if signed { 0x7FFF } else { 0xFFFF });
        let product = self.binary(Binary::Mul, significand, scale);
        let quotient = self.binary(Binary::LShr, product, shift);
        let unit = self.binary(Binary::Shl, one, shift);
        let below = self.binary(Binary::Sub, unit, one);
        let rest = self.binary(Binary::And, product, below);
        let midway = self.binary(Binary::LShr, unit, one);
        let above = self.compare(Predicate::UGt, rest, midway);
        let level = self.compare(Predicate::Eq, rest, midway);
        let parity = self.masked(quotient, 1);
        let odd = self.compare(Predicate::Ne, parity, zero);
        let tie = self.binary(Binary::And, level, odd);
        let up = self.binary(Binary::Or, above, tie);
        let step = self.widen(up);
        let rounded = self.binary(Binary::Add, quotient, step);
        let whole_one = self.int(HALF_ONE);
        let saturated = self.compare(Predicate::UGe, magnitude, whole_one);
        let capped = self.select(saturated, scale, rounded);
        let infinity = self.int(HALF_INFINITY);
        let nan = self.compare(Predicate::UGt, magnitude, infinity);
        let cleared = self.select(nan, zero, capped);
        let negated = if signed {
            self.binary(Binary::Sub, zero, cleared)
        } else {
            zero
        };
        self.select(negative, negated, cleared)
    }

    /// The 16-bit integer in a dword's low half `x`, extended by its sign.
    pub(super) fn short_signed(&mut self, x: dxil::Value) -> dxil::Value {
        let sixteen = self.int(16);
        let top = self.binary(Binary::Shl, x, sixteen);
        self.binary(Binary::AShr, top, sixteen)
    }

    /// What the 16-bit integer operation `short` gives in a dword's low
    /// half for the operands `[a, b, c]` in the low halves of theirs, those
    /// it does not take unread.
    fn short_made(&mut self, short: Short, [a, b, c]: [dxil::Value; 3]) -> dxil::Value {
        match short {
            Short::Arithmetic(operation) => self.binary(operation, a, b),
            Short::Shift(shift) => {
                let amount = self.masked(a, 15);
                let value = if shift == Binary::AShr {
                    self.short_signed(b)
                } else {
                    b
                };
                self.binary(shift, value, amount)
            }
            Short::Extreme { max, signed } => {
                let [first, second] = if signed {
                    [a, b].map(|x| self.short_signed(x))
                } else {
                    [a, b]
                };
                let predicate = match (max, signed) {
                    (true, true) => Predicate::SGt,
                    (true, false) => Predicate::UGt,
                    (false, true) => Predicate::SLt,
                    (false, false) => Predicate::ULt,
                };
                let chosen = self.compare(predicate, first, second);
                self.select(chosen, first, second)
            }
            Short::MultiplyAdd => {
                let product = self.binary(Binary::Mul, a, b);
                self.binary(Binary::Add, product, c)
            }
        }
    }

    /// A packed `op`: each half of the result made by `each` from the
    /// halves of the operands, written under the guard.
    ///
    /// # Errors
    ///
    /// Refuses clamp and negations on an integer operation and a constant
    /// operand of `v_pk_fmac_f16`, and returns why an operand or the guard
    /// is missing.
    fn packed(&mut self, op: &Op, each: Each) -> Result<(), &'static str> {
        let modifiers = op.fields.modifiers;
        if let Each::Integer(_) = each {
            if modifiers.clamp {
                return Err(INTEGER_RESULT);
            }
            if modifiers.neg | modifiers.neg_hi != 0 {
                return Err(INTEGER_MODIFIERS);
            }
        }
        let low = self.packed_half(op, each, false)?;
        let high = self.packed_half(op, each, true)?;
        let bottom = self.masked(low, LOW);
        let sixteen = self.int(16);
        let raised = self.binary(Binary::Shl, high, sixteen);
        let joined = self.binary(Binary::Or, bottom, raised);
        let guard = self.guard()?;
        self.produce(op, Produced::one(joined), guard)
    }

    /// The low half of a packed `op`'s result, or its high half when
    /// `high`, in a dword's low half: a float half clamped where `op` says
    /// and rounded by the host's conversion.
    ///
    /// # Errors
    ///
    /// As [`Attempt::packed`].
    fn packed_half(&mut self, op: &Op, each: Each, high: bool) -> Made {
        let three = each.operands() > 2;
        match each {
            Each::Float(halves) => {
                let a = self.packed_float(op, halves, 0, high)?;
                let b = self.packed_float(op, halves, 1, high)?;
                let c = if three {
                    self.packed_float(op, halves, 2, high)?
                } else {
                    a
                };
                let made = self.halves_made(halves, [a, b, c]);
                let clamped = if op.fields.modifiers.clamp {
                    self.float_unary(Operation::Saturate, made)
                } else {
                    made
                };
                Ok(self.narrowed(clamped))
            }
            Each::Integer(short) => {
                let a = self.packed_source(op, 0, high, false)?;
                let b = self.packed_source(op, 1, high, false)?;
                let c = if three {
                    self.packed_source(op, 2, high, false)?
                } else {
                    a
                };
                Ok(self.short_made(short, [a, b, c]))
            }
        }
    }

    /// Operand `index` of a packed float `op` for its `high` result,
    /// widened and negated where neg, or `neg_hi` for the high result, says:
    /// for `v_pk_fmac_f16` the half of source `index`, or of the
    /// destination for the third, that the result's half is.
    ///
    /// # Errors
    ///
    /// As [`Attempt::packed`].
    fn packed_float(&mut self, op: &Op, halves: Halves, index: usize, high: bool) -> Made {
        let half = if halves == (Halves::MultiplyAdd { accumulates: true }) {
            self.accumulated_half(op, index, high)?
        } else {
            self.packed_source(op, index, high, true)?
        };
        let wide = self.widened(half);
        let modifiers = op.fields.modifiers;
        let negations = if high {
            modifiers.neg_hi
        } else {
            modifiers.neg
        };
        Ok(if negations & (1 << index) == 0 {
            wide
        } else {
            self.negative(wide)
        })
    }

    /// Source `index` of a packed `op` as the half for its `high` result,
    /// in a dword's low half: the half `op_sel` picks for the low result and
    /// `op_sel_hi` for the high one. A float inline constant is a half to a
    /// float operation, and its float's bits to an integer one.
    ///
    /// # Errors
    ///
    /// Returns why the source is missing.
    fn packed_source(&mut self, op: &Op, index: usize, high: bool, float: bool) -> Made {
        let modifiers = op.fields.modifiers;
        let picks = if high {
            modifiers.opsel_hi
        } else {
            modifiers.opsel
        };
        let source = field(op, index)?;
        let dword = if float {
            self.half_dword(op, source)?
        } else {
            self.dword(op, source, 0)?
        };
        Ok(self.half_of(dword, picks & (1 << index) != 0))
    }

    /// Operand `index` of `v_pk_fmac_f16` as the half for its `high`
    /// result: the same half of source 0, source 1 or, for the third, the
    /// destination.
    ///
    /// # Errors
    ///
    /// Refuses a constant operand, by the instruction's name, and returns
    /// why the operand is missing.
    fn accumulated_half(&mut self, op: &Op, index: usize, high: bool) -> Made {
        let operand = if index == 2 {
            op.fields.destination.ok_or(UNREAD)?
        } else {
            field(op, index)?
        };
        if matches!(operand, Field::Inline(_) | Field::Literal(_)) {
            return Err(op.machine.name());
        }
        let dword = self.dword(op, operand, 0)?;
        Ok(self.half_of(dword, high))
    }

    /// `v_fma_mix_f32`, `v_fma_mixlo_f16` and `v_fma_mixhi_f16`: the host's
    /// multiply-add of three sources, each a float or, where `op_sel_hi`
    /// says, the half `op_sel` picks widened, then its absolute value where
    /// `neg_hi` says and negated where neg says. The result is a float, or,
    /// clamped where `op` says and rounded by the host's conversion, the
    /// half `place` names, the other half kept; written under the guard.
    ///
    /// # Errors
    ///
    /// Returns why a source, the destination's old value or the guard is
    /// missing, and refuses a destination other than a VGPR.
    fn mix(&mut self, op: &Op, place: Option<bool>) -> Result<(), &'static str> {
        let a = self.mixed(op, 0)?;
        let b = self.mixed(op, 1)?;
        let c = self.mixed(op, 2)?;
        let made = self.mad(a, b, c);
        let Some(high) = place else {
            let bits = self.finished(op, made);
            let guard = self.guard()?;
            return self.produce(op, Produced::one(bits), guard);
        };
        let clamped = if op.fields.modifiers.clamp {
            self.float_unary(Operation::Saturate, made)
        } else {
            made
        };
        let half = self.narrowed(clamped);
        self.half_written(op, half, high, true)
    }

    /// Source `index` of a mixed multiply-add `op` as a float, as
    /// [`Attempt::mix`] reads it.
    ///
    /// # Errors
    ///
    /// Returns why the source is missing.
    fn mixed(&mut self, op: &Op, index: usize) -> Made {
        let modifiers = op.fields.modifiers;
        let bit = 1 << index;
        let source = field(op, index)?;
        let float = if modifiers.opsel_hi & bit == 0 {
            let dword = self.dword(op, source, 0)?;
            self.float_of(dword)
        } else {
            let dword = self.half_dword(op, source)?;
            let half = self.half_of(dword, modifiers.opsel & bit != 0);
            self.widened(half)
        };
        let size = if modifiers.neg_hi & bit == 0 {
            float
        } else {
            self.float_unary(Operation::FAbs, float)
        };
        Ok(if modifiers.neg & bit == 0 {
            size
        } else {
            self.negative(size)
        })
    }

    /// `v_pack_b32_f16`: the halves `op_sel` picks of sources 0 and 1, a
    /// float inline constant a half, each with its absolute value and then
    /// its negation taken on its bits, packed low and high; written under
    /// the guard.
    ///
    /// # Errors
    ///
    /// Refuses clamp and an output modifier, and returns why a source or
    /// the guard is missing.
    fn pack(&mut self, op: &Op) -> Result<(), &'static str> {
        let modifiers = op.fields.modifiers;
        if modifiers.clamp || modifiers.omod != 0 {
            return Err(INTEGER_RESULT);
        }
        let low = self.packed_operand(op, 0)?;
        let high = self.packed_operand(op, 1)?;
        let sixteen = self.int(16);
        let raised = self.binary(Binary::Shl, high, sixteen);
        let joined = self.binary(Binary::Or, low, raised);
        let guard = self.guard()?;
        self.produce(op, Produced::one(joined), guard)
    }

    /// Source `index` of `v_pack_b32_f16` as [`Attempt::pack`] reads it, in
    /// a dword's low half.
    ///
    /// # Errors
    ///
    /// Returns why the source is missing.
    fn packed_operand(&mut self, op: &Op, index: usize) -> Made {
        let dword = self.half_dword(op, field(op, index)?)?;
        let high = op.fields.modifiers.opsel & (1 << index) != 0;
        let half = self.half_of(dword, high);
        Ok(self.half_signs(op, half, index))
    }
}

/// Refuses clamp or an output modifier on a 16-bit integer result made
/// from a half.
fn whole_result(modifiers: Modifiers) -> Result<(), &'static str> {
    if modifiers.clamp || modifiers.omod != 0 {
        Err(INTEGER_RESULT)
    } else {
        Ok(())
    }
}

/// Refuses clamp or an output modifier on a 16-bit integer operation's
/// result, and an absolute value or a negation of its sources.
fn plain_integers(modifiers: Modifiers) -> Result<(), &'static str> {
    whole_result(modifiers)?;
    if modifiers.abs | modifiers.neg == 0 {
        Ok(())
    } else {
        Err(INTEGER_MODIFIERS)
    }
}
