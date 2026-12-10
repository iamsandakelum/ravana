//! The pipelines' play history, spec 09 3.16: the early list, the keys of
//! the pipelines draws and dispatches asked for in earlier runs, whose
//! records are started at their creation, so the title's loading makes
//! them before its frames ask; and the slow list, the pipelines whose
//! making took a second or more, a few of which are made at once. Both are
//! files beside the pipeline library, read at their first use and written
//! whenever they changed: every 2 s by a thread of their own from the
//! workers' start, when the build queue drains and at the run's end, so a
//! run that ends without a word, as when the card is lost, still leaves the
//! next start what it asked for. Each is written whole beside its file and
//! then put in its place, so a run ended while writing leaves the last list
//! whole. A run whose early list is empty when first read is a cold start,
//! whose first frames the output holds while many pipelines wait. Unless
//! `RAVANA_FIRST_EARLY=0`, the records the pipelines shipped with Ravana
//! name, those play asks for on any PC, are started at their creation too,
//! so a first start's loading makes what its prologue draws with before
//! the world asks, as a played home's loading does.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, Once, PoisonError};
use std::time::Duration;

use ravana_core::switches::{Flag, Rule};

use super::library;
use super::translation;

/// Starts at their creation the records the pipelines shipped with Ravana
/// name: `RAVANA_FIRST_EARLY`, on unless 0.
static FIRST_EARLY: Flag = Flag::new("RAVANA_FIRST_EARLY", Rule::OnUnlessZero);

/// The keys of the pipelines shipped with Ravana, those play asks for on
/// any PC.
static FIRST: LazyLock<HashSet<&'static str>> =
    LazyLock::new(|| ravana_core::pipelines::first_keys().collect());

/// The early list's file.
const EARLY: &str = "early-pipelines.txt";

/// The slow list's file.
const SLOW: &str = "slow-pipelines.txt";

/// The extension of a list being written beside its file.
const WRITING: &str = "writing";

/// The most keys the early list keeps.
const MOST_EARLY: usize = 100_000;

/// A making that took this many milliseconds or more is slow.
const SLOW_MS: u64 = 1000;

/// How often the writer looks for changes to write.
const WRITE_EVERY: Duration = Duration::from_secs(2);

/// The lists, read at first use.
#[derive(Debug, Default)]
struct Lists {
    /// Whether the files were read.
    read: bool,
    /// Whether the early list was empty when read.
    cold: bool,
    /// The keys of the early list.
    early: HashSet<String>,
    /// The slow pipelines' keys, each with the milliseconds it took and the
    /// most memory a warm saw its making take, in MiB, 0 when none did.
    slow: HashMap<String, (u64, u64)>,
    /// Whether either changed since read or written.
    changed: bool,
}

/// The lists.
static LISTS: LazyLock<Mutex<Lists>> = LazyLock::new(|| Mutex::new(Lists::default()));

/// Held by a save from taking the lists' texts to writing them, so saves
/// on two threads never put an older list over a newer one.
static SAVING: Mutex<()> = Mutex::new(());

/// The keys of an early list's `text`, one a line, blank lines left out.
pub fn early_keys(text: &str) -> HashSet<String> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect()
}

/// The slow pipelines of a slow list's `text`, lines of a key, the
/// milliseconds it took and, from a warm, the MiB its making took, a later
/// line of a key standing over an earlier; lines that do not read are left
/// out.
pub fn slow_keys(text: &str) -> HashMap<String, (u64, u64)> {
    let mut slow = HashMap::new();
    for line in text.lines() {
        let mut words = line.split_whitespace();
        if let (Some(key), Some(ms)) = (words.next(), words.next())
            && let Ok(ms) = ms.parse::<u64>()
        {
            let mib = words.next().and_then(|mib| mib.parse().ok()).unwrap_or(0);
            slow.insert(key.to_owned(), (ms, mib));
        }
    }
    slow
}

/// The slow list's text of `slow`: a line a key, in key order, with its
/// milliseconds and, when a warm saw it, the MiB its making took.
fn slow_text(slow: &HashMap<String, (u64, u64)>) -> String {
    let mut lines: Vec<(&String, &(u64, u64))> = slow.iter().collect();
    lines.sort_unstable();
    lines
        .iter()
        .fold(String::new(), |mut text, &(key, &(ms, mib))| {
            let _ = if mib == 0 {
                writeln!(text, "{key} {ms}")
            } else {
                writeln!(text, "{key} {ms} {mib}")
            };
            text
        })
}

/// The folder the lists lie in: the pipeline library's, under the cache.
fn folder() -> Option<PathBuf> {
    translation::cache_root().map(|root| root.join(library::FOLDER))
}

/// The lists, read from their files the first time, the early list's
/// emptiness then telling a cold start.
fn lists() -> std::sync::MutexGuard<'static, Lists> {
    let mut lists = LISTS.lock().unwrap_or_else(PoisonError::into_inner);
    if !lists.read {
        lists.read = true;
        if let Some(folder) = folder() {
            let read = |name: &str| std::fs::read_to_string(folder.join(name)).unwrap_or_default();
            lists.early = early_keys(&read(EARLY));
            lists.slow = slow_keys(&read(SLOW));
        }
        lists.cold = lists.early.is_empty();
        tracing::info!(target: "pipelines", early = lists.early.len(), slow = lists.slow.len(), cold = lists.cold, "the pipelines' play history is read");
    }
    lists
}

/// Whether this run is a cold start: the early list was empty.
pub fn cold_start() -> bool {
    lists().cold
}

/// Whether the record of `key` is started at its creation: asked for in
/// an earlier run, or named by the pipelines shipped with Ravana unless
/// `RAVANA_FIRST_EARLY=0`.
pub fn wanted_early(key: &str) -> bool {
    lists().early.contains(key) || (FIRST_EARLY.on() && FIRST.contains(key))
}

/// Notes that a draw or dispatch asked for the record of `key`, kept for
/// the next run while the list holds fewer than 100,000.
pub fn note_used(key: &str) {
    let mut lists = lists();
    if lists.early.len() < MOST_EARLY && lists.early.insert(key.to_owned()) {
        lists.changed = true;
    }
}

/// Whether the record of `key` is slow to make.
pub fn slow(key: &str) -> bool {
    lists().slow.contains_key(key)
}

/// Notes that making the record of `key` took `ms` milliseconds: slow
/// from a second, kept when longer than known.
pub fn note_made(key: &str, ms: u64) {
    if ms < SLOW_MS {
        return;
    }
    let mut lists = lists();
    let known = lists.slow.get(key).copied();
    if known.is_none_or(|(known, _)| ms > known) {
        let mib = known.map_or(0, |(_, mib)| mib);
        lists.slow.insert(key.to_owned(), (ms, mib));
        lists.changed = true;
    }
}

/// The early list's text of `early`: a key a line, in key order.
fn early_text(early: &HashSet<String>) -> String {
    let mut keys: Vec<&String> = early.iter().collect();
    keys.sort_unstable();
    keys.iter().fold(String::new(), |mut text, key| {
        let _ = writeln!(text, "{key}");
        text
    })
}

/// Writes `text` as the file `name` in `folder` whole: to a file beside it
/// named for this process first, then put in its place, the file beside it
/// removed when either step fails.
fn write_whole(folder: &Path, name: &str, text: &str) -> std::io::Result<()> {
    let beside = folder.join(format!("{name}.{}.{WRITING}", std::process::id()));
    let written =
        std::fs::write(&beside, text).and_then(|()| std::fs::rename(&beside, folder.join(name)));
    if written.is_err() {
        let _ = std::fs::remove_file(&beside);
    }
    written
}

/// Writes the lists when they changed, the slow list first, each whole,
/// said when they cannot be; the lists are held only while their texts
/// are taken, so draws noting a first ask never wait on the disk. Lists
/// never read cannot have changed, and are not read for it.
pub fn save() {
    let _one = SAVING.lock().unwrap_or_else(PoisonError::into_inner);
    let (early, slow) = {
        let mut lists = LISTS.lock().unwrap_or_else(PoisonError::into_inner);
        if !lists.changed {
            return;
        }
        lists.changed = false;
        (early_text(&lists.early), slow_text(&lists.slow))
    };
    let Some(folder) = folder() else {
        return;
    };
    let written = std::fs::create_dir_all(&folder)
        .and_then(|()| write_whole(&folder, SLOW, &slow))
        .and_then(|()| write_whole(&folder, EARLY, &early));
    if let Err(error) = written {
        lists().changed = true;
        tracing::warn!(target: "pipelines", %error, "the pipelines' play history could not be written");
    }
}

/// Starts, once, the thread that writes the lists every 2 s when they
/// changed; without it they are written when the queue drains and at the
/// run's end.
pub fn keep_written() {
    static STARTED: Once = Once::new();
    STARTED.call_once(|| {
        let spawned = std::thread::Builder::new()
            .name(String::from("ravana pipeline history"))
            .spawn(|| {
                loop {
                    std::thread::sleep(WRITE_EVERY);
                    save();
                }
            });
        if let Err(error) = spawned {
            tracing::warn!(target: "pipelines", %error, "no writer for the pipelines' play history: it is written when the queue drains and at the end");
        }
    });
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::time::{Duration, Instant};

    use super::{
        EARLY, WRITING, early_keys, early_text, folder, keep_written, note_used, slow_keys,
        slow_text, wanted_early, write_whole,
    };

    /// A record the pipelines shipped with Ravana name is started at its
    /// creation with no play history behind it; one neither names is not.
    #[test]
    fn the_shipped_pipelines_start_early() {
        let shipped = ravana_core::pipelines::first_keys().next().unwrap();
        assert!(wanted_early(shipped));
        assert!(!wanted_early("a key no list names"));
    }

    /// A key a draw asked for is in the early list's file within seconds of
    /// the writer starting, with no drain of the queue or end of the run to
    /// write it.
    #[test]
    fn the_writer_keeps_the_early_list_current() {
        let Some(file) = folder().map(|folder| folder.join(EARLY)) else {
            return;
        };
        let key = format!("{:016x}{:016x}", std::process::id(), 0x0be7_7e12_u64);
        note_used(&key);
        keep_written();
        let until = Instant::now() + Duration::from_secs(10);
        let mut found = false;
        while !found && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(100));
            found = std::fs::read_to_string(&file)
                .is_ok_and(|text| text.lines().any(|line| line == key));
        }
        assert!(found, "{key} is not in {}", file.display());
    }

    /// The early list's text holds a key a line in key order, and reads
    /// back as the same keys.
    #[test]
    fn writes_early_keys_in_order() {
        let early: HashSet<String> = ["cc33", "aa11", "bb22"]
            .into_iter()
            .map(String::from)
            .collect();
        let text = early_text(&early);
        assert_eq!(text, "aa11\nbb22\ncc33\n");
        assert_eq!(early_keys(&text), early);
        assert_eq!(early_text(&HashSet::new()), "");
    }

    /// A list written whole replaces the one before it, and no file is
    /// left beside it; one whose folder is gone is not written and leaves
    /// nothing either.
    #[test]
    fn writes_lists_whole() {
        let folder =
            std::env::temp_dir().join(format!("ravana-pipeline-history-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        write_whole(&folder, "early-pipelines.txt", "aa11\n").unwrap();
        write_whole(&folder, "early-pipelines.txt", "aa11\nbb22\n").unwrap();
        assert_eq!(
            std::fs::read_to_string(folder.join("early-pipelines.txt")).unwrap(),
            "aa11\nbb22\n"
        );
        let left: Vec<String> = std::fs::read_dir(&folder)
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(left, ["early-pipelines.txt"]);
        assert!(!left.iter().any(|name| name.ends_with(WRITING)));
        let gone = folder.join("gone");
        assert!(write_whole(&gone, "early-pipelines.txt", "aa11\n").is_err());
        assert!(!gone.exists());
        let _ = std::fs::remove_dir_all(&folder);
    }

    /// An early list's keys, a line each, blank lines and spaces left out;
    /// a slow list's later line of a key standing, a warm's memory kept
    /// and lines that do not read left out; the slow list written reads
    /// back the same.
    #[test]
    fn reads_lists() {
        let early = early_keys("aa11\n\n  bb22 \ncc33\n");
        assert_eq!(early.len(), 3);
        assert!(early.contains("bb22"));
        let slow =
            slow_keys("aa11 1200\nbb22 x\ncc33\naa11 1500\ndd44 2000 extra\nee55 3000 700\n");
        assert_eq!(slow.len(), 3);
        assert_eq!(slow.get("aa11"), Some(&(1500, 0)));
        assert_eq!(slow.get("dd44"), Some(&(2000, 0)));
        assert_eq!(slow.get("ee55"), Some(&(3000, 700)));
        let text = slow_text(&slow);
        assert_eq!(text, "aa11 1500\ndd44 2000\nee55 3000 700\n");
        assert_eq!(slow_keys(&text), slow);
    }
}
