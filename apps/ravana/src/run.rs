//! `ravana run`: prepares the game's executable and starts it with Ravana's
//! runtime underneath, in this console: with a live panel on a console
//! that takes one, else after a sheet of what it starts with, with the
//! game's log lines as they come and its ending in the panel's words.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use ravana_core::choices;
use ravana_core::display::DisplayMode;
use ravana_core::graphics::CardFacts;
use ravana_core::monitor::Monitor;
use ravana_core::output::Hud;
use ravana_core::panel::{self, Mark, Piece, Surface, Tone};
use ravana_core::sheet::{Row, Sheet};
use ravana_core::switches::{Flag, Rule};
use ravana_core::{Config, Console, Output, logging, relay};
use ravana_loader::{IMAGE_FORMAT, RUNTIME_LIBRARY, prepare_executable, prepare_library};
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
}

/// Ravana's icon, filed in the executable it prepares.
const ICON: &[u8] = include_bytes!("../ravana.ico");

/// Prepares the game's image, its libraries and the runtime beside them.
///
/// # Errors
///
/// Returns an error when no folder holding the game was named or found, the
/// image cannot be prepared or the runtime library is missing.
pub(crate) fn prepare_game(config: &Config) -> Result<Prepared> {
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
    let images = image_folder(&config.cache_dir().join("images"), &hash);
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
        hash,
        known: known.is_some(),
        libraries,
    })
}

/// The folder of the game's prepared image under `images`, named by the
/// digest of the game's executable, `hash`, and the prepared layout's format
/// together, so a new format prepares the image again. A folder of the
/// earlier naming, the digest's start with the format as a suffix, takes the
/// name when its format is this one, and is deleted otherwise, as no build
/// uses it again.
fn image_folder(images: &Path, hash: &str) -> PathBuf {
    let name = blake3::hash(format!("{hash}/{IMAGE_FORMAT}").as_bytes()).to_hex();
    let folder = images.join(&name[..16]);
    let format = IMAGE_FORMAT.to_string();
    let Ok(entries) = std::fs::read_dir(images) else {
        return folder;
    };
    for entry in entries.flatten() {
        let file_name = entry.file_name();
        let Some(earlier) = file_name
            .to_str()
            .and_then(|name| name.strip_prefix(&hash[..16]))
            .and_then(|rest| rest.strip_prefix("-v"))
        else {
            continue;
        };
        if earlier == format && !folder.exists() {
            let _ = std::fs::rename(entry.path(), &folder);
        } else {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
    folder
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
/// Ravana has its console to itself, `alone`. The BCPack tables are looked
/// for first while they are not here, [`crate::tables::ensure`], and the
/// start refused with what to do, on a sheet, while they still are not.
///
/// # Errors
///
/// Returns [`crate::controls::Mistakes`] when `[controls]` has mistakes;
/// an error when the BCPack tables are not here, which is
/// [`crate::stopped::Shown`] when its sheet showed it;
/// an error when the game folder is not configured, the image cannot be
/// prepared, the runtime library is missing, or the process cannot be
/// started, which is [`crate::stopped::Shown`] when the panel showed it.
pub(crate) fn run(config: &Config, options: Options, alone: bool) -> Result<ExitCode> {
    if crate::tables::ensure(config) == crate::tables::Found::Missing {
        let error = anyhow::anyhow!("{}", crate::tables::refused(config));
        if matches!(
            crate::terminal::surface(Stream::Error, options.plain),
            Surface::Console { .. }
        ) && crate::terminal::print(
            &crate::tables::refusal(config, alone),
            Stream::Error,
            options.plain,
        )
        .is_ok()
        {
            return Err(anyhow::Error::new(crate::stopped::Shown(error)));
        }
        return Err(error);
    }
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
/// variables of [`settings_environment`] and [`monitor_environment`] where
/// Ravana's own environment does not set them, the folder of NVIDIA's crash dump library when it
/// lies beside `ravana.exe`, [`aftermath_beside`], the folder of `ravana.exe`
/// for the mods beside it, the log `log` to write,
/// and whether its lines on the console are in `colour`.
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
    let mut asked = settings_environment(config, card_facts(config));
    asked.extend(monitor_environment(config, &ravana_d3d::probe::monitors()));
    let given = unset(asked, |variable| std::env::var_os(variable).is_some());
    command.envs(given);
    let program = std::env::current_exe().ok();
    if let Some(folder) = program.as_deref().and_then(Path::parent) {
        command.env("RAVANA_PROGRAM_DIR", folder);
    }
    let environment = |name: &str| std::env::var_os(name);
    if let Some((variable, folder)) = aftermath_beside(environment, program.as_deref()) {
        command.env(variable, folder);
    }
    command
}

/// The folder of `program`, `ravana.exe`, as `RAVANA_AFTERMATH_PATH` for
/// the game, when `environment` asks for the card driver's crash dumps
/// with `RAVANA_AFTERMATH`, names no folder of NVIDIA's library and the
/// library lies beside `ravana.exe`; none otherwise, and the game looks in
/// the folder `ravana get aftermath` fills.
pub(crate) fn aftermath_beside(
    environment: impl Fn(&str) -> Option<OsString>,
    program: Option<&Path>,
) -> Option<(&'static str, PathBuf)> {
    let set = |name: &str| {
        environment(name).is_some_and(|text| !text.to_string_lossy().trim().is_empty())
    };
    if !set("RAVANA_AFTERMATH") || set("RAVANA_AFTERMATH_PATH") {
        return None;
    }
    let folder = program?.parent()?;
    folder
        .join(crate::get::AFTERMATH_LIBRARY)
        .is_file()
        .then(|| ("RAVANA_AFTERMATH_PATH", folder.to_path_buf()))
}

/// What the fill light for dark areas takes beside the dark areas' share:
/// reflections whose rays found nothing given the whole estimate in place
/// of the sky. The light the air scatters is left as the game makes it
/// (`RAVANA_AMBIENT_AIR` unset), as smoke and other particles are drawn
/// with it too.
const FILL_LIGHT: [(&str, &str); 1] = [("RAVANA_AMBIENT_SPECULAR", "1")];

/// `RAVANA_GAME_SETTINGS` for the game's own settings the `[game]` table
/// of the file `config` was read from holds, `key=value` pairs apart by
/// commas in the order of their keys; none when it holds none or there is
/// no file.
pub(crate) fn game_settings(config: &Config) -> Option<String> {
    let settings = ravana_core::config::game_settings(config.source.as_deref()?).ok()?;
    let pairs: Vec<String> = settings
        .iter()
        .map(|(key, value)| format!("{key}={value}"))
        .collect();
    (!pairs.is_empty()).then(|| pairs.join(","))
}

/// What Ravana's upscaling choices are read against at a start: this PC's
/// card, its RTX series, whether it is an AMD card and its own memory, and
/// which of DLSS's and AMD FSR's files are in `config`'s extras.
pub(crate) fn card_facts(config: &Config) -> CardFacts {
    crate::pc::Pc::look().facts(&crate::get::kept(config))
}

/// The variables the game's process takes for `config`'s settings: the
/// `[graphics]` settings, the upscaling left to Ravana and the frame
/// generation held to what `card` makes with the files here, variable
/// refresh, a window when one is asked for, the menus and HUD at 16:9 when
/// asked for, the frame rate when it is not the game's own, the game's own
/// settings `[game]` holds,
/// the book of created pipelines the runtime keeps for `ravana warm`, and
/// the fill light's haze and reflections.
pub(crate) fn settings_environment(
    config: &Config,
    card: CardFacts,
) -> Vec<(&'static str, String)> {
    let window = (config.display == DisplayMode::Windowed).then(|| String::from("1"));
    let hud = (config.hud == Hud::Console).then(|| String::from("0"));
    let rate = config.frame_rate.interval_ms().map(str::to_owned);
    config
        .graphics
        .environment(card)
        .into_iter()
        .chain([("RAVANA_VRR", config.vrr.key().to_owned())])
        .chain(window.map(|value| ("RAVANA_WINDOWED", value)))
        .chain(hud.map(|value| ("RAVANA_HUD_SHAPE", value)))
        .chain(rate.map(|value| ("RAVANA_FRAME_INTERVAL_MS", value)))
        .chain(game_settings(config).map(|value| ("RAVANA_GAME_SETTINGS", value)))
        .chain([("RAVANA_PIPELINE_BOOK", String::from("1"))])
        .chain(
            FILL_LIGHT
                .iter()
                .map(|&(variable, value)| (variable, value.to_owned())),
        )
        .collect()
}

/// The variables the game's process takes for `config`'s monitor among
/// `monitors`: the monitor `[game] monitor` names, and the resolution and
/// refresh rate asked of it only while it is connected and has them, as
/// they belong to the monitor they were chosen for.
pub(crate) fn monitor_environment(
    config: &Config,
    monitors: &[Monitor],
) -> Vec<(&'static str, String)> {
    let placed = choices::placement(config, monitors);
    config
        .monitor
        .as_ref()
        .map(|wanted| ("RAVANA_MONITOR", wanted.to_string()))
        .into_iter()
        .chain(
            placed
                .resolution
                .map(|size| ("RAVANA_RESOLUTION", size.to_string())),
        )
        .chain(
            placed
                .refresh
                .map(|hertz| ("RAVANA_REFRESH", hertz.to_string())),
        )
        .collect()
}

/// The variables of `asked` that Ravana's own environment, as `set` says
/// of each, does not set: a variable already set there wins, and the
/// started process takes it from Ravana's.
pub(crate) fn unset(
    asked: Vec<(&'static str, String)>,
    set: impl Fn(&str) -> bool,
) -> Vec<(&'static str, String)> {
    asked
        .into_iter()
        .filter(|(variable, _)| !set(variable))
        .collect()
}

/// `RAVANA_WARM_ONLY=1`: `ravana run --plain` ends after the warm before
/// play and starts no game, so a start's warm on a home can be checked
/// on its own.
static WARM_ONLY: Flag = Flag::new("RAVANA_WARM_ONLY", Rule::OnlyIfOne);

/// Prepares and starts the game, after building the pipelines not yet
/// built for it, told in lines, unless `warm` is false; prints the sheet of
/// what it starts with on standard error, framed on a console, the
/// `controls` in use among it; then the game's log lines come as the game
/// writes them, coloured as that console takes; waits for the game, and
/// says how it ended in the panel's words with where every line is. With
/// `RAVANA_WARM_ONLY=1` it ends after the warm.
///
/// # Errors
///
/// Returns an error when the game folder is not configured, the image
/// cannot be prepared, the runtime library is missing, the log cannot be
/// written or the process cannot be started.
fn plain(config: &Config, warm: bool, controls: &str) -> Result<ExitCode> {
    let game = prepare_game(config)?;
    let ahead = warm.then(|| crate::warm::before_play_in_lines(config, &game));
    if let Some(crate::warm::Ahead::Failed(reason)) = &ahead {
        crate::terminal::note(
            Mark::Warning,
            &format!("pipelines were not built ahead: {reason} · they are built as the game asks"),
            false,
        );
    }
    if WARM_ONLY.on() {
        return Ok(ExitCode::SUCCESS);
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
    if let Some(ahead) = &ahead {
        crate::session::write_warm(&log, ahead)?;
    }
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
/// what the run says of it: the setting made definite by the chosen
/// monitor's mode, else the main display's, for the run to say; auto
/// itself handed to the game, whose process resolves it against the
/// monitor it goes on as it opens, so a monitor unplugged after the
/// launcher read it leaves no size made for it. A Series S and a build
/// Ravana does not know make their own.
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
    let monitors = ravana_d3d::probe::monitors();
    let display = choices::placement(config, &monitors)
        .size()
        .or_else(ravana_d3d::probe::main_display);
    let output = config.output.resolve(display);
    let (width, height) = output.size().unwrap_or((3840, 2160));
    let why = match (config.output, display) {
        (Output::Auto, Some((shown_width, shown_height))) => {
            format!("for the {shown_width}x{shown_height} display")
        }
        (Output::Auto, None) => String::from("as no display was found"),
        (setting, _) => format!("as set ({setting})"),
    };
    let handed = if config.output == Output::Auto {
        Output::Auto
    } else {
        output
    };
    (Some(handed), output, format!("{width}x{height} {why}"))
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

/// The prepared executable at `target`, bound to the runtime, made from
/// `original` unless it is already there.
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
    let (prepared, _) = prepare_executable(&bytes, module, Some(ICON))?;
    let partial = target.with_extension("partial");
    std::fs::write(&partial, prepared).with_context(|| format!("writing {}", partial.display()))?;
    publish(&partial, target).with_context(|| format!("publishing {}", target.display()))?;
    Ok(target.to_path_buf())
}

/// How many times [`publish`] tries to move a written file into place.
const PUBLISH_TRIES: u32 = 40;

/// How long [`publish`] waits between its tries.
const PUBLISH_WAIT: std::time::Duration = std::time::Duration::from_millis(250);

/// Moves the file written at `partial` to `target`. A file just written is
/// often held for a moment by a virus scanner reading it, and the move is
/// refused as access denied until it lets go, so the move is tried again
/// for up to ten seconds; then the bytes are copied to `target` and the
/// written file removed. A `target` already there, put by another start
/// into the same folder of the same image, is kept and the written file
/// removed, so a game running from it is never disturbed.
///
/// # Errors
///
/// Returns the last error when neither the move nor the copy succeeds.
fn publish(partial: &Path, target: &Path) -> std::io::Result<()> {
    let mut last = None;
    for _ in 0..PUBLISH_TRIES {
        if target.is_file() {
            let _ = std::fs::remove_file(partial);
            return Ok(());
        }
        match std::fs::rename(partial, target) {
            Ok(()) => return Ok(()),
            Err(error) => last = Some(error),
        }
        std::thread::sleep(PUBLISH_WAIT);
    }
    match std::fs::copy(partial, target) {
        Ok(_) => {
            let _ = std::fs::remove_file(partial);
            Ok(())
        }
        Err(error) => Err(last.unwrap_or(error)),
    }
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
            publish(&partial, &target)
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

/// Puts the runtime library into `images`: the copy built into this
/// program in a single-file build, else the library and its symbols from
/// beside this program.
///
/// # Errors
///
/// Returns an error when the library is missing or cannot be written.
fn install_runtime(images: &Path) -> Result<()> {
    let name = RUNTIME_LIBRARY;
    if let Some(bytes) = EMBEDDED_RUNTIME {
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
    use std::path::PathBuf;

    use ravana_core::graphics::{CardFacts, RtxSeries};
    use ravana_core::monitor::{Resolution, Wanted};
    use ravana_core::panel::{COLOURED, NARROWEST, PLAIN, Tone, bottom, visible_width};
    use ravana_core::sheet::Sheet;

    use super::{
        IMAGE_FORMAT, Start, aftermath_beside, game_settings, image_folder, monitor_environment,
        publish, settings_environment, sound, unset,
    };
    use crate::guard::WIDEST;
    use crate::launch::model::tests::{config, panel, studio};

    /// The game is told `ravana.exe`'s folder for NVIDIA's crash dump
    /// library only when the dumps are asked for, no folder of the library
    /// is named, and the library lies beside `ravana.exe`.
    #[test]
    fn names_the_crash_dump_library_beside() {
        let folder =
            std::env::temp_dir().join(format!("ravana-aftermath-beside-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let program = folder.join("ravana.exe");
        let given = |names: &'static [(&'static str, &'static str)]| {
            move |name: &str| {
                names
                    .iter()
                    .find(|(asked, _)| *asked == name)
                    .map(|(_, value)| std::ffi::OsString::from(value))
            }
        };
        let asked: &[(&str, &str)] = &[("RAVANA_AFTERMATH", r"D:\dumps")];
        assert_eq!(aftermath_beside(given(asked), Some(&program)), None);
        std::fs::write(folder.join("GFSDK_Aftermath_Lib.x64.dll"), b"stand-in").unwrap();
        assert_eq!(
            aftermath_beside(given(asked), Some(&program)),
            Some(("RAVANA_AFTERMATH_PATH", folder.clone()))
        );
        assert_eq!(aftermath_beside(given(&[]), Some(&program)), None);
        let blank: &[(&str, &str)] = &[("RAVANA_AFTERMATH", " ")];
        assert_eq!(aftermath_beside(given(blank), Some(&program)), None);
        let named: &[(&str, &str)] = &[
            ("RAVANA_AFTERMATH", r"D:\dumps"),
            ("RAVANA_AFTERMATH_PATH", r"D:\tools"),
        ];
        assert_eq!(aftermath_beside(given(named), Some(&program)), None);
        assert_eq!(aftermath_beside(given(asked), None), None);
        let _ = std::fs::remove_dir_all(&folder);
    }

    /// The sheet `ravana run --plain` prints before the game's lines on the
    /// reference PC, 80 columns wide and without colour, the lines that end
    /// it left to [`bottom`].
    const START: &str = "\
╭──────────────────────────────────────────────────────────────────────────────╮
│ RAVANA 0.7.0-beta1 · starting                        1.0.2.1 · Xbox Series X │
├──────────────────────────────────────────────────────────────────────────────┤
│ graphics  NVIDIA GeForce RTX 5070 Laptop GPU · driver 621.47                 │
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
                "NVIDIA GeForce RTX 5070 Laptop GPU · driver 621.47",
            )),
            output: String::from("2560x1440 for the 2560x1600 display"),
            sound: sound(&Ok(Some(String::from("Speakers (Realtek(R) Audio)")))),
            controls: String::from("defaults"),
            game: String::from(r"D:\Games\MyDump · the folder ravana.exe is in"),
            log: String::from(r"%LOCALAPPDATA%\Ravana\logs\game-1796057086.log"),
        }
    }

    /// Every one of the game's own settings Ravana offers has a group, a
    /// line on what it changes and, where its Series X value is known, that
    /// value among its choices; every choice of every setting written into
    /// `[game]` by the settings writer reads back as the same choice and
    /// reaches the game in `RAVANA_GAME_SETTINGS`, which a variable already
    /// set in Ravana's own environment wins over; a file without them gives
    /// none.
    #[test]
    fn game_settings_round_trip_through_the_file() {
        use ravana_core::settings::{Change, quoted, save};
        use ravana_title::hooks::{Group, offered};
        let offered = offered();
        for setting in offered {
            assert!(Group::ALL.contains(&setting.group));
            assert!(!setting.about.is_empty(), "{}", setting.key);
            if let Some(text) = setting.series_x {
                assert!(setting.choice(text).is_some(), "{}", setting.key);
            }
        }
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("ravana.toml");
        let load = || {
            ravana_core::Config::load(&ravana_core::ConfigOverrides {
                config_file: Some(file.clone()),
                home: Some(folder.path().to_path_buf()),
                ..ravana_core::ConfigOverrides::default()
            })
            .unwrap()
        };
        std::fs::write(&file, "[game]\nconsole = \"series-x\"\n").unwrap();
        assert_eq!(game_settings(&load()), None);
        let most = offered.iter().map(|s| s.choices.len()).max().unwrap();
        for round in 0..most {
            let pick = |setting: &ravana_title::hooks::GameSetting| {
                setting.choices[round % setting.choices.len()]
            };
            let changes: Vec<Change> = offered
                .iter()
                .map(|setting| Change::set("game", setting.key, quoted(pick(setting).text)))
                .collect();
            save(&file, &changes, None).unwrap();
            let read = ravana_core::config::game_settings(&file).unwrap();
            for setting in offered {
                let back = read.get(setting.key).and_then(|text| setting.choice(text));
                assert_eq!(back, Some(pick(setting)), "{}", setting.key);
            }
            let given = settings_environment(&load(), CardFacts::default());
            let (_, pairs) = given
                .iter()
                .find(|(variable, _)| *variable == "RAVANA_GAME_SETTINGS")
                .unwrap();
            assert_eq!(pairs.split(',').count(), offered.len());
            let kept = unset(given.clone(), |variable| variable == "RAVANA_GAME_SETTINGS");
            assert_eq!(kept.len(), given.len() - 1);
        }
    }

    /// The game is handed the monitor `[game] monitor` names, and the
    /// resolution and refresh rate set for it while it is connected and
    /// lists them; nothing for the game left on Windows' main display at its
    /// desktop mode; and a variable already set in Ravana's own environment
    /// wins.
    #[test]
    fn hands_the_game_its_monitor() {
        let monitors = [panel(), studio()];
        let mut config = config(PathBuf::from("home"));
        assert_eq!(monitor_environment(&config, &monitors), []);
        let studio = "Studio 27 (ABC1234#A1B2C3D4)";
        config.monitor = Some(Wanted::Id(studio.parse().unwrap()));
        config.resolution = Some(Resolution {
            width: 2560,
            height: 1440,
        });
        config.refresh = Some(60);
        let given = monitor_environment(&config, &monitors);
        assert_eq!(
            given,
            [
                ("RAVANA_MONITOR", String::from(studio)),
                ("RAVANA_RESOLUTION", String::from("2560x1440")),
                ("RAVANA_REFRESH", String::from("60")),
            ]
        );
        assert_eq!(
            unset(given, |variable| variable == "RAVANA_RESOLUTION").len(),
            2
        );
        config.refresh = Some(144);
        assert!(
            monitor_environment(&config, &monitors)
                .iter()
                .all(|(variable, _)| *variable != "RAVANA_REFRESH")
        );
    }

    /// A monitor saved with its mode, then not connected, hands the game its
    /// identity alone, so the game goes on the main display at its desktop
    /// mode, though the main display lists the saved 1920x1080 at 60 Hz.
    #[test]
    fn a_saved_monitor_gone_drops_its_mode() {
        let monitors = [panel()];
        assert!(
            monitors[0]
                .modes
                .iter()
                .any(|mode| (mode.width, mode.height, mode.hertz) == (1920, 1080, 60))
        );
        let mut config = config(PathBuf::from("home"));
        let studio = "Studio 27 (ABC1234#A1B2C3D4)";
        config.monitor = Some(Wanted::Id(studio.parse().unwrap()));
        config.resolution = Some(Resolution {
            width: 1920,
            height: 1080,
        });
        config.refresh = Some(60);
        assert_eq!(
            monitor_environment(&config, &monitors),
            [("RAVANA_MONITOR", String::from(studio))]
        );
    }

    /// Case 4 of spec 15, the game's part: `[game] vrr = "off"` gives the
    /// game `RAVANA_VRR=off`, nothing set gives `auto`, and a `RAVANA_VRR`
    /// already set in Ravana's own environment wins over the file, the game
    /// taking it from Ravana's; the graphics settings' three come always,
    /// the upscaling left to Ravana told as what it chooses: on an RTX card
    /// with DLSS's files DLSS Performance with 8 GB of its own and DLSS
    /// Balanced with 12 GB or memory not known, on an AMD card with FSR's
    /// files FSR Performance with 8 GB, else the game's own, and one set as
    /// it is, on the 8 GB card too.
    #[test]
    fn tells_the_game_variable_refresh() {
        let folder = tempfile::tempdir().unwrap();
        let read = |text: &str| {
            let file = folder.path().join("ravana.toml");
            std::fs::write(&file, text).unwrap();
            ravana_core::Config::load(&ravana_core::ConfigOverrides {
                config_file: Some(file),
                home: Some(folder.path().to_path_buf()),
                ..ravana_core::ConfigOverrides::default()
            })
            .unwrap()
        };
        let given = settings_environment(&read(""), CardFacts::default());
        assert!(given.contains(&("RAVANA_VRR", String::from("auto"))));
        assert!(given.contains(&("RAVANA_UPSCALING", String::from("game"))));
        let amd = CardFacts {
            amd: true,
            memory: 8 << 30,
            fsr: true,
            ..CardFacts::default()
        };
        assert!(
            settings_environment(&read(""), amd)
                .contains(&("RAVANA_UPSCALING", String::from("fsr-performance")))
        );
        let upscaling = |text: &str, series: RtxSeries, dlss: bool, card_bytes: u64| {
            let card = CardFacts {
                series,
                memory: card_bytes,
                dlss,
                ..CardFacts::default()
            };
            settings_environment(&read(text), card)
                .into_iter()
                .find(|(variable, _)| *variable == "RAVANA_UPSCALING")
                .map(|(_, value)| value)
        };
        assert_eq!(
            upscaling("", RtxSeries::Fifty, true, 8 << 30).as_deref(),
            Some("dlss-performance")
        );
        assert_eq!(
            upscaling("", RtxSeries::Fifty, true, 12 << 30).as_deref(),
            Some("dlss-balanced")
        );
        assert_eq!(
            upscaling("", RtxSeries::Fifty, true, 0).as_deref(),
            Some("dlss-balanced")
        );
        assert_eq!(
            upscaling("", RtxSeries::Fifty, false, 8 << 30).as_deref(),
            Some("game")
        );
        assert_eq!(
            upscaling(
                "[graphics]\nupscaling = \"game\"\n",
                RtxSeries::Fifty,
                true,
                8 << 30
            )
            .as_deref(),
            Some("game")
        );
        assert_eq!(
            upscaling(
                "[graphics]\nupscaling = \"dlss-balanced\"\n",
                RtxSeries::Fifty,
                true,
                8 << 30
            )
            .as_deref(),
            Some("dlss-balanced")
        );
        let given = settings_environment(&read("[game]\nvrr = \"off\"\n"), CardFacts::default());
        assert!(given.contains(&("RAVANA_VRR", String::from("off"))));
        let kept = unset(given.clone(), |variable| variable == "RAVANA_VRR");
        assert!(kept.iter().all(|(variable, _)| *variable != "RAVANA_VRR"));
        assert_eq!(kept.len(), given.len() - 1);
    }

    /// `[game] hud = "16:9"` gives the game `RAVANA_HUD_SHAPE=0`, its menus
    /// and HUD at the console's 16:9 in the middle; wide, the default, gives
    /// nothing, the runtime's own default.
    #[test]
    fn tells_the_game_the_hud() {
        let folder = tempfile::tempdir().unwrap();
        let told = |text: &str| {
            let file = folder.path().join("ravana.toml");
            std::fs::write(&file, text).unwrap();
            let config = ravana_core::Config::load(&ravana_core::ConfigOverrides {
                config_file: Some(file),
                home: Some(folder.path().to_path_buf()),
                ..ravana_core::ConfigOverrides::default()
            })
            .unwrap();
            settings_environment(&config, CardFacts::default())
                .into_iter()
                .find(|(variable, _)| *variable == "RAVANA_HUD_SHAPE")
                .map(|(_, value)| value)
        };
        assert_eq!(told("[game]\nhud = \"16:9\"\n").as_deref(), Some("0"));
        assert_eq!(told("[game]\nhud = \"wide\"\n"), None);
        assert_eq!(told(""), None);
    }

    /// The game is told the sharpening as a strength, the one left to
    /// Ravana 0 whatever the upscaling that runs, DLSS, Ravana's choice on
    /// an RTX card with DLSS's files or DLAA set, as the game's own
    /// upscaler, FSR or no files; one saved wins, off staying off with
    /// DLSS.
    #[test]
    fn tells_the_game_the_sharpening() {
        let folder = tempfile::tempdir().unwrap();
        let told = |text: &str, series: RtxSeries, dlss: bool| {
            let file = folder.path().join("ravana.toml");
            std::fs::write(&file, text).unwrap();
            let config = ravana_core::Config::load(&ravana_core::ConfigOverrides {
                config_file: Some(file),
                home: Some(folder.path().to_path_buf()),
                ..ravana_core::ConfigOverrides::default()
            })
            .unwrap();
            let card = CardFacts {
                series,
                dlss,
                ..CardFacts::default()
            };
            settings_environment(&config, card)
                .into_iter()
                .find(|(variable, _)| *variable == "RAVANA_SHARPENING")
                .map(|(_, value)| value)
        };
        assert_eq!(told("", RtxSeries::Fifty, true).as_deref(), Some("0"));
        assert_eq!(told("", RtxSeries::Fifty, false).as_deref(), Some("0"));
        let dlaa = "[graphics]\nupscaling = \"dlaa\"\n";
        assert_eq!(told(dlaa, RtxSeries::None, false).as_deref(), Some("0"));
        let game = "[graphics]\nupscaling = \"game\"\n";
        assert_eq!(told(game, RtxSeries::Fifty, true).as_deref(), Some("0"));
        let fsr = "[graphics]\nupscaling = \"fsr-quality\"\n";
        assert_eq!(told(fsr, RtxSeries::Fifty, true).as_deref(), Some("0"));
        let off = "[graphics]\nupscaling = \"dlss-quality\"\nsharpening = \"off\"\n";
        assert_eq!(told(off, RtxSeries::Fifty, true).as_deref(), Some("0"));
        let saved = "[graphics]\nupscaling = \"game\"\nsharpening = 0.75\n";
        assert_eq!(told(saved, RtxSeries::Fifty, true).as_deref(), Some("0.75"));
    }

    /// Each rate of the frame-rate ladder from `ravana.toml` to the game's
    /// own frame-rate reads: 30 gives the game no interval and keeps its
    /// own pace, the start's variables as they were; 40, 60, 90 and 120
    /// give the intervals whose rates the title's reads then take; and
    /// unlimited gives 0, the title's own no limit. No rate gives the game
    /// a rate of its own beside the interval.
    #[test]
    fn tells_the_game_the_frame_rate() {
        use ravana_core::display::FrameRate;
        let folder = tempfile::tempdir().unwrap();
        let read = |text: &str| {
            let file = folder.path().join("ravana.toml");
            std::fs::write(&file, text).unwrap();
            ravana_core::Config::load(&ravana_core::ConfigOverrides {
                config_file: Some(file),
                home: Some(folder.path().to_path_buf()),
                ..ravana_core::ConfigOverrides::default()
            })
            .unwrap()
        };
        let interval = |given: &[(&str, String)]| {
            given
                .iter()
                .find(|(variable, _)| *variable == "RAVANA_FRAME_INTERVAL_MS")
                .map(|(_, value)| value.clone())
        };
        let rates: Vec<Option<u32>> = FrameRate::ALL
            .iter()
            .map(|rate| {
                let given = settings_environment(
                    &read(&format!("[game]\nframe_rate = {}\n", rate.toml())),
                    CardFacts::default(),
                );
                assert!(
                    given
                        .iter()
                        .all(|(variable, _)| *variable != "RAVANA_TITLE_FPS")
                );
                interval(&given).and_then(|text| {
                    let asked = ravana_loader::patch::rate::interval(&text)?;
                    ravana_loader::patch::rate::rate(asked, None)
                })
            })
            .collect();
        assert_eq!(
            rates,
            [None, Some(40), Some(60), Some(90), Some(120), Some(0)]
        );
        assert_eq!(
            settings_environment(&read(""), CardFacts::default()),
            settings_environment(&read("[game]\nframe_rate = 30\n"), CardFacts::default())
        );
    }

    /// The fill light for dark areas takes `[graphics] dark_areas`, 0.8
    /// when it is not set and off at 0, with reflections given the whole
    /// estimate either way and no haze ceiling, the air's light left as the
    /// game makes it; a share set in Ravana's own environment wins over the
    /// file.
    #[test]
    fn tells_the_game_the_fill_light() {
        let folder = tempfile::tempdir().unwrap();
        let read = |text: &str| {
            let file = folder.path().join("ravana.toml");
            std::fs::write(&file, text).unwrap();
            ravana_core::Config::load(&ravana_core::ConfigOverrides {
                config_file: Some(file),
                home: Some(folder.path().to_path_buf()),
                ..ravana_core::ConfigOverrides::default()
            })
            .unwrap()
        };
        let share = |given: &[(&str, String)]| {
            given
                .iter()
                .find(|(variable, _)| *variable == "RAVANA_AMBIENT")
                .map(|(_, value)| value.clone())
        };
        let given = settings_environment(&read(""), CardFacts::default());
        assert_eq!(share(&given).as_deref(), Some("0.8"));
        assert!(
            !given
                .iter()
                .any(|(variable, _)| *variable == "RAVANA_AMBIENT_AIR")
        );
        assert!(given.contains(&("RAVANA_AMBIENT_SPECULAR", String::from("1"))));
        let off = settings_environment(&read("[graphics]\ndark_areas = 0\n"), CardFacts::default());
        assert_eq!(share(&off).as_deref(), Some("off"));
        assert!(off.contains(&("RAVANA_AMBIENT_SPECULAR", String::from("1"))));
        let brighter = settings_environment(
            &read("[graphics]\ndark_areas = 1.4\n"),
            CardFacts::default(),
        );
        assert_eq!(share(&brighter).as_deref(), Some("1.4"));
        let kept = unset(brighter, |variable| variable == "RAVANA_AMBIENT");
        assert_eq!(share(&kept), None);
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
            "RAVANA 0.7.0-beta1 · starting · 1.0.2.1 · Xbox Series X"
        );
        assert_eq!(
            lines[2],
            "graphics  NVIDIA GeForce RTX 5070 Laptop GPU · driver 621.47"
        );
        assert_eq!(
            sound(&Ok(None)),
            [(
                Tone::Warning,
                String::from("no sound device: the game stops at its story load")
            )]
        );
    }

    /// The prepared image's folder is named without the format; a folder of
    /// the earlier naming in this format takes the name with what it holds,
    /// and one in an older format is deleted.
    #[test]
    fn image_folder_named_plainly() {
        let images = tempfile::tempdir().unwrap();
        let hash = "b99f876b74d4a77f0123456789abcdef";
        let current = images
            .path()
            .join(format!("{}-v{IMAGE_FORMAT}", &hash[..16]));
        let older = images
            .path()
            .join(format!("{}-v{}", &hash[..16], IMAGE_FORMAT - 1));
        std::fs::create_dir_all(&current).unwrap();
        std::fs::write(current.join("game.exe"), "prepared").unwrap();
        std::fs::create_dir_all(&older).unwrap();
        let folder = image_folder(images.path(), hash);
        let name = folder.file_name().unwrap().to_str().unwrap().to_owned();
        assert_eq!(name.len(), 16);
        assert!(!name.contains("-v"));
        assert_eq!(
            std::fs::read_to_string(folder.join("game.exe")).unwrap(),
            "prepared"
        );
        assert!(!current.exists());
        assert!(!older.exists());
        assert_eq!(image_folder(images.path(), hash), folder);
    }

    /// A written file is moved into place; where another start put the
    /// prepared file there first, that one is kept and the written one
    /// removed; while the written file is held open with no sharing, as a
    /// scanner reading it holds it, the move waits and goes through once
    /// it is let go.
    #[test]
    fn prepared_files_are_published_once_let_go() {
        let folder = std::env::temp_dir().join(format!("ravana-publish-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let (partial, target) = (folder.join("game.partial"), folder.join("game.exe"));
        std::fs::write(&partial, b"made").unwrap();
        publish(&partial, &target).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"made");
        assert!(!partial.is_file());
        std::fs::write(&partial, b"again").unwrap();
        publish(&partial, &target).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"made");
        assert!(!partial.is_file());
        std::fs::remove_file(&target).unwrap();
        std::fs::write(&partial, b"held").unwrap();
        let held = {
            use std::os::windows::fs::OpenOptionsExt;
            std::fs::OpenOptions::new()
                .read(true)
                .share_mode(0)
                .open(&partial)
                .unwrap()
        };
        let letting_go = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(600));
            drop(held);
        });
        publish(&partial, &target).unwrap();
        letting_go.join().unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"held");
        assert!(!partial.is_file());
        let _ = std::fs::remove_dir_all(&folder);
    }
}
