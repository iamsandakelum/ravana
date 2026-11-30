//! The heartbeat's own thread. A present only counts itself, and the one
//! that ends a window of [`EVERY`] wakes the thread; the thread takes the
//! window's frames and logs the heartbeat below the game's threads, so no
//! present waits for a log line, a lock or a figure Windows is slow to give.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread::Thread;
use std::time::{Duration, Instant};

use ravana_sys::cpu::Priority;

/// Microseconds between two heartbeats.
const EVERY: u64 = 5_000_000;

/// [`Clock::due`] from the present that ends a window until the thread
/// takes it.
const TAKEN: u64 = u64::MAX;

/// The longest the thread sleeps without looking for a window: a wake that
/// a wait inside logging took is found again by then.
const RECHECK: Duration = Duration::from_secs(1);

/// The game's heartbeat, logged by `crate::queue`.
static HEARTBEAT: Heartbeat = Heartbeat::new(EVERY, crate::queue::log_heartbeat);

/// Counts a present; the one that ends a window wakes the heartbeat's
/// thread.
pub(crate) fn presented() {
    HEARTBEAT.present();
}

/// The frames between two heartbeats.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Window {
    /// Frames presented so far.
    pub(crate) frames: u64,
    /// Frames presented in the window.
    pub(crate) presented: u32,
    /// Frames a second over it.
    pub(crate) rate: f64,
    /// Microseconds the heartbeat before took on its thread.
    pub(crate) took: u64,
}

/// Frames presented, and when the next heartbeat is due in microseconds.
#[derive(Debug)]
struct Clock {
    /// Microseconds between two heartbeats.
    every: u64,
    /// Frames presented so far.
    frames: AtomicU64,
    /// When the next heartbeat is due: 0 before the first present.
    due: AtomicU64,
}

impl Clock {
    /// No frames yet, heartbeats `every` microseconds apart.
    const fn new(every: u64) -> Self {
        Self {
            every,
            frames: AtomicU64::new(0),
            due: AtomicU64::new(0),
        }
    }

    /// Counts a present at `now`; whether it ends the window, which one
    /// present alone does.
    fn present(&self, now: u64) -> bool {
        self.frames.fetch_add(1, Ordering::Relaxed);
        let due = self.due.load(Ordering::Relaxed);
        now >= due
            && self
                .due
                .compare_exchange(due, TAKEN, Ordering::AcqRel, Ordering::Relaxed)
                .is_ok()
    }

    /// The frames presented so far once a present has ended the window, the
    /// next heartbeat being due `every` after `now`; `None` when none has.
    fn take(&self, now: u64) -> Option<u64> {
        if self.due.load(Ordering::Acquire) != TAKEN {
            return None;
        }
        let frames = self.frames.load(Ordering::Relaxed);
        self.due
            .store(now.saturating_add(self.every), Ordering::Release);
        Some(frames)
    }
}

/// The thread's side: where the last window ended, and how long the last
/// heartbeat took.
#[derive(Debug, Default)]
struct Windows {
    /// Microseconds and frames at the end of the last window.
    last: Option<(u64, u64)>,
    /// Microseconds the last heartbeat took.
    took: u64,
}

impl Windows {
    /// The window ending at `now` with `frames` presented so far; `None`
    /// for the first, which only starts one.
    fn next(&mut self, now: u64, frames: u64) -> Option<Window> {
        let (since, before) = self.last.replace((now, frames))?;
        let presented = u32::try_from(frames.saturating_sub(before)).unwrap_or(u32::MAX);
        let seconds = Duration::from_micros(now.saturating_sub(since)).as_secs_f64();
        Some(Window {
            frames,
            presented,
            rate: if seconds > 0.0 {
                f64::from(presented) / seconds
            } else {
                0.0
            },
            took: self.took,
        })
    }
}

/// A heartbeat: the presents' clock, the windows of its thread, the thread
/// and what logs a window.
#[derive(Debug)]
struct Heartbeat {
    /// Frames presented and when the next heartbeat is due.
    clock: Clock,
    /// The windows, which only the heartbeat's thread takes.
    windows: Mutex<Windows>,
    /// The thread, started at the first present; `None` when Windows would
    /// not start one.
    thread: OnceLock<Option<Thread>>,
    /// Logs a window.
    log: fn(Window),
}

impl Heartbeat {
    /// A heartbeat every `every` microseconds that `log` logs.
    const fn new(every: u64, log: fn(Window)) -> Self {
        Self {
            clock: Clock::new(every),
            windows: Mutex::new(Windows {
                last: None,
                took: 0,
            }),
            thread: OnceLock::new(),
            log,
        }
    }

    /// Counts a present, and wakes the thread when it ends the window;
    /// without a thread, logs the heartbeat itself.
    fn present(&'static self) {
        if !self.clock.present(now()) {
            return;
        }
        match self.thread() {
            Some(thread) => thread.unpark(),
            None => self.beat(),
        }
    }

    /// The thread, started the first time.
    fn thread(&'static self) -> Option<&'static Thread> {
        self.thread
            .get_or_init(|| {
                std::thread::Builder::new()
                    .name(String::from("ravana heartbeat"))
                    .spawn(move || self.run())
                    .inspect_err(|error| {
                        tracing::warn!(
                            target: "d3d12",
                            %error,
                            "no heartbeat thread; presents log the heartbeat themselves"
                        );
                    })
                    .ok()
                    .map(|handle| handle.thread().clone())
            })
            .as_ref()
    }

    /// The thread's work, below the game's threads: a heartbeat each time a
    /// present wakes it, or [`RECHECK`] finds a window ended.
    fn run(&self) {
        if let Err(error) = ravana_sys::cpu::set_current_thread_priority(Priority::BelowNormal) {
            tracing::debug!(target: "d3d12", %error, "the heartbeat thread keeps its priority");
        }
        loop {
            std::thread::park_timeout(RECHECK);
            self.beat();
        }
    }

    /// Takes the window a present ended, if one did, and logs it.
    fn beat(&self) {
        let started = Instant::now();
        let at = now();
        let Some(frames) = self.clock.take(at) else {
            return;
        };
        let window = self.windows().next(at, frames);
        if let Some(window) = window {
            (self.log)(window);
        }
        self.windows().took = u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);
    }

    /// The windows, locked.
    fn windows(&self) -> MutexGuard<'_, Windows> {
        self.windows.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Microseconds since the first call.
fn now() -> u64 {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    u64::try_from(EPOCH.get_or_init(Instant::now).elapsed().as_micros()).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Mutex, PoisonError};
    use std::time::{Duration, Instant};

    use super::{Clock, Heartbeat, Window, Windows, now};

    /// Windows the slow test heartbeat logged.
    static SLOW_LOGGED: Mutex<Vec<Window>> = Mutex::new(Vec::new());

    /// Windows the test heartbeat that no present wakes logged.
    static UNWOKEN_LOGGED: Mutex<Vec<Window>> = Mutex::new(Vec::new());

    /// A heartbeat every 20 ms whose logging takes 300 ms.
    static SLOW: Heartbeat = Heartbeat::new(20_000, slow_log);

    /// A heartbeat every 20 ms whose thread no present wakes.
    static UNWOKEN: Heartbeat = Heartbeat::new(20_000, unwoken_log);

    /// Keeps `window` and takes 300 ms, as a log stuck on its file would.
    fn slow_log(window: Window) {
        keep(&SLOW_LOGGED, window);
        std::thread::sleep(Duration::from_millis(300));
    }

    /// Keeps `window`.
    fn unwoken_log(window: Window) {
        keep(&UNWOKEN_LOGGED, window);
    }

    /// Adds `window` to `list`.
    fn keep(list: &Mutex<Vec<Window>>, window: Window) {
        list.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(window);
    }

    /// The windows in `list`.
    fn kept(list: &Mutex<Vec<Window>>) -> Vec<Window> {
        list.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// The first present starts the first window; then one present a
    /// window ends it, once the thread has taken the one before.
    #[test]
    fn a_present_a_window_ends_it() {
        let clock = Clock::new(1000);
        assert!(clock.present(0));
        assert!(!clock.present(10), "not taken yet");
        assert_eq!(clock.take(20), Some(2));
        assert_eq!(clock.take(21), None, "a wake no present asked for");
        assert!(!clock.present(500));
        assert!(!clock.present(1019));
        assert!(clock.present(1020));
        assert!(!clock.present(5000), "one present a window");
        assert_eq!(clock.take(5001), Some(6));
        assert!(!clock.present(5002));
        assert!(clock.present(6001));
    }

    /// Of presents racing past the due time, exactly one ends the window.
    #[test]
    fn racing_presents_end_a_window_once() {
        let clock = Clock::new(1_000_000);
        let ended = AtomicU64::new(0);
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    for _ in 0..1000 {
                        if clock.present(7) {
                            ended.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                });
            }
        });
        assert_eq!(ended.load(Ordering::Relaxed), 1);
        assert_eq!(clock.take(8), Some(8000));
    }

    /// A window counts the frames since the last and their rate, and
    /// carries how long the heartbeat before it took.
    #[test]
    fn windows_count_frames_and_rate() {
        let mut windows = Windows::default();
        assert_eq!(windows.next(1_000_000, 1), None, "the first starts one");
        windows.took = 42;
        let window = windows.next(6_000_000, 151).unwrap();
        assert_eq!(
            (window.frames, window.presented, window.took),
            (151, 150, 42)
        );
        assert!((window.rate - 30.0).abs() < 1e-9, "{}", window.rate);
        let instant = windows.next(6_000_000, 160).unwrap();
        assert_eq!(instant.presented, 9);
        assert!(instant.rate.abs() < f64::EPSILON, "no time, no rate");
    }

    /// Presents keep their pace while the thread is held up logging, and
    /// the windows it logs count every frame and how long logging took.
    #[test]
    fn presents_never_wait_for_the_heartbeat() {
        let started = Instant::now();
        let mut longest = Duration::ZERO;
        let mut presents = 0_u64;
        while kept(&SLOW_LOGGED).len() < 3 && started.elapsed() < Duration::from_secs(20) {
            let present = Instant::now();
            SLOW.present();
            longest = longest.max(present.elapsed());
            presents += 1;
            std::thread::sleep(Duration::from_millis(2));
        }
        let logged = kept(&SLOW_LOGGED);
        assert!(logged.len() >= 3, "{logged:?}");
        assert!(longest < Duration::from_millis(150), "{longest:?}");
        let counted = |window: &Window| window.presented > 0 && window.frames <= presents;
        assert!(logged.iter().all(counted), "{logged:?}");
        let slow = |window: &Window| window.took >= 300_000;
        assert!(logged.iter().skip(1).all(slow), "{logged:?}");
    }

    /// A window whose wake was lost, taken by a wait inside logging, is
    /// still logged once the thread looks again.
    #[test]
    fn a_lost_wake_is_found_again() {
        assert!(UNWOKEN.thread().is_some());
        assert!(UNWOKEN.clock.present(now()));
        let started = Instant::now();
        while kept(&UNWOKEN_LOGGED).is_empty() && started.elapsed() < Duration::from_secs(10) {
            UNWOKEN.clock.present(now());
            std::thread::sleep(Duration::from_millis(5));
        }
        let logged = kept(&UNWOKEN_LOGGED);
        assert!(
            logged.first().is_some_and(|window| window.presented > 0),
            "{logged:?}"
        );
    }
}
