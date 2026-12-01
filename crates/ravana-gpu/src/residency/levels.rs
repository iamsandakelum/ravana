//! The levels a PC texture needs to hold: those from the first level its
//! views show. The game lays a texture's smaller levels out first, so a
//! texture it streams has memory for the levels it holds and another
//! texture right behind them. A view of a PC texture holding the levels
//! from a base on starts that many levels lower; its T# still describes
//! the whole texture, as the game reads it.

use std::sync::OnceLock;

use ravana_formats::{Dimension, Swizzle, Texture, TextureDesc};

use crate::group::Shape;

/// Whether textures hold only the levels their views show: unless
/// `RAVANA_HELD_LEVELS=0`.
pub(super) fn held_levels() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("RAVANA_HELD_LEVELS").is_none_or(|value| value != "0"))
}

/// `shape` as a view of a PC texture that holds the levels from `base` on:
/// its first level and the lowest level it samples moved down by `base`,
/// and levels it shows below the base left out.
pub(super) fn relative(shape: &Shape, base: u32) -> Shape {
    if base == 0 {
        return *shape;
    }
    let lost = base.saturating_sub(shape.mip);
    let levels = if shape.levels == u32::MAX {
        u32::MAX
    } else {
        shape.levels.saturating_sub(lost).max(1)
    };
    let lowered = f32::from(u16::try_from(base).unwrap_or(u16::MAX));
    let clamp = (f32::from_bits(shape.min_lod) - lowered).max(0.0);
    Shape {
        mip: shape.mip.saturating_sub(base),
        levels,
        min_lod: clamp.to_bits(),
        ..*shape
    }
}

/// Whether a texture of `desc` may hold fewer levels than it has: one the
/// game fills, 2D, of one layer, more than one level and one sample.
pub(super) fn may_hold(desc: &TextureDesc) -> bool {
    held_levels()
        && matches!(desc.dimension, Dimension::D2)
        && desc.depth_or_array <= 1
        && desc.mips != 1
        && desc.samples <= 1
        && !crate::texture::written_on_gpu(desc.flags)
}

/// The first console level a PC texture of `desc`, laid out as `texture`,
/// holds for views from level `first` on: that level, no later than the
/// mip tail's first level and the last level, stepped down until its sides
/// are whole compression blocks; 0 for a texture that holds every level,
/// and where the larger levels do not lie after the smaller ones.
pub(super) fn base(desc: &TextureDesc, texture: &Texture, first: u32) -> u32 {
    if first == 0 || !may_hold(desc) || texture.swizzle == Swizzle::LINEAR || texture.mips <= 1 {
        return 0;
    }
    let [plane] = texture.planes.as_slice() else {
        return 0;
    };
    let layout = &plane.layout;
    if layout.slices != 1 {
        return 0;
    }
    let level = first.min(layout.first_tail_mip).min(texture.mips - 1);
    if layout.bytes_from(level) >= layout.size {
        return 0;
    }
    let block = layout.desc.block.max(1);
    let whole = |side: u32| side != 0 && side.is_multiple_of(block);
    let mut base = level;
    while base > 0 && !(whole(desc.width >> base) && whole(desc.height >> base)) {
        base -= 1;
    }
    base
}

#[cfg(test)]
mod tests {
    use ravana_formats::{Dimension, Pipes, Swizzle, Texture, TextureDesc};

    use super::{base, may_hold, relative};
    use crate::group::Shape;

    /// A view of a texture holding the levels from 2 on starts 2 levels
    /// lower and samples no lower than 2 levels less.
    #[test]
    fn relative_shape_offsets_mip_and_clamp() {
        let shape = Shape {
            dimension: 4,
            mip: 3,
            levels: u32::MAX,
            first: 0,
            slices: 1,
            plane: 0,
            min_lod: 3.5_f32.to_bits(),
        };
        let moved = relative(&shape, 2);
        assert_eq!((moved.mip, moved.levels), (1, u32::MAX));
        assert!((f32::from_bits(moved.min_lod) - 1.5).abs() < f32::EPSILON);
        assert_eq!(relative(&shape, 0), shape);
        let low = Shape {
            mip: 0,
            levels: 4,
            min_lod: 0,
            ..shape
        };
        let cut = relative(&low, 2);
        assert_eq!((cut.mip, cut.levels, cut.min_lod), (0, 2, 0));
    }

    /// A texture of `width` by `height` texels in `format` with `mips`
    /// levels, laid out as `layout` says.
    fn texture(width: u32, height: u32, mips: u32, format: u32, layout: u32) -> TextureDesc {
        TextureDesc {
            dimension: Dimension::D2,
            width,
            height,
            depth_or_array: 1,
            mips,
            format,
            samples: 1,
            layout,
            flags: 0,
        }
    }

    /// The layout field naming 64 KiB standard blocks.
    const STANDARD_64KB: u32 = 0x100 | Swizzle::SW_64KB_S.0;

    /// The base is the view's first level, no later than the mip tail.
    #[test]
    fn base_is_smallest_view_mip_capped_at_tail() {
        let desc = texture(1024, 1024, 11, 71, STANDARD_64KB);
        let laid = Texture::new(&desc, Pipes::SeriesX).unwrap();
        let tail = laid.planes[0].layout.first_tail_mip;
        assert!((2..11).contains(&tail));
        assert_eq!(base(&desc, &laid, 0), 0);
        assert_eq!(base(&desc, &laid, 1), 1);
        assert_eq!(base(&desc, &laid, 2), 2);
        assert_eq!(base(&desc, &laid, tail + 1), tail.min(8));
        assert_eq!(base(&desc, &laid, 10), tail.min(8));
    }

    /// A base whose sides are not whole compression blocks steps down to
    /// one that is; uncompressed textures need no step.
    #[test]
    fn base_steps_down_to_whole_blocks() {
        let compressed = texture(1000, 1000, 10, 71, 0);
        let laid = Texture::new(&compressed, Pipes::SeriesX).unwrap();
        assert_eq!(base(&compressed, &laid, 1), 1);
        assert_eq!(base(&compressed, &laid, 2), 1);
        assert_eq!(base(&compressed, &laid, 3), 1);
        let plain = texture(1000, 1000, 10, 28, 0);
        let laid = Texture::new(&plain, Pipes::SeriesX).unwrap();
        assert_eq!(base(&plain, &laid, 2), 2);
    }

    /// Arrays, cubes, volumes, multisampled, written, single-level and
    /// linear textures hold every level.
    #[test]
    fn no_base_for_arrays_cubes_volumes_multisampled_written() {
        let plain = texture(256, 256, 9, 28, STANDARD_64KB);
        let array = TextureDesc {
            depth_or_array: 6,
            ..plain
        };
        let volume = TextureDesc {
            dimension: Dimension::D3,
            depth_or_array: 4,
            ..plain
        };
        let multisampled = TextureDesc {
            samples: 4,
            mips: 1,
            ..plain
        };
        let written = TextureDesc { flags: 1, ..plain };
        let single = TextureDesc { mips: 1, ..plain };
        for desc in [array, volume, multisampled, written, single] {
            assert!(!may_hold(&desc));
        }
        let laid = Texture::new(&array, Pipes::SeriesX).unwrap();
        assert_eq!(base(&array, &laid, 3), 0);
        let linear = texture(256, 256, 9, 28, 1);
        let laid = Texture::new(&linear, Pipes::SeriesX).unwrap();
        assert_eq!(base(&linear, &laid, 3), 0);
        assert!(may_hold(&plain));
    }
}
