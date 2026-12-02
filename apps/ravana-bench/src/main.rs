//! Measurements on the local machine: `ravana-bench memory`, and
//! `ravana-bench corpus <game folder>`, every shader the game ships read
//! through the fresh translator's crate.

#![allow(
    clippy::print_stdout,
    clippy::print_stderr,
    reason = "command line tool"
)]

mod corpus;
mod memory;
mod rate;

use std::process::ExitCode;

/// Runs the benchmark named on the command line.
fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let outcome = match args.first().map(String::as_str) {
        Some("memory") => memory::run(),
        Some("corpus") if args.len() == 2 => corpus::run(std::path::Path::new(&args[1])),
        _ => {
            eprintln!("usage: ravana-bench memory | ravana-bench corpus <game folder>");
            return ExitCode::FAILURE;
        }
    };
    match outcome {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("ravana-bench: {error:#}");
            ExitCode::FAILURE
        }
    }
}
