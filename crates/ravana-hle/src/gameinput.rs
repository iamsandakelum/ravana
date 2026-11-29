//! `gameinput.dll`: the console's input API. The game sees an input system
//! with no devices yet: readings are never found and device callbacks are
//! never called. Pads, keyboard and mouse arrive with Ravana's input layer.

use std::ffi::c_void;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Instant;

/// `S_OK`.
const S_OK: i32 = 0;

/// `E_NOTIMPL`.
const E_NOTIMPL: i32 = 0x8000_4001_u32.cast_signed();

/// `E_NOINTERFACE`.
const E_NOINTERFACE: i32 = 0x8000_4002_u32.cast_signed();

/// `E_INVALIDARG`.
const E_INVALIDARG: i32 = 0x8007_0057_u32.cast_signed();

/// `GAMEINPUT_E_DEVICE_NOT_FOUND`.
const DEVICE_NOT_FOUND: i32 = 0x838A_0002_u32.cast_signed();

/// `GAMEINPUT_E_READING_NOT_FOUND`.
const READING_NOT_FOUND: i32 = 0x838A_0003_u32.cast_signed();

/// Methods of `IGameInput`, `IUnknown`'s three included.
const SLOTS: usize = 22;

/// The input object's method table.
static TABLE: Table = Table([
    query_interface as *const (),
    add_ref as *const (),
    release as *const (),
    timestamp as *const (),
    current_reading as *const (),
    next_reading as *const (),
    previous_reading as *const (),
    temporal_reading as *const (),
    register_reading as *const (),
    register_device as *const (),
    register_system_button as *const (),
    register_keyboard_layout as *const (),
    stop_callback as *const (),
    unregister_callback as *const (),
    create_dispatcher as *const (),
    create_aggregate as *const (),
    find_from_id as *const (),
    find_from_other as *const (),
    find_from_other as *const (),
    find_from_other as *const (),
    enable_oem_device as *const (),
    set_focus_policy as *const (),
]);

/// The one input object, shared by every caller and never freed.
static INPUT: Object = Object { table: &TABLE };

/// The next callback token.
static NEXT_TOKEN: AtomicU64 = AtomicU64::new(1);

/// When the input system started; timestamps count microseconds from it.
static START: LazyLock<Instant> = LazyLock::new(Instant::now);

/// Whether a device callback registration has been logged.
static LISTENING: AtomicBool = AtomicBool::new(false);

/// A COM method table.
#[repr(transparent)]
struct Table([*const (); SLOTS]);

unsafe impl Sync for Table {}

/// A COM object: a pointer to its method table.
#[repr(C)]
struct Object {
    /// The method table.
    table: &'static Table,
}

/// The game's pointer to one of the input system's objects.
type This = *const c_void;

/// Where the game wants an interface pointer.
type Out = *mut *const c_void;

/// Ravana's implementation of the `gameinput.dll` export with `ordinal`.
pub(crate) fn find_ordinal(ordinal: u16) -> Option<*const ()> {
    (ordinal == 1).then_some(create as *const ())
}

/// `GameInputCreate`, the library's only export: the shared input object.
///
/// # Safety
///
/// `out` is null or points to room for an interface pointer.
unsafe extern "system" fn create(out: Out) -> i32 {
    if out.is_null() {
        return E_INVALIDARG;
    }
    LazyLock::force(&START);
    tracing::info!(target: "input", "the game opened the input system; no devices yet");
    unsafe { out.write(std::ptr::from_ref(&INPUT).cast()) };
    S_OK
}

/// Clears an interface pointer the game passed and returns `result`.
///
/// # Safety
///
/// `out` is null or points to room for an interface pointer.
unsafe fn fail(out: Out, result: i32) -> i32 {
    if !out.is_null() {
        unsafe { out.write(std::ptr::null()) };
    }
    result
}

/// Hands the game a fresh callback token.
///
/// # Safety
///
/// `out` is null or points to room for a token.
unsafe fn token(out: *mut u64) -> i32 {
    if !out.is_null() {
        unsafe { out.write(NEXT_TOKEN.fetch_add(1, Ordering::Relaxed)) };
    }
    S_OK
}

/// `QueryInterface`: the object answers to no other interface.
unsafe extern "system" fn query_interface(_this: This, _iid: *const c_void, out: Out) -> i32 {
    unsafe { fail(out, E_NOINTERFACE) }
}

/// `AddRef`: the object lives as long as the process.
extern "system" fn add_ref(_this: This) -> u32 {
    1
}

/// `Release`: the object lives as long as the process.
extern "system" fn release(_this: This) -> u32 {
    1
}

/// `GetCurrentTimestamp`: microseconds since the input system started.
extern "system" fn timestamp(_this: This) -> u64 {
    u64::try_from(START.elapsed().as_micros()).unwrap_or(u64::MAX)
}

/// `GetCurrentReading`: there is none.
unsafe extern "system" fn current_reading(_this: This, _kind: u32, _device: This, out: Out) -> i32 {
    unsafe { fail(out, READING_NOT_FOUND) }
}

/// `GetNextReading`: there is none.
unsafe extern "system" fn next_reading(
    _this: This,
    _reference: This,
    _kind: u32,
    _device: This,
    out: Out,
) -> i32 {
    unsafe { fail(out, READING_NOT_FOUND) }
}

/// `GetPreviousReading`: there is none.
unsafe extern "system" fn previous_reading(
    _this: This,
    _reference: This,
    _kind: u32,
    _device: This,
    out: Out,
) -> i32 {
    unsafe { fail(out, READING_NOT_FOUND) }
}

/// `GetTemporalReading`: there is none.
unsafe extern "system" fn temporal_reading(
    _this: This,
    _timestamp: u64,
    _device: This,
    out: Out,
) -> i32 {
    unsafe { fail(out, READING_NOT_FOUND) }
}

/// `RegisterReadingCallback`: registered; never called.
unsafe extern "system" fn register_reading(
    _this: This,
    _device: This,
    _kind: u32,
    _threshold: f32,
    _context: *mut c_void,
    _callback: *const c_void,
    out: *mut u64,
) -> i32 {
    unsafe { token(out) }
}

/// `RegisterDeviceCallback`: registered; with no devices it is never
/// called.
unsafe extern "system" fn register_device(
    _this: This,
    _device: This,
    kind: u32,
    status: u32,
    enumeration: u32,
    _context: *mut c_void,
    _callback: *const c_void,
    out: *mut u64,
) -> i32 {
    if !LISTENING.swap(true, Ordering::Relaxed) {
        tracing::debug!(
            target: "input",
            kind = format_args!("{kind:#x}"),
            status = format_args!("{status:#x}"),
            enumeration,
            "the game listens for input devices"
        );
    }
    unsafe { token(out) }
}

/// `RegisterSystemButtonCallback`: registered; never called.
unsafe extern "system" fn register_system_button(
    _this: This,
    _device: This,
    _buttons: u32,
    _context: *mut c_void,
    _callback: *const c_void,
    out: *mut u64,
) -> i32 {
    unsafe { token(out) }
}

/// `RegisterKeyboardLayoutCallback`: registered; never called.
unsafe extern "system" fn register_keyboard_layout(
    _this: This,
    _device: This,
    _context: *mut c_void,
    _callback: *const c_void,
    out: *mut u64,
) -> i32 {
    unsafe { token(out) }
}

/// `StopCallback`: nothing runs.
extern "system" fn stop_callback(_this: This, _token: u64) {}

/// `UnregisterCallback`: nothing runs, so nothing to wait for.
extern "system" fn unregister_callback(_this: This, _token: u64, _timeout: u64) -> bool {
    true
}

/// `CreateDispatcher`: not offered.
unsafe extern "system" fn create_dispatcher(_this: This, out: Out) -> i32 {
    unsafe { fail(out, E_NOTIMPL) }
}

/// `CreateAggregateDevice`: not offered.
unsafe extern "system" fn create_aggregate(_this: This, _kind: u32, out: Out) -> i32 {
    unsafe { fail(out, E_NOTIMPL) }
}

/// `FindDeviceFromId`: no devices.
unsafe extern "system" fn find_from_id(_this: This, _id: *const c_void, out: Out) -> i32 {
    unsafe { fail(out, DEVICE_NOT_FOUND) }
}

/// `FindDeviceFromObject`, `FindDeviceFromPlatformHandle` and
/// `FindDeviceFromPlatformString`: no devices.
unsafe extern "system" fn find_from_other(_this: This, _value: *const c_void, out: Out) -> i32 {
    unsafe { fail(out, DEVICE_NOT_FOUND) }
}

/// `EnableOemDeviceSupport`: accepted.
extern "system" fn enable_oem_device(
    _this: This,
    _vendor: u16,
    _product: u16,
    _interface: u8,
    _collection: u8,
) -> i32 {
    S_OK
}

/// `SetFocusPolicy`: Ravana's input layer will decide focus itself.
extern "system" fn set_focus_policy(_this: This, _policy: u32) {}

#[cfg(test)]
mod tests {
    use std::ffi::c_void;

    use super::{READING_NOT_FOUND, SLOTS, create, find_ordinal};

    /// The game's view: a shared object whose methods answer as an input
    /// system with no devices.
    #[test]
    fn an_input_system_with_no_devices() {
        assert!(find_ordinal(1).is_some());
        assert!(find_ordinal(2).is_none());
        let mut object: *const c_void = std::ptr::null();
        assert_eq!(unsafe { create(&raw mut object) }, 0);
        let table = unsafe { object.cast::<*const [usize; SLOTS]>().read() };
        let slots = unsafe { table.read() };
        let current: unsafe extern "system" fn(
            *const c_void,
            u32,
            *const c_void,
            *mut *const c_void,
        ) -> i32 = unsafe { std::mem::transmute(slots[4]) };
        let mut reading = object;
        let result = unsafe { current(object, 0x4_0000, std::ptr::null(), &raw mut reading) };
        assert_eq!(result, READING_NOT_FOUND);
        assert!(reading.is_null());
    }
}
