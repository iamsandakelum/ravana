//! The card's memory as Windows budgets it for the process: the local
//! group, the card's own memory, whose budget `RAVANA_VRAM_BUDGET_MB` caps
//! (at 2048 MiB at the least) when set, and the non-local group, system
//! memory the card reaches. A local budget that moved by 256 MiB or more
//! since the last look is logged with both groups in full.

use std::sync::atomic::{AtomicU64, Ordering};

use ravana_core::switches::Number;
use windows::Win32::Graphics::Dxgi::{
    DXGI_MEMORY_SEGMENT_GROUP, DXGI_MEMORY_SEGMENT_GROUP_LOCAL,
    DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL, DXGI_QUERY_VIDEO_MEMORY_INFO, IDXGIAdapter3,
};

/// The most of the card's own memory used everywhere, in MiB.
static CAP: Number = Number::new("RAVANA_VRAM_BUDGET_MB");

/// The least a cap may be, in MiB.
const LEAST_CAP_MIB: u64 = 2048;

/// How far the local budget moves before it is logged.
const MOVED: u64 = 256 << 20;

/// The local budget at the last look.
static LAST_BUDGET: AtomicU64 = AtomicU64::new(0);

/// The use of the card's own memory at the last look.
static LAST_USED: AtomicU64 = AtomicU64::new(0);

/// The card's memory, in bytes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VideoMemory {
    /// What the process may use of the card's own memory.
    pub budget: u64,
    /// What it uses of the card's own memory.
    pub used: u64,
    /// What it may use of the system memory the card reaches.
    pub shared_budget: u64,
    /// What it uses of the system memory the card reaches.
    pub shared_used: u64,
}

/// `budget` capped at `cap_mib`, itself at least 2048 MiB, when one is
/// set.
pub fn capped(budget: u64, cap_mib: Option<i64>) -> u64 {
    cap_mib.map_or(budget, |mib| {
        let mib = u64::try_from(mib).unwrap_or(0).max(LEAST_CAP_MIB);
        budget.min(mib.saturating_mul(1 << 20))
    })
}

/// One group's figures, or `None` when Windows does not give them.
fn group(
    adapter: &IDXGIAdapter3,
    which: DXGI_MEMORY_SEGMENT_GROUP,
) -> Option<DXGI_QUERY_VIDEO_MEMORY_INFO> {
    let mut info = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
    unsafe { adapter.QueryVideoMemoryInfo(0, which, &raw mut info) }.ok()?;
    Some(info)
}

/// One group in full, for logs: budget, use, available for reservation
/// and reserved, in MiB.
fn shown(info: &DXGI_QUERY_VIDEO_MEMORY_INFO) -> String {
    format!(
        "budget {} MiB, used {} MiB, reservable {} MiB, reserved {} MiB",
        info.Budget >> 20,
        info.CurrentUsage >> 20,
        info.AvailableForReservation >> 20,
        info.CurrentReservation >> 20
    )
}

/// The card's memory now, through `adapter`; both groups logged when the
/// local budget moved by 256 MiB or more since the last look, with the
/// frames begun so far. `None` when Windows does not give the local
/// group.
pub fn video_memory(adapter: &IDXGIAdapter3) -> Option<VideoMemory> {
    let local = group(adapter, DXGI_MEMORY_SEGMENT_GROUP_LOCAL)?;
    let shared = group(adapter, DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL).unwrap_or_default();
    let last = LAST_BUDGET.swap(local.Budget, Ordering::AcqRel);
    let last_used = LAST_USED.swap(local.CurrentUsage, Ordering::AcqRel);
    if last.abs_diff(local.Budget) >= MOVED {
        tracing::info!(target: "d3d12", frames = crate::frames_begun(), from_mib = last >> 20, to_mib = local.Budget >> 20, used_before_mib = last_used >> 20, local = shown(&local), shared = shown(&shared), "the card's memory budget moved");
    }
    Some(VideoMemory {
        budget: capped(local.Budget, CAP.get()),
        used: local.CurrentUsage,
        shared_budget: shared.Budget,
        shared_used: shared.CurrentUsage,
    })
}
