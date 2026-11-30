//! The places in the game's code where SSE4a instructions fault, how often
//! each did, and the rewriting of busy ones: after [`REWRITE_AFTER`] faults
//! an instruction that has a trampoline becomes a jump to it, and the
//! trampoline does its work with SSE2 and jumps back, so a loop pays for a
//! few faults instead of one a pass.
//!
//! The jump goes in behind a breakpoint, as kernels patch running code: the
//! instruction's first byte becomes `int3` and every processor running the
//! game's threads is made to see it, then the jump's other bytes go in and
//! are made seen, then the first byte becomes the jump's. A thread that
//! reaches the site meanwhile takes the breakpoint and is sent on to the
//! trampoline, and one that faulted on the old bytes is answered from the
//! instruction kept here, so none runs half-written code.

use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};

use ravana_sys::vm::{self, Placement};
use windows::Win32::System::Diagnostics::Debug::{CONTEXT, FlushInstructionCache};
use windows::Win32::System::Threading::{FlushProcessWriteBuffers, GetCurrentProcess};

use super::sse4a::{self, Sse4a};
use super::{CONTINUE_EXECUTION, CONTINUE_SEARCH};
use crate::crash;

/// Faults at a site before its instruction is rewritten: code that runs
/// once stays as it is, and a loop's is rewritten in its first passes.
pub(super) const REWRITE_AFTER: u64 = 16;

/// Sites kept at most.
const SLOTS: usize = 256;

/// Bytes of executable memory reserved at a time for trampolines.
const REGION: u64 = 64 << 10;

/// How far from a site its trampoline region is looked for first.
const NEAR: u64 = 256 << 20;

/// The furthest a trampoline region may start or end from its site, well
/// inside a 32-bit jump's reach.
const REACH: u64 = (1 << 31) - (1 << 20);

/// Windows' allocation granularity.
const GRANULE: u64 = 64 << 10;

/// `MEM_COMMIT | MEM_RESERVE`.
const COMMIT_RESERVE: u32 = 0x3000;

/// `PAGE_EXECUTE_READ`.
const EXECUTE_READ: u32 = 0x20;

/// `PAGE_EXECUTE_READWRITE`.
const EXECUTE_READ_WRITE: u32 = 0x40;

/// `int3`.
const BREAKPOINT: u8 = 0xCC;

/// The opcode of `jmp rel32`.
const JUMP: u8 = 0xE9;

/// `nop`, for the instruction's bytes after the jump.
const NOP: u8 = 0x90;

/// A place where an SSE4a instruction faulted.
#[derive(Debug)]
struct Site {
    /// The instruction's address.
    address: u64,
    /// The instruction, decoded before anything there was rewritten.
    instruction: Sse4a,
    /// Its length in bytes.
    length: u64,
    /// Faults taken there.
    faults: AtomicU64,
    /// The trampoline the site jumps to once rewritten; 0 before.
    trampoline: AtomicU64,
}

/// Executable memory near the game's code that trampolines are written in.
#[derive(Debug, Clone, Copy)]
struct Region {
    /// Its first byte.
    base: u64,
    /// Bytes used.
    used: u64,
}

/// The sites, by a hash of their address.
static SITES: [OnceLock<Site>; SLOTS] = [const { OnceLock::new() }; SLOTS];

/// Held while a site is added, so that each is added once.
static ADDING: Mutex<()> = Mutex::new(());

/// The trampoline regions, held while code is rewritten, so that one
/// rewrite runs at a time.
static REGIONS: Mutex<Vec<Region>> = Mutex::new(Vec::new());

/// Answers an illegal-instruction fault at `context`'s instruction, whose
/// first bytes are `code`, when it is an SSE4a instruction: does its work,
/// steps past it and counts the fault.
///
/// # Safety
///
/// `context` is a thread's that faulted there; a store goes where its
/// registers say, as the instruction's own would.
pub(super) unsafe fn answer(context: &mut CONTEXT, code: &[u8; 16]) -> i32 {
    let address = context.Rip;
    let site = find(address).or_else(|| add(address, code));
    let decoded = site
        .map(|site| (site.instruction, site.length))
        .or_else(|| {
            sse4a::decode(code).map(|(instruction, length)| (instruction, u64::from(length)))
        });
    let Some((instruction, length)) = decoded else {
        return CONTINUE_SEARCH;
    };
    let next = address.wrapping_add(length);
    unsafe { sse4a::run(instruction, context, next) };
    context.Rip = next;
    if let Some(site) = site {
        site.count();
    }
    CONTINUE_EXECUTION
}

/// Sends a thread that took the breakpoint at `address`, a site being
/// rewritten, on to the site's trampoline.
pub(super) fn breakpoint(context: &mut CONTEXT, address: u64) -> i32 {
    let trampoline = find(address).map_or(0, |site| site.trampoline.load(Ordering::Acquire));
    if trampoline == 0 {
        return CONTINUE_SEARCH;
    }
    context.Rip = trampoline;
    CONTINUE_EXECUTION
}

/// Faults taken at `address` so far, if they were counted there.
#[cfg(test)]
pub(super) fn faults(address: u64) -> Option<u64> {
    find(address).map(|site| site.faults.load(Ordering::Relaxed))
}

/// The slot the site at `address` is looked for from.
fn slot(address: u64) -> usize {
    let mixed = address.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 56;
    usize::try_from(mixed).unwrap_or(0) % SLOTS
}

/// The site at `address`, if it was added.
fn find(address: u64) -> Option<&'static Site> {
    let start = slot(address);
    for step in 0..SLOTS {
        let site = SITES[(start + step) % SLOTS].get()?;
        if site.address == address {
            return Some(site);
        }
    }
    None
}

/// Adds the site at `address` when `code` there is an SSE4a instruction,
/// unless another thread just did; `None` when it is not, or no slot is
/// left. Nothing at `address` is rewritten before its site is added, so
/// `code` is the instruction's own. The site is logged after the lock is
/// let go, as naming it takes the loader's.
fn add(address: u64, code: &[u8; 16]) -> Option<&'static Site> {
    let site = {
        let _adding = ADDING.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(site) = find(address) {
            return Some(site);
        }
        let (instruction, length) = sse4a::decode(code)?;
        let start = slot(address);
        let empty = (0..SLOTS)
            .map(|step| &SITES[(start + step) % SLOTS])
            .find(|slot| slot.get().is_none())?;
        empty.get_or_init(|| Site {
            address,
            instruction,
            length: u64::from(length),
            faults: AtomicU64::new(0),
            trampoline: AtomicU64::new(0),
        })
    };
    tracing::debug!(target: "cpu", site = %crash::place(address), "done for the game: {}", site.instruction);
    Some(site)
}

impl Site {
    /// Counts a fault, rewriting the instruction at the one that makes
    /// [`REWRITE_AFTER`].
    fn count(&self) {
        let faults = self.faults.fetch_add(1, Ordering::Relaxed) + 1;
        let place = || crash::place(self.address);
        if faults == REWRITE_AFTER {
            match self.rewrite() {
                Ok(trampoline) => tracing::info!(
                    target: "cpu",
                    site = %place(),
                    trampoline = format_args!("{trampoline:#x}"),
                    "{} faulted {faults} times: it now runs natively",
                    self.instruction
                ),
                Err(why) => tracing::info!(
                    target: "cpu",
                    site = %place(),
                    "{} faulted {faults} times and stays answered by the handler: {why}",
                    self.instruction
                ),
            }
        } else if faults >= 1 << 12
            && faults.is_power_of_two()
            && self.trampoline.load(Ordering::Relaxed) == 0
        {
            tracing::info!(target: "cpu", site = %place(), "{} has faulted {faults} times", self.instruction);
        }
    }

    /// Writes a trampoline for the instruction and the jump to it, and
    /// returns the trampoline's address.
    fn rewrite(&self) -> Result<u64, &'static str> {
        if self.length < 5 {
            return Err("it is too short for a jump");
        }
        let next = self.address + self.length;
        let size = sse4a::trampoline(self.instruction, self.address, next)
            .ok_or("it has no trampoline")?
            .len();
        let size = u64::try_from(size).map_err(|_| "its trampoline is too long")?;
        let mut regions = REGIONS.lock().unwrap_or_else(PoisonError::into_inner);
        let found = regions
            .iter()
            .position(|region| fits(*region, self.address, size));
        let number = if let Some(number) = found {
            number
        } else {
            regions.push(Region {
                base: reserve(self.address)?,
                used: 0,
            });
            regions.len() - 1
        };
        let region = &mut regions[number];
        let place = region.base + region.used;
        let code = sse4a::trampoline(self.instruction, place, next).ok_or("it is out of reach")?;
        write_code(place, &code)?;
        region.used += size.next_multiple_of(16);
        unsafe { self.jump_to(place) }?;
        Ok(place)
    }

    /// Puts a jump to `trampoline` over the instruction, behind a
    /// breakpoint.
    ///
    /// # Safety
    ///
    /// The site is the game's code, which stays mapped, and the trampoline
    /// does the instruction's work.
    unsafe fn jump_to(&self, trampoline: u64) -> Result<(), &'static str> {
        let jump = i32::try_from(i128::from(trampoline) - i128::from(self.address + 5))
            .map_err(|_| "its trampoline is out of reach")?;
        let at = usize::try_from(self.address).map_err(|_| "it is out of reach")?;
        let length = usize::try_from(self.length).map_err(|_| "it is too long")?;
        let old = unsafe { vm::protect(at, length, EXECUTE_READ_WRITE) }
            .map_err(|_| "its code cannot be made writable")?;
        self.trampoline.store(trampoline, Ordering::Release);
        let bytes = at as *mut u8;
        unsafe { bytes.write_volatile(BREAKPOINT) };
        settle(at, length);
        let mut tail = [NOP; 16];
        tail[..4].copy_from_slice(&jump.to_le_bytes());
        for (offset, &byte) in tail.iter().take(length - 1).enumerate() {
            let at = bytes.wrapping_add(offset + 1);
            unsafe { at.write_volatile(byte) };
        }
        settle(at, length);
        unsafe { bytes.write_volatile(JUMP) };
        settle(at, length);
        let _ = unsafe { vm::protect(at, length, old) };
        Ok(())
    }
}

/// Whether `bytes` more bytes fit in `region` and all of it is within
/// reach of `site`.
fn fits(region: Region, site: u64, bytes: u64) -> bool {
    region.used + bytes <= REGION
        && region.base.abs_diff(site) <= REACH
        && (region.base + REGION).abs_diff(site) <= REACH
}

/// Reserves a region of executable memory near `site`, looking close by
/// first.
fn reserve(site: u64) -> Result<u64, &'static str> {
    [NEAR, REACH]
        .into_iter()
        .find_map(|reach| {
            let lowest = site.saturating_sub(reach).next_multiple_of(GRANULE);
            let highest = (site.saturating_add(reach) & !(GRANULE - 1)).checked_sub(1)?;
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
        .ok_or("no memory is free near it")
}

/// Writes `code` at `place` in a trampoline region, which stays executable
/// throughout for the trampolines other threads may be running.
fn write_code(place: u64, code: &[u8]) -> Result<(), &'static str> {
    let at = usize::try_from(place).map_err(|_| "its trampoline is out of reach")?;
    let old = unsafe { vm::protect(at, code.len(), EXECUTE_READ_WRITE) }
        .map_err(|_| "its trampoline cannot be written")?;
    unsafe { std::ptr::copy_nonoverlapping(code.as_ptr(), at as *mut u8, code.len()) };
    let _ = unsafe { vm::protect(at, code.len(), old) };
    settle(at, code.len());
    Ok(())
}

/// Makes every processor that runs the game's threads see the `length`
/// bytes of code at `at` as they are now: the instruction cache is flushed,
/// and each such processor is interrupted, which serializes it.
fn settle(at: usize, length: usize) {
    let process = unsafe { GetCurrentProcess() };
    let _ = unsafe { FlushInstructionCache(process, Some(at as *const c_void), length) };
    unsafe { FlushProcessWriteBuffers() };
}

#[cfg(test)]
mod tests;
