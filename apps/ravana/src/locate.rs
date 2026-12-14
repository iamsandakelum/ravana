//! Where the game is. A folder named with `--game-dir` or `RAVANA_GAME_DIR`
//! comes first; then the folder ravana.exe is in and the current folder,
//! each only when it holds the game; then `[paths] game_dir` in
//! `ravana.toml`. A named folder that does not hold the game is an error
//! that says so, never a reason to look further.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use ravana_core::config::GameFrom;
use ravana_core::graphics::RayTracing;
use ravana_core::{Config, ConfigOverrides};
use ravana_title::dump;

use crate::words::FIX;

/// The places the game is looked for in when no folder is named on the
/// command line or in the environment.
#[derive(Debug)]
pub(crate) struct Places {
    /// ravana.exe's own path.
    pub(crate) program: Option<PathBuf>,
    /// The current folder.
    pub(crate) current: Option<PathBuf>,
}

impl Places {
    /// This process's: its executable's path and its current folder.
    pub(crate) fn here() -> Self {
        Self {
            program: std::env::current_exe().ok(),
            current: std::env::current_dir().ok(),
        }
    }

    /// The folders to look in, in order, with where each is; the current
    /// folder only once when it is ravana.exe's.
    fn folders(&self) -> Vec<(&Path, GameFrom)> {
        let program = self.program.as_deref().and_then(Path::parent);
        let current = self
            .current
            .as_deref()
            .filter(|folder| program != Some(*folder));
        program
            .map(|folder| (folder, GameFrom::Program))
            .into_iter()
            .chain(current.map(|folder| (folder, GameFrom::Current)))
            .collect()
    }
}

/// The configuration, with the game looked for in this process's
/// [`Places`], and its folders made absolute so that the processes Ravana
/// starts in the game folder read them as this one does. Under the
/// compatibility layer the settings of the D3D12-to-Vulkan layer and the
/// card's driver go into this process's environment first, before any
/// device is made ([`crate::layer_settings::settle`]).
///
/// # Errors
///
/// Returns an error when the configuration cannot be read or a folder
/// cannot be made absolute.
pub(crate) fn load(overrides: &ConfigOverrides) -> Result<Config> {
    let mut config = Config::load(overrides)?;
    let home = std::path::absolute(&config.home).unwrap_or_else(|_| config.home.clone());
    crate::layer_settings::settle(&home, config.game_dir.as_deref());
    if !ravana_core::config::console_chosen(overrides, config.source.as_deref()) {
        config.console = console_for(crate::pc::Pc::look().card_gigabytes());
    }
    if !ravana_core::config::ray_tracing_chosen(config.source.as_deref()) {
        config.graphics.ray_tracing = ray_tracing_for(ray_queries());
    }
    settle(&mut config, &Places::here());
    absolute(&mut config)?;
    Ok(config)
}

/// The console a PC whose card holds `gigabytes` of its own memory runs
/// when nothing chose one: Series S on a card of 8 GB or less, whose
/// memory the Series X profile overruns, else Series X; Series X when the
/// card is not known.
fn console_for(gigabytes: Option<u64>) -> ravana_core::Console {
    match gigabytes {
        Some(gigabytes) if gigabytes <= 8 => ravana_core::Console::SeriesS,
        _ => ravana_core::Console::SeriesX,
    }
}

/// The DXR tier, as Direct3D numbers it, from which a card answers the ray
/// queries the game's rays on the RT cores are traced with.
const RAY_QUERIES: i32 = 11;

/// Whether the card the game runs on answers ray queries (DXR 1.1): a
/// device made on it and asked; false where none can be made.
fn ray_queries() -> bool {
    ravana_d3d::Gpu::new().is_ok_and(|gpu| {
        ravana_d3d::probe::device_capabilities(gpu.device()).raytracing_tier >= RAY_QUERIES
    })
}

/// The ray tracing a PC runs when nothing chose one: on the RT cores
/// through DXR where its card answers ray queries, the game's own light,
/// else off.
const fn ray_tracing_for(queries: bool) -> RayTracing {
    if queries {
        RayTracing::Hardware
    } else {
        RayTracing::Off
    }
}

/// Puts into `config` the first of the `places` folders that holds the
/// game, unless a folder is named on the command line or in the
/// environment; one named in the configuration file comes after them.
pub(crate) fn settle(config: &mut Config, places: &Places) {
    if matches!(
        config.game_from,
        Some(GameFrom::CommandLine | GameFrom::Environment)
    ) {
        return;
    }
    let found = places
        .folders()
        .into_iter()
        .find(|(folder, _)| dump::check(folder).is_ok());
    if let Some((folder, from)) = found {
        config.game_dir = Some(folder.to_path_buf());
        config.game_from = Some(from);
    }
}

/// Makes the game folder and Ravana's home of `config` absolute, against the
/// current folder.
///
/// # Errors
///
/// Returns an error when the current folder cannot be read.
fn absolute(config: &mut Config) -> Result<()> {
    let made = |path: &Path| {
        std::path::absolute(path).with_context(|| format!("finding {}", path.display()))
    };
    config.game_dir = config.game_dir.as_deref().map(made).transpose()?;
    config.home = made(&config.home)?;
    Ok(())
}

/// The game folder of `config`, checked to hold the game, for a command
/// that needs it.
///
/// # Errors
///
/// Returns an error saying how to show Ravana the game when none was
/// found, or why the folder named does not hold it.
pub(crate) fn game_dir(config: &Config) -> Result<&Path> {
    let Some(folder) = config.game_dir.as_deref() else {
        bail!(missing(&Places::here()));
    };
    if let Err(why) = dump::check(folder) {
        bail!(
            "{}, {}, does not hold the game: {why}",
            folder.display(),
            origin(config)
        );
    }
    Ok(folder)
}

/// Why no game was found in `places`, and how to show Ravana the game, in
/// one phrase: each folder looked in, where it is and why it does not hold
/// the game, then [`FIX`].
fn missing(places: &Places) -> String {
    let mut text = String::from("no game found: ");
    for (folder, from) in places.folders() {
        if let Err(why) = dump::check(folder) {
            let why = why.to_string();
            let why = why.strip_prefix("it ").unwrap_or(&why);
            let _ = write!(text, "{}, {from}, {why} · ", folder.display());
        }
    }
    text.push_str(FIX);
    text
}

/// Where the game folder of `config` came from, in words.
pub(crate) fn origin(config: &Config) -> String {
    config
        .game_from
        .as_ref()
        .map_or_else(|| String::from("named nowhere"), ToString::to_string)
}

/// The game folder of `config` and where it came from, two facts as the
/// sheet before a run's lines shows them.
pub(crate) fn shown(config: &Config) -> String {
    config.game_dir.as_deref().map_or_else(
        || String::from("none found"),
        |folder| format!("{} · {}", folder.display(), origin(config)),
    )
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use ravana_core::config::GameFrom;
    use ravana_core::graphics::RayTracing;
    use ravana_core::{Config, Console, CoreError, Output};
    use ravana_title::dump::TITLE_ID;
    use ravana_title::manifest::FILE_NAME;

    use super::{FIX, Places, absolute, game_dir, missing, origin, settle, shown};

    /// Makes `folder` hold a minimal game: a manifest and an empty
    /// executable.
    fn hold_game(folder: &Path) {
        let manifest = format!(
            "<Game><Identity Name=\"T\" Version=\"1.0.0.0\" /><TitleId>{TITLE_ID}</TitleId>\
             <Executable Name=\"game.exe\" /></Game>"
        );
        std::fs::write(folder.join(FILE_NAME), manifest).unwrap();
        std::fs::write(folder.join("game.exe"), b"").unwrap();
    }

    /// A configuration naming `named` as the game folder, its home in
    /// `home`.
    fn config(named: Option<(&Path, GameFrom)>, home: &Path) -> Config {
        let (game_dir, game_from) = named
            .map(|(folder, from)| (folder.to_path_buf(), from))
            .unzip();
        Config {
            game_dir,
            game_from,
            home: home.to_path_buf(),
            source: None,
            console: Console::default(),
            output: Output::default(),
            hud: ravana_core::output::Hud::default(),
            graphics: ravana_core::graphics::Graphics::default(),
            display: ravana_core::display::DisplayMode::default(),
            monitor: None,
            resolution: None,
            refresh: None,
            frame_rate: ravana_core::display::FrameRate::default(),
            vrr: ravana_core::display::Vrr::default(),
            warm: true,
        }
    }

    /// Places with ravana.exe in `program` and `current` as the current
    /// folder.
    fn places(program: &Path, current: &Path) -> Places {
        Places {
            program: Some(program.join("ravana.exe")),
            current: Some(current.to_path_buf()),
        }
    }

    /// With nothing named, the game in ravana.exe's folder is found, and
    /// said to be found there.
    #[test]
    fn found_beside_the_program() {
        let game = tempfile::tempdir().unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        hold_game(game.path());
        let mut found = config(None, elsewhere.path());
        settle(&mut found, &places(game.path(), elsewhere.path()));
        assert_eq!(found.game_dir.as_deref(), Some(game.path()));
        assert_eq!(found.game_from, Some(GameFrom::Program));
        assert_eq!(game_dir(&found).unwrap(), game.path());
        assert!(shown(&found).ends_with(" · the folder ravana.exe is in"));
    }

    /// The current folder counts after ravana.exe's, and only when it
    /// holds the game.
    #[test]
    fn found_in_the_current_folder() {
        let game = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let tools = tempfile::tempdir().unwrap();
        hold_game(game.path());
        hold_game(other.path());
        let mut found = config(None, tools.path());
        settle(&mut found, &places(tools.path(), game.path()));
        assert_eq!(found.game_dir.as_deref(), Some(game.path()));
        assert_eq!(found.game_from, Some(GameFrom::Current));
        let mut both = config(None, tools.path());
        settle(&mut both, &places(other.path(), game.path()));
        assert_eq!(both.game_dir.as_deref(), Some(other.path()));
        assert_eq!(both.game_from, Some(GameFrom::Program));
        let mut none = config(None, tools.path());
        settle(&mut none, &places(tools.path(), tools.path()));
        assert_eq!((none.game_dir, none.game_from), (None, None));
    }

    /// A folder named on the command line or in the environment comes
    /// first, and when it does not hold the game that is the error: the
    /// game beside ravana.exe is not taken instead.
    #[test]
    fn named_folders_come_first() {
        let game = tempfile::tempdir().unwrap();
        let wrong = tempfile::tempdir().unwrap();
        hold_game(game.path());
        for from in [GameFrom::CommandLine, GameFrom::Environment] {
            let mut named = config(Some((wrong.path(), from.clone())), game.path());
            settle(&mut named, &places(game.path(), game.path()));
            assert_eq!(named.game_dir.as_deref(), Some(wrong.path()));
            assert_eq!(named.game_from, Some(from.clone()));
            let error = game_dir(&named).unwrap_err().to_string();
            assert!(error.contains(&format!("{from}, does not hold the game")));
            assert!(error.ends_with(&format!("it has no {FILE_NAME}")));
            assert_eq!(origin(&named), from.to_string());
        }
    }

    /// The game beside ravana.exe comes before the configuration file's
    /// folder, which is kept when neither place holds the game.
    #[test]
    fn the_file_comes_last() {
        let game = tempfile::tempdir().unwrap();
        let listed = tempfile::tempdir().unwrap();
        let tools = tempfile::tempdir().unwrap();
        hold_game(game.path());
        hold_game(listed.path());
        let file = GameFrom::File(PathBuf::from("ravana.toml"));
        let mut beside = config(Some((listed.path(), file.clone())), tools.path());
        settle(&mut beside, &places(game.path(), tools.path()));
        assert_eq!(beside.game_dir.as_deref(), Some(game.path()));
        assert_eq!(beside.game_from, Some(GameFrom::Program));
        let mut kept = config(Some((listed.path(), file.clone())), tools.path());
        settle(&mut kept, &places(tools.path(), tools.path()));
        assert_eq!(kept.game_dir.as_deref(), Some(listed.path()));
        assert_eq!(kept.game_from, Some(file));
        assert!(shown(&kept).ends_with(" · named in ravana.toml"));
    }

    /// With no game anywhere, the error names each place looked in and says
    /// how to show Ravana the game, in one phrase.
    #[test]
    fn nothing_found_says_how_to_fix_it() {
        let tools = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let text = missing(&places(tools.path(), home.path()));
        assert!(text.starts_with(&format!(
            "no game found: {}, the folder ravana.exe is in, has no {FILE_NAME} · ",
            tools.path().display()
        )));
        assert!(text.contains(&format!(
            " · {}, the current folder, has no {FILE_NAME} · ",
            home.path().display()
        )));
        assert!(text.ends_with(&format!(" · {FIX}")));
        assert!(!text.contains('\n'));
        let once = missing(&places(tools.path(), tools.path()));
        assert_eq!(once.matches("the current folder").count(), 0);
        assert_eq!(
            missing(&Places {
                program: None,
                current: None
            }),
            format!("no game found: {FIX}")
        );
        assert_eq!(shown(&config(None, home.path())), "none found");
    }

    /// The write guard refuses the folder found beside ravana.exe exactly as
    /// it refuses a named one: nothing of Ravana's is made in it, and a
    /// home inside it is refused too.
    #[test]
    fn the_guard_refuses_the_found_folder() {
        let game = tempfile::tempdir().unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        hold_game(game.path());
        let mut found = config(None, &game.path().join("Ravana"));
        settle(&mut found, &places(game.path(), game.path()));
        assert_eq!(found.game_from, Some(GameFrom::Program));
        for refused in [
            found.cache_dir(),
            found.logs_dir(),
            game.path().to_path_buf(),
        ] {
            assert!(matches!(
                found.create_dir(&refused),
                Err(CoreError::InsideGameDirectory { .. })
            ));
        }
        assert!(!game.path().join("Ravana").exists());
        let named = config(Some((game.path(), GameFrom::CommandLine)), elsewhere.path());
        for each in [&found, &named] {
            assert!(
                ravana_core::guard::ensure_writable(
                    &game.path().join("data"),
                    each.game_dir.as_deref()
                )
                .is_err()
            );
        }
        assert!(found.create_dir(&elsewhere.path().join("cache")).is_ok());
    }

    /// Relative folders are made absolute, so the game, which starts in its
    /// own folder, reads them as the launcher does.
    #[test]
    fn folders_are_made_absolute() {
        let mut relative = config(
            Some((Path::new("dump"), GameFrom::CommandLine)),
            Path::new("home"),
        );
        absolute(&mut relative).unwrap();
        let current = std::env::current_dir().unwrap();
        assert_eq!(relative.game_dir, Some(current.join("dump")));
        assert_eq!(relative.home, current.join("home"));
    }

    /// A card of 8 GB or less runs Series S when nothing chose a console;
    /// a larger or unknown one Series X.
    #[test]
    fn small_cards_run_series_s() {
        assert_eq!(super::console_for(Some(4)), Console::SeriesS);
        assert_eq!(super::console_for(Some(8)), Console::SeriesS);
        assert_eq!(super::console_for(Some(12)), Console::SeriesX);
        assert_eq!(super::console_for(None), Console::SeriesX);
    }

    /// A card that answers ray queries traces the game's rays on its RT
    /// cores when nothing chose ray tracing; one that does not runs it off.
    #[test]
    fn ray_query_cards_trace_on_the_rt_cores() {
        assert_eq!(super::ray_tracing_for(true), RayTracing::Hardware);
        assert_eq!(super::ray_tracing_for(false), RayTracing::Off);
    }
}
