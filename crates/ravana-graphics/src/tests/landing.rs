//! Spec 03 3.10 on the card: what the relay lands of a flight before the
//! signals behind it are set, and what it leaves to the lander.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::{D3D12_FENCE_FLAG_NONE, ID3D12Fence};
use windows::core::Interface;

use super::method;
use crate::host::Host;
use crate::list::flights::{self, Lands};
use crate::object::S_OK;

/// `Release`.
type Count = unsafe extern "system" fn(*mut c_void) -> u32;

/// A flight's landing that notes at once what title memory shows of it,
/// and whose rest waits until the test lets it go, ten seconds at most.
struct Slow {
    /// Set once what title memory shows of it has landed.
    shown: Arc<AtomicBool>,
    /// Set once its rest has landed.
    rested: Arc<AtomicBool>,
    /// Opened by the test.
    gate: Arc<(Mutex<bool>, Condvar)>,
}

impl Lands for Slow {
    /// No plan.
    fn plan(&mut self) -> Option<crate::memory::back::Plan> {
        None
    }

    /// Notes what it shows landed.
    fn land_memory(&mut self, _host: &Host) {
        self.shown.store(true, Ordering::SeqCst);
    }

    /// Waits for the gate, ten seconds at most, then notes its rest landed.
    fn land(self: Box<Self>, _host: &Host) {
        let (open, moved) = &*self.gate;
        let until = Instant::now() + Duration::from_secs(10);
        let mut opened = open.lock().unwrap_or_else(PoisonError::into_inner);
        while !*opened {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            opened = moved
                .wait_timeout(opened, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        self.rested.store(true, Ordering::SeqCst);
    }
}

/// Polls `done` every millisecond for five seconds at most: whether it
/// said so.
fn within_seconds(done: impl Fn() -> bool) -> bool {
    let until = Instant::now() + Duration::from_secs(5);
    while !done() {
        if Instant::now() >= until {
            return false;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    true
}

/// On the card, spec 03 3.10 with flights and the lander on: a title
/// fence's signal given behind a flight held on the card goes into the
/// line, and once the card has run the flight it is set as soon as what
/// title memory shows of the flight has landed, while the rest of the
/// landing, held by the test, still waits on the lander; let go, the rest
/// lands too.
#[test]
fn signals_are_set_before_the_rest_of_a_landing() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let mut fence = std::ptr::null_mut();
    let made = unsafe {
        crate::fence::create(
            std::ptr::null_mut(),
            0,
            0,
            &ID3D12Fence::IID,
            &raw mut fence,
        )
    };
    assert_eq!(made, S_OK);
    let blocker: ID3D12Fence =
        unsafe { host.device().CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
    crate::list::send::wait_sent();
    unsafe { host.queue().Wait(&blocker, 1) }.unwrap();
    let value = host.signal_next().unwrap();
    flights::force(true);
    flights::force_lander(Some(true));
    let shown = Arc::new(AtomicBool::new(false));
    let rested = Arc::new(AtomicBool::new(false));
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let slow = Slow {
        shown: Arc::clone(&shown),
        rested: Arc::clone(&rested),
        gate: Arc::clone(&gate),
    };
    flights::fly(value, &[], 1, Box::new(slow));
    let queued = flights::behind(fence, 7);
    unsafe { blocker.Signal(1) }.unwrap();
    let set = within_seconds(|| unsafe { crate::fence::value(fence) } >= 7);
    let resting = rested.load(Ordering::SeqCst);
    let (open, moved) = &*gate;
    *open.lock().unwrap_or_else(PoisonError::into_inner) = true;
    moved.notify_all();
    flights::drain();
    let rest_landed = within_seconds(|| rested.load(Ordering::SeqCst));
    flights::force_lander(None);
    flights::force(false);
    let release: Count = unsafe { method(fence, 0x10) };
    assert_eq!(unsafe { release(fence) }, 0);
    assert!(queued, "the signal goes behind the flight");
    assert!(set, "the signal is set while the rest of the landing waits");
    assert!(shown.load(Ordering::SeqCst));
    assert!(!resting, "the rest of the landing waited for the gate");
    assert!(rest_landed, "the rest lands once let go");
}
