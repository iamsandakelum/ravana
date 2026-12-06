//! The game's render phases told apart, `RAVANA_PHASE_TIMES=1`: while the
//! game's invoke runs a pushed phase's record function, the runtime marks
//! its thread as recording that phase; each list call written down then
//! carries the phase to the thread that applies it, which marks itself as
//! applying it, so the calls, draws and dispatches of each phase are
//! counted where they are applied, and the card's stamps by phase
//! (`crate::output::card_times`). Each meter second a line tells the
//! phases that made the most calls, each with its calls, draws,
//! dispatches and card milliseconds a frame. Off, a call written down
//! carries no phase and costs one load of the switch.

use std::cell::Cell;
use std::sync::Once;
use std::sync::atomic::{AtomicU64, Ordering};

use ravana_core::switches::{Flag, Rule};

/// `RAVANA_PHASE_TIMES`, only with 1.
static PHASE_TIMES: Flag = Flag::new("RAVANA_PHASE_TIMES", Rule::OnlyIfOne);

/// The phase numbers told apart; the game's lie below it, and any above it
/// count with calls made outside every phase.
pub const PHASES: usize = 128;

/// No phase: calls made outside every phase's record function.
pub const NONE: u16 = u16::MAX;

/// The phases the line tells.
const TOLD: usize = 16;

thread_local! {
    /// The phase the game's code on this thread records, or [`NONE`].
    static RECORDING: Cell<u16> = const { Cell::new(NONE) };

    /// The phase of the call this thread applies, or [`NONE`].
    static APPLYING: Cell<u16> = const { Cell::new(NONE) };
}

/// Whether phases are told apart.
pub fn on() -> bool {
    PHASE_TIMES.on()
}

/// Marks this thread as recording phase `number` until [`leave`] is given
/// the phase it returns, the one marked before.
pub fn enter(number: u16) -> u16 {
    RECORDING.replace(number)
}

/// Marks this thread as recording `before` again, as [`enter`] gave it.
pub fn leave(before: u16) {
    RECORDING.set(before);
}

/// The phase this thread records, [`NONE`] outside every phase.
pub fn recording() -> u16 {
    RECORDING.get()
}

/// The phase a call written down now carries: the one this thread records
/// while phases are told apart, else [`NONE`].
pub fn written() -> u16 {
    if on() { recording() } else { NONE }
}

/// Marks this thread as applying a call of phase `number`, and counts the
/// call for it.
pub fn applying(number: u16) {
    APPLYING.set(number);
    TALLIES[slot(number)][CALLS].fetch_add(1, Ordering::Relaxed);
}

/// The phase of the call this thread applies, [`NONE`] for none.
pub fn applied() -> u16 {
    APPLYING.get()
}

/// Where a tally keeps its calls.
const CALLS: usize = 0;

/// Where it keeps its draws.
const DRAWS: usize = 1;

/// Where it keeps its dispatches.
const DISPATCHES: usize = 2;

/// Where it keeps the card's clock ticks.
const CARD: usize = 3;

/// Since the last line, for each phase and then for none: calls, draws,
/// dispatches and the card's clock ticks.
static TALLIES: [[AtomicU64; 4]; PHASES + 1] =
    [const { [const { AtomicU64::new(0) }; 4] }; PHASES + 1];

/// The tally of phase `number`, the last for none or one out of range.
fn slot(number: u16) -> usize {
    usize::from(number).min(PHASES)
}

/// Counts a draw, or a dispatch when `dispatch`, run for the phase this
/// thread applies.
pub fn ran(dispatch: bool) {
    if !on() {
        return;
    }
    let kind = if dispatch { DISPATCHES } else { DRAWS };
    TALLIES[slot(applied())][kind].fetch_add(1, Ordering::Relaxed);
    SPEAKING.call_once(|| crate::output::meter::add_speaker(speak));
}

/// Adds `ticks` of the card's clock to phase `number`.
pub fn card(number: u16, ticks: u64) {
    TALLIES[slot(number)][CARD].fetch_add(ticks, Ordering::Relaxed);
}

/// Whether the line was given to the meter.
static SPEAKING: Once = Once::new();

/// `count` a frame of `frames` frames.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's counts and ticks are far below 2^52"
)]
fn per_frame(count: u64, frames: u64) -> f64 {
    count as f64 / frames.max(1) as f64
}

/// The told phases of `taken`, the tallies as [`TALLIES`] holds them, a
/// frame of `frames` frames, the card's ticks at `ticks_in_a_ms`: those
/// with calls, most calls first, at most [`TOLD`], each
/// `number:calls/draws/dispatches/card ms`, `-` for none.
fn told(taken: &[[u64; 4]], frames: u64, ticks_in_a_ms: f64) -> String {
    let mut phases: Vec<(usize, [u64; 4])> = taken
        .iter()
        .copied()
        .enumerate()
        .filter(|(_, tally)| tally[CALLS] > 0)
        .collect();
    phases.sort_unstable_by_key(|(_, tally)| std::cmp::Reverse(tally[CALLS]));
    phases
        .into_iter()
        .take(TOLD)
        .map(|(number, tally)| {
            let name = if number == PHASES {
                String::from("-")
            } else {
                number.to_string()
            };
            format!(
                "{name}:{:.0}/{:.0}/{:.0}/{:.2}",
                per_frame(tally[CALLS], frames),
                per_frame(tally[DRAWS], frames),
                per_frame(tally[DISPATCHES], frames),
                per_frame(tally[CARD], frames) / ticks_in_a_ms
            )
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// The line each meter second of `frames` frames; nothing when no call
/// was counted.
fn speak(frames: u64, _long: bool) {
    let taken: Vec<[u64; 4]> = TALLIES
        .iter()
        .map(|tally| {
            tally
                .each_ref()
                .map(|count| count.swap(0, Ordering::Relaxed))
        })
        .collect();
    if taken.iter().all(|tally| tally[CALLS] == 0) {
        return;
    }
    tracing::info!(target: "host", phases = %told(&taken, frames, crate::output::card_times::ticks_in_a_ms()), "the game's render phases, calls/draws/dispatches/card ms a frame, most calls first (RAVANA_PHASE_TIMES)");
}

#[cfg(test)]
mod tests;
