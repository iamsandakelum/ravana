//! The picture the game drew, read for the sky watch at its upscale call
//! (`crate::output::sky_watch`), with `RAVANA_SKY_WATCH`: one group of
//! threads in the game's list, right before the upscaler, reads 64 columns
//! by 36 rows of the depth, colour and motion vectors the upscaler reads,
//! within the render's extent. A point whose depth is the far plane's is
//! the sky's: each band of six rows stores its sky points, their light and
//! the rest's, the sky's motion vectors and colours that are not finite,
//! and the longest of its motion vectors in render pixels, into one of
//! sixteen entries of a buffer the processor reads, stamped with the
//! frame. The present's watch reads a frame's entry once the card is past
//! that frame's present, never waited for. Nothing is moved for it: it
//! reads the inputs in the states the upscaler is told they are in, after
//! the finite pass where that made copies of them.

use std::sync::{Mutex, PoisonError};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMPUTE_PIPELINE_STATE_DESC, D3D12_CPU_DESCRIPTOR_HANDLE,
    D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING, D3D12_DESCRIPTOR_HEAP_DESC,
    D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE, D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
    D3D12_GPU_DESCRIPTOR_HANDLE, D3D12_RESOURCE_DIMENSION_TEXTURE2D, D3D12_SHADER_BYTECODE,
    D3D12_SHADER_RESOURCE_VIEW_DESC, D3D12_SHADER_RESOURCE_VIEW_DESC_0,
    D3D12_SRV_DIMENSION_TEXTURE2D, D3D12_TEX2D_SRV, ID3D12DescriptorHeap, ID3D12Device,
    ID3D12GraphicsCommandList, ID3D12PipelineState, ID3D12Resource, ID3D12RootSignature,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;

use super::plan::View;
use crate::host::Host;
use crate::memory::factory::{self, Buffer, Kind};
use crate::output::frame_watch::{BANDS, COLUMNS, ROWS_PER_BAND, depth_view};
use crate::output::sky_watch::{self, Drawn, Side};

#[cfg(test)]
mod tests;

/// Entries of the ring, one a frame, the frame's number modulo their count.
const RING: usize = 16;

/// Bytes of one entry: four words of its stamp, then five a band.
const ENTRY_BYTES: u32 = 256;

/// Words of an entry the processor reads.
pub(crate) const WORDS: usize = 4 + 5 * BANDS;

/// Sets of three views in the probe's heap, used in turn.
const SETS: u32 = 32;

/// The most light one point adds to a sum.
const CEILING: f32 = 64.0;

/// The probe's program: each thread reads six points down one column of a
/// band, a point whose depth is the far plane's adding its colour's light,
/// finite, to the sky's, counting its colour and motion vector where not
/// finite and keeping the longest finite motion vector, in render pixels;
/// any other point adding its light to the rest's. The band's 64 threads
/// add theirs up in shared memory and the first of each band stores the
/// band's; the first thread stores the stamp.
const SOURCE: &str = r#"
#define ROOT "RootConstants(num32BitConstants = 12, b0), DescriptorTable(SRV(t0, numDescriptors = 3)), UAV(u0)"
cbuffer Shape : register(b0)
{
    uint width;
    uint height;
    uint motion_width;
    uint motion_height;
    float far_depth;
    float scale_x;
    float scale_y;
    uint at;
    uint stamp;
    uint moved;
    uint unused0;
    uint unused1;
};
Texture2D<float4> colour : register(t0);
Texture2D<float> depth : register(t1);
Texture2D<float4> motion : register(t2);
RWByteAddressBuffer measures : register(u0);
groupshared uint skies[COLUMNS * BANDS];
groupshared float lights[COLUMNS * BANDS];
groupshared float rests[COLUMNS * BANDS];
groupshared uint bads[COLUMNS * BANDS];
groupshared float longest[COLUMNS * BANDS];
[RootSignature(ROOT)]
[numthreads(COLUMNS, BANDS, 1)]
void main(uint3 thread : SV_GroupThreadID, uint index : SV_GroupIndex)
{
    uint sky = 0u;
    float light = 0.0f;
    float rest = 0.0f;
    uint bad = 0u;
    float most = 0.0f;
    uint x = min((2u * thread.x + 1u) * width / (2u * COLUMNS), width - 1u);
    uint mx = min((2u * thread.x + 1u) * motion_width / (2u * COLUMNS), motion_width - 1u);
    for (uint row = 0u; row < ROWS_PER_BAND; row++)
    {
        uint down = thread.y * ROWS_PER_BAND + row;
        uint y = min((2u * down + 1u) * height / (2u * ROWS), height - 1u);
        uint my = min((2u * down + 1u) * motion_height / (2u * ROWS), motion_height - 1u);
        float3 value = colour.Load(int3(x, y, 0)).rgb;
        bool clean = all((asuint(value) & 0x7fffffffu) < 0x7f800000u);
        float seen = clean ? min(dot(max(value, 0.0f), float3(0.2126f, 0.7152f, 0.0722f)), CEILING) : 0.0f;
        if (depth.Load(int3(x, y, 0)) == far_depth)
        {
            sky += 1u;
            light += seen;
            bad += clean ? 0u : 0x10000u;
            if (moved != 0u)
            {
                float2 shift = motion.Load(int3(mx, my, 0)).xy;
                if (all((asuint(shift) & 0x7fffffffu) < 0x7f800000u))
                {
                    most = max(most, length(shift * float2(scale_x, scale_y)));
                }
                else
                {
                    bad += 1u;
                }
            }
        }
        else
        {
            rest += seen;
        }
    }
    skies[index] = sky;
    lights[index] = light;
    rests[index] = rest;
    bads[index] = bad;
    longest[index] = most;
    GroupMemoryBarrierWithGroupSync();
    for (uint step = COLUMNS / 2u; step > 0u; step >>= 1)
    {
        if (thread.x < step)
        {
            skies[index] += skies[index + step];
            lights[index] += lights[index + step];
            rests[index] += rests[index + step];
            bads[index] += bads[index + step];
            longest[index] = max(longest[index], longest[index + step]);
        }
        GroupMemoryBarrierWithGroupSync();
    }
    if (thread.x == 0u)
    {
        measures.Store4(at + 16u + thread.y * 20u, uint4(skies[index], asuint(lights[index]), asuint(rests[index]), bads[index]));
        measures.Store(at + 32u + thread.y * 20u, asuint(longest[index]));
    }
    if (index == 0u)
    {
        measures.Store2(at, uint2(stamp, moved));
    }
}
"#;

/// The probe's source with its sizes and levels defined.
fn source() -> String {
    format!(
        "#define COLUMNS {COLUMNS}\n#define BANDS {BANDS}\n#define ROWS_PER_BAND {ROWS_PER_BAND}\n#define ROWS {}\n#define CEILING {CEILING:?}f\n{SOURCE}",
        ROWS_PER_BAND * u32::try_from(BANDS).unwrap_or(0)
    )
}

/// The probe's program, compiled once.
///
/// # Errors
///
/// The compiler's words.
fn program() -> Result<&'static [u8], String> {
    static CODE: std::sync::OnceLock<Result<Vec<u8>, String>> = std::sync::OnceLock::new();
    CODE.get_or_init(|| {
        ravana_d3d::compile_hlsl(&source(), "main", "cs_5_1").map_err(|error| error.to_string())
    })
    .as_deref()
    .map_err(Clone::clone)
}

/// What the probe takes on the card, and what each entry of its ring was
/// recorded for.
#[derive(Debug)]
struct Kit {
    /// Its root signature.
    root: ID3D12RootSignature,
    /// Its pipeline.
    pipeline: ID3D12PipelineState,
    /// Its views, three a set, shader-visible.
    heap: ID3D12DescriptorHeap,
    /// The bytes from one view to the next.
    stride: usize,
    /// The ring of entries, which the processor reads.
    measures: Buffer,
    /// The next set of views to write.
    next: u32,
    /// For each entry, the frame it was last recorded for and whether the
    /// upscaler started its history again then.
    noted: [(u64, bool); RING],
}

impl Kit {
    /// What the probe takes on `host`; why not where something was
    /// refused.
    fn make(host: &Host) -> Result<Self, String> {
        let device = host.device();
        let code = program()?;
        let root: ID3D12RootSignature =
            unsafe { device.CreateRootSignature(0, code) }.map_err(|error| error.message())?;
        let description = D3D12_COMPUTE_PIPELINE_STATE_DESC {
            pRootSignature: std::mem::ManuallyDrop::new(Some(root.clone())),
            CS: D3D12_SHADER_BYTECODE {
                pShaderBytecode: code.as_ptr().cast(),
                BytecodeLength: code.len(),
            },
            ..Default::default()
        };
        let made: windows::core::Result<ID3D12PipelineState> =
            unsafe { device.CreateComputePipelineState(&raw const description) };
        drop(std::mem::ManuallyDrop::into_inner(
            description.pRootSignature,
        ));
        let pipeline = made.map_err(|error| error.message())?;
        let heap_description = D3D12_DESCRIPTOR_HEAP_DESC {
            Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
            NumDescriptors: SETS * 3,
            Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
            NodeMask: 0,
        };
        let heap: ID3D12DescriptorHeap =
            unsafe { device.CreateDescriptorHeap(&raw const heap_description) }
                .map_err(|error| error.message())?;
        let stride = usize::try_from(unsafe {
            device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV)
        })
        .unwrap_or(0);
        let bytes = u64::from(ENTRY_BYTES) * u64::try_from(RING).unwrap_or(1);
        let measures = factory::make(host, Kind::Shared, bytes)
            .filter(|buffer| buffer.cpu != 0)
            .ok_or_else(|| String::from("no buffer the processor reads for its measures"))?;
        Ok(Self {
            root,
            pipeline,
            heap,
            stride,
            measures,
            next: 0,
            noted: [(u64::MAX, false); RING],
        })
    }

    /// Writes on `device` the next set of the heap's views: `textures`,
    /// each with the format it is read in, a null view of that format for
    /// none; the table naming them.
    fn views(
        &mut self,
        device: &ID3D12Device,
        textures: [(Option<&ID3D12Resource>, u32); 3],
    ) -> D3D12_GPU_DESCRIPTOR_HANDLE {
        let set = usize::try_from(self.next % SETS).unwrap_or(0);
        self.next = self.next.wrapping_add(1);
        let first = set * 3 * self.stride;
        let cpu = unsafe { self.heap.GetCPUDescriptorHandleForHeapStart() };
        for (place, (texture, format)) in textures.into_iter().enumerate() {
            let view = D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: DXGI_FORMAT(format.cast_signed()),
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
                ptr: cpu.ptr + first + place * self.stride,
            };
            unsafe { device.CreateShaderResourceView(texture, Some(&raw const view), at) };
        }
        let gpu = unsafe { self.heap.GetGPUDescriptorHandleForHeapStart() };
        D3D12_GPU_DESCRIPTOR_HANDLE {
            ptr: gpu.ptr + u64::try_from(first).unwrap_or(0),
        }
    }

    /// The words entry `entry` of the ring holds.
    fn words(&self, entry: usize) -> [u32; WORDS] {
        let mut words = [0_u32; WORDS];
        let start = self.measures.cpu + entry * usize::try_from(ENTRY_BYTES).unwrap_or(0);
        for (index, word) in words.iter_mut().enumerate() {
            let at = std::ptr::with_exposed_provenance::<u32>(start + index * 4);
            *word = unsafe { at.read_volatile() };
        }
        words
    }
}

/// The probe's kit once made, or why it could not be, said once.
static KEPT: Mutex<Option<Result<Kit, String>>> = Mutex::new(None);

/// An input as the probe reads it: the texture and the state the upscaler
/// is told it is in.
pub(crate) type Input<'a> = Option<(&'a ID3D12Resource, u32)>;

/// An input as the probe takes it: the texture, the format it is read in,
/// and its width and height.
type Taken<'a> = (&'a ID3D12Resource, u32, [u32; 2]);

/// Whether the probe reads a texture in `state`, as the upscaler is told
/// it: one holding the state compute programs read, or the common state a
/// laid copy is handed the upscaler in, from which it is read.
const fn readable(state: u32) -> bool {
    state & 0x40 != 0 || state == 0
}

/// The format a colour of `format` is read in: its typed float or
/// normalized format; none for one the probe does not read.
pub(crate) const fn colour_view(format: u32) -> Option<u32> {
    match format {
        1 | 2 => Some(2),
        9 | 10 => Some(10),
        23 | 24 => Some(24),
        26 => Some(26),
        27 | 28 => Some(28),
        87 | 90 => Some(87),
        _ => None,
    }
}

/// The format motion vectors of `format` are read in: their typed float
/// format; none for one the probe does not read.
pub(crate) const fn motion_view(format: u32) -> Option<u32> {
    match format {
        1 | 2 => Some(2),
        9 | 10 => Some(10),
        15 | 16 => Some(16),
        33 | 34 => Some(34),
        _ => None,
    }
}

/// `input` as the probe reads it with the format `view` gives its own:
/// the texture, the format and its width and height, where it is a plain
/// 2D texture in a state the probe reads; none else.
fn taken(input: Input<'_>, view: fn(u32) -> Option<u32>) -> Option<Taken<'_>> {
    let (texture, state) = input?;
    if !readable(state) {
        return None;
    }
    let description = unsafe { texture.GetDesc() };
    if description.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D
        || description.SampleDesc.Count != 1
    {
        return None;
    }
    let format = view(u32::try_from(description.Format.0).ok()?)?;
    let width = u32::try_from(description.Width).ok()?;
    Some((texture, format, [width, description.Height]))
}

/// The extent read of a texture of `size` that holds `wanted`: each side
/// the smaller, at least 1.
fn extent(wanted: [u32; 2], size: [u32; 2]) -> [u32; 2] {
    [wanted[0].min(size[0]).max(1), wanted[1].min(size[1]).max(1)]
}

/// Records into `list` on `host`, with the sky watch on, the probe of
/// `colour`, `depth` and `motion` as the upscaler for `view` reads them,
/// for frame `frame`, the one being made as the game asked the upscaling:
/// none without a colour and a depth it reads; the motion vectors left out
/// where it does not read them. A refusal of what it takes is said once and
/// the probe given up.
pub(crate) fn record(
    host: &Host,
    list: &ID3D12GraphicsCommandList,
    [colour, depth, motion]: [Input<'_>; 3],
    (view, frame): (&View, u64),
) {
    if !sky_watch::on() {
        return;
    }
    let (Some(colour), Some(depth)) = (taken(colour, colour_view), taken(depth, depth_view)) else {
        return;
    };
    let motion = taken(motion, motion_view);
    let mut kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
    let kit = kept.get_or_insert_with(|| {
        Kit::make(host).inspect_err(|error| {
            tracing::warn!(target: "host", %error, "the sky of the picture the game draws is not read at its upscale call (RAVANA_SKY_WATCH)");
        })
    });
    let Ok(kit) = kit.as_mut() else {
        return;
    };
    let entry = usize::try_from(frame % u64::try_from(RING).unwrap_or(1)).unwrap_or(0);
    record_into(
        kit,
        (host.device(), list),
        (colour, depth, motion),
        (view, frame, entry),
    );
}

/// Records into `list` on `device`, into entry `entry` of `kit`'s ring for
/// `frame`, one group of the probe reading `colour` and `depth` within the
/// render's extent of `view` and `motion`, where given, within the extent
/// its vectors cover.
fn record_into(
    kit: &mut Kit,
    (device, list): (&ID3D12Device, &ID3D12GraphicsCommandList),
    (colour, depth, motion): (Taken<'_>, Taken<'_>, Option<Taken<'_>>),
    (view, frame, entry): (&View, u64, usize),
) {
    let drawn = extent(extent(view.render, colour.2), depth.2);
    let moved = motion.map_or([1, 1], |(_, _, size)| extent(view.motion_covers(), size));
    let table = kit.views(
        device,
        [
            (Some(colour.0), colour.1),
            (Some(depth.0), depth.1),
            (
                motion.map(|(texture, _, _)| texture),
                motion.map_or(34, |(_, format, _)| format),
            ),
        ],
    );
    let far = if view.inverted() { 0.0_f32 } else { 1.0 };
    let at = u32::try_from(entry).unwrap_or(0) * ENTRY_BYTES;
    let words = [
        drawn[0],
        drawn[1],
        moved[0],
        moved[1],
        far.to_bits(),
        view.motion[0].to_bits(),
        view.motion[1].to_bits(),
        at,
        stamp(frame),
        u32::from(motion.is_some()),
        0,
        0,
    ];
    unsafe { list.SetDescriptorHeaps(&[Some(kit.heap.clone())]) };
    unsafe { list.SetComputeRootSignature(&kit.root) };
    unsafe { list.SetPipelineState(&kit.pipeline) };
    unsafe { list.SetComputeRoot32BitConstants(0, 12, words.as_ptr().cast(), 0) };
    unsafe { list.SetComputeRootDescriptorTable(1, table) };
    unsafe { list.SetComputeRootUnorderedAccessView(2, kit.measures.gpu) };
    unsafe { list.Dispatch(1, 1, 1) };
    if let Some(noted) = kit.noted.get_mut(entry) {
        *noted = (frame, view.reset);
    }
}

/// The stamp an entry for `frame` holds: its low 32 bits.
fn stamp(frame: u64) -> u32 {
    u32::try_from(frame & 0xFFFF_FFFF).unwrap_or(0)
}

/// The picture the game drew for `frame` as the probe read it, once the
/// card is past it: none where the probe did not run for that frame, or
/// its entry was taken since.
pub(crate) fn drawn(frame: u64) -> Option<Drawn> {
    let kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
    let kit = kept.as_ref()?.as_ref().ok()?;
    let entry = usize::try_from(frame % u64::try_from(RING).unwrap_or(1)).ok()?;
    let &(noted, reset) = kit.noted.get(entry)?;
    if noted != frame {
        return None;
    }
    let words = kit.words(entry);
    (words[0] == stamp(frame)).then(|| drawn_of(&words, reset))
}

/// The picture the probe's `words` hold, the upscaler having started its
/// history again with it where `reset`: the sky's share of the points, its
/// light and the rest's on average, and at its points the motion vectors
/// and colours not finite and the longest motion vector.
#[expect(clippy::cast_precision_loss, reason = "counts are at most 2,304")]
pub(crate) fn drawn_of(words: &[u32; WORDS], reset: bool) -> Drawn {
    let bands = words.get(4..).unwrap_or_default();
    let (mut sky, mut lit, mut others_lit, mut bad, mut most) =
        (0_u32, 0.0_f32, 0.0_f32, 0_u32, 0.0_f32);
    for band in bands.as_chunks::<5>().0 {
        sky += band[0];
        lit += f32::from_bits(band[1]);
        others_lit += f32::from_bits(band[2]);
        bad += band[3];
        most = most.max(f32::from_bits(band[4]));
    }
    let points = COLUMNS * ROWS_PER_BAND * u32::try_from(BANDS).unwrap_or(1);
    let others = points.saturating_sub(sky);
    let mean = |sum: f32, count: u32| if count == 0 { 0.0 } else { sum / count as f32 };
    Drawn {
        side: Side {
            share: sky as f32 / points as f32,
            sky: mean(lit, sky),
            ground: mean(others_lit, others),
        },
        motion_bad: bad & 0xFFFF,
        motion_most: most,
        colour_bad: bad >> 16,
        reset,
    }
}
