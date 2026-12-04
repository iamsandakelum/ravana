//! Workspace root and git helpers.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::TaskResult;

/// The workspace root: the nearest folder holding `.ravana-root` from the
/// one xtask runs in, so a build shared between worktrees checks the tree
/// it was started in rather than the one it was built from; the parent of
/// this crate's manifest directory when none is found.
pub(crate) fn root() -> PathBuf {
    std::env::current_dir()
        .ok()
        .and_then(|here| {
            here.ancestors()
                .find(|folder| folder.join(".ravana-root").exists())
                .map(Path::to_path_buf)
        })
        .unwrap_or_else(|| {
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .map_or_else(|| PathBuf::from("."), Path::to_path_buf)
        })
}

/// Runs `git` with `args` in `root` and returns its standard output as text.
///
/// # Errors
///
/// Returns a message when git cannot be started or exits unsuccessfully.
pub(crate) fn git(root: &Path, args: &[&str]) -> Result<String, String> {
    let output = Command::new("git")
        .args(args)
        .current_dir(root)
        .output()
        .map_err(|error| format!("cannot run git: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// The files git tracks or would track (tracked plus untracked, minus
/// ignored), as forward-slash paths relative to `root`.
///
/// # Errors
///
/// Returns a message when git cannot list the files.
pub(crate) fn candidate_files(root: &Path) -> Result<Vec<String>, String> {
    let listing = git(
        root,
        &["ls-files", "--cached", "--others", "--exclude-standard"],
    )?;
    Ok(listing
        .lines()
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect())
}

/// The files staged for the next commit (added, copied, modified, renamed).
///
/// # Errors
///
/// Returns a message when git cannot list the index.
pub(crate) fn staged_files(root: &Path) -> Result<Vec<String>, String> {
    let listing = git(
        root,
        &["diff", "--cached", "--name-only", "--diff-filter=ACMR"],
    )?;
    Ok(listing
        .lines()
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect())
}

/// Points git's hook path at `.githooks/` so the policies run before commits.
///
/// # Errors
///
/// Returns a message when git refuses the configuration change.
pub(crate) fn install_hooks(root: &Path) -> TaskResult {
    git(root, &["config", "core.hooksPath", ".githooks"])?;
    println!("git hooks installed: core.hooksPath = .githooks");
    Ok(())
}
