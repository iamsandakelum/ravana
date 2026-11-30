//! 16-bit and mixed-precision arithmetic: packed and mixed operations, the
//! 16-bit forms of the vector unit's operations, and the 16-bit float
//! rounding mode the program sets.
//!
//! A 16-bit result replaces one half of its register and keeps the other,
//! as the console's GFX10 vector unit does, DPP forms included; SDWA forms
//! place it as their dword says, clearing the high half when they name the
//! whole dword.
//!
//! Sums, differences, products and fused multiply-adds of 16-bit floats
//! are rounded once from their exact values, in every rounding mode, by way
//! of 32-bit floats rounded to odd. So are mixed-precision fused results
//! and interpolation, whose 32-bit fused sum is rounded to odd where it
//! falls on a 16-bit float or halfway between two, from the exact error of
//! the fused multiply-add.

use super::cfg::BasicBlock;
use super::vector::{Destination, Form};
use super::{Refusal, Translator};
use crate::dxil::op::Operation;
use crate::dxil::{Binary, Cast, Predicate, Value};
use crate::isa::{Encoding, Instruction, Op, Operand, Ty, bits, byte, half as field};

/// The `MODE` hardware register.
const MODE: u32 = 1;

/// The rounding mode that rounds to the nearest, ties to even.
pub(super) const NEAREST: u32 = 0;

/// The rounding mode that rounds toward positive infinity.
pub(super) const UP: u32 = 1;

/// The rounding mode that rounds toward negative infinity.
pub(super) const DOWN: u32 = 2;

/// The rounding mode that rounds toward zero.
const TOWARD_ZERO: u32 = 3;

/// The source field of the inline constant 1 / (2π).
const INVERSE_TWO_PI: u16 = 248;

/// The 32-bit float the inline constant 1 / (2π) gives an f32 operand of a
/// mixed-precision operation: its 16-bit value, widened.
const INVERSE_TWO_PI_WIDENED: u32 = 0x3E23_0000;

/// The source fields that name an extra DPP or SDWA dword.
const EXTRA_DWORD: [u32; 4] = [233, 234, 249, 250];

/// Opcodes of the VOP3 encoding that take operand and destination halves.
const SELECTS_HALVES: [&str; 9] = [
    "v_pack_b32_f16",
    "v_fma_f16",
    "v_med3_f16",
    "v_min3_f16",
    "v_max3_f16",
    "v_lshrrev_b16",
    "v_lshlrev_b16",
    "v_add_nc_u16",
    "v_sub_nc_u16",
];

/// The 16-bit integer operations: float inline constants give them their
/// 32-bit patterns, and they take no float modifiers.
const INTEGER_HALVES: [&str; 6] = [
    "v_lshrrev_b16",
    "v_lshlrev_b16",
    "v_add_nc_u16",
    "v_sub_nc_u16",
    "v_pk_lshlrev_b16",
    "v_pk_lshrrev_b16",
];

/// A `MODE` write: the bits it covers, and the value it puts there; `None`
/// for a value made at run time.
fn mode_write(instruction: &Instruction, name: &str) -> Option<(u32, u32, Option<u32>)> {
    let word = instruction.words[0];
    let field_bits = bits(word, 0, 16);
    if bits(field_bits, 0, 6) != MODE {
        return None;
    }
    let offset = bits(field_bits, 6, 5);
    let size = bits(field_bits, 11, 5) + 1;
    let value = (name == "s_setreg_imm32_b32").then(|| instruction.literal());
    Some((offset, size, value))
}

/// The 16-bit rounding mode after `instruction`, starting from `mode`; a
/// write of both of its bits sets it whatever it was.
fn after(instruction: &Instruction, mode: Option<u32>) -> Option<u32> {
    let name = instruction.name();
    match name {
        "s_setreg_b32" | "s_setreg_imm32_b32" => match mode_write(instruction, name) {
            Some((offset, size, value)) if offset <= 3 && offset + size > 2 => {
                let value = value?;
                let mut next = if offset <= 2 && offset + size >= 4 {
                    0
                } else {
                    mode?
                };
                for bit in 2..4 {
                    if (offset..offset + size).contains(&bit) {
                        let set = (value >> (bit - offset)) & 1;
                        next = (next & !(1 << (bit - 2))) | set << (bit - 2);
                    }
                }
                Some(next)
            }
            _ => mode,
        },
        "s_round_mode" => Some(bits(instruction.words[0], 2, 2)),
        _ => mode,
    }
}

/// The 16-bit rounding mode at the entry of each of `blocks`, round to
/// nearest at the program's start; `None` where paths disagree or a mode
/// comes from a register.
pub(super) fn entry_modes(instructions: &[Instruction], blocks: &[BasicBlock]) -> Vec<Option<u32>> {
    let mut entries: Vec<Option<Option<u32>>> = vec![None; blocks.len()];
    if let Some(first) = entries.first_mut() {
        *first = Some(Some(NEAREST));
    }
    let mut pending = vec![0_usize];
    while let Some(at) = pending.pop() {
        let Some(block) = blocks.get(at) else {
            continue;
        };
        let mut mode = entries[at].flatten();
        for instruction in instructions.get(block.start..block.end).unwrap_or(&[]) {
            mode = after(instruction, mode);
        }
        for next in block.successors() {
            let merged = match entries[next] {
                None => Some(mode),
                Some(known) if known == mode => continue,
                Some(_) => Some(None),
            };
            if merged != entries[next] {
                entries[next] = merged;
                pending.push(next);
            }
        }
    }
    entries.into_iter().map(Option::flatten).collect()
}

/// A 16-bit operand's source: its field, the half it reads, and its
/// modifiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct HalfSource {
    /// The source field.
    field: u16,
    /// Reads the high half.
    high: bool,
    /// Takes the absolute value.
    absolute: bool,
    /// Negates.
    negate: bool,
}

impl Translator<'_> {
    /// Notes a write to the `MODE` register, refusing writes of anything
    /// but the 16-bit rounding mode and 32-bit rounding other than to
    /// nearest.
    pub(super) fn write_mode(
        &mut self,
        instruction: &Instruction,
        name: &str,
    ) -> Result<(), Refusal> {
        if name == "s_round_mode" {
            if bits(instruction.words[0], 0, 2) != NEAREST {
                return Err(Refusal::Feature(
                    "32-bit float rounding other than to nearest",
                ));
            }
        } else if let Some((offset, size, _)) = mode_write(instruction, name)
            && (offset < 2 || offset + size > 4)
        {
            return Err(Refusal::Feature("mode bits other than the 16-bit rounding"));
        }
        self.round16 = after(instruction, self.round16);
        Ok(())
    }

    /// The 16-bit value in the low or `high` half of `value`.
    pub(super) fn word(&mut self, value: Value, high: bool) -> Value {
        let value = if high {
            let sixteen = self.int(16);
            self.binary(Binary::LShr, value, sixteen)
        } else {
            value
        };
        let mask = self.int(0xFFFF);
        self.binary(Binary::And, value, mask)
    }

    /// `old` with its low or `high` half replaced by the 16 bits `word`.
    pub(super) fn with_word(&mut self, old: Value, word: Value, high: bool) -> Value {
        let (keep, shift) = if high { (0xFFFF, 16) } else { (0xFFFF_0000, 0) };
        let keep = self.int(keep);
        let kept = self.binary(Binary::And, old, keep);
        let mask = self.int(0xFFFF);
        let word = self.binary(Binary::And, word, mask);
        let shift = self.int(shift);
        let placed = self.binary(Binary::Shl, word, shift);
        self.binary(Binary::Or, kept, placed)
    }

    /// The float of the 16-bit float in the low bits of `bits`, exactly.
    pub(super) fn widened(&mut self, bits: Value) -> Value {
        let types = self.types;
        self.call(
            Operation::LegacyF16ToF32,
            types.void,
            types.float,
            &[types.int],
            &[bits],
        )
    }

    /// The fused `a·b + c` of 32-bit floats as a 16-bit float in the low
    /// bits, clamped when `clamp` and rounded once from its exact value as
    /// the program's mode says, as the console's mixed-precision and
    /// interpolation results are. An exact zero is -0 rounding down unless
    /// the product and `c` are both +0.
    pub(super) fn fused_half(
        &mut self,
        [a, b, c]: [Value; 3],
        clamp: bool,
    ) -> Result<Value, Refusal> {
        let value = self.fused_to_odd(a, b, c);
        let value = if self.round16 == Some(DOWN) {
            let [a, b, c] = [a, b, c].map(|value| self.float_bits(value));
            let product = self.binary(Binary::Xor, a, b);
            let signs = self.binary(Binary::Or, product, c);
            self.zero_down(value, signs)
        } else {
            value
        };
        let value = self.clamped(value, clamp);
        self.narrowed_by(value, self.round16)
    }

    /// `value`, a sum whose addends' sign bits are in `signs`, with an exact
    /// zero signed as rounding down signs it: -0 unless both addends are +0.
    fn zero_down(&mut self, value: Value, signs: Value) -> Value {
        let zero = self.module.f32(0);
        let is_zero = self.compare(Predicate::Oeq, value, zero);
        let sign = self.int(0x8000_0000);
        let negative = self.binary(Binary::And, signs, sign);
        let signed_zero = self.float_of(negative);
        self.select(is_zero, signed_zero, value)
    }

    /// The fused `a·b + c` rounded to odd where that matters for 16 bits:
    /// the fused sum, moved a step toward the exact value where it fell on
    /// a 16-bit float or halfway between two without being exact, so that
    /// rounding it to 16 bits in any mode rounds the exact value once.
    /// Which way it was inexact, if at all, is the sign of the exact error
    /// worked out from error-free transformations (Boldo and Muller's
    /// `ErrFma`), in lanes whose sum fell so only; exact while that error
    /// stays in the 32-bit normal range.
    fn fused_to_odd(&mut self, a: Value, b: Value, c: Value) -> Value {
        let types = self.types;
        let sum = self.fused(a, b, c);
        let bits = self.float_bits(sum);
        let tail_mask = self.int(0xFFF);
        let tail = self.binary(Binary::And, bits, tail_mask);
        let none = self.int(0);
        let even_tail = self.compare(Predicate::Eq, tail, none);
        let magnitude_mask = self.int(0x7FFF_FFFF);
        let magnitude = self.binary(Binary::And, bits, magnitude_mask);
        let nonzero = self.compare(Predicate::Ne, magnitude, none);
        let close = self.binary(Binary::And, even_tail, nonzero);
        let odd = self.guarded_values(close, &[types.int], |translator| {
            let error = translator.fused_error([a, b, c], sum);
            vec![translator.odd_bits(sum, error)]
        });
        let chosen = self.select(close, odd[0], bits);
        self.float_of(chosen)
    }

    /// The error of the fused `sum` of `a·b + c`, rounded: the exact error's
    /// sign, and zero only where the sum is exact. The product's error comes
    /// exactly from a fused multiply-add, then sums of two floats and their
    /// errors bring in `c` (Boldo and Muller's `ErrFma`).
    fn fused_error(&mut self, [a, b, c]: [Value; 3], sum: Value) -> Value {
        let product = self.binary(Binary::FMul, a, b);
        let negated = self.negative(product);
        let product_error = self.fused(a, b, negated);
        let (low, low_error) = self.two_sum(c, product_error);
        let (high, high_error) = self.two_sum(product, low);
        let gap = self.binary(Binary::FSub, high, sum);
        let rest = self.binary(Binary::FAdd, gap, high_error);
        self.binary(Binary::FAdd, rest, low_error)
    }

    /// The sum of floats `x` and `y`, rounded to nearest, and its exact
    /// error (Knuth's `TwoSum`).
    fn two_sum(&mut self, x: Value, y: Value) -> (Value, Value) {
        let sum = self.binary(Binary::FAdd, x, y);
        let y_part = self.binary(Binary::FSub, sum, x);
        let x_part = self.binary(Binary::FSub, sum, y_part);
        let x_error = self.binary(Binary::FSub, x, x_part);
        let y_error = self.binary(Binary::FSub, y, y_part);
        (sum, self.binary(Binary::FAdd, x_error, y_error))
    }

    /// The bits of the float `sum`, of an exact value off it by an error of
    /// the sign of `error`, rounded to odd: `sum` where `error` is zero,
    /// else whichever of `sum` and its neighbour on the error's side is odd.
    fn odd_bits(&mut self, sum: Value, error: Value) -> Value {
        let zero = self.module.f32(0);
        let inexact = self.compare(Predicate::One, error, zero);
        let sum_bits = self.float_bits(sum);
        let error_bits = self.float_bits(error);
        let signs = self.binary(Binary::Xor, sum_bits, error_bits);
        let sign = self.int(0x8000_0000);
        let differ = self.binary(Binary::And, signs, sign);
        let none = self.int(0);
        let below = self.compare(Predicate::Ne, differ, none);
        let one = self.int(1);
        let lowered = self.binary(Binary::Sub, sum_bits, one);
        let truncated = self.select(below, lowered, sum_bits);
        let odd = self.binary(Binary::Or, truncated, one);
        self.select(inexact, odd, sum_bits)
    }

    /// The float `value` as a 16-bit float in the low bits, rounded once by
    /// `mode`: up and down step the rounding toward zero away from zero
    /// where it was inexact on their side.
    pub(super) fn narrowed_by(
        &mut self,
        value: Value,
        mode: Option<u32>,
    ) -> Result<Value, Refusal> {
        let types = self.types;
        let Some(mode) = mode else {
            return Err(Refusal::Feature("16-bit rounding in a mode not known here"));
        };
        if mode == NEAREST {
            let half = self.module.half();
            let short = self.module.int(16);
            let narrowed = self.cast(Cast::FpTrunc, value, half);
            let raw = self.cast(Cast::Bitcast, narrowed, short);
            return Ok(self.cast(Cast::ZExt, raw, types.int));
        }
        let toward = self.call(
            Operation::LegacyF32ToF16,
            types.void,
            types.int,
            &[types.float],
            &[value],
        );
        if mode == TOWARD_ZERO {
            return Ok(toward);
        }
        let back = self.widened(toward);
        let fell_short = self.compare(
            if mode == UP {
                Predicate::Olt
            } else {
                Predicate::Ogt
            },
            back,
            value,
        );
        let one = self.int(1);
        let stepped = self.binary(Binary::Add, toward, one);
        Ok(self.select(fell_short, stepped, toward))
    }

    /// The exact sum of floats `x` and `y`, rounded to odd: the sum rounded
    /// to nearest, moved a step toward zero where that rounded away from it
    /// and made odd where it was inexact, so that rounding it to 16 bits in
    /// any mode rounds the exact sum. Exact for the floats and products of
    /// 16-bit floats, whose sums' errors are never denormal.
    fn odd_sum(&mut self, x: Value, y: Value) -> Value {
        let (sum, error) = self.two_sum(x, y);
        let bits = self.odd_bits(sum, error);
        self.float_of(bits)
    }

    /// The 16 result bits of 16-bit float arithmetic `name`: a sum,
    /// difference, product or fused multiply-add of `floats`, the 32-bit
    /// floats of 16-bit ones, clamped when `clamp` and rounded once from its
    /// exact value as the program's mode says. An exact zero sum is -0
    /// rounding down unless both addends are +0, as IEEE 754 has it.
    fn half_arithmetic(
        &mut self,
        name: &'static str,
        floats: &[Value],
        clamp: bool,
    ) -> Result<Value, Refusal> {
        let float = |index: usize| floats.get(index).copied().ok_or(Refusal::Opcode(name));
        let mode = self.round16;
        let (x, y, fused) = match name {
            "v_mul_f16" | "v_pk_mul_f16" => {
                let product = self.binary(Binary::FMul, float(0)?, float(1)?);
                let value = self.clamped(product, clamp);
                return self.narrowed_by(value, mode);
            }
            "v_add_f16" | "v_pk_add_f16" => (float(0)?, float(1)?, false),
            "v_sub_f16" => (float(0)?, self.negative(float(1)?), false),
            "v_subrev_f16" => (float(1)?, self.negative(float(0)?), false),
            "v_fma_f16" | "v_fmac_f16" | "v_pk_fma_f16" => {
                let product = self.binary(Binary::FMul, float(0)?, float(1)?);
                (product, float(2)?, true)
            }
            _ => return Err(Refusal::Opcode(name)),
        };
        let value = if fused || mode != Some(NEAREST) {
            self.odd_sum(x, y)
        } else {
            self.binary(Binary::FAdd, x, y)
        };
        let value = if mode == Some(DOWN) {
            let x_bits = self.float_bits(x);
            let y_bits = self.float_bits(y);
            let either = self.binary(Binary::Or, x_bits, y_bits);
            self.zero_down(value, either)
        } else {
            value
        };
        let value = self.clamped(value, clamp);
        self.narrowed_by(value, mode)
    }

    /// The float `value` as a 16-bit float in the low bits, rounded toward
    /// zero as the texture unit narrows data: the nearest 16-bit float, one
    /// step back toward zero where it lies beyond `value`, so values past
    /// the largest finite one give it; infinities and NaNs stay as they are.
    pub(super) fn toward_zero_half(&mut self, value: Value) -> Value {
        let types = self.types;
        let half = self.module.half();
        let short = self.module.int(16);
        let narrowed = self.cast(Cast::FpTrunc, value, half);
        let raw = self.cast(Cast::Bitcast, narrowed, short);
        let nearest = self.cast(Cast::ZExt, raw, types.int);
        let back = self.cast(Cast::FpExt, narrowed, types.float);
        let size = self.float_modified(back, true, false);
        let limit = self.float_modified(value, true, false);
        let beyond = self.compare(Predicate::Ogt, size, limit);
        let one = self.int(1);
        let stepped = self.binary(Binary::Sub, nearest, one);
        self.select(beyond, stepped, nearest)
    }

    /// `value` clamped to 0 to 1, NaN giving 0, when `clamp`.
    fn clamped(&mut self, value: Value, clamp: bool) -> Value {
        if !clamp {
            return value;
        }
        let float = self.types.float;
        self.call(Operation::Saturate, float, float, &[float], &[value])
    }

    /// The bits of source field `field` of a mixed or 16-bit operation, as
    /// its operand of type `ty` takes them.
    fn half_source(
        &mut self,
        field: u16,
        ty: Ty,
        half: u8,
        literal: u32,
    ) -> Result<Value, Refusal> {
        if field == INVERSE_TWO_PI && ty == Ty::F32 {
            return Ok(self.int(INVERSE_TWO_PI_WIDENED));
        }
        self.source(field, ty, half, literal)
    }

    /// The 16-bit bits of `source`, its half picked and modified, for an
    /// `integer` operation or a float one.
    fn half_operand(
        &mut self,
        source: HalfSource,
        integer: bool,
        half: u8,
        literal: u32,
    ) -> Result<Value, Refusal> {
        let ty = if integer { Ty::U32 } else { Ty::F16 };
        let raw = self.half_source(source.field, ty, half, literal)?;
        let word = self.word(raw, source.high);
        Ok(self.modified_word(word, source.absolute, source.negate))
    }

    /// The 16-bit float bits `word`, its sign bit cleared when `absolute`
    /// and then flipped when `negate`.
    fn modified_word(&mut self, word: Value, absolute: bool, negate: bool) -> Value {
        let word = if absolute {
            let mask = self.int(0x7FFF);
            self.binary(Binary::And, word, mask)
        } else {
            word
        };
        if negate {
            let sign = self.int(0x8000);
            self.binary(Binary::Xor, word, sign)
        } else {
            word
        }
    }

    /// The 32-bit float bits `raw` as a 16-bit float in the low bits,
    /// modified, clamped when `clamp` and rounded as the program's mode
    /// says: `v_cvt_f16_f32`.
    fn half_converted(
        &mut self,
        raw: Value,
        [absolute, negate, clamp]: [bool; 3],
    ) -> Result<Value, Refusal> {
        let value = self.float_of(raw);
        let value = self.float_modified(value, absolute, negate);
        let value = self.clamped(value, clamp);
        self.narrowed_by(value, self.round16)
    }

    /// The float of a mixed operation's operand: 32 bits, or the 16-bit
    /// half `high` picks when `small`, then modified.
    fn mixed_operand(
        &mut self,
        field: u16,
        [small, high, absolute, negate]: [bool; 4],
        half: u8,
        literal: u32,
    ) -> Result<Value, Refusal> {
        let value = if small {
            let raw = self.half_source(field, Ty::F16, half, literal)?;
            let word = self.word(raw, high);
            self.widened(word)
        } else {
            let raw = self.half_source(field, Ty::F32, half, literal)?;
            self.float_of(raw)
        };
        Ok(self.float_modified(value, absolute, negate))
    }

    /// The float `value`, its absolute value taken when `absolute` and
    /// then negated when `negate`.
    pub(super) fn float_modified(&mut self, value: Value, absolute: bool, negate: bool) -> Value {
        let float = self.types.float;
        let value = if absolute {
            self.call(Operation::FAbs, float, float, &[float], &[value])
        } else {
            value
        };
        if negate { self.negative(value) } else { value }
    }

    /// The float negation of `value`.
    fn negative(&mut self, value: Value) -> Value {
        let negative_zero = self.module.f32(0x8000_0000);
        self.binary(Binary::FSub, negative_zero, value)
    }

    /// `a·b + c`, fused.
    fn fused(&mut self, a: Value, b: Value, c: Value) -> Value {
        let float = self.types.float;
        self.call(
            Operation::FMad,
            float,
            float,
            &[float, float, float],
            &[a, b, c],
        )
    }

    /// Lowers a VOP3P instruction: packed 16-bit and mixed-precision
    /// operations.
    pub(super) fn lower_packed(
        &mut self,
        instruction: &Instruction,
        op: &Op,
    ) -> Result<(), Refusal> {
        let (first, second) = (instruction.words[0], instruction.words[1]);
        let destination = byte(first, 0, 8);
        let negate_high = bits(first, 8, 3);
        let select = bits(first, 11, 3);
        let select_high = bits(second, 27, 2) | bits(first, 14, 1) << 2;
        let clamp = bits(first, 15, 1) != 0;
        let negate_low = bits(second, 29, 3);
        let fields = [0, 9, 18].map(|shift| field(second, shift, 9));
        let literal = instruction.literal();
        let name = op.name;
        for half in 0..self.halves {
            let flag = |set: u32, index: u32| bits(set, index, 1) != 0;
            let result = if name.starts_with("v_fma_mix") {
                let mut operands = [self.int(0); 3];
                for (operand, (index, &source)) in operands.iter_mut().zip((0..).zip(&fields)) {
                    let modifiers = [
                        flag(select_high, index),
                        flag(select, index),
                        flag(negate_high, index),
                        flag(negate_low, index),
                    ];
                    *operand = self.mixed_operand(source, modifiers, half, literal)?;
                }
                if name == "v_fma_mix_f32" {
                    let [a, b, c] = operands;
                    let sum = self.fused(a, b, c);
                    let sum = self.clamped(sum, clamp);
                    self.float_bits(sum)
                } else {
                    let narrowed = self.fused_half(operands, clamp)?;
                    let old = self.vgpr(destination, half);
                    self.with_word(old, narrowed, name == "v_fma_mixhi_f16")
                }
            } else {
                let mut words = [self.int(0); 2];
                for (word, high) in words.iter_mut().zip([false, true]) {
                    let (selects, negates) = if high {
                        (select_high, negate_high)
                    } else {
                        (select, negate_low)
                    };
                    let sources: Vec<HalfSource> = (0..3)
                        .zip(&fields)
                        .map(|(index, &source)| HalfSource {
                            field: source,
                            high: flag(selects, index),
                            absolute: false,
                            negate: flag(negates, index),
                        })
                        .collect();
                    *word = self.packed_half(name, &sources, clamp, half, literal)?;
                }
                let [low, high] = words;
                let sixteen = self.int(16);
                let high = self.binary(Binary::Shl, high, sixteen);
                self.binary(Binary::Or, low, high)
            };
            self.set_vgpr(destination, half, result);
        }
        Ok(())
    }

    /// One half's result of packed operation `name` on `sources`.
    fn packed_half(
        &mut self,
        name: &'static str,
        sources: &[HalfSource],
        clamp: bool,
        half: u8,
        literal: u32,
    ) -> Result<Value, Refusal> {
        let integer = matches!(name, "v_pk_lshlrev_b16" | "v_pk_lshrrev_b16");
        let mut words = Vec::with_capacity(3);
        for &source in sources {
            let source = if integer {
                HalfSource {
                    negate: false,
                    ..source
                }
            } else {
                source
            };
            words.push(self.half_operand(source, integer, half, literal)?);
        }
        let &[a, b, c] = words.as_slice() else {
            return Err(Refusal::Opcode(name));
        };
        match name {
            "v_pk_lshlrev_b16" | "v_pk_lshrrev_b16" => {
                if clamp {
                    return Err(Refusal::Feature("clamped packed integers"));
                }
                let fifteen = self.int(15);
                let amount = self.binary(Binary::And, a, fifteen);
                let shift = if name == "v_pk_lshlrev_b16" {
                    Binary::Shl
                } else {
                    Binary::LShr
                };
                let shifted = self.binary(shift, b, amount);
                let mask = self.int(0xFFFF);
                Ok(self.binary(Binary::And, shifted, mask))
            }
            "v_pk_max_f16" | "v_pk_min_f16" => {
                let picked = self.half_extreme(a, b, name == "v_pk_max_f16");
                self.clamped_word(picked, clamp)
            }
            "v_pk_fma_f16" | "v_pk_add_f16" | "v_pk_mul_f16" => {
                let floats = [a, b, c].map(|word| self.widened(word));
                self.half_arithmetic(name, &floats, clamp)
            }
            _ => Err(Refusal::Opcode(name)),
        }
    }

    /// The 16-bit float `word` clamped to 0 to 1 when `clamp`, which rounds
    /// nothing.
    fn clamped_word(&mut self, word: Value, clamp: bool) -> Result<Value, Refusal> {
        if !clamp {
            return Ok(word);
        }
        let value = self.widened(word);
        let value = self.clamped(value, true);
        self.narrowed_by(value, Some(NEAREST))
    }

    /// The median of 16-bit floats `a`, `b` and `c` as `v_med3_f16` picks
    /// it: the larger of the two besides the first operand that is the
    /// largest. The ISA takes the least instead where one is a NaN, which
    /// this gives too when no more than one operand can be a NaN, as
    /// `check_median` makes sure.
    fn half_median(&mut self, a: Value, b: Value, c: Value) -> Value {
        let high = self.half_extreme(a, b, true);
        let largest = self.half_extreme(high, c, true);
        let beside_a = self.half_extreme(b, c, true);
        let beside_b = self.half_extreme(a, c, true);
        let is_a = self.compare(Predicate::Eq, largest, a);
        let is_b = self.compare(Predicate::Eq, largest, b);
        let median = self.select(is_b, beside_b, high);
        self.select(is_a, beside_a, median)
    }

    /// The larger, or smaller unless `larger`, of 16-bit floats `a` and `b`
    /// as the console picks them: a NaN gives the other operand, and +0 is
    /// larger than -0.
    fn half_extreme(&mut self, a: Value, b: Value, larger: bool) -> Value {
        let (x, y) = (self.widened(a), self.widened(b));
        let a_nan = self.compare(Predicate::Uno, x, x);
        let b_nan = self.compare(Predicate::Uno, y, y);
        let beyond = self.compare(
            if larger {
                Predicate::Ogt
            } else {
                Predicate::Olt
            },
            x,
            y,
        );
        let equal = self.compare(Predicate::Oeq, x, y);
        let joined = self.binary(if larger { Binary::And } else { Binary::Or }, a, b);
        let ordered = self.select(beyond, a, b);
        let picked = self.select(equal, joined, ordered);
        let picked = self.select(b_nan, a, picked);
        self.select(a_nan, b, picked)
    }

    /// Lowers a 16-bit operation of the vector unit; whether it was one.
    pub(super) fn lower_half(
        &mut self,
        instruction: &Instruction,
        op: &Op,
    ) -> Result<bool, Refusal> {
        let name = op.name;
        let small = name.ends_with("_f16") || name.ends_with("_b16") || name.ends_with("_u16");
        let ours = small
            && !name.starts_with("v_cmp")
            && !name.starts_with("v_interp")
            && !name.starts_with("v_dot");
        if !(ours || name == "v_cvt_f16_f32" || name == "v_pack_b32_f16") || name == "v_cvt_f32_f16"
        {
            return Ok(false);
        }
        let first = instruction.words[0];
        let vop3 = instruction.encoding == Encoding::Vop3;
        if !vop3 && EXTRA_DWORD.contains(&bits(first, 0, 9)) {
            self.lower_half_extra(instruction, op)?;
            return Ok(true);
        }
        let shape = HalfShape::decode(instruction, name)?;
        for half in 0..self.halves {
            let result = self.half_result(name, &shape, half, instruction.literal())?;
            self.set_vgpr(shape.destination, half, result);
        }
        Ok(true)
    }

    /// Lowers the SDWA or DPP form of 16-bit operation `op`: SDWA picks its
    /// sources' words and places its result as its dword says, and DPP reads
    /// the first source from another lane and writes the low half, keeping
    /// the high one.
    fn lower_half_extra(&mut self, instruction: &Instruction, op: &Op) -> Result<(), Refusal> {
        let name = op.name;
        let form = Form::decode(instruction, op)?;
        let Destination::Vector(register) = form.destination else {
            return Err(Refusal::Opcode(name));
        };
        if form.output_scale != 0 {
            return Err(Refusal::Feature("output scaling of 16-bit results"));
        }
        let uses: Vec<Ty> = op.uses.iter().copied().filter(|ty| ty.encoded()).collect();
        let literal = instruction.literal();
        for half in 0..self.halves {
            let mut enable = None;
            let mut operands = Vec::with_capacity(form.sources.len());
            for (index, (source, &ty)) in (0_usize..).zip(form.sources.iter().zip(&uses)) {
                let value = if let (0, Some(lanes)) = (index, form.lanes) {
                    let (moved, writes) = self.moved_source(lanes, half)?;
                    enable = Some(writes);
                    moved
                } else {
                    let value = self.source(source.field, ty, half, literal)?;
                    self.select_part(value, source.part, source.extend, ty)
                };
                operands.push(if ty == Ty::F16 {
                    let word = self.word(value, false);
                    self.modified_word(word, source.absolute, source.negate)
                } else {
                    value
                });
            }
            let result = if name == "v_cvt_f16_f32" {
                let &[raw] = operands.as_slice() else {
                    return Err(Refusal::Opcode(name));
                };
                let source = form.sources.first().ok_or(Refusal::Opcode(name))?;
                self.half_converted(raw, [source.absolute, source.negate, form.clamp])?
            } else if uses.iter().all(|&ty| ty == Ty::F16) {
                self.half_value_of(name, &operands, form.clamp)?
            } else {
                return Err(Refusal::Opcode(name));
            };
            let value = if let Some(placement) = form.placement {
                self.place(result, placement, register, half)
            } else {
                let old = self.vgpr(register, half);
                self.with_word(old, result, false)
            };
            match enable {
                Some(enable) => self.set_vgpr_where(register, half, value, enable),
                None => self.set_vgpr(register, half, value),
            }
        }
        Ok(())
    }

    /// One half's new destination value of 16-bit operation `name`.
    fn half_result(
        &mut self,
        name: &'static str,
        shape: &HalfShape,
        half: u8,
        literal: u32,
    ) -> Result<Value, Refusal> {
        let old = self.vgpr(shape.destination, half);
        if name == "v_cvt_f16_f32" {
            let source = shape
                .sources
                .first()
                .copied()
                .ok_or(Refusal::Opcode(name))?;
            let raw = self.source(source.field, Ty::F32, half, literal)?;
            let narrowed =
                self.half_converted(raw, [source.absolute, source.negate, shape.clamp])?;
            return Ok(self.with_word(old, narrowed, shape.high_result));
        }
        let integer = INTEGER_HALVES.contains(&name);
        let mut words = Vec::with_capacity(shape.sources.len());
        for &source in &shape.sources {
            words.push(self.half_operand(source, integer, half, literal)?);
        }
        if name == "v_pack_b32_f16" {
            let low = words.first().copied().ok_or(Refusal::Opcode(name))?;
            let high = words.get(1).copied().ok_or(Refusal::Opcode(name))?;
            let sixteen = self.int(16);
            let high = self.binary(Binary::Shl, high, sixteen);
            return Ok(self.binary(Binary::Or, low, high));
        }
        let word = self.half_value_of(name, &words, shape.clamp)?;
        Ok(self.with_word(old, word, shape.high_result))
    }

    /// The 16 result bits of operation `name` on 16-bit operands `words`.
    fn half_value_of(
        &mut self,
        name: &'static str,
        words: &[Value],
        clamp: bool,
    ) -> Result<Value, Refusal> {
        let operand = |index: usize| words.get(index).copied().ok_or(Refusal::Opcode(name));
        let integer = |translator: &mut Self, operation: Binary, a: Value, b: Value| {
            let value = translator.binary(operation, a, b);
            let mask = translator.int(0xFFFF);
            translator.binary(Binary::And, value, mask)
        };
        if clamp && (name.ends_with("_b16") || name.ends_with("_u16")) {
            return Err(Refusal::Feature("clamped 16-bit integers"));
        }
        match name {
            "v_lshrrev_b16" | "v_lshlrev_b16" => {
                let fifteen = self.int(15);
                let amount = self.binary(Binary::And, operand(0)?, fifteen);
                let shift = if name == "v_lshrrev_b16" {
                    Binary::LShr
                } else {
                    Binary::Shl
                };
                return Ok(integer(self, shift, operand(1)?, amount));
            }
            "v_add_nc_u16" => return Ok(integer(self, Binary::Add, operand(0)?, operand(1)?)),
            "v_sub_nc_u16" => return Ok(integer(self, Binary::Sub, operand(0)?, operand(1)?)),
            "v_max_f16" | "v_min_f16" => {
                let picked = self.half_extreme(operand(0)?, operand(1)?, name == "v_max_f16");
                return self.clamped_word(picked, clamp);
            }
            "v_med3_f16" => {
                let median = self.half_median(operand(0)?, operand(1)?, operand(2)?);
                return self.clamped_word(median, clamp);
            }
            "v_min3_f16" | "v_max3_f16" => {
                let larger = name == "v_max3_f16";
                let first = self.half_extreme(operand(0)?, operand(1)?, larger);
                let picked = self.half_extreme(first, operand(2)?, larger);
                return self.clamped_word(picked, clamp);
            }
            _ => {}
        }
        let floats: Vec<Value> = words.iter().map(|&word| self.widened(word)).collect();
        let float = |index: usize| floats.get(index).copied().ok_or(Refusal::Opcode(name));
        let types = self.types;
        let unary = |translator: &mut Self, operation: Operation, value: Value| {
            translator.call(
                operation,
                types.float,
                types.float,
                &[types.float],
                &[value],
            )
        };
        let value = match name {
            "v_add_f16" | "v_sub_f16" | "v_subrev_f16" | "v_mul_f16" | "v_fma_f16"
            | "v_fmac_f16" => return self.half_arithmetic(name, &floats, clamp),
            "v_rcp_f16" => {
                let one = self.module.f32(1.0_f32.to_bits());
                self.binary(Binary::FDiv, one, float(0)?)
            }
            "v_sqrt_f16" => unary(self, Operation::Sqrt, float(0)?),
            "v_rsq_f16" => unary(self, Operation::Rsqrt, float(0)?),
            "v_exp_f16" => unary(self, Operation::Exp, float(0)?),
            "v_log_f16" => unary(self, Operation::Log, float(0)?),
            "v_trunc_f16" => unary(self, Operation::RoundZ, float(0)?),
            "v_floor_f16" => unary(self, Operation::RoundNi, float(0)?),
            "v_ceil_f16" => unary(self, Operation::RoundPi, float(0)?),
            "v_rndne_f16" => unary(self, Operation::RoundNe, float(0)?),
            "v_sin_f16" | "v_cos_f16" => {
                let turns = unary(self, Operation::Frc, float(0)?);
                let full = self.module.f32(std::f32::consts::TAU.to_bits());
                let angle = self.binary(Binary::FMul, turns, full);
                unary(
                    self,
                    if name == "v_sin_f16" {
                        Operation::Sin
                    } else {
                        Operation::Cos
                    },
                    angle,
                )
            }
            _ => return Err(Refusal::Opcode(name)),
        };
        let value = self.clamped(value, clamp);
        self.narrowed_by(value, Some(NEAREST))
    }
}

/// The 16-bit float `source` reads, modified, when it is a constant;
/// `None` for registers.
fn constant_half(source: HalfSource, literal: u32) -> Option<u32> {
    let raw = match Operand::source(source.field, literal) {
        Operand::Int(value) => i32::from(value).cast_unsigned(),
        Operand::Float(value) => u32::from(super::half_bits(value.value())),
        Operand::Literal(value) => value,
        Operand::Null => 0,
        _ => return None,
    };
    let word = if source.high { raw >> 16 } else { raw & 0xFFFF };
    let word = if source.absolute { word & 0x7FFF } else { word };
    Some(if source.negate { word ^ 0x8000 } else { word })
}

/// Refuses a `v_med3_f16` whose median AMD's documents leave open: unless
/// its operands are constants that are neither zeros nor NaNs but for one,
/// its first or second, they may hold zeros of both signs, which the ISA's
/// median orders by a comparison it does not define, or a signalling NaN
/// last, which LLVM finds gives a quiet NaN rather than the ISA's minimum.
fn check_median(sources: &[HalfSource], literal: u32) -> Result<(), Refusal> {
    let refusal = Refusal::Feature(
        "16-bit medians that may meet zeros of both signs or a signalling NaN last",
    );
    let mut varying = false;
    for (index, &source) in sources.iter().enumerate() {
        match constant_half(source, literal) {
            Some(bits) if (1..=0x7C00).contains(&(bits & 0x7FFF)) => {}
            None if !varying && index < 2 => varying = true,
            _ => return Err(refusal),
        }
    }
    Ok(())
}

/// A 16-bit operation's fields, whatever its encoding.
#[derive(Debug, Clone, PartialEq, Eq)]
struct HalfShape {
    /// The destination register.
    destination: u8,
    /// The sources.
    sources: Vec<HalfSource>,
    /// Whether the result goes to the destination's high half.
    high_result: bool,
    /// Whether the result is clamped.
    clamp: bool,
}

impl HalfShape {
    /// The fields of 16-bit operation `name` in `instruction`.
    fn decode(instruction: &Instruction, name: &str) -> Result<Self, Refusal> {
        let (first, second) = (instruction.words[0], instruction.words[1]);
        let plain = |source: u16| HalfSource {
            field: source,
            high: false,
            absolute: false,
            negate: false,
        };
        let count = match name {
            "v_fma_f16" | "v_fmac_f16" | "v_med3_f16" | "v_min3_f16" | "v_max3_f16" => 3,
            "v_cvt_f16_f32" | "v_rcp_f16" | "v_sqrt_f16" | "v_rsq_f16" | "v_exp_f16"
            | "v_log_f16" | "v_trunc_f16" | "v_floor_f16" | "v_ceil_f16" | "v_rndne_f16"
            | "v_sin_f16" | "v_cos_f16" => 1,
            _ => 2,
        };
        match instruction.encoding {
            Encoding::Vop1 | Encoding::Vop2 => {
                let destination = byte(first, 17, 8);
                let mut sources = vec![plain(field(first, 0, 9))];
                if instruction.encoding == Encoding::Vop2 {
                    sources.push(plain(256 + field(first, 9, 8)));
                }
                if name == "v_fmac_f16" {
                    sources.push(plain(256 + u16::from(destination)));
                }
                sources.truncate(count);
                Ok(Self {
                    destination,
                    sources,
                    high_result: false,
                    clamp: false,
                })
            }
            Encoding::Vop3 => {
                let select = bits(first, 11, 4);
                if select != 0 && !SELECTS_HALVES.contains(&name) {
                    return Err(Refusal::Feature("16-bit halves on this operation"));
                }
                let destination = byte(first, 0, 8);
                let absolute = bits(first, 8, 3);
                let negate = bits(second, 29, 3);
                if INTEGER_HALVES.contains(&name) && (absolute != 0 || negate != 0) {
                    return Err(Refusal::Feature("float modifiers on 16-bit integers"));
                }
                if bits(second, 27, 2) != 0 {
                    return Err(Refusal::Feature("output scaling of 16-bit results"));
                }
                let mut sources: Vec<HalfSource> = (0..3_u32)
                    .map(|index| HalfSource {
                        field: field(second, 9 * index, 9),
                        high: bits(select, index, 1) != 0,
                        absolute: bits(absolute, index, 1) != 0,
                        negate: bits(negate, index, 1) != 0,
                    })
                    .collect();
                if name == "v_fmac_f16"
                    && let Some(tied) = sources.get_mut(2)
                {
                    *tied = plain(256 + u16::from(destination));
                }
                sources.truncate(count);
                if name == "v_med3_f16" {
                    check_median(&sources, instruction.literal())?;
                }
                Ok(Self {
                    destination,
                    sources,
                    high_result: bits(select, 3, 1) != 0 && name != "v_pack_b32_f16",
                    clamp: bits(first, 15, 1) != 0,
                })
            }
            _ => Err(Refusal::Opcode("a 16-bit operation in this encoding")),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::isa::Encoding;
    use crate::signature::Signatures;
    use crate::translate::run::{
        BASE, DPP8, DPP16, LITERAL, SDWA, SLOT, check_slots, compute, dpp8, dpp16, filled, global,
        inline, mode_bits, opcode, rounding, run, sdwa, slot_prologue, sopc, sopp, store_slot, v,
        vop1, vop2,
    };
    use crate::translate::{Refusal, translate};

    /// The words of `parts`, in order.
    fn assemble(parts: &[&[u32]]) -> Vec<u32> {
        parts.concat()
    }

    /// A packed or mixed operation: per source, whether the low result
    /// half reads the high half (`select`), whether the high result half
    /// does (`select_high`), and the negations of each.
    fn vop3p(
        name: &str,
        destination: u32,
        sources: [u32; 3],
        [select, select_high]: [u32; 2],
        [negate_low, negate_high]: [u32; 2],
    ) -> [u32; 2] {
        [
            0xCC << 24
                | opcode(Encoding::Vop3p, name) << 16
                | (select_high >> 2 & 1) << 14
                | select << 11
                | negate_high << 8
                | destination,
            negate_low << 29
                | (select_high & 3) << 27
                | sources[2] << 18
                | sources[1] << 9
                | sources[0],
        ]
    }

    /// A VOP3 operation with operand and destination halves `select`.
    fn vop3(name: &str, destination: u32, sources: [u32; 3], select: u32) -> [u32; 2] {
        [
            0x35 << 26 | opcode(Encoding::Vop3, name) << 16 | select << 11 | destination,
            sources[2] << 18 | sources[1] << 9 | sources[0],
        ]
    }

    /// The float a 16-bit float's bits stand for.
    fn wide(bits: u16) -> f64 {
        let sign = if bits & 0x8000 == 0 { 1.0 } else { -1.0 };
        let exponent = i32::from((bits >> 10) & 0x1F);
        let mantissa = f64::from(bits & 0x3FF);
        match exponent {
            0 => sign * mantissa * 2_f64.powi(-24),
            31 if mantissa == 0.0 => sign * f64::INFINITY,
            31 => f64::NAN,
            _ => sign * (1.0 + mantissa / 1024.0) * 2_f64.powi(exponent - 15),
        }
    }

    /// The 16-bit float nearest `value`, ties to even, or the one toward
    /// zero, overflowing to infinity or saturating as each rounding does.
    fn narrow(value: f64, nearest: bool) -> u16 {
        let sign = if value < 0.0 { 0x8000 } else { 0 };
        let magnitude = value.abs();
        if nearest && magnitude >= 65520.0 {
            return sign | 0x7C00;
        }
        let below = (0..0x7C00_u16)
            .rev()
            .find(|&bits| wide(bits) <= magnitude)
            .unwrap_or(0);
        if !nearest {
            return sign | below;
        }
        let above = below + 1;
        let (low, high) = (magnitude - wide(below), wide(above) - magnitude);
        let up = match high.total_cmp(&low) {
            std::cmp::Ordering::Less => true,
            std::cmp::Ordering::Equal => below & 1 == 1,
            std::cmp::Ordering::Greater => false,
        };
        sign | if up { above } else { below }
    }

    /// The 32-bit float of normal 16-bit float bits `bits`, exactly.
    fn single(bits: u16) -> f32 {
        let bits = u32::from(bits);
        let exponent = (bits >> 10) & 0x1F;
        f32::from_bits((bits & 0x8000) << 16 | (exponent + 112) << 23 | (bits & 0x3FF) << 13)
    }

    /// Conversions to 16 bits round to nearest by default and toward zero
    /// in the mode the program sets, and keep the register's other half.
    #[test]
    fn converts_to_half_floats() {
        let inputs: [f32; 16] = [
            1.0,
            1.0 / 3.0,
            1.000_488_3,
            1.000_732_4,
            65519.0,
            65520.0,
            70000.0,
            1.0e-6,
            -2.5,
            0.7,
            -0.123_456,
            3.0e-5,
            1234.567,
            -65536.0,
            0.000_061_04,
            2.0e-8,
        ];
        let words = assemble(&[
            &[vop2("v_lshlrev_b32", 6, inline(2), v(0))],
            &global("global_load_dword", 6, 0, 0, 1, 0, false),
            &[vop1("v_mov_b32", 2, LITERAL), 0xABCD_0000],
            &[vop1("v_mov_b32", 3, LITERAL), 0x1234_0000],
            &[sopp("s_waitcnt", 0)],
            &[vop1("v_cvt_f16_f32", 2, v(1))],
            &rounding(3),
            &[vop1("v_cvt_f16_f32", 3, v(1))],
            &rounding(0),
            &[vop1("v_mov_b32", 4, LITERAL), 0x5678_0000],
            &[sopp("s_round_mode", 0xC)],
            &[vop1("v_cvt_f16_f32", 4, v(1))],
            &[sopp("s_round_mode", 0)],
            &global("global_store_dword", 6, 2, 0, 0, 128, false),
            &global("global_store_dword", 6, 3, 0, 0, 256, false),
            &global("global_store_dword", 6, 4, 0, 0, 384, false),
            &[sopp("s_endpgm", 0)],
        ]);
        let mut memory = vec![0_u32; 128];
        for (slot, value) in memory.iter_mut().zip(inputs.iter().cycle()) {
            *slot = value.to_bits();
        }
        let input = memory.clone();
        let Some(memory) = run(&compute(&words, false, 32, 0), 1, &[BASE, 0], &memory) else {
            return;
        };
        for lane in 0..32 {
            let value = f64::from(f32::from_bits(input[lane]));
            let nearest = 0xABCD_0000 | u32::from(narrow(value, true));
            let toward = 0x1234_0000 | u32::from(narrow(value, false));
            assert_eq!(memory[32 + lane], nearest, "nearest {value}");
            assert_eq!(memory[64 + lane], toward, "toward zero {value}");
            let set = 0x5678_0000 | u32::from(narrow(value, false));
            assert_eq!(
                memory[96 + lane],
                set,
                "toward zero, set in the block {value}"
            );
        }
    }

    /// Where paths in different modes meet, writing both rounding bits
    /// sets the mode again, and writing one leaves it unknown.
    #[test]
    fn sets_the_mode_where_paths_meet() {
        let branch = [sopc("s_cmp_eq_u32", 2, 3), sopp("s_cbranch_scc1", 2)];
        let words = assemble(&[
            &[vop2("v_lshlrev_b32", 6, inline(2), v(0))],
            &global("global_load_dword", 6, 0, 0, 1, 0, false),
            &[vop1("v_mov_b32", 2, LITERAL), 0xABCD_0000],
            &[vop1("v_mov_b32", 3, LITERAL), 0x1234_0000],
            &[sopp("s_waitcnt", 0)],
            &rounding(3),
            &branch,
            &rounding(0),
            &rounding(3),
            &[vop1("v_cvt_f16_f32", 2, v(1))],
            &branch,
            &rounding(0),
            &rounding(0),
            &[vop1("v_cvt_f16_f32", 3, v(1))],
            &global("global_store_dword", 6, 2, 0, 0, 128, false),
            &global("global_store_dword", 6, 3, 0, 0, 256, false),
            &[sopp("s_endpgm", 0)],
        ]);
        let inputs: [f32; 8] = [
            0.7,
            1.0 / 3.0,
            1.000_732_4,
            65520.0,
            -2.7,
            3.0e-5,
            -0.1,
            1.0,
        ];
        let mut memory = vec![0_u32; 96];
        for (slot, value) in memory.iter_mut().zip(inputs.iter().cycle()) {
            *slot = value.to_bits();
        }
        let input = memory.clone();
        let partial = assemble(&[
            &rounding(3),
            &branch,
            &rounding(0),
            &mode_bits(2, 1, 1),
            &[vop1("v_cvt_f16_f32", 2, v(1)), sopp("s_endpgm", 0)],
        ]);
        assert_eq!(
            translate(&compute(&partial, false, 32, 0), &Signatures::default()).err(),
            Some(Refusal::Feature("16-bit rounding in a mode not known here"))
        );
        let Some(memory) = run(&compute(&words, false, 32, 0), 1, &[BASE, 0], &memory) else {
            return;
        };
        for lane in 0..32 {
            let value = f64::from(f32::from_bits(input[lane]));
            let toward = 0xABCD_0000 | u32::from(narrow(value, false));
            let nearest = 0x1234_0000 | u32::from(narrow(value, true));
            assert_eq!(memory[32 + lane], toward, "toward zero {value}");
            assert_eq!(memory[64 + lane], nearest, "nearest {value}");
        }
    }

    /// Mixed and packed operations pick halves, keep the other half where
    /// they write one, and round their 16-bit results to nearest.
    #[test]
    fn mixes_and_packs() {
        let pairs: [(u16, u16, f32); 8] = [
            (0x3C00, 0x4000, 0.5),
            (0x3555, 0xC100, -1.25),
            (0x5640, 0x2E66, 3.0),
            (0xB800, 0x3A00, 0.0),
            (0x7000, 0x0400, -7.5),
            (0x4248, 0x4248, 1.0e-3),
            (0x1234, 0x5678, 2.0),
            (0x3E00, 0xBE00, 100.0),
        ];
        let words = assemble(&[
            &[vop2("v_lshlrev_b32", 6, inline(2), v(0))],
            &global("global_load_dword", 6, 0, 0, 1, 0, false),
            &global("global_load_dword", 6, 0, 0, 2, 128, false),
            &[vop1("v_mov_b32", 4, LITERAL), 0x5555_0000],
            &[sopp("s_waitcnt", 0)],
            &vop3p(
                "v_fma_mix_f32",
                3,
                [v(1), v(1), v(2)],
                [0b010, 0b011],
                [0, 0],
            ),
            &vop3p(
                "v_fma_mixlo_f16",
                4,
                [v(1), v(1), v(2)],
                [0b010, 0b011],
                [0, 0],
            ),
            &vop3p("v_pk_add_f16", 5, [v(1), v(1), 0], [0b000, 0b011], [0, 0]),
            &vop3p(
                "v_pk_mul_f16",
                7,
                [v(1), v(1), 0],
                [0b001, 0b010],
                [0b10, 0],
            ),
            &vop3("v_pack_b32_f16", 8, [v(1), v(1), 0], 0b0001),
            &global("global_store_dword", 6, 3, 0, 0, 256, false),
            &global("global_store_dword", 6, 4, 0, 0, 384, false),
            &global("global_store_dword", 6, 5, 0, 0, 512, false),
            &global("global_store_dword", 6, 7, 0, 0, 640, false),
            &global("global_store_dword", 6, 8, 0, 0, 768, false),
            &[sopp("s_endpgm", 0)],
        ]);
        let mut memory = vec![0_u32; 224];
        for (lane, &(low, high, wide_value)) in (0_usize..32).zip(pairs.iter().cycle()) {
            memory[lane] = u32::from(low) | u32::from(high) << 16;
            memory[32 + lane] = wide_value.to_bits();
        }
        let input = memory.clone();
        let Some(memory) = run(&compute(&words, false, 32, 0), 1, &[BASE, 0], &memory) else {
            return;
        };
        for lane in 0..32 {
            let low = u16::try_from(input[lane] & 0xFFFF).unwrap();
            let high = u16::try_from(input[lane] >> 16).unwrap();
            let (a, b) = (wide(low), wide(high));
            let c = f32::from_bits(input[32 + lane]);
            let fused = single(low).mul_add(single(high), c);
            assert_eq!(memory[64 + lane], fused.to_bits(), "mix {lane}");
            let mixed = 0x5555_0000 | rounded_mixed(single(low), single(high), c, 0);
            assert_eq!(memory[96 + lane], mixed, "mixlo {lane}");
            let sums = u32::from(narrow(a + a, true)) | u32::from(narrow(b + b, true)) << 16;
            assert_eq!(memory[128 + lane], sums, "pk_add {lane}");
            let product = narrow(-(a * b), true);
            let products = u32::from(product) | u32::from(narrow(a * b, true)) << 16;
            assert_eq!(memory[160 + lane], products, "pk_mul {lane}");
            assert_eq!(
                memory[192 + lane],
                u32::from(high) | u32::from(low) << 16,
                "pack {lane}"
            );
        }
    }

    /// Float constants give 16-bit integer operations their 32-bit
    /// patterns, whose low halves are zero for 1.0 and 0.5.
    #[test]
    fn gives_integers_wide_constants() {
        let words = assemble(&[
            &[vop2("v_lshlrev_b32", 6, inline(2), v(0))],
            &[vop1("v_mov_b32", 5, LITERAL), 0xABCD_0000],
            &[vop1("v_mov_b32", 7, LITERAL), 0x1234_0000],
            &vop3("v_add_nc_u16", 5, [v(0), 242, 0], 0),
            &vop3("v_lshlrev_b16", 7, [inline(1), 240, 0], 0),
            &global("global_store_dword", 6, 5, 0, 0, 0, false),
            &global("global_store_dword", 6, 7, 0, 0, 128, false),
            &[sopp("s_endpgm", 0)],
        ]);
        let Some(memory) = run(&compute(&words, false, 32, 0), 1, &[BASE, 0], &[0; 64]) else {
            return;
        };
        for (lane, &sum) in (0_u32..).zip(&memory[..32]) {
            assert_eq!(sum, 0xABCD_0000 | lane, "sum {lane}");
        }
        assert_eq!(&memory[32..64], &[0x1234_0000; 32][..]);
    }

    /// The SDWA select field value of a register's low word.
    const WORD_0: u32 = 4;

    /// The SDWA select field value of a register's high word.
    const WORD_1: u32 = 5;

    /// The SDWA select field value of a whole dword.
    const DWORD: u32 = 6;

    /// The SDWA `dst_unused` value that clears the rest of the register.
    const PAD: u32 = 0;

    /// The SDWA `dst_unused` value that sign extends the part written.
    const EXTEND: u32 = 1;

    /// The SDWA `dst_unused` value that keeps the rest of the register.
    const PRESERVE: u32 = 2;

    /// The SDWA bit that clamps the result.
    const CLAMP: u32 = 1 << 13;

    /// The SDWA bit that negates the first source.
    const NEGATE_FIRST: u32 = 1 << 20;

    /// The SDWA bit that takes the first source's absolute value.
    const ABSOLUTE_FIRST: u32 = 1 << 21;

    /// The SDWA bit that reads the first source from a scalar register.
    const SCALAR_FIRST: u32 = 1 << 23;

    /// The SDWA bit that takes the second source's absolute value.
    const ABSOLUTE_SECOND: u32 = 1 << 29;

    /// The SDWA bit that reads the second source from a scalar register.
    const SCALAR_SECOND: u32 = 1 << 31;

    /// The 16-bit word of `value` at `high` or the low one.
    fn word_of(value: u32, high: bool) -> u16 {
        u16::try_from(if high { value >> 16 } else { value & 0xFFFF }).unwrap()
    }

    /// The 16-bit float nearest the float `value`, ties to even.
    fn nearest_half(value: f64) -> u32 {
        u32::from(narrow(value, true))
    }

    /// SDWA conversions to 16 bits land in the word their dword names,
    /// clearing, sign extending or keeping the rest, from modified vector
    /// and scalar sources, clamped and rounded in the program's mode.
    #[test]
    fn converts_into_parts_of_registers() {
        let floats: [f32; 16] = [
            0.7,
            1.0 / 3.0,
            1.000_488_3,
            -2.5,
            65519.0,
            65520.0,
            70000.0,
            1.0e-6,
            3.0e-5,
            -0.123_456,
            1234.567,
            2.0e-8,
            0.5,
            1.5,
            -0.25,
            -100.0,
        ];
        let x = filled(&floats.map(f32::to_bits));
        let old = filled(&[
            0x1234_5678,
            0x8765_4321,
            0xFFFF_FFFF,
            0x0000_8001,
            0x7FFF_0000,
        ]);
        let convert = |destination: u32, extra: u32| {
            [
                vop1("v_mov_b32", destination, v(2)),
                vop1("v_cvt_f16_f32", destination, SDWA),
                extra,
            ]
        };
        let mut words = slot_prologue(2);
        words.extend(convert(3, sdwa(1, [DWORD, DWORD], WORD_1, PRESERVE)));
        words.extend(convert(4, sdwa(1, [DWORD, DWORD], WORD_1, PAD)));
        words.extend(convert(5, sdwa(1, [DWORD, DWORD], DWORD, PRESERVE)));
        words.extend(convert(7, sdwa(1, [DWORD, DWORD], WORD_0, EXTEND)));
        words.extend(convert(
            8,
            sdwa(1, [DWORD, DWORD], WORD_0, PRESERVE) | CLAMP,
        ));
        words.extend(convert(
            9,
            sdwa(1, [DWORD, DWORD], WORD_0, PAD) | NEGATE_FIRST | ABSOLUTE_FIRST,
        ));
        words.extend(convert(
            10,
            sdwa(2, [DWORD, DWORD], WORD_1, PRESERVE) | SCALAR_FIRST,
        ));
        words.extend(rounding(3));
        words.extend(convert(11, sdwa(1, [DWORD, DWORD], WORD_1, PRESERVE)));
        words.extend(rounding(0));
        for (slot, register) in (2..).zip([3, 4, 5, 7, 8, 9, 10, 11]) {
            words.extend(store_slot(register, slot));
        }
        let float = |lane: usize| f64::from(f32::from_bits(x[lane]));
        let low = |lane: usize| old[lane] & 0xFFFF;
        let high = |lane: usize| old[lane] & 0xFFFF_0000;
        let third = 0.333_f32;
        check_slots(
            words,
            &[x, old],
            &[third.to_bits()],
            &[
                &|lane| nearest_half(float(lane)) << 16 | low(lane),
                &|lane| nearest_half(float(lane)) << 16,
                &|lane| nearest_half(float(lane)),
                &|lane| {
                    let bits = nearest_half(float(lane));
                    if bits & 0x8000 == 0 {
                        bits
                    } else {
                        bits | 0xFFFF_0000
                    }
                },
                &|lane| high(lane) | nearest_half(float(lane).clamp(0.0, 1.0)),
                &|lane| nearest_half(-float(lane).abs()),
                &|lane| nearest_half(f64::from(third)) << 16 | low(lane),
                &|lane| u32::from(narrow(float(lane), false)) << 16 | low(lane),
            ],
        );
    }

    /// The code of `computes_in_parts_of_registers`: SDWA arithmetic on
    /// the words of `v1`, `v2` and `s2`, each result written over a copy of
    /// `v3` and stored.
    fn sdwa_arithmetic() -> Vec<u32> {
        let operate = |name: &str, destination: u32, second: u32, extra: u32| {
            [
                vop1("v_mov_b32", destination, v(3)),
                vop2(name, destination, SDWA, second),
                extra,
            ]
        };
        let unary = |name: &str, destination: u32, extra: u32| {
            [
                vop1("v_mov_b32", destination, v(3)),
                vop1(name, destination, SDWA),
                extra,
            ]
        };
        let both = ABSOLUTE_FIRST | ABSOLUTE_SECOND;
        let mut words = slot_prologue(3);
        for (name, destination, extra) in [
            ("v_add_f16", 4, sdwa(1, [DWORD, WORD_1], DWORD, PAD)),
            (
                "v_mul_f16",
                5,
                sdwa(1, [WORD_1, DWORD], WORD_1, PRESERVE) | NEGATE_FIRST | SCALAR_SECOND,
            ),
            (
                "v_sub_f16",
                7,
                sdwa(1, [WORD_1, DWORD], DWORD, PRESERVE) | both,
            ),
            ("v_max_f16", 8, sdwa(1, [WORD_1, WORD_1], DWORD, PAD) | both),
            ("v_mul_f16", 9, sdwa(1, [DWORD, WORD_1], DWORD, PAD) | CLAMP),
            ("v_min_f16", 12, sdwa(1, [DWORD, DWORD], WORD_0, PRESERVE)),
        ] {
            words.extend(operate(name, destination, 2, extra));
        }
        words.extend(unary(
            "v_rcp_f16",
            10,
            sdwa(1, [WORD_1, DWORD], WORD_1, PRESERVE),
        ));
        words.extend(unary(
            "v_sqrt_f16",
            11,
            sdwa(2, [WORD_1, DWORD], DWORD, PAD),
        ));
        for (slot, register) in (3..).zip([4, 5, 7, 8, 9, 10, 11, 12]) {
            words.extend(store_slot(register, slot));
        }
        words
    }

    /// The larger of 16-bit floats `x` and `y`, neither a NaN, +0 over -0.
    fn larger_half(x: u16, y: u16) -> u16 {
        match wide(x).total_cmp(&wide(y)) {
            std::cmp::Ordering::Greater => x,
            std::cmp::Ordering::Less => y,
            std::cmp::Ordering::Equal => x & y,
        }
    }

    /// The smaller of 16-bit floats `x` and `y`, neither a NaN, -0 under +0.
    fn smaller_half(x: u16, y: u16) -> u16 {
        if wide(x) < wide(y) {
            x
        } else if wide(y) < wide(x) {
            y
        } else {
            x | y
        }
    }

    /// SDWA 16-bit arithmetic reads the words its dword names, modified,
    /// from vector and scalar registers, and places its result.
    #[test]
    fn computes_in_parts_of_registers() {
        let a = filled(&[
            0x4000_3555,
            0x3400_C100,
            0xC400_5640,
            0x3800_0400,
            0x3C00_7000,
            0x4800_2E66,
            0xB000_3C01,
            0x4C00_BC00,
        ]);
        let b = filled(&[
            0x4400_3C00,
            0x4080_4248,
            0x3400_0001,
            0x3C00_B800,
            0x4880_1234,
            0x4C00_7BFF,
            0x2C00_3E00,
            0x5640_8000,
        ]);
        let old = filled(&[0x1234_5678, 0x8765_4321, 0xFFFF_FFFF]);
        let scalar = 0xC500_3E00_u32;
        let half = |value: u32, high: bool| wide(word_of(value, high));
        let low = |lane: usize| old[lane] & 0xFFFF;
        let high = |lane: usize| old[lane] & 0xFFFF_0000;
        check_slots(
            sdwa_arithmetic(),
            &[a, b, old],
            &[scalar],
            &[
                &|lane| nearest_half(half(a[lane], false) + half(b[lane], true)),
                &|lane| {
                    let product = -half(a[lane], true) * half(scalar, false);
                    nearest_half(product) << 16 | low(lane)
                },
                &|lane| nearest_half(half(a[lane], true).abs() - half(b[lane], false).abs()),
                &|lane| {
                    let x = word_of(a[lane], true) & 0x7FFF;
                    let y = word_of(b[lane], true) & 0x7FFF;
                    u32::from(larger_half(x, y))
                },
                &|lane| {
                    let product = half(a[lane], false) * half(b[lane], true);
                    nearest_half(product.clamp(0.0, 1.0))
                },
                &|lane| nearest_half(1.0 / half(a[lane], true)) << 16 | low(lane),
                &|lane| nearest_half(half(b[lane], true).sqrt()),
                &|lane| {
                    let least = smaller_half(word_of(a[lane], false), word_of(b[lane], false));
                    high(lane) | u32::from(least)
                },
            ],
        );
    }

    /// DPP 16-bit operations read their first source from another lane,
    /// modified, and write the low half, keeping the high one.
    #[test]
    fn moves_halves_between_lanes() {
        let a: [u32; SLOT] = std::array::from_fn(|lane| {
            let lane = f64::from(u32::try_from(lane).unwrap());
            0xABCD_0000 | nearest_half(lane * 0.75 - 9.0)
        });
        let b: [u32; SLOT] = std::array::from_fn(|lane| {
            let lane = u32::try_from(lane).unwrap();
            0x5555_0000 | nearest_half(f64::from(lane * 7 % 17) * 0.25)
        });
        let x: [u32; SLOT] = std::array::from_fn(|lane| {
            let lane = f32::from(u16::try_from(lane).unwrap());
            (lane * 0.3 - 4.0).to_bits()
        });
        let old = filled(&[0x1234_5678, 0x8765_4321, 0xFFFF_FFFF]);
        let selects = [3, 0, 7, 1, 2, 6, 4, 5];
        let mirror = 0x140;
        let mut words = slot_prologue(4);
        for register in [5, 7, 8, 9] {
            words.push(vop1("v_mov_b32", register, v(4)));
        }
        words.extend([
            vop2("v_add_f16", 5, DPP16, 2),
            dpp16(1, mirror, true, false, [0xF, 0xF]),
            vop2("v_add_f16", 7, DPP8, 2),
            dpp8(1, selects),
            vop2("v_add_f16", 8, DPP16, 2),
            dpp16(1, mirror, true, false, [0xF, 0xF]) | 1 << 21 | 1 << 22,
            vop1("v_cvt_f16_f32", 9, DPP16),
            dpp16(3, mirror, true, false, [0xF, 0xF]),
        ]);
        for (slot, register) in (4..).zip([5, 7, 8, 9]) {
            words.extend(store_slot(register, slot));
        }
        let half = |value: u32| wide(word_of(value, false));
        let mirrored = |lane: usize| lane ^ 15;
        let picked = |lane: usize| (lane & !7) | usize::try_from(selects[lane & 7]).unwrap();
        let kept = |lane: usize| old[lane] & 0xFFFF_0000;
        check_slots(
            words,
            &[a, b, x, old],
            &[],
            &[
                &|lane| kept(lane) | nearest_half(half(a[mirrored(lane)]) + half(b[lane])),
                &|lane| kept(lane) | nearest_half(half(a[picked(lane)]) + half(b[lane])),
                &|lane| kept(lane) | nearest_half(half(a[mirrored(lane)]).abs() - half(b[lane])),
                &|lane| {
                    let float = f64::from(f32::from_bits(x[mirrored(lane)]));
                    kept(lane) | nearest_half(float)
                },
            ],
        );
    }

    /// Output scaling of 16-bit results, which AMD's documents leave open
    /// where 16-bit denormals are kept, is refused.
    #[test]
    fn refuses_scaled_halves() {
        let scaled_sdwa = [
            vop2("v_add_f16", 2, SDWA, 1),
            sdwa(1, [DWORD, DWORD], DWORD, PAD) | 1 << 14,
            sopp("s_endpgm", 0),
        ];
        let scaled_long = [
            0x35 << 26 | opcode(Encoding::Vop3, "v_add_f16") << 16 | 2,
            1 << 27 | v(1) << 9 | v(1),
            sopp("s_endpgm", 0),
        ];
        for words in [&scaled_sdwa[..], &scaled_long[..]] {
            assert_eq!(
                translate(&compute(words, true, 64, 0), &Signatures::default()).err(),
                Some(Refusal::Feature("output scaling of 16-bit results"))
            );
        }
    }

    /// The 16-bit float `value`, exact in an `f64`, rounds to in rounding
    /// mode `mode`: 0 to nearest, ties to even, 1 up, 2 down, 3 toward zero;
    /// past the largest finite value up and to nearest give infinity, down
    /// and toward zero that value. Zero gives +0.
    fn directed(value: f64, mode: u32) -> u16 {
        let sign = if value < 0.0 { 0x8000 } else { 0 };
        let magnitude = value.abs();
        if magnitude.is_infinite() {
            return sign | 0x7C00;
        }
        let below = (0..0x7C00_u16)
            .rev()
            .find(|&bits| wide(bits) <= magnitude)
            .unwrap_or(0);
        let low = wide(below);
        if low.total_cmp(&magnitude).is_eq() {
            return sign | below;
        }
        let above = below + 1;
        let high = if above == 0x7C00 {
            65536.0
        } else {
            wide(above)
        };
        let away = match mode {
            0 => match (high - magnitude).total_cmp(&(magnitude - low)) {
                std::cmp::Ordering::Less => true,
                std::cmp::Ordering::Equal => below & 1 == 1,
                std::cmp::Ordering::Greater => false,
            },
            1 => sign == 0,
            2 => sign != 0,
            _ => false,
        };
        sign | if away { above } else { below }
    }

    /// Whether the 16-bit float `bits` is negative, zeros included.
    fn negative_half(bits: u16) -> bool {
        bits & 0x8000 != 0
    }

    /// The 16-bit result in mode `mode` of a sum whose exact value is
    /// `value` and whose addends are negative as `signs` says: an exact zero
    /// is -0 rounding down unless both addends are +0, and +0 in the other
    /// modes unless both are -0.
    fn rounded_sum(value: f64, [first, second]: [bool; 2], mode: u32) -> u32 {
        if value == 0.0 {
            let negative = if mode == 2 {
                first || second
            } else {
                first && second
            };
            return if negative { 0x8000 } else { 0 };
        }
        u32::from(directed(value, mode))
    }

    /// The 16-bit result in mode `mode` of the product of 16-bit floats `x`
    /// and `y`: a zero takes the sign of the product.
    fn rounded_product(x: u16, y: u16, mode: u32) -> u32 {
        let value = wide(x) * wide(y);
        if value == 0.0 {
            return if negative_half(x) == negative_half(y) {
                0
            } else {
                0x8000
            };
        }
        u32::from(directed(value, mode))
    }

    /// The 16-bit result in mode `mode` of the fused `x·y + z`.
    fn rounded_fused(x: u16, y: u16, z: u16, mode: u32) -> u32 {
        let signs = [negative_half(x) != negative_half(y), negative_half(z)];
        rounded_sum(wide(x).mul_add(wide(y), wide(z)), signs, mode)
    }

    /// The 16-bit result in mode `mode` of the fused `a·b + c` of 32-bit
    /// floats, rounded once: the exact product plus `c`, rounded to odd in
    /// an `f64` from its sum and that sum's error, rounds to 16 bits as the
    /// exact value does.
    fn rounded_mixed(a: f32, b: f32, c: f32, mode: u32) -> u32 {
        let product = f64::from(a) * f64::from(b);
        let addend = f64::from(c);
        let sum = product + addend;
        let addend_part = sum - product;
        let product_part = sum - addend_part;
        let error = (product - product_part) + (addend - addend_part);
        let signs = [
            a.is_sign_negative() != b.is_sign_negative(),
            c.is_sign_negative(),
        ];
        let odd = if error != 0.0 && sum.to_bits() & 1 == 0 {
            let away = (error > 0.0) == (sum > 0.0);
            f64::from_bits(if away {
                sum.to_bits() + 1
            } else {
                sum.to_bits() - 1
            })
        } else {
            sum
        };
        rounded_sum(odd, signs, mode)
    }

    /// The 16-bit float `bits` clamped to 0 to 1, -0 giving +0.
    fn clamped_half(bits: u32) -> u32 {
        let bits = u16::try_from(bits).unwrap();
        if negative_half(bits) {
            0
        } else if wide(bits) > 1.0 {
            0x3C00
        } else {
            u32::from(bits)
        }
    }

    /// Pairs of 16-bit floats whose sums and differences round differently
    /// in each mode: ties, values just off them and off whole halves, sums
    /// past the largest half, exact zeros of every sign, and denormals.
    const SUMS: [(u16, u16); 16] = [
        (0x3C00, 0x1000),
        (0x3C00, 0x1001),
        (0x3C00, 0x8001),
        (0x6800, 0x0001),
        (0xE800, 0x0001),
        (0x7BFF, 0x4C00),
        (0x7BFF, 0x4800),
        (0xFBFF, 0xD000),
        (0x3C00, 0xBC00),
        (0x0000, 0x8000),
        (0x8000, 0x8000),
        (0x0400, 0x8001),
        (0x7C00, 0x3C00),
        (0x3555, 0x2E66),
        (0xB555, 0x2E66),
        (0x0001, 0x0001),
    ];

    /// Triples of 16-bit floats `a`, `b`, `c` whose products `a·b` and
    /// fused `a·b + c` round differently in each mode: one that rounding
    /// the fused result to 32 bits first puts on a tie, sums whose small
    /// part 32-bit floats lose, exact zeros, overflows and denormal ties.
    const PRODUCTS: [(u16, u16, u16); 16] = [
        (0x3C01, 0x0FFE, 0x3C01),
        (0x0400, 0x1400, 0x6800),
        (0x3C00, 0x3C00, 0xBC00),
        (0x0000, 0x3C00, 0x8000),
        (0x8000, 0x3C00, 0x8000),
        (0x5BFF, 0x5BFF, 0x3C00),
        (0x3555, 0x4248, 0xB800),
        (0x3C01, 0x3C01, 0xBC00),
        (0x5C00, 0x5C00, 0x0000),
        (0x0400, 0x1000, 0x0000),
        (0x8400, 0x1000, 0x8000),
        (0xBC00, 0x0000, 0x0000),
        (0x7BFF, 0x3C01, 0xFBFF),
        (0x3E00, 0x4200, 0x4900),
        (0x0001, 0x3800, 0x0000),
        (0x2E66, 0x2E66, 0x1400),
    ];

    /// Triples of 32-bit floats `a`, `b`, `c` whose fused `a·b + c` rounds
    /// to 16 bits once differently than by way of 32 bits in some mode:
    /// sums that rounding to 32 bits puts on a 16-bit tie or float from
    /// either side, through the addend or the product's own error, past the
    /// largest half and between denormal halves, exact zeros, and an exact
    /// sum below every half.
    const MIXED: [(u32, u32, u32); 16] = [
        (0x3F80_1000, 0x3F80_0000, 0x3080_0000),
        (0x3F80_3000, 0x3F80_0000, 0xB080_0000),
        (0x3F80_0800, 0x3F80_0800, 0x0000_0000),
        (0x3F80_0000, 0x3F80_0000, 0x3080_0000),
        (0x3F80_0000, 0x3F80_0000, 0xB080_0000),
        (0xBF80_1000, 0x3F80_0000, 0xB080_0000),
        (0x3F80_0000, 0x3F80_0000, 0xBF80_0000),
        (0x8000_0000, 0x3F80_0000, 0x8000_0000),
        (0x477F_F000, 0x3F80_0000, 0x3080_0000),
        (0x477F_F000, 0x3F80_0000, 0xB080_0000),
        (0x33C0_0000, 0x3F80_0000, 0xA680_0000),
        (0x4049_0FDB, 0x402D_F854, 0x3F80_0000),
        (0x3F80_0001, 0x3F80_0001, 0xBF80_0002),
        (0x4B00_0000, 0x3400_0000, 0x3A00_0001),
        (0xC2F6_E979, 0x3E20_0000, 0x4120_0000),
        (0x3F00_0000, 0xBF00_0000, 0x3E80_0000),
    ];

    /// The case lanes from `lane` on read in the high halves.
    const HIGH_CASES: usize = 5;

    /// A slot whose lanes hold `low(lane)` in their low halves and
    /// `low(lane + 5)` in their high ones.
    fn pairs(low: impl Fn(usize) -> u16) -> [u32; SLOT] {
        std::array::from_fn(|lane| u32::from(low(lane)) | u32::from(low(lane + HIGH_CASES)) << 16)
    }

    /// Code loading `inputs` slots, then running each of `operations`,
    /// which give the words of an operation writing the destination they
    /// are given, over a copy of `v2`, in each rounding mode in turn;
    /// operation `k` in mode `m` is stored to slot `inputs + count·m + k`.
    fn in_every_mode(inputs: u32, operations: &[&dyn Fn(u32) -> Vec<u32>]) -> Vec<u32> {
        let mut words = slot_prologue(inputs);
        let count = u32::try_from(operations.len()).unwrap();
        for mode in 0..4 {
            words.extend(rounding(mode));
            for (index, operation) in (0..).zip(operations) {
                let register = 16 + count * mode + index;
                words.push(vop1("v_mov_b32", register, v(2)));
                words.extend(operation(register));
            }
        }
        words.extend(rounding(0));
        for register in 16..16 + 4 * count {
            words.extend(store_slot(register, inputs + register - 16));
        }
        words
    }

    /// Checks `words` from `in_every_mode` over `inputs`, `expected`
    /// giving each operation's result in a lane and mode.
    fn check_modes(
        words: Vec<u32>,
        inputs: &[[u32; SLOT]],
        expected: &[&dyn Fn(usize, u32) -> u32],
    ) {
        let mut results: Vec<Box<dyn Fn(usize) -> u32 + '_>> = Vec::new();
        for mode in 0..4 {
            for &want in expected {
                results.push(Box::new(move |lane| want(lane, mode)));
            }
        }
        let results: Vec<&dyn Fn(usize) -> u32> = results.iter().map(AsRef::as_ref).collect();
        check_slots(words, inputs, &[], &results);
    }

    /// Sums and differences of 16-bit floats round once from their exact
    /// values in every rounding mode, exact zeros signed as IEEE 754 says.
    #[test]
    fn rounds_sums_in_every_mode() {
        let a = pairs(|lane| SUMS[lane % SUMS.len()].0);
        let b = pairs(|lane| SUMS[lane % SUMS.len()].1);
        let words = in_every_mode(
            2,
            &[
                &|register| vec![vop2("v_add_f16", register, v(1), 2)],
                &|register| vec![vop2("v_sub_f16", register, v(1), 2)],
                &|register| {
                    vop3p("v_pk_add_f16", register, [v(1), v(2), 0], [0, 7], [0, 0]).to_vec()
                },
            ],
        );
        let sum = |lane: usize, high: bool, mode: u32, negate: bool| {
            let x = word_of(a[lane], high);
            let y = word_of(b[lane], high);
            let y = if negate { y ^ 0x8000 } else { y };
            rounded_sum(
                wide(x) + wide(y),
                [negative_half(x), negative_half(y)],
                mode,
            )
        };
        let kept = |lane: usize| b[lane] & 0xFFFF_0000;
        check_modes(
            words,
            &[a, b],
            &[
                &|lane, mode| kept(lane) | sum(lane, false, mode, false),
                &|lane, mode| kept(lane) | sum(lane, false, mode, true),
                &|lane, mode| sum(lane, false, mode, false) | sum(lane, true, mode, false) << 16,
            ],
        );
    }

    /// Products and fused multiply-adds of 16-bit floats round once from
    /// their exact values in every rounding mode.
    #[test]
    fn rounds_products_in_every_mode() {
        let multipliers = pairs(|lane| PRODUCTS[lane % PRODUCTS.len()].0);
        let fused: [u32; SLOT] = std::array::from_fn(|lane| {
            let (multiplier, _, addend) = PRODUCTS[lane % PRODUCTS.len()];
            u32::from(multiplier) | u32::from(addend) << 16
        });
        let multiplicands = pairs(|lane| PRODUCTS[lane % PRODUCTS.len()].1);
        let words = in_every_mode(
            3,
            &[
                &|register| vec![vop2("v_mul_f16", register, v(1), 2)],
                &|register| vop3("v_fma_f16", register, [v(1), v(2), v(1)], 0b0100).to_vec(),
                &|register| {
                    vop3p("v_pk_mul_f16", register, [v(3), v(2), 0], [0, 7], [0, 0]).to_vec()
                },
            ],
        );
        let kept = |lane: usize| multiplicands[lane] & 0xFFFF_0000;
        let case = |lane: usize| PRODUCTS[lane % PRODUCTS.len()];
        check_modes(
            words,
            &[fused, multiplicands, multipliers],
            &[
                &|lane, mode| {
                    let (multiplier, multiplicand, _) = case(lane);
                    kept(lane) | rounded_product(multiplier, multiplicand, mode)
                },
                &|lane, mode| {
                    let (multiplier, multiplicand, addend) = case(lane);
                    kept(lane) | rounded_fused(multiplier, multiplicand, addend, mode)
                },
                &|lane, mode| {
                    let low = rounded_product(
                        word_of(multipliers[lane], false),
                        word_of(multiplicands[lane], false),
                        mode,
                    );
                    let high = rounded_product(
                        word_of(multipliers[lane], true),
                        word_of(multiplicands[lane], true),
                        mode,
                    );
                    low | high << 16
                },
            ],
        );
    }

    /// Mixed-precision fused results of 32-bit floats round once from their
    /// exact values in every rounding mode, keeping the other half.
    #[test]
    fn rounds_mixed_results_once_in_every_mode() {
        let slot = |pick: fn((u32, u32, u32)) -> u32| -> [u32; SLOT] {
            std::array::from_fn(|lane| pick(MIXED[lane % MIXED.len()]))
        };
        let (a, b, c) = (
            slot(|case| case.0),
            slot(|case| case.1),
            slot(|case| case.2),
        );
        let words = in_every_mode(
            3,
            &[
                &|register| {
                    vop3p(
                        "v_fma_mixlo_f16",
                        register,
                        [v(1), v(2), v(3)],
                        [0, 0],
                        [0, 0],
                    )
                    .to_vec()
                },
                &|register| {
                    vop3p(
                        "v_fma_mixhi_f16",
                        register,
                        [v(1), v(2), v(3)],
                        [0, 0],
                        [0, 0],
                    )
                    .to_vec()
                },
            ],
        );
        let rounded = |lane: usize, mode: u32| {
            let float = |slot: &[u32; SLOT]| f32::from_bits(slot[lane]);
            rounded_mixed(float(&a), float(&b), float(&c), mode)
        };
        check_modes(
            words,
            &[a, b, c],
            &[
                &|lane, mode| b[lane] & 0xFFFF_0000 | rounded(lane, mode),
                &|lane, mode| b[lane] & 0xFFFF | rounded(lane, mode) << 16,
            ],
        );
    }

    /// Packed fused multiply-adds and the 16-bit results of conversions
    /// round once in every rounding mode; denormal 32-bit sources count as
    /// zeros of their sign.
    #[test]
    fn rounds_conversions_in_every_mode() {
        let floats: [u32; 16] = [
            0x3F80_0001,
            0xBF80_0001,
            0x477F_E080,
            70000.0_f32.to_bits(),
            (-70000.0_f32).to_bits(),
            1.0e-8_f32.to_bits(),
            (-1.0e-8_f32).to_bits(),
            0,
            0x8000_0000,
            f32::INFINITY.to_bits(),
            0.5_f32.to_bits(),
            0x3F80_0800,
            0x0001_16C2,
            0x8001_16C2,
            65520.0_f32.to_bits(),
            (-65520.0_f32).to_bits(),
        ];
        let x = filled(&floats);
        let old = filled(&[0x1234_5678, 0x8765_4321, 0xFFFF_FFFF]);
        let fa = pairs(|lane| PRODUCTS[lane % PRODUCTS.len()].0);
        let fb = pairs(|lane| PRODUCTS[lane % PRODUCTS.len()].1);
        let fc = pairs(|lane| PRODUCTS[lane % PRODUCTS.len()].2);
        let words = in_every_mode(
            5,
            &[
                &|register| vec![vop1("v_cvt_f16_f32", register, v(1))],
                &|register| {
                    vop3p("v_pk_fma_f16", register, [v(3), v(4), v(5)], [0, 7], [0, 0]).to_vec()
                },
            ],
        );
        let converted = |lane: usize, mode: u32| {
            let bits = x[lane];
            let sign = if bits >> 31 == 0 { 0 } else { 0x8000 };
            if bits & 0x7F80_0000 == 0 {
                return sign;
            }
            u32::from(directed(f64::from(f32::from_bits(bits)), mode))
        };
        let fused = |lane: usize, high: bool, mode: u32| {
            rounded_fused(
                word_of(fa[lane], high),
                word_of(fb[lane], high),
                word_of(fc[lane], high),
                mode,
            )
        };
        check_modes(
            words,
            &[x, old, fa, fb, fc],
            &[
                &|lane, mode| old[lane] & 0xFFFF_0000 | converted(lane, mode),
                &|lane, mode| fused(lane, false, mode) | fused(lane, true, mode) << 16,
            ],
        );
    }

    /// Clamped 16-bit arithmetic gives +0 for results of -0, down included.
    #[test]
    fn clamps_negative_zeros() {
        let a = pairs(|lane| SUMS[lane % SUMS.len()].0);
        let b = pairs(|lane| SUMS[lane % SUMS.len()].1);
        let clamp = |words: [u32; 2]| vec![words[0] | 1 << 15, words[1]];
        let words = in_every_mode(
            2,
            &[
                &|register| clamp(vop3("v_add_f16", register, [v(1), v(2), 0], 0)),
                &|register| clamp(vop3("v_mul_f16", register, [v(1), v(2), 0], 0)),
            ],
        );
        let kept = |lane: usize| b[lane] & 0xFFFF_0000;
        let pair = |lane: usize| (word_of(a[lane], false), word_of(b[lane], false));
        check_modes(
            words,
            &[a, b],
            &[
                &|lane, mode| {
                    let (x, y) = pair(lane);
                    let sum = rounded_sum(
                        wide(x) + wide(y),
                        [negative_half(x), negative_half(y)],
                        mode,
                    );
                    kept(lane) | clamped_half(sum)
                },
                &|lane, mode| {
                    let (x, y) = pair(lane);
                    kept(lane) | clamped_half(rounded_product(x, y, mode))
                },
            ],
        );
    }

    /// Whether the 16-bit float in the low bits of `bits` is a NaN.
    fn is_nan_half(bits: u32) -> bool {
        bits & 0x7C00 == 0x7C00 && bits & 0x03FF != 0
    }

    /// Operations on NaNs, and invalid ones, give NaNs in every rounding
    /// mode, which clamping makes +0; no step of a directed rounding turns
    /// a NaN into another value.
    #[test]
    fn keeps_nans_in_every_mode() {
        let a = filled(&[
            0x7C00_7E00,
            0x7C00_7C00,
            0x7C00_FE00,
            0x7C00_3C00,
            0x7C00_7D00,
            0x7C00_7C01,
        ]);
        let b = filled(&[
            0x7FC0_3C00,
            0xFFC0_FC00,
            0x7FFF_3C00,
            0xFF81_7E01,
            0x7FC0_0000,
            0xFFC0_3C00,
        ]);
        let clamp = |words: [u32; 2]| vec![words[0] | 1 << 15, words[1]];
        let words = in_every_mode(
            2,
            &[
                &|register| vec![vop2("v_add_f16", register, v(1), 2)],
                &|register| vop3("v_fma_f16", register, [v(1), v(2), v(1)], 0b0100).to_vec(),
                &|register| vec![vop1("v_cvt_f16_f32", register, v(2))],
                &|register| clamp(vop3("v_add_f16", register, [v(1), v(2), 0], 0)),
            ],
        );
        let mut memory = [a, b].concat();
        memory.resize(18 * SLOT, 0);
        for lanes in [32, 64] {
            let program = compute(
                &words_ended(&words),
                lanes == 64,
                u32::try_from(lanes).unwrap(),
                0,
            );
            let Some(results) = run(&program, 1, &[BASE, 0], &memory) else {
                return;
            };
            for mode in 0..4 {
                for operation in 0..4 {
                    let at = (2 + 4 * mode + operation) * SLOT;
                    for lane in 0..lanes {
                        let result = results[at + lane];
                        let kept = b[lane] & 0xFFFF_0000;
                        assert_eq!(
                            result & 0xFFFF_0000,
                            kept,
                            "high half, mode {mode}, lane {lane}"
                        );
                        if operation == 3 {
                            assert_eq!(result & 0xFFFF, 0, "clamped, mode {mode}, lane {lane}");
                        } else {
                            assert!(
                                is_nan_half(result),
                                "operation {operation}, mode {mode}, lane {lane}: {result:#x}"
                            );
                        }
                    }
                }
            }
        }
    }

    /// `words` ended.
    fn words_ended(words: &[u32]) -> Vec<u32> {
        let mut ended = words.to_vec();
        ended.push(sopp("s_endpgm", 0));
        ended
    }

    /// The larger, or smaller unless `larger`, of 16-bit floats `x` and `y`
    /// by the ISA's `v_max_f16` and `v_min_f16`: a NaN gives the other, +0
    /// is above -0, and of two equal values the second.
    fn extreme(x: u16, y: u16, larger: bool) -> u16 {
        let nan = |bits: u16| bits & 0x7FFF > 0x7C00;
        if nan(x) {
            return y;
        }
        if nan(y) {
            return x;
        }
        if (x | y).trailing_zeros() >= 15 {
            return if larger { x & y } else { x | y };
        }
        let beyond = if larger {
            wide(x) > wide(y)
        } else {
            wide(x) < wide(y)
        };
        if beyond { x } else { y }
    }

    /// The median of 16-bit floats `a`, `b` and `c` by the ISA's
    /// `v_med3_f16`.
    fn median(a: u16, b: u16, c: u16) -> u16 {
        if [a, b, c].iter().any(|&bits| bits & 0x7FFF > 0x7C00) {
            return extreme(extreme(a, b, false), c, false);
        }
        let largest = extreme(extreme(a, b, true), c, true);
        if largest == a {
            extreme(b, c, true)
        } else if largest == b {
            extreme(a, c, true)
        } else {
            extreme(a, b, true)
        }
    }

    /// Medians of a register between two constants that are neither zeros
    /// nor NaNs follow the ISA: a NaN gives the lower constant, zeros keep
    /// their signs, and modifiers, clamping and halves apply as elsewhere.
    #[test]
    fn takes_medians_between_constants() {
        let values: [u16; 16] = [
            0x7E00, 0x7C01, 0xFC01, 0x0000, 0x8000, 0x7C00, 0xFC00, 0x0001, 0x8001, 0x3800, 0xB800,
            0x3C00, 0xBC00, 0x4000, 0x3BFF, 0xC400,
        ];
        let x: [u32; SLOT] = std::array::from_fn(|lane| {
            let low = values[lane % values.len()];
            let high = values[(lane + 7) % values.len()];
            u32::from(low) | u32::from(high) << 16
        });
        let old = filled(&[0x1234_5678, 0x8765_4321, 0xFFFF_FFFF]);
        let modified = |words: [u32; 2], absolute: u32, negate: u32, clamp: bool| {
            vec![
                words[0] | absolute << 8 | u32::from(clamp) << 15,
                words[1] | negate << 29,
            ]
        };
        let operations: [Vec<u32>; 7] = [
            vop3("v_med3_f16", 0, [v(1), 243, 242], 0).to_vec(),
            vop3("v_med3_f16", 0, [243, v(1), 242], 0).to_vec(),
            vop3("v_med3_f16", 0, [v(1), 244, 240], 0).to_vec(),
            [
                vop3("v_med3_f16", 0, [v(1), LITERAL, 242], 0).as_slice(),
                &[0x0000_B400],
            ]
            .concat(),
            modified(vop3("v_med3_f16", 0, [v(1), 243, 242], 0), 1, 1, false),
            modified(vop3("v_med3_f16", 0, [v(1), 243, 246], 0), 0, 0, true),
            vop3("v_med3_f16", 0, [v(1), 243, 242], 0b1001).to_vec(),
        ];
        let mut words = slot_prologue(2);
        for (register, operation) in (16..).zip(&operations) {
            words.push(vop1("v_mov_b32", register, v(2)));
            let mut operation = operation.clone();
            operation[0] |= register;
            words.extend(operation);
        }
        for register in 16..23 {
            words.extend(store_slot(register, register - 14));
        }
        let low = |lane: usize| word_of(x[lane], false);
        let kept_high = |lane: usize| old[lane] & 0xFFFF_0000;
        let place = |lane: usize, bits: u16| kept_high(lane) | u32::from(bits);
        check_slots(
            words,
            &[x, old],
            &[],
            &[
                &|lane| place(lane, median(low(lane), 0xBC00, 0x3C00)),
                &|lane| place(lane, median(0xBC00, low(lane), 0x3C00)),
                &|lane| place(lane, median(low(lane), 0x4000, 0x3800)),
                &|lane| place(lane, median(low(lane), 0xB400, 0x3C00)),
                &|lane| place(lane, median(low(lane) | 0x8000, 0xBC00, 0x3C00)),
                &|lane| {
                    let bits = median(low(lane), 0xBC00, 0x4400);
                    kept_high(lane) | clamped_half(u32::from(bits))
                },
                &|lane| {
                    let bits = median(word_of(x[lane], true), 0xBC00, 0x3C00);
                    old[lane] & 0xFFFF | u32::from(bits) << 16
                },
            ],
        );
    }

    /// Medians that may meet zeros of both signs, or a signalling NaN last,
    /// are refused.
    #[test]
    fn refuses_open_medians() {
        let cases: [Vec<u32>; 5] = [
            vop3("v_med3_f16", 2, [v(1), inline(0), 242], 0).to_vec(),
            vop3("v_med3_f16", 2, [v(1), v(3), 242], 0).to_vec(),
            vop3("v_med3_f16", 2, [243, 242, v(1)], 0).to_vec(),
            [
                vop3("v_med3_f16", 2, [v(1), LITERAL, 242], 0).as_slice(),
                &[0x0000_7E00],
            ]
            .concat(),
            vop3("v_med3_f16", 2, [v(1), 2, 242], 0).to_vec(),
        ];
        for mut words in cases {
            words.push(sopp("s_endpgm", 0));
            assert_eq!(
                translate(&compute(&words, true, 64, 0), &Signatures::default()).err(),
                Some(Refusal::Feature(
                    "16-bit medians that may meet zeros of both signs or a signalling NaN last"
                )),
                "{words:x?}"
            );
        }
    }

    /// The least and greatest of three 16-bit floats are the ISA's: the
    /// least or greatest of the first two, then of that and the third, so
    /// NaNs and zeros of both signs pick as `v_min_f16` and `v_max_f16` do;
    /// halves, modifiers and clamping apply as elsewhere.
    #[test]
    fn takes_three_way_extremes() {
        let values: [u16; 16] = [
            0x7E00, 0x7C01, 0xFC01, 0x0000, 0x8000, 0x7C00, 0xFC00, 0x0001, 0x8001, 0x3800, 0xB800,
            0x3C00, 0xBC00, 0x4000, 0x3BFF, 0xC400,
        ];
        let x: [u32; SLOT] = std::array::from_fn(|lane| {
            let low = values[lane % values.len()];
            let high = values[(lane * 5 + 3) % values.len()];
            u32::from(low) | u32::from(high) << 16
        });
        let old = filled(&[0x1234_5678, 0x8765_4321, 0xFFFF_FFFF]);
        let modified = |words: [u32; 2], absolute: u32, negate: u32, clamp: bool| {
            vec![
                words[0] | absolute << 8 | u32::from(clamp) << 15,
                words[1] | negate << 29,
            ]
        };
        let operations: [Vec<u32>; 6] = [
            vop3("v_min3_f16", 0, [v(1), 243, v(1)], 0b0100).to_vec(),
            vop3("v_max3_f16", 0, [v(1), 242, v(1)], 0b0100).to_vec(),
            vop3("v_max3_f16", 0, [v(1), v(1), 240], 0b0010).to_vec(),
            vop3("v_min3_f16", 0, [v(1), v(1), 241], 0b1001).to_vec(),
            modified(
                vop3("v_min3_f16", 0, [v(1), 242, v(1)], 0b0100),
                0b100,
                0b001,
                false,
            ),
            modified(vop3("v_max3_f16", 0, [v(1), 243, v(1)], 0b0100), 0, 0, true),
        ];
        let mut words = slot_prologue(2);
        for (register, operation) in (16..).zip(&operations) {
            words.push(vop1("v_mov_b32", register, v(2)));
            let mut operation = operation.clone();
            operation[0] |= register;
            words.extend(operation);
        }
        for register in 16..22 {
            words.extend(store_slot(register, register - 14));
        }
        let low = |lane: usize| word_of(x[lane], false);
        let high = |lane: usize| word_of(x[lane], true);
        let three =
            |a: u16, b: u16, c: u16, larger: bool| extreme(extreme(a, b, larger), c, larger);
        let place = |lane: usize, bits: u16| old[lane] & 0xFFFF_0000 | u32::from(bits);
        check_slots(
            words,
            &[x, old],
            &[],
            &[
                &|lane| place(lane, three(low(lane), 0xBC00, high(lane), false)),
                &|lane| place(lane, three(low(lane), 0x3C00, high(lane), true)),
                &|lane| place(lane, three(low(lane), high(lane), 0x3800, true)),
                &|lane| {
                    let bits = three(high(lane), low(lane), 0xB800, false);
                    old[lane] & 0xFFFF | u32::from(bits) << 16
                },
                &|lane| {
                    place(
                        lane,
                        three(low(lane) ^ 0x8000, 0x3C00, high(lane) & 0x7FFF, false),
                    )
                },
                &|lane| {
                    let bits = three(low(lane), 0xBC00, high(lane), true);
                    old[lane] & 0xFFFF_0000 | clamped_half(u32::from(bits))
                },
            ],
        );
    }
}
