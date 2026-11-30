//! Instructions as text, in the style of AMD's assembler, for reading
//! programs while working on their translation.

use std::fmt::{self, Write as _};

use super::{Encoding, Instruction, IsaError, Op, Operand, Ty, bits, byte, decode, half};

/// Opcodes whose last source is their destination's old value, which the
/// encoding does not carry.
pub(crate) const TIED: [&str; 10] = [
    "v_mac_f32",
    "v_mac_legacy_f32",
    "v_fmac_f32",
    "v_fmac_legacy_f32",
    "v_mac_f16",
    "v_fmac_f16",
    "v_pk_fmac_f16",
    "v_writelane_b32",
    "v_dot2c_f32_f16",
    "v_dot4c_i32_i8",
];

/// Vector opcodes whose destination is a scalar register.
pub(super) const SCALAR_RESULT: [&str; 2] = ["v_readlane_b32", "v_readfirstlane_b32"];

/// The scalar register field value that names no register.
pub(super) const NULL: u8 = 125;

/// The other scalar base field value that means none: `exec_hi`.
pub(super) const EXEC_HI: u8 = 127;

/// Image dimensions, by the `dim` field.
const DIMENSIONS: [&str; 8] = [
    "1D",
    "2D",
    "3D",
    "CUBE",
    "1D_ARRAY",
    "2D_ARRAY",
    "2D_MSAA",
    "2D_MSAA_ARRAY",
];

/// A line being written: the name, operands between commas, then modifiers.
#[derive(Debug)]
struct Line {
    /// The text so far.
    text: String,
    /// How many operands it has.
    operands: usize,
}

impl Line {
    /// Appends an operand.
    fn operand(&mut self, operand: impl fmt::Display) {
        let separator = if self.operands == 0 { " " } else { ", " };
        let _ = write!(self.text, "{separator}{operand}");
        self.operands += 1;
    }

    /// Appends a modifier.
    fn modifier(&mut self, modifier: impl fmt::Display) {
        let _ = write!(self.text, " {modifier}");
    }

    /// Appends `name` when `set`.
    fn flag(&mut self, set: bool, name: &str) {
        if set {
            self.modifier(name);
        }
    }
}

/// The types of `list` that have fields of their own.
pub(super) fn encoded(list: &'static [Ty]) -> impl Iterator<Item = Ty> {
    list.iter().copied().filter(|ty| ty.encoded())
}

/// `text` with the negation and absolute value modifiers.
fn modified(text: impl fmt::Display, negate: bool, absolute: bool) -> String {
    let sign = if negate { "-" } else { "" };
    if absolute {
        format!("{sign}|{text}|")
    } else {
        format!("{sign}{text}")
    }
}

/// A signed value in hexadecimal, sign first.
fn signed(value: i64) -> String {
    if value < 0 {
        format!("-{:#x}", value.unsigned_abs())
    } else {
        format!("{value:#x}")
    }
}

/// The lowest `count` bits of `value` as a list such as `[1,0,1]`.
fn bit_list(value: u32, count: u32) -> String {
    let items: Vec<String> = (0..count)
        .map(|index| bits(value, index, 1).to_string())
        .collect();
    format!("[{}]", items.join(","))
}

/// The dwords one element of a memory opcode's data takes.
pub(super) fn element_dwords(name: &str) -> u8 {
    if name.contains("b128") || name.contains("dwordx4") {
        4
    } else if name.contains("b96") || name.contains("dwordx3") {
        3
    } else if ["b64", "u64", "i64", "f64", "dwordx2"]
        .iter()
        .any(|width| name.contains(width))
        || name.ends_with("_x2")
    {
        2
    } else {
        1
    }
}

/// The dwords of data a buffer, flat or global opcode moves.
pub(super) fn data_dwords(name: &str) -> u8 {
    let components: u8 = if name.ends_with("xyzw") {
        4
    } else if name.ends_with("xyz") {
        3
    } else if name.ends_with("xy") {
        2
    } else if name.contains("format") {
        1
    } else {
        return element_dwords(name) * if name.contains("cmpswap") { 2 } else { 1 };
    };
    if name.contains("d16") {
        components.div_ceil(2)
    } else {
        components
    }
}

/// The dwords a scalar memory load returns.
fn scalar_dwords(name: &str) -> u8 {
    [
        ("dwordx16", 16),
        ("dwordx8", 8),
        ("dwordx4", 4),
        ("dwordx2", 2),
    ]
    .iter()
    .find(|(suffix, _)| name.contains(suffix))
    .map_or(1, |&(_, dwords)| dwords)
}

/// The address dwords of an image opcode that takes 32-bit addresses in
/// one block, or `None` when the opcode's form is not worked out here.
pub(super) fn image_addresses(name: &str, dimension: u32) -> Option<u8> {
    const COORDINATES: [u8; 8] = [1, 2, 3, 3, 2, 3, 3, 4];
    const GRADIENTS: [u8; 8] = [2, 4, 6, 4, 2, 4, 4, 4];
    let coordinates = *COORDINATES.get(dimension as usize)?;
    if name.starts_with("image_get_resinfo") {
        return Some(1);
    }
    if name.contains("bvh") {
        return None;
    }
    let sampled = ["image_sample", "image_gather4", "image_get_lod"]
        .iter()
        .find_map(|prefix| name.strip_prefix(prefix));
    let Some(suffix) = sampled else {
        return Some(coordinates + u8::from(name.contains("_mip")));
    };
    let parts: Vec<&str> = suffix.split('_').filter(|part| !part.is_empty()).collect();
    let mut count = coordinates;
    for part in parts {
        count += match part {
            "o" | "b" | "c" | "l" | "cl" => 1,
            "d" | "cd" => *GRADIENTS.get(dimension as usize)?,
            "lz" => 0,
            _ => return None,
        };
    }
    Some(count)
}

/// The operands of a data share opcode.
pub(super) struct Shared {
    /// The dwords of an element.
    pub(super) element: u8,
    /// Whether it moves two elements, at two offsets.
    pub(super) paired: bool,
    /// Whether it returns data.
    pub(super) returns: bool,
    /// Whether it takes no address.
    pub(super) alone: bool,
    /// How many data operands it reads.
    pub(super) data: u8,
}

/// The operands of data share opcode `name`.
pub(super) fn shared(name: &str) -> Shared {
    let paired = ["read2", "write2", "wrxchg2"]
        .iter()
        .any(|form| name.contains(form));
    let reads = name.starts_with("ds_read");
    let data = if reads
        || matches!(
            name,
            "ds_swizzle_b32" | "ds_append" | "ds_consume" | "ds_nop"
        ) {
        0
    } else if paired
        || ["cmpst", "mskor", "cmpswap"]
            .iter()
            .any(|form| name.contains(form))
    {
        2
    } else {
        1
    };
    Shared {
        element: element_dwords(name),
        paired,
        returns: reads
            || name.contains("_rtn_")
            || matches!(
                name,
                "ds_swizzle_b32"
                    | "ds_permute_b32"
                    | "ds_bpermute_b32"
                    | "ds_append"
                    | "ds_consume"
                    | "ds_ordered_count"
            ),
        alone: matches!(name, "ds_append" | "ds_consume" | "ds_nop")
            || name.starts_with("ds_gws")
            || name.contains("addtid"),
        data,
    }
}

/// The text of a DPP16 control dword.
fn dpp16(extra: u32) -> String {
    let control = bits(extra, 8, 9);
    let mut text = match control {
        0x000..=0x0FF => format!(
            "quad_perm:[{},{},{},{}]",
            bits(control, 0, 2),
            bits(control, 2, 2),
            bits(control, 4, 2),
            bits(control, 6, 2)
        ),
        0x101..=0x10F => format!("row_shl:{}", control & 0xF),
        0x111..=0x11F => format!("row_shr:{}", control & 0xF),
        0x121..=0x12F => format!("row_ror:{}", control & 0xF),
        0x140 => String::from("row_mirror"),
        0x141 => String::from("row_half_mirror"),
        0x150..=0x15F => format!("row_share:{}", control & 0xF),
        0x160..=0x16F => format!("row_xmask:{}", control & 0xF),
        _ => format!("dpp_ctrl:{control:#x}"),
    };
    let _ = write!(
        text,
        " row_mask:{:#x} bank_mask:{:#x}",
        bits(extra, 28, 4),
        bits(extra, 24, 4)
    );
    if bits(extra, 19, 1) != 0 {
        text.push_str(" bound_ctrl:1");
    }
    if bits(extra, 18, 1) != 0 {
        text.push_str(" fi:1");
    }
    text
}

/// The names of the SDWA parts of a register, by select field value.
const PARTS: [&str; 8] = [
    "BYTE_0", "BYTE_1", "BYTE_2", "BYTE_3", "WORD_0", "WORD_1", "DWORD", "reserved",
];

/// What an SDWA result does with the rest of its register, by field value.
const UNUSED: [&str; 4] = ["UNUSED_PAD", "UNUSED_SEXT", "UNUSED_PRESERVE", "reserved"];

/// The name of the SDWA part in the three bits at `low` of `extra`.
fn part_name(extra: u32, low: u32) -> &'static str {
    PARTS
        .get(bits(extra, low, 3) as usize)
        .copied()
        .unwrap_or("reserved")
}

/// The source an SDWA dword names by the 8-bit `code`: a scalar operand
/// when `scalar`, else a vector register, as text spanning `dwords`, sign
/// extended when `extend`.
fn sdwa_source(code: u8, scalar: bool, extend: bool, dwords: u8) -> String {
    let operand = if scalar {
        Operand::source(u16::from(code), 0)
    } else {
        Operand::Vgpr(code)
    };
    let text = operand.sized(dwords).to_string();
    if extend {
        format!("sext({text})")
    } else {
        text
    }
}

/// The controls of the SDWA dword `extra` after an instruction of
/// `encoding`.
fn sdwa_controls(extra: u32, encoding: Encoding) -> String {
    let mut text = String::new();
    if encoding != Encoding::Vopc {
        let _ = write!(
            text,
            "dst_sel:{} dst_unused:{}",
            part_name(extra, 8),
            UNUSED
                .get(bits(extra, 11, 2) as usize)
                .copied()
                .unwrap_or("reserved")
        );
        if bits(extra, 13, 1) != 0 {
            text.push_str(" clamp");
        }
        match bits(extra, 14, 2) {
            1 => text.push_str(" mul:2"),
            2 => text.push_str(" mul:4"),
            3 => text.push_str(" div:2"),
            _ => {}
        }
        text.push(' ');
    }
    let _ = write!(text, "src0_sel:{}", part_name(extra, 16));
    if encoding != Encoding::Vop1 {
        let _ = write!(text, " src1_sel:{}", part_name(extra, 24));
    }
    text
}

/// The first source of a short vector instruction, with DPP and SDWA
/// resolved, and what its extra dword says of the rest.
#[derive(Debug)]
struct First {
    /// The source as text.
    text: String,
    /// The second source's negation and absolute value.
    second: (bool, bool),
    /// The second source as an SDWA dword gives it, when one does.
    second_text: Option<String>,
    /// The scalar destination an SDWA comparison names, when it names one.
    target: Option<u8>,
    /// The DPP or SDWA controls.
    controls: Option<String>,
}

/// The first source of `instruction`, a short vector instruction, spanning
/// `dwords` registers, its second source spanning `second_dwords`.
fn first_source(instruction: &Instruction, dwords: u8, second_dwords: u8) -> First {
    let field = half(instruction.words[0], 0, 9);
    let extra = instruction.words[1];
    let register = Operand::Vgpr(byte(extra, 0, 8)).sized(dwords);
    let plain = First {
        text: String::new(),
        second: (false, false),
        second_text: None,
        target: None,
        controls: None,
    };
    match field {
        250 => First {
            text: modified(register, bits(extra, 20, 1) != 0, bits(extra, 21, 1) != 0),
            second: (bits(extra, 22, 1) != 0, bits(extra, 23, 1) != 0),
            controls: Some(dpp16(extra)),
            ..plain
        },
        233 | 234 => {
            let lanes: Vec<String> = (0..8)
                .map(|lane| bits(extra, 8 + 3 * lane, 3).to_string())
                .collect();
            let fetch = if field == 234 { " fi:1" } else { "" };
            First {
                text: register.to_string(),
                controls: Some(format!("dpp8:[{}]{fetch}", lanes.join(","))),
                ..plain
            }
        }
        249 => {
            let source = sdwa_source(
                byte(extra, 0, 8),
                bits(extra, 23, 1) != 0,
                bits(extra, 19, 1) != 0,
                dwords,
            );
            let second = sdwa_source(
                byte(instruction.words[0], 9, 8),
                bits(extra, 31, 1) != 0,
                bits(extra, 27, 1) != 0,
                second_dwords,
            );
            let comparison = instruction.encoding == Encoding::Vopc;
            First {
                text: modified(source, bits(extra, 20, 1) != 0, bits(extra, 21, 1) != 0),
                second: (bits(extra, 28, 1) != 0, bits(extra, 29, 1) != 0),
                second_text: Some(second),
                target: (comparison && bits(extra, 15, 1) != 0).then(|| byte(extra, 8, 7)),
                controls: Some(sdwa_controls(extra, instruction.encoding)),
            }
        }
        _ => First {
            text: Operand::source(field, instruction.literal())
                .sized(dwords)
                .to_string(),
            ..plain
        },
    }
}

impl Instruction {
    /// The instruction as text; `wave64` sizes lane masks.
    pub fn text(&self, wave64: bool) -> String {
        let mut line = Line {
            text: String::from(self.name()),
            operands: 0,
        };
        let Some(op) = self.op() else {
            line.text = format!("{} opcode {:#x}", self.encoding.name(), self.opcode);
            return line.text;
        };
        match self.encoding {
            Encoding::Sop2 | Encoding::Sopc | Encoding::Sop1 => {
                self.scalar(&mut line, op, wave64);
            }
            Encoding::Sopk => self.scalar_constant(&mut line, op, wave64),
            Encoding::Sopp => self.program_control(&mut line, op),
            Encoding::Smem => self.scalar_memory(&mut line, op),
            Encoding::Vop2 | Encoding::Vop1 | Encoding::Vopc => self.short(&mut line, op, wave64),
            Encoding::Vop3 => self.long(&mut line, op, wave64),
            Encoding::Vop3p => self.packed(&mut line, op),
            Encoding::Vintrp => self.interpolation(&mut line, op),
            Encoding::Ds => self.data_share(&mut line, op),
            Encoding::Mubuf | Encoding::Mtbuf => self.buffer(&mut line, op),
            Encoding::Mimg => self.image(&mut line, op),
            Encoding::Flat | Encoding::Global | Encoding::Scratch => self.flat(&mut line, op),
            Encoding::Exp => self.export(&mut line),
        }
        line.text
    }

    /// SOP2, SOPC and SOP1: a destination, then one or two sources.
    fn scalar(&self, line: &mut Line, op: &Op, wave64: bool) {
        let word = self.words[0];
        if self.encoding != Encoding::Sopc
            && let Some(ty) = encoded(op.defs).next()
        {
            line.operand(Operand::scalar(byte(word, 16, 7)).sized(ty.dwords(wave64)));
        }
        let sources = if self.encoding == Encoding::Sop1 {
            1
        } else {
            2
        };
        for (index, ty) in (0_u32..).zip(encoded(op.uses).take(sources)) {
            let field = half(word, 8 * index, 8);
            line.operand(Operand::source(field, self.literal()).sized(ty.dwords(wave64)));
        }
    }

    /// SOPK: a register and a 16-bit constant.
    fn scalar_constant(&self, line: &mut Line, op: &Op, wave64: bool) {
        let word = self.words[0];
        let register = Operand::scalar(byte(word, 16, 7));
        let constant = bits(word, 0, 16);
        let hardware = format!(
            "hwreg({}, {}, {})",
            bits(word, 0, 6),
            bits(word, 6, 5),
            bits(word, 11, 5) + 1
        );
        match op.name {
            "s_getreg_b32" => {
                line.operand(register.sized(1));
                line.operand(hardware);
            }
            "s_setreg_b32" => {
                line.operand(hardware);
                line.operand(register.sized(1));
            }
            "s_setreg_imm32_b32" => {
                line.operand(hardware);
                line.operand(format_args!("{:#x}", self.literal()));
            }
            "s_version" => line.operand(format_args!("{constant:#x}")),
            "s_call_b64" | "s_subvector_loop_begin" | "s_subvector_loop_end" => {
                let width = if op.name == "s_call_b64" { 2 } else { 1 };
                line.operand(register.sized(width));
                line.operand(format_args!("{:#x}", self.branch_target()));
            }
            name => {
                let ty = encoded(op.defs)
                    .chain(encoded(op.uses))
                    .find(|&ty| ty != Ty::Imm);
                if let Some(ty) = ty {
                    line.operand(register.sized(ty.dwords(wave64)));
                }
                if name.ends_with("_i32") {
                    line.operand(half(constant, 0, 16).cast_signed());
                } else {
                    line.operand(format_args!("{constant:#x}"));
                }
            }
        }
    }

    /// SOPP: branches, waits and the rest of program control.
    fn program_control(&self, line: &mut Line, op: &Op) {
        let constant = bits(self.words[0], 0, 16);
        match op.name {
            name if name == "s_branch" || name.starts_with("s_cbranch_") => {
                line.operand(format_args!("{:#x}", self.branch_target()));
            }
            "s_waitcnt" => {
                let counters = [
                    (
                        "vmcnt",
                        bits(constant, 0, 4) | bits(constant, 14, 2) << 4,
                        63,
                    ),
                    ("expcnt", bits(constant, 4, 3), 7),
                    ("lgkmcnt", bits(constant, 8, 6), 63),
                ];
                let waits: Vec<String> = counters
                    .iter()
                    .filter(|&&(_, count, idle)| count != idle)
                    .map(|(name, count, _)| format!("{name}({count})"))
                    .collect();
                if waits.is_empty() {
                    line.operand(format_args!("{constant:#x}"));
                } else {
                    line.operand(waits.join(" "));
                }
            }
            _ if constant != 0 => line.operand(format_args!("{constant:#x}")),
            _ => {}
        }
    }

    /// SMEM: scalar loads by address or buffer resource.
    fn scalar_memory(&self, line: &mut Line, op: &Op) {
        let (first, second) = (self.words[0], self.words[1]);
        let data = Operand::scalar(byte(first, 6, 7));
        match op.name {
            "s_memtime" | "s_memrealtime" => line.operand(data.sized(2)),
            name if name.starts_with("s_dcache") || name.starts_with("s_gl1") => {}
            name => {
                line.operand(data.sized(scalar_dwords(name)));
                let base = if name.starts_with("s_buffer") { 4 } else { 2 };
                line.operand(Operand::Sgpr(byte(first, 0, 6) * 2).sized(base));
                let offset = i64::from((bits(second, 0, 21).cast_signed() << 11) >> 11);
                let register = byte(second, 25, 7);
                if register == NULL {
                    line.operand(signed(offset));
                } else {
                    line.operand(Operand::scalar(register).sized(1));
                    if offset != 0 {
                        line.modifier(format_args!("offset:{}", signed(offset)));
                    }
                }
            }
        }
        line.flag(bits(first, 16, 1) != 0, "glc");
        line.flag(bits(first, 14, 1) != 0, "dlc");
    }

    /// VOP2, VOP1 and VOPC: the short vector encodings.
    fn short(&self, line: &mut Line, op: &Op, wave64: bool) {
        let word = self.words[0];
        let mask = Operand::VccLo.sized(Ty::Mask.dwords(wave64));
        let destination = byte(word, 17, 8);
        let mut uses = encoded(op.uses);
        let first_ty = uses.next();
        let second_ty = uses.next();
        let first = first_source(
            self,
            first_ty.map_or(1, |ty| ty.dwords(wave64)),
            second_ty.map_or(1, |ty| ty.dwords(wave64)),
        );
        let mut defs = encoded(op.defs);
        if let Some(ty) = defs.next() {
            match self.encoding {
                Encoding::Vopc if ty == Ty::Exec => {}
                Encoding::Vopc => match first.target {
                    Some(target) => line.operand(Operand::scalar(target).sized(ty.dwords(wave64))),
                    None => line.operand(mask),
                },
                _ if SCALAR_RESULT.contains(&op.name) => {
                    line.operand(Operand::scalar(destination).sized(ty.dwords(wave64)));
                }
                _ => line.operand(Operand::Vgpr(destination).sized(ty.dwords(wave64))),
            }
        }
        if self.encoding == Encoding::Vop2 && defs.next() == Some(Ty::Mask) {
            line.operand(mask);
        }
        if first_ty.is_none() {
            return;
        }
        line.operand(&first.text);
        if self.encoding != Encoding::Vop1
            && let Some(ty) = second_ty
        {
            let second = first.second_text.clone().unwrap_or_else(|| {
                Operand::Vgpr(byte(word, 9, 8))
                    .sized(ty.dwords(wave64))
                    .to_string()
            });
            let constant = format!("{:#x}", self.literal());
            let multiply_constant = op.name.ends_with("mk_f32") || op.name.ends_with("mk_f16");
            if multiply_constant {
                line.operand(&constant);
            }
            line.operand(modified(second, first.second.0, first.second.1));
            match uses.next() {
                Some(Ty::Mask) => line.operand(mask),
                Some(Ty::Imm) if !multiply_constant => line.operand(&constant),
                _ => {}
            }
        }
        if let Some(controls) = first.controls {
            line.modifier(controls);
        }
    }

    /// VOP3: the long vector encoding, with modifiers.
    fn long(&self, line: &mut Line, op: &Op, wave64: bool) {
        let (first, second) = (self.words[0], self.words[1]);
        let carry = op.defs.len() >= 2 && op.defs[1] == Ty::Mask && op.defs[0] != Ty::Mask;
        let destination = byte(first, 0, 8);
        if let Some(&ty) = op.defs.first()
            && ty != Ty::Exec
        {
            let register = if ty == Ty::Mask || SCALAR_RESULT.contains(&op.name) {
                Operand::scalar(destination)
            } else {
                Operand::Vgpr(destination)
            };
            line.operand(register.sized(ty.dwords(wave64)));
        }
        if carry {
            line.operand(Operand::scalar(byte(first, 8, 7)).sized(Ty::Mask.dwords(wave64)));
        }
        let count = encoded(op.uses)
            .count()
            .saturating_sub(usize::from(TIED.contains(&op.name)));
        let negate = bits(second, 29, 3);
        let absolute = if carry { 0 } else { bits(first, 8, 3) };
        for (index, ty) in (0_u32..).zip(encoded(op.uses).take(count)) {
            let source = Operand::source(half(second, 9 * index, 9), self.literal());
            line.operand(modified(
                source.sized(ty.dwords(wave64)),
                bits(negate, index, 1) != 0,
                bits(absolute, index, 1) != 0,
            ));
        }
        if !carry && bits(first, 11, 4) != 0 {
            line.modifier(format_args!("op_sel:{}", bit_list(bits(first, 11, 4), 4)));
        }
        line.flag(bits(first, 15, 1) != 0, "clamp");
        match bits(second, 27, 2) {
            1 => line.modifier("mul:2"),
            2 => line.modifier("mul:4"),
            3 => line.modifier("div:2"),
            _ => {}
        }
    }

    /// VOP3P: packed 16-bit math, with lane selection.
    fn packed(&self, line: &mut Line, op: &Op) {
        let (first, second) = (self.words[0], self.words[1]);
        if let Some(ty) = encoded(op.defs).next() {
            line.operand(Operand::Vgpr(byte(first, 0, 8)).sized(ty.dwords(false)));
        }
        let count = encoded(op.uses)
            .count()
            .saturating_sub(usize::from(TIED.contains(&op.name)));
        for (index, ty) in (0_u32..).zip(encoded(op.uses).take(count)) {
            let source = Operand::source(half(second, 9 * index, 9), self.literal());
            line.operand(source.sized(ty.dwords(false)));
        }
        let count = u32::try_from(count).unwrap_or(3);
        let all = (1 << count) - 1;
        let select = bits(first, 11, 3) & all;
        let select_high = (bits(second, 27, 2) | bits(first, 14, 1) << 2) & all;
        let negate_low = bits(second, 29, 3) & all;
        let negate_high = bits(first, 8, 3) & all;
        if select != 0 {
            line.modifier(format_args!("op_sel:{}", bit_list(select, count)));
        }
        if select_high != all {
            line.modifier(format_args!("op_sel_hi:{}", bit_list(select_high, count)));
        }
        if negate_low != 0 {
            line.modifier(format_args!("neg_lo:{}", bit_list(negate_low, count)));
        }
        if negate_high != 0 {
            line.modifier(format_args!("neg_hi:{}", bit_list(negate_high, count)));
        }
        line.flag(bits(first, 15, 1) != 0, "clamp");
    }

    /// VINTRP: attribute interpolation.
    fn interpolation(&self, line: &mut Line, op: &Op) {
        let word = self.words[0];
        line.operand(Operand::Vgpr(byte(word, 18, 8)).sized(1));
        let source = byte(word, 0, 8);
        if op.name == "v_interp_mov_f32" {
            line.operand(match source {
                0 => "p10",
                1 => "p20",
                2 => "p0",
                _ => "p?",
            });
        } else {
            line.operand(Operand::Vgpr(source).sized(1));
        }
        let channel = ["x", "y", "z", "w"][bits(word, 8, 2) as usize];
        line.operand(format_args!("attr{}.{channel}", bits(word, 10, 6)));
    }

    /// DS: local and global data share.
    fn data_share(&self, line: &mut Line, op: &Op) {
        let (first, second) = (self.words[0], self.words[1]);
        let Shared {
            element,
            paired,
            returns,
            alone,
            data,
        } = shared(op.name);
        if returns {
            let width = if paired { 2 * element } else { element };
            line.operand(Operand::Vgpr(byte(second, 24, 8)).sized(width));
        }
        if !alone {
            line.operand(Operand::Vgpr(byte(second, 0, 8)).sized(1));
        }
        for index in 0..u32::from(data) {
            line.operand(Operand::Vgpr(byte(second, 8 + 8 * index, 8)).sized(element));
        }
        if paired {
            line.modifier(format_args!(
                "offset0:{} offset1:{}",
                bits(first, 0, 8),
                bits(first, 8, 8)
            ));
        } else if bits(first, 0, 16) != 0 {
            line.modifier(format_args!("offset:{}", bits(first, 0, 16)));
        }
        line.flag(bits(first, 17, 1) != 0, "gds");
    }

    /// MUBUF and MTBUF: buffer memory by resource.
    fn buffer(&self, line: &mut Line, op: &Op) {
        let (first, second) = (self.words[0], self.words[1]);
        if op.name.starts_with("buffer_gl") {
            return;
        }
        let typed = self.encoding == Encoding::Mtbuf;
        let feedback = bits(second, 23, 1) != 0;
        let (index, offset) = (bits(first, 13, 1) != 0, bits(first, 12, 1) != 0);
        let data = data_dwords(op.name) + u8::from(feedback);
        line.operand(Operand::Vgpr(byte(second, 8, 8)).sized(data));
        let addresses = u8::from(index) + u8::from(offset);
        if addresses == 0 {
            line.operand("off");
        } else {
            line.operand(Operand::Vgpr(byte(second, 0, 8)).sized(addresses));
        }
        line.operand(Operand::Sgpr(byte(second, 16, 5) * 4).sized(4));
        line.operand(Operand::source(half(second, 24, 8), 0).sized(1));
        if typed {
            line.modifier(format_args!("format:{}", bits(first, 19, 7)));
        }
        line.flag(index, "idxen");
        line.flag(offset, "offen");
        if bits(first, 0, 12) != 0 {
            line.modifier(format_args!("offset:{}", bits(first, 0, 12)));
        }
        line.flag(bits(first, 14, 1) != 0, "glc");
        line.flag(bits(second, 22, 1) != 0, "slc");
        line.flag(bits(first, 15, 1) != 0, "dlc");
        line.flag(!typed && bits(first, 16, 1) != 0, "lds");
        line.flag(feedback, "tfe");
    }

    /// MIMG: image memory by resource and sampler.
    fn image(&self, line: &mut Line, op: &Op) {
        let (first, second) = (self.words[0], self.words[1]);
        let name = op.name;
        let mask = bits(first, 8, 4);
        let half_data = bits(second, 31, 1) != 0;
        let feedback = bits(first, 16, 1) != 0 || bits(first, 17, 1) != 0;
        let components = if name.contains("gather4") || name.contains("bvh") {
            4
        } else {
            u8::try_from(mask.count_ones()).unwrap_or(4).max(1)
        };
        let data = if half_data {
            components.div_ceil(2)
        } else {
            components
        } + u8::from(feedback);
        line.operand(Operand::Vgpr(byte(second, 8, 8)).sized(data));
        let dimension = bits(first, 3, 3);
        let extra = bits(first, 1, 2) as usize;
        let short_addresses = bits(second, 30, 1) != 0 || name.contains("g16");
        let count = if short_addresses {
            None
        } else {
            image_addresses(name, dimension)
        };
        let first_address = byte(second, 0, 8);
        if extra > 0 {
            let mut registers = vec![first_address];
            registers.extend(
                self.words[2..2 + extra]
                    .iter()
                    .flat_map(|word| word.to_le_bytes()),
            );
            registers.truncate(count.map_or(registers.len(), usize::from));
            let list: Vec<String> = registers
                .iter()
                .map(|&register| Operand::Vgpr(register).sized(1).to_string())
                .collect();
            line.operand(format_args!("[{}]", list.join(", ")));
        } else {
            line.operand(Operand::Vgpr(first_address).sized(count.unwrap_or(1)));
        }
        let resource = if bits(first, 15, 1) != 0 || name.contains("bvh") {
            4
        } else {
            8
        };
        line.operand(Operand::Sgpr(byte(second, 16, 5) * 4).sized(resource));
        if ["sample", "gather4", "get_lod"]
            .iter()
            .any(|form| name.contains(form))
        {
            line.operand(Operand::Sgpr(byte(second, 21, 5) * 4).sized(4));
        }
        line.modifier(format_args!("dmask:{mask:#x}"));
        line.modifier(format_args!(
            "dim:SQ_RSRC_IMG_{}",
            DIMENSIONS[dimension as usize]
        ));
        line.flag(bits(first, 12, 1) != 0, "unorm");
        line.flag(bits(first, 13, 1) != 0, "glc");
        line.flag(bits(first, 25, 1) != 0, "slc");
        line.flag(bits(first, 7, 1) != 0, "dlc");
        line.flag(bits(first, 15, 1) != 0, "r128");
        line.flag(bits(second, 30, 1) != 0, "a16");
        line.flag(half_data, "d16");
        line.flag(bits(first, 16, 1) != 0, "tfe");
        line.flag(bits(first, 17, 1) != 0, "lwe");
    }

    /// FLAT, GLOBAL and SCRATCH: memory by address.
    fn flat(&self, line: &mut Line, op: &Op) {
        let (first, second) = (self.words[0], self.words[1]);
        let name = op.name;
        let returning = bits(first, 16, 1) != 0;
        let atomic = name.contains("atomic");
        let loads = name.contains("load");
        let data = data_dwords(name);
        if loads || (atomic && returning) {
            let width = if atomic { element_dwords(name) } else { data };
            line.operand(Operand::Vgpr(byte(second, 24, 8)).sized(width));
        }
        let base = byte(second, 16, 7);
        let off = base == NULL || base == EXEC_HI;
        let address = Operand::Vgpr(byte(second, 0, 8));
        match (self.encoding, off) {
            (Encoding::Flat, _) | (Encoding::Global, true) => line.operand(address.sized(2)),
            (Encoding::Scratch, false) => line.operand("off"),
            _ => line.operand(address.sized(1)),
        }
        if name.contains("store") || atomic {
            line.operand(Operand::Vgpr(byte(second, 8, 8)).sized(data));
        }
        match (self.encoding, off) {
            (Encoding::Flat, _) => {}
            (_, true) => line.operand("off"),
            (Encoding::Global, false) => line.operand(Operand::scalar(base).sized(2)),
            (_, false) => line.operand(Operand::scalar(base).sized(1)),
        }
        let offset = if self.encoding == Encoding::Flat {
            i64::from(bits(first, 0, 11))
        } else {
            i64::from((bits(first, 0, 12).cast_signed() << 20) >> 20)
        };
        if offset != 0 {
            line.modifier(format_args!("offset:{offset}"));
        }
        line.flag(returning, "glc");
        line.flag(bits(first, 17, 1) != 0, "slc");
        line.flag(bits(first, 12, 1) != 0, "dlc");
        line.flag(bits(first, 13, 1) != 0, "lds");
    }

    /// EXP: an export to a render target, position or parameter.
    fn export(&self, line: &mut Line) {
        let (first, second) = (self.words[0], self.words[1]);
        let target = bits(first, 4, 6);
        line.modifier(match target {
            0..=7 => format!("mrt{target}"),
            8 => String::from("mrtz"),
            9 => String::from("null"),
            12..=15 => format!("pos{}", target - 12),
            20 => String::from("prim"),
            32..=63 => format!("param{}", target - 32),
            _ => format!("target{target}"),
        });
        for index in 0..4 {
            if bits(first, index, 1) == 0 {
                line.operand("off");
            } else {
                line.operand(Operand::Vgpr(byte(second, 8 * index, 8)).sized(1));
            }
        }
        line.flag(bits(first, 11, 1) != 0, "done");
        line.flag(bits(first, 10, 1) != 0, "compr");
        line.flag(bits(first, 12, 1) != 0, "vm");
    }
}

/// A program's reachable instructions as text, one per line with its
/// offset and dwords; `wave64` sizes lane masks.
///
/// # Errors
///
/// Returns an [`IsaError`] when the code does not decode.
pub fn listing(code: &[u8], wave64: bool) -> Result<String, IsaError> {
    let mut out = String::new();
    let mut expected = 0;
    for instruction in decode(code)? {
        let offset = instruction.offset as usize;
        if offset != expected {
            let _ = writeln!(out, "  ; {} bytes not reached", offset - expected);
        }
        let words: Vec<String> = instruction
            .words()
            .iter()
            .map(|word| format!("{word:08x}"))
            .collect();
        let _ = writeln!(
            out,
            "  {offset:06x}  {:<36}{}",
            words.join(" "),
            instruction.text(wave64)
        );
        expected = instruction.next();
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::super::instruction;
    use super::super::tests::code;

    /// The text of the instruction `words` make, in a wave of 32.
    fn text(words: &[u32]) -> String {
        instruction(&code(words), 0).unwrap().text(false)
    }

    /// Scalar instructions print their registers, literals and controls.
    #[test]
    fn scalar_text() {
        assert_eq!(
            text(&[0x8000_FF00, 0x3F80_0000]),
            "s_add_u32 s0, s0, 0x3f800000"
        );
        assert_eq!(text(&[0xBF81_0000]), "s_endpgm");
        assert_eq!(text(&[0xBF8C_0070]), "s_waitcnt vmcnt(0) lgkmcnt(0)");
        assert_eq!(text(&[0xBF88_0001]), "s_cbranch_execz 0x8");
        assert_eq!(
            text(&[0xF408_0102, 0xFA00_0010]),
            "s_load_dwordx4 s[4:7], s[4:5], 0x10"
        );
    }

    /// Vector instructions print widths, modifiers and implied masks.
    #[test]
    fn vector_text() {
        assert_eq!(text(&[0x0600_0302]), "v_add_f32 v0, v2, v1");
        assert_eq!(text(&[0x7E02_0302]), "v_mov_b32 v1, v2");
        assert_eq!(text(&[0x7E00_0200]), "v_mov_b32 v0, s0");
        assert_eq!(text(&[0x7D84_0302]), "v_cmp_eq_u32 vcc_lo, v2, v1");
        assert_eq!(text(&[0xD508_0000, 0x2002_0501]), "v_mul_f32 v0, -v1, v2");
        assert_eq!(
            text(&[0xF800_080F, 0x0302_0100]),
            "exp mrt0 v0, v1, v2, v3 done"
        );
    }
}
