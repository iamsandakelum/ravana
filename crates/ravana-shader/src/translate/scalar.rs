//! The scalar unit's instructions: arithmetic and logic on scalar
//! registers, the condition code, the execution mask, and program control.

use super::memory::CODE_SLOT;
use super::{EXEC_LO, Refusal, SCC, Translator, split};
use crate::dxil::op::{BARRIER_GROUP_SHARED, Operation};
use crate::dxil::{Binary, Cast, Predicate, Value};
use crate::isa::{Encoding, Instruction, Op, Ty, bits, byte, half};

/// The barrier mode of `s_barrier`: synchronise the group and fence its
/// shared and global memory.
const BARRIER: u32 = BARRIER_GROUP_SHARED | 4;

/// How a scalar instruction sets the condition code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Condition {
    /// It leaves it.
    Keep,
    /// The result is not zero.
    NonZero,
}

/// The types of `op`'s operands that have fields.
fn operand_types(op: &Op) -> Vec<Ty> {
    op.uses.iter().copied().filter(|ty| ty.encoded()).collect()
}

/// Whether `ty` takes a register pair.
const fn is_wide(ty: Ty) -> bool {
    matches!(ty, Ty::U64 | Ty::F64)
}

impl Translator<'_> {
    /// Sets the condition code to whether `value`, an `i32` or `i64`, is
    /// not zero.
    fn set_nonzero(&mut self, value: Value, wide: bool) {
        let zero = if wide { self.long(0) } else { self.int(0) };
        let flag = self.compare(Predicate::Ne, value, zero);
        self.write(SCC, flag);
    }

    /// Lowers a SOP2, SOP1, SOPC or SOPK instruction.
    pub(super) fn lower_scalar(
        &mut self,
        instruction: &Instruction,
        op: &Op,
    ) -> Result<(), Refusal> {
        match instruction.encoding {
            Encoding::Sopk => return self.lower_constant(instruction, op),
            Encoding::Sopc => return self.lower_comparison(instruction, op),
            _ => {}
        }
        let word = instruction.words[0];
        let destination = byte(word, 16, 7);
        if op.name == "s_setpc_b64" {
            return if self.far_jumps.contains(&instruction.offset) {
                Ok(())
            } else {
                Err(Refusal::Feature("jumps to addresses made at run time"))
            };
        }
        if op.name == "s_getpc_b64" {
            let low = self.context_dword(CODE_SLOT);
            let high = self.context_dword(CODE_SLOT + 1);
            let base = self.join(low, high);
            let next = self.long(instruction.next() as u64);
            let address = self.binary(Binary::Add, base, next);
            self.set_scalar_pair(destination, address);
            return Ok(());
        }
        let literal = instruction.literal();
        let uses = operand_types(op);
        let wide = op.defs.first().is_some_and(|&ty| is_wide(ty));
        let first = uses.first().copied().unwrap_or(Ty::U32);
        let a = if self.trade() == Some(split::Trade::Mask) {
            self.whole_mask(byte(word, 0, 8))
        } else {
            self.source(half(word, 0, 8), first, 0, literal)?
        };
        if instruction.encoding == Encoding::Sop1 {
            return self.lower_single(op, destination, a, is_wide(first), wide);
        }
        let second = uses.get(1).copied().unwrap_or(Ty::U32);
        let b = self.source(half(word, 8, 8), second, 0, literal)?;
        self.lower_pair(op, destination, a, b, wide)
    }

    /// Writes `value` to `destination`, a register or a pair; the value
    /// written, of which a PC wave running one half of a wave of 64 keeps
    /// its half's word in `EXEC`.
    fn set_destination(&mut self, destination: u8, value: Value, wide: bool) -> Value {
        if wide {
            self.set_scalar_pair(destination, value);
            if destination == EXEC_LO {
                self.own_mask(value)
            } else {
                value
            }
        } else {
            self.set_scalar(destination, value);
            value
        }
    }

    /// `value` masked to the shift amounts of a 32 or 64-bit shift.
    fn shift_amount(&mut self, value: Value, wide: bool) -> Value {
        let mask = self.int(if wide { 63 } else { 31 });
        let amount = self.binary(Binary::And, value, mask);
        if wide {
            let long = self.types.long;
            self.cast(Cast::ZExt, amount, long)
        } else {
            amount
        }
    }

    /// Lowers a two-source scalar instruction.
    fn lower_pair(
        &mut self,
        op: &Op,
        destination: u8,
        a: Value,
        b: Value,
        wide: bool,
    ) -> Result<(), Refusal> {
        let name = op.name;
        let logic = |name: &str| -> Option<(Binary, bool, bool)> {
            let stem = name.trim_end_matches("_b32").trim_end_matches("_b64");
            Some(match stem {
                "s_and" => (Binary::And, false, false),
                "s_or" => (Binary::Or, false, false),
                "s_xor" => (Binary::Xor, false, false),
                "s_andn2" => (Binary::And, true, false),
                "s_orn2" => (Binary::Or, true, false),
                "s_nand" => (Binary::And, false, true),
                "s_nor" => (Binary::Or, false, true),
                "s_xnor" => (Binary::Xor, false, true),
                _ => return None,
            })
        };
        if let Some((operation, invert_b, invert_result)) = logic(name) {
            let ones = if wide {
                self.long(u64::MAX)
            } else {
                self.int(u32::MAX)
            };
            let b = if invert_b {
                self.binary(Binary::Xor, b, ones)
            } else {
                b
            };
            let result = self.binary(operation, a, b);
            let result = if invert_result {
                self.binary(Binary::Xor, result, ones)
            } else {
                result
            };
            let result = self.set_destination(destination, result, wide);
            self.set_nonzero(result, wide);
            return Ok(());
        }
        let found = self.pair_bits(name, a, b, wide);
        let (result, condition) = if let Some(found) = found {
            found
        } else {
            match name {
                "s_add_u32" | "s_addc_u32" => {
                    let carry_in = if name == "s_addc_u32" {
                        Some(self.read(SCC))
                    } else {
                        None
                    };
                    let (sum, carry) = self.add_with_carry(a, b, carry_in);
                    self.write(SCC, carry);
                    (sum, Condition::Keep)
                }
                "s_sub_u32" | "s_subb_u32" => {
                    let borrow_in = if name == "s_subb_u32" {
                        Some(self.read(SCC))
                    } else {
                        None
                    };
                    let (difference, borrow) = self.subtract_with_borrow(a, b, borrow_in);
                    self.write(SCC, borrow);
                    (difference, Condition::Keep)
                }
                "s_add_i32" | "s_sub_i32" => {
                    let operation = if name == "s_add_i32" {
                        Binary::Add
                    } else {
                        Binary::Sub
                    };
                    let result = self.binary(operation, a, b);
                    let overflow = self.signed_overflow(a, b, result, operation == Binary::Sub);
                    self.write(SCC, overflow);
                    (result, Condition::Keep)
                }
                "s_min_i32" | "s_min_u32" | "s_max_i32" | "s_max_u32" => {
                    let predicate = match name {
                        "s_min_i32" => Predicate::SLt,
                        "s_min_u32" => Predicate::ULt,
                        "s_max_i32" => Predicate::SGt,
                        _ => Predicate::UGt,
                    };
                    let chosen = self.compare(predicate, a, b);
                    self.write(SCC, chosen);
                    (self.select(chosen, a, b), Condition::Keep)
                }
                "s_cselect_b32" | "s_cselect_b64" => {
                    let scc = self.read(SCC);
                    (self.select(scc, a, b), Condition::Keep)
                }
                _ => return Err(Refusal::Opcode(name)),
            }
        };
        let result = self.set_destination(destination, result, wide);
        if condition == Condition::NonZero {
            self.set_nonzero(result, wide);
        }
        Ok(())
    }

    /// The shifts, bit fields, products and packs of two sources; `None`
    /// for other opcodes.
    fn pair_bits(
        &mut self,
        name: &str,
        a: Value,
        b: Value,
        wide: bool,
    ) -> Option<(Value, Condition)> {
        Some(match name {
            "s_lshl_b32" | "s_lshl_b64" | "s_lshr_b32" | "s_lshr_b64" | "s_ashr_i32"
            | "s_ashr_i64" => {
                let operation = match &name[..6] {
                    "s_lshl" => Binary::Shl,
                    "s_lshr" => Binary::LShr,
                    _ => Binary::AShr,
                };
                let amount = self.shift_amount(b, wide);
                (self.binary(operation, a, amount), Condition::NonZero)
            }
            "s_lshl1_add_u32" | "s_lshl2_add_u32" | "s_lshl3_add_u32" | "s_lshl4_add_u32" => {
                let shift = u64::from(name.as_bytes()[6] - b'0');
                let long = self.types.long;
                let a = self.cast(Cast::ZExt, a, long);
                let b = self.cast(Cast::ZExt, b, long);
                let amount = self.long(shift);
                let shifted = self.binary(Binary::Shl, a, amount);
                let total = self.binary(Binary::Add, shifted, b);
                let limit = self.long(u64::from(u32::MAX));
                let carry = self.compare(Predicate::UGt, total, limit);
                self.write(SCC, carry);
                let int = self.types.int;
                (self.cast(Cast::Trunc, total, int), Condition::Keep)
            }
            "s_bfm_b32" | "s_bfm_b64" => (self.bit_field_mask(a, b, wide), Condition::Keep),
            "s_mul_i32" => (self.binary(Binary::Mul, a, b), Condition::Keep),
            "s_mul_hi_u32" | "s_mul_hi_i32" => {
                let extend = if name == "s_mul_hi_u32" {
                    Cast::ZExt
                } else {
                    Cast::SExt
                };
                (self.high_product(a, b, extend), Condition::Keep)
            }
            "s_bfe_u32" | "s_bfe_i32" | "s_bfe_u64" | "s_bfe_i64" => {
                let signed = name.contains("_i");
                (
                    self.bit_field_extract(a, b, wide, signed),
                    Condition::NonZero,
                )
            }
            "s_absdiff_i32" => {
                let difference = self.binary(Binary::Sub, a, b);
                (self.absolute(difference), Condition::NonZero)
            }
            "s_pack_ll_b32_b16" | "s_pack_lh_b32_b16" | "s_pack_hh_b32_b16" => {
                let sixteen = self.int(16);
                let low_mask = self.int(0xFFFF);
                let low = if name == "s_pack_hh_b32_b16" {
                    self.binary(Binary::LShr, a, sixteen)
                } else {
                    self.binary(Binary::And, a, low_mask)
                };
                let high = if name == "s_pack_ll_b32_b16" {
                    self.binary(Binary::Shl, b, sixteen)
                } else {
                    let high_mask = self.int(0xFFFF_0000);
                    self.binary(Binary::And, b, high_mask)
                };
                (self.binary(Binary::Or, low, high), Condition::Keep)
            }
            _ => return None,
        })
    }

    /// `a + b + carry_in` and its carry out.
    pub(super) fn add_with_carry(
        &mut self,
        a: Value,
        b: Value,
        carry_in: Option<Value>,
    ) -> (Value, Value) {
        let long = self.types.long;
        let wide_a = self.cast(Cast::ZExt, a, long);
        let wide_b = self.cast(Cast::ZExt, b, long);
        let mut total = self.binary(Binary::Add, wide_a, wide_b);
        if let Some(carry) = carry_in {
            let carry = self.cast(Cast::ZExt, carry, long);
            total = self.binary(Binary::Add, total, carry);
        }
        let limit = self.long(u64::from(u32::MAX));
        let carry = self.compare(Predicate::UGt, total, limit);
        let int = self.types.int;
        (self.cast(Cast::Trunc, total, int), carry)
    }

    /// `a - b - borrow_in` and its borrow out.
    pub(super) fn subtract_with_borrow(
        &mut self,
        a: Value,
        b: Value,
        borrow_in: Option<Value>,
    ) -> (Value, Value) {
        let long = self.types.long;
        let wide_a = self.cast(Cast::ZExt, a, long);
        let mut wide_b = self.cast(Cast::ZExt, b, long);
        if let Some(borrow) = borrow_in {
            let borrow = self.cast(Cast::ZExt, borrow, long);
            wide_b = self.binary(Binary::Add, wide_b, borrow);
        }
        let borrow = self.compare(Predicate::UGt, wide_b, wide_a);
        let difference = self.binary(Binary::Sub, wide_a, wide_b);
        let int = self.types.int;
        (self.cast(Cast::Trunc, difference, int), borrow)
    }

    /// Whether `a ± b`, giving `result`, overflowed as signed integers.
    fn signed_overflow(&mut self, a: Value, b: Value, result: Value, subtract: bool) -> Value {
        let zero = self.int(0);
        let a_negative = self.compare(Predicate::SLt, a, zero);
        let b_negative = self.compare(Predicate::SLt, b, zero);
        let result_negative = self.compare(Predicate::SLt, result, zero);
        let same = self.binary(Binary::Xor, a_negative, b_negative);
        let yes = self.module.bool(true);
        let operands_agree = if subtract {
            same
        } else {
            self.binary(Binary::Xor, same, yes)
        };
        let flipped = self.binary(Binary::Xor, a_negative, result_negative);
        self.binary(Binary::And, operands_agree, flipped)
    }

    /// The high 32 bits of `a × b`, each extended by `extend`.
    pub(super) fn high_product(&mut self, a: Value, b: Value, extend: Cast) -> Value {
        let long = self.types.long;
        let a = self.cast(extend, a, long);
        let b = self.cast(extend, b, long);
        let product = self.binary(Binary::Mul, a, b);
        let thirty_two = self.long(32);
        let high = self.binary(Binary::LShr, product, thirty_two);
        let int = self.types.int;
        self.cast(Cast::Trunc, high, int)
    }

    /// `|value|` of an `i32`.
    pub(super) fn absolute(&mut self, value: Value) -> Value {
        let zero = self.int(0);
        let negative = self.compare(Predicate::SLt, value, zero);
        let negated = self.binary(Binary::Sub, zero, value);
        self.select(negative, negated, value)
    }

    /// `((1 << width) - 1) << offset`, the fields of `s_bfm`.
    fn bit_field_mask(&mut self, width: Value, offset: Value, wide: bool) -> Value {
        let width = self.shift_amount(width, wide);
        let offset = self.shift_amount(offset, wide);
        let one = if wide { self.long(1) } else { self.int(1) };
        let shifted = self.binary(Binary::Shl, one, width);
        let mask = self.binary(Binary::Sub, shifted, one);
        self.binary(Binary::Shl, mask, offset)
    }

    /// The field of `value` that `control` names: offset in its low bits,
    /// width in bits 16 to 22; sign-extended when `signed`.
    fn bit_field_extract(
        &mut self,
        value: Value,
        control: Value,
        wide: bool,
        signed: bool,
    ) -> Value {
        let offset = self.shift_amount(control, wide);
        let sixteen = self.int(16);
        let width = self.binary(Binary::LShr, control, sixteen);
        let seven_bits = self.int(0x7F);
        let width = self.binary(Binary::And, width, seven_bits);
        let size = self.int(if wide { 64 } else { 32 });
        let width = {
            let small = self.compare(Predicate::ULt, width, size);
            self.select(small, width, size)
        };
        let width = if wide {
            let long = self.types.long;
            self.cast(Cast::ZExt, width, long)
        } else {
            width
        };
        let size = if wide { self.long(64) } else { self.int(32) };
        let zero = if wide { self.long(0) } else { self.int(0) };
        let shifted = self.binary(Binary::LShr, value, offset);
        let unused = self.binary(Binary::Sub, size, width);
        let full = self.compare(Predicate::Eq, width, size);
        let none = self.compare(Predicate::Eq, width, zero);
        let safe_unused = {
            let all = if wide { self.long(63) } else { self.int(31) };
            let clipped = self.binary(Binary::And, unused, all);
            self.select(full, zero, clipped)
        };
        let up = self.binary(Binary::Shl, shifted, safe_unused);
        let down = self.binary(
            if signed { Binary::AShr } else { Binary::LShr },
            up,
            safe_unused,
        );
        self.select(none, zero, down)
    }

    /// Lowers a one-source scalar instruction.
    fn lower_single(
        &mut self,
        op: &Op,
        destination: u8,
        a: Value,
        source_wide: bool,
        wide: bool,
    ) -> Result<(), Refusal> {
        let name = op.name;
        if let Some(stem) = name
            .strip_suffix("_saveexec_b64")
            .or_else(|| name.strip_suffix("_saveexec_b32"))
        {
            return self.save_exec(stem, destination, a, false);
        }
        if let Some(stem) = name
            .strip_suffix("_wrexec_b64")
            .or_else(|| name.strip_suffix("_wrexec_b32"))
        {
            return self.save_exec(stem, destination, a, true);
        }
        let found = self.single_bits(name, destination, a, source_wide, wide);
        let (result, condition) = if let Some(found) = found {
            found
        } else {
            match name {
                "s_mov_b32" | "s_mov_b64" => (a, Condition::Keep),
                "s_cmov_b32" | "s_cmov_b64" => {
                    let old = if wide {
                        self.scalar_pair(destination)
                    } else {
                        self.scalar(destination)
                    };
                    let scc = self.read(SCC);
                    (self.select(scc, a, old), Condition::Keep)
                }
                "s_not_b32" | "s_not_b64" => {
                    let ones = if wide {
                        self.long(u64::MAX)
                    } else {
                        self.int(u32::MAX)
                    };
                    (self.binary(Binary::Xor, a, ones), Condition::NonZero)
                }
                _ => return Err(Refusal::Opcode(name)),
            }
        };
        let result = self.set_destination(destination, result, wide);
        if condition == Condition::NonZero {
            self.set_nonzero(result, wide);
        }
        Ok(())
    }

    /// The bit counts, searches, reversals, extensions and bit sets of one
    /// source; `None` for other opcodes.
    fn single_bits(
        &mut self,
        name: &str,
        destination: u8,
        a: Value,
        source_wide: bool,
        wide: bool,
    ) -> Option<(Value, Condition)> {
        Some(match name {
            "s_brev_b32" => {
                let int = self.types.int;
                (
                    self.call(Operation::Bfrev, int, int, &[int], &[a]),
                    Condition::Keep,
                )
            }
            "s_bcnt1_i32_b32" | "s_bcnt0_i32_b32" | "s_bcnt1_i32_b64" | "s_bcnt0_i32_b64" => {
                let value = if name.contains("bcnt0") {
                    let ones = if source_wide {
                        self.long(u64::MAX)
                    } else {
                        self.int(u32::MAX)
                    };
                    self.binary(Binary::Xor, a, ones)
                } else {
                    a
                };
                (self.count_bits(value, source_wide), Condition::NonZero)
            }
            "s_ff1_i32_b32" | "s_ff1_i32_b64" | "s_ff0_i32_b32" | "s_ff0_i32_b64" => {
                let value = if name.starts_with("s_ff0") {
                    let ones = if source_wide {
                        self.long(u64::MAX)
                    } else {
                        self.int(u32::MAX)
                    };
                    self.binary(Binary::Xor, a, ones)
                } else {
                    a
                };
                (self.first_bit_low(value, source_wide), Condition::Keep)
            }
            "s_flbit_i32_b32" | "s_flbit_i32" => {
                let int = self.types.int;
                let operation = if name == "s_flbit_i32" {
                    Operation::FirstbitSHi
                } else {
                    Operation::FirstbitHi
                };
                (
                    self.call(operation, int, int, &[int], &[a]),
                    Condition::Keep,
                )
            }
            "s_sext_i32_i8" | "s_sext_i32_i16" => {
                let shift = self.int(if name.ends_with("i8") { 24 } else { 16 });
                let up = self.binary(Binary::Shl, a, shift);
                (self.binary(Binary::AShr, up, shift), Condition::Keep)
            }
            "s_bitset0_b32" | "s_bitset1_b32" | "s_bitset0_b64" | "s_bitset1_b64" => {
                let old = if wide {
                    self.scalar_pair(destination)
                } else {
                    self.scalar(destination)
                };
                let amount = self.shift_amount(a, wide);
                let one = if wide { self.long(1) } else { self.int(1) };
                let bit = self.binary(Binary::Shl, one, amount);
                let result = if name.contains("bitset1") {
                    self.binary(Binary::Or, old, bit)
                } else {
                    let ones = if wide {
                        self.long(u64::MAX)
                    } else {
                        self.int(u32::MAX)
                    };
                    let cleared = self.binary(Binary::Xor, bit, ones);
                    self.binary(Binary::And, old, cleared)
                };
                (result, Condition::Keep)
            }
            "s_abs_i32" => (self.absolute(a), Condition::NonZero),
            "s_wqm_b32" | "s_wqm_b64" => (self.whole_quads(a, wide), Condition::NonZero),
            "s_quadmask_b32" | "s_quadmask_b64" => {
                (self.quad_mask(a, source_wide, wide), Condition::NonZero)
            }
            _ => return None,
        })
    }

    /// `s_wqm`: every quad of lanes with any bit of `value` set, all set.
    /// No quad straddles the two words of a 64-bit mask, so each word is
    /// done alone and a word known to be empty stays known.
    fn whole_quads(&mut self, value: Value, wide: bool) -> Value {
        if wide {
            let (low, high) = self.split(value);
            let low = self.whole_quads(low, false);
            let high = self.whole_quads(high, false);
            return self.join(low, high);
        }
        let mut any = value;
        for shift in 1..4 {
            let amount = self.int(shift);
            let shifted = self.binary(Binary::LShr, value, amount);
            any = self.binary(Binary::Or, any, shifted);
        }
        let lowest = self.int(0x1111_1111);
        let lowest = self.binary(Binary::And, any, lowest);
        let spread = self.int(0xF);
        self.binary(Binary::Mul, lowest, spread)
    }

    /// `s_quadmask`: bit `i` set where any bit of quad `i` of `value` is.
    fn quad_mask(&mut self, value: Value, source_wide: bool, wide: bool) -> Value {
        let quads = if source_wide { 16 } else { 8 };
        let mut result = if wide { self.long(0) } else { self.int(0) };
        for quad in 0..quads {
            let amount = if source_wide {
                self.long(4 * quad)
            } else {
                self.int(u32::try_from(4 * quad).unwrap_or(0))
            };
            let shifted = self.binary(Binary::LShr, value, amount);
            let nibble = if source_wide {
                self.long(0xF)
            } else {
                self.int(0xF)
            };
            let bits = self.binary(Binary::And, shifted, nibble);
            let zero = if source_wide {
                self.long(0)
            } else {
                self.int(0)
            };
            let set = self.compare(Predicate::Ne, bits, zero);
            let bit = if wide {
                let long = self.types.long;
                let widened = self.cast(Cast::ZExt, set, long);
                let place = self.long(quad);
                self.binary(Binary::Shl, widened, place)
            } else {
                let widened = self.widen(set);
                let place = self.int(u32::try_from(quad).unwrap_or(0));
                self.binary(Binary::Shl, widened, place)
            };
            result = self.binary(Binary::Or, result, bit);
        }
        result
    }

    /// The set bits of `value`, an `i32` or `i64`, as an `i32`.
    fn count_bits(&mut self, value: Value, wide: bool) -> Value {
        let int = self.types.int;
        if wide {
            let (low, high) = self.split(value);
            let low = self.call(Operation::Countbits, int, int, &[int], &[low]);
            let high = self.call(Operation::Countbits, int, int, &[int], &[high]);
            self.binary(Binary::Add, low, high)
        } else {
            self.call(Operation::Countbits, int, int, &[int], &[value])
        }
    }

    /// The lowest set bit of `value`, an `i32` or `i64`, or -1.
    fn first_bit_low(&mut self, value: Value, wide: bool) -> Value {
        let int = self.types.int;
        if !wide {
            return self.call(Operation::FirstbitLo, int, int, &[int], &[value]);
        }
        let (low, high) = self.split(value);
        let low_bit = self.call(Operation::FirstbitLo, int, int, &[int], &[low]);
        let high_bit = self.call(Operation::FirstbitLo, int, int, &[int], &[high]);
        let none = self.int(u32::MAX);
        let high_missing = self.compare(Predicate::Eq, high_bit, none);
        let thirty_two = self.int(32);
        let high_index = self.binary(Binary::Add, high_bit, thirty_two);
        let from_high = self.select(high_missing, none, high_index);
        let low_missing = self.compare(Predicate::Eq, low_bit, none);
        self.select(low_missing, from_high, low_bit)
    }

    /// Lowers `s_<stem>_saveexec` and `s_<stem>_wrexec`: the old mask to
    /// `destination` (the new one for `wrexec`), then the mask combined
    /// with `a`.
    fn save_exec(
        &mut self,
        stem: &str,
        destination: u8,
        a: Value,
        write_new: bool,
    ) -> Result<(), Refusal> {
        let wide = self.wide_masks();
        let a = if self.module.type_of(a) == self.types.long {
            a
        } else {
            let long = self.types.long;
            self.cast(Cast::ZExt, a, long)
        };
        let exec = self.mask(EXEC_LO);
        let ones = self.long(u64::MAX);
        let not_a = self.binary(Binary::Xor, a, ones);
        let not_exec = self.binary(Binary::Xor, exec, ones);
        let result = match stem {
            "s_and" => self.binary(Binary::And, a, exec),
            "s_or" => self.binary(Binary::Or, a, exec),
            "s_xor" => self.binary(Binary::Xor, a, exec),
            "s_andn2" => self.binary(Binary::And, a, not_exec),
            "s_orn2" => self.binary(Binary::Or, a, not_exec),
            "s_andn1" => self.binary(Binary::And, not_a, exec),
            "s_orn1" => self.binary(Binary::Or, not_a, exec),
            "s_nand" => {
                let both = self.binary(Binary::And, a, exec);
                self.binary(Binary::Xor, both, ones)
            }
            "s_nor" => {
                let either = self.binary(Binary::Or, a, exec);
                self.binary(Binary::Xor, either, ones)
            }
            "s_xnor" => {
                let differ = self.binary(Binary::Xor, a, exec);
                self.binary(Binary::Xor, differ, ones)
            }
            _ => return Err(Refusal::Opcode("an unknown exec operation")),
        };
        let owned = if wide {
            self.own_mask(result)
        } else {
            let mask = self.long(u64::from(u32::MAX));
            self.binary(Binary::And, result, mask)
        };
        let saved = if write_new { owned } else { exec };
        self.set_mask(destination, saved);
        self.set_mask(EXEC_LO, if wide { result } else { owned });
        self.set_nonzero(owned, true);
        Ok(())
    }

    /// Lowers a scalar comparison.
    fn lower_comparison(&mut self, instruction: &Instruction, op: &Op) -> Result<(), Refusal> {
        let word = instruction.words[0];
        let name = op.name;
        let literal = instruction.literal();
        let uses = operand_types(op);
        let first = uses.first().copied().unwrap_or(Ty::U32);
        let second = uses.get(1).copied().unwrap_or(Ty::U32);
        let wide = is_wide(first);
        let a = self.source(half(word, 0, 8), first, 0, literal)?;
        let b = self.source(half(word, 8, 8), second, 0, literal)?;
        let flag = if let Some(rest) = name.strip_prefix("s_bitcmp") {
            let amount = self.shift_amount(b, wide);
            let shifted = self.binary(Binary::LShr, a, amount);
            let one = if wide { self.long(1) } else { self.int(1) };
            let bit = self.binary(Binary::And, shifted, one);
            let zero = if wide { self.long(0) } else { self.int(0) };
            let predicate = if rest.starts_with('0') {
                Predicate::Eq
            } else {
                Predicate::Ne
            };
            self.compare(predicate, bit, zero)
        } else {
            let predicate = scalar_predicate(name).ok_or(Refusal::Opcode(name))?;
            self.compare(predicate, a, b)
        };
        self.write(SCC, flag);
        Ok(())
    }

    /// Lowers a SOPK instruction.
    fn lower_constant(&mut self, instruction: &Instruction, op: &Op) -> Result<(), Refusal> {
        let word = instruction.words[0];
        let register = byte(word, 16, 7);
        let name = op.name;
        let raw = bits(word, 0, 16);
        let signed = self.int(i32::from(half(raw, 0, 16).cast_signed()).cast_unsigned());
        let unsigned = self.int(raw);
        match name {
            "s_movk_i32" => self.set_scalar(register, signed),
            "s_cmovk_i32" => {
                let old = self.scalar(register);
                let scc = self.read(SCC);
                let value = self.select(scc, signed, old);
                self.set_scalar(register, value);
            }
            "s_addk_i32" => {
                let old = self.scalar(register);
                let sum = self.binary(Binary::Add, old, signed);
                let overflow = self.signed_overflow(old, signed, sum, false);
                self.set_scalar(register, sum);
                self.write(SCC, overflow);
            }
            "s_mulk_i32" => {
                let old = self.scalar(register);
                let product = self.binary(Binary::Mul, old, signed);
                self.set_scalar(register, product);
            }
            "s_version" | "s_waitcnt_vscnt" | "s_waitcnt_vmcnt" | "s_waitcnt_expcnt"
            | "s_waitcnt_lgkmcnt" => {}
            "s_setreg_b32" | "s_setreg_imm32_b32" => {
                let hardware = bits(word, 0, 6);
                if hardware == POPS_PACKER {
                    return if self.section.is_empty() {
                        Err(Refusal::Feature(
                            "primitive-ordered shading outside pixel programs",
                        ))
                    } else {
                        Ok(())
                    };
                }
                if !matches!(hardware, 1 | 20 | 21) {
                    return Err(Refusal::Feature("writes of hardware registers"));
                }
                if hardware == 1 {
                    self.write_mode(instruction, name)?;
                }
            }
            _ if name.starts_with("s_cmpk_") => {
                let a = self.scalar(register);
                let predicate = scalar_predicate(name).ok_or(Refusal::Opcode(name))?;
                let b = if name.ends_with("_u32") {
                    unsigned
                } else {
                    signed
                };
                let flag = self.compare(predicate, a, b);
                self.write(SCC, flag);
            }
            _ => return Err(Refusal::Opcode(name)),
        }
        Ok(())
    }

    /// A barrier of the whole group, fencing its shared and global memory.
    pub(super) fn group_barrier(&mut self) {
        self.barrier(BARRIER);
    }

    /// A barrier of the whole group in mode `mode`.
    pub(super) fn barrier(&mut self, mode: u32) {
        let types = self.types;
        let mode = self.int(mode);
        self.call(
            Operation::Barrier,
            types.void,
            types.void,
            &[types.int],
            &[mode],
        );
    }

    /// Lowers a SOPP instruction; branches and the end are the blocks'.
    pub(super) fn lower_control(
        &mut self,
        instruction: &Instruction,
        op: &Op,
    ) -> Result<(), Refusal> {
        let name = op.name;
        match name {
            "s_barrier" => self.group_barrier(),
            "s_endpgm" | "s_branch" | "s_nop" | "s_waitcnt" | "s_sleep" | "s_setprio"
            | "s_inst_prefetch" | "s_clause" | "s_waitcnt_depctr" | "s_code_end"
            | "s_icache_inv" | "s_ttracedata" | "s_setkill" => {}
            "s_round_mode" => self.write_mode(instruction, name)?,
            "s_denorm_mode" if bits(instruction.words[0], 0, 4) == DENORMALS => {}
            "s_denorm_mode" => {
                return Err(Refusal::Feature("denormal modes other than the program's"));
            }
            _ if name.starts_with("s_cbranch_") => {}
            "s_sendmsg" if bits(instruction.words[0], 0, 4) == 0 => {}
            "s_sendmsg"
                if bits(instruction.words[0], 0, 4) == ORDERED_PS_DONE
                    && !self.section.is_empty() => {}
            _ => return Err(Refusal::Opcode(name)),
        }
        Ok(())
    }
}

/// The denormal mode programs run in: 32-bit denormals flushed, 16- and
/// 64-bit ones kept.
const DENORMALS: u32 = 0xC;

/// The hardware register a pixel wave names its packer in as its ordered
/// section starts.
pub(super) const POPS_PACKER: u32 = 25;

/// The message that ends a pixel wave's ordered section.
pub(super) const ORDERED_PS_DONE: u32 = 7;

/// The predicate of scalar comparison `name`.
fn scalar_predicate(name: &str) -> Option<Predicate> {
    let signed = name.ends_with("_i32");
    let stem = name
        .trim_start_matches("s_cmpk_")
        .trim_start_matches("s_cmp_")
        .split('_')
        .next()?;
    Some(match (stem, signed) {
        ("eq", _) => Predicate::Eq,
        ("lg", _) => Predicate::Ne,
        ("gt", true) => Predicate::SGt,
        ("ge", true) => Predicate::SGe,
        ("lt", true) => Predicate::SLt,
        ("le", true) => Predicate::SLe,
        ("gt", false) => Predicate::UGt,
        ("ge", false) => Predicate::UGe,
        ("lt", false) => Predicate::ULt,
        ("le", false) => Predicate::ULe,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use crate::signature::Signatures;
    use crate::translate::run::{addresses, compute, results, sop1, sopp, store, stored, vop1};
    use crate::translate::{Refusal, translate};

    /// Primitive-ordered shading named through its hardware register outside
    /// a pixel program is refused by name; other hardware registers as
    /// writes.
    #[test]
    fn refuses_primitive_ordered_shading_outside_pixel_programs() {
        let refusal = |register: u32| {
            let words = [0xBA80_1000 | register, 1, sopp("s_endpgm", 0)];
            translate(&compute(&words, false, 32, 0), &Signatures::default()).err()
        };
        assert_eq!(
            refusal(25),
            Some(Refusal::Feature(
                "primitive-ordered shading outside pixel programs"
            ))
        );
        assert_eq!(
            refusal(26),
            Some(Refusal::Feature("writes of hardware registers"))
        );
    }

    /// Every quad of `mask` with a bit set, all set.
    fn whole_quads(mask: u32) -> u32 {
        (0..8)
            .map(|quad| 0xF << (4 * quad))
            .filter(|&nibble| mask & nibble != 0)
            .fold(0, |filled, nibble| filled | nibble)
    }

    /// `s_wqm_b64` and `s_wqm_b32` fill every quad with a bit set, in either
    /// word of a pair.
    #[test]
    fn fills_whole_quads() {
        let user = [0x8000_0001, 0x0010_0300, 0, 0x0420_0008];
        let mut words = addresses().to_vec();
        words.extend([
            sop1("s_wqm_b64", 10, 2),
            sop1("s_wqm_b64", 12, 4),
            sop1("s_wqm_b32", 14, 3),
        ]);
        for (slot, register) in (0..).zip(10..15) {
            words.push(vop1("v_mov_b32", 5, register));
            words.extend(store(5, slot));
        }
        words.push(sopp("s_endpgm", 0));
        let Some(memory) = results(&words, false, &user) else {
            return;
        };
        let expected = [user[0], user[1], user[2], user[3], user[1]].map(whole_quads);
        for (slot, want) in expected.into_iter().enumerate() {
            assert_eq!(stored(&memory, slot, 32), &[want; 32][..], "slot {slot}");
        }
    }

    /// Rounding and denormal modes other than the program's are refused.
    #[test]
    fn refuses_other_float_modes() {
        let refused = |word: u32| {
            let program = compute(&[word, sopp("s_endpgm", 0)], false, 32, 0);
            translate(&program, &Signatures::default()).is_err()
        };
        assert!(refused(sopp("s_round_mode", 0x3)));
        assert!(!refused(sopp("s_round_mode", 0xC)));
        assert!(refused(sopp("s_denorm_mode", 0xF)));
        assert!(!refused(sopp("s_denorm_mode", 0xC)));
    }
}
