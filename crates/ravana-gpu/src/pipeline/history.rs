//! What earlier runs did with the game's pipelines, kept in Ravana's cache
//! from run to run as lists of keys: those a draw or dispatch had to wait
//! for, and those it drew with. In the game's own process only pipelines on
//! these lists are built before a draw asks for them, those waited for
//! first; `ravana warm` builds the rest into the driver's cache, so a draw
//! that asks for one finds it quickly. A run adds a key to the list of
//! pipelines drawn with once, so how many lines name it says in how many
//! runs it was drawn with.

use std::collections::HashSet;
use std::fs::{File, OpenOptions};
use std::io::Write as _;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock, PoisonError};

use crate::pipeline::describe::Key;

/// The most lines read from a list, so a list that only grows stays quick
/// to read.
const MOST_READ: usize = 1 << 20;

/// A list of pipeline keys kept from run to run.
#[derive(Debug)]
pub(crate) struct List {
    /// The file's name in the pipelines folder of Ravana's cache.
    file: &'static str,
    /// What the log says once the list is read.
    read_note: &'static str,
    /// Whether a key earlier runs added is added again, once a run.
    counted: bool,
    /// The keys earlier runs added, read the first time.
    earlier: OnceLock<HashSet<Key>>,
    /// The keys this run added, and the file once opened.
    noted: Mutex<Option<(HashSet<Key>, Option<File>)>>,
}

/// The pipelines draws and dispatches waited for, built first.
pub(crate) static WAITED: List = List {
    file: "early-pipelines.txt",
    read_note: "pipelines earlier runs waited for are built first",
    counted: false,
    earlier: OnceLock::new(),
    noted: Mutex::new(None),
};

/// The pipelines draws and dispatches drew with, built before a draw asks
/// for them.
pub(crate) static USED: List = List {
    file: "used.txt",
    read_note: "pipelines earlier runs drew with are built before a draw asks",
    counted: true,
    earlier: OnceLock::new(),
    noted: Mutex::new(None),
};

/// The key a line of a list names, if it names one.
fn key_of(line: &str) -> Option<Key> {
    let line = line.trim();
    if line.len() != 64 {
        return None;
    }
    let mut key = [0_u8; 32];
    for (byte, pair) in key.iter_mut().zip(line.as_bytes().as_chunks::<2>().0) {
        *byte = u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()?;
    }
    Some(key)
}

impl List {
    /// The list's file; `None` when Ravana has no home to write to.
    fn path(&self) -> Option<PathBuf> {
        let (_, root) = super::cache::root()?;
        Some(root.join("pipelines").join(self.file))
    }

    /// The keys earlier runs added, read the first time.
    pub(crate) fn earlier_keys(&self) -> &HashSet<Key> {
        self.earlier.get_or_init(|| {
            let keys: HashSet<Key> = self
                .path()
                .and_then(|path| std::fs::read_to_string(path).ok())
                .map_or_else(HashSet::new, |text| {
                    text.lines().take(MOST_READ).filter_map(key_of).collect()
                });
            tracing::info!(target: "pipelines", pipelines = keys.len(), "{}", self.read_note);
            keys
        })
    }

    /// Whether an earlier run added the pipeline with `key`.
    pub(crate) fn earlier(&self, key: &Key) -> bool {
        self.earlier_keys().contains(key)
    }

    /// Adds the pipeline with `key` to the list, once this run; a key an
    /// earlier run added only to a counted list.
    pub(crate) fn note(&self, key: &Key) {
        if !self.counted && self.earlier(key) {
            return;
        }
        let mut noted = self.noted.lock().unwrap_or_else(PoisonError::into_inner);
        let (seen, file) = noted.get_or_insert_with(|| {
            let file = self.path().and_then(|path| {
                if let Some(folder) = path.parent() {
                    let _ = std::fs::create_dir_all(folder);
                }
                OpenOptions::new().create(true).append(true).open(path).ok()
            });
            (HashSet::new(), file)
        });
        if !seen.insert(*key) {
            return;
        }
        if let Some(file) = file {
            let _ = writeln!(file, "{}", super::cache::hex(key));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::key_of;

    /// A line of 64 hex digits names a key; anything else names none.
    #[test]
    fn reads_keys() {
        let line = "00ff".repeat(16);
        let key = key_of(&line).unwrap();
        assert_eq!((key[0], key[1], key[31]), (0, 0xff, 0xff));
        assert!(key_of("00ff").is_none());
        assert!(key_of(&"zz".repeat(32)).is_none());
    }
}
