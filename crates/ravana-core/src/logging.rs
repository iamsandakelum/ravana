//! Tracing setup shared by the binaries, filtered by `RAVANA_LOG`.
//!
//! Console lines read `  12.345  INFO   bind       message  key=value`, in
//! the panels' tones when the launcher says the console takes colour: the
//! time, the component and the fields' names quiet, the level in its own
//! tone. The log file gets the same layout without colour codes. Under the
//! launcher's live panel, events go to its relay instead of the console:
//! information and above, whatever `RAVANA_LOG` asks of the file; the panel
//! draws them above itself with [`rows`], wrapped to the console under their
//! message.
//!
//! The log file is written by a thread of its own (`writer`): a thread that
//! logs hands its line over through a bounded queue and never waits on the
//! file, so a disk that holds up a write holds up no thread of the game's;
//! a line that finds the queue full is left out and counted. As the process
//! ends, panics or reports a crash, [`flush`] gives the lines handed over a
//! short while to reach the file. `RAVANA_LOG_QUEUE=0` writes each line into
//! the file where it is logged, under the file's lock.
//!
//! Logs stay small. A place in the code that logs the same line over and
//! over is held back after a burst of 64 lines to four a second, and the
//! next line it logs says how many were left out (`RAVANA_LOG_ALL=1` keeps
//! every line, as a traced frame's draws want). A log file takes
//! 512 MiB at most, and before a run the logs folder keeps only the newest
//! ten game logs and 4 GiB of files ([`prune`]).

use std::cell::Cell;
use std::collections::HashMap;
use std::fmt;
use std::fmt::Write as _;
use std::fs::{File, OpenOptions};
use std::path::Path;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use tracing::callsite::Identifier;
use tracing::field::{Field, Visit};
use tracing::{Event, Level, Subscriber};
use tracing_subscriber::EnvFilter;
use tracing_subscriber::Layer as _;
use tracing_subscriber::filter::LevelFilter;
use tracing_subscriber::fmt::format::{DefaultFields, Writer};
use tracing_subscriber::fmt::{FmtContext, FormatEvent, FormatFields, MakeWriter};
use tracing_subscriber::layer::{Context, SubscriberExt};
use tracing_subscriber::registry::LookupSpan;
use tracing_subscriber::util::SubscriberInitExt;

use crate::panel::{self, COLOURED, PLAIN, Palette, Piece, Tone};
use crate::switches::{Flag, Rule};
use crate::{CoreError, CoreResult, relay};

mod writer;

pub use writer::flush;

/// How long the lines handed to the log file's writer are given to reach
/// the file as the process ends, panics or reports a crash.
pub const LAST_LINES: Duration = Duration::from_millis(500);

/// Whether the log file is written by a thread of its own:
/// `RAVANA_LOG_QUEUE`, on unless 0.
static QUEUED: Flag = Flag::new("RAVANA_LOG_QUEUE", Rule::OnUnlessZero);

/// The variable the launcher sets for the game: 1 when the console it hands
/// the game takes colour, so that the game's lines there are coloured.
pub const COLOUR: &str = "RAVANA_LOG_COLOUR";

/// The columns of a line's time: its seconds, right-aligned, and
/// milliseconds.
const TIME: usize = 9;

/// The columns of a line's level word.
const LEVEL: usize = 5;

/// The columns of a line's component.
const COMPONENT: usize = 10;

/// The spaces between a line's parts, and before each field.
const GAP: usize = 2;

/// The fewest columns a line's text is given beside what comes before it;
/// with less, a line's head has a line of its own and further lines start
/// at the first column.
const TEXT_LEAST: usize = 8;

/// A unit a line wraps whole: the spaces before it, and its pieces.
type Unit = (usize, Vec<Piece>);

/// Where lines go besides the file.
#[derive(Debug, Clone)]
pub enum Lines {
    /// To standard error, as they are logged.
    Console,
    /// To the launcher's live panel, through its relay.
    Relay(relay::Sender),
    /// Nowhere.
    Nowhere,
}

/// How logging is set up.
#[derive(Debug, Clone)]
pub struct LogOptions<'a> {
    /// The filter used when `RAVANA_LOG` is unset or invalid, such as `"info"`.
    pub default_filter: &'a str,
    /// A file that receives every line as well, appended to.
    pub file: Option<&'a Path>,
    /// Where lines go besides the file.
    pub lines: Lines,
    /// Whether lines on the console are coloured, as the launcher decides
    /// for the console it hands down ([`colour_asked`]).
    pub colour: bool,
    /// When logging started, for the elapsed-time column.
    pub start: Instant,
}

/// The layer writing every line to the log file.
type FileLayer<S> = tracing_subscriber::fmt::Layer<S, DefaultFields, Layout, FileWriter>;

/// Lines one place in the code may log at once before it is held back.
const BURST: f64 = 64.0;

/// Lines a place in the code held back may log each second.
const PER_SECOND: f64 = 4.0;

/// The most bytes one log file takes; lines past them are left out.
const FILE_MOST: u64 = 512 << 20;

/// Game logs the logs folder keeps before a run, the newest.
const LOGS_KEPT: usize = 10;

/// The most bytes of files the logs folder keeps before a run, the newest.
const FOLDER_MOST: u64 = 4 << 30;

/// When the throttle's clock started.
static CLOCK: LazyLock<Instant> = LazyLock::new(Instant::now);

/// Of one place in the code: the lines it may log now, when that was
/// worked out (seconds on [`CLOCK`]), and the lines left out since its last
/// one.
type Site = (f64, f64, u64);

/// Every place in the code that logged, by its call site.
static SITES: LazyLock<Mutex<HashMap<Identifier, Site>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

thread_local! {
    /// Lines left out before the line this thread is logging now.
    static LEFT_OUT: Cell<u64> = const { Cell::new(0) };
    /// Whether every line this thread logs is kept for now, by
    /// [`keeping_all`].
    static KEEPING: Cell<bool> = const { Cell::new(false) };
}

/// Whether every line is kept: `RAVANA_LOG_ALL` set to anything but 0.
fn keeps_all() -> bool {
    static ALL: LazyLock<bool> =
        LazyLock::new(|| std::env::var_os("RAVANA_LOG_ALL").is_some_and(|value| value != "0"));
    *ALL
}

/// Runs `work` with every line this thread logs in it kept, however many
/// come from one place: for a report that is one burst by design, as
/// every thread's stack is.
pub fn keeping_all<T>(work: impl FnOnce() -> T) -> T {
    let before = KEEPING.replace(true);
    let result = work();
    KEEPING.set(before);
    result
}

/// Whether a line from `site` is logged now, given the lines it may log and
/// `now`; counts it left out when not, and notes for the formatter how many
/// were left out before it when it is.
fn admit(site: Identifier, now: f64) -> bool {
    let mut sites = SITES.lock().unwrap_or_else(PoisonError::into_inner);
    let entry = sites.entry(site).or_insert((BURST, now, 0));
    entry.0 = (entry.0 + (now - entry.1) * PER_SECOND).min(BURST);
    entry.1 = now;
    if entry.0 < 1.0 {
        entry.2 += 1;
        return false;
    }
    entry.0 -= 1.0;
    LEFT_OUT.set(std::mem::take(&mut entry.2));
    true
}

/// Holds back places in the code that log the same line over and over.
#[derive(Debug, Clone, Copy)]
struct Throttle;

impl<S: Subscriber> tracing_subscriber::Layer<S> for Throttle {
    /// Whether the event's place in the code may log it now.
    fn event_enabled(&self, event: &Event<'_>, _context: Context<'_, S>) -> bool {
        if keeps_all() || KEEPING.get() {
            LEFT_OUT.set(0);
            return true;
        }
        admit(event.metadata().callsite(), CLOCK.elapsed().as_secs_f64())
    }
}

/// A log file that stops taking lines once it holds [`FILE_MOST`] bytes,
/// after one last line saying so.
#[derive(Debug)]
pub(crate) struct Capped {
    /// The file.
    file: File,
    /// Bytes it holds.
    written: u64,
    /// Whether it is full.
    full: bool,
}

impl Capped {
    /// `file`, holding `written` bytes already.
    fn new(file: File, written: u64) -> Self {
        Self {
            file,
            written,
            full: written >= FILE_MOST,
        }
    }
}

impl std::io::Write for Capped {
    /// Writes `bytes` while the file has room; afterwards takes them and
    /// drops them.
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if self.full {
            return Ok(bytes.len());
        }
        let length = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        if self.written.saturating_add(length) > FILE_MOST {
            self.full = true;
            self.file.write_all(
                b"the log reached its size limit; the rest of this run's lines are left out\n",
            )?;
            return Ok(bytes.len());
        }
        self.file.write_all(bytes)?;
        self.written += length;
        Ok(bytes.len())
    }

    /// Flushes the file.
    fn flush(&mut self) -> std::io::Result<()> {
        self.file.flush()
    }
}

/// Where the log file's lines go.
#[derive(Debug)]
enum FileWriter {
    /// Through a bounded queue to a thread of their own.
    Queued(writer::Queue),
    /// Into the file where they are logged, under its lock.
    Direct(Mutex<Capped>),
}

impl FileWriter {
    /// Through a bounded queue to a thread of their own that writes them to
    /// `file`, its own lines timed from `start`; into `file` where they are
    /// logged with `RAVANA_LOG_QUEUE=0` or when no thread can start.
    fn new(file: Capped, start: Instant) -> Self {
        if !QUEUED.on() {
            return Self::Direct(Mutex::new(file));
        }
        match writer::Queue::start(file, writer::QUEUE, start) {
            Ok(queue) => Self::Queued(queue),
            Err(file) => Self::Direct(Mutex::new(file)),
        }
    }

    /// The counts and thread of its writer, when it has one.
    fn shared(&self) -> Option<Arc<writer::Shared>> {
        match self {
            Self::Queued(queue) => Some(queue.shared()),
            Self::Direct(_) => None,
        }
    }
}

impl<'a> MakeWriter<'a> for FileWriter {
    type Writer = FileLine<'a>;

    /// The way of one line: handed over, or written under the file's lock.
    fn make_writer(&'a self) -> FileLine<'a> {
        match self {
            Self::Queued(queue) => FileLine::Queued(queue),
            Self::Direct(file) => {
                FileLine::Direct(file.lock().unwrap_or_else(PoisonError::into_inner))
            }
        }
    }
}

/// One line on its way to the log file.
#[derive(Debug)]
enum FileLine<'a> {
    /// Handed to the writer's thread.
    Queued(&'a writer::Queue),
    /// Written into the file, its lock held.
    Direct(MutexGuard<'a, Capped>),
}

impl std::io::Write for FileLine<'_> {
    /// Hands `bytes` over without waiting, or writes them into the file.
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        match self {
            Self::Queued(queue) => {
                queue.hand(bytes.to_vec());
                Ok(bytes.len())
            }
            Self::Direct(file) => file.write(bytes),
        }
    }

    /// Flushes the file when the line is written into it.
    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            Self::Queued(_) => Ok(()),
            Self::Direct(file) => file.flush(),
        }
    }
}

/// Has a panic, after its own report, give the log file's writer a short
/// while to write the lines handed over, as the process may end at once.
fn flush_on_panic() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        previous(info);
        flush(LAST_LINES);
    }));
}

/// Keeps the logs folder `dir` small before a run: its ten newest game
/// logs and, of everything in it, the newest files up to 4 GiB; the rest
/// is deleted. Files it cannot delete, such as a log a game still writes,
/// stay.
pub fn prune(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(std::time::SystemTime, u64, std::path::PathBuf)> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let meta = entry.metadata().ok()?;
            if !meta.is_file() {
                return None;
            }
            Some((meta.modified().ok()?, meta.len(), entry.path()))
        })
        .collect();
    files.sort_by_key(|file| std::cmp::Reverse(file.0));
    let (mut bytes, mut logs) = (0_u64, 0_usize);
    for (_, length, path) in files {
        let game_log = path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with("game-"))
            && path
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("log"));
        bytes = bytes.saturating_add(length);
        logs += usize::from(game_log);
        if bytes > FOLDER_MOST || (game_log && logs > LOGS_KEPT) {
            let _ = std::fs::remove_file(&path);
        }
    }
}

/// Ravana's line layout.
#[derive(Debug, Clone, Copy)]
struct Layout {
    /// Whether to emit colour codes.
    colour: bool,
    /// When logging started, for the elapsed-time column.
    start: Instant,
}

/// An event's message and its other fields.
#[derive(Debug, Default)]
pub(crate) struct Fields {
    /// The `message` field.
    pub(crate) message: String,
    /// Every other field as `(name, value)`.
    pub(crate) others: Vec<(&'static str, String)>,
}

impl Visit for Fields {
    /// Records a field through its `Debug` form.
    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        if field.name() == "message" {
            self.message = format!("{value:?}");
        } else {
            self.others.push((field.name(), format!("{value:?}")));
        }
    }

    /// Records a string field without quotes.
    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "message" {
            value.clone_into(&mut self.message);
        } else {
            self.others.push((field.name(), value.to_owned()));
        }
    }
}

impl<S, N> FormatEvent<S, N> for Layout
where
    S: Subscriber + for<'lookup> LookupSpan<'lookup>,
    N: for<'writer> FormatFields<'writer> + 'static,
{
    /// Writes one line: elapsed time, level, component, message, fields.
    fn format_event(
        &self,
        _context: &FmtContext<'_, S, N>,
        mut writer: Writer<'_>,
        event: &Event<'_>,
    ) -> fmt::Result {
        let mut fields = Fields::default();
        event.record(&mut fields);
        let left_out = LEFT_OUT.get();
        if left_out > 0 {
            fields.others.push(("left_out", left_out.to_string()));
        }
        let text = line(
            self.start.elapsed(),
            *event.metadata().level(),
            event.metadata().target(),
            &fields.message,
            fields
                .others
                .iter()
                .map(|(name, value)| (*name, value.as_str())),
            self.colour,
        );
        writeln!(writer, "{text}")
    }
}

/// A log line, without its line break: `elapsed` since logging started,
/// the level of `level`, the component of `target`, `message` and
/// `fields`; coloured when `colour`, in the panels' tones: the time, the
/// component and each field's name quiet, the level in its own tone, no
/// badge and no background.
pub fn line<'a>(
    elapsed: Duration,
    level: Level,
    target: &str,
    message: &str,
    fields: impl Iterator<Item = (&'a str, &'a str)>,
    colour: bool,
) -> String {
    let palette = if colour { &COLOURED } else { &PLAIN };
    let word = level_word(level);
    let mut out = format!(
        "{}  {}{}  {} {message}",
        palette.paint(Tone::Quiet, &time(elapsed)),
        palette.paint(level_tone(level), word),
        " ".repeat(LEVEL - word.len()),
        palette.paint(Tone::Quiet, &format!("{:<COMPONENT$}", component(target))),
    );
    for (name, value) in fields {
        let _ = write!(
            out,
            "  {}{value}",
            palette.paint(Tone::Quiet, &format!("{name}="))
        );
    }
    out
}

/// The last path segment of a target, such as `bind` for `ravana_runtime::bind`.
fn component(target: &str) -> &str {
    target.rsplit("::").next().unwrap_or(target)
}

/// A line's time, `elapsed` since logging started: seconds right-aligned
/// in five columns, then milliseconds.
fn time(elapsed: Duration) -> String {
    format!("{:>5}.{:03}", elapsed.as_secs(), elapsed.subsec_millis())
}

/// The word of `level`, five letters at most.
const fn level_word(level: Level) -> &'static str {
    match level {
        Level::ERROR => "ERROR",
        Level::WARN => "WARN",
        Level::INFO => "INFO",
        Level::DEBUG => "DEBUG",
        Level::TRACE => "TRACE",
    }
}

/// The tone of `level`'s word: errors in the failed tone, warnings in the
/// warning tone, information in the accent, the rest quiet.
const fn level_tone(level: Level) -> Tone {
    match level {
        Level::ERROR => Tone::Failed,
        Level::WARN => Tone::Warning,
        Level::INFO => Tone::Accent,
        Level::DEBUG | Level::TRACE => Tone::Quiet,
    }
}

/// Whether the launcher asked for coloured lines on the console it handed
/// down, through [`COLOUR`].
pub fn colour_asked() -> bool {
    std::env::var_os(COLOUR).is_some_and(|value| value == "1")
}

/// A line of a log as the view above a live panel draws it: when it was
/// logged, its level, the part of the program that logged it, its message
/// and its fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Logged {
    /// When it was logged, since logging began.
    pub elapsed: Duration,
    /// Its level.
    pub level: Level,
    /// The part of the program that logged it.
    pub component: String,
    /// Its message.
    pub message: String,
    /// Its fields, each a name and a value.
    pub fields: Vec<(String, String)>,
}

impl Logged {
    /// The line `target` logged at `level`, `elapsed` in, with `message`
    /// and `fields`, each put on one line and cleaned to one column a
    /// character.
    pub fn new<'a>(
        elapsed: Duration,
        level: Level,
        target: &str,
        message: &str,
        fields: impl Iterator<Item = (&'a str, &'a str)>,
    ) -> Self {
        Self {
            elapsed,
            level,
            component: flat(component(target)),
            message: flat(message),
            fields: fields
                .map(|(name, value)| (flat(name), flat(value)))
                .collect(),
        }
    }

    /// Whether `other` says the same, whenever it was logged: the same
    /// level, component, message and fields.
    pub fn same(&self, other: &Self) -> bool {
        self.level == other.level
            && self.component == other.component
            && self.message == other.message
            && self.fields == other.fields
    }
}

/// `logged` drawn above a live panel on a console `columns` wide, no line
/// reaching its last column: the time quietly in nine columns, the level
/// word in its tone in five, the component quietly in ten, then the message
/// and the fields, each field's name quiet, two spaces between the parts.
/// A line wider than the console wraps at spaces, each further line under
/// the message's first column; a field breaks only when it is wider than
/// the room, and nothing is cut. On a console too narrow for a frame the
/// component goes, and further lines start under the level.
pub fn rows(logged: &Logged, columns: usize, palette: &Palette) -> Vec<String> {
    let mut head = vec![
        (Tone::Quiet, time(logged.elapsed)),
        gap(),
        (
            level_tone(logged.level),
            format!("{:<LEVEL$}", level_word(logged.level)),
        ),
        gap(),
    ];
    let indent = if panel::frame_width(columns).is_some() {
        head.push((Tone::Quiet, format!("{:<COMPONENT$}", logged.component)));
        head.push(gap());
        panel::pieces_width(&head)
    } else {
        TIME + GAP
    };
    let mut units = words(&logged.message, Tone::Plain);
    units.extend(logged.fields.iter().map(|(name, value)| {
        (
            GAP,
            vec![
                (Tone::Quiet, format!("{name}=")),
                (Tone::Plain, value.clone()),
            ],
        )
    }));
    laid(head, indent, units, columns, palette)
}

/// The quiet row under a line that came `count` more times, set in as the
/// line's further lines are, for a console `columns` wide.
pub fn again(count: u64, columns: usize, palette: &Palette) -> Vec<String> {
    let indent = indent(columns);
    let text = format!(
        "the same line {}",
        panel::counted(count, "more time", "more times")
    );
    let head = if indent + TEXT_LEAST <= usable(columns) {
        vec![(Tone::Plain, " ".repeat(indent))]
    } else {
        Vec::new()
    };
    laid(head, indent, words(&text, Tone::Quiet), columns, palette)
}

/// `text`, a line that came as it was, for a console `columns` wide: from
/// the first column, wrapped at spaces with further lines under a line's
/// message, nothing cut.
pub fn raw_rows(text: &str, columns: usize, palette: &Palette) -> Vec<String> {
    laid(
        Vec::new(),
        indent(columns),
        words(text, Tone::Plain),
        columns,
        palette,
    )
}

/// The column further lines start at on a console `columns` wide: under a
/// line's message, or under its level on a console too narrow for a frame.
fn indent(columns: usize) -> usize {
    if panel::frame_width(columns).is_some() {
        TIME + GAP + LEVEL + GAP + COMPONENT + GAP
    } else {
        TIME + GAP
    }
}

/// The columns a line may take on a console `columns` wide: all but its
/// last, so that the console never wraps it.
fn usable(columns: usize) -> usize {
    columns.saturating_sub(1).max(1)
}

/// `text` on one line, its line breaks and tabs made spaces, cleaned to
/// one column a character.
fn flat(text: &str) -> String {
    panel::clean(&text.replace(['\r', '\n', '\t'], " "))
}

/// The spaces between a line's parts.
fn gap() -> Piece {
    (Tone::Plain, " ".repeat(GAP))
}

/// The words of `text` in `tone`, each a unit a space after the one
/// before.
fn words(text: &str, tone: Tone) -> Vec<Unit> {
    text.split(' ')
        .filter(|word| !word.is_empty())
        .map(|word| (1, vec![(tone, word.to_owned())]))
        .collect()
}

/// `units` laid after `head` in lines for a console `columns` wide, none
/// reaching its last column: each unit on the line it fits on, the spaces
/// before it left out at a line's start, further lines `indent` columns
/// in, and a unit wider than a whole line broken where the line ends. A
/// head that leaves too little room for text has a line of its own, and
/// further lines start at the first column when the indent leaves too
/// little.
fn laid(
    head: Vec<Piece>,
    indent: usize,
    units: Vec<Unit>,
    columns: usize,
    palette: &Palette,
) -> Vec<String> {
    let width = usable(columns);
    let indent = if indent + TEXT_LEAST > width {
        0
    } else {
        indent
    };
    let set_in = || -> Vec<Piece> {
        if indent == 0 {
            Vec::new()
        } else {
            vec![(Tone::Plain, " ".repeat(indent))]
        }
    };
    let mut done: Vec<Vec<Piece>> = Vec::new();
    let head_width = panel::pieces_width(&head);
    let (mut line, mut room) = if head_width + TEXT_LEAST <= width || units.is_empty() {
        (head, width.saturating_sub(head_width))
    } else {
        done.push(head);
        (set_in(), width - indent)
    };
    let mut used = 0;
    for (before, pieces) in units {
        let size = panel::pieces_width(&pieces);
        let before = if used == 0 { 0 } else { before };
        if used + before + size <= room {
            if before > 0 {
                line.push((Tone::Plain, " ".repeat(before)));
            }
            line.extend(pieces);
            used += before + size;
            continue;
        }
        if used > 0 {
            done.push(std::mem::replace(&mut line, set_in()));
            room = width - indent;
        }
        let mut rest = pieces;
        while panel::pieces_width(&rest) > room {
            let tail = split_off(&mut rest, room);
            line.extend(rest);
            done.push(std::mem::replace(&mut line, set_in()));
            room = width - indent;
            rest = tail;
        }
        used = panel::pieces_width(&rest);
        line.extend(rest);
    }
    done.push(line);
    done.iter()
        .map(|line| panel::fit(line, width, palette).trim_end().to_owned())
        .collect()
}

/// Splits `pieces` after `at` columns: they keep the first `at`, each
/// glyph in its tone, and the rest comes back.
fn split_off(pieces: &mut Vec<Piece>, at: usize) -> Vec<Piece> {
    let mut kept = 0;
    let mut rest = Vec::new();
    for (tone, text) in std::mem::take(pieces) {
        let width = text.chars().count();
        if kept >= at {
            rest.push((tone, text));
        } else if kept + width <= at {
            kept += width;
            pieces.push((tone, text));
        } else {
            pieces.push((tone, text.chars().take(at - kept).collect()));
            rest.push((tone, text.chars().skip(at - kept).collect()));
            kept = at;
        }
    }
    rest
}

/// The filter `RAVANA_LOG` sets, else `default`.
fn filter(default: &str) -> EnvFilter {
    EnvFilter::try_from_env("RAVANA_LOG").unwrap_or_else(|_| EnvFilter::new(default))
}

/// Installs the global tracing subscriber, the log file written by a thread
/// of its own unless `RAVANA_LOG_QUEUE=0`, and a panic's hook giving it its
/// last lines. A second call keeps the first subscriber and succeeds.
///
/// # Errors
///
/// Returns [`CoreError::Io`] when the log file cannot be opened.
pub fn init(options: &LogOptions<'_>) -> CoreResult<()> {
    let start = options.start;
    let file = match options.file {
        Some(path) => {
            let file = OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
                .map_err(|source| CoreError::Io {
                    action: "open",
                    path: path.to_path_buf(),
                    source,
                })?;
            let written = file.metadata().map_or(0, |meta| meta.len());
            Some(FileWriter::new(Capped::new(file, written), start))
        }
        None => None,
    };
    let shared = file.as_ref().and_then(FileWriter::shared);
    let installed = match &options.lines {
        Lines::Console => {
            let console_layer = tracing_subscriber::fmt::layer()
                .event_format(Layout {
                    colour: options.colour,
                    start,
                })
                .with_writer(std::io::stderr);
            tracing_subscriber::registry()
                .with(filter(options.default_filter))
                .with(Throttle)
                .with(console_layer)
                .with(file_layer(file, start))
                .try_init()
        }
        Lines::Relay(sender) => tracing_subscriber::registry()
            .with(Throttle)
            .with(file_layer(file, start).with_filter(filter(options.default_filter)))
            .with(relay::Layer::new(sender.clone(), start).with_filter(LevelFilter::INFO))
            .try_init(),
        Lines::Nowhere => tracing_subscriber::registry()
            .with(filter(options.default_filter))
            .with(Throttle)
            .with(file_layer(file, start))
            .try_init(),
    }
    .is_ok();
    if installed && let Some(shared) = shared {
        writer::keep(shared);
        flush_on_panic();
    }
    Ok(())
}

/// The layer writing every line to `file`, when there is one, timed from
/// `start`.
fn file_layer<S>(file: Option<FileWriter>, start: Instant) -> Option<FileLayer<S>>
where
    S: Subscriber + for<'span> LookupSpan<'span>,
{
    file.map(|file| {
        tracing_subscriber::fmt::layer()
            .event_format(Layout {
                colour: false,
                start,
            })
            .with_writer(file)
    })
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tracing::Level;

    use super::{
        BURST, Capped, FILE_MOST, FileWriter, KEEPING, LEFT_OUT, LEVEL, Logged, PER_SECOND, admit,
        again, component, file_layer, keeping_all, level_tone, level_word, line, prune, raw_rows,
        rows, writer,
    };
    use crate::panel::{COLOURED, NARROWEST, PLAIN, Tone, WIDEST, visible_width};

    /// `line` without its colour codes.
    fn visible(line: &str) -> String {
        let mut out = String::new();
        let mut escaped = false;
        for glyph in line.chars() {
            match (escaped, glyph) {
                (false, '\x1b') => escaped = true,
                (true, glyph) if glyph.is_ascii_alphabetic() => escaped = false,
                (true, _) => {}
                (false, glyph) => out.push(glyph),
            }
        }
        out
    }

    /// `text` without its spaces.
    fn packed(text: &str) -> String {
        text.chars().filter(|glyph| *glyph != ' ').collect()
    }

    /// A warning too long for one line: a long message, a field with spaces
    /// in its value, a path and a field wider than any console's line.
    fn long_line() -> Logged {
        let blob = "x".repeat(150);
        Logged::new(
            Duration::from_millis(41_207),
            Level::WARN,
            "ravana_graphics::d3d12",
            "the graphics device was lost while the game drew its world, and frames \
             stopped coming for a while",
            [
                ("reason", "0x887a0007"),
                ("state", "not known at all"),
                (
                    "path",
                    r"C:\Users\you\AppData\Local\Ravana\cache\images\0123456789abcdef-v5\game_scarlett_master.exe",
                ),
                ("blob", blob.as_str()),
            ]
            .into_iter(),
        )
    }

    /// Lines read as the console and the file show them: without colour as
    /// they always have, so that the log file keeps its layout, and with
    /// colour in the panels' tones, without badges.
    #[test]
    fn lines_read() {
        let fields = [("ravana", "107"), ("missing", "0")];
        assert_eq!(
            line(
                Duration::from_millis(39),
                Level::INFO,
                "imports",
                "the executable's imports are bound",
                fields.into_iter(),
                false
            ),
            "    0.039  INFO   imports    the executable's imports are bound  ravana=107  missing=0"
        );
        let coloured = line(
            Duration::from_millis(12_345),
            Level::WARN,
            "ravana_runtime::bind",
            "late",
            [("why", "x")].into_iter(),
            true,
        );
        assert_eq!(
            coloured,
            "\x1b[90m   12.345\x1b[0m  \x1b[33mWARN\x1b[0m   \x1b[90mbind      \x1b[0m late  \
             \x1b[90mwhy=\x1b[0mx"
        );
        assert_eq!(
            visible(&coloured),
            "   12.345  WARN   bind       late  why=x"
        );
    }

    /// Components are the last path segment.
    #[test]
    fn components() {
        assert_eq!(component("ravana_runtime::bind"), "bind");
        assert_eq!(component("ravana"), "ravana");
    }

    /// Every level's word fits its column, errors red, warnings yellow,
    /// information cyan and the rest grey.
    #[test]
    fn levels_fit() {
        for level in [
            Level::ERROR,
            Level::WARN,
            Level::INFO,
            Level::DEBUG,
            Level::TRACE,
        ] {
            assert!(level_word(level).len() <= LEVEL);
        }
        assert_eq!(COLOURED.of(level_tone(Level::ERROR)), "\x1b[31m");
        assert_eq!(COLOURED.of(level_tone(Level::WARN)), "\x1b[33m");
        assert_eq!(COLOURED.of(level_tone(Level::INFO)), "\x1b[36m");
        assert_eq!(level_tone(Level::DEBUG), Tone::Quiet);
        assert_eq!(level_tone(Level::TRACE), Tone::Quiet);
    }

    /// A line wider than the console wraps under its message at every
    /// width a frame takes, coloured or not: no row reaches the console's
    /// last column, none goes on from its first, a field is kept whole
    /// unless it is wider than the room, and nothing is cut. On a console
    /// too narrow for a frame the component goes and further lines start
    /// under the level.
    #[test]
    fn log_lines_wrap_under_the_message() {
        let logged = long_line();
        let every = |component: &str| {
            packed(&format!(
                "41.207WARN{component}{}reason=0x887a0007state=not known at allpath={}blob={}",
                logged.message, logged.fields[2].1, logged.fields[3].1
            ))
        };
        for columns in NARROWEST + 1..=WIDEST + 1 {
            for palette in [&COLOURED, &PLAIN] {
                let lines = rows(&logged, columns, palette);
                assert!(lines.len() > 1, "{columns}");
                for (index, line) in lines.iter().enumerate() {
                    assert!(visible_width(line) < columns, "{columns}: {line}");
                    if index > 0 {
                        assert!(
                            visible(line).starts_with(&" ".repeat(30)),
                            "{columns}: {line}"
                        );
                    }
                }
                let shown: Vec<String> = lines.iter().map(|line| visible(line)).collect();
                assert!(shown[0].starts_with("   41.207  WARN   d3d12       the graphics"));
                assert!(shown.iter().any(|line| line.contains("reason=0x887a0007")));
                assert!(
                    shown
                        .iter()
                        .any(|line| line.contains("state=not known at all"))
                );
                assert_eq!(packed(&shown.concat()), every("d3d12"), "{columns}");
            }
        }
        for columns in 30..=NARROWEST {
            let lines: Vec<String> = rows(&logged, columns, &PLAIN)
                .iter()
                .map(|line| visible(line))
                .collect();
            assert!(lines[0].starts_with("   41.207  WARN   the"), "{columns}");
            for line in &lines[1..] {
                assert!(line.starts_with(&" ".repeat(11)), "{columns}: {line}");
                assert!(line.chars().count() < columns, "{columns}: {line}");
            }
            assert_eq!(packed(&lines.concat()), every(""), "{columns}");
        }
        for columns in 1..=WIDEST {
            for line in rows(&logged, columns, &COLOURED) {
                assert!(visible_width(&line) < columns.max(2), "{columns}: {line}");
            }
        }
    }

    /// The row under a folded line says how many more times it came, set in
    /// under the message; a line that came as it was wraps the same way.
    #[test]
    fn folds_and_raw_lines_read() {
        assert_eq!(
            again(11, 81, &PLAIN),
            [format!("{}the same line 11 more times", " ".repeat(30))]
        );
        assert_eq!(
            again(1, 60, &PLAIN),
            [format!("{}the same line 1 more time", " ".repeat(11))]
        );
        let text = "thread 'main' panicked at src\\lib.rs:1:1: the runtime could not go on \
                    because the graphics device was lost while the game drew its world";
        let lines = raw_rows(text, 81, &PLAIN);
        assert!(lines[0].starts_with("thread 'main' panicked"));
        for line in &lines[1..] {
            assert!(line.starts_with(&" ".repeat(30)), "{line}");
        }
        assert_eq!(packed(&lines.concat()), packed(text));
    }

    /// A place in the code that logs over and over is held back after its
    /// burst, gets lines back as time passes, and its next line counts
    /// those left out.
    #[test]
    fn repeating_lines_are_held_back() {
        static SITE: tracing::callsite::DefaultCallsite =
            tracing::callsite::DefaultCallsite::new(&META);
        static META: tracing::Metadata<'static> = tracing::metadata!(
            name: "test",
            target: "ravana_core::logging",
            level: Level::INFO,
            fields: &[],
            callsite: &SITE,
            kind: tracing::metadata::Kind::EVENT
        );
        let site = tracing::callsite::Identifier(&SITE);
        let burst = (0..200).filter(|_| admit(site.clone(), 0.0)).count();
        assert_eq!(f64::from(u32::try_from(burst).unwrap()), BURST);
        assert!(!admit(site.clone(), 0.0));
        assert!(admit(site.clone(), 1.0 / PER_SECOND));
        assert_eq!(LEFT_OUT.get(), 200 - 64 + 1);
        assert!(admit(site.clone(), 1.0));
        assert_eq!(LEFT_OUT.get(), 0);
    }

    /// A log file takes lines until its limit, then one line saying so, then
    /// none.
    #[test]
    fn logs_stop_at_their_limit() {
        use std::io::Write as _;
        let path = std::env::temp_dir().join(format!("ravana-capped-{}.log", std::process::id()));
        let file = std::fs::File::create(&path).unwrap();
        let mut capped = Capped::new(file, FILE_MOST - 8);
        capped.write_all(b"1234").unwrap();
        capped.write_all(b"56789").unwrap();
        capped.write_all(b"more").unwrap();
        drop(capped);
        let text = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert!(
            text.starts_with("1234the log reached its size limit"),
            "{text}"
        );
        assert!(!text.contains("more"));
    }

    /// Lines logged through the file's layer reach the file one line each,
    /// in the order logged, both through the writer's queue and written
    /// where they are logged.
    #[test]
    fn lines_reach_the_file_queued_or_not() {
        use tracing_subscriber::layer::SubscriberExt as _;
        for queued in [true, false] {
            let path = std::env::temp_dir().join(format!(
                "ravana-file-layer-{}-{queued}.log",
                std::process::id()
            ));
            let capped = Capped::new(std::fs::File::create(&path).unwrap(), 0);
            let start = std::time::Instant::now();
            let file = if queued {
                FileWriter::Queued(writer::Queue::start(capped, 64, start).unwrap())
            } else {
                FileWriter::Direct(std::sync::Mutex::new(capped))
            };
            let shared = file.shared();
            assert_eq!(shared.is_some(), queued);
            let subscriber = tracing_subscriber::registry().with(file_layer(Some(file), start));
            tracing::subscriber::with_default(subscriber, || {
                for index in 0..3 {
                    tracing::info!(target: "bind", index, "a line");
                }
            });
            if let Some(shared) = shared {
                assert!(shared.caught_up(Duration::from_secs(10)));
            }
            let text = std::fs::read_to_string(&path).unwrap();
            let _ = std::fs::remove_file(&path);
            let lines: Vec<&str> = text.lines().collect();
            assert_eq!(lines.len(), 3, "{text}");
            for (index, line) in lines.iter().enumerate() {
                assert!(line.contains("INFO") && line.contains("bind"), "{line}");
                assert!(line.ends_with(&format!("index={index}")), "{line}");
            }
        }
    }

    /// Pruning keeps the newest game logs and leaves other files under the
    /// folder's limit alone.
    #[test]
    fn pruning_keeps_the_newest_logs() {
        let dir = std::env::temp_dir().join(format!("ravana-prune-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for index in 0..14_u64 {
            let path = dir.join(format!("game-{index}.log"));
            std::fs::write(&path, b"x").unwrap();
            let when = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_000 + index);
            std::fs::File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(when)
                .unwrap();
        }
        std::fs::write(dir.join("frame-1-1.png"), b"png").unwrap();
        prune(&dir);
        let mut left: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(left.len(), 11, "{left:?}");
        assert!(left.contains(&String::from("frame-1-1.png")));
        assert!(left.contains(&String::from("game-13.log")));
        assert!(!left.contains(&String::from("game-3.log")));
    }

    /// Every line is kept inside `keeping_all`, nested or not, and only
    /// there.
    #[test]
    fn keeping_all_holds_inside_and_gives_back_what_was() {
        assert!(!KEEPING.get());
        let inside = keeping_all(|| (keeping_all(|| KEEPING.get()), KEEPING.get()));
        assert_eq!(inside, (true, true));
        assert!(!KEEPING.get());
    }
}
