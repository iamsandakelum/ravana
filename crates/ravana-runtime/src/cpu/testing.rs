//! Machine code for tests: executable pages, and functions that load the
//! XMM registers and the flags from a register file in memory, run some
//! code, and store them back.

use ravana_sys::vm::{self, Placement};
use windows::Win32::System::Diagnostics::Debug::CONTEXT;

use super::sse4a::xmm;

/// Quadwords in a register file: xmm0 to xmm15 at 0 to 31, the flags at
/// [`FLAGS`], then room for stores.
pub(super) const FILE: usize = 48;

/// Where the flags are in a register file.
pub(super) const FLAGS: usize = 32;

/// The flags a compare can set: carry, parity, adjust, zero, sign and
/// overflow.
pub(super) const STATUS: u64 = 0x8D5;

/// A function of the register file and room to keep the caller's xmm6 to
/// xmm15 in.
type Function = unsafe extern "system" fn(*mut u64, *mut u8);

/// An executable page of the test's own, freed when dropped.
#[derive(Debug)]
pub(super) struct Page {
    /// Its first byte.
    pub(super) base: usize,
}

impl Page {
    /// A new readable, writable and executable page.
    pub(super) fn new() -> Self {
        let base = vm::allocate(None, 0x1000, 0x3000, 0x40, Placement::ANYWHERE).unwrap();
        Self { base }
    }

    /// The address of the byte at `offset`.
    pub(super) fn at(&self, offset: usize) -> u64 {
        (self.base + offset) as u64
    }

    /// Writes `code` at `offset`.
    pub(super) fn write(&self, offset: usize, code: &[u8]) {
        assert!(offset + code.len() <= 0x1000);
        let target = (self.base + offset) as *mut u8;
        unsafe { std::ptr::copy_nonoverlapping(code.as_ptr(), target, code.len()) };
    }

    /// The byte at `offset`.
    pub(super) fn byte(&self, offset: usize) -> u8 {
        unsafe { ((self.base + offset) as *const u8).read_volatile() }
    }

    /// Calls the function at `offset` with `file`.
    pub(super) fn call(&self, offset: usize, file: &mut [u64; FILE]) {
        let mut kept = [0_u8; 160];
        let function: Function = unsafe { std::mem::transmute(self.base + offset) };
        unsafe { function(file.as_mut_ptr(), kept.as_mut_ptr()) };
    }
}

impl Drop for Page {
    /// Frees the page.
    fn drop(&mut self) {
        let _ = unsafe { vm::free(self.base, 0, 0x8000) };
    }
}

/// `movdqu` between xmm `register` and `[base + displacement]`: `op` 0x6F
/// loads and 0x7F stores; `base` is 1 for `rcx` and 2 for `rdx`.
fn move_xmm(code: &mut Vec<u8>, op: u8, register: u8, base: u8, displacement: u32) {
    code.push(0xF3);
    if register >= 8 {
        code.push(0x44);
    }
    code.extend([0x0F, op, 0x80 | ((register & 7) << 3) | base]);
    code.extend(displacement.to_le_bytes());
}

/// The start of a function of a register file: keeps the caller's xmm6 to
/// xmm15, then loads xmm0 to xmm15 and the flags from the file.
pub(super) fn prologue() -> Vec<u8> {
    let mut code = Vec::new();
    for register in 6..16_u8 {
        move_xmm(&mut code, 0x7F, register, 2, 16 * u32::from(register - 6));
    }
    for register in 0..16_u8 {
        move_xmm(&mut code, 0x6F, register, 1, 16 * u32::from(register));
    }
    code.extend([0xFF, 0xB1, 0x00, 0x01, 0x00, 0x00, 0x9D]);
    code
}

/// The end of a function of a register file: stores the flags and xmm0 to
/// xmm15 back to the file, then gives the caller its xmm6 to xmm15 back.
pub(super) fn epilogue() -> Vec<u8> {
    let mut code = vec![0x9C, 0x8F, 0x81, 0x00, 0x01, 0x00, 0x00];
    for register in 0..16_u8 {
        move_xmm(&mut code, 0x7F, register, 1, 16 * u32::from(register));
    }
    for register in 6..16_u8 {
        move_xmm(&mut code, 0x6F, register, 2, 16 * u32::from(register - 6));
    }
    code.push(0xC3);
    code
}

/// A register file of `seed`'s own: xorshift patterns, with `flags`.
pub(super) fn file(seed: u64, flags: u64) -> [u64; FILE] {
    let mut state = seed | 1;
    let mut file = [0; FILE];
    for slot in &mut file {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        *slot = state;
    }
    file[FLAGS] = flags;
    file
}

/// A thread context with the register file's XMM registers.
pub(super) fn context_of(file: &[u64; FILE]) -> CONTEXT {
    let mut context = CONTEXT::default();
    let registers = unsafe { &mut context.Anonymous.FltSave.XmmRegisters };
    for (number, register) in registers.iter_mut().enumerate() {
        register.Low = file[2 * number];
        register.High = file[2 * number + 1].cast_signed();
    }
    context
}

/// `context`'s XMM registers, as a register file's first 32 quadwords.
pub(super) fn registers_of(context: &CONTEXT) -> Vec<u64> {
    (0..16)
        .flat_map(|number| {
            let (low, high) = xmm(context, number);
            [low, high]
        })
        .collect()
}
