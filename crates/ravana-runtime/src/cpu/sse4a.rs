//! AMD's SSE4a instructions, which other processors fault on. `EXTRQ` and
//! `INSERTQ` take a bit field out of an XMM register's low quadword or put
//! one into it, the field's length and index given as immediates or in a
//! register; `MOVNTSS` and `MOVNTSD` store a register's low single or double
//! past the caches.
//!
//! A field's length and index are six bits each, and a length of 0 is 64.
//! Where AMD leaves the result undefined it is what AMD's processors give: a
//! field that runs past bit 63 is cut there, and the destination's upper
//! quadword is cleared. Bits above 127 are kept, as by every instruction
//! without a VEX prefix.

use std::fmt;

use windows::Win32::System::Diagnostics::Debug::CONTEXT;

use super::register;

/// Where an instruction's field length and index are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Field {
    /// In its immediates: the length, then the index.
    Immediate(u8, u8),
    /// In bits 5:0 and 13:8 of a quadword of its source register: the low
    /// quadword for `EXTRQ`, the high one for `INSERTQ`.
    Register,
}

/// What a memory operand's address starts from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Base {
    /// Nothing: the displacement is the address.
    None,
    /// A general register, by number.
    Register(u8),
    /// The address of the next instruction.
    Next,
}

/// A memory operand: its base, plus its index shifted by its scale, plus
/// its displacement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Memory {
    /// What the address starts from.
    pub(super) base: Base,
    /// The index register's number, if any.
    pub(super) index: Option<u8>,
    /// How far the index is shifted: 0 to 3.
    pub(super) scale: u8,
    /// The displacement.
    pub(super) displacement: i32,
    /// Whether the address is cut to 32 bits, after an address-size prefix.
    pub(super) narrow: bool,
}

/// An SSE4a instruction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Sse4a {
    /// `EXTRQ`: the field of `dest`'s low quadword moved down to bit 0, the
    /// bits above it cleared.
    Extract {
        /// The register changed.
        dest: u8,
        /// The register holding the field in the register form; `dest` in
        /// the immediate form.
        source: u8,
        /// Where the field's length and index are.
        field: Field,
    },
    /// `INSERTQ`: the low bits of `source` put into the field of `dest`'s
    /// low quadword.
    Insert {
        /// The register changed.
        dest: u8,
        /// The register the bits come from, which holds the field in the
        /// register form.
        source: u8,
        /// Where the field's length and index are.
        field: Field,
    },
    /// `MOVNTSS` or `MOVNTSD`: the low `bytes` bytes of `source` stored at
    /// `address`.
    Store {
        /// The register stored.
        source: u8,
        /// Bytes stored: 4 or 8.
        bytes: u8,
        /// Where.
        address: Memory,
    },
}

impl fmt::Display for Sse4a {
    /// The instruction as assembly.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::Extract {
                dest,
                field: Field::Immediate(length, index),
                ..
            } => write!(formatter, "EXTRQ xmm{dest}, {length}, {index}"),
            Self::Extract {
                dest,
                source,
                field: Field::Register,
            } => write!(formatter, "EXTRQ xmm{dest}, xmm{source}"),
            Self::Insert {
                dest,
                source,
                field: Field::Immediate(length, index),
            } => write!(
                formatter,
                "INSERTQ xmm{dest}, xmm{source}, {length}, {index}"
            ),
            Self::Insert {
                dest,
                source,
                field: Field::Register,
            } => write!(formatter, "INSERTQ xmm{dest}, xmm{source}"),
            Self::Store {
                source, bytes: 4, ..
            } => write!(formatter, "MOVNTSS [memory], xmm{source}"),
            Self::Store { source, .. } => write!(formatter, "MOVNTSD [memory], xmm{source}"),
        }
    }
}

/// The longest instruction the processor runs.
const LONGEST: usize = 15;

/// Decodes the SSE4a instruction at the start of `code`, with its length;
/// `None` for any other instruction, for forms the processor refuses too
/// (a lock prefix, a memory operand where registers belong), and for stores
/// through the `FS` or `GS` segment.
///
/// Prefixes are taken as AMD's processors take them: of `F2` and `F3` the
/// last decides, `66` counts only without either, and a REX prefix counts
/// only right before the opcode.
pub(super) fn decode(code: &[u8; 16]) -> Option<(Sse4a, u8)> {
    let mut at = 0;
    let (mut repeat, mut operand, mut narrow, mut segment, mut rex) =
        (None, false, false, false, 0);
    while let Some(&byte) = code.get(at) {
        match byte {
            0x66 => operand = true,
            0x67 => narrow = true,
            0xF2 | 0xF3 => repeat = Some(byte),
            0x64 | 0x65 => segment = true,
            0x26 | 0x2E | 0x36 | 0x3E | 0x40..=0x4F => {}
            _ => break,
        }
        rex = if byte & 0xF0 == 0x40 { byte } else { 0 };
        at += 1;
    }
    if code.get(at) != Some(&0x0F) {
        return None;
    }
    let opcode = *code.get(at + 1)?;
    let modrm = *code.get(at + 2)?;
    let registers = modrm >> 6 == 3;
    let reg = ((modrm >> 3) & 7) | ((rex & 4) << 1);
    let rm = (modrm & 7) | ((rex & 1) << 3);
    let after = at + 3;
    let immediates = || Some(Field::Immediate(*code.get(after)?, *code.get(after + 1)?));
    let (instruction, length) = match (repeat.or(operand.then_some(0x66)), opcode) {
        (Some(0x66), 0x78) if registers && modrm & 0x38 == 0 => (
            Sse4a::Extract {
                dest: rm,
                source: rm,
                field: immediates()?,
            },
            after + 2,
        ),
        (Some(0xF2), 0x78) if registers => (
            Sse4a::Insert {
                dest: reg,
                source: rm,
                field: immediates()?,
            },
            after + 2,
        ),
        (Some(0x66), 0x79) if registers => (
            Sse4a::Extract {
                dest: reg,
                source: rm,
                field: Field::Register,
            },
            after,
        ),
        (Some(0xF2), 0x79) if registers => (
            Sse4a::Insert {
                dest: reg,
                source: rm,
                field: Field::Register,
            },
            after,
        ),
        (Some(prefix @ (0xF2 | 0xF3)), 0x2B) if !registers && !segment => {
            let (address, end) = memory(code, at + 2, rex, narrow)?;
            let bytes = if prefix == 0xF3 { 4 } else { 8 };
            (
                Sse4a::Store {
                    source: reg,
                    bytes,
                    address,
                },
                end,
            )
        }
        _ => return None,
    };
    if length > LONGEST {
        return None;
    }
    Some((instruction, u8::try_from(length).ok()?))
}

/// The memory operand whose `ModRM` byte is `code[at]`, under the REX prefix
/// `rex`, with the offset just past it.
fn memory(code: &[u8; 16], at: usize, rex: u8, narrow: bool) -> Option<(Memory, usize)> {
    let modrm = *code.get(at)?;
    let mode = modrm >> 6;
    let mut next = at + 1;
    let (mut index, mut scale) = (None, 0);
    let base = if modrm & 7 == 4 {
        let sib = *code.get(next)?;
        next += 1;
        scale = sib >> 6;
        let number = ((sib >> 3) & 7) | ((rex & 2) << 2);
        index = (number != 4).then_some(number);
        if mode == 0 && sib & 7 == 5 {
            Base::None
        } else {
            Base::Register((sib & 7) | ((rex & 1) << 3))
        }
    } else if mode == 0 && modrm & 7 == 5 {
        Base::Next
    } else {
        Base::Register((modrm & 7) | ((rex & 1) << 3))
    };
    let displacement = if mode == 1 {
        let byte = *code.get(next)?;
        next += 1;
        i32::from(byte.cast_signed())
    } else if mode == 2 || !matches!(base, Base::Register(_)) {
        let bytes = code.get(next..next + 4)?;
        next += 4;
        i32::from_le_bytes(bytes.try_into().ok()?)
    } else {
        0
    };
    let address = Memory {
        base,
        index,
        scale,
        displacement,
        narrow,
    };
    Some((address, next))
}

/// Ones in the low bits of a field `length` long; a length of 0 is 64, and
/// only the length's low six bits count.
const fn ones(length: u8) -> u64 {
    match length & 63 {
        0 => u64::MAX,
        bits => (1 << bits) - 1,
    }
}

/// `EXTRQ`'s low quadword: the `length` bits of `value` from bit `index`
/// on, moved down to bit 0.
pub(super) const fn extract(value: u64, length: u8, index: u8) -> u64 {
    (value >> (index & 63)) & ones(length)
}

/// `INSERTQ`'s low quadword: `dest` with the `length` bits from bit `index`
/// on replaced by the low bits of `source`.
pub(super) const fn insert(dest: u64, source: u64, length: u8, index: u8) -> u64 {
    let index = index & 63;
    let field = ones(length) << index;
    (dest & !field) | ((source << index) & field)
}

/// The field length and index in bits 5:0 and 13:8 of `quadword`.
const fn fields(quadword: u64) -> (u8, u8) {
    let bytes = quadword.to_le_bytes();
    (bytes[0] & 63, bytes[1] & 63)
}

/// The low and high quadwords of XMM register `number` in `context`.
pub(super) fn xmm(context: &CONTEXT, number: u8) -> (u64, u64) {
    let registers = unsafe { &context.Anonymous.FltSave.XmmRegisters };
    let register = registers[usize::from(number & 15)];
    (register.Low, register.High.cast_unsigned())
}

/// Sets the low quadword of XMM register `number` in `context` to `low`
/// and clears its high one.
fn set_low(context: &mut CONTEXT, number: u8, low: u64) {
    let registers = unsafe { &mut context.Anonymous.FltSave.XmmRegisters };
    let register = &mut registers[usize::from(number & 15)];
    register.Low = low;
    register.High = 0;
}

/// The address `memory` names in `context`, `next` being the address of
/// the instruction after it.
pub(super) fn address(memory: Memory, context: &CONTEXT, next: u64) -> u64 {
    let base = match memory.base {
        Base::None => 0,
        Base::Register(number) => register(context, number),
        Base::Next => next,
    };
    let index = memory
        .index
        .map_or(0, |number| register(context, number) << memory.scale);
    let sum = base
        .wrapping_add(index)
        .wrapping_add_signed(i64::from(memory.displacement));
    if memory.narrow {
        sum & 0xFFFF_FFFF
    } else {
        sum
    }
}

/// Does `instruction`'s work on `context`'s registers, `next` being the
/// address of the instruction after it.
///
/// # Safety
///
/// A store writes where the game's registers say, as the game's own
/// instruction would; a fault there is the game's.
pub(super) unsafe fn run(instruction: Sse4a, context: &mut CONTEXT, next: u64) {
    match instruction {
        Sse4a::Extract {
            dest,
            source,
            field,
        } => {
            let (length, index) = match field {
                Field::Immediate(length, index) => (length, index),
                Field::Register => fields(xmm(context, source).0),
            };
            let value = extract(xmm(context, dest).0, length, index);
            set_low(context, dest, value);
        }
        Sse4a::Insert {
            dest,
            source,
            field,
        } => {
            let (low, high) = xmm(context, source);
            let (length, index) = match field {
                Field::Immediate(length, index) => (length, index),
                Field::Register => fields(high),
            };
            let value = insert(xmm(context, dest).0, low, length, index);
            set_low(context, dest, value);
        }
        Sse4a::Store {
            source,
            bytes,
            address: memory,
        } => {
            let target = address(memory, context, next);
            let value = xmm(context, source).0;
            if bytes == 4 {
                let [a, b, c, d, ..] = value.to_le_bytes();
                let word = u32::from_le_bytes([a, b, c, d]);
                unsafe { (target as *mut u32).write_unaligned(word) };
            } else {
                unsafe { (target as *mut u64).write_unaligned(value) };
            }
        }
    }
}

/// `lea rsp, [rsp - 16]`, which leaves the flags alone.
const LOWER_STACK: [u8; 5] = [0x48, 0x8D, 0x64, 0x24, 0xF0];

/// `lea rsp, [rsp + 16]`.
const RAISE_STACK: [u8; 5] = [0x48, 0x8D, 0x64, 0x24, 0x10];

/// `lea rsp, [rsp - 64]`.
const LOWER_STACK_FOUR: [u8; 5] = [0x48, 0x8D, 0x64, 0x24, 0xC0];

/// `lea rsp, [rsp + 64]`.
const RAISE_STACK_FOUR: [u8; 5] = [0x48, 0x8D, 0x64, 0x24, 0x40];

/// The six bits of a field's length or index.
const SIX_BITS: u64 = 63;

/// The bytes of a trampoline at `at` that does `instruction`'s work with
/// SSE2 and jumps on to `next`, keeping the flags and every other register;
/// `None` for an instruction without one (`EXTRQ`'s register form and the
/// stores, which are left to the handler) or a jump out of reach.
///
/// Its instructions are legacy SSE, as the instruction's own, so bits above
/// 127 are kept. `INSERTQ` borrows XMM registers, a third one, or four for
/// its register form, kept on the stack meanwhile; the masks follow the
/// code, 16-byte aligned for `pand`, as the trampoline itself must be.
pub(super) fn trampoline(instruction: Sse4a, at: u64, next: u64) -> Option<Vec<u8>> {
    let mut code = Vec::with_capacity(128);
    let mut masks = Vec::new();
    match instruction {
        Sse4a::Extract {
            dest,
            field: Field::Immediate(length, index),
            ..
        } => {
            if index & 63 != 0 {
                encode(&mut code, 0x66, 0x73, 3, 2, dest);
                code.push(index & 63);
            }
            mask(&mut code, &mut masks, dest, ones(length));
        }
        Sse4a::Insert {
            dest,
            source,
            field: Field::Immediate(length, index),
        } => {
            let spare = (0..16).find(|&number| number != dest && number != source)?;
            code.extend(LOWER_STACK);
            encode(&mut code, 0xF3, 0x7F, 0, spare, 4);
            code.push(0x24);
            encode(&mut code, 0x66, 0x6F, 3, spare, source);
            mask(&mut code, &mut masks, spare, ones(length));
            if index & 63 != 0 {
                encode(&mut code, 0x66, 0x73, 3, 6, spare);
                code.push(index & 63);
            }
            mask(&mut code, &mut masks, dest, !(ones(length) << (index & 63)));
            encode(&mut code, 0x66, 0xEB, 3, dest, spare);
            encode(&mut code, 0xF3, 0x6F, 0, spare, 4);
            code.push(0x24);
            code.extend(RAISE_STACK);
        }
        Sse4a::Insert {
            dest,
            source,
            field: Field::Register,
        } => insert_by_register(&mut code, &mut masks, dest, source)?,
        _ => return None,
    }
    let end = at.checked_add(u64::try_from(code.len() + 5).ok()?)?;
    let jump = i32::try_from(i128::from(next) - i128::from(end)).ok()?;
    code.push(0xE9);
    code.extend(jump.to_le_bytes());
    let pool = code.len().next_multiple_of(16);
    code.resize(pool, 0xCC);
    for (number, &(end, value)) in masks.iter().enumerate() {
        let displacement = i32::try_from(pool + 16 * number - end).ok()?;
        code.get_mut(end - 4..end)?
            .copy_from_slice(&displacement.to_le_bytes());
        code.extend(value.to_le_bytes());
        code.extend(0_u64.to_le_bytes());
    }
    Some(code)
}

/// Appends `prefix`, a REX prefix when `reg` or `rm` is above 7, `0F`,
/// `op` and a `ModRM` byte of `mode`, `reg` and `rm`.
fn encode(code: &mut Vec<u8>, prefix: u8, op: u8, mode: u8, reg: u8, rm: u8) {
    code.push(prefix);
    let rex = 0x40 | ((reg & 8) >> 1) | ((rm & 8) >> 3);
    if rex != 0x40 {
        code.push(rex);
    }
    code.extend([0x0F, op, (mode << 6) | ((reg & 7) << 3) | (rm & 7)]);
}

/// Appends `pand xmm(register), [rip + mask]`, noting where its
/// displacement ends and the mask `value`, which goes after the code.
fn mask(code: &mut Vec<u8>, masks: &mut Vec<(usize, u64)>, register: u8, value: u64) {
    encode(code, 0x66, 0xDB, 0, register, 5);
    code.extend([0; 4]);
    masks.push((code.len(), value));
}

/// Appends `movdqu [rsp + at], xmm(register)` (`op` 0x7F) or the load back
/// (`op` 0x6F).
fn stack_slot(code: &mut Vec<u8>, op: u8, register: u8, at: u8) {
    encode(code, 0xF3, op, 1, register, 4);
    code.extend([0x24, at]);
}

/// Appends `INSERTQ`'s register form, `dest` taking the field of `source`:
/// the length and index are read from bits 5:0 and 13:8 of `source`'s
/// high quadword, the length's ones are all ones shifted up and back down
/// by 64 less the length, and the field and the source's bits are shifted
/// up to the index, which a length of 0 leaves at all 64 bits. Four other
/// XMM registers are borrowed, kept on the stack meanwhile; `None` only
/// when four are not free, which they always are.
fn insert_by_register(
    code: &mut Vec<u8>,
    masks: &mut Vec<(usize, u64)>,
    dest: u8,
    source: u8,
) -> Option<()> {
    let mut free = (0..16).filter(|&number| number != dest && number != source);
    let borrowed = [free.next()?, free.next()?, free.next()?, free.next()?];
    let [bits, index, count, field] = borrowed;
    code.extend(LOWER_STACK_FOUR);
    for (&register, at) in borrowed.iter().zip((0_u8..).step_by(16)) {
        stack_slot(code, 0x7F, register, at);
    }
    encode(code, 0x66, 0x6F, 3, bits, source);
    encode(code, 0x66, 0x73, 3, 3, bits);
    code.push(8);
    encode(code, 0x66, 0x6F, 3, index, bits);
    encode(code, 0x66, 0x73, 3, 2, index);
    code.push(8);
    mask(code, masks, index, SIX_BITS);
    mask(code, masks, bits, SIX_BITS);
    encode(code, 0x66, 0xEF, 3, count, count);
    encode(code, 0x66, 0xFB, 3, count, bits);
    mask(code, masks, count, SIX_BITS);
    encode(code, 0x66, 0x76, 3, field, field);
    encode(code, 0x66, 0xF3, 3, field, count);
    encode(code, 0x66, 0xD3, 3, field, count);
    encode(code, 0x66, 0xF3, 3, field, index);
    encode(code, 0xF3, 0x7E, 3, bits, source);
    encode(code, 0x66, 0xF3, 3, bits, count);
    encode(code, 0x66, 0xD3, 3, bits, count);
    encode(code, 0x66, 0xF3, 3, bits, index);
    encode(code, 0x66, 0xDF, 3, field, dest);
    encode(code, 0x66, 0xEB, 3, field, bits);
    encode(code, 0xF3, 0x7E, 3, dest, field);
    for (&register, at) in borrowed.iter().zip((0_u8..).step_by(16)) {
        stack_slot(code, 0x6F, register, at);
    }
    code.extend(RAISE_STACK_FOUR);
    Some(())
}

#[cfg(test)]
mod tests;
