//! 64-bit floats: a double source read as its two dwords, and the float
//! nearest it worked out in 32-bit integers, so that the host needs no
//! doubles. The double's exponent field picks the form: from 897 to 1150
//! a normal float, below that a subnormal one or a zero, from 1151 an
//! infinity, or a NaN where the field is all ones and the fraction is not
//! 0. Each is rounded to nearest even on the bits below the float's
//! mantissa, and the double's sign is kept.

use super::attempt::Attempt;
use super::scalar::field;
use crate::dxil::{self, Binary, Predicate};
use crate::front::ir::Op;

/// Why SDWA on a 64-bit source is refused.
pub(super) const WIDE_SDWA: &str = "SDWA on a 64-bit operand";

/// The bit of a dword's sign.
const SIGN: u32 = 0x8000_0000;

/// A double's exponent field, all ones.
const EXPONENT: u32 = 0x7FF;

/// The bits of a double's fraction in its high dword.
const FRACTION: u32 = 0x000F_FFFF;

/// The bits of a double's low dword below the 23 of its fraction a
/// float keeps.
const REMAINDER: u32 = 0x1FFF_FFFF;

/// The remainder halfway to the next float.
const HALFWAY: u32 = 0x1000_0000;

/// The double exponent field of the largest subnormal float's binade:
/// 1023 less 127.
const SUBNORMAL_TOP: u32 = 896;

/// The double exponent field from which every float is infinite.
const OVERFLOW: u32 = 1151;

/// How far down a significand is shifted at most, every bit of it then
/// below the halfway bit.
const FARTHEST: u32 = 31;

/// The bit a normal float's mantissa stands below.
const IMPLICIT: u32 = 0x0080_0000;

/// The bits of a float's infinity.
const INFINITY: u32 = 0x7F80_0000;

/// The bits of the quiet NaN a double's NaN becomes, the top of its
/// payload below them.
const QUIET_NAN: u32 = 0x7FC0_0000;

impl Attempt<'_> {
    /// Source `index` of `op` read as a 64-bit float, low dword first: its
    /// absolute value, then negated, as the modifiers say, on the high
    /// dword's sign.
    ///
    /// # Errors
    ///
    /// Refuses SDWA and a source no double is read from, and returns why a
    /// register's value is missing.
    pub(super) fn double_source(
        &mut self,
        op: &Op,
        index: usize,
    ) -> Result<[dxil::Value; 2], &'static str> {
        let modifiers = op.fields.modifiers;
        if modifiers.sdwa.is_some() {
            return Err(WIDE_SDWA);
        }
        let [low, high] = self.double(op, field(op, index)?)?;
        let bit = 1 << index;
        let size = if modifiers.abs & bit == 0 {
            high
        } else {
            self.masked(high, !SIGN)
        };
        if modifiers.neg & bit == 0 {
            return Ok([low, size]);
        }
        let sign = self.int(SIGN);
        Ok([low, self.binary(Binary::Xor, size, sign)])
    }

    /// The bits of the float nearest the double whose dwords are `low` and
    /// `high`, as the module doc says.
    pub(super) fn nearest_float(&mut self, [low, high]: [dxil::Value; 2]) -> dxil::Value {
        let zero = self.int(0);
        let twenty = self.int(20);
        let raised = self.binary(Binary::LShr, high, twenty);
        let exponent = self.masked(raised, EXPONENT);
        let top = self.masked(high, FRACTION);
        let three = self.int(3);
        let upper = self.binary(Binary::Shl, top, three);
        let twenty_nine = self.int(29);
        let lower = self.binary(Binary::LShr, low, twenty_nine);
        let mantissa = self.binary(Binary::Or, upper, lower);
        let remainder = self.masked(low, REMAINDER);
        let normal = self.normal_float(exponent, mantissa, remainder);
        let sticky = self.compare(Predicate::Ne, remainder, zero);
        let subnormal = self.subnormal_float(exponent, mantissa, sticky);
        let rest = self.binary(Binary::Or, mantissa, remainder);
        let fraction = self.compare(Predicate::Ne, rest, zero);
        let overflowed = self.overflowed_float(exponent, mantissa, fraction);
        let least = self.int(SUBNORMAL_TOP + 1);
        let small = self.compare(Predicate::ULt, exponent, least);
        let finite = self.select(small, subnormal, normal);
        let limit = self.int(OVERFLOW);
        let large = self.compare(Predicate::UGe, exponent, limit);
        let body = self.select(large, overflowed, finite);
        let sign = self.masked(high, SIGN);
        self.binary(Binary::Or, sign, body)
    }

    /// The bits of a normal float from a double's `exponent` field, its
    /// fraction's top 23 bits `mantissa` and the 29 bits `remainder` below
    /// them, rounded to nearest even: a carry runs into the exponent, and
    /// past the largest float makes an infinity.
    fn normal_float(
        &mut self,
        exponent: dxil::Value,
        mantissa: dxil::Value,
        remainder: dxil::Value,
    ) -> dxil::Value {
        let rebias = self.int(SUBNORMAL_TOP);
        let biased = self.binary(Binary::Sub, exponent, rebias);
        let twenty_three = self.int(23);
        let field = self.binary(Binary::Shl, biased, twenty_three);
        let body = self.binary(Binary::Or, field, mantissa);
        let halfway = self.int(HALFWAY);
        let above = self.compare(Predicate::UGt, remainder, halfway);
        let level = self.compare(Predicate::Eq, remainder, halfway);
        let odd = self.odd(mantissa);
        let tie = self.binary(Binary::And, level, odd);
        let up = self.binary(Binary::Or, above, tie);
        let step = self.widen(up);
        self.binary(Binary::Add, body, step)
    }

    /// The bits of a subnormal float, or of the least normal one it rounds
    /// up to, from a double's `exponent` field below 897, its fraction's
    /// top 23 bits `mantissa`, and `sticky`, whether a bit below them is
    /// set: the significand shifted down by 897 less the exponent, at most
    /// 31, rounded to nearest even.
    fn subnormal_float(
        &mut self,
        exponent: dxil::Value,
        mantissa: dxil::Value,
        sticky: dxil::Value,
    ) -> dxil::Value {
        let one = self.int(1);
        let implicit = self.int(IMPLICIT);
        let significand = self.binary(Binary::Or, mantissa, implicit);
        let top = self.int(SUBNORMAL_TOP);
        let distance = self.binary(Binary::Sub, top, exponent);
        let farthest = self.int(FARTHEST - 1);
        let far = self.compare(Predicate::UGt, distance, farthest);
        let capped = self.select(far, farthest, distance);
        let shift = self.binary(Binary::Add, capped, one);
        let quotient = self.binary(Binary::LShr, significand, shift);
        let unit = self.binary(Binary::Shl, one, shift);
        let below = self.binary(Binary::Sub, unit, one);
        let dropped = self.binary(Binary::And, significand, below);
        let midway = self.binary(Binary::LShr, unit, one);
        let above = self.compare(Predicate::UGt, dropped, midway);
        let level = self.compare(Predicate::Eq, dropped, midway);
        let odd = self.odd(quotient);
        let either = self.binary(Binary::Or, sticky, odd);
        let tie = self.binary(Binary::And, level, either);
        let up = self.binary(Binary::Or, above, tie);
        let step = self.widen(up);
        self.binary(Binary::Add, quotient, step)
    }

    /// The bits of an infinity, or of a quiet NaN with the top of the
    /// payload `mantissa` holds where the double's `exponent` field is all
    /// ones and its `fraction` is not 0.
    fn overflowed_float(
        &mut self,
        exponent: dxil::Value,
        mantissa: dxil::Value,
        fraction: dxil::Value,
    ) -> dxil::Value {
        let ones = self.int(EXPONENT);
        let special = self.compare(Predicate::Eq, exponent, ones);
        let nan = self.binary(Binary::And, special, fraction);
        let quiet = self.int(QUIET_NAN);
        let payload = self.binary(Binary::Or, quiet, mantissa);
        let infinity = self.int(INFINITY);
        self.select(nan, payload, infinity)
    }

    /// Whether the dword `x` is odd.
    fn odd(&mut self, x: dxil::Value) -> dxil::Value {
        let zero = self.int(0);
        let parity = self.masked(x, 1);
        self.compare(Predicate::Ne, parity, zero)
    }
}
