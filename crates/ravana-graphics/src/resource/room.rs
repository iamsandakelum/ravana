//! The room copies have in the card's memory and in the PC's memory the
//! card reads, spec 07 3.13 and 3.14 at their plainest. Each memory has an
//! account: the use its figures gave at the last sweep, the line copies
//! are kept under, and the bytes copies took since, so that every copy
//! asks before it is made whether it fits, between sweeps too. The PC's
//! memory also has no room while the PC is short of memory. The sweep, at
//! most once a second as a submission starts, reads the figures, lets
//! copies of game-filled textures go once they have stood idle long
//! enough, sooner and more of them the nearer the card's use is to the
//! line, and every five seconds tells where the process's memory goes. A
//! copy goes only when its texture alone holds it: no list, slot or
//! upload names it, and nothing the card wrote is in it. A texture whose
//! copy went makes it again at its next use and is uploaded again.

#[cfg(test)]
use std::sync::PoisonError;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, TryLockError};
use std::time::{Duration, Instant};

use ravana_core::console::Console;
use ravana_core::graphics::Upscaling;
use ravana_core::switches::{Flag, Number, Rule};

use super::copies;
use crate::host::Host;

/// One memory's room for copies: the bytes in use when its figures were
/// last read, the line copies are kept under, 0 before any figures, and
/// the bytes copies took since.
#[derive(Debug, Default)]
pub struct Account {
    /// The bytes in use at the last reading.
    used: AtomicU64,
    /// The line; 0 for none known.
    line: AtomicU64,
    /// The bytes copies took since the last reading.
    since: AtomicU64,
}

impl Account {
    /// An account with no figures read.
    pub const fn new() -> Self {
        Self {
            used: AtomicU64::new(0),
            line: AtomicU64::new(0),
            since: AtomicU64::new(0),
        }
    }

    /// Takes in figures read: `used` bytes in use, copies kept under
    /// `line`, 0 for none known; what copies took before is in them.
    pub fn read(&self, used: u64, line: u64) {
        self.used.store(used, Ordering::Relaxed);
        self.line.store(line, Ordering::Relaxed);
        self.since.store(0, Ordering::Relaxed);
    }

    /// The line; 0 for none known.
    pub fn line(&self) -> u64 {
        self.line.load(Ordering::Relaxed)
    }

    /// The bytes in use as far as it knows: those read and those copies
    /// took since.
    pub fn in_use(&self) -> u64 {
        self.used
            .load(Ordering::Relaxed)
            .saturating_add(self.since.load(Ordering::Relaxed))
    }

    /// Whether anything more fits: under the line, or no line known.
    pub fn has_room(&self) -> bool {
        self.has_room_keeping(0)
    }

    /// Whether anything more fits with `kept` bytes kept aside: under the
    /// line, or no line known.
    pub fn has_room_keeping(&self, kept: u64) -> bool {
        self.has_room_crediting(kept, 0)
    }

    /// Whether anything more fits with `kept` bytes kept aside and
    /// `credit` bytes of its use free for copies all the same: under the
    /// line, or no line known.
    pub fn has_room_crediting(&self, kept: u64, credit: u64) -> bool {
        let line = self.line();
        line == 0 || self.in_use().saturating_sub(credit).saturating_add(kept) < line
    }

    /// Takes `bytes` for a copy when they fit under the line, or with no
    /// line known: whether they were taken.
    pub fn take(&self, bytes: u64) -> bool {
        self.take_keeping(bytes, 0)
    }

    /// Takes `bytes` for a copy when they fit under the line with `kept`
    /// bytes kept aside, or with no line known: whether they were taken.
    pub fn take_keeping(&self, bytes: u64, kept: u64) -> bool {
        self.take_crediting(bytes, kept, 0)
    }

    /// Takes `bytes` for a copy when they fit under the line with `kept`
    /// bytes kept aside and `credit` bytes of its use free for copies all
    /// the same, or with no line known: whether they were taken.
    pub fn take_crediting(&self, bytes: u64, kept: u64, credit: u64) -> bool {
        let line = self.line();
        let used = self
            .used
            .load(Ordering::Relaxed)
            .saturating_sub(credit)
            .saturating_add(kept);
        self.since
            .try_update(Ordering::AcqRel, Ordering::Relaxed, |since| {
                let after = since.saturating_add(bytes);
                (line == 0 || used.saturating_add(after) <= line).then_some(after)
            })
            .is_ok()
    }

    /// Takes `bytes` when the use with them, what was taken since the
    /// last reading counted, stays at or under `line`: whether they were
    /// taken.
    pub fn take_under(&self, bytes: u64, line: u64) -> bool {
        let used = self.used.load(Ordering::Relaxed);
        self.since
            .try_update(Ordering::AcqRel, Ordering::Relaxed, |since| {
                let after = since.saturating_add(bytes);
                (used.saturating_add(after) <= line).then_some(after)
            })
            .is_ok()
    }

    /// Gives back `bytes` taken since the last reading.
    pub fn give_back(&self, bytes: u64) {
        let _ = self
            .since
            .try_update(Ordering::AcqRel, Ordering::Relaxed, |since| {
                Some(since.saturating_sub(bytes))
            });
    }

    /// The bytes copies took since the last reading.
    pub fn taken_since(&self) -> u64 {
        self.since.load(Ordering::Relaxed)
    }

    /// Counts `bytes` a copy took that is made whatever the room.
    pub fn count(&self, bytes: u64) {
        self.since.fetch_add(bytes, Ordering::Relaxed);
    }
}

/// The card's room for copies.
static CARD: Account = Account::new();

/// The room for copies in the PC's memory the card reads.
static PC: Account = Account::new();

/// Whether the PC was short of memory at the last sweep.
static SHORT: AtomicBool = AtomicBool::new(false);

/// The most room kept for render targets, in MiB:
/// `RAVANA_CARD_ROOM_FOR_TARGETS_MB`, at most 8,192, 0 for none; else
/// 3,072 for a Series X and 1,536 for a Series S.
static ROOM_FOR_TARGETS: Number = Number::new("RAVANA_CARD_ROOM_FOR_TARGETS_MB");

/// Milliseconds render targets stand still before their room is given
/// up: `RAVANA_CARD_ROOM_FOR_TARGETS_SETTLE_MS`, 20,000; 0 keeps it for
/// the run.
static TARGETS_SETTLE: Number = Number::new("RAVANA_CARD_ROOM_FOR_TARGETS_SETTLE_MS");

/// Whether a card whose use comes within 256 MiB of its budget has no room
/// for copies of game-filled textures, whatever its line:
/// `RAVANA_ROOM_REAL`, on unless 0.
static ROOM_REAL: Flag = Flag::new("RAVANA_ROOM_REAL", Rule::OnUnlessZero);

/// Whether the sweep reads the copies' figures it keeps room by from the
/// live copies alone, the card-level textures' left to the lines that
/// tell them: `RAVANA_SWEEP_LIVE_FIGURES`, on unless 0.
static LIVE_FIGURES: Flag = Flag::new("RAVANA_SWEEP_LIVE_FIGURES", Rule::OnUnlessZero);

/// Whether a texture the title shows is never held back for room: with no
/// room on the card or in the PC's
/// memory its copy is made from the levels that fit 256 KiB and grows once
/// there is room, the room kept for buffer copies and render targets left
/// to them, so a texture with no room outside it is made small rather than
/// taking it: `RAVANA_SHOWN_ALWAYS`, on unless 0.
#[cfg_attr(
    test,
    expect(
        dead_code,
        reason = "tests take shown textures as never held back only when a test has it"
    )
)]
static SHOWN_ALWAYS: Flag = Flag::new("RAVANA_SHOWN_ALWAYS", Rule::OnUnlessZero);

/// Whether a test has shown textures never held back whatever the switch
/// says.
#[cfg(test)]
pub(crate) static SHOWN_TESTED: AtomicBool = AtomicBool::new(false);

/// Whether a texture the title shows is never held back for room, as
/// `RAVANA_SHOWN_ALWAYS` says; in tests only as a test has it, so the tests
/// of holding back keep running the pass that holds back.
pub fn shown_always() -> bool {
    #[cfg(test)]
    {
        SHOWN_TESTED.load(Ordering::Relaxed)
    }
    #[cfg(not(test))]
    {
        SHOWN_ALWAYS.on()
    }
}

/// How near its budget the card's use may come while it has room.
const NEAR_BUDGET: u64 = 256 << 20;

/// What render targets must grow or fall by to count: 64 MiB.
const TARGETS_STEP: u64 = 64 << 20;

/// The most of the floor of game-filled copies: 2 GiB.
const MOST_FLOOR: u64 = 2 << 30;

/// The card's budget at the last sweep; 0 for none known.
static BUDGET: AtomicU64 = AtomicU64::new(0);

/// The bytes of copies of game-filled textures on the card at the last
/// sweep.
static FILLED: AtomicU64 = AtomicU64::new(0);

/// The room kept at the last sweep for buffer copies not made yet, then
/// for render targets.
static ROOM_KEPT: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];

/// The bytes of every copy of the title's textures on the card, those it
/// fills and those the card writes with their twins, at the last sweep that
/// counted them.
static TEXTURE_BYTES: AtomicU64 = AtomicU64::new(0);

/// The bytes of every copy of the title's textures on the card at the last
/// sweep that counted them, for Ravana's panels.
pub fn texture_bytes() -> u64 {
    TEXTURE_BYTES.load(Ordering::Relaxed)
}

/// The render targets' record: their bytes as recorded, and when they last
/// grew a step, in milliseconds.
static TARGETS: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];

/// Times the card's use was found near its budget with room under its
/// line.
static NEAR: AtomicU64 = AtomicU64::new(0);

/// Takes in what a sweep read: the card's use and line, the use and line
/// of the PC's memory the card reads (lines of 0 for none known), and
/// whether the PC is short of memory. The card's budget, its game-filled
/// copies and the room kept are forgotten until [`keep`] gives them.
pub fn read(card: (u64, u64), pc: (u64, u64), short: bool) {
    CARD.read(card.0, card.1);
    PC.read(pc.0, pc.1);
    SHORT.store(short, Ordering::Relaxed);
    BUDGET.store(0, Ordering::Relaxed);
    FILLED.store(0, Ordering::Relaxed);
    for kept in &ROOM_KEPT {
        kept.store(0, Ordering::Relaxed);
    }
}

/// Takes in, after a reading, the card's `budget`, the bytes of copies of
/// game-filled textures on it, `filled`, and the room kept for buffer
/// copies and for render targets not made yet, spec 07 3.13.
pub fn keep(budget: u64, filled: u64, buffers: u64, targets: u64) {
    BUDGET.store(budget, Ordering::Relaxed);
    FILLED.store(filled, Ordering::Relaxed);
    ROOM_KEPT[0].store(buffers, Ordering::Relaxed);
    ROOM_KEPT[1].store(targets, Ordering::Relaxed);
}

/// The room kept for buffer copies and render targets not made yet, as
/// the last sweep found it.
fn kept() -> u64 {
    ROOM_KEPT[0]
        .load(Ordering::Relaxed)
        .saturating_add(ROOM_KEPT[1].load(Ordering::Relaxed))
}

/// The floor under which copies of game-filled textures have room on a
/// card of `budget` bytes whatever its use, spec 07 3.13: a quarter of the
/// budget, at most 2 GiB; none with no budget known.
pub const fn floor(budget: u64) -> u64 {
    let quarter = budget / 4;
    if quarter < MOST_FLOOR {
        quarter
    } else {
        MOST_FLOOR
    }
}

/// The render targets' record after a reading of `targets` bytes at `now`
/// milliseconds, from `record` bytes that last grew at `grew`, spec 07
/// 3.13: growth of a step records them and starts the clock again; a fall
/// of a step lowers the record alone, so that growing back counts.
pub const fn targets_after(record: u64, grew: u64, targets: u64, now: u64) -> (u64, u64) {
    let grown = targets >= record.saturating_add(TARGETS_STEP);
    let fallen = targets.saturating_add(TARGETS_STEP) <= record;
    match (grown, fallen) {
        (true, _) => (targets, now),
        (false, true) => (targets, grew),
        (false, false) => (record, grew),
    }
}

/// The room kept of `most` bytes for render targets holding `targets`
/// bytes that have not grown for `still` milliseconds, spec 07 3.13: what
/// they do not hold yet; none once they hold half of it and have stood
/// still for `settle` milliseconds, which 0 never reaches.
pub const fn targets_kept(most: u64, targets: u64, still: u64, settle: u64) -> u64 {
    if settle != 0 && still >= settle && targets >= most / 2 {
        0
    } else {
        most.saturating_sub(targets)
    }
}

/// The most room kept for render targets, in bytes: as asked, or the
/// console's profile scaled by the share of the output's area the game
/// draws at for DLSS, [`target_share`], as the profile was measured for
/// targets made at the output's size.
fn most_for_targets() -> u64 {
    let console = crate::console();
    let profile = match console {
        Console::SeriesX => 3_072,
        Console::SeriesS => 1_536,
    };
    if let Some(asked) = ROOM_FOR_TARGETS.get() {
        return u64::try_from(asked.clamp(0, 8_192)).unwrap_or(0) << 20;
    }
    let share = target_share(console, crate::effective::effective().upscaling.runs);
    scaled_for_targets(profile << 20, share)
}

/// The share of the output's area the game's render targets are made at
/// while `upscaling` runs on `console`, as a numerator and denominator:
/// a DLSS mode's on a Series X, where the game draws its scene at that
/// share for it; none on a Series S, whose game keeps its own sizes
/// whatever upscales them, and none for the game's own or FSR.
pub fn target_share(console: Console, upscaling: Upscaling) -> Option<(u64, u64)> {
    match (console, upscaling) {
        (Console::SeriesX, Upscaling::Dlss(mode)) => {
            crate::upscale::plan::area_share(crate::upscale::plan::dlss_value(mode))
        }
        _ => None,
    }
}

/// `profile` bytes kept for render targets made at the output's size,
/// scaled by the `share` of the output's area they are made at, as a
/// numerator and denominator; all of it with none.
pub const fn scaled_for_targets(profile: u64, share: Option<(u64, u64)>) -> u64 {
    match share {
        Some((times, over)) if over > 0 && times < over => profile / over * times,
        _ => profile,
    }
}

/// The room to keep for render targets of `targets` bytes at `now`
/// milliseconds, their record moved on.
fn targets_room(targets: u64, now: u64) -> u64 {
    let (record, grew) = targets_after(
        TARGETS[0].load(Ordering::Relaxed),
        TARGETS[1].load(Ordering::Relaxed),
        targets,
        now,
    );
    TARGETS[0].store(record, Ordering::Relaxed);
    TARGETS[1].store(grew, Ordering::Relaxed);
    let settle = u64::try_from(TARGETS_SETTLE.or(20_000)).unwrap_or(0);
    targets_kept(
        most_for_targets(),
        targets,
        now.saturating_sub(grew),
        settle,
    )
}

/// Whether the copies of game-filled textures on the card, with what
/// copies took since, stand under the floor of its known budget.
fn under_floor() -> bool {
    let budget = BUDGET.load(Ordering::Relaxed);
    budget != 0
        && FILLED
            .load(Ordering::Relaxed)
            .saturating_add(CARD.taken_since())
            < floor(budget)
}

/// Whether the card's use, with what copies took since, comes within 256
/// MiB of its known budget, counted and told the first time and every
/// 20,000th: then no room with `RAVANA_ROOM_REAL`.
fn near_budget() -> bool {
    let budget = BUDGET.load(Ordering::Relaxed);
    let in_use = CARD.in_use();
    if budget == 0 || in_use.saturating_add(NEAR_BUDGET) <= budget {
        return false;
    }
    let times = NEAR.fetch_add(1, Ordering::Relaxed) + 1;
    let refused = ROOM_REAL.on();
    if times == 1 || times.is_multiple_of(20_000) {
        tracing::info!(target: "d3d12", times, in_use_mib = in_use >> 20, budget_mib = budget >> 20, refused, "the card's use is near its budget with room under its line");
    }
    refused
}

/// Whether the PC was short of memory at the last sweep.
pub fn short() -> bool {
    SHORT.load(Ordering::Relaxed)
}

/// Whether the card's use stood past the kept textures' target at the last
/// sweep.
static PAST_TARGET: AtomicBool = AtomicBool::new(false);

/// Whether the card's use stood past the kept textures' target at the last
/// sweep.
pub fn past_target() -> bool {
    PAST_TARGET.load(Ordering::Relaxed)
}

/// The commit free at the last look, `u64::MAX` before the first.
static COMMIT_FREE: AtomicU64 = AtomicU64::new(u64::MAX);

/// When the next look at the free commit is due, in [`now_ms`]'s
/// milliseconds.
static NEXT_COMMIT_LOOK: AtomicU64 = AtomicU64::new(0);

/// Until when uploads are held back after the PC refused memory for an
/// upload buffer, in [`now_ms`]'s milliseconds.
static UPLOADS_REFUSED_UNTIL: AtomicU64 = AtomicU64::new(0);

/// The milliseconds between looks at the free commit, as a texture pass
/// may run for seconds inside one frame.
const COMMIT_LOOK_EVERY: u64 = 32;

/// How long uploads are held back after a refused upload buffer.
const REFUSED_FOR: u64 = 500;

/// The free commit under which only a bake's texture pass runs, and under
/// which none does.
const PASS_RESERVE: (u64, u64) = (512 << 20, 256 << 20);

/// The free commit under which the PC's memory is short enough that a
/// texture pass asks 16 MiB a frame at most.
const CRITICAL_COMMIT: u64 = 1536 << 20;

/// What a texture pass asks a frame at most while the commit is critical,
/// and while the PC is short of memory.
const PREFETCH_MOST: (u64, u64) = (16 << 20, 64 << 20);

/// The commit free, looked at again once 32 ms have gone since the last
/// look; the last look's when the figures cannot be read.
fn commit_free() -> u64 {
    let now = now_ms();
    let next = NEXT_COMMIT_LOOK.load(Ordering::Relaxed);
    if now >= next
        && NEXT_COMMIT_LOOK
            .compare_exchange(
                next,
                now + COMMIT_LOOK_EVERY,
                Ordering::Relaxed,
                Ordering::Relaxed,
            )
            .is_ok()
        && let Ok(status) = ravana_sys::memory::status()
    {
        COMMIT_FREE.store(status.commit_available, Ordering::Relaxed);
    }
    COMMIT_FREE.load(Ordering::Relaxed)
}

/// Notes that the PC refused memory for an upload buffer: uploads are held
/// back for the next half second, as commit freed by others comes back.
pub fn upload_memory_refused() {
    UPLOADS_REFUSED_UNTIL.fetch_max(now_ms() + REFUSED_FOR, Ordering::Relaxed);
}

/// Whether uploads are held back after a refused upload buffer.
pub fn uploads_refused() -> bool {
    now_ms() < UPLOADS_REFUSED_UNTIL.load(Ordering::Relaxed)
}

/// Whether a texture pass, a bake's when `bake`, may run with `commit`
/// bytes of commit free: 512 MiB at least, 256 MiB for a bake's, so the
/// title's own allocations and the submissions in flight keep theirs.
pub const fn pass_reserve(commit: u64, bake: bool) -> bool {
    commit >= if bake { PASS_RESERVE.1 } else { PASS_RESERVE.0 }
}

/// Whether a texture pass, a bake's when `bake`, may run now: no refused
/// upload buffer in the last half second and the commit free its reserve
/// asks.
pub fn admit_texture_pass(bake: bool) -> bool {
    !uploads_refused() && pass_reserve(commit_free(), bake)
}

/// What a texture pass asks a frame at most of `bytes`: 16 MiB when the
/// commit is `critical`, 64 MiB when the PC is `short` of memory, else
/// `bytes`. A single texture may still go past it, the rest staying due
/// for later frames.
pub const fn prefetch_most(bytes: u64, critical: bool, short: bool) -> u64 {
    if critical {
        if bytes < PREFETCH_MOST.0 {
            bytes
        } else {
            PREFETCH_MOST.0
        }
    } else if short {
        if bytes < PREFETCH_MOST.1 {
            bytes
        } else {
            PREFETCH_MOST.1
        }
    } else {
        bytes
    }
}

/// What the frame's texture passes other than a bake's ask at most of
/// `bytes` now: the commit is critical under 1.5 GiB free or within half a
/// second of a refused upload buffer, and the PC short of memory as the
/// last sweep found it.
pub fn prefetch_limit(bytes: u64) -> u64 {
    prefetch_most(bytes, critical(), short())
}

/// Whether the PC's commit is critical: an upload buffer refused in the
/// last half second, or less commit free than the critical line.
pub fn critical() -> bool {
    uploads_refused() || commit_free() < CRITICAL_COMMIT
}

/// Whether the PC is short of memory after a reading of `physical` bytes of
/// free physical memory and `commit` bytes of commit left, when it `was`,
/// spec 07 3.13: short at 3 GiB of physical memory or 4 GiB of commit and
/// below, no longer short only at 5 GiB and 6 GiB and above, else as it
/// was.
pub const fn short_after(was: bool, physical: u64, commit: u64) -> bool {
    if physical <= 3 << 30 || commit <= 4 << 30 {
        true
    } else if physical >= 5 << 30 && commit >= 6 << 30 {
        false
    } else {
        was
    }
}

/// Counts `bytes` of the card's memory a copy took, every copy being made
/// whatever the room.
pub fn count_card(bytes: u64) {
    CARD.count(bytes);
}

/// The least margin between the card's budget and its target.
const MARGIN_LEAST: u64 = 256 << 20;

/// The card's budget as the last sweep read it; 0 with none known.
pub fn budget() -> u64 {
    BUDGET.load(Ordering::Relaxed)
}

/// The card's target, what everything Ravana puts on it aims to stay
/// under: its known budget less a sixteenth of it, at least 256 MiB; 0
/// with no budget known.
pub fn target() -> u64 {
    target_of(BUDGET.load(Ordering::Relaxed))
}

/// The target of a card with a budget of `budget` bytes: the budget less a
/// sixteenth of it, at least 256 MiB.
pub fn target_of(budget: u64) -> u64 {
    budget.saturating_sub((budget / 16).max(MARGIN_LEAST))
}

/// Whether `bytes` more on the card keep its use, with what was taken
/// since the last reading, at or under its target; yes with no budget
/// known. Nothing is taken.
pub fn stays_under_target(bytes: u64) -> bool {
    BUDGET.load(Ordering::Relaxed) == 0 || CARD.in_use().saturating_add(bytes) <= target()
}

/// Takes `bytes` of the card's memory when its use with them, what was
/// taken since the last reading counted, stays at or under its target,
/// or with no budget known, counted then: whether they were taken.
pub fn take_under_target(bytes: u64) -> bool {
    if BUDGET.load(Ordering::Relaxed) == 0 {
        CARD.count(bytes);
        return true;
    }
    CARD.take_under(bytes, target())
}

/// Whether `bytes` of the card's memory may go to a copy that has its
/// variant in the PC's memory the card reads, a streamed buffer's
/// allotment, a buffer taken as the card's or the alias pool's copy:
/// while the card's use with them, what was taken since the last reading
/// counted, stays at or under four fifths of its budget, the last fifth
/// left to textures and targets; taken when they may, and with no budget
/// known counted and allowed.
pub fn may_place(bytes: u64) -> bool {
    let budget = BUDGET.load(Ordering::Relaxed);
    if budget == 0 {
        CARD.count(bytes);
        return true;
    }
    CARD.take_under(bytes, budget / 5 * 4)
}

/// Takes `bytes` of the PC's memory the card reads for a copy: when they
/// fit under that memory's line, or no line is known. The PC being short
/// of memory refuses no copy, as a refusal frees nothing and leaves the
/// title's views null; the sweep trims instead.
pub fn take_pc(bytes: u64) -> bool {
    PC.take(bytes)
}

/// Counts `bytes` of a copy in the PC's memory the card reads, put there
/// whatever its line, as the texture pass puts one once the PC has room.
pub fn count_pc(bytes: u64) {
    PC.count(bytes);
}

/// The card's use as far as copies know and its line, then the same for
/// the PC's memory the card reads.
pub fn accounts() -> [(u64, u64); 2] {
    [(CARD.in_use(), CARD.line()), (PC.in_use(), PC.line())]
}

/// The share of the budget the line stands at, when set: 50 to 97.
static ROOM_PERCENT: Number = Number::new("RAVANA_TEXTURE_ROOM_PERCENT");

/// The least room kept under the budget: 768 MiB.
const KEPT: u64 = 768 << 20;

/// The time between sweeps, in milliseconds.
const EVERY_MS: u64 = 1_000;

/// The least milliseconds from a sweep to the next that a change of the
/// card's budget brings forward: `RAVANA_SWEEP_SOONEST_MS`; unset, as
/// [`soonest_ms`] gives.
static SOONEST_MS: Number = Number::new("RAVANA_SWEEP_SOONEST_MS");

/// The least milliseconds from a sweep to the next a change of the card's
/// budget brings forward with `RAVANA_SWEEP_SOONEST_MS` unset: half a
/// second. Windows told such changes 7.4 times a second on a PC short of
/// memory, each sweep 20 ms of the submitting thread's.
const SOONEST_DEFAULT: u64 = 500;

/// The frames a copy must also have stood idle.
const IDLE_FRAMES: u64 = 4;

/// The idle times in milliseconds after which copies of the title's
/// textures go: well under the line, near it, above it, with no budget
/// known, and at most while the PC is short of memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Idle {
    /// Under the line less two steps.
    pub under: u64,
    /// Under the line and five steps.
    pub near: u64,
    /// Above that.
    pub over: u64,
    /// With no budget known.
    pub unknown: u64,
    /// At most, while the PC is short of memory.
    pub short: u64,
}

/// The idle times copies go after: about three times spec 07 3.14 step
/// 5.2's under ten minutes, fifteen seconds near the
/// line, five above it, fifteen with no budget and fifteen at most while
/// the PC is short, as a copy let go after a second and a half was as
/// often as not made and uploaded again at the next look back, about a
/// hundred a second in the last story run.
pub const IDLE: Idle = Idle {
    under: 600_000,
    near: 15_000,
    over: 5_000,
    unknown: 15_000,
    short: 15_000,
};

/// When the last sweep ran, in milliseconds since the first.
static LAST: AtomicU64 = AtomicU64::new(0);

/// The room's turn: the sweep reads the figures into the accounts and
/// grows copies under it, and passes while another holds it.
static TURN: Mutex<()> = Mutex::new(());

/// Holds the room's turn for a test that sets the figures itself: no sweep
/// reads them or grows copies until the guard goes.
#[cfg(test)]
pub(crate) fn hold() -> MutexGuard<'static, ()> {
    TURN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether Windows told a change of the card's budget that no sweep has
/// read yet.
static BROUGHT: AtomicBool = AtomicBool::new(false);

/// The room's turn and the time on `host`, when a sweep is due now, as
/// [`due_at`] says, a change of the card's budget Windows tells kept until
/// a sweep reads it, the time then taken as the last, counted; none while
/// another holds the turn or the sweep is not due.
fn sweep_due_now(host: &Host) -> Option<(MutexGuard<'static, ()>, u64)> {
    let turn = match TURN.try_lock() {
        Ok(turn) => turn,
        Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
        Err(TryLockError::WouldBlock) => return None,
    };
    let now = now_ms();
    let last = LAST.load(Ordering::Relaxed);
    if host.adapter().is_some_and(crate::video::budget_changed) {
        BROUGHT.store(true, Ordering::Relaxed);
    }
    let brought = BROUGHT.load(Ordering::Relaxed);
    let due = due_at(now, last, brought, soonest_ms(SOONEST_MS.get()))
        && LAST
            .compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed)
            .is_ok();
    if !due {
        return None;
    }
    BROUGHT.store(false, Ordering::Relaxed);
    SWEPT[SWEEPS_AT].fetch_add(1, Ordering::Relaxed);
    if now < last.saturating_add(EVERY_MS) {
        SWEPT[EARLY_AT].fetch_add(1, Ordering::Relaxed);
    }
    Some((turn, now))
}

/// Whether a sweep is due at `now`, the last at `last`: a second after it,
/// or `soonest` milliseconds after it once a change of the card's budget
/// was told since, `brought`.
pub const fn due_at(now: u64, last: u64, brought: bool, soonest: u64) -> bool {
    now >= last.saturating_add(EVERY_MS) || (brought && now >= last.saturating_add(soonest))
}

/// The least milliseconds from a sweep to the next a change of the card's
/// budget brings forward that `asked`, `RAVANA_SWEEP_SOONEST_MS`, gives:
/// half a second unset, else as set, 0 or less at once.
pub fn soonest_ms(asked: Option<i64>) -> u64 {
    asked.map_or(SOONEST_DEFAULT, |asked| u64::try_from(asked).unwrap_or(0))
}

/// The parts of the room's sweep the preparing line times, in its order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SweepPart {
    /// Reading the figures: the card's and the PC's memory, the accounts
    /// and the room's terms.
    Figures = 0,
    /// The pool's blocks: those leaving the card and what lies in them.
    Blocks = 1,
    /// The copies of the title's textures: let go when idle, grown, sent
    /// back to the card.
    Copies = 2,
    /// The registry of placed textures.
    Registry = 3,
    /// The windows on title memory, and those in the card's mapped memory.
    Windows = 4,
    /// The pools: exact copies, spare scratch, pooled lists, upload
    /// buffers.
    Pools = 5,
    /// The kept heaps buffers are cut from.
    Heaps = 6,
    /// The lines told, where the meter's thread does not tell them: the
    /// card's memory itemized and where memory goes.
    Lines = 7,
}

/// The names of the sweep's parts in the preparing line, in
/// [`SweepPart`]'s order.
pub const SWEEP_PARTS: [&str; 8] = [
    "figures", "blocks", "copies", "registry", "windows", "pools", "heaps", "lines",
];

/// Where [`SWEPT`] counts the sweeps.
const SWEEPS_AT: usize = SWEEP_PARTS.len();

/// Where [`SWEPT`] counts the sweeps a change of the card's budget
/// brought forward.
const EARLY_AT: usize = SWEEP_PARTS.len() + 1;

/// The microseconds of each part of the sweep since the preparing line
/// last took them, then the sweeps and those brought forward.
static SWEPT: [AtomicU64; SWEEP_PARTS.len() + 2] =
    [const { AtomicU64::new(0) }; SWEEP_PARTS.len() + 2];

/// The time of a sweep by part, taken as it goes.
struct Laps(Instant);

impl Laps {
    /// Laps from now.
    fn begin() -> Self {
        Self(Instant::now())
    }

    /// Counts the time since the last lap to `part`.
    fn lap(&mut self, part: SweepPart) {
        let now = Instant::now();
        let micros = u64::try_from(now.duration_since(self.0).as_micros()).unwrap_or(u64::MAX);
        SWEPT[part as usize].fetch_add(micros, Ordering::Relaxed);
        self.0 = now;
    }
}

/// What the room's sweeps did since the preparing line last took it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Swept {
    /// Each part's microseconds, in [`SWEEP_PARTS`]'s order.
    pub parts: [u64; SWEEP_PARTS.len()],
    /// The sweeps.
    pub sweeps: u64,
    /// Those a change of the card's budget brought forward.
    pub early: u64,
}

impl Swept {
    /// The part that took most, by its place in [`SWEEP_PARTS`]; none
    /// with no time.
    pub fn top(&self) -> Option<usize> {
        let (at, &most) = self
            .parts
            .iter()
            .enumerate()
            .max_by_key(|&(_, &micros)| micros)?;
        (most > 0).then_some(at)
    }

    /// Each part's milliseconds a frame over `frames` frames, named, as the
    /// preparing line tells them.
    pub fn told(&self, frames: u64) -> String {
        SWEEP_PARTS
            .iter()
            .zip(self.parts)
            .map(|(name, micros)| format!("{name} {:.1}", ms_of(micros, frames)))
            .collect::<Vec<String>>()
            .join(", ")
    }
}

/// `micros` microseconds over `count`, in milliseconds.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's microseconds and counts are far below 2^52"
)]
fn ms_of(micros: u64, count: u64) -> f64 {
    micros as f64 / 1000.0 / count.max(1) as f64
}

/// Takes what the room's sweeps did since the last take, over `frames`
/// frames, a second's: the sweeps a second, a sweep's milliseconds, the
/// milliseconds a frame and the part that took most handed to Ravana's
/// panels while one shows.
pub fn swept(frames: u64) -> Swept {
    let counts = SWEPT
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed));
    let mut parts = [0; SWEEP_PARTS.len()];
    parts.copy_from_slice(&counts[..SWEEP_PARTS.len()]);
    let swept = Swept {
        parts,
        sweeps: counts[SWEEPS_AT],
        early: counts[EARLY_AT],
    };
    let micros: u64 = parts.iter().sum();
    crate::output::overlay::sweep_second(
        f64::from(u32::try_from(swept.sweeps).unwrap_or(u32::MAX)),
        ms_of(micros, swept.sweeps),
        ms_of(micros, frames),
        swept.top(),
    );
    swept
}

/// When the card's memory was last itemized, by the room's clock; 0
/// before the first time.
static ITEMIZED: AtomicU64 = AtomicU64::new(0);

/// Whether the card's memory is itemized at `now`, the last time at
/// `last`, 0 for none: the first time, and a second after the last.
pub const fn itemized_due(now: u64, last: u64) -> bool {
    last == 0 || now >= last.saturating_add(EVERY_MS)
}

/// Copies let go so far, and their bytes.
static GONE: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];

/// Whether the card has room for more copies of the title's textures, spec
/// 07 3.13's room check: such copies under the floor; else its use, with
/// what copies took since the last sweep and the room kept for buffer
/// copies and render targets not made yet, less what lies free in the
/// pool's card blocks, under the line, and 256 MiB under its budget; yes
/// until a sweep has read it.
pub fn has_room() -> bool {
    under_floor() || (CARD.has_room_crediting(kept(), super::pool::card_room()) && !near_budget())
}

/// Whether a card using `used` bytes of `budget` has room for more
/// copies: under the line, or with no budget known.
pub fn room_at(used: u64, budget: u64, percent: Option<i64>) -> bool {
    budget == 0 || used < line(budget, percent)
}

/// Whether the PC's memory the card reads has room for copies of the
/// title's textures, spec 07 3.13's PC room, as the reference's pass asks
/// it: figures read and its use with what copies took since under its
/// line, three quarters of its budget, and the PC's pool short of its
/// most blocks; no until a sweep has read them.
pub fn pc_has_room() -> bool {
    PC.line() > 0 && PC.has_room() && !super::pool::pc_capped()
}

/// Whether `used` bytes of a shared `budget` leave the PC's memory room
/// for copies: a budget known and under three quarters of it used.
pub fn pc_room_at(used: u64, budget: u64) -> bool {
    budget > 0 && used < pc_line(budget)
}

/// The line copies in the PC's memory the card reads are kept under for a
/// shared `budget`: three quarters of it.
pub const fn pc_line(budget: u64) -> u64 {
    budget / 4 * 3
}

/// The most bytes of copies one sweep sends back to the card.
const BACK_PER_SWEEP: u64 = 64 << 20;

/// How long, in milliseconds, a copy in the PC's memory stands idle
/// before it goes back to the card.
const BACK_IDLE_MS: u64 = 2_000;

/// The room a sweep may give copies going back to the card from the PC's
/// memory with the card at `used` of `budget`: what is left under its
/// line, at most 64 MiB; none at or over the line or with no budget.
pub fn back_room(used: u64, budget: u64, percent: Option<i64>) -> u64 {
    if budget == 0 {
        return 0;
    }
    line(budget, percent)
        .saturating_sub(used)
        .min(BACK_PER_SWEEP)
}

/// Milliseconds since the first time anything here asked.
pub fn now_ms() -> u64 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    let start = START.get_or_init(Instant::now);
    u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX)
}

/// Whether the sweep's turn has come: a second since the last.
pub fn sweep_due() -> bool {
    now_ms() >= LAST.load(Ordering::Relaxed).saturating_add(EVERY_MS)
}

/// The line copies are kept under on the card for its `budget` bytes, as
/// the sweep reads it: [`line()`] with `RAVANA_TEXTURE_ROOM_PERCENT`.
pub fn card_line(budget: u64) -> u64 {
    line(budget, ROOM_PERCENT.get())
}

/// The line copies are kept under for `budget` bytes: with
/// `RAVANA_TEXTURE_ROOM_PERCENT` that share of it, 50 to 97; otherwise the
/// budget less the larger of 768 MiB and a twentieth, never under nine
/// tenths of it.
pub fn line(budget: u64, percent: Option<i64>) -> u64 {
    if let Some(percent) = percent {
        let percent = u64::try_from(percent.clamp(50, 97)).unwrap_or(90);
        return budget / 100 * percent;
    }
    let kept = budget.saturating_sub(KEPT.max(budget / 20));
    kept.max(budget / 10 * 9)
}

/// The idle time in milliseconds and the bytes to let go at most of a
/// sweep with the card's use at `used` of `budget` and the idle times
/// `idle`, spec 07 3.14 step 5.2: with a step a hundredth of the budget
/// and the aim five steps under the line, no cap under the line less two
/// steps, down to the aim under the line and five steps and down to the
/// aim above, each with its idle time; no cap without a budget.
pub fn terms(used: u64, budget: u64, percent: Option<i64>, idle: Idle) -> (u64, Option<u64>) {
    if budget == 0 {
        return (idle.unknown, None);
    }
    let line = line(budget, percent);
    let step = budget / 100;
    let aim = line.saturating_sub(5 * step);
    if used < line.saturating_sub(2 * step) {
        (idle.under, None)
    } else if used < line + 5 * step {
        (idle.near, Some(used.saturating_sub(aim)))
    } else {
        (idle.over, Some(used.saturating_sub(aim)))
    }
}

/// Takes in the card's figures `memory` and the PC's `status`: the
/// accounts read anew, and the PC short of memory or not, said when that
/// changes, and the room kept by the copies' figures, from the live copies
/// alone unless `RAVANA_SWEEP_LIVE_FIGURES=0`; whether it is short.
fn read_figures(
    memory: Option<crate::video::VideoMemory>,
    status: Option<ravana_sys::memory::MemoryStatus>,
) -> bool {
    let was = short();
    let now_short = status.map_or(was, |status| {
        short_after(was, status.available_physical, status.commit_available)
    });
    if now_short != was {
        let (physical, commit) = status.map_or((0, 0), |status| {
            (status.available_physical, status.commit_available)
        });
        if now_short {
            tracing::warn!(target: "d3d12", physical_mib = physical >> 20, commit_mib = commit >> 20, "the PC is short of memory: pools and idle copies are trimmed");
        } else {
            tracing::info!(target: "d3d12", physical_mib = physical >> 20, commit_mib = commit >> 20, "the PC has memory for copies again");
        }
    }
    let (card, pc) = memory.map_or(((0, 0), (0, 0)), |memory| {
        let line = if memory.budget == 0 {
            0
        } else {
            card_line(memory.budget)
        };
        (
            (memory.used, line),
            (memory.shared_used, pc_line(memory.shared_budget)),
        )
    });
    read(card, pc, now_short);
    if let Some(memory) = memory.filter(|memory| memory.budget != 0) {
        let textures = if LIVE_FIGURES.on() {
            copies::live_totals()
        } else {
            copies::totals()
        };
        let (_, registry) = super::events::hosted::alive();
        TEXTURE_BYTES.store(
            textures.filled + textures.written + registry,
            Ordering::Relaxed,
        );
        keep(
            memory.budget,
            textures.filled + registry,
            crate::memory::card::room_kept(Some(memory.budget)),
            targets_room(textures.written, now_ms()),
        );
    }
    now_short
}

/// When where memory goes was last told, in milliseconds.
static TOLD: AtomicU64 = AtomicU64::new(0);

/// The time between tellings of where memory goes, in milliseconds.
const TELL_EVERY_MS: u64 = 5_000;

/// Tells, at time `now` and at most every five seconds, where the
/// process's memory goes: its working set, its private bytes and its peak,
/// the PC memory in use, the private bytes less the card's memory in use,
/// and the card's charge in them (`crate::video::pc_in_use`);
/// the accounts and whether the PC is short; and the copies: textures on
/// the card and in the PC's memory, those waiting for room, buffer copies,
/// windows, card sides, exact copies and the exact copies' pool; with the
/// texture pool's blocks on the card and their bytes no texture holds, the
/// card-level textures cut from them, and the copies on the card made
/// apart from them, so its parts sum to the card's use; with
/// `RAVANA_CARD_LEDGER=1` then the card's memory by each site.
fn tell(now: u64, short: bool) {
    let last = TOLD.load(Ordering::Relaxed);
    if now < last + TELL_EVERY_MS
        || TOLD
            .compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed)
            .is_err()
    {
        return;
    }
    let process = ravana_sys::memory::process();
    let charge = crate::video::card_charge();
    let pc_in_use = crate::video::pc_in_use(process.private, charge);
    let [card, pc] = accounts();
    let textures = copies::totals();
    let registry = super::events::hosted::alive();
    let buffers = crate::memory::table::totals();
    let exact = crate::memory::exact::totals();
    let pooled = crate::memory::exact::pooled();
    let (sides, window_sides, _, _) = crate::memory::card::totals();
    let blocks = super::pool::card_blocks();
    let blocks_bytes: u64 = blocks.iter().map(|pool| pool.0).sum();
    let blocks_free: u64 = blocks.iter().map(|pool| pool.2 + pool.3).sum();
    let mib = |bytes: u64| bytes >> 20;
    tracing::info!(target: "d3d12", working_set_mib = mib(process.working_set), private_mib = mib(process.private), pc_in_use_mib = mib(pc_in_use), card_charge_mib = mib(charge), peak_set_mib = mib(process.peak_working_set), card_mib = mib(card.0), card_line_mib = mib(card.1), kept_for_buffers_mib = mib(ROOM_KEPT[0].load(Ordering::Relaxed)), kept_for_targets_mib = mib(ROOM_KEPT[1].load(Ordering::Relaxed)), filled_mib = mib(textures.filled), written_mib = mib(textures.written), pc_mib = mib(pc.0), pc_line_mib = mib(pc.1), short, card_textures = textures.card.0, card_textures_mib = mib(textures.card.1), pc_textures = textures.pc.0, pc_textures_mib = mib(textures.pc.1), over_line_textures = textures.over_line, registry_textures = registry.0, registry_textures_mib = mib(registry.1), buffer_copies = buffers[0].0, buffer_copies_mib = mib(buffers[0].1), windows = buffers[1].0, windows_mib = mib(buffers[1].1), card_sides_mib = mib(sides + window_sides), exact_copies = exact.0, exact_mib = mib(exact.1), exact_pool_mib = mib(pooled.2), blocks_mib = mib(blocks_bytes), blocks_free_mib = mib(blocks_free), card_levels_mib = mib(textures.card_levels.1), apart_textures_mib = mib(textures.apart.1), "where memory goes");
    crate::memory::ledger::tell(card);
}

/// Tells once a sweep what fills the card's memory of `host` and whether it
/// spills, `crate::memory::spill`, and gives the extended panel where
/// memory goes: the copies' accounts, the blocks textures are cut from and
/// the room in them, what was made apart, Ravana's buffers on the card, the
/// spill and Ravana's own memory in the PC's.
fn tell_spill(host: &Host) {
    let look = crate::memory::spill::look(host);
    crate::memory::spill::tell(&look, target());
    let [card, pc] = accounts();
    let mib = |bytes: u64| bytes >> 20;
    crate::output::overlay::memory_told(&[
        mib(card.0),
        mib(card.1),
        mib(pc.0),
        mib(pc.1),
        mib(look.blocks.bytes),
        mib(look.blocks.free + look.blocks.resting),
        mib(look.parts.apart),
        mib(look.parts.buffers),
        mib(look.spilled_bytes().unwrap_or(0)),
        mib(look.parts.pc_own),
        mib(look.blocks.resting),
    ]);
}

/// Sweeps the copies as a submission starts, at most once a second, or
/// half a second after the last once Windows tells that the card's budget
/// changed, each part's time counted for the preparing line: the
/// figures read into the accounts; the card's giving the idle time and
/// the cap by [`IDLE`], copies are let go as [`sweep_with`] says,
/// idle fifteen seconds at most while the PC is short of memory; with
/// room on the card, copies
/// made coarse without room grow, 256 a sweep at most; copies made coarse
/// while their finer levels' memory was not there grow once it is, 64
/// looked at a sweep at most; with room under the
/// line, idle copies in the PC's memory go too, to be made on the card at
/// their next use, spec 07 3.14 step 7; and windows on title memory idle as long as
/// the PC's free memory allows go, spec 01 3.18, and the exact copies'
/// pool is trimmed, step 1, drained while the PC is short; while the
/// card is over its line, windows in its mapped memory
/// idle two seconds go back; while it stands past the kept textures'
/// target, the emptiest blocks textures are cut from leave the card, the
/// textures in them moved to the blocks that stay, and those blocks keep
/// no empty one, the kept heaps of the card's memory one each
/// (`RAVANA_CARD_SPARE`); the kept heaps buffers are cut from take back
/// the pieces the card is done with and let go of empty heaps past one;
/// while the caches on the card give way, what they let go since the last
/// sweep is told (`crate::memory::way`). A
/// line told when any went, what
/// fills the card's memory and whether it spills at most once a second,
/// and where memory goes every five seconds, told on the meter's thread
/// unless `RAVANA_METER_ASIDE=0`. Windows telling that the card's budget
/// changed brings the sweep forward to the next submission. It passes
/// while the room's turn is held, which a test setting the figures itself
/// holds.
pub fn sweep(host: &Host) {
    let Some((_turn, now)) = sweep_due_now(host) else {
        return;
    };
    let mut laps = Laps::begin();
    let memory = host.adapter().and_then(crate::video::video_memory);
    let status = ravana_sys::memory::status().ok();
    let short = read_figures(memory, status);
    if let Some(memory) = memory.filter(|memory| memory.budget != 0) {
        let line = card_line(memory.budget);
        super::detail::look(host, (memory.used, memory.budget, line), now);
    }
    let frame = crate::queue::presents();
    let times = IDLE;
    let (idle, cap) = memory.map_or((times.unknown, None), |memory| {
        terms(
            memory.used.saturating_add(kept()),
            memory.budget,
            ROOM_PERCENT.get(),
            times,
        )
    });
    let idle = if short { idle.min(times.short) } else { idle };
    laps.lap(SweepPart::Figures);
    let leaving = super::pool::sweep(memory.map(|memory| (memory.used, memory.budget)), short);
    leave(host, &leaving, (now, frame), memory);
    laps.lap(SweepPart::Blocks);
    let (count, bytes) = sweep_with(now, frame, idle, cap);
    if count > 0 {
        let total = GONE[0].fetch_add(count, Ordering::Relaxed) + count;
        GONE[1].fetch_add(bytes, Ordering::Relaxed);
        crate::failure::note(format!(
            "the sweep let go of {count} idle copies of the title's textures, {} MiB",
            bytes >> 20
        ));
        tracing::info!(target: "d3d12", count, mib = bytes >> 20, idle_ms = idle, total, used_mib = memory.map_or(0, |memory| memory.used >> 20), budget_mib = memory.map_or(0, |memory| memory.budget >> 20), "idle copies of the title's textures let go");
    }
    if has_room() {
        let grown = super::levels::grow_coarse(host, super::levels::MOST_GROWN);
        if grown > 0 {
            tracing::debug!(target: "d3d12", grown, "copies made coarse without room grow, the card having room");
        }
    }
    laps.lap(SweepPart::Copies);
    let let_go = super::events::placing::sweep();
    if let_go > 0 {
        tracing::debug!(target: "d3d12", let_go, "entries of the texture registry idle and shown by no slot let go");
    }
    laps.lap(SweepPart::Registry);
    let grown = super::levels::grow_floored(host, super::levels::MOST_LOOKED);
    if grown > 0 {
        tracing::debug!(target: "d3d12", grown, "copies made coarse while their finer levels' memory was not there grow, the memory there now");
    }
    let room = memory.map_or(0, |memory| {
        back_room(
            memory.used.saturating_add(kept()),
            memory.budget,
            ROOM_PERCENT.get(),
        )
    });
    if room > 0 {
        let before = now.saturating_sub(BACK_IDLE_MS);
        let (count, bytes) = copies::back_to_card(before, frame.saturating_sub(IDLE_FRAMES), room);
        if count > 0 {
            crate::failure::note(format!(
                "the sweep let go of {count} copies in the PC's memory to be made on the card, {} MiB",
                bytes >> 20
            ));
            tracing::info!(target: "d3d12", count, mib = bytes >> 20, "copies in the PC's memory let go to be made on the card again");
        }
    }
    laps.lap(SweepPart::Copies);
    let_windows_go(now, frame, status);
    laps.lap(SweepPart::Windows);
    trim_pools(host, short, now);
    laps.lap(SweepPart::Pools);
    let over = memory.is_some_and(|memory| super::pool::over(memory.used, memory.budget));
    PAST_TARGET.store(over, Ordering::Relaxed);
    crate::memory::heaps::sweep(host, (over, short));
    if let Some(memory) = memory.filter(|memory| memory.budget != 0) {
        crate::memory::way::tell(memory.used, memory.budget);
    }
    laps.lap(SweepPart::Heaps);
    if crate::output::meter::aside() {
        static SPEAKING: std::sync::Once = std::sync::Once::new();
        SPEAKING.call_once(|| crate::output::meter::add_speaker(speak_memory));
    } else {
        tell_lines(host, now, short);
    }
    laps.lap(SweepPart::Lines);
}

/// Tells what fills the card's memory of `host` and whether it spills at
/// most once a second, and where memory goes every five seconds, at `now`,
/// the PC short of memory when `short`.
fn tell_lines(host: &Host, now: u64, short: bool) {
    if itemized_due(now, ITEMIZED.load(Ordering::Relaxed)) {
        ITEMIZED.store(now.max(1), Ordering::Relaxed);
        tell_spill(host);
    }
    tell(now, short);
}

/// The sweep's lines each meter second, told on the meter's own thread
/// as [`tell_lines`] tells them, so the submitting thread waits for none:
/// what fills the card's memory and where memory goes, once the host is
/// made.
fn speak_memory(_frames: u64, _long: bool) {
    if let Some(host) = crate::host::made() {
        tell_lines(host, now_ms(), short());
    }
}

/// Lets go of the windows on title memory idle as long as the PC's free
/// memory, by `status`, allows at `now` and frame `frame`, spec 01 3.18,
/// told when any went, and gives back those idle in the card's mapped
/// memory while the card is over its line.
fn let_windows_go(now: u64, frame: u64, status: Option<ravana_sys::memory::MemoryStatus>) {
    let available = status.map_or(0, |status| status.available_physical);
    let idle = crate::memory::table::idle_ms(available);
    let (count, bytes) = crate::memory::table::sweep_windows(now, frame, idle);
    if count > 0 {
        let windows = WINDOWS_GONE.fetch_add(count, Ordering::Relaxed) + count;
        crate::failure::note(format!(
            "the sweep let go of {count} idle windows on title memory, {} KiB",
            bytes >> 10
        ));
        tracing::info!(target: "d3d12", count, kib = bytes >> 10, idle_ms = idle, windows, "idle windows on title memory let go");
    }
    give_back_mapped(now, frame);
}

/// The textures tokens show moved out of the card's blocks leaving, at
/// most a sweep, so the textures made for them and their copies spread
/// over the sweeps; four times as many while the card stands past its
/// budget.
const MOVE_MOST: usize = 512;

/// Whether the textures moved out of blocks leaving take at most
/// [`LEAVE_SLICE`] of the submission line a sweep, [`LEAVE_SLICE_PAST`]
/// past the card's budget, the rest left to the next sweep:
/// `RAVANA_LEAVE_SLICES`, on unless 0.
static LEAVE_SLICES: Flag = Flag::new("RAVANA_LEAVE_SLICES", Rule::OnUnlessZero);

/// The time a sweep goes on moving textures out of blocks leaving.
const LEAVE_SLICE: Duration = Duration::from_millis(2);

/// The same while the card stands past its budget.
const LEAVE_SLICE_PAST: Duration = Duration::from_millis(4);

/// The longest a sweep took moving textures out of blocks leaving since
/// the tokens' line last told it, in microseconds.
static LEAVE_LONGEST: AtomicU64 = AtomicU64::new(0);

/// The longest a sweep took moving textures out of blocks leaving since
/// the last ask, in microseconds, taken.
pub fn leave_longest() -> u64 {
    LEAVE_LONGEST.swap(0, Ordering::Relaxed)
}

/// Moves out of the card's blocks leaving, `spots`, on `host` at `now` and
/// frame `frame`: the textures tokens show there, [`MOVE_MOST`] at most,
/// four times as many while the card's `memory` stands past its budget,
/// into the free space of the blocks that stay, the kept ones there
/// dropped, and the idle copies of game-filled textures there taken out of
/// their textures, with `RAVANA_LEAVE_HELD` on those slots and views still
/// show too, the slots and views made again, to be made again where blocks
/// stay at their next use; told when any copy was taken out, the tokens'
/// own line telling what moved.
fn leave(
    host: &Host,
    spots: &[super::pool::Spot],
    (now, frame): (u64, u64),
    memory: Option<crate::video::VideoMemory>,
) {
    if spots.is_empty() {
        return;
    }
    let past_budget = memory.is_some_and(|memory| memory.budget > 0 && memory.used > memory.budget);
    let most = if past_budget {
        MOVE_MOST * 4
    } else {
        MOVE_MOST
    };
    let began = Instant::now();
    let slice = if past_budget {
        LEAVE_SLICE_PAST
    } else {
        LEAVE_SLICE
    };
    let sliced = LEAVE_SLICES.on();
    super::tokens::layer().leave_while(host, spots, most, || !sliced || began.elapsed() < slice);
    let took = u64::try_from(began.elapsed().as_micros()).unwrap_or(u64::MAX);
    LEAVE_LONGEST.fetch_max(took, Ordering::Relaxed);
    let (count, bytes) = copies::leave(host, spots, now, frame);
    if count > 0 {
        tracing::info!(target: "d3d12", count, mib = bytes >> 20, leaving = spots.len(), "idle copies of the title's textures taken out of blocks leaving the card");
    }
}

/// Trims the exact copies' pool on `host`, drained while the PC is `short`
/// of memory, as the kept snapshot buffers are on a PC of 16 GiB or less,
/// told when any went; at `now` the spare scratch no list took in ten
/// seconds,
/// `crate::draw::scratch::trim_spare`, told when any went, and then lets
/// go of the pooled lists no submission
/// took in ten seconds, `crate::list::host::trim_pool`, told when any went
/// with the lists made since the start, so lists made again after a trim
/// show, and whether the PC was short.
fn trim_pools(host: &Host, short: bool, now: u64) {
    crate::memory::exact::trim(host, short);
    let snapshots = crate::memory::back::drain_snapshots(short);
    if snapshots > 0 {
        tracing::info!(target: "d3d12", let_go_mib = snapshots >> 20, "kept snapshot buffers let go while the PC is short of memory");
    }
    let scratch = crate::draw::scratch::trim_spare(now);
    if scratch > 0 {
        let (spare, total) = crate::draw::scratch::spare_figures();
        tracing::info!(target: "d3d12", let_go_mib = scratch >> 20, spare_mib = spare >> 20, total_mib = total >> 20, "spare scratch no list took in ten seconds let go");
    }
    let trimmed = crate::list::host::trim_pool(short, now);
    if trimmed > 0 {
        let (pooled, total) = crate::list::host::pooled();
        let made = crate::list::host::lists_made();
        tracing::info!(target: "d3d12", trimmed, pooled, total, made, short, "pooled lists no submission took in ten seconds let go");
    }
}

/// Windows on title memory let go so far.
static WINDOWS_GONE: AtomicU64 = AtomicU64::new(0);

/// How long a window in the card's mapped memory stands idle before the
/// sweep gives it back while the card is over its line, in milliseconds.
const MAPPED_IDLE_MS: u64 = 2_000;

/// While the card is over its line, gives back the windows in its mapped
/// memory idle two seconds and four frames at time `now` and frame
/// `frame`, `memory::table::sweep_mapped`, told when any went.
fn give_back_mapped(now: u64, frame: u64) {
    if has_room() {
        return;
    }
    let (count, bytes) = crate::memory::table::sweep_mapped(now, frame, MAPPED_IDLE_MS);
    if count > 0 {
        crate::failure::note(format!(
            "the sweep gave back {count} idle windows in the card's mapped memory, {} MiB, the card over its line",
            bytes >> 20
        ));
        tracing::info!(target: "d3d12", count, mib = bytes >> 20, "idle windows in the card's mapped memory given back, the card over its line");
    }
}

/// Lets go of the copies of game-filled textures idle `idle` milliseconds
/// and four frames at time `now` and frame `frame`, oldest first until
/// `cap` bytes went when there is one: the copies let go and their bytes.
pub fn sweep_with(now: u64, frame: u64, idle: u64, cap: Option<u64>) -> (u64, u64) {
    let mut idle_copies = copies::idle(now.saturating_sub(idle), frame.saturating_sub(IDLE_FRAMES));
    idle_copies.sort_by_key(|(_, copy)| copy.used());
    let mut gone = (0, 0);
    for (resource, copy) in idle_copies {
        if cap.is_some_and(|cap| gone.1 >= cap) {
            break;
        }
        let bytes = copy.bytes();
        if unsafe { copies::let_go(resource, copy) } {
            gone.0 += 1;
            gone.1 += bytes;
        }
    }
    gone
}
