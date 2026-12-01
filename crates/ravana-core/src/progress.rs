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

use crate::panel::{
    self, COLOURED, DONE, FAILED, PLAIN, Palette, Piece, Redraw, SPINNER, WAITING, clip,
};
pub use crate::panel::{EMPTY, FILLED, Glyphs, Tone, bytes, duration, grouped};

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

/// A line of the panel under its stages, kept up to date from any thread.
#[derive(Debug, Default)]
pub struct Line {
    /// Its pieces, each with its tone.
    pieces: Mutex<Vec<Piece>>,
}

impl Line {
    /// Shows `pieces` on the line.
    pub fn set(&self, pieces: Vec<Piece>) {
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
    /// The glyphs its font has.
    pub glyphs: Glyphs,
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
    /// Draws each frame over the last.
    redraw: Redraw,
    /// Frames drawn.
    tick: usize,
    /// One meter per stage.
    meters: Vec<Meter>,
}

/// Draws the panel until asked to stop, then draws it once more.
fn paint(shared: &Shared, surface: Surface) {
    let mut painter = Painter {
        redraw: Redraw::default(),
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
        let lines: Vec<String> = render(shared, width, self.tick, &rates, &palette, now)
            .iter()
            .map(|line| surface.glyphs.draw(line))
            .collect();
        let out = self.redraw.frame(&[], &lines, columns);
        let _ = std::io::stderr().lock().write_all(out.as_bytes());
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
    let mut lines = vec![panel::top(width, palette)];
    let title = clip(&format!("RAVANA · {}", shared.title), inner);
    let detail = clip(
        &shared.detail,
        inner.saturating_sub(title.chars().count() + 2),
    );
    lines.push(panel::edge(
        &panel::spread(
            &[(Tone::Title, title)],
            &[(Tone::Quiet, detail)],
            inner,
            palette,
        ),
        palette,
    ));
    lines.push(panel::rule(width, palette));
    for (stage, rate) in shared.stages.iter().zip(rates) {
        lines.push(panel::edge(
            &row(stage, *rate, inner, tick, palette, now),
            palette,
        ));
    }
    if !shared.lines.is_empty() {
        lines.push(panel::rule(width, palette));
        for line in &shared.lines {
            lines.push(panel::edge(&styled(line, inner, palette), palette));
        }
    }
    lines.push(panel::rule(width, palette));
    lines.push(panel::edge(
        &footer(shared, rates, inner, palette, now),
        palette,
    ));
    lines.push(panel::bottom(width, palette));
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
    let (icon, tone) = match status {
        State::Waiting => (WAITING, Tone::Quiet),
        State::Running => (SPINNER[tick % SPINNER.len()], Tone::Accent),
        State::Done => (DONE, Tone::Done),
        State::Failed => (FAILED, Tone::Failed),
    };
    let colour = palette.of(tone);
    let cells = inner - ROW_FIXED;
    let fraction = match status {
        State::Done => Some(1.0),
        State::Waiting => Some(0.0),
        _ if total == 0 => None,
        _ => Some(ratio(done, total)),
    };
    let bar = fraction.map_or_else(
        || sweep(cells, tick, tone, palette),
        |fraction| panel::bar(fraction, cells, tone, palette),
    );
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
    panel::fit(&pieces, inner, palette)
}

/// A bar of `cells` columns with a block in `tone` sweeping across it, for
/// work whose total is not known yet.
fn sweep(cells: usize, tick: usize, tone: Tone, palette: &Palette) -> String {
    let width = (cells / 6).max(1).min(cells);
    let span = cells - width;
    let step = tick % (2 * span.max(1));
    let start = if step > span { 2 * span - step } else { step };
    let mut out = String::new();
    for (tone, text) in [
        (Tone::Quiet, "─".repeat(start)),
        (tone, "━".repeat(width)),
        (Tone::Quiet, "─".repeat(cells - start - width)),
    ] {
        if !text.is_empty() {
            out.push_str(&palette.paint(tone, &text));
        }
    }
    out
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

/// `done` over `total`, at most one.
#[expect(
    clippy::cast_precision_loss,
    reason = "counts are far below 2^52, the bar is coarse"
)]
fn ratio(done: u64, total: u64) -> f64 {
    (done as f64 / total as f64).clamp(0.0, 1.0)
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

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU64};
    use std::time::{Duration, Instant};

    use super::{COLOURED, FILLED, Glyphs, Line, PLAIN, Shared, Stage, Times, Tone, Unit, render};
    use crate::panel::{square_glyph, stray_glyphs, visible_width};

    /// `line` without its colour codes.
    fn visible(line: &str) -> String {
        let mut out = String::new();
        let mut escaped = false;
        for character in line.chars() {
            match (escaped, character) {
                (false, '') => escaped = true,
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

    /// The panel draws only glyphs of the rounded set, and of the square
    /// set once drawn in it, so no line's frame is pushed out of place.
    #[test]
    fn draws_only_glyphs_of_its_sets() {
        assert_eq!(
            stray_glyphs(include_str!("progress.rs")),
            Vec::<char>::new()
        );
        let mut shared = work();
        let cells = Arc::new(Line::default());
        cells.set(vec![(Tone::Accent, FILLED.repeat(3) + super::EMPTY)]);
        shared.lines = vec![cells];
        for tick in 0..4 {
            for line in render(
                &shared,
                80,
                tick,
                &[None, None, None],
                &PLAIN,
                Instant::now(),
            ) {
                assert_eq!(stray_glyphs(&line), Vec::<char>::new(), "{line}");
                let square = Glyphs::Square.draw(&line);
                assert!(square.chars().all(square_glyph), "{square}");
            }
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
                    assert_eq!(visible_width(line), width, "{line}");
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
        assert!(lines[4].contains("48%"), "{}", lines[4]);
        assert!(lines[4].contains("12,733 / 26,503"), "{}", lines[4]);
        assert!(lines[4].contains("8,412/s"), "{}", lines[4]);
        assert!(lines[7].contains("2 warnings"));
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
                assert_eq!(visible_width(line), 80, "{line}");
            }
            assert!(visible(&lines[7]).contains("built 41,233 · refused 448"));
            assert!(visible(&lines[8]).ends_with("… │"));
        }
    }

    /// The warm the README shows, part done: every shader translated, the
    /// pack unpacked, and the pipelines play waited for being built, with
    /// the figures of a first warm on the RTX 5070 Laptop GPU.
    fn warm_sample(now: Instant) -> Shared {
        let began = now.checked_sub(Duration::from_secs(258)).unwrap_or(now);
        let shaders = Stage::new("shaders", Unit::Items, false);
        shaders.begin(26_503);
        shaders.reach(26_503);
        shaders.finish();
        *shaders.times.lock().unwrap() = Times {
            began: Some(began),
            ended: Some(began + Duration::from_millis(52_400)),
        };
        let pack = Stage::new("pack", Unit::Bytes, false);
        pack.begin(275_540_780);
        pack.reach(275_540_780);
        pack.finish();
        *pack.times.lock().unwrap() = Times {
            began: Some(began + Duration::from_millis(52_400)),
            ended: Some(began + Duration::from_millis(54_500)),
        };
        let pipelines = Stage::new("pipelines", Unit::Items, false);
        pipelines.begin(2_526);
        pipelines.reach(1_186);
        pipelines.show("#41,207");
        let counts = Arc::new(Line::default());
        counts.set(vec![(
            Tone::Plain,
            String::from("built 1,186 · queued 1,324 · refused 0 · set aside 0"),
        )]);
        let workers = Arc::new(Line::default());
        workers.set(vec![(
            Tone::Plain,
            format!(
                "workers {}  16 of 16 building · free memory 13.9 GiB",
                FILLED.repeat(16)
            ),
        )]);
        Shared {
            title: String::from("warming pipelines"),
            detail: String::from("NVIDIA GeForce RTX 5070 Laptop GPU"),
            stages: vec![Arc::new(shaders), Arc::new(pack), Arc::new(pipelines)],
            lines: vec![counts, workers],
            warnings: AtomicU64::new(0),
            began,
            stop: AtomicBool::new(false),
        }
    }

    /// The README shows the warm panel exactly as it is drawn, 80 columns
    /// wide and without colour.
    #[test]
    fn readme_shows_the_warm_panel() {
        let now = Instant::now();
        let shared = warm_sample(now);
        let block = render(&shared, 80, 2, &[None, None, Some(5.8)], &PLAIN, now).join("\n");
        let readme = include_str!("../../../README.md").replace("\r\n", "\n");
        assert!(
            readme.contains(&block),
            "README.md should show the warm panel as drawn:\n{block}"
        );
    }
}
