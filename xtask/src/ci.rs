//! Runs every check in order and stops at the first failure.

use std::path::Path;
use std::process::Command;

use crate::{TaskResult, comments, linux, policy, stale, switches};

/// One external step of the gate.
struct Step {
    /// What the step checks, as printed.
    title: &'static str,
    /// The program to run.
    program: &'static str,
    /// Its arguments.
    args: &'static [&'static str],
    /// Extra environment variables for the step.
    env: &'static [(&'static str, &'static str)],
}

/// The external steps, in the order they run.
const STEPS: &[Step] = &[
    Step {
        title: "formatting",
        program: "cargo",
        args: &["fmt", "--all", "--", "--check"],
        env: &[],
    },
    Step {
        title: "lints",
        program: "cargo",
        args: &[
            "clippy",
            "--workspace",
            "--all-targets",
            "--locked",
            "--",
            "-D",
            "warnings",
        ],
        env: &[],
    },
    Step {
        title: "tests",
        program: "cargo",
        args: &["test", "--workspace", "--locked"],
        env: &[],
    },
    Step {
        title: "documentation",
        program: "cargo",
        args: &[
            "doc",
            "--workspace",
            "--no-deps",
            "--locked",
            "--document-private-items",
        ],
        env: &[("RUSTDOCFLAGS", "-D warnings")],
    },
];

/// Runs the policies and every external step; `cargo deny` runs when it is
/// installed and is reported as skipped otherwise.
///
/// # Errors
///
/// Returns the message of the first check that fails.
pub(crate) fn run(root: &Path) -> TaskResult {
    policy::run(root, false)?;
    comments::run(root)?;
    stale::run(root)?;
    switches::run(root)?;
    linux::run(root)?;
    for step in STEPS {
        run_step(root, step)?;
    }
    if cargo_subcommand_exists(root, "deny") {
        run_step(
            root,
            &Step {
                title: "licences and advisories",
                program: "cargo",
                args: &["deny", "check"],
                env: &[],
            },
        )?;
    } else {
        println!("ci: cargo-deny is not installed; licence and advisory checks skipped");
    }
    println!("ci: all checks passed");
    Ok(())
}

/// Runs one step and turns a failure into a message.
///
/// # Errors
///
/// Returns a message when the program cannot start or exits unsuccessfully.
fn run_step(root: &Path, step: &Step) -> TaskResult {
    println!("ci: {}", step.title);
    let status = Command::new(step.program)
        .args(step.args)
        .envs(step.env.iter().copied())
        .current_dir(root)
        .status()
        .map_err(|error| format!("{}: cannot run {}: {error}", step.title, step.program))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{} failed ({status})", step.title))
    }
}

/// Whether `cargo <name>` is available on this machine.
fn cargo_subcommand_exists(root: &Path, name: &str) -> bool {
    Command::new("cargo")
        .args([name, "--version"])
        .current_dir(root)
        .output()
        .is_ok_and(|output| output.status.success())
}
