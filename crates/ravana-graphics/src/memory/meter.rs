//! The first-show meter: how long what the title asked for waits before
//! the card first shows it. A request is noted once, under a key of the
//! asker's own (the memory model's card sides, and the texture queue when
//! it comes), and its first show ends the wait; the meter keeps the waits
//! that ended since its last reading, and tells how many still wait, the
//! middle and the 99th hundredth of the ended waits, and the oldest wait.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// The most ended waits kept between readings.
const MOST_ENDED: usize = 1 << 16;

/// A meter: the requests waiting and the waits that ended since its last
/// reading.
#[derive(Debug, Default)]
pub struct Meter {
    /// The keys waiting, and since when.
    waiting: HashMap<u64, Instant>,
    /// The waits that ended since the last reading.
    ended: Vec<Duration>,
}

/// What one reading of a meter tells.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Reading {
    /// How many requests still wait.
    pub waiting: usize,
    /// How many waits ended since the last reading.
    pub ended: usize,
    /// The middle ended wait.
    pub middle: Duration,
    /// The ended wait 99 in 100 ended waits were at most.
    pub high: Duration,
    /// The oldest wait still going.
    pub oldest: Duration,
}

/// The wait at the `share` hundredths of `sorted`, by nearest rank.
fn rank(sorted: &[Duration], share: usize) -> Duration {
    if sorted.is_empty() {
        return Duration::ZERO;
    }
    let place = (sorted.len() * share).div_ceil(100).max(1) - 1;
    sorted.get(place).copied().unwrap_or_default()
}

impl Meter {
    /// Notes a request for `key` at `now`, unless it waits already.
    pub fn requested(&mut self, key: u64, now: Instant) {
        self.waiting.entry(key).or_insert(now);
    }

    /// Ends the wait of `key` at `now`, the first time it is shown;
    /// nothing for a key that does not wait. Past 65,536 ended waits
    /// between readings the rest are not kept.
    pub fn shown(&mut self, key: u64, now: Instant) {
        if let Some(since) = self.waiting.remove(&key)
            && self.ended.len() < MOST_ENDED
        {
            self.ended.push(now.saturating_duration_since(since));
        }
    }

    /// Forgets `key`: what it asked for will not be shown.
    pub fn forget(&mut self, key: u64) {
        self.waiting.remove(&key);
    }

    /// The reading at `now`; the ended waits are cleared.
    pub fn read(&mut self, now: Instant) -> Reading {
        let mut ended = std::mem::take(&mut self.ended);
        ended.sort_unstable();
        let oldest = self
            .waiting
            .values()
            .map(|&since| now.saturating_duration_since(since))
            .max()
            .unwrap_or_default();
        Reading {
            waiting: self.waiting.len(),
            ended: ended.len(),
            middle: rank(&ended, 50),
            high: rank(&ended, 99),
            oldest,
        }
    }
}

impl Reading {
    /// The reading as the card-memory line carries it.
    pub fn line(&self) -> String {
        format!(
            "first show: {} waiting, {} shown, p50 {} ms, p99 {} ms, oldest wait {:.1} s",
            self.waiting,
            self.ended,
            self.middle.as_millis(),
            self.high.as_millis(),
            self.oldest.as_secs_f64()
        )
    }
}

/// The process's meter.
static METER: LazyLock<Mutex<Meter>> = LazyLock::new(|| Mutex::new(Meter::default()));

/// The process's meter, locked.
fn meter() -> MutexGuard<'static, Meter> {
    METER.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Notes a request for `key` now, unless it waits already.
pub fn requested(key: u64) {
    meter().requested(key, Instant::now());
}

/// Ends the wait of `key` now, the first time it is shown.
pub fn shown(key: u64) {
    meter().shown(key, Instant::now());
}

/// Forgets `key`: what it asked for will not be shown.
pub fn forget(key: u64) {
    meter().forget(key);
}

/// The process meter's reading now; its ended waits are cleared.
pub fn read() -> Reading {
    meter().read(Instant::now())
}
