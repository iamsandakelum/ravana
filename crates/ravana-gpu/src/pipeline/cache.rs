//! Translations kept on disk, one file a container stage, in Ravana's
//! cache as [`ravana_shader::kept`] lays them out; refusals are kept too,
//! so a program the translator does not take is not tried again every
//! run.

use std::path::PathBuf;
use std::sync::OnceLock;

use ravana_shader::kept;
use ravana_shader::native::Stage;

use crate::pipeline::program::Translated;

/// The cache the translations are kept in; `None` when Ravana has no home
/// to write to.
fn cache() -> Option<&'static PathBuf> {
    static CACHE: OnceLock<Option<PathBuf>> = OnceLock::new();
    CACHE.get_or_init(|| root().map(|(_, root)| root)).as_ref()
}

/// Ravana's configuration and the folder its caches go in.
#[cfg(not(test))]
pub(super) fn root() -> Option<(ravana_core::Config, PathBuf)> {
    let config = ravana_core::Config::load(&ravana_core::ConfigOverrides::default()).ok()?;
    let root = config.cache_dir();
    Some((config, root))
}

/// Ravana's configuration and, for tests, a folder of their own outside
/// the user's caches.
#[cfg(test)]
pub(super) fn root() -> Option<(ravana_core::Config, PathBuf)> {
    let config = ravana_core::Config::load(&ravana_core::ConfigOverrides::default()).ok()?;
    let root = std::env::temp_dir().join(format!("ravana-tests-{}", std::process::id()));
    Some((config, root))
}

/// The folder play history is kept in: what earlier runs waited for, drew
/// with and derived.
#[cfg(not(test))]
pub(super) fn history() -> Option<PathBuf> {
    root().map(|(config, _)| config.play_history_dir())
}

/// The folder play history is kept in, for tests one of their own.
#[cfg(test)]
pub(super) fn history() -> Option<PathBuf> {
    root().map(|(_, root)| root.join("play-history"))
}

/// `bytes` in lowercase hexadecimal.
pub(crate) fn hex(bytes: &[u8]) -> String {
    kept::hex(bytes)
}

/// The kept translation of the program of `stage` in the container of
/// `digest`, or its refusal; `None` when none is kept.
pub(crate) fn load(digest: &[u8; 16], stage: Stage) -> Option<Result<Translated, String>> {
    kept::load(cache()?, digest, stage)
}

/// Keeps `result` as the translation of the program of `stage` in the
/// container of `digest`. Failures to write are only logged.
pub(crate) fn store(digest: &[u8; 16], stage: Stage, result: &Result<Translated, String>) {
    let Some(cache) = cache() else {
        return;
    };
    if let Err(error) = kept::store(cache, digest, stage, result) {
        tracing::debug!(target: "pipelines", %error, "a translation was not kept");
    }
}
