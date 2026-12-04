//! The child side of `ravana warm`, spec 09 3.17: a process the launcher
//! starts as the prepared game image with `RAVANA_WARM` set builds
//! pipelines of the book of created pipelines on the host device, one
//! after another and without the title, and tells the launcher of each on
//! standard output, so the driver keeps what it builds under the game's own
//! program. The pipeline library is left alone: what is made is kept by the
//! driver's own cache. The request is `keys`, `<first>+<count>`, or numbers
//! of the book's pipelines listed with commas.
//!
//! ```text
//! warm <pipelines>                   the book's pipelines, first of all
//! key <n> <key>                      each one's key, when asked
//! at <n>                             building it now
//! made <n> <ms> <mib> built <key>    built; the first 8 bytes of its key
//! made <n> <ms> <mib> refused <why>  the PC has no pipeline for it
//! busy <n>                           still building it, every 30 s
//! ```
//!
//! `<mib>` is the physical memory the build took at its most beyond what
//! the process held before it, as a thread looking every 10 ms saw it. The
//! process ends with 0 once every pipeline asked for was tried, 1 when
//! whoever asked stops listening, 2 when the request does not read and 3
//! when the book does not.

use std::fmt::Write as _;
use std::io::Write;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use super::book::{self, Entry, ShaderIndex};
use super::{host_build, library};

/// How often the process's memory is looked at while it builds.
const LOOK_EVERY: Duration = Duration::from_millis(10);

/// How often the process says it is still building a pipeline, so the
/// launcher, which ends a process silent for minutes, keeps one the
/// driver takes long over.
const BUSY_EVERY: Duration = Duration::from_secs(30);

/// The exit code of a process whose listener went away.
const UNHEARD: u32 = 1;

/// The exit code of a request that does not read.
const UNREAD_REQUEST: u32 = 2;

/// The exit code of a book that does not read.
const UNREAD_BOOK: u32 = 3;

/// What the launcher asks of a process.
#[derive(Debug, PartialEq, Eq)]
enum Request {
    /// Tell every pipeline's key.
    Keys,
    /// Build these pipelines, in this order.
    Build(Vec<usize>),
}

/// The request `spec` names: `keys`, `<first>+<count>`, or numbers listed
/// with commas.
fn parse(spec: &str) -> Option<Request> {
    let spec = spec.trim();
    if spec == "keys" {
        return Some(Request::Keys);
    }
    if let Some((first, count)) = spec.split_once('+') {
        let (first, count): (usize, usize) = (first.parse().ok()?, count.parse().ok()?);
        return Some(Request::Build((first..first.checked_add(count)?).collect()));
    }
    spec.split(',')
        .map(|number| number.trim().parse().ok())
        .collect::<Option<Vec<usize>>>()
        .map(Request::Build)
}

/// `bytes` in lowercase hex.
fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    })
}

/// `text` on one line.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Writes `line` to `out` and flushes it; false when whoever listens went
/// away.
fn say(out: &mut impl Write, line: std::fmt::Arguments<'_>) -> bool {
    writeln!(out, "{line}").and_then(|()| out.flush()).is_ok()
}

/// Tells `out` the key of each of `entries` by its number; false when
/// whoever listens went away.
fn tell_keys(entries: &[Entry], out: &mut impl Write) -> bool {
    for (number, entry) in entries.iter().enumerate() {
        if writeln!(out, "key {number} {}", hex(&entry.key)).is_err() {
            return false;
        }
    }
    out.flush().is_ok()
}

/// The physical memory the process holds now.
fn held() -> u64 {
    ravana_sys::memory::process().working_set
}

/// The most physical memory the process has held since it was last set,
/// kept up to date by a thread of its own.
fn peak_watch() -> Arc<AtomicU64> {
    let most = Arc::new(AtomicU64::new(0));
    let watched = Arc::clone(&most);
    let _ = std::thread::Builder::new()
        .name(String::from("ravana warm memory"))
        .spawn(move || {
            loop {
                watched.fetch_max(held(), Ordering::Relaxed);
                std::thread::sleep(LOOK_EVERY);
            }
        });
    most
}

/// Starts the thread that tells standard output, every [`BUSY_EVERY`], of
/// the pipeline being built: its number plus 1 that the returned value
/// holds, 0 between pipelines.
fn busy_beat() -> Arc<AtomicU64> {
    let building = Arc::new(AtomicU64::new(0));
    let told = Arc::clone(&building);
    let _ = std::thread::Builder::new()
        .name(String::from("ravana warm busy"))
        .spawn(move || {
            loop {
                std::thread::sleep(BUSY_EVERY);
                let number = told.load(Ordering::Relaxed);
                if number != 0
                    && !say(
                        &mut std::io::stdout().lock(),
                        format_args!("busy {}", number - 1),
                    )
                {
                    return;
                }
            }
        });
    building
}

/// Makes the host pipeline of `entry`, read from the book in `folder` with
/// its `shaders`, on this thread and lets it go: its key, or why there is
/// none.
fn build(folder: &Path, entry: Option<&Entry>, shaders: &ShaderIndex) -> Result<[u8; 16], String> {
    let entry = entry.ok_or_else(|| String::from("no such pipeline in the book"))?;
    let record = book::record_of(folder, entry, shaders)
        .ok_or_else(|| String::from("its entry in the book does not read"))?;
    host_build::make(&record)
        .map(|_| record.key())
        .map_err(|why| why.to_string())
}

/// Builds the pipelines of the book `spec` names, telling standard output
/// of each, or tells their keys; the process's exit code.
pub fn run(spec: &str) -> u32 {
    let Some(request) = parse(spec) else {
        return UNREAD_REQUEST;
    };
    let Some((folder, (entries, shaders))) =
        book::folder().and_then(|folder| Some((folder.clone(), book::read_book(&folder).ok()?)))
    else {
        return UNREAD_BOOK;
    };
    let stdout = std::io::stdout();
    if !say(&mut stdout.lock(), format_args!("warm {}", entries.len())) {
        return UNHEARD;
    }
    let numbers = match request {
        Request::Keys => return u32::from(!tell_keys(&entries, &mut stdout.lock())),
        Request::Build(numbers) => numbers,
    };
    library::turn_off();
    let peak = peak_watch();
    let building = busy_beat();
    for number in numbers {
        if !say(&mut stdout.lock(), format_args!("at {number}")) {
            return UNHEARD;
        }
        building.store(
            u64::try_from(number).map_or(0, |number| number.saturating_add(1)),
            Ordering::Relaxed,
        );
        let before = held();
        peak.store(before, Ordering::Relaxed);
        let started = Instant::now();
        let made = build(&folder, entries.get(number), &shaders);
        building.store(0, Ordering::Relaxed);
        let ms = started.elapsed().as_secs_f64() * 1000.0;
        let mib = peak
            .load(Ordering::Relaxed)
            .max(held())
            .saturating_sub(before)
            >> 20;
        let told = match made {
            Ok(key) => say(
                &mut stdout.lock(),
                format_args!("made {number} {ms:.1} {mib} built {}", hex(&key[..8])),
            ),
            Err(why) => say(
                &mut stdout.lock(),
                format_args!("made {number} {ms:.1} {mib} refused {}", one_line(&why)),
            ),
        };
        if !told {
            return UNHEARD;
        }
    }
    0
}

#[cfg(test)]
mod tests;
