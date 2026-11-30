//! The pipelines draws and dispatches had to wait for, kept in Ravana's
//! cache from run to run so the next run builds them first, ahead of the
//! rest of the background queue. The list only orders building: every
//! pipeline the game makes is built whether it is on the list or not.

use std::collections::HashSet;
use std::fs::{File, OpenOptions};
use std::io::Write as _;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock, PoisonError};

use crate::pipeline::describe::Key;

/// The most keys read from the list, so a list that only grows stays quick
/// to read.
const MOST_READ: usize = 1 << 16;

/// The list's file, in the pipelines folder of Ravana's cache; `None` when
/// Ravana has no home to write to.
fn path() -> Option<PathBuf> {
    let (_, root) = super::cache::root()?;
    Some(root.join("pipelines").join("waited.txt"))
}

/// The key a line of the list names, if it names one.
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

/// The pipelines earlier runs waited for, read the first time.
fn earlier_runs() -> &'static HashSet<Key> {
    static EARLIER: OnceLock<HashSet<Key>> = OnceLock::new();
    EARLIER.get_or_init(|| {
        let keys: HashSet<Key> = path()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .map_or_else(HashSet::new, |text| {
                text.lines().filter_map(key_of).take(MOST_READ).collect()
            });
        tracing::info!(target: "pipelines", pipelines = keys.len(), "pipelines earlier runs waited for are built first");
        keys
    })
}

/// Whether an earlier run waited for the pipeline with `key`.
pub(crate) fn earlier(key: &Key) -> bool {
    earlier_runs().contains(key)
}

/// The pipelines this run has waited for that earlier runs had not, and
/// the list's file once opened.
static NOTED: Mutex<Option<(HashSet<Key>, Option<File>)>> = Mutex::new(None);

/// Adds the pipeline with `key`, which a draw or dispatch waits for, to
/// the list, once.
pub(crate) fn note(key: &Key) {
    if earlier(key) {
        return;
    }
    let mut noted = NOTED.lock().unwrap_or_else(PoisonError::into_inner);
    let (seen, file) = noted.get_or_insert_with(|| {
        let file = path().and_then(|path| {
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
