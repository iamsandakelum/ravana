//! What the game process tells the launcher's panel four times a second:
//! frames shown and their times, bytes sent to the card, the card's memory
//! and the pipelines built and waiting. Kept in relaxed atomics, so the
//! threads that count never wait.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

/// Frame time buckets a tenth of a millisecond wide, each around its
/// whole tenth, below 100 ms.
const FINE: usize = 1000;

/// Frame time buckets ten milliseconds wide, each around its whole ten
/// milliseconds, from 100 ms to 2 s.
const COARSE: usize = 190;

/// Frame time buckets: fine, coarse, and one for longer frames.
pub const BUCKETS: usize = FINE + COARSE + 1;

/// Microseconds in a fine bucket.
const FINE_MICROS: u64 = 100;

/// Microseconds in a coarse bucket.
const COARSE_MICROS: u64 = 10_000;

/// The middle of the first coarse bucket, in microseconds.
const COARSE_FROM: u64 = 100_000;

/// What the last bucket stands for, in microseconds.
const LONGEST_FROM: u64 = 2_000_000;

/// Frames shown so far.
static FRAMES: AtomicU64 = AtomicU64::new(0);

/// The longest time between two frames since it was last read, in
/// microseconds.
static LONGEST: AtomicU64 = AtomicU64::new(0);

/// Times between frames since they were last read, by bucket.
static TIMES: [AtomicU32; BUCKETS] = [const { AtomicU32::new(0) }; BUCKETS];

/// Bytes sent to the card so far.
static UPLOADED: AtomicU64 = AtomicU64::new(0);

/// Pipelines built so far.
static BUILT: AtomicU64 = AtomicU64::new(0);

/// Pipelines waiting to be built.
static QUEUED: AtomicU64 = AtomicU64::new(0);

/// Tells the card's memory in use and its budget, in bytes.
type CardMemory = fn() -> Option<(u64, u64)>;

/// What tells the card's memory, once given.
static CARD: OnceLock<CardMemory> = OnceLock::new();

/// Counts a frame shown, `gap` microseconds after the one before; `None`
/// for the first.
pub fn presented(gap: Option<u32>) {
    FRAMES.fetch_add(1, Ordering::Relaxed);
    if let Some(gap) = gap {
        let micros = u64::from(gap);
        if let Some(count) = TIMES.get(bucket(micros)) {
            count.fetch_add(1, Ordering::Relaxed);
        }
        LONGEST.fetch_max(micros, Ordering::Relaxed);
    }
}

/// Counts `bytes` more sent to the card.
pub fn uploaded(bytes: u64) {
    UPLOADED.fetch_add(bytes, Ordering::Relaxed);
}

/// Notes the pipelines built so far and those waiting.
pub fn pipelines(built: u64, queued: u64) {
    BUILT.store(built, Ordering::Relaxed);
    QUEUED.store(queued, Ordering::Relaxed);
}

/// Has `provider` tell the card's memory in use and its budget, in bytes,
/// when asked about once a second. Only the first provider counts.
pub fn card_from(provider: CardMemory) {
    let _ = CARD.set(provider);
}

/// The bucket of a time between frames of `micros` microseconds: the
/// nearest tenth of a millisecond below 100 ms, the nearest ten
/// milliseconds below 2 s, else the last.
pub fn bucket(micros: u64) -> usize {
    let fine = micros.saturating_add(FINE_MICROS / 2) / FINE_MICROS;
    let index = if fine < FINE as u64 {
        fine
    } else {
        let coarse = micros
            .saturating_add(COARSE_MICROS / 2)
            .saturating_sub(COARSE_FROM)
            / COARSE_MICROS;
        (FINE as u64).saturating_add(coarse)
    };
    usize::try_from(index).map_or(BUCKETS - 1, |index| index.min(BUCKETS - 1))
}

/// The time between frames bucket `index` stands for, in microseconds.
pub fn bucket_micros(index: usize) -> u64 {
    let index = index as u64;
    if index < FINE as u64 {
        index * FINE_MICROS
    } else if index < (FINE + COARSE) as u64 {
        COARSE_FROM + (index - FINE as u64) * COARSE_MICROS
    } else {
        LONGEST_FROM
    }
}

/// The vitals as read: totals so far, and the frames since the last read.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct Reading {
    /// Frames shown so far.
    pub(crate) frames: u64,
    /// The longest time between frames since the last read, in
    /// microseconds.
    pub(crate) longest: u64,
    /// Bytes sent to the card so far.
    pub(crate) uploaded: u64,
    /// Pipelines built so far.
    pub(crate) built: u64,
    /// Pipelines waiting.
    pub(crate) queued: u64,
    /// Times between frames since the last read: bucket and count.
    pub(crate) times: Vec<(u16, u32)>,
}

/// Reads the vitals, emptying the frame times; one reader at a time.
pub(crate) fn read() -> Reading {
    let times = TIMES
        .iter()
        .enumerate()
        .filter_map(|(index, count)| {
            let count = count.swap(0, Ordering::Relaxed);
            (count > 0).then(|| (u16::try_from(index).unwrap_or(u16::MAX), count))
        })
        .collect();
    Reading {
        frames: FRAMES.load(Ordering::Relaxed),
        longest: LONGEST.swap(0, Ordering::Relaxed),
        uploaded: UPLOADED.load(Ordering::Relaxed),
        built: BUILT.load(Ordering::Relaxed),
        queued: QUEUED.load(Ordering::Relaxed),
        times,
    }
}

/// The card's memory in use and its budget, in bytes, when a provider
/// tells them.
pub(crate) fn card() -> Option<(u64, u64)> {
    CARD.get().and_then(|provider| provider())
}

#[cfg(test)]
mod tests {
    use super::{BUCKETS, bucket, bucket_micros, pipelines, presented, read, uploaded};

    /// Times fall in buckets a tenth of a millisecond wide below 100 ms,
    /// ten milliseconds wide to 2 s, and one beyond; each bucket stands for
    /// the time it is around.
    #[test]
    fn buckets() {
        assert_eq!(bucket(0), 0);
        assert_eq!(bucket(33_333), 333);
        assert_eq!(bucket(16_667), 167);
        assert_eq!(bucket(99_949), 999);
        assert_eq!(bucket(99_950), 1000);
        assert_eq!(bucket(104_999), 1000);
        assert_eq!(bucket(1_994_999), 1189);
        assert_eq!(bucket(1_995_000), BUCKETS - 1);
        assert_eq!(bucket(u64::MAX), BUCKETS - 1);
        assert_eq!(bucket_micros(333), 33_300);
        assert_eq!(bucket_micros(1000), 100_000);
        assert_eq!(bucket_micros(BUCKETS - 1), 2_000_000);
        for index in 0..BUCKETS {
            assert_eq!(bucket(bucket_micros(index)), index);
        }
    }

    /// A read takes the frame times since the last and the longest of
    /// them, and keeps the totals.
    #[test]
    fn reads_and_empties() {
        let before = read();
        presented(None);
        presented(Some(33_300));
        presented(Some(33_340));
        presented(Some(500_000));
        uploaded(1 << 20);
        pipelines(10, 5);
        let reading = read();
        assert_eq!(reading.frames, before.frames + 4);
        assert_eq!(reading.longest, 500_000);
        assert_eq!(reading.times, vec![(333, 2), (1040, 1)]);
        assert_eq!(reading.uploaded, before.uploaded + (1 << 20));
        assert_eq!((reading.built, reading.queued), (10, 5));
        let again = read();
        assert_eq!(again.times, Vec::<(u16, u32)>::new());
        assert_eq!(again.longest, 0);
    }
}
