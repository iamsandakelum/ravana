//! Ravana's logo as pixels: its PNG decoded to the opacity of each pixel,
//! then scaled once to the size it is drawn at, each pixel there holding
//! the share of it the logo's ink covers, worked out exactly from the area
//! of every source pixel inside it.

use std::fmt;

use zlib_rs::{InflateConfig, ReturnCode, decompress_slice};

/// The logo: white ink on a transparent ground.
pub(super) const LOGO: &[u8] = include_bytes!("logo.png");

/// The signature every PNG starts with.
const SIGNATURE: [u8; 8] = *b"\x89PNG\r\n\x1a\n";

/// The most pixels a picture may have.
const MOST_PIXELS: u64 = 1 << 24;

/// Why a picture cannot be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ArtError {
    /// Not a PNG, or cut short.
    Truncated,
    /// A chunk's checksum does not match its bytes.
    Checksum,
    /// A kind of PNG Ravana does not read.
    Unsupported,
    /// Its pixels do not inflate or unfilter.
    Corrupt,
    /// A pixel that shows is not white.
    NotWhite,
    /// Larger than [`MOST_PIXELS`].
    TooLarge,
}

impl fmt::Display for ArtError {
    /// What went wrong, in words.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Truncated => "the picture is cut short",
            Self::Checksum => "a chunk of the picture fails its checksum",
            Self::Unsupported => "the picture is of a kind Ravana does not read",
            Self::Corrupt => "the picture's pixels do not decode",
            Self::NotWhite => "a pixel of the picture that shows is not white",
            Self::TooLarge => "the picture is too large",
        })
    }
}

/// A PNG's header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Header {
    /// Width in pixels.
    pub(super) width: u32,
    /// Height in pixels.
    pub(super) height: u32,
    /// Bits of each sample, or of each palette index.
    depth: u8,
    /// The colour type.
    colour: u8,
}

impl Header {
    /// Samples a pixel has.
    const fn samples(self) -> u32 {
        match self.colour {
            4 => 2,
            6 => 4,
            _ => 1,
        }
    }

    /// Bytes of one row, without its filter byte.
    fn stride(self) -> usize {
        let bits = u64::from(self.width) * u64::from(self.samples()) * u64::from(self.depth);
        usize::try_from(bits.div_ceil(8)).unwrap_or(usize::MAX)
    }

    /// Bytes of a whole pixel, at least one, as the filters step.
    fn step(self) -> usize {
        usize::try_from((self.samples() * u32::from(self.depth)).div_ceil(8)).unwrap_or(1)
    }
}

/// Each pixel's opacity, from 0 for none to 255 for full, row by row.
#[derive(Debug)]
pub(super) struct Alpha {
    /// Width in pixels.
    pub(super) width: u32,
    /// Height in pixels.
    pub(super) height: u32,
    /// The pixels.
    pub(super) pixels: Vec<u8>,
}

/// How much of each pixel ink covers, from 0 for none to 255 for all of
/// it, row by row.
#[derive(Debug)]
pub(super) struct Coverage {
    /// Width in pixels.
    pub(super) width: u32,
    /// Height in pixels.
    pub(super) height: u32,
    /// The pixels.
    pub(super) pixels: Vec<u8>,
}

/// The chunks of a PNG that matter here.
#[derive(Debug, Default)]
struct Chunks<'a> {
    /// The header's bytes.
    header: Option<&'a [u8]>,
    /// The palette.
    palette: &'a [u8],
    /// The palette's opacities.
    opacity: &'a [u8],
    /// The image data, in pieces.
    data: Vec<&'a [u8]>,
}

/// A big-endian `u32` at `at` in `bytes`.
fn word(bytes: &[u8], at: usize) -> Result<u32, ArtError> {
    let piece = bytes
        .get(at..at + 4)
        .and_then(|piece| <[u8; 4]>::try_from(piece).ok())
        .ok_or(ArtError::Truncated)?;
    Ok(u32::from_be_bytes(piece))
}

/// Splits `png` into its chunks, checking every checksum, up to its end.
fn chunks(png: &[u8]) -> Result<Chunks<'_>, ArtError> {
    if png.get(..8) != Some(SIGNATURE.as_slice()) {
        return Err(ArtError::Truncated);
    }
    let mut found = Chunks::default();
    let mut at = 8_usize;
    loop {
        let length = usize::try_from(word(png, at)?).map_err(|_| ArtError::Truncated)?;
        let kind = png.get(at + 4..at + 8).ok_or(ArtError::Truncated)?;
        let body = png
            .get(at + 8..at + 8 + length)
            .ok_or(ArtError::Truncated)?;
        let stored = word(png, at + 8 + length)?;
        let crc = zlib_rs::crc32::crc32(zlib_rs::crc32::crc32(0, kind), body);
        if crc != stored {
            return Err(ArtError::Checksum);
        }
        match kind {
            b"IHDR" => found.header = Some(body),
            b"PLTE" => found.palette = body,
            b"tRNS" => found.opacity = body,
            b"IDAT" => found.data.push(body),
            b"IEND" => return Ok(found),
            _ if kind.first().is_some_and(|first| first & 0x20 == 0) => {
                return Err(ArtError::Unsupported);
            }
            _ => {}
        }
        at += 12 + length;
    }
}

/// The header of `png`.
///
/// # Errors
///
/// Returns why when the header does not read or describes a PNG Ravana
/// does not decode: interlaced, or of a colour type and depth other than
/// palette at 1, 2, 4 or 8 bits, or grey or colour with alpha at 8.
pub(super) fn header(png: &[u8]) -> Result<Header, ArtError> {
    let body = chunks(png)?.header.ok_or(ArtError::Truncated)?;
    read_header(body)
}

/// The header in `body`, an `IHDR` chunk's bytes.
fn read_header(body: &[u8]) -> Result<Header, ArtError> {
    let [depth, colour, compression, filter, interlace] =
        <[u8; 5]>::try_from(body.get(8..13).ok_or(ArtError::Truncated)?)
            .map_err(|_| ArtError::Truncated)?;
    let header = Header {
        width: word(body, 0)?,
        height: word(body, 4)?,
        depth,
        colour,
    };
    let readable = matches!((colour, depth), (3, 1 | 2 | 4 | 8) | (4 | 6, 8));
    if !readable || compression != 0 || filter != 0 || interlace != 0 {
        return Err(ArtError::Unsupported);
    }
    if header.width == 0 || header.height == 0 {
        return Err(ArtError::Corrupt);
    }
    if u64::from(header.width) * u64::from(header.height) > MOST_PIXELS {
        return Err(ArtError::TooLarge);
    }
    Ok(header)
}

/// The opacity of every pixel of `png`.
///
/// # Errors
///
/// Returns why when it is not a PNG [`header`] reads, a checksum fails, its
/// data does not decode, or a pixel that shows is not white.
pub(super) fn decode(png: &[u8]) -> Result<Alpha, ArtError> {
    let found = chunks(png)?;
    let header = read_header(found.header.ok_or(ArtError::Truncated)?)?;
    let stride = header.stride();
    let rows = usize::try_from(header.height).map_err(|_| ArtError::TooLarge)?;
    let mut raw = inflate(&found.data, (stride + 1) * rows)?;
    unfilter(&mut raw, stride, header.step())?;
    opacity(&raw, header, &found)
}

/// The image data `pieces` inflated, which must make exactly `size` bytes.
fn inflate(pieces: &[&[u8]], size: usize) -> Result<Vec<u8>, ArtError> {
    let packed = pieces.concat();
    let mut raw = vec![0_u8; size];
    let (written, code) = decompress_slice(&mut raw, &packed, InflateConfig::default());
    let length = written.len();
    match code {
        ReturnCode::Ok | ReturnCode::StreamEnd if length == size => Ok(raw),
        _ => Err(ArtError::Corrupt),
    }
}

/// Undoes each row's filter in `raw`, rows of a filter byte and `stride`
/// bytes, pixels `step` bytes apart.
fn unfilter(raw: &mut [u8], stride: usize, step: usize) -> Result<(), ArtError> {
    let line = stride + 1;
    for start in (0..raw.len()).step_by(line) {
        let (done, rest) = raw.split_at_mut(start);
        let above = done.len().checked_sub(line).map(|at| &done[at + 1..]);
        let (filter, row) = rest
            .get_mut(..line)
            .and_then(<[u8]>::split_first_mut)
            .ok_or(ArtError::Corrupt)?;
        unfilter_row(*filter, row, above, step)?;
    }
    Ok(())
}

/// Undoes `filter` on `row`, with `above` the row before it, already
/// undone, or `None` for the first.
fn unfilter_row(
    filter: u8,
    row: &mut [u8],
    above: Option<&[u8]>,
    step: usize,
) -> Result<(), ArtError> {
    let up = |index: usize| {
        above
            .and_then(|above| above.get(index))
            .copied()
            .unwrap_or(0)
    };
    for index in 0..row.len() {
        let left = index.checked_sub(step).map_or(0, |at| row[at]);
        let corner = index.checked_sub(step).map_or(0, up);
        let predicted = match filter {
            0 => 0,
            1 => left,
            2 => up(index),
            3 => u8::try_from(u16::midpoint(u16::from(left), u16::from(up(index)))).unwrap_or(0),
            4 => paeth(left, up(index), corner),
            _ => return Err(ArtError::Corrupt),
        };
        row[index] = row[index].wrapping_add(predicted);
    }
    Ok(())
}

/// The Paeth predictor: of `left`, `up` and `corner`, the nearest to
/// `left + up - corner`.
fn paeth(left: u8, up: u8, corner: u8) -> u8 {
    let estimate = i16::from(left) + i16::from(up) - i16::from(corner);
    let distance = |value: u8| (estimate - i16::from(value)).abs();
    if distance(left) <= distance(up) && distance(left) <= distance(corner) {
        left
    } else if distance(up) <= distance(corner) {
        up
    } else {
        corner
    }
}

/// The opacity of each pixel of the unfiltered rows `raw` of a PNG of
/// `header` and `found` chunks, refusing a pixel that shows and is not
/// white.
fn opacity(raw: &[u8], header: Header, found: &Chunks<'_>) -> Result<Alpha, ArtError> {
    let width = usize::try_from(header.width).map_err(|_| ArtError::TooLarge)?;
    let line = header.stride() + 1;
    let palette = palette(found)?;
    let mut pixels = Vec::with_capacity(width * raw.len() / line);
    for row in raw.chunks_exact(line) {
        let row = row.get(1..).unwrap_or_default();
        for x in 0..width {
            let (shade, alpha) = match header.colour {
                3 => {
                    let index = usize::from(sample(row, x, header.depth));
                    *palette.get(index).ok_or(ArtError::Corrupt)?
                }
                4 => (u32::from(row[x * 2]) * 0x0001_0101, row[x * 2 + 1]),
                _ => {
                    let [red, green, blue, alpha] = <[u8; 4]>::try_from(&row[x * 4..x * 4 + 4])
                        .map_err(|_| ArtError::Corrupt)?;
                    (u32::from_be_bytes([0, red, green, blue]), alpha)
                }
            };
            if alpha != 0 && shade != 0x00FF_FFFF {
                return Err(ArtError::NotWhite);
            }
            pixels.push(alpha);
        }
    }
    Ok(Alpha {
        width: header.width,
        height: header.height,
        pixels,
    })
}

/// Pixel `x` of a row of `depth`-bit samples, as the PNG packs them.
fn sample(row: &[u8], x: usize, depth: u8) -> u8 {
    let per = 8 / usize::from(depth.max(1));
    let byte = row.get(x / per).copied().unwrap_or(0);
    let shift = 8 - usize::from(depth) * (x % per + 1);
    (byte >> shift) & (0xFF_u8 >> (8 - depth))
}

/// The palette's entries: colour as `0x00RRGGBB`, and opacity.
fn palette(found: &Chunks<'_>) -> Result<Vec<(u32, u8)>, ArtError> {
    if !found.palette.len().is_multiple_of(3) || found.opacity.len() * 3 > found.palette.len() {
        return Err(ArtError::Corrupt);
    }
    Ok(found
        .palette
        .as_chunks::<3>()
        .0
        .iter()
        .enumerate()
        .map(|(index, &[red, green, blue])| {
            let colour = u32::from_be_bytes([0, red, green, blue]);
            (colour, found.opacity.get(index).copied().unwrap_or(0xFF))
        })
        .collect())
}

/// The span of each source column across output columns, in units of
/// `1 / output` of a source pixel: source column `x` covers
/// `[x * output, (x + 1) * output)` and output column `i` covers
/// `[i * source, (i + 1) * source)`. For each source column, the output
/// columns it reaches and by how many units, flattened, with where each
/// source column's entries start.
fn spans(source: u32, output: u32) -> (Vec<u32>, Vec<(u32, u32)>) {
    let (source, output) = (u64::from(source), u64::from(output));
    let mut starts = Vec::with_capacity(usize::try_from(source + 1).unwrap_or(0));
    let mut entries = Vec::new();
    for x in 0..source {
        starts.push(u32::try_from(entries.len()).unwrap_or(u32::MAX));
        let (from, to) = (x * output, (x + 1) * output);
        let mut column = from / source;
        while column < output && column * source < to {
            let overlap = to.min((column + 1) * source) - from.max(column * source);
            entries.push((
                u32::try_from(column).unwrap_or(u32::MAX),
                u32::try_from(overlap).unwrap_or(0),
            ));
            column += 1;
        }
    }
    starts.push(u32::try_from(entries.len()).unwrap_or(u32::MAX));
    (starts, entries)
}

/// `alpha` scaled to `width` pixels across and as many down as keep its
/// shape, rounded up, each pixel the share of it the ink covers: the sum
/// over source pixels of the area of each inside it times its opacity,
/// rounded once. `None` for no width or no picture.
pub(super) fn cover(alpha: &Alpha, width: u32) -> Option<Coverage> {
    if width == 0 || alpha.width == 0 || alpha.height == 0 {
        return None;
    }
    let (source, rows) = (u64::from(alpha.width), u64::from(alpha.height));
    let output = u64::from(width);
    let height = u32::try_from((rows * output).div_ceil(source)).ok()?;
    let (starts, entries) = spans(alpha.width, width);
    let across = usize::try_from(width).ok()?;
    let source_across = usize::try_from(alpha.width).ok()?;
    let area = source * source;
    let mut pixels = Vec::with_capacity(across * usize::try_from(height).ok()?);
    let mut lines: [(Option<u64>, Vec<u64>); 2] =
        [(None, vec![0; across]), (None, vec![0; across])];
    let mut sums = vec![0_u64; across];
    for row in 0..u64::from(height) {
        sums.fill(0);
        let (top, bottom) = (row * source, (row + 1) * source);
        let first = top / output;
        let last = bottom.div_ceil(output).min(rows);
        for y in first..last {
            let overlap = bottom.min((y + 1) * output) - top.max(y * output);
            let line = line(&mut lines, y, alpha, source_across, &starts, &entries);
            for (sum, value) in sums.iter_mut().zip(line) {
                *sum += overlap * value;
            }
        }
        pixels.extend(
            sums.iter()
                .map(|&sum| u8::try_from((sum + area / 2) / area).unwrap_or(u8::MAX)),
        );
    }
    Some(Coverage {
        width,
        height,
        pixels,
    })
}

/// Source row `y` of `alpha` summed into output columns: each the units of
/// every source pixel inside it times its opacity. Kept in `lines`, the
/// last two rows summed, as neighbouring output rows share source rows.
fn line<'a>(
    lines: &'a mut [(Option<u64>, Vec<u64>); 2],
    y: u64,
    alpha: &Alpha,
    across: usize,
    starts: &[u32],
    entries: &[(u32, u32)],
) -> &'a [u64] {
    let slot = usize::from(y % 2 == 1);
    let (held, sums) = &mut lines[slot];
    if *held != Some(y) {
        sums.fill(0);
        let start = usize::try_from(y)
            .unwrap_or(usize::MAX)
            .saturating_mul(across);
        let pixels = alpha
            .pixels
            .get(start..start.saturating_add(across))
            .unwrap_or_default();
        for (x, &opacity) in pixels
            .iter()
            .enumerate()
            .filter(|(_, opacity)| **opacity != 0)
        {
            let reach = starts[x] as usize..starts[x + 1] as usize;
            for &(column, overlap) in &entries[reach] {
                sums[column as usize] += u64::from(overlap) * u64::from(opacity);
            }
        }
        *held = Some(y);
    }
    sums
}

#[cfg(test)]
mod tests;
