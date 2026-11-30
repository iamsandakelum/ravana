//! The frames the game shows, as the relay's ticks tell them: rates and
//! times over the last few seconds, how on time each second was, and the
//! whole run's spread.

use std::collections::VecDeque;
use std::time::Duration;

use ravana_core::panel::Tone;
use ravana_core::vitals::{BUCKETS, bucket_micros};

/// The span the live rates are measured over.
const WINDOW: Duration = Duration::from_secs(5);

/// The game's frame interval until it sets one, in microseconds.
const THIRTY: u64 = 33_333;

/// How many times the frame interval a late, a later and a stalled frame
/// take, in tenths.
const LATE: [u64; 3] = [11, 15, 30];

/// The share of a stretch's frames, in hundredths, that may be late before
/// the stretch counts as late.
const LATE_SHARE: u64 = 1;

/// One tick's frames, in the live window.
#[derive(Debug, Clone)]
struct Slice {
    /// When it came, in the run's time.
    at: Duration,
    /// The time since the tick before.
    span: Duration,
    /// Frames shown since the tick before.
    frames: u64,
    /// The times between them: bucket and count.
    times: Vec<(u16, u32)>,
}

/// The frames of one second of the game's run.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Second {
    /// Whether a tick told of it.
    heard: bool,
    /// Frames shown.
    frames: u64,
    /// Frames later than each of [`LATE`]'s multiples of the interval.
    late: [u64; 3],
}

/// How on time the frames of a stretch of the run were.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Pace {
    /// Nothing is known of it.
    Unknown,
    /// On time.
    OnTime,
    /// Some frames came up to half an interval late.
    Late,
    /// Some frames came up to three intervals late.
    Later,
    /// Some frames came later still, or none came.
    Stalled,
}

impl Pace {
    /// The glyph of a stretch of this pace on the frames row.
    pub(crate) const fn glyph(self) -> char {
        match self {
            Self::Unknown => '·',
            Self::OnTime => '─',
            Self::Late => '┴',
            Self::Later => '┸',
            Self::Stalled => '╂',
        }
    }

    /// Its tone.
    pub(crate) const fn tone(self) -> Tone {
        match self {
            Self::Unknown | Self::OnTime => Tone::Quiet,
            Self::Late | Self::Later => Tone::Warning,
            Self::Stalled => Tone::Failed,
        }
    }
}

/// The frames the game has shown.
#[derive(Debug)]
pub(crate) struct Frames {
    /// The game's frame interval, in microseconds.
    target: u64,
    /// Frames shown so far.
    total: u64,
    /// When the game started, in the run's time.
    started: Duration,
    /// When the first frame was seen.
    first: Option<Duration>,
    /// When the last new frame was seen.
    last: Option<Duration>,
    /// When the last tick came.
    ticked: Option<Duration>,
    /// The ticks of the last [`WINDOW`].
    window: VecDeque<Slice>,
    /// Their times by bucket.
    window_times: Vec<u64>,
    /// The whole run's times by bucket.
    run_times: Vec<u64>,
    /// Each second since the game started.
    seconds: Vec<Second>,
    /// Since when the game's window can't be seen, while it can't.
    hidden_since: Option<Duration>,
    /// How long the window could not be seen before, after the first frame.
    hidden_for: Duration,
}

impl Default for Frames {
    /// No frames yet, at 30 a second.
    fn default() -> Self {
        Self {
            target: THIRTY,
            total: 0,
            started: Duration::ZERO,
            first: None,
            last: None,
            ticked: None,
            window: VecDeque::new(),
            window_times: vec![0; BUCKETS],
            run_times: vec![0; BUCKETS],
            seconds: Vec::new(),
            hidden_since: None,
            hidden_for: Duration::ZERO,
        }
    }
}

/// `value` as a float.
#[expect(
    clippy::cast_precision_loss,
    reason = "counts and times are shown rounded"
)]
pub(crate) const fn real(value: u64) -> f64 {
    value as f64
}

/// The time below which `share` of `times` lie, in microseconds.
fn quantile(times: &[u64], share: f64) -> Option<u64> {
    let count: u64 = times.iter().sum();
    if count == 0 {
        return None;
    }
    let wanted = (real(count) * share).ceil().max(1.0);
    let mut seen = 0;
    times.iter().enumerate().find_map(|(bucket, &in_bucket)| {
        seen += in_bucket;
        (real(seen) >= wanted).then(|| bucket_micros(bucket))
    })
}

/// The pace of a stretch with `frames` frames, `late` of them late.
const fn pace(frames: u64, late: [u64; 3]) -> Pace {
    if frames == 0 || late[2] * 100 > frames * LATE_SHARE {
        Pace::Stalled
    } else if late[1] * 100 > frames * LATE_SHARE {
        Pace::Later
    } else if late[0] * 100 > frames * LATE_SHARE {
        Pace::Late
    } else {
        Pace::OnTime
    }
}

impl Frames {
    /// Notes that the game started at `started`, in the run's time.
    pub(crate) fn start(&mut self, started: Duration) {
        self.started = started;
    }

    /// Takes the game's frame interval, `interval` microseconds.
    pub(crate) fn interval(&mut self, interval: u64) {
        if interval > 0 {
            self.target = interval;
        }
    }

    /// The game's frame rate.
    pub(crate) fn target_rate(&self) -> f64 {
        1e6 / real(self.target)
    }

    /// Notes at `at` that the game's window can't be seen, when `hidden`,
    /// or can again: it shows no frames meanwhile, which is no stall, so a
    /// stall is timed again from when it can be seen.
    pub(crate) fn hide(&mut self, hidden: bool, at: Duration) {
        if hidden {
            self.hidden_since.get_or_insert(at);
            return;
        }
        if let Some(since) = self.hidden_since.take()
            && let Some(first) = self.first
        {
            self.hidden_for += at.saturating_sub(since.max(first));
        }
        if self.last.is_some() {
            self.last = Some(at);
        }
    }

    /// Whether the game's window can't be seen.
    pub(crate) const fn hidden(&self) -> bool {
        self.hidden_since.is_some()
    }

    /// How long the window could not be seen after the first frame, up to
    /// the last tick.
    fn hidden_time(&self) -> Duration {
        let Some(first) = self.first else {
            return Duration::ZERO;
        };
        let ongoing = match (self.hidden_since, self.ticked) {
            (Some(since), Some(ticked)) => ticked.saturating_sub(since.max(first)),
            _ => Duration::ZERO,
        };
        self.hidden_for + ongoing
    }

    /// Takes a tick at `at`: `frames` shown so far and the `times` between
    /// those since the tick before. A tick without frames while the window
    /// can't be seen tells nothing of the pace.
    pub(crate) fn tick(&mut self, at: Duration, frames: u64, times: &[(u16, u32)]) {
        let new = frames.saturating_sub(self.total);
        if new == 0 && self.hidden() {
            self.ticked = Some(at);
            return;
        }
        let span = self
            .ticked
            .map_or(Duration::ZERO, |ticked| at.saturating_sub(ticked));
        self.ticked = Some(at);
        self.total = self.total.max(frames);
        if new > 0 {
            self.last = Some(at);
            self.first.get_or_insert(at);
        }
        let mut late = [0; 3];
        for &(bucket, count) in times {
            let index = usize::from(bucket);
            if let (Some(window), Some(run)) = (
                self.window_times.get_mut(index),
                self.run_times.get_mut(index),
            ) {
                *window += u64::from(count);
                *run += u64::from(count);
            }
            let micros = bucket_micros(index);
            for (slot, tenths) in late.iter_mut().zip(LATE) {
                if micros * 10 > self.target * tenths {
                    *slot += u64::from(count);
                }
            }
        }
        self.window.push_back(Slice {
            at,
            span,
            frames: new,
            times: times.to_vec(),
        });
        while self
            .window
            .front()
            .is_some_and(|slice| at.saturating_sub(slice.at) >= WINDOW)
        {
            if let Some(gone) = self.window.pop_front() {
                for (bucket, count) in gone.times {
                    if let Some(window) = self.window_times.get_mut(usize::from(bucket)) {
                        *window = window.saturating_sub(u64::from(count));
                    }
                }
            }
        }
        let second = usize::try_from(at.saturating_sub(self.started).as_secs()).unwrap_or(0);
        if self.seconds.len() <= second {
            self.seconds.resize(second + 1, Second::default());
        }
        if let Some(entry) = self.seconds.get_mut(second) {
            entry.heard = true;
            entry.frames += new;
            for (slot, count) in entry.late.iter_mut().zip(late) {
                *slot += count;
            }
        }
    }

    /// Frames shown so far.
    #[cfg(test)]
    pub(crate) const fn total(&self) -> u64 {
        self.total
    }

    /// When the first frame was seen.
    pub(crate) const fn first(&self) -> Option<Duration> {
        self.first
    }

    /// When the last new frame was seen.
    pub(crate) const fn last(&self) -> Option<Duration> {
        self.last
    }

    /// Frames a second over the last few seconds.
    pub(crate) fn rate(&self) -> Option<f64> {
        let span: Duration = self.window.iter().map(|slice| slice.span).sum();
        let frames: u64 = self.window.iter().map(|slice| slice.frames).sum();
        (span > Duration::ZERO && self.first.is_some()).then(|| real(frames) / span.as_secs_f64())
    }

    /// The median time between frames over the last few seconds, in
    /// milliseconds.
    pub(crate) fn frame_time(&self) -> Option<f64> {
        quantile(&self.window_times, 0.5).map(|micros| real(micros) / 1000.0)
    }

    /// The 1% low frame rate over the last few seconds: the rate of the
    /// slowest one in a hundred frames.
    pub(crate) fn low(&self) -> Option<f64> {
        quantile(&self.window_times, 0.99).map(|micros| 1e6 / real(micros.max(1)))
    }

    /// Whether the last few seconds kept to the game's frame rate.
    pub(crate) fn on_time(&self) -> bool {
        let target = self.target_rate();
        self.rate().is_some_and(|rate| rate >= target * 0.95)
            && self.low().is_some_and(|low| low * 1.2 >= target)
    }

    /// The whole run's average frame rate, from the first frame to the
    /// last tick, less the time the window could not be seen.
    pub(crate) fn average(&self) -> Option<f64> {
        let span = self.shown_for().as_secs_f64();
        (span > 0.0).then(|| real(self.total.saturating_sub(1)) / span)
    }

    /// The whole run's 1% low frame rate.
    pub(crate) fn run_low(&self) -> Option<f64> {
        quantile(&self.run_times, 0.99).map(|micros| 1e6 / real(micros.max(1)))
    }

    /// How long frames were shown for: from the first to the last tick,
    /// less the time the window could not be seen.
    pub(crate) fn shown_for(&self) -> Duration {
        match (self.first, self.ticked) {
            (Some(first), Some(ticked)) => ticked
                .saturating_sub(first)
                .saturating_sub(self.hidden_time()),
            _ => Duration::ZERO,
        }
    }

    /// The index of the second the first frame came in.
    fn first_second(&self) -> Option<usize> {
        let first = self.first?;
        usize::try_from(first.saturating_sub(self.started).as_secs()).ok()
    }

    /// The pace of the seconds from `from` up to `to`, not counting `to`.
    fn stretch(&self, from: usize, to: usize) -> Pace {
        let Some(first) = self.first_second() else {
            return Pace::Unknown;
        };
        let heard: Vec<&Second> = self
            .seconds
            .get(from.max(first)..to.min(self.seconds.len()))
            .unwrap_or_default()
            .iter()
            .filter(|second| second.heard)
            .collect();
        if to <= first || heard.is_empty() {
            return Pace::Unknown;
        }
        let frames = heard.iter().map(|second| second.frames).sum();
        let mut late = [0; 3];
        for second in &heard {
            for (slot, count) in late.iter_mut().zip(second.late) {
                *slot += count;
            }
        }
        pace(frames, late)
    }

    /// The pace of each of the last `cells` seconds up to `now`, oldest
    /// first.
    pub(crate) fn trace(&self, cells: usize, now: Duration) -> Vec<Pace> {
        let current = usize::try_from(now.saturating_sub(self.started).as_secs()).unwrap_or(0);
        (0..cells)
            .map(|cell| {
                let back = cells - 1 - cell;
                current
                    .checked_sub(back)
                    .map_or(Pace::Unknown, |second| self.stretch(second, second + 1))
            })
            .collect()
    }

    /// The pace of the whole run in `cells` equal stretches, oldest first.
    pub(crate) fn run_trace(&self, cells: usize) -> Vec<Pace> {
        let Some(first) = self.first_second() else {
            return vec![Pace::Unknown; cells];
        };
        let length = self.seconds.len().saturating_sub(first).max(1);
        (0..cells)
            .map(|cell| {
                let from = first + cell * length / cells.max(1);
                let to = (first + (cell + 1) * length / cells.max(1)).max(from + 1);
                self.stretch(from, to)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use ravana_core::vitals::bucket;

    use super::{Frames, Pace};

    /// `count` frames `micros` apart, as a tick's times.
    fn times(count: u32, micros: u64) -> Vec<(u16, u32)> {
        vec![(u16::try_from(bucket(micros)).unwrap(), count)]
    }

    /// Frames at 30 a second for `seconds`, from `from`, ticking four times
    /// a second; one frame of `hitch` microseconds in the second `at`.
    fn play(frames: &mut Frames, from: u64, seconds: u64, hitch: Option<(u64, u64)>) {
        let mut total = frames.total();
        for quarter in 0..seconds * 4 {
            let at = Duration::from_millis(from * 1000 + quarter * 250 + 250);
            let second = from + quarter / 4;
            let mut tick = times(7, 33_333);
            total += 7;
            if let Some((when, micros)) = hitch
                && when == second
                && quarter % 4 == 0
            {
                tick.push((u16::try_from(bucket(micros)).unwrap(), 1));
                total += 1;
            }
            frames.tick(at, total, &tick);
        }
    }

    /// Rates, times and the 1% low come from the last few seconds.
    #[test]
    fn measures_the_last_seconds() {
        let mut frames = Frames::default();
        play(&mut frames, 0, 10, None);
        let rate = frames.rate().unwrap();
        assert!((27.0..=29.0).contains(&rate), "{rate}");
        assert!((frames.frame_time().unwrap() - 33.3).abs() < 0.01);
        assert!((frames.low().unwrap() - 30.03).abs() < 0.01);
        let total = frames.total() + 3;
        frames.tick(Duration::from_millis(10_250), total, &times(3, 910_000));
        assert!(frames.low().unwrap() < 2.0);
        assert!(!frames.on_time());
    }

    /// Each second is on time, late or stalled; seconds before the first
    /// frame are unknown, and a second without frames is stalled.
    #[test]
    fn traces_seconds() {
        let mut frames = Frames::default();
        frames.start(Duration::ZERO);
        frames.tick(Duration::from_millis(500), 0, &[]);
        play(&mut frames, 1, 3, Some((2, 60_000)));
        frames.tick(Duration::from_millis(5_100), frames.total(), &[]);
        frames.tick(Duration::from_millis(5_600), frames.total(), &[]);
        let trace = frames.trace(7, Duration::from_millis(5_700));
        assert_eq!(
            trace,
            [
                Pace::Unknown,
                Pace::Unknown,
                Pace::OnTime,
                Pace::Later,
                Pace::OnTime,
                Pace::OnTime,
                Pace::Stalled
            ]
        );
    }

    /// The run's trace spreads the whole run over its cells, a stretch late
    /// only when more than one frame in a hundred was.
    #[test]
    fn traces_the_run() {
        let mut frames = Frames::default();
        play(&mut frames, 0, 40, Some((5, 500_000)));
        play(&mut frames, 40, 40, None);
        let trace = frames.run_trace(4);
        assert_eq!(trace.len(), 4);
        assert_eq!(trace[0], Pace::OnTime);
        assert!(trace.iter().all(|pace| *pace == Pace::OnTime));
        let average = frames.average().unwrap();
        assert!((27.0..=29.0).contains(&average), "{average}");
        assert!(frames.run_low().unwrap() > 25.0);
    }
}
