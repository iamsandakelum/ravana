//! NVIDIA Image Scaling's sharpening of the picture DLSS makes, behind
//! `RAVANA_SHARPENING`, which the launcher sets from `[graphics]
//! sharpening`: 0, the default, records nothing, as the console's upscaler
//! sharpens nothing; above 0, up to 1, each upscaling DLSS records is
//! followed in the same list by the sharpen-only pass of NVIDIA's NIS SDK
//! 1.0.3, whose shader and header lie unchanged in `nis/` beside their MIT
//! licence, built as NVIDIA's optimizer builds it for NVIDIA cards: blocks
//! of 32 by 32 pixels, 128 threads. The output's first subresource is
//! copied into a texture of Ravana's, made again when its size or format
//! changes, which the pass reads while it writes the output through a typed
//! unordered view, in NVIDIA's SDR mode, clamped. For an upscaler made for
//! high dynamic range, whose picture comes before the game's exposure and
//! tone mapping with sunlit edges far past the 0 to 12.5 NVIDIA tunes its
//! linear HDR mode for, every value the pass reads is first bounded to 0 to
//! 1, each channel x / (1 + x), and every value it writes opened again,
//! y / (1 - y), held between the least and the most of the bounded picture
//! in the three by three pixels around it, so the pass neither sees
//! unbounded values nor leaves a value past those around it: a flat part
//! comes back as it was and an edge is made steeper without a brighter rim
//! (`RAVANA_SHARPENING_LINEAR=1` keeps NVIDIA's linear HDR mode, unclamped,
//! on DLSS's own values). Its constants are those NVIDIA's
//! `NVSharpenUpdateConfig` gives for the strength, set with each dispatch,
//! so a strength the in-game menu sets takes hold at the next upscaling.
//! The pass is compiled the first time it runs; a refusal on the way, a
//! format it cannot write among them, is said once and the pass given up
//! for the run, the picture left as DLSS made it.

use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use ravana_core::switches::{Flag, Rule, Text};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMPUTE_PIPELINE_STATE_DESC, D3D12_CPU_DESCRIPTOR_HANDLE, D3D12_DESCRIPTOR_HEAP_DESC,
    D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE, D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
    D3D12_FEATURE_DATA_FORMAT_SUPPORT, D3D12_FEATURE_FORMAT_SUPPORT,
    D3D12_FORMAT_SUPPORT1_SHADER_SAMPLE, D3D12_FORMAT_SUPPORT1_TYPED_UNORDERED_ACCESS_VIEW,
    D3D12_FORMAT_SUPPORT2_UAV_TYPED_STORE, D3D12_GPU_DESCRIPTOR_HANDLE, D3D12_HEAP_FLAG_NONE,
    D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_BARRIER, D3D12_RESOURCE_DESC,
    D3D12_RESOURCE_DIMENSION_TEXTURE2D, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
    D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COPY_SOURCE,
    D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE, D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
    D3D12_RESOURCE_STATES, D3D12_SHADER_BYTECODE, D3D12_SHADER_RESOURCE_VIEW_DESC,
    D3D12_SHADER_RESOURCE_VIEW_DESC_0, D3D12_SRV_DIMENSION_TEXTURE2D, D3D12_TEX2D_SRV,
    D3D12_TEX2D_UAV, D3D12_TEXTURE_COPY_LOCATION, D3D12_TEXTURE_COPY_LOCATION_0,
    D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX, D3D12_UAV_DIMENSION_TEXTURE2D,
    D3D12_UNORDERED_ACCESS_VIEW_DESC, D3D12_UNORDERED_ACCESS_VIEW_DESC_0, ID3D12DescriptorHeap,
    ID3D12Device, ID3D12GraphicsCommandList, ID3D12PipelineState, ID3D12Resource,
    ID3D12RootSignature,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_SAMPLE_DESC};

use crate::draw::clamp::{all_written, moved};
use crate::host::Host;
use crate::list::host::HostList;
use crate::resource::copies::PcTexture;

#[cfg(test)]
mod tests;

/// NVIDIA's shader, unchanged.
const MAIN: &str = include_str!("nis/NIS_Main.hlsl");

/// NVIDIA's header, which the shader includes, unchanged.
const SCALER: &str = include_str!("nis/NIS_Scaler.h");

/// The shader's line that includes the header.
const INCLUDE: &str = "#include \"NIS_Scaler.h\"";

/// The header's first function, which the bounded mode's reads and writes
/// go in front of, after the header's own texture macros.
const FIRST_FUNCTION: &str = "NVF getY(NVF3 rgba)";

/// The bounded mode's reads and writes: every value the pass samples
/// bounded to 0 to 1, each channel x / (1 + x) of the value held to the
/// largest half float, and every value it stores opened again, y / (1 -
/// y), held first between the least and the most of the bounded picture in
/// the three by three pixels around it, which keeps it below 1.
const BOUNDED: &str = "#undef NVTEX_SAMPLE
#define NVTEX_SAMPLE(x, sampler, pos) BoundedTexel(x.SampleLevel(sampler, pos, 0))
#undef NVTEX_STORE
#define NVTEX_STORE(x, pos, v) x[pos] = OpenedTexel(v, pos)
float4 BoundedTexel(float4 c)
{
    float3 v = clamp(c.rgb, 0.0f, 65504.0f);
    return float4(v / (1.0f + v), c.a);
}
float4 OpenedTexel(float4 v, float2 at)
{
    float3 least = 1.0f;
    float3 most = 0.0f;
    [unroll] for (int dy = -1; dy <= 1; ++dy)
    {
        [unroll] for (int dx = -1; dx <= 1; ++dx)
        {
            float2 uv = (at + float2(dx, dy) + 0.5f) * float2(kSrcNormX, kSrcNormY);
            float3 seen = BoundedTexel(in_texture.SampleLevel(samplerLinearClamp, uv, 0)).rgb;
            least = min(least, seen);
            most = max(most, seen);
        }
    }
    float3 held = clamp(v.rgb, least, most);
    return float4(held / (1.0f - held), v.a);
}
";

/// What NIS is built for: the values of the picture it sees.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// A picture of standard dynamic range: NVIDIA's SDR mode, clamped.
    Sdr,
    /// A picture of high dynamic range in linear light, bounded to 0 to 1
    /// on the way in and opened again on the way out, [`BOUNDED`]:
    /// NVIDIA's SDR mode, clamped, between the two.
    Bounded,
    /// A picture of high dynamic range in linear light as DLSS made it:
    /// NVIDIA's linear HDR mode, unclamped.
    Linear,
}

impl Mode {
    /// The modes, in the order [`Kept`]'s kits are kept.
    const ALL: [Self; 3] = [Self::Sdr, Self::Bounded, Self::Linear];

    /// The mode for a picture of high dynamic range when `hdr`, with
    /// `RAVANA_SHARPENING_LINEAR=1` keeping such a picture in NVIDIA's
    /// linear HDR mode when `linear`.
    pub const fn of(hdr: bool, linear: bool) -> Self {
        match (hdr, linear) {
            (false, _) => Self::Sdr,
            (true, false) => Self::Bounded,
            (true, true) => Self::Linear,
        }
    }

    /// The place of the mode's kit in [`Kept`].
    fn place(self) -> usize {
        Self::ALL.iter().position(|&mode| mode == self).unwrap_or(0)
    }

    /// The mode's name in the log.
    const fn name(self) -> &'static str {
        match self {
            Self::Sdr => "SDR",
            Self::Bounded => "SDR on HDR bounded to 0..1",
            Self::Linear => "linear HDR",
        }
    }
}

/// `RAVANA_SHARPENING_LINEAR`, on only at 1: a picture of high dynamic
/// range is sharpened in NVIDIA's linear HDR mode as DLSS made it.
static LINEAR: Flag = Flag::new("RAVANA_SHARPENING_LINEAR", Rule::OnlyIfOne);

/// The pixels a block of the pass covers on a side, as NVIDIA's optimizer
/// gives NVIDIA cards for sharpening alone.
pub const BLOCK: u32 = 32;

/// The threads of a group of the pass, as NVIDIA's optimizer gives NVIDIA
/// cards.
const THREADS: u32 = 128;

/// The pass's root signature, compiled on its own: NIS's constants, the
/// copy's view and the output's, and a linear sampler clamping at the
/// edges.
const SIGNATURE: &str = "#define SIGNATURE \"RootConstants(num32BitConstants = 28, b0), DescriptorTable(SRV(t0), UAV(u0)), StaticSampler(s0, filter = FILTER_MIN_MAG_MIP_LINEAR, addressU = TEXTURE_ADDRESS_CLAMP, addressV = TEXTURE_ADDRESS_CLAMP, addressW = TEXTURE_ADDRESS_CLAMP)\"\n";

/// The 32-bit words of NIS's constants.
pub const WORDS: usize = 28;

/// Slot pairs in a kit's descriptor heap, used in turn.
const PAIRS: u32 = 64;

/// The common state, as a raw state, the copy's between passes.
const COMMON: u32 = D3D12_RESOURCE_STATE_COMMON.0.cast_unsigned();

/// A copy's source, as a raw state.
const COPY_SOURCE: u32 = D3D12_RESOURCE_STATE_COPY_SOURCE.0.cast_unsigned();

/// A copy's destination, as a raw state.
const COPY_DEST: u32 = D3D12_RESOURCE_STATE_COPY_DEST.0.cast_unsigned();

/// Compute shaders' reads, as a raw state.
const SHADER_READ: u32 = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE
    .0
    .cast_unsigned();

/// Unordered access, as a raw state.
const UNORDERED: u32 = D3D12_RESOURCE_STATE_UNORDERED_ACCESS.0.cast_unsigned();

/// The strength asked at the start, 0 to 1.
static ASKED: Text = Text::new("RAVANA_SHARPENING");

/// The bits of the strength the in-game menu set; [`UNSET`] while it set
/// none.
static LIVE: AtomicU32 = AtomicU32::new(UNSET);

/// [`LIVE`] while the menu set no strength: a NaN's bits, which no
/// strength is.
const UNSET: u32 = u32::MAX;

/// Whether the pass was given up for the run.
static GIVEN_UP: AtomicBool = AtomicBool::new(false);

/// The bits of the strength the pass last ran at, to say each change once.
static RAN_AT: AtomicU32 = AtomicU32::new(UNSET);

/// Upscalings sharpened since the panel's last line.
static SHARPENED: AtomicU64 = AtomicU64::new(0);

/// What the pass keeps on the host device.
static KEPT: Mutex<Kept> = Mutex::new(Kept::new());

/// NVIDIA's tuning of the pass for a range of colour.
#[derive(Debug, Clone, Copy)]
struct Tuning {
    /// The least gradient that marks an edge.
    threshold: f32,
    /// The contrast ratios over which ringing is held back.
    contrast: [f32; 2],
    /// The luma over which sharpening eases off.
    luma: [f32; 2],
    /// The least strength at the slider's middle, what the slider adds to
    /// it, and the most strength at the middle.
    strength: [f32; 3],
    /// The least limit at the slider's middle, what the slider adds to it,
    /// its floor, and the most limit at the middle.
    limit: [f32; 4],
}

/// NVIDIA's tuning for a picture of standard dynamic range.
const SDR_TUNING: Tuning = Tuning {
    threshold: 64.0 / 1024.0,
    contrast: [2.0, 10.0],
    luma: [0.45, 0.9],
    strength: [0.4, 1.2, 1.6],
    limit: [0.14, 0.32, 0.1, 0.5],
};

/// NVIDIA's tuning for a picture of high dynamic range in linear light.
const LINEAR_TUNING: Tuning = Tuning {
    threshold: 32.0 / 1024.0,
    contrast: [1.5, 5.0],
    luma: [0.3, 0.5],
    strength: [0.4, 1.1, 2.2],
    limit: [0.10, 0.28, 0.06, 0.6],
};

/// NIS's constants, in the order and layout NVIDIA's `NISConfig` gives
/// them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Config {
    /// How much stronger the strongest direction's gradient is than the
    /// weakest's at an edge.
    pub detect_ratio: f32,
    /// The least gradient that marks an edge.
    pub detect_threshold: f32,
    /// The contrast ratio from which ringing is held back.
    pub min_contrast_ratio: f32,
    /// One over the span of contrast ratios over which ringing is held
    /// back.
    pub ratio_norm: f32,
    /// What the hold on ringing is scaled by.
    pub contrast_boost: f32,
    /// What keeps the contrast ratio's divisor above zero.
    pub eps: f32,
    /// The luma from which sharpening eases off.
    pub sharp_start_y: f32,
    /// One over the span of luma over which it eases off.
    pub sharp_scale_y: f32,
    /// The least strength, at the brightest.
    pub sharp_strength_min: f32,
    /// What the strength adds at the darkest.
    pub sharp_strength_scale: f32,
    /// The least limit of a pixel's change, as a share of its luma.
    pub sharp_limit_min: f32,
    /// What the limit adds at the darkest.
    pub sharp_limit_scale: f32,
    /// The input's size over the output's, across and down.
    pub scale: [f32; 2],
    /// One over the output texture's size, across and down.
    pub destination_norm: [f32; 2],
    /// One over the input texture's size, across and down.
    pub source_norm: [f32; 2],
    /// The input's viewport: its origin and size.
    pub input_viewport: [u32; 4],
    /// The output's viewport: its origin and size.
    pub output_viewport: [u32; 4],
}

impl Config {
    /// The constants as the pass's root constants take them, the two
    /// reserved at the end zero.
    pub fn words(&self) -> [u32; WORDS] {
        let floats = [
            self.detect_ratio,
            self.detect_threshold,
            self.min_contrast_ratio,
            self.ratio_norm,
            self.contrast_boost,
            self.eps,
            self.sharp_start_y,
            self.sharp_scale_y,
            self.sharp_strength_min,
            self.sharp_strength_scale,
            self.sharp_limit_min,
            self.sharp_limit_scale,
            self.scale[0],
            self.scale[1],
            self.destination_norm[0],
            self.destination_norm[1],
            self.source_norm[0],
            self.source_norm[1],
        ];
        let mut words = [0; WORDS];
        for (word, float) in words.iter_mut().zip(floats) {
            *word = float.to_bits();
        }
        words[18..22].copy_from_slice(&self.input_viewport);
        words[22..26].copy_from_slice(&self.output_viewport);
        words
    }
}

/// `strength` held to 0 to 1, a NaN as 0.
fn held_to_range(strength: f32) -> f32 {
    if strength.is_nan() {
        0.0
    } else {
        strength.clamp(0.0, 1.0)
    }
}

/// One over a picture's `side` in pixels, as a constant takes it.
fn one_over(side: u32) -> f32 {
    1.0 / f32::from(u16::try_from(side.max(1)).unwrap_or(u16::MAX))
}

/// NIS's constants for `strength` over a picture of `size` in `mode`, as
/// NVIDIA's `NVSharpenUpdateConfig` makes them for its linear HDR mode or
/// its SDR one: the whole texture the viewport, the strength held to 0 to
/// 1 and mapped to -0.5 to 0.5, each half of that with scales of its own.
pub fn config(strength: f32, mode: Mode, size: [u32; 2]) -> Config {
    let slider = held_to_range(strength) - 0.5;
    let upper = slider >= 0.0;
    let most_scale = if upper { 1.25 } else { 1.75 };
    let least_scale = if upper { 1.25 } else { 1.0 };
    let tuning = if mode == Mode::Linear {
        LINEAR_TUNING
    } else {
        SDR_TUNING
    };
    let strength_min = (tuning.strength[0] + slider * least_scale * tuning.strength[1]).max(0.0);
    let strength_max = tuning.strength[2] + slider * most_scale * 1.8;
    let limit_min = (tuning.limit[0] + slider * least_scale * tuning.limit[1]).max(tuning.limit[2]);
    let limit_max = tuning.limit[3] + slider * least_scale * 0.6;
    let norm = [one_over(size[0]), one_over(size[1])];
    let viewport = [0, 0, size[0], size[1]];
    Config {
        detect_ratio: 2.0 * 1127.0 / 1024.0,
        detect_threshold: tuning.threshold,
        min_contrast_ratio: tuning.contrast[0],
        ratio_norm: 1.0 / (tuning.contrast[1] - tuning.contrast[0]),
        contrast_boost: 1.0,
        eps: 1.0 / 255.0,
        sharp_start_y: tuning.luma[0],
        sharp_scale_y: 1.0 / (tuning.luma[1] - tuning.luma[0]),
        sharp_strength_min: strength_min,
        sharp_strength_scale: strength_max - strength_min,
        sharp_limit_min: limit_min,
        sharp_limit_scale: limit_max - limit_min,
        scale: [1.0, 1.0],
        destination_norm: norm,
        source_norm: norm,
        input_viewport: viewport,
        output_viewport: viewport,
    }
}

/// The strength `text` asks for: a number, held to 0 to 1; 0 for none or
/// for anything else.
pub fn strength_of(text: Option<&str>) -> f32 {
    text.and_then(|text| text.trim().parse::<f32>().ok())
        .map_or(0.0, held_to_range)
}

/// The strength the pass runs at: the in-game menu's, once it set one,
/// else the one asked at the start.
pub fn strength() -> f32 {
    match LIVE.load(Ordering::Relaxed) {
        UNSET => strength_of(ASKED.get()),
        bits => f32::from_bits(bits),
    }
}

/// Sets the strength from the in-game menu, held to 0 to 1: it takes hold
/// at the next upscaling DLSS records.
pub fn set(strength: f32) {
    LIVE.store(held_to_range(strength).to_bits(), Ordering::Relaxed);
}

/// The upscalings sharpened since this was last asked.
pub fn sharpened_since() -> u64 {
    SHARPENED.swap(0, Ordering::Relaxed)
}

/// NVIDIA's header as the pass in `mode` takes it: whole, or for the
/// bounded mode with [`BOUNDED`] in front of its first function, the line
/// after numbered as in the header; none when the header has no such
/// function.
fn header(mode: Mode) -> Option<String> {
    if mode != Mode::Bounded {
        return Some(String::from(SCALER));
    }
    let at = SCALER.find(FIRST_FUNCTION)?;
    let (before, after) = SCALER.split_at(at);
    let line = before.lines().count() + 1;
    Some(format!(
        "{before}{BOUNDED}#line {line} \"NIS_Scaler.h\"\n{after}"
    ))
}

/// The pass's source in `mode`: the settings it is built with, NVIDIA's
/// linear HDR mode unclamped or its SDR mode clamped, then NVIDIA's shader
/// with its header where it includes it, lines numbered as in each file;
/// none when the shader does not include the header.
fn source(mode: Mode) -> Option<String> {
    let (before, after) = MAIN.split_once(INCLUDE)?;
    let line = before.lines().count() + 2;
    let header = header(mode)?;
    let linear = mode == Mode::Linear;
    Some(format!(
        "#define NIS_SCALER 0\n#define NIS_HDR_MODE {}\n#define NIS_CLAMP_OUTPUT {}\n\
         #define NIS_BLOCK_WIDTH {BLOCK}\n#define NIS_BLOCK_HEIGHT {BLOCK}\n\
         #define NIS_THREAD_GROUP_SIZE {THREADS}\n#line 1 \"NIS_Main.hlsl\"\n{before}\
         #line 1 \"NIS_Scaler.h\"\n{header}\n#line {line} \"NIS_Main.hlsl\"{after}",
        u8::from(linear),
        u8::from(!linear),
    ))
}

/// The pass's objects on a device, for one mode.
#[derive(Debug)]
struct Kit {
    /// Its root signature.
    root: ID3D12RootSignature,
    /// Its pipeline.
    pipeline: ID3D12PipelineState,
    /// Its views, shader-visible.
    heap: ID3D12DescriptorHeap,
    /// The bytes from one view to the next.
    stride: u32,
    /// The next pair of slots to write.
    next: AtomicU32,
}

impl Kit {
    /// Makes the pass's objects on `device` in `mode`; why not when one is
    /// refused.
    fn make(device: &ID3D12Device, mode: Mode) -> Result<Self, String> {
        let source = source(mode).ok_or("NVIDIA's shader does not include its header")?;
        let code = ravana_d3d::compile_hlsl(&source, "main", "cs_5_1")
            .map_err(|error| format!("NVIDIA's shader did not compile: {error}"))?;
        let signature = ravana_d3d::compile_hlsl(SIGNATURE, "SIGNATURE", "rootsig_1_1")
            .map_err(|error| format!("its root signature did not compile: {error}"))?;
        let root: ID3D12RootSignature = unsafe { device.CreateRootSignature(0, &signature) }
            .map_err(|error| format!("its root signature was refused: {error}"))?;
        let description = D3D12_COMPUTE_PIPELINE_STATE_DESC {
            pRootSignature: ManuallyDrop::new(Some(root.clone())),
            CS: D3D12_SHADER_BYTECODE {
                pShaderBytecode: code.as_ptr().cast(),
                BytecodeLength: code.len(),
            },
            ..Default::default()
        };
        let created = unsafe { device.CreateComputePipelineState(&raw const description) };
        drop(ManuallyDrop::into_inner(description.pRootSignature));
        let pipeline: ID3D12PipelineState =
            created.map_err(|error| format!("its pipeline was refused: {error}"))?;
        let heap_description = D3D12_DESCRIPTOR_HEAP_DESC {
            Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
            NumDescriptors: PAIRS * 2,
            Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
            NodeMask: 0,
        };
        let heap: ID3D12DescriptorHeap =
            unsafe { device.CreateDescriptorHeap(&raw const heap_description) }
                .map_err(|error| format!("its views' heap was refused: {error}"))?;
        let stride = unsafe {
            device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV)
        };
        Ok(Self {
            root,
            pipeline,
            heap,
            stride,
            next: AtomicU32::new(0),
        })
    }

    /// Writes the next pair of the heap's slots on `device`: `copy` read
    /// and `output`'s first subresource written, both as `typed`; the
    /// table naming them.
    fn views(
        &self,
        device: &ID3D12Device,
        copy: &ID3D12Resource,
        output: &ID3D12Resource,
        typed: u32,
    ) -> D3D12_GPU_DESCRIPTOR_HANDLE {
        let pair = self.next.fetch_add(1, Ordering::Relaxed) % PAIRS;
        let offset = pair * 2 * self.stride;
        let cpu = unsafe { self.heap.GetCPUDescriptorHandleForHeapStart() };
        let gpu = unsafe { self.heap.GetGPUDescriptorHandleForHeapStart() };
        let read = D3D12_CPU_DESCRIPTOR_HANDLE {
            ptr: cpu.ptr + usize::try_from(offset).unwrap_or(0),
        };
        let write = D3D12_CPU_DESCRIPTOR_HANDLE {
            ptr: read.ptr + usize::try_from(self.stride).unwrap_or(0),
        };
        let format = DXGI_FORMAT(typed.cast_signed());
        let read_view = D3D12_SHADER_RESOURCE_VIEW_DESC {
            Format: format,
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
            Format: format,
            ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
            Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                Texture2D: D3D12_TEX2D_UAV {
                    MipSlice: 0,
                    PlaneSlice: 0,
                },
            },
        };
        unsafe { device.CreateShaderResourceView(copy, Some(&raw const read_view), read) };
        unsafe {
            device.CreateUnorderedAccessView(output, None, Some(&raw const write_view), write);
        }
        D3D12_GPU_DESCRIPTOR_HANDLE {
            ptr: gpu.ptr + u64::from(offset),
        }
    }
}

/// The texture of Ravana's the output's first subresource is copied into,
/// for the pass to read.
#[derive(Debug)]
struct Held {
    /// The texture, in the common state between passes.
    texture: ID3D12Resource,
    /// Its DXGI format, the output's.
    format: i32,
    /// Its width and height.
    size: (u64, u32),
}

/// What the pass keeps on a device: a kit for each mode, each made the
/// first time it is wanted, and the copy it reads.
#[derive(Debug)]
struct Kept {
    /// The kits, by [`Mode::place`].
    kits: [Option<Arc<Kit>>; 3],
    /// The copy, once made.
    held: Option<Arc<Held>>,
}

impl Kept {
    /// Nothing kept yet.
    const fn new() -> Self {
        Self {
            kits: [None, None, None],
            held: None,
        }
    }

    /// The kit of `mode` on `device`, made the first time; why it could
    /// not be.
    fn kit(&mut self, device: &ID3D12Device, mode: Mode) -> Result<Arc<Kit>, String> {
        let slot = &mut self.kits[mode.place()];
        if let Some(kit) = slot {
            return Ok(Arc::clone(kit));
        }
        let kit = Arc::new(Kit::make(device, mode)?);
        *slot = Some(Arc::clone(&kit));
        Ok(kit)
    }

    /// The copy for a picture of `description` on `device`, made again
    /// when its size or format changed; why it could not be.
    fn held(
        &mut self,
        device: &ID3D12Device,
        description: &D3D12_RESOURCE_DESC,
    ) -> Result<Arc<Held>, String> {
        let size = (description.Width, description.Height);
        let format = description.Format.0;
        if let Some(held) = self
            .held
            .as_ref()
            .filter(|held| held.format == format && held.size == size)
        {
            return Ok(Arc::clone(held));
        }
        let held = Arc::new(Held {
            texture: make_copy(device, description)?,
            format,
            size,
        });
        self.held = Some(Arc::clone(&held));
        Ok(held)
    }
}

/// Makes on `device` a texture of `description`'s size and format, its
/// first subresource only, for shaders to read, in the common state; why
/// not when it is refused.
fn make_copy(
    device: &ID3D12Device,
    description: &D3D12_RESOURCE_DESC,
) -> Result<ID3D12Resource, String> {
    let wanted = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: description.Width,
        Height: description.Height,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: description.Format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        ..Default::default()
    };
    let heap = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_DEFAULT,
        ..Default::default()
    };
    let mut made: Option<ID3D12Resource> = None;
    unsafe {
        device.CreateCommittedResource(
            &raw const heap,
            D3D12_HEAP_FLAG_NONE,
            &raw const wanted,
            D3D12_RESOURCE_STATE_COMMON,
            None,
            &raw mut made,
        )
    }
    .map_err(|error| format!("its copy of the picture was refused: {error}"))?;
    made.ok_or_else(|| String::from("its copy of the picture was not made"))
}

/// The typed format the pass reads and writes a picture in `format`
/// through, where the card samples it and stores it through typed
/// unordered views; why not otherwise: a format the pass has no typed view
/// of, an sRGB one, which unordered views cannot be, or one the card cannot
/// store.
fn view_format(device: &ID3D12Device, format: i32) -> Result<u32, String> {
    let typed = u32::try_from(format)
        .ok()
        .and_then(|format| super::scale::typed(format, true))
        .ok_or_else(|| format!("the picture's format {format} has no view the pass can write"))?;
    if matches!(format, 29 | 91) {
        return Err(format!(
            "the picture's format {format} is sRGB, which unordered views cannot be"
        ));
    }
    let mut support = D3D12_FEATURE_DATA_FORMAT_SUPPORT {
        Format: DXGI_FORMAT(typed.cast_signed()),
        ..Default::default()
    };
    let size = u32::try_from(size_of_val(&support)).unwrap_or(0);
    let asked = unsafe {
        device.CheckFeatureSupport(
            D3D12_FEATURE_FORMAT_SUPPORT,
            (&raw mut support).cast(),
            size,
        )
    };
    let wanted =
        D3D12_FORMAT_SUPPORT1_SHADER_SAMPLE.0 | D3D12_FORMAT_SUPPORT1_TYPED_UNORDERED_ACCESS_VIEW.0;
    let stores = support.Support2.0 & D3D12_FORMAT_SUPPORT2_UAV_TYPED_STORE.0 != 0;
    if asked.is_err() || support.Support1.0 & wanted != wanted || !stores {
        return Err(format!(
            "the card cannot store the picture's format {typed} through a typed view"
        ));
    }
    Ok(typed)
}

/// A move of `resource` from `before` to `after`, as raw states.
fn between(resource: &ID3D12Resource, before: u32, after: u32) -> D3D12_RESOURCE_BARRIER {
    moved(
        resource,
        D3D12_RESOURCE_STATES(before.cast_signed()),
        D3D12_RESOURCE_STATES(after.cast_signed()),
    )
}

/// The first subresource of `texture`, as a copy names it.
fn first_of(texture: &ID3D12Resource) -> D3D12_TEXTURE_COPY_LOCATION {
    D3D12_TEXTURE_COPY_LOCATION {
        pResource: unsafe { std::mem::transmute_copy(texture) },
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            SubresourceIndex: 0,
        },
    }
}

/// Records into `list` the copy of `output`'s first subresource into
/// `copy`: `output` taken from `state` to a copy's source and `copy` from
/// common to a copy's destination, then `output` to unordered access and
/// `copy` to shaders' reads.
fn copy_in(
    list: &ID3D12GraphicsCommandList,
    output: &ID3D12Resource,
    state: u32,
    copy: &ID3D12Resource,
) {
    let before = [
        between(copy, COMMON, COPY_DEST),
        between(output, state, COPY_SOURCE),
    ];
    let count = if state == COPY_SOURCE { 1 } else { 2 };
    unsafe { list.ResourceBarrier(&before[..count]) };
    let into = first_of(copy);
    let from = first_of(output);
    unsafe { list.CopyTextureRegion(&raw const into, 0, 0, 0, &raw const from, None) };
    let after = [
        between(output, COPY_SOURCE, UNORDERED),
        between(copy, COPY_DEST, SHADER_READ),
    ];
    unsafe { list.ResourceBarrier(&after) };
}

/// Records into `list` the pass with `kit`'s objects, its views at
/// `table`, `words` its constants, over a picture of `size`: a group for
/// each block.
fn dispatch(
    list: &ID3D12GraphicsCommandList,
    kit: &Kit,
    table: D3D12_GPU_DESCRIPTOR_HANDLE,
    words: &[u32; WORDS],
    size: [u32; 2],
) {
    let count = u32::try_from(words.len()).unwrap_or(0);
    unsafe { list.SetDescriptorHeaps(&[Some(kit.heap.clone())]) };
    unsafe { list.SetComputeRootSignature(&kit.root) };
    unsafe { list.SetPipelineState(&kit.pipeline) };
    unsafe { list.SetComputeRoot32BitConstants(0, count, words.as_ptr().cast(), 0) };
    unsafe { list.SetComputeRootDescriptorTable(1, table) };
    unsafe { list.Dispatch(size[0].div_ceil(BLOCK), size[1].div_ceil(BLOCK), 1) };
}

/// Records into `list` `output` taken back from unordered access to
/// `state`, its writes waited for where that is unordered access too, and
/// `copy` back to common.
fn give_back(
    list: &ID3D12GraphicsCommandList,
    output: &ID3D12Resource,
    state: u32,
    copy: &ID3D12Resource,
) {
    let first = if state == UNORDERED {
        all_written()
    } else {
        between(output, UNORDERED, state)
    };
    let barriers = [first, between(copy, SHADER_READ, COMMON)];
    unsafe { list.ResourceBarrier(&barriers) };
}

/// Records into `list` on `device` the pass at `strength` over `output`,
/// which is in `state` before and is left in it, in `mode`, with the kit
/// and copy `kept` holds there, made or made again as needed: the copy, to
/// keep until the list has run; none at strength 0, which records nothing.
/// Why the pass cannot run, said before anything is recorded: a picture
/// that is not a plain 2D texture, takes no unordered views or is in a
/// format the pass cannot store, or an object refused.
fn record_on(
    device: &ID3D12Device,
    list: &ID3D12GraphicsCommandList,
    kept: &mut Kept,
    output: &ID3D12Resource,
    state: u32,
    strength: f32,
    mode: Mode,
) -> Result<Option<Arc<Held>>, String> {
    if held_to_range(strength) <= 0.0 {
        return Ok(None);
    }
    let description = unsafe { output.GetDesc() };
    if description.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D
        || description.SampleDesc.Count != 1
    {
        return Err(String::from("the picture is not a plain 2D texture"));
    }
    let typed = view_format(device, description.Format.0)?;
    if description.Flags.0 & D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS.0 == 0 {
        return Err(String::from("the picture takes no unordered views"));
    }
    let kit = kept.kit(device, mode)?;
    let held = kept.held(device, &description)?;
    let size = [
        u32::try_from(description.Width).unwrap_or(u32::MAX),
        description.Height,
    ];
    let words = config(strength, mode, size).words();
    copy_in(list, output, state, &held.texture);
    let table = kit.views(device, &held.texture, output, typed);
    dispatch(list, &kit, table, &words, size);
    give_back(list, output, state, &held.texture);
    Ok(Some(held))
}

/// Gives the pass up for the run for `why`, said the first time.
fn give_up(why: &str) {
    if !GIVEN_UP.swap(true, Ordering::Relaxed) {
        tracing::warn!(target: "d3d12", "NIS sharpening is off for the run: {why}; the picture stays as DLSS made it");
    }
}

/// Says the strength the pass runs at, in `mode`, the first time it runs
/// and each time the strength changes.
fn said(strength: f32, mode: Mode) {
    let bits = strength.to_bits();
    if RAN_AT.swap(bits, Ordering::Relaxed) != bits {
        tracing::info!(target: "d3d12", strength, mode = mode.name(), "NIS sharpens DLSS's picture");
    }
}

/// The pass after DLSS's evaluation into `list` on `host`, over `output`,
/// which DLSS was told is in `state` and leaves there, for an upscaler made
/// for high dynamic range when `hdr`: bounded, or with
/// `RAVANA_SHARPENING_LINEAR=1` in NVIDIA's linear HDR mode; nothing while
/// the strength is 0 or once the pass was given up; a refusal said once and
/// the pass given up for the run, the picture left as DLSS made it.
pub(super) fn after_dlss(
    host: &Host,
    list: &mut HostList,
    output: &PcTexture,
    state: u32,
    hdr: bool,
) {
    let strength = strength();
    if strength <= 0.0 || GIVEN_UP.load(Ordering::Relaxed) {
        return;
    }
    if crate::output::card_times::on() {
        list.time_work(host, crate::output::card_times::Program::Own("nis"));
    }
    let mode = Mode::of(hdr, LINEAR.on());
    let mut kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
    let recorded = record_on(
        host.device(),
        list.list(),
        &mut kept,
        output.texture(),
        state,
        strength,
        mode,
    );
    drop(kept);
    match recorded {
        Ok(Some(held)) => {
            list.keep_alive(held);
            SHARPENED.fetch_add(1, Ordering::Relaxed);
            said(strength, mode);
        }
        Ok(None) => {}
        Err(why) => give_up(&why),
    }
}
