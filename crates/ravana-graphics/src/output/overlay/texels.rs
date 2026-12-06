//! A drawn panel written as the back buffer's texels: the eight-bit and
//! ten-bit formats take the colours as they are, as the game's picture
//! holds display values there, the half-float format takes them made
//! linear; every texel opaque. A covered panel is written as red, green,
//! blue and cover bytes, its colour premultiplied, for the card to lay over
//! the picture. Rows are written front to back, each byte once, as upload
//! memory is slow to read and best filled in order.

use std::sync::LazyLock;

use super::paint::Picture;

/// `DXGI_FORMAT_R16G16B16A16_FLOAT`.
const RGBA_HALF: u32 = 10;

/// `DXGI_FORMAT_R10G10B10A2_UNORM`.
const RGB_TEN: u32 = 24;

/// `DXGI_FORMAT_R8G8B8A8_UNORM`.
const RGBA_EIGHT: u32 = 28;

/// `DXGI_FORMAT_B8G8R8A8_UNORM`.
const BGRA_EIGHT: u32 = 87;

/// How a back buffer's texel is laid out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Texel {
    /// Red, green, blue and alpha bytes.
    Rgba8,
    /// Blue, green, red and alpha bytes.
    Bgra8,
    /// Ten bits each of red, green and blue, two of alpha.
    Rgb10A2,
    /// Four half floats, linear.
    RgbaHalf,
}

impl Texel {
    /// The layout of back buffers of DXGI format `format`; none for one no
    /// panel is drawn in.
    pub(super) const fn of(format: u32) -> Option<Self> {
        match format {
            RGBA_EIGHT => Some(Self::Rgba8),
            BGRA_EIGHT => Some(Self::Bgra8),
            RGB_TEN => Some(Self::Rgb10A2),
            RGBA_HALF => Some(Self::RgbaHalf),
            _ => None,
        }
    }

    /// The bytes of one texel.
    pub(super) const fn bytes(self) -> u32 {
        match self {
            Self::RgbaHalf => 8,
            Self::Rgba8 | Self::Bgra8 | Self::Rgb10A2 => 4,
        }
    }
}

/// `value` of 0 to 1 as a half float, zero for none or less; values this
/// small and this large need neither subnormals nor infinities.
fn half(value: f32) -> u16 {
    if value.is_nan() || value <= 0.0 {
        return 0;
    }
    let bits = value.to_bits();
    let exponent = (bits >> 23) & 0xFF;
    let Some(exponent) = (exponent + 15)
        .checked_sub(127)
        .filter(|&exponent| exponent > 0)
    else {
        return 0;
    };
    let mantissa = (bits >> 13) & 0x3FF;
    u16::try_from((exponent.min(30) << 10) | mantissa).unwrap_or(0)
}

/// Each display byte made linear, as a half float.
static LINEAR: LazyLock<[u16; 256]> = LazyLock::new(|| {
    std::array::from_fn(|byte| {
        let value = f32::from(u8::try_from(byte).unwrap_or(u8::MAX)) / 255.0;
        let linear = if value <= 0.040_45 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        };
        half(linear)
    })
});

/// A byte as ten bits.
fn ten(byte: u8) -> u32 {
    (u32::from(byte) * 1023 + 127) / 255
}

/// Writes `picture` into `out` as `texel`s, its rows `pitch` bytes apart;
/// whatever of `out` is past the picture is left as it was.
pub(super) fn encode(picture: &Picture, texel: Texel, out: &mut [u8], pitch: usize) {
    let width = usize::try_from(picture.width).unwrap_or(0);
    if width == 0 || pitch == 0 {
        return;
    }
    let bytes = usize::try_from(texel.bytes()).unwrap_or(4);
    let linear = (texel == Texel::RgbaHalf).then(|| &*LINEAR);
    for (row, out_row) in picture
        .pixels
        .chunks_exact(width)
        .zip(out.chunks_mut(pitch))
    {
        for (&[red, green, blue], target) in row.iter().zip(out_row.chunks_exact_mut(bytes)) {
            match (texel, linear) {
                (Texel::Rgba8, _) => target.copy_from_slice(&[red, green, blue, u8::MAX]),
                (Texel::Bgra8, _) => target.copy_from_slice(&[blue, green, red, u8::MAX]),
                (Texel::Rgb10A2, _) => {
                    let packed = ten(red) | (ten(green) << 10) | (ten(blue) << 20) | (3 << 30);
                    target.copy_from_slice(&packed.to_le_bytes());
                }
                (Texel::RgbaHalf, Some(linear)) => {
                    let [r, g, b] =
                        [red, green, blue].map(|byte| linear[usize::from(byte)].to_le_bytes());
                    let one = half(1.0).to_le_bytes();
                    target.copy_from_slice(&[r[0], r[1], g[0], g[1], b[0], b[1], one[0], one[1]]);
                }
                (Texel::RgbaHalf, None) => {}
            }
        }
    }
}

/// Writes the covered `picture` into `out` as red, green, blue and cover
/// bytes, its colour premultiplied as it is kept, its rows `pitch` bytes
/// apart; whatever of `out` is past the picture is left as it was.
pub(super) fn encode_covered(picture: &Picture, out: &mut [u8], pitch: usize) {
    let width = usize::try_from(picture.width).unwrap_or(0);
    if width == 0 || pitch == 0 {
        return;
    }
    let rows = picture
        .pixels
        .chunks_exact(width)
        .zip(picture.alpha.chunks_exact(width));
    for ((row, covers), out_row) in rows.zip(out.chunks_mut(pitch)) {
        for ((&[red, green, blue], &cover), target) in
            row.iter().zip(covers).zip(out_row.as_chunks_mut::<4>().0)
        {
            *target = [red, green, blue, cover];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Texel, encode, encode_covered, half};
    use crate::output::overlay::paint::Picture;

    /// Back buffer formats map to their layouts, others to none.
    #[test]
    fn knows_back_buffer_formats() {
        assert_eq!(Texel::of(28), Some(Texel::Rgba8));
        assert_eq!(Texel::of(87), Some(Texel::Bgra8));
        assert_eq!(Texel::of(24), Some(Texel::Rgb10A2));
        assert_eq!(Texel::of(10), Some(Texel::RgbaHalf));
        assert_eq!(Texel::of(2), None);
        assert_eq!(Texel::RgbaHalf.bytes(), 8);
    }

    /// Halves of one, a half, zero and a small value.
    #[test]
    fn makes_halves() {
        assert_eq!(half(1.0), 0x3C00);
        assert_eq!(half(0.5), 0x3800);
        assert_eq!(half(0.0), 0);
        assert_eq!(half(-1.0), 0);
        assert_eq!(half(f32::NAN), 0);
        assert_eq!(half(0.25), 0x3400);
    }

    /// A two-pixel picture in each layout, rows a pitch apart and the
    /// bytes past each row left alone.
    #[test]
    fn encodes_each_layout() {
        let picture = Picture {
            width: 2,
            height: 1,
            pixels: vec![[255, 0, 0], [0, 0, 255]],
            alpha: Vec::new(),
        };
        let mut out = [0xEE_u8; 12];
        encode(&picture, Texel::Rgba8, &mut out, 12);
        assert_eq!(out[..8], [255, 0, 0, 255, 0, 0, 255, 255]);
        assert_eq!(out[8..], [0xEE; 4]);
        encode(&picture, Texel::Bgra8, &mut out, 12);
        assert_eq!(out[..8], [0, 0, 255, 255, 255, 0, 0, 255]);
        encode(&picture, Texel::Rgb10A2, &mut out, 12);
        assert_eq!(
            u32::from_le_bytes([out[0], out[1], out[2], out[3]]),
            1023 | (3 << 30)
        );
        assert_eq!(
            u32::from_le_bytes([out[4], out[5], out[6], out[7]]),
            (1023 << 20) | (3 << 30)
        );
        let mut wide = [0_u8; 16];
        encode(&picture, Texel::RgbaHalf, &mut wide, 16);
        let channel = |at: usize| u16::from_le_bytes([wide[at], wide[at + 1]]);
        assert_eq!(
            [channel(0), channel(2), channel(4), channel(6)],
            [0x3C00, 0, 0, 0x3C00]
        );
        assert_eq!(channel(12), 0x3C00);
    }

    /// A covered picture is written as its colour, premultiplied as kept,
    /// and its cover, rows a pitch apart and the bytes past each row left
    /// alone.
    #[test]
    fn encodes_covered_pictures() {
        let picture = Picture {
            width: 2,
            height: 2,
            pixels: vec![[200, 100, 50], [64, 32, 16], [0, 0, 0], [9, 8, 7]],
            alpha: vec![255, 128, 0, 10],
        };
        let mut out = [0xEE_u8; 24];
        encode_covered(&picture, &mut out, 12);
        assert_eq!(out[..8], [200, 100, 50, 255, 64, 32, 16, 128]);
        assert_eq!(out[8..12], [0xEE; 4]);
        assert_eq!(out[12..20], [0, 0, 0, 0, 9, 8, 7, 10]);
    }
}
