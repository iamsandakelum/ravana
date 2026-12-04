//! A whole console texture: its data planes (depth, then stencil) placed
//! one after the other, and the swizzle mode a description's layout field
//! names. The device and the console's layout library both size textures
//! here, so they always agree.

use crate::format::format;
use crate::layout::{Desc, Error, Layout, MAX_MIPS};
use crate::swizzle::{Dimension, Pipes, Swizzle};

/// `D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET`.
pub const ALLOW_RENDER_TARGET: u32 = 0x1;

/// `D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL`.
pub(crate) const ALLOW_DEPTH_STENCIL: u32 = 0x2;

/// The layout field's row-major value.
pub(crate) const LAYOUT_ROW_MAJOR: u32 = 1;

/// The layout field's 64 KiB tiles in a swizzle of the driver's choosing,
/// as reserved resources are described.
pub(crate) const LAYOUT_64KB_UNDEFINED: u32 = 2;

/// The layout field's 64 KiB tiles in the standard swizzle.
pub(crate) const LAYOUT_64KB_STANDARD: u32 = 3;

/// The layout field's flag for a value naming a swizzle mode in its low
/// byte.
pub(crate) const LAYOUT_SWIZZLE: u32 = 0x100;

/// A texture as the console describes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextureDesc {
    /// Row, plane or volume.
    pub dimension: Dimension,
    /// Width in texels.
    pub width: u32,
    /// Height in texels.
    pub height: u32,
    /// Depth of a volume, else the array size.
    pub depth_or_array: u32,
    /// Mip levels; 0 for the whole chain.
    pub mips: u32,
    /// The DXGI format number.
    pub format: u32,
    /// Samples per texel.
    pub samples: u32,
    /// The layout field: a swizzle mode or a layout naming one.
    pub layout: u32,
    /// The resource flags.
    pub flags: u32,
}

/// One data plane and where it starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plane {
    /// Bytes from the texture's start.
    pub offset: u64,
    /// The stencil plane of a depth format.
    pub stencil: bool,
    /// Its layout.
    pub layout: Layout,
}

/// A texture's planes, size and alignment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Texture {
    /// The data planes: one, or depth then stencil.
    pub planes: Vec<Plane>,
    /// Bytes of every plane together.
    pub size: u64,
    /// Alignment of the texture's start.
    pub alignment: u64,
    /// Mip levels of each plane.
    pub mips: u32,
    /// The swizzle mode of every plane.
    pub swizzle: Swizzle,
}

/// The swizzle mode a layout field names for a texture of `dimension` with
/// resource `flags`: a mode the field names itself; linear for row major;
/// standard 64 KiB blocks for the 64 KiB tiled layouts; and when the field
/// leaves the choice open, linear for rows, Z-order for depth and stencil,
/// the render order for render targets and 4 KiB standard blocks for the
/// rest. `None` for a value no layout has.
pub const fn swizzle_for(dimension: Dimension, layout: u32, flags: u32) -> Option<Swizzle> {
    let depth = flags & ALLOW_DEPTH_STENCIL != 0;
    let row = matches!(dimension, Dimension::D1);
    Some(match layout {
        0 if row => Swizzle::LINEAR,
        0 if depth => Swizzle::SW_64KB_Z_X,
        0 if flags & ALLOW_RENDER_TARGET != 0 => Swizzle::SW_64KB_R_X,
        0 => Swizzle::SW_4KB_S,
        LAYOUT_ROW_MAJOR => Swizzle::LINEAR,
        LAYOUT_64KB_UNDEFINED | LAYOUT_64KB_STANDARD if !row && !depth => Swizzle::SW_64KB_S,
        value if value & !0xFF == LAYOUT_SWIZZLE => Swizzle(value & 0xFF),
        _ => return None,
    })
}

impl Texture {
    /// The texture `desc` describes on a GPU with `pipes`.
    ///
    /// # Errors
    ///
    /// [`Error::Invalid`] for a format, layout or shape the hardware cannot
    /// lay out.
    pub fn new(desc: &TextureDesc, pipes: Pipes) -> Result<Self, Error> {
        let stored = format(desc.format).ok_or(Error::Invalid)?;
        let swizzle = swizzle_for(desc.dimension, desc.layout, desc.flags).ok_or(Error::Invalid)?;
        let volume_depth = if matches!(desc.dimension, Dimension::D3) {
            desc.depth_or_array
        } else {
            1
        };
        let longest = desc.width.max(desc.height).max(volume_depth).max(1);
        let mips = match desc.mips {
            0 => (32 - longest.leading_zeros()).min(MAX_MIPS),
            count => count,
        };
        let depth_stencil = desc.flags & ALLOW_DEPTH_STENCIL != 0;
        let plane = |element_log2| Desc {
            dimension: desc.dimension,
            width: desc.width,
            height: desc.height,
            depth: desc.depth_or_array.max(1),
            mips,
            element_log2,
            block: stored.block,
            samples: desc.samples.max(1),
            swizzle,
            depth_stencil,
        };
        let mut planes = vec![Plane {
            offset: 0,
            stencil: false,
            layout: Layout::new(&plane(stored.bytes_log2()), pipes)?,
        }];
        if stored.stencil {
            let layout = Layout::new(&plane(0), pipes)?;
            let offset = planes[0].layout.size.next_multiple_of(layout.alignment);
            planes.push(Plane {
                offset,
                stencil: true,
                layout,
            });
        }
        let size = planes
            .last()
            .map_or(0, |last| last.offset + last.layout.size);
        let alignment = planes
            .iter()
            .map(|plane| plane.layout.alignment)
            .max()
            .unwrap_or(1);
        Ok(Self {
            planes,
            size,
            alignment,
            mips,
            swizzle,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{ALLOW_DEPTH_STENCIL, ALLOW_RENDER_TARGET, Texture, TextureDesc, swizzle_for};
    use crate::swizzle::{Dimension, Pipes, Swizzle};

    /// A 2D texture description.
    fn texture(width: u32, height: u32, format: u32, layout: u32, flags: u32) -> TextureDesc {
        TextureDesc {
            dimension: Dimension::D2,
            width,
            height,
            depth_or_array: 1,
            mips: 1,
            format,
            samples: 1,
            layout,
            flags,
        }
    }

    /// The layout field picks the mode.
    #[test]
    fn modes_from_layouts() {
        assert_eq!(swizzle_for(Dimension::D1, 0, 0), Some(Swizzle::LINEAR));
        assert_eq!(
            swizzle_for(Dimension::D2, 0, ALLOW_DEPTH_STENCIL),
            Some(Swizzle::SW_64KB_Z_X)
        );
        assert_eq!(
            swizzle_for(Dimension::D2, 0, ALLOW_RENDER_TARGET),
            Some(Swizzle::SW_64KB_R_X)
        );
        assert_eq!(swizzle_for(Dimension::D2, 0, 0), Some(Swizzle::SW_4KB_S));
        assert_eq!(swizzle_for(Dimension::D2, 0x119, 0), Some(Swizzle(0x19)));
        assert_eq!(swizzle_for(Dimension::D2, 2, ALLOW_DEPTH_STENCIL), None);
        assert_eq!(swizzle_for(Dimension::D2, 7, 0), None);
    }

    /// Depth with stencil is two planes, the stencil after the depth.
    #[test]
    fn depth_stencil_planes() {
        let both = Texture::new(
            &texture(1920, 1080, 20, 0, ALLOW_DEPTH_STENCIL),
            Pipes::SeriesX,
        )
        .unwrap();
        assert_eq!(both.planes.len(), 2);
        assert!(both.planes[1].stencil);
        assert_eq!(both.planes[1].offset, both.planes[0].layout.size);
        assert_eq!(
            both.size,
            both.planes[1].offset + both.planes[1].layout.size
        );
        let depth = Texture::new(
            &texture(1920, 1080, 40, 0, ALLOW_DEPTH_STENCIL),
            Pipes::SeriesX,
        )
        .unwrap();
        assert_eq!(depth.planes.len(), 1);
    }

    /// The whole chain is counted when no mip count is given.
    #[test]
    fn whole_chain() {
        let mut desc = texture(1024, 512, 71, 0, 0);
        desc.mips = 0;
        let chain = Texture::new(&desc, Pipes::SeriesS).unwrap();
        assert_eq!(chain.mips, 11);
        assert_eq!(chain.planes[0].layout.mips.len(), 11);
    }
}
