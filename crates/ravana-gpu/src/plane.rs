//! The pass that draws the twin of a depth plane into the plane. The PC
//! gives a depth texture no unordered access, so the game's shaders write a
//! colour twin of each plane of a depth texture with stencil
//! ([`crate::texture::Twins`]); before the texture is drawn against again,
//! its depth plane takes the twin's values through this pass: one triangle
//! over each level of each slice, its pixel shader writing the twin's texel
//! as the depth, with the depth test "always" and the stencil left alone.
//!
//! A 16-bit twin holds whole steps of the console's 16-bit depth, and the
//! depth written is the step times the float nearest 1/65535. The game's
//! tiled lighting gives the rectangles it draws with the depth test "equal"
//! that same depth, one class of materials a draw, so the pass and the draws
//! hand the card the same float, which it turns into the same 24 bits.

use std::mem::ManuallyDrop;
use std::ops::Range;
use std::sync::{Arc, Mutex, PoisonError};

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMPARISON_FUNC_ALWAYS, D3D12_CULL_MODE_NONE, D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
    D3D12_DEPTH_STENCIL_DESC, D3D12_DEPTH_STENCIL_VIEW_DESC, D3D12_DEPTH_STENCIL_VIEW_DESC_0,
    D3D12_DEPTH_WRITE_MASK_ALL, D3D12_DSV_DIMENSION_TEXTURE2DARRAY, D3D12_FILL_MODE_SOLID,
    D3D12_GRAPHICS_PIPELINE_STATE_DESC, D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
    D3D12_RASTERIZER_DESC, D3D12_SHADER_BYTECODE, D3D12_SHADER_RESOURCE_VIEW_DESC,
    D3D12_SHADER_RESOURCE_VIEW_DESC_0, D3D12_SRV_DIMENSION_TEXTURE2DARRAY, D3D12_TEX2D_ARRAY_DSV,
    D3D12_TEX2D_ARRAY_SRV, D3D12_VIEWPORT, ID3D12GraphicsCommandList7, ID3D12PipelineState,
    ID3D12RootSignature,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_SAMPLE_DESC};

use crate::texture::{HostTexture, Twins};

/// The vertex program: one triangle that covers the target.
const CORNERS: &str = r"
float4 main(uint corner : SV_VertexID) : SV_Position {
    return float4(float(corner & 1) * 4.0 - 1.0, float(corner >> 1) * 4.0 - 1.0, 0.0, 1.0);
}
";

/// The pixel program for a twin of 16-bit steps.
const STEPS: &str = r#"
#define RS "DescriptorTable(SRV(t0), visibility = SHADER_VISIBILITY_PIXEL)"
Texture2DArray<uint> twin : register(t0);
[RootSignature(RS)]
float main(float4 at : SV_Position) : SV_Depth {
    return float(twin.Load(int4(int2(at.xy), 0, 0))) * asfloat(0x37800080);
}
"#;

/// The pixel program for a twin of floats.
const FLOATS: &str = r#"
#define RS "DescriptorTable(SRV(t0), visibility = SHADER_VISIBILITY_PIXEL)"
Texture2DArray<float> twin : register(t0);
[RootSignature(RS)]
float main(float4 at : SV_Position) : SV_Depth {
    return twin.Load(int4(int2(at.xy), 0, 0));
}
"#;

/// A pass's root signature and pipeline.
type Pass = (ID3D12RootSignature, ID3D12PipelineState);

/// A pass made or refused, by whether its twin holds steps and by the PC
/// depth format.
type Made = ((bool, i32), Option<Pass>);

/// The passes made so far; `None` where the card refused one, which is
/// logged once.
static PASSES: Mutex<Vec<Made>> = Mutex::new(Vec::new());

/// The pass for a twin of steps or floats and depth format `format`, made
/// the first time.
fn pass(steps: bool, format: i32) -> Option<Pass> {
    let mut passes = PASSES.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((_, made)) = passes.iter().find(|(key, _)| *key == (steps, format)) {
        return made.clone();
    }
    let made = make(steps, format)
        .inspect_err(|error| tracing::warn!(target: "d3d12", %error, steps, format, "no pass to draw a depth plane from its twin"))
        .ok();
    passes.push(((steps, format), made.clone()));
    made
}

/// Compiles and makes the pass for a twin of steps or floats and depth
/// format `format`.
fn make(steps: bool, format: i32) -> Result<Pass, String> {
    let device = crate::host::host()
        .ok_or_else(|| String::from("no device"))?
        .device()
        .clone();
    let corners =
        ravana_d3d::compile_hlsl(CORNERS, "main", "vs_5_1").map_err(|error| error.to_string())?;
    let pixels = ravana_d3d::compile_hlsl(if steps { STEPS } else { FLOATS }, "main", "ps_5_1")
        .map_err(|error| error.to_string())?;
    let root: ID3D12RootSignature =
        unsafe { device.CreateRootSignature(0, &pixels) }.map_err(|error| error.to_string())?;
    let code = |program: &[u8]| D3D12_SHADER_BYTECODE {
        pShaderBytecode: program.as_ptr().cast(),
        BytecodeLength: program.len(),
    };
    let desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
        pRootSignature: ManuallyDrop::new(Some(root.clone())),
        VS: code(&corners),
        PS: code(&pixels),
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
        DSVFormat: DXGI_FORMAT(format),
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        ..Default::default()
    };
    let made = unsafe { device.CreateGraphicsPipelineState(&raw const desc) };
    drop(ManuallyDrop::into_inner(desc.pRootSignature));
    let pipeline: ID3D12PipelineState = made.map_err(|error| error.to_string())?;
    tracing::info!(target: "d3d12", steps, format, "a pass draws depth planes from their twins");
    Ok((root, pipeline))
}

/// The depth-stencil format of PC depth format `format`'s family.
const fn depth_format(format: i32) -> i32 {
    match format {
        44 => 45,
        19 => 20,
        typed => typed,
    }
}

/// The shader-visible views of each level of each slice of the depth twin
/// of `twins`, slice by slice, made the first time; their first slot, or
/// `None` when the heap has no room.
fn twin_views(twins: &Twins) -> Option<u32> {
    let range = twins
        .views
        .get_or_init(|| {
            let views = crate::title::title().views()?;
            let desc = unsafe { twins.depth.resource().GetDesc() };
            let levels = u32::from(desc.MipLevels.max(1));
            let slices = u32::from(desc.DepthOrArraySize.max(1));
            let range: Range<u32> = crate::views::reserve(levels * slices)?;
            let format = if twins.steps() { 57 } else { 41 };
            for slice in 0..slices {
                for level in 0..levels {
                    let view = D3D12_SHADER_RESOURCE_VIEW_DESC {
                        Format: DXGI_FORMAT(format),
                        ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2DARRAY,
                        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                            Texture2DArray: D3D12_TEX2D_ARRAY_SRV {
                                MostDetailedMip: level,
                                MipLevels: 1,
                                FirstArraySlice: slice,
                                ArraySize: 1,
                                PlaneSlice: 0,
                                ResourceMinLODClamp: 0.0,
                            },
                        },
                    };
                    views.shader_resource(
                        range.start + slice * levels + level,
                        Some(twins.depth.resource()),
                        &view,
                    );
                }
            }
            Some(range)
        })
        .as_ref()?;
    Some(range.start)
}

/// A level's size in pixels as viewport and scissor take it.
#[expect(
    clippy::cast_precision_loss,
    reason = "texture sizes are far below the 24 bits an f32 holds exactly"
)]
fn extent(width: u64, height: u32, level: u32) -> (f32, f32, RECT) {
    let width = (width >> level).max(1);
    let height = (height >> level).max(1);
    let rect = RECT {
        left: 0,
        top: 0,
        right: i32::try_from(width).unwrap_or(i32::MAX),
        bottom: i32::try_from(height).unwrap_or(i32::MAX),
    };
    (width as f32, height as f32, rect)
}

/// Records into `list`, a graphics list whose view heap is set, the pass
/// drawing the depth-plane twin of `texture` into its depth plane, every
/// level of every slice. `texture` is in the depth-write layout and the
/// twin's writes are done. Whether it was recorded, after which the list's
/// graphics state is the pass's.
pub(crate) fn record(
    list: &ID3D12GraphicsCommandList7,
    texture: &Arc<HostTexture>,
    twins: &Twins,
) -> bool {
    let desc = unsafe { texture.resource().GetDesc() };
    let format = depth_format(desc.Format.0);
    let Some((root, pipeline)) = pass(twins.steps(), format) else {
        return false;
    };
    let (Some(views), Some(first)) = (crate::title::title().views(), twin_views(twins)) else {
        return false;
    };
    let levels = u32::from(desc.MipLevels.max(1));
    unsafe { list.SetGraphicsRootSignature(&root) };
    unsafe { list.SetPipelineState(&pipeline) };
    unsafe { list.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST) };
    for slice in 0..u32::from(desc.DepthOrArraySize.max(1)) {
        for level in 0..levels {
            let view = D3D12_DEPTH_STENCIL_VIEW_DESC {
                Format: DXGI_FORMAT(format),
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
            let (Some(target), Some(table)) = (
                crate::target::depth_view(texture, &view),
                views.gpu_handle(first + slice * levels + level),
            ) else {
                continue;
            };
            let (width, height, scissor) = extent(desc.Width, desc.Height, level);
            let viewport = D3D12_VIEWPORT {
                TopLeftX: 0.0,
                TopLeftY: 0.0,
                Width: width,
                Height: height,
                MinDepth: 0.0,
                MaxDepth: 1.0,
            };
            unsafe { list.SetGraphicsRootDescriptorTable(0, table) };
            unsafe { list.OMSetRenderTargets(0, None, false, Some(&raw const target)) };
            unsafe { list.RSSetViewports(&[viewport]) };
            unsafe { list.RSSetScissorRects(&[scissor]) };
            unsafe { list.DrawInstanced(3, 1, 0, 0) };
        }
    }
    PLANES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    true
}

/// Depth planes drawn from their twins so far.
static PLANES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Depth planes drawn from their twins so far.
pub(crate) fn planes() -> u64 {
    PLANES.load(std::sync::atomic::Ordering::Relaxed)
}
