//! Freed view slots held back from the title's pool until no list in
//! flight can name them.

use std::sync::atomic::Ordering;
use std::sync::{Mutex, PoisonError};

use super::{FRAMES_TESTED, counts, freeing, give_back, set_push};
use crate::resource::events::placing::TESTED;

/// The slots the test's pool was given back, in order.
static GIVEN: Mutex<Vec<usize>> = Mutex::new(Vec::new());

/// The test's pool: notes each slot given back.
fn given(handle: usize) {
    GIVEN
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(handle);
}

/// The slots given back since the last look, taken.
fn taken() -> Vec<usize> {
    std::mem::take(&mut *GIVEN.lock().unwrap_or_else(PoisonError::into_inner))
}

/// On the card: while the registry does not serve slots a freed slot goes
/// back at once; while it serves, a freed slot is held back, not given back
/// two frames on, and given back once three frames have begun since its
/// free and the submissions started then have finished.
#[test]
fn freed_slots_wait_three_frames() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    if crate::host::host().is_none() {
        return;
    }
    let _ = set_push(given);
    let _ = taken();
    TESTED.store(0, Ordering::Relaxed);
    freeing(0x7300_0000_0040);
    assert_eq!(taken(), [0x7300_0000_0040]);
    TESTED.store(2, Ordering::Relaxed);
    FRAMES_TESTED.store(10, Ordering::Relaxed);
    let held = counts()[0];
    freeing(0x7300_0000_0080);
    assert_eq!(counts()[0], held + 1);
    assert_eq!(taken(), Vec::<usize>::new());
    FRAMES_TESTED.store(12, Ordering::Relaxed);
    give_back();
    assert_eq!(taken(), Vec::<usize>::new());
    FRAMES_TESTED.store(13, Ordering::Relaxed);
    give_back();
    assert_eq!(taken(), [0x7300_0000_0080]);
    FRAMES_TESTED.store(0, Ordering::Relaxed);
    TESTED.store(0, Ordering::Relaxed);
}
