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
#[cfg(test)]
mod guard;
mod help;
mod launch;
mod layer_settings;
mod locate;
mod paths;
mod pc;
mod radeon;
mod report;
mod run;
mod session;
mod shaders;
mod shell;
mod stopped;
mod tables;
mod terminal;
mod translation;
mod warm;
mod words;
mod zip;

use std::ffi::OsString;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use clap::CommandFactory as _;
use clap::error::ErrorKind;
use ravana_core::panel::{Mark, Surface};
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

/// Whether a person types at this console: standard input and output are
/// both the console, as in a shell's window, where a bare `ravana` shows
/// the launch screen as a double click does, or the shell's terminal
/// reached through pipes under the compatibility layer.
fn typed_at() -> bool {
    use std::io::IsTerminal as _;
    (std::io::stdin().is_terminal() && std::io::stdout().is_terminal())
        || ravana_sys::terminal::passed_through()
}

/// Parses the command line, runs the chosen command, `run` when none is
/// given, and tells of a failure: as a sheet on a console that takes one,
/// as a line otherwise. Given no command on a console a person is at, its
/// own as a double click starts it or a shell's window, the launch screen
/// shows first; started on a console of its own, a failure keeps the
/// window open until a key is pressed, so what went wrong can be read; the
/// sheet's hint says so. Under the compatibility layer the shell's folder
/// and Linux paths are taken first ([`shell::follow`]), and its console,
/// a shell's, is never Ravana's own. A build instrumented for
/// profile-guided optimisation writes its path counts all along and at
/// the end.
fn main() -> ExitCode {
    shell::follow();
    ravana_core::pgo::start("ravana");
    let began = Instant::now();
    let alone = ravana_sys::launch::own_console() && !terminal::layer_lines();
    let args: Vec<OsString> = std::env::args_os().collect();
    let (code, hinted) = match cli::parse_from(args.clone()) {
        Ok(cli) => match run(&cli, alone) {
            Ok(code) => (code, false),
            Err(error) => (
                ExitCode::FAILURE,
                tell(&cli, &error, began.elapsed(), alone),
            ),
        },
        Err(error) => refused(&error, &args, began.elapsed(), alone),
    };
    if alone && code != ExitCode::SUCCESS {
        if !hinted {
            eprint!("\nPress any key to close.");
        }
        ravana_sys::launch::wait_for_key();
        if !hinted {
            eprintln!();
        }
    }
    ravana_core::pgo::finish();
    code
}

/// Tells of `error`, which stopped the command `cli` names `elapsed` in:
/// nothing more when a kept panel showed it; a sheet on a console that
/// takes one, its hint saying a key closes the window when `alone`; else
/// the line scripts read. Whether a sheet told of it.
fn tell(cli: &Cli, error: &anyhow::Error, elapsed: Duration, alone: bool) -> bool {
    if error.downcast_ref::<stopped::Shown>().is_some() {
        return true;
    }
    if matches!(
        terminal::surface(Stream::Error, cli.plain),
        Surface::Console { .. }
    ) {
        let sheet = stopped::sheet(&cli.command.words(), error, elapsed, alone);
        if terminal::print(&sheet, Stream::Error, cli.plain).is_ok() {
            return true;
        }
    }
    eprintln!("ravana: {error:#}");
    false
}

/// Tells of `args`, a command line clap refused with `error`, `elapsed` in:
/// the help asked for as a sheet on standard output, of the command the
/// line names or of the whole line; the version as clap prints it; on a
/// console that takes a sheet, one saying what is wrong and whose help
/// lists what the line may say, or that a key closes the window when
/// `alone`; else clap's own words, without colour when `--plain` asks for
/// lines. The exit code clap gives, and whether a sheet told of it.
fn refused(
    error: &clap::Error,
    args: &[OsString],
    elapsed: Duration,
    alone: bool,
) -> (ExitCode, bool) {
    let code = ExitCode::from(u8::try_from(error.exit_code()).unwrap_or(2));
    let plain = args.iter().any(|arg| arg == "--plain");
    match error.kind() {
        ErrorKind::DisplayHelp | ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand => {
            let sheet = help::sheet(&Cli::command(), cli::named(args).as_deref());
            let _ = terminal::print(&sheet, Stream::Output, plain);
            return (code, false);
        }
        ErrorKind::DisplayVersion => {
            let _ = error.print();
            return (code, false);
        }
        _ => {}
    }
    if matches!(
        terminal::surface(Stream::Error, plain),
        Surface::Console { .. }
    ) {
        let sheet = stopped::argument(&cli::mistake(error, args), elapsed, alone);
        if terminal::print(&sheet, Stream::Error, plain).is_ok() {
            return (code, true);
        }
    }
    if plain {
        eprint!("{}", error.render());
    } else {
        let _ = error.print();
    }
    (code, false)
}

/// Runs the command `cli` names and returns the process exit code: with no
/// command on a console of Ravana's own, `alone`, the launch screen, which
/// starts the game when asked; a run stopped by an error is left on screen
/// until a key is pressed when Ravana has its console to itself. The
/// cache's folders take their names first, as [`paths::settle`] gives them.
///
/// # Errors
///
/// Returns an error when the configuration cannot be resolved or the
/// command fails.
fn run(cli: &Cli, alone: bool) -> anyhow::Result<ExitCode> {
    let config = locate::load(&shell::overrides(cli.paths.overrides()))?;
    paths::settle(&config.cache_dir());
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
        Command::Run { .. } if launch::wanted(cli.bare, cli.plain, alone || typed_at()) => {
            launch::run(&config)
        }
        Command::Run { no_warm, verbose } => run::run(
            &config,
            run::Options {
                warm: !no_warm && config.warm,
                verbose: *verbose,
                plain: cli.plain,
            },
            alone,
        ),
        Command::Controls { defaults } => {
            let table = controls::table(&config, *defaults)?;
            let sheet = controls::sheet(&table, config.source.as_deref(), *defaults);
            terminal::print(&sheet, Stream::Output, cli.plain)?;
            Ok(ExitCode::SUCCESS)
        }
        Command::Warm {
            jobs,
            again,
            most,
            seconds,
            all: _,
        } => warm::command(
            &config,
            warm::Options {
                jobs: *jobs,
                again: *again,
                most: *most,
                limit: seconds.map(Duration::from_secs),
                all: true,
                mode: warm::Mode::Alone,
            },
            cli.plain,
            alone,
        ),
        Command::Census { list } => {
            terminal::print(&census::sheet(&config, *list)?, Stream::Output, cli.plain)?;
            Ok(ExitCode::SUCCESS)
        }
        Command::Shaders { show: None, check } => {
            shaders::census(&config, *check, cli.plain)?;
            Ok(ExitCode::SUCCESS)
        }
        Command::Shaders {
            show: Some(name),
            check,
        } => {
            shaders::show(&config, name, *check, cli.plain)?;
            Ok(ExitCode::SUCCESS)
        }
        Command::Get { what, file } => {
            let file = file.as_deref().map(shell::path);
            get::run(&config, *what, file.as_deref(), cli.plain, alone)?;
            Ok(ExitCode::SUCCESS)
        }
    }
}
