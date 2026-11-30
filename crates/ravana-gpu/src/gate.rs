//! Waits on title memory. The game's lists write values to addresses and
//! wait for values at addresses; a wait for "at least" on 8 bytes becomes
//! a GPU wait on a PC fence the address gets, which writes to the address
//! signal in the order they are submitted. A write lower than the last
//! starts a fresh PC fence, the old one kept until memory satisfies the
//! waits on it. A write Ravana cannot see, such as a plain store by the
//! CPU, is caught by the gate thread: while a GPU wait on an address is
//! pending it reads the address, and signals the fence itself once memory
//! has moved past it; until a signal of the value is on its way the wait
//! waits in the queue's line, not on the GPU. Any other comparison holds
//! the queue's later work on the CPU (a gate) until the memory satisfies
//! it. A value the GPU cannot write is written by the gate thread once the
//! queue's work before it is done, before anything waiting on it is told.
//! The gate thread sleeps while there is nothing to watch.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Instant;

use windows::Win32::Foundation::HANDLE;
use windows::Win32::Graphics::Direct3D12::{D3D12_FENCE_FLAG_NONE, ID3D12Fence};
use windows::Win32::System::Threading::{CreateEventW, INFINITE, SetEvent, WaitForSingleObject};
use windows::core::PCWSTR;

use crate::fence::Fence;
use crate::host::host;
use crate::submit::Step;
use crate::sync::Signalled;

/// Compare codes of the console's waits, in the PC's comparison order.
pub(crate) mod compare {
    /// Never satisfied.
    pub(crate) const NEVER: u32 = 1;
    /// Memory below the reference.
    pub(crate) const LESS: u32 = 2;
    /// Memory equal to the reference.
    pub(crate) const EQUAL: u32 = 3;
    /// Memory at most the reference.
    pub(crate) const LESS_EQUAL: u32 = 4;
    /// Memory above the reference.
    pub(crate) const GREATER: u32 = 5;
    /// Memory other than the reference.
    pub(crate) const NOT_EQUAL: u32 = 6;
    /// Memory at least the reference.
    pub(crate) const GREATER_EQUAL: u32 = 7;
    /// Always satisfied.
    pub(crate) const ALWAYS: u32 = 8;
}

/// Milliseconds between two looks at memory while something is watched.
const POLL_MS: u32 = 1;

/// Rescues so far, for the heartbeat.
static RESCUES: AtomicU64 = AtomicU64::new(0);

/// Gates that held work so far, for the heartbeat.
static GATES: AtomicU64 = AtomicU64::new(0);

/// A lock, whether or not a panicking thread held it.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Writes `value` at title address `va`, 8 bytes when `wide` and 4
/// otherwise, unless the memory cannot be read.
fn write(va: u64, value: u64, wide: bool) {
    let Ok(address) = usize::try_from(va) else {
        return;
    };
    let bytes = if wide { 8 } else { 4 };
    if !ravana_sys::vm::readable(address, bytes) {
        return;
    }
    if wide {
        let at = std::ptr::with_exposed_provenance_mut::<u64>(address);
        if address.is_multiple_of(8) {
            unsafe { at.write_volatile(value) };
        } else {
            unsafe { at.write_unaligned(value) };
        }
    } else {
        let at = std::ptr::with_exposed_provenance_mut::<u32>(address);
        let value = (value & 0xFFFF_FFFF) as u32;
        if address.is_multiple_of(4) {
            unsafe { at.write_volatile(value) };
        } else {
            unsafe { at.write_unaligned(value) };
        }
    }
}

/// Reads the value at title address `va`, 8 bytes when `wide` and 4
/// otherwise; `None` when the memory cannot be read.
fn read(va: u64, wide: bool) -> Option<u64> {
    let address = usize::try_from(va).ok()?;
    let bytes = if wide { 8 } else { 4 };
    if !ravana_sys::vm::readable(address, bytes) {
        return None;
    }
    Some(if wide {
        let at = std::ptr::with_exposed_provenance::<u64>(address);
        if address.is_multiple_of(8) {
            unsafe { at.read_volatile() }
        } else {
            unsafe { at.read_unaligned() }
        }
    } else {
        let at = std::ptr::with_exposed_provenance::<u32>(address);
        u64::from(if address.is_multiple_of(4) {
            unsafe { at.read_volatile() }
        } else {
            unsafe { at.read_unaligned() }
        })
    })
}

/// Whether `memory` compared with `compare` to `reference` holds.
pub(crate) const fn holds(compare: u32, memory: u64, reference: u64) -> bool {
    match compare {
        compare::LESS => memory < reference,
        compare::EQUAL => memory == reference,
        compare::LESS_EQUAL => memory <= reference,
        compare::GREATER => memory > reference,
        compare::NOT_EQUAL => memory != reference,
        compare::GREATER_EQUAL => memory >= reference,
        compare::ALWAYS => true,
        _ => false,
    }
}

/// A wait held on the CPU: the queue's later work goes once memory at
/// `va` compares to `reference` as asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Gate {
    /// The title address.
    pub(crate) va: u64,
    /// The compare code.
    pub(crate) compare: u32,
    /// The reference value.
    pub(crate) reference: u64,
    /// Whether the value is 8 bytes rather than 4.
    pub(crate) wide: bool,
}

impl Gate {
    /// Whether memory satisfies the wait now. Memory that cannot be read
    /// satisfies it, so a wait on nothing never holds a queue for ever.
    pub(crate) fn open(&self) -> bool {
        read(self.va, self.wide).is_none_or(|memory| holds(self.compare, memory, self.reference))
    }

    /// The value in memory now, if it can be read.
    pub(crate) fn memory(&self) -> Option<u64> {
        read(self.va, self.wide)
    }

    /// Counts a gate that held work.
    pub(crate) fn count_held() {
        GATES.fetch_add(1, Ordering::Relaxed);
    }
}

/// A PC fence for a title address that lists write values to and wait on.
#[derive(Debug)]
pub(crate) struct AddressFence {
    /// The title address.
    va: u64,
    /// Whether its values are 8 bytes rather than 4.
    wide: bool,
    /// The PC fence, and the highest value a GPU wait on it waits for.
    host: Mutex<(Arc<Signalled>, u64)>,
    /// The last value written, in the order writes are submitted.
    written: AtomicU64,
    /// Earlier PC fences waits are still pending on, each with the highest
    /// value they wait for.
    retired: Mutex<Vec<(Arc<Signalled>, u64)>>,
}

impl AddressFence {
    /// An address fence for `va` whose memory holds `initial`, on PC fence
    /// `host`.
    fn new(va: u64, wide: bool, host: Arc<Signalled>, initial: u64) -> Self {
        Self {
            va,
            wide,
            host: Mutex::new((host, 0)),
            written: AtomicU64::new(initial),
            retired: Mutex::new(Vec::new()),
        }
    }

    /// The step that waits until memory holds at least `value`: a GPU wait
    /// on the PC fence, whose memory the gate thread watches until then.
    /// A PC fence past both `value` and memory, which went down since, is
    /// started over at memory's value first, so the wait cannot pass on
    /// the old values.
    pub(crate) fn wait_step(&self, value: u64) -> Step {
        let mut host = lock(&self.host);
        let reached = unsafe { host.0.fence().GetCompletedValue() };
        if let Some(memory) = read(self.va, self.wide)
            && reached != u64::MAX
            && reached >= value
            && memory < value
        {
            self.restart(&mut host, memory);
        }
        let more = host.1 < value;
        host.1 = host.1.max(value);
        let step = Step::Wait(Arc::clone(&host.0), value);
        drop(host);
        if more {
            wake();
        }
        step
    }

    /// The step that signals a write of `value` in queue order, if one is
    /// needed. The PC fence follows the writes up; a value lower than the
    /// last written or the fence's starts a fresh PC fence, so later waits
    /// never pass on the old values.
    pub(crate) fn signal_step(&self, value: u64) -> Option<Step> {
        let previous = self.written.swap(value, Ordering::AcqRel);
        let mut host = lock(&self.host);
        let reached = unsafe { host.0.fence().GetCompletedValue() };
        let ahead = if reached == u64::MAX {
            previous
        } else {
            previous.max(reached)
        };
        if value < ahead {
            self.restart(&mut host, 0);
            self.written.store(value, Ordering::Release);
        } else if value == ahead {
            return None;
        }
        (value > 0).then(|| Step::Signal(Arc::clone(&host.0), value))
    }

    /// Starts `host` over on a fresh PC fence at `start`; the old one is
    /// kept, while waits on it are pending, until memory satisfies them.
    fn restart(&self, host: &mut (Arc<Signalled>, u64), start: u64) {
        let Some(fresh) = pc_fence(start) else {
            return;
        };
        let (old, wanted) = std::mem::replace(host, (fresh, 0));
        self.written.store(start, Ordering::Release);
        if waiting(&old, wanted) {
            lock(&self.retired).push((old, wanted));
            wake();
        }
    }

    /// Lets go the GPU waits on its PC fences that memory satisfies:
    /// each fence memory has moved past is signalled to it from the CPU,
    /// and memory that cannot be read lets every wait go.
    fn rescue(&self) {
        let memory = read(self.va, self.wide);
        let (current, wanted) = lock(&self.host).clone();
        rescue_one(&current, wanted, memory);
        lock(&self.retired).retain(|(fence, wanted)| rescue_one(fence, *wanted, memory));
    }

    /// Whether a GPU wait on one of its PC fences is still pending.
    fn pending(&self) -> bool {
        let (current, wanted) = lock(&self.host).clone();
        waiting(&current, wanted) || !lock(&self.retired).is_empty()
    }
}

/// Whether a GPU wait on `fence` for up to `wanted` is still pending.
fn waiting(fence: &Signalled, wanted: u64) -> bool {
    let reached = unsafe { fence.fence().GetCompletedValue() };
    reached != u64::MAX && reached < wanted
}

/// Signals `fence`, whose GPU waits wait for up to `wanted`, from the CPU
/// to `memory` when memory has moved past it, or to `wanted` when memory
/// cannot be read; whether waits on it are still pending.
fn rescue_one(fence: &Signalled, wanted: u64, memory: Option<u64>) -> bool {
    let reached = unsafe { fence.fence().GetCompletedValue() };
    if reached == u64::MAX || reached >= wanted {
        return false;
    }
    let target = memory.unwrap_or(wanted);
    if target > reached && unsafe { fence.fence().Signal(target) }.is_ok() {
        fence.submitted(target);
        RESCUES.fetch_add(1, Ordering::Relaxed);
    }
    target < wanted
}

/// A PC fence starting at `initial`; `None` without a device.
fn pc_fence(initial: u64) -> Option<Arc<Signalled>> {
    let device = host()?.device();
    let made: windows::core::Result<ID3D12Fence> =
        unsafe { device.CreateFence(initial, D3D12_FENCE_FLAG_NONE) };
    let fence = made
        .inspect_err(|error| tracing::error!(target: "d3d12", %error, "no PC fence for an address"))
        .ok()?;
    Some(Signalled::new(fence, initial))
}

/// Address fences by title address.
static ADDRESS_FENCES: Mutex<Option<HashMap<u64, &'static AddressFence>>> = Mutex::new(None);

/// Address fences whose memory went away while waits on them were
/// pending, kept until those waits go.
static GONE: Mutex<Vec<&'static AddressFence>> = Mutex::new(Vec::new());

/// The address fences, locked.
fn fences() -> MutexGuard<'static, Option<HashMap<u64, &'static AddressFence>>> {
    ADDRESS_FENCES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

/// The address fence of `va`, if a wait made one.
pub(crate) fn address_fence(va: u64) -> Option<&'static AddressFence> {
    fences().as_ref()?.get(&va).copied()
}

/// The address fence of `va`, made the first time with the value in
/// memory now; `None` without a device.
pub(crate) fn address_fence_for(va: u64, wide: bool) -> Option<&'static AddressFence> {
    let mut fences = fences();
    let map = fences.get_or_insert_with(HashMap::new);
    if let Some(&fence) = map.get(&va) {
        return Some(fence);
    }
    let initial = read(va, wide).unwrap_or(0);
    let host = pc_fence(initial)?;
    let fence: &'static AddressFence =
        Box::leak(Box::new(AddressFence::new(va, wide, host, initial)));
    map.insert(va, fence);
    tracing::debug!(target: "d3d12", va = format_args!("{va:#x}"), initial, "address fence");
    Some(fence)
}

/// Title memory `[va, va + bytes)` is unmapped: its address fences go, so
/// memory mapped there later gets fresh ones; those with waits pending
/// are watched until the waits go.
pub(crate) fn unmapped(va: u64, bytes: u64) {
    let end = va.saturating_add(bytes);
    let mut gone = Vec::new();
    if let Some(map) = fences().as_mut() {
        map.retain(|&at, fence| {
            let inside = (va..end).contains(&at);
            if inside {
                gone.push(*fence);
            }
            !inside
        });
    }
    let pending: Vec<&'static AddressFence> =
        gone.into_iter().filter(|fence| fence.pending()).collect();
    if !pending.is_empty() {
        lock(&GONE).extend(pending);
        wake();
    }
}

/// A measurement of how long a signal takes to reach the CPU: the fence,
/// the value and when it was submitted.
#[derive(Debug)]
struct Probe {
    /// The PC fence signalled.
    fence: ID3D12Fence,
    /// The value.
    value: u64,
    /// When the signal was submitted.
    since: Instant,
}

/// The probe in flight, and the latencies measured since the last count.
#[derive(Debug, Default)]
struct Probes {
    /// The probe in flight.
    current: Option<Probe>,
    /// Microseconds of each latency measured.
    measured: Vec<u64>,
}

/// The probes.
static PROBES: Mutex<Probes> = Mutex::new(Probes {
    current: None,
    measured: Vec::new(),
});

/// Measures the signal of `fence` to `value` submitted now, unless a
/// measurement is in flight.
pub(crate) fn probe(fence: &ID3D12Fence, value: u64) {
    let mut probes = PROBES.lock().unwrap_or_else(PoisonError::into_inner);
    if probes.current.is_some() {
        return;
    }
    let Some(event) = thread() else {
        return;
    };
    if unsafe { fence.SetEventOnCompletion(value, event.0) }.is_err() {
        return;
    }
    probes.current = Some(Probe {
        fence: fence.clone(),
        value,
        since: Instant::now(),
    });
}

/// Finishes the probe in flight if its signal has arrived.
fn finish_probe() {
    let mut probes = PROBES.lock().unwrap_or_else(PoisonError::into_inner);
    let arrived = probes
        .current
        .as_ref()
        .is_some_and(|probe| unsafe { probe.fence.GetCompletedValue() } >= probe.value);
    if arrived && let Some(probe) = probes.current.take() {
        let micros = u64::try_from(probe.since.elapsed().as_micros()).unwrap_or(u64::MAX);
        if probes.measured.len() < 4096 {
            probes.measured.push(micros);
        }
    }
}

/// A value the CPU writes for the GPU.
#[derive(Debug)]
enum Mirrored {
    /// A console fence's value, after which its PC fence is signalled.
    Fence {
        /// The console fence.
        fence: Fence,
        /// Its PC fence.
        host: ID3D12Fence,
        /// The value.
        value: u64,
    },
    /// A value at a title address.
    Memory {
        /// The title address.
        va: u64,
        /// The value.
        value: u64,
        /// Whether it is 8 bytes rather than 4.
        wide: bool,
    },
}

/// A value the CPU writes once a queue's work before it is done: what, and
/// the queue's fence value that tells when.
#[derive(Debug)]
struct Mirror {
    /// What is written.
    what: Mirrored,
    /// The queue's fence.
    relay: ID3D12Fence,
    /// The value it reaches once the work before is done.
    at: u64,
}

impl Mirror {
    /// Writes the value, then tells those waiting on it.
    fn finish(self) {
        match self.what {
            Mirrored::Fence { fence, host, value } => {
                fence.reach(value);
                if unsafe { host.GetCompletedValue() } < value {
                    let _ = unsafe { host.Signal(value) };
                }
            }
            Mirrored::Memory { va, value, wide } => write(va, value, wide),
        }
    }
}

/// Values the CPU writes for the GPU, in the order queued.
static MIRRORS: Mutex<Vec<Mirror>> = Mutex::new(Vec::new());

/// Writes `value` into console fence `fence` from the CPU once `relay`, a
/// queue's fence, reaches `at`, which it does when the work before the
/// value is done, then signals its PC fence `host`, so nothing waiting on
/// the fence sees it before the memory has the value.
pub(crate) fn mirror(fence: Fence, host: &ID3D12Fence, value: u64, relay: &ID3D12Fence, at: u64) {
    let what = Mirrored::Fence {
        fence,
        host: host.clone(),
        value,
    };
    queue_mirror(what, relay, at);
}

/// Writes `value` at title address `va`, 8 bytes when `wide`, from the CPU
/// once `relay` reaches `at`: for writes whose memory the GPU cannot
/// reach.
pub(crate) fn mirror_write(va: u64, value: u64, wide: bool, relay: &ID3D12Fence, at: u64) {
    queue_mirror(Mirrored::Memory { va, value, wide }, relay, at);
}

/// Queues `what` for the gate thread to write once `relay` reaches `at`;
/// without a gate thread it is written at once.
fn queue_mirror(what: Mirrored, relay: &ID3D12Fence, at: u64) {
    let mirror = Mirror {
        what,
        relay: relay.clone(),
        at,
    };
    let Some(event) = thread() else {
        mirror.finish();
        return;
    };
    lock(&MIRRORS).push(mirror);
    let _ = unsafe { relay.SetEventOnCompletion(at, event.0) };
}

/// Writes the values whose queues' work has got there, in order.
fn finish_mirrors() {
    let due: Vec<Mirror> = {
        let mut mirrors = lock(&MIRRORS);
        let (due, waiting): (Vec<Mirror>, Vec<Mirror>) = std::mem::take(&mut *mirrors)
            .into_iter()
            .partition(|mirror| unsafe { mirror.relay.GetCompletedValue() } >= mirror.at);
        *mirrors = waiting;
        due
    };
    for mirror in due {
        mirror.finish();
    }
}

/// What the gate thread did since the last count: rescues, gates, and the
/// signal latencies measured, in microseconds.
pub(crate) fn counts() -> (u64, u64, Vec<u64>) {
    let measured = std::mem::take(
        &mut PROBES
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .measured,
    );
    (
        RESCUES.swap(0, Ordering::Relaxed),
        GATES.swap(0, Ordering::Relaxed),
        measured,
    )
}

/// The event that wakes the gate thread, as a handle value.
#[derive(Debug, Clone, Copy)]
struct Wake(HANDLE);

unsafe impl Send for Wake {}

unsafe impl Sync for Wake {}

/// The gate thread's wake event, the thread started the first time.
fn thread() -> Option<Wake> {
    static WAKE: OnceLock<Option<Wake>> = OnceLock::new();
    *WAKE.get_or_init(|| {
        let event = unsafe { CreateEventW(None, false, false, PCWSTR::null()) }.ok()?;
        let wake = Wake(event);
        std::thread::Builder::new()
            .name(String::from("ravana gates"))
            .spawn(move || watch(wake))
            .inspect_err(|error| tracing::error!(target: "d3d12", %error, "no gate thread"))
            .ok()?;
        Some(wake)
    })
}

/// Wakes the gate thread when a queue's work waits in line, so a step
/// waiting for a signal goes as soon as the signal is submitted.
pub(crate) fn wake_if_held() {
    if crate::submit::held() {
        wake();
    }
}

/// Wakes the gate thread.
pub(crate) fn wake() {
    if let Some(wake) = thread() {
        let _ = unsafe { SetEvent(wake.0) };
    }
}

/// Whether anything needs watching: held queues, pending waits on address
/// fences, values to write, or a probe in flight.
fn busy() -> bool {
    let pending = fences()
        .as_ref()
        .is_some_and(|map| map.values().any(|fence| fence.pending()));
    pending
        || !lock(&GONE).is_empty()
        || crate::submit::held()
        || !MIRRORS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_empty()
        || PROBES
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .current
            .is_some()
}

/// The gate thread: rescues address fences, releases held queues, writes
/// values the GPU cannot and finishes probes, looking every [`POLL_MS`]
/// while anything is watched.
fn watch(wake: Wake) {
    crate::host::keep_on_fast_cores("gates");
    loop {
        let timeout = if busy() { POLL_MS } else { INFINITE };
        let _ = unsafe { WaitForSingleObject(wake.0, timeout) };
        finish_probe();
        finish_mirrors();
        let watched: Vec<&'static AddressFence> = fences()
            .as_ref()
            .map_or_else(Vec::new, |map| map.values().copied().collect());
        for fence in watched {
            fence.rescue();
        }
        lock(&GONE).retain(|fence| {
            fence.rescue();
            fence.pending()
        });
        crate::submit::release_held();
    }
}

#[cfg(test)]
mod tests {
    use super::{Gate, compare, holds};

    /// Compare codes follow the PC's comparison order.
    #[test]
    fn compares() {
        assert!(!holds(compare::NEVER, 1, 1));
        assert!(holds(compare::LESS, 1, 2) && !holds(compare::LESS, 2, 2));
        assert!(holds(compare::EQUAL, 2, 2));
        assert!(holds(compare::LESS_EQUAL, 2, 2));
        assert!(holds(compare::GREATER, 3, 2));
        assert!(holds(compare::NOT_EQUAL, 3, 2));
        assert!(holds(compare::GREATER_EQUAL, 2, 2) && !holds(compare::GREATER_EQUAL, 1, 2));
        assert!(holds(compare::ALWAYS, 0, 9));
        assert!(!holds(0, 0, 0));
    }

    /// A gate reads memory as 4 or 8 bytes.
    #[test]
    fn gates_read_memory() {
        let value: u64 = 0x1_0000_0005;
        let va = std::ptr::from_ref(&value).expose_provenance() as u64;
        let wide = Gate {
            va,
            compare: compare::GREATER_EQUAL,
            reference: 0x1_0000_0000,
            wide: true,
        };
        let narrow = Gate {
            wide: false,
            ..wide
        };
        assert!(wide.open());
        assert!(!narrow.open());
        let five = Gate {
            compare: compare::EQUAL,
            reference: 5,
            ..narrow
        };
        assert!(five.open());
    }
}
