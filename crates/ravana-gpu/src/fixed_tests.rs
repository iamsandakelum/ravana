//! Tests of fixed-function GPU work on the game's memory: arena buffers
//! found through the page directory, as list translation finds them, used
//! as vertex, index, argument, copy, query and value buffers.

use ravana_core::memory::Event;
use ravana_d3d::{ComputeProgram, Gpu};
use ravana_sys::section::{Section, View};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D::Fxc::{D3DCOMPILE_OPTIMIZATION_LEVEL3, D3DCompile};
use windows::Win32::Graphics::Direct3D::{D3D_PRIMITIVE_TOPOLOGY_POINTLIST, ID3DBlob};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_BLEND_DESC, D3D12_BLEND_ONE, D3D12_BLEND_OP_ADD, D3D12_BLEND_ZERO,
    D3D12_COMMAND_SIGNATURE_DESC, D3D12_COMPARISON_FUNC_ALWAYS, D3D12_CULL_MODE_NONE,
    D3D12_DEPTH_STENCIL_DESC, D3D12_DEPTH_STENCILOP_DESC, D3D12_DEPTH_WRITE_MASK_ZERO,
    D3D12_DESCRIPTOR_HEAP_DESC, D3D12_DESCRIPTOR_HEAP_FLAG_NONE, D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
    D3D12_FILL_MODE_SOLID, D3D12_GRAPHICS_PIPELINE_STATE_DESC, D3D12_HEAP_FLAG_NONE,
    D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_DEFAULT, D3D12_INDEX_BUFFER_VIEW,
    D3D12_INDIRECT_ARGUMENT_DESC, D3D12_INDIRECT_ARGUMENT_TYPE_DISPATCH,
    D3D12_INPUT_CLASSIFICATION_PER_VERTEX_DATA, D3D12_INPUT_ELEMENT_DESC, D3D12_INPUT_LAYOUT_DESC,
    D3D12_LOGIC_OP_NOOP, D3D12_PLACED_SUBRESOURCE_FOOTPRINT, D3D12_PRIMITIVE_TOPOLOGY_TYPE_POINT,
    D3D12_QUERY_HEAP_DESC, D3D12_QUERY_HEAP_TYPE_TIMESTAMP, D3D12_QUERY_TYPE_TIMESTAMP,
    D3D12_RASTERIZER_DESC, D3D12_RENDER_TARGET_BLEND_DESC, D3D12_RESOURCE_DESC,
    D3D12_RESOURCE_DIMENSION_TEXTURE2D, D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
    D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_RENDER_TARGET, D3D12_SHADER_BYTECODE,
    D3D12_STENCIL_OP_KEEP, D3D12_SUBRESOURCE_FOOTPRINT, D3D12_TEXTURE_COPY_LOCATION,
    D3D12_TEXTURE_COPY_LOCATION_0, D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
    D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX, D3D12_TEXTURE_LAYOUT_UNKNOWN,
    D3D12_VERTEX_BUFFER_VIEW, D3D12_VIEWPORT, D3D12_WRITEBUFFERIMMEDIATE_MODE_MARKER_OUT,
    D3D12_WRITEBUFFERIMMEDIATE_PARAMETER, ID3D12CommandSignature, ID3D12DescriptorHeap,
    ID3D12GraphicsCommandList2, ID3D12PipelineState, ID3D12QueryHeap, ID3D12Resource,
    ID3D12RootSignature,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_R32_UINT, DXGI_FORMAT_R32G32B32A32_FLOAT, DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC,
};
use windows::core::{Interface, PCSTR, s};

use crate::directory::PAGE;
use crate::title::{Resolved, Title};
use crate::title_tests::{STEP, arena_at, records_buffer, shown, transition};

/// A vertex program passing a value from the vertex buffer to the pixel
/// program, which writes it to an unsigned render target.
const DRAW: &str = r#"
#define RS "RootFlags(ALLOW_INPUT_ASSEMBLER_INPUT_LAYOUT)"
struct Vertex { float4 position : POSITION; uint value : VALUE; };
struct Pixel { float4 position : SV_Position; nointerpolation uint value : VALUE; };
[RootSignature(RS)]
Pixel vertex(Vertex input) { Pixel output; output.position = input.position; output.value = input.value; return output; }
uint pixel(Pixel input) : SV_Target { return input.value; }
"#;

/// A program counting its groups at byte 0 of the buffer at `u0`.
const COUNT: &str = r#"
#define RS "UAV(u0)"
RWByteAddressBuffer counts : register(u0);
[RootSignature(RS)]
[numthreads(1, 1, 1)]
void main() { counts.InterlockedAdd(0, 1); }
"#;

/// `source` compiled by the system compiler for `entry` and `target`.
fn compile(source: &str, entry: &str, target: &str) -> Vec<u8> {
    let entry = std::ffi::CString::new(entry).unwrap();
    let target = std::ffi::CString::new(target).unwrap();
    let mut code: Option<ID3DBlob> = None;
    let mut errors: Option<ID3DBlob> = None;
    let result = unsafe {
        D3DCompile(
            source.as_ptr().cast(),
            source.len(),
            PCSTR::null(),
            None,
            None,
            PCSTR(entry.as_ptr().cast()),
            PCSTR(target.as_ptr().cast()),
            D3DCOMPILE_OPTIMIZATION_LEVEL3,
            0,
            &raw mut code,
            Some(&raw mut errors),
        )
    };
    let messages = errors.as_ref().map_or_else(Vec::new, blob_bytes);
    assert!(result.is_ok(), "{}", String::from_utf8_lossy(&messages));
    blob_bytes(&code.unwrap())
}

/// The bytes `blob` holds.
fn blob_bytes(blob: &ID3DBlob) -> Vec<u8> {
    let pointer = unsafe { blob.GetBufferPointer() };
    let size = unsafe { blob.GetBufferSize() };
    unsafe { std::slice::from_raw_parts(pointer.cast::<u8>(), size) }.to_vec()
}

/// The arena memory at `offset` past `base`, for fixed-function work.
fn resolved(memory: &Title, base: u64, offset: u64, bytes: u64) -> Resolved {
    memory.resolve(base + offset, bytes).unwrap()
}

/// The words of `view` from byte `at`.
fn read_words(view: &View, at: usize, count: usize) -> Vec<u32> {
    let mut bytes = vec![0_u8; count * 4];
    assert!(view.read(at, &mut bytes));
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|word| u32::from_le_bytes(*word))
        .collect()
}

/// Writes `values` into `view` from byte `at`.
fn write_words(view: &View, at: usize, values: &[u32]) {
    let bytes: Vec<u8> = values
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect();
    assert!(view.write(at, &bytes));
}

/// A copy from one arena into another, an immediate value write and a
/// query resolve into the second, all found through the directory.
fn copies_values_and_queries(
    gpu: &mut Gpu,
    memory: &Title,
    views: (&View, &View),
    bases: (u64, u64),
) {
    let pattern: Vec<u32> = (0..64).map(|index| 0xC0_0000 + index).collect();
    write_words(views.0, 0x7000, &pattern);
    let source = resolved(memory, bases.0, 0x7000, 256);
    let target = resolved(memory, bases.1, 0x6000, 256);
    let value = resolved(memory, bases.1, 0x2000, 4);
    let queries = resolved(memory, bases.1, 0x3000, 16);
    let desc = D3D12_QUERY_HEAP_DESC {
        Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP,
        Count: 2,
        NodeMask: 0,
    };
    let mut heap: Option<ID3D12QueryHeap> = None;
    unsafe { gpu.device().CreateQueryHeap(&raw const desc, &raw mut heap) }.unwrap();
    let heap = heap.unwrap();
    gpu.run(|commands| {
        let list = commands.list();
        unsafe {
            list.CopyBufferRegion(
                target.buffer,
                target.offset,
                source.buffer,
                source.offset,
                256,
            );
        }
        let immediate: ID3D12GraphicsCommandList2 = list.cast().unwrap();
        let parameters = [D3D12_WRITEBUFFERIMMEDIATE_PARAMETER {
            Dest: value.gpu,
            Value: 0x00C0_FFEE,
        }];
        let modes = [D3D12_WRITEBUFFERIMMEDIATE_MODE_MARKER_OUT];
        unsafe { immediate.WriteBufferImmediate(1, parameters.as_ptr(), Some(modes.as_ptr())) };
        unsafe { list.EndQuery(&heap, D3D12_QUERY_TYPE_TIMESTAMP, 0) };
        unsafe { list.EndQuery(&heap, D3D12_QUERY_TYPE_TIMESTAMP, 1) };
        unsafe {
            list.ResolveQueryData(
                &heap,
                D3D12_QUERY_TYPE_TIMESTAMP,
                0,
                2,
                queries.buffer,
                queries.offset,
            );
        }
    })
    .unwrap();
    assert_eq!(read_words(views.1, 0x6000, 64), pattern);
    assert_eq!(read_words(views.1, 0x2000, 1), [0x00C0_FFEE]);
    let stamps = read_words(views.1, 0x3000, 4);
    let first = u64::from(stamps[0]) | u64::from(stamps[1]) << 32;
    let second = u64::from(stamps[2]) | u64::from(stamps[3]) << 32;
    assert!(first > 0 && second >= first);
}

/// A dispatch whose arguments and count come from an arena.
fn indirect_arguments(gpu: &mut Gpu, memory: &Title, view: &View, base: u64) {
    write_words(view, 0x4000, &[3, 1, 1]);
    write_words(view, 0x4100, &[1]);
    let arguments = resolved(memory, base, 0x4000, 12);
    let count = resolved(memory, base, 0x4100, 4);
    let program = ComputeProgram::compile(gpu, COUNT).unwrap();
    let counts = records_buffer(gpu, &[[0; 4]]);
    let argument = D3D12_INDIRECT_ARGUMENT_DESC {
        Type: D3D12_INDIRECT_ARGUMENT_TYPE_DISPATCH,
        ..Default::default()
    };
    let desc = D3D12_COMMAND_SIGNATURE_DESC {
        ByteStride: 12,
        NumArgumentDescs: 1,
        pArgumentDescs: &raw const argument,
        NodeMask: 0,
    };
    let mut signature: Option<ID3D12CommandSignature> = None;
    unsafe {
        gpu.device().CreateCommandSignature(
            &raw const desc,
            None::<&ID3D12RootSignature>,
            &raw mut signature,
        )
    }
    .unwrap();
    let signature = signature.unwrap();
    gpu.run(|commands| {
        commands.use_program(&program);
        commands.root_uav(0, &counts);
        unsafe {
            commands.list().ExecuteIndirect(
                &signature,
                1,
                arguments.buffer,
                arguments.offset,
                count.buffer,
                count.offset,
            );
        }
    })
    .unwrap();
    let mut first = [0_u8; 4];
    assert!(counts.read(0, &mut first));
    assert_eq!(u32::from_le_bytes(first), 3);
}

/// The graphics pipeline of [`DRAW`] drawing points to one unsigned render
/// target, and its root signature.
fn draw_pipeline(gpu: &Gpu) -> (ID3D12RootSignature, ID3D12PipelineState) {
    let device = gpu.device();
    let vertex = compile(DRAW, "vertex", "vs_5_1");
    let pixel = compile(DRAW, "pixel", "ps_5_1");
    let root: ID3D12RootSignature = unsafe { device.CreateRootSignature(0, &vertex) }.unwrap();
    let elements = [
        D3D12_INPUT_ELEMENT_DESC {
            SemanticName: s!("POSITION"),
            SemanticIndex: 0,
            Format: DXGI_FORMAT_R32G32B32A32_FLOAT,
            InputSlot: 0,
            AlignedByteOffset: 0,
            InputSlotClass: D3D12_INPUT_CLASSIFICATION_PER_VERTEX_DATA,
            InstanceDataStepRate: 0,
        },
        D3D12_INPUT_ELEMENT_DESC {
            SemanticName: s!("VALUE"),
            SemanticIndex: 0,
            Format: DXGI_FORMAT_R32_UINT,
            InputSlot: 0,
            AlignedByteOffset: 16,
            InputSlotClass: D3D12_INPUT_CLASSIFICATION_PER_VERTEX_DATA,
            InstanceDataStepRate: 0,
        },
    ];
    let blend = D3D12_RENDER_TARGET_BLEND_DESC {
        BlendEnable: false.into(),
        LogicOpEnable: false.into(),
        SrcBlend: D3D12_BLEND_ONE,
        DestBlend: D3D12_BLEND_ZERO,
        BlendOp: D3D12_BLEND_OP_ADD,
        SrcBlendAlpha: D3D12_BLEND_ONE,
        DestBlendAlpha: D3D12_BLEND_ZERO,
        BlendOpAlpha: D3D12_BLEND_OP_ADD,
        LogicOp: D3D12_LOGIC_OP_NOOP,
        RenderTargetWriteMask: 0xF,
    };
    let stencil = D3D12_DEPTH_STENCILOP_DESC {
        StencilFailOp: D3D12_STENCIL_OP_KEEP,
        StencilDepthFailOp: D3D12_STENCIL_OP_KEEP,
        StencilPassOp: D3D12_STENCIL_OP_KEEP,
        StencilFunc: D3D12_COMPARISON_FUNC_ALWAYS,
    };
    let mut formats = [DXGI_FORMAT_UNKNOWN; 8];
    formats[0] = DXGI_FORMAT_R32_UINT;
    let desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
        pRootSignature: unsafe { std::mem::transmute_copy(&root) },
        VS: D3D12_SHADER_BYTECODE {
            pShaderBytecode: vertex.as_ptr().cast(),
            BytecodeLength: vertex.len(),
        },
        PS: D3D12_SHADER_BYTECODE {
            pShaderBytecode: pixel.as_ptr().cast(),
            BytecodeLength: pixel.len(),
        },
        BlendState: D3D12_BLEND_DESC {
            AlphaToCoverageEnable: false.into(),
            IndependentBlendEnable: false.into(),
            RenderTarget: [blend; 8],
        },
        SampleMask: u32::MAX,
        RasterizerState: D3D12_RASTERIZER_DESC {
            FillMode: D3D12_FILL_MODE_SOLID,
            CullMode: D3D12_CULL_MODE_NONE,
            DepthClipEnable: true.into(),
            ..Default::default()
        },
        DepthStencilState: D3D12_DEPTH_STENCIL_DESC {
            DepthEnable: false.into(),
            DepthWriteMask: D3D12_DEPTH_WRITE_MASK_ZERO,
            DepthFunc: D3D12_COMPARISON_FUNC_ALWAYS,
            StencilEnable: false.into(),
            StencilReadMask: 0xFF,
            StencilWriteMask: 0xFF,
            FrontFace: stencil,
            BackFace: stencil,
        },
        InputLayout: D3D12_INPUT_LAYOUT_DESC {
            pInputElementDescs: elements.as_ptr(),
            NumElements: 2,
        },
        PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_POINT,
        NumRenderTargets: 1,
        RTVFormats: formats,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        ..Default::default()
    };
    let pipeline: ID3D12PipelineState =
        unsafe { device.CreateGraphicsPipelineState(&raw const desc) }.unwrap();
    (root, pipeline)
}

/// A one-pixel unsigned render target, and its view.
fn render_target(gpu: &Gpu) -> (ID3D12Resource, ID3D12DescriptorHeap) {
    let device = gpu.device();
    let properties = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_DEFAULT,
        ..Default::default()
    };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Alignment: 0,
        Width: 1,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_R32_UINT,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
        Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
    };
    let mut target: Option<ID3D12Resource> = None;
    unsafe {
        device.CreateCommittedResource(
            &raw const properties,
            D3D12_HEAP_FLAG_NONE,
            &raw const desc,
            D3D12_RESOURCE_STATE_RENDER_TARGET,
            None,
            &raw mut target,
        )
    }
    .unwrap();
    let target = target.unwrap();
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

/// A point drawn from one arena's vertex and index buffers writes the
/// value of the vertex the index names, and the render target is copied
/// into the other arena as a texture footprint.
fn vertices_and_indices(gpu: &mut Gpu, memory: &Title, views: (&View, &View), bases: (u64, u64)) {
    let vertex = |value: u32| [0, 0, 0, 1.0_f32.to_bits(), value];
    let vertices: Vec<u32> = vertex(111).into_iter().chain(vertex(222)).collect();
    write_words(views.0, 0x5000, &vertices);
    write_words(views.0, 0x5100, &[1]);
    let vertex_buffer = resolved(memory, bases.0, 0x5000, 40);
    let index_buffer = resolved(memory, bases.0, 0x5100, 4);
    let footprint = resolved(memory, bases.1, 0x8000, 256);
    let (root, pipeline) = draw_pipeline(gpu);
    let (target, targets) = render_target(gpu);
    let handle = unsafe { targets.GetCPUDescriptorHandleForHeapStart() };
    gpu.run(|commands| {
        let list = commands.list();
        let vertex_views = [D3D12_VERTEX_BUFFER_VIEW {
            BufferLocation: vertex_buffer.gpu,
            SizeInBytes: 40,
            StrideInBytes: 20,
        }];
        let index_view = D3D12_INDEX_BUFFER_VIEW {
            BufferLocation: index_buffer.gpu,
            SizeInBytes: 4,
            Format: DXGI_FORMAT_R32_UINT,
        };
        let viewport = [D3D12_VIEWPORT {
            TopLeftX: 0.0,
            TopLeftY: 0.0,
            Width: 1.0,
            Height: 1.0,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        }];
        let scissor = [RECT {
            left: 0,
            top: 0,
            right: 1,
            bottom: 1,
        }];
        let to_copy = [transition(
            &target,
            D3D12_RESOURCE_STATE_RENDER_TARGET,
            D3D12_RESOURCE_STATE_COPY_SOURCE,
        )];
        unsafe { list.SetGraphicsRootSignature(&root) };
        unsafe { list.SetPipelineState(&pipeline) };
        unsafe { list.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_POINTLIST) };
        unsafe { list.IASetVertexBuffers(0, Some(&vertex_views)) };
        unsafe { list.IASetIndexBuffer(Some(&raw const index_view)) };
        unsafe { list.OMSetRenderTargets(1, Some(&raw const handle), false, None) };
        unsafe { list.RSSetViewports(&viewport) };
        unsafe { list.RSSetScissorRects(&scissor) };
        unsafe { list.DrawIndexedInstanced(1, 1, 0, 0, 0) };
        unsafe { list.ResourceBarrier(&to_copy) };
    })
    .unwrap();
    gpu.run(|commands| {
        let destination = D3D12_TEXTURE_COPY_LOCATION {
            pResource: unsafe { std::mem::transmute_copy(footprint.buffer) },
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                    Offset: footprint.offset,
                    Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                        Format: DXGI_FORMAT_R32_UINT,
                        Width: 1,
                        Height: 1,
                        Depth: 1,
                        RowPitch: 256,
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
        unsafe {
            commands.list().CopyTextureRegion(
                &raw const destination,
                0,
                0,
                0,
                &raw const source,
                None,
            );
        }
    })
    .unwrap();
    assert_eq!(read_words(views.1, 0x8000, 1), [222]);
}

/// Arena buffers, found through the directory as fixed-function work finds
/// the game's memory, work as vertex buffer, index buffer, indirect
/// arguments and count, copy source and destination, query resolve target
/// and immediate value target.
#[test]
#[ignore = "opens a section on the graphics card, whose commit the driver keeps until reboot"]
fn cross_adapter_buffer_uses() {
    let first_base = 1_u64 << 35;
    let second_base = first_base + 64 * PAGE;
    let Some((mut gpu, memory, first)) = arena_at(16 * STEP, first_base) else {
        return;
    };
    let second = Section::new(16 * STEP).unwrap();
    memory.follow(&Event::Mapped {
        va: second_base,
        bytes: second.size() as u64,
        section: shown(&second, 2),
        offset: 0,
        class: None,
    });
    memory.open_pending();
    let first_view = first.map().unwrap();
    let second_view = second.map().unwrap();
    let views = (&first_view, &second_view);
    let bases = (first_base, second_base);
    copies_values_and_queries(&mut gpu, &memory, views, bases);
    indirect_arguments(&mut gpu, &memory, &first_view, first_base);
    vertices_and_indices(&mut gpu, &memory, views, bases);
}
