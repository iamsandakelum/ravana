//! NIS's sharpening: its constants against NVIDIA's formulas, the strength
//! read from text, the source built from NVIDIA's files whole, the bounded
//! mode's reads and writes in front of the header's first function, and on
//! WARP and the card the pass over a picture flat on the left and striped
//! on the right in each mode: the stripes change while the flat part stays
//! as it was, above 1 in the HDR modes; over a sunlit sawtooth the linear
//! HDR mode raises pixels past those around them while the bounded mode leaves
//! no pixel past those around it, these two each in a process of its own;
//! strength 0 records nothing, and a format the pass cannot store gives it
//! up before anything is made.

use std::f32::consts::TAU;
use std::ops::Range;

use windows::Win32::Graphics::Direct3D12::{
    D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_DEFAULT,
    D3D12_PLACED_SUBRESOURCE_FOOTPRINT, D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_TEXTURE2D,
    D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_FLAG_NONE,
    D3D12_RESOURCE_STATE_COPY_DEST, D3D12_SUBRESOURCE_FOOTPRINT, D3D12_TEXTURE_COPY_LOCATION,
    D3D12_TEXTURE_COPY_LOCATION_0, D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
    ID3D12GraphicsCommandList, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter1, IDXGIFactory4,
};

use super::text::{BOUNDED, FIRST_FUNCTION, INCLUDE, MAIN, SCALER};
use super::{BLOCK, Config, Kept, Mode, between, config, first_of, record_on, source, strength_of};
use crate::host::Host;
use crate::list::host::HostList;
use crate::memory::factory::{self, Buffer, Kind};

/// The side of the test's square picture, in pixels.
const SIDE: u32 = 64;

/// The first column of the stripes.
const STRIPES: u32 = 32;

/// The columns of the flat part the checks read, clear of the stripes by
/// more than the pass reaches.
const FLAT: Range<u32> = 0..24;

/// The columns of the stripes the checks read, clear of where they start.
const STRIPED: Range<u32> = 36..60;

/// The rows the checks read, clear of the top and the bottom.
const ROWS: Range<u32> = 4..60;

/// Four 8-bit channels of standard dynamic range, the SDR mode's picture.
const BYTES: i32 = 28;

/// Four 32-bit floats, the HDR mode's picture.
const FLOATS: i32 = 2;

/// A shared exponent format, which no unordered view can store.
const SHARED_EXPONENT: i32 = 67;

/// The unordered access state DLSS leaves the output in.
const UNORDERED: u32 = 0x8;

/// The copy's source state.
const COPY_SOURCE: u32 = 0x800;

/// What NVIDIA's `NVSharpenUpdateConfig` gives a constant, read off its
/// formulas by hand: the strength's least and its scale, then the limit's.
type Expected = [f32; 4];

/// Whether `found` is `wanted` to within a float's rounding of the sums.
fn near(found: f32, wanted: f32) -> bool {
    (found - wanted).abs() <= 1.0e-5
}

/// `config`'s strength and limit, the least of each and its scale.
fn tuned(config: &Config) -> Expected {
    [
        config.sharp_strength_min,
        config.sharp_strength_scale,
        config.sharp_limit_min,
        config.sharp_limit_scale,
    ]
}

/// The mode NVIDIA's linear HDR tuning is given for `hdr`, its SDR
/// tuning otherwise.
const fn tuning_of(hdr: bool) -> Mode {
    if hdr { Mode::Linear } else { Mode::Sdr }
}

/// The constants are NVIDIA's at strengths 0, 0.5 and 1 in its two modes:
/// the strength and limit as its formulas give them, the edge and contrast
/// terms and the luma ramp of each mode, the whole texture the viewport
/// and its size the norms; the bounded mode takes the SDR mode's; a
/// strength past either end reads as that end, and the words lay out as
/// NVIDIA's constant buffer, the reserved two 0.
#[test]
fn constants_follow_nvidia_s_formulas() {
    let cases: [(bool, f32, Expected); 6] = [
        (false, 0.0, [0.0, 0.025, 0.1, 0.1]),
        (false, 0.5, [0.4, 1.2, 0.14, 0.36]),
        (false, 1.0, [1.15, 1.575, 0.34, 0.535]),
        (true, 0.0, [0.0, 0.625, 0.06, 0.24]),
        (true, 0.5, [0.4, 1.8, 0.1, 0.5]),
        (true, 1.0, [1.0875, 2.2375, 0.275, 0.7]),
    ];
    for (hdr, strength, wanted) in cases {
        let made = config(strength, tuning_of(hdr), [2560, 1440]);
        let found = tuned(&made);
        assert!(
            found
                .iter()
                .zip(wanted)
                .all(|(&found, wanted)| near(found, wanted)),
            "{strength} hdr {hdr}: {found:?} against {wanted:?}"
        );
        let (threshold, contrast, start, scale_y) = if hdr {
            (32.0 / 1024.0, 1.5, 0.3, 5.0)
        } else {
            (64.0 / 1024.0, 2.0, 0.45, 1.0 / 0.45)
        };
        assert!(near(made.detect_ratio, 2.201_171_9));
        assert!(near(made.detect_threshold, threshold));
        assert!(near(made.min_contrast_ratio, contrast));
        assert!(near(made.ratio_norm, if hdr { 1.0 / 3.5 } else { 0.125 }));
        assert!(near(made.sharp_start_y, start));
        assert!(near(made.sharp_scale_y, scale_y));
        assert!(near(made.contrast_boost, 1.0) && near(made.eps, 1.0 / 255.0));
        let bits = |pair: [f32; 2]| pair.map(f32::to_bits);
        assert_eq!(bits(made.scale), bits([1.0, 1.0]));
        assert_eq!(bits(made.source_norm), bits([1.0 / 2560.0, 1.0 / 1440.0]));
        assert_eq!(bits(made.destination_norm), bits(made.source_norm));
        assert_eq!(made.input_viewport, [0, 0, 2560, 1440]);
        assert_eq!(made.output_viewport, made.input_viewport);
    }
    for strength in [0.0, 0.5, 1.0] {
        assert_eq!(
            config(strength, Mode::Bounded, [2560, 1440]),
            config(strength, Mode::Sdr, [2560, 1440])
        );
    }
    assert_eq!(
        config(1.5, Mode::Sdr, [8, 8]),
        config(1.0, Mode::Sdr, [8, 8])
    );
    assert_eq!(
        config(-1.0, Mode::Linear, [8, 8]),
        config(0.0, Mode::Linear, [8, 8])
    );
    assert_eq!(
        config(f32::NAN, Mode::Linear, [8, 8]),
        config(0.0, Mode::Linear, [8, 8])
    );
    let words = config(0.5, Mode::Sdr, [2560, 1440]).words();
    assert_eq!(words[0], (2.0_f32 * 1127.0 / 1024.0).to_bits());
    assert_eq!(words[8], 0.4_f32.to_bits());
    assert_eq!(words[16], (1.0_f32 / 2560.0).to_bits());
    assert_eq!(words[18..26], [0, 0, 2560, 1440, 0, 0, 2560, 1440]);
    assert_eq!(words[26..], [0, 0]);
}

/// The strength reads as a number held to 0 to 1, spaces around it
/// allowed; none, a word or a NaN reads as 0, off.
#[test]
fn strengths_read_from_text() {
    assert!(near(strength_of(None), 0.0));
    assert!(near(strength_of(Some("0.5")), 0.5));
    assert!(near(strength_of(Some(" 0.25 ")), 0.25));
    assert!(near(strength_of(Some("1")), 1.0));
    assert!(near(strength_of(Some("3")), 1.0));
    assert!(near(strength_of(Some("-1")), 0.0));
    assert!(near(strength_of(Some("off")), 0.0));
    assert!(near(strength_of(Some("NaN")), 0.0));
}

/// The pass is built from NVIDIA's files whole: its header in the place
/// of the shader's one include, the sharpen-only pass in 32 by 32 blocks
/// of 128 threads, the linear HDR mode unclamped and the SDR and bounded
/// ones clamped in the SDR mode, and the line after the header numbered as
/// in NVIDIA's shader; the bounded mode's reads and writes stand once in
/// front of the header's first function, after its texture macros, the
/// header's two parts whole around them and the function's line numbered
/// as in the header.
#[test]
fn the_source_holds_nvidia_s_files_whole() {
    assert_eq!(MAIN.matches(INCLUDE).count(), 1);
    assert_eq!(SCALER.matches(FIRST_FUNCTION).count(), 1);
    assert_eq!(BLOCK, 32);
    for mode in [Mode::Sdr, Mode::Bounded, Mode::Linear] {
        let built = source(mode).unwrap();
        let (head, tail) = SCALER.split_at(SCALER.find(FIRST_FUNCTION).unwrap());
        if mode == Mode::Bounded {
            let bounded = built.find(BOUNDED).unwrap();
            assert_eq!(built.matches(BOUNDED).count(), 1);
            assert!(built.find(head).unwrap() < bounded);
            assert!(bounded < built.find(tail).unwrap());
            assert!(head.find("#define NVTEX_STORE").is_some());
            let number = head.lines().count() + 1;
            let directive = format!("#line {number} \"NIS_Scaler.h\"\n{FIRST_FUNCTION}");
            assert!(built.contains(&directive));
            assert_eq!(SCALER.lines().nth(number - 1), Some(FIRST_FUNCTION));
        } else {
            assert!(built.contains(SCALER));
            assert!(!built.contains(BOUNDED));
        }
        assert!(!built.contains(INCLUDE));
        assert!(built.contains("#define NIS_SCALER 0\n"));
        assert!(built.contains("#define NIS_BLOCK_WIDTH 32\n#define NIS_BLOCK_HEIGHT 32\n"));
        assert!(built.contains("#define NIS_THREAD_GROUP_SIZE 128\n"));
        let (hdr, clamp) = if mode == Mode::Linear { (1, 0) } else { (0, 1) };
        assert!(built.contains(&format!("#define NIS_HDR_MODE {hdr}\n")));
        assert!(built.contains(&format!("#define NIS_CLAMP_OUTPUT {clamp}\n")));
        let back = built.rfind("#line ").unwrap();
        let mut rest = built[back..].lines();
        let directive = rest.next().unwrap();
        let number: usize = directive
            .trim_start_matches("#line ")
            .trim_end_matches(" \"NIS_Main.hlsl\"")
            .parse()
            .unwrap();
        assert_eq!(rest.next(), MAIN.lines().nth(number - 1));
        assert_eq!(rest.next(), MAIN.lines().nth(number));
    }
}

/// Each mode's source compiles to a compute program, the bounded mode's
/// reads and writes with NVIDIA's code around them.
#[test]
fn every_mode_compiles() {
    for mode in [Mode::Sdr, Mode::Bounded, Mode::Linear] {
        let built = source(mode).unwrap();
        let code = ravana_d3d::compile_hlsl(&built, "main", "cs_5_1");
        assert!(code.is_ok_and(|code| !code.is_empty()), "{mode:?}");
    }
}

/// Hosts on WARP and on the card when there is one.
fn hosts() -> Vec<Host> {
    let factory: Option<IDXGIFactory4> =
        unsafe { CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)) }.ok();
    let warp: Option<IDXGIAdapter1> =
        factory.and_then(|factory| unsafe { factory.EnumWarpAdapter() }.ok());
    let card = crate::adapter::chosen().map(|card| card.adapter);
    let hosts: Vec<Host> = [warp, card]
        .into_iter()
        .flatten()
        .filter_map(|adapter| Host::on(Some(&adapter)).ok())
        .collect();
    assert!(!hosts.is_empty());
    hosts
}

/// A square picture of the test's own on `host` in DXGI `format`, taking
/// unordered views when `unordered`, made as a copy's destination.
fn picture(host: &Host, format: i32, unordered: bool) -> ID3D12Resource {
    let description = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: u64::from(SIDE),
        Height: SIDE,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT(format),
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Flags: if unordered {
            D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS
        } else {
            D3D12_RESOURCE_FLAG_NONE
        },
        ..Default::default()
    };
    let heap = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_DEFAULT,
        ..Default::default()
    };
    let mut made: Option<ID3D12Resource> = None;
    unsafe {
        host.device().CreateCommittedResource(
            &raw const heap,
            D3D12_HEAP_FLAG_NONE,
            &raw const description,
            D3D12_RESOURCE_STATE_COPY_DEST,
            None,
            &raw mut made,
        )
    }
    .unwrap();
    made.unwrap()
}

/// The bytes of one pixel in DXGI `format`.
const fn pixel_bytes(format: i32) -> u32 {
    if format == BYTES { 4 } else { 16 }
}

/// The grey of column `x`: `base` on the flat part, then stripes of a
/// sine eight pixels long swinging `swing` either side of it.
fn grey(x: u32, (base, swing): (f32, f32)) -> f32 {
    if x < STRIPES {
        return base;
    }
    let phase = f32::from(u16::try_from(x % 8).unwrap_or(0)) / 8.0;
    base + swing * (TAU * phase).sin()
}

/// The bytes of a pixel of grey `value` in DXGI `format`: four 8-bit
/// channels or four floats, alpha whole.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a grey held to 0 to 255 and rounded is a whole byte"
)]
fn pixel(format: i32, value: f32) -> Vec<u8> {
    if format == BYTES {
        let level = (value * 255.0).round().clamp(0.0, 255.0) as u8;
        return vec![level, level, level, 255];
    }
    [value, value, value, 1.0]
        .into_iter()
        .flat_map(f32::to_le_bytes)
        .collect()
}

/// The red channel of a pixel in DXGI `format` from its `bytes`.
fn red(format: i32, bytes: &[u8]) -> f32 {
    if format == BYTES {
        return f32::from(bytes[0]) / 255.0;
    }
    f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}

/// `buffer` as the copy footprint of a square picture in DXGI `format`.
fn footprint(buffer: &Buffer, format: i32) -> D3D12_TEXTURE_COPY_LOCATION {
    D3D12_TEXTURE_COPY_LOCATION {
        pResource: unsafe { std::mem::transmute_copy(&buffer.resource) },
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                Offset: 0,
                Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                    Format: DXGI_FORMAT(format),
                    Width: SIDE,
                    Height: SIDE,
                    Depth: 1,
                    RowPitch: SIDE * pixel_bytes(format),
                },
            },
        },
    }
}

/// Fills the processor-visible `buffer` with the picture in DXGI `format`
/// whose column `x` is `grey_at(x)`, row after row.
fn fill(buffer: &Buffer, format: i32, grey_at: &dyn Fn(u32) -> f32) {
    let row: Vec<u8> = (0..SIDE).flat_map(|x| pixel(format, grey_at(x))).collect();
    let start = std::ptr::with_exposed_provenance_mut::<u8>(buffer.cpu);
    for y in 0..SIDE {
        let at = usize::try_from(y).unwrap() * row.len();
        for (offset, &byte) in row.iter().enumerate() {
            unsafe { start.wrapping_add(at + offset).write_volatile(byte) };
        }
    }
}

/// The red channel of each pixel of the processor-visible `buffer`, a
/// picture in DXGI `format`, row after row.
fn reds(buffer: &Buffer, format: i32) -> Vec<Vec<f32>> {
    let each = usize::try_from(pixel_bytes(format)).unwrap();
    let side = usize::try_from(SIDE).unwrap();
    let start = std::ptr::with_exposed_provenance::<u8>(buffer.cpu);
    (0..side)
        .map(|y| {
            (0..side)
                .map(|x| {
                    let at = (y * side + x) * each;
                    let bytes: Vec<u8> = (0..each)
                        .map(|offset| unsafe { start.wrapping_add(at + offset).read_volatile() })
                        .collect();
                    red(format, &bytes)
                })
                .collect()
        })
        .collect()
}

/// The picture in DXGI `format` whose column `x` is `grey_at(x)`, after
/// the pass at `strength` in `mode` on `host`, DLSS's unordered access
/// state around it, run and read back: its red channel row by row, with
/// what the pass recorded, a copy to keep or none, or why it refused.
fn sharpened_columns(
    host: &Host,
    format: i32,
    grey_at: &dyn Fn(u32) -> f32,
    strength: f32,
    mode: Mode,
) -> (Vec<Vec<f32>>, Result<bool, String>) {
    let bytes = u64::from(SIDE * SIDE * pixel_bytes(format));
    let upload = factory::make(host, Kind::Upload, bytes).unwrap();
    let back = factory::make(host, Kind::ReadBack, bytes).unwrap();
    fill(&upload, format, grey_at);
    let shown = picture(host, format, true);
    let mut list = HostList::make(host).unwrap();
    let pc: ID3D12GraphicsCommandList = list.list().clone();
    let into = first_of(&shown);
    let from = footprint(&upload, format);
    unsafe { pc.CopyTextureRegion(&raw const into, 0, 0, 0, &raw const from, None) };
    unsafe { pc.ResourceBarrier(&[between(&shown, 0x400, UNORDERED)]) };
    let mut kept = Kept::new();
    let recorded = record_on(
        host.device(),
        &pc,
        &mut kept,
        &shown,
        UNORDERED,
        strength,
        mode,
    );
    unsafe { pc.ResourceBarrier(&[between(&shown, UNORDERED, COPY_SOURCE)]) };
    let out = footprint(&back, format);
    let read = first_of(&shown);
    unsafe { pc.CopyTextureRegion(&raw const out, 0, 0, 0, &raw const read, None) };
    list.close().unwrap();
    host.run_now(&[list.command_list()]).unwrap();
    let outcome = recorded.map(|held| held.is_some());
    (reds(&back, format), outcome)
}

/// The picture in DXGI `format` of `greys`, flat then striped, after the
/// pass at `strength` in `mode` on `host`, as [`sharpened_columns`] gives
/// it.
fn sharpened(
    host: &Host,
    format: i32,
    greys: (f32, f32),
    strength: f32,
    mode: Mode,
) -> (Vec<Vec<f32>>, Result<bool, String>) {
    sharpened_columns(host, format, &|x| grey(x, greys), strength, mode)
}

/// The red channel of column `x` of the picture of `greys` in DXGI
/// `format` as it reads back untouched: rounded to a byte's level in 8-bit
/// channels, as it is in floats.
fn before(format: i32, x: u32, greys: (f32, f32)) -> f32 {
    let value = grey(x, greys);
    if format == BYTES {
        (value * 255.0).round() / 255.0
    } else {
        value
    }
}

/// The pixel of `found` at column `x` and row `y`.
fn at(found: &[Vec<f32>], x: u32, y: u32) -> f32 {
    found[usize::try_from(y).unwrap()][usize::try_from(x).unwrap()]
}

/// The largest change from the picture of `greys` in DXGI `format` among
/// `columns` of the checked rows of `found`, with the share of those
/// pixels that changed by at least `least`.
fn changes(
    found: &[Vec<f32>],
    (format, greys): (i32, (f32, f32)),
    columns: Range<u32>,
    least: f32,
) -> (f32, f32) {
    let mut largest = 0.0_f32;
    let (mut changed, mut all) = (0_u16, 0_u16);
    for y in ROWS {
        for x in columns.clone() {
            let change = (at(found, x, y) - before(format, x, greys)).abs();
            largest = largest.max(change);
            changed += u16::from(change >= least);
            all += 1;
        }
    }
    (largest, f32::from(changed) / f32::from(all.max(1)))
}

/// The whole path of [`stripes_child`], which
/// [`sharpens_stripes_and_leaves_flat_parts`] runs in a process of its own.
const STRIPES_CHILD: &str = "upscale::sharpen::tests::stripes_child";

/// [`stripes_child`] in a process of its own: WARP's shader compiler, as it
/// compiled NIS's program for a run of this pass in the shared test
/// process beside the other tests' work, now and then faulted and ended
/// that process. It passes.
#[test]
fn sharpens_stripes_and_leaves_flat_parts() {
    crate::tests::in_own_process(STRIPES_CHILD);
}

/// Run by [`sharpens_stripes_and_leaves_flat_parts`] alone: on WARP and
/// the card, NIS at strength 1 over a picture flat on the left and striped
/// on the right changes the stripes and leaves the flat part as it was:
/// grey 0.4 in 8-bit channels in the SDR mode, grey 2 in floats in the
/// linear HDR mode, unclamped, and in the bounded mode, where the way in
/// and out again rounds it by no more than a part in 10,000; the copy is
/// kept for the list. In any other run nothing runs.
#[test]
fn stripes_child() {
    if !crate::tests::own_process(STRIPES_CHILD) {
        return;
    }
    for host in hosts() {
        for (format, greys, mode, least, rounding) in [
            (BYTES, (0.4, 0.2), Mode::Sdr, 1.0 / 255.0, 1.0e-6),
            (FLOATS, (2.0, 0.8), Mode::Linear, 0.001, 1.0e-6),
            (FLOATS, (2.0, 0.8), Mode::Bounded, 0.001, 2.0e-4),
        ] {
            let (found, outcome) = sharpened(&host, format, greys, 1.0, mode);
            assert_eq!(outcome, Ok(true), "{mode:?}");
            for y in ROWS {
                for x in FLAT {
                    let made = at(&found, x, y);
                    assert!(
                        (made - before(format, x, greys)).abs() < rounding,
                        "{mode:?}: the flat part at {x},{y} became {made}"
                    );
                }
            }
            let (largest, share) = changes(&found, (format, greys), STRIPED, least);
            assert!(
                largest > 4.0 * least && share >= 0.25,
                "{mode:?}: the stripes changed by at most {largest}, {share} of them"
            );
        }
    }
}

/// The grey of column `x` of a sunlit picture: 300 on the flat part, then
/// a sawtooth of 100, 300 and 500, one pixel each, whose two sides of every
/// pixel differ as much as each other, so NIS's hold on ringing lets it
/// sharpen there.
fn sunlit(x: u32) -> f32 {
    if x < STRIPES {
        return 300.0;
    }
    match x % 3 {
        0 => 100.0,
        1 => 300.0,
        _ => 500.0,
    }
}

/// The least and the most of the picture whose column `x` is `grey_at(x)`
/// in the three columns around column `x`, which are all the pixels around
/// it as its rows are alike.
fn around(x: u32, grey_at: &dyn Fn(u32) -> f32) -> (f32, f32) {
    (x.saturating_sub(1)..=(x + 1).min(SIDE - 1))
        .map(grey_at)
        .fold((f32::MAX, f32::MIN), |(least, most), value| {
            (least.min(value), most.max(value))
        })
}

/// The whole path of [`sunlit_child`], which
/// [`bounded_sharpening_keeps_sunlit_values_within_their_neighbours`] runs
/// in a process of its own.
const SUNLIT_CHILD: &str = "upscale::sharpen::tests::sunlit_child";

/// [`sunlit_child`] in a process of its own, for the reason
/// [`sharpens_stripes_and_leaves_flat_parts`] gives. It passes.
#[test]
fn bounded_sharpening_keeps_sunlit_values_within_their_neighbours() {
    crate::tests::in_own_process(SUNLIT_CHILD);
}

/// Run by [`bounded_sharpening_keeps_sunlit_values_within_their_neighbours`]
/// alone: on WARP and the card, over a sawtooth as bright as sunlit glass,
/// 100 to 500 where NVIDIA tunes its linear HDR mode for 0 to 12.5, the
/// linear HDR mode at strength 1 raises pixels past every pixel around
/// them, by more than a hundredth, while the bounded mode leaves every
/// pixel between the least and the most of those around it, to a part in
/// 10,000. In any other run nothing runs.
#[test]
fn sunlit_child() {
    if !crate::tests::own_process(SUNLIT_CHILD) {
        return;
    }
    for host in hosts() {
        let (linear, outcome) = sharpened_columns(&host, FLOATS, &sunlit, 1.0, Mode::Linear);
        assert_eq!(outcome, Ok(true));
        let (bounded, outcome) = sharpened_columns(&host, FLOATS, &sunlit, 1.0, Mode::Bounded);
        assert_eq!(outcome, Ok(true));
        let mut raised = 0.0_f32;
        for y in ROWS {
            for x in STRIPED {
                let (least, most) = around(x, &sunlit);
                raised = raised.max(at(&linear, x, y) / most);
                let kept = at(&bounded, x, y);
                assert!(
                    kept >= least * (1.0 - 1.0e-4) && kept <= most * (1.0 + 1.0e-4),
                    "the bounded mode made {kept} at {x},{y}, outside {least} to {most}"
                );
            }
        }
        assert!(
            raised > 1.01,
            "the linear HDR mode raised the sawtooth past those around it by at most {raised}"
        );
    }
}

/// At strength 0 the pass records nothing and the picture comes back as
/// it went in, every pixel.
#[test]
fn strength_zero_leaves_the_picture() {
    for host in hosts() {
        let greys = (0.4, 0.2);
        let (found, outcome) = sharpened(&host, BYTES, greys, 0.0, Mode::Sdr);
        assert_eq!(outcome, Ok(false));
        for y in 0..SIDE {
            for x in 0..SIDE {
                let made = at(&found, x, y);
                assert!(
                    (made - before(BYTES, x, greys)).abs() < 1.0e-6,
                    "{x},{y} became {made}"
                );
            }
        }
    }
}

/// A picture in a format no unordered view stores gives the pass up with
/// the format named, before a kit is compiled or a copy made.
#[test]
fn unstorable_formats_give_the_pass_up() {
    for host in hosts() {
        let shown = picture(&host, SHARED_EXPONENT, false);
        let mut list = HostList::make(&host).unwrap();
        let mut kept = Kept::new();
        let refused = record_on(
            host.device(),
            list.list(),
            &mut kept,
            &shown,
            0x8,
            1.0,
            Mode::Sdr,
        );
        let why = refused.unwrap_err();
        assert!(why.contains("67"), "{why}");
        assert!(kept.kits.iter().all(Option::is_none));
        assert!(kept.held.is_none());
        list.close().unwrap();
    }
}

/// The pass's program in every mode, and its root signature, are ones the
/// build compiled, which the runtime takes under the compatibility layer.
#[test]
fn every_mode_is_built() {
    for mode in Mode::ALL {
        let text = source(mode).unwrap();
        assert!(
            crate::helpers::built(&text, "main", "cs_5_1").is_some(),
            "{mode:?}"
        );
    }
    assert!(crate::helpers::built(super::SIGNATURE, "SIGNATURE", "rootsig_1_1").is_some());
}
