//! A stand-in for the diffuse light the game traces rays for. Without the
//! ray-tracing structures its rays find nothing, and the program that
//! resolves its screen probes' diffuse light then leaves black where no lamp
//! or the sun reaches and, in blocks of tiles, whatever the probes' memory
//! held. Right after that program, the light it wrote is raised to an
//! estimate worked out from the frame itself, and held under a multiple of
//! it, so the light follows the hour, the room and its lamps.
//!
//! The estimate starts from the light visible surfaces send out, which the
//! game keeps for its own screen traces (`CS_CacheScreenSpaceRadiance`): it
//! is averaged over 64 by 36 cells of the picture, and a slow mean of it is
//! kept over the last seconds. Each cell is placed in the room from the
//! scene's depth, and at 160 by 90 points of the picture the cells' light is
//! summed, each cell weighed by how much of the point's surroundings it
//! covers, into a mean and a direction for each colour. Every texel then
//! takes the light of the points around it that lie at its own depth, along
//! its normal from the depth, darker in creases. What is off screen is taken
//! to send out what is on it.
//!
//! `RAVANA_AMBIENT`: unset, the estimate at 0.8 of its light; a number,
//! that share of it; `constant:<level>`, a warm constant at that level;
//! `0` or `off`, the game's own light.
//! `RAVANA_AMBIENT_SHADE=<strength>,<radius in metres>`: the creases, 1 and
//! 0.6 unless set.
//! `RAVANA_AMBIENT_AIR=<multiple>`: without rays the probes light the air of
//! a room with the sky's light too, a brown veil indoors at sunset; set, what
//! the air scatters is held under that multiple of the light around.

use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Once, OnceLock};
use std::time::Instant;

use windows::Win32::Graphics::Direct3D12::{
    D3D12_BARRIER_ACCESS, D3D12_BARRIER_ACCESS_COMMON, D3D12_BARRIER_ACCESS_SHADER_RESOURCE,
    D3D12_BARRIER_ACCESS_UNORDERED_ACCESS, D3D12_BARRIER_SYNC_ALL,
    D3D12_BARRIER_SYNC_COMPUTE_SHADING, D3D12_COMPUTE_PIPELINE_STATE_DESC, D3D12_HEAP_FLAG_NONE,
    D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
    D3D12_RESOURCE_STATE_COMMON, D3D12_SHADER_BYTECODE, ID3D12Device, ID3D12GraphicsCommandList7,
    ID3D12PipelineState, ID3D12Resource, ID3D12RootSignature,
};

/// The game's programs the stand-in follows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Role {
    /// Keeps the light visible surfaces send out
    /// (`CS_CacheScreenSpaceRadiance`).
    Radiance,
    /// Resolves the screen probes' diffuse light
    /// (`CS_ScreenProbes_TemporalResolve`).
    Resolve,
    /// Adds the lamps' light to what the air scatters
    /// (`CS_AccumulateLocalLightInscatteringVolume`).
    Air,
}

impl Role {
    /// The root parameter and the dword in its table of the view the
    /// stand-in works on after the program.
    pub(crate) const fn image(self) -> (usize, u64) {
        match self {
            Self::Radiance => (1, 16),
            Self::Resolve => (1, 176),
            Self::Air => (1, 32),
        }
    }

    /// The numeric class of the view the stand-in works on
    /// ([`crate::group::class_of`]): 0 for float, 1 for unsigned integers.
    /// A view of another class is left alone, as the passes would read it
    /// as the wrong kind of view.
    pub(crate) const fn class(self) -> u32 {
        match self {
            Self::Radiance | Self::Air => 0,
            Self::Resolve => 1,
        }
    }

    /// Its index among the roles, for what is said once each.
    const fn index(self) -> usize {
        match self {
            Self::Radiance => 0,
            Self::Resolve => 1,
            Self::Air => 2,
        }
    }
}

/// The root parameter and the dword in its table where the resolve reads
/// the scene's depth.
pub(crate) const DEPTH: (usize, u64) = (0, 464);

/// The views a pass of the stand-in works on: the image's group of views by
/// its first heap index and its width, height and slices; and for the
/// resolve, the scene's depth the same way.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Views {
    /// The image the program wrote.
    pub(crate) image: (u32, [u32; 3]),
    /// The scene's depth, when the program reads it.
    pub(crate) depth: Option<(u32, [u32; 2])>,
}

/// What `RAVANA_AMBIENT` asks for.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Setting {
    /// The game's own light.
    Off,
    /// The estimate, at this share of its light.
    Estimate(f32),
    /// A warm constant at this level.
    Constant(f32),
}

/// The estimate's share unless `RAVANA_AMBIENT` says otherwise.
const DEFAULT_SHARE: f32 = 0.8;

/// The creases' strength and radius in metres unless
/// `RAVANA_AMBIENT_SHADE` says otherwise.
const DEFAULT_SHADE: [f32; 2] = [1.0, 0.6];

/// The game's near plane, in metres: its depth is reversed and without a
/// far plane, so a texel's distance is this over its depth.
const NEAR: f32 = 0.1;

/// The tangent of half the game's vertical field of view.
const TAN_HALF: f32 = 0.45;

/// How much of a frame's mean the slow mean takes each frame.
const FOLLOW: f32 = 0.04;

/// The most and the least the light the game's program left keeps, as
/// multiples of the estimate.
const KEPT_BETWEEN: [f32; 2] = [4.0, 1.0];

/// Cells across and down the picture, and points.
const CELLS: [u32; 2] = [64, 36];

/// Points across and down the picture.
const POINTS: [u32; 2] = [160, 90];

/// Bytes of the cells' buffer: each cell's light, the slow mean, and each
/// cell's place.
const CELL_BYTES: u64 = (2 * 64 * 36 + 1) * 16;

/// Bytes of the points' buffer: three a point, a colour's mean and
/// direction each.
const POINT_BYTES: u64 = 160 * 90 * 3 * 16;

/// The root constants the passes take.
const CONSTANTS: usize = 18;

/// The passes. Each entry point is compiled with its part defined.
const PROGRAM: &str = r#"
#define RS "RootConstants(num32BitConstants=18, b0), DescriptorTable(UAV(u0, space=0, numDescriptors=unbounded, flags=DESCRIPTORS_VOLATILE)), DescriptorTable(UAV(u0, space=1, numDescriptors=unbounded, flags=DESCRIPTORS_VOLATILE)), DescriptorTable(UAV(u0, space=2, numDescriptors=unbounded, flags=DESCRIPTORS_VOLATILE)), DescriptorTable(SRV(t0, space=0, numDescriptors=unbounded, flags=DESCRIPTORS_VOLATILE)), UAV(u0, space=3), UAV(u1, space=3)"
#define CX 64
#define CY 36
#define CELLS (CX * CY)
#define PX 160
#define PY 90

cbuffer Set : register(b0) {
    uint image;
    uint depth_view;
    uint depth_width;
    uint depth_height;
    uint image_width;
    uint image_height;
    uint image_slices;
    float share;
    float warm;
    float crease;
    float reach;
    float near_plane;
    float tan_half;
    float follow;
    float most;
    float least;
    float air;
    uint has_depth;
};

RWTexture2DArray<float4> colours[] : register(u0, space0);
RWTexture2DArray<uint> packed[] : register(u0, space1);
RWTexture3D<float4> volumes[] : register(u0, space2);
Texture2DArray<float> depths[] : register(t0, space0);
RWStructuredBuffer<float4> cells : register(u0, space3);
RWStructuredBuffer<float4> points : register(u1, space3);

static const float3 LUMA = float3(0.2126, 0.7152, 0.0722);
static const float3 WARM = float3(1.0, 0.98, 0.94);

float3 finite(float3 c) {
    return any(isnan(c)) || any(isinf(c)) ? float3(0.0, 0.0, 0.0) : c;
}

float3 seen(int2 p) {
    float2 size = float2(depth_width, depth_height);
    p = clamp(p, int2(0, 0), int2(depth_width, depth_height) - 1);
    float d = depths[depth_view].Load(int4(p, 0, 0));
    float z = min(near_plane / max(d, 1e-7), 1000.0);
    float2 ndc = (float2(p) + 0.5) / size * 2.0 - 1.0;
    return float3(ndc.x * tan_half * size.x / size.y * z, -ndc.y * tan_half * z, z);
}

#ifdef KEEP
[RootSignature(RS)]
[numthreads(8, 4, 1)]
void keep(uint3 at : SV_DispatchThreadID) {
    float2 step = float2(image_width, image_height) / float2(CX, CY);
    float3 sum = 0.0;
    for (uint y = 0; y < 5; y++) {
        for (uint x = 0; x < 5; x++) {
            uint2 p = uint2((float2(at.xy) + (float2(x, y) + 0.5) / 5.0) * step);
            float3 c = finite(max(colours[image][uint3(p, 0)].rgb, 0.0));
            sum += c / max(1.0, dot(c, LUMA) / 20.0);
        }
    }
    cells[at.y * CX + at.x] = float4(sum / 25.0, 1.0);
}

[RootSignature(RS)]
[numthreads(1, 1, 1)]
void mean() {
    float3 sum = 0.0;
    for (uint i = 0; i < CELLS; i++) {
        sum += cells[i].rgb;
    }
    float4 was = cells[CELLS];
    float3 now = sum / CELLS;
    cells[CELLS] = float4(was.a > 0.0 ? lerp(was.rgb, now, follow) : now, 1.0);
}
#endif

#ifdef PLACE
[RootSignature(RS)]
[numthreads(8, 4, 1)]
void place(uint3 at : SV_DispatchThreadID) {
    float2 size = float2(depth_width, depth_height);
    float3 p = seen(int2((float2(at.xy) + 0.5) * size / float2(CX, CY)));
    cells[CELLS + 1 + at.y * CX + at.x] = float4(p, p.z * p.z);
}
#endif

#ifdef GATHER
[RootSignature(RS)]
[numthreads(8, 2, 1)]
void gather(uint3 at : SV_DispatchThreadID) {
    float2 size = float2(depth_width, depth_height);
    float3 p = seen(int2((float2(at.xy) + 0.5) * size / float2(PX, PY)));
    float spread = 0.25 + 0.0025 * p.z * p.z;
    float total = 0.0;
    float3 toward = 0.0;
    float3 light = 0.0;
    float3 red = 0.0;
    float3 green = 0.0;
    float3 blue = 0.0;
    for (uint i = 0; i < CELLS; i++) {
        float4 cell = cells[CELLS + 1 + i];
        float3 sent = cells[i].rgb;
        float3 d = cell.xyz - p;
        float dd = dot(d, d);
        float w = cell.w / (dd + spread);
        float3 dir = d * rsqrt(dd + 0.25 * spread);
        total += w;
        toward += w * dir;
        light += w * sent;
        red += w * sent.r * dir;
        green += w * sent.g * dir;
        blue += w * sent.b * dir;
    }
    total = max(total, 1e-6);
    light /= total;
    toward /= total;
    uint at0 = (at.y * PX + at.x) * 3;
    points[at0] = float4(red / total - light.r * toward, light.r);
    points[at0 + 1] = float4(green / total - light.g * toward, light.g);
    points[at0 + 2] = float4(blue / total - light.b * toward, light.b);
}
#endif

#ifdef RAISE
float3 unpack(uint v) {
    return float3(v & 511, (v >> 9) & 511, (v >> 18) & 511) * exp2(float(v >> 27) - 24.0);
}

uint pack(float3 c) {
    c = clamp(c, 0.0, 65408.0);
    float top = max(c.r, max(c.g, c.b));
    int e = clamp(int(floor(log2(max(top, 1e-9)))) + 16, 0, 31);
    float scale = exp2(float(24 - e));
    if (top * scale >= 511.5) {
        e = min(e + 1, 31);
        scale = exp2(float(24 - e));
    }
    uint3 m = min(uint3(c * scale + 0.5), 511u);
    return m.r | (m.g << 9) | (m.b << 18) | (uint(e) << 27);
}

float3 normal_at(int2 p, float3 c) {
    float3 l = seen(p + int2(-1, 0));
    float3 r = seen(p + int2(1, 0));
    float3 u = seen(p + int2(0, -1));
    float3 d = seen(p + int2(0, 1));
    float3 dx = abs(l.z - c.z) < abs(r.z - c.z) ? c - l : r - c;
    float3 dy = abs(u.z - c.z) < abs(d.z - c.z) ? c - u : d - c;
    float3 n = normalize(cross(dy, dx) + float3(0.0, 0.0, -1e-9));
    return dot(n, c) > 0.0 ? -n : n;
}

float openness(int2 p, float3 c, float3 n, float noise) {
    float px = min(reach * float(depth_height) / (2.0 * tan_half * c.z), 128.0);
    if (crease <= 0.0 || px < 1.5 || c.z >= 400.0) {
        return 1.0;
    }
    float sum = 0.0;
    for (int i = 0; i < 12; i++) {
        float a = i * 2.399963 + noise * 6.2831853;
        float2 o = float2(cos(a), sin(a)) * (sqrt((i + 0.5) / 12.0) * px);
        float3 v = seen(p + int2(round(o))) - c;
        float vv = dot(v, v);
        float over = dot(v, n) - 0.004 * c.z - 0.005;
        sum += max(over, 0.0) * rsqrt(vv + 1e-6) * saturate(1.0 - vv / (reach * reach));
    }
    return saturate(1.0 - crease * 2.0 * sum / 12.0);
}

[RootSignature(RS)]
[numthreads(8, 8, 1)]
void raise(uint3 at : SV_DispatchThreadID) {
    if (at.x >= image_width || at.y >= image_height) {
        return;
    }
    uint3 texel = uint3(at.xy, 0);
    float2 size = float2(depth_width, depth_height);
    int2 p = int2((float2(at.xy) + 0.5) * size / float2(image_width, image_height));
    float noise = frac(52.9829189 * frac(dot(float2(p), float2(0.06711056, 0.00583715))));
    if (warm > 0.0) {
        float open = 1.0;
        if (has_depth != 0) {
            float3 c = seen(p);
            open = openness(p, c, normal_at(p, c), noise);
        }
        packed[image][texel] = pack(WARM * warm * open);
        return;
    }
    float3 c = seen(p);
    float3 n = normal_at(p, c);
    float open = openness(p, c, n, noise);
    float2 g = (float2(p) + 0.5) / size * float2(PX, PY) - 0.5 + (noise - 0.5) * 0.5;
    int2 g0 = int2(floor(g));
    float2 f = g - float2(g0);
    float4 sr = 0.0;
    float4 sg = 0.0;
    float4 sb = 0.0;
    float sum = 0.0;
    for (int k = 0; k < 4; k++) {
        int2 q = clamp(g0 + int2(k & 1, k >> 1), int2(0, 0), int2(PX, PY) - 1);
        float z = seen(int2((float2(q) + 0.5) * size / float2(PX, PY))).z;
        float2 b = float2((k & 1) ? f.x : 1.0 - f.x, (k >> 1) ? f.y : 1.0 - f.y);
        float w = (b.x * b.y + 1e-3) / (0.02 + abs(z - c.z) / c.z);
        uint at0 = (q.y * PX + q.x) * 3;
        sr += w * points[at0];
        sg += w * points[at0 + 1];
        sb += w * points[at0 + 2];
        sum += w;
    }
    float3 around = float3(sr.w, sg.w, sb.w) / sum;
    float3 found = around + 1.2 * float3(dot(sr.xyz, n), dot(sg.xyz, n), dot(sb.xyz, n)) / sum;
    found = clamp(found, 0.2 * around, 2.5 * around);
    found = finite(max(lerp(found, cells[CELLS].rgb, 0.2) * share * open, 0.0));
    float3 was = finite(max(unpack(packed[image][texel]), 0.0));
    if (was.g < 0.5 * min(was.r, was.b) && max(was.r, was.b) > 0.02) {
        was = 0.0;
    }
    if (was.b > 2.5 * was.g && was.b > was.r && was.b > 0.02) {
        was = 0.0;
    }
    float top = max(dot(found, LUMA) * most, 1e-6);
    was *= min(1.0, top / max(dot(was, LUMA), 1e-6));
    packed[image][texel] = pack(max(was, found * least));
}
#endif

#ifdef AIR
[RootSignature(RS)]
[numthreads(8, 8, 2)]
void bound_air(uint3 at : SV_DispatchThreadID) {
    if (at.x >= image_width || at.y >= image_height || at.z >= image_slices) {
        return;
    }
    uint2 q = min(uint2((float2(at.xy) + 0.5) / float2(image_width, image_height) * float2(PX, PY)), uint2(PX - 1, PY - 1));
    uint at0 = (q.y * PX + q.x) * 3;
    float3 there = float3(points[at0].w, points[at0 + 1].w, points[at0 + 2].w);
    float far = float(at.z) / float(image_slices);
    float cap = air * lerp(dot(cells[CELLS].rgb, LUMA), dot(there, LUMA), far);
    float4 c = volumes[image][at];
    float has = dot(c.rgb, LUMA);
    if (has > cap) {
        volumes[image][at] = float4(c.rgb * (cap / has), c.a);
    }
}
#endif
"#;

/// The passes, by their part and entry point.
const ENTRIES: [(&str, &str); 6] = [
    ("KEEP", "keep"),
    ("KEEP", "mean"),
    ("PLACE", "place"),
    ("GATHER", "gather"),
    ("RAISE", "raise"),
    ("AIR", "bound_air"),
];

/// The passes' root signature, pipelines in [`ENTRIES`] order, and the
/// buffers of cells and points.
#[derive(Debug)]
struct Pass {
    /// The root signature all of them share.
    root: ID3D12RootSignature,
    /// Their pipelines.
    pipelines: [ID3D12PipelineState; 6],
    /// The cells' light, the slow mean, and the cells' places.
    cells: ID3D12Resource,
    /// The points' light.
    points: ID3D12Resource,
}

unsafe impl Send for Pass {}

unsafe impl Sync for Pass {}

/// The passes, once made; `None` when the card refuses them.
static PASS: OnceLock<Option<Pass>> = OnceLock::new();

/// Whether a frame's light was kept, and its points gathered: until then
/// the estimate has nothing to go on.
static READY: [AtomicBool; 2] = [const { AtomicBool::new(false) }; 2];

/// Whether each role's first stand-in was logged.
static SAID: [AtomicBool; 3] = [const { AtomicBool::new(false) }; 3];

/// What `set` asks for: unset, the estimate at [`DEFAULT_SHARE`].
fn parse(set: Option<&str>) -> Setting {
    let Some(set) = set.map(str::trim) else {
        return Setting::Estimate(DEFAULT_SHARE);
    };
    if set == "off" {
        return Setting::Off;
    }
    let number = |text: &str| {
        text.trim()
            .parse::<f32>()
            .ok()
            .filter(|value| value.is_finite() && *value >= 0.0)
    };
    let setting = match set.strip_prefix("constant:") {
        Some(level) => number(level).map(Setting::Constant),
        None => number(set).map(Setting::Estimate),
    };
    match setting {
        Some(Setting::Constant(level) | Setting::Estimate(level)) if level <= 0.0 => Setting::Off,
        Some(setting) => setting,
        None => Setting::Estimate(DEFAULT_SHARE),
    }
}

/// What `RAVANA_AMBIENT` asks for.
fn setting() -> Setting {
    static SETTING: OnceLock<Setting> = OnceLock::new();
    *SETTING.get_or_init(|| parse(std::env::var("RAVANA_AMBIENT").ok().as_deref()))
}

/// The creases' strength and radius, from `RAVANA_AMBIENT_SHADE`.
fn shade() -> [f32; 2] {
    static SHADE: OnceLock<[f32; 2]> = OnceLock::new();
    *SHADE.get_or_init(|| {
        let mut shade = DEFAULT_SHADE;
        let set = std::env::var("RAVANA_AMBIENT_SHADE").unwrap_or_default();
        for (value, part) in shade.iter_mut().zip(set.split(',')) {
            if let Some(parsed) = part
                .trim()
                .parse::<f32>()
                .ok()
                .filter(|parsed| parsed.is_finite() && *parsed >= 0.0)
            {
                *value = parsed;
            }
        }
        shade
    })
}

/// The most the air scatters, as a multiple of the light around, from
/// `RAVANA_AMBIENT_AIR`; 0 leaves it the game's.
fn air() -> f32 {
    static AIR: OnceLock<f32> = OnceLock::new();
    *AIR.get_or_init(|| {
        std::env::var("RAVANA_AMBIENT_AIR")
            .ok()
            .and_then(|set| set.trim().parse::<f32>().ok())
            .filter(|multiple| multiple.is_finite() && *multiple > 0.0)
            .unwrap_or(0.0)
    })
}

/// The part the program of `digest` plays for the stand-in, when it is on
/// and the program is one it follows: the resolve always, the others only
/// for the estimate, and the air's only when `RAVANA_AMBIENT_AIR` is set.
pub(crate) fn role(digest: &[u8; 16]) -> Option<Role> {
    let setting = setting();
    if setting == Setting::Off {
        return None;
    }
    let name = crate::pipeline::program_name(digest)?;
    let role = if name.contains("CS_ScreenProbes_TemporalResolve") {
        Role::Resolve
    } else if name.contains("CS_CacheScreenSpaceRadiance") {
        Role::Radiance
    } else if name.contains("CS_AccumulateLocalLightInscatteringVolume") {
        Role::Air
    } else {
        return None;
    };
    let estimate = matches!(setting, Setting::Estimate(_));
    match role {
        Role::Resolve => Some(role),
        Role::Radiance => estimate.then_some(role),
        Role::Air => (estimate && air() > 0.0).then_some(role),
    }
}

/// A buffer of `bytes` shaders write, on `device`.
fn buffer(device: &ID3D12Device, bytes: u64) -> Option<ID3D12Resource> {
    let heap = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_DEFAULT,
        ..Default::default()
    };
    let desc = crate::arena::buffer_desc(bytes, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS);
    let mut resource: Option<ID3D12Resource> = None;
    unsafe {
        device.CreateCommittedResource(
            &raw const heap,
            D3D12_HEAP_FLAG_NONE,
            &raw const desc,
            D3D12_RESOURCE_STATE_COMMON,
            None,
            &raw mut resource,
        )
    }
    .ok()?;
    resource
}

/// The pipeline of `code` under `root` on `device`.
fn pipeline(
    device: &ID3D12Device,
    root: &ID3D12RootSignature,
    code: &[u8],
) -> windows::core::Result<ID3D12PipelineState> {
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
    made
}

/// Compiles and makes the passes and their buffers.
fn build() -> Option<Pass> {
    let started = Instant::now();
    let device = crate::host::host()?.device().clone();
    let mut codes = Vec::with_capacity(ENTRIES.len());
    for (part, entry) in ENTRIES {
        let source = format!("#define {part}\n{PROGRAM}");
        let code = ravana_d3d::compile_hlsl(&source, entry, "cs_5_1")
            .inspect_err(|error| tracing::warn!(target: "d3d12", %error, entry, "no stand-in for the diffuse light"))
            .ok()?;
        codes.push(code);
    }
    let root: ID3D12RootSignature = unsafe { device.CreateRootSignature(0, codes.first()?) }
        .inspect_err(
            |error| tracing::warn!(target: "d3d12", %error, "no stand-in for the diffuse light"),
        )
        .ok()?;
    let mut made = Vec::with_capacity(codes.len());
    for code in &codes {
        made.push(
            pipeline(&device, &root, code)
                .inspect_err(|error| tracing::warn!(target: "d3d12", %error, "no stand-in for the diffuse light"))
                .ok()?,
        );
    }
    let pipelines: [ID3D12PipelineState; 6] = made.try_into().ok()?;
    let cells = buffer(&device, CELL_BYTES)?;
    let points = buffer(&device, POINT_BYTES)?;
    let ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    tracing::info!(target: "d3d12", setting = ?setting(), shade = ?shade(), air = air(), ms, "the stand-in for the diffuse light the game traces rays for is ready");
    Some(Pass {
        root,
        pipelines,
        cells,
        points,
    })
}

/// The passes once a thread of Ravana's has made them, started at the first
/// call: made on the game's list thread, their compiles and the driver's
/// builds would hold up its frame.
fn pass() -> Option<&'static Pass> {
    static ASKED: Once = Once::new();
    ASKED.call_once(|| {
        let spawned = std::thread::Builder::new()
            .name(String::from("ravana-ambient"))
            .spawn(|| {
                PASS.get_or_init(build);
            });
        if let Err(error) = spawned {
            tracing::warn!(target: "d3d12", %error, "no thread to make the stand-in for the diffuse light");
            let _ = PASS.set(None);
        }
    });
    PASS.get()?.as_ref()
}

/// The shared-exponent colour `rgb` as the 32-bit word R9G9B9E5 keeps it.
#[cfg(test)]
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the exponent and mantissas are clamped to their fields first"
)]
fn pack(rgb: [f32; 3]) -> u32 {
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

/// One global barrier in `list` from `before` to `after`, each a sync and
/// an access.
fn barrier(
    list: &ID3D12GraphicsCommandList7,
    before: (
        windows::Win32::Graphics::Direct3D12::D3D12_BARRIER_SYNC,
        D3D12_BARRIER_ACCESS,
    ),
    after: (
        windows::Win32::Graphics::Direct3D12::D3D12_BARRIER_SYNC,
        D3D12_BARRIER_ACCESS,
    ),
) {
    crate::barrier::global(list, (before.0, after.0), (before.1, after.1));
}

/// The root constants of a pass over `views` at `share` of the estimate or
/// a constant `warm`.
fn constants(views: Views, share: f32, warm: f32) -> [u32; CONSTANTS] {
    let (image, [width, height, slices]) = views.image;
    let (depth, [depth_width, depth_height]) = views.depth.unwrap_or((0, [1, 1]));
    let [crease, reach] = shade();
    let [most, least] = KEPT_BETWEEN;
    [
        image,
        depth,
        depth_width,
        depth_height,
        width,
        height,
        slices,
        share.to_bits(),
        warm.to_bits(),
        crease.to_bits(),
        reach.to_bits(),
        NEAR.to_bits(),
        TAN_HALF.to_bits(),
        FOLLOW.to_bits(),
        most.to_bits(),
        least.to_bits(),
        air().to_bits(),
        u32::from(views.depth.is_some()),
    ]
}

/// Passes to run, as indexes into [`ENTRIES`] with their groups, and the
/// share of the estimate and the constant they run at.
type Plan = (Vec<(usize, [u32; 3])>, f32, f32);

/// The passes to run after the program of `role`, when the stand-in has
/// what it needs.
fn plan(role: Role, views: Views) -> Option<Plan> {
    let (_, [width, height, slices]) = views.image;
    let over_image = [width.div_ceil(8), height.div_ceil(8), 1];
    let cells = [CELLS[0] / 8, CELLS[1] / 4, 1];
    let points = [POINTS[0] / 8, POINTS[1] / 2, 1];
    let [kept, gathered] = READY.each_ref().map(|ready| ready.load(Ordering::Relaxed));
    match (role, setting()) {
        (Role::Resolve, Setting::Constant(level)) => Some((vec![(4, over_image)], 0.0, level)),
        (Role::Resolve, Setting::Estimate(share)) if kept && views.depth.is_some() => {
            Some((vec![(2, cells), (3, points), (4, over_image)], share, 0.0))
        }
        (Role::Resolve, Setting::Estimate(share)) => Some((vec![(4, over_image)], 0.0, share)),
        (Role::Radiance, Setting::Estimate(share)) => {
            Some((vec![(0, cells), (1, [1, 1, 1])], share, 0.0))
        }
        (Role::Air, Setting::Estimate(share)) if kept && gathered => Some((
            vec![(
                5,
                [width.div_ceil(8), height.div_ceil(8), slices.div_ceil(2)],
            )],
            share,
            0.0,
        )),
        _ => None,
    }
}

/// Records into `list`, whose view heap is set, the stand-in's passes after
/// the game's program of `role` over `views`, its writes done first; whether
/// anything was recorded, which leaves the compute state to be set again.
pub(crate) fn record(list: &ID3D12GraphicsCommandList7, role: Role, views: Views) -> bool {
    let Some((passes, share, warm)) = plan(role, views) else {
        return false;
    };
    let (Some(pass), Some(heap)) = (pass(), crate::title::title().views()) else {
        return false;
    };
    if !SAID[role.index()].swap(true, Ordering::Relaxed) {
        tracing::info!(target: "d3d12", ?role, ?views, share, warm, "the stand-in for the diffuse light follows a program of the game");
    }
    let words = constants(views, share, warm);
    let start = unsafe { heap.heap().GetGPUDescriptorHandleForHeapStart() };
    let unordered = D3D12_BARRIER_ACCESS_UNORDERED_ACCESS;
    let reads = D3D12_BARRIER_ACCESS(
        D3D12_BARRIER_ACCESS_UNORDERED_ACCESS.0 | D3D12_BARRIER_ACCESS_SHADER_RESOURCE.0,
    );
    barrier(
        list,
        (D3D12_BARRIER_SYNC_ALL, unordered),
        (D3D12_BARRIER_SYNC_COMPUTE_SHADING, reads),
    );
    let count = u32::try_from(words.len()).unwrap_or(0);
    let cells = unsafe { pass.cells.GetGPUVirtualAddress() };
    let points = unsafe { pass.points.GetGPUVirtualAddress() };
    unsafe { list.SetComputeRootSignature(&pass.root) };
    unsafe { list.SetComputeRoot32BitConstants(0, count, words.as_ptr().cast(), 0) };
    for table in 1..=4 {
        unsafe { list.SetComputeRootDescriptorTable(table, start) };
    }
    unsafe { list.SetComputeRootUnorderedAccessView(5, cells) };
    unsafe { list.SetComputeRootUnorderedAccessView(6, points) };
    for (index, (entry, [x, y, z])) in passes.iter().enumerate() {
        let Some(pipeline) = pass.pipelines.get(*entry) else {
            continue;
        };
        if index > 0 {
            barrier(
                list,
                (D3D12_BARRIER_SYNC_COMPUTE_SHADING, unordered),
                (D3D12_BARRIER_SYNC_COMPUTE_SHADING, reads),
            );
        }
        unsafe { list.SetPipelineState(pipeline) };
        unsafe { list.Dispatch(*x, *y, *z) };
    }
    barrier(
        list,
        (D3D12_BARRIER_SYNC_COMPUTE_SHADING, unordered),
        (D3D12_BARRIER_SYNC_ALL, D3D12_BARRIER_ACCESS_COMMON),
    );
    match role {
        Role::Radiance => READY[0].store(true, Ordering::Relaxed),
        Role::Resolve if passes.len() > 1 => READY[1].store(true, Ordering::Relaxed),
        Role::Resolve | Role::Air => {}
    }
    true
}

#[cfg(test)]
mod tests {
    use super::{ENTRIES, PROGRAM, Setting, pack, parse};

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

    /// Unset, the estimate at its usual share; a number is a share, a
    /// constant is asked for by name, and zero or `off` leave the game's.
    #[test]
    fn reads_what_is_asked_for() {
        assert_eq!(parse(None), Setting::Estimate(0.8));
        assert_eq!(parse(Some(" 0.6 ")), Setting::Estimate(0.6));
        assert_eq!(parse(Some("constant:0.8")), Setting::Constant(0.8));
        assert_eq!(parse(Some("0")), Setting::Off);
        assert_eq!(parse(Some("off")), Setting::Off);
        assert_eq!(parse(Some("constant:0")), Setting::Off);
        assert_eq!(parse(Some("bright")), Setting::Estimate(0.8));
    }

    /// Every pass compiles: one that did not would leave the stand-in out
    /// for the whole run.
    #[test]
    fn the_passes_compile() {
        for (part, entry) in ENTRIES {
            let source = format!("#define {part}\n{PROGRAM}");
            let compiled = ravana_d3d::compile_hlsl(&source, entry, "cs_5_1");
            assert!(compiled.is_ok(), "{entry}: {:?}", compiled.err());
        }
    }
}
