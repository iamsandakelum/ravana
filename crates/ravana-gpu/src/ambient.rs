//! A stand-in for the diffuse light the game traces rays for. Without the
//! ray-tracing structures its rays find nothing, and the program that
//! resolves its screen probes' diffuse light then leaves black where no lamp
//! or the sun reaches and, in blocks of tiles, whatever the probes' memory
//! held. Right after that program, the light it wrote is set to a warm
//! constant (`RAVANA_AMBIENT=<level>`, 0.8 unless set; `0` keeps the
//! game's), as the console's light would be in an even room.

use std::mem::ManuallyDrop;
use std::sync::OnceLock;

use windows::Win32::Graphics::Direct3D12::{
    D3D12_BARRIER_ACCESS_COMMON, D3D12_BARRIER_ACCESS_UNORDERED_ACCESS, D3D12_BARRIER_SYNC_ALL,
    D3D12_BARRIER_SYNC_COMPUTE_SHADING, D3D12_COMPUTE_PIPELINE_STATE_DESC, D3D12_SHADER_BYTECODE,
    ID3D12GraphicsCommandList7, ID3D12PipelineState, ID3D12RootSignature,
};

/// The root parameter and the dword in its table where the resolve's
/// diffuse light is, a written view of 32-bit words holding shared-exponent
/// colour.
pub(crate) const LIGHT: (usize, u64) = (1, 176);

/// The colour of the stand-in's light, slightly warm, at level 1.
const WARM: [f32; 3] = [1.0, 0.98, 0.94];

/// The level unless `RAVANA_AMBIENT` says otherwise.
const DEFAULT_LEVEL: f32 = 0.8;

/// The pass: every texel of the view the root constants name set to the
/// shared-exponent word they give.
const PROGRAM: &str = r#"
#define RS "DescriptorTable(UAV(u0, numDescriptors = unbounded, flags = DESCRIPTORS_VOLATILE)), RootConstants(num32BitConstants = 4, b0)"
cbuffer Constants : register(b0) {
    uint image;
    uint width;
    uint height;
    uint light;
};
RWTexture2DArray<uint> views[] : register(u0);
[RootSignature(RS)]
[numthreads(8, 8, 1)]
void main(uint3 at : SV_DispatchThreadID) {
    if (at.x >= width || at.y >= height) return;
    views[image][uint3(at.xy, 0)] = light;
}
"#;

/// The stand-in's level: `RAVANA_AMBIENT` as a positive number, 0 for
/// `0` or `off`, [`DEFAULT_LEVEL`] when unset or unreadable.
pub(crate) fn level() -> f32 {
    static LEVEL: OnceLock<f32> = OnceLock::new();
    *LEVEL.get_or_init(|| {
        let Ok(set) = std::env::var("RAVANA_AMBIENT") else {
            return DEFAULT_LEVEL;
        };
        let set = set.trim();
        if set == "off" {
            return 0.0;
        }
        set.parse::<f32>()
            .ok()
            .filter(|level| level.is_finite() && *level >= 0.0)
            .unwrap_or(DEFAULT_LEVEL)
    })
}

/// Whether the program of `digest` resolves the screen probes' diffuse
/// light while the stand-in is on, so that its light is set after it.
pub(crate) fn follows(digest: &[u8; 16]) -> bool {
    level() > 0.0
        && crate::pipeline::program_name(digest)
            .is_some_and(|name| name.contains("CS_ScreenProbes_TemporalResolve"))
}

/// Shared-exponent colour `rgb` as the 32-bit word R9G9B9E5 keeps it.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the exponent and mantissas are clamped to their fields first"
)]
pub(crate) fn pack(rgb: [f32; 3]) -> u32 {
    let [red, green, blue] = rgb.map(|channel| channel.clamp(0.0, 65_408.0));
    let top = red.max(green).max(blue).max(1e-9);
    let mut exponent = (top.log2().floor() as i32 + 16).clamp(0, 31);
    let mut scale = 2.0_f32.powi(24 - exponent);
    if top * scale >= 511.5 {
        exponent = (exponent + 1).min(31);
        scale = 2.0_f32.powi(24 - exponent);
    }
    let mantissa = |channel: f32| ((channel * scale + 0.5) as u32).min(511);
    mantissa(red) | mantissa(green) << 9 | mantissa(blue) << 18 | exponent.cast_unsigned() << 27
}

/// The stand-in's root signature and pipeline, made the first time; `None`
/// without a device, or when either is refused, which is logged once.
pub(crate) fn pass() -> Option<&'static (ID3D12RootSignature, ID3D12PipelineState)> {
    static PASS: OnceLock<Option<(ID3D12RootSignature, ID3D12PipelineState)>> = OnceLock::new();
    PASS.get_or_init(|| {
        let device = crate::host::host()?.device().clone();
        let code = ravana_d3d::compile_hlsl(PROGRAM, "main", "cs_5_1")
            .inspect_err(|error| tracing::warn!(target: "d3d12", %error, "no stand-in for the diffuse light"))
            .ok()?;
        let root: ID3D12RootSignature = unsafe { device.CreateRootSignature(0, &code) }
            .inspect_err(|error| tracing::warn!(target: "d3d12", %error, "no stand-in for the diffuse light"))
            .ok()?;
        let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
            pRootSignature: ManuallyDrop::new(Some(root.clone())),
            CS: D3D12_SHADER_BYTECODE {
                pShaderBytecode: code.as_ptr().cast(),
                BytecodeLength: code.len(),
            },
            ..Default::default()
        };
        let made = unsafe { device.CreateComputePipelineState(&raw const desc) };
        drop(ManuallyDrop::into_inner(desc.pRootSignature));
        let pipeline: ID3D12PipelineState = made
            .inspect_err(|error| tracing::warn!(target: "d3d12", %error, "no stand-in for the diffuse light"))
            .ok()?;
        tracing::info!(target: "d3d12", level = level(), "a stand-in sets the diffuse light the game traces rays for");
        Some((root, pipeline))
    })
    .as_ref()
}

/// Records into `list`, whose view heap is set, the stand-in over the
/// light at heap index `image`, `size` texels: every texel set to the
/// warm constant at the stand-in's level, the resolve's writes done first.
pub(crate) fn record(list: &ID3D12GraphicsCommandList7, image: u32, size: [u32; 2]) -> bool {
    let (Some((root, pipeline)), Some(views)) = (pass(), crate::title::title().views()) else {
        return false;
    };
    let light = pack(WARM.map(|channel| channel * level()));
    let constants = [image, size[0], size[1], light];
    let start = unsafe { views.heap().GetGPUDescriptorHandleForHeapStart() };
    crate::barrier::global(
        list,
        (D3D12_BARRIER_SYNC_ALL, D3D12_BARRIER_SYNC_COMPUTE_SHADING),
        (
            D3D12_BARRIER_ACCESS_UNORDERED_ACCESS,
            D3D12_BARRIER_ACCESS_UNORDERED_ACCESS,
        ),
    );
    unsafe { list.SetComputeRootSignature(root) };
    unsafe { list.SetPipelineState(pipeline) };
    unsafe { list.SetComputeRootDescriptorTable(0, start) };
    unsafe { list.SetComputeRoot32BitConstants(1, 4, constants.as_ptr().cast(), 0) };
    unsafe { list.Dispatch(size[0].div_ceil(8), size[1].div_ceil(8), 1) };
    crate::barrier::global(
        list,
        (D3D12_BARRIER_SYNC_COMPUTE_SHADING, D3D12_BARRIER_SYNC_ALL),
        (
            D3D12_BARRIER_ACCESS_UNORDERED_ACCESS,
            D3D12_BARRIER_ACCESS_COMMON,
        ),
    );
    true
}

#[cfg(test)]
mod tests {
    use super::pack;

    /// Shared-exponent words decode to the colour packed.
    #[test]
    fn packs_shared_exponent_colour() {
        let unpack = |word: u32| {
            let scale = 2.0_f32.powi((word >> 27).cast_signed() - 24);
            [0, 9, 18]
                .map(|shift| f32::from(u16::try_from((word >> shift) & 511).unwrap_or(0)) * scale)
        };
        for colour in [[0.8, 0.784, 0.752], [1.0, 0.5, 0.25], [300.0, 2.0, 0.0]] {
            let back = unpack(pack(colour));
            for (got, wanted) in back.iter().zip(colour) {
                assert!(
                    (got - wanted).abs() <= wanted.max(1e-3) * 0.01,
                    "{back:?} for {colour:?}"
                );
            }
        }
        assert_eq!(pack([0.0; 3]) & 0x07FF_FFFF, 0);
    }
}
