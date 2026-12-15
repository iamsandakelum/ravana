//! `gameinput.dll`: the console's input API, with one gamepad that is
//! always there: the PC's controllers, the keyboard and the mouse, merged.
//! A reading is made each time the pad changes and the newest are kept for
//! the game to step through. The game finds the pad through device
//! callbacks, which run for it as the game registers them; reading
//! callbacks are refused, as the platform refuses them, so the game polls.
//! A listener hears of the buttons the game sees pressed, as it takes each
//! reading newer than the ones it took before.

use std::collections::VecDeque;
use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Condvar, LazyLock, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread::ThreadId;
use std::time::{Duration, Instant};

use crate::pad::Pad;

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

/// `GAMEINPUT_E_REFERENCE_READING_TOO_OLD`.
const REFERENCE_TOO_OLD: i32 = 0x838A_0004_u32.cast_signed();

/// `GameInputKindGamepad`.
const GAMEPAD: u32 = 0x4_0000;

/// The pad's status: connected, its input enabled.
const CONNECTED: u32 = 0x3;

/// `GameInputBlockingEnumeration`: callbacks for the devices already
/// there run before the registration returns.
const BLOCKING: u32 = 2;

/// Readings kept for the game to step through.
const HISTORY: usize = 64;

/// Methods of `IGameInput`, `IUnknown`'s three included.
const INPUT_SLOTS: usize = 22;

/// Methods of `IGameInputDevice`.
const DEVICE_SLOTS: usize = 22;

/// Methods of `IGameInputReading`.
const READING_SLOTS: usize = 25;

/// Entries after a table's methods that log a call a newer game might
/// make instead of jumping past the table.
const GUARDS: usize = 8;

/// A COM method table and its guards.
#[repr(transparent)]
struct Table<const N: usize>([*const (); N]);

unsafe impl<const N: usize> Sync for Table<N> {}

/// The input system's one object.
#[repr(C)]
struct Input {
    /// Its method table.
    table: &'static Table<{ INPUT_SLOTS + GUARDS }>,
}

/// The pad, as a device.
#[repr(C)]
struct Device {
    /// Its method table.
    table: &'static Table<{ DEVICE_SLOTS + GUARDS }>,
    /// What it says about itself.
    info: DeviceInfo,
}

/// `GameInputDeviceInfo`: what a device says about itself, laid out as the
/// public header lays it out; detail the pad has none of stays zero.
#[repr(C)]
struct DeviceInfo {
    /// The structure's size.
    size: u32,
    /// The USB vendor id: Microsoft's.
    vendor: u16,
    /// The product id: an Xbox Series controller's.
    product: u16,
    /// The revision.
    revision: u16,
    /// The USB interface.
    interface: u8,
    /// The HID collection.
    collection: u8,
    /// The HID usage page and usage: a game pad.
    usage: [u16; 2],
    /// The hardware and firmware versions.
    versions: [u16; 8],
    /// The device's id.
    id: [u8; 32],
    /// The id of the device it is part of: itself.
    root_id: [u8; 32],
    /// `GameInputFamilyXboxOne`.
    family: i32,
    /// Its capabilities: none listed.
    capabilities: u32,
    /// The kinds of input it gives.
    supported_input: u32,
    /// Its rumble motors: low and high frequency.
    rumble_motors: u32,
    /// Counts and detail pointers.
    rest: [u64; 26],
}

/// The pad's id.
const DEVICE_ID: [u8; 32] = *b"ravana pad\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\x01";

/// The size of [`DeviceInfo`], as it reports it.
#[expect(
    clippy::cast_possible_truncation,
    reason = "a structure of a few hundred bytes"
)]
const INFO_SIZE: u32 = size_of::<DeviceInfo>() as u32;

/// The pad.
static DEVICE: Device = Device {
    table: &DEVICE_TABLE,
    info: DeviceInfo {
        size: INFO_SIZE,
        vendor: 0x045E,
        product: 0x0B12,
        revision: 0,
        interface: 0,
        collection: 0,
        usage: [1, 5],
        versions: [0; 8],
        id: DEVICE_ID,
        root_id: DEVICE_ID,
        family: 1,
        capabilities: 0,
        supported_input: GAMEPAD,
        rumble_motors: 0x3,
        rest: [0; 26],
    },
};

/// A reading of the pad, counted: the history holds one reference, the
/// game the others it takes.
#[repr(C)]
struct Reading {
    /// Its method table.
    table: &'static Table<{ READING_SLOTS + GUARDS }>,
    /// References held.
    references: AtomicU32,
    /// Its place among the pad's readings, from 1.
    sequence: u64,
    /// When it was taken, in microseconds.
    timestamp: u64,
    /// The pad.
    pad: Pad,
}

/// The history's reference to a reading.
struct Held(NonNull<Reading>);

unsafe impl Send for Held {}

impl Held {
    /// The reading.
    fn reading(&self) -> &Reading {
        unsafe { self.0.as_ref() }
    }
}

impl Drop for Held {
    /// Gives the history's reference back.
    fn drop(&mut self) {
        unsafe { reading_release(self.0.as_ptr()) };
    }
}

/// `GameInputDeviceCallback`.
type DeviceCallback = unsafe extern "system" fn(u64, *mut c_void, *const Device, u64, u32, u32);

/// A device callback the game registered.
#[derive(Debug, Clone, Copy)]
struct Registration {
    /// Its token.
    token: u64,
    /// What the game passes it.
    context: usize,
    /// The function.
    callback: DeviceCallback,
    /// Whether it hears of the pad coming and going: it listens for
    /// gamepads, any device or the pad, and for connections.
    hears: bool,
}

/// The pad's readings and the game's device callbacks.
struct Hub {
    /// The newest readings, oldest first.
    readings: VecDeque<Held>,
    /// The last reading's sequence number.
    sequence: u64,
    /// The device callbacks registered.
    callbacks: Vec<Registration>,
    /// Callbacks that report the pad on the input thread's next read.
    pending: Vec<Registration>,
    /// Callbacks running: their tokens and threads.
    running: Vec<(u64, ThreadId)>,
    /// The sequence number and buttons of the newest reading the game took.
    taken: Option<(u64, u32)>,
}

/// The hub.
static HUB: Mutex<Hub> = Mutex::new(Hub {
    readings: VecDeque::new(),
    sequence: 0,
    callbacks: Vec::new(),
    pending: Vec::new(),
    running: Vec::new(),
    taken: None,
});

/// Signalled when a device callback returns.
static RETURNED: Condvar = Condvar::new();

/// Whether the pad shows as gone, as when the controller in use dropped
/// out: the game then has no gamepad.
static ABSENT: AtomicBool = AtomicBool::new(false);

/// The input system's object, shared by every caller and never freed.
static INPUT: Input = Input {
    table: &INPUT_TABLE,
};

/// The next callback token.
static NEXT_TOKEN: AtomicU64 = AtomicU64::new(1);

/// When the input system started; timestamps count microseconds from it.
static START: LazyLock<Instant> = LazyLock::new(Instant::now);

/// Whether the game's first reading has been logged.
static READ: AtomicBool = AtomicBool::new(false);

/// Who hears of the buttons the game sees pressed.
static PRESSED: OnceLock<fn(u32)> = OnceLock::new();

/// What runs just before the game takes a reading.
static BEFORE_READING: OnceLock<fn()> = OnceLock::new();

/// The newest reading the game has read.
static DELIVERED: AtomicU64 = AtomicU64::new(0);

/// When the game last read a reading, in microseconds.
static DELIVERED_AT: AtomicU64 = AtomicU64::new(0);

/// The game's pointer to one of the input system's objects.
type This = *const c_void;

/// Where the game wants an interface pointer.
type Out = *mut *const c_void;

/// The hub, locked.
fn hub() -> MutexGuard<'static, Hub> {
    HUB.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Microseconds since the input system started.
pub(crate) fn now() -> u64 {
    u64::try_from(START.elapsed().as_micros()).unwrap_or(u64::MAX)
}

/// A reading of `pad` taken at `timestamp`, numbered when kept.
const fn fresh(pad: Pad, timestamp: u64) -> Reading {
    Reading {
        table: &READING_TABLE,
        references: AtomicU32::new(1),
        sequence: 0,
        timestamp,
        pad,
    }
}

impl Hub {
    /// Keeps `fresh` as a new reading unless its pad is the last one's, or
    /// it changes only sticks and triggers while the last reading's change
    /// of buttons is still unread: a game comparing a reading's buttons
    /// with the one before must see every change of them. The reading
    /// that holds the pad, or `None` while it waits; and `fresh` back when
    /// it was not kept, to be freed outside the lock.
    fn record(&mut self, mut fresh: Box<Reading>) -> (Option<u64>, Option<Box<Reading>>) {
        let pad = fresh.pad;
        if let Some(last) = self.readings.back().map(Held::reading) {
            if last.pad == pad {
                return (Some(last.sequence), Some(fresh));
            }
            let before = self
                .readings
                .len()
                .checked_sub(2)
                .and_then(|index| self.readings.get(index))
                .map(|held| held.reading().pad.buttons);
            let unread_edge = before.is_some_and(|buttons| buttons != last.pad.buttons)
                && DELIVERED.load(Ordering::Acquire) < last.sequence;
            if unread_edge && last.pad.buttons == pad.buttons {
                return (None, Some(fresh));
            }
        }
        self.sequence += 1;
        fresh.sequence = self.sequence;
        self.readings
            .push_back(Held(NonNull::from(Box::leak(fresh))));
        if self.readings.len() > HISTORY {
            self.readings.pop_front();
        }
        (Some(self.sequence), None)
    }

    /// The game took the reading of `sequence`, which holds `buttons`: the
    /// buttons it holds that the newest reading the game took before it did
    /// not. None for the first reading the game takes, or one no newer than
    /// a reading it took, so each press is told of once.
    fn take(&mut self, sequence: u64, buttons: u32) -> u32 {
        match self.taken {
            Some((newest, _)) if sequence <= newest => 0,
            before => {
                self.taken = Some((sequence, buttons));
                before.map_or(0, |(_, held)| buttons & !held)
            }
        }
    }
}

/// Has `listener` told of the buttons the game sees pressed, each time it
/// takes a reading newer than those it took before that holds buttons the
/// one before did not. Only the first listener counts.
pub(crate) fn on_press(listener: fn(u32)) {
    let _ = PRESSED.set(listener);
}

/// Has `hook` run on the game's thread just before it takes each reading.
/// Only the first hook counts.
pub(crate) fn before_reading(hook: fn()) {
    let _ = BEFORE_READING.set(hook);
}

/// Runs the hook set to run before the game takes a reading, if any.
fn reading_now() {
    if let Some(hook) = BEFORE_READING.get() {
        hook();
    }
}

/// Keeps the merged pad the input thread read, and runs the device
/// callbacks waiting for it; the reading that holds the pad, or `None`
/// while it waits for the game to read a change of buttons.
pub(crate) fn publish(pad: Pad) -> Option<u64> {
    let reading = Box::new(fresh(pad, now()));
    let (sequence, unused, pending) = {
        let mut hub = hub();
        let (sequence, unused) = hub.record(reading);
        let pending = if ABSENT.load(Ordering::Acquire) {
            Vec::new()
        } else {
            std::mem::take(&mut hub.pending)
        };
        (sequence, unused, pending)
    };
    drop(unused);
    deliver(&pending, (CONNECTED, 0));
    sequence
}

/// Shows the pad as gone, `absent`, or back: when that changes, every
/// device callback that hears of the pad is run with its new status and
/// the one before, so the game shows or leaves its screen for a controller
/// that dropped out.
pub(crate) fn set_absent(absent: bool) {
    if ABSENT.swap(absent, Ordering::AcqRel) == absent {
        return;
    }
    let hearing: Vec<Registration> = hub()
        .callbacks
        .iter()
        .copied()
        .filter(|registration| registration.hears)
        .collect();
    let status = if absent {
        (0, CONNECTED)
    } else {
        (CONNECTED, 0)
    };
    deliver(&hearing, status);
}

/// Whether the pad shows as gone.
fn absent() -> bool {
    ABSENT.load(Ordering::Acquire)
}

/// What the game has read of the pad: its newest reading read, and when
/// it last read one.
pub(crate) fn delivery() -> crate::mapper::Delivery {
    crate::mapper::Delivery {
        sequence: DELIVERED.load(Ordering::Acquire),
        at: DELIVERED_AT.load(Ordering::Acquire),
    }
}

/// Runs each of `registrations` still registered for the pad with its
/// status now and before, `status`, never under the hub's lock: callbacks
/// call back into the input system.
fn deliver(registrations: &[Registration], status: (u32, u32)) {
    let thread = std::thread::current().id();
    for registration in registrations {
        {
            let mut hub = hub();
            if !hub
                .callbacks
                .iter()
                .any(|known| known.token == registration.token)
            {
                continue;
            }
            hub.running.push((registration.token, thread));
        }
        unsafe {
            (registration.callback)(
                registration.token,
                std::ptr::with_exposed_provenance_mut(registration.context),
                &raw const DEVICE,
                now(),
                status.0,
                status.1,
            );
        };
        let mut hub = hub();
        if let Some(at) = hub
            .running
            .iter()
            .position(|&running| running == (registration.token, thread))
        {
            hub.running.swap_remove(at);
        }
        RETURNED.notify_all();
    }
}

/// Ravana's implementation of the `gameinput.dll` export with `ordinal`.
pub(crate) fn find_ordinal(ordinal: u16) -> Option<*const ()> {
    (ordinal == 1).then_some(create as *const ())
}

/// Starts reading the PC's devices, once.
#[cfg(not(test))]
fn listen() {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| crate::host::start(publish));
}

/// Tests hand the pad its state themselves.
#[cfg(test)]
const fn listen() {}

/// `GameInputCreate`, the library's only export: the shared input object,
/// its pad connected and still.
///
/// # Safety
///
/// `out` is null or points to room for an interface pointer.
unsafe extern "system" fn create(out: Out) -> i32 {
    if out.is_null() {
        return E_INVALIDARG;
    }
    LazyLock::force(&START);
    let first = Box::new(fresh(Pad::default(), now()));
    let unused = {
        let mut hub = hub();
        if hub.readings.is_empty() {
            hub.record(first).1
        } else {
            Some(first)
        }
    };
    drop(unused);
    listen();
    tracing::info!(target: "input", "the game opened the input system: one pad, from the PC's controllers, keyboard and mouse");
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

/// Hands the game a reference to the reading at `index` of `hub`'s
/// history, or fails as having none; once the hub is unlocked, the
/// listener hears of the buttons the game sees pressed in it.
///
/// # Safety
///
/// `out` is null or points to room for an interface pointer.
unsafe fn hand(out: Out, mut hub: MutexGuard<'static, Hub>, index: Option<usize>) -> i32 {
    if out.is_null() {
        return E_INVALIDARG;
    }
    let Some(held) = index.and_then(|index| hub.readings.get(index)) else {
        return unsafe { fail(out, READING_NOT_FOUND) };
    };
    let reading = held.reading();
    reading.references.fetch_add(1, Ordering::Relaxed);
    unsafe { out.write(held.0.as_ptr().cast_const().cast()) };
    let (sequence, buttons) = (reading.sequence, reading.pad.buttons);
    let pressed = hub.take(sequence, buttons);
    drop(hub);
    if !READ.swap(true, Ordering::Relaxed) {
        tracing::info!(target: "input", "the game reads the pad");
    }
    if pressed != 0
        && let Some(listener) = PRESSED.get()
    {
        listener(pressed);
    }
    S_OK
}

/// Whether `device` is the pad or no device at all.
fn the_pad(device: This) -> bool {
    device.is_null() || std::ptr::eq(device, (&raw const DEVICE).cast())
}

/// Writes a fresh callback token to `out`, and returns it.
///
/// # Safety
///
/// `out` is null or points to room for a token.
unsafe fn token(out: *mut u64) -> u64 {
    let token = NEXT_TOKEN.fetch_add(1, Ordering::Relaxed);
    if !out.is_null() {
        unsafe { out.write(token) };
    }
    token
}

/// `QueryInterface`: the objects answer to no other interface.
unsafe extern "system" fn query_interface(_this: This, _iid: *const c_void, out: Out) -> i32 {
    unsafe { fail(out, E_NOINTERFACE) }
}

/// `AddRef` of objects that live as long as the process.
extern "system" fn add_ref(_this: This) -> u32 {
    1
}

/// `Release` of objects that live as long as the process.
extern "system" fn release(_this: This) -> u32 {
    1
}

/// `GetCurrentTimestamp`: microseconds since the input system started.
extern "system" fn timestamp(_this: This) -> u64 {
    now()
}

/// `GetCurrentReading`: the pad's newest reading; none while the pad shows
/// as gone.
unsafe extern "system" fn current_reading(_this: This, kind: u32, device: This, out: Out) -> i32 {
    reading_now();
    if !the_pad(device) {
        return unsafe { fail(out, DEVICE_NOT_FOUND) };
    }
    if absent() {
        return unsafe { fail(out, READING_NOT_FOUND) };
    }
    if kind & GAMEPAD == 0 {
        return unsafe { fail(out, READING_NOT_FOUND) };
    }
    let hub = hub();
    let newest = hub.readings.len().checked_sub(1);
    unsafe { hand(out, hub, newest) }
}

/// The reading after, or with `later` unset before, `reference` that
/// `kind` asks for.
///
/// # Safety
///
/// `reference` is null or a reading the game holds; `out` as for
/// [`hand`].
unsafe fn beside(reference: *const Reading, kind: u32, device: This, out: Out, later: bool) -> i32 {
    reading_now();
    if reference.is_null() || !the_pad(device) {
        return unsafe { fail(out, E_INVALIDARG) };
    }
    if kind & GAMEPAD == 0 {
        return unsafe { fail(out, READING_NOT_FOUND) };
    }
    let sequence = unsafe { (*reference).sequence };
    let hub = hub();
    if hub
        .readings
        .front()
        .is_none_or(|oldest| sequence < oldest.reading().sequence)
    {
        return unsafe { fail(out, REFERENCE_TOO_OLD) };
    }
    let found = if later {
        hub.readings
            .iter()
            .position(|held| held.reading().sequence > sequence)
    } else {
        hub.readings
            .iter()
            .rposition(|held| held.reading().sequence < sequence)
    };
    unsafe { hand(out, hub, found) }
}

/// `GetNextReading`: the pad's reading after `reference`.
unsafe extern "system" fn next_reading(
    _this: This,
    reference: *const Reading,
    kind: u32,
    device: This,
    out: Out,
) -> i32 {
    unsafe { beside(reference, kind, device, out, true) }
}

/// `GetPreviousReading`: the pad's reading before `reference`.
unsafe extern "system" fn previous_reading(
    _this: This,
    reference: *const Reading,
    kind: u32,
    device: This,
    out: Out,
) -> i32 {
    unsafe { beside(reference, kind, device, out, false) }
}

/// `GetTemporalReading`: the pad's reading at `timestamp`, among those
/// kept.
unsafe extern "system" fn temporal_reading(
    _this: This,
    timestamp: u64,
    device: This,
    out: Out,
) -> i32 {
    if !the_pad(device) {
        return unsafe { fail(out, DEVICE_NOT_FOUND) };
    }
    let hub = hub();
    let found = hub
        .readings
        .iter()
        .rposition(|held| held.reading().timestamp <= timestamp);
    unsafe { hand(out, hub, found) }
}

/// `RegisterReadingCallback`: refused, as the platform refuses it, with the
/// token cleared, so the game polls.
unsafe extern "system" fn register_reading(
    _this: This,
    _device: This,
    _kind: u32,
    _threshold: f32,
    _context: *mut c_void,
    _callback: *const c_void,
    out: *mut u64,
) -> i32 {
    if !out.is_null() {
        unsafe { out.write(0) };
    }
    E_NOTIMPL
}

/// `RegisterDeviceCallback`: kept, and when it asks for the devices
/// already there, run for the pad: before returning for a blocking
/// enumeration, on the input thread's next read otherwise.
unsafe extern "system" fn register_device(
    _this: This,
    device: This,
    kind: u32,
    status: u32,
    enumeration: u32,
    context: *mut c_void,
    callback: Option<DeviceCallback>,
    out: *mut u64,
) -> i32 {
    let Some(callback) = callback else {
        return E_INVALIDARG;
    };
    let hears = kind & GAMEPAD != 0 && status & 1 != 0 && the_pad(device);
    let registration = Registration {
        token: unsafe { token(out) },
        context: context.expose_provenance(),
        callback,
        hears,
    };
    let reports = enumeration != 0 && hears && !absent();
    {
        let mut hub = hub();
        hub.callbacks.push(registration);
        if reports && enumeration != BLOCKING {
            hub.pending.push(registration);
        }
    }
    tracing::debug!(
        target: "input",
        kind = format_args!("{kind:#x}"),
        status = format_args!("{status:#x}"),
        enumeration,
        reports,
        "the game listens for input devices"
    );
    if reports && enumeration == BLOCKING {
        deliver(&[registration], (CONNECTED, 0));
    }
    S_OK
}

/// `RegisterSystemButtonCallback`: kept; the guide button never comes.
unsafe extern "system" fn register_system_button(
    _this: This,
    _device: This,
    _buttons: u32,
    _context: *mut c_void,
    _callback: *const c_void,
    out: *mut u64,
) -> i32 {
    let _ = unsafe { token(out) };
    S_OK
}

/// `RegisterKeyboardLayoutCallback`: kept; the pad has no keyboard.
unsafe extern "system" fn register_keyboard_layout(
    _this: This,
    _device: This,
    _context: *mut c_void,
    _callback: *const c_void,
    out: *mut u64,
) -> i32 {
    let _ = unsafe { token(out) };
    S_OK
}

/// Forgets the callback of `token`.
fn forget(token: u64) {
    let mut hub = hub();
    hub.callbacks.retain(|known| known.token != token);
    hub.pending.retain(|known| known.token != token);
}

/// `StopCallback`: the callback is not run again.
extern "system" fn stop_callback(_this: This, token: u64) {
    forget(token);
}

/// `UnregisterCallback`: the callback is not run again, and a call of it
/// running on another thread is waited for, up to `timeout` microseconds;
/// false when it is still running then, or when this is that call.
extern "system" fn unregister_callback(_this: This, token: u64, timeout: u64) -> bool {
    forget(token);
    let thread = std::thread::current().id();
    let deadline = Instant::now().checked_add(Duration::from_micros(timeout));
    let mut hub = hub();
    loop {
        let mut running = hub.running.iter().filter(|running| running.0 == token);
        if running.clone().any(|running| running.1 == thread) {
            return false;
        }
        if running.next().is_none() {
            return true;
        }
        hub = match deadline {
            None => RETURNED.wait(hub).unwrap_or_else(PoisonError::into_inner),
            Some(deadline) => {
                let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                    return false;
                };
                RETURNED
                    .wait_timeout(hub, left)
                    .unwrap_or_else(PoisonError::into_inner)
                    .0
            }
        };
    }
}

/// `CreateDispatcher` and `CreateAggregateDevice`: not offered.
unsafe extern "system" fn not_offered(_this: This, out: Out) -> i32 {
    unsafe { fail(out, E_NOTIMPL) }
}

/// `CreateAggregateDevice`: not offered.
unsafe extern "system" fn create_aggregate(_this: This, _kind: u32, out: Out) -> i32 {
    unsafe { fail(out, E_NOTIMPL) }
}

/// `FindDeviceFromId`: the pad, by its id.
unsafe extern "system" fn find_from_id(_this: This, id: *const [u8; 32], out: Out) -> i32 {
    if id.is_null() || out.is_null() {
        return unsafe { fail(out, E_INVALIDARG) };
    }
    if unsafe { id.read_unaligned() } != DEVICE_ID {
        return unsafe { fail(out, DEVICE_NOT_FOUND) };
    }
    unsafe { out.write((&raw const DEVICE).cast()) };
    S_OK
}

/// `FindDeviceFromObject`, `FindDeviceFromPlatformHandle` and
/// `FindDeviceFromPlatformString`: the pad has none of these.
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

/// `SetFocusPolicy`: the input thread reads the keyboard and mouse only
/// while one of the game's windows has the focus, whatever the policy.
extern "system" fn set_focus_policy(_this: This, _policy: u32) {}

/// A method past those known, of the object `KIND` names, method `SLOT`:
/// logged once, answered with 0.
extern "system" fn beyond<const KIND: u8, const SLOT: usize>(_this: This) -> usize {
    static LOGGED: AtomicBool = AtomicBool::new(false);
    if !LOGGED.swap(true, Ordering::Relaxed) {
        tracing::warn!(target: "input", object = KIND, slot = SLOT, "the game called an input method Ravana does not know");
    }
    0
}

/// The input object's method table.
static INPUT_TABLE: Table<{ INPUT_SLOTS + GUARDS }> = Table([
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
    not_offered as *const (),
    create_aggregate as *const (),
    find_from_id as *const (),
    find_from_other as *const (),
    find_from_other as *const (),
    find_from_other as *const (),
    enable_oem_device as *const (),
    set_focus_policy as *const (),
    beyond::<0, 22> as *const (),
    beyond::<0, 23> as *const (),
    beyond::<0, 24> as *const (),
    beyond::<0, 25> as *const (),
    beyond::<0, 26> as *const (),
    beyond::<0, 27> as *const (),
    beyond::<0, 28> as *const (),
    beyond::<0, 29> as *const (),
]);

/// `GetDeviceInfo`: what the pad says about itself.
extern "system" fn device_info(_this: This) -> *const DeviceInfo {
    &raw const DEVICE.info
}

/// `GetDeviceStatus`: connected, its input enabled; none while the pad
/// shows as gone.
extern "system" fn device_status(_this: This) -> u32 {
    if absent() { 0 } else { CONNECTED }
}

/// `GameInputBatteryState`.
#[repr(C)]
struct BatteryState {
    /// The charge rate.
    charge_rate: f32,
    /// The highest charge rate.
    max_charge_rate: f32,
    /// The capacity left.
    remaining_capacity: f32,
    /// The capacity when charged.
    full_charge_capacity: f32,
    /// `GameInputBatteryUnknown`.
    status: i32,
}

/// `GetBatteryState`: unknown.
unsafe extern "system" fn battery_state(_this: This, out: *mut BatteryState) {
    if !out.is_null() {
        unsafe {
            out.write(BatteryState {
                charge_rate: 0.0,
                max_charge_rate: 0.0,
                remaining_capacity: 0.0,
                full_charge_capacity: 0.0,
                status: -1,
            });
        };
    }
}

/// `SetRumbleState`: the low and high frequency motors of the PC's
/// controllers follow the game's levels; the triggers have none.
unsafe extern "system" fn set_rumble(_this: This, levels: *const [f32; 4]) {
    let [low, high, ..] = if levels.is_null() {
        [0.0; 4]
    } else {
        unsafe { levels.read_unaligned() }
    };
    rumble(low, high);
}

/// Runs the PC's controllers' motors.
#[cfg(not(test))]
fn rumble(low: f32, high: f32) {
    crate::host::rumble(low, high);
}

/// Tests have no controllers to run.
#[cfg(test)]
const fn rumble(_low: f32, _high: f32) {}

/// A device method answering a result: not offered.
extern "system" fn device_unsupported(_this: This) -> i32 {
    E_NOTIMPL
}

/// A device method answering nothing, or no: nothing done.
extern "system" fn device_nothing(_this: This) -> usize {
    0
}

/// The pad's method table.
static DEVICE_TABLE: Table<{ DEVICE_SLOTS + GUARDS }> = Table([
    query_interface as *const (),
    add_ref as *const (),
    release as *const (),
    device_info as *const (),
    device_status as *const (),
    battery_state as *const (),
    device_unsupported as *const (),
    device_nothing as *const (),
    device_nothing as *const (),
    device_unsupported as *const (),
    set_rumble as *const (),
    device_nothing as *const (),
    device_nothing as *const (),
    device_nothing as *const (),
    device_unsupported as *const (),
    device_unsupported as *const (),
    device_unsupported as *const (),
    device_unsupported as *const (),
    device_unsupported as *const (),
    device_unsupported as *const (),
    device_nothing as *const (),
    device_nothing as *const (),
    beyond::<1, 22> as *const (),
    beyond::<1, 23> as *const (),
    beyond::<1, 24> as *const (),
    beyond::<1, 25> as *const (),
    beyond::<1, 26> as *const (),
    beyond::<1, 27> as *const (),
    beyond::<1, 28> as *const (),
    beyond::<1, 29> as *const (),
]);

/// `AddRef` of a reading.
///
/// # Safety
///
/// `this` is a reading the game holds.
unsafe extern "system" fn reading_add_ref(this: *const Reading) -> u32 {
    unsafe { &*this }.references.fetch_add(1, Ordering::Relaxed) + 1
}

/// `Release` of a reading, which goes with its last reference.
///
/// # Safety
///
/// `this` is a reading whose reference the caller gives back.
unsafe extern "system" fn reading_release(this: *const Reading) -> u32 {
    let left = unsafe { &*this }
        .references
        .fetch_sub(1, Ordering::AcqRel)
        .saturating_sub(1);
    if left == 0 {
        drop(unsafe { Box::from_raw(this.cast_mut()) });
    }
    left
}

/// `GetInputKind`: a gamepad's.
extern "system" fn input_kind(_this: *const Reading) -> u32 {
    GAMEPAD
}

/// `GetSequenceNumber`: the reading's place among the pad's, for the
/// gamepad kind.
///
/// # Safety
///
/// `this` is a reading the game holds.
unsafe extern "system" fn sequence_number(this: *const Reading, kind: u32) -> u64 {
    if kind & GAMEPAD == 0 {
        return 0;
    }
    unsafe { &*this }.sequence
}

/// `GetTimestamp`: when the reading was taken.
///
/// # Safety
///
/// `this` is a reading the game holds.
unsafe extern "system" fn reading_timestamp(this: *const Reading) -> u64 {
    unsafe { &*this }.timestamp
}

/// `GetDevice`: the pad, which needs no reference.
///
/// # Safety
///
/// `out` is null or points to room for an interface pointer.
unsafe extern "system" fn reading_device(_this: *const Reading, out: Out) {
    if !out.is_null() {
        unsafe { out.write((&raw const DEVICE).cast()) };
    }
}

/// `GetRawReport`: none, the pointer cleared.
///
/// # Safety
///
/// `out` is null or points to room for an interface pointer.
unsafe extern "system" fn raw_report(_this: *const Reading, out: Out) -> bool {
    if !out.is_null() {
        unsafe { out.write(std::ptr::null()) };
    }
    false
}

/// `GetGamepadState`: the pad. The reading counts as read.
///
/// # Safety
///
/// `this` is a reading the game holds; `out` is null or room for a pad.
unsafe extern "system" fn gamepad_state(this: *const Reading, out: *mut Pad) -> bool {
    if out.is_null() {
        return false;
    }
    let reading = unsafe { &*this };
    unsafe { out.write_unaligned(reading.pad) };
    DELIVERED.fetch_max(reading.sequence, Ordering::AcqRel);
    DELIVERED_AT.store(now(), Ordering::Release);
    true
}

/// A reading method of a kind the pad does not give: no count, no state.
extern "system" fn reading_nothing(_this: *const Reading) -> usize {
    0
}

/// A reading's method table.
static READING_TABLE: Table<{ READING_SLOTS + GUARDS }> = Table([
    query_interface as *const (),
    reading_add_ref as *const (),
    reading_release as *const (),
    input_kind as *const (),
    sequence_number as *const (),
    reading_timestamp as *const (),
    reading_device as *const (),
    raw_report as *const (),
    reading_nothing as *const (),
    reading_nothing as *const (),
    reading_nothing as *const (),
    reading_nothing as *const (),
    reading_nothing as *const (),
    reading_nothing as *const (),
    reading_nothing as *const (),
    reading_nothing as *const (),
    reading_nothing as *const (),
    reading_nothing as *const (),
    reading_nothing as *const (),
    reading_nothing as *const (),
    reading_nothing as *const (),
    reading_nothing as *const (),
    gamepad_state as *const (),
    reading_nothing as *const (),
    reading_nothing as *const (),
    beyond::<2, 25> as *const (),
    beyond::<2, 26> as *const (),
    beyond::<2, 27> as *const (),
    beyond::<2, 28> as *const (),
    beyond::<2, 29> as *const (),
    beyond::<2, 30> as *const (),
    beyond::<2, 31> as *const (),
    beyond::<2, 32> as *const (),
]);

#[cfg(test)]
mod tests;
