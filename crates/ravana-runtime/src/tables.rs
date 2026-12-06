//! The game's fills of descriptor tables heard, behind
//! `RAVANA_TABLE_FILLS=1` (`ravana_graphics::descriptor::fills`): code put
//! in the place of the graphics and the compute fill runs the fill as it
//! was, then leaves the filling thread a note of the table and its layout
//! for the bind that follows on that thread. Each runs thousands of times a
//! frame on the game's threads: a call and a thread-local store, nothing
//! more.

use std::sync::atomic::{AtomicUsize, Ordering};

use ravana_sys::patch::{self, detour};

/// The fills as they were: graphics, then compute.
static ORIGINALS: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];

/// Calls the fill kept at `place` of [`ORIGINALS`] with its arguments, then
/// notes the table it filled.
fn fill(place: usize, state: usize, layout: usize, table: usize) -> u64 {
    let original = unsafe {
        std::mem::transmute::<usize, extern "system" fn(usize, usize, usize) -> u64>(
            ORIGINALS[place].load(Ordering::Acquire),
        )
    };
    let result = original(state, layout, table);
    ravana_graphics::descriptor::fills::filled(
        u64::try_from(table).unwrap_or(0),
        u64::try_from(layout).unwrap_or(0),
    );
    result
}

/// In the place of the graphics fill `fill(page_state, layout, table)`.
extern "system" fn graphics_filling(state: usize, layout: usize, table: usize) -> u64 {
    fill(0, state, layout, table)
}

/// In the place of the compute fill `fill(page_state, layout, table)`.
extern "system" fn compute_filling(state: usize, layout: usize, table: usize) -> u64 {
    fill(1, state, layout, table)
}

/// Takes over both fills in the image at `base`, whose executable hashes to
/// `build`, when they are to be heard, their starts checked first: neither
/// when the build is unknown or a start differs, said either way. Called
/// before the game runs.
pub(crate) fn install(base: usize, build: Option<&str>) {
    if !ravana_graphics::descriptor::fills::wanted() {
        return;
    }
    let Some(fills) = build
        .and_then(ravana_title::hooks::hooks)
        .map(|hooks| hooks.table_fills)
    else {
        tracing::info!(target: "d3d12", "this build is unknown to Ravana; its descriptor table fills are not heard");
        return;
    };
    if let Some(offset) = fills.verify(base, patch::holds) {
        tracing::warn!(target: "d3d12", function = format_args!("{offset:#x}"), "a descriptor table fill differs from the known build's; the fills are not heard");
        return;
    }
    ravana_graphics::descriptor::fills::layouts(fills.layout.count_at);
    let hooks = [
        (fills.graphics, graphics_filling as *const () as usize),
        (fills.compute, compute_filling as *const () as usize),
    ];
    for (place, (function, hook)) in hooks.into_iter().enumerate() {
        if let Err(error) = unsafe {
            detour::detour(
                base + function.offset,
                function.start,
                function.moved,
                hook,
                &ORIGINALS[place],
            )
        } {
            tracing::warn!(target: "d3d12", function = format_args!("{:#x}", function.offset), %error, "a descriptor table fill could not be taken over; its tables are not heard");
        }
    }
    tracing::info!(target: "d3d12", "the game's descriptor table fills are heard: each leaves a note for the bind on its thread (RAVANA_TABLE_FILLS)");
}
