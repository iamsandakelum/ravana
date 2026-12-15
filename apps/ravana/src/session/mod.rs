//! `ravana run` on a console: a live panel the launcher draws while the
//! game runs, from what the game relays on a pipe of its own, the PC's
//! figures and the launcher's own steps, with the warm before play inside
//! it. The panel shows alone; L in the console switches to the log view,
//! the game's log lines over the panel cut to its compact form, and back.
//! The launcher is its one writer, and it outlives the game, so the panel
//! stays as the run's summary however the game ended.

mod catalogue;
mod ending;
mod frames;
mod model;
mod render;
#[cfg(test)]
mod tests;

use std::fs::{File, OpenOptions};
use std::io::{BufRead as _, BufReader, IsTerminal as _, PipeReader, Write as _};
use std::os::windows::io::{AsHandle as _, AsRawHandle as _, OwnedHandle};
use std::path::Path;
use std::process::{Child, ExitCode};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{JoinHandle, Thread};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use ravana_core::logging;
use ravana_core::panel::{Mark, PLAIN, Redraw, Surface, clean};
use ravana_core::progress::{Activity, Glance, StageRow, Watch};
use ravana_core::relay::{self, Level, Record};
use ravana_core::sheet::Row;
use ravana_core::{Config, Output};

use ending::Ending;
use model::{Header, Lines, Model, Phase, Sample, Step, Taken, Window};
use render::View;

use crate::run::Prepared;

/// How often the panel is drawn.
const FRAME: Duration = Duration::from_millis(250);

/// How soon after a frame the next may be drawn when news wakes the
/// painter early.
const SOONEST: Duration = Duration::from_millis(100);

/// How long the relay is read after the game's process ended, at most.
const DRAIN: Duration = Duration::from_secs(1);

/// The game's lines the log view prints in one frame, at most.
const LINES_A_FRAME: usize = 200;

/// Clears the console's visible screen and puts the cursor at its top, in
/// one update with the frame drawn after it.
const WIPE: &str = "\x1b[?2026h\x1b[H\x1b[2J";

/// Names a file each frame of the panel is written to without colour, for
/// checking the panel from a script.
const COPY: &str = "RAVANA_PANEL_COPY";

/// The painter draws.
const DRAWING: u8 = 0;

/// The painter draws a last frame and leaves it.
const KEEP: u8 = 1;

/// The painter erases its frame and stops.
const ERASE: u8 = 2;

/// How long a run stopped early waits for the graphics card to be named, so
/// that the frame it leaves names it.
const NAMING: Duration = Duration::from_secs(2);

/// How long the reader of keys waits for one before it looks again whether
/// the run is over.
const KEY_WAIT: Duration = Duration::from_millis(100);

/// The least of the statuses Windows ends a process with, which an ending
/// without the panel gives in hex.
const STATUSES: u32 = 0x8000_0000;

/// What a run on a console is asked to do.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Options {
    /// Builds the pipelines not yet built before the game starts.
    pub(crate) warm: bool,
    /// Starts in the log view, every one of the game's log lines over the
    /// panel cut to its compact form, not in the panel view.
    pub(crate) verbose: bool,
    /// Ravana has its console to itself, so a run stopped by an error is
    /// left on screen until a key is pressed.
    pub(crate) alone: bool,
}

impl Options {
    /// How the game's lines show, L switching the views when the console's
    /// keys are read, `key`: the log view first when verbose, else the
    /// panel view.
    const fn lines(self, key: bool) -> Lines {
        Lines {
            log: self.verbose,
            key,
        }
    }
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
    /// What the warm before play's stages do, while it runs.
    watch: Mutex<Option<Watch>>,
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

    /// Hands the painter what the warm before play's stages do, or takes
    /// it back once the warm is over.
    fn watch(&self, watch: Option<Watch>) {
        *self.watch.lock().unwrap_or_else(PoisonError::into_inner) = watch;
    }

    /// What the warm before play's stages do now, while it runs.
    fn glances(&self) -> Option<Vec<Glance>> {
        self.watch
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .map(Watch::snapshot)
    }

    /// The warm before play's stages now as its own panel draws them, at
    /// the rates of `glances`, while it runs.
    fn warm_rows(&self, glances: &[Glance]) -> Option<Vec<StageRow>> {
        self.watch
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .map(|watch| watch.rows(glances))
    }

    /// What the warm before play does between its stages now, while it
    /// runs.
    fn warm_doing(&self) -> Option<Activity> {
        self.watch
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .and_then(Watch::doing)
    }

    /// The warm before play's lines under its stages now, while it runs:
    /// its workers graph and its build's notes.
    fn warm_lines(&self) -> Option<Vec<Row>> {
        self.watch
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .map(Watch::lines)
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
    /// Starts drawing `shared` on `surface`, writing each frame to `copy`
    /// too when given.
    fn start(shared: &Arc<Shared>, surface: Surface, copy: Option<&File>) -> Self {
        let state = Arc::new(AtomicU8::new(DRAWING));
        let copy = copy.and_then(|file| file.try_clone().ok());
        let thread = {
            let shared = Arc::clone(shared);
            let state = Arc::clone(&state);
            std::thread::Builder::new()
                .name(String::from("ravana panel"))
                .spawn(move || paint(&shared, surface, &state, copy))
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

    /// Whether its thread draws, so that its last frame will show.
    const fn draws(&self) -> bool {
        self.thread.is_some()
    }
}

impl Drop for Painter {
    /// Erases the panel, unless it finished.
    fn drop(&mut self) {
        self.stop(false);
    }
}

/// The frames the painter drew on the console.
#[derive(Debug, Default)]
struct Drawn {
    /// Draws each frame over the one before.
    redraw: Redraw,
    /// The lines of the last frame.
    last: Vec<String>,
}

impl Drawn {
    /// The text that draws a frame on `surface`, `columns` by `rows`: the
    /// panel's `lines`, the game's lines `taken` printed before them, over
    /// the last frame. A fresh frame, the first after the view switched,
    /// clears the console's visible screen first and is drawn from its
    /// top, with the newest of the game's lines alone that fit above the
    /// panel. `None` when nothing changed.
    fn frame(
        &mut self,
        taken: &Taken,
        lines: &[String],
        (columns, rows): (usize, usize),
        surface: &Surface,
    ) -> Option<String> {
        let glyphs = surface.glyphs();
        let lines: Vec<String> = lines.iter().map(|line| glyphs.draw(line)).collect();
        let room = taken.fresh.then(|| rows.saturating_sub(lines.len() + 1));
        let above: Vec<String> =
            render::above_lines(&taken.lines, columns, room, surface.palette())
                .iter()
                .map(|line| glyphs.draw(line))
                .collect();
        if taken.fresh {
            self.redraw = Redraw::default();
        } else if above.is_empty() && lines == self.last {
            return None;
        }
        let text = self.redraw.frame(&above, &lines, columns);
        self.last = lines;
        Some(if taken.fresh {
            format!("{WIPE}{text}")
        } else {
            text
        })
    }

    /// The text that erases the last frame on a console `columns` wide.
    fn clear(&mut self, columns: usize) -> String {
        self.last.clear();
        self.redraw.clear(columns)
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

/// The painter's thread: samples the PC and the warm before play, draws
/// the panel over its last frame when it changed, with the log view's
/// lines above it drawn by the kit to the console's width, and copies it
/// when asked; until told to stop. The frame after the view switched
/// clears the console's visible screen and is drawn from its top: the
/// panel alone, or the newest of the game's lines that fit over the log
/// view's panel.
fn paint(shared: &Shared, surface: Surface, state: &AtomicU8, copy: Option<File>) {
    let mut copy = copy;
    let mut drawn = Drawn::default();
    let mut console = std::io::stderr();
    let palette = surface.palette();
    let glyphs = surface.glyphs();
    let _ = console.write_all(b"\x1b[?25l");
    loop {
        let asked = state.load(Ordering::Acquire);
        let (columns, rows) = surface.size().map_or((80, 30), |(columns, rows)| {
            (usize::from(columns).max(1), usize::from(rows))
        });
        if asked == ERASE {
            let _ = console.write_all(drawn.clear(columns).as_bytes());
            break;
        }
        let figures = {
            let game = shared.game.lock().unwrap_or_else(PoisonError::into_inner);
            sample(game.as_ref())
        };
        let glances = shared.glances();
        let warm_rows = glances
            .as_deref()
            .and_then(|glances| shared.warm_rows(glances));
        let warm_lines = shared.warm_lines();
        let doing = shared.warm_doing();
        let now = shared.now();
        let (lines, taken, plain) = {
            let mut model = shared.model();
            model.sample(figures, now);
            model.warm_doing = doing.map(|activity| model::Doing {
                label: activity.label,
                what: activity.what,
                since: now.saturating_sub(activity.taken),
            });
            if let Some(glances) = &glances {
                model.warming(glances, now);
            }
            if let Some(lines) = warm_lines {
                model.warm_lines = lines;
            }
            if let Some(rows) = warm_rows {
                model.warm_rows = rows;
            }
            let taken = model.take_above(LINES_A_FRAME, now);
            let mut view = View {
                model: &model,
                now,
                columns,
                rows,
                palette,
            };
            let lines = render::render(&view);
            let plain = copy.as_ref().map(|_| {
                view.palette = &PLAIN;
                render::render(&view)
            });
            (lines, taken, plain)
        };
        if let Some(text) = drawn.frame(&taken, &lines, (columns, rows), &surface) {
            let _ = console.write_all(text.as_bytes());
            if let (Some(file), Some(plain)) = (copy.as_mut(), plain) {
                let _ = writeln!(file, "@@ {}", ravana_core::panel::clock(now, false));
                for line in plain {
                    let _ = writeln!(file, "{}", glyphs.draw(&line));
                }
            }
        }
        if asked == KEEP {
            break;
        }
        let painted = Instant::now();
        std::thread::park_timeout(FRAME);
        let rest = SOONEST.saturating_sub(painted.elapsed());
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

/// Reads the console's keys until `over`: each L or l switches between the
/// panel view and the log view, and the painter draws at once. Standard
/// input that is not a console ends it.
fn read_keys(shared: &Shared, over: &AtomicBool) {
    while !over.load(Ordering::Acquire) {
        let Some(typed) = ravana_sys::console::typed(KEY_WAIT) else {
            return;
        };
        let presses = typed
            .iter()
            .filter(|key| key.eq_ignore_ascii_case(&'l'))
            .count();
        if presses > 0 {
            let mut model = shared.model();
            for _ in 0..presses {
                model.switch();
            }
            drop(model);
            shared.wake();
        }
    }
}

/// The graphics card the game will run on and its driver, in words.
fn graphics() -> Option<String> {
    let (name, driver) = ravana_d3d::probe::preferred_adapter().ok()?;
    Some(crate::words::card(&name, driver))
}

/// Writes what the run starts with at the top of the log at `log`: the
/// game's build, the console, the game's folder, the prepared image and
/// its libraries, and the `output` and `sound` the run gives it.
///
/// # Errors
///
/// Returns an error when the log cannot be opened or written.
pub(crate) fn write_session(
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
        &format!("ravana {} starts the game", ravana_core::pgo::VERSION),
        fields.into_iter(),
        false,
    );
    writeln!(file, "{line}").with_context(|| format!("writing {}", log.display()))
}

/// Writes what the warm before play did, `ahead`, as one line of the log
/// at `log`, after what the run starts with, T8 F6: the records it took
/// in and what became of them, each book the game's files give and how
/// long it took, or why it could not go on.
///
/// # Errors
///
/// Returns an error when the log cannot be opened or written.
pub(crate) fn write_warm(log: &Path, ahead: &crate::warm::Ahead) -> Result<()> {
    let (said, fields) = ahead.line();
    append_line(log, said, &fields)
}

/// Appends the warm's line saying `said` with `fields` to the log at `log`.
///
/// # Errors
///
/// Returns an error when the log cannot be opened or written.
fn append_line(log: &Path, said: &str, fields: &[(&'static str, String)]) -> Result<()> {
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(log)
        .with_context(|| format!("opening {}", log.display()))?;
    let line = logging::line(
        Duration::ZERO,
        Level::INFO,
        "warm",
        said,
        fields.iter().map(|(name, value)| (*name, value.as_str())),
        false,
    );
    writeln!(file, "{line}").with_context(|| format!("writing {}", log.display()))
}

/// Disk reads a second from which the game streams hard, in bytes.
const STREAMING_READS: f64 = 64.0 * 1_048_576.0;

/// Uploads to the card a second from which the game streams hard, in bytes.
const STREAMING_UPLOADS: f64 = 256.0 * 1_048_576.0;

/// Pipelines of its own waiting from which the game builds them.
const BUILDING_OWN: u64 = 4;

/// Whether the game `model` tells of is busy, for the warm while it plays:
/// loading, before its start screen or with no frames yet, streaming hard,
/// building pipelines of its own, or missing its frames' pace.
fn play_busy(model: &Model) -> bool {
    let loading =
        matches!(model.phase, Phase::Preparing | Phase::Starting) || model.frames.rate().is_none();
    let streaming =
        model.read.per_second >= STREAMING_READS || model.uploaded.per_second >= STREAMING_UPLOADS;
    loading || streaming || model.pipelines.1 > BUILDING_OWN || !model.frames.on_time()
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
/// building the pipelines not yet built unless asked not to, the warm shown
/// inside the panel; waits for it, and leaves the panel as the run's
/// summary. While it runs, L in the console switches between the panel
/// view and the log view. An error stops the run in the panel, whose last
/// frame is left with the error as its ending.
///
/// # Errors
///
/// Returns [`crate::stopped::Shown`] with the error that stopped the run,
/// which the panel left on the console shows, or the error itself when no
/// panel could draw: the game could not be prepared or started, or its log
/// could not be written.
pub(crate) fn run(config: &Config, surface: Surface, options: Options) -> Result<ExitCode> {
    restore_on_panic();
    let log = config
        .logs_dir()
        .join(format!("game-{}.log", crate::run::unix_seconds()));
    let header = Header {
        console: config.console.name().to_owned(),
        log: crate::words::shown_path(&log),
        ..Header::default()
    };
    let lines = options.lines(std::io::stdin().is_terminal());
    let mut model = Model::new(header, Some(lines));
    model.window = if options.alone {
        Window::Own
    } else {
        Window::Shared
    };
    let shared = Arc::new(Shared {
        model: Mutex::new(model),
        began: Instant::now(),
        game: Mutex::new(None),
        painter: Mutex::new(None),
        watch: Mutex::new(None),
    });
    let (named, naming) = std::sync::mpsc::channel();
    {
        let shared = Arc::clone(&shared);
        let _ = std::thread::Builder::new()
            .name(String::from("ravana graphics"))
            .spawn(move || {
                if let Some(graphics) = graphics() {
                    shared.model().header.graphics.get_or_insert(graphics);
                }
                let _ = named.send(());
            });
    }
    let over = Arc::new(AtomicBool::new(false));
    let keys = if lines.key {
        let shared = Arc::clone(&shared);
        let over = Arc::clone(&over);
        std::thread::Builder::new()
            .name(String::from("ravana keys"))
            .spawn(move || read_keys(&shared, &over))
            .ok()
    } else {
        None
    };
    let copy = std::env::var_os(COPY).and_then(|path| File::create(path).ok());
    let painter = Painter::start(&shared, surface, copy.as_ref());
    let played = play(config, &shared, options.warm, &log);
    over.store(true, Ordering::Release);
    if let Some(keys) = keys {
        let _ = keys.join();
    }
    match played {
        Ok(code) => {
            painter.finish();
            eprintln!("Every line of the run is in {}", log.display());
            Ok(code)
        }
        Err(error) if painter.draws() => {
            let _ = naming.recv_timeout(NAMING);
            let text = clean(&format!("{error:#}").replace('\n', " "));
            let now = shared.now();
            shared.model().end(Ending::Stopped(text), now);
            painter.finish();
            Err(crate::stopped::Shown(error).into())
        }
        Err(error) => Err(error),
    }
}

/// The run on the panel: prepares the game, builds the pipelines not yet
/// built when `warm`, its stages shown in the panel through a watch the
/// painter reads, starts the game with its log at `log`, has the warm go on
/// quietly while the game plays when `warm`, pausing while its frames fall
/// behind, waits for it, ends that warm, puts the Sticky Keys shortcut back
/// and tells the model how it ended; the exit code its end gives.
///
/// # Errors
///
/// Returns an error when the game cannot be prepared or started, or its
/// log cannot be written.
fn play(config: &Config, shared: &Arc<Shared>, warm: bool, log: &Path) -> Result<ExitCode> {
    config.create_dir(&config.logs_dir())?;
    logging::prune(&config.logs_dir());
    {
        let now = shared.now();
        shared.model().happened(Step::Preparing, now);
    }
    let game = crate::run::prepare_game(config)?;
    let (output, made, shown) = crate::run::output(config, game.known);
    {
        let mut model = shared.model();
        model.header.build = crate::words::build(&game.build);
        model.header.output = format!("{} output", made.key());
        let now = shared.now();
        model.happened(Step::Prepared(now), now);
        if warm {
            model.happened(Step::Warming, now);
        }
    }
    let ahead = warm.then(|| {
        let ahead = crate::warm::before_play(config, &game, |watch| shared.watch(Some(watch)));
        shared.watch(None);
        ahead
    });
    let step = match &ahead {
        Some(crate::warm::Ahead::Ready { ready, total, .. }) => Step::Warmed(*ready, *total),
        Some(crate::warm::Ahead::Failed(reason)) => Step::WarmFailed(reason.clone()),
        None => Step::NoWarm,
    };
    let now = shared.now();
    {
        let mut model = shared.model();
        model.happened(step, now);
        model.happened(Step::Launching, now);
    }
    shared.wake();
    let during = warm
        .then(|| crate::warm::during::prepare(config, &game))
        .flatten();
    let sound = match ravana_sys::audio::default_playback() {
        Ok(device) => {
            let now = shared.now();
            shared.model().happened(Step::Sound(device.clone()), now);
            device.unwrap_or_else(|| String::from("none"))
        }
        Err(error) => format!("not known ({error})"),
    };
    write_session(log, &game, config, [shown, sound])?;
    if let Some(ahead) = &ahead {
        write_warm(log, ahead)?;
    }
    let (mut child, reader) = start_game(config, &game, output, log)?;
    ravana_sys::console::hold_interrupts();
    *shared.game.lock().unwrap_or_else(PoisonError::into_inner) =
        child.as_handle().try_clone_to_owned().ok();
    let now = shared.now();
    shared.model().happened(Step::Started, now);
    let during = during.and_then(|ready| {
        let busy = Arc::clone(shared);
        let short = Arc::clone(shared);
        ready.start(
            move || play_busy(&busy.model()),
            move || short.model().commit_low(),
        )
    });
    let (done, finished) = std::sync::mpsc::channel();
    {
        let shared = Arc::clone(shared);
        let _ = std::thread::Builder::new()
            .name(String::from("ravana relay reader"))
            .spawn(move || read_relay(&shared, reader, &done));
    }
    let status = child
        .wait()
        .with_context(|| format!("waiting for {}", game.image.display()));
    let played = during.map(crate::warm::during::During::stop);
    ravana_sys::accessibility::restore(&ravana_input::accessibility_record(&config.home));
    let code = status?.code().unwrap_or(-1);
    close(shared, &finished, log, code);
    if let Some(played) = &played {
        let (said, fields) = played.line();
        append_line(log, said, &fields)?;
    }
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
    let mut command = crate::run::game_command(config, game, output, log, false);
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

/// How a run without the panel ended, in the panel's words: from the game's
/// exit `code`, what the end of the log at `log` says and how long the game
/// `played`, the ending row's mark, name and text, with the status in hex
/// after it when Windows ended the game with one.
pub(crate) fn plain_ending(
    log: &Path,
    code: i32,
    played: Duration,
) -> (Mark, &'static str, String) {
    let tail = ending::read_tail(log, None);
    let mut model = Model::default();
    model.happened(Step::Started, Duration::ZERO);
    for event in &tail.events {
        model.event(event, played);
    }
    let ending = Ending::of(code, &tail.reports, tail.panicked, model.not_started);
    model.end(ending, played);
    let (mark, name, text) = model
        .ending_text()
        .unwrap_or((Mark::Info, "closed", String::new()));
    let hex = format!("{:#010X}", code.cast_unsigned());
    if code.cast_unsigned() >= STATUSES && !text.contains(&hex) {
        (mark, name, format!("{text} ({hex})"))
    } else {
        (mark, name, text)
    }
}
