//! Sub-dword addressing: the SDWA form of vector instructions reads a byte
//! or a 16-bit word of each source, and writes its result into a byte or a
//! word of its destination, clearing, sign extending or keeping the rest.

use super::vector::{Destination, Form, TIED, is_float, takes_extra_dword};
use super::{Refusal, Translator, VCC_LO};
use crate::dxil::{Binary, Value};
use crate::isa::{Encoding, Instruction, Op, Ty, bits, byte};

/// A part of a register's 32 bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Part {
    /// Byte 0 to 3, from the lowest.
    Byte(u32),
    /// Word 0 or 1, from the lowest.
    Word(u32),
    /// All of it.
    Dword,
}

impl Part {
    /// The part a select field's `value` names, `None` for the reserved one.
    const fn decode(value: u32) -> Option<Self> {
        match value {
            0..=3 => Some(Self::Byte(value)),
            4 | 5 => Some(Self::Word(value - 4)),
            6 => Some(Self::Dword),
            _ => None,
        }
    }

    /// Its lowest bit and width in bits, `None` for the whole dword.
    const fn field(self) -> Option<(u32, u32)> {
        match self {
            Self::Byte(index) => Some((8 * index, 8)),
            Self::Word(index) => Some((16 * index, 16)),
            Self::Dword => None,
        }
    }
}

/// What a result written to a part of its register makes of the rest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Unused {
    /// Clears it.
    Pad,
    /// Fills the bits above the part with its top bit and clears those
    /// below.
    Extend,
    /// Keeps the register's old bits.
    Preserve,
}

/// Where an SDWA form's result goes in its vector register.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Placement {
    /// The part written.
    part: Part,
    /// What becomes of the rest.
    unused: Unused,
}

/// Why an SDWA form is refused whose fields name reserved values.
const RESERVED: Refusal = Refusal::Feature("reserved SDWA fields");

/// Whether `ty` is a 16-bit operand, carried in a register's low bits.
const fn is_short(ty: Ty) -> bool {
    matches!(ty, Ty::F16 | Ty::U16)
}

impl Form {
    /// Takes the SDWA dword after `instruction`, for `op` reading `uses`.
    ///
    /// # Errors
    ///
    /// Refuses opcodes that cannot take the dword, reserved fields, and the
    /// combinations AMD's documents leave open: constants as sources, bytes
    /// of 16-bit operands, sign extension of floats, float modifiers on
    /// integers, and `v_cmpx` with a scalar destination.
    pub(super) fn take_parts(
        &mut self,
        instruction: &Instruction,
        op: &Op,
        uses: &[Ty],
    ) -> Result<(), Refusal> {
        if !takes_extra_dword(op) || TIED.contains(&op.name) || op.name.starts_with("v_fmac") {
            return Err(Refusal::Feature("SDWA on opcodes that cannot take it"));
        }
        let [word, extra, ..] = instruction.words;
        let codes = [bits(extra, 0, 8), bits(word, 9, 8)];
        for ((at, source), (&code, &ty)) in (0..)
            .step_by(8)
            .zip(self.sources.iter_mut())
            .zip(codes.iter().zip(uses))
        {
            let scalar = bits(extra, 23 + at, 1) != 0;
            if scalar && code >= 128 {
                return Err(Refusal::Feature("constants as SDWA sources"));
            }
            let code = u16::try_from(code).unwrap_or(0);
            source.field = if scalar { code } else { 256 + code };
            source.part = Part::decode(bits(extra, 16 + at, 3)).ok_or(RESERVED)?;
            source.extend = bits(extra, 19 + at, 1) != 0;
            source.negate = bits(extra, 20 + at, 1) != 0;
            source.absolute = bits(extra, 21 + at, 1) != 0;
            if is_short(ty) && matches!(source.part, Part::Byte(_)) {
                return Err(Refusal::Feature("bytes of 16-bit SDWA operands"));
            }
            if is_float(ty) && source.extend {
                return Err(Refusal::Feature("sign extended SDWA floats"));
            }
            if !is_float(ty) && (source.negate || source.absolute) {
                return Err(Refusal::Feature("SDWA float modifiers on integers"));
            }
        }
        if instruction.encoding == Encoding::Vopc {
            let scalar_destination = bits(extra, 15, 1) != 0;
            if self.destination == Destination::Exec {
                if scalar_destination {
                    return Err(Refusal::Feature("SDWA v_cmpx with a scalar destination"));
                }
            } else {
                self.destination = Destination::Scalar(if scalar_destination {
                    byte(extra, 8, 7)
                } else {
                    VCC_LO
                });
            }
            return Ok(());
        }
        let part = Part::decode(bits(extra, 8, 3)).ok_or(RESERVED)?;
        let unused = match bits(extra, 11, 2) {
            0 => Unused::Pad,
            1 => Unused::Extend,
            2 => Unused::Preserve,
            _ => return Err(RESERVED),
        };
        self.clamp = bits(extra, 13, 1) != 0;
        self.output_scale = bits(extra, 14, 2);
        let short = op.defs.first().is_some_and(|&ty| is_short(ty));
        self.placement = match (part, short) {
            (Part::Dword, false) => None,
            (Part::Dword, true) => Some(Placement {
                part: Part::Word(0),
                unused: Unused::Pad,
            }),
            _ => Some(Placement { part, unused }),
        };
        Ok(())
    }
}

impl Translator<'_> {
    /// Part `part` of `value`, an operand of type `ty`, in the low bits,
    /// zero extended or, when `extend`, sign extended.
    pub(super) fn select_part(&mut self, value: Value, part: Part, extend: bool, ty: Ty) -> Value {
        let Some((low, width)) = part.field() else {
            return value;
        };
        if is_short(ty) {
            let shift = self.int(low);
            let shifted = self.binary(Binary::LShr, value, shift);
            let mask = self.int(0xFFFF);
            return self.binary(Binary::And, shifted, mask);
        }
        let up = self.int(32 - low - width);
        let raised = self.binary(Binary::Shl, value, up);
        let down = self.int(32 - width);
        let shift = if extend { Binary::AShr } else { Binary::LShr };
        self.binary(shift, raised, down)
    }

    /// `result` placed in vector register `register` of `half` as
    /// `placement` says.
    pub(super) fn place(
        &mut self,
        result: Value,
        placement: Placement,
        register: u8,
        half: u8,
    ) -> Value {
        let Some((low, width)) = placement.part.field() else {
            return result;
        };
        let up = self.int(32 - width);
        let raised = self.binary(Binary::Shl, result, up);
        let down = self.int(32 - width - low);
        match placement.unused {
            Unused::Pad => self.binary(Binary::LShr, raised, down),
            Unused::Extend => self.binary(Binary::AShr, raised, down),
            Unused::Preserve => {
                let field = self.binary(Binary::LShr, raised, down);
                let old = self.vgpr(register, half);
                let keep = self.int(!(((1 << width) - 1) << low));
                let kept = self.binary(Binary::And, old, keep);
                self.binary(Binary::Or, kept, field)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::isa::listing;
    use crate::signature::Signatures;
    use crate::translate::run::{
        LITERAL, SDWA, addresses, compute, inline, results, sdwa, sop1, sopp, store, stored, v,
        vop1, vop2, vop3, vopc,
    };
    use crate::translate::{Refusal, translate};

    /// The register field of `EXEC`'s low half.
    const EXEC_LO: u32 = 126;

    /// The register field of `EXEC`'s high half.
    const EXEC_HI: u32 = 127;

    /// The select field value of a whole dword.
    const DWORD: u32 = 6;

    /// The user registers from `s2` the tests run with.
    const USER: [u32; 3] = [0x1234_5678, 0x80, 0x37];

    /// The value lane `lane` starts with in `v1`.
    fn first(lane: u32) -> u32 {
        lane.wrapping_mul(0x0001_0307) ^ 0xA5C3_0000
    }

    /// The value lane `lane` starts with in `v5`.
    fn second(lane: u32) -> u32 {
        lane.wrapping_mul(0x0002_F1D3) ^ 0x8B7E_6C5D
    }

    /// The code every test starts with: the addresses of a lane's results,
    /// and its starting values in `v1` and `v5`.
    fn prologue() -> Vec<u32> {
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
        ]);
        words
    }

    /// The SDWA dword of a comparison of vector register `source` with the
    /// scalar register in its `vsrc1` field, by the parts `parts`, writing
    /// scalar register `target` or else `VCC`.
    fn compare_parts(source: u32, parts: [u32; 2], target: Option<u32>) -> u32 {
        let destination = target.map_or(0, |register| register << 8 | 1 << 15);
        1 << 31 | parts[1] << 24 | parts[0] << 16 | destination | source
    }

    /// The lowest bit and width of part `select`, `None` for a dword.
    const fn field(select: u32) -> Option<(u32, u32)> {
        match select {
            0..=3 => Some((8 * select, 8)),
            4 | 5 => Some((16 * (select - 4), 16)),
            _ => None,
        }
    }

    /// Part `select` of `value`, moved down, sign extended when `extend`.
    fn part(value: u32, select: u32, extend: bool) -> u32 {
        let Some((low, width)) = field(select) else {
            return value;
        };
        let mask = (1 << width) - 1;
        let bits = (value >> low) & mask;
        if extend && bits >> (width - 1) != 0 {
            bits | !mask
        } else {
            bits
        }
    }

    /// `result` written to part `select` of a register holding `old`, the
    /// rest cleared, sign extended or kept as `unused` says.
    fn placed(result: u32, select: u32, unused: u32, old: u32) -> u32 {
        let Some((low, width)) = field(select) else {
            return result;
        };
        let mask = (1 << width) - 1;
        let bits = (result & mask) << low;
        let negative = result >> (width - 1) & 1 != 0;
        match unused {
            1 if negative => bits | u32::MAX.checked_shl(low + width).unwrap_or(0),
            0 | 1 => bits,
            _ => (old & !(mask << low)) | bits,
        }
    }

    /// Runs `words`, ended, in waves of 32 and 64 and checks each result
    /// slot against `expected` for each lane.
    fn check(mut words: Vec<u32>, expected: &[&dyn Fn(u32) -> u32]) {
        words.push(sopp("s_endpgm", 0));
        for wave64 in [false, true] {
            let lanes = if wave64 { 64 } else { 32 };
            let Some(memory) = results(&words, wave64, &USER) else {
                return;
            };
            for (slot, value) in expected.iter().enumerate() {
                let want: Vec<u32> = (0..u32::try_from(lanes).unwrap()).map(value).collect();
                assert_eq!(
                    stored(&memory, slot, lanes),
                    &want[..],
                    "slot {slot}, wave of {lanes}"
                );
            }
        }
    }

    /// SDWA sources read bytes and words of vector and scalar registers,
    /// zero or sign extended, into integer, float and 16-bit operations.
    #[test]
    fn selects_parts_of_sources() {
        let mut words = prologue();
        words.extend([
            vop1("v_cvt_f32_u32", 10, SDWA),
            sdwa(1, [5, DWORD], DWORD, 0),
            vop2("v_and_b32", 11, SDWA, v(5)),
            sdwa(1, [4, 2], DWORD, 0),
            vop2("v_add_nc_u32", 12, SDWA, v(1)),
            sdwa(2, [DWORD, 5], DWORD, 0) | 1 << 23,
            vop2("v_mul_i32_i24", 13, SDWA, v(5)),
            sdwa(1, [1, 4], DWORD, 0) | 1 << 19 | 1 << 27,
            vop2("v_subrev_nc_u32", 14, SDWA, v(5)),
            sdwa(1, [3, DWORD], DWORD, 0) | 1 << 19,
            vop1("v_cvt_f32_ubyte0", 15, SDWA),
            sdwa(1, [3, DWORD], DWORD, 0),
            vop2("v_add_nc_u32", 28, LITERAL, v(0)),
            0x3C00,
            vop2("v_lshlrev_b32", 28, inline(16), v(28)),
            vop2("v_or_b32", 28, LITERAL, v(28)),
            0xDEAD,
            vop1("v_cvt_f32_f16", 16, SDWA),
            sdwa(28, [5, DWORD], DWORD, 0),
            vop2("v_xor_b32", 17, SDWA, v(5)),
            sdwa(1, [5, DWORD], DWORD, 0),
        ]);
        for (slot, register) in (0..).zip(10..18) {
            words.extend(store(register, slot));
        }
        let half_one = 0x3F80_0000_u32;
        check(
            words,
            &[
                &|lane| f32::from(u16::try_from(first(lane) >> 16).unwrap()).to_bits(),
                &|lane| part(first(lane), 4, false) & part(second(lane), 2, false),
                &|lane| USER[0].wrapping_add(first(lane) >> 16),
                &|lane| {
                    part(first(lane), 1, true)
                        .cast_signed()
                        .wrapping_mul(part(second(lane), 4, true).cast_signed())
                        .cast_unsigned()
                },
                &|lane| second(lane).wrapping_sub(part(first(lane), 3, true)),
                &|lane| f32::from(u8::try_from(first(lane) >> 24).unwrap()).to_bits(),
                &|lane| half_one + (lane << 13),
                &|lane| (first(lane) >> 16) ^ second(lane),
            ],
        );
    }

    /// SDWA results land in the destination part they name, the rest
    /// cleared, sign extended or kept, after output scaling and clamping.
    #[test]
    fn places_results_in_parts() {
        let mut words = prologue();
        for (register, part, unused, read) in [(16, 5, 2, 4), (17, 2, 0, 0), (18, 1, 1, 3)] {
            words.extend([
                vop1("v_mov_b32", register, v(5)),
                vop1("v_mov_b32", register, SDWA),
                sdwa(1, [read, DWORD], part, unused),
            ]);
        }
        words.extend([
            vop2("v_mul_u32_u24", 20, LITERAL, v(0)),
            1000,
            vop2("v_add_nc_u32", 20, inline(7), v(20)),
            vop1("v_cvt_f32_u32", 20, v(20)),
            vop1("v_cvt_u32_f32", 19, SDWA),
            sdwa(20, [DWORD, DWORD], 5, 0),
            vop1("v_mov_b32", 21, v(5)),
            vop1("v_cvt_u32_f32", 21, SDWA),
            sdwa(20, [DWORD, DWORD], 3, 2),
            vop1("v_cvt_f32_u32", 22, SDWA),
            sdwa(1, [4, DWORD], DWORD, 0) | 3 << 14,
            vop1("v_cvt_f32_u32", 23, SDWA),
            sdwa(1, [0, DWORD], DWORD, 0) | 2 << 14,
            vop2("v_subrev_nc_u32", 24, inline(8), v(0)),
            vop1("v_cvt_f32_i32", 24, v(24)),
            vop2("v_mul_f32", 24, LITERAL, v(24)),
            0.125_f32.to_bits(),
            vop2("v_add_f32", 25, SDWA, v(24)),
            sdwa(24, [DWORD, DWORD], DWORD, 0) | 1 << 13,
            vop1("v_cvt_f32_u32", 26, v(0)),
            vop2("v_add_f32", 27, SDWA, v(26)),
            sdwa(24, [DWORD, DWORD], DWORD, 0) | 1 << 20 | 1 << 21 | 1 << 29,
        ]);
        for (slot, register) in (0..).zip([16, 17, 18, 19, 21, 22, 23, 25, 27]) {
            words.extend(store(register, slot));
        }
        let quarter = |lane: u32| {
            let lane = f32::from(u16::try_from(lane).unwrap());
            (lane - 8.0) * 0.125
        };
        let converted = |lane: u32| lane * 1000 + 7;
        check(
            words,
            &[
                &|lane| placed(part(first(lane), 4, false), 5, 2, second(lane)),
                &|lane| placed(part(first(lane), 0, false), 2, 0, second(lane)),
                &|lane| placed(part(first(lane), 3, false), 1, 1, second(lane)),
                &|lane| placed(converted(lane), 5, 0, second(lane)),
                &|lane| placed(converted(lane), 3, 2, second(lane)),
                &|lane| (f32::from(u16::try_from(first(lane) & 0xFFFF).unwrap()) * 0.5).to_bits(),
                &|lane| (f32::from(u8::try_from(first(lane) & 0xFF).unwrap()) * 4.0).to_bits(),
                &|lane| (quarter(lane) * 2.0).clamp(0.0, 1.0).to_bits(),
                &|lane| (f32::from(u16::try_from(lane).unwrap()) - quarter(lane).abs()).to_bits(),
            ],
        );
    }

    /// SDWA comparisons read parts of their sources, write a scalar pair,
    /// `VCC` or the execution mask, and in a wave of 64 read a scalar source
    /// they also write as it was.
    #[test]
    fn compares_parts() {
        let mut words = prologue();
        words.extend([
            vopc("v_cmp_gt_u32", SDWA, 3),
            compare_parts(1, [0, DWORD], Some(20)),
        ]);
        words.extend(vop3("v_cndmask_b32", 10, [inline(0), inline(1), 20], 0));
        words.extend([
            vop2("v_and_b32", 30, inline(31), v(0)),
            vop2("v_add_nc_u32", 30, inline(48), v(30)),
            vopc("v_cmp_eq_u32", SDWA, 4),
            compare_parts(30, [0, DWORD], Some(4)),
        ]);
        words.extend(vop3("v_cndmask_b32", 11, [inline(0), inline(1), 4], 0));
        words.extend([
            vop1("v_mov_b32", 12, inline(0)),
            vopc("v_cmpx_gt_u32", SDWA, 3),
            compare_parts(1, [1, DWORD], None),
            vop1("v_mov_b32", 12, inline(1)),
            sop1("s_mov_b32", EXEC_LO, inline(-1)),
            sop1("s_mov_b32", EXEC_HI, inline(-1)),
            vop1("v_mov_b32", 13, inline(1)),
            vopc("v_cmp_lt_u32", SDWA, 3),
            compare_parts(5, [5, DWORD], None),
            vop2("v_cndmask_b32", 14, inline(0), v(13)),
        ]);
        for (slot, register) in (0..).zip([10, 11, 12, 14]) {
            words.extend(store(register, slot));
        }
        check(
            words,
            &[
                &|lane| u32::from(first(lane) & 0xFF > USER[1]),
                &|lane| u32::from(lane & 31 == 7),
                &|lane| u32::from((first(lane) >> 8) & 0xFF > USER[1]),
                &|lane| u32::from(second(lane) >> 16 < USER[1]),
            ],
        );
    }

    /// SDWA forms AMD's documents leave open, or with reserved fields, are
    /// refused.
    #[test]
    fn refuses_unclear_parts() {
        let cases = [
            (
                [
                    vopc("v_cmpx_gt_u32", SDWA, 3),
                    compare_parts(1, [0, DWORD], Some(4)),
                ],
                "SDWA v_cmpx with a scalar destination",
            ),
            (
                [
                    vop2("v_add_nc_u32", 2, SDWA, v(1)),
                    sdwa(inline(1), [DWORD, DWORD], DWORD, 0) | 1 << 23,
                ],
                "constants as SDWA sources",
            ),
            (
                [
                    vop1("v_cvt_f32_f16", 2, SDWA),
                    sdwa(1, [1, DWORD], DWORD, 0),
                ],
                "bytes of 16-bit SDWA operands",
            ),
            (
                [
                    vop2("v_add_f32", 2, SDWA, v(1)),
                    sdwa(1, [4, DWORD], DWORD, 0) | 1 << 19,
                ],
                "sign extended SDWA floats",
            ),
            (
                [
                    vop2("v_add_nc_u32", 2, SDWA, v(1)),
                    sdwa(1, [DWORD, DWORD], DWORD, 0) | 1 << 20,
                ],
                "SDWA float modifiers on integers",
            ),
            (
                [
                    vop2("v_or_b32", 2, SDWA, v(1)),
                    sdwa(1, [7, DWORD], DWORD, 0),
                ],
                "reserved SDWA fields",
            ),
            (
                [
                    vop2("v_fmac_f32", 2, SDWA, v(1)),
                    sdwa(1, [DWORD, DWORD], DWORD, 0),
                ],
                "SDWA on opcodes that cannot take it",
            ),
        ];
        for (words, why) in cases {
            let words = [words[0], words[1], sopp("s_endpgm", 0)];
            let program = compute(&words, true, 64, 0);
            assert_eq!(
                translate(&program, &Signatures::default()).err(),
                Some(Refusal::Feature(why)),
                "{why}"
            );
        }
    }

    /// The SDWA forms the tests assemble list as they mean.
    #[test]
    fn lists_sdwa_forms() {
        let words = [
            vop1("v_cvt_f32_u32", 10, SDWA),
            sdwa(1, [5, DWORD], DWORD, 0),
            vop2("v_add_nc_u32", 12, SDWA, v(1)),
            sdwa(2, [DWORD, 5], DWORD, 0) | 1 << 23,
            vop2("v_mul_i32_i24", 13, SDWA, v(5)),
            sdwa(1, [1, 4], DWORD, 0) | 1 << 19 | 1 << 27,
            vop1("v_mov_b32", 18, SDWA),
            sdwa(1, [3, DWORD], 1, 1),
            vop1("v_cvt_f32_u32", 22, SDWA),
            sdwa(1, [4, DWORD], DWORD, 0) | 3 << 14,
            vopc("v_cmp_gt_u32", SDWA, 3),
            compare_parts(1, [0, DWORD], Some(20)),
            vopc("v_cmpx_gt_u32", SDWA, 3),
            compare_parts(1, [1, DWORD], None),
            vop2("v_add_f32", 27, SDWA, v(26)),
            sdwa(24, [DWORD, DWORD], DWORD, 0) | 1 << 20 | 1 << 21 | 1 << 29,
            sopp("s_endpgm", 0),
        ];
        let code: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
        let text = listing(&code, true).unwrap();
        for line in [
            "v_cvt_f32_u32 v10, v1 dst_sel:DWORD dst_unused:UNUSED_PAD src0_sel:WORD_1",
            "v_add_nc_u32 v12, s2, v1 dst_sel:DWORD dst_unused:UNUSED_PAD src0_sel:DWORD src1_sel:WORD_1",
            "v_mul_i32_i24 v13, sext(v1), sext(v5) dst_sel:DWORD dst_unused:UNUSED_PAD src0_sel:BYTE_1 src1_sel:WORD_0",
            "v_mov_b32 v18, v1 dst_sel:BYTE_1 dst_unused:UNUSED_SEXT src0_sel:BYTE_3",
            "v_cvt_f32_u32 v22, v1 dst_sel:DWORD dst_unused:UNUSED_PAD div:2 src0_sel:WORD_0",
            "v_cmp_gt_u32 s[20:21], v1, s3 src0_sel:BYTE_0 src1_sel:DWORD",
            "v_cmpx_gt_u32 v1, s3 src0_sel:BYTE_1 src1_sel:DWORD",
            "v_add_f32 v27, -|v24|, |v26| dst_sel:DWORD dst_unused:UNUSED_PAD src0_sel:DWORD src1_sel:DWORD",
        ] {
            assert!(text.contains(line), "{line} not in\n{text}");
        }
    }
}
