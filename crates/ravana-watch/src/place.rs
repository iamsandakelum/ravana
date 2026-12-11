//! Where Ravana's threads run and how eagerly, by the work each does. Each
//! asks once, at its start:
//! - the submission line's thread and a record round's, which a frame
//!   waits for: above normal and, from `RAVANA_FAST_CORES` 1 (2 by
//!   default), on the fast cores;
//! - the threads a frame waits for one by one (the relay, the lander, the
//!   late wait's helper, the sender, the askers): at the helpers' priority,
//!   `RAVANA_HELPER_PRIORITY` (above normal by default), and from stage 2
//!   on the fast cores;
//! - the pools sharing the line's, a landing's or a round's work: at the
//!   helpers' priority, on any processor with `RAVANA_POOLS_ANYWHERE` (on
//!   unless 0), else as those;
//! - the threads applying the game's list calls: at normal priority, below
//!   the helpers they would otherwise hold back, with `RAVANA_THIN_YIELDS`,
//!   and on any processor with `RAVANA_THIN_ANYWHERE` (both on unless 0);
//!   else as the pools.
//!
//! The fast cores are group 0's fastest on a processor that mixes core
//! kinds, those under the largest cache on one with a die of extra cache
//! (`ravana_sys::cpu::fast_sets`); with the cores of one kind the threads
//! that run anywhere leave them to the threads a frame waits for, and use
//! the efficiency cores when the fast ones are busy rather than a fast
//! core's second logical processor.

use std::sync::OnceLock;
use std::sync::atomic::Ordering;

use ravana_core::switches::{Flag, Rule};

use crate::settings;

/// `0` keeps the threads applying the game's list calls at the helpers'
/// priority.
static THIN_YIELDS: Flag = Flag::new("RAVANA_THIN_YIELDS", Rule::OnUnlessZero);

/// `0` keeps the threads applying the game's list calls to the fast cores
/// with the helpers.
static THIN_ANYWHERE: Flag = Flag::new("RAVANA_THIN_ANYWHERE", Rule::OnUnlessZero);

/// `0` keeps the pools to the fast cores with the helpers.
static POOLS_ANYWHERE: Flag = Flag::new("RAVANA_POOLS_ANYWHERE", Rule::OnUnlessZero);

/// The stage of `RAVANA_FAST_CORES` from which the line's and the rounds'
/// threads keep to the fast cores.
const FRAME_STAGE: i64 = 1;

/// The stage from which the helpers keep to the fast cores.
const HELPER_STAGE: i64 = 2;

/// Above normal priority, as `SetThreadPriority` takes it.
const ABOVE_NORMAL: i32 = 1;

/// Normal priority.
const NORMAL: i32 = 0;

/// Group 0's fastest cores, asked once; empty on a processor of one kind.
static FAST: OnceLock<Vec<u32>> = OnceLock::new();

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
    /// `RAVANA_POOLS_ANYWHERE`.
    pools_anywhere: bool,
}

/// Where a thread runs and how eagerly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Placement<'a> {
    /// Its priority, -2..2.
    level: i32,
    /// The CPU sets it keeps to; none asked for when empty.
    sets: &'a [u32],
}

/// The placement of a thread doing `role`, by `switches`, with `fast` the
/// fast cores' sets.
fn chosen<'a>(role: Role, switches: Switches, fast: &'a [u32]) -> Placement<'a> {
    let from = |stage: i64| -> &'a [u32] { if switches.stage >= stage { fast } else { &[] } };
    match role {
        Role::Line | Role::Round => Placement {
            level: ABOVE_NORMAL,
            sets: from(FRAME_STAGE),
        },
        Role::Chain => Placement {
            level: switches.helper,
            sets: from(HELPER_STAGE),
        },
        Role::Pool => Placement {
            level: switches.helper,
            sets: if switches.pools_anywhere {
                &[]
            } else {
                from(HELPER_STAGE)
            },
        },
        Role::List => Placement {
            level: if switches.thin_yields {
                NORMAL
            } else {
                switches.helper
            },
            sets: if switches.thin_anywhere {
                &[]
            } else {
                from(HELPER_STAGE)
            },
        },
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
        pools_anywhere: POOLS_ANYWHERE.on(),
    }
}

/// Places the calling thread, which does `role`.
pub(crate) fn place(role: Role) {
    let fast = FAST.get_or_init(|| ravana_sys::cpu::fast_sets().unwrap_or_default());
    let placement = chosen(role, switches(), fast);
    if let Err(error) = ravana_sys::cpu::set_current_thread_level(placement.level) {
        tracing::debug!(%error, ?role, level = placement.level, "a thread's priority stays as it was");
    }
    if placement.sets.is_empty() {
        return;
    }
    match ravana_sys::cpu::keep_current_thread_on(placement.sets) {
        Ok(()) => tracing::debug!(
            ?role,
            sets = placement.sets.len(),
            "a thread keeps to its cores"
        ),
        Err(error) => tracing::warn!(%error, ?role, "a thread could not keep to its cores"),
    }
}

#[cfg(test)]
mod tests {
    use super::{Placement, Role, Switches, chosen};

    /// The fast sets the tests place threads on.
    const FAST: [u32; 4] = [256, 257, 258, 259];

    /// The switches as before roles placed the pools and the list
    /// threads: every one of them 0, the stage and priority their defaults.
    const BEFORE: Switches = Switches {
        stage: 2,
        helper: 1,
        thin_yields: false,
        thin_anywhere: false,
        pools_anywhere: false,
    };

    /// The placement every role had before: the line and the rounds above
    /// normal on the fast cores from stage 1, every other thread at the
    /// helpers' priority on them from stage 2.
    fn before(role: Role, stage: i64, helper: i32) -> Placement<'static> {
        let (level, from) = match role {
            Role::Line | Role::Round => (1, 1),
            Role::Chain | Role::Pool | Role::List => (helper, 2),
        };
        Placement {
            level,
            sets: if stage >= from { &FAST } else { &[] },
        }
    }

    /// With the three switches 0 every role is placed as before, at every
    /// stage and helpers' priority.
    #[test]
    fn switches_off_place_as_before() {
        for role in [Role::Line, Role::Round, Role::Chain, Role::Pool, Role::List] {
            for stage in 0..=3 {
                for helper in -2..=2 {
                    let switches = Switches {
                        stage,
                        helper,
                        ..BEFORE
                    };
                    assert_eq!(
                        chosen(role, switches, &FAST),
                        before(role, stage, helper),
                        "{role:?} {stage} {helper}"
                    );
                }
            }
        }
    }

    /// By default the list threads run anywhere at normal priority and the
    /// pools anywhere at the helpers'; each switch alone moves only its
    /// own threads; the others keep their places.
    #[test]
    fn switches_move_their_own_threads() {
        let on = Switches {
            thin_yields: true,
            thin_anywhere: true,
            pools_anywhere: true,
            ..BEFORE
        };
        assert_eq!(
            chosen(Role::List, on, &FAST),
            Placement {
                level: 0,
                sets: &[]
            }
        );
        assert_eq!(
            chosen(Role::Pool, on, &FAST),
            Placement {
                level: 1,
                sets: &[]
            }
        );
        for role in [Role::Line, Role::Round, Role::Chain] {
            assert_eq!(chosen(role, on, &FAST), before(role, 2, 1), "{role:?}");
        }
        let yields = Switches {
            thin_yields: true,
            ..BEFORE
        };
        assert_eq!(
            chosen(Role::List, yields, &FAST),
            Placement {
                level: 0,
                sets: &FAST
            }
        );
        let anywhere = Switches {
            thin_anywhere: true,
            ..BEFORE
        };
        assert_eq!(
            chosen(Role::List, anywhere, &FAST),
            Placement {
                level: 1,
                sets: &[]
            }
        );
        assert_eq!(
            chosen(Role::Pool, anywhere, &FAST),
            before(Role::Pool, 2, 1)
        );
        assert_eq!(chosen(Role::List, on, &[]).sets, &[] as &[u32]);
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
