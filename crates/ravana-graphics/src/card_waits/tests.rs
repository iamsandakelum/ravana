//! The waits for the card standing, and the line one that stands long
//! tells.

use std::sync::{Mutex, PoisonError, mpsc};

use super::{State, stand, standing_told, thread_id, thread_told, unless_busy};
use crate::host::HostQueue;

/// The part of `told`, the waits standing as the line tells them, about
/// the wait for `value`; none where no wait for it stands.
fn part_for(told: &str, value: u64) -> Option<String> {
    let wanted = format!("waits for {value} of the main queue");
    told.split("; ")
        .find(|part| part.contains(&wanted))
        .map(str::to_owned)
}

/// A wait stands until its guard goes. One past the value signalled is
/// told as waiting for a signal not on the queue, one at or below it is
/// not.
#[test]
fn waits_stand_while_they_wait() {
    let far = u64::MAX - 7;
    let near = 4_000_000_001;
    let waiting = stand(HostQueue::Main, far);
    let other = stand(HostQueue::Main, near);
    let told = standing_told(near);
    let far_told = part_for(&told, far).unwrap();
    let near_told = part_for(&told, near).unwrap();
    assert!(
        far_told.contains("its signal not on the queue"),
        "{far_told}"
    );
    assert!(!near_told.contains("not on the queue"), "{near_told}");
    assert!(far_told.contains(&format!("thread {}", thread_id())));
    drop(waiting);
    let told = standing_told(near);
    assert!(part_for(&told, far).is_none());
    assert!(part_for(&told, near).is_some());
    drop(other);
    assert!(part_for(&standing_told(near), near).is_none());
}

/// A lock another thread holds is told busy rather than waited for.
#[test]
fn a_lock_held_elsewhere_is_told_busy() {
    let guarded = Mutex::new(5_u32);
    assert_eq!(unless_busy(&guarded, |value| *value, 0), 5);
    let (held, holding) = mpsc::channel();
    let (done, finished) = mpsc::channel::<()>();
    let shared = &guarded;
    std::thread::scope(|scope| {
        scope.spawn(move || {
            let _held = shared.lock().unwrap_or_else(PoisonError::into_inner);
            held.send(()).unwrap();
            let _ = finished.recv();
        });
        holding.recv().unwrap();
        assert_eq!(unless_busy(&guarded, |value| *value, 0), 0);
        done.send(()).unwrap();
    });
    assert_eq!(unless_busy(&guarded, |value| *value, 0), 5);
}

/// A thread is told by its id and the name it was given.
#[test]
fn threads_are_told_by_id_and_name() {
    let told = std::thread::Builder::new()
        .name(String::from("ravana-told-here"))
        .spawn(|| (thread_id(), thread_told(thread_id())))
        .unwrap()
        .join()
        .unwrap();
    assert_eq!(told.1, format!("{} 'ravana-told-here'", told.0));
}

/// On the card: the state a long wait tells holds the wait for a
/// submission numbered and not yet on the queue, as the hangs at the first
/// world frames were, the submit fence's values and every other part,
/// none of them waiting for a lock.
#[test]
fn a_long_wait_tells_every_part() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let number = host.number_ahead();
    let waiting = stand(HostQueue::Main, number);
    let state = State::of(host);
    drop(waiting);
    assert!(
        part_for(&state.standing, number).is_some(),
        "{}",
        state.standing
    );
    for words in ["main ", "signalled ", "numbered ", "submission lock "] {
        assert!(state.fences.contains(words), "{}", state.fences);
    }
    for part in [
        &state.sends,
        &state.rounds,
        &state.lanes,
        &state.sender,
        &state.turn,
        &state.release,
    ] {
        assert_ne!(part.as_str(), "");
    }
    assert!(state.lanes.contains("fed heap's lane"), "{}", state.lanes);
}
