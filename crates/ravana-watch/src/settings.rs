//! The switches that shape write tracking, read once at first use. The
//! defaults are those the runtime has always been measured with; tests set
//! other values through the same atomics.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicU64, Ordering};

use ravana_core::switches::{Flag, Number, Rule, Text};

/// Quiet bits, nothing-new skips, whole-range notes and known holes.
static LIGHT_REFRESH: Flag = Flag::new("RAVANA_LIGHT_REFRESH", Rule::OnUnlessZero);

/// Holes in placeholders known until the platform says otherwise.
static KNOWN_HOLES: Flag = Flag::new("RAVANA_KNOWN_HOLES", Rule::OnUnlessZero);

/// Whether a range starting in a hole can still be view memory.
static GUARD_HOLES: Flag = Flag::new("RAVANA_GUARD_HOLES", Rule::OnUnlessZero);

/// The guard batch at each submission.
static GUARD_BATCH: Flag = Flag::new("RAVANA_GUARD_BATCH", Rule::OnUnlessZero);

/// Windows asked every time whether a range is view memory.
static GUARD_ASK: Flag = Flag::new("RAVANA_GUARD_ASK", Rule::OnlyIfOne);

/// Pages the game shows at several addresses guarded together.
static VIEW_GUARD: Flag = Flag::new("RAVANA_VIEW_GUARD", Rule::OnUnlessZero);

/// A write fault opening only the view it went through.
static OPEN_ONE_VIEW: Flag = Flag::new("RAVANA_OPEN_ONE_VIEW", Rule::OnUnlessZero);

/// Microseconds a block opened by a fault rests before it is guarded
/// again; `0` none, values up to 1 the default.
static GUARD_REST: Number = Number::new("RAVANA_GUARD_REST");

/// Milliseconds a block opened again within its rest rests longer; `0`
/// none.
static GUARD_HOT: Number = Number::new("RAVANA_GUARD_HOT");

/// Faults opening their block without the guard lock.
static FAULT_UNLOCKED: Flag = Flag::new("RAVANA_FAULT_UNLOCKED", Rule::OnUnlessZero);

/// Faults waiting for another's opening ask Windows whether the address
/// is writable.
static FAULT_ASK: Flag = Flag::new("RAVANA_FAULT_ASK", Rule::OnlyIfOne);

/// What pages written through the runtime's own views do.
static PAGE_WRITES: Text = Text::new("RAVANA_PAGE_WRITES");

/// The log keeps 4 KiB parts of pages.
static PAGE_PARTS: Flag = Flag::new("RAVANA_PAGE_PARTS", Rule::OnUnlessZero);

/// Trackers hand out 4 KiB parts of pages.
static TAKE_PARTS: Flag = Flag::new("RAVANA_TAKE_PARTS", Rule::OnUnlessZero);

/// One query for all of a submission's refreshes.
static ASK_ONCE: Flag = Flag::new("RAVANA_ASK_ONCE", Rule::OnUnlessZero);

/// The submission query begun on its own thread at lock time.
static ASK_FIRST: Flag = Flag::new("RAVANA_ASK_FIRST", Rule::OnUnlessZero);

/// A query holds all memory instead of its pages.
static ASK_HOLD_ALL: Flag = Flag::new("RAVANA_ASK_HOLD_ALL", Rule::OnlyIfOne);

/// The game's faulting stores done beside the guards.
static STORE_BESIDE: Flag = Flag::new("RAVANA_STORE_BESIDE", Rule::OnUnlessZero);

/// The game's copies done beside the guards.
static COPY_BESIDE: Flag = Flag::new("RAVANA_COPY_BESIDE", Rule::OnlyIfOne);

/// Write-back through Ravana's own views of the game's pages.
static LAND_BESIDE: Flag = Flag::new("RAVANA_LAND_BESIDE", Rule::OnUnlessZero);

/// Write-back through own views even while a mapping change is under way.
static LAND_ANYTIME: Flag = Flag::new("RAVANA_LAND_ANYTIME", Rule::OnUnlessZero);

/// The priority helper threads take, -2..2.
static HELPER_PRIORITY: Number = Number::new("RAVANA_HELPER_PRIORITY");

/// Which threads ask for the fast cores: 0 none, 1 frame-critical, 2 also
/// helpers, 3 also the many.
static FAST_CORES: Number = Number::new("RAVANA_FAST_CORES");

/// Bit of [`Settings::page_writes`]: open guarded blocks under pages
/// written through own views.
pub(crate) const PAGE_WRITES_GUARDS: u32 = 1;

/// Bit of [`Settings::page_writes`]: placed textures under them due again.
pub(crate) const PAGE_WRITES_SLOTS: u32 = 2;

/// Bit of [`Settings::page_writes`]: both, for finished plain reads too.
pub(crate) const PAGE_WRITES_READS: u32 = 4;

/// The settings, read once.
#[derive(Debug)]
pub(crate) struct Settings {
    /// `RAVANA_LIGHT_REFRESH`.
    pub(crate) light: AtomicBool,
    /// `RAVANA_KNOWN_HOLES`, with light refresh.
    pub(crate) known_holes: AtomicBool,
    /// `RAVANA_GUARD_HOLES`.
    pub(crate) guard_holes: AtomicBool,
    /// `RAVANA_GUARD_BATCH`.
    pub(crate) guard_batch: AtomicBool,
    /// `RAVANA_GUARD_ASK`.
    pub(crate) guard_ask: AtomicBool,
    /// `RAVANA_VIEW_GUARD`.
    pub(crate) view_guard: AtomicBool,
    /// `RAVANA_OPEN_ONE_VIEW`.
    pub(crate) open_one_view: AtomicBool,
    /// `RAVANA_GUARD_REST`, in microseconds.
    pub(crate) rest_us: AtomicU64,
    /// `RAVANA_GUARD_HOT`, in microseconds.
    pub(crate) hot_us: AtomicU64,
    /// `RAVANA_FAULT_UNLOCKED`.
    pub(crate) fault_unlocked: AtomicBool,
    /// `RAVANA_FAULT_ASK`.
    pub(crate) fault_ask: AtomicBool,
    /// `RAVANA_PAGE_WRITES`, as bits.
    pub(crate) page_writes: AtomicU32,
    /// `RAVANA_PAGE_PARTS`.
    pub(crate) page_parts: AtomicBool,
    /// `RAVANA_TAKE_PARTS`.
    pub(crate) take_parts: AtomicBool,
    /// `RAVANA_ASK_ONCE`.
    pub(crate) ask_once: AtomicBool,
    /// `RAVANA_ASK_FIRST`.
    pub(crate) ask_first: AtomicBool,
    /// `RAVANA_ASK_HOLD_ALL`.
    pub(crate) ask_hold_all: AtomicBool,
    /// `RAVANA_STORE_BESIDE`.
    pub(crate) store_beside: AtomicBool,
    /// `RAVANA_COPY_BESIDE`.
    pub(crate) copy_beside: AtomicBool,
    /// `RAVANA_LAND_BESIDE`.
    pub(crate) land_beside: AtomicBool,
    /// `RAVANA_LAND_ANYTIME`.
    pub(crate) land_anytime: AtomicBool,
    /// `RAVANA_HELPER_PRIORITY`, clamped to -2..2.
    pub(crate) helper_priority: AtomicI64,
    /// `RAVANA_FAST_CORES`.
    pub(crate) fast_cores: AtomicI64,
}

/// The settings, once read.
static SETTINGS: OnceLock<Settings> = OnceLock::new();

/// The settings, read from the switches the first time.
pub(crate) fn get() -> &'static Settings {
    SETTINGS.get_or_init(read)
}

/// Reads every switch.
fn read() -> Settings {
    let light = LIGHT_REFRESH.on();
    let rest = match GUARD_REST.get() {
        Some(0) => 0,
        Some(value) if value > 1 => value.unsigned_abs(),
        _ => 3_000,
    };
    let hot = GUARD_HOT
        .get()
        .map_or(50, |value| value.clamp(0, 1_000_000))
        * 1_000;
    Settings {
        light: AtomicBool::new(light),
        known_holes: AtomicBool::new(light && KNOWN_HOLES.on()),
        guard_holes: AtomicBool::new(GUARD_HOLES.on()),
        guard_batch: AtomicBool::new(GUARD_BATCH.on()),
        guard_ask: AtomicBool::new(GUARD_ASK.on()),
        view_guard: AtomicBool::new(VIEW_GUARD.on()),
        open_one_view: AtomicBool::new(OPEN_ONE_VIEW.on()),
        rest_us: AtomicU64::new(rest),
        hot_us: AtomicU64::new(hot.unsigned_abs()),
        fault_unlocked: AtomicBool::new(FAULT_UNLOCKED.on()),
        fault_ask: AtomicBool::new(FAULT_ASK.on()),
        page_writes: AtomicU32::new(page_writes(PAGE_WRITES.get())),
        page_parts: AtomicBool::new(PAGE_PARTS.on()),
        take_parts: AtomicBool::new(TAKE_PARTS.on()),
        ask_once: AtomicBool::new(ASK_ONCE.on()),
        ask_first: AtomicBool::new(ASK_FIRST.on()),
        ask_hold_all: AtomicBool::new(ASK_HOLD_ALL.on()),
        store_beside: AtomicBool::new(STORE_BESIDE.on()),
        copy_beside: AtomicBool::new(COPY_BESIDE.on()),
        land_beside: AtomicBool::new(LAND_BESIDE.on()),
        land_anytime: AtomicBool::new(LAND_ANYTIME.on()),
        helper_priority: AtomicI64::new(HELPER_PRIORITY.or(1).clamp(-2, 2)),
        fast_cores: AtomicI64::new(FAST_CORES.or(2)),
    }
}

/// The bits `RAVANA_PAGE_WRITES` stands for: unset and `guards` open
/// guards (1); `0` nothing; `1` guards and slots (3); `slots` (2); `all`
/// (7).
fn page_writes(text: Option<&str>) -> u32 {
    match text {
        Some("0") => 0,
        Some("1") => PAGE_WRITES_GUARDS | PAGE_WRITES_SLOTS,
        Some("slots") => PAGE_WRITES_SLOTS,
        Some("all") => PAGE_WRITES_GUARDS | PAGE_WRITES_SLOTS | PAGE_WRITES_READS,
        _ => PAGE_WRITES_GUARDS,
    }
}

impl Settings {
    /// Whether light refresh is on.
    pub(crate) fn light(&self) -> bool {
        self.light.load(Ordering::Relaxed)
    }

    /// Whether known holes are on.
    pub(crate) fn known_holes(&self) -> bool {
        self.light() && self.known_holes.load(Ordering::Relaxed)
    }

    /// Whether the log keeps parts.
    pub(crate) fn page_parts(&self) -> bool {
        self.page_parts.load(Ordering::Relaxed)
    }

    /// Whether pages the game shows at several addresses are guarded
    /// together.
    pub(crate) fn view_guard(&self) -> bool {
        self.view_guard.load(Ordering::Relaxed)
    }

    /// Whether a write opens only the view it went through.
    pub(crate) fn open_one_view(&self) -> bool {
        self.open_one_view.load(Ordering::Relaxed)
    }

    /// The rest after a fault, in microseconds.
    pub(crate) fn rest_us(&self) -> u64 {
        self.rest_us.load(Ordering::Relaxed)
    }

    /// The hot extension, in microseconds.
    pub(crate) fn hot_us(&self) -> u64 {
        self.hot_us.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use super::page_writes;

    /// Every value of `RAVANA_PAGE_WRITES` stands for its bits.
    #[test]
    fn page_write_values() {
        assert_eq!(page_writes(None), 1);
        assert_eq!(page_writes(Some("guards")), 1);
        assert_eq!(page_writes(Some("0")), 0);
        assert_eq!(page_writes(Some("1")), 3);
        assert_eq!(page_writes(Some("slots")), 2);
        assert_eq!(page_writes(Some("all")), 7);
    }
}
