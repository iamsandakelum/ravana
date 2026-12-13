//! The game's statement that a view slot goes back to its view heap's pool
//! of single views: code put in the function's place hands the slot to
//! Ravana's graphics (`ravana_graphics::descriptor::freed`), which gives it
//! back to the pool through the function as it was once no list in flight
//! can name it. Unless `RAVANA_FREED_SLOTS_WAIT=0` while the texture
//! registry does not serve slots.

use std::sync::atomic::{AtomicUsize, Ordering};

use ravana_graphics::descriptor::freed;

/// The function as it was.
static ORIGINAL: AtomicUsize = AtomicUsize::new(0);

/// The code put in the place of `desc_view_pool_free(slot)`: the slot's
/// record at `slot` handed to graphics, which gives it back later.
extern "system" fn view_pool_free(slot: u64) {
    if let Ok(handle) = usize::try_from(slot) {
        freed::freeing(handle);
    }
}

/// Gives the slot whose record is at `handle` back to the game's pool
/// through the function as it was.
fn push(handle: usize) {
    let at = ORIGINAL.load(Ordering::Acquire);
    if at == 0 {
        return;
    }
    let function = unsafe { std::mem::transmute::<usize, extern "system" fn(u64)>(at) };
    function(handle as u64);
}

/// Puts code in the place of the slot pool's free in the image at `base`,
/// whose executable hashes to `build`, when freed slots are held back
/// (`freed::wanted`) and Ravana knows the build: the start checked first,
/// not taken over when it differs, said. Called before the game runs.
pub(crate) fn install(base: usize, build: Option<&str>) {
    if !freed::wanted() {
        return;
    }
    let Some(hooks) = build.and_then(ravana_title::hooks::hooks) else {
        tracing::info!(target: "d3d12", "the view slot pool is unknown for this build; freed slots go back at once");
        return;
    };
    let table = hooks.slot_free;
    if let Some(offset) = table.verify(base, ravana_sys::patch::holds) {
        tracing::warn!(target: "d3d12", offset = format_args!("{offset:#x}"), "the view slot pool's free is not as this build has it; freed slots go back at once");
        return;
    }
    let function = table.view_pool_free;
    freed::set_push(push);
    let placed = unsafe {
        ravana_sys::patch::detour::detour(
            base + function.offset,
            function.start,
            function.moved,
            view_pool_free as *const () as usize,
            &ORIGINAL,
        )
    };
    match placed {
        Ok(()) => {
            tracing::info!(target: "d3d12", "freed view slots go back to the game's pool once no list can name them (RAVANA_FREED_SLOTS_WAIT)");
        }
        Err(error) => {
            tracing::warn!(target: "d3d12", %error, "the view slot pool's free could not be taken over; freed slots go back at once");
        }
    }
}
