//! Measurements on the local machine: `ravana-bench memory`.

#![allow(
    clippy::print_stdout,
    clippy::print_stderr,
    reason = "command line tool"
)]

mod memory;
mod rate;

use std::process::ExitCode;

/// Runs the benchmark named on the command line.
fn main() -> ExitCode {
    if std::env::args().nth(1).as_deref() != Some("memory") {
        eprintln!("usage: ravana-bench memory");
        return ExitCode::FAILURE;
    }
    match memory::run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("ravana-bench: {error:#}");
            ExitCode::FAILURE
        }
    }
}
