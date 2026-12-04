//! Command line definition.

use std::ffi::OsString;
use std::path::PathBuf;

use clap::error::{ContextKind, ContextValue, ErrorKind};
use clap::{Args, CommandFactory as _, Parser, Subcommand, ValueEnum};
use ravana_core::{ConfigOverrides, Console};

/// Runs your own Xbox Series dump of the title natively on Windows.
#[derive(Debug, Parser)]
#[command(
    name = "ravana",
    version,
    override_usage = "ravana [OPTIONS] [COMMAND]",
    after_help = "With no command, ravana runs the game, as `ravana run` does; started on a \
                  console of its own, as a double click starts it, it first shows its settings, \
                  saves and logs, and Enter starts the game."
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
    /// Whether the line named no command, so that `run` stands for it.
    #[arg(skip)]
    pub(crate) bare: bool,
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

/// Parses `args`, the program's name first; when they give no command, they
/// are read again with `run` after the program's name, and the line is
/// marked bare.
///
/// # Errors
///
/// Returns clap's error, or the help or version text it shows instead.
pub(crate) fn parse_from(args: impl IntoIterator<Item = OsString>) -> Result<Cli, clap::Error> {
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
                .map(|cli| Cli { bare: true, ..cli })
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

/// A command line clap refused, in words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Mistyped {
    /// The command the line names, or `run` when it names none, as Ravana
    /// alone runs the game.
    pub(crate) command: String,
    /// What is wrong, in a phrase.
    pub(crate) text: String,
    /// The command line whose help lists what the line may say.
    pub(crate) help: String,
}

/// What `error` says is wrong with `args`, a command line with the
/// program's name first, in words: an option or a command that is not one,
/// a value an option does not take or a value missing, with what it may be
/// instead when clap knows: the values it takes, or clap's likeliest guess,
/// which clap lists last.
pub(crate) fn mistake(error: &clap::Error, args: &[OsString]) -> Mistyped {
    let named = named(args);
    let of = named.as_deref().unwrap_or("ravana");
    let one = |kind: ContextKind| match error.get(kind) {
        Some(ContextValue::String(text)) => Some(text.as_str()),
        _ => None,
    };
    let arg = one(ContextKind::InvalidArg).map(arg_name);
    let value = one(ContextKind::InvalidValue).filter(|value| !value.is_empty());
    let mut text = match (error.kind(), arg, value) {
        (ErrorKind::UnknownArgument, Some(arg), _) if arg.starts_with('-') => {
            format!("{arg} is not an option of {of}")
        }
        (ErrorKind::UnknownArgument, Some(arg), _) => format!("{arg} is more than {of} takes"),
        (ErrorKind::InvalidSubcommand, ..) => format!(
            "{} is not a command of ravana",
            one(ContextKind::InvalidSubcommand).unwrap_or_default()
        ),
        (ErrorKind::InvalidValue | ErrorKind::ValueValidation, Some(arg), Some(value)) => {
            format!("{value} is not a value of {arg}")
        }
        (ErrorKind::InvalidValue | ErrorKind::ValueValidation, Some(arg), None) => {
            format!("{arg} needs a value")
        }
        (ErrorKind::MissingRequiredArgument, ..) => {
            let missing: Vec<String> = strings(error, ContextKind::InvalidArg)
                .iter()
                .map(|arg| arg_name(arg).to_owned())
                .collect();
            format!("{of} needs {}", listed(&missing, "and"))
        }
        _ => clap_words(error),
    };
    let valid = strings(error, ContextKind::ValidValue);
    let nearest = one(ContextKind::SuggestedArg)
        .or_else(|| one(ContextKind::SuggestedValue))
        .map(str::to_owned)
        .or_else(|| strings(error, ContextKind::SuggestedSubcommand).pop());
    let remedy = if valid.is_empty() {
        nearest
            .map(|nearest| format!("the nearest is {nearest}"))
            .or_else(|| std::error::Error::source(error).map(ToString::to_string))
    } else {
        Some(listed(&valid, "or"))
    };
    if let Some(remedy) = remedy {
        text.push_str(": ");
        text.push_str(&remedy);
    }
    Mistyped {
        command: named.clone().unwrap_or_else(|| String::from("run")),
        text,
        help: named.map_or_else(
            || String::from("ravana --help"),
            |name| format!("ravana {name} --help"),
        ),
    }
}

/// The command `args`, a command line with the program's name first,
/// names, by its own name: the first word that is neither an option nor an
/// option's value, when it is a command's.
fn named(args: &[OsString]) -> Option<String> {
    let line = Cli::command();
    let mut words = args.iter().skip(1).map(|arg| arg.to_string_lossy());
    while let Some(word) = words.next() {
        if word == "--" {
            return None;
        }
        if let Some(long) = word.strip_prefix("--") {
            let valued = !long.contains('=')
                && line
                    .get_arguments()
                    .any(|arg| arg.get_long() == Some(long) && arg.get_action().takes_values());
            if valued {
                words.next();
            }
        } else if !word.starts_with('-') {
            return line
                .find_subcommand(&*word)
                .map(|command| command.get_name().to_owned());
        }
    }
    None
}

/// An argument as clap's errors name it, `--console <CONSOLE>` or
/// `<WHAT>`, as the console shows it: `--console`, `WHAT`.
fn arg_name(text: &str) -> &str {
    text.split([' ', '='])
        .next()
        .unwrap_or(text)
        .trim_start_matches('<')
        .trim_end_matches('>')
}

/// The texts `error` holds of `kind`.
fn strings(error: &clap::Error, kind: ContextKind) -> Vec<String> {
    match error.get(kind) {
        Some(ContextValue::Strings(texts)) => texts.clone(),
        Some(ContextValue::String(text)) => vec![text.clone()],
        _ => Vec::new(),
    }
}

/// `items` in a phrase, `last` before the last of them: `a`, `a or b`,
/// `a, b or c`.
fn listed(items: &[String], last: &str) -> String {
    match items {
        [] => String::new(),
        [only] => only.clone(),
        [rest @ .., final_item] => format!("{} {last} {final_item}", rest.join(", ")),
    }
}

/// What clap says is wrong, in its own words: the first line of its
/// message, without its `error:`.
fn clap_words(error: &clap::Error) -> String {
    let rendered = error.render().to_string();
    let first = rendered.lines().next().unwrap_or_default();
    first
        .strip_prefix("error: ")
        .unwrap_or(first)
        .trim()
        .to_owned()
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
        /// Starts in the log view, every one of the game's log lines over the panel's title,
        /// frames and footer; L in the console window switches to the whole panel.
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

impl Command {
    /// What the command's view is or does, in lower-case words, as its
    /// title shows them.
    pub(crate) fn words(&self) -> String {
        match self {
            Self::Run { .. } => String::from("run"),
            Self::Warm { .. } => String::from("warming pipelines"),
            Self::Doctor => String::from("doctor"),
            Self::Paths => String::from("paths"),
            Self::Controls { .. } => String::from("controls"),
            Self::Census { .. } => String::from("census"),
            Self::Shaders { show: Some(_), .. } => String::from("shader code"),
            Self::Shaders { check: true, .. } => String::from("pipeline check"),
            Self::Shaders { .. } => String::from("shader census"),
            Self::Get { what, .. } => format!("get {}", what.name()),
        }
    }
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

impl Download {
    /// Its name on the command line.
    const fn name(self) -> &'static str {
        match self {
            Self::Dlss => "dlss",
            Self::Fsr => "fsr",
            Self::D3d12 => "d3d12",
            Self::Bcpack => "bcpack",
        }
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::path::PathBuf;

    use super::{Command, Mistyped, mistake, parse_from};

    /// `args` as a command line.
    fn line(args: &[&str]) -> Vec<OsString> {
        args.iter().map(OsString::from).collect()
    }

    /// The mistake clap finds in `args`, in words, as `(command, text,
    /// help)`.
    fn said(args: &[&str]) -> (String, String, String) {
        let args = line(args);
        let error = parse_from(args.clone()).err().unwrap();
        let Mistyped {
            command,
            text,
            help,
        } = mistake(&error, &args);
        (command, text, help)
    }

    /// A refused command line is told in words: the command it names, or
    /// run when it names none, what is wrong, with what it may be instead
    /// when clap knows, and whose help lists the rest; an option's value is
    /// not taken for the command.
    #[test]
    fn mistakes_in_words() {
        let owned = |command: &str, text: &str, help: &str| {
            (command.to_owned(), text.to_owned(), help.to_owned())
        };
        assert_eq!(
            said(&["ravana", "doctor", "--bogus"]),
            owned(
                "doctor",
                "--bogus is not an option of doctor",
                "ravana doctor --help"
            )
        );
        assert_eq!(
            said(&["ravana", "--no-warm"]),
            owned(
                "run",
                "--no-warm is not an option of ravana",
                "ravana --help"
            )
        );
        assert_eq!(
            said(&["ravana", "docter"]),
            owned(
                "run",
                "docter is not a command of ravana: the nearest is doctor",
                "ravana --help"
            )
        );
        assert_eq!(
            said(&["ravana", "get"]),
            owned("get", "get needs WHAT", "ravana get --help")
        );
        assert_eq!(
            said(&["ravana", "get", "dlsss"]),
            owned(
                "get",
                "dlsss is not a value of WHAT: dlss, fsr, d3d12 or bcpack",
                "ravana get --help"
            )
        );
        assert_eq!(
            said(&["ravana", "--game-dir", "doctor", "warm", "--jobs", "abc"]),
            owned(
                "warm",
                "abc is not a value of --jobs: invalid digit found in string",
                "ravana warm --help"
            )
        );
        assert_eq!(
            said(&["ravana", "census", "--lsit"]).1,
            "--lsit is not an option of census: the nearest is --list"
        );
    }

    /// Each command's title words: its view's name, the shaders' by what
    /// they are asked to do, and get's with what it gets.
    #[test]
    fn titles_in_words() {
        let words = |args: &[&str]| parse_from(line(args)).unwrap().command.words();
        assert_eq!(words(&["ravana"]), "run");
        assert_eq!(words(&["ravana", "warm"]), "warming pipelines");
        assert_eq!(words(&["ravana", "shaders"]), "shader census");
        assert_eq!(words(&["ravana", "shaders", "--check"]), "pipeline check");
        assert_eq!(
            words(&["ravana", "shaders", "--show", "PS_"]),
            "shader code"
        );
        assert_eq!(words(&["ravana", "get", "d3d12"]), "get d3d12");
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
