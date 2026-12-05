//! Formats and sizes: what an element of each format takes, the console's
//! layout of a resource description, and the bytes and alignment a
//! resource takes in title memory. The console's layout library and the
//! device size textures through the one layout, so they always agree.

use ravana_core::Console;
use ravana_formats::{Dimension, Pipes, Swizzle, Texture, TextureDesc, swizzle_for};

/// `D3D12_RESOURCE_DIMENSION_BUFFER`.
pub const BUFFER: u32 = 1;

/// `D3D12_RESOURCE_DIMENSION_TEXTURE3D`.
pub const TEXTURE_3D: u32 = 4;

/// The least alignment of a resource without a console layout.
const SMALL_ALIGNMENT: u64 = 1 << 16;

/// The least alignment of a multisampled one.
const SAMPLES_ALIGNMENT: u64 = 4 << 20;

/// The most levels a chain is counted to.
const MOST_LEVELS: u32 = 64;

/// The console's `D3D12_RESOURCE_DESC`, 56 bytes.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ResourceDescription {
    /// Buffer 1, 1D 2, 2D 3, 3D 4.
    pub dimension: u32,
    /// The alignment asked for; 0 for the default.
    pub alignment: u64,
    /// Width: bytes of a buffer, texels of a texture.
    pub width: u64,
    /// Height in texels.
    pub height: u32,
    /// Depth of a volume, else the array size.
    pub depth_or_array: u16,
    /// Mip levels; 0 for the whole chain.
    pub mips: u16,
    /// The DXGI format number.
    pub format: u32,
    /// Samples a texel.
    pub samples: u32,
    /// The sample quality.
    pub quality: u32,
    /// The layout field: 0 the library's pick, 1 linear, `0x100 | mode`.
    pub layout: u32,
    /// The resource flags.
    pub flags: u32,
}

/// `D3D12_RESOURCE_DIMENSION_TEXTURE2D`.
pub const TEXTURE_2D: u32 = 3;

/// The layout field of a linear texture.
pub const LINEAR_LAYOUT: u32 = 1;

/// `DXGI_FORMAT_R8_UNORM`, a video plane's format.
const R8_UNORM: u32 = 61;

impl ResourceDescription {
    /// Whether it is a plane the processor writes a video's frames into,
    /// spec 07 3.8 step 11: a linear 2D texture of one level, one slice and
    /// one sample in `R8_UNORM`.
    pub const fn is_plane(&self) -> bool {
        self.dimension == TEXTURE_2D
            && self.layout == LINEAR_LAYOUT
            && self.mips == 1
            && self.depth_or_array == 1
            && self.samples <= 1
            && self.format == R8_UNORM
    }
}

/// The bytes of an element of `format` and the texels on a side of one,
/// for the formats sized without a layout; `None` for formats of unknown
/// size (1-bit, video).
pub const fn element(format: u32) -> Option<(u64, u64)> {
    Some(match format {
        1..=4 => (16, 1),
        5..=8 => (12, 1),
        9..=22 => (8, 1),
        23..=47 | 67 | 87..=93 | 116 | 117 | 189 | 191 => (4, 1),
        118..=120 => (3, 1),
        48..=59 | 68 | 69 | 85 | 86 | 115 => (2, 1),
        60..=65 | 190 => (1, 1),
        70..=72 | 79..=81 => (8, 4),
        73..=78 | 82..=84 | 94..=99 => (16, 4),
        _ => return None,
    })
}

/// The pipes of the console the title believes it runs on.
pub fn pipes() -> Pipes {
    match crate::console() {
        Console::SeriesX => Pipes::SeriesX,
        Console::SeriesS => Pipes::SeriesS,
    }
}

/// The console's layout of `description`: 1D, 2D and 3D textures whose
/// layout field names a swizzle (0 the library's pick, 1 linear,
/// `0x100 | mode` that mode), laid out for the console's pipes; `None`
/// for buffers, other layout fields, or a shape the layouts refuse.
pub fn layout(description: &ResourceDescription) -> Option<Texture> {
    let dimension = match description.dimension {
        2 => Dimension::D1,
        3 => Dimension::D2,
        4 => Dimension::D3,
        _ => return None,
    };
    if !(description.layout <= 1 || description.layout & !0xFF == 0x100) {
        return None;
    }
    let desc = TextureDesc {
        dimension,
        width: u32::try_from(description.width).ok()?,
        height: description.height,
        depth_or_array: u32::from(description.depth_or_array),
        mips: u32::from(description.mips),
        format: description.format,
        samples: description.samples.max(1),
        layout: description.layout,
        flags: description.flags,
    };
    Texture::new(&desc, pipes()).ok()
}

/// The swizzle the layout field of `description` names, for logs and
/// tests.
pub fn swizzle(description: &ResourceDescription) -> Option<Swizzle> {
    let dimension = match description.dimension {
        2 => Dimension::D1,
        3 => Dimension::D2,
        4 => Dimension::D3,
        _ => return None,
    };
    if !(description.layout <= 1 || description.layout & !0xFF == 0x100) {
        return None;
    }
    swizzle_for(dimension, description.layout, description.flags)
}

/// The levels `description` counts: its own, or for 0 the whole chain
/// down to one texel, at most 64.
pub fn levels(description: &ResourceDescription) -> u32 {
    let volume = if description.dimension == TEXTURE_3D {
        u64::from(description.depth_or_array)
    } else {
        1
    };
    let longest = description
        .width
        .max(u64::from(description.height))
        .max(volume)
        .max(1);
    let full = 64 - longest.leading_zeros();
    match description.mips {
        0 => full.min(MOST_LEVELS),
        count => u32::from(count).min(MOST_LEVELS),
    }
}

/// The bytes `description` takes without a console layout: a buffer's
/// width, or a texture's levels' elements, slices and samples; `None`
/// for an unknown format or no bytes.
fn linear_bytes(description: &ResourceDescription) -> Option<u64> {
    if description.dimension == BUFFER {
        return (description.width > 0).then_some(description.width);
    }
    let (bytes, block) = element(description.format)?;
    let volume = description.dimension == TEXTURE_3D;
    let mut total = 0_u64;
    for level in 0..levels(description) {
        let width = (description.width >> level).max(1).div_ceil(block);
        let height = (u64::from(description.height) >> level)
            .max(1)
            .div_ceil(block);
        let depth = if volume {
            (u64::from(description.depth_or_array) >> level).max(1)
        } else {
            1
        };
        total = total.checked_add(
            width
                .checked_mul(height)?
                .checked_mul(depth)?
                .checked_mul(bytes)?,
        )?;
    }
    let slices = if volume {
        1
    } else {
        u64::from(description.depth_or_array.max(1))
    };
    let bytes = total
        .checked_mul(slices)?
        .checked_mul(u64::from(description.samples.max(1)))?;
    (bytes > 0).then_some(bytes)
}

/// The bytes and alignment `description` takes in title memory: with a
/// console layout, the layout's size rounded up to the larger of its
/// alignment and the description's; else the bytes rounded up to 64 KiB
/// at an alignment of at least 64 KiB, 4 MiB multisampled. `None` when it
/// has no size or the alignment is not a power of two.
pub fn footprint(description: &ResourceDescription) -> Option<(u64, u64)> {
    if let Some(texture) = layout(description) {
        let alignment = texture.alignment.max(description.alignment);
        return alignment
            .is_power_of_two()
            .then(|| (texture.size.next_multiple_of(alignment), alignment));
    }
    let bytes = linear_bytes(description)?;
    let least = if description.samples > 1 {
        SAMPLES_ALIGNMENT
    } else {
        SMALL_ALIGNMENT
    };
    let alignment = least.max(description.alignment);
    alignment
        .is_power_of_two()
        .then(|| (bytes.next_multiple_of(SMALL_ALIGNMENT), alignment))
}

/// The PC's format for a console format: the console's 16-bit depth with
/// stencil (118 to 120) has none, and the 24-bit ones stand in.
pub const fn pc_format(format: u32) -> u32 {
    match format {
        118 => 45,
        119 => 46,
        120 => 47,
        other => other,
    }
}

/// The format shaders read a depth format's depth in: R24 with X8 for the
/// 24-bit depth family, R32 float with X8X24 for the 32-bit with stencil,
/// R32 float and R16 unsigned for the others; any other format is its own.
pub const fn read_format(format: u32) -> u32 {
    match format {
        44 | 45 => 46,
        19 | 20 => 21,
        39 | 40 => 41,
        53 | 55 => 56,
        other => other,
    }
}

/// The linear format of an sRGB one, as unordered views need; any other
/// format is its own.
pub const fn linear(format: u32) -> u32 {
    match format {
        29 => 28,
        91 => 87,
        93 => 88,
        72 => 71,
        75 => 74,
        78 => 77,
        99 => 98,
        other => other,
    }
}

/// Whether `format` is typeless: a family's head, or one of the formats
/// that read one plane of a typeless depth format.
pub const fn typeless(format: u32) -> bool {
    matches!(
        format,
        1 | 5
            | 9
            | 15
            | 19
            | 21
            | 22
            | 23
            | 27
            | 33
            | 39
            | 44
            | 46
            | 47
            | 48
            | 53
            | 60
            | 70
            | 73
            | 76
            | 79
            | 82
            | 90
            | 92
            | 94
            | 97
    )
}

/// The first format of `format`'s typeless family; a format of no family
/// is its own.
pub const fn family(format: u32) -> u32 {
    match format {
        1..=4 => 1,
        5..=8 => 5,
        9..=14 => 9,
        15..=18 => 15,
        19..=22 => 19,
        23..=25 => 23,
        27..=32 => 27,
        33..=38 => 33,
        39..=43 => 39,
        44..=47 => 44,
        48..=52 => 48,
        53..=59 => 53,
        60..=64 => 60,
        70..=72 => 70,
        73..=75 => 73,
        76..=78 => 76,
        79..=81 => 79,
        82..=84 => 82,
        87 | 90 | 91 => 90,
        88 | 92 | 93 => 92,
        94..=96 => 94,
        97..=99 => 97,
        other => other,
    }
}
