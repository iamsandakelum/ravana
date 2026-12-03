//! The vector compares: the lane's bit of the mask a compare writes, made
//! from sources read as floats, halves or integers of 16, 32 or 64 bits;
//! the mask's dwords themselves are missing as numbers. `v_cmpx` writes
//! EXEC, whose lanes the lane form keeps. A class test reads its source's
//! bits, the modifiers taken on the sign, and picks the bit of the second
//! source that the source's class numbers.

use super::attempt::{Attempt, Form};
use super::double::WIDE_SDWA;
use super::flow::MASK_AS_DATA;
use super::scalar::field;
use super::vector::{INTEGER_MODIFIERS, as_integer};
use crate::dxil::{self, Binary, Predicate};
use crate::front::ir::Op;
use crate::isa::fields::{EXEC, Field, NULL};

/// What a comparison tests of its two operands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Test {
    /// Nothing: false in every lane.
    Never,
    /// Anything: true in every lane.
    Always,
    /// The predicate.
    Holds(Predicate),
    /// Ordered and unequal: below or above.
    Apart,
}

/// How wide a compare's integers are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Size {
    /// 16 bits, from a dword's half.
    Short,
    /// 32 bits.
    Word,
    /// 64 bits, from a pair.
    Pair,
}

/// What a compare compares, by its name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Compare {
    /// The class of a float, or of a half, against a mask of classes.
    Class {
        /// Whether the source is a half.
        half: bool,
    },
    /// Two floats, or two halves widened.
    Float {
        /// Whether the sources are halves.
        half: bool,
        /// What is tested.
        test: Test,
    },
    /// Two integers.
    Integer {
        /// How wide they are.
        size: Size,
        /// Whether they are signed.
        signed: bool,
        /// What is tested.
        test: Test,
    },
}

/// Where a float's or half's fields lie in its bits.
#[derive(Debug, Clone, Copy)]
struct Layout {
    /// The width of the mantissa.
    mantissa_bits: u32,
    /// The exponent field, all ones.
    exponent: u32,
    /// The bit that makes a NaN quiet.
    quiet: u32,
    /// The sign bit.
    sign: u32,
}

/// A float's fields.
const FLOAT: Layout = Layout {
    mantissa_bits: 23,
    exponent: 0xFF,
    quiet: 0x0040_0000,
    sign: 0x8000_0000,
};

/// A half's fields.
const HALF: Layout = Layout {
    mantissa_bits: 10,
    exponent: 0x1F,
    quiet: 0x0200,
    sign: 0x8000,
};

/// The class numbers of +0, a positive subnormal, a positive normal number
/// and +infinity; a negative one's is 11 less its positive's.
const CLASSES: [u32; 4] = [6, 7, 8, 9];

/// What 11 less a positive class's number gives the negative's.
const MIRROR: u32 = 11;

impl Compare {
    /// What the compare `name` is, if the table takes it.
    fn of(name: &str) -> Option<Self> {
        let rest = name
            .strip_prefix("v_cmpx_")
            .or_else(|| name.strip_prefix("v_cmp_"))?;
        let (test, kind) = rest.rsplit_once('_')?;
        Some(match kind {
            "f32" | "f16" if test == "class" => Self::Class {
                half: kind == "f16",
            },
            "f32" | "f16" => Self::Float {
                half: kind == "f16",
                test: float_test(test)?,
            },
            _ => {
                let (size, signed) = match kind {
                    "u16" => (Size::Short, false),
                    "i16" => (Size::Short, true),
                    "u32" => (Size::Word, false),
                    "i32" => (Size::Word, true),
                    "u64" => (Size::Pair, false),
                    "i64" => (Size::Pair, true),
                    _ => return None,
                };
                Self::Integer {
                    size,
                    signed,
                    test: integer_test(test, signed)?,
                }
            }
        })
    }
}

impl Attempt<'_> {
    /// Lowers `op` if it is a vector compare: the lane's bit of the mask it
    /// writes, every dword it writes missing as a number. A waterfall
    /// loop's compare holds in every lane, as each lane's descriptor is its
    /// own: the loop runs once.
    ///
    /// # Errors
    ///
    /// Returns why a source is missing, refuses modifiers or SDWA a source
    /// cannot take, and refuses a compare the table does not take by its
    /// name.
    pub(super) fn compare_lanes(
        &mut self,
        op: &Op,
        name: &'static str,
    ) -> Option<Result<(), &'static str>> {
        if !name.starts_with("v_cmp") {
            return None;
        }
        if self.trace.waterfall.compares.contains(&self.site) {
            let every = self.out.module.bool(true);
            self.mask_written(op, name, every);
            return Some(Ok(()));
        }
        let Some(compare) = Compare::of(name) else {
            return Some(Err(name));
        };
        Some(
            self.compared(op, compare)
                .map(|bit| self.mask_written(op, name, bit)),
        )
    }

    /// The lane's bit of the compare `op`, the comparison `compare`.
    ///
    /// # Errors
    ///
    /// As [`Attempt::compare_lanes`].
    fn compared(&mut self, op: &Op, compare: Compare) -> Result<dxil::Value, &'static str> {
        match compare {
            Compare::Class { half } => self.class_test(op, half),
            Compare::Float { test, .. } | Compare::Integer { test, .. }
                if matches!(test, Test::Never | Test::Always) =>
            {
                Ok(self.out.module.bool(test == Test::Always))
            }
            Compare::Float { half, test } => {
                let [a, b] = if half {
                    [
                        self.half_float_source(op, 0)?,
                        self.half_float_source(op, 1)?,
                    ]
                } else {
                    [self.float_source(op, 0)?, self.float_source(op, 1)?]
                };
                Ok(self.tested(test, a, b))
            }
            Compare::Integer {
                size: Size::Pair,
                signed,
                test,
            } => self.pair_test(op, signed, test),
            Compare::Integer {
                size: Size::Short,
                signed,
                test,
            } => {
                let modifiers = op.fields.modifiers;
                if modifiers.abs | modifiers.neg != 0 {
                    return Err(INTEGER_MODIFIERS);
                }
                let mut sources = [self.half_source(op, 0)?, self.half_source(op, 1)?];
                if signed {
                    sources = sources.map(|short| self.short_signed(short));
                }
                Ok(self.tested(test, sources[0], sources[1]))
            }
            Compare::Integer {
                size: Size::Word,
                test,
                ..
            } => {
                let a = self.integer_source(op, 0)?;
                let b = self.integer_source(op, 1)?;
                Ok(self.tested(test, a, b))
            }
        }
    }

    /// Whether `a` and `b` pass `test`.
    fn tested(&mut self, test: Test, a: dxil::Value, b: dxil::Value) -> dxil::Value {
        match test {
            Test::Never | Test::Always => self.out.module.bool(test == Test::Always),
            Test::Holds(predicate) => self.compare(predicate, a, b),
            Test::Apart => {
                let below = self.compare(Predicate::Olt, a, b);
                let above = self.compare(Predicate::Ogt, a, b);
                self.binary(Binary::Or, below, above)
            }
        }
    }

    /// Whether sources 0 and 1 of `op`, 64-bit integers, signed or not,
    /// pass `test`: by their high dwords, and by their low dwords unsigned
    /// where the high ones are equal.
    ///
    /// # Errors
    ///
    /// Refuses SDWA and modifiers, and returns why a source is missing.
    fn pair_test(
        &mut self,
        op: &Op,
        signed: bool,
        test: Test,
    ) -> Result<dxil::Value, &'static str> {
        let modifiers = op.fields.modifiers;
        if modifiers.sdwa.is_some() {
            return Err(WIDE_SDWA);
        }
        if modifiers.abs | modifiers.neg != 0 {
            return Err(INTEGER_MODIFIERS);
        }
        let [a_low, a_high] = self.pair(op, field(op, 0)?, signed)?;
        let [b_low, b_high] = self.pair(op, field(op, 1)?, signed)?;
        let same = self.compare(Predicate::Eq, a_high, b_high);
        let Test::Holds(predicate) = test else {
            return Ok(self.tested(test, a_low, b_low));
        };
        if let Some((high, low)) = ordered(predicate) {
            let beyond = self.compare(high, a_high, b_high);
            let lower = self.compare(low, a_low, b_low);
            let tied = self.binary(Binary::And, same, lower);
            return Ok(self.binary(Binary::Or, beyond, tied));
        }
        let low = self.compare(Predicate::Eq, a_low, b_low);
        let equal = self.binary(Binary::And, same, low);
        Ok(if predicate == Predicate::Eq {
            equal
        } else {
            self.not(equal)
        })
    }

    /// Whether the class of source 0 of `op`, a half when `half`, else a
    /// float, its absolute value and negation taken on its sign, is among
    /// those source 1 sets the bits of.
    ///
    /// # Errors
    ///
    /// Refuses modifiers on source 1, and returns why a source is missing.
    fn class_test(&mut self, op: &Op, half: bool) -> Result<dxil::Value, &'static str> {
        let (bits, layout) = if half {
            let short = self.half_source(op, 0)?;
            (self.half_signs(op, short, 0), HALF)
        } else {
            let word = self.selected_source(op, 0)?;
            (self.word_signs(op, word), FLOAT)
        };
        as_integer(op.fields.modifiers, 1)?;
        let mask = self.selected_source(op, 1)?;
        let index = self.class_index(bits, layout);
        let picked = self.binary(Binary::LShr, mask, index);
        let set = self.masked(picked, 1);
        let zero = self.int(0);
        Ok(self.compare(Predicate::Ne, set, zero))
    }

    /// The float bits `word` of source 0 of `op`, its absolute value, then
    /// negated, as the modifiers say, on the sign bit.
    fn word_signs(&mut self, op: &Op, word: dxil::Value) -> dxil::Value {
        let modifiers = op.fields.modifiers;
        let size = if modifiers.abs & 1 == 0 {
            word
        } else {
            self.masked(word, !FLOAT.sign)
        };
        if modifiers.neg & 1 == 0 {
            return size;
        }
        let sign = self.int(FLOAT.sign);
        self.binary(Binary::Xor, size, sign)
    }

    /// The class number of the float or half `bits` whose fields `layout`
    /// places, as `v_cmp_class` numbers classes: 0 a signalling NaN, 1 a
    /// quiet one, 2 to 5 -infinity, a negative normal number, a negative
    /// subnormal one and -0, then 6 to 9 their positive forms in reverse.
    fn class_index(&mut self, bits: dxil::Value, layout: Layout) -> dxil::Value {
        let zero = self.int(0);
        let width = self.int(layout.mantissa_bits);
        let shifted = self.binary(Binary::LShr, bits, width);
        let exponent = self.masked(shifted, layout.exponent);
        let mantissa = self.masked(bits, (1 << layout.mantissa_bits) - 1);
        let flat = self.compare(Predicate::Eq, exponent, zero);
        let ones = self.int(layout.exponent);
        let top = self.compare(Predicate::Eq, exponent, ones);
        let empty = self.compare(Predicate::Eq, mantissa, zero);
        let [nought, subnormal, normal, infinite] = CLASSES.map(|class| self.int(class));
        let tiny = self.select(empty, nought, subnormal);
        let finite = self.select(flat, tiny, normal);
        let positive = self.select(top, infinite, finite);
        let mirror = self.int(MIRROR);
        let mirrored = self.binary(Binary::Sub, mirror, positive);
        let sign = self.masked(bits, layout.sign);
        let negative = self.compare(Predicate::Ne, sign, zero);
        let signed = self.select(negative, mirrored, positive);
        let quiet_bit = self.masked(bits, layout.quiet);
        let quiet = self.compare(Predicate::Ne, quiet_bit, zero);
        let nan_class = self.widen(quiet);
        let payload = self.not(empty);
        let nan = self.binary(Binary::And, top, payload);
        self.select(nan, nan_class, signed)
    }

    /// Records `bit` as the lane's bit of the mask `op` writes, EXEC for
    /// `v_cmpx` and else its destination, and each dword it writes as
    /// missing as a number.
    fn mask_written(&mut self, op: &Op, name: &str, bit: dxil::Value) {
        let first = if name.starts_with("v_cmpx") {
            Some(u16::from(EXEC))
        } else {
            match op.fields.destination {
                Some(Field::Scalar { code, .. }) if code != NULL => Some(u16::from(code)),
                _ => None,
            }
        };
        for &(register, value) in &op.writes {
            self.set(value, Form::Missing(MASK_AS_DATA));
            if Some(register.0) == first {
                self.lane_bits.insert(value, bit);
            }
        }
    }
}

/// The test of a float compare named `test`.
fn float_test(test: &str) -> Option<Test> {
    Some(match test {
        "f" => Test::Never,
        "lt" => Test::Holds(Predicate::Olt),
        "eq" => Test::Holds(Predicate::Oeq),
        "le" => Test::Holds(Predicate::Ole),
        "gt" => Test::Holds(Predicate::Ogt),
        "lg" => Test::Apart,
        "ge" => Test::Holds(Predicate::Oge),
        "o" => Test::Holds(Predicate::Ord),
        "u" => Test::Holds(Predicate::Uno),
        "nge" => Test::Holds(Predicate::Ult),
        "nlg" => Test::Holds(Predicate::Ueq),
        "ngt" => Test::Holds(Predicate::Ule),
        "nle" => Test::Holds(Predicate::Ugt),
        "neq" => Test::Holds(Predicate::Une),
        "nlt" => Test::Holds(Predicate::Uge),
        "tru" => Test::Always,
        _ => return None,
    })
}

/// The test of an integer compare named `test`, signed or not.
fn integer_test(test: &str, signed: bool) -> Option<Test> {
    Some(Test::Holds(match (test, signed) {
        ("f", _) => return Some(Test::Never),
        ("t", _) => return Some(Test::Always),
        ("eq", _) => Predicate::Eq,
        ("ne" | "lg", _) => Predicate::Ne,
        ("lt", true) => Predicate::SLt,
        ("lt", false) => Predicate::ULt,
        ("le", true) => Predicate::SLe,
        ("le", false) => Predicate::ULe,
        ("gt", true) => Predicate::SGt,
        ("gt", false) => Predicate::UGt,
        ("ge", true) => Predicate::SGe,
        ("ge", false) => Predicate::UGe,
        _ => return None,
    }))
}

/// For an ordering `predicate` of 64-bit integers, the strict ordering its
/// high dwords must meet and the unsigned one its low dwords must meet
/// where the high ones are equal; none for an equality.
const fn ordered(predicate: Predicate) -> Option<(Predicate, Predicate)> {
    Some(match predicate {
        Predicate::SLt => (Predicate::SLt, Predicate::ULt),
        Predicate::SLe => (Predicate::SLt, Predicate::ULe),
        Predicate::SGt => (Predicate::SGt, Predicate::UGt),
        Predicate::SGe => (Predicate::SGt, Predicate::UGe),
        Predicate::ULt => (Predicate::ULt, Predicate::ULt),
        Predicate::ULe => (Predicate::ULt, Predicate::ULe),
        Predicate::UGt => (Predicate::UGt, Predicate::UGt),
        Predicate::UGe => (Predicate::UGt, Predicate::UGe),
        _ => return None,
    })
}
