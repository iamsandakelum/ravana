//! Fences. A console fence lives in a 64-byte slot of title memory with its
//! value right after the header, where the game reads it straight from
//! memory and where queues write it on the GPU once the work before their
//! signal is done. Beside it is a PC fence, made the first time something
//! needs one, which queues wait on and the CPU waits for; it is signalled
//! after the value is written, so a waiter it wakes always reads the new
//! value.

use std::cell::OnceCell;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
use windows::Win32::Graphics::Direct3D12::{D3D12_FENCE_FLAG_NONE, ID3D12Fence, ID3D12Fence1};
use windows::Win32::System::Threading::{CreateEventW, SetEvent, WaitForSingleObject};
use windows::core::{GUID, Interface, PCWSTR};

use crate::object::{
    E_OUTOFMEMORY, Kind, Object, PAGEABLE, S_OK, SLOTS, Table, add_ref, hand_over_with, kind,
    missing_slots, query, table, unreference,
};
use crate::slab::{self, CHUNKS, PER_CHUNK, SLOT};
use crate::sync::Signalled;
use crate::timeline::Stamp;

/// How long a blocking wait for a value goes before it is logged.
const SLOW_WAIT: Duration = Duration::from_secs(2);

/// Where the value sits in the object.
pub(crate) const VALUE: usize = 0x10;

/// The fence's method table.
static TABLE: Table = Table({
    let mut slots: [*const (); SLOTS] = table(
        missing_slots!(kind::FENCE),
        query::<FenceState> as *const (),
        add_ref::<FenceState> as *const (),
        release as *const (),
    );
    slots[8] = completed as *const ();
    slots[9] = set_event_on_completion as *const ();
    slots[10] = signal as *const ();
    slots[11] = creation_flags as *const ();
    slots[12] = gpu_address as *const ();
    slots
});

/// A fence as the game's inlined code reads it.
#[repr(C)]
#[derive(Debug)]
pub(crate) struct FenceState {
    /// The value, at offset 0x10 of the object.
    value: AtomicU64,
    /// Creation flags.
    flags: u32,
    /// The slab slot holding the object.
    slot: u32,
}

const _: () = assert!(size_of::<Object<FenceState>>() <= SLOT);

impl Kind for FenceState {
    const IIDS: &'static [GUID] = &[
        PAGEABLE[0],
        PAGEABLE[1],
        PAGEABLE[2],
        PAGEABLE[3],
        ID3D12Fence::IID,
        ID3D12Fence1::IID,
    ];
}

/// Ravana's side of a fence slot.
#[derive(Debug, Default)]
struct Extra {
    /// The PC fence, once something needed it.
    host: Mutex<Option<Arc<Signalled>>>,
    /// The last value a queue or the CPU was asked to write.
    asked: AtomicU64,
    /// Whether a fence lives in the slot.
    live: AtomicBool,
    /// Events to set once the value reaches theirs, when there is no PC
    /// fence to set them.
    waiters: Mutex<Vec<(u64, usize)>>,
    /// Woken whenever the value moves without a PC fence.
    moved: Condvar,
}

/// The side of every slot, per section of slots.
static EXTRAS: [OnceLock<Box<[Extra]>>; CHUNKS] = [const { OnceLock::new() }; CHUNKS];

/// The side of slot `index`.
fn extra(index: usize) -> Option<&'static Extra> {
    EXTRAS
        .get(index / PER_CHUNK)?
        .get_or_init(|| {
            std::iter::repeat_with(Extra::default)
                .take(PER_CHUNK)
                .collect()
        })
        .get(index % PER_CHUNK)
}

/// A lock, whether or not a panicking thread held it.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A live console fence, as queues and lists name it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Fence {
    /// The object.
    object: &'static FenceState,
    /// Its side.
    extra: &'static Extra,
    /// The address of its value.
    address: u64,
}

impl Fence {
    /// The fence object at `object`, if it is a live fence of Ravana's.
    ///
    /// # Safety
    ///
    /// `object` is null or a pointer the game holds as a fence.
    pub(crate) unsafe fn of(object: *mut c_void) -> Option<Self> {
        let (slot, offset) = slab::find(object.addr())?;
        (offset == 0).then_some(())?;
        Self::at_slot(slot)
    }

    /// The live fence whose value lies at title address `va`, if any.
    pub(crate) fn at_value(va: u64) -> Option<Self> {
        let (slot, offset) = slab::find(usize::try_from(va).ok()?)?;
        (offset == VALUE).then_some(())?;
        Self::at_slot(slot)
    }

    /// The live fence in slab slot `slot`.
    fn at_slot(slot: usize) -> Option<Self> {
        let extra = extra(slot)?;
        if !extra.live.load(Ordering::Acquire) {
            return None;
        }
        let at = slab::address(slot)?;
        let object = unsafe { Object::<FenceState>::get(std::ptr::with_exposed_provenance(at)) };
        Some(Self {
            object,
            extra,
            address: u64::try_from(at + VALUE).ok()?,
        })
    }

    /// The title address of its value.
    pub(crate) fn value_address(self) -> u64 {
        self.address
    }

    /// Its value now.
    pub(crate) fn value(self) -> u64 {
        self.object.value.load(Ordering::Acquire)
    }

    /// Notes that `value` will be written next; returns the value noted
    /// before.
    pub(crate) fn ask(self, value: u64) -> u64 {
        self.extra.asked.swap(value, Ordering::AcqRel)
    }

    /// Its PC fence, made the first time, starting at the value now; `None`
    /// without a device.
    pub(crate) fn host(self) -> Option<Arc<Signalled>> {
        let mut host = lock(&self.extra.host);
        if let Some(fence) = host.as_ref() {
            return Some(Arc::clone(fence));
        }
        let device = crate::host::host()?.device();
        let value = self.value();
        let made: windows::core::Result<ID3D12Fence> =
            unsafe { device.CreateFence(value, D3D12_FENCE_FLAG_NONE) };
        let fence = made
            .inspect_err(
                |error| tracing::error!(target: "d3d12", %error, "no PC fence for a fence"),
            )
            .ok()?;
        let signalled = Signalled::new(fence, value);
        *host = Some(Arc::clone(&signalled));
        Some(signalled)
    }

    /// Sets the value to `value` from the CPU: memory first, then the PC
    /// fence if there is one, then anything waiting without one.
    pub(crate) fn store(self, value: u64) {
        self.extra.asked.store(value, Ordering::Release);
        let host = lock(&self.extra.host);
        self.object.value.store(value, Ordering::Release);
        if let Some(fence) = host.as_ref() {
            if let Err(error) = unsafe { fence.fence().Signal(value) } {
                tracing::warn!(target: "d3d12", %error, "a PC fence would not take a value");
            }
            fence.submitted(value);
        }
        drop(host);
        self.wake(value);
        crate::gate::wake_if_held();
    }

    /// Raises the value in memory to `value`, never lowering a newer value
    /// the GPU wrote, and wakes anything waiting without a PC fence.
    pub(crate) fn reach(self, value: u64) {
        let value = self
            .object
            .value
            .fetch_max(value, Ordering::AcqRel)
            .max(value);
        self.wake(value);
    }

    /// Wakes anything waiting without a PC fence for at most `value`.
    fn wake(self, value: u64) {
        let due: Vec<usize> = {
            let mut waiters = lock(&self.extra.waiters);
            let mut due = Vec::new();
            waiters.retain(|&(wanted, event)| {
                let reached = wanted <= value;
                if reached {
                    due.push(event);
                }
                !reached
            });
            due
        };
        for event in due {
            let _ = unsafe { SetEvent(HANDLE(std::ptr::with_exposed_provenance_mut(event))) };
        }
        self.extra.moved.notify_all();
    }
}

/// `CreateFence(initial value, flags, iid, out)`: the object goes into a
/// slab slot.
///
/// # Safety
///
/// `iid` is null or an interface id; `out` is null or room for a pointer.
pub(crate) unsafe extern "system" fn create(
    _device: *mut c_void,
    initial: u64,
    flags: u32,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    let Some((slot, at)) = slab::take() else {
        return E_OUTOFMEMORY;
    };
    let Some(extra) = extra(slot) else {
        slab::give(slot, &Stamp::default());
        return E_OUTOFMEMORY;
    };
    *lock(&extra.host) = None;
    lock(&extra.waiters).clear();
    extra.asked.store(initial, Ordering::Release);
    let object = std::ptr::with_exposed_provenance_mut::<Object<FenceState>>(at);
    unsafe {
        object.write(Object::fixed(
            &TABLE,
            FenceState {
                value: AtomicU64::new(initial),
                flags,
                slot: u32::try_from(slot).unwrap_or(u32::MAX),
            },
        ));
    }
    extra.live.store(true, Ordering::Release);
    unsafe { hand_over_with::<FenceState>(object.cast(), iid, out, release) }
}

/// `Release`: the last reference gives the slot back once the GPU has
/// passed everything submitted so far.
///
/// # Safety
///
/// `this` is a live fence of Ravana's and the caller gives up one
/// reference.
unsafe extern "system" fn release(this: *mut c_void) -> u32 {
    let left = unsafe { unreference::<FenceState>(this) };
    if left == 0 {
        let slot =
            usize::try_from(unsafe { Object::<FenceState>::get(this) }.slot).unwrap_or(usize::MAX);
        if let Some(extra) = extra(slot) {
            extra.live.store(false, Ordering::Release);
            slab::give(slot, &Stamp::now());
        }
    }
    left
}

/// `GetCompletedValue`.
///
/// # Safety
///
/// `this` is a fence of Ravana's.
unsafe extern "system" fn completed(this: *mut c_void) -> u64 {
    unsafe { Object::<FenceState>::get(this) }
        .value
        .load(Ordering::Acquire)
}

thread_local! {
    /// The event this thread waits on for blocking fence waits.
    static WAIT_EVENT: OnceCell<Option<HANDLE>> = const { OnceCell::new() };
}

/// This thread's event for blocking waits, made the first time.
fn wait_event() -> Option<HANDLE> {
    WAIT_EVENT.with(|event| {
        *event.get_or_init(|| unsafe { CreateEventW(None, false, false, PCWSTR::null()) }.ok())
    })
}

/// Blocks until `fence` reaches `value` through its PC fence, logging a
/// wait that goes on over [`SLOW_WAIT`].
fn block_on_host(fence: Fence, host: &ID3D12Fence, value: u64) {
    let Some(event) = wait_event() else {
        let _ = unsafe { host.SetEventOnCompletion(value, HANDLE::default()) };
        return;
    };
    let started = Instant::now();
    let mut logged = false;
    while unsafe { host.GetCompletedValue() } < value {
        if unsafe { host.SetEventOnCompletion(value, event) }.is_err() {
            return;
        }
        let waited = unsafe { WaitForSingleObject(event, 2000) };
        if waited != WAIT_OBJECT_0 && !logged && started.elapsed() >= SLOW_WAIT {
            logged = true;
            tracing::warn!(
                target: "d3d12",
                wanted = value,
                now = fence.value(),
                "the game has waited over two seconds for a fence"
            );
        }
    }
}

/// Blocks until `fence` reaches `value` with no PC fence: only the CPU
/// moves it.
fn block_on_cpu(fence: Fence, value: u64) {
    let mut guard = lock(&fence.extra.waiters);
    let mut logged = false;
    while fence.value() < value {
        let (next, timeout) = fence
            .extra
            .moved
            .wait_timeout(guard, SLOW_WAIT)
            .unwrap_or_else(PoisonError::into_inner);
        guard = next;
        if timeout.timed_out() && !logged {
            logged = true;
            tracing::warn!(
                target: "d3d12",
                wanted = value,
                now = fence.value(),
                "the game has waited over two seconds for a fence"
            );
        }
    }
}

/// `SetEventOnCompletion(value, event)`: the event is set once the fence
/// reaches `value`; with no event, the call waits until then.
///
/// # Safety
///
/// `this` is a fence of Ravana's.
unsafe extern "system" fn set_event_on_completion(
    this: *mut c_void,
    value: u64,
    event: HANDLE,
) -> i32 {
    let Some(fence) = (unsafe { Fence::of(this) }) else {
        return S_OK;
    };
    if fence.value() >= value {
        if !event.0.is_null() {
            let _ = unsafe { SetEvent(event) };
        }
        return S_OK;
    }
    match fence.host() {
        Some(host) if event.0.is_null() => block_on_host(fence, host.fence(), value),
        Some(host) => {
            if let Err(error) = unsafe { host.fence().SetEventOnCompletion(value, event) } {
                tracing::warn!(target: "d3d12", %error, "a PC fence would not take an event");
            }
        }
        None if event.0.is_null() => block_on_cpu(fence, value),
        None => {
            let mut waiters = lock(&fence.extra.waiters);
            if fence.value() >= value {
                let _ = unsafe { SetEvent(event) };
            } else {
                waiters.push((value, event.0.expose_provenance()));
            }
        }
    }
    S_OK
}

/// `Signal(value)` from the CPU.
///
/// # Safety
///
/// `this` is a fence of Ravana's.
unsafe extern "system" fn signal(this: *mut c_void, value: u64) -> i32 {
    if let Some(fence) = unsafe { Fence::of(this) } {
        fence.store(value);
    }
    S_OK
}

/// `GetCreationFlags`.
///
/// # Safety
///
/// `this` is a fence of Ravana's.
unsafe extern "system" fn creation_flags(this: *mut c_void) -> u32 {
    unsafe { Object::<FenceState>::get(this) }.flags
}

/// The fence's GPU address: where its value lies, a title address the
/// GPU writes and the game reads.
///
/// # Safety
///
/// `this` is a fence of Ravana's.
unsafe extern "system" fn gpu_address(this: *mut c_void) -> u64 {
    let value = std::ptr::from_ref(&unsafe { Object::<FenceState>::get(this) }.value);
    u64::try_from(value.addr()).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use std::ffi::c_void;

    use windows::Win32::Graphics::Direct3D12::ID3D12Fence;
    use windows::core::Interface;

    use super::{Fence, VALUE, completed, create, gpu_address, signal};

    /// Makes a fence starting at `initial`.
    fn make(initial: u64) -> *mut c_void {
        let iid = ID3D12Fence::IID;
        let mut fence: *mut c_void = std::ptr::null_mut();
        assert_eq!(
            unsafe {
                create(
                    std::ptr::null_mut(),
                    initial,
                    0,
                    &raw const iid,
                    &raw mut fence,
                )
            },
            0
        );
        fence
    }

    /// The value is at 0x10, read through the GPU address too, moves with
    /// signals, and its address names the fence.
    #[test]
    fn values() {
        let fence = make(5);
        let address = unsafe { gpu_address(fence) };
        assert_eq!(address, u64::try_from(fence.addr() + VALUE).unwrap());
        assert!((1_u64 << 32..1 << 37).contains(&address));
        assert_eq!(unsafe { completed(fence) }, 5);
        assert_eq!(unsafe { signal(fence, 9) }, 0);
        assert_eq!(unsafe { (address as *const u64).read() }, 9);
        unsafe { Fence::of(fence) }.unwrap().store(12);
        assert_eq!(unsafe { completed(fence) }, 12);
        let named = Fence::at_value(address).unwrap();
        assert_eq!(named.value(), 12);
        assert!(Fence::at_value(address + 8).is_none());
        assert!(unsafe { Fence::of(fence) }.is_some());
    }

    /// A PC fence made later starts at the value, and follows CPU signals.
    #[test]
    fn host_fence_follows() {
        let Some(_card) = crate::host::card() else {
            return;
        };
        let fence = make(3);
        let named = unsafe { Fence::of(fence) }.unwrap();
        let Some(host) = named.host() else {
            return;
        };
        assert_eq!(unsafe { host.fence().GetCompletedValue() }, 3);
        unsafe { signal(fence, 8) };
        assert_eq!(unsafe { host.fence().GetCompletedValue() }, 8);
        assert!(host.on_its_way(8));
    }
}
