//! Builds the release as one file: the runtime library first, then
//! `ravana.exe` with that library built in, so a player gets a single
//! program and nothing beside it.

use std::path::Path;
use std::process::Command;

use crate::TaskResult;

/// Builds `target/dist/ravana.exe` with the runtime library inside it.
///
/// # Errors
///
/// Returns a message when a build step fails.
pub(crate) fn run(root: &Path) -> TaskResult {
    cargo(
        root,
        &["build", "--profile", "dist", "-p", "ravana-rt"],
        None,
    )?;
    let runtime = root.join("target").join("dist").join("ravana_rt.dll");
    if !runtime.is_file() {
        return Err(format!("{} was not built", runtime.display()));
    }
    let embedded = runtime.to_string_lossy().into_owned();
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
        Some(&embedded),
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

/// Runs cargo with `args` in `root`, embedding the runtime at `runtime` when
/// given.
///
/// # Errors
///
/// Returns a message when cargo cannot start or fails.
fn cargo(root: &Path, args: &[&str], runtime: Option<&str>) -> TaskResult {
    let mut command = Command::new("cargo");
    command.args(args).current_dir(root);
    if let Some(runtime) = runtime {
        command.env("RAVANA_EMBED_RUNTIME", runtime);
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
