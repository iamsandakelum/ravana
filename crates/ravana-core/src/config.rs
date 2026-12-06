//! Configuration: the game directory, Ravana's home with its cache, data and
//! logs, the console a run imitates, the output the game makes, how its
//! window is shown and how often it makes a frame, and whether pipelines are
//! built before it starts.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::console::Console;
use crate::display::{DisplayMode, FrameRate, Vrr};
use crate::graphics::Graphics;
use crate::guard;
use crate::output::Output;
use crate::{CoreError, CoreResult};

/// Values given on the command line, which take precedence over everything.
#[derive(Debug, Clone, Default)]
pub struct ConfigOverrides {
    /// The game directory, from `--game-dir`.
    pub game_dir: Option<PathBuf>,
    /// Ravana's home, from `--home`.
    pub home: Option<PathBuf>,
    /// The configuration file, from `--config`.
    pub config_file: Option<PathBuf>,
    /// The console to imitate, from `--console`.
    pub console: Option<Console>,
}

/// Where the game folder came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GameFrom {
    /// Named with `--game-dir`.
    CommandLine,
    /// Named by `RAVANA_GAME_DIR`.
    Environment,
    /// Found in the folder `ravana.exe` is in.
    Program,
    /// Found in the current folder.
    Current,
    /// Named by `[paths] game_dir` in this configuration file.
    File(PathBuf),
}

impl std::fmt::Display for GameFrom {
    /// Where the folder came from, in words.
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::CommandLine => formatter.write_str("named by --game-dir"),
            Self::Environment => formatter.write_str("named by RAVANA_GAME_DIR"),
            Self::Program => formatter.write_str("the folder ravana.exe is in"),
            Self::Current => formatter.write_str("the current folder"),
            Self::File(path) => write!(formatter, "named in {}", path.display()),
        }
    }
}

/// The resolved locations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// The user's dump of the title, if configured. Never written to.
    pub game_dir: Option<PathBuf>,
    /// Where `game_dir` came from; `None` without one.
    pub game_from: Option<GameFrom>,
    /// Ravana's home; everything Ravana writes lives below it.
    pub home: PathBuf,
    /// The configuration file that was read, if any.
    pub source: Option<PathBuf>,
    /// The console the game is told it runs on.
    pub console: Console,
    /// The output the game makes its picture at.
    pub output: Output,
    /// The `[graphics]` settings.
    pub graphics: Graphics,
    /// How the game's window is shown.
    pub display: DisplayMode,
    /// How often the game makes a frame.
    pub frame_rate: FrameRate,
    /// Whether frames go to the display at a variable refresh.
    pub vrr: Vrr,
    /// Whether the pipelines not yet built are built before the game
    /// starts.
    pub warm: bool,
}

/// The shape of `ravana.toml`.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct FileConfig {
    /// The `[paths]` table.
    #[serde(default)]
    paths: FilePaths,
    /// The `[game]` table.
    #[serde(default)]
    game: FileGame,
    /// The `[graphics]` table.
    #[serde(default)]
    graphics: Graphics,
    /// The `[play]` table.
    #[serde(default)]
    play: FilePlay,
    /// The `[controls]` table, which the input system reads from the same
    /// file; accepted here and left to it.
    #[serde(default, rename = "controls")]
    _controls: Option<toml::Table>,
}

/// The `[game]` table of `ravana.toml`.
#[derive(Debug, Default, Deserialize)]
struct FileGame {
    /// The console to imitate.
    console: Option<Console>,
    /// The output the game makes its picture at.
    output: Option<Output>,
    /// How the game's window is shown.
    display: Option<DisplayMode>,
    /// How often the game makes a frame.
    frame_rate: Option<FrameRate>,
    /// Whether frames go to the display at a variable refresh.
    vrr: Option<Vrr>,
    /// The game's own settings, by Ravana's key for each: every other key
    /// of the table, each a setting the game offers set to one of its
    /// values, or the file is refused.
    #[serde(flatten, deserialize_with = "offered_settings")]
    settings: BTreeMap<String, GameText>,
}

/// The rest of `[game]` as the game's own settings, each key one the game
/// offers and each value one of that setting's.
///
/// # Errors
///
/// Says which key names none of the game's settings, or which value is not
/// one of its setting's, and what that setting takes.
fn offered_settings<'de, D>(deserializer: D) -> Result<BTreeMap<String, GameText>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::de::Error as _;
    let settings = BTreeMap::<String, GameText>::deserialize(deserializer)?;
    for (key, value) in &settings {
        let Some(setting) = ravana_title::hooks::offered()
            .iter()
            .find(|setting| setting.key == key.as_str())
        else {
            return Err(D::Error::custom(format!(
                "unknown field `{key}`, neither one of Ravana's nor one of the game's own settings"
            )));
        };
        let text = value.text();
        if setting.choice(&text).is_none() {
            let choices: Vec<&str> = setting.choices.iter().map(|choice| choice.text).collect();
            return Err(D::Error::custom(format!(
                "`{key}` takes {}, not `{text}`",
                choices.join(", ")
            )));
        }
    }
    Ok(settings)
}

/// A value of one of the game's own settings as `ravana.toml` writes it: a
/// choice's text, a number, or a switch as `true` or `false`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(untagged)]
enum GameText {
    /// A switch.
    Switch(bool),
    /// A whole number.
    Whole(i64),
    /// A number with a fraction.
    Float(f64),
    /// A choice's text.
    Text(String),
}

impl GameText {
    /// The value as the game's settings take it: a switch as `on` or `off`,
    /// a number in its shortest form, text as it is.
    fn text(&self) -> String {
        match self {
            Self::Switch(true) => String::from("on"),
            Self::Switch(false) => String::from("off"),
            Self::Whole(number) => number.to_string(),
            Self::Float(number) => number.to_string(),
            Self::Text(text) => text.clone(),
        }
    }
}

/// The `[play]` table of `ravana.toml`.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct FilePlay {
    /// Whether the pipelines not yet built are built before the game
    /// starts.
    warm: Option<bool>,
}

/// The `[paths]` table of `ravana.toml`.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct FilePaths {
    /// The game directory.
    game_dir: Option<PathBuf>,
    /// Ravana's home.
    home: Option<PathBuf>,
}

impl Config {
    /// Resolves the locations from the command line, the process environment
    /// and the configuration file.
    ///
    /// # Errors
    ///
    /// Returns [`CoreError::MissingConfig`] for an explicitly named file that
    /// does not exist, [`CoreError::Config`] for an invalid file,
    /// [`CoreError::Io`] when it cannot be read, and [`CoreError::NoHome`]
    /// when no home directory can be determined.
    pub fn load(overrides: &ConfigOverrides) -> CoreResult<Self> {
        let environment = |key: &str| std::env::var_os(key);
        let explicit = overrides
            .config_file
            .clone()
            .or_else(|| non_empty(environment("RAVANA_CONFIG")));
        let home = overrides
            .home
            .clone()
            .or_else(|| non_empty(environment("RAVANA_HOME")));
        let file = match explicit {
            Some(path) if path.is_file() => Some(read_file(&path)?),
            Some(path) => return Err(CoreError::MissingConfig(path)),
            None => match first_file(&places(home.as_deref(), &environment), Path::is_file) {
                Some(path) => Some(read_file(&path)?),
                None => None,
            },
        };
        Self::resolve(overrides, file, environment)
    }

    /// Resolves the locations from already-read inputs; pure apart from the
    /// environment lookup it is given.
    ///
    /// # Errors
    ///
    /// Returns [`CoreError::NoHome`] when no home directory can be determined
    /// and [`CoreError::Environment`] for an unknown `RAVANA_CONSOLE` or
    /// `RAVANA_OUTPUT`.
    fn resolve(
        overrides: &ConfigOverrides,
        file: Option<(PathBuf, FileConfig)>,
        environment: impl Fn(&str) -> Option<OsString>,
    ) -> CoreResult<Self> {
        let (source, paths, game, graphics, play) = file.map_or(
            (
                None,
                FilePaths::default(),
                FileGame::default(),
                Graphics::default(),
                FilePlay::default(),
            ),
            |(path, parsed)| {
                (
                    Some(path),
                    parsed.paths,
                    parsed.game,
                    parsed.graphics,
                    parsed.play,
                )
            },
        );
        let console =
            match overrides.console {
                Some(console) => console,
                None => match environment("RAVANA_CONSOLE").filter(|value| !value.is_empty()) {
                    Some(value) => value.to_string_lossy().parse().map_err(|reason| {
                        CoreError::Environment {
                            variable: "RAVANA_CONSOLE",
                            reason,
                        }
                    })?,
                    None => game.console.unwrap_or_default(),
                },
            };
        let output = match environment("RAVANA_OUTPUT").filter(|value| !value.is_empty()) {
            Some(value) => {
                value
                    .to_string_lossy()
                    .parse()
                    .map_err(|reason| CoreError::Environment {
                        variable: "RAVANA_OUTPUT",
                        reason,
                    })?
            }
            None => game.output.unwrap_or_default(),
        };
        let (game_dir, game_from) = overrides
            .game_dir
            .clone()
            .map(|dir| (dir, GameFrom::CommandLine))
            .or_else(|| {
                non_empty(environment("RAVANA_GAME_DIR")).map(|dir| (dir, GameFrom::Environment))
            })
            .or_else(|| Some((paths.game_dir?, GameFrom::File(source.clone()?))))
            .unzip();
        let home = match overrides
            .home
            .clone()
            .or_else(|| non_empty(environment("RAVANA_HOME")))
            .or(paths.home)
        {
            Some(home) => home,
            None => non_empty(environment("LOCALAPPDATA"))
                .map(|base| base.join("Ravana"))
                .ok_or(CoreError::NoHome)?,
        };
        Ok(Self {
            game_dir,
            game_from,
            home,
            source,
            console,
            output,
            graphics,
            display: game.display.unwrap_or_default(),
            frame_rate: game.frame_rate.unwrap_or_default(),
            vrr: game.vrr.unwrap_or_default(),
            warm: play.warm.unwrap_or(true),
        })
    }

    /// The directory for derived data that can be rebuilt at any time:
    /// translated shaders, pipeline libraries, prepared images.
    pub fn cache_dir(&self) -> PathBuf {
        self.home.join("cache")
    }

    /// The directory for what must be kept: saves and persistent storage.
    pub fn data_dir(&self) -> PathBuf {
        self.home.join("data")
    }

    /// The directory for run logs and crash reports.
    pub fn logs_dir(&self) -> PathBuf {
        self.home.join("logs")
    }

    /// Creates `dir` after checking it with the write guard against the
    /// source tree and the configured game directory.
    ///
    /// # Errors
    ///
    /// Returns the guard's error for a refused path, or [`CoreError::Io`]
    /// when the directory cannot be created.
    pub fn create_dir(&self, dir: &Path) -> CoreResult<()> {
        guard::create_dir_guarded(dir, self.game_dir.as_deref())
    }
}

/// Where a `ravana.toml` is looked for when none is named, in order: the
/// working directory, beside the running program, and Ravana's home: the
/// one `named` on the command line or by `RAVANA_HOME`, else the default
/// one, so that the settings Ravana writes to its home are read again.
fn places(named: Option<&Path>, environment: &impl Fn(&str) -> Option<OsString>) -> Vec<PathBuf> {
    let name = "ravana.toml";
    let beside = std::env::current_exe()
        .ok()
        .and_then(|program| program.parent().map(|folder| folder.join(name)));
    let home = named.map(|home| home.join(name)).or_else(|| {
        non_empty(environment("LOCALAPPDATA")).map(|base| base.join("Ravana").join(name))
    });
    std::iter::once(PathBuf::from(name))
        .chain(beside)
        .chain(home)
        .collect()
}

/// The first of `places` that `exists` says is a file, made absolute.
fn first_file(places: &[PathBuf], exists: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    places
        .iter()
        .find(|place| exists(place))
        .map(|place| std::path::absolute(place).unwrap_or_else(|_| place.clone()))
}

/// The game's own settings the `[game]` table of the configuration file at
/// `path` holds, by key, each value as the game's settings take it: every
/// key of the table but Ravana's own.
///
/// # Errors
///
/// Returns [`CoreError::Io`] when the file cannot be read and
/// [`CoreError::Config`] when it does not parse.
pub fn game_settings(path: &Path) -> CoreResult<BTreeMap<String, String>> {
    let (_, parsed) = read_file(path)?;
    Ok(parsed
        .game
        .settings
        .iter()
        .map(|(key, value)| (key.clone(), value.text()))
        .collect())
}

/// Reads and parses a configuration file.
///
/// # Errors
///
/// Returns [`CoreError::Io`] when the file cannot be read and
/// [`CoreError::Config`] when it does not parse.
fn read_file(path: &Path) -> CoreResult<(PathBuf, FileConfig)> {
    let text = std::fs::read_to_string(path).map_err(|source| CoreError::Io {
        action: "read",
        path: path.to_path_buf(),
        source,
    })?;
    let parsed = toml::from_str(&text).map_err(|source| CoreError::Config {
        path: path.to_path_buf(),
        source,
    })?;
    Ok((path.to_path_buf(), parsed))
}

/// Treats an empty environment value as unset and turns the rest into a path.
fn non_empty(value: Option<OsString>) -> Option<PathBuf> {
    value.filter(|value| !value.is_empty()).map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::ffi::OsString;
    use std::path::{Path, PathBuf};

    use super::{
        Config, ConfigOverrides, FileConfig, FileGame, FilePaths, FilePlay, GameFrom, first_file,
        game_settings, places,
    };
    use crate::console::Console;
    use crate::display::{DisplayMode, FrameRate, Vrr};
    use crate::graphics::Graphics;
    use crate::output::Output;

    /// An environment with only `LOCALAPPDATA` set.
    fn local_app_data(key: &str) -> Option<OsString> {
        (key == "LOCALAPPDATA").then(|| OsString::from("C:\\Users\\u\\AppData\\Local"))
    }

    /// With nothing configured, the home is `%LOCALAPPDATA%\Ravana`.
    #[test]
    fn default_home() {
        let config = Config::resolve(&ConfigOverrides::default(), None, local_app_data).unwrap();
        assert_eq!(
            config.home,
            PathBuf::from("C:\\Users\\u\\AppData\\Local").join("Ravana")
        );
        assert_eq!(config.game_dir, None);
    }

    /// The game folder keeps where it was named: on the command line, in the
    /// environment or in the file, and says so in words.
    #[test]
    fn game_folder_keeps_its_origin() {
        let file = || {
            let parsed = toml::from_str::<FileConfig>("[paths]\ngame_dir = 'file-game'\n").unwrap();
            Some((PathBuf::from("ravana.toml"), parsed))
        };
        let named = |key: &str| match key {
            "RAVANA_GAME_DIR" => Some(OsString::from("env-game")),
            other => local_app_data(other),
        };
        let command_line = ConfigOverrides {
            game_dir: Some("cli-game".into()),
            ..Default::default()
        };
        let config = Config::resolve(&command_line, file(), named).unwrap();
        assert_eq!(config.game_dir, Some(PathBuf::from("cli-game")));
        assert_eq!(config.game_from, Some(GameFrom::CommandLine));
        let config = Config::resolve(&ConfigOverrides::default(), file(), named).unwrap();
        assert_eq!(config.game_dir, Some(PathBuf::from("env-game")));
        assert_eq!(config.game_from, Some(GameFrom::Environment));
        let config = Config::resolve(&ConfigOverrides::default(), file(), local_app_data).unwrap();
        assert_eq!(config.game_dir, Some(PathBuf::from("file-game")));
        let from = config.game_from.unwrap();
        assert_eq!(from, GameFrom::File(PathBuf::from("ravana.toml")));
        assert_eq!(from.to_string(), "named in ravana.toml");
        assert_eq!(GameFrom::Program.to_string(), "the folder ravana.exe is in");
        let config = Config::resolve(&ConfigOverrides::default(), None, local_app_data).unwrap();
        assert_eq!(config.game_from, None);
    }

    /// The command line beats the environment, which beats the file.
    #[test]
    fn precedence() {
        let file = FileConfig {
            paths: FilePaths {
                game_dir: Some("file-game".into()),
                home: Some("file-home".into()),
            },
            game: FileGame {
                console: Some(Console::SeriesS),
                output: Some(Output::P1080),
                display: Some(DisplayMode::Windowed),
                frame_rate: Some(FrameRate::Sixty),
                vrr: None,
                settings: BTreeMap::new(),
            },
            graphics: Graphics::default(),
            play: FilePlay { warm: Some(false) },
            _controls: None,
        };
        let environment = |key: &str| match key {
            "RAVANA_GAME_DIR" => Some(OsString::from("env-game")),
            "RAVANA_HOME" => Some(OsString::from("env-home")),
            "RAVANA_OUTPUT" => Some(OsString::from("1440p")),
            _ => None,
        };
        let overrides = ConfigOverrides {
            home: Some("cli-home".into()),
            ..Default::default()
        };
        let config =
            Config::resolve(&overrides, Some(("ravana.toml".into(), file)), environment).unwrap();
        assert_eq!(config.home, PathBuf::from("cli-home"));
        assert_eq!(config.game_dir, Some(PathBuf::from("env-game")));
        assert_eq!(config.source, Some(PathBuf::from("ravana.toml")));
        assert_eq!(config.console, Console::SeriesS);
        assert_eq!(config.output, Output::P1440);
        assert_eq!(config.display, DisplayMode::Windowed);
        assert_eq!(config.frame_rate, FrameRate::Sixty);
        assert!(!config.warm);
    }

    /// Without a file the window is fullscreen, the game keeps its own
    /// pace and pipelines are built before play; the file's `[game]` and
    /// `[play]` change them, and refuse what they do not know.
    #[test]
    fn play_settings() {
        let config = Config::resolve(&ConfigOverrides::default(), None, local_app_data).unwrap();
        assert_eq!(config.display, DisplayMode::Fullscreen);
        assert_eq!(config.frame_rate, FrameRate::Thirty);
        assert!(config.warm);
        let text =
            "[game]\ndisplay = \"borderless\"\nframe_rate = \"unlimited\"\n[play]\nwarm = false\n";
        let parsed = toml::from_str::<FileConfig>(text).unwrap();
        let config = Config::resolve(
            &ConfigOverrides::default(),
            Some((PathBuf::from("ravana.toml"), parsed)),
            local_app_data,
        )
        .unwrap();
        assert_eq!(config.display, DisplayMode::Borderless);
        assert_eq!(config.frame_rate, FrameRate::Unlimited);
        assert!(!config.warm);
        for refused in [
            "[play]\nwarm = \"no\"\n",
            "[play]\nfast = true\n",
            "[game]\nframe_rate = 45\n",
        ] {
            assert!(toml::from_str::<FileConfig>(refused).is_err(), "{refused}");
        }
    }

    /// Case 4 of spec 15, the file's part: `[game] vrr = "off"` reads as
    /// off, nothing set as auto, and a value it does not know refuses the
    /// file.
    #[test]
    fn variable_refresh() {
        let config = Config::resolve(&ConfigOverrides::default(), None, local_app_data).unwrap();
        assert_eq!(config.vrr, Vrr::Auto);
        let parsed = toml::from_str::<FileConfig>("[game]\nvrr = \"off\"\n").unwrap();
        let config = Config::resolve(
            &ConfigOverrides::default(),
            Some((PathBuf::from("ravana.toml"), parsed)),
            local_app_data,
        )
        .unwrap();
        assert_eq!(config.vrr, Vrr::Off);
        assert!(toml::from_str::<FileConfig>("[game]\nvrr = \"maybe\"\n").is_err());
    }

    /// The output is the display's own unless set, and a bad environment
    /// value is an error.
    #[test]
    fn output_resolution() {
        let config = Config::resolve(&ConfigOverrides::default(), None, local_app_data).unwrap();
        assert_eq!(config.output, Output::Auto);
        let environment = |key: &str| match key {
            "RAVANA_OUTPUT" => Some(OsString::from("720p")),
            other => local_app_data(other),
        };
        assert!(Config::resolve(&ConfigOverrides::default(), None, environment).is_err());
        let file = toml::from_str::<FileConfig>("[game]\noutput = \"1080p\"\n").unwrap();
        assert_eq!(file.game.output, Some(Output::P1080));
    }

    /// The console defaults to Series X, and a bad environment value is an
    /// error rather than a silent default.
    #[test]
    fn console_resolution() {
        let config = Config::resolve(&ConfigOverrides::default(), None, local_app_data).unwrap();
        assert_eq!(config.console, Console::SeriesX);
        let environment = |key: &str| match key {
            "RAVANA_CONSOLE" => Some(OsString::from("series-q")),
            other => local_app_data(other),
        };
        assert!(Config::resolve(&ConfigOverrides::default(), None, environment).is_err());
        assert!(toml::from_str::<FileConfig>("[game]\nconsole = \"series-s\"\n").is_ok());
    }

    /// Empty environment values count as unset.
    #[test]
    fn empty_environment_values_are_ignored() {
        let environment = |key: &str| match key {
            "RAVANA_HOME" => Some(OsString::new()),
            other => local_app_data(other),
        };
        let config = Config::resolve(&ConfigOverrides::default(), None, environment).unwrap();
        assert!(config.home.ends_with("Ravana"));
    }

    /// Without any home source the resolution fails clearly.
    #[test]
    fn missing_home_is_an_error() {
        assert!(Config::resolve(&ConfigOverrides::default(), None, |_| None).is_err());
    }

    /// The game's own settings sit in `[game]` beside Ravana's keys and are
    /// read as text: a choice's text as written, numbers in their shortest
    /// form, `true` and `false` as `on` and `off`; Ravana's own keys are not
    /// among them and still refuse what they do not know; a key that names
    /// none of the game's settings, a value its setting does not take, or a
    /// table under `[game]` refuses the file, saying which.
    #[test]
    fn game_settings_are_read_as_text() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("ravana.toml");
        let text = "[game]\nconsole = \"series-x\"\nwater = \"high\"\ngamma = 15\n\
                    object_distance = 1.50\nmotion_blur = false\nvehicle_bias = -0.5\n";
        std::fs::write(&file, text).unwrap();
        let read = game_settings(&file).unwrap();
        let pairs: Vec<(&str, &str)> = read.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        assert_eq!(
            pairs,
            [
                ("gamma", "15"),
                ("motion_blur", "off"),
                ("object_distance", "1.5"),
                ("vehicle_bias", "-0.5"),
                ("water", "high")
            ]
        );
        let config = Config::load(&ConfigOverrides {
            config_file: Some(file.clone()),
            home: Some(folder.path().to_path_buf()),
            ..ConfigOverrides::default()
        })
        .unwrap();
        assert_eq!(config.console, Console::SeriesX);
        assert!(
            toml::from_str::<FileConfig>("[game]\nvrr = \"maybe\"\nwater = \"low\"\n").is_err()
        );
        assert!(toml::from_str::<FileConfig>("[game]\n[game.water]\nquality = 1\n").is_err());
        for (refused, said) in [
            ("[game]\ncolour = \"red\"\n", "unknown field `colour`"),
            ("[game]\nwater = \"extreme\"\n", "`water` takes low, medium"),
            ("[game]\ngamma = 31\n", "`gamma` takes 0, 1"),
            ("[game]\nmotion_blur = 2\n", "`motion_blur` takes off, on"),
        ] {
            let error = toml::from_str::<FileConfig>(refused).unwrap_err();
            assert!(error.message().contains(said), "{refused}: {error}");
        }
        std::fs::write(&file, "").unwrap();
        assert!(game_settings(&file).unwrap().is_empty());
    }

    /// Unknown keys in the file are rejected rather than silently ignored;
    /// the `[controls]` table is the input system's and is let through.
    #[test]
    fn unknown_keys_are_rejected() {
        assert!(toml::from_str::<FileConfig>("[paths]\ngame = 'x'\n").is_err());
        assert!(toml::from_str::<FileConfig>("[paths]\ngame_dir = 'x'\n").is_ok());
        let controls = "[controls]\nprompts = 'auto'\n[controls.on_foot]\njump = ['Space']\n";
        assert!(toml::from_str::<FileConfig>(controls).is_ok());
    }

    /// The working directory comes first, then the program's folder, then
    /// Ravana's home, the one named when one is; the one found is made
    /// absolute.
    #[test]
    fn looks_in_order() {
        let named = places(Some(Path::new(r"D:\Ravana")), &local_app_data);
        assert_eq!(named[2], PathBuf::from(r"D:\Ravana").join("ravana.toml"));
        let found = places(None, &local_app_data);
        assert_eq!(found.len(), 3);
        assert_eq!(found[0], PathBuf::from("ravana.toml"));
        assert_eq!(
            found[2],
            PathBuf::from("C:\\Users\\u\\AppData\\Local")
                .join("Ravana")
                .join("ravana.toml")
        );
        assert_eq!(
            first_file(&found, |path| path == found[2]),
            Some(found[2].clone())
        );
        let picked = first_file(&found, |path| path == found[0]).unwrap();
        assert!(picked.is_absolute() && picked.ends_with("ravana.toml"));
        assert_eq!(first_file(&found, |_| false), None);
    }
}
