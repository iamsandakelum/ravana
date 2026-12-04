//! How a run ended, in plain words: the game's exit status, the crash
//! report that goes with it, and what the end of the log says that the
//! relay did not.

use std::fs::File;
use std::io::{Read as _, Seek as _, SeekFrom};
use std::path::Path;

use ravana_core::relay::{Event, Level};

/// How much of the log's end is read for what the relay missed.
const TAIL: u64 = 64 << 10;

/// The status of a process Ctrl+C ended.
const CONTROL_C: u32 = 0xC000_013A;

/// The status of a fail-fast exit, which a panicking runtime ends with too.
const FAIL_FAST: u32 = 0xC000_0409;

/// The exceptions the crash reporter tells of, by the words its reports
/// begin with.
const REPORTED: [(&str, u32); 5] = [
    ("breakpoint", 0x8000_0003),
    ("access violation", 0xC000_0005),
    ("illegal instruction", 0xC000_001D),
    ("fail-fast", FAIL_FAST),
    ("stack overflow", 0xC000_00FD),
];

/// A crash report the runtime logged when an exception was raised, which
/// the game may have handled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Report {
    /// The exception's status.
    pub(crate) status: u32,
    /// Where it was raised, as `module+offset` or `ravana!symbol`.
    pub(crate) place: String,
    /// What a bad access did: reading, writing or executing.
    pub(crate) access: Option<String>,
    /// The known stop it is, in words.
    pub(crate) known: Option<String>,
}

impl Report {
    /// The report in the message `text` of a crash event.
    pub(crate) fn parse(text: &str) -> Option<Self> {
        let mut lines = text.lines();
        let first = lines.next()?.trim();
        let &(_, status) = REPORTED
            .iter()
            .find(|(words, _)| first.starts_with(words))?;
        let place = first
            .rsplit_once(" at ")
            .map_or_else(String::new, |(_, place)| place.trim().to_owned());
        let mut report = Self {
            status,
            place,
            access: None,
            known: None,
        };
        for line in lines.map(str::trim) {
            if let Some(rest) = line.strip_prefix("while ") {
                report.access = rest.split_whitespace().next().map(str::to_owned);
            } else if let Some(rest) = line.strip_prefix("known stop: ") {
                report.known = Some(rest.to_owned());
            }
        }
        Some(report)
    }

    /// Where it was raised, in words: in the game's own code, in Ravana, or
    /// in a library.
    pub(crate) fn whereabouts(&self) -> Option<String> {
        if self.place.starts_with("game+") {
            Some(String::from("in its own code"))
        } else if self.place.starts_with("ravana!") {
            Some(String::from("in Ravana"))
        } else {
            self.place
                .split_once('+')
                .map(|(module, _)| format!("in {module}"))
        }
    }
}

/// How the run ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Ending {
    /// The game closed by itself or as asked.
    Closed,
    /// Ctrl+C ended the game before it could close.
    Interrupted,
    /// The game crashed: what it did, in words, and where.
    Crashed {
        /// What happened.
        meaning: String,
        /// Where, when known.
        whereabouts: Option<String>,
    },
    /// Ravana's runtime failed.
    RuntimeFailed,
    /// Ravana could not start the game.
    NotStarted,
    /// The game exited with an error code.
    Exited(i32),
    /// Ravana stopped the run with an error, in words, before the game
    /// started or while it ran.
    Stopped(String),
}

impl Ending {
    /// How the game ended with exit code `code`, given the crash `reports`
    /// logged, oldest first, whether the runtime panicked, and whether
    /// Ravana could not start the game.
    pub(crate) fn of(code: i32, reports: &[Report], panicked: bool, not_started: bool) -> Self {
        let status = code.cast_unsigned();
        if panicked && code != 0 {
            return Self::RuntimeFailed;
        }
        if not_started && code != 0 {
            return Self::NotStarted;
        }
        match status {
            0 => Self::Closed,
            CONTROL_C => Self::Interrupted,
            _ if status >= 0x8000_0000 => {
                let report = reports.iter().rev().find(|report| report.status == status);
                Self::Crashed {
                    meaning: crash_meaning(status, report),
                    whereabouts: report.and_then(Report::whereabouts),
                }
            }
            _ => Self::Exited(code),
        }
    }
}

/// What a crash with `status` did, in words, from its `report` when there
/// is one.
fn crash_meaning(status: u32, report: Option<&Report>) -> String {
    if let Some(known) = report.and_then(|report| report.known.clone()) {
        return known;
    }
    let text = match status {
        0xC000_0005 => match report.and_then(|report| report.access.as_deref()) {
            Some("reading") => "the game read memory that was not there",
            Some("writing") => "the game wrote to memory that was not there",
            Some("executing") => "the game ran code where there was none",
            _ => "the game reached for memory that was not there",
        },
        0x8000_0003 => "the game checked something and gave up",
        0xC000_001D => "the processor met an instruction it does not have",
        FAIL_FAST => "the game stopped itself (fail-fast)",
        0xC000_00FD => "a thread ran out of stack",
        0xC000_0017 => "the PC ran out of memory",
        0xC000_012D => "the PC reached its commit limit",
        0xC000_0135 => "a library the game needs was not found",
        0xC000_007B => "a library the game loaded is invalid",
        _ => return format!("the game crashed with status {status:#010X}"),
    };
    text.to_owned()
}

/// How the game's process ended, in words, for the plain lines.
pub(crate) fn describe_exit(code: i32) -> String {
    let raw = code.cast_unsigned();
    match raw {
        0 => String::from("the game exited normally"),
        0x8000_0003 => String::from(
            "the game stopped at a breakpoint, usually a failed assertion (0x80000003)",
        ),
        0xC000_0005 => String::from("the game crashed: access violation (0xC0000005)"),
        0xC000_001D => String::from("the game crashed: illegal instruction (0xC000001D)"),
        0xC000_0409 => String::from("the game stopped: fail-fast (0xC0000409)"),
        0xC000_00FD => String::from("the game crashed: stack overflow (0xC00000FD)"),
        0xC000_0017 => String::from("the PC ran out of memory (0xC0000017)"),
        0xC000_012D => String::from("the PC reached its commit limit (0xC000012D)"),
        CONTROL_C => String::from("the game was closed with Ctrl+C (0xC000013A)"),
        0xC000_0135 => String::from("a library the game needs was not found (0xC0000135)"),
        0xC000_007B => String::from("a library the game loaded is invalid (0xC000007B)"),
        _ if raw >= 0xC000_0000 => format!("the game crashed: status {raw:#010X}"),
        _ => format!("the game exited with code {code}"),
    }
}

/// What the end of the log says.
#[derive(Debug, Default)]
pub(crate) struct Tail {
    /// The crash reports in it, oldest first.
    pub(crate) reports: Vec<Report>,
    /// Whether Ravana's runtime panicked.
    pub(crate) panicked: bool,
    /// The events in it logged after `after` milliseconds.
    pub(crate) events: Vec<Event>,
}

/// What the end of the log at `path` says: crash reports, a panic, and the
/// events logged after `after` milliseconds, which the relay may not have
/// passed on before the game's process ended.
pub(crate) fn read_tail(path: &Path, after: Option<u64>) -> Tail {
    let mut text = Vec::new();
    if let Ok(mut file) = File::open(path) {
        let length = file.metadata().map_or(0, |metadata| metadata.len());
        if file
            .seek(SeekFrom::Start(length.saturating_sub(TAIL)))
            .is_ok()
        {
            let _ = file.read_to_end(&mut text);
        }
    }
    tail_of(&String::from_utf8_lossy(&text), after)
}

/// What the end of a log, `text`, says.
fn tail_of(text: &str, after: Option<u64>) -> Tail {
    let mut tail = Tail::default();
    let mut lines = text.lines().peekable();
    while let Some(line) = lines.next() {
        if line.contains("panicked at") {
            tail.panicked = true;
        }
        let Some(mut event) = parse_line(line) else {
            continue;
        };
        if event.target == "crash" {
            while let Some(more) = lines.next_if(|next| parse_line(next).is_none()) {
                event.message.push('\n');
                event.message.push_str(more);
            }
            tail.reports.extend(Report::parse(&event.message));
        } else if after.is_none_or(|after| event.ms > after) {
            tail.events.push(event);
        }
    }
    tail
}

/// The event a log line holds: `  12.345  INFO   bind       message
/// key=value`.
fn parse_line(line: &str) -> Option<Event> {
    let mut rest = line.trim_start();
    let (time, after_time) = rest.split_once(' ')?;
    let (seconds, millis) = time.split_once('.')?;
    let ms = seconds
        .parse::<u64>()
        .ok()?
        .checked_mul(1000)?
        .checked_add(millis.parse::<u64>().ok().filter(|_| millis.len() == 3)?)?;
    rest = after_time.trim_start();
    let (badge, after_badge) = rest.split_once(' ')?;
    let level = match badge {
        "ERROR" => Level::ERROR,
        "WARN" => Level::WARN,
        "INFO" => Level::INFO,
        "DEBUG" => Level::DEBUG,
        "TRACE" => Level::TRACE,
        _ => return None,
    };
    rest = after_badge.trim_start();
    let (component, after_component) = rest.split_once(' ').unwrap_or((rest, ""));
    let mut parts = after_component.trim_start().split("  ");
    let message = parts.next().unwrap_or_default().to_owned();
    let fields = parts
        .filter_map(|part| {
            let (name, value) = part.split_once('=')?;
            Some((name.trim().to_owned(), value.to_owned()))
        })
        .collect();
    Some(Event {
        ms,
        level,
        target: component.to_owned(),
        message,
        fields,
    })
}

#[cfg(test)]
mod tests {
    use ravana_core::relay::Level;

    use super::{Ending, Report, describe_exit, tail_of};

    /// The end of a run's log that crashed: a handled report first, then
    /// the one that ended it.
    const CRASHED: &str = "   38.731  INFO   d3d12      memory in use  memory=free_ram_mib=116
   39.120  ERROR  d3d12      the graphics device was lost  reason=0x887a0007  state=not known
   40.002  ERROR  crash      illegal instruction at game+0x1a2b3c
  rax=0x0 rbx=0x1
  #0  game+0x1a2b3c
   40.003  INFO   cpu        done for the game: INSERTQ
   71.758  ERROR  crash      access violation at game+0x29defb1
  while reading 0x0
  rax=0x0 rbx=0x1
  #0  game+0x29defb1
  #1  ravana!rv_bootstrap+0x40
   71.840  INFO   game       BacktraceBreakpad:c:\\code
";

    /// Crash reports are read with their lines, and events after the last
    /// one the relay passed on are kept.
    #[test]
    fn reads_the_log_tail() {
        let tail = tail_of(CRASHED, Some(39_120));
        assert_eq!(tail.reports.len(), 2);
        assert_eq!(tail.reports[1].status, 0xC000_0005);
        assert_eq!(tail.reports[1].place, "game+0x29defb1");
        assert_eq!(tail.reports[1].access.as_deref(), Some("reading"));
        assert!(!tail.panicked);
        let targets: Vec<&str> = tail
            .events
            .iter()
            .map(|event| event.target.as_str())
            .collect();
        assert_eq!(targets, ["cpu", "game"]);
        let all = tail_of(CRASHED, None);
        assert_eq!(all.events[1].message, "the graphics device was lost");
        assert_eq!(all.events[1].level, Level::ERROR);
        assert_eq!(all.events[1].field("reason"), Some("0x887a0007"));
        assert!(tail_of("thread 'main' panicked at src\\lib.rs:1:1:\nboom", None).panicked);
    }

    /// A crash is told by the report that matches its status, not a handled
    /// one before it; a known stop's words win.
    #[test]
    fn tells_crashes() {
        let tail = tail_of(CRASHED, None);
        let crashed = Ending::of(0xC000_0005_u32.cast_signed(), &tail.reports, false, false);
        assert_eq!(
            crashed,
            Ending::Crashed {
                meaning: String::from("the game read memory that was not there"),
                whereabouts: Some(String::from("in its own code")),
            }
        );
        let known = Report::parse(
            "access violation at game+0x1e6c284\n  known stop: the game's 6.5 GB heap was refused",
        )
        .unwrap();
        let Ending::Crashed { meaning, .. } =
            Ending::of(0xC000_0005_u32.cast_signed(), &[known], false, false)
        else {
            panic!("not a crash");
        };
        assert_eq!(meaning, "the game's 6.5 GB heap was refused");
        assert_eq!(
            Ending::of(0xC000_0409_u32.cast_signed(), &[], true, false),
            Ending::RuntimeFailed
        );
        assert_eq!(
            Ending::of(0xC000_013A_u32.cast_signed(), &[], false, false),
            Ending::Interrupted
        );
        assert_eq!(Ending::of(0, &[], false, false), Ending::Closed);
        assert_eq!(Ending::of(1, &[], false, true), Ending::NotStarted);
        assert_eq!(Ending::of(3, &[], false, false), Ending::Exited(3));
    }

    /// Exit codes read in plain words, Ctrl+C's included.
    #[test]
    fn describes_exits() {
        assert_eq!(describe_exit(0), "the game exited normally");
        assert_eq!(
            describe_exit(0xC000_013A_u32.cast_signed()),
            "the game was closed with Ctrl+C (0xC000013A)"
        );
        assert_eq!(
            describe_exit(0xC000_0005_u32.cast_signed()),
            "the game crashed: access violation (0xC0000005)"
        );
        assert_eq!(describe_exit(3), "the game exited with code 3");
        assert_eq!(
            describe_exit(0xC000_0999_u32.cast_signed()),
            "the game crashed: status 0xC0000999"
        );
    }
}
