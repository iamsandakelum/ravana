//! Command line definition.

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand, ValueEnum};
use ravana_core::{ConfigOverrides, Console};

/// Runs your own Xbox Series dump of the title natively on Windows.
#[derive(Debug, Parser)]
#[command(name = "ravana", version)]
pub(crate) struct Cli {
    /// Where the game and Ravana's own data are.
    #[command(flatten)]
    pub(crate) paths: PathArgs,
    /// What to do.
    #[command(subcommand)]
    pub(crate) command: Command,
}

/// Locations that override the environment and the configuration file.
#[derive(Debug, Args)]
pub(crate) struct PathArgs {
    /// The folder of your game dump, holding `game_scarlett_master.exe`. Never written to.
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
        /// Prints the game's log lines above the live panel.
        #[arg(long)]
        verbose: bool,
        /// Prints the game's log lines instead of the live panel, as when run from a script.
        #[arg(long)]
        plain: bool,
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
    },
    /// Checks this PC and the game dump against what Ravana needs. Read-only.
    Doctor,
    /// Shows where Ravana reads the game and where it writes its own data.
    Paths,
    /// Lists what the game executable and the DLLs beside it import.
    Census {
        /// Also list every imported function.
        #[arg(long)]
        list: bool,
    },
    /// Reads every shader program the game ships and decodes its machine code. Read-only.
    Shaders {
        /// Prints the machine code of the shaders whose name contains this text, or
        /// whose digest, as logs name programs, starts with it; programs kept by a run
        /// with `RAVANA_KEEP_PROGRAMS=1` are found by digest too.
        #[arg(long, value_name = "NAME")]
        show: Option<String>,
        /// Also builds a pipeline of every translated program on this PC's graphics card.
        #[arg(long)]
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
