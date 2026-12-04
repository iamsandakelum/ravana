//! The memory admission of makings: when one fits, what one is expected to
//! take, and makings deferred until room comes, never refused.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use super::{Gate, fits, learnt};

/// A GiB.
const GIB: u64 = 1 << 30;

/// A making fits while the free commit less what those running are
/// expected to take stays at or above the floor, and always when none
/// runs.
#[test]
fn fits_above_the_floor() {
    assert!(fits(0, 0, GIB, 4 * GIB));
    assert!(fits(6 * GIB, 2, GIB, 4 * GIB));
    assert!(!fits(6 * GIB, 3, GIB, 4 * GIB));
    assert!(!fits(3 * GIB, 1, 0, 4 * GIB));
}

/// What a making is expected to take moves a quarter of the way towards
/// each one measured, from the first guess down to what makings take.
#[test]
fn learns_what_makings_take() {
    assert_eq!(learnt(GIB, 0), GIB / 4 * 3);
    assert_eq!(learnt(400, 800), 500);
    let mut expected = GIB;
    for _ in 0..64 {
        expected = learnt(expected, 20 << 20);
    }
    assert!(expected < 21 << 20);
}

/// With 5 GiB free, two makings fit and a third waits until one ends;
/// none is refused, and free commit not known counts as room.
#[test]
fn defers_until_room() {
    let gate = Gate::new(4 * GIB, GIB);
    let free = || Some(5 * GIB);
    let first = gate.admit(free, 0);
    let second = gate.admit(free, 0);
    assert_eq!(gate.running(), 2);
    let admitted = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let waiting = scope.spawn(|| {
            let third = gate.admit(free, 0);
            admitted.store(true, Ordering::SeqCst);
            third.end(0);
        });
        std::thread::sleep(Duration::from_millis(150));
        assert!(!admitted.load(Ordering::SeqCst));
        first.end(0);
        let _ = waiting.join();
    });
    assert!(admitted.load(Ordering::SeqCst));
    assert!(gate.expected() < GIB);
    let unknown = gate.admit(|| None, 0);
    assert_eq!(gate.running(), 2);
    drop((second, unknown));
    assert_eq!(gate.running(), 0);
}
