//! Lists start as the console's do, with values of their own: the
//! pipeline a list is made or reset with is bound, and a PC list starting
//! a title list's recording, made or reset, draws under a scissor over
//! everything a target can hold.

use std::ffi::c_void;
use std::mem::ManuallyDrop;

use windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_CULL_MODE_NONE, D3D12_DESCRIPTOR_HEAP_DESC, D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
    D3D12_FILL_MODE_SOLID, D3D12_GRAPHICS_PIPELINE_STATE_DESC, D3D12_HEAP_FLAG_NONE,
    D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_DEFAULT, D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
    D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE, D3D12_RESOURCE_DESC,
    D3D12_RESOURCE_DIMENSION_TEXTURE2D, D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
    D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_RENDER_TARGET, D3D12_SHADER_BYTECODE,
    D3D12_SUBRESOURCE_FOOTPRINT, D3D12_TEXTURE_COPY_LOCATION, D3D12_TEXTURE_COPY_LOCATION_0,
    D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT, D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
    D3D12_VIEWPORT, ID3D12CommandAllocator, ID3D12DescriptorHeap, ID3D12GraphicsCommandList,
    ID3D12PipelineState, ID3D12Resource, ID3D12RootSignature,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_SAMPLE_DESC};
use windows::core::Interface;

use super::method;
use crate::host::Host;
use crate::list::handoff::{self, Run, Side};
use crate::list::host::HostList;
use crate::list::methods::slot;
use crate::list::object::{List, ListDescription, create_allocator, create_list, create_list_x};
use crate::memory::factory::{Kind, make};
use crate::object::{Object, S_OK};
use crate::output::draw::transition;
use crate::pipeline::{Bytecode, ComputeHead, create_compute};

/// `Reset(allocator, pipeline)`.
type Reset = unsafe extern "system" fn(*mut c_void, *mut c_void, *mut c_void) -> i32;

/// `Close()`.
type Close = unsafe extern "system" fn(*mut c_void) -> i32;

/// The target's side in pixels.
const SIDE: u32 = 8;

/// The host's row pitch of the target.
const PITCH: u32 = 256;

/// A program drawing one triangle over the whole target in green.
const PAINT: &str = r#"
#define ROOT "RootFlags(0)"
[RootSignature(ROOT)]
float4 corner(uint id : SV_VertexID) : SV_Position {
    float2 uv = float2((id << 1) & 2, id & 2);
    return float4(uv * float2(2, -2) + float2(-1, 1), 0, 1);
}
[RootSignature(ROOT)]
float4 paint() : SV_Target { return float4(0, 1, 0, 1); }
"#;

/// Releases the object at `this` once: the references left.
fn release(this: *mut c_void) -> u32 {
    let call: unsafe extern "system" fn(*mut c_void) -> u32 = unsafe { method(this, 0x10) };
    unsafe { call(this) }
}

/// A direct allocator.
fn allocator() -> *mut c_void {
    let mut out = std::ptr::null_mut();
    let id = ID3D12CommandAllocator::IID;
    let made = unsafe { create_allocator(std::ptr::null_mut(), 0, &raw const id, &raw mut out) };
    assert_eq!(made, S_OK);
    out
}

/// A title compute pipeline over a container of `fill` bytes.
fn title_pipeline(fill: u8) -> (Vec<u8>, *mut c_void) {
    let container = vec![fill; 48];
    let head = ComputeHead {
        root: 0x7073,
        stage: Bytecode {
            at: container.as_ptr(),
            length: container.len(),
        },
    };
    let id = ID3D12PipelineState::IID;
    let mut out = std::ptr::null_mut();
    let made = unsafe {
        create_compute(
            std::ptr::null_mut(),
            &raw const head,
            &raw const id,
            &raw mut out,
        )
    };
    assert_eq!(made, S_OK);
    (container, out)
}

/// The pipeline the list at `list` binds, as an address, once its calls
/// written down are applied.
fn bound(list: *mut c_void) -> usize {
    unsafe { crate::list::thin::settle(list) };
    unsafe { Object::<List>::state(list) }.lock().state.pipeline
}

/// A list made by `CreateCommandList` with `pipeline` and `allocator`.
fn made_with(allocator: *mut c_void, pipeline: *mut c_void) -> *mut c_void {
    let mut out = std::ptr::null_mut();
    let id = ID3D12GraphicsCommandList::IID;
    let made = unsafe {
        create_list(
            std::ptr::null_mut(),
            0,
            0,
            allocator,
            pipeline,
            &raw const id,
            &raw mut out,
        )
    };
    assert_eq!(made, S_OK);
    out
}

/// Lists made with a pipeline, by either form, and lists reset with one
/// start with it bound; made or reset with none, they start with none.
#[test]
fn lists_start_with_their_pipeline() {
    let (container, pipeline) = title_pipeline(0x6E);
    let allocator = allocator();
    let list = made_with(allocator, pipeline);
    assert_eq!(bound(list), pipeline.addr());
    let reset: Reset = unsafe { method(list, slot::RESET * 8) };
    assert_eq!(
        unsafe { reset(list, allocator, std::ptr::null_mut()) },
        S_OK
    );
    assert_eq!(bound(list), 0);
    assert_eq!(unsafe { reset(list, allocator, pipeline) }, S_OK);
    assert_eq!(bound(list), pipeline.addr());
    let plain = made_with(allocator, std::ptr::null_mut());
    assert_eq!(bound(plain), 0);
    let description = ListDescription::default();
    let mut out = std::ptr::null_mut();
    let id = ID3D12GraphicsCommandList::IID;
    let made = unsafe {
        create_list_x(
            std::ptr::null_mut(),
            &raw const description,
            allocator,
            pipeline,
            &raw const id,
            &raw mut out,
        )
    };
    assert_eq!(made, S_OK);
    assert_eq!(bound(out), pipeline.addr());
    assert_eq!((release(list), release(plain), release(out)), (0, 0, 0));
    assert_eq!((release(allocator), release(pipeline)), (0, 0));
    drop(container);
}

/// The pipeline and root signature drawing [`PAINT`] into a target of the
/// bytes family, on `host`.
fn painter(host: &Host) -> (ID3D12RootSignature, ID3D12PipelineState) {
    let vertex = ravana_d3d::compile_hlsl(PAINT, "corner", "vs_5_1").unwrap();
    let pixel = ravana_d3d::compile_hlsl(PAINT, "paint", "ps_5_1").unwrap();
    let root: ID3D12RootSignature =
        unsafe { host.device().CreateRootSignature(0, &vertex) }.unwrap();
    let mut description = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
        pRootSignature: unsafe { std::mem::transmute_copy(&root) },
        VS: D3D12_SHADER_BYTECODE {
            pShaderBytecode: vertex.as_ptr().cast(),
            BytecodeLength: vertex.len(),
        },
        PS: D3D12_SHADER_BYTECODE {
            pShaderBytecode: pixel.as_ptr().cast(),
            BytecodeLength: pixel.len(),
        },
        SampleMask: u32::MAX,
        PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
        NumRenderTargets: 1,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        ..Default::default()
    };
    description.RasterizerState.FillMode = D3D12_FILL_MODE_SOLID;
    description.RasterizerState.CullMode = D3D12_CULL_MODE_NONE;
    description.BlendState.RenderTarget[0].RenderTargetWriteMask = 0xF;
    description.RTVFormats[0] = DXGI_FORMAT(28);
    let pipeline = unsafe {
        host.device()
            .CreateGraphicsPipelineState(&raw const description)
    }
    .unwrap();
    (root, pipeline)
}

/// A render target of [`SIDE`] by [`SIDE`] in the bytes family, in the
/// render-target state, with its view.
fn target(host: &Host) -> (ID3D12Resource, ID3D12DescriptorHeap) {
    let properties = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_DEFAULT,
        ..Default::default()
    };
    let description = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: u64::from(SIDE),
        Height: SIDE,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT(28),
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
        ..Default::default()
    };
    let mut made: Option<ID3D12Resource> = None;
    unsafe {
        host.device().CreateCommittedResource(
            &raw const properties,
            D3D12_HEAP_FLAG_NONE,
            &raw const description,
            D3D12_RESOURCE_STATE_RENDER_TARGET,
            None,
            &raw mut made,
        )
    }
    .unwrap();
    let texture = made.unwrap();
    let views = D3D12_DESCRIPTOR_HEAP_DESC {
        Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
        NumDescriptors: 1,
        ..Default::default()
    };
    let heap: ID3D12DescriptorHeap =
        unsafe { host.device().CreateDescriptorHeap(&raw const views) }.unwrap();
    let view = unsafe { heap.GetCPUDescriptorHandleForHeapStart() };
    unsafe { host.device().CreateRenderTargetView(&texture, None, view) };
    (texture, heap)
}

/// Records on the PC list of the title list at `list` the target cleared
/// black and one triangle painted over it, with no scissor of its own.
fn record_paint(
    list: *mut c_void,
    painter: &(ID3D12RootSignature, ID3D12PipelineState),
    heap: &ID3D12DescriptorHeap,
) {
    let state = unsafe { Object::<List>::state(list) };
    let fields = state.lock();
    let pc = fields.host.as_ref().unwrap().list();
    let view = unsafe { heap.GetCPUDescriptorHandleForHeapStart() };
    let side = f32::from(u16::try_from(SIDE).unwrap());
    let viewport = D3D12_VIEWPORT {
        TopLeftX: 0.0,
        TopLeftY: 0.0,
        Width: side,
        Height: side,
        MinDepth: 0.0,
        MaxDepth: 1.0,
    };
    unsafe { pc.ClearRenderTargetView(view, &[0.0, 0.0, 0.0, 1.0], None) };
    unsafe { pc.OMSetRenderTargets(1, Some(&raw const view), false, None) };
    unsafe { pc.RSSetViewports(&[viewport]) };
    unsafe { pc.SetGraphicsRootSignature(&painter.0) };
    unsafe { pc.SetPipelineState(&painter.1) };
    unsafe { pc.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST) };
    unsafe { pc.DrawInstanced(3, 1, 0, 0) };
}

/// Closes the title list at `list` and runs its PC side on `host`.
fn close_and_run(host: &Host, list: *mut c_void) {
    let close: Close = unsafe { method(list, slot::CLOSE * 8) };
    assert_eq!(unsafe { close(list) }, S_OK);
    unsafe { crate::list::thin::settle(list) };
    let state = unsafe { Object::<List>::state(list) };
    handoff::whole(&[state], host).run(host);
}

/// The pixels of `texture`, in the render-target state, read back on
/// `host` by a PC list of its own.
fn pixels(host: &Host, texture: &ID3D12Resource) -> Vec<[u8; 4]> {
    let bytes = PITCH * SIDE;
    let back = make(host, Kind::ReadBack, u64::from(bytes)).unwrap();
    let mut list = HostList::fresh(host).unwrap();
    let target = D3D12_TEXTURE_COPY_LOCATION {
        pResource: ManuallyDrop::new(Some(back.resource.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                Offset: 0,
                Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                    Format: DXGI_FORMAT(28),
                    Width: SIDE,
                    Height: SIDE,
                    Depth: 1,
                    RowPitch: PITCH,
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
    let into = transition(
        texture,
        D3D12_RESOURCE_STATE_RENDER_TARGET,
        D3D12_RESOURCE_STATE_COPY_SOURCE,
    );
    let back_again = transition(
        texture,
        D3D12_RESOURCE_STATE_COPY_SOURCE,
        D3D12_RESOURCE_STATE_RENDER_TARGET,
    );
    unsafe { list.list().ResourceBarrier(&[into]) };
    let recording = list.list();
    unsafe { recording.CopyTextureRegion(&raw const target, 0, 0, 0, &raw const source, None) };
    unsafe { list.list().ResourceBarrier(&[back_again]) };
    drop(ManuallyDrop::into_inner(target.pResource));
    drop(ManuallyDrop::into_inner(source.pResource));
    assert!(list.close().is_ok());
    let run = Run {
        sides: vec![Side {
            host: list,
            uploads: Vec::new(),
        }],
        order: vec![0],
    };
    run.run(host);
    let read = std::ptr::with_exposed_provenance::<u8>(back.cpu);
    let rows = unsafe { std::slice::from_raw_parts(read, bytes as usize) };
    (0..SIDE as usize)
        .flat_map(|row| {
            (0..SIDE as usize).map(move |column| {
                let at = row * PITCH as usize + column * 4;
                [rows[at], rows[at + 1], rows[at + 2], rows[at + 3]]
            })
        })
        .collect()
}

/// On WARP or the card: a triangle drawn by a title list's PC list that
/// sets no scissor of its own paints the whole target, the list made and
/// then reset, as the console's lists start with a scissor over
/// everything where the PC's start with none.
#[test]
fn lists_start_with_a_whole_scissor() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let painter = painter(host);
    let (texture, heap) = target(host);
    let allocator = allocator();
    let list = made_with(allocator, std::ptr::null_mut());
    record_paint(list, &painter, &heap);
    close_and_run(host, list);
    assert!(
        pixels(host, &texture)
            .iter()
            .all(|&pixel| pixel == [0, 255, 0, 255])
    );
    let reset: Reset = unsafe { method(list, slot::RESET * 8) };
    assert_eq!(
        unsafe { reset(list, allocator, std::ptr::null_mut()) },
        S_OK
    );
    record_paint(list, &painter, &heap);
    close_and_run(host, list);
    assert!(
        pixels(host, &texture)
            .iter()
            .all(|&pixel| pixel == [0, 255, 0, 255])
    );
    assert_eq!((release(list), release(allocator)), (0, 0));
}
