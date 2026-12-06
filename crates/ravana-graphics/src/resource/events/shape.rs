//! The shapes of the title's placed textures at their events, as the
//! reference holds them: for a description and the first level a view
//! shows, the levels the host texture holds and where their bytes lie in
//! title memory. The host texture holds the levels from the first shown,
//! read from the start of the texture's memory, where the smaller levels
//! lie and are mapped first; a block-compressed texture whose level there
//! is no whole block, on a card that takes no such top level, keeps the
//! title's top level instead, and only the levels from the first shown are
//! uploaded, its views clamped to them. Shapes are worked out once for each
//! description and first level.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use ravana_formats::Texture;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_FEATURE_D3D12_OPTIONS8, D3D12_FEATURE_DATA_D3D12_OPTIONS8,
};

use crate::resource::copies::held_bytes;
use crate::resource::formats::{ResourceDescription, layout};
use crate::resource::levels::{MOST_FIRST, cut, read_from};
use crate::resource::placed::description_of;

/// The view dimensions whose word 4 names the first level shown: 2D, 2D
/// array, 3D, cube and cube array.
const FIRST_LEVELED: [u32; 5] = [4, 5, 8, 9, 10];

/// How the levels of a texture of one description, from one first level,
/// go from title memory to the host.
#[derive(Debug)]
pub struct Shape {
    /// The console layout of the whole description.
    texture: Texture,
    /// The title level that is the host texture's level 0.
    base: u32,
    /// The first title level uploaded: the view's first level, or 0 where
    /// the layout does not put the levels from it at the start.
    held: u32,
    /// The host texture's levels.
    levels: u32,
    /// The bytes from the texture's start that hold the levels uploaded,
    /// all of them read.
    size: u64,
    /// The bytes from the texture's start that hold the levels shown: the
    /// range an entry of this shape takes.
    len: u64,
    /// The title's description cut to start at `base`: the host texture's.
    host: ResourceDescription,
}

impl Shape {
    /// For a texture of `description` whose view shows the levels from
    /// `first` on, on a card that takes a block-compressed top level of
    /// no whole block when `unaligned`: the levels from `first`, as
    /// [`read_from`] holds it, where the texture has one plane and they
    /// lie at the start of its memory, else every level; its top level the
    /// first held unless that is no whole block and the card refuses it.
    /// None for a description with no console layout, one in a pipe or
    /// bank mode, or one with no levels.
    pub fn of(description: &ResourceDescription, first: u32, unaligned: bool) -> Option<Self> {
        let texture = layout(description)?;
        if texture.swizzle.xor() || texture.mips == 0 {
            return None;
        }
        let held = match texture.planes.as_slice() {
            [plane] => read_from(&plane.layout, first.min(MOST_FIRST)),
            _ => 0,
        };
        let block = texture
            .planes
            .first()
            .map_or(1, |plane| u64::from(plane.layout.desc.block.max(1)));
        let top = |side: u64| (side >> held).max(1);
        let whole = top(description.width).is_multiple_of(block)
            && top(u64::from(description.height)).is_multiple_of(block);
        let base = if held > 0 && !whole && !unaligned {
            0
        } else {
            held
        };
        let shown = first.clamp(held, texture.mips - 1);
        let len = held_bytes(&texture, shown)
            .next_multiple_of(texture.alignment.max(1))
            .min(texture.size);
        Some(Self {
            base,
            held,
            levels: texture.mips - base,
            size: held_bytes(&texture, held),
            len,
            host: cut(description, base),
            texture,
        })
    }

    /// The console layout of the whole description.
    pub fn texture(&self) -> &Texture {
        &self.texture
    }

    /// The title level that is the host texture's level 0.
    pub fn base(&self) -> u32 {
        self.base
    }

    /// The first title level uploaded.
    pub fn held(&self) -> u32 {
        self.held
    }

    /// The host texture's levels.
    pub fn levels(&self) -> u32 {
        self.levels
    }

    /// The bytes from the texture's start read for an upload.
    pub fn size(&self) -> u64 {
        self.size
    }

    /// The bytes from the texture's start the levels shown take.
    pub fn len(&self) -> u64 {
        self.len
    }

    /// Whether the levels shown take no bytes.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The host texture's description.
    pub fn host(&self) -> &ResourceDescription {
        &self.host
    }

    /// Whether an entry of this shape at `start` meets `[from, to)`.
    pub fn meets(&self, start: u64, from: u64, to: u64) -> bool {
        start < to && start.saturating_add(self.len.max(1)) > from
    }

    /// The host subresources an upload of this shape copies, as runs of
    /// a first subresource and a count: from the first held level on of
    /// every level of one slice or a volume, else from it in each slice.
    pub fn subresources(&self) -> Vec<(u32, u32)> {
        let slices = if self.host.dimension == 4 {
            1
        } else {
            u32::from(self.host.depth_or_array.max(1))
        };
        ranges(self.levels, slices, self.held - self.base)
    }
}

/// The runs of host subresources from level `first` on of a texture of
/// `levels` levels and `slices` slices, each a first subresource and a
/// count: one run for one slice, else one a slice.
pub fn ranges(levels: u32, slices: u32, first: u32) -> Vec<(u32, u32)> {
    let levels = levels.max(1);
    let first = first.min(levels - 1);
    if slices <= 1 || first == 0 {
        let all = levels * slices.max(1);
        return vec![(first, all - first)];
    }
    (0..slices)
        .map(|slice| (slice * levels + first, levels - first))
        .collect()
}

/// The first level a view of description `view` shows: its word 4, at most
/// the 15th, for a 2D, 2D array, 3D, cube or cube array view; else 0.
pub fn first_level(view: &[u32; 16]) -> u32 {
    if FIRST_LEVELED.contains(&view[1]) {
        view[4].min(MOST_FIRST)
    } else {
        0
    }
}

/// Moves the levels of a texture view, ten words in the PC's layout, to a
/// host texture whose level 0 is the title's level `base`, which has
/// `levels` levels and was filled from title level `held` on: the most
/// detailed level and the level count clamped to the levels filled, and
/// the minimum level clamp moved by `base`. False for a view of no
/// texture's levels.
pub fn from_level(words: &mut [u32; 10], base: u32, held: u32, levels: u32) -> bool {
    let clamp_at = match words[1] {
        2 | 8 | 9 => 6,
        3 | 10 => 8,
        4 => 7,
        5 => 9,
        _ => return false,
    };
    let levels = levels.max(1);
    let (first, count) = (words[4], words[5]);
    let host_first = first.max(held).saturating_sub(base).min(levels - 1);
    words[5] = if count == u32::MAX {
        u32::MAX
    } else {
        first
            .saturating_add(count)
            .saturating_sub(base)
            .saturating_sub(host_first)
            .clamp(1, levels - host_first)
    };
    words[4] = host_first;
    let clamp = f32::from_bits(words[clamp_at]);
    let moved = f32::from(u16::try_from(base).unwrap_or(u16::MAX));
    words[clamp_at] = (clamp - moved).max(0.0).to_bits();
    true
}

/// Shapes by description key and first level shown; none where the
/// description has no shape.
type Shapes = BTreeMap<([u32; 14], u32), Option<Arc<Shape>>>;

/// The shapes worked out so far.
static SHAPES: Mutex<Shapes> = Mutex::new(BTreeMap::new());

/// The shape of a placed texture of description key `key`, the title's
/// fourteen words with their padding cleared, whose view shows the levels
/// from `first` on, worked out once.
pub fn shape(key: &[u32; 14], first: u32) -> Option<Arc<Shape>> {
    if let Some(known) = SHAPES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&(*key, first))
    {
        return known.clone();
    }
    let made = Shape::of(&description_of(key), first, unaligned_blocks()).map(Arc::new);
    SHAPES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert((*key, first), made.clone());
    made
}

/// Whether the card takes block-compressed textures whose top level is no
/// whole block, asked once of the process's host; false without one.
pub fn unaligned_blocks() -> bool {
    static TAKEN: OnceLock<bool> = OnceLock::new();
    *TAKEN.get_or_init(|| {
        let Some(host) = crate::host::host() else {
            return false;
        };
        let mut options = D3D12_FEATURE_DATA_D3D12_OPTIONS8::default();
        let bytes = u32::try_from(size_of::<D3D12_FEATURE_DATA_D3D12_OPTIONS8>()).unwrap_or(0);
        let asked = unsafe {
            host.device().CheckFeatureSupport(
                D3D12_FEATURE_D3D12_OPTIONS8,
                (&raw mut options).cast(),
                bytes,
            )
        };
        let taken = asked.is_ok() && options.UnalignedBlockTexturesSupported.as_bool();
        tracing::info!(target: "d3d12", taken, "block-compressed host textures that start at a level of no whole block");
        taken
    })
}

#[cfg(test)]
mod tests;
