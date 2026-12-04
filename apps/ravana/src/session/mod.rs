//! `ravana run` on a console: a live panel the launcher draws while the
//! game runs, from what the game relays on a pipe of its own, the PC's
//! figures and the launcher's own steps. The launcher is its one writer,
//! and it outlives the game, so the panel stays as the run's summary
//! however the game ended.

mod catalogue;
mod ending;
mod frames;
mod model;
mod render;
#[cfg(test)]
mod tests;

use std::fs::{File, OpenOptions};
use std::io::{BufRead as _, BufReader, PipeReader, Write as _};
use std::os::windows::io::{AsHandle as _, AsRawHandle as _, OwnedHandle};
use std::path::Path;
use std::process::{Child, ExitCode};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{JoinHandle, Thread};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use ravana_core::logging;
use ravana_core::panel::{COLOURED, Glyphs, PLAIN, Redraw};
use ravana_core::relay::{self, Level, Record};
use ravana_core::{Config, Output};

use ending::Ending;
pub(crate) use ending::describe_exit;
use model::{Header, Lines, Model, Sample, Step};
use render::View;

use crate::run::Prepared;

/// How often the panel is drawn.
const FRAME: Duration = Duration::from_millis(250);

/// How soon after a frame the next may be drawn when news wakes the
/// painter early.
const SOONEST: Duration = Duration::from_millis(100);

/// How long the relay is read after the game's process ended, at most.
const DRAIN: Duration = Duration::from_secs(1);

/// Lines printed above the panel in one frame, at most.
const LINES_A_FRAME: usize = 200;

/// Names a file each frame of the panel is written to without colour, for
/// checking the panel from a script.
const COPY: &str = "RAVANA_PANEL_COPY";

/// The painter draws.
const DRAWING: u8 = 0;

/// The painter draws a last frame and leaves it.
const KEEP: u8 = 1;

/// The painter erases its frame and stops.
const ERASE: u8 = 2;

/// What a run on a console is asked to do.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Options {
    /// Builds the pipelines not yet built before the game starts.
    pub(crate) warm: bool,
    /// Prints every one of the game's log lines above the panel, not
    /// only its warnings and errors.
    pub(crate) verbose: bool,
}

/// Where the panel is drawn.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Surface {
    /// Whether in colour.
    colour: bool,
    /// The glyphs the console's font has.
    glyphs: Glyphs,
}

/// The panel's surface on standard error, unless `plain` asks for the
/// plain lines or standard error does not take panels.
pub(crate) fn surface(plain: bool) -> Option<Surface> {
    (!plain && crate::terminal::takes_panels()).then(|| Surface {
        colour: crate::terminal::colour(),
        glyphs: crate::terminal::glyphs(),
    })
}

/// What the run's threads share.
#[derive(Debug)]
struct Shared {
    /// What the panel shows.
    model: Mutex<Model>,
    /// When the run began.
    began: Instant,
    /// The game's process, once started, for its figures.
    game: Mutex<Option<OwnedHandle>>,
    /// The painter's thread, to wake it.
    painter: Mutex<Option<Thread>>,
}

impl Shared {
    /// The model, whatever a panicking holder left.
    fn model(&self) -> MutexGuard<'_, Model> {
        self.model.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The run's time now.
    fn now(&self) -> Duration {
        self.began.elapsed()
    }

    /// Wakes the painter to draw at once.
    fn wake(&self) {
        if let Some(painter) = self
            .painter
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
        {
            painter.unpark();
        }
    }
}

/// The thread drawing the panel. Dropped before it finished, it erases its
/// frame, so whatever is printed next has the console to itself.
#[derive(Debug)]
struct Painter {
    /// What it is asked to do.
    state: Arc<AtomicU8>,
    /// The thread.
    thread: Option<JoinHandle<()>>,
}

impl Painter {
    /// Starts drawing `shared` on `surface`, with room for lines above it
    /// when `verbose`, writing each frame to `copy` too when given.
    fn start(shared: &Arc<Shared>, surface: Surface, verbose: bool, copy: Option<&File>) -> Self {
        let state = Arc::new(AtomicU8::new(DRAWING));
        let copy = copy.and_then(|file| file.try_clone().ok());
        let thread = {
            let shared = Arc::clone(shared);
            let state = Arc::clone(&state);
            std::thread::Builder::new()
                .name(String::from("ravana panel"))
                .spawn(move || paint(&shared, surface, &state, copy, verbose))
                .ok()
        };
        *shared
            .painter
            .lock()
            .unwrap_or_else(PoisonError::into_inner) =
            thread.as_ref().map(|thread| thread.thread().clone());
        Self { state, thread }
    }

    /// Stops the thread, which leaves its last frame when `keep`, else
    /// erases it.
    fn stop(&mut self, keep: bool) {
        self.state
            .store(if keep { KEEP } else { ERASE }, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            thread.thread().unpark();
            let _ = thread.join();
        }
    }

    /// Draws the last frame and leaves it on the console.
    fn finish(mut self) {
        self.stop(true);
    }
}

impl Drop for Painter {
    /// Erases the panel, unless it finished.
    fn drop(&mut self) {
        self.stop(false);
    }
}

/// The PC's and the game's figures now.
fn sample(game: Option<&OwnedHandle>) -> Sample {
    let mut sample = Sample::default();
    if let Ok(status) = ravana_sys::memory::status() {
        sample.total_ram = status.total_physical;
        sample.free_ram = status.available_physical;
        sample.commit_limit = status.commit_limit;
        sample.commit_free = status.commit_available;
    }
    if let Some(game) = game {
        let memory = ravana_sys::memory::process_of(game.as_handle());
        sample.game = memory.working_set;
        sample.game_peak = memory.peak_working_set;
        sample.read = ravana_sys::process::io_of(game.as_handle()).map_or(0, |io| io.read);
    }
    sample
}

/// The painter's thread: samples the PC, draws the panel over its last
/// frame when it changed, with the lines waiting above it, and copies it
/// when asked; until told to stop.
fn paint(shared: &Shared, surface: Surface, state: &AtomicU8, copy: Option<File>, verbose: bool) {
    let mut copy = copy;
    let mut redraw = Redraw::default();
    let mut last: Vec<String> = Vec::new();
    let mut console = std::io::stderr();
    let _ = console.write_all(b"\x1b[?25l");
    loop {
        let asked = state.load(Ordering::Acquire);
        let columns = ravana_sys::console::width().map_or(80, usize::from).max(1);
        if asked == ERASE {
            let _ = console.write_all(redraw.clear(columns).as_bytes());
            break;
        }
        let rows = ravana_sys::console::height().map_or(30, usize::from);
        let figures = {
            let game = shared.game.lock().unwrap_or_else(PoisonError::into_inner);
            sample(game.as_ref())
        };
        let now = shared.now();
        let (lines, above, plain) = {
            let mut model = shared.model();
            model.sample(figures, now);
            let above = model.take_raw(LINES_A_FRAME);
            let mut view = View {
                model: &model,
                now,
                columns,
                rows,
                palette: if surface.colour { &COLOURED } else { &PLAIN },
                lines_above: verbose,
            };
            let lines = render::render(&view);
            let plain = copy.as_ref().map(|_| {
                view.palette = &PLAIN;
                render::render(&view)
            });
            (lines, above, plain)
        };
        let lines: Vec<String> = lines.iter().map(|line| surface.glyphs.draw(line)).collect();
        if lines != last || !above.is_empty() {
            let text = redraw.frame(&above, &lines, columns);
            let _ = console.write_all(text.as_bytes());
            if let (Some(file), Some(plain)) = (copy.as_mut(), plain) {
                let _ = writeln!(file, "@@ {}", ravana_core::panel::clock(now, false));
                for line in plain {
                    let _ = writeln!(file, "{}", surface.glyphs.draw(&line));
                }
            }
            last = lines;
        }
        if asked == KEEP {
            break;
        }
        let drawn = Instant::now();
        std::thread::park_timeout(FRAME);
        let rest = SOONEST.saturating_sub(drawn.elapsed());
        if !rest.is_zero() && state.load(Ordering::Acquire) == DRAWING {
            std::thread::sleep(rest);
        }
    }
    let _ = console.write_all(b"\x1b[?25h");
}

/// Reads the game's relay until it closes, applying each record to the
/// model and waking the painter when the feed changed; tells `done` when
/// it is through.
fn read_relay(shared: &Shared, pipe: PipeReader, done: &std::sync::mpsc::Sender<()>) {
    let _ = ravana_sys::cpu::set_current_thread_priority(ravana_sys::cpu::Priority::AboveNormal);
    let mut reader = BufReader::new(pipe);
    let mut line = Vec::with_capacity(256);
    loop {
        line.clear();
        match reader.read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        let record = Record::decode(&String::from_utf8_lossy(&line));
        let now = shared.now();
        let urgent = shared.model().apply(record, now);
        if urgent {
            shared.wake();
        }
    }
    let _ = done.send(());
}

/// The graphics card the game will run on and its driver, in words.
fn graphics() -> Option<String> {
    let (name, driver) = ravana_d3d::probe::preferred_adapter().ok()?;
    let name = ravana_core::panel::clean(&name);
    let driver = driver.map(|driver| {
        if name.to_ascii_lowercase().starts_with("nvidia") {
            driver.nvidia_release()
        } else {
            driver.to_string()
        }
    });
    Some(match driver {
        Some(driver) => format!("{name} · driver {driver}"),
        None => name,
    })
}

/// The build in the header: the version of a known build.
fn build_shown(build: &str) -> String {
    if build.starts_with("unknown build") {
        String::from("unknown build")
    } else {
        build.rsplit(' ').next().unwrap_or(build).to_owned()
    }
}

/// `path` as the header shows it: Ravana's home under the local
/// application data folder as `%LOCALAPPDATA%`.
fn shown_path(path: &Path) -> String {
    let text = ravana_core::panel::clean(&path.display().to_string());
    let local = std::env::var("LOCALAPPDATA").unwrap_or_default();
    match text.get(..local.len()) {
        Some(head) if !local.is_empty() && head.eq_ignore_ascii_case(&local) => {
            format!(
                "%LOCALAPPDATA%{}",
                text.get(local.len()..).unwrap_or_default()
            )
        }
        _ => text,
    }
}

/// Writes what the run starts with at the top of the log at `log`: the
/// game's build, the console, the game's folder, the prepared image and
/// its libraries, and the `output` and `sound` the banner would name.
fn write_session(
    log: &Path,
    game: &Prepared,
    config: &Config,
    [output, sound]: [String; 2],
) -> Result<()> {
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(log)
        .with_context(|| format!("opening {}", log.display()))?;
    let game_dir = game.game_dir.display().to_string();
    let image = game.image.display().to_string();
    let libraries = game.libraries.join(", ");
    let fields = [
        ("build", game.build.as_str()),
        ("console", config.console.name()),
        ("game", game_dir.as_str()),
        ("image", image.as_str()),
        ("libraries", libraries.as_str()),
        ("output", output.as_str()),
        ("sound", sound.as_str()),
    ];
    let line = logging::line(
        Duration::ZERO,
        Level::INFO,
        "ravana",
        &format!("ravana {} starts the game", env!("CARGO_PKG_VERSION")),
        fields.into_iter(),
        false,
    );
    writeln!(file, "{line}").with_context(|| format!("writing {}", log.display()))
}

/// Restores the console when Ravana panics, before it ends.
fn restore_on_panic() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        ravana_sys::console::restore_now();
        previous(info);
    }));
}

/// Prepares and starts the game with the live panel on `surface`, after
/// building the pipelines not yet built unless asked not to; waits for it,
/// and leaves the panel as the run's summary.
///
/// # Errors
///
/// Returns an error when the game cannot be prepared or started, or its
/// log cannot be written.
pub(crate) fn run(config: &Config, surface: Surface, options: Options) -> Result<ExitCode> {
    restore_on_panic();
    config.create_dir(&config.logs_dir())?;
    logging::prune(&config.logs_dir());
    let log = config
        .logs_dir()
        .join(format!("game-{}.log", crate::run::unix_seconds()));
    let header = Header {
        version: String::from(env!("CARGO_PKG_VERSION")),
        console: config.console.name().to_owned(),
        log: shown_path(&log),
        ..Header::default()
    };
    let lines = Lines {
        colour: surface.colour,
        every: options.verbose,
    };
    let shared = Arc::new(Shared {
        model: Mutex::new(Model::new(header, Some(lines))),
        began: Instant::now(),
        game: Mutex::new(None),
        painter: Mutex::new(None),
    });
    {
        let shared = Arc::clone(&shared);
        let _ = std::thread::Builder::new()
            .name(String::from("ravana graphics"))
            .spawn(move || {
                if let Some(graphics) = graphics() {
                    shared.model().header.graphics.get_or_insert(graphics);
                }
            });
    }
    let copy = std::env::var_os(COPY).and_then(|path| File::create(path).ok());
    let mut painter = Painter::start(&shared, surface, options.verbose, copy.as_ref());
    let game = crate::run::prepare_game(config)?;
    let (output, made, shown) = crate::run::output(config, game.known);
    {
        let mut model = shared.model();
        model.header.build = build_shown(&game.build);
        model.header.output = format!("{} output", made.key());
        let now = shared.now();
        model.happened(Step::Prepared(now), now);
    }
    if options.warm {
        painter.stop(false);
        let ahead = crate::warm::before_play(config, &game, true);
        painter = Painter::start(&shared, surface, options.verbose, copy.as_ref());
        let step = match ahead {
            Some(crate::warm::Ahead::Ready { ready, total }) => Step::Warmed(ready, total),
            Some(crate::warm::Ahead::Failed) => Step::WarmFailed,
            None => Step::NoWarm,
        };
        let now = shared.now();
        shared.model().happened(step, now);
    } else {
        let now = shared.now();
        shared.model().happened(Step::NoWarm, now);
    }
    let sound = match ravana_sys::audio::default_playback() {
        Ok(device) => {
            let now = shared.now();
            shared.model().happened(Step::Sound(device.clone()), now);
            device.unwrap_or_else(|| String::from("none"))
        }
        Err(error) => format!("not known ({error})"),
    };
    write_session(&log, &game, config, [shown, sound])?;
    let (mut child, reader) = start_game(config, &game, output, &log)?;
    ravana_sys::console::hold_interrupts();
    *shared.game.lock().unwrap_or_else(PoisonError::into_inner) =
        child.as_handle().try_clone_to_owned().ok();
    let now = shared.now();
    shared.model().happened(Step::Started, now);
    let (done, finished) = std::sync::mpsc::channel();
    {
        let shared = Arc::clone(&shared);
        let _ = std::thread::Builder::new()
            .name(String::from("ravana relay reader"))
            .spawn(move || read_relay(&shared, reader, &done));
    }
    let status = child
        .wait()
        .with_context(|| format!("waiting for {}", game.image.display()))?;
    let code = status.code().unwrap_or(-1);
    close(&shared, &finished, &log, code);
    painter.finish();
    eprintln!("Every line of the run is in {}", log.display());
    Ok(if code == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

/// Starts the game, making `output` unless it makes its own, with what it
/// writes going to the log at `log` and its relay on a pipe of its own;
/// the game's process and the pipe's end to read.
///
/// # Errors
///
/// Returns an error when the pipe cannot be made or handed down, the log
/// cannot be opened, or the game cannot start.
fn start_game(
    config: &Config,
    game: &Prepared,
    output: Option<Output>,
    log: &Path,
) -> Result<(Child, PipeReader)> {
    let (reader, writer) = std::io::pipe().context("making the relay's pipe")?;
    let relay_end = ravana_sys::process::inheritable(writer.as_handle())
        .context("handing the relay's pipe to the game")?;
    drop(writer);
    let written = OpenOptions::new()
        .create(true)
        .append(true)
        .open(log)
        .with_context(|| format!("opening {}", log.display()))?;
    let mut command = crate::run::game_command(config, game, output, log);
    command
        .env(relay::ENV, relay_end.as_raw_handle().addr().to_string())
        .stdout(written.try_clone()?)
        .stderr(written);
    let child = command
        .spawn()
        .with_context(|| format!("starting {}", game.image.display()))?;
    drop(command);
    drop(relay_end);
    Ok((child, reader))
}

/// Ends the run once the game's process ended with `code`: reads what is
/// left of the relay, then what the end of the log at `log` adds, and
/// tells the model how the run ended.
fn close(shared: &Shared, finished: &Receiver<()>, log: &Path, code: i32) {
    let _ = finished.recv_timeout(DRAIN);
    let latest = shared.model().latest;
    let tail = ending::read_tail(log, latest);
    let now = shared.now();
    let mut model = shared.model();
    for event in &tail.events {
        model.event(event, now);
    }
    let mut reports = model.reports.clone();
    for report in tail.reports {
        if !reports.contains(&report) {
            reports.push(report);
        }
    }
    let ending = Ending::of(code, &reports, tail.panicked, model.not_started);
    model.end(ending, now);
}
