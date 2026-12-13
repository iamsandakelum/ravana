//! Configuration: the game directory, Ravana's home with its cache, data and
//! logs, the console a run imitates, the output the game makes and where its
//! menus and HUD go on it, how its window is shown, the monitor it goes on with the mode asked of it, how
//! often it makes a frame, and whether pipelines are built before it starts.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::console::Console;
use crate::display::{DisplayMode, FrameRate, Vrr};
use crate::graphics::Graphics;
use crate::guard;
use crate::monitor::{Resolution, Wanted};
use crate::output::{Hud, Output};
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
    /// Where the menus and HUD go on an output of another shape than 16:9.
    pub hud: Hud,
    /// The `[graphics]` settings.
    pub graphics: Graphics,
    /// How the game's window is shown.
    pub display: DisplayMode,
    /// The monitor the game goes on; none for Windows' main display.
    pub monitor: Option<Wanted>,
    /// The resolution asked of that monitor; none for its desktop's.
    pub resolution: Option<Resolution>,
    /// The refresh rate asked of that monitor, in whole hertz; none for its
    /// desktop's.
    pub refresh: Option<u32>,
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
    /// The `[overlay]` table, which the game's process reads for its
    /// panels.
    #[serde(default)]
    pub(crate) overlay: crate::overlay::FileOverlay,
}

/// The `[game]` table of `ravana.toml`.
#[derive(Debug, Default, Deserialize)]
struct FileGame {
    /// The console to imitate.
    console: Option<Console>,
    /// The output the game makes its picture at.
    output: Option<Output>,
    /// Where the menus and HUD go on an output of another shape than 16:9.
    hud: Option<Hud>,
    /// How the game's window is shown.
    display: Option<DisplayMode>,
    /// The monitor the game goes on.
    monitor: Option<Wanted>,
    /// The resolution asked of that monitor.
    resolution: Option<AskedSize>,
    /// The refresh rate asked of that monitor, in whole hertz.
    refresh: Option<AskedRate>,
    /// How often the game makes a frame.
    frame_rate: Option<FrameRate>,
    /// Whether frames go to the display at a variable refresh.
    vrr: Option<Vrr>,
    /// The game's own settings, by Ravana's key for each: every other key
    /// of the table, each value as text, which the game's settings check
    /// where they are saved and where they are applied.
    #[serde(flatten)]
    settings: BTreeMap<String, GameText>,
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
    /// and [`CoreError::Environment`] for an unknown `RAVANA_CONSOLE`,
    /// `RAVANA_OUTPUT`, `RAVANA_MONITOR`, `RAVANA_RESOLUTION` or
    /// `RAVANA_REFRESH`.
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
        let monitor = asked(&environment, "RAVANA_MONITOR", str::parse)?.or(game.monitor);
        let resolution = asked(&environment, "RAVANA_RESOLUTION", asked_size)?
            .unwrap_or_else(|| game.resolution.and_then(|size| size.0));
        let refresh = asked(&environment, "RAVANA_REFRESH", asked_hertz)?
            .unwrap_or_else(|| game.refresh.and_then(|rate| rate.0));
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
            hud: game.hud.unwrap_or_default(),
            graphics,
            display: game.display.unwrap_or_default(),
            monitor,
            resolution,
            refresh,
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

/// Whether the console was chosen: by `--console` in `overrides`, by
/// `RAVANA_CONSOLE`, or under `[game]` in the settings file `source`. When
/// none chose it, the launcher picks it by the PC's card.
#[must_use]
pub fn console_chosen(overrides: &ConfigOverrides, source: Option<&Path>) -> bool {
    overrides.console.is_some()
        || std::env::var_os("RAVANA_CONSOLE").is_some_and(|value| !value.is_empty())
        || source
            .and_then(|path| std::fs::read_to_string(path).ok())
            .and_then(|text| toml::from_str::<FileConfig>(&text).ok())
            .is_some_and(|file| file.game.console.is_some())
}

/// Whether ray tracing was chosen: by `RAVANA_RAY_TRACING`, or under
/// `[graphics]` in the settings file `source`. When neither chose it, the
/// launcher picks it by the PC's card.
#[must_use]
pub fn ray_tracing_chosen(source: Option<&Path>) -> bool {
    std::env::var_os("RAVANA_RAY_TRACING").is_some_and(|value| !value.is_empty())
        || source
            .and_then(|path| std::fs::read_to_string(path).ok())
            .is_some_and(|text| ray_tracing_in(&text))
}

/// Whether the settings file `text` sets `ray_tracing` under `[graphics]`.
fn ray_tracing_in(text: &str) -> bool {
    toml::from_str::<toml::Table>(text).is_ok_and(|table| {
        table
            .get("graphics")
            .and_then(toml::Value::as_table)
            .is_some_and(|graphics| graphics.contains_key("ray_tracing"))
    })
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
    Ok(game_settings_of(&parsed))
}

/// The game's own settings `[game]` of `parsed` holds, by key, each value
/// as text.
pub(crate) fn game_settings_of(parsed: &FileConfig) -> BTreeMap<String, String> {
    parsed
        .game
        .settings
        .iter()
        .map(|(key, value)| (key.clone(), value.text()))
        .collect()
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

/// The value `environment` gives `variable`, read by `parse`; none when it
/// is unset or empty.
///
/// # Errors
///
/// Returns [`CoreError::Environment`] when `parse` refuses it.
fn asked<T>(
    environment: &impl Fn(&str) -> Option<OsString>,
    variable: &'static str,
    parse: impl Fn(&str) -> Result<T, String>,
) -> CoreResult<Option<T>> {
    environment(variable)
        .filter(|value| !value.is_empty())
        .map(|value| parse(&value.to_string_lossy()))
        .transpose()
        .map_err(|reason| CoreError::Environment { variable, reason })
}

/// A resolution `[game] resolution` gives: none for `auto`, the
/// desktop's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
struct AskedSize(Option<Resolution>);

impl TryFrom<String> for AskedSize {
    type Error = String;

    /// Reads `text` as [`asked_size`] does.
    fn try_from(text: String) -> Result<Self, Self::Error> {
        asked_size(&text).map(Self)
    }
}

/// The resolution `text` asks for: none for `auto`, else `WxH`.
///
/// # Errors
///
/// Returns why when it asks for neither.
fn asked_size(text: &str) -> Result<Option<Resolution>, String> {
    if text.trim().eq_ignore_ascii_case("auto") {
        Ok(None)
    } else {
        text.parse().map(Some)
    }
}

/// A refresh rate as `[game] refresh` writes it: whole hertz, or text.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
enum RefreshText {
    /// Whole hertz.
    Whole(u32),
    /// Text: `auto`, or whole hertz.
    Text(String),
}

/// A refresh rate `[game] refresh` gives: none for `auto` or 0, the
/// desktop's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(try_from = "RefreshText")]
struct AskedRate(Option<u32>);

impl TryFrom<RefreshText> for AskedRate {
    type Error = String;

    /// Reads a number as whole hertz, 0 as none, and text as
    /// [`asked_hertz`] does.
    fn try_from(rate: RefreshText) -> Result<Self, Self::Error> {
        match rate {
            RefreshText::Whole(hertz) => Ok(Self((hertz > 0).then_some(hertz))),
            RefreshText::Text(text) => asked_hertz(&text).map(Self),
        }
    }
}

/// The refresh rate `text` asks for: none for `auto`, else whole hertz,
/// more than none.
///
/// # Errors
///
/// Returns why when it asks for neither.
fn asked_hertz(text: &str) -> Result<Option<u32>, String> {
    if text.trim().eq_ignore_ascii_case("auto") {
        return Ok(None);
    }
    text.trim()
        .parse::<u32>()
        .ok()
        .filter(|hertz| *hertz > 0)
        .map(Some)
        .ok_or_else(|| format!("{text:?} is not a refresh rate in whole hertz, such as 120"))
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
        game_settings, places, ray_tracing_in,
    };
    use crate::console::Console;
    use crate::display::{DisplayMode, FrameRate, Vrr};
    use crate::graphics::Graphics;
    use crate::monitor::{Mode, Monitor, MonitorId, Resolution, Wanted, resolve};
    use crate::output::{Hud, Output};
    use crate::settings::quoted;

    /// An environment with only `LOCALAPPDATA` set.
    fn local_app_data(key: &str) -> Option<OsString> {
        (key == "LOCALAPPDATA").then(|| OsString::from("C:\\Users\\you\\AppData\\Local"))
    }

    /// With nothing configured, the home is `%LOCALAPPDATA%\Ravana`.
    #[test]
    fn default_home() {
        let config = Config::resolve(&ConfigOverrides::default(), None, local_app_data).unwrap();
        assert_eq!(
            config.home,
            PathBuf::from("C:\\Users\\you\\AppData\\Local").join("Ravana")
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
                hud: Some(Hud::Console),
                display: Some(DisplayMode::Windowed),
                monitor: None,
                resolution: None,
                refresh: None,
                frame_rate: Some(FrameRate::Sixty),
                vrr: None,
                settings: BTreeMap::new(),
            },
            graphics: Graphics::default(),
            play: FilePlay { warm: Some(false) },
            _controls: None,
            overlay: crate::overlay::FileOverlay::default(),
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
        assert_eq!(config.hud, Hud::Console);
        assert_eq!(config.display, DisplayMode::Windowed);
        assert_eq!(config.frame_rate, FrameRate::Sixty);
        assert!(!config.warm);
    }

    /// Without a file the window is fullscreen, the game keeps its own
    /// pace, the HUD goes wide and pipelines are built before play; the
    /// file's `[game]` and `[play]` change them, and refuse what they do not
    /// know.
    #[test]
    fn play_settings() {
        let config = Config::resolve(&ConfigOverrides::default(), None, local_app_data).unwrap();
        assert_eq!(config.display, DisplayMode::Fullscreen);
        assert_eq!(config.frame_rate, FrameRate::Thirty);
        assert_eq!(config.hud, Hud::Wide);
        assert!(config.warm);
        let text = "[game]\ndisplay = \"borderless\"\nframe_rate = \"unlimited\"\nhud = \"16:9\"\n[play]\nwarm = false\n";
        let parsed = toml::from_str::<FileConfig>(text).unwrap();
        let config = Config::resolve(
            &ConfigOverrides::default(),
            Some((PathBuf::from("ravana.toml"), parsed)),
            local_app_data,
        )
        .unwrap();
        assert_eq!(config.display, DisplayMode::Borderless);
        assert_eq!(config.frame_rate, FrameRate::Unlimited);
        assert_eq!(config.hud, Hud::Console);
        assert!(!config.warm);
        for refused in [
            "[play]\nwarm = \"no\"\n",
            "[play]\nfast = true\n",
            "[game]\nframe_rate = 45\n",
            "[game]\nhud = \"21:9\"\n",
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
    /// read as text, whatever their key: a choice's text as written, numbers
    /// in their shortest form, `true` and `false` as `on` and `off`; Ravana's
    /// own keys are not among them and still refuse what they do not know,
    /// and a table under `[game]` refuses the file.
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
        std::fs::write(&file, "[game]\ncolour = \"red\"\nwater = \"extreme\"\n").unwrap();
        let read = game_settings(&file).unwrap();
        assert_eq!(read.get("colour").map(String::as_str), Some("red"));
        assert_eq!(read.get("water").map(String::as_str), Some("extreme"));
        std::fs::write(&file, "").unwrap();
        assert!(game_settings(&file).unwrap().is_empty());
    }

    /// The monitor, its resolution and its refresh rate are Ravana's own
    /// keys of `[game]`, never among the game's settings, and the
    /// environment's beat the file's; a value either cannot read is an
    /// error, and a refresh of none reads as the desktop's.
    #[test]
    fn the_monitor_keys_are_ravanas() {
        let text = "[game]\nmonitor = \"Studio 27 (ABC1234#A1B2)\"\nresolution = \"1920x1080\"\n\
                    refresh = 60\nwater = \"high\"\n";
        let parsed = toml::from_str::<FileConfig>(text).unwrap();
        assert_eq!(
            super::game_settings_of(&parsed).keys().collect::<Vec<_>>(),
            ["water"]
        );
        let file = || Some((PathBuf::from("ravana.toml"), toml::from_str(text).unwrap()));
        let config = Config::resolve(&ConfigOverrides::default(), file(), local_app_data).unwrap();
        assert_eq!(
            config.monitor,
            Some(Wanted::Id(MonitorId::new(
                "Studio 27",
                "ABC1234",
                "A1B2",
                None,
                "",
                false
            )))
        );
        let size = |width, height| Some(Resolution { width, height });
        assert_eq!(config.resolution, size(1920, 1080));
        assert_eq!(config.refresh, Some(60));
        let environment = |key: &str| match key {
            "RAVANA_MONITOR" => Some(OsString::from("DISPLAY2")),
            "RAVANA_RESOLUTION" => Some(OsString::from("2560x1440")),
            "RAVANA_REFRESH" => Some(OsString::from("144")),
            other => local_app_data(other),
        };
        let config = Config::resolve(&ConfigOverrides::default(), file(), environment).unwrap();
        assert_eq!(
            config.monitor,
            Some(Wanted::Device(String::from(r"\\.\DISPLAY2")))
        );
        assert_eq!(config.resolution, size(2560, 1440));
        assert_eq!(config.refresh, Some(144));
        for (variable, value) in [
            ("RAVANA_RESOLUTION", "abc"),
            ("RAVANA_REFRESH", "0"),
            ("RAVANA_REFRESH", "fast"),
            ("RAVANA_MONITOR", "Studio 27"),
        ] {
            let wrong = |key: &str| {
                if key == variable {
                    Some(OsString::from(value))
                } else {
                    local_app_data(key)
                }
            };
            assert!(
                Config::resolve(&ConfigOverrides::default(), None, wrong).is_err(),
                "{variable}={value}"
            );
        }
        let autos = "[game]\nmonitor = \"auto\"\nresolution = \"auto\"\nrefresh = \"auto\"\n";
        let config = Config::resolve(
            &ConfigOverrides::default(),
            Some((PathBuf::from("ravana.toml"), toml::from_str(autos).unwrap())),
            local_app_data,
        )
        .unwrap();
        assert_eq!(
            (config.monitor, config.resolution, config.refresh),
            (Some(Wanted::Main), None, None)
        );
        let texts = "[game]\nrefresh = \"75\"\n";
        let config = Config::resolve(
            &ConfigOverrides::default(),
            Some((PathBuf::from("ravana.toml"), toml::from_str(texts).unwrap())),
            local_app_data,
        )
        .unwrap();
        assert_eq!(config.refresh, Some(75));
        let auto = |key: &str| match key {
            "RAVANA_RESOLUTION" | "RAVANA_REFRESH" => Some(OsString::from("auto")),
            other => local_app_data(other),
        };
        let config = Config::resolve(&ConfigOverrides::default(), file(), auto).unwrap();
        assert_eq!((config.resolution, config.refresh), (None, None));
        assert!(toml::from_str::<FileConfig>("[game]\nresolution = \"wide\"\n").is_err());
        assert!(toml::from_str::<FileConfig>("[game]\nrefresh = \"fast\"\n").is_err());
        assert!(toml::from_str::<FileConfig>("[game]\nmonitor = \"(\"\n").is_err());
        let none = "[game]\nrefresh = 0\n";
        let config = Config::resolve(
            &ConfigOverrides::default(),
            Some((PathBuf::from("ravana.toml"), toml::from_str(none).unwrap())),
            local_app_data,
        )
        .unwrap();
        assert_eq!(config.refresh, None);
    }

    /// A made-up monitor with the identity `id`, called `device` now.
    fn monitor(id: MonitorId, device: &str) -> Monitor {
        Monitor {
            id,
            device: String::from(device),
            adapter: 7,
            place: (0, 0),
            size: (1920, 1080),
            primary: device.ends_with('1'),
            refresh: (60, 1),
            modes: vec![Mode {
                width: 1920,
                height: 1080,
                hertz: 60,
            }],
            native: None,
            vrr: None,
        }
    }

    /// What `ravana.toml` keeps of each monitor, written into `[game]` as the
    /// launch screen writes it and read back, finds that monitor again: two
    /// of one model without serial numbers, two of one model with the same
    /// serial number, and the PC's own panel.
    #[test]
    fn saved_monitors_round_trip_through_the_toml_text() {
        let read = |name: &str, product: &str, serial: &str, connector: &str, built_in: bool| {
            MonitorId::new(name, product, serial, None, connector, built_in)
        };
        let sets = [
            vec![
                monitor(
                    read("Desk 24", "DEF5678", "", "3&ab&0&UID1", false),
                    r"\\.\DISPLAY1",
                ),
                monitor(
                    read("Desk 24", "DEF5678", "", "3&ab&0&UID2", false),
                    r"\\.\DISPLAY2",
                ),
            ],
            vec![
                monitor(
                    read("Twin 24", "DEF5678", "S1", "3&ab&0&UID1", false),
                    r"\\.\DISPLAY1",
                ),
                monitor(
                    read("Twin 24", "DEF5678", "S1", "3&ab&0&UID2", false),
                    r"\\.\DISPLAY2",
                ),
            ],
            vec![monitor(
                read("Panel 16", "XYZ0F00", "", "4&10a&0&UID4", true),
                r"\\.\DISPLAY1",
            )],
        ];
        for monitors in &sets {
            for monitor in monitors {
                let kept = monitor.kept(monitors).to_string();
                let text = format!("[game]\nmonitor = {}\n", quoted(&kept));
                let file = Some((PathBuf::from("ravana.toml"), toml::from_str(&text).unwrap()));
                let config =
                    Config::resolve(&ConfigOverrides::default(), file, local_app_data).unwrap();
                let wanted = config.monitor.unwrap();
                assert_eq!(wanted.to_string(), kept);
                assert_eq!(
                    resolve(&wanted, monitors).map(|found| found.device.as_str()),
                    Some(monitor.device.as_str()),
                    "{text}"
                );
            }
        }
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
            PathBuf::from("C:\\Users\\you\\AppData\\Local")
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

    /// Ray tracing counts as chosen in a settings file only where
    /// `[graphics]` sets it, `off` included, so the launcher's pick by the
    /// card never overrides a choice.
    #[test]
    fn ray_tracing_is_chosen_only_where_set() {
        assert!(ray_tracing_in("[graphics]\nray_tracing = 'off'\n"));
        assert!(ray_tracing_in("[graphics]\nray_tracing = 'hardware'\n"));
        assert!(!ray_tracing_in("[graphics]\nupscaling = 'auto'\n"));
        assert!(!ray_tracing_in("[game]\nray_tracing = 'off'\n"));
        assert!(!ray_tracing_in(""));
        assert!(!ray_tracing_in("not toml ["));
    }
}
