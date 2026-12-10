//! Builds the release as one file: the runtime library first, then
//! `ravana.exe` with it built in, so a player gets a single program and
//! nothing beside it. The BCPack tables in the data folder of the home of
//! whoever builds go in too when they are there, so a start copies them
//! into place with nothing to fetch; a build without them has its player
//! import a copy with `ravana get bcpack FILE` instead.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;

use ravana_formats::bcpack::{TABLES_BYTES, TABLES_FILE, TABLES_SHA256};
use sha2::{Digest, Sha256};

use crate::TaskResult;

/// The runtime library's package.
const RUNTIME_PACKAGE: &str = "ravana-runtime";

/// The runtime library's file.
const RUNTIME_FILE: &str = "ravana_runtime.dll";

/// The variable that hands the runtime library to `ravana.exe`'s build.
const RUNTIME_VARIABLE: &str = "RAVANA_EMBED_RUNTIME";

/// The variable that hands the BCPack tables to `ravana.exe`'s build.
const TABLES_VARIABLE: &str = "RAVANA_EMBED_TABLES";

/// Builds `ravana.exe` with the runtime library inside it, in the `dist`
/// folder of the build's target folder: `CARGO_TARGET_DIR` when set, else
/// `target` under `root`.
///
/// # Errors
///
/// Returns a message when a build step fails.
pub(crate) fn run(root: &Path) -> TaskResult {
    cargo(
        root,
        &["build", "--profile", "dist", "-p", RUNTIME_PACKAGE],
        &[],
    )?;
    let built = target(root).join("dist");
    let library = built.join(RUNTIME_FILE);
    if !library.is_file() {
        return Err(format!("{} was not built", library.display()));
    }
    let tables = tables();
    let mut embedded = vec![(RUNTIME_VARIABLE, library.to_string_lossy().into_owned())];
    if let Ok(file) = &tables {
        embedded.push((TABLES_VARIABLE, file.to_string_lossy().into_owned()));
    }
    cargo(
        root,
        &[
            "build",
            "--profile",
            "dist",
            "-p",
            "ravana",
            "--bin",
            "ravana",
        ],
        &embedded,
    )?;
    let program = built.join("ravana.exe");
    let size = std::fs::metadata(&program)
        .map_err(|error| format!("{}: {error}", program.display()))?
        .len();
    let carried = if tables.is_ok() {
        "runtime and BCPack tables built in"
    } else {
        "runtime built in"
    };
    println!(
        "single-file build: {} ({:.1} MB, {carried})",
        program.display(),
        f64::from(u32::try_from(size).unwrap_or(u32::MAX)) / 1_048_576.0
    );
    match &tables {
        Ok(file) => println!("BCPack tables built in from {}", file.display()),
        Err(why) => println!(
            "BCPack tables not built in: {why}; its players import a copy with ravana get bcpack FILE"
        ),
    }
    Ok(())
}

/// The BCPack tables in the data folder of the home of whoever builds, as
/// an absolute path: `RAVANA_HOME` when set and not empty, else `Ravana`
/// under `LOCALAPPDATA`; a home named by `--home` or `[paths] home` is not
/// read. When that file is not there, or its size and SHA-256 are not the
/// ones `ravana.exe` checks before it uses them, why not.
fn tables() -> Result<PathBuf, String> {
    let home = std::env::var_os("RAVANA_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("LOCALAPPDATA")
                .filter(|value| !value.is_empty())
                .map(|local| PathBuf::from(local).join("Ravana"))
        })
        .ok_or_else(|| String::from("neither RAVANA_HOME nor LOCALAPPDATA is set"))?;
    let file = std::path::absolute(home.join("data").join(TABLES_FILE))
        .map_err(|error| format!("the BCPack tables' path: {error}"))?;
    let bytes = std::fs::read(&file).map_err(|_| format!("{} is not there", file.display()))?;
    let hash = Sha256::digest(&bytes)
        .iter()
        .fold(String::with_capacity(64), |mut text, byte| {
            let _ = write!(text, "{byte:02X}");
            text
        });
    if bytes.len() == TABLES_BYTES && hash.eq_ignore_ascii_case(TABLES_SHA256) {
        Ok(file)
    } else {
        Err(format!(
            "{} is not the tables Ravana knows ({} bytes, SHA-256 {hash})",
            file.display(),
            bytes.len()
        ))
    }
}

/// The build's target folder: `CARGO_TARGET_DIR` when set, as cargo itself
/// reads it, else `target` under `root`.
fn target(root: &Path) -> PathBuf {
    std::env::var_os("CARGO_TARGET_DIR").map_or_else(|| root.join("target"), PathBuf::from)
}

/// Runs cargo with `args` in `root`, with the variables of `embedded` set
/// and any `RAVANA_EMBED_TABLES` of the caller's own left out, so only the
/// tables this task checked are built in.
///
/// # Errors
///
/// Returns a message when cargo cannot start or fails.
fn cargo(root: &Path, args: &[&str], embedded: &[(&str, String)]) -> TaskResult {
    let mut command = Command::new("cargo");
    command
        .args(args)
        .current_dir(root)
        .env_remove(TABLES_VARIABLE);
    for (variable, value) in embedded {
        command.env(variable, value);
    }
    let status = command
        .status()
        .map_err(|error| format!("cargo could not start: {error}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("cargo {} failed", args.join(" ")))
    }
}
