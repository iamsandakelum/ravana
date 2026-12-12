//! The lift under the camera's motion on the card, over rooms drawn on the
//! processor as the reflections' tests draw them, with a stand-in for the
//! game's diffuse resolve: each texel's light of the frame before, found
//! where its point lay through the camera's motion by four taps whose
//! distance must agree within a twentieth, blended with this frame's
//! gather as the game blends them, in a space where light over 1 counts by
//! its square root, the frame's own taking one part in as many as the
//! frames held, up to 16, and none held where no tap agrees. With the
//! gather lifted before the stand-in, a room with studs, beams and a
//! window panned and walked past keeps the light the still camera gives it,
//! where the lift after the stand-in left bands; a still camera under the
//! game's jitter keeps the light at each point of the room from frame to
//! frame; a thin post before a far wall takes the light around it, where
//! it kept the game's black; under a canopy the game's light is held
//! while the open street keeps it; and the figures in a car seen from
//! behind it are held under its roof while the ground beside it keeps the
//! sky's light.

use std::ffi::c_void;
use std::mem::ManuallyDrop;

use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMPUTE_PIPELINE_STATE_DESC, D3D12_CPU_DESCRIPTOR_HANDLE,
    D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING, D3D12_DESCRIPTOR_HEAP_DESC,
    D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE, D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
    D3D12_GPU_DESCRIPTOR_HANDLE, D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST,
    D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
    D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATES, D3D12_SHADER_BYTECODE,
    D3D12_SHADER_RESOURCE_VIEW_DESC, D3D12_SHADER_RESOURCE_VIEW_DESC_0,
    D3D12_SRV_DIMENSION_TEXTURE2D, D3D12_TEX2D_SRV, ID3D12DescriptorHeap,
    ID3D12GraphicsCommandList, ID3D12PipelineState, ID3D12Resource, ID3D12RootSignature,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_R32_FLOAT, DXGI_FORMAT_R32_UINT,
    DXGI_FORMAT_R32G32B32A32_FLOAT,
};

use super::passes::{GAME_LENS, Passes, constants, record, steps, trimmed};
use super::rooms::{
    EYE_HEIGHT, Eye, HALF, PICTURE, Room, block, card, dot, drawn, halton, less, luminance, porch,
    whole,
};
use super::scenes::{buffer, described, footprint, open_list, places, release, run, texture};
use super::{
    Amount, CREASES_UNSET, Gloss, OPAQUE_LAYER, Program, Settings, Targets, filled_by, plan,
};
use crate::host::Host;
use crate::output::draw::transition;

/// The stand-in for the game's diffuse resolve.
const RESOLVE: &str = r#"
#define SIGNATURE "DescriptorTable(UAV(u0, numDescriptors = 2), SRV(t0, numDescriptors = 5))"

RWTexture2D<uint> resolved : register(u0);
RWTexture2D<float> held : register(u1);
Texture2D<uint> gathered : register(t0);
Texture2D<uint> before : register(t1);
Texture2D<float> held_before : register(t2);
Texture2D<float4> back : register(t3);
Texture2D<float> away_before : register(t4);

// R9G9B9E5 as a 32-bit integer.
float3 decode_shared(uint packed)
{
    uint3 mantissa = uint3(packed, packed >> 9, packed >> 18) & 511;
    return float3(mantissa) * exp2(float(packed >> 27) - 24.0);
}

uint encode_shared(float3 light)
{
    light = clamp(light, 0.0, 65408.0);
    float top = max(light.r, max(light.g, light.b));
    int exponent = clamp(int(floor(log2(max(top, 1e-9)))) + 16, 0, 31);
    float scale = exp2(float(24 - exponent));
    if (top * scale >= 511.5)
    {
        exponent = min(exponent + 1, 31);
        scale = exp2(float(24 - exponent));
    }
    uint3 mantissa = min(uint3(light * scale + 0.5), 511u);
    return mantissa.r | (mantissa.g << 9) | (mantissa.b << 18) | (uint(exponent) << 27);
}

// Light over 1 by its square root, as the game blends it.
float3 compressed(float3 light)
{
    return light > 1.0 ? sqrt(light) : light;
}

float3 expanded(float3 light)
{
    return light > 1.0 ? light * light : light;
}

// One thread a texel: the light of the frame before where its point lay,
// four taps whose distance agrees within a twentieth, blended with this
// frame's gather, which takes one part in as many as the frames held.
[RootSignature(SIGNATURE)]
[numthreads(8, 8, 1)]
void resolve(uint3 id : SV_DispatchThreadID)
{
    uint2 size;
    resolved.GetDimensions(size.x, size.y);
    if (any(id.xy >= size))
    {
        return;
    }
    float3 now = decode_shared(gathered[id.xy]);
    float4 was = back[id.xy];
    float3 history = 0.0;
    float frames = 0.0;
    if (was.z > 0.0)
    {
        float2 at = was.xy - 0.5;
        int2 corner = int2(floor(at));
        float2 part = at - float2(corner);
        float total = 0.0;
        float3 light = 0.0;
        float counted = 0.0;
        for (int k = 0; k < 4; k++)
        {
            int2 offset = int2(k & 1, k >> 1);
            int2 tap = corner + offset;
            if (any(tap < 0) || any(tap >= int2(size)))
            {
                continue;
            }
            float distance = away_before[tap];
            if (!(distance > 0.0) || abs(distance - was.z) > 0.05 * was.z)
            {
                continue;
            }
            float2 near_by = float2(offset.x == 1 ? part.x : 1.0 - part.x, offset.y == 1 ? part.y : 1.0 - part.y);
            float weight = near_by.x * near_by.y;
            light += weight * decode_shared(before[tap]);
            counted += weight * held_before[tap];
            total += weight;
        }
        if (total > 0.01)
        {
            history = light / total;
            frames = counted / total;
        }
    }
    float n = min(frames + 1.0, 16.0);
    float3 mixed = compressed(now) + (compressed(history) - compressed(now)) * (1.0 - 1.0 / n);
    resolved[id.xy] = encode_shared(expanded(mixed));
    held[id.xy] = n;
}
"#;

/// The views a frame takes, in its block of the heap: the stand-in's two
/// unordered views and five shader views in its table's order, then the
/// gather's unordered view, the depth's shader view, the emitted light's
/// unordered view and a null shader view.
const SLOTS: u32 = 11;

/// A frame's views: the stand-in's light, written.
const RESOLVED: u32 = 0;

/// The gather's light, written by the lift.
const GATHER: u32 = 7;

/// The depth stored, read.
const DEPTH: u32 = 8;

/// The emitted light, written by the keeper's passes.
const EMITTED: u32 = 9;

/// A null 2D shader view.
const NULL_VIEW: u32 = 10;

/// The frames before which the stand-in's history holds nothing.
const WARM: u32 = 20;

/// How the fill light runs in a test's frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Way {
    /// The gather lifted before the stand-in, as the switches have it.
    Gather,
    /// The stand-in's light lifted after it, with the settled hold and the
    /// noise in the read, as before.
    After,
}

/// The settings `way` runs with: the launcher's, the gather lifted and the
/// smooth read, thin parts and open places on, or the lift after the
/// resolve, the settled hold and the noise in the read as before.
fn settings_for(way: Way) -> Settings {
    let launcher = Settings {
        amount: Amount::Estimate(0.8),
        reflected: None,
        haze: 0.0,
        particles: 0.0,
        creases: CREASES_UNSET,
        floor: 0.0,
        own_only: false,
        alpha_too: true,
        gloss: Gloss::UNSET,
        sky_seen: true,
        game_cones: true,
        sky_far: true,
        sky_steady: true,
        cover: false,
        hold_settle: true,
        gather: true,
        smooth: true,
        thin: true,
        open: true,
        split: true,
        roofs: true,
        open_soft: true,
    };
    match way {
        Way::Gather => launcher,
        Way::After => Settings {
            gather: false,
            smooth: false,
            thin: false,
            open: false,
            split: false,
            roofs: false,
            open_soft: false,
            ..launcher
        },
    }
}

/// The stand-in on one device.
struct Resolve {
    /// Its root signature, the one its source declares.
    root: ID3D12RootSignature,
    /// Its pipeline.
    pipeline: ID3D12PipelineState,
}

impl Resolve {
    /// The stand-in compiled and made on `host`.
    fn new(host: &Host) -> Self {
        let code = ravana_d3d::compile_hlsl(RESOLVE, "resolve", "cs_5_1").unwrap();
        let device = host.device();
        let root: ID3D12RootSignature = unsafe { device.CreateRootSignature(0, &code) }.unwrap();
        let description = D3D12_COMPUTE_PIPELINE_STATE_DESC {
            pRootSignature: ManuallyDrop::new(Some(root.clone())),
            CS: D3D12_SHADER_BYTECODE {
                pShaderBytecode: code.as_ptr().cast(),
                BytecodeLength: code.len(),
            },
            ..Default::default()
        };
        let pipeline = unsafe { device.CreateComputePipelineState(&raw const description) };
        drop(ManuallyDrop::into_inner(description.pRootSignature));
        Self {
            root,
            pipeline: pipeline.unwrap(),
        }
    }

    /// Records on `list` the stand-in over the picture, its views the table
    /// at card handle `table`.
    fn record(&self, list: &ID3D12GraphicsCommandList, table: u64) {
        unsafe { list.SetComputeRootSignature(&self.root) };
        unsafe { list.SetPipelineState(&self.pipeline) };
        let handle = D3D12_GPU_DESCRIPTOR_HANDLE { ptr: table };
        unsafe { list.SetComputeRootDescriptorTable(0, handle) };
        unsafe { list.Dispatch(PICTURE[0].div_ceil(8), PICTURE[1].div_ceil(8), 1) };
    }
}

/// A frame of a room drawn on the processor from one eye.
struct Frame {
    /// The eye.
    eye: Eye,
    /// The depth stored at each texel of the picture, 0 on the sky.
    depth: Vec<f32>,
    /// The distance ahead of the eye at each texel, 0 on the sky.
    away: Vec<f32>,
    /// The light sent out at each texel of the half-size picture.
    light: Vec<f32>,
}

impl Frame {
    /// `room` drawn from `eye`.
    fn drawn(room: &Room, eye: Eye) -> Self {
        let (depth, _) = drawn(room, eye, PICTURE);
        let (_, light) = drawn(room, eye, HALF);
        let away = depth
            .iter()
            .map(|&stored| {
                if stored > 0.0 {
                    GAME_LENS.near / stored
                } else {
                    0.0
                }
            })
            .collect();
        Self {
            eye,
            depth,
            away,
            light,
        }
    }

    /// Where `point` lies in this frame's picture, its texels' middles at
    /// half a texel, the picture moved by the eye's jitter, with its
    /// distance ahead of the eye; none behind it.
    fn place_of(&self, point: [f32; 3]) -> Option<[f32; 3]> {
        let [right, up, ahead] = self.eye.axes();
        let [across, down] = Eye::spread();
        let apart = less(point, self.eye.at);
        let depth = dot(apart, ahead);
        if depth <= 1e-4 {
            return None;
        }
        let x = f32::midpoint(dot(apart, right) / depth / across, 1.0) * whole(PICTURE[0])
            - self.eye.jitter[0];
        let y =
            (1.0 - dot(apart, up) / depth / down) / 2.0 * whole(PICTURE[1]) - self.eye.jitter[1];
        Some([x, y, depth])
    }

    /// The point the texel `texel` of the picture shows, none on the sky.
    fn point_at(&self, texel: [u32; 2]) -> Option<[f32; 3]> {
        let at = usize::try_from(texel[1] * PICTURE[0] + texel[0]).unwrap();
        let away = self.away[at];
        (away > 0.0).then(|| {
            let way = self.eye.ray(texel, PICTURE);
            [
                self.eye.at[0] + way[0] * away,
                self.eye.at[1] + way[1] * away,
                self.eye.at[2] + way[2] * away,
            ]
        })
    }

    /// Where each texel's point lay in `before`'s picture, as RGBA32F
    /// words: its place, its distance ahead of that eye, and 0; zeros on
    /// the sky or off that picture.
    fn back_to(&self, before: &Self) -> Vec<u32> {
        let mut words = Vec::new();
        for y in 0..PICTURE[1] {
            for x in 0..PICTURE[0] {
                let place = self
                    .point_at([x, y])
                    .and_then(|point| before.place_of(point))
                    .filter(|place| {
                        place[0] >= 0.0
                            && place[1] >= 0.0
                            && place[0] < whole(PICTURE[0])
                            && place[1] < whole(PICTURE[1])
                    })
                    .unwrap_or([0.0; 3]);
                words.extend([place[0], place[1], place[2], 0.0].map(f32::to_bits));
            }
        }
        words
    }
}

/// The picture's texels as R32 floats' words.
fn float_words(values: &[f32]) -> Vec<u32> {
    values.iter().map(|value| value.to_bits()).collect()
}

/// Grey `level` as R9G9B9E5, exactly for the levels the tests give.
fn shared_grey(level: f32) -> u32 {
    if level <= 0.0 {
        return 0;
    }
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a small exponent"
    )]
    let exponent = (level.log2().floor() + 16.0) as u32;
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a mantissa of nine bits"
    )]
    let mantissa = (level * (24.0 - whole(exponent)).exp2()).round().min(511.0) as u32;
    mantissa | mantissa << 9 | mantissa << 18 | exponent << 27
}

/// The luminance an R9G9B9E5 word holds.
fn shared_luminance(word: u32) -> f32 {
    let scale = (whole(word >> 27) - 24.0).exp2();
    luminance([word, word >> 9, word >> 18].map(|part| whole(part & 511) * scale))
}

/// The heap of `slots` views on `host`.
fn heap_of(host: &Host, slots: u32) -> (ID3D12DescriptorHeap, u64) {
    let description = D3D12_DESCRIPTOR_HEAP_DESC {
        Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
        NumDescriptors: slots,
        Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
        NodeMask: 0,
    };
    let device = host.device();
    let heap: ID3D12DescriptorHeap =
        unsafe { device.CreateDescriptorHeap(&raw const description) }.unwrap();
    let step = u64::from(unsafe {
        device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV)
    });
    (heap, step)
}

/// The views of a run: their heap, a block of [`SLOTS`] a frame.
struct Views {
    /// The heap.
    heap: ID3D12DescriptorHeap,
    /// The bytes between views.
    step: u64,
}

impl Views {
    /// The processor handle of view `slot` of frame `frame`'s block.
    fn cpu(&self, frame: u32, slot: u32) -> D3D12_CPU_DESCRIPTOR_HANDLE {
        let start = unsafe { self.heap.GetCPUDescriptorHandleForHeapStart() };
        let at = u64::from(frame * SLOTS + slot) * self.step;
        D3D12_CPU_DESCRIPTOR_HANDLE {
            ptr: start.ptr + usize::try_from(at).unwrap(),
        }
    }

    /// The card handle of view `slot` of frame `frame`'s block.
    fn gpu(&self, frame: u32, slot: u32) -> u64 {
        let start = unsafe { self.heap.GetGPUDescriptorHandleForHeapStart() };
        start.ptr + u64::from(frame * SLOTS + slot) * self.step
    }

    /// Makes view `slot` of frame `frame`'s block on `host` an unordered
    /// view of `resource`.
    fn unordered(&self, host: &Host, (frame, slot): (u32, u32), resource: &ID3D12Resource) {
        let at = self.cpu(frame, slot);
        unsafe {
            host.device()
                .CreateUnorderedAccessView(resource, None, None, at);
        }
    }

    /// Makes view `slot` of frame `frame`'s block on `host` a 2D shader
    /// view of `resource`, none for a null view of RGBA8.
    fn shader(&self, host: &Host, (frame, slot): (u32, u32), resource: Option<&ID3D12Resource>) {
        let null = D3D12_SHADER_RESOURCE_VIEW_DESC {
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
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
        let described = resource.is_none().then_some(&raw const null);
        let at = self.cpu(frame, slot);
        unsafe {
            host.device()
                .CreateShaderResourceView(resource, described, at);
        }
    }
}

/// Records on `list` the passes of `passes` after `program` over `targets`
/// with `settings` as they stand for it, the grid left as it is where made
/// already, `gridded`; none for a program nothing is asked of after.
fn followed(
    list: &ID3D12GraphicsCommandList,
    passes: &Passes,
    (program, targets): (Program, &Targets),
    settings: &Settings,
    gridded: bool,
) {
    let Ok((share, even)) = plan(program, settings, true) else {
        return;
    };
    let settings = settings.for_program(program);
    let given = constants((share, even), targets, &settings, (GAME_LENS, OPAQUE_LAYER));
    let alone = even > 0.0 || share <= 0.0;
    let planned = steps(
        program,
        targets,
        (alone, filled_by(&settings, OPAQUE_LAYER)),
    );
    let chosen = trimmed(planned, (gridded, settings.splits()));
    record(list, passes, targets, &given, &chosen);
}

/// The targets of a pass over the picture through frame `frame`'s views of
/// `views`: the image at `image`, the depth at [`DEPTH`].
fn over_picture(views: &Views, frame: u32, image: u32) -> Targets {
    Targets {
        image: views.gpu(frame, image),
        depth: views.gpu(frame, DEPTH),
        size: PICTURE,
        layers: 1,
        depth_size: PICTURE,
        origin: None,
        camera: None,
        kept: None,
    }
}

/// The texels of a texture of the picture's size in `state`, taken out on
/// `host` and put back in that state.
fn texels_of(host: &Host, texture: &ID3D12Resource, state: D3D12_RESOURCE_STATES) -> Vec<u32> {
    let description = described(DXGI_FORMAT_R32_UINT, PICTURE, true);
    let (layout, total) = footprint(host, &description);
    let back = buffer(
        host,
        total,
        D3D12_HEAP_TYPE_READBACK,
        D3D12_RESOURCE_STATE_COPY_DEST,
    );
    let (_allocator, list) = open_list(host);
    let out = transition(texture, state, D3D12_RESOURCE_STATE_COPY_SOURCE);
    unsafe { list.ResourceBarrier(&[out]) };
    let [source, destination] = places(texture, &back, layout);
    unsafe { list.CopyTextureRegion(&raw const destination, 0, 0, 0, &raw const source, None) };
    let home = transition(texture, D3D12_RESOURCE_STATE_COPY_SOURCE, state);
    unsafe { list.ResourceBarrier(&[home]) };
    run(host, &list);
    release([source, destination]);
    let mut mapped: *mut c_void = std::ptr::null_mut();
    unsafe { back.Map(0, None, Some(&raw mut mapped)) }.unwrap();
    let pitch = usize::try_from(layout.Footprint.RowPitch).unwrap();
    let width = usize::try_from(PICTURE[0]).unwrap();
    let mut words = Vec::new();
    for row in 0..usize::try_from(PICTURE[1]).unwrap() {
        let start = unsafe { mapped.cast::<u8>().add(row * pitch) };
        let line = unsafe { std::slice::from_raw_parts(start, width * 4) };
        words.extend(
            line.as_chunks::<4>()
                .0
                .iter()
                .map(|&bytes| u32::from_le_bytes(bytes)),
        );
    }
    unsafe { back.Unmap(0, None) };
    words
}

/// A frame's images on the card: the depth stored, the distances of the
/// frame before, where each texel's point lay then, the light sent out and
/// the game's gather.
struct Images {
    /// The depth stored, read.
    depth: ID3D12Resource,
    /// The frame before's distances, read.
    away_before: ID3D12Resource,
    /// Where each texel's point lay in the frame before, read.
    back: ID3D12Resource,
    /// The light sent out, half the picture's size, written by the keeper.
    emitted: ID3D12Resource,
    /// The game's gather, written by the lift.
    gather: ID3D12Resource,
}

impl Images {
    /// The images of frame `number` of `frames` on `host`, the game's gather
    /// leaving `gathered`.
    fn new(host: &Host, (frames, number): (&[Frame], u32), gathered: &[u32]) -> Self {
        let read = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
        let written = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
        let frame = &frames[usize::try_from(number).unwrap()];
        let before = &frames[usize::try_from(number.saturating_sub(1)).unwrap()];
        let back = if number == 0 {
            vec![0_u32; gathered.len() * 4]
        } else {
            frame.back_to(before)
        };
        let float = (DXGI_FORMAT_R32_FLOAT, PICTURE, false);
        let emitted: Vec<u32> = frame
            .light
            .iter()
            .flat_map(|&level| [level, level, level, 1.0].map(f32::to_bits))
            .collect();
        let rgba = DXGI_FORMAT_R32G32B32A32_FLOAT;
        Self {
            depth: texture(host, float, &float_words(&frame.depth), read),
            away_before: texture(host, float, &float_words(&before.away), read),
            back: texture(host, (rgba, PICTURE, false), &back, read),
            emitted: texture(host, (rgba, HALF, true), &emitted, written),
            gather: texture(
                host,
                (DXGI_FORMAT_R32_UINT, PICTURE, true),
                gathered,
                written,
            ),
        }
    }

    /// Makes their views in frame `number`'s block of `views` on `host`,
    /// and the null view.
    fn viewed(&self, host: &Host, views: &Views, number: u32) {
        let block = |slot| (number, slot);
        views.shader(host, block(2), Some(&self.gather));
        views.shader(host, block(5), Some(&self.back));
        views.shader(host, block(6), Some(&self.away_before));
        views.unordered(host, block(GATHER), &self.gather);
        views.shader(host, block(DEPTH), Some(&self.depth));
        views.unordered(host, block(EMITTED), &self.emitted);
        views.shader(host, block(NULL_VIEW), None);
    }
}

/// The light the stand-in leaves, as luminance at each texel, in the last
/// `kept` of `frames` on `host`, run `way` with `settings`, the game's
/// gather leaving `left` everywhere: each frame the gather lifted or not,
/// the stand-in, the lift after it or not, and the keeper's passes over
/// the frame's light, its passes and tiles kept from frame to frame.
fn resolved(
    host: &Host,
    frames: &[Frame],
    (way, settings): (Way, &Settings),
    (left, kept): (f32, usize),
) -> Vec<Vec<f32>> {
    let passes = Passes::new(host).unwrap();
    let resolve = Resolve::new(host);
    let count = u32::try_from(frames.len()).unwrap();
    let (heap, step) = heap_of(host, count * SLOTS);
    let views = Views { heap, step };
    let read = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
    let written = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
    let zeros = vec![0_u32; (PICTURE[0] * PICTURE[1]) as usize];
    let pair = |format| [0, 1].map(|_| texture(host, (format, PICTURE, true), &zeros, read));
    let lights = pair(DXGI_FORMAT_R32_UINT);
    let helds = pair(DXGI_FORMAT_R32_FLOAT);
    let gathered = vec![shared_grey(left); zeros.len()];
    let mut kept_light = Vec::new();
    for number in 0..count {
        let images = Images::new(host, (frames, number), &gathered);
        let (now, then) = (usize::from(number % 2 == 1), usize::from(number % 2 == 0));
        let block = |slot| (number, slot);
        views.unordered(host, block(RESOLVED), &lights[now]);
        views.unordered(host, block(RESOLVED + 1), &helds[now]);
        views.shader(host, block(3), Some(&lights[then]));
        views.shader(host, block(4), Some(&helds[then]));
        images.viewed(host, &views, number);
        let gather = &images.gather;
        let (_allocator, list) = open_list(host);
        unsafe { list.SetDescriptorHeaps(&[Some(views.heap.clone())]) };
        if way == Way::Gather {
            followed(
                &list,
                &passes,
                (Program::Gather, &over_picture(&views, number, GATHER)),
                settings,
                false,
            );
        }
        let into = [
            transition(gather, written, read),
            transition(&lights[now], read, written),
            transition(&helds[now], read, written),
        ];
        unsafe { list.ResourceBarrier(&into) };
        resolve.record(&list, views.gpu(number, RESOLVED));
        if way == Way::After {
            followed(
                &list,
                &passes,
                (Program::Diffuse, &over_picture(&views, number, RESOLVED)),
                settings,
                false,
            );
        }
        let out = [
            transition(&lights[now], written, read),
            transition(&helds[now], written, read),
        ];
        unsafe { list.ResourceBarrier(&out) };
        let keeper = Targets {
            image: views.gpu(number, EMITTED),
            depth: views.gpu(number, NULL_VIEW),
            size: HALF,
            layers: 1,
            depth_size: HALF,
            origin: None,
            camera: None,
            kept: None,
        };
        followed(&list, &passes, (Program::Emitted, &keeper), settings, false);
        run(host, &list);
        if usize::try_from(count - number).unwrap() <= kept {
            let words = texels_of(host, &lights[now], read);
            kept_light.push(words.into_iter().map(shared_luminance).collect());
        }
    }
    kept_light
}

/// The jitter of frame `number`, as the game steps through 16 of Halton's
/// points.
fn jitter(number: u32) -> [f32; 2] {
    let phase = number % 16;
    [halton(phase, 2) - 0.5, halton(phase, 3) - 0.5]
}

/// A room of the house the story starts in, 6 metres wide, 2.6 high and
/// 5.2 deep: a back wall 3 metres ahead of the eye with studs 5 centimetres
/// wide and 15 deep every 45, a ceiling with beams 10 centimetres wide and
/// 20 deep every 60, a floor sending out 0.25 and the rest 0.3, and a
/// window in the back wall between two studs sending out 6.
fn studded_room() -> Room {
    let mut blocks = vec![
        block([-3.0, -0.1, -2.0], [3.0, 0.0, 3.2], 0.25),
        block([-3.0, 2.6, -2.0], [3.0, 2.7, 3.2], 0.3),
        block([-3.0, 0.0, 3.0], [3.0, 2.6, 3.2], 0.3),
        block([-3.1, 0.0, -2.0], [-3.0, 2.6, 3.2], 0.3),
        block([3.0, 0.0, -2.0], [3.1, 2.6, 3.2], 0.3),
        block([-3.0, 0.0, -2.1], [3.0, 2.6, -2.0], 0.3),
        block([0.95, 1.0, 2.98], [1.35, 2.0, 3.0], 6.0),
    ];
    for k in 0..13_u32 {
        let x = 0.45f32.mul_add(whole(k), -2.7);
        blocks.push(block([x, 0.0, 2.85], [x + 0.05, 2.6, 3.0], 0.3));
    }
    for k in 0..5_u32 {
        let z = 0.6f32.mul_add(whole(k), 0.4);
        blocks.push(block([-3.0, 2.4, z], [3.0, 2.6, z + 0.1], 0.3));
    }
    Room {
        blocks,
        sky: 0.0,
        panes: Vec::new(),
    }
}

/// The eyes of a walk past the studded room: [`WARM`] frames standing at
/// the start, then `moving` frames turning a degree a frame from 6 degrees
/// left and stepping 3 centimetres right, looking 8 degrees up, each moved
/// by the game's jitter; or standing at the walk's end throughout, `still`.
fn walk(moving: u32, still: bool) -> Vec<Eye> {
    let end = whole(moving.saturating_sub(1));
    (0..WARM + moving)
        .map(|number| {
            let gone = if still {
                end
            } else {
                whole(number.saturating_sub(WARM))
            };
            Eye {
                jitter: jitter(number),
                ..Eye::new(
                    [0.03f32.mul_add(gone, -0.3), EYE_HEIGHT, 0.0],
                    6.0 - gone,
                    -8.0,
                )
            }
        })
        .collect()
}

/// Whether the texel `at` of a picture whose distances are `away` lies on
/// a flat surface: not on the sky nor the picture's border, and the 3 by 3
/// texels around it within a fiftieth of its distance.
fn on_flat(away: &[f32], at: usize) -> bool {
    let row = usize::try_from(PICTURE[0]).unwrap();
    let [x, y] = [at % row, at / row];
    let middle = away[at];
    let inside = x >= 1 && y >= 1 && x + 1 < row && y + 1 < away.len() / row;
    inside
        && middle > 0.0
        && (0..9).all(|k| {
            let there = at + k % 3 + k / 3 * row - row - 1;
            (away[there] - middle).abs() <= 0.02 * middle
        })
}

/// How far `moved` lies from `still` over a picture whose distances are
/// `away`: the median of each texel's difference over the still light, and
/// of every two texels four apart along a row or a column on one flat
/// surface, the 99th hundredth of the step between them in the logarithm
/// of the moved light over the still, which a band or a block along an edge
/// makes and a light lagging smoothly over the surface does not.
fn apart(moved: &[f32], still: &[f32], away: &[f32]) -> [f32; 2] {
    let mut parts: Vec<f32> = moved
        .iter()
        .zip(still)
        .filter(|(_, still)| **still > 0.01)
        .map(|(moved, still)| (moved - still).abs() / still)
        .collect();
    parts.sort_by(f32::total_cmp);
    let row = usize::try_from(PICTURE[0]).unwrap();
    let ratio =
        |at: usize| (moved[at] > 0.0 && still[at] > 0.01).then(|| (moved[at] / still[at]).ln());
    let mut steps = Vec::new();
    for at in (0..away.len()).filter(|&at| on_flat(away, at)) {
        for there in [at + 4, at + 4 * row] {
            let same_row = there != at + 4 || (at % row) + 4 < row;
            if there >= away.len() || !same_row || !on_flat(away, there) {
                continue;
            }
            if (away[there] - away[at]).abs() > 0.02 * away[at] {
                continue;
            }
            if let (Some(here), Some(near)) = (ratio(at), ratio(there)) {
                steps.push((here - near).abs());
            }
        }
    }
    steps.sort_by(f32::total_cmp);
    [parts[parts.len() / 2], steps[steps.len() * 99 / 100]]
}

/// The light of the studded room after a walk of 24 frames against the
/// light a camera standing at the walk's end gives it, run `way`, as
/// [`apart`] tells it.
fn walked_apart(host: &Host, way: Way) -> [f32; 2] {
    let room = studded_room();
    let settings = settings_for(way);
    let draw = |eyes: Vec<Eye>| -> Vec<Frame> {
        eyes.into_iter()
            .map(|eye| Frame::drawn(&room, eye))
            .collect()
    };
    let moving = draw(walk(24, false));
    let moved = resolved(host, &moving, (way, &settings), (0.0, 1));
    let still = resolved(host, &draw(walk(24, true)), (way, &settings), (0.0, 1));
    let away = &moving[moving.len() - 1].away;
    apart(&moved[0], &still[0], away)
}

/// Walked past, the studded room keeps the light the still camera gives it
/// with no bands: with the gather lifted before the game's resolve, after
/// 24 frames of turning a degree and stepping 3 centimetres a frame, the
/// light at a texel lies within an eighth of the still camera's at the
/// median (0.078 on the card), and between texels four apart on one
/// surface its ratio to the still light steps by at most 0.15 at 99 in a
/// hundred (0.096), where the lift after the resolve, with the settled hold
/// and the noise in the read, steps by at least twice that (0.313, its
/// median 0.135), the bands and blocks along the studs and beams. What is
/// left lies around the window: the tiles hold the light of the frame
/// before, placed where the frame now shows the same place on the screen,
/// so its glow runs a frame's turn along the wall while the camera turns,
/// and the resolve's blend of the frames before then lags it smoothly.
#[test]
#[expect(
    clippy::print_stdout,
    reason = "how far the walk leaves the light is the test's record"
)]
fn a_walk_past_studs_leaves_no_bands() {
    let Some((host, _turn)) = card() else {
        return;
    };
    let gathered = walked_apart(host, Way::Gather);
    let after = walked_apart(host, Way::After);
    println!(
        "walked over still, the median difference and the 99th hundredth step: gather lifted {gathered:.4?}, lifted after {after:.4?}"
    );
    assert!(gathered[0] <= 0.125, "{gathered:?}");
    assert!(gathered[1] <= 0.15, "{gathered:?}");
    assert!(
        after[1] >= 2.0 * gathered[1],
        "{after:?} against {gathered:?}"
    );
}

/// The bilinear mean of `light`, an image of the picture's size, at
/// `place`, its texels' middles at half a texel; none off the picture.
fn light_at(light: &[f32], place: [f32; 3]) -> Option<f32> {
    let [x, y] = [place[0] - 0.5, place[1] - 0.5];
    let [width, height] = PICTURE.map(whole);
    if !(x >= 0.0 && y >= 0.0 && x < width - 1.0 && y < height - 1.0) {
        return None;
    }
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a place checked to lie inside a small image"
    )]
    let corner = [x as usize, y as usize];
    let part = [x - x.floor(), y - y.floor()];
    let row = usize::try_from(PICTURE[0]).unwrap();
    let at = |dx: usize, dy: usize| light[(corner[1] + dy) * row + corner[0] + dx];
    let top = at(0, 0) * (1.0 - part[0]) + at(1, 0) * part[0];
    let bottom = at(0, 1) * (1.0 - part[0]) + at(1, 1) * part[0];
    Some(top * (1.0 - part[1]) + bottom * part[1])
}

/// The points of the studded room a camera at `frame`'s eye, unmoved, sees
/// on whole surfaces: every fourth texel's point whose 3 by 3 texels around
/// it lie within a fiftieth of its distance.
fn whole_points(frame: &Frame) -> Vec<[f32; 3]> {
    let row = usize::try_from(PICTURE[0]).unwrap();
    let mut points = Vec::new();
    for y in (8..PICTURE[1] - 8).step_by(4) {
        for x in (8..PICTURE[0] - 8).step_by(4) {
            let middle = usize::try_from(y).unwrap() * row + usize::try_from(x).unwrap();
            let away = frame.away[middle];
            let flat = (0..9).all(|k| {
                let at = middle + k % 3 + k / 3 * row - row - 1;
                (frame.away[at] - away).abs() <= 0.02 * away
            });
            if away > 0.0 && flat {
                points.extend(frame.point_at([x, y]));
            }
        }
    }
    points
}

/// How far the light at the points of the studded room a still camera sees
/// whole moves from one frame to the next under the game's jitter, run
/// `way`: over the last 16 of 48 frames, each point's largest move over its
/// mean light there, at the 99th hundredth of the points and the most.
fn jittered_moves(host: &Host, way: Way) -> [f32; 2] {
    let room = studded_room();
    let standing = Eye::new([-0.3, EYE_HEIGHT, 0.0], 6.0, -8.0);
    let frames: Vec<Frame> = (0..48)
        .map(|number| {
            let eye = Eye {
                jitter: jitter(number),
                ..standing
            };
            Frame::drawn(&room, eye)
        })
        .collect();
    let light = resolved(host, &frames, (way, &settings_for(way)), (0.0, 17));
    let points = whole_points(&Frame::drawn(&room, standing));
    let mut largest: Vec<f32> = points
        .iter()
        .filter_map(|&point| {
            let seen: Option<Vec<f32>> = (0..17)
                .map(|k| light_at(&light[k], frames[31 + k].place_of(point)?))
                .collect();
            let seen = seen?;
            let mean = seen.iter().sum::<f32>() / 17.0;
            (mean > 0.01).then(|| {
                seen.windows(2)
                    .map(|pair| (pair[1] - pair[0]).abs() / mean)
                    .fold(0.0, f32::max)
            })
        })
        .collect();
    largest.sort_by(f32::total_cmp);
    let count = largest.len();
    [largest[count * 99 / 100], largest[count - 1]]
}

/// Under the game's jitter a still camera keeps the light at each point of
/// the studded room: with the gather lifted, the light at points on whole
/// surfaces, read where each frame's jittered picture shows them, moves
/// from one frame to the next by at most a fiftieth of itself at 99 in a
/// hundred points (0.005 on the card, 0.022 at the most), where the lift
/// after the resolve with the noise in the read moved it by 0.040 (0.164
/// at the most).
#[test]
#[expect(
    clippy::print_stdout,
    reason = "how far the light moves is the test's record"
)]
fn the_jitter_leaves_the_light_still() {
    let Some((host, _turn)) = card() else {
        return;
    };
    let gathered = jittered_moves(host, Way::Gather);
    let after = jittered_moves(host, Way::After);
    println!(
        "largest move a frame over the light, 99th hundredth and most: gather lifted {gathered:.4?}, lifted after {after:.4?}"
    );
    assert!(gathered[0] <= 0.02, "{gathered:?}");
}

/// A post 6 millimetres wide 2 metres ahead of the eye, a texel and a half
/// across the picture between two columns of the grid's points, standing
/// from the floor through the picture before a wall 6 metres ahead, the
/// floor, the wall and a ceiling 2.6 metres up sending out 0.3.
fn post_room() -> Room {
    Room {
        blocks: vec![
            block([-6.0, -0.1, -2.0], [6.0, 0.0, 6.2], 0.3),
            block([-6.0, 2.6, -2.0], [6.0, 2.7, 6.2], 0.3),
            block([-6.0, 0.0, 6.0], [6.0, 2.6, 6.2], 0.3),
            block([-6.1, 0.0, -2.0], [-6.0, 2.6, 6.2], 0.3),
            block([6.0, 0.0, -2.0], [6.1, 2.6, 6.2], 0.3),
            block([-6.0, 0.0, -2.1], [6.0, 2.6, -2.0], 0.3),
            block([0.0, 0.0, 2.0], [0.006, 2.6, 2.006], 0.3),
        ],
        sky: 0.0,
        panes: Vec::new(),
    }
}

/// The mean light of the post's texels and of the wall's beside it, a
/// texel either side of its two columns, over the picture's middle rows,
/// after 20 frames run `way`, the game's gather black.
fn post_and_wall(host: &Host, way: Way) -> [f32; 2] {
    let room = post_room();
    let eye = Eye::new([0.0, EYE_HEIGHT, 0.0], 0.0, 0.0);
    let frames: Vec<Frame> = (0..WARM).map(|_| Frame::drawn(&room, eye)).collect();
    let light = resolved(host, &frames, (way, &settings_for(way)), (0.0, 1));
    let last = light[0].as_slice();
    let row = usize::try_from(PICTURE[0]).unwrap();
    let mean = |columns: &[usize]| {
        let rows = 150..210_usize;
        let count = rows.len() * columns.len();
        rows.flat_map(|y| columns.iter().map(move |&x| last[y * row + x]))
            .sum::<f32>()
            / whole(u32::try_from(count).unwrap())
    };
    for y in 150..210_usize {
        for x in [320, 321] {
            assert!(frames[0].away[y * row + x] < 2.1, "the post at {x},{y}");
        }
    }
    [mean(&[320, 321]), mean(&[318, 323])]
}

/// A thin post before a far wall takes the light around it: with thin parts
/// asked for, the post, which no point of the grid shows, takes at least
/// half the light of the wall beside it (0.229 against 0.229 on the card),
/// where without them it kept the game's black (0.000 against 0.240), and
/// the wall keeps its own.
#[test]
#[expect(clippy::print_stdout, reason = "the post's light is the test's record")]
fn a_thin_post_takes_the_light_around_it() {
    let Some((host, _turn)) = card() else {
        return;
    };
    let [post, wall] = post_and_wall(host, Way::Gather);
    let [post_before, wall_before] = post_and_wall(host, Way::After);
    println!(
        "post and wall: thin parts {post:.4}, {wall:.4}; before {post_before:.4}, {wall_before:.4}"
    );
    assert!(wall > 0.05, "the wall: {wall}");
    assert!(
        post >= 0.5 * wall,
        "the post {post} against the wall {wall}"
    );
    assert!(
        post_before <= 0.05 * wall_before,
        "before: the post {post_before} against the wall {wall_before}"
    );
}

/// The mean light around `point` of the porch in `light`, its 3 by 3
/// texels where `frame` shows it.
fn around(light: &[f32], frame: &Frame, point: [f32; 3]) -> f32 {
    let place = frame.place_of(point).unwrap();
    let row = usize::try_from(PICTURE[0]).unwrap();
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a place inside a small image"
    )]
    let [x, y] = [place[0] as usize, place[1] as usize];
    let total: f32 = (0..9)
        .map(|k| light[(y + k / 3 - 1) * row + x + k % 3 - 1])
        .sum();
    total / 9.0
}

/// Under a canopy the game's light is held while the open street keeps it:
/// seen from the street, the game's gather leaving the sky's light, 8,
/// over an estimate far below a quarter of it, the street keeps at least
/// 0.95 of the 8 with open places (8.0 on the card), and the porch floor
/// under the canopy is held to at most half the street's light (0.89); with
/// the game's light held everywhere, the street is held too (1.45).
#[test]
#[expect(
    clippy::print_stdout,
    reason = "the light under the canopy is the test's record"
)]
fn the_open_street_keeps_the_games_light() {
    let Some((host, _turn)) = card() else {
        return;
    };
    let eye = Eye::new([0.0, EYE_HEIGHT, 2.0], 0.0, 0.0);
    let room = porch();
    let frames: Vec<Frame> = (0..WARM).map(|_| Frame::drawn(&room, eye)).collect();
    let lit = |open: bool| {
        let settings = Settings {
            open,
            ..settings_for(Way::Gather)
        };
        let light = resolved(host, &frames, (Way::Gather, &settings), (8.0, 1));
        let street = around(&light[0], &frames[0], [0.0, 0.0, 8.5]);
        let floor = around(&light[0], &frames[0], [0.0, 0.0, 17.5]);
        [street, floor]
    };
    let [street, floor] = lit(true);
    let [street_held, floor_held] = lit(false);
    println!(
        "street and porch floor: open places {street:.4}, {floor:.4}; held everywhere {street_held:.4}, {floor_held:.4}"
    );
    assert!(street >= 0.95 * 8.0, "the street: {street}");
    assert!(
        floor <= 0.5 * street,
        "the porch floor {floor} against the street {street}"
    );
    assert!(street_held <= 0.5 * 8.0, "the street held: {street_held}");
}

/// The harness's motion is the game's: the back map finds each texel's point
/// where the frame before shows it, the light drawn there the same at 99 in
/// a hundred of the texels the walk keeps in view.
#[test]
fn the_back_map_finds_each_point() {
    let room = studded_room();
    let eyes = walk(24, false);
    let [before, now] = [eyes[29], eyes[30]].map(|eye| Frame::drawn(&room, eye));
    let lights = [eyes[29], eyes[30]].map(|eye| drawn(&room, eye, PICTURE).1);
    let back = now.back_to(&before);
    let row = usize::try_from(PICTURE[0]).unwrap();
    let mut found = [0_u32; 2];
    for (at, place) in back.as_chunks::<4>().0.iter().enumerate() {
        let [x, y, away] = [place[0], place[1], place[2]].map(f32::from_bits);
        if away <= 0.0 {
            continue;
        }
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a place inside the picture"
        )]
        let there = y as usize * row + x as usize;
        let same = (lights[0][there] - lights[1][at]).abs() < 1e-3;
        found[usize::from(!same)] += 1;
    }
    assert!(found[0] >= 99 * found[1], "{found:?}");
}

/// A car on open ground: a floor 0.3 to 0.4 metres up, doors to 0.95
/// metres 1.7 apart, a bonnet and a boot, a roof 1.38 to 1.45 metres up
/// from 1.05 metres behind the front seats' middle to 0.65 before it on
/// three pillars a side, two seats, and in them a passenger and, as `driver`
/// says, a driver, each a torso and a head whose top stands 8 centimetres
/// under the roof; the ground sending out 1, the car 0.1, the figures 0.15
/// and the sky 2.
pub(super) fn car(driver: bool) -> Room {
    let mut blocks = vec![
        block([-40.0, -0.1, -20.0], [40.0, 0.0, 60.0], 1.0),
        block([-0.85, 0.30, -2.2], [0.85, 0.40, 2.2], 0.1),
        block([-0.85, 0.40, -1.2], [-0.78, 0.95, 1.0], 0.1),
        block([0.78, 0.40, -1.2], [0.85, 0.95, 1.0], 0.1),
        block([-0.85, 0.40, 1.0], [0.85, 0.95, 2.2], 0.1),
        block([-0.85, 0.40, -2.2], [0.85, 0.95, -1.2], 0.1),
        block([-0.85, 1.38, -1.05], [0.85, 1.45, 0.65], 0.1),
    ];
    for x in [-0.85_f32, 0.77] {
        for (near, far) in [(0.6_f32, 0.72), (-0.45, -0.37), (-1.1, -0.98)] {
            blocks.push(block([x, 0.95, near], [x + 0.08, 1.38, far], 0.1));
        }
    }
    for side in [-1.0_f32, 1.0] {
        let span = |a: f32, b: f32| ((side * a).min(side * b), (side * a).max(side * b));
        let (seat_low, seat_high) = span(0.6, 0.15);
        blocks.push(block([seat_low, 0.4, -0.35], [seat_high, 1.15, -0.2], 0.1));
        if side < 0.0 && !driver {
            continue;
        }
        let (torso_low, torso_high) = span(0.56, 0.20);
        blocks.push(block(
            [torso_low, 0.55, -0.2],
            [torso_high, 1.02, 0.05],
            0.15,
        ));
        let (head_low, head_high) = span(0.46, 0.30);
        blocks.push(block(
            [head_low, 1.05, -0.15],
            [head_high, 1.30, 0.05],
            0.15,
        ));
    }
    Room {
        blocks,
        sky: 2.0,
        panes: Vec::new(),
    }
}

/// The light of the car's figures and of the open ground beside it, over
/// the sky's light, after 20 frames under the game's jitter seen by a camera
/// following 6 metres behind and 2.3 up, looking 10 degrees down through the
/// rear window under the roof's edge, the game's gather leaving the sky's
/// light, 8, everywhere as with ray tracing off, run with `roofs`: the back
/// of the driver's head, the passenger's shoulders and the ground, each the
/// mean of the 3 by 3 texels where the last frame shows it.
fn figures_lit(host: &Host, roofs: bool) -> [f32; 3] {
    let room = car(true);
    let following = Eye::new([0.0, 2.3, -6.0], 0.0, 10.0);
    let frames: Vec<Frame> = (0..WARM)
        .map(|number| {
            let eye = Eye {
                jitter: jitter(number),
                ..following
            };
            Frame::drawn(&room, eye)
        })
        .collect();
    let settings = Settings {
        roofs,
        ..settings_for(Way::Gather)
    };
    let light = resolved(host, &frames, (Way::Gather, &settings), (8.0, 1));
    let last = &frames[frames.len() - 1];
    [[-0.38, 1.12, -0.15], [0.38, 0.98, -0.2], [1.5, 0.0, 0.0]]
        .map(|point| around(&light[0], last, point) / 8.0)
}

/// The figures in a car take the light of a covered place with ray tracing
/// off: seen by a camera following the car, the game's gather leaving the
/// sky's light everywhere, the back of the driver's head and the
/// passenger's shoulders keep at most half of it with roofs (0.283 and
/// 0.276 on the card), held under the estimate as under any ceiling, where
/// without them the roof, which the picture shows only from above, held
/// nothing over them and they kept the sky's whole light (1.000), as bright
/// as the open ground; the open ground beside the car keeps the sky's light
/// either way.
#[test]
#[expect(
    clippy::print_stdout,
    reason = "the figures' light is the test's record"
)]
fn figures_in_a_car_are_held_under_its_roof() {
    let Some((host, _turn)) = card() else {
        return;
    };
    let [head, shoulders, ground] = figures_lit(host, true);
    let [head_before, shoulders_before, ground_before] = figures_lit(host, false);
    println!(
        "over the sky's light, head, shoulders and ground: roofs {head:.3}, {shoulders:.3}, {ground:.3}; before {head_before:.3}, {shoulders_before:.3}, {ground_before:.3}"
    );
    assert!(head <= 0.5 && shoulders <= 0.5, "{head} {shoulders}");
    assert!(ground >= 0.95, "the ground: {ground}");
    assert!(
        head_before >= 0.95 && shoulders_before >= 0.95,
        "{head_before} {shoulders_before}"
    );
    assert!(ground_before >= 0.95, "the ground before: {ground_before}");
}
