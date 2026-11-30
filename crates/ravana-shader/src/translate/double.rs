//! 64-bit float arithmetic. The console keeps one rounding mode for 64- and
//! 16-bit floats, so the mode the program sets for 16-bit floats rounds
//! doubles too. Sums are rounded once from their exact values in every
//! mode: the PC's sum to nearest, stepped as the exact error of that sum
//! says. Doubles keep their denormals, on the console as on the PC.

use super::half::{DOWN, NEAREST, UP};
use super::{Refusal, Translator};
use crate::dxil::{Binary, Cast, Predicate, Value};

/// The sign bit of a double.
const SIGN: u64 = 1 << 63;

/// The bits of the largest finite double.
const LARGEST: u64 = 0x7FEF_FFFF_FFFF_FFFF;

/// The bits of positive infinity.
const INFINITY: u64 = 0x7FF0_0000_0000_0000;

impl Translator<'_> {
    /// The 64-bit float operations on `arguments`, doubles as `i64` bits;
    /// `None` for other opcodes.
    pub(super) fn compute_double(
        &mut self,
        name: &str,
        arguments: &[Value],
    ) -> Result<Option<Value>, Refusal> {
        let argument = |index: usize| {
            arguments
                .get(index)
                .copied()
                .ok_or(Refusal::Opcode("a 64-bit float operation"))
        };
        Ok(Some(match name {
            "v_add_f64" => self.double_sum(argument(0)?, argument(1)?)?,
            "v_cvt_f32_f64" => self.double_narrowed(argument(0)?)?,
            _ => return Ok(None),
        }))
    }

    /// The sum of the doubles of `i64` bits `a` and `b` as `i64` bits,
    /// rounded once from its exact value as the program's mode says: the
    /// sum to nearest, stepped up, down or toward zero where the exact error
    /// of that sum lies on that side, and held at the largest double where
    /// it overflowed on the other. An exact zero sum is -0 rounding down
    /// unless both addends are +0, as IEEE 754 has it.
    fn double_sum(&mut self, a: Value, b: Value) -> Result<Value, Refusal> {
        let mode = self.round16.ok_or(Refusal::Feature(
            "64-bit float rounding in a mode not known here",
        ))?;
        let (double, long) = (self.types.double, self.types.long);
        let x = self.cast(Cast::Bitcast, a, double);
        let y = self.cast(Cast::Bitcast, b, double);
        let sum = self.binary(Binary::FAdd, x, y);
        let sum_bits = self.cast(Cast::Bitcast, sum, long);
        if mode == NEAREST {
            return Ok(sum_bits);
        }
        let y_part = self.binary(Binary::FSub, sum, x);
        let x_part = self.binary(Binary::FSub, sum, y_part);
        let x_error = self.binary(Binary::FSub, x, x_part);
        let y_error = self.binary(Binary::FSub, y, y_part);
        let error = self.binary(Binary::FAdd, x_error, y_error);
        let zero = self.module.f64(0);
        let none = self.long(0);
        let negative = self.compare(Predicate::SLt, sum_bits, none);
        let one = self.long(1);
        let minus_one = self.long(u64::MAX);
        let (step, delta) = match mode {
            UP => (
                self.compare(Predicate::Ogt, error, zero),
                self.select(negative, minus_one, one),
            ),
            DOWN => (
                self.compare(Predicate::Olt, error, zero),
                self.select(negative, one, minus_one),
            ),
            _ => {
                let inexact = self.compare(Predicate::One, error, zero);
                let error_bits = self.cast(Cast::Bitcast, error, long);
                let signs = self.binary(Binary::Xor, sum_bits, error_bits);
                let below = self.compare(Predicate::SLt, signs, none);
                (self.binary(Binary::And, inexact, below), minus_one)
            }
        };
        let stepped = self.binary(Binary::Add, sum_bits, delta);
        let rounded = self.select(step, stepped, sum_bits);
        let overflowed = self.overflowed(sum_bits, a, b);
        let sign = self.long(SIGN);
        let sign_bit = self.binary(Binary::And, sum_bits, sign);
        let largest = self.long(LARGEST);
        let largest = self.binary(Binary::Or, sign_bit, largest);
        let held = match mode {
            UP => self.select(negative, largest, sum_bits),
            DOWN => self.select(negative, sum_bits, largest),
            _ => largest,
        };
        let rounded = self.select(overflowed, held, rounded);
        if mode != DOWN {
            return Ok(rounded);
        }
        let is_zero = self.compare(Predicate::Oeq, sum, zero);
        let either = self.binary(Binary::Or, a, b);
        let signed_zero = self.binary(Binary::And, either, sign);
        Ok(self.select(is_zero, signed_zero, rounded))
    }

    /// Whether the sum of `i64` bits `sum` of the doubles of bits `a` and
    /// `b` overflowed: it is infinite and they are not.
    fn overflowed(&mut self, sum: Value, a: Value, b: Value) -> Value {
        let magnitude_mask = self.long(!SIGN);
        let limit = self.long(INFINITY);
        let [sum, a, b] = [sum, a, b].map(|bits| self.binary(Binary::And, bits, magnitude_mask));
        let unbounded = self.compare(Predicate::Eq, sum, limit);
        let a_finite = self.compare(Predicate::ULt, a, limit);
        let b_finite = self.compare(Predicate::ULt, b, limit);
        let finite = self.binary(Binary::And, a_finite, b_finite);
        self.binary(Binary::And, unbounded, finite)
    }

    /// The double of `i64` bits `a` as a float's `i32` bits, rounded to
    /// nearest, a denormal result flushed to a zero of its sign as the
    /// console's 32-bit mode flushes it. Which mode field rounds this
    /// conversion is unclear, so it is refused unless both round to nearest.
    fn double_narrowed(&mut self, a: Value) -> Result<Value, Refusal> {
        if self.round16 != Some(NEAREST) {
            return Err(Refusal::Feature(
                "64-bit float conversions rounding other than to nearest",
            ));
        }
        let (double, float) = (self.types.double, self.types.float);
        let x = self.cast(Cast::Bitcast, a, double);
        let narrowed = self.cast(Cast::FpTrunc, x, float);
        let bits = self.float_bits(narrowed);
        let exponent_mask = self.int(0x7F80_0000);
        let exponent = self.binary(Binary::And, bits, exponent_mask);
        let zero = self.int(0);
        let tiny = self.compare(Predicate::Eq, exponent, zero);
        let sign = self.int(0x8000_0000);
        let signed_zero = self.binary(Binary::And, bits, sign);
        Ok(self.select(tiny, signed_zero, bits))
    }
}

#[cfg(test)]
mod tests {
    use crate::signature::Signatures;
    use crate::translate::run::{
        BASE, LITERAL, SLOT, check_slots, compute, inline, rounding, run, slot_prologue, sopc,
        sopp, store_slot, v, vop1, vop3,
    };
    use crate::translate::{Refusal, translate};

    /// 1.0.
    const ONE: u64 = 0x3FF0_0000_0000_0000;

    /// -1.0.
    const MINUS_ONE: u64 = 0xBFF0_0000_0000_0000;

    /// The largest finite double.
    const MAX: u64 = 0x7FEF_FFFF_FFFF_FFFF;

    /// Positive infinity.
    const INFINITY: u64 = 0x7FF0_0000_0000_0000;

    /// -0.
    const MINUS_ZERO: u64 = 0x8000_0000_0000_0000;

    /// Pairs of doubles and their sums rounded to nearest, up, down and
    /// toward zero: ties and values just off them, sums past the largest
    /// double, exact zeros of every sign, denormals, and sums whose small
    /// part a rounded sum loses.
    const SUMS: [(u64, u64, [u64; 4]); 17] = [
        (ONE, 0x3CA0_0000_0000_0000, [ONE, ONE + 1, ONE, ONE]),
        (ONE, 0x3CA0_0000_0000_0001, [ONE + 1, ONE + 1, ONE, ONE]),
        (ONE, 0xBC90_0000_0000_0000, [ONE, ONE, ONE - 1, ONE - 1]),
        (
            0x43B0_0000_0000_0000,
            0x3C30_0000_0000_0000,
            [
                0x43B0_0000_0000_0000,
                0x43B0_0000_0000_0001,
                0x43B0_0000_0000_0000,
                0x43B0_0000_0000_0000,
            ],
        ),
        (
            0xC3B0_0000_0000_0000,
            0x3C30_0000_0000_0000,
            [
                0xC3B0_0000_0000_0000,
                0xC3AF_FFFF_FFFF_FFFF,
                0xC3B0_0000_0000_0000,
                0xC3AF_FFFF_FFFF_FFFF,
            ],
        ),
        (MAX, MAX, [INFINITY, INFINITY, MAX, MAX]),
        (
            MAX | MINUS_ZERO,
            MAX | MINUS_ZERO,
            [
                INFINITY | MINUS_ZERO,
                MAX | MINUS_ZERO,
                INFINITY | MINUS_ZERO,
                MAX | MINUS_ZERO,
            ],
        ),
        (MAX, 0x7C90_0000_0000_0000, [INFINITY, INFINITY, MAX, MAX]),
        (MAX, 0x7C80_0000_0000_0000, [MAX, INFINITY, MAX, MAX]),
        (ONE, MINUS_ONE, [0, 0, MINUS_ZERO, 0]),
        (0, MINUS_ZERO, [0, 0, MINUS_ZERO, 0]),
        (MINUS_ZERO, MINUS_ZERO, [MINUS_ZERO; 4]),
        (1, 1, [2; 4]),
        (
            0x0010_0000_0000_0000,
            MINUS_ZERO | 1,
            [0x000F_FFFF_FFFF_FFFF; 4],
        ),
        (ONE, 1, [ONE, ONE + 1, ONE, ONE]),
        (
            MINUS_ONE,
            MINUS_ZERO | 1,
            [MINUS_ONE, MINUS_ONE, MINUS_ONE + 1, MINUS_ONE],
        ),
        (INFINITY, ONE, [INFINITY; 4]),
    ];

    /// The low dword of `value`.
    fn low(value: u64) -> u32 {
        u32::try_from(value & 0xFFFF_FFFF).unwrap()
    }

    /// The high dword of `value`.
    fn high(value: u64) -> u32 {
        u32::try_from(value >> 32).unwrap()
    }

    /// The slots holding the low and high dwords of `values(lane)`.
    fn dwords(values: impl Fn(usize) -> u64) -> [[u32; SLOT]; 2] {
        [
            std::array::from_fn(|lane| low(values(lane))),
            std::array::from_fn(|lane| high(values(lane))),
        ]
    }

    /// Sums of doubles round once from their exact values in every
    /// rounding mode, exact zeros signed as IEEE 754 says.
    #[test]
    fn adds_doubles_in_every_mode() {
        let case = |lane: usize| SUMS[lane % SUMS.len()];
        let [a_low, a_high] = dwords(|lane| case(lane).0);
        let [b_low, b_high] = dwords(|lane| case(lane).1);
        let mut words = slot_prologue(4);
        for mode in 0..4 {
            words.extend(rounding(mode));
            words.extend(vop3("v_add_f64", 16 + 2 * mode, [v(1), v(3), 0], 0));
        }
        words.extend(rounding(0));
        for register in 16..24 {
            words.extend(store_slot(register, register - 12));
        }
        let expected = |lane: usize, slot: usize| {
            let sum = case(lane).2[slot / 2];
            if slot.is_multiple_of(2) {
                low(sum)
            } else {
                high(sum)
            }
        };
        let results: Vec<Box<dyn Fn(usize) -> u32>> = (0..8)
            .map(|slot| Box::new(move |lane| expected(lane, slot)) as Box<dyn Fn(usize) -> u32>)
            .collect();
        let results: Vec<&dyn Fn(usize) -> u32> = results.iter().map(AsRef::as_ref).collect();
        check_slots(words, &[a_low, a_high, b_low, b_high], &[], &results);
    }

    /// Doubles take their sources' modifiers, scalar pairs, constants as
    /// the console reads them, 1 / (2π) truncated, and literals as their
    /// high dwords.
    #[test]
    fn reads_double_sources() {
        let values: [u64; 4] = [ONE, 0x4049_0000_0000_0000, MINUS_ONE, 0x3FB9_9999_9999_999A];
        let [a_low, a_high] = dwords(|lane| values[lane % values.len()]);
        let scalar = 0x4000_0000_0000_0000_u64;
        let modified = |words: [u32; 2], absolute: u32, negate: u32| {
            [words[0] | absolute << 8, words[1] | negate << 29]
        };
        let mut words = slot_prologue(2);
        words.extend(modified(vop3("v_add_f64", 16, [v(1), 2, 0], 0), 0b01, 0b10));
        words.extend(vop3("v_add_f64", 18, [248, inline(0), 0], 0));
        words.extend(vop3("v_add_f64", 20, [240, 242, 0], 0));
        words.extend(vop3("v_add_f64", 22, [LITERAL, v(1), 0], 0));
        words.push(0x4049_0000);
        words.extend(modified(
            vop3("v_add_f64", 24, [v(1), v(1), 0], 0),
            0b10,
            0b01,
        ));
        for register in 16..26 {
            words.extend(store_slot(register, register - 14));
        }
        let float = |bits: u64| f64::from_bits(bits);
        let sum = |lane: usize, which: usize| -> u64 {
            let a = float(values[lane % values.len()]);
            match which {
                0 => (a.abs() - float(scalar)).to_bits(),
                1 => 0x3FC4_5F30_6DC9_C882,
                2 => 1.5_f64.to_bits(),
                3 => (50.0 + a).to_bits(),
                _ => (-a + a.abs()).to_bits(),
            }
        };
        let results: Vec<Box<dyn Fn(usize) -> u32>> = (0..10)
            .map(|slot| {
                Box::new(move |lane| {
                    let value = sum(lane, slot / 2);
                    if slot.is_multiple_of(2) {
                        low(value)
                    } else {
                        high(value)
                    }
                }) as Box<dyn Fn(usize) -> u32>
            })
            .collect();
        let results: Vec<&dyn Fn(usize) -> u32> = results.iter().map(AsRef::as_ref).collect();
        check_slots(
            words,
            &[a_low, a_high],
            &[low(scalar), high(scalar)],
            &results,
        );
    }

    /// Doubles and floats: the double of each lane, and its float rounded
    /// to nearest with denormals flushed to zeros of their sign.
    const NARROWED: [(u64, u32); 16] = [
        (ONE, 0x3F80_0000),
        (0x3FF0_0000_1000_0000, 0x3F80_0000),
        (0x3FF0_0000_1000_1000, 0x3F80_0001),
        (0x3FF0_0000_3000_0000, 0x3F80_0002),
        (MAX, 0x7F80_0000),
        (MAX | MINUS_ZERO, 0xFF80_0000),
        (0x47EF_FFFF_E000_0000, 0x7F7F_FFFF),
        (0x47EF_FFFF_F000_0000, 0x7F80_0000),
        (0x47EF_FFFF_EFFF_FFFF, 0x7F7F_FFFF),
        (0x37A1_6C26_2777_579C, 0),
        (0xB7A1_6C26_2777_579C, 0x8000_0000),
        (0x3810_0000_0000_0000, 0x0080_0000),
        (1, 0),
        (MINUS_ZERO, 0x8000_0000),
        (INFINITY, 0x7F80_0000),
        (0x3FB9_9999_9999_999A, 0x3DCC_CCCD),
    ];

    /// Doubles narrow to floats rounding to nearest, ties to even, past the
    /// largest float to infinity, denormal results flushed to zeros of
    /// their sign; the long form takes modifiers.
    #[test]
    fn narrows_doubles_to_floats() {
        let case = |lane: usize| NARROWED[lane % NARROWED.len()];
        let [a_low, a_high] = dwords(|lane| case(lane).0);
        let mut words = slot_prologue(2);
        words.push(vop1("v_cvt_f32_f64", 16, v(1)));
        let long = vop3("v_cvt_f32_f64", 17, [v(1), 0, 0], 0);
        words.extend([long[0], long[1] | 1 << 29]);
        words.extend(store_slot(16, 2));
        words.extend(store_slot(17, 3));
        check_slots(
            words,
            &[a_low, a_high],
            &[],
            &[&|lane| case(lane).1, &|lane| case(lane).1 ^ 0x8000_0000],
        );
    }

    /// Whether the double of `low` and `high` dwords is a NaN.
    fn is_nan(low: u32, high: u32) -> bool {
        high & 0x7FF0_0000 == 0x7FF0_0000 && (high & 0x000F_FFFF != 0 || low != 0)
    }

    /// Sums with NaNs, and of infinities of both signs, give NaNs in every
    /// rounding mode, and so does narrowing a NaN.
    #[test]
    fn keeps_double_nans() {
        let pairs: [(u64, u64); 4] = [
            (0x7FF8_0000_0000_0000, ONE),
            (ONE, 0xFFF0_0000_0000_0001),
            (INFINITY, INFINITY | MINUS_ZERO),
            (0x7FF0_0000_0000_0001, MINUS_ONE),
        ];
        let [a_low, a_high] = dwords(|lane| pairs[lane % pairs.len()].0);
        let [b_low, b_high] = dwords(|lane| pairs[lane % pairs.len()].1);
        let mut words = slot_prologue(4);
        for mode in 0..4 {
            words.extend(rounding(mode));
            words.extend(vop3("v_add_f64", 16 + 2 * mode, [v(1), v(3), 0], 0));
        }
        words.extend(rounding(0));
        words.push(vop1("v_cvt_f32_f64", 24, v(1)));
        for register in 16..25 {
            words.extend(store_slot(register, register - 12));
        }
        words.push(sopp("s_endpgm", 0));
        let mut memory = [a_low, a_high, b_low, b_high].concat();
        memory.resize(13 * SLOT, 0);
        for lanes in [32_usize, 64] {
            let program = compute(&words, lanes == 64, u32::try_from(lanes).unwrap(), 0);
            let Some(results) = run(&program, 1, &[BASE, 0], &memory) else {
                return;
            };
            for lane in 0..lanes {
                for mode in 0..4 {
                    let at = (4 + 2 * mode) * SLOT + lane;
                    assert!(
                        is_nan(results[at], results[at + SLOT]),
                        "mode {mode}, lane {lane}"
                    );
                }
                let narrowed = results[12 * SLOT + lane];
                let a = pairs[lane % pairs.len()].0;
                if is_nan(low(a), high(a)) {
                    assert!(
                        narrowed & 0x7F80_0000 == 0x7F80_0000 && narrowed & 0x007F_FFFF != 0,
                        "narrowed, lane {lane}: {narrowed:#x}"
                    );
                }
            }
        }
    }

    /// Output modifiers on doubles, narrowing in another mode, and sums in
    /// a mode not known are refused.
    #[test]
    fn refuses_unclear_doubles() {
        let clamped = vop3("v_add_f64", 2, [v(4), v(6), 0], 0);
        let scaled = vop3("v_add_f64", 2, [v(4), v(6), 0], 0);
        let mut unknown = rounding(3).to_vec();
        unknown.extend([sopc("s_cmp_eq_u32", 2, 3), sopp("s_cbranch_scc1", 2)]);
        unknown.extend(rounding(0));
        unknown.extend(vop3("v_add_f64", 2, [v(4), v(6), 0], 0));
        let mut toward = rounding(3).to_vec();
        toward.push(vop1("v_cvt_f32_f64", 2, v(4)));
        let cases: [(Vec<u32>, &str); 4] = [
            (
                vec![clamped[0] | 1 << 15, clamped[1]],
                "output modifiers outside 32-bit floats",
            ),
            (
                vec![scaled[0], scaled[1] | 1 << 27],
                "output modifiers outside 32-bit floats",
            ),
            (unknown, "64-bit float rounding in a mode not known here"),
            (
                toward,
                "64-bit float conversions rounding other than to nearest",
            ),
        ];
        for (mut words, why) in cases {
            words.push(sopp("s_endpgm", 0));
            assert_eq!(
                translate(&compute(&words, true, 64, 0), &Signatures::default()).err(),
                Some(Refusal::Feature(why)),
                "{why}"
            );
        }
    }
}
