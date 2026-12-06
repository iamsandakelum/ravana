//! The game's own light without ray-tracing structures, with
//! `RAVANA_GI_FALLBACK=1` (`ravana_graphics::unbuilt`): code put in
//! the place of the game's test of whether its structures stand answers
//! no once the fallback is taken, so every tracer of the game's light runs
//! its fallback programs and the loops that resolve traced hits skip their
//! work; its traced shadows and reflection traces go with them. Until the
//! host's device is made, and wherever structures can be resolved
//! against, the game's own test answers. With `RAVANA_SKIP_BVH_SKIN=1` the
//! pass that skins the vertices the structures are built from, which the
//! game records every frame without asking, runs nothing once no
//! structures are built.

use std::sync::Once;
use std::sync::atomic::{AtomicUsize, Ordering};

use ravana_core::switches::{Flag, Rule};
use ravana_graphics::unbuilt;
use ravana_sys::patch::{self, detour};
use ravana_title::hooks::{Function, UnbuiltWork};

/// `RAVANA_SKIP_BVH_SKIN`, only with 1: the structures' skinning pass runs
/// nothing once no structures are built.
static SKIP_SKIN: Flag = Flag::new("RAVANA_SKIP_BVH_SKIN", Rule::OnlyIfOne);

/// The structures' test as it was, then the skinning pass as it was.
static ORIGINALS: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];

/// Where [`ORIGINALS`] keeps the structures' test.
const TEST: usize = 0;

/// Where it keeps the skinning pass.
const SKIN: usize = 1;

/// A function of the game's that takes at most four arguments, all in
/// registers.
type Four = extern "system" fn(u64, u64, u64, u64) -> u64;

/// A function of the game's that takes five arguments.
type Five = extern "system" fn(u64, u64, u64, u64, u64) -> u64;

/// Whether a skipped skinning pass was told.
static SKIP_TOLD: Once = Once::new();

/// The answer to the structures' test, or the skinning pass's: nothing,
/// 0, when the fallback or the skip is `taken`, else what `asked`, the
/// game's own function, gives.
fn answer(taken: Option<bool>, asked: impl FnOnce() -> u64) -> u64 {
    if taken == Some(true) { 0 } else { asked() }
}

/// In place of the structures' test, as [`answer`] says.
extern "system" fn structures_stand(rcx: u64, rdx: u64, r8: u64, r9: u64) -> u64 {
    answer(unbuilt::fallback_taken(), || {
        let at = ORIGINALS[TEST].load(Ordering::Acquire);
        let original = unsafe { std::mem::transmute::<usize, Four>(at) };
        original(rcx, rdx, r8, r9)
    })
}

/// In place of the structures' skinning pass: nothing once no structures
/// are built, told once, else the pass as it was.
extern "system" fn skin_for_structures(rcx: u64, rdx: u64, r8: u64, r9: u64, fifth: u64) -> u64 {
    let absent = unbuilt::absent();
    if absent == Some(true) {
        SKIP_TOLD.call_once(|| {
            tracing::info!(target: "d3d12", "the structures' skinning pass runs nothing, no structures being built (RAVANA_SKIP_BVH_SKIN)");
        });
    }
    answer(absent, || {
        let at = ORIGINALS[SKIN].load(Ordering::Acquire);
        let original = unsafe { std::mem::transmute::<usize, Five>(at) };
        original(rcx, rdx, r8, r9, fifth)
    })
}

/// The build's structures' work, of the executable hashing to `build`;
/// `None` for a build Ravana does not know.
fn table(build: Option<&str>) -> Option<UnbuiltWork> {
    build
        .and_then(ravana_title::hooks::hooks)
        .map(|hooks| hooks.unbuilt_work)
}

/// Puts `hook` in the place of the function `site`, named `name` for the
/// log, in the image at `base`, its start checked first, the function as
/// it was kept at `place` of [`ORIGINALS`]; whether it went in.
fn place_hook(base: usize, name: &str, site: Function, hook: usize, place: usize) -> bool {
    if !patch::holds(base + site.offset, site.start) {
        tracing::warn!(target: "d3d12", name, offset = format_args!("{:#x}", site.offset), "differs from the known build's; left as the game has it");
        return false;
    }
    match unsafe {
        detour::detour(
            base + site.offset,
            site.start,
            site.moved,
            hook,
            &ORIGINALS[place],
        )
    } {
        Ok(()) => true,
        Err(error) => {
            tracing::warn!(target: "d3d12", name, %error, "could not be taken over; left as the game has it");
            false
        }
    }
}

/// Puts code in the place of the game's structures' test with
/// `RAVANA_GI_FALLBACK=1` and of its structures' skinning pass with
/// `RAVANA_SKIP_BVH_SKIN=1`, in the image at `base` whose executable
/// hashes to `build`, each start checked first. Called before the game
/// runs.
pub(crate) fn install(base: usize, build: Option<&str>) {
    let fallback = unbuilt::fallback_asked();
    let skip = SKIP_SKIN.on();
    if !fallback && !skip {
        return;
    }
    let Some(work) = table(build) else {
        tracing::info!(target: "d3d12", "this build is unknown to Ravana; its light traces and its structures are skinned as it does (RAVANA_GI_FALLBACK, RAVANA_SKIP_BVH_SKIN)");
        return;
    };
    if fallback
        && place_hook(
            base,
            "the structures' test",
            work.structures_stand,
            structures_stand as *const () as usize,
            TEST,
        )
    {
        tracing::info!(target: "d3d12", "the game's light takes its fallback programs where no structures can be resolved against (RAVANA_GI_FALLBACK)");
    }
    if skip
        && place_hook(
            base,
            "the structures' skinning pass",
            work.skin_for_structures,
            skin_for_structures as *const () as usize,
            SKIN,
        )
    {
        tracing::info!(target: "d3d12", "the structures' skinning pass runs nothing once no structures are built (RAVANA_SKIP_BVH_SKIN)");
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::{answer, table};

    /// The test, or the skinning pass, gives nothing once the fallback or
    /// the skip is taken, without asking the game's own; untaken or
    /// unsettled, the game's own answer stands.
    #[test]
    fn nothing_once_taken() {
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

    /// The known build has the test and the pass, an unknown one neither.
    #[test]
    fn the_known_build_has_them() {
        let work = table(Some(ravana_title::identity::KNOWN_BUILDS[0].blake3)).unwrap();
        assert_ne!(
            work.structures_stand.offset,
            work.skin_for_structures.offset
        );
        assert_eq!(table(Some("00")), None);
    }
}
