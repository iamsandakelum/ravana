//! Mesh pipelines whose mesh shader's outputs pass the PC's 32 KiB. The
//! drivers take such a shader, which the validator refuses, but may draw
//! it wrongly. Unless `RAVANA_MESH_UNREAD_OUTPUTS=0`, a pipeline pairing one
//! with a pixel shader takes the mesh shader's form without the outputs
//! that pixel shader never reads, and the pixel shader's form without its
//! inputs of those names, which it never reads either: the runtime refuses
//! a pixel shader declaring an input the mesh shader lacks, read or not.
//! A pipeline one of whose stages a replacement takes, or whose forms do
//! not translate, keeps both stages whole. Each pair is said once, with
//! the bytes of the mesh shader's outputs before and after.

use std::collections::HashSet;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use ravana_core::switches::{Flag, Rule};
use ravana_programs::emit::unread::{OUTPUT_BYTES, Unread, output_bytes, unread};
use ravana_programs::native::ColourExports;

use super::Shader;
use super::translation::{self, Translation};

/// Translates a mesh shader past the PC's 32 KiB for each pixel shader its
/// pipelines pair it with, without the outputs that one never reads: on
/// unless `0`.
static UNREAD_OUTPUTS: Flag = Flag::new("RAVANA_MESH_UNREAD_OUTPUTS", Rule::OnUnlessZero);

/// The pairs of a mesh and a pixel shader said, by their short hashes.
static SAID: LazyLock<Mutex<HashSet<(String, String)>>> =
    LazyLock::new(|| Mutex::new(HashSet::new()));

/// Whether a mesh shader past the PC's 32 KiB is translated for each pixel
/// shader its pipelines pair it with without the outputs that one never
/// reads: `RAVANA_MESH_UNREAD_OUTPUTS`, on unless `0`.
pub fn on() -> bool {
    UNREAD_OUTPUTS.on()
}

/// The translations a pipeline pairing the mesh shader `mesh` with the
/// pixel shader `pixel` takes, given the ones `made` it takes whole, the
/// pixel shader's in its quad-mask form for the position row `quad` gives,
/// where it gives one, its render targets taking `exports`: where the
/// switch is on and the mesh shader's outputs pass the PC's 32 KiB, the
/// forms of both without what the pixel shader never reads, the pixel
/// shader's own where it declares none of it; none where the pipeline
/// keeps them whole.
pub(super) fn paired(
    [mesh, pixel]: [&Shader; 2],
    made: [&Arc<Translation>; 2],
    (quad, exports): (Option<u32>, ColourExports),
) -> Option<[Arc<Translation>; 2]> {
    if !on() {
        return None;
    }
    let mesh_code = made[0].code(mesh).ok()?;
    if output_bytes(&mesh_code)? <= OUTPUT_BYTES {
        return None;
    }
    let options = translation::translator()?.options();
    if super::replace::replaced(mesh.stage, &mesh.short, options)
        || super::replace::replaced(pixel.stage, &pixel.short, options)
    {
        return None;
    }
    let pixel_code = made[1].code(pixel).ok()?;
    let found = unread(
        &mesh.container()?,
        &mesh_code,
        &pixel.container()?,
        &pixel_code,
    );
    let Some(found) = found else {
        say([mesh, pixel], None, None);
        return None;
    };
    let mesh_made = translation::form_without(mesh, None, ColourExports::default(), found.mesh);
    let pixel_made = if found.pixel.is_none() {
        Ok(Arc::clone(made[1]))
    } else {
        translation::form_without(pixel, quad, exports, found.pixel)
    };
    let (Ok(mesh_made), Ok(pixel_made)) = (mesh_made, pixel_made) else {
        say([mesh, pixel], Some(&found), None);
        return None;
    };
    let after = mesh_made
        .code(mesh)
        .ok()
        .and_then(|code| output_bytes(&code));
    say([mesh, pixel], Some(&found), after);
    Some([mesh_made, pixel_made])
}

/// Says the pair of `mesh` and `pixel` the first time: what `found` leaves
/// out of them and the bytes of the mesh shader's outputs `after` it, or
/// that the pixel shader reads every output that could go, or that the
/// forms without what it leaves out did not translate.
fn say([mesh, pixel]: [&Shader; 2], found: Option<&Unread>, after: Option<u32>) {
    let first = SAID
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert((mesh.short.clone(), pixel.short.clone()));
    if !first {
        return;
    }
    let (mesh, pixel) = (mesh.short.as_str(), pixel.short.as_str());
    match (found, after) {
        (None, _) => {
            tracing::warn!(target: "pipelines", mesh, pixel, "a mesh shader's outputs pass the PC's 32 KiB and its pixel shader reads every one that could go: the pipeline keeps them");
        }
        (Some(found), Some(after)) => {
            let (outputs, primitives) = (
                found.mesh.elements.count_ones(),
                found.mesh.primitives.count_ones(),
            );
            let inputs = found.pixel.elements.count_ones();
            let fits = after <= OUTPUT_BYTES;
            tracing::info!(target: "pipelines", mesh, pixel, before = found.bytes, after, fits, outputs, primitives, inputs, "a mesh shader's outputs pass the PC's 32 KiB: its pipeline takes it without the outputs its pixel shader never reads, and the pixel shader without its inputs of their names");
        }
        (Some(found), None) => {
            tracing::warn!(target: "pipelines", mesh, pixel, before = found.bytes, "a mesh shader's outputs pass the PC's 32 KiB and its forms without the outputs its pixel shader never reads do not translate: the pipeline keeps them");
        }
    }
}
