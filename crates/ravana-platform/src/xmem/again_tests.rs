//! Commits Windows refuses for its commit limit, asked again.

use std::cell::Cell;
use std::time::Duration;

use super::again::{ASKS, MOST, again, asked_as, pause, spent};
use super::refused::Commit;

/// `ERROR_COMMITMENT_LIMIT`.
const LIMIT: u32 = 1455;

/// `ERROR_INVALID_PARAMETER`, a refusal for another reason.
const INVALID: u32 = 87;

/// A call that fails with each of `failures` in turn, then is met with its
/// number, counting its calls in `made`.
fn call<'a>(failures: &'a [u32], made: &'a Cell<usize>) -> impl FnMut() -> Result<usize, u32> + 'a {
    move || {
        let number = made.get();
        made.set(number + 1);
        failures.get(number).map_or(Ok(number), |&code| Err(code))
    }
}

/// The commit limit's errors are asked again, and no other.
#[test]
fn the_commit_limits_errors_are_asked_again() {
    for error in [1455, 8, 14] {
        assert!(spent(error), "{error}");
    }
    for error in [0, 5, 87, 487, 1450] {
        assert!(!spent(error), "{error}");
    }
}

/// The pauses before the asks again double from 20 ms to 500 ms, and the
/// eleven of a refusal never met take 3.62 s, within the 10 s of asking.
#[test]
fn pauses_double_to_half_a_second() {
    let pauses: Vec<u64> = (1..=8)
        .map(|ask| u64::try_from(pause(ask).as_millis()).unwrap())
        .collect();
    assert_eq!(pauses, [20, 40, 80, 160, 320, 500, 500, 500]);
    let all: Duration = (1..ASKS).map(pause).sum();
    assert_eq!(all, Duration::from_millis(3_620));
    assert!(all < MOST);
}

/// A refusal is asked again until it is met, memory given back before each
/// ask again, the asks numbered from 1.
#[test]
fn a_refusal_is_asked_until_met() {
    let made = Cell::new(0);
    let mut once = call(&[LIMIT, 8], &made);
    let first = once().unwrap_err();
    let mut gave = Vec::new();
    let (answer, asks) = again(
        &mut once,
        u32::clone,
        first,
        |ask| gave.push(ask),
        || Duration::ZERO,
    );
    assert_eq!((answer, asks), (Ok(2), 3));
    assert_eq!(gave, [1, 2]);
    assert_eq!(made.get(), 3);
}

/// A refusal never met is asked 12 times in all and keeps its last error.
#[test]
fn a_refusal_is_asked_twelve_times_at_most() {
    let made = Cell::new(0);
    let mut once = call(&[LIMIT; 64], &made);
    let first = once().unwrap_err();
    let (answer, asks) = again(&mut once, u32::clone, first, |_| {}, || Duration::ZERO);
    assert_eq!((answer, asks), (Err(LIMIT), ASKS));
    assert_eq!(made.get(), 12);
}

/// A failure for another reason than the commit limit ends the asking at
/// once, with that failure.
#[test]
fn another_failure_ends_the_asking() {
    let made = Cell::new(0);
    let mut once = call(&[LIMIT, INVALID, LIMIT], &made);
    let first = once().unwrap_err();
    let (answer, asks) = again(&mut once, u32::clone, first, |_| {}, || Duration::ZERO);
    assert_eq!((answer, asks), (Err(INVALID), 2));
    assert_eq!(made.get(), 2);
}

/// The asking ends once 10 s went, however few asks were made.
#[test]
fn the_asking_ends_after_ten_seconds() {
    let made = Cell::new(0);
    let mut once = call(&[LIMIT; 64], &made);
    let first = once().unwrap_err();
    let mut looks = 0;
    let elapsed = || {
        looks += 1;
        if looks > 2 { MOST } else { Duration::ZERO }
    };
    let (answer, asks) = again(&mut once, u32::clone, first, |_| {}, elapsed);
    assert_eq!((answer, asks), (Err(LIMIT), 3));
    assert_eq!(made.get(), 3);
}

/// A call refused for the commit limit twice is met at its third call, the
/// give-back's thread giving memory back meanwhile; with the switch off it
/// gets the failure at once, as does a refusal for another reason.
#[test]
fn a_refused_call_is_met_when_asked_again() {
    let made = Cell::new(0);
    let met = asked_as(
        true,
        Commit::VirtualMemory,
        1 << 20,
        u32::clone,
        call(&[LIMIT, LIMIT], &made),
    );
    assert_eq!((met, made.get()), (Ok(2), 3));
    let made = Cell::new(0);
    let refused = asked_as(
        false,
        Commit::VirtualMemory,
        1 << 20,
        u32::clone,
        call(&[LIMIT, LIMIT], &made),
    );
    assert_eq!((refused, made.get()), (Err(LIMIT), 1));
    let made = Cell::new(0);
    let invalid = asked_as(
        true,
        Commit::Block,
        64,
        u32::clone,
        call(&[INVALID, LIMIT], &made),
    );
    assert_eq!((invalid, made.get()), (Err(INVALID), 1));
}

/// A refusal inside a call being asked again gets its failure at once, the
/// outer call asking for both.
#[test]
fn a_refusal_inside_one_asked_again_is_not_asked_again() {
    let outer_made = Cell::new(0);
    let inner_made = Cell::new(0);
    let outer = || {
        let number = outer_made.get();
        outer_made.set(number + 1);
        if number == 0 {
            return Err(LIMIT);
        }
        Ok(asked_as(
            true,
            Commit::PhysicalPages,
            4096,
            u32::clone,
            call(&[LIMIT; 3], &inner_made),
        ))
    };
    let answer = asked_as(true, Commit::PhysicalPages, 4096, u32::clone, outer);
    assert_eq!(answer, Ok(Err(LIMIT)));
    assert_eq!((outer_made.get(), inner_made.get()), (2, 1));
}
