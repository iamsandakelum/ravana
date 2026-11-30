//! Tracing setup shared by the binaries, filtered by `RAVANA_LOG`.
//!
//! Console lines read `  12.345  INFO   bind       message  key=value`, with
//! coloured level badges and dimmed fields when the console supports colour.
//! The log file gets the same layout without colour codes. Under the
//! launcher's live panel, events go to its relay instead of the console:
//! information and above, whatever `RAVANA_LOG` asks of the file.

use std::fmt;
use std::fmt::Write as _;
use std::fs::{File, OpenOptions};
use std::io::IsTerminal;
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use tracing::field::{Field, Visit};
use tracing::{Event, Level, Subscriber};
use tracing_subscriber::EnvFilter;
use tracing_subscriber::Layer as _;
use tracing_subscriber::filter::LevelFilter;
use tracing_subscriber::fmt::format::{DefaultFields, Writer};
use tracing_subscriber::fmt::{FmtContext, FormatEvent, FormatFields};
use tracing_subscriber::layer::SubscriberExt;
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
type FileLayer<S> = tracing_subscriber::fmt::Layer<S, DefaultFields, Layout, Mutex<File>>;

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
        Some(path) => Some(
            OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
                .map_err(|source| CoreError::Io {
                    action: "open",
                    path: path.to_path_buf(),
                    source,
                })?,
        ),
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
                .with(console_layer)
                .with(file_layer(file, start))
                .try_init()
        }
        Lines::Relay(sender) => tracing_subscriber::registry()
            .with(file_layer(file, start).with_filter(filter(options.default_filter)))
            .with(relay::Layer::new(sender.clone(), start).with_filter(LevelFilter::INFO))
            .try_init(),
        Lines::Nowhere => tracing_subscriber::registry()
            .with(filter(options.default_filter))
            .with(file_layer(file, start))
            .try_init(),
    };
    Ok(())
}

/// The layer writing every line to `file`, when there is one, timed from
/// `start`.
fn file_layer<S>(file: Option<File>, start: Instant) -> Option<FileLayer<S>>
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

    use super::{badge, banner, component, line};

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
