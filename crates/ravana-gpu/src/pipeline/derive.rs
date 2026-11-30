//! Pipelines the game makes from another one with parts of its
//! fixed-function state changed (device method 0x1b8): the other's
//! description with each part applied, keyed by both, and made like any
//! pipeline. A part is 332 bytes: its kind, then the description it
//! replaces, laid out as the PC's.

use super::describe::Description;
use super::state::{blend_from_bytes, depth_from_bytes, rasterizer_from_bytes};
use super::why::Why;

/// Bytes of one part.
pub(crate) const PART: usize = 332;

/// The most parts a call takes.
pub(crate) const MOST_PARTS: usize = 8;

/// The kinds of part, as their first word gives them.
mod kind {
    /// A depth-stencil description.
    pub(super) const DEPTH_STENCIL: u32 = 0;
    /// A rasterizer description.
    pub(super) const RASTERIZER: u32 = 1;
    /// A blend description.
    pub(super) const BLEND: u32 = 2;
}

/// The description of pipeline `base` with the parts in `parts` applied,
/// keyed by `base`'s key and the parts; why there is none when `base` has
/// no fixed-function state or a part is cut short. A part of a kind Ravana
/// does not know is left out, and logged the first time.
///
/// # Errors
///
/// Returns why the pipeline cannot be described.
pub(crate) fn derived(base: &Description, parts: &[u8]) -> Result<Description, Why> {
    let mut state = base.state.clone().ok_or(Why::Described(
        "a derived pipeline of a pipeline without fixed-function state",
    ))?;
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"derived");
    hasher.update(&base.key);
    for part in parts.chunks(PART) {
        let body = part
            .get(4..)
            .filter(|_| part.len() == PART)
            .ok_or(Why::Described("a derived pipeline's part cut short"))?;
        let kind = u32::from_le_bytes([part[0], part[1], part[2], part[3]]);
        let cut = Why::Described("a derived pipeline's part cut short");
        match kind {
            kind::DEPTH_STENCIL => {
                let bounds = state.depth.DepthBoundsTestEnable;
                state.depth = depth_from_bytes(body, false).ok_or(cut)?;
                state.depth.DepthBoundsTestEnable = bounds;
            }
            kind::RASTERIZER => state.rasterizer = rasterizer_from_bytes(body).ok_or(cut)?,
            kind::BLEND => state.blend = blend_from_bytes(body).ok_or(cut)?,
            other => note_unknown(other),
        }
        hasher.update(part);
    }
    Ok(Description {
        kind: base.kind,
        key: *hasher.finalize().as_bytes(),
        stages: base.stages.clone(),
        state: Some(state),
    })
}

/// Logs a part of kind `kind` Ravana does not know, the first time each
/// kind below 64 is seen.
fn note_unknown(kind: u32) {
    static SEEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let bit = 1_u64 << kind.min(63);
    if SEEN.fetch_or(bit, std::sync::atomic::Ordering::Relaxed) & bit == 0 {
        tracing::info!(target: "pipelines", kind, "a derived pipeline's part of a kind Ravana does not know is left out");
    }
}

#[cfg(test)]
mod tests {
    use super::{PART, derived};
    use crate::pipeline::describe::{Description, Kind};
    use crate::pipeline::state::GraphicsState;

    /// A blend part replaces the base's blending and gives a key of its
    /// own; a part cut short is refused.
    #[test]
    fn applies_parts() {
        let base = Description {
            kind: Kind::Vertex,
            key: [7; 32],
            stages: Vec::new(),
            state: Some(GraphicsState::default()),
        };
        let mut part = vec![0_u8; PART];
        let words: [u32; 12] = [2, 0, 0, 1, 0, 5, 6, 1, 2, 6, 1, 4];
        for (index, word) in words.iter().enumerate() {
            part[index * 4..index * 4 + 4].copy_from_slice(&word.to_le_bytes());
        }
        part[48] = 15;
        let made = derived(&base, &part).unwrap();
        let target = made.state.as_ref().unwrap().blend.RenderTarget[0];
        assert!(target.BlendEnable.as_bool());
        assert_eq!(
            (
                target.SrcBlend.0,
                target.DestBlend.0,
                target.RenderTargetWriteMask
            ),
            (5, 6, 15)
        );
        assert_ne!(made.key, base.key);
        assert!(derived(&base, &part[..PART - 1]).is_err());
    }
}
