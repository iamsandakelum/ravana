//! The game's mip streaming, watched. With `RAVANA_LEVEL_COUNTS=1` code put
//! at the start of its decisions and of its swap counts each call and runs
//! the function as it was, and a line each second tells the swaps that
//! load levels, drop them or keep them, the reversals within 120 frames of
//! a texture's last swap the other way, the job entries added or refused
//! for the job's pages or its ring, the eligibility answers, the cap
//! lowerings with their shortfall and what they saved, the records made
//! and expired, the handles let go, the bands raised and lowered, and the
//! pressure byte with the pool's use, budget and starved byte. Nothing it
//! watches changes. With `RAVANA_CARD_LEVELS=1` the functions of it that
//! name memory are taken over (`card`), and streamed levels are held on
//! the card under tokens. With `RAVANA_LEVEL_PACE` the eligibility check
//! is handed a job whose counts are scaled while frames run slow (`pace`),
//! so the game's per-frame limits on its mip jobs keep up with the frame
//! rate.

mod bands;
mod card;
mod game;
mod loaded;
mod pace;
mod reader;
mod residency;
mod swap;
mod views;

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};

use ravana_core::switches::{Flag, Rule};
use ravana_graphics::pacing::limits;
use ravana_sys::patch::{self, detour};
use ravana_title::hooks::JobCounts;

/// `RAVANA_LEVEL_COUNTS`: `1` watches the game's mip streaming.
static LEVEL_COUNTS: Flag = Flag::new("RAVANA_LEVEL_COUNTS", Rule::OnlyIfOne);

/// `RAVANA_LEVEL_PACE`: the game's per-frame limits on its mip jobs scaled
/// while frames run slow, on unless 0.
static LEVEL_PACE: Flag = Flag::new("RAVANA_LEVEL_PACE", Rule::OnUnlessZero);

/// The counts of a job the eligibility check compares, once the scale
/// stands in front of it.
static JOB: OnceLock<JobCounts> = OnceLock::new();

/// The frames within which a swap the other way counts as a reversal.
const REVERSAL_FRAMES: u64 = 120;

/// The functions as they were, in the order of `MipLevels::observed`.
static ORIGINALS: [AtomicUsize; 8] = [const { AtomicUsize::new(0) }; 8];

/// Where the game keeps the globals the line reads, as addresses: the
/// pressure byte, the pool's use and budget, and its starved byte.
static GLOBALS: OnceLock<[usize; 4]> = OnceLock::new();

/// Each slot's last swap that moved levels and its frame.
static LAST_SWAPS: Mutex<Option<HashMap<u16, (Direction, u64)>>> = Mutex::new(None);

/// Which way a swap goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Direction {
    /// More levels than the texture held.
    Load,
    /// Fewer.
    Drop,
    /// As many.
    Same,
}

/// What the line counts each second.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Count {
    /// Swaps that load levels.
    Loads,
    /// Swaps that drop levels.
    Drops,
    /// Swaps that keep as many.
    Same,
    /// Swaps the other way within [`REVERSAL_FRAMES`] of the slot's last.
    Reversals,
    /// Job entries added.
    Added,
    /// Job entries refused for the job's pages.
    PastPages,
    /// Job entries refused for the job's ring.
    RingFull,
    /// Eligibility asks answered yes.
    Eligible,
    /// Eligibility asks answered no.
    Refused,
    /// Cap lowerings.
    Lowerings,
    /// The lowerings' shortfall, in bytes.
    Shortfall,
    /// What the lowerings saved, in bytes.
    Saved,
    /// Record expiries.
    Expiries,
    /// Live handles let go.
    Released,
    /// Records made.
    Records,
    /// Bands set higher.
    Raised,
    /// Bands set lower.
    Lowered,
    /// Eligibility asks of a job scaled by the pace.
    Paced,
    /// Of those, asks the job itself would have been refused.
    PacedIn,
}

/// How many counts there are.
const COUNTS: usize = 19;

/// The counts of the second.
static SECOND: [AtomicU64; COUNTS] = [const { AtomicU64::new(0) }; COUNTS];

/// Adds `n` to `count` for this second.
fn add(count: Count, n: u64) {
    SECOND[count as usize].fetch_add(n, Ordering::Relaxed);
}

/// Which way a swap of a job entry whose first qword is `levels` goes: the
/// levels it held in bits 0 to 2 against those it wants in bits 61 to 63.
pub(crate) fn direction(levels: u64) -> Direction {
    let held = levels & 7;
    let wanted = levels >> 61;
    match wanted.cmp(&held) {
        std::cmp::Ordering::Greater => Direction::Load,
        std::cmp::Ordering::Less => Direction::Drop,
        std::cmp::Ordering::Equal => Direction::Same,
    }
}

/// Whether a swap going `now` in `frame` reverses the slot's `last` swap
/// that moved levels, within [`REVERSAL_FRAMES`].
pub(crate) fn reversed(last: Option<(Direction, u64)>, now: Direction, frame: u64) -> bool {
    match (last, now) {
        (Some((Direction::Load, at)), Direction::Drop)
        | (Some((Direction::Drop, at)), Direction::Load) => {
            frame.saturating_sub(at) <= REVERSAL_FRAMES
        }
        _ => false,
    }
}

/// What a job entry's add answered with `result`.
pub(crate) fn outcome(result: u64) -> Count {
    match result & 0xFF {
        0 => Count::Added,
        1 => Count::PastPages,
        _ => Count::RingFull,
    }
}

/// The word of `width` bytes of the game's at `at`, read through the
/// guarded copy; 0 where it cannot be read.
fn read(at: usize, width: usize) -> u64 {
    let mut bytes = [0_u8; 8];
    let Some(part) = bytes.get_mut(..width) else {
        return 0;
    };
    if at == 0 || !ravana_sys::safe::read(at, part) {
        return 0;
    }
    u64::from_le_bytes(bytes)
}

/// The function as it was in slot `index` of [`ORIGINALS`].
///
/// # Safety
///
/// The slot holds a function of type `F`, stored by its detour.
unsafe fn original<F: Copy>(index: usize) -> F {
    let at = ORIGINALS[index].load(Ordering::Acquire);
    unsafe { std::mem::transmute_copy::<usize, F>(&at) }
}

/// In the place of `add_entry(job, texinfo, target, prio)`.
unsafe extern "system" fn add_entry(job: u64, texinfo: u64, target: u64, prio: u64) -> u64 {
    let function = unsafe { original::<unsafe extern "system" fn(u64, u64, u64, u64) -> u64>(0) };
    let result = unsafe { function(job, texinfo, target, prio) };
    add(outcome(result), 1);
    result
}

/// Whether an eligibility answer, the low byte, refused.
fn refused(answer: u64) -> bool {
    answer.trailing_zeros() >= 8
}

/// Whether the streaming is watched: its globals are set as its counts go
/// in.
fn watching() -> bool {
    GLOBALS.get().is_some()
}

/// In the place of `eligible(class, slot, job, target, force)`: an ask not
/// forced, while frames run slow, is of a copy of the job with its counts
/// scaled (`pace`). Counted while the streaming is watched, with the asks
/// of a scaled job and those of them the job itself would have been
/// refused.
unsafe extern "system" fn eligible(
    class: u64,
    slot: u64,
    job: u64,
    target: u64,
    force: u64,
) -> u64 {
    let function =
        unsafe { original::<unsafe extern "system" fn(u64, u64, u64, u64, u64) -> u64>(1) };
    let check = |job: usize| unsafe {
        function(class, slot, u64::try_from(job).unwrap_or(0), target, force)
    };
    let at = usize::try_from(job).unwrap_or(0);
    let quarters = if force.trailing_zeros() >= 8 {
        limits::quarters()
    } else {
        None
    };
    let (answer, copied) = match JOB.get() {
        Some(&counts) => pace::ask(at, counts, quarters, check),
        None => (check(at), false),
    };
    if watching() {
        add(
            if refused(answer) {
                Count::Refused
            } else {
                Count::Eligible
            },
            1,
        );
        if copied {
            add(Count::Paced, 1);
            if !refused(answer) && refused(check(at)) {
                add(Count::PacedIn, 1);
            }
        }
    }
    answer
}

/// In the place of `lower_caps(&saved, shortfall, lo, hi)`.
unsafe extern "system" fn lower_caps(saved: u64, shortfall: u64, low: u64, high: u64) -> u64 {
    let function = unsafe { original::<unsafe extern "system" fn(u64, u64, u64, u64) -> u64>(2) };
    let at = usize::try_from(saved).unwrap_or(0);
    let before = read(at, 8);
    let result = unsafe { function(saved, shortfall, low, high) };
    add(Count::Lowerings, 1);
    add(Count::Shortfall, shortfall);
    add(Count::Saved, read(at, 8).wrapping_sub(before));
    result
}

/// In the place of `expire(map)`.
unsafe extern "system" fn expire(map: u64) -> u64 {
    let function = unsafe { original::<unsafe extern "system" fn(u64) -> u64>(3) };
    add(Count::Expiries, 1);
    unsafe { function(map) }
}

/// In the place of `handle_release(&handle)`: a live handle counted
/// before the call clears it.
unsafe extern "system" fn handle_release(handle: u64) -> u64 {
    let function = unsafe { original::<unsafe extern "system" fn(u64) -> u64>(4) };
    if read(usize::try_from(handle).unwrap_or(0), 4) & 0x1FFF_FFFF != 0 {
        add(Count::Released, 1);
    }
    unsafe { function(handle) }
}

/// In the place of `record_init`, seven arguments, the last three on the
/// stack and passed on there.
unsafe extern "system" fn record_init(
    first: u64,
    second: u64,
    third: u64,
    fourth: u64,
    fifth: u64,
    sixth: u64,
    seventh: u64,
) -> u64 {
    let function = unsafe {
        original::<unsafe extern "system" fn(u64, u64, u64, u64, u64, u64, u64) -> u64>(5)
    };
    add(Count::Records, 1);
    unsafe { function(first, second, third, fourth, fifth, sixth, seventh) }
}

/// In the place of `set_band(owner, band)`: the owner's band read before
/// the call.
unsafe extern "system" fn set_band(owner: u64, band: u64) -> u64 {
    let function = unsafe { original::<unsafe extern "system" fn(u64, u64) -> u64>(6) };
    let old = (read(usize::try_from(owner).unwrap_or(0) + 13, 1) >> 4) & 7;
    let new = band & 0xFF;
    if new > old {
        add(Count::Raised, 1);
    } else if new < old {
        add(Count::Lowered, 1);
    }
    unsafe { function(owner, band) }
}

/// In the place of `swap_in(texinfo, entry)`: the swap counted, then run
/// as it was.
unsafe extern "system" fn swap_in(texinfo: u64, entry: u64) -> u64 {
    let function = unsafe { original::<unsafe extern "system" fn(u64, u64) -> u64>(7) };
    count_swap(texinfo, entry);
    unsafe { function(texinfo, entry) }
}

/// Counts the swap of the job entry at `entry` for the texinfo at
/// `texinfo` when the streaming is watched: its way, and a reversal of the
/// slot's last swap within [`REVERSAL_FRAMES`].
pub(crate) fn count_swap(texinfo: u64, entry: u64) {
    if !LEVEL_COUNTS.on() {
        return;
    }
    let way = direction(read(usize::try_from(entry).unwrap_or(0), 8));
    add(
        match way {
            Direction::Load => Count::Loads,
            Direction::Drop => Count::Drops,
            Direction::Same => Count::Same,
        },
        1,
    );
    if way != Direction::Same {
        let slot = u16::try_from(read(usize::try_from(texinfo).unwrap_or(0) + 6, 2)).unwrap_or(0);
        let frame = ravana_graphics::frames_begun();
        let mut swaps = LAST_SWAPS.lock().unwrap_or_else(PoisonError::into_inner);
        let last = swaps
            .get_or_insert_with(HashMap::new)
            .insert(slot, (way, frame));
        if reversed(last, way, frame) {
            add(Count::Reversals, 1);
        }
    }
}

/// Whether the pages loaded textures were placed in are given up at each
/// placement's end.
pub(crate) fn loaded_pages_given_up() -> bool {
    loaded::pages_given_up()
}

/// Whether the pages given up are those in the maps' card chunks too.
pub(crate) fn loaded_card_pages_given_up() -> bool {
    loaded::card_pages_given_up()
}

/// Whether the calling thread is making the one readback's own item,
/// whose sizing reads the texture's token as the reader means it to.
pub(crate) fn reading_back() -> bool {
    reader::reading()
}

/// Premises of the card levels said, by what was said.
static SAID: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());

/// Premises of the card levels broken since the start.
static PREMISES: AtomicU64 = AtomicU64::new(0);

/// A premise of the card levels broke, `what`: counted, and said once.
fn premise(what: &'static str) {
    PREMISES.fetch_add(1, Ordering::Relaxed);
    let mut said = SAID.lock().unwrap_or_else(PoisonError::into_inner);
    if !said.contains(&what) {
        said.push(what);
        tracing::warn!(target: "d3d12", what, "a premise of the card levels broke (said once; counted)");
    }
}

/// Premises of the card levels broken since the start.
fn premises() -> u64 {
    PREMISES.load(Ordering::Relaxed)
}

/// The game reached one of its own breakpoints in a function the card
/// levels took over, `what`: the run ends, as the game's would.
fn stop(what: &str) {
    ravana_graphics::failure::fail(&format!("the game's mip streaming stopped: {what}"));
}

/// The second's line.
fn speak(_frames: u64, _long: bool) {
    let counts: [u64; COUNTS] =
        std::array::from_fn(|index| SECOND[index].swap(0, Ordering::Relaxed));
    let Some(&[pressure, used, budget, starved]) = GLOBALS.get() else {
        return;
    };
    let count = |which: Count| counts[which as usize];
    tracing::info!(
        target: "d3d12",
        loads = count(Count::Loads),
        drops = count(Count::Drops),
        same = count(Count::Same),
        reversals = count(Count::Reversals),
        added = count(Count::Added),
        past_pages = count(Count::PastPages),
        ring_full = count(Count::RingFull),
        eligible = count(Count::Eligible),
        refused = count(Count::Refused),
        lowerings = count(Count::Lowerings),
        shortfall_mib = count(Count::Shortfall) >> 20,
        saved_mib = count(Count::Saved) >> 20,
        expiries = count(Count::Expiries),
        released = count(Count::Released),
        records = count(Count::Records),
        raised = count(Count::Raised),
        lowered = count(Count::Lowered),
        paced = count(Count::Paced),
        paced_in = count(Count::PacedIn),
        pace_quarters = limits::quarters().unwrap_or(limits::OWN),
        pressure = read(pressure, 1),
        used_mib = read(used, 8) >> 20,
        budget_mib = read(budget, 8) >> 20,
        starved = read(starved, 1),
        "the game's mip streaming in the last second"
    );
}

/// The hooks of a build whose mip streaming can be watched in the image at
/// `base`: known, and every function of the streaming as the known build
/// has it; none, said, otherwise.
fn watchable(
    base: usize,
    hooks: Option<&'static ravana_title::hooks::Hooks>,
) -> Option<&'static ravana_title::hooks::Hooks> {
    let Some(hooks) = hooks else {
        tracing::info!(target: "d3d12", "this build is unknown to Ravana; its mip streaming is not watched");
        return None;
    };
    if let Some(offset) = hooks.mip_levels.verify(base, patch::holds) {
        tracing::warn!(target: "d3d12", function = format_args!("{offset:#x}"), "a function of the game's mip streaming differs from the known build's; it is not watched");
        return None;
    }
    Some(hooks)
}

/// Whether the card levels and the loaded textures on the card are both
/// asked for: the arena takes the pager's place only beside them, as the
/// arena with the game's own levels and textures stopped the game on an
/// assertion of its own.
pub(crate) fn whole_set_asked() -> bool {
    card::asked() && loaded::asked()
}

/// With `RAVANA_LEVEL_COUNTS=1`, puts the counting code at the start of the
/// mip streaming's decisions and swap in the image at `base`, whose
/// executable hashes to `build`, each start checked first; left as it was,
/// and logged, when the build is unknown or a start differs. The starts
/// are checked before the card levels write over any of them, and with
/// the card levels in, the swap is counted by their own. With
/// `RAVANA_LEVEL_PACE` the eligibility check is taken over for the pace
/// when the counts did not take it, and the pace starts once it is.
pub(crate) fn install(base: usize, build: Option<&str>) {
    let known = build.and_then(ravana_title::hooks::hooks);
    if let Some(hooks) = known {
        bands::install(base, hooks);
    }
    let watched = if LEVEL_COUNTS.on() {
        watchable(base, known)
    } else {
        None
    };
    let carded = card::asked() && known.is_some_and(|hooks| card::install(base, hooks));
    if carded && let Some(hooks) = known {
        loaded::install(base, hooks);
    }
    if let Some(hooks) = watched {
        watch(base, hooks, carded);
    }
    if LEVEL_PACE.on()
        && let Some(hooks) = known
    {
        pace_limits(base, hooks);
    }
}

/// Starts the pace of the game's per-frame limits in the image at `base`
/// of `hooks`' build: the eligibility check taken over when the counts did
/// not take it, then the job's counts kept and the scale started; logged
/// when the check cannot be taken over.
fn pace_limits(base: usize, hooks: &ravana_title::hooks::Hooks) {
    let levels = hooks.mip_levels;
    let site = levels.eligible;
    if ORIGINALS[1].load(Ordering::Acquire) == 0 {
        let hook = eligible as *const () as usize;
        let at = base + site.offset;
        let placed = unsafe { detour::detour(at, site.start, site.moved, hook, &ORIGINALS[1]) };
        if let Err(error) = placed {
            tracing::warn!(target: "d3d12", %error, "the game's per-frame limits on its mip jobs keep their pace: their check could not be taken over");
            return;
        }
    }
    let _ = JOB.set(levels.job);
    limits::start();
    tracing::info!(target: "d3d12", "the game's per-frame limits on its mip jobs scale with slow frames (RAVANA_LEVEL_PACE)");
}

/// Puts the counting code at the start of the mip streaming's decisions
/// and swap in the image at `base` of `hooks`' build, the swap left to the
/// card levels when `carded`, and has the line told each second.
fn watch(base: usize, hooks: &ravana_title::hooks::Hooks, carded: bool) {
    let levels = hooks.mip_levels;
    let pager = hooks.stream_pager;
    let _ = GLOBALS.set([
        base + levels.pressure,
        base + pager.used,
        base + pager.budget,
        base + pager.starved,
    ]);
    let hooks = [
        add_entry as *const () as usize,
        eligible as *const () as usize,
        lower_caps as *const () as usize,
        expire as *const () as usize,
        handle_release as *const () as usize,
        record_init as *const () as usize,
        set_band as *const () as usize,
        swap_in as *const () as usize,
    ];
    let mut placed = 0;
    for (((name, site), hook), original) in levels.observed().into_iter().zip(hooks).zip(&ORIGINALS)
    {
        if carded && site == levels.swap_in {
            continue;
        }
        match unsafe { detour::detour(base + site.offset, site.start, site.moved, hook, original) }
        {
            Ok(()) => placed += 1,
            Err(error) => {
                tracing::warn!(target: "d3d12", %error, name, "a decision of the game's mip streaming could not be watched");
            }
        }
    }
    ravana_graphics::output::meter::add_speaker(speak);
    tracing::info!(target: "d3d12", placed, "the game's mip streaming is watched (RAVANA_LEVEL_COUNTS=1)");
}

#[cfg(test)]
mod tests;
