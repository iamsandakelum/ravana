//! The game's memory budget. The console model sets how much GPU-optimal
//! and standard memory the game may use; the game hands standard memory
//! to the system at times, and sizes its streaming from what it reads as
//! used, which is the process's private commit, Ravana's and the driver's
//! included (decision 6.1.21), less the card's memory in use, unless
//! `RAVANA_TITLE_LESS_CARD=0`: Windows keeps a backing store of each of the
//! process's allocations on the card in that commit, with no RAM behind it
//! while the allocation lies there, and the console counts the game's
//! graphics memory once, in its own. With `RAVANA_TITLE_USED=own` it reads
//! its own committed memory alone, as a console counts it: what the last
//! walk of the process's address space found committed in its
//! reservations. A retail console has no tools memory.

use std::ffi::c_void;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

use ravana_core::console::Console;
use ravana_core::switches::{Flag, Rule};

/// Transfers are made in units of 2 MiB.
const TRANSFER_UNIT: u64 = 2 << 20;

/// The console the game runs on, as far as its budget goes; Series X until
/// set.
static CONSOLE: OnceLock<Console> = OnceLock::new();

/// Standard memory the game handed to the system: it only grows.
static TRANSFERRED: AtomicU64 = AtomicU64::new(0);

/// Calls of the working-set statistics, for logging one in 1,024.
static STATISTICS_CALLS: AtomicU64 = AtomicU64::new(0);

/// The title's own committed memory as the last walk found it; 0 before.
static TITLE_OWN: AtomicU64 = AtomicU64::new(0);

/// What the game reads as used: `RAVANA_TITLE_USED`, `own` for its own
/// committed memory alone, else the process's private commit.
static TITLE_USED: ravana_core::switches::Text =
    ravana_core::switches::Text::new("RAVANA_TITLE_USED");

/// Whether the game reads as used the process's private commit less the
/// card's memory in use: `RAVANA_TITLE_LESS_CARD`, on unless 0.
static TITLE_LESS_CARD: Flag = Flag::new("RAVANA_TITLE_LESS_CARD", Rule::OnUnlessZero);

/// Whether, under the compatibility layer, which counts no private commit
/// for a process, the game reads its own committed memory as used:
/// `RAVANA_LAYER_TITLE_USED`, on unless 0.
static LAYER_TITLE_USED: Flag = Flag::new("RAVANA_LAYER_TITLE_USED", Rule::OnUnlessZero);

/// Whether the game reads its own committed memory as used: as
/// `RAVANA_TITLE_USED`'s `text` asks it, or under the compatibility layer
/// (`layered`) with `RAVANA_LAYER_TITLE_USED` on (`switch`), where the
/// process's private commit reads 0.
pub(crate) fn own_asked(text: Option<&str>, layered: bool, switch: bool) -> bool {
    text.is_some_and(|text| text.trim().eq_ignore_ascii_case("own")) || (layered && switch)
}

/// What tells the card's memory in use in bytes, once given: the part of
/// the process's private commit that is the backing stores of its
/// allocations on the card.
static CARD_CHARGE: OnceLock<fn() -> u64> = OnceLock::new();

/// Takes what tells the card's memory in use, `provider`, once.
pub fn card_charge_from(provider: fn() -> u64) {
    let _ = CARD_CHARGE.set(provider);
}

/// Takes in the title's own committed memory, `bytes`, as a walk of the
/// process's address space found it in the title's reservations.
pub fn set_title_own(bytes: u64) {
    TITLE_OWN.store(bytes, Ordering::Relaxed);
}

/// What the game reads as used, given the process's `private` commit, the
/// card's memory in use, `card`, and the title's `own` committed memory, 0
/// before any walk, with its own memory asked for: its own once known,
/// else with the card's part left out, `less_card`, the commit less it,
/// else the private commit.
pub const fn used_as_read(
    private: u64,
    card: u64,
    own: u64,
    (asked_own, less_card): (bool, bool),
) -> u64 {
    if asked_own && own > 0 {
        own
    } else if less_card {
        private.saturating_sub(card)
    } else {
        private
    }
}

/// What the game reads as used now.
fn title_used() -> u64 {
    let asked_own = own_asked(
        TITLE_USED.get(),
        ravana_sys::layer::layered(),
        LAYER_TITLE_USED.on(),
    );
    used_as_read(
        ravana_sys::memory::process().private,
        CARD_CHARGE.get().map_or(0, |charge| charge()),
        TITLE_OWN.load(Ordering::Relaxed),
        (asked_own, TITLE_LESS_CARD.on()),
    )
}

/// The working-set statistics as the game reads them, 0x50 bytes; this
/// is the oldest layout, and newer callers read the same leading fields.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WorkingSet {
    /// What the game may use.
    pub title_limit: u64,
    /// What the game uses: the process's private commit less the card's.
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

/// `XMemGetWorkingSetStatistics(which, out)`: the budget and what the
/// game reads as used, the process's private commit less the card's
/// memory in use, the whole commit with `RAVANA_TITLE_LESS_CARD=0`, or with
/// `RAVANA_TITLE_USED=own` its own; `which` names a layout, and every layout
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
        title_used: title_used(),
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
