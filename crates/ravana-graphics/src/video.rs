//! The card's memory as Windows budgets it for the process: the local
//! group, the card's own memory, whose budget `RAVANA_VRAM_BUDGET_MB` caps
//! (at 2048 MiB at the least) when set, and the non-local group, system
//! memory the card reaches. With the texture detail `larp mode` a card of
//! 8 GB or less keeps [`SMALL_CARD_ROOM`] of the local budget free: Ravana
//! plans for the budget less it, before the cap, so every line made of the
//! budget comes that much lower; with any other texture detail it plans for
//! the budget whole. A local budget that moved by 256 MiB or more
//! since the last look is logged with both groups in full. Windows sets an
//! event of Ravana's whenever the budget changes, so the room's sweep reads
//! the new figures at once rather than at its next second.
//!
//! Windows keeps a backing store in the PC's memory for every allocation
//! in the card's own memory, to page it off the card: committed memory of
//! the process's own, as large as the allocation, write-combined, made
//! with it and never touched while it lies on the card. So the card's
//! memory in use is also in the process's private commit, and takes no
//! RAM there; the commit less the card's is the PC memory the process
//! holds, its own and what Windows paged off the card ([`pc_in_use`]).

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

use ravana_core::graphics::TextureDetail;
use ravana_core::switches::Number;
use windows::Win32::Foundation::WAIT_OBJECT_0;
use windows::Win32::Graphics::Dxgi::{
    DXGI_MEMORY_SEGMENT_GROUP, DXGI_MEMORY_SEGMENT_GROUP_LOCAL,
    DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL, DXGI_QUERY_VIDEO_MEMORY_INFO, IDXGIAdapter3,
};
use windows::Win32::System::Threading::WaitForSingleObject;

/// The card's memory of its own on `adapter`, as Windows describes the
/// adapter; none where it does not say.
pub fn own_memory(adapter: &IDXGIAdapter3) -> Option<u64> {
    let description = unsafe { adapter.GetDesc1() }.ok()?;
    u64::try_from(description.DedicatedVideoMemory)
        .ok()
        .filter(|&bytes| bytes > 0)
}

/// The most of the card's own memory used everywhere, in MiB.
static CAP: Number = Number::new("RAVANA_VRAM_BUDGET_MB");

/// The least a cap may be, in MiB.
const LEAST_CAP_MIB: u64 = 2048;

/// The most memory of its own, in whole gigabytes as cards are sold, of a
/// card that keeps [`SMALL_CARD_ROOM`] free.
const SMALL_CARD_MOST: u64 = 8;

/// The room a card of 8 GB or less keeps free of the budget Windows gives
/// it with the texture detail `larp mode`: 512 MiB, what other builds keep
/// free on a card with a budget under 10 GiB for the upscaler's and frame
/// generation's runtimes and the driver's own memory, which no pool names.
pub const SMALL_CARD_ROOM: u64 = 512 << 20;

/// The card's memory of its own, 0 where Windows does not say, and the
/// texture detail, read at the first look at its memory for the run.
static CARD: OnceLock<(u64, TextureDetail)> = OnceLock::new();

/// The bytes a card with `own` bytes of memory of its own keeps free of
/// the budget Windows gives it with the texture detail `detail`:
/// [`SMALL_CARD_ROOM`] with `larp mode` on a card of 8 GB or less, counted
/// in whole gigabytes as cards are sold; none on a larger card, on one of
/// unknown memory, 0, and with any other texture detail.
pub const fn kept_free(own: u64, detail: TextureDetail) -> u64 {
    if matches!(detail, TextureDetail::ByCard)
        && own > 0
        && own.div_ceil(1 << 30) <= SMALL_CARD_MOST
    {
        SMALL_CARD_ROOM
    } else {
        0
    }
}

/// The budget Ravana plans for on a card with `own` bytes of memory of its
/// own, Windows giving it `budget`, with the texture detail `detail`: the
/// budget less what the card keeps free ([`kept_free`]), then capped at
/// `cap_mib` as [`capped`] caps it.
pub fn planned(budget: u64, own: u64, detail: TextureDetail, cap_mib: Option<i64>) -> u64 {
    capped(budget.saturating_sub(kept_free(own, detail)), cap_mib)
}

/// The memory of its own of the card on `adapter` and the texture detail,
/// read at the first look at its memory, Windows giving it `budget` then:
/// where the card keeps room free, its memory, the room, the budget, the
/// one planned and the target and the copies' line made of it are told.
fn card_on(adapter: &IDXGIAdapter3, budget: u64) -> (u64, TextureDetail) {
    *CARD.get_or_init(|| {
        let own = own_memory(adapter).unwrap_or(0);
        let detail = crate::resource::detail::setting();
        let kept = kept_free(own, detail);
        if kept > 0 {
            let planned = planned(budget, own, detail, CAP.get());
            let target = crate::resource::room::target_of(planned);
            let line = crate::resource::room::card_line(planned);
            tracing::info!(target: "d3d12", %detail, own_mib = own >> 20, kept_free_mib = kept >> 20, budget_mib = budget >> 20, planned_mib = planned >> 20, target_mib = target >> 20, line_mib = line >> 20, "a card of 8 GB or less keeps more of its budget free for the texture detail, every line made of the budget lower (RAVANA_TEXTURE_DETAIL)");
        }
        (own, detail)
    })
}

/// The bytes the card keeps free of the budget Windows gives it; none
/// before the first look at its memory.
pub fn kept_free_now() -> u64 {
    CARD.get()
        .map_or(0, |&(own, detail)| kept_free(own, detail))
}

/// How far the local budget moves before it is logged.
const MOVED: u64 = 256 << 20;

/// The local budget at the last look.
static LAST_BUDGET: AtomicU64 = AtomicU64::new(0);

/// The use of the card's own memory at the last look.
static LAST_USED: AtomicU64 = AtomicU64::new(0);

/// The event Windows sets when the card's memory budget changes, with the
/// cookie it was registered under; none where Windows took none.
static CHANGES: OnceLock<Option<(crate::residency::Event, u32)>> = OnceLock::new();

/// Budget changes Windows told since the start.
static CHANGED: AtomicU64 = AtomicU64::new(0);

/// Whether Windows told, since the last ask, that the budget of `adapter`'s
/// memory changed: an event registered with the first adapter asked, then
/// looked at without waiting, counted.
pub fn budget_changed(adapter: &IDXGIAdapter3) -> bool {
    let changes = CHANGES.get_or_init(|| {
        let event = crate::residency::Event::new().ok()?;
        let cookie =
            unsafe { adapter.RegisterVideoMemoryBudgetChangeNotificationEvent(event.0) }.ok()?;
        Some((event, cookie))
    });
    let Some((event, _)) = changes else {
        return false;
    };
    let told = unsafe { WaitForSingleObject(event.0, 0) } == WAIT_OBJECT_0;
    if told {
        CHANGED.fetch_add(1, Ordering::Relaxed);
    }
    told
}

/// Budget changes Windows told since the start.
pub fn budget_changes() -> u64 {
    CHANGED.load(Ordering::Relaxed)
}

/// The card's own memory in use at the last look, in bytes, 0 before the
/// first: the part of the process's private commit that is the backing
/// stores of its allocations on the card.
pub fn card_charge() -> u64 {
    LAST_USED.load(Ordering::Relaxed)
}

/// The PC memory in use of a process whose private commit is `private`,
/// `card` bytes of it the backing stores of its allocations on the card:
/// the commit less the card's, what it holds of the PC's memory and page
/// file.
pub const fn pc_in_use(private: u64, card: u64) -> u64 {
    private.saturating_sub(card)
}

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

/// The card's memory now, through `adapter`, its budget the one Ravana
/// plans for ([`planned`]); both groups logged when the local budget Windows
/// gives moved by 256 MiB or more since the last look, with the frames begun
/// so far. `None` when Windows does not give the local group.
pub fn video_memory(adapter: &IDXGIAdapter3) -> Option<VideoMemory> {
    let local = group(adapter, DXGI_MEMORY_SEGMENT_GROUP_LOCAL)?;
    let shared = group(adapter, DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL).unwrap_or_default();
    let last = LAST_BUDGET.swap(local.Budget, Ordering::AcqRel);
    let last_used = LAST_USED.swap(local.CurrentUsage, Ordering::AcqRel);
    if last.abs_diff(local.Budget) >= MOVED {
        tracing::info!(target: "d3d12", frames = crate::frames_begun(), from_mib = last >> 20, to_mib = local.Budget >> 20, used_before_mib = last_used >> 20, local = shown(&local), shared = shown(&shared), "the card's memory budget moved");
    }
    let (own, detail) = card_on(adapter, local.Budget);
    Some(VideoMemory {
        budget: planned(local.Budget, own, detail, CAP.get()),
        used: local.CurrentUsage,
        shared_budget: shared.Budget,
        shared_used: shared.CurrentUsage,
    })
}
