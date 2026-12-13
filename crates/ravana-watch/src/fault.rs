//! The one fault handler, first in the process's chain. It lands a run of
//! the game's memory held back from it at the run's first touch, read or
//! write, [`crate::held`], sends faults in
//! Ravana's fault-tolerant routines to their failure exits, the alarm of a
//! guard page they touch among them, with the guard put back, lets the
//! platform make views kept in its books real, opens guarded blocks the
//! game writes to (without the guard lock where it can), and waits for a
//! mapping change to end where the game touched memory that went away
//! only for the change. Everything else goes on to the next handler: the
//! processor emulation, then the crash reporter.

use std::cell::Cell;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use ravana_sys::fault::{Access, Fault, Position, Verdict};

use crate::quiet::{OPENED, OPENING, READ_ONLY, block_of};
use crate::{guards, hooks, mapping, settings};

/// Faults at one address the same thread may run again in a row without
/// asking Windows.
const ALLOWANCE: u32 = 8;

/// How close in time faults at one address must come to count on.
const ALLOWANCE_WINDOW: Duration = Duration::from_millis(1);

/// How long a fault waits for another's opening of its block.
const OPENING_WAIT: Duration = Duration::from_millis(2);

/// How long a waiting fault spins before it yields.
const OPENING_SPIN: Duration = Duration::from_micros(100);

/// `VirtualQuery`'s state of committed memory.
const MEM_COMMIT: u32 = 0x1000;

/// `VirtualQuery`'s kind of memory of sections and mapped files.
const MEM_MAPPED: u32 = 0x4_0000;

/// Whether the handler is in place, once asked.
static INSTALLED: OnceLock<bool> = OnceLock::new();

/// Accesses that came back after a mapping change.
static CAME_BACK: AtomicU64 = AtomicU64::new(0);

/// Write faults the handler let the game's thread run on from since they
/// were last taken, and the microseconds it spent on them.
static WRITES: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

thread_local! {
    /// The last address a fault here was sent back to without asking
    /// Windows, how many times in a row, and when.
    static SENT_BACK: Cell<(usize, u32, Option<Instant>)> = const { Cell::new((0, 0, None)) };
}

/// Puts the handler first in the process's chain, once; true when it is
/// in place. The plain handler of the fault-tolerant routines is told it
/// is not wanted, so one asked for later is not put in front of it.
pub fn install() -> bool {
    *INSTALLED.get_or_init(|| {
        ravana_sys::safe::handled_by(|| {
            ravana_sys::fault::add(handle, Position::First).is_some_and(|registration| {
                registration.keep();
                true
            })
        })
    })
}

/// Accesses that came back after a mapping change.
pub fn came_back() -> u64 {
    CAME_BACK.load(Ordering::Relaxed)
}

/// The write faults the handler let the game's thread run on from since
/// they were last taken, and the microseconds it spent on them, the counts
/// starting again.
pub fn take_writes() -> [u64; 2] {
    WRITES
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed))
}

/// The handler. An exception in one of the fault-tolerant routines that is
/// no access violation or in-page error, as when a copy over a window of
/// title memory reads a thread's stack and sets off its guard page, fails
/// the routine; anywhere else it goes on to the next handler.
fn handle(fault: &mut Fault<'_>) -> Verdict {
    let ours = ravana_sys::safe::routine_at(fault.instruction()).is_some();
    if !fault.is_memory() {
        return fail_or_pass(fault, ours);
    }
    let Some(address) = fault.address() else {
        return fail_or_pass(fault, ours);
    };
    let touch = match fault.access() {
        Some(Access::Read) => Some(false),
        Some(Access::Write) => Some(true),
        _ => None,
    };
    if fault.is_access_violation()
        && touch.is_some_and(|write| crate::held::take_fault(address, ours, write))
    {
        return Verdict::Resume;
    }
    if fault.is_access_violation() && hooks::take_fault(address, fault.instruction()) {
        return Verdict::Resume;
    }
    let write = fault.is_access_violation() && fault.access() == Some(Access::Write);
    if !write {
        if ours {
            return fail_or_pass(fault, true);
        }
        let read = fault.is_access_violation() && fault.access() == Some(Access::Read);
        if read && comes_back(address, false) {
            return Verdict::Resume;
        }
        return Verdict::Pass;
    }
    handle_write(fault, address, ours)
}

/// Sends a fault in one of the fault-tolerant routines to its failure
/// exit; any other goes on to the next handler.
fn fail_or_pass(fault: &mut Fault<'_>, ours: bool) -> Verdict {
    if ours && ravana_sys::safe::resume_failed(fault) {
        Verdict::Resume
    } else {
        Verdict::Pass
    }
}

/// A write fault at `address`, counted with the handler's time when the
/// thread runs on from it.
fn handle_write(fault: &mut Fault<'_>, address: usize, ours: bool) -> Verdict {
    let began = Instant::now();
    let verdict = handle_write_now(fault, address, ours);
    if verdict == Verdict::Resume {
        let spent = u64::try_from(began.elapsed().as_micros()).unwrap_or(u64::MAX);
        WRITES[0].fetch_add(1, Ordering::Relaxed);
        WRITES[1].fetch_add(spent, Ordering::Relaxed);
        ravana_core::held::add(ravana_core::held::Held::Faults, spent);
    }
    verdict
}

/// [`handle_write`] itself.
fn handle_write_now(fault: &mut Fault<'_>, address: usize, ours: bool) -> Verdict {
    let settings = settings::get();
    let block = block_of(address);
    if !ours
        && READ_ONLY.test(block)
        && settings.store_beside.load(Ordering::Relaxed)
        && crate::beside::store(fault)
    {
        return Verdict::Resume;
    }
    if settings.fault_unlocked.load(Ordering::Relaxed) && READ_ONLY.test(block) {
        if guards::open_without_lock(block) {
            return Verdict::Resume;
        }
        if wait_for_opening(block, address, ours) {
            return Verdict::Resume;
        }
    }
    let ask = settings.fault_ask.load(Ordering::Relaxed);
    for attempt in 0..3 {
        if !READ_ONLY.test(block)
            && ((attempt == 0 && !ours && !ask && allowed(address))
                || ravana_sys::vm::writable(address, 1))
        {
            return Verdict::Resume;
        }
        if guards::open_for_fault(address) {
            return Verdict::Resume;
        }
    }
    if ravana_sys::vm::writable(address, 1) {
        return Verdict::Resume;
    }
    if ours {
        return fail_or_pass(fault, true);
    }
    if comes_back(address, true) {
        return Verdict::Resume;
    }
    Verdict::Pass
}

/// Waits for another fault's opening of `block`. With `RAVANA_FAULT_ASK=1`
/// it spins up to 100 µs asking Windows whether `address` is writable.
/// Otherwise, while the block is being opened: once the opener has changed
/// the protection, the game's thread runs on if the same-address allowance
/// permits; waiting stops after 2 ms, spinning for the first 100 µs.
fn wait_for_opening(block: u64, address: usize, ours: bool) -> bool {
    let began = Instant::now();
    if settings::get().fault_ask.load(Ordering::Relaxed) {
        while OPENING.test(block) && began.elapsed() < OPENING_SPIN {
            if ravana_sys::vm::writable(address, 1) {
                return true;
            }
            std::hint::spin_loop();
        }
        return false;
    }
    while OPENING.test(block) {
        if OPENED.test(block) {
            return !ours && allowed(address);
        }
        let waited = began.elapsed();
        if waited >= OPENING_WAIT {
            return false;
        }
        if waited < OPENING_SPIN {
            for _ in 0..64 {
                std::hint::spin_loop();
            }
        } else {
            std::thread::yield_now();
        }
    }
    false
}

/// The same-address allowance: a fault at the address the thread was last
/// sent back to, within a millisecond, counts on; anything else starts
/// again. Past [`ALLOWANCE`] in a row the answer is no, and the caller asks
/// Windows.
fn allowed(address: usize) -> bool {
    SENT_BACK.with(|cell| {
        let (last, count, when) = cell.get();
        let now = Instant::now();
        let soon = when.is_some_and(|then| now.saturating_duration_since(then) < ALLOWANCE_WINDOW);
        let count = if last == address && soon {
            count + 1
        } else {
            0
        };
        cell.set((address, count, Some(now)));
        count < ALLOWANCE
    })
}

/// Whether memory the game touched at `address` is there now, or comes
/// back after a mapping change ends (up to four changes): for a read, a
/// committed mapped page that is read-only or read-write; for a write, a
/// block opened for it or a writable page.
fn comes_back(address: usize, write: bool) -> bool {
    let since = mapping::changes();
    let there = || {
        if write {
            guards::open_for_fault(address) || ravana_sys::vm::writable(address, 1)
        } else {
            ravana_sys::vm::query(address).is_ok_and(|region| {
                region.state == MEM_COMMIT
                    && region.kind == MEM_MAPPED
                    && crate::os::ours(region.protect)
            })
        }
    };
    let back = there() || mapping::retry_after_change(since, there);
    if back {
        CAME_BACK.fetch_add(1, Ordering::Relaxed);
    }
    back
}

#[cfg(test)]
mod tests;
