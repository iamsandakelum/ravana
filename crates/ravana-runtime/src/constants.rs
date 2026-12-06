//! The game's uploads of constant buffers made to ask for blocks on 256
//! bytes, behind `RAVANA_CONSTANTS_ALIGNED=1`
//! (`ravana_graphics::draw::constants`): before the game runs, the six
//! instructions that pass its transient pool's allocator their 16-byte
//! alignment ask for 256, every site checked first, so the constant views
//! of the game's tables lie on 256 bytes of their copies and are bound
//! where they lie. An unknown build, or one whose sites differ, keeps its
//! alignment.

use ravana_sys::patch::{self, detour};
use ravana_title::hooks::{ALIGN_16, ALIGN_256};

/// Rewrites the constant uploads' alignments in the image at `base`, whose
/// executable hashes to `build`, when constants are asked to be on 256
/// bytes: none when the build is unknown or a site differs from the known
/// build's, said either way. Called before the game runs.
pub(crate) fn install(base: usize, build: Option<&str>) {
    if !ravana_graphics::draw::constants::aligned() {
        return;
    }
    let Some(uploads) = build
        .and_then(ravana_title::hooks::hooks)
        .map(|hooks| hooks.constant_uploads)
    else {
        tracing::info!(target: "d3d12", "this build is unknown to Ravana; its constant buffers keep their alignment");
        return;
    };
    if let Some(offset) = uploads.verify(base, &ALIGN_16, patch::holds) {
        tracing::warn!(target: "d3d12", site = format_args!("{offset:#x}"), "a constant upload's alignment differs from the known build's; constant buffers keep theirs");
        return;
    }
    let mut rewritten = 0;
    for &offset in uploads.sites {
        match unsafe { detour::rewrite(base + offset, &ALIGN_16, &ALIGN_256) } {
            Ok(()) => rewritten += 1,
            Err(error) => {
                tracing::warn!(target: "d3d12", site = format_args!("{offset:#x}"), %error, "a constant upload's alignment could not be rewritten; that upload keeps 16 bytes");
            }
        }
    }
    tracing::info!(target: "d3d12", rewritten, sites = uploads.sites.len(), "the game's constant buffer uploads ask for 256 bytes of its transient pool, so tables' constant views are bound where they lie (RAVANA_CONSTANTS_ALIGNED)");
}
