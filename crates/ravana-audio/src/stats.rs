//! What the audio hardware did for the game, one line every five seconds
//! while the game uses it. Each kind of call is counted and timed: how long
//! it kept the game's thread, and the longest gap between two, which shows
//! when the game's mixer fell behind. Waits the game had for a lock of
//! Ravana's are timed, XMA passes are timed, the XMA voices started and
//! the blocks the game read are counted, with the reads that left a ring
//! with nothing written, the XMA field writes a write of the game's met
//! and the enables and disables left for the decoding pass,
//! the DSP streams open are kept, and the first call
//! of each kind from a thread names the thread, its priority and its
//! processors. Nothing is logged per call.

use std::cell::Cell;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, Once, OnceLock, PoisonError, TryLockError};
use std::time::{Duration, Instant};

use ravana_core::stats::{Histogram, Summary};

/// Time between two lines.
const EVERY: Duration = Duration::from_secs(5);

/// A kind of call the game makes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    /// A command to the Opus decoder.
    Opus,
    /// A command to the coprocessor.
    Coprocessor,
    /// A block for the DSP.
    Dsp,
}

/// Calls of one kind.
#[derive(Debug)]
struct Calls {
    /// How long each took, in microseconds.
    times: Histogram,
    /// When the last came, in microseconds after [`clock`] began, plus one;
    /// zero when none came since the line before last.
    last: AtomicU64,
    /// The longest gap between two since the last line, in microseconds.
    gap: AtomicU64,
}

impl Calls {
    /// None yet.
    const fn new() -> Self {
        Self {
            times: Histogram::new(),
            last: AtomicU64::new(0),
            gap: AtomicU64::new(0),
        }
    }

    /// Notes a call coming at `now`.
    fn came(&self, now: Instant) {
        let at = micros(now.saturating_duration_since(clock())).saturating_add(1);
        let before = self.last.swap(at, Ordering::Relaxed);
        if before != 0 {
            self.gap
                .fetch_max(at.saturating_sub(before), Ordering::Relaxed);
        }
    }

    /// The calls since the last line and the longest gap between two; after
    /// a quiet stretch the next call starts afresh.
    fn take(&self) -> (Summary, u64) {
        let times = self.times.take();
        if times.count == 0 {
            self.last.store(0, Ordering::Relaxed);
        }
        (times, self.gap.swap(0, Ordering::Relaxed))
    }
}

/// The calls of each [`Kind`].
static CALLS: [Calls; 3] = [const { Calls::new() }; 3];

/// Waits the game had for a lock of Ravana's, in microseconds.
static WAITS: Histogram = Histogram::new();

/// XMA passes over every voice, in microseconds.
static PASSES: Histogram = Histogram::new();

/// Reads that left an XMA ring with no written block unread.
static RAN_DRY: AtomicU64 = AtomicU64::new(0);

/// XMA field writes that met a write of the game's to the same word and
/// kept it.
static FIELDS_KEPT: AtomicU64 = AtomicU64::new(0);

/// XMA voices started.
static VOICES_STARTED: AtomicU64 = AtomicU64::new(0);

/// XMA enables and disables left for the decoding pass, which held the
/// voice's slot.
static LEFT_FOR_PASS: AtomicU64 = AtomicU64::new(0);

/// XMA blocks the game read.
static BLOCKS: AtomicU64 = AtomicU64::new(0);

/// DSP streams open.
static STREAMS: AtomicU64 = AtomicU64::new(0);

thread_local! {
    /// The kinds of call this thread was named for.
    static NAMED: Cell<u8> = const { Cell::new(0) };
}

/// When the clock began.
fn clock() -> Instant {
    static BEGAN: OnceLock<Instant> = OnceLock::new();
    *BEGAN.get_or_init(Instant::now)
}

/// `duration` in microseconds.
fn micros(duration: Duration) -> u64 {
    u64::try_from(duration.as_micros()).unwrap_or(u64::MAX)
}

/// `micros` as milliseconds with a tenth, for the line.
fn ms(micros: u64) -> String {
    format!("{}.{}", micros / 1000, micros % 1000 / 100)
}

/// Times a call from [`time`] until it is dropped.
#[derive(Debug)]
pub(crate) struct Timing {
    /// Its kind.
    kind: Kind,
    /// When it began.
    started: Instant,
}

impl Drop for Timing {
    /// Adds the call's time.
    fn drop(&mut self) {
        CALLS[self.kind as usize].times.since(self.started);
    }
}

/// Times a call of `kind` the game makes now.
#[must_use]
pub(crate) fn time(kind: Kind) -> Timing {
    start_reports();
    name_thread(kind);
    let started = Instant::now();
    CALLS[kind as usize].came(started);
    Timing { kind, started }
}

/// Names the calling thread the first time it makes a call of `kind`.
fn name_thread(kind: Kind) {
    let bit = 1_u8 << (kind as u8);
    if NAMED.get() & bit != 0 {
        return;
    }
    NAMED.set(NAMED.get() | bit);
    let thread = ravana_sys::cpu::current_thread();
    tracing::info!(
        target: "audio",
        ?kind,
        thread = thread.id,
        priority = thread.priority,
        processors = format_args!("{:#x}", thread.processors),
        "a game thread calls the audio hardware"
    );
}

/// Locks `mutex` for the game, timing the wait when another thread holds
/// it.
pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    match mutex.try_lock() {
        Ok(guard) => guard,
        Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
        Err(TryLockError::WouldBlock) => {
            let started = Instant::now();
            let guard = mutex.lock().unwrap_or_else(PoisonError::into_inner);
            WAITS.since(started);
            guard
        }
    }
}

/// Times an XMA pass that began at `started`.
pub(crate) fn passed(started: Instant) {
    PASSES.since(started);
}

/// Counts a read that left an XMA ring with no written block unread.
pub(crate) fn ran_dry() {
    RAN_DRY.fetch_add(1, Ordering::Relaxed);
}

/// Counts an XMA field write that met a write of the game's and kept it.
pub(crate) fn field_kept() {
    FIELDS_KEPT.fetch_add(1, Ordering::Relaxed);
}

/// Counts an XMA voice started.
pub(crate) fn voice_started() {
    VOICES_STARTED.fetch_add(1, Ordering::Relaxed);
}

/// Counts an XMA enable or disable left for the decoding pass.
pub(crate) fn left_for_pass() {
    LEFT_FOR_PASS.fetch_add(1, Ordering::Relaxed);
}

/// Counts `blocks` XMA blocks the game read.
pub(crate) fn blocks_read(blocks: u32) {
    BLOCKS.fetch_add(u64::from(blocks), Ordering::Relaxed);
}

/// Counts a DSP stream opened, or closed when not `open`.
pub(crate) fn dsp_stream(open: bool) {
    if open {
        STREAMS.fetch_add(1, Ordering::Relaxed);
    } else {
        let _ = STREAMS.try_update(Ordering::Relaxed, Ordering::Relaxed, |streams| {
            Some(streams.saturating_sub(1))
        });
    }
}

/// Starts the thread that writes the lines, the first time.
fn start_reports() {
    static STARTED: Once = Once::new();
    STARTED.call_once(|| {
        let spawned = std::thread::Builder::new()
            .name(String::from("ravana audio report"))
            .spawn(|| {
                loop {
                    std::thread::sleep(EVERY);
                    report();
                }
            });
        if let Err(error) = spawned {
            tracing::warn!(target: "audio", %error, "no thread for the audio report");
        }
    });
}

/// Writes the line for the last stretch, if the game used the hardware.
fn report() {
    let [(opus, opus_gap), (commands, command_gap), (dsp, dsp_gap)] =
        CALLS.each_ref().map(Calls::take);
    let passes = PASSES.take();
    let waits = WAITS.take();
    let ran_dry = RAN_DRY.swap(0, Ordering::Relaxed);
    let kept = FIELDS_KEPT.swap(0, Ordering::Relaxed);
    let started = VOICES_STARTED.swap(0, Ordering::Relaxed);
    let left = LEFT_FOR_PASS.swap(0, Ordering::Relaxed);
    let blocks = BLOCKS.swap(0, Ordering::Relaxed);
    if opus.count + commands.count + dsp.count + passes.count == 0 {
        return;
    }
    tracing::info!(
        target: "audio",
        opus = opus.count,
        opus_us_p50 = opus.p50,
        opus_us_p99 = opus.p99,
        opus_us_max = opus.largest,
        opus_gap_ms = ms(opus_gap),
        commands = commands.count,
        command_us_max = commands.largest,
        command_gap_ms = ms(command_gap),
        dsp = dsp.count,
        dsp_us_max = dsp.largest,
        dsp_gap_ms = ms(dsp_gap),
        dsp_streams = STREAMS.load(Ordering::Relaxed),
        xma_voices = crate::xma::enabled(),
        xma_started = started,
        xma_left_for_pass = left,
        xma_blocks = blocks,
        xma_passes = passes.count,
        xma_pass_us_p99 = passes.p99,
        xma_pass_us_max = passes.largest,
        xma_ran_dry = ran_dry,
        xma_kept = kept,
        waits = waits.count,
        wait_us_max = waits.largest,
        "audio work done"
    );
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::mpsc::channel;
    use std::time::Duration;

    use super::{CALLS, Calls, Kind, WAITS, clock, lock, ms, time};

    /// A call is timed until its timing is dropped.
    #[test]
    fn times_calls() {
        let timing = time(Kind::Dsp);
        std::thread::sleep(Duration::from_millis(2));
        drop(timing);
        let (times, _) = CALLS[Kind::Dsp as usize].take();
        assert!(times.count >= 1);
        assert!(times.largest >= 2000);
    }

    /// A lock another thread holds is waited for, and the wait counted.
    #[test]
    fn times_waits() {
        let mutex = Mutex::new(0);
        drop(lock(&mutex));
        let held = lock(&mutex);
        let (ready, waiting) = channel();
        std::thread::scope(|scope| {
            let waiter = scope.spawn(|| {
                ready.send(()).unwrap();
                *lock(&mutex) + 1
            });
            waiting.recv().unwrap();
            std::thread::sleep(Duration::from_millis(50));
            drop(held);
            assert_eq!(waiter.join().unwrap(), 1);
        });
        let waits = WAITS.take();
        assert!(waits.count >= 1);
        assert!(waits.largest >= 10_000);
    }

    /// Gaps between calls are kept until a line takes them, and a quiet
    /// stretch does not count as one.
    #[test]
    fn gaps() {
        let calls = Calls::new();
        let start = clock() + Duration::from_secs(1);
        calls.came(start);
        calls.came(start + Duration::from_millis(30));
        calls.came(start + Duration::from_millis(35));
        calls.times.add(7);
        let (times, gap) = calls.take();
        assert_eq!((times.count, gap), (1, 30_000));
        let (times, gap) = calls.take();
        assert_eq!((times.count, gap), (0, 0));
        calls.came(start + Duration::from_secs(20));
        assert_eq!(calls.take().1, 0);
    }

    /// Milliseconds keep a tenth.
    #[test]
    fn milliseconds() {
        assert_eq!(ms(21_333), "21.3");
        assert_eq!(ms(999), "0.9");
        assert_eq!(ms(0), "0.0");
    }
}
