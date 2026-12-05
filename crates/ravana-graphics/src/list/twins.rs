//! What a list records to keep a depth copy with a stencil plane in step
//! with its twins, spec 07 3.6: the stencil plane and its 8-bit twin are
//! copied into each other through the copy's buffer, a level and slice at
//! a time, as the host copies between a buffer and one plane but not
//! between a colour and a depth-stencil texture; a 32-bit float depth
//! plane and its twin are copied into each other a level and slice at a
//! time; and a 24-bit depth plane's twin is drawn into the plane by a pass
//! of ours, one triangle over each level of each slice whose pixel
//! program writes the twin's texel as the depth, the test "always" and
//! the stencil untouched, as no colour format holds a 24-bit plane's bits
//! and no copy reaches them.
//!
//! A 16-bit twin holds whole steps of 1/65535, and the depth written is
//! the step times the float nearest 1/65535 (`0x37800080`): the title's
//! tiled lighting computes the depth of the rectangles it then draws with
//! the test "equal" from the class number times that constant, so the
//! pass and the draw give the host the same float and the host the same
//! depth bits. A 32-bit float twin is written as it is.

use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMPARISON_FUNC_ALWAYS, D3D12_CPU_DESCRIPTOR_HANDLE, D3D12_CULL_MODE_NONE,
    D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING, D3D12_DEPTH_STENCIL_DESC,
    D3D12_DEPTH_STENCIL_VIEW_DESC, D3D12_DEPTH_STENCIL_VIEW_DESC_0, D3D12_DEPTH_WRITE_MASK_ALL,
    D3D12_DESCRIPTOR_HEAP_DESC, D3D12_DESCRIPTOR_HEAP_FLAG_NONE,
    D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE, D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
    D3D12_DESCRIPTOR_HEAP_TYPE_DSV, D3D12_DSV_DIMENSION_TEXTURE2DARRAY, D3D12_FILL_MODE_SOLID,
    D3D12_GPU_DESCRIPTOR_HANDLE, D3D12_GRAPHICS_PIPELINE_STATE_DESC,
    D3D12_PLACED_SUBRESOURCE_FOOTPRINT, D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
    D3D12_RASTERIZER_DESC, D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_COPY_DEST,
    D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_SHADER_BYTECODE, D3D12_SHADER_RESOURCE_VIEW_DESC,
    D3D12_SHADER_RESOURCE_VIEW_DESC_0, D3D12_SRV_DIMENSION_TEXTURE2DARRAY, D3D12_TEX2D_ARRAY_DSV,
    D3D12_TEX2D_ARRAY_SRV, D3D12_TEXTURE_COPY_LOCATION, D3D12_TEXTURE_COPY_LOCATION_0,
    D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT, D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
    D3D12_VIEWPORT, ID3D12DescriptorHeap, ID3D12Device, ID3D12GraphicsCommandList,
    ID3D12PipelineState, ID3D12Resource, ID3D12RootSignature,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_SAMPLE_DESC};

use crate::resource::copies::transition;

/// The pass's vertex program: one triangle over the whole target.
const CORNERS: &str = r"
float4 whole_target(uint index : SV_VertexID) : SV_Position {
    uint2 bits = uint2(index & 1, index >> 1);
    return float4(float2(bits) * 4.0 - 1.0, 0.0, 1.0);
}
";

/// The pass's pixel program for a 16-bit twin of whole steps.
const STEPS: &str = r#"
#define SIGNATURE "DescriptorTable(SRV(t0, numDescriptors = 1), visibility = SHADER_VISIBILITY_PIXEL)"
Texture2DArray<uint> twin : register(t0);
[RootSignature(SIGNATURE)]
float plane(float4 p : SV_Position) : SV_Depth {
    return float(twin.Load(int4(int2(p.xy), 0, 0))) * asfloat(0x37800080);
}
"#;

/// The pass's pixel program for a 32-bit float twin.
const FLOATS: &str = r#"
#define SIGNATURE "DescriptorTable(SRV(t0, numDescriptors = 1), visibility = SHADER_VISIBILITY_PIXEL)"
Texture2DArray<float> twin : register(t0);
[RootSignature(SIGNATURE)]
float plane(float4 p : SV_Position) : SV_Depth {
    return twin.Load(int4(int2(p.xy), 0, 0));
}
"#;

/// The views of twins and targets of depth planes the pass makes, in
/// heaps of ours used as rings: far more than one submission's passes.
const RING: u32 = 256;

/// The 16-bit twin's typeless format, whose texels the pass reads as
/// unsigned steps.
const STEP_TWIN: u32 = 53;

/// What the twins' copies and passes did since the meter last spoke, by
/// [`Counted`].
static COUNTS: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];

/// Whether the twins' line was given to the meter.
static SPEAKING: AtomicBool = AtomicBool::new(false);

/// What [`count`] counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Counted {
    /// A stencil plane copied into its twin.
    StencilIntoTwin,
    /// A stencil twin copied into its plane.
    StencilIntoPlane,
    /// A 32-bit float depth plane copied into its twin.
    PlaneIntoTwin,
    /// A 32-bit float depth plane's twin copied into the plane.
    PlaneFromTwin,
    /// A depth plane drawn from its twin before a draw or dispatch.
    DrawnBeforeCall,
    /// A depth plane drawn from its twin at a list's close.
    DrawnAtClose,
}

/// Counts one `what`, the twins' line given to the meter the first time.
pub fn count(what: Counted) {
    if !SPEAKING.swap(true, Ordering::Relaxed) {
        crate::output::meter::add_speaker(speak);
    }
    COUNTS[what as usize].fetch_add(1, Ordering::Relaxed);
}

/// Tells what the twins' copies and passes did in the last second, when
/// they did anything.
fn speak(_frames: u64, _long: bool) {
    let [
        stencil_in,
        stencil_back,
        plane_in,
        plane_back,
        drawn_mid_list,
        drawn_at_close,
    ] = COUNTS
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed));
    if stencil_in + stencil_back + plane_in + plane_back + drawn_mid_list + drawn_at_close > 0 {
        tracing::info!(target: "d3d12", stencil_in, stencil_back, plane_in, plane_back, drawn_mid_list, drawn_at_close, "depth twins in the last second");
    }
}

/// The pass's root signature and pipeline for one kind of twin and one
/// depth format.
type Pipeline = (ID3D12RootSignature, ID3D12PipelineState);

/// What the pass draws with: its heaps of views and depth targets and,
/// per kind of twin and depth format, its root signature and pipeline,
/// made when first needed.
struct Pass {
    /// The shader-visible heap of its views of twins.
    views: ID3D12DescriptorHeap,
    /// The heap of its targets of depth planes.
    targets: ID3D12DescriptorHeap,
    /// The views' and targets' handle steps.
    steps: (u32, u32),
    /// The next place in each ring.
    next: (AtomicU32, AtomicU32),
    /// The pipelines made: whether for 16-bit steps, the depth format, and
    /// what was made, none where the host refused it.
    made: Mutex<Vec<(bool, u32, Option<Pipeline>)>>,
}

/// The pass on `device`, made the first time; none where the host refuses
/// its heaps.
fn pass(device: &ID3D12Device) -> Option<&'static Pass> {
    static PASS: OnceLock<Option<Pass>> = OnceLock::new();
    PASS.get_or_init(|| {
        let heap = |kind, flags| {
            let description = D3D12_DESCRIPTOR_HEAP_DESC {
                Type: kind,
                NumDescriptors: RING,
                Flags: flags,
                NodeMask: 0,
            };
            unsafe { device.CreateDescriptorHeap::<ID3D12DescriptorHeap>(&raw const description) }
                .ok()
        };
        let views = heap(
            D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
            D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
        )?;
        let targets = heap(
            D3D12_DESCRIPTOR_HEAP_TYPE_DSV,
            D3D12_DESCRIPTOR_HEAP_FLAG_NONE,
        )?;
        let view_step = unsafe {
            device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV)
        };
        let target_step =
            unsafe { device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_DSV) };
        let steps = (view_step, target_step);
        Some(Pass {
            views,
            targets,
            steps,
            next: (AtomicU32::new(0), AtomicU32::new(0)),
            made: Mutex::new(Vec::new()),
        })
    })
    .as_ref()
}

impl Pass {
    /// The root signature and pipeline drawing a twin of 16-bit `steps` or
    /// floats into a depth plane of `format`, made the first time; none,
    /// said once, where the host refuses them.
    fn pipeline(&self, device: &ID3D12Device, steps: bool, format: u32) -> Option<Pipeline> {
        let mut made = self.made.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, _, kept)) = made
            .iter()
            .find(|(kind, depth, _)| *kind == steps && *depth == format)
        {
            return kept.clone();
        }
        let built = build(device, steps, format);
        if let Err(error) = &built {
            tracing::warn!(target: "d3d12", %error, format, steps, "the pass drawing a depth plane from its twin cannot be made: the plane keeps what depth draws left");
        }
        let kept = built.ok();
        made.push((steps, format, kept.clone()));
        kept
    }
}

/// Builds the pass's root signature and pipeline for a twin of 16-bit
/// `steps` or floats and a depth plane of `format`.
fn build(device: &ID3D12Device, steps: bool, format: u32) -> Result<Pipeline, String> {
    let vertex = ravana_d3d::compile_hlsl(CORNERS, "whole_target", "vs_5_1")
        .map_err(|error| error.to_string())?;
    let pixel = ravana_d3d::compile_hlsl(if steps { STEPS } else { FLOATS }, "plane", "ps_5_1")
        .map_err(|error| error.to_string())?;
    let root: ID3D12RootSignature =
        unsafe { device.CreateRootSignature(0, &pixel) }.map_err(|error| error.message())?;
    let bytecode = |code: &[u8]| D3D12_SHADER_BYTECODE {
        pShaderBytecode: code.as_ptr().cast(),
        BytecodeLength: code.len(),
    };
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
            DepthWriteMask: D3D12_DEPTH_WRITE_MASK_ALL,
            DepthFunc: D3D12_COMPARISON_FUNC_ALWAYS,
            StencilEnable: false.into(),
            ..Default::default()
        },
        PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
        NumRenderTargets: 0,
        DSVFormat: DXGI_FORMAT(format.cast_signed()),
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        ..Default::default()
    };
    let made = unsafe { device.CreateGraphicsPipelineState(&raw const description) };
    drop(ManuallyDrop::into_inner(std::mem::take(
        &mut description.pRootSignature,
    )));
    let pipeline = made.map_err(|error| error.message())?;
    Ok((root, pipeline))
}

/// The typed depth-stencil format a target of a depth copy in `format`
/// takes: the typed head of a typeless depth-stencil family, else the
/// copy's own.
const fn target_format(format: u32) -> u32 {
    match format {
        44 => 45,
        19 => 20,
        typed => typed,
    }
}

/// Records on `list`, of `device`, the pass that draws the twin `plane` of
/// the depth plane of `depth`, the depth copy in the depth-write state and
/// the twin readable by pixel programs, over each level of each slice;
/// false, recording nothing, where the pass cannot be made. The list's
/// heaps, root signature, pipeline, target, viewport and scissor are left
/// as the pass set them.
pub fn draw_plane(
    device: &ID3D12Device,
    list: &ID3D12GraphicsCommandList,
    depth: &ID3D12Resource,
    plane: &ID3D12Resource,
) -> bool {
    let Some(pass) = pass(device) else {
        return false;
    };
    let shape = unsafe { depth.GetDesc() };
    let twin = unsafe { plane.GetDesc() };
    let steps = twin.Format.0.cast_unsigned() == STEP_TWIN;
    let format = target_format(shape.Format.0.cast_unsigned());
    let Some((root, pipeline)) = pass.pipeline(device, steps, format) else {
        return false;
    };
    let views = (
        unsafe { pass.views.GetCPUDescriptorHandleForHeapStart() }.ptr,
        unsafe { pass.views.GetGPUDescriptorHandleForHeapStart() }.ptr,
    );
    let targets = unsafe { pass.targets.GetCPUDescriptorHandleForHeapStart() }.ptr;
    unsafe { list.SetDescriptorHeaps(&[Some(pass.views.clone())]) };
    unsafe { list.SetGraphicsRootSignature(&root) };
    unsafe { list.SetPipelineState(&pipeline) };
    unsafe { list.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST) };
    for slice in 0..u32::from(shape.DepthOrArraySize) {
        for level in 0..u32::from(shape.MipLevels) {
            let view_at = pass.next.0.fetch_add(1, Ordering::Relaxed) % RING;
            let target_at = pass.next.1.fetch_add(1, Ordering::Relaxed) % RING;
            let view = D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: DXGI_FORMAT(if steps { 57 } else { 41 }),
                ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2DARRAY,
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                    Texture2DArray: D3D12_TEX2D_ARRAY_SRV {
                        MostDetailedMip: level,
                        MipLevels: 1,
                        FirstArraySlice: slice,
                        ArraySize: 1,
                        ..Default::default()
                    },
                },
            };
            let target = D3D12_DEPTH_STENCIL_VIEW_DESC {
                Format: DXGI_FORMAT(format.cast_signed()),
                ViewDimension: D3D12_DSV_DIMENSION_TEXTURE2DARRAY,
                Anonymous: D3D12_DEPTH_STENCIL_VIEW_DESC_0 {
                    Texture2DArray: D3D12_TEX2D_ARRAY_DSV {
                        MipSlice: level,
                        FirstArraySlice: slice,
                        ArraySize: 1,
                    },
                },
                ..Default::default()
            };
            let view_place = D3D12_CPU_DESCRIPTOR_HANDLE {
                ptr: views.0 + usize::try_from(view_at * pass.steps.0).unwrap_or(0),
            };
            let table = D3D12_GPU_DESCRIPTOR_HANDLE {
                ptr: views.1 + u64::from(view_at * pass.steps.0),
            };
            let target_place = D3D12_CPU_DESCRIPTOR_HANDLE {
                ptr: targets + usize::try_from(target_at * pass.steps.1).unwrap_or(0),
            };
            let width = u16::try_from((shape.Width >> level).max(1)).unwrap_or(u16::MAX);
            let height = u16::try_from((shape.Height >> level).max(1)).unwrap_or(u16::MAX);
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
            unsafe { device.CreateShaderResourceView(plane, Some(&raw const view), view_place) };
            unsafe { device.CreateDepthStencilView(depth, Some(&raw const target), target_place) };
            unsafe { list.SetGraphicsRootDescriptorTable(0, table) };
            unsafe { list.OMSetRenderTargets(0, None, false, Some(&raw const target_place)) };
            unsafe { list.RSSetViewports(&[viewport]) };
            unsafe { list.RSSetScissorRects(&[scissor]) };
            unsafe { list.DrawInstanced(3, 1, 0, 0) };
        }
    }
    true
}

/// Records on `list`, of `device`, the copy of the stencil plane of the
/// depth copy `depth` into its twin `stencil` when `into_twin`, else of the
/// twin into the plane, through the buffer `through`, which is in the
/// common state and left so: every level and slice of the plane at the
/// host's footprints into the buffer, then out of it. The side copied from
/// is in the copy-source state and the side copied into in copy-dest.
pub fn copy_stencil(
    device: &ID3D12Device,
    list: &ID3D12GraphicsCommandList,
    (depth, stencil, through): (&ID3D12Resource, &ID3D12Resource, &ID3D12Resource),
    into_twin: bool,
) {
    let shape = unsafe { depth.GetDesc() };
    let planes = u32::from(shape.MipLevels) * u32::from(shape.DepthOrArraySize);
    let length = usize::try_from(planes).unwrap_or(0);
    let mut rows = vec![D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default(); length];
    unsafe {
        device.GetCopyableFootprints(
            &raw const shape,
            planes,
            planes,
            0,
            Some(rows.as_mut_ptr()),
            None,
            None,
            None,
        );
    }
    let (from, from_first, to, to_first) = if into_twin {
        (depth, planes, stencil, 0)
    } else {
        (stencil, 0, depth, planes)
    };
    let placed = |row: &D3D12_PLACED_SUBRESOURCE_FOOTPRINT| D3D12_TEXTURE_COPY_LOCATION {
        pResource: ManuallyDrop::new(Some(through.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            PlacedFootprint: *row,
        },
    };
    let common = D3D12_RESOURCE_STATE_COMMON.0.cast_unsigned();
    let dest = D3D12_RESOURCE_STATE_COPY_DEST.0.cast_unsigned();
    let source = D3D12_RESOURCE_STATE_COPY_SOURCE.0.cast_unsigned();
    transition(list, through, common, dest);
    for (index, row) in (0..).zip(&rows) {
        let target = placed(row);
        let origin = level(from, from_first + index);
        unsafe { list.CopyTextureRegion(&raw const target, 0, 0, 0, &raw const origin, None) };
        drop(ManuallyDrop::into_inner(target.pResource));
        drop(ManuallyDrop::into_inner(origin.pResource));
    }
    transition(list, through, dest, source);
    for (index, row) in (0..).zip(&rows) {
        let target = level(to, to_first + index);
        let origin = placed(row);
        unsafe { list.CopyTextureRegion(&raw const target, 0, 0, 0, &raw const origin, None) };
        drop(ManuallyDrop::into_inner(target.pResource));
        drop(ManuallyDrop::into_inner(origin.pResource));
    }
    transition(list, through, source, common);
    count(if into_twin {
        Counted::StencilIntoTwin
    } else {
        Counted::StencilIntoPlane
    });
}

/// Records on `list` the copy of the 32-bit float depth plane of the
/// depth-stencil copy `depth` into its twin `plane` when `into_twin`, else
/// of the twin into the plane, a level and slice at a time, the two in
/// their copy states.
pub fn copy_plane(
    list: &ID3D12GraphicsCommandList,
    (depth, plane): (&ID3D12Resource, &ID3D12Resource),
    into_twin: bool,
) {
    let shape = unsafe { depth.GetDesc() };
    let planes = u32::from(shape.MipLevels) * u32::from(shape.DepthOrArraySize);
    let (from, to) = if into_twin {
        (depth, plane)
    } else {
        (plane, depth)
    };
    for index in 0..planes {
        let target = level(to, index);
        let origin = level(from, index);
        unsafe { list.CopyTextureRegion(&raw const target, 0, 0, 0, &raw const origin, None) };
        drop(ManuallyDrop::into_inner(target.pResource));
        drop(ManuallyDrop::into_inner(origin.pResource));
    }
    count(if into_twin {
        Counted::PlaneIntoTwin
    } else {
        Counted::PlaneFromTwin
    });
}

/// Subresource `index` of `texture` as a copy names it, holding a
/// reference the caller lets go.
fn level(texture: &ID3D12Resource, index: u32) -> D3D12_TEXTURE_COPY_LOCATION {
    D3D12_TEXTURE_COPY_LOCATION {
        pResource: ManuallyDrop::new(Some(texture.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            SubresourceIndex: index,
        },
    }
}
