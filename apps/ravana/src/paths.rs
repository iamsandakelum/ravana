//! `ravana paths`: where Ravana reads the game and keeps its own files, as
//! a sheet. Ravana's folders fill its header, whole, as exact paths are its
//! job; the game and the settings file follow, each with how it was found
//! or where it was looked for.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use ravana_core::Config;
use ravana_core::panel::{self, Mark, Piece, Tone};
use ravana_core::sheet::{Row, Sheet};
use ravana_title::dump::{self, TITLE_ID};

use crate::words::FIX;

/// The folder of the built pipelines under the cache: the runtime's book of
/// the pipelines the game made, its play history and its pipeline library.
pub(crate) const PIPELINES: &str = "pipelines";

/// The names the cache's folders had in earlier builds, each with its name
/// now.
const RENAMED: [(&str, &str); 2] = [
    ("host-programs", ravana_programs::cache::FOLDER),
    ("host-pipelines", PIPELINES),
];

/// Where a settings file is looked for when none is named.
const LOOKED_FOR: &str = "none: looked for beside ravana.exe, in the current folder and in \
                          Ravana's home";

/// What `ravana paths` shows, read from the configuration and the disk.
#[derive(Debug, Clone)]
struct Facts {
    /// Ravana's folders, each with its label.
    folders: Vec<(&'static str, PathBuf)>,
    /// Where the game is.
    game: Game,
    /// The settings file read, if any.
    settings: Option<PathBuf>,
}

/// Where the game is, as its row tells it.
#[derive(Debug, Clone)]
enum Game {
    /// No folder holding it was found or named.
    Missing,
    /// A folder that does not hold it.
    Wrong {
        /// The folder.
        folder: PathBuf,
        /// Where it was found or named, in words.
        origin: String,
        /// Why it does not hold the game.
        why: String,
    },
    /// The game's folder.
    Found {
        /// The folder.
        folder: PathBuf,
        /// Where it was found or named, in words.
        origin: String,
    },
}

/// The sheet of `ravana paths` for `config`, the saves in the folder
/// `RAVANA_SAVES` names when it names one.
pub(crate) fn sheet(config: &Config) -> Sheet {
    layout(&facts(config, std::env::var_os("RAVANA_SAVES")))
}

/// Moves the cache's folders under `cache` from their earlier names to
/// their names now, with all they hold, so that nothing kept is made
/// again; a folder set aside to be deleted keeps its suffix, so the
/// translator still deletes it. A folder already under its name now is
/// never overwritten, and one held open by a game still running stays
/// where it is until the next start.
pub(crate) fn settle(cache: &Path) {
    let Ok(entries) = std::fs::read_dir(cache) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        for (earlier, now) in RENAMED {
            let Some(rest) = name.strip_prefix(earlier) else {
                continue;
            };
            let target = cache.join(format!("{now}{rest}"));
            if !target.exists() {
                let _ = std::fs::rename(entry.path(), target);
            }
        }
    }
}

/// What `config` says of Ravana's folders, the game and the settings file:
/// the game's saves under `saves` when it names a folder, else under the
/// data folder, the pipelines the runtime keeps for warms in the cache, and
/// the game's folder checked on the disk.
fn facts(config: &Config, saves: Option<OsString>) -> Facts {
    let data = config.data_dir();
    let saves = saves
        .filter(|folder| !folder.is_empty())
        .map_or_else(|| data.clone(), PathBuf::from)
        .join(TITLE_ID)
        .join("saves");
    Facts {
        folders: vec![
            ("home", config.home.clone()),
            ("cache", config.cache_dir()),
            ("data", data),
            ("saves", saves),
            ("pipelines", config.cache_dir().join(PIPELINES)),
            ("extras", crate::get::extras(config)),
            ("logs", config.logs_dir()),
        ],
        game: game(config),
        settings: config.source.clone(),
    }
}

/// Where the game of `config` is, and whether its folder holds it.
fn game(config: &Config) -> Game {
    let Some(folder) = config.game_dir.as_deref() else {
        return Game::Missing;
    };
    let origin = crate::locate::origin(config);
    match dump::check(folder) {
        Ok(_) => Game::Found {
            folder: folder.to_path_buf(),
            origin,
        },
        Err(why) => Game::Wrong {
            folder: folder.to_path_buf(),
            origin,
            why: why.to_string(),
        },
    }
}

/// The sheet `facts` make: Ravana's folders in the header, a block with
/// the game and the settings file, and a footer saying where Ravana writes.
fn layout(facts: &Facts) -> Sheet {
    let mut sheet = Sheet::new("paths");
    for (label, folder) in &facts.folders {
        sheet = sheet.label(label, vec![plain(shown(folder))]);
    }
    sheet
        .block(vec![
            game_row(&facts.game),
            settings_row(facts.settings.as_deref()),
        ])
        .footer(
            vec![plain("Ravana writes only under its home")],
            "--home or RAVANA_HOME moves it",
        )
}

/// `text`, plain.
fn plain(text: impl Into<String>) -> Piece {
    (Tone::Plain, text.into())
}

/// The quiet dot between facts on one line.
fn dot() -> Piece {
    (Tone::Quiet, String::from(" · "))
}

/// `path` whole, cleaned to one column a character.
fn shown(path: &Path) -> String {
    panel::clean(&path.display().to_string())
}

/// The game's row: its folder and where it was found, a failure with how
/// to show Ravana the game when none was found, or with why the folder
/// named does not hold it.
fn game_row(game: &Game) -> Row {
    match game {
        Game::Missing => Row::status(
            Mark::Failed,
            "game",
            vec![plain(format!("none found: {FIX}"))],
        ),
        Game::Wrong {
            folder,
            origin,
            why,
        } => Row::status(
            Mark::Failed,
            "game",
            vec![
                plain(shown(folder)),
                dot(),
                plain(origin.as_str()),
                dot(),
                plain(why.as_str()),
            ],
        ),
        Game::Found { folder, origin } => Row::status(
            Mark::Done,
            "game",
            vec![plain(shown(folder)), dot(), plain(origin.as_str())],
        ),
    }
}

/// The settings row: the file read, or where one was looked for.
fn settings_row(settings: Option<&Path>) -> Row {
    match settings {
        Some(file) => Row::status(Mark::Done, "settings", vec![plain(shown(file))]),
        None => Row::status(Mark::Info, "settings", vec![plain(LOOKED_FOR)]),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::ffi::OsString;
    use std::path::{Path, PathBuf};

    use ravana_core::config::GameFrom;
    use ravana_core::panel::{Mark, PLAIN, stray_glyphs};
    use ravana_core::sheet::Sheet;
    use ravana_core::{Config, Console, Output};

    use super::{Facts, Game, PIPELINES, facts, layout, settle};
    use crate::words::FIX;

    /// The README's home.
    const HOME: &str = r"C:\Users\you\AppData\Local\Ravana";

    /// The sheet of the reference PC: its game found beside ravana.exe and
    /// no settings file, 80 columns wide and without colour.
    const DRAWN: &str = "\
╭──────────────────────────────────────────────────────────────────────────────╮
│ RAVANA 0.4.0-beta4 · paths                                                   │
├──────────────────────────────────────────────────────────────────────────────┤
│ home      C:\\Users\\you\\AppData\\Local\\Ravana                                  │
│ cache     C:\\Users\\you\\AppData\\Local\\Ravana\\cache                            │
│ data      C:\\Users\\you\\AppData\\Local\\Ravana\\data                             │
│ saves     C:\\Users\\you\\AppData\\Local\\Ravana\\data\\7952987A\\saves              │
│ pipelines C:\\Users\\you\\AppData\\Local\\Ravana\\cache\\pipelines                  │
│ extras    C:\\Users\\you\\AppData\\Local\\Ravana\\data\\redist                      │
│ logs      C:\\Users\\you\\AppData\\Local\\Ravana\\logs                             │
├──────────────────────────────────────────────────────────────────────────────┤
│ √ game        D:\\Games\\MyDump · the folder ravana.exe is in                  │
│ » settings    none: looked for beside ravana.exe, in the current folder and  │
│               in Ravana's home                                               │
├──────────────────────────────────────────────────────────────────────────────┤
│ Ravana writes only under its home             --home or RAVANA_HOME moves it │
├──────────────────────────────────────────────────────────────────────────────┤
│ Released under GPL-3.0 license                      Made with ♥ in Sri Lanka │
╰──────────────────────────────────────────────────────────────────────────────╯";

    /// A configuration with its home at [`HOME`], the game folder `named`
    /// and the settings file `source`.
    fn config(named: Option<(&Path, GameFrom)>, source: Option<&Path>) -> Config {
        let (game_dir, game_from) = named
            .map(|(folder, from)| (folder.to_path_buf(), from))
            .unzip();
        Config {
            game_dir,
            game_from,
            home: PathBuf::from(HOME),
            source: source.map(Path::to_path_buf),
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

    /// The mark and the text of the row named `name` in the lines of
    /// `facts`'s sheet.
    fn row(facts: &Facts, name: &str) -> Option<(Mark, String)> {
        layout(facts).lines().iter().find_map(|line| {
            let mut glyphs = line.chars();
            let mark = match glyphs.next() {
                Some('√') => Mark::Done,
                Some('»') => Mark::Info,
                Some('×') => Mark::Failed,
                _ => return None,
            };
            let rest: String = glyphs.skip(1).collect();
            rest.starts_with(&format!("{name} "))
                .then(|| (mark, rest.chars().skip(12).collect()))
        })
    }

    /// The folders fill the header whole, the saves where `RAVANA_SAVES`
    /// names; the game found reads √ with where it was found, none found
    /// and a folder without the game read ×; the settings file read √ and
    /// none » with where it was looked for; the reference PC's sheet is
    /// drawn as the mockup has it.
    #[test]
    fn paths_sheet() {
        let missing = facts(&config(None, None), None);
        let lines = layout(&missing).lines();
        assert_eq!(lines[0], "RAVANA 0.4.0-beta4 · paths");
        assert_eq!(lines[2], format!("home      {HOME}"));
        assert!(lines.contains(&format!(r"saves     {HOME}\data\7952987A\saves")));
        assert!(lines.contains(&format!(r"pipelines {HOME}\cache\pipelines")));
        assert!(lines.contains(&format!(r"extras    {HOME}\data\redist")));
        assert_eq!(
            row(&missing, "game"),
            Some((Mark::Failed, format!("none found: {FIX}")))
        );
        assert_eq!(
            row(&missing, "settings").map(|(mark, _)| mark),
            Some(Mark::Info)
        );
        assert_eq!(
            lines.last().map(String::as_str),
            Some("Ravana writes only under its home  --home or RAVANA_HOME moves it")
        );
        let saves = facts(&config(None, None), Some(OsString::from(r"D:\Tests\saves")));
        assert!(
            layout(&saves)
                .lines()
                .contains(&String::from(r"saves     D:\Tests\saves\7952987A\saves"))
        );
        let empty = tempfile::tempdir().unwrap();
        let file = empty.path().join("ravana.toml");
        let wrong = facts(
            &config(Some((empty.path(), GameFrom::CommandLine)), Some(&file)),
            None,
        );
        assert_eq!(
            row(&wrong, "game"),
            Some((
                Mark::Failed,
                format!(
                    "{} · named by --game-dir · it has no MicrosoftGame.Config",
                    empty.path().display()
                )
            ))
        );
        assert_eq!(
            row(&wrong, "settings"),
            Some((Mark::Done, file.display().to_string()))
        );
        let mut found = missing.clone();
        found.game = Game::Found {
            folder: PathBuf::from(r"D:\Games\MyDump"),
            origin: String::from("the folder ravana.exe is in"),
        };
        assert_eq!(layout(&found).framed(81, &PLAIN).join("\n"), DRAWN);
        assert_eq!(stray_glyphs(include_str!("paths.rs")), Vec::<char>::new());
    }

    /// The paths' sheets with no game found and of the reference PC, for
    /// the guard over every view.
    pub(crate) fn samples() -> Vec<Sheet> {
        let missing = facts(&config(None, None), None);
        let mut found = missing.clone();
        found.game = Game::Found {
            folder: PathBuf::from(r"D:\Games\MyDump"),
            origin: String::from("the folder ravana.exe is in"),
        };
        vec![layout(&missing), layout(&found)]
    }

    /// The cache's folders move from their earlier names to their names now
    /// with what they hold, one set aside keeps its suffix, and a folder
    /// already under its name now is never overwritten.
    #[test]
    fn earlier_folders_move() {
        let cache = tempfile::tempdir().unwrap();
        let root = cache.path();
        std::fs::create_dir_all(root.join("host-programs").join("0a")).unwrap();
        std::fs::write(root.join("host-programs").join("translator.txt"), "kept").unwrap();
        std::fs::create_dir_all(root.join("host-programs.aside-7")).unwrap();
        std::fs::create_dir_all(root.join("host-pipelines")).unwrap();
        std::fs::create_dir_all(root.join(PIPELINES)).unwrap();
        std::fs::write(root.join(PIPELINES).join("book.bin"), "now").unwrap();
        std::fs::create_dir_all(root.join("images")).unwrap();
        settle(root);
        let shaders = root.join(ravana_programs::cache::FOLDER);
        assert_eq!(
            std::fs::read_to_string(shaders.join("translator.txt")).unwrap(),
            "kept"
        );
        assert!(shaders.join("0a").is_dir());
        assert!(root.join("shaders.aside-7").is_dir());
        assert!(!root.join("host-programs").exists());
        assert!(!root.join("host-programs.aside-7").exists());
        assert!(root.join("host-pipelines").is_dir());
        assert_eq!(
            std::fs::read_to_string(root.join(PIPELINES).join("book.bin")).unwrap(),
            "now"
        );
        assert!(root.join("images").is_dir());
        settle(&root.join("missing"));
    }
}
