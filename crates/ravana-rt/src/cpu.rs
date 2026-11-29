//! Instructions of the console's AMD CPU that other CPUs lack. The game
//! zeroes memory with `CLZERO`, one 64-byte line at a time, which faults as
//! an illegal instruction elsewhere. The fault is answered by doing the
//! work: a whole zeroing loop at once when the fault sits at the head of
//! one (`clzero; add rax, step; cmp rax, end; jb head`), else the single
//! line. The game's code is never rewritten, so no other thread can run
//! half-patched bytes.

use std::sync::atomic::{AtomicU32, Ordering};

use windows::Win32::System::Diagnostics::Debug::{
    AddVectoredExceptionHandler, CONTEXT, EXCEPTION_POINTERS,
};

/// `EXCEPTION_ILLEGAL_INSTRUCTION`.
const ILLEGAL_INSTRUCTION: u32 = 0xC000_001D;

/// Keep searching for a handler.
const CONTINUE_SEARCH: i32 = 0;

/// Resume at the context's instruction pointer.
const CONTINUE_EXECUTION: i32 = -1;

/// `CLZERO`.
const CLZERO: [u8; 3] = [0x0F, 0x01, 0xFC];

/// Bytes of a cache line.
const LINE: u64 = 64;

/// Bytes of a cache line, as a length.
const LINE_BYTES: usize = 64;

/// Flag bits a compare sets: carry, parity, adjust, zero, sign, overflow.
const COMPARE_FLAGS: u32 = 0x8D5;

/// Sites logged so far.
static LOGGED: AtomicU32 = AtomicU32::new(0);

/// Sites logged at most.
const LOG_LIMIT: u32 = 16;

/// Installs the handler ahead of every other.
pub(crate) fn install() {
    let handle = unsafe { AddVectoredExceptionHandler(1, Some(handler)) };
    if handle.is_null() {
        tracing::warn!("the console instruction handler could not be installed");
    }
}

/// A zeroing loop at a `CLZERO`: the step `rax` grows by, the register
/// holding the end, and the bytes from the `CLZERO` to after the loop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Loop {
    /// Bytes `rax` grows by each line.
    step: u64,
    /// The general register number holding the end.
    end: u8,
    /// Bytes from the `CLZERO` to the instruction after the loop.
    length: u64,
}

/// Recognizes `clzero; add rax, imm8; cmp rax, r64; jb clzero` in `code`,
/// which starts at the `CLZERO`.
fn zeroing_loop(code: &[u8; 12]) -> Option<Loop> {
    let [
        _,
        _,
        _,
        add_rex,
        add_op,
        add_modrm,
        step,
        cmp_rex,
        cmp_op,
        cmp_modrm,
        jump,
        back,
    ] = *code;
    let add = add_rex == 0x48 && add_op == 0x83 && add_modrm == 0xC0;
    let compare =
        (cmp_rex == 0x48 || cmp_rex == 0x4C) && cmp_op == 0x39 && cmp_modrm & 0xC7 == 0xC0;
    let returns = jump == 0x72 && back == 0xF4;
    if !(add && compare && returns) || step & 0x80 != 0 || step == 0 {
        return None;
    }
    let high = if cmp_rex == 0x4C { 8 } else { 0 };
    Some(Loop {
        step: u64::from(step),
        end: high + ((cmp_modrm >> 3) & 7),
        length: 12,
    })
}

/// General register `number` of `context`, in the instruction set's order.
const fn register(context: &CONTEXT, number: u8) -> u64 {
    match number {
        0 => context.Rax,
        1 => context.Rcx,
        2 => context.Rdx,
        3 => context.Rbx,
        4 => context.Rsp,
        5 => context.Rbp,
        6 => context.Rsi,
        7 => context.Rdi,
        8 => context.R8,
        9 => context.R9,
        10 => context.R10,
        11 => context.R11,
        12 => context.R12,
        13 => context.R13,
        14 => context.R14,
        _ => context.R15,
    }
}

/// The flags `cmp left, right` leaves, merged into `flags`.
fn compare_flags(flags: u32, left: u64, right: u64) -> u32 {
    let result = left.wrapping_sub(right);
    let mut set = 0;
    if left < right {
        set |= 0x1;
    }
    if (result & 0xFF).count_ones().is_multiple_of(2) {
        set |= 0x4;
    }
    if (left ^ right ^ result) & 0x10 != 0 {
        set |= 0x10;
    }
    if result == 0 {
        set |= 0x40;
    }
    if result >> 63 != 0 {
        set |= 0x80;
    }
    if ((left ^ right) & (left ^ result)) >> 63 != 0 {
        set |= 0x800;
    }
    (flags & !COMPARE_FLAGS) | set
}

/// Zeroes the line holding `address`.
///
/// # Safety
///
/// The line is writable memory of the game's.
unsafe fn zero_line(address: u64) {
    let line = (address & !(LINE - 1)) as *mut u8;
    unsafe { line.write_bytes(0, LINE_BYTES) };
}

/// Answers a `CLZERO` fault by doing its work.
///
/// # Safety
///
/// Called by Windows with the exception's records.
unsafe extern "system" fn handler(pointers: *mut EXCEPTION_POINTERS) -> i32 {
    if pointers.is_null() {
        return CONTINUE_SEARCH;
    }
    let pointers = unsafe { &*pointers };
    if pointers.ExceptionRecord.is_null() || pointers.ContextRecord.is_null() {
        return CONTINUE_SEARCH;
    }
    let code = unsafe { (*pointers.ExceptionRecord).ExceptionCode.0 }.cast_unsigned();
    if code != ILLEGAL_INSTRUCTION {
        return CONTINUE_SEARCH;
    }
    let context = unsafe { &mut *pointers.ContextRecord };
    let at = context.Rip as *const [u8; 12];
    let bytes = unsafe { at.read_unaligned() };
    if bytes[..3] != CLZERO {
        return CONTINUE_SEARCH;
    }
    let site = context.Rip;
    if let Some(found) = zeroing_loop(&bytes) {
        let end = register(context, found.end);
        let mut cursor = context.Rax;
        unsafe { zero_line(cursor) };
        cursor = cursor.wrapping_add(found.step);
        while cursor < end {
            unsafe { zero_line(cursor) };
            cursor = cursor.wrapping_add(found.step);
        }
        context.Rax = cursor;
        context.EFlags = compare_flags(context.EFlags, cursor, end);
        context.Rip = site + found.length;
        note(site, "a zeroing loop");
    } else {
        unsafe { zero_line(context.Rax) };
        context.Rip = site + 3;
        note(site, "a single line");
    }
    CONTINUE_EXECUTION
}

/// Logs a `CLZERO` site the first times one is met.
fn note(site: u64, what: &str) {
    if LOGGED.fetch_add(1, Ordering::Relaxed) < LOG_LIMIT {
        tracing::debug!(target: "cpu", site = format_args!("{site:#x}"), "CLZERO done for the game: {what}");
    }
}

#[cfg(test)]
mod tests {
    use super::{Loop, compare_flags, zeroing_loop};

    /// The game's zeroing loop is recognized; other code is not.
    #[test]
    fn loops() {
        let game = [
            0x0F, 0x01, 0xFC, 0x48, 0x83, 0xC0, 0x40, 0x4C, 0x39, 0xD0, 0x72, 0xF4,
        ];
        assert_eq!(
            zeroing_loop(&game),
            Some(Loop {
                step: 64,
                end: 10,
                length: 12
            })
        );
        let mut low = game;
        low[7] = 0x48;
        low[9] = 0xC8;
        assert_eq!(zeroing_loop(&low).map(|found| found.end), Some(1));
        let mut other = game;
        other[11] = 0xF0;
        assert_eq!(zeroing_loop(&other), None);
    }

    /// Compare flags match the processor's for equal, below and above.
    #[test]
    fn flags() {
        assert_eq!(compare_flags(0x202, 5, 5) & 0x8D5, 0x44);
        assert_eq!(compare_flags(0x202, 4, 5) & 0x8D5, 0x95);
        assert_eq!(compare_flags(0x202, 6, 5) & 0x8D5, 0x00);
    }
}
