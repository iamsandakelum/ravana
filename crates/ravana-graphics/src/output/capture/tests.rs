//! The frames kept, apart from the card: the formats read, the PNG
//! written, the names given and the one-colour check.

use super::pixels::{half_float, png, rgb, small_float, texel};
use super::{Frame, file_name, uniform};

/// Frame 1, `width` by `height` in `format`, holding `pixels`, not the
/// screen.
fn frame(width: u32, height: u32, format: u32, pixels: Vec<u8>) -> Frame {
    let row_bytes = pixels.len() / usize::try_from(height).unwrap();
    Frame {
        number: 1,
        screen: false,
        width,
        height,
        format,
        row_bytes,
        pixels,
    }
}

/// Ten-bit, reversed-byte and half-float pixels read as their bits say,
/// shared-exponent words and 16-bit floats with their infinities and NaNs
/// too, and a PNG starts and ends as the format requires.
#[test]
fn reads_formats_and_writes_png() {
    assert!((small_float(0x3C00 & 0x7FFF, 10) - 1.0).abs() < 1e-6);
    assert!((small_float(0x3800, 10) - 0.5).abs() < 1e-6);
    let ten_bits = frame(
        2,
        1,
        24,
        vec![0xFF, 0x03, 0x00, 0x00, 0x00, 0x00, 0xF0, 0x3F],
    );
    assert_eq!(rgb(&ten_bits).unwrap(), vec![255, 0, 0, 0, 0, 255]);
    let reversed = frame(1, 1, 87, vec![10, 20, 30, 255]);
    assert_eq!(rgb(&reversed).unwrap(), vec![30, 20, 10]);
    let halves = frame(
        1,
        1,
        10,
        [0x3C00_u16, 0x3800, 0xBC00, 0x3C00]
            .iter()
            .flat_map(|bits| bits.to_le_bytes())
            .collect(),
    );
    assert_eq!(rgb(&halves).unwrap(), vec![255, 128, 0]);
    let one = 15 << 27 | 256 << 18 | 1 << 9 | 256;
    let (values, channels) = texel(67, &u32::to_le_bytes(one)).unwrap();
    assert_eq!(channels, 3);
    assert!((values[0] - 0.5).abs() < 1e-6 && (values[1] - 1.0 / 512.0).abs() < 1e-9);
    assert!(half_float(0x7C00).is_infinite() && half_float(0x7E00).is_nan());
    assert!((half_float(0xBC00) + 1.0).abs() < 1e-6);
    assert!(rgb(&frame(1, 1, 71, vec![0; 8])).is_none());
    let file = png(2, 1, &[1, 2, 3, 4, 5, 6]);
    assert_eq!(&file[..8], b"\x89PNG\r\n\x1a\n");
    assert_eq!(&file[12..16], b"IHDR");
    assert_eq!(&file[file.len() - 8..file.len() - 4], b"IEND");
}

/// A frame of one pixel repeated is one colour and one with another is
/// not; a frame is named by the process and its number, the swap chain's
/// buffer with `-screen` after them.
#[test]
fn names_and_judges_frames() {
    let mut kept = frame(2, 2, 28, [[9, 8, 7, 255]; 4].concat());
    assert!(uniform(&kept));
    kept.pixels[13] = 0;
    assert!(!uniform(&kept));
    let process = std::process::id();
    assert_eq!(file_name(&kept), format!("frame-{process}-1.png"));
    kept.screen = true;
    kept.number = 300;
    assert_eq!(file_name(&kept), format!("frame-{process}-300-screen.png"));
}
