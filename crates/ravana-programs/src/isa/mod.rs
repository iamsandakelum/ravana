//! RDNA2 (GFX10.3) machine code: encodings, instruction boundaries, opcodes
//! and operand fields. A program is decoded by following its control flow
//! from the start, as data such as constant tables can follow the code.
//!
//! The encoding is in the first dword's top bits:
//!
//! ```text
//! 0xxxxxxx  VOP2, but 0111111 VOP1 and 0111110 VOPC
//! 10        SOP2, but 1011 SOPK, 101111101 SOP1, 101111110 SOPC, 101111111 SOPP
//! 110010 VINTRP  110011 VOP3P  110101 VOP3  110110 DS  110111 FLAT, GLOBAL, SCRATCH
//! 111000 MUBUF   111010 MTBUF  111100 MIMG  111101 SMEM  111110 EXP
//! ```

pub mod effects;
pub mod fields;
mod opcodes;
mod operand;
mod text;

use std::collections::BTreeMap;

pub use operand::{InlineFloat, Operand, Shown, Special};
pub use text::listing;

/// The type of something an opcode defines or reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Ty {
    /// A 16-bit integer.
    U16,
    /// A 32-bit integer.
    U32,
    /// A 64-bit integer.
    U64,
    /// Four dwords.
    U128,
    /// A 16-bit float.
    F16,
    /// A 32-bit float.
    F32,
    /// A 64-bit float.
    F64,
    /// Two 16-bit values in a dword.
    Pk16,
    /// Two 32-bit floats.
    PkF32,
    /// The scalar condition code, implied.
    Scc,
    /// `M0`, implied.
    M0,
    /// `EXEC` as a lane mask, implied.
    Exec,
    /// `EXEC`'s low dword, implied.
    ExecLow,
    /// `EXEC` as a 64-bit value, implied.
    ExecWhole,
    /// A lane mask: `VCC` in the short encodings, scalar registers in the
    /// long one.
    Mask,
    /// An immediate.
    Imm,
}

impl Ty {
    /// The dwords of registers an operand of this type spans in a wave of
    /// 64 lanes (`wave64`) or 32; none for implied registers.
    pub const fn dwords(self, wave64: bool) -> u8 {
        match self {
            Self::U16 | Self::U32 | Self::F16 | Self::F32 | Self::Pk16 => 1,
            Self::U64 | Self::F64 | Self::PkF32 => 2,
            Self::U128 => 4,
            Self::Mask => {
                if wave64 {
                    2
                } else {
                    1
                }
            }
            Self::Scc | Self::M0 | Self::Exec | Self::ExecLow | Self::ExecWhole | Self::Imm => 0,
        }
    }

    /// Whether the instruction names it in a field, rather than implying it.
    pub const fn encoded(self) -> bool {
        !matches!(
            self,
            Self::Scc | Self::M0 | Self::Exec | Self::ExecLow | Self::ExecWhole
        )
    }
}

/// An opcode: AMD's name for it, and the types of what it defines and
/// reads, where known (the memory encodings carry none).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Op {
    /// The name, as AMD's documentation spells it.
    pub name: &'static str,
    /// What it defines.
    pub defs: &'static [Ty],
    /// What it reads.
    pub uses: &'static [Ty],
}

impl Op {
    /// An opcode of `name` defining `defs` and reading `uses`.
    pub(crate) const fn new(name: &'static str, defs: &'static [Ty], uses: &'static [Ty]) -> Self {
        Self { name, defs, uses }
    }
}

/// An instruction encoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Encoding {
    /// Scalar, two sources.
    Sop2,
    /// Scalar, a 16-bit constant.
    Sopk,
    /// Scalar, one source.
    Sop1,
    /// Scalar comparison.
    Sopc,
    /// Scalar program control.
    Sopp,
    /// Scalar memory.
    Smem,
    /// Vector, two sources.
    Vop2,
    /// Vector, one source.
    Vop1,
    /// Vector comparison.
    Vopc,
    /// Vector, the long encoding.
    Vop3,
    /// Packed 16-bit vector.
    Vop3p,
    /// Parameter interpolation.
    Vintrp,
    /// Local and global data share.
    Ds,
    /// Untyped buffer memory.
    Mubuf,
    /// Typed buffer memory.
    Mtbuf,
    /// Image memory.
    Mimg,
    /// Export.
    Exp,
    /// Flat memory.
    Flat,
    /// Global memory.
    Global,
    /// Scratch memory.
    Scratch,
}

impl Encoding {
    /// Every encoding.
    pub const ALL: [Self; 20] = [
        Self::Sop2,
        Self::Sopk,
        Self::Sop1,
        Self::Sopc,
        Self::Sopp,
        Self::Smem,
        Self::Vop2,
        Self::Vop1,
        Self::Vopc,
        Self::Vop3,
        Self::Vop3p,
        Self::Vintrp,
        Self::Ds,
        Self::Mubuf,
        Self::Mtbuf,
        Self::Mimg,
        Self::Exp,
        Self::Flat,
        Self::Global,
        Self::Scratch,
    ];

    /// The encoding's name, as AMD's documentation spells it.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Sop2 => "SOP2",
            Self::Sopk => "SOPK",
            Self::Sop1 => "SOP1",
            Self::Sopc => "SOPC",
            Self::Sopp => "SOPP",
            Self::Smem => "SMEM",
            Self::Vop2 => "VOP2",
            Self::Vop1 => "VOP1",
            Self::Vopc => "VOPC",
            Self::Vop3 => "VOP3",
            Self::Vop3p => "VOP3P",
            Self::Vintrp => "VINTRP",
            Self::Ds => "DS",
            Self::Mubuf => "MUBUF",
            Self::Mtbuf => "MTBUF",
            Self::Mimg => "MIMG",
            Self::Exp => "EXP",
            Self::Flat => "FLAT",
            Self::Global => "GLOBAL",
            Self::Scratch => "SCRATCH",
        }
    }

    /// Whether it is a vector memory encoding, whose opcodes carry no
    /// operand types.
    pub const fn is_vector_memory(self) -> bool {
        matches!(
            self,
            Self::Ds
                | Self::Mubuf
                | Self::Mtbuf
                | Self::Mimg
                | Self::Flat
                | Self::Global
                | Self::Scratch
        )
    }

    /// The encoding's opcode table, indexed by opcode; `None` where an
    /// opcode has no instruction.
    pub fn table(self) -> &'static [Option<Op>] {
        match self {
            Self::Sop2 => &opcodes::SOP2,
            Self::Sopk => &opcodes::SOPK,
            Self::Sop1 => &opcodes::SOP1,
            Self::Sopc => &opcodes::SOPC,
            Self::Sopp => &opcodes::SOPP,
            Self::Smem => &opcodes::SMEM,
            Self::Vop2 => &opcodes::VOP2,
            Self::Vop1 => &opcodes::VOP1,
            Self::Vopc => &opcodes::VOPC,
            Self::Vop3 => &opcodes::VOP3,
            Self::Vop3p => &opcodes::VOP3P,
            Self::Vintrp => &opcodes::VINTRP,
            Self::Ds => &opcodes::DS,
            Self::Mubuf => &opcodes::MUBUF,
            Self::Mtbuf => &opcodes::MTBUF,
            Self::Mimg => &opcodes::MIMG,
            Self::Exp => &[],
            Self::Flat => &opcodes::FLAT,
            Self::Global => &opcodes::GLOBAL,
            Self::Scratch => &opcodes::SCRATCH,
        }
    }
}

/// The export instruction, which has no opcode table.
static EXPORT: Op = Op::new("exp", &[], &[]);

/// The most dwords one instruction takes: an image instruction with three
/// extra address dwords.
pub const LONGEST: usize = 5;

/// Why machine code could not be decoded.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum IsaError {
    /// The code is not whole dwords.
    #[error("the code is {0} bytes, not whole dwords")]
    Ragged(usize),
    /// An instruction's encoding is not one RDNA2 has.
    #[error("no RDNA2 encoding at byte {offset:#x} (dword {word:#010x})")]
    UnknownEncoding {
        /// Where.
        offset: usize,
        /// The first dword.
        word: u32,
    },
    /// An instruction runs past the code.
    #[error("the code ends inside the instruction at byte {0:#x}")]
    Truncated(usize),
    /// A branch leaves the code.
    #[error("the branch at byte {0:#x} leaves the code")]
    Escapes(usize),
    /// A branch lands inside an instruction.
    #[error("a branch lands inside the instruction before byte {0:#x}")]
    Misaligned(usize),
}

impl IsaError {
    /// The byte where the code goes wrong: where a ragged last dword, an
    /// instruction with no encoding or cut short, or a branch leaving the
    /// code starts, or where an instruction starts inside another.
    pub const fn offset(&self) -> usize {
        match *self {
            Self::Ragged(length) => length - length % 4,
            Self::UnknownEncoding { offset, .. }
            | Self::Truncated(offset)
            | Self::Escapes(offset)
            | Self::Misaligned(offset) => offset,
        }
    }

    /// What is wrong, without where: one text for each kind.
    pub const fn reason(&self) -> &'static str {
        match self {
            Self::Ragged(_) => "the code is not whole dwords",
            Self::UnknownEncoding { .. } => "no RDNA2 encoding",
            Self::Truncated(_) => "the code ends inside an instruction",
            Self::Escapes(_) => "a branch leaves the code",
            Self::Misaligned(_) => "a branch lands inside an instruction",
        }
    }
}

/// `count` bits of `word` from bit `low`.
pub(crate) const fn bits(word: u32, low: u32, count: u32) -> u32 {
    (word >> low) & ((1 << count) - 1)
}

/// At most eight [`bits`] of `word` from bit `low`.
pub(crate) fn byte(word: u32, low: u32, count: u32) -> u8 {
    u8::try_from(bits(word, low, count)).unwrap_or(u8::MAX)
}

/// At most sixteen [`bits`] of `word` from bit `low`.
pub(crate) fn half(word: u32, low: u32, count: u32) -> u16 {
    u16::try_from(bits(word, low, count)).unwrap_or(u16::MAX)
}

/// One instruction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Instruction {
    /// Where it starts, in bytes from the program's start.
    pub offset: u32,
    /// Its encoding.
    pub encoding: Encoding,
    /// Its opcode within the encoding.
    pub opcode: u16,
    /// Its dwords, literal and extra dwords included; `len` of them hold it.
    pub words: [u32; LONGEST],
    /// How many of `words` it takes.
    pub len: u8,
}

impl Instruction {
    /// Its dwords.
    pub fn words(&self) -> &[u32] {
        self.words.get(..usize::from(self.len)).unwrap_or(&[])
    }

    /// Its last dword: the literal, when a source field names one.
    pub fn literal(&self) -> u32 {
        self.words().last().copied().unwrap_or(0)
    }

    /// Its opcode, if RDNA2 has it.
    pub fn op(&self) -> Option<&'static Op> {
        if self.encoding == Encoding::Exp {
            return Some(&EXPORT);
        }
        self.encoding
            .table()
            .get(usize::from(self.opcode))
            .and_then(Option::as_ref)
    }

    /// Its opcode's name, or `unknown`.
    pub fn name(&self) -> &'static str {
        self.op().map_or("unknown", |op| op.name)
    }

    /// The offset of the next instruction.
    pub fn next(&self) -> usize {
        self.offset as usize + 4 * usize::from(self.len)
    }

    /// A branch's target: the next instruction plus the signed dword
    /// offset in its immediate.
    pub fn branch_target(&self) -> isize {
        let delta = isize::from(half(self.words[0], 0, 16).cast_signed());
        self.next().cast_signed() + 4 * delta
    }

    /// Where execution goes after it.
    pub fn flow(&self) -> Flow {
        let name = self.name();
        match self.encoding {
            Encoding::Sopp => match name {
                "s_endpgm" | "s_endpgm_saved" | "s_endpgm_ordered_ps_done" | "s_code_end" => {
                    Flow::Stop
                }
                "s_branch" => Flow::Jump(self.branch_target()),
                _ if name.starts_with("s_cbranch_") => Flow::Branch(self.branch_target()),
                _ => Flow::Next,
            },
            Encoding::Sopk if name == "s_call_b64" => Flow::Branch(self.branch_target()),
            Encoding::Sop1 if matches!(name, "s_setpc_b64" | "s_rfe_b64") => Flow::Stop,
            _ => Flow::Next,
        }
    }
}

/// The source field value of a literal dword.
const LITERAL_FIELD: u8 = 255;

/// The source field value of the inline integer 0.
const ZERO_FIELD: u8 = 128;

/// The code offset a far jump goes to, for `sequence` ending in the
/// `s_setpc_b64`; `None` for other sequences. Where a branch's offset cannot
/// reach, the console's compiler jumps by `s_getpc_b64` into a pair, a
/// literal added to it by `s_add_u32` and `s_addc_u32` of zero, or taken
/// from it by `s_sub_u32` and `s_subb_u32` of zero, then `s_setpc_b64` of
/// the pair, back to back. `s_getpc_b64` gives the next instruction's
/// address, so the target is that offset plus or minus the literal.
pub fn far_jump(sequence: &[Instruction]) -> Option<isize> {
    let [getpc, low, high, setpc] = sequence else {
        return None;
    };
    let subtract = match (low.name(), high.name()) {
        ("s_add_u32", "s_addc_u32") => false,
        ("s_sub_u32", "s_subb_u32") => true,
        _ => return None,
    };
    let back_to_back = [(getpc, low), (low, high), (high, setpc)]
        .iter()
        .all(|(first, second)| first.next() == second.offset as usize);
    if getpc.name() != "s_getpc_b64" || setpc.name() != "s_setpc_b64" || !back_to_back {
        return None;
    }
    let pair = byte(getpc.words[0], 16, 7);
    let fields = |instruction: &Instruction| {
        let word = instruction.words[0];
        (byte(word, 16, 7), byte(word, 0, 8), byte(word, 8, 8))
    };
    let (low_to, low_first, low_second) = fields(low);
    let (high_to, high_first, high_second) = fields(high);
    let next = pair.wrapping_add(1);
    let low_fits = low_to == pair
        && ((low_first, low_second) == (pair, LITERAL_FIELD)
            || (!subtract && (low_first, low_second) == (LITERAL_FIELD, pair)));
    let high_fits = high_to == next
        && ((high_first, high_second) == (next, ZERO_FIELD)
            || (!subtract && (high_first, high_second) == (ZERO_FIELD, next)));
    if !low_fits || !high_fits || byte(setpc.words[0], 0, 8) != pair {
        return None;
    }
    let start = getpc.next().cast_signed();
    let distance = isize::try_from(low.literal()).ok()?;
    Some(if subtract {
        start - distance
    } else {
        start + distance
    })
}

/// Where execution goes after instruction `at` of `instructions`, which are
/// in offset order: where it says, or a far jump's target.
pub fn flow_in(instructions: &[Instruction], at: usize) -> Flow {
    let Some(instruction) = instructions.get(at) else {
        return Flow::Stop;
    };
    let flow = instruction.flow();
    if flow != Flow::Stop {
        return flow;
    }
    at.checked_sub(3)
        .and_then(|first| instructions.get(first..=at))
        .and_then(far_jump)
        .map_or(flow, Flow::Jump)
}

/// Where execution goes after an instruction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flow {
    /// To the next.
    Next,
    /// Nowhere the code says: the program ends or jumps by register.
    Stop,
    /// To the target only.
    Jump(isize),
    /// To the target or the next.
    Branch(isize),
}

/// The scalar operand field value of a 32-bit literal that follows.
const LITERAL: u32 = 255;

/// The vector source 0 field values that mean an extra dword follows: DPP8,
/// DPP8 with fetch-inactive, SDWA and DPP16.
const EXTRA_DWORD: [u32; 4] = [233, 234, 249, 250];

/// Opcodes of the short vector encoding that always carry a 32-bit constant.
const WITH_CONSTANT: [&str; 6] = [
    "v_madmk_f32",
    "v_madak_f32",
    "v_fmamk_f32",
    "v_fmaak_f32",
    "v_fmamk_f16",
    "v_fmaak_f16",
];

/// The dwords an instruction takes: one, and one more when a source field
/// among `fields` names a literal.
fn with_literal(fields: &[u32]) -> usize {
    1 + usize::from(fields.contains(&LITERAL))
}

/// The encoding, opcode and length in dwords of a short vector instruction.
fn classify_vector(word: u32) -> (Encoding, u16, usize) {
    let source = bits(word, 0, 9);
    let extra = usize::from(source == LITERAL || EXTRA_DWORD.contains(&source));
    let (encoding, opcode) = match bits(word, 25, 7) {
        0x3F => (Encoding::Vop1, half(word, 9, 8)),
        0x3E => (Encoding::Vopc, half(word, 17, 8)),
        _ => (Encoding::Vop2, half(word, 25, 6)),
    };
    let constant = encoding == Encoding::Vop2
        && opcodes::VOP2
            .get(usize::from(opcode))
            .and_then(Option::as_ref)
            .is_some_and(|op| WITH_CONSTANT.contains(&op.name));
    (encoding, opcode, 1 + usize::from(constant).max(extra))
}

/// The encoding, opcode and length in dwords of a scalar ALU instruction.
fn classify_scalar(word: u32) -> (Encoding, u16, usize) {
    let sources = [bits(word, 0, 8), bits(word, 8, 8)];
    match bits(word, 23, 9) {
        0x17D => (
            Encoding::Sop1,
            half(word, 8, 8),
            with_literal(&sources[..1]),
        ),
        0x17E => (Encoding::Sopc, half(word, 16, 7), with_literal(&sources)),
        0x17F => (Encoding::Sopp, half(word, 16, 7), 1),
        _ if bits(word, 28, 4) == 0b1011 => {
            let opcode = half(word, 23, 5);
            let constant = opcodes::SOPK
                .get(usize::from(opcode))
                .and_then(Option::as_ref)
                .is_some_and(|op| op.name == "s_setreg_imm32_b32");
            (Encoding::Sopk, opcode, 1 + usize::from(constant))
        }
        _ => (Encoding::Sop2, half(word, 23, 7), with_literal(&sources)),
    }
}

/// The encoding, opcode and length in dwords of the instruction whose first
/// dword is `word`, `second` its next dword if any.
fn classify(
    word: u32,
    second: Option<u32>,
    offset: usize,
) -> Result<(Encoding, u16, usize), IsaError> {
    if bits(word, 31, 1) == 0 {
        return Ok(classify_vector(word));
    }
    if bits(word, 30, 2) == 0b10 {
        return Ok(classify_scalar(word));
    }
    let unknown = IsaError::UnknownEncoding { offset, word };
    let next_word = || second.ok_or(IsaError::Truncated(offset));
    let long = |sources: u32| {
        1 + with_literal(&[
            bits(sources, 0, 9),
            bits(sources, 9, 9),
            bits(sources, 18, 9),
        ])
    };
    Ok(match bits(word, 26, 6) {
        0x32 => (Encoding::Vintrp, half(word, 16, 2), 1),
        0x33 => (Encoding::Vop3p, half(word, 16, 7), long(next_word()?)),
        0x35 => (Encoding::Vop3, half(word, 16, 10), long(next_word()?)),
        0x36 => (Encoding::Ds, half(word, 18, 8), 2),
        0x37 => {
            let encoding = match bits(word, 14, 2) {
                0 => Encoding::Flat,
                1 => Encoding::Scratch,
                2 => Encoding::Global,
                _ => return Err(unknown),
            };
            (encoding, half(word, 18, 7), 2)
        }
        0x38 => (
            Encoding::Mubuf,
            half(word, 18, 7) | half(word, 25, 1) << 7,
            2,
        ),
        0x3A => (
            Encoding::Mtbuf,
            half(word, 16, 3) | half(next_word()?, 21, 1) << 3,
            2,
        ),
        0x3C => (
            Encoding::Mimg,
            half(word, 18, 7) | half(word, 0, 1) << 7,
            2 + bits(word, 1, 2) as usize,
        ),
        0x3D => (Encoding::Smem, half(word, 18, 8), 2),
        0x3E => (Encoding::Exp, 0, 2),
        _ => return Err(unknown),
    })
}

/// The instruction at byte `offset` of `code`.
///
/// # Errors
///
/// Returns [`IsaError::UnknownEncoding`] for a first dword no RDNA2
/// encoding has, and [`IsaError::Truncated`] when the instruction runs past
/// the code.
pub fn instruction(code: &[u8], offset: usize) -> Result<Instruction, IsaError> {
    let dword = |index: usize| -> Option<u32> {
        let at = offset.checked_add(index * 4)?;
        let bytes = code.get(at..at.checked_add(4)?)?;
        Some(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    };
    let word = dword(0).ok_or(IsaError::Truncated(offset))?;
    let (encoding, opcode, len) = classify(word, dword(1), offset)?;
    let mut words = [0; LONGEST];
    for (index, slot) in words.iter_mut().enumerate().take(len) {
        *slot = dword(index).ok_or(IsaError::Truncated(offset))?;
    }
    Ok(Instruction {
        offset: u32::try_from(offset).map_err(|_| IsaError::Truncated(offset))?,
        encoding,
        opcode,
        words,
        len: u8::try_from(len).unwrap_or(0),
    })
}

/// Every instruction reachable from the start of `code`, by offset.
///
/// # Errors
///
/// Returns an [`IsaError`] when the code is not whole dwords, holds an
/// instruction no RDNA2 encoding has, runs out mid-instruction, or a branch
/// leaves the code or lands inside an instruction.
pub fn decode(code: &[u8]) -> Result<Vec<Instruction>, IsaError> {
    if !code.len().is_multiple_of(4) {
        return Err(IsaError::Ragged(code.len()));
    }
    let target = |at: isize, from: usize| -> Result<usize, IsaError> {
        usize::try_from(at)
            .ok()
            .filter(|&at| at < code.len())
            .ok_or(IsaError::Escapes(from))
    };
    let mut found: BTreeMap<usize, Instruction> = BTreeMap::new();
    let mut pending = vec![0_usize];
    loop {
        while let Some(mut offset) = pending.pop() {
            while offset < code.len() && !found.contains_key(&offset) {
                let decoded = instruction(code, offset)?;
                let next = decoded.next();
                found.insert(offset, decoded);
                let flow = match decoded.flow() {
                    Flow::Stop => {
                        let mut sequence: Vec<Instruction> = found
                            .range(..=offset)
                            .rev()
                            .take(4)
                            .map(|(_, found)| *found)
                            .collect();
                        sequence.reverse();
                        far_jump(&sequence).map_or(Flow::Stop, Flow::Jump)
                    }
                    flow => flow,
                };
                match flow {
                    Flow::Next => offset = next,
                    Flow::Stop => break,
                    Flow::Jump(at) => offset = target(at, offset)?,
                    Flow::Branch(at) => {
                        pending.push(target(at, offset)?);
                        offset = next;
                    }
                }
            }
        }
        let list: Vec<Instruction> = found.values().copied().collect();
        for at in 0..list.len() {
            if let (Flow::Jump(to), Flow::Stop) = (flow_in(&list, at), list[at].flow()) {
                let to = target(to, list[at].offset as usize)?;
                if !found.contains_key(&to) {
                    pending.push(to);
                }
            }
        }
        if pending.is_empty() {
            break;
        }
    }
    let list: Vec<Instruction> = found.into_values().collect();
    if let Some(pair) = list
        .windows(2)
        .find(|pair| pair[0].next() > pair[1].offset as usize)
    {
        return Err(IsaError::Misaligned(pair[1].offset as usize));
    }
    Ok(list)
}

#[cfg(test)]
mod tests {
    use super::{Encoding, IsaError, decode, instruction};

    /// `words` as code bytes.
    pub(super) fn code(words: &[u32]) -> Vec<u8> {
        words.iter().flat_map(|word| word.to_le_bytes()).collect()
    }

    /// Encodings, opcodes and lengths, literals and extra dwords included.
    #[test]
    fn classifies() {
        let cases: [(&[u32], Encoding, &str, u8); 8] = [
            (&[0xBF81_0000], Encoding::Sopp, "s_endpgm", 1),
            (&[0x8000_FF00, 0x3F80_0000], Encoding::Sop2, "s_add_u32", 2),
            (&[0x0600_0302], Encoding::Vop2, "v_add_f32", 1),
            (&[0x7E00_0200], Encoding::Vop1, "v_mov_b32", 1),
            (&[0xD508_0000, 0x0002_0501], Encoding::Vop3, "v_mul_f32", 2),
            (
                &[0xD508_0000, 0x0001_FEFF, 0x4000_0000],
                Encoding::Vop3,
                "v_mul_f32",
                3,
            ),
            (
                &[0xF400_0000, 0xFA00_0000],
                Encoding::Smem,
                "s_load_dword",
                2,
            ),
            (&[0xF800_080F, 0x0302_0100], Encoding::Exp, "exp", 2),
        ];
        for (words, encoding, name, len) in cases {
            let decoded = instruction(&code(words), 0).unwrap();
            assert_eq!(
                (decoded.encoding, decoded.name(), decoded.len),
                (encoding, name, len),
                "{words:x?}"
            );
        }
    }

    /// Control flow is followed: data after the end is not decoded, and
    /// both sides of a branch are.
    #[test]
    fn follows_branches() {
        let words = [0xBF88_0001, 0x7E00_0200, 0xBF81_0000, 0xFFFF_FFFF];
        let decoded = decode(&code(&words)).unwrap();
        let names: Vec<&str> = decoded.iter().map(super::Instruction::name).collect();
        assert_eq!(names, ["s_cbranch_execz", "v_mov_b32", "s_endpgm"]);
        assert_eq!(decode(&code(&[0xBF82_0005])), Err(IsaError::Escapes(0)));
        assert_eq!(decode(&[0, 0]), Err(IsaError::Ragged(2)));
    }
}
