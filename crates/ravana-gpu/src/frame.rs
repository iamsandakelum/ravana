//! Frame pacing: the game sets a frame interval and waits for each frame
//! to begin. Ravana's clock starts with the first interval set and ticks
//! once per interval; frame tokens count frames. Each event kind happens
//! once per tick, so two waits for the same kind never end on one tick. A
//! blocking wait for a tick that has already passed ends at once instead
//! of sleeping on to the next, so a slow frame is not made slower.

use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use crate::object::{S_FALSE, S_OK};

/// The frame-origin event, which starts frames and makes tokens.
const ORIGIN: u32 = 0;

/// Wait flag: make the frame's token even when the wait times out.
const TOKEN_ON_TIMEOUT: u32 = 2;

/// The interval before the game sets one: a sixtieth of a second.
const SIXTIETH: Duration = Duration::from_micros(16_667);

/// Event kinds kept apart.
const KINDS: usize = 4;

/// The clock, once started.
static CLOCK: Mutex<Option<Clock>> = Mutex::new(None);

/// The last tick each event kind ended a wait on.
static LAST: [AtomicU64; KINDS] = [const { AtomicU64::new(0) }; KINDS];

/// Frames begun so far.
static FRAMES: AtomicU64 = AtomicU64::new(0);

/// The frame clock.
#[derive(Debug, Clone, Copy)]
struct Clock {
    /// When the current interval started.
    start: Instant,
    /// The interval.
    interval: Duration,
    /// The tick number at `start`.
    first: u64,
}

/// The frame rate the game paces itself at, in frames a second: one over
/// its frame interval, or over a sixtieth of a second before it sets one.
pub(crate) fn rate() -> f64 {
    let interval = CLOCK
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .map_or(SIXTIETH, |clock| clock.interval);
    1.0 / interval.as_secs_f64().max(1e-6)
}

/// The last tick of `kind`.
fn last(kind: u32) -> &'static AtomicU64 {
    &LAST[usize::try_from(kind).unwrap_or(0).min(KINDS - 1)]
}

/// `SetFrameIntervalX(output, interval in microseconds, period, flags)`.
pub(crate) extern "system" fn set_interval(
    _device: *mut c_void,
    _output: *mut c_void,
    length: u32,
    period: u32,
    _flags: u32,
) -> i32 {
    let interval = if length == 0 {
        SIXTIETH
    } else {
        Duration::from_micros(u64::from(length))
    };
    let first = LAST
        .iter()
        .map(|tick| tick.load(Ordering::Relaxed))
        .max()
        .unwrap_or(0);
    *CLOCK.lock().unwrap_or_else(PoisonError::into_inner) = Some(Clock {
        start: Instant::now(),
        interval,
        first,
    });
    tracing::info!(
        target: "d3d12",
        interval_ms = format_args!("{:.3}", interval.as_secs_f64() * 1000.0),
        period,
        "the game set its frame interval"
    );
    S_OK
}

/// `ScheduleFrameEventX(kind, offset, list, flags)`: every event is at the
/// tick.
pub(crate) extern "system" fn schedule(
    _device: *mut c_void,
    _kind: u32,
    _offset: u32,
    _list: *const c_void,
    _flags: u32,
) -> i32 {
    S_OK
}

/// The next tick of `kind` and how long until it comes.
fn next_tick(kind: u32) -> (u64, Duration) {
    let mut guard = CLOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let clock = *guard.get_or_insert_with(|| Clock {
        start: Instant::now(),
        interval: SIXTIETH,
        first: 0,
    });
    drop(guard);
    let elapsed = clock.start.elapsed().as_nanos();
    let interval = clock.interval.as_nanos().max(1);
    let due = clock.first + u64::try_from(elapsed / interval + 1).unwrap_or(u64::MAX);
    let tick = due.max(last(kind).load(Ordering::Relaxed) + 1);
    let at = u128::from(tick - clock.first) * interval;
    let wait = Duration::from_nanos(u64::try_from(at.saturating_sub(elapsed)).unwrap_or(u64::MAX));
    (tick, wait)
}

/// `WaitFrameEventX(kind, timeout, list, flags, token)`: waits for the next
/// tick of `kind`, or times out with `S_FALSE`. A wait for the frame origin
/// starts a frame and hands out its token.
///
/// # Safety
///
/// `token` is null or room for a token.
pub(crate) unsafe extern "system" fn wait(
    _device: *mut c_void,
    kind: u32,
    timeout_ms: u32,
    _list: *const c_void,
    flags: u32,
    token: *mut u64,
) -> i32 {
    let (mut tick, mut wait) = next_tick(kind);
    let limit = Duration::from_millis(u64::from(timeout_ms));
    if limit >= wait && tick > last(kind).load(Ordering::Relaxed) + 1 {
        tick -= 1;
        wait = Duration::ZERO;
    }
    let result = if wait > limit {
        std::thread::sleep(limit);
        S_FALSE
    } else {
        if !wait.is_zero() {
            std::thread::sleep(wait);
        }
        last(kind).fetch_max(tick, Ordering::Relaxed);
        S_OK
    };
    if kind == ORIGIN && (result == S_OK || flags & TOKEN_ON_TIMEOUT != 0) {
        let frame = FRAMES.fetch_add(1, Ordering::Relaxed) + 1;
        if !token.is_null() {
            unsafe { token.write_unaligned(frame) };
        }
    }
    result
}

/// `GetFrameStatisticsX(token, kinds, count, statistics)`: none kept.
///
/// # Safety
///
/// `count` is null or room for a count.
pub(crate) unsafe extern "system" fn statistics(
    _device: *mut c_void,
    _token: u64,
    _kinds: u32,
    count: *mut u32,
    _out: *mut c_void,
) -> i32 {
    if !count.is_null() {
        unsafe { count.write_unaligned(0) };
    }
    S_OK
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::{set_interval, wait};

    /// Origin waits pace frames at the interval and count tokens.
    #[test]
    fn paces_frames() {
        assert_eq!(
            set_interval(std::ptr::null_mut(), std::ptr::null_mut(), 10_000, 1, 0),
            0
        );
        let started = Instant::now();
        let mut token = 0_u64;
        for _ in 0..3 {
            let result = unsafe {
                wait(
                    std::ptr::null_mut(),
                    0,
                    1000,
                    std::ptr::null(),
                    0,
                    &raw mut token,
                )
            };
            assert_eq!(result, 0);
        }
        assert!(started.elapsed() >= Duration::from_millis(20));
        assert!(token >= 3);
    }
}
