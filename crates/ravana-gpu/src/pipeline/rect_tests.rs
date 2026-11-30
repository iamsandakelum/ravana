//! A rectangle list drawn through a pipeline whose geometry program
//! completes the rectangles: whichever corner lies between the other two,
//! every pixel of each rectangle is drawn, its values continued linearly
//! from the three corners drawn and its flat values the first vertex's.

use std::ffi::CString;

use ravana_d3d::{Buffer, Gpu, MemoryKind};
use ravana_shader::dxil::container::Kind;
use ravana_shader::native::{
    Output, PixelInput, Program, Stage, StageIo, Usage, Vertex, VertexInput,
};
use ravana_shader::signature::{Signature, SignatureElement, Signatures};
use ravana_shader::translate::{rectangles, translate};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_CLEAR_VALUE, D3D12_CLEAR_VALUE_0, D3D12_CPU_DESCRIPTOR_HANDLE, D3D12_CULL_MODE_NONE,
    D3D12_DESCRIPTOR_HEAP_DESC, D3D12_DESCRIPTOR_HEAP_FLAG_NONE, D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
    D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_DEFAULT, D3D12_HEAP_TYPE_READBACK,
    D3D12_PLACED_SUBRESOURCE_FOOTPRINT, D3D12_RANGE, D3D12_RESOURCE_DESC,
    D3D12_RESOURCE_DIMENSION_BUFFER, D3D12_RESOURCE_DIMENSION_TEXTURE2D,
    D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET, D3D12_RESOURCE_FLAG_NONE,
    D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COPY_SOURCE,
    D3D12_RESOURCE_STATE_RENDER_TARGET, D3D12_SUBRESOURCE_FOOTPRINT, D3D12_TEXTURE_COPY_LOCATION,
    D3D12_TEXTURE_COPY_LOCATION_0, D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
    D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX, D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
    D3D12_TEXTURE_LAYOUT_UNKNOWN, D3D12_VERTEX_BUFFER_VIEW, D3D12_VIEWPORT, ID3D12DescriptorHeap,
    ID3D12Device, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_R32G32B32A32_FLOAT, DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC,
};

use crate::pipeline::pso::{self, Programs};
use crate::pipeline::root::{self, Roots};
use crate::pipeline::state::{GraphicsState, InputElement, Topology};
use crate::title_tests::transition;

/// The render target's width and height in pixels.
pub(crate) const SIZE: u32 = 16;

/// The console format of the render target: four 32-bit floats.
pub(crate) const TARGET_FORMAT: u32 = 2;

/// The value the render target is cleared to.
pub(crate) const CLEAR: f32 = -1.0;

/// Bytes per vertex: a position, four floats and four integers.
pub(crate) const STRIDE: u32 = 48;

/// The rectangles drawn, each its three corners in pixels in the order
/// drawn: the corner between the other two first, second, then third.
pub(crate) const RECTANGLES: [[[f32; 2]; 3]; 3] = [
    [[0.0, 0.0], [8.0, 0.0], [0.0, 8.0]],
    [[8.0, 0.0], [8.0, 8.0], [16.0, 8.0]],
    [[8.0, 8.0], [0.0, 16.0], [0.0, 8.0]],
];

/// `s_swappc_b64 s[4:5], s[4:5]`: the call of the fetch program.
const FETCH: u32 = 0xBE84_2104;

/// `s_endpgm`.
const END: u32 = 0xBF81_0000;

/// A console element `name` with semantic index `index`, of system value
/// `system_value` and `component` type, at `register`, all four channels.
fn element(
    name: &str,
    index: u32,
    system_value: u32,
    component: u32,
    register: u32,
) -> SignatureElement {
    SignatureElement {
        stream: 0,
        name: String::from(name),
        index,
        system_value,
        component,
        register: Some(register),
        mask: 0xF,
        used: 0xF,
        precision: 0,
    }
}

/// An export of `registers` to `target`, with `done`.
fn export(target: u32, registers: [u32; 4], done: bool) -> [u32; 2] {
    let [x, y, z, w] = registers;
    [
        0xF800_000F | u32::from(done) << 11 | target << 4,
        w << 24 | z << 16 | y << 8 | x,
    ]
}

/// The interpolation instruction `op` (0 `p1`, 1 `p2`, 2 `mov`) of channel
/// `channel` of attribute `attribute` into `destination` from `source`.
fn interpolation(op: u32, destination: u32, source: u32, attribute: u32, channel: u32) -> u32 {
    0xC800_0000 | destination << 18 | op << 16 | attribute << 10 | channel << 8 | source
}

/// A console program of `stage` and `io` running `words`.
fn program(stage: Stage, wave64: bool, io: StageIo, words: &[u32]) -> Program {
    Program {
        stage,
        wave64,
        vgprs: 16,
        sgprs: 16,
        lds_bytes: 0,
        layout: Vec::new(),
        bindings: Vec::new(),
        io,
        code: words.iter().flat_map(|word| word.to_le_bytes()).collect(),
    }
}

/// The console values the blit programs pass: a position, four floats
/// and four integers.
pub(crate) fn passed() -> Signature {
    Signature {
        elements: vec![
            element("SV_Position", 0, 1, 3, 0),
            element("TEXCOORD", 0, 0, 3, 1),
            element("TEXCOORD", 1, 0, 1, 2),
        ],
    }
}

/// The vertex program passing the three attributes its fetch call loads
/// to the position and two parameters, translated.
pub(crate) fn blit_vertex() -> Vec<u8> {
    let mut words = vec![FETCH];
    words.extend(export(12, [4, 5, 6, 7], true));
    words.extend(export(32, [8, 9, 10, 11], false));
    words.extend(export(33, [12, 13, 14, 15], false));
    words.push(END);
    let fetched = |row: u8| VertexInput {
        usage: Usage::Generic,
        row,
        mask: 0xF,
        vgpr: 4 + 4 * row,
    };
    let output = |row: u8| Output {
        usage: Usage::Generic,
        row,
        parameter: row - 1,
        half: false,
        packed: false,
    };
    let io = StageIo::Vertex(Vertex {
        inputs: vec![fetched(0), fetched(1), fetched(2)],
        outputs: vec![output(1), output(2)],
        user_sgprs: 6,
        fetch: true,
        vgpr_components: 0,
        clip_control: 0,
    });
    let signatures = Signatures {
        input: Signature {
            elements: vec![
                element("POSITION", 0, 0, 3, 0),
                element("TEXCOORD", 0, 0, 3, 1),
                element("TEXCOORD", 1, 0, 1, 2),
            ],
        },
        output: passed(),
        primitive: Signature::default(),
    };
    translate(&program(Stage::Vs, true, io, &words), &signatures)
        .unwrap()
        .container
}

/// The pixel program writing the first three floats interpolated and the
/// first integer flat, translated.
pub(crate) fn blit_pixel() -> Vec<u8> {
    let mut words = Vec::new();
    for channel in 0..3 {
        words.push(interpolation(0, 2 + channel, 0, 0, channel));
        words.push(interpolation(1, 2 + channel, 1, 0, channel));
    }
    words.push(interpolation(2, 5, 2, 1, 0));
    words.extend([0xF800_180F, 0x0504_0302, END]);
    let input = |row: u8, attribute: u8, flat: bool| PixelInput {
        usage: Usage::Generic,
        row,
        mask: 0xF,
        attribute,
        flat,
        half: false,
        packed: false,
        second_row: row,
    };
    let io = StageIo::Pixel {
        inputs: vec![input(1, 0, false), input(2, 1, true)],
        input_address: 2,
        shader_control: 0,
        patches: Vec::new(),
    };
    let mut reads = passed();
    reads.elements.remove(0);
    let signatures = Signatures {
        input: reads,
        output: Signature {
            elements: vec![element("SV_Target", 0, 64, 3, 0)],
        },
        primitive: Signature::default(),
    };
    translate(&program(Stage::Ps, false, io, &words), &signatures)
        .unwrap()
        .container
}

/// The fixed-function state: the console's rectangle lists, no culling,
/// the vertex layout of [`vertices`] and one float target.
pub(crate) fn rectangle_state() -> GraphicsState {
    let input = |name: &str, index: u32, format: u32, offset: u32| InputElement {
        name: CString::new(name).unwrap(),
        index,
        format,
        slot: 0,
        offset,
        per_instance: false,
        step_rate: 0,
    };
    let mut state = GraphicsState {
        inputs: vec![
            input("POSITION", 0, 2, 0),
            input("TEXCOORD", 0, 2, 16),
            input("TEXCOORD", 1, 3, 32),
        ],
        topology: Topology::Rectangle,
        target_count: 1,
        ..GraphicsState::default()
    };
    state.targets[0] = TARGET_FORMAT;
    state.rasterizer.CullMode = D3D12_CULL_MODE_NONE;
    state
}

/// The vertices of [`RECTANGLES`]: each corner's position, its pixel
/// position over the target's size as floats, and the rectangle's number
/// plus one as the flat value of its first corner, seven elsewhere.
pub(crate) fn vertices() -> Vec<u8> {
    let size = 16.0_f32;
    let mut words: Vec<u32> = Vec::new();
    for (number, corners) in (1_u16..).zip(RECTANGLES) {
        for (corner, [x, y]) in corners.into_iter().enumerate() {
            let flat = if corner == 0 { f32::from(number) } else { 7.0 };
            let position = [x / 8.0 - 1.0, 1.0 - y / 8.0, 0.5, 1.0];
            let interpolated = [x / size, y / size, 0.25, 1.0];
            words.extend(position.map(f32::to_bits));
            words.extend(interpolated.map(f32::to_bits));
            words.extend([flat.to_bits(), 0, 0, 0]);
        }
    }
    words.iter().flat_map(|word| word.to_le_bytes()).collect()
}

/// A committed resource of `desc` in a heap of `kind`, starting in
/// `state`, cleared to [`CLEAR`] when it is a render target.
fn committed(
    device: &ID3D12Device,
    kind: windows::Win32::Graphics::Direct3D12::D3D12_HEAP_TYPE,
    desc: &D3D12_RESOURCE_DESC,
    state: windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_STATES,
) -> ID3D12Resource {
    let properties = D3D12_HEAP_PROPERTIES {
        Type: kind,
        ..Default::default()
    };
    let clear = D3D12_CLEAR_VALUE {
        Format: desc.Format,
        Anonymous: D3D12_CLEAR_VALUE_0 { Color: [CLEAR; 4] },
    };
    let target = desc.Flags == D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET;
    let mut resource: Option<ID3D12Resource> = None;
    unsafe {
        device.CreateCommittedResource(
            &raw const properties,
            D3D12_HEAP_FLAG_NONE,
            desc,
            state,
            target.then_some(&raw const clear),
            &raw mut resource,
        )
    }
    .unwrap();
    resource.unwrap()
}

/// The render target and a view of it.
fn render_target(device: &ID3D12Device) -> (ID3D12Resource, ID3D12DescriptorHeap) {
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Alignment: 0,
        Width: u64::from(SIZE),
        Height: SIZE,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_R32G32B32A32_FLOAT,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
        Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
    };
    let target = committed(
        device,
        D3D12_HEAP_TYPE_DEFAULT,
        &desc,
        D3D12_RESOURCE_STATE_RENDER_TARGET,
    );
    let heap_desc = D3D12_DESCRIPTOR_HEAP_DESC {
        Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
        NumDescriptors: 1,
        Flags: D3D12_DESCRIPTOR_HEAP_FLAG_NONE,
        NodeMask: 0,
    };
    let views: ID3D12DescriptorHeap =
        unsafe { device.CreateDescriptorHeap(&raw const heap_desc) }.unwrap();
    let handle = unsafe { views.GetCPUDescriptorHandleForHeapStart() };
    unsafe { device.CreateRenderTargetView(&target, None, handle) };
    (target, views)
}

/// A buffer the CPU reads back, of `bytes` bytes.
pub(crate) fn readback(device: &ID3D12Device, bytes: u64) -> ID3D12Resource {
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Alignment: 0,
        Width: bytes,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_UNKNOWN,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: D3D12_RESOURCE_FLAG_NONE,
    };
    committed(
        device,
        D3D12_HEAP_TYPE_READBACK,
        &desc,
        D3D12_RESOURCE_STATE_COPY_DEST,
    )
}

/// Draws [`RECTANGLES`] with `programs` and `state` and gives the
/// render target's texels, four floats each, row by row.
fn draw(gpu: &mut Gpu, programs: Programs<'_>, state: &GraphicsState) -> Vec<f32> {
    let device = gpu.device().clone();
    let roots = Roots::new(&device).unwrap();
    let pipeline = pso::graphics(&device, &roots, programs, state).unwrap();
    let (target, views) = render_target(&device);
    let rtv: D3D12_CPU_DESCRIPTOR_HANDLE = unsafe { views.GetCPUDescriptorHandleForHeapStart() };
    let data = vertices();
    let vertex_buffer = Buffer::committed(gpu, MemoryKind::Upload, 1024, false).unwrap();
    assert!(vertex_buffer.write(0, &data));
    let context = Buffer::committed(gpu, MemoryKind::Upload, 256, false).unwrap();
    assert!(context.write(0, &[0; 256]));
    let pitch = SIZE * 16;
    let read = readback(&device, u64::from(pitch * SIZE));
    gpu.run(|commands| {
        let list = commands.list();
        let view = D3D12_VERTEX_BUFFER_VIEW {
            BufferLocation: vertex_buffer.gpu_address(),
            SizeInBytes: u32::try_from(data.len()).unwrap(),
            StrideInBytes: STRIDE,
        };
        let size = f32::from(u16::try_from(SIZE).unwrap());
        let viewport = D3D12_VIEWPORT {
            TopLeftX: 0.0,
            TopLeftY: 0.0,
            Width: size,
            Height: size,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        };
        let edge = i32::try_from(SIZE).unwrap();
        let scissor = RECT {
            left: 0,
            top: 0,
            right: edge,
            bottom: edge,
        };
        let destination = D3D12_TEXTURE_COPY_LOCATION {
            pResource: unsafe { std::mem::transmute_copy(&read) },
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                    Offset: 0,
                    Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                        Format: DXGI_FORMAT_R32G32B32A32_FLOAT,
                        Width: SIZE,
                        Height: SIZE,
                        Depth: 1,
                        RowPitch: pitch,
                    },
                },
            },
        };
        let source = D3D12_TEXTURE_COPY_LOCATION {
            pResource: unsafe { std::mem::transmute_copy(&target) },
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                SubresourceIndex: 0,
            },
        };
        let vertex_count = u32::try_from(RECTANGLES.len() * 3).unwrap();
        unsafe { list.ClearRenderTargetView(rtv, &[CLEAR; 4], None) };
        unsafe { list.SetGraphicsRootSignature(&roots.graphics) };
        unsafe { list.SetPipelineState(&pipeline) };
        unsafe { list.SetGraphicsRootConstantBufferView(root::VERTEX, context.gpu_address()) };
        unsafe { list.SetGraphicsRootConstantBufferView(root::PIXEL, context.gpu_address()) };
        unsafe { list.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST) };
        unsafe { list.IASetVertexBuffers(0, Some(&[view])) };
        unsafe { list.OMSetRenderTargets(1, Some(&raw const rtv), false, None) };
        unsafe { list.RSSetViewports(&[viewport]) };
        unsafe { list.RSSetScissorRects(&[scissor]) };
        unsafe { list.DrawInstanced(vertex_count, 1, 0, 0) };
        let copied = [transition(
            &target,
            D3D12_RESOURCE_STATE_RENDER_TARGET,
            D3D12_RESOURCE_STATE_COPY_SOURCE,
        )];
        unsafe { list.ResourceBarrier(&copied) };
        unsafe { list.CopyTextureRegion(&raw const destination, 0, 0, 0, &raw const source, None) };
    })
    .unwrap();
    let count = usize::try_from(SIZE * SIZE * 4).unwrap();
    let mut texels = vec![0.0_f32; count];
    let mut mapped: *mut std::ffi::c_void = std::ptr::null_mut();
    let whole = D3D12_RANGE {
        Begin: 0,
        End: count * 4,
    };
    unsafe { read.Map(0, Some(&raw const whole), Some(&raw mut mapped)) }.unwrap();
    unsafe { std::ptr::copy_nonoverlapping(mapped.cast::<f32>(), texels.as_mut_ptr(), count) };
    unsafe { read.Unmap(0, None) };
    texels
}

/// The texel pixel `(x, y)` gets: the values of the rectangle covering it
/// at its centre, or the clear value outside every rectangle.
pub(crate) fn expected(x: u32, y: u32) -> [f32; 4] {
    let number: u8 = match (x < 8, y < 8) {
        (true, true) => 1,
        (false, true) => 2,
        (true, false) => 3,
        (false, false) => return [CLEAR; 4],
    };
    let centre = |at: u32| (f32::from(u16::try_from(at).unwrap()) + 0.5) / 16.0;
    [centre(x), centre(y), 0.25, f32::from(number)]
}

/// Each rectangle covers all its pixels and nothing else, whichever of
/// its corners lies between the other two, with every float continued
/// linearly and the first vertex's flat value. Skipped without a Direct3D
/// 12 device.
#[test]
fn draws_rectangle_lists() {
    let Ok(mut gpu) = Gpu::new() else {
        return;
    };
    let vertex = blit_vertex();
    let pixel = blit_pixel();
    let geometry = rectangles(&vertex, &passed(), Some(&pixel)).unwrap();
    let programs = Programs {
        main: &vertex,
        kind: Kind::Vertex,
        geometry: Some(&geometry),
        pixel: Some(&pixel),
    };
    let texels = draw(&mut gpu, programs, &rectangle_state());
    for y in 0..SIZE {
        for x in 0..SIZE {
            let at = usize::try_from((y * SIZE + x) * 4).unwrap();
            let got = &texels[at..at + 4];
            let wanted = expected(x, y);
            let near = got
                .iter()
                .zip(wanted)
                .all(|(got, wanted)| (got - wanted).abs() < 1e-5);
            assert!(near, "pixel ({x}, {y}): {got:?}, not {wanted:?}");
        }
    }
}
