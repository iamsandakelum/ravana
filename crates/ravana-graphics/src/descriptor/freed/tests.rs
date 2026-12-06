//! Freed view slots held back from the title's pool until no list in
//! flight can name them, those published and not yet sent among them.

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

/// On the card, while the registry serves slots: a slot freed while a
/// submission given a value before has not yet been signalled, as one
/// published to be sent apart is, waits for the card to finish that value
/// as well as for three frames, so it is not given back three frames on,
/// and is once a submission has taken that value and the card has run it.
#[test]
fn freed_slots_wait_for_published_submissions() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let _ = set_push(given);
    let _ = taken();
    TESTED.store(2, Ordering::Relaxed);
    FRAMES_TESTED.store(20, Ordering::Relaxed);
    let waiting = std::time::Instant::now();
    while host.finished() < crate::host::signalled()
        && waiting.elapsed() < std::time::Duration::from_secs(5)
    {
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    let ahead = host.number_ahead();
    freeing(0x7300_0000_00C0);
    let held = super::WAITING
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .back()
        .map(|&(_, _, started)| started);
    FRAMES_TESTED.store(23, Ordering::Relaxed);
    give_back();
    let early = taken();
    let ran = host.run_now(&[]).is_ok();
    give_back();
    let late = taken();
    FRAMES_TESTED.store(0, Ordering::Relaxed);
    TESTED.store(0, Ordering::Relaxed);
    assert!(ran);
    assert_eq!(held, Some(ahead));
    assert_eq!(early, Vec::<usize>::new());
    assert_eq!(late, [0x7300_0000_00C0]);
}
