//! The logo's objects on the card and what it records in the presenter's
//! list each frame, after the game's picture is drawn into the swap chain's
//! buffer and before the buffer is shown: the look over the picture as it
//! will be seen, the game's frame and any plane laid over it, its verdict
//! copied back, and the logo drawn where the verdict says. The game's own
//! textures are never touched.
//!
//! The logo is coverage, one byte a pixel, read as white premultiplied by
//! it. It is drawn through an sRGB view of the swap chain's buffer, so the
//! card blends it over the game's picture in linear light and encodes the
//! result again: thin strokes keep their true weight and edges get no dark
//! fringe. Pixels the ink misses are never written.

use std::mem::ManuallyDrop;

use windows::Win32::Foundation::{E_FAIL, RECT};
use windows::Win32::Graphics::Direct3D::{D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST, ID3DBlob};
use windows::Win32::Graphics::Direct3D12::{
    D3D_ROOT_SIGNATURE_VERSION_1, D3D12_BLEND_DESC, D3D12_BLEND_INV_SRC_ALPHA, D3D12_BLEND_ONE,
    D3D12_BLEND_OP_ADD, D3D12_BLEND_ZERO, D3D12_COLOR_WRITE_ENABLE_BLUE,
    D3D12_COLOR_WRITE_ENABLE_GREEN, D3D12_COLOR_WRITE_ENABLE_RED,
    D3D12_COMPUTE_PIPELINE_STATE_DESC, D3D12_CPU_DESCRIPTOR_HANDLE, D3D12_CULL_MODE_NONE,
    D3D12_DESCRIPTOR_HEAP_DESC, D3D12_DESCRIPTOR_HEAP_FLAG_NONE,
    D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE, D3D12_DESCRIPTOR_HEAP_TYPE,
    D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, D3D12_DESCRIPTOR_HEAP_TYPE_RTV, D3D12_DESCRIPTOR_RANGE,
    D3D12_DESCRIPTOR_RANGE_TYPE_SRV, D3D12_FILL_MODE_SOLID, D3D12_GPU_DESCRIPTOR_HANDLE,
    D3D12_GRAPHICS_PIPELINE_STATE_DESC, D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES,
    D3D12_HEAP_TYPE, D3D12_HEAP_TYPE_DEFAULT, D3D12_HEAP_TYPE_UPLOAD,
    D3D12_PLACED_SUBRESOURCE_FOOTPRINT, D3D12_PREDICATION_OP_EQUAL_ZERO,
    D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE, D3D12_RANGE, D3D12_RASTERIZER_DESC,
    D3D12_RENDER_TARGET_VIEW_DESC, D3D12_RENDER_TARGET_VIEW_DESC_0, D3D12_RESOURCE_BARRIER,
    D3D12_RESOURCE_BARRIER_0, D3D12_RESOURCE_BARRIER_FLAG_NONE, D3D12_RESOURCE_BARRIER_TYPE_UAV,
    D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_BUFFER, D3D12_RESOURCE_DIMENSION_TEXTURE2D,
    D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_FLAGS,
    D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COPY_SOURCE,
    D3D12_RESOURCE_STATE_GENERIC_READ, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
    D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE, D3D12_RESOURCE_STATE_PREDICATION,
    D3D12_RESOURCE_STATE_RENDER_TARGET, D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
    D3D12_RESOURCE_STATES, D3D12_RESOURCE_UAV_BARRIER, D3D12_ROOT_CONSTANTS, D3D12_ROOT_DESCRIPTOR,
    D3D12_ROOT_DESCRIPTOR_TABLE, D3D12_ROOT_PARAMETER, D3D12_ROOT_PARAMETER_0,
    D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS, D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
    D3D12_ROOT_PARAMETER_TYPE_UAV, D3D12_ROOT_SIGNATURE_DESC, D3D12_ROOT_SIGNATURE_FLAG_NONE,
    D3D12_RTV_DIMENSION_TEXTURE2D, D3D12_SHADER_BYTECODE, D3D12_SHADER_RESOURCE_VIEW_DESC,
    D3D12_SHADER_RESOURCE_VIEW_DESC_0, D3D12_SHADER_VISIBILITY_ALL, D3D12_SRV_DIMENSION_TEXTURE2D,
    D3D12_TEX2D_RTV, D3D12_TEX2D_SRV, D3D12_TEXTURE_COPY_LOCATION, D3D12_TEXTURE_COPY_LOCATION_0,
    D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT, D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
    D3D12_TEXTURE_LAYOUT_ROW_MAJOR, D3D12_TEXTURE_LAYOUT_UNKNOWN, D3D12_VIEWPORT,
    D3D12SerializeRootSignature, ID3D12DescriptorHeap, ID3D12Device, ID3D12GraphicsCommandList,
    ID3D12PipelineState, ID3D12Resource, ID3D12RootSignature,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_B8G8R8A8_UNORM_SRGB, DXGI_FORMAT_R8_UNORM,
    DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM_SRGB, DXGI_FORMAT_UNKNOWN,
    DXGI_SAMPLE_DESC,
};

use super::art::Coverage;
use super::place::Rect;
use super::screen::{
    CONSTANTS, Constants, DRAW, LOOK, TALLY_BYTES, TILE, VERDICT_AT, VERDICT_BYTES, Verdict,
};
use crate::output::draw::transition;
use crate::output::formats;

/// Views each swap-chain buffer has in the logo's heap: the buffer for the
/// look, then the logo for the draw.
const VIEWS: usize = 2;

/// A view's components each read from red: coverage read as white
/// premultiplied by it.
const RED_EVERYWHERE: u32 = 0x1000;

/// A view's components read as they are.
const AS_THEY_ARE: u32 = 0x1688;

/// The formats a swap chain's buffer is read in by the look and drawn
/// into by the logo, through an sRGB view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Views {
    /// What the look reads.
    pub(super) read: DXGI_FORMAT,
    /// What the logo is drawn through.
    pub(super) write: DXGI_FORMAT,
}

impl Views {
    /// The views of a swap chain's buffers in `format`: its bytes in
    /// either order; none for the ten-bit and half-float families, whose
    /// pictures the look does not judge.
    pub(super) const fn of(format: u32) -> Option<Self> {
        match format {
            formats::BYTES => Some(Self {
                read: DXGI_FORMAT_R8G8B8A8_UNORM,
                write: DXGI_FORMAT_R8G8B8A8_UNORM_SRGB,
            }),
            formats::BYTES_REVERSED => Some(Self {
                read: DXGI_FORMAT_B8G8R8A8_UNORM,
                write: DXGI_FORMAT_B8G8R8A8_UNORM_SRGB,
            }),
            _ => None,
        }
    }
}

/// The logo's programs and the one root signature they share: twelve
/// constants, a table of one view and the tally buffer.
#[derive(Debug)]
pub(super) struct Pipelines {
    /// The root signature.
    root: ID3D12RootSignature,
    /// The look, a thread a pixel.
    look: ID3D12PipelineState,
    /// The verdict, one thread.
    judge: ID3D12PipelineState,
    /// The logo's draw into a buffer of bytes in order.
    draw: ID3D12PipelineState,
    /// The logo's draw into a buffer of bytes in reverse order.
    draw_reversed: ID3D12PipelineState,
}

/// The logo's programs and its fixed objects.
#[derive(Debug)]
pub(super) struct Kit {
    /// The device they are on.
    device: ID3D12Device,
    /// The programs.
    pipelines: Pipelines,
    /// Views of the buffer and the logo, two for each buffer, visible to
    /// programs.
    views: ID3D12DescriptorHeap,
    /// Bytes between views.
    view_size: usize,
    /// The sRGB render target view of each buffer.
    targets: ID3D12DescriptorHeap,
    /// Bytes between render target views.
    target_size: usize,
    /// The look's counts and its verdict, which predicates the draw.
    tally: ID3D12Resource,
    /// Each buffer's verdict, copied back.
    readback: ID3D12Resource,
}

/// The logo on the card at one size, and the upload its pixels come in
/// until they are copied.
#[derive(Debug)]
pub(super) struct Logo {
    /// The coverage texture.
    texture: ID3D12Resource,
    /// The pixels, laid out for the copy, until it is recorded.
    upload: Option<ID3D12Resource>,
    /// Where the pixels are in the upload.
    footprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
    /// Width and height in pixels.
    size: (u32, u32),
}

/// A barrier between unordered writes to `resource` and what follows. It
/// does not hold a reference of its own to the resource.
fn unordered(resource: &ID3D12Resource) -> D3D12_RESOURCE_BARRIER {
    D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            UAV: ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER {
                pResource: unsafe {
                    std::mem::transmute_copy::<ID3D12Resource, ManuallyDrop<Option<ID3D12Resource>>>(
                        resource,
                    )
                },
            }),
        },
    }
}

/// A committed resource of `desc` on a heap of `kind`, starting in
/// `state`.
fn committed(
    device: &ID3D12Device,
    kind: D3D12_HEAP_PROPERTIES,
    desc: &D3D12_RESOURCE_DESC,
    state: D3D12_RESOURCE_STATES,
) -> windows::core::Result<ID3D12Resource> {
    let mut made: Option<ID3D12Resource> = None;
    unsafe {
        device.CreateCommittedResource(
            &raw const kind,
            D3D12_HEAP_FLAG_NONE,
            desc,
            state,
            None,
            &raw mut made,
        )
    }?;
    made.ok_or_else(|| windows::core::Error::from(E_FAIL))
}

/// The properties of a heap of `kind`.
fn heap(kind: D3D12_HEAP_TYPE) -> D3D12_HEAP_PROPERTIES {
    D3D12_HEAP_PROPERTIES {
        Type: kind,
        ..Default::default()
    }
}

/// The description of a buffer of `bytes` with `flags`.
fn buffer_desc(bytes: u64, flags: D3D12_RESOURCE_FLAGS) -> D3D12_RESOURCE_DESC {
    D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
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
        Flags: flags,
        ..Default::default()
    }
}

/// Program `entry` of `source` for `target`.
fn compiled(source: &str, entry: &str, target: &str) -> Result<Vec<u8>, String> {
    ravana_d3d::compile_hlsl(source, entry, target).map_err(|error| error.to_string())
}

/// The bytecode of `program`.
const fn bytecode(program: &[u8]) -> D3D12_SHADER_BYTECODE {
    D3D12_SHADER_BYTECODE {
        pShaderBytecode: program.as_ptr().cast(),
        BytecodeLength: program.len(),
    }
}

/// The root signature: [`CONSTANTS`] constants at `b0`, a table of one
/// view at `t0` and the tally buffer at `u0`, seen by every stage.
fn root(device: &ID3D12Device) -> Result<ID3D12RootSignature, String> {
    let range = D3D12_DESCRIPTOR_RANGE {
        RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
        NumDescriptors: 1,
        BaseShaderRegister: 0,
        RegisterSpace: 0,
        OffsetInDescriptorsFromTableStart: 0,
    };
    let parameters = [
        D3D12_ROOT_PARAMETER {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
            Anonymous: D3D12_ROOT_PARAMETER_0 {
                Constants: D3D12_ROOT_CONSTANTS {
                    ShaderRegister: 0,
                    RegisterSpace: 0,
                    Num32BitValues: CONSTANTS,
                },
            },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
        },
        D3D12_ROOT_PARAMETER {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
            Anonymous: D3D12_ROOT_PARAMETER_0 {
                DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE {
                    NumDescriptorRanges: 1,
                    pDescriptorRanges: &raw const range,
                },
            },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
        },
        D3D12_ROOT_PARAMETER {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_UAV,
            Anonymous: D3D12_ROOT_PARAMETER_0 {
                Descriptor: D3D12_ROOT_DESCRIPTOR {
                    ShaderRegister: 0,
                    RegisterSpace: 0,
                },
            },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
        },
    ];
    let desc = D3D12_ROOT_SIGNATURE_DESC {
        NumParameters: u32::try_from(parameters.len()).unwrap_or(0),
        pParameters: parameters.as_ptr(),
        NumStaticSamplers: 0,
        pStaticSamplers: std::ptr::null(),
        Flags: D3D12_ROOT_SIGNATURE_FLAG_NONE,
    };
    let mut blob: Option<ID3DBlob> = None;
    unsafe {
        D3D12SerializeRootSignature(
            &raw const desc,
            D3D_ROOT_SIGNATURE_VERSION_1,
            &raw mut blob,
            None,
        )
    }
    .map_err(|error| error.to_string())?;
    let blob = blob.ok_or_else(|| String::from("no root signature"))?;
    let start = unsafe { blob.GetBufferPointer() }.cast::<u8>();
    let length = unsafe { blob.GetBufferSize() };
    let bytes = unsafe { std::slice::from_raw_parts(start, length) };
    unsafe { device.CreateRootSignature(0, bytes) }.map_err(|error| error.to_string())
}

/// A compute pipeline running `program` under `root`.
fn compute(
    device: &ID3D12Device,
    root: &ID3D12RootSignature,
    program: &[u8],
) -> Result<ID3D12PipelineState, String> {
    let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
        pRootSignature: ManuallyDrop::new(Some(root.clone())),
        CS: bytecode(program),
        ..Default::default()
    };
    let made = unsafe { device.CreateComputePipelineState(&raw const desc) };
    drop(ManuallyDrop::into_inner(desc.pRootSignature));
    made.map_err(|error| error.to_string())
}

/// The draw's pipeline: premultiplied colour added over what the buffer
/// holds, through an sRGB view of `format`, the view's own, its alpha left
/// as it is.
fn drawing(
    device: &ID3D12Device,
    root: &ID3D12RootSignature,
    (vertex, pixel): (&[u8], &[u8]),
    format: DXGI_FORMAT,
) -> Result<ID3D12PipelineState, String> {
    let mut blend = D3D12_BLEND_DESC::default();
    let target = &mut blend.RenderTarget[0];
    target.BlendEnable = true.into();
    target.SrcBlend = D3D12_BLEND_ONE;
    target.DestBlend = D3D12_BLEND_INV_SRC_ALPHA;
    target.BlendOp = D3D12_BLEND_OP_ADD;
    target.SrcBlendAlpha = D3D12_BLEND_ZERO;
    target.DestBlendAlpha = D3D12_BLEND_ONE;
    target.BlendOpAlpha = D3D12_BLEND_OP_ADD;
    target.RenderTargetWriteMask = u8::try_from(
        D3D12_COLOR_WRITE_ENABLE_RED.0
            | D3D12_COLOR_WRITE_ENABLE_GREEN.0
            | D3D12_COLOR_WRITE_ENABLE_BLUE.0,
    )
    .unwrap_or(0);
    let desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
        pRootSignature: ManuallyDrop::new(Some(root.clone())),
        VS: bytecode(vertex),
        PS: bytecode(pixel),
        BlendState: blend,
        SampleMask: u32::MAX,
        RasterizerState: D3D12_RASTERIZER_DESC {
            FillMode: D3D12_FILL_MODE_SOLID,
            CullMode: D3D12_CULL_MODE_NONE,
            DepthClipEnable: true.into(),
            ..Default::default()
        },
        PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
        NumRenderTargets: 1,
        RTVFormats: std::array::from_fn(|index| {
            if index == 0 {
                format
            } else {
                DXGI_FORMAT_UNKNOWN
            }
        }),
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        ..Default::default()
    };
    let made = unsafe { device.CreateGraphicsPipelineState(&raw const desc) };
    drop(ManuallyDrop::into_inner(desc.pRootSignature));
    made.map_err(|error| error.to_string())
}

impl Pipelines {
    /// The programs compiled and their pipelines made on `device`.
    ///
    /// # Errors
    ///
    /// Returns the compiler's or the device's message.
    pub(super) fn new(device: &ID3D12Device) -> Result<Self, String> {
        let root = root(device)?;
        let look = compute(device, &root, &compiled(LOOK, "look", "cs_5_1")?)?;
        let judge = compute(device, &root, &compiled(LOOK, "judge", "cs_5_1")?)?;
        let vertex = compiled(DRAW, "vs", "vs_5_1")?;
        let pixel = compiled(DRAW, "ps", "ps_5_1")?;
        let draw = drawing(
            device,
            &root,
            (&vertex, &pixel),
            DXGI_FORMAT_R8G8B8A8_UNORM_SRGB,
        )?;
        let draw_reversed = drawing(
            device,
            &root,
            (&vertex, &pixel),
            DXGI_FORMAT_B8G8R8A8_UNORM_SRGB,
        )?;
        Ok(Self {
            root,
            look,
            judge,
            draw,
            draw_reversed,
        })
    }
}

/// A descriptor heap of `count` descriptors of `kind` on `device`, visible
/// to shaders when `visible`, and the bytes between its descriptors.
fn descriptors(
    device: &ID3D12Device,
    kind: D3D12_DESCRIPTOR_HEAP_TYPE,
    count: usize,
    visible: bool,
) -> windows::core::Result<(ID3D12DescriptorHeap, usize)> {
    let desc = D3D12_DESCRIPTOR_HEAP_DESC {
        Type: kind,
        NumDescriptors: u32::try_from(count).unwrap_or(u32::MAX),
        Flags: if visible {
            D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE
        } else {
            D3D12_DESCRIPTOR_HEAP_FLAG_NONE
        },
        NodeMask: 0,
    };
    let heap: ID3D12DescriptorHeap = unsafe { device.CreateDescriptorHeap(&raw const desc) }?;
    let size = unsafe { device.GetDescriptorHandleIncrementSize(kind) };
    Ok((heap, usize::try_from(size).unwrap_or(0)))
}

/// A view of the first level of a texture in `format`, its components
/// read as `mapping` says.
const fn texture_view(format: DXGI_FORMAT, mapping: u32) -> D3D12_SHADER_RESOURCE_VIEW_DESC {
    D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: format,
        ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
        Shader4ComponentMapping: mapping,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
            Texture2D: D3D12_TEX2D_SRV {
                MostDetailedMip: 0,
                MipLevels: 1,
                PlaneSlice: 0,
                ResourceMinLODClamp: 0.0,
            },
        },
    }
}

/// Card memory `resource` takes, in bytes.
pub(super) fn bytes_of(device: &ID3D12Device, resource: &ID3D12Resource) -> u64 {
    let desc = unsafe { resource.GetDesc() };
    unsafe { device.GetResourceAllocationInfo(0, &[desc]) }.SizeInBytes
}

impl Kit {
    /// The programs, heaps and buffers for a swap chain of `buffers`
    /// buffers on `device`.
    ///
    /// # Errors
    ///
    /// Returns the compiler's or the device's message.
    pub(super) fn new(device: &ID3D12Device, buffers: usize) -> Result<Self, String> {
        let text = |error: windows::core::Error| error.to_string();
        let pipelines = Pipelines::new(device)?;
        let (views, view_size) = descriptors(
            device,
            D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
            buffers * VIEWS,
            true,
        )
        .map_err(text)?;
        let (targets, target_size) =
            descriptors(device, D3D12_DESCRIPTOR_HEAP_TYPE_RTV, buffers, false).map_err(text)?;
        let tally = committed(
            device,
            heap(D3D12_HEAP_TYPE_DEFAULT),
            &buffer_desc(TALLY_BYTES, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS),
            D3D12_RESOURCE_STATE_COMMON,
        )
        .map_err(text)?;
        let slots = u64::try_from(buffers).unwrap_or(u64::MAX);
        let readback = super::readback(device, slots * VERDICT_BYTES).map_err(text)?;
        Ok(Self {
            device: device.clone(),
            pipelines,
            views,
            view_size,
            targets,
            target_size,
            tally,
            readback,
        })
    }

    /// The shader-visible view `index` of the heap, on the CPU and the
    /// card.
    fn view(&self, index: usize) -> (D3D12_CPU_DESCRIPTOR_HANDLE, D3D12_GPU_DESCRIPTOR_HANDLE) {
        let cpu = unsafe { self.views.GetCPUDescriptorHandleForHeapStart() };
        let gpu = unsafe { self.views.GetGPUDescriptorHandleForHeapStart() };
        let offset = index * self.view_size;
        (
            D3D12_CPU_DESCRIPTOR_HANDLE {
                ptr: cpu.ptr + offset,
            },
            D3D12_GPU_DESCRIPTOR_HANDLE {
                ptr: gpu.ptr + u64::try_from(offset).unwrap_or(0),
            },
        )
    }

    /// The render target view of buffer `slot`.
    fn target(&self, slot: usize) -> D3D12_CPU_DESCRIPTOR_HANDLE {
        let start = unsafe { self.targets.GetCPUDescriptorHandleForHeapStart() };
        D3D12_CPU_DESCRIPTOR_HANDLE {
            ptr: start.ptr + slot * self.target_size,
        }
    }

    /// Records into `list` the look over the part `area` of `buffer`, a
    /// swap chain's buffer being drawn with `views`, for buffer `slot`: the
    /// buffer made readable for it and drawable again after, as
    /// [`Kit::look`] says.
    pub(super) fn look_at_buffer(
        &self,
        list: &ID3D12GraphicsCommandList,
        (buffer, views): (&ID3D12Resource, Views),
        area: [u32; 4],
        slot: usize,
    ) {
        let (drawing, reading) = (
            D3D12_RESOURCE_STATE_RENDER_TARGET,
            D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
        );
        unsafe { list.ResourceBarrier(&[transition(buffer, drawing, reading)]) };
        self.look(list, (buffer, views.read), area, slot);
        unsafe { list.ResourceBarrier(&[transition(buffer, reading, drawing)]) };
    }

    /// Records into `list` the look over the part `area` of `picture`, 8-bit
    /// colour read in `format` by compute programs, for buffer `slot`: the
    /// verdict written where the draw reads it and copied into the slot's
    /// place in the readback buffer.
    pub(super) fn look(
        &self,
        list: &ID3D12GraphicsCommandList,
        (picture, format): (&ID3D12Resource, DXGI_FORMAT),
        area: [u32; 4],
        slot: usize,
    ) {
        let view = texture_view(format, AS_THEY_ARE);
        let (cpu, gpu) = self.view(slot * VIEWS);
        unsafe {
            self.device
                .CreateShaderResourceView(picture, Some(&raw const view), cpu);
        }
        let constants = Constants::look(area);
        let tally = unsafe { self.tally.GetGPUVirtualAddress() };
        let pipelines = &self.pipelines;
        unsafe {
            list.ResourceBarrier(&[transition(
                &self.tally,
                D3D12_RESOURCE_STATE_COMMON,
                D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
            )]);
        }
        unsafe { list.SetComputeRootSignature(&pipelines.root) };
        unsafe { list.SetDescriptorHeaps(&[Some(self.views.clone())]) };
        unsafe { list.SetPipelineState(&pipelines.look) };
        unsafe {
            list.SetComputeRoot32BitConstants(
                0,
                CONSTANTS,
                std::ptr::from_ref(&constants).cast(),
                0,
            );
        }
        unsafe { list.SetComputeRootDescriptorTable(1, gpu) };
        unsafe { list.SetComputeRootUnorderedAccessView(2, tally) };
        unsafe { list.Dispatch(area[2].div_ceil(TILE), area[3].div_ceil(TILE), 1) };
        unsafe { list.ResourceBarrier(&[unordered(&self.tally)]) };
        unsafe { list.SetPipelineState(&pipelines.judge) };
        unsafe { list.Dispatch(1, 1, 1) };
        unsafe {
            list.ResourceBarrier(&[transition(
                &self.tally,
                D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                D3D12_RESOURCE_STATES(
                    D3D12_RESOURCE_STATE_PREDICATION.0 | D3D12_RESOURCE_STATE_COPY_SOURCE.0,
                ),
            )]);
        }
        let place = u64::try_from(slot).unwrap_or(0) * VERDICT_BYTES;
        unsafe {
            list.CopyBufferRegion(
                &self.readback,
                place,
                &self.tally,
                VERDICT_AT,
                VERDICT_BYTES,
            );
        }
    }

    /// Records into `list` `logo` drawn into `target` through an sRGB view
    /// in `format`, swap-chain buffer `slot`, over `rect`, its strength
    /// `fade`, where the verdict of the look recorded just before says the
    /// frame is the start screen.
    #[expect(
        clippy::cast_precision_loss,
        reason = "window sizes are far below 2^24"
    )]
    pub(super) fn draw(
        &self,
        list: &ID3D12GraphicsCommandList,
        logo: &Logo,
        (target, format): (&ID3D12Resource, DXGI_FORMAT),
        slot: usize,
        rect: Rect,
        fade: f32,
    ) {
        let view = texture_view(DXGI_FORMAT_R8_UNORM, RED_EVERYWHERE);
        let (cpu, gpu) = self.view(slot * VIEWS + 1);
        unsafe {
            self.device
                .CreateShaderResourceView(&logo.texture, Some(&raw const view), cpu);
        }
        let srgb = D3D12_RENDER_TARGET_VIEW_DESC {
            Format: format,
            ViewDimension: D3D12_RTV_DIMENSION_TEXTURE2D,
            Anonymous: D3D12_RENDER_TARGET_VIEW_DESC_0 {
                Texture2D: D3D12_TEX2D_RTV {
                    MipSlice: 0,
                    PlaneSlice: 0,
                },
            },
        };
        let written = self.target(slot);
        unsafe {
            self.device
                .CreateRenderTargetView(target, Some(&raw const srgb), written);
        }
        let constants = Constants {
            at: [rect.x, rect.y],
            fade,
            ..Constants::default()
        };
        let viewport = D3D12_VIEWPORT {
            TopLeftX: rect.x as f32,
            TopLeftY: rect.y as f32,
            Width: rect.width as f32,
            Height: rect.height as f32,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        };
        let scissor = RECT {
            left: rect.x.cast_signed(),
            top: rect.y.cast_signed(),
            right: rect.right().cast_signed(),
            bottom: rect.bottom().cast_signed(),
        };
        let pipelines = &self.pipelines;
        unsafe { list.SetGraphicsRootSignature(&pipelines.root) };
        let drawn = if format == DXGI_FORMAT_B8G8R8A8_UNORM_SRGB {
            &pipelines.draw_reversed
        } else {
            &pipelines.draw
        };
        unsafe { list.SetPipelineState(drawn) };
        unsafe { list.SetDescriptorHeaps(&[Some(self.views.clone())]) };
        unsafe {
            list.SetGraphicsRoot32BitConstants(
                0,
                CONSTANTS,
                std::ptr::from_ref(&constants).cast(),
                0,
            );
        }
        unsafe { list.SetGraphicsRootDescriptorTable(1, gpu) };
        unsafe { list.RSSetViewports(&[viewport]) };
        unsafe { list.RSSetScissorRects(&[scissor]) };
        unsafe { list.OMSetRenderTargets(1, Some(&raw const written), false, None) };
        unsafe { list.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST) };
        unsafe { list.SetPredication(&self.tally, VERDICT_AT, D3D12_PREDICATION_OP_EQUAL_ZERO) };
        unsafe { list.DrawInstanced(3, 1, 0, 0) };
        unsafe { list.SetPredication(None, 0, D3D12_PREDICATION_OP_EQUAL_ZERO) };
    }

    /// The verdict copied back for buffer `slot`, once the frame that
    /// wrote it is done.
    pub(super) fn verdict(&self, slot: usize) -> Option<Verdict> {
        let start = slot * usize::try_from(VERDICT_BYTES).ok()?;
        let range = D3D12_RANGE {
            Begin: start,
            End: start + usize::try_from(VERDICT_BYTES).ok()?,
        };
        let mut mapped = std::ptr::null_mut();
        unsafe {
            self.readback
                .Map(0, Some(&raw const range), Some(&raw mut mapped))
        }
        .ok()?;
        let at = mapped.cast::<u8>().wrapping_add(start).cast::<[u8; 16]>();
        let bytes = unsafe { at.read_unaligned() };
        let nothing = D3D12_RANGE { Begin: 0, End: 0 };
        unsafe { self.readback.Unmap(0, Some(&raw const nothing)) };
        Some(Verdict::read(bytes))
    }

    /// Card memory its buffers take, in bytes.
    pub(super) fn bytes(&self) -> u64 {
        bytes_of(&self.device, &self.tally) + bytes_of(&self.device, &self.readback)
    }
}

impl Logo {
    /// `coverage` on `device`: its texture, and its pixels laid out in an
    /// upload for the copy into it.
    ///
    /// # Errors
    ///
    /// Returns the device's error.
    pub(super) fn new(device: &ID3D12Device, coverage: &Coverage) -> windows::core::Result<Self> {
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: u64::from(coverage.width),
            Height: coverage.height,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: DXGI_FORMAT_R8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
            Flags: D3D12_RESOURCE_FLAG_NONE,
            ..Default::default()
        };
        let texture = committed(
            device,
            heap(D3D12_HEAP_TYPE_DEFAULT),
            &desc,
            D3D12_RESOURCE_STATE_COPY_DEST,
        )?;
        let mut footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
        let mut total = 0_u64;
        unsafe {
            device.GetCopyableFootprints(
                &raw const desc,
                0,
                1,
                0,
                Some(&raw mut footprint),
                None,
                None,
                Some(&raw mut total),
            );
        }
        let upload = committed(
            device,
            heap(D3D12_HEAP_TYPE_UPLOAD),
            &buffer_desc(total, D3D12_RESOURCE_FLAG_NONE),
            D3D12_RESOURCE_STATE_GENERIC_READ,
        )?;
        fill(&upload, &footprint, coverage)?;
        Ok(Self {
            texture,
            upload: Some(upload),
            footprint,
            size: (coverage.width, coverage.height),
        })
    }

    /// Its width in pixels.
    pub(super) const fn width(&self) -> u32 {
        self.size.0
    }

    /// Records into `list` the copy of its pixels into its texture the
    /// first time it is called, the texture then made readable by pixel
    /// programs; the upload the copy reads, to be freed once it is done.
    pub(super) fn upload(&mut self, list: &ID3D12GraphicsCommandList) -> Option<ID3D12Resource> {
        let upload = self.upload.take()?;
        let destination = D3D12_TEXTURE_COPY_LOCATION {
            pResource: ManuallyDrop::new(Some(self.texture.clone())),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                SubresourceIndex: 0,
            },
        };
        let source = D3D12_TEXTURE_COPY_LOCATION {
            pResource: ManuallyDrop::new(Some(upload.clone())),
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                PlacedFootprint: self.footprint,
            },
        };
        unsafe { list.CopyTextureRegion(&raw const destination, 0, 0, 0, &raw const source, None) };
        drop(ManuallyDrop::into_inner(destination.pResource));
        drop(ManuallyDrop::into_inner(source.pResource));
        unsafe {
            list.ResourceBarrier(&[transition(
                &self.texture,
                D3D12_RESOURCE_STATE_COPY_DEST,
                D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,
            )]);
        }
        Some(upload)
    }

    /// Card memory it takes, its upload's included while it has one, in
    /// bytes.
    pub(super) fn bytes(&self, device: &ID3D12Device) -> u64 {
        bytes_of(device, &self.texture)
            + self
                .upload
                .as_ref()
                .map_or(0, |upload| bytes_of(device, upload))
    }
}

/// Writes the rows of `coverage` into `upload` as `footprint` lays them
/// out.
fn fill(
    upload: &ID3D12Resource,
    footprint: &D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
    coverage: &Coverage,
) -> windows::core::Result<()> {
    let across = usize::try_from(coverage.width).unwrap_or(0);
    let pitch = footprint.Footprint.RowPitch as usize;
    let first = usize::try_from(footprint.Offset).unwrap_or(0);
    let nothing = D3D12_RANGE { Begin: 0, End: 0 };
    let mut mapped = std::ptr::null_mut();
    unsafe { upload.Map(0, Some(&raw const nothing), Some(&raw mut mapped)) }?;
    for (row, pixels) in coverage.pixels.chunks_exact(across.max(1)).enumerate() {
        let start = mapped.cast::<u8>().wrapping_add(first + row * pitch);
        unsafe { std::ptr::copy_nonoverlapping(pixels.as_ptr(), start, pixels.len()) };
    }
    unsafe { upload.Unmap(0, None) };
    Ok(())
}
