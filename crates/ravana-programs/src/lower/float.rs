//! The vector ALU's float operations: what each gives a lane from sources
//! read as floats. A source is the dword, or the byte or word SDWA selects
//! of it, taken as a float's bits, then its absolute value, then negated,
//! as its modifiers say; a float result is scaled by the output modifier,
//! then clamped. Sums, products, multiply-adds, reciprocals, roots,
//! logarithms, powers, roundings, conversions and the cube face functions
//! are the host's operations, but for a double's conversion, worked out in
//! integers; those whose console results the host's do not give at once
//! are spelled out apart.

use super::attempt::Attempt;
use super::operand::UNREAD;
use super::scalar::{Made, field};
use super::vector::{INTEGER_RESULT, Produced};
use crate::dxil::op::Operation;
use crate::dxil::{self, Binary, Cast, Predicate};
use crate::front::ir::Op;
use crate::isa::fields::Modifiers;

/// The bits of -0.0.
pub(super) const NEGATIVE_ZERO: u32 = 0x8000_0000;

/// The bits of 0.5.
pub(super) const HALF: u32 = 0x3F00_0000;

/// The bits of 1.0.
pub(super) const ONE: u32 = 0x3F80_0000;

/// The bits of 2.0.
const TWO: u32 = 0x4000_0000;

/// The bits of 4.0.
const FOUR: u32 = 0x4080_0000;

/// The bits of 0.0625, a sixteenth.
const SIXTEENTH: u32 = 0x3D80_0000;

/// The bits of 255.0.
const BYTE_TOP: u32 = 0x437F_0000;

/// The bits of a float but its sign.
const MAGNITUDE: u32 = 0x7FFF_FFFF;

/// The bits of infinity, the least magnitude of a float that is no
/// number.
const INFINITY: u32 = 0x7F80_0000;

/// A float operation the table takes, by what it gives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// A float.
    Float(Float),
    /// A float scaled for a division, with the lane's bit of the carry
    /// mask: `v_div_scale_f32`.
    Scale,
    /// An integer made from floats.
    Integer(Integral),
}

/// A float operation that gives a float.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Float {
    /// Source 0.
    Move,
    /// Source 1 where the lane boolean of the mask in source 2 holds, else
    /// source 0.
    Select,
    /// `a op b`, or `b op a` when reversed.
    Arithmetic(Binary, bool),
    /// The legacy product of the first two sources.
    Legacy,
    /// The maximum or minimum of the first two sources, or of all three.
    Extreme {
        /// Whether it is the maximum.
        max: bool,
        /// Whether it takes three sources.
        three: bool,
    },
    /// The median of three.
    Median,
    /// `a × b + c`; the legacy forms of the legacy product.
    MultiplyAdd {
        /// Whether it rounds once, by the host's multiply-add, rather than
        /// after the product and after the sum.
        fused: bool,
        /// Whether the product is the legacy product, +0 where a factor is
        /// 0 whatever the other.
        legacy: bool,
        /// Whether `c` is the destination's old value.
        accumulates: bool,
    },
    /// 1 / a, moved to the reciprocal rounded to nearest where a rounding
    /// to a whole number reads it soon after.
    Reciprocal,
    /// The DXIL operation of one float.
    Unary(Operation),
    /// The fraction, below 1.
    Fraction,
    /// The sine or cosine of an angle in turns.
    Turns {
        /// Whether it is the cosine.
        cosine: bool,
    },
    /// An integer source as a float.
    FromInteger {
        /// Whether it is signed.
        signed: bool,
        /// The byte of it taken, when one is.
        byte: Option<u32>,
    },
    /// The low nibble of an integer source as signed sixteenths.
    Nibble,
    /// A 64-bit float source as the float nearest it.
    FromDouble,
    /// A cube face function of the direction in the three sources.
    Cube(Face),
    /// `v_div_fmas_f32`.
    DivideFused,
    /// `v_div_fixup_f32`.
    DivideFixup,
}

/// A float operation that gives an integer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Integral {
    /// Source 0 converted as Direct3D converts: saturating, NaN to 0.
    Convert {
        /// Whether to a signed integer.
        signed: bool,
    },
    /// Source 0 rounded down, after a half is added when `half_up`, then
    /// converted to a signed integer.
    Floored {
        /// Whether a half is added first.
        half_up: bool,
    },
    /// Sources 0 and 1 as halves rounded toward zero, packed low and high.
    TowardZero,
    /// Source 0 rounded to nearest even and clamped to a byte, written
    /// into the byte of source 2 that source 1 picks.
    Byte,
}

/// What a cube face function gives for a direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Face {
    /// The face's id, 0 to 5.
    Id,
    /// The coordinate across the face, not yet divided.
    Across,
    /// The coordinate down the face, not yet divided.
    Down,
    /// Twice the major axis.
    Major,
}

impl Kind {
    /// What `name` with `modifiers` is, if the float table takes it: a
    /// move or select only with float modifiers.
    fn of(name: &str, modifiers: Modifiers) -> Option<Self> {
        let signs = modifiers.abs != 0 || modifiers.neg != 0;
        let float = match name {
            "v_mov_b32" if signs || modifiers.clamp || modifiers.omod != 0 => Float::Move,
            "v_cndmask_b32" if signs => Float::Select,
            "v_add_f32" => Float::Arithmetic(Binary::FAdd, false),
            "v_sub_f32" => Float::Arithmetic(Binary::FSub, false),
            "v_subrev_f32" => Float::Arithmetic(Binary::FSub, true),
            "v_mul_f32" => Float::Arithmetic(Binary::FMul, false),
            "v_mul_legacy_f32" => Float::Legacy,
            "v_max_f32" | "v_min_f32" | "v_max3_f32" | "v_min3_f32" => Float::Extreme {
                max: name.starts_with("v_max"),
                three: name.ends_with("3_f32"),
            },
            "v_med3_f32" => Float::Median,
            "v_fma_f32" | "v_fmaak_f32" | "v_fmamk_f32" | "v_fmac_f32" | "v_mad_f32"
            | "v_madak_f32" | "v_madmk_f32" | "v_mac_f32" | "v_fma_legacy_f32"
            | "v_fmac_legacy_f32" => {
                let legacy = name.ends_with("_legacy_f32");
                Float::MultiplyAdd {
                    fused: name.starts_with("v_fma"),
                    legacy,
                    accumulates: name.starts_with("v_fmac") || name.starts_with("v_mac"),
                }
            }
            "v_rcp_f32" | "v_rcp_iflag_f32" => Float::Reciprocal,
            "v_rsq_f32" => Float::Unary(Operation::Rsqrt),
            "v_sqrt_f32" => Float::Unary(Operation::Sqrt),
            "v_log_f32" => Float::Unary(Operation::Log),
            "v_exp_f32" => Float::Unary(Operation::Exp),
            "v_trunc_f32" => Float::Unary(Operation::RoundZ),
            "v_floor_f32" => Float::Unary(Operation::RoundNi),
            "v_ceil_f32" => Float::Unary(Operation::RoundPi),
            "v_rndne_f32" => Float::Unary(Operation::RoundNe),
            "v_fract_f32" => Float::Fraction,
            "v_sin_f32" | "v_cos_f32" => Float::Turns {
                cosine: name == "v_cos_f32",
            },
            "v_cvt_f32_i32" | "v_cvt_f32_u32" => Float::FromInteger {
                signed: name == "v_cvt_f32_i32",
                byte: None,
            },
            "v_cvt_f32_ubyte0" | "v_cvt_f32_ubyte1" | "v_cvt_f32_ubyte2" | "v_cvt_f32_ubyte3" => {
                Float::FromInteger {
                    signed: false,
                    byte: name.bytes().last().map(|digit| u32::from(digit - b'0')),
                }
            }
            "v_cvt_off_f32_i4" => Float::Nibble,
            "v_cvt_f32_f64" => Float::FromDouble,
            "v_cubeid_f32" => Float::Cube(Face::Id),
            "v_cubesc_f32" => Float::Cube(Face::Across),
            "v_cubetc_f32" => Float::Cube(Face::Down),
            "v_cubema_f32" => Float::Cube(Face::Major),
            "v_div_fmas_f32" => Float::DivideFused,
            "v_div_fixup_f32" => Float::DivideFixup,
            "v_div_scale_f32" => return Some(Self::Scale),
            _ => return Integral::of(name).map(Self::Integer),
        };
        Some(Self::Float(float))
    }
}

impl Integral {
    /// What `name` is, if it makes an integer from floats.
    fn of(name: &str) -> Option<Self> {
        Some(match name {
            "v_cvt_i32_f32" => Self::Convert { signed: true },
            "v_cvt_u32_f32" => Self::Convert { signed: false },
            "v_cvt_flr_i32_f32" => Self::Floored { half_up: false },
            "v_cvt_rpi_i32_f32" => Self::Floored { half_up: true },
            "v_cvt_pkrtz_f16_f32" => Self::TowardZero,
            "v_cvt_pk_u8_f32" => Self::Byte,
            _ => return None,
        })
    }
}

impl Attempt<'_> {
    /// What the float operation `name` of `op` gives a lane, if the float
    /// table takes it: a float result's bits, scaled by the output
    /// modifier and clamped, or an integer.
    ///
    /// # Errors
    ///
    /// Returns why a source, the accumulator or a mask's lane boolean is
    /// missing, and refuses clamp or an output modifier on an integer
    /// result and modifiers an integer source cannot take.
    pub(super) fn float(&mut self, op: &Op, name: &str) -> Option<Result<Produced, &'static str>> {
        let kind = Kind::of(name, op.fields.modifiers)?;
        Some(self.taken(op, kind))
    }

    /// What the float operation `kind` of `op` gives a lane.
    ///
    /// # Errors
    ///
    /// As [`Attempt::float`].
    fn taken(&mut self, op: &Op, kind: Kind) -> Result<Produced, &'static str> {
        match kind {
            Kind::Float(float) => {
                let made = self.float_value(op, float)?;
                Ok(Produced::one(self.finished(op, made)))
            }
            Kind::Scale => {
                let (made, flag) = self.divide_scale(op)?;
                Ok(Produced::one(self.finished(op, made)).with(flag))
            }
            Kind::Integer(integral) => {
                let modifiers = op.fields.modifiers;
                if modifiers.clamp || modifiers.omod != 0 {
                    return Err(INTEGER_RESULT);
                }
                Ok(Produced::one(self.integral(op, integral)?))
            }
        }
    }

    /// The float result `made` of `op` scaled by its output modifier, then
    /// clamped to [0, 1] when it says so, as its bits.
    pub(super) fn finished(&mut self, op: &Op, made: dxil::Value) -> dxil::Value {
        let modified = self.modified(op, made);
        self.bits_of(modified)
    }

    /// The float result `made` of `op` scaled by its output modifier, then
    /// clamped to [0, 1] when it says so.
    pub(super) fn modified(&mut self, op: &Op, made: dxil::Value) -> dxil::Value {
        let modifiers = op.fields.modifiers;
        let factor = match modifiers.omod {
            1 => Some(TWO),
            2 => Some(FOUR),
            3 => Some(HALF),
            _ => None,
        };
        let scaled = match factor {
            Some(bits) => {
                let factor = self.float_constant(bits);
                self.binary(Binary::FMul, made, factor)
            }
            None => made,
        };
        if modifiers.clamp {
            self.float_unary(Operation::Saturate, scaled)
        } else {
            scaled
        }
    }

    /// What the float operation `float` of `op` gives a lane, before the
    /// output modifier.
    ///
    /// # Errors
    ///
    /// Returns why a source, the accumulator or a mask's lane boolean is
    /// missing.
    fn float_value(&mut self, op: &Op, float: Float) -> Made {
        Ok(match float {
            Float::Move => self.float_source(op, 0)?,
            Float::Select => {
                let [a, b] = self.float_sources(op)?;
                let set = self.mask_lane(op, field(op, 2)?)?;
                self.select(set, b, a)
            }
            Float::Arithmetic(operation, reversed) => {
                let [a, b] = self.float_sources(op)?;
                if reversed {
                    self.binary(operation, b, a)
                } else {
                    self.binary(operation, a, b)
                }
            }
            Float::Legacy => {
                let [a, b] = self.float_sources(op)?;
                let sign_dead = self.switches.zero_signs && self.zero_sign_dead(op);
                self.legacy(a, b, sign_dead)
            }
            Float::Extreme { max, three } => {
                let [a, b] = self.float_sources(op)?;
                let two = self.extreme(max, a, b);
                if three {
                    let c = self.float_source(op, 2)?;
                    self.extreme(max, two, c)
                } else {
                    two
                }
            }
            Float::Median => {
                let [a, b] = self.float_sources(op)?;
                let c = self.float_source(op, 2)?;
                self.median(a, b, c)
            }
            Float::MultiplyAdd {
                fused,
                legacy,
                accumulates,
            } => {
                let [a, b] = self.float_sources(op)?;
                let c = if accumulates {
                    self.accumulator(op)?
                } else {
                    self.float_source(op, 2)?
                };
                let sign_dead = legacy && self.switches.zero_signs && self.zero_sign_dead(op);
                self.multiply_add([a, b, c], (fused, legacy), sign_dead)
            }
            Float::Reciprocal => {
                let a = self.float_source(op, 0)?;
                let one = self.float_constant(ONE);
                let quotient = self.binary(Binary::FDiv, one, a);
                if op.machine.name() == "v_rcp_f32" && self.quantized_reciprocal() {
                    self.rounded_reciprocal(a, quotient)
                } else {
                    quotient
                }
            }
            Float::Unary(operation) => {
                let a = self.float_source(op, 0)?;
                self.float_unary(operation, a)
            }
            Float::Fraction => {
                let a = self.float_source(op, 0)?;
                self.fraction(a)
            }
            Float::Turns { cosine } => {
                let a = self.float_source(op, 0)?;
                self.turns(a, cosine)
            }
            Float::FromInteger { signed, byte } => {
                let a = self.integer_source(op, 0)?;
                self.integer_float(a, signed, byte)
            }
            Float::Nibble => {
                let a = self.integer_source(op, 0)?;
                self.nibble(a)
            }
            Float::FromDouble => {
                let double = self.double_source(op, 0)?;
                let bits = self.nearest_float(double);
                self.float_of(bits)
            }
            Float::Cube(face) => {
                let [x, y] = self.float_sources(op)?;
                let z = self.float_source(op, 2)?;
                self.cube(face, [x, y, z])
            }
            Float::DivideFused => self.divide_fused(op)?,
            Float::DivideFixup => {
                let [quotient, denominator] = self.float_sources(op)?;
                let numerator = self.float_source(op, 2)?;
                self.divide_fixup(quotient, denominator, numerator)
            }
        })
    }

    /// What the float operation `integral` of `op` gives a lane as an
    /// integer.
    ///
    /// # Errors
    ///
    /// Returns why a source is missing, and refuses modifiers an integer
    /// source cannot take.
    fn integral(&mut self, op: &Op, integral: Integral) -> Made {
        let int = self.out.types.int;
        Ok(match integral {
            Integral::Convert { signed } => {
                let a = self.float_source(op, 0)?;
                let cast = if signed { Cast::FpToSi } else { Cast::FpToUi };
                self.out.module.cast(self.current, cast, a, int)
            }
            Integral::Floored { half_up } => {
                let a = self.float_source(op, 0)?;
                let raised = if half_up {
                    let half = self.float_constant(HALF);
                    self.binary(Binary::FAdd, a, half)
                } else {
                    a
                };
                let floor = self.float_unary(Operation::RoundNi, raised);
                self.out.module.cast(self.current, Cast::FpToSi, floor, int)
            }
            Integral::TowardZero => {
                let [a, b] = self.float_sources(op)?;
                let low = self.toward_zero(a);
                let high = self.toward_zero(b);
                let sixteen = self.int(16);
                let raised = self.binary(Binary::Shl, high, sixteen);
                self.binary(Binary::Or, low, raised)
            }
            Integral::Byte => {
                let a = self.float_source(op, 0)?;
                let picker = self.integer_source(op, 1)?;
                let held = self.integer_source(op, 2)?;
                self.byte_written(a, picker, held)
            }
        })
    }

    /// The float source `index` of `op` gives: the dword, or the byte or
    /// word SDWA selects of it, taken as a float's bits; its absolute
    /// value, then negated, as the modifiers say.
    ///
    /// # Errors
    ///
    /// Returns why the source is missing.
    pub(super) fn float_source(&mut self, op: &Op, index: usize) -> Made {
        let bits = self.selected_source(op, index)?;
        let float = self.float_of(bits);
        Ok(self.signed(float, op.fields.modifiers, index))
    }

    /// Sources 0 and 1 of `op` read as floats.
    ///
    /// # Errors
    ///
    /// Returns why either is missing.
    fn float_sources(&mut self, op: &Op) -> Result<[dxil::Value; 2], &'static str> {
        Ok([self.float_source(op, 0)?, self.float_source(op, 1)?])
    }

    /// What `op` accumulates into: its destination's old value as a float.
    ///
    /// # Errors
    ///
    /// Returns why the old value is missing.
    fn accumulator(&mut self, op: &Op) -> Made {
        let destination = op.fields.destination.ok_or(UNREAD)?;
        let bits = self.dword(op, destination, 0)?;
        Ok(self.float_of(bits))
    }

    /// The float `x` as source `index`'s bits in `modifiers` make it: its
    /// absolute value, then negated.
    pub(super) fn signed(
        &mut self,
        x: dxil::Value,
        modifiers: Modifiers,
        index: usize,
    ) -> dxil::Value {
        let bit = 1 << index;
        let magnitude = if modifiers.abs & bit == 0 {
            x
        } else {
            self.float_unary(Operation::FAbs, x)
        };
        if modifiers.neg & bit == 0 {
            magnitude
        } else {
            self.negative(magnitude)
        }
    }

    /// `a × b + c`: rounded once by the host's multiply-add when `fused`,
    /// the legacy product's where `legacy`; else the product, a legacy one
    /// when `legacy`, then the sum; a legacy product's sign of zero kept
    /// exact unless `sign_dead`.
    fn multiply_add(
        &mut self,
        [a, b, c]: [dxil::Value; 3],
        (fused, legacy): (bool, bool),
        sign_dead: bool,
    ) -> dxil::Value {
        match (fused, legacy) {
            (true, true) => self.legacy_mad([a, b, c], sign_dead),
            (true, false) => self.mad(a, b, c),
            (false, _) => {
                let product = if legacy {
                    self.legacy(a, b, sign_dead)
                } else {
                    self.binary(Binary::FMul, a, b)
                };
                self.binary(Binary::FAdd, product, c)
            }
        }
    }

    /// The dword `a` as a float, signed or not; its byte `byte` when one is
    /// given.
    fn integer_float(&mut self, a: dxil::Value, signed: bool, byte: Option<u32>) -> dxil::Value {
        let whole = match byte {
            Some(byte) => {
                let place = self.int(8 * byte);
                let shifted = self.binary(Binary::LShr, a, place);
                self.masked(shifted, 0xFF)
            }
            None => a,
        };
        let cast = if signed { Cast::SiToFp } else { Cast::UiToFp };
        let float = self.out.types.float;
        self.out.module.cast(self.current, cast, whole, float)
    }

    /// The low nibble of the dword `a`, taken as signed, in sixteenths.
    fn nibble(&mut self, a: dxil::Value) -> dxil::Value {
        let up = self.int(28);
        let top = self.binary(Binary::Shl, a, up);
        let nibble = self.binary(Binary::AShr, top, up);
        let whole = self.integer_float(nibble, true, None);
        let sixteenth = self.float_constant(SIXTEENTH);
        self.binary(Binary::FMul, whole, sixteenth)
    }

    /// `held` with the byte `picker & 3` replaced by the float `a` rounded
    /// to nearest even and clamped to [0, 255], a NaN as 0.
    fn byte_written(
        &mut self,
        a: dxil::Value,
        picker: dxil::Value,
        held: dxil::Value,
    ) -> dxil::Value {
        let rounded = self.float_unary(Operation::RoundNe, a);
        let zero = self.float_constant(0);
        let top = self.float_constant(BYTE_TOP);
        let raised = self.float_binary(Operation::FMax, rounded, zero);
        let clamped = self.float_binary(Operation::FMin, raised, top);
        let int = self.out.types.int;
        let byte = self
            .out
            .module
            .cast(self.current, Cast::FpToUi, clamped, int);
        let index = self.masked(picker, 3);
        let three = self.int(3);
        let place = self.binary(Binary::Shl, index, three);
        let moved = self.binary(Binary::Shl, byte, place);
        let ones = self.int(0xFF);
        let hole = self.binary(Binary::Shl, ones, place);
        let others = self.invert(hole);
        let rest = self.binary(Binary::And, held, others);
        self.binary(Binary::Or, rest, moved)
    }

    /// What the cube face function `face` gives for the direction `x`,
    /// `y`, `z`: z is the major axis when its magnitude is at least the
    /// others', else y when its is at least x's, else x.
    fn cube(&mut self, face: Face, [x, y, z]: [dxil::Value; 3]) -> dxil::Value {
        let [across, up, deep] = [x, y, z].map(|axis| self.float_unary(Operation::FAbs, axis));
        let over_x = self.compare(Predicate::Oge, deep, across);
        let over_y = self.compare(Predicate::Oge, deep, up);
        let z_major = self.binary(Binary::And, over_x, over_y);
        let y_major = self.compare(Predicate::Oge, up, across);
        let majors = [z_major, y_major];
        match face {
            Face::Id => {
                let [x_face, y_face, z_face] = [(x, 0), (y, 2), (z, 4)]
                    .map(|(axis, positive)| self.signed_face(axis, positive));
                self.by_major(majors, [z_face, y_face, x_face])
            }
            Face::Across => {
                let [minus_x, minus_z] = [x, z].map(|axis| self.negative(axis));
                let z_side = self.by_sign(z, minus_x, x);
                let x_side = self.by_sign(x, z, minus_z);
                self.by_major(majors, [z_side, x, x_side])
            }
            Face::Down => {
                let [minus_y, minus_z] = [y, z].map(|axis| self.negative(axis));
                let y_side = self.by_sign(y, minus_z, z);
                self.by_major(majors, [minus_y, y_side, minus_y])
            }
            Face::Major => {
                let major = self.by_major(majors, [z, y, x]);
                let two = self.float_constant(TWO);
                self.binary(Binary::FMul, major, two)
            }
        }
    }

    /// The id of the face along `axis` whose positive face's id is
    /// `positive`, as a float: the next id where `axis` is below 0.
    fn signed_face(&mut self, axis: dxil::Value, positive: u8) -> dxil::Value {
        let [plus, minus] =
            [positive, positive + 1].map(|face| self.float_constant(f32::from(face).to_bits()));
        self.by_sign(axis, minus, plus)
    }

    /// `negative` where the float `axis` is below 0, else `positive`.
    fn by_sign(
        &mut self,
        axis: dxil::Value,
        negative: dxil::Value,
        positive: dxil::Value,
    ) -> dxil::Value {
        let zero = self.float_constant(0);
        let below = self.compare(Predicate::Olt, axis, zero);
        self.select(below, negative, positive)
    }

    /// The value of `[z, y, x]` for the major axis `[z_major, y_major]`
    /// says.
    fn by_major(
        &mut self,
        [z_major, y_major]: [dxil::Value; 2],
        [z_value, y_value, x_value]: [dxil::Value; 3],
    ) -> dxil::Value {
        let minor = self.select(y_major, y_value, x_value);
        self.select(z_major, z_value, minor)
    }

    /// The float with bits `bits`.
    pub(super) fn float_constant(&mut self, bits: u32) -> dxil::Value {
        self.out.module.f32(bits)
    }

    /// The dword `bits` taken as a float.
    pub(super) fn float_of(&mut self, bits: dxil::Value) -> dxil::Value {
        let float = self.out.types.float;
        self.out
            .module
            .cast(self.current, Cast::Bitcast, bits, float)
    }

    /// The float in the dword `bits`, or 0 where it is a NaN or an
    /// infinity, tested on its bits so the host's compiler keeps the test.
    pub(super) fn scrubbed(&mut self, bits: dxil::Value) -> dxil::Value {
        let magnitude = self.masked(bits, MAGNITUDE);
        let infinity = self.int(INFINITY);
        let special = self.compare(Predicate::UGe, magnitude, infinity);
        let zero = self.int(0);
        self.select(special, zero, bits)
    }

    /// The float `x`'s bits, as a dword.
    pub(super) fn bits_of(&mut self, x: dxil::Value) -> dxil::Value {
        let int = self.out.types.int;
        self.out.module.cast(self.current, Cast::Bitcast, x, int)
    }

    /// The float operation `operation` of `x`.
    pub(super) fn float_unary(&mut self, operation: Operation, x: dxil::Value) -> dxil::Value {
        let float = self.out.types.float;
        let function = self.out.module.operation(operation, float, float, &[float]);
        self.out
            .module
            .call_operation(self.current, function, operation, &[x])
    }

    /// The float operation `operation` of `a` and `b`: the host's maximum
    /// or minimum.
    pub(super) fn float_binary(
        &mut self,
        operation: Operation,
        a: dxil::Value,
        b: dxil::Value,
    ) -> dxil::Value {
        let float = self.out.types.float;
        let function = self
            .out
            .module
            .operation(operation, float, float, &[float, float]);
        self.out
            .module
            .call_operation(self.current, function, operation, &[a, b])
    }

    /// `a × b + c` by the host's multiply-add.
    pub(super) fn mad(&mut self, a: dxil::Value, b: dxil::Value, c: dxil::Value) -> dxil::Value {
        let float = self.out.types.float;
        let function = self
            .out
            .module
            .operation(Operation::FMad, float, float, &[float; 3]);
        self.out
            .module
            .call_operation(self.current, function, Operation::FMad, &[a, b, c])
    }

    /// `-0.0 - x`: the float `x` negated, zeros included.
    pub(super) fn negative(&mut self, x: dxil::Value) -> dxil::Value {
        let zero = self.float_constant(NEGATIVE_ZERO);
        self.binary(Binary::FSub, zero, x)
    }
}
