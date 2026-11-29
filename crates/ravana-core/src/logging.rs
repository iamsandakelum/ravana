//! Tracing setup shared by the binaries, filtered by `RAVANA_LOG`.
//!
//! Console lines read `  12.345  INFO   bind       message  key=value`, with
//! coloured level badges and dimmed fields when the console supports colour.
//! The log file gets the same layout without colour codes.

use std::fmt;
use std::fmt::Write as _;
use std::fs::OpenOptions;
use std::io::IsTerminal;
use std::path::Path;
use std::sync::Mutex;
use std::time::Instant;

use tracing::field::{Field, Visit};
use tracing::{Event, Level, Subscriber};
use tracing_subscriber::EnvFilter;
use tracing_subscriber::fmt::format::Writer;
use tracing_subscriber::fmt::{FmtContext, FormatEvent, FormatFields};
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::registry::LookupSpan;
use tracing_subscriber::util::SubscriberInitExt;

use crate::{CoreError, CoreResult};

/// How logging is set up.
#[derive(Debug, Clone, Copy)]
pub struct LogOptions<'a> {
    /// The filter used when `RAVANA_LOG` is unset or invalid, such as `"info"`.
    pub default_filter: &'a str,
    /// A file that receives every line as well, appended to.
    pub file: Option<&'a Path>,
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
struct Fields {
    /// The `message` field.
    message: String,
    /// Every other field as `(name, value)`.
    others: Vec<(&'static str, String)>,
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
        let elapsed = self.start.elapsed();
        let (seconds, millis) = (elapsed.as_secs(), elapsed.subsec_millis());
        let component = component(event.metadata().target());
        let (coloured, plain) = badge(*event.metadata().level());
        if self.colour {
            write!(
                writer,
                "\x1b[2m{seconds:>5}.{millis:03}\x1b[0m {coloured} \x1b[36m{component:<10}\x1b[0m {}",
                fields.message
            )?;
            for (name, value) in &fields.others {
                write!(writer, "  \x1b[2m{name}=\x1b[0m{value}")?;
            }
        } else {
            write!(
                writer,
                "{seconds:>5}.{millis:03} {plain} {component:<10} {}",
                fields.message
            )?;
            for (name, value) in &fields.others {
                write!(writer, "  {name}={value}")?;
            }
        }
        writeln!(writer)
    }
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

/// Installs the global tracing subscriber. A second call keeps the first
/// subscriber and succeeds.
///
/// # Errors
///
/// Returns [`CoreError::Io`] when the log file cannot be opened.
pub fn init(options: &LogOptions<'_>) -> CoreResult<()> {
    let start = Instant::now();
    let filter = EnvFilter::try_from_env("RAVANA_LOG")
        .unwrap_or_else(|_| EnvFilter::new(options.default_filter));
    let file_layer = match options.file {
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
            Some(
                tracing_subscriber::fmt::layer()
                    .event_format(Layout {
                        colour: false,
                        start,
                    })
                    .with_writer(Mutex::new(file)),
            )
        }
        None => None,
    };
    let console_layer = tracing_subscriber::fmt::layer()
        .event_format(Layout {
            colour: console_has_colour(),
            start,
        })
        .with_writer(std::io::stderr);
    let _already_installed = tracing_subscriber::registry()
        .with(filter)
        .with(console_layer)
        .with(file_layer)
        .try_init();
    Ok(())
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
    use tracing::Level;

    use super::{badge, banner, component};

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
