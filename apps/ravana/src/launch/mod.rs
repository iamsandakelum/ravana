//! The launch screen: what `ravana` shows before the game starts when it
//! has a console of its own, as a double click gives it. It reads like
//! Ravana's other views, as a dashboard: the facts of this PC and the game
//! in a band on top, the settings as a table on the left, the one chosen on
//! the right with every choice and what Enter will do, the keys at the
//! foot. Enter starts the game at once with the settings shown:
//! those of the last start, or the ones chosen for this PC the first time.
//! Each change is written to `ravana.toml` as it is made. Under the
//! settings, a row for each download `ravana get` fetches says whether its
//! files are here; Enter on one that is not fetches it on `ravana get`'s
//! panel, which gives the console back to the screen once it ends, the
//! news saying what was kept or why nothing was. The saves page backs the
//! game's saves up and brings backups back; the log page lists the logs of
//! the game's last starts with their warnings and errors, and opens them.
//!
//! In a shell or a script that shares its console, on a console that cannot
//! show it, or with input from elsewhere, the game starts at once, as
//! `ravana run` starts it.

mod logs;
pub(crate) mod model;
mod plan;
mod render;
mod saves;

use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, SystemTime};

use anyhow::Result;
use ravana_core::Config;
use ravana_core::choices::{Handed, Setting, State};
use ravana_core::panel::{Mark, Redraw, Surface, Tone};
use ravana_core::settings::{self, Change};
use ravana_formats::bcpack::{TABLES_BYTES, TABLES_SHA256};
use ravana_sys::clock::Local;
use ravana_sys::console::Stream;
use ravana_sys::keys::{Key, Keys};
use ravana_title::{dump, identity};

use crate::get::Extra;
use crate::pc::Pc;
use crate::tables::Found;
use logs::Logs;
use model::{Here, Row};
use saves::{Places, Shelf};

/// How long the screen waits for a key before it looks for news.
const TICK: Duration = Duration::from_millis(100);

/// Backups the saves page offers to bring back, newest first, at most.
const BACKUPS_SHOWN: usize = 5;

/// What the screen says of a setting this build cannot honour yet when
/// asked to change it.
const KEPT: &str = "Not in this build yet: the setting stays as ravana.toml holds it.";

/// What the screen says of a setting that takes effect only with ray tracing
/// off when asked to change it with ray tracing on.
const RAYS_KEPT: &str = "Only with ray tracing off: the setting stays as ravana.toml holds it, and the game's rays light dark areas.";

/// What the screen says of the refresh rate when asked to change it while
/// the game goes in a window.
const FULL_SCREEN_KEPT: &str = "Only in full screen: the refresh rate stays as ravana.toml holds it, and a window keeps the desktop's.";

/// The work of fetching a download into Ravana's extras as the screen asks
/// it: what was kept, in words, or why nothing was.
type Fetch = fn(&Config, Extra) -> Result<String>;

/// The page the screen shows; Tab goes round them in this order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Page {
    /// Ravana's own settings.
    Settings,
    /// The game's own settings.
    Game,
    /// The game's saves and their backups.
    Saves,
    /// The logs of the game's last starts.
    Log,
}

/// Something the saves page does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action {
    /// Back the saves up now.
    BackUp,
    /// Bring back the backup at this place in the list.
    BringBack(usize),
    /// Open the saves' folder.
    Open,
}

/// Something the log page opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Opening {
    /// The log at this place in the list, in Notepad.
    Log(usize),
    /// The logs folder, in File Explorer.
    Folder,
}

/// The game, as the screen finds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Game {
    /// Its folder, as views show it.
    pub(crate) folder: String,
    /// Its id in eight upper-case hexadecimal digits, which names its
    /// folders among the saves.
    pub(crate) title: String,
}

/// The game's build, as the screen reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Build {
    /// Being read.
    Reading,
    /// Read: in words, and whether Ravana knows it.
    Read {
        /// The build as views show it.
        words: String,
        /// Whether Ravana knows it.
        known: bool,
    },
    /// Not read: there is no game, or its executable could not be read.
    Unread,
}

impl Build {
    /// Whether Ravana knows the build: taken as known until it is read.
    const fn known(&self) -> bool {
        !matches!(self, Self::Read { known: false, .. })
    }
}

/// The screen's state.
#[derive(Debug)]
pub(crate) struct Screen {
    /// The settings as they are now.
    pub(crate) config: Config,
    /// This PC.
    pub(crate) pc: Pc,
    /// The game, once found.
    pub(crate) game: Option<Game>,
    /// The game's build.
    pub(crate) build: Build,
    /// The game's saves and their backups.
    pub(crate) shelf: Shelf,
    /// The logs of the game's last starts, read as the screen opens and
    /// again when the log page opens, counted on a thread of their own.
    pub(crate) logs: Logs,
    /// The downloads whose files are here, read as the screen opens and
    /// after each fetch.
    pub(crate) kept: Vec<Extra>,
    /// The page shown.
    pub(crate) page: Page,
    /// The setting chosen on the settings page.
    pub(crate) row: usize,
    /// The game's own settings, grouped as the game settings page lists
    /// them.
    pub(crate) offered: Vec<Handed>,
    /// The values the settings file holds for the game's own settings, by
    /// key, read as the screen opens and kept as they are changed.
    pub(crate) game_values: BTreeMap<String, String>,
    /// The game's own setting chosen on the game settings page.
    pub(crate) game_row: usize,
    /// The action chosen on the saves page.
    pub(crate) action: usize,
    /// What is chosen on the log page.
    pub(crate) opening: usize,
    /// The backup waiting for a second Enter to be brought back.
    pub(crate) armed: Option<usize>,
    /// The outcome of the last thing done, shown in place of the text
    /// about the row chosen until the next key.
    pub(crate) news: Option<(Tone, String)>,
    /// Today on the PC's clock, for saying when.
    pub(crate) today: Option<Local>,
    /// The settings file changes go to; `None` when Ravana may not write
    /// the one it read, so changes last for this start alone.
    file: Option<PathBuf>,
    /// Whether the BCPack tables are imported and checked, read as the
    /// screen opens and after each look for them.
    pub(crate) tables: bool,
    /// The D3D12 SDK version of this Windows' own runtime, read as the
    /// screen opens; none where it does not read.
    pub(crate) windows_d3d12: Option<u32>,
    /// Whether ray tracing on the RT cores has had its pipelines built in
    /// this home, read as the screen opens.
    pub(crate) rt_cores_warmed: bool,
}

impl Screen {
    /// What the settings are read against.
    pub(crate) fn here(&self) -> Here<'_> {
        Here {
            pc: &self.pc,
            known: self.build.known(),
            kept: &self.kept,
            tables: self.tables,
            windows_d3d12: self.windows_d3d12,
        }
    }

    /// Whether Enter on the settings page looks for the BCPack tables: their
    /// row is chosen and they are not here.
    pub(crate) fn imports(&self) -> bool {
        self.imports_at(self.row)
    }

    /// Whether Enter on the settings page would look for the BCPack tables
    /// with its row `row` chosen.
    pub(crate) fn imports_at(&self, row: usize) -> bool {
        Row::ALL.get(row) == Some(&Row::Tables) && !self.tables
    }

    /// The download Enter fetches on the settings page: the one chosen,
    /// when its files are not here.
    pub(crate) fn fetches(&self) -> Option<Extra> {
        self.fetches_at(self.row)
    }

    /// The download Enter would fetch on the settings page with its row
    /// `row` chosen, when its files are not here.
    pub(crate) fn fetches_at(&self, row: usize) -> Option<Extra> {
        match Row::ALL.get(row) {
            Some(&Row::Get(extra)) if !self.kept.contains(&extra) => Some(extra),
            _ => None,
        }
    }

    /// The download D fetches on the settings page: DLSS's files on an
    /// NVIDIA RTX card and AMD FSR's on an AMD card, the upscaler Ravana's
    /// choice takes there, when they are not here.
    pub(crate) fn missing_upscaler(&self) -> Option<Extra> {
        let extra = if self.pc.rtx() {
            Extra::Dlss
        } else if self.pc.amd() {
            Extra::Fsr
        } else {
            return None;
        };
        (!self.kept.contains(&extra)).then_some(extra)
    }

    /// What the saves page offers, top to bottom.
    pub(crate) fn actions(&self) -> Vec<Action> {
        std::iter::once(Action::BackUp)
            .chain((0..self.shelf.copies.len().min(BACKUPS_SHOWN)).map(Action::BringBack))
            .chain(std::iter::once(Action::Open))
            .collect()
    }

    /// What the log page offers, top to bottom: each log listed, then the
    /// logs folder.
    pub(crate) fn openings(&self) -> Vec<Opening> {
        (0..self.logs.listed.len())
            .map(Opening::Log)
            .chain(std::iter::once(Opening::Folder))
            .collect()
    }

    /// Writes `changes`, made already to the settings shown, to the file,
    /// which is then the settings file read once it is on the disk, the
    /// game's own settings it would hold checked first; on failure the
    /// settings go back to `before` and the news says why. Without a file
    /// Ravana may write, they last for this start and the news says so.
    fn write(&mut self, changes: &[Change], before: Config) {
        if changes.is_empty() {
            return;
        }
        match self.save(changes) {
            Written::Saved => {}
            Written::Unwritable(read) => {
                self.news = Some((
                    Tone::Warning,
                    format!(
                        "Kept for this start only: Ravana does not write {read}, the settings file it read."
                    ),
                ));
            }
            Written::Refused(why) => {
                self.config = before;
                self.news = Some((Tone::Failed, format!("Not saved: {why}")));
            }
        }
    }

    /// Writes `changes` to the settings file, the game's own settings it
    /// would hold checked first; the file is then the settings file read.
    fn save(&mut self, changes: &[Change]) -> Written {
        let Some(file) = &self.file else {
            return Written::Unwritable(
                self.config
                    .source
                    .as_deref()
                    .map_or_else(String::new, crate::words::shown_path),
            );
        };
        let game_dir = self.config.game_dir.as_deref();
        match settings::save_checked(file, changes, game_dir, |game| {
            ravana_title::hooks::check_settings(game)
        }) {
            Ok(()) => {
                if file.is_file() {
                    self.config.source.get_or_insert_with(|| file.clone());
                }
                Written::Saved
            }
            Err(error) => Written::Refused(error.to_string()),
        }
    }

    /// Leaves the game's own `setting` at `state` and writes it, its key
    /// out of the file for the game's own value or the console's; the
    /// game reads the file at its start, so a change the file cannot take
    /// is not kept, and the news says why.
    fn write_game(&mut self, setting: &Handed, state: State) {
        match self.save(&[setting.writes(state)]) {
            Written::Saved => match state {
                State::Set(value) if Some(value) != setting.console => {
                    self.game_values
                        .insert(setting.key.to_owned(), value.to_owned());
                }
                State::Set(_) | State::Own => {
                    self.game_values.remove(setting.key);
                }
            },
            Written::Unwritable(read) => {
                self.news = Some((
                    Tone::Warning,
                    format!(
                        "Not kept: Ravana does not write {read}, the settings file it read, and the game takes its settings from it."
                    ),
                ));
            }
            Written::Refused(why) => self.news = Some((Tone::Failed, format!("Not saved: {why}"))),
        }
    }

    /// Takes every game setting the file holds out of it, so the game
    /// keeps all its own values; the news says what came of it.
    fn reset_game(&mut self) {
        let changes: Vec<Change> = self
            .offered
            .iter()
            .filter(|setting| self.game_values.contains_key(setting.key))
            .map(|setting| setting.writes(State::Own))
            .collect();
        if changes.is_empty() {
            self.news = Some((
                Tone::Plain,
                String::from("The game already keeps all its own settings."),
            ));
            return;
        }
        self.news = Some(match self.save(&changes) {
            Written::Saved => {
                self.game_values.clear();
                (
                    Tone::Done,
                    String::from("The game's own settings are all back to its own values."),
                )
            }
            Written::Unwritable(read) => (
                Tone::Warning,
                format!("Not kept: Ravana does not write {read}, the settings file it read."),
            ),
            Written::Refused(why) => (Tone::Failed, format!("Not saved: {why}")),
        });
    }

    /// Reads the game's saves and backups again.
    fn read_shelf(&mut self) {
        self.shelf = Shelf::read(self.shelf.places.clone());
    }

    /// Lists the logs of the game's last starts again, the first chosen.
    fn read_logs(&mut self) {
        self.logs = Logs::read(&self.config.logs_dir());
        self.opening = 0;
    }
}

/// What came of writing changes to the settings file.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Written {
    /// The file holds them.
    Saved,
    /// Ravana may not write the file it read, named here as views show it.
    Unwritable(String),
    /// The file would not read back, or the game's settings it would hold
    /// do not stand, for this reason; nothing was written.
    Refused(String),
}

/// What a key asks of the screen's loop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Next {
    /// Stay on the screen.
    Stay,
    /// Fetch a download, then come back.
    Fetch(Extra),
    /// Look for the BCPack tables and import them, downloading them when
    /// none is found, then come back.
    Import,
    /// Start the game.
    Play,
    /// Leave without starting it.
    Quit,
}

/// Whether `ravana` shows the launch screen: given no command (`bare`), on
/// a console a person is at (`console`: one of its own, as a double click
/// starts it, or a shell's window they type in), and not asked for lines
/// (`plain`). Otherwise, and for `ravana run`, the game starts at once.
pub(crate) const fn wanted(bare: bool, plain: bool, console: bool) -> bool {
    bare && console && !plain
}

/// Shows the launch screen on Ravana's own console and starts the game
/// when asked, after backing its saves up when they changed and stopping
/// the log page's count; on a console that cannot show it, starts the game
/// at once.
///
/// # Errors
///
/// Returns an error when the game cannot be prepared or started.
pub(crate) fn run(config: &Config) -> Result<ExitCode> {
    let surface = crate::terminal::surface(Stream::Error, false);
    let keys = if matches!(surface, Surface::Console { .. }) {
        Keys::open()
    } else {
        None
    };
    let Some(keys) = keys else {
        return start(config);
    };
    let (mut screen, build) = open(config);
    crate::terminal::guard_cursor();
    let next = show(&mut screen, &keys, &surface, &build);
    drop(keys);
    if next == Next::Quit {
        return Ok(ExitCode::SUCCESS);
    }
    screen.logs = Logs::default();
    if let Err(error) = screen.shelf.before_start(screen.config.game_dir.as_deref()) {
        crate::terminal::note(
            Mark::Warning,
            &format!("the saves were not backed up before this start: {error:#}"),
            false,
        );
    }
    start(&screen.config)
}

/// Starts the game as a start from the screen does, with the settings of
/// `config`, on Ravana's own console, pipelines built before play unless
/// they are turned off.
///
/// # Errors
///
/// Returns an error when the game cannot be prepared or started.
fn start(config: &Config) -> Result<ExitCode> {
    crate::run::run(
        config,
        crate::run::Options {
            warm: config.warm,
            verbose: false,
            plain: false,
        },
        true,
    )
}

/// The screen for `config`, the game found, its saves and the downloads
/// here read, the BCPack tables put in place as a start would put them,
/// from the copy this program carries or a file left where a download
/// lands, its first setting this build honours chosen; and where the
/// game's build comes once read.
fn open(config: &Config) -> (Screen, Receiver<Build>) {
    let found = find_game(config);
    let switch = std::env::var_os("RAVANA_SAVES");
    let shelf = found.as_ref().map_or_else(Shelf::default, |(game, _)| {
        Shelf::read(Places::of(
            &config.data_dir(),
            switch.as_deref(),
            &game.title,
        ))
    });
    let (build, read) = match &found {
        Some((_, executable)) => (Build::Reading, read_build(executable.clone())),
        None => (Build::Unread, mpsc::channel().1),
    };
    let tables = crate::tables::ensure(config) != Found::Missing;
    let screen = Screen {
        config: config.clone(),
        pc: Pc::look().with_routes(&config.cache_dir()),
        game: found.map(|(game, _)| game),
        build,
        shelf,
        logs: Logs::read(&config.logs_dir()),
        kept: crate::get::kept(config),
        tables,
        windows_d3d12: crate::get::windows_d3d12(),
        rt_cores_warmed: crate::warm::rt_cores_warmed(config),
        page: Page::Settings,
        row: opening_row(tables),
        offered: model::game_settings(),
        game_values: game_values(config),
        game_row: 0,
        action: 0,
        opening: 0,
        armed: None,
        news: None,
        today: ravana_sys::clock::local(SystemTime::now()),
        file: settings::file_for(config),
    };
    (screen, read)
}

/// The values the settings file `config` was read from holds for the
/// game's own settings, by key; none without a file, or when it cannot be
/// read.
fn game_values(config: &Config) -> BTreeMap<String, String> {
    config
        .source
        .as_deref()
        .and_then(|file| ravana_core::config::game_settings(file).ok())
        .unwrap_or_default()
}

/// The first setting a start honours.
fn first_row() -> usize {
    Row::ALL.iter().position(|row| row.honoured()).unwrap_or(0)
}

/// The row the screen opens on: the BCPack tables' while they are not here,
/// `tables` false, as a start needs them, so the screen shows what is
/// missing and Enter imports it; else the first setting a start honours.
fn opening_row(tables: bool) -> usize {
    Row::ALL
        .iter()
        .position(|row| *row == Row::Tables)
        .filter(|_| !tables)
        .unwrap_or_else(first_row)
}

/// The game `config` names or finds: its folder and id, and its
/// executable; `None` when no folder holding it is found.
fn find_game(config: &Config) -> Option<(Game, PathBuf)> {
    let folder = crate::locate::game_dir(config).ok()?;
    let manifest = dump::check(folder).ok()?;
    let id = u32::from_str_radix(manifest.title_id.trim(), 16).ok()?;
    Some((
        Game {
            folder: crate::words::shown_path(folder),
            title: format!("{id:08X}"),
        },
        folder.join(&manifest.executable),
    ))
}

/// Reads the build of the game's `executable` by its hash on a thread of
/// its own; the build comes on the channel returned.
fn read_build(executable: PathBuf) -> Receiver<Build> {
    let (send, receive) = mpsc::channel();
    let _ = std::thread::Builder::new()
        .name(String::from("ravana build lookup"))
        .spawn(move || {
            let build = identity::hash_file(&executable).map_or(Build::Unread, |hash| {
                match identity::identify(&hash) {
                    Some(known) => Build::Read {
                        words: crate::words::build(&format!("{} {}", known.label, known.version)),
                        known: true,
                    },
                    None => Build::Read {
                        words: String::from("unknown build"),
                        known: false,
                    },
                }
            });
            let _ = send.send(build);
        });
    receive
}

/// Draws `screen` on `surface` whenever it changes, and answers the keys
/// read from `keys`, until one starts the game or leaves; the build comes
/// on `build` once read, and the logs' counts as they are made. The frame
/// is erased before the answer is given. A download asked for is fetched
/// where the frame was, on its own panel, and the screen is drawn there
/// again once it ends, the keys pressed meanwhile thrown away.
fn show(screen: &mut Screen, keys: &Keys, surface: &Surface, build: &Receiver<Build>) -> Next {
    let mut redraw = Redraw::default();
    let mut drawn: Vec<String> = Vec::new();
    let mut console = std::io::stderr();
    let _ = console.write_all(b"\x1b[?25l");
    let next = loop {
        if screen.build == Build::Reading
            && let Ok(read) = build.try_recv()
        {
            screen.build = read;
        }
        screen.logs.update();
        screen.today = ravana_sys::clock::local(SystemTime::now());
        let (columns, rows) = surface.size().map_or((80, 30), |(columns, rows)| {
            (usize::from(columns).max(1), usize::from(rows))
        });
        let glyphs = surface.glyphs();
        let lines: Vec<String> = render::render(screen, columns, rows, surface.palette())
            .iter()
            .map(|line| glyphs.draw(line))
            .collect();
        if lines != drawn {
            let _ = console.write_all(redraw.frame(&[], &lines, columns).as_bytes());
            drawn = lines;
        }
        let Some(key) = keys.next(TICK) else {
            continue;
        };
        if key == Key::Resized {
            let _ = console.write_all(b"\x1b[H\x1b[2J");
            redraw = Redraw::default();
            drawn.clear();
        }
        match answer(screen, key) {
            Next::Stay => {}
            Next::Import => {
                let _ = console.write_all(redraw.clear(columns).as_bytes());
                looked(
                    screen,
                    &crate::tables::places(),
                    crate::tables::carried(),
                    crate::get::fetch_tables,
                );
                while keys.next(Duration::ZERO).is_some() {}
                let _ = console.write_all(b"\x1b[?25l");
                drawn.clear();
            }
            Next::Play
                if !may_start(screen, &crate::tables::places(), crate::tables::carried()) => {}
            Next::Fetch(extra) => {
                let _ = console.write_all(redraw.clear(columns).as_bytes());
                fetched(screen, extra, crate::get::fetch);
                while keys.next(Duration::ZERO).is_some() {}
                let _ = console.write_all(b"\x1b[?25l");
                drawn.clear();
            }
            next => {
                let _ = console.write_all(redraw.clear(columns).as_bytes());
                break next;
            }
        }
    };
    let _ = console.write_all(b"\x1b[?25h");
    next
}

/// Fetches `extra` with `fetch`, as Enter on its row asks, and reads again
/// which downloads are here; the news says what was kept, or why the
/// download stopped.
fn fetched(screen: &mut Screen, extra: Extra, fetch: Fetch) {
    screen.news = Some(match fetch(&screen.config, extra) {
        Ok(kept) => (Tone::Done, format!("{} is ready: {kept}.", extra.name())),
        Err(error) => (Tone::Failed, format!("Not fetched: {error:#}")),
    });
    screen.kept = crate::get::kept(&screen.config);
}

/// The work of downloading the BCPack tables into a home's data folder.
type Download = fn(&Config) -> Result<()>;

/// Looks for the BCPack tables, as Enter on their row asks: copies
/// `carried`, the copy this program carries, when it is them, else imports
/// the first file in `folders` that is them, or downloads them with
/// `download` when none is; the news says where they came from, or why
/// they are still not here and what to do.
fn looked(screen: &mut Screen, folders: &[PathBuf], carried: Option<&[u8]>, download: Download) {
    let found = crate::tables::find_or_import(
        &screen.config,
        folders,
        (TABLES_BYTES, TABLES_SHA256),
        carried,
    );
    screen.news = Some(match found {
        Ok(Found::Ready) => (Tone::Done, String::from("The BCPack tables are ready.")),
        Ok(Found::Carried) => (
            Tone::Done,
            format!(
                "The BCPack tables are ready: copied from {}.",
                crate::tables::CARRIED
            ),
        ),
        Ok(Found::Imported(from)) => (
            Tone::Done,
            format!(
                "The BCPack tables are ready: imported from {}.",
                crate::words::shown_path(&from)
            ),
        ),
        Ok(Found::Missing) => match download(&screen.config) {
            Ok(()) => (
                Tone::Done,
                format!(
                    "The BCPack tables are ready: downloaded from {}.",
                    crate::get::TABLES_ORIGIN
                ),
            ),
            Err(error) => (Tone::Failed, format!("Not downloaded: {error:#}.")),
        },
        Err(error) => (Tone::Failed, format!("Not imported: {error:#}")),
    });
    screen.tables = crate::tables::ready(&screen.config);
}

/// Whether a start may go on: the BCPack tables imported and checked, or
/// copied now, without a word, from `carried`, the copy this program
/// carries, or imported from the first file in `folders` that is them;
/// else the news says why not and what to do, and the screen stays.
fn may_start(screen: &mut Screen, folders: &[PathBuf], carried: Option<&[u8]>) -> bool {
    let found = crate::tables::find_or_import(
        &screen.config,
        folders,
        (TABLES_BYTES, TABLES_SHA256),
        carried,
    );
    screen.tables = matches!(
        found,
        Ok(Found::Ready | Found::Carried | Found::Imported(_))
    );
    if !screen.tables {
        screen.news = Some((
            Tone::Failed,
            format!("Not started. {}", crate::tables::refused(&screen.config)),
        ));
    }
    screen.tables
}

/// Does what `key` asks on the page shown.
fn answer(screen: &mut Screen, key: Key) -> Next {
    if key != Key::Resized {
        screen.news = None;
    }
    match screen.page {
        Page::Settings => settings_key(screen, key),
        Page::Game => game_key(screen, key),
        Page::Saves => saves_key(screen, key),
        Page::Log => log_key(screen, key),
    }
}

/// Where a choice at `at` in a list whose last place is `last` moves with
/// `key`: the arrows step round, Home and Page Up go to the first, End and
/// Page Down to the last; `None` for a key that moves nothing.
const fn moved(at: usize, last: usize, key: Key) -> Option<usize> {
    match key {
        Key::Up if at == 0 => Some(last),
        Key::Up => Some(at - 1),
        Key::Down if at >= last => Some(0),
        Key::Down => Some(at + 1),
        Key::Home | Key::PageUp => Some(0),
        Key::End | Key::PageDown => Some(last),
        _ => None,
    }
}

/// Shows `page`, taking back the second Enter a backup waits for; the
/// saves page and the log page read what they list again and choose their
/// first row.
fn turn(screen: &mut Screen, page: Page) {
    screen.page = page;
    screen.armed = None;
    match page {
        Page::Settings | Page::Game => {}
        Page::Saves => {
            screen.action = 0;
            screen.read_shelf();
        }
        Page::Log => screen.read_logs(),
    }
}

/// Does what `key` asks on the settings page: Enter fetches the download
/// chosen when its files are not here, looks for the BCPack tables when
/// their row is chosen and they are not here, and starts the game
/// otherwise; D fetches the files of the upscaler the card lacks, DLSS's
/// on an RTX card and AMD FSR's on an AMD card.
fn settings_key(screen: &mut Screen, key: Key) -> Next {
    if let Some(row) = moved(screen.row, Row::ALL.len() - 1, key) {
        screen.row = row;
        return Next::Stay;
    }
    match key {
        Key::Enter if screen.imports() => return Next::Import,
        Key::Enter => return screen.fetches().map_or(Next::Play, Next::Fetch),
        Key::Char('d' | 'D') => {
            return screen.missing_upscaler().map_or(Next::Stay, Next::Fetch);
        }
        Key::Escape | Key::Char('q' | 'Q') => return Next::Quit,
        Key::Left | Key::Right => change(screen, key == Key::Left),
        Key::Char('g' | 'G') | Key::Tab => turn(screen, Page::Game),
        Key::Char('s' | 'S') => turn(screen, Page::Saves),
        Key::Char('l' | 'L') | Key::BackTab => turn(screen, Page::Log),
        Key::Char('r' | 'R') => {
            let before = screen.config.clone();
            let changes = model::reset(&mut screen.config);
            screen.write(&changes, before);
            if screen.news.is_none() {
                screen.news = Some((
                    Tone::Done,
                    String::from("The settings this build has are back to what suits this PC."),
                ));
            }
        }
        _ => {}
    }
    Next::Stay
}

/// Does what `key` asks on the game settings page: the arrows choose a
/// setting and change it, written as it is changed; Enter starts the game;
/// R gives the game back all its own values.
fn game_key(screen: &mut Screen, key: Key) -> Next {
    let last = screen.offered.len().saturating_sub(1);
    if let Some(row) = moved(screen.game_row, last, key) {
        screen.game_row = row;
        return Next::Stay;
    }
    match key {
        Key::Enter => return Next::Play,
        Key::Escape | Key::Char('g' | 'G' | 'q' | 'Q') | Key::BackTab => {
            turn(screen, Page::Settings);
        }
        Key::Char('s' | 'S') | Key::Tab => turn(screen, Page::Saves),
        Key::Char('l' | 'L') => turn(screen, Page::Log),
        Key::Left | Key::Right => {
            if let Some(setting) = screen.offered.get(screen.game_row).cloned() {
                let set = screen.game_values.get(setting.key).cloned();
                if let Some(state) = setting.step(set.as_deref(), key == Key::Left) {
                    screen.write_game(&setting, state);
                }
            }
        }
        Key::Char('r' | 'R') => screen.reset_game(),
        _ => {}
    }
    Next::Stay
}

/// Moves the setting chosen one value on, or back when `back`, and writes
/// it; a setting this build cannot honour yet stays, and so do one that
/// takes effect only with ray tracing off while it is on and the refresh
/// rate while the game goes in a window, the news saying which.
fn change(screen: &mut Screen, back: bool) {
    let Some(&row) = Row::ALL.get(screen.row) else {
        return;
    };
    if !row.honoured() {
        screen.news = Some((Tone::Warning, String::from(KEPT)));
        return;
    }
    if model::why_not(row, &screen.config, screen.here()).is_some() {
        let news = if row == Row::Setting(Setting::RefreshRate) {
            FULL_SCREEN_KEPT
        } else {
            RAYS_KEPT
        };
        screen.news = Some((Tone::Warning, String::from(news)));
        return;
    }
    let before = screen.config.clone();
    let here = Here {
        pc: &screen.pc,
        known: screen.build.known(),
        kept: &screen.kept,
        tables: screen.tables,
        windows_d3d12: screen.windows_d3d12,
    };
    let changes = model::step(row, &mut screen.config, here, back);
    screen.write(&changes, before);
}

/// Does what `key` asks on the saves page; a move takes back the second
/// Enter a backup waits for.
fn saves_key(screen: &mut Screen, key: Key) -> Next {
    let actions = screen.actions();
    if let Some(action) = moved(screen.action, actions.len().saturating_sub(1), key) {
        screen.action = action;
        screen.armed = None;
        return Next::Stay;
    }
    match key {
        Key::Escape | Key::Char('s' | 'S' | 'q' | 'Q') => {
            turn(screen, Page::Settings);
        }
        Key::BackTab => turn(screen, Page::Game),
        Key::Char('l' | 'L') | Key::Tab => turn(screen, Page::Log),
        Key::Enter => match actions.get(screen.action) {
            Some(Action::BackUp) => back_up(screen),
            Some(&Action::BringBack(at)) => {
                if screen.armed == Some(at) {
                    bring_back(screen, at);
                } else {
                    screen.armed = Some(at);
                }
            }
            Some(Action::Open) => open_folder(screen),
            None => {}
        },
        _ => {}
    }
    Next::Stay
}

/// Backs the saves up now and says where.
fn back_up(screen: &mut Screen) {
    if screen.game.is_none() {
        screen.news = Some((
            Tone::Warning,
            String::from("The game was not found, so there are no saves to back up."),
        ));
        return;
    }
    match screen
        .shelf
        .back_up(saves::ASKED, screen.config.game_dir.as_deref())
    {
        Ok(Some(folder)) => {
            screen.read_shelf();
            screen.news = Some((
                Tone::Done,
                format!("Backed up to {}.", crate::words::shown_path(&folder)),
            ));
        }
        Ok(None) => {
            screen.news = Some((
                Tone::Plain,
                String::from("Nothing to back up yet: the game has made no saves."),
            ));
        }
        Err(error) => screen.news = Some((Tone::Failed, format!("Not backed up: {error:#}"))),
    }
}

/// Brings the backup at `at` back.
fn bring_back(screen: &mut Screen, at: usize) {
    screen.armed = None;
    let Some(backup) = screen.shelf.copies.get(at).cloned() else {
        return;
    };
    let outcome = screen
        .shelf
        .bring_back(&backup, screen.config.game_dir.as_deref());
    screen.read_shelf();
    screen.news = Some(match outcome {
        Ok(()) => {
            screen.action = 0;
            (
                Tone::Done,
                String::from("Brought back. The saves there before are in a backup of their own."),
            )
        }
        Err(error) => (Tone::Failed, format!("Not brought back: {error:#}")),
    });
}

/// Opens the saves' folder in File Explorer.
fn open_folder(screen: &mut Screen) {
    let Some(folder) = screen.shelf.places.saves().filter(|folder| folder.is_dir()) else {
        screen.news = Some((Tone::Warning, String::from("There is no saves folder yet.")));
        return;
    };
    screen.news = launched("explorer.exe", folder);
}

/// Does what `key` asks on the log page.
fn log_key(screen: &mut Screen, key: Key) -> Next {
    let openings = screen.openings();
    if let Some(opening) = moved(screen.opening, openings.len().saturating_sub(1), key) {
        screen.opening = opening;
        return Next::Stay;
    }
    match key {
        Key::Escape | Key::Char('l' | 'L' | 'q' | 'Q') | Key::Tab => turn(screen, Page::Settings),
        Key::Char('s' | 'S') | Key::BackTab => turn(screen, Page::Saves),
        Key::Enter => open_chosen(screen, openings.get(screen.opening).copied()),
        _ => {}
    }
    Next::Stay
}

/// Opens `chosen` on the log page: a log in Notepad, or the logs folder in
/// File Explorer. A log gone since the list was read is said to be, and
/// the list is read again.
fn open_chosen(screen: &mut Screen, chosen: Option<Opening>) {
    match chosen {
        Some(Opening::Log(at)) => {
            let Some(path) = screen.logs.listed.get(at).map(|log| log.path.clone()) else {
                return;
            };
            if path.is_file() {
                screen.news = launched("notepad.exe", &path);
            } else {
                screen.read_logs();
                screen.news = Some((
                    Tone::Warning,
                    String::from("That log is gone; the logs are read again."),
                ));
            }
        }
        Some(Opening::Folder) => {
            let folder = screen.config.logs_dir();
            screen.news = if folder.is_dir() {
                launched("explorer.exe", &folder)
            } else {
                Some((
                    Tone::Warning,
                    String::from("There is no logs folder yet: the game's first start makes it."),
                ))
            };
        }
        None => {}
    }
}

/// Starts `program` on `path`, as opening a file or folder does: the news
/// when it cannot be started.
fn launched(program: &str, path: &Path) -> Option<(Tone, String)> {
    if let Err(error) = std::process::Command::new(program).arg(path).spawn() {
        return Some((Tone::Failed, format!("Not opened: {error}")));
    }
    None
}

#[cfg(test)]
pub(crate) mod tests {
    use std::collections::BTreeMap;
    use std::path::Path;

    use ravana_core::Config;
    use ravana_core::choices::Setting;
    use ravana_core::display::DisplayMode;
    use ravana_core::graphics::{RayTracing, TextureDetail};
    use ravana_core::panel::Tone;
    use ravana_sys::keys::Key;

    use super::logs::tests::{settle, write_log};
    use super::logs::{Count, Logs};
    use super::model::tests::{config, laptop};
    use super::saves::{Places, Shelf};
    use super::{
        Build, Game, Next, Opening, Page, RAYS_KEPT, Row, Screen, answer, fetched, first_row,
        looked, may_start, moved, wanted,
    };
    use crate::cli::{Cli, parse_from};
    use crate::get::Extra;

    /// A screen on the laptop this was tested on, its settings at their
    /// defaults with Ravana's home at `home`, the game found and its build
    /// read.
    fn screen_in(home: &Path) -> Screen {
        Screen {
            config: config(home.to_path_buf()),
            pc: laptop(),
            game: Some(Game {
                folder: String::from(r"D:\Games\MyDump"),
                title: String::from("7952987A"),
            }),
            build: Build::Read {
                words: String::from("1.0.2.1"),
                known: true,
            },
            shelf: Shelf {
                places: Places::of(&home.join("data"), None, "7952987A"),
                ..Shelf::default()
            },
            logs: Logs::default(),
            kept: Vec::new(),
            tables: true,
            windows_d3d12: None,
            rt_cores_warmed: false,
            page: Page::Settings,
            row: first_row(),
            offered: super::model::game_settings(),
            game_values: BTreeMap::new(),
            game_row: 0,
            action: 0,
            opening: 0,
            armed: None,
            news: None,
            today: None,
            file: Some(home.join("ravana.toml")),
        }
    }

    /// A screen as [`screen_in`] makes it, its home in the README's place,
    /// for drawing alone.
    pub(crate) fn screen() -> Screen {
        screen_in(Path::new(r"C:\Users\you\AppData\Local\Ravana"))
    }

    /// The command line `args`, parsed as Ravana parses its own.
    fn line(args: &[&str]) -> Cli {
        parse_from(args.iter().map(std::ffi::OsString::from)).unwrap()
    }

    /// A fetch that downloads nothing: it puts `extra`'s files where a
    /// download whose checks passed leaves them, and says what it kept.
    fn placed(config: &Config, extra: Extra) -> anyhow::Result<String> {
        crate::get::tests::place(config, extra)?;
        Ok(String::from("8 files kept, each signed by NVIDIA"))
    }

    /// A fetch that downloads nothing and fails as a server's refusal
    /// stops one.
    fn refused(_: &Config, _: Extra) -> anyhow::Result<String> {
        Err(anyhow::anyhow!("the server answered 503 to a part request")
            .context("reading the release archive"))
    }

    /// D asks for the files of the upscaler the card would use from any
    /// row while they are not here, as Enter on their row does: DLSS's on
    /// the RTX card and AMD FSR's on an AMD card; once they are here, or on
    /// a card of another maker, D does nothing and nothing is fetched.
    #[test]
    fn d_gets_the_upscaler_the_card_lacks() {
        let home = tempfile::tempdir().unwrap();
        let mut screen = screen_in(home.path());
        assert_eq!(screen.missing_upscaler(), Some(Extra::Dlss));
        assert_eq!(
            answer(&mut screen, Key::Char('d')),
            Next::Fetch(Extra::Dlss)
        );
        fetched(&mut screen, Extra::Dlss, placed);
        assert_eq!(screen.missing_upscaler(), None);
        assert_eq!(answer(&mut screen, Key::Char('D')), Next::Stay);
        let mut amd = screen_in(home.path());
        amd.pc.card = Some(String::from("AMD Radeon RX 7900 XTX"));
        assert_eq!(amd.missing_upscaler(), Some(Extra::Fsr));
        assert_eq!(answer(&mut amd, Key::Char('D')), Next::Fetch(Extra::Fsr));
        fetched(&mut amd, Extra::Fsr, placed);
        assert_eq!(amd.missing_upscaler(), None);
        assert_eq!(answer(&mut amd, Key::Char('d')), Next::Stay);
        let mut other = screen_in(home.path());
        other.pc.card = Some(String::from("Intel(R) Arc(TM) A770 Graphics"));
        assert_eq!(other.missing_upscaler(), None);
        assert_eq!(answer(&mut other, Key::Char('d')), Next::Stay);
    }

    /// Enter on a download whose files are not here asks for it, and the
    /// fetch, faked so nothing is downloaded, leaves its row ready and the
    /// news saying what was kept; Enter there then plays. A fetch that
    /// fails keeps its row as it was and the news says why. The arrows
    /// change nothing on a download's row, say nothing, and no setting is
    /// written.
    #[test]
    fn enter_fetches_a_download() {
        let home = tempfile::tempdir().unwrap();
        let mut screen = screen_in(home.path());
        screen.row = Row::ALL.len() - 3;
        assert_eq!(Row::ALL[screen.row], Row::Get(Extra::Dlss));
        for key in [Key::Left, Key::Right] {
            assert_eq!(answer(&mut screen, key), Next::Stay);
            assert_eq!(screen.news, None);
        }
        assert_eq!(answer(&mut screen, Key::Enter), Next::Fetch(Extra::Dlss));
        fetched(&mut screen, Extra::Dlss, placed);
        assert_eq!(screen.kept, [Extra::Dlss]);
        assert_eq!(
            screen.news,
            Some((
                Tone::Done,
                String::from("DLSS is ready: 8 files kept, each signed by NVIDIA.")
            ))
        );
        assert!(
            home.path()
                .join(r"data\redist\nvidia-streamline-v2.14.16\nvngx_dlss.dll")
                .is_file()
        );
        assert_eq!(screen.fetches(), None);
        assert_eq!(answer(&mut screen, Key::Enter), Next::Play);
        answer(&mut screen, Key::Down);
        assert_eq!(answer(&mut screen, Key::Enter), Next::Fetch(Extra::Fsr));
        fetched(&mut screen, Extra::Fsr, refused);
        assert_eq!(screen.kept, [Extra::Dlss]);
        assert_eq!(
            screen.news,
            Some((
                Tone::Failed,
                String::from(
                    "Not fetched: reading the release archive: the server answered 503 to a part request"
                )
            ))
        );
        assert_eq!(screen.fetches(), Some(Extra::Fsr));
        screen.row = first_row();
        assert_eq!(answer(&mut screen, Key::Enter), Next::Play);
        assert!(!home.path().join("ravana.toml").exists());
    }

    /// A double click, `ravana` alone on a console of its own, shows the
    /// screen; in a shell or a script that shares the console, named
    /// `run`, or asked for lines, the game starts at once.
    #[test]
    fn double_click_shows_the_screen() {
        let shown = |cli: &Cli, alone: bool| wanted(cli.bare, cli.plain, alone);
        let bare = line(&["ravana"]);
        assert!(shown(&bare, true));
        assert!(!shown(&bare, false));
        let run = line(&["ravana", "run"]);
        assert!(!run.bare);
        assert!(!shown(&run, true));
        assert!(!shown(&line(&["ravana", "--plain"]), true));
        assert!(shown(
            &line(&["ravana", "--game-dir", r"D:\Games\MyDump"]),
            true
        ));
        assert!(!shown(&line(&["ravana", "doctor"]), true));
        assert!(!ravana_sys::launch::own_console());
    }

    /// Enter plays and Escape quits; the arrows move round the settings
    /// from the first this build honours; S opens the saves page and
    /// Escape comes back; news lasts one key.
    #[test]
    fn answers_keys() {
        let home = tempfile::tempdir().unwrap();
        let mut screen = screen_in(home.path());
        assert_eq!(Row::ALL[screen.row], Row::Setting(Setting::Preset));
        assert_eq!(answer(&mut screen, Key::Enter), Next::Play);
        assert_eq!(answer(&mut screen, Key::Escape), Next::Quit);
        assert_eq!(answer(&mut screen, Key::Char('q')), Next::Quit);
        screen.row = 0;
        answer(&mut screen, Key::Up);
        assert_eq!(screen.row, Row::ALL.len() - 1);
        answer(&mut screen, Key::Down);
        assert_eq!(screen.row, 0);
        answer(&mut screen, Key::Char('s'));
        assert_eq!(screen.page, Page::Saves);
        screen.news = Some((Tone::Done, String::from("x")));
        assert_eq!(answer(&mut screen, Key::Escape), Next::Stay);
        assert_eq!(screen.page, Page::Settings);
        assert_eq!(screen.news, None);
        assert!(!home.path().join("ravana.toml").exists());
    }

    /// A choice steps round its list with the arrows and goes to its ends
    /// with Home, End and the page keys; other keys move nothing.
    #[test]
    fn choices_move() {
        assert_eq!(moved(0, 3, Key::Up), Some(3));
        assert_eq!(moved(2, 3, Key::Up), Some(1));
        assert_eq!(moved(3, 3, Key::Down), Some(0));
        assert_eq!(moved(1, 3, Key::Down), Some(2));
        assert_eq!(moved(2, 3, Key::PageUp), Some(0));
        assert_eq!(moved(1, 3, Key::End), Some(3));
        assert_eq!(moved(0, 0, Key::Down), Some(0));
        assert_eq!(moved(1, 3, Key::Enter), None);
        assert_eq!(moved(1, 3, Key::Left), None);
    }

    /// On the game settings page the arrows choose one of the game's own
    /// settings and change it, each change written to `[game]` as it is
    /// made: while any setting's Series X value is not known yet, from the
    /// game's own value to the first value and back, which takes the key
    /// out; a setting whose Series X value is
    /// known stops at its ends, and its console value takes the key out
    /// too; R gives the game back all its own values; and the values the
    /// file holds are read as the screen opens.
    #[test]
    fn game_settings_write_as_they_change() {
        let home = tempfile::tempdir().unwrap();
        let file = home.path().join("ravana.toml");
        let mut screen = screen_in(home.path());
        answer(&mut screen, Key::Char('g'));
        assert_eq!(screen.page, Page::Game);
        let at = |screen: &Screen, key: &str| {
            screen
                .offered
                .iter()
                .position(|setting| setting.key == key)
                .unwrap()
        };
        if let Some(unknown) = screen
            .offered
            .iter()
            .position(|setting| setting.console.is_none())
        {
            screen.game_row = unknown;
            let setting = screen.offered[unknown].clone();
            answer(&mut screen, Key::Right);
            assert_eq!(screen.news, None);
            let text = std::fs::read_to_string(&file).unwrap();
            let first = format!("[game]\n{} = \"{}\"", setting.key, setting.values[0]);
            assert!(text.contains(&first), "{text}");
            assert_eq!(
                screen.game_values.get(setting.key).map(String::as_str),
                Some(setting.values[0])
            );
            answer(&mut screen, Key::Left);
            assert!(
                !std::fs::read_to_string(&file)
                    .unwrap()
                    .contains(setting.key)
            );
            assert!(screen.game_values.is_empty());
            answer(&mut screen, Key::Left);
            assert!(screen.game_values.is_empty());
        }
        screen.game_row = at(&screen, "tinted_shadows");
        assert_eq!(screen.offered[screen.game_row].console, Some("on"));
        answer(&mut screen, Key::Right);
        assert!(screen.game_values.is_empty());
        answer(&mut screen, Key::Left);
        assert_eq!(
            screen.game_values.get("tinted_shadows").map(String::as_str),
            Some("off")
        );
        screen.config.source = Some(file.clone());
        assert_eq!(super::game_values(&screen.config), screen.game_values);
        answer(&mut screen, Key::Right);
        assert!(screen.game_values.is_empty());
        assert!(
            !std::fs::read_to_string(&file)
                .unwrap()
                .contains("tinted_shadows")
        );
        answer(&mut screen, Key::Left);
        answer(&mut screen, Key::Char('r'));
        assert_eq!(
            screen.news.as_ref().map(|(tone, _)| *tone),
            Some(Tone::Done)
        );
        assert!(screen.game_values.is_empty());
        assert!(
            !std::fs::read_to_string(&file)
                .unwrap()
                .contains("tinted_shadows")
        );
        assert_eq!(answer(&mut screen, Key::Enter), Next::Play);
        answer(&mut screen, Key::Escape);
        assert_eq!(screen.page, Page::Settings);
    }

    /// Tab goes round the settings, the game settings, the saves and the
    /// log page, and Shift and Tab the other way; G opens the game settings
    /// from the settings and goes back; L opens the log page from the
    /// settings, and L, Escape or Tab go back; S and L go between the saves
    /// and the log page.
    #[test]
    fn tab_goes_round_the_pages() {
        let home = tempfile::tempdir().unwrap();
        let mut screen = screen_in(home.path());
        for (key, page) in [
            (Key::Char('l'), Page::Log),
            (Key::Char('L'), Page::Settings),
            (Key::Tab, Page::Game),
            (Key::Tab, Page::Saves),
            (Key::Tab, Page::Log),
            (Key::Tab, Page::Settings),
            (Key::BackTab, Page::Log),
            (Key::BackTab, Page::Saves),
            (Key::BackTab, Page::Game),
            (Key::BackTab, Page::Settings),
            (Key::Char('g'), Page::Game),
            (Key::Char('G'), Page::Settings),
            (Key::Char('S'), Page::Saves),
            (Key::Char('l'), Page::Log),
            (Key::Char('s'), Page::Saves),
            (Key::Escape, Page::Settings),
            (Key::Char('l'), Page::Log),
            (Key::Escape, Page::Settings),
        ] {
            assert_eq!(answer(&mut screen, key), Next::Stay, "{key:?}");
            assert_eq!(screen.page, page, "{key:?}");
        }
        assert!(!home.path().join("ravana.toml").exists());
        assert!(!home.path().join("logs").exists());
    }

    /// The log page lists the logs of the game's last starts, newest first
    /// with the logs folder after them, and their counts come as they are
    /// made; a folder or a log that is not there is said to be, and the
    /// logs are read again.
    #[test]
    fn log_page_lists_the_logs() {
        let home = tempfile::tempdir().unwrap();
        let mut screen = screen_in(home.path());
        answer(&mut screen, Key::Char('l'));
        assert_eq!(screen.openings(), [Opening::Folder]);
        assert!(!home.path().join("logs").exists());
        answer(&mut screen, Key::Enter);
        let (tone, said) = screen.news.clone().unwrap();
        assert_eq!(tone, Tone::Warning);
        assert!(said.starts_with("There is no logs folder yet"), "{said}");
        let logs = home.path().join("logs");
        std::fs::create_dir_all(&logs).unwrap();
        write_log(&logs, "game-1.log", "    1.000  WARN   core       one\n", 1);
        write_log(&logs, "game-2.log", "    1.000  ERROR  core       two\n", 2);
        answer(&mut screen, Key::Escape);
        answer(&mut screen, Key::Char('l'));
        assert_eq!(
            screen.openings(),
            [Opening::Log(0), Opening::Log(1), Opening::Folder]
        );
        assert!(screen.logs.listed[0].path.ends_with("game-2.log"));
        settle(&mut screen.logs);
        assert_eq!(
            screen.logs.listed[0].count,
            Count::Counted {
                warnings: 0,
                errors: 1
            }
        );
        answer(&mut screen, Key::Up);
        assert_eq!(screen.opening, 2);
        answer(&mut screen, Key::Home);
        assert_eq!(screen.opening, 0);
        std::fs::remove_file(logs.join("game-2.log")).unwrap();
        assert!(!logs.join("game-2.log").exists());
        answer(&mut screen, Key::Enter);
        let (tone, said) = screen.news.clone().unwrap();
        assert_eq!(tone, Tone::Warning);
        assert!(said.starts_with("That log is gone"), "{said}");
        assert_eq!(screen.openings(), [Opening::Log(0), Opening::Folder]);
        assert!(screen.logs.listed[0].path.ends_with("game-1.log"));
        settle(&mut screen.logs);
        assert_eq!(
            screen.logs.listed[0].count,
            Count::Counted {
                warnings: 1,
                errors: 0
            }
        );
        assert!(!home.path().join("ravana.toml").exists());
    }

    /// A change is written as it is made and reads back, the textures'
    /// setting among them; reset puts both back to their defaults, taking
    /// their keys out of the file; a write Ravana refuses puts the setting
    /// back and says why.
    #[test]
    fn writes_each_change() {
        let home = tempfile::tempdir().unwrap();
        let file = home.path().join("ravana.toml");
        let mut screen = screen_in(home.path());
        screen.config.graphics.texture_detail = TextureDetail::All;
        std::fs::write(&file, "[graphics]\ntexture_detail = \"all\"\n").unwrap();
        screen.row = Row::ALL
            .iter()
            .position(|row| *row == Row::Setting(Setting::FrameRate))
            .unwrap();
        answer(&mut screen, Key::Right);
        assert_eq!(screen.news, None);
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("[game]\nframe_rate = 40"), "{text}");
        screen.row = Row::ALL
            .iter()
            .position(|row| *row == Row::Setting(Setting::Textures))
            .unwrap();
        answer(&mut screen, Key::Right);
        assert_eq!(screen.news, None);
        assert_eq!(
            screen.config.graphics.texture_detail,
            TextureDetail::OnDemand
        );
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("texture_detail = \"on-demand\""), "{text}");
        answer(&mut screen, Key::Char('r'));
        assert_eq!(
            screen.news.as_ref().map(|(tone, _)| *tone),
            Some(Tone::Done)
        );
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(
            !text.contains("texture_detail") && !text.contains("frame_rate"),
            "{text}"
        );
        let game = home.path().join("game");
        std::fs::create_dir_all(&game).unwrap();
        screen.config.game_dir = Some(game.clone());
        screen.file = Some(game.join("ravana.toml"));
        screen.row = Row::ALL
            .iter()
            .position(|row| *row == Row::Setting(Setting::Display))
            .unwrap();
        let before = screen.config.clone();
        answer(&mut screen, Key::Right);
        assert_eq!(screen.config, before);
        let (tone, said) = screen.news.clone().unwrap();
        assert_eq!(tone, Tone::Failed);
        assert!(said.starts_with("Not saved: "), "{said}");
        assert!(!game.join("ravana.toml").exists());
        screen.file = None;
        screen.config.source = Some(game.join("ravana.toml"));
        answer(&mut screen, Key::Right);
        assert_eq!(screen.config.display, DisplayMode::Windowed);
        let (tone, said) = screen.news.clone().unwrap();
        assert_eq!(tone, Tone::Warning);
        assert!(said.starts_with("Kept for this start only"), "{said}");
    }

    /// With ray tracing on the card's RT cores the arrows leave
    /// the dark areas as they are, writing nothing, and the news says they
    /// take effect only with ray tracing off; with it off they change as
    /// before.
    #[test]
    fn dark_areas_keep_their_value_with_ray_tracing() {
        let home = tempfile::tempdir().unwrap();
        let mut screen = screen_in(home.path());
        screen.config.graphics.ray_tracing = RayTracing::Hardware;
        screen.row = Row::ALL
            .iter()
            .position(|row| *row == Row::Setting(Setting::DarkAreas))
            .unwrap();
        let before = screen.config.clone();
        answer(&mut screen, Key::Right);
        assert_eq!(screen.config, before);
        assert_eq!(screen.news, Some((Tone::Warning, String::from(RAYS_KEPT))));
        assert!(!home.path().join("ravana.toml").exists());
        screen.config.graphics.ray_tracing = RayTracing::Off;
        answer(&mut screen, Key::Right);
        assert_eq!(screen.news, None);
        assert_eq!(screen.config.graphics.dark_areas, Some(0.9));
    }

    /// A change whose file would not read back as Ravana's settings, as
    /// when the file was changed by hand while the screen was open, is not
    /// written: the file stays as it was, the setting goes back and the
    /// news says why.
    #[test]
    fn refuses_a_write_that_would_not_read_back() {
        let home = tempfile::tempdir().unwrap();
        let file = home.path().join("ravana.toml");
        let mut screen = screen_in(home.path());
        let hand = "[game]\ncolour = \"red\"\n";
        std::fs::write(&file, hand).unwrap();
        let before = screen.config.clone();
        answer(&mut screen, Key::Right);
        assert_eq!(screen.config, before);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), hand);
        let (tone, said) = screen.news.clone().unwrap();
        assert_eq!(tone, Tone::Failed);
        assert!(said.starts_with("Not saved: "), "{said}");
        assert!(said.contains("colour"), "{said}");
        assert!(!home.path().join("ravana.toml.new").exists());
    }

    /// The saves page backs the saves up, says when there is nothing to
    /// back up, and brings a backup back only on a second Enter.
    #[test]
    fn saves_page_backs_up_and_brings_back() {
        let home = tempfile::tempdir().unwrap();
        let mut screen = screen_in(home.path());
        screen.page = Page::Saves;
        answer(&mut screen, Key::Enter);
        assert_eq!(
            screen.news.as_ref().map(|(_, said)| said.as_str()),
            Some("Nothing to back up yet: the game has made no saves.")
        );
        let saves = screen
            .shelf
            .places
            .saves()
            .unwrap()
            .join("0009000052415641");
        std::fs::create_dir_all(&saves).unwrap();
        std::fs::write(saves.join("x.save"), b"not a container").unwrap();
        screen.read_shelf();
        answer(&mut screen, Key::Enter);
        assert_eq!(
            screen.news.as_ref().map(|(tone, _)| *tone),
            Some(Tone::Done)
        );
        assert_eq!(screen.shelf.copies.len(), 1);
        std::fs::write(saves.join("x.save"), b"changed").unwrap();
        answer(&mut screen, Key::Down);
        answer(&mut screen, Key::Enter);
        assert_eq!(screen.armed, Some(0));
        assert_eq!(std::fs::read(saves.join("x.save")).unwrap(), b"changed");
        answer(&mut screen, Key::Enter);
        assert_eq!(screen.armed, None);
        assert_eq!(
            std::fs::read(saves.join("x.save")).unwrap(),
            b"not a container"
        );
        assert_eq!(screen.shelf.copies.len(), 2);
        assert_eq!(screen.action, 0);
        let mut far = screen_in(home.path());
        far.game = None;
        far.shelf = Shelf::default();
        far.page = Page::Saves;
        answer(&mut far, Key::Enter);
        assert_eq!(
            far.news.as_ref().map(|(tone, _)| *tone),
            Some(Tone::Warning)
        );
    }

    /// A download of the tables that fails as an unpublished release does.
    fn unpublished(config: &Config) -> anyhow::Result<()> {
        anyhow::bail!(
            "Ravana's GitHub answered 404; {}, or run ravana get bcpack FILE",
            crate::tables::put(config)
        )
    }

    /// A download of the tables that keeps a file in their place, as one
    /// that went well does.
    fn downloaded(config: &Config) -> anyhow::Result<()> {
        crate::tables::keep(config, b"the tables").map(drop)
    }

    /// Enter on the BCPack tables' row while they are not here looks for
    /// them, and finding none in the folders looked in downloads them; a
    /// download that fails says why and where a copy goes. A start without
    /// them is refused, the news saying why and what to do, and the screen
    /// stays; a download that keeps them says where they came from.
    #[test]
    fn a_start_without_the_tables_is_refused() {
        let home = tempfile::tempdir().unwrap();
        let mut screen = screen_in(home.path());
        screen.tables = false;
        screen.row = Row::ALL.iter().position(|row| *row == Row::Tables).unwrap();
        assert!(screen.imports());
        assert_eq!(answer(&mut screen, Key::Enter), Next::Import);
        let empty = tempfile::tempdir().unwrap();
        let folders = vec![empty.path().to_path_buf()];
        looked(&mut screen, &folders, None, unpublished);
        let (tone, words) = screen.news.clone().unwrap();
        assert_eq!(tone, Tone::Failed);
        assert!(
            words.starts_with("Not downloaded: Ravana's GitHub answered 404;"),
            "{words}"
        );
        assert!(
            words.contains(&format!(
                "put bcpack-tables.bin in {}, or run ravana get bcpack FILE",
                crate::words::shown_path(&screen.config.data_dir())
            )),
            "{words}"
        );
        assert!(!words.contains("Downloads"), "{words}");
        assert!(!screen.tables);
        assert!(!may_start(&mut screen, &folders, None));
        let (tone, words) = screen.news.clone().unwrap();
        assert_eq!(tone, Tone::Failed);
        assert!(
            words.starts_with("Not started. The BCPack tables are not here"),
            "{words}"
        );
        assert!(words.contains("run ravana get bcpack"), "{words}");
        looked(&mut screen, &folders, None, downloaded);
        let (tone, words) = screen.news.clone().unwrap();
        assert_eq!(tone, Tone::Done);
        assert_eq!(
            words,
            "The BCPack tables are ready: downloaded from Ravana's GitHub."
        );
        screen.tables = true;
        assert!(!screen.imports());
    }
}
