//! Spec 03 cases 8.31 and 8.32 and spec 08 case 8.11's signal: the
//! console's fence, its events, its blocking wait and its GPU address, and
//! queues signalling and waiting on fences with the line off, in order.

use std::ffi::c_void;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Graphics::Direct3D12::{ID3D12CommandQueue, ID3D12Fence, ID3D12Fence1};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::core::{GUID, Interface, PCWSTR};

use super::{ask, method};
use crate::fence;
use crate::object::{E_INVALIDARG, E_NOTIMPL, S_OK};
use crate::queue::{self, Description, has_newer_layout, in_layout, slot};

/// `Release` and other methods taking only the object.
type Count = unsafe extern "system" fn(*mut c_void) -> u32;

/// `GetCompletedValue` and the GPU address.
type Read = unsafe extern "system" fn(*mut c_void) -> u64;

/// `SetEventOnCompletion`.
type OnCompletion = unsafe extern "system" fn(*mut c_void, u64, HANDLE) -> i32;

/// A fence's `Signal`.
type FenceSignal = unsafe extern "system" fn(*mut c_void, u64) -> i32;

/// A queue's `Signal` and `Wait`.
type QueueCall = unsafe extern "system" fn(*mut c_void, *mut c_void, u64) -> i32;

/// A fence made at `initial` with `flags`, asked for as `id`.
fn new_fence(initial: u64, flags: u32, id: &GUID) -> *mut c_void {
    let mut out = std::ptr::null_mut();
    let made = unsafe { fence::create(std::ptr::null_mut(), initial, flags, id, &raw mut out) };
    assert_eq!(made, S_OK);
    out
}

/// The value the fence at `this` reports.
fn completed(this: *mut c_void) -> u64 {
    let call: Read = unsafe { method(this, 0x40) };
    unsafe { call(this) }
}

/// Releases the object at `this` once: the references left.
fn release(this: *mut c_void) -> u32 {
    let call: Count = unsafe { method(this, 0x10) };
    unsafe { call(this) }
}

/// Whether `event` is set.
fn is_set(event: HANDLE) -> bool {
    let waited = unsafe { WaitForSingleObject(event, 0) };
    waited == WAIT_OBJECT_0
}

/// Case 8.31: a fence made at 2 reports 2; an event set for 6 waits;
/// signalling 6 sets it; asking for 6 again sets an event at once; a wait
/// for 11 without an event fails after its time; the GPU address holds 6;
/// the last release lets the fence go.
#[test]
fn fences_and_their_events() {
    let made = new_fence(2, 0, &ID3D12Fence::IID);
    assert_eq!(completed(made), 2);
    let event = unsafe { CreateEventW(None, true, false, PCWSTR::null()) }.unwrap();
    let on_completion: OnCompletion = unsafe { method(made, 0x48) };
    assert_eq!(unsafe { on_completion(made, 6, event) }, S_OK);
    assert!(!is_set(event));
    let signal: FenceSignal = unsafe { method(made, 0x50) };
    assert_eq!(unsafe { signal(made, 6) }, S_OK);
    assert!(is_set(event));
    let again = unsafe { CreateEventW(None, true, false, PCWSTR::null()) }.unwrap();
    assert_eq!(unsafe { on_completion(made, 6, again) }, S_OK);
    assert!(is_set(again));
    let started = Instant::now();
    assert_eq!(
        unsafe { on_completion(made, 11, HANDLE::default()) },
        E_NOTIMPL
    );
    assert!(started.elapsed() >= Duration::from_millis(200));
    let address: Read = unsafe { method(made, 0x60) };
    let value = std::ptr::with_exposed_provenance::<u64>(
        usize::try_from(unsafe { address(made) }).unwrap(),
    );
    assert_eq!(unsafe { value.read() }, 6);
    assert_eq!(value.addr(), made.addr() + 0x10);
    assert_eq!(release(made), 0);
    for handle in [event, again] {
        unsafe { CloseHandle(handle) }.unwrap();
    }
}

/// A wait without an event returns as soon as another thread signals the
/// value it waits for.
#[test]
fn a_blocking_wait_sees_a_signal() {
    let made = new_fence(0, 0, &ID3D12Fence::IID);
    let address = made.expose_provenance();
    let signaller = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(30));
        unsafe { fence::set(std::ptr::with_exposed_provenance_mut(address), 4) };
    });
    let on_completion: OnCompletion = unsafe { method(made, 0x48) };
    assert_eq!(unsafe { on_completion(made, 4, HANDLE::default()) }, S_OK);
    signaller.join().unwrap();
    assert_eq!(release(made), 0);
}

/// Case 8.32: made as `ID3D12Fence1` with flags 3, the flags read back 3;
/// made as `ID3D12Fence` with flags 1, it answers `ID3D12Fence1` with
/// itself, two references held, and its releases count down to nothing.
#[test]
fn fence_flags_and_ids() {
    let first = new_fence(0, 3, &ID3D12Fence1::IID);
    let flags: Count = unsafe { method(first, 0x58) };
    assert_eq!(unsafe { flags(first) }, 3);
    assert_eq!(release(first), 0);
    let second = new_fence(0, 1, &ID3D12Fence::IID);
    assert_eq!(ask(second, 0, &ID3D12Fence1::IID), (S_OK, second));
    assert_eq!(unsafe { flags(second) }, 1);
    assert_eq!(release(second), 1);
    assert_eq!(release(second), 0);
}

/// A queue of `list_type`, in whichever layout the device gives now.
fn new_queue(list_type: u32) -> *mut c_void {
    let description = Description {
        list_type,
        ..Description::default()
    };
    let mut out = std::ptr::null_mut();
    let id = ID3D12CommandQueue::IID;
    let made = unsafe { queue::make(description, false, &raw const id, &raw mut out) };
    assert_eq!(made, S_OK);
    out
}

/// The queue's method at old slot `old`, in its layout.
fn queue_call(queue: *mut c_void, old: usize) -> QueueCall {
    let newer = unsafe { has_newer_layout(queue) };
    unsafe { method(queue, in_layout(old, newer) * 8) }
}

/// Case 8.11's signal: a queue holding nothing sets the fence at once; no
/// fence is invalid.
#[test]
fn an_idle_queue_signals_at_once() {
    let queue = new_queue(0);
    let made = new_fence(0, 0, &ID3D12Fence::IID);
    let signal = queue_call(queue, slot::SIGNAL);
    assert_eq!(unsafe { signal(queue, made, 9) }, S_OK);
    assert_eq!(completed(made), 9);
    assert_eq!(
        unsafe { signal(queue, std::ptr::null_mut(), 1) },
        E_INVALIDARG
    );
    assert_eq!(release(queue), 0);
    assert_eq!(release(made), 0);
}

/// A queue whose wait stands holds what it is given after it, a signal
/// among it, until the processor signals the waited fence; another queue
/// is not held; a queue let go with a signal still held never sets it, and
/// the fences it held are given back.
#[test]
fn waits_hold_their_queue_alone() {
    let (first, second) = (new_queue(2), new_queue(0));
    let (waited, signalled, other) = (
        new_fence(0, 0, &ID3D12Fence::IID),
        new_fence(0, 0, &ID3D12Fence::IID),
        new_fence(0, 0, &ID3D12Fence::IID),
    );
    let wait = queue_call(first, slot::WAIT);
    let signal = queue_call(first, slot::SIGNAL);
    assert_eq!(unsafe { wait(first, waited, 3) }, S_OK);
    assert_eq!(unsafe { signal(first, signalled, 4) }, S_OK);
    assert_eq!(completed(signalled), 0);
    let other_signal = queue_call(second, slot::SIGNAL);
    assert_eq!(unsafe { other_signal(second, other, 5) }, S_OK);
    assert_eq!(completed(other), 5);
    let processor: FenceSignal = unsafe { method(waited, 0x50) };
    assert_eq!(unsafe { processor(waited, 3) }, S_OK);
    assert_eq!(completed(signalled), 4);
    assert_eq!(unsafe { wait(first, waited, 7) }, S_OK);
    assert_eq!(unsafe { signal(first, signalled, 8) }, S_OK);
    assert_eq!(release(first), 0);
    assert_eq!(completed(signalled), 4);
    for made in [second, waited, signalled, other] {
        assert_eq!(release(made), 0);
    }
}
