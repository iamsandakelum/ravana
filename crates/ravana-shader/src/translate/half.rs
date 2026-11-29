//! 16-bit and mixed-precision arithmetic: packed and mixed operations, the
//! 16-bit forms of the vector unit's operations, and the 16-bit float
//! rounding mode the program sets.
//!
//! A 16-bit result replaces one half of its register and keeps the other,
//! as the console's GFX10 vector unit does outside SDWA. Arithmetic runs on
//! the exact 32-bit widening of its operands and is rounded once to 16 bits,
//! which gives the console's result for additions, subtractions and
//! products; fused multiply-adds round twice and can differ from the
//! console's single rounding by one unit in the last place on ties.

use super::cfg::BasicBlock;
use super::{Refusal, Translator};
use crate::dxil::op::Operation;
use crate::dxil::{Binary, Cast, Predicate, Value};
use crate::isa::{Encoding, Instruction, Op, Ty, bits, byte, half as field};

/// The `MODE` hardware register.
const MODE: u32 = 1;

/// The rounding mode that rounds to the nearest, ties to even.
pub(super) const NEAREST: u32 = 0;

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
const SELECTS_HALVES: [&str; 6] = [
    "v_pack_b32_f16",
    "v_fma_f16",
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

    /// The float `value` as a 16-bit float in the low bits, rounded as the
    /// program's mode says.
    pub(super) fn narrowed(&mut self, value: Value) -> Result<Value, Refusal> {
        self.narrowed_by(value, self.round16)
    }

    /// The float `value` as a 16-bit float in the low bits, rounded by
    /// `mode`.
    pub(super) fn narrowed_by(
        &mut self,
        value: Value,
        mode: Option<u32>,
    ) -> Result<Value, Refusal> {
        let types = self.types;
        match mode {
            Some(NEAREST) => {
                let half = self.module.half();
                let short = self.module.int(16);
                let narrowed = self.cast(Cast::FpTrunc, value, half);
                let raw = self.cast(Cast::Bitcast, narrowed, short);
                Ok(self.cast(Cast::ZExt, raw, types.int))
            }
            Some(TOWARD_ZERO) => Ok(self.call(
                Operation::LegacyF32ToF16,
                types.void,
                types.int,
                &[types.float],
                &[value],
            )),
            _ => Err(Refusal::Feature(
                "16-bit rounding other than to nearest or toward zero",
            )),
        }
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
        let word = if source.absolute {
            let mask = self.int(0x7FFF);
            self.binary(Binary::And, word, mask)
        } else {
            word
        };
        Ok(if source.negate {
            let sign = self.int(0x8000);
            self.binary(Binary::Xor, word, sign)
        } else {
            word
        })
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
                let [a, b, c] = operands;
                let sum = self.fused(a, b, c);
                let sum = self.clamped(sum, clamp);
                if name == "v_fma_mix_f32" {
                    self.float_bits(sum)
                } else {
                    let narrowed = self.narrowed(sum)?;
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
                if clamp {
                    let value = self.widened(picked);
                    let value = self.clamped(value, true);
                    self.narrowed(value)
                } else {
                    Ok(picked)
                }
            }
            "v_pk_fma_f16" | "v_pk_add_f16" | "v_pk_mul_f16" => {
                let [first, second, third] = [a, b, c].map(|word| self.widened(word));
                let value = match name {
                    "v_pk_fma_f16" => self.fused(first, second, third),
                    "v_pk_add_f16" => self.binary(Binary::FAdd, first, second),
                    _ => self.binary(Binary::FMul, first, second),
                };
                let value = self.clamped(value, clamp);
                self.nearest(value)
            }
            _ => Err(Refusal::Opcode(name)),
        }
    }

    /// The float `value` rounded to 16 bits, refusing modes other than to
    /// nearest, where rounding twice would differ from the console.
    fn nearest(&mut self, value: Value) -> Result<Value, Refusal> {
        if self.round16 != Some(NEAREST) {
            return Err(Refusal::Feature("16-bit arithmetic rounding toward zero"));
        }
        self.narrowed(value)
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

    /// Lowers a 16-bit operation of the vector unit outside DPP and SDWA;
    /// whether it was one.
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
            return Ok(false);
        }
        let shape = HalfShape::decode(instruction, name)?;
        for half in 0..self.halves {
            let result = self.half_result(name, &shape, half, instruction.literal())?;
            self.set_vgpr(shape.destination, half, result);
        }
        Ok(true)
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
            let value = self.float_of(raw);
            let value = self.float_modified(value, source.absolute, source.negate);
            let value = self.clamped(value, shape.clamp);
            let narrowed = self.narrowed(value)?;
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
                if !clamp {
                    return Ok(picked);
                }
                let value = self.widened(picked);
                let value = self.clamped(value, true);
                return self.narrowed(value);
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
            "v_add_f16" => self.binary(Binary::FAdd, float(0)?, float(1)?),
            "v_sub_f16" => self.binary(Binary::FSub, float(0)?, float(1)?),
            "v_subrev_f16" => self.binary(Binary::FSub, float(1)?, float(0)?),
            "v_mul_f16" => self.binary(Binary::FMul, float(0)?, float(1)?),
            "v_fma_f16" | "v_fmac_f16" => self.fused(float(0)?, float(1)?, float(2)?),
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
        if matches!(
            name,
            "v_rcp_f16"
                | "v_sqrt_f16"
                | "v_rsq_f16"
                | "v_exp_f16"
                | "v_log_f16"
                | "v_sin_f16"
                | "v_cos_f16"
        ) {
            return self.narrowed_by(value, Some(NEAREST));
        }
        self.nearest(value)
    }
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
            "v_fma_f16" | "v_fmac_f16" => 3,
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
        BASE, LITERAL, compute, global, inline, opcode, run, sopc, sopp, v, vop1, vop2,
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

    /// Sets the 16-bit rounding mode bits of `MODE` to `mode`.
    fn rounding(mode: u32) -> [u32; 2] {
        mode_bits(2, 2, mode)
    }

    /// Sets `size` bits of `MODE` from bit `offset` to `value`.
    fn mode_bits(offset: u32, size: u32, value: u32) -> [u32; 2] {
        [
            0b1011 << 28
                | opcode(Encoding::Sopk, "s_setreg_imm32_b32") << 23
                | (size - 1) << 11
                | offset << 6
                | 1,
            value,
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
            Some(Refusal::Feature(
                "16-bit rounding other than to nearest or toward zero"
            ))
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
            let mixed = 0x5555_0000 | u32::from(narrow(f64::from(fused), true));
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
}
