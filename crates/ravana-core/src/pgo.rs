//! Profile-guided optimisation. A build made by `cargo xtask dist
//! --pgo-generate` counts how often each path of its code runs. Each module
//! started here writes its counts to a file of its own in the `pgo` folder
//! of Ravana's home every 60 seconds, and once more as Ravana ends the
//! process, as the game may end it without the C runtime's exit handlers.
//! `cargo xtask pgo-merge` merges the files for `cargo xtask dist
//! --pgo-use`. Any other build writes nothing.

#[cfg(ravana_instrumented)]
mod counts;
#[cfg(test)]
mod tests;

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Whether this build counts the paths its code runs.
const INSTRUMENTED: bool = cfg!(ravana_instrumented);

/// The version as Ravana states it: the package's, marked on a build that
/// counts its paths, so that one is never taken for a release.
pub const VERSION: &str = if INSTRUMENTED {
    concat!(
        env!("CARGO_PKG_VERSION"),
        " (instrumented for profile-guided optimisation)"
    )
} else {
    env!("CARGO_PKG_VERSION")
};

/// The folder of Ravana's home the counts go to.
pub const FOLDER: &str = "pgo";

/// The ending of a file of counts.
pub const ENDING: &str = "profraw";

/// How often a module writes its counts while it runs.
pub const EVERY: Duration = Duration::from_secs(60);

/// The folder the counts go to: [`FOLDER`] in Ravana's home,
/// `RAVANA_HOME` when set, else `Ravana` under `%LOCALAPPDATA%`; none
/// when neither is set.
pub fn folder() -> Option<PathBuf> {
    folder_in(|key| std::env::var_os(key))
}

/// [`folder`], read from `environment`.
fn folder_in(environment: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let named = |key: &str| {
        environment(key)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    named("RAVANA_HOME")
        .or_else(|| named("LOCALAPPDATA").map(|base| base.join("Ravana")))
        .map(|home| home.join(FOLDER))
}

/// The file in `folder` the counts of `module` go to, for process
/// `process` started `seconds` after 1970.
#[cfg(any(ravana_instrumented, test))]
fn file_in(folder: &Path, module: &str, process: u32, seconds: u64) -> PathBuf {
    folder.join(format!("{module}-{process}-{seconds}.{ENDING}"))
}

/// Starts writing this module's counts as `module` in [`folder`]: every
/// [`EVERY`] and at [`finish`]. The file, once started; none on a build
/// that counts nothing, where no home is known, or where the folder cannot
/// be made or named. Only the first call starts.
pub fn start(module: &str) -> Option<PathBuf> {
    start_in(&folder()?, module)
}

/// [`start`], in `folder`.
#[cfg(ravana_instrumented)]
fn start_in(folder: &Path, module: &str) -> Option<PathBuf> {
    counts::start(folder, module)
}

/// [`start`], in `folder`: a build that counts nothing starts nothing.
#[cfg(not(ravana_instrumented))]
fn start_in(_folder: &Path, _module: &str) -> Option<PathBuf> {
    None
}

/// Writes this module's counts now, unless [`finish`] made the last write;
/// whether they were written.
#[cfg(ravana_instrumented)]
pub fn write() -> bool {
    counts::write(false)
}

/// Writes this module's counts now: a build that counts nothing writes
/// nothing.
#[cfg(not(ravana_instrumented))]
pub fn write() -> bool {
    false
}

/// Writes this module's counts for the last time, as Ravana ends the
/// process: no later write writes, the C runtime's at the process's end
/// among them. Whether they were written.
#[cfg(ravana_instrumented)]
pub fn finish() -> bool {
    counts::write(true)
}

/// Writes this module's counts for the last time: a build that counts
/// nothing writes nothing.
#[cfg(not(ravana_instrumented))]
pub fn finish() -> bool {
    false
}
