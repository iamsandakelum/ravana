//! What a draw costs the card besides the draw itself (`ravana-bench
//! draws`), on raw Direct3D 12 with no game: 4,096 mesh draws a list into
//! a 960 by 540 target of 16-bit float channels with 32-bit depth, each
//! list's draws timed between two stamps of the card's clock, every case
//! run once a round in turn, the median of fifteen rounds after three that
//! warm the card. A draw is one record of one or two groups of 128
//! threads, the program declaring 128 vertices and primitives of eight
//! attributes and writing one triangle, which reads four textures. The
//! draws come in two kinds: small, a triangle 16 pixels on a side, and
//! busy, one 256 pixels on a side with 64 more rounds of arithmetic a
//! pixel.
//!
//! The cases: A each draw a `DispatchMesh` of its own; B each an
//! `ExecuteIndirect` of one record, as Ravana runs the game's records as
//! made; C B with four descriptor tables set before each, their handles
//! changing; D B with root constants set before each, their values
//! changing; E B with two pipelines in turn, Es B with its one pipeline set
//! again before each draw, Er B with the root signature, constants and
//! tables set again before each draw, as a bind after a forgetting
//! recording sends them; F0 B and F E, both with programs of about 10,000
//! instructions; G B with the program setting its maxima and culling every
//! primitive slot first, as translated mesh programs do; H1 B with a
//! texture no draw reads moved to another state every 16 draws, H3 three
//! moved so with a call each, H3x1 the three in one call, and H3s the three
//! with a call each and the root constants and a table set between the
//! calls to other values, as a bind sets each stage's arguments before it
//! readies the next stage's tables, the last set as before, and H3g the
//! three with a call each and a global barrier between the calls, as a
//! barrier of the game's held back until the next recording comes between
//! two moves; moves with nothing between them but state or barriers are
//! told by the group, past H1's one move. I and Ib B with a global barrier
//! from every stage's unordered writes to the argument fetch every 32 and
//! every 16 draws, as Ravana orders records run as made; Hb Ib with a
//! texture moved right behind each barrier, and Hl Ib with a texture made
//! in a barrier layout moved by a texture barrier in each barrier's own
//! call. The textures those move are 256 texels on a side and never
//! written, so their moves are the least a move costs: W0 is B with the
//! next draw every 16 drawn into a target of 1920 by 1080 kept to be drawn
//! into, and Hw W0 with that target moved to be drawn into before the draw
//! and back to be sampled after it, the moves of a written texture of a
//! game's target's size. The order of the cases turns by one each round,
//! so the card's clocks drifting over a round fall on every case alike.
//! Then J: 5,500 copies of 6 KB in 25 calls on a copy queue with a direct
//! queue waiting for them on a fence, beside J0, a wait for a fence
//! already reached. The programs come from the PC's shader compiler.

use std::cell::Cell;
use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use ravana_d3d::Gpu;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_BARRIER_ACCESS_INDIRECT_ARGUMENT, D3D12_BARRIER_ACCESS_RENDER_TARGET,
    D3D12_BARRIER_ACCESS_SHADER_RESOURCE, D3D12_BARRIER_ACCESS_UNORDERED_ACCESS,
    D3D12_BARRIER_GROUP, D3D12_BARRIER_GROUP_0, D3D12_BARRIER_LAYOUT_RENDER_TARGET,
    D3D12_BARRIER_LAYOUT_SHADER_RESOURCE, D3D12_BARRIER_SUBRESOURCE_RANGE, D3D12_BARRIER_SYNC_ALL,
    D3D12_BARRIER_SYNC_EXECUTE_INDIRECT, D3D12_BARRIER_SYNC_PIXEL_SHADING,
    D3D12_BARRIER_SYNC_RENDER_TARGET, D3D12_BARRIER_TYPE_GLOBAL, D3D12_BARRIER_TYPE_TEXTURE,
    D3D12_CLEAR_FLAG_DEPTH, D3D12_CLEAR_VALUE, D3D12_CLEAR_VALUE_0, D3D12_COMMAND_LIST_TYPE,
    D3D12_COMMAND_LIST_TYPE_COPY, D3D12_COMMAND_LIST_TYPE_DIRECT, D3D12_COMMAND_QUEUE_DESC,
    D3D12_COMMAND_SIGNATURE_DESC, D3D12_COMPARISON_FUNC_ALWAYS, D3D12_COMPARISON_FUNC_LESS_EQUAL,
    D3D12_CPU_DESCRIPTOR_HANDLE, D3D12_CULL_MODE_NONE, D3D12_DEPTH_STENCIL_DESC,
    D3D12_DEPTH_STENCIL_VALUE, D3D12_DEPTH_STENCILOP_DESC, D3D12_DEPTH_WRITE_MASK_ALL,
    D3D12_DESCRIPTOR_HEAP_DESC, D3D12_DESCRIPTOR_HEAP_FLAG_NONE,
    D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE, D3D12_DESCRIPTOR_HEAP_TYPE,
    D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, D3D12_DESCRIPTOR_HEAP_TYPE_DSV,
    D3D12_DESCRIPTOR_HEAP_TYPE_RTV, D3D12_FEATURE_D3D12_OPTIONS3, D3D12_FEATURE_D3D12_OPTIONS7,
    D3D12_FEATURE_D3D12_OPTIONS12, D3D12_FEATURE_DATA_D3D12_OPTIONS3,
    D3D12_FEATURE_DATA_D3D12_OPTIONS7, D3D12_FEATURE_DATA_D3D12_OPTIONS12, D3D12_FENCE_FLAG_NONE,
    D3D12_FILL_MODE_SOLID, D3D12_GLOBAL_BARRIER, D3D12_GPU_DESCRIPTOR_HANDLE, D3D12_HEAP_FLAG_NONE,
    D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE, D3D12_HEAP_TYPE_DEFAULT, D3D12_HEAP_TYPE_READBACK,
    D3D12_HEAP_TYPE_UPLOAD, D3D12_INDIRECT_ARGUMENT_DESC,
    D3D12_INDIRECT_ARGUMENT_TYPE_DISPATCH_MESH, D3D12_MESH_SHADER_TIER_NOT_SUPPORTED,
    D3D12_PIPELINE_STATE_STREAM_DESC, D3D12_PIPELINE_STATE_SUBOBJECT_TYPE,
    D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DEPTH_STENCIL,
    D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DEPTH_STENCIL_FORMAT,
    D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_MS, D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_PS,
    D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RASTERIZER,
    D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RENDER_TARGET_FORMATS,
    D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_ROOT_SIGNATURE,
    D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_SAMPLE_DESC, D3D12_QUERY_HEAP_DESC, D3D12_QUERY_HEAP_TYPE,
    D3D12_QUERY_HEAP_TYPE_COPY_QUEUE_TIMESTAMP, D3D12_QUERY_HEAP_TYPE_TIMESTAMP,
    D3D12_QUERY_TYPE_TIMESTAMP, D3D12_RANGE, D3D12_RASTERIZER_DESC, D3D12_RESOURCE_BARRIER,
    D3D12_RESOURCE_BARRIER_0, D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
    D3D12_RESOURCE_BARRIER_FLAG_NONE, D3D12_RESOURCE_BARRIER_TYPE_TRANSITION, D3D12_RESOURCE_DESC,
    D3D12_RESOURCE_DESC1, D3D12_RESOURCE_DIMENSION_BUFFER, D3D12_RESOURCE_DIMENSION_TEXTURE2D,
    D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL, D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
    D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_FLAGS, D3D12_RESOURCE_STATE_COMMON,
    D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_DEPTH_WRITE,
    D3D12_RESOURCE_STATE_GENERIC_READ, D3D12_RESOURCE_STATE_INDIRECT_ARGUMENT,
    D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE, D3D12_RESOURCE_STATE_RENDER_TARGET,
    D3D12_RESOURCE_STATES, D3D12_RESOURCE_TRANSITION_BARRIER, D3D12_RT_FORMAT_ARRAY,
    D3D12_SHADER_BYTECODE, D3D12_STENCIL_OP_KEEP, D3D12_TEXTURE_BARRIER,
    D3D12_TEXTURE_BARRIER_FLAG_NONE, D3D12_TEXTURE_LAYOUT_ROW_MAJOR, D3D12_TEXTURE_LAYOUT_UNKNOWN,
    D3D12_VIEWPORT, ID3D12CommandAllocator, ID3D12CommandList, ID3D12CommandQueue,
    ID3D12CommandSignature, ID3D12DescriptorHeap, ID3D12Device, ID3D12Device2, ID3D12Device10,
    ID3D12Fence, ID3D12GraphicsCommandList, ID3D12GraphicsCommandList6, ID3D12GraphicsCommandList7,
    ID3D12PipelineState, ID3D12QueryHeap, ID3D12Resource, ID3D12RootSignature,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_D32_FLOAT, DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_R16G16B16A16_FLOAT,
    DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC,
};
use windows::Win32::System::Performance::QueryPerformanceFrequency;
use windows::core::Interface;

/// The draws a list holds.
const DRAWS: u32 = 4_096;

/// The rounds timed; the median is told.
const ROUNDS: usize = 15;

/// The rounds run first and not timed, while the card's clocks rise.
const WARMING: usize = 3;

/// The target's width in pixels.
const WIDTH: u32 = 960;

/// The target's height in pixels.
const HEIGHT: u32 = 540;

/// The bytes of a mesh dispatch's record: its three group counts.
const RECORD_BYTES: u32 = 12;

/// The draws from one move of textures to the next in the cases that move
/// them, and from one barrier to the next in case Ib.
const MOVE_EVERY: u32 = 16;

/// The draws from one barrier to the next in case I.
const BARRIER_EVERY: u32 = 32;

/// The textures case H3 moves at once.
const MOVED: usize = 3;

/// The textures the programs read, each through a table of its own.
const READ: u32 = 4;

/// The side of the textures the programs read, in texels.
const READ_SIDE: u32 = 64;

/// The side of the textures the moves move, in texels.
const MOVED_SIDE: u32 = 256;

/// The size of the targets cases W0 and Hw draw into, as large as a game's
/// own targets.
const DRAWN: (u32, u32) = (1_920, 1_080);

/// The copies case J sends to the copy queue.
const COPIES: u32 = 5_500;

/// The calls of the copy queue they go in.
const COPY_CALLS: u32 = 25;

/// The bytes of a copy.
const COPY_BYTES: u64 = 6 * 1024;

/// The longest the bench waits for the card's work.
const LIMIT: Duration = Duration::from_secs(60);

/// The root signature every program of the bench shares: four constants
/// and four tables of one texture each.
const ROOT: &str = "RootConstants(num32BitConstants=4, b0), DescriptorTable(SRV(t0)), DescriptorTable(SRV(t1)), DescriptorTable(SRV(t2)), DescriptorTable(SRV(t3))";

/// The values a mesh program writes for a vertex, shared by the pixel
/// program that reads them.
const CORNER: &str = r"
struct Corner {
    float4 position : SV_Position;
    float4 a0 : ATTRIBUTE0;
    float4 a1 : ATTRIBUTE1;
    float4 a2 : ATTRIBUTE2;
    float4 a3 : ATTRIBUTE3;
    float4 a4 : ATTRIBUTE4;
    float4 a5 : ATTRIBUTE5;
    float4 a6 : ATTRIBUTE6;
    float4 a7 : ATTRIBUTE7;
};
";

/// The mesh program: one triangle `SPAN` pixels on a side a group, the
/// groups of a draw side by side, moved by the first root constant's
/// float, which is +0 or -0; with `MAXIMA`, the maxima set and every
/// primitive slot culled first; with `LONG`, about 10,000 instructions of
/// arithmetic seeded by `SALT` before the vertex is written.
const MESH: &str = r#"
cbuffer Draw : register(b0) { uint4 draw; };

[RootSignature(ROOT)]
[outputtopology("triangle")]
[numthreads(128, 1, 1)]
void main(
    uint thread : SV_GroupThreadID,
    uint group : SV_GroupID,
    out vertices Corner corners[128],
    out indices uint3 triangles[128])
{
#if MAXIMA
    SetMeshOutputCounts(128, 128);
    triangles[thread] = uint3(0, 0, 0);
#else
    SetMeshOutputCounts(3, 1);
#endif
    if (thread < 3) {
        float seed = float(thread) * 0.25 + asfloat(draw.x);
#if LONG
        float4 value = float4(seed, seed + 0.5, seed + 0.25, seed + 0.75);
        [unroll]
        for (uint at = 0; at < 2500; ++at) {
            value = mad(value, float4(0.9999, 1.0001, 0.9998, 1.0002), float4(SALT, -SALT, SALT, -SALT));
        }
        seed = dot(value, float4(0.25, 0.25, 0.25, 0.25));
#endif
        float2 corner = float2(thread == 1 ? 1.0 : 0.0, thread == 2 ? 1.0 : 0.0);
        float2 pixel = float2(8.0 + float(group) * SPAN, 8.0) + corner * SPAN;
        float2 place = pixel / float2(WIDTH, HEIGHT) * float2(2.0, -2.0) + float2(-1.0, 1.0);
        Corner made;
        made.position = float4(place.x + asfloat(draw.x), place.y, 0.5, 1.0);
        made.a0 = seed.xxxx;
        made.a1 = seed.xxxx * 0.5;
        made.a2 = seed.xxxx * 0.25;
        made.a3 = seed.xxxx * 0.125;
        made.a4 = seed.xxxx + 0.5;
        made.a5 = seed.xxxx + 0.25;
        made.a6 = seed.xxxx + 0.125;
        made.a7 = seed.xxxx + 0.0625;
        corners[thread] = made;
    }
    if (thread == 0) {
        triangles[0] = uint3(0, 1, 2);
    }
}
"#;

/// The pixel program: the eight attributes and a texel of each of the four
/// textures summed, `ROUNDS` rounds of arithmetic more, times `TINT`.
const PIXEL: &str = r"
Texture2D<float4> first : register(t0);
Texture2D<float4> second : register(t1);
Texture2D<float4> third : register(t2);
Texture2D<float4> fourth : register(t3);

float4 main(Corner corner) : SV_Target {
    int3 at = int3(int2(corner.position.xy) & 63, 0);
    float4 sum = corner.a0 + corner.a1 + corner.a2 + corner.a3
        + corner.a4 + corner.a5 + corner.a6 + corner.a7;
    sum += first.Load(at) + second.Load(at) + third.Load(at) + fourth.Load(at);
    [loop]
    for (uint step_at = 0; step_at < ROUNDS; ++step_at) {
        sum = mad(sum, float4(0.999, 0.998, 0.997, 0.996), float4(0.001, 0.002, 0.003, 0.004));
    }
    return sum * TINT;
}
";

/// Runs the bench on the card, printing each case's line for each kind of
/// draw, then the copy queue's.
///
/// # Errors
///
/// Returns why there is no card that takes mesh programs, no shader
/// compiler, or why the card refused an object or a list.
pub(crate) fn run() -> Result<()> {
    let gpu = Gpu::new().context("no card to draw on")?;
    let card = Card::new(gpu.device())?;
    let scene = Scene::new(&card)?;
    for kind in [Kind::Small, Kind::Busy] {
        let programs = Programs::new(&card, kind)?;
        let cases = Case::taken(card.enhanced);
        let measured = measure(&card, &scene, &programs, &cases)?;
        for line in report(kind, &measured) {
            println!("{line}");
        }
    }
    for line in copies(&card)? {
        println!("{line}");
    }
    Ok(())
}

/// A kind of draw.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// A triangle 16 pixels on a side.
    Small,
    /// A triangle 256 pixels on a side with 64 more rounds a pixel.
    Busy,
}

impl Kind {
    /// The side of its triangle in pixels.
    const fn span(self) -> u32 {
        match self {
            Self::Small => 16,
            Self::Busy => 256,
        }
    }

    /// The rounds of arithmetic its pixels take past the sums.
    const fn rounds(self) -> u32 {
        match self {
            Self::Small => 0,
            Self::Busy => 64,
        }
    }

    /// Its name in the lines.
    const fn name(self) -> &'static str {
        match self {
            Self::Small => "small draws (a triangle 16 pixels on a side)",
            Self::Busy => "busy draws (a triangle 256 pixels on a side, 64 more rounds a pixel)",
        }
    }
}

/// What a list records beside its draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Case {
    /// A: each draw a `DispatchMesh` of its own.
    Direct,
    /// B: each draw an `ExecuteIndirect` of one record.
    Indirect,
    /// C: B, four tables set before each draw, their handles changing.
    Tables,
    /// D: B, root constants set before each draw, their values changing.
    Constants,
    /// E: B, two pipelines in turn.
    Pipelines,
    /// Es: B, its one pipeline set again before each draw.
    SamePipeline,
    /// Er: B, the root signature, constants and tables set again before
    /// each draw, their values unchanged.
    Rebind,
    /// F0: B, with programs of about 10,000 instructions.
    Long,
    /// F: E, with programs of about 10,000 instructions.
    LongPipelines,
    /// G: B, the program setting its maxima and culling every slot first.
    Maxima,
    /// H1: B, a texture no draw reads moved every 16 draws.
    Move,
    /// H3: B, three moved every 16 draws, a call each.
    MovesApart,
    /// H3x1: B, three moved every 16 draws in one call.
    MovesTogether,
    /// H3s: B, three moved every 16 draws, a call each, the root constants
    /// and a table set between the calls, their values changing and the
    /// last ones as before.
    MovesSplit,
    /// H3g: B, three moved every 16 draws, a call each, a global barrier
    /// between the calls.
    MovesBarriered,
    /// I: B, a global barrier to the argument fetch every 32 draws.
    Barrier32,
    /// Ib: B, a global barrier to the argument fetch every 16 draws.
    Barrier16,
    /// Hb: Ib, a texture moved right behind each barrier.
    MoveBehind,
    /// Hl: Ib, a texture made in a barrier layout moved by a texture
    /// barrier in each barrier's own call.
    MoveLaid,
    /// W0: B, the next draw every 16 drawn into a large target kept to be
    /// drawn into.
    OtherTarget,
    /// Hw: W0, that target moved to be drawn into before the draw and back
    /// to be sampled after it.
    MovedTarget,
}

impl Case {
    /// Every case, in the order they are told.
    const ALL: [Self; 21] = [
        Self::Direct,
        Self::Indirect,
        Self::Tables,
        Self::Constants,
        Self::Pipelines,
        Self::SamePipeline,
        Self::Rebind,
        Self::Long,
        Self::LongPipelines,
        Self::Maxima,
        Self::Move,
        Self::MovesApart,
        Self::MovesTogether,
        Self::MovesSplit,
        Self::MovesBarriered,
        Self::Barrier32,
        Self::Barrier16,
        Self::MoveBehind,
        Self::MoveLaid,
        Self::OtherTarget,
        Self::MovedTarget,
    ];

    /// The cases a device runs: those with enhanced barriers only where it
    /// takes them, `enhanced`.
    fn taken(enhanced: bool) -> Vec<Self> {
        Self::ALL
            .into_iter()
            .filter(|case| enhanced || !case.barriers())
            .collect()
    }

    /// Whether it records enhanced barriers.
    const fn barriers(self) -> bool {
        matches!(
            self,
            Self::MovesBarriered
                | Self::Barrier32
                | Self::Barrier16
                | Self::MoveBehind
                | Self::MoveLaid
        )
    }

    /// Whether its draws are `ExecuteIndirect`s of one record.
    fn indirect(self) -> bool {
        self != Self::Direct
    }

    /// The pipeline its draw `draw` runs with of `programs`.
    fn pipeline(self, programs: &Programs, draw: u32) -> &ID3D12PipelineState {
        let other = usize::from(draw % 2 == 1);
        match self {
            Self::Pipelines => &programs.light[other],
            Self::Long => &programs.long[0],
            Self::LongPipelines => &programs.long[other],
            Self::Maxima => &programs.maxima,
            _ => &programs.light[0],
        }
    }

    /// Whether its pipeline changes from draw to draw.
    const fn switches(self) -> bool {
        matches!(self, Self::Pipelines | Self::LongPipelines)
    }
}

/// The device and what runs lists on its direct queue.
struct Card {
    /// The device.
    device: ID3D12Device,
    /// The direct queue.
    queue: ID3D12CommandQueue,
    /// The allocator of the timed lists.
    allocator: ID3D12CommandAllocator,
    /// The list every timed list is recorded in.
    list: ID3D12GraphicsCommandList6,
    /// The fence the queue's work is waited for on.
    fence: ID3D12Fence,
    /// The last value signalled on the fence.
    signalled: Cell<u64>,
    /// The queue's ticks a second.
    frequency: u64,
    /// Whether the device takes enhanced barriers.
    enhanced: bool,
}

impl Card {
    /// The direct queue of `device` and what runs lists on it.
    ///
    /// # Errors
    ///
    /// Returns that the device takes no mesh programs, or why it refused a
    /// queue, list or fence.
    fn new(device: &ID3D12Device) -> Result<Self> {
        ensure!(meshes(device), "the card takes no mesh programs");
        let queue = queue(device, D3D12_COMMAND_LIST_TYPE_DIRECT)?;
        let (allocator, list) = list(device, D3D12_COMMAND_LIST_TYPE_DIRECT)?;
        let list: ID3D12GraphicsCommandList6 =
            list.cast().context("the card's lists draw no meshes")?;
        let fence: ID3D12Fence =
            unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.context("making a fence")?;
        let frequency = unsafe { queue.GetTimestampFrequency() }.context("the queue's clock")?;
        Ok(Self {
            device: device.clone(),
            queue,
            allocator,
            list,
            fence,
            signalled: Cell::new(0),
            frequency,
            enhanced: enhanced(device),
        })
    }

    /// The timed list, reset to record.
    ///
    /// # Errors
    ///
    /// Returns why the allocator or list could not be reset.
    fn open(&self) -> Result<&ID3D12GraphicsCommandList6> {
        unsafe { self.allocator.Reset() }.context("resetting the allocator")?;
        unsafe { self.list.Reset(&self.allocator, None) }.context("resetting the list")?;
        Ok(&self.list)
    }

    /// Closes the timed list, runs it and waits until it has run.
    ///
    /// # Errors
    ///
    /// Returns why the list could not be closed, or the card was lost or
    /// did not finish in time.
    fn run(&self) -> Result<()> {
        unsafe { self.list.Close() }.context("closing the list")?;
        let sent: ID3D12CommandList = self.list.cast().context("the list to send")?;
        unsafe { self.queue.ExecuteCommandLists(&[Some(sent)]) };
        self.finish(&self.queue)
    }

    /// Waits until everything sent to `queue` so far has run.
    ///
    /// # Errors
    ///
    /// Returns why the fence could not be signalled, or the card was lost
    /// or did not finish in time.
    fn finish(&self, queue: &ID3D12CommandQueue) -> Result<()> {
        let value = self.signalled.get() + 1;
        self.signalled.set(value);
        unsafe { queue.Signal(&self.fence, value) }.context("signalling the fence")?;
        reached(&self.device, &self.fence, value)
    }
}

/// Waits until `fence` of `device` reaches `value`.
///
/// # Errors
///
/// Returns that the card was lost or did not get there in [`LIMIT`].
fn reached(device: &ID3D12Device, fence: &ID3D12Fence, value: u64) -> Result<()> {
    let began = Instant::now();
    while unsafe { fence.GetCompletedValue() } < value {
        ensure!(began.elapsed() < LIMIT, "the card has not finished in time");
        std::thread::sleep(Duration::from_micros(100));
    }
    unsafe { device.GetDeviceRemovedReason() }.context("the card was lost")
}

/// Whether `device` takes mesh programs.
fn meshes(device: &ID3D12Device) -> bool {
    let mut data = D3D12_FEATURE_DATA_D3D12_OPTIONS7::default();
    let size = u32::try_from(size_of::<D3D12_FEATURE_DATA_D3D12_OPTIONS7>()).unwrap_or(0);
    let pointer = (&raw mut data).cast::<c_void>();
    unsafe { device.CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS7, pointer, size) }
        .is_ok_and(|()| data.MeshShaderTier != D3D12_MESH_SHADER_TIER_NOT_SUPPORTED)
}

/// Whether `device` takes enhanced barriers.
fn enhanced(device: &ID3D12Device) -> bool {
    let mut data = D3D12_FEATURE_DATA_D3D12_OPTIONS12::default();
    let size = u32::try_from(size_of::<D3D12_FEATURE_DATA_D3D12_OPTIONS12>()).unwrap_or(0);
    let pointer = (&raw mut data).cast::<c_void>();
    unsafe { device.CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS12, pointer, size) }
        .is_ok_and(|()| data.EnhancedBarriersSupported.as_bool())
}

/// Whether the copy queues of `device` stamp their clock.
fn copy_stamps(device: &ID3D12Device) -> bool {
    let mut data = D3D12_FEATURE_DATA_D3D12_OPTIONS3::default();
    let size = u32::try_from(size_of::<D3D12_FEATURE_DATA_D3D12_OPTIONS3>()).unwrap_or(0);
    let pointer = (&raw mut data).cast::<c_void>();
    unsafe { device.CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS3, pointer, size) }
        .is_ok_and(|()| data.CopyQueueTimestampQueriesSupported.as_bool())
}

/// A queue of `kind` on `device`.
///
/// # Errors
///
/// Returns why the device refused it.
fn queue(device: &ID3D12Device, kind: D3D12_COMMAND_LIST_TYPE) -> Result<ID3D12CommandQueue> {
    let description = D3D12_COMMAND_QUEUE_DESC {
        Type: kind,
        ..Default::default()
    };
    unsafe { device.CreateCommandQueue(&raw const description) }.context("making a queue")
}

/// An allocator and a closed list of `kind` on `device`.
///
/// # Errors
///
/// Returns why the device refused either.
fn list(
    device: &ID3D12Device,
    kind: D3D12_COMMAND_LIST_TYPE,
) -> Result<(ID3D12CommandAllocator, ID3D12GraphicsCommandList)> {
    let allocator: ID3D12CommandAllocator =
        unsafe { device.CreateCommandAllocator(kind) }.context("making an allocator")?;
    let list: ID3D12GraphicsCommandList =
        unsafe { device.CreateCommandList(0, kind, &allocator, None) }.context("making a list")?;
    unsafe { list.Close() }.context("closing a new list")?;
    Ok((allocator, list))
}

/// A committed resource of `description` on `device` in a heap of `heap`,
/// starting in `state`, cleared to `clear` when it is a target.
///
/// # Errors
///
/// Returns why the device refused it.
fn resource(
    device: &ID3D12Device,
    heap: D3D12_HEAP_TYPE,
    description: &D3D12_RESOURCE_DESC,
    state: D3D12_RESOURCE_STATES,
    clear: Option<&D3D12_CLEAR_VALUE>,
) -> Result<ID3D12Resource> {
    let properties = D3D12_HEAP_PROPERTIES {
        Type: heap,
        ..Default::default()
    };
    let mut made: Option<ID3D12Resource> = None;
    unsafe {
        device.CreateCommittedResource(
            &raw const properties,
            D3D12_HEAP_FLAG_NONE,
            std::ptr::from_ref(description),
            state,
            clear.map(std::ptr::from_ref),
            &raw mut made,
        )
    }
    .context("making a resource")?;
    made.context("the device made no resource")
}

/// The description of a buffer of `bytes` bytes.
fn buffer(bytes: u64) -> D3D12_RESOURCE_DESC {
    D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: bytes,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_UNKNOWN,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    }
}

/// The description of a texture `width` by `height` of `format`, allowed
/// `flags`.
fn texture(
    (width, height): (u32, u32),
    format: DXGI_FORMAT,
    flags: D3D12_RESOURCE_FLAGS,
) -> D3D12_RESOURCE_DESC {
    D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: u64::from(width),
        Height: height,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
        Flags: flags,
        ..Default::default()
    }
}

/// A view heap of `kind` of `count` views on `device`, seen by shaders
/// when `visible`.
///
/// # Errors
///
/// Returns why the device refused it.
fn view_heap(
    device: &ID3D12Device,
    kind: D3D12_DESCRIPTOR_HEAP_TYPE,
    count: u32,
    visible: bool,
) -> Result<ID3D12DescriptorHeap> {
    let description = D3D12_DESCRIPTOR_HEAP_DESC {
        Type: kind,
        NumDescriptors: count,
        Flags: if visible {
            D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE
        } else {
            D3D12_DESCRIPTOR_HEAP_FLAG_NONE
        },
        NodeMask: 0,
    };
    unsafe { device.CreateDescriptorHeap(&raw const description) }.context("making a view heap")
}

/// A barrier moving `resource` from `before` to `after`, which borrows it.
fn moved(
    resource: &ID3D12Resource,
    before: D3D12_RESOURCE_STATES,
    after: D3D12_RESOURCE_STATES,
) -> D3D12_RESOURCE_BARRIER {
    D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            Transition: ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                pResource: unsafe { std::mem::transmute_copy(resource) },
                Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                StateBefore: before,
                StateAfter: after,
            }),
        },
    }
}

/// Stamps of a queue's clock and the buffer they are read from.
struct Stamps {
    /// The query heap.
    heap: ID3D12QueryHeap,
    /// The buffer they are resolved into.
    readback: ID3D12Resource,
    /// How many there are.
    count: u32,
    /// The queue's ticks a second.
    frequency: u64,
}

impl Stamps {
    /// `count` stamps on `device` in a heap of `kind`, of a queue ticking
    /// `frequency` times a second.
    ///
    /// # Errors
    ///
    /// Returns why the device refused the heap or the buffer.
    fn new(
        device: &ID3D12Device,
        count: u32,
        kind: D3D12_QUERY_HEAP_TYPE,
        frequency: u64,
    ) -> Result<Self> {
        let description = D3D12_QUERY_HEAP_DESC {
            Type: kind,
            Count: count,
            NodeMask: 0,
        };
        let mut heap: Option<ID3D12QueryHeap> = None;
        unsafe { device.CreateQueryHeap(&raw const description, &raw mut heap) }
            .context("making a query heap")?;
        let readback = resource(
            device,
            D3D12_HEAP_TYPE_READBACK,
            &buffer(u64::from(count) * 8),
            D3D12_RESOURCE_STATE_COPY_DEST,
            None,
        )?;
        Ok(Self {
            heap: heap.context("the device made no query heap")?,
            readback,
            count,
            frequency: frequency.max(1),
        })
    }

    /// Stamps the clock as stamp `index` on `list`.
    fn stamp(&self, list: &ID3D12GraphicsCommandList, index: u32) {
        unsafe { list.EndQuery(&self.heap, D3D12_QUERY_TYPE_TIMESTAMP, index) };
    }

    /// Resolves every stamp on `list` into the buffer.
    fn resolve(&self, list: &ID3D12GraphicsCommandList) {
        unsafe {
            list.ResolveQueryData(
                &self.heap,
                D3D12_QUERY_TYPE_TIMESTAMP,
                0,
                self.count,
                &self.readback,
                0,
            );
        }
    }

    /// The ticks of every stamp, once resolved and run.
    ///
    /// # Errors
    ///
    /// Returns why the buffer could not be read.
    fn ticks(&self) -> Result<Vec<u64>> {
        let count = usize::try_from(self.count).context("stamps")?;
        let range = D3D12_RANGE {
            Begin: 0,
            End: count * 8,
        };
        let mut mapped: *mut c_void = std::ptr::null_mut();
        unsafe {
            self.readback
                .Map(0, Some(&raw const range), Some(&raw mut mapped))
        }
        .context("reading the stamps")?;
        ensure!(!mapped.is_null(), "the stamps' buffer has no address");
        let mut ticks = vec![0_u64; count];
        unsafe {
            std::ptr::copy_nonoverlapping(mapped.cast::<u64>(), ticks.as_mut_ptr(), count);
        }
        let none = D3D12_RANGE { Begin: 0, End: 0 };
        unsafe { self.readback.Unmap(0, Some(&raw const none)) };
        Ok(ticks)
    }

    /// The microseconds from stamp `first` to stamp `last` of `ticks`.
    fn micros(&self, ticks: &[u64], first: usize, last: usize) -> f64 {
        let start = ticks.get(first).copied().unwrap_or(0);
        let end = ticks.get(last).copied().unwrap_or(0);
        micros(end.saturating_sub(start), self.frequency)
    }
}

/// `ticks` of a clock of `frequency` ticks a second, in microseconds.
#[expect(
    clippy::cast_precision_loss,
    reason = "the ticks between two moments of a round are far below 2^52"
)]
fn micros(ticks: u64, frequency: u64) -> f64 {
    ticks as f64 * 1e6 / frequency.max(1) as f64
}

/// What every case draws with.
struct Scene {
    /// The target, its depth and the textures the programs read, kept
    /// while their views are.
    _kept: Vec<ID3D12Resource>,
    /// The heap of the target's view.
    target_view: ID3D12DescriptorHeap,
    /// The heap of the depth's view.
    depth_view: ID3D12DescriptorHeap,
    /// The views of the textures the programs read, twice over, seen by
    /// shaders.
    views: ID3D12DescriptorHeap,
    /// The bytes from one view to the next there.
    view_step: u64,
    /// The textures the moves move, which no draw reads.
    moved: Vec<ID3D12Resource>,
    /// The texture case Hl moves, made in a barrier layout; none where the
    /// device takes no enhanced barriers.
    laid: Option<ID3D12Resource>,
    /// The large target case Hw moves, resting to be sampled.
    drawn: ID3D12Resource,
    /// The views of the large targets: the one case W0 keeps to be drawn
    /// into, then the one case Hw moves.
    drawn_views: ID3D12DescriptorHeap,
    /// The bytes from one of those views to the next.
    drawn_step: usize,
    /// The view of the depth the large targets are drawn with.
    drawn_depth: ID3D12DescriptorHeap,
    /// The draws' records.
    records: ID3D12Resource,
    /// The signature of a record of one mesh dispatch.
    signature: ID3D12CommandSignature,
    /// The stamps around the draws.
    stamps: Stamps,
}

impl Scene {
    /// What every case draws with on `card`, its records in place.
    ///
    /// # Errors
    ///
    /// Returns why the card refused an object or the list that puts the
    /// records in place.
    fn new(card: &Card) -> Result<Self> {
        let device = &card.device;
        let colour = D3D12_CLEAR_VALUE {
            Format: DXGI_FORMAT_R16G16B16A16_FLOAT,
            Anonymous: D3D12_CLEAR_VALUE_0 { Color: [0.0; 4] },
        };
        let target = resource(
            device,
            D3D12_HEAP_TYPE_DEFAULT,
            &texture(
                (WIDTH, HEIGHT),
                DXGI_FORMAT_R16G16B16A16_FLOAT,
                D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
            ),
            D3D12_RESOURCE_STATE_RENDER_TARGET,
            Some(&colour),
        )?;
        let far = D3D12_CLEAR_VALUE {
            Format: DXGI_FORMAT_D32_FLOAT,
            Anonymous: D3D12_CLEAR_VALUE_0 {
                DepthStencil: D3D12_DEPTH_STENCIL_VALUE {
                    Depth: 1.0,
                    Stencil: 0,
                },
            },
        };
        let depth = resource(
            device,
            D3D12_HEAP_TYPE_DEFAULT,
            &texture(
                (WIDTH, HEIGHT),
                DXGI_FORMAT_D32_FLOAT,
                D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL,
            ),
            D3D12_RESOURCE_STATE_DEPTH_WRITE,
            Some(&far),
        )?;
        let target_view = view_heap(device, D3D12_DESCRIPTOR_HEAP_TYPE_RTV, 1, false)?;
        let depth_view = view_heap(device, D3D12_DESCRIPTOR_HEAP_TYPE_DSV, 1, false)?;
        let colour_at = unsafe { target_view.GetCPUDescriptorHandleForHeapStart() };
        unsafe { device.CreateRenderTargetView(&target, None, colour_at) };
        let depth_at = unsafe { depth_view.GetCPUDescriptorHandleForHeapStart() };
        unsafe { device.CreateDepthStencilView(&depth, None, depth_at) };
        let (mut kept, views, view_step) = read_textures(device)?;
        let moved = (0..MOVED)
            .map(|_| {
                resource(
                    device,
                    D3D12_HEAP_TYPE_DEFAULT,
                    &texture(
                        (MOVED_SIDE, MOVED_SIDE),
                        DXGI_FORMAT_R8G8B8A8_UNORM,
                        D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
                    ),
                    D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,
                    None,
                )
            })
            .collect::<Result<Vec<_>>>()?;
        let laid = if card.enhanced {
            Some(laid_texture(device)?)
        } else {
            None
        };
        let large = Large::new(card)?;
        let records = records(card)?;
        let signature = signature(device)?;
        let stamps = Stamps::new(device, 2, D3D12_QUERY_HEAP_TYPE_TIMESTAMP, card.frequency)?;
        kept.extend([target, depth, large.kept, large.depth]);
        Ok(Self {
            _kept: kept,
            target_view,
            depth_view,
            views,
            view_step,
            moved,
            laid,
            drawn: large.moved,
            drawn_views: large.views,
            drawn_step: large.step,
            drawn_depth: large.depth_view,
            records,
            signature,
            stamps,
        })
    }

    /// Sets on `list` the target draws go into: the large target `large`
    /// names, 0 the one kept to be drawn into and 1 the one moved, with the
    /// depth it is drawn with; the scene's own target and depth for none.
    fn draw_into(&self, list: &ID3D12GraphicsCommandList, large: Option<usize>) {
        let (colour, depth) = match large {
            Some(index) => {
                let start = unsafe { self.drawn_views.GetCPUDescriptorHandleForHeapStart() };
                let colour = D3D12_CPU_DESCRIPTOR_HANDLE {
                    ptr: start.ptr + index * self.drawn_step,
                };
                let depth = unsafe { self.drawn_depth.GetCPUDescriptorHandleForHeapStart() };
                (colour, depth)
            }
            None => (
                unsafe { self.target_view.GetCPUDescriptorHandleForHeapStart() },
                unsafe { self.depth_view.GetCPUDescriptorHandleForHeapStart() },
            ),
        };
        unsafe {
            list.OMSetRenderTargets(1, Some(&raw const colour), false, Some(&raw const depth));
        };
    }

    /// Sets on `list` the root constants and the first table as they are in
    /// turn `turn`, 0 or 1, as a bind sets a stage's arguments: the first
    /// constant +0 or -0 and the table the same texture's view from the
    /// heap's first or second half, so the values change and the draws
    /// read the same.
    fn stage_arguments(&self, list: &ID3D12GraphicsCommandList, turn: u32) {
        let constants = [if turn == 1 { 0x8000_0000_u32 } else { 0 }, 0, 0, 0];
        unsafe { list.SetGraphicsRoot32BitConstants(0, 4, constants.as_ptr().cast(), 0) };
        unsafe { list.SetGraphicsRootDescriptorTable(1, self.table(0, turn)) };
    }

    /// The view of the table `table` takes in turn `turn`, 0 or 1: the
    /// same texture's view either way, from the heap's first or second half.
    fn table(&self, table: u32, turn: u32) -> D3D12_GPU_DESCRIPTOR_HANDLE {
        let start = unsafe { self.views.GetGPUDescriptorHandleForHeapStart() };
        D3D12_GPU_DESCRIPTOR_HANDLE {
            ptr: start.ptr + u64::from(turn * READ + table) * self.view_step,
        }
    }

    /// Sets on `list` the root signature of `programs` and its arguments:
    /// zero constants and the tables' first views.
    fn bind(&self, list: &ID3D12GraphicsCommandList, programs: &Programs) {
        unsafe { list.SetGraphicsRootSignature(&programs.root) };
        let constants = [0_u32; 4];
        unsafe { list.SetGraphicsRoot32BitConstants(0, 4, constants.as_ptr().cast(), 0) };
        for table in 0..READ {
            unsafe { list.SetGraphicsRootDescriptorTable(table + 1, self.table(table, 0)) };
        }
    }

    /// Readies `list` to draw with `pipeline` of `programs`: the views,
    /// root signature and its arguments, the target and its depth, both
    /// cleared.
    fn ready(
        &self,
        list: &ID3D12GraphicsCommandList,
        programs: &Programs,
        pipeline: &ID3D12PipelineState,
    ) {
        unsafe { list.SetDescriptorHeaps(&[Some(self.views.clone())]) };
        unsafe { list.SetPipelineState(pipeline) };
        self.bind(list, programs);
        let colour = unsafe { self.target_view.GetCPUDescriptorHandleForHeapStart() };
        let depth = unsafe { self.depth_view.GetCPUDescriptorHandleForHeapStart() };
        unsafe {
            list.OMSetRenderTargets(1, Some(&raw const colour), false, Some(&raw const depth));
        };
        let viewport = D3D12_VIEWPORT {
            TopLeftX: 0.0,
            TopLeftY: 0.0,
            Width: f32::from(u16::try_from(WIDTH).unwrap_or(u16::MAX)),
            Height: f32::from(u16::try_from(HEIGHT).unwrap_or(u16::MAX)),
            MinDepth: 0.0,
            MaxDepth: 1.0,
        };
        unsafe { list.RSSetViewports(&[viewport]) };
        let whole = RECT {
            left: 0,
            top: 0,
            right: i32::try_from(WIDTH).unwrap_or(i32::MAX),
            bottom: i32::try_from(HEIGHT).unwrap_or(i32::MAX),
        };
        unsafe { list.RSSetScissorRects(&[whole]) };
        unsafe { list.ClearRenderTargetView(colour, &[0.0; 4], None) };
        unsafe { list.ClearDepthStencilView(depth, D3D12_CLEAR_FLAG_DEPTH, 1.0, 0, None) };
    }
}

/// The large targets of cases W0 and Hw and what draws into them.
struct Large {
    /// The target W0 keeps to be drawn into.
    kept: ID3D12Resource,
    /// The target Hw moves, resting to be sampled.
    moved: ID3D12Resource,
    /// Their views, the kept one's first.
    views: ID3D12DescriptorHeap,
    /// The bytes from one view to the next there.
    step: usize,
    /// The depth they are drawn with, cleared to the farthest.
    depth: ID3D12Resource,
    /// Its view.
    depth_view: ID3D12DescriptorHeap,
}

impl Large {
    /// The large targets on `card`, [`DRAWN`] in size, of the scene's
    /// target's format, and their depth, cleared once on the card, as the
    /// draws into them write only the depth they test equal.
    ///
    /// # Errors
    ///
    /// Returns why the card refused an object or the list that clears the
    /// depth.
    fn new(card: &Card) -> Result<Self> {
        let device = &card.device;
        let shape = texture(
            DRAWN,
            DXGI_FORMAT_R16G16B16A16_FLOAT,
            D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
        );
        let made = |state| resource(device, D3D12_HEAP_TYPE_DEFAULT, &shape, state, None);
        let kept = made(D3D12_RESOURCE_STATE_RENDER_TARGET)?;
        let moved = made(D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE)?;
        let far = D3D12_CLEAR_VALUE {
            Format: DXGI_FORMAT_D32_FLOAT,
            Anonymous: D3D12_CLEAR_VALUE_0 {
                DepthStencil: D3D12_DEPTH_STENCIL_VALUE {
                    Depth: 1.0,
                    Stencil: 0,
                },
            },
        };
        let depth = resource(
            device,
            D3D12_HEAP_TYPE_DEFAULT,
            &texture(
                DRAWN,
                DXGI_FORMAT_D32_FLOAT,
                D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL,
            ),
            D3D12_RESOURCE_STATE_DEPTH_WRITE,
            Some(&far),
        )?;
        let views = view_heap(device, D3D12_DESCRIPTOR_HEAP_TYPE_RTV, 2, false)?;
        let step = usize::try_from(unsafe {
            device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_RTV)
        })
        .context("the views' step")?;
        let start = unsafe { views.GetCPUDescriptorHandleForHeapStart() };
        for (index, target) in [&kept, &moved].into_iter().enumerate() {
            let at = D3D12_CPU_DESCRIPTOR_HANDLE {
                ptr: start.ptr + index * step,
            };
            unsafe { device.CreateRenderTargetView(target, None, at) };
        }
        let depth_view = view_heap(device, D3D12_DESCRIPTOR_HEAP_TYPE_DSV, 1, false)?;
        let depth_at = unsafe { depth_view.GetCPUDescriptorHandleForHeapStart() };
        unsafe { device.CreateDepthStencilView(&depth, None, depth_at) };
        let list = card.open()?;
        unsafe { list.ClearDepthStencilView(depth_at, D3D12_CLEAR_FLAG_DEPTH, 1.0, 0, None) };
        card.run()?;
        Ok(Self {
            kept,
            moved,
            views,
            step,
            depth,
            depth_view,
        })
    }
}

/// The textures the programs read on `device`, a view heap holding their
/// views twice over, and the bytes from one view to the next there.
///
/// # Errors
///
/// Returns why the device refused a texture or the heap.
fn read_textures(
    device: &ID3D12Device,
) -> Result<(Vec<ID3D12Resource>, ID3D12DescriptorHeap, u64)> {
    let views = view_heap(
        device,
        D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
        2 * READ,
        true,
    )?;
    let step =
        unsafe { device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV) };
    let start = unsafe { views.GetCPUDescriptorHandleForHeapStart() };
    let mut read = Vec::new();
    for index in 0..READ {
        let made = resource(
            device,
            D3D12_HEAP_TYPE_DEFAULT,
            &texture(
                (READ_SIDE, READ_SIDE),
                DXGI_FORMAT_R8G8B8A8_UNORM,
                D3D12_RESOURCE_FLAG_NONE,
            ),
            D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,
            None,
        )?;
        for turn in 0..2 {
            let at = usize::try_from((turn * READ + index) * step).unwrap_or(0);
            let handle = D3D12_CPU_DESCRIPTOR_HANDLE {
                ptr: start.ptr + at,
            };
            unsafe { device.CreateShaderResourceView(&made, None, handle) };
        }
        read.push(made);
    }
    Ok((read, views, u64::from(step)))
}

/// A texture of the moves' kind on `device`, made in the layout shaders
/// read it in.
///
/// # Errors
///
/// Returns why the device refused it.
fn laid_texture(device: &ID3D12Device) -> Result<ID3D12Resource> {
    let newer: ID3D12Device10 = device.cast().context("the device makes no laid textures")?;
    let shape = texture(
        (MOVED_SIDE, MOVED_SIDE),
        DXGI_FORMAT_R8G8B8A8_UNORM,
        D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
    );
    let description = D3D12_RESOURCE_DESC1 {
        Dimension: shape.Dimension,
        Alignment: shape.Alignment,
        Width: shape.Width,
        Height: shape.Height,
        DepthOrArraySize: shape.DepthOrArraySize,
        MipLevels: shape.MipLevels,
        Format: shape.Format,
        SampleDesc: shape.SampleDesc,
        Layout: shape.Layout,
        Flags: shape.Flags,
        ..Default::default()
    };
    let properties = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_DEFAULT,
        ..Default::default()
    };
    let mut made: Option<ID3D12Resource> = None;
    unsafe {
        newer.CreateCommittedResource3(
            &raw const properties,
            D3D12_HEAP_FLAG_NONE,
            &raw const description,
            D3D12_BARRIER_LAYOUT_SHADER_RESOURCE,
            None,
            None,
            None,
            &raw mut made,
        )
    }
    .context("making a laid texture")?;
    made.context("the device made no laid texture")
}

/// The draws' records on `card`, `DRAWS` of one or two groups in turn,
/// copied into the card's own memory and readable as arguments.
///
/// # Errors
///
/// Returns why the card refused a buffer or the copy.
fn records(card: &Card) -> Result<ID3D12Resource> {
    let device = &card.device;
    let words: Vec<u32> = (0..DRAWS).flat_map(|draw| [1 + draw % 2, 1, 1]).collect();
    let bytes: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
    let length = u64::try_from(bytes.len()).context("records")?;
    let upload = resource(
        device,
        D3D12_HEAP_TYPE_UPLOAD,
        &buffer(length),
        D3D12_RESOURCE_STATE_GENERIC_READ,
        None,
    )?;
    let mut mapped: *mut c_void = std::ptr::null_mut();
    unsafe { upload.Map(0, None, Some(&raw mut mapped)) }.context("writing the records")?;
    ensure!(!mapped.is_null(), "the records' buffer has no address");
    unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), mapped.cast::<u8>(), bytes.len()) };
    unsafe { upload.Unmap(0, None) };
    let records = resource(
        device,
        D3D12_HEAP_TYPE_DEFAULT,
        &buffer(length),
        D3D12_RESOURCE_STATE_COMMON,
        None,
    )?;
    let list = card.open()?;
    unsafe { list.CopyBufferRegion(&records, 0, &upload, 0, length) };
    let ready = moved(
        &records,
        D3D12_RESOURCE_STATE_COPY_DEST,
        D3D12_RESOURCE_STATE_INDIRECT_ARGUMENT,
    );
    unsafe { list.ResourceBarrier(&[ready]) };
    card.run()?;
    Ok(records)
}

/// The signature of a record of one mesh dispatch on `device`.
///
/// # Errors
///
/// Returns why the device refused it.
fn signature(device: &ID3D12Device) -> Result<ID3D12CommandSignature> {
    let argument = D3D12_INDIRECT_ARGUMENT_DESC {
        Type: D3D12_INDIRECT_ARGUMENT_TYPE_DISPATCH_MESH,
        ..Default::default()
    };
    let description = D3D12_COMMAND_SIGNATURE_DESC {
        ByteStride: RECORD_BYTES,
        NumArgumentDescs: 1,
        pArgumentDescs: &raw const argument,
        NodeMask: 0,
    };
    let mut made: Option<ID3D12CommandSignature> = None;
    unsafe {
        device.CreateCommandSignature(
            &raw const description,
            None::<&ID3D12RootSignature>,
            &raw mut made,
        )
    }
    .context("making the records' signature")?;
    made.context("the device made no signature")
}

/// The pipelines a kind of draw runs.
struct Programs {
    /// The root signature every program shares.
    root: ID3D12RootSignature,
    /// The pipeline most cases run, and a twin of another tint.
    light: [ID3D12PipelineState; 2],
    /// Two pipelines of programs of about 10,000 instructions.
    long: [ID3D12PipelineState; 2],
    /// The pipeline whose program sets its maxima and culls every primitive
    /// slot first.
    maxima: ID3D12PipelineState,
}

impl Programs {
    /// The pipelines of draws of `kind` on `card`.
    ///
    /// # Errors
    ///
    /// Returns why a program would not compile or the card refused it.
    fn new(card: &Card, kind: Kind) -> Result<Self> {
        let span = format!("SPAN={}.0", kind.span());
        let rounds = format!("ROUNDS={}", kind.rounds());
        let mesh = |more: &[&str]| -> Result<Vec<u8>> {
            let mut defines = vec![span.as_str()];
            defines.extend_from_slice(more);
            compiled(MESH, "ms_6_6", &defines)
        };
        let pixel = |tint: &str| compiled(PIXEL, "ps_6_6", &[rounds.as_str(), tint]);
        let own = mesh(&[])?;
        let root: ID3D12RootSignature = unsafe { card.device.CreateRootSignature(0, &own) }
            .context("making the root signature")?;
        let tints = [pixel("TINT=0.5")?, pixel("TINT=0.25")?];
        let make = |mesh: &[u8], pixel: &[u8]| made(&card.device, &root, mesh, pixel);
        let light = [make(&own, &tints[0])?, make(&own, &tints[1])?];
        let long = [
            make(&mesh(&["LONG=1", "SALT=0.001"])?, &tints[0])?,
            make(&mesh(&["LONG=1", "SALT=0.002"])?, &tints[1])?,
        ];
        let maxima = make(&mesh(&["MAXIMA=1"])?, &tints[0])?;
        Ok(Self {
            root,
            light,
            long,
            maxima,
        })
    }
}

/// `source` compiled for `profile` by the PC's shader compiler with
/// `defines` and the bench's own: the root signature, the vertex's values,
/// the target's size, and every switch the programs read unset.
///
/// # Errors
///
/// Returns that there is no compiler, or what it said refusing the program.
fn compiled(source: &str, profile: &str, defines: &[&str]) -> Result<Vec<u8>> {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let compiler = ravana_d3d::pc_compiler()
        .context("no PC shader compiler: set RAVANA_PC_DXC or install a Windows SDK")?;
    let number = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let folder: PathBuf = std::env::temp_dir().join(format!(
        "ravana-bench-draws-{}-{number}",
        std::process::id()
    ));
    std::fs::create_dir_all(&folder).context("a folder for the programs")?;
    let input = folder.join("program.hlsl");
    let output = folder.join("program.dxil");
    let text = format!(
        "#define ROOT \"{ROOT}\"\n#define WIDTH {WIDTH}.0\n#define HEIGHT {HEIGHT}.0\n#ifndef MAXIMA\n#define MAXIMA 0\n#endif\n#ifndef LONG\n#define LONG 0\n#endif\n#ifndef SALT\n#define SALT 0.001\n#endif\n#ifndef TINT\n#define TINT 0.5\n#endif\n#ifndef ROUNDS\n#define ROUNDS 0\n#endif\n{CORNER}{source}"
    );
    std::fs::write(&input, text).context("writing a program")?;
    let mut command = Command::new(compiler);
    command.args(["-T", profile, "-E", "main"]);
    for define in defines {
        command.args(["-D", define]);
    }
    let ran = command
        .arg("-Fo")
        .arg(&output)
        .arg(&input)
        .output()
        .context("running the shader compiler")?;
    let code = std::fs::read(&output);
    let _ = std::fs::remove_dir_all(&folder);
    if !ran.status.success() {
        bail!(
            "the shader compiler refused a {profile} program: {}",
            String::from_utf8_lossy(&ran.stderr)
        );
    }
    code.context("reading a compiled program")
}

/// One part of a pipeline state stream, aligned as the runtime reads it.
#[repr(C, align(8))]
struct Part<T> {
    /// What the part is.
    kind: D3D12_PIPELINE_STATE_SUBOBJECT_TYPE,
    /// Its value.
    value: T,
}

/// The stream of the bench's mesh pipelines; blending and the sample mask
/// are the runtime's defaults.
#[repr(C)]
struct Stream {
    /// The root signature.
    root: Part<ManuallyDrop<Option<ID3D12RootSignature>>>,
    /// The mesh program.
    mesh: Part<D3D12_SHADER_BYTECODE>,
    /// The pixel program.
    pixel: Part<D3D12_SHADER_BYTECODE>,
    /// The rasteriser.
    rasterizer: Part<D3D12_RASTERIZER_DESC>,
    /// The depth test.
    depth: Part<D3D12_DEPTH_STENCIL_DESC>,
    /// The depth's format.
    depth_format: Part<DXGI_FORMAT>,
    /// The target's format.
    targets: Part<D3D12_RT_FORMAT_ARRAY>,
    /// The samples a pixel.
    samples: Part<DXGI_SAMPLE_DESC>,
}

/// The pipeline of `mesh` and `pixel`, DXIL containers, under `root` on
/// `device`, drawing to the target with a depth test that keeps the
/// nearer or equal.
///
/// # Errors
///
/// Returns why the device refused it.
fn made(
    device: &ID3D12Device,
    root: &ID3D12RootSignature,
    mesh: &[u8],
    pixel: &[u8],
) -> Result<ID3D12PipelineState> {
    let bytecode = |code: &[u8]| D3D12_SHADER_BYTECODE {
        pShaderBytecode: code.as_ptr().cast(),
        BytecodeLength: code.len(),
    };
    let keep = D3D12_DEPTH_STENCILOP_DESC {
        StencilFailOp: D3D12_STENCIL_OP_KEEP,
        StencilDepthFailOp: D3D12_STENCIL_OP_KEEP,
        StencilPassOp: D3D12_STENCIL_OP_KEEP,
        StencilFunc: D3D12_COMPARISON_FUNC_ALWAYS,
    };
    let mut formats = [DXGI_FORMAT_UNKNOWN; 8];
    formats[0] = DXGI_FORMAT_R16G16B16A16_FLOAT;
    let stream = Stream {
        root: Part {
            kind: D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_ROOT_SIGNATURE,
            value: ManuallyDrop::new(Some(root.clone())),
        },
        mesh: Part {
            kind: D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_MS,
            value: bytecode(mesh),
        },
        pixel: Part {
            kind: D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_PS,
            value: bytecode(pixel),
        },
        rasterizer: Part {
            kind: D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RASTERIZER,
            value: D3D12_RASTERIZER_DESC {
                FillMode: D3D12_FILL_MODE_SOLID,
                CullMode: D3D12_CULL_MODE_NONE,
                DepthClipEnable: true.into(),
                ..Default::default()
            },
        },
        depth: Part {
            kind: D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DEPTH_STENCIL,
            value: D3D12_DEPTH_STENCIL_DESC {
                DepthEnable: true.into(),
                DepthWriteMask: D3D12_DEPTH_WRITE_MASK_ALL,
                DepthFunc: D3D12_COMPARISON_FUNC_LESS_EQUAL,
                StencilEnable: false.into(),
                StencilReadMask: u8::MAX,
                StencilWriteMask: u8::MAX,
                FrontFace: keep,
                BackFace: keep,
            },
        },
        depth_format: Part {
            kind: D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DEPTH_STENCIL_FORMAT,
            value: DXGI_FORMAT_D32_FLOAT,
        },
        targets: Part {
            kind: D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RENDER_TARGET_FORMATS,
            value: D3D12_RT_FORMAT_ARRAY {
                RTFormats: formats,
                NumRenderTargets: 1,
            },
        },
        samples: Part {
            kind: D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_SAMPLE_DESC,
            value: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
        },
    };
    let description = D3D12_PIPELINE_STATE_STREAM_DESC {
        SizeInBytes: size_of::<Stream>(),
        pPipelineStateSubobjectStream: (&raw const stream).cast_mut().cast(),
    };
    let newer: ID3D12Device2 = device
        .cast()
        .context("the device makes no pipeline streams")?;
    let pipeline = unsafe { newer.CreatePipelineState(&raw const description) };
    drop(ManuallyDrop::into_inner(stream.root.value));
    pipeline.context("making a mesh pipeline")
}

/// The microseconds each of `cases` took on `card` with `scene` and
/// `programs`, their median and spread, every case run once a round,
/// the round's first case one further on each round, after [`WARMING`]
/// rounds.
///
/// # Errors
///
/// Returns why a list could not be recorded or run.
fn measure(
    card: &Card,
    scene: &Scene,
    programs: &Programs,
    cases: &[Case],
) -> Result<Vec<Measured>> {
    for _ in 0..WARMING {
        for &case in cases {
            time(card, scene, programs, case)?;
        }
    }
    let mut runs = vec![Vec::with_capacity(ROUNDS); cases.len()];
    for round in 0..ROUNDS {
        for step in 0..cases.len() {
            let at = (step + round) % cases.len();
            if let (Some(runs), Some(&case)) = (runs.get_mut(at), cases.get(at)) {
                runs.push(time(card, scene, programs, case)?);
            }
        }
    }
    Ok(cases
        .iter()
        .zip(runs)
        .map(|(&case, runs)| Measured {
            case,
            spread: spread(&runs),
            median: median(runs),
        })
        .collect())
}

/// A case's microseconds over the rounds.
#[derive(Debug, Clone, Copy)]
struct Measured {
    /// The case.
    case: Case,
    /// The median.
    median: f64,
    /// The most less the least.
    spread: f64,
}

/// The median of `values`.
fn median(mut values: Vec<f64>) -> f64 {
    values.sort_by(f64::total_cmp);
    values.get(values.len() / 2).copied().unwrap_or(f64::NAN)
}

/// The most of `values` less the least.
fn spread(values: &[f64]) -> f64 {
    let most = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let least = values.iter().copied().fold(f64::INFINITY, f64::min);
    most - least
}

/// The microseconds the card took for `DRAWS` draws of `case` with
/// `scene` and `programs`, from the stamp after the list's clears to the
/// stamp after its last draw.
///
/// # Errors
///
/// Returns why the list could not be recorded or run.
fn time(card: &Card, scene: &Scene, programs: &Programs, case: Case) -> Result<f64> {
    let list = card.open()?;
    let newer: Option<ID3D12GraphicsCommandList7> = list.cast().ok();
    scene.ready(list, programs, case.pipeline(programs, 0));
    scene.stamps.stamp(list, 0);
    let mut moving = Moving::default();
    for draw in 0..DRAWS {
        before(
            list,
            newer.as_ref(),
            (scene, programs),
            (case, draw),
            &mut moving,
        );
        if case.indirect() {
            let offset = u64::from(draw * RECORD_BYTES);
            unsafe {
                list.ExecuteIndirect(
                    &scene.signature,
                    1,
                    &scene.records,
                    offset,
                    None::<&ID3D12Resource>,
                    0,
                );
            }
        } else {
            unsafe { list.DispatchMesh(1 + draw % 2, 1, 1) };
        }
    }
    scene.stamps.stamp(list, 1);
    for (moved, target) in scene.moved.iter().zip(&mut moving.targets) {
        if *target {
            unsafe { list.ResourceBarrier(&[back(moved, target)]) };
        }
    }
    if moving.laid {
        laid_move(newer.as_ref(), scene.laid.as_ref(), &mut moving.laid, false);
    }
    if moving.drawn {
        unsafe { list.ResourceBarrier(&[back(&scene.drawn, &mut moving.drawn)]) };
    }
    scene.stamps.resolve(list);
    card.run()?;
    let ticks = scene.stamps.ticks()?;
    Ok(scene.stamps.micros(&ticks, 0, 1))
}

/// Which textures the moves left drawn into, rather than sampled.
#[derive(Debug, Default)]
struct Moving {
    /// The textures moved by legacy barriers.
    targets: [bool; MOVED],
    /// The texture moved by texture barriers.
    laid: bool,
    /// The large target case Hw moves.
    drawn: bool,
}

/// What `case` records on `list`, through `newer` for enhanced barriers,
/// before its draw `draw`, with `scene` and `programs`: the moved textures'
/// states kept in `moving`.
fn before(
    list: &ID3D12GraphicsCommandList6,
    newer: Option<&ID3D12GraphicsCommandList7>,
    (scene, programs): (&Scene, &Programs),
    (case, draw): (Case, u32),
    moving: &mut Moving,
) {
    let targets = &mut moving.targets;
    let every = |count: u32| draw > 0 && draw.is_multiple_of(count);
    let after = |count: u32| draw > 1 && draw % count == 1;
    match case {
        Case::Tables => {
            for table in 0..READ {
                let handle = scene.table(table, draw % 2);
                unsafe { list.SetGraphicsRootDescriptorTable(table + 1, handle) };
            }
        }
        Case::Constants => {
            let constants = [if draw % 2 == 1 { 0x8000_0000_u32 } else { 0 }, 0, 0, 0];
            unsafe { list.SetGraphicsRoot32BitConstants(0, 4, constants.as_ptr().cast(), 0) };
        }
        Case::SamePipeline => {
            unsafe { list.SetPipelineState(&programs.light[0]) };
        }
        Case::Rebind => scene.bind(list, programs),
        _ if case.switches() => {
            unsafe { list.SetPipelineState(case.pipeline(programs, draw)) };
        }
        Case::Move if every(MOVE_EVERY) => {
            let barrier = flip(&scene.moved[0], &mut targets[0]);
            unsafe { list.ResourceBarrier(&[barrier]) };
        }
        Case::MovesApart if every(MOVE_EVERY) => {
            for (moved, target) in scene.moved.iter().zip(targets.iter_mut()) {
                let barrier = flip(moved, target);
                unsafe { list.ResourceBarrier(&[barrier]) };
            }
        }
        Case::MovesTogether if every(MOVE_EVERY) => {
            let barriers: Vec<D3D12_RESOURCE_BARRIER> = scene
                .moved
                .iter()
                .zip(targets.iter_mut())
                .map(|(moved, target)| flip(moved, target))
                .collect();
            unsafe { list.ResourceBarrier(&barriers) };
        }
        Case::MovesSplit if every(MOVE_EVERY) => {
            for (turn, (moved, target)) in (0_u32..).zip(scene.moved.iter().zip(targets.iter_mut()))
            {
                if turn > 0 {
                    scene.stage_arguments(list, turn % 2);
                }
                let barrier = flip(moved, target);
                unsafe { list.ResourceBarrier(&[barrier]) };
            }
        }
        Case::MovesBarriered if every(MOVE_EVERY) => {
            for (turn, (moved, target)) in (0_u32..).zip(scene.moved.iter().zip(targets.iter_mut()))
            {
                if turn > 0 {
                    fetch_after_writes(newer);
                }
                let barrier = flip(moved, target);
                unsafe { list.ResourceBarrier(&[barrier]) };
            }
        }
        Case::OtherTarget if every(MOVE_EVERY) => scene.draw_into(list, Some(0)),
        Case::OtherTarget if after(MOVE_EVERY) => scene.draw_into(list, None),
        Case::MovedTarget if every(MOVE_EVERY) => {
            let barrier = flip(&scene.drawn, &mut moving.drawn);
            unsafe { list.ResourceBarrier(&[barrier]) };
            scene.draw_into(list, Some(1));
        }
        Case::MovedTarget if after(MOVE_EVERY) => {
            scene.draw_into(list, None);
            let barrier = flip(&scene.drawn, &mut moving.drawn);
            unsafe { list.ResourceBarrier(&[barrier]) };
        }
        Case::Barrier32 if every(BARRIER_EVERY) => fetch_after_writes(newer),
        Case::Barrier16 if every(MOVE_EVERY) => fetch_after_writes(newer),
        Case::MoveBehind if every(MOVE_EVERY) => {
            fetch_after_writes(newer);
            let barrier = flip(&scene.moved[0], &mut targets[0]);
            unsafe { list.ResourceBarrier(&[barrier]) };
        }
        Case::MoveLaid if every(MOVE_EVERY) => {
            laid_move(newer, scene.laid.as_ref(), &mut moving.laid, true);
        }
        _ => {}
    }
}

/// The move of `texture` to the other of its two states, sampled or drawn
/// into, as `target` says it is drawn into now, which it then says of the
/// state after.
fn flip(texture: &ID3D12Resource, target: &mut bool) -> D3D12_RESOURCE_BARRIER {
    let barrier = if *target {
        moved(
            texture,
            D3D12_RESOURCE_STATE_RENDER_TARGET,
            D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,
        )
    } else {
        moved(
            texture,
            D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,
            D3D12_RESOURCE_STATE_RENDER_TARGET,
        )
    };
    *target = !*target;
    barrier
}

/// The move of `texture` back to being sampled, as `target` says it is
/// drawn into now, which it then says no more.
fn back(texture: &ID3D12Resource, target: &mut bool) -> D3D12_RESOURCE_BARRIER {
    *target = false;
    moved(
        texture,
        D3D12_RESOURCE_STATE_RENDER_TARGET,
        D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,
    )
}

/// The global barrier from every stage's unordered writes to the argument
/// fetch, as Ravana orders records run as made after what may have written
/// them.
const FETCH_AFTER_WRITES: D3D12_GLOBAL_BARRIER = D3D12_GLOBAL_BARRIER {
    SyncBefore: D3D12_BARRIER_SYNC_ALL,
    SyncAfter: D3D12_BARRIER_SYNC_EXECUTE_INDIRECT,
    AccessBefore: D3D12_BARRIER_ACCESS_UNORDERED_ACCESS,
    AccessAfter: D3D12_BARRIER_ACCESS_INDIRECT_ARGUMENT,
};

/// A group of the barriers `global`.
fn globals(global: &[D3D12_GLOBAL_BARRIER]) -> D3D12_BARRIER_GROUP {
    D3D12_BARRIER_GROUP {
        Type: D3D12_BARRIER_TYPE_GLOBAL,
        NumBarriers: u32::try_from(global.len()).unwrap_or(0),
        Anonymous: D3D12_BARRIER_GROUP_0 {
            pGlobalBarriers: global.as_ptr(),
        },
    }
}

/// [`FETCH_AFTER_WRITES`] on `newer`, in a call of its own.
fn fetch_after_writes(newer: Option<&ID3D12GraphicsCommandList7>) {
    let Some(newer) = newer else {
        return;
    };
    let barrier = [FETCH_AFTER_WRITES];
    unsafe { newer.Barrier(&[globals(&barrier)]) };
}

/// On `newer`, `texture`, made in a barrier layout, moved by a texture
/// barrier to the other of its layouts, sampled or drawn into, as `target`
/// says it is drawn into now, which it then says of the layout after; in
/// the call of [`FETCH_AFTER_WRITES`] when `with_global`.
fn laid_move(
    newer: Option<&ID3D12GraphicsCommandList7>,
    texture: Option<&ID3D12Resource>,
    target: &mut bool,
    with_global: bool,
) {
    let (Some(newer), Some(texture)) = (newer, texture) else {
        return;
    };
    let sampled = (
        D3D12_BARRIER_SYNC_PIXEL_SHADING,
        D3D12_BARRIER_ACCESS_SHADER_RESOURCE,
        D3D12_BARRIER_LAYOUT_SHADER_RESOURCE,
    );
    let drawn = (
        D3D12_BARRIER_SYNC_RENDER_TARGET,
        D3D12_BARRIER_ACCESS_RENDER_TARGET,
        D3D12_BARRIER_LAYOUT_RENDER_TARGET,
    );
    let (from, to) = if *target {
        (drawn, sampled)
    } else {
        (sampled, drawn)
    };
    *target = !*target;
    let barrier = [D3D12_TEXTURE_BARRIER {
        SyncBefore: from.0,
        SyncAfter: to.0,
        AccessBefore: from.1,
        AccessAfter: to.1,
        LayoutBefore: from.2,
        LayoutAfter: to.2,
        pResource: unsafe { std::mem::transmute_copy(texture) },
        Subresources: D3D12_BARRIER_SUBRESOURCE_RANGE {
            IndexOrFirstMipLevel: u32::MAX,
            ..Default::default()
        },
        Flags: D3D12_TEXTURE_BARRIER_FLAG_NONE,
    }];
    let textures = D3D12_BARRIER_GROUP {
        Type: D3D12_BARRIER_TYPE_TEXTURE,
        NumBarriers: 1,
        Anonymous: D3D12_BARRIER_GROUP_0 {
            pTextureBarriers: barrier.as_ptr(),
        },
    };
    let global = [FETCH_AFTER_WRITES];
    if with_global {
        unsafe { newer.Barrier(&[globals(&global), textures]) };
    } else {
        unsafe { newer.Barrier(&[textures]) };
    }
}

/// A case's median microseconds among `measured`, if it ran.
fn of(measured: &[Measured], case: Case) -> Option<f64> {
    measured
        .iter()
        .find(|each| each.case == case)
        .map(|each| each.median)
}

/// A case's median microseconds among `measured`, if it ran, with what it
/// took past `base` over `per` draws, moves or barriers.
fn past(measured: &[Measured], case: Case, base: f64, per: f64) -> Option<(f64, f64)> {
    of(measured, case).map(|total| (total, (total - base) / per))
}

/// The lines telling `measured` of draws of `kind`: the draws' own cases,
/// then the moves and barriers.
fn report(kind: Kind, measured: &[Measured]) -> Vec<String> {
    let mut lines = vec![format!(
        "draws, {}: {DRAWS} a list, the median of {ROUNDS} rounds, microseconds on the card's clock",
        kind.name()
    )];
    let (Some(a), Some(b)) = (of(measured, Case::Direct), of(measured, Case::Indirect)) else {
        return lines;
    };
    let draws = f64::from(DRAWS);
    let noise = measured
        .iter()
        .find(|each| each.case == Case::Indirect)
        .map_or(f64::NAN, |each| each.spread);
    lines.push(format!(
        "A    DispatchMesh each: {a:.1} us, {:.3} us a draw",
        a / draws
    ));
    lines.push(format!(
        "B    ExecuteIndirect of one record each: {b:.1} us, {:+.3} us a draw past A; its rounds spread over {noise:.1} us, {:.3} us a draw",
        (b - a) / draws,
        noise / draws
    ));
    if let Some((total, each)) = past(measured, Case::Tables, b, draws) {
        lines.push(format!(
            "C    B, four tables set before each draw: {total:.1} us, {each:+.3} us a draw past B, {:+.4} us a table",
            each / f64::from(READ)
        ));
    }
    if let Some((total, each)) = past(measured, Case::Constants, b, draws) {
        lines.push(format!(
            "D    B, root constants set before each draw: {total:.1} us, {each:+.3} us a draw past B"
        ));
    }
    let switch = past(measured, Case::Pipelines, b, draws);
    if let Some((total, each)) = switch {
        lines.push(format!(
            "E    B, two pipelines in turn: {total:.1} us, {each:+.3} us a draw past B"
        ));
    }
    if let Some((total, each)) = past(measured, Case::SamePipeline, b, draws) {
        lines.push(format!(
            "Es   B, its one pipeline set again before each draw: {total:.1} us, {each:+.3} us a draw past B"
        ));
    }
    if let Some((total, each)) = past(measured, Case::Rebind, b, draws) {
        lines.push(format!(
            "Er   B, root signature, constants and four tables set again before each draw: {total:.1} us, {each:+.3} us a draw past B"
        ));
    }
    if let Some(long) = of(measured, Case::Long) {
        lines.push(format!(
            "F0   B, programs of about 10,000 instructions: {long:.1} us, {:+.3} us a draw past B",
            (long - b) / draws
        ));
        if let (Some((total, each)), Some((_, light))) =
            (past(measured, Case::LongPipelines, long, draws), switch)
        {
            lines.push(format!(
                "F    F0, two pipelines in turn: {total:.1} us, {each:+.3} us a draw past F0, against {light:+.3} past B for the short ones"
            ));
        }
    }
    if let Some((total, each)) = past(measured, Case::Maxima, b, draws) {
        lines.push(format!(
            "G    B, the maxima set and every slot culled first: {total:.1} us, {each:+.3} us a draw past B"
        ));
    }
    lines.extend(report_moves(measured, b));
    lines
}

/// The lines telling `measured` of the moves and barriers, past case B's
/// `b` microseconds: moves of several textures with nothing but state or
/// barriers between them told by the group and by the texture, and past
/// H1's one move, as the card may take a group for what one move costs;
/// the large target's moves past W0 two a time, and past H1's.
fn report_moves(measured: &[Measured], b: f64) -> Vec<String> {
    let mut lines = Vec::new();
    let times = f64::from(DRAWS / MOVE_EVERY - 1);
    let barriers = f64::from(DRAWS / BARRIER_EVERY - 1);
    let textures = f64::from(u8::try_from(MOVED).unwrap_or(u8::MAX));
    let one = past(measured, Case::Move, b, times);
    if let Some((total, each)) = one {
        lines.push(format!(
            "H1   B, a texture no draw reads moved every {MOVE_EVERY} draws: {total:.1} us, {each:+.2} us a move past B"
        ));
    }
    let single = one.map_or(f64::NAN, |(_, each)| each);
    let apart = past(measured, Case::MovesApart, b, times);
    if let Some((total, each)) = apart {
        lines.push(format!(
            "H3   B, {MOVED} moved every {MOVE_EVERY} draws, a call each: {total:.1} us, {each:+.2} us a group of {MOVED} past B, {:+.2} a texture, {:+.2} past H1's one move",
            each / textures,
            each - single
        ));
    }
    if let Some((total, each)) = past(measured, Case::MovesTogether, b, times) {
        let more = apart.map_or(f64::NAN, |(_, apart)| apart - each);
        lines.push(format!(
            "H3x1 B, the {MOVED} in one call: {total:.1} us, {each:+.2} us a group past B, {:+.2} past H1's one move; a call each costs {more:+.2} us a group more",
            each - single
        ));
    }
    if let Some((total, each)) = past(measured, Case::MovesSplit, b, times) {
        let split = apart.map_or(f64::NAN, |(_, apart)| each - apart);
        lines.push(format!(
            "H3s  B, the {MOVED} a call each, the root constants and a table set between the calls: {total:.1} us, {each:+.2} us a group past B, {split:+.2} past H3, {:+.2} past H1's one move",
            each - single
        ));
    }
    if let Some((total, each)) = past(measured, Case::MovesBarriered, b, times) {
        let split = apart.map_or(f64::NAN, |(_, apart)| each - apart);
        lines.push(format!(
            "H3g  B, the {MOVED} a call each, a global barrier between the calls: {total:.1} us, {each:+.2} us a group past B, {split:+.2} past H3, {:+.2} past H1's one move",
            each - single
        ));
    }
    if let Some((total, each)) = past(measured, Case::Barrier32, b, barriers) {
        lines.push(format!(
            "I    B, a global barrier to the argument fetch every {BARRIER_EVERY} draws: {total:.1} us, {each:+.2} us a barrier past B"
        ));
    }
    if let Some(behind) = of(measured, Case::Barrier16) {
        lines.push(format!(
            "Ib   B, one every {MOVE_EVERY} draws: {behind:.1} us, {:+.2} us a barrier past B",
            (behind - b) / times
        ));
        if let Some((total, each)) = past(measured, Case::MoveBehind, behind, times) {
            lines.push(format!(
                "Hb   Ib, a texture moved right behind each barrier: {total:.1} us, {each:+.2} us a move past Ib"
            ));
        }
        if let Some((total, each)) = past(measured, Case::MoveLaid, behind, times) {
            lines.push(format!(
                "Hl   Ib, a laid texture's layout moved in each barrier's own call: {total:.1} us, {each:+.2} us a move past Ib"
            ));
        }
    }
    if let Some(kept) = of(measured, Case::OtherTarget) {
        lines.push(format!(
            "W0   B, the next draw every {MOVE_EVERY} into a target of {} by {} kept to be drawn into: {kept:.1} us, {:+.2} us a time past B",
            DRAWN.0,
            DRAWN.1,
            (kept - b) / times
        ));
        if let Some((total, each)) = past(measured, Case::MovedTarget, kept, 2.0 * times) {
            lines.push(format!(
                "Hw   W0, that target moved to be drawn into before the draw and back to be sampled after it: {total:.1} us, {each:+.2} us a move past W0, {:+.2} past H1's move of a texture never written",
                each - single
            ));
        }
    }
    lines
}

/// The lists, stamps and buffers of the copy queue's case.
struct Copying {
    /// The copy queue.
    queue: ID3D12CommandQueue,
    /// Its lists, each with its allocator, a call each.
    lists: Vec<(ID3D12CommandAllocator, ID3D12GraphicsCommandList)>,
    /// The direct lists before and after the wait.
    direct: [(ID3D12CommandAllocator, ID3D12GraphicsCommandList); 2],
    /// Where the copies come from.
    source: ID3D12Resource,
    /// Where they go.
    destination: ID3D12Resource,
    /// The fence the direct queue waits on.
    fence: ID3D12Fence,
    /// The last value signalled on it.
    signalled: u64,
    /// The direct queue's stamps: the first list's start and end, the
    /// second's start and end.
    stamps: Stamps,
    /// The copy queue's stamps, at the first copy's start and the last
    /// one's end, where its queues stamp their clock.
    copy_stamps: Option<Stamps>,
}

/// One round of the copy queue's case: the microseconds between the
/// direct lists around a wait for a fence already reached; between them
/// around a wait for the copies; the copy engine's own time; and from the
/// last copy's end to the second direct list's start, where both clocks
/// can be read.
type CopyRound = (f64, f64, Option<f64>, Option<f64>);

/// The copy queue's lines on `card`: J0 and J.
///
/// # Errors
///
/// Returns why the card refused an object or a list.
fn copies(card: &Card) -> Result<Vec<String>> {
    let mut copying = Copying::new(card)?;
    copying.round(card)?;
    let rounds = (0..ROUNDS)
        .map(|_| copying.round(card))
        .collect::<Result<Vec<CopyRound>>>()?;
    let satisfied = median(rounds.iter().map(|round| round.0).collect());
    let waited = median(rounds.iter().map(|round| round.1).collect());
    let engine = rounds
        .iter()
        .map(|round| round.2)
        .collect::<Option<Vec<f64>>>()
        .map(median);
    let release = rounds
        .iter()
        .map(|round| round.3)
        .collect::<Option<Vec<f64>>>()
        .map(median);
    let mut lines = vec![format!(
        "copies: the median of {ROUNDS} rounds, microseconds on the queues' clocks"
    )];
    lines.push(format!(
        "J0   a direct queue's wait for a fence already reached, between two lists: {satisfied:.1} us from the first list's end to the second's start"
    ));
    let copied = f64::from(COPIES);
    let engine_told = engine.map_or_else(
        || String::from("the copy queue stamps no clock"),
        |engine| {
            format!(
                "{engine:.1} us on the copy engine, {:.3} us a copy",
                engine / copied
            )
        },
    );
    lines.push(format!(
        "J    {COPIES} copies of {} KB in {COPY_CALLS} calls: {engine_told}; a direct queue waiting for them from right after they were sent idles {waited:.1} us between its lists",
        COPY_BYTES / 1024
    ));
    if let Some(release) = release {
        lines.push(format!(
            "J    the direct queue's second list starts {release:.1} us after the last copy ends"
        ));
    }
    Ok(lines)
}

impl Copying {
    /// The copy queue, its lists, buffers and stamps on `card`.
    ///
    /// # Errors
    ///
    /// Returns why the card refused an object.
    fn new(card: &Card) -> Result<Self> {
        let device = &card.device;
        let queue = queue(device, D3D12_COMMAND_LIST_TYPE_COPY)?;
        let lists = (0..COPY_CALLS)
            .map(|_| list(device, D3D12_COMMAND_LIST_TYPE_COPY))
            .collect::<Result<Vec<_>>>()?;
        let direct = [
            list(device, D3D12_COMMAND_LIST_TYPE_DIRECT)?,
            list(device, D3D12_COMMAND_LIST_TYPE_DIRECT)?,
        ];
        let bytes = u64::from(COPIES) * COPY_BYTES;
        let source = resource(
            device,
            D3D12_HEAP_TYPE_UPLOAD,
            &buffer(bytes),
            D3D12_RESOURCE_STATE_GENERIC_READ,
            None,
        )?;
        let destination = resource(
            device,
            D3D12_HEAP_TYPE_DEFAULT,
            &buffer(bytes),
            D3D12_RESOURCE_STATE_COMMON,
            None,
        )?;
        let fence: ID3D12Fence =
            unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.context("making a fence")?;
        let stamps = Stamps::new(device, 4, D3D12_QUERY_HEAP_TYPE_TIMESTAMP, card.frequency)?;
        let copy_stamps = if copy_stamps(device) {
            let frequency =
                unsafe { queue.GetTimestampFrequency() }.context("the copy queue's clock")?;
            Some(Stamps::new(
                device,
                2,
                D3D12_QUERY_HEAP_TYPE_COPY_QUEUE_TIMESTAMP,
                frequency,
            )?)
        } else {
            None
        };
        Ok(Self {
            queue,
            lists,
            direct,
            source,
            destination,
            fence,
            signalled: 0,
            stamps,
            copy_stamps,
        })
    }

    /// Records the copy lists: `COPIES` copies of `COPY_BYTES`, the first
    /// list's start and the last one's end stamped where the queue stamps.
    ///
    /// # Errors
    ///
    /// Returns why a list could not be reset or closed.
    fn record_copies(&self) -> Result<()> {
        let each = COPIES / COPY_CALLS;
        let last = self.lists.len().saturating_sub(1);
        for (at, (allocator, list)) in self.lists.iter().enumerate() {
            unsafe { allocator.Reset() }.context("resetting a copy allocator")?;
            unsafe { list.Reset(allocator, None) }.context("resetting a copy list")?;
            if at == 0
                && let Some(stamps) = &self.copy_stamps
            {
                stamps.stamp(list, 0);
            }
            let first = u64::try_from(at).context("copy lists")? * u64::from(each);
            for copy in 0..u64::from(each) {
                let offset = (first + copy) * COPY_BYTES;
                unsafe {
                    list.CopyBufferRegion(
                        &self.destination,
                        offset,
                        &self.source,
                        offset,
                        COPY_BYTES,
                    );
                }
            }
            if at == last
                && let Some(stamps) = &self.copy_stamps
            {
                stamps.stamp(list, 1);
                stamps.resolve(list);
            }
            unsafe { list.Close() }.context("closing a copy list")?;
        }
        Ok(())
    }

    /// Records the two direct lists: the first stamped at its start and
    /// end, the second at its start and end with every stamp resolved.
    ///
    /// # Errors
    ///
    /// Returns why a list could not be reset or closed.
    fn record_direct(&self) -> Result<()> {
        for (at, (allocator, list)) in self.direct.iter().enumerate() {
            let first = u32::try_from(at * 2).context("direct lists")?;
            unsafe { allocator.Reset() }.context("resetting a direct allocator")?;
            unsafe { list.Reset(allocator, None) }.context("resetting a direct list")?;
            self.stamps.stamp(list, first);
            self.stamps.stamp(list, first + 1);
            if at == 1 {
                self.stamps.resolve(list);
            }
            unsafe { list.Close() }.context("closing a direct list")?;
        }
        Ok(())
    }

    /// Sends the direct lists to `card`'s queue with a wait for the fence
    /// to reach `value` between them.
    ///
    /// # Errors
    ///
    /// Returns why a list could not be cast or the wait sent.
    fn send_direct(&self, card: &Card, value: u64) -> Result<()> {
        let [(_, first), (_, second)] = &self.direct;
        let first: ID3D12CommandList = first.cast().context("the first direct list")?;
        let second: ID3D12CommandList = second.cast().context("the second direct list")?;
        unsafe { card.queue.ExecuteCommandLists(&[Some(first)]) };
        unsafe { card.queue.Wait(&self.fence, value) }.context("the direct queue's wait")?;
        unsafe { card.queue.ExecuteCommandLists(&[Some(second)]) };
        Ok(())
    }

    /// One round on `card`: the direct lists around a wait for the fence
    /// as it stands, then around a wait for the copies sent just before.
    ///
    /// # Errors
    ///
    /// Returns why a list could not be recorded or run, or a clock read.
    fn round(&mut self, card: &Card) -> Result<CopyRound> {
        self.record_direct()?;
        self.send_direct(card, self.signalled)?;
        card.finish(&card.queue)?;
        let ticks = self.stamps.ticks()?;
        let satisfied = self.stamps.micros(&ticks, 1, 2);
        self.record_copies()?;
        self.record_direct()?;
        self.signalled += 1;
        for (_, list) in &self.lists {
            let sent: ID3D12CommandList = list.cast().context("a copy list")?;
            unsafe { self.queue.ExecuteCommandLists(&[Some(sent)]) };
        }
        unsafe { self.queue.Signal(&self.fence, self.signalled) }.context("the copies' fence")?;
        self.send_direct(card, self.signalled)?;
        card.finish(&card.queue)?;
        reached(&card.device, &self.fence, self.signalled)?;
        let ticks = self.stamps.ticks()?;
        let waited = self.stamps.micros(&ticks, 1, 2);
        let Some(copy_stamps) = &self.copy_stamps else {
            return Ok((satisfied, waited, None, None));
        };
        let copied = copy_stamps.ticks()?;
        let engine = copy_stamps.micros(&copied, 0, 1);
        let release = released(
            (&card.queue, &self.stamps, ticks.get(2).copied()),
            (&self.queue, copy_stamps, copied.get(1).copied()),
        );
        Ok((satisfied, waited, Some(engine), release))
    }
}

/// A queue, its stamps and the ticks of one of them.
type Stamped<'a> = (&'a ID3D12CommandQueue, &'a Stamps, Option<u64>);

/// The microseconds from the copy queue's stamp `copied` to the direct
/// queue's stamp `direct`, both brought to the processor's clock by each
/// queue's own calibration; none where a clock cannot be read.
fn released(direct: Stamped<'_>, copied: Stamped<'_>) -> Option<f64> {
    let mut processor = 0_i64;
    unsafe { QueryPerformanceFrequency(&raw mut processor) }.ok()?;
    let processor = u64::try_from(processor).ok()?;
    let calibrated = |(queue, stamps, tick): Stamped<'_>| -> Option<(u64, f64)> {
        let (mut card, mut cpu) = (0_u64, 0_u64);
        unsafe { queue.GetClockCalibration(&raw mut card, &raw mut cpu) }.ok()?;
        Some((cpu, micros(card.checked_sub(tick?)?, stamps.frequency)))
    };
    let (direct_cpu, direct_ago) = calibrated(direct)?;
    let (copied_cpu, copied_ago) = calibrated(copied)?;
    let between = if direct_cpu >= copied_cpu {
        micros(direct_cpu - copied_cpu, processor)
    } else {
        -micros(copied_cpu - direct_cpu, processor)
    };
    Some(between - direct_ago + copied_ago)
}

#[cfg(test)]
mod tests {
    use super::{Case, DRAWS, Kind, MOVE_EVERY, Measured, median, report, spread};

    /// The median is the middle of the values, and the spread the most
    /// less the least.
    #[test]
    fn medians_and_spreads() {
        assert!((median(vec![3.0, 1.0, 2.0]) - 2.0).abs() < 1e-9);
        assert!(median(Vec::new()).is_nan());
        assert!((spread(&[4.0, 1.5, 3.0]) - 2.5).abs() < 1e-9);
    }

    /// A device without enhanced barriers runs every case but those that
    /// record them.
    #[test]
    fn barrier_cases_need_enhanced_barriers() {
        assert_eq!(Case::taken(true), Case::ALL);
        let taken = Case::taken(false);
        assert!(taken.iter().all(|case| !case.barriers()));
        assert_eq!(taken.len() + 5, Case::ALL.len());
    }

    /// Each case is told past the case it adds to, a draw, a move or a
    /// barrier at a time: B and C past A and B by a microsecond a draw.
    #[test]
    fn cases_are_told_past_their_base() {
        let draws = f64::from(DRAWS);
        let measured: Vec<Measured> = Case::ALL
            .iter()
            .map(|&case| Measured {
                case,
                median: match case {
                    Case::Direct => draws,
                    Case::Tables => 3.0 * draws,
                    _ => 2.0 * draws,
                },
                spread: 0.0,
            })
            .collect();
        let lines = report(Kind::Small, &measured);
        let told = |start: &str| {
            lines
                .iter()
                .find(|line| line.starts_with(start))
                .cloned()
                .unwrap_or_default()
        };
        assert!(told("B ").contains("+1.000 us a draw past A"));
        assert!(told("C ").contains("+1.000 us a draw past B"));
        assert!(told("Hl ").contains("+0.00 us a move past Ib"));
        assert!(told("Hw ").contains("+0.00 us a move past W0"));
    }

    /// Moves in one place are told by the group: three costing what H1's
    /// one move costs are told at that a group, a third of it a texture and
    /// nothing past H1, called apart or in one call; three with state set
    /// between them costing three moves are told two moves past H3, and
    /// three with barriers between them costing one move nothing past it;
    /// the large target's two moves a time past W0 and past H1.
    #[test]
    fn grouped_moves_are_told_by_the_group() {
        let times = f64::from(DRAWS / MOVE_EVERY - 1);
        let b = 2.0 * f64::from(DRAWS);
        let measured: Vec<Measured> = [
            (Case::Direct, b),
            (Case::Indirect, b),
            (Case::Move, b + 0.9 * times),
            (Case::MovesApart, b + 0.9 * times),
            (Case::MovesTogether, b + 0.9 * times),
            (Case::MovesSplit, b + 2.7 * times),
            (Case::MovesBarriered, b + 0.9 * times),
            (Case::OtherTarget, b + times),
            (Case::MovedTarget, b + times + 2.0 * 1.5 * times),
        ]
        .into_iter()
        .map(|(case, median)| Measured {
            case,
            median,
            spread: 0.0,
        })
        .collect();
        let lines = report(Kind::Small, &measured);
        let told = |start: &str| {
            lines
                .iter()
                .find(|line| line.starts_with(start))
                .cloned()
                .unwrap_or_default()
        };
        assert!(
            told("H3 ").contains(
                "+0.90 us a group of 3 past B, +0.30 a texture, +0.00 past H1's one move"
            )
        );
        assert!(told("H3x1 ").contains("+0.90 us a group past B, +0.00 past H1's one move"));
        assert!(told("H3s ").contains("+2.70 us a group past B, +1.80 past H3, +1.80 past H1"));
        assert!(told("H3g ").contains("+0.90 us a group past B, +0.00 past H3, +0.00 past H1"));
        assert!(told("W0 ").contains("+1.00 us a time past B"));
        assert!(told("Hw ").contains("+1.50 us a move past W0, +0.60 past H1"));
    }
}
