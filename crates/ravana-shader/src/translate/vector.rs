//! The vector unit's instructions: per-lane arithmetic under the execution
//! mask, comparisons that make lane masks, and the instructions that move
//! values between lanes.

use super::lanes::Lanes;
use super::sdwa::{Part, Placement};
use super::{EXEC_HI, EXEC_LO, NULL, Refusal, Translator, VCC_LO, split};
use crate::dxil::op::Operation;
use crate::dxil::{Binary, Cast, Predicate, Value};
use crate::isa::{Encoding, Instruction, Op, Ty, bits, byte, half};
use crate::native::Stage;

/// One source of a vector instruction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Source {
    /// The source field's value.
    pub(super) field: u16,
    /// Negate it, as a float.
    pub(super) negate: bool,
    /// Take its absolute value, as a float.
    pub(super) absolute: bool,
    /// The part of it read, moved to the low bits.
    pub(super) part: Part,
    /// Sign extend the part rather than zero extend it.
    pub(super) extend: bool,
}

/// Where a vector instruction's result goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Destination {
    /// A vector register.
    Vector(u8),
    /// A scalar register or pair, by field value.
    Scalar(u8),
    /// The execution mask.
    Exec,
}

/// A vector instruction's fields, whatever its encoding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Form {
    /// Where the result goes.
    pub(super) destination: Destination,
    /// Where the carry or lane mask out goes, by scalar field value.
    carry_out: Option<u8>,
    /// The sources, in the order of the opcode's uses.
    pub(super) sources: Vec<Source>,
    /// Clamp the result.
    pub(super) clamp: bool,
    /// Scale the result: 1 doubles, 2 quadruples, 3 halves.
    pub(super) output_scale: u32,
    /// The literal dword.
    literal: u32,
    /// How the first source reads another lane, for the DPP forms.
    pub(super) lanes: Option<Lanes>,
    /// Where the result goes in its register, for the SDWA form.
    pub(super) placement: Option<Placement>,
}

/// Opcodes whose last use is their destination's old value.
pub(super) const TIED: [&str; 6] = [
    "v_mac_f32",
    "v_mac_legacy_f32",
    "v_fmac_f32",
    "v_fmac_legacy_f32",
    "v_writelane_b32",
    "v_dot2c_f32_f16",
];

impl Source {
    /// The whole of source field `field`, unmodified.
    const fn plain(field: u16) -> Self {
        Self {
            field,
            negate: false,
            absolute: false,
            part: Part::Dword,
            extend: false,
        }
    }
}

impl Form {
    /// The fields of `instruction`, whose opcode is `op`.
    pub(super) fn decode(instruction: &Instruction, op: &Op) -> Result<Self, Refusal> {
        let uses: Vec<Ty> = op.uses.iter().copied().filter(|ty| ty.encoded()).collect();
        match instruction.encoding {
            Encoding::Vop1 | Encoding::Vop2 | Encoding::Vopc => {
                Self::decode_short(instruction, op, &uses)
            }
            Encoding::Vop3 => Self::decode_long(instruction, op, &uses),
            _ => Err(Refusal::Opcode(op.name)),
        }
    }

    /// The fields of `instruction`, in the VOP1, VOP2 or VOPC encoding with
    /// any DPP or SDWA dword, whose opcode `op` reads `uses`.
    fn decode_short(instruction: &Instruction, op: &Op, uses: &[Ty]) -> Result<Self, Refusal> {
        let [word, ..] = instruction.words;
        let field = half(word, 0, 9);
        let mut sources = vec![Source::plain(field)];
        if instruction.encoding != Encoding::Vop1 && uses.len() > 1 {
            sources.push(Source::plain(256 + half(word, 9, 8)));
        }
        let destination_field = byte(word, 17, 8);
        if instruction.encoding == Encoding::Vop2 {
            match uses.get(2) {
                Some(Ty::Mask) => sources.push(Source::plain(u16::from(VCC_LO))),
                Some(Ty::Imm) => sources.push(Source::plain(255)),
                Some(_) if TIED.contains(&op.name) => {
                    sources.push(Source::plain(256 + u16::from(destination_field)));
                }
                _ => {}
            }
        }
        let destination = if instruction.encoding == Encoding::Vopc {
            if op.defs.first() == Some(&Ty::Exec) {
                Destination::Exec
            } else {
                Destination::Scalar(VCC_LO)
            }
        } else if op.name == "v_readfirstlane_b32" {
            Destination::Scalar(destination_field)
        } else {
            Destination::Vector(destination_field)
        };
        let carry_out = (instruction.encoding == Encoding::Vop2
            && op.defs.get(1) == Some(&Ty::Mask))
        .then_some(VCC_LO);
        let mut form = Self {
            destination,
            carry_out,
            sources,
            clamp: false,
            output_scale: 0,
            literal: instruction.literal(),
            lanes: None,
            placement: None,
        };
        match field {
            233 | 234 | 250 => form.take_lanes(instruction, op, uses, field)?,
            249 => form.take_parts(instruction, op, uses)?,
            _ => {}
        }
        Ok(form)
    }

    /// The fields of `instruction`, in the VOP3 encoding, whose opcode `op`
    /// reads `uses`.
    fn decode_long(instruction: &Instruction, op: &Op, uses: &[Ty]) -> Result<Self, Refusal> {
        let [first, second, ..] = instruction.words;
        let tied = TIED.contains(&op.name);
        let compare = matches!(op.defs.first(), Some(Ty::Mask | Ty::Exec)) && op.defs.len() == 1;
        let carry = op.defs.get(1) == Some(&Ty::Mask) && !compare;
        let negate = bits(second, 29, 3);
        let absolute = if carry { 0 } else { bits(first, 8, 3) };
        if !carry && bits(first, 11, 4) != 0 {
            return Err(Refusal::Feature("16-bit lane selection"));
        }
        let count = uses.len().saturating_sub(usize::from(tied));
        let mut sources: Vec<Source> = (0..count)
            .map(|index| {
                let index = u32::try_from(index).unwrap_or(0);
                Source {
                    negate: bits(negate, index, 1) != 0,
                    absolute: bits(absolute, index, 1) != 0,
                    ..Source::plain(half(second, 9 * index, 9))
                }
            })
            .collect();
        let sign_only = SIGN_MODIFIED.contains(&op.name);
        if sources.iter().zip(uses).any(|(source, &ty)| {
            (source.negate || source.absolute) && !is_float(ty) && !(sign_only && ty == Ty::U32)
        }) {
            return Err(Refusal::Feature("float modifiers on integers"));
        }
        let destination_field = byte(first, 0, 8);
        if tied {
            sources.push(Source::plain(256 + u16::from(destination_field)));
        }
        let scalar_result = compare || matches!(op.name, "v_readlane_b32" | "v_readfirstlane_b32");
        let destination = if op.defs.first() == Some(&Ty::Exec) {
            Destination::Exec
        } else if scalar_result {
            Destination::Scalar(destination_field)
        } else {
            Destination::Vector(destination_field)
        };
        Ok(Self {
            destination,
            carry_out: carry.then(|| byte(first, 8, 7)),
            sources,
            clamp: bits(first, 15, 1) != 0,
            output_scale: bits(second, 27, 2),
            literal: instruction.literal(),
            lanes: None,
            placement: None,
        })
    }
}

/// Integer operations whose VOP3 float modifiers act on bit 31, as they
/// would on a 32-bit float.
const SIGN_MODIFIED: [&str; 2] = ["v_cndmask_b32", "v_mov_b32"];

/// Whether `ty` is a float type.
pub(super) const fn is_float(ty: Ty) -> bool {
    matches!(ty, Ty::F32 | Ty::F64 | Ty::F16)
}

/// Whether `op` may take a DPP or SDWA dword: no operand of it is 64 bits
/// wide, and it neither reads the first lane, carries a constant of its
/// own, swaps registers nor clears exceptions.
pub(super) fn takes_extra_dword(op: &Op) -> bool {
    let wide = op
        .defs
        .iter()
        .chain(op.uses)
        .any(|ty| ty.dwords(false) == 2);
    !wide
        && !matches!(
            op.name,
            "v_readfirstlane_b32"
                | "v_madmk_f32"
                | "v_madak_f32"
                | "v_fmamk_f32"
                | "v_fmaak_f32"
                | "v_fmamk_f16"
                | "v_fmaak_f16"
                | "v_swap_b32"
                | "v_swaprel_b32"
                | "v_clrexcp"
        )
}

impl Translator<'_> {
    /// The value of `source`, an operand of type `ty`, in `half`: its part
    /// selected, with its float modifiers applied.
    fn modified(
        &mut self,
        source: Source,
        ty: Ty,
        half: u8,
        literal: u32,
    ) -> Result<Value, Refusal> {
        let value = self.source(source.field, ty, half, literal)?;
        let value = self.select_part(value, source.part, source.extend, ty);
        Ok(self.float_modifiers(value, ty, source.negate, source.absolute))
    }

    /// `value`, an operand of type `ty`, with its absolute value then its
    /// negation taken as a float where asked.
    fn float_modifiers(&mut self, value: Value, ty: Ty, negate: bool, absolute: bool) -> Value {
        if !is_float(ty) || !(negate || absolute) {
            return value;
        }
        let wide = ty == Ty::F64;
        let sign = match ty {
            Ty::F64 => self.long(1 << 63),
            Ty::F16 => self.int(0x8000),
            _ => self.int(1 << 31),
        };
        let mut value = value;
        if absolute {
            let ones = if wide {
                self.long(u64::MAX)
            } else {
                self.int(u32::MAX)
            };
            let keep = self.binary(Binary::Xor, sign, ones);
            value = self.binary(Binary::And, value, keep);
        }
        if negate {
            value = self.binary(Binary::Xor, value, sign);
        }
        value
    }

    /// The bit of this lane's `half` in the lane mask the field `field`
    /// names: a scalar register pair, or an inline constant.
    fn mask_bit(&mut self, field: u16, half: u8) -> Result<Value, Refusal> {
        let word = match field {
            0..=127 => {
                let register = u8::try_from(field).unwrap_or(NULL);
                self.mask_word(register, half)
            }
            128 => self.int(0),
            193 => self.int(u32::MAX),
            _ => return Err(Refusal::Feature("lane masks from constants")),
        };
        let shifted = self.binary(Binary::LShr, word, self.lane);
        let one = self.int(1);
        let bit = self.binary(Binary::And, shifted, one);
        let zero = self.int(0);
        Ok(self.compare(Predicate::Ne, bit, zero))
    }

    /// Lowers a VOP1, VOP2, VOPC or VOP3 instruction.
    pub(super) fn lower_vector(
        &mut self,
        instruction: &Instruction,
        op: &Op,
    ) -> Result<(), Refusal> {
        if matches!(op.name, "v_nop" | "v_pipeflush") {
            return Ok(());
        }
        if op.name.starts_with("v_interp_") {
            return self.lower_half_interpolation(instruction, op);
        }
        if self.lower_half(instruction, op)? {
            return Ok(());
        }
        if matches!(op.name, "v_permlane16_b32" | "v_permlanex16_b32") {
            return self.permute_lanes(instruction, op);
        }
        if let Some(lowered) = self.lower_relative(instruction, op) {
            return lowered;
        }
        let form = Form::decode(instruction, op)?;
        match op.name {
            "v_readfirstlane_b32" => return self.read_first_lane(&form),
            "v_readlane_b32" if self.parked.binary_search(&instruction.offset).is_ok() => {
                if let Destination::Scalar(register) = form.destination {
                    let zero = self.int(0);
                    self.set_scalar(register, zero);
                }
                return Ok(());
            }
            "v_readlane_b32" => return self.read_lane(&form),
            "v_writelane_b32" => return self.write_lane(&form),
            _ => {}
        }
        if matches!(form.destination, Destination::Exec)
            || (matches!(op.defs.first(), Some(Ty::Mask)) && op.defs.len() == 1)
        {
            return self.compare_lanes(&form, op);
        }
        let uses: Vec<Ty> = op.uses.iter().copied().filter(|ty| ty.encoded()).collect();
        let result_ty = op.defs.first().copied().unwrap_or(Ty::U32);
        let mut carries = Vec::new();
        for half in 0..self.halves {
            let mut enable = None;
            let mut arguments = Vec::with_capacity(form.sources.len());
            for (index, (source, &ty)) in form.sources.iter().zip(&uses).enumerate() {
                let value = if ty == Ty::Mask {
                    let bit = self.mask_bit(source.field, half)?;
                    self.widen(bit)
                } else if let (0, Some(lanes)) = (index, form.lanes) {
                    let (moved, writes) = self.moved_source(lanes, half)?;
                    enable = Some(writes);
                    self.float_modifiers(moved, ty, source.negate, source.absolute)
                } else {
                    let ty = if SIGN_MODIFIED.contains(&op.name) {
                        Ty::F32
                    } else {
                        ty
                    };
                    self.modified(*source, ty, half, form.literal)?
                };
                arguments.push(value);
            }
            let (result, carry) = self.compute(op, &arguments, half)?;
            let result = self.output_modifiers(&form, result_ty, result)?;
            if let Destination::Vector(register) = form.destination {
                self.write_result(&form, result_ty, register, half, result, enable);
            }
            if let Some(carry) = carry {
                carries.push(carry);
            }
        }
        if let Some(register) = form.carry_out
            && !carries.is_empty()
        {
            self.write_lane_mask(Destination::Scalar(register), &carries);
        }
        Ok(())
    }

    /// Writes `result`, of type `ty`, to vector register `register` of
    /// `half`: into the part the SDWA form names, and only where a DPP
    /// form's `enable` holds.
    fn write_result(
        &mut self,
        form: &Form,
        ty: Ty,
        register: u8,
        half: u8,
        result: Value,
        enable: Option<Value>,
    ) {
        let result = match form.placement {
            Some(placement) => self.place(result, placement, register, half),
            None => result,
        };
        match enable {
            Some(enable) => self.set_vgpr_where(register, half, result, enable),
            None if ty.dwords(true) == 2 => self.set_vgpr_pair(register, half, result),
            None => self.set_vgpr(register, half, result),
        }
    }

    /// Applies the output scale and clamp of `form` to `result` of type
    /// `ty`.
    fn output_modifiers(&mut self, form: &Form, ty: Ty, result: Value) -> Result<Value, Refusal> {
        if form.output_scale == 0 && !form.clamp {
            return Ok(result);
        }
        if ty != Ty::F32 {
            return Err(Refusal::Feature("output modifiers outside 32-bit floats"));
        }
        let mut value = self.float_of(result);
        if form.output_scale != 0 {
            let scale = match form.output_scale {
                1 => 2.0_f32,
                2 => 4.0,
                _ => 0.5,
            };
            let scale = self.module.f32(scale.to_bits());
            value = self.binary(Binary::FMul, value, scale);
            let zero = self.module.f32(0);
            let is_zero = self.compare(Predicate::Oeq, value, zero);
            value = self.select(is_zero, zero, value);
        }
        if form.clamp {
            let float = self.types.float;
            value = self.call(Operation::Saturate, float, float, &[float], &[value]);
        }
        Ok(self.float_bits(value))
    }

    /// Writes the per-half conditions `bits` as a lane mask to
    /// `destination`, each active lane's bit set where its condition holds;
    /// a PC wave running one half of a wave of 64 writes its half's word
    /// and zero in the other. From a primitive-ordered section on each lane
    /// writes its own bit alone: there the rasterizer ordered view may hold
    /// a lane back behind one of the same wave at its pixel until the
    /// program ends, so a wave-wide operation would wait for it and neither
    /// would go on.
    fn write_lane_mask(&mut self, destination: Destination, conditions: &[Value]) {
        let mut words = Vec::with_capacity(conditions.len());
        for (half, &condition) in (0_u8..).zip(conditions) {
            let active = self.active(half);
            let both = self.binary(Binary::And, active, condition);
            words.push(if self.interlocking {
                self.own_bit(both)
            } else {
                self.ballot(both)
            });
        }
        let (low, high) = match destination {
            Destination::Exec => (EXEC_LO, EXEC_HI),
            Destination::Scalar(NULL) | Destination::Vector(_) => return,
            Destination::Scalar(register) => (register, register.wrapping_add(1)),
        };
        if let (Some(upper), Some(&word)) = (self.upper, words.first()) {
            let zero = self.int(0);
            let low_word = self.select(upper, zero, word);
            let high_word = self.select(upper, word, zero);
            self.set_scalar(low, low_word);
            self.set_scalar(high, high_word);
            return;
        }
        if let Some(&word) = words.first() {
            self.set_scalar(low, word);
        }
        if let Some(&word) = words.get(1) {
            self.set_scalar(high, word);
        }
    }

    /// Lowers a comparison: each active lane's bit of the result mask is
    /// whether its condition holds.
    fn compare_lanes(&mut self, form: &Form, op: &Op) -> Result<(), Refusal> {
        let uses: Vec<Ty> = op.uses.iter().copied().filter(|ty| ty.encoded()).collect();
        let ty = uses.first().copied().unwrap_or(Ty::U32);
        let mut conditions = Vec::new();
        for half in 0..self.halves {
            let a = self.modified(form.sources[0], ty, half, form.literal)?;
            let second = uses.get(1).copied().unwrap_or(ty);
            let b = self.modified(form.sources[1], second, half, form.literal)?;
            conditions.push(self.condition(op.name, ty, a, b)?);
        }
        self.write_lane_mask(form.destination, &conditions);
        Ok(())
    }

    /// The condition of comparison `name` on `a` and `b` of type `ty`.
    fn condition(&mut self, name: &str, ty: Ty, a: Value, b: Value) -> Result<Value, Refusal> {
        let stem = name
            .trim_start_matches("v_cmpx_")
            .trim_start_matches("v_cmp_");
        let (test, kind) = stem
            .split_once('_')
            .ok_or(Refusal::Opcode("an unnamed comparison"))?;
        if test == "class" {
            return self.float_class(ty, a, b);
        }
        if test == "f" || test == "t" || test == "tru" {
            return Ok(self.module.bool(test != "f"));
        }
        if is_float(ty) {
            let (a, b) = if ty == Ty::F16 {
                let (low_a, low_b) = (self.word(a, false), self.word(b, false));
                (self.widened(low_a), self.widened(low_b))
            } else if ty == Ty::F64 {
                let double = self.types.double;
                (
                    self.cast(Cast::Bitcast, a, double),
                    self.cast(Cast::Bitcast, b, double),
                )
            } else {
                (self.float_of(a), self.float_of(b))
            };
            let predicate = match test {
                "lt" => Predicate::Olt,
                "eq" => Predicate::Oeq,
                "le" => Predicate::Ole,
                "gt" => Predicate::Ogt,
                "lg" => Predicate::One,
                "ge" => Predicate::Oge,
                "o" => Predicate::Ord,
                "u" => Predicate::Uno,
                "nge" => Predicate::Ult,
                "nlg" => Predicate::Ueq,
                "ngt" => Predicate::Ule,
                "nle" => Predicate::Ugt,
                "neq" => Predicate::Une,
                "nlt" => Predicate::Uge,
                _ => return Err(Refusal::Opcode("a float comparison")),
            };
            return Ok(self.compare(predicate, a, b));
        }
        let signed = kind.starts_with('i');
        let (a, b) = if ty == Ty::U16 || kind.ends_with("16") {
            (self.short_integer(a, signed), self.short_integer(b, signed))
        } else {
            (a, b)
        };
        let predicate = match (test, signed) {
            ("lt", true) => Predicate::SLt,
            ("le", true) => Predicate::SLe,
            ("gt", true) => Predicate::SGt,
            ("ge", true) => Predicate::SGe,
            ("lt", false) => Predicate::ULt,
            ("le", false) => Predicate::ULe,
            ("gt", false) => Predicate::UGt,
            ("ge", false) => Predicate::UGe,
            ("eq", _) => Predicate::Eq,
            ("ne" | "lg", _) => Predicate::Ne,
            _ => return Err(Refusal::Opcode("an integer comparison")),
        };
        Ok(self.compare(predicate, a, b))
    }

    /// The low 16 bits of `value`, sign extended when `signed`.
    fn short_integer(&mut self, value: Value, signed: bool) -> Value {
        let sixteen = self.int(16);
        let raised = self.binary(Binary::Shl, value, sixteen);
        let shift = if signed { Binary::AShr } else { Binary::LShr };
        self.binary(shift, raised, sixteen)
    }

    /// Whether the float `value` of type `ty` is of a class `classes`
    /// selects: bit 0 signalling NaN, 1 quiet NaN, 2 negative infinity, 3
    /// negative normal, 4 negative denormal, 5 negative zero, 6 positive
    /// zero, 7 positive denormal, 8 positive normal, 9 positive infinity.
    fn float_class(&mut self, ty: Ty, value: Value, classes: Value) -> Result<Value, Refusal> {
        if ty != Ty::F32 {
            return Err(Refusal::Feature("classes of other than 32-bit floats"));
        }
        let int = |translator: &mut Self, value: u32| translator.int(value);
        let sign_mask = int(self, 0x8000_0000);
        let magnitude_mask = int(self, 0x7FFF_FFFF);
        let magnitude = self.binary(Binary::And, value, magnitude_mask);
        let negative_bit = self.binary(Binary::And, value, sign_mask);
        let zero = int(self, 0);
        let negative = self.compare(Predicate::Ne, negative_bit, zero);
        let infinity = int(self, 0x7F80_0000);
        let quiet = int(self, 0x7FC0_0000);
        let smallest_normal = int(self, 0x0080_0000);
        let is_nan = self.compare(Predicate::UGt, magnitude, infinity);
        let is_quiet = self.compare(Predicate::UGe, magnitude, quiet);
        let is_infinite = self.compare(Predicate::Eq, magnitude, infinity);
        let is_zero = self.compare(Predicate::Eq, magnitude, zero);
        let below_normal = self.compare(Predicate::ULt, magnitude, smallest_normal);
        let yes = self.module.bool(true);
        let not_zero = self.binary(Binary::Xor, is_zero, yes);
        let is_denormal = self.binary(Binary::And, below_normal, not_zero);
        let finite = self.compare(Predicate::ULt, magnitude, infinity);
        let not_below = self.binary(Binary::Xor, below_normal, yes);
        let is_normal = self.binary(Binary::And, finite, not_below);
        let not_quiet = self.binary(Binary::Xor, is_quiet, yes);
        let signalling = self.binary(Binary::And, is_nan, not_quiet);
        let quiet_nan = self.binary(Binary::And, is_nan, is_quiet);
        let positive = self.binary(Binary::Xor, negative, yes);
        let mut any = self.module.bool(false);
        let tests = [
            (0, signalling, None),
            (1, quiet_nan, None),
            (2, is_infinite, Some(true)),
            (3, is_normal, Some(true)),
            (4, is_denormal, Some(true)),
            (5, is_zero, Some(true)),
            (6, is_zero, Some(false)),
            (7, is_denormal, Some(false)),
            (8, is_normal, Some(false)),
            (9, is_infinite, Some(false)),
        ];
        for (bit, test, sign) in tests {
            let shifted = {
                let amount = int(self, bit);
                self.binary(Binary::LShr, classes, amount)
            };
            let one = int(self, 1);
            let selected = self.binary(Binary::And, shifted, one);
            let selected = self.compare(Predicate::Ne, selected, zero);
            let signed = match sign {
                Some(true) => self.binary(Binary::And, test, negative),
                Some(false) => self.binary(Binary::And, test, positive),
                None => test,
            };
            let hit = self.binary(Binary::And, selected, signed);
            any = self.binary(Binary::Or, any, hit);
        }
        Ok(any)
    }

    /// Lowers `v_readfirstlane_b32`: the value of the first active lane, or
    /// of lane 0 when none is, read from the half holding that lane. A PC
    /// wave running one half reads its own first active lane, which holds
    /// what the wave's does where the split was planned.
    fn read_first_lane(&mut self, form: &Form) -> Result<(), Refusal> {
        let Destination::Scalar(register) = form.destination else {
            return Err(Refusal::Opcode("v_readfirstlane_b32"));
        };
        if self.trade() == Some(split::Trade::First) {
            return self.read_first_traded(register, form);
        }
        let zero = self.int(0);
        let low = self.mask_word(EXEC_LO, 0);
        let source = form.sources[0];
        let low_value = self.modified(source, Ty::U32, 0, form.literal)?;
        let (word, value) = if self.halves == 2 {
            let high = self.scalar(EXEC_HI);
            let low_empty = self.compare(Predicate::Eq, low, zero);
            let high_present = self.compare(Predicate::Ne, high, zero);
            let upper = self.binary(Binary::And, low_empty, high_present);
            let high_value = self.modified(source, Ty::U32, 1, form.literal)?;
            (
                self.select(upper, high, low),
                self.select(upper, high_value, low_value),
            )
        } else {
            (low, low_value)
        };
        if self.present.is_some() && self.known_exec(0) == Some(u32::MAX) {
            return Err(super::lanes::ENABLED_READS);
        }
        let lane = if let Some(known) = self.module.int_value(word) {
            self.int(if known == 0 {
                0
            } else {
                known.trailing_zeros()
            })
        } else {
            let int = self.types.int;
            let first = self.call(Operation::FirstbitLo, int, int, &[int], &[word]);
            let empty = self.compare(Predicate::Eq, word, zero);
            self.select(empty, zero, first)
        };
        let read = self.read_lane_at(value, lane);
        self.set_scalar(register, read);
        Ok(())
    }

    /// Lowers `v_readfirstlane_b32` where the halves of a wave run on PC
    /// waves of their own and trade: the value of the wave's first active
    /// lane, the lower half's first where it has one, else the upper's,
    /// and lane 0's where no lane is active.
    fn read_first_traded(&mut self, register: u8, form: &Form) -> Result<(), Refusal> {
        let upper = self.upper.ok_or(Refusal::Opcode("v_readfirstlane_b32"))?;
        let word = self.mask_word(EXEC_LO, 0);
        let zero = self.int(0);
        let int = self.types.int;
        let first = self.call(Operation::FirstbitLo, int, int, &[int], &[word]);
        let empty = self.compare(Predicate::Eq, word, zero);
        let lane = self.select(empty, zero, first);
        let value = self.modified(form.sources[0], Ty::U32, 0, form.literal)?;
        let own = self.read_lane_at(value, lane);
        let present = self.compare(Predicate::Ne, word, zero);
        let one = self.int(1);
        let flag = self.select(present, one, zero);
        let other = self.trade_halves(&[flag, own]);
        let other_present = self.compare(Predicate::Ne, other[0], zero);
        let lower_present = self.select(upper, other_present, present);
        let lower = self.select(upper, other[1], own);
        let higher = self.select(upper, own, other[1]);
        let read = self.select(lower_present, lower, higher);
        let upper_present = self.select(upper, present, other_present);
        let none = self.binary(Binary::Or, lower_present, upper_present);
        let yes = self.module.bool(true);
        let none = self.binary(Binary::Xor, none, yes);
        let read = self.select(none, lower, read);
        self.set_scalar(register, read);
        Ok(())
    }

    /// Lowers `v_readlane_b32`: a vector register's value in a lane a
    /// scalar names, read from the half holding that lane. A lane that
    /// `v_writelane_b32` filled, the register written no other way since,
    /// gives the value written, whether or not the PC runs that lane: where
    /// that is known while lowering, or the split plan says so.
    fn read_lane(&mut self, form: &Form) -> Result<(), Refusal> {
        let Destination::Scalar(register) = form.destination else {
            return Err(Refusal::Opcode("v_readlane_b32"));
        };
        let field = form.sources[1].field;
        if field >= 256 {
            return Err(Refusal::Feature("lanes named by vector registers"));
        }
        let selector = self.source(field, Ty::U32, 0, form.literal)?;
        let mask = self.int(if self.wide_masks() { 63 } else { 31 });
        let selector = self.binary(Binary::And, selector, mask);
        let slot = form.sources[0]
            .field
            .checked_sub(256)
            .and_then(|vector| u8::try_from(vector).ok())
            .zip(
                self.module
                    .int_value(selector)
                    .and_then(|lane| u8::try_from(lane).ok()),
            )
            .and_then(|key| self.slots.get(&key).copied());
        let filled = slot.map(|(value, valid)| (self.read(value), self.read(valid)));
        if let Some((value, valid)) = filled
            && (self.written.binary_search(&self.at).is_ok()
                || self.module.int_value(valid).is_some_and(|known| known != 0))
        {
            self.set_scalar(register, value);
            return Ok(());
        }
        if self.alone {
            if self
                .module
                .int_value(selector)
                .is_none_or(|lane| lane >= 32)
            {
                return Err(Refusal::Feature("lane reads over a wave's halves"));
            }
            let value = self.modified(form.sources[0], Ty::U32, 0, form.literal)?;
            let read = self.read_lane_at(value, selector);
            self.set_scalar(register, read);
            return Ok(());
        }
        if let Some(upper) = self.upper {
            if self.trade() != Some(split::Trade::Lane) {
                return Err(Refusal::Feature("lane reads over a wave's halves"));
            }
            let thirty_one = self.int(31);
            let lane = self.binary(Binary::And, selector, thirty_one);
            let value = self.modified(form.sources[0], Ty::U32, 0, form.literal)?;
            let own = self.read_lane_at(value, lane);
            let other = self.trade_halves(&[own])[0];
            let thirty_two = self.int(32);
            let owner = self.compare(Predicate::UGe, selector, thirty_two);
            let mine = self.compare(Predicate::Eq, owner, upper);
            let read = self.select(mine, own, other);
            self.set_scalar(register, read);
            return Ok(());
        }
        let thirty_one = self.int(31);
        let lane = self.binary(Binary::And, selector, thirty_one);
        let low = self.modified(form.sources[0], Ty::U32, 0, form.literal)?;
        let value = if self.halves == 2 {
            let high = self.modified(form.sources[0], Ty::U32, 1, form.literal)?;
            let thirty_two = self.int(32);
            let upper = self.compare(Predicate::UGe, selector, thirty_two);
            self.select(upper, high, low)
        } else {
            low
        };
        let read = if self.present.is_some() {
            self.present_read(value, lane)?
        } else {
            self.read_lane_at(value, lane)
        };
        let read = match filled {
            Some((value, valid)) => self.select(valid, value, read),
            None => read,
        };
        self.set_scalar(register, read);
        Ok(())
    }

    /// Lowers `v_writelane_b32`: a scalar value into one lane's vector
    /// register, whatever the execution mask, kept in the lane's slot too
    /// when the lane is known.
    fn write_lane(&mut self, form: &Form) -> Result<(), Refusal> {
        let Destination::Vector(register) = form.destination else {
            return Err(Refusal::Opcode("v_writelane_b32"));
        };
        let value = self.source(form.sources[0].field, Ty::U32, 0, form.literal)?;
        let selector = self.source(form.sources[1].field, Ty::U32, 0, form.literal)?;
        let mask = self.int(if self.wide_masks() { 63 } else { 31 });
        let selector = self.binary(Binary::And, selector, mask);
        for half in 0..self.halves {
            let lane = self.console_lane(half);
            let chosen = self.compare(Predicate::Eq, selector, lane);
            let old = self.vgpr(register, half);
            let new = self.select(chosen, value, old);
            self.write(super::vgpr_variable(register, half), new);
        }
        match self
            .module
            .int_value(selector)
            .and_then(|lane| u8::try_from(lane).ok())
        {
            Some(lane) => {
                let (slot, valid) = self.lane_slot(register, lane);
                self.write(slot, value);
                let yes = self.module.bool(true);
                self.write(valid, yes);
            }
            None => self.forget_slots(register),
        }
        Ok(())
    }

    /// The result of `op` on `arguments` (`i32` or `i64` bits) in `half`,
    /// and its carry out where it has one.
    fn compute(
        &mut self,
        op: &Op,
        arguments: &[Value],
        half: u8,
    ) -> Result<(Value, Option<Value>), Refusal> {
        let name = op.name;
        let argument = |index: usize| arguments.get(index).copied().ok_or(Refusal::Opcode(name));
        if let Some(result) = self.compute_float(name, arguments)? {
            return Ok((result, None));
        }
        if let Some(result) = self.compute_carry(name, arguments)? {
            return Ok(result);
        }
        if let Some(result) = self.compute_bits(name, arguments, half)? {
            return Ok((result, None));
        }
        let result = match name {
            "v_mov_b32" => argument(0)?,
            "v_cndmask_b32" => {
                let condition = self.int(0);
                let condition = self.compare(Predicate::Ne, argument(2)?, condition);
                self.select(condition, argument(1)?, argument(0)?)
            }
            "v_add_nc_u32" | "v_add_u32" => self.binary(Binary::Add, argument(0)?, argument(1)?),
            "v_sub_nc_u32" | "v_sub_u32" => self.binary(Binary::Sub, argument(0)?, argument(1)?),
            "v_subrev_nc_u32" | "v_subrev_u32" => {
                self.binary(Binary::Sub, argument(1)?, argument(0)?)
            }
            "v_and_b32" => self.binary(Binary::And, argument(0)?, argument(1)?),
            "v_or_b32" => self.binary(Binary::Or, argument(0)?, argument(1)?),
            "v_xor_b32" => self.binary(Binary::Xor, argument(0)?, argument(1)?),
            "v_xnor_b32" => {
                let x = self.binary(Binary::Xor, argument(0)?, argument(1)?);
                let ones = self.int(u32::MAX);
                self.binary(Binary::Xor, x, ones)
            }
            "v_not_b32" => {
                let ones = self.int(u32::MAX);
                self.binary(Binary::Xor, argument(0)?, ones)
            }
            "v_lshlrev_b32" | "v_lshrrev_b32" | "v_ashrrev_i32" => {
                let thirty_one = self.int(31);
                let amount = self.binary(Binary::And, argument(0)?, thirty_one);
                let operation = match name {
                    "v_lshlrev_b32" => Binary::Shl,
                    "v_lshrrev_b32" => Binary::LShr,
                    _ => Binary::AShr,
                };
                self.binary(operation, argument(1)?, amount)
            }
            "v_lshlrev_b64" | "v_lshrrev_b64" | "v_ashrrev_i64" => {
                let sixty_three = self.int(63);
                let amount = self.binary(Binary::And, argument(0)?, sixty_three);
                let long = self.types.long;
                let amount = self.cast(Cast::ZExt, amount, long);
                let operation = match name {
                    "v_lshlrev_b64" => Binary::Shl,
                    "v_lshrrev_b64" => Binary::LShr,
                    _ => Binary::AShr,
                };
                self.binary(operation, argument(1)?, amount)
            }
            "v_min_i32" | "v_max_i32" | "v_min_u32" | "v_max_u32" => {
                let operation = match name {
                    "v_min_i32" => Operation::IMin,
                    "v_max_i32" => Operation::IMax,
                    "v_min_u32" => Operation::UMin,
                    _ => Operation::UMax,
                };
                let int = self.types.int;
                self.call(
                    operation,
                    int,
                    int,
                    &[int, int],
                    &[argument(0)?, argument(1)?],
                )
            }
            "v_mul_lo_u32" | "v_mul_lo_i32" => self.binary(Binary::Mul, argument(0)?, argument(1)?),
            "v_mul_hi_u32" => self.high_product(argument(0)?, argument(1)?, Cast::ZExt),
            "v_mul_hi_i32" => self.high_product(argument(0)?, argument(1)?, Cast::SExt),
            "v_mul_u32_u24" | "v_mul_i32_i24" | "v_mad_u32_u24" | "v_mad_i32_i24" => {
                let signed = name.contains("i24");
                let a = self.twenty_four(argument(0)?, signed);
                let b = self.twenty_four(argument(1)?, signed);
                let product = self.binary(Binary::Mul, a, b);
                if name.starts_with("v_mad") {
                    self.binary(Binary::Add, product, argument(2)?)
                } else {
                    product
                }
            }
            "v_mul_hi_u32_u24" | "v_mul_hi_i32_i24" => {
                let signed = name.contains("i24");
                let a = self.twenty_four(argument(0)?, signed);
                let b = self.twenty_four(argument(1)?, signed);
                self.high_product(a, b, if signed { Cast::SExt } else { Cast::ZExt })
            }
            _ => return Err(Refusal::Opcode(name)),
        };
        Ok((result, None))
    }

    /// The three-operand, bit field and lane-count arithmetic; `None` for
    /// other opcodes.
    fn compute_bits(
        &mut self,
        name: &'static str,
        arguments: &[Value],
        half: u8,
    ) -> Result<Option<Value>, Refusal> {
        let argument = |index: usize| arguments.get(index).copied().ok_or(Refusal::Opcode(name));
        if let Some(result) = self.compute_lane_bits(name, arguments, half)? {
            return Ok(Some(result));
        }
        Ok(Some(match name {
            "v_add3_u32" => {
                let sum = self.binary(Binary::Add, argument(0)?, argument(1)?);
                self.binary(Binary::Add, sum, argument(2)?)
            }
            "v_lshl_add_u32" | "v_add_lshl_u32" | "v_lshl_or_b32" => {
                let thirty_one = self.int(31);
                if name == "v_add_lshl_u32" {
                    let sum = self.binary(Binary::Add, argument(0)?, argument(1)?);
                    let amount = self.binary(Binary::And, argument(2)?, thirty_one);
                    self.binary(Binary::Shl, sum, amount)
                } else {
                    let amount = self.binary(Binary::And, argument(1)?, thirty_one);
                    let shifted = self.binary(Binary::Shl, argument(0)?, amount);
                    let operation = if name == "v_lshl_add_u32" {
                        Binary::Add
                    } else {
                        Binary::Or
                    };
                    self.binary(operation, shifted, argument(2)?)
                }
            }
            "v_and_or_b32" => {
                let both = self.binary(Binary::And, argument(0)?, argument(1)?);
                self.binary(Binary::Or, both, argument(2)?)
            }
            "v_or3_b32" => {
                let either = self.binary(Binary::Or, argument(0)?, argument(1)?);
                self.binary(Binary::Or, either, argument(2)?)
            }
            "v_xor3_b32" => {
                let either = self.binary(Binary::Xor, argument(0)?, argument(1)?);
                self.binary(Binary::Xor, either, argument(2)?)
            }
            "v_xad_u32" => {
                let differ = self.binary(Binary::Xor, argument(0)?, argument(1)?);
                self.binary(Binary::Add, differ, argument(2)?)
            }
            "v_bfe_u32" | "v_bfe_i32" => self.vector_field_extract(
                argument(0)?,
                argument(1)?,
                argument(2)?,
                name == "v_bfe_i32",
            ),
            "v_bfi_b32" => {
                let kept = self.binary(Binary::And, argument(0)?, argument(1)?);
                let ones = self.int(u32::MAX);
                let inverse = self.binary(Binary::Xor, argument(0)?, ones);
                let others = self.binary(Binary::And, inverse, argument(2)?);
                self.binary(Binary::Or, kept, others)
            }
            "v_bfm_b32" => {
                let thirty_one = self.int(31);
                let width = self.binary(Binary::And, argument(0)?, thirty_one);
                let offset = self.binary(Binary::And, argument(1)?, thirty_one);
                let one = self.int(1);
                let shifted = self.binary(Binary::Shl, one, width);
                let mask = self.binary(Binary::Sub, shifted, one);
                self.binary(Binary::Shl, mask, offset)
            }
            _ => return Ok(None),
        }))
    }

    /// Byte alignment, bit counts and searches, three-way choices, lane
    /// counts and byte permutes; `None` for other opcodes.
    fn compute_lane_bits(
        &mut self,
        name: &'static str,
        arguments: &[Value],
        half: u8,
    ) -> Result<Option<Value>, Refusal> {
        let argument = |index: usize| arguments.get(index).copied().ok_or(Refusal::Opcode(name));
        Ok(Some(match name {
            "v_alignbit_b32" | "v_alignbyte_b32" => {
                let joined = self.join(argument(1)?, argument(0)?);
                let mask = self.int(if name == "v_alignbit_b32" { 31 } else { 3 });
                let amount = self.binary(Binary::And, argument(2)?, mask);
                let amount = if name == "v_alignbyte_b32" {
                    let three = self.int(3);
                    self.binary(Binary::Shl, amount, three)
                } else {
                    amount
                };
                let long = self.types.long;
                let amount = self.cast(Cast::ZExt, amount, long);
                let shifted = self.binary(Binary::LShr, joined, amount);
                let int = self.types.int;
                self.cast(Cast::Trunc, shifted, int)
            }
            "v_bcnt_u32_b32" => {
                let int = self.types.int;
                let count = self.call(Operation::Countbits, int, int, &[int], &[argument(0)?]);
                self.binary(Binary::Add, count, argument(1)?)
            }
            "v_ffbl_b32" | "v_ffbh_u32" | "v_ffbh_i32" | "v_bfrev_b32" => {
                let operation = match name {
                    "v_ffbl_b32" => Operation::FirstbitLo,
                    "v_ffbh_u32" => Operation::FirstbitHi,
                    "v_ffbh_i32" => Operation::FirstbitSHi,
                    _ => Operation::Bfrev,
                };
                let int = self.types.int;
                self.call(operation, int, int, &[int], &[argument(0)?])
            }
            "v_min3_i32" | "v_max3_i32" | "v_min3_u32" | "v_max3_u32" | "v_med3_i32"
            | "v_med3_u32" => self.three_way(name, argument(0)?, argument(1)?, argument(2)?),
            "v_mbcnt_lo_u32_b32" | "v_mbcnt_hi_u32_b32" => {
                let mask = match (self.trade(), self.upper) {
                    (Some(split::Trade::Word(owner)), Some(upper)) => {
                        let own = argument(0)?;
                        let other = self.trade_halves(&[own])[0];
                        if owner {
                            self.select(upper, own, other)
                        } else {
                            self.select(upper, other, own)
                        }
                    }
                    _ => argument(0)?,
                };
                self.mask_count(name, mask, argument(1)?, half)
            }
            "v_sad_u32" => {
                let difference = {
                    let a = argument(0)?;
                    let b = argument(1)?;
                    let larger = self.compare(Predicate::UGt, a, b);
                    let forward = self.binary(Binary::Sub, a, b);
                    let backward = self.binary(Binary::Sub, b, a);
                    self.select(larger, forward, backward)
                };
                self.binary(Binary::Add, difference, argument(2)?)
            }
            "v_perm_b32" => self.permute_bytes(argument(0)?, argument(1)?, argument(2)?),
            _ => return Ok(None),
        }))
    }

    /// A cube map helper on direction `(x, y, z)`: the face (`v_cubeid`),
    /// the face's s and t coordinates (`v_cubesc`, `v_cubetc`) or twice the
    /// major axis (`v_cubema`). The z axis wins ties, then y.
    fn cube(&mut self, name: &str, x: Value, y: Value, z: Value) -> Value {
        let float = self.types.float;
        let magnitude = |translator: &mut Self, value: Value| {
            translator.call(Operation::FAbs, float, float, &[float], &[value])
        };
        let (ax, ay, az) = (magnitude(self, x), magnitude(self, y), magnitude(self, z));
        let z_over_x = self.compare(Predicate::Oge, az, ax);
        let z_over_y = self.compare(Predicate::Oge, az, ay);
        let z_major = self.binary(Binary::And, z_over_x, z_over_y);
        let y_major = self.compare(Predicate::Oge, ay, ax);
        let zero = self.module.f32(0);
        let x_positive = self.compare(Predicate::Oge, x, zero);
        let y_positive = self.compare(Predicate::Oge, y, zero);
        let z_positive = self.compare(Predicate::Oge, z, zero);
        let negative = |translator: &mut Self, value: Value| {
            let negative_zero = translator.module.f32(0x8000_0000);
            translator.binary(Binary::FSub, negative_zero, value)
        };
        let pick = |translator: &mut Self, z_case: Value, y_case: Value, x_case: Value| {
            let lower = translator.select(y_major, y_case, x_case);
            translator.select(z_major, z_case, lower)
        };
        match name {
            "v_cubeid_f32" => {
                let face = |translator: &mut Self, positive: Value, first: f32| {
                    let plus = translator.module.f32(first.to_bits());
                    let minus = translator.module.f32((first + 1.0).to_bits());
                    translator.select(positive, plus, minus)
                };
                let z_face = face(self, z_positive, 4.0);
                let y_face = face(self, y_positive, 2.0);
                let x_face = face(self, x_positive, 0.0);
                pick(self, z_face, y_face, x_face)
            }
            "v_cubesc_f32" => {
                let minus_x = negative(self, x);
                let minus_z = negative(self, z);
                let z_case = self.select(z_positive, x, minus_x);
                let x_case = self.select(x_positive, minus_z, z);
                pick(self, z_case, x, x_case)
            }
            "v_cubetc_f32" => {
                let minus_y = negative(self, y);
                let minus_z = negative(self, z);
                let y_case = self.select(y_positive, z, minus_z);
                pick(self, minus_y, y_case, minus_y)
            }
            _ => {
                let two = self.module.f32(2.0_f32.to_bits());
                let doubled_z = self.binary(Binary::FMul, z, two);
                let doubled_y = self.binary(Binary::FMul, y, two);
                let doubled_x = self.binary(Binary::FMul, x, two);
                pick(self, doubled_z, doubled_y, doubled_x)
            }
        }
    }

    /// The low 24 bits of `value`, sign-extended when `signed`.
    fn twenty_four(&mut self, value: Value, signed: bool) -> Value {
        let eight = self.int(8);
        let up = self.binary(Binary::Shl, value, eight);
        self.binary(if signed { Binary::AShr } else { Binary::LShr }, up, eight)
    }

    /// The bit field of `value` at `offset` (5 bits) of `width` (5 bits).
    fn vector_field_extract(
        &mut self,
        value: Value,
        offset: Value,
        width: Value,
        signed: bool,
    ) -> Value {
        let thirty_one = self.int(31);
        let offset = self.binary(Binary::And, offset, thirty_one);
        let width = self.binary(Binary::And, width, thirty_one);
        let zero = self.int(0);
        let none = self.compare(Predicate::Eq, width, zero);
        let shifted = self.binary(Binary::LShr, value, offset);
        let thirty_two = self.int(32);
        let unused = self.binary(Binary::Sub, thirty_two, width);
        let unused = self.binary(Binary::And, unused, thirty_one);
        let up = self.binary(Binary::Shl, shifted, unused);
        let down = self.binary(if signed { Binary::AShr } else { Binary::LShr }, up, unused);
        self.select(none, zero, down)
    }

    /// The minimum, maximum or median of three integers.
    fn three_way(&mut self, name: &str, a: Value, b: Value, c: Value) -> Value {
        let int = self.types.int;
        let signed = name.ends_with("i32");
        let (min, max) = if signed {
            (Operation::IMin, Operation::IMax)
        } else {
            (Operation::UMin, Operation::UMax)
        };
        let pair = |translator: &mut Self, operation: Operation, x: Value, y: Value| {
            translator.call(operation, int, int, &[int, int], &[x, y])
        };
        match &name[..5] {
            "v_min" => {
                let first = pair(self, min, a, b);
                pair(self, min, first, c)
            }
            "v_max" => {
                let first = pair(self, max, a, b);
                pair(self, max, first, c)
            }
            _ => {
                let low = pair(self, min, a, b);
                let high = pair(self, max, a, b);
                let capped = pair(self, min, high, c);
                pair(self, max, low, capped)
            }
        }
    }

    /// `v_mbcnt_lo_u32_b32` and `v_mbcnt_hi_u32_b32`: the set bits of the
    /// mask below this lane, in the low or high 32 lanes, plus `addend`.
    /// The halves of a merged stage run each vertex or primitive as the
    /// first lane of its wave, which the hardware may give it as well as
    /// any other, so no lane lies below.
    fn mask_count(&mut self, name: &str, mask: Value, addend: Value, half: u8) -> Value {
        if matches!(self.program.stage, Stage::Es | Stage::Gs) {
            return addend;
        }
        let high = name == "v_mbcnt_hi_u32_b32";
        let int = self.types.int;
        let upper = self.upper_half(half);
        let below = if high {
            let zero = self.int(0);
            self.select(upper, self.lane, zero)
        } else {
            let thirty_two = self.int(32);
            self.select(upper, thirty_two, self.lane)
        };
        let one = self.int(1);
        let thirty_two = self.int(32);
        let full = self.compare(Predicate::UGe, below, thirty_two);
        let thirty_one = self.int(31);
        let safe = self.binary(Binary::And, below, thirty_one);
        let shifted = self.binary(Binary::Shl, one, safe);
        let partial = self.binary(Binary::Sub, shifted, one);
        let ones = self.int(u32::MAX);
        let window = self.select(full, ones, partial);
        let selected = self.binary(Binary::And, mask, window);
        let count = self.call(Operation::Countbits, int, int, &[int], &[selected]);
        self.binary(Binary::Add, count, addend)
    }

    /// `v_perm_b32`: each result byte chosen from the eight bytes of `a`
    /// (high) and `b` (low) by a selector byte of `selector`.
    fn permute_bytes(&mut self, a: Value, b: Value, selector: Value) -> Value {
        let joined = self.join(b, a);
        let mut result = self.int(0);
        for index in 0..4_u32 {
            let shift = self.int(index * 8);
            let choice = self.binary(Binary::LShr, selector, shift);
            let byte_mask = self.int(0xFF);
            let choice = self.binary(Binary::And, choice, byte_mask);
            let seven = self.int(7);
            let small = self.compare(Predicate::ULe, choice, seven);
            let picked = {
                let three = self.int(3);
                let amount = self.binary(Binary::Shl, choice, three);
                let sixty_three = self.int(63);
                let amount = self.binary(Binary::And, amount, sixty_three);
                let long = self.types.long;
                let amount = self.cast(Cast::ZExt, amount, long);
                let shifted = self.binary(Binary::LShr, joined, amount);
                let int = self.types.int;
                let narrow = self.cast(Cast::Trunc, shifted, int);
                self.binary(Binary::And, narrow, byte_mask)
            };
            let sign_byte = {
                let eight = self.int(8);
                let which = self.binary(Binary::Sub, choice, eight);
                let three = self.int(3);
                let which = self.binary(Binary::And, which, three);
                let sixteen = self.int(16);
                let position = self.binary(Binary::Mul, which, sixteen);
                let fifteen = self.int(15);
                let position = self.binary(Binary::Add, position, fifteen);
                let long = self.types.long;
                let position = self.cast(Cast::ZExt, position, long);
                let shifted = self.binary(Binary::LShr, joined, position);
                let int = self.types.int;
                let narrow = self.cast(Cast::Trunc, shifted, int);
                let one = self.int(1);
                let bit = self.binary(Binary::And, narrow, one);
                let zero = self.int(0);
                let set = self.compare(Predicate::Ne, bit, zero);
                self.select(set, byte_mask, zero)
            };
            let twelve = self.int(12);
            let is_sign = self.compare(Predicate::ULt, choice, twelve);
            let zero_byte = self.compare(Predicate::Eq, choice, twelve);
            let zero = self.int(0);
            let ones_byte = self.int(0xFF);
            let constant = self.select(zero_byte, zero, ones_byte);
            let constant = self.select(is_sign, sign_byte, constant);
            let value = self.select(small, picked, constant);
            let placed = self.binary(Binary::Shl, value, shift);
            result = self.binary(Binary::Or, result, placed);
        }
        result
    }

    /// The carrying additions and subtractions; `None` for other opcodes.
    fn compute_carry(
        &mut self,
        name: &'static str,
        arguments: &[Value],
    ) -> Result<Option<(Value, Option<Value>)>, Refusal> {
        let argument = |index: usize| {
            arguments
                .get(index)
                .copied()
                .ok_or(Refusal::Opcode("a carry operation"))
        };
        let carry_in = |translator: &mut Self| -> Result<Value, Refusal> {
            let zero = translator.int(0);
            let value = argument(2)?;
            Ok(translator.compare(Predicate::Ne, value, zero))
        };
        Ok(Some(match name {
            "v_add_co_u32" => {
                let (sum, carry) = self.add_with_carry(argument(0)?, argument(1)?, None);
                (sum, Some(carry))
            }
            "v_add_co_ci_u32" => {
                let carry = carry_in(self)?;
                let (sum, carry) = self.add_with_carry(argument(0)?, argument(1)?, Some(carry));
                (sum, Some(carry))
            }
            "v_sub_co_u32" | "v_subrev_co_u32" => {
                let (a, b) = if name == "v_sub_co_u32" {
                    (argument(0)?, argument(1)?)
                } else {
                    (argument(1)?, argument(0)?)
                };
                let (difference, borrow) = self.subtract_with_borrow(a, b, None);
                (difference, Some(borrow))
            }
            "v_sub_co_ci_u32" | "v_subrev_co_ci_u32" => {
                let borrow = carry_in(self)?;
                let (a, b) = if name == "v_sub_co_ci_u32" {
                    (argument(0)?, argument(1)?)
                } else {
                    (argument(1)?, argument(0)?)
                };
                let (difference, borrow) = self.subtract_with_borrow(a, b, Some(borrow));
                (difference, Some(borrow))
            }
            "v_mad_u64_u32" | "v_mad_i64_i32" => {
                let extend = if name == "v_mad_u64_u32" {
                    Cast::ZExt
                } else {
                    Cast::SExt
                };
                let long = self.types.long;
                let a = self.cast(extend, argument(0)?, long);
                let b = self.cast(extend, argument(1)?, long);
                let product = self.binary(Binary::Mul, a, b);
                let sum = self.binary(Binary::Add, product, argument(2)?);
                let carry = if extend == Cast::ZExt {
                    self.compare(Predicate::ULt, sum, argument(2)?)
                } else {
                    self.module.bool(false)
                };
                (sum, Some(carry))
            }
            _ => return Ok(None),
        }))
    }

    /// The float arithmetic; `None` for other opcodes.
    fn compute_float(
        &mut self,
        name: &'static str,
        arguments: &[Value],
    ) -> Result<Option<Value>, Refusal> {
        let float = self.types.float;
        if let Some(result) = self.compute_double(name, arguments)? {
            return Ok(Some(result));
        }
        if let Some(result) = self.compute_conversion(name, arguments)? {
            return Ok(Some(result));
        }
        let floats: Vec<Value> = if name.ends_with("_f32") && !name.starts_with("v_cvt_f32") {
            arguments
                .iter()
                .map(|&argument| self.float_of(argument))
                .collect()
        } else {
            Vec::new()
        };
        let argument = |index: usize| {
            floats
                .get(index)
                .copied()
                .ok_or(Refusal::Opcode("a float operation"))
        };
        let unary = |translator: &mut Self, operation: Operation, value: Value| {
            translator.call(operation, float, float, &[float], &[value])
        };
        let binary_op = |translator: &mut Self, operation: Operation, a: Value, b: Value| {
            translator.call(operation, float, float, &[float, float], &[a, b])
        };
        if let Some(result) = self.compute_float_more(name, arguments)? {
            return Ok(Some(self.float_bits(result)));
        }
        let result = match name {
            "v_add_f32" => self.binary(Binary::FAdd, argument(0)?, argument(1)?),
            "v_sub_f32" => self.binary(Binary::FSub, argument(0)?, argument(1)?),
            "v_subrev_f32" => self.binary(Binary::FSub, argument(1)?, argument(0)?),
            "v_mul_f32" => self.binary(Binary::FMul, argument(0)?, argument(1)?),
            "v_mul_legacy_f32" => {
                let product = self.binary(Binary::FMul, argument(0)?, argument(1)?);
                let zero = self.module.f32(0);
                let a_zero = self.compare(Predicate::Oeq, argument(0)?, zero);
                let b_zero = self.compare(Predicate::Oeq, argument(1)?, zero);
                let either = self.binary(Binary::Or, a_zero, b_zero);
                self.select(either, zero, product)
            }
            "v_min_f32" => binary_op(self, Operation::FMin, argument(0)?, argument(1)?),
            "v_max_f32" => binary_op(self, Operation::FMax, argument(0)?, argument(1)?),
            "v_fma_f32" | "v_mad_f32" | "v_fmac_f32" | "v_mac_f32" | "v_fma_legacy_f32"
            | "v_fmac_legacy_f32" => {
                let (a, b, c) = (argument(0)?, argument(1)?, argument(2)?);
                let product_sum = self.call(
                    Operation::FMad,
                    float,
                    float,
                    &[float, float, float],
                    &[a, b, c],
                );
                if name.contains("legacy") {
                    let zero = self.module.f32(0);
                    let a_zero = self.compare(Predicate::Oeq, a, zero);
                    let b_zero = self.compare(Predicate::Oeq, b, zero);
                    let either = self.binary(Binary::Or, a_zero, b_zero);
                    self.select(either, c, product_sum)
                } else {
                    product_sum
                }
            }
            "v_rcp_f32" | "v_rcp_iflag_f32" => {
                let one = self.module.f32(1.0_f32.to_bits());
                self.binary(Binary::FDiv, one, argument(0)?)
            }
            "v_rsq_f32" => unary(self, Operation::Rsqrt, argument(0)?),
            "v_sqrt_f32" => unary(self, Operation::Sqrt, argument(0)?),
            "v_exp_f32" => unary(self, Operation::Exp, argument(0)?),
            "v_log_f32" => unary(self, Operation::Log, argument(0)?),
            "v_fract_f32" => unary(self, Operation::Frc, argument(0)?),
            "v_trunc_f32" => unary(self, Operation::RoundZ, argument(0)?),
            "v_ceil_f32" => unary(self, Operation::RoundPi, argument(0)?),
            "v_floor_f32" => unary(self, Operation::RoundNi, argument(0)?),
            "v_rndne_f32" => unary(self, Operation::RoundNe, argument(0)?),
            _ => return Ok(None),
        };
        Ok(Some(if self.module.type_of(result) == float {
            self.float_bits(result)
        } else {
            result
        }))
    }

    /// The trigonometric, three-way and exponent float arithmetic; `None`
    /// for other opcodes.
    fn compute_float_more(
        &mut self,
        name: &'static str,
        arguments: &[Value],
    ) -> Result<Option<Value>, Refusal> {
        if !matches!(
            name,
            "v_fmamk_f32"
                | "v_madmk_f32"
                | "v_fmaak_f32"
                | "v_madak_f32"
                | "v_sin_f32"
                | "v_cos_f32"
                | "v_min3_f32"
                | "v_max3_f32"
                | "v_med3_f32"
                | "v_ldexp_f32"
                | "v_cubeid_f32"
                | "v_cubesc_f32"
                | "v_cubetc_f32"
                | "v_cubema_f32"
        ) {
            return Ok(None);
        }
        let float = self.types.float;
        let floats: Vec<Value> = arguments
            .iter()
            .map(|&argument| self.float_of(argument))
            .collect();
        let argument = |index: usize| {
            floats
                .get(index)
                .copied()
                .ok_or(Refusal::Opcode("a float operation"))
        };
        let unary = |translator: &mut Self, operation: Operation, value: Value| {
            translator.call(operation, float, float, &[float], &[value])
        };
        let binary_op = |translator: &mut Self, operation: Operation, a: Value, b: Value| {
            translator.call(operation, float, float, &[float, float], &[a, b])
        };
        Ok(Some(match name {
            "v_fmamk_f32" | "v_madmk_f32" => {
                let constant = argument(2)?;
                self.call(
                    Operation::FMad,
                    float,
                    float,
                    &[float, float, float],
                    &[argument(0)?, constant, argument(1)?],
                )
            }
            "v_fmaak_f32" | "v_madak_f32" => {
                let constant = argument(2)?;
                self.call(
                    Operation::FMad,
                    float,
                    float,
                    &[float, float, float],
                    &[argument(0)?, argument(1)?, constant],
                )
            }
            "v_cubeid_f32" | "v_cubesc_f32" | "v_cubetc_f32" | "v_cubema_f32" => {
                self.cube(name, argument(0)?, argument(1)?, argument(2)?)
            }
            "v_sin_f32" | "v_cos_f32" => {
                let turn = self.module.f32(std::f32::consts::TAU.to_bits());
                let radians = self.binary(Binary::FMul, argument(0)?, turn);
                let operation = if name == "v_sin_f32" {
                    Operation::Sin
                } else {
                    Operation::Cos
                };
                unary(self, operation, radians)
            }
            "v_min3_f32" | "v_max3_f32" | "v_med3_f32" => {
                let (a, b, c) = (argument(0)?, argument(1)?, argument(2)?);
                match &name[..5] {
                    "v_min" => {
                        let first = binary_op(self, Operation::FMin, a, b);
                        binary_op(self, Operation::FMin, first, c)
                    }
                    "v_max" => {
                        let first = binary_op(self, Operation::FMax, a, b);
                        binary_op(self, Operation::FMax, first, c)
                    }
                    _ => {
                        let low = binary_op(self, Operation::FMin, a, b);
                        let high = binary_op(self, Operation::FMax, a, b);
                        let capped = binary_op(self, Operation::FMin, high, c);
                        binary_op(self, Operation::FMax, low, capped)
                    }
                }
            }
            "v_ldexp_f32" => {
                let scale = self.int_to_float(
                    arguments.get(1).copied().ok_or(Refusal::Opcode(name))?,
                    true,
                );
                let factor = unary(self, Operation::Exp, scale);
                self.binary(Binary::FMul, argument(0)?, factor)
            }
            _ => return Ok(None),
        }))
    }

    /// The conversions between floats and integers; `None` for other
    /// opcodes.
    fn compute_conversion(
        &mut self,
        name: &'static str,
        arguments: &[Value],
    ) -> Result<Option<Value>, Refusal> {
        let float = self.types.float;
        let first = arguments.first().copied().ok_or(Refusal::Opcode(name))?;
        let unary = |translator: &mut Self, operation: Operation, value: Value| {
            translator.call(operation, float, float, &[float], &[value])
        };
        let argument = |translator: &mut Self, _index: usize| -> Result<Value, Refusal> {
            Ok(translator.float_of(first))
        };
        Ok(Some(match name {
            "v_cvt_i32_f32" | "v_cvt_u32_f32" | "v_cvt_flr_i32_f32" | "v_cvt_rpi_i32_f32" => {
                let mut value = argument(self, 0)?;
                if name == "v_cvt_flr_i32_f32" {
                    value = unary(self, Operation::RoundNi, value);
                } else if name == "v_cvt_rpi_i32_f32" {
                    let half = self.module.f32(0.5_f32.to_bits());
                    let raised = self.binary(Binary::FAdd, value, half);
                    value = unary(self, Operation::RoundNi, raised);
                }
                return Ok(Some(self.float_to_int(value, name != "v_cvt_u32_f32")));
            }
            "v_cvt_f32_i32" | "v_cvt_f32_u32" => {
                let value = arguments.first().copied().ok_or(Refusal::Opcode(name))?;
                let converted = self.int_to_float(value, name == "v_cvt_f32_i32");
                self.float_bits(converted)
            }
            "v_cvt_pk_u8_f32" => {
                let select = arguments.get(1).copied().ok_or(Refusal::Opcode(name))?;
                let packed = arguments.get(2).copied().ok_or(Refusal::Opcode(name))?;
                let value = argument(self, 0)?;
                let value = unary(self, Operation::RoundNe, value);
                let byte_value = self.saturated_byte(value);
                let three = self.int(3);
                let index = self.binary(Binary::And, select, three);
                let shift = self.binary(Binary::Shl, index, three);
                let placed = self.binary(Binary::Shl, byte_value, shift);
                let mask = self.int(0xFF);
                let hole = self.binary(Binary::Shl, mask, shift);
                let ones = self.int(u32::MAX);
                let keep = self.binary(Binary::Xor, hole, ones);
                let kept = self.binary(Binary::And, packed, keep);
                self.binary(Binary::Or, kept, placed)
            }
            "v_cvt_f32_ubyte0" | "v_cvt_f32_ubyte1" | "v_cvt_f32_ubyte2" | "v_cvt_f32_ubyte3" => {
                let value = arguments.first().copied().ok_or(Refusal::Opcode(name))?;
                let index = u32::from(name.as_bytes()[name.len() - 1] - b'0');
                let shift = self.int(index * 8);
                let shifted = self.binary(Binary::LShr, value, shift);
                let mask = self.int(0xFF);
                let byte_value = self.binary(Binary::And, shifted, mask);
                let converted = self.int_to_float(byte_value, false);
                self.float_bits(converted)
            }
            "v_cvt_f32_f16" => {
                let value = arguments.first().copied().ok_or(Refusal::Opcode(name))?;
                let int = self.types.int;
                let converted = self.call(Operation::LegacyF16ToF32, int, float, &[int], &[value]);
                self.float_bits(converted)
            }
            "v_cvt_pkrtz_f16_f32" => {
                let low =
                    self.half_toward_zero(arguments.first().copied().ok_or(Refusal::Opcode(name))?);
                let high =
                    self.half_toward_zero(arguments.get(1).copied().ok_or(Refusal::Opcode(name))?);
                let sixteen = self.int(16);
                let high = self.binary(Binary::Shl, high, sixteen);
                return Ok(Some(self.binary(Binary::Or, low, high)));
            }
            _ => return Ok(None),
        }))
    }

    /// The whole float `value` held to 0 through 255, as an integer; NaN
    /// gives 0.
    fn saturated_byte(&mut self, value: Value) -> Value {
        let float = self.types.float;
        let zero = self.module.f32(0);
        let most = self.module.f32(255.0_f32.to_bits());
        let raised = self.call(
            Operation::FMax,
            float,
            float,
            &[float, float],
            &[value, zero],
        );
        let held = self.call(
            Operation::FMin,
            float,
            float,
            &[float, float],
            &[raised, most],
        );
        let int = self.types.int;
        self.cast(Cast::FpToUi, held, int)
    }

    /// The `i32` `value` as a float, signed or not.
    fn int_to_float(&mut self, value: Value, signed: bool) -> Value {
        let float = self.types.float;
        self.cast(
            if signed { Cast::SiToFp } else { Cast::UiToFp },
            value,
            float,
        )
    }

    /// The float `value` as an integer, saturating as the console does: NaN
    /// gives zero, and values beyond the range its ends.
    fn float_to_int(&mut self, value: Value, signed: bool) -> Value {
        let int = self.types.int;
        let truncated = {
            let float = self.types.float;
            self.call(Operation::RoundZ, float, float, &[float], &[value])
        };
        let (low, high, low_result, high_result) = if signed {
            (
                self.module.f32((-2_147_483_648.0_f32).to_bits()),
                self.module.f32(2_147_483_648.0_f32.to_bits()),
                self.int(0x8000_0000),
                self.int(0x7FFF_FFFF),
            )
        } else {
            (
                self.module.f32(0),
                self.module.f32(4_294_967_296.0_f32.to_bits()),
                self.int(0),
                self.int(u32::MAX),
            )
        };
        let converted = self.cast(
            if signed { Cast::FpToSi } else { Cast::FpToUi },
            truncated,
            int,
        );
        let too_low = self.compare(Predicate::Ole, truncated, low);
        let too_high = self.compare(Predicate::Oge, truncated, high);
        let is_nan = self.compare(Predicate::Uno, value, value);
        let clamped_low = self.select(too_low, low_result, converted);
        let clamped = self.select(too_high, high_result, clamped_low);
        let zero = self.int(0);
        self.select(is_nan, zero, clamped)
    }

    /// The float in `i32` bits `value` as a 16-bit float, rounded toward
    /// zero, in the low bits.
    fn half_toward_zero(&mut self, value: Value) -> Value {
        let constant = |translator: &mut Self, value: u32| translator.int(value);
        let sign = {
            let sixteen = constant(self, 16);
            let shifted = self.binary(Binary::LShr, value, sixteen);
            let mask = constant(self, 0x8000);
            self.binary(Binary::And, shifted, mask)
        };
        let magnitude_mask = constant(self, 0x7FFF_FFFF);
        let magnitude = self.binary(Binary::And, value, magnitude_mask);
        let infinity = constant(self, 0x7F80_0000);
        let is_nan = self.compare(Predicate::UGt, magnitude, infinity);
        let is_infinite = self.compare(Predicate::Eq, magnitude, infinity);
        let overflow_limit = constant(self, 0x4780_0000);
        let overflows = self.compare(Predicate::UGe, magnitude, overflow_limit);
        let normal_limit = constant(self, 0x3880_0000);
        let normal = self.compare(Predicate::UGe, magnitude, normal_limit);
        let subnormal_limit = constant(self, 0x3300_0000);
        let subnormal = self.compare(Predicate::UGe, magnitude, subnormal_limit);
        let normal_bits = {
            let rebias = constant(self, 0x3800_0000);
            let rebased = self.binary(Binary::Sub, magnitude, rebias);
            let thirteen = constant(self, 13);
            self.binary(Binary::LShr, rebased, thirteen)
        };
        let subnormal_bits = {
            let mantissa_mask = constant(self, 0x7F_FFFF);
            let mantissa = self.binary(Binary::And, magnitude, mantissa_mask);
            let implicit = constant(self, 0x80_0000);
            let full = self.binary(Binary::Or, mantissa, implicit);
            let twenty_three = constant(self, 23);
            let exponent = self.binary(Binary::LShr, magnitude, twenty_three);
            let base = constant(self, 126);
            let shift = self.binary(Binary::Sub, base, exponent);
            let thirty_one = constant(self, 31);
            let shift = self.binary(Binary::And, shift, thirty_one);
            self.binary(Binary::LShr, full, shift)
        };
        let zero = constant(self, 0);
        let small = self.select(subnormal, subnormal_bits, zero);
        let finite = self.select(normal, normal_bits, small);
        let largest = constant(self, 0x7BFF);
        let finite = self.select(overflows, largest, finite);
        let infinite_bits = constant(self, 0x7C00);
        let finite = self.select(is_infinite, infinite_bits, finite);
        let nan_bits = constant(self, 0x7E00);
        let magnitude_bits = self.select(is_nan, nan_bits, finite);
        self.binary(Binary::Or, sign, magnitude_bits)
    }
}

#[cfg(test)]
mod tests {
    use crate::isa::Encoding;
    use crate::signature::Signatures;
    use crate::translate::run::{
        BASE, LITERAL, SDWA, addresses, compute, global, inline, opcode, results, run, sop1, sopp,
        store, stored, v, vop1, vop2, vopc,
    };
    use crate::translate::translate;

    /// The scalar register `vcc_lo`.
    const VCC: u32 = 106;

    /// The source field of the inline float 1.0.
    const ONE: u32 = 242;

    /// The source field of the inline float -1.0.
    const MINUS_ONE: u32 = 243;

    /// A VOP3 operation taking the absolute values and the negations of
    /// the sources whose bits `absolute` and `negate` set, its result
    /// scaled as `scale` says.
    fn vop3(
        name: &str,
        destination: u32,
        sources: [u32; 3],
        [absolute, negate, scale]: [u32; 3],
    ) -> [u32; 2] {
        [
            0x35 << 26 | opcode(Encoding::Vop3, name) << 16 | absolute << 8 | destination,
            negate << 29 | scale << 27 | sources[2] << 18 | sources[1] << 9 | sources[0],
        ]
    }

    /// Choices and moves negate and take absolute values as floats would,
    /// and a halved zero is positive.
    #[test]
    fn modifies_signs() {
        let mut words = addresses().to_vec();
        words.extend([
            vop1("v_cvt_f32_u32", 1, v(0)),
            vop2("v_and_b32", 2, inline(1), v(0)),
            vopc("v_cmp_ne_u32", inline(0), v(2)),
            vop2("v_mul_f32", 7, MINUS_ONE, v(1)),
        ]);
        words.extend(vop3("v_cndmask_b32", 5, [v(1), v(1), VCC], [0, 0b010, 0]));
        words.extend(vop3("v_cndmask_b32", 6, [v(7), v(1), VCC], [0b001, 0, 0]));
        words.extend(vop3("v_mov_b32", 8, [v(1), 0, 0], [0, 0b001, 0]));
        words.extend(vop3("v_mul_f32", 9, [v(7), ONE, 0], [0, 0, 3]));
        for (slot, register) in [5, 6, 8, 9].into_iter().enumerate() {
            words.extend(store(register, u32::try_from(slot).unwrap()));
        }
        words.push(sopp("s_endpgm", 0));
        let Some(memory) = results(&words, false, &[]) else {
            return;
        };
        let lanes = 0..32_u16;
        let chosen: Vec<u32> = lanes
            .clone()
            .map(|lane| {
                let value = f32::from(lane);
                let chosen = if lane % 2 == 1 { -value } else { value };
                chosen.to_bits()
            })
            .collect();
        let plain: Vec<u32> = lanes
            .clone()
            .map(|lane| f32::from(lane).to_bits())
            .collect();
        let negated: Vec<u32> = lanes
            .clone()
            .map(|lane| (-f32::from(lane)).to_bits())
            .collect();
        let halved: Vec<u32> = lanes
            .map(|lane| {
                if lane == 0 {
                    0
                } else {
                    (-f32::from(lane) * 0.5).to_bits()
                }
            })
            .collect();
        assert_eq!(stored(&memory, 0, 32), &chosen[..], "negated choice");
        assert_eq!(stored(&memory, 1, 32), &plain[..], "absolute choice");
        assert_eq!(stored(&memory, 2, 32), &negated[..], "negated move");
        assert_eq!(stored(&memory, 3, 32), &halved[..], "halved product");
    }

    /// Float modifiers on other integer operands are refused.
    #[test]
    fn refuses_modified_integers() {
        let mut words = vop3("v_add_nc_u32", 5, [v(1), v(2), 0], [0, 0b001, 0]).to_vec();
        words.push(sopp("s_endpgm", 0));
        let program = compute(&words, false, 32, 0);
        assert!(translate(&program, &Signatures::default()).is_err());
    }

    /// Floats round to the nearest whole number, even on ties, are held
    /// to a byte, and land in the byte the second source picks.
    #[test]
    fn packs_bytes() {
        let inputs: [f32; 12] = [
            -1.0,
            0.4,
            0.5,
            1.5,
            2.5,
            254.5,
            255.5,
            300.0,
            f32::NAN,
            -0.0,
            127.49,
            f32::INFINITY,
        ];
        let expected: [u32; 12] = [0, 0, 0, 2, 2, 254, 255, 255, 0, 0, 127, 255];
        let mut words = vec![vop2("v_lshlrev_b32", 6, inline(2), v(0))];
        words.extend(global("global_load_dword", 6, 0, 0, 1, 0, false));
        words.extend([
            vop2("v_and_b32", 2, inline(3), v(0)),
            vop1("v_mov_b32", 3, LITERAL),
            0xAABB_CCDD,
            sopp("s_waitcnt", 0),
        ]);
        words.extend(vop3("v_cvt_pk_u8_f32", 3, [v(1), v(2), v(3)], [0, 0, 0]));
        words.extend(global("global_store_dword", 6, 3, 0, 0, 128, false));
        words.push(sopp("s_endpgm", 0));
        let mut memory = vec![0_u32; 64];
        for (slot, value) in memory.iter_mut().zip(inputs.iter().cycle()) {
            *slot = value.to_bits();
        }
        let Some(memory) = run(&compute(&words, false, 32, 0), 1, &[BASE, 0], &memory) else {
            return;
        };
        for (lane, &byte_value) in (0_u32..32).zip(expected.iter().cycle()) {
            let shift = (lane & 3) * 8;
            let want = (0xAABB_CCDD & !(0xFF << shift)) | byte_value << shift;
            assert_eq!(memory[32 + lane as usize], want, "lane {lane}");
        }
    }

    /// The value lane `lane` starts with in `v1` in the comparison tests.
    fn first_short(lane: u32) -> u32 {
        lane.wrapping_mul(0x0001_0307) ^ 0xA5C3_0000
    }

    /// The value lane `lane` starts with in `v5` in the comparison tests.
    fn second_short(lane: u32) -> u32 {
        lane.wrapping_mul(0x0002_F1D3) ^ 0x8B7E_6C5D
    }

    /// The low 16 bits of `value`, sign extended.
    fn signed_short(value: u32) -> i32 {
        i32::from(i16::from_le_bytes([
            value.to_le_bytes()[0],
            value.to_le_bytes()[1],
        ]))
    }

    /// 16-bit integer comparisons read the low halves of their sources, or
    /// the words SDWA names, and compare them signed or not as their names
    /// say; literals and constants give their low halves.
    #[test]
    fn compares_short_integers() {
        let user = [(first_short(5) >> 16) | 0xDEAD_0000];
        let mut words = addresses().to_vec();
        words.extend([
            vop2("v_mul_u32_u24", 1, LITERAL, v(0)),
            0x0001_0307,
            vop2("v_xor_b32", 1, LITERAL, v(1)),
            0xA5C3_0000,
            vop2("v_mul_u32_u24", 5, LITERAL, v(0)),
            0x0002_F1D3,
            vop2("v_xor_b32", 5, LITERAL, v(5)),
            0x8B7E_6C5D,
            vop1("v_mov_b32", 13, inline(1)),
            vopc("v_cmp_lt_i16", v(1), 5),
            vop2("v_cndmask_b32", 10, inline(0), v(13)),
            vopc("v_cmp_lt_u16", v(1), 5),
            vop2("v_cndmask_b32", 11, inline(0), v(13)),
            vopc("v_cmp_eq_u16", SDWA, 2),
            1 << 31 | 6 << 24 | 5 << 16 | 1 << 15 | 20 << 8 | 1,
        ]);
        words.extend(vop3(
            "v_cndmask_b32",
            12,
            [inline(0), inline(1), 20],
            [0, 0, 0],
        ));
        words.extend(vop3("v_cmp_ge_i16", 22, [v(1), LITERAL, 0], [0, 0, 0]));
        words.push(0x0000_FFF0);
        words.extend(vop3(
            "v_cndmask_b32",
            14,
            [inline(0), inline(1), 22],
            [0, 0, 0],
        ));
        words.extend(vop3("v_cmp_gt_u16", 24, [inline(-1), v(5), 0], [0, 0, 0]));
        words.extend(vop3(
            "v_cndmask_b32",
            15,
            [inline(0), inline(1), 24],
            [0, 0, 0],
        ));
        words.extend([
            vopc("v_cmp_ne_u16", inline(0), 1),
            vop2("v_cndmask_b32", 16, inline(0), v(13)),
            vop1("v_mov_b32", 17, inline(0)),
            vopc("v_cmpx_ne_u16", inline(0), 5),
            vop1("v_mov_b32", 17, inline(1)),
            sop1("s_mov_b32", 126, inline(-1)),
            sop1("s_mov_b32", 127, inline(-1)),
        ]);
        for (slot, register) in (0..).zip([10, 11, 12, 14, 15, 16, 17]) {
            words.extend(store(register, slot));
        }
        words.push(sopp("s_endpgm", 0));
        let low = |value: u32| value & 0xFFFF;
        let expected: [&dyn Fn(u32) -> bool; 7] = [
            &|lane| signed_short(first_short(lane)) < signed_short(second_short(lane)),
            &|lane| low(first_short(lane)) < low(second_short(lane)),
            &|lane| first_short(lane) >> 16 == first_short(5) >> 16,
            &|lane| signed_short(first_short(lane)) >= -16,
            &|lane| low(second_short(lane)) < 0xFFFF,
            &|lane| low(first_short(lane)) != 0,
            &|lane| low(second_short(lane)) != 0,
        ];
        for wave64 in [false, true] {
            let lanes = if wave64 { 64 } else { 32 };
            let Some(memory) = results(&words, wave64, &user) else {
                return;
            };
            for (slot, test) in expected.iter().enumerate() {
                let want: Vec<u32> = (0..u32::try_from(lanes).unwrap())
                    .map(|lane| u32::from(test(lane)))
                    .collect();
                assert_eq!(
                    stored(&memory, slot, lanes),
                    &want[..],
                    "slot {slot}, wave of {lanes}"
                );
            }
        }
    }
}
