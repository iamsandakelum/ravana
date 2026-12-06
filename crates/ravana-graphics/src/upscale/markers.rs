//! The latency markers DLSS Frame Generation and Reflex read, set while
//! frame generation runs where the game's frame loop does what they name,
//! `RAVANA_DLSS_FG_MARKERS` on unless 0. A frame is numbered by the game's
//! presents, as its constants, tags and present start are, and each of its
//! markers is set once, in their order:
//! - the game's present call of frame M ends M's render submission, any
//!   marker of M not set by then set first;
//! - the call's return, once Ravana's line has room for the present,
//!   starts the simulation of M + 1;
//! - the game's next origin event, which begins its next frame on the
//!   thread that submits it, or its next submission, whichever comes first,
//!   ends that simulation and starts its render submission;
//! - Ravana's present of M sets its present start and end, any marker of M
//!   still missing set before them.
//!
//! Each marker takes a token of its own for its frame, as Streamline's
//! tokens are slots of a short ring other threads take from too. With the
//! switch at 0 a present sets every marker of its frame up to its present
//! start, and its end the next frame's simulation start, as before. While
//! frame generation does not run, each of the game's calls costs a load.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use ravana_core::switches::{Flag, Rule};

use super::{abi, library};

/// Whether the game's frame loop sets the markers: `RAVANA_DLSS_FG_MARKERS`,
/// on unless 0.
static GAME_MARKERS: Flag = Flag::new("RAVANA_DLSS_FG_MARKERS", Rule::OnUnlessZero);

/// The markers set so far, by the newest frame of each.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Frames {
    /// The newest frame whose simulation started.
    started: u64,
    /// The newest whose render submission started.
    submitting: u64,
    /// The newest whose render submission ended.
    submitted: u64,
    /// Whether the simulation of `started` ends at the game's next origin
    /// event or submission.
    awaited: bool,
}

impl Frames {
    /// No marker set.
    const fn new() -> Self {
        Self {
            started: 0,
            submitting: 0,
            submitted: 0,
            awaited: false,
        }
    }

    /// Sets through `set` every marker of `frame` up to the end of its
    /// render submission not set yet, in their order: whether it set the
    /// end.
    fn up_to_submitted(&mut self, frame: u64, set: &mut impl FnMut(u32, u64)) -> bool {
        if frame >= self.started {
            self.awaited = false;
        }
        if self.started < frame {
            set(abi::SIMULATION_START, frame);
            self.started = frame;
        }
        if self.submitting < frame {
            set(abi::SIMULATION_END, frame);
            set(abi::RENDER_SUBMIT_START, frame);
            self.submitting = frame;
        }
        if self.submitted >= frame {
            return false;
        }
        set(abi::RENDER_SUBMIT_END, frame);
        self.submitted = frame;
        true
    }

    /// `frame` was presented: the next frame's simulation starts through
    /// `set`, its end `awaited` at the game's next origin event or
    /// submission, or else left to its present.
    fn presented(&mut self, frame: u64, awaited: bool, set: &mut impl FnMut(u32, u64)) {
        let next = frame.saturating_add(1);
        if self.started < next {
            set(abi::SIMULATION_START, next);
            self.started = next;
            self.awaited = awaited;
        }
    }

    /// The game began a frame or submitted lists: a simulation waiting to
    /// end ends through `set` and its render submission starts.
    fn submits(&mut self, set: &mut impl FnMut(u32, u64)) {
        if self.awaited && self.submitting < self.started {
            set(abi::SIMULATION_END, self.started);
            set(abi::RENDER_SUBMIT_START, self.started);
            self.submitting = self.started;
        }
        self.awaited = false;
    }
}

/// Whether the game's side sets markers: on from the first present that
/// finds frame generation running with the switch on.
static GAME_SIDE: AtomicBool = AtomicBool::new(false);

/// Whether a simulation ends at the game's next origin event or
/// submission: all those load while none does.
static AWAITED: AtomicBool = AtomicBool::new(false);

/// The markers set so far.
static FRAMES: Mutex<Frames> = Mutex::new(Frames::new());

/// Frames whose render submission's end the game's side set, frames whose
/// end a present set, and markers Streamline took no token for or refused,
/// since the last line.
static COUNTS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// Where [`COUNTS`] counts the frames the game's side ended.
const BY_GAME: usize = 0;

/// Where it counts those a present ended.
const BY_PRESENT: usize = 1;

/// Where it counts the markers not taken.
const REFUSED: usize = 2;

/// The markers set so far, locked.
fn frames() -> MutexGuard<'static, Frames> {
    FRAMES.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Sets `marker` for `frame` through Streamline, with a token for the
/// frame taken now: counted when Streamline gives no token or refuses the
/// marker; nothing once it is shut down.
fn set(marker: u32, frame: u64) {
    let (Some(library), Some(generation)) = (library::library(), library::generation()) else {
        return;
    };
    let index = u32::try_from(frame & u64::from(u32::MAX)).unwrap_or(0);
    let mut token: *mut abi::Token = std::ptr::null_mut();
    let given = unsafe { (library.new_token)(&raw mut token, &raw const index) };
    let accepted =
        given == 0 && !token.is_null() && unsafe { (generation.marker)(marker, token) } == 0;
    if !accepted {
        COUNTS[REFUSED].fetch_add(1, Ordering::Relaxed);
    }
}

/// The game calls its present of `frame`: the frame's render submission
/// ends, any marker of it not set yet set first.
pub(crate) fn game_presents(frame: u64) {
    if !GAME_SIDE.load(Ordering::Relaxed) {
        return;
    }
    let mut frames = frames();
    if frames.up_to_submitted(frame, &mut set) {
        COUNTS[BY_GAME].fetch_add(1, Ordering::Relaxed);
    }
    AWAITED.store(frames.awaited, Ordering::Relaxed);
}

/// The game's present call of `frame` returned: the next frame's
/// simulation starts, its end awaited.
pub(crate) fn game_presented(frame: u64) {
    if !GAME_SIDE.load(Ordering::Relaxed) {
        return;
    }
    let mut frames = frames();
    frames.presented(frame, true, &mut set);
    AWAITED.store(frames.awaited, Ordering::Relaxed);
}

/// The game begins a frame at its origin event, or submits lists: a
/// simulation awaited ends and its render submission starts.
pub(crate) fn game_submits() {
    if !AWAITED.load(Ordering::Relaxed) {
        return;
    }
    let mut frames = frames();
    frames.submits(&mut set);
    AWAITED.store(frames.awaited, Ordering::Relaxed);
}

/// Ravana's present of `frame` begins, frame generation running: the
/// game's side sets the markers of the frames after it while the switch is
/// on, and any marker of `frame` up to the end of its render submission
/// still missing is set now.
pub(crate) fn present_begins(frame: u64) {
    GAME_SIDE.store(GAME_MARKERS.on(), Ordering::Relaxed);
    let mut frames = frames();
    if frames.up_to_submitted(frame, &mut set) {
        COUNTS[BY_PRESENT].fetch_add(1, Ordering::Relaxed);
    }
    AWAITED.store(frames.awaited, Ordering::Relaxed);
}

/// Ravana's present of `frame` starts.
pub(crate) fn present_starts(frame: u64) {
    set(abi::PRESENT_START, frame);
}

/// Ravana's present of `frame` was made: its present ends, and with the
/// game's side off the next frame's simulation starts, as before.
pub(crate) fn present_ends(frame: u64) {
    set(abi::PRESENT_END, frame);
    if GAME_SIDE.load(Ordering::Relaxed) {
        return;
    }
    frames().presented(frame, false, &mut set);
}

/// Frames whose render submission's end the game's side set, frames whose
/// end a present set, and markers not taken, since the last time asked.
pub(crate) fn counts_since() -> [u64; 3] {
    COUNTS
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed))
}

#[cfg(test)]
mod tests;
