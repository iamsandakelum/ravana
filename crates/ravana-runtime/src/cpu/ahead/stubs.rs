//! The machine code of the stubs that rewritten console instructions jump
//! to. Each stub does its instruction's work and falls through at its end,
//! where the instructions its jump covered and the jump back follow. Every
//! register and flag the instruction keeps is kept, `ymm0` whole: a
//! `CLZERO` line is zeroed with two 32-byte stores from a cleared `ymm0`,
//! kept on the stack meanwhile, and its flags are kept unless the
//! instruction after it writes them all.
//!
//! `MONITORX` and `MWAITX` become what the processor has. With `UMONITOR`
//! and `UMWAIT` the line is armed as the console arms it and the wait ends
//! when the line is written or at its deadline: the console's own time in
//! `ebx` where `ecx` asks for it, never more than [`WAIT_TICKS`]. Without
//! them `MONITORX` notes the line and a hash of its bytes in two of the
//! thread's TLS slots, and `MWAITX` spins on `pause` until the hash
//! changes or the time is up. Where no slot was free `MONITORX` does
//! nothing and `MWAITX` spins [`PAUSE_TICKS`] at most.

use ravana_sys::patch::rel32;

/// The most time-stamp ticks a rewritten `MWAITX` waits for its line: a
/// millisecond or two.
pub(super) const WAIT_TICKS: u32 = 1 << 22;

/// The most time-stamp ticks a rewritten `MWAITX` spins when no line is
/// watched: a microsecond or two.
pub(super) const PAUSE_TICKS: u32 = 1 << 12;

/// How a rewritten `MWAITX` waits, and what its `MONITORX` does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Wait {
    /// `UMONITOR` arms the line and `UMWAIT` waits on it, `cap` ticks at
    /// most.
    Umwait {
        /// The most ticks one wait lasts.
        cap: u32,
    },
    /// The line and a hash of it are kept in the thread's TLS slots at
    /// these offsets from `gs`, and `pause` spins until the hash changes.
    Poll {
        /// The slot of the line's address.
        address: u32,
        /// The slot of its hash.
        hash: u32,
    },
    /// `pause` spins for a short while.
    Pause,
}

/// `rax`.
const RAX: u8 = 0;

/// `rcx`.
const RCX: u8 = 1;

/// `rdx`.
const RDX: u8 = 2;

/// `rsp`.
const RSP: u8 = 4;

/// `rsi`.
const RSI: u8 = 6;

/// The stack a `CLZERO` stub takes: `ymm0` at 0 and its scratch register
/// at [`SCRATCH_AT`].
const ROOM: i8 = 48;

/// Where a `CLZERO` stub keeps its scratch register on the stack.
const SCRATCH_AT: u8 = 32;

/// `vpxor xmm0, xmm0, xmm0`, which clears all of `ymm0`.
const CLEAR_YMM0: [u8; 4] = [0xC5, 0xF9, 0xEF, 0xC0];

/// `add rax, 64`.
const NEXT_LINE: [u8; 4] = [0x48, 0x83, 0xC0, 0x40];

/// `rdtsc`, `shl rdx, 32` and `or rax, rdx`: the time-stamp counter in
/// `rax`.
const READ_CLOCK: [u8; 9] = [0x0F, 0x31, 0x48, 0xC1, 0xE2, 0x20, 0x48, 0x09, 0xD0];

/// `cmp ebx, edx` and `cmovb edx, ebx`: the shorter of the two times in
/// `edx`.
const SHORTER: [u8; 5] = [0x39, 0xD3, 0x0F, 0x42, 0xD3];

/// `add rax, rdx`.
const ADD_RDX: [u8; 3] = [0x48, 0x01, 0xD0];

/// `mov rdx, rax` and `shr rdx, 32`: a deadline in `rax` split into
/// `edx:eax`.
const SPLIT: [u8; 7] = [0x48, 0x89, 0xC2, 0x48, 0xC1, 0xEA, 0x20];

/// `mov ecx, 1`: `UMWAIT`'s lighter state, which wakes faster.
const LIGHT: [u8; 5] = [0xB9, 0x01, 0x00, 0x00, 0x00];

/// `umwait ecx`.
const UMWAIT: [u8; 4] = [0xF2, 0x0F, 0xAE, 0xF1];

/// `umonitor rax`.
const UMONITOR: [u8; 4] = [0xF3, 0x0F, 0xAE, 0xF0];

/// The address-size prefix: `eax` in place of `rax`.
const NARROW: u8 = 0x67;

/// `mov rdi, rax`.
const DEADLINE_IN_RDI: [u8; 3] = [0x48, 0x89, 0xC7];

/// `cmp rax, rdi`.
const PAST_RDI: [u8; 3] = [0x48, 0x39, 0xF8];

/// `pause`.
const SPIN: [u8; 2] = [0xF3, 0x90];

/// `test rsi, rsi`.
const ANY_LINE: [u8; 3] = [0x48, 0x85, 0xF6];

/// `pushfq`, `push rax`, `push rdx` and `push rcx`.
const KEEP_FOUR: [u8; 4] = [0x9C, 0x50, 0x52, 0x51];

/// `pop rcx`, `pop rdx`, `pop rax` and `popfq`.
const RESTORE_FOUR: [u8; 4] = [0x59, 0x5A, 0x58, 0x9D];

/// [`KEEP_FOUR`], then `push rsi` and `push rdi`.
const KEEP_SIX: [u8; 6] = [0x9C, 0x50, 0x52, 0x51, 0x56, 0x57];

/// `pop rdi` and `pop rsi`, then [`RESTORE_FOUR`].
const RESTORE_SIX: [u8; 6] = [0x5F, 0x5E, 0x59, 0x5A, 0x58, 0x9D];

/// `pushfq`, `push rcx` and `push rdx`.
const KEEP_LINE_REGISTERS: [u8; 3] = [0x9C, 0x51, 0x52];

/// `pop rdx`, `pop rcx` and `popfq`.
const RESTORE_LINE_REGISTERS: [u8; 3] = [0x5A, 0x59, 0x9D];

/// `pushfq`.
const PUSH_FLAGS: u8 = 0x9C;

/// `popfq`.
const POP_FLAGS: u8 = 0x9D;

/// The opcode of `jb rel8`.
const BELOW: u8 = 0x72;

/// The opcode of `jz rel8`.
const ZERO: u8 = 0x74;

/// The opcode of `jnz rel8`.
const NOT_ZERO: u8 = 0x75;

/// The opcode of `jmp rel32`.
const JUMP: u8 = 0xE9;

/// `lea rsp, [rsp + bytes]`, which leaves the flags alone.
fn move_stack(code: &mut Vec<u8>, bytes: i8) {
    code.extend([0x48, 0x8D, 0x64, 0x24, bytes.cast_unsigned()]);
}

/// `vmovdqu [rsp + at], ymm0`.
fn keep_ymm0(code: &mut Vec<u8>, at: u8) {
    code.extend([0xC5, 0xFE, 0x7F, 0x44, 0x24, at]);
}

/// `vmovdqu ymm0, [rsp + at]`.
fn restore_ymm0(code: &mut Vec<u8>, at: u8) {
    code.extend([0xC5, 0xFE, 0x6F, 0x44, 0x24, at]);
}

/// `mov [rsp + at], register`, for `rax` to `rdi`.
fn keep(code: &mut Vec<u8>, register: u8, at: u8) {
    code.extend([0x48, 0x89, 0x44 | (register << 3), 0x24, at]);
}

/// `mov register, [rsp + at]`, for `rax` to `rdi`.
fn restore(code: &mut Vec<u8>, register: u8, at: u8) {
    code.extend([0x48, 0x8B, 0x44 | (register << 3), 0x24, at]);
}

/// `register` set to the line holding the address in `rax`, or in `eax`
/// when `narrow`: `mov register, rax` and `and register, -64`, for `rcx`
/// or `rdx`. The `and` changes the flags.
fn line_of_rax(code: &mut Vec<u8>, register: u8, narrow: bool) {
    if !narrow {
        code.push(0x48);
    }
    code.extend([0x89, 0xC0 | register]);
    code.extend([0x48, 0x83, 0xE0 | register, 0xC0]);
}

/// `vmovdqa [register], ymm0` and `vmovdqa [register + 32], ymm0`: the
/// line at `register`, `rcx` or `rdx`, zeroed by a cleared `ymm0`.
fn zero_line_at(code: &mut Vec<u8>, register: u8) {
    code.extend([0xC5, 0xFD, 0x7F, register]);
    code.extend([0xC5, 0xFD, 0x7F, 0x40 | register, 0x20]);
}

/// `cmp rax, limit`, for any general register `limit`.
fn compare_rax(code: &mut Vec<u8>, limit: u8) {
    code.extend([0x48 | ((limit >> 3) << 2), 0x39, 0xC0 | ((limit & 7) << 3)]);
}

/// A short branch of `opcode` back to `target`, an offset in `code`;
/// `None` when it is out of a short branch's reach.
fn branch_back(code: &mut Vec<u8>, opcode: u8, target: usize) -> Option<()> {
    let after = code.len() + 2;
    let distance =
        i8::try_from(isize::try_from(target).ok()? - isize::try_from(after).ok()?).ok()?;
    code.extend([opcode, distance.cast_unsigned()]);
    Some(())
}

/// A short branch of `opcode` whose distance [`land`] fills in later; the
/// offset of that distance.
fn branch_ahead(code: &mut Vec<u8>, opcode: u8) -> usize {
    code.extend([opcode, 0]);
    code.len() - 1
}

/// Aims the short branch whose distance is at `distance` at the end of
/// `code`; `None` when it is out of reach.
fn land(code: &mut [u8], distance: usize) -> Option<()> {
    let span = i8::try_from(code.len().checked_sub(distance + 1)?).ok()?;
    *code.get_mut(distance)? = span.cast_unsigned();
    Some(())
}

/// `edx` set to the time a wait may last: `cap` ticks, or `ebx`'s where
/// the `ecx` kept at `[rsp + at]` asks for its timer and `ebx` is
/// shorter. The flags change.
fn time_allowed(code: &mut Vec<u8>, at: u8, cap: u32) {
    code.push(0xBA);
    code.extend(cap.to_le_bytes());
    code.extend([0xF6, 0x44, 0x24, at, 0x02, ZERO, 0x05]);
    code.extend(SHORTER);
}

/// `op register, gs:[offset]`, or the other way, by `op`: a quadword of
/// the thread's own block.
fn thread_slot(code: &mut Vec<u8>, op: u8, register: u8, offset: u32) {
    code.extend([0x65, 0x48, op, 0x04 | (register << 3), 0x25]);
    code.extend(offset.to_le_bytes());
}

/// `register` set to the eight quadwords of the line at `base` folded by
/// exclusive or: `mov register, [base]`, then `xor register, [base + 8k]`
/// for k from 1 to 7. `base` is neither `rsp` nor `rbp`.
fn fold_line(code: &mut Vec<u8>, register: u8, base: u8) {
    code.extend([0x48, 0x8B, (register << 3) | base]);
    for step in 1..8_u8 {
        code.extend([0x48, 0x33, 0x40 | (register << 3) | base, 8 * step]);
    }
}

/// A `CLZERO`'s work: the line holding the address in `rax`, or in `eax`
/// when `narrow`, zeroed, every register kept, and the flags too when
/// `keep_flags`.
pub(super) fn zero_line(narrow: bool, keep_flags: bool) -> Vec<u8> {
    let mut code = Vec::with_capacity(64);
    move_stack(&mut code, -ROOM);
    keep_ymm0(&mut code, 0);
    keep(&mut code, RCX, SCRATCH_AT);
    if keep_flags {
        code.push(PUSH_FLAGS);
    }
    line_of_rax(&mut code, RCX, narrow);
    if keep_flags {
        code.push(POP_FLAGS);
    }
    code.extend(CLEAR_YMM0);
    zero_line_at(&mut code, RCX);
    restore_ymm0(&mut code, 0);
    restore(&mut code, RCX, SCRATCH_AT);
    move_stack(&mut code, ROOM);
    code
}

/// A `CLZERO` loop's work, `clzero`, `add rax, 64`, `cmp rax, limit` and
/// `jb` back, run whole: every line from the one `rax` holds zeroed, `rax`
/// and the flags left as the loop's last compare leaves them. `None` for a
/// limit of `rax`, `rsp` or no register.
pub(super) fn zero_loop(limit: u8) -> Option<Vec<u8>> {
    if limit == RAX || limit == RSP || limit > 15 {
        return None;
    }
    let scratch = if limit == RCX { RDX } else { RCX };
    let mut code = Vec::with_capacity(80);
    move_stack(&mut code, -ROOM);
    keep_ymm0(&mut code, 0);
    keep(&mut code, scratch, SCRATCH_AT);
    code.extend(CLEAR_YMM0);
    let top = code.len();
    line_of_rax(&mut code, scratch, false);
    zero_line_at(&mut code, scratch);
    code.extend(NEXT_LINE);
    compare_rax(&mut code, limit);
    branch_back(&mut code, BELOW, top)?;
    restore_ymm0(&mut code, 0);
    restore(&mut code, scratch, SCRATCH_AT);
    move_stack(&mut code, ROOM);
    Some(code)
}

/// A `MONITORX`'s work under `wait`, its address in `rax`, or in `eax`
/// when `narrow`: `UMONITOR` on it, or its line and hash noted in the
/// thread's slots; `None` for [`Wait::Pause`], which has no line to arm.
pub(super) fn arm(wait: Wait, narrow: bool) -> Option<Vec<u8>> {
    let mut code = Vec::with_capacity(64);
    match wait {
        Wait::Umwait { .. } => {
            if narrow {
                code.push(NARROW);
            }
            code.extend(UMONITOR);
        }
        Wait::Poll { address, hash } => {
            code.extend(KEEP_LINE_REGISTERS);
            line_of_rax(&mut code, RCX, narrow);
            fold_line(&mut code, RDX, RCX);
            thread_slot(&mut code, 0x89, RCX, address);
            thread_slot(&mut code, 0x89, RDX, hash);
            code.extend(RESTORE_LINE_REGISTERS);
        }
        Wait::Pause => return None,
    }
    Some(code)
}

/// An `MWAITX`'s work under `wait`, every register and flag kept: `UMWAIT`
/// up to its deadline, or `pause` until the noted line's hash changes or
/// the time allowed is up. `None` only when its own branches would not
/// reach, which they always do.
pub(super) fn wait_for_line(wait: Wait) -> Option<Vec<u8>> {
    let mut code = Vec::with_capacity(128);
    if let Wait::Umwait { cap } = wait {
        code.extend(KEEP_FOUR);
        code.extend(READ_CLOCK);
        time_allowed(&mut code, 0, cap);
        code.extend(ADD_RDX);
        code.extend(SPLIT);
        code.extend(LIGHT);
        code.extend(UMWAIT);
        code.extend(RESTORE_FOUR);
        return Some(code);
    }
    let polled = match wait {
        Wait::Poll { address, hash } => Some((address, hash)),
        _ => None,
    };
    code.extend(KEEP_SIX);
    code.extend(READ_CLOCK);
    time_allowed(
        &mut code,
        16,
        if polled.is_some() {
            WAIT_TICKS
        } else {
            PAUSE_TICKS
        },
    );
    code.extend(ADD_RDX);
    code.extend(DEADLINE_IN_RDI);
    if let Some((address, _)) = polled {
        thread_slot(&mut code, 0x8B, RSI, address);
    }
    let top = code.len();
    code.extend(SPIN);
    let mut changed = None;
    if let Some((_, hash)) = polled {
        code.extend(ANY_LINE);
        let none = branch_ahead(&mut code, ZERO);
        fold_line(&mut code, RAX, RSI);
        thread_slot(&mut code, 0x3B, RAX, hash);
        changed = Some(branch_ahead(&mut code, NOT_ZERO));
        land(&mut code, none)?;
    }
    code.extend(READ_CLOCK);
    code.extend(PAST_RDI);
    branch_back(&mut code, BELOW, top)?;
    if let Some(changed) = changed {
        land(&mut code, changed)?;
    }
    if let Some((address, _)) = polled {
        thread_slot(&mut code, 0xC7, RAX, address);
        code.extend(0_u32.to_le_bytes());
    }
    code.extend(RESTORE_SIX);
    Some(code)
}

/// A no-op of `length` bytes, for a `MONITORX` with nothing to arm.
pub(super) const fn no_op(length: usize) -> Option<&'static [u8]> {
    match length {
        3 => Some(&[0x0F, 0x1F, 0x00]),
        4 => Some(&[0x0F, 0x1F, 0x40, 0x00]),
        _ => None,
    }
}

/// `jmp rel32` at `from` to `to`; `None` when out of reach.
pub(super) fn jump(from: u64, to: u64) -> Option<[u8; 5]> {
    let distance = rel32(from.checked_add(5)?, to)?;
    let [a, b, c, d] = distance;
    Some([JUMP, a, b, c, d])
}
