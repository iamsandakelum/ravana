//! What BCPack requests need besides the decoder: its tables, read once
//! from Ravana's data folder, and the record of BCPack requests that
//! `RAVANA_STORAGE_RECORD` asks for, which tests replay against the dump.

use std::fmt::Write as _;
use std::fs::File;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use ravana_formats::bcpack::{TABLES_FILE, TABLES_SHA256, Tables};
use sha2::{Digest, Sha256};

use super::FileState;
use super::request::{MEMORY_SOURCE, Request};
use crate::com::Shared;
use crate::vfs;

/// The tables, read on first use; `None`, after one warning, when they are
/// not imported or are not the file Ravana knows.
pub(super) fn tables() -> Option<&'static Tables> {
    static TABLES: OnceLock<Option<Tables>> = OnceLock::new();
    TABLES
        .get_or_init(|| {
            let read = vfs::data_folder()
                .ok_or("no data folder is mapped")
                .and_then(|folder| read(&folder.join(TABLES_FILE)));
            match read {
                Ok(tables) => {
                    tracing::info!(target: "storage", "BCPack tables loaded");
                    Some(tables)
                }
                Err(why) => {
                    tracing::warn!(
                        target: "storage",
                        "BCPack requests will fail: {why}; import the tables with `ravana get bcpack <file>`"
                    );
                    None
                }
            }
        })
        .as_ref()
}

/// Reads the table file at `path` and checks it is the one Ravana knows.
///
/// # Errors
///
/// Returns why the tables cannot be used.
fn read(path: &Path) -> Result<Tables, &'static str> {
    let bytes = std::fs::read(path).map_err(|_| "the tables are not imported")?;
    let digest = Sha256::digest(&bytes)
        .iter()
        .fold(String::with_capacity(64), |mut text, byte| {
            let _ = write!(text, "{byte:02X}");
            text
        });
    if digest != TABLES_SHA256 {
        return Err("the table file is not the one Ravana knows");
    }
    Tables::parse(&bytes).map_err(|_| "the table file does not read")
}

/// Adds `request` to the record `RAVANA_STORAGE_RECORD` names, if any:
/// its options, offset and sizes, tab-separated, and its file below the
/// game folder, or `memory`.
pub(super) fn note(request: &Request) {
    static RECORD: OnceLock<Option<Mutex<File>>> = OnceLock::new();
    let Some(record) = RECORD.get_or_init(open) else {
        return;
    };
    let source = if request.options & MEMORY_SOURCE == 0 {
        relative(&unsafe { Shared::<FileState>::state(request.source) }.name)
    } else {
        String::from("memory")
    };
    let line = format!(
        "{:#x}\t{}\t{}\t{}\t{}\t{source}\n",
        request.options,
        request.offset,
        request.source_size,
        request.intermediate_size,
        request.destination_size
    );
    if let Ok(mut file) = record.lock() {
        let _ = file.write_all(line.as_bytes());
    }
}

/// The record file `RAVANA_STORAGE_RECORD` names, made unless it would
/// lie in the game folder or a source tree.
fn open() -> Option<Mutex<File>> {
    let path = PathBuf::from(std::env::var_os("RAVANA_STORAGE_RECORD")?);
    let made = ravana_core::guard::ensure_writable(&path, vfs::game_folder().as_deref())
        .map_err(|error| error.to_string())
        .and_then(|()| File::create(&path).map_err(|error| error.to_string()));
    match made {
        Ok(file) => {
            tracing::info!(target: "storage", path = %path.display(), "recording BCPack requests");
            Some(Mutex::new(file))
        }
        Err(error) => {
            tracing::warn!(target: "storage", path = %path.display(), %error, "BCPack requests are not recorded");
            None
        }
    }
}

/// The host path `name` below the game folder, with forward slashes, or
/// as it is when it lies elsewhere.
fn relative(name: &str) -> String {
    vfs::game_folder()
        .and_then(|game| {
            Path::new(name)
                .strip_prefix(game)
                .ok()
                .map(|rest| rest.to_string_lossy().replace('\\', "/"))
        })
        .unwrap_or_else(|| name.to_owned())
}
