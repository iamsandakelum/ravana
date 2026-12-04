//! Command line definition.

use std::ffi::OsString;
use std::path::PathBuf;

use clap::error::ErrorKind;
use clap::{Args, Parser, Subcommand, ValueEnum};
use ravana_core::{ConfigOverrides, Console};

/// Runs your own Xbox Series dump of the title natively on Windows.
#[derive(Debug, Parser)]
#[command(
    name = "ravana",
    version,
    override_usage = "ravana [OPTIONS] [COMMAND]",
    after_help = "With no command, ravana runs the game, as `ravana run` does."
)]
pub(crate) struct Cli {
    /// Where the game and Ravana's own data are.
    #[command(flatten)]
    pub(crate) paths: PathArgs,
    /// Prints lines instead of panels, as when run from a script.
    #[arg(long, global = true)]
    pub(crate) plain: bool,
    /// What to do.
    #[command(subcommand)]
    pub(crate) command: Command,
}

/// Locations that override the environment and the configuration file.
#[derive(Debug, Args)]
pub(crate) struct PathArgs {
    /// The folder of your game dump, holding `game_scarlett_master.exe` (default: the folder
    /// ravana.exe is in, else the current one, when it holds the game). Never written to.
    #[arg(long, global = true, value_name = "DIR")]
    pub(crate) game_dir: Option<PathBuf>,
    /// Ravana's home for caches, saves and logs (default: %LOCALAPPDATA%\Ravana).
    #[arg(long, global = true, value_name = "DIR")]
    pub(crate) home: Option<PathBuf>,
    /// A configuration file to read instead of `ravana.toml`.
    #[arg(long, global = true, value_name = "FILE")]
    pub(crate) config: Option<PathBuf>,
    /// The console to imitate: series-x (default) or series-s.
    #[arg(long, global = true, value_name = "CONSOLE")]
    pub(crate) console: Option<Console>,
}

/// Parses this process's command line; with no command, as `run`.
///
/// # Errors
///
/// Returns clap's error, or the help or version text it shows instead.
pub(crate) fn parse() -> Result<Cli, clap::Error> {
    parse_from(std::env::args_os())
}

/// Parses `args`, the program's name first; when they give no command, they
/// are read again with `run` after the program's name.
///
/// # Errors
///
/// Returns clap's error, or the help or version text it shows instead.
fn parse_from(args: impl IntoIterator<Item = OsString>) -> Result<Cli, clap::Error> {
    let args: Vec<OsString> = args.into_iter().collect();
    match Cli::try_parse_from(&args) {
        Err(error)
            if matches!(
                error.kind(),
                ErrorKind::MissingSubcommand | ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand
            ) =>
        {
            let mut rest = args.into_iter();
            let program = rest.next().unwrap_or_else(|| OsString::from("ravana"));
            Cli::try_parse_from([program, OsString::from("run")].into_iter().chain(rest))
        }
        parsed => parsed,
    }
}

impl PathArgs {
    /// The configuration overrides these arguments give.
    pub(crate) fn overrides(&self) -> ConfigOverrides {
        ConfigOverrides {
            game_dir: self.game_dir.clone(),
            home: self.home.clone(),
            config_file: self.config.clone(),
            console: self.console,
        }
    }
}

/// The commands.
#[derive(Debug, Clone, Subcommand)]
pub(crate) enum Command {
    /// Prepares the game and runs it with Ravana underneath, building first the pipelines
    /// not yet built for it on this PC.
    Run {
        /// Starts the game at once, leaving the pipelines not yet built to be built while it
        /// plays.
        #[arg(long)]
        no_warm: bool,
        /// Prints every one of the game's log lines above the live panel, not only its
        /// warnings and errors.
        #[arg(long)]
        verbose: bool,
    },
    /// Builds the game's pipelines on this PC ahead of play, so the driver has them when the
    /// game asks; a run built before is taken up where it stopped.
    Warm {
        /// Processes building at once (default: two thirds of the processor's threads).
        #[arg(long, value_name = "COUNT")]
        jobs: Option<usize>,
        /// Builds again every pipeline, those built before and those set aside too.
        #[arg(long)]
        again: bool,
        /// Stops after giving this many pipelines to build, and says how it went.
        #[arg(long, value_name = "COUNT")]
        most: Option<usize>,
        /// Stops giving out pipelines after this many seconds, and says how it went.
        #[arg(long = "for", value_name = "SECONDS")]
        seconds: Option<u64>,
        /// Builds every pipeline the game has, not only those earlier play drew with or waited for.
        #[arg(long)]
        all: bool,
    },
    /// Checks this PC and the game dump against what Ravana needs. Read-only.
    Doctor,
    /// Shows where Ravana reads the game and where it writes its own data.
    Paths,
    /// Prints every key of every situation and what it presses, with the changes in `[controls]`.
    Controls {
        /// Prints the default keys, ignoring `[controls]`.
        #[arg(long)]
        defaults: bool,
    },
    /// Lists what the game executable and the DLLs beside it import.
    Census {
        /// Also list every imported function.
        #[arg(long)]
        list: bool,
    },
    /// Reads every shader program the game ships, decodes its machine code and translates it. Read-only.
    Shaders {
        /// Prints the machine code of the shaders whose name contains this text, or
        /// whose digest, as logs name programs, starts with it; programs kept by a run
        /// with `RAVANA_KEEP_PROGRAMS=1` are found by digest too.
        #[arg(long, value_name = "NAME")]
        show: Option<String>,
        /// Also builds a pipeline of every translated program on this PC's graphics card;
        /// with `--show`, of each program shown, saying how long the driver took.
        #[arg(long, alias = "build")]
        check: bool,
    },
    /// Downloads optional files from their makers (dlss, fsr, d3d12), or imports one you have (bcpack FILE).
    Get {
        /// What to get.
        #[arg(value_enum)]
        what: Download,
        /// The file to import, for bcpack.
        #[arg(value_name = "FILE")]
        file: Option<PathBuf>,
    },
}

/// Optional third-party files `ravana get` fetches or imports.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum Download {
    /// NVIDIA DLSS Super Resolution and Frame Generation (through Streamline).
    Dlss,
    /// AMD FSR 3.1 upscaling and frame generation (FidelityFX SDK).
    Fsr,
    /// Microsoft's Direct3D 12 Agility runtime, for older Windows builds.
    D3d12,
    /// Microsoft's BCPack decoder tables (rANS models, rank tables, BC7 control words, per-format dictionaries), imported from FILE and checked by SHA-256.
    Bcpack,
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::path::PathBuf;

    use super::{Command, parse_from};

    /// `args` as a command line.
    fn line(args: &[&str]) -> Vec<OsString> {
        args.iter().map(OsString::from).collect()
    }

    /// No command means `run` with its defaults, with or without options;
    /// a command given is kept, and a bad option is still an error.
    #[test]
    fn no_command_means_run() {
        let bare = parse_from(line(&["ravana"])).unwrap();
        assert!(matches!(bare.command, Command::Run { no_warm: false, .. }));
        assert_eq!(bare.paths.game_dir, None);
        let named = parse_from(line(&["ravana", "--game-dir", r"D:\Games\MyDump"])).unwrap();
        assert!(matches!(named.command, Command::Run { no_warm: false, .. }));
        assert_eq!(
            named.paths.game_dir,
            Some(PathBuf::from(r"D:\Games\MyDump"))
        );
        let doctor = parse_from(line(&["ravana", "doctor"])).unwrap();
        assert!(matches!(doctor.command, Command::Doctor));
        let warm = parse_from(line(&["ravana", "run", "--no-warm"])).unwrap();
        assert!(matches!(warm.command, Command::Run { no_warm: true, .. }));
        assert!(parse_from(line(&["ravana", "--bogus"])).is_err());
        assert!(parse_from(line(&["ravana", "--no-warm"])).is_err());
    }

    /// `--plain` is for every command, before the command or after it.
    #[test]
    fn plain_is_global() {
        for args in [
            &["ravana", "doctor", "--plain"][..],
            &["ravana", "--plain", "run"],
            &["ravana", "run", "--plain"],
            &["ravana", "--plain"],
        ] {
            let parsed = parse_from(line(args)).unwrap();
            assert!(parsed.plain, "{args:?}");
        }
        assert!(matches!(
            parse_from(line(&["ravana", "doctor", "--plain"]))
                .unwrap()
                .command,
            Command::Doctor
        ));
        assert!(!parse_from(line(&["ravana", "doctor"])).unwrap().plain);
    }
}
