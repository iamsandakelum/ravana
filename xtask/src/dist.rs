//! Builds the release as one file: the runtime libraries first, then
//! `ravana.exe` with both built in, so a player gets a single program and
//! nothing beside it. Until the fresh runtime takes over, the program
//! carries the runtime the game has run on so far and the fresh one.

use std::path::Path;
use std::process::Command;

use crate::TaskResult;

/// The runtime libraries: their package, their file, and the variable that
/// hands each to `ravana.exe`'s build.
const RUNTIMES: [(&str, &str, &str); 2] = [
    ("ravana-rt", "ravana_rt.dll", "RAVANA_EMBED_RUNTIME"),
    (
        "ravana-runtime",
        "ravana_runtime.dll",
        "RAVANA_EMBED_FRESH_RUNTIME",
    ),
];

/// Builds `target/dist/ravana.exe` with the runtime libraries inside it.
///
/// # Errors
///
/// Returns a message when a build step fails.
pub(crate) fn run(root: &Path) -> TaskResult {
    let mut embedded = Vec::new();
    for (package, file, variable) in RUNTIMES {
        cargo(root, &["build", "--profile", "dist", "-p", package], &[])?;
        let library = root.join("target").join("dist").join(file);
        if !library.is_file() {
            return Err(format!("{} was not built", library.display()));
        }
        embedded.push((variable, library.to_string_lossy().into_owned()));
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
    let program = root.join("target").join("dist").join("ravana.exe");
    let size = std::fs::metadata(&program)
        .map_err(|error| format!("{}: {error}", program.display()))?
        .len();
    println!(
        "single-file build: {} ({:.1} MB, runtimes built in)",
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
