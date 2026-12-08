//! The plane composer (spec 04 3.11.4): one program source, compiled with
//! the system compiler, that draws the title's interface plane over its
//! scene plane, the interface's colour premultiplied by its alpha as the
//! console's display blends it, or one plane alone scaled into its place.
//! An interface plane of another shape than the scene's is drawn at its
//! own shape in a place of its own, centred over the scene and never
//! stretched, the scene alone around it; planes the title gives source
//! rectangles or destinations are each drawn from their part into their
//! place. Each present slot has two views of its own, written at each use.

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_CPU_DESCRIPTOR_HANDLE, D3D12_CULL_MODE_NONE, D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
    D3D12_DESCRIPTOR_HEAP_DESC, D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
    D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, D3D12_FILL_MODE_SOLID,
    D3D12_GRAPHICS_PIPELINE_STATE_DESC, D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
    D3D12_SHADER_BYTECODE, D3D12_SHADER_RESOURCE_VIEW_DESC, D3D12_SHADER_RESOURCE_VIEW_DESC_0,
    D3D12_SRV_DIMENSION_TEXTURE2D, D3D12_TEX2D_SRV, D3D12_VIEWPORT, ID3D12DescriptorHeap,
    ID3D12Device, ID3D12GraphicsCommandList, ID3D12PipelineState, ID3D12Resource,
    ID3D12RootSignature,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_SAMPLE_DESC};

use super::fit::Place;
use super::places::Drawn;

/// The composer's program: a triangle over the target from the vertex id
/// alone, one pixel entry for two planes over one place, one for the
/// interface plane at a place of its own within the scene's, one for each
/// plane from its own part into its own place and one for a plane alone,
/// with its root signature: two plane views in a pixel table, the planes'
/// places and parts in sixteen constants and a clamped linear sampler. A
/// place is its left and top in the target and one over its width and
/// height; a part its left and top, width and height as shares of the
/// plane's texture.
const SOURCE: &str = r#"
#define LAYOUT "DescriptorTable(SRV(t0, numDescriptors = 2), visibility = SHADER_VISIBILITY_PIXEL), RootConstants(num32BitConstants = 16, b0, visibility = SHADER_VISIBILITY_PIXEL), StaticSampler(s0, filter = FILTER_MIN_MAG_MIP_LINEAR, addressU = TEXTURE_ADDRESS_CLAMP, addressV = TEXTURE_ADDRESS_CLAMP, visibility = SHADER_VISIBILITY_PIXEL)"
Texture2D<float4> scene : register(t0);
Texture2D<float4> overlay : register(t1);
SamplerState linear_clamp : register(s0);
cbuffer Places : register(b0) { float4 over_at; float4 over_from; float4 scene_at; float4 scene_from; };
struct Corner { float4 position : SV_Position; float2 uv : TEXCOORD0; };
float4 laid(float4 over, float4 below) {
    return float4(saturate(over.rgb + below.rgb * (1 - saturate(over.a))), 1);
}
[RootSignature(LAYOUT)]
Corner corner(uint id : SV_VertexID) {
    Corner made;
    made.uv = float2((id << 1) & 2, id & 2);
    made.position = float4(made.uv * float2(2, -2) + float2(-1, 1), 0, 1);
    return made;
}
[RootSignature(LAYOUT)]
float4 both(Corner at) : SV_Target {
    float4 below = scene.SampleLevel(linear_clamp, at.uv, 0);
    float4 over = overlay.SampleLevel(linear_clamp, at.uv, 0);
    return laid(over, below);
}
[RootSignature(LAYOUT)]
float4 boxed(Corner at) : SV_Target {
    float4 below = scene.SampleLevel(linear_clamp, at.uv, 0);
    float2 within = (at.position.xy - over_at.xy) * over_at.zw;
    float4 over = overlay.SampleLevel(linear_clamp, within, 0);
    return laid(all(within == saturate(within)) ? over : (float4)0, below);
}
float4 part(Texture2D<float4> plane, float4 place, float4 from, float2 position, float4 outside) {
    float2 within = (position - place.xy) * place.zw;
    float4 found = plane.SampleLevel(linear_clamp, from.xy + within * from.zw, 0);
    return all(within == saturate(within)) ? found : outside;
}
[RootSignature(LAYOUT)]
float4 placed(Corner at) : SV_Target {
    float4 below = part(scene, scene_at, scene_from, at.position.xy, float4(0, 0, 0, 1));
    float4 over = part(overlay, over_at, over_from, at.position.xy, (float4)0);
    return laid(over, below);
}
[RootSignature(LAYOUT)]
float4 alone(Corner at) : SV_Target {
    return float4(scene.SampleLevel(linear_clamp, at.uv, 0).rgb, 1);
}
"#;

/// The root parameter of the planes' places and parts.
const PLACES: u32 = 1;

/// How the interface plane lies over the scene.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Over {
    /// Over the whole scene, at the picture's place.
    Whole,
    /// At a place of its own within the picture's, the scene alone around
    /// it.
    Own(Place),
    /// The scene and then the interface, each from its own part of its
    /// texture into its own place.
    Placed([Drawn; 2]),
}

/// The composer for one back-buffer format.
#[derive(Debug)]
pub struct Composer {
    /// The device.
    device: ID3D12Device,
    /// The root signature.
    root: ID3D12RootSignature,
    /// The pipeline drawing both planes over one place.
    both: ID3D12PipelineState,
    /// The pipeline drawing the interface plane at a place of its own.
    boxed: ID3D12PipelineState,
    /// The pipeline drawing each plane from its part into its place.
    placed: ID3D12PipelineState,
    /// The pipeline drawing one plane alone.
    alone: ID3D12PipelineState,
    /// Each slot's two views, made on first use.
    slots: Vec<Option<ID3D12DescriptorHeap>>,
    /// The distance between two views.
    step: usize,
    /// The format it draws into.
    format: u32,
}

/// A plane drawn: its texture and the format it is read in.
#[derive(Debug, Clone, Copy)]
pub struct Read<'a> {
    /// The texture.
    pub texture: &'a ID3D12Resource,
    /// Its view format.
    pub format: u32,
}

/// The pipeline of `pixel` with `vertex` and `root`, drawing into
/// `format`.
///
/// # Errors
///
/// The device's message.
fn pipeline(
    device: &ID3D12Device,
    root: &ID3D12RootSignature,
    (vertex, pixel): (&[u8], &[u8]),
    format: u32,
) -> Result<ID3D12PipelineState, String> {
    let mut description = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
        pRootSignature: unsafe { std::mem::transmute_copy(root) },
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
    description.RTVFormats[0] = DXGI_FORMAT(i32::try_from(format).unwrap_or(0));
    unsafe { device.CreateGraphicsPipelineState(&raw const description) }
        .map_err(|error| error.to_string())
}

impl Composer {
    /// The composer drawing into `format` on `device`, with the views of
    /// slot 0, the waited present's, so its draws always record.
    ///
    /// # Errors
    ///
    /// The compiler's or the device's message.
    pub fn new(device: &ID3D12Device, format: u32) -> Result<Self, String> {
        let compiled = |entry: &str, target: &str| {
            ravana_d3d::compile_hlsl(SOURCE, entry, target).map_err(|error| error.to_string())
        };
        let vertex = compiled("corner", "vs_5_1")?;
        let both = compiled("both", "ps_5_1")?;
        let boxed = compiled("boxed", "ps_5_1")?;
        let placed = compiled("placed", "ps_5_1")?;
        let alone = compiled("alone", "ps_5_1")?;
        let root: ID3D12RootSignature =
            unsafe { device.CreateRootSignature(0, &vertex) }.map_err(|error| error.to_string())?;
        let both = pipeline(device, &root, (&vertex, &both), format)?;
        let boxed = pipeline(device, &root, (&vertex, &boxed), format)?;
        let placed = pipeline(device, &root, (&vertex, &placed), format)?;
        let alone = pipeline(device, &root, (&vertex, &alone), format)?;
        let step = usize::try_from(unsafe {
            device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV)
        })
        .unwrap_or(0);
        let mut made = Self {
            device: device.clone(),
            root,
            both,
            boxed,
            placed,
            alone,
            slots: Vec::new(),
            step,
            format,
        };
        made.heap(0)?;
        Ok(made)
    }

    /// The format it draws into.
    pub const fn format(&self) -> u32 {
        self.format
    }

    /// The views of slot `slot`, made on first use.
    ///
    /// # Errors
    ///
    /// The device's message.
    fn heap(&mut self, slot: usize) -> Result<ID3D12DescriptorHeap, String> {
        if self.slots.len() <= slot {
            self.slots.resize(slot + 1, None);
        }
        if let Some(Some(heap)) = self.slots.get(slot) {
            return Ok(heap.clone());
        }
        let description = D3D12_DESCRIPTOR_HEAP_DESC {
            Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
            NumDescriptors: 2,
            Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
            NodeMask: 0,
        };
        let heap: ID3D12DescriptorHeap =
            unsafe { self.device.CreateDescriptorHeap(&raw const description) }
                .map_err(|error| error.to_string())?;
        if let Some(place) = self.slots.get_mut(slot) {
            *place = Some(heap.clone());
        }
        Ok(heap)
    }

    /// Records into `list`, for present slot `slot`, the planes drawn into
    /// the render target `target` at `place`: `scene` alone, or
    /// `interface` over it as it lies: over all of the scene, at a place
    /// of its own within `place` with the scene alone around it, or each
    /// plane from its own part into its own place. The planes must be
    /// readable by pixel shaders and the target a render target.
    ///
    /// # Errors
    ///
    /// The device's message.
    pub fn record(
        &mut self,
        list: &ID3D12GraphicsCommandList,
        slot: usize,
        (scene, interface): (Read<'_>, Option<(Read<'_>, Over)>),
        target: D3D12_CPU_DESCRIPTOR_HANDLE,
        place: Place,
    ) -> Result<(), String> {
        let heap = self.heap(slot)?;
        let start = unsafe { heap.GetCPUDescriptorHandleForHeapStart() };
        let over = interface.map(|(read, _)| read);
        for (index, read) in [Some(scene), over].into_iter().enumerate() {
            let Some(read) = read else {
                continue;
            };
            let view = D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: DXGI_FORMAT(i32::try_from(read.format).unwrap_or(0)),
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
            let at = D3D12_CPU_DESCRIPTOR_HANDLE {
                ptr: start.ptr + self.step * index,
            };
            unsafe {
                self.device
                    .CreateShaderResourceView(read.texture, Some(&raw const view), at);
            }
        }
        let corner = |value: u32| -> f32 { f32::from(u16::try_from(value).unwrap_or(u16::MAX)) };
        let viewport = D3D12_VIEWPORT {
            TopLeftX: corner(place.left),
            TopLeftY: corner(place.top),
            Width: corner(place.width),
            Height: corner(place.height),
            MinDepth: 0.0,
            MaxDepth: 1.0,
        };
        let edge = |value: u32| i32::try_from(value).unwrap_or(i32::MAX);
        let scissor = RECT {
            left: edge(place.left),
            top: edge(place.top),
            right: edge(place.left.saturating_add(place.width)),
            bottom: edge(place.top.saturating_add(place.height)),
        };
        let (pipeline, constants) = match interface {
            None => (&self.alone, None),
            Some((_, Over::Whole)) => (&self.both, None),
            Some((_, Over::Own(own))) => (&self.boxed, Some(laid_out(at(own), None))),
            Some((_, Over::Placed([below, over]))) => (
                &self.placed,
                Some(laid_out(at(over.to), Some((over, below)))),
            ),
        };
        let table = unsafe { heap.GetGPUDescriptorHandleForHeapStart() };
        unsafe { list.SetDescriptorHeaps(&[Some(heap.clone())]) };
        unsafe { list.SetGraphicsRootSignature(&self.root) };
        unsafe { list.SetPipelineState(pipeline) };
        unsafe { list.SetGraphicsRootDescriptorTable(0, table) };
        if let Some(constants) = constants {
            unsafe {
                list.SetGraphicsRoot32BitConstants(PLACES, 16, constants.as_ptr().cast(), 0);
            }
        }
        unsafe { list.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST) };
        unsafe { list.RSSetViewports(&[viewport]) };
        unsafe { list.RSSetScissorRects(&[scissor]) };
        unsafe { list.OMSetRenderTargets(1, Some(&raw const target), false, None) };
        unsafe { list.DrawInstanced(3, 1, 0, 0) };
        Ok(())
    }
}

/// The program's place for `own`: its left and top in the target, and one
/// over its width and over its height.
fn at(own: Place) -> [f32; 4] {
    let side = |value: u32| f32::from(u16::try_from(value).unwrap_or(u16::MAX));
    [
        side(own.left),
        side(own.top),
        1.0 / side(own.width.max(1)),
        1.0 / side(own.height.max(1)),
    ]
}

/// The program's sixteen constants: the interface's place `over_at`, then,
/// for planes each drawn from its part, the interface's part and the
/// scene's place and part from `parts`, the interface's drawing first.
fn laid_out(over_at: [f32; 4], parts: Option<(Drawn, Drawn)>) -> [f32; 16] {
    let mut constants = [0.0; 16];
    constants[..4].copy_from_slice(&over_at);
    if let Some((over, below)) = parts {
        constants[4..8].copy_from_slice(&over.from);
        constants[8..12].copy_from_slice(&at(below.to));
        constants[12..].copy_from_slice(&below.from);
    }
    constants
}
