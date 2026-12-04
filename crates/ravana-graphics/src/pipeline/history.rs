//! The pipelines' play history, spec 09 3.16: the early list, the keys of
//! the pipelines draws and dispatches asked for in earlier runs, whose
//! records are started at their creation, so the title's loading makes
//! them before its frames ask; and the slow list, the pipelines whose
//! making took a second or more, a few of which are made at once. Both are
//! files beside the pipeline library, read at their first use and written
//! when the build queue drains. A run whose early list is empty when first
//! read is a cold start, whose first frames the output holds while many
//! pipelines wait.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::{LazyLock, Mutex, PoisonError};

use super::library;
use super::translation;

/// The early list's file.
const EARLY: &str = "early-pipelines.txt";

/// The slow list's file.
const SLOW: &str = "slow-pipelines.txt";

/// The most keys the early list keeps.
const MOST_EARLY: usize = 100_000;

/// A making that took this many milliseconds or more is slow.
const SLOW_MS: u64 = 1000;

/// The lists, read at first use.
#[derive(Debug, Default)]
struct Lists {
    /// Whether the files were read.
    read: bool,
    /// Whether the early list was empty when read.
    cold: bool,
    /// The keys of the early list.
    early: HashSet<String>,
    /// The slow pipelines' keys, each with the milliseconds it took.
    slow: HashMap<String, u64>,
    /// Whether either changed since read or written.
    changed: bool,
}

/// The lists.
static LISTS: LazyLock<Mutex<Lists>> = LazyLock::new(|| Mutex::new(Lists::default()));

/// The keys of an early list's `text`, one a line, blank lines left out.
pub fn early_keys(text: &str) -> HashSet<String> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect()
}

/// The slow pipelines of a slow list's `text`, lines of a key and the
/// milliseconds it took, a later line of a key standing over an earlier;
/// lines that do not read are left out.
pub fn slow_keys(text: &str) -> HashMap<String, u64> {
    let mut slow = HashMap::new();
    for line in text.lines() {
        let mut words = line.split_whitespace();
        if let (Some(key), Some(ms)) = (words.next(), words.next())
            && let Ok(ms) = ms.parse::<u64>()
        {
            slow.insert(key.to_owned(), ms);
        }
    }
    slow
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

/// Whether the record of `key` is started at its creation, asked for in
/// an earlier run.
pub fn wanted_early(key: &str) -> bool {
    lists().early.contains(key)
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
    if lists.slow.get(key).is_none_or(|&known| ms > known) {
        lists.slow.insert(key.to_owned(), ms);
        lists.changed = true;
    }
}

/// Writes the lists when they changed, said when they cannot be.
pub fn save() {
    let mut lists = lists();
    if !lists.changed {
        return;
    }
    let Some(folder) = folder() else {
        return;
    };
    let mut early: Vec<&String> = lists.early.iter().collect();
    early.sort_unstable();
    let early = early.iter().fold(String::new(), |mut text, key| {
        let _ = writeln!(text, "{key}");
        text
    });
    let mut slow: Vec<(&String, &u64)> = lists.slow.iter().collect();
    slow.sort_unstable();
    let slow = slow.iter().fold(String::new(), |mut text, (key, ms)| {
        let _ = writeln!(text, "{key} {ms}");
        text
    });
    let written = std::fs::create_dir_all(&folder)
        .and_then(|()| std::fs::write(folder.join(EARLY), early))
        .and_then(|()| std::fs::write(folder.join(SLOW), slow));
    match written {
        Ok(()) => lists.changed = false,
        Err(error) => {
            tracing::warn!(target: "pipelines", %error, "the pipelines' play history could not be written");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{early_keys, slow_keys};

    /// An early list's keys, a line each, blank lines and spaces left out;
    /// a slow list's later line of a key standing, lines that do not read
    /// left out.
    #[test]
    fn reads_lists() {
        let early = early_keys("aa11\n\n  bb22 \ncc33\n");
        assert_eq!(early.len(), 3);
        assert!(early.contains("bb22"));
        let slow = slow_keys("aa11 1200\nbb22 x\ncc33\naa11 1500\ndd44 2000 extra\n");
        assert_eq!(slow.len(), 2);
        assert_eq!(slow.get("aa11"), Some(&1500));
        assert_eq!(slow.get("dd44"), Some(&2000));
    }
}
