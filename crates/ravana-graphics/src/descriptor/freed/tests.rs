//! Freed view slots held back from the title's pool until no list in
//! flight can name them, those published and not yet sent among them. The
//! value a slot waits for is the highest handed out by any host the process
//! made once three frames have begun since its free, as the tests' other
//! hosts hand out values too, so the tests wait for the shared host's card
//! to finish it by running empty submissions on it, not for a time; and
//! they begin with nothing held back, as one left by a test before would
//! stand in front of theirs. The tests' pool keeps the slots given back in
//! order and hands out the one given back last, as the title's does.

use std::sync::atomic::Ordering;
use std::sync::{Mutex, PoisonError};

use super::{
    ANY, FRAMES_TESTED, LIMIT, QUEUE, Queue, WAIT_TESTED, counts, freeing, give_back, set_push,
};
use crate::host::Host;
use crate::resource::events::placing::TESTED;

/// The slots the test's pool holds, given back last at the end.
static GIVEN: Mutex<Vec<usize>> = Mutex::new(Vec::new());

/// The test's pool: takes each slot given back.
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

/// Makes the test's pool the title's, nothing held back and the pool
/// empty, for a test holding the card's turn.
pub(crate) fn cleared() {
    let _ = set_push(given);
    let mut queue = QUEUE.lock().unwrap_or_else(PoisonError::into_inner);
    queue.entries.clear();
    queue.stamped = 0;
    ANY.store(false, Ordering::Release);
    drop(queue);
    let _ = taken();
}

/// Puts the slot at `handle` in the test's pool, as one the title gave
/// back long before.
pub(crate) fn pooled(handle: usize) {
    given(handle);
}

/// The slot the test's pool hands out next: the one given back last.
pub(crate) fn handed_out() -> Option<usize> {
    GIVEN.lock().unwrap_or_else(PoisonError::into_inner).pop()
}

/// The value of the submit fence the slot held back last waits for, 0
/// before it has one.
fn awaited() -> Option<u64> {
    QUEUE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .entries
        .back()
        .map(|entry| entry.stamp)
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

/// A slot freed with `frame` frames begun takes the value handed out once
/// three frames have begun since, not before, and goes back once the card
/// has finished it, not before; slots go back oldest first.
#[test]
fn slots_wait_for_the_value_handed_out_three_frames_on() {
    let mut queue = Queue::new();
    queue.push(0x40, 10);
    queue.push(0x80, 11);
    assert_eq!(queue.take_due(12, 50, 100), (Vec::new(), 0));
    assert_eq!(queue.entries[0].stamp, 0);
    assert_eq!(queue.take_due(13, 60, 59), (Vec::new(), 0));
    assert_eq!((queue.entries[0].stamp, queue.entries[1].stamp), (60, 0));
    assert_eq!(queue.take_due(14, 70, 60), (vec![0x40], 0));
    assert_eq!((queue.entries[0].stamp, queue.stamped), (70, 1));
    assert_eq!(queue.take_due(14, 80, 69), (Vec::new(), 0));
    assert_eq!(queue.take_due(14, 80, 70), (vec![0x80], 0));
    assert_eq!((queue.entries.len(), queue.stamped), (0, 0));
}

/// Past the limit the oldest go back early, stamped or not, counted as
/// early, and the stamped count stays that of the front.
#[test]
fn the_oldest_go_back_early_past_the_limit() {
    let mut queue = Queue::new();
    queue.push(0x20, 1);
    for at in 0..LIMIT {
        queue.push(0x40 + 0x20 * at, 5);
    }
    let (due, early) = queue.take_due(4, 9, 0);
    assert_eq!((due, early), (vec![0x20], 1));
    assert_eq!((queue.entries.len(), queue.stamped), (LIMIT, 0));
    queue.push(0x10, 8);
    let (due, early) = queue.take_due(8, 9, 0);
    assert_eq!((due, early), (vec![0x40], 1));
    assert_eq!((queue.entries.len(), queue.stamped), (LIMIT, LIMIT - 1));
}

/// While the registry does not serve slots a freed slot goes back at once
/// with `RAVANA_FREED_SLOTS_WAIT` at 0, and is held back, counted, with the
/// switch on, as it is by default.
#[test]
fn freed_slots_wait_unless_the_switch_is_0() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    cleared();
    TESTED.store(0, Ordering::Relaxed);
    FRAMES_TESTED.store(30, Ordering::Relaxed);
    WAIT_TESTED.set(Some(false));
    freeing(0x7300_0000_0020);
    let at_once = taken();
    WAIT_TESTED.set(None);
    let held = counts()[0];
    freeing(0x7300_0000_0040);
    let counted = counts()[0] - held;
    let kept = taken();
    cleared();
    FRAMES_TESTED.store(0, Ordering::Relaxed);
    assert_eq!(at_once, [0x7300_0000_0020]);
    assert_eq!((counted, kept), (1, Vec::new()));
}

/// On the card: a freed slot is not given back two frames on, nor three
/// frames on while the card has not finished the value handed out then,
/// which another host raised past the shared host's last, and is once the
/// card has run submissions past it.
#[test]
fn freed_slots_wait_three_frames_and_the_value_handed_out_then() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    cleared();
    TESTED.store(0, Ordering::Relaxed);
    WAIT_TESTED.set(Some(true));
    FRAMES_TESTED.store(10, Ordering::Relaxed);
    freeing(0x7300_0000_0080);
    let kept = taken();
    FRAMES_TESTED.store(12, Ordering::Relaxed);
    give_back();
    let two_frames_on = (taken(), awaited());
    others_ahead(host);
    let raised = crate::host::numbered();
    FRAMES_TESTED.store(13, Ordering::Relaxed);
    give_back();
    let three_frames_on = taken();
    let stamp = awaited().unwrap_or(0);
    let ran = ran_until(host, stamp);
    give_back();
    let after = taken();
    FRAMES_TESTED.store(0, Ordering::Relaxed);
    WAIT_TESTED.set(None);
    cleared();
    assert_eq!(kept, Vec::<usize>::new());
    assert_eq!(two_frames_on, (Vec::new(), Some(0)));
    assert_eq!(three_frames_on, Vec::<usize>::new());
    assert!(stamp >= raised);
    assert!(ran);
    assert_eq!(after, [0x7300_0000_0080]);
}

/// On the card, while the registry serves slots and whatever the switch
/// says: a slot freed while a submission given a value before has not yet
/// been signalled, as one published to be sent apart is, waits for that
/// value, or a later one, as well as for three frames, so it is not given
/// back three frames on, and is once submissions have taken that value and
/// the card has run them; another host having handed out values past the
/// shared host's first.
#[test]
fn freed_slots_wait_for_published_submissions() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    cleared();
    others_ahead(host);
    TESTED.store(2, Ordering::Relaxed);
    WAIT_TESTED.set(Some(false));
    FRAMES_TESTED.store(20, Ordering::Relaxed);
    let ahead = host.number_ahead();
    freeing(0x7300_0000_00C0);
    FRAMES_TESTED.store(23, Ordering::Relaxed);
    give_back();
    let early = taken();
    let held = awaited();
    let ran = held.is_some_and(|value| ran_until(host, value));
    give_back();
    let late = taken();
    FRAMES_TESTED.store(0, Ordering::Relaxed);
    TESTED.store(0, Ordering::Relaxed);
    WAIT_TESTED.set(None);
    cleared();
    assert!(ran);
    assert!(held.is_some_and(|value| value >= ahead));
    assert_eq!(early, Vec::<usize>::new());
    assert_eq!(late, [0x7300_0000_00C0]);
}
