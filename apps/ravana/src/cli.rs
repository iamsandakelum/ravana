//! The command line of ravana.exe. Its doc comments are its help, which
//! help.rs draws as sheets: lower-case phrases in plain words, a command
//! summed up in its first paragraph and said in full in the next.

use std::ffi::OsString;
use std::path::PathBuf;

use clap::builder::styling::{AnsiColor, Color, Style, Styles};
use clap::builder::{PossibleValuesParser, TypedValueParser};
use clap::error::{ContextKind, ContextValue, ErrorKind};
use clap::{Args, CommandFactory as _, Parser, Subcommand, ValueEnum};
use ravana_core::{ConfigOverrides, Console};

/// What clap still prints itself, its errors as lines, in the panels'
/// colours: names and headings bold, what a value stands for quiet, the
/// error failed, what is valid done and what is not a warning.
const STYLES: Styles = Styles::styled()
    .header(Style::new().bold())
    .usage(Style::new().bold())
    .literal(Style::new().bold())
    .placeholder(Style::new().fg_color(Some(Color::Ansi(AnsiColor::BrightBlack))))
    .context(Style::new().fg_color(Some(Color::Ansi(AnsiColor::BrightBlack))))
    .error(Style::new().fg_color(Some(Color::Ansi(AnsiColor::Red))))
    .valid(Style::new().fg_color(Some(Color::Ansi(AnsiColor::Green))))
    .invalid(Style::new().fg_color(Some(Color::Ansi(AnsiColor::Yellow))));

/// runs your own Xbox Series dump of the game natively on Windows, with
/// Ravana underneath.
#[derive(Debug, Parser)]
#[command(
    name = "ravana",
    bin_name = "ravana",
    version,
    override_usage = "ravana [OPTIONS] [COMMAND]",
    after_help = "With no command, ravana opens the launch screen on a console a person is at, \
                  its own as a double click starts it or a shell's window, and Enter there \
                  starts the game; from a script, or with --plain, it runs the game at once, as \
                  ravana run does.",
    styles = STYLES
)]
pub(crate) struct Cli {
    /// Where the game and Ravana's own data are.
    #[command(flatten)]
    pub(crate) paths: PathArgs,
    /// lines instead of panels, as when run from a script.
    #[arg(long, global = true)]
    pub(crate) plain: bool,
    /// What to do.
    #[command(subcommand)]
    pub(crate) command: Command,
    /// Whether the line named no command, so that run stands for it.
    #[arg(skip)]
    pub(crate) bare: bool,
}

/// Locations that override the environment and the settings file.
#[derive(Debug, Args)]
pub(crate) struct PathArgs {
    /// your game dump; not needed when ravana.exe is in it or starts there;
    /// never written to.
    #[arg(long, global = true, value_name = "FOLDER")]
    pub(crate) game_dir: Option<PathBuf>,
    /// where Ravana keeps its cache, saves and logs; %LOCALAPPDATA%\Ravana
    /// unless set.
    #[arg(long, global = true, value_name = "FOLDER")]
    pub(crate) home: Option<PathBuf>,
    /// a settings file other than ravana.toml.
    #[arg(long, global = true, value_name = "FILE")]
    pub(crate) config: Option<PathBuf>,
    /// series-x, the default, or series-s: the console to imitate.
    #[arg(
        long,
        global = true,
        value_name = "CONSOLE",
        ignore_case = true,
        value_parser = consoles()
    )]
    pub(crate) console: Option<Console>,
}

/// The consoles `--console` takes, by their keys, so that its help and its
/// mistakes can list them.
fn consoles() -> impl TypedValueParser<Value = Console> {
    PossibleValuesParser::new(Console::ALL.map(Console::key)).try_map(|key| key.parse::<Console>())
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
/// option's value, when it is a command's; clap's own help before it, as in
/// ravana help warm, is passed over.
pub(crate) fn named(args: &[OsString]) -> Option<String> {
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
        } else if word != "help" && !word.starts_with('-') {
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

/// The commands, in the order the help lists them.
#[derive(Debug, Clone, Subcommand)]
pub(crate) enum Command {
    /// starts the game with Ravana underneath, building first the pipelines
    /// this PC lacks; ravana alone opens the launch screen.
    ///
    /// starts the game with Ravana underneath, its live panel in this window
    /// and every line of its log in a file, after building the pipelines
    /// earlier play waited for that this PC has not built yet; ravana alone
    /// does the same from a script or with --plain, and at a console first
    /// opens the launch screen, with Ravana's settings, the game's own, the
    /// downloads, the saves and the logs.
    Run {
        /// starts the game at once, leaving the pipelines not yet built to be
        /// built while it plays.
        #[arg(long)]
        no_warm: bool,
        /// starts in the log view, every line of the game's log above a
        /// compact panel; L switches back to the panel alone.
        #[arg(long)]
        verbose: bool,
    },
    /// builds the game's pipelines ahead of play, going on where an earlier
    /// warm stopped.
    ///
    /// builds the game's pipelines on this PC ahead of play, so the driver
    /// has them when the game asks; a warm stopped before goes on where it
    /// stopped.
    Warm {
        /// builds every pipeline the book holds, not only those earlier play
        /// asked for.
        #[arg(long)]
        all: bool,
        /// builds at once; three quarters of the processor's threads, a quarter
        /// on battery, unless set.
        #[arg(long, value_name = "COUNT")]
        jobs: Option<usize>,
        /// stops giving out pipelines after this long, and says how it went.
        #[arg(long = "for", value_name = "SECONDS")]
        seconds: Option<u64>,
        /// stops after giving out this many, and says how it went.
        #[arg(long, value_name = "COUNT")]
        most: Option<usize>,
        /// builds every pipeline again, those built before and those set aside
        /// too.
        #[arg(long)]
        again: bool,
    },
    /// checks this PC and the game dump; changes nothing.
    ///
    /// checks this PC, its graphics card and displays, the game dump and
    /// Ravana's own files against what Ravana needs; changes nothing.
    Doctor,
    /// shows where Ravana reads the game and keeps its own files.
    ///
    /// shows where Ravana reads the game, where it keeps its own files and
    /// which settings file it read, or where it looked for one.
    Paths,
    /// lists every key of every situation and what it presses.
    ///
    /// lists how the controls are set, then every key of every situation and
    /// what it presses on the controller, marking the changes ravana.toml
    /// makes.
    Controls {
        /// lists the default keys, leaving out the changes ravana.toml makes.
        #[arg(long)]
        defaults: bool,
    },
    /// downloads dlss, fsr, d3d12 or aftermath from its maker, puts bcpack
    /// in place, or imports bcpack FILE.
    ///
    /// downloads an optional extra from its maker into Ravana's home,
    /// keeping each file once its checks pass; bcpack puts the BCPack tables
    /// in Ravana's data folder, copied from inside ravana.exe where it
    /// carries them, else downloaded from Ravana's own release; bcpack FILE
    /// imports them from a file you have instead, with nothing downloaded.
    Get {
        /// what to get.
        #[arg(value_enum)]
        what: Download,
        /// the file bcpack imports in place of the download.
        #[arg(value_name = "FILE")]
        file: Option<PathBuf>,
    },
    /// lists what the game's program and libraries ask of the system.
    ///
    /// lists the libraries the game's program and the libraries beside it
    /// import from, the most functions first, and where each is; changes
    /// nothing.
    Census {
        /// adds the images importing from each library and every function they
        /// import.
        #[arg(long)]
        list: bool,
    },
    /// decodes and translates every shader the game ships; changes nothing in
    /// the game's folder.
    ///
    /// reads every shader the game ships, decodes its machine code and
    /// translates it, keeping the translations in Ravana's cache; changes
    /// nothing in the game's folder.
    Shaders {
        /// prints the code of the shaders whose name holds this text, or whose
        /// digest starts with it, and translates them.
        #[arg(long, value_name = "NAME")]
        show: Option<String>,
        /// also builds a pipeline of every translated program on this PC's
        /// graphics card, or of each one shown with --show, saying how long the
        /// driver took.
        #[arg(long, alias = "build")]
        check: bool,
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

/// The optional extras ravana get fetches or imports, each said as its help
/// lists it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum Download {
    /// NVIDIA DLSS Super Resolution and Frame Generation, through Streamline.
    Dlss,
    /// AMD FSR 3.1 upscaling and frame generation, from the FidelityFX SDK.
    Fsr,
    /// Microsoft's Direct3D 12 Agility runtime, for older Windows builds.
    D3d12,
    /// NVIDIA's Nsight Aftermath library, for the graphics driver's dumps of
    /// a lost card.
    Aftermath,
    /// Microsoft's BCPack decoder tables, which the game's streamed textures
    /// need, from inside ravana.exe or Ravana's GitHub, or a FILE you have,
    /// checked by their SHA-256 hash.
    Bcpack,
}

impl Download {
    /// Its name on the command line.
    const fn name(self) -> &'static str {
        match self {
            Self::Dlss => "dlss",
            Self::Fsr => "fsr",
            Self::D3d12 => "d3d12",
            Self::Aftermath => "aftermath",
            Self::Bcpack => "bcpack",
        }
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::path::PathBuf;

    use clap::CommandFactory as _;
    use ravana_core::Console;
    use ravana_core::panel::{COLOURED, Tone};

    use super::{Cli, Command, Mistyped, STYLES, mistake, named, parse_from};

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
                "dlsss is not a value of WHAT: dlss, fsr, d3d12, aftermath or bcpack",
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
        assert_eq!(
            said(&["ravana", "--console", "one-x"]),
            owned(
                "run",
                "one-x is not a value of --console: series-x or series-s",
                "ravana --help"
            )
        );
    }

    /// The console is taken by its key in any case, and the help names the
    /// consoles there are.
    #[test]
    fn consoles_by_key() {
        let console = |args: &[&str]| parse_from(line(args)).unwrap().paths.console;
        assert_eq!(
            console(&["ravana", "--console", "series-s", "doctor"]),
            Some(Console::SeriesS)
        );
        assert_eq!(
            console(&["ravana", "doctor", "--console", "Series-X"]),
            Some(Console::SeriesX)
        );
        assert_eq!(console(&["ravana", "doctor"]), None);
        let line = Cli::command();
        let listed: Vec<String> = line
            .get_arguments()
            .find(|arg| arg.get_long() == Some("console"))
            .unwrap()
            .get_possible_values()
            .iter()
            .map(|value| value.get_name().to_owned())
            .collect();
        assert_eq!(listed, ["series-x", "series-s"]);
    }

    /// The command a line names for its help: the first word that is a
    /// command, after options and their values and after clap's own help.
    #[test]
    fn names_the_command_asked_about() {
        let asked = |args: &[&str]| named(&line(args));
        assert_eq!(
            asked(&["ravana", "warm", "--help"]),
            Some(String::from("warm"))
        );
        assert_eq!(asked(&["ravana", "help", "get"]), Some(String::from("get")));
        assert_eq!(asked(&["ravana", "--game-dir", "doctor", "--help"]), None);
        assert_eq!(
            asked(&["ravana", "--plain", "census", "-h"]),
            Some(String::from("census"))
        );
        assert_eq!(asked(&["ravana", "--help"]), None);
        assert_eq!(asked(&["ravana", "help"]), None);
    }

    /// The program is ravana wherever clap names it, whatever its file is
    /// called: in the version it prints and in the usage under its errors.
    #[test]
    fn named_ravana_everywhere() {
        assert_eq!(
            Cli::command().render_version(),
            format!("ravana {}\n", env!("CARGO_PKG_VERSION"))
        );
        let error = parse_from(line(&[r"C:\Games\ravana.exe", "doctor", "--bogus"]))
            .err()
            .unwrap();
        let said = error.render().to_string();
        assert!(said.contains("Usage: ravana doctor [OPTIONS]"), "{said}");
        assert!(!said.contains("ravana.exe"), "{said}");
    }

    /// What clap still prints itself is coloured in the panels' roles:
    /// names and headings bold, what a value stands for quiet, the error
    /// failed, what is valid done and what is not a warning.
    #[test]
    fn clap_speaks_in_the_palette() {
        let roles = [
            (STYLES.get_header(), Tone::Bold),
            (STYLES.get_usage(), Tone::Bold),
            (STYLES.get_literal(), Tone::Bold),
            (STYLES.get_placeholder(), Tone::Quiet),
            (STYLES.get_context(), Tone::Quiet),
            (STYLES.get_error(), Tone::Failed),
            (STYLES.get_valid(), Tone::Done),
            (STYLES.get_invalid(), Tone::Warning),
        ];
        for (style, tone) in roles {
            assert_eq!(style.render().to_string(), COLOURED.of(tone), "{tone:?}");
        }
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
