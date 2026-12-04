//! The logs of the game's last starts, as the launch screen's log page
//! lists them: the newest `game-*.log` files of Ravana's logs folder,
//! newest first, with their sizes, when they were written and how many
//! warnings and errors each holds. Counting reads every line of a log, so
//! it runs on a thread of its own and the screen never waits for a large
//! one.

use std::fs::File;
use std::io::{BufRead as _, BufReader};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::SystemTime;

/// Logs the page lists, at most.
const SHOWN: usize = 5;

/// What the name of a log of one of the game's starts begins with.
const PREFIX: &str = "game-";

/// The bytes read from a log at a time while its lines are counted.
const CHUNK: usize = 1 << 20;

/// What a log's lines are found to hold of its warnings and errors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Count {
    /// Being counted.
    Counting,
    /// Counted.
    Counted {
        /// Its warnings.
        warnings: u64,
        /// Its errors.
        errors: u64,
    },
    /// Not counted, for this reason.
    Unread(String),
}

/// A log of one of the game's starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Log {
    /// Its file.
    pub(crate) path: PathBuf,
    /// Its size in bytes.
    pub(crate) size: u64,
    /// When it was last written.
    pub(crate) written: Option<SystemTime>,
    /// Its warnings and errors.
    pub(crate) count: Count,
}

impl Log {
    /// Its file's name, as views show it.
    pub(crate) fn name(&self) -> String {
        self.path.file_name().map_or_else(String::new, |name| {
            ravana_core::panel::clean(&name.to_string_lossy())
        })
    }
}

/// The logs the page lists, and where their counts come from.
#[derive(Debug, Default)]
pub(crate) struct Logs {
    /// The newest, newest first, at most [`SHOWN`].
    pub(crate) listed: Vec<Log>,
    /// Where their counts come, each with its place in the list, while any
    /// is being counted.
    counts: Option<Receiver<(usize, Count)>>,
}

impl Logs {
    /// The newest logs in `folder`, counted on a thread of their own; each
    /// reads as unread when the thread cannot be started.
    pub(crate) fn read(folder: &Path) -> Self {
        let mut listed = list(folder);
        if listed.is_empty() {
            return Self::default();
        }
        let paths = listed.iter().map(|log| log.path.clone()).collect();
        match count_apart(paths) {
            Ok(counts) => Self {
                listed,
                counts: Some(counts),
            },
            Err(error) => {
                let why = ravana_core::panel::clean(&error.to_string());
                for log in &mut listed {
                    log.count = Count::Unread(why.clone());
                }
                Self {
                    listed,
                    counts: None,
                }
            }
        }
    }

    /// Takes the counts made since it was last asked; once the thread is
    /// done, a log it left uncounted reads as unread.
    pub(crate) fn update(&mut self) {
        let Some(counts) = &self.counts else {
            return;
        };
        let done = loop {
            match counts.try_recv() {
                Ok((at, count)) => {
                    if let Some(log) = self.listed.get_mut(at) {
                        log.count = count;
                    }
                }
                Err(TryRecvError::Empty) => break false,
                Err(TryRecvError::Disconnected) => break true,
            }
        };
        if done {
            self.counts = None;
            for log in &mut self.listed {
                if log.count == Count::Counting {
                    log.count = Count::Unread(String::from("the count stopped"));
                }
            }
        }
    }
}

/// The newest logs of the game's starts in `folder`, newest first, at most
/// [`SHOWN`]: its files named `game-*.log`, by when they were written, then
/// by name; none when it cannot be read.
fn list(folder: &Path) -> Vec<Log> {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut logs: Vec<Log> = entries
        .flatten()
        .filter(|entry| is_log(&entry.path()))
        .filter_map(|entry| {
            let meta = entry.metadata().ok().filter(std::fs::Metadata::is_file)?;
            Some(Log {
                path: entry.path(),
                size: meta.len(),
                written: meta.modified().ok(),
                count: Count::Counting,
            })
        })
        .collect();
    logs.sort_by(|a, b| b.written.cmp(&a.written).then_with(|| b.path.cmp(&a.path)));
    logs.truncate(SHOWN);
    logs
}

/// Whether `path` names a log of one of the game's starts: `game-*.log`,
/// as each start names its log.
fn is_log(path: &Path) -> bool {
    let named = path
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.starts_with(PREFIX));
    named
        && path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("log"))
}

/// Counts the warnings and errors of the logs at `paths` on a thread of
/// its own, the first first; each count comes on the channel returned with
/// its place, and the thread stops once nothing takes them.
///
/// # Errors
///
/// Returns an error when the thread cannot be started.
fn count_apart(paths: Vec<PathBuf>) -> std::io::Result<Receiver<(usize, Count)>> {
    let (send, receive) = mpsc::channel();
    std::thread::Builder::new()
        .name(String::from("ravana log count"))
        .spawn(move || {
            for (at, path) in paths.iter().enumerate() {
                let counted = count(path).map_or_else(
                    |error| Count::Unread(ravana_core::panel::clean(&error.to_string())),
                    |(warnings, errors)| Count::Counted { warnings, errors },
                );
                if send.send((at, counted)).is_err() {
                    return;
                }
            }
        })?;
    Ok(receive)
}

/// The warnings and errors of the log at `path`: its lines whose level,
/// after their time, is a warning or an error.
///
/// # Errors
///
/// Returns an error when the log cannot be read.
fn count(path: &Path) -> std::io::Result<(u64, u64)> {
    let mut reader = BufReader::with_capacity(CHUNK, File::open(path)?);
    let mut line = Vec::new();
    let (mut warnings, mut errors) = (0, 0);
    while reader.read_until(b'\n', &mut line)? > 0 {
        match severity(&line) {
            Some(Severity::Warning) => warnings += 1,
            Some(Severity::Error) => errors += 1,
            None => {}
        }
        line.clear();
    }
    Ok((warnings, errors))
}

/// The levels of a log line that are counted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Severity {
    /// A warning.
    Warning,
    /// An error.
    Error,
}

/// What `line` tells of when it is a warning or an error, as Ravana's log
/// layout writes one: its time in seconds with three decimals, then its
/// level, `WARN` or `ERROR`.
fn severity(line: &[u8]) -> Option<Severity> {
    let mut words = line
        .split(u8::is_ascii_whitespace)
        .filter(|word| !word.is_empty());
    let time = words.next()?;
    let (seconds, millis) = time.split_at_checked(time.len().checked_sub(4)?)?;
    let millis = millis.strip_prefix(b".")?;
    let timed = !seconds.is_empty() && seconds.iter().chain(millis).all(u8::is_ascii_digit);
    match (timed, words.next()?) {
        (true, b"WARN") => Some(Severity::Warning),
        (true, b"ERROR") => Some(Severity::Error),
        _ => None,
    }
}

#[cfg(test)]
impl Logs {
    /// `listed`, as though read, with no count to come.
    pub(crate) fn shown(listed: Vec<Log>) -> Self {
        Self {
            listed,
            counts: None,
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::path::Path;
    use std::time::{Duration, Instant, SystemTime};

    use super::{Count, Log, Logs, SHOWN, Severity, count, list, severity};

    /// Writes the log `name` holding `text` in `folder`, written `seconds`
    /// after a moment in December 2026.
    pub(crate) fn write_log(folder: &Path, name: &str, text: &str, seconds: u64) {
        let path = folder.join(name);
        std::fs::write(&path, text).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(1_796_000_000 + seconds))
            .unwrap();
    }

    /// Takes counts for `logs` until none is being counted, for ten
    /// seconds at most.
    pub(crate) fn settle(logs: &mut Logs) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while logs.listed.iter().any(|log| log.count == Count::Counting)
            && Instant::now() < deadline
        {
            logs.update();
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// The newest five game logs are listed newest first with their
    /// sizes, and nothing else the folder holds; a folder that is not there
    /// lists none.
    #[test]
    fn lists_the_newest_logs() {
        let folder = tempfile::tempdir().unwrap();
        for index in 0..7_usize {
            let seconds = u64::try_from(index).unwrap();
            write_log(
                folder.path(),
                &format!("game-{index}.log"),
                &"x".repeat(index + 1),
                seconds,
            );
        }
        write_log(folder.path(), "frame-1-1.png", "png", 100);
        write_log(folder.path(), "ravana.log", "other", 101);
        write_log(folder.path(), "game-7.txt", "text", 102);
        std::fs::create_dir(folder.path().join("game-8.log")).unwrap();
        let listed = list(folder.path());
        let names: Vec<String> = listed.iter().map(Log::name).collect();
        assert_eq!(
            names,
            [
                "game-6.log",
                "game-5.log",
                "game-4.log",
                "game-3.log",
                "game-2.log"
            ]
        );
        assert_eq!(listed.len(), SHOWN);
        assert_eq!(listed[0].size, 7);
        assert!(listed[0].written > listed[1].written);
        assert!(listed.iter().all(|log| log.count == Count::Counting));
        assert_eq!(list(&folder.path().join("missing")), Vec::<Log>::new());
    }

    /// A warning or an error is a line whose word after its time says so;
    /// a message that names one, a line without a time and lines of other
    /// levels are none.
    #[test]
    fn counts_warnings_and_errors() {
        assert_eq!(
            severity(b"   12.345  WARN   bind       late\n"),
            Some(Severity::Warning)
        );
        assert_eq!(
            severity(b"12345.678  ERROR  host       no device"),
            Some(Severity::Error)
        );
        assert_eq!(severity(b"    0.039  INFO   core       WARN at"), None);
        assert_eq!(severity(b"WARN without a time"), None);
        assert_eq!(severity(b"    1.23  WARN   core       short"), None);
        assert_eq!(severity(b"   x1.234  ERROR  core       odd"), None);
        assert_eq!(severity(b"    1.234\r\n"), None);
        assert_eq!(severity(b""), None);
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("game-1.log");
        std::fs::write(
            &path,
            "    0.039  INFO   runtime    runtime started\n\
             \x20   1.500  WARN   bind       late  left_out=3\n\
             \x20   2.000  ERROR  d3d12      no device\n\
             \x20 continued ERROR on a line of its own\n\
             \x20   3.250  WARN   input      ERROR in a message\r\n\
             the log reached its size limit; the rest of this run's lines are left out\n",
        )
        .unwrap();
        assert_eq!(count(&path).unwrap(), (2, 1));
        assert!(count(&folder.path().join("game-2.log")).is_err());
    }

    /// The counts come from their thread for every log listed and stay
    /// once it is done, and a folder without logs starts no count.
    #[test]
    fn counts_apart() {
        let folder = tempfile::tempdir().unwrap();
        write_log(
            folder.path(),
            "game-1.log",
            "    1.000  WARN   core       one\n",
            1,
        );
        write_log(
            folder.path(),
            "game-2.log",
            "    1.000  ERROR  core       two\n    2.000  ERROR  core       three\n",
            2,
        );
        let mut logs = Logs::read(folder.path());
        settle(&mut logs);
        let counts: Vec<&Count> = logs.listed.iter().map(|log| &log.count).collect();
        assert_eq!(
            counts,
            [
                &Count::Counted {
                    warnings: 0,
                    errors: 2
                },
                &Count::Counted {
                    warnings: 1,
                    errors: 0
                }
            ]
        );
        let counted = logs.listed.clone();
        logs.update();
        assert_eq!(logs.listed, counted);
        let empty = Logs::read(&folder.path().join("missing"));
        assert_eq!(empty.listed, Vec::<Log>::new());
        assert!(empty.counts.is_none());
    }
}
