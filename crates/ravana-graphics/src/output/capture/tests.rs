//! The frames kept, apart from the card: the formats read, the PNG
//! written, the names given and the one-colour check.

use super::indirect::words;
use super::pixels::{Texels, half_float, non_finite, png, rgb, scaled, small_float, texel};
use super::views::{covers, told};
use super::{
    Counted, Frame, MOST_BURST, NOT_BEGUN, TRIGGER_EVERY, TRIGGERED_FRAMES, burst_of, file_name,
    first_call, in_burst, non_finite_lines, trigger_looked_for, triggered_frames, uniform,
};
use crate::descriptor::view::{TitleView, with_address};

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
        tag: None,
        writer: None,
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

/// A texture a kept frame drew is named by its tag and saved scaled to
/// A texture's raw values: the distinct ones tallied, the commonest first,
/// and every texel of a small texture, a 24-bit depth without its stencil;
/// none for a format not read raw.
#[test]
fn raw_values_of_small_textures() {
    use super::pixels::raw_values;
    let tiles = frame(3, 2, 62, vec![1, 1, 7, 1, 0, 0]);
    let text = raw_values(&tiles).unwrap();
    assert!(text.starts_with("format 62 3x2, 3 distinct values\n0x1 3\n0x0 2\n0x7 1\n"));
    assert!(text.ends_with("1 1 7\n1 0 0\n"));
    let depth = frame(1, 1, 45, vec![0x34, 0x12, 0x00, 0xFF]);
    assert!(raw_values(&depth).unwrap().ends_with("1234\n"));
    assert!(raw_values(&frame(1, 1, 28, vec![0; 4])).is_none());
}

/// show what it holds: single floats over their range, 24-bit depth over
/// its range, colours over the 99.5th hundredth of their channels with infinities
/// as zero, and formats read neither way left out.
#[test]
fn drawn_textures_scale_to_what_they_hold() {
    let mut drawn = frame(
        3,
        1,
        41,
        [2.0_f32, 6.0, 4.0]
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect(),
    );
    assert_eq!(
        scaled(&drawn).unwrap(),
        vec![0, 0, 0, 255, 255, 255, 128, 128, 128]
    );
    drawn.tag = Some(String::from("t004-f41-3x1"));
    let process = std::process::id();
    assert_eq!(
        file_name(&drawn),
        format!("frame-{process}-1-t004-f41-3x1.png")
    );
    let depth = frame(
        2,
        1,
        45,
        [0x0000_1000_u32, 0xFF00_3000]
            .iter()
            .flat_map(|word| word.to_le_bytes())
            .collect(),
    );
    assert_eq!(scaled(&depth).unwrap(), vec![0, 0, 0, 255, 255, 255]);
    let colours = frame(
        2,
        1,
        2,
        [4.0_f32, 2.0, 0.0, 1.0, f32::INFINITY, 1.0, 0.5, 1.0]
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect(),
    );
    assert_eq!(scaled(&colours).unwrap(), vec![255, 128, 0, 0, 64, 32]);
    assert!(scaled(&frame(1, 1, 71, vec![0; 8])).is_none());
}

/// The views a kept frame's calls read are told by what they cover: an
/// unordered view by its level and slices, a shader view by its levels
/// from its first, a buffer view by its elements, a constant view by its
/// memory, and a view of placed memory by its address and the texture's
/// shape; a view of no object says so.
#[test]
fn views_read_are_told_by_what_they_cover() {
    assert_eq!(
        covers(&[54, 4, 2, 0, 0, 0, 0, 0, 0, 0], true),
        "f54 dimension 4 level 2"
    );
    assert_eq!(
        covers(&[41, 5, 1, 3, 2, 0, 0, 0, 0, 0], true),
        "f41 dimension 5 level 1, slices 2 from 3"
    );
    assert_eq!(
        covers(&[54, 4, 5768, 0, 3, 1, 0, 0, 0, 0], false),
        "f54 dimension 4 levels 1 from 3"
    );
    assert_eq!(
        covers(&[10, 4, 5768, 0, 0, u32::MAX, 0, 0, 0, 0], false),
        "f10 dimension 4 levels all from 0"
    );
    assert_eq!(
        covers(&[0, 1, 5768, 0, 6, 0, 48, 0, 1, 0], false),
        "f0 dimension 1 elements 48 from 6 stride 0"
    );
    assert_eq!(
        told(&TitleView::Constant {
            address: 0x0C13_FF70,
            size: 80
        }),
        "constants at 0xc13ff70, 80 bytes"
    );
    assert_eq!(
        told(&TitleView::Unordered {
            resource: 0,
            counter: 0,
            description: Some([54, 4, 1, 0, 0, 0, 0, 0, 0, 0]),
        }),
        "unordered view f54 dimension 4 level 1 of nothing"
    );
    let mut placed = [0_u32; 16];
    placed[..6].copy_from_slice(&[10, 8, 5768, 0, 0, 1]);
    let placed = with_address(placed, 0x11B0_7400);
    let mut resource = [0_u32; 14];
    resource[0] = 4;
    resource[4] = 17;
    resource[6] = 17;
    resource[7] = 0x0001_0011;
    resource[8] = 10;
    resource[11] = 0x105;
    assert_eq!(
        told(&TitleView::Placed {
            unordered: false,
            resource,
            view: placed,
        }),
        "shader view f10 dimension 8 levels 1 from 0 of placed memory at 0x11b07400, texture f10 17x17x17 levels 1 layout 0x105"
    );
}

/// An indirect record kept is told word by word in hex, as far as the
/// bytes kept of it go.
#[test]
fn indirect_records_are_told_word_by_word() {
    let record = [6, 0, 0, 0, 1, 0, 0, 0, 0x10, 0x27, 0, 0, 9, 9, 9, 9];
    assert_eq!(words(&record, 12), "6 1 2710");
    assert_eq!(words(&record, 4), "6");
    assert_eq!(words(&record, 64), "6 1 2710 9090909");
}

/// The programs `RAVANA_CAPTURE_AT` watches are named by short hashes,
/// comma-separated, in any case, with spaces and empty items left out.
#[test]
fn watched_programs_are_named_by_short_hashes() {
    assert_eq!(
        super::at::parse(" F0C91B4D2578F5BF, ,e070816c3b889df0,"),
        vec!["f0c91b4d2578f5bf".to_owned(), "e070816c3b889df0".to_owned()]
    );
    assert_eq!(super::at::parse(""), Vec::<String>::new());
}

/// The textures that narrow what kept frames keep read as title addresses
/// in hexadecimal, with or without `0x`, and as shapes, those that read as
/// neither left out.
#[test]
fn only_reads_addresses_and_shapes() {
    use super::targets::Kept;
    assert_eq!(
        super::targets::kept_of(" 0x1687bd00, 1687a200 ,zz,f62-2048x1040, f42-5760x68,f1-2x"),
        vec![
            Kept::At(0x1687_bd00),
            Kept::At(0x1687_a200),
            Kept::Shaped(62, 2048, 1040),
            Kept::Shaped(42, 5760, 68)
        ]
    );
    assert_eq!(super::targets::kept_of(""), Vec::<Kept>::new());
}

/// The trigger's file is looked for every few frames, never while a burst
/// still keeps frames.
#[test]
fn the_trigger_is_looked_for_between_bursts() {
    assert!(trigger_looked_for(TRIGGER_EVERY * 4, NOT_BEGUN, 300));
    assert!(!trigger_looked_for(TRIGGER_EVERY * 4 + 1, NOT_BEGUN, 300));
    assert!(!trigger_looked_for(
        TRIGGER_EVERY * 4,
        TRIGGER_EVERY * 4 - 10,
        300
    ));
    assert!(trigger_looked_for(
        TRIGGER_EVERY * 40,
        TRIGGER_EVERY * 4 - 10,
        300
    ));
}

/// A trigger's file names the frames its burst keeps, held to the most a
/// burst keeps; a file naming none keeps the frames a burst keeps unasked.
#[test]
fn a_trigger_names_its_frames() {
    assert_eq!(triggered_frames("1"), 1);
    assert_eq!(triggered_frames(" 40\r\n"), 40);
    assert_eq!(triggered_frames("5000"), MOST_BURST);
    for none in ["", "0", "-3", "many"] {
        assert_eq!(triggered_frames(none), TRIGGERED_FRAMES, "{none}");
    }
}

/// A burst reads as seconds and frames, the frames held to the most a
/// burst keeps, and nothing else reads; it holds the frames from its first
/// on, as many as asked, and none before it has begun.
#[test]
fn bursts_read_and_hold_their_frames() {
    assert_eq!(burst_of("100,30"), Some((100.0, 30)));
    assert_eq!(burst_of(" 98.5 , 4 "), Some((98.5, 4)));
    assert_eq!(burst_of("10,5000"), Some((10.0, MOST_BURST)));
    assert_eq!(burst_of("10,1000"), Some((10.0, 1000)));
    assert_eq!(burst_of("10,0"), None);
    assert_eq!(burst_of("-1,5"), None);
    assert_eq!(burst_of("30"), None);
    assert!(in_burst(500, 500, 30));
    assert!(in_burst(529, 500, 30));
    assert!(!in_burst(530, 500, 30));
    assert!(!in_burst(499, 500, 30));
    assert!(!in_burst(500, NOT_BEGUN, 30));
}

/// Half-float texels count as NaN where any channel is one, as infinite
/// where one is infinite and none a NaN, alpha included, and as at the top
/// where red, green or blue is 65024 or more and finite; a texture of a
/// format not read is not counted, and one of 8-bit levels has no top.
#[test]
fn counts_nans_and_infinities() {
    let half = |bits: [u16; 4]| bits.into_iter().flat_map(u16::to_le_bytes);
    let pixels: Vec<u8> = half([0x3C00, 0x3C00, 0x3C00, 0x3C00])
        .chain(half([0x7E00, 0x3C00, 0x3C00, 0x3C00]))
        .chain(half([0x7C00, 0x3C00, 0xFC00, 0x3C00]))
        .chain(half([0x3C00, 0x3C00, 0x3C00, 0x7E01]))
        .chain(half([0x3C00, 0x7BF0, 0x3C00, 0x3C00]))
        .chain(half([0x3C00, 0x3C00, 0x3C00, 0x7BFF]))
        .collect();
    let counts = |nan, inf, top, all| Texels { nan, inf, top, all };
    assert_eq!(
        non_finite(&frame(6, 1, 10, pixels)),
        Some(counts(2, 1, 1, 6))
    );
    let ordinary = frame(2, 1, 28, vec![0, 0, 0, 255, 255, 255, 255, 255]);
    assert_eq!(non_finite(&ordinary), Some(counts(0, 0, 0, 2)));
    assert_eq!(non_finite(&frame(1, 1, 71, vec![0; 8])), None);
}

/// The call that first wrote a texture is the first call of its writer's
/// list after the line saying it writes it, the list's other lines and
/// other lists' calls passed over; the counts name the first texture
/// holding NaN or infinity in the order first written with that call, then
/// every texture, one not read said so.
#[test]
fn names_the_first_texture_holding_nan() {
    let calls = "list 7 writes t000 f10 64x64 in state 0x4
list 7 dispatch 8x8x1 [compute aaaaaaaaaaaaaaaa]
list 9 writes t001 f10 64x64 in state 0x8
list 8 dispatch 1x1x1 [compute bbbbbbbbbbbbbbbb]
list 9   roots: 0 table 0x10
list 9 writes t002 f10 64x64 in state 0x8
list 9 dispatch 4x4x1 [compute cccccccccccccccc]";
    assert_eq!(
        first_call(calls, "t001", 9).as_deref(),
        Some("dispatch 4x4x1 [compute cccccccccccccccc]")
    );
    assert_eq!(
        first_call(calls, "t000", 7).as_deref(),
        Some("dispatch 8x8x1 [compute aaaaaaaaaaaaaaaa]")
    );
    assert_eq!(first_call(calls, "t005", 7), None);
    let counted = |tag: &str, writer: u64, counts: Option<(u64, u64, u64, u64)>| Counted {
        tag: tag.to_owned(),
        writer: Some(writer),
        counts: counts.map(|(nan, inf, top, all)| Texels { nan, inf, top, all }),
    };
    let textures = [
        counted("t000-f10-64x64", 7, Some((0, 0, 5, 4096))),
        counted("t001-f10-64x64", 9, Some((3, 1, 0, 4096))),
        counted("t002-f45-64x64", 9, None),
    ];
    assert_eq!(
        non_finite_lines(&textures, calls),
        [
            "first holding NaN or infinity: t001-f10-64x64, written first by list 9: dispatch 4x4x1 [compute cccccccccccccccc]",
            "first holding the top of half floats: t000-f10-64x64, written first by list 7: dispatch 8x8x1 [compute aaaaaaaaaaaaaaaa]",
            "t000-f10-64x64 list 7: nan 0 inf 0 top 5 of 4096",
            "t001-f10-64x64 list 9: nan 3 inf 1 top 0 of 4096",
            "t002-f45-64x64 list 9: not read",
        ]
    );
    let lines = non_finite_lines(&textures[1..2], calls);
    assert_eq!(lines[1], "no texture holds the top of half floats");
    assert_eq!(
        non_finite_lines(&textures[..1], calls)[0],
        "no texture holds NaN or infinity"
    );
}

/// Constant views are named by `all`, by title address and by size, the
/// rest of a list left out.
#[test]
fn names_constant_views_by_address_and_size() {
    let named = super::views::Named::parse("0xDDBC7EF80, s544,junk, s");
    assert!(named.names(0xd_dbc7_ef80, 16));
    assert!(named.names(0x1000, 544));
    assert!(!named.names(0x1000, 128));
    assert!(!named.none());
    assert!(super::views::Named::parse("").none());
    assert!(super::views::Named::parse("ALL").names(0x1234, 4));
}

/// A constant view's bytes are told as little-endian words, eight to a
/// group, a last part of a word padded with zeros.
#[test]
fn tells_constant_bytes_as_words() {
    let bytes: Vec<u8> = (0_u8..38).collect();
    assert_eq!(
        super::views::words(&bytes),
        "03020100 07060504 0b0a0908 0f0e0d0c 13121110 17161514 1b1a1918 1f1e1d1c | 23222120 00002524"
    );
}

/// A burst begun for a reason waits out one keeping frames and comes at
/// most once every 600 frames.
#[test]
fn begins_bursts_for_reasons_apart() {
    use super::may_begin_for;
    assert!(may_begin_for(100, NOT_BEGUN, (NOT_BEGUN, 0)));
    assert!(!may_begin_for(100, NOT_BEGUN, (98, 4)));
    assert!(may_begin_for(102, NOT_BEGUN, (98, 4)));
    assert!(!may_begin_for(699, 100, (NOT_BEGUN, 0)));
    assert!(may_begin_for(700, 100, (NOT_BEGUN, 0)));
}
