//! What holds memory, by kind. On the card: the PC textures Ravana makes,
//! by what they hold, the blocks they are placed in and Ravana's own
//! memory, against what Windows says is in use; the rest is the driver's.
//! In the PC: what the process's private memory is spent on, against the
//! free memory and commit left. Both are logged with every heartbeat and
//! when the device is lost. The PC's state follows its free memory and
//! commit: pressed at 3 GiB of memory or 4 GiB of commit and pagefile
//! growth left, calm again at 5 and 6 GiB, critical under 1.5 GiB of commit
//! or right after the PC ran out of memory.

pub(crate) mod census;

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

use windows::Win32::Foundation::E_OUTOFMEMORY;

use crate::budget;

/// Bytes in a GiB.
const GIB: u64 = 1 << 30;

/// Milliseconds an out-of-memory error keeps the PC critical.
const SHORT_MS: u64 = 500;

/// Milliseconds between looks at how far the pagefiles can grow.
const GROWTH_MS: u64 = 5000;

/// Milliseconds over which the growth of targets is told.
const GREW_MS: u64 = 20_000;

/// Bytes an in-process pipeline is taken to hold, until measured.
const PIPELINE_BYTES: u64 = 86 << 10;

/// What a PC texture holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    /// A render target or depth buffer.
    Targets,
    /// The colour twin of a depth buffer shaders write.
    Twins,
    /// A texture shaders write.
    Written,
    /// A texture filled from title memory or written by the CPU.
    Textures,
    /// The guard views of textures not yet made show.
    Guard,
}

impl Kind {
    /// How many kinds there are.
    const COUNT: usize = 5;

    /// Its place in a [`Textures`] ledger.
    const fn index(self) -> usize {
        self as usize
    }
}

/// Bytes of PC textures alive by kind: committed, then placed in blocks.
#[derive(Debug)]
struct Textures([[AtomicU64; 2]; Kind::COUNT]);

impl Textures {
    /// None yet.
    const fn new() -> Self {
        Self([const { [const { AtomicU64::new(0) }; 2] }; Kind::COUNT])
    }

    /// The bytes of `kind`, committed or placed.
    fn slot(&self, kind: Kind, placed: bool) -> Option<&AtomicU64> {
        self.0.get(kind.index())?.get(usize::from(placed))
    }

    /// Counts `bytes` more of `kind`, committed or placed.
    fn add(&self, kind: Kind, bytes: u64, placed: bool) {
        if let Some(slot) = self.slot(kind, placed) {
            slot.fetch_add(bytes, Ordering::Relaxed);
        }
    }

    /// Counts `bytes` of `kind` gone, committed or placed.
    fn sub(&self, kind: Kind, bytes: u64, placed: bool) {
        if let Some(slot) = self.slot(kind, placed) {
            slot.fetch_sub(bytes, Ordering::Relaxed);
        }
    }

    /// Bytes of `kind`, committed and placed together.
    fn kind(&self, kind: Kind) -> u64 {
        [false, true]
            .into_iter()
            .filter_map(|placed| self.slot(kind, placed))
            .map(|bytes| bytes.load(Ordering::Relaxed))
            .sum()
    }

    /// Bytes of every kind, committed or placed.
    fn all(&self, placed: bool) -> u64 {
        self.0
            .iter()
            .filter_map(|slot| slot.get(usize::from(placed)))
            .map(|bytes| bytes.load(Ordering::Relaxed))
            .sum()
    }
}

/// The PC textures alive.
static TEXTURES: Textures = Textures::new();

/// Bytes of the game's sections open as arenas, pinned in the PC's memory.
static ARENAS: AtomicU64 = AtomicU64::new(0);

/// When the PC last ran out of memory, in milliseconds plus 1; 0 never.
static SHORT_AT: AtomicU64 = AtomicU64::new(0);

/// The PC's state, as [`Host`] numbers it.
static HOST: AtomicU8 = AtomicU8::new(0);

/// How far the pagefiles can still grow, in bytes, as last looked at.
static GROWTH: AtomicU64 = AtomicU64::new(0);

/// When the pagefiles were last looked at, in milliseconds plus 1.
static GROWTH_AT: AtomicU64 = AtomicU64::new(0);

/// Bytes of targets, twins and written textures over the last
/// [`GREW_MS`], with when each was taken, oldest first.
static TARGETS_SEEN: Mutex<VecDeque<(u64, u64)>> = Mutex::new(VecDeque::new());

/// Counts a PC texture of `kind` taking `bytes`, placed in a block or
/// committed; a committed one is card memory made resident now.
pub(crate) fn add(kind: Kind, bytes: u64, placed: bool) {
    TEXTURES.add(kind, bytes, placed);
    if !placed {
        budget::made(bytes);
    }
}

/// Counts a PC texture of `kind` taking `bytes` gone.
pub(crate) fn sub(kind: Kind, bytes: u64, placed: bool) {
    TEXTURES.sub(kind, bytes, placed);
}

/// Counts an arena of `bytes` opened on the GPU, or let go when not
/// `open`.
pub(crate) fn arena(bytes: u64, open: bool) {
    if open {
        ARENAS.fetch_add(bytes, Ordering::Relaxed);
    } else {
        ARENAS.fetch_sub(bytes, Ordering::Relaxed);
    }
}

/// Notes `error` when it is the PC running out of memory.
pub(crate) fn out_of_memory(error: &windows::core::Error) {
    if error.code() == E_OUTOFMEMORY {
        SHORT_AT.store(budget::now_ms() + 1, Ordering::Relaxed);
    }
}

/// How short the PC is of memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Host {
    /// Memory and commit to spare.
    Calm,
    /// Little memory or commit left.
    Pressed,
    /// Commit nearly gone, or memory just refused.
    Critical,
}

impl Host {
    /// The state numbered `number` in [`HOST`].
    const fn from_number(number: u8) -> Self {
        match number {
            1 => Self::Pressed,
            2 => Self::Critical,
            _ => Self::Calm,
        }
    }

    /// Its name in the log.
    const fn name(self) -> &'static str {
        match self {
            Self::Calm => "calm",
            Self::Pressed => "pressed",
            Self::Critical => "critical",
        }
    }
}

/// The PC's state as last sampled.
pub(crate) fn host() -> Host {
    Host::from_number(HOST.load(Ordering::Relaxed))
}

/// The state that follows `was` with `free_ram` and `free_commit` left and
/// the pagefiles able to grow by `growth`, `short` right after the PC ran
/// out of memory: critical under 1.5 GiB of commit, growth aside; pressed
/// from 3 GiB of memory or 4 GiB of commit and growth, until both are back
/// at 5 and 6 GiB.
fn next(was: Host, free_ram: u64, free_commit: u64, growth: u64, short: bool) -> Host {
    if short || free_commit < 3 * GIB / 2 {
        return Host::Critical;
    }
    let commit = free_commit.saturating_add(growth);
    let pressed = if was == Host::Calm {
        free_ram <= 3 * GIB || commit <= 4 * GIB
    } else {
        free_ram < 5 * GIB || commit < 6 * GIB
    };
    if pressed { Host::Pressed } else { Host::Calm }
}

/// How far the pagefiles can still grow, looked at again every
/// [`GROWTH_MS`]; `status` is the figures now.
fn growth(now: u64, status: &ravana_sys::memory::MemoryStatus) -> u64 {
    let at = GROWTH_AT.load(Ordering::Relaxed);
    if at == 0 || now >= at + GROWTH_MS {
        GROWTH_AT.store(now, Ordering::Relaxed);
        GROWTH.store(
            ravana_sys::memory::pagefile_growth(status),
            Ordering::Relaxed,
        );
    }
    GROWTH.load(Ordering::Relaxed)
}

/// Bytes of the textures that hold what the GPU draws: targets, twins and
/// written textures.
fn targets_bytes() -> u64 {
    [Kind::Targets, Kind::Twins, Kind::Written]
        .into_iter()
        .map(|kind| TEXTURES.kind(kind))
        .sum()
}

/// How much `seen`, bytes with when each was taken, grew: from the least
/// of them to the last.
fn grew(seen: &VecDeque<(u64, u64)>) -> u64 {
    let least = seen.iter().map(|&(_, bytes)| bytes).min().unwrap_or(0);
    seen.back()
        .map_or(0, |&(_, last)| last.saturating_sub(least))
}

/// Bytes of PC textures of `kind` alive.
pub(crate) fn kind(kind: Kind) -> u64 {
    TEXTURES.kind(kind)
}

/// Bytes the targets grew by over the last [`GREW_MS`].
pub(crate) fn targets_grew() -> u64 {
    grew(&TARGETS_SEEN.lock().unwrap_or_else(PoisonError::into_inner))
}

/// Samples the PC's state and the targets' bytes, and the census, from the
/// residency thread about once a second; a change of state is logged.
pub(crate) fn sample() {
    let now = budget::now_ms() + 1;
    {
        let mut seen = TARGETS_SEEN.lock().unwrap_or_else(PoisonError::into_inner);
        seen.push_back((now, targets_bytes()));
        while seen
            .front()
            .is_some_and(|&(taken, _)| taken + GREW_MS < now)
        {
            seen.pop_front();
        }
    }
    census::sample(now);
    let Ok(status) = ravana_sys::memory::status() else {
        return;
    };
    let growth = growth(now, &status);
    let short_at = SHORT_AT.load(Ordering::Relaxed);
    let short = short_at != 0 && now < short_at + SHORT_MS;
    let was = host();
    let state = next(
        was,
        status.available_physical,
        status.commit_available,
        growth,
        short,
    );
    if state == was {
        return;
    }
    HOST.store(state as u8, Ordering::Relaxed);
    if state == Host::Calm {
        tracing::info!(target: "d3d12", memory = crate::pressure::figures(), growth_mib = growth >> 20, "host memory pressure cleared");
    } else {
        tracing::warn!(target: "d3d12", host = state.name(), memory = crate::pressure::figures(), growth_mib = growth >> 20, "host memory pressure");
    }
}

/// Bytes of the card's memory Ravana keeps for itself: the page
/// directory, the upload ring with its large pieces, the view heap and the
/// swap chain.
fn own() -> u64 {
    let (pages, large) = crate::ring::made();
    let views = crate::title::title()
        .views()
        .map_or(0, crate::views::Views::bytes);
    crate::directory::BYTES
        + pages * crate::ring::PAGE
        + large
        + views
        + crate::present::chain_bytes()
}

/// Logs what holds the card's memory and the process's, and the census,
/// when the device is lost.
pub(crate) fn lost() {
    log();
    census::log(budget::now_ms() + 1);
}

/// Logs what holds the card's memory and the process's, and what the
/// residences did.
pub(crate) fn log() {
    let mib = |bytes: u64| bytes >> 20;
    let signed_mib = |more: u64, less: u64| {
        let difference = i128::from(more) - i128::from(less);
        i64::try_from(difference / i128::from(1_u64 << 20)).unwrap_or(0)
    };
    let card = budget::card();
    let blocks = crate::vram::held();
    let committed = TEXTURES.all(false);
    let placed = TEXTURES.all(true);
    let blocks_bytes = blocks.blocks * crate::vram::BLOCK;
    let spares = blocks.spare * crate::vram::BLOCK;
    let own = own();
    let charged = committed + blocks_bytes + spares + own;
    let [blocks_made, blocks_refused, blocks_inline, unripe_waits] = crate::vram::counts();
    let (rounds, rounds_ms) = crate::residency::fence::rounds();
    tracing::info!(
        target: "d3d12",
        budget_mib = mib(card.budget),
        used_mib = mib(card.used),
        line_mib = mib(budget::line(card.budget)),
        reservable_mib = mib(card.reservable),
        reserved_mib = mib(card.reserved),
        shared_mib = mib(card.shared),
        shared_budget_mib = mib(card.shared_budget),
        targets_mib = mib(TEXTURES.kind(Kind::Targets)),
        twins_mib = mib(TEXTURES.kind(Kind::Twins)),
        written_mib = mib(TEXTURES.kind(Kind::Written)),
        textures_mib = mib(TEXTURES.kind(Kind::Textures)),
        guard_mib = mib(TEXTURES.kind(Kind::Guard)),
        placed_mib = mib(placed),
        blocks_mib = mib(blocks_bytes),
        blocks_free_mib = mib(blocks_bytes.saturating_sub(blocks.used)),
        blocks_free_ripe_mib = mib(blocks.free_ripe),
        blocks_made,
        blocks_refused,
        blocks_inline,
        unripe_waits,
        mapping_rounds = rounds,
        mapping_ms = rounds_ms,
        slots_left = crate::views::left(),
        spares_mib = mib(spares),
        small_waste_mib = mib(crate::vram::small_waste()),
        own_mib = mib(own),
        unattributed_mib = signed_mib(card.used + budget::since_asked(&card), charged),
        targets_grew_mib = mib(targets_grew()),
        budget_changes = budget::changes(),
        "card memory"
    );
    let process = ravana_sys::memory::process();
    let status = ravana_sys::memory::status().ok();
    let heap = crate::pressure::process_heap().map_or(0, |(_, committed)| committed);
    let [game_committed, _, game_heap, _] = crate::pressure::game_memory();
    let pipelines = crate::pipeline::built();
    let pipelines_bytes = pipelines * PIPELINE_BYTES;
    let staging = crate::staging::held().0;
    let (allocators, lists) = crate::pool::made();
    tracing::info!(
        target: "d3d12",
        private_mib = mib(process.private),
        working_set_mib = mib(process.working_set),
        free_ram_mib = status.map_or(0, |status| mib(status.available_physical)),
        free_commit_mib = status.map_or(0, |status| mib(status.commit_available)),
        growth_mib = mib(GROWTH.load(Ordering::Relaxed)),
        host = host().name(),
        card_charged_mib = mib(charged),
        pinned_arenas_mib = mib(ARENAS.load(Ordering::Relaxed)),
        staging_mib = mib(staging),
        process_heap_mib = mib(heap),
        game_committed_mib = mib(game_committed),
        game_heap_mib = mib(game_heap),
        pipelines,
        pipelines_est_mib = mib(pipelines_bytes),
        allocators,
        allocators_renewed = crate::pool::renewed(),
        lists,
        unattributed_mib = signed_mib(process.private, charged + staging + heap + pipelines_bytes),
        unattributed_pct = (process.private.saturating_sub(charged + staging + heap + pipelines_bytes) * 100)
            .checked_div(process.private)
            .unwrap_or(0),
        "memory by kind"
    );
    crate::residency::log();
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use super::{GIB, Host, Kind, Textures, grew, next};

    /// Kinds keep their committed and placed bytes apart, and add up.
    #[test]
    fn kinds_add_up() {
        let textures = Textures::new();
        textures.add(Kind::Written, 3, true);
        textures.add(Kind::Written, 4, false);
        textures.add(Kind::Twins, 5, false);
        textures.add(Kind::Textures, 7, true);
        assert_eq!(textures.kind(Kind::Written), 7);
        assert_eq!(textures.kind(Kind::Targets), 0);
        assert_eq!(textures.all(true), 10);
        assert_eq!(textures.all(false), 9);
        textures.sub(Kind::Written, 3, true);
        assert_eq!(textures.all(true), 7);
        assert_eq!(textures.kind(Kind::Written), 4);
    }

    /// Either low memory or low commit enters pressure; both must recover
    /// to leave it.
    #[test]
    fn pressure_enters_on_either_and_clears_on_both() {
        let calm = Host::Calm;
        let pressed = Host::Pressed;
        assert_eq!(next(calm, 12 * GIB, 4 * GIB, 0, false), pressed);
        assert_eq!(next(calm, 3 * GIB, 16 * GIB, 0, false), pressed);
        assert_eq!(next(calm, 4 * GIB, 5 * GIB, 0, false), calm);
        assert_eq!(next(pressed, 4 * GIB, 7 * GIB, 0, false), pressed);
        assert_eq!(next(pressed, 6 * GIB, 5 * GIB, 0, false), pressed);
        assert_eq!(next(pressed, 5 * GIB, 6 * GIB, 0, false), calm);
        assert_eq!(next(Host::Critical, 4 * GIB, 8 * GIB, 0, false), pressed);
    }

    /// Only low commit or memory just refused is critical; low memory
    /// alone is not, nor does pagefile growth save low commit.
    #[test]
    fn critical_by_commit_only() {
        assert_eq!(next(Host::Calm, 0, 8 * GIB, 0, false), Host::Pressed);
        assert_eq!(next(Host::Calm, 8 * GIB, GIB, 0, false), Host::Critical);
        assert_eq!(
            next(Host::Calm, 8 * GIB, GIB, 20 * GIB, false),
            Host::Critical
        );
        assert_eq!(next(Host::Calm, 8 * GIB, 8 * GIB, 0, true), Host::Critical);
    }

    /// Pagefile growth keeps low commit from pressing, but not low memory.
    #[test]
    fn growth_counts_for_pressed_only() {
        assert_eq!(next(Host::Calm, 8 * GIB, 3 * GIB, 0, false), Host::Pressed);
        assert_eq!(
            next(Host::Calm, 8 * GIB, 3 * GIB, 4 * GIB, false),
            Host::Calm
        );
        assert_eq!(
            next(Host::Calm, 2 * GIB, 3 * GIB, 40 * GIB, false),
            Host::Pressed
        );
    }

    /// Growth is told from the least seen to the last.
    #[test]
    fn targets_growth_is_from_the_least() {
        let seen: VecDeque<(u64, u64)> = [(1, 500), (2, 300), (3, 900)].into();
        assert_eq!(grew(&seen), 600);
        assert_eq!(grew(&VecDeque::new()), 0);
    }
}
