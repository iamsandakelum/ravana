//! Command queues, in the newer console layout the game uses: every slot
//! from `Signal` on sits two later than on older titles, after the GPU and
//! timing markers. The game reads the list type right after the header.
//! Until the graphics translation runs, submitted work is complete when it
//! is submitted, so signals land at once.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::ID3D12CommandQueue;
use windows::Win32::System::Performance::QueryPerformanceFrequency;
use windows::core::{GUID, Interface};

use crate::object::{
    E_INVALIDARG, Kind, Object, PAGEABLE, S_OK, SLOTS, Table, add_ref, hand_over, kind,
    missing_slots, query, release, table,
};
use crate::remap::{self, PageRange};
use crate::{fence, title};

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

/// `ExecuteCommandLists(count, lists)`: complete as submitted.
extern "system" fn execute(_this: *mut c_void, _count: u32, _lists: *const *mut c_void) {}

/// `ExecuteCommandLists2X(count, lists, frame token, flags)`.
extern "system" fn execute_x(
    _this: *mut c_void,
    _count: u32,
    _lists: *const *mut c_void,
    _token: u64,
    _flags: u32,
) {
}

/// Markers and events for tools: nothing to do.
extern "system" fn marker(_this: *mut c_void) {}

/// Console scheduling controls: accepted.
extern "system" fn accept(_this: *mut c_void) -> i32 {
    S_OK
}

/// `Signal(fence, value)`: everything before it is done.
///
/// # Safety
///
/// `fence` is null or a fence of Ravana's.
unsafe extern "system" fn signal(_this: *mut c_void, fence: *mut c_void, value: u64) -> i32 {
    unsafe { fence::signal_from_queue(fence, value) };
    S_OK
}

/// `Signal2X(fence, value, bottom sync, top sync)`: as [`signal`].
///
/// # Safety
///
/// `fence` is null or a fence of Ravana's.
unsafe extern "system" fn signal_x(
    _this: *mut c_void,
    fence: *mut c_void,
    value: u64,
    _bottom: *const c_void,
    _top: *const c_void,
) -> i32 {
    unsafe { fence::signal_from_queue(fence, value) };
    S_OK
}

/// `Wait(fence, value)`: nothing to hold back yet.
extern "system" fn wait(_this: *mut c_void, _fence: *mut c_void, _value: u64) -> i32 {
    S_OK
}

/// `WaitX(fence, value, top sync)`: as [`wait`].
extern "system" fn wait_x(
    _this: *mut c_void,
    _fence: *mut c_void,
    _value: u64,
    _top: *const c_void,
) -> i32 {
    S_OK
}

/// `GetTimestampFrequency`: the host's performance counter rate.
///
/// # Safety
///
/// `out` is null or room for a value.
unsafe extern "system" fn timestamp_frequency(_this: *mut c_void, out: *mut u64) -> i32 {
    if out.is_null() {
        return E_INVALIDARG;
    }
    let mut frequency = 0_i64;
    let _ = unsafe { QueryPerformanceFrequency(&raw mut frequency) };
    unsafe { out.write_unaligned(frequency.cast_unsigned()) };
    S_OK
}

/// `GetClockCalibration(gpu, cpu)`: both clocks are the performance
/// counter.
///
/// # Safety
///
/// Both are null or room for a value.
unsafe extern "system" fn clock_calibration(
    _this: *mut c_void,
    gpu: *mut u64,
    cpu: *mut u64,
) -> i32 {
    if gpu.is_null() || cpu.is_null() {
        return E_INVALIDARG;
    }
    let mut now = 0_i64;
    let _ = unsafe { windows::Win32::System::Performance::QueryPerformanceCounter(&raw mut now) };
    unsafe { gpu.write_unaligned(now.cast_unsigned()) };
    unsafe { cpu.write_unaligned(now.cast_unsigned()) };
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
/// page directory's twin takes the batches' entries at the call. Its GPU
/// copy takes them at once too, which is the queue's order while GPU work
/// is done as soon as it is submitted.
///
/// # Safety
///
/// `batches` points to `count` batches of the game's, or is null.
unsafe extern "system" fn copy_page_mappings(
    _this: *mut c_void,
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
    plan.apply_now(title.directory());
    if !REMAPPED.swap(true, Ordering::Relaxed) {
        tracing::info!(
            target: "d3d12",
            batches = count,
            pages = plan.pages(),
            refused = plan.refused(),
            registered_pool = remap::is_pool(pool),
            "the game remaps GPU pages"
        );
    }
    S_OK
}

/// `PresentX(planes, plane parameters, parameters)`: nothing is drawn yet.
/// Every few seconds the frames presented and their rate are logged, so a
/// game that runs can be told from one that waits.
unsafe extern "system" fn present(
    _this: *mut c_void,
    planes: u32,
    plane_parameters: *const Plane,
    _parameters: *const c_void,
) -> i32 {
    if !PRESENTED.swap(true, Ordering::Relaxed) {
        tracing::info!(target: "d3d12", planes, "the game presented its first frame");
    }
    heartbeat();
    crate::vram::presented();
    let shown = if planes == 0 {
        None
    } else {
        unsafe { shown(plane_parameters) }
    };
    crate::present::frame(shown);
    S_OK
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

/// What the first plane at `plane` shows, if its first resource has a PC
/// texture.
///
/// # Safety
///
/// `plane` is null or a plane whose pointers are null or valid.
unsafe fn shown(plane: *const Plane) -> Option<crate::present::Shown> {
    if plane.is_null() {
        return None;
    }
    let plane = unsafe { plane.read_unaligned() };
    if plane.count == 0 || plane.resources.is_null() {
        return None;
    }
    let resource = unsafe { plane.resources.read_unaligned() };
    let texture = unsafe { crate::resource::host_texture(resource) }?;
    let source = (!plane.source.is_null()).then(|| unsafe { plane.source.read_unaligned() });
    let screen = (!plane.place.is_null()).then(|| unsafe { plane.place.read_unaligned() });
    Some(crate::present::Shown {
        texture,
        source,
        place: screen,
    })
}

/// Seconds between two heartbeat lines.
const HEARTBEAT: Duration = Duration::from_secs(5);

/// How many of the busiest dropped list calls a heartbeat names.
const DROPPED_SHOWN: usize = 12;

/// Frames presented so far, and when and at how many frames the last
/// heartbeat was.
static FRAMES: Mutex<(u64, Option<(Instant, u64)>)> = Mutex::new((0, None));

/// Counts a present and logs the frame rate every [`HEARTBEAT`].
fn heartbeat() {
    let mut frames = FRAMES.lock().unwrap_or_else(PoisonError::into_inner);
    frames.0 += 1;
    let count = frames.0;
    match frames.1 {
        None => frames.1 = Some((Instant::now(), count)),
        Some((since, at)) if since.elapsed() >= HEARTBEAT => {
            let presented = u32::try_from(count - at).unwrap_or(u32::MAX);
            let rate = f64::from(presented) / since.elapsed().as_secs_f64();
            frames.1 = Some((Instant::now(), count));
            drop(frames);
            tracing::info!(target: "d3d12", frames = count, fps = format_args!("{rate:.1}"), "frames presented");
            log_dropped(presented);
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
                tracing::info!(
                    target: "d3d12",
                    named = views.named,
                    of_nothing = views.unnamed,
                    unfit = views.unfit,
                    groups = views.groups,
                    "texture views written"
                );
            }
            let uploaded = crate::upload::uploaded();
            if uploaded.textures + uploaded.unreadable > 0 {
                tracing::info!(
                    target: "d3d12",
                    textures = uploaded.textures,
                    mib = uploaded.bytes >> 20,
                    unreadable = uploaded.unreadable,
                    ms = uploaded.micros / 1000,
                    "textures uploaded"
                );
            }
        }
        Some(_) => {}
    }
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
