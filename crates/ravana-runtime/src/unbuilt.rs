//! The game's own light without ray-tracing structures, with
//! `RAVANA_GI_FALLBACK=1` (`ravana_graphics::unbuilt`): code put in
//! the place of the game's test of whether its structures stand answers
//! no once the fallback is taken, so every tracer of the game's light runs
//! its fallback programs and the loops that resolve traced hits skip their
//! work; its traced shadows and reflection traces go with them. Until the
//! host's device is made, and wherever structures can be resolved
//! against, the game's own test answers.

use std::sync::atomic::{AtomicUsize, Ordering};

use ravana_graphics::unbuilt;
use ravana_sys::patch::{self, detour};
use ravana_title::hooks::UnbuiltWork;

/// The structures' test as it was.
static ORIGINAL: AtomicUsize = AtomicUsize::new(0);

/// The answer to the structures' test: no when the fallback is `taken`,
/// else what `asked`, the game's own test, says.
fn answer(taken: Option<bool>, asked: impl FnOnce() -> u64) -> u64 {
    if taken == Some(true) { 0 } else { asked() }
}

/// In place of the structures' test, as [`answer`] says.
extern "system" fn structures_stand(rcx: u64, rdx: u64, r8: u64, r9: u64) -> u64 {
    answer(unbuilt::fallback_taken(), || {
        let at = ORIGINAL.load(Ordering::Acquire);
        let original = unsafe {
            std::mem::transmute::<usize, extern "system" fn(u64, u64, u64, u64) -> u64>(at)
        };
        original(rcx, rdx, r8, r9)
    })
}

/// The build's structures' test, of the executable hashing to `build`;
/// `None` for a build Ravana does not know.
fn table(build: Option<&str>) -> Option<UnbuiltWork> {
    build
        .and_then(ravana_title::hooks::hooks)
        .map(|hooks| hooks.unbuilt_work)
}

/// Puts code in the place of the game's structures' test, in the image at
/// `base` whose executable hashes to `build`, with `RAVANA_GI_FALLBACK=1`,
/// its start checked first. Called before the game runs.
pub(crate) fn install(base: usize, build: Option<&str>) {
    if !unbuilt::fallback_asked() {
        return;
    }
    let Some(work) = table(build) else {
        tracing::info!(target: "d3d12", "this build is unknown to Ravana; its light traces as it does (RAVANA_GI_FALLBACK)");
        return;
    };
    if let Some(offset) = work.verify(base, patch::holds) {
        tracing::warn!(target: "d3d12", offset = format_args!("{offset:#x}"), "the game's structures' test differs from the known build's; its light traces as it does");
        return;
    }
    let site = work.structures_stand;
    let hook = structures_stand as *const () as usize;
    match unsafe { detour::detour(base + site.offset, site.start, site.moved, hook, &ORIGINAL) } {
        Ok(()) => {
            tracing::info!(target: "d3d12", "the game's light takes its fallback programs where no structures can be resolved against (RAVANA_GI_FALLBACK)");
        }
        Err(error) => {
            tracing::warn!(target: "d3d12", %error, "the game's structures' test could not be taken over; its light traces as it does");
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::{answer, table};

    /// The test answers no once the fallback is taken, without asking the
    /// game's; untaken or unsettled, the game's own answer stands.
    #[test]
    fn the_test_says_no_once_the_fallback_is_taken() {
        let asked = Cell::new(0);
        let game = || {
            asked.set(asked.get() + 1);
            1
        };
        assert_eq!(answer(Some(true), game), 0);
        assert_eq!(asked.get(), 0);
        assert_eq!(answer(Some(false), game), 1);
        assert_eq!(answer(None, game), 1);
        assert_eq!(asked.get(), 2);
    }

    /// The known build has the test, an unknown one none.
    #[test]
    fn the_known_build_has_the_test() {
        assert!(table(Some(ravana_title::identity::KNOWN_BUILDS[0].blake3)).is_some());
        assert_eq!(table(Some("00")), None);
    }
}
