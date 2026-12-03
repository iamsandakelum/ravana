//! The scalar ALU: each operation as dword arithmetic on what its sources
//! hold, SCC as a bit. SCC after a minimum or maximum is the comparison
//! that chose, and after a shift and add the carry out of all 64 bits, as
//! the hardware sets them.

use super::attempt::{Attempt, Form, UNDEFINED};
use super::flow::MASK_AS_DATA;
use super::operand::UNREAD;
use crate::dxil::op::Operation;
use crate::dxil::{self, Binary, Cast, Predicate};
use crate::front::ir::Op;
use crate::isa::Encoding;
use crate::isa::effects::Register;
use crate::isa::fields::{EXEC, Field};

/// Why the SCC of a signed scalar sum or difference is missing.
const SIGNED_CARRY: &str = "the carry of a scalar operation";

/// EXEC's low dword.
const EXEC_LOW: Register = Register::scalar(EXEC as u16);

/// EXEC's high dword.
const EXEC_HIGH: Register = Register::scalar(EXEC as u16 + 1);

/// The steps that gather a quad mask's bits after each bit takes the next
/// one's: shift right, then keep.
const QUAD_STEPS: [(u32, u32); 4] = [
    (2, 0x1111_1111),
    (3, 0x0303_0303),
    (6, 0x000F_000F),
    (12, 0x0000_00FF),
];

/// A dword made, or why it cannot be.
pub(super) type Made = Result<dxil::Value, &'static str>;

/// What a scalar operation gives.
#[derive(Debug)]
struct Outcome {
    /// The result's dwords, low first.
    dwords: Vec<Made>,
    /// Its SCC as a bit; none for whether the result is not 0.
    scc: Option<Made>,
}

impl Outcome {
    /// A result of one dword.
    fn one(dword: dxil::Value) -> Self {
        Self {
            dwords: vec![Ok(dword)],
            scc: None,
        }
    }

    /// A result of two dwords.
    fn two(low: dxil::Value, high: dxil::Value) -> Self {
        Self {
            dwords: vec![Ok(low), Ok(high)],
            scc: None,
        }
    }

    /// Only an SCC.
    fn flag(bit: dxil::Value) -> Self {
        Self {
            dwords: Vec::new(),
            scc: Some(Ok(bit)),
        }
    }

    /// The same with the SCC `scc`.
    fn with(self, scc: Made) -> Self {
        Self {
            scc: Some(scc),
            ..self
        }
    }
}

/// A bitwise operation of two dwords.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Logic {
    /// `a & b`.
    And,
    /// `a | b`.
    Or,
    /// `a ^ b`.
    Xor,
    /// `a & !b`.
    AndN2,
    /// `a | !b`.
    OrN2,
    /// `!(a & b)`.
    Nand,
    /// `!(a | b)`.
    Nor,
    /// `!(a ^ b)`.
    Xnor,
}

impl Logic {
    /// The operation `name` makes of 32 or 64 bits, if it is one.
    fn of(name: &str) -> Option<Self> {
        let (operation, width) = name.strip_prefix("s_")?.rsplit_once('_')?;
        if width != "b32" && width != "b64" {
            return None;
        }
        Some(match operation {
            "and" => Self::And,
            "or" => Self::Or,
            "xor" => Self::Xor,
            "andn2" => Self::AndN2,
            "orn2" => Self::OrN2,
            "nand" => Self::Nand,
            "nor" => Self::Nor,
            "xnor" => Self::Xnor,
            _ => return None,
        })
    }
}

impl Attempt<'_> {
    /// Lowers the scalar ALU instruction `op`.
    ///
    /// # Errors
    ///
    /// Returns why its results are missing: a lane mask it writes or reads
    /// as a number, a source that is missing, or an operation the lowering
    /// does not model, by its name.
    pub(super) fn scalar(&mut self, op: &Op) -> Result<(), &'static str> {
        if self.writes_mask(op) {
            return Err(MASK_AS_DATA);
        }
        let name = op.machine.name();
        let outcome = match op.machine.encoding {
            Encoding::Sopk => self.sopk(op, name),
            Encoding::Sopc => self.sopc(op, name),
            Encoding::Sop1 => self.sop1(op, name),
            _ => self.sop2(op, name),
        }?;
        self.write(op, outcome);
        Ok(())
    }

    /// Whether `op` writes EXEC or a dword of a lane mask.
    fn writes_mask(&self, op: &Op) -> bool {
        op.writes.iter().any(|&(register, value)| {
            register == EXEC_LOW || register == EXEC_HIGH || self.followed_mask(value)
        })
    }

    /// Records what `outcome` gives for each value `op` writes: the
    /// destination's dwords in order, then SCC.
    fn write(&mut self, op: &Op, outcome: Outcome) {
        let writes_scc = op
            .writes
            .iter()
            .any(|&(register, _)| register == Register::SCC);
        let scc = match outcome.scc {
            Some(Ok(bit)) => Form::Bit(bit),
            Some(Err(reason)) => Form::Missing(reason),
            None if writes_scc => self.non_zero(&outcome.dwords),
            None => Form::Missing(UNDEFINED),
        };
        let mut dwords = outcome.dwords.into_iter();
        for &(register, value) in &op.writes {
            let form = if register == Register::SCC {
                scc
            } else {
                match dwords.next() {
                    Some(Ok(dword)) => Form::Number(dword),
                    Some(Err(reason)) => Form::Missing(reason),
                    None => Form::Missing(UNDEFINED),
                }
            };
            self.set(value, form);
        }
    }

    /// Whether any of `dwords` is not 0, as a bit.
    fn non_zero(&mut self, dwords: &[Made]) -> Form {
        let mut any = None;
        for &dword in dwords {
            let dword = match dword {
                Ok(dword) => dword,
                Err(reason) => return Form::Missing(reason),
            };
            any = Some(match any {
                Some(other) => self.binary(Binary::Or, other, dword),
                None => dword,
            });
        }
        let Some(any) = any else {
            return Form::Missing(UNDEFINED);
        };
        let zero = self.int(0);
        Form::Bit(self.compare(Predicate::Ne, any, zero))
    }

    /// The dword source `index` of `op` gives.
    fn source(&mut self, op: &Op, index: usize) -> Made {
        let field = field(op, index)?;
        self.dword(op, field, 0)
    }

    /// The old value of `op`'s destination, which it reads before writing.
    fn old(&mut self, op: &Op) -> Made {
        let field = op.fields.destination.ok_or(UNREAD)?;
        self.dword(op, field, 0)
    }

    /// A move of a 16-bit immediate, a sum or product of the destination's
    /// old value and one, or a comparison of a register with one.
    fn sopk(&mut self, op: &Op, name: &'static str) -> Result<Outcome, &'static str> {
        let immediate = op.fields.immediate;
        match name {
            "s_movk_i32" => Ok(Outcome::one(self.int(extended(immediate, true)))),
            "s_addk_i32" | "s_mulk_i32" => {
                let old = self.old(op)?;
                let constant = self.int(extended(immediate, true));
                Ok(if name == "s_addk_i32" {
                    Outcome::one(self.binary(Binary::Add, old, constant)).with(Err(SIGNED_CARRY))
                } else {
                    Outcome::one(self.binary(Binary::Mul, old, constant))
                })
            }
            _ if name.starts_with("s_cmpk_") => {
                let signed = name.ends_with("_i32");
                let predicate = predicate(name, signed).ok_or(name)?;
                let register = self.source(op, 0)?;
                let constant = self.int(extended(immediate, signed));
                Ok(Outcome::flag(self.compare(predicate, register, constant)))
            }
            _ => Err(name),
        }
    }

    /// A comparison of two dwords or two pairs, or a test of one bit.
    fn sopc(&mut self, op: &Op, name: &'static str) -> Result<Outcome, &'static str> {
        match name {
            "s_cmp_eq_u64" | "s_cmp_lg_u64" => {
                let [a_low, a_high] = self.pair(op, field(op, 0)?, false)?;
                let [b_low, b_high] = self.pair(op, field(op, 1)?, false)?;
                let low = self.compare(Predicate::Eq, a_low, b_low);
                let high = self.compare(Predicate::Eq, a_high, b_high);
                let equal = self.binary(Binary::And, low, high);
                Ok(Outcome::flag(if name == "s_cmp_eq_u64" {
                    equal
                } else {
                    self.not(equal)
                }))
            }
            "s_bitcmp0_b32" | "s_bitcmp1_b32" | "s_bitcmp0_b64" | "s_bitcmp1_b64" => {
                self.bit_compare(op, name)
            }
            _ if name.starts_with("s_cmp_") && name.ends_with("32") => {
                let signed = name.ends_with("_i32");
                let predicate = predicate(name, signed).ok_or(name)?;
                let a = self.source(op, 0)?;
                let b = self.source(op, 1)?;
                Ok(Outcome::flag(self.compare(predicate, a, b)))
            }
            _ => Err(name),
        }
    }

    /// Whether the bit source 1 names, & 31, of source 0 is 0 or 1; of 64
    /// bits, bit 5 picks the dword.
    fn bit_compare(&mut self, op: &Op, name: &'static str) -> Result<Outcome, &'static str> {
        let index = self.source(op, 1)?;
        let word = if name.ends_with("_b64") {
            let [low, high] = self.pair(op, field(op, 0)?, false)?;
            let upper = self.bit_set(index, 32);
            self.select(upper, high, low)
        } else {
            self.source(op, 0)?
        };
        let amount = self.masked(index, 31);
        let shifted = self.binary(Binary::LShr, word, amount);
        let set = self.bit_set(shifted, 1);
        Ok(Outcome::flag(if name.starts_with("s_bitcmp1") {
            set
        } else {
            self.not(set)
        }))
    }

    /// A move, a bit count or search, an inversion, an absolute value, a
    /// quad mask, a bit set or cleared in the destination, or the program
    /// counter.
    fn sop1(&mut self, op: &Op, name: &'static str) -> Result<Outcome, &'static str> {
        let unary = match name {
            "s_brev_b32" => Some(Operation::Bfrev),
            "s_flbit_i32_b32" => Some(Operation::FirstbitHi),
            "s_flbit_i32" => Some(Operation::FirstbitSHi),
            "s_ff1_i32_b32" => Some(Operation::FirstbitLo),
            "s_bcnt1_i32_b32" => Some(Operation::Countbits),
            _ => None,
        };
        if let Some(operation) = unary {
            let a = self.source(op, 0)?;
            return Ok(Outcome::one(self.unary(operation, a)));
        }
        match name {
            "s_mov_b32" => Ok(Outcome::one(self.source(op, 0)?)),
            "s_mov_b64" => {
                let field = field(op, 0)?;
                let low = self.dword(op, field, 0);
                let high = self.high(op, field, false);
                Ok(Outcome {
                    dwords: vec![low, high],
                    scc: None,
                })
            }
            "s_getpc_b64" => {
                let low = self.int(op.machine.offset.wrapping_add(4));
                Ok(Outcome::two(low, self.int(0)))
            }
            "s_not_b32" => {
                let a = self.source(op, 0)?;
                Ok(Outcome::one(self.invert(a)))
            }
            "s_abs_i32" => {
                let a = self.source(op, 0)?;
                let zero = self.int(0);
                let negative = self.compare(Predicate::SLt, a, zero);
                let negated = self.binary(Binary::Sub, zero, a);
                Ok(Outcome::one(self.select(negative, negated, a)))
            }
            "s_quadmask_b32" => {
                let a = self.source(op, 0)?;
                Ok(Outcome::one(self.quad(a)))
            }
            "s_bitset0_b32" | "s_bitset1_b32" => {
                let index = self.source(op, 0)?;
                let old = self.old(op)?;
                let one = self.int(1);
                let amount = self.masked(index, 31);
                let bit = self.binary(Binary::Shl, one, amount);
                Ok(Outcome::one(if name == "s_bitset1_b32" {
                    self.binary(Binary::Or, old, bit)
                } else {
                    let kept = self.invert(bit);
                    self.binary(Binary::And, old, kept)
                }))
            }
            "s_not_b64" | "s_quadmask_b64" | "s_bcnt1_i32_b64" | "s_ff1_i32_b64" => {
                self.sop1_wide(op, name)
            }
            _ => Err(name),
        }
    }

    /// An inversion, quad mask, bit count or bit search of 64 bits.
    fn sop1_wide(&mut self, op: &Op, name: &'static str) -> Result<Outcome, &'static str> {
        let [low, high] = self.pair(op, field(op, 0)?, false)?;
        Ok(match name {
            "s_not_b64" => {
                let low = self.invert(low);
                let high = self.invert(high);
                Outcome::two(low, high)
            }
            "s_quadmask_b64" => {
                let low = self.quad(low);
                let high = self.quad(high);
                let eight = self.int(8);
                let upper = self.binary(Binary::Shl, high, eight);
                let joined = self.binary(Binary::Or, low, upper);
                Outcome::two(joined, self.int(0))
            }
            "s_bcnt1_i32_b64" => {
                let low = self.unary(Operation::Countbits, low);
                let high = self.unary(Operation::Countbits, high);
                Outcome::one(self.binary(Binary::Add, low, high))
            }
            _ => {
                let found_low = self.unary(Operation::FirstbitLo, low);
                let found_high = self.unary(Operation::FirstbitLo, high);
                let thirty_two = self.int(32);
                let above = self.binary(Binary::Add, found_high, thirty_two);
                let none = self.int(u32::MAX);
                let in_high = self.bit_set(high, u32::MAX);
                let otherwise = self.select(in_high, above, none);
                let in_low = self.bit_set(low, u32::MAX);
                Outcome::one(self.select(in_low, found_low, otherwise))
            }
        })
    }

    /// An operation of two sources: logic, a sum or difference, a minimum
    /// or maximum, a choice by SCC, a shift, a product, a bit field.
    fn sop2(&mut self, op: &Op, name: &'static str) -> Result<Outcome, &'static str> {
        if let Some(logic) = Logic::of(name) {
            return self.logic(op, logic, name.ends_with("_b64"));
        }
        match name {
            "s_add_u32" | "s_add_i32" | "s_sub_u32" | "s_sub_i32" | "s_addc_u32" | "s_subb_u32" => {
                self.sum(op, name)
            }
            "s_min_u32" | "s_min_i32" | "s_max_u32" | "s_max_i32" => {
                let signed = name.ends_with("_i32");
                let predicate = match (name.starts_with("s_min"), signed) {
                    (true, true) => Predicate::SLt,
                    (true, false) => Predicate::ULt,
                    (false, true) => Predicate::SGt,
                    (false, false) => Predicate::UGt,
                };
                let a = self.source(op, 0)?;
                let b = self.source(op, 1)?;
                let first = self.compare(predicate, a, b);
                Ok(Outcome::one(self.select(first, a, b)).with(Ok(first)))
            }
            "s_cselect_b32" => {
                let a = self.source(op, 0)?;
                let b = self.source(op, 1)?;
                let scc = self.scc(op)?;
                Ok(Outcome::one(self.select(scc, a, b)))
            }
            "s_cselect_b64" => {
                let [a_low, a_high] = self.pair(op, field(op, 0)?, false)?;
                let [b_low, b_high] = self.pair(op, field(op, 1)?, false)?;
                let scc = self.scc(op)?;
                let low = self.select(scc, a_low, b_low);
                let high = self.select(scc, a_high, b_high);
                Ok(Outcome::two(low, high))
            }
            "s_lshl_b32" | "s_lshr_b32" | "s_ashr_i32" => {
                let a = self.source(op, 0)?;
                let b = self.source(op, 1)?;
                let amount = self.masked(b, 31);
                Ok(Outcome::one(self.binary(shift(name), a, amount)))
            }
            "s_lshl_b64" | "s_lshr_b64" | "s_ashr_i64" => self.shift_wide(op, name),
            "s_lshl1_add_u32" | "s_lshl2_add_u32" | "s_lshl3_add_u32" | "s_lshl4_add_u32" => {
                self.shift_add(op, name)
            }
            "s_mul_i32" => {
                let a = self.source(op, 0)?;
                let b = self.source(op, 1)?;
                Ok(Outcome::one(self.binary(Binary::Mul, a, b)))
            }
            "s_mul_hi_u32" | "s_mul_hi_i32" => {
                let a = self.source(op, 0)?;
                let b = self.source(op, 1)?;
                Ok(Outcome::one(self.high_product(
                    a,
                    b,
                    name.ends_with("_i32"),
                )))
            }
            "s_bfe_u32" | "s_bfe_i32" => {
                let a = self.source(op, 0)?;
                let b = self.source(op, 1)?;
                let offset = self.masked(b, 31);
                let sixteen = self.int(16);
                let above = self.binary(Binary::LShr, b, sixteen);
                let width = self.masked(above, 0x7F);
                Ok(Outcome::one(self.extract(
                    a,
                    offset,
                    width,
                    name == "s_bfe_i32",
                )))
            }
            "s_bfm_b32" => {
                let a = self.source(op, 0)?;
                let b = self.source(op, 1)?;
                Ok(Outcome::one(self.bit_mask(a, b)))
            }
            _ => Err(name),
        }
    }

    /// The logic operation `logic` of two dwords, or of two pairs dword by
    /// dword when `wide`.
    fn logic(&mut self, op: &Op, logic: Logic, wide: bool) -> Result<Outcome, &'static str> {
        if wide {
            let [a_low, a_high] = self.pair(op, field(op, 0)?, false)?;
            let [b_low, b_high] = self.pair(op, field(op, 1)?, false)?;
            let low = self.apply(logic, a_low, b_low);
            let high = self.apply(logic, a_high, b_high);
            return Ok(Outcome::two(low, high));
        }
        let a = self.source(op, 0)?;
        let b = self.source(op, 1)?;
        Ok(Outcome::one(self.apply(logic, a, b)))
    }

    /// `logic` of the dwords `a` and `b`.
    fn apply(&mut self, logic: Logic, a: dxil::Value, b: dxil::Value) -> dxil::Value {
        match logic {
            Logic::And => self.binary(Binary::And, a, b),
            Logic::Or => self.binary(Binary::Or, a, b),
            Logic::Xor => self.binary(Binary::Xor, a, b),
            Logic::AndN2 => {
                let b = self.invert(b);
                self.binary(Binary::And, a, b)
            }
            Logic::OrN2 => {
                let b = self.invert(b);
                self.binary(Binary::Or, a, b)
            }
            Logic::Nand => {
                let both = self.binary(Binary::And, a, b);
                self.invert(both)
            }
            Logic::Nor => {
                let either = self.binary(Binary::Or, a, b);
                self.invert(either)
            }
            Logic::Xnor => {
                let differ = self.binary(Binary::Xor, a, b);
                self.invert(differ)
            }
        }
    }

    /// A sum or difference of two dwords, with SCC as the carry or borrow
    /// out for unsigned ones and missing for signed ones; with a carry or
    /// borrow in from SCC, the carry or borrow out of both steps.
    fn sum(&mut self, op: &Op, name: &'static str) -> Result<Outcome, &'static str> {
        let a = self.source(op, 0)?;
        let b = self.source(op, 1)?;
        Ok(match name {
            "s_add_u32" | "s_addc_u32" => {
                let carry = if name == "s_addc_u32" {
                    Some(self.scc(op)?)
                } else {
                    None
                };
                let (sum, out) = self.add_carrying(a, b, carry);
                Outcome::one(sum).with(Ok(out))
            }
            "s_sub_u32" | "s_subb_u32" => {
                let borrow = if name == "s_subb_u32" {
                    Some(self.scc(op)?)
                } else {
                    None
                };
                let (difference, out) = self.subtract_borrowing(a, b, borrow);
                Outcome::one(difference).with(Ok(out))
            }
            "s_add_i32" => Outcome::one(self.binary(Binary::Add, a, b)).with(Err(SIGNED_CARRY)),
            _ => Outcome::one(self.binary(Binary::Sub, a, b)).with(Err(SIGNED_CARRY)),
        })
    }

    /// `a + b`, plus 1 when the bit `carry` is given and set, and whether
    /// the sum carried out of 32 bits, as a bit.
    pub(super) fn add_carrying(
        &mut self,
        a: dxil::Value,
        b: dxil::Value,
        carry: Option<dxil::Value>,
    ) -> (dxil::Value, dxil::Value) {
        let partial = self.binary(Binary::Add, a, b);
        let Some(carry) = carry else {
            let out = self.compare(Predicate::ULt, partial, a);
            return (partial, out);
        };
        let one = self.widen(carry);
        let sum = self.binary(Binary::Add, partial, one);
        let plain = self.compare(Predicate::ULt, partial, a);
        let ones = self.int(u32::MAX);
        let edge = self.compare(Predicate::Eq, partial, ones);
        let through = self.binary(Binary::And, carry, edge);
        let out = self.binary(Binary::Or, plain, through);
        (sum, out)
    }

    /// `a - b`, less 1 when the bit `borrow` is given and set, and whether
    /// the difference borrowed, as a bit.
    pub(super) fn subtract_borrowing(
        &mut self,
        a: dxil::Value,
        b: dxil::Value,
        borrow: Option<dxil::Value>,
    ) -> (dxil::Value, dxil::Value) {
        let partial = self.binary(Binary::Sub, a, b);
        let Some(borrow) = borrow else {
            let out = self.compare(Predicate::ULt, a, b);
            return (partial, out);
        };
        let one = self.widen(borrow);
        let difference = self.binary(Binary::Sub, partial, one);
        let plain = self.compare(Predicate::ULt, a, b);
        let zero = self.int(0);
        let edge = self.compare(Predicate::Eq, partial, zero);
        let through = self.binary(Binary::And, borrow, edge);
        let out = self.binary(Binary::Or, plain, through);
        (difference, out)
    }

    /// Source 0 shifted left by 1 to 4, as the name says, plus source 1,
    /// with SCC the carry out of the 64-bit sum: bits shifted out or a
    /// wrapped sum.
    fn shift_add(&mut self, op: &Op, name: &'static str) -> Result<Outcome, &'static str> {
        let count = name
            .strip_prefix("s_lshl")
            .and_then(|rest| rest.chars().next())
            .and_then(|digit| digit.to_digit(10))
            .ok_or(name)?;
        let a = self.source(op, 0)?;
        let b = self.source(op, 1)?;
        let amount = self.int(count);
        let shifted = self.binary(Binary::Shl, a, amount);
        let sum = self.binary(Binary::Add, shifted, b);
        let back = self.int(32 - count);
        let out = self.binary(Binary::LShr, a, back);
        let lost = self.bit_set(out, u32::MAX);
        let wrapped = self.compare(Predicate::ULt, sum, shifted);
        let carry = self.binary(Binary::Or, lost, wrapped);
        Ok(Outcome::one(sum).with(Ok(carry)))
    }

    /// A pair shifted by source 1 & 63 as one 64-bit integer: left, right,
    /// or right with its sign.
    fn shift_wide(&mut self, op: &Op, name: &'static str) -> Result<Outcome, &'static str> {
        let signed = name.ends_with("_i64");
        let pair = self.pair(op, field(op, 0)?, signed)?;
        let b = self.source(op, 1)?;
        let [low, high] = self.shift_pair(pair, b, shift(name));
        Ok(Outcome::two(low, high))
    }

    /// The dwords `low` and `high` as one 64-bit integer shifted by
    /// `amount` & 63 as `shift` says, low dword first.
    pub(super) fn shift_pair(
        &mut self,
        [low, high]: [dxil::Value; 2],
        amount: dxil::Value,
        shift: Binary,
    ) -> [dxil::Value; 2] {
        let long = self.out.module.int(64);
        let wide = self.join(low, high);
        let amount = self.masked(amount, 63);
        let amount = self.out.module.cast(self.current, Cast::ZExt, amount, long);
        let shifted = self.binary(shift, wide, amount);
        self.split(shifted)
    }

    /// The high dword of the 64-bit product of the dwords `a` and `b`,
    /// extended with their signs when `signed`.
    pub(super) fn high_product(
        &mut self,
        a: dxil::Value,
        b: dxil::Value,
        signed: bool,
    ) -> dxil::Value {
        let long = self.out.module.int(64);
        let extend = if signed { Cast::SExt } else { Cast::ZExt };
        let a = self.out.module.cast(self.current, extend, a, long);
        let b = self.out.module.cast(self.current, extend, b, long);
        let product = self.binary(Binary::Mul, a, b);
        let [_, high] = self.split(product);
        high
    }

    /// A field of `width` & 31 set bits from bit `offset` & 31.
    pub(super) fn bit_mask(&mut self, width: dxil::Value, offset: dxil::Value) -> dxil::Value {
        let one = self.int(1);
        let width = self.masked(width, 31);
        let top = self.binary(Binary::Shl, one, width);
        let field = self.binary(Binary::Sub, top, one);
        let offset = self.masked(offset, 31);
        self.binary(Binary::Shl, field, offset)
    }

    /// The 64-bit integer of the dwords `low` and `high`.
    pub(super) fn join(&mut self, low: dxil::Value, high: dxil::Value) -> dxil::Value {
        let long = self.out.module.int(64);
        let low = self.out.module.cast(self.current, Cast::ZExt, low, long);
        let high = self.out.module.cast(self.current, Cast::ZExt, high, long);
        let place = self.out.module.i64(32);
        let upper = self.binary(Binary::Shl, high, place);
        self.binary(Binary::Or, low, upper)
    }

    /// The two dwords of the 64-bit integer `wide`, low first.
    pub(super) fn split(&mut self, wide: dxil::Value) -> [dxil::Value; 2] {
        let int = self.out.types.int;
        let low = self.out.module.cast(self.current, Cast::Trunc, wide, int);
        let place = self.out.module.i64(32);
        let upper = self.binary(Binary::LShr, wide, place);
        let high = self.out.module.cast(self.current, Cast::Trunc, upper, int);
        [low, high]
    }

    /// The bits of `x` from `offset` on, `width` of them: every bit from
    /// 32 on, 0 for none, else the field, extended by its top bit when
    /// `signed`; a field past bit 31 extends bit 31.
    pub(super) fn extract(
        &mut self,
        x: dxil::Value,
        offset: dxil::Value,
        width: dxil::Value,
        signed: bool,
    ) -> dxil::Value {
        let shift = if signed { Binary::AShr } else { Binary::LShr };
        let shifted = self.binary(shift, x, offset);
        let thirty_two = self.int(32);
        let narrow = self.compare(Predicate::ULt, width, thirty_two);
        let field = if signed {
            let rest = self.binary(Binary::Sub, thirty_two, width);
            let rest = self.masked(rest, 31);
            let top = self.binary(Binary::Shl, shifted, rest);
            let extended = self.binary(Binary::AShr, top, rest);
            let zero = self.int(0);
            let empty = self.compare(Predicate::Eq, width, zero);
            self.select(empty, zero, extended)
        } else {
            let one = self.int(1);
            let bits = self.masked(width, 31);
            let top = self.binary(Binary::Shl, one, bits);
            let mask = self.binary(Binary::Sub, top, one);
            self.binary(Binary::And, shifted, mask)
        };
        self.select(narrow, field, shifted)
    }

    /// One bit per quad of `x`: bit k is set when any of bits 4k to 4k + 3
    /// is.
    fn quad(&mut self, x: dxil::Value) -> dxil::Value {
        let one = self.int(1);
        let next = self.binary(Binary::LShr, x, one);
        let mut bits = self.binary(Binary::Or, x, next);
        for (amount, keep) in QUAD_STEPS {
            let amount = self.int(amount);
            let shifted = self.binary(Binary::LShr, bits, amount);
            let joined = self.binary(Binary::Or, bits, shifted);
            let keep = self.int(keep);
            bits = self.binary(Binary::And, joined, keep);
        }
        bits
    }

    /// `x` with every bit inverted.
    pub(super) fn invert(&mut self, x: dxil::Value) -> dxil::Value {
        let ones = self.int(u32::MAX);
        self.binary(Binary::Xor, x, ones)
    }

    /// `x & mask`.
    pub(super) fn masked(&mut self, x: dxil::Value, mask: u32) -> dxil::Value {
        let mask = self.int(mask);
        self.binary(Binary::And, x, mask)
    }

    /// Whether `x & mask` is not 0, as a bit.
    pub(super) fn bit_set(&mut self, x: dxil::Value, mask: u32) -> dxil::Value {
        let bits = self.masked(x, mask);
        let zero = self.int(0);
        self.compare(Predicate::Ne, bits, zero)
    }
}

/// Source `index` of `op`.
pub(super) fn field(op: &Op, index: usize) -> Result<Field, &'static str> {
    op.fields
        .sources
        .get(index)
        .copied()
        .flatten()
        .ok_or(UNREAD)
}

/// The 16-bit immediate `immediate` as a dword, extended by its sign when
/// `signed`.
fn extended(immediate: u16, signed: bool) -> u32 {
    if signed {
        i32::from(immediate.cast_signed()).cast_unsigned()
    } else {
        u32::from(immediate)
    }
}

/// The comparison the third token of `name` makes, signed when `signed`.
fn predicate(name: &str, signed: bool) -> Option<Predicate> {
    Some(match (name.split('_').nth(2)?, signed) {
        ("eq", _) => Predicate::Eq,
        ("lg", _) => Predicate::Ne,
        ("gt", true) => Predicate::SGt,
        ("gt", false) => Predicate::UGt,
        ("ge", true) => Predicate::SGe,
        ("ge", false) => Predicate::UGe,
        ("lt", true) => Predicate::SLt,
        ("lt", false) => Predicate::ULt,
        ("le", true) => Predicate::SLe,
        ("le", false) => Predicate::ULe,
        _ => return None,
    })
}

/// The shift `name` makes: left, right, or right with the sign.
fn shift(name: &str) -> Binary {
    if name.starts_with("s_lshl") {
        Binary::Shl
    } else if name.starts_with("s_ashr") {
        Binary::AShr
    } else {
        Binary::LShr
    }
}
