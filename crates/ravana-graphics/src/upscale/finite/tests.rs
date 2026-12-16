//! DLSS's inputs made finite: the jitter, motion scale and exposure each
//! replaced where they are not finite, the formats the pass reads and
//! writes each input in, the states it reads them in and the components it
//! checks, with `RAVANA_DLSS_MOTION_CHECKED` and at 0, its program and root
//! signature compiling, the counts each reading adds, and on WARP and the
//! card, in a process of its own, the pass over colours and motion vectors
//! with NaNs and infinities in the components it checks and in those it
//! does not, a colour's bright texels and those at the top of 16-bit
//! floats counted, and a motion texture of four channels left as before at
//! 0.

use std::sync::atomic::Ordering;

use windows::Win32::Graphics::Direct3D12::{
    D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_DEFAULT,
    D3D12_PLACED_SUBRESOURCE_FOOTPRINT, D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_TEXTURE2D,
    D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_COPY_DEST,
    D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
    D3D12_RESOURCE_STATES, D3D12_SUBRESOURCE_FOOTPRINT, D3D12_TEXTURE_COPY_LOCATION,
    D3D12_TEXTURE_COPY_LOCATION_0, D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
    D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX, ID3D12GraphicsCommandList, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter1, IDXGIFactory4,
};

use super::{
    BRIGHT_AT, COLOUR, COUNTS, DEPTH, INPUTS, Kept, LEFT, LEFT_SAID, MOTION, READINGS, SIGNATURE,
    SOURCE, TOP_AT, added, components, finite_exposure, finite_jitter, finite_motion, floors,
    formats, readable, record_on, replaced, scalars,
};
use crate::draw::clamp::moved;
use crate::host::Host;
use crate::list::host::HostList;
use crate::memory::factory::{self, Buffer, Kind};
use crate::upscale::plan::View;

/// A jitter side that is not finite becomes 0, a motion scale side that is
/// 0 or not finite becomes 1 while a negative one stays, and an exposure
/// that is not finite becomes 1; the sides replaced are counted by their
/// bits.
#[test]
fn makes_the_values_finite() {
    assert_eq!(finite_jitter([f32::NAN, 0.25]), [0.0, 0.25]);
    assert_eq!(
        finite_jitter([f32::INFINITY, f32::NEG_INFINITY]),
        [0.0, 0.0]
    );
    assert_eq!(finite_motion([0.0, -2.0]), [1.0, -2.0]);
    assert_eq!(finite_motion([f32::NAN, f32::INFINITY]), [1.0, 1.0]);
    let exposures = [f32::INFINITY, f32::NAN, 0.0, 2.0].map(finite_exposure);
    assert_eq!(exposures, [1.0, 1.0, 0.0, 2.0]);
    assert_eq!(replaced([f32::NAN, 0.25], [0.0, 0.25]), 1);
    assert_eq!(replaced([0.5, 0.25], [0.5, 0.25]), 0);
}

/// A view and an exposure made finite in place, unless the switch is set
/// off for the test run.
#[test]
fn makes_a_view_finite_in_place() {
    if std::env::var_os("RAVANA_DLSS_FINITE").is_some() {
        return;
    }
    let mut view = View {
        jitter: [f32::NAN, 0.5],
        motion: [0.0, f32::INFINITY],
        render: [8, 8],
        output: [16, 16],
        near: 0.1,
        far: 100.0,
        fov_y: 1.0,
        reset: false,
        flags: 0,
    };
    let mut exposure = f32::NAN;
    scalars(&mut view, &mut exposure);
    assert_eq!(view.jitter, [0.0, 0.5]);
    assert_eq!(view.motion, [1.0, 1.0]);
    assert_eq!(exposure.to_bits(), 1.0_f32.to_bits());
}

/// The colour is read and written in its typed format, sRGB ones and
/// others left out; the depth read as 32-bit floats or the float plane of
/// its typeless format and written as 32-bit floats; the motion vectors in
/// their float format of two channels, and of four only with the switch;
/// anything else left out.
#[test]
fn reads_and_writes_each_input_in_its_format() {
    for checked in [false, true] {
        assert_eq!(formats(COLOUR, 10, checked), Some((10, 10)));
        assert_eq!(formats(COLOUR, 9, checked), Some((10, 10)));
        assert_eq!(formats(COLOUR, 2, checked), Some((2, 2)));
        assert_eq!(formats(COLOUR, 26, checked), Some((26, 26)));
        assert_eq!(formats(COLOUR, 29, checked), None);
        assert_eq!(formats(COLOUR, 41, checked), None);
        assert_eq!(formats(DEPTH, 39, checked), Some((41, 41)));
        assert_eq!(formats(DEPTH, 19, checked), Some((21, 41)));
        assert_eq!(formats(DEPTH, 44, checked), Some((46, 41)));
        assert_eq!(formats(DEPTH, 40, checked), None);
        assert_eq!(formats(DEPTH, 20, checked), None);
        assert_eq!(formats(DEPTH, 10, checked), None);
        assert_eq!(formats(MOTION, 34, checked), Some((34, 34)));
        assert_eq!(formats(MOTION, 33, checked), Some((34, 34)));
        assert_eq!(formats(MOTION, 16, checked), Some((16, 16)));
        assert_eq!(formats(MOTION, 37, checked), None);
        assert_eq!(formats(INPUTS, 10, checked), None);
    }
    assert_eq!(formats(MOTION, 10, true), Some((10, 10)));
    assert_eq!(formats(MOTION, 9, true), Some((10, 10)));
    assert_eq!(formats(MOTION, 2, true), Some((2, 2)));
    assert_eq!(formats(MOTION, 1, true), Some((2, 2)));
    for four in [1, 2, 9, 10] {
        assert_eq!(formats(MOTION, four, false), None, "{four}");
    }
}

/// With the switch the motion vectors are checked in x and y alone, the
/// two DLSS reads, and every other input in all four components; at 0
/// every input in all four, as before.
#[test]
fn checks_the_components_dlss_reads() {
    assert_eq!(components(MOTION, true), 0x3);
    assert_eq!(components(MOTION, false), 0xF);
    for place in [COLOUR, DEPTH] {
        assert_eq!(components(place, true), 0xF);
        assert_eq!(components(place, false), 0xF);
    }
}

/// An input is read in a state holding the one compute shaders read, and
/// in the common state only where the switch takes it; never in a state
/// of writes alone or of pixel shaders' reads alone.
#[test]
fn reads_each_input_in_a_state_compute_shaders_read() {
    for common in [false, true] {
        assert!(readable(0x40, common) && readable(0xC0, common));
        assert!(!readable(0x80, common) && !readable(0x8, common));
        assert!(!readable(0x4, common) && !readable(0x800, common));
        assert_eq!(readable(0, common), common);
    }
}

/// The pass's program and root signature compile.
#[test]
fn the_pass_compiles() {
    ravana_d3d::compile_hlsl(SOURCE, "main", "cs_5_1").unwrap();
    ravana_d3d::compile_hlsl(SIGNATURE, "SIGNATURE", "rootsig_1_1").unwrap();
}

/// A reading adds what each count grew by since the last, which it
/// takes; a count below the last, of a slot not landed yet, adds nothing
/// and is not taken.
#[test]
fn readings_add_what_grew() {
    let mut last = [0; READINGS];
    assert_eq!(added(&mut last, [3, 0, 5, 2, 1]), [3, 0, 5, 2, 1]);
    assert_eq!(added(&mut last, [4, 0, 5, 2, 1]), [1, 0, 0, 0, 0]);
    assert_eq!(added(&mut last, [2, 1, 9, 6, 0]), [0, 1, 4, 4, 0]);
    assert_eq!(last, [4, 1, 9, 6, 1]);
}

/// The colour's texels are counted bright from 1024 and at the top from
/// 65024, the floors of the shaders' events; the depth's and the motion
/// vectors' never are.
#[test]
fn counts_only_the_colour_bright() {
    assert_eq!(floors(COLOUR), [1024.0, 65024.0]);
    for place in [DEPTH, MOTION] {
        assert_eq!(floors(place), [f32::INFINITY; 2]);
    }
}

/// The name of [`finite_child`], which runs in a process of its own.
const FINITE_CHILD: &str = "upscale::finite::tests::finite_child";

/// The side of the test's square textures, in texels.
const SIDE: u32 = 16;

/// The bytes of a row of a test texture as a copy lays it out.
const PITCH: u32 = 256;

/// Four half floats a texel.
const HALVES: i32 = 10;

/// A half float's 1.
const ONE: u16 = 0x3C00;

/// A half float's NaN.
const NOT_A_NUMBER: u16 = 0x7E00;

/// A half float's infinity.
const INFINITY: u16 = 0x7C00;

/// The bits of a half float's exponent, every one set in a value that is
/// not finite.
const HALF_EXPONENT: u16 = 0x7C00;

/// Two half floats a texel, as the motion vectors are.
const PAIRS: i32 = 34;

/// A component of a test texture holding a value that is not finite: its
/// texel's column and row, the component, from x's 0, and the half float
/// it holds in place of 1.
type Broken = (u32, u32, usize, u16);

/// A NaN in x of one texel and an infinity in y of another.
const IN_X_AND_Y: [Broken; 2] = [(3, 2, 0, NOT_A_NUMBER), (10, 7, 1, INFINITY)];

/// A NaN in z of one texel and an infinity in w of another, the two
/// components of the motion vectors DLSS does not read.
const IN_Z_AND_W: [Broken; 2] = [(5, 4, 2, NOT_A_NUMBER), (12, 9, 3, INFINITY)];

/// Finite halves other than 1 a colour holds as they are: 2000 in red, the
/// largest half in green, 65024 in blue, the largest half in alpha alone,
/// and 255.875 in red, so three texels bright, two of them at the top.
const LIT: [Broken; 5] = [
    (1, 1, 0, 0x67D0),
    (2, 2, 1, 0x7BFF),
    (3, 3, 2, 0x7BF0),
    (4, 4, 3, 0x7BFF),
    (5, 5, 0, 0x5BFF),
];

/// The format and channels of a test texture of four half floats.
const FOUR_HALVES: (i32, usize) = (HALVES, 4);

/// The format and channels of one of two half floats, as the motion
/// vectors are.
const TWO_HALVES: (i32, usize) = (PAIRS, 2);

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

/// `buffer` as the copy footprint of a test texture of `format`.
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
                    RowPitch: PITCH,
                },
            },
        },
    }
}

/// The first subresource of `texture`, as a copy names it.
fn whole(texture: &ID3D12Resource) -> D3D12_TEXTURE_COPY_LOCATION {
    D3D12_TEXTURE_COPY_LOCATION {
        pResource: unsafe { std::mem::transmute_copy(texture) },
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            SubresourceIndex: 0,
        },
    }
}

/// The byte of component `channel` of texel `(x, y)` of a texture of
/// `channels` half floats a texel in a buffer laid out as [`footprint`]
/// gives it.
fn place(x: u32, y: u32, channel: usize, channels: usize) -> usize {
    usize::try_from(y * PITCH).unwrap() + (usize::try_from(x).unwrap() * channels + channel) * 2
}

/// A test texture on `host` of `format` and `channels`, every component 1
/// but those `broken` and `glowing` name, in `state`.
fn broken_texture(
    (host, upload, list): (&Host, &Buffer, &ID3D12GraphicsCommandList),
    (format, channels): (i32, usize),
    state: D3D12_RESOURCE_STATES,
    (broken, glowing): (&[Broken], &[Broken]),
) -> ID3D12Resource {
    let start = std::ptr::with_exposed_provenance_mut::<u8>(upload.cpu);
    for y in 0..SIDE {
        for x in 0..SIDE {
            for channel in 0..channels {
                let half = broken
                    .iter()
                    .chain(glowing)
                    .find(|&&(bx, by, bc, _)| (bx, by, bc) == (x, y, channel))
                    .map_or(ONE, |&(.., value)| value);
                let at = place(x, y, channel, channels);
                for (offset, byte) in half.to_le_bytes().into_iter().enumerate() {
                    unsafe { start.wrapping_add(at + offset).write_volatile(byte) };
                }
            }
        }
    }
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
        Flags: D3D12_RESOURCE_FLAG_NONE,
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
    let texture = made.unwrap();
    let into = whole(&texture);
    let from = footprint(upload, format);
    unsafe { list.CopyTextureRegion(&raw const into, 0, 0, 0, &raw const from, None) };
    unsafe {
        list.ResourceBarrier(&[moved(&texture, D3D12_RESOURCE_STATE_COPY_DEST, state)]);
    }
    texture
}

/// [`finite_child`] in a process of its own: WARP's shader compiler can
/// fault beside other tests' work in the shared test process.
#[test]
fn makes_textures_finite_on_the_card() {
    crate::tests::in_own_process(FINITE_CHILD);
}

/// The texture `copy`, of `format` and `channels`, read back on `host`
/// after `list` ran, as its half floats by texel and component.
fn read_back(
    (host, mut list): (&Host, HostList),
    copy: &ID3D12Resource,
    (format, channels): (i32, usize),
) -> Vec<u16> {
    let bytes = u64::from(SIDE * PITCH);
    let back = factory::make(host, Kind::ReadBack, bytes).unwrap();
    let pc: ID3D12GraphicsCommandList = list.list().clone();
    unsafe {
        pc.ResourceBarrier(&[moved(
            copy,
            D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
            D3D12_RESOURCE_STATE_COPY_SOURCE,
        )]);
    }
    let out = footprint(&back, format);
    let read = whole(copy);
    unsafe { pc.CopyTextureRegion(&raw const out, 0, 0, 0, &raw const read, None) };
    list.close().unwrap();
    host.run_now(&[list.command_list()]).unwrap();
    let start = std::ptr::with_exposed_provenance::<u8>(back.cpu);
    let mut halves = Vec::new();
    for y in 0..SIDE {
        for x in 0..SIDE {
            for channel in 0..channels {
                let at = place(x, y, channel, channels);
                halves.push(u16::from_le_bytes([
                    unsafe { start.wrapping_add(at).read_volatile() },
                    unsafe { start.wrapping_add(at + 1).read_volatile() },
                ]));
            }
        }
    }
    halves
}

/// A run of the pass in [`finite_child`].
struct Case {
    /// The input given.
    place: usize,
    /// Its texture's format and channels.
    shape: (i32, usize),
    /// The state DLSS is told it is in.
    state: D3D12_RESOURCE_STATES,
    /// Its components that are not finite.
    broken: &'static [Broken],
    /// Its finite components other than 1.
    lit: &'static [Broken],
    /// The texels the pass counts bright and at the top.
    bright: [u32; 2],
    /// Whether the pass runs as with `RAVANA_DLSS_MOTION_CHECKED`.
    checked: bool,
    /// The texels the pass replaces, none where it leaves the input.
    replaced: Option<u32>,
}

/// The runs of [`finite_child`]. With the switch: colours of four half
/// floats in the state compute shaders read, all four components checked,
/// one with bright texels; motion vectors of two half floats and of four in
/// the common state, checked in x and y alone. At 0: motion vectors of two
/// half floats in that state taken as before, and of four left.
fn cases() -> [Case; 8] {
    let read = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
    let common = D3D12_RESOURCE_STATE_COMMON;
    let case = |place, shape, state, broken, checked, replaced| Case {
        place,
        shape,
        state,
        broken,
        lit: &[],
        bright: [0, 0],
        checked,
        replaced,
    };
    [
        Case {
            lit: &LIT,
            bright: [3, 2],
            ..case(COLOUR, FOUR_HALVES, read, &IN_X_AND_Y, true, Some(2))
        },
        case(COLOUR, FOUR_HALVES, read, &IN_X_AND_Y, true, Some(2)),
        case(COLOUR, FOUR_HALVES, read, &IN_Z_AND_W, true, Some(2)),
        case(MOTION, TWO_HALVES, common, &IN_X_AND_Y, true, Some(2)),
        case(MOTION, FOUR_HALVES, common, &IN_X_AND_Y, true, Some(2)),
        case(MOTION, FOUR_HALVES, common, &IN_Z_AND_W, true, Some(0)),
        case(MOTION, TWO_HALVES, read, &IN_X_AND_Y, false, Some(2)),
        case(MOTION, FOUR_HALVES, read, &IN_Z_AND_W, false, None),
    ]
}

/// Whether the half float `half` is what component `channel` of a texel
/// holds after a pass checking the first `checks` components: 0 for one of
/// them `broken` names, not finite still for another it names, the half
/// `lit` names as it is, else 1.
fn as_wanted(
    half: u16,
    (channel, checks): (usize, usize),
    (broken, lit): (Option<&Broken>, Option<&Broken>),
) -> bool {
    match (broken, lit) {
        (Some(_), _) if channel < checks => half == 0,
        (Some(_), _) => half & HALF_EXPONENT == HALF_EXPONENT,
        (None, Some(&(.., value))) => half == value,
        (None, None) => half == ONE,
    }
}

/// Run by [`makes_textures_finite_on_the_card`] alone: on WARP and the
/// card, each of [`cases`]. A case the pass takes comes out in a copy of
/// its own, told in the state compute shaders read: the components it
/// checks that were not finite are 0, those it does not check are copied
/// as they are, finite ones other than 1 as they are, every other is 1, and
/// its counts give the texels replaced, none for a motion texture of four
/// half floats whose z and w alone are not finite, and the colour's texels
/// bright and at the top. The case it leaves at 0 makes no copy, is
/// counted as left and has no line said. In any other run nothing runs.
#[test]
fn finite_child() {
    if !crate::tests::own_process(FINITE_CHILD) {
        return;
    }
    let read = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
    for host in hosts() {
        for case in cases() {
            let bytes = u64::from(SIDE * PITCH);
            let upload = factory::make(&host, Kind::Upload, bytes).unwrap();
            let mut list = HostList::make(&host).unwrap();
            let pc: ID3D12GraphicsCommandList = list.list().clone();
            let source = broken_texture(
                (&host, &upload, &pc),
                case.shape,
                case.state,
                (case.broken, case.lit),
            );
            let mut kept = Kept::new();
            let mut given = [None, None, None];
            given[case.place] = Some((&source, case.state.0.cast_unsigned()));
            let left = COUNTS[LEFT + case.place].load(Ordering::Relaxed);
            let (swapped, _alive) =
                record_on(host.device(), &pc, &mut kept, (given, 0.0), case.checked).unwrap();
            let left = COUNTS[LEFT + case.place].load(Ordering::Relaxed) - left;
            let place = case.place;
            assert!((0..INPUTS).all(|other| other == place || swapped[other].is_none()));
            let Some(replaced) = case.replaced else {
                assert!(swapped[place].is_none(), "{place}: left");
                assert!(kept.counts.is_none(), "{place}: no pass recorded");
                assert_eq!(left, 1, "{place}: counted as left");
                assert!(!LEFT_SAID[place].load(Ordering::Relaxed));
                list.close().unwrap();
                host.run_now(&[list.command_list()]).unwrap();
                continue;
            };
            assert_eq!(left, 0, "{place}: taken");
            let (copy, told) = swapped[place].clone().unwrap();
            assert_eq!(told, read.0.cast_unsigned());
            let halves = read_back((&host, list), &copy, case.shape);
            let channels = case.shape.1;
            let checks = if place == MOTION && case.checked {
                2
            } else {
                4
            };
            for y in 0..SIDE {
                for x in 0..SIDE {
                    for channel in 0..channels {
                        let at = usize::try_from(y * SIDE + x).unwrap() * channels + channel;
                        let named = |list: &'static [Broken]| {
                            list.iter()
                                .find(|&&(bx, by, bc, _)| (bx, by, bc) == (x, y, channel))
                        };
                        assert!(
                            as_wanted(
                                halves[at],
                                (channel, checks),
                                (named(case.broken), named(case.lit))
                            ),
                            "{place}: {x} {y} {channel}: {:#x}",
                            halves[at]
                        );
                    }
                }
            }
            let counts = kept.counts.as_ref().unwrap();
            let counted = |at: usize| unsafe {
                std::ptr::with_exposed_provenance::<u32>(counts.mapped + 4 * at).read_volatile()
            };
            assert_eq!(counted(place), replaced, "{place}");
            assert_eq!(
                [counted(BRIGHT_AT), counted(TOP_AT)],
                case.bright,
                "{place}"
            );
        }
    }
}
