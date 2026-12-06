//! A plain scale in DLSS's place, spec 15 3.6.4: where DLSS refuses an
//! upscaling on an upscaler made at the shipped sizes, at which the game's
//! own cannot run, a compute pass samples the colour's render-size corner
//! bilinearly over the whole output, with no history and no sharpening,
//! so the picture moves on instead of keeping its last frame.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMPUTE_PIPELINE_STATE_DESC, D3D12_CPU_DESCRIPTOR_HANDLE, D3D12_DESCRIPTOR_HEAP_DESC,
    D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE, D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
    D3D12_GPU_DESCRIPTOR_HANDLE, D3D12_SHADER_BYTECODE, D3D12_SHADER_RESOURCE_VIEW_DESC,
    D3D12_SHADER_RESOURCE_VIEW_DESC_0, D3D12_SRV_DIMENSION_TEXTURE2D, D3D12_TEX2D_SRV,
    D3D12_TEX2D_UAV, D3D12_UAV_DIMENSION_TEXTURE2D, D3D12_UNORDERED_ACCESS_VIEW_DESC,
    D3D12_UNORDERED_ACCESS_VIEW_DESC_0, ID3D12DescriptorHeap, ID3D12PipelineState,
    ID3D12RootSignature,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;

use super::record::{COLOUR, OUTPUT, Request};
use crate::host::Host;
use crate::list::host::HostList;
use crate::resource::copies::{self, Ask};

/// The pass: the colour's corner sampled over the output.
const SOURCE: &str = r#"
#define SIGNATURE "RootConstants(num32BitConstants = 6, b0), DescriptorTable(SRV(t0), UAV(u0)), StaticSampler(s0, filter = FILTER_MIN_MAG_MIP_LINEAR, addressU = TEXTURE_ADDRESS_CLAMP, addressV = TEXTURE_ADDRESS_CLAMP)"
cbuffer Sizes : register(b0) { uint2 drawn; uint2 shown; uint2 whole; };
Texture2D<float4> colour : register(t0);
RWTexture2D<float4> picture : register(u0);
SamplerState smooth : register(s0);
[RootSignature(SIGNATURE)]
[numthreads(8, 8, 1)]
void main(uint3 at : SV_DispatchThreadID) {
    if (any(at.xy >= shown)) { return; }
    float2 corner = float2(drawn) / float2(whole);
    float2 inside = 0.5 / float2(whole);
    float2 place = (float2(at.xy) + 0.5) / float2(shown) * corner;
    picture[at.xy] = colour.SampleLevel(smooth, clamp(place, inside, corner - inside), 0);
}
"#;

/// Slot pairs in the pass's descriptor heap, used in turn.
const PAIRS: u32 = 64;

/// The pass's objects on the host device.
#[derive(Debug)]
struct Kit {
    /// Its root signature.
    root: ID3D12RootSignature,
    /// Its pipeline.
    pipeline: ID3D12PipelineState,
    /// Its descriptors, shader-visible.
    heap: ID3D12DescriptorHeap,
    /// The bytes from one descriptor to the next.
    stride: u32,
}

/// The kit, once made; none when it could not be.
static KIT: OnceLock<Option<Kit>> = OnceLock::new();

/// The next pair of slots to use.
static NEXT: AtomicU32 = AtomicU32::new(0);

/// The kit on `host`'s device, made the first time.
fn kit(host: &Host) -> Option<&'static Kit> {
    KIT.get_or_init(|| make(host)).as_ref()
}

/// Makes the kit: the pass compiled, its root signature, its pipeline and
/// its heap; none when one is refused, said once.
fn make(host: &Host) -> Option<Kit> {
    let code = match ravana_d3d::compile_hlsl(SOURCE, "main", "cs_5_1") {
        Ok(code) => code,
        Err(error) => {
            tracing::warn!(target: "d3d12", %error, "the plain scale did not compile");
            return None;
        }
    };
    let device = host.device();
    let root: ID3D12RootSignature = unsafe { device.CreateRootSignature(0, &code) }.ok()?;
    let description = D3D12_COMPUTE_PIPELINE_STATE_DESC {
        pRootSignature: std::mem::ManuallyDrop::new(Some(root.clone())),
        CS: D3D12_SHADER_BYTECODE {
            pShaderBytecode: code.as_ptr().cast(),
            BytecodeLength: code.len(),
        },
        ..Default::default()
    };
    let made = unsafe { device.CreateComputePipelineState(&raw const description) };
    drop(std::mem::ManuallyDrop::into_inner(
        description.pRootSignature,
    ));
    let pipeline: ID3D12PipelineState = match made {
        Ok(pipeline) => pipeline,
        Err(error) => {
            tracing::warn!(target: "d3d12", %error, "the plain scale's pipeline was refused");
            return None;
        }
    };
    let heap_description = D3D12_DESCRIPTOR_HEAP_DESC {
        Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
        NumDescriptors: PAIRS * 2,
        Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
        NodeMask: 0,
    };
    let heap: ID3D12DescriptorHeap =
        unsafe { device.CreateDescriptorHeap(&raw const heap_description) }.ok()?;
    let stride =
        unsafe { device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV) };
    Some(Kit {
        root,
        pipeline,
        heap,
        stride,
    })
}

/// A typed format views of a copy in `format` can take: the format itself
/// when typed, the usual typed one of a typeless format, and, for
/// `writing`, the plain one of an sRGB format, which unordered views
/// cannot be; none for a format the pass does not know.
pub const fn typed(format: u32, writing: bool) -> Option<u32> {
    match format {
        1 | 2 => Some(2),
        9 | 10 => Some(10),
        23 | 24 => Some(24),
        26 => Some(26),
        27 | 28 => Some(28),
        29 => Some(if writing { 28 } else { 29 }),
        87 | 90 => Some(87),
        91 => Some(if writing { 87 } else { 91 }),
        _ => None,
    }
}

/// Records the plain scale of `request`'s colour over its output into
/// `list`; whether it recorded, nothing when a copy, a format or the kit
/// is missing.
pub fn record(host: &Host, list: &mut HostList, request: &Request) -> bool {
    let Some(kit) = kit(host) else {
        return false;
    };
    let (Some((colour, _)), Some((output, _))) = (
        unsafe { copies::copy_of(request.textures[COLOUR].0, Ask::Make) },
        unsafe { copies::copy_of(request.textures[OUTPUT].0, Ask::Make) },
    ) else {
        return false;
    };
    let (Some(read), Some(write)) = (typed(colour.format(), false), typed(output.format(), true))
    else {
        return false;
    };
    let whole = unsafe { colour.texture().GetDesc() };
    let width = u32::try_from(whole.Width).unwrap_or(u32::MAX);
    let view = request.view;
    let drawn = [view.render[0].min(width), view.render[1].min(whole.Height)];
    output.mark_written();
    list.want(&colour, 0xC0);
    list.want(&output, 0x8);
    list.use_laid(&colour, crate::list::barrier::laid::ACCESS_SHADER_RESOURCE);
    list.use_laid(&output, crate::list::barrier::laid::ACCESS_UNORDERED);
    let pair = NEXT.fetch_add(1, Ordering::Relaxed) % PAIRS;
    let cpu = unsafe { kit.heap.GetCPUDescriptorHandleForHeapStart() };
    let gpu = unsafe { kit.heap.GetGPUDescriptorHandleForHeapStart() };
    let offset = usize::try_from(pair * 2 * kit.stride).unwrap_or(0);
    let read_slot = D3D12_CPU_DESCRIPTOR_HANDLE {
        ptr: cpu.ptr + offset,
    };
    let write_slot = D3D12_CPU_DESCRIPTOR_HANDLE {
        ptr: cpu.ptr + offset + usize::try_from(kit.stride).unwrap_or(0),
    };
    let read_view = D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: DXGI_FORMAT(i32::try_from(read).unwrap_or(0)),
        ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
        Shader4ComponentMapping: 0x1688,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
            Texture2D: D3D12_TEX2D_SRV {
                MostDetailedMip: 0,
                MipLevels: 1,
                PlaneSlice: 0,
                ResourceMinLODClamp: 0.0,
            },
        },
    };
    let write_view = D3D12_UNORDERED_ACCESS_VIEW_DESC {
        Format: DXGI_FORMAT(i32::try_from(write).unwrap_or(0)),
        ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
        Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
            Texture2D: D3D12_TEX2D_UAV {
                MipSlice: 0,
                PlaneSlice: 0,
            },
        },
    };
    let device = host.device();
    unsafe {
        device.CreateShaderResourceView(colour.texture(), Some(&raw const read_view), read_slot);
    }
    unsafe {
        device.CreateUnorderedAccessView(
            output.texture(),
            None,
            Some(&raw const write_view),
            write_slot,
        );
    }
    let constants = [
        drawn[0],
        drawn[1],
        view.output[0],
        view.output[1],
        width,
        whole.Height,
    ];
    let table = D3D12_GPU_DESCRIPTOR_HANDLE {
        ptr: gpu.ptr + u64::from(pair * 2 * kit.stride),
    };
    let pc = list.list();
    unsafe { pc.SetDescriptorHeaps(&[Some(kit.heap.clone())]) };
    unsafe { pc.SetComputeRootSignature(&kit.root) };
    unsafe { pc.SetPipelineState(&kit.pipeline) };
    unsafe { pc.SetComputeRoot32BitConstants(0, 6, constants.as_ptr().cast(), 0) };
    unsafe { pc.SetComputeRootDescriptorTable(1, table) };
    unsafe { pc.Dispatch(view.output[0].div_ceil(8), view.output[1].div_ceil(8), 1) };
    list.hand_back();
    true
}
