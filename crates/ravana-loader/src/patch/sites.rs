//! Write sites (`RAVANA_WRITE_SITES=<file>`). The title's threads raise
//! flags in their objects at every use, and where those objects lie in
//! memory whose copies are tracked, each such write is a fault on a guarded
//! page for a byte that stays as it was. A rewritten site looks first and
//! writes only when the bytes would change: a jump to a stub that compares
//! and runs the original instruction only on its writing path. The sites
//! come from a file the write tracking fills while the title runs; nothing
//! of the title's code is kept.

/// The bytes of the jump a site becomes.
pub const JUMP: usize = 5;

/// The REX prefix's W bit.
const REX_W: u8 = 8;

/// The REX prefix's R bit.
const REX_R: u8 = 4;

/// The REX prefix's X bit.
const REX_X: u8 = 2;

/// The REX prefix's B bit.
const REX_B: u8 = 1;

/// `rcx`'s register number.
const RCX: u8 = 1;

/// `rsp`'s register number.
const RSP: u8 = 4;

/// The offsets of the sites `text` lists for the image named `image` (case
/// ignored) of `size` bytes, in the file's order. A line is an image's file
/// name and a hex offset, with or without `0x`; lines without both words,
/// with a bad number, for another image, closer than 16 bytes to the
/// image's end, or repeating an offset are skipped.
pub fn sites(text: &str, image: &str, size: u64) -> Vec<u64> {
    let mut offsets = Vec::new();
    for line in text.lines() {
        let mut words = line.split_whitespace();
        let (Some(name), Some(number), None) = (words.next(), words.next(), words.next()) else {
            continue;
        };
        if !name.eq_ignore_ascii_case(image) {
            continue;
        }
        let digits = number
            .strip_prefix("0x")
            .or_else(|| number.strip_prefix("0X"))
            .unwrap_or(number);
        let Ok(offset) = u64::from_str_radix(digits, 16) else {
            continue;
        };
        if offset.saturating_add(16) > size || offsets.contains(&offset) {
            continue;
        }
        offsets.push(offset);
    }
    offsets
}

/// A memory operand as encoded: `ModRM`'s mod and rm fields, then the SIB
/// byte and displacement bytes as they are.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Operand {
    /// `ModRM`'s mod field.
    mode: u8,
    /// `ModRM`'s rm field.
    rm: u8,
    /// The SIB byte, if any, and the displacement.
    rest: Vec<u8>,
}

impl Operand {
    /// The `ModRM` byte with `reg` in its reg field, then the SIB byte and
    /// displacement.
    fn with_reg(&self, reg: u8) -> Vec<u8> {
        let mut bytes = vec![(self.mode << 6) | ((reg & 7) << 3) | self.rm];
        bytes.extend(&self.rest);
        bytes
    }

    /// The bytes `ModRM`, SIB and displacement take.
    fn length(&self) -> usize {
        1 + self.rest.len()
    }
}

/// The memory operand whose `ModRM` byte starts `bytes`, and `ModRM`'s reg
/// field, when it addresses memory through a base or index register: no
/// register operand, no address relative to the next instruction, no `rsp`
/// base (without REX.B),
/// no SIB form without a base.
fn operand(bytes: &[u8], rex_b: bool) -> Option<(Operand, u8)> {
    let modrm = *bytes.first()?;
    let (mode, reg, rm) = (modrm >> 6, (modrm >> 3) & 7, modrm & 7);
    if mode == 3 || (mode == 0 && rm == 5) {
        return None;
    }
    let mut rest = Vec::new();
    let mut at = 1;
    if rm == 4 {
        let sib = *bytes.get(1)?;
        let base = sib & 7;
        if (base == 4 && !rex_b) || (mode == 0 && base == 5) {
            return None;
        }
        rest.push(sib);
        at = 2;
    }
    let displacement = match mode {
        1 => 1,
        2 => 4,
        _ => 0,
    };
    rest.extend(bytes.get(at..at + displacement)?);
    Some((Operand { mode, rm, rest }, reg))
}

/// What a site writes.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Write {
    /// `or byte [m], imm8`.
    Or {
        /// The REX prefix, or 0.
        rex: u8,
        /// Where it writes.
        operand: Operand,
        /// The bits it sets.
        constant: u8,
    },
    /// `mov [m], reg`, of 4 bytes, or 8 with REX.W.
    MoveRegister {
        /// The REX prefix, or 0.
        rex: u8,
        /// Where it writes.
        operand: Operand,
        /// The stored register, 0 to 15.
        register: u8,
    },
    /// `mov [m], imm32`, of 4 bytes, or 8 sign-extended with REX.W.
    MoveConstant {
        /// The REX prefix, or 0.
        rex: u8,
        /// Where it writes.
        operand: Operand,
        /// The constant.
        constant: i32,
    },
    /// A VEX store of 16 or 32 bytes.
    Vector {
        /// Whether it stores 32 bytes.
        wide: bool,
        /// The VEX prefix's R, X and B bits, uninverted, where a REX
        /// prefix holds them.
        rex: u8,
        /// Where it writes.
        operand: Operand,
        /// The stored register, 0 to 15.
        register: u8,
    },
}

/// A write a stub can look at first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recognised {
    /// What it writes.
    write: Write,
    /// The instruction's length.
    pub length: usize,
}

/// The REX prefix at the start of `bytes`, or 0, and the bytes after it.
fn rex(bytes: &[u8]) -> (u8, &[u8]) {
    match bytes.split_first() {
        Some((&byte, rest)) if (0x40..=0x4F).contains(&byte) => (byte, rest),
        _ => (0, bytes),
    }
}

/// The write of the instruction at the start of `bytes` (16 bytes read at
/// the site) when a stub can look at it first: a byte `or` of a constant, a
/// move of a register or a constant, or, with AVX2 on the host (`avx2`), a
/// VEX vector store; at least [`JUMP`] bytes long.
pub fn recognise(bytes: &[u8], avx2: bool) -> Option<Recognised> {
    let (prefix, rest) = rex(bytes);
    let found = match *rest.first()? {
        0x80 => byte_or(prefix, rest)?,
        0x89 => move_register(prefix, rest)?,
        0xC7 => move_constant(prefix, rest)?,
        0xC4 | 0xC5 if prefix == 0 && avx2 => vector(bytes)?,
        _ => return None,
    };
    (found.length >= JUMP).then_some(found)
}

/// The length a REX prefix `prefix` (0 for none) adds.
fn prefix_length(prefix: u8) -> usize {
    usize::from(prefix != 0)
}

/// `or byte [m], imm8` (`80 /1 ib`) after the REX prefix `prefix`.
fn byte_or(prefix: u8, rest: &[u8]) -> Option<Recognised> {
    let (operand, reg) = operand(rest.get(1..)?, prefix & REX_B != 0)?;
    if reg != 1 {
        return None;
    }
    let at = 1 + operand.length();
    let constant = *rest.get(at)?;
    let length = prefix_length(prefix) + at + 1;
    Some(Recognised {
        write: Write::Or {
            rex: prefix,
            operand,
            constant,
        },
        length,
    })
}

/// `mov [m], reg` (`89 /r`) after the REX prefix `prefix`; never a store
/// of `rsp` or `rcx`.
fn move_register(prefix: u8, rest: &[u8]) -> Option<Recognised> {
    let (operand, reg) = operand(rest.get(1..)?, prefix & REX_B != 0)?;
    let register = reg | (u8::from(prefix & REX_R != 0) << 3);
    if register == RSP || register == RCX {
        return None;
    }
    let length = prefix_length(prefix) + 1 + operand.length();
    Some(Recognised {
        write: Write::MoveRegister {
            rex: prefix,
            operand,
            register,
        },
        length,
    })
}

/// `mov [m], imm32` (`C7 /0 id`) after the REX prefix `prefix`; never the
/// largest constant, whose successor the stub would need.
fn move_constant(prefix: u8, rest: &[u8]) -> Option<Recognised> {
    let (operand, reg) = operand(rest.get(1..)?, prefix & REX_B != 0)?;
    if reg != 0 {
        return None;
    }
    let at = 1 + operand.length();
    let constant = i32::from_le_bytes(rest.get(at..at + 4)?.try_into().ok()?);
    if constant == i32::MAX {
        return None;
    }
    let length = prefix_length(prefix) + at + 4;
    Some(Recognised {
        write: Write::MoveConstant {
            rex: prefix,
            operand,
            constant,
        },
        length,
    })
}

/// A VEX store at the start of `bytes`: map 0F only, opcode `11` or `29`
/// for the single and double moves (no prefix or `66`), or `7F` for the
/// integer ones (`66` or `F3`), without a second source in vvvv.
fn vector(bytes: &[u8]) -> Option<Recognised> {
    let (&lead, after) = bytes.split_first()?;
    let (inverted, length_bit, pp, vvvv, body) = if lead == 0xC5 {
        let byte = *after.first()?;
        (
            ((byte >> 7) << 2) | 3,
            (byte >> 2) & 1,
            byte & 3,
            (byte >> 3) & 15,
            after.get(1..)?,
        )
    } else {
        let first = *after.first()?;
        let second = *after.get(1)?;
        if first & 0x1F != 1 {
            return None;
        }
        (
            first >> 5,
            (second >> 2) & 1,
            second & 3,
            (second >> 3) & 15,
            after.get(2..)?,
        )
    };
    let opcode = *body.first()?;
    let store = matches!((opcode, pp), (0x11 | 0x29, 0 | 1) | (0x7F, 1 | 2));
    if vvvv != 15 || !store {
        return None;
    }
    let rex = !inverted & (REX_R | REX_X | REX_B);
    let (operand, reg) = operand(body.get(1..)?, rex & REX_B != 0)?;
    let register = reg | (u8::from(rex & REX_R != 0) << 3);
    let length = (bytes.len() - body.len()) + 1 + operand.length();
    Some(Recognised {
        write: Write::Vector {
            wide: length_bit == 1,
            rex,
            operand,
            register,
        },
        length,
    })
}

/// The comparison a stub starts with, the pops both its paths begin with,
/// and where the skipping branch's displacement byte is.
#[derive(Debug)]
struct Look {
    /// The code up to and including the skipping branch.
    code: Vec<u8>,
    /// The pops both paths begin with.
    pops: Vec<u8>,
    /// The index of the branch's displacement byte in `code`.
    skip: usize,
}

/// Appends `jrcxz` (`wide`) or `jecxz` with a displacement to fill in
/// later; the index of that displacement byte.
fn branch_if_zero(code: &mut Vec<u8>, wide: bool) -> usize {
    if !wide {
        code.push(0x67);
    }
    code.extend([0xE3, 0]);
    code.len() - 1
}

/// `not rcx`, or `not ecx` unless `wide`.
fn not_rcx(code: &mut Vec<u8>, wide: bool) {
    if wide {
        code.push(0x48);
    }
    code.extend([0xF7, 0xD1]);
}

/// The comparison for a byte `or`: the old byte's bits the constant would
/// set, none meaning no change; the last `or` of the old byte leaves the
/// flags the original
/// sets.
fn look_or(rex: u8, operand: &Operand, constant: u8) -> Look {
    let mut code = vec![0x50, 0x51];
    let kept = rex & (0x40 | REX_X | REX_B);
    if kept & (REX_X | REX_B) != 0 {
        code.push(kept);
    }
    code.extend([0x0F, 0xB6]);
    code.extend(operand.with_reg(0));
    code.extend([0x89, 0xC1]);
    not_rcx(&mut code, false);
    code.extend([0x81, 0xE1]);
    code.extend(u32::from(constant).to_le_bytes());
    code.extend([0x0C, constant]);
    let skip = branch_if_zero(&mut code, false);
    Look {
        code,
        pops: vec![0x59, 0x58],
        skip,
    }
}

/// The start of a move's comparison: `push rcx`, the old value into `rcx`
/// (or `ecx`) and `not rcx`.
fn old_value(rex: u8, operand: &Operand) -> Vec<u8> {
    let wide = rex & REX_W != 0;
    let mut code = vec![0x51, 0x40 | (rex & (REX_W | REX_X | REX_B)), 0x8B];
    code.extend(operand.with_reg(RCX));
    not_rcx(&mut code, wide);
    code
}

/// The comparison for a move of `register`: `rcx` becomes the new value
/// less the old, zero for no change; no flag is touched.
fn look_move_register(rex: u8, operand: &Operand, register: u8) -> Look {
    let wide = rex & REX_W != 0;
    let mut code = old_value(rex, operand);
    let prefix = 0x40 | (u8::from(wide) << 3) | (u8::from(register >= 8) << 1);
    code.extend([prefix, 0x8D, 0x4C, ((register & 7) << 3) | RCX, 0x01]);
    let skip = branch_if_zero(&mut code, wide);
    Look {
        code,
        pops: vec![0x59],
        skip,
    }
}

/// The comparison for a move of `constant`: as for a register, with the
/// constant's successor added.
fn look_move_constant(rex: u8, operand: &Operand, constant: i32) -> Option<Look> {
    let wide = rex & REX_W != 0;
    let mut code = old_value(rex, operand);
    if wide {
        code.push(0x48);
    }
    code.extend([0x8D, 0x89]);
    code.extend(constant.checked_add(1)?.to_le_bytes());
    let skip = branch_if_zero(&mut code, wide);
    Some(Look {
        code,
        pops: vec![0x59],
        skip,
    })
}

/// The comparison for a vector store of `register`: a byte compare of the
/// register with memory into a scratch register kept on the stack, its
/// mask inverted, zero for no change; no flag is touched.
fn look_vector(wide: bool, rex: u8, operand: &Operand, register: u8) -> Look {
    let scratch = if register == 1 { 2 } else { 1 };
    let mut code = vec![0x51, 0x48, 0x8D, 0x64, 0x24, 0xE0];
    code.extend([0xC5, 0xFE, 0x7F, (scratch << 3) | 0x04, 0x24]);
    let inverted = |bit: u8| u8::from(rex & bit == 0);
    code.extend([
        0xC4,
        0x80 | (inverted(REX_X) << 6) | (inverted(REX_B) << 5) | 0x01,
        ((!register & 15) << 3) | (u8::from(wide) << 2) | 0x01,
        0x74,
    ]);
    code.extend(operand.with_reg(scratch));
    code.extend([0xC5, 0xFD, 0xD7, 0xC8 | scratch]);
    code.extend([0xC5, 0xFE, 0x6F, (scratch << 3) | 0x04, 0x24]);
    code.extend([0x48, 0x8D, 0x64, 0x24, 0x20]);
    not_rcx(&mut code, false);
    if !wide {
        code.extend([0x0F, 0xB7, 0xC9]);
    }
    let skip = branch_if_zero(&mut code, false);
    Look {
        code,
        pops: vec![0x59],
        skip,
    }
}

/// Appends `jmp rel32` to `target` from where it lands in code placed at
/// `at`; `None` when out of reach.
fn jump_to(code: &mut Vec<u8>, at: u64, target: u64) -> Option<()> {
    let end = at.checked_add(u64::try_from(code.len() + JUMP).ok()?)?;
    let distance = i32::try_from(i128::from(target) - i128::from(end)).ok()?;
    code.push(0xE9);
    code.extend(distance.to_le_bytes());
    Some(())
}

/// The stub for `found`, the instruction `original` (its bytes, at least
/// `found.length` of them) at `site`, to be placed at `at`: it compares,
/// runs the original only when memory would change, and jumps back to the
/// instruction after the site either way. `None` when a jump would not
/// reach.
pub fn stub_code(found: &Recognised, original: &[u8], site: u64, at: u64) -> Option<Vec<u8>> {
    let look = match &found.write {
        Write::Or {
            rex,
            operand,
            constant,
        } => look_or(*rex, operand, *constant),
        Write::MoveRegister {
            rex,
            operand,
            register,
        } => look_move_register(*rex, operand, *register),
        Write::MoveConstant {
            rex,
            operand,
            constant,
        } => look_move_constant(*rex, operand, *constant)?,
        Write::Vector {
            wide,
            rex,
            operand,
            register,
        } => look_vector(*wide, *rex, operand, *register),
    };
    let back = site.checked_add(u64::try_from(found.length).ok()?)?;
    let Look {
        mut code,
        pops,
        skip,
    } = look;
    code.extend(&pops);
    code.extend(original.get(..found.length)?);
    jump_to(&mut code, at, back)?;
    code[skip] = u8::try_from(code.len() - (skip + 1)).ok()?;
    code.extend(&pops);
    jump_to(&mut code, at, back)?;
    Some(code)
}

/// The length of the stub for `found`, wherever it is placed.
pub fn stub_length(found: &Recognised, original: &[u8]) -> Option<usize> {
    stub_code(found, original, 0, 0).map(|code| code.len())
}

/// The bytes a site of `length` becomes: a jump to the stub at `at`, the
/// rest `nop`s; `None` when the stub is out of reach.
pub fn site_jump(site: u64, length: usize, at: u64) -> Option<Vec<u8>> {
    let end = site.checked_add(u64::try_from(JUMP).ok()?)?;
    let distance = i32::try_from(i128::from(at) - i128::from(end)).ok()?;
    let mut bytes = vec![0xE9];
    bytes.extend(distance.to_le_bytes());
    bytes.resize(length.max(JUMP), 0x90);
    Some(bytes)
}
