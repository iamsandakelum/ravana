//! Tests of where the path counts go and of their writing.

use std::ffi::OsString;
use std::path::Path;

use super::{ENDING, FOLDER, INSTRUMENTED, VERSION, file_in, finish, folder_in, start_in, write};

/// The first eight bytes of a file of path counts: the raw profile's magic
/// number, little-endian.
#[cfg(ravana_instrumented)]
const MAGIC: [u8; 8] = [0x81, b'r', b'f', b'o', b'r', b'p', b'l', 0xFF];

/// An environment holding only `pairs`.
fn environment(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> {
    let pairs: Vec<(String, OsString)> = pairs
        .iter()
        .map(|(key, value)| ((*key).to_owned(), OsString::from(value)))
        .collect();
    move |key| {
        pairs
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value.clone())
    }
}

/// The counts go to the home `RAVANA_HOME` names, else to Ravana's under
/// `%LOCALAPPDATA%`; an empty value names nothing.
#[test]
fn counts_go_to_the_home() {
    let named = environment(&[
        ("RAVANA_HOME", r"D:\Tests\home"),
        ("LOCALAPPDATA", r"C:\Users\you\AppData\Local"),
    ]);
    assert_eq!(
        folder_in(named),
        Some(Path::new(r"D:\Tests\home").join(FOLDER))
    );
    let local = environment(&[
        ("RAVANA_HOME", ""),
        ("LOCALAPPDATA", r"C:\Users\you\AppData\Local"),
    ]);
    assert_eq!(
        folder_in(local),
        Some(
            Path::new(r"C:\Users\you\AppData\Local")
                .join("Ravana")
                .join(FOLDER)
        )
    );
    assert_eq!(folder_in(environment(&[])), None);
}

/// Each module's file is named by the module, its process and the second
/// it started, so no run takes another's.
#[test]
fn files_are_named_by_module_process_and_start() {
    let folder = Path::new(r"C:\Users\you\AppData\Local\Ravana").join(FOLDER);
    assert_eq!(
        file_in(&folder, "runtime", 4_812, 1_797_200_000),
        folder.join(format!("runtime-4812-1797200000.{ENDING}"))
    );
}

/// The version marks a build that counts its paths, and only that one.
#[test]
fn the_version_tells_an_instrumented_build() {
    assert!(VERSION.starts_with(env!("CARGO_PKG_VERSION")));
    assert_eq!(VERSION.contains("instrumented"), INSTRUMENTED);
}

/// A build that counts nothing makes no folder and writes nothing.
#[cfg(not(ravana_instrumented))]
#[test]
fn a_plain_build_writes_nothing() {
    let home = tempfile::tempdir().unwrap();
    let folder = home.path().join(FOLDER);
    assert_eq!(start_in(&folder, "test"), None);
    assert!(!write());
    assert!(!finish());
    assert!(!folder.exists());
}

/// An instrumented build writes whole counts to its file, each write in
/// place of the one before, none left half-way, and none after the last.
/// The counts go to `RAVANA_HOME` when it is set, so they can be merged
/// after the test, else to a folder taken away after it.
#[cfg(ravana_instrumented)]
#[test]
fn an_instrumented_build_writes_whole_counts() {
    let temporary = tempfile::tempdir().unwrap();
    let home = std::env::var_os("RAVANA_HOME")
        .filter(|value| !value.is_empty())
        .map_or_else(|| temporary.path().to_path_buf(), std::path::PathBuf::from);
    let folder = home.join(FOLDER);
    let file = start_in(&folder, "test").unwrap();
    assert_eq!(file.parent(), Some(folder.as_path()));
    assert_eq!(start_in(&folder, "again"), Some(file.clone()));
    assert!(write());
    let first = std::fs::read(&file).unwrap();
    assert_eq!(first.get(..8), Some(MAGIC.as_slice()));
    assert!(write());
    assert!(finish());
    let last = std::fs::read(&file).unwrap();
    assert_eq!(last.get(..8), Some(MAGIC.as_slice()));
    assert!(
        last.windows(MAGIC.len())
            .skip(1)
            .all(|bytes| bytes != MAGIC)
    );
    assert!(!write());
    assert!(!finish());
    let mut part = OsString::from(file.as_os_str());
    part.push(".part");
    assert!(!std::path::PathBuf::from(part).exists());
}
