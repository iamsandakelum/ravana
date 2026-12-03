//! The decoder of the game's stores that fault on guarded blocks: moves
//! from registers and of immediates, the arithmetic that writes its
//! destination (add, or, and, sub, xor, inc, dec), exchanges,
//! exchange-adds and compare-exchanges, and the SSE and AVX stores, with
//! REX, VEX and RIP-relative forms. Anything else is not understood, and
//! the block is opened as before.

/// What arithmetic a store does with its destination.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// `add`, and `inc` with a value of 1.
    Add,
    /// `or`.
    Or,
    /// `and`.
    And,
    /// `sub`, and `dec` with a value of 1.
    Sub,
    /// `xor`.
    Xor,
}

/// A general register as an instruction names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Register {
    /// Its number, 0 (`rax`) to 15 (`r15`).
    pub number: u8,
    /// Whether it is the second byte of `rax`, `rcx`, `rdx` or `rbx` (`ah`,
    /// `ch`, `dh`, `bh`): byte registers 4 to 7 without a REX prefix.
    pub high: bool,
}

/// How a store changes memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    /// Puts these bytes, the first `size` of them.
    Put([u8; 32]),
    /// Arithmetic with `value`; `keep_carry` for `inc` and `dec`.
    Arithmetic {
        /// What it does.
        kind: Kind,
        /// The other operand, cut to the store's size.
        value: u64,
        /// Whether the carry flag stays as it was.
        keep_carry: bool,
    },
    /// Exchanges memory with a register.
    Exchange(Register),
    /// Exchanges memory with a register and stores their sum.
    ExchangeAdd(Register),
    /// Stores a register where memory equals `rax`, else loads `rax`.
    CompareExchange(Register),
}

/// One decoded store.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Store {
    /// The address of the first byte stored.
    pub target: usize,
    /// Bytes stored: 1, 2, 4, 8, 16 or 32.
    pub size: usize,
    /// Bytes of the instruction.
    pub length: usize,
    /// What it does.
    pub operation: Operation,
    /// Whether it carries a lock prefix (exchanges always do).
    pub locked: bool,
}

/// What the decoder reads of the faulting thread.
pub trait Thread {
    /// General register `number` (0 `rax` to 15 `r15`).
    fn register(&self, number: u8) -> u64;
    /// The low 128 bits of vector register `number`.
    fn vector(&self, number: u8) -> u128;
    /// The high 128 bits of 256-bit vector register `number`.
    fn vector_high(&self, number: u8) -> u128;
}

/// The longest x86-64 instruction.
pub const LONGEST: usize = 15;

/// The prefixes and forms in front of an opcode.
#[derive(Debug, Default, Clone, Copy)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each is one prefix bit of the encoding"
)]
struct Prefixes {
    /// `F0`.
    lock: bool,
    /// `66`.
    operand16: bool,
    /// `F2` or `F3`, the last seen.
    repeat: Option<u8>,
    /// The REX byte, 0 without one.
    rex: u8,
    /// Whether the instruction is VEX encoded.
    vex: bool,
    /// VEX.L: 256 bits.
    wide: bool,
    /// REX.W or VEX.W.
    w: bool,
    /// REX.R or VEX.R, as 0 or 8.
    r: u8,
    /// REX.X or VEX.X, as 0 or 8.
    x: u8,
    /// REX.B or VEX.B, as 0 or 8.
    b: u8,
}

/// A cursor over the instruction's bytes.
#[derive(Debug)]
struct Bytes<'a> {
    /// The bytes.
    code: &'a [u8],
    /// The next byte's place.
    at: usize,
}

impl Bytes<'_> {
    /// The next byte.
    fn next(&mut self) -> Option<u8> {
        if self.at >= LONGEST {
            return None;
        }
        let byte = *self.code.get(self.at)?;
        self.at += 1;
        Some(byte)
    }

    /// The next `N` bytes, little-endian, sign-extended.
    fn signed<const N: usize>(&mut self) -> Option<i64> {
        let mut bytes = [0_u8; N];
        for byte in &mut bytes {
            *byte = self.next()?;
        }
        Some(match N {
            1 => i64::from(i8::from_le_bytes([bytes[0]])),
            2 => i64::from(i16::from_le_bytes([bytes[0], bytes[1]])),
            _ => i64::from(i32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])),
        })
    }
}

/// A memory operand before its RIP-relative part is known.
#[derive(Debug, Clone, Copy)]
struct Operand {
    /// The register field, REX.R added.
    reg: u8,
    /// The address, or the displacement from the next instruction.
    address: u64,
    /// Whether `address` is relative to the next instruction.
    relative: bool,
}

/// Decodes the store at the start of `code`, whose first byte is at `at`,
/// with the faulting thread's registers; `None` when it is not a store
/// this decoder understands.
pub fn decode(code: &[u8], at: usize, thread: &impl Thread) -> Option<Store> {
    let mut bytes = Bytes { code, at: 0 };
    let mut prefixes = Prefixes::default();
    let mut opcode = loop {
        let byte = bytes.next()?;
        match byte {
            0xF0 => prefixes.lock = true,
            0x66 => prefixes.operand16 = true,
            0xF2 | 0xF3 => prefixes.repeat = Some(byte),
            0x2E | 0x36 | 0x3E | 0x26 => {}
            0x64 | 0x65 => return None,
            _ => break byte,
        }
    };
    if (0x40..=0x4F).contains(&opcode) {
        prefixes.rex = opcode;
        prefixes.w = opcode & 8 != 0;
        prefixes.r = (opcode & 4) << 1;
        prefixes.x = (opcode & 2) << 2;
        prefixes.b = (opcode & 1) << 3;
        opcode = bytes.next()?;
    }
    if prefixes.rex == 0 && (opcode == 0xC4 || opcode == 0xC5) {
        return vex(&mut bytes, &mut prefixes, opcode, at, thread);
    }
    if opcode == 0x0F {
        let second = bytes.next()?;
        return two_byte(&mut bytes, &prefixes, second, at, thread);
    }
    one_byte(&mut bytes, &prefixes, opcode, at, thread)
}

/// The memory operand at the cursor; `None` for a register operand.
fn operand(bytes: &mut Bytes<'_>, prefixes: &Prefixes, thread: &impl Thread) -> Option<Operand> {
    let modrm = bytes.next()?;
    let mode = modrm >> 6;
    if mode == 3 {
        return None;
    }
    let reg = ((modrm >> 3) & 7) | prefixes.r;
    let rm = modrm & 7;
    let mut address: u64 = 0;
    let mut relative = false;
    if rm == 4 {
        let sib = bytes.next()?;
        let index = ((sib >> 3) & 7) | prefixes.x;
        if index != 4 {
            address = thread.register(index) << (sib >> 6);
        }
        if sib & 7 == 5 && mode == 0 {
            address = address.wrapping_add_signed(bytes.signed::<4>()?);
        } else {
            address = address.wrapping_add(thread.register((sib & 7) | prefixes.b));
        }
    } else if rm == 5 && mode == 0 {
        address = bytes.signed::<4>()?.cast_unsigned();
        relative = true;
    } else {
        address = thread.register(rm | prefixes.b);
    }
    match mode {
        1 => address = address.wrapping_add_signed(bytes.signed::<1>()?),
        2 => address = address.wrapping_add_signed(bytes.signed::<4>()?),
        _ => {}
    }
    Some(Operand {
        reg,
        address,
        relative,
    })
}

/// The store's target, now the instruction's length is known.
fn target(operand: Operand, at: usize, length: usize) -> Option<usize> {
    let address = if operand.relative {
        (at as u64)
            .wrapping_add(length as u64)
            .wrapping_add(operand.address)
    } else {
        operand.address
    };
    usize::try_from(address).ok()
}

/// The size of a general store: 1 for even opcodes, else 2 with `66`, 8
/// with REX.W, or 4.
fn general_size(opcode: u8, prefixes: &Prefixes) -> usize {
    if opcode & 1 == 0 {
        1
    } else if prefixes.w {
        8
    } else if prefixes.operand16 {
        2
    } else {
        4
    }
}

/// The byte register `number` names: without REX, 4 to 7 are `ah`, `ch`,
/// `dh` and `bh`.
fn byte_register(number: u8, prefixes: &Prefixes) -> Register {
    if prefixes.rex == 0 && (4..8).contains(&number) {
        Register {
            number: number - 4,
            high: true,
        }
    } else {
        Register {
            number,
            high: false,
        }
    }
}

/// The register a general store names, for its size.
fn general_register(number: u8, size: usize, prefixes: &Prefixes) -> Register {
    if size == 1 {
        byte_register(number, prefixes)
    } else {
        Register {
            number,
            high: false,
        }
    }
}

/// The value of `register`, cut to `size` bytes.
pub fn value_of(register: Register, size: usize, thread: &impl Thread) -> u64 {
    let full = thread.register(register.number);
    let value = if register.high { full >> 8 } else { full };
    value & mask(size)
}

/// The mask of `size` bytes.
pub fn mask(size: usize) -> u64 {
    if size >= 8 {
        u64::MAX
    } else {
        (1 << (size * 8)) - 1
    }
}

/// The first `size` bytes of `value` as a put.
fn put(value: u64, size: usize) -> Operation {
    let mut bytes = [0_u8; 32];
    bytes[..8].copy_from_slice(&value.to_le_bytes());
    bytes[size.min(8)..].fill(0);
    Operation::Put(bytes)
}

/// The one-byte map's stores.
fn one_byte(
    bytes: &mut Bytes<'_>,
    prefixes: &Prefixes,
    opcode: u8,
    at: usize,
    thread: &impl Thread,
) -> Option<Store> {
    if prefixes.repeat.is_some() {
        return None;
    }
    let size = general_size(opcode, prefixes);
    let operand = operand(bytes, prefixes, thread)?;
    let digit = operand.reg & 7;
    let (operation, locked) = match opcode {
        0x88 | 0x89 if !prefixes.lock => {
            let register = general_register(operand.reg, size, prefixes);
            (put(value_of(register, size, thread), size), false)
        }
        0xC6 | 0xC7 if digit == 0 && !prefixes.lock => {
            let value = immediate(bytes, opcode, size)?;
            (put(value.cast_unsigned() & mask(size), size), false)
        }
        0x00 | 0x01 | 0x08 | 0x09 | 0x20 | 0x21 | 0x28 | 0x29 | 0x30 | 0x31 => {
            let kind = match opcode & 0xF8 {
                0x00 => Kind::Add,
                0x08 => Kind::Or,
                0x20 => Kind::And,
                0x28 => Kind::Sub,
                _ => Kind::Xor,
            };
            let register = general_register(operand.reg, size, prefixes);
            let value = value_of(register, size, thread);
            (arithmetic(kind, value, false), prefixes.lock)
        }
        0x80 | 0x81 | 0x83 => {
            let kind = match digit {
                0 => Kind::Add,
                1 => Kind::Or,
                4 => Kind::And,
                5 => Kind::Sub,
                6 => Kind::Xor,
                _ => return None,
            };
            let value = immediate(bytes, opcode, size)?;
            (
                arithmetic(kind, value.cast_unsigned() & mask(size), false),
                prefixes.lock,
            )
        }
        0x86 | 0x87 => (
            Operation::Exchange(general_register(operand.reg, size, prefixes)),
            true,
        ),
        0xFE | 0xFF if digit <= 1 => {
            let kind = if digit == 0 { Kind::Add } else { Kind::Sub };
            (arithmetic(kind, 1, true), prefixes.lock)
        }
        _ => return None,
    };
    let length = bytes.at;
    Some(Store {
        target: target(operand, at, length)?,
        size,
        length,
        operation,
        locked,
    })
}

/// The immediate of an opcode of the one-byte map, sign-extended.
fn immediate(bytes: &mut Bytes<'_>, opcode: u8, size: usize) -> Option<i64> {
    match (opcode, size) {
        (0x80 | 0x83 | 0xC6, _) | (_, 1) => bytes.signed::<1>(),
        (_, 2) => bytes.signed::<2>(),
        _ => bytes.signed::<4>(),
    }
}

/// Arithmetic with `value`.
fn arithmetic(kind: Kind, value: u64, keep_carry: bool) -> Operation {
    Operation::Arithmetic {
        kind,
        value,
        keep_carry,
    }
}

/// The two-byte map's stores, legacy encoded.
fn two_byte(
    bytes: &mut Bytes<'_>,
    prefixes: &Prefixes,
    opcode: u8,
    at: usize,
    thread: &impl Thread,
) -> Option<Store> {
    match opcode {
        0xB0 | 0xB1 | 0xC0 | 0xC1 => {
            if prefixes.repeat.is_some() {
                return None;
            }
            let size = general_size(opcode, prefixes);
            let operand = operand(bytes, prefixes, thread)?;
            let register = general_register(operand.reg, size, prefixes);
            let operation = if opcode < 0xC0 {
                Operation::CompareExchange(register)
            } else {
                Operation::ExchangeAdd(register)
            };
            let length = bytes.at;
            Some(Store {
                target: target(operand, at, length)?,
                size,
                length,
                operation,
                locked: prefixes.lock,
            })
        }
        0xC3 => {
            if prefixes.lock || prefixes.operand16 || prefixes.repeat.is_some() {
                return None;
            }
            let size = if prefixes.w { 8 } else { 4 };
            let operand = operand(bytes, prefixes, thread)?;
            let value = thread.register(operand.reg) & mask(size);
            let length = bytes.at;
            Some(Store {
                target: target(operand, at, length)?,
                size,
                length,
                operation: put(value, size),
                locked: false,
            })
        }
        _ => {
            if prefixes.lock {
                return None;
            }
            let pp = match (prefixes.operand16, prefixes.repeat) {
                (_, Some(0xF3)) => 2,
                (_, Some(_)) => 3,
                (true, None) => 1,
                (false, None) => 0,
            };
            vector(bytes, prefixes, opcode, pp, at, thread)
        }
    }
}

/// A VEX-encoded instruction: only stores of map `0F` with `vvvv` unused,
/// and no legacy `66`, `F2`, `F3` or lock in front.
fn vex(
    bytes: &mut Bytes<'_>,
    prefixes: &mut Prefixes,
    first: u8,
    at: usize,
    thread: &impl Thread,
) -> Option<Store> {
    if prefixes.lock || prefixes.operand16 || prefixes.repeat.is_some() {
        return None;
    }
    let (map, last) = if first == 0xC5 {
        let byte = bytes.next()?;
        prefixes.r = if byte & 0x80 == 0 { 8 } else { 0 };
        (1, byte)
    } else {
        let one = bytes.next()?;
        let two = bytes.next()?;
        prefixes.r = if one & 0x80 == 0 { 8 } else { 0 };
        prefixes.x = if one & 0x40 == 0 { 8 } else { 0 };
        prefixes.b = if one & 0x20 == 0 { 8 } else { 0 };
        prefixes.w = two & 0x80 != 0;
        (one & 0x1F, two)
    };
    if map != 1 || (last >> 3) & 0xF != 0xF {
        return None;
    }
    prefixes.vex = true;
    prefixes.wide = last & 4 != 0;
    let opcode = bytes.next()?;
    vector(bytes, prefixes, opcode, last & 3, at, thread)
}

/// The SSE and AVX stores of map `0F`, by opcode and the `66`/`F3`/`F2`
/// they carry as `pp` (0 none, 1 `66`, 2 `F3`, 3 `F2`).
fn vector(
    bytes: &mut Bytes<'_>,
    prefixes: &Prefixes,
    opcode: u8,
    pp: u8,
    at: usize,
    thread: &impl Thread,
) -> Option<Store> {
    let whole = if prefixes.vex && prefixes.wide {
        32
    } else {
        16
    };
    let (size, high) = match (opcode, pp) {
        (0x11 | 0x29, 0 | 1) | (0x7F, 1 | 2) | (0xE7, 1) => (whole, false),
        (0x11, 2) => (4, false),
        (0x11, 3) | (0x13, 0 | 1) | (0xD6, 1) => (8, false),
        (0x17, 0 | 1) => (8, true),
        (0x7E, 1) => (if prefixes.w { 8 } else { 4 }, false),
        _ => return None,
    };
    let operand = operand(bytes, prefixes, thread)?;
    let low = thread.vector(operand.reg);
    let mut stored = [0_u8; 32];
    stored[..16].copy_from_slice(&low.to_le_bytes());
    if size == 32 {
        stored[16..].copy_from_slice(&thread.vector_high(operand.reg).to_le_bytes());
    }
    if high {
        stored.copy_within(8..16, 0);
    }
    stored[size..].fill(0);
    let length = bytes.at;
    Some(Store {
        target: target(operand, at, length)?,
        size,
        length,
        operation: Operation::Put(stored),
        locked: false,
    })
}

#[cfg(test)]
mod tests;
