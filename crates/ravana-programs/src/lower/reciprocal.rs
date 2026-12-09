//! The reciprocal a rounding to a whole number reads. The host's float
//! divide is not exact: D3D allows 2.5 ULP, and NVIDIA's `1 / x` is one
//! ULP off for some `x`. One ULP is a whole step where a rounding reads
//! the reciprocal soon after: the title takes `ceil(w * rcp(w / 2))` for a
//! scale of 2, which one ULP high makes 3 (1/984 at a render 1968 wide).
//! There the quotient is moved to the reciprocal rounded to nearest, with
//! integer steps on its bits; everywhere else it stays as the host gives
//! it, as the correction costs about thirty instructions.

use std::collections::BTreeMap;

use super::attempt::Attempt;
use super::own_bits::{Use, users};
use crate::dxil::op::Operation;
use crate::dxil::{self, Binary, Cast, Predicate};
use crate::front::ir::{Op, Program, Site, Value};
use crate::hash::FastSet;
use crate::isa::effects::Register;
use crate::isa::fields::Field;

/// The roundings to a whole number a reciprocal is corrected for.
const ROUNDINGS: [&str; 9] = [
    "v_ceil_f32",
    "v_floor_f32",
    "v_trunc_f32",
    "v_rndne_f32",
    "v_fract_f32",
    "v_cvt_u32_f32",
    "v_cvt_i32_f32",
    "v_cvt_flr_i32_f32",
    "v_cvt_rpi_i32_f32",
];

/// The float operations a reciprocal's error carries through on its way
/// to a rounding.
const CARRIERS: [&str; 19] = [
    "v_mul_f32",
    "v_mul_legacy_f32",
    "v_mac_f32",
    "v_mac_legacy_f32",
    "v_fmac_f32",
    "v_fmac_legacy_f32",
    "v_mad_f32",
    "v_madak_f32",
    "v_madmk_f32",
    "v_mad_legacy_f32",
    "v_fma_f32",
    "v_fmaak_f32",
    "v_fmamk_f32",
    "v_fma_legacy_f32",
    "v_add_f32",
    "v_sub_f32",
    "v_subrev_f32",
    "v_min_f32",
    "v_max_f32",
];

/// The vector instructions that pass a value on unchanged where they have
/// no modifier, as moves, choices and bit operations do.
const PASSING: [&str; 11] = [
    "v_mov_b32",
    "v_cndmask_b32",
    "v_readfirstlane_b32",
    "v_and_b32",
    "v_or_b32",
    "v_xor_b32",
    "v_not_b32",
    "v_or3_b32",
    "v_xor3_b32",
    "v_and_or_b32",
    "v_bfi_b32",
];

/// The vector instructions that pass on the value of their first source
/// alone: a lane read and the permlanes.
const PASSING_FIRST: [&str; 3] = ["v_readlane_b32", "v_permlane16_b32", "v_permlanex16_b32"];

/// The scalar instructions that pass a value on unchanged.
const PASSING_SCALAR: [&str; 12] = [
    "s_mov_b32",
    "s_cmov_b32",
    "s_cselect_b32",
    "s_and_b32",
    "s_andn2_b32",
    "s_or_b32",
    "s_orn2_b32",
    "s_xor_b32",
    "s_xnor_b32",
    "s_nand_b32",
    "s_nor_b32",
    "s_not_b32",
];

/// The carriers a reciprocal may pass through on its way to a rounding and
/// still be corrected.
const CARRIES: u32 = 1;

/// The largest exponent field of `x` the correction takes: past it the
/// reciprocal is near or below the smallest normal, where a host that
/// flushes subnormals may give zero.
const LARGEST_EXPONENT: u32 = 251;

/// The mantissa bits of a float.
const MANTISSA: u32 = 0x007F_FFFF;

/// A float's hidden bit.
const HIDDEN: u32 = 0x0080_0000;

/// The exponent bits of a float.
const EXPONENT: u32 = 0x7F80_0000;

/// Every bit of a float but its sign.
const MAGNITUDE: u32 = 0x7FFF_FFFF;

/// The float 2^-23, one ULP of 1.
const UNIT: u32 = 0x3400_0000;

/// The sites of the program's `v_rcp_f32` reads a rounding to a whole
/// number reads soon after, as [`read_by_rounding`] finds them.
pub(super) fn quantized_reciprocals(ir: &Program) -> FastSet<Site> {
    let mut sites = FastSet::default();
    let mut read = None;
    for (block, body) in ir.blocks.iter().enumerate() {
        for (index, op) in body.ops.iter().enumerate() {
            if op.machine.name() != "v_rcp_f32" {
                continue;
            }
            let readers = read.get_or_insert_with(|| users(ir));
            if read_by_rounding(ir, readers, op) {
                sites.insert(Site { block, op: index });
            }
        }
    }
    sites
}

/// Whether a rounding to a whole number reads what the reciprocal `op`
/// writes after at most [`CARRIES`] float operations of [`CARRIERS`];
/// moves, choices, bit operations and joins count none. A value is followed
/// only where an instruction reads it as a source operand, not where it is
/// only the old value of a destination, which a write under EXEC keeps in
/// the lanes it leaves, or a multiply-add's accumulator. A reciprocal
/// compared, clamped, accumulated into, or chosen with a modifier on its
/// way is left as the host gives it.
fn read_by_rounding(ir: &Program, readers: &BTreeMap<Value, Vec<Use>>, op: &Op) -> bool {
    let mut least: BTreeMap<Value, u32> = BTreeMap::new();
    let mut waiting: Vec<(Value, u32)> = op
        .writes
        .iter()
        .filter(|&&(register, _)| register.is_vector())
        .map(|&(_, value)| (value, 0))
        .collect();
    while let Some((value, carried)) = waiting.pop() {
        if least.get(&value).is_some_and(|&seen| seen <= carried) {
            continue;
        }
        least.insert(value, carried);
        for read in readers.get(&value).into_iter().flatten() {
            let site = match *read {
                Use::Phi(block, index, _) => {
                    waiting.push((ir.blocks[block].phis[index].value, carried));
                    continue;
                }
                Use::Op(site) => site,
            };
            let user = ir.op(site);
            if !reads_as_source(user, value) {
                continue;
            }
            let name = user.machine.name();
            if ROUNDINGS.contains(&name) {
                return true;
            }
            let next = if passes(user, value) {
                carried
            } else if CARRIERS.contains(&name) && carried < CARRIES {
                carried + 1
            } else {
                continue;
            };
            waiting.extend(
                user.writes
                    .iter()
                    .filter(|&&(register, _)| register.is_vector() || register.0 < Register::SCC.0)
                    .map(|&(_, value)| (value, next)),
            );
        }
    }
    false
}

/// Whether `user` passes `value` on unchanged: a move, choice or bit
/// operation with no modifier, a lane read or permlane of it as its first
/// source alone, or a scalar move, choice or bit operation.
fn passes(user: &Op, value: Value) -> bool {
    let name = user.machine.name();
    if PASSING_SCALAR.contains(&name) {
        return true;
    }
    let modifiers = &user.fields.modifiers;
    if modifiers.abs != 0
        || modifiers.neg != 0
        || modifiers.neg_hi != 0
        || modifiers.clamp
        || modifiers.omod != 0
    {
        return false;
    }
    if PASSING_FIRST.contains(&name) {
        let read_from: Vec<Register> = user
            .reads
            .iter()
            .filter(|&&(_, read)| read == value)
            .map(|&(register, _)| register)
            .collect();
        let [first, others @ ..] = &user.fields.sources;
        let first = register_of(*first).is_some_and(|first| read_from.contains(&first));
        let elsewhere = others
            .iter()
            .filter_map(|&field| register_of(field))
            .any(|register| read_from.contains(&register));
        return first && !elsewhere;
    }
    PASSING.contains(&name)
}

/// Whether `user` reads `value` through the register one of its source
/// operands names, rather than only as the old value of its destination.
fn reads_as_source(user: &Op, value: Value) -> bool {
    user.reads.iter().any(|&(register, read)| {
        read == value
            && user
                .fields
                .sources
                .iter()
                .any(|&field| register_of(field) == Some(register))
    })
}

/// The first register an operand field names, where it names a register.
fn register_of(field: Option<Field>) -> Option<Register> {
    match field? {
        Field::Scalar { code, .. } => Some(Register::scalar(u16::from(code))),
        Field::Vector { register, .. } => Some(Register::vector(u16::from(register))),
        _ => None,
    }
}

impl Attempt<'_> {
    /// Whether the reciprocal at the current site is one a rounding to a
    /// whole number reads soon after, as [`quantized_reciprocals`] finds.
    pub(super) fn quantized_reciprocal(&self) -> bool {
        self.quantized
            .get_or_init(|| quantized_reciprocals(self.ir))
            .contains(&self.site)
    }

    /// `r`, the host's quotient `1 / x` within a few ULP, moved to the
    /// reciprocal rounded to nearest. With `x = mx * 2^i` and
    /// `r = mr * 2^j`, 24-bit mantissas with the hidden bit set, `mx * mr`
    /// lies near 2^46 or 2^47, both multiples of 2^32, so its low 32 bits
    /// read as a signed number are its distance from that power of two.
    /// One ULP of `r` moves that distance by `mx`, so the distance over
    /// `mx`, the distance times `r` scaled to `1 / mx`, estimates how many
    /// ULPs `r` is off; `r` steps back by that, rounded, and one check takes
    /// the last step, as `r` is the rounded reciprocal where twice the
    /// distance lies within `mx` (`1 / x` is never a midpoint). `x` with an
    /// exponent field outside 1 to [`LARGEST_EXPONENT`], zero, subnormals,
    /// infinities, NaNs and those whose reciprocal is near or below the
    /// smallest normal, keeps the quotient as it is.
    pub(super) fn rounded_reciprocal(&mut self, x: dxil::Value, r: dxil::Value) -> dxil::Value {
        let x_bits = self.bits_of(x);
        let r_bits = self.bits_of(r);
        let mantissa = self.int(MANTISSA);
        let hidden = self.int(HIDDEN);
        let field = self.masked(x_bits, EXPONENT);
        let twenty_three = self.int(23);
        let field = self.binary(Binary::LShr, field, twenty_three);
        let one = self.int(1);
        let below = self.binary(Binary::Sub, field, one);
        let top = self.int(LARGEST_EXPONENT - 1);
        let normal = self.compare(Predicate::ULe, below, top);
        let x_mantissa = self.binary(Binary::And, x_bits, mantissa);
        let x_mantissa = self.binary(Binary::Or, x_mantissa, hidden);
        let distance = self.mantissa_product(x_mantissa, r_bits);
        let magnitude = self.masked(r_bits, MAGNITUDE);
        let magnitude = self.float_of(magnitude);
        let scale = self.masked(x_bits, EXPONENT);
        let scale = self.float_of(scale);
        let inverse = self.binary(Binary::FMul, magnitude, scale);
        let unit = self.float_constant(UNIT);
        let inverse = self.binary(Binary::FMul, inverse, unit);
        let float = self.out.types.float;
        let int = self.out.types.int;
        let distance = self
            .out
            .module
            .cast(self.current, Cast::SiToFp, distance, float);
        let off = self.binary(Binary::FMul, distance, inverse);
        let off = self.float_unary(Operation::RoundNe, off);
        let off = self.out.module.cast(self.current, Cast::FpToSi, off, int);
        let stepped = self.binary(Binary::Sub, r_bits, off);
        let distance = self.mantissa_product(x_mantissa, stepped);
        let twice = self.binary(Binary::Shl, distance, one);
        let zero = self.int(0);
        let below_zero = self.binary(Binary::Sub, zero, x_mantissa);
        let high = self.compare(Predicate::SGt, twice, x_mantissa);
        let down = self.select(high, one, zero);
        let stepped = self.binary(Binary::Sub, stepped, down);
        let low = self.compare(Predicate::SLt, twice, below_zero);
        let up = self.select(low, one, zero);
        let stepped = self.binary(Binary::Add, stepped, up);
        let rounded = self.select(normal, stepped, r_bits);
        self.float_of(rounded)
    }

    /// The low 32 bits of the product of the 24-bit mantissa `x_mantissa`
    /// and the mantissa of the float with bits `r_bits`, its hidden bit set.
    fn mantissa_product(&mut self, x_mantissa: dxil::Value, r_bits: dxil::Value) -> dxil::Value {
        let r_mantissa = self.masked(r_bits, MANTISSA);
        let hidden = self.int(HIDDEN);
        let r_mantissa = self.binary(Binary::Or, r_mantissa, hidden);
        self.binary(Binary::Mul, x_mantissa, r_mantissa)
    }
}

/// [`Attempt::rounded_reciprocal`] on bits: `r`, near `1 / x`, moved to the
/// rounded reciprocal.
#[cfg(test)]
pub(super) fn rounded_bits(x: u32, r: u32) -> u32 {
    let field = (x & EXPONENT) >> 23;
    if !(1..=LARGEST_EXPONENT).contains(&field) {
        return r;
    }
    let x_mantissa = (x & MANTISSA) | HIDDEN;
    let distance = x_mantissa
        .wrapping_mul((r & MANTISSA) | HIDDEN)
        .cast_signed();
    let inverse =
        f32::from_bits(r & MAGNITUDE) * f32::from_bits(x & EXPONENT) * f32::from_bits(UNIT);
    #[expect(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        reason = "the distance is below 2^31 and the steps are a few"
    )]
    let off = (distance as f32 * inverse).round_ties_even() as i32;
    let stepped = r.wrapping_sub(off.cast_unsigned());
    let twice = (x_mantissa.wrapping_mul((stepped & MANTISSA) | HIDDEN) << 1).cast_signed();
    let bound = x_mantissa.cast_signed();
    stepped
        .wrapping_sub(u32::from(twice > bound))
        .wrapping_add(u32::from(twice < -bound))
}
