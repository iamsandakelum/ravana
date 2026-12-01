//! Frames shown in the game's window: a flip-model swap chain on the PC's
//! graphics device, driven by the game's own presents from a thread of its
//! own, so the game's render thread never waits on the display. Each frame
//! shows the PC texture behind the game's front buffer, drawn through its
//! source rectangle into its place on the screen at the display's own
//! resolution, scaled to fit and bordered in black. A game that presents its
//! interface as a plane of its own has it drawn over the frame the same way,
//! its colour taken as premultiplied by its alpha, as the console's display
//! blends it. A window that fills its
//! display lets the swap chain go to the display without the desktop
//! composing it, and the route frames take is logged: `presented through:
//! direct scanout` or `composed`. Where the display's refresh rate is a
//! whole multiple of the game's frame rate, frames wait for the refresh and
//! each stays for the same number of refreshes, which needs nothing set.
//! Where it is not and the display has a variable refresh range, each frame
//! goes out as soon as it is presented, so the display refreshes when the
//! game's own frame clock says; with `RAVANA_PRESENT=vsync`, once the card
//! refuses such a present, or on a display without the range, frames wait
//! for the refresh and stay for an uneven number of refreshes. Whoever
//! listens is told the card and the display frames go to, and again when
//! the display or its mode changes.
//!
//! The GPU keeps the order: the game's queue signals when a frame's work is
//! done, the presenter's queue waits for that before drawing the frame and
//! signals once it has, and the game's queue waits for the frame before to
//! be drawn before the work that follows, so a front buffer is never drawn
//! from while the game renders into it again, and a frame the presenter
//! skips never holds either queue.
//!
//! A window nobody can see takes no frames: minimised, behind the lock
//! screen, or on a display that is off. A frame the display has not taken
//! within [`DISPLAY_WAIT_MS`] of being drawn, twice in a row, or a present
//! Windows calls occluded, makes the window unseen: frames are then neither
//! drawn nor presented and nothing waits for the display, so the game keeps
//! its own frame clock. Each frame looks again without waiting, and frames
//! are shown again once the display takes them and a test present finds
//! the window visible.

use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Once, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use ravana_core::Screen;
use windows::Win32::Foundation::{
    CloseHandle, DXGI_STATUS_OCCLUDED, HANDLE, HWND, RECT, WAIT_OBJECT_0,
};
use windows::Win32::Graphics::Direct3D::{D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST, ID3DBlob};
use windows::Win32::Graphics::Direct3D12::{
    D3D_ROOT_SIGNATURE_VERSION_1, D3D12_BLEND, D3D12_BLEND_DESC, D3D12_BLEND_INV_SRC_ALPHA,
    D3D12_BLEND_ONE, D3D12_BLEND_OP_ADD, D3D12_BLEND_ZERO, D3D12_COMMAND_LIST_TYPE_DIRECT,
    D3D12_COMMAND_QUEUE_DESC, D3D12_COMPARISON_FUNC_NEVER, D3D12_CPU_DESCRIPTOR_HANDLE,
    D3D12_CULL_MODE_NONE, D3D12_DESCRIPTOR_HEAP_DESC, D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
    D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, D3D12_DESCRIPTOR_HEAP_TYPE_RTV, D3D12_DESCRIPTOR_RANGE,
    D3D12_DESCRIPTOR_RANGE_TYPE_SRV, D3D12_FENCE_FLAG_NONE, D3D12_FILL_MODE_SOLID,
    D3D12_FILTER_MIN_MAG_MIP_LINEAR, D3D12_GPU_DESCRIPTOR_HANDLE,
    D3D12_GRAPHICS_PIPELINE_STATE_DESC, D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
    D3D12_RASTERIZER_DESC, D3D12_RESOURCE_BARRIER, D3D12_RESOURCE_BARRIER_0,
    D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES, D3D12_RESOURCE_BARRIER_FLAG_NONE,
    D3D12_RESOURCE_BARRIER_TYPE_TRANSITION, D3D12_RESOURCE_STATE_PRESENT,
    D3D12_RESOURCE_STATE_RENDER_TARGET, D3D12_RESOURCE_STATES, D3D12_RESOURCE_TRANSITION_BARRIER,
    D3D12_ROOT_CONSTANTS, D3D12_ROOT_DESCRIPTOR_TABLE, D3D12_ROOT_PARAMETER,
    D3D12_ROOT_PARAMETER_0, D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
    D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE, D3D12_ROOT_SIGNATURE_DESC,
    D3D12_ROOT_SIGNATURE_FLAG_NONE, D3D12_SHADER_BYTECODE, D3D12_SHADER_RESOURCE_VIEW_DESC,
    D3D12_SHADER_RESOURCE_VIEW_DESC_0, D3D12_SHADER_VISIBILITY_PIXEL,
    D3D12_SHADER_VISIBILITY_VERTEX, D3D12_SRV_DIMENSION_TEXTURE2DARRAY, D3D12_STATIC_SAMPLER_DESC,
    D3D12_TEX2D_ARRAY_SRV, D3D12_TEXTURE_ADDRESS_MODE_CLAMP, D3D12_VIEWPORT,
    D3D12SerializeRootSignature, ID3D12CommandAllocator, ID3D12CommandList, ID3D12CommandQueue,
    ID3D12DescriptorHeap, ID3D12Device, ID3D12Fence, ID3D12GraphicsCommandList,
    ID3D12PipelineState, ID3D12Resource, ID3D12RootSignature,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, DXGI_FEATURE_PRESENT_ALLOW_TEARING,
    DXGI_FRAME_PRESENTATION_MODE_COMPOSED, DXGI_FRAME_STATISTICS, DXGI_FRAME_STATISTICS_MEDIA,
    DXGI_MWA_NO_ALT_ENTER, DXGI_PRESENT, DXGI_PRESENT_ALLOW_TEARING, DXGI_PRESENT_TEST,
    DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_CHAIN_FLAG, DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING,
    DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT, DXGI_SWAP_EFFECT_FLIP_DISCARD, DXGI_USAGE,
    DXGI_USAGE_RENDER_TARGET_OUTPUT, DXGI_USAGE_SHADER_INPUT, IDXGIAdapter1, IDXGIFactory1,
    IDXGIFactory2, IDXGIFactory5, IDXGISwapChain2, IDXGISwapChain3, IDXGISwapChainMedia,
};
use windows::Win32::System::Performance::QueryPerformanceFrequency;
use windows::Win32::System::Threading::{
    CreateEventW, INFINITE, WaitForSingleObject, WaitForSingleObjectEx,
};
use windows::Win32::UI::WindowsAndMessaging::{GetClientRect, GetWindowRect};
use windows::core::{HRESULT, Interface};

use crate::host;
use crate::splash::Splash;
use crate::sync::Signalled;
use crate::texture::HostTexture;

/// Buffers the swap chain cycles through.
const BUFFERS: u32 = 3;

/// How long a present waits for the display to take the frame before,
/// once that frame is drawn, in milliseconds.
const DISPLAY_WAIT_MS: u32 = 100;

/// Frames in a row the display may leave untaken before the window counts
/// as unseen.
const UNTAKEN_BEFORE_UNSEEN: u32 = 2;

/// Bytes of the swap chain's buffers.
static CHAIN_BYTES: AtomicU64 = AtomicU64::new(0);

/// Bytes of the swap chain's buffers, at four a pixel.
pub(crate) fn chain_bytes() -> u64 {
    CHAIN_BYTES.load(Ordering::Relaxed)
}

/// How long the presenter waits for the game's queue to submit a frame's
/// signal before it draws the frame as it is.
const SIGNAL_WAIT: Duration = Duration::from_secs(2);

/// Presents between looks at the route frames take to the display, and
/// before the first.
const ROUTE_EVERY: u32 = 150;

/// The times between presents and between frames the display showed, in
/// microseconds, since the heartbeat last took them.
static FRAME_TIMES: Mutex<(Vec<u32>, Vec<u32>)> = Mutex::new((Vec::new(), Vec::new()));

/// How times spread: how many, the median, the 99th percentile and the
/// largest, in microseconds.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Spread {
    /// How many.
    pub(crate) count: usize,
    /// The median.
    pub(crate) p50: u32,
    /// The 99th percentile.
    pub(crate) p99: u32,
    /// The largest.
    pub(crate) largest: u32,
}

/// How `times` spread, sorting them.
fn spread(times: &mut [u32]) -> Spread {
    times.sort_unstable();
    let at = |fraction: usize| {
        times
            .get((times.len() * fraction).div_ceil(100).saturating_sub(1))
            .copied()
            .unwrap_or(0)
    };
    Spread {
        count: times.len(),
        p50: at(50),
        p99: at(99),
        largest: times.last().copied().unwrap_or(0),
    }
}

/// How the times between presents and between frames the display showed
/// spread since the last call; the presenter's lock is held only to take
/// them.
pub(crate) fn frame_times() -> (Spread, Spread) {
    let (mut presents, mut shown) = std::mem::take(&mut *lock(&FRAME_TIMES));
    (spread(&mut presents), spread(&mut shown))
}

/// Ticks of the performance counter per second.
fn ticks_per_second() -> u64 {
    static TICKS: OnceLock<u64> = OnceLock::new();
    *TICKS.get_or_init(|| {
        let mut ticks = 0_i64;
        let _ = unsafe { QueryPerformanceFrequency(&raw mut ticks) };
        u64::try_from(ticks).unwrap_or(0).max(1)
    })
}

/// The colour shown until the game's frames are.
const BLANK: [f32; 4] = [0.0, 0.0, 0.0, 1.0];

/// The programs that draw a plane into a buffer: a triangle covering the
/// viewport, sampling the plane through the rectangle `region` gives in
/// texture coordinates, four samples averaged where it is shown smaller.
/// The frame is drawn opaque; the interface keeps its alpha to be blended.
const BLIT: &str = r"
cbuffer Region : register(b0) { float4 region; };
Texture2D<float4> frame : register(t0);
SamplerState smooth : register(s0);
struct Corner { float4 position : SV_Position; float2 uv : TEXCOORD0; };
Corner vs(uint id : SV_VertexID) {
    float2 at = float2((id << 1) & 2, id & 2);
    Corner corner;
    corner.position = float4(at * float2(2.0, -2.0) + float2(-1.0, 1.0), 0.0, 1.0);
    corner.uv = region.xy + at * (region.zw - region.xy);
    return corner;
}
float4 sampled(float2 uv) {
    float2 size;
    frame.GetDimensions(size.x, size.y);
    float2 step = max(abs(ddx(uv)), abs(ddy(uv)));
    if (step.x * size.x <= 1.0 && step.y * size.y <= 1.0) {
        return frame.SampleLevel(smooth, uv, 0.0);
    }
    float2 quarter = step * 0.25;
    float4 sum = frame.SampleLevel(smooth, uv + float2(-quarter.x, -quarter.y), 0.0)
        + frame.SampleLevel(smooth, uv + float2(quarter.x, -quarter.y), 0.0)
        + frame.SampleLevel(smooth, uv + float2(-quarter.x, quarter.y), 0.0)
        + frame.SampleLevel(smooth, uv + float2(quarter.x, quarter.y), 0.0);
    return sum * 0.25;
}
float4 ps(Corner corner) : SV_Target {
    return float4(sampled(corner.uv).rgb, 1.0);
}
float4 ps_over(Corner corner) : SV_Target {
    return sampled(corner.uv);
}
";

/// A frame to show: the game's frame, the plane behind its front buffer,
/// and the plane of its interface over it when it presents one.
#[derive(Debug, Clone)]
pub(crate) struct Shown {
    /// The game's frame.
    pub(crate) frame: Layer,
    /// The front buffer, as an address, for traces.
    pub(crate) resource: u64,
    /// The interface over the frame, when the game presents it apart.
    pub(crate) over: Option<Layer>,
}

/// A plane to show: a PC texture, the rectangle of it shown in texels, and
/// its place on the screen as fractions of the window.
#[derive(Debug, Clone)]
pub(crate) struct Layer {
    /// The PC texture.
    pub(crate) texture: Arc<HostTexture>,
    /// Left, top, right and bottom of the part shown; the whole when `None`.
    pub(crate) source: Option<[i32; 4]>,
    /// Left, top, right and bottom of its place; the whole window when
    /// `None`.
    pub(crate) place: Option<[f32; 4]>,
}

/// The frames the game has finished and the last one it named.
#[derive(Debug)]
struct Frames {
    /// Frames finished.
    finished: u64,
    /// The last frame named.
    shown: Option<Shown>,
    /// The order value of the last frame finished, when the GPU keeps the
    /// order.
    value: Option<u64>,
}

/// Frames the game has finished, and woken as each one is.
static FRAMES: (Mutex<Frames>, Condvar) = (
    Mutex::new(Frames {
        finished: 0,
        shown: None,
        value: None,
    }),
    Condvar::new(),
);

/// Whether the presenter runs, so the game's queues may wait for it.
static LIVE: AtomicBool = AtomicBool::new(false);

/// Who is told where frames are shown.
static SCREEN_LISTENER: OnceLock<fn(&Screen)> = OnceLock::new();

/// Where frames were last said to be shown.
static SCREEN: Mutex<Option<Screen>> = Mutex::new(None);

/// The fences that order the game's frames with the presenter's draws.
#[derive(Debug)]
pub(crate) struct Order {
    /// Signalled by the game's queue once a frame's work is done.
    finished: Arc<Signalled>,
    /// Signalled by the presenter's queue once it is done with a frame.
    drawn: Arc<Signalled>,
    /// The last order value handed out.
    next: AtomicU64,
}

impl Order {
    /// Takes the next frame's order value.
    pub(crate) fn next(&self) -> u64 {
        self.next.fetch_add(1, Ordering::AcqRel) + 1
    }

    /// The fence the game's queue signals once a frame's work is done.
    pub(crate) fn finished(&self) -> &Arc<Signalled> {
        &self.finished
    }

    /// The fence the presenter's queue signals once it is done with a
    /// frame.
    pub(crate) fn drawn(&self) -> &Arc<Signalled> {
        &self.drawn
    }

    /// Waits on the CPU, up to [`SIGNAL_WAIT`], until the game's queue has
    /// submitted the signal that frame `value`'s work is done, so the
    /// presenter's queue never waits on the GPU for a signal still to come;
    /// whether it has.
    fn await_finished(&self, value: u64) -> bool {
        let started = Instant::now();
        while !self.finished.on_its_way(value) {
            if started.elapsed() >= SIGNAL_WAIT {
                return false;
            }
            std::thread::sleep(Duration::from_micros(250));
        }
        true
    }
}

/// The fences that order frames, made the first time; `None` without a
/// device or while no presenter runs.
pub(crate) fn order() -> Option<&'static Order> {
    static ORDER: OnceLock<Option<Order>> = OnceLock::new();
    if !LIVE.load(Ordering::Acquire) {
        return None;
    }
    ORDER
        .get_or_init(|| {
            let device = host::host()?.device();
            let finished: ID3D12Fence =
                unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.ok()?;
            let drawn: ID3D12Fence =
                unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.ok()?;
            Some(Order {
                finished: Signalled::new(finished, 0),
                drawn: Signalled::new(drawn, 0),
                next: AtomicU64::new(0),
            })
        })
        .as_ref()
}

/// A lock, whether or not a panicking thread held it.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Starts showing frames in `window`, once.
pub(crate) fn start(window: usize) {
    static STARTED: Once = Once::new();
    STARTED.call_once(|| {
        let spawned = std::thread::Builder::new()
            .name(String::from("ravana present"))
            .spawn(move || serve(window));
        if let Err(error) = spawned {
            tracing::error!(target: "d3d12", %error, "no thread to show frames");
        }
    });
}

/// Has `listener` told where frames are shown each time the card, the
/// display or its mode changes, and at once when frames are shown already.
/// Only the first listener counts.
pub(crate) fn on_screen(listener: fn(&Screen)) {
    if SCREEN_LISTENER.set(listener).is_err() {
        return;
    }
    let last = lock(&SCREEN);
    if let Some(screen) = last.as_ref() {
        listener(screen);
    }
}

/// Tells the listener frames are shown on `screen` now, unless they were
/// already.
fn tell_screen(screen: Screen) {
    let mut last = lock(&SCREEN);
    if last.as_ref() == Some(&screen) {
        return;
    }
    if let Some(listener) = SCREEN_LISTENER.get() {
        listener(&screen);
    }
    *last = Some(screen);
}

/// Tells the presenter the game has finished a frame showing `shown`, or
/// the last frame it named when `None`; `value` is the frame's order value
/// when the GPU keeps the order.
pub(crate) fn frame(shown: Option<Shown>, value: Option<u64>) {
    let mut frames = lock(&FRAMES.0);
    frames.finished += 1;
    if shown.is_some() {
        frames.shown = shown;
    }
    if value.is_some() {
        frames.value = value;
    }
    drop(frames);
    FRAMES.1.notify_one();
}

/// The presenter's thread: one frame shown for each the game finishes,
/// skipping those it falls behind on.
fn serve(window: usize) {
    host::keep_on_fast_cores("present");
    let window = HWND(std::ptr::with_exposed_provenance_mut(window));
    let mut presenter = match Presenter::new(window) {
        Ok(presenter) => presenter,
        Err(error) => {
            tracing::error!(target: "d3d12", %error, "frames cannot be shown in the game's window");
            return;
        }
    };
    LIVE.store(true, Ordering::Release);
    let mut finished = 0_u64;
    loop {
        let (frame, value) = {
            let frames = FRAMES
                .1
                .wait_while(lock(&FRAMES.0), |frames| frames.finished == finished)
                .unwrap_or_else(PoisonError::into_inner);
            finished = frames.finished;
            (frames.shown.clone(), frames.value)
        };
        let shown = presenter.present(frame.as_ref(), value);
        presenter.release(value);
        if let Err(error) = shown {
            tracing::warn!(target: "d3d12", %error, "a frame could not be shown");
        }
    }
}

/// The client size of `window`.
fn client_size(window: HWND) -> (u32, u32) {
    let mut area = RECT::default();
    if unsafe { GetClientRect(window, &raw mut area) }.is_err() {
        return (0, 0);
    }
    (
        u32::try_from(area.right - area.left).unwrap_or(0),
        u32::try_from(area.bottom - area.top).unwrap_or(0),
    )
}

/// A barrier moving all of `resource` from `before` to `after`. It does not
/// hold a reference of its own to the resource.
pub(crate) fn transition(
    resource: &ID3D12Resource,
    before: D3D12_RESOURCE_STATES,
    after: D3D12_RESOURCE_STATES,
) -> D3D12_RESOURCE_BARRIER {
    D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            Transition: ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                pResource: unsafe {
                    std::mem::transmute_copy::<ID3D12Resource, ManuallyDrop<Option<ID3D12Resource>>>(
                        resource,
                    )
                },
                Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                StateBefore: before,
                StateAfter: after,
            }),
        },
    }
}

/// The swap chain in the game's window and what drawing into it takes.
struct Presenter {
    /// The window.
    window: HWND,
    /// The device.
    device: ID3D12Device,
    /// The queue frames are shown from.
    queue: ID3D12CommandQueue,
    /// The swap chain.
    swap_chain: IDXGISwapChain3,
    /// Signalled when the display can take another frame.
    waitable: HANDLE,
    /// Render target views of the buffers.
    targets: ID3D12DescriptorHeap,
    /// The size of one render target view.
    target_size: usize,
    /// The swap chain's buffers.
    buffers: Vec<ID3D12Resource>,
    /// An allocator per buffer.
    allocators: Vec<ID3D12CommandAllocator>,
    /// The list frames are recorded in.
    list: ID3D12GraphicsCommandList,
    /// Counts the queue's finished frames.
    fence: ID3D12Fence,
    /// The fence value each buffer's last frame signals.
    pending: Vec<u64>,
    /// The last value signalled.
    signalled: u64,
    /// Set when the fence reaches a value waited for.
    event: HANDLE,
    /// The swap chain's size.
    size: (u32, u32),
    /// The swap chain's flags.
    flags: DXGI_SWAP_CHAIN_FLAG,
    /// What draws frames into the buffers; `None` when it could not be
    /// made, and frames stay black.
    blit: Option<Blit>,
    /// Ravana's logo over the game's start screen, until it is over.
    splash: Option<Splash>,
    /// Whether a frame-latency slot was taken that no present gave back.
    holding: bool,
    /// Whether the window can be seen.
    sight: Sight,
    /// The last order value the presenter's queue signalled done.
    released: u64,
    /// Whether frames may go to the display between its refreshes.
    tearing: Tearing,
    /// How frames go to the display, once it is known.
    pacing: Option<Pacing>,
    /// The factory, to name the display frames go to.
    factory: IDXGIFactory1,
    /// When the last frame was presented.
    last: Option<Instant>,
    /// The present count and time of the last frame the display showed, as
    /// DXGI reports them.
    shown: (u32, i64),
    /// Presents since the route frames take was last looked at.
    since_route: u32,
    /// The graphics card's name.
    card: String,
    /// The route last logged: whether straight to the display, and the
    /// display.
    route: Option<(bool, String)>,
}

/// Whether the window can be seen, and how many frames in a row the
/// display has not taken in time.
#[derive(Debug, Default, Clone, Copy)]
struct Sight {
    /// Whether the window cannot be seen, so frames are not shown and
    /// nothing waits for the display.
    unseen: bool,
    /// Frames in a row the display has not taken in time.
    untaken: u32,
}

/// How frames go to the display.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pacing {
    /// Each waits for the refresh and stays for this many: the display's
    /// rate is that many times the game's.
    Whole(u32),
    /// Each goes out at once, for the display's variable refresh to show it
    /// for as long as the game paced it.
    AtOnce,
    /// Each waits for the refresh and stays for an uneven number of them.
    Uneven,
}

/// The pacing of frames at `rate` a second on a display refreshing
/// `refresh` times a second, with the variable refresh range `range`, where
/// frames may go out between refreshes or not.
fn pacing(rate: f64, refresh: u32, range: Option<(u32, u32)>, between: bool) -> Pacing {
    let refreshes = f64::from(refresh) / rate.max(1.0);
    if let Some(whole) = (1..=refresh).find(|&count| (f64::from(count) - refreshes).abs() < 0.05) {
        return Pacing::Whole(whole);
    }
    if between && range.is_some_and(|(lowest, highest)| lowest < highest) {
        return Pacing::AtOnce;
    }
    Pacing::Uneven
}

/// Whether frames may go to the display between its refreshes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tearing {
    /// The swap chain cannot, or `RAVANA_PRESENT=vsync` asks it not to.
    Never,
    /// It may.
    Allowed,
    /// The card refused a present asking for it, so none asks any more.
    Refused,
}

/// A swap chain of `desc` in `window`, shown from `queue`, its buffers
/// readable by programs too where the card allows it, as the logo on the
/// start screen reads them.
fn chain(
    factory: &IDXGIFactory2,
    queue: &ID3D12CommandQueue,
    window: HWND,
    desc: &DXGI_SWAP_CHAIN_DESC1,
) -> windows::core::Result<IDXGISwapChain3> {
    let readable = DXGI_SWAP_CHAIN_DESC1 {
        BufferUsage: DXGI_USAGE(desc.BufferUsage.0 | DXGI_USAGE_SHADER_INPUT.0),
        ..*desc
    };
    unsafe { factory.CreateSwapChainForHwnd(queue, window, &raw const readable, None, None) }
        .or_else(|_| unsafe { factory.CreateSwapChainForHwnd(queue, window, desc, None, None) })?
        .cast()
}

/// The swap chain's flags: waitable, and showing frames between refreshes
/// where `tearing` says it may.
fn chain_flags(tearing: bool) -> DXGI_SWAP_CHAIN_FLAG {
    let waitable = DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT.0;
    if tearing {
        DXGI_SWAP_CHAIN_FLAG(waitable | DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING.0)
    } else {
        DXGI_SWAP_CHAIN_FLAG(waitable)
    }
}

/// Whether `factory`'s swap chains may show frames between refreshes, as
/// variable refresh and showing frames at once need.
fn allows_tearing(factory: &IDXGIFactory2) -> bool {
    let Ok(factory) = factory.cast::<IDXGIFactory5>() else {
        return false;
    };
    let mut allowed = windows::core::BOOL::default();
    let size = u32::try_from(size_of::<windows::core::BOOL>()).unwrap_or(0);
    let answered = unsafe {
        factory.CheckFeatureSupport(
            DXGI_FEATURE_PRESENT_ALLOW_TEARING,
            (&raw mut allowed).cast(),
            size,
        )
    };
    answered.is_ok() && allowed.as_bool()
}

/// Planes a frame shows at most: the game's frame and its interface.
const PLANES: usize = 2;

/// What draws a frame into a buffer.
struct Blit {
    /// The root signature: the rectangle's four constants, then the plane.
    root: ID3D12RootSignature,
    /// The pipeline that draws the frame.
    pipeline: ID3D12PipelineState,
    /// The pipeline that blends the interface over it.
    over: ID3D12PipelineState,
    /// One view per plane of each buffer, visible to shaders.
    views: ID3D12DescriptorHeap,
    /// Bytes between views.
    view_size: usize,
}

impl Blit {
    /// The programs, root signature and views on `device`.
    fn new(device: &ID3D12Device) -> Result<Self, String> {
        let vertex =
            ravana_d3d::compile_hlsl(BLIT, "vs", "vs_5_1").map_err(|error| error.to_string())?;
        let pixel =
            ravana_d3d::compile_hlsl(BLIT, "ps", "ps_5_1").map_err(|error| error.to_string())?;
        let over = ravana_d3d::compile_hlsl(BLIT, "ps_over", "ps_5_1")
            .map_err(|error| error.to_string())?;
        let root = blit_root(device)?;
        let pipeline = blit_pipeline(device, &root, &vertex, &pixel, D3D12_BLEND_ZERO)?;
        let over = blit_pipeline(device, &root, &vertex, &over, D3D12_BLEND_INV_SRC_ALPHA)?;
        let heap_desc = D3D12_DESCRIPTOR_HEAP_DESC {
            Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
            NumDescriptors: BUFFERS * u32::try_from(PLANES).unwrap_or(1),
            Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
            NodeMask: 0,
        };
        let views: ID3D12DescriptorHeap =
            unsafe { device.CreateDescriptorHeap(&raw const heap_desc) }
                .map_err(|error| error.to_string())?;
        let view_size = usize::try_from(unsafe {
            device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV)
        })
        .unwrap_or(0);
        Ok(Self {
            root,
            pipeline,
            over,
            views,
            view_size,
        })
    }
}

/// A pipeline on `device` drawing with `vertex` and `pixel` under `root`,
/// adding the colour it draws to what the buffer holds scaled by
/// `behind`: zero to cover it, one less the drawn alpha to blend over it.
fn blit_pipeline(
    device: &ID3D12Device,
    root: &ID3D12RootSignature,
    vertex: &[u8],
    pixel: &[u8],
    behind: D3D12_BLEND,
) -> Result<ID3D12PipelineState, String> {
    let desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
        pRootSignature: ManuallyDrop::new(Some(root.clone())),
        VS: D3D12_SHADER_BYTECODE {
            pShaderBytecode: vertex.as_ptr().cast(),
            BytecodeLength: vertex.len(),
        },
        PS: D3D12_SHADER_BYTECODE {
            pShaderBytecode: pixel.as_ptr().cast(),
            BytecodeLength: pixel.len(),
        },
        BlendState: {
            let mut blend = D3D12_BLEND_DESC::default();
            blend.RenderTarget[0].BlendEnable = (behind != D3D12_BLEND_ZERO).into();
            blend.RenderTarget[0].RenderTargetWriteMask = 0xF;
            blend.RenderTarget[0].SrcBlend = D3D12_BLEND_ONE;
            blend.RenderTarget[0].DestBlend = behind;
            blend.RenderTarget[0].BlendOp = D3D12_BLEND_OP_ADD;
            blend.RenderTarget[0].SrcBlendAlpha = D3D12_BLEND_ONE;
            blend.RenderTarget[0].DestBlendAlpha = behind;
            blend.RenderTarget[0].BlendOpAlpha = D3D12_BLEND_OP_ADD;
            blend
        },
        SampleMask: u32::MAX,
        RasterizerState: D3D12_RASTERIZER_DESC {
            FillMode: D3D12_FILL_MODE_SOLID,
            CullMode: D3D12_CULL_MODE_NONE,
            DepthClipEnable: true.into(),
            ..Default::default()
        },
        PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
        NumRenderTargets: 1,
        RTVFormats: std::array::from_fn(|index| {
            if index == 0 {
                DXGI_FORMAT_R8G8B8A8_UNORM
            } else {
                DXGI_FORMAT_UNKNOWN
            }
        }),
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        ..Default::default()
    };
    let pipeline = unsafe { device.CreateGraphicsPipelineState(&raw const desc) };
    drop(ManuallyDrop::into_inner(desc.pRootSignature));
    pipeline.map_err(|error| error.to_string())
}

/// The blit's root signature: four constants for the vertex program, one
/// view for the pixel program, and a bilinear sampler clamped at the edges.
fn blit_root(device: &ID3D12Device) -> Result<ID3D12RootSignature, String> {
    let range = D3D12_DESCRIPTOR_RANGE {
        RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
        NumDescriptors: 1,
        BaseShaderRegister: 0,
        RegisterSpace: 0,
        OffsetInDescriptorsFromTableStart: 0,
    };
    let parameters = [
        D3D12_ROOT_PARAMETER {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
            Anonymous: D3D12_ROOT_PARAMETER_0 {
                Constants: D3D12_ROOT_CONSTANTS {
                    ShaderRegister: 0,
                    RegisterSpace: 0,
                    Num32BitValues: 4,
                },
            },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_VERTEX,
        },
        D3D12_ROOT_PARAMETER {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
            Anonymous: D3D12_ROOT_PARAMETER_0 {
                DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE {
                    NumDescriptorRanges: 1,
                    pDescriptorRanges: &raw const range,
                },
            },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
        },
    ];
    let sampler = D3D12_STATIC_SAMPLER_DESC {
        Filter: D3D12_FILTER_MIN_MAG_MIP_LINEAR,
        AddressU: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        AddressV: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        AddressW: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        MaxAnisotropy: 1,
        ComparisonFunc: D3D12_COMPARISON_FUNC_NEVER,
        MaxLOD: f32::MAX,
        ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
        ..Default::default()
    };
    let desc = D3D12_ROOT_SIGNATURE_DESC {
        NumParameters: 2,
        pParameters: parameters.as_ptr(),
        NumStaticSamplers: 1,
        pStaticSamplers: &raw const sampler,
        Flags: D3D12_ROOT_SIGNATURE_FLAG_NONE,
    };
    let mut blob: Option<ID3DBlob> = None;
    unsafe {
        D3D12SerializeRootSignature(
            &raw const desc,
            D3D_ROOT_SIGNATURE_VERSION_1,
            &raw mut blob,
            None,
        )
    }
    .map_err(|error| error.to_string())?;
    let blob = blob.ok_or_else(|| String::from("no root signature"))?;
    let start = unsafe { blob.GetBufferPointer() }.cast::<u8>();
    let length = unsafe { blob.GetBufferSize() };
    let bytes = unsafe { std::slice::from_raw_parts(start, length) };
    unsafe { device.CreateRootSignature(0, bytes) }.map_err(|error| error.to_string())
}

/// Where a frame of `width` by `height` texels goes in a buffer of
/// `buffer` size inside `place`: as large as fits without stretching,
/// centred.
#[expect(
    clippy::cast_precision_loss,
    reason = "window sizes are far below 2^24"
)]
pub(crate) fn fitted(
    width: f32,
    height: f32,
    buffer: (u32, u32),
    place: [f32; 4],
) -> D3D12_VIEWPORT {
    let (buffer_width, buffer_height) = (buffer.0 as f32, buffer.1 as f32);
    let area = [
        place[0] * buffer_width,
        place[1] * buffer_height,
        (place[2] - place[0]) * buffer_width,
        (place[3] - place[1]) * buffer_height,
    ];
    let scale = (area[2] / width.max(1.0)).min(area[3] / height.max(1.0));
    let (shown_width, shown_height) = (width * scale, height * scale);
    D3D12_VIEWPORT {
        TopLeftX: area[0] + (area[2] - shown_width) / 2.0,
        TopLeftY: area[1] + (area[3] - shown_height) / 2.0,
        Width: shown_width,
        Height: shown_height,
        MinDepth: 0.0,
        MaxDepth: 1.0,
    }
}

impl Presenter {
    /// A swap chain on the PC's graphics device in `window`.
    fn new(window: HWND) -> windows::core::Result<Self> {
        let host = host::host()
            .ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_FAIL))?;
        let device = host.device().clone();
        let queue_desc = D3D12_COMMAND_QUEUE_DESC {
            Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
            ..Default::default()
        };
        let queue: ID3D12CommandQueue =
            unsafe { device.CreateCommandQueue(&raw const queue_desc) }?;
        let factory: IDXGIFactory2 = unsafe { CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)) }?;
        let listed: IDXGIFactory1 = factory.cast()?;
        crate::display::log(&listed);
        let size = client_size(window);
        let size = (size.0.max(1), size.1.max(1));
        let tearing = allows_tearing(&factory);
        let vsync = std::env::var_os("RAVANA_PRESENT").is_some_and(|value| value == "vsync");
        let flags = chain_flags(tearing);
        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: size.0,
            Height: size.1,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: BUFFERS,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
            Flags: flags.0.cast_unsigned(),
            ..Default::default()
        };
        let swap_chain = chain(&factory, &queue, window, &desc)?;
        let parent: IDXGIFactory1 = unsafe { swap_chain.GetParent() }?;
        let _ = unsafe { parent.MakeWindowAssociation(window, DXGI_MWA_NO_ALT_ENTER) };
        let latency: IDXGISwapChain2 = swap_chain.cast()?;
        unsafe { latency.SetMaximumFrameLatency(1) }?;
        let waitable = unsafe { latency.GetFrameLatencyWaitableObject() };
        let heap_desc = D3D12_DESCRIPTOR_HEAP_DESC {
            Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
            NumDescriptors: BUFFERS,
            ..Default::default()
        };
        let targets: ID3D12DescriptorHeap =
            unsafe { device.CreateDescriptorHeap(&raw const heap_desc) }?;
        let target_size = usize::try_from(unsafe {
            device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_RTV)
        })
        .unwrap_or(0);
        let allocators = (0..BUFFERS)
            .map(|_| unsafe { device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT) })
            .collect::<windows::core::Result<Vec<ID3D12CommandAllocator>>>()?;
        let list: ID3D12GraphicsCommandList = unsafe {
            device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocators[0], None)
        }?;
        unsafe { list.Close() }?;
        let fence: ID3D12Fence = unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }?;
        let event = unsafe { CreateEventW(None, false, false, None) }?;
        let mut presenter = Self {
            window,
            device,
            queue,
            swap_chain,
            waitable,
            targets,
            target_size,
            buffers: Vec::new(),
            allocators,
            list,
            fence,
            pending: vec![0; BUFFERS as usize],
            signalled: 0,
            event,
            size,
            flags,
            blit: None,
            splash: None,
            holding: false,
            sight: Sight::default(),
            released: 0,
            tearing: if tearing && !vsync {
                Tearing::Allowed
            } else {
                Tearing::Never
            },
            pacing: None,
            factory: listed,
            last: None,
            shown: (0, 0),
            since_route: 0,
            card: host.name().to_owned(),
            route: None,
        };
        presenter.blit = Blit::new(&presenter.device)
            .inspect_err(|error| tracing::warn!(target: "d3d12", error, "frames cannot be drawn into the window; they stay black"))
            .ok();
        presenter.splash = Splash::new(&presenter.device, BUFFERS as usize);
        presenter.make_targets()?;
        tracing::info!(target: "d3d12", width = size.0, height = size.1, tearing, vsync, "frames are shown in the game's window");
        presenter.note_route();
        Ok(presenter)
    }

    /// The render target view of buffer `index`.
    fn target(&self, index: usize) -> D3D12_CPU_DESCRIPTOR_HANDLE {
        let start = unsafe { self.targets.GetCPUDescriptorHandleForHeapStart() };
        D3D12_CPU_DESCRIPTOR_HANDLE {
            ptr: start.ptr + index * self.target_size,
        }
    }

    /// Takes the swap chain's buffers and makes their render target views.
    fn make_targets(&mut self) -> windows::core::Result<()> {
        self.buffers.clear();
        for index in 0..BUFFERS {
            let buffer: ID3D12Resource = unsafe { self.swap_chain.GetBuffer(index) }?;
            unsafe {
                self.device
                    .CreateRenderTargetView(&buffer, None, self.target(index as usize));
            };
            self.buffers.push(buffer);
        }
        let bytes = self
            .buffers
            .iter()
            .map(|buffer| {
                let desc = unsafe { buffer.GetDesc() };
                desc.Width * u64::from(desc.Height) * 4
            })
            .sum();
        CHAIN_BYTES.store(bytes, Ordering::Relaxed);
        Ok(())
    }

    /// Waits until the fence reaches `value`.
    fn wait_for(&self, value: u64) -> windows::core::Result<()> {
        if unsafe { self.fence.GetCompletedValue() } < value {
            unsafe { self.fence.SetEventOnCompletion(value, self.event) }?;
            let _ = unsafe { WaitForSingleObject(self.event, INFINITE) };
        }
        Ok(())
    }

    /// Follows the window's size: the buffers are remade at the new one.
    /// After a failure the size is unknown, so the next frame tries again.
    fn resize(&mut self, size: (u32, u32)) -> windows::core::Result<()> {
        self.size = (0, 0);
        self.wait_for(self.signalled)?;
        self.buffers.clear();
        unsafe {
            self.swap_chain
                .ResizeBuffers(BUFFERS, size.0, size.1, DXGI_FORMAT_UNKNOWN, self.flags)
        }?;
        self.make_targets()?;
        self.size = size;
        Ok(())
    }

    /// Tells the game's queues the presenter is done with the frame of
    /// order value `value`, once the frame's work is done, if it has not
    /// said so yet.
    fn release(&mut self, value: Option<u64>) {
        let (Some(value), Some(order)) = (value, order()) else {
            return;
        };
        if value <= self.released {
            return;
        }
        if order.await_finished(value) {
            crate::waits::waited_on(order.finished.fence());
            let _ = unsafe { self.queue.Wait(order.finished.fence(), value) };
        }
        let _ = unsafe { self.queue.Signal(order.drawn.fence(), value) };
        order.drawn.submitted(value);
        crate::gate::wake_if_held();
        self.released = value;
    }

    /// Draws `shown` into buffer `index`, the target the list renders to:
    /// the frame, then the interface blended over it; where the frame went,
    /// when it was drawn.
    fn draw(&self, shown: &Shown, index: usize) -> Option<D3D12_VIEWPORT> {
        let blit = self.blit.as_ref()?;
        let viewport = self.draw_layer(blit, &shown.frame, index, 0, &blit.pipeline);
        if let Some(over) = &shown.over {
            self.draw_layer(blit, over, index, 1, &blit.over);
        }
        Some(viewport)
    }

    /// Draws `layer` with `pipeline` into buffer `index`, the target the
    /// list renders to, through the view of the buffer's plane `depth`: 0
    /// for the frame, 1 for the interface; where it went.
    #[expect(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        reason = "texture and window sizes are far below 2^24"
    )]
    fn draw_layer(
        &self,
        blit: &Blit,
        layer: &Layer,
        index: usize,
        depth: usize,
        pipeline: &ID3D12PipelineState,
    ) -> D3D12_VIEWPORT {
        let slot = index * PLANES + depth;
        let texture = layer.texture.resource();
        let desc = unsafe { texture.GetDesc() };
        let (width, height) = (u32::try_from(desc.Width).unwrap_or(u32::MAX), desc.Height);
        let [left, top, right, bottom] = layer
            .source
            .filter(|&[left, top, right, bottom]| {
                0 <= left
                    && left < right
                    && u32::try_from(right).is_ok_and(|right| right <= width)
                    && 0 <= top
                    && top < bottom
                    && u32::try_from(bottom).is_ok_and(|bottom| bottom <= height)
            })
            .unwrap_or([0, 0, width.cast_signed(), height.cast_signed()]);
        let place = layer
            .place
            .filter(|&[left, top, right, bottom]| {
                [left, top, right, bottom]
                    .iter()
                    .all(|value| (0.0..=1.0).contains(value))
                    && left < right
                    && top < bottom
            })
            .unwrap_or([0.0, 0.0, 1.0, 1.0]);
        let format = layer.texture.view_format(0);
        let view = D3D12_SHADER_RESOURCE_VIEW_DESC {
            Format: DXGI_FORMAT(format.cast_signed()),
            ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2DARRAY,
            Shader4ComponentMapping: 0x1688,
            Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                Texture2DArray: D3D12_TEX2D_ARRAY_SRV {
                    MostDetailedMip: 0,
                    MipLevels: 1,
                    FirstArraySlice: 0,
                    ArraySize: 1,
                    PlaneSlice: 0,
                    ResourceMinLODClamp: 0.0,
                },
            },
        };
        let cpu = unsafe { blit.views.GetCPUDescriptorHandleForHeapStart() };
        let gpu = unsafe { blit.views.GetGPUDescriptorHandleForHeapStart() };
        let cpu = D3D12_CPU_DESCRIPTOR_HANDLE {
            ptr: cpu.ptr + slot * blit.view_size,
        };
        let gpu = D3D12_GPU_DESCRIPTOR_HANDLE {
            ptr: gpu.ptr + (slot * blit.view_size) as u64,
        };
        unsafe {
            self.device
                .CreateShaderResourceView(texture, Some(&raw const view), cpu);
        }
        let region = [
            left as f32 / width as f32,
            top as f32 / height as f32,
            right as f32 / width as f32,
            bottom as f32 / height as f32,
        ]
        .map(f32::to_bits);
        let viewport = fitted(
            (right - left) as f32,
            (bottom - top) as f32,
            self.size,
            place,
        );
        let scissor = RECT {
            left: viewport.TopLeftX as i32,
            top: viewport.TopLeftY as i32,
            right: (viewport.TopLeftX + viewport.Width).ceil() as i32,
            bottom: (viewport.TopLeftY + viewport.Height).ceil() as i32,
        };
        let target = self.target(index);
        let list = &self.list;
        unsafe { list.SetGraphicsRootSignature(&blit.root) };
        unsafe { list.SetPipelineState(pipeline) };
        unsafe { list.SetDescriptorHeaps(&[Some(blit.views.clone())]) };
        unsafe { list.SetGraphicsRoot32BitConstants(0, 4, region.as_ptr().cast(), 0) };
        unsafe { list.SetGraphicsRootDescriptorTable(1, gpu) };
        unsafe { list.RSSetViewports(&[viewport]) };
        unsafe { list.RSSetScissorRects(&[scissor]) };
        unsafe { list.OMSetRenderTargets(1, Some(&raw const target), false, None) };
        unsafe { list.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST) };
        unsafe { list.DrawInstanced(3, 1, 0, 0) };
        viewport
    }

    /// Lets the logo on the start screen read what buffer `index`'s last
    /// frame found and free what the card is done with, before the buffer
    /// is recorded again for the game's frame `order`; the logo goes once
    /// it is over.
    fn before_splash(&mut self, index: usize, order: Option<u64>) {
        let Some(splash) = self.splash.as_mut() else {
            return;
        };
        let completed = unsafe { self.fence.GetCompletedValue() };
        if !splash.before(index, completed, order) {
            self.splash = None;
        }
    }

    /// Shows one frame, `shown` drawn into it when there is one, once the
    /// game's work on the frame of order value `value` is done. A window
    /// that cannot be seen shows nothing; a minimised one takes no
    /// frame-latency slot, and a slot taken by a frame that failed or was
    /// not shown is used by the next one.
    fn present(&mut self, shown: Option<&Shown>, value: Option<u64>) -> windows::core::Result<()> {
        let size = client_size(self.window);
        if size.0 == 0 || size.1 == 0 {
            self.see(false);
            return Ok(());
        }
        if !self.holding {
            if !self.take_slot() {
                return Ok(());
            }
            self.holding = true;
        }
        if self.sight.unseen
            && unsafe { self.swap_chain.Present(0, DXGI_PRESENT_TEST) } == DXGI_STATUS_OCCLUDED
        {
            return Ok(());
        }
        self.see(true);
        if size != self.size {
            self.resize(size)?;
        }
        let index = unsafe { self.swap_chain.GetCurrentBackBufferIndex() } as usize;
        let missing = || windows::core::Error::from(windows::Win32::Foundation::E_FAIL);
        self.wait_for(self.pending.get(index).copied().unwrap_or(0))?;
        self.before_splash(index, value);
        let allocator = self.allocators.get(index).ok_or_else(missing)?;
        unsafe { allocator.Reset() }?;
        unsafe { self.list.Reset(allocator, None) }?;
        let buffer = self.buffers.get(index).ok_or_else(missing)?;
        unsafe {
            self.list.ResourceBarrier(&[transition(
                buffer,
                D3D12_RESOURCE_STATE_PRESENT,
                D3D12_RESOURCE_STATE_RENDER_TARGET,
            )]);
        }
        unsafe {
            self.list
                .ClearRenderTargetView(self.target(index), &BLANK, None);
        };
        if let Some(shown) = shown
            && let Some(viewport) = self.draw(shown, index)
            && let Some(splash) = self.splash.as_mut()
        {
            splash.record(&self.list, index, buffer, &viewport, self.signalled + 1);
        }
        unsafe {
            self.list.ResourceBarrier(&[transition(
                buffer,
                D3D12_RESOURCE_STATE_RENDER_TARGET,
                D3D12_RESOURCE_STATE_PRESENT,
            )]);
        }
        unsafe { self.list.Close() }?;
        let list: ID3D12CommandList = self.list.cast()?;
        if let (Some(value), Some(order)) = (value, order())
            && order.await_finished(value)
        {
            crate::waits::waited_on(order.finished.fence());
            unsafe { self.queue.Wait(order.finished.fence(), value) }?;
        }
        unsafe { self.queue.ExecuteCommandLists(&[Some(list)]) };
        if let Some(shown) = shown {
            let (texture, format) = if shown.over.is_some() {
                (buffer, DXGI_FORMAT_R8G8B8A8_UNORM.0.cast_unsigned())
            } else {
                (
                    shown.frame.texture.resource(),
                    shown.frame.texture.view_format(0),
                )
            };
            let screen = shown.over.is_none().then_some(buffer);
            crate::capture::shown(&self.device, &self.queue, texture, format, screen, value);
        }
        self.release(value);
        self.signalled += 1;
        unsafe { self.queue.Signal(&self.fence, self.signalled) }?;
        if let Some(pending) = self.pending.get_mut(index) {
            *pending = self.signalled;
        }
        let status = self.show()?;
        self.holding = false;
        if status == DXGI_STATUS_OCCLUDED {
            self.see(false);
        }
        self.count_present();
        Ok(())
    }

    /// Takes a frame-latency slot: once the frame before is drawn, waits
    /// for the display to take it, at most [`DISPLAY_WAIT_MS`], or not at
    /// all while the window cannot be seen. Whether a slot was taken; the
    /// display leaving frames untaken [`UNTAKEN_BEFORE_UNSEEN`] times in a
    /// row makes the window unseen.
    fn take_slot(&mut self) -> bool {
        let wait = if self.sight.unseen {
            0
        } else {
            let _ = self.wait_for(self.signalled);
            DISPLAY_WAIT_MS
        };
        let taken = unsafe { WaitForSingleObjectEx(self.waitable, wait, true) } == WAIT_OBJECT_0;
        if taken {
            self.sight.untaken = 0;
        } else if !self.sight.unseen {
            self.sight.untaken += 1;
            if self.sight.untaken >= UNTAKEN_BEFORE_UNSEEN {
                self.see(false);
            }
        }
        taken
    }

    /// Notes whether the window can be seen, and logs each change. The
    /// time it was unseen is not counted between frames.
    fn see(&mut self, visible: bool) {
        if self.sight.unseen != visible {
            return;
        }
        self.sight.unseen = !visible;
        self.sight.untaken = 0;
        self.last = None;
        self.shown = (0, 0);
        if visible {
            tracing::info!(target: "d3d12", "the window is visible again");
        } else {
            tracing::info!(target: "d3d12", "the window can't be seen: frames keep the game's pace without the display");
        }
    }

    /// Presents the buffer drawn: at once where the pacing says, else at
    /// the next refresh; the present's status. A present at once the card
    /// refuses is made at the refresh, and none is asked at once again.
    fn show(&mut self) -> windows::core::Result<HRESULT> {
        if self.tearing == Tearing::Allowed && self.pacing == Some(Pacing::AtOnce) {
            let shown = unsafe { self.swap_chain.Present(0, DXGI_PRESENT_ALLOW_TEARING) };
            if shown.is_ok() {
                return Ok(shown);
            }
            tracing::warn!(target: "d3d12", error = %windows::core::Error::from(shown), "vrr: off, the card refused a frame shown at once; frames wait for the refresh from now on");
            self.tearing = Tearing::Refused;
            self.pacing = Some(Pacing::Uneven);
        }
        let shown = unsafe { self.swap_chain.Present(1, DXGI_PRESENT(0)) };
        shown.ok().map(|()| shown)
    }

    /// Counts a present: the time since the one before, the time between
    /// the frames the display showed since, and now and then the route
    /// frames take to the display.
    fn count_present(&mut self) {
        let now = Instant::now();
        let since = self
            .last
            .replace(now)
            .map(|last| u32::try_from(now.duration_since(last).as_micros()).unwrap_or(u32::MAX));
        let mut statistics = DXGI_FRAME_STATISTICS::default();
        let shown = if unsafe { self.swap_chain.GetFrameStatistics(&raw mut statistics) }.is_ok() {
            let (count, time) = self.shown;
            self.shown = (statistics.PresentCount, statistics.SyncQPCTime);
            let frames = u64::from(statistics.PresentCount.saturating_sub(count));
            let ticks = u64::try_from(statistics.SyncQPCTime - time).unwrap_or(0);
            (count != 0 && frames > 0 && ticks > 0).then(|| {
                u32::try_from(ticks * 1_000_000 / ticks_per_second() / frames).unwrap_or(u32::MAX)
            })
        } else {
            None
        };
        ravana_core::vitals::presented(since);
        {
            let mut times = lock(&FRAME_TIMES);
            times.0.extend(since);
            times.1.extend(shown);
        }
        self.since_route += 1;
        if self.since_route >= ROUTE_EVERY {
            self.since_route = 0;
            self.note_route();
        }
    }

    /// Logs the route frames take to the display when it changes: straight
    /// out of the swap chain, which needs the display on the adapter that
    /// draws, a window filling it, and frames the desktop does not compose;
    /// or composed by the desktop first.
    fn note_route(&mut self) {
        let Ok(output) = (unsafe { self.swap_chain.GetContainingOutput() }) else {
            return;
        };
        let Ok(desc) = (unsafe { output.GetDesc() }) else {
            return;
        };
        let device = crate::display::text(&desc.DeviceName);
        let own = unsafe { self.device.GetAdapterLuid() };
        let same_adapter = unsafe { output.GetParent::<IDXGIAdapter1>() }
            .ok()
            .and_then(|adapter| unsafe { adapter.GetDesc1() }.ok())
            .is_some_and(|adapter| {
                adapter.AdapterLuid.LowPart == own.LowPart
                    && adapter.AdapterLuid.HighPart == own.HighPart
            });
        let mut window = RECT::default();
        let fills = unsafe { GetWindowRect(self.window, &raw mut window) }.is_ok()
            && window == desc.DesktopCoordinates;
        let mut media = DXGI_FRAME_STATISTICS_MEDIA::default();
        let composition = self
            .swap_chain
            .cast::<IDXGISwapChainMedia>()
            .ok()
            .and_then(|swap_chain| {
                unsafe { swap_chain.GetFrameStatisticsMedia(&raw mut media) }.ok()
            })
            .map(|()| media.CompositionMode.0);
        let direct =
            same_adapter && fills && composition != Some(DXGI_FRAME_PRESENTATION_MODE_COMPOSED.0);
        let screen = crate::display::named(&self.factory, &device).unwrap_or_default();
        self.choose_pacing(&screen);
        self.note_screen(&device, desc.DesktopCoordinates, &screen.name);
        if self
            .route
            .as_ref()
            .is_some_and(|(was, at)| *was == direct && *at == device)
        {
            return;
        }
        let route = if direct { "direct scanout" } else { "composed" };
        tracing::info!(
            target: "d3d12",
            display = screen.name,
            device,
            adapter = screen.adapter,
            width = screen.size.0,
            height = screen.size.1,
            refresh_hz = screen.refresh,
            variable_hz = ?screen.range.map(|(lowest, highest)| format!("{lowest}-{highest}")),
            same_adapter,
            fills,
            composition = ?composition,
            "presented through: {route}"
        );
        self.route = Some((direct, device));
    }

    /// Tells whoever listens where frames are shown when the card, the
    /// display or its mode changed: on display `device`, covering `area` of
    /// the desktop and named `name` in its EDID.
    fn note_screen(&self, device: &str, area: RECT, name: &str) {
        tell_screen(Screen {
            card: self.card.clone(),
            device: device.to_owned(),
            name: name.to_owned(),
            size: (
                u32::try_from(area.right - area.left).unwrap_or(0),
                u32::try_from(area.bottom - area.top).unwrap_or(0),
            ),
            refresh: crate::display::refresh(device),
        });
    }

    /// Chooses how frames go to `screen`, the display frames go to, at the
    /// game's frame rate, and logs the choice and why when it changes.
    fn choose_pacing(&mut self, screen: &crate::display::Display) {
        let rate = crate::frame::rate();
        let chosen = pacing(
            rate,
            screen.refresh,
            screen.range,
            self.tearing == Tearing::Allowed,
        );
        if self.pacing == Some(chosen) {
            return;
        }
        self.pacing = Some(chosen);
        let refresh = screen.refresh;
        match chosen {
            Pacing::Whole(refreshes) => tracing::info!(
                target: "d3d12",
                "vrr: not needed; {refresh} Hz is {refreshes} refreshes a frame at {rate:.0} fps, so each frame waits for the refresh and shows evenly"
            ),
            Pacing::AtOnce => {
                let (lowest, highest) = screen.range.unwrap_or_default();
                tracing::info!(
                    target: "d3d12",
                    "vrr: on (range {lowest}-{highest}); {refresh} Hz is not a whole number of refreshes a frame at {rate:.0} fps, so each frame goes out at once"
                );
            }
            Pacing::Uneven => {
                let why = match (self.tearing, screen.range) {
                    (Tearing::Never, _) => {
                        "frames wait for the refresh (RAVANA_PRESENT=vsync, or the swap chain cannot do otherwise)"
                    }
                    (Tearing::Refused, _) => "the card refused a frame shown at once",
                    (Tearing::Allowed, _) => "the display gives no variable refresh range",
                };
                tracing::info!(
                    target: "d3d12",
                    "vrr: off; {refresh} Hz is not a whole number of refreshes a frame at {rate:.0} fps and {why}, so frames stay for an uneven number of refreshes"
                );
            }
        }
    }
}

impl Drop for Presenter {
    /// Lets the queue finish and closes the events.
    fn drop(&mut self) {
        let _ = self.wait_for(self.signalled);
        let _ = unsafe { CloseHandle(self.event) };
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use ravana_core::Screen;

    use super::{fitted, lock, on_screen, tell_screen};

    /// The screens the listener was told of.
    static TOLD: Mutex<Vec<Screen>> = Mutex::new(Vec::new());

    /// A listener noting each screen it is told of.
    fn note(screen: &Screen) {
        lock(&TOLD).push(screen.clone());
    }

    /// A listener that comes too late, noting an empty screen if told.
    fn late(_: &Screen) {
        lock(&TOLD).push(Screen::default());
    }

    /// The listener is told where frames were last shown as it starts
    /// listening, then of each change once; only the first listener is.
    #[test]
    fn tells_where_frames_are_shown_once_each() {
        let panel = Screen {
            card: String::from("A Graphics Card"),
            device: String::from(r"\\.\DISPLAY1"),
            name: String::from("A Panel"),
            size: (2560, 1600),
            refresh: 240,
        };
        let slower = Screen {
            refresh: 60,
            ..panel.clone()
        };
        tell_screen(panel.clone());
        on_screen(note);
        on_screen(late);
        tell_screen(panel.clone());
        tell_screen(slower.clone());
        tell_screen(slower.clone());
        assert_eq!(*lock(&TOLD), [panel, slower]);
    }

    /// Frames wait for the refresh where it is a whole multiple of the
    /// game's rate, go out at once where it is not but the display has a
    /// variable range and the swap chain may, and are uneven otherwise.
    #[test]
    fn paces_frames_to_the_display() {
        use super::{Pacing, pacing};
        assert_eq!(pacing(30.0, 60, Some((48, 100)), true), Pacing::Whole(2));
        assert_eq!(pacing(30.0, 240, Some((48, 240)), true), Pacing::Whole(8));
        assert_eq!(pacing(30.0, 59, None, true), Pacing::Whole(2));
        assert_eq!(pacing(30.0, 100, Some((48, 100)), true), Pacing::AtOnce);
        assert_eq!(pacing(30.0, 100, Some((48, 100)), false), Pacing::Uneven);
        assert_eq!(pacing(30.0, 144, None, true), Pacing::Uneven);
    }

    /// A frame keeps its shape: centred with borders on the long sides,
    /// inside its place.
    #[test]
    fn fits_frames() {
        let wide = fitted(3840.0, 2160.0, (2560, 1600), [0.0, 0.0, 1.0, 1.0]);
        assert!((wide.Width - 2560.0).abs() < 0.01);
        assert!((wide.Height - 1440.0).abs() < 0.01);
        assert!((wide.TopLeftY - 80.0).abs() < 0.01);
        let tall = fitted(1000.0, 2000.0, (2000, 1000), [0.5, 0.0, 1.0, 1.0]);
        assert!((tall.Width - 500.0).abs() < 0.01);
        assert!((tall.TopLeftX - 1250.0).abs() < 0.01);
    }
}
