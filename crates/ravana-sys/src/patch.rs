//! Changes to the game's code and data that lead it into Ravana: a call or
//! jump sent to a stub near it, and a pointer swapped for another. Each
//! change first checks the bytes it replaces and writes nothing when they
//! differ.
//!
//! Stubs and other code the game's code jumps to live in executable
//! regions within a 32-bit jump of the places that jump, reserved as
//! needed and kept for the process's life. Regions stay executable while
//! code is written into them, for the code other threads may be running
//! there. Code that keeps a frame of its own on the stack is placed with
//! unwind data after it, registered with Windows, so a stack walked
//! through it, a crash report's or a debugger's, finds its caller.

use std::ffi::c_void;
use std::sync::{Mutex, PoisonError};

use windows::Win32::System::Diagnostics::Debug::{
    FlushInstructionCache, IMAGE_RUNTIME_FUNCTION_ENTRY, IMAGE_RUNTIME_FUNCTION_ENTRY_0,
    RtlAddFunctionTable,
};
use windows::Win32::System::Threading::{FlushProcessWriteBuffers, GetCurrentProcess};

use crate::vm::{self, Placement};

pub mod detour;

/// Bytes of executable memory reserved at a time.
const REGION: u64 = 64 << 10;

/// How far from a site its region is looked for first.
const CLOSE: u64 = 256 << 20;

/// The furthest a region may start or end from its site, well inside a
/// 32-bit jump's reach.
const REACH: u64 = (1 << 31) - (1 << 20);

/// Windows' allocation granularity.
const GRANULE: u64 = 64 << 10;

/// `MEM_COMMIT | MEM_RESERVE`.
const COMMIT_RESERVE: u32 = 0x3000;

/// `PAGE_EXECUTE_READ`.
const EXECUTE_READ: u32 = 0x20;

/// `PAGE_EXECUTE_READWRITE`.
pub const EXECUTE_READ_WRITE: u32 = 0x40;

/// `PAGE_READWRITE`.
const READ_WRITE: u32 = 0x04;

/// The opcode of `call rel32`.
const CALL: u8 = 0xE8;

/// The opcode of `jmp rel32`.
const JUMP: u8 = 0xE9;

/// Bytes of a stub: `jmp [rip+0]` and the address it goes to.
pub const STUB_BYTES: usize = 14;

/// `int3`, between placed code and its unwind data.
const PAD: u8 = 0xCC;

/// The first byte of unwind data: version 1, no handler.
const UNWIND_VERSION: u8 = 1;

/// `UWOP_ALLOC_SMALL`: 8 to 128 bytes taken from the stack, in eights.
const ALLOC_SMALL: u8 = 2;

/// Bytes of a [`Frame`]'s unwind data: its head and two code slots, one
/// used, as the count of slots is even.
const UNWIND_BYTES: usize = 8;

/// Why a change was not made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum PatchError {
    /// The bytes there are not the ones expected.
    #[error("its bytes are not the ones expected")]
    Mismatch,
    /// The bytes there cannot be read.
    #[error("it cannot be read")]
    Unreadable,
    /// The bytes there cannot be made writable.
    #[error("it cannot be made writable")]
    Unwritable,
    /// No memory within reach is free.
    #[error("no memory within a jump of it is free")]
    NoRoom,
    /// The code to place could not be made for the place found, or
    /// outgrew its room.
    #[error("its code cannot be placed")]
    Unplaced,
    /// A jump cannot reach.
    #[error("it is out of a 32-bit jump's reach")]
    OutOfReach,
    /// Windows refused the unwind data of code placed.
    #[error("its unwind data was refused")]
    Unregistered,
}

/// The frame placed code keeps on the stack, for its unwind data: its
/// first instructions, the prolog, put `bytes` below its return address,
/// which stay there until it returns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Frame {
    /// The bytes of the prolog.
    pub prolog: u8,
    /// The bytes the prolog puts on the stack: 8 to 128, in eights.
    pub bytes: u8,
}

impl Frame {
    /// Its unwind data: the head, with the prolog's bytes and one code,
    /// that code, `UWOP_ALLOC_SMALL` at the prolog's end, and the unused
    /// slot; none for bytes it cannot give.
    fn unwind_data(self) -> Option<[u8; UNWIND_BYTES]> {
        if !(8..=128).contains(&self.bytes) || !self.bytes.is_multiple_of(8) {
            return None;
        }
        let small = ((self.bytes / 8 - 1) << 4) | ALLOC_SMALL;
        Some([UNWIND_VERSION, self.prolog, 1, 0, self.prolog, small, 0, 0])
    }
}

/// A region and the bytes used in it.
#[derive(Debug, Clone, Copy)]
struct Region {
    /// Its first byte.
    base: u64,
    /// Bytes used.
    used: u64,
}

/// The regions, held while code is placed.
static REGIONS: Mutex<Vec<Region>> = Mutex::new(Vec::new());

/// Writes the `length` bytes of code `build` makes for the address it is
/// given into a region within reach of `site`, 16-byte aligned, and returns
/// that address.
///
/// # Errors
///
/// Returns why when `build` makes nothing for the address, its code is
/// longer than `length`, or no memory near `site` is free or writable.
pub fn place(
    site: u64,
    length: u64,
    build: impl FnOnce(u64) -> Option<Vec<u8>>,
) -> Result<u64, PatchError> {
    let mut regions = REGIONS.lock().unwrap_or_else(PoisonError::into_inner);
    let found = regions
        .iter()
        .position(|region| fits(*region, site, length));
    let number = if let Some(number) = found {
        number
    } else {
        regions.push(Region {
            base: reserve(site)?,
            used: 0,
        });
        regions.len() - 1
    };
    let region = &mut regions[number];
    let at = region.base + region.used;
    let code = build(at).ok_or(PatchError::Unplaced)?;
    if u64::try_from(code.len())
        .ok()
        .is_none_or(|written| written > length)
    {
        return Err(PatchError::Unplaced);
    }
    write_code(at, &code)?;
    region.used += length.next_multiple_of(16);
    Ok(at)
}

/// Places the code `build` makes for the address it is given, at most
/// `length` bytes, as [`place`] does, with unwind data after it giving it
/// `frame`, registered with Windows for the process's life; returns the
/// code's address.
///
/// # Errors
///
/// Returns why when [`place`] would, unwind data cannot give the frame,
/// or Windows refuses the data.
pub fn place_function(
    site: u64,
    length: u64,
    frame: Frame,
    build: impl FnOnce(u64) -> Option<Vec<u8>>,
) -> Result<u64, PatchError> {
    let data = frame.unwind_data().ok_or(PatchError::Unplaced)?;
    let data_at = length.next_multiple_of(4);
    let data_bytes = u64::try_from(data.len()).map_err(|_| PatchError::Unplaced)?;
    let mut end = 0_u32;
    let at = place(site, data_at + data_bytes, |at| {
        let mut code = build(at)?;
        end = u32::try_from(code.len())
            .ok()
            .filter(|&used| u64::from(used) <= length)?;
        code.resize(usize::try_from(data_at).ok()?, PAD);
        code.extend_from_slice(&data);
        Some(code)
    })?;
    let data_at = u32::try_from(data_at).map_err(|_| PatchError::Unplaced)?;
    register(at, end, data_at)
        .then_some(at)
        .ok_or(PatchError::Unregistered)
}

/// Registers with Windows, for the process's life, the unwind data
/// `data_at` bytes into the code at `base` for its first `end` bytes;
/// whether Windows took it.
fn register(base: u64, end: u32, data_at: u32) -> bool {
    let entry = IMAGE_RUNTIME_FUNCTION_ENTRY {
        BeginAddress: 0,
        EndAddress: end,
        Anonymous: IMAGE_RUNTIME_FUNCTION_ENTRY_0 {
            UnwindInfoAddress: data_at,
        },
    };
    let table: &'static [IMAGE_RUNTIME_FUNCTION_ENTRY] = Box::leak(Box::new([entry]));
    unsafe { RtlAddFunctionTable(table, base) }
}

/// Whether `bytes` more bytes fit in `region` and all of it is within
/// reach of `site`.
fn fits(region: Region, site: u64, bytes: u64) -> bool {
    region.used + bytes <= REGION
        && region.base.abs_diff(site) <= REACH
        && (region.base + REGION).abs_diff(site) <= REACH
}

/// `RAVANA_LAYER_PATCH_ROOM`: `0` asks the compatibility layer for room
/// up to a region's full reach past a site, which the layer refuses where
/// that passes the top of a program's memory, as it does for code it
/// places just under the top.
const PATCH_ROOM: &str = "RAVANA_LAYER_PATCH_ROOM";

/// The highest address the room for a site is asked up to: `wanted`, held
/// under the layer to the last whole granule below the top of a
/// program's memory, `top`, which the layer refuses to pass.
fn room_top(wanted: u64, top: u64, layered: bool) -> u64 {
    if !layered {
        return wanted;
    }
    let below = (top.saturating_add(1) & !(GRANULE - 1)).saturating_sub(1);
    wanted.min(below)
}

/// Whether the room asked for a site is held below the top of a program's
/// memory: under the layer, unless `RAVANA_LAYER_PATCH_ROOM` is `0`.
fn room_held() -> bool {
    static SWITCH: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    crate::layer::layered()
        && *SWITCH.get_or_init(|| std::env::var(PATCH_ROOM).as_deref() != Ok("0"))
}

/// Reserves a region of executable memory near `site`, looking close by
/// first.
fn reserve(site: u64) -> Result<u64, PatchError> {
    let top = u64::try_from(vm::highest_user_address()).unwrap_or(u64::MAX);
    let held = room_held();
    [CLOSE, REACH]
        .into_iter()
        .find_map(|reach| {
            let lowest = site.saturating_sub(reach).next_multiple_of(GRANULE);
            let wanted = (site.saturating_add(reach) & !(GRANULE - 1)).checked_sub(1)?;
            let highest = room_top(wanted, top, held);
            let placement = Placement {
                lowest: usize::try_from(lowest).ok()?,
                highest: usize::try_from(highest).ok()?,
                alignment: 0,
                top_down: false,
            };
            let length = usize::try_from(REGION).ok()?;
            let base = vm::allocate(None, length, COMMIT_RESERVE, EXECUTE_READ, placement).ok()?;
            u64::try_from(base).ok()
        })
        .ok_or(PatchError::NoRoom)
}

/// Writes `code` at `place` in a region.
fn write_code(place: u64, code: &[u8]) -> Result<(), PatchError> {
    let at = usize::try_from(place).map_err(|_| PatchError::OutOfReach)?;
    let old = unsafe { vm::protect(at, code.len(), EXECUTE_READ_WRITE) }
        .map_err(|_| PatchError::Unwritable)?;
    unsafe { std::ptr::copy_nonoverlapping(code.as_ptr(), at as *mut u8, code.len()) };
    let _ = unsafe { vm::protect(at, code.len(), old) };
    settle(at, code.len());
    Ok(())
}

/// Makes every processor that runs the game's threads see the `length`
/// bytes of code at `at` as they are now: the instruction cache is flushed,
/// and each such processor is interrupted, which serializes it.
pub fn settle(at: usize, length: usize) {
    let process = unsafe { GetCurrentProcess() };
    let _ = unsafe { FlushInstructionCache(process, Some(at as *const c_void), length) };
    unsafe { FlushProcessWriteBuffers() };
}

/// The `rel32` of a jump or call ending at `end` to `target`, if it
/// reaches.
#[must_use]
pub fn rel32(end: u64, target: u64) -> Option<[u8; 4]> {
    i32::try_from(i128::from(target) - i128::from(end))
        .ok()
        .map(i32::to_le_bytes)
}

/// A stub that jumps to `target` from anywhere: `jmp [rip+0]` and the
/// address.
#[must_use]
pub fn stub(target: u64) -> [u8; STUB_BYTES] {
    let mut code = [0; STUB_BYTES];
    code[..6].copy_from_slice(&[0xFF, 0x25, 0, 0, 0, 0]);
    code[6..].copy_from_slice(&target.to_le_bytes());
    code
}

/// The target of the `call rel32` or `jmp rel32` at `site`, read with its
/// first byte.
fn branch_at(site: usize) -> Result<(u8, usize), PatchError> {
    if !vm::readable(site, 5) {
        return Err(PatchError::Unreadable);
    }
    let bytes = unsafe { (site as *const [u8; 5]).read_unaligned() };
    if bytes[0] != CALL && bytes[0] != JUMP {
        return Err(PatchError::Mismatch);
    }
    let offset = i32::from_le_bytes([bytes[1], bytes[2], bytes[3], bytes[4]]);
    let target = site
        .wrapping_add(5)
        .wrapping_add_signed(isize::try_from(offset).map_err(|_| PatchError::Mismatch)?);
    Ok((bytes[0], target))
}

/// Sends the `call rel32` or `jmp rel32` at `site`, which must go to
/// `expected`, to `replacement` instead, through a stub placed near it:
/// a call returns from `replacement` to the call's next instruction, and
/// a jump leaves `replacement` to return to whoever the jumping function
/// returns to. `expected` stays as it was, for `replacement` to call.
///
/// # Errors
///
/// Returns why nothing was changed: the bytes at `site` are not a call or
/// jump to `expected`, no stub could be placed, or the site cannot be
/// written.
///
/// # Safety
///
/// `site` is code no thread runs while it changes, and `replacement` is a
/// function that takes and returns what `expected` does.
pub unsafe fn retarget(site: usize, expected: usize, replacement: usize) -> Result<(), PatchError> {
    let (_, target) = branch_at(site)?;
    if target != expected {
        return Err(PatchError::Mismatch);
    }
    let from = u64::try_from(site).map_err(|_| PatchError::OutOfReach)?;
    let to = u64::try_from(replacement).map_err(|_| PatchError::OutOfReach)?;
    let length = u64::try_from(STUB_BYTES).map_err(|_| PatchError::Unplaced)?;
    let near = place(from, length, |_| Some(stub(to).to_vec()))?;
    let offset = rel32(from + 5, near).ok_or(PatchError::OutOfReach)?;
    let field = site + 1;
    let old =
        unsafe { vm::protect(field, 4, EXECUTE_READ_WRITE) }.map_err(|_| PatchError::Unwritable)?;
    unsafe { (field as *mut [u8; 4]).write_unaligned(offset) };
    let _ = unsafe { vm::protect(field, 4, old) };
    settle(site, 5);
    Ok(())
}

/// Replaces the pointer at `slot`, which must be `expected`, with
/// `replacement`.
///
/// # Errors
///
/// Returns why nothing was changed: the slot cannot be read or written, or
/// holds something else.
///
/// # Safety
///
/// `slot` is a pointer no thread reads while it changes, and
/// `replacement` may stand wherever `expected` did.
pub unsafe fn swap_pointer(
    slot: usize,
    expected: usize,
    replacement: usize,
) -> Result<(), PatchError> {
    if !vm::readable(slot, 8) || !slot.is_multiple_of(8) {
        return Err(PatchError::Unreadable);
    }
    let found = unsafe { (slot as *const usize).read() };
    if found != expected {
        return Err(PatchError::Mismatch);
    }
    let old = unsafe { vm::protect(slot, 8, READ_WRITE) }.map_err(|_| PatchError::Unwritable)?;
    unsafe { (slot as *mut usize).write(replacement) };
    let _ = unsafe { vm::protect(slot, 8, old) };
    Ok(())
}

/// Whether the bytes at `address` are `expected`.
#[must_use]
pub fn holds(address: usize, expected: &[u8]) -> bool {
    if !vm::readable(address, expected.len()) {
        return false;
    }
    let found = unsafe { std::slice::from_raw_parts(address as *const u8, expected.len()) };
    found == expected
}

#[cfg(test)]
mod tests;
