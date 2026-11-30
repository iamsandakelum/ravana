//! The console programs the game passes that the archive lacks, kept on
//! disk when `RAVANA_KEEP_PROGRAMS=1` asks, for `ravana shaders --show` to
//! read by digest: under `programs` in Ravana's cache, each once as
//! `<digest>.bin`, a container as it came, or a compute stage's own parts
//! as the `FSPX` part a container would carry them in.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock, PoisonError};

use ravana_shader::pack;

use crate::pipeline::cache::{self, hex};
use crate::pipeline::library;
use crate::pipeline::program::{Source, StageSource};

/// The folder programs are kept in, made the first time; `None` unless
/// `RAVANA_KEEP_PROGRAMS=1` asks, or when it cannot be made.
fn folder() -> Option<&'static PathBuf> {
    static FOLDER: OnceLock<Option<PathBuf>> = OnceLock::new();
    FOLDER
        .get_or_init(|| {
            if std::env::var("RAVANA_KEEP_PROGRAMS").ok()? != "1" {
                return None;
            }
            let (config, root) = cache::root()?;
            let folder = root.join("programs");
            config
                .create_dir(&folder)
                .inspect_err(|error| {
                    tracing::warn!(target: "pipelines", %error, "the programs the game passes are not kept");
                })
                .ok()?;
            tracing::info!(target: "pipelines", folder = %folder.display(), "keeping the programs the game passes");
            Some(folder)
        })
        .as_ref()
}

/// Keeps `source`'s program when it is not in the archive: the container
/// the call passed, or a compute stage's own parts.
pub(crate) fn stage(source: &StageSource) {
    if folder().is_none() {
        return;
    }
    match (&source.source, &source.fallback) {
        (Source::Passed(bytes), _) => write(&source.digest, || Some(bytes.to_vec())),
        (Source::Archive, Some(parts))
            if !library::wait().is_some_and(|library| library.contains(&source.digest)) =>
        {
            write(&source.digest, || {
                pack::compute_part(&parts.packet, &parts.code, &parts.metadata).ok()
            });
        }
        _ => {}
    }
}

/// Writes what `bytes` gives as the file of `digest`, once a run and only
/// when no earlier run did.
fn write(digest: &[u8; 16], bytes: impl FnOnce() -> Option<Vec<u8>>) {
    static KEPT: Mutex<Option<HashSet<[u8; 16]>>> = Mutex::new(None);
    let Some(folder) = folder() else {
        return;
    };
    let new = KEPT
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get_or_insert_with(HashSet::new)
        .insert(*digest);
    let path = folder.join(format!("{}.bin", hex(digest)));
    if !new || path.exists() {
        return;
    }
    if let Some(bytes) = bytes()
        && let Err(error) = std::fs::write(&path, bytes)
    {
        tracing::warn!(target: "pipelines", path = %path.display(), %error, "a program is not kept");
    }
}
