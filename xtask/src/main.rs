//! Repository tasks: `policy`, `comments`, `stale`, `switches`, `ci`, `dist`
//! and `install-hooks`.

#![allow(
    clippy::print_stdout,
    clippy::print_stderr,
    reason = "command line tool"
)]

mod ci;
mod comments;
mod dist;
mod lexer;
mod policy;
mod stale;
mod switches;
mod workspace;

use std::process::ExitCode;

/// The outcome of a command: `Err` carries the message shown to the user.
type TaskResult = Result<(), String>;

/// Parses the command line, runs the chosen command and maps its outcome to
/// the process exit code.
fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let command = args.next();
    let flags: Vec<String> = args.collect();
    let root = workspace::root();
    let outcome = match command.as_deref() {
        Some("policy") => policy::run(&root, flags.iter().any(|flag| flag == "--staged")),
        Some("comments") => comments::run(&root),
        Some("stale") if flags.iter().any(|flag| flag == "--list") => {
            stale::list(&root);
            Ok(())
        }
        Some("stale") => stale::run(&root),
        Some("switches") => switches::run(&root),
        Some("ci") => ci::run(&root),
        Some("dist") => dist::run(&root),
        Some("install-hooks") => workspace::install_hooks(&root),
        _ => Err(usage()),
    };
    match outcome {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("xtask: {message}");
            ExitCode::FAILURE
        }
    }
}

/// The usage text shown for an unknown or missing command.
fn usage() -> String {
    String::from(
        "usage: cargo xtask <policy [--staged] | comments | stale [--list] | switches | ci | dist | install-hooks>",
    )
}
