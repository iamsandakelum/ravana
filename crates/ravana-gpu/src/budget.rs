//! The card's memory as Windows grants it to this process: its use, its
//! budget and the system memory the card reaches. The figures are asked at
//! most every 100 ms, and at once when Windows says the budget changed;
//! between asks, the bytes Ravana has made resident since tell what the
//! figures cannot show yet. `RAVANA_VRAM_BUDGET_MB` caps the budget, at
//! 2 GiB at least, so a run can be weighed as a smaller card.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex, OnceLock, PoisonError};
use std::time::Instant;

use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Graphics::Dxgi::{
    DXGI_MEMORY_SEGMENT_GROUP_LOCAL, DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL, IDXGIAdapter4,
};
use windows::Win32::System::Threading::CreateEventW;

/// Bytes in a MiB.
const MIB: u64 = 1 << 20;

/// How old the figures [`card`] gives may be, in milliseconds.
const FRESH_MS: u64 = 100;

/// A move of the budget at least this large is logged.
const LOGGED_CHANGE: u64 = 256 * MIB;

/// The smallest budget `RAVANA_VRAM_BUDGET_MB` sets.
const LEAST_CAP: u64 = 2048 * MIB;

/// The card's memory and the system memory it reaches, as Windows grants
/// them to this process, in bytes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Card {
    /// The card's memory in use.
    pub(crate) used: u64,
    /// What Windows grants of it, no more than `RAVANA_VRAM_BUDGET_MB`.
    pub(crate) budget: u64,
    /// What could be reserved of it.
    pub(crate) reservable: u64,
    /// What is reserved of it.
    pub(crate) reserved: u64,
    /// The system memory the card reaches, in use.
    pub(crate) shared: u64,
    /// What Windows grants of that.
    pub(crate) shared_budget: u64,
    /// The bytes Ravana had made resident when these were asked.
    pub(crate) made: u64,
}

impl Card {
    /// No figures.
    const NONE: Self = Self {
        used: 0,
        budget: 0,
        reservable: 0,
        reserved: 0,
        shared: 0,
        shared_budget: 0,
        made: 0,
    };
}

/// Figures kept for [`FRESH_MS`].
#[derive(Debug)]
struct Cache {
    /// When they were asked, in milliseconds from the start plus 1; 0
    /// before the first.
    asked: AtomicU64,
    /// The figures.
    card: Mutex<Card>,
}

impl Cache {
    /// Nothing asked yet.
    const fn new() -> Self {
        Self {
            asked: AtomicU64::new(0),
            card: Mutex::new(Card::NONE),
        }
    }

    /// The figures at `now`, in milliseconds plus 1: those kept while they
    /// are fresh, else asked again with `ask` by the one caller that takes
    /// the turn, the others keeping to those kept.
    fn get(&self, now: u64, ask: impl FnOnce() -> Option<Card>) -> Card {
        let asked = self.asked.load(Ordering::Acquire);
        let stale = asked == 0 || now >= asked + FRESH_MS;
        if stale
            && self
                .asked
                .compare_exchange(asked, now, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            && let Some(card) = ask()
        {
            self.put(now, card);
            return card;
        }
        self.kept()
    }

    /// Keeps `card`, asked at `now`.
    fn put(&self, now: u64, card: Card) {
        *self.card.lock().unwrap_or_else(PoisonError::into_inner) = card;
        self.asked.store(now, Ordering::Release);
    }

    /// The figures kept.
    fn kept(&self) -> Card {
        *self.card.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The figures last asked.
static CACHE: Cache = Cache::new();

/// Bytes Ravana has made resident on the card so far.
static MADE: AtomicU64 = AtomicU64::new(0);

/// The budget last logged, for telling a move of it.
static LOGGED: AtomicU64 = AtomicU64::new(0);

/// Moves of the budget of [`LOGGED_CHANGE`] or more so far.
static CHANGES: AtomicU64 = AtomicU64::new(0);

/// Milliseconds since the first call.
pub(crate) fn now_ms() -> u64 {
    static START: LazyLock<Instant> = LazyLock::new(Instant::now);
    u64::try_from(START.elapsed().as_millis()).unwrap_or(u64::MAX)
}

/// How long Windows keeps a piece of the card's memory there when the
/// card runs past its budget, against the others.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Keep {
    /// Ravana's own memory every submission reads: the page directory and
    /// upload memory.
    Always,
    /// Memory shaders write or read at every frame: render targets, textures
    /// shaders write, mirrors of the game's memory.
    Hot,
}

/// Asks Windows to keep `pageable` in the card's memory before memory of a
/// lower priority when the card runs past its budget, as `keep` says.
/// Textures keep the normal priority, so they are what moves to the PC's
/// memory first, rather than the targets every pass draws into.
pub(crate) fn keep(pageable: &impl windows::core::Interface, keep: Keep) {
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_RESIDENCY_PRIORITY_HIGH, D3D12_RESIDENCY_PRIORITY_MAXIMUM, ID3D12Device1,
        ID3D12Pageable,
    };
    use windows::core::Interface as _;
    let Some(device) = crate::host::host().map(crate::host::Host::device) else {
        return;
    };
    let (Ok(device), Ok(pageable)) = (
        device.cast::<ID3D12Device1>(),
        pageable.cast::<ID3D12Pageable>(),
    ) else {
        return;
    };
    let priority = match keep {
        Keep::Always => D3D12_RESIDENCY_PRIORITY_MAXIMUM,
        Keep::Hot => D3D12_RESIDENCY_PRIORITY_HIGH,
    };
    let objects = [Some(pageable)];
    let _ = unsafe { device.SetResidencyPriority(1, objects.as_ptr(), &raw const priority) };
}

/// The figures, at most [`FRESH_MS`] old.
pub(crate) fn card() -> Card {
    CACHE.get(now_ms() + 1, ask)
}

/// The figures now, asked of Windows.
pub(crate) fn fresh() -> Card {
    let now = now_ms() + 1;
    match ask() {
        Some(card) => {
            CACHE.put(now, card);
            card
        }
        None => CACHE.kept(),
    }
}

/// Counts `bytes` of the card's memory made resident.
pub(crate) fn made(bytes: u64) {
    MADE.fetch_add(bytes, Ordering::Relaxed);
}

/// Bytes made resident since `card` was asked.
pub(crate) fn since_asked(card: &Card) -> u64 {
    MADE.load(Ordering::Relaxed).saturating_sub(card.made)
}

/// The line the card's memory is to stay under with a budget of `budget`
/// bytes: the budget less 768 MiB or a twentieth of it, whichever is more,
/// and never under nine tenths of it.
pub(crate) fn line(budget: u64) -> u64 {
    budget
        .saturating_sub((768 * MIB).max(budget / 20))
        .max(budget / 100 * 90)
}

/// Moves of the budget of 256 MiB or more so far.
pub(crate) fn changes() -> u64 {
    CHANGES.load(Ordering::Relaxed)
}

/// The cap `text`, a number of MiB, sets: at least [`LEAST_CAP`].
fn cap_of(text: &str) -> Option<u64> {
    let mib = text.trim().parse::<u64>().ok()?;
    Some((mib << 20).max(LEAST_CAP))
}

/// The cap `RAVANA_VRAM_BUDGET_MB` sets on the budget, logged once.
fn cap() -> Option<u64> {
    static CAP: OnceLock<Option<u64>> = OnceLock::new();
    *CAP.get_or_init(|| {
        let cap = cap_of(&std::env::var("RAVANA_VRAM_BUDGET_MB").ok()?)?;
        tracing::info!(target: "d3d12", mib = cap >> 20, "the card's budget is taken as no more than RAVANA_VRAM_BUDGET_MB");
        Some(cap)
    })
}

/// The figures as Windows gives them now, the budget capped; a move of the
/// budget of [`LOGGED_CHANGE`] or more is logged. `None` without a device.
fn ask() -> Option<Card> {
    let host = crate::host::host()?;
    let made = MADE.load(Ordering::Relaxed);
    let local = host.memory(DXGI_MEMORY_SEGMENT_GROUP_LOCAL)?;
    let shared = host.memory(DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL)?;
    let card = Card {
        used: local.CurrentUsage,
        budget: cap().map_or(local.Budget, |cap| local.Budget.min(cap)),
        reservable: local.AvailableForReservation,
        reserved: local.CurrentReservation,
        shared: shared.CurrentUsage,
        shared_budget: shared.Budget,
        made,
    };
    note_budget(&card);
    Some(card)
}

/// Logs a move of the budget of [`LOGGED_CHANGE`] or more since the last
/// one logged, with what was in use.
fn note_budget(card: &Card) {
    let logged = LOGGED.load(Ordering::Relaxed);
    if logged == 0 {
        let _ = LOGGED.compare_exchange(0, card.budget, Ordering::Relaxed, Ordering::Relaxed);
        return;
    }
    if logged.abs_diff(card.budget) < LOGGED_CHANGE
        || LOGGED
            .compare_exchange(logged, card.budget, Ordering::Relaxed, Ordering::Relaxed)
            .is_err()
    {
        return;
    }
    CHANGES.fetch_add(1, Ordering::Relaxed);
    tracing::info!(
        target: "d3d12",
        from_mib = logged >> 20,
        to_mib = card.budget >> 20,
        used_mib = card.used >> 20,
        shared_mib = card.shared >> 20,
        "the card's budget changed"
    );
}

/// An event Windows sets whenever the card's budget changes, registered on
/// `adapter`, and the registration's cookie.
fn register(adapter: &IDXGIAdapter4) -> windows::core::Result<(HANDLE, u32)> {
    let event = unsafe { CreateEventW(None, false, false, None) }?;
    match unsafe { adapter.RegisterVideoMemoryBudgetChangeNotificationEvent(event) } {
        Ok(cookie) => Ok((event, cookie)),
        Err(error) => {
            let _ = unsafe { CloseHandle(event) };
            Err(error)
        }
    }
}

/// An event Windows sets whenever the card's budget changes; `None`
/// without a device or when Windows refuses one, which is logged.
pub(crate) fn watch() -> Option<HANDLE> {
    let host = crate::host::host()?;
    register(host.adapter())
        .inspect_err(|error| tracing::warn!(target: "d3d12", %error, "no word from Windows when the card's budget changes; it is asked every second instead"))
        .ok()
        .map(|(event, _)| event)
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_FENCE_FLAG_NONE, D3D12_HEAP_DESC, D3D12_HEAP_FLAG_ALLOW_ONLY_NON_RT_DS_TEXTURES,
        D3D12_HEAP_FLAG_CREATE_NOT_RESIDENT, D3D12_HEAP_FLAGS, D3D12_HEAP_PROPERTIES,
        D3D12_HEAP_TYPE_DEFAULT, D3D12_RESIDENCY_FLAG_DENY_OVERBUDGET, ID3D12Device, ID3D12Device3,
        ID3D12Fence, ID3D12Heap, ID3D12Pageable,
    };
    use windows::Win32::Graphics::Dxgi::{
        DXGI_MEMORY_SEGMENT_GROUP_LOCAL, DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL,
    };
    use windows::core::Interface;

    use super::{Cache, Card, MIB, cap_of, line, register};

    /// A heap of 64 MiB of the card's memory for textures, made resident
    /// now unless `later`.
    fn heap(device: &ID3D12Device, later: bool) -> Option<ID3D12Heap> {
        let flags = if later {
            D3D12_HEAP_FLAG_CREATE_NOT_RESIDENT
        } else {
            D3D12_HEAP_FLAGS(0)
        };
        let desc = D3D12_HEAP_DESC {
            SizeInBytes: 64 * MIB,
            Properties: D3D12_HEAP_PROPERTIES {
                Type: D3D12_HEAP_TYPE_DEFAULT,
                ..Default::default()
            },
            Alignment: 0,
            Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_NON_RT_DS_TEXTURES | flags,
        };
        let mut heap: Option<ID3D12Heap> = None;
        unsafe { device.CreateHeap(&raw const desc, &raw mut heap) }.ok()?;
        heap
    }

    /// Prints what 1 GiB of the card's memory costs the PC's commit and
    /// the process's private memory.
    #[test]
    #[ignore = "takes 1 GiB of the card; run by hand to measure"]
    #[expect(clippy::print_stdout, reason = "the figures are the measurement")]
    fn probe_card_memory_commit() {
        let Some(card) = crate::host::card() else {
            return;
        };
        let before = ravana_sys::memory::status().unwrap();
        let private = ravana_sys::memory::process().private;
        let used = super::fresh().used;
        let heaps: Vec<ID3D12Heap> = (0..16).filter_map(|_| heap(card.device(), false)).collect();
        let after = ravana_sys::memory::status().unwrap();
        let mib = |more: u64, less: u64| (i128::from(more) - i128::from(less)) / i128::from(MIB);
        println!(
            "{} MiB of heaps: free commit {} MiB, private {} MiB, card use {} MiB",
            heaps.len() * 64,
            mib(after.commit_available, before.commit_available),
            mib(ravana_sys::memory::process().private, private),
            mib(super::fresh().used, used),
        );
        assert_eq!(heaps.len(), 16);
    }

    /// Prints where Windows refuses heaps made resident only within the
    /// budget, against the budget.
    #[test]
    #[ignore = "fills the card to its budget; run by hand to measure"]
    #[expect(clippy::print_stdout, reason = "the figures are the measurement")]
    fn probe_overbudget_refusal() {
        let Some(card) = crate::host::card() else {
            return;
        };
        let device: ID3D12Device3 = card.device().cast().unwrap();
        let fence: ID3D12Fence = unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
        let start = super::fresh();
        let mut heaps = Vec::new();
        let refused = loop {
            if heaps.len() >= 256 {
                break None;
            }
            let Some(made) = heap(card.device(), true) else {
                break None;
            };
            let value = heaps.len() as u64 + 1;
            let pageable: ID3D12Pageable = made.cast().unwrap();
            let asked = unsafe {
                device.EnqueueMakeResident(
                    D3D12_RESIDENCY_FLAG_DENY_OVERBUDGET,
                    &[Some(pageable)],
                    &fence,
                    value,
                )
            };
            if let Err(error) = asked {
                break Some(error);
            }
            while unsafe { fence.GetCompletedValue() } < value {
                std::thread::yield_now();
            }
            heaps.push(made);
        };
        let end = super::fresh();
        println!(
            "budget {} MiB, line {} MiB; use {} MiB before, {} MiB after {} heaps of 64 MiB; refused: {:?}",
            start.budget / MIB,
            line(start.budget) / MIB,
            start.used / MIB,
            end.used / MIB,
            heaps.len(),
            refused.map(|error| error.code()),
        );
    }

    /// The line keeps 768 MiB or a twentieth of the budget free, and never
    /// less than a tenth of it.
    #[test]
    fn line_follows_budget() {
        for (budget, expected) in [(7123, 6410), (6736, 6062), (10_600, 9832), (4096, 3686)] {
            assert_eq!(line(budget * MIB) / MIB, expected, "budget {budget} MiB");
        }
    }

    /// A cap below 2 GiB is taken as 2 GiB; one that is no number, as none.
    #[test]
    fn budget_cap_has_a_floor() {
        assert_eq!(cap_of("1000"), Some(2048 * MIB));
        assert_eq!(cap_of(" 4096 "), Some(4096 * MIB));
        assert_eq!(cap_of("lots"), None);
    }

    /// Figures are kept 100 ms, then asked again.
    #[test]
    fn cache_refreshes_after_100_ms() {
        let cache = Cache::new();
        let asks = Cell::new(0);
        let ask = |used: u64| {
            asks.set(asks.get() + 1);
            Some(Card {
                used,
                ..Card::default()
            })
        };
        assert_eq!(cache.get(1, || ask(1)).used, 1);
        assert_eq!(cache.get(60, || ask(2)).used, 1);
        assert_eq!(cache.get(100, || ask(3)).used, 1);
        assert_eq!(cache.get(101, || ask(4)).used, 4);
        assert_eq!(cache.get(150, || None).used, 4);
        assert_eq!(asks.get(), 2);
    }

    /// The card's figures are had for both memory groups, and Windows takes
    /// an event for budget changes.
    #[test]
    fn budget_and_event_are_had() {
        let Some(card) = crate::host::card() else {
            return;
        };
        let local = card.memory(DXGI_MEMORY_SEGMENT_GROUP_LOCAL).unwrap();
        let shared = card.memory(DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL).unwrap();
        assert!(local.Budget > 0 && shared.Budget > 0);
        let (event, cookie) = register(card.adapter()).unwrap();
        unsafe {
            card.adapter()
                .UnregisterVideoMemoryBudgetChangeNotification(cookie);
        }
        unsafe { CloseHandle(event) }.unwrap();
        assert!(super::fresh().budget > 0);
    }
}
