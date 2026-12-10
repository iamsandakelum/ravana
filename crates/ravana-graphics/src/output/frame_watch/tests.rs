//! The frame watch: off while its switch is unset, what the judge tells and
//! keeps, apart from the card, and the measures the programs take on WARP
//! and the card, the picture's and the sky's, in a process of their own
//! with the switch at 1, with what taking them costs on the card.

use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE, D3D12_HEAP_TYPE_DEFAULT,
    D3D12_HEAP_TYPE_READBACK, D3D12_HEAP_TYPE_UPLOAD, D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
    D3D12_QUERY_HEAP_DESC, D3D12_QUERY_HEAP_TYPE_TIMESTAMP, D3D12_QUERY_TYPE_TIMESTAMP,
    D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_BUFFER, D3D12_RESOURCE_DIMENSION_TEXTURE2D,
    D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_GENERIC_READ,
    D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE, D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,
    D3D12_RESOURCE_STATES, D3D12_TEXTURE_COPY_LOCATION, D3D12_TEXTURE_COPY_LOCATION_0,
    D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT, D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
    D3D12_TEXTURE_LAYOUT_ROW_MAJOR, ID3D12QueryHeap, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter1, IDXGIFactory4,
};

use super::{
    BANDS, Band, DROPS, Fell, Judge, Measure, Reading, Region, Sky, SkyBand, UPPER, WHOLE, Watch,
    depth_view, measure_into,
};
use crate::host::Host;
use crate::output::draw::transition;
use crate::output::draw_tests::{CARD, open_list, run};

/// Pixels a band measures.
const BAND_SAMPLES: u32 = 384;

/// One frame's measures from each band's light on average and its share
/// of black pixels, every pixel finite.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "shares within [0, 1] of 384 pixels"
)]
fn measured(bands: [(f32, f32); BANDS]) -> Measure {
    let mut measure = Measure::default();
    for (band, (mean, black)) in measure.bands.iter_mut().zip(bands) {
        *band = Band {
            samples: BAND_SAMPLES,
            black: (black * BAND_SAMPLES as f32).round() as u32,
            nan: 0,
            inf: 0,
            light: mean * BAND_SAMPLES as f32,
            peak: mean,
        };
    }
    measure
}

/// A lit frame: every band at `light`, a tenth of its pixels black.
fn lit(light: f32) -> Measure {
    measured([(light, 0.1); BANDS])
}

/// A frame of the world, frame `frame` of 5,000 draws, measuring `measure`,
/// its depth not read.
const fn world(frame: u64, measure: Measure) -> Reading {
    Reading {
        frame,
        measure,
        draws: 5000,
        exposure: Some(1.5),
        sky: None,
        dropped: [0; DROPS],
    }
}

/// A frame of the world, as [`world`], whose depth read `sky`.
const fn under(frame: u64, measure: Measure, sky: Sky) -> Reading {
    Reading {
        sky: Some(sky),
        ..world(frame, measure)
    }
}

/// A sky of `share` of the points, every band alike, at `light` on
/// average.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "shares within [0, 1] of 384 points"
)]
fn sky(share: f32, light: f32) -> Sky {
    let points = (share * BAND_SAMPLES as f32).round() as u32;
    Sky {
        bands: [SkyBand {
            points,
            light: light * points as f32,
        }; BANDS],
    }
}

/// A dusk skyline: the upper bands a third to two fifths dark under the
/// sky, the rest mostly dark buildings.
fn dusk() -> Measure {
    measured([
        (0.05, 0.3),
        (0.04, 0.4),
        (0.01, 0.7),
        (0.01, 0.8),
        (0.01, 0.8),
        (0.01, 0.8),
    ])
}

/// The judge's verdict on frames `from` on, one a frame, each of
/// `measures`, all at `now`; the last verdict.
fn judged(judge: &mut Judge, from: u64, measures: &[Measure], now: Instant) -> Option<Fell> {
    let mut last = None;
    for (frame, measure) in (from..).zip(measures) {
        last = judge
            .judge(world(frame, *measure), now)
            .map(|verdict| verdict.fell);
    }
    last
}

/// The words a program stores read back as its bands: counts packed ten
/// bits each, light and brightest light as floats, pixels last; regions
/// add bands, their light on average over the finite pixels.
#[test]
fn measures_read_as_the_program_stores_them() {
    let mut words = [0_u32; BANDS * 4];
    words[0] = 0x17C | (0x2 << 10) | (0x1 << 20);
    words[1] = 2.5_f32.to_bits();
    words[2] = 0.75_f32.to_bits();
    words[3] = BAND_SAMPLES;
    words[4..8].copy_from_slice(&[0, 0.0_f32.to_bits(), 0.0_f32.to_bits(), BAND_SAMPLES]);
    let measure = Measure::of_words(&words);
    assert_eq!(
        measure.bands[0],
        Band {
            samples: BAND_SAMPLES,
            black: 380,
            nan: 2,
            inf: 1,
            light: 2.5,
            peak: 0.75,
        }
    );
    let upper = measure.region(UPPER);
    assert_eq!(
        upper,
        Region {
            samples: 2 * BAND_SAMPLES,
            black: 380,
            non_finite: 3,
            light: 2.5,
        }
    );
    assert!((upper.mean() - 2.5 / 765.0).abs() < 1e-6);
    assert!((upper.black_share() - 380.0 / 768.0).abs() < 1e-6);
    assert!(Region::default().mean().abs() < f32::EPSILON);
}

/// A frame of the world turning mostly black after three normal ones is
/// told, said at once and kept whole; the black frames after it are not
/// told again, nor is the next fall within a second; three normal frames
/// later one is told once a second has passed but kept only a minute after
/// the last kept, and never past the third kept.
#[test]
fn a_fall_after_normal_frames_is_told_and_kept() {
    let start = Instant::now();
    let mut judge = Judge::default();
    let normal = [lit(0.4), lit(0.42), lit(0.41)];
    assert_eq!(judged(&mut judge, 1, &normal, start), None);
    let verdict = judge
        .judge(world(4, measured([(0.0, 1.0); BANDS])), start)
        .unwrap();
    assert_eq!(verdict.fell, Fell::Whole);
    assert!(verdict.say && verdict.capture);
    assert_eq!(verdict.before.len(), 3);
    assert_eq!(verdict.before[0].frame, 1);
    assert_eq!(
        judged(&mut judge, 5, &[measured([(0.0, 1.0); BANDS])], start),
        None
    );
    let soon = start + Duration::from_millis(500);
    assert_eq!(judged(&mut judge, 6, &normal, soon), None);
    let verdict = judge
        .judge(world(9, measured([(0.0, 1.0); BANDS])), soon)
        .unwrap();
    assert!(!verdict.say && !verdict.capture);
    let later = start + Duration::from_secs(2);
    assert_eq!(judged(&mut judge, 10, &normal, later), None);
    let verdict = judge
        .judge(world(13, measured([(0.0, 1.0); BANDS])), later)
        .unwrap();
    assert!(verdict.say && !verdict.capture);
    assert_eq!(verdict.unsaid, 1);
    for minute in 1..=4_u64 {
        let at = start + Duration::from_secs(61 * minute);
        let first = 20 * minute;
        assert_eq!(judged(&mut judge, first, &normal, at), None);
        let verdict = judge
            .judge(world(first + 3, measured([(0.0, 1.0); BANDS])), at)
            .unwrap();
        assert!(verdict.say);
        assert_eq!(verdict.capture, minute < 3, "{minute}");
    }
}

/// The words the sky's program stores read back as its bands, two a band,
/// its points then their light; its share is of the 2,304 points measured,
/// its light the average over its points, none without any; depth formats
/// read as their first plane's float, colours not at all.
#[test]
fn skies_read_as_their_program_stores_them() {
    let mut words = [0_u32; BANDS * 2];
    words[0] = 384;
    words[1] = 96.0_f32.to_bits();
    words[2] = 192;
    words[3] = 48.0_f32.to_bits();
    let read = Sky::of_words(&words);
    assert_eq!(
        read.bands[0],
        SkyBand {
            points: 384,
            light: 96.0,
        }
    );
    assert_eq!(read.points(), 576);
    assert!((read.share() - 0.25).abs() < 1e-6);
    assert!((read.mean() - 0.25).abs() < 1e-6);
    assert!(Sky::default().mean().abs() < f32::EPSILON);
    assert_eq!(
        [19, 20, 39, 40, 41, 44, 45, 53, 55].map(depth_view),
        [
            Some(21),
            Some(21),
            Some(41),
            Some(41),
            Some(41),
            Some(46),
            Some(46),
            Some(56),
            Some(56)
        ]
    );
    assert_eq!([10, 28, 54, 2].map(depth_view), [None; 4]);
}

/// The sky turning dark while it holds its share, after three frames that
/// showed it lit, is told as its fall and kept, whatever the light of the
/// rest, here a dusk skyline of dark buildings under a third of sky. Not
/// falls: a sky keeping more than a fifth of its light; one that lost its
/// share, as when the camera looks down; a sky never lit, or too small to
/// count; and frames whose depth was not read.
#[test]
fn the_sky_falls_while_its_share_holds() {
    let now = Instant::now();
    let lit_sky = sky(0.3, 0.2);
    let fall = |judge: &mut Judge, before: Sky, after: Sky| {
        for frame in 1..=3 {
            assert_eq!(judge.judge(under(frame, dusk(), before), now), None);
        }
        judge
            .judge(under(4, dusk(), after), now)
            .map(|verdict| verdict.fell)
    };
    let mut judge = Judge::default();
    for frame in 1..=3 {
        assert_eq!(judge.judge(under(frame, dusk(), lit_sky), now), None);
    }
    let verdict = judge.judge(under(4, dusk(), sky(0.29, 0.03)), now).unwrap();
    assert_eq!(verdict.fell, Fell::Sky);
    assert!(verdict.say && verdict.capture);
    assert_eq!(verdict.before.len(), 3);
    assert_eq!(fall(&mut Judge::default(), lit_sky, sky(0.3, 0.05)), None);
    assert_eq!(fall(&mut Judge::default(), lit_sky, sky(0.1, 0.0)), None);
    assert_eq!(
        fall(&mut Judge::default(), sky(0.3, 0.005), sky(0.3, 0.0)),
        None
    );
    assert_eq!(
        fall(&mut Judge::default(), sky(0.02, 0.5), sky(0.02, 0.0)),
        None
    );
    let mut judge = Judge::default();
    assert_eq!(judged(&mut judge, 1, &[dusk(), dusk(), dusk()], now), None);
    assert_eq!(judge.judge(under(4, dusk(), sky(0.3, 0.0)), now), None);
}

/// The sky's falls keep more frames whole while they repeat: falls every
/// half minute keep a frame a minute, past the three of any other fall,
/// one more for each fall within a minute of the one before, up to ten in
/// all; sky falls a minute and a half apart keep three, as do the
/// picture's own falls every half minute.
#[test]
fn repeated_sky_falls_keep_more_frames() {
    let start = Instant::now();
    let kept = |gap: u64, dark: Reading| {
        let mut judge = Judge::default();
        let mut kept = 0;
        for fall in 0..40_u64 {
            let at = start + Duration::from_secs(gap * fall);
            let first = 10 * fall + 1;
            for frame in first..first + 3 {
                assert_eq!(judge.judge(under(frame, dusk(), sky(0.3, 0.2)), at), None);
            }
            let verdict = judge
                .judge(
                    Reading {
                        frame: first + 3,
                        ..dark
                    },
                    at,
                )
                .unwrap();
            kept += u32::from(verdict.capture);
        }
        kept
    };
    let dark_sky = under(0, dusk(), sky(0.3, 0.01));
    assert_eq!(kept(30, dark_sky), 10);
    assert_eq!(kept(90, dark_sky), 3);
    let black = under(0, measured([(0.0, 1.0); BANDS]), sky(0.3, 0.2));
    assert_eq!(kept(30, black), 3);
}

/// The upper third alone turning mostly black is told as the upper third;
/// a frame holding NaN or infinity after clean ones as that, whatever its
/// light; and one of the whole picture is told as the whole picture.
#[test]
fn tells_what_fell() {
    let now = Instant::now();
    let normal = [lit(0.4), lit(0.4), lit(0.4)];
    let mut judge = Judge::default();
    let sky = measured([
        (0.0, 1.0),
        (0.001, 0.97),
        (0.3, 0.1),
        (0.3, 0.1),
        (0.3, 0.1),
        (0.3, 0.1),
    ]);
    assert_eq!(judged(&mut judge, 1, &normal, now), None);
    assert_eq!(judged(&mut judge, 4, &[sky], now), Some(Fell::Upper));
    let mut judge = Judge::default();
    let mut held = lit(0.4);
    held.bands[3].nan = 5;
    assert_eq!(judged(&mut judge, 1, &normal, now), None);
    assert_eq!(judged(&mut judge, 4, &[held], now), Some(Fell::NonFinite));
    let mut judge = Judge::default();
    assert_eq!(judged(&mut judge, 1, &normal, now), None);
    assert_eq!(
        judged(&mut judge, 4, &[measured([(0.005, 0.95); BANDS])], now),
        Some(Fell::Whole)
    );
}

/// Not falls: a fade, each frame two thirds of the last; a sky dark
/// already, as at night; a black frame after a frame not of the world, as
/// a loading screen, or after frames that do not follow it; a frame that
/// keeps a quarter of the light; and NaN after frames that held it too.
#[test]
fn fades_nights_and_loading_screens_are_not_falls() {
    let now = Instant::now();
    let black = measured([(0.0, 1.0); BANDS]);
    let fade: Vec<Measure> = (0..12)
        .map(|step| {
            let light = 0.4 * (2.0_f32 / 3.0).powi(step);
            let share = if light < 0.03 { 1.0 } else { 0.1 };
            measured([(light, share); BANDS])
        })
        .collect();
    assert_eq!(judged(&mut Judge::default(), 1, &fade, now), None);
    let night = measured([
        (0.01, 0.8),
        (0.01, 0.8),
        (0.3, 0.1),
        (0.3, 0.1),
        (0.3, 0.1),
        (0.3, 0.1),
    ]);
    let dark_sky = measured([
        (0.0, 1.0),
        (0.0, 1.0),
        (0.3, 0.1),
        (0.3, 0.1),
        (0.3, 0.1),
        (0.3, 0.1),
    ]);
    assert_eq!(
        judged(
            &mut Judge::default(),
            1,
            &[night, night, night, dark_sky],
            now
        ),
        None
    );
    let mut judge = Judge::default();
    assert_eq!(
        judged(&mut judge, 1, &[lit(0.4), lit(0.4), lit(0.4)], now),
        None
    );
    let loading = Reading {
        draws: 40,
        ..world(4, lit(0.4))
    };
    assert_eq!(judge.judge(loading, now), None);
    assert_eq!(judge.judge(world(5, black), now), None);
    let mut judge = Judge::default();
    assert_eq!(
        judged(&mut judge, 1, &[lit(0.4), lit(0.4), lit(0.4)], now),
        None
    );
    assert_eq!(judge.judge(world(20, black), now), None);
    let mut judge = Judge::default();
    let dim = measured([(0.1, 0.92); BANDS]);
    assert_eq!(
        judged(&mut judge, 1, &[lit(0.4), lit(0.4), lit(0.4), dim], now),
        None
    );
    let mut held = lit(0.4);
    held.bands[0].inf = 1;
    held.bands[0].light = 0.4 * 383.0;
    let mut judge = Judge::default();
    assert_eq!(judged(&mut judge, 1, &[held, held, held, held], now), None);
}

/// With the switch unset, its default, no present slot opens for a
/// measure, so no frame is watched.
#[test]
fn frames_are_not_watched_unless_asked() {
    if std::env::var_os("RAVANA_FRAME_WATCH").is_some() {
        return;
    }
    let watch = Watch::default();
    assert!((0..super::SLOTS).all(|slot| !watch.open(slot)));
}

/// The name of [`pictures_child`], which runs in a process of its own.
const PICTURES_CHILD: &str = "output::frame_watch::tests::pictures_child";

/// The name of [`sky_child`], which runs in a process of its own.
const SKY_CHILD: &str = "output::frame_watch::tests::sky_child";

/// The switch that turns the watch on, for the tests that record
/// through it.
const WATCHING: [(&str, &str); 1] = [("RAVANA_FRAME_WATCH", "1")];

/// Windows' software adapter and the card, each a host of its own.
fn hosts() -> Vec<(Host, bool)> {
    let factory: Option<IDXGIFactory4> =
        unsafe { CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)) }.ok();
    let warp: Option<IDXGIAdapter1> =
        factory.and_then(|factory| unsafe { factory.EnumWarpAdapter() }.ok());
    let card = crate::adapter::chosen().map(|card| card.adapter);
    let hosts: Vec<(Host, bool)> = [(warp, false), (card, true)]
        .into_iter()
        .filter_map(|(adapter, card)| Some((Host::on(Some(&adapter?)).ok()?, card)))
        .collect();
    assert!(!hosts.is_empty());
    hosts
}

/// A committed resource of `description` in `heap`, in `state`.
fn committed(
    host: &Host,
    description: &D3D12_RESOURCE_DESC,
    heap: D3D12_HEAP_TYPE,
    state: D3D12_RESOURCE_STATES,
) -> ID3D12Resource {
    let properties = D3D12_HEAP_PROPERTIES {
        Type: heap,
        ..Default::default()
    };
    let mut made: Option<ID3D12Resource> = None;
    unsafe {
        host.device().CreateCommittedResource(
            &raw const properties,
            D3D12_HEAP_FLAG_NONE,
            description,
            state,
            None,
            &raw mut made,
        )
    }
    .unwrap();
    made.unwrap()
}

/// A buffer of `bytes` in `heap`, in `state`.
fn buffer(
    host: &Host,
    bytes: u64,
    heap: D3D12_HEAP_TYPE,
    state: D3D12_RESOURCE_STATES,
) -> ID3D12Resource {
    let description = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: bytes,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    committed(host, &description, heap, state)
}

/// A picture of `size` in 16-bit floats whose texel at each column and row
/// `texel` gives, in the pixel shader resource state.
fn picture(host: &Host, size: (u32, u32), texel: impl Fn(u32, u32) -> [u16; 4]) -> ID3D12Resource {
    let description = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: u64::from(size.0),
        Height: size.1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT(10),
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        ..Default::default()
    };
    let made = committed(
        host,
        &description,
        D3D12_HEAP_TYPE_DEFAULT,
        D3D12_RESOURCE_STATE_COPY_DEST,
    );
    let mut layout = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
    let mut total = 0_u64;
    unsafe {
        host.device().GetCopyableFootprints(
            &raw const description,
            0,
            1,
            0,
            Some(&raw mut layout),
            None,
            None,
            Some(&raw mut total),
        );
    }
    let upload = buffer(
        host,
        total,
        D3D12_HEAP_TYPE_UPLOAD,
        D3D12_RESOURCE_STATE_GENERIC_READ,
    );
    let mut mapped: *mut c_void = std::ptr::null_mut();
    unsafe { upload.Map(0, None, Some(&raw mut mapped)) }.unwrap();
    let pitch = usize::try_from(layout.Footprint.RowPitch).unwrap();
    for row in 0..size.1 {
        for column in 0..size.0 {
            let bytes: Vec<u8> = texel(column, row)
                .into_iter()
                .flat_map(u16::to_le_bytes)
                .collect();
            let at = usize::try_from(row).unwrap() * pitch + usize::try_from(column).unwrap() * 8;
            let place = unsafe { mapped.cast::<u8>().add(at) };
            unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), place, 8) };
        }
    }
    unsafe { upload.Unmap(0, None) };
    let (_allocator, list) = open_list(host);
    let mut destination = D3D12_TEXTURE_COPY_LOCATION {
        pResource: ManuallyDrop::new(Some(made.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            SubresourceIndex: 0,
        },
    };
    let mut source = D3D12_TEXTURE_COPY_LOCATION {
        pResource: ManuallyDrop::new(Some(upload.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            PlacedFootprint: layout,
        },
    };
    let readable = transition(
        &made,
        D3D12_RESOURCE_STATE_COPY_DEST,
        D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,
    );
    unsafe { list.CopyTextureRegion(&raw const destination, 0, 0, 0, &raw const source, None) };
    unsafe { list.ResourceBarrier(&[readable]) };
    run(host, &list);
    unsafe { ManuallyDrop::drop(&mut destination.pResource) };
    unsafe { ManuallyDrop::drop(&mut source.pResource) };
    made
}

/// One, as a 16-bit float.
const ONE_HALF: u16 = 0x3800;

/// A quarter, as a 16-bit float.
const QUARTER_HALF: u16 = 0x3400;

/// A depth of `size` in 32-bit floats whose value at each column and row
/// `value` gives, in the state compute programs read it in.
fn depth(host: &Host, size: (u32, u32), value: impl Fn(u32, u32) -> f32) -> ID3D12Resource {
    let description = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: u64::from(size.0),
        Height: size.1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT(41),
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        ..Default::default()
    };
    let made = committed(
        host,
        &description,
        D3D12_HEAP_TYPE_DEFAULT,
        D3D12_RESOURCE_STATE_COPY_DEST,
    );
    let mut layout = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
    let mut total = 0_u64;
    unsafe {
        host.device().GetCopyableFootprints(
            &raw const description,
            0,
            1,
            0,
            Some(&raw mut layout),
            None,
            None,
            Some(&raw mut total),
        );
    }
    let upload = buffer(
        host,
        total,
        D3D12_HEAP_TYPE_UPLOAD,
        D3D12_RESOURCE_STATE_GENERIC_READ,
    );
    let mut mapped: *mut c_void = std::ptr::null_mut();
    unsafe { upload.Map(0, None, Some(&raw mut mapped)) }.unwrap();
    let pitch = usize::try_from(layout.Footprint.RowPitch).unwrap();
    for row in 0..size.1 {
        for column in 0..size.0 {
            let bytes = value(column, row).to_le_bytes();
            let at = usize::try_from(row).unwrap() * pitch + usize::try_from(column).unwrap() * 4;
            let place = unsafe { mapped.cast::<u8>().add(at) };
            unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), place, 4) };
        }
    }
    unsafe { upload.Unmap(0, None) };
    let (_allocator, list) = open_list(host);
    let mut destination = D3D12_TEXTURE_COPY_LOCATION {
        pResource: ManuallyDrop::new(Some(made.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            SubresourceIndex: 0,
        },
    };
    let mut source = D3D12_TEXTURE_COPY_LOCATION {
        pResource: ManuallyDrop::new(Some(upload.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            PlacedFootprint: layout,
        },
    };
    let readable = transition(
        &made,
        D3D12_RESOURCE_STATE_COPY_DEST,
        D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
    );
    unsafe { list.CopyTextureRegion(&raw const destination, 0, 0, 0, &raw const source, None) };
    unsafe { list.ResourceBarrier(&[readable]) };
    run(host, &list);
    unsafe { ManuallyDrop::drop(&mut destination.pResource) };
    unsafe { ManuallyDrop::drop(&mut source.pResource) };
    made
}

/// A NaN, as a 16-bit float.
const NAN_HALF: u16 = 0x7E00;

/// Infinity, as a 16-bit float.
const INFINITE_HALF: u16 = 0x7C00;

/// On WARP and the card, a picture 128 by 72 measured from the pixel
/// shader resource state, left in it: its upper third, black, reads every
/// pixel black and no light; the bands below read every pixel at one half,
/// none black, a row of NaNs counted in the fourth band and a row of
/// infinities in the sixth, each left out of the light; the measure reads
/// once its list is waited for, and only once, its frame and draws kept
/// with it: [`pictures_child`] in a process of its own with the watch on,
/// the card held meanwhile.
#[test]
fn measures_pictures_on_the_card() {
    let _turn = CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    crate::tests::in_own_process_with(PICTURES_CHILD, &WATCHING);
}

/// Run by [`measures_pictures_on_the_card`] alone; in any other run
/// nothing runs.
#[test]
fn pictures_child() {
    if !crate::tests::own_process(PICTURES_CHILD) {
        return;
    }
    for (host, _) in hosts() {
        let texture = picture(&host, (128, 72), |_, row| match row {
            0..24 => [0, 0, 0, 0x3C00],
            37 => [NAN_HALF, ONE_HALF, ONE_HALF, 0x3C00],
            61 => [INFINITE_HALF, ONE_HALF, ONE_HALF, 0x3C00],
            _ => [ONE_HALF, ONE_HALF, ONE_HALF, 0x3C00],
        });
        let mut watch = Watch::default();
        let (_allocator, list) = open_list(&host);
        let shown = (&texture, D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE, 10);
        let entry = watch.record(&host, &list, shown, (1, 77, 4321)).unwrap();
        assert_eq!(watch.read(0), Vec::new());
        run(&host, &list);
        watch.sent(Some(entry), None);
        let read = watch.read(0);
        assert_eq!(read.len(), 1);
        assert_eq!(watch.read(u64::MAX), Vec::new());
        let reading = read[0];
        assert_eq!((reading.frame, reading.draws), (77, 4321));
        let bands = reading.measure.bands;
        for band in &bands[..2] {
            assert_eq!(
                (band.samples, band.black, band.nan, band.inf),
                (BAND_SAMPLES, BAND_SAMPLES, 0, 0)
            );
            assert!(band.light.abs() < 1e-6);
        }
        for (index, band) in bands.iter().enumerate().skip(2) {
            let (nan, inf) = match index {
                3 => (64, 0),
                5 => (0, 64),
                _ => (0, 0),
            };
            assert_eq!(
                (band.samples, band.black, band.nan, band.inf),
                (BAND_SAMPLES, 0, nan, inf),
                "{index}"
            );
            let finite = f32::from(u16::try_from(BAND_SAMPLES - nan - inf).unwrap());
            assert!((band.light - 0.5 * finite).abs() < 1e-2, "{index}");
            assert!((band.peak - 0.5).abs() < 1e-3, "{index}");
        }
        let whole = reading.measure.region(WHOLE);
        assert_eq!(whole.non_finite, 128);
    }
}

/// On WARP and the card, a picture of 128 by 72 measured with a depth of
/// 64 by 36 whose upper third is 0, the sky: the two upper bands read every
/// point sky and the picture's light there, a half, the bands below none;
/// read once its list is waited for, a third of the points at a half on
/// average; the same picture measured with no depth reads no sky:
/// [`sky_child`] in a process of its own with the watch on, the card held
/// meanwhile.
#[test]
fn measures_the_sky_on_the_card() {
    let _turn = CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    crate::tests::in_own_process_with(SKY_CHILD, &WATCHING);
}

/// Run by [`measures_the_sky_on_the_card`] alone; in any other run
/// nothing runs.
#[test]
fn sky_child() {
    if !crate::tests::own_process(SKY_CHILD) {
        return;
    }
    for (host, _) in hosts() {
        let texture = picture(&host, (128, 72), |_, row| {
            if row < 24 {
                [ONE_HALF, ONE_HALF, ONE_HALF, 0x3C00]
            } else {
                [QUARTER_HALF, QUARTER_HALF, QUARTER_HALF, 0x3C00]
            }
        });
        let ground = depth(&host, (64, 36), |_, row| if row < 12 { 0.0 } else { 0.5 });
        let mut watch = Watch::default();
        let (_allocator, list) = open_list(&host);
        let shown = (&texture, D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE, 10);
        let entry = watch
            .record_with(&host, &list, (shown, Some((&ground, 41))), (1, 78, 4321))
            .unwrap();
        run(&host, &list);
        watch.sent(Some(entry), None);
        let read = watch.read(0);
        assert_eq!(read.len(), 1);
        let seen = read[0].sky.unwrap();
        for band in &seen.bands[..2] {
            assert_eq!(band.points, BAND_SAMPLES);
            assert!((band.light - 192.0).abs() < 0.5, "{band:?}");
        }
        for band in &seen.bands[2..] {
            assert_eq!(band.points, 0);
            assert!(band.light.abs() < 1e-6);
        }
        assert!((seen.share() - 1.0 / 3.0).abs() < 1e-6);
        assert!((seen.mean() - 0.5).abs() < 1e-3);
        let (_allocator, list) = open_list(&host);
        let entry = watch.record(&host, &list, shown, (1, 79, 4321)).unwrap();
        run(&host, &list);
        watch.sent(Some(entry), None);
        let read = watch.read(0);
        assert_eq!(read.len(), 1);
        assert_eq!(read[0].sky, None);
    }
}

/// On the card, measuring a 2560 by 1440 picture of 16-bit floats takes
/// well under a tenth of a millisecond, timed by the card's own clock
/// around the program, the best of five.
#[test]
#[expect(clippy::print_stdout, reason = "the time taken is the test's record")]
fn measuring_costs_little_on_the_card() {
    let _turn = CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    for (host, card) in hosts() {
        if !card {
            continue;
        }
        let texture = picture(&host, (2560, 1440), |column, row| {
            [
                ONE_HALF,
                u16::try_from((column + row) % 0x3000).unwrap(),
                0,
                0x3C00,
            ]
        });
        let made = super::Made::new(&host).unwrap();
        let heap = D3D12_QUERY_HEAP_DESC {
            Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP,
            Count: 2,
            NodeMask: 0,
        };
        let mut queries: Option<ID3D12QueryHeap> = None;
        unsafe {
            host.device()
                .CreateQueryHeap(&raw const heap, &raw mut queries)
        }
        .unwrap();
        let queries = queries.unwrap();
        let stamps = buffer(
            &host,
            16,
            D3D12_HEAP_TYPE_READBACK,
            D3D12_RESOURCE_STATE_COPY_DEST,
        );
        let frequency = unsafe { host.queue().GetTimestampFrequency() }.unwrap();
        let mut best = f64::MAX;
        for _ in 0..5 {
            let (_allocator, list) = open_list(&host);
            unsafe { list.EndQuery(&queries, D3D12_QUERY_TYPE_TIMESTAMP, 0) };
            let shown = (&texture, D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE, 10);
            assert_eq!(
                measure_into(&made, &list, (shown, None), (0, 0)),
                Some(false)
            );
            unsafe { list.EndQuery(&queries, D3D12_QUERY_TYPE_TIMESTAMP, 1) };
            unsafe {
                list.ResolveQueryData(&queries, D3D12_QUERY_TYPE_TIMESTAMP, 0, 2, &stamps, 0);
            }
            run(&host, &list);
            let mut mapped: *mut c_void = std::ptr::null_mut();
            unsafe { stamps.Map(0, None, Some(&raw mut mapped)) }.unwrap();
            let [begun, ended] = unsafe { mapped.cast::<[u64; 2]>().read() };
            unsafe { stamps.Unmap(0, None) };
            #[expect(clippy::cast_precision_loss, reason = "ticks of one dispatch")]
            let seconds = ended.saturating_sub(begun) as f64 / frequency as f64;
            best = best.min(seconds);
        }
        println!(
            "the frame watch's measure took {:.1} us at best",
            best * 1e6
        );
        assert!(best < 1e-4, "{best}");
    }
}
