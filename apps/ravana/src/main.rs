//! Ravana command line.

#![allow(
    clippy::print_stdout,
    clippy::print_stderr,
    reason = "command line tool"
)]

mod census;
mod cli;
mod controls;
mod doctor;
mod get;
mod locate;
mod paths;
mod report;
mod run;
mod session;
mod shaders;
mod terminal;
mod translation;
mod warm;
mod words;
mod zip;

use std::process::ExitCode;

use ravana_core::panel::Mark;
use ravana_sys::console::Stream;

use crate::cli::{Cli, Command};

/// Asks NVIDIA's Optimus driver to run this process on the discrete GPU.
/// The driver looks the exported symbol up by this exact name.
#[unsafe(no_mangle)]
#[allow(non_upper_case_globals, reason = "name required by the driver")]
static NvOptimusEnablement: u32 = 1;

/// Asks AMD's PowerXpress driver to run this process on the discrete GPU.
/// The driver looks the exported symbol up by this exact name.
#[unsafe(no_mangle)]
#[allow(non_upper_case_globals, reason = "name required by the driver")]
static AmdPowerXpressRequestHighPerformance: u32 = 1;

/// Parses the command line, runs the chosen command, `run` when none is
/// given, and reports a failure. Started on a console of its own, as a
/// double click starts it, a failure keeps the window open until a key is
/// pressed, so what went wrong can be read.
fn main() -> ExitCode {
    let alone = ravana_sys::launch::own_console();
    let code = match cli::parse() {
        Ok(cli) => run(&cli).unwrap_or_else(|error| {
            eprintln!("ravana: {error:#}");
            ExitCode::FAILURE
        }),
        Err(error) => {
            let _ = error.print();
            ExitCode::from(u8::try_from(error.exit_code()).unwrap_or(2))
        }
    };
    if alone && code != ExitCode::SUCCESS {
        eprint!("\nPress any key to close.");
        ravana_sys::launch::wait_for_key();
        eprintln!();
    }
    code
}

/// Runs the command `cli` names and returns the process exit code.
///
/// # Errors
///
/// Returns an error when the configuration cannot be resolved.
fn run(cli: &Cli) -> anyhow::Result<ExitCode> {
    let config = locate::load(&cli.paths.overrides())?;
    match &cli.command {
        Command::Doctor => {
            let sheet = doctor::run(&config);
            terminal::print(&sheet, Stream::Output, cli.plain)?;
            Ok(if sheet.worst() == Mark::Failed {
                ExitCode::FAILURE
            } else {
                ExitCode::SUCCESS
            })
        }
        Command::Paths => {
            terminal::print(&paths::sheet(&config), Stream::Output, cli.plain)?;
            Ok(ExitCode::SUCCESS)
        }
        Command::Run { no_warm, verbose } => run::run(
            &config,
            run::Options {
                warm: !no_warm,
                verbose: *verbose,
                plain: cli.plain,
            },
        ),
        Command::Controls { defaults } => {
            print!(
                "{}",
                controls::render(&controls::table(&config, *defaults)?)
            );
            Ok(ExitCode::SUCCESS)
        }
        Command::Warm {
            jobs,
            again,
            most,
            seconds,
            all,
        } => warm::command(
            &config,
            warm::Options {
                jobs: *jobs,
                again: *again,
                most: *most,
                limit: seconds.map(std::time::Duration::from_secs),
                all: *all,
                early: false,
            },
            cli.plain,
        ),
        Command::Census { list } => {
            print!("{}", census::render(&config, *list)?);
            Ok(ExitCode::SUCCESS)
        }
        Command::Shaders { show: None, check } => {
            print!("{}", shaders::census(&config, *check, cli.plain)?);
            Ok(ExitCode::SUCCESS)
        }
        Command::Shaders {
            show: Some(name),
            check,
        } => {
            print!("{}", shaders::show(&config, name, *check)?);
            Ok(ExitCode::SUCCESS)
        }
        Command::Get { what, file } => {
            get::run(&config, *what, file.as_deref())?;
            Ok(ExitCode::SUCCESS)
        }
    }
}
