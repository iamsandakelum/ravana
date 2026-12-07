//! The operand fields of one instruction as the translation reads them:
//! its destination, sources, memory operands, export channels and
//! modifiers. Every register range carries its size in dwords, read from
//! the opcode's name and, for lane masks, from the wave's width.

use super::{Encoding, Instruction};

/// A scalar code that names no register: reads give zero.
pub const NULL: u8 = 125;

/// The scalar code of `VCC`'s low dword.
pub const VCC: u8 = 106;

/// The scalar code of `M0`.
pub const M0: u8 = 124;

/// The scalar code of `EXEC`'s low dword.
pub const EXEC: u8 = 126;

/// The 9-bit source field value of a literal.
const LITERAL: u16 = 255;

/// What an operand field names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Field {
    /// Scalar registers from `code` (0 to 127 from the decoder; the
    /// translation names parked scalars from 128), `dwords` of them.
    Scalar {
        /// The first register's code.
        code: u8,
        /// How many registers.
        dwords: u8,
    },
    /// Vector registers from `register`, `dwords` of them.
    Vector {
        /// The first register.
        register: u8,
        /// How many registers.
        dwords: u8,
    },
    /// An inline constant or a special source, by its source code (128 to
    /// 254, 255 excluded).
    Inline(u16),
    /// The instruction's 32-bit literal.
    Literal(u32),
    /// A parameter interpolation attribute.
    Attribute {
        /// The attribute's index.
        index: u8,
        /// Its channel, 0 to 3.
        channel: u8,
        /// Whether the high 16 bits are meant.
        high: bool,
    },
    /// An immediate that names no register, such as the probe kind of
    /// `s_atc_probe`.
    Immediate(u32),
}

impl Field {
    /// A source field value of `bits` bits (8 for scalar sources, 9 for
    /// vector ones) of `dwords` registers, `literal` being the literal.
    fn source(value: u16, dwords: u8, literal: u32) -> Self {
        match value {
            0..=127 => Self::Scalar {
                code: low(value),
                dwords,
            },
            LITERAL => Self::Literal(literal),
            256..=511 => Self::Vector {
                register: low(value - 256),
                dwords,
            },
            other => Self::Inline(other),
        }
    }

    /// A scalar register field of `dwords` registers.
    const fn scalar(code: u8, dwords: u8) -> Self {
        Self::Scalar { code, dwords }
    }

    /// A vector register field of `dwords` registers.
    const fn vector(register: u8, dwords: u8) -> Self {
        Self::Vector { register, dwords }
    }
}

/// The modifiers of a vector instruction.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Modifiers {
    /// Negations of the sources, one bit each (VOP3P: of the low halves).
    pub neg: u8,
    /// Absolute values of the sources, one bit each.
    pub abs: u8,
    /// VOP3P: negations of the high halves.
    pub neg_hi: u8,
    /// Operand selects: which half of each source (bit 3: the destination).
    pub opsel: u8,
    /// VOP3P: which half feeds each source's high result half.
    pub opsel_hi: u8,
    /// Clamping of the result.
    pub clamp: bool,
    /// The output modifier: 0 none, 1 ×2, 2 ×4, 3 ÷2.
    pub omod: u8,
    /// Sub-dword addressing, when the instruction has it.
    pub sdwa: Option<Sdwa>,
    /// A data-parallel lane shuffle of source 0, when the instruction has
    /// one.
    pub dpp: Option<Dpp>,
}

/// Sub-dword addressing of a short vector instruction.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Sdwa {
    /// Which part of the destination is written.
    pub dst_sel: u8,
    /// What the rest of the destination becomes.
    pub dst_unused: u8,
    /// Which part of source 0 is read.
    pub src0_sel: u8,
    /// Which part of source 1 is read.
    pub src1_sel: u8,
    /// Sign extensions of sources 0 and 1, one bit each.
    pub sext: u8,
}

/// A data-parallel lane shuffle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dpp {
    /// Sixteen-lane rows: a control, fetch-inactive, bound control, bank
    /// and row masks.
    Rows {
        /// The control.
        ctrl: u16,
        /// Whether inactive lanes are read.
        fetch_inactive: bool,
        /// Whether out-of-row reads give zero.
        bound_ctrl: bool,
        /// Banks written.
        bank_mask: u8,
        /// Rows written.
        row_mask: u8,
    },
    /// Eight-lane groups: eight 3-bit lane selects.
    Eights {
        /// The selects.
        selects: u32,
        /// Whether inactive lanes are read.
        fetch_inactive: bool,
    },
}

/// The memory operands of a memory instruction.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Memory {
    /// The address registers: one range, or one register each for an image
    /// instruction's separate addresses.
    pub address: [Option<Field>; 16],
    /// The data read or written: the first data operand.
    pub data: Option<Field>,
    /// A local data share instruction's second data operand.
    pub data1: Option<Field>,
    /// The resource descriptor.
    pub rsrc: Option<Field>,
    /// The sampler descriptor.
    pub sampler: Option<Field>,
    /// The scalar offset.
    pub soffset: Option<Field>,
    /// The scalar base of a global or scratch access.
    pub saddr: Option<Field>,
    /// The immediate offset (a local data share's first).
    pub offset: i32,
    /// A local data share's second immediate offset.
    pub offset1: u8,
    /// Cache and addressing flags.
    pub flags: MemoryFlags,
    /// An image instruction's channel mask.
    pub dmask: u8,
    /// An image instruction's dimension.
    pub dim: u8,
    /// A typed buffer instruction's format.
    pub format: u8,
}

/// Cache and addressing flags of a memory instruction.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[expect(clippy::struct_excessive_bools, reason = "the hardware's flags")]
pub struct MemoryFlags {
    /// Globally coherent; for atomics, the old value is returned.
    pub glc: bool,
    /// System level coherent.
    pub slc: bool,
    /// Device level coherent.
    pub dlc: bool,
    /// The data goes to the local data share.
    pub lds: bool,
    /// The global data share.
    pub gds: bool,
    /// The address holds an offset.
    pub offen: bool,
    /// The address holds an index.
    pub idxen: bool,
    /// Texture fail enable: a status dword follows the data.
    pub tfe: bool,
    /// LOD warning enable: a status dword follows the data.
    pub lwe: bool,
    /// Unnormalized coordinates.
    pub unorm: bool,
    /// A 128-bit resource.
    pub r128: bool,
    /// 16-bit addresses.
    pub a16: bool,
    /// 16-bit data.
    pub d16: bool,
}

/// An export's fields.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Export {
    /// The target.
    pub target: u8,
    /// Which channels are written.
    pub enable: u8,
    /// Whether channels hold two 16-bit halves.
    pub compr: bool,
    /// Whether this is the last export of its kind.
    pub done: bool,
    /// Whether the valid mask is written.
    pub vm: bool,
    /// The VGPR of each enabled channel.
    pub channels: [Option<u8>; 4],
}

/// Every field of one instruction.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Fields {
    /// What it writes.
    pub destination: Option<Field>,
    /// A carry or second scalar result it writes.
    pub carry: Option<Field>,
    /// Its sources, in operand order.
    pub sources: [Option<Field>; 4],
    /// A scalar program control or constant instruction's 16-bit immediate.
    pub immediate: u16,
    /// Vector modifiers.
    pub modifiers: Modifiers,
    /// Memory operands.
    pub memory: Option<Memory>,
    /// Export fields.
    pub export: Option<Export>,
}

impl Fields {
    /// The sources present, in operand order.
    pub fn sources(&self) -> impl Iterator<Item = Field> + '_ {
        self.sources.iter().flatten().copied()
    }

    /// Adds `field` as the next source.
    fn push_source(&mut self, field: Field) {
        if let Some(slot) = self.sources.iter_mut().find(|slot| slot.is_none()) {
            *slot = Some(field);
        }
    }

    /// Whether any vector modifier is set.
    pub const fn has_modifiers(&self) -> bool {
        let m = &self.modifiers;
        m.neg != 0
            || m.abs != 0
            || m.neg_hi != 0
            || m.opsel != 0
            || m.clamp
            || m.omod != 0
            || m.sdwa.is_some()
            || m.dpp.is_some()
    }
}

/// The low byte of `value`.
const fn low(value: u16) -> u8 {
    value.to_le_bytes()[0]
}

/// Bits `low..low + count` of `word`.
const fn bits(word: u32, low: u32, count: u32) -> u32 {
    (word >> low) & ((1 << count) - 1)
}

/// Bits of `word` as a byte.
fn byte(word: u32, low: u32, count: u32) -> u8 {
    u8::try_from(bits(word, low, count)).unwrap_or(u8::MAX)
}

/// Bits of `word` as a 16-bit value.
fn half(word: u32, low: u32, count: u32) -> u16 {
    u16::try_from(bits(word, low, count)).unwrap_or(u16::MAX)
}

/// Bit `at` of `word`.
const fn bit(word: u32, at: u32) -> bool {
    (word >> at) & 1 == 1
}

/// The dwords of a lane mask in a wave of 64 lanes or 32.
const fn mask_dwords(wave64: bool) -> u8 {
    if wave64 { 2 } else { 1 }
}

/// The fields of `instruction` in a wave of 64 lanes when `wave64`.
pub fn fields(instruction: &Instruction, wave64: bool) -> Fields {
    let name = instruction.name();
    let words = instruction.words();
    let [head, tail] = [0, 1].map(|index| words.get(index).copied().unwrap_or(0));
    let literal = instruction.literal();
    match instruction.encoding {
        Encoding::Sop2 | Encoding::Sopc => scalar_two(instruction, name, head, literal),
        Encoding::Sop1 => scalar_one(name, head, literal),
        Encoding::Sopk => scalar_constant(name, head, tail),
        Encoding::Sopp => Fields {
            immediate: half(head, 0, 16),
            ..Fields::default()
        },
        Encoding::Smem => scalar_memory(name, head, tail),
        Encoding::Vop1 | Encoding::Vop2 | Encoding::Vopc => {
            vector_short(instruction, name, head, tail, wave64)
        }
        Encoding::Vop3 | Encoding::Vop3p => {
            vector_long(instruction, name, head, tail, literal, wave64)
        }
        Encoding::Vintrp => interpolation(name, head),
        Encoding::Ds => data_share(name, head, tail),
        Encoding::Mubuf | Encoding::Mtbuf => buffer(instruction, name, head, tail),
        Encoding::Mimg => image(name, words),
        Encoding::Flat | Encoding::Global | Encoding::Scratch => {
            flat(instruction, name, head, tail)
        }
        Encoding::Exp => export(head, tail),
    }
}

/// The last `_`-separated token of `name`.
fn last_token(name: &str) -> &str {
    name.rsplit('_').next().unwrap_or(name)
}

/// The dwords of a 64-bit token's operand, else one.
fn token_dwords(token: &str) -> u8 {
    if matches!(token, "b64" | "u64" | "i64" | "f64") {
        2
    } else {
        1
    }
}

/// The sizes of a scalar ALU instruction's destination, source 0 and
/// source 1.
fn scalar_sizes(name: &str) -> (u8, u8, u8) {
    match name {
        "s_lshl_b64" | "s_lshr_b64" | "s_ashr_i64" | "s_bfe_u64" | "s_bfe_i64"
        | "s_bitcmp0_b64" | "s_bitcmp1_b64" => (2, 2, 1),
        "s_bfm_b64" | "s_bitset0_b64" | "s_bitset1_b64" | "s_bitreplicate_b64_b32" => (2, 1, 1),
        "s_bcnt0_i32_b64" | "s_bcnt1_i32_b64" | "s_ff0_i32_b64" | "s_ff1_i32_b64"
        | "s_flbit_i32_b64" | "s_flbit_i32_i64" => (1, 2, 2),
        _ => {
            let size = token_dwords(last_token(name));
            (size, size, size)
        }
    }
}

/// SOP2 and SOPC fields.
fn scalar_two(instruction: &Instruction, name: &str, word0: u32, literal: u32) -> Fields {
    let (destination, first, second) = scalar_sizes(name);
    let mut fields = Fields::default();
    fields.push_source(Field::source(half(word0, 0, 8), first, literal));
    fields.push_source(Field::source(half(word0, 8, 8), second, literal));
    if instruction.encoding == Encoding::Sop2 {
        fields.destination = Some(Field::scalar(byte(word0, 16, 7), destination));
    }
    fields
}

/// SOP1 fields.
fn scalar_one(name: &str, word0: u32, literal: u32) -> Fields {
    let (destination, source, _) = scalar_sizes(name);
    let mut fields = Fields::default();
    if name != "s_setpc_b64" && name != "s_rfe_b64" {
        fields.destination = Some(Field::scalar(byte(word0, 16, 7), destination));
    }
    if name != "s_getpc_b64" {
        fields.push_source(Field::source(half(word0, 0, 8), source, literal));
    }
    fields
}

/// SOPK fields.
fn scalar_constant(name: &str, word0: u32, word1: u32) -> Fields {
    let mut fields = Fields {
        immediate: half(word0, 0, 16),
        ..Fields::default()
    };
    let sdst = byte(word0, 16, 7);
    match name {
        "s_setreg_imm32_b32" => fields.push_source(Field::Literal(word1)),
        "s_version" => {}
        "s_call_b64" => fields.destination = Some(Field::scalar(sdst, 2)),
        _ if name.starts_with("s_cmpk_")
            || name.starts_with("s_waitcnt_")
            || name == "s_setreg_b32" =>
        {
            fields.push_source(Field::scalar(sdst, 1));
        }
        _ => fields.destination = Some(Field::scalar(sdst, 1)),
    }
    fields
}

/// The dwords of a memory instruction's data from its name's tokens.
fn data_dwords(name: &str) -> u8 {
    let mut size: u8 = 1;
    for token in name.split('_') {
        size = match token {
            "dwordx2" | "x2" | "xy" | "b64" | "u64" | "i64" | "f64" => 2,
            "dwordx3" | "xyz" | "b96" => 3,
            "dwordx4" | "xyzw" | "b128" => 4,
            "dwordx8" => 8,
            "dwordx16" => 16,
            _ => size,
        };
    }
    if name.contains("cmpswap") {
        size *= 2;
    }
    if name.contains("format_d16") {
        size = size.div_ceil(2);
    }
    size
}

/// SMEM fields.
fn scalar_memory(name: &str, word0: u32, word1: u32) -> Fields {
    let base_dwords = if name.starts_with("s_buffer_") || name == "s_atc_probe_buffer" {
        4
    } else {
        2
    };
    let offset = bits(word1, 0, 21);
    let mut memory = Memory {
        rsrc: Some(Field::scalar(byte(word0, 0, 6) * 2, base_dwords)),
        offset: (offset << 11).cast_signed() >> 11,
        ..Memory::default()
    };
    let soffset = byte(word1, 25, 7);
    if soffset != NULL {
        memory.soffset = Some(Field::scalar(soffset, 1));
    }
    let sdata = byte(word0, 6, 7);
    if name == "s_atc_probe" || name == "s_atc_probe_buffer" {
        memory.data = Some(Field::Immediate(u32::from(sdata)));
    } else {
        memory.flags.glc = bit(word0, 16);
        memory.flags.dlc = bit(word0, 14);
        let size = match name {
            "s_gl1_inv" | "s_dcache_inv" | "s_dcache_wb" => 0,
            _ if name.starts_with("s_dcache_discard") => 0,
            "s_memtime" | "s_memrealtime" => 2,
            _ => data_dwords(name),
        };
        if size > 0 {
            memory.data = Some(Field::scalar(sdata, size));
        }
    }
    Fields {
        memory: Some(memory),
        ..Fields::default()
    }
}

/// The sizes of a vector ALU instruction's destination and sources 0, 1
/// and 2.
fn vector_sizes(name: &str) -> (u8, [u8; 3]) {
    match name {
        "v_lshlrev_b64" | "v_lshrrev_b64" | "v_ashrrev_i64" => (2, [1, 2, 2]),
        "v_ldexp_f64" | "v_trig_preop_f64" | "v_cmp_class_f64" | "v_cmpx_class_f64"
        | "v_qsad_pk_u16_u8" | "v_mqsad_pk_u16_u8" => (2, [2, 1, 2]),
        "v_mad_u64_u32" | "v_mad_i64_i32" => (2, [1, 1, 2]),
        "v_mqsad_u32_u8" => (4, [2, 1, 4]),
        "v_frexp_exp_i32_f64" => (1, [2, 2, 2]),
        _ => {
            let tokens: Vec<&str> = name.split('_').collect();
            if let ["v", "cvt", to, from] = tokens.as_slice() {
                let source = token_dwords(from);
                (token_dwords(to), [source; 3])
            } else {
                let size = token_dwords(last_token(name));
                (size, [size; 3])
            }
        }
    }
}

/// Whether `name` takes a carry in: `v_cndmask_b32` and the `_co_ci_u32`
/// forms.
fn carry_in(name: &str) -> bool {
    name == "v_cndmask_b32" || name.ends_with("_co_ci_u32")
}

/// Whether `name` is a VALU instruction with no operand at all.
fn bare(name: &str) -> bool {
    matches!(name, "v_nop" | "v_pipeflush" | "v_clrexcp")
}

/// The sub-dword addressing of a short vector instruction whose words are
/// `word0` and `ext`, sources of `sizes`, a compare when `compare`: it sets
/// `modifiers` and gives source 0, source 1 when the addressing names a
/// scalar or a constant for it, and a compare's scalar destination when it
/// names one. A scalar source's code reads as any scalar source field's
/// does: an SGPR below 128, an inline constant from there.
fn sdwa(
    word0: u32,
    ext: u32,
    sizes: [u8; 3],
    compare: bool,
    wave64: bool,
    modifiers: &mut Modifiers,
) -> (Field, Option<Field>, Option<Field>) {
    let mut sdwa = Sdwa {
        dst_sel: byte(ext, 8, 3),
        dst_unused: byte(ext, 11, 2),
        src0_sel: byte(ext, 16, 3),
        src1_sel: byte(ext, 24, 3),
        sext: u8::from(bit(ext, 19)) | (u8::from(bit(ext, 27)) << 1),
    };
    modifiers.neg = u8::from(bit(ext, 20)) | (u8::from(bit(ext, 28)) << 1);
    modifiers.abs = u8::from(bit(ext, 21)) | (u8::from(bit(ext, 29)) << 1);
    let first = if bit(ext, 23) {
        Field::source(half(ext, 0, 8), sizes[0], 0)
    } else {
        Field::vector(byte(ext, 0, 8), sizes[0])
    };
    let second = bit(ext, 31).then(|| Field::source(half(word0, 9, 8), sizes[1], 0));
    let mut destination = None;
    if compare {
        if bit(ext, 15) {
            destination = Some(Field::scalar(byte(ext, 8, 7), mask_dwords(wave64)));
        }
        sdwa.dst_sel = 6;
        sdwa.dst_unused = 0;
    } else {
        modifiers.clamp = bit(ext, 13);
        modifiers.omod = byte(ext, 14, 2);
    }
    modifiers.sdwa = Some(sdwa);
    (first, second, destination)
}

/// VOP1, VOP2 and VOPC fields.
fn vector_short(
    instruction: &Instruction,
    name: &str,
    word0: u32,
    ext: u32,
    wave64: bool,
) -> Fields {
    let mut fields = Fields::default();
    if bare(name) {
        return fields;
    }
    let (destination, sizes) = vector_sizes(name);
    let src0 = half(word0, 0, 9);
    let vsrc1 = 256 + half(word0, 9, 8);
    let mut first = Field::source(src0, sizes[0], ext);
    let mut second = Field::source(vsrc1, sizes[1], ext);
    let compare = instruction.encoding == Encoding::Vopc;
    let mut sdwa_destination = None;
    match src0 {
        0xF9 => {
            let read = sdwa(word0, ext, sizes, compare, wave64, &mut fields.modifiers);
            first = read.0;
            if let Some(field) = read.1 {
                second = field;
            }
            sdwa_destination = read.2;
        }
        0xFA => {
            first = Field::vector(byte(ext, 0, 8), sizes[0]);
            fields.modifiers.neg = u8::from(bit(ext, 20)) | (u8::from(bit(ext, 22)) << 1);
            fields.modifiers.abs = u8::from(bit(ext, 21)) | (u8::from(bit(ext, 23)) << 1);
            fields.modifiers.dpp = Some(Dpp::Rows {
                ctrl: half(ext, 8, 9),
                fetch_inactive: bit(ext, 18),
                bound_ctrl: bit(ext, 19),
                bank_mask: byte(ext, 24, 4),
                row_mask: byte(ext, 28, 4),
            });
        }
        0xE9 | 0xEA => {
            first = Field::vector(byte(ext, 0, 8), sizes[0]);
            fields.modifiers.dpp = Some(Dpp::Eights {
                selects: ext >> 8,
                fetch_inactive: src0 == 0xEA,
            });
        }
        _ => {}
    }
    match instruction.encoding {
        Encoding::Vopc => {
            fields.push_source(first);
            fields.push_source(second);
            let mask = if name.starts_with("v_cmpx") {
                EXEC
            } else {
                VCC
            };
            fields.destination =
                sdwa_destination.or(Some(Field::scalar(mask, mask_dwords(wave64))));
        }
        Encoding::Vop1 => {
            fields.push_source(first);
            let vdst = byte(word0, 17, 8);
            fields.destination = Some(if name == "v_readfirstlane_b32" {
                Field::scalar(vdst, 1)
            } else {
                Field::vector(vdst, destination)
            });
        }
        _ => {
            fields.push_source(first);
            if name.ends_with("mk_f32") || name.ends_with("mk_f16") {
                fields.push_source(Field::Literal(ext));
                fields.push_source(second);
            } else {
                fields.push_source(second);
                if name.ends_with("ak_f32") || name.ends_with("ak_f16") {
                    fields.push_source(Field::Literal(ext));
                }
            }
            if carry_in(name) {
                fields.push_source(Field::scalar(VCC, mask_dwords(wave64)));
            }
            if name.ends_with("_co_ci_u32") {
                fields.carry = Some(Field::scalar(VCC, mask_dwords(wave64)));
            }
            fields.destination = Some(Field::vector(byte(word0, 17, 8), destination));
        }
    }
    fields
}

/// The VOP3-only opcodes that take two sources.
const TWO_SOURCES: [&str; 46] = [
    "v_add_f64",
    "v_mul_f64",
    "v_min_f64",
    "v_max_f64",
    "v_ldexp_f64",
    "v_mul_lo_u32",
    "v_mul_hi_u32",
    "v_mul_lo_i32",
    "v_mul_hi_i32",
    "v_add_co_u32",
    "v_sub_co_u32",
    "v_subrev_co_u32",
    "v_pack_b32_f16",
    "v_interp_p1ll_f16",
    "v_trig_preop_f64",
    "v_lshlrev_b64",
    "v_lshrrev_b64",
    "v_ashrrev_i64",
    "v_bcnt_u32_b32",
    "v_mbcnt_lo_u32_b32",
    "v_mbcnt_hi_u32_b32",
    "v_readlane_b32",
    "v_writelane_b32",
    "v_ldexp_f32",
    "v_bfm_b32",
    "v_cvt_pknorm_i16_f32",
    "v_cvt_pknorm_u16_f32",
    "v_cvt_pkrtz_f16_f32",
    "v_cvt_pk_u16_u32",
    "v_cvt_pk_i16_i32",
    "v_cvt_pknorm_i16_f16",
    "v_cvt_pknorm_u16_f16",
    "v_add_nc_u16",
    "v_sub_nc_u16",
    "v_mul_lo_u16",
    "v_lshrrev_b16",
    "v_ashrrev_i16",
    "v_max_u16",
    "v_max_i16",
    "v_min_u16",
    "v_min_i16",
    "v_add_nc_i16",
    "v_sub_nc_i16",
    "v_lshlrev_b16",
    "v_add_nc_i32",
    "v_sub_nc_i32",
];

/// How many sources a VOP3 or VOP3P instruction has.
fn long_source_count(instruction: &Instruction, name: &str) -> usize {
    if instruction.encoding == Encoding::Vop3p {
        return if name.starts_with("v_pk_") && !name.contains("_fma_") && !name.contains("_mad_") {
            2
        } else {
            3
        };
    }
    match instruction.opcode {
        0x000..=0x0FF => 2,
        0x100..=0x13F => 2 + usize::from(carry_in(name)),
        0x180..=0x1FF => 1,
        _ if TWO_SOURCES.contains(&name) => 2,
        _ => 3,
    }
}

/// VOP3 and VOP3P fields.
fn vector_long(
    instruction: &Instruction,
    name: &str,
    word0: u32,
    word1: u32,
    literal: u32,
    wave64: bool,
) -> Fields {
    let mut fields = Fields::default();
    if bare(name) {
        return fields;
    }
    let (destination, sizes) = vector_sizes(name);
    let count = long_source_count(instruction, name);
    let packed = instruction.encoding == Encoding::Vop3p;
    let carry = carry_in(name);
    let interpolation = name.starts_with("v_interp_");
    for (index, size) in sizes.iter().enumerate().take(count) {
        let shift = 9 * u32::try_from(index).unwrap_or(0);
        let value = half(word1, shift, 9);
        let field = if index == 0 && interpolation {
            Field::Attribute {
                index: byte(word1, 0, 6),
                channel: byte(word1, 6, 2),
                high: bit(word1, 8),
            }
        } else if index == 2 && carry {
            Field::scalar(low(value), mask_dwords(wave64))
        } else {
            Field::source(value, *size, literal)
        };
        fields.push_source(field);
    }
    fields.modifiers.clamp = bit(word0, 15);
    fields.modifiers.neg = byte(word1, 29, 3);
    if packed {
        fields.modifiers.neg_hi = byte(word0, 8, 3);
        fields.modifiers.opsel = byte(word0, 11, 3);
        fields.modifiers.opsel_hi = byte(word1, 27, 2) | (u8::from(bit(word0, 14)) << 2);
    } else {
        fields.modifiers.omod = byte(word1, 27, 2);
        let carry_out = name.ends_with("_co_u32")
            || name.ends_with("_co_ci_u32")
            || name == "v_div_scale_f32"
            || name == "v_div_scale_f64"
            || name == "v_mad_u64_u32"
            || name == "v_mad_i64_i32";
        if carry_out {
            fields.carry = Some(Field::scalar(byte(word0, 8, 7), mask_dwords(wave64)));
        } else {
            fields.modifiers.abs = byte(word0, 8, 3);
            fields.modifiers.opsel = byte(word0, 11, 4);
        }
    }
    let vdst = byte(word0, 0, 8);
    let compare = !packed && instruction.opcode < 0x100;
    fields.destination = Some(if compare {
        Field::scalar(vdst, mask_dwords(wave64))
    } else if name == "v_readlane_b32" || name == "v_readfirstlane_b32" {
        Field::scalar(vdst, 1)
    } else {
        Field::vector(vdst, destination)
    });
    fields
}

/// VINTRP fields.
fn interpolation(name: &str, word0: u32) -> Fields {
    let mut fields = Fields {
        destination: Some(Field::vector(byte(word0, 18, 8), 1)),
        ..Fields::default()
    };
    let attribute = Field::Attribute {
        index: byte(word0, 10, 6),
        channel: byte(word0, 8, 2),
        high: false,
    };
    if name == "v_interp_mov_f32" {
        fields.push_source(Field::Inline(half(word0, 0, 8)));
    } else {
        fields.push_source(Field::vector(byte(word0, 0, 8), 1));
    }
    fields.push_source(attribute);
    fields
}

/// Whether a local data share instruction addresses two places.
fn two_addresses(name: &str) -> bool {
    name.split('_').any(|token| {
        token.starts_with("read2") || token.starts_with("write2") || token.starts_with("wrxchg2")
    })
}

/// DS fields.
fn data_share(name: &str, word0: u32, word1: u32) -> Fields {
    let size = data_dwords(name);
    let no_address = name.starts_with("ds_gws")
        || name.contains("addtid")
        || matches!(name, "ds_nop" | "ds_append" | "ds_consume");
    let data_count = if name.starts_with("ds_read")
        || name.contains("src2")
        || matches!(
            name,
            "ds_swizzle_b32" | "ds_nop" | "ds_append" | "ds_consume" | "ds_ordered_count"
        )
        || matches!(
            name,
            "ds_gws_sema_v" | "ds_gws_sema_p" | "ds_gws_sema_release_all"
        ) {
        0
    } else if two_addresses(name) || name.contains("cmpst") || name.contains("mskor") {
        2
    } else {
        1
    };
    let returns = name.starts_with("ds_read")
        || name.contains("_rtn")
        || name.contains("swizzle")
        || name.contains("permute")
        || matches!(name, "ds_append" | "ds_consume" | "ds_ordered_count");
    let mut memory = Memory {
        offset: i32::from(byte(word0, 0, 8)),
        offset1: byte(word0, 8, 8),
        ..Memory::default()
    };
    memory.flags.gds = bit(word0, 17);
    if !no_address {
        memory.address[0] = Some(Field::vector(byte(word1, 0, 8), 1));
    }
    if data_count >= 1 {
        memory.data = Some(Field::vector(byte(word1, 8, 8), size));
    }
    if data_count >= 2 {
        memory.data1 = Some(Field::vector(byte(word1, 16, 8), size));
    }
    let destination = returns.then(|| {
        let dwords = if two_addresses(name) { size * 2 } else { size };
        Field::vector(byte(word1, 24, 8), dwords)
    });
    Fields {
        destination,
        memory: Some(memory),
        ..Fields::default()
    }
}

/// MUBUF and MTBUF fields.
fn buffer(instruction: &Instruction, name: &str, word0: u32, word1: u32) -> Fields {
    let mut memory = Memory {
        offset: i32::from(half(word0, 0, 12)),
        rsrc: Some(Field::scalar(byte(word1, 16, 5) * 4, 4)),
        soffset: Some(Field::source(half(word1, 24, 8), 1, 0)),
        ..Memory::default()
    };
    memory.flags = MemoryFlags {
        offen: bit(word0, 12),
        idxen: bit(word0, 13),
        glc: bit(word0, 14),
        dlc: bit(word0, 15),
        lds: instruction.encoding == Encoding::Mubuf && bit(word0, 16),
        slc: bit(word1, 22),
        tfe: bit(word1, 23),
        ..MemoryFlags::default()
    };
    if instruction.encoding == Encoding::Mtbuf {
        memory.format = byte(word0, 19, 7);
    }
    let address_dwords = if memory.flags.offen && memory.flags.idxen {
        2
    } else {
        1
    };
    memory.address[0] = Some(Field::vector(byte(word1, 0, 8), address_dwords));
    if !name.ends_with("_inv") {
        let size = data_dwords(name) + u8::from(memory.flags.tfe);
        memory.data = Some(Field::vector(byte(word1, 8, 8), size));
    }
    Fields {
        memory: Some(memory),
        ..Fields::default()
    }
}

/// The address dwords of an image instruction named `name` of dimension
/// `dim`.
fn image_address_dwords(name: &str, dim: u8, a16: bool) -> u8 {
    match name {
        "image_bvh_intersect_ray" => return if a16 { 8 } else { 11 },
        "image_bvh64_intersect_ray" => return if a16 { 9 } else { 12 },
        "image_get_resinfo" => return 1,
        _ => {}
    }
    let (coordinates, gradients): (u8, u8) = match dim {
        0 => (1, 1),
        1 => (2, 2),
        2 => (3, 3),
        3 | 5 | 6 => (3, 2),
        4 => (2, 1),
        _ => (4, 2),
    };
    let mut whole: u8 = 0;
    let mut derivatives: u8 = 0;
    let mut packed = coordinates;
    if name.starts_with("image_sample") || name.starts_with("image_gather4") {
        let suffix = name
            .trim_start_matches("image_sample")
            .trim_start_matches("image_gather4");
        for token in suffix.split('_').filter(|token| !token.is_empty()) {
            match token {
                "o" | "b" | "c" => whole += 1,
                "d" | "cd" => derivatives = gradients,
                "l" | "cl" => packed += 1,
                _ => {}
            }
        }
    } else if name.contains("_mip") {
        packed += 1;
    }
    if a16 {
        whole + 2 * derivatives.div_ceil(2) + packed.div_ceil(2)
    } else {
        whole + 2 * derivatives + packed
    }
}

/// MIMG fields.
fn image(name: &str, words: &[u32]) -> Fields {
    let [head, tail] = [0, 1].map(|index| words.get(index).copied().unwrap_or(0));
    let mut memory = Memory {
        dim: byte(head, 3, 3),
        dmask: byte(head, 8, 4),
        ..Memory::default()
    };
    memory.flags = MemoryFlags {
        unorm: bit(head, 12),
        glc: bit(head, 13),
        r128: bit(head, 15),
        tfe: bit(head, 16),
        lwe: bit(head, 17),
        slc: bit(head, 25),
        dlc: bit(head, 7),
        a16: bit(tail, 30),
        d16: bit(tail, 31),
        ..MemoryFlags::default()
    };
    let gather = name.starts_with("image_gather4");
    let mut data = if gather {
        4
    } else {
        u8::try_from(memory.dmask.count_ones()).unwrap_or(4).max(1)
    };
    if memory.flags.d16 {
        data = data.div_ceil(2);
    }
    data += u8::from(memory.flags.tfe || memory.flags.lwe);
    memory.data = Some(Field::vector(byte(tail, 8, 8), data));
    let rsrc_dwords = if memory.flags.r128 { 4 } else { 8 };
    memory.rsrc = Some(Field::scalar(byte(tail, 16, 5) * 4, rsrc_dwords));
    if name.starts_with("image_sample") || gather || name == "image_get_lod" {
        memory.sampler = Some(Field::scalar(byte(tail, 21, 5) * 4, 4));
    }
    let dwords = image_address_dwords(name, memory.dim, memory.flags.a16);
    if bits(head, 1, 2) == 0 {
        memory.address[0] = Some(Field::vector(byte(tail, 0, 8), dwords));
    } else {
        let extra: Vec<u8> = words
            .iter()
            .skip(2)
            .flat_map(|word| word.to_le_bytes())
            .collect();
        let registers = std::iter::once(byte(tail, 0, 8)).chain(extra);
        for (slot, register) in memory
            .address
            .iter_mut()
            .zip(registers)
            .take(usize::from(dwords))
        {
            *slot = Some(Field::vector(register, 1));
        }
    }
    Fields {
        memory: Some(memory),
        ..Fields::default()
    }
}

/// FLAT, GLOBAL and SCRATCH fields.
fn flat(instruction: &Instruction, name: &str, word0: u32, word1: u32) -> Fields {
    let saddr = byte(word1, 16, 7);
    let null = saddr == NULL || saddr == 0x7F;
    let mut memory = Memory {
        flags: MemoryFlags {
            dlc: bit(word0, 12),
            lds: bit(word0, 13),
            glc: bit(word0, 16),
            slc: bit(word0, 17),
            ..MemoryFlags::default()
        },
        ..Memory::default()
    };
    let address_dwords = match (instruction.encoding, null) {
        (Encoding::Flat, _) | (Encoding::Global, true) => 2,
        _ => 1,
    };
    let has_address = instruction.encoding != Encoding::Scratch || null;
    if has_address {
        memory.address[0] = Some(Field::vector(byte(word1, 0, 8), address_dwords));
    }
    memory.offset = match instruction.encoding {
        Encoding::Flat => i32::from(half(word0, 0, 11)),
        _ => (bits(word0, 0, 12) << 20).cast_signed() >> 20,
    };
    match (instruction.encoding, null) {
        (Encoding::Global, false) => memory.saddr = Some(Field::scalar(saddr, 2)),
        (Encoding::Scratch, false) => memory.saddr = Some(Field::scalar(saddr, 1)),
        _ => {}
    }
    let size = data_dwords(name);
    let load = name.contains("_load_");
    let atomic = name.contains("_atomic_");
    if !load {
        memory.data = Some(Field::vector(byte(word1, 8, 8), size));
    }
    let destination = if load {
        Some(Field::vector(byte(word1, 24, 8), size))
    } else if atomic && memory.flags.glc {
        let dwords = if name.contains("cmpswap") {
            size / 2
        } else {
            size
        };
        Some(Field::vector(byte(word1, 24, 8), dwords))
    } else {
        None
    };
    Fields {
        destination,
        memory: Some(memory),
        ..Fields::default()
    }
}

/// EXP fields.
fn export(word0: u32, word1: u32) -> Fields {
    let enable = byte(word0, 0, 4);
    let compr = bit(word0, 10);
    let mut channels = [None; 4];
    for (index, channel) in channels.iter_mut().enumerate() {
        if enable & (1 << index) != 0 {
            let slot = if compr { index / 2 } else { index };
            *channel = word1.to_le_bytes().get(slot).copied();
        }
    }
    Fields {
        export: Some(Export {
            target: byte(word0, 4, 6),
            enable,
            compr,
            done: bit(word0, 11),
            vm: bit(word0, 12),
            channels,
        }),
        ..Fields::default()
    }
}

#[cfg(test)]
mod tests {
    use super::{EXEC, Field, VCC, fields, image_address_dwords};
    use crate::isa;

    /// The fields of the one instruction in `words`.
    fn of(words: &[u32], wave64: bool) -> super::Fields {
        let code: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
        let instruction = isa::instruction(&code, 0).unwrap();
        fields(&instruction, wave64)
    }

    /// A scalar add of two SGPRs writes one; a 64-bit move takes pairs.
    #[test]
    fn reads_scalar_fields() {
        let add = of(&[0x8002_0100], false);
        assert_eq!(add.destination, Some(Field::Scalar { code: 2, dwords: 1 }));
        let sources: Vec<Field> = add.sources().collect();
        assert_eq!(
            sources,
            [
                Field::Scalar { code: 0, dwords: 1 },
                Field::Scalar { code: 1, dwords: 1 }
            ]
        );
        let mov = of(&[0xBE84_0402], false);
        assert_eq!(mov.destination, Some(Field::Scalar { code: 4, dwords: 2 }));
    }

    /// A vector compare writes VCC at the lane mask's size; `v_cmpx`
    /// writes EXEC.
    #[test]
    fn compares_write_masks() {
        let compare = of(&[0x7C02_0101], true);
        assert_eq!(
            compare.destination,
            Some(Field::Scalar {
                code: VCC,
                dwords: 2
            })
        );
        let cmpx = of(&[0x7C22_0101], false);
        assert_eq!(
            cmpx.destination,
            Some(Field::Scalar {
                code: EXEC,
                dwords: 1
            })
        );
    }

    /// A sub-dword source named as a scalar reads an inline constant as a
    /// constant and an SGPR as a register, for source 0 and source 1.
    #[test]
    fn sdwa_scalar_sources_take_constants() {
        let shift = of(&[0x2C22_38F9, 0x0686_0388], false);
        let sources: Vec<Field> = shift.sources().collect();
        assert_eq!(
            sources,
            [
                Field::Inline(0x88),
                Field::Vector {
                    register: 28,
                    dwords: 1
                }
            ]
        );
        let scalar = of(&[0x2C22_38F9, 0x0686_0305], false);
        assert_eq!(
            scalar.sources().next(),
            Some(Field::Scalar { code: 5, dwords: 1 })
        );
        let second = of(&[0x4A23_82F9, 0x8606_0605], false);
        let sources: Vec<Field> = second.sources().collect();
        assert_eq!(
            sources,
            [
                Field::Vector {
                    register: 5,
                    dwords: 1
                },
                Field::Inline(0xC1)
            ]
        );
    }

    /// Image addresses count coordinates, the whole extras and packed
    /// groups, halved for 16-bit addresses.
    #[test]
    fn counts_image_addresses() {
        assert_eq!(image_address_dwords("image_sample", 1, false), 2);
        assert_eq!(image_address_dwords("image_sample_c_lz_o", 1, false), 4);
        assert_eq!(image_address_dwords("image_sample_d", 1, false), 6);
        assert_eq!(image_address_dwords("image_sample_l", 3, false), 4);
        assert_eq!(image_address_dwords("image_sample_l", 3, true), 2);
        assert_eq!(
            image_address_dwords("image_bvh_intersect_ray", 0, false),
            11
        );
        assert_eq!(image_address_dwords("image_load_mip", 1, false), 3);
    }
}
