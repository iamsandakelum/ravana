//! Detours: Ravana's code in place of a game function that stays
//! callable. The jump written over the function's first instructions
//! leads to a relay near it, the relay to the hook, and the instructions
//! the jump covered run, moved, in front of a jump back to the rest of the
//! function, for the hook to call the function as it was.
//!
//! ```text
//! function:  jmp relay              ; E9 rel32, int3 over the rest
//! relay:     jmp [rip+0]; hook
//! original:  the covered instructions, RIP-relative operands aimed again
//!            jmp [rip+0]; function + their length
//! ```
//!
//! No instruction is decoded. The caller names the covered bytes, whole
//! instructions of five bytes or more from the one build the change is
//! for, and they are compared with the code before anything is written,
//! so another build is refused rather than broken. A covered instruction
//! may hold a RIP-relative operand, whose displacement the caller places;
//! a relative branch or call may not be covered, nor an instruction
//! another branch lands on. No register is touched on either way, and the
//! function's frame and unwind data are its own past the covered bytes.

use std::sync::atomic::{AtomicUsize, Ordering};

use super::{
    CALL, EXECUTE_READ_WRITE, JUMP, PatchError, STUB_BYTES, holds, place, rel32, settle, stub,
};
use crate::vm;

/// The most bytes a change covers: a five-byte jump may end inside an
/// instruction of up to fifteen.
const MOST_COVERED: usize = 19;

/// `int3`, over covered bytes past a jump.
const TRAP: u8 = 0xCC;

/// `nop`, over covered bytes past a call.
const NOP: u8 = 0x90;

/// Puts `hook` in place of the function at `target`, whose first bytes are
/// `covered`, and stores in `original` the address that runs the function
/// as it was, before any call can reach the hook. `moved` holds the offsets
/// in `covered` of the 32-bit displacements of RIP-relative operands. On an
/// error the function is as it was.
///
/// # Errors
///
/// Returns why nothing was written: `covered` is not 5 to 19 bytes or a
/// displacement lies past it, the code there is other code, no relay fits
/// within reach, an operand would be out of reach of its moved instruction,
/// or the code cannot be made writable.
///
/// # Safety
///
/// `target` starts a function in mapped code whose first `covered.len()`
/// bytes are whole instructions no branch lands on and holding no relative
/// branch or call; `hook` has the function's signature and lives as long as
/// the process; no thread runs those bytes while they change.
pub unsafe fn detour(
    target: usize,
    covered: &[u8],
    moved: &[usize],
    hook: usize,
    original: &AtomicUsize,
) -> Result<(), PatchError> {
    let length = covered.len();
    if !(5..=MOST_COVERED).contains(&length) || moved.iter().any(|&at| at + 4 > length) {
        return Err(PatchError::Unplaced);
    }
    if !holds(target, covered) {
        return Err(PatchError::Mismatch);
    }
    let site = u64::try_from(target).map_err(|_| PatchError::OutOfReach)?;
    let to = u64::try_from(hook).map_err(|_| PatchError::OutOfReach)?;
    let room = u64::try_from(2 * STUB_BYTES + length).map_err(|_| PatchError::Unplaced)?;
    let relay = place(site, room, |at| relay_code(at, (site, covered, moved), to))?;
    let jump = rel32(site + 5, relay).ok_or(PatchError::OutOfReach)?;
    let resumes = usize::try_from(relay).map_err(|_| PatchError::OutOfReach)? + STUB_BYTES;
    original.store(resumes, Ordering::Release);
    unsafe { write_over(target, &entry(JUMP, jump, length, TRAP)) }
}

/// The code of a relay placed at `at` for the function at `site`: the
/// jump on to `hook`, the `covered` instructions with the displacements at
/// `moved` aimed from where they are now at what they addressed, and the
/// jump back to the rest of the function; none when an operand is out of
/// reach from there.
fn relay_code(
    at: u64,
    (site, covered, moved): (u64, &[u8], &[usize]),
    hook: u64,
) -> Option<Vec<u8>> {
    let copy = at + u64::try_from(STUB_BYTES).ok()?;
    let mut code = Vec::with_capacity(2 * STUB_BYTES + covered.len());
    code.extend_from_slice(&stub(hook));
    code.extend_from_slice(covered);
    for &offset in moved {
        let field = STUB_BYTES + offset;
        let old = i32::from_le_bytes(code.get(field..field + 4)?.try_into().ok()?);
        let after = u64::try_from(offset).ok()? + 4;
        let aimed = (site + after).wrapping_add_signed(i64::from(old));
        code.get_mut(field..field + 4)?
            .copy_from_slice(&rel32(copy + after, aimed)?);
    }
    code.extend_from_slice(&stub(site + u64::try_from(covered.len()).ok()?));
    Some(code)
}

/// `length` bytes of code, at least five: `opcode` and the 32-bit
/// `offset`, then `fill`.
fn entry(opcode: u8, offset: [u8; 4], length: usize, fill: u8) -> Vec<u8> {
    let mut code = vec![fill; length.max(5)];
    code[0] = opcode;
    code[1..5].copy_from_slice(&offset);
    code
}

/// Writes `code` over the bytes at `target`, made writable for the write
/// and given their protection back, and settles it.
///
/// # Safety
///
/// `target` is mapped code `code` may stand in, no thread running it.
unsafe fn write_over(target: usize, code: &[u8]) -> Result<(), PatchError> {
    let old = unsafe { vm::protect(target, code.len(), EXECUTE_READ_WRITE) }
        .map_err(|_| PatchError::Unwritable)?;
    unsafe { std::ptr::copy_nonoverlapping(code.as_ptr(), target as *mut u8, code.len()) };
    let _ = unsafe { vm::protect(target, code.len(), old) };
    settle(target, code.len());
    Ok(())
}

/// Puts `hook` in place of the function at `target` for good: its entry,
/// whose first bytes are `covered`, jumps to the hook, through a stub near
/// it when the hook is out of a jump's reach, and nothing that runs the
/// function as it was is kept, so the covered bytes may hold relative
/// branches and RIP-relative operands. On an error the function is as it
/// was.
///
/// # Errors
///
/// Returns why nothing was written, as [`detour`] does.
///
/// # Safety
///
/// `target` starts a function in mapped code of five bytes or more whose
/// first bytes are `covered`, whole instructions; `hook` does all the
/// function did that its callers rely on and lives as long as the process;
/// no thread runs those bytes while they change.
pub unsafe fn replace(target: usize, covered: &[u8], hook: usize) -> Result<(), PatchError> {
    if !(5..=MOST_COVERED).contains(&covered.len()) {
        return Err(PatchError::Unplaced);
    }
    if !holds(target, covered) {
        return Err(PatchError::Mismatch);
    }
    let site = u64::try_from(target).map_err(|_| PatchError::OutOfReach)?;
    let to = u64::try_from(hook).map_err(|_| PatchError::OutOfReach)?;
    let jump = if let Some(jump) = rel32(site + 5, to) {
        jump
    } else {
        let length = u64::try_from(STUB_BYTES).map_err(|_| PatchError::Unplaced)?;
        let near = place(site, length, |_| Some(stub(to).to_vec()))?;
        rel32(site + 5, near).ok_or(PatchError::OutOfReach)?
    };
    unsafe { write_over(target, &entry(JUMP, jump, covered.len(), TRAP)) }
}

/// Writes `new` over the bytes `old` of code at `target`, whole
/// instructions of the same length. On an error the code is as it was.
///
/// # Errors
///
/// Returns why nothing was written: the lengths differ or are 0, the code
/// there is other code, or it cannot be made writable.
///
/// # Safety
///
/// `target` is mapped code whose bytes `old` are whole instructions and
/// `new` code that may stand there; no thread runs those bytes while they
/// change.
pub unsafe fn rewrite(target: usize, old: &[u8], new: &[u8]) -> Result<(), PatchError> {
    if old.is_empty() || new.len() != old.len() {
        return Err(PatchError::Unplaced);
    }
    if !holds(target, old) {
        return Err(PatchError::Mismatch);
    }
    unsafe { write_over(target, new) }
}

/// Places `stub_code`, position-independent code ending in `ret` that does
/// what the instructions `old` at `target` did and more, near `target`,
/// and writes a call to it over `old`, `nop`s over the rest. On an error
/// the code is as it was.
///
/// # Errors
///
/// Returns why nothing was written: `old` is not 5 to 19 bytes, the code
/// there is other code, no room is within reach, or it cannot be made
/// writable.
///
/// # Safety
///
/// `target` is mapped code whose bytes `old` are whole instructions no
/// branch enters past their first; `stub_code` may run in their place and
/// keeps every register the code after them needs; no thread runs those
/// bytes while they change.
pub unsafe fn call_stub(target: usize, old: &[u8], stub_code: &[u8]) -> Result<(), PatchError> {
    if !(5..=MOST_COVERED).contains(&old.len()) {
        return Err(PatchError::Unplaced);
    }
    if !holds(target, old) {
        return Err(PatchError::Mismatch);
    }
    let site = u64::try_from(target).map_err(|_| PatchError::OutOfReach)?;
    let length = u64::try_from(stub_code.len()).map_err(|_| PatchError::Unplaced)?;
    let at = place(site, length, |_| Some(stub_code.to_vec()))?;
    let call = rel32(site + 5, at).ok_or(PatchError::OutOfReach)?;
    unsafe { write_over(target, &entry(CALL, call, old.len(), NOP)) }
}

#[cfg(test)]
mod tests;
