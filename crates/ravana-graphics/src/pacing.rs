//! Frame pacing: the title sets a frame interval and waits for each frame
//! to begin. A clock starts when the title first sets an interval and
//! ticks once an interval; a frame's token is its number. Each event kind
//! (the frame's origin, the vertical blank, the flip; later kinds share
//! the last) happens once a tick, so two waits for one kind never end on
//! one tick, and offsets are left aside: every event is at the tick. A
//! wait whose tick already passed unclaimed ends at once on the tick
//! before, so a slow frame is not made slower by sleeping on to the next.
//! The interval is the one `RAVANA_FRAME_INTERVAL_MS` asks for, 0 meaning
//! no wait at all, else `RAVANA_FRAME_INTERVAL_US`'s, else the title's,
//! 16,667 µs when it gives 0. The title measures time itself, so a
//! shorter interval raises the frame rate without speeding the game up.
//! Each frame begun is measured against the interval for the scale of the
//! title's per-frame streaming limits ([`limits`]).

pub mod limits;

use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use ravana_core::switches::{Flag, Number, Rule, Text};

use crate::object::{S_FALSE, S_OK};

/// The frame-origin event, which begins frames and gives tokens.
const ORIGIN: u32 = 0;

/// Wait flag: the frame's token even when the wait times out.
const TOKEN_ON_TIMEOUT: u32 = 2;

/// The interval before one is set, and for a title asking for 0.
const SIXTIETH: Duration = Duration::from_micros(16_667);

/// Event kinds kept apart: later kinds share the last.
const KINDS: usize = 3;

/// The interval range `RAVANA_FRAME_INTERVAL_US` may ask for.
const MICROSECONDS: std::ops::RangeInclusive<i64> = 1_000..=1_000_000;

/// The interval asked for in milliseconds.
static INTERVAL_MS: Text = Text::new("RAVANA_FRAME_INTERVAL_MS");

/// The interval asked for in microseconds.
static INTERVAL_US: Number = Number::new("RAVANA_FRAME_INTERVAL_US");

/// Whether a wait whose tick passed unclaimed still sleeps to the next.
static LATE_WAITS: Flag = Flag::new("RAVANA_LATE_WAITS", Rule::OnlyIfOne);

/// The clock, once started.
static CLOCK: Mutex<Option<Clock>> = Mutex::new(None);

/// The last tick each event kind ended a wait on.
static LAST: [AtomicU64; KINDS] = [const { AtomicU64::new(0) }; KINDS];

/// The frame clock.
#[derive(Debug, Clone, Copy)]
struct Clock {
    /// When the current interval started.
    start: Instant,
    /// The interval.
    interval: Duration,
    /// The tick at `start`.
    first: u64,
}

/// `ms` milliseconds, from 0 to 1000, rounded to whole nanoseconds.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "at most a second's nanoseconds, never negative"
)]
fn whole_nanoseconds(ms: f64) -> Duration {
    Duration::from_nanos((ms * 1_000_000.0).round() as u64)
}

/// The interval `text`, as `RAVANA_FRAME_INTERVAL_MS` writes it, asks for,
/// to the nanosecond; none for no interval from 0 to 1000 ms.
pub(crate) fn interval_asked(text: &str) -> Option<Duration> {
    ravana_loader::patch::rate::interval(text).map(whole_nanoseconds)
}

/// The interval the switches ask for, read once: `RAVANA_FRAME_INTERVAL_MS`
/// when it is set (nothing, with a warning, when it is no interval), else
/// `RAVANA_FRAME_INTERVAL_US` when it is 1,000 to 1,000,000 (warned of
/// otherwise).
fn asked() -> Option<Duration> {
    static ASKED: OnceLock<Option<Duration>> = OnceLock::new();
    *ASKED.get_or_init(|| {
        if let Some(text) = INTERVAL_MS.get() {
            let read = interval_asked(text);
            if read.is_none() {
                tracing::warn!(target: "pace", "RAVANA_FRAME_INTERVAL_MS={text} is not a number of milliseconds from 0 to 1000; frames keep the title's interval");
            }
            return read;
        }
        let micros = INTERVAL_US.get()?;
        if !MICROSECONDS.contains(&micros) {
            tracing::warn!(target: "pace", micros, "RAVANA_FRAME_INTERVAL_US is not 1000 to 1000000 microseconds; frames keep the title's interval");
            return None;
        }
        u64::try_from(micros).ok().map(Duration::from_micros)
    })
}

/// The interval frames take when the title asks for `length` µs.
fn interval(length: u32) -> Duration {
    asked().unwrap_or(if length == 0 {
        SIXTIETH
    } else {
        Duration::from_micros(u64::from(length))
    })
}

/// The interval frames take now: the clock's once the title set one,
/// else the one the switches ask for, else a sixtieth of a second; zero
/// for no wait at all.
pub fn frame_interval() -> Duration {
    let clock = *CLOCK.lock().unwrap_or_else(PoisonError::into_inner);
    clock.map_or_else(|| asked().unwrap_or(SIXTIETH), |clock| clock.interval)
}

/// The last tick of `kind`.
fn last(kind: u32) -> &'static AtomicU64 {
    &LAST[usize::try_from(kind).unwrap_or(KINDS).min(KINDS - 1)]
}

/// `SetFrameIntervalX(output, length in µs, period, flags)`: the clock
/// restarts now on the interval worked out, its ticks going on from the
/// highest tick any kind reached.
pub extern "system" fn set_interval(
    _device: *mut c_void,
    _output: *mut c_void,
    length: u32,
    period: u32,
    flags: u32,
) -> i32 {
    let interval = interval(length);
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
    tracing::info!(target: "pace", interval_ms = format_args!("{:.3}", interval.as_secs_f64() * 1000.0), title_us = length, period, flags, "the title set its frame interval");
    S_OK
}

/// `ScheduleFrameEventX(kind, offset, list, flags)`: every event is at the
/// tick.
pub extern "system" fn schedule(
    _device: *mut c_void,
    _kind: u32,
    _offset: u32,
    _list: *const c_void,
    _flags: u32,
) -> i32 {
    S_OK
}

/// The next tick of `kind` and how long until it comes: with no interval
/// the next of the kind's at once; else the first tick to come, after
/// the kind's last, at the clock's fixed times.
fn next_tick(kind: u32) -> (u64, Duration) {
    let clock = *CLOCK
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get_or_insert_with(|| Clock {
            start: Instant::now(),
            interval: asked().unwrap_or(SIXTIETH),
            first: 0,
        });
    let after = last(kind).load(Ordering::Relaxed) + 1;
    if clock.interval.is_zero() {
        return (after, Duration::ZERO);
    }
    let elapsed = clock.start.elapsed().as_nanos();
    let step = clock.interval.as_nanos();
    let due = clock.first + u64::try_from(elapsed / step + 1).unwrap_or(u64::MAX);
    let tick = due.max(after);
    let at = u128::from(tick - clock.first) * step;
    let wait = u64::try_from(at.saturating_sub(elapsed)).unwrap_or(u64::MAX);
    (tick, Duration::from_nanos(wait))
}

/// `WaitFrameEventX(kind, timeout in ms, list, flags, token)`: waits for
/// the next tick of `kind`, or sleeps the timeout and gives `S_FALSE`. A
/// tick already passed unclaimed ends the wait at once on the tick
/// before, unless `RAVANA_LATE_WAITS` is 1. A frame-origin wait that ended,
/// or timed out with the token-on-timeout flag, begins a frame and writes
/// its number to the token; while frame generation runs, that ends the
/// simulation its latency markers await (`crate::upscale::markers`), and
/// otherwise starts the frame's render submission for NVIDIA Reflex
/// (`crate::reflex`). The wait itself stays the frame's pacing: Reflex's
/// sleep, before the game's tick, never paces frames.
///
/// # Safety
///
/// `token` is null or room for a token.
pub unsafe extern "system" fn wait(
    _device: *mut c_void,
    kind: u32,
    timeout_ms: u32,
    _list: *const c_void,
    flags: u32,
    token: *mut u64,
) -> i32 {
    let (mut tick, mut wait) = next_tick(kind);
    let limit = Duration::from_millis(u64::from(timeout_ms));
    if !LATE_WAITS.on() && limit >= wait && tick > last(kind).load(Ordering::Relaxed) + 1 {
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
        let frame = crate::frame_begun();
        limits::frame(Instant::now(), frame_interval());
        if !token.is_null() {
            unsafe { token.write_unaligned(frame) };
        }
        crate::upscale::markers::game_submits();
        crate::reflex::submit_begins();
    }
    result
}

/// `GetFrameStatisticsX(token, kinds, count, statistics)`: none are kept.
///
/// # Safety
///
/// `count` is null or room for a count.
pub unsafe extern "system" fn statistics(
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
