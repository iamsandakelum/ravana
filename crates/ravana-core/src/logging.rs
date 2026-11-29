//! Tracing setup shared by the binaries, filtered by `RAVANA_LOG`.

use std::fs::OpenOptions;
use std::path::Path;
use std::sync::Mutex;

use tracing_subscriber::EnvFilter;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

use crate::{CoreError, CoreResult};

/// How logging is set up.
#[derive(Debug, Clone, Copy)]
pub struct LogOptions<'a> {
    /// The filter used when `RAVANA_LOG` is unset or invalid, such as `"info"`.
    pub default_filter: &'a str,
    /// A file that receives every line as well, appended to.
    pub file: Option<&'a Path>,
}

/// Installs the global tracing subscriber. A second call keeps the first
/// subscriber and succeeds.
///
/// # Errors
///
/// Returns [`CoreError::Io`] when the log file cannot be opened.
pub fn init(options: &LogOptions<'_>) -> CoreResult<()> {
    let filter = EnvFilter::try_from_env("RAVANA_LOG")
        .unwrap_or_else(|_| EnvFilter::new(options.default_filter));
    let file_layer = match options.file {
        Some(path) => {
            let file = OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
                .map_err(|source| CoreError::Io {
                    action: "open",
                    path: path.to_path_buf(),
                    source,
                })?;
            Some(
                tracing_subscriber::fmt::layer()
                    .with_ansi(false)
                    .with_target(true)
                    .with_writer(Mutex::new(file)),
            )
        }
        None => None,
    };
    let console_layer = tracing_subscriber::fmt::layer()
        .with_target(true)
        .with_writer(std::io::stderr);
    let _already_installed = tracing_subscriber::registry()
        .with(filter)
        .with(console_layer)
        .with(file_layer)
        .try_init();
    Ok(())
}
