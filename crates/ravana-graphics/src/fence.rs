//! The console's fence: the object header, then at 0x10 the 64-bit value
//! the title also reads straight from memory (the fence's GPU address is
//! that value's address, as GPU addresses are the title's own here), its
//! creation flags and the events waiting for values. Setting a value sets
//! and forgets every event it reaches and wakes everyone waiting on the
//! value's address. A wait with no event first waits for everything free
//! in the submission line to be done, then blocks for up to 250 ms on
//! that address, letting the queues release what they hold, and then
//! fails with a warning.

use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, Once, PoisonError};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::HANDLE;
use windows::Win32::Graphics::Direct3D12::{
    ID3D12DeviceChild, ID3D12Fence, ID3D12Fence1, ID3D12Object, ID3D12Pageable,
};
use windows::Win32::System::Threading::{SetEvent, WaitOnAddress, WakeByAddressAll};
use windows::core::{GUID, Interface};

use crate::object::{self, Answers, E_NOTIMPL, Kind, Object, S_OK, SLOTS, Table, unwritten_slots};
use crate::queue::fallback;

/// The longest a wait with no event blocks.
const BLOCKING_LIMIT: Duration = Duration::from_millis(250);

/// The longest one wait on the value's address takes, in milliseconds.
const LONGEST_LOOK: u128 = 10;

/// A fence's state after the header, the value first, at 0x10.
#[repr(C)]
#[derive(Debug)]
pub struct Fence {
    /// The value, which the title reads from memory too.
    value: AtomicU64,
    /// The creation flags.
    flags: u32,
    /// The events waiting, each with the value it waits for and when it
    /// was asked for.
    waiting: Mutex<Vec<(u64, usize, Instant)>>,
}

impl Answers for Fence {
    const KIND: Kind = Kind::Fence;
    const IDS: &'static [GUID] = &[
        ID3D12Fence::IID,
        ID3D12Fence1::IID,
        ID3D12Pageable::IID,
        ID3D12DeviceChild::IID,
        ID3D12Object::IID,
    ];
}

/// The fences' table: the object methods, `GetDevice`, the completed
/// value, an event on completion, the title's signal, the creation flags
/// and the GPU address.
pub(crate) static TABLE: Table = Table({
    let mut slots: [*const (); SLOTS] = object::table(
        unwritten_slots!(Kind::Fence),
        object::query::<Fence> as *const (),
        object::release::<Fence> as *const (),
    );
    slots[7] = object::get_device::<Fence> as *const ();
    slots[8] = completed_value as *const ();
    slots[9] = set_event_on_completion as *const ();
    slots[10] = signal as *const ();
    slots[11] = creation_flags as *const ();
    slots[12] = gpu_address as *const ();
    slots
});

/// The state of the fence at `this`.
///
/// # Safety
///
/// `this` is a live fence.
unsafe fn state<'a>(this: *const c_void) -> &'a Fence {
    unsafe { Object::<Fence>::state(this) }
}

/// `CreateFence(initial, flags, iid, out)`, device slot 36.
///
/// # Safety
///
/// `iid` is null or an id; `out` is null or room for a pointer.
pub unsafe extern "system" fn create(
    _device: *mut c_void,
    initial: u64,
    flags: u32,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    let fence = Fence {
        value: AtomicU64::new(initial),
        flags,
        waiting: Mutex::new(Vec::new()),
    };
    unsafe { object::give::<Fence>(Object::boxed(&TABLE, fence), iid, out) }
}

/// The value of the fence at `this` now.
///
/// # Safety
///
/// `this` is a live fence.
pub unsafe fn value(this: *const c_void) -> u64 {
    unsafe { state(this) }.value.load(Ordering::Acquire)
}

/// A queue's signal of the fence at `this` to `value`: behind the flights
/// in the air when there are any, spec 03 3.9, else set now as
/// [`set_now`] sets it.
///
/// # Safety
///
/// `this` is a live fence.
pub unsafe fn set(this: *const c_void, value: u64) {
    if crate::list::flights::behind(this, value) {
        return;
    }
    unsafe { set_now(this, value) };
}

/// Since the events' last line: events asked for a value not reached yet,
/// those set, and the microseconds from the asking to the setting.
static EVENTS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// The events' line each meter second, per frame: events the game asked
/// to be set at a value its fences had not reached, those set, and the
/// milliseconds from each asking to its setting, the most the game's
/// threads could have waited on them.
fn speak_events(frames: u64, _long: bool) {
    let [asked, set, micros] = EVENTS
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed));
    if asked + set == 0 {
        return;
    }
    let per = |count: u64| format!("{:.1}", per_frame(count, frames));
    let millis = |micros: u64| format!("{:.2}", per_frame(micros, frames) / 1000.0);
    tracing::info!(target: "host", asked = per(asked), set = per(set), asked_to_set_ms = millis(micros), "events the game waits on for fence values, a frame");
}

/// `count` a frame of `frames` frames.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's counts are far below 2^52"
)]
fn per_frame(count: u64, frames: u64) -> f64 {
    count as f64 / frames.max(1) as f64
}

/// Sets the fence at `this` to `value` now: every event waiting for a value
/// it reaches is set and forgotten, the time since it was asked for
/// counted, then everyone waiting on its address is woken.
///
/// # Safety
///
/// `this` is a live fence.
pub unsafe fn set_now(this: *const c_void, value: u64) {
    let fence = unsafe { state(this) };
    let mut waiting = fence.waiting.lock().unwrap_or_else(PoisonError::into_inner);
    fence.value.store(value, Ordering::Release);
    waiting.retain(|&(wanted, event, asked)| {
        if wanted > value {
            return true;
        }
        let _ = unsafe { SetEvent(HANDLE(std::ptr::with_exposed_provenance_mut(event))) };
        let waited = u64::try_from(asked.elapsed().as_micros()).unwrap_or(u64::MAX);
        EVENTS[1].fetch_add(1, Ordering::Relaxed);
        EVENTS[2].fetch_add(waited, Ordering::Relaxed);
        false
    });
    drop(waiting);
    unsafe { WakeByAddressAll(std::ptr::from_ref(&fence.value).cast()) };
}

/// `GetCompletedValue`.
///
/// # Safety
///
/// `this` is a live fence.
unsafe extern "system" fn completed_value(this: *mut c_void) -> u64 {
    unsafe { value(this) }
}

/// `SetEventOnCompletion(value, event)`: a value already reached sets the
/// event at once; an event waits for its value; with no event the call
/// waits for everything free in the submission line to be done, then
/// blocks for up to 250 ms, letting the queues release what they hold
/// while it looks, and fails with a warning when the value is not reached.
///
/// # Safety
///
/// `this` is a live fence; `event` is null or an event handle.
unsafe extern "system" fn set_event_on_completion(
    this: *mut c_void,
    value: u64,
    event: HANDLE,
) -> i32 {
    let fence = unsafe { state(this) };
    {
        let mut waiting = fence.waiting.lock().unwrap_or_else(PoisonError::into_inner);
        if fence.value.load(Ordering::Acquire) >= value {
            if !event.is_invalid() {
                let _ = unsafe { SetEvent(event) };
            }
            return S_OK;
        }
        if !event.is_invalid() {
            static SPEAKING: Once = Once::new();
            SPEAKING.call_once(|| crate::output::meter::add_speaker(speak_events));
            waiting.push((value, event.0.expose_provenance(), Instant::now()));
            EVENTS[0].fetch_add(1, Ordering::Relaxed);
            return S_OK;
        }
    }
    unsafe { block(fence, value) }
}

/// Blocks until `fence` reaches `value`: first until everything free in
/// the submission line has been done, then for up to 250 ms, waiting on
/// the value's address up to 10 ms at a time and letting the queues
/// release what they hold after each; `E_NOTIMPL` with a warning when
/// time runs out.
///
/// # Safety
///
/// `fence` is a live fence's state.
unsafe fn block(fence: &Fence, value: u64) -> i32 {
    crate::queue::jobs::drain();
    crate::list::flights::drain_for(crate::list::flights::Why::Fence);
    let deadline = Instant::now() + BLOCKING_LIMIT;
    fallback::release(false);
    loop {
        let seen = fence.value.load(Ordering::Acquire);
        if seen >= value {
            return S_OK;
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            tracing::warn!(target: "d3d12", value, seen, "a fence waited on without an event was not reached in 250 ms");
            return E_NOTIMPL;
        }
        let millis = u32::try_from(left.as_millis().clamp(1, LONGEST_LOOK)).unwrap_or(1);
        let address = std::ptr::from_ref(&fence.value).cast::<c_void>();
        let compared = std::ptr::from_ref(&seen).cast::<c_void>();
        let _ = unsafe { WaitOnAddress(address, compared, size_of::<u64>(), Some(millis)) };
        fallback::release(false);
    }
}

/// `Signal(value)`, the title's signal from the processor: the value set,
/// then the queues release what they hold.
///
/// # Safety
///
/// `this` is a live fence.
unsafe extern "system" fn signal(this: *mut c_void, value: u64) -> i32 {
    unsafe { set_now(this, value) };
    fallback::release(false);
    S_OK
}

/// `GetCreationFlags`.
///
/// # Safety
///
/// `this` is a live fence.
unsafe extern "system" fn creation_flags(this: *mut c_void) -> u32 {
    unsafe { state(this) }.flags
}

/// The console's GPU address of the fence: its value's address.
///
/// # Safety
///
/// `this` is a live fence.
unsafe extern "system" fn gpu_address(this: *mut c_void) -> u64 {
    let address = std::ptr::from_ref(&unsafe { state(this) }.value).addr();
    u64::try_from(address).unwrap_or(0)
}

/// Takes a reference to the fence at `this` for work that holds it.
///
/// # Safety
///
/// `this` is a live fence.
pub unsafe fn hold(this: *mut c_void) {
    unsafe { object::add_ref(this) };
}

/// Gives back a reference [`hold`] took.
///
/// # Safety
///
/// `this` is a fence [`hold`] took a reference to.
pub unsafe fn let_go(this: *mut c_void) {
    unsafe { object::release::<Fence>(this) };
}
