//! The slept fence wait without the game: the value compared as the game
//! compares it, the fence's method asked for its address, and the sleep
//! woken by a setting of the value from another thread.

use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use ravana_title::hooks::{DEVICE_LOST, FENCE_VALUE_METHOD};
use windows::Win32::System::Threading::WakeByAddressAll;

use super::{reached, slept_until, value_address};

/// A value reaches a target at and past it, the difference read as the
/// game reads it, across the 56-bit values' wrap too.
#[test]
fn values_reach_their_targets_as_the_game_compares_them() {
    assert!(reached(10, 10));
    assert!(reached(11, 10));
    assert!(!reached(9, 10));
    assert!(reached(3, (1 << 56) - 2));
    assert!(!reached((1 << 56) - 2, 3));
}

/// Gives the value's address of a fence laid out as these tests lay one
/// out: its table, then its value.
extern "system" fn address_of_value(fence: usize) -> usize {
    fence + 8
}

/// The address the fence's method at its table's slot gives is the
/// value's; a fence whose table gives no method has none.
#[test]
fn a_fence_is_asked_for_its_value_address() {
    let mut table = [0_usize; FENCE_VALUE_METHOD / 8 + 1];
    table[FENCE_VALUE_METHOD / 8] = address_of_value as *const () as usize;
    let fence = Box::new([table.as_ptr().expose_provenance() as u64, 5]);
    let at = std::ptr::from_ref(&*fence).expose_provenance();
    assert_eq!(value_address(at as u64), Some(at + 8));
    let empty = [0_usize; FENCE_VALUE_METHOD / 8 + 1];
    let none = Box::new([empty.as_ptr().expose_provenance() as u64, 5]);
    let at = std::ptr::from_ref(&*none).expose_provenance();
    assert_eq!(value_address(at as u64), None);
    assert_eq!(value_address(0), None);
}

/// A sleep ends once another thread sets the value past the target and
/// wakes the address, a value already past it ends it at once, and a lost
/// device's value ends it unreached.
#[test]
fn a_sleep_ends_when_the_value_is_set() {
    let value: &'static AtomicU64 = Box::leak(Box::new(AtomicU64::new(1)));
    let address = std::ptr::from_ref(value).expose_provenance();
    assert!(slept_until(address, 1));
    let setter = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(20));
        value.store(7, Ordering::Release);
        let woken = std::ptr::with_exposed_provenance::<c_void>(address);
        unsafe { WakeByAddressAll(woken) };
    });
    let started = Instant::now();
    assert!(slept_until(address, 5));
    assert!(started.elapsed() >= Duration::from_millis(15));
    setter.join().unwrap();
    value.store(DEVICE_LOST, Ordering::Release);
    assert!(!slept_until(address, 9));
}
