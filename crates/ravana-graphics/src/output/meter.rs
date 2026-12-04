//! The frame meter (spec 03 3.16, spec 04 3.11.7). Each present is counted
//! with the milliseconds since the one before. Once a second has passed
//! the meter speaks: a line of the frame times, a line of the frame rate
//! with what the frames cost, then the line each other part of the
//! runtime gives for the second, with its longer line every five seconds;
//! and the window's caption follows the frame rate. The lines keep the
//! words the measuring harness reads, so both builds' runs read alike.

use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use super::caption;

/// Room kept for a second's intervals.
const ROOM: usize = 512;

/// How long the meter waits at least between its lines.
const SECOND: Duration = Duration::from_secs(1);

/// How many of its seconds pass between the longer lines.
const LONG_EVERY: u64 = 5;

/// Milliseconds above which a frame is counted as slow.
const SLOW: f64 = 50.0;

/// Milliseconds above which a frame is counted as very slow.
const VERY_SLOW: f64 = 100.0;

/// What the frame-rate line gives per frame besides the rate: figures
/// other parts of the runtime gather.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Figures {
    /// Milliseconds preparing frames, in all.
    pub preparing: f64,
    /// Copies to the card: milliseconds and megabytes.
    pub copies: (f64, f64),
    /// Texture uploads: milliseconds and megabytes.
    pub textures: (f64, f64),
    /// Milliseconds the card ran our work.
    pub card: f64,
    /// Copying back from the card: milliseconds and megabytes.
    pub copying_back: (f64, f64),
    /// Draws.
    pub draws: f64,
    /// Draws dropped without a host pipeline, and of those how many had
    /// theirs being made.
    pub dropped: (f64, f64),
    /// Indirect draws.
    pub indirect: f64,
}

/// What gives [`Figures`] for a second of `frames` frames.
pub type FigureSource = fn(frames: u64) -> Figures;

/// What another part of the runtime says for a second of `frames` frames,
/// its longer line too when `long`: lines it logs itself.
pub type Speaker = fn(frames: u64, long: bool);

/// The source of the frame-rate line's figures, once one is set.
static FIGURES: Mutex<Option<FigureSource>> = Mutex::new(None);

/// The parts that speak after the frame rate, in the order they asked.
static SPEAKERS: Mutex<Vec<Speaker>> = Mutex::new(Vec::new());

/// Sets what gives the frame-rate line's figures.
pub fn set_figures(source: FigureSource) {
    *FIGURES.lock().unwrap_or_else(PoisonError::into_inner) = Some(source);
}

/// Adds `speaker` to the parts that speak each meter second, once.
pub fn add_speaker(speaker: Speaker) {
    let mut speakers = SPEAKERS.lock().unwrap_or_else(PoisonError::into_inner);
    if !speakers
        .iter()
        .any(|&known| std::ptr::fn_addr_eq(known, speaker))
    {
        speakers.push(speaker);
    }
}

/// The frame times of a meter second.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Times {
    /// The intervals measured.
    pub frames: u64,
    /// The median interval, in milliseconds.
    pub median: f64,
    /// The 95th percentile.
    pub p95: f64,
    /// The 99th percentile.
    pub p99: f64,
    /// The longest interval.
    pub longest: f64,
    /// Intervals over 50 ms.
    pub over_50: u64,
    /// Intervals over 100 ms.
    pub over_100: u64,
}

/// A meter second: its frame times, the presents counted and how long it
/// lasted.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Second {
    /// The frame times.
    pub times: Times,
    /// Presents counted in it.
    pub presents: u64,
    /// How long it lasted.
    pub length: Duration,
    /// Its place among the meter's seconds, the first 1.
    pub number: u64,
}

impl Second {
    /// Frames a second.
    #[expect(
        clippy::cast_precision_loss,
        reason = "presents in a second are far below 2^52"
    )]
    pub fn fps(&self) -> f64 {
        let seconds = self.length.as_secs_f64();
        if seconds > 0.0 {
            self.presents as f64 / seconds
        } else {
            0.0
        }
    }

    /// Milliseconds a frame.
    #[expect(
        clippy::cast_precision_loss,
        reason = "presents in a second are far below 2^52"
    )]
    pub fn milliseconds(&self) -> f64 {
        if self.presents == 0 {
            0.0
        } else {
            self.length.as_secs_f64() * 1000.0 / self.presents as f64
        }
    }

    /// Whether the longer lines are given this second.
    pub fn long(&self) -> bool {
        self.number.is_multiple_of(LONG_EVERY)
    }
}

/// A presenter's meter.
#[derive(Debug, Clone)]
pub struct Meter {
    /// The milliseconds between presents this second.
    intervals: Vec<f64>,
    /// The last present.
    previous: Option<Instant>,
    /// When this second began.
    began: Instant,
    /// Presents this second.
    presents: u64,
    /// Seconds spoken so far.
    seconds: u64,
}

impl Meter {
    /// A meter whose first second begins at `now`.
    pub fn new(now: Instant) -> Self {
        Self {
            intervals: Vec::with_capacity(ROOM),
            previous: None,
            began: now,
            presents: 0,
            seconds: 0,
        }
    }

    /// Counts a present made at `now`; once a second has passed since the
    /// second began, the second, and the next one begins.
    pub fn present(&mut self, now: Instant) -> Option<Second> {
        if let Some(previous) = self.previous {
            self.intervals
                .push(now.saturating_duration_since(previous).as_secs_f64() * 1000.0);
        }
        self.previous = Some(now);
        self.presents += 1;
        let length = now.saturating_duration_since(self.began);
        if length < SECOND {
            return None;
        }
        self.seconds += 1;
        let second = Second {
            times: times(&mut self.intervals),
            presents: self.presents,
            length,
            number: self.seconds,
        };
        self.intervals.clear();
        self.presents = 0;
        self.began = now;
        Some(second)
    }
}

/// The frame times of `intervals`, which it sorts.
fn times(intervals: &mut [f64]) -> Times {
    intervals.sort_by(f64::total_cmp);
    let at = |share: f64| -> f64 {
        match intervals.len() {
            0 => 0.0,
            count => {
                let last = count - 1;
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    clippy::cast_precision_loss,
                    reason = "an index within a vector of at most a few thousand"
                )]
                let index = ((last as f64) * share).round() as usize;
                intervals[index.min(last)]
            }
        }
    };
    Times {
        frames: intervals.len() as u64,
        median: at(0.5),
        p95: at(0.95),
        p99: at(0.99),
        longest: intervals.last().copied().unwrap_or(0.0),
        over_50: intervals
            .iter()
            .filter(|&&interval| interval > SLOW)
            .count() as u64,
        over_100: intervals
            .iter()
            .filter(|&&interval| interval > VERY_SLOW)
            .count() as u64,
    }
}

/// The frame-times line of `times`.
pub fn times_line(times: &Times) -> String {
    format!(
        "frame times: {} frames, median {:.1} ms, p95 {:.1}, p99 {:.1}, longest {:.1}; {} over 50 ms, {} over 100 ms",
        times.frames,
        times.median,
        times.p95,
        times.p99,
        times.longest,
        times.over_50,
        times.over_100
    )
}

/// The frame-rate line of a second at `fps` frames a second and
/// `milliseconds` a frame, with `figures` per frame.
pub fn rate_line(fps: f64, milliseconds: f64, figures: &Figures) -> String {
    format!(
        "{fps:.1} fps, {milliseconds:.1} ms/frame ({:.1} preparing: copies {:.1} ms {:.1} MB, textures {:.1} ms {:.1} MB; {:.1} on the GPU; {:.1} copying back {:.1} MB), {:.0} draws/frame, dropped {:.0} without a host pipeline ({:.0} being made) and {:.0} indirect",
        figures.preparing,
        figures.copies.0,
        figures.copies.1,
        figures.textures.0,
        figures.textures.1,
        figures.card,
        figures.copying_back.0,
        figures.copying_back.1,
        figures.draws,
        figures.dropped.0,
        figures.dropped.1,
        figures.indirect
    )
}

/// Speaks `second`: its frame times and frame rate, then every other
/// part's line, and parks the caption of `window` (an address; 0 for
/// none).
pub fn speak(second: &Second, window: usize) {
    let figures = FIGURES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .map_or_else(Figures::default, |source| source(second.presents));
    let (fps, milliseconds) = (second.fps(), second.milliseconds());
    tracing::info!(target: "frame_times", "{}", times_line(&second.times));
    tracing::info!(target: "host", "{}", rate_line(fps, milliseconds, &figures));
    let speakers = SPEAKERS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    for speaker in speakers {
        speaker(second.presents, second.long());
    }
    if window != 0 {
        caption::park(window, fps, milliseconds, figures.draws);
    }
}
