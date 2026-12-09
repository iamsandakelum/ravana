//! The float operations whose console results the host's own operations
//! do not give at once, spelled out in them: maximum and minimum with -0
//! below +0, the median with a NaN among its operands, the fraction below
//! 1, the legacy product, sine and cosine of turns, halves rounded toward
//! zero and to nearest even, and the division helpers. Where the host facts
//! say the host's own operations agree, they stand in. A NaN is tested on
//! the bits, as drivers fold an unordered comparison away.

use super::attempt::Attempt;
use super::float::{HALF, NEGATIVE_ZERO, ONE};
use super::options::float_forms::{FRACT, LEGACY, MAX_MIN, MED3, ZERO_SIGN};
use super::scalar::Made;
use crate::dxil::op::Operation;
use crate::dxil::{self, Binary, Predicate};
use crate::front::ir::Op;
use crate::isa::fields::{Field, VCC};

/// The bits of a float but its sign.
const MAGNITUDE: u32 = 0x7FFF_FFFF;

/// The bits of +infinity.
const INFINITY: u32 = 0x7F80_0000;

/// The largest float below 1.
const BELOW_ONE: u32 = 0x3F7F_FFFF;

/// The float from which a fraction rounds to 1 as a half: 1 - 2^-12.
const HALF_ROUNDS_UP: u32 = 0x3F7F_F000;

/// The largest half below 1, as a float: 1 - 2^-11.
const HALF_BELOW_ONE: u32 = 0x3F7F_E000;

/// The bits of a half but its sign.
const HALF_MAGNITUDE: u32 = 0x7FFF;

/// The bits of a half's infinity.
const HALF_INFINITY: u32 = 0x7C00;

/// The bits of 2^16, the bound past the largest half from which a float
/// rounds to infinity.
const HALF_BOUND: u32 = 0x4780_0000;

/// The bits of 0.25.
const QUARTER: u32 = 0x3E80_0000;

/// τ, the turn in radians, as a float.
const TURN: u32 = 0x40C9_0FDB;

/// The bits of 2^64.
const SCALE_UP: u32 = 0x5F80_0000;

/// The bits of 2^-64.
const SCALE_DOWN: u32 = 0x1F80_0000;

/// The quiet NaN `v_div_scale_f32` gives for a zero.
const QUIET_NAN: u32 = 0x7FC0_0000;

/// The NaN `v_div_fixup_f32` gives for 0 / 0 and ∞ / ∞.
const INVALID_NAN: u32 = 0xFFC0_0000;

/// The bit that makes a NaN quiet.
const QUIET: u32 = 0x0040_0000;

/// How many levels of a value's making a bound on it may look through.
const BOUND_DEPTH: u32 = 12;

/// The largest exponent field of a tiny operand of a division.
const TINY_EXPONENT: u32 = 23;

/// The smallest exponent field of a huge operand of a division.
const HUGE_EXPONENT: u32 = 232;

/// How much larger the denominator's exponent is than the numerator's
/// when the numerator counts as tiny.
const TINY_GAP: u32 = 96;

/// The exponent field from which `v_div_fmas_f32` scales up.
const SCALE_FROM: u32 = 128;

impl Attempt<'_> {
    /// The console's maximum, or minimum, of `a` and `b`: the host's, but
    /// where both are zeros the AND of their bits for the maximum and the
    /// OR for the minimum, so that -0 orders below +0; the host's alone
    /// where it orders them so.
    pub(super) fn extreme(&mut self, max: bool, a: dxil::Value, b: dxil::Value) -> dxil::Value {
        let operation = if max {
            Operation::FMax
        } else {
            Operation::FMin
        };
        let made = self.float_binary(operation, a, b);
        if self.host.float_forms & MAX_MIN != 0 {
            return made;
        }
        let [first, second] = [a, b].map(|x| self.bits_of(x));
        let either = self.binary(Binary::Or, first, second);
        let magnitude = self.masked(either, MAGNITUDE);
        let zero = self.int(0);
        let zeros = self.compare(Predicate::Eq, magnitude, zero);
        let joined = if max { Binary::And } else { Binary::Or };
        let sign = self.binary(joined, first, second);
        let signed = self.float_of(sign);
        self.select(zeros, signed, made)
    }

    /// The console's median of `a`, `b` and `c`: the larger of the smaller
    /// of `a` and `b` and the smaller of their larger and `c`; where any is
    /// a NaN the smallest of the three, as the host's minimum passes over a
    /// NaN. Where the host facts allow it, a median of one value and two
    /// distinct numbers that are constants is a clamp by them.
    pub(super) fn median(&mut self, a: dxil::Value, b: dxil::Value, c: dxil::Value) -> dxil::Value {
        if let Some(clamped) = self.clamped(a, b, c) {
            return clamped;
        }
        let low = self.float_binary(Operation::FMin, a, b);
        let high = self.float_binary(Operation::FMax, a, b);
        let capped = self.float_binary(Operation::FMin, high, c);
        let middle = self.float_binary(Operation::FMax, low, capped);
        let least = self.float_binary(Operation::FMin, low, c);
        let [first, second, third] = [a, b, c].map(|x| self.is_nan(x));
        let two = self.binary(Binary::Or, first, second);
        let any = self.binary(Binary::Or, two, third);
        self.select(any, least, middle)
    }

    /// The median of `a`, `b` and `c` as the host's clamp, when the host
    /// facts allow it and exactly one of them is not a constant and the
    /// other two are distinct numbers.
    fn clamped(&mut self, a: dxil::Value, b: dxil::Value, c: dxil::Value) -> Option<dxil::Value> {
        if self.host.float_forms & MED3 == 0 {
            return None;
        }
        let module = &self.out.module;
        let (value, first, second, one, other) = match [a, b, c].map(|x| module.f32_value(x)) {
            [None, Some(one), Some(other)] => (a, b, c, one, other),
            [Some(one), None, Some(other)] => (b, a, c, one, other),
            [Some(one), Some(other), None] => (c, a, b, one, other),
            _ => return None,
        };
        let (low, high) = match one.partial_cmp(&other)? {
            std::cmp::Ordering::Less => (first, second),
            std::cmp::Ordering::Greater => (second, first),
            std::cmp::Ordering::Equal => return None,
        };
        let raised = self.float_binary(Operation::FMax, value, low);
        Some(self.float_binary(Operation::FMin, raised, high))
    }

    /// Whether the float `x` is a NaN: its magnitude's bits above
    /// infinity's.
    fn is_nan(&mut self, x: dxil::Value) -> dxil::Value {
        let bits = self.bits_of(x);
        let magnitude = self.masked(bits, MAGNITUDE);
        let infinity = self.int(INFINITY);
        self.compare(Predicate::UGt, magnitude, infinity)
    }

    /// The console's fraction of `x`: the host's, but the largest float
    /// below 1 where that reaches 1, as for a tiny negative `x`; the
    /// host's alone where it stays below 1. The threshold is 1 and not the
    /// value put in its place, so that a driver does not make the choice a
    /// minimum, which would pass over a NaN.
    pub(super) fn fraction(&mut self, x: dxil::Value) -> dxil::Value {
        let made = self.float_unary(Operation::Frc, x);
        if self.host.float_forms & FRACT != 0 {
            return made;
        }
        self.kept_below(made, ONE, BELOW_ONE)
    }

    /// The console's fraction of the widened half `x`: the host's, but the
    /// largest half below 1 where that would round to 1 as a half; never
    /// the host's alone.
    pub(super) fn half_fraction(&mut self, x: dxil::Value) -> dxil::Value {
        let made = self.float_unary(Operation::Frc, x);
        self.kept_below(made, HALF_ROUNDS_UP, HALF_BELOW_ONE)
    }

    /// `made`, or the float with bits `below` where `made` is at least the
    /// float with bits `limit`.
    fn kept_below(&mut self, made: dxil::Value, limit: u32, below: u32) -> dxil::Value {
        let limit = self.float_constant(limit);
        let below = self.float_constant(below);
        let over = self.compare(Predicate::Oge, made, limit);
        self.select(over, below, made)
    }

    /// The console's sine, or cosine, of `x` turns: whole turns taken off
    /// first, exactly, a zero kept as it is; the rest times τ; and +0 where
    /// what is left is exactly half a turn for the sine or a quarter for
    /// the cosine, which the host's function of the rounded angle misses.
    pub(super) fn turns(&mut self, x: dxil::Value, cosine: bool) -> dxil::Value {
        let whole = self.float_unary(Operation::RoundNe, x);
        let reduced = self.binary(Binary::FSub, x, whole);
        let zero = self.float_constant(0);
        let kept = self.compare(Predicate::Oeq, x, zero);
        let part = self.select(kept, x, reduced);
        let turn = self.float_constant(TURN);
        let angle = self.binary(Binary::FMul, part, turn);
        let (operation, exact) = if cosine {
            (Operation::Cos, QUARTER)
        } else {
            (Operation::Sin, HALF)
        };
        let made = self.float_unary(operation, angle);
        let size = self.float_unary(Operation::FAbs, part);
        let at = self.float_constant(exact);
        let zeroed = self.compare(Predicate::Oeq, size, at);
        self.select(zeroed, zero, made)
    }

    /// The legacy product of `a` and `b`: +0 when either factor is 0,
    /// otherwise the plain product. The test for 0 is left out where the
    /// host's facts allow it:
    /// - a value times itself is always the plain product;
    /// - without an exact sign of zero, a product of two finite factors, or
    ///   one with a nonzero constant, is plain, and otherwise only a factor
    ///   that may be infinite is tested;
    /// - with an exact sign of zero, a product of two finite factors that
    ///   are never negative, or of a positive constant and a factor that is
    ///   never negative, is plain, as its zero is always +0; next to a
    ///   nonzero constant, only the other factor is tested.
    ///
    /// Where no use can show the sign of the product's zero (`sign_dead`),
    /// the product is made as without an exact sign of zero.
    pub(super) fn legacy(
        &mut self,
        a: dxil::Value,
        b: dxil::Value,
        sign_dead: bool,
    ) -> dxil::Value {
        let product = self.binary(Binary::FMul, a, b);
        match self.legacy_zero(a, b, sign_dead) {
            Some(none) => {
                let zero = self.float_constant(0);
                self.select(none, zero, product)
            }
            None => product,
        }
    }

    /// The console's legacy multiply-add of `a`, `b` and `c`, rounded
    /// once: the legacy product of `a` and `b`, +0 where either is 0,
    /// whatever the other, added to `c`. Both factors are taken as +0
    /// where the legacy product is +0, so the host's multiply-add adds
    /// exactly +0 to `c` there; elsewhere they go in as they are, as far as
    /// the host facts allow as [`Self::legacy`] says, `sign_dead` where no
    /// use can show the sum's sign of zero.
    pub(super) fn legacy_mad(
        &mut self,
        [a, b, c]: [dxil::Value; 3],
        sign_dead: bool,
    ) -> dxil::Value {
        match self.legacy_zero(a, b, sign_dead) {
            Some(none) => {
                let zero = self.float_constant(0);
                let [first, second] = [a, b].map(|x| self.select(none, zero, x));
                self.mad(first, second, c)
            }
            None => self.mad(a, b, c),
        }
    }

    /// Where the legacy product of `a` and `b` is +0 and the host's product
    /// may not be: a test that holds where a factor is 0, made as
    /// [`Self::legacy`] says; none where the host facts let the plain
    /// product stand for it, its zero's sign kept exact unless `sign_dead`.
    /// None at all where the switches ask for plain products, for
    /// measurement.
    fn legacy_zero(
        &mut self,
        a: dxil::Value,
        b: dxil::Value,
        sign_dead: bool,
    ) -> Option<dxil::Value> {
        if self.switches.legacy_plain {
            return None;
        }
        let zero = self.float_constant(0);
        let forms = self.host.float_forms;
        if forms & LEGACY == 0 {
            let first = self.compare(Predicate::Oeq, a, zero);
            let second = self.compare(Predicate::Oeq, b, zero);
            return Some(self.binary(Binary::Or, first, second));
        }
        if self.same_float(a, b) {
            return None;
        }
        let module = &self.out.module;
        let [bounded_a, bounded_b] = [a, b].map(|x| module.magnitude(x, BOUND_DEPTH).is_some());
        let [number_a, number_b] = [a, b].map(|x| {
            module
                .f32_value(x)
                .is_some_and(|constant| constant != 0.0 && constant.is_finite())
        });
        let [unsigned_a, unsigned_b] =
            [a, b].map(|x| self.switches.unsigned_factors && module.never_negative(x, BOUND_DEPTH));
        let [positive_a, positive_b] = [a, b].map(|x| {
            module
                .f32_value(x)
                .is_some_and(|constant| constant > 0.0 && constant.is_finite())
        });
        let tested = if forms & ZERO_SIGN != 0 && !sign_dead {
            if bounded_a && bounded_b && unsigned_a && unsigned_b
                || positive_a && unsigned_b
                || positive_b && unsigned_a
            {
                return None;
            }
            if number_a {
                b
            } else if number_b {
                a
            } else {
                self.least_magnitude(a, b)
            }
        } else if bounded_a && bounded_b || number_a || number_b {
            return None;
        } else if bounded_a {
            a
        } else if bounded_b {
            b
        } else {
            self.least_magnitude(a, b)
        };
        Some(self.compare(Predicate::Oeq, tested, zero))
    }

    /// The smaller of the magnitudes of the floats `a` and `b`, a NaN
    /// passed over.
    fn least_magnitude(&mut self, a: dxil::Value, b: dxil::Value) -> dxil::Value {
        let [first, second] = [a, b].map(|x| self.float_unary(Operation::FAbs, x));
        self.float_binary(Operation::FMin, first, second)
    }

    /// Whether the floats `a` and `b` are one value: the same, or the bits
    /// of one dword taken as a float twice.
    fn same_float(&self, a: dxil::Value, b: dxil::Value) -> bool {
        let module = &self.out.module;
        a == b
            || module
                .bits_taken(a)
                .is_some_and(|bits| module.bits_taken(b) == Some(bits))
    }

    /// The float `x` as a half in a dword's low bits, rounded toward zero:
    /// the host's conversion, one step toward zero where it rounded away,
    /// which also makes an overflow the largest finite half.
    pub(super) fn toward_zero(&mut self, x: dxil::Value) -> dxil::Value {
        let half = self.narrowed(x);
        let back = self.widened(half);
        let [given, made] = [x, back].map(|value| self.float_unary(Operation::FAbs, value));
        let away = self.compare(Predicate::Ogt, made, given);
        let one = self.int(1);
        let lower = self.binary(Binary::Sub, half, one);
        self.select(away, lower, half)
    }

    /// The float `x` as a half in a dword's low bits, rounded to nearest,
    /// ties to even, whatever the host's conversion does: the half toward
    /// zero or the next one away, whichever is nearer, the next one where
    /// both are as near and the first is odd. Past the largest half the
    /// next one counts as 2^16, so 65520 and above become infinity.
    pub(super) fn nearest_half(&mut self, x: dxil::Value) -> dxil::Value {
        let lower = self.toward_zero(x);
        let one = self.int(1);
        let upper = self.binary(Binary::Add, lower, one);
        let [below, beyond] = [lower, upper].map(|half| {
            let wide = self.widened(half);
            self.float_unary(Operation::FAbs, wide)
        });
        let top = self.masked(upper, HALF_MAGNITUDE);
        let infinity = self.int(HALF_INFINITY);
        let overflows = self.compare(Predicate::Eq, top, infinity);
        let bound = self.float_constant(HALF_BOUND);
        let above = self.select(overflows, bound, beyond);
        let size = self.float_unary(Operation::FAbs, x);
        let under = self.binary(Binary::FSub, size, below);
        let over = self.binary(Binary::FSub, above, size);
        let nearer = self.compare(Predicate::Olt, over, under);
        let level = self.compare(Predicate::Oeq, over, under);
        let parity = self.masked(lower, 1);
        let zero = self.int(0);
        let odd = self.compare(Predicate::Ne, parity, zero);
        let tie = self.binary(Binary::And, level, odd);
        let up = self.binary(Binary::Or, nearer, tie);
        self.select(up, upper, lower)
    }

    /// The float `x` as a half in a dword's low bits, by the host's
    /// conversion.
    pub(super) fn narrowed(&mut self, x: dxil::Value) -> dxil::Value {
        let int = self.out.types.int;
        let float = self.out.types.float;
        let narrow = self
            .out
            .module
            .operation(Operation::LegacyF32ToF16, float, int, &[float]);
        self.out
            .module
            .call_operation(self.current, narrow, Operation::LegacyF32ToF16, &[x])
    }

    /// The half in the low bits of the dword `half`, widened exactly to a
    /// float.
    pub(super) fn widened(&mut self, half: dxil::Value) -> dxil::Value {
        let int = self.out.types.int;
        let float = self.out.types.float;
        let widen = self
            .out
            .module
            .operation(Operation::LegacyF16ToF32, float, float, &[int]);
        self.out
            .module
            .call_operation(self.current, widen, Operation::LegacyF16ToF32, &[half])
    }

    /// `v_div_scale_f32` of `op`'s value, denominator and numerator, the
    /// value scaled for the division and the lane's bit of the carry mask,
    /// with e an operand's exponent field: special when either exponent
    /// is all ones or either magnitude 0; a denominator tiny for e up to
    /// 23 and huge from 232; a numerator tiny for e up to 23, or where the
    /// denominator's e is 96 or more above it and not huge, and huge from
    /// 232. Unless special, the value is scaled by 2^64 when the operand
    /// it is, the denominator if it equals it, is tiny, and by 2^-64 when
    /// that one is huge; a zero gives a quiet NaN. The bit is, unless
    /// special, whether exactly one of the two is tiny or exactly one huge
    /// for the denominator, and whether the numerator is tiny otherwise.
    ///
    /// # Errors
    ///
    /// Returns why a source is missing.
    pub(super) fn divide_scale(
        &mut self,
        op: &Op,
    ) -> Result<(dxil::Value, dxil::Value), &'static str> {
        let value = self.float_source(op, 0)?;
        let denominator = self.float_source(op, 1)?;
        let numerator = self.float_source(op, 2)?;
        let [given, under, over] = [value, denominator, numerator].map(|x| self.bits_of(x));
        let [below, above] = [under, over].map(|bits| self.exponent(bits));
        let [flat_under, flat_over] = [under, over].map(|bits| self.is_zero(bits));
        let zeroed = self.binary(Binary::Or, flat_under, flat_over);
        let full = self.int(0xFF);
        let [wild_under, wild_over] = [below, above].map(|e| self.compare(Predicate::Eq, e, full));
        let wild = self.binary(Binary::Or, wild_under, wild_over);
        let special = self.binary(Binary::Or, wild, zeroed);
        let ordinary = self.not(special);
        let is_denominator = self.compare(Predicate::Eq, given, under);
        let [tiny, huge] = [TINY_EXPONENT, HUGE_EXPONENT].map(|bound| self.int(bound));
        let tiny_under = self.compare(Predicate::ULe, below, tiny);
        let huge_under = self.compare(Predicate::UGe, below, huge);
        let small_over = self.compare(Predicate::ULe, above, tiny);
        let huge_over = self.compare(Predicate::UGe, above, huge);
        let gap = self.binary(Binary::Sub, below, above);
        let least_gap = self.int(TINY_GAP);
        let far = self.compare(Predicate::SGe, gap, least_gap);
        let bounded = self.not(huge_under);
        let far_below = self.binary(Binary::And, far, bounded);
        let tiny_over = self.binary(Binary::Or, small_over, far_below);
        let wants_up = self.select(is_denominator, tiny_under, tiny_over);
        let wants_down = self.select(is_denominator, huge_under, huge_over);
        let up = self.binary(Binary::And, wants_up, ordinary);
        let down = self.binary(Binary::And, wants_down, ordinary);
        let tiny_one = self.binary(Binary::Xor, tiny_under, tiny_over);
        let huge_one = self.binary(Binary::Xor, huge_under, huge_over);
        let uneven = self.binary(Binary::Or, tiny_one, huge_one);
        let raw = self.select(is_denominator, uneven, wants_up);
        let flag = self.binary(Binary::And, raw, ordinary);
        let [raise, lower] = [SCALE_UP, SCALE_DOWN].map(|bits| self.float_constant(bits));
        let raised = self.binary(Binary::FMul, value, raise);
        let lowered = self.binary(Binary::FMul, value, lower);
        let kept = self.select(down, lowered, value);
        let scaled = self.select(up, raised, kept);
        let nan = self.float_constant(QUIET_NAN);
        Ok((self.select(zeroed, nan, scaled), flag))
    }

    /// `v_div_fmas_f32` of `op`: the host's multiply-add of its sources,
    /// scaled where the lane boolean of VCC holds by 2^64 when the third
    /// source's exponent field is 128 or more, else by 2^-64.
    ///
    /// # Errors
    ///
    /// Returns why a source or VCC's lane boolean is missing.
    pub(super) fn divide_fused(&mut self, op: &Op) -> Made {
        let a = self.float_source(op, 0)?;
        let b = self.float_source(op, 1)?;
        let c = self.float_source(op, 2)?;
        let set = self.mask_lane(
            op,
            Field::Scalar {
                code: VCC,
                dwords: 1,
            },
        )?;
        let made = self.mad(a, b, c);
        let bits = self.bits_of(c);
        let exponent = self.exponent(bits);
        let from = self.int(SCALE_FROM);
        let large = self.compare(Predicate::UGe, exponent, from);
        let [raise, lower] = [SCALE_UP, SCALE_DOWN].map(|bits| self.float_constant(bits));
        let factor = self.select(large, raise, lower);
        let scaled = self.binary(Binary::FMul, made, factor);
        Ok(self.select(set, scaled, made))
    }

    /// `v_div_fixup_f32` of `quotient`, `denominator` and `numerator`, the
    /// sign the operands' signs differing, later cases first: a NaN
    /// numerator, quieted; a NaN denominator, quieted; both zeros or both
    /// infinities, -NaN; an infinite numerator, a zero denominator or a NaN
    /// quotient, infinity of the sign; a zero numerator or an infinite
    /// denominator, zero of the sign; else the quotient's magnitude with
    /// the sign.
    pub(super) fn divide_fixup(
        &mut self,
        quotient: dxil::Value,
        denominator: dxil::Value,
        numerator: dxil::Value,
    ) -> dxil::Value {
        let [q, d, n] = [quotient, denominator, numerator].map(|x| self.bits_of(x));
        let crossed = self.binary(Binary::Xor, n, d);
        let sign = self.masked(crossed, NEGATIVE_ZERO);
        let [q_size, d_size, n_size] = [q, d, n].map(|bits| self.masked(bits, MAGNITUDE));
        let infinity = self.int(INFINITY);
        let [q_nan, d_nan, n_nan] =
            [q_size, d_size, n_size].map(|size| self.compare(Predicate::UGt, size, infinity));
        let [d_infinite, n_infinite] =
            [d_size, n_size].map(|size| self.compare(Predicate::Eq, size, infinity));
        let [d_zero, n_zero] = [d, n].map(|bits| self.is_zero(bits));
        let infinities = self.binary(Binary::And, n_infinite, d_infinite);
        let zeros = self.binary(Binary::And, n_zero, d_zero);
        let invalid = self.binary(Binary::Or, infinities, zeros);
        let overflowing = self.binary(Binary::Or, n_infinite, d_zero);
        let to_infinity = self.binary(Binary::Or, overflowing, q_nan);
        let to_zero = self.binary(Binary::Or, d_infinite, n_zero);
        let signed = self.binary(Binary::Or, sign, q_size);
        let signed_infinity = self.binary(Binary::Or, sign, infinity);
        let [quiet_n, quiet_d] = [n, d].map(|bits| self.bit_or(bits, QUIET));
        let invalid_nan = self.int(INVALID_NAN);
        let made = self.select(to_zero, sign, signed);
        let made = self.select(to_infinity, signed_infinity, made);
        let made = self.select(invalid, invalid_nan, made);
        let made = self.select(d_nan, quiet_d, made);
        let made = self.select(n_nan, quiet_n, made);
        self.float_of(made)
    }

    /// The exponent field of the float bits `bits`.
    fn exponent(&mut self, bits: dxil::Value) -> dxil::Value {
        let place = self.int(23);
        let shifted = self.binary(Binary::LShr, bits, place);
        self.masked(shifted, 0xFF)
    }

    /// Whether the float bits `bits` are a zero of either sign.
    fn is_zero(&mut self, bits: dxil::Value) -> dxil::Value {
        let magnitude = self.masked(bits, MAGNITUDE);
        let zero = self.int(0);
        self.compare(Predicate::Eq, magnitude, zero)
    }

    /// `x | bits`.
    fn bit_or(&mut self, x: dxil::Value, bits: u32) -> dxil::Value {
        let bits = self.int(bits);
        self.binary(Binary::Or, x, bits)
    }
}
