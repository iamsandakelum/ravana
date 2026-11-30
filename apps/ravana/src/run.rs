//! `ravana run`: prepares the game's executable and starts it with Ravana's
//! runtime underneath, in this console: with a live panel on a console
//! that takes one, else with the game's log lines as they come.

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use ravana_core::{Config, Console, Output, logging, relay};
use ravana_loader::{FORMAT_VERSION, RUNTIME_DLL, prepare_executable, prepare_library};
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
    /// Whether Ravana knows the build.
    pub(crate) known: bool,
    /// The game's own libraries prepared beside it.
    pub(crate) libraries: Vec<String>,
}

/// Prepares the game's image, its libraries and the runtime beside them.
///
/// # Errors
///
/// Returns an error when the game folder is not configured, the image
/// cannot be prepared or the runtime library is missing.
pub(crate) fn prepare_game(config: &Config) -> Result<Prepared> {
    let game_dir = config
        .game_dir
        .as_deref()
        .context("no game folder configured: pass --game-dir")?;
    let found = manifest::read(game_dir)?;
    let executable = game_dir.join(&found.executable);
    let hash = identity::hash_file(&executable)
        .with_context(|| format!("reading {}", executable.display()))?;
    let known = identity::identify(&hash);
    let build = known.map_or_else(
        || format!("unknown build {}", &hash[..16]),
        |known| format!("{} {}", known.label, known.version),
    );
    let images = config
        .cache_dir()
        .join("images")
        .join(format!("{}-v{FORMAT_VERSION}", &hash[..16]));
    config.create_dir(&images)?;
    let image = prepare(
        &executable,
        &images.join(&found.executable),
        &found.executable,
    )?;
    let libraries = prepare_libraries(game_dir, &executable, &images)?;
    install_runtime(&images)?;
    Ok(Prepared {
        game_dir: game_dir.to_path_buf(),
        image,
        build,
        known: known.is_some(),
        libraries,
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
/// console that takes one, waits for it, and reports how it ended.
///
/// # Errors
///
/// Returns an error when the game folder is not configured, the image
/// cannot be prepared, the runtime library is missing, or the process
/// cannot be started.
pub(crate) fn run(config: &Config, options: Options) -> Result<ExitCode> {
    match crate::session::surface(options.plain) {
        Some(surface) => crate::session::run(
            config,
            surface,
            crate::session::Options {
                warm: options.warm,
                verbose: options.verbose,
            },
        ),
        None => plain(config, options.warm),
    }
}

/// The game's command: the prepared image `game` in its folder, told where
/// Ravana's home and the game are, the console to imitate, the `output` to
/// make unless it makes its own, and the log `log` to write.
pub(crate) fn game_command(
    config: &Config,
    game: &Prepared,
    output: Option<Output>,
    log: &Path,
) -> Command {
    let mut command = Command::new(&game.image);
    command
        .current_dir(&game.game_dir)
        .env("RAVANA_LOG_FILE", log)
        .env("RAVANA_HOME", &config.home)
        .env("RAVANA_GAME_DIR", &game.game_dir)
        .env("RAVANA_CONSOLE", config.console.key())
        .env_remove("RAVANA_WARM");
    match output {
        Some(output) => command.env("RAVANA_OUTPUT", output.key()),
        None => command.env_remove("RAVANA_OUTPUT"),
    };
    command
}

/// Prepares and starts the game, after building the pipelines not yet
/// built for it unless `warm` is false, with its log lines as they come
/// under a banner; waits for it, and says how it ended.
///
/// # Errors
///
/// Returns an error when the game folder is not configured, the image
/// cannot be prepared, the runtime library is missing, or the process
/// cannot be started.
fn plain(config: &Config, warm: bool) -> Result<ExitCode> {
    let game = prepare_game(config)?;
    if warm {
        let _ = crate::warm::before_play(config, &game, false);
    }
    let (output, _, shown) = output(config, game.known);
    config.create_dir(&config.logs_dir())?;
    let log = config
        .logs_dir()
        .join(format!("game-{}.log", unix_seconds()));
    let mut command = game_command(config, &game, output, &log);
    let Prepared {
        game_dir,
        image: prepared,
        build,
        libraries,
        ..
    } = game;
    let game_dir = game_dir.as_path();
    let _ = ravana_sys::console::enable_colour();
    eprint!(
        "{}",
        logging::banner(
            &format!("RAVANA {}", env!("CARGO_PKG_VERSION")),
            &[
                ("build", build),
                ("console", config.console.name().to_owned()),
                ("game", game_dir.display().to_string()),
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
        .with_context(|| format!("waiting for {}", prepared.display()))?;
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

/// The prepared executable at `target`, made from `original` unless it is
/// already there.
///
/// # Errors
///
/// Returns an error when the original cannot be read or prepared, or the
/// result cannot be written.
fn prepare(original: &Path, target: &Path, module: &str) -> Result<PathBuf> {
    if target.is_file() {
        return Ok(target.to_path_buf());
    }
    let bytes =
        std::fs::read(original).with_context(|| format!("reading {}", original.display()))?;
    let (prepared, _) = prepare_executable(&bytes, module)?;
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

/// Puts the runtime library into `images`: the copy built into this program
/// in a single-file build, else the library and its symbols from beside
/// this program.
///
/// # Errors
///
/// Returns an error when the library is missing or cannot be written.
fn install_runtime(images: &Path) -> Result<()> {
    if let Some(bytes) = EMBEDDED_RUNTIME {
        let target = images.join(RUNTIME_DLL);
        let current = std::fs::read(&target).is_ok_and(|existing| existing == bytes);
        if !current {
            std::fs::write(&target, bytes)
                .with_context(|| format!("writing {}", target.display()))?;
        }
        return Ok(());
    }
    let program = std::env::current_exe().context("locating ravana.exe")?;
    let folder = program.parent().context("ravana.exe has no folder")?;
    let library = folder.join(RUNTIME_DLL);
    if !library.is_file() {
        bail!(
            "{RUNTIME_DLL} is missing beside ravana.exe; build the whole workspace with \
             `cargo build --release`"
        );
    }
    std::fs::copy(&library, images.join(RUNTIME_DLL))
        .with_context(|| format!("copying {}", library.display()))?;
    let symbols = library.with_extension("pdb");
    if symbols.is_file() {
        std::fs::copy(&symbols, images.join(RUNTIME_DLL).with_extension("pdb"))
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
