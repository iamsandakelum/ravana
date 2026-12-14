//! The checks of the Linux script, `linux/ravana.sh`: its tests, run with
//! bash, and shellcheck over the script and its tests. Each is skipped,
//! and said to be, where its program cannot run, as on a Windows PC
//! without bash or shellcheck.

use std::path::Path;
use std::process::Command;

use crate::TaskResult;

/// The script's tests, relative to the workspace root, with forward
/// slashes so a bash of any kind finds them from the root.
const TESTS: &str = "linux/tests/ravana_test.sh";

/// The script, relative to the workspace root.
const SCRIPT: &str = "linux/ravana.sh";

/// Runs `program` with `args` in `root`: whether it passed, or none when it
/// cannot run.
fn ran(root: &Path, program: &str, args: &[&str]) -> Option<bool> {
    Command::new(program)
        .args(args)
        .current_dir(root)
        .status()
        .ok()
        .map(|status| status.success())
}

/// Runs the script's tests and shellcheck.
///
/// # Errors
///
/// Returns a message when the tests fail or shellcheck finds something.
pub(crate) fn run(root: &Path) -> TaskResult {
    match ran(root, "bash", &[TESTS]) {
        Some(true) => {}
        Some(false) => return Err(String::from("linux: the script's tests failed")),
        None => println!("linux: bash cannot run; the script's tests skipped"),
    }
    match ran(root, "shellcheck", &[SCRIPT, TESTS]) {
        Some(true) => println!("linux: shellcheck finds nothing"),
        Some(false) => return Err(String::from("linux: shellcheck found problems")),
        None => println!("linux: shellcheck is not installed; skipped"),
    }
    Ok(())
}
