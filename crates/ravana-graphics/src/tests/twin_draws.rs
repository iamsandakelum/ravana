//! Spec 03 3.6 on the card as the console sees what shaders write into a
//! depth texture, with values of their own: what a list writes into the
//! twins of a console 16-bit depth-stencil texture is in its planes for
//! the list's next draw, and for a program reading the depth copy in a
//! list run after.

use std::mem::ManuallyDrop;
use std::sync::{Arc, PoisonError};

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_BUFFER_UAV, D3D12_COMPARISON_FUNC_EQUAL, D3D12_COMPUTE_PIPELINE_STATE_DESC,
    D3D12_CPU_DESCRIPTOR_HANDLE, D3D12_CULL_MODE_NONE, D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
    D3D12_DEPTH_STENCIL_DESC, D3D12_DEPTH_STENCIL_VIEW_DESC, D3D12_DEPTH_STENCIL_VIEW_DESC_0,
    D3D12_DEPTH_STENCILOP_DESC, D3D12_DEPTH_WRITE_MASK_ZERO, D3D12_DESCRIPTOR_HEAP_DESC,
    D3D12_DESCRIPTOR_HEAP_FLAG_NONE, D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
    D3D12_DESCRIPTOR_HEAP_TYPE, D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
    D3D12_DESCRIPTOR_HEAP_TYPE_DSV, D3D12_DESCRIPTOR_HEAP_TYPE_RTV, D3D12_DSV_DIMENSION_TEXTURE2D,
    D3D12_DSV_FLAG_READ_ONLY_DEPTH, D3D12_DSV_FLAG_READ_ONLY_STENCIL, D3D12_FILL_MODE_SOLID,
    D3D12_GRAPHICS_PIPELINE_STATE_DESC, D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES,
    D3D12_HEAP_TYPE_DEFAULT, D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE, D3D12_RASTERIZER_DESC,
    D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_TEXTURE2D,
    D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET, D3D12_RESOURCE_STATE_RENDER_TARGET,
    D3D12_SHADER_BYTECODE, D3D12_SHADER_RESOURCE_VIEW_DESC, D3D12_SHADER_RESOURCE_VIEW_DESC_0,
    D3D12_SRV_DIMENSION_TEXTURE2D, D3D12_STENCIL_OP_KEEP, D3D12_TEX2D_DSV, D3D12_TEX2D_SRV,
    D3D12_TEXTURE_LAYOUT_UNKNOWN, D3D12_UAV_DIMENSION_BUFFER, D3D12_UNORDERED_ACCESS_VIEW_DESC,
    D3D12_UNORDERED_ACCESS_VIEW_DESC_0, D3D12_VIEWPORT, ID3D12DescriptorHeap, ID3D12PipelineState,
    ID3D12Resource, ID3D12RootSignature,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_SAMPLE_DESC};

use super::twins::{
    PITCH, PLANE, SIZE, copy_rows, depth_texture, each, footprint, release, rows, run, staged,
};
use crate::host::Host;
use crate::list::host::HostList;
use crate::memory::factory::{Buffer, Kind, make};
use crate::resource::copies::{PcTexture, transition};

/// The render-target state.
const RENDER_TARGET: u32 = 0x4;

/// The unordered-access state.
const UNORDERED_ACCESS: u32 = 0x8;

/// The depth-read state.
const DEPTH_READ: u32 = 0x20;

/// The state of a texture programs other than pixel programs read.
const NON_PIXEL_SHADER_RESOURCE: u32 = 0x40;

/// The copy-dest state.
const COPY_DEST: u32 = 0x400;

/// The copy-source state.
const COPY_SOURCE: u32 = 0x800;

/// The class the test draw's depth stands for, and the mask it tests.
const TESTED: (u16, u8) = (3, 5);

/// The material class written at column `x`: one more each 16 columns.
fn class(x: usize) -> u16 {
    u16::try_from(1 + x / 16).unwrap()
}

/// The mask written in row `y`: 5 in even rows, 9 in odd ones.
const fn mask(y: usize) -> u8 {
    if y.is_multiple_of(2) { 5 } else { 9 }
}

/// The 24-bit step the depth of `class` falls on: the class times the
/// float nearest 1/65535, as the title's draws and the twin's pass reckon
/// it.
fn step(class: u16) -> f64 {
    let depth = f32::from(class) * f32::from_bits(0x3780_0080);
    (f64::from(depth) * 16_777_215.0).round()
}

/// The rows of classes then the rows of masks, [`PLANE`] bytes apart.
fn class_rows() -> Vec<u8> {
    [
        rows(SIZE, |x, _| class(x).to_le_bytes()),
        rows(SIZE, |_, y| [mask(y)]),
    ]
    .concat()
}

/// The rows of classes one more than [`class`] gives, then the rows of
/// masks, as a second pass writing the twins leaves them.
fn next_class_rows() -> Vec<u8> {
    [
        rows(SIZE, |x, _| (class(x) + 1).to_le_bytes()),
        rows(SIZE, |_, y| [mask(y)]),
    ]
    .concat()
}

/// Records on `list` the classes into the depth plane's twin `plane` and
/// the masks into the stencil plane's twin `stencil`, each taken for
/// unordered access as a title's view of it is, from the rows of
/// [`class_rows`] in `staging`; noted written as a bound call's writes are.
fn write_classes(
    list: &mut HostList,
    (plane, stencil): (&Arc<PcTexture>, &Arc<PcTexture>),
    staging: &Buffer,
) {
    for (twin, format, offset) in [(plane, 57, 0), (stencil, 62, PLANE)] {
        list.want(twin, UNORDERED_ACCESS);
        list.want(twin, COPY_DEST);
        copy_rows(
            list,
            (twin.texture(), 0, (0, 0)),
            (&staging.resource, footprint(format, SIZE, offset)),
            true,
        );
    }
    list.twins_written();
}

/// The four-byte texels of [`SIZE`] in rows `pitch` bytes apart in the
/// read-back buffer `back`, row by row.
fn texels(back: &Buffer, pitch: usize) -> Vec<[u8; 4]> {
    each(|x, y| {
        let at = std::ptr::with_exposed_provenance::<[u8; 4]>(back.cpu + y * pitch + x * 4);
        unsafe { at.read_unaligned() }
    })
}

/// A descriptor heap of `count` slots of `kind` on `host`'s device,
/// visible to shaders when `visible`.
fn heap(
    host: &Host,
    kind: D3D12_DESCRIPTOR_HEAP_TYPE,
    count: u32,
    visible: bool,
) -> ID3D12DescriptorHeap {
    let description = D3D12_DESCRIPTOR_HEAP_DESC {
        Type: kind,
        NumDescriptors: count,
        Flags: if visible {
            D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE
        } else {
            D3D12_DESCRIPTOR_HEAP_FLAG_NONE
        },
        NodeMask: 0,
    };
    unsafe { host.device().CreateDescriptorHeap(&raw const description) }.unwrap()
}

/// Shader bytecode over `code`.
fn bytecode(code: &[u8]) -> D3D12_SHADER_BYTECODE {
    D3D12_SHADER_BYTECODE {
        pShaderBytecode: code.as_ptr().cast(),
        BytecodeLength: code.len(),
    }
}

/// The test draw's programs: one triangle over the whole target at the
/// depth of class 3, white wherever it passes.
const TEST_DRAW: &str = r#"
#define SIGNATURE "RootFlags(0)"
[RootSignature(SIGNATURE)]
float4 whole(uint index : SV_VertexID) : SV_Position {
    float depth = 3.0 * asfloat(0x37800080);
    return float4(float(index & 1) * 4.0 - 1.0, float(index >> 1) * 4.0 - 1.0, depth, 1.0);
}
[RootSignature(SIGNATURE)]
float4 white() : SV_Target {
    return 1.0;
}
"#;

/// The test draw's root signature and pipeline on `host`: depth tested
/// "equal" and not written, stencil tested "equal" and kept, into an 8-bit
/// RGBA target over a 24-bit depth with 8-bit stencil.
fn draw_pipeline(host: &Host) -> (ID3D12RootSignature, ID3D12PipelineState) {
    let vertex = ravana_d3d::compile_hlsl(TEST_DRAW, "whole", "vs_5_1").unwrap();
    let pixel = ravana_d3d::compile_hlsl(TEST_DRAW, "white", "ps_5_1").unwrap();
    let device = host.device();
    let root: ID3D12RootSignature = unsafe { device.CreateRootSignature(0, &pixel) }.unwrap();
    let kept = D3D12_DEPTH_STENCILOP_DESC {
        StencilFailOp: D3D12_STENCIL_OP_KEEP,
        StencilDepthFailOp: D3D12_STENCIL_OP_KEEP,
        StencilPassOp: D3D12_STENCIL_OP_KEEP,
        StencilFunc: D3D12_COMPARISON_FUNC_EQUAL,
    };
    let mut targets = [DXGI_FORMAT(0); 8];
    targets[0] = DXGI_FORMAT(28);
    let mut description = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
        pRootSignature: ManuallyDrop::new(Some(root.clone())),
        VS: bytecode(&vertex),
        PS: bytecode(&pixel),
        SampleMask: u32::MAX,
        RasterizerState: D3D12_RASTERIZER_DESC {
            FillMode: D3D12_FILL_MODE_SOLID,
            CullMode: D3D12_CULL_MODE_NONE,
            DepthClipEnable: true.into(),
            ..Default::default()
        },
        DepthStencilState: D3D12_DEPTH_STENCIL_DESC {
            DepthEnable: true.into(),
            DepthWriteMask: D3D12_DEPTH_WRITE_MASK_ZERO,
            DepthFunc: D3D12_COMPARISON_FUNC_EQUAL,
            StencilEnable: true.into(),
            StencilReadMask: u8::MAX,
            StencilWriteMask: 0,
            FrontFace: kept,
            BackFace: kept,
        },
        PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
        NumRenderTargets: 1,
        RTVFormats: targets,
        DSVFormat: DXGI_FORMAT(45),
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        ..Default::default()
    };
    description.BlendState.RenderTarget[0].RenderTargetWriteMask = 0xF;
    let made = unsafe { device.CreateGraphicsPipelineState(&raw const description) };
    drop(ManuallyDrop::into_inner(std::mem::take(
        &mut description.pRootSignature,
    )));
    (root, made.unwrap())
}

/// An 8-bit RGBA texture of [`SIZE`] on `host` to render to, made in the
/// render-target state.
fn colour_target(host: &Host) -> ID3D12Resource {
    let shape = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Alignment: 0,
        Width: SIZE.0 as u64,
        Height: u32::try_from(SIZE.1).unwrap(),
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT(28),
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
        Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
    };
    let properties = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_DEFAULT,
        ..Default::default()
    };
    let mut made: Option<ID3D12Resource> = None;
    let created = unsafe {
        host.device().CreateCommittedResource(
            &raw const properties,
            D3D12_HEAP_FLAG_NONE,
            &raw const shape,
            D3D12_RESOURCE_STATE_RENDER_TARGET,
            None,
            &raw mut made,
        )
    };
    assert!(created.is_ok());
    made.unwrap()
}

/// The test draw: its target, the views it renders through and its
/// pipeline.
#[derive(Debug)]
struct TestDraw {
    /// The 8-bit RGBA texture it renders to, in the render-target state.
    target: ID3D12Resource,
    /// The heaps holding the target's view and the read-only view of the
    /// depth copy.
    views: (ID3D12DescriptorHeap, ID3D12DescriptorHeap),
    /// Its root signature and pipeline.
    pipeline: (ID3D12RootSignature, ID3D12PipelineState),
}

impl TestDraw {
    /// The test draw on `host`, testing the depth copy `depth` through a
    /// view that reads both its planes.
    fn new(host: &Host, depth: &PcTexture) -> Self {
        let device = host.device();
        let target = colour_target(host);
        let views = (
            heap(host, D3D12_DESCRIPTOR_HEAP_TYPE_RTV, 1, false),
            heap(host, D3D12_DESCRIPTOR_HEAP_TYPE_DSV, 1, false),
        );
        let read_only = D3D12_DEPTH_STENCIL_VIEW_DESC {
            Format: DXGI_FORMAT(45),
            ViewDimension: D3D12_DSV_DIMENSION_TEXTURE2D,
            Flags: D3D12_DSV_FLAG_READ_ONLY_DEPTH | D3D12_DSV_FLAG_READ_ONLY_STENCIL,
            Anonymous: D3D12_DEPTH_STENCIL_VIEW_DESC_0 {
                Texture2D: D3D12_TEX2D_DSV { MipSlice: 0 },
            },
        };
        let colour = unsafe { views.0.GetCPUDescriptorHandleForHeapStart() };
        let tested = unsafe { views.1.GetCPUDescriptorHandleForHeapStart() };
        unsafe { device.CreateRenderTargetView(&target, None, colour) };
        unsafe {
            device.CreateDepthStencilView(depth.texture(), Some(&raw const read_only), tested);
        };
        Self {
            target,
            views,
            pipeline: draw_pipeline(host),
        }
    }

    /// Records on `list` the target cleared to black, then the draw with
    /// the tested mask as the stencil reference.
    fn record(&self, list: &HostList) {
        let commands = list.list();
        let colour = unsafe { self.views.0.GetCPUDescriptorHandleForHeapStart() };
        let tested = unsafe { self.views.1.GetCPUDescriptorHandleForHeapStart() };
        let (width, height) = (
            u16::try_from(SIZE.0).unwrap(),
            u16::try_from(SIZE.1).unwrap(),
        );
        let viewport = D3D12_VIEWPORT {
            TopLeftX: 0.0,
            TopLeftY: 0.0,
            Width: f32::from(width),
            Height: f32::from(height),
            MinDepth: 0.0,
            MaxDepth: 1.0,
        };
        let scissor = RECT {
            left: 0,
            top: 0,
            right: i32::from(width),
            bottom: i32::from(height),
        };
        unsafe { commands.ClearRenderTargetView(colour, &[0.0; 4], None) };
        unsafe { commands.SetGraphicsRootSignature(&self.pipeline.0) };
        unsafe { commands.SetPipelineState(&self.pipeline.1) };
        unsafe {
            commands.OMSetRenderTargets(1, Some(&raw const colour), false, Some(&raw const tested));
        };
        unsafe { commands.OMSetStencilRef(u32::from(TESTED.1)) };
        unsafe { commands.RSSetViewports(&[viewport]) };
        unsafe { commands.RSSetScissorRects(&[scissor]) };
        unsafe { commands.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST) };
        unsafe { commands.DrawInstanced(3, 1, 0, 0) };
    }
}

/// On the card, as the console sees what shaders write into a depth
/// texture: a list writes classes into the depth plane's twin of a 16-bit
/// console depth-stencil texture and masks into its stencil plane's twin,
/// then draws testing depth "equal" at a class's depth and stencil "equal"
/// at a mask. Before the draw the twins are given back, the stencil plane
/// copied and the depth plane drawn from its twin then and there, so the
/// draw lights exactly the texels of that class and mask.
#[test]
fn twins_written_are_tested_by_the_next_draw() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let (texture, copy) = depth_texture(0x7763_0000_0000, 118);
    let stencil = copy.twin().cloned().unwrap();
    let plane = copy.plane().cloned().unwrap();
    assert_eq!(
        (copy.format(), stencil.format(), plane.format()),
        (44, 60, 53)
    );
    let staging = staged(host, &class_rows());
    let back = make(host, Kind::ReadBack, PLANE as u64).unwrap();
    let draw = TestDraw::new(host, &copy);
    let mut list = HostList::fresh(host).unwrap();
    write_classes(&mut list, (&plane, &stencil), &staging);
    assert!(list.twins_pending());
    assert!(list.give_twins_back());
    assert!(!list.twins_pending());
    list.want(&copy, DEPTH_READ);
    draw.record(&list);
    transition(list.list(), &draw.target, RENDER_TARGET, COPY_SOURCE);
    copy_rows(
        &list,
        (&draw.target, 0, (0, 0)),
        (&back.resource, footprint(28, SIZE, 0)),
        false,
    );
    list.hold(staging);
    run(host, list);
    let passed: Vec<bool> = texels(&back, PITCH)
        .into_iter()
        .map(|texel| texel == [u8::MAX; 4])
        .collect();
    assert_eq!(
        passed,
        each(|x, y| class(x) == TESTED.0 && mask(y) == TESTED.1)
    );
    drop((draw, copy, stencil, plane));
    release(texture);
}

/// On the card, as the console sees two passes writing a depth texture
/// in one list: the twins written, then a draw testing depth and stencil
/// "equal", the twins written again with every class one more, then the
/// same draw again. Each draw finds the planes as the pass before it left
/// them, the depth plane drawn from its twin again after the second write,
/// so the second draw lights the texels the second classes put at the
/// tested class.
#[test]
fn twins_written_again_are_tested_by_the_draw_after() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let (texture, copy) = depth_texture(0x7765_0000_0000, 118);
    let stencil = copy.twin().cloned().unwrap();
    let plane = copy.plane().cloned().unwrap();
    let first = staged(host, &class_rows());
    let second = staged(host, &next_class_rows());
    let backs = [
        make(host, Kind::ReadBack, PLANE as u64).unwrap(),
        make(host, Kind::ReadBack, PLANE as u64).unwrap(),
    ];
    let draw = TestDraw::new(host, &copy);
    let mut list = HostList::fresh(host).unwrap();
    for (staging, back) in [&first, &second].into_iter().zip(&backs) {
        write_classes(&mut list, (&plane, &stencil), staging);
        assert!(list.twins_pending());
        assert!(list.give_twins_back());
        assert!(!list.twins_pending());
        list.want(&copy, DEPTH_READ);
        draw.record(&list);
        transition(list.list(), &draw.target, RENDER_TARGET, COPY_SOURCE);
        copy_rows(
            &list,
            (&draw.target, 0, (0, 0)),
            (&back.resource, footprint(28, SIZE, 0)),
            false,
        );
        transition(list.list(), &draw.target, COPY_SOURCE, RENDER_TARGET);
    }
    list.hold(first);
    list.hold(second);
    run(host, list);
    let passed = |back: &Buffer| -> Vec<bool> {
        texels(back, PITCH)
            .into_iter()
            .map(|texel| texel == [u8::MAX; 4])
            .collect()
    };
    assert_eq!(
        passed(&backs[0]),
        each(|x, y| class(x) == TESTED.0 && mask(y) == TESTED.1)
    );
    assert_eq!(
        passed(&backs[1]),
        each(|x, y| class(x) + 1 == TESTED.0 && mask(y) == TESTED.1)
    );
    drop((draw, copy, stencil, plane));
    release(texture);
}

/// The test program reading a depth: each texel's depth as a float, row
/// after row, into a buffer.
const READ_DEPTH: &str = r#"
#define SIGNATURE "DescriptorTable(SRV(t0), UAV(u0))"
Texture2D<float> depth : register(t0);
RWBuffer<float> read : register(u0);
[RootSignature(SIGNATURE)]
[numthreads(8, 8, 1)]
void main(uint3 at : SV_DispatchThreadID) {
    read[at.y * 64 + at.x] = depth.Load(int3(at.xy, 0));
}
"#;

/// The test program's root signature and pipeline on `host`.
fn read_pipeline(host: &Host) -> (ID3D12RootSignature, ID3D12PipelineState) {
    let code = ravana_d3d::compile_hlsl(READ_DEPTH, "main", "cs_5_1").unwrap();
    let device = host.device();
    let root: ID3D12RootSignature = unsafe { device.CreateRootSignature(0, &code) }.unwrap();
    let mut description = D3D12_COMPUTE_PIPELINE_STATE_DESC {
        pRootSignature: ManuallyDrop::new(Some(root.clone())),
        CS: bytecode(&code),
        ..Default::default()
    };
    let made = unsafe { device.CreateComputePipelineState(&raw const description) };
    drop(ManuallyDrop::into_inner(std::mem::take(
        &mut description.pRootSignature,
    )));
    (root, made.unwrap())
}

/// A heap on `host` shaders see holding a view of the depth plane of the
/// depth copy `depth`, then an unordered view of `out` as [`SIZE`] floats.
fn read_views(host: &Host, depth: &PcTexture, out: &Buffer) -> ID3D12DescriptorHeap {
    let device = host.device();
    let views = heap(host, D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, 2, true);
    let step =
        unsafe { device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV) };
    let first = unsafe { views.GetCPUDescriptorHandleForHeapStart() };
    let second = D3D12_CPU_DESCRIPTOR_HANDLE {
        ptr: first.ptr + usize::try_from(step).unwrap(),
    };
    let read = D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: DXGI_FORMAT(46),
        ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
            Texture2D: D3D12_TEX2D_SRV {
                MipLevels: 1,
                ..Default::default()
            },
        },
    };
    let written = D3D12_UNORDERED_ACCESS_VIEW_DESC {
        Format: DXGI_FORMAT(41),
        ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
        Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
            Buffer: D3D12_BUFFER_UAV {
                NumElements: u32::try_from(SIZE.0 * SIZE.1).unwrap(),
                ..Default::default()
            },
        },
    };
    unsafe { device.CreateShaderResourceView(depth.texture(), Some(&raw const read), first) };
    unsafe {
        device.CreateUnorderedAccessView(&out.resource, None, Some(&raw const written), second);
    };
    views
}

/// On the card: classes one list writes into the depth plane's twin of a
/// 16-bit console depth-stencil texture are, once that list has run, what
/// a compute program reads through a view of the depth copy in a list run
/// after: each texel the 24-bit step of its class.
#[test]
fn a_plane_given_back_is_read_by_the_next_list() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let (texture, copy) = depth_texture(0x7764_0000_0000, 118);
    let stencil = copy.twin().cloned().unwrap();
    let plane = copy.plane().cloned().unwrap();
    let staging = staged(host, &class_rows());
    let mut writer = HostList::fresh(host).unwrap();
    write_classes(&mut writer, (&plane, &stencil), &staging);
    writer.hold(staging);
    run(host, writer);
    let bytes = (SIZE.0 * SIZE.1 * 4) as u64;
    let out = make(host, Kind::Unordered, bytes).unwrap();
    let back = make(host, Kind::ReadBack, bytes).unwrap();
    let (root, pipeline) = read_pipeline(host);
    let views = read_views(host, &copy, &out);
    let table = unsafe { views.GetGPUDescriptorHandleForHeapStart() };
    let groups = (
        u32::try_from(SIZE.0 / 8).unwrap(),
        u32::try_from(SIZE.1 / 8).unwrap(),
    );
    let mut reader = HostList::fresh(host).unwrap();
    reader.want(&copy, NON_PIXEL_SHADER_RESOURCE);
    let commands = reader.list();
    unsafe { commands.SetDescriptorHeaps(&[Some(views.clone())]) };
    unsafe { commands.SetComputeRootSignature(&root) };
    unsafe { commands.SetPipelineState(&pipeline) };
    unsafe { commands.SetComputeRootDescriptorTable(0, table) };
    unsafe { commands.Dispatch(groups.0, groups.1, 1) };
    transition(commands, &out.resource, UNORDERED_ACCESS, COPY_SOURCE);
    unsafe { commands.CopyBufferRegion(&back.resource, 0, &out.resource, 0, bytes) };
    run(host, reader);
    let read: Vec<f64> = texels(&back, SIZE.0 * 4)
        .into_iter()
        .map(|word| (f64::from(f32::from_le_bytes(word)) * 16_777_215.0).round())
        .collect();
    assert_eq!(read, each(|x, _| step(class(x))));
    drop((copy, stencil, plane));
    release(texture);
}
