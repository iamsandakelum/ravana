//! Live progress of long work on the console: a panel with one row per
//! stage, each with its bar, counts and rate, under a title, then any lines
//! the work keeps up to date, above a footer with the time taken, the time
//! left, warnings and the item at hand. It is redrawn in place about twelve
//! times a second. Without a console, each stage prints one plain line when
//! it ends, and a stage that asks for it one at each tenth of the way.

use std::collections::VecDeque;
use std::fmt::Write as _;
use std::io::Write as _;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// How often the panel is redrawn.
const FRAME: Duration = Duration::from_millis(80);

/// The span rates are measured over.
const WINDOW: Duration = Duration::from_secs(3);

/// The narrowest panel drawn.
const NARROWEST: usize = 64;

/// The widest panel drawn.
const WIDEST: usize = 104;

/// The columns of a stage row besides its bar.
const ROW_FIXED: usize = 54;

/// The columns of a stage row's counts.
const COUNTS: usize = 21;

/// The frames of a running stage's spinner: a dot that swells and shrinks.
/// Every glyph the panel draws is one each console font has (Consolas,
/// Cascadia, the old console host's): a glyph a font lacks is drawn from
/// another font at another width and pushes the frame's right edge out.
const SPINNER: [char; 4] = ['·', '•', '●', '•'];

/// The mark of a stage waiting to start.
const WAITING: char = '·';

/// The mark of a stage done.
const DONE: char = '√';

/// The mark of a stage that failed.
const FAILED: char = '×';

/// A filled cell of a row of cells, such as a busy worker.
pub const FILLED: &str = "■";

/// An empty cell of a row of cells, such as an idle worker.
pub const EMPTY: &str = "□";

/// What a stage's counts measure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unit {
    /// Things: programs, pipelines, files.
    Items,
    /// Bytes.
    Bytes,
}

/// What a stage is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    /// Not begun.
    Waiting,
    /// Under way.
    Running,
    /// Ended well.
    Done,
    /// Ended badly.
    Failed,
}

impl State {
    /// The state stored as `raw`.
    const fn from_raw(raw: u8) -> Self {
        match raw {
            1 => Self::Running,
            2 => Self::Done,
            3 => Self::Failed,
            _ => Self::Waiting,
        }
    }
}

/// When a stage began and ended.
#[derive(Debug, Clone, Copy, Default)]
struct Times {
    /// When it began.
    began: Option<Instant>,
    /// When it ended.
    ended: Option<Instant>,
}

/// One stage of the work, updated from any thread.
#[derive(Debug)]
pub struct Stage {
    /// Its name.
    name: &'static str,
    /// What its counts measure.
    unit: Unit,
    /// How much there is to do; zero while unknown.
    total: AtomicU64,
    /// How much is done.
    done: AtomicU64,
    /// Its [`State`].
    state: AtomicU8,
    /// When it began and ended.
    times: Mutex<Times>,
    /// The item at hand.
    item: Mutex<String>,
    /// Whether it prints a plain line when it ends, there being no console.
    plain: bool,
    /// Whether it also prints one at each tenth of the way, there being no
    /// console.
    tenths: AtomicBool,
}

impl Stage {
    /// A stage not yet begun.
    fn new(name: &'static str, unit: Unit, plain: bool) -> Self {
        Self {
            name,
            unit,
            total: AtomicU64::new(0),
            done: AtomicU64::new(0),
            state: AtomicU8::new(State::Waiting as u8),
            times: Mutex::new(Times::default()),
            item: Mutex::new(String::new()),
            plain,
            tenths: AtomicBool::new(false),
        }
    }

    /// Begins the stage with `total` to do, zero while unknown.
    pub fn begin(&self, total: u64) {
        self.total.store(total, Ordering::Relaxed);
        self.times
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .began = Some(Instant::now());
        self.state.store(State::Running as u8, Ordering::Release);
    }

    /// Adds `more` to what there is to do.
    pub fn grow(&self, more: u64) {
        self.total.fetch_add(more, Ordering::Relaxed);
    }

    /// Records `count` more done.
    pub fn advance(&self, count: u64) {
        let before = self.done.fetch_add(count, Ordering::Relaxed);
        self.passed(before, before.saturating_add(count));
    }

    /// Records `done` done in all.
    pub fn reach(&self, done: u64) {
        let before = self.done.swap(done, Ordering::Relaxed);
        self.passed(before, done);
    }

    /// Prints a plain line at each tenth of the way, there being no
    /// console.
    pub fn tell_tenths(&self) {
        self.tenths.store(true, Ordering::Relaxed);
    }

    /// Prints the plain line of a tenth of the way passed going from
    /// `before` done to `after`, when asked for.
    fn passed(&self, before: u64, after: u64) {
        let total = self.total.load(Ordering::Relaxed);
        if !self.plain || !self.tenths.load(Ordering::Relaxed) || total == 0 {
            return;
        }
        let tenth = |done: u64| done.min(total).saturating_mul(10) / total;
        if tenth(after) > tenth(before) && after < total {
            let _ = writeln!(
                std::io::stderr().lock(),
                "  {:<12}{:>3}%  {} / {}",
                self.name,
                tenth(after) * 10,
                amount(self.unit, after),
                amount(self.unit, total)
            );
        }
    }

    /// Names the item at hand; skipped while another thread names one.
    pub fn show(&self, item: &str) {
        if let Ok(mut current) = self.item.try_lock() {
            current.clear();
            current.push_str(item);
        }
    }

    /// Ends the stage well.
    pub fn finish(&self) {
        self.end(State::Done);
    }

    /// Ends the stage badly.
    pub fn fail(&self) {
        self.end(State::Failed);
    }

    /// Ends the stage in `state`, printing its line when there is no
    /// console.
    fn end(&self, state: State) {
        let times = {
            let mut times = self.times.lock().unwrap_or_else(PoisonError::into_inner);
            let now = Instant::now();
            times.began.get_or_insert(now);
            times.ended = Some(now);
            *times
        };
        self.state.store(state as u8, Ordering::Release);
        if self.plain {
            let taken = times
                .ended
                .zip(times.began)
                .map_or(Duration::ZERO, |(ended, began)| ended - began);
            let outcome = if state == State::Failed {
                "failed after"
            } else {
                "in"
            };
            let _ = writeln!(
                std::io::stderr().lock(),
                "  {:<12}{} {outcome} {}",
                self.name,
                amount(self.unit, self.done.load(Ordering::Relaxed)),
                duration(taken)
            );
        }
    }

    /// Its state.
    fn state(&self) -> State {
        State::from_raw(self.state.load(Ordering::Acquire))
    }

    /// How long it has run, or ran.
    fn taken(&self, now: Instant) -> Duration {
        let times = *self.times.lock().unwrap_or_else(PoisonError::into_inner);
        times
            .began
            .map_or(Duration::ZERO, |began| times.ended.unwrap_or(now) - began)
    }
}

/// How a piece of a line is coloured.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    /// Ordinary text.
    Plain,
    /// Quiet text, in the frame's colour.
    Quiet,
    /// The colour of work under way.
    Accent,
    /// The colour of work done well.
    Done,
    /// The colour of failures.
    Failed,
    /// The colour of warnings.
    Warning,
    /// Emphasis.
    Bold,
}

/// A line of the panel under its stages, kept up to date from any thread.
#[derive(Debug, Default)]
pub struct Line {
    /// Its pieces, each with its tone.
    pieces: Mutex<Vec<(Tone, String)>>,
}

impl Line {
    /// Shows `pieces` on the line.
    pub fn set(&self, pieces: Vec<(Tone, String)>) {
        *self.pieces.lock().unwrap_or_else(PoisonError::into_inner) = pieces;
    }
}

/// Where the panel is drawn.
#[derive(Debug, Clone, Copy)]
pub struct Surface {
    /// Whether to colour it.
    pub colour: bool,
    /// The console's width in columns, asked every frame.
    pub width: fn() -> Option<u16>,
}

/// What the stages share with the thread drawing them.
#[derive(Debug)]
struct Shared {
    /// The work's name.
    title: String,
    /// What it works on, shown on the right of the title.
    detail: String,
    /// The stages, top to bottom.
    stages: Vec<Arc<Stage>>,
    /// The lines under the stages, top to bottom.
    lines: Vec<Arc<Line>>,
    /// Warnings so far.
    warnings: AtomicU64,
    /// When the work began.
    began: Instant,
    /// Set to draw the last frame and stop.
    stop: AtomicBool,
}

/// Progress being shown.
#[derive(Debug)]
pub struct Progress {
    /// What the stages share with the drawing thread.
    shared: Arc<Shared>,
    /// The thread drawing the panel, when there is a console.
    painter: Option<JoinHandle<()>>,
}

impl Progress {
    /// Starts showing the work `title` on `detail` in `stages` of
    /// `(name, unit)`, as a live panel on `surface`, or as plain lines
    /// without one.
    pub fn start(
        title: impl Into<String>,
        detail: impl Into<String>,
        stages: &[(&'static str, Unit)],
        surface: Option<Surface>,
    ) -> Self {
        Self::start_with_lines(title, detail, stages, 0, surface)
    }

    /// As [`Progress::start`], with `lines` lines under the stages for the
    /// work to keep up to date, drawn only on a console.
    pub fn start_with_lines(
        title: impl Into<String>,
        detail: impl Into<String>,
        stages: &[(&'static str, Unit)],
        lines: usize,
        surface: Option<Surface>,
    ) -> Self {
        let plain = surface.is_none();
        let shared = Arc::new(Shared {
            title: title.into(),
            detail: detail.into(),
            stages: stages
                .iter()
                .map(|&(name, unit)| Arc::new(Stage::new(name, unit, plain)))
                .collect(),
            lines: (0..lines).map(|_| Arc::new(Line::default())).collect(),
            warnings: AtomicU64::new(0),
            began: Instant::now(),
            stop: AtomicBool::new(false),
        });
        let painter = surface.map(|surface| {
            let shared = Arc::clone(&shared);
            std::thread::spawn(move || paint(&shared, surface))
        });
        if plain {
            let _ = writeln!(
                std::io::stderr().lock(),
                "{} · {}",
                shared.title,
                shared.detail
            );
        }
        Self { shared, painter }
    }

    /// The line at `index`, to keep up to date from any thread.
    ///
    /// # Panics
    ///
    /// Panics when there is no line at `index`.
    pub fn line(&self, index: usize) -> Arc<Line> {
        Arc::clone(&self.shared.lines[index])
    }

    /// The stage at `index`, to update from any thread.
    ///
    /// # Panics
    ///
    /// Panics when there is no stage at `index`.
    pub fn stage(&self, index: usize) -> Arc<Stage> {
        Arc::clone(&self.shared.stages[index])
    }

    /// Counts `count` more warnings.
    pub fn warn(&self, count: u64) {
        self.shared.warnings.fetch_add(count, Ordering::Relaxed);
    }

    /// Draws the last frame and stops; how long the work took.
    pub fn finish(mut self) -> Duration {
        self.stop();
        self.shared.began.elapsed()
    }

    /// Stops the drawing thread after its last frame.
    fn stop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        if let Some(painter) = self.painter.take() {
            painter.thread().unpark();
            let _ = painter.join();
        }
    }
}

impl Drop for Progress {
    /// Stops the drawing thread, leaving the console as it was.
    fn drop(&mut self) {
        self.stop();
    }
}

/// The colour codes the panel is drawn with; empty without colour.
#[derive(Debug, Clone, Copy)]
struct Palette {
    /// Ends a colour.
    reset: &'static str,
    /// The frame and quiet text.
    frame: &'static str,
    /// The title and running stages.
    accent: &'static str,
    /// Finished stages.
    done: &'static str,
    /// Failed stages.
    failed: &'static str,
    /// Warnings.
    warning: &'static str,
    /// Emphasis.
    bold: &'static str,
}

/// The colours of a colour console.
const COLOURED: Palette = Palette {
    reset: "\x1b[0m",
    frame: "\x1b[90m",
    accent: "\x1b[36m",
    done: "\x1b[32m",
    failed: "\x1b[31m",
    warning: "\x1b[33m",
    bold: "\x1b[1m",
};

/// No colours.
const PLAIN: Palette = Palette {
    reset: "",
    frame: "",
    accent: "",
    done: "",
    failed: "",
    warning: "",
    bold: "",
};

impl Palette {
    /// The colour of `tone`.
    const fn of(&self, tone: Tone) -> &'static str {
        match tone {
            Tone::Plain => "",
            Tone::Quiet => self.frame,
            Tone::Accent => self.accent,
            Tone::Done => self.done,
            Tone::Failed => self.failed,
            Tone::Warning => self.warning,
            Tone::Bold => self.bold,
        }
    }
}

/// A stage's rate, measured over the last few seconds.
#[derive(Debug, Default)]
struct Meter {
    /// Recent `(when, done)` samples, oldest first.
    samples: VecDeque<(Instant, u64)>,
}

impl Meter {
    /// Records `done` at `now`; the rate per second, once measurable.
    #[expect(
        clippy::cast_precision_loss,
        reason = "counts are far below 2^52, rates are shown rounded"
    )]
    fn sample(&mut self, now: Instant, done: u64) -> Option<f64> {
        self.samples.push_back((now, done));
        while self
            .samples
            .front()
            .is_some_and(|&(when, _)| now - when > WINDOW)
        {
            self.samples.pop_front();
        }
        let &(when, then) = self.samples.front()?;
        let seconds = (now - when).as_secs_f64();
        (seconds >= 0.25).then(|| done.saturating_sub(then) as f64 / seconds)
    }
}

/// What the drawing thread keeps between frames.
#[derive(Debug)]
struct Painter {
    /// The widths of the lines drawn last, to find the panel's top again.
    drawn: Vec<usize>,
    /// Frames drawn.
    tick: usize,
    /// One meter per stage.
    meters: Vec<Meter>,
}

/// Draws the panel until asked to stop, then draws it once more.
fn paint(shared: &Shared, surface: Surface) {
    let mut painter = Painter {
        drawn: Vec::new(),
        tick: 0,
        meters: shared.stages.iter().map(|_| Meter::default()).collect(),
    };
    let _ = std::io::stderr().write_all(b"\x1b[?25l");
    loop {
        let last = shared.stop.load(Ordering::Acquire);
        painter.draw(shared, surface);
        if last {
            break;
        }
        std::thread::park_timeout(FRAME);
    }
    let _ = std::io::stderr().write_all(b"\x1b[?25h");
}

impl Painter {
    /// Draws one frame over the last.
    fn draw(&mut self, shared: &Shared, surface: Surface) {
        let columns = (surface.width)().map_or(WIDEST, usize::from);
        let width = columns.saturating_sub(1).clamp(NARROWEST, WIDEST);
        let now = Instant::now();
        let rates: Vec<Option<f64>> = shared
            .stages
            .iter()
            .zip(&mut self.meters)
            .map(|(stage, meter)| meter.sample(now, stage.done.load(Ordering::Relaxed)))
            .collect();
        let palette = if surface.colour { COLOURED } else { PLAIN };
        let lines = render(shared, width, self.tick, &rates, &palette, now);
        let mut out = String::from("\x1b[?2026h");
        let rows: usize = self
            .drawn
            .iter()
            .map(|&drawn| drawn.div_ceil(columns.max(1)).max(1))
            .sum();
        if rows > 0 {
            let _ = write!(out, "\x1b[{rows}F");
        }
        for line in &lines {
            let _ = writeln!(out, "{line}\x1b[K");
        }
        out.push_str("\x1b[J\x1b[?2026l");
        let _ = std::io::stderr().lock().write_all(out.as_bytes());
        self.drawn = vec![width; lines.len()];
        self.tick += 1;
    }
}

/// The panel's lines, each `width` columns wide.
fn render(
    shared: &Shared,
    width: usize,
    tick: usize,
    rates: &[Option<f64>],
    palette: &Palette,
    now: Instant,
) -> Vec<String> {
    let inner = width - 4;
    let rule = "─".repeat(width - 2);
    let edge = |text: String| {
        format!(
            "{}│{} {text} {}│{}",
            palette.frame, palette.reset, palette.frame, palette.reset
        )
    };
    let mut lines = vec![format!("{}╭{rule}╮{}", palette.frame, palette.reset)];
    let title = clip(&format!("RAVANA · {}", shared.title), inner);
    let detail = clip(
        &shared.detail,
        inner.saturating_sub(title.chars().count() + 2),
    );
    let gap = inner - title.chars().count() - detail.chars().count();
    lines.push(edge(format!(
        "{}{}{title}{}{}{}{detail}{}",
        palette.bold,
        palette.accent,
        palette.reset,
        " ".repeat(gap),
        palette.frame,
        palette.reset
    )));
    lines.push(format!("{}├{rule}┤{}", palette.frame, palette.reset));
    for (stage, rate) in shared.stages.iter().zip(rates) {
        lines.push(edge(row(stage, *rate, inner, tick, palette, now)));
    }
    if !shared.lines.is_empty() {
        lines.push(format!("{}├{rule}┤{}", palette.frame, palette.reset));
        for line in &shared.lines {
            lines.push(edge(styled(line, inner, palette)));
        }
    }
    lines.push(format!("{}├{rule}┤{}", palette.frame, palette.reset));
    lines.push(edge(footer(shared, rates, inner, palette, now)));
    lines.push(format!("{}╰{rule}╯{}", palette.frame, palette.reset));
    lines
}

/// One stage's row, `inner` columns wide.
fn row(
    stage: &Stage,
    rate: Option<f64>,
    inner: usize,
    tick: usize,
    palette: &Palette,
    now: Instant,
) -> String {
    let status = stage.state();
    let total = stage.total.load(Ordering::Relaxed);
    let done = stage.done.load(Ordering::Relaxed);
    let (icon, colour) = match status {
        State::Waiting => (WAITING, palette.frame),
        State::Running => (SPINNER[tick % SPINNER.len()], palette.accent),
        State::Done => (DONE, palette.done),
        State::Failed => (FAILED, palette.failed),
    };
    let cells = inner - ROW_FIXED;
    let fraction = match status {
        State::Done => Some(1.0),
        State::Waiting => Some(0.0),
        _ if total == 0 => None,
        _ => Some(ratio(done, total)),
    };
    let bar = bar(fraction, cells, tick, colour, palette);
    let percent = match (status, fraction) {
        (State::Waiting, _) | (_, None) => String::from("—"),
        (_, Some(fraction)) => format!("{}%", percentage(fraction)),
    };
    let counts = match status {
        State::Waiting => String::new(),
        State::Running if total > 0 => format!(
            "{} / {}",
            amount(stage.unit, done),
            amount(stage.unit, total)
        ),
        _ => amount(stage.unit, done),
    };
    let speed = match status {
        State::Waiting => String::new(),
        State::Running => rate.map_or_else(String::new, |rate| per_second(stage.unit, rate)),
        State::Done | State::Failed => duration(stage.taken(now)),
    };
    format!(
        "{colour}{icon}{} {}{:<11}{} {bar} {:>4}  {:>COUNTS$}  {}{:>10}{}",
        palette.reset,
        if status == State::Waiting {
            palette.frame
        } else {
            palette.bold
        },
        stage.name,
        palette.reset,
        percent,
        clip(&counts, COUNTS),
        palette.frame,
        clip(&speed, 10),
        palette.reset
    )
}

/// `line`'s pieces in their colours, cut or padded to `inner` columns.
fn styled(line: &Line, inner: usize, palette: &Palette) -> String {
    let pieces = line
        .pieces
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    let mut out = String::new();
    let mut used = 0;
    for (tone, text) in pieces {
        if used >= inner {
            break;
        }
        let text = clip(&text, inner - used);
        used += text.chars().count();
        let colour = palette.of(tone);
        if colour.is_empty() {
            out.push_str(&text);
        } else {
            let _ = write!(out, "{colour}{text}{}", palette.reset);
        }
    }
    out.push_str(&" ".repeat(inner - used));
    out
}

/// A bar of `cells` columns filled to `fraction`, or a sweeping block when
/// the total is unknown.
fn bar(
    fraction: Option<f64>,
    cells: usize,
    tick: usize,
    colour: &str,
    palette: &Palette,
) -> String {
    let Some(fraction) = fraction else {
        let width = (cells / 6).max(1);
        let span = cells - width;
        let step = tick % (2 * span.max(1));
        let start = if step > span { 2 * span - step } else { step };
        return format!(
            "{}{}{colour}{}{}{}{}",
            palette.frame,
            "━".repeat(start),
            "━".repeat(width),
            palette.frame,
            "━".repeat(cells - start - width),
            palette.reset
        );
    };
    let halves = filled_halves(fraction, cells);
    let full = halves / 2;
    let tip = if halves % 2 == 1 { "╸" } else { "" };
    let rest = cells - full - tip.chars().count();
    format!(
        "{colour}{}{tip}{}{}{}",
        "━".repeat(full),
        palette.frame,
        "━".repeat(rest),
        palette.reset
    )
}

/// The footer, `inner` columns wide: time taken and left, warnings, and
/// the item at hand.
fn footer(
    shared: &Shared,
    rates: &[Option<f64>],
    inner: usize,
    palette: &Palette,
    now: Instant,
) -> String {
    let elapsed = now - shared.began;
    let mut left_text = format!("{} elapsed", duration(elapsed));
    let remaining = shared
        .stages
        .iter()
        .zip(rates)
        .filter(|(stage, _)| stage.state() == State::Running)
        .filter_map(|(stage, rate)| {
            let total = stage.total.load(Ordering::Relaxed);
            let done = stage.done.load(Ordering::Relaxed);
            let rate = rate.filter(|&rate| rate > 0.0 && total > done)?;
            Some(seconds_left(total - done, rate))
        })
        .max();
    if let Some(remaining) = remaining {
        let _ = write!(left_text, " · about {} left", duration(remaining));
    }
    let warnings = shared.warnings.load(Ordering::Relaxed);
    let warning_text = match warnings {
        0 => String::new(),
        1 => String::from(" · 1 warning"),
        count => format!(" · {} warnings", grouped(count)),
    };
    let running = shared
        .stages
        .iter()
        .rev()
        .find(|stage| stage.state() == State::Running);
    let item = match running {
        Some(stage) => stage
            .item
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone(),
        None => String::new(),
    };
    let used = left_text.chars().count() + warning_text.chars().count();
    let item = clip(&item, inner.saturating_sub(used + 2));
    let gap = inner.saturating_sub(used + item.chars().count());
    format!(
        "{left_text}{}{warning_text}{}{}{}{item}{}",
        palette.warning,
        palette.reset,
        " ".repeat(gap),
        palette.frame,
        palette.reset
    )
}

/// `text` cut to `width` columns, with an ellipsis when cut.
fn clip(text: &str, width: usize) -> String {
    if text.chars().count() <= width {
        return text.to_owned();
    }
    if width == 0 {
        return String::new();
    }
    let mut cut: String = text.chars().take(width - 1).collect();
    cut.push('…');
    cut
}

/// `done` over `total`, at most one.
#[expect(
    clippy::cast_precision_loss,
    reason = "counts are far below 2^52, the bar is coarse"
)]
fn ratio(done: u64, total: u64) -> f64 {
    (done as f64 / total as f64).clamp(0.0, 1.0)
}

/// The half cells of `cells` that `fraction` fills.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "a fraction of a short bar"
)]
fn filled_halves(fraction: f64, cells: usize) -> usize {
    ((fraction.clamp(0.0, 1.0) * (2 * cells) as f64).round() as usize).min(2 * cells)
}

/// `fraction` as a whole percentage, 100 only when complete.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a fraction between zero and one"
)]
fn percentage(fraction: f64) -> u8 {
    (fraction.clamp(0.0, 1.0) * 100.0).floor() as u8
}

/// The time `left` takes at `rate` a second.
#[expect(
    clippy::cast_precision_loss,
    reason = "counts are far below 2^52, the estimate is rounded"
)]
fn seconds_left(left: u64, rate: f64) -> Duration {
    Duration::from_secs_f64((left as f64 / rate).min(1e7))
}

/// `value` with its thousands grouped: 26,503.
pub fn grouped(value: u64) -> String {
    let digits = value.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// A byte count in the largest binary unit that keeps it above one, with
/// one decimal: 393.2 MiB.
#[expect(
    clippy::cast_precision_loss,
    reason = "byte counts are shown to one decimal"
)]
pub fn bytes(value: u64) -> String {
    const UNITS: [&str; 5] = ["KiB", "MiB", "GiB", "TiB", "PiB"];
    if value < 1024 {
        return format!("{value} B");
    }
    let mut amount = value as f64 / 1024.0;
    let mut unit = 0;
    while amount >= 1024.0 && unit + 1 < UNITS.len() {
        amount /= 1024.0;
        unit += 1;
    }
    format!("{amount:.1} {}", UNITS[unit])
}

/// A count in `unit`.
fn amount(unit: Unit, value: u64) -> String {
    match unit {
        Unit::Items => grouped(value),
        Unit::Bytes => bytes(value),
    }
}

/// A rate in `unit` a second.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "rates are positive and shown rounded"
)]
fn per_second(unit: Unit, rate: f64) -> String {
    format!("{}/s", amount(unit, rate.max(0.0).round() as u64))
}

/// A duration the way people read one: 0.4 s, 42 s, 3:07, 1:02:03.
pub fn duration(value: Duration) -> String {
    let seconds = value.as_secs();
    if seconds < 10 {
        format!("{}.{} s", seconds, value.subsec_millis() / 100)
    } else if seconds < 60 {
        format!("{seconds} s")
    } else if seconds < 3600 {
        format!("{}:{:02}", seconds / 60, seconds % 60)
    } else {
        format!(
            "{}:{:02}:{:02}",
            seconds / 3600,
            seconds / 60 % 60,
            seconds % 60
        )
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU64};
    use std::time::{Duration, Instant};

    use super::{
        COLOURED, DONE, EMPTY, FAILED, FILLED, Line, PLAIN, SPINNER, Shared, Stage, Tone, Unit,
        WAITING, bytes, duration, grouped, render,
    };

    /// Whether every console font has `glyph`: ASCII and Latin-1, a few
    /// marks of the fonts' common set, and the box drawing and block
    /// element ranges.
    fn in_every_console_font(glyph: char) -> bool {
        glyph.is_ascii()
            || ('\u{a0}'..='\u{ff}').contains(&glyph)
            || ('\u{2500}'..='\u{259f}').contains(&glyph)
            || matches!(
                glyph,
                '\u{2014}'
                    | '\u{2022}'
                    | '\u{2026}'
                    | '\u{221a}'
                    | '\u{25a0}'
                    | '\u{25a1}'
                    | '\u{25cf}'
            )
    }

    #[test]
    fn draws_only_glyphs_every_console_font_has() {
        let marks = [WAITING, DONE, FAILED]
            .into_iter()
            .chain(SPINNER)
            .chain(FILLED.chars())
            .chain(EMPTY.chars());
        for glyph in marks {
            assert!(
                in_every_console_font(glyph),
                "{glyph:?} is missing from common console fonts"
            );
        }
        let source = include_str!("progress.rs");
        let strays: Vec<char> = source
            .chars()
            .filter(|&c| !in_every_console_font(c))
            .collect();
        assert!(
            strays.is_empty(),
            "glyphs outside the common set: {strays:?}"
        );
    }

    /// `line` without its colour codes.
    fn visible(line: &str) -> String {
        let mut out = String::new();
        let mut escaped = false;
        for character in line.chars() {
            match (escaped, character) {
                (false, '\x1b') => escaped = true,
                (true, 'm') => escaped = false,
                (true, _) => {}
                (false, other) => out.push(other),
            }
        }
        out
    }

    /// Work part done: one stage done, one running, one waiting.
    fn work() -> Shared {
        let stages = [
            ("Reading", Unit::Bytes),
            ("Unpacking", Unit::Items),
            ("Decoding", Unit::Items),
        ]
        .map(|(name, unit)| Arc::new(Stage::new(name, unit, false)));
        stages[0].begin(400 << 20);
        stages[0].reach(400 << 20);
        stages[0].finish();
        stages[1].begin(26_503);
        stages[1].reach(12_733);
        stages[1].show("PS_water_ripple_0123456789abcdef_with_a_long_name");
        Shared {
            title: String::from("Shader census"),
            detail: String::from("shaders.rpf · 392.6 MiB"),
            stages: stages.to_vec(),
            lines: Vec::new(),
            warnings: AtomicU64::new(2),
            began: Instant::now(),
            stop: AtomicBool::new(false),
        }
    }

    /// Every line of the panel has the panel's width, coloured or not, at
    /// any width.
    #[test]
    fn lines_align() {
        let shared = work();
        for width in [64, 80, 104] {
            for palette in [&COLOURED, &PLAIN] {
                let lines = render(
                    &shared,
                    width,
                    3,
                    &[None, Some(8412.0), None],
                    palette,
                    Instant::now(),
                );
                assert_eq!(lines.len(), 9);
                for line in &lines {
                    assert_eq!(visible(line).chars().count(), width, "{line}");
                }
            }
        }
    }

    /// The running stage shows its counts and rate.
    #[test]
    fn shows_progress() {
        let shared = work();
        let lines = render(
            &shared,
            104,
            0,
            &[None, Some(8412.0), None],
            &PLAIN,
            Instant::now(),
        );
        let unpacking = visible(&lines[4]);
        assert!(unpacking.contains("48%"), "{unpacking}");
        assert!(unpacking.contains("12,733 / 26,503"), "{unpacking}");
        assert!(unpacking.contains("8,412/s"), "{unpacking}");
        assert!(visible(&lines[7]).contains("2 warnings"));
    }

    /// Lines under the stages keep the panel's width, cut when too long,
    /// coloured or not.
    #[test]
    fn lines_fit() {
        let mut shared = work();
        let counts = Arc::new(Line::default());
        counts.set(vec![
            (Tone::Quiet, String::from("built ")),
            (Tone::Done, String::from("41,233")),
            (Tone::Quiet, String::from(" · refused ")),
            (Tone::Warning, String::from("448")),
        ]);
        let long = Arc::new(Line::default());
        long.set(vec![(Tone::Accent, FILLED.repeat(200))]);
        shared.lines = vec![counts, long];
        for palette in [&COLOURED, &PLAIN] {
            let lines = render(
                &shared,
                80,
                0,
                &[None, Some(8412.0), None],
                palette,
                Instant::now(),
            );
            assert_eq!(lines.len(), 12);
            for line in &lines {
                assert_eq!(visible(line).chars().count(), 80, "{line}");
            }
            assert!(visible(&lines[7]).contains("built 41,233 · refused 448"));
            assert!(visible(&lines[8]).ends_with("… │"));
        }
    }

    /// Numbers read the way people write them.
    #[test]
    fn formats_numbers() {
        assert_eq!(grouped(0), "0");
        assert_eq!(grouped(999), "999");
        assert_eq!(grouped(26_503), "26,503");
        assert_eq!(grouped(1_234_567), "1,234,567");
        assert_eq!(bytes(512), "512 B");
        assert_eq!(bytes(411_695_600), "392.6 MiB");
        assert_eq!(duration(Duration::from_millis(400)), "0.4 s");
        assert_eq!(duration(Duration::from_secs(42)), "42 s");
        assert_eq!(duration(Duration::from_secs(187)), "3:07");
        assert_eq!(duration(Duration::from_secs(3723)), "1:02:03");
    }
}
