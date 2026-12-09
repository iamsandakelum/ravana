//! DLSS's inputs made finite: the jitter, motion scale and exposure each
//! replaced where they are not finite, the formats the pass reads and
//! writes each input in, its program and root signature compiling, the
//! counts each reading adds, and on WARP and the card the pass over a
//! colour with a NaN and an infinity in it, in a process of its own.

use windows::Win32::Graphics::Direct3D12::{
    D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_DEFAULT,
    D3D12_PLACED_SUBRESOURCE_FOOTPRINT, D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_TEXTURE2D,
    D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COPY_SOURCE,
    D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE, D3D12_SUBRESOURCE_FOOTPRINT,
    D3D12_TEXTURE_COPY_LOCATION, D3D12_TEXTURE_COPY_LOCATION_0,
    D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT, D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
    ID3D12GraphicsCommandList, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter1, IDXGIFactory4,
};

use super::{
    COLOUR, DEPTH, INPUTS, Kept, MOTION, SIGNATURE, SOURCE, added, finite_exposure, finite_jitter,
    finite_motion, formats, record_on, replaced, scalars,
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
/// their two-channel float format; anything else left out.
#[test]
fn reads_and_writes_each_input_in_its_format() {
    assert_eq!(formats(COLOUR, 10), Some((10, 10)));
    assert_eq!(formats(COLOUR, 9), Some((10, 10)));
    assert_eq!(formats(COLOUR, 26), Some((26, 26)));
    assert_eq!(formats(COLOUR, 29), None);
    assert_eq!(formats(COLOUR, 41), None);
    assert_eq!(formats(DEPTH, 39), Some((41, 41)));
    assert_eq!(formats(DEPTH, 19), Some((21, 41)));
    assert_eq!(formats(DEPTH, 44), Some((46, 41)));
    assert_eq!(formats(DEPTH, 40), None);
    assert_eq!(formats(DEPTH, 20), None);
    assert_eq!(formats(MOTION, 34), Some((34, 34)));
    assert_eq!(formats(MOTION, 33), Some((34, 34)));
    assert_eq!(formats(MOTION, 16), Some((16, 16)));
    assert_eq!(formats(MOTION, 10), None);
    assert_eq!(formats(INPUTS, 10), None);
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
    let mut last = [0; INPUTS];
    assert_eq!(added(&mut last, [3, 0, 5]), [3, 0, 5]);
    assert_eq!(added(&mut last, [4, 0, 5]), [1, 0, 0]);
    assert_eq!(added(&mut last, [2, 1, 9]), [0, 1, 4]);
    assert_eq!(last, [4, 1, 9]);
}

/// The name of [`finite_child`], which runs in a process of its own.
const FINITE_CHILD: &str = "upscale::finite::tests::finite_child";

/// The side of the test's square colour, in texels.
const SIDE: u32 = 16;

/// The bytes of a row of the test's colour as a copy lays it out.
const PITCH: u32 = 256;

/// Four half floats a texel.
const HALVES: i32 = 10;

/// A half float's 1.
const ONE: u16 = 0x3C00;

/// A half float's NaN.
const NOT_A_NUMBER: u16 = 0x7E00;

/// A half float's infinity.
const INFINITY: u16 = 0x7C00;

/// The texels of the test's colour that hold a component that is not
/// finite: the red of one and the green of the other.
const BROKEN: [(u32, u32, usize, u16); 2] = [(3, 2, 0, NOT_A_NUMBER), (10, 7, 1, INFINITY)];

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

/// `buffer` as the copy footprint of the test's colour.
fn footprint(buffer: &Buffer) -> D3D12_TEXTURE_COPY_LOCATION {
    D3D12_TEXTURE_COPY_LOCATION {
        pResource: unsafe { std::mem::transmute_copy(&buffer.resource) },
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                Offset: 0,
                Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                    Format: DXGI_FORMAT(HALVES),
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

/// The byte of component `channel` of texel `(x, y)` in a buffer laid out
/// as [`footprint`] gives it.
fn place(x: u32, y: u32, channel: usize) -> usize {
    usize::try_from(y * PITCH + x * 8).unwrap() + channel * 2
}

/// The test's colour on `host`, every component 1 but those [`BROKEN`]
/// names, in the state a compute shader reads it in.
fn colour(host: &Host, upload: &Buffer, list: &ID3D12GraphicsCommandList) -> ID3D12Resource {
    let start = std::ptr::with_exposed_provenance_mut::<u8>(upload.cpu);
    for y in 0..SIDE {
        for x in 0..SIDE {
            for channel in 0..4 {
                let half = BROKEN
                    .iter()
                    .find(|&&(bx, by, bc, _)| (bx, by, bc) == (x, y, channel))
                    .map_or(ONE, |&(.., value)| value);
                let at = place(x, y, channel);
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
        Format: DXGI_FORMAT(HALVES),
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
    let from = footprint(upload);
    unsafe { list.CopyTextureRegion(&raw const into, 0, 0, 0, &raw const from, None) };
    unsafe {
        list.ResourceBarrier(&[moved(
            &texture,
            D3D12_RESOURCE_STATE_COPY_DEST,
            D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
        )]);
    }
    texture
}

/// [`finite_child`] in a process of its own: WARP's shader compiler can
/// fault beside other tests' work in the shared test process.
#[test]
fn makes_textures_finite_on_the_card() {
    crate::tests::in_own_process(FINITE_CHILD);
}

/// Run by [`makes_textures_finite_on_the_card`] alone: on WARP and the
/// card, the pass copies a colour of half floats whose red is NaN in one
/// texel and whose green is infinite in another into a copy of its own
/// with those two components 0 and every other as it was, and its counts
/// say two colour texels were replaced. In any other run nothing runs.
#[test]
fn finite_child() {
    if !crate::tests::own_process(FINITE_CHILD) {
        return;
    }
    for host in hosts() {
        let bytes = u64::from(SIDE * PITCH);
        let upload = factory::make(&host, Kind::Upload, bytes).unwrap();
        let back = factory::make(&host, Kind::ReadBack, bytes).unwrap();
        let mut list = HostList::make(&host).unwrap();
        let pc: ID3D12GraphicsCommandList = list.list().clone();
        let source = colour(&host, &upload, &pc);
        let mut kept = Kept::new();
        let inputs = [
            Some((
                &source,
                D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE
                    .0
                    .cast_unsigned(),
            )),
            None,
            None,
        ];
        let (swapped, _alive) = record_on(host.device(), &pc, &mut kept, (inputs, 0.0)).unwrap();
        let (copy, state) = swapped[COLOUR].clone().unwrap();
        assert_eq!(
            state,
            D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE
                .0
                .cast_unsigned()
        );
        assert!(swapped[DEPTH].is_none() && swapped[MOTION].is_none());
        unsafe {
            pc.ResourceBarrier(&[moved(
                &copy,
                D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
                D3D12_RESOURCE_STATE_COPY_SOURCE,
            )]);
        }
        let out = footprint(&back);
        let read = whole(&copy);
        unsafe { pc.CopyTextureRegion(&raw const out, 0, 0, 0, &raw const read, None) };
        list.close().unwrap();
        host.run_now(&[list.command_list()]).unwrap();
        let start = std::ptr::with_exposed_provenance::<u8>(back.cpu);
        for y in 0..SIDE {
            for x in 0..SIDE {
                for channel in 0..4 {
                    let at = place(x, y, channel);
                    let half = u16::from_le_bytes([
                        unsafe { start.wrapping_add(at).read_volatile() },
                        unsafe { start.wrapping_add(at + 1).read_volatile() },
                    ]);
                    let broken = BROKEN
                        .iter()
                        .any(|&(bx, by, bc, _)| (bx, by, bc) == (x, y, channel));
                    assert_eq!(half, if broken { 0 } else { ONE }, "{x} {y} {channel}");
                }
            }
        }
        let counts = kept.counts.as_ref().unwrap();
        let replaced =
            unsafe { std::ptr::with_exposed_provenance::<u32>(counts.mapped).read_volatile() };
        assert_eq!(replaced, 2);
    }
}
