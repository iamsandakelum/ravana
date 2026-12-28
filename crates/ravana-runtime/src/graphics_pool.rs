//! A Series S game's main graphics heap at the Series X's size, with
//! `RAVANA_SERIES_S_POOL` (on unless 0): the known build's table of the
//! heap's sizes is written before any of the game's code runs, the Series
//! S's 1,277 MiB replaced by the Series X's 2,199 MiB, once the table is
//! checked to hold the build's own sizes. A session on the Series S with
//! ray tracing filled the 1,277 MiB in an hour and three quarters and the
//! heap's allocator stopped the game at its assertion. The heap costs the
//! PC's memory for what the game puts in it, nothing more.

use ravana_core::Console;
use ravana_core::switches::{Flag, Rule};
use ravana_sys::patch;
use ravana_title::graphics_pool::{SERIES_S_AT, SERIES_S_BYTES, SERIES_X_AT, SERIES_X_BYTES};

/// Whether a Series S game's main graphics heap takes the Series X's size:
/// `RAVANA_SERIES_S_POOL`, on unless 0.
static SERIES_S_POOL: Flag = Flag::new("RAVANA_SERIES_S_POOL", Rule::OnUnlessZero);

/// Writes the Series X's size of the main graphics heap over the Series
/// S's in the image at `base`, whose executable hashes to `build`, when
/// `console` is a Series S, the switch is on and Ravana knows the build:
/// both sizes checked first, nothing written when either differs; said
/// either way. Called before the game runs.
pub(crate) fn apply(base: usize, build: Option<&str>, console: Console) {
    if console != Console::SeriesS || !SERIES_S_POOL.on() {
        return;
    }
    if build.and_then(ravana_title::hooks::hooks).is_none() {
        tracing::info!(target: "runtime", "this build is unknown to Ravana; the Series S keeps its own graphics heap (RAVANA_SERIES_S_POOL)");
        return;
    }
    let own = SERIES_S_BYTES.to_le_bytes();
    let larger = SERIES_X_BYTES.to_le_bytes();
    if !patch::holds(base + SERIES_X_AT, &larger) {
        tracing::warn!(target: "runtime", "the table of graphics heap sizes differs from the known build's; the Series S keeps its own (RAVANA_SERIES_S_POOL)");
        return;
    }
    match unsafe { patch::detour::rewrite(base + SERIES_S_AT, &own, &larger) } {
        Ok(()) => {
            tracing::info!(target: "runtime", series_s_mib = SERIES_S_BYTES >> 20, series_x_mib = SERIES_X_BYTES >> 20, "the Series S's main graphics heap takes the Series X's size (RAVANA_SERIES_S_POOL)");
        }
        Err(error) => {
            tracing::warn!(target: "runtime", %error, "the Series S's graphics heap size could not be written; it keeps its own (RAVANA_SERIES_S_POOL)");
        }
    }
}
