//! Errors of the foundation crate.

use std::path::PathBuf;

/// The result type of this crate.
pub type CoreResult<T> = Result<T, CoreError>;

/// What can go wrong while resolving configuration or guarding a path.
#[derive(Debug, thiserror::Error)]
pub enum CoreError {
    /// A file or directory could not be read, created or resolved.
    #[error("cannot {action} {path}: {source}")]
    Io {
        /// What was being attempted, such as "read" or "create".
        action: &'static str,
        /// The path involved.
        path: PathBuf,
        /// The underlying error.
        #[source]
        source: std::io::Error,
    },
    /// The configuration file is not valid TOML of the expected shape.
    #[error("invalid configuration in {path}: {source}")]
    Config {
        /// The configuration file.
        path: PathBuf,
        /// What the parser reported.
        #[source]
        source: toml::de::Error,
    },
    /// A configuration file named explicitly does not exist.
    #[error("the configuration file {0} does not exist")]
    MissingConfig(PathBuf),
    /// A change to the settings file was refused, the file left as it was:
    /// the changed text would not read as Ravana's settings with the
    /// change in it.
    #[error("{path} was left as it was: {reason}")]
    Settings {
        /// The settings file.
        path: PathBuf,
        /// Why the change was refused.
        reason: String,
    },
    /// An environment variable holds a value Ravana does not accept.
    #[error("{variable}: {reason}")]
    Environment {
        /// The variable.
        variable: &'static str,
        /// Why its value was refused.
        reason: String,
    },
    /// No directory could be found for Ravana's own data.
    #[error("cannot determine Ravana's home directory; set RAVANA_HOME")]
    NoHome,
    /// A write was refused because the path is inside a Ravana source tree.
    #[error("refusing to write {path}: it is inside the Ravana source tree at {root}")]
    InsideSourceTree {
        /// The refused path.
        path: PathBuf,
        /// The root of the source tree.
        root: PathBuf,
    },
    /// A write was refused because the path is inside the game directory.
    #[error("refusing to write {path}: the game directory {game_dir} is read-only")]
    InsideGameDirectory {
        /// The refused path.
        path: PathBuf,
        /// The game directory.
        game_dir: PathBuf,
    },
}
