//! The memory admission of makings: when one fits, what one is expected to
//! take, and makings deferred until room comes, never refused.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use super::{Floors, Gate, Room, fits, learnt};

/// A GiB.
const GIB: u64 = 1 << 30;

/// The run's floors by default: 4 GiB of commit, 1.5 GiB of physical
/// memory.
const FLOORS: Floors = Floors {
    commit: 4 * GIB,
    physical: 3 * GIB / 2,
};

/// Free room of `commit` bytes of commit and plenty of physical memory.
const fn commit(commit: u64) -> Room {
    Room {
        commit,
        physical: 64 * GIB,
    }
}

/// A making fits while the free commit less what those running are
/// expected to take stays at or above the floor and the physical memory at
/// or above its own, and always when none runs.
#[test]
fn fits_above_the_floor() {
    assert!(fits(commit(0), 0, GIB, FLOORS));
    assert!(fits(commit(6 * GIB), 2, GIB, FLOORS));
    assert!(!fits(commit(6 * GIB), 3, GIB, FLOORS));
    assert!(!fits(commit(3 * GIB), 1, 0, FLOORS));
    let low = Room {
        commit: 32 * GIB,
        physical: GIB,
    };
    assert!(fits(low, 0, GIB, FLOORS));
    assert!(!fits(low, 1, GIB, FLOORS));
}

/// Under the physical floor one making runs and a second waits for it to
/// end, with commit to spare; above it the second goes at once.
#[test]
fn low_ram_runs_one() {
    let gate = Gate::new(FLOORS, GIB);
    let low = || {
        Some(Room {
            commit: 32 * GIB,
            physical: GIB,
        })
    };
    let first = gate.admit(low, 0);
    let admitted = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let waiting = scope.spawn(|| {
            let second = gate.admit(low, 0);
            admitted.store(true, Ordering::SeqCst);
            second.end(0);
        });
        std::thread::sleep(Duration::from_millis(150));
        assert!(!admitted.load(Ordering::SeqCst));
        first.end(0);
        let _ = waiting.join();
    });
    assert!(admitted.load(Ordering::SeqCst));
    let plenty = || Some(commit(32 * GIB));
    let one = gate.admit(plenty, 0);
    let two = gate.admit(plenty, 0);
    assert_eq!(gate.running(), 2);
    drop((one, two));
}

/// Only a PC of 16 GiB or less builds one at a time when free physical
/// memory runs low: with the floor of a larger PC's tier, many makings run
/// at 1 GiB free, as a 32 GiB PC's do while it builds every pipeline.
#[test]
fn low_ram_runs_many_on_larger_pcs() {
    use ravana_sys::memory::{Tier, Tiered};
    for (tier, many) in [
        (Tier::Large, true),
        (Tier::Limited, true),
        (Tier::Small, false),
    ] {
        let floors = Floors {
            commit: 4 * GIB,
            physical: Tiered::of(tier).compile_ram_floor_mib << 20,
        };
        let low = Room {
            commit: 32 * GIB,
            physical: GIB,
        };
        assert_eq!(fits(low, 8, 0, floors), many, "{tier:?}");
    }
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
    let gate = Gate::new(FLOORS, GIB);
    let free = || Some(commit(5 * GIB));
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
