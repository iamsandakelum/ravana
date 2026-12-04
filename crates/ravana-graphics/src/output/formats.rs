//! The formats a picture is shown in (spec 04 3.11.4): the four
//! back-buffer formats the flip model takes, the family each texture
//! format is shown through, and the format a plane is read in when it is
//! drawn rather than copied.

/// `R16G16B16A16_FLOAT`.
pub const HALF_FLOATS: u32 = 10;

/// `R10G10B10A2_UNORM`.
pub const TEN_BITS: u32 = 24;

/// `R8G8B8A8_UNORM`.
pub const BYTES: u32 = 28;

/// `B8G8R8A8_UNORM`.
pub const BYTES_REVERSED: u32 = 87;

/// A two-dimensional texture, as a resource's dimension names it.
const TEXTURE_2D: u32 = 3;

/// The resource flag refusing shader views.
const DENY_SHADER_RESOURCE: u32 = 0x8;

/// The formats kept as they are for a plane's view.
const VIEWED_AS_THEY_ARE: [u32; 11] = [10, 11, 13, 24, 26, 28, 29, 31, 67, 87, 91];

/// The back-buffer format a texture of `format` is shown through; none for
/// a format the flip model cannot show.
pub const fn swap_family(format: u32) -> Option<u32> {
    match format {
        27..=32 => Some(BYTES),
        87 | 90 | 91 => Some(BYTES_REVERSED),
        23..=25 => Some(TEN_BITS),
        9..=14 => Some(HALF_FLOATS),
        _ => None,
    }
}

/// The back-buffer format of a present: bytes when two planes are drawn
/// together, else the base's family; none when the base cannot be shown.
pub const fn swap_format(base: u32, two_planes: bool) -> Option<u32> {
    if two_planes {
        Some(BYTES)
    } else {
        swap_family(base)
    }
}

/// What the composer needs to know of a plane's texture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Plane {
    /// The resource dimension.
    pub dimension: u32,
    /// Array slices (or depth).
    pub slices: u16,
    /// Samples a pixel.
    pub samples: u32,
    /// The resource flags.
    pub flags: u32,
    /// Its format.
    pub format: u32,
}

/// The format a plane is read in when it is drawn: two-dimensional, one
/// slice, one sample and readable by shaders, a typeless format taking its
/// display type; none for any other plane.
pub fn view_format(plane: &Plane) -> Option<u32> {
    let drawable = plane.dimension == TEXTURE_2D
        && plane.slices == 1
        && plane.samples == 1
        && plane.flags & DENY_SHADER_RESOURCE == 0;
    if !drawable {
        return None;
    }
    match plane.format {
        9 => Some(HALF_FLOATS),
        23 => Some(TEN_BITS),
        27 => Some(BYTES),
        90 => Some(BYTES_REVERSED),
        format if VIEWED_AS_THEY_ARE.contains(&format) => Some(format),
        _ => None,
    }
}
