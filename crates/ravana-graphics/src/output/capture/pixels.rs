//! A kept frame's pixels as 8-bit red, green and blue, read from the
//! formats the title's pictures and the swap chain's buffers come in, and
//! the PNG file they are written as, and the raw values of textures in
//! single-channel and depth formats as text.

use std::fmt::Write as _;

use ravana_programs::emit::binding::HALF_TOP;

use super::Frame;

/// The pixels of `frame` as 8-bit red, green and blue, for the formats
/// read here; `None` for others.
pub(super) fn rgb(frame: &Frame) -> Option<Vec<u8>> {
    let pixels = &frame.pixels;
    let out = match frame.format {
        27..=29 => pixels
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[1], p[2]])
            .collect(),
        87 | 88 | 90 | 91 => pixels
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|p| [p[2], p[1], p[0]])
            .collect(),
        23..=25 => pixels
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|p| {
                let word = u32::from_le_bytes([p[0], p[1], p[2], p[3]]);
                [0, 10, 20].map(|shift| eight((word >> shift) & 0x3FF, 1023.0))
            })
            .collect(),
        9 | 10 => pixels
            .as_chunks::<8>()
            .0
            .iter()
            .flat_map(|p| {
                [0, 2, 4].map(|at| {
                    let bits = u32::from(u16::from_le_bytes([p[at], p[at + 1]]));
                    unit(
                        small_float(bits & 0x7FFF, 10)
                            * if bits & 0x8000 == 0 { 1.0 } else { -1.0 },
                    )
                })
            })
            .collect(),
        40 | 41 | 20 => pixels
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|p| [unit(f32::from_le_bytes(*p)); 3])
            .collect(),
        44..=46 => pixels
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|p| {
                let word = u32::from_le_bytes(*p) & 0x00FF_FFFF;
                [eight(word >> 14, 1023.0); 3]
            })
            .collect(),
        55 | 56 => pixels
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|p| [eight(u32::from(u16::from_le_bytes(*p)) >> 6, 1023.0); 3])
            .collect(),
        61 => pixels.iter().flat_map(|&p| [p; 3]).collect(),
        2 | 16 | 34 | 42 | 54 | 67 => {
            let size = frame.row_bytes / usize::try_from(frame.width.max(1)).ok()?;
            pixels
                .chunks_exact(size.max(1))
                .map(|bytes| texel(frame.format, bytes))
                .collect::<Option<Vec<_>>>()?
                .into_iter()
                .flat_map(|([red, green, blue, _], channels)| {
                    if channels == 1 {
                        [red; 3]
                    } else {
                        [red, green, blue]
                    }
                    .map(unit)
                })
                .collect()
        }
        26 => pixels
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|p| {
                let word = u32::from_le_bytes([p[0], p[1], p[2], p[3]]);
                [
                    unit(small_float(word & 0x7FF, 6)),
                    unit(small_float((word >> 11) & 0x7FF, 6)),
                    unit(small_float(word >> 22, 5)),
                ]
            })
            .collect(),
        _ => return None,
    };
    Some(out)
}

/// `value` out of `most` as an 8-bit level.
#[expect(clippy::cast_precision_loss, reason = "levels are at most 10 bits")]
fn eight(value: u32, most: f32) -> u8 {
    unit(value as f32 / most)
}

/// `value`, clamped to [0, 1], as an 8-bit level.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the value is clamped to [0, 255.5] first"
)]
fn unit(value: f32) -> u8 {
    (value.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

/// The value of an unsigned float with a 5-bit exponent and a mantissa of
/// `mantissa` bits; infinities and NaNs read as 1.
#[expect(clippy::cast_precision_loss, reason = "mantissas are at most 10 bits")]
pub(super) fn small_float(bits: u32, mantissa: u32) -> f32 {
    let exponent = bits >> mantissa;
    let fraction = (bits & ((1 << mantissa) - 1)) as f32 / (1_u32 << mantissa) as f32;
    match exponent {
        0 => fraction * 2.0_f32.powi(-14),
        31 => 1.0,
        _ => (1.0 + fraction) * 2.0_f32.powi(exponent.cast_signed() - 15),
    }
}

/// The value of an unsigned float with a 5-bit exponent and a mantissa of
/// `mantissa` bits, infinities and NaNs kept.
fn unsigned_float(bits: u32, mantissa: u32) -> f32 {
    if bits >> mantissa == 31 {
        return if bits & ((1 << mantissa) - 1) == 0 {
            f32::INFINITY
        } else {
            f32::NAN
        };
    }
    small_float(bits, mantissa)
}

/// The value of 16-bit float `bits`, infinities and NaNs kept.
pub(super) fn half_float(bits: u16) -> f32 {
    let magnitude = unsigned_float(u32::from(bits & 0x7FFF), 10);
    if bits & 0x8000 == 0 {
        magnitude
    } else {
        -magnitude
    }
}

/// One texel `bytes` of PC format `format` as floats, with how many
/// channels it has: the float formats, 8-bit levels, and 32-bit unsigned
/// words read as shared-exponent colour, which is what the title packs
/// into the colour textures it writes that way for later passes to
/// sample. `None` for other formats.
pub(super) fn texel(format: u32, bytes: &[u8]) -> Option<([f32; 4], usize)> {
    let word = |at: usize| {
        bytes
            .get(at..at + 4)
            .and_then(|part| <[u8; 4]>::try_from(part).ok())
            .map(u32::from_le_bytes)
    };
    let float = |at: usize| word(at).map(f32::from_bits);
    let half = |at: usize| {
        bytes
            .get(at..at + 2)
            .and_then(|part| <[u8; 2]>::try_from(part).ok())
            .map(|part| half_float(u16::from_le_bytes(part)))
    };
    Some(match format {
        2 => ([float(0)?, float(4)?, float(8)?, float(12)?], 4),
        10 => ([half(0)?, half(2)?, half(4)?, half(6)?], 4),
        16 => ([float(0)?, float(4)?, 0.0, 0.0], 2),
        34 => ([half(0)?, half(2)?, 0.0, 0.0], 2),
        41 => ([float(0)?, 0.0, 0.0, 0.0], 1),
        61 => ([f32::from(*bytes.first()?) / 255.0, 0.0, 0.0, 0.0], 1),
        60 | 62 => ([f32::from(*bytes.first()?), 0.0, 0.0, 0.0], 1),
        53 | 57 => {
            let step = <[u8; 2]>::try_from(bytes.get(..2)?).ok()?;
            ([f32::from(u16::from_le_bytes(step)), 0.0, 0.0, 0.0], 1)
        }
        24 => {
            let packed = word(0)?;
            let level = |shift: u32, bits: u32| {
                f32::from(u16::try_from((packed >> shift) & ((1 << bits) - 1)).unwrap_or_default())
                    / f32::from(u16::try_from((1 << bits) - 1).unwrap_or(1))
            };
            (
                [level(0, 10), level(10, 10), level(20, 10), level(30, 2)],
                4,
            )
        }
        28 | 29 => {
            let [red, green, blue, alpha] = <[u8; 4]>::try_from(bytes.get(..4)?).ok()?;
            (
                [red, green, blue, alpha].map(|level| f32::from(level) / 255.0),
                4,
            )
        }
        54 => ([half(0)?, 0.0, 0.0, 0.0], 1),
        26 => {
            let packed = word(0)?;
            (
                [
                    unsigned_float(packed & 0x7FF, 6),
                    unsigned_float((packed >> 11) & 0x7FF, 6),
                    unsigned_float(packed >> 22, 5),
                    0.0,
                ],
                3,
            )
        }
        42 | 67 => {
            let packed = word(0)?;
            let scale = 2.0_f32.powi((packed >> 27).cast_signed() - 24);
            let channel = |shift: u32| {
                f32::from(u16::try_from((packed >> shift) & 0x1FF).unwrap_or_default()) * scale
            };
            ([channel(0), channel(9), channel(18), 0.0], 3)
        }
        _ => return None,
    })
}

/// `value` when it is finite, else 0.
const fn finite(value: f32) -> f32 {
    if value.is_finite() { value } else { 0.0 }
}

/// The values at shares `low` and `high` of the way through `values`
/// sorted, finite ones only, from a sample of at most 65,536 of them; a
/// few bright values then do not leave the rest black.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "shares are within [0, 1] and samples far below 2^24"
)]
fn bounds(values: impl Iterator<Item = f32>, (low, high): (f32, f32)) -> (f32, f32) {
    let all: Vec<f32> = values.map(finite).collect();
    let step = (all.len() / 65_536).max(1);
    let mut sample: Vec<f32> = all.iter().step_by(step).copied().collect();
    sample.sort_by(f32::total_cmp);
    let at = |share: f32| {
        let last = sample.len().saturating_sub(1);
        sample
            .get(((last as f32) * share).round() as usize)
            .copied()
            .unwrap_or(0.0)
    };
    (at(low), at(high))
}

/// `values` as grey 8-bit pixels over their range, from the 0.5th to the
/// 99.5th hundredth of the finite ones.
fn over_range(values: &[f32]) -> Vec<u8> {
    let (low, high) = bounds(values.iter().copied(), (0.005, 0.995));
    let span = (high - low).max(f32::MIN_POSITIVE);
    values
        .iter()
        .flat_map(|&value| [unit((finite(value) - low) / span); 3])
        .collect()
}

/// The pixels of `frame`, a texture a kept frame drew, as 8-bit red,
/// green and blue scaled to show what it holds: depth and other single
/// values over their range, colours over the 99.5th hundredth of their
/// finite channels,
/// infinities and NaNs as zero; `None` for formats read neither here nor
/// by [`texel`].
#[expect(
    clippy::cast_precision_loss,
    reason = "24-bit depth values are exact in an f32"
)]
pub(super) fn scaled(frame: &Frame) -> Option<Vec<u8>> {
    if matches!(frame.format, 44..=46) {
        let depths: Vec<f32> = frame
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .map(|bytes| (u32::from_le_bytes(*bytes) & 0x00FF_FFFF) as f32)
            .collect();
        return Some(over_range(&depths));
    }
    let size = frame.row_bytes / usize::try_from(frame.width.max(1)).ok()?;
    let texels = frame
        .pixels
        .chunks_exact(size.max(1))
        .map(|bytes| texel(frame.format, bytes))
        .collect::<Option<Vec<_>>>()?;
    if texels.first().is_some_and(|(_, channels)| *channels == 1) {
        let values: Vec<f32> = texels.iter().map(|(texel, _)| texel[0]).collect();
        return Some(over_range(&values));
    }
    let (_, high) = bounds(
        texels
            .iter()
            .flat_map(|(texel, _)| texel[..3].iter().copied()),
        (0.0, 0.995),
    );
    let scale = if high > 0.0 { 1.0 / high } else { 1.0 };
    Some(
        texels
            .iter()
            .flat_map(|([red, green, blue, _], channels)| {
                let blue = if *channels == 2 { 0.0 } else { *blue };
                [*red, *green, blue].map(|value| unit(finite(value) * scale))
            })
            .collect(),
    )
}

/// What the texels of a texture a kept frame drew hold, counted.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Texels {
    /// Texels holding a NaN in a channel.
    pub nan: u64,
    /// Texels holding an infinity and no NaN.
    pub inf: u64,
    /// Finite texels of a colour format of 16-bit or smaller floats whose
    /// largest red, green or blue is at the top of 16-bit floats
    /// ([`HALF_TOP`]) or past it: values no lit surface has, where an
    /// infinity was cut to the largest finite value.
    pub top: u64,
    /// All its texels.
    pub all: u64,
}

/// Whether `format` is a colour format of 16-bit or smaller floats, whose
/// largest finite value is about [`HALF_TOP`]: four, two or one half
/// floats, or the packed 11, 11 and 10-bit floats.
const fn half_colour(format: u32) -> bool {
    matches!(format, 10 | 26 | 34 | 54)
}

/// The texels of `frame`, a texture a kept frame drew, holding a NaN in a
/// channel, those holding an infinity and no NaN, those at the top of
/// 16-bit floats in a colour format of them, and all its texels, for
/// formats [`texel`] reads; `None` for others.
pub(super) fn non_finite(frame: &Frame) -> Option<Texels> {
    let size = frame.row_bytes / usize::try_from(frame.width.max(1)).ok()?;
    let half = half_colour(frame.format);
    let mut counts = Texels::default();
    for bytes in frame.pixels.chunks_exact(size.max(1)) {
        let (values, channels) = texel(frame.format, bytes)?;
        let held = values.get(..channels).unwrap_or(&values);
        counts.all += 1;
        if held.iter().any(|value| value.is_nan()) {
            counts.nan += 1;
        } else if held.iter().any(|value| value.is_infinite()) {
            counts.inf += 1;
        } else if half && held.iter().take(3).any(|value| *value >= HALF_TOP) {
            counts.top += 1;
        }
    }
    Some(counts)
}

/// The texels a texture may have for its raw values to be written texel
/// by texel as well as tallied.
const FEW_TEXELS: usize = 4096;

/// The distinct raw values a tally names at most, the commonest first.
const MOST_TALLIED: usize = 32;

/// The bytes of one texel of `format` whose first channel is read raw: an
/// 8-bit, 16-bit or 32-bit single channel, a 24-bit depth with its
/// stencil, or a 32-bit depth with its; none for any other format.
const fn raw_bytes(format: u32) -> Option<usize> {
    match format {
        60..=65 => Some(1),
        53..=59 => Some(2),
        39..=47 => Some(4),
        19..=22 => Some(8),
        _ => None,
    }
}

/// The raw first channel of the texel `bytes` of `format`: an integer as
/// it is stored, a 24-bit depth without its stencil, a 32-bit float by its
/// bits.
fn raw_value(format: u32, bytes: &[u8]) -> u32 {
    match bytes {
        [one] => u32::from(*one),
        [low, high] => u32::from(u16::from_le_bytes([*low, *high])),
        [a, b, c, d, ..] if (44..=47).contains(&format) => {
            u32::from_le_bytes([*a, *b, *c, *d]) & 0x00FF_FFFF
        }
        [a, b, c, d, ..] => u32::from_le_bytes([*a, *b, *c, *d]),
        [] | [_, _, _] => 0,
    }
}

/// The raw values of `frame`'s first channel as text, where its format is
/// one [`raw_bytes`] reads: a tally of the 32 commonest distinct values
/// with their counts, then for a texture of 4,096 texels or fewer every
/// texel in hexadecimal, row by row; none for another format.
pub(super) fn raw_values(frame: &Frame) -> Option<String> {
    let size = raw_bytes(frame.format)?;
    let (width, height) = (
        usize::try_from(frame.width).ok()?,
        usize::try_from(frame.height).ok()?,
    );
    let rows: Vec<Vec<u32>> = (0..height)
        .map(|row| {
            let start = row * frame.row_bytes;
            frame
                .pixels
                .get(start..start + width * size)
                .unwrap_or_default()
                .chunks_exact(size)
                .map(|bytes| raw_value(frame.format, bytes))
                .collect()
        })
        .collect();
    let mut tally: std::collections::HashMap<u32, u64> = std::collections::HashMap::new();
    for &value in rows.iter().flatten() {
        *tally.entry(value).or_default() += 1;
    }
    let mut common: Vec<(u32, u64)> = tally.into_iter().collect();
    common.sort_unstable_by(|left, right| right.1.cmp(&left.1).then(left.0.cmp(&right.0)));
    let mut text = format!(
        "format {} {}x{}, {} distinct values\n",
        frame.format,
        width,
        height,
        common.len()
    );
    for (value, count) in common.iter().take(MOST_TALLIED) {
        let _ = writeln!(text, "{value:#x} {count}");
    }
    if width * height <= FEW_TEXELS {
        for row in &rows {
            let line: Vec<String> = row.iter().map(|value| format!("{value:x}")).collect();
            text.push_str(&line.join(" "));
            text.push('\n');
        }
    }
    Some(text)
}

/// A PNG file of `width` by `height` pixels of 8-bit red, green and blue.
pub(crate) fn png(width: u32, height: u32, rgb: &[u8]) -> Vec<u8> {
    let row = usize::try_from(width).unwrap_or(0) * 3;
    let mut raw = Vec::with_capacity((row + 1) * usize::try_from(height).unwrap_or(0));
    for line in rgb.chunks_exact(row.max(1)) {
        raw.push(0);
        raw.extend_from_slice(line);
    }
    let mut packed = vec![0; zlib_rs::compress_bound(raw.len())];
    let (stream, _) = zlib_rs::compress_slice(&mut packed, &raw, zlib_rs::DeflateConfig::new(6));
    let mut header = Vec::with_capacity(13);
    header.extend_from_slice(&width.to_be_bytes());
    header.extend_from_slice(&height.to_be_bytes());
    header.extend_from_slice(&[8, 2, 0, 0, 0]);
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    chunk(&mut out, *b"IHDR", &header);
    chunk(&mut out, *b"IDAT", stream);
    chunk(&mut out, *b"IEND", &[]);
    out
}

/// Appends to `out` the PNG chunk `kind` holding `data`.
fn chunk(out: &mut Vec<u8>, kind: [u8; 4], data: &[u8]) {
    out.extend_from_slice(&u32::try_from(data.len()).unwrap_or(0).to_be_bytes());
    out.extend_from_slice(&kind);
    out.extend_from_slice(data);
    let crc = zlib_rs::crc32::crc32(zlib_rs::crc32::crc32(0, &kind), data);
    out.extend_from_slice(&crc.to_be_bytes());
}
