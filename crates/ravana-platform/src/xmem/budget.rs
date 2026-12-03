//! The game's memory budget. The console model sets how much GPU-optimal
//! and standard memory the game may use; the game hands standard memory
//! to the system at times, and sizes its streaming from what it reads as
//! used, which is the whole process's private commit, Ravana's and the
//! driver's included (decision 6.1.21). A retail console has no tools
//! memory.

use std::ffi::c_void;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

use ravana_core::console::Console;

/// Transfers are made in units of 2 MiB.
const TRANSFER_UNIT: u64 = 2 << 20;

/// The console the game runs on, as far as its budget goes; Series X until
/// set.
static CONSOLE: OnceLock<Console> = OnceLock::new();

/// Standard memory the game handed to the system: it only grows.
static TRANSFERRED: AtomicU64 = AtomicU64::new(0);

/// Calls of the working-set statistics, for logging one in 1,024.
static STATISTICS_CALLS: AtomicU64 = AtomicU64::new(0);

/// The working-set statistics as the game reads them, 0x50 bytes; this
/// is the oldest layout, and newer callers read the same leading fields.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WorkingSet {
    /// What the game may use.
    pub title_limit: u64,
    /// What the game uses: the process's private commit.
    pub title_used: u64,
    /// Tools memory's limit: none.
    pub tools_limit: u64,
    /// Tools memory in use: none.
    pub tools_used: u64,
    /// Stack in use: not told.
    pub stack_used: u32,
    /// Physical pages: not told.
    pub physical_pages: u32,
    /// GPU-optimal memory's limit.
    pub gpu_optimal_limit: u64,
    /// GPU-optimal memory in use: not told apart.
    pub gpu_optimal_used: u64,
    /// Tools GPU-optimal memory's limit: none.
    pub tools_gpu_optimal_limit: u64,
    /// Tools GPU-optimal memory in use: none.
    pub tools_gpu_optimal_used: u64,
    /// Kernel pool in use: not told.
    pub kernel_pool_used: u32,
    /// Kernel pool's limit: not told.
    pub kernel_pool_limit: u32,
}

/// Sets the console whose budget the game gets, once, before it starts;
/// false when one was set.
pub fn set_console(console: Console) -> bool {
    CONSOLE.set(console).is_ok()
}

/// The console whose budget the game gets.
pub fn console() -> Console {
    CONSOLE.get().copied().unwrap_or_default()
}

/// The console's GPU-optimal and standard bytes.
fn budget() -> (u64, u64) {
    let (gpu_optimal, standard) = console().title_memory();
    let bytes = |count: usize| u64::try_from(count).unwrap_or(u64::MAX);
    (bytes(gpu_optimal), bytes(standard))
}

/// What the game may use now: the whole budget less what it handed over.
pub fn title_limit() -> u64 {
    let (gpu_optimal, standard) = budget();
    (gpu_optimal + standard).saturating_sub(TRANSFERRED.load(Ordering::Acquire))
}

/// `XMemGetWorkingSetStatistics(which, out)`: the budget and the
/// process's private commit; `which` names a layout, and every layout
/// starts with these fields. Logged on the 1st call and every 1,024th
/// after.
///
/// # Safety
///
/// `out` must be null or room for the statistics.
pub unsafe extern "system" fn working_set_statistics(which: u32, out: *mut c_void) -> i32 {
    if out.is_null() {
        return 0;
    }
    let statistics = WorkingSet {
        title_limit: title_limit(),
        title_used: ravana_sys::memory::process().private,
        gpu_optimal_limit: budget().0,
        ..WorkingSet::default()
    };
    unsafe { out.cast::<WorkingSet>().write_unaligned(statistics) };
    if STATISTICS_CALLS
        .fetch_add(1, Ordering::Relaxed)
        .is_multiple_of(1024)
    {
        tracing::info!(
            target: "xmem",
            which = format_args!("{which:#x}"),
            limit_mib = statistics.title_limit >> 20,
            used_mib = statistics.title_used >> 20,
            "the game read its memory budget"
        );
    }
    1
}

/// `XMemTransferMemory(kind, size)`: only kind 0, from the game to the
/// system, can succeed, in whole units of 2 MiB, while all it handed over
/// stays within the standard budget; every other kind involves tools
/// memory. A size of 0 succeeds and changes nothing.
pub extern "system" fn transfer_memory(kind: u32, size: usize) -> i32 {
    tracing::info!(target: "xmem", kind, size, "the game hands memory over");
    if size == 0 {
        return 1;
    }
    let Some(bytes) = u64::try_from(size)
        .ok()
        .and_then(|size| size.checked_next_multiple_of(TRANSFER_UNIT))
    else {
        return 0;
    };
    if kind != 0 {
        return 0;
    }
    let standard = budget().1;
    let added = TRANSFERRED.try_update(Ordering::AcqRel, Ordering::Acquire, |handed| {
        handed.checked_add(bytes).filter(|&total| total <= standard)
    });
    i32::from(added.is_ok())
}

/// `XMemIsToolsMemAvailable`: a retail console has none.
pub extern "system" fn tools_memory_available() -> i32 {
    0
}
