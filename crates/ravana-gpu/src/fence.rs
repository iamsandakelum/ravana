//! Fences. The value sits right after the header, where the game also reads
//! it straight from memory at the fence's GPU address.

use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, PoisonError};
use std::time::Duration;

use windows::Win32::Foundation::HANDLE;
use windows::Win32::Graphics::Direct3D12::{ID3D12Fence, ID3D12Fence1};
use windows::Win32::System::Threading::SetEvent;
use windows::core::{GUID, Interface};

use crate::object::{
    Kind, Object, PAGEABLE, S_OK, SLOTS, Table, add_ref, hand_over, kind, missing_slots, query,
    release, table,
};

/// How long a blocking wait for a value goes before it is logged.
const SLOW_WAIT: Duration = Duration::from_secs(2);

/// The fence's method table.
static TABLE: Table = Table({
    let mut slots: [*const (); SLOTS] = table(
        missing_slots!(kind::FENCE),
        query::<FenceState> as *const (),
        add_ref::<FenceState> as *const (),
        release::<FenceState> as *const (),
    );
    slots[8] = completed as *const ();
    slots[9] = set_event_on_completion as *const ();
    slots[10] = signal as *const ();
    slots[11] = creation_flags as *const ();
    slots[12] = gpu_address as *const ();
    slots
});

/// A fence.
#[repr(C)]
#[derive(Debug)]
pub(crate) struct FenceState {
    /// The value, at offset 0x10 of the object.
    value: AtomicU64,
    /// Creation flags.
    flags: u32,
    /// Events to set once the value reaches theirs, as handle values.
    waiters: Mutex<Vec<(u64, usize)>>,
    /// Woken whenever the value moves.
    moved: Condvar,
}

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

impl FenceState {
    /// Moves the value to `value` and sets the events now due.
    fn reach(&self, value: u64) {
        self.value.store(value, Ordering::Release);
        let due: Vec<usize> = {
            let mut waiters = self.waiters.lock().unwrap_or_else(PoisonError::into_inner);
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
            let _ = unsafe { SetEvent(HANDLE(event as *mut c_void)) };
        }
        self.moved.notify_all();
    }
}

/// `CreateFence(initial value, flags, iid, out)`.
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
    let fence = Object::create(
        &TABLE,
        FenceState {
            value: AtomicU64::new(initial),
            flags,
            waiters: Mutex::new(Vec::new()),
            moved: Condvar::new(),
        },
    );
    unsafe { hand_over::<FenceState>(fence, iid, out) }
}

/// Signals the fence object at `fence` from a queue: the work before it is
/// done once the queue has run it.
///
/// # Safety
///
/// `fence` is null or a fence object of Ravana's.
pub(crate) unsafe fn signal_from_queue(fence: *mut c_void, value: u64) {
    if !fence.is_null() {
        unsafe { Object::<FenceState>::get(fence) }.reach(value);
    }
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
    let fence = unsafe { Object::<FenceState>::get(this) };
    if !event.0.is_null() {
        if fence.value.load(Ordering::Acquire) >= value {
            let _ = unsafe { SetEvent(event) };
        } else {
            fence
                .waiters
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push((value, event.0.addr()));
        }
        return S_OK;
    }
    let mut guard = fence.waiters.lock().unwrap_or_else(PoisonError::into_inner);
    let mut logged = false;
    while fence.value.load(Ordering::Acquire) < value {
        let (next, timeout) = fence
            .moved
            .wait_timeout(guard, SLOW_WAIT)
            .unwrap_or_else(PoisonError::into_inner);
        guard = next;
        if timeout.timed_out() && !logged {
            logged = true;
            tracing::warn!(
                target: "d3d12",
                wanted = value,
                now = fence.value.load(Ordering::Acquire),
                "the game has waited over two seconds for a fence"
            );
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
    unsafe { Object::<FenceState>::get(this) }.reach(value);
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

/// The fence's GPU address: where its value lies, which the game reads.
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

    use super::{completed, create, gpu_address, signal, signal_from_queue};

    /// The value is at 0x10, read through the GPU address too, and moves
    /// with signals.
    #[test]
    fn values() {
        let iid = ID3D12Fence::IID;
        let mut fence: *mut c_void = std::ptr::null_mut();
        assert_eq!(
            unsafe { create(std::ptr::null_mut(), 5, 0, &raw const iid, &raw mut fence) },
            0
        );
        let address = unsafe { gpu_address(fence) };
        assert_eq!(address, u64::try_from(fence.addr() + 0x10).unwrap());
        assert_eq!(unsafe { completed(fence) }, 5);
        assert_eq!(unsafe { signal(fence, 9) }, 0);
        assert_eq!(unsafe { (address as *const u64).read() }, 9);
        unsafe { signal_from_queue(fence, 12) };
        assert_eq!(unsafe { completed(fence) }, 12);
    }
}
