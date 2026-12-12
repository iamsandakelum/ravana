//! Spec 09 3.19's fill light on WARP and the card: its passes build, and
//! over a wall 10 metres away facing the eye in a room whose surfaces send
//! out an even 0.5, the keeper's sample and the resolve's lift give dark
//! texels 0.8 of it, leave lit ones, drop the probes' magenta and hold
//! stale brightness under four times the estimate; the haze is held under
//! 1.5 times the light around; the light particles are drawn with is held
//! under twice the room's level, which a bright window moves little;
//! reflection rays that found nothing take
//! the estimate in place of the sky; thin bars before a bright sky or a
//! far wall at the far clamp take no light of either, while an open wall
//! still takes its estimate; and a dark ceiling over a bright floor takes
//! the light of the floor it faces, not its own, as the floor takes the
//! ceiling's.

use std::mem::ManuallyDrop;

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_CPU_DESCRIPTOR_HANDLE, D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
    D3D12_DESCRIPTOR_HEAP_DESC, D3D12_DESCRIPTOR_HEAP_FLAG_NONE,
    D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE, D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
    D3D12_GPU_DESCRIPTOR_HANDLE, D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES,
    D3D12_HEAP_TYPE_DEFAULT, D3D12_PLACED_SUBRESOURCE_FOOTPRINT, D3D12_RESOURCE_BARRIER,
    D3D12_RESOURCE_BARRIER_0, D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
    D3D12_RESOURCE_BARRIER_FLAG_NONE, D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
    D3D12_RESOURCE_BARRIER_TYPE_UAV, D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_TEXTURE2D,
    D3D12_RESOURCE_DIMENSION_TEXTURE3D, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
    D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
    D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATES,
    D3D12_RESOURCE_TRANSITION_BARRIER, D3D12_RESOURCE_UAV_BARRIER, D3D12_SHADER_RESOURCE_VIEW_DESC,
    D3D12_SHADER_RESOURCE_VIEW_DESC_0, D3D12_SRV_DIMENSION_TEXTURE2D, D3D12_SUBRESOURCE_FOOTPRINT,
    D3D12_TEX2D_SRV, D3D12_TEXTURE_COPY_LOCATION, D3D12_TEXTURE_COPY_LOCATION_0,
    D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT, D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
    D3D12_TEXTURE_LAYOUT_UNKNOWN, ID3D12DescriptorHeap, ID3D12Device, ID3D12GraphicsCommandList,
    ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_R11G11B10_FLOAT, DXGI_FORMAT_R32_FLOAT,
    DXGI_FORMAT_R32_UINT, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter1, IDXGIFactory4,
};

use crate::draw::fill_light::passes::{self, GAME_LENS, Lens, Passes};
use crate::draw::fill_light::{
    Amount, Gloss, OPAQUE_LAYER, Program, Reflected, Settings, Targets, filled_by, plan,
};
use crate::host::Host;
use crate::list::host::HostList;
use crate::memory::factory::{self, Buffer, Kind};

/// The picture's width and height in the tests: the depth's and the
/// diffuse light's.
const PICTURE: [u32; 2] = [128, 72];

/// The half-size images': the light surfaces send out and the
/// reflections'.
const HALF: [u32; 2] = [64, 36];

/// The depth of a wall 10 metres away, reversed about a near plane of 0.1.
const WALL_DEPTH: f32 = 0.01;

/// The camera the room's depths are made for: a near plane of 0.1 metres
/// and a tangent of half the vertical field of view of 0.45.
const ROOM_LENS: Lens = Lens {
    near: 0.1,
    half_height: 0.45,
};

/// The light every surface of the room sends out.
const ROOM: f32 = 0.5;

/// The bytes between rows of a texture copied out.
const ROW_PITCH: u32 = 512;

/// How far a part read back from R9G9B9E5 may lie from what is wanted:
/// past a step of its nine-bit mantissa at the values the tests read.
const SHARED_MARGIN: f32 = 0.01;

/// How far a part read back from R11G11B10 may lie from what is wanted:
/// past a step of blue's five-bit mantissa below 1, which the card may
/// round towards zero.
const PACKED_MARGIN: f32 = 0.03;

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

/// Settings of an estimate of `share` and reflections of `reflected`, the
/// haze held under 1.5 times the light around as `RAVANA_AMBIENT_AIR=1.5`
/// asks.
fn settings(share: f32, reflected: Option<Reflected>) -> Settings {
    Settings {
        amount: Amount::Estimate(share),
        reflected,
        haze: 1.5,
        particles: 0.0,
        creases: [1.0, 0.6],
        floor: 0.0,
        own_only: false,
        alpha_too: true,
        gloss: Gloss::UNSET,
        sky_seen: true,
        game_cones: true,
        sky_far: true,
        sky_steady: true,
        cover: true,
        hold_settle: true,
        gather: true,
        smooth: true,
        thin: true,
        open: true,
        split: true,
        roofs: true,
        open_soft: true,
    }
}

/// `value`, a small whole number, as a float.
fn whole(value: u32) -> f32 {
    f32::from(u16::try_from(value).unwrap())
}

/// `light` as R9G9B9E5 in 32 bits, as the resolve writes it: the shared
/// exponent from the brightest part, each part's nine bits rounded.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the exponent is clamped to 0 to 31 and each mantissa to 0 to 511 before"
)]
fn shared_exponent(light: [f32; 3]) -> u32 {
    let top = light.iter().copied().fold(0.0_f32, f32::max);
    let mut exponent = (top.max(1e-9).log2().floor() + 16.0).clamp(0.0, 31.0);
    if top * (24.0 - exponent).exp2() >= 511.5 {
        exponent = (exponent + 1.0).min(31.0);
    }
    let scale = (24.0 - exponent).exp2();
    let [red, green, blue] = light.map(|part| (part * scale + 0.5).clamp(0.0, 511.0) as u32);
    red | green << 9 | blue << 18 | (exponent as u32) << 27
}

/// The light an R9G9B9E5 word holds.
fn light_of(word: u32) -> [f32; 3] {
    let scale = (whole(word >> 27) - 24.0).exp2();
    [word, word >> 9, word >> 18].map(|part| whole(part & 511) * scale)
}

/// The light an R11G11B10 word holds: two parts of six mantissa bits and
/// one of five, each with five bits of exponent over a bias of 15.
fn packed_light(word: u32) -> [f32; 3] {
    let part = |bits: u32, mantissa_bits: u32| {
        let fraction = whole(bits & ((1 << mantissa_bits) - 1)) / whole(1 << mantissa_bits);
        let exponent = bits >> mantissa_bits;
        if exponent == 0 {
            fraction * (-14.0_f32).exp2()
        } else {
            (1.0 + fraction) * (whole(exponent) - 15.0).exp2()
        }
    };
    [
        part(word & 0x7FF, 6),
        part((word >> 11) & 0x7FF, 6),
        part(word >> 22, 5),
    ]
}

/// A texture of `format`, `size` texels and `depth` slices in the card's
/// memory, written through unordered access to begin with.
fn texture(host: &Host, format: DXGI_FORMAT, size: [u32; 2], depth: u16) -> ID3D12Resource {
    let description = D3D12_RESOURCE_DESC {
        Dimension: if depth > 1 {
            D3D12_RESOURCE_DIMENSION_TEXTURE3D
        } else {
            D3D12_RESOURCE_DIMENSION_TEXTURE2D
        },
        Width: u64::from(size[0]),
        Height: size[1],
        DepthOrArraySize: depth,
        MipLevels: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
        Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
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
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
            None,
            &raw mut made,
        )
    }
    .unwrap();
    made.unwrap()
}

/// The views the tests bind and clear by: a heap the passes see and a
/// heap of the same views the clears take theirs from.
struct Views {
    /// The heap the passes see.
    seen: ID3D12DescriptorHeap,
    /// The heap the clears' views come from.
    plain: ID3D12DescriptorHeap,
    /// The bytes between views.
    step: u32,
}

impl Views {
    /// Eight views of each heap on `device`.
    fn new(device: &ID3D12Device) -> Self {
        let heap = |flags| {
            let description = D3D12_DESCRIPTOR_HEAP_DESC {
                Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                NumDescriptors: 8,
                Flags: flags,
                NodeMask: 0,
            };
            unsafe { device.CreateDescriptorHeap::<ID3D12DescriptorHeap>(&raw const description) }
                .unwrap()
        };
        let views = Self {
            seen: heap(D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE),
            plain: heap(D3D12_DESCRIPTOR_HEAP_FLAG_NONE),
            step: unsafe {
                device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV)
            },
        };
        let null = D3D12_SHADER_RESOURCE_VIEW_DESC {
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
            Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
            Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                Texture2D: D3D12_TEX2D_SRV {
                    MostDetailedMip: 0,
                    MipLevels: 1,
                    PlaneSlice: 0,
                    ResourceMinLODClamp: 0.0,
                },
            },
        };
        unsafe {
            device.CreateShaderResourceView(
                None,
                Some(&raw const null),
                views.cpu(&views.seen, NULL_VIEW),
            );
        }
        views
    }

    /// The processor handle of view `at` of `heap`.
    fn cpu(&self, heap: &ID3D12DescriptorHeap, at: u32) -> D3D12_CPU_DESCRIPTOR_HANDLE {
        let start = unsafe { heap.GetCPUDescriptorHandleForHeapStart() };
        D3D12_CPU_DESCRIPTOR_HANDLE {
            ptr: start.ptr + usize::try_from(at * self.step).unwrap(),
        }
    }

    /// The card handle of view `at` of the heap the passes see.
    fn gpu(&self, at: u32) -> u64 {
        let start = unsafe { self.seen.GetGPUDescriptorHandleForHeapStart() };
        start.ptr + u64::from(at * self.step)
    }

    /// Makes view `at` of both heaps an unordered view of `resource`.
    fn unordered(&self, device: &ID3D12Device, resource: &ID3D12Resource, at: u32) {
        for heap in [&self.seen, &self.plain] {
            unsafe {
                device.CreateUnorderedAccessView(resource, None, None, self.cpu(heap, at));
            }
        }
    }

    /// Makes view `at` of the heap the passes see a shader view of
    /// `resource`.
    fn shader(&self, device: &ID3D12Device, resource: &ID3D12Resource, at: u32) {
        unsafe { device.CreateShaderResourceView(resource, None, self.cpu(&self.seen, at)) };
    }

    /// Clears view `at`, of `resource`, to `value` in `rect`.
    fn clear(
        &self,
        list: &ID3D12GraphicsCommandList,
        (resource, at): (&ID3D12Resource, u32),
        value: [u32; 4],
        rect: Option<RECT>,
    ) {
        let gpu = D3D12_GPU_DESCRIPTOR_HANDLE { ptr: self.gpu(at) };
        let cpu = self.cpu(&self.plain, at);
        let rects: Vec<RECT> = rect.into_iter().collect();
        unsafe { list.ClearUnorderedAccessViewUint(gpu, cpu, resource, &value, &rects) };
    }

    /// Clears view `at`, of `resource`, to the float `value`.
    fn clear_float(
        &self,
        list: &ID3D12GraphicsCommandList,
        (resource, at): (&ID3D12Resource, u32),
        value: f32,
    ) {
        self.clear_float_in(list, (resource, at), value, None);
    }

    /// Clears view `at`, of `resource`, to the float `value` in `rect`, or
    /// whole without one.
    fn clear_float_in(
        &self,
        list: &ID3D12GraphicsCommandList,
        (resource, at): (&ID3D12Resource, u32),
        value: f32,
        rect: Option<RECT>,
    ) {
        let gpu = D3D12_GPU_DESCRIPTOR_HANDLE { ptr: self.gpu(at) };
        let cpu = self.cpu(&self.plain, at);
        let values = [value, value, value, 0.0];
        let rects: Vec<RECT> = rect.into_iter().collect();
        unsafe { list.ClearUnorderedAccessViewFloat(gpu, cpu, resource, &values, &rects) };
    }
}

/// A barrier moving `resource` from `before` to `after`.
fn moved(
    resource: &ID3D12Resource,
    before: D3D12_RESOURCE_STATES,
    after: D3D12_RESOURCE_STATES,
) -> D3D12_RESOURCE_BARRIER {
    D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            Transition: ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                pResource: unsafe { std::mem::transmute_copy(resource) },
                Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                StateBefore: before,
                StateAfter: after,
            }),
        },
    }
}

/// A barrier waiting for every unordered access before it.
fn written() -> D3D12_RESOURCE_BARRIER {
    D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            UAV: ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER {
                pResource: ManuallyDrop::new(None),
            }),
        },
    }
}

/// Records on `list` a copy of `texture`, of `format`, `size` texels and
/// `depth` slices, into the read-back buffer `back` at [`ROW_PITCH`].
fn copy_out(
    list: &ID3D12GraphicsCommandList,
    (texture, format): (&ID3D12Resource, DXGI_FORMAT),
    (size, depth): ([u32; 2], u32),
    back: &Buffer,
) {
    copy_out_pitched(list, (texture, format), (size, depth), (back, ROW_PITCH));
}

/// Records on `list` a copy of `texture`, of `format`, `size` texels and
/// `depth` slices, into the read-back buffer `back` with rows `pitch`
/// bytes apart.
fn copy_out_pitched(
    list: &ID3D12GraphicsCommandList,
    (texture, format): (&ID3D12Resource, DXGI_FORMAT),
    (size, depth): ([u32; 2], u32),
    (back, pitch): (&Buffer, u32),
) {
    let target = D3D12_TEXTURE_COPY_LOCATION {
        pResource: ManuallyDrop::new(Some(back.resource.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                Offset: 0,
                Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                    Format: format,
                    Width: size[0],
                    Height: size[1],
                    Depth: depth,
                    RowPitch: pitch,
                },
            },
        },
    };
    let source = D3D12_TEXTURE_COPY_LOCATION {
        pResource: ManuallyDrop::new(Some(texture.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            SubresourceIndex: 0,
        },
    };
    unsafe { list.CopyTextureRegion(&raw const target, 0, 0, 0, &raw const source, None) };
    drop(ManuallyDrop::into_inner(target.pResource));
    drop(ManuallyDrop::into_inner(source.pResource));
}

/// The word at `x`, `y` of slice `z` of `back`, `height` rows a slice.
fn word_at(back: &Buffer, (x, y, z): (u32, u32, u32), height: u32) -> u32 {
    word_at_pitched((back, ROW_PITCH), (x, y, z), height)
}

/// The word at `x`, `y` of slice `z` of `back`, whose rows lie `pitch`
/// bytes apart, `height` rows a slice.
fn word_at_pitched((back, pitch): (&Buffer, u32), (x, y, z): (u32, u32, u32), height: u32) -> u32 {
    let at = (z * height + y) * pitch + x * 4;
    let place = std::ptr::with_exposed_provenance::<u32>(back.cpu + usize::try_from(at).unwrap());
    unsafe { place.read_volatile() }
}

/// A rect of an image and the value it is given there, where one is.
type Patch = Option<(RECT, f32)>;

/// The room on one host: the wall's depth and its shader view, the light
/// surfaces send out, and the passes.
struct Room {
    /// The passes.
    passes: Passes,
    /// The views.
    views: Views,
    /// The wall's depth.
    depth: ID3D12Resource,
    /// The light surfaces send out, half the picture's size.
    emitted: ID3D12Resource,
}

/// The depth's unordered view, which clears it.
const DEPTH_WRITE: u32 = 0;

/// The depth's shader view.
const DEPTH_READ: u32 = 1;

/// The emitted light's view.
const EMITTED: u32 = 2;

/// The view of the image a test's program wrote.
const IMAGE: u32 = 3;

/// The slot of the null 2D shader view, which stands for the depth after a
/// program the passes read no depth for.
const NULL_VIEW: u32 = 7;

impl Room {
    /// The room on `host`.
    fn new(host: &Host) -> Self {
        let device = host.device();
        let room = Self {
            passes: Passes::new(host).unwrap(),
            views: Views::new(device),
            depth: texture(host, DXGI_FORMAT_R32_FLOAT, PICTURE, 1),
            emitted: texture(host, DXGI_FORMAT_R11G11B10_FLOAT, HALF, 1),
        };
        room.views.unordered(device, &room.depth, DEPTH_WRITE);
        room.views.shader(device, &room.depth, DEPTH_READ);
        room.views.unordered(device, &room.emitted, EMITTED);
        room
    }

    /// Records on `list` the room lit: the wall's depth and the emitted
    /// light cleared, the depth made readable, and the keeper's passes,
    /// so a frame's light is sampled.
    fn light(&self, list: &ID3D12GraphicsCommandList, settings: &Settings) {
        self.light_stepped(list, settings, None);
    }

    /// Records on `list` the room lit as [`Room::light`] does, a `step` of
    /// the wall, a box standing before it, at its depth in its rect.
    fn light_stepped(
        &self,
        list: &ID3D12GraphicsCommandList,
        settings: &Settings,
        step: Option<(RECT, f32)>,
    ) {
        self.light_with(list, settings, (step, None));
    }

    /// Records on `list` the room lit as [`Room::light`] does, a `step` of
    /// the wall at its depth in its rect, and a `window` in the wall sending
    /// out its light in its rect of the light surfaces send out, each where
    /// one is given.
    fn light_with(
        &self,
        list: &ID3D12GraphicsCommandList,
        settings: &Settings,
        (step, window): (Patch, Patch),
    ) {
        let heaps = [Some(self.views.seen.clone())];
        unsafe { list.SetDescriptorHeaps(&heaps) };
        self.views
            .clear_float(list, (&self.depth, DEPTH_WRITE), WALL_DEPTH);
        if let Some((rect, nearer)) = step {
            unsafe { list.ResourceBarrier(&[written()]) };
            self.views
                .clear_float_in(list, (&self.depth, DEPTH_WRITE), nearer, Some(rect));
        }
        self.views.clear_float(list, (&self.emitted, EMITTED), ROOM);
        if let Some((rect, sent)) = window {
            unsafe { list.ResourceBarrier(&[written()]) };
            self.views
                .clear_float_in(list, (&self.emitted, EMITTED), sent, Some(rect));
        }
        let barriers = [
            written(),
            moved(
                &self.depth,
                D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
            ),
        ];
        unsafe { list.ResourceBarrier(&barriers) };
        let kept = Targets {
            image: self.views.gpu(EMITTED),
            depth: self.views.gpu(NULL_VIEW),
            size: HALF,
            layers: 1,
            depth_size: HALF,
            origin: None,
            camera: None,
            kept: None,
        };
        self.follow(list, Program::Emitted, &kept, settings);
    }

    /// Records on `list` the passes after `program` over `targets`; none
    /// for a program nothing is asked of after.
    fn follow(
        &self,
        list: &ID3D12GraphicsCommandList,
        program: Program,
        targets: &Targets,
        settings: &Settings,
    ) {
        follow(list, &self.passes, (program, targets), settings, ROOM_LENS);
    }
}

/// Records on `list` the passes of `passes` after `program` over
/// `targets`, the depth read by `lens`; none for a program nothing is
/// asked of after.
fn follow(
    list: &ID3D12GraphicsCommandList,
    passes: &Passes,
    (program, targets): (Program, &Targets),
    settings: &Settings,
    lens: Lens,
) {
    let Ok((share, even)) = plan(program, settings, true) else {
        return;
    };
    let constants = passes::constants((share, even), targets, settings, (lens, OPAQUE_LAYER));
    let alone = even > 0.0 || share <= 0.0;
    let steps = passes::steps(program, targets, (alone, filled_by(settings, OPAQUE_LAYER)));
    passes::record(list, passes, targets, &constants, &steps);
}

/// Closes `list` and runs it on `host`, waiting for it.
fn ran(host: &Host, list: &mut HostList) {
    list.close().unwrap();
    host.run_now(&[list.command_list()]).unwrap();
}

/// Whether `light` is `wanted` in each part, within `margin`.
fn near(light: [f32; 3], wanted: f32, margin: f32) -> bool {
    light.iter().all(|part| (part - wanted).abs() <= margin)
}

/// Spec 09 case 34: each pass compiles with the system's compiler, the
/// device takes the root signature and pipelines, and the tiles and grid
/// are made.
#[test]
fn passes_build() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    for host in hosts() {
        Passes::new(&host).unwrap();
    }
}

/// The resolve's light after the lift, quarter by quarter: black and the
/// probes' magenta take 0.8 of the room's 0.5, a lit 0.9 stays, and a
/// stale 10 is held at four times the estimate with the game's light held
/// everywhere (`RAVANA_AMBIENT_OPEN=0`); with it held only under a
/// ceiling, the open wall, which none stands over, keeps the 10.
#[test]
fn lifts_dark_texels() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    for host in hosts() {
        for (open, stale) in [(false, 1.6), (true, 10.0)] {
            lifted_in_quarters(&host, open, stale);
        }
    }
}

/// [`lifts_dark_texels`] on `host`, the game's light held only under a
/// ceiling as `open` says, a stale 10 to come out as `stale`.
fn lifted_in_quarters(host: &Host, open: bool, stale: f32) {
    let quarters = [
        ([0.0, 0.0, 0.0], 0.4),
        ([1.0, 0.0, 1.0], 0.4),
        ([10.0, 10.0, 10.0], stale),
        ([0.9, 0.9, 0.9], 0.9),
    ];
    let room = Room::new(host);
    let device = host.device();
    let light = texture(host, DXGI_FORMAT_R32_UINT, PICTURE, 1);
    room.views.unordered(device, &light, IMAGE);
    let settings = Settings {
        open,
        ..settings(0.8, None)
    };
    let mut list = HostList::make(host).unwrap();
    let pc = list.list().clone();
    room.light(&pc, &settings);
    let [width, height] = PICTURE;
    for (index, (left, _)) in quarters.iter().enumerate() {
        let column = i32::try_from(index % 2).unwrap();
        let row = i32::try_from(index / 2).unwrap();
        let half = [
            i32::try_from(width / 2).unwrap(),
            i32::try_from(height / 2).unwrap(),
        ];
        let rect = RECT {
            left: column * half[0],
            top: row * half[1],
            right: (column + 1) * half[0],
            bottom: (row + 1) * half[1],
        };
        let word = shared_exponent(*left);
        room.views
            .clear(&pc, (&light, IMAGE), [word; 4], Some(rect));
    }
    unsafe { pc.ResourceBarrier(&[written()]) };
    let lifted = Targets {
        image: room.views.gpu(IMAGE),
        depth: room.views.gpu(DEPTH_READ),
        size: PICTURE,
        layers: 1,
        depth_size: PICTURE,
        origin: None,
        camera: None,
        kept: None,
    };
    room.follow(&pc, Program::Diffuse, &lifted, &settings);
    let back = factory::make(host, Kind::ReadBack, u64::from(ROW_PITCH * height)).unwrap();
    let barrier = [moved(
        &light,
        D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
        D3D12_RESOURCE_STATE_COPY_SOURCE,
    )];
    unsafe { pc.ResourceBarrier(&barrier) };
    copy_out(&pc, (&light, DXGI_FORMAT_R32_UINT), (PICTURE, 1), &back);
    ran(host, &mut list);
    for (index, (_, wanted)) in quarters.iter().enumerate() {
        let x = (u32::try_from(index % 2).unwrap() * 2 + 1) * width / 4;
        let y = (u32::try_from(index / 2).unwrap() * 2 + 1) * height / 4;
        let now = light_of(word_at(&back, (x, y, 0), height));
        assert!(
            near(now, *wanted, SHARED_MARGIN),
            "quarter {index}, open {open}: {now:?}"
        );
    }
}

/// The resolve's light written in quarters, black, the probes' magenta,
/// a stale 10 and a lit 0.9, lifted with `settings` and read back at each
/// quarter's middle on `host`.
fn lifted_quarters(host: &Host, settings: &Settings) -> [[f32; 3]; 4] {
    let quarters = [
        [0.0, 0.0, 0.0],
        [1.0, 0.0, 1.0],
        [10.0, 10.0, 10.0],
        [0.9, 0.9, 0.9],
    ];
    let room = Room::new(host);
    let device = host.device();
    let light = texture(host, DXGI_FORMAT_R32_UINT, PICTURE, 1);
    room.views.unordered(device, &light, IMAGE);
    let mut list = HostList::make(host).unwrap();
    let pc = list.list().clone();
    room.light(&pc, settings);
    let [width, height] = PICTURE;
    let half = [
        i32::try_from(width / 2).unwrap(),
        i32::try_from(height / 2).unwrap(),
    ];
    for (index, left) in quarters.iter().enumerate() {
        let column = i32::try_from(index % 2).unwrap();
        let row = i32::try_from(index / 2).unwrap();
        let rect = RECT {
            left: column * half[0],
            top: row * half[1],
            right: (column + 1) * half[0],
            bottom: (row + 1) * half[1],
        };
        room.views.clear(
            &pc,
            (&light, IMAGE),
            [shared_exponent(*left); 4],
            Some(rect),
        );
    }
    unsafe { pc.ResourceBarrier(&[written()]) };
    let lifted = Targets {
        image: room.views.gpu(IMAGE),
        depth: room.views.gpu(DEPTH_READ),
        size: PICTURE,
        layers: 1,
        depth_size: PICTURE,
        origin: None,
        camera: None,
        kept: None,
    };
    room.follow(&pc, Program::Diffuse, &lifted, settings);
    let back = factory::make(host, Kind::ReadBack, u64::from(ROW_PITCH * height)).unwrap();
    let barrier = [moved(
        &light,
        D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
        D3D12_RESOURCE_STATE_COPY_SOURCE,
    )];
    unsafe { pc.ResourceBarrier(&barrier) };
    copy_out(&pc, (&light, DXGI_FORMAT_R32_UINT), (PICTURE, 1), &back);
    ran(host, &mut list);
    std::array::from_fn(|index| {
        let x = (u32::try_from(index % 2).unwrap() * 2 + 1) * width / 4;
        let y = (u32::try_from(index / 2).unwrap() * 2 + 1) * height / 4;
        light_of(word_at(&back, (x, y, 0), height))
    })
}

/// Whether each part of `light` is the same part of `wanted`, within
/// `margin`.
fn near_each(light: [f32; 3], wanted: [f32; 3], margin: f32) -> bool {
    light
        .iter()
        .zip(wanted)
        .all(|(part, wanted)| (part - wanted).abs() <= margin)
}

/// With a floor of 0.25 the black and the probes' magenta take the floor's
/// warm white, shaded as a flat wall is, not at all; alone it lifts and
/// holds nothing else, the stale 10 kept; under an estimate of 0.8 of the
/// room's 0.5 the floor is added to the estimate's 0.4 and, with the game's
/// light held everywhere (`RAVANA_AMBIENT_OPEN=0`), the stale 10 is held at
/// four times the estimate; the lit 0.9 stays either way.
#[test]
fn floors_dark_texels() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let warm = [1.0, 0.98, 0.94].map(|part| part * 0.25);
    let alone = Settings {
        amount: Amount::Off,
        floor: 0.25,
        ..settings(0.8, None)
    };
    let under = Settings {
        floor: 0.25,
        open: false,
        ..settings(0.8, None)
    };
    for host in hosts() {
        let floored = lifted_quarters(&host, &alone);
        assert!(
            near_each(floored[0], warm, SHARED_MARGIN),
            "black: {:?}",
            floored[0]
        );
        assert!(
            near_each(floored[1], warm, SHARED_MARGIN),
            "magenta: {:?}",
            floored[1]
        );
        assert!(near(floored[2], 10.0, 0.1), "stale: {:?}", floored[2]);
        assert!(
            near(floored[3], 0.9, SHARED_MARGIN),
            "lit: {:?}",
            floored[3]
        );
        let added = lifted_quarters(&host, &under);
        let raised = warm.map(|part| part + 0.4);
        assert!(
            near_each(added[0], raised, SHARED_MARGIN),
            "black: {:?}",
            added[0]
        );
        assert!(
            near_each(added[1], raised, SHARED_MARGIN),
            "magenta: {:?}",
            added[1]
        );
        assert!(near(added[2], 1.6, 0.02), "stale: {:?}", added[2]);
        assert!(near(added[3], 0.9, SHARED_MARGIN), "lit: {:?}", added[3]);
    }
}

/// The floor alone over a black resolve before a box standing 20 cm out
/// from the wall over the picture's right half: with the creases asked
/// for, the game's cones off, shaded in the crease where the wall meets
/// the box, at the box's edge, darker but not black, and whole on the open
/// wall far from it; with the game's cones, as on the open wall within a
/// twentieth.
#[test]
fn floors_in_creases() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    for cones in [false, true] {
        floor_beside_a_box(cones);
    }
}

/// [`floors_in_creases`] with the game's cones `cones`.
fn floor_beside_a_box(cones: bool) {
    let alone = Settings {
        amount: Amount::Off,
        floor: 0.25,
        game_cones: cones,
        ..settings(0.8, None)
    };
    let [width, height] = PICTURE;
    let box_rect = RECT {
        left: i32::try_from(width / 2).unwrap(),
        top: 0,
        right: i32::try_from(width).unwrap(),
        bottom: i32::try_from(height).unwrap(),
    };
    let nearer = WALL_DEPTH * 10.0 / 9.8;
    for host in hosts() {
        let room = Room::new(&host);
        let device = host.device();
        let light = texture(&host, DXGI_FORMAT_R32_UINT, PICTURE, 1);
        room.views.unordered(device, &light, IMAGE);
        let mut list = HostList::make(&host).unwrap();
        let pc = list.list().clone();
        room.light_stepped(&pc, &alone, Some((box_rect, nearer)));
        room.views
            .clear(&pc, (&light, IMAGE), [shared_exponent([0.0; 3]); 4], None);
        unsafe { pc.ResourceBarrier(&[written()]) };
        let lifted = Targets {
            image: room.views.gpu(IMAGE),
            depth: room.views.gpu(DEPTH_READ),
            size: PICTURE,
            layers: 1,
            depth_size: PICTURE,
            origin: None,
            camera: None,
            kept: None,
        };
        room.follow(&pc, Program::Diffuse, &lifted, &alone);
        let back = factory::make(&host, Kind::ReadBack, u64::from(ROW_PITCH * height)).unwrap();
        let barrier = [moved(
            &light,
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
            D3D12_RESOURCE_STATE_COPY_SOURCE,
        )];
        unsafe { pc.ResourceBarrier(&barrier) };
        copy_out(&pc, (&light, DXGI_FORMAT_R32_UINT), (PICTURE, 1), &back);
        ran(&host, &mut list);
        let middle = height / 2;
        let open = light_of(word_at(&back, (width / 8, middle, 0), height));
        let crease = light_of(word_at(&back, (width / 2 - 1, middle, 0), height));
        assert!(near(open, 0.25, 0.03), "the open wall: {open:?}");
        if cones {
            assert!(
                (crease[0] - open[0]).abs() <= 0.05 * open[0],
                "the game's cones, the crease: {crease:?}, the open wall {open:?}"
            );
        } else {
            assert!(
                crease[0] < 0.95 * open[0] && crease[0] > 0.5 * open[0],
                "the crease: {crease:?}, the open wall {open:?}"
            );
        }
    }
}

/// The haze, 5 everywhere, is held at 1.5 times the room's light all the
/// way back, as the grid sees the room as its slow mean does.
#[test]
fn caps_the_haze() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let volume = [32_u32, 18];
    let slices = 4_u16;
    for host in hosts() {
        let room = Room::new(&host);
        let device = host.device();
        let light = texture(&host, DXGI_FORMAT_R32_UINT, PICTURE, 1);
        room.views.unordered(device, &light, IMAGE);
        let haze = texture(&host, DXGI_FORMAT_R11G11B10_FLOAT, volume, slices);
        room.views.unordered(device, &haze, IMAGE + 1);
        let settings = settings(0.8, None);
        let mut list = HostList::make(&host).unwrap();
        let pc = list.list().clone();
        room.light(&pc, &settings);
        room.views.clear(&pc, (&light, IMAGE), [0; 4], None);
        room.views.clear_float(&pc, (&haze, IMAGE + 1), 5.0);
        unsafe { pc.ResourceBarrier(&[written()]) };
        let lifted = Targets {
            image: room.views.gpu(IMAGE),
            depth: room.views.gpu(DEPTH_READ),
            size: PICTURE,
            layers: 1,
            depth_size: PICTURE,
            origin: None,
            camera: None,
            kept: None,
        };
        room.follow(&pc, Program::Diffuse, &lifted, &settings);
        let capped = Targets {
            image: room.views.gpu(IMAGE + 1),
            depth: room.views.gpu(NULL_VIEW),
            size: volume,
            layers: u32::from(slices),
            depth_size: volume,
            origin: None,
            camera: None,
            kept: None,
        };
        room.follow(&pc, Program::Haze, &capped, &settings);
        let rows = volume[1] * u32::from(slices);
        let back = factory::make(&host, Kind::ReadBack, u64::from(ROW_PITCH * rows)).unwrap();
        let barrier = [moved(
            &haze,
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
            D3D12_RESOURCE_STATE_COPY_SOURCE,
        )];
        unsafe { pc.ResourceBarrier(&barrier) };
        let format = DXGI_FORMAT_R11G11B10_FLOAT;
        copy_out(&pc, (&haze, format), (volume, u32::from(slices)), &back);
        ran(&host, &mut list);
        for z in 0..u32::from(slices) {
            let now = packed_light(word_at(&back, (17, 9, z), volume[1]));
            assert!(near(now, 0.75, PACKED_MARGIN), "slice {z}: {now:?}");
        }
    }
}

/// How the room is lit before the particles' light is held.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lit {
    /// Nothing sampled: no slow mean and no level kept yet.
    Dark,
    /// The keeper's passes over the room's even light, which keep its
    /// surfaces' slow mean and no level.
    Even,
    /// The keeper's passes over the room with a window an eighth of the
    /// picture across its corner sending out sixteen times the room's
    /// light, and the opaque layer's reflections' passes after them, which
    /// set the room's level.
    Window,
}

/// The light of a volume of the particles' light on `host`, the game's
/// `glow` in every cell, after the room is lit as `lighting` says and the
/// volume held under `ceiling` times the room's light: three cells of each
/// slice, the corners and one between.
fn particles_held(host: &Host, (glow, ceiling): (f32, f32), lighting: Lit) -> Vec<[f32; 3]> {
    let volume = [32_u32, 16];
    let slices = 4_u16;
    let room = Room::new(host);
    let device = host.device();
    let carried = texture(host, DXGI_FORMAT_R11G11B10_FLOAT, volume, slices);
    room.views.unordered(device, &carried, IMAGE);
    let mirrored = texture(host, DXGI_FORMAT_R11G11B10_FLOAT, HALF, 1);
    room.views.unordered(device, &mirrored, IMAGE + 1);
    let missed = Reflected {
        share: 1.0,
        sky: 0.0,
    };
    let settings = Settings {
        particles: ceiling,
        ..settings(0.8, Some(missed))
    };
    let mut list = HostList::make(host).unwrap();
    let pc = list.list().clone();
    match lighting {
        Lit::Dark => unsafe { pc.SetDescriptorHeaps(&[Some(room.views.seen.clone())]) },
        Lit::Even => room.light(&pc, &settings),
        Lit::Window => {
            let corner = RECT {
                left: 0,
                top: 0,
                right: 16,
                bottom: 18,
            };
            room.light_with(&pc, &settings, (None, Some((corner, 16.0 * ROOM))));
            room.views.clear_float(&pc, (&mirrored, IMAGE + 1), 20.0);
            unsafe { pc.ResourceBarrier(&[written()]) };
            let reflected = Targets {
                image: room.views.gpu(IMAGE + 1),
                depth: room.views.gpu(DEPTH_READ),
                size: HALF,
                layers: 1,
                depth_size: PICTURE,
                origin: None,
                camera: None,
                kept: None,
            };
            room.follow(&pc, Program::Reflections, &reflected, &settings);
        }
    }
    room.views.clear_float(&pc, (&carried, IMAGE), glow);
    unsafe { pc.ResourceBarrier(&[written()]) };
    let targets = Targets {
        image: room.views.gpu(IMAGE),
        depth: room.views.gpu(NULL_VIEW),
        size: volume,
        layers: u32::from(slices),
        depth_size: volume,
        origin: None,
        camera: None,
        kept: None,
    };
    room.follow(&pc, Program::Particles, &targets, &settings);
    let rows = volume[1] * u32::from(slices);
    let back = factory::make(host, Kind::ReadBack, u64::from(ROW_PITCH * rows)).unwrap();
    let barrier = [moved(
        &carried,
        D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
        D3D12_RESOURCE_STATE_COPY_SOURCE,
    )];
    unsafe { pc.ResourceBarrier(&barrier) };
    let format = DXGI_FORMAT_R11G11B10_FLOAT;
    copy_out(&pc, (&carried, format), (volume, u32::from(slices)), &back);
    ran(host, &mut list);
    (0..u32::from(slices))
        .flat_map(|z| [(0, 0, z), (17, 9, z), (31, 15, z)])
        .map(|at| packed_light(word_at(&back, at, volume[1])))
        .collect()
}

/// The light transparent surfaces and particles are drawn with, a volume
/// the game filled with the sky's light, is held at twice the room's
/// light, its surfaces' slow mean while no level is set, in every cell, the
/// deepest as the nearest; a volume already under that keeps its light,
/// with the ceiling at 0 the sky's light stays, and before any of the
/// room's light is kept the volume is left as the game made it.
#[test]
fn holds_the_particles_light() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    for host in hosts() {
        for light in particles_held(&host, (20.0, 2.0), Lit::Even) {
            assert!(
                near(light, 2.0 * ROOM, PACKED_MARGIN),
                "the sky's: {light:?}"
            );
        }
        for light in particles_held(&host, (0.3, 2.0), Lit::Even) {
            assert!(
                near(light, 0.3, PACKED_MARGIN),
                "under the ceiling: {light:?}"
            );
        }
        for light in particles_held(&host, (20.0, 0.0), Lit::Even) {
            assert!(
                near(light, 20.0, 20.0 * PACKED_MARGIN),
                "with no ceiling: {light:?}"
            );
        }
        for light in particles_held(&host, (20.0, 2.0), Lit::Dark) {
            assert!(
                near(light, 20.0, 20.0 * PACKED_MARGIN),
                "before the light: {light:?}"
            );
        }
    }
}

/// With a window an eighth of the picture sending out sixteen times the
/// room's light, the particles' light is held at twice the room's level,
/// the logarithms' mean the window lifts by a factor of 16 to the eighth,
/// 1.41, in every cell alike, where twice the picture's slow mean, which
/// the window lifts to 2.9 times the room's light, would leave the dust
/// in the room over five times its light.
#[test]
fn holds_the_particles_light_at_the_rooms_level() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let level = ROOM * 16.0_f32.powf(0.125);
    let mean = (7.0 * ROOM + 16.0 * ROOM) / 8.0;
    assert!(2.0 * mean > 5.0 * ROOM && 2.0 * level < 3.0 * ROOM);
    for host in hosts() {
        for light in particles_held(&host, (20.0, 2.0), Lit::Window) {
            assert!(
                near(light, 2.0 * level, PACKED_MARGIN),
                "by the window: {light:?}"
            );
        }
    }
}

/// Reflections whose rays found nothing take the estimate along the
/// reflected direction, the whole room's light at a share of 1, the sky
/// they held made no brighter than that and kept at a quarter.
#[test]
fn fills_reflections() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    for host in hosts() {
        let room = Room::new(&host);
        let device = host.device();
        let reflections = texture(&host, DXGI_FORMAT_R11G11B10_FLOAT, HALF, 1);
        room.views.unordered(device, &reflections, IMAGE);
        let mirrors = Reflected {
            share: 1.0,
            sky: 0.25,
        };
        let settings = settings(0.8, Some(mirrors));
        let mut list = HostList::make(&host).unwrap();
        let pc = list.list().clone();
        room.light(&pc, &settings);
        room.views.clear_float(&pc, (&reflections, IMAGE), 20.0);
        unsafe { pc.ResourceBarrier(&[written()]) };
        let filled = Targets {
            image: room.views.gpu(IMAGE),
            depth: room.views.gpu(DEPTH_READ),
            size: HALF,
            layers: 1,
            depth_size: PICTURE,
            origin: None,
            camera: None,
            kept: None,
        };
        room.follow(&pc, Program::Reflections, &filled, &settings);
        let back = factory::make(&host, Kind::ReadBack, u64::from(ROW_PITCH * HALF[1])).unwrap();
        let barrier = [moved(
            &reflections,
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
            D3D12_RESOURCE_STATE_COPY_SOURCE,
        )];
        unsafe { pc.ResourceBarrier(&barrier) };
        let format = DXGI_FORMAT_R11G11B10_FLOAT;
        copy_out(&pc, (&reflections, format), (HALF, 1), &back);
        ran(&host, &mut list);
        for (x, y) in [(5, 5), (40, 20), (63, 35)] {
            let now = packed_light(word_at(&back, (x, y, 0), HALF[1]));
            assert!(near(now, ROOM, PACKED_MARGIN), "{x},{y}: {now:?}");
        }
    }
}

/// A picture of the size a grid point lies every 6 texels across, as one
/// every 9.2 does at 1472 by 832, so a bar 1 to 3 texels wide holds none.
const WIDE: [u32; 2] = [960, 540];

/// Half of [`WIDE`], the emitted light's and the reflections' size.
const WIDE_HALF: [u32; 2] = [480, 270];

/// The bars before the sky and the far wall, each its first column and
/// its width: one, two and three texels, none on a column of the grid's
/// points.
const BARS: [(u32, u32); 3] = [(616, 1), (700, 2), (814, 3)];

/// `value`, a texel count, as an index into a rectangle.
fn edge(value: u32) -> i32 {
    i32::try_from(value).unwrap()
}

/// The depth stored for a surface `away` metres off with `lens`.
fn stored(lens: Lens, away: f32) -> f32 {
    lens.near / away
}

/// The sky edge's images on one host: the depth, the light surfaces send
/// out, the resolve's light and the reflections.
struct SkyEdge {
    /// The depth, [`WIDE`].
    depth: ID3D12Resource,
    /// The light surfaces send out, [`WIDE_HALF`].
    emitted: ID3D12Resource,
    /// The resolve's light, [`WIDE`].
    light: ID3D12Resource,
    /// The reflections, [`WIDE_HALF`].
    reflections: ID3D12Resource,
}

/// What the passes left at the sky edge, read back: the resolve's light
/// and the reflections, each with its rows' pitch.
struct SkyEdgeRead {
    /// The resolve's light.
    light: (Buffer, u32),
    /// The reflections.
    reflections: (Buffer, u32),
}

impl SkyEdgeRead {
    /// The resolve's word at `x`, `y`.
    fn word(&self, x: u32, y: u32) -> u32 {
        word_at_pitched((&self.light.0, self.light.1), (x, y, 0), WIDE[1])
    }

    /// The reflections' light at `x`, `y`.
    fn mirrored(&self, x: u32, y: u32) -> [f32; 3] {
        let (back, pitch) = &self.reflections;
        packed_light(word_at_pitched((back, *pitch), (x, y, 0), WIDE_HALF[1]))
    }
}

impl SkyEdge {
    /// The images on `host`, with their views among `views`.
    fn new(host: &Host, views: &Views) -> Self {
        let device = host.device();
        let edge = Self {
            depth: texture(host, DXGI_FORMAT_R32_FLOAT, WIDE, 1),
            emitted: texture(host, DXGI_FORMAT_R11G11B10_FLOAT, WIDE_HALF, 1),
            light: texture(host, DXGI_FORMAT_R32_UINT, WIDE, 1),
            reflections: texture(host, DXGI_FORMAT_R11G11B10_FLOAT, WIDE_HALF, 1),
        };
        views.unordered(device, &edge.depth, DEPTH_WRITE);
        views.shader(device, &edge.depth, DEPTH_READ);
        views.unordered(device, &edge.emitted, EMITTED);
        views.unordered(device, &edge.light, IMAGE);
        views.unordered(device, &edge.reflections, IMAGE + 1);
        edge
    }

    /// Records on `list` the scene with the depth made for `lens`: the
    /// open wall 10 metres away over the left half; over the right half
    /// the sky above and a wall 2 km away, past the far clamp, below; the
    /// bars 30 metres away from top to bottom; the left half sending out
    /// 0.5 and the right a bright 8; the resolve's light black and the
    /// reflections the sky's 20; the depth then made readable.
    fn draw(&self, list: &ID3D12GraphicsCommandList, views: &Views, lens: Lens) {
        let [width, height] = WIDE;
        let heaps = [Some(views.seen.clone())];
        unsafe { list.SetDescriptorHeaps(&heaps) };
        let sky_rect = RECT {
            left: edge(width / 2),
            top: 0,
            right: edge(width),
            bottom: edge(height / 2),
        };
        let far_rect = RECT {
            top: edge(height / 2),
            bottom: edge(height),
            ..sky_rect
        };
        let depth = (&self.depth, DEPTH_WRITE);
        views.clear_float(list, depth, stored(lens, 10.0));
        unsafe { list.ResourceBarrier(&[written()]) };
        views.clear_float_in(list, depth, 0.0, Some(sky_rect));
        views.clear_float_in(list, depth, stored(lens, 2000.0), Some(far_rect));
        unsafe { list.ResourceBarrier(&[written()]) };
        for (left, across) in BARS {
            let bar = RECT {
                left: edge(left),
                top: 0,
                right: edge(left + across),
                bottom: edge(height),
            };
            views.clear_float_in(list, depth, stored(lens, 30.0), Some(bar));
        }
        views.clear_float(list, (&self.emitted, EMITTED), ROOM);
        unsafe { list.ResourceBarrier(&[written()]) };
        let bright = RECT {
            left: edge(WIDE_HALF[0] / 2),
            top: 0,
            right: edge(WIDE_HALF[0]),
            bottom: edge(WIDE_HALF[1]),
        };
        views.clear_float_in(list, (&self.emitted, EMITTED), 8.0, Some(bright));
        views.clear(list, (&self.light, IMAGE), [DARK; 4], None);
        views.clear_float(list, (&self.reflections, IMAGE + 1), 20.0);
        let barriers = [
            written(),
            moved(
                &self.depth,
                D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
            ),
        ];
        unsafe { list.ResourceBarrier(&barriers) };
    }

    /// Records on `list` the passes of `passes` with `settings` and `lens`
    /// after the keeper, the diffuse resolve and the reflections, as a
    /// frame has them.
    fn follow(
        list: &ID3D12GraphicsCommandList,
        (passes, views): (&Passes, &Views),
        settings: &Settings,
        lens: Lens,
    ) {
        let kept = Targets {
            image: views.gpu(EMITTED),
            depth: views.gpu(NULL_VIEW),
            size: WIDE_HALF,
            layers: 1,
            depth_size: WIDE_HALF,
            origin: None,
            camera: None,
            kept: None,
        };
        follow(list, passes, (Program::Emitted, &kept), settings, lens);
        let lifted = Targets {
            image: views.gpu(IMAGE),
            depth: views.gpu(DEPTH_READ),
            size: WIDE,
            layers: 1,
            depth_size: WIDE,
            origin: None,
            camera: None,
            kept: None,
        };
        follow(list, passes, (Program::Diffuse, &lifted), settings, lens);
        let filled = Targets {
            image: views.gpu(IMAGE + 1),
            depth: views.gpu(DEPTH_READ),
            size: WIDE_HALF,
            layers: 1,
            depth_size: WIDE,
            origin: None,
            camera: None,
            kept: None,
        };
        follow(
            list,
            passes,
            (Program::Reflections, &filled),
            settings,
            lens,
        );
    }

    /// Records on `list` the copies out of the resolve's light and the
    /// reflections, runs it on `host` and gives them back.
    fn read(&self, host: &Host, list: &mut HostList) -> SkyEdgeRead {
        let pc = list.list().clone();
        let pitch = WIDE[0] * 4;
        let half_pitch = (WIDE_HALF[0] * 4).next_multiple_of(256);
        let back = factory::make(host, Kind::ReadBack, u64::from(pitch * WIDE[1])).unwrap();
        let half_back =
            factory::make(host, Kind::ReadBack, u64::from(half_pitch * WIDE_HALF[1])).unwrap();
        let barriers = [&self.light, &self.reflections].map(|image| {
            moved(
                image,
                D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                D3D12_RESOURCE_STATE_COPY_SOURCE,
            )
        });
        unsafe { pc.ResourceBarrier(&barriers) };
        let light = (&self.light, DXGI_FORMAT_R32_UINT);
        copy_out_pitched(&pc, light, (WIDE, 1), (&back, pitch));
        let reflections = (&self.reflections, DXGI_FORMAT_R11G11B10_FLOAT);
        copy_out_pitched(&pc, reflections, (WIDE_HALF, 1), (&half_back, half_pitch));
        ran(host, list);
        SkyEdgeRead {
            light: (back, pitch),
            reflections: (half_back, half_pitch),
        }
    }
}

/// The black the resolve leaves at the sky edge, as R9G9B9E5.
const DARK: u32 = 0;

/// Spec 09 3.19's lift and reflections at a sky edge, with the game's own
/// camera: over a picture of [`WIDE`] whose left half is an open wall 10
/// metres away sending out 0.5 and whose right half is the sky above and a
/// wall past the far clamp below, both sending out a bright 8, three dark
/// bars 30 metres away, one, two and three texels wide, stand from top to
/// bottom. The resolve left black everywhere: the bars stay black, over
/// the sky and over the far wall alike, and the sky's texels too, while the
/// open wall is lifted to its estimate; and half-size reflections of the
/// sky, 20, are left on the sky alone, the bars' taking no sky and the open
/// wall's the estimate.
#[test]
fn thin_bars_before_the_sky_take_none_of_its_light() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let [width, height] = WIDE;
    let mirrors = Reflected {
        share: 1.0,
        sky: 0.0,
    };
    let settings = settings(0.8, Some(mirrors));
    for host in hosts() {
        let passes = Passes::new(&host).unwrap();
        let views = Views::new(host.device());
        let scene = SkyEdge::new(&host, &views);
        let mut list = HostList::make(&host).unwrap();
        let pc = list.list().clone();
        scene.draw(&pc, &views, GAME_LENS);
        SkyEdge::follow(&pc, (&passes, &views), &settings, GAME_LENS);
        let read = scene.read(&host, &mut list);
        let rows = [
            height / 8,
            height / 4,
            height / 2 - 2,
            height / 2 + 2,
            height * 3 / 4,
            height - 8,
        ];
        for (left, across) in BARS {
            for x in left..left + across {
                for y in rows {
                    let word = read.word(x, y);
                    assert_eq!(word, DARK, "bar at {x},{y}: {:?}", light_of(word));
                }
            }
        }
        for (x, y) in [
            (width * 5 / 8, height / 4),
            (width * 7 / 8, height / 8),
            (width - 1, 0),
        ] {
            let word = read.word(x, y);
            assert_eq!(word, DARK, "sky at {x},{y}: {:?}", light_of(word));
        }
        let open = light_of(read.word(width / 4, height / 2));
        assert!(
            open.iter().all(|part| *part > 0.2 && *part < 8.0),
            "the open wall: {open:?}"
        );
        for (left, across) in BARS {
            for x in left / 2..(left + across).div_ceil(2) {
                let now = read.mirrored(x, WIDE_HALF[1] / 4);
                assert!(
                    near(now, 0.0, PACKED_MARGIN),
                    "the bar's reflection at {x}: {now:?}"
                );
            }
        }
        let sky = read.mirrored(WIDE_HALF[0] * 15 / 16, WIDE_HALF[1] / 8);
        assert!(near(sky, 20.0, 0.5), "the sky's reflection: {sky:?}");
        let wall = read.mirrored(WIDE_HALF[0] / 4, WIDE_HALF[1] / 2);
        assert!(
            wall.iter().all(|part| *part > 0.2 && *part < 8.0),
            "the open wall's reflection: {wall:?}"
        );
    }
}

/// The hall's ceiling, its height above the eye in metres.
const HALL_CEILING: f32 = 3.0;

/// The hall's floor, its depth below the eye in metres.
const HALL_FLOOR: f32 = 1.5;

/// The hall's far wall, its distance in metres.
const HALL_WALL: f32 = 40.0;

/// The light the hall's ceiling sends out: next to none.
const CEILING_LIGHT: f32 = 0.05;

/// The light the hall's floor sends out, as sunlit ground does.
const FLOOR_LIGHT: f32 = 2.0;

/// The light the hall's far wall sends out.
const HALL_WALL_LIGHT: f32 = 0.5;

/// What the hall shows along depth row `y` of [`WIDE`] with `lens`: the
/// depth stored there and the light it sends out, the ceiling above the
/// eye's height and the floor below it until the far wall stands nearer.
fn hall_row(lens: Lens, y: u32) -> (f32, f32) {
    let across = (whole(y) + 0.5) / whole(WIDE[1]) * 2.0 - 1.0;
    let rise = -across * lens.half_height;
    let mut shown = (HALL_WALL, HALL_WALL_LIGHT);
    if rise > 0.0 && HALL_CEILING / rise < shown.0 {
        shown = (HALL_CEILING / rise, CEILING_LIGHT);
    }
    if rise < 0.0 && HALL_FLOOR / -rise < shown.0 {
        shown = (HALL_FLOOR / -rise, FLOOR_LIGHT);
    }
    (stored(lens, shown.0), shown.1)
}

/// The hall on one host: its depth, the light it sends out and the
/// resolve's light.
struct Hall {
    /// The depth, [`WIDE`].
    depth: ID3D12Resource,
    /// The light surfaces send out, [`WIDE_HALF`].
    emitted: ID3D12Resource,
    /// The resolve's light, [`WIDE`].
    light: ID3D12Resource,
}

impl Hall {
    /// The images on `host`, with their views among `views`.
    fn new(host: &Host, views: &Views) -> Self {
        let device = host.device();
        let hall = Self {
            depth: texture(host, DXGI_FORMAT_R32_FLOAT, WIDE, 1),
            emitted: texture(host, DXGI_FORMAT_R11G11B10_FLOAT, WIDE_HALF, 1),
            light: texture(host, DXGI_FORMAT_R32_UINT, WIDE, 1),
        };
        views.unordered(device, &hall.depth, DEPTH_WRITE);
        views.shader(device, &hall.depth, DEPTH_READ);
        views.unordered(device, &hall.emitted, EMITTED);
        views.unordered(device, &hall.light, IMAGE);
        hall
    }

    /// Records on `list` the hall drawn row by row for `lens`, each half-size
    /// row of the emitted light sending out what the depth row it covers
    /// shows, the resolve's light black and the depth then made readable.
    fn draw(&self, list: &ID3D12GraphicsCommandList, views: &Views, lens: Lens) {
        let heaps = [Some(views.seen.clone())];
        unsafe { list.SetDescriptorHeaps(&heaps) };
        let row = |y: u32, across: u32| RECT {
            left: 0,
            top: edge(y),
            right: edge(across),
            bottom: edge(y + 1),
        };
        for y in 0..WIDE[1] {
            let (depth, _) = hall_row(lens, y);
            views.clear_float_in(
                list,
                (&self.depth, DEPTH_WRITE),
                depth,
                Some(row(y, WIDE[0])),
            );
        }
        for y in 0..WIDE_HALF[1] {
            let (_, sent) = hall_row(lens, y * 2 + 1);
            let emitted = (&self.emitted, EMITTED);
            views.clear_float_in(list, emitted, sent, Some(row(y, WIDE_HALF[0])));
        }
        views.clear(list, (&self.light, IMAGE), [DARK; 4], None);
        let barriers = [
            written(),
            moved(
                &self.depth,
                D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
            ),
        ];
        unsafe { list.ResourceBarrier(&barriers) };
    }

    /// Records on `list` the passes of `passes` with `settings` and `lens`
    /// after the keeper and the diffuse resolve, copies the resolve's
    /// light out, runs it on `host` and gives it back with its rows' pitch.
    fn lifted(
        &self,
        (host, list): (&Host, &mut HostList),
        (passes, views): (&Passes, &Views),
        settings: &Settings,
        lens: Lens,
    ) -> (Buffer, u32) {
        let pc = list.list().clone();
        let kept = Targets {
            image: views.gpu(EMITTED),
            depth: views.gpu(NULL_VIEW),
            size: WIDE_HALF,
            layers: 1,
            depth_size: WIDE_HALF,
            origin: None,
            camera: None,
            kept: None,
        };
        follow(&pc, passes, (Program::Emitted, &kept), settings, lens);
        let lifted = Targets {
            image: views.gpu(IMAGE),
            depth: views.gpu(DEPTH_READ),
            size: WIDE,
            layers: 1,
            depth_size: WIDE,
            origin: None,
            camera: None,
            kept: None,
        };
        follow(&pc, passes, (Program::Diffuse, &lifted), settings, lens);
        let pitch = WIDE[0] * 4;
        let back = factory::make(host, Kind::ReadBack, u64::from(pitch * WIDE[1])).unwrap();
        let barrier = [moved(
            &self.light,
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
            D3D12_RESOURCE_STATE_COPY_SOURCE,
        )];
        unsafe { pc.ResourceBarrier(&barrier) };
        copy_out_pitched(
            &pc,
            (&self.light, DXGI_FORMAT_R32_UINT),
            (WIDE, 1),
            (&back, pitch),
        );
        ran(host, list);
        (back, pitch)
    }
}

/// Spec 09 3.19's lift where a surface faces the light of others and not
/// its own, with the game's own camera: in a hall whose dark ceiling, 3
/// metres above the eye, sends out 0.05, whose floor, 1.5 metres below it,
/// sends out a bright 2, as sunlit ground does, and whose far wall, 40
/// metres away, sends out 0.5, the resolve left black everywhere. The
/// ceiling faces down at the floor, as the underside of an arm does, and is
/// lifted to most of 0.8 of the floor's light, which its rays would find,
/// though its own tiles lie next to every point of it; never past 0.8 of
/// it. The floor faces the dark ceiling and takes under half of 0.8 of its
/// own light, which it cannot see.
#[test]
fn a_ceiling_takes_the_light_of_the_floor_it_faces() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let share = 0.8;
    let settings = settings(share, None);
    let faced = share * FLOOR_LIGHT;
    for host in hosts() {
        let passes = Passes::new(&host).unwrap();
        let views = Views::new(host.device());
        let hall = Hall::new(&host, &views);
        let mut list = HostList::make(&host).unwrap();
        hall.draw(list.list(), &views, GAME_LENS);
        let (back, pitch) =
            hall.lifted((&host, &mut list), (&passes, &views), &settings, GAME_LENS);
        let at = |x: u32, y: u32| light_of(word_at_pitched((&back, pitch), (x, y, 0), WIDE[1]));
        for x in [WIDE[0] / 4, WIDE[0] / 2] {
            for y in [20, 60, 120] {
                assert_eq!(hall_row(GAME_LENS, y).1.to_bits(), CEILING_LIGHT.to_bits());
                let now = at(x, y);
                assert!(
                    now.iter()
                        .all(|part| *part >= 0.6 * faced && *part <= faced),
                    "the ceiling at {x},{y}: {now:?}"
                );
            }
            for y in [420, 480, 530] {
                assert_eq!(hall_row(GAME_LENS, y).1.to_bits(), FLOOR_LIGHT.to_bits());
                let now = at(x, y);
                assert!(
                    now.iter().all(|part| *part > 0.0 && *part < 0.5 * faced),
                    "the floor at {x},{y}: {now:?}"
                );
            }
        }
    }
}
