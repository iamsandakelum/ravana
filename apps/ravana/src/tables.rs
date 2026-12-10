//! Microsoft's BCPack decoder tables, which the game's streamed textures
//! need: whether they are imported and checked in Ravana's data folder,
//! the copy a release build of `ravana.exe` carries inside it, what every
//! message tells a person to do for them (run `ravana get bcpack`, which
//! copies them there from `ravana.exe`, or on a build made without them
//! `ravana get bcpack FILE` with a copy of one's own, or put a copy there),
//! the files that
//! may be them in the places a person leaves a download (beside
//! `ravana.exe`, then Downloads, then the Desktop), taken in quietly, and
//! keeping them as `ravana get bcpack` does. Every start looks for them
//! when they are missing, copies them from `ravana.exe` when it carries
//! them, and is refused, with what to do, while they still are; nothing
//! downloads them. The launch screen and the run view read the file
//! itself, and nothing of this is logged.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use ravana_core::Config;
use ravana_core::panel::{Mark, Piece, Tone};
use ravana_core::sheet::{Row, Sheet};
use ravana_formats::bcpack::{TABLES_BYTES, TABLES_FILE, TABLES_SHA256};
use ravana_sys::folders::{self, Known};

/// The part of a file's name, in any case, that makes it one the search
/// reads; the tables' own name has it.
const MARK: &str = "bcpack";

/// What the tables are, in the launch screen's words.
pub(crate) const WHAT: &str = "BCPack decoder tables";

/// Why a start needs the tables.
pub(crate) const WHY: &str = "the game's streamed textures need them: without them faces, bodies and much of the world draw black";

/// Where to put the tables for `config`'s starts: its data folder, as views
/// show a path.
pub(crate) fn put(config: &Config) -> String {
    format!(
        "put {TABLES_FILE} in {}",
        crate::words::shown_path(&config.data_dir())
    )
}

/// Where a copy this program carries comes from, in sheets and news.
pub(crate) const CARRIED: &str = "ravana.exe";

/// The BCPack tables built into this program by a release build.
#[cfg(embedded_tables)]
const EMBEDDED: Option<&[u8]> = Some(include_bytes!(env!("RAVANA_TABLES_PATH")));

/// The BCPack tables built into this program by a release build.
#[cfg(not(embedded_tables))]
const EMBEDDED: Option<&[u8]> = None;

/// The tables this program carries, when its build put them in and they
/// are the ones Ravana's decoder is written against: their size and their
/// SHA-256 are the ones it knows.
pub(crate) fn carried() -> Option<&'static [u8]> {
    EMBEDDED.filter(|bytes| is_bytes(bytes, TABLES_BYTES, TABLES_SHA256))
}

/// Whether `bytes` are `size` long and their SHA-256 is `hash`.
fn is_bytes(bytes: &[u8], size: usize, hash: &str) -> bool {
    bytes.len() == size && crate::get::sha256(bytes).eq_ignore_ascii_case(hash)
}

/// The command that gets the tables on this build, and what it does:
/// `ravana get bcpack` copies the tables this program carries; on a build
/// made without them, `ravana get bcpack FILE` imports a copy one has.
fn command() -> (&'static str, &'static str) {
    if carried().is_some() {
        ("run ravana get bcpack", "copies them from ravana.exe")
    } else {
        ("run ravana get bcpack FILE", "imports a copy you have")
    }
}

/// What to do for `config`'s starts to have the tables: copy them from this
/// program into its data folder when it carries them, else import a copy
/// of one's own there, or put a copy there, as views show a path.
pub(crate) fn get(config: &Config) -> String {
    let (run, does) = command();
    format!(
        "{run}, which {does} into {}, or put your own {TABLES_FILE} there",
        crate::words::shown_path(&config.data_dir())
    )
}

/// The tables as a start or Enter on their row finds them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Found {
    /// Imported and checked already.
    Ready,
    /// Copied just now from the copy this program carries.
    Carried,
    /// Imported just now from this file.
    Imported(PathBuf),
    /// Not imported, not carried, and no file in the places looked in is
    /// them.
    Missing,
}

/// Where `config`'s data folder keeps the tables.
pub(crate) fn kept(config: &Config) -> PathBuf {
    config.data_dir().join(TABLES_FILE)
}

/// Whether the tables imported in `config`'s data folder are the ones
/// Ravana's decoder is written against: their SHA-256 is the one it knows.
pub(crate) fn ready(config: &Config) -> bool {
    is_tables(&kept(config), TABLES_BYTES, TABLES_SHA256)
}

/// Whether the file at `path` is `bytes` long and its SHA-256 is `hash`.
fn is_tables(path: &Path, bytes: usize, hash: &str) -> bool {
    let sized = std::fs::metadata(path).is_ok_and(|found| {
        found.is_file() && usize::try_from(found.len()).is_ok_and(|length| length == bytes)
    });
    sized
        && std::fs::read(path)
            .is_ok_and(|read| crate::get::sha256(&read).eq_ignore_ascii_case(hash))
}

/// The folders a person may have left the tables in: beside `ravana.exe`,
/// then Downloads, then the Desktop, those Windows names.
pub(crate) fn places() -> Vec<PathBuf> {
    let beside = std::env::current_exe()
        .ok()
        .and_then(|program| program.parent().map(Path::to_path_buf));
    beside
        .into_iter()
        .chain(folders::known(Known::Downloads))
        .chain(folders::known(Known::Desktop))
        .collect()
}

/// The first file in `folders`, in their order and each one's by name,
/// whose name has [`MARK`] in it in any case and that is `bytes` long with
/// the SHA-256 `hash`; none when no such file is there.
pub(crate) fn find_in(folders: &[PathBuf], bytes: usize, hash: &str) -> Option<PathBuf> {
    folders.iter().find_map(|folder| {
        let mut named: Vec<PathBuf> = std::fs::read_dir(folder)
            .ok()?
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .filter(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.to_ascii_lowercase().contains(MARK))
            })
            .collect();
        named.sort();
        named.into_iter().find(|path| is_tables(path, bytes, hash))
    })
}

/// Keeps `bytes`, the tables, in `config`'s data folder, written beside
/// them first and renamed into place, as `ravana get bcpack` keeps them;
/// where they are kept.
///
/// # Errors
///
/// Returns an error when the data folder cannot be made or the file cannot
/// be written or renamed.
pub(crate) fn keep(config: &Config, bytes: &[u8]) -> Result<PathBuf> {
    let folder = config.data_dir();
    config.create_dir(&folder)?;
    let target = folder.join(TABLES_FILE);
    let partial = target.with_extension("part");
    std::fs::write(&partial, bytes).with_context(|| format!("writing {}", partial.display()))?;
    std::fs::rename(&partial, &target).with_context(|| format!("keeping {}", target.display()))?;
    Ok(target)
}

/// The tables for `config` as a start finds them, against tables `bytes`
/// long with the SHA-256 `hash`: ready when imported and checked; else
/// copied from `carried`, the copy this program carries, when it is them;
/// else imported from the first file in `folders` that is them; else
/// missing.
///
/// # Errors
///
/// Returns an error when the copy carried or a file found cannot be read
/// or kept.
pub(crate) fn find_or_import(
    config: &Config,
    folders: &[PathBuf],
    (bytes, hash): (usize, &str),
    carried: Option<&[u8]>,
) -> Result<Found> {
    if is_tables(&kept(config), bytes, hash) {
        return Ok(Found::Ready);
    }
    if let Some(carried) = carried.filter(|carried| is_bytes(carried, bytes, hash)) {
        keep(config, carried)?;
        return Ok(Found::Carried);
    }
    let Some(file) = find_in(folders, bytes, hash) else {
        return Ok(Found::Missing);
    };
    let read = std::fs::read(&file).with_context(|| format!("reading {}", file.display()))?;
    if !crate::get::sha256(&read).eq_ignore_ascii_case(hash) {
        bail!("{} changed while it was read", file.display());
    }
    keep(config, &read)?;
    Ok(Found::Imported(file))
}

/// [`find_or_import`] with the copy this program carries and the places a
/// person leaves the tables, for the tables Ravana's decoder is written
/// against; missing when they cannot be read or kept.
pub(crate) fn ensure(config: &Config) -> Found {
    find_or_import(config, &places(), (TABLES_BYTES, TABLES_SHA256), carried())
        .unwrap_or(Found::Missing)
}

/// What a start of `config` refused for want of the tables says, with what
/// to do.
pub(crate) fn refused(config: &Config) -> String {
    format!(
        "The BCPack tables are not here, and {WHY}. To start, {}.",
        get(config)
    )
}

/// A plain piece of text.
fn plain(text: &str) -> Piece {
    (Tone::Plain, text.to_owned())
}

/// The sheet of a start of `config` refused for want of the tables, in the
/// run view's look: the tables missing and why, what to do a step a row,
/// and that nothing was started, or that a key closes the window when
/// `alone`.
pub(crate) fn refusal(config: &Config, alone: bool) -> Sheet {
    let hint = if alone {
        crate::stopped::KEY
    } else {
        "nothing was started"
    };
    Sheet::new("run")
        .context(WHAT)
        .block(vec![Row::status(
            Mark::Failed,
            "BCPack",
            vec![plain("not here: "), plain(WHY)],
        )])
        .block(vec![
            Row::item(
                Mark::Waiting,
                command().0,
                &format!("{}, then start again", command().1),
            ),
            Row::item(
                Mark::Waiting,
                &format!("or {}", put(config)),
                "your own copy",
            ),
        ])
        .footer(vec![plain("the game was not started")], hint)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::{Found, find_in, find_or_import, kept, refusal, refused};
    use crate::launch::model::tests::config;

    /// The SHA-256 of `bytes` as the tables' hash is written.
    fn hash(bytes: &[u8]) -> String {
        crate::get::sha256(bytes)
    }

    /// In a folder holding a file named for the tables that is not them and
    /// one with bcpack in its name that is, the search finds the second;
    /// a file that is them but named otherwise, and the first alone, are
    /// not found; a start then imports the one found into the data folder,
    /// ready from then on, and finds the tables missing with nothing to
    /// import.
    #[test]
    fn finds_and_imports_the_tables() {
        let tables = b"the tables, as a test has them".to_vec();
        let wanted = (tables.len(), hash(&tables));
        let folder = tempfile::tempdir().unwrap();
        let wrong = folder.path().join("bcpack-tables.bin");
        std::fs::write(&wrong, vec![7_u8; tables.len()]).unwrap();
        let other = folder.path().join("tables.bin");
        std::fs::write(&other, &tables).unwrap();
        let folders = vec![PathBuf::from(folder.path())];
        assert_eq!(find_in(&folders, wanted.0, &wanted.1), None);
        let right = folder.path().join("Downloaded BCPack tables (1).bin");
        std::fs::write(&right, &tables).unwrap();
        assert_eq!(find_in(&folders, wanted.0, &wanted.1), Some(right.clone()));
        let home = tempfile::tempdir().unwrap();
        let settings = config(home.path().to_path_buf());
        let found = find_or_import(&settings, &folders, (wanted.0, &wanted.1), None).unwrap();
        assert_eq!(found, Found::Imported(right));
        assert_eq!(std::fs::read(kept(&settings)).unwrap(), tables);
        assert_eq!(
            find_or_import(&settings, &[], (wanted.0, &wanted.1), None).unwrap(),
            Found::Ready
        );
        let empty = tempfile::tempdir().unwrap();
        let bare = config(empty.path().to_path_buf());
        assert_eq!(
            find_or_import(&bare, &[], (wanted.0, &wanted.1), None).unwrap(),
            Found::Missing
        );
    }

    /// A copy this program carries is copied in before any folder is
    /// looked in, once it is the tables; a copy that is not them is passed
    /// over for the folders, and the tables already in the data folder
    /// stay as they are.
    #[test]
    fn copies_the_tables_it_carries() {
        let tables = b"the tables, as a test has them".to_vec();
        let wanted = (tables.len(), hash(&tables));
        let folder = tempfile::tempdir().unwrap();
        let left = folder.path().join("bcpack-tables.bin");
        std::fs::write(&left, &tables).unwrap();
        let folders = vec![PathBuf::from(folder.path())];
        let home = tempfile::tempdir().unwrap();
        let settings = config(home.path().to_path_buf());
        let found = find_or_import(&settings, &folders, (wanted.0, &wanted.1), Some(&tables));
        assert_eq!(found.unwrap(), Found::Carried);
        assert_eq!(std::fs::read(kept(&settings)).unwrap(), tables);
        assert_eq!(
            find_or_import(&settings, &folders, (wanted.0, &wanted.1), Some(&tables)).unwrap(),
            Found::Ready
        );
        let other = tempfile::tempdir().unwrap();
        let fresh = config(other.path().to_path_buf());
        let wrong = vec![7_u8; tables.len()];
        assert_eq!(
            find_or_import(&fresh, &folders, (wanted.0, &wanted.1), Some(&wrong)).unwrap(),
            Found::Imported(left)
        );
    }

    /// A start refused says why and what to do, on its sheet and in its
    /// words: on a build made without the tables, import a copy of one's own
    /// into the home's data folder, or put the file there; neither names the
    /// places a copy is taken in from.
    #[test]
    fn a_start_without_the_tables_says_what_to_do() {
        let home = tempfile::tempdir().unwrap();
        let settings = config(home.path().to_path_buf());
        let folder = crate::words::shown_path(&settings.data_dir());
        let words = refused(&settings);
        assert!(words.contains("streamed textures"), "{words}");
        assert!(
            words.contains(&format!(
                "run ravana get bcpack FILE, which imports a copy you have into {folder}, or put \
                 your own bcpack-tables.bin there."
            )),
            "{words}"
        );
        assert!(!words.contains("Downloads"), "{words}");
        let drawn = refusal(&settings, false)
            .framed(100, &ravana_core::panel::PLAIN)
            .join("\n");
        assert!(
            drawn.contains("not here: the game's streamed textures"),
            "{drawn}"
        );
        assert!(drawn.contains("run ravana get bcpack FILE"), "{drawn}");
        assert!(
            drawn.contains("imports a copy you have, then start again"),
            "{drawn}"
        );
        assert!(
            drawn.contains(&format!("or put bcpack-tables.bin in {folder}")),
            "{drawn}"
        );
        assert!(!drawn.contains("Downloads"), "{drawn}");
        assert!(drawn.contains("the game was not started"), "{drawn}");
    }
}
