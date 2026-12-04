//! Builds the release as one file: the runtime library first, then
//! `ravana.exe` with it built in, so a player gets a single program and
//! nothing beside it.

use std::path::Path;
use std::process::Command;

use crate::TaskResult;

/// The runtime library's package.
const RUNTIME_PACKAGE: &str = "ravana-runtime";

/// The runtime library's file.
const RUNTIME_FILE: &str = "ravana_runtime.dll";

/// The variable that hands the runtime library to `ravana.exe`'s build.
const RUNTIME_VARIABLE: &str = "RAVANA_EMBED_RUNTIME";

/// Builds `target/dist/ravana.exe` with the runtime library inside it.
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
    let library = root.join("target").join("dist").join(RUNTIME_FILE);
    if !library.is_file() {
        return Err(format!("{} was not built", library.display()));
    }
    let embedded = [(RUNTIME_VARIABLE, library.to_string_lossy().into_owned())];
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
    let program = root.join("target").join("dist").join("ravana.exe");
    let size = std::fs::metadata(&program)
        .map_err(|error| format!("{}: {error}", program.display()))?
        .len();
    println!(
        "single-file build: {} ({:.1} MB, runtime built in)",
        program.display(),
        f64::from(u32::try_from(size).unwrap_or(u32::MAX)) / 1_048_576.0
    );
    Ok(())
}

/// Runs cargo with `args` in `root`, with the variables of `embedded` set.
///
/// # Errors
///
/// Returns a message when cargo cannot start or fails.
fn cargo(root: &Path, args: &[&str], embedded: &[(&str, String)]) -> TaskResult {
    let mut command = Command::new("cargo");
    command.args(args).current_dir(root);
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
