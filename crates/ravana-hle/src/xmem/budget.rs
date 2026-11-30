//! The game's memory budget: what it may use, what it uses, the memory it
//! hands back to the system, and tools memory, which a retail console has
//! none of. "Used" counts the game's own memory alone: its physical pages,
//! its commits and its heap blocks, never Ravana's or the driver's, so a
//! game that budgets its streaming from it sees what a console would show.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use super::{heap, physical};
use crate::{FALSE, TRUE};

/// The unit of memory handed to the system: 2 MiB.
const TRANSFER_UNIT: usize = 2 << 20;

/// `XMemTransferMemory` kind: game memory handed to the system.
const TITLE_TO_SYSTEM: u32 = 0;

/// Standard memory the game has handed to the system so far.
static TRANSFERRED: AtomicUsize = AtomicUsize::new(0);

/// Bytes the game has committed through Ravana and not released.
static COMMITTED: AtomicUsize = AtomicUsize::new(0);

/// Times the game asked for its working set.
static ASKED: AtomicU64 = AtomicU64::new(0);

/// What `XMemGetWorkingSetStatistics` fills in. Newer layouts start the
/// same way.
#[repr(C)]
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct WorkingSet {
    /// The game's budget in bytes.
    title_limit: usize,
    /// The bytes the game uses.
    title_used: usize,
    /// Tools memory budget; none on a retail console.
    tools_limit: usize,
    /// Tools memory used.
    tools_used: usize,
    /// Stack bytes in use.
    stack_used: u32,
    /// Physical page figure; not reported.
    physical_pages: u32,
    /// The GPU-optimal part of the budget.
    gpu_optimal_limit: usize,
    /// GPU-optimal bytes used; not split out.
    gpu_optimal_used: usize,
    /// Tools GPU-optimal budget; none.
    tools_gpu_optimal_limit: usize,
    /// Tools GPU-optimal bytes used.
    tools_gpu_optimal_used: usize,
    /// Kernel pool bytes used; not reported.
    kernel_pool_used: u32,
    /// Kernel pool limit; not reported.
    kernel_pool_limit: u32,
}

/// Counts `bytes` the game committed.
pub(crate) fn committed(bytes: usize) {
    COMMITTED.fetch_add(bytes, Ordering::Relaxed);
}

/// Counts `bytes` the game decommitted or released.
pub(crate) fn decommitted(bytes: usize) {
    COMMITTED.update(Ordering::Relaxed, Ordering::Relaxed, |total| {
        total.saturating_sub(bytes)
    });
}

/// The game's budget now: the console's, less what it handed to the system.
pub(crate) fn limit() -> usize {
    let (optimal, standard) = crate::console().title_memory();
    (optimal + standard).saturating_sub(TRANSFERRED.load(Ordering::Relaxed))
}

/// What the game uses now, in bytes: what it committed, its physical
/// pages, and its general allocator's blocks.
pub(crate) fn parts() -> [usize; 3] {
    [
        COMMITTED.load(Ordering::Relaxed),
        physical::allocated_bytes(),
        heap::in_use(),
    ]
}

/// The bytes the game uses now.
pub(crate) fn used() -> usize {
    COMMITTED
        .load(Ordering::Relaxed)
        .saturating_add(physical::allocated_bytes())
        .saturating_add(heap::in_use())
}

/// `XMemGetWorkingSetStatistics`: the console's budget less what the game
/// handed to the system, and what the game uses.
///
/// # Safety
///
/// `out` is null or points to room for a [`WorkingSet`].
pub(crate) unsafe extern "system" fn working_set(which: u32, out: *mut WorkingSet) -> i32 {
    if out.is_null() {
        return FALSE;
    }
    let (optimal, _) = crate::console().title_memory();
    let figures = WorkingSet {
        title_limit: limit(),
        title_used: used(),
        gpu_optimal_limit: optimal,
        ..WorkingSet::default()
    };
    let asked = ASKED.fetch_add(1, Ordering::Relaxed);
    if asked.is_power_of_two() || asked == 0 {
        tracing::info!(
            target: "xmem",
            which,
            limit_mib = figures.title_limit >> 20,
            used_mib = figures.title_used >> 20,
            "the game checked its memory budget"
        );
    }
    unsafe { out.write_unaligned(figures) };
    TRUE
}

/// `XMemTransferMemory`: hands standard memory, in 2 MiB units, to the
/// system. Transfers involving tools memory fail, as on a retail console.
pub(crate) extern "system" fn transfer(kind: u32, size: usize) -> i32 {
    tracing::debug!(target: "xmem", kind, size, "XMemTransferMemory");
    if size == 0 {
        return TRUE;
    }
    let Some(size) = size.checked_next_multiple_of(TRANSFER_UNIT) else {
        return FALSE;
    };
    let standard = crate::console().title_memory().1;
    let moved = kind == TITLE_TO_SYSTEM
        && TRANSFERRED
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |total| {
                total.checked_add(size).filter(|&total| total <= standard)
            })
            .is_ok();
    if moved { TRUE } else { FALSE }
}

/// `XMemIsToolsMemAvailable`: a retail console has no tools memory.
pub(crate) extern "system" fn tools_available() -> i32 {
    FALSE
}

#[cfg(test)]
mod tests {
    use super::{TITLE_TO_SYSTEM, WorkingSet, transfer, working_set};

    /// The budget is the console's, and transfers shrink it in 2 MiB units.
    #[test]
    fn budget_and_transfers() {
        let mut figures = WorkingSet::default();
        assert_eq!(unsafe { working_set(0, &raw mut figures) }, 1);
        let before = figures.title_limit;
        assert_eq!(before, 27 << 29);
        assert_eq!(transfer(TITLE_TO_SYSTEM, 1), 1);
        assert_eq!(unsafe { working_set(0, &raw mut figures) }, 1);
        assert_eq!(before - figures.title_limit, 2 << 20);
        assert_eq!(transfer(1, 4096), 0);
    }
}
