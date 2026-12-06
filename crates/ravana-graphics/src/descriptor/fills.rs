//! The game's descriptor tables as its fills tell them, behind
//! `RAVANA_TABLE_FILLS=1`: a flush that needs a table fills it whole in
//! one call and binds it on the same thread in the same flush, and nothing
//! writes it after, so the runtime's code after each fill leaves a note on
//! its thread, the table's address and its layout, which the bind of that
//! very address takes. A bind with no note is a table bound again, or one
//! of the game's persistent tables, written through calls Ravana hears. A
//! line a frame counts the fills, the binds that took a note and those that
//! found none.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use ravana_core::switches::{Flag, Rule};

/// Whether the game's table fills are heard: `RAVANA_TABLE_FILLS`, only
/// with 1.
static TABLE_FILLS: Flag = Flag::new("RAVANA_TABLE_FILLS", Rule::OnlyIfOne);

thread_local! {
    /// The thread's last fill no bind has taken: the table's address and
    /// its layout's; (0, 0) for none.
    static NOTE: Cell<(u64, u64)> = const { Cell::new((0, 0)) };
}

/// What [`COUNTS`] counts, in order.
#[derive(Debug, Clone, Copy)]
enum Counted {
    /// Fills heard.
    Fills = 0,
    /// Binds that took their thread's note.
    Noted = 1,
    /// Binds that found none for their address.
    Unnoted = 2,
    /// Notes a later fill replaced before a bind took them.
    Replaced = 3,
}

/// How many kinds [`COUNTS`] counts.
const COUNTED: usize = 4;

/// What was counted since the meter last spoke.
static COUNTS: [AtomicU64; COUNTED] = [const { AtomicU64::new(0) }; COUNTED];

/// Whether the line was given to the meter.
static SPEAKING: AtomicBool = AtomicBool::new(false);

/// Counts one of `what`.
fn tally(what: Counted) {
    if !SPEAKING.swap(true, Ordering::Relaxed) {
        crate::output::meter::add_speaker(speak);
    }
    COUNTS[what as usize].fetch_add(1, Ordering::Relaxed);
}

/// Whether the game's table fills are heard: `RAVANA_TABLE_FILLS`.
pub fn wanted() -> bool {
    TABLE_FILLS.on()
}

/// The game filled the table at processor address `table` whole, as the
/// layout at `layout` lays it out: the thread's note, replacing one no
/// bind took. Called on the filling thread after the fill returned.
pub fn filled(table: u64, layout: u64) {
    tally(Counted::Fills);
    let (left, _) = NOTE.replace((table, layout));
    if left != 0 {
        tally(Counted::Replaced);
    }
}

/// The layout of the calling thread's last fill when it filled the table
/// at `table`, which the thread binds now, the note taken; none when the
/// thread's last fill was another table's or there was none, counted
/// either way.
pub fn noted(table: u64) -> Option<u64> {
    let (at, layout) = NOTE.get();
    if at == table && layout != 0 {
        NOTE.set((0, 0));
        tally(Counted::Noted);
        Some(layout)
    } else {
        tally(Counted::Unnoted);
        None
    }
}

/// Tells, a frame over the second's `frames`, the fills and binds counted,
/// when there were any.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's counts are far below 2^52"
)]
fn speak(frames: u64, _long: bool) {
    let counts: [u64; COUNTED] = std::array::from_fn(|at| COUNTS[at].swap(0, Ordering::Relaxed));
    if counts.iter().all(|&amount| amount == 0) {
        return;
    }
    let frames = frames.max(1) as f64;
    let per = |what: Counted| format!("{:.1}", counts[what as usize] as f64 / frames);
    tracing::info!(
        target: "host",
        fills = %per(Counted::Fills),
        binds_noted = %per(Counted::Noted),
        binds_unnoted = %per(Counted::Unnoted),
        replaced = %per(Counted::Replaced),
        "descriptor table fills per frame (RAVANA_TABLE_FILLS)"
    );
}

#[cfg(test)]
mod tests;
