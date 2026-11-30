//! Waits on title memory. The game's lists write values to addresses and
//! wait for values at addresses; a wait for "at least" becomes a GPU wait
//! on a PC fence the address gets, which writes to the address signal. A
//! write Ravana cannot see, such as a plain store by the CPU, is caught by
//! the gate thread: while a GPU wait on an address is pending it reads the
//! address, and signals the fence itself once the memory already satisfies
//! the wait; until a signal of the value is on its way the wait waits in
//! the queue's line, not on the GPU. Any other comparison holds the
//! queue's later work on the CPU (a gate) until the memory satisfies it. A
//! console fence whose value the GPU cannot write has it written by the
//! gate thread once its PC fence gets there. The gate thread sleeps while
//! there is nothing to watch.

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
    /// The PC fence.
    host: Arc<Signalled>,
    /// The highest value signalled.
    signalled: AtomicU64,
    /// The highest value a GPU wait waits for.
    wanted: AtomicU64,
}

impl AddressFence {
    /// The PC fence.
    pub(crate) fn host(&self) -> &Arc<Signalled> {
        &self.host
    }

    /// Whether signalling `value` moves the fence forward; it never moves
    /// back.
    pub(crate) fn advance(&self, value: u64) -> bool {
        self.signalled.fetch_max(value, Ordering::AcqRel) < value
    }

    /// Notes a GPU wait for `value` and wakes the gate thread to watch the
    /// memory until the fence gets there.
    pub(crate) fn want(&self, value: u64) {
        if self.wanted.fetch_max(value, Ordering::AcqRel) < value {
            wake();
        }
    }

    /// Signals the fence from the CPU when a GPU wait on it is pending and
    /// memory already satisfies it; whether it did.
    fn rescue(&self) -> bool {
        let wanted = self.wanted.load(Ordering::Acquire);
        let reached = unsafe { self.host.fence().GetCompletedValue() };
        if reached >= wanted || reached == u64::MAX {
            return false;
        }
        let Some(memory) = read(self.va, self.wide) else {
            return false;
        };
        if memory < wanted || !self.advance(memory) {
            return false;
        }
        if unsafe { self.host.fence().Signal(memory) }.is_err() {
            return false;
        }
        self.host.submitted(memory);
        RESCUES.fetch_add(1, Ordering::Relaxed);
        true
    }

    /// Whether a GPU wait on it is still pending.
    fn pending(&self) -> bool {
        let reached = unsafe { self.host.fence().GetCompletedValue() };
        reached != u64::MAX && reached < self.wanted.load(Ordering::Acquire)
    }
}

/// Address fences by title address.
static ADDRESS_FENCES: Mutex<Option<HashMap<u64, &'static AddressFence>>> = Mutex::new(None);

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
    let device = host()?.device();
    let made: windows::core::Result<ID3D12Fence> =
        unsafe { device.CreateFence(initial, D3D12_FENCE_FLAG_NONE) };
    let host = made
        .inspect_err(|error| tracing::error!(target: "d3d12", %error, "no PC fence for an address"))
        .ok()?;
    let fence: &'static AddressFence = Box::leak(Box::new(AddressFence {
        va,
        wide,
        host: Signalled::new(host, initial),
        signalled: AtomicU64::new(initial),
        wanted: AtomicU64::new(0),
    }));
    map.insert(va, fence);
    tracing::debug!(target: "d3d12", va = format_args!("{va:#x}"), initial, "address fence");
    Some(fence)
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

/// Console fences whose value the GPU cannot write: the fence, the PC
/// fence that tells when, and the value.
static MIRRORS: Mutex<Vec<(Fence, ID3D12Fence, u64)>> = Mutex::new(Vec::new());

/// Writes `value` into console fence `fence` from the CPU once its PC
/// fence `host` reaches it; at once when there is no gate thread.
pub(crate) fn mirror(fence: Fence, host: &ID3D12Fence, value: u64) {
    let Some(event) = thread() else {
        fence.reach(value);
        return;
    };
    MIRRORS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push((fence, host.clone(), value));
    let _ = unsafe { host.SetEventOnCompletion(value, event.0) };
}

/// Writes the values whose PC fences have got there, in order.
fn finish_mirrors() {
    MIRRORS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .retain(|(fence, host, value)| {
            let reached = unsafe { host.GetCompletedValue() } >= *value;
            if reached {
                fence.reach(*value);
            }
            !reached
        });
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
