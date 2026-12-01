//! Tracing setup shared by the binaries, filtered by `RAVANA_LOG`.
//!
//! Console lines read `  12.345  INFO   bind       message  key=value`, with
//! coloured level badges and dimmed fields when the console supports colour.
//! The log file gets the same layout without colour codes. Under the
//! launcher's live panel, events go to its relay instead of the console:
//! information and above, whatever `RAVANA_LOG` asks of the file.
//!
//! Logs stay small. A place in the code that logs the same line over and
//! over is held back after a burst of 64 lines to four a second, and the
//! next line it logs says how many were left out (`RAVANA_LOG_ALL=1`, or a
//! trace asked for with `RAVANA_TRACE`, keeps every line). A log file takes
//! 512 MiB at most, and before a run the logs folder keeps only the newest
//! ten game logs and 4 GiB of files ([`prune`]).

use std::cell::Cell;
use std::collections::HashMap;
use std::fmt;
use std::fmt::Write as _;
use std::fs::{File, OpenOptions};
use std::io::IsTerminal;
use std::path::Path;
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};

use tracing::callsite::Identifier;
use tracing::field::{Field, Visit};
use tracing::{Event, Level, Subscriber};
use tracing_subscriber::EnvFilter;
use tracing_subscriber::Layer as _;
use tracing_subscriber::filter::LevelFilter;
use tracing_subscriber::fmt::format::{DefaultFields, Writer};
use tracing_subscriber::fmt::{FmtContext, FormatEvent, FormatFields};
use tracing_subscriber::layer::{Context, SubscriberExt};
use tracing_subscriber::registry::LookupSpan;
use tracing_subscriber::util::SubscriberInitExt;

use crate::{CoreError, CoreResult, relay};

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
    /// When logging started, for the elapsed-time column.
    pub start: Instant,
}

/// The layer writing every line to the log file.
type FileLayer<S> = tracing_subscriber::fmt::Layer<S, DefaultFields, Layout, Mutex<Capped>>;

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
}

/// Whether every line is kept: `RAVANA_LOG_ALL` set to anything but 0, or a
/// trace asked for with `RAVANA_TRACE`.
fn keeps_all() -> bool {
    static ALL: LazyLock<bool> = LazyLock::new(|| {
        std::env::var_os("RAVANA_LOG_ALL").is_some_and(|value| value != "0")
            || std::env::var_os("RAVANA_TRACE").is_some()
    });
    *ALL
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
        if keeps_all() {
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
/// the badge of `level`, the component of `target`, `message` and
/// `fields`, coloured when `colour`.
pub fn line<'a>(
    elapsed: Duration,
    level: Level,
    target: &str,
    message: &str,
    fields: impl Iterator<Item = (&'a str, &'a str)>,
    colour: bool,
) -> String {
    let (seconds, millis) = (elapsed.as_secs(), elapsed.subsec_millis());
    let component = component(target);
    let (coloured, plain) = badge(level);
    let mut out = if colour {
        format!(
            "\x1b[2m{seconds:>5}.{millis:03}\x1b[0m {coloured} \x1b[36m{component:<10}\x1b[0m {message}"
        )
    } else {
        format!("{seconds:>5}.{millis:03} {plain} {component:<10} {message}")
    };
    for (name, value) in fields {
        if colour {
            let _ = write!(out, "  \x1b[2m{name}=\x1b[0m{value}");
        } else {
            let _ = write!(out, "  {name}={value}");
        }
    }
    out
}

/// The last path segment of a target, such as `bind` for `ravana_rt::bind`.
fn component(target: &str) -> &str {
    target.rsplit("::").next().unwrap_or(target)
}

/// The coloured and plain badges for `level`, each the same width.
fn badge(level: Level) -> (&'static str, &'static str) {
    match level {
        Level::ERROR => ("\x1b[1;97;41m ERROR \x1b[0m", " ERROR "),
        Level::WARN => ("\x1b[1;30;43m WARN  \x1b[0m", " WARN  "),
        Level::INFO => ("\x1b[1;30;46m INFO  \x1b[0m", " INFO  "),
        Level::DEBUG => ("\x1b[1;97;44m DEBUG \x1b[0m", " DEBUG "),
        Level::TRACE => ("\x1b[2m TRACE \x1b[0m", " TRACE "),
    }
}

/// Whether the console takes colour codes: standard error is a terminal and
/// `NO_COLOR` is unset.
fn console_has_colour() -> bool {
    std::io::stderr().is_terminal() && std::env::var_os("NO_COLOR").is_none()
}

/// The filter `RAVANA_LOG` sets, else `default`.
fn filter(default: &str) -> EnvFilter {
    EnvFilter::try_from_env("RAVANA_LOG").unwrap_or_else(|_| EnvFilter::new(default))
}

/// Installs the global tracing subscriber. A second call keeps the first
/// subscriber and succeeds.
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
            Some(Capped::new(file, written))
        }
        None => None,
    };
    let _already_installed = match &options.lines {
        Lines::Console => {
            let console_layer = tracing_subscriber::fmt::layer()
                .event_format(Layout {
                    colour: console_has_colour(),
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
    };
    Ok(())
}

/// The layer writing every line to `file`, when there is one, timed from
/// `start`.
fn file_layer<S>(file: Option<Capped>, start: Instant) -> Option<FileLayer<S>>
where
    S: Subscriber + for<'span> LookupSpan<'span>,
{
    file.map(|file| {
        tracing_subscriber::fmt::layer()
            .event_format(Layout {
                colour: false,
                start,
            })
            .with_writer(Mutex::new(file))
    })
}

/// A boxed banner with `title` and aligned `(label, value)` rows, coloured
/// when the console takes colour.
pub fn banner(title: &str, rows: &[(&str, String)]) -> String {
    let label_width = rows
        .iter()
        .map(|(label, _)| label.chars().count())
        .max()
        .unwrap_or(0);
    let lines: Vec<String> = rows
        .iter()
        .map(|(label, value)| format!("{label:<label_width$}   {value}"))
        .collect();
    let width = lines
        .iter()
        .map(|line| line.chars().count())
        .chain(std::iter::once(title.chars().count()))
        .max()
        .unwrap_or(0);
    let rule = "─".repeat(width + 2);
    let title_line = format!("{title:<width$}");
    let title_text = if console_has_colour() {
        format!("\x1b[1;36m{title_line}\x1b[0m")
    } else {
        title_line
    };
    let mut out = format!("╭{rule}╮\n│ {title_text} │\n├{rule}┤\n");
    for line in lines {
        let _ = writeln!(out, "│ {line:<width$} │");
    }
    let _ = writeln!(out, "╰{rule}╯");
    out
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tracing::Level;

    use super::{
        BURST, Capped, FILE_MOST, LEFT_OUT, PER_SECOND, admit, badge, banner, component, line,
        prune,
    };

    /// Lines read as the console and the file show them, with or without
    /// colour.
    #[test]
    fn lines_read() {
        let fields = [("ravana", "107"), ("stubbed", "0")];
        assert_eq!(
            line(
                Duration::from_millis(39),
                Level::INFO,
                "ravana_rt",
                "imports bound",
                fields.into_iter(),
                false
            ),
            "    0.039  INFO   ravana_rt  imports bound  ravana=107  stubbed=0"
        );
        let coloured = line(
            Duration::from_millis(12_345),
            Level::WARN,
            "ravana_rt::bind",
            "late",
            std::iter::empty(),
            true,
        );
        assert!(
            coloured.contains("\x1b[1;30;43m WARN  \x1b[0m"),
            "{coloured:?}"
        );
        assert!(coloured.contains("bind"));
        assert!(coloured.starts_with("\x1b[2m   12.345"));
    }

    /// Components are the last path segment.
    #[test]
    fn components() {
        assert_eq!(component("ravana_rt::bind"), "bind");
        assert_eq!(component("ravana"), "ravana");
    }

    /// Plain badges all have the same width.
    #[test]
    fn badges_align() {
        let widths: Vec<usize> = [
            Level::ERROR,
            Level::WARN,
            Level::INFO,
            Level::DEBUG,
            Level::TRACE,
        ]
        .into_iter()
        .map(|level| badge(level).1.len())
        .collect();
        assert!(widths.iter().all(|&width| width == 7));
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

    /// Every banner line has the same width.
    #[test]
    fn banner_is_boxed() {
        let text = banner(
            "RAVANA",
            &[
                ("game", String::from("1.0.2.1")),
                ("log", String::from("x")),
            ],
        );
        let widths: Vec<usize> = text.lines().map(|line| line.chars().count()).collect();
        assert!(widths.windows(2).all(|pair| pair[0] == pair[1]));
    }
}
