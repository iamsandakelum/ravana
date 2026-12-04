//! BCPack's tables, read once on the first BCPack request from
//! `bcpack-tables.bin` in Ravana's data folder. The file is checked when
//! it is imported, not here. Without them every BCPack request fails
//! `E_NOTIMPL`: the first with a warning saying why, the rest at debug.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use ravana_core::config::{Config, ConfigOverrides};
use ravana_formats::bcpack::{TABLES_FILE, Tables};

/// The folder the tables are read from, when the runtime or a test named
/// one before the first BCPack request.
static FOLDER: OnceLock<PathBuf> = OnceLock::new();

/// The tables, or why there are none, once asked.
static TABLES: OnceLock<Result<Tables, String>> = OnceLock::new();

/// Whether the warning for missing tables was given.
static WARNED: AtomicBool = AtomicBool::new(false);

/// Names the folder holding the table file, once, before the first
/// BCPack request; false when one was named.
pub fn set_folder(folder: &Path) -> bool {
    FOLDER.set(folder.to_path_buf()).is_ok()
}

/// Ravana's data folder, from its settings with nothing overridden. This
/// crate's own tests look in a folder of their own under the temporary
/// folder, so they never read the settings or the tables of the user's
/// home.
fn data_folder() -> Result<PathBuf, String> {
    if cfg!(test) {
        return Ok(std::env::temp_dir().join("ravana-platform-tests"));
    }
    Config::load(&ConfigOverrides::default())
        .map(|config| config.data_dir())
        .map_err(|error| format!("Ravana's settings do not read: {error}"))
}

/// Reads and parses the table file in `folder`.
fn read(folder: &Path) -> Result<Tables, String> {
    let path = folder.join(TABLES_FILE);
    let bytes = std::fs::read(&path)
        .map_err(|error| format!("{} does not read: {error}", path.display()))?;
    Tables::parse(&bytes).map_err(|error| format!("{} does not parse: {error}", path.display()))
}

/// The tables, read the first time; `None`, with the warning or a debug
/// line, when there are none.
pub fn tables() -> Option<&'static Tables> {
    let loaded = TABLES.get_or_init(|| {
        let folder = FOLDER.get().cloned().map_or_else(data_folder, Ok)?;
        let tables = read(&folder)?;
        tracing::info!(target: "dstorage", folder = %folder.display(), "BCPack tables loaded");
        Ok(tables)
    });
    match loaded {
        Ok(tables) => Some(tables),
        Err(why) => {
            if WARNED.swap(true, Ordering::Relaxed) {
                tracing::debug!(target: "dstorage", "a BCPack request failed: no tables");
            } else {
                tracing::warn!(target: "dstorage", "BCPack requests fail: {why}; import the tables with `ravana get bcpack <file>`");
            }
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::data_folder;

    /// The crate's tests look for the tables under the temporary folder,
    /// never in the user's home.
    #[test]
    fn tests_keep_out_of_the_home() {
        assert!(data_folder().unwrap().starts_with(std::env::temp_dir()));
    }
}
