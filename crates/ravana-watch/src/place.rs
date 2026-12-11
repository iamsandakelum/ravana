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
//!   `RAVANA_THIN_ANYWHERE` (both on unless 0); else as the pools.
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
//! The plan also reads where the game's threads may go: on a processor
//! that mixes core kinds with ten or more fast logical processors left
//! beside the line's core, those; elsewhere none, as the game's threads
//! held to one die of two lost more than they gained.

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

/// The lowest priority a thread of Ravana's takes.
const LOWEST: i32 = -2;

/// The fewest fast logical processors, the line's core's left out, the
/// game's threads are placed on.
const TITLE_FAST: usize = 10;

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
/// those, on a processor that mixes core kinds with [`TITLE_FAST`] of them
/// or more; none otherwise.
fn title_sets_of(sets: &[CpuSet], fast: &[u32]) -> Vec<u32> {
    let mut classes: Vec<u8> = sets
        .iter()
        .filter(|set| set.group == 0)
        .map(|set| set.class)
        .collect();
    classes.sort_unstable();
    classes.dedup();
    if classes.len() > 1 && fast.len() >= TITLE_FAST {
        fast.to_vec()
    } else {
        Vec::new()
    }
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
    Plan {
        title: title_sets_of(&sets, &fast),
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
            if switches.thin_yields {
                (switches.helper - 1).clamp(LOWEST, NORMAL)
            } else {
                switches.helper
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
    }
}

/// Places the calling thread, which does `role`; one held to the core
/// kept for it, said.
pub(crate) fn place(role: Role) {
    let (kept, fast) = planned();
    let placement = chosen(role, switches(), kept, fast);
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
        Kept, Placement, Role, Switches, Unkept, chosen, kept_for_line, mask_of, title_sets_of,
        without,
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
    /// are left or every core is of one kind.
    #[test]
    fn the_games_threads_keep_to_ten_fast_processors_or_more() {
        let hx = raptor_lake_hx();
        let fast: Vec<u32> = (256..270).collect();
        assert_eq!(title_sets_of(&hx, &fast), fast);
        assert_eq!(title_sets_of(&hx, &fast[..9]), [] as [u32; 0]);
        let uniform: Vec<CpuSet> = hx.iter().map(|set| CpuSet { class: 0, ..*set }).collect();
        assert_eq!(title_sets_of(&uniform, &fast), [] as [u32; 0]);
    }

    /// A thread placed by its role takes the priority chosen and keeps to
    /// the sets chosen, none for the list threads.
    #[test]
    fn places_the_calling_thread() {
        std::thread::spawn(|| {
            super::place(Role::List);
            assert_eq!(ravana_sys::cpu::current_thread().priority, 0);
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
            let mut fast = ravana_sys::cpu::fast_sets().unwrap();
            fast.sort_unstable();
            let mut kept = ravana_sys::cpu::current_thread_sets().unwrap();
            kept.sort_unstable();
            assert_eq!(kept, fast);
        })
        .join()
        .unwrap();
    }
}
