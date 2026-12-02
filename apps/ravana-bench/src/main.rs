//! Measurements on the local machine: `ravana-bench memory`;
//! `ravana-bench guards`, the lane form's guard runs; `ravana-bench corpus
//! <game folder>`, every shader the game ships read through the fresh
//! translator's crate; and `ravana-bench fuzz <game folder>`, damaged
//! copies of them.

#![allow(
    clippy::print_stdout,
    clippy::print_stderr,
    reason = "command line tool"
)]

mod corpus;
mod fuzz;
mod guards;
mod memory;
mod rate;

use std::process::ExitCode;

/// Runs the benchmark named on the command line.
fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let outcome = match args.first().map(String::as_str) {
        Some("memory") => memory::run(),
        Some("guards") => guards::run(),
        Some("corpus") if args.len() == 2 => corpus::run(std::path::Path::new(&args[1])),
        Some("fuzz") if args.len() == 2 => fuzz::run(std::path::Path::new(&args[1])),
        _ => {
            eprintln!(
                "usage: ravana-bench memory | ravana-bench guards | ravana-bench corpus <game folder> | ravana-bench fuzz <game folder>"
            );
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
