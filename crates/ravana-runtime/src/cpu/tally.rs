//! Counts of the console instructions emulated for the game: faults by kind
//! and by site, lines zeroed by `CLZERO`, and the handler's time. A log
//! line each second shows the counts per frame and the busiest site. F3
//! shows the faults and the handler time per frame. The time covers the
//! handler only, not the kernel's exception dispatch.

use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};

use crate::crash;

/// The kind of a handled fault.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    /// A single `CLZERO`: one line zeroed.
    Line,
    /// A `CLZERO` loop, finished in one fault.
    Loop,
    /// `MONITORX`.
    Monitor,
    /// `MWAITX`.
    Wait,
    /// `RDPRU`.
    Counter,
    /// An SSE4a instruction.
    Sse4a,
}

/// The kinds counted.
const KINDS: usize = 6;

impl Kind {
    /// Every kind, in the line's order.
    const ALL: [Self; KINDS] = [
        Self::Line,
        Self::Loop,
        Self::Monitor,
        Self::Wait,
        Self::Counter,
        Self::Sse4a,
    ];

    /// The kind's index in [`Kind::ALL`].
    const fn index(self) -> usize {
        match self {
            Self::Line => 0,
            Self::Loop => 1,
            Self::Monitor => 2,
            Self::Wait => 3,
            Self::Counter => 4,
            Self::Sse4a => 5,
        }
    }

    /// The kind's name in the log line.
    const fn name(self) -> &'static str {
        match self {
            Self::Line => "a CLZERO line",
            Self::Loop => "a CLZERO zeroing loop",
            Self::Monitor => "MONITORX",
            Self::Wait => "MWAITX",
            Self::Counter => "RDPRU",
            Self::Sse4a => "SSE4a",
        }
    }
}

/// The most sites tracked. Faults at other sites are counted by kind only.
const SLOTS: usize = 64;

/// Faults of each kind since the last tell.
static FAULTS: [AtomicU64; KINDS] = [const { AtomicU64::new(0) }; KINDS];

/// Lines `CLZERO` zeroed since the last tell.
static LINES: AtomicU64 = AtomicU64::new(0);

/// The handler's nanoseconds since the last tell.
static NANOS: AtomicU64 = AtomicU64::new(0);

/// A code address where console instructions fault.
#[derive(Debug)]
struct Site {
    /// The instruction's address.
    address: u64,
    /// The kind of its faults, as a [`Kind::index`].
    kind: AtomicU8,
    /// Faults taken there.
    faults: AtomicU64,
    /// Faults taken there at the last tell.
    told: AtomicU64,
}

/// The sites, by a hash of their address.
static SITES: [OnceLock<Site>; SLOTS] = [const { OnceLock::new() }; SLOTS];

/// Held while a site is added, so that each is added once.
static ADDING: Mutex<()> = Mutex::new(());

/// Counts a fault at `address` of kind `kind`. It zeroed `lines` lines and
/// took `nanos` nanoseconds in the handler.
pub(super) fn count(address: u64, kind: Kind, lines: u64, nanos: u64) {
    FAULTS[kind.index()].fetch_add(1, Ordering::Relaxed);
    if lines > 0 {
        LINES.fetch_add(lines, Ordering::Relaxed);
    }
    NANOS.fetch_add(nanos, Ordering::Relaxed);
    if let Some(site) = find(address).or_else(|| add(address, kind)) {
        site.faults.fetch_add(1, Ordering::Relaxed);
        site.kind
            .store(u8::try_from(kind.index()).unwrap_or(0), Ordering::Relaxed);
    }
}

/// Faults taken at `address` so far, if they were counted there.
#[cfg(test)]
pub(super) fn faults_at(address: u64) -> Option<u64> {
    find(address).map(|site| site.faults.load(Ordering::Relaxed))
}

/// The slot the site at `address` is looked for from.
fn slot(address: u64) -> usize {
    let mixed = address.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 58;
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

/// Adds the site at `address` with kind `kind`, unless another thread just
/// added it. `None` when no slot is left.
fn add(address: u64, kind: Kind) -> Option<&'static Site> {
    let _adding = ADDING.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(site) = find(address) {
        return Some(site);
    }
    let start = slot(address);
    let empty = (0..SLOTS)
        .map(|step| &SITES[(start + step) % SLOTS])
        .find(|slot| slot.get().is_none())?;
    Some(empty.get_or_init(|| Site {
        address,
        kind: AtomicU8::new(u8::try_from(kind.index()).unwrap_or(0)),
        faults: AtomicU64::new(0),
        told: AtomicU64::new(0),
    }))
}

/// One second's counts: faults by kind, lines zeroed, handler
/// nanoseconds, and the busiest site with its faults.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Taken {
    /// Faults of each kind, by [`Kind::index`].
    faults: [u64; KINDS],
    /// Lines zeroed.
    lines: u64,
    /// The handler's nanoseconds.
    nanos: u64,
    /// The site that faulted most, its kind and its faults.
    busiest: Option<(u64, Kind, u64)>,
}

/// Takes the counts since the last take, set back to none.
fn take() -> Taken {
    let faults = FAULTS
        .each_ref()
        .map(|faults| faults.swap(0, Ordering::Relaxed));
    let busiest = SITES
        .iter()
        .filter_map(OnceLock::get)
        .map(|site| {
            let now = site.faults.load(Ordering::Relaxed);
            let before = site.told.swap(now, Ordering::Relaxed);
            let kind = Kind::ALL[usize::from(site.kind.load(Ordering::Relaxed)) % KINDS];
            (site.address, kind, now.saturating_sub(before))
        })
        .filter(|&(_, _, faults)| faults > 0)
        .max_by_key(|&(_, _, faults)| faults);
    Taken {
        faults,
        lines: LINES.swap(0, Ordering::Relaxed),
        nanos: NANOS.swap(0, Ordering::Relaxed),
        busiest,
    }
}

/// `count` per frame over `frames` frames.
#[expect(clippy::cast_precision_loss, reason = "counts a second are small")]
fn per_frame(count: u64, frames: u64) -> f64 {
    count as f64 / frames.max(1) as f64
}

/// Faults per frame and handler milliseconds per frame in `taken`, over
/// `frames` frames.
fn shown(taken: &Taken, frames: u64) -> (f64, f64) {
    let faults: u64 = taken.faults.iter().sum();
    (
        per_frame(faults, frames),
        per_frame(taken.nanos, frames) / 1e6,
    )
}

/// Logs the counts once a second when there are any, and sends the faults
/// and handler time per frame to F3. `frames` is the second's frame
/// count.
pub(crate) fn speak(frames: u64, _long: bool) {
    let taken = take();
    if taken.faults.iter().all(|&faults| faults == 0) {
        return;
    }
    let (faults, milliseconds) = shown(&taken, frames);
    ravana_graphics::output::overlay::console_second(faults, milliseconds);
    let of = |kind: Kind| format!("{:.1}", per_frame(taken.faults[kind.index()], frames));
    let busiest = taken
        .busiest
        .map_or_else(String::new, |(address, kind, faults)| {
            format!(
                "{} at {} ({:.1})",
                kind.name(),
                crash::place(address),
                per_frame(faults, frames)
            )
        });
    tracing::info!(
        target: "cpu",
        clzero_lines = %of(Kind::Line),
        clzero_loops = %of(Kind::Loop),
        lines_zeroed = %format!("{:.1}", per_frame(taken.lines, frames)),
        monitorx = %of(Kind::Monitor),
        mwaitx = %of(Kind::Wait),
        rdpru = %of(Kind::Counter),
        sse4a = %of(Kind::Sse4a),
        handler_us = %format!("{:.1}", milliseconds * 1e3),
        %busiest,
        "console instructions emulated per frame, with the handler time"
    );
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;

    use super::{Kind, Taken, count, find, per_frame, shown, take};

    /// Faults are counted by kind and by site, and lines and handler time
    /// are summed. A take returns them once, with the busiest site, and
    /// resets them.
    #[test]
    fn counts_by_kind_and_site() {
        let busy = 0x7FFE_0000_1000;
        let quiet = 0x7FFE_0000_2000;
        for _ in 0..3 {
            count(busy, Kind::Loop, 40, 2_000);
        }
        count(quiet, Kind::Wait, 0, 500);
        let taken = take();
        assert!(taken.faults[Kind::Loop.index()] >= 3);
        assert!(taken.faults[Kind::Wait.index()] >= 1);
        assert!(taken.lines >= 120);
        assert!(taken.nanos >= 6_500);
        let site = find(busy).unwrap();
        assert!(site.faults.load(Ordering::Relaxed) >= 3);
        assert_eq!(site.kind.load(Ordering::Relaxed), 1);
        assert!(find(quiet).is_some());
        assert!(taken.busiest.is_some_and(|(_, _, faults)| faults >= 3));
        let again = take();
        assert!(again.busiest.is_none_or(|(at, _, _)| at != busy));
    }

    /// Per-frame figures sum the faults of every kind and give the handler
    /// time in milliseconds.
    #[test]
    fn reads_a_frame() {
        let taken = Taken {
            faults: [6, 3, 0, 0, 1, 0],
            lines: 300,
            nanos: 4_000_000,
            busiest: None,
        };
        assert_eq!(shown(&taken, 2), (5.0, 2.0));
        assert!((per_frame(1, 0) - 1.0).abs() < f64::EPSILON);
    }
}
