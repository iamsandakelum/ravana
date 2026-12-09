//! Instructions of the console's AMD CPU that other CPUs lack, which fault
//! as illegal instructions elsewhere and are answered by doing their work:
//!
//! - `CLZERO` zeroes a 64-byte line. Two loop shapes are finished in one
//!   fault: a loop that starts at the `CLZERO` (`clzero; add rax, step;
//!   cmp rax, end; jb head`), and a loop that moves its own pointer
//!   (`mov rax, p; add p, step; clzero; cmp p, end; jb head`). The second
//!   shape is handled only while `RAVANA_ZERO_LOOPS` is not 0;
//! - `MONITORX` arms an address monitor for `MWAITX`: nothing to do;
//! - `MWAITX` waits for the monitored line or a timeout: the thread yields,
//!   so a spin-wait built on it still gives the processor away;
//! - `RDPRU` reads a processor counter: the time-stamp counter stands in;
//! - SSE4a's `EXTRQ`, `INSERTQ`, `MOVNTSS` and `MOVNTSD` are done on the
//!   faulting thread's registers ([`sse4a`]), and the busy ones among them
//!   are rewritten into jumps to the same work in SSE2 ([`rewrite`]).
//!
//! Nothing else in the game's code is rewritten. Every handled fault is
//! counted by kind and by site, with the handler's time ([`tally`]).

mod rewrite;
mod sse4a;
mod tally;
#[cfg(test)]
mod testing;

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::Instant;

use ravana_core::switches::{Flag, Rule};

use windows::Win32::System::Diagnostics::Debug::{
    AddVectoredExceptionHandler, CONTEXT, EXCEPTION_POINTERS,
};

/// `EXCEPTION_ILLEGAL_INSTRUCTION`.
const ILLEGAL_INSTRUCTION: u32 = 0xC000_001D;

/// `EXCEPTION_BREAKPOINT`.
const BREAKPOINT: u32 = 0x8000_0003;

/// Keep searching for a handler.
const CONTINUE_SEARCH: i32 = 0;

/// Resume at the context's instruction pointer.
const CONTINUE_EXECUTION: i32 = -1;

/// `CLZERO`.
const CLZERO: [u8; 3] = [0x0F, 0x01, 0xFC];

/// `MONITORX`.
const MONITORX: [u8; 3] = [0x0F, 0x01, 0xFA];

/// `MWAITX`.
const MWAITX: [u8; 3] = [0x0F, 0x01, 0xFB];

/// `RDPRU`.
const RDPRU: [u8; 3] = [0x0F, 0x01, 0xFD];

/// Bytes of a cache line.
const LINE: u64 = 64;

/// Bytes of a cache line, as a length.
const LINE_BYTES: usize = 64;

/// Bytes before the `CLZERO` in a pointer loop: `mov rax, p` and
/// `add p, step`.
const TAIL_BEFORE: u64 = 7;

/// Bytes from the `CLZERO` in a pointer loop to the end of the loop.
const TAIL_AFTER: u64 = 8;

/// Whether a pointer loop is finished at its first fault:
/// `RAVANA_ZERO_LOOPS`, on unless 0.
static ZERO_LOOPS: Flag = Flag::new("RAVANA_ZERO_LOOPS", Rule::OnUnlessZero);

/// Flag bits a compare sets: carry, parity, adjust, zero, sign, overflow.
const COMPARE_FLAGS: u32 = 0x8D5;

/// Sites logged so far.
static LOGGED: AtomicU32 = AtomicU32::new(0);

/// Sites logged at most.
const LOG_LIMIT: u32 = 16;

/// `MONITORX` and `MWAITX` faults answered since they were last taken.
static WAIT_FAULTS: AtomicU64 = AtomicU64::new(0);

/// The `MONITORX` and `MWAITX` faults answered since the last take, set
/// back to none.
pub(crate) fn take_wait_faults() -> u64 {
    WAIT_FAULTS.swap(0, Ordering::Relaxed)
}

/// Installs the handler ahead of every other handler. Also adds the
/// once-a-second log line of its counts.
pub(crate) fn install() {
    let handle = unsafe { AddVectoredExceptionHandler(1, Some(handler)) };
    if handle.is_null() {
        tracing::warn!("the console instruction handler could not be installed");
    }
    ravana_graphics::output::meter::add_speaker(tally::speak);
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

/// A pointer loop found at its `CLZERO`: the pointer register, the end
/// register and the step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Tail {
    /// The general register number of the pointer.
    pointer: u8,
    /// The general register number holding the end.
    end: u8,
    /// Bytes the pointer grows by each line.
    step: u64,
}

/// The source register of a `mov rax, r64` in either encoding. `None` for
/// any other instruction.
const fn moved_into_rax(rex: u8, op: u8, modrm: u8) -> Option<u8> {
    if modrm & 0xC0 != 0xC0 {
        return None;
    }
    let reg = (modrm >> 3) & 7;
    let rm = modrm & 7;
    match (rex, op) {
        (0x48, 0x89) if rm == 0 => Some(reg),
        (0x4C, 0x89) if rm == 0 => Some(8 + reg),
        (0x48, 0x8B) if reg == 0 => Some(rm),
        (0x49, 0x8B) if reg == 0 => Some(8 + rm),
        _ => None,
    }
}

/// The left and right registers of a `cmp r64, r64` in either encoding.
/// `None` for any other instruction.
const fn compared(rex: u8, op: u8, modrm: u8) -> Option<(u8, u8)> {
    if modrm & 0xC0 != 0xC0 || rex & 0xF8 != 0x48 || rex & 0x02 != 0 {
        return None;
    }
    let reg = ((rex & 0x04) << 1) | ((modrm >> 3) & 7);
    let rm = ((rex & 0x01) << 3) | (modrm & 7);
    match op {
        0x39 => Some((rm, reg)),
        0x3B => Some((reg, rm)),
        _ => None,
    }
}

/// Recognizes `mov rax, p; add p, imm8; clzero; cmp p, end; jb head`.
/// `code` starts at the loop head, so the `CLZERO` is [`TAIL_BEFORE`]
/// bytes in.
fn zeroing_tail(code: &[u8; 15]) -> Option<Tail> {
    let [
        mov_rex,
        mov_op,
        mov_modrm,
        add_rex,
        add_op,
        add_modrm,
        step,
        zero_0,
        zero_1,
        zero_2,
        cmp_rex,
        cmp_op,
        cmp_modrm,
        jump,
        back,
    ] = *code;
    let pointer = moved_into_rax(mov_rex, mov_op, mov_modrm)?;
    let added = match add_rex {
        0x48 => add_modrm & 7,
        0x49 => 8 + (add_modrm & 7),
        _ => return None,
    };
    let (left, end) = compared(cmp_rex, cmp_op, cmp_modrm)?;
    let shape = add_op == 0x83
        && add_modrm & 0xF8 == 0xC0
        && [zero_0, zero_1, zero_2] == CLZERO
        && jump == 0x72
        && back == 0xF1;
    let registers =
        pointer != 0 && added == pointer && left == pointer && end != pointer && end != 0;
    (shape && registers && step & 0x80 == 0 && step != 0).then_some(Tail {
        pointer,
        end,
        step: u64::from(step),
    })
}

/// Sets general register `number` of `context` to `value`. Registers are
/// numbered as in the instruction encoding.
const fn set_register(context: &mut CONTEXT, number: u8, value: u64) {
    match number {
        0 => context.Rax = value,
        1 => context.Rcx = value,
        2 => context.Rdx = value,
        3 => context.Rbx = value,
        4 => context.Rsp = value,
        5 => context.Rbp = value,
        6 => context.Rsi = value,
        7 => context.Rdi = value,
        8 => context.R8 = value,
        9 => context.R9 = value,
        10 => context.R10 = value,
        11 => context.R11 = value,
        12 => context.R12 = value,
        13 => context.R13 = value,
        14 => context.R14 = value,
        _ => context.R15 = value,
    }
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

/// The 16 bytes of code at `address`, those on a following page that
/// cannot be read left zero.
///
/// # Safety
///
/// `address` is a faulting instruction's, so its page can be read: the
/// processor fetched it.
unsafe fn code_at(address: u64) -> [u8; 16] {
    let mut code = [0; 16];
    let Ok(start) = usize::try_from(address) else {
        return code;
    };
    let on_page = 0x1000 - (start & 0xFFF);
    let count = if on_page >= code.len() || ravana_sys::vm::readable(start + on_page, 1) {
        code.len()
    } else {
        on_page
    };
    unsafe { std::ptr::copy_nonoverlapping(start as *const u8, code.as_mut_ptr(), count) };
    code
}

/// Answers a fault of a console instruction by doing its work, and the
/// breakpoint of an instruction being rewritten by going on to its
/// trampoline.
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
    let record = unsafe { &*pointers.ExceptionRecord };
    let context = unsafe { &mut *pointers.ContextRecord };
    match record.ExceptionCode.0.cast_unsigned() {
        BREAKPOINT => rewrite::breakpoint(context, record.ExceptionAddress.addr() as u64),
        ILLEGAL_INSTRUCTION => unsafe { console_instruction(context) },
        _ => CONTINUE_SEARCH,
    }
}

/// Emulates the console instruction at `context`'s instruction pointer,
/// or leaves the fault to other handlers. A handled fault is counted with
/// the handler's time.
///
/// # Safety
///
/// `context` is a thread's that faulted on an illegal instruction.
unsafe fn console_instruction(context: &mut CONTEXT) -> i32 {
    let started = Instant::now();
    let site = context.Rip;
    let (answer, kind, lines) = unsafe { answer(context) };
    if let Some(kind) = kind {
        let nanos = u64::try_from(started.elapsed().as_nanos()).unwrap_or(u64::MAX);
        tally::count(site, kind, lines, nanos);
    }
    answer
}

/// Emulates the console instruction at `context`'s instruction pointer
/// and moves past it. Returns the handler's answer, the kind of fault
/// (`None` when another handler should take it) and the lines a `CLZERO`
/// zeroed.
///
/// # Safety
///
/// `context` is a thread's that faulted on an illegal instruction.
unsafe fn answer(context: &mut CONTEXT) -> (i32, Option<tally::Kind>, u64) {
    let site = context.Rip;
    let code = unsafe { code_at(site) };
    let Some(bytes) = code.first_chunk::<12>() else {
        return (CONTINUE_SEARCH, None, 0);
    };
    let opcode = [bytes[0], bytes[1], bytes[2]];
    if opcode == MONITORX {
        WAIT_FAULTS.fetch_add(1, Ordering::Relaxed);
        context.Rip = site + 3;
        note(site, "MONITORX");
        return (CONTINUE_EXECUTION, Some(tally::Kind::Monitor), 0);
    }
    if opcode == MWAITX {
        WAIT_FAULTS.fetch_add(1, Ordering::Relaxed);
        std::thread::yield_now();
        context.Rip = site + 3;
        note(site, "MWAITX");
        return (CONTINUE_EXECUTION, Some(tally::Kind::Wait), 0);
    }
    if opcode == RDPRU {
        let count = unsafe { core::arch::x86_64::_rdtsc() };
        context.Rax = count & 0xFFFF_FFFF;
        context.Rdx = count >> 32;
        context.Rip = site + 3;
        note(site, "RDPRU");
        return (CONTINUE_EXECUTION, Some(tally::Kind::Counter), 0);
    }
    if opcode != CLZERO {
        let answered = unsafe { rewrite::answer(context, &code) };
        let kind = (answered == CONTINUE_EXECUTION).then_some(tally::Kind::Sse4a);
        return (answered, kind, 0);
    }
    if let Some(found) = zeroing_loop(bytes) {
        let end = register(context, found.end);
        let mut cursor = context.Rax;
        let mut lines = 1;
        unsafe { zero_line(cursor) };
        cursor = cursor.wrapping_add(found.step);
        while cursor < end {
            unsafe { zero_line(cursor) };
            cursor = cursor.wrapping_add(found.step);
            lines += 1;
        }
        context.Rax = cursor;
        context.EFlags = compare_flags(context.EFlags, cursor, end);
        context.Rip = site + found.length;
        note(site, "a CLZERO zeroing loop");
        return (CONTINUE_EXECUTION, Some(tally::Kind::Loop), lines);
    }
    if let Some(tail) = ZERO_LOOPS.on().then(|| unsafe { tail_at(site) }).flatten() {
        let lines = unsafe { finish_tail(context, tail) };
        note(site, "a CLZERO zeroing loop of its own pointer");
        return (CONTINUE_EXECUTION, Some(tally::Kind::Loop), lines);
    }
    unsafe { zero_line(context.Rax) };
    context.Rip = site + 3;
    note(site, "a CLZERO line");
    (CONTINUE_EXECUTION, Some(tally::Kind::Line), 1)
}

/// The pointer loop whose `CLZERO` is at `site`, if the code around it is
/// one. `None` when the bytes before it are on a page that cannot be read.
///
/// # Safety
///
/// `site` is a faulting instruction's, so its own page can be read.
unsafe fn tail_at(site: u64) -> Option<Tail> {
    let head = site.checked_sub(TAIL_BEFORE)?;
    let start = usize::try_from(head).ok()?;
    if (head & !0xFFF) != (site & !0xFFF) && !ravana_sys::vm::readable(start, 1) {
        return None;
    }
    let code = unsafe { code_at(head) };
    zeroing_tail(code.first_chunk::<15>()?)
}

/// Finishes the pointer loop `tail` whose `CLZERO` faulted in `context`.
/// Zeroes the line in `rax` and every line the loop would still zero. Sets
/// `rax`, the pointer and the flags as the last pass does, and moves past
/// the loop. Returns the number of lines zeroed.
///
/// # Safety
///
/// The lines are writable game memory, as they are for the loop's own
/// `CLZERO`.
unsafe fn finish_tail(context: &mut CONTEXT, tail: Tail) -> u64 {
    let end = register(context, tail.end);
    let mut pointer = register(context, tail.pointer);
    let mut line = context.Rax;
    unsafe { zero_line(line) };
    let mut lines = 1;
    while pointer < end {
        line = pointer;
        pointer = pointer.wrapping_add(tail.step);
        unsafe { zero_line(line) };
        lines += 1;
    }
    context.Rax = line;
    set_register(context, tail.pointer, pointer);
    context.EFlags = compare_flags(context.EFlags, pointer, end);
    context.Rip += TAIL_AFTER;
    lines
}

/// Logs console instruction sites the first times they are met.
fn note(site: u64, what: &str) {
    if LOGGED.fetch_add(1, Ordering::Relaxed) < LOG_LIMIT {
        tracing::debug!(target: "cpu", site = format_args!("{site:#x}"), "done for the game: {what}");
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Once;

    use ravana_sys::cpu::Extension;

    use super::testing::Page;
    use super::{Loop, Tail, compare_flags, install, tally, zeroing_loop, zeroing_tail};

    /// The handler, installed once for these tests.
    static INSTALLED: Once = Once::new();

    /// A function of a start and an end, in `rcx` and `rdx`, made of
    /// `code`, on a page of its own kept for the test's sites; the page and
    /// the function.
    fn function(code: &[u8]) -> (Page, unsafe extern "system" fn(usize, usize) -> u64) {
        let page = Page::new();
        page.write(0, code);
        let function = unsafe {
            std::mem::transmute::<usize, unsafe extern "system" fn(usize, usize) -> u64>(page.base)
        };
        (page, function)
    }

    /// Runs `function` over `lines` lines of a buffer filled with 0xAA, the
    /// start on a line's edge: what it returns, the start, and whether each
    /// of the lines and the one after it reads zero.
    fn zeroed(
        function: unsafe extern "system" fn(usize, usize) -> u64,
        lines: usize,
    ) -> (u64, usize, Vec<bool>) {
        let mut buffer = vec![0xAA_u8; 64 * (lines + 2)];
        let start = (buffer.as_mut_ptr().addr() + 63) & !63;
        let returned = unsafe { function(start, start + 64 * lines) };
        let bytes = unsafe { std::slice::from_raw_parts(start as *const u8, 64 * (lines + 1)) };
        let read = bytes
            .chunks(64)
            .map(|line| line.iter().all(|&byte| byte == 0))
            .collect();
        (returned, start, read)
    }

    /// The pointer's zeroing loop is recognized in both forms of its move
    /// and its compare, with the upper registers; a loop of another shape,
    /// a pointer the add or the compare does not name, an end that is the
    /// pointer, `rax` as the pointer and a step of nothing are not.
    #[test]
    fn pointer_loops() {
        let high = [
            0x4C, 0x89, 0xC0, 0x49, 0x83, 0xC0, 0x40, 0x0F, 0x01, 0xFC, 0x49, 0x39, 0xD0, 0x72,
            0xF1,
        ];
        assert_eq!(
            zeroing_tail(&high),
            Some(Tail {
                pointer: 8,
                end: 2,
                step: 64
            })
        );
        let low = [
            0x48, 0x8B, 0xC1, 0x48, 0x83, 0xC1, 0x40, 0x0F, 0x01, 0xFC, 0x49, 0x3B, 0xC9, 0x72,
            0xF1,
        ];
        assert_eq!(
            zeroing_tail(&low),
            Some(Tail {
                pointer: 1,
                end: 9,
                step: 64
            })
        );
        let mut other = high;
        other[14] = 0xF0;
        assert_eq!(zeroing_tail(&other), None);
        let mut added = high;
        added[3] = 0x48;
        assert_eq!(zeroing_tail(&added), None);
        let mut itself = high;
        itself[10] = 0x4D;
        itself[12] = 0xC0;
        assert_eq!(zeroing_tail(&itself), None);
        let mut nothing = high;
        nothing[6] = 0;
        assert_eq!(zeroing_tail(&nothing), None);
        let rax = [
            0x48, 0x89, 0xC0, 0x48, 0x83, 0xC0, 0x40, 0x0F, 0x01, 0xFC, 0x48, 0x39, 0xD0, 0x72,
            0xF1,
        ];
        assert_eq!(zeroing_tail(&rax), None);
    }

    /// On a processor without `CLZERO`, a zeroing loop of its own pointer
    /// faults once at its `CLZERO` and is done whole: every line from the
    /// start to the end is zero, the line after it kept, `rax` the last line
    /// zeroed, and its site counted once a call.
    #[test]
    fn pointer_loops_are_done_whole() {
        if Extension::Clzero.is_supported() {
            return;
        }
        INSTALLED.call_once(install);
        let (page, tail) = function(&[
            0x4C, 0x8B, 0xC1, 0x4C, 0x89, 0xC0, 0x49, 0x83, 0xC0, 0x40, 0x0F, 0x01, 0xFC, 0x49,
            0x39, 0xD0, 0x72, 0xF1, 0xC3,
        ]);
        let site = page.at(10);
        let (returned, start, read) = zeroed(tail, 16);
        assert_eq!(returned, (start + 64 * 15) as u64);
        assert!(read[..16].iter().all(|&zero| zero), "{read:?}");
        assert!(!read[16]);
        assert_eq!(tally::faults_at(site), Some(1));
        let (_, _, read) = zeroed(tail, 1);
        assert!(read[0] && !read[1]);
        assert_eq!(tally::faults_at(site), Some(2));
        std::mem::forget(page);
    }

    /// On a processor without `CLZERO`, the zeroing loop at its `CLZERO`
    /// faults once and is done whole, `rax` left at the end; a `CLZERO`
    /// alone zeroes its one line.
    #[test]
    fn loops_and_lines_are_zeroed() {
        if Extension::Clzero.is_supported() {
            return;
        }
        INSTALLED.call_once(install);
        let (page, looped) = function(&[
            0x48, 0x89, 0xC8, 0x0F, 0x01, 0xFC, 0x48, 0x83, 0xC0, 0x40, 0x48, 0x39, 0xD0, 0x72,
            0xF4, 0xC3,
        ]);
        let (returned, start, read) = zeroed(looped, 8);
        assert_eq!(returned, (start + 64 * 8) as u64);
        assert!(read[..8].iter().all(|&zero| zero) && !read[8]);
        assert_eq!(tally::faults_at(page.at(3)), Some(1));
        let (line, alone) = function(&[0x48, 0x89, 0xC8, 0x0F, 0x01, 0xFC, 0xC3]);
        let (_, _, read) = zeroed(alone, 4);
        assert!(read[0] && !read[1]);
        assert_eq!(tally::faults_at(line.at(3)), Some(1));
        std::mem::forget(page);
        std::mem::forget(line);
    }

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
