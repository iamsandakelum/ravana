//! `ravana run`: prepares the game's executable and starts it with Ravana's
//! runtime underneath, in this console: with a live panel on a console
//! that takes one, else with the game's log lines as they come.

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use ravana_core::display::DisplayMode;
use ravana_core::panel::{Mark, Surface};
use ravana_core::{Config, Console, Output, logging, relay};
use ravana_loader::{Runtime, prepare_executable, prepare_library};
use ravana_sys::console::Stream;
use ravana_title::{identity, manifest};

/// The game made ready to start: its folder, its prepared image with the
/// runtime beside it, and what the banner tells of them.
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
    /// Prints the game's log lines above the live panel.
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
/// `[graphics]` settings, a window when one is asked for and the frame
/// rate when it is not the game's own, each where Ravana's own environment
/// does not set it, and the log `log` to write.
pub(crate) fn game_command(
    config: &Config,
    game: &Prepared,
    output: Option<Output>,
    log: &Path,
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
        .chain(rate.map(|value| ("RAVANA_FRAME_INTERVAL_MS", value)));
    for (variable, value) in asked {
        if std::env::var_os(variable).is_none() {
            command.env(variable, value);
        }
    }
    command
}

/// Prepares and starts the game, after building the pipelines not yet
/// built for it unless `warm` is false, with its log lines as they come
/// under a banner that names the `controls` in use; waits for it, and says
/// how it ended.
///
/// # Errors
///
/// Returns an error when the game folder is not configured, the image
/// cannot be prepared, the runtime library is missing, or the process
/// cannot be started.
fn plain(config: &Config, warm: bool, controls: &str) -> Result<ExitCode> {
    let game = prepare_game(config)?;
    if let Some((mark, text)) = game.renewed.row() {
        crate::terminal::note(mark, &text, true);
    }
    if warm {
        let _ = crate::warm::before_play(config, &game, false);
    }
    let (output, _, shown) = output(config, game.known);
    config.create_dir(&config.logs_dir())?;
    logging::prune(&config.logs_dir());
    let log = config
        .logs_dir()
        .join(format!("game-{}.log", unix_seconds()));
    let mut command = game_command(config, &game, output, &log);
    let Prepared {
        image: prepared,
        build,
        libraries,
        ..
    } = game;
    let _ = ravana_sys::console::enable_colour();
    eprint!(
        "{}",
        logging::banner(
            &format!("RAVANA {}", env!("CARGO_PKG_VERSION")),
            &[
                ("build", build),
                ("console", config.console.name().to_owned()),
                ("controls", controls.to_owned()),
                ("game", crate::locate::shown(config)),
                ("image", prepared.display().to_string()),
                ("libraries", libraries.join(", ")),
                ("log", log.display().to_string()),
                ("output", shown),
                ("sound", sound()),
            ],
        )
    );
    let mut game = command
        .env_remove(relay::ENV)
        .spawn()
        .with_context(|| format!("starting {}", prepared.display()))?;
    ravana_sys::console::hold_interrupts();
    let status = game
        .wait()
        .with_context(|| format!("waiting for {}", prepared.display()));
    ravana_sys::accessibility::restore(&ravana_input::accessibility_record(&config.home));
    let status = status?;
    let code = status.code().unwrap_or(-1);
    eprintln!("\n{}", crate::session::describe_exit(code));
    Ok(if code == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

/// The output the game is to make, the size it makes its picture at, and
/// what the banner says of it: the setting made definite by the main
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

/// Where the game's sound will play, for the banner: the game waits for
/// ever at its story load when Windows has no playback device.
fn sound() -> String {
    match ravana_sys::audio::default_playback() {
        Ok(Some(name)) if !name.is_empty() => name,
        Ok(Some(_)) => String::from("a playback device"),
        Ok(None) => String::from(
            "NONE: the game stops at its story load; turn a playback device on in Windows",
        ),
        Err(error) => format!("not known ({error})"),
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
