//! Command queues, in the newer console layout the game uses: every slot
//! from `Signal` on sits two later than on older titles, after the GPU and
//! timing markers. The game reads the list type right after the header.
//! Each queue has a PC queue of the same type, made at its first use, that
//! runs the recorded lists, waits and signals in the game's order; without
//! a PC device, work is complete as soon as it is submitted.

use std::ffi::c_void;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

use windows::Win32::Graphics::Direct3D12::ID3D12CommandQueue;
use windows::Win32::System::Performance::QueryPerformanceFrequency;
use windows::core::{GUID, Interface};

use crate::fence::Fence;
use crate::object::{
    E_INVALIDARG, Kind, Object, PAGEABLE, S_OK, SLOTS, Table, add_ref, hand_over, kind,
    missing_slots, query, release, table,
};
use crate::remap::{self, PageRange};
use crate::stats::{Histogram, Summary};
use crate::submit::{HostQueue, Step};
use crate::{record, submit, title};

/// The queue's method table.
static TABLE: Table = Table({
    let mut slots: [*const (); SLOTS] = table(
        missing_slots!(kind::QUEUE),
        query::<QueueState> as *const (),
        add_ref::<QueueState> as *const (),
        release::<QueueState> as *const (),
    );
    slots[10] = execute as *const ();
    slots[11] = marker as *const ();
    slots[12] = marker as *const ();
    slots[13] = marker as *const ();
    slots[14] = marker as *const ();
    slots[15] = marker as *const ();
    slots[16] = signal as *const ();
    slots[17] = wait as *const ();
    slots[18] = timestamp_frequency as *const ();
    slots[19] = clock_calibration as *const ();
    slots[23] = accept as *const ();
    slots[24] = accept as *const ();
    slots[28] = desc as *const ();
    slots[31] = copy_page_mappings as *const ();
    slots[32] = present as *const ();
    slots[34] = signal_x as *const ();
    slots[35] = execute_x as *const ();
    slots[36] = accept as *const ();
    slots[37] = wait_x as *const ();
    slots
});

/// Whether a present has been logged.
static PRESENTED: AtomicBool = AtomicBool::new(false);

/// Whether a page-mapping copy has been logged.
static REMAPPED: AtomicBool = AtomicBool::new(false);

/// Whether a `Signal2X` and a `WaitX` have been logged.
static EXTENDED: [AtomicBool; 2] = [const { AtomicBool::new(false) }; 2];

/// `D3D12_COMMAND_QUEUE_DESC`.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub(crate) struct QueueDesc {
    /// The list type the queue runs.
    kind: u32,
    /// Priority.
    priority: i32,
    /// Flags.
    flags: u32,
    /// Node mask.
    nodes: u32,
}

#[cfg(test)]
impl QueueDesc {
    /// A description of a queue of type `kind` at normal priority.
    pub(crate) const fn of(kind: u32) -> Self {
        Self {
            kind,
            priority: 0,
            flags: 0,
            nodes: 0,
        }
    }
}

/// The console's description for `CreateCommandQueueX`: an engine or pipe
/// and a queue on it in place of priority and node mask.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub(crate) struct QueueDescX {
    /// The list type the queue runs.
    kind: u32,
    /// Flags.
    flags: u32,
    /// The engine or compute pipe.
    engine: u32,
    /// The queue on it.
    queue: u32,
}

/// A command queue.
#[repr(C)]
#[derive(Debug)]
pub(crate) struct QueueState {
    /// The list type, which the game reads at offset 0x10.
    kind: u32,
    /// The description.
    desc: QueueDesc,
    /// The PC queue, made at the first use; `None` without a device.
    host: OnceLock<Option<&'static HostQueue>>,
}

impl QueueState {
    /// The PC queue, made the first time once work can run on the GPU.
    fn host(&self) -> Option<&'static HostQueue> {
        *self.host.get_or_init(|| {
            if !submit::ready() {
                return None;
            }
            HostQueue::new(self.desc.kind, self.desc.priority)
        })
    }
}

impl Kind for QueueState {
    const IIDS: &'static [GUID] = &[
        PAGEABLE[0],
        PAGEABLE[1],
        PAGEABLE[2],
        PAGEABLE[3],
        ID3D12CommandQueue::IID,
    ];
}

/// Makes a queue for `desc`.
///
/// # Safety
///
/// `iid` is null or an interface id; `out` is null or room for a pointer.
unsafe fn make(desc: QueueDesc, iid: *const GUID, out: *mut *mut c_void) -> i32 {
    tracing::debug!(target: "d3d12", kind = desc.kind, "command queue made");
    let queue = Object::create(
        &TABLE,
        QueueState {
            kind: desc.kind,
            desc,
            host: OnceLock::new(),
        },
    );
    unsafe { hand_over::<QueueState>(queue, iid, out) }
}

/// `CreateCommandQueue(desc, iid, out)`.
///
/// # Safety
///
/// `desc` is null or a description; `iid` is null or an interface id;
/// `out` is null or room for a pointer.
pub(crate) unsafe extern "system" fn create(
    _device: *mut c_void,
    desc: *const QueueDesc,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    if desc.is_null() {
        return E_INVALIDARG;
    }
    let desc = unsafe { desc.read_unaligned() };
    unsafe { make(desc, iid, out) }
}

/// `CreateCommandQueueX(desc, iid, out)`: the host picks engines itself.
///
/// # Safety
///
/// `desc` is null or a console description; `iid` is null or an
/// interface id; `out` is null or room for a pointer.
pub(crate) unsafe extern "system" fn create_x(
    _device: *mut c_void,
    desc: *const QueueDescX,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    if desc.is_null() {
        return E_INVALIDARG;
    }
    let console = unsafe { desc.read_unaligned() };
    let desc = QueueDesc {
        kind: console.kind,
        priority: 0,
        flags: console.flags,
        nodes: 0,
    };
    unsafe { make(desc, iid, out) }
}

/// Runs the `count` closed lists at `lists` on the PC queue of the queue
/// at `this`: their parts in order, with their waits and signals, then the
/// queue's timeline, which each list keeps as when its memory is free.
///
/// # Safety
///
/// `this` is a queue of Ravana's; `lists` points to `count` lists of
/// Ravana's, or is null.
unsafe fn submit_lists(this: *mut c_void, count: u32, lists: *const *mut c_void) {
    let queue = unsafe { Object::<QueueState>::get(this) };
    let Some(host) = queue.host() else {
        return;
    };
    let lists: &[*mut c_void] = match usize::try_from(count) {
        Ok(count) if count > 0 && !lists.is_null() => unsafe {
            std::slice::from_raw_parts(lists, count)
        },
        _ => &[],
    };
    let recorders: Vec<usize> = lists
        .iter()
        .filter(|list| !list.is_null())
        .map(|&list| unsafe { crate::list::recorder_address(list) })
        .collect();
    let traced = recorders.iter().fold(false, |any, &recorder| {
        crate::trace::take_traced_list(recorder) | any
    });
    let mut steps = Vec::with_capacity(lists.len() + 1);
    let mut batch = Vec::with_capacity(lists.len());
    for &list in lists.iter().filter(|list| !list.is_null()) {
        unsafe { crate::list::steps(list, &mut steps, &mut batch) };
    }
    record::flush(&mut steps, &mut batch);
    if traced {
        tracing::debug!(
            target: "d3d12",
            queue = host.index(),
            lists = ?recorders.iter().map(|recorder| format!("{recorder:#x}")).collect::<Vec<_>>(),
            steps = ?steps.iter().map(submit::describe).collect::<Vec<_>>(),
            "traced submission"
        );
    }
    crate::refresh::submitted();
    let value = host.submit(steps);
    for &list in lists.iter().filter(|list| !list.is_null()) {
        unsafe { crate::list::submitted(list, host.index(), value) };
    }
}

/// `ExecuteCommandLists(count, lists)`.
///
/// # Safety
///
/// As [`submit_lists`].
unsafe extern "system" fn execute(this: *mut c_void, count: u32, lists: *const *mut c_void) {
    unsafe { submit_lists(this, count, lists) };
}

/// `ExecuteCommandLists2X(count, lists, frame token, flags)`.
///
/// # Safety
///
/// As [`submit_lists`].
unsafe extern "system" fn execute_x(
    this: *mut c_void,
    count: u32,
    lists: *const *mut c_void,
    _token: u64,
    _flags: u32,
) {
    unsafe { submit_lists(this, count, lists) };
}

/// Markers and events for tools: nothing to do.
extern "system" fn marker(_this: *mut c_void) {}

/// Console scheduling controls: accepted.
extern "system" fn accept(_this: *mut c_void) -> i32 {
    S_OK
}

/// `Signal(fence, value)`: the fence's value is written once everything
/// submitted before is done, then its PC fence is signalled.
///
/// # Safety
///
/// `this` is a queue of Ravana's; `fence` is null or a fence of Ravana's.
unsafe extern "system" fn signal(this: *mut c_void, fence: *mut c_void, value: u64) -> i32 {
    let queue = unsafe { Object::<QueueState>::get(this) };
    let Some(fence) = (unsafe { Fence::of(fence) }) else {
        return S_OK;
    };
    if crate::trace::queue_op_traced() {
        tracing::debug!(
            target: "d3d12",
            queue = queue.host().map(HostQueue::index),
            fence = format_args!("{:#x}", fence.value_address()),
            value,
            "traced signal"
        );
    }
    match queue.host() {
        Some(host) => {
            host.submit([record::value_step(fence, value)]);
        }
        None => fence.store(value),
    }
    S_OK
}

/// `Signal2X(fence, value, bottom sync, top sync)`: as [`signal`]; the
/// sync arguments of the first call are logged.
///
/// # Safety
///
/// As [`signal`].
unsafe extern "system" fn signal_x(
    this: *mut c_void,
    fence: *mut c_void,
    value: u64,
    bottom: *const c_void,
    top: *const c_void,
) -> i32 {
    if !EXTENDED[0].swap(true, Ordering::Relaxed) {
        tracing::debug!(target: "d3d12", ?bottom, ?top, "Signal2X sync arguments");
    }
    unsafe { signal(this, fence, value) }
}

/// `Wait(fence, value)`: the PC queue waits on the GPU until the fence's
/// PC fence reaches `value`.
///
/// # Safety
///
/// `this` is a queue of Ravana's; `fence` is null or a fence of Ravana's.
unsafe extern "system" fn wait(this: *mut c_void, fence: *mut c_void, value: u64) -> i32 {
    let queue = unsafe { Object::<QueueState>::get(this) };
    let Some(fence) = (unsafe { Fence::of(fence) }) else {
        return S_OK;
    };
    if crate::trace::queue_op_traced() {
        tracing::debug!(
            target: "d3d12",
            queue = queue.host().map(HostQueue::index),
            fence = format_args!("{:#x}", fence.value_address()),
            value,
            reached = fence.value(),
            "traced wait"
        );
    }
    if fence.value() >= value {
        return S_OK;
    }
    if let (Some(host), Some(pc)) = (queue.host(), fence.host()) {
        host.submit([Step::Wait(pc, value)]);
    }
    S_OK
}

/// `WaitX(fence, value, top sync)`: as [`wait`]; the sync argument of the
/// first call is logged.
///
/// # Safety
///
/// As [`wait`].
unsafe extern "system" fn wait_x(
    this: *mut c_void,
    fence: *mut c_void,
    value: u64,
    top: *const c_void,
) -> i32 {
    if !EXTENDED[1].swap(true, Ordering::Relaxed) {
        tracing::debug!(target: "d3d12", ?top, "WaitX sync argument");
    }
    unsafe { wait(this, fence, value) }
}

/// `GetTimestampFrequency`: the PC queue's, which the GPU timestamps the
/// game's queries take count in; the performance counter's rate without a
/// PC queue.
///
/// # Safety
///
/// `this` is a queue of Ravana's; `out` is null or room for a value.
unsafe extern "system" fn timestamp_frequency(this: *mut c_void, out: *mut u64) -> i32 {
    if out.is_null() {
        return E_INVALIDARG;
    }
    let queue = unsafe { Object::<QueueState>::get(this) };
    let pc = queue
        .host()
        .and_then(|host| unsafe { host.queue().GetTimestampFrequency() }.ok());
    let frequency = pc.unwrap_or_else(|| {
        let mut frequency = 0_i64;
        let _ = unsafe { QueryPerformanceFrequency(&raw mut frequency) };
        frequency.cast_unsigned()
    });
    unsafe { out.write_unaligned(frequency) };
    S_OK
}

/// `GetClockCalibration(gpu, cpu)`: the PC queue's GPU timestamp and the
/// performance counter at the same moment; the performance counter for
/// both without a PC queue.
///
/// # Safety
///
/// `this` is a queue of Ravana's; both are null or room for a value.
unsafe extern "system" fn clock_calibration(
    this: *mut c_void,
    gpu: *mut u64,
    cpu: *mut u64,
) -> i32 {
    if gpu.is_null() || cpu.is_null() {
        return E_INVALIDARG;
    }
    let queue = unsafe { Object::<QueueState>::get(this) };
    let mut times = (0_u64, 0_u64);
    let calibrated = queue.host().is_some_and(|host| {
        unsafe {
            host.queue()
                .GetClockCalibration(&raw mut times.0, &raw mut times.1)
        }
        .is_ok()
    });
    if !calibrated {
        let mut now = 0_i64;
        let _ =
            unsafe { windows::Win32::System::Performance::QueryPerformanceCounter(&raw mut now) };
        times = (now.cast_unsigned(), now.cast_unsigned());
    }
    unsafe { gpu.write_unaligned(times.0) };
    unsafe { cpu.write_unaligned(times.1) };
    S_OK
}

/// `GetDesc`, through the hidden pointer after `this`.
///
/// # Safety
///
/// `this` is a queue of Ravana's; `out` is null or room for a description.
unsafe extern "system" fn desc(this: *mut c_void, out: *mut QueueDesc) -> *mut QueueDesc {
    if !out.is_null() {
        let queue = unsafe { Object::<QueueState>::get(this) };
        unsafe { out.write_unaligned(queue.desc) };
    }
    out
}

/// `CopyPageMappingsBatchX(count, batches, pool, pool pages, flags)`: the
/// page directory's twin takes the batches' entries at the call, and its
/// GPU copy takes them in the queue's order; without a PC queue, at once.
/// Textures in the pages remapped are filled again, or made once they are
/// all mapped.
///
/// # Safety
///
/// `this` is a queue of Ravana's; `batches` points to `count` batches of
/// the game's, or is null.
unsafe extern "system" fn copy_page_mappings(
    this: *mut c_void,
    count: u32,
    batches: *const remap::Batch,
    pool: u64,
    pool_pages: u32,
    _flags: u32,
) -> i32 {
    let Some(read) = (unsafe { remap::read_batches(count, batches) }) else {
        return E_INVALIDARG;
    };
    let batches: Vec<(u64, &[PageRange])> = read
        .iter()
        .map(|(destination, ranges)| (*destination, ranges.as_slice()))
        .collect();
    let title = title::title();
    let plan = title.remap(&batches, pool, pool_pages);
    for &(destination, ranges) in &batches {
        let pages: u64 = ranges.iter().map(|range| u64::from(range.count)).sum();
        crate::partial::remapped(destination, pages << crate::directory::PAGE_BITS);
    }
    let queue = unsafe { Object::<QueueState>::get(this) };
    let pages = plan.pages();
    let refused = plan.refused();
    crate::ledger::census::remapped(pages);
    for (destination, ranges) in &batches {
        let remapped: u64 = ranges.iter().map(|range| u64::from(range.count)).sum();
        crate::refresh::touched(*destination, remapped << crate::directory::PAGE_BITS);
    }
    match queue.host() {
        Some(host) => {
            host.submit([Step::Remap(plan)]);
        }
        None => plan.apply_now(title.directory()),
    }
    if !REMAPPED.swap(true, Ordering::Relaxed) {
        tracing::info!(
            target: "d3d12",
            batches = count,
            pages,
            refused,
            registered_pool = remap::is_pool(pool),
            "the game remaps GPU pages"
        );
    }
    S_OK
}

/// `PresentX(planes, plane parameters, parameters)`: the presenter shows
/// the first plane's texture, and the second's over it, once the queue has
/// done the frame's work, and
/// the queue's later work waits until the presenter is done with the frame
/// before. The frame's signal comes first, so a frame the presenter skips
/// never holds the queue. Every few seconds the frames presented and their
/// rate are logged, so a game that runs can be told from one that waits.
///
/// # Safety
///
/// `this` is a queue of Ravana's; `plane_parameters` is null or points to
/// `planes` planes.
unsafe extern "system" fn present(
    this: *mut c_void,
    planes: u32,
    plane_parameters: *const Plane,
    _parameters: *const c_void,
) -> i32 {
    if !PRESENTED.swap(true, Ordering::Relaxed) {
        tracing::info!(target: "d3d12", planes, "the game presented its first frame");
    }
    heartbeat();
    crate::vram::presented();
    let shown = unsafe { shown(planes, plane_parameters) };
    let queue = unsafe { Object::<QueueState>::get(this) };
    let value = match (queue.host(), crate::present::order()) {
        (Some(host), Some(order)) => {
            let value = order.next();
            let recorded = record::draws_recorded();
            crate::capture::presented(
                value,
                recorded - DRAWS_AT_PRESENT.swap(recorded, Ordering::Relaxed),
            );
            if let Some(traced) = crate::trace::presented(value) {
                log_traced(value, shown.as_ref(), &traced.touched);
                crate::capture::touched(host, value, traced.touched);
                crate::capture::checkpoints(value, traced.checkpoints, traced.snapshots);
            }
            let mut steps = Vec::with_capacity(2);
            steps.push(Step::Signal(order.finished().clone(), value));
            if value > 1 {
                steps.push(Step::Wait(order.drawn().clone(), value - 1));
            }
            host.submit(steps);
            Some(value)
        }
        _ => None,
    };
    crate::present::frame(shown, value);
    S_OK
}

/// Logs what the traced frame `number` wrote, and whether the front buffer
/// it presents, `shown`, is among it.
fn log_traced(
    number: u64,
    shown: Option<&crate::present::Shown>,
    touched: &[crate::trace::Touched],
) {
    let front = shown.map(|shown| shown.resource);
    let written = touched
        .iter()
        .find(|touched| Some(touched.resource) == front)
        .map(|touched| touched.how);
    let textures: Vec<String> = touched
        .iter()
        .map(|touched| format!("{:#x} {}", touched.resource, touched.how))
        .collect();
    tracing::debug!(
        target: "d3d12",
        frame = number,
        front = ?front.map(|front| format!("{front:#x}")),
        front_written = ?written,
        ?textures,
        "a traced frame was presented"
    );
}

/// One plane of `PresentX`: what it shows and where.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub(crate) struct Plane {
    /// The game's own token for it.
    token: u64,
    /// The resources it shows.
    count: u32,
    /// Those resources.
    resources: *const *mut c_void,
    /// A source rectangle per resource, in texels: left, top, right and
    /// bottom; null for the whole.
    source: *const [i32; 4],
    /// Its place on the screen as fractions of it; null for the whole.
    place: *const [f32; 4],
    /// Its colour space.
    colour_space: u32,
    /// Further options.
    options: [u32; 7],
}

const _: () = assert!(size_of::<Plane>() == 72);

/// The number of planes the game presented last.
static PLANES: AtomicU32 = AtomicU32::new(0);

/// Draws and dispatches recorded when the game last presented.
static DRAWS_AT_PRESENT: AtomicU64 = AtomicU64::new(0);

/// What the `planes` planes at `plane` show: the first plane's first
/// resource, and the second's over it when it has one of its own, each when
/// it has a PC texture. Each time the number of planes changes, what they
/// show is logged.
///
/// # Safety
///
/// `plane` is null or points to `planes` planes whose pointers are null or
/// valid.
unsafe fn shown(planes: u32, plane: *const Plane) -> Option<crate::present::Shown> {
    if planes == 0 || plane.is_null() {
        return None;
    }
    let first = unsafe { plane.read_unaligned() };
    let (resource, frame) = unsafe { layer(&first) }?;
    let over = if planes > 1 {
        let second = unsafe { plane.add(1) };
        let second = unsafe { second.read_unaligned() };
        unsafe { layer(&second) }
            .filter(|(over, _)| *over != resource)
            .map(|(_, over)| over)
    } else {
        None
    };
    if PLANES.swap(planes, Ordering::Relaxed) != planes {
        tracing::info!(
            target: "d3d12",
            planes,
            frame = %described(&frame),
            interface = %over.as_ref().map_or_else(|| String::from("none"), described),
            "the game presents a number of planes"
        );
    }
    Some(crate::present::Shown {
        frame,
        resource,
        over,
    })
}

/// The first resource `plane` shows, as an address, and its plane to show
/// when it has a PC texture.
///
/// # Safety
///
/// `plane`'s pointers are null or valid.
unsafe fn layer(plane: &Plane) -> Option<(u64, crate::present::Layer)> {
    if plane.count == 0 || plane.resources.is_null() {
        return None;
    }
    let resource = unsafe { plane.resources.read_unaligned() };
    let texture = unsafe { crate::resource::written_texture(resource) }
        .or_else(|| unsafe { crate::residency::presented(resource) })?;
    let source = (!plane.source.is_null()).then(|| unsafe { plane.source.read_unaligned() });
    let screen = (!plane.place.is_null()).then(|| unsafe { plane.place.read_unaligned() });
    Some((
        resource.addr() as u64,
        crate::present::Layer {
            texture,
            source,
            place: screen,
        },
    ))
}

/// `layer` in words: its texture's size and format, the part shown and
/// its place.
fn described(layer: &crate::present::Layer) -> String {
    let desc = unsafe { layer.texture.resource().GetDesc() };
    format!(
        "{}x{} format {} from {:?} at {:?}",
        desc.Width, desc.Height, desc.Format.0, layer.source, layer.place
    )
}

/// How many of the busiest dropped list calls a heartbeat names.
const DROPPED_SHOWN: usize = 12;

/// The longest a frame's draws and dispatches waited for pipelines since
/// the last heartbeat, in microseconds.
static FRAME_WAIT_MOST: AtomicU64 = AtomicU64::new(0);

/// Frames whose draws or dispatches waited for a pipeline since the last
/// heartbeat.
static FRAMES_WAITING: AtomicU64 = AtomicU64::new(0);

/// `value` as a float, for the log.
#[expect(
    clippy::cast_precision_loss,
    reason = "times are logged, not computed with"
)]
fn f64_of(value: u64) -> f64 {
    value as f64
}

/// What is told the frame rate and the draws a frame at each heartbeat,
/// for the window's title.
static RATE_LISTENER: OnceLock<fn(f64, f64)> = OnceLock::new();

/// Has `listener` told the frame rate and the draws a frame at each
/// heartbeat. Only the first listener counts.
pub fn on_rate(listener: fn(f64, f64)) {
    let _ = RATE_LISTENER.set(listener);
}

/// Counts a present for the pipeline waits and the heartbeat, which the
/// heartbeat's own thread logs (`crate::beat`).
fn heartbeat() {
    crate::pipeline::next_frame();
    record::collect_times();
    let waited = crate::pipeline::take_frame_wait();
    FRAME_WAIT_MOST.fetch_max(waited, Ordering::Relaxed);
    if waited > 0 {
        FRAMES_WAITING.fetch_add(1, Ordering::Relaxed);
    }
    crate::beat::presented();
}

/// Logs the heartbeat of `window` on the heartbeat's thread: the frame
/// rate and times, list calls dropped, submissions, draws, memory in use and
/// textures. It also frees the retired arenas that are due, which is safe
/// from any thread: `Title::reclaim` holds the book's lock and frees only
/// what the queues, the opener and the grace have passed.
pub(crate) fn log_heartbeat(window: crate::beat::Window) {
    let presented = window.presented;
    let (presents, shown) = crate::present::frame_times();
    let wait_most = FRAME_WAIT_MOST.swap(0, Ordering::Relaxed);
    let waiting = FRAMES_WAITING.swap(0, Ordering::Relaxed);
    let ms = |micros: u32| format!("{:.2}", f64::from(micros) / 1000.0);
    tracing::info!(
        target: "d3d12",
        frames = window.frames,
        fps = format_args!("{:.1}", window.rate),
        frame_ms_p50 = ms(presents.p50),
        frame_ms_p99 = ms(presents.p99),
        frame_ms_max = ms(presents.largest),
        shown_ms_p50 = ms(shown.p50),
        shown_ms_p99 = ms(shown.p99),
        shown = shown.count,
        pipeline_wait_ms_most = format_args!("{:.1}", f64_of(wait_most) / 1000.0),
        frames_waiting = waiting,
        heartbeat_us = window.took,
        "frames presented"
    );
    log_dropped(presented);
    log_submissions(presented);
    let draws = log_draws(presented);
    if let Some(listener) = RATE_LISTENER.get() {
        listener(window.rate, draws);
    }
    record::log_times(presented);
    tracing::info!(
        target: "d3d12",
        memory = crate::pressure::figures(),
        held = crate::pressure::held(),
        "memory in use"
    );
    crate::ledger::log();
    crate::mirror::census_once();
    crate::pressure::census();
    let freed = title::title().reclaim();
    if freed > 0 {
        tracing::debug!(target: "d3d12", freed, "retired arenas freed");
    }
    let made = crate::texture::made();
    if made.textures > 0 {
        tracing::info!(
            target: "d3d12",
            textures = made.textures,
            ms = made.micros / 1000,
            slowest_ms = made.slowest / 1000,
            device_wait_ms = made.waited / 1000,
            placed = made.placed,
            placed_us = made.placed_micros,
            "PC textures made"
        );
    }
    let views = crate::descriptor::texture_views();
    if views.named + views.unnamed > 0 {
        let forecast = crate::residency::forecast();
        tracing::info!(
            target: "d3d12",
            named = views.named,
            of_nothing = views.unnamed,
            unfit = views.unfit,
            groups = views.groups,
            placed = views.placed.made,
            placed_aliased = views.placed.aliased,
            placed_hidden = views.placed.hidden,
            from_level_1_plus = forecast.by_level.iter().skip(1).sum::<u64>(),
            groups_by_first_level = format_args!("{:?}", forecast.by_level),
            forecast_whole_mib = forecast.whole >> 20,
            forecast_held_mib = forecast.held >> 20,
            "texture views written"
        );
    }
    let uploaded = crate::upload::uploaded();
    if uploaded.textures + uploaded.unreadable + uploaded.unchanged + uploaded.skipped > 0 {
        tracing::info!(
            target: "d3d12",
            textures = uploaded.textures,
            mib = uploaded.bytes >> 20,
            unreadable = uploaded.unreadable,
            unchanged = uploaded.unchanged,
            skipped = uploaded.skipped,
            sampled = uploaded.sampled,
            outrun = uploaded.outrun,
            partial = uploaded.partial,
            waiting = crate::partial::waiting(),
            ms = uploaded.micros / 1000,
            "textures uploaded"
        );
    }
    crate::transfer::log(presented);
}

/// Logs the submissions to the PC's queues over the last `frames` frames:
/// how many and how long they took, the parts recorded, values written,
/// gates, rescues and how long signals took to reach the CPU.
fn log_submissions(frames: u32) {
    let times = submit::SUBMIT_TIMES.take();
    if times.count == 0 || frames == 0 {
        return;
    }
    let (unresolved, parts, broken) = record::counts();
    let (written, mirrored) = submit::values();
    let (rescues, gates, mut latencies) = crate::gate::counts();
    latencies.sort_unstable();
    let latency = |fraction: usize| {
        latencies
            .get((latencies.len() * fraction / 100).min(latencies.len().saturating_sub(1)))
            .copied()
            .unwrap_or(0)
    };
    let (pages, large) = crate::ring::made();
    let (allocators, lists) = crate::pool::made();
    tracing::info!(
        target: "d3d12",
        per_frame = format_args!("{:.1}", u32::try_from(times.count).map_or(f64::MAX, f64::from) / f64::from(frames)),
        us_p50 = times.p50,
        us_p99 = times.p99,
        us_max = times.largest,
        us_per_frame = times.total / u64::from(frames),
        parts,
        values_written = written,
        values_mirrored = mirrored,
        unresolved,
        broken,
        gates,
        rescues,
        signal_us_p50 = latency(50),
        signal_us_max = latencies.last().copied().unwrap_or(0),
        upload_pages = pages,
        large_upload_kib = large >> 10,
        allocators,
        lists,
        "submissions to the PC's queues"
    );
    log_holds(frames);
}

/// Logs how long the queues' work was held before it ran over the last
/// `frames` frames, by what held it: times held, the median, largest and
/// time per frame, in microseconds.
fn log_holds(frames: u32) {
    let [open, uploads, gates, signals] = submit::HOLD_TIMES.each_ref().map(Histogram::take);
    if open.count + uploads.count + gates.count + signals.count == 0 || frames == 0 {
        return;
    }
    let per_frame = |summary: &Summary| summary.total / u64::from(frames);
    tracing::info!(
        target: "d3d12",
        arenas = open.count,
        arenas_us_p50 = open.p50,
        arenas_us_max = open.largest,
        arenas_us_per_frame = per_frame(&open),
        uploads = uploads.count,
        uploads_us_p50 = uploads.p50,
        uploads_us_max = uploads.largest,
        uploads_us_per_frame = per_frame(&uploads),
        gates = gates.count,
        gates_us_p50 = gates.p50,
        gates_us_max = gates.largest,
        gates_us_per_frame = per_frame(&gates),
        signals = signals.count,
        signals_us_p50 = signals.p50,
        signals_us_max = signals.largest,
        signals_us_per_frame = per_frame(&signals),
        "queues' work held"
    );
}

/// Logs the draws and dispatches recorded over the last `frames` frames:
/// how many per frame and how long each took to record, those dropped by
/// reason, contexts written and reused, buffers not in an arena, and
/// barriers replaced or dropped for forms the PC does not take. The draws
/// a frame; 0 when none were recorded.
fn log_draws(frames: u32) -> f64 {
    let (recorded, dropped, contexts, unresolved, stale) = record::draw_counts();
    let [replaced, refused, undefined, discards] = record::barrier_counts();
    let [copied, uncopied] = record::copy_counts();
    let [queried, unqueried] = record::query_counts();
    let [cleared, uncleared] = record::unordered_counts();
    let times = record::DRAW_TIMES.take();
    let calls = crate::list::CALL_TIMES.take();
    if frames == 0 || recorded + dropped.iter().sum::<u64>() + replaced + refused == 0 {
        return 0.0;
    }
    let per_frame = u32::try_from(recorded).map_or(f64::MAX, f64::from) / f64::from(frames);
    let reasons: Vec<String> = record::Dropped::ALL
        .iter()
        .zip(dropped)
        .filter(|&(_, count)| count > 0)
        .map(|(why, count)| format!("{} {count}", why.name()))
        .collect();
    tracing::info!(
        target: "d3d12",
        per_frame = format_args!("{per_frame:.1}"),
        dropped = reasons.join(", "),
        us_p50 = times.p50,
        us_p99 = times.p99,
        us_max = times.largest,
        calls_per_frame = format_args!("{:.0}", u32::try_from(calls.count).map_or(f64::MAX, f64::from) / f64::from(frames)),
        call_us_p50 = calls.p50,
        call_us_p99 = calls.p99,
        us_per_frame = times.total / u64::from(frames),
        call_us_per_frame = calls.total / u64::from(frames),
        contexts_written = contexts[0],
        contexts_reused = contexts[1],
        unresolved_buffers = unresolved,
        targets_unknown = stale,
        barriers_replaced = replaced,
        barriers_dropped = refused,
        barriers_from_undefined = undefined,
        barriers_discarding = discards,
        copies = copied,
        copies_dropped = uncopied,
        queries = queried,
        queries_dropped = unqueried,
        unordered_clears = cleared,
        unordered_clears_dropped = uncleared,
        twin_copies = record::twin_copies(),
        twins = crate::texture::twins(),
        depth_planes = crate::plane::planes(),
        code_kib = crate::own::made() >> 10,
        "draws and dispatches recorded"
    );
    per_frame
}

/// Logs the list calls dropped over the last `frames` frames, per frame,
/// the busiest first.
fn log_dropped(frames: u32) {
    let calls = crate::list::dropped_calls();
    if calls.is_empty() || frames == 0 {
        return;
    }
    let shown: Vec<String> = calls
        .iter()
        .take(DROPPED_SHOWN)
        .map(|&(slot, count)| {
            let per_frame = u32::try_from(count).map_or(f64::MAX, f64::from) / f64::from(frames);
            format!(
                "{:#x} {} {per_frame:.1}",
                slot * 8,
                crate::names::method(kind::LIST, slot)
            )
        })
        .collect();
    tracing::info!(
        target: "d3d12",
        slots = calls.len(),
        calls = shown.join(", "),
        "list calls per frame not translated yet"
    );
}

#[cfg(test)]
mod tests {
    use std::ffi::c_void;

    use windows::Win32::Graphics::Direct3D12::ID3D12CommandQueue;
    use windows::core::Interface;

    use super::{QueueDesc, create};

    /// The game reads the list type at 0x10.
    #[test]
    fn list_type_follows_the_header() {
        let desc = QueueDesc {
            kind: 2,
            priority: 0,
            flags: 0,
            nodes: 0,
        };
        let iid = ID3D12CommandQueue::IID;
        let mut queue: *mut c_void = std::ptr::null_mut();
        assert_eq!(
            unsafe {
                create(
                    std::ptr::null_mut(),
                    &raw const desc,
                    &raw const iid,
                    &raw mut queue,
                )
            },
            0
        );
        let mut kind = [0_u8; 4];
        let field = queue.cast::<u8>().wrapping_add(0x10);
        unsafe { field.copy_to_nonoverlapping(kind.as_mut_ptr(), 4) };
        assert_eq!(u32::from_le_bytes(kind), 2);
    }
}
