//! Pictures for the shot comparisons: PNG files of eight-bit channels read
//! and written, areas cut out, pictures scaled down by averaging the area
//! each pixel covers, and two set side by side.

use std::path::Path;

use anyhow::{Context, Result, bail};
use zlib_rs::crc32::crc32;
use zlib_rs::{
    DeflateConfig, InflateConfig, ReturnCode, compress_bound, compress_slice, decompress_slice,
};

/// The eight bytes every PNG file starts with.
const SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];

/// The gap between two pictures set side by side, in pixels.
const GAP: usize = 16;

/// A rectangle of a picture: left, top, width and height in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Area {
    /// Its left edge.
    pub(crate) x: usize,
    /// Its top edge.
    pub(crate) y: usize,
    /// Its width.
    pub(crate) width: usize,
    /// Its height.
    pub(crate) height: usize,
}

impl Area {
    /// The area `text` names as `x,y,width,height`.
    ///
    /// # Errors
    ///
    /// Returns an error when the text is not four whole numbers.
    pub(crate) fn parse(text: &str) -> Result<Self> {
        let numbers: Vec<usize> = text
            .split(',')
            .map(|part| part.trim().parse::<usize>())
            .collect::<Result<_, _>>()
            .with_context(|| format!("an area is x,y,width,height, not {text}"))?;
        match numbers.as_slice() {
            &[x, y, width, height] => Ok(Self {
                x,
                y,
                width,
                height,
            }),
            _ => bail!("an area is x,y,width,height, not {text}"),
        }
    }

    /// Whether any pixel of `other` lies inside.
    pub(crate) const fn meets(self, other: Self) -> bool {
        self.x < other.x + other.width
            && other.x < self.x + self.width
            && self.y < other.y + other.height
            && other.y < self.y + self.height
    }
}

/// A picture of eight-bit red, green and blue, row by row from the top.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Picture {
    /// Its width in pixels.
    pub(crate) width: usize,
    /// Its height in pixels.
    pub(crate) height: usize,
    /// Its pixels, three bytes each.
    pub(crate) rgb: Vec<u8>,
}

impl Picture {
    /// A picture of `width` by `height` pixels, all `colour`.
    pub(crate) fn filled(width: usize, height: usize, colour: [u8; 3]) -> Self {
        Self {
            width,
            height,
            rgb: colour.repeat(width * height),
        }
    }

    /// The pixel at `x`, `y`; black outside the picture.
    pub(crate) fn at(&self, x: usize, y: usize) -> [u8; 3] {
        let at = (y * self.width + x) * 3;
        match self.rgb.get(at..at + 3) {
            Some(&[red, green, blue]) if x < self.width => [red, green, blue],
            _ => [0; 3],
        }
    }

    /// Sets the pixel at `x`, `y` to `colour`; nothing outside the picture.
    pub(crate) fn set(&mut self, x: usize, y: usize, colour: [u8; 3]) {
        let at = (y * self.width + x) * 3;
        if x < self.width
            && let Some(pixel) = self.rgb.get_mut(at..at + 3)
        {
            pixel.copy_from_slice(&colour);
        }
    }

    /// Each pixel's luminance from 0 to 255, by the weights of Rec. 601.
    pub(crate) fn luma(&self) -> Vec<f32> {
        self.rgb
            .as_chunks::<3>()
            .0
            .iter()
            .map(|pixel| {
                0.299 * f32::from(pixel[0])
                    + 0.587 * f32::from(pixel[1])
                    + 0.114 * f32::from(pixel[2])
            })
            .collect()
    }

    /// The picture at `width` by `height`, each pixel the average of the
    /// pixels of the area it covers.
    pub(crate) fn scaled(&self, width: usize, height: usize) -> Self {
        let mut out = Self::filled(width, height, [0; 3]);
        if self.width == 0 || self.height == 0 {
            return out;
        }
        let span = |at: usize, of: usize, from: usize| {
            let first = at * from / of;
            let end = ((at + 1) * from / of).max(first + 1).min(from);
            (first, end)
        };
        for y in 0..height {
            let (top, bottom) = span(y, height, self.height);
            for x in 0..width {
                let (left, right) = span(x, width, self.width);
                let mut sums = [0_u64; 3];
                for row in top..bottom {
                    for column in left..right {
                        for (sum, channel) in sums.iter_mut().zip(self.at(column, row)) {
                            *sum += u64::from(channel);
                        }
                    }
                }
                let count = ((bottom - top) * (right - left)) as u64;
                let average = sums.map(|sum| u8::try_from(sum / count.max(1)).unwrap_or(u8::MAX));
                out.set(x, y, average);
            }
        }
        out
    }

    /// The part of the picture inside `area`, cut at the picture's edges.
    pub(crate) fn cut(&self, area: Area) -> Self {
        let right = (area.x + area.width).min(self.width);
        let bottom = (area.y + area.height).min(self.height);
        let width = right.saturating_sub(area.x);
        let height = bottom.saturating_sub(area.y);
        let mut out = Self::filled(width, height, [0; 3]);
        for y in 0..height {
            for x in 0..width {
                out.set(x, y, self.at(area.x + x, area.y + y));
            }
        }
        out
    }

    /// `left` and `right` side by side on black, `left` first, as tall as
    /// the taller.
    pub(crate) fn beside(left: &Self, right: &Self) -> Self {
        let mut out = Self::filled(
            left.width + GAP + right.width,
            left.height.max(right.height),
            [0; 3],
        );
        for (picture, offset) in [(left, 0), (right, left.width + GAP)] {
            for y in 0..picture.height {
                for x in 0..picture.width {
                    out.set(offset + x, y, picture.at(x, y));
                }
            }
        }
        out
    }

    /// Reads the PNG file at `path`.
    ///
    /// # Errors
    ///
    /// Returns an error when the file cannot be read or is no PNG this
    /// reads.
    pub(crate) fn read(path: &Path) -> Result<Self> {
        let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
        Self::decode(&bytes).with_context(|| format!("decoding {}", path.display()))
    }

    /// Writes the picture as a PNG file at `path`.
    ///
    /// # Errors
    ///
    /// Returns an error when the file cannot be written.
    pub(crate) fn write(&self, path: &Path) -> Result<()> {
        std::fs::write(path, self.encode()).with_context(|| format!("writing {}", path.display()))
    }

    /// The picture a PNG file holds: eight bits a channel, red, green and
    /// blue with or without opacity, which is dropped, or grey, and not
    /// interlaced.
    ///
    /// # Errors
    ///
    /// Returns an error for another kind of PNG, or one that is damaged.
    pub(crate) fn decode(bytes: &[u8]) -> Result<Self> {
        if bytes.get(..8) != Some(&SIGNATURE[..]) {
            bail!("not a PNG file");
        }
        let mut at = 8;
        let mut header = None;
        let mut packed = Vec::new();
        while let Some(length) = bytes.get(at..at + 4) {
            let length = usize::try_from(u32::from_be_bytes([
                length[0], length[1], length[2], length[3],
            ]))?;
            let kind = bytes
                .get(at + 4..at + 8)
                .context("a chunk without its kind")?;
            let body = bytes
                .get(at + 8..at + 8 + length)
                .context("a chunk past the end of the file")?;
            match kind {
                b"IHDR" => header = Some(body.to_vec()),
                b"IDAT" => packed.extend_from_slice(body),
                b"IEND" => break,
                _ => {}
            }
            at += 12 + length;
        }
        let header = header.context("no IHDR chunk")?;
        let word = |from: usize| {
            header
                .get(from..from + 4)
                .map(|bytes| u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
        };
        let (Some(width), Some(height), Some(&[depth, colour, _, _, interlace])) =
            (word(0), word(4), header.get(8..13))
        else {
            bail!("a short IHDR chunk");
        };
        let channels = match (depth, colour, interlace) {
            (8, 0, 0) => 1,
            (8, 2, 0) => 3,
            (8, 6, 0) => 4,
            _ => bail!("a PNG of bit depth {depth}, colour type {colour}, interlace {interlace}"),
        };
        let (width, height) = (usize::try_from(width)?, usize::try_from(height)?);
        let stride = width * channels;
        let mut raw = vec![0_u8; (stride + 1) * height];
        let (written, code) = decompress_slice(&mut raw, &packed, InflateConfig::default());
        if !matches!(code, ReturnCode::Ok | ReturnCode::StreamEnd) || written.len() != raw.len() {
            bail!("damaged image data");
        }
        unfilter(&mut raw, stride, channels)?;
        let mut rgb = Vec::with_capacity(width * height * 3);
        for row in raw.chunks_exact(stride + 1) {
            for pixel in row[1..].chunks_exact(channels) {
                match *pixel {
                    [grey] => rgb.extend_from_slice(&[grey; 3]),
                    [red, green, blue, ..] => rgb.extend_from_slice(&[red, green, blue]),
                    _ => {}
                }
            }
        }
        Ok(Self { width, height, rgb })
    }

    /// The picture as a PNG file: red, green and blue, rows unfiltered,
    /// deflated.
    pub(crate) fn encode(&self) -> Vec<u8> {
        let mut raw = Vec::with_capacity((self.width * 3 + 1) * self.height);
        for row in self.rgb.chunks_exact(self.width * 3) {
            raw.push(0);
            raw.extend_from_slice(row);
        }
        let mut packed = vec![0_u8; compress_bound(raw.len())];
        let (stream, _) = compress_slice(&mut packed, &raw, DeflateConfig::new(6));
        let mut header = Vec::with_capacity(13);
        for size in [self.width, self.height] {
            header.extend_from_slice(&u32::try_from(size).unwrap_or(u32::MAX).to_be_bytes());
        }
        header.extend_from_slice(&[8, 2, 0, 0, 0]);
        let mut out = SIGNATURE.to_vec();
        chunk(&mut out, *b"IHDR", &header);
        chunk(&mut out, *b"IDAT", stream);
        chunk(&mut out, *b"IEND", &[]);
        out
    }
}

/// Adds a chunk of `kind` holding `data` to `out`, with its length and
/// check.
fn chunk(out: &mut Vec<u8>, kind: [u8; 4], data: &[u8]) {
    out.extend_from_slice(&u32::try_from(data.len()).unwrap_or(u32::MAX).to_be_bytes());
    out.extend_from_slice(&kind);
    out.extend_from_slice(data);
    out.extend_from_slice(&crc32(crc32(0, &kind), data).to_be_bytes());
}

/// Undoes each row's filter in `raw`, rows of a filter byte and `stride`
/// bytes, pixels `step` bytes apart.
///
/// # Errors
///
/// Returns an error for a filter PNG does not have.
fn unfilter(raw: &mut [u8], stride: usize, step: usize) -> Result<()> {
    let line = stride + 1;
    let mut above = vec![0_u8; stride];
    for row in raw.chunks_exact_mut(line) {
        let (filter, bytes) = row.split_at_mut(1);
        for at in 0..stride {
            let left = if at >= step { bytes[at - step] } else { 0 };
            let up = above[at];
            let corner = if at >= step { above[at - step] } else { 0 };
            let predicted = match filter[0] {
                0 => 0,
                1 => left,
                2 => up,
                3 => u8::try_from(u16::midpoint(u16::from(left), u16::from(up))).unwrap_or(0),
                4 => paeth(left, up, corner),
                other => bail!("PNG filter {other}"),
            };
            bytes[at] = bytes[at].wrapping_add(predicted);
        }
        above.copy_from_slice(bytes);
    }
    Ok(())
}

/// The Paeth predictor of PNG: whichever of `left`, `up` and `corner` lies
/// nearest their gradient, in that order on ties.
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

#[cfg(test)]
mod tests {
    use super::{Area, Picture};

    /// A picture of gradients and a square, which every filter predicts
    /// differently.
    fn sample() -> Picture {
        let mut picture = Picture::filled(37, 21, [0; 3]);
        for y in 0..21 {
            for x in 0..37 {
                let value = |scale: usize| u8::try_from((x * scale + y * 7) % 256).unwrap_or(0);
                picture.set(x, y, [value(5), value(11), value(3)]);
            }
        }
        picture
    }

    /// A picture written as PNG reads back the same, and so do its rows
    /// filtered every way PNG filters them.
    #[test]
    fn reads_back_what_it_writes() {
        let picture = sample();
        assert_eq!(Picture::decode(&picture.encode()).unwrap(), picture);
        let mut raw = Vec::new();
        let stride = picture.width * 3;
        let mut above = vec![0_u8; stride];
        for (index, row) in picture.rgb.chunks_exact(stride).enumerate() {
            let filter = u8::try_from(index % 5).unwrap();
            raw.push(filter);
            for at in 0..stride {
                let left = if at >= 3 { row[at - 3] } else { 0 };
                let corner = if at >= 3 { above[at - 3] } else { 0 };
                let predicted = match filter {
                    0 => 0,
                    1 => left,
                    2 => above[at],
                    3 => {
                        u8::try_from(u16::midpoint(u16::from(left), u16::from(above[at]))).unwrap()
                    }
                    _ => super::paeth(left, above[at], corner),
                };
                raw.push(row[at].wrapping_sub(predicted));
            }
            above.copy_from_slice(row);
        }
        let mut packed = vec![0_u8; zlib_rs::compress_bound(raw.len())];
        let (stream, _) =
            zlib_rs::compress_slice(&mut packed, &raw, zlib_rs::DeflateConfig::new(6));
        let mut file = super::SIGNATURE.to_vec();
        let mut header = Vec::new();
        header.extend_from_slice(&37_u32.to_be_bytes());
        header.extend_from_slice(&21_u32.to_be_bytes());
        header.extend_from_slice(&[8, 2, 0, 0, 0]);
        super::chunk(&mut file, *b"IHDR", &header);
        super::chunk(&mut file, *b"IDAT", stream);
        super::chunk(&mut file, *b"IEND", &[]);
        assert_eq!(Picture::decode(&file).unwrap(), picture);
        assert!(Picture::decode(b"not a picture").is_err());
    }

    /// Scaling by four averages each four-by-four square; a cut keeps its
    /// pixels; side by side puts the second after a gap; areas read and
    /// meet as rectangles do.
    #[test]
    fn scales_cuts_and_sets_side_by_side() {
        let mut picture = Picture::filled(8, 4, [0; 3]);
        for y in 0..4 {
            for x in 4..8 {
                picture.set(x, y, [200, 100, 40]);
            }
        }
        picture.set(0, 0, [64, 64, 64]);
        let small = picture.scaled(2, 1);
        assert_eq!(small.at(0, 0), [4, 4, 4]);
        assert_eq!(small.at(1, 0), [200, 100, 40]);
        let cut = picture.cut(Area {
            x: 3,
            y: 1,
            width: 10,
            height: 2,
        });
        assert_eq!((cut.width, cut.height), (5, 2));
        assert_eq!(cut.at(1, 0), [200, 100, 40]);
        let both = Picture::beside(&small, &cut);
        assert_eq!((both.width, both.height), (2 + super::GAP + 5, 2));
        assert_eq!(both.at(2 + super::GAP + 1, 0), [200, 100, 40]);
        let area = Area::parse("10, 20, 30, 40").unwrap();
        assert!(area.meets(Area {
            x: 39,
            y: 59,
            width: 5,
            height: 5
        }));
        assert!(!area.meets(Area {
            x: 40,
            y: 0,
            width: 5,
            height: 100
        }));
        assert!(Area::parse("1,2,3").is_err());
    }
}
