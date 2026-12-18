//! Copies and merges of memory that may vanish under them: the game's
//! memory, which another thread may unmap, decommit or make read-only at
//! any moment, and among which Windows places thread stacks, each with a
//! guard page below. Each routine that touches such memory is a small leaf
//! in assembly whose instructions lie between two known labels; a fault
//! there is sent to the routine's failure exit, which reports it instead
//! of ending the process, and a guard page it set off is guarded again.
//! The process's fault handler does the sending ([`resume_failed`]);
//! [`install`] puts a plain one in place for programs and tests that have
//! no other, and none once the process's own says it is in place
//! ([`handled_by`]), so the plain one never runs before it.
//!
//! The merge kernel has an AVX2 form and a scalar one; the scalar one runs
//! where the processor lacks AVX2. A read of one to eight bytes has a
//! routine of one load for each width ([`load_u8`] to [`load_u64`]), where
//! a copy of so few bytes pays a string move's start.

#[cfg(test)]
mod tests;

use std::sync::{Mutex, OnceLock, PoisonError};

use crate::fault::{Access, Fault, Position, Verdict};

core::arch::global_asm!(
    ".globl ravana_safe_copy",
    ".globl ravana_safe_copy_end",
    ".globl ravana_safe_copy_out",
    ".p2align 4",
    "ravana_safe_copy:",
    "    mov r10, rsi",
    "    mov r11, rdi",
    "    mov rdi, rcx",
    "    mov rsi, rdx",
    "    mov rcx, r8",
    "    rep movsb",
    "    mov rsi, r10",
    "    mov rdi, r11",
    "    mov eax, 1",
    "    ret",
    "ravana_safe_copy_end:",
    "ravana_safe_copy_out:",
    "    mov rsi, r10",
    "    mov rdi, r11",
    "    xor eax, eax",
    "    ret",
    ".globl ravana_safe_put32",
    ".globl ravana_safe_put32_end",
    ".globl ravana_safe_put32_out",
    ".p2align 4",
    "ravana_safe_put32:",
    "    mov dword ptr [rcx], edx",
    "    mov eax, 1",
    "    ret",
    "ravana_safe_put32_end:",
    "ravana_safe_put32_out:",
    "    xor eax, eax",
    "    ret",
    ".globl ravana_safe_load8",
    ".globl ravana_safe_load8_end",
    ".globl ravana_safe_load8_out",
    ".p2align 4",
    "ravana_safe_load8:",
    "    movzx eax, byte ptr [rcx]",
    "ravana_safe_load8_end:",
    "    mov qword ptr [rdx], rax",
    "    mov eax, 1",
    "    ret",
    "ravana_safe_load8_out:",
    "    xor eax, eax",
    "    ret",
    ".globl ravana_safe_load16",
    ".globl ravana_safe_load16_end",
    ".globl ravana_safe_load16_out",
    ".p2align 4",
    "ravana_safe_load16:",
    "    movzx eax, word ptr [rcx]",
    "ravana_safe_load16_end:",
    "    mov qword ptr [rdx], rax",
    "    mov eax, 1",
    "    ret",
    "ravana_safe_load16_out:",
    "    xor eax, eax",
    "    ret",
    ".globl ravana_safe_load32",
    ".globl ravana_safe_load32_end",
    ".globl ravana_safe_load32_out",
    ".p2align 4",
    "ravana_safe_load32:",
    "    mov eax, dword ptr [rcx]",
    "ravana_safe_load32_end:",
    "    mov qword ptr [rdx], rax",
    "    mov eax, 1",
    "    ret",
    "ravana_safe_load32_out:",
    "    xor eax, eax",
    "    ret",
    ".globl ravana_safe_load64",
    ".globl ravana_safe_load64_end",
    ".globl ravana_safe_load64_out",
    ".p2align 4",
    "ravana_safe_load64:",
    "    mov rax, qword ptr [rcx]",
    "ravana_safe_load64_end:",
    "    mov qword ptr [rdx], rax",
    "    mov eax, 1",
    "    ret",
    "ravana_safe_load64_out:",
    "    xor eax, eax",
    "    ret",
    ".globl ravana_safe_merge_blocks",
    ".globl ravana_safe_merge_blocks_end",
    ".globl ravana_safe_merge_blocks_out",
    ".p2align 4",
    "ravana_safe_merge_blocks:",
    "    xor r10d, r10d",
    "    xor r11d, r11d",
    "    test r9, r9",
    "    jz 4f",
    "1:",
    "    vmovdqu ymm0, ymmword ptr [rdx]",
    "    vmovdqu ymm1, ymmword ptr [r8]",
    "    vpcmpeqb ymm2, ymm0, ymm1",
    "    vpmovmskb eax, ymm2",
    "    cmp eax, -1",
    "    je 3f",
    "    vmovdqu ymm3, ymmword ptr [rcx]",
    "    vpblendvb ymm4, ymm0, ymm3, ymm2",
    "    vpcmpeqd ymm5, ymm4, ymm3",
    "    vmovmskps eax, ymm5",
    "    xor eax, 0xFF",
    "    jz 2f",
    "    cmp eax, 0xFF",
    "    jne 5f",
    "    vmovdqu ymmword ptr [rcx], ymm4",
    "    jmp 6f",
    "5:",
    "    vpcmpeqd ymm2, ymm2, ymm2",
    "    vpxor ymm5, ymm5, ymm2",
    "    vpmaskmovd ymmword ptr [rcx], ymm5, ymm4",
    "6:",
    "    popcnt eax, eax",
    "    add r11, rax",
    "2:",
    "    inc r10",
    "    vmovdqu ymmword ptr [r8], ymm0",
    "3:",
    "    add rcx, 32",
    "    add rdx, 32",
    "    add r8, 32",
    "    dec r9",
    "    jnz 1b",
    "4:",
    "    mov rax, qword ptr [rsp + 40]",
    "    mov qword ptr [rax], r10",
    "    mov qword ptr [rax + 8], r11",
    "    vzeroupper",
    "    xor eax, eax",
    "    ret",
    "ravana_safe_merge_blocks_end:",
    "ravana_safe_merge_blocks_out:",
    "    mov rax, qword ptr [rsp + 40]",
    "    mov qword ptr [rax], r10",
    "    mov qword ptr [rax + 8], r11",
    "    vzeroupper",
    "    mov rax, r9",
    "    ret",
    ".globl ravana_safe_keys",
    ".globl ravana_safe_keys_end",
    ".globl ravana_safe_keys_out",
    ".p2align 4",
    "ravana_safe_keys:",
    "    test r8, r8",
    "    jz 3f",
    "1:",
    "    mov eax, dword ptr [rcx]",
    "    cmp eax, r9d",
    "    jne 2f",
    "    mov eax, dword ptr [rcx + 8]",
    "    shl rax, 32",
    "    mov r10d, dword ptr [rcx + 4]",
    "    or rax, r10",
    "    jmp 4f",
    "2:",
    "    xor eax, eax",
    "4:",
    "    mov qword ptr [rdx], rax",
    "    add rcx, 32",
    "    add rdx, 8",
    "    dec r8",
    "    jnz 1b",
    "3:",
    "    xor eax, eax",
    "    ret",
    "ravana_safe_keys_end:",
    "ravana_safe_keys_out:",
    "    mov rax, r8",
    "    ret",
    ".globl ravana_safe_changed_keys",
    ".globl ravana_safe_changed_keys_end",
    ".globl ravana_safe_changed_keys_out",
    ".p2align 4",
    "ravana_safe_changed_keys:",
    "    mov r10, qword ptr [rsp + 40]",
    "    xor r11d, r11d",
    "    test r8, r8",
    "    jz 3f",
    "1:",
    "    mov rax, qword ptr [rcx + 4]",
    "    cmp dword ptr [rcx], r9d",
    "    cmovne rax, r11",
    "    cmp rax, qword ptr [rdx]",
    "    jne 4f",
    "2:",
    "    add rcx, 32",
    "    add rdx, 8",
    "    dec r8",
    "    jnz 1b",
    "3:",
    "    mov rax, qword ptr [rsp + 48]",
    "    mov qword ptr [rax], r10",
    "    xor eax, eax",
    "    ret",
    "4:",
    "    mov qword ptr [rdx], rax",
    "    mov dword ptr [r10], r8d",
    "    add r10, 4",
    "    jmp 2b",
    "ravana_safe_changed_keys_end:",
    "ravana_safe_changed_keys_out:",
    "    mov rax, qword ptr [rsp + 48]",
    "    mov qword ptr [rax], r10",
    "    mov rax, r8",
    "    ret",
);

unsafe extern "C" {
    /// `rep movsb` of `len` bytes from `src` to `dst`: 1, or 0 when a page
    /// could not be read or written. `rsi` and `rdi` wait in `r10` and
    /// `r11`, so the routine never touches the stack.
    fn ravana_safe_copy(dst: usize, src: usize, len: usize) -> u32;
    /// The end of [`ravana_safe_copy`]'s faulting range.
    fn ravana_safe_copy_end();
    /// Where a fault in [`ravana_safe_copy`] resumes.
    fn ravana_safe_copy_out();
    /// Stores the dword `value` at `dst` with one store: 1, or 0 when the
    /// store faulted.
    fn ravana_safe_put32(dst: usize, value: u32) -> u32;
    /// The end of [`ravana_safe_put32`]'s faulting range.
    fn ravana_safe_put32_end();
    /// Where a fault in [`ravana_safe_put32`] resumes.
    fn ravana_safe_put32_out();
    /// The byte at `src` into `out`, zero-extended, with one load: 1, or 0
    /// when it could not be read.
    fn ravana_safe_load8(src: usize, out: *mut u64) -> u32;
    /// The end of [`ravana_safe_load8`]'s faulting range.
    fn ravana_safe_load8_end();
    /// Where a fault in [`ravana_safe_load8`] resumes.
    fn ravana_safe_load8_out();
    /// The two bytes at `src` into `out`, as [`ravana_safe_load8`].
    fn ravana_safe_load16(src: usize, out: *mut u64) -> u32;
    /// The end of [`ravana_safe_load16`]'s faulting range.
    fn ravana_safe_load16_end();
    /// Where a fault in [`ravana_safe_load16`] resumes.
    fn ravana_safe_load16_out();
    /// The four bytes at `src` into `out`, as [`ravana_safe_load8`].
    fn ravana_safe_load32(src: usize, out: *mut u64) -> u32;
    /// The end of [`ravana_safe_load32`]'s faulting range.
    fn ravana_safe_load32_end();
    /// Where a fault in [`ravana_safe_load32`] resumes.
    fn ravana_safe_load32_out();
    /// The eight bytes at `src` into `out`, as [`ravana_safe_load8`].
    fn ravana_safe_load64(src: usize, out: *mut u64) -> u32;
    /// The end of [`ravana_safe_load64`]'s faulting range.
    fn ravana_safe_load64_end();
    /// Where a fault in [`ravana_safe_load64`] resumes.
    fn ravana_safe_load64_out();
    /// The merge kernel over `blocks` 32-byte blocks (see [`merge`]):
    /// returns the blocks left, the faulting one included, and writes the
    /// blocks with new bytes and the dwords stored to `counts`.
    fn ravana_safe_merge_blocks(
        title: usize,
        now: usize,
        held: usize,
        blocks: usize,
        counts: *mut [u64; 2],
    ) -> u64;
    /// The end of [`ravana_safe_merge_blocks`]'s faulting range.
    fn ravana_safe_merge_blocks_end();
    /// Where a fault in [`ravana_safe_merge_blocks`] resumes.
    fn ravana_safe_merge_blocks_out();
    /// The keys of `count` 32-byte records from `records` into `keys` (see
    /// [`record_keys`]): returns the records left, the faulting one
    /// included, 0 when all were read.
    fn ravana_safe_keys(records: usize, keys: usize, count: usize, tag: u32) -> u64;
    /// The end of [`ravana_safe_keys`]'s faulting range.
    fn ravana_safe_keys_end();
    /// Where a fault in [`ravana_safe_keys`] resumes.
    fn ravana_safe_keys_out();
    /// The compare of `count` 32-byte records from `records` with the keys
    /// at `last` (see [`changed_keys`]): each record whose key differs has
    /// its key stored over the last one and the records left at it, itself
    /// included, stored as a dword at the cursor, which starts at `places`
    /// and moves on; the cursor's end is stored at `end`. Returns the
    /// records left, the faulting one included, 0 when all were read.
    fn ravana_safe_changed_keys(
        records: usize,
        last: usize,
        count: usize,
        tag: u32,
        places: usize,
        end: *mut usize,
    ) -> u64;
    /// The end of [`ravana_safe_changed_keys`]'s faulting range.
    fn ravana_safe_changed_keys_end();
    /// Where a fault in [`ravana_safe_changed_keys`] resumes.
    fn ravana_safe_changed_keys_out();
}

/// Whether the processor runs the AVX2 forms; asked once.
static WIDE: OnceLock<bool> = OnceLock::new();

/// Whether the plain handler is in place, once [`install`] asked.
static PLAIN: OnceLock<bool> = OnceLock::new();

/// Whether the process's own handler, which sends faults in the routines
/// to their failure exits, is in place ([`handled_by`]).
static HANDLED: Mutex<bool> = Mutex::new(false);

/// Bytes of one kernel block.
const BLOCK: usize = 32;

/// Whether the AVX2 forms run on this processor.
fn wide() -> bool {
    *WIDE.get_or_init(|| std::arch::is_x86_feature_detected!("avx2"))
}

/// One routine's faulting range and its failure exit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Routine {
    /// The first instruction.
    start: usize,
    /// Just past the last instruction that may fault.
    end: usize,
    /// Where a fault resumes.
    failed: usize,
}

/// Every routine that touches memory that may vanish.
fn routines() -> [Routine; 9] {
    [
        Routine {
            start: ravana_safe_copy as *const () as usize,
            end: ravana_safe_copy_end as *const () as usize,
            failed: ravana_safe_copy_out as *const () as usize,
        },
        Routine {
            start: ravana_safe_put32 as *const () as usize,
            end: ravana_safe_put32_end as *const () as usize,
            failed: ravana_safe_put32_out as *const () as usize,
        },
        Routine {
            start: ravana_safe_load8 as *const () as usize,
            end: ravana_safe_load8_end as *const () as usize,
            failed: ravana_safe_load8_out as *const () as usize,
        },
        Routine {
            start: ravana_safe_load16 as *const () as usize,
            end: ravana_safe_load16_end as *const () as usize,
            failed: ravana_safe_load16_out as *const () as usize,
        },
        Routine {
            start: ravana_safe_load32 as *const () as usize,
            end: ravana_safe_load32_end as *const () as usize,
            failed: ravana_safe_load32_out as *const () as usize,
        },
        Routine {
            start: ravana_safe_load64 as *const () as usize,
            end: ravana_safe_load64_end as *const () as usize,
            failed: ravana_safe_load64_out as *const () as usize,
        },
        Routine {
            start: ravana_safe_merge_blocks as *const () as usize,
            end: ravana_safe_merge_blocks_end as *const () as usize,
            failed: ravana_safe_merge_blocks_out as *const () as usize,
        },
        Routine {
            start: ravana_safe_keys as *const () as usize,
            end: ravana_safe_keys_end as *const () as usize,
            failed: ravana_safe_keys_out as *const () as usize,
        },
        Routine {
            start: ravana_safe_changed_keys as *const () as usize,
            end: ravana_safe_changed_keys_end as *const () as usize,
            failed: ravana_safe_changed_keys_out as *const () as usize,
        },
    ]
}

/// The routine whose faulting range holds the instruction at `at`.
pub fn routine_at(at: usize) -> Option<Routine> {
    routines()
        .into_iter()
        .find(|routine| (routine.start..routine.end).contains(&at))
}

/// Sends a fault inside one of the routines to that routine's failure
/// exit; false, with nothing changed, for a fault anywhere else. A guard
/// page the routine set off is guarded again first, as the touch took the
/// guard off and the page's owner counts on it: a stack whose guard is
/// gone no longer grows, and its thread faults past its last page.
pub fn resume_failed(fault: &mut Fault<'_>) -> bool {
    let Some(routine) = routine_at(fault.instruction()) else {
        return false;
    };
    if fault.is_guard_page()
        && let Some(address) = fault.address()
    {
        crate::vm::guard_again(address);
    }
    fault.set_instruction(routine.failed);
    true
}

/// The plain handler: a fault inside a routine resumes at its failure
/// exit, except a write fault whose page is writable by now, which runs
/// again; a guard page's alarm is no write fault, so its page is guarded
/// again and the routine fails.
fn plain(fault: &mut Fault<'_>) -> Verdict {
    if routine_at(fault.instruction()).is_none() {
        return Verdict::Pass;
    }
    let writable_now = fault.access() == Some(Access::Write)
        && fault
            .address()
            .is_some_and(|address| crate::vm::writable(address, 1));
    if !writable_now {
        resume_failed(fault);
    }
    Verdict::Resume
}

/// Puts the plain handler first in the process's chain, once; true when it
/// is in place or the process's own handler does its work. A process
/// whose own handler calls [`resume_failed`] does not need it: once that
/// handler is in place ([`handled_by`]) none is added, as one added after
/// it would run before it and fail the faults it would let through.
pub fn install() -> bool {
    *PLAIN.get_or_init(|| {
        place_plain(&HANDLED, || {
            crate::fault::add(plain, Position::First).is_some_and(|registration| {
                registration.keep();
                true
            })
        })
    })
}

/// Runs `put`, which puts the process's own handler first in its chain,
/// one that sends faults in the routines to their failure exits
/// ([`resume_failed`]) and lets through those it settles itself; once it
/// is in place [`install`] adds no plain handler, whichever is asked for
/// first. Whether `put` placed it.
pub fn handled_by(put: impl FnOnce() -> bool) -> bool {
    mark_handled(&HANDLED, put)
}

/// [`handled_by`] with `handled` noting whether the process's own handler
/// is in place: `put` runs under its lock, so a plain handler is never
/// added between the two.
fn mark_handled(handled: &Mutex<bool>, put: impl FnOnce() -> bool) -> bool {
    let mut handled = handled.lock().unwrap_or_else(PoisonError::into_inner);
    let placed = put();
    *handled |= placed;
    placed
}

/// [`install`]'s choice with `handled` noting whether the process's own
/// handler is in place: `add`, which puts the plain handler first, runs
/// only where it is not. Whether the routines' faults go to their exits.
fn place_plain(handled: &Mutex<bool>, add: impl FnOnce() -> bool) -> bool {
    let handled = handled.lock().unwrap_or_else(PoisonError::into_inner);
    *handled || add()
}

/// Copies `len` bytes from `src` to `dst`: false when a page of the source
/// could not be read or one of the destination written, after copying
/// some bytes perhaps. The destination must not be memory a Rust
/// reference covers.
pub fn copy(dst: usize, src: usize, len: usize) -> bool {
    len == 0 || unsafe { ravana_safe_copy(dst, src, len) } != 0
}

/// Fills `out` from `src`: false when a page could not be read.
pub fn read(src: usize, out: &mut [u8]) -> bool {
    copy(out.as_mut_ptr().addr(), src, out.len())
}

/// The byte at `src`, read with one load: none where it could not be read.
pub fn load_u8(src: usize) -> Option<u8> {
    let mut value = 0_u64;
    (unsafe { ravana_safe_load8(src, &raw mut value) } != 0)
        .then(|| u8::try_from(value).unwrap_or(0))
}

/// The two bytes at `src`, little-endian, read with one load: none where
/// they could not all be read.
pub fn load_u16(src: usize) -> Option<u16> {
    let mut value = 0_u64;
    (unsafe { ravana_safe_load16(src, &raw mut value) } != 0)
        .then(|| u16::try_from(value).unwrap_or(0))
}

/// The four bytes at `src`, little-endian, read with one load: none where
/// they could not all be read.
pub fn load_u32(src: usize) -> Option<u32> {
    let mut value = 0_u64;
    (unsafe { ravana_safe_load32(src, &raw mut value) } != 0)
        .then(|| u32::try_from(value).unwrap_or(0))
}

/// The eight bytes at `src`, little-endian, read with one load: none where
/// they could not all be read.
pub fn load_u64(src: usize) -> Option<u64> {
    let mut value = 0_u64;
    (unsafe { ravana_safe_load64(src, &raw mut value) } != 0).then_some(value)
}

/// The keys of the 32-byte records from `records`, one for each of
/// `keys`, read where they lie, each once: a record whose first dword is
/// `tag` gives its third dword above its second, any other 0. The records
/// read: all of them, or those before a page that could not be read.
pub fn record_keys(records: usize, tag: u32, keys: &mut [u64]) -> usize {
    if keys.is_empty() {
        return 0;
    }
    let left = unsafe { ravana_safe_keys(records, keys.as_mut_ptr().addr(), keys.len(), tag) };
    keys.len() - usize::try_from(left).unwrap_or(keys.len()).min(keys.len())
}

/// The most records [`changed_keys`] compares in one call.
const MOST_COMPARED: usize = 1 << 31;

/// Compares the 32-byte records from `records`, one for each of `last`,
/// with the keys `last` holds, each read where it lies as [`record_keys`]
/// reads it, with no branch on what a slot holds: each record whose key
/// differs gives `last` its key, and its place among the records goes into
/// `places`, in order from the start. Only as many records as `places` has
/// room for are compared. The records compared, all of them or those
/// before a page that could not be read, and the places found.
pub fn changed_keys(
    records: usize,
    tag: u32,
    last: &mut [u64],
    places: &mut [u32],
) -> (usize, usize) {
    let count = last.len().min(places.len()).min(MOST_COMPARED);
    if count == 0 {
        return (0, 0);
    }
    let start = places.as_mut_ptr().expose_provenance();
    let mut end = start;
    let left = unsafe {
        ravana_safe_changed_keys(
            records,
            last.as_mut_ptr().expose_provenance(),
            count,
            tag,
            start,
            &raw mut end,
        )
    };
    let found = end.saturating_sub(start) / size_of::<u32>();
    let total = u32::try_from(count).unwrap_or(u32::MAX);
    for place in places.iter_mut().take(found) {
        *place = total.wrapping_sub(*place);
    }
    let left = usize::try_from(left).unwrap_or(count).min(count);
    (count - left, found)
}

/// Copies `bytes` to `dst`: false when a page could not be written. The
/// destination must not be memory a Rust reference covers.
pub fn write(dst: usize, bytes: &[u8]) -> bool {
    copy(dst, bytes.as_ptr().addr(), bytes.len())
}

/// Stores the dword `value` at `dst` with one store: false when it
/// faulted.
fn put32(dst: usize, value: u32) -> bool {
    unsafe { ravana_safe_put32(dst, value) != 0 }
}

/// Whether `a` and `b` differ anywhere: four 32-byte groups compared at a
/// time as one OR of XORs, the first group that differs ending the search,
/// the tail byte by byte; slices of unequal length differ.
pub fn differ(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return true;
    }
    let (groups_a, tail_a) = a.as_chunks::<128>();
    let (groups_b, tail_b) = b.as_chunks::<128>();
    let found = groups_a.iter().zip(groups_b).any(|(left, right)| {
        let (words_left, _) = left.as_chunks::<8>();
        let (words_right, _) = right.as_chunks::<8>();
        words_left
            .iter()
            .zip(words_right)
            .fold(0_u64, |any, (x, y)| {
                any | (u64::from_le_bytes(*x) ^ u64::from_le_bytes(*y))
            })
            != 0
    });
    found || tail_a != tail_b
}

/// What [`merge`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Merged {
    /// Units where the card's bytes differed from the held ones: whole
    /// 32-byte blocks, and single bytes at unaligned ends.
    pub new_units: u64,
    /// Dwords (and single bytes) stored into the game's memory.
    pub stored: u64,
    /// Whether every read and store of the game's memory worked.
    pub reached: bool,
}

/// Puts into the game's memory at `title` every byte of `now` that differs
/// from `held`, and into `held` as well; every other byte of both stays.
/// The game's memory is read 32 bytes at a time just before the changed
/// dwords are stored, and only dwords that change are stored, so the
/// game's own writes beside them survive. The stretch lies in one 4 KiB
/// page. Where the game's memory could not be reached, `held` keeps its
/// bytes, or takes the card's with `take`.
pub fn merge(title: usize, now: &[u8], held: &mut [u8], take: bool) -> Merged {
    merge_with(title, now, held, take, wide())
}

/// [`merge`] with the AVX2 kernel (`wide`) or the scalar one.
fn merge_with(title: usize, now: &[u8], held: &mut [u8], take: bool, wide: bool) -> Merged {
    let len = now.len().min(held.len());
    let mut merged = Merged {
        reached: true,
        ..Merged::default()
    };
    let mut at = 0;
    while at < len {
        let address = title + at;
        let left = len - at;
        if !address.is_multiple_of(4) || left < 4 {
            merge_byte(address, now[at], &mut held[at], take, &mut merged);
            at += 1;
        } else if !address.is_multiple_of(BLOCK) || left < BLOCK {
            let reach = (address.next_multiple_of(BLOCK) - address).min(left) & !3;
            let part = if reach == 0 { left & !3 } else { reach };
            let range = at..at + part;
            merge_part(
                address,
                &now[range.clone()],
                &mut held[range],
                take,
                wide,
                &mut merged,
            );
            at += part;
        } else {
            let range = at..at + left / BLOCK * BLOCK;
            at = range.end;
            merge_blocks(
                address,
                &now[range.clone()],
                &mut held[range],
                take,
                wide,
                &mut merged,
            );
        }
    }
    merged
}

/// One byte of [`merge`] at an unaligned place.
fn merge_byte(address: usize, card: u8, held: &mut u8, take: bool, merged: &mut Merged) {
    if card == *held {
        return;
    }
    merged.new_units += 1;
    let mut title = [0_u8];
    let read = read(address, &mut title);
    let mut wrote = true;
    if read && title[0] != card {
        wrote = write(address, &[card]);
        merged.stored += u64::from(wrote);
    }
    let worked = read && wrote;
    merged.reached &= worked;
    if worked || take {
        *held = card;
    }
}

/// Whole dwords of [`merge`] inside one 32-byte block: run through the
/// kernel on the aligned block with zeros around them, which compare equal
/// and so change nothing.
fn merge_part(
    address: usize,
    now: &[u8],
    held: &mut [u8],
    take: bool,
    wide: bool,
    merged: &mut Merged,
) {
    let block = address & !(BLOCK - 1);
    let range = address - block..address - block + now.len();
    let mut card = [0_u8; BLOCK];
    let mut kept = [0_u8; BLOCK];
    card[range.clone()].copy_from_slice(now);
    kept[range.clone()].copy_from_slice(held);
    let mut one = Merged {
        reached: true,
        ..Merged::default()
    };
    merge_blocks(block, &card, &mut kept, false, wide, &mut one);
    merged.new_units += one.new_units;
    merged.stored += one.stored;
    merged.reached &= one.reached;
    let source = if !one.reached && take { &card } else { &kept };
    held.copy_from_slice(&source[range]);
}

/// Whole 32-byte blocks of [`merge`] at a 32-aligned `address`.
fn merge_blocks(
    address: usize,
    now: &[u8],
    held: &mut [u8],
    take: bool,
    wide: bool,
    merged: &mut Merged,
) {
    let blocks = now.len() / BLOCK;
    let (left, new_units, stored) = if wide {
        let mut counts = [0_u64; 2];
        let left = unsafe {
            ravana_safe_merge_blocks(
                address,
                now.as_ptr().addr(),
                held.as_mut_ptr().addr(),
                blocks,
                &raw mut counts,
            )
        };
        (
            usize::try_from(left).unwrap_or(blocks),
            counts[0],
            counts[1],
        )
    } else {
        merge_blocks_scalar(address, now, held)
    };
    merged.new_units += new_units;
    merged.stored += stored;
    if left > 0 {
        merged.reached = false;
        if take {
            let range = (blocks - left) * BLOCK..blocks * BLOCK;
            held[range.clone()].copy_from_slice(&now[range]);
        }
    }
}

/// The merge kernel without AVX2: each block read with one safe copy, its
/// changed dwords stored one at a time. Returns the blocks left, the
/// faulting one included, the blocks with new bytes and the dwords stored.
fn merge_blocks_scalar(address: usize, now: &[u8], held: &mut [u8]) -> (usize, u64, u64) {
    let blocks = now.len() / BLOCK;
    let (mut new_units, mut stored) = (0, 0);
    for index in 0..blocks {
        let range = index * BLOCK..(index + 1) * BLOCK;
        let (card, kept) = (&now[range.clone()], &mut held[range]);
        if card == &kept[..] {
            continue;
        }
        let block = address + index * BLOCK;
        let mut title = [0_u8; BLOCK];
        if !read(block, &mut title) {
            return (blocks - index, new_units, stored);
        }
        for dword in 0..BLOCK / 4 {
            let bytes = dword * 4..dword * 4 + 4;
            let mut value = [0_u8; 4];
            for (byte, slot) in bytes.clone().zip(value.iter_mut()) {
                *slot = if card[byte] == kept[byte] {
                    title[byte]
                } else {
                    card[byte]
                };
            }
            if value[..] != title[bytes] {
                if !put32(block + dword * 4, u32::from_le_bytes(value)) {
                    return (blocks - index, new_units, stored);
                }
                stored += 1;
            }
        }
        new_units += 1;
        kept.copy_from_slice(card);
    }
    (0, new_units, stored)
}
