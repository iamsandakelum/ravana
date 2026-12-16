//! The game's waits on one object, asked before they block
//! (`RAVANA_WAIT_SPIN_US`): a wait with a timeout that is not alertable
//! first asks the object without waiting, about every microsecond, for up
//! to that many microseconds, 50 by default on a PC of twelve logical
//! processors or more and none on fewer, and blocks for the time left only
//! when the object is not signalled by then. The game's threads hand work
//! to one another through such waits many times a frame, often a few
//! microseconds apart; asked while it still runs, a thread takes the
//! hand-off without being put to sleep and woken again by Windows.

use std::sync::OnceLock;
use std::time::{Duration, Instant};

use ravana_core::switches::Number;
use windows::Win32::Foundation::{HANDLE, WAIT_TIMEOUT};
use windows::Win32::System::Threading::{INFINITE, WaitForSingleObject, WaitForSingleObjectEx};

/// The microseconds a wait asks its object before it blocks; `0` blocks
/// at once.
static WAIT_SPIN_US: Number = Number::new("RAVANA_WAIT_SPIN_US");

/// The microseconds asked by default where the PC has
/// [`AUTO_PROCESSORS`] logical processors or more.
const AUTO_US: u32 = 50;

/// The fewest logical processors for the waits to ask by default.
const AUTO_PROCESSORS: usize = 12;

/// The most microseconds a wait asks.
const MOST_US: u32 = 200;

/// How long apart a wait asks its object.
const EVERY: Duration = Duration::from_micros(1);

/// The microseconds a wait asks for, as `asked` by the switch and with
/// `processors` logical processors: the switch's, at most [`MOST_US`];
/// without it [`AUTO_US`] on [`AUTO_PROCESSORS`] or more, none on fewer.
fn budget_of(asked: Option<i64>, processors: usize) -> u32 {
    match asked {
        Some(us) => u32::try_from(us.clamp(0, i64::from(MOST_US))).unwrap_or(0),
        None if processors >= AUTO_PROCESSORS => AUTO_US,
        None => 0,
    }
}

/// The microseconds every wait asks for, read once.
fn budget() -> u32 {
    static BUDGET: OnceLock<u32> = OnceLock::new();
    *BUDGET.get_or_init(|| {
        let processors = std::thread::available_parallelism().map_or(1, usize::from);
        let budget = budget_of(WAIT_SPIN_US.get(), processors);
        tracing::info!(target: "kernel", us = budget, processors, "the game's waits on one object ask it before they block (RAVANA_WAIT_SPIN_US; 0 blocks at once)");
        budget
    })
}

/// A wait of `ms` milliseconds, `alertable` or not, with `us` microseconds
/// to ask first: `wait` with a timeout of 0 about every [`EVERY`] while
/// `elapsed` is below `us`, its answer once it is not [`WAIT_TIMEOUT`];
/// then `wait` for the time left, or [`WAIT_TIMEOUT`] where none is. A
/// wait without a timeout, an alertable one or one without microseconds to
/// ask waits at once.
fn asked_first(
    us: u32,
    ms: u32,
    alertable: bool,
    mut wait: impl FnMut(u32) -> u32,
    elapsed: impl Fn() -> Duration,
) -> u32 {
    if us == 0 || ms == 0 || alertable {
        return wait(ms);
    }
    let deadline = Duration::from_micros(u64::from(us));
    let mut next = Duration::ZERO;
    loop {
        let now = elapsed();
        if now >= deadline {
            break;
        }
        if now < next {
            std::hint::spin_loop();
            continue;
        }
        let answer = wait(0);
        if answer != WAIT_TIMEOUT.0 {
            return answer;
        }
        next = now + EVERY;
    }
    if ms == INFINITE {
        return wait(INFINITE);
    }
    let spent = u32::try_from(elapsed().as_millis()).unwrap_or(u32::MAX);
    match ms.saturating_sub(spent) {
        0 => WAIT_TIMEOUT.0,
        left => wait(left),
    }
}

/// `WaitForSingleObject`, asked first.
pub extern "system" fn wait_for_single_object(handle: HANDLE, ms: u32) -> u32 {
    let start = Instant::now();
    asked_first(
        budget(),
        ms,
        false,
        |timeout| unsafe { WaitForSingleObject(handle, timeout) }.0,
        || start.elapsed(),
    )
}

/// `WaitForSingleObjectEx`, asked first where it is not alertable.
pub extern "system" fn wait_for_single_object_ex(handle: HANDLE, ms: u32, alertable: i32) -> u32 {
    let start = Instant::now();
    asked_first(
        budget(),
        ms,
        alertable != 0,
        |timeout| unsafe { WaitForSingleObjectEx(handle, timeout, alertable != 0) }.0,
        || start.elapsed(),
    )
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::time::Duration;

    use windows::Win32::Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT};
    use windows::Win32::System::Threading::INFINITE;

    use super::{AUTO_US, MOST_US, asked_first, budget_of};

    /// The switch sets the microseconds, at most 200; without it a PC of
    /// twelve logical processors or more asks for 50 and one of fewer for
    /// none.
    #[test]
    fn the_budget_follows_the_switch_and_the_processors() {
        assert_eq!(budget_of(None, 32), AUTO_US);
        assert_eq!(budget_of(None, 12), AUTO_US);
        assert_eq!(budget_of(None, 8), 0);
        assert_eq!(budget_of(Some(0), 32), 0);
        assert_eq!(budget_of(Some(20), 4), 20);
        assert_eq!(budget_of(Some(5000), 32), MOST_US);
        assert_eq!(budget_of(Some(-3), 32), 0);
    }

    /// A wait whose object is signalled while it asks returns at once,
    /// never blocking.
    #[test]
    fn a_signal_while_asking_returns_at_once() {
        let clock = Cell::new(0_u64);
        let mut waits = Vec::new();
        let answer = asked_first(
            50,
            INFINITE,
            false,
            |timeout| {
                waits.push(timeout);
                clock.set(clock.get() + 2);
                if waits.len() == 3 {
                    WAIT_OBJECT_0.0
                } else {
                    WAIT_TIMEOUT.0
                }
            },
            || Duration::from_micros(clock.get()),
        );
        assert_eq!(answer, WAIT_OBJECT_0.0);
        assert_eq!(waits, [0, 0, 0]);
    }

    /// A wait whose object stays unsignalled blocks for the time left once
    /// the microseconds are spent: the whole of an endless one, none of a
    /// spent one.
    #[test]
    fn a_wait_blocks_for_the_time_left() {
        let clock = Cell::new(0_u64);
        let mut waits = Vec::new();
        let answer = asked_first(
            10,
            INFINITE,
            false,
            |timeout| {
                waits.push(timeout);
                clock.set(clock.get() + 3);
                WAIT_TIMEOUT.0
            },
            || Duration::from_micros(clock.get()),
        );
        assert_eq!(answer, WAIT_TIMEOUT.0);
        assert_eq!(waits.last(), Some(&INFINITE));
        assert!(waits[..waits.len() - 1].iter().all(|&timeout| timeout == 0));
        let clock = Cell::new(0_u64);
        let mut waits = Vec::new();
        let answer = asked_first(
            10,
            5,
            false,
            |timeout| {
                waits.push(timeout);
                clock.set(clock.get() + 3);
                WAIT_TIMEOUT.0
            },
            || Duration::from_micros(clock.get()),
        );
        assert_eq!(answer, WAIT_TIMEOUT.0);
        assert_eq!(waits.last(), Some(&5));
        let late = Cell::new(0_u64);
        let answer = asked_first(
            10,
            1,
            false,
            |timeout| {
                late.set(late.get() + 2_000);
                assert_eq!(timeout, 0, "a spent wait never blocks");
                WAIT_TIMEOUT.0
            },
            || Duration::from_micros(late.get()),
        );
        assert_eq!(answer, WAIT_TIMEOUT.0);
    }

    /// Waits without a timeout, alertable ones and those with nothing to
    /// ask wait at once with their own timeout.
    #[test]
    fn some_waits_are_not_asked_first() {
        for (us, ms, alertable) in [(50, 0, false), (50, INFINITE, true), (0, INFINITE, false)] {
            let mut waits = Vec::new();
            asked_first(
                us,
                ms,
                alertable,
                |timeout| {
                    waits.push(timeout);
                    WAIT_TIMEOUT.0
                },
                || Duration::ZERO,
            );
            assert_eq!(waits, [ms]);
        }
    }
}
