//! `ravana run`: prepares the game's executable and starts it with Ravana's
//! runtime underneath, in this console: with a live panel on a console
//! that takes one, else after a sheet of what it starts with, with the
//! game's log lines as they come and its ending in the panel's words.

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use ravana_core::display::DisplayMode;
use ravana_core::panel::{self, Mark, Piece, Surface, Tone};
use ravana_core::sheet::{Row, Sheet};
use ravana_core::{Config, Console, Output, logging, relay};
use ravana_loader::{Runtime, prepare_executable, prepare_library};
use ravana_sys::console::Stream;
use ravana_title::{identity, manifest};

/// What the sheet before the game's lines says on its right: the game's
/// lines come next, and how to close the game.
const CLOSES: &str = "Ctrl+C here closes the game and saves";

/// The game made ready to start: its folder, its prepared image with the
/// runtime beside it, and what the run tells of them.
#[derive(Debug, Clone)]
pub(crate) struct Prepared {
    /// The game's folder.
    pub(crate) game_dir: PathBuf,
    /// The prepared executable.
    pub(crate) image: PathBuf,
    /// The game's build, in words.
    pub(crate) build: String,
    /// The executable's hash, which names the build to the runtime.
    pub(crate) hash: String,
    /// Whether Ravana knows the build.
    pub(crate) known: bool,
    /// The game's own libraries prepared beside it.
    pub(crate) libraries: Vec<String>,
    /// What renewing the cache for this build's translator came to.
    pub(crate) renewed: Renewed,
}

/// What renewing the cache came to: what another translator made cleared,
/// so shaders are translated again, a cache that could not be cleared, or
/// nothing to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Renewed {
    /// What another translator made was cleared, to be made again.
    Cleared,
    /// It could not be cleared, for this reason.
    Failed(String),
    /// Nothing needed clearing.
    Nothing,
}

impl Renewed {
    /// The row that tells of it, its mark and words, when it has news.
    pub(crate) fn row(&self) -> Option<(Mark, String)> {
        match self {
            Self::Cleared => Some((
                Mark::Info,
                String::from("shaders are translated again for this build"),
            )),
            Self::Failed(why) => Some((
                Mark::Warning,
                format!("the old shader cache was not cleared: {why}"),
            )),
            Self::Nothing => None,
        }
    }
}

/// What the translator made: cleared, with the translated programs, when a
/// build translates them differently.
const BUILT_FOR_TRANSLATOR: [&str; 4] = [
    "pipelines/warm-done.txt",
    "pipelines/warm-bad.txt",
    "pipelines/warm",
    "pipelines/library",
];

/// Ravana's icon, filed in the executable it prepares.
const ICON: &[u8] = include_bytes!("../ravana.ico");

/// The play history earlier builds kept in the cache's pipelines folder,
/// by name: the lists of pipelines play waited for and drew with.
const HISTORY_LISTS: [&str; 2] = ["early-pipelines.txt", "used.txt"];

/// Clears from Ravana's cache what another translator made, keeping the
/// game's book of pipelines, names the list of pipelines play waited for
/// as the cache now names it, and moves the play history to its own
/// folder; what the clearing came to, for the caller to tell.
fn renew_cache(config: &Config) -> Renewed {
    let cache = config.cache_dir();
    let pipelines = cache.join("pipelines");
    let early = pipelines.join("early-pipelines.txt");
    let waited = pipelines.join("waited.txt");
    if waited.is_file() && !early.exists() {
        let _ = std::fs::rename(&waited, &early);
    }
    move_history(config, &pipelines);
    match ravana_shader::kept::renew(&cache, &BUILT_FOR_TRANSLATOR) {
        Ok(true) => Renewed::Cleared,
        Ok(false) => Renewed::Nothing,
        Err(error) => Renewed::Failed(error.to_string()),
    }
}

/// Moves the play history earlier builds kept in the cache's `pipelines`
/// folder to the play history folder, where clearing the caches leaves it;
/// a file already there of the same name is kept.
fn move_history(config: &Config, pipelines: &Path) {
    let Ok(entries) = std::fs::read_dir(pipelines) else {
        return;
    };
    let history = config.play_history_dir();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let text = name.to_string_lossy();
        let played = HISTORY_LISTS.contains(&text.as_ref())
            || (text.starts_with("derived-") && text.ends_with(".bin"));
        if !played || config.create_dir(&history).is_err() {
            continue;
        }
        let to = history.join(&name);
        if !to.exists() {
            let _ = std::fs::rename(entry.path(), to);
        }
    }
}

/// Prepares the game's image, its libraries and the runtime beside them.
///
/// # Errors
///
/// Returns an error when no folder holding the game was named or found, the
/// image cannot be prepared or the runtime library is missing.
pub(crate) fn prepare_game(config: &Config) -> Result<Prepared> {
    let renewed = renew_cache(config);
    let game_dir = crate::locate::game_dir(config)?;
    let found = manifest::read(game_dir)?;
    let executable = game_dir.join(&found.executable);
    let hash = identity::hash_file(&executable)
        .with_context(|| format!("reading {}", executable.display()))?;
    let known = identity::identify(&hash);
    let build = known.map_or_else(
        || format!("unknown build {}", &hash[..16]),
        |known| format!("{} {}", known.label, known.version),
    );
    let runtime = runtime();
    let images =
        config
            .cache_dir()
            .join("images")
            .join(format!("{}-v{}", &hash[..16], runtime.format()));
    config.create_dir(&images)?;
    let image = prepare(
        &executable,
        &images.join(&found.executable),
        &found.executable,
        runtime,
    )?;
    let libraries = prepare_libraries(game_dir, &executable, &images)?;
    install_runtime(&images, runtime)?;
    Ok(Prepared {
        game_dir: game_dir.to_path_buf(),
        image,
        build,
        hash,
        known: known.is_some(),
        libraries,
        renewed,
    })
}

/// How `ravana run` is asked to run the game.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Options {
    /// Builds the pipelines not yet built before the game starts.
    pub(crate) warm: bool,
    /// Starts the live panel in its log view.
    pub(crate) verbose: bool,
    /// Prints the game's log lines without the live panel, even on a
    /// console.
    pub(crate) plain: bool,
}

/// Prepares and starts the game as `options` ask, with the live panel on a
/// console that takes one, waits for it, and reports how it ended; the
/// panel stopped by an error is left to be read until a key is pressed when
/// Ravana has its console to itself, `alone`.
///
/// # Errors
///
/// Returns [`crate::controls::Mistakes`] when `[controls]` has mistakes;
/// an error when the game folder is not configured, the image cannot be
/// prepared, the runtime library is missing, or the process cannot be
/// started, which is [`crate::stopped::Shown`] when the panel showed it.
pub(crate) fn run(config: &Config, options: Options, alone: bool) -> Result<ExitCode> {
    let controls = crate::controls::summary(&crate::controls::table(config, false)?);
    match crate::terminal::surface(Stream::Error, options.plain) {
        surface @ Surface::Console { .. } => {
            crate::terminal::guard_cursor();
            crate::session::run(
                config,
                surface,
                crate::session::Options {
                    warm: options.warm,
                    verbose: options.verbose,
                    alone,
                },
            )
        }
        Surface::Lines { .. } => plain(config, options.warm, &controls),
    }
}

/// The game's command: the prepared image `game` in its folder, told where
/// Ravana's home and the game are, its build, the settings file read, the
/// console to imitate, the `output` to make unless it makes its own, the
/// `[graphics]` settings, a window when one is asked for, the frame rate
/// when it is not the game's own and the book of created pipelines the new
/// runtime keeps for `ravana warm`, each where Ravana's own environment
/// does not set it, the log `log` to write, and whether its lines on the
/// console are in `colour`.
pub(crate) fn game_command(
    config: &Config,
    game: &Prepared,
    output: Option<Output>,
    log: &Path,
    colour: bool,
) -> Command {
    let mut command = Command::new(&game.image);
    command
        .current_dir(&game.game_dir)
        .env("RAVANA_BUILD", &game.hash)
        .env("RAVANA_LOG_FILE", log)
        .env("RAVANA_HOME", &config.home)
        .env("RAVANA_GAME_DIR", &game.game_dir)
        .env("RAVANA_GAME_FROM", crate::locate::origin(config))
        .env("RAVANA_CONSOLE", config.console.key())
        .env(logging::COLOUR, if colour { "1" } else { "0" })
        .env_remove("RAVANA_WARM");
    match output {
        Some(output) => command.env("RAVANA_OUTPUT", output.key()),
        None => command.env_remove("RAVANA_OUTPUT"),
    };
    match &config.source {
        Some(source) => command.env("RAVANA_CONFIG", source),
        None => command.env_remove("RAVANA_CONFIG"),
    };
    let window = (config.display == DisplayMode::Windowed).then(|| String::from("1"));
    let rate = config.frame_rate.interval_ms().map(str::to_owned);
    let asked = config
        .graphics
        .environment()
        .into_iter()
        .chain(window.map(|value| ("RAVANA_WINDOWED", value)))
        .chain(rate.map(|value| ("RAVANA_FRAME_INTERVAL_MS", value)))
        .chain([("RAVANA_PIPELINE_BOOK", String::from("1"))]);
    for (variable, value) in asked {
        if std::env::var_os(variable).is_none() {
            command.env(variable, value);
        }
    }
    command
}

/// Prepares and starts the game, after building the pipelines not yet
/// built for it, told in lines, unless `warm` is false; prints the sheet of
/// what it starts with on standard error, framed on a console, the
/// `controls` in use among it; then the game's log lines come as the game
/// writes them, coloured as that console takes; waits for the game, and
/// says how it ended in the panel's words with where every line is.
///
/// # Errors
///
/// Returns an error when the game folder is not configured, the image
/// cannot be prepared, the runtime library is missing, the log cannot be
/// written or the process cannot be started.
fn plain(config: &Config, warm: bool, controls: &str) -> Result<ExitCode> {
    let game = prepare_game(config)?;
    if let Some((mark, text)) = game.renewed.row() {
        crate::terminal::note(mark, &text, false);
    }
    if warm
        && let Some(crate::warm::Ahead::Failed(reason)) =
            crate::warm::before_play_in_lines(config, &game)
    {
        crate::terminal::note(
            Mark::Warning,
            &format!("pipelines were not built ahead: {reason} · they are built as the game asks"),
            false,
        );
    }
    let (output, _, shown) = output(config, game.known);
    config.create_dir(&config.logs_dir())?;
    logging::prune(&config.logs_dir());
    let log = config
        .logs_dir()
        .join(format!("game-{}.log", unix_seconds()));
    let playback = ravana_sys::audio::default_playback();
    let heard = match &playback {
        Ok(Some(device)) => device.clone(),
        Ok(None) => String::from("none"),
        Err(error) => format!("not known ({error})"),
    };
    crate::session::write_session(&log, &game, config, [shown.clone(), heard])?;
    let start = Start {
        context: format!(
            "{} · {}",
            crate::words::build(&game.build),
            config.console.name()
        ),
        graphics: ravana_d3d::probe::preferred_adapter()
            .ok()
            .map(|(name, driver)| crate::words::card(&name, driver)),
        output: shown,
        sound: sound(&playback),
        controls: controls.to_owned(),
        game: crate::locate::shown(config),
        log: crate::words::shown_path(&log),
    };
    let surface = crate::terminal::surface(Stream::Error, false);
    crate::terminal::print(&start.sheet(), Stream::Error, false)?;
    let colour = matches!(surface, Surface::Console { colour: true, .. });
    let mut command = game_command(config, &game, output, &log, colour);
    let mut child = command
        .env_remove(relay::ENV)
        .spawn()
        .with_context(|| format!("starting {}", game.image.display()))?;
    ravana_sys::console::hold_interrupts();
    let began = Instant::now();
    let status = child
        .wait()
        .with_context(|| format!("waiting for {}", game.image.display()));
    ravana_sys::accessibility::restore(&ravana_input::accessibility_record(&config.home));
    let code = status?.code().unwrap_or(-1);
    let (mark, name, text) = crate::session::plain_ending(&log, code, began.elapsed());
    eprintln!();
    crate::terminal::row(&Row::status(mark, name, vec![(Tone::Plain, text)]), false);
    eprintln!("Every line of the run is in {}", log.display());
    Ok(if code == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

/// What `ravana run` without its panel starts the game with, as the sheet
/// before the game's lines shows it.
#[derive(Debug, Clone, PartialEq)]
struct Start {
    /// The game's build and the console imitated.
    context: String,
    /// The graphics card and its driver, when known.
    graphics: Option<String>,
    /// The output the game makes, and why.
    output: String,
    /// Where its sound goes.
    sound: Vec<Piece>,
    /// The controls in use.
    controls: String,
    /// The game's folder and where it was found.
    game: String,
    /// The log, as shown.
    log: String,
}

impl Start {
    /// The sheet: `starting` with the build and the console on the right,
    /// the card, the output, the sound, the controls, the game and the log,
    /// and a footer saying that the game's lines follow and how to close
    /// the game.
    fn sheet(&self) -> Sheet {
        let graphics = self.graphics.as_deref().map_or_else(
            || vec![(Tone::Quiet, String::from("not known"))],
            crate::words::facts,
        );
        Sheet::new("starting")
            .context(&self.context)
            .label("graphics", graphics)
            .label("output", vec![(Tone::Plain, self.output.clone())])
            .label("sound", self.sound.clone())
            .label("controls", vec![(Tone::Plain, self.controls.clone())])
            .label("game", crate::words::facts(&self.game))
            .label("log", vec![(Tone::Plain, self.log.clone())])
            .footer(
                vec![(Tone::Plain, String::from("the game's lines follow"))],
                CLOSES,
            )
    }
}

/// The output the game is to make, the size it makes its picture at, and
/// what the run says of it: the setting made definite by the main
/// display. A Series S and a build Ravana does not know make their own.
pub(crate) fn output(config: &Config, known: bool) -> (Option<Output>, Output, String) {
    if config.console != Console::SeriesX {
        return (
            None,
            Output::P1080,
            String::from("1920x1080, the Series S's own"),
        );
    }
    if !known {
        return (
            None,
            Output::P2160,
            String::from("3840x2160, the game's own: Ravana does not know this build"),
        );
    }
    let display = ravana_d3d::probe::main_display();
    let output = config.output.resolve(display);
    let (width, height) = output.size().unwrap_or((3840, 2160));
    let why = match (config.output, display) {
        (Output::Auto, Some((shown_width, shown_height))) => {
            format!("for the {shown_width}x{shown_height} display")
        }
        (Output::Auto, None) => String::from("as no display was found"),
        (setting, _) => format!("as set ({setting})"),
    };
    (Some(output), output, format!("{width}x{height} {why}"))
}

/// Where the game's sound will play, from Windows' default `playback`
/// device, for the sheet before the game's lines: the device, or in the
/// warning tone that there is none, as the game waits for ever at its
/// story load then.
fn sound(playback: &ravana_sys::SysResult<Option<String>>) -> Vec<Piece> {
    match playback {
        Ok(Some(name)) if !name.is_empty() => vec![(Tone::Plain, panel::clean(name))],
        Ok(Some(_)) => vec![(Tone::Plain, String::from("a playback device"))],
        Ok(None) => vec![(
            Tone::Warning,
            String::from("no sound device: the game stops at its story load"),
        )],
        Err(error) => vec![(Tone::Quiet, format!("not known: {error}"))],
    }
}

/// The runtime the game is to run on: the fresh one, while it is written,
/// when `RAVANA_RUNTIME` is `fresh`; else the one it has run on so far.
pub(crate) fn runtime() -> Runtime {
    match std::env::var("RAVANA_RUNTIME") {
        Ok(value) if value.trim().eq_ignore_ascii_case("fresh") => Runtime::Fresh,
        _ => Runtime::Old,
    }
}

/// The prepared executable at `target`, bound to `runtime`, made from
/// `original` unless it is already there.
///
/// # Errors
///
/// Returns an error when the original cannot be read or prepared, or the
/// result cannot be written.
fn prepare(original: &Path, target: &Path, module: &str, runtime: Runtime) -> Result<PathBuf> {
    if target.is_file() {
        return Ok(target.to_path_buf());
    }
    let bytes =
        std::fs::read(original).with_context(|| format!("reading {}", original.display()))?;
    let (prepared, _) = prepare_executable(&bytes, module, runtime, Some(ICON))?;
    let partial = target.with_extension("partial");
    std::fs::write(&partial, prepared).with_context(|| format!("writing {}", partial.display()))?;
    std::fs::rename(&partial, target)
        .with_context(|| format!("publishing {}", target.display()))?;
    Ok(target.to_path_buf())
}

/// Name prefixes of the C++ runtime libraries a game ships, which the
/// PC's own runtime stands in for.
const HOST_RUNTIME: [&str; 5] = ["msvcp", "vcruntime", "concrt", "vccorlib", "vcomp"];

/// Prepares the game's own libraries that its executable imports, and the
/// ones they import in turn, next to the prepared executable in `images`;
/// returns their names.
///
/// # Errors
///
/// Returns an error when a library cannot be read, prepared or written.
fn prepare_libraries(game_dir: &Path, executable: &Path, images: &Path) -> Result<Vec<String>> {
    let bytes =
        std::fs::read(executable).with_context(|| format!("reading {}", executable.display()))?;
    let mut pending = imported_names(&bytes)?;
    let mut prepared = Vec::new();
    while let Some(name) = pending.pop() {
        let host = HOST_RUNTIME.iter().any(|prefix| name.starts_with(prefix));
        let original = game_dir.join(&name);
        if prepared.contains(&name) || host || !original.is_file() {
            continue;
        }
        let library =
            std::fs::read(&original).with_context(|| format!("reading {}", original.display()))?;
        let target = images.join(&name);
        if !target.is_file() {
            let (copy, _) = prepare_library(&library)
                .with_context(|| format!("preparing {}", original.display()))?;
            let partial = target.with_extension("partial");
            std::fs::write(&partial, copy)
                .with_context(|| format!("writing {}", partial.display()))?;
            std::fs::rename(&partial, &target)
                .with_context(|| format!("publishing {}", target.display()))?;
        }
        pending.extend(imported_names(&library)?);
        prepared.push(name);
    }
    prepared.sort();
    Ok(prepared)
}

/// The lowercase names of the libraries the image `bytes` imports from.
///
/// # Errors
///
/// Returns an error when the image cannot be read.
fn imported_names(bytes: &[u8]) -> Result<Vec<String>> {
    let image = ravana_pe::Image::parse(bytes)?;
    Ok(image
        .imports()?
        .into_iter()
        .map(|import| import.name.to_ascii_lowercase())
        .collect())
}

/// The runtime library built into this program, in a single-file build.
#[cfg(embedded_runtime)]
const EMBEDDED_RUNTIME: Option<&[u8]> = Some(include_bytes!(env!("RAVANA_RUNTIME_PATH")));

/// The runtime library built into this program, in a single-file build.
#[cfg(not(embedded_runtime))]
const EMBEDDED_RUNTIME: Option<&[u8]> = None;

/// The fresh runtime library built into this program, in a single-file
/// build.
#[cfg(embedded_fresh_runtime)]
const EMBEDDED_FRESH_RUNTIME: Option<&[u8]> =
    Some(include_bytes!(env!("RAVANA_FRESH_RUNTIME_PATH")));

/// The fresh runtime library built into this program, in a single-file
/// build.
#[cfg(not(embedded_fresh_runtime))]
const EMBEDDED_FRESH_RUNTIME: Option<&[u8]> = None;

/// Puts `runtime`'s library into `images`: the copy built into this program
/// in a single-file build, else the library and its symbols from beside
/// this program.
///
/// # Errors
///
/// Returns an error when the library is missing or cannot be written.
fn install_runtime(images: &Path, runtime: Runtime) -> Result<()> {
    let name = runtime.library();
    let embedded = match runtime {
        Runtime::Old => EMBEDDED_RUNTIME,
        Runtime::Fresh => EMBEDDED_FRESH_RUNTIME,
    };
    if let Some(bytes) = embedded {
        let target = images.join(name);
        let current = std::fs::read(&target).is_ok_and(|existing| existing == bytes);
        if !current {
            std::fs::write(&target, bytes)
                .with_context(|| format!("writing {}", target.display()))?;
        }
        return Ok(());
    }
    let program = std::env::current_exe().context("locating ravana.exe")?;
    let folder = program.parent().context("ravana.exe has no folder")?;
    let library = folder.join(name);
    if !library.is_file() {
        bail!(
            "{name} is missing beside ravana.exe: build the whole workspace with cargo build \
             --release"
        );
    }
    std::fs::copy(&library, images.join(name))
        .with_context(|| format!("copying {}", library.display()))?;
    let symbols = library.with_extension("pdb");
    if symbols.is_file() {
        std::fs::copy(&symbols, images.join(name).with_extension("pdb"))
            .with_context(|| format!("copying {}", symbols.display()))?;
    }
    Ok(())
}

/// Seconds since the Unix epoch, for log file names.
pub(crate) fn unix_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

#[cfg(test)]
pub(crate) mod tests {
    use ravana_core::panel::{COLOURED, NARROWEST, PLAIN, Tone, bottom, visible_width};
    use ravana_core::sheet::Sheet;

    use super::{Start, sound};
    use crate::guard::WIDEST;

    /// The sheet `ravana run --plain` prints before the game's lines on the
    /// reference PC, 80 columns wide and without colour, the lines that end
    /// it left to [`bottom`].
    const START: &str = "\
╭──────────────────────────────────────────────────────────────────────────────╮
│ RAVANA 1.0.0 · starting                              1.0.2.1 · Xbox Series X │
├──────────────────────────────────────────────────────────────────────────────┤
│ graphics  NVIDIA GeForce RTX 5070 Laptop GPU · driver 591.44                 │
│ output    2560x1440 for the 2560x1600 display                                │
│ sound     Speakers (Realtek(R) Audio)                                        │
│ controls  defaults                                                           │
│ game      D:\\Games\\MyDump · the folder ravana.exe is in                      │
│ log       %LOCALAPPDATA%\\Ravana\\logs\\game-1796057086.log                     │
├──────────────────────────────────────────────────────────────────────────────┤
│ the game's lines follow                Ctrl+C here closes the game and saves │";

    /// What the reference PC's run starts the game with.
    fn reference() -> Start {
        Start {
            context: String::from("1.0.2.1 · Xbox Series X"),
            graphics: Some(String::from(
                "NVIDIA GeForce RTX 5070 Laptop GPU · driver 591.44",
            )),
            output: String::from("2560x1440 for the 2560x1600 display"),
            sound: sound(&Ok(Some(String::from("Speakers (Realtek(R) Audio)")))),
            controls: String::from("defaults"),
            game: String::from(r"D:\Games\MyDump · the folder ravana.exe is in"),
            log: String::from(r"%LOCALAPPDATA%\Ravana\logs\game-1796057086.log"),
        }
    }

    /// The sheet before the game's lines on the reference PC, for the
    /// guard over every view.
    pub(crate) fn samples() -> Vec<Sheet> {
        vec![reference().sheet()]
    }

    /// The sheet before the game's lines is the mockup's on the reference
    /// PC, every line as wide as the frame at every width; as lines it
    /// opens with the title and the card; no sound device is a warning.
    #[test]
    fn start_sheet() {
        let start = reference();
        assert_eq!(
            start.sheet().framed(81, &PLAIN).join("\n"),
            format!("{START}\n{}", bottom(80, &PLAIN).join("\n"))
        );
        for width in NARROWEST..=WIDEST {
            for palette in [&COLOURED, &PLAIN] {
                for line in start.sheet().framed(width + 1, palette) {
                    assert_eq!(visible_width(&line), width, "{width}: {line}");
                }
            }
        }
        let lines = start.sheet().lines();
        assert_eq!(
            lines[0],
            "RAVANA 1.0.0 · starting · 1.0.2.1 · Xbox Series X"
        );
        assert_eq!(
            lines[2],
            "graphics  NVIDIA GeForce RTX 5070 Laptop GPU · driver 591.44"
        );
        assert_eq!(
            sound(&Ok(None)),
            [(
                Tone::Warning,
                String::from("no sound device: the game stops at its story load")
            )]
        );
    }
}
