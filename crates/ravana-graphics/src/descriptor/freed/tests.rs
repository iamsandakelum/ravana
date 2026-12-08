//! Freed view slots held back from the title's pool until no list in
//! flight can name them, those published and not yet sent among them. The
//! value a slot waits for is the highest handed out by any host the process
//! made, as the tests' other hosts hand out values too, so the tests wait for
//! the shared host's card to finish it by running empty submissions on it,
//! not for a time; and they begin with nothing held back, as one left by a
//! test before would stand in front of theirs.

use std::sync::atomic::Ordering;
use std::sync::{Mutex, PoisonError};

use super::{FRAMES_TESTED, WAITING, counts, freeing, give_back, set_push};
use crate::host::Host;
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

/// Nothing held back and nothing given back yet.
fn cleared() {
    WAITING
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clear();
    let _ = taken();
}

/// The value of the submit fence the slot held back last waits for.
fn awaited() -> Option<u64> {
    WAITING
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .back()
        .map(|&(_, _, started)| started)
}

/// The values of the submit fence handed out raised eight past the last
/// `host` finished, as the tests' other hosts raise them with values of
/// their own fences.
fn others_ahead(host: &Host) {
    crate::host::numbered_elsewhere(host.finished() + 8);
}

/// Runs empty submissions on `host` until its card has finished `value`,
/// each taking the next value of its fence and waiting for the card to run
/// it; whether every one could.
fn ran_until(host: &Host, value: u64) -> bool {
    while host.finished() < value {
        if host.run_now(&[]).is_err() {
            return false;
        }
    }
    true
}

/// On the card: while the registry does not serve slots a freed slot goes
/// back at once; while it serves, a freed slot is held back, not given back
/// two frames on even with every submission started at its free finished,
/// and given back once three frames have begun since its free; another
/// host having handed out values past the shared host's first.
#[test]
fn freed_slots_wait_three_frames() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let _ = set_push(given);
    cleared();
    others_ahead(host);
    TESTED.store(0, Ordering::Relaxed);
    freeing(0x7300_0000_0040);
    let at_once = taken();
    TESTED.store(2, Ordering::Relaxed);
    FRAMES_TESTED.store(10, Ordering::Relaxed);
    let held = counts()[0];
    freeing(0x7300_0000_0080);
    let counted = counts()[0] - held;
    let kept = taken();
    let ran = awaited().is_some_and(|value| ran_until(host, value));
    FRAMES_TESTED.store(12, Ordering::Relaxed);
    give_back();
    let two_frames_on = taken();
    FRAMES_TESTED.store(13, Ordering::Relaxed);
    give_back();
    let three_frames_on = taken();
    FRAMES_TESTED.store(0, Ordering::Relaxed);
    TESTED.store(0, Ordering::Relaxed);
    assert_eq!(at_once, [0x7300_0000_0040]);
    assert_eq!((counted, kept), (1, Vec::new()));
    assert!(ran);
    assert_eq!(two_frames_on, Vec::<usize>::new());
    assert_eq!(three_frames_on, [0x7300_0000_0080]);
}

/// On the card, while the registry serves slots: a slot freed while a
/// submission given a value before has not yet been signalled, as one
/// published to be sent apart is, waits for the card to finish that value,
/// or a later one another host handed out, as well as for three frames, so
/// it is not given back three frames on, and is once submissions have taken
/// that value and the card has run them; another host having handed out
/// values past the shared host's first.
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
    cleared();
    others_ahead(host);
    TESTED.store(2, Ordering::Relaxed);
    FRAMES_TESTED.store(20, Ordering::Relaxed);
    let ahead = host.number_ahead();
    freeing(0x7300_0000_00C0);
    let held = awaited();
    FRAMES_TESTED.store(23, Ordering::Relaxed);
    give_back();
    let early = taken();
    let ran = held.is_some_and(|value| ran_until(host, value));
    give_back();
    let late = taken();
    FRAMES_TESTED.store(0, Ordering::Relaxed);
    TESTED.store(0, Ordering::Relaxed);
    assert!(ran);
    assert!(held.is_some_and(|value| value >= ahead));
    assert_eq!(early, Vec::<usize>::new());
    assert_eq!(late, [0x7300_0000_00C0]);
}
