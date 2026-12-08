//! The first-start hold (spec 04 3.11.6): on a first start, when no list
//! of pipelines to build early exists, the title's first scene asks for
//! about 1,200 pipelines at once and its frames would drop most of their
//! draws, a black picture at a few frames a second for half a minute.
//! While at least 64 host pipelines wait to be made, and for at most 120 s
//! from the first frame held, frames are drawn and run but not presented,
//! so the screen keeps the last whole picture, the loading screen, and the
//! pipelines' workers are joined by more until frames show again. Later
//! starts build the pipelines while the title loads. `RAVANA_FIRST_HOLD=0`
//! turns it off.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use ravana_core::switches::{Flag, Rule};

/// Whether first starts hold their frames.
static FIRST_HOLD: Flag = Flag::new("RAVANA_FIRST_HOLD", Rule::OnUnlessZero);

/// What tells how many host pipelines wait to be made, given on a first
/// start only.
static WAITING: OnceLock<Waiting> = OnceLock::new();

/// What a hold calls as it starts holding frames, given with
/// [`WAITING`].
static RAISE: OnceLock<fn()> = OnceLock::new();

/// Presenters holding their frames now.
static HOLDING: AtomicUsize = AtomicUsize::new(0);

/// Host pipelines waiting to be made from which frames are held.
pub const AT_LEAST: usize = 64;

/// The longest a hold lasts, from the first frame held.
pub const LONGEST: Duration = Duration::from_secs(120);

/// What tells how many host pipelines wait to be made.
pub type Waiting = fn() -> usize;

/// Has the hold ask `waiting` at each present and call `raise` as it starts
/// holding: given by the pipelines on a first start, when no list of
/// pipelines to build early exists. Only the first given counts; whether
/// this one did.
pub fn hold_on_first_start(waiting: Waiting, raise: fn()) -> bool {
    let first = WAITING.set(waiting).is_ok();
    if first {
        let _ = RAISE.set(raise);
    }
    first
}

/// Whether a first start's frames are held now.
pub fn holding() -> bool {
    HOLDING.load(Ordering::Acquire) > 0
}

/// Host pipelines waiting to be made now, when this is a first start that
/// holds its frames.
pub fn waiting() -> Option<usize> {
    if !FIRST_HOLD.on() {
        return None;
    }
    WAITING.get().map(|count| count())
}

/// Where the hold stands.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Phase {
    /// No frame held yet.
    #[default]
    Before,
    /// Holding since `since`, `held` frames so far.
    Holding {
        /// The first frame held.
        since: Instant,
        /// Frames held.
        held: u64,
    },
    /// Frames show; the hold does not come back.
    Over,
}

/// The first-start hold of one presenter.
#[derive(Debug, Default)]
pub struct Hold {
    /// Where it stands.
    phase: Phase,
}

impl Hold {
    /// Whether the frame presented at `now` is kept from the display,
    /// `waiting` host pipelines waiting to be made on a first start that
    /// holds, saying when holding starts and when frames show again, and
    /// counting itself among those holding meanwhile.
    pub fn keeps(&mut self, waiting: Option<usize>, now: Instant) -> bool {
        let piled = waiting.filter(|&count| count >= AT_LEAST);
        match (self.phase, piled) {
            (Phase::Before, Some(count)) => {
                self.phase = Phase::Holding {
                    since: now,
                    held: 1,
                };
                HOLDING.fetch_add(1, Ordering::AcqRel);
                if let Some(raise) = RAISE.get() {
                    raise();
                }
                tracing::info!(target: "host", waiting = count, "a first start: frames are held while the pipelines it asks for are made");
                true
            }
            (Phase::Holding { since, held }, Some(_))
                if now.saturating_duration_since(since) < LONGEST =>
            {
                self.phase = Phase::Holding {
                    since,
                    held: held + 1,
                };
                true
            }
            (Phase::Holding { held, .. }, _) => {
                self.phase = Phase::Over;
                HOLDING.fetch_sub(1, Ordering::AcqRel);
                tracing::info!(target: "host", held, waiting = waiting.unwrap_or(0), "frames are shown again");
                false
            }
            _ => false,
        }
    }
}
