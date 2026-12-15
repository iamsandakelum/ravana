//! What the run's live panel shows, kept up to date from the game's relay,
//! the launcher's own steps and the PC's figures. It reads no clock: each
//! update is given the time since the run began.

use std::collections::VecDeque;
use std::time::Duration;

use ravana_core::logging::Logged;
use ravana_core::panel::{self, Tone};
use ravana_core::progress::{self, Glance, StageRow};
use ravana_core::relay::{Event, Level, Record, Tick};
use ravana_core::sheet::Row as SheetRow;

use super::catalogue::{self, Meaning};
use super::ending::{Ending, Report};
use super::frames::{Frames, real};

/// Rows the feed keeps, more than the feed of a tall console's panel
/// shows.
const FEED_ROWS: usize = 256;

/// How long a row that comes again stays where it is before it moves to
/// the bottom.
const MOVE_AFTER: Duration = Duration::from_secs(10);

/// Crash reports kept.
const REPORTS: usize = 8;

/// Lines waiting to be drawn in the log view between frames, at most.
const RAW_LINES: usize = 1000;

/// The game's last lines kept in every view for the log view to start
/// from, at most.
const RECENT: usize = 1000;

/// How long a line folded with the one before may stay away before the row
/// saying how many more times it came is drawn.
const FOLD_AFTER: Duration = Duration::from_secs(1);

/// The feed row of the warm before play, which says what it does and then
/// how it ended.
const WARM: &str = "warm";

/// The feed row of the game's program being prepared, done once it is.
const PREPARE: &str = "prepare";

/// The feed row of the game being started, gone once it started.
const LAUNCH: &str = "launch";

/// How long without a new frame, or without word from the game, before the
/// panel says so.
const QUIET: Duration = Duration::from_secs(3);

/// How long without a new frame, or without word from the game, before the
/// feed says so.
const SILENT: Duration = Duration::from_secs(10);

/// How long the game may take to show its first frame before the feed
/// says so.
const FIRST_FRAME: Duration = Duration::from_secs(60);

/// Bytes in a gibibyte.
const GIB: u64 = 1 << 30;

/// Commit left below which the commit row warns.
const COMMIT_LOW: u64 = 4 * GIB;

/// Commit left below which the feed warns that the game may stop.
const COMMIT_SHORT: u64 = 2 * GIB;

/// How long the card stays over its budget before the feed says so.
const OVER_BUDGET: Duration = Duration::from_secs(2);

/// How long the card stays below its budget before a new time over it is
/// told again.
const UNDER_BUDGET: Duration = Duration::from_secs(10);

/// How far the run has come; it only moves forward.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub(crate) enum Phase {
    /// Ravana prepares the game's program and its pipelines.
    #[default]
    Preparing,
    /// The game starts.
    Starting,
    /// The game shows its start screen and menus.
    StartScreen,
    /// The game has loaded its story's streamed textures: it loads or plays
    /// the story.
    Story,
    /// The game saves before it closes.
    Closing,
    /// The game closed.
    Closed,
    /// The game stopped with an error.
    Stopped,
    /// The game crashed.
    Crashed,
}

impl Phase {
    /// The phase in words, as the title shows it.
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Preparing => "preparing",
            Self::Starting => "starting",
            Self::StartScreen => "start screen",
            Self::Story => "in the story",
            Self::Closing => "closing",
            Self::Closed => "closed",
            Self::Stopped => "stopped",
            Self::Crashed => "crashed",
        }
    }
}

/// The mark at the start of a row, shared by every view.
pub(crate) use ravana_core::panel::Mark;

/// How a gauge reads against its limit; its row's mark and its bar's tone
/// both come from it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Strain {
    /// Well within it.
    Fine,
    /// Close to it.
    High,
    /// Past it.
    Over,
}

impl Strain {
    /// The mark of a row under this strain.
    pub(crate) const fn mark(self) -> Mark {
        match self {
            Self::Fine => Mark::Done,
            Self::High | Self::Over => Mark::Warning,
        }
    }

    /// The tone of a bar under this strain.
    pub(crate) const fn tone(self) -> Tone {
        match self {
            Self::Fine => Tone::Done,
            Self::High => Tone::Warning,
            Self::Over => Tone::Failed,
        }
    }
}

/// What the panel's header names.
#[derive(Debug, Clone, Default)]
pub(crate) struct Header {
    /// The game's build, in words.
    pub(crate) build: String,
    /// The console imitated.
    pub(crate) console: String,
    /// The graphics card and its driver.
    pub(crate) graphics: Option<String>,
    /// The display's mode and name.
    pub(crate) display: Option<String>,
    /// The output the game makes, in words: 1440p output.
    pub(crate) output: String,
    /// Whether the display came from the window's title, which names it
    /// best.
    pub(crate) titled: bool,
    /// The log, as shown.
    pub(crate) log: String,
}

/// A row of the feed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Row {
    /// Its mark.
    pub(crate) mark: Mark,
    /// When it happened, in the run's time.
    pub(crate) at: Duration,
    /// What happened.
    pub(crate) text: String,
    /// A figure, shown on the right.
    pub(crate) detail: String,
    /// When its text last changed, from which a row under way counts its
    /// time.
    pub(crate) since: Duration,
    /// What a row that comes again is known by.
    key: Option<String>,
    /// How many times it came.
    count: u64,
    /// When it last moved to the bottom.
    moved: Duration,
}

/// What happened, newest last.
#[derive(Debug, Default)]
pub(crate) struct Feed {
    /// The rows kept.
    rows: VecDeque<Row>,
    /// Changes so far.
    changes: u64,
}

impl Feed {
    /// The rows kept, oldest first.
    pub(crate) fn rows(&self) -> impl DoubleEndedIterator<Item = &Row> + ExactSizeIterator {
        self.rows.iter()
    }

    /// Adds a row.
    fn push(&mut self, mark: Mark, at: Duration, text: impl Into<String>, detail: String) {
        self.changes += 1;
        if self.rows.len() == FEED_ROWS {
            self.rows.pop_front();
        }
        self.rows.push_back(Row {
            mark,
            at,
            text: text.into(),
            detail,
            since: at,
            key: None,
            count: 1,
            moved: at,
        });
    }

    /// Takes away the row known by `key`, where there is one.
    fn remove(&mut self, key: &str) {
        let before = self.rows.len();
        self.rows.retain(|row| row.key.as_deref() != Some(key));
        if self.rows.len() != before {
            self.changes += 1;
        }
    }

    /// Counts one more of the row known by `key`, adding it the first
    /// time; it moves to the bottom when it last moved a while ago. Its
    /// detail is `detail` of its count.
    fn count(
        &mut self,
        key: &str,
        mark: Mark,
        at: Duration,
        text: &str,
        detail: fn(u64) -> String,
    ) {
        let found = self
            .rows
            .iter()
            .position(|row| row.key.as_deref() == Some(key));
        let Some(index) = found else {
            self.push(mark, at, text, detail(1));
            if let Some(row) = self.rows.back_mut() {
                row.key = Some(key.to_owned());
            }
            return;
        };
        let Some(mut row) = self.rows.remove(index) else {
            return;
        };
        self.changes += 1;
        row.count += 1;
        row.detail = detail(row.count);
        if at.saturating_sub(row.moved) >= MOVE_AFTER {
            row.at = at;
            row.moved = at;
            self.rows.push_back(row);
        } else {
            self.rows.insert(index, row);
        }
    }

    /// Sets the row known by `key` to `mark`, `text` and `detail` where it
    /// stands, keeping its time; the first time, adds it at `at`.
    fn set(
        &mut self,
        key: &str,
        mark: Mark,
        at: Duration,
        text: impl Into<String>,
        detail: String,
    ) {
        let text = text.into();
        let Some(row) = self
            .rows
            .iter_mut()
            .find(|row| row.key.as_deref() == Some(key))
        else {
            self.push(mark, at, text, detail);
            if let Some(row) = self.rows.back_mut() {
                row.key = Some(key.to_owned());
            }
            return;
        };
        if row.mark != mark || row.text != text || row.detail != detail {
            if row.text != text {
                row.since = at;
            }
            row.mark = mark;
            row.text = text;
            row.detail = detail;
            self.changes += 1;
        }
    }

    /// The text of the last failure.
    fn last_failure(&self) -> Option<&str> {
        self.rows
            .iter()
            .rev()
            .find(|row| row.mark == Mark::Failed)
            .map(|row| row.text.as_str())
    }
}

/// "3 times", for repeated rows.
fn times(count: u64) -> String {
    if count > 1 {
        format!("{} times", panel::grouped(count))
    } else {
        String::new()
    }
}

/// A count, for rows of counted warnings.
fn counted(count: u64) -> String {
    panel::grouped(count)
}

/// The PC's and the game's figures, as sampled.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Sample {
    /// The PC's physical memory.
    pub(crate) total_ram: u64,
    /// Its physical memory free.
    pub(crate) free_ram: u64,
    /// Its commit limit.
    pub(crate) commit_limit: u64,
    /// Its commit left.
    pub(crate) commit_free: u64,
    /// The game's working set.
    pub(crate) game: u64,
    /// The most its working set was.
    pub(crate) game_peak: u64,
    /// Bytes the game has read so far.
    pub(crate) read: u64,
}

/// A gauge of bytes in use against a limit.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Gauge {
    /// In use.
    pub(crate) used: u64,
    /// The limit.
    pub(crate) limit: u64,
    /// The most in use so far.
    pub(crate) peak: u64,
}

impl Gauge {
    /// Takes a new reading.
    fn set(&mut self, used: u64, limit: u64) {
        self.used = used;
        self.limit = limit;
        self.peak = self.peak.max(used);
    }

    /// The share of the limit in use, or of it at its peak when `peak`.
    pub(crate) fn fraction(&self, peak: bool) -> f64 {
        let used = if peak { self.peak } else { self.used };
        if self.limit == 0 {
            0.0
        } else {
            real(used) / real(self.limit)
        }
    }
}

/// A rate of bytes a second, measured between readings a second apart.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Rate {
    /// Bytes so far.
    pub(crate) total: u64,
    /// The bytes and time of the reading the rate is measured from.
    from: Option<(Duration, u64)>,
    /// Bytes a second.
    pub(crate) per_second: f64,
}

impl Rate {
    /// Takes the total `total` at `at`.
    fn set(&mut self, at: Duration, total: u64) {
        self.total = total;
        match self.from {
            Some((then, before)) if at.saturating_sub(then) >= Duration::from_secs(1) => {
                self.per_second =
                    real(total.saturating_sub(before)) / at.saturating_sub(then).as_secs_f64();
                self.from = Some((at, total));
            }
            Some(_) => {}
            None => self.from = Some((at, total)),
        }
    }
}

/// A lasting state the feed tells of once, until it passes.
#[derive(Debug, Clone, Copy)]
enum Lasting {
    /// The card over its memory budget.
    Card,
    /// Commit running short.
    Commit,
    /// No first frame after a minute.
    FirstFrame,
    /// Frames that stopped.
    Stalled,
    /// A game that says nothing.
    Silent,
}

/// What the feed was told of, so each lasting state is told once.
#[derive(Debug, Clone, Copy, Default)]
struct Told {
    /// When the card went over its budget.
    card_over: Option<Duration>,
    /// When the card went back below its budget.
    card_under: Option<Duration>,
    /// Whether each [`Lasting`] state was told.
    lasting: [bool; 5],
}

impl Told {
    /// Whether `state` was told.
    const fn was(&self, state: Lasting) -> bool {
        self.lasting[state as usize]
    }

    /// Notes whether `state` is told.
    const fn set(&mut self, state: Lasting, told: bool) {
        self.lasting[state as usize] = told;
    }
}

/// Where the game's sound goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Sound {
    /// To this playback device.
    Device(String),
    /// Nowhere: Windows has no playback device, and the game stops at its
    /// story load.
    Missing,
}

/// The console window a panel is drawn in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Window {
    /// One shared with a shell, a script or another program.
    #[default]
    Shared,
    /// One of Ravana's own, as a double click gives it, which closes when
    /// Ravana ends: a run stopped by an error is left on it until a key is
    /// pressed.
    Own,
}

/// What the run's panel shows.
#[derive(Debug, Default)]
pub(crate) struct Model {
    /// The header.
    pub(crate) header: Header,
    /// How far the run has come.
    pub(crate) phase: Phase,
    /// The frames shown.
    pub(crate) frames: Frames,
    /// The game's working set against the PC's memory.
    pub(crate) memory: Gauge,
    /// The PC's physical memory free.
    pub(crate) free_ram: u64,
    /// The card's memory against its budget, once told.
    pub(crate) card: Option<Gauge>,
    /// The PC's commit against its limit.
    pub(crate) commit: Gauge,
    /// Pipelines built and waiting.
    pub(crate) pipelines: (u64, u64),
    /// Bytes the game read from disk.
    pub(crate) read: Rate,
    /// Bytes sent to the card.
    pub(crate) uploaded: Rate,
    /// Whether frames go straight to the display, once known.
    pub(crate) direct: Option<bool>,
    /// Where the game's sound goes, once known.
    pub(crate) sound: Option<Sound>,
    /// What happened.
    pub(crate) feed: Feed,
    /// Warnings so far.
    pub(crate) warnings: u64,
    /// Errors so far, crash reports left out.
    pub(crate) errors: u64,
    /// Events the relay dropped.
    pub(crate) dropped: u64,
    /// When the game started, in the run's time.
    pub(crate) started: Option<Duration>,
    /// When the game last said anything.
    pub(crate) heard: Option<Duration>,
    /// Whether the relay greeted.
    pub(crate) greeted: bool,
    /// The latest event relayed, in the game's milliseconds.
    pub(crate) latest: Option<u64>,
    /// The crash reports logged, oldest first.
    pub(crate) reports: Vec<Report>,
    /// When the latest crash report came, in the run's time.
    report_at: Option<Duration>,
    /// The run's last failure before it ended.
    last_failure: Option<String>,
    /// Whether the game saved after it was asked to close, or was cut short
    /// saving.
    pub(crate) saved: Option<bool>,
    /// Whether the game said it ended.
    pub(crate) ended: bool,
    /// Whether Ravana could not start the game.
    pub(crate) not_started: bool,
    /// How the run ended, and when.
    pub(crate) ending: Option<(Ending, Duration)>,
    /// How the game's lines show while it runs; none kept when `None`.
    pub(crate) lines: Option<Lines>,
    /// The game's lines kept for the log view.
    kept: Kept,
    /// Lines the log view could not keep up with, only in the log.
    pub(crate) above_dropped: u64,
    /// The run of one line coming again and again, drawn once.
    run: Option<Run>,
    /// The warm before play and the pipelines it builds, which the
    /// pipelines row shows until the game starts.
    pub(crate) warm: Warm,
    /// The warm before play's lines under its stages while it runs: its
    /// workers graph and its build's notes, drawn as its own panel draws
    /// them.
    pub(crate) warm_lines: Vec<SheetRow>,
    /// The warm before play's stages while it runs, as its own panel draws
    /// them: each stage's mark, bar and words.
    pub(crate) warm_rows: Vec<StageRow>,
    /// What the warm before play does between its stages, while it does,
    /// with the run's time it began at.
    pub(crate) warm_doing: Option<Doing>,
    /// The console window the panel is drawn in.
    pub(crate) window: Window,
    /// Things already told.
    told: Told,
}

/// How the game's log lines show while it runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Lines {
    /// Whether the log view shows, every one of the game's lines over the
    /// panel cut to its compact form, not the panel view, the whole panel
    /// alone.
    pub(crate) log: bool,
    /// Whether L in the console switches between the two views.
    pub(crate) key: bool,
}

/// The game's lines a frame takes for the log view.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Taken {
    /// Whether the view switched since the frame before: the console is
    /// cleared and the view drawn from its top, the log view starting from
    /// the last lines kept in every view.
    pub(crate) fresh: bool,
    /// The lines to draw above the panel, oldest first.
    pub(crate) lines: Vec<Above>,
}

/// The game's lines kept for the log view: the last of them in every
/// view, and while it shows, those waiting to be drawn.
#[derive(Debug, Default)]
struct Kept {
    /// The last lines, oldest first, for the log view to start from.
    recent: VecDeque<Above>,
    /// Lines waiting to be drawn in the log view.
    waiting: VecDeque<Above>,
    /// Whether the view switched since a frame last took the lines.
    switched: bool,
}

impl Kept {
    /// Keeps `entry` among the last lines, and for the log view to draw
    /// next while it shows, `log`; whether the oldest line waiting was
    /// left out for it, the view not keeping up.
    fn keep(&mut self, entry: Above, log: bool) -> bool {
        let mut left_out = false;
        if log {
            if self.waiting.len() == RAW_LINES {
                self.waiting.pop_front();
                left_out = true;
            }
            self.waiting.push_back(entry.clone());
        }
        if self.recent.len() == RECENT {
            self.recent.pop_front();
        }
        self.recent.push_back(entry);
        left_out
    }

    /// The lines a frame takes, at most `most`, while the log view shows
    /// when `log`: those waiting, oldest first. The first frame after the
    /// view switched is fresh and takes the newest of the last lines in
    /// the log view, none in the panel view.
    fn take(&mut self, most: usize, log: bool) -> Taken {
        if std::mem::take(&mut self.switched) {
            self.waiting.clear();
            let lines = if log {
                let skip = self.recent.len().saturating_sub(most);
                self.recent.iter().skip(skip).cloned().collect()
            } else {
                Vec::new()
            };
            return Taken { fresh: true, lines };
        }
        let count = self.waiting.len().min(most);
        Taken {
            fresh: false,
            lines: self.waiting.drain(..count).collect(),
        }
    }
}

/// One of the game's lines as the log view draws it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Above {
    /// A line of the game's log.
    Logged(Logged),
    /// A line the relay passed as it came.
    Raw(String),
    /// The line before came this many more times.
    Again(u64),
}

/// One line coming again and again: drawn once, then counted until another
/// line comes or it stays away a while.
#[derive(Debug, Clone)]
struct Run {
    /// The line.
    line: Logged,
    /// How many more times it came.
    more: u64,
    /// When it last came.
    last: Duration,
}

/// The warm before play as the run's panel knows it, with the pipelines it
/// builds, which the pipelines row shows until the game starts.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(crate) enum Warm {
    /// Nothing known of it yet.
    #[default]
    Unknown,
    /// Under way, its pipelines next: the shaders and the book come first.
    Next,
    /// Under way, its pipelines being built: so many of so many, at a rate
    /// once measured.
    Building {
        /// Those built.
        done: u64,
        /// Those to build in all.
        total: u64,
        /// How many a second.
        rate: Option<f64>,
    },
    /// Over, so many ready of so many.
    Ready {
        /// Those ready.
        ready: u64,
        /// Those the warm took in.
        total: u64,
    },
    /// Over with no pipelines to show: it failed, earlier play named none,
    /// or it was not asked for.
    Over,
}

impl Warm {
    /// Whether it is under way.
    pub(crate) const fn under_way(self) -> bool {
        matches!(self, Self::Next | Self::Building { .. })
    }

    /// Whether it is over.
    const fn over(self) -> bool {
        matches!(self, Self::Ready { .. } | Self::Over)
    }
}

/// A step the launcher takes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Step {
    /// The game's program is being prepared.
    Preparing,
    /// The game's program was prepared in this long.
    Prepared(Duration),
    /// The warm before play gets ready, before it says what it does.
    Warming,
    /// The game is being started.
    Launching,
    /// Pipelines were built ahead: so many of so many are ready.
    Warmed(u64, u64),
    /// Pipelines could not be built ahead, for this reason.
    WarmFailed(String),
    /// Pipelines are left to be built while the game plays.
    NoWarm,
    /// Windows plays sound through this device, or through none.
    Sound(Option<String>),
    /// The game started.
    Started,
}

impl Model {
    /// A model with `header`, keeping the game's lines for the views that
    /// `lines` describes.
    pub(crate) fn new(header: Header, lines: Option<Lines>) -> Self {
        Self {
            header,
            lines,
            ..Self::default()
        }
    }

    /// Moves the phase on to `phase`, never back.
    fn reach(&mut self, phase: Phase) {
        if phase > self.phase && self.ending.is_none() {
            self.phase = phase;
        }
    }

    /// The run's time of `ms` milliseconds into the game's log.
    fn game_time(&self, ms: u64, now: Duration) -> Duration {
        self.started
            .map_or(now, |started| started + Duration::from_millis(ms))
    }

    /// Takes a step of the launcher's at `now`.
    pub(crate) fn happened(&mut self, step: Step, now: Duration) {
        match step {
            Step::Preparing => {
                self.feed.set(
                    PREPARE,
                    Mark::Busy,
                    now,
                    "preparing the game's program",
                    String::new(),
                );
            }
            Step::Prepared(taken) => {
                let detail = if taken >= Duration::from_secs(1) {
                    panel::duration(taken)
                } else {
                    String::new()
                };
                self.feed.set(
                    PREPARE,
                    Mark::Done,
                    now,
                    "the game's program is prepared",
                    detail,
                );
            }
            Step::Warming => {
                self.feed.set(
                    WARM,
                    Mark::Busy,
                    now,
                    "getting the warm before play ready",
                    String::new(),
                );
            }
            Step::Launching => {
                self.feed
                    .set(LAUNCH, Mark::Busy, now, "starting the game", String::new());
            }
            Step::Warmed(ready, total) => {
                if total == 0 {
                    self.warm = Warm::Over;
                    self.feed.set(
                        WARM,
                        Mark::Info,
                        now,
                        "pipelines are built as the game asks: earlier play names none yet",
                        String::new(),
                    );
                } else {
                    self.warm = Warm::Ready { ready, total };
                    self.feed.set(
                        WARM,
                        Mark::Done,
                        now,
                        "pipelines built ahead of play",
                        progress::part(progress::Unit::Items, ready, total),
                    );
                }
            }
            Step::WarmFailed(reason) => {
                self.warm = Warm::Over;
                self.feed.set(
                    WARM,
                    Mark::Warning,
                    now,
                    format!(
                        "pipelines were not built ahead: {} · they are built as the game asks",
                        panel::clean(&reason.replace(['\r', '\n', '\t'], " "))
                    ),
                    String::new(),
                );
            }
            Step::NoWarm => {
                self.warm = Warm::Over;
                self.feed.push(
                    Mark::Info,
                    now,
                    "pipelines are built while the game plays",
                    String::new(),
                );
            }
            Step::Sound(Some(device)) => {
                self.sound = Some(Sound::Device(panel::clean(&device)));
            }
            Step::Sound(None) => {
                self.sound = Some(Sound::Missing);
                self.feed.push(
                    Mark::Warning,
                    now,
                    "no sound device: the game stops at its story load",
                    String::new(),
                );
            }
            Step::Started => {
                self.feed.remove(LAUNCH);
                self.started = Some(now);
                self.frames.start(now);
                self.reach(Phase::Starting);
            }
        }
    }

    /// Takes a record from the relay at `now`; whether the panel should be
    /// drawn again at once.
    pub(crate) fn apply(&mut self, record: Record, now: Duration) -> bool {
        self.heard = Some(now);
        self.told.set(Lasting::Silent, false);
        match record {
            Record::Hello(_) => {
                self.greeted = true;
                false
            }
            Record::Event(event) => self.event(&event, now),
            Record::Tick(tick) => {
                self.tick(&tick, now);
                false
            }
            Record::Raw(text) => {
                self.keep_raw(panel::clean(&text));
                !self.greeted
            }
        }
    }

    /// Keeps `line`, as the relay passed it, when the game's lines are
    /// kept.
    fn keep_raw(&mut self, line: String) {
        if self.lines.is_none() {
            return;
        }
        self.fold();
        self.keep(Above::Raw(line));
    }

    /// Keeps `line` of the game's log at `now`, unless it says what the
    /// line before it said: then it is only counted.
    fn log(&mut self, line: Logged, now: Duration) {
        if let Some(run) = self.run.as_mut().filter(|run| run.line.same(&line)) {
            run.more += 1;
            run.last = now;
            return;
        }
        self.fold();
        self.keep(Above::Logged(line.clone()));
        self.run = Some(Run {
            line,
            more: 0,
            last: now,
        });
    }

    /// Ends the run of one line, keeping the row of how many more times it
    /// came when it came again.
    fn fold(&mut self) {
        if let Some(run) = self.run.take()
            && run.more > 0
        {
            self.keep(Above::Again(run.more));
        }
    }

    /// Keeps `entry` among the game's last lines, and while the log view
    /// shows, for it to draw next, counting the oldest waiting left out
    /// when it cannot keep up.
    fn keep(&mut self, entry: Above) {
        if self
            .kept
            .keep(entry, self.lines.is_some_and(|lines| lines.log))
        {
            self.above_dropped += 1;
        }
    }

    /// Takes an event logged by the game, kept among its lines whatever its
    /// level when they are kept; whether the feed changed.
    pub(crate) fn event(&mut self, event: &Event, now: Duration) -> bool {
        if self.lines.is_some() {
            let line = Logged::new(
                Duration::from_millis(event.ms),
                event.level,
                &event.target,
                &event.message,
                event
                    .fields
                    .iter()
                    .map(|(name, value)| (name.as_str(), value.as_str())),
            );
            self.log(line, now);
        }
        self.latest = Some(self.latest.unwrap_or(0).max(event.ms));
        if event.target == "crash" {
            if let Some(report) = Report::parse(&event.message) {
                if self.reports.len() == REPORTS {
                    self.reports.remove(0);
                }
                self.reports.push(report);
                self.report_at = Some(self.game_time(event.ms, now));
            }
            return false;
        }
        match event.level {
            Level::ERROR => self.errors += 1,
            Level::WARN => self.warnings += 1,
            _ => {}
        }
        let at = self.game_time(event.ms, now);
        let changes = self.feed.changes;
        let phase = self.phase;
        match catalogue::meaning(event) {
            Some(meaning) => self.meaning(meaning, event, at),
            None if event.level <= Level::WARN => {
                let area = catalogue::area(&event.target);
                let (mark, kind) = if event.level == Level::ERROR {
                    (Mark::Failed, "errors")
                } else {
                    (Mark::Warning, "warnings")
                };
                self.feed.count(
                    &format!("{area} {kind}"),
                    mark,
                    at,
                    &format!("{area} {kind}"),
                    counted,
                );
            }
            None => {}
        }
        self.feed.changes != changes || self.phase != phase
    }

    /// Takes the event of note `event`, which means `meaning`, logged at
    /// `at`.
    fn meaning(&mut self, meaning: Meaning, event: &Event, at: Duration) {
        if let Some((mark, text)) = catalogue::row(meaning) {
            self.feed.push(mark, at, text, String::new());
        }
        match meaning {
            Meaning::Bound => self.bound(event, at),
            Meaning::BootstrapFailed => self.not_started = true,
            Meaning::Adapter => {
                if let Some(adapter) = event.field("card") {
                    let adapter = panel::clean(adapter);
                    let known = self
                        .header
                        .graphics
                        .as_deref()
                        .is_some_and(|graphics| graphics.starts_with(&adapter));
                    if !known {
                        self.header.graphics = Some(adapter);
                    }
                }
            }
            Meaning::DeviceReady => {
                let taken = event
                    .field("ms")
                    .and_then(|value| value.parse::<u64>().ok())
                    .map_or_else(String::new, |ms| panel::duration(Duration::from_millis(ms)));
                self.feed
                    .push(Mark::Done, at, "graphics device ready", taken);
            }
            Meaning::UpscalingRefused | Meaning::Upscaling | Meaning::FramesOff => {
                self.ways(meaning, event, at);
            }
            Meaning::VrrNotNeeded | Meaning::VrrOn | Meaning::VrrOff | Meaning::VrrNotInUse => {
                self.refresh(meaning, event, at);
            }
            Meaning::Route => self.route(event, at),
            Meaning::FrameInterval => {
                let interval = event
                    .field("interval_ms")
                    .and_then(|value| value.parse::<f64>().ok())
                    .unwrap_or(0.0);
                if interval > 0.0 && interval < 1000.0 {
                    self.frames.interval(micros(interval));
                }
            }
            Meaning::FirstFrame => self.reach(Phase::StartScreen),
            Meaning::Hidden => {
                self.frames.hide(true, at);
                self.feed.count(
                    "hidden",
                    Mark::Info,
                    at,
                    "the game's window can't be seen: no frames are shown",
                    times,
                );
            }
            Meaning::Visible => self.frames.hide(false, at),
            Meaning::BcpackLoaded | Meaning::BcpackMissing => self.reach(Phase::Story),
            Meaning::Suspending => self.reach(Phase::Closing),
            Meaning::SuspendLate | Meaning::Ended => self.ended = true,
            _ => {}
        }
    }

    /// Takes a start line of spec 15 3.1.6, from `event` at `at`, which
    /// means `meaning`: what upscales as asked, said as the line says it,
    /// or the upscaler or frame generation asked for not running, with
    /// whose it is and why from the line's fields.
    fn ways(&mut self, meaning: Meaning, event: &Event, at: Duration) {
        let kind = event.field("kind").filter(|kind| !kind.is_empty());
        let reason = event
            .field("reason")
            .filter(|reason| !reason.is_empty())
            .map_or_else(String::new, |reason| format!(": {reason}"));
        let (mark, text) = match meaning {
            Meaning::UpscalingRefused => (
                Mark::Warning,
                format!(
                    "{} can't run, the game's own upscales{reason}",
                    kind.unwrap_or("the upscaler asked for")
                ),
            ),
            Meaning::FramesOff => (
                Mark::Warning,
                match kind {
                    Some(kind) => format!("{kind} frame generation runs off{reason}"),
                    None => format!("frame generation runs off{reason}"),
                },
            ),
            Meaning::Upscaling => (
                Mark::Info,
                event
                    .message
                    .strip_prefix("upscaling: ")
                    .unwrap_or_default()
                    .to_owned(),
            ),
            _ => return,
        };
        if !text.is_empty() {
            self.feed.push(mark, at, text, String::new());
        }
    }

    /// Takes a variable refresh line of spec 15 3.9.1, from `event` at
    /// `at`, which means `meaning`: frames waiting for whole refreshes,
    /// with how many from the line's fields, the variable refresh pacing
    /// them, or frames juddering, with what to do about it: a multiple of
    /// the frame rate, or variable refresh turned on, or DisplayPort where
    /// the display's variable refresh over HDMI needs an AMD card; or the
    /// display's variable refresh off in the card's own settings, with
    /// what to turn on.
    fn refresh(&mut self, meaning: Meaning, event: &Event, at: Duration) {
        let (mark, text) = match meaning {
            Meaning::VrrNotNeeded => (
                Mark::Info,
                match event.field("times") {
                    Some(times) => {
                        format!("each frame shows for {times} refreshes: nothing to set")
                    }
                    None => String::from("each frame shows for whole refreshes: nothing to set"),
                },
            ),
            Meaning::VrrOn => (
                Mark::Info,
                String::from("variable refresh paces every frame"),
            ),
            Meaning::VrrOff if event.field("hdmi") == Some("true") => (
                Mark::Warning,
                String::from("variable refresh over HDMI needs an AMD card: use DisplayPort"),
            ),
            Meaning::VrrOff => (
                Mark::Warning,
                match event.field("rate").filter(|rate| *rate != "0") {
                    Some(rate) => format!(
                        "frames judder: use a multiple of {rate} Hz or turn on variable refresh"
                    ),
                    None => String::from("frames judder: turn on variable refresh"),
                },
            ),
            Meaning::VrrNotInUse => (
                Mark::Warning,
                match event.field("advice") {
                    Some(advice) => format!("variable refresh off: {advice}"),
                    None => String::from("variable refresh is off in the card's settings"),
                },
            ),
            _ => return,
        };
        self.feed.push(mark, at, text, String::new());
    }

    /// Takes the game's imports bound, from `event` at `at`: every call it
    /// makes answered, by Ravana, the PC or the game's own libraries, or
    /// how many are not.
    fn bound(&mut self, event: &Event, at: Duration) {
        let number = |name: &str| {
            event
                .field(name)
                .and_then(|value| value.parse::<u64>().ok())
                .unwrap_or(0)
        };
        let missing = number("missing");
        if missing > 0 {
            self.feed.push(
                Mark::Warning,
                at,
                format!(
                    "{} calls the game makes have no answer yet",
                    panel::grouped(missing)
                ),
                String::new(),
            );
        } else {
            let answered = number("ravana") + number("pc") + number("game");
            self.feed.push(
                Mark::Done,
                at,
                "every call the game makes is answered",
                format!("{} functions", panel::grouped(answered)),
            );
        }
    }

    /// Takes the route frames take to the display, from `event` at `at`,
    /// and the display from its fields until the window's title names it.
    fn route(&mut self, event: &Event, at: Duration) {
        let direct = event.message.ends_with("direct scanout");
        if self.direct != Some(direct) {
            self.direct = Some(direct);
            if direct {
                self.feed.push(
                    Mark::Done,
                    at,
                    "frames go straight to the display",
                    String::new(),
                );
            } else {
                self.feed.push(
                    Mark::Info,
                    at,
                    "frames go through Windows, not straight to the display",
                    String::new(),
                );
            }
        }
        if self.header.titled {
            return;
        }
        let field = |name: &str| event.field(name).map(panel::clean);
        if let (Some(width), Some(height), Some(refresh)) =
            (field("width"), field("height"), field("refresh_hz"))
        {
            let name = field("display").filter(|name| !name.is_empty());
            let mode = format!("{width}x{height} @ {refresh} Hz");
            self.header.display = Some(match name {
                Some(name) => format!("{mode} · {name}"),
                None => mode,
            });
        }
    }

    /// Takes a tick of the game's vitals at `now`.
    fn tick(&mut self, tick: &Tick, now: Duration) {
        let at = self.game_time(tick.ms, now);
        self.frames.tick(at, tick.frames, &tick.times);
        self.pipelines = (tick.built, tick.queued);
        self.uploaded.set(at, tick.uploaded);
        self.dropped = tick.dropped;
        if let Some((used, budget)) = tick.card {
            self.card
                .get_or_insert_with(Gauge::default)
                .set(used, budget);
            self.watch_card(at);
        }
    }

    /// Tells once of the card staying over its budget, and again only once
    /// it has been below it for a while.
    fn watch_card(&mut self, at: Duration) {
        let Some(card) = self.card else {
            return;
        };
        if card_strain(&card) == Strain::Over {
            self.told.card_under = None;
            let since = *self.told.card_over.get_or_insert(at);
            if !self.told.was(Lasting::Card) && at.saturating_sub(since) >= OVER_BUDGET {
                self.told.set(Lasting::Card, true);
                self.feed.push(
                    Mark::Warning,
                    at,
                    "the card is over its memory budget",
                    format!(
                        "{} of {} GiB",
                        panel::gib(card.used),
                        panel::gib(card.limit)
                    ),
                );
            }
        } else {
            self.told.card_over = None;
            if card.fraction(false) < 0.95 {
                let since = *self.told.card_under.get_or_insert(at);
                if at.saturating_sub(since) >= UNDER_BUDGET {
                    self.told.set(Lasting::Card, false);
                }
            } else {
                self.told.card_under = None;
            }
        }
    }

    /// Takes the PC's and the game's figures at `now`, and tells of a game
    /// that went quiet.
    pub(crate) fn sample(&mut self, sample: Sample, now: Duration) {
        if sample.total_ram > 0 {
            self.memory.set(sample.game, sample.total_ram);
            self.memory.peak = self.memory.peak.max(sample.game_peak);
            self.free_ram = sample.free_ram;
        }
        if sample.commit_limit > 0 {
            self.commit.set(
                sample.commit_limit.saturating_sub(sample.commit_free),
                sample.commit_limit,
            );
            self.watch_commit(now);
        }
        if self.started.is_some() {
            self.read.set(now, sample.read);
        }
        self.watch_quiet(now);
    }

    /// Whether the PC's commit left is under [`COMMIT_LOW`], where the warm
    /// while the game plays ends to give its memory back.
    pub(crate) fn commit_low(&self) -> bool {
        self.commit.limit > 0 && self.commit.limit.saturating_sub(self.commit.used) < COMMIT_LOW
    }

    /// Tells once of commit running short, and again once it has recovered.
    fn watch_commit(&mut self, now: Duration) {
        let left = self.commit.limit.saturating_sub(self.commit.used);
        if left < COMMIT_SHORT && !self.told.was(Lasting::Commit) {
            self.told.set(Lasting::Commit, true);
            self.feed.push(
                Mark::Warning,
                now,
                "commit is nearly used up: the game may stop",
                format!("{} GiB left", panel::gib(left)),
            );
        } else if left >= COMMIT_LOW {
            self.told.set(Lasting::Commit, false);
        }
    }

    /// Whether the game runs and is not ending.
    fn running(&self) -> bool {
        self.started.is_some() && self.ending.is_none() && self.phase < Phase::Closing
    }

    /// Tells of a game with no first frame after a minute, frames that
    /// stopped while its window can be seen, and a game that says nothing.
    fn watch_quiet(&mut self, now: Duration) {
        if !self.running() {
            return;
        }
        if let Some(started) = self.started
            && self.frames.first().is_none()
            && now.saturating_sub(started) >= FIRST_FRAME
            && !self.told.was(Lasting::FirstFrame)
        {
            self.told.set(Lasting::FirstFrame, true);
            self.feed.push(
                Mark::Warning,
                now,
                "no frame yet, a minute after the game started",
                String::new(),
            );
        }
        let still = self
            .frames
            .last()
            .filter(|_| !self.frames.hidden())
            .map(|last| now.saturating_sub(last));
        match still {
            Some(still) if still >= SILENT && !self.told.was(Lasting::Stalled) => {
                self.told.set(Lasting::Stalled, true);
                self.feed.push(
                    Mark::Warning,
                    now,
                    "the picture has not changed for 10 s",
                    String::new(),
                );
            }
            Some(still) if still < QUIET => self.told.set(Lasting::Stalled, false),
            _ => {}
        }
        let silent = self
            .heard
            .or(self.started)
            .map(|heard| now.saturating_sub(heard));
        if silent.is_some_and(|silent| silent >= SILENT) && !self.told.was(Lasting::Silent) {
            self.told.set(Lasting::Silent, true);
            self.feed.push(
                Mark::Warning,
                now,
                "no word from the game for 10 s",
                String::new(),
            );
        }
    }

    /// The frames row's state that outweighs its rates at `now`, in words,
    /// when the game is quiet.
    pub(crate) fn quiet(&self, now: Duration) -> Option<String> {
        if !self.running() {
            return None;
        }
        let heard = self.heard.or(self.started)?;
        let silent = now.saturating_sub(heard);
        if silent >= QUIET {
            return Some(format!(
                "no word from the game for {}",
                panel::duration(silent)
            ));
        }
        if self.frames.hidden() {
            return None;
        }
        let Some(last) = self.frames.last() else {
            let started = self.started?;
            let waited = now.saturating_sub(started);
            return (waited >= FIRST_FRAME)
                .then(|| format!("no frame yet after {}", panel::duration(waited)));
        };
        let still = now.saturating_sub(last);
        (still >= QUIET).then(|| {
            let closing = self
                .report_at
                .is_some_and(|at| at + Duration::from_secs(1) >= last);
            if closing {
                format!(
                    "no new frame for {}; it may be closing",
                    panel::duration(still)
                )
            } else {
                format!("no new frame for {}", panel::duration(still))
            }
        })
    }

    /// Ends the run at `now` as `ending` says.
    pub(crate) fn end(&mut self, ending: Ending, now: Duration) {
        let after = self.feed.last_failure().map(str::to_owned);
        self.phase = match &ending {
            Ending::Closed | Ending::Interrupted => Phase::Closed,
            Ending::Crashed { .. } => Phase::Crashed,
            Ending::RuntimeFailed | Ending::NotStarted | Ending::Exited(_) | Ending::Stopped(_) => {
                Phase::Stopped
            }
        };
        match &ending {
            Ending::Stopped(_) => {
                let text = if self.started.is_some() {
                    "Ravana stopped while the game ran"
                } else {
                    "stopped before the game started"
                };
                self.feed.push(Mark::Failed, now, text, String::new());
            }
            Ending::Closed if !self.ended => {
                self.feed
                    .push(Mark::Done, now, "the game closed", String::new());
            }
            Ending::Closed | Ending::NotStarted => {}
            Ending::Interrupted => self.feed.push(
                Mark::Info,
                now,
                "the game was closed with Ctrl+C",
                String::new(),
            ),
            Ending::Crashed { meaning, .. } => {
                let short = meaning.strip_prefix("the game ").unwrap_or(meaning);
                self.feed.push(
                    Mark::Failed,
                    now,
                    format!("the game crashed: {short}"),
                    String::new(),
                );
            }
            Ending::RuntimeFailed => {
                self.feed
                    .push(Mark::Failed, now, "Ravana's runtime failed", String::new());
            }
            Ending::Exited(code) => self.feed.push(
                Mark::Failed,
                now,
                format!("the game exited with code {code}"),
                String::new(),
            ),
        }
        self.last_failure = after;
        self.ending = Some((ending, now));
    }

    /// What ending the run says, in words, for its row: its mark, the text,
    /// and the words after, which wrap below.
    pub(crate) fn ending_text(&self) -> Option<(Mark, &'static str, String)> {
        let (ending, at) = self.ending.as_ref()?;
        let played = self
            .started
            .map_or(Duration::ZERO, |started| at.saturating_sub(started));
        let after = self
            .last_failure
            .as_deref()
            .map_or_else(String::new, |failure| format!(" after {failure}"));
        Some(match ending {
            Ending::Closed => match self.saved {
                Some(true) => (
                    Mark::Done,
                    "closed",
                    format!(
                        "the game saved and closed normally after {}",
                        panel::clock(played, false)
                    ),
                ),
                Some(false) => (
                    Mark::Warning,
                    "closed",
                    String::from("the game closed before its save was written"),
                ),
                None => (
                    Mark::Done,
                    "closed",
                    format!(
                        "the game closed normally after {}",
                        panel::clock(played, false)
                    ),
                ),
            },
            Ending::Interrupted => (
                Mark::Info,
                "closed",
                format!(
                    "closed with Ctrl+C after {} before the game could save",
                    panel::clock(played, false)
                ),
            ),
            Ending::Crashed {
                meaning,
                whereabouts,
            } => {
                let place = whereabouts
                    .as_deref()
                    .map_or_else(String::new, |place| format!(", {place}"));
                (
                    Mark::Failed,
                    "crashed",
                    format!("{meaning}{place}{after} · the log has the details"),
                )
            }
            Ending::RuntimeFailed => (
                Mark::Failed,
                "stopped",
                format!("Ravana's runtime failed{after} · the log has the details"),
            ),
            Ending::NotStarted => (
                Mark::Failed,
                "stopped",
                String::from("Ravana could not start the game · the log has the details"),
            ),
            Ending::Exited(code) => (
                Mark::Failed,
                "stopped",
                format!("the game exited with code {code}{after} · the log has the details"),
            ),
            Ending::Stopped(text) => (Mark::Failed, "stopped", text.clone()),
        })
    }

    /// Whether the run ended before the game started, so the panel has no
    /// figures of it and no log to show.
    pub(crate) const fn stopped_early(&self) -> bool {
        self.started.is_none() && self.ending.is_some()
    }

    /// Takes the game's lines a frame draws above the panel at `now`, at
    /// most `most`: in the log view those that came since the frame before,
    /// in the panel view none. The first frame after the view switched is
    /// fresh, and the log view then starts from the newest of the lines
    /// kept in every view instead. A line that came again and has stayed
    /// away a second, or any once the run ended, first gets its row of how
    /// many more times.
    pub(crate) fn take_above(&mut self, most: usize, now: Duration) -> Taken {
        let over = self.ending.is_some()
            || self
                .run
                .as_ref()
                .is_some_and(|run| now.saturating_sub(run.last) >= FOLD_AFTER);
        if over {
            self.fold();
        }
        self.kept
            .take(most, self.lines.is_some_and(|lines| lines.log))
    }

    /// How the game's lines show while the game runs, when they are kept:
    /// before the game starts there is no log to show, and once the run
    /// ended the whole panel stays as its summary.
    pub(crate) fn log_lines(&self) -> Option<Lines> {
        self.lines
            .filter(|_| self.started.is_some() && self.ending.is_none())
    }

    /// Switches between the panel view and the log view while the game
    /// runs, when L switches them; the next frame is fresh.
    pub(crate) fn switch(&mut self) {
        if self.log_lines().is_some_and(|lines| lines.key)
            && let Some(lines) = &mut self.lines
        {
            lines.log = !lines.log;
            self.kept.switched = true;
        }
    }

    /// Takes what the stages of the warm before play do at `now`,
    /// `glances`: the pipelines row follows its pipelines until the game
    /// starts, and a busy row of the feed says what it does and how far it
    /// got; a look after the warm ended changes nothing.
    pub(crate) fn warming(&mut self, glances: &[Glance], now: Duration) {
        if self.warm.over() {
            return;
        }
        if let Some(pipelines) = glances
            .iter()
            .find(|glance| glance.name == crate::warm::PIPELINES)
        {
            match pipelines.mark {
                Mark::Waiting => self.warm = Warm::Next,
                Mark::Busy => {
                    self.warm = Warm::Building {
                        done: pipelines.done,
                        total: pipelines.total,
                        rate: pipelines.rate,
                    };
                }
                _ => {}
            }
        }
        if let Some(doing) = &self.warm_doing {
            self.feed
                .set(WARM, Mark::Busy, now, doing.what.clone(), String::new());
        } else if let Some(busy) = glances.iter().find(|glance| glance.mark == Mark::Busy) {
            let text = match busy.name {
                crate::warm::SHADERS => "translating shaders ahead of play",
                crate::warm::RECORD => "recording the book of pipelines",
                crate::warm::BOOK => "reading the book of pipelines",
                crate::warm::LIBRARY => "keeping the pipelines built for the next start",
                _ => "building pipelines ahead of play",
            };
            let counted = matches!(busy.name, crate::warm::SHADERS | crate::warm::PIPELINES);
            let detail = if busy.total == 0 || !counted {
                String::new()
            } else {
                progress::part(busy.unit, busy.done, busy.total)
            };
            self.feed.set(WARM, Mark::Busy, now, text, detail);
        }
    }

    /// Whether the warm before play is under way.
    pub(crate) const fn warming_now(&self) -> bool {
        self.warm.under_way()
    }
}

/// What the warm before play does between its stages: the step it leads
/// to, what it does, and the run's time it began at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Doing {
    /// The step it leads to.
    pub(crate) label: &'static str,
    /// What it does.
    pub(crate) what: String,
    /// The run's time it began at.
    pub(crate) since: Duration,
}

/// How the card's memory reads against its budget.
pub(crate) fn card_strain(card: &Gauge) -> Strain {
    let fraction = card.fraction(false);
    if fraction > 1.0 {
        Strain::Over
    } else if fraction >= 0.95 {
        Strain::High
    } else {
        Strain::Fine
    }
}

/// How the game's memory reads against the PC's: high from 85 %.
pub(crate) fn memory_strain(memory: &Gauge) -> Strain {
    if memory.fraction(false) >= 0.85 {
        Strain::High
    } else {
        Strain::Fine
    }
}

/// How commit reads against its limit: high under 4 GiB left, over under
/// 2 GiB.
pub(crate) fn commit_strain(commit: &Gauge) -> Strain {
    let left = commit.limit.saturating_sub(commit.used);
    if commit.limit == 0 || left >= COMMIT_LOW {
        Strain::Fine
    } else if left >= COMMIT_SHORT {
        Strain::High
    } else {
        Strain::Over
    }
}

/// `milliseconds` in whole microseconds.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a frame interval between zero and a second"
)]
fn micros(milliseconds: f64) -> u64 {
    (milliseconds * 1000.0).round() as u64
}
