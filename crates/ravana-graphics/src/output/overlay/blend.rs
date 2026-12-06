//! Covered panels laid over the picture by the card: a covered panel's
//! texels hold their colour premultiplied by their cover, and one small
//! program draws them over the back buffer through the blender, or into
//! frame generation's layer as they are, cover and all, made linear for a
//! half-float output. The program and its two pipelines are made on the
//! overlay's thread for the output's format and handed to the presenter
//! with the drawings, which only records with them.

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_BLEND_INV_SRC_ALPHA, D3D12_BLEND_ONE, D3D12_BLEND_OP_ADD, D3D12_CPU_DESCRIPTOR_HANDLE,
    D3D12_CULL_MODE_NONE, D3D12_FILL_MODE_SOLID, D3D12_GRAPHICS_PIPELINE_STATE_DESC,
    D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE, D3D12_SHADER_BYTECODE, D3D12_VIEWPORT, ID3D12Device,
    ID3D12GraphicsCommandList, ID3D12PipelineState, ID3D12RootSignature,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_SAMPLE_DESC};

use super::sheets::{Output, Sheet};

/// `DXGI_FORMAT_R16G16B16A16_FLOAT`, whose values are linear.
const LINEAR_FORMAT: u32 = 10;

/// The program: a triangle over the target from the vertex id alone, and
/// a pixel entry that reads the panel's texel under the pixel, made linear
/// when the target is, with its root signature: the panel's place and
/// whether to make linear as constants, and the panel's view in a table.
const SOURCE: &str = r#"
#define LAYOUT "RootConstants(num32BitConstants = 3, b0, visibility = SHADER_VISIBILITY_PIXEL), DescriptorTable(SRV(t0), visibility = SHADER_VISIBILITY_PIXEL)"
cbuffer Place : register(b0) { int2 origin; uint linear_light; };
Texture2D<float4> panel : register(t0);
[RootSignature(LAYOUT)]
float4 corner(uint id : SV_VertexID) : SV_Position {
    float2 uv = float2((id << 1) & 2, id & 2);
    return float4(uv * float2(2, -2) + float2(-1, 1), 0, 1);
}
float3 made_linear(float3 shown) {
    float3 low = shown / 12.92;
    float3 high = pow((shown + 0.055) / 1.055, 2.4);
    return lerp(high, low, step(shown, 0.04045));
}
[RootSignature(LAYOUT)]
float4 lay(float4 at : SV_Position) : SV_Target {
    float4 texel = panel.Load(int3(int2(at.xy) - origin, 0));
    if (linear_light != 0 && texel.a > 0) {
        texel.rgb = made_linear(texel.rgb / texel.a) * texel.a;
    }
    return texel;
}
"#;

/// The program and its pipelines for one output format.
#[derive(Debug)]
pub(crate) struct Blender {
    /// The root signature.
    root: ID3D12RootSignature,
    /// The pipeline laying a panel over what the target holds.
    over: ID3D12PipelineState,
    /// The pipeline putting a panel in place, cover and all.
    copy: ID3D12PipelineState,
    /// The format it draws into.
    format: u32,
}

/// The pipeline of `vertex` and `pixel` with `root`, drawing into `format`,
/// blending premultiplied colour over the target when `over`.
///
/// # Errors
///
/// The device's message.
fn pipeline(
    device: &ID3D12Device,
    root: &ID3D12RootSignature,
    (vertex, pixel): (&[u8], &[u8]),
    format: u32,
    over: bool,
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
    let target = &mut description.BlendState.RenderTarget[0];
    target.RenderTargetWriteMask = 0xF;
    if over {
        target.BlendEnable = true.into();
        target.SrcBlend = D3D12_BLEND_ONE;
        target.DestBlend = D3D12_BLEND_INV_SRC_ALPHA;
        target.BlendOp = D3D12_BLEND_OP_ADD;
        target.SrcBlendAlpha = D3D12_BLEND_ONE;
        target.DestBlendAlpha = D3D12_BLEND_INV_SRC_ALPHA;
        target.BlendOpAlpha = D3D12_BLEND_OP_ADD;
    }
    description.RTVFormats[0] = DXGI_FORMAT(i32::try_from(format).unwrap_or(0));
    unsafe { device.CreateGraphicsPipelineState(&raw const description) }
        .map_err(|error| error.to_string())
}

impl Blender {
    /// The program and its pipelines drawing into `format` on `device`.
    ///
    /// # Errors
    ///
    /// The compiler's or the device's message.
    pub(super) fn new(device: &ID3D12Device, format: u32) -> Result<Self, String> {
        let compiled = |entry: &str, target: &str| {
            ravana_d3d::compile_hlsl(SOURCE, entry, target).map_err(|error| error.to_string())
        };
        let vertex = compiled("corner", "vs_5_1")?;
        let pixel = compiled("lay", "ps_5_1")?;
        let root: ID3D12RootSignature =
            unsafe { device.CreateRootSignature(0, &vertex) }.map_err(|error| error.to_string())?;
        let over = pipeline(device, &root, (&vertex, &pixel), format, true)?;
        let copy = pipeline(device, &root, (&vertex, &pixel), format, false)?;
        Ok(Self {
            root,
            over,
            copy,
            format,
        })
    }

    /// The format it draws into.
    pub(super) const fn format(&self) -> u32 {
        self.format
    }

    /// Records into `list` the covered panel of `sheet` laid at its place
    /// in the render target `target` of `output`: over what is there when
    /// `over`, else in its place, cover and all. Nothing for a sheet that
    /// is not covered.
    pub(super) fn lay(
        &self,
        list: &ID3D12GraphicsCommandList,
        sheet: &Sheet,
        target: D3D12_CPU_DESCRIPTOR_HANDLE,
        output: Output,
        over: bool,
    ) {
        let Some(views) = sheet.views.as_ref() else {
            return;
        };
        let whole = |value: u32| f32::from(u16::try_from(value).unwrap_or(u16::MAX));
        let viewport = D3D12_VIEWPORT {
            TopLeftX: 0.0,
            TopLeftY: 0.0,
            Width: whole(output.width),
            Height: whole(output.height),
            MinDepth: 0.0,
            MaxDepth: 1.0,
        };
        let edge = |value: u32| i32::try_from(value).unwrap_or(i32::MAX);
        let scissor = RECT {
            left: edge(sheet.at.0),
            top: edge(sheet.at.1),
            right: edge(sheet.at.0.saturating_add(sheet.size.0)),
            bottom: edge(sheet.at.1.saturating_add(sheet.size.1)),
        };
        let constants = [
            sheet.at.0,
            sheet.at.1,
            u32::from(output.format == LINEAR_FORMAT),
        ];
        let pipeline = if over { &self.over } else { &self.copy };
        let table = unsafe { views.GetGPUDescriptorHandleForHeapStart() };
        unsafe { list.SetDescriptorHeaps(&[Some(views.clone())]) };
        unsafe { list.SetGraphicsRootSignature(&self.root) };
        unsafe { list.SetPipelineState(pipeline) };
        unsafe { list.SetGraphicsRoot32BitConstants(0, 3, constants.as_ptr().cast(), 0) };
        unsafe { list.SetGraphicsRootDescriptorTable(1, table) };
        unsafe { list.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST) };
        unsafe { list.RSSetViewports(&[viewport]) };
        unsafe { list.RSSetScissorRects(&[scissor]) };
        unsafe { list.OMSetRenderTargets(1, Some(&raw const target), false, None) };
        unsafe { list.DrawInstanced(3, 1, 0, 0) };
    }
}
