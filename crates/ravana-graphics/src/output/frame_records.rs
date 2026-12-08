//! Per-frame records, `RAVANA_FRAME_RECORDS=1` (off unless 1): what each
//! frame cost, counted from one present to the next, the last three kept,
//! and every frame shown 100 ms or more after the one before written out
//! with the two frames before it, each frame once, a line a frame, to
//! `frames-<process>.tsv` in the logs folder: the title's frame, its
//! present gap, then for the submitting line's work, the streams of the
//! game's list calls applied on Ravana's threads, the relay's waits for the
//! card, the draws and dispatches waiting for their pipelines, the takes of
//! scratch descriptor slots waiting for lists on the card, the memory made
//! resident, the card's mappings waited for, the streamed levels' drains
//! and the write watch's kernel calls in submissions, each the count, the
//! milliseconds in all and the longest; and the calls dropped, by why. Off,
//! nothing is counted.

use std::collections::VecDeque;
use std::fs::File;
use std::io::{BufWriter, Write as _};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use ravana_core::switches::{Flag, Rule};

/// Whether frames are recorded: `RAVANA_FRAME_RECORDS`, only if 1.
static RECORDS: Flag = Flag::new("RAVANA_FRAME_RECORDS", Rule::OnlyIfOne);

/// A frame shown this many microseconds or more after the one before is
/// written out.
const SLOW_US: u64 = 100_000;

/// The frames before a slow one written out with it.
const BEFORE: usize = 2;

/// What a frame's record counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// The submitting line working.
    Line,
    /// A stream of the game's list calls applied on one of Ravana's threads.
    Apply,
    /// The relay waiting for the card's fence.
    Card,
    /// A draw or dispatch waiting for its pipeline.
    Pipeline,
    /// A take of scratch descriptor slots waiting for lists on the card.
    Scratch,
    /// Memory made resident.
    Resident,
    /// The card's mappings waited for.
    Mapping,
    /// The streamed levels' drain ahead of a submission.
    Drain,
}

/// The events counted.
const EVENTS: usize = 8;

/// The events' names in the records, in [`Event`]'s order, then the write
/// watch's.
const NAMES: [&str; EVENTS + 1] = [
    "line",
    "apply",
    "card_wait",
    "pipeline",
    "scratch",
    "resident",
    "mapping",
    "drain",
    "watch",
];

/// The calls dropped are told by these many whys.
const DROPS: usize = crate::draw::drops::SPOKEN.len();

/// Each event's count since the last present.
static COUNTS: [AtomicU64; EVENTS] = [const { AtomicU64::new(0) }; EVENTS];

/// Each event's microseconds since the last present.
static MICROS: [AtomicU64; EVENTS] = [const { AtomicU64::new(0) }; EVENTS];

/// Each event's longest, in microseconds, since the last present.
static LONGEST: [AtomicU64; EVENTS] = [const { AtomicU64::new(0) }; EVENTS];

/// Whether frames are recorded.
pub fn on() -> bool {
    RECORDS.on()
}

/// `elapsed` in whole microseconds.
fn micros(elapsed: Duration) -> u64 {
    u64::try_from(elapsed.as_micros()).unwrap_or(u64::MAX)
}

/// Counts `event`, which took `elapsed`, in the frame being made; nothing
/// while frames are not recorded.
pub fn add(event: Event, elapsed: Duration) {
    if !RECORDS.on() {
        return;
    }
    let spent = micros(elapsed);
    let at = event as usize;
    COUNTS[at].fetch_add(1, Ordering::Relaxed);
    MICROS[at].fetch_add(spent, Ordering::Relaxed);
    LONGEST[at].fetch_max(spent, Ordering::Relaxed);
}

/// One kind's tally in a frame.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Tally {
    /// How many.
    pub count: u64,
    /// Their microseconds in all.
    pub micros: u64,
    /// The longest one's microseconds.
    pub longest: u64,
}

/// A frame's record.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Record {
    /// The title's frame.
    pub frame: u64,
    /// The microseconds since the present before; none for the first.
    pub gap_us: Option<u64>,
    /// Each event's tally, in [`Event`]'s order, then the write watch's
    /// kernel calls in submissions.
    pub tallies: [Tally; EVENTS + 1],
    /// The calls dropped, by why, in words.
    pub dropped: String,
}

/// `micros` as milliseconds to a tenth.
#[expect(
    clippy::cast_precision_loss,
    reason = "a frame's microseconds are far below 2^52"
)]
fn ms(micros: u64) -> String {
    format!("{:.1}", micros as f64 / 1_000.0)
}

impl Record {
    /// Whether it was shown so long after the one before that it is
    /// written out.
    pub fn slow(&self) -> bool {
        self.gap_us.is_some_and(|gap| gap >= SLOW_US)
    }

    /// Its line in the file, its fields tab-separated in [`header`]'s
    /// order.
    pub fn line(&self) -> String {
        let mut fields = vec![
            self.frame.to_string(),
            self.gap_us.map_or_else(|| String::from("-"), ms),
        ];
        for tally in &self.tallies {
            fields.push(tally.count.to_string());
            fields.push(ms(tally.micros));
            fields.push(ms(tally.longest));
        }
        fields.push(self.dropped.clone());
        fields.join("\t")
    }
}

/// The file's first line: the frame, the present gap in milliseconds,
/// each kind's count, milliseconds and longest milliseconds, and the calls
/// dropped.
pub fn header() -> String {
    let mut fields = vec![String::from("frame"), String::from("gap_ms")];
    for name in NAMES {
        fields.push(format!("{name}_n"));
        fields.push(format!("{name}_ms"));
        fields.push(format!("{name}_longest_ms"));
    }
    fields.push(String::from("dropped"));
    fields.join("\t")
}

/// The last frames' records and the newest written out.
#[derive(Debug, Default)]
pub struct Ring {
    /// The last records, oldest first, at most [`BEFORE`] and one.
    recent: VecDeque<Record>,
    /// The newest frame written out, 0 before any.
    written: u64,
}

impl Ring {
    /// Keeps `record`; those to write out now: when it is slow, it and the
    /// two before it, oldest first, any already written left out.
    pub fn keep(&mut self, record: Record) -> Vec<Record> {
        let slow = record.slow();
        self.recent.push_back(record);
        while self.recent.len() > BEFORE + 1 {
            self.recent.pop_front();
        }
        if !slow {
            return Vec::new();
        }
        let out: Vec<Record> = self
            .recent
            .iter()
            .filter(|record| record.frame > self.written)
            .cloned()
            .collect();
        if let Some(last) = out.last() {
            self.written = last.frame;
        }
        out
    }
}

/// Where the records go.
#[derive(Debug, Default)]
enum Out {
    /// Not opened yet.
    #[default]
    Unopened,
    /// The file, its first line written.
    Open(BufWriter<File>),
    /// It could not be opened, which was said.
    Refused,
}

/// What the records keep from one present to the next.
#[derive(Debug, Default)]
struct State {
    /// The last records.
    ring: Ring,
    /// When the title last presented.
    last: Option<Instant>,
    /// The calls dropped by why at the last present, since the run began.
    dropped: [u64; DROPS],
    /// Where the records go.
    out: Out,
}

/// The records' state.
static STATE: Mutex<Option<State>> = Mutex::new(None);

/// Each event's tally since the last present, all starting again from
/// nothing.
fn take() -> [Tally; EVENTS] {
    std::array::from_fn(|at| Tally {
        count: COUNTS[at].swap(0, Ordering::Relaxed),
        micros: MICROS[at].swap(0, Ordering::Relaxed),
        longest: LONGEST[at].swap(0, Ordering::Relaxed),
    })
}

/// The file the records go to, opened with its first line written; none,
/// said, when it cannot be.
fn open() -> Option<BufWriter<File>> {
    let config = ravana_core::Config::load(&ravana_core::ConfigOverrides::default()).ok()?;
    let path = config
        .logs_dir()
        .join(format!("frames-{}.tsv", std::process::id()));
    let made = File::create(&path).and_then(|file| {
        let mut out = BufWriter::new(file);
        writeln!(out, "{}", header())?;
        out.flush()?;
        Ok(out)
    });
    match made {
        Ok(out) => {
            tracing::info!(target: "host", path = %path.display(), "frames shown 100 ms or more after the one before are written with the two before them (RAVANA_FRAME_RECORDS)");
            Some(out)
        }
        Err(error) => {
            tracing::warn!(target: "host", %error, path = %path.display(), "the frame records could not be written");
            None
        }
    }
}

impl State {
    /// Writes `records` out, a line each, the file opened the first time.
    fn write(&mut self, records: &[Record]) {
        if matches!(self.out, Out::Unopened) {
            self.out = open().map_or(Out::Refused, Out::Open);
        }
        let Out::Open(out) = &mut self.out else {
            return;
        };
        let written = records
            .iter()
            .try_for_each(|record| writeln!(out, "{}", record.line()))
            .and_then(|()| out.flush());
        if let Err(error) = written {
            tracing::warn!(target: "host", %error, "the frame records stop: their file could not be written");
            self.out = Out::Refused;
        }
    }
}

/// The title's frame `frame` presented at `now`: the frame's record taken,
/// kept, and written out with the two before it when it came 100 ms or
/// more after the one before; nothing while frames are not recorded.
pub fn presented(frame: u64, now: Instant) {
    if !RECORDS.on() {
        return;
    }
    let events = take();
    let [calls, nanos, longest] = ravana_watch::ask::kernel_calls_for_record();
    let watch = Tally {
        count: calls,
        micros: nanos / 1_000,
        longest: longest / 1_000,
    };
    let totals = crate::draw::drops::spoken();
    let mut state = STATE.lock().unwrap_or_else(PoisonError::into_inner);
    let state = state.get_or_insert_with(State::default);
    let gap_us = state
        .last
        .replace(now)
        .map(|last| micros(now.saturating_duration_since(last)));
    let dropped = crate::draw::drops::dropped_words(&state.dropped, &totals);
    state.dropped = totals;
    let mut tallies = [Tally::default(); EVENTS + 1];
    tallies[..EVENTS].copy_from_slice(&events);
    tallies[EVENTS] = watch;
    let out = state.ring.keep(Record {
        frame,
        gap_us,
        tallies,
        dropped,
    });
    if !out.is_empty() {
        state.write(&out);
    }
}

#[cfg(test)]
mod tests {
    use super::{EVENTS, NAMES, Record, Ring, Tally, header};

    /// A record of frame `frame` shown `gap_ms` after the one before.
    fn record(frame: u64, gap_ms: u64) -> Record {
        Record {
            frame,
            gap_us: Some(gap_ms * 1_000),
            ..Record::default()
        }
    }

    /// A frame shown 100 ms or more after the one before is written out
    /// with the two before it, oldest first; a slow frame right after is
    /// written alone, as those before it were; frames under 100 ms are only
    /// kept, and the first frame, with no gap, is never slow.
    #[test]
    fn slow_frames_are_written_with_the_two_before() {
        let mut ring = Ring::default();
        let first = ring.keep(Record {
            frame: 1,
            ..Record::default()
        });
        assert_eq!(first, Vec::new());
        for frame in 2..=5 {
            assert_eq!(ring.keep(record(frame, 40)), Vec::new());
        }
        let out = ring.keep(record(6, 100));
        assert_eq!(
            out.iter().map(|record| record.frame).collect::<Vec<_>>(),
            [4, 5, 6]
        );
        let again = ring.keep(record(7, 230));
        assert_eq!(
            again.iter().map(|record| record.frame).collect::<Vec<_>>(),
            [7]
        );
        assert_eq!(ring.keep(record(8, 99)), Vec::new());
        assert_eq!(ring.keep(record(9, 50)), Vec::new());
        let later = ring.keep(record(10, 150));
        assert_eq!(
            later.iter().map(|record| record.frame).collect::<Vec<_>>(),
            [8, 9, 10]
        );
    }

    /// A record's line holds the frame, the gap and each kind's count,
    /// milliseconds and longest, then the drops, as many fields as the
    /// first line names, tab-separated.
    #[test]
    fn records_read_as_lines_under_their_header() {
        let mut tallies = [Tally::default(); EVENTS + 1];
        tallies[0] = Tally {
            count: 3,
            micros: 61_700,
            longest: 30_260,
        };
        tallies[EVENTS] = Tally {
            count: 9,
            micros: 76_800,
            longest: 76_800,
        };
        let line = Record {
            frame: 6_859,
            gap_us: Some(216_900),
            tallies,
            dropped: String::from("unbound=407"),
        }
        .line();
        let fields: Vec<&str> = line.split('\t').collect();
        assert_eq!(fields.len(), header().split('\t').count());
        assert_eq!(fields.len(), 2 + 3 * NAMES.len() + 1);
        assert_eq!(fields[..5], ["6859", "216.9", "3", "61.7", "30.3"]);
        assert_eq!(
            fields[fields.len() - 4..],
            ["9", "76.8", "76.8", "unbound=407"]
        );
        let first = Record::default().line();
        assert!(first.starts_with("0\t-\t0\t0.0\t0.0"));
    }
}
