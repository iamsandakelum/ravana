//! Tests of the input system as the game sees it, the pad's state handed in
//! as the input thread hands it.

use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

use super::{
    BLOCKING, CONNECTED, DEVICE, DEVICE_ID, DEVICE_NOT_FOUND, Device, E_NOTIMPL, GAMEPAD, Hub,
    READING_NOT_FOUND, Reading, create, current_reading, delivery, device_info, find_from_id,
    gamepad_state, next_reading, on_press, previous_reading, publish, reading_release,
    register_device, register_reading, sequence_number, temporal_reading, unregister_callback,
};
use crate::pad::{self, Pad};

/// Keeps the tests, which share the input system, one at a time.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

/// Calls of [`counted`] so far.
static CALLS: AtomicU32 = AtomicU32::new(0);

/// The status the last call of [`counted`] was given.
static STATUS: AtomicU64 = AtomicU64::new(0);

/// The buttons [`noted`] heard of.
static NOTED: Mutex<Vec<u32>> = Mutex::new(Vec::new());

/// A press listener keeping what it hears.
fn noted(buttons: u32) {
    NOTED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(buttons);
}

/// A device callback that counts its calls and keeps the status given.
extern "system" fn counted(
    _token: u64,
    _context: *mut c_void,
    device: *const Device,
    _timestamp: u64,
    current: u32,
    previous: u32,
) {
    assert!(std::ptr::eq(device, &raw const DEVICE));
    CALLS.fetch_add(1, Ordering::SeqCst);
    STATUS.store(
        u64::from(current) << 32 | u64::from(previous),
        Ordering::SeqCst,
    );
}

/// The input object, made as the game makes it.
fn input() -> *const c_void {
    let mut object: *const c_void = std::ptr::null();
    assert_eq!(unsafe { create((&raw mut object).cast()) }, 0);
    object
}

/// The pad's newest reading.
fn newest() -> *const Reading {
    let mut reading: *const c_void = std::ptr::null();
    let result = unsafe { current_reading(input(), GAMEPAD, std::ptr::null(), &raw mut reading) };
    assert_eq!(result, 0);
    reading.cast()
}

/// The pad a reading holds.
fn state(reading: *const Reading) -> Pad {
    let mut pad = Pad::default();
    assert!(unsafe { gamepad_state(reading, &raw mut pad) });
    pad
}

/// The pad is read as the input thread last handed it, each change a new
/// reading the game can step back and forth through; other kinds of
/// readings are not found.
#[test]
fn reads_the_pad() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
    let pressed = Pad {
        buttons: pad::A,
        left_y: 1.0,
        ..Pad::default()
    };
    publish(Pad::default());
    let before = newest();
    publish(pressed);
    publish(pressed);
    let after = newest();
    assert_eq!(state(after), pressed);
    assert_eq!(state(before), Pad::default());
    let first = unsafe { sequence_number(before, GAMEPAD) };
    let second = unsafe { sequence_number(after, GAMEPAD) };
    assert_eq!(second, first + 1);
    assert_eq!(unsafe { sequence_number(after, 0x10) }, 0);
    let mut stepped: *const c_void = std::ptr::null();
    let later =
        unsafe { next_reading(input(), before, GAMEPAD, std::ptr::null(), &raw mut stepped) };
    assert_eq!((later, stepped.cast()), (0, after));
    let earlier =
        unsafe { previous_reading(input(), after, GAMEPAD, std::ptr::null(), &raw mut stepped) };
    assert_eq!((earlier, stepped.cast()), (0, before));
    let none = unsafe { next_reading(input(), after, GAMEPAD, std::ptr::null(), &raw mut stepped) };
    assert_eq!((none, stepped), (READING_NOT_FOUND, std::ptr::null()));
    let timestamp = unsafe { (*after).timestamp };
    let found = unsafe { temporal_reading(input(), timestamp, std::ptr::null(), &raw mut stepped) };
    assert_eq!((found, stepped.cast()), (0, after));
    let keyboard = unsafe { current_reading(input(), 0x10, std::ptr::null(), &raw mut stepped) };
    assert_eq!((keyboard, stepped), (READING_NOT_FOUND, std::ptr::null()));
    let other = unsafe { current_reading(input(), GAMEPAD, 8 as *const c_void, &raw mut stepped) };
    assert_eq!(other, DEVICE_NOT_FOUND);
    for reading in [before, after, after, before] {
        unsafe { reading_release(reading) };
    }
}

/// A reading the game reads counts as delivered; while a change of
/// buttons is unread, a change of sticks alone waits, so a game comparing
/// a reading with the one before never misses the edge.
#[test]
fn holds_sticks_behind_unread_buttons() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
    let first = newest();
    state(first);
    publish(Pad::default());
    let rest = newest();
    state(rest);
    let pressed = Pad {
        buttons: pad::A,
        ..Pad::default()
    };
    let edge = publish(pressed).unwrap();
    let moved = Pad {
        left_y: 0.5,
        ..pressed
    };
    assert_eq!(publish(moved), None);
    assert!(delivery().sequence < edge);
    let read = newest();
    assert_eq!(state(read), pressed);
    assert!(delivery().sequence >= edge);
    assert_eq!(publish(moved), Some(edge + 1));
    for reading in [first, rest, read] {
        unsafe { reading_release(reading) };
    }
}

/// Device callbacks report the pad, connected: during a blocking
/// enumeration before the registration returns, during an asynchronous one
/// on the input thread's next read, and never for kinds the pad does not
/// give; reading callbacks are refused.
#[test]
fn reports_the_pad() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
    let register = |kind: u32, enumeration: u32| {
        let mut token = 0;
        let result = unsafe {
            register_device(
                input(),
                std::ptr::null(),
                kind,
                0xFF_FFFF,
                enumeration,
                std::ptr::null_mut(),
                Some(counted),
                &raw mut token,
            )
        };
        assert_eq!(result, 0);
        token
    };
    let start = CALLS.load(Ordering::SeqCst);
    let blocking = register(GAMEPAD, BLOCKING);
    assert_eq!(CALLS.load(Ordering::SeqCst), start + 1);
    assert_eq!(STATUS.load(Ordering::SeqCst), u64::from(CONNECTED) << 32);
    let later = register(GAMEPAD | 0x10, 1);
    let keyboard = register(0x10, BLOCKING);
    assert_eq!(CALLS.load(Ordering::SeqCst), start + 1);
    publish(Pad::default());
    assert_eq!(CALLS.load(Ordering::SeqCst), start + 2);
    publish(Pad::default());
    assert_eq!(CALLS.load(Ordering::SeqCst), start + 2);
    for token in [blocking, later, keyboard] {
        assert!(unregister_callback(input(), token, 0));
    }
    let mut token = 7;
    let refused = unsafe {
        register_reading(
            input(),
            std::ptr::null(),
            GAMEPAD,
            0.0,
            std::ptr::null_mut(),
            std::ptr::null(),
            &raw mut token,
        )
    };
    assert_eq!((refused, token), (E_NOTIMPL, 0));
}

/// The pad shown gone runs the callbacks that hear of it with no status
/// and connected before, says it has no status and gives no reading; shown
/// back, they run connected with none before, and readings come again; a
/// callback for another kind hears nothing.
#[test]
fn the_pad_shown_gone_and_back() {
    use super::{device_status, set_absent};
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
    let register = |kind: u32| {
        let mut token = 0;
        let result = unsafe {
            register_device(
                input(),
                std::ptr::null(),
                kind,
                0xFF_FFFF,
                0,
                std::ptr::null_mut(),
                Some(counted),
                &raw mut token,
            )
        };
        assert_eq!(result, 0);
        token
    };
    let pad = register(GAMEPAD);
    let keyboard = register(0x10);
    publish(Pad::default());
    let start = CALLS.load(Ordering::SeqCst);
    set_absent(true);
    assert_eq!(CALLS.load(Ordering::SeqCst), start + 1);
    assert_eq!(STATUS.load(Ordering::SeqCst), u64::from(CONNECTED));
    assert_eq!(device_status(std::ptr::null()), 0);
    let mut reading: *const c_void = std::ptr::null();
    let found = unsafe { current_reading(input(), GAMEPAD, std::ptr::null(), &raw mut reading) };
    assert_eq!(found, READING_NOT_FOUND);
    set_absent(true);
    assert_eq!(CALLS.load(Ordering::SeqCst), start + 1, "told once");
    set_absent(false);
    assert_eq!(CALLS.load(Ordering::SeqCst), start + 2);
    assert_eq!(STATUS.load(Ordering::SeqCst), u64::from(CONNECTED) << 32);
    assert_eq!(device_status(std::ptr::null()), CONNECTED);
    assert!(!newest().is_null());
    for token in [pad, keyboard] {
        assert!(unregister_callback(input(), token, 0));
    }
}

/// The pad says it is a gamepad with its id where the game reads it, and
/// is found by that id.
#[test]
fn finds_the_pad() {
    let info = device_info((&raw const DEVICE).cast());
    let id = unsafe { info.byte_add(0x20) }.cast::<[u8; 32]>();
    let id = unsafe { id.read_unaligned() };
    assert_eq!(id, DEVICE_ID);
    let supported = unsafe { info.byte_add(0x68) }.cast::<u32>();
    let supported = unsafe { supported.read_unaligned() };
    assert_eq!(supported, GAMEPAD);
    let mut found: *const c_void = std::ptr::null();
    let id = DEVICE_ID;
    assert_eq!(
        unsafe { find_from_id(input(), &raw const id, &raw mut found) },
        0
    );
    assert!(std::ptr::eq(found, (&raw const DEVICE).cast()));
    let other = [0_u8; 32];
    assert_eq!(
        unsafe { find_from_id(input(), &raw const other, &raw mut found) },
        DEVICE_NOT_FOUND
    );
}

/// Each reading taken that is newer than those taken before tells of the
/// buttons it holds that the one taken before did not: none for the first
/// taken, nor for a button held on, a reading taken again or an older one.
#[test]
fn tells_of_each_press_once() {
    let mut hub = Hub {
        readings: VecDeque::new(),
        sequence: 0,
        callbacks: Vec::new(),
        pending: Vec::new(),
        running: Vec::new(),
        taken: None,
    };
    assert_eq!(hub.take(1, pad::A), 0);
    assert_eq!(hub.take(2, pad::A), 0);
    assert_eq!(hub.take(3, 0), 0);
    assert_eq!(hub.take(5, pad::A | pad::Y), pad::A | pad::Y);
    assert_eq!(hub.take(5, pad::A | pad::Y), 0);
    assert_eq!(hub.take(4, pad::A), 0);
    assert_eq!(hub.take(6, pad::A | pad::Y | pad::B), pad::B);
}

/// The listener hears once of a press the game takes, though the reading
/// where the button went down was passed over for one with another button
/// down too (a change of sticks alone would be held back until the press
/// was read), and not again as the game takes the reading again or walks
/// back.
#[test]
fn tells_the_listener_of_presses() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
    on_press(noted);
    publish(Pad {
        left_y: -0.25,
        ..Pad::default()
    });
    let calm = newest();
    NOTED.lock().unwrap_or_else(PoisonError::into_inner).clear();
    publish(Pad {
        buttons: pad::A,
        ..Pad::default()
    });
    publish(Pad {
        buttons: pad::A | pad::B,
        ..Pad::default()
    });
    let pressed = newest();
    let again = newest();
    let mut stepped: *const c_void = std::ptr::null();
    let back = unsafe {
        previous_reading(
            input(),
            pressed,
            GAMEPAD,
            std::ptr::null(),
            &raw mut stepped,
        )
    };
    assert_eq!(back, 0);
    assert_eq!(state(stepped.cast()).buttons, pad::A);
    assert_eq!(
        *NOTED.lock().unwrap_or_else(PoisonError::into_inner),
        [pad::A | pad::B]
    );
    for reading in [calm, pressed, again, stepped.cast()] {
        unsafe { reading_release(reading) };
    }
}
