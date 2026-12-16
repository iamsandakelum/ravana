//! Where Ravana's threads run and how eagerly, by the work each does, and
//! the one plan the run makes for them before the title starts. Each
//! thread asks once, at its start:
//! - the submission line's thread: with a core kept for it
//!   (`RAVANA_LINE_CORE`, on unless 0), at highest priority on that core,
//!   both its logical processors, which every other thread of the process
//!   is kept off by the process's default sets; held there by its affinity
//!   too, as Windows lets a thread's sets go while their processors are
//!   parked, and an idle kept core is; without, as a round's;
//! - a record round's thread: above normal and, from `RAVANA_FAST_CORES` 1
//!   (2 by default), on the fast cores;
//! - the threads a frame waits for one by one (the relay, the lander, the
//!   late wait's helper, the sender, the askers): at the helpers' priority,
//!   `RAVANA_HELPER_PRIORITY` (above normal by default), from stage 1 on the
//!   fast cores;
//! - the pools sharing the line's, a landing's or a round's work: at the
//!   helpers' priority, from stage 2 on the fast cores;
//! - the threads applying the game's list calls: one below the helpers'
//!   priority and normal at most with `RAVANA_THIN_YIELDS`, so a helper
//!   woken beside them runs first, and on any processor with
//!   `RAVANA_THIN_ANYWHERE` (both on unless 0); else as the pools. With
//!   `RAVANA_THIN_FAST_FIRST` (on unless 0) on a processor mixing core
//!   kinds, each running anywhere asks for a fast core of its own as the
//!   one it would run on when free and for its full speed, one below
//!   normal at most, so the game's threads come first on the fast cores
//!   and the list threads take what they leave free, an efficiency core
//!   only when none is;
//! - the threads doing streaming work, DirectStorage's workers: one below
//!   the list threads' priority, the lowest at least, and on the cores
//!   outside the fast ones where the processor has such cores, the
//!   efficiency cores of one that mixes core kinds, so a burst of reads,
//!   inflating and detiling takes no processor a frame's work wants.
//!
//! The fast cores are group 0's fastest on a processor that mixes core
//! kinds, those under the largest cache on one with a die of extra cache
//! (`ravana_sys::cpu::fast_sets`), less the core kept for the line. The
//! core kept is the last of six fast cores or more with two logical
//! processors each (`ravana_sys::cpu::kept_core`): with the line's thread
//! alone there, its second logical processor stays free, where on a busy
//! core the two share one core's units. None is kept where the process was
//! started held to some processors or with default sets of its own.
//!
//! The plan also reads where the game's threads may go: ten or more fast
//! logical processors left beside the line's core, those, on a processor
//! that mixes core kinds, and with `RAVANA_TITLE_CACHE_DIE` (on unless 0)
//! on one of one kind whose fast cores are one die's: the die of the
//! largest cache, or the first of alike dies (`ravana_sys::cpu::fast_sets`),
//! so the game's threads share one cache as on the console; elsewhere
//! none. Where it places
//! them, the logical processors left beside theirs and the line's core
//! are the room the threads applying the game's list calls are counted
//! by: the efficiency cores, sixteen on an i9-14900HX.

use std::sync::OnceLock;
use std::sync::atomic::Ordering;

use ravana_core::switches::{Flag, Rule};

use ravana_sys::cpu::CpuSet;

use crate::settings;

/// `0` keeps no core for the submission line's thread.
static LINE_CORE: Flag = Flag::new("RAVANA_LINE_CORE", Rule::OnUnlessZero);

/// `0` keeps the threads applying the game's list calls at the helpers'
/// priority.
static THIN_YIELDS: Flag = Flag::new("RAVANA_THIN_YIELDS", Rule::OnUnlessZero);

/// `0` keeps the threads applying the game's list calls to the fast cores
/// with the pools.
static THIN_ANYWHERE: Flag = Flag::new("RAVANA_THIN_ANYWHERE", Rule::OnUnlessZero);

/// `0` leaves Windows to choose where the threads applying the game's list
/// calls run anywhere; on, each asks for a fast core of its own as the one
/// it would run on when free, and for its full speed, one below normal at
/// most so the game's threads come first on the fast cores.
static THIN_FAST_FIRST: Flag = Flag::new("RAVANA_THIN_FAST_FIRST", Rule::OnUnlessZero);

/// `0` leaves the game's threads where Windows puts them on a processor
/// whose cores are all of one kind; on, where its fast cores are one die's,
/// the one of the largest cache or the first of alike ones, the game's
/// threads keep to them as on a processor that mixes core kinds.
static TITLE_CACHE_DIE: Flag = Flag::new("RAVANA_TITLE_CACHE_DIE", Rule::OnUnlessZero);

/// The stage of `RAVANA_FAST_CORES` from which the threads a frame waits
/// for keep to the fast cores.
const FRAME_STAGE: i64 = 1;

/// The stage from which the pools keep to the fast cores.
const POOL_STAGE: i64 = 2;

/// Highest priority, as `SetThreadPriority` takes it.
const HIGHEST: i32 = 2;

/// Above normal priority.
const ABOVE_NORMAL: i32 = 1;

/// Normal priority.
const NORMAL: i32 = 0;

/// Below normal priority.
const BELOW_NORMAL: i32 = -1;

/// The lowest priority a thread of Ravana's takes.
const LOWEST: i32 = -2;

/// The fewest fast logical processors, the line's core's left out, the
/// game's threads are placed on.
const TITLE_FAST: usize = 10;

/// The logical processors the driver's background threads keep to.
const PARKED: usize = 2;

/// The fewest logical processors in group 0 for the driver's background
/// threads to keep to [`PARKED`] of them rather than one.
const PARKED_FROM: usize = 4;

/// Group 0's fastest cores, asked once where no plan was made; empty on a
/// processor of one kind.
static FAST: OnceLock<Vec<u32>> = OnceLock::new();

/// The run's plan, once made.
static PLAN: OnceLock<Plan> = OnceLock::new();

/// Where the run's threads are placed, planned once before the title
/// starts.
#[derive(Debug, Default)]
struct Plan {
    /// The CPU sets of the core kept for the submission line; empty when
    /// none is.
    kept: Vec<u32>,
    /// The kept core's logical processors in group 0, as a mask.
    processors: u64,
    /// The fast cores' sets less the kept core's.
    fast: Vec<u32>,
    /// The sets the game's threads at normal priority or above keep to;
    /// empty where they are not placed.
    title: Vec<u32>,
    /// The logical processors left beside the game's fast cores and the
    /// line's core, for the threads applying the game's list calls; none
    /// where the game's threads are not placed.
    room: Option<usize>,
}

/// A core kept for one thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Kept<'a> {
    /// Its CPU sets; empty when no core is kept.
    sets: &'a [u32],
    /// Its logical processors in group 0, as a mask.
    processors: u64,
}

/// Why no core is kept for the submission line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Unkept {
    /// `RAVANA_LINE_CORE=0`.
    Off,
    /// The processor has fewer than six fast cores of two logical
    /// processors, or is of one kind with fewer than eight cores.
    Few,
    /// The process was started held to some processors.
    Held,
    /// The process had default sets of its own already.
    Set,
}

impl Unkept {
    /// What the run is told.
    fn told(self) -> &'static str {
        match self {
            Self::Off => "RAVANA_LINE_CORE=0",
            Self::Few => "the processor has too few cores of two logical processors to spare one",
            Self::Held => "the process was started held to some processors",
            Self::Set => "the process was started with processors of its own",
        }
    }
}

/// The CPU sets of the core kept for the line, with the switch `on`, the
/// processor's `sets` and fast sets `fast`, whether the process may run on
/// every processor (`whole`) and whether it has default sets already
/// (`set`); or why none is.
fn kept_for_line(
    on: bool,
    sets: &[CpuSet],
    fast: &[u32],
    whole: bool,
    set: bool,
) -> Result<Vec<u32>, Unkept> {
    if !on {
        return Err(Unkept::Off);
    }
    let kept = ravana_sys::cpu::kept_core(sets, fast).ok_or(Unkept::Few)?;
    if !whole {
        return Err(Unkept::Held);
    }
    if set {
        return Err(Unkept::Set);
    }
    Ok(kept)
}

/// The sets the game's threads at normal priority or above keep to, from
/// the processor's `sets` and `fast` the fast sets less the line's core's:
/// those, where there are [`TITLE_FAST`] of them or more, on a processor
/// that mixes core kinds or, with `die`, on one of one kind, whose fast
/// sets are then one die's; none otherwise.
fn title_sets_of(sets: &[CpuSet], fast: &[u32], die: bool) -> Vec<u32> {
    let mut classes: Vec<u8> = sets
        .iter()
        .filter(|set| set.group == 0)
        .map(|set| set.class)
        .collect();
    classes.sort_unstable();
    classes.dedup();
    if (classes.len() > 1 || die) && fast.len() >= TITLE_FAST {
        fast.to_vec()
    } else {
        Vec::new()
    }
}

/// The logical processors of the processor's `sets` left to the threads
/// applying the game's list calls: every one but those of the sets the
/// game's threads keep to, `title`, and of the line's core, `kept`; none
/// where the game's threads are not placed, or the process may not run on
/// every processor (`whole` false), as what is left is then not known.
fn list_room_of(sets: &[CpuSet], title: &[u32], kept: &[u32], whole: bool) -> Option<usize> {
    if title.is_empty() || !whole {
        return None;
    }
    Some(
        sets.iter()
            .filter(|set| !title.contains(&set.id) && !kept.contains(&set.id))
            .count(),
    )
}

/// The ids of `sets` that are not in `left`.
fn without(sets: &[u32], left: &[u32]) -> Vec<u32> {
    sets.iter()
        .copied()
        .filter(|id| !left.contains(id))
        .collect()
}

/// The logical processors of group 0 among `sets` whose ids are in `ids`,
/// as a mask.
fn mask_of(sets: &[CpuSet], ids: &[u32]) -> u64 {
    sets.iter()
        .filter(|set| set.group == 0 && ids.contains(&set.id))
        .fold(0, |mask, set| {
            mask | 1_u64.checked_shl(u32::from(set.logical)).unwrap_or(0)
        })
}

/// The processor's dies, each its last-level cache's MiB and logical
/// processors, as text: `96 MiB: 0, 1, ...; 32 MiB: 16, 17, ...`; empty
/// where Windows does not tell them.
fn dies_told(sets: &[CpuSet]) -> String {
    ravana_sys::cpu::cache_dies()
        .unwrap_or_default()
        .iter()
        .map(|(bytes, ids)| format!("{} MiB: {}", bytes >> 20, named(sets, ids)))
        .collect::<Vec<_>>()
        .join("; ")
}

/// The logical processors of `sets` whose ids are in `ids`, as text.
fn named(sets: &[CpuSet], ids: &[u32]) -> String {
    sets.iter()
        .filter(|set| ids.contains(&set.id))
        .map(|set| set.logical.to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

/// Makes the run's plan, once, before the title starts and before Ravana
/// starts the threads it places: the fast cores read and, with
/// `RAVANA_LINE_CORE`, a core kept for the submission line, every other
/// thread of the process kept off it by the process's default sets, those
/// started already among them. Said in one line.
pub(crate) fn plan() {
    PLAN.get_or_init(made);
}

/// The plan, made.
fn made() -> Plan {
    let sets = ravana_sys::cpu::cpu_set_list().unwrap_or_default();
    let fast = ravana_sys::cpu::fast_sets().unwrap_or_default();
    let whole = ravana_sys::process::affinity_is_whole();
    let set = !ravana_sys::process::default_sets()
        .unwrap_or_default()
        .is_empty();
    let kept = match kept_for_line(LINE_CORE.on(), &sets, &fast, whole, set) {
        Ok(kept) => keep(&sets, kept),
        Err(why) => {
            tracing::info!(why = why.told(), "no core is kept for the submission line");
            Vec::new()
        }
    };
    let fast = without(&fast, &kept);
    let title = title_sets_of(&sets, &fast, TITLE_CACHE_DIE.on());
    if !title.is_empty() {
        tracing::info!(
            processors = named(&sets, &title),
            dies = dies_told(&sets),
            "the game's threads keep to the fast cores (RAVANA_TITLE_CORES, RAVANA_TITLE_CACHE_DIE)"
        );
    }
    Plan {
        room: list_room_of(&sets, &title, &kept, whole),
        title,
        fast,
        processors: mask_of(&sets, &kept),
        kept,
    }
}

/// Keeps every thread of the process off the core of `kept`, a core of
/// `sets`, by the process's default sets: `kept`, or none where Windows
/// refuses.
fn keep(sets: &[CpuSet], kept: Vec<u32>) -> Vec<u32> {
    let all: Vec<u32> = sets.iter().map(|set| set.id).collect();
    match ravana_sys::process::set_default_sets(&without(&all, &kept)) {
        Ok(()) => {
            tracing::info!(
                processors = named(sets, &kept),
                "the submission line keeps a core to itself, every other thread of the process off it (RAVANA_LINE_CORE)"
            );
            kept
        }
        Err(error) => {
            tracing::warn!(%error, "no core is kept for the submission line: Windows refused the process's processors");
            Vec::new()
        }
    }
}

/// The sets the game's threads at normal priority or above keep to: the
/// plan's, none before it is made or where they are not placed.
pub(crate) fn title_sets() -> &'static [u32] {
    PLAN.get().map_or(&[], |plan| &plan.title)
}

/// The logical processors the plan leaves beside the game's fast cores and
/// the line's core: none before it is made or where it places none of the
/// game's threads.
pub(crate) fn list_room() -> Option<usize> {
    PLAN.get().and_then(|plan| plan.room)
}

/// The CPU sets the graphics driver's background threads keep to, from
/// the processor's `sets`, those the game's threads keep to, `title`, and
/// the line's core's, `kept`: the last two logical processors of group 0
/// outside both, or outside the line's core alone where the game's take
/// every other, passing over sets allocated to some processes alone; the
/// last one on a group of fewer than four. None where the process may not
/// run on every processor (`whole` false), as what it may run on is then
/// its own.
fn parked_of(sets: &[CpuSet], title: &[u32], kept: &[u32], whole: bool) -> Vec<CpuSet> {
    if !whole {
        return Vec::new();
    }
    let group: Vec<&CpuSet> = sets
        .iter()
        .filter(|set| set.group == 0 && set.flags & ravana_sys::cpu::ALLOCATED == 0)
        .collect();
    let left = |outside: &dyn Fn(&CpuSet) -> bool| -> Vec<CpuSet> {
        let mut left: Vec<CpuSet> = group
            .iter()
            .filter(|set| outside(set))
            .map(|set| **set)
            .collect();
        left.sort_unstable_by_key(|set| std::cmp::Reverse(set.logical));
        left
    };
    let mut parked = left(&|set| !title.contains(&set.id) && !kept.contains(&set.id));
    if parked.is_empty() {
        parked = left(&|set| !kept.contains(&set.id));
    }
    parked.truncate(if group.len() >= PARKED_FROM {
        PARKED
    } else {
        1
    });
    parked
}

/// The CPU sets the graphics driver's background threads keep to, as
/// [`parked_of`] reads the processor and the plan: with none made, as if no
/// core were kept and the game's threads were not placed.
pub(crate) fn parked() -> Vec<CpuSet> {
    let sets = ravana_sys::cpu::cpu_set_list().unwrap_or_default();
    let whole = ravana_sys::process::affinity_is_whole();
    match PLAN.get() {
        Some(plan) => parked_of(&sets, &plan.title, &plan.kept, whole),
        None => parked_of(&sets, &[], &[], whole),
    }
}

/// The core kept for the line and the fast sets less its own: the plan's,
/// or with none made no core kept and the fast sets asked once.
fn planned() -> (Kept<'static>, &'static [u32]) {
    match PLAN.get() {
        Some(plan) => (
            Kept {
                sets: &plan.kept,
                processors: plan.processors,
            },
            &plan.fast,
        ),
        None => (
            Kept::default(),
            FAST.get_or_init(|| ravana_sys::cpu::fast_sets().unwrap_or_default()),
        ),
    }
}

/// The work a thread of Ravana's does, which places it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Role {
    /// The submission line's thread.
    Line,
    /// A record round's thread.
    Round,
    /// A thread a frame waits for one by one.
    Chain,
    /// A thread of a pool sharing the line's, a landing's or a round's
    /// work.
    Pool,
    /// A thread applying the game's list calls.
    List,
}

/// The switches a placement is chosen by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Switches {
    /// `RAVANA_FAST_CORES`.
    stage: i64,
    /// `RAVANA_HELPER_PRIORITY`, -2..2.
    helper: i32,
    /// `RAVANA_THIN_YIELDS`.
    thin_yields: bool,
    /// `RAVANA_THIN_ANYWHERE`.
    thin_anywhere: bool,
    /// `RAVANA_THIN_FAST_FIRST`, on a processor that mixes core kinds.
    thin_fast_first: bool,
}

/// Where a thread runs and how eagerly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Placement<'a> {
    /// Its priority, -2..2.
    level: i32,
    /// The CPU sets it keeps to; none asked for when empty.
    sets: &'a [u32],
    /// The logical processors of group 0 it is held to; none when 0.
    hold: u64,
}

/// The placement of a thread doing `role`, by `switches`, with `kept` the
/// core kept for the line, its sets empty when none is, and `fast` the
/// fast cores' sets less its own.
fn chosen<'a>(role: Role, switches: Switches, kept: Kept<'a>, fast: &'a [u32]) -> Placement<'a> {
    let from = |stage: i64| -> &'a [u32] { if switches.stage >= stage { fast } else { &[] } };
    let (level, sets) = match role {
        Role::Line if !kept.sets.is_empty() => {
            return Placement {
                level: HIGHEST,
                sets: kept.sets,
                hold: kept.processors,
            };
        }
        Role::Line | Role::Round => (ABOVE_NORMAL, from(FRAME_STAGE)),
        Role::Chain => (switches.helper, from(FRAME_STAGE)),
        Role::Pool => (switches.helper, from(POOL_STAGE)),
        Role::List => (
            match (switches.thin_yields, fast_first(switches)) {
                (_, true) => (switches.helper - 1).clamp(LOWEST, BELOW_NORMAL),
                (true, false) => (switches.helper - 1).clamp(LOWEST, NORMAL),
                (false, false) => switches.helper,
            },
            if switches.thin_anywhere {
                &[]
            } else {
                from(POOL_STAGE)
            },
        ),
    };
    Placement {
        level,
        sets,
        hold: 0,
    }
}

/// The switches as set.
fn switches() -> Switches {
    let settings = settings::get();
    Switches {
        stage: settings.fast_cores.load(Ordering::Relaxed),
        helper: i32::try_from(settings.helper_priority.load(Ordering::Relaxed))
            .unwrap_or(ABOVE_NORMAL),
        thin_yields: THIN_YIELDS.on(),
        thin_anywhere: THIN_ANYWHERE.on(),
        thin_fast_first: THIN_FAST_FIRST.on() && hybrid(),
    }
}

/// Whether the processor mixes core kinds, asked once.
fn hybrid() -> bool {
    static HYBRID: OnceLock<bool> = OnceLock::new();
    *HYBRID.get_or_init(|| ravana_sys::cpu::core_layout().is_ok_and(|layout| layout.is_hybrid()))
}

/// Whether the threads applying list calls, by `switches`, run anywhere
/// asking first for a fast core each, `RAVANA_THIN_FAST_FIRST` with
/// `RAVANA_THIN_ANYWHERE`: then one below normal at most, so the game's
/// threads at normal priority or above, which keep to the fast cores, run
/// first there, and the list threads take what the fast cores leave free.
const fn fast_first(switches: Switches) -> bool {
    switches.thin_fast_first && switches.thin_anywhere
}

/// Of `processors`, every logical processor by group and number with
/// whether it sits on a fast core, those a thread applying list calls may
/// ask for as the one it would run on: the fast ones less the logical
/// processors of group 0 in `kept`, the core kept for the line, the first
/// of each core's two first, then the second, as the numbers of a core's
/// two are side by side; none where every core is fast.
fn fast_first_of(processors: &[((u16, u8), bool)], kept: u64) -> Vec<(u16, u8)> {
    if processors.iter().all(|&(_, fast)| fast) {
        return Vec::new();
    }
    let ours: Vec<(u16, u8)> = processors
        .iter()
        .filter(|&&((group, number), fast)| {
            fast && !(group == 0 && number < 64 && kept >> number & 1 != 0)
        })
        .map(|&(processor, _)| processor)
        .collect();
    let firsts = ours.iter().filter(|&&(_, number)| number % 2 == 0);
    let seconds = ours.iter().filter(|&&(_, number)| number % 2 != 0);
    firsts.chain(seconds).copied().collect()
}

/// Asks, for the calling thread applying list calls, which runs anywhere,
/// for the next fast core in turn as the one it would run on when free, as
/// [`fast_first_of`] orders them with `kept` the core kept for the line,
/// and for its full speed, which Windows would otherwise judge for itself
/// and give efficiency cores; nothing on a processor of one core kind.
fn ask_fast_first(kept: u64) {
    static FIRST: OnceLock<Vec<(u16, u8)>> = OnceLock::new();
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let fast = FIRST.get_or_init(|| {
        fast_first_of(
            &ravana_sys::cpu::fast_processors().unwrap_or_default(),
            kept,
        )
    });
    if fast.is_empty() {
        return;
    }
    let turn = NEXT.fetch_add(1, Ordering::Relaxed) % fast.len();
    let (group, number) = fast[turn];
    if let Err(error) = ravana_sys::cpu::set_current_thread_ideal(group, number) {
        tracing::debug!(%error, "a list thread keeps the processor Windows prefers for it");
    }
    if let Err(error) = ravana_sys::cpu::set_current_thread_eco(false) {
        tracing::debug!(%error, "a list thread keeps the speed Windows gives it");
    }
}

/// The sets outside the fast cores, asked once: the efficiency cores of a
/// processor that mixes core kinds; empty where every core is fast.
static OTHER: OnceLock<Vec<u32>> = OnceLock::new();

/// The placement of a thread doing streaming work, by `switches`, with
/// `other` the sets outside the fast cores: one below the list threads'
/// priority, the lowest at least, on `other`, anywhere when it is empty.
fn streaming(switches: Switches, other: &[u32]) -> Placement<'_> {
    let list = chosen(Role::List, switches, Kept::default(), &[]).level;
    Placement {
        level: (list - 1).clamp(LOWEST, BELOW_NORMAL),
        sets: other,
        hold: 0,
    }
}

/// Places the calling thread as one doing streaming work, [`streaming`];
/// one that cannot keep to its cores runs anywhere, said.
pub(crate) fn place_streaming() {
    let other = OTHER.get_or_init(|| ravana_sys::cpu::other_sets().unwrap_or_default());
    let placement = streaming(switches(), other);
    if let Err(error) = ravana_sys::cpu::set_current_thread_level(placement.level) {
        tracing::debug!(%error, level = placement.level, "a streaming thread's priority stays as it was");
    }
    if !placement.sets.is_empty()
        && let Err(error) = ravana_sys::cpu::keep_current_thread_on(placement.sets)
    {
        tracing::warn!(%error, "a streaming thread could not keep to the cores outside the fast ones");
    }
}

/// Places the calling thread, which does `role`; one held to the core
/// kept for it, said.
pub(crate) fn place(role: Role) {
    let (kept, fast) = planned();
    let switches = switches();
    let placement = chosen(role, switches, kept, fast);
    if role == Role::List && fast_first(switches) {
        ask_fast_first(kept.processors);
    }
    if let Err(error) = ravana_sys::cpu::set_current_thread_level(placement.level) {
        tracing::debug!(%error, ?role, level = placement.level, "a thread's priority stays as it was");
    }
    if !placement.sets.is_empty() {
        match ravana_sys::cpu::keep_current_thread_on(placement.sets) {
            Ok(()) => tracing::debug!(
                ?role,
                sets = placement.sets.len(),
                "a thread keeps to its cores"
            ),
            Err(error) => tracing::warn!(%error, ?role, "a thread could not keep to its cores"),
        }
    }
    if placement.hold != 0 {
        match ravana_sys::cpu::hold_current_thread_to(0, placement.hold) {
            Ok(_) => tracing::info!(
                ?role,
                "a thread runs at highest priority on the core kept for it"
            ),
            Err(error) => {
                tracing::warn!(%error, ?role, "a thread could not be held to the core kept for it");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use ravana_sys::cpu::CpuSet;

    use super::{
        Kept, Placement, Role, Switches, Unkept, chosen, fast_first_of, kept_for_line,
        list_room_of, mask_of, parked_of, streaming, title_sets_of, without,
    };

    /// The fast sets the tests place threads on.
    const FAST: [u32; 4] = [256, 257, 258, 259];

    /// Every role.
    const ROLES: [Role; 5] = [Role::Line, Role::Round, Role::Chain, Role::Pool, Role::List];

    /// The switches with both list switches 0, the stage and priority their
    /// defaults.
    const OFF: Switches = Switches {
        stage: 2,
        helper: 1,
        thin_yields: false,
        thin_anywhere: false,
        thin_fast_first: false,
    };

    /// The placement each role had before roles placed threads, with the
    /// stage given: the line and the rounds above normal on the fast cores
    /// from stage 1, every other thread at the helpers' priority on them
    /// from stage 2.
    fn before(role: Role, stage: i64, helper: i32) -> Placement<'static> {
        let (level, from) = match role {
            Role::Line | Role::Round => (1, 1),
            Role::Chain | Role::Pool | Role::List => (helper, 2),
        };
        Placement {
            level,
            sets: if stage >= from { &FAST } else { &[] },
            hold: 0,
        }
    }

    /// With both list switches 0 every role is placed as before at every
    /// helpers' priority and every stage but 1, where the threads a frame
    /// waits for one by one now keep to the fast cores beside the line's.
    #[test]
    fn switches_off_place_as_before() {
        for role in ROLES {
            for stage in 0..=3 {
                for helper in -2..=2 {
                    let switches = Switches {
                        stage,
                        helper,
                        ..OFF
                    };
                    let mut expected = before(role, stage, helper);
                    if role == Role::Chain && stage == 1 {
                        expected.sets = &FAST;
                    }
                    assert_eq!(
                        chosen(role, switches, Kept::default(), &FAST),
                        expected,
                        "{role:?} {stage} {helper}"
                    );
                }
            }
        }
    }

    /// By default the list threads run anywhere one below the helpers and
    /// normal at most; each list switch alone moves only its own part; the
    /// other roles keep their places.
    #[test]
    fn list_switches_move_the_list_threads_alone() {
        let on = Switches {
            thin_yields: true,
            thin_anywhere: true,
            ..OFF
        };
        assert_eq!(
            chosen(Role::List, on, Kept::default(), &FAST),
            Placement {
                level: 0,
                sets: &[],
                hold: 0
            }
        );
        for (helper, level) in [(2, 0), (1, 0), (0, -1), (-1, -2), (-2, -2)] {
            let switches = Switches { helper, ..on };
            assert_eq!(
                chosen(Role::List, switches, Kept::default(), &FAST).level,
                level
            );
        }
        for role in [Role::Line, Role::Round, Role::Chain, Role::Pool] {
            assert_eq!(
                chosen(role, on, Kept::default(), &FAST),
                before(role, 2, 1),
                "{role:?}"
            );
        }
        let yields = Switches {
            thin_yields: true,
            ..OFF
        };
        assert_eq!(
            chosen(Role::List, yields, Kept::default(), &FAST),
            Placement {
                level: 0,
                sets: &FAST,
                hold: 0
            }
        );
        let anywhere = Switches {
            thin_anywhere: true,
            ..OFF
        };
        assert_eq!(
            chosen(Role::List, anywhere, Kept::default(), &FAST),
            Placement {
                level: 1,
                sets: &[],
                hold: 0
            }
        );
    }

    /// Asking for fast cores first puts the list threads one below normal
    /// at most, anywhere, at every helpers' priority, and only where they
    /// run anywhere; the other roles keep their places.
    #[test]
    fn fast_first_list_threads_yield_to_normal() {
        let first = Switches {
            thin_yields: true,
            thin_anywhere: true,
            thin_fast_first: true,
            ..OFF
        };
        for (helper, level) in [(2, -1), (1, -1), (0, -1), (-1, -2), (-2, -2)] {
            let switches = Switches { helper, ..first };
            assert_eq!(
                chosen(Role::List, switches, Kept::default(), &FAST),
                Placement {
                    level,
                    sets: &[],
                    hold: 0
                }
            );
        }
        let kept_to_fast = Switches {
            thin_anywhere: false,
            ..first
        };
        assert_eq!(
            chosen(Role::List, kept_to_fast, Kept::default(), &FAST),
            Placement {
                level: 0,
                sets: &FAST,
                hold: 0
            }
        );
        for role in [Role::Line, Role::Round, Role::Chain, Role::Pool] {
            assert_eq!(
                chosen(role, first, Kept::default(), &FAST),
                before(role, 2, 1),
                "{role:?}"
            );
        }
    }

    /// The fast logical processors a list thread asks for are an
    /// i9-14900HX's performance cores less the line's core 7, each core's
    /// first logical processor first; none where every core is fast.
    #[test]
    fn fast_first_asks_each_core_once_before_its_second() {
        let processors: Vec<((u16, u8), bool)> = (0_u8..32)
            .map(|logical| ((0, logical), logical < 16))
            .collect();
        let order = fast_first_of(&processors, 0b1100_0000_0000_0000);
        let numbers: Vec<u8> = order.iter().map(|&(_, number)| number).collect();
        assert_eq!(numbers, [0, 2, 4, 6, 8, 10, 12, 1, 3, 5, 7, 9, 11, 13]);
        let alike: Vec<((u16, u8), bool)> = (0_u8..8).map(|logical| ((0, logical), true)).collect();
        assert_eq!(fast_first_of(&alike, 0), []);
    }

    /// An i9-14900HX's CPU sets: eight performance cores of two logical
    /// processors (0 to 15, class 1) and sixteen efficiency cores.
    fn raptor_lake_hx() -> Vec<CpuSet> {
        (0_u8..32)
            .map(|logical| CpuSet {
                id: 256 + u32::from(logical),
                group: 0,
                core: if logical < 16 { logical & !1 } else { logical },
                logical,
                cache: 0,
                class: u8::from(logical < 16),
                flags: 0,
            })
            .collect()
    }

    /// A processor of two eight-core dies of one kind, its logical
    /// processors 0 to 15 on the first die's cache and 16 to 31 on the
    /// second's, as a 7950X3D's.
    fn two_dies() -> Vec<CpuSet> {
        (0_u8..32)
            .map(|logical| CpuSet {
                id: 256 + u32::from(logical),
                group: 0,
                core: logical & !1,
                logical,
                cache: u8::from(logical >= 16),
                class: 0,
                flags: 0,
            })
            .collect()
    }

    /// On two dies of one kind whose fast sets are the first die's, the
    /// line keeps the die's last core and the game's threads the fourteen
    /// logical processors left on that die, with the cache die's rule on;
    /// with it off they are not placed, as before.
    #[test]
    fn the_games_threads_keep_to_the_cache_die() {
        let dies = two_dies();
        let fast: Vec<u32> = (256..272).collect();
        let kept = kept_for_line(true, &dies, &fast, true, false).unwrap();
        assert_eq!(kept, [270, 271]);
        let left = without(&fast, &kept);
        let title = title_sets_of(&dies, &left, true);
        assert_eq!(title, (256..270).collect::<Vec<u32>>());
        assert!(
            title.iter().all(|id| *id < 272),
            "the second die takes none"
        );
        assert_eq!(title_sets_of(&dies, &left, false), [] as [u32; 0]);
    }

    /// With a core kept, the line's thread runs on it alone at highest
    /// priority, held to its processors, and every other role keeps its
    /// place on the fast cores left; with none kept the line's is placed as
    /// before.
    #[test]
    fn the_line_runs_on_the_kept_core() {
        let kept = Kept {
            sets: &[258, 259],
            processors: 0b1100,
        };
        let rest = [256, 257];
        let switches = Switches {
            thin_yields: true,
            thin_anywhere: true,
            ..OFF
        };
        assert_eq!(
            chosen(Role::Line, switches, kept, &rest),
            Placement {
                level: 2,
                sets: &[258, 259],
                hold: 0b1100
            }
        );
        assert_eq!(
            chosen(Role::Round, switches, kept, &rest),
            Placement {
                level: 1,
                sets: &rest,
                hold: 0
            }
        );
        for role in [Role::Chain, Role::Pool] {
            assert_eq!(chosen(role, switches, kept, &rest).sets, &rest);
            assert_eq!(chosen(role, switches, kept, &rest).hold, 0);
        }
        assert_eq!(
            chosen(Role::List, switches, kept, &rest).sets,
            &[] as &[u32]
        );
        assert_eq!(
            chosen(Role::Line, switches, Kept::default(), &FAST),
            before(Role::Line, 2, 1)
        );
    }

    /// The line keeps the last performance core of an i9-14900HX unless the
    /// switch is 0, the process was started held to some processors or
    /// with processors of its own, and nothing on a processor too small;
    /// the process's other processors are never none.
    #[test]
    fn a_core_is_kept_for_the_line_where_it_may_be() {
        let hx = raptor_lake_hx();
        let fast: Vec<u32> = (256..272).collect();
        let kept = kept_for_line(true, &hx, &fast, true, false).unwrap();
        assert_eq!(kept, [270, 271]);
        assert_eq!(mask_of(&hx, &kept), 0xC000);
        let all: Vec<u32> = hx.iter().map(|set| set.id).collect();
        let rest = without(&all, &kept);
        assert_eq!(rest.len(), 30);
        assert!(rest.iter().all(|id| !kept.contains(id)));
        assert_eq!(without(&fast, &kept).len(), 14);
        assert_eq!(
            kept_for_line(false, &hx, &fast, true, false),
            Err(Unkept::Off)
        );
        assert_eq!(
            kept_for_line(true, &hx, &fast, false, false),
            Err(Unkept::Held)
        );
        assert_eq!(
            kept_for_line(true, &hx, &fast, true, true),
            Err(Unkept::Set)
        );
        assert_eq!(
            kept_for_line(true, &hx[..8], &fast[..8], true, false),
            Err(Unkept::Few)
        );
    }

    /// The game's threads keep to the fast sets left beside the line's core
    /// on an i9-14900HX, fourteen of them, but to none where fewer than ten
    /// are left; where every core is of one kind, only with the cache die's
    /// rule on, the fast sets being one die's.
    #[test]
    fn the_games_threads_keep_to_ten_fast_processors_or_more() {
        let hx = raptor_lake_hx();
        let fast: Vec<u32> = (256..270).collect();
        assert_eq!(title_sets_of(&hx, &fast, false), fast);
        assert_eq!(title_sets_of(&hx, &fast[..9], false), [] as [u32; 0]);
        let uniform: Vec<CpuSet> = hx.iter().map(|set| CpuSet { class: 0, ..*set }).collect();
        assert_eq!(title_sets_of(&uniform, &fast, false), [] as [u32; 0]);
        assert_eq!(title_sets_of(&uniform, &fast, true), fast);
        assert_eq!(title_sets_of(&uniform, &fast[..9], true), [] as [u32; 0]);
    }

    /// The driver's background threads keep to the last two efficiency
    /// cores of an i9-14900HX, 30 and 31; where the game's threads take
    /// every processor but the line's core, to the last two beside it; to
    /// the last one of a processor of two; to none where the process was
    /// started held to some processors; and never to a set allocated to
    /// some processes alone.
    #[test]
    fn driver_threads_keep_to_the_last_processors_left() {
        let logical =
            |parked: Vec<CpuSet>| -> Vec<u8> { parked.iter().map(|set| set.logical).collect() };
        let hx = raptor_lake_hx();
        let title: Vec<u32> = (256..270).collect();
        let kept = [270, 271];
        assert_eq!(logical(parked_of(&hx, &title, &kept, true)), [31, 30]);
        assert_eq!(logical(parked_of(&hx, &title, &[], true)), [31, 30]);
        assert_eq!(logical(parked_of(&hx, &[], &[], true)), [31, 30]);
        assert_eq!(parked_of(&hx, &title, &kept, false), Vec::<CpuSet>::new());
        let small = &hx[..16];
        assert_eq!(logical(parked_of(small, &title, &kept, true)), [13, 12]);
        assert_eq!(logical(parked_of(&hx[..2], &[], &[], true)), [1]);
        let mut allocated = hx.clone();
        for set in &mut allocated[30..] {
            set.flags = ravana_sys::cpu::ALLOCATED;
        }
        assert_eq!(
            logical(parked_of(&allocated, &title, &kept, true)),
            [29, 28]
        );
    }

    /// An i7-12700H's CPU sets: six performance cores of two logical
    /// processors (0 to 11, class 1) and eight efficiency cores.
    fn alder_lake_h() -> Vec<CpuSet> {
        (0_u8..20)
            .map(|logical| CpuSet {
                id: 256 + u32::from(logical),
                group: 0,
                core: if logical < 12 { logical & !1 } else { logical },
                logical,
                cache: 0,
                class: u8::from(logical < 12),
                flags: 0,
            })
            .collect()
    }

    /// The room of the processor `sets` with fast sets `fast` as the plan
    /// reads it, the line's core kept and the process free to run on every
    /// processor.
    fn room_of(sets: &[CpuSet], fast: &[u32]) -> Option<usize> {
        let kept = kept_for_line(true, sets, fast, true, false).unwrap_or_default();
        let title = title_sets_of(sets, &without(fast, &kept), false);
        list_room_of(sets, &title, &kept, true)
    }

    /// The list threads' room is every logical processor the game's fast
    /// ones and the line's core leave: an i9-14900HX's sixteen efficiency
    /// cores, twelve where it has twelve, an i7-12700H's eight; none on a
    /// processor of one core kind, where the game's threads are not placed,
    /// or where the process may not run on every processor.
    #[test]
    fn the_list_threads_room_is_what_the_games_threads_and_the_line_leave() {
        let hx = raptor_lake_hx();
        let fast: Vec<u32> = (256..272).collect();
        assert_eq!(room_of(&hx, &fast), Some(16));
        assert_eq!(room_of(&hx[..28], &fast), Some(12));
        assert_eq!(room_of(&alder_lake_h(), &fast[..12]), Some(8));
        let uniform: Vec<CpuSet> = hx.iter().map(|set| CpuSet { class: 0, ..*set }).collect();
        assert_eq!(room_of(&uniform, &fast), None);
        let kept = [270, 271];
        let title = title_sets_of(&hx, &without(&fast, &kept), false);
        assert_eq!(title.len(), 14);
        assert_eq!(list_room_of(&hx, &title, &kept, false), None);
        assert_eq!(list_room_of(&hx, &[], &kept, true), None);
    }

    /// A streaming thread runs one below the list threads, the lowest at
    /// least, on the cores outside the fast ones: by default the lowest, as
    /// the list threads run below normal; with the helpers lowered to
    /// below normal the list threads too are at the lowest, and it stays
    /// there.
    #[test]
    fn streaming_runs_below_the_list_threads() {
        let other = [264, 265];
        let on = Switches {
            thin_yields: true,
            thin_anywhere: true,
            thin_fast_first: true,
            ..OFF
        };
        assert_eq!(chosen(Role::List, on, Kept::default(), &FAST).level, -1);
        assert_eq!(
            streaming(on, &other),
            Placement {
                level: -2,
                sets: &other,
                hold: 0
            }
        );
        assert_eq!(streaming(OFF, &[]).level, -1);
        let lowered = Switches { helper: -1, ..on };
        assert_eq!(streaming(lowered, &other).level, -2);
    }

    /// A thread placed by its role takes the priority chosen and keeps to
    /// the sets chosen, none for the list threads, which run one below
    /// normal on a processor mixing core kinds, asking for fast cores first;
    /// under the compatibility layer, which leaves the processors to Linux,
    /// it keeps to none.
    #[test]
    fn places_the_calling_thread() {
        std::thread::spawn(|| {
            super::place(Role::List);
            let level = if super::switches().thin_fast_first {
                -1
            } else {
                0
            };
            assert_eq!(ravana_sys::cpu::current_thread().priority, level);
            assert_eq!(
                ravana_sys::cpu::current_thread_sets().unwrap(),
                [] as [u32; 0]
            );
        })
        .join()
        .unwrap();
        std::thread::spawn(|| {
            super::place(Role::Round);
            assert_eq!(ravana_sys::cpu::current_thread().priority, 1);
            let Ok(mut fast) = ravana_sys::cpu::fast_sets() else {
                assert_eq!(
                    ravana_sys::cpu::current_thread_sets().unwrap(),
                    [] as [u32; 0]
                );
                return;
            };
            fast.sort_unstable();
            let mut kept = ravana_sys::cpu::current_thread_sets().unwrap();
            kept.sort_unstable();
            assert_eq!(kept, fast);
        })
        .join()
        .unwrap();
    }
}
