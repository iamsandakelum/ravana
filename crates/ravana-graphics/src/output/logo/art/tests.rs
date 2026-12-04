//! Tests of the logo's decoding and scaling.

use zlib_rs::{DeflateConfig, ReturnCode, compress_bound, compress_slice};

use super::{Alpha, ArtError, LOGO, cover, decode, header, spans};

/// A picture of `width` by `height` whose pixels `inked` says are opaque.
fn picture(width: u32, height: u32, inked: impl Fn(u32, u32) -> bool) -> Alpha {
    let pixels = (0..height)
        .flat_map(|y| (0..width).map(move |x| (x, y)))
        .map(|(x, y)| if inked(x, y) { 255 } else { 0 })
        .collect();
    Alpha {
        width,
        height,
        pixels,
    }
}

/// The exact sums of each output pixel of `alpha` scaled to `width`,
/// before rounding, worked out pixel by pixel from first principles.
fn exact(alpha: &Alpha, width: u32) -> Vec<u64> {
    let (source, output) = (u64::from(alpha.width), u64::from(width));
    let height = (u64::from(alpha.height) * output).div_ceil(source);
    let overlap = |out: u64, at: u64| {
        let (from, to) = (at * output, (at + 1) * output);
        to.min((out + 1) * source)
            .saturating_sub(from.max(out * source))
    };
    let mut sums = Vec::new();
    for row in 0..height {
        for column in 0..output {
            let mut sum = 0;
            for y in 0..u64::from(alpha.height) {
                for x in 0..source {
                    let opacity = alpha.pixels[usize::try_from(y * source + x).unwrap()];
                    sum += overlap(column, x) * overlap(row, y) * u64::from(opacity);
                }
            }
            sums.push(sum);
        }
    }
    sums
}

/// A PNG of `header`'s 13 bytes and rows already filtered, as `raw`.
fn png(header: &[u8; 13], raw: &[u8]) -> Vec<u8> {
    let mut packed = vec![0; compress_bound(raw.len())];
    let (stream, code) = compress_slice(&mut packed, raw, DeflateConfig::new(6));
    assert_eq!(code, ReturnCode::Ok);
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    for (kind, body) in [
        (*b"IHDR", header.as_slice()),
        (*b"IDAT", stream),
        (*b"IEND", &[]),
    ] {
        out.extend_from_slice(&u32::try_from(body.len()).unwrap().to_be_bytes());
        out.extend_from_slice(&kind);
        out.extend_from_slice(body);
        let crc = zlib_rs::crc32::crc32(zlib_rs::crc32::crc32(0, &kind), body);
        out.extend_from_slice(&crc.to_be_bytes());
    }
    out
}

/// An `IHDR` body for `width` by `height` of `depth` and `colour`.
fn ihdr(width: u32, height: u32, depth: u8, colour: u8) -> [u8; 13] {
    let mut body = [0; 13];
    body[..4].copy_from_slice(&width.to_be_bytes());
    body[4..8].copy_from_slice(&height.to_be_bytes());
    body[8] = depth;
    body[9] = colour;
    body
}

/// A half-plane ten pixels across and four down, inked left of six,
/// scaled to four across: two rows, the second half outside the picture,
/// shares worked out by hand.
#[test]
fn covers_a_half_plane() {
    let half = picture(10, 4, |x, _| x < 6);
    let scaled = cover(&half, 4).unwrap();
    assert_eq!((scaled.width, scaled.height), (4, 2));
    assert_eq!(scaled.pixels, [255, 255, 102, 0, 153, 153, 61, 0]);
}

/// Every output pixel is its exact area-weighted sum rounded once, and the
/// ink is all there before rounding, scaling down, up and to odd widths.
#[test]
fn keeps_the_ink_at_any_width() {
    let shape = picture(13, 7, |x, y| (x * 3 + y * 5) % 7 < 3 || x == y);
    let ink = shape.pixels.iter().filter(|&&opacity| opacity != 0).count() as u64;
    for width in [1, 2, 3, 5, 7, 12, 13, 17, 26, 31] {
        let sums = exact(&shape, width);
        assert_eq!(
            sums.iter().sum::<u64>(),
            255 * ink * u64::from(width).pow(2)
        );
        let area = 13 * 13;
        let rounded: Vec<u8> = sums
            .iter()
            .map(|&sum| u8::try_from((sum + area / 2) / area).unwrap())
            .collect();
        let scaled = cover(&shape, width).unwrap();
        assert_eq!(scaled.pixels, rounded, "width {width}");
        assert_eq!(
            u64::from(scaled.height),
            (7 * u64::from(width)).div_ceil(13)
        );
    }
}

/// A source column reaches one or two output columns when scaling down
/// and every one it overlaps when scaling up, its units adding up to the
/// output's width.
#[test]
fn spans_columns() {
    let (starts, entries) = spans(10, 4);
    assert_eq!(
        &entries[starts[2] as usize..starts[3] as usize],
        &[(0, 2), (1, 2)]
    );
    let (starts, entries) = spans(3, 8);
    let reach = &entries[starts[1] as usize..starts[2] as usize];
    assert_eq!(reach, &[(2, 1), (3, 3), (4, 3), (5, 1)]);
    assert!(starts.windows(2).all(|pair| {
        entries[pair[0] as usize..pair[1] as usize]
            .iter()
            .map(|&(_, units)| units)
            .sum::<u32>()
            == 8
    }));
}

/// The embedded logo is white ink on a transparent ground, 2643 by 1269,
/// its ink touching the top and bottom rows.
#[test]
fn decodes_the_logo() {
    let read = header(LOGO).unwrap();
    assert_eq!((read.width, read.height), (2643, 1269));
    let alpha = decode(LOGO).unwrap();
    assert_eq!((alpha.width, alpha.height), (2643, 1269));
    assert!(
        alpha
            .pixels
            .iter()
            .all(|&opacity| opacity == 0 || opacity == 255)
    );
    let inked: Vec<(u32, u32)> = alpha
        .pixels
        .iter()
        .enumerate()
        .filter(|(_, opacity)| **opacity != 0)
        .map(|(at, _)| {
            let at = u32::try_from(at).unwrap();
            (at % 2643, at / 2643)
        })
        .collect();
    assert_eq!(inked.len(), 986_271);
    let left = inked.iter().map(|&(x, _)| x).min();
    let right = inked.iter().map(|&(x, _)| x).max();
    let top = inked.iter().map(|&(_, y)| y).min();
    let bottom = inked.iter().map(|&(_, y)| y).max();
    assert_eq!(
        (left, top, right, bottom),
        (Some(1), Some(0), Some(2641), Some(1268))
    );
}

/// The logo at the widths the panel and a 4K screen draw it: full and
/// edge pixels and their sum, within half a level a pixel of the exact
/// ink.
#[test]
fn scales_the_logo() {
    let alpha = decode(LOGO).unwrap();
    for (width, height, full, edge, sum) in [
        (1024, 492, 137_488, 21_429, 37_751_885_u64),
        (1536, 738, 317_368, 32_413, 84_942_041),
    ] {
        let scaled = cover(&alpha, width).unwrap();
        assert_eq!((scaled.width, scaled.height), (width, height));
        let count =
            |keep: fn(u8) -> bool| scaled.pixels.iter().filter(|&&level| keep(level)).count();
        assert_eq!(count(|level| level == 255), full);
        assert_eq!(count(|level| level != 0 && level != 255), edge);
        let total: u64 = scaled.pixels.iter().map(|&level| u64::from(level)).sum();
        assert_eq!(total, sum);
        let exact = 255.0 * 986_271.0 * (f64::from(width) / 2643.0).powi(2);
        let pixels = f64::from(width * height);
        let total = f64::from(u32::try_from(total).unwrap());
        assert!((total - exact).abs() <= pixels / 2.0);
    }
}

/// A file cut short anywhere, a chunk with a bad checksum, an interlaced
/// file and one with a coloured pixel showing are refused, never read.
#[test]
fn refuses_what_it_cannot_read() {
    for length in 0..LOGO.len() {
        assert!(decode(&LOGO[..length]).is_err(), "cut at {length}");
    }
    let mut flipped = LOGO.to_vec();
    flipped[40] ^= 0x10;
    assert_eq!(decode(&flipped).err(), Some(ArtError::Checksum));
    let mut interlaced = ihdr(1, 1, 8, 6);
    interlaced[12] = 1;
    assert_eq!(
        decode(&png(&interlaced, &[0, 255, 255, 255, 255])).err(),
        Some(ArtError::Unsupported)
    );
    let red = png(&ihdr(2, 1, 8, 6), &[0, 255, 255, 255, 255, 255, 0, 0, 255]);
    assert_eq!(decode(&red).err(), Some(ArtError::NotWhite));
    let hidden = png(&ihdr(2, 1, 8, 6), &[0, 255, 255, 255, 255, 255, 0, 0, 0]);
    assert_eq!(decode(&hidden).unwrap().pixels, [255, 0]);
    let grey = png(&ihdr(3, 1, 8, 4), &[1, 255, 255, 0, 0, 0, 129]);
    assert_eq!(decode(&grey).unwrap().pixels, [255, 255, 128]);
}
