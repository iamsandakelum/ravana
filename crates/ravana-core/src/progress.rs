//! Live progress of long work, in the run panel's look: the title, header
//! rows, a status row for each stage with its bar and figures, lines the
//! work keeps up to date, and a footer with the time, the counts and a
//! hint, redrawn in place on standard error about twelve times a second
//! and never taller than the console; a console too narrow or too low gets
//! the compact form. Its end leaves the last frame, drawn as a sheet with
//! ending rows in place of the lines, or erases it for a sheet to take its
//! place. Without a console the work is told in lines through a writer:
//! the title, the header, and each stage as it ends and, when asked, at
//! each tenth of the way. Work started silent is drawn nowhere: another
//! view watches its stages, as the run's panel watches the warm before
//! play.

use std::collections::VecDeque;
use std::io::Write;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::panel::{
    self, BRAND, FIELD, Glyphs, LABEL, LOWEST, Mark, NAME_TEXT, Palette, Piece, Redraw, Surface,
};
pub use crate::panel::{EMPTY, FILLED, Tone, bytes, duration, grouped};
use crate::sheet::{Row, Sheet};

/// How often the panel is redrawn.
const FRAME: Duration = Duration::from_millis(80);

/// The span rates are measured over.
const WINDOW: Duration = Duration::from_secs(3);

/// The columns and rows of a console that does not say.
const SIZE: (usize, usize) = (80, 40);

/// What a stage kept from before says after its amount.
const KEPT: &str = " kept from an earlier warm";

/// What the row of a stage under way says before it has done anything
/// and while its total still grows.
const UNDER_WAY: &str = "under way";

/// The shortest time a stage's row tells it took: anything shorter would
/// read 0.0 s.
const SHORTEST: Duration = Duration::from_millis(100);

/// The binary units [`bytes`] writes, from bytes up.
const BYTE_UNITS: [&str; 6] = ["B", "KiB", "MiB", "GiB", "TiB", "PiB"];

/// What a stage's counts measure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unit {
    /// Things: programs, pipelines, files.
    Items,
    /// Bytes.
    Bytes,
}

/// A stage as the work names it: its name, what its counts measure, the
/// word after a count saying what it did, and what its row says before it
/// begins.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Spec {
    /// Its name: lower case, eleven columns at most.
    pub name: &'static str,
    /// What its counts measure.
    pub unit: Unit,
    /// What it did to what it counts, after a count: built, read; empty
    /// to say nothing.
    pub did: &'static str,
    /// What its row says before it begins.
    pub waits: &'static str,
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
    /// Ended, short of what it set out to do.
    Short,
    /// Kept from an earlier run, with nothing to do now.
    Kept,
    /// Ended badly.
    Failed,
}

impl State {
    /// The state stored as `raw`.
    const fn from_raw(raw: u8) -> Self {
        match raw {
            1 => Self::Running,
            2 => Self::Done,
            3 => Self::Short,
            4 => Self::Kept,
            5 => Self::Failed,
            _ => Self::Waiting,
        }
    }
}

/// What a stage's row draws before its text.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Graphic {
    /// A bar filled to a fraction.
    Bar(f64),
    /// A block sweeping across, for a total still growing.
    Sweep,
}

/// A stage as a live row draws it: its mark, its name, its bar or a sweep,
/// and its words. Another view that shows a [`Progress`] through its
/// [`Watch`] draws its stages with it, so they look the same there.
#[derive(Debug, Clone, PartialEq)]
pub struct StageRow {
    /// Its mark.
    pub mark: Mark,
    /// Its name.
    pub name: &'static str,
    /// How full its bar is; none for a sweep while its total grows.
    pub filled: Option<f64>,
    /// Its words: figures plain, the words around them quiet.
    pub text: Vec<Piece>,
}

impl StageRow {
    /// `stage` at `rate` a second, at `now`.
    fn of(stage: &Stage, rate: Option<f64>, now: Instant) -> Self {
        let (mark, graphic, text) = stage.words(rate, now);
        Self {
            mark,
            name: stage.spec.name,
            filled: match graphic {
                Graphic::Bar(fraction) => Some(fraction),
                Graphic::Sweep => None,
            },
            text,
        }
    }

    /// The row, `inner` columns wide: its mark, its name, its bar or a
    /// sweep at `tick`, and its words. Where the words do not fit, the
    /// percentage goes first, then the rate, never the count.
    pub fn draw(&self, inner: usize, tick: usize, palette: &Palette) -> String {
        let cells = panel::graphic_cells(inner);
        let drawn = match self.filled {
            Some(fraction) => panel::bar(fraction, cells, self.mark.tone(), palette),
            None => sweep(cells, tick, self.mark.tone(), palette),
        };
        let room = inner.saturating_sub(panel::NAME + cells + 1);
        panel::status_row(
            self.mark,
            self.name,
            Some(&drawn),
            &panel::shortened(self.text.clone(), room),
            inner,
            palette,
        )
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

/// Where the work is told without a console, and the glyphs it is told
/// in.
struct Lines {
    /// The writer.
    out: Mutex<Box<dyn Write + Send>>,
    /// The glyphs.
    glyphs: Glyphs,
}

impl std::fmt::Debug for Lines {
    /// The glyphs; the writer has nothing to show.
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Lines")
            .field("glyphs", &self.glyphs)
            .finish_non_exhaustive()
    }
}

impl Lines {
    /// Writes `line`, drawn in the rounded set, in the lines' glyphs.
    fn write(&self, line: &str) {
        let mut out = lock(&self.out);
        let _ = writeln!(out, "{}", self.glyphs.draw(line.trim_end()));
        let _ = out.flush();
    }
}

/// One stage of the work, updated from any thread.
#[derive(Debug)]
pub struct Stage {
    /// What it is.
    spec: Spec,
    /// How much there is to do; zero while unknown.
    total: AtomicU64,
    /// How much is done.
    done: AtomicU64,
    /// Whether the total still grows.
    open: AtomicBool,
    /// Its [`State`].
    state: AtomicU8,
    /// When it began and ended.
    times: Mutex<Times>,
    /// The item at hand.
    item: Mutex<String>,
    /// What a stage that ended short says of it.
    note: Mutex<String>,
    /// Where it is told without a console.
    lines: Option<Arc<Lines>>,
    /// Whether it is also told at each tenth of the way, there.
    tenths: AtomicBool,
    /// How much of what is done was ready before the work now began.
    ready: AtomicU64,
    /// What a held stage waits for; none while it is not held.
    held: Mutex<Option<Hold>>,
    /// The words a stage that ended well shows in place of its figures;
    /// none for its figures.
    said: Mutex<Vec<Piece>>,
    /// Whether its row leaves its rate out, another row showing it.
    rate_elsewhere: AtomicBool,
}

/// What a held stage waits for, and the words for what is left to do.
#[derive(Debug, Clone)]
struct Hold {
    /// What is left, after its count: "to build".
    todo: String,
    /// What it waits for: "waiting for the shaders".
    reason: String,
}

impl Stage {
    /// A stage of `spec` not yet begun, told through `lines` when there is
    /// no console.
    fn new(spec: Spec, lines: Option<Arc<Lines>>) -> Self {
        Self {
            spec,
            total: AtomicU64::new(0),
            done: AtomicU64::new(0),
            open: AtomicBool::new(false),
            state: AtomicU8::new(State::Waiting as u8),
            times: Mutex::new(Times::default()),
            item: Mutex::new(String::new()),
            note: Mutex::new(String::new()),
            ready: AtomicU64::new(0),
            held: Mutex::new(None),
            said: Mutex::new(Vec::new()),
            rate_elsewhere: AtomicBool::new(false),
            lines,
            tenths: AtomicBool::new(false),
        }
    }

    /// Begins the stage with `total` to do, zero while unknown.
    pub fn begin(&self, total: u64) {
        self.total.store(total, Ordering::Relaxed);
        lock(&self.times).began = Some(Instant::now());
        self.state.store(State::Running as u8, Ordering::Release);
    }

    /// Adds `more` to what there is to do.
    pub fn grow(&self, more: u64) {
        self.total.fetch_add(more, Ordering::Relaxed);
    }

    /// How much is done and how much there is to do, now.
    pub fn amounts(&self) -> (u64, u64) {
        (
            self.done.load(Ordering::Relaxed),
            self.total.load(Ordering::Relaxed),
        )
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

    /// Says that the total still grows: the row sweeps, and counts what is
    /// done so far.
    pub fn open(&self) {
        self.open.store(true, Ordering::Relaxed);
    }

    /// Says that the total is whole.
    pub fn close(&self) {
        self.open.store(false, Ordering::Relaxed);
    }

    /// Tells, without a console, each tenth of the way too.
    pub fn tell_tenths(&self) {
        self.tenths.store(true, Ordering::Relaxed);
    }

    /// Counts the first `count` done as ready before the work now began.
    /// The row shows them apart, "7,674 ready", before the work's own
    /// figures, and its bar counts them as done.
    pub fn ready(&self, count: u64) {
        self.ready.store(count, Ordering::Relaxed);
    }

    /// Holds the stage while it waits for other work. Its row shows it
    /// waiting, its bar at what is done, then what is ready, what is left
    /// with `todo` after the count, and `reason`: "7,674 ready · 1,510 to
    /// build · waiting for the shaders".
    pub fn hold(&self, todo: &str, reason: &str) {
        *lock(&self.held) = Some(Hold {
            todo: todo.to_owned(),
            reason: reason.to_owned(),
        });
    }

    /// Lets a held stage go on.
    pub fn go(&self) {
        *lock(&self.held) = None;
    }

    /// Ends the stage well, its row saying `words` in place of its
    /// figures, such as "nothing to do".
    pub fn finish_saying(&self, words: Vec<Piece>) {
        *lock(&self.said) = words;
        self.end(State::Done);
    }

    /// Leaves the rate out of the stage's row, for a panel that shows it
    /// on another row.
    pub fn rate_elsewhere(&self) {
        self.rate_elsewhere.store(true, Ordering::Relaxed);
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

    /// Ends the stage short of what it set out to do, `note` saying how,
    /// in a warning's tone.
    pub fn short(&self, note: &str) {
        note.clone_into(&mut lock(&self.note));
        self.end(State::Short);
    }

    /// Ends the stage with `amount` kept from an earlier run and nothing
    /// done now.
    pub fn kept(&self, amount: u64) {
        self.total.store(amount, Ordering::Relaxed);
        self.done.store(amount, Ordering::Relaxed);
        self.end(State::Kept);
    }

    /// Ends the stage badly.
    pub fn fail(&self) {
        self.end(State::Failed);
    }

    /// Ends the stage in `state`, telling it when there is no console.
    fn end(&self, state: State) {
        {
            let mut times = lock(&self.times);
            let now = Instant::now();
            times.began.get_or_insert(now);
            times.ended = Some(now);
        }
        self.open.store(false, Ordering::Relaxed);
        *lock(&self.held) = None;
        self.state.store(state as u8, Ordering::Release);
        if let Some(lines) = &self.lines {
            let (mark, _, text) = self.words(None, Instant::now());
            lines.write(&row_line(mark, self.spec.name, &text));
        }
    }

    /// Tells, without a console and when asked, the tenth of the way
    /// passed going from `before` done to `after`.
    fn passed(&self, before: u64, after: u64) {
        let total = self.total.load(Ordering::Relaxed);
        let Some(lines) = &self.lines else {
            return;
        };
        if !self.tenths.load(Ordering::Relaxed) || total == 0 {
            return;
        }
        let tenth = |done: u64| done.min(total).saturating_mul(10) / total;
        if tenth(after) > tenth(before) && after < total {
            let mut text = vec![plain(format!("{}%", tenth(after) * 10)), quiet(" · ")];
            text.push(plain(part(self.spec.unit, after, total)));
            self.did(&mut text);
            lines.write(&row_line(Mark::Busy, self.spec.name, &text));
        }
    }

    /// Its state.
    fn state(&self) -> State {
        State::from_raw(self.state.load(Ordering::Acquire))
    }

    /// Its mark: waiting, also while held, busy, done or kept, short of its
    /// work, or failed.
    fn mark(&self) -> Mark {
        match self.state() {
            State::Waiting => Mark::Waiting,
            State::Running if lock(&self.held).is_some() => Mark::Waiting,
            State::Running => Mark::Busy,
            State::Done | State::Kept => Mark::Done,
            State::Short => Mark::Warning,
            State::Failed => Mark::Failed,
        }
    }

    /// How long it has run, or ran, at `now`.
    fn taken(&self, now: Instant) -> Duration {
        let times = *lock(&self.times);
        times
            .began
            .map_or(Duration::ZERO, |began| times.ended.unwrap_or(now) - began)
    }

    /// Adds the word saying what the stage did to `text`, when it has one.
    fn did(&self, text: &mut Vec<Piece>) {
        if !self.spec.did.is_empty() {
            text.push(quiet(format!(" {}", self.spec.did)));
        }
    }

    /// What its row shows at `now`, at `rate` a second: its mark, its
    /// graphic and its text, figures plain and the words around them quiet.
    /// A held stage shows what it waits for; a rate shows only where it
    /// is more than none and no other row shows it.
    fn words(&self, rate: Option<f64>, now: Instant) -> (Mark, Graphic, Vec<Piece>) {
        let unit = self.spec.unit;
        let total = self.total.load(Ordering::Relaxed);
        let done = self.done.load(Ordering::Relaxed);
        let rate = rate.filter(|_| !self.rate_elsewhere.load(Ordering::Relaxed));
        let state = self.state();
        let held = lock(&self.held).clone();
        if let Some(hold) = held.filter(|_| matches!(state, State::Waiting | State::Running)) {
            let text = self.held_text(&hold, done, total);
            return (Mark::Waiting, Graphic::Bar(ratio(done, total)), text);
        }
        match state {
            State::Waiting => (
                Mark::Waiting,
                Graphic::Bar(0.0),
                vec![quiet(self.spec.waits)],
            ),
            State::Running if total == 0 || self.open.load(Ordering::Relaxed) => {
                if done == 0 {
                    return (Mark::Busy, Graphic::Sweep, vec![quiet(UNDER_WAY)]);
                }
                let mut text = vec![plain(amount(unit, done)), quiet(" so far")];
                with_rate(&mut text, unit, rate);
                (Mark::Busy, Graphic::Sweep, text)
            }
            State::Running => self.running(done, total, rate),
            State::Done | State::Short => self.ended(state, done, now),
            State::Kept => (
                Mark::Done,
                Graphic::Bar(1.0),
                vec![plain(amount(unit, done)), quiet(KEPT)],
            ),
            State::Failed => {
                let (figure, fraction) = if total > 0 {
                    (part(unit, done, total), ratio(done, total))
                } else {
                    (amount(unit, done), 0.0)
                };
                let mut text = vec![plain(figure)];
                self.did(&mut text);
                text.push(quiet(" · stopped after "));
                text.push(plain(duration(self.taken(now))));
                (Mark::Failed, Graphic::Bar(fraction), text)
            }
        }
    }

    /// The words of a stage held by `hold`, `done` of `total` done: what
    /// is ready, what is left with the hold's word for it, and what the
    /// stage waits for.
    fn held_text(&self, hold: &Hold, done: u64, total: u64) -> Vec<Piece> {
        let unit = self.spec.unit;
        let ready = self.ready.load(Ordering::Relaxed).min(done);
        let mut text = Vec::new();
        if ready > 0 {
            text.push(plain(amount(unit, ready)));
            text.push(quiet(" ready"));
        }
        let left = total.saturating_sub(done);
        if left > 0 {
            if !text.is_empty() {
                text.push(quiet(" · "));
            }
            text.push(plain(amount(unit, left)));
            text.push(quiet(format!(" {}", hold.todo)));
        }
        if !text.is_empty() {
            text.push(quiet(" · "));
        }
        text.push(quiet(hold.reason.clone()));
        text
    }

    /// The row of a stage under way, `done` of a whole `total` at `rate` a
    /// second: done of the total, the rate and the share done. With a part
    /// ready before, the row shows that part, then the work now, done of
    /// its own total, and the rate; its bar counts that part as done.
    fn running(&self, done: u64, total: u64, rate: Option<f64>) -> (Mark, Graphic, Vec<Piece>) {
        let unit = self.spec.unit;
        let fraction = ratio(done, total);
        let ready = self.ready.load(Ordering::Relaxed).min(done);
        let mut text = Vec::new();
        if ready > 0 {
            text.push(plain(amount(unit, ready)));
            text.push(quiet(" ready"));
            text.push(quiet(" · "));
        }
        text.push(plain(part(unit, done - ready, total - ready)));
        self.did(&mut text);
        with_rate(&mut text, unit, rate);
        if ready == 0 {
            text.push(quiet(" · "));
            text.push(plain(format!("{}%", percentage(fraction))));
        }
        (Mark::Busy, Graphic::Bar(fraction), text)
    }

    /// The row of a stage ended in `state`, well or short, `done` done at
    /// `now`: the words it was given in place of its figures, or what it
    /// did and how long that took, from a tenth of a second up. A part
    /// ready before comes first, alone where nothing was done now.
    fn ended(&self, state: State, done: u64, now: Instant) -> (Mark, Graphic, Vec<Piece>) {
        let unit = self.spec.unit;
        let said = lock(&self.said).clone();
        if state == State::Done && !said.is_empty() {
            return (Mark::Done, Graphic::Bar(1.0), said);
        }
        let ready = self.ready.load(Ordering::Relaxed).min(done);
        let mut text = Vec::new();
        if ready > 0 {
            text.push(plain(amount(unit, ready)));
            text.push(quiet(" ready"));
        }
        if done > ready || ready == 0 {
            if ready > 0 {
                text.push(quiet(" · "));
            }
            text.push(plain(amount(unit, done - ready)));
            self.did(&mut text);
            let taken = self.taken(now);
            if taken >= SHORTEST {
                text.push(quiet(" in "));
                text.push(plain(duration(taken)));
            }
        }
        if state == State::Done {
            return (Mark::Done, Graphic::Bar(1.0), text);
        }
        text.push(quiet(" · "));
        text.push((Tone::Warning, lock(&self.note).clone()));
        (Mark::Warning, Graphic::Bar(1.0), text)
    }
}

/// A line of the panel under its stages, kept up to date from any thread:
/// a row of any kind a sheet has, an empty one taking no row at all.
#[derive(Debug)]
pub struct Line {
    /// The row it shows.
    row: Mutex<Row>,
}

impl Default for Line {
    /// An empty line.
    fn default() -> Self {
        Self {
            row: Mutex::new(Row::text(Vec::new())),
        }
    }
}

impl Line {
    /// Shows `pieces` on the line.
    pub fn set(&self, pieces: Vec<Piece>) {
        self.put(Row::text(pieces));
    }

    /// Shows `row` on the line.
    pub fn put(&self, row: Row) {
        *lock(&self.row) = row;
    }

    /// The row it shows.
    fn row(&self) -> Row {
        lock(&self.row).clone()
    }
}

/// How work shown by a [`Progress`] ends: blocks of rows in place of its
/// lines, the footer's left in place of the time taken and the counts when
/// one is given, and a hint on its right.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Ending {
    /// The blocks of rows.
    blocks: Vec<Vec<Row>>,
    /// The footer's left, when not the time taken and the counts.
    footer: Option<Vec<Piece>>,
    /// The hint.
    hint: String,
}

impl Ending {
    /// An ending with `rows` in place of the lines; none for none.
    pub fn new(rows: Vec<Row>) -> Self {
        Self::default().block(rows)
    }

    /// The ending with a block of `rows` after the others; an empty block
    /// is left out.
    #[must_use]
    pub fn block(mut self, rows: Vec<Row>) -> Self {
        if !rows.is_empty() {
            self.blocks.push(rows);
        }
        self
    }

    /// The ending with `left` as its footer's left.
    #[must_use]
    pub fn footer(mut self, left: Vec<Piece>) -> Self {
        self.footer = Some(left);
        self
    }

    /// The ending with `hint` on its footer's right.
    #[must_use]
    pub fn hint(mut self, hint: &str) -> Self {
        hint.clone_into(&mut self.hint);
        self
    }
}

/// What the painter does last.
#[derive(Debug)]
enum Last {
    /// Draws the sheet over the frame and leaves it.
    Keep(Sheet),
    /// Erases the frame.
    Erase,
}

/// What the stages share with the thread drawing them.
#[derive(Debug)]
struct Shared {
    /// The work, in words.
    words: String,
    /// What it works on, on the title's right.
    context: String,
    /// The header's rows: each label and its value.
    header: Vec<(&'static str, Vec<Piece>)>,
    /// The stages, top to bottom.
    stages: Vec<Arc<Stage>>,
    /// The lines under the stages, top to bottom.
    lines: Vec<Arc<Line>>,
    /// Warnings so far.
    warnings: AtomicU64,
    /// Errors so far.
    errors: AtomicU64,
    /// The footer's hint.
    hint: Mutex<String>,
    /// When the work began.
    began: Instant,
    /// What the painter draws last, once the work ends.
    last: Mutex<Option<Last>>,
    /// What the work does between its stages, where no stage counts it.
    doing: Mutex<Option<Doing>>,
}

/// What a work does between its stages: the step it leads to, what it
/// does, and when it began.
#[derive(Debug, Clone)]
struct Doing {
    /// The step it leads to, which its row names.
    label: &'static str,
    /// What it does: "naming 1,510 records".
    what: String,
    /// When it began.
    since: Instant,
}

/// What a work does between its stages, as a [`Watch`] sees it: the step
/// it leads to, what it does, and how long that has taken.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Activity {
    /// The step it leads to, which its row names.
    pub label: &'static str,
    /// What it does: "naming 1,510 records".
    pub what: String,
    /// How long it has taken.
    pub taken: Duration,
}

impl Shared {
    /// What the work `words` on `context` shares, with `header` rows, a
    /// stage for each of `stages`, each told through `told` when there is
    /// no console, and `lines` lines with nothing on them yet.
    fn new(
        words: &str,
        context: &str,
        header: Vec<(&'static str, Vec<Piece>)>,
        stages: &[Spec],
        lines: usize,
        told: Option<&Arc<Lines>>,
    ) -> Arc<Self> {
        Arc::new(Self {
            words: words.to_owned(),
            context: context.to_owned(),
            header,
            stages: stages
                .iter()
                .map(|spec| Arc::new(Stage::new(*spec, told.cloned())))
                .collect(),
            lines: (0..lines).map(|_| Arc::new(Line::default())).collect(),
            warnings: AtomicU64::new(0),
            errors: AtomicU64::new(0),
            hint: Mutex::new(String::new()),
            began: Instant::now(),
            last: Mutex::new(None),
            doing: Mutex::new(None),
        })
    }

    /// The tone of the title's words: failed once a stage failed.
    fn tone(&self) -> Tone {
        if self
            .stages
            .iter()
            .any(|stage| stage.state() == State::Failed)
        {
            Tone::Failed
        } else {
            Tone::Plain
        }
    }

    /// The warnings and errors so far, toned, each after a dot.
    fn counts(&self) -> Vec<Piece> {
        let mut pieces = Vec::new();
        let warnings = self.warnings.load(Ordering::Relaxed);
        if warnings > 0 {
            pieces.push((
                Tone::Warning,
                format!(" · {}", panel::counted(warnings, "warning", "warnings")),
            ));
        }
        let errors = self.errors.load(Ordering::Relaxed);
        if errors > 0 {
            pieces.push((
                Tone::Failed,
                format!(" · {}", panel::counted(errors, "error", "errors")),
            ));
        }
        pieces
    }

    /// The sheet of the work as it stands at `now`, `ending`'s rows in
    /// place of the lines and its footer below.
    fn sheet(&self, ending: Ending, now: Instant) -> Sheet {
        let left = self.footer_left(&ending, now);
        let mut sheet = Sheet::new(&self.words).context(&self.context);
        for (label, value) in &self.header {
            sheet = sheet.label(label, value.clone());
        }
        sheet = sheet.block(
            self.stages
                .iter()
                .map(|stage| {
                    let (mark, graphic, text) = stage.words(None, now);
                    let fraction = match graphic {
                        Graphic::Bar(fraction) => fraction,
                        Graphic::Sweep => 0.0,
                    };
                    Row::gauge(mark, stage.spec.name, fraction, text)
                })
                .collect(),
        );
        for block in ending.blocks {
            sheet = sheet.block(block);
        }
        sheet.footer(left, &ending.hint)
    }

    /// The left of `ending`'s footer: its own, or the time taken to `now`
    /// and the counts.
    fn footer_left(&self, ending: &Ending, now: Instant) -> Vec<Piece> {
        ending.footer.clone().unwrap_or_else(|| {
            let mut left = vec![plain(format!(
                "{} taken",
                panel::clock(now - self.began, false)
            ))];
            left.extend(self.counts());
            left
        })
    }
}

/// Progress being shown.
#[derive(Debug)]
pub struct Progress {
    /// What the stages share with the drawing thread.
    shared: Arc<Shared>,
    /// The thread drawing the panel, on a console.
    painter: Option<JoinHandle<()>>,
    /// Whether the work has ended.
    ended: bool,
}

impl Progress {
    /// Starts showing the work `words` on `context`, with `header` rows of
    /// labels and values, a row for each stage of `stages` and `lines`
    /// lines for the work to keep up to date: as a live panel on `surface`
    /// when it is a console, else in lines on standard error.
    pub fn start(
        words: &str,
        context: &str,
        header: Vec<(&'static str, Vec<Piece>)>,
        stages: &[Spec],
        lines: usize,
        surface: Surface,
    ) -> Self {
        Self::start_into(
            words,
            context,
            header,
            stages,
            lines,
            surface,
            Box::new(std::io::stderr()),
        )
    }

    /// As [`Progress::start`], the lines written to `writer`.
    pub(crate) fn start_into(
        words: &str,
        context: &str,
        header: Vec<(&'static str, Vec<Piece>)>,
        stages: &[Spec],
        lines: usize,
        surface: Surface,
        writer: Box<dyn Write + Send>,
    ) -> Self {
        let told = match surface {
            Surface::Lines { glyphs } => Some(Arc::new(Lines {
                out: Mutex::new(writer),
                glyphs,
            })),
            Surface::Console { .. } => None,
        };
        let shared = Shared::new(words, context, header, stages, lines, told.as_ref());
        if let Some(told) = &told {
            told.write(&title_line(words, context));
            for (label, value) in &shared.header {
                told.write(&format!("{label:<LABEL$}{}", text_of(value)));
            }
        }
        let painter = matches!(surface, Surface::Console { .. }).then(|| {
            let shared = Arc::clone(&shared);
            std::thread::spawn(move || paint(&shared, surface))
        });
        Self {
            shared,
            painter,
            ended: false,
        }
    }

    /// Starts the work as [`Progress::start`] does, drawn nowhere and told
    /// in no lines: another view shows its stages through the [`Watch`]
    /// that comes with it, as the run's panel shows the warm before play.
    pub fn silent(
        words: &str,
        context: &str,
        header: Vec<(&'static str, Vec<Piece>)>,
        stages: &[Spec],
        lines: usize,
    ) -> (Self, Watch) {
        let shared = Shared::new(words, context, header, stages, lines, None);
        let watch = Watch {
            meters: Mutex::new(shared.stages.iter().map(|_| Meter::default()).collect()),
            shared: Arc::clone(&shared),
        };
        let progress = Self {
            shared,
            painter: None,
            ended: false,
        };
        (progress, watch)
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

    /// Says what the work does now between its stages, `what`, leading to
    /// the step `label` names. A live row shows it above the lines, with how
    /// long it has taken, until [`Progress::done_doing`] or another.
    pub fn doing(&self, label: &'static str, what: impl Into<String>) {
        *lock(&self.shared.doing) = Some(Doing {
            label,
            what: what.into(),
            since: Instant::now(),
        });
    }

    /// Says the work's hand-off between its stages is over.
    pub fn done_doing(&self) {
        *lock(&self.shared.doing) = None;
    }

    /// Shows `hint` quietly on the footer's right, in place of the item at
    /// hand.
    pub fn hint(&self, hint: &str) {
        hint.clone_into(&mut lock(&self.shared.hint));
    }

    /// Counts `count` more warnings.
    pub fn warn(&self, count: u64) {
        self.shared.warnings.fetch_add(count, Ordering::Relaxed);
    }

    /// Counts `count` more errors.
    pub fn error(&self, count: u64) {
        self.shared.errors.fetch_add(count, Ordering::Relaxed);
    }

    /// Ends the work as `ending` says: any stage still running fails, and
    /// on a console the last frame stays, drawn as a sheet, never cut, with
    /// the ending's rows in place of the lines. The ending's rows and footer
    /// as lines, for standard output when it is not the panel's console.
    pub fn end(mut self, ending: Ending) -> Vec<String> {
        self.fail_running();
        let now = Instant::now();
        let mut lines: Vec<String> = ending
            .blocks
            .iter()
            .flatten()
            .flat_map(Row::lines)
            .collect();
        let mut footer = text_of(&self.shared.footer_left(&ending, now));
        if !ending.hint.is_empty() {
            footer.push_str("  ");
            footer.push_str(&ending.hint);
        }
        lines.push(footer);
        let sheet = self.shared.sheet(ending, now);
        self.stop(Last::Keep(sheet));
        lines
    }

    /// Ends the work with its lines as they are: on a console the last
    /// frame stays, drawn as a sheet. How long the work took.
    pub fn finish(mut self) -> Duration {
        self.keep();
        self.shared.began.elapsed()
    }

    /// Erases the panel, for a sheet to take its place.
    pub fn clear(mut self) {
        self.stop(Last::Erase);
    }

    /// Marks every stage still running failed.
    fn fail_running(&self) {
        for stage in &self.shared.stages {
            if stage.state() == State::Running {
                stage.fail();
            }
        }
    }

    /// Leaves the last frame, the lines as they are, the empty ones left
    /// out.
    fn keep(&mut self) {
        let rows = self
            .shared
            .lines
            .iter()
            .map(|line| line.row())
            .filter(|row| !blank(row))
            .collect();
        let sheet = self.shared.sheet(Ending::new(rows), Instant::now());
        self.stop(Last::Keep(sheet));
    }

    /// Has the painter do `last` and waits for it, once.
    fn stop(&mut self, last: Last) {
        if self.ended {
            return;
        }
        self.ended = true;
        if let Some(painter) = self.painter.take() {
            *lock(&self.shared.last) = Some(last);
            painter.thread().unpark();
            let _ = painter.join();
        }
    }
}

impl Drop for Progress {
    /// Marks any stage still running failed and leaves the last frame,
    /// unless the work has ended.
    fn drop(&mut self) {
        if self.ended {
            return;
        }
        self.fail_running();
        self.keep();
    }
}

/// A stage as a [`Watch`] sees it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Glance {
    /// Its name.
    pub name: &'static str,
    /// What its counts measure.
    pub unit: Unit,
    /// Its mark: waiting, busy, done or kept, short of its work, or failed.
    pub mark: Mark,
    /// How much is done.
    pub done: u64,
    /// How much there is to do; zero while unknown.
    pub total: u64,
    /// How much it does a second, while it runs and once measurable.
    pub rate: Option<f64>,
}

/// What the stages of a [`Progress`] drawn nowhere are doing, for another
/// view to show; it measures their rates from one look to the next.
#[derive(Debug)]
pub struct Watch {
    /// What the stages share.
    shared: Arc<Shared>,
    /// One meter per stage.
    meters: Mutex<Vec<Meter>>,
}

impl Watch {
    /// Each stage now, top to bottom, its rate measured over the last few
    /// seconds of looks.
    pub fn snapshot(&self) -> Vec<Glance> {
        let now = Instant::now();
        let mut meters = lock(&self.meters);
        self.shared
            .stages
            .iter()
            .zip(meters.iter_mut())
            .map(|(stage, meter)| {
                let done = stage.done.load(Ordering::Relaxed);
                let rate = meter.sample(now, done);
                let mark = stage.mark();
                Glance {
                    name: stage.spec.name,
                    unit: stage.spec.unit,
                    mark,
                    done,
                    total: stage.total.load(Ordering::Relaxed),
                    rate: rate.filter(|_| mark == Mark::Busy),
                }
            })
            .collect()
    }

    /// Each stage now as a live row draws it, at the rates of `glances`,
    /// which [`Watch::snapshot`] gave, one a stage in order.
    pub fn rows(&self, glances: &[Glance]) -> Vec<StageRow> {
        let now = Instant::now();
        self.shared
            .stages
            .iter()
            .zip(glances)
            .map(|(stage, glance)| StageRow::of(stage, glance.rate, now))
            .collect()
    }

    /// What the work does between its stages now, if anything.
    pub fn doing(&self) -> Option<Activity> {
        lock(&self.shared.doing).as_ref().map(|doing| Activity {
            label: doing.label,
            what: doing.what.clone(),
            taken: doing.since.elapsed(),
        })
    }

    /// The work's lines under its stages now, top to bottom, each drawn
    /// with [`live`] as the work's own panel draws it.
    pub fn lines(&self) -> Vec<Row> {
        self.shared.lines.iter().map(|line| line.row()).collect()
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

/// How a frame is drawn: the console's size, the colours, and the frame's
/// number, which moves a sweep.
#[derive(Debug, Clone, Copy)]
struct View<'a> {
    /// The console's columns.
    columns: usize,
    /// The console's rows.
    rows: usize,
    /// The colours.
    palette: &'a Palette,
    /// The frame's number.
    tick: usize,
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

/// Draws the panel until the work ends, then what it ends with.
fn paint(shared: &Shared, surface: Surface) {
    let mut painter = Painter {
        redraw: Redraw::default(),
        tick: 0,
        meters: shared.stages.iter().map(|_| Meter::default()).collect(),
    };
    tell(b"\x1b[?25l");
    loop {
        let last = lock(&shared.last).take();
        let (columns, _) = size(&surface);
        match last {
            None => {
                painter.draw(shared, &surface);
                std::thread::park_timeout(FRAME);
            }
            Some(Last::Keep(sheet)) => {
                let lines = sheet.draw(&surface);
                tell(painter.redraw.frame(&[], &lines, columns).as_bytes());
                painter.redraw.keep();
                break;
            }
            Some(Last::Erase) => {
                tell(painter.redraw.clear(columns).as_bytes());
                break;
            }
        }
    }
    tell(b"\x1b[?25h");
}

/// Writes `bytes` to standard error.
fn tell(bytes: &[u8]) {
    let mut out = std::io::stderr().lock();
    let _ = out.write_all(bytes);
    let _ = out.flush();
}

/// The columns and rows of `surface`'s console, or [`SIZE`].
fn size(surface: &Surface) -> (usize, usize) {
    surface.size().map_or(SIZE, |(columns, rows)| {
        (usize::from(columns), usize::from(rows))
    })
}

impl Painter {
    /// Draws one frame over the last.
    fn draw(&mut self, shared: &Shared, surface: &Surface) {
        let (columns, rows) = size(surface);
        let now = Instant::now();
        let rates: Vec<Option<f64>> = shared
            .stages
            .iter()
            .zip(&mut self.meters)
            .map(|(stage, meter)| meter.sample(now, stage.done.load(Ordering::Relaxed)))
            .collect();
        let view = View {
            columns,
            rows,
            palette: surface.palette(),
            tick: self.tick,
        };
        let glyphs = surface.glyphs();
        let lines: Vec<String> = render(shared, &view, &rates, now)
            .iter()
            .map(|line| glyphs.draw(line))
            .collect();
        tell(self.redraw.frame(&[], &lines, columns).as_bytes());
        self.tick += 1;
    }
}

/// The panel's lines for `view` at `now`, each stage at its rate in
/// `rates`: framed and no taller than the console leaves room for, the
/// credits going first, then the header's rows and then the oldest lines;
/// the compact form on a console too narrow or too low for the frame.
fn render(shared: &Shared, view: &View<'_>, rates: &[Option<f64>], now: Instant) -> Vec<String> {
    let Some(width) = panel::frame_width(view.columns).filter(|_| view.rows >= LOWEST) else {
        return compact(shared, view, rates, now);
    };
    let inner = width - 4;
    let palette = view.palette;
    let title = vec![panel::title_row(
        &[(shared.tone(), shared.words.clone())],
        &shared.context,
        inner,
        palette,
    )];
    let mut header: Vec<String> = shared
        .header
        .iter()
        .map(|(label, value)| {
            panel::label_row(label, &cut_path(value, inner - LABEL), inner, palette)
        })
        .collect();
    let stages: Vec<String> = shared
        .stages
        .iter()
        .zip(rates)
        .map(|(stage, rate)| stage_row(stage, *rate, inner, view, now))
        .collect();
    let mut lines: Vec<String> = shared
        .lines
        .iter()
        .flat_map(|line| live(&line.row(), inner, palette))
        .collect();
    if let Some(doing) = lock(&shared.doing).as_ref() {
        let taken = now.saturating_duration_since(doing.since);
        let row = activity_row(doing.label, &doing.what, taken, inner, view.tick, palette);
        lines.insert(0, row);
    }
    let footer = vec![footer_row(shared, rates, inner, palette, now)];
    let mut ending = panel::bottom(width, palette);
    let room = view.rows - 1;
    let tall = |header: &[String], lines: &[String], ending: &[String]| {
        height(
            &[
                title.as_slice(),
                header,
                stages.as_slice(),
                lines,
                footer.as_slice(),
            ],
            ending,
        ) > room
    };
    if tall(&header, &lines, &ending) {
        ending = vec![panel::base(width, palette)];
    }
    while tall(&header, &lines, &ending) && !header.is_empty() {
        header.pop();
    }
    while tall(&header, &lines, &ending) && !lines.is_empty() {
        lines.remove(0);
    }
    if tall(&header, &lines, &ending) {
        return compact(shared, view, rates, now);
    }
    let mut out = vec![panel::top(width, palette)];
    let sections = [title, header, stages, lines, footer];
    for (index, section) in sections
        .iter()
        .filter(|section| !section.is_empty())
        .enumerate()
    {
        if index > 0 {
            out.push(panel::rule(width, palette));
        }
        out.extend(section.iter().map(|line| panel::edge(line, palette)));
    }
    out.extend(ending);
    out
}

/// The lines `sections` take in a frame that `ending` ends, a rule
/// between each two that hold any.
fn height(sections: &[&[String]], ending: &[String]) -> usize {
    let filled: Vec<usize> = sections
        .iter()
        .map(|section| section.len())
        .filter(|&lines| lines > 0)
        .collect();
    1 + filled.iter().sum::<usize>() + filled.len().saturating_sub(1) + ending.len()
}

/// `value` with its first path cut in the middle, keeping its file name,
/// so that the whole fits in `room` columns where it can.
fn cut_path(value: &[Piece], room: usize) -> Vec<Piece> {
    let mut over = panel::pieces_width(value).saturating_sub(room);
    value
        .iter()
        .map(|(tone, text)| {
            let width = text.chars().count();
            if over > 0 && text.contains('\\') && width > over {
                let cut = panel::clip_middle(text, width - over);
                over = 0;
                (*tone, cut)
            } else {
                (*tone, text.clone())
            }
        })
        .collect()
}

/// The live row of what a work does between its stages, `inner` columns
/// wide at `tick`: busy, the step it leads to, `label`, as its name, a
/// block sweeping its graphic column, then `what` it does and how long it
/// has taken, `taken`, from a tenth of a second up, the time given way
/// first where it does not fit.
/// Another view showing a [`Progress`] through its [`Watch`] draws it with
/// this, so it looks the same there.
pub fn activity_row(
    label: &str,
    what: &str,
    taken: Duration,
    inner: usize,
    tick: usize,
    palette: &Palette,
) -> String {
    let cells = panel::graphic_cells(inner);
    let drawn = sweep(cells, tick, Tone::Accent, palette);
    let room = inner.saturating_sub(panel::NAME + cells + 1);
    let mut text = vec![plain(what)];
    if taken >= SHORTEST {
        text.extend([quiet(" · "), plain(duration(taken))]);
    }
    panel::status_row(
        Mark::Busy,
        label,
        Some(&drawn),
        &panel::shortened(text, room),
        inner,
        palette,
    )
}

/// `stage`'s row at `rate`, `inner` columns wide, as [`StageRow::draw`]
/// draws it.
fn stage_row(
    stage: &Stage,
    rate: Option<f64>,
    inner: usize,
    view: &View<'_>,
    now: Instant,
) -> String {
    StageRow::of(stage, rate, now).draw(inner, view.tick, view.palette)
}

/// `row` as a live panel draws it, `inner` columns wide: each of its lines
/// cut to fit, a detail left out whole when it does not fit; none for an
/// empty line. Another view that shows a [`Progress`]'s lines through its
/// [`Watch`] draws them with it, so they look the same there.
pub fn live(row: &Row, inner: usize, palette: &Palette) -> Vec<String> {
    let under = |more: &[crate::sheet::Under]| -> Vec<String> {
        more.iter()
            .map(|line| panel::continued(&line.text, inner, palette))
            .collect()
    };
    match row {
        Row::Status {
            mark,
            name,
            bar,
            text,
            more,
        } => {
            let cells = panel::graphic_cells(inner);
            let graphic = bar.map(|(fraction, tone)| panel::bar(fraction, cells, tone, palette));
            let mut lines = vec![panel::status_row(
                *mark,
                name,
                graphic.as_deref(),
                text,
                inner,
                palette,
            )];
            lines.extend(under(more));
            lines
        }
        Row::Timed {
            mark,
            field,
            text,
            detail,
            more,
        } => {
            let mut lines = vec![panel::timed_row(*mark, field, text, detail, inner, palette)];
            lines.extend(under(more));
            lines
        }
        Row::Item { mark, text, detail } => {
            vec![panel::item_row(*mark, text, detail, inner, palette)]
        }
        Row::Workers {
            mark,
            name,
            cells,
            span,
            text,
        } => vec![panel::workers_row(
            *mark, name, cells, *span, text, inner, palette,
        )],
        Row::Text(pieces) if pieces.is_empty() => Vec::new(),
        Row::Text(pieces) => vec![panel::fit(pieces, inner, palette)],
        Row::Line(line) => vec![panel::spread(
            &line.text,
            &[quiet(line.detail.clone())],
            inner,
            palette,
        )],
    }
}

/// The footer, `inner` columns wide: the time elapsed and left, the
/// warnings and errors, then quietly on the right the hint, or the item at
/// hand when there is none.
fn footer_row(
    shared: &Shared,
    rates: &[Option<f64>],
    inner: usize,
    palette: &Palette,
    now: Instant,
) -> String {
    let mut left = vec![plain(format!(
        "{} elapsed",
        panel::clock(now - shared.began, false)
    ))];
    if let Some(remaining) = remaining(shared, rates) {
        left.push(quiet(" · "));
        left.push(plain(format!(
            "about {} left",
            panel::clock(remaining, false)
        )));
    }
    left.extend(shared.counts());
    let hint = lock(&shared.hint).clone();
    let right = if hint.is_empty() {
        shared
            .stages
            .iter()
            .rev()
            .find(|stage| stage.state() == State::Running)
            .map_or_else(String::new, |stage| lock(&stage.item).clone())
    } else {
        hint
    };
    panel::spread(&left, &[quiet(right)], inner, palette)
}

/// The time the running stages with whole totals need at their `rates`,
/// the longest of them; a stage whose rate another row shows is left to
/// that row, which says its own time left.
fn remaining(shared: &Shared, rates: &[Option<f64>]) -> Option<Duration> {
    shared
        .stages
        .iter()
        .zip(rates)
        .filter(|(stage, _)| {
            stage.state() == State::Running
                && !stage.open.load(Ordering::Relaxed)
                && !stage.rate_elsewhere.load(Ordering::Relaxed)
        })
        .filter_map(|(stage, rate)| {
            let total = stage.total.load(Ordering::Relaxed);
            let done = stage.done.load(Ordering::Relaxed);
            let rate = rate.filter(|&rate| rate > 0.0 && total > done)?;
            Some(seconds_left(total - done, rate))
        })
        .max()
}

/// The compact form, for a console too narrow or too low for the frame:
/// the title with the time, then each stage and each line on a line of its
/// own, cut to fit, no more lines than the console has rows to spare and no
/// line reaching its last column.
fn compact(shared: &Shared, view: &View<'_>, rates: &[Option<f64>], now: Instant) -> Vec<String> {
    let width = view.columns.saturating_sub(1).max(1);
    let palette = view.palette;
    let mut lines = vec![panel::fit(
        &[
            (Tone::Title, BRAND.to_owned()),
            quiet(" · "),
            (shared.tone(), shared.words.clone()),
            plain(format!(" · {}", panel::clock(now - shared.began, false))),
        ],
        width,
        palette,
    )];
    for (stage, rate) in shared.stages.iter().zip(rates) {
        let (mark, _, text) = stage.words(*rate, now);
        lines.push(panel::fit(
            &headed(mark, stage.spec.name, text),
            width,
            palette,
        ));
    }
    if let Some(doing) = lock(&shared.doing).as_ref() {
        let taken = now.saturating_duration_since(doing.since);
        let text = vec![
            plain(doing.what.clone()),
            quiet(" · "),
            plain(duration(taken)),
        ];
        lines.push(panel::fit(
            &headed(Mark::Busy, doing.label, text),
            width,
            palette,
        ));
    }
    for row in shared.lines.iter().map(|line| line.row()) {
        if !blank(&row) {
            lines.push(panel::fit(&flat(&row), width, palette));
        }
    }
    lines.truncate(view.rows.saturating_sub(1).max(1));
    lines
}

/// Whether `row` is an empty line, which takes no row.
fn blank(row: &Row) -> bool {
    matches!(row, Row::Text(pieces) if pieces.is_empty())
}

/// `mark` and `name` before `text`, as a status row's head has them.
fn headed(mark: Mark, name: &str, text: Vec<Piece>) -> Vec<Piece> {
    let mut pieces = vec![
        (mark.tone(), mark.glyph().to_string()),
        plain(" "),
        (Tone::Bold, format!("{name:<NAME_TEXT$}")),
        plain(" "),
    ];
    pieces.extend(text);
    pieces
}

/// `row` on one line, as pieces, its detail after its text.
fn flat(row: &Row) -> Vec<Piece> {
    let marked = |mark: &Mark, text: String, detail: &str| {
        let mut pieces = vec![(mark.tone(), mark.glyph().to_string()), plain(text)];
        if !detail.is_empty() {
            pieces.push(quiet(format!("  {detail}")));
        }
        pieces
    };
    match row {
        Row::Status {
            mark, name, text, ..
        } => headed(*mark, name, text.clone()),
        Row::Timed {
            mark,
            field,
            text,
            detail,
            ..
        } => marked(mark, format!(" {field:>FIELD$}  {text}"), detail),
        Row::Item { mark, text, detail } => marked(mark, format!(" {text}"), detail),
        Row::Workers {
            mark,
            name,
            cells,
            text,
            ..
        } => {
            let mut pieces = cells.clone();
            pieces.push(plain("  "));
            pieces.extend(text.iter().cloned());
            headed(*mark, name, pieces)
        }
        Row::Text(pieces) => pieces.clone(),
        Row::Line(line) => {
            let mut pieces = line.text.clone();
            if !line.detail.is_empty() {
                pieces.push(quiet(format!("  {}", line.detail)));
            }
            pieces
        }
    }
}

/// A bar of `cells` columns with a block in `tone` sweeping across it, for
/// work whose total still grows.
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

/// The title's line for lines: Ravana, `words` and `context`.
fn title_line(words: &str, context: &str) -> String {
    if context.is_empty() {
        format!("{BRAND} · {words}")
    } else {
        format!("{BRAND} · {words} · {context}")
    }
}

/// A row's line for lines: `mark`, `name` in its column and `text`.
fn row_line(mark: Mark, name: &str, text: &[Piece]) -> String {
    format!("{} {name:<NAME_TEXT$} {}", mark.glyph(), text_of(text))
}

/// The text of `pieces`, without their tones.
fn text_of(pieces: &[Piece]) -> String {
    pieces.iter().map(|(_, text)| text.as_str()).collect()
}

/// `text`, plain.
fn plain(text: impl Into<String>) -> Piece {
    (Tone::Plain, text.into())
}

/// `text`, quiet.
fn quiet(text: impl Into<String>) -> Piece {
    (Tone::Quiet, text.into())
}

/// Adds `rate` a second in `unit` to `text` after a dot, once it is known
/// and shows more than none.
fn with_rate(text: &mut Vec<Piece>, unit: Unit, rate: Option<f64>) {
    if let Some(rate) = rate.filter(|rate| rate.round() >= 1.0) {
        text.push(quiet(" · "));
        text.push(plain(per_second(unit, rate)));
    }
}

/// Locks `mutex`, whatever a panicking holder left.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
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

/// `done` of `total` in `unit`, a unit said once: 1,186 of 2,526, or 31.0
/// of 67.4 MiB.
pub fn part(unit: Unit, done: u64, total: u64) -> String {
    match unit {
        Unit::Items => format!("{} of {}", grouped(done), grouped(total)),
        Unit::Bytes => {
            let whole = bytes(total);
            let name = whole.rsplit(' ').next().unwrap_or_default();
            format!("{} of {whole}", bytes_in(done, name))
        }
    }
}

/// `value` bytes in the binary unit `name`, to one decimal and without the
/// unit; whole bytes for bytes.
#[expect(
    clippy::cast_precision_loss,
    reason = "byte counts are shown to one decimal"
)]
fn bytes_in(value: u64, name: &str) -> String {
    let power = BYTE_UNITS
        .iter()
        .position(|unit| *unit == name)
        .unwrap_or(0);
    if power == 0 {
        return value.to_string();
    }
    let scale = (0..power).fold(1.0_f64, |scale, _| scale * 1024.0);
    format!("{:.1}", value as f64 / scale)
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
    use std::io::Write;
    use std::sync::atomic::AtomicU64;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use super::{
        EMPTY, Ending, FILLED, Glance, Graphic, Line, Progress, Shared, Spec, Stage, StageRow,
        Times, Tone, Unit, View, Watch, activity_row, blank, live, quiet, render, stage_row,
    };
    use crate::panel::{
        BRAND, COLOURED, Glyphs, LOWEST, Mark, NARROWEST, PLAIN, Palette, Piece, Surface, WIDEST,
        base, shortened, square_glyph, stray_glyphs, visible_width,
    };
    use crate::sheet::Row;

    /// The shaders stage of a warm.
    const SHADERS: Spec = Spec {
        name: "shaders",
        unit: Unit::Items,
        did: "translated",
        waits: "waiting",
    };

    /// The book stage of a warm.
    const BOOK: Spec = Spec {
        name: "book",
        unit: Unit::Bytes,
        did: "read",
        waits: "after the shaders",
    };

    /// The pipelines stage of a warm.
    const PIPELINES: Spec = Spec {
        name: "pipelines",
        unit: Unit::Items,
        did: "built",
        waits: "after the book",
    };

    /// The rates of the sample's stages: the pipelines' measured.
    const RATES: [Option<f64>; 3] = [None, None, Some(5.8)];

    /// Lines written to it, kept to be read.
    #[derive(Debug, Clone, Default)]
    struct Captured(Arc<Mutex<Vec<u8>>>);

    impl Write for Captured {
        /// Keeps `bytes`.
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }

        /// Keeps nothing back.
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl Captured {
        /// What was written, line by line.
        fn lines(&self) -> Vec<String> {
            String::from_utf8(self.0.lock().unwrap().clone())
                .unwrap()
                .lines()
                .map(str::to_owned)
                .collect()
        }
    }

    /// `text`, plain.
    fn plain(text: &str) -> Piece {
        (Tone::Plain, text.to_owned())
    }

    /// Sets `stage`'s times: begun `from` after `began`, run for `took`.
    fn timed(stage: &Stage, began: Instant, from: Duration, took: Duration) {
        *stage.times.lock().unwrap() = Times {
            began: Some(began + from),
            ended: Some(began + from + took),
        };
    }

    /// The warm the README shows, part done, with the figures of a first
    /// warm on the RTX 5070 Laptop GPU: every shader translated, the book of
    /// pipelines read and the pipelines play asked for being built.
    fn warm_sample(now: Instant) -> Shared {
        let began = now.checked_sub(Duration::from_secs(258)).unwrap_or(now);
        let shaders = Stage::new(SHADERS, None);
        shaders.begin(26_503);
        shaders.reach(26_503);
        shaders.finish();
        timed(&shaders, began, Duration::ZERO, Duration::from_secs(65));
        let book = Stage::new(BOOK, None);
        book.begin(48_318_382);
        book.reach(48_318_382);
        book.finish();
        timed(
            &book,
            began,
            Duration::from_secs(65),
            Duration::from_millis(400),
        );
        let pipelines = Stage::new(PIPELINES, None);
        pipelines.begin(2_526);
        pipelines.reach(1_186);
        pipelines.show("#41,207");
        let counts = Arc::new(Line::default());
        counts.set(vec![plain(
            "built 1,186 · queued 1,324 · refused 0 · set aside 0",
        )]);
        let workers = Arc::new(Line::default());
        workers.set(vec![
            plain("workers "),
            (Tone::Accent, FILLED.repeat(16)),
            plain("  16 of 16 building · 13.9 GiB of commit left"),
        ]);
        Shared {
            words: String::from("warming pipelines"),
            context: String::from("1.0.2.1 · Xbox Series X"),
            header: vec![(
                "graphics",
                vec![
                    plain("NVIDIA GeForce RTX 5070 Laptop GPU"),
                    (Tone::Quiet, String::from(" · ")),
                    plain("driver 621.47"),
                ],
            )],
            stages: vec![Arc::new(shaders), Arc::new(book), Arc::new(pipelines)],
            lines: vec![counts, workers],
            warnings: AtomicU64::new(0),
            errors: AtomicU64::new(0),
            hint: Mutex::new(String::from("Ctrl+C here stops; the next warm goes on")),
            began,
            last: Mutex::new(None),
            doing: Mutex::new(None),
        }
    }

    /// `shared` drawn live on a console `columns` by `rows`.
    fn drawn(shared: &Shared, columns: usize, rows: usize, palette: &Palette) -> Vec<String> {
        let view = View {
            columns,
            rows,
            palette,
            tick: 2,
        };
        render(shared, &view, &RATES, Instant::now())
    }

    /// Progress told in lines through a writer kept to be read: `stages`
    /// and `lines` lines, without a header, in `glyphs`.
    fn told(stages: &[Spec], glyphs: Glyphs) -> (Progress, Captured) {
        let captured = Captured::default();
        let progress = Progress::start_into(
            "warming pipelines",
            "",
            Vec::new(),
            stages,
            0,
            Surface::Lines { glyphs },
            Box::new(captured.clone()),
        );
        (progress, captured)
    }

    /// The warm the README shows: the warm sample's shaders translated and
    /// book read, then its pipelines built, those ready before apart from
    /// those built now, the rate left to the workers graph of the builders,
    /// and no notes.
    fn building_sample(now: Instant) -> Shared {
        let mut shared = warm_sample(now);
        let pipelines = Stage::new(PIPELINES, None);
        pipelines.begin(9_184);
        pipelines.reach(8_874);
        pipelines.ready(7_674);
        pipelines.rate_elsewhere();
        shared.stages[2] = Arc::new(pipelines);
        let quiet = |words: &str| (Tone::Quiet, String::from(words));
        let graph = Arc::new(Line::default());
        graph.put(Row::workers(
            Mark::Busy,
            "building",
            vec![(Tone::Done, FILLED.to_owned()); 24],
            32,
            vec![
                plain("24 of 24 busy"),
                quiet(" · "),
                plain("1,200 of 1,510"),
                quiet(" built"),
                quiet(" · "),
                plain("6/s"),
                quiet(" · "),
                quiet("about "),
                plain("52 s"),
                quiet(" left"),
            ],
        ));
        shared.lines = vec![graph, Arc::new(Line::default())];
        shared
    }

    /// The rates of [`building_sample`]'s stages: the pipelines'.
    const BUILDING_RATES: [Option<f64>; 3] = [None, None, Some(6.2)];

    /// The warm panel as consoles of the usual sizes draw it, for a look by
    /// eye: with `RAVANA_PREVIEW_DIR` set, each is written there as
    /// `warm-<columns>x<rows>.txt` without colour, the README's 81 by 40, the
    /// widest, a low 81 by 24 and a narrow 60 by 30, and once more at 81 by
    /// 40 with a line of records left out by choice.
    #[test]
    fn previews_the_warm_panel() {
        let Some(folder) = std::env::var_os("RAVANA_PREVIEW_DIR").map(std::path::PathBuf::from)
        else {
            return;
        };
        let now = Instant::now();
        let shared = building_sample(now);
        for (columns, rows) in [(81, 40), (WIDEST + 1, 50), (81, 24), (60, 30)] {
            let view = View {
                columns,
                rows,
                palette: &PLAIN,
                tick: 2,
            };
            let drawn = render(&shared, &view, &BUILDING_RATES, now).join("\n");
            std::fs::write(folder.join(format!("warm-{columns}x{rows}.txt")), drawn).unwrap();
        }
        let left_out = building_sample(now);
        left_out.lines[1].set(vec![
            (Tone::Quiet, String::from("left out ")),
            plain("1,000"),
            (Tone::Quiet, String::from(" by design (ray tracing off)")),
        ]);
        let view = View {
            columns: 81,
            rows: 40,
            palette: &PLAIN,
            tick: 2,
        };
        let drawn = render(&left_out, &view, &BUILDING_RATES, now).join("\n");
        std::fs::write(folder.join("warm-left-out-81x40.txt"), drawn).unwrap();
    }

    /// A watch gives each stage as the live panel draws it, at the rates of
    /// its glances: the same mark, bar and words. So another view draws the
    /// stages exactly as the work's own panel does.
    #[test]
    fn a_watch_draws_its_stages_as_the_panel_does() {
        let (progress, watch) =
            Progress::silent("", "", Vec::new(), &[SHADERS, BOOK, PIPELINES], 0);
        let shaders = progress.stage(0);
        shaders.begin(26_503);
        shaders.reach(14_207);
        let pipelines = progress.stage(2);
        pipelines.begin(2_526);
        pipelines.reach(1_186);
        let mut glances = watch.snapshot();
        glances[0].rate = Some(202.0);
        glances[2].rate = Some(5.8);
        let rows = watch.rows(&glances);
        let words = |row: &StageRow| -> String {
            row.text.iter().map(|(_, words)| words.as_str()).collect()
        };
        assert_eq!(rows.len(), 3);
        assert_eq!((rows[0].mark, rows[0].name), (Mark::Busy, "shaders"));
        assert_eq!(words(&rows[0]), "14,207 of 26,503 translated · 202/s · 53%");
        assert_eq!(
            (rows[1].mark, words(&rows[1]).as_str()),
            (Mark::Waiting, "after the shaders")
        );
        assert_eq!(words(&rows[2]), "1,186 of 2,526 built · 6/s · 46%");
        let view = View {
            columns: 81,
            rows: 40,
            palette: &PLAIN,
            tick: 2,
        };
        assert_eq!(
            rows[2].draw(76, 2, &PLAIN),
            stage_row(&pipelines, Some(5.8), 76, &view, Instant::now())
        );
        progress.clear();
    }

    /// A stage with a part ready before shows that part apart from its
    /// work now, its bar counting it as done. Held, it waits, with what is
    /// left and why. Ended with words, it says them. A rate that rounds to
    /// none, a rate another row shows and a time under a tenth of a second
    /// stay out of its row.
    #[test]
    fn stages_tell_what_was_ready_and_what_waits() {
        let now = Instant::now();
        let text = |stage: &Stage, rate: Option<f64>| {
            let (mark, graphic, pieces) = stage.words(rate, now);
            let words: String = pieces.iter().map(|(_, words)| words.as_str()).collect();
            (mark, graphic, words)
        };
        let pipelines = Stage::new(PIPELINES, None);
        pipelines.begin(9_184);
        pipelines.reach(7_674);
        pipelines.ready(7_674);
        pipelines.hold("to build", "waiting for the shaders");
        assert_eq!(pipelines.mark(), Mark::Waiting);
        assert_eq!(
            text(&pipelines, Some(6.2)),
            (
                Mark::Waiting,
                Graphic::Bar(7_674.0 / 9_184.0),
                String::from("7,674 ready · 1,510 to build · waiting for the shaders")
            )
        );
        pipelines.go();
        pipelines.reach(8_874);
        assert_eq!(pipelines.mark(), Mark::Busy);
        assert_eq!(
            text(&pipelines, Some(6.2)).2,
            "7,674 ready · 1,200 of 1,510 built · 6/s"
        );
        assert_eq!(
            text(&pipelines, Some(0.3)).2,
            "7,674 ready · 1,200 of 1,510 built"
        );
        pipelines.rate_elsewhere();
        assert_eq!(
            text(&pipelines, Some(6.2)).2,
            "7,674 ready · 1,200 of 1,510 built"
        );
        pipelines.reach(9_184);
        pipelines.finish();
        assert_eq!(text(&pipelines, None).2, "7,674 ready · 1,510 built");
        let ready = Stage::new(PIPELINES, None);
        ready.begin(9_184);
        ready.reach(9_184);
        ready.ready(9_184);
        ready.finish();
        assert_eq!(text(&ready, None).2, "9,184 ready");
        let nothing = Stage::new(PIPELINES, None);
        nothing.finish_saying(vec![quiet("nothing to do")]);
        assert_eq!(
            text(&nothing, None),
            (Mark::Done, Graphic::Bar(1.0), String::from("nothing to do"))
        );
        let quick = Stage::new(BOOK, None);
        quick.begin(48_339_763);
        quick.reach(48_339_763);
        quick.finish();
        assert_eq!(text(&quick, None).2, "46.1 MiB read");
        let starting = Stage::new(SHADERS, None);
        starting.begin(26_503);
        assert_eq!(text(&starting, Some(0.2)).2, "0 of 26,503 translated · 0%");
        let writing = Stage::new(PIPELINES, None);
        writing.open();
        writing.begin(0);
        assert_eq!(
            text(&writing, None),
            (Mark::Busy, Graphic::Sweep, String::from("under way"))
        );
    }

    /// A row of workers draws its cells in the graphic column: a cell for
    /// each worker where the column holds them all, else two or more to a
    /// cell, filled where half of its workers are. Its text starts where
    /// the stage rows' text does, and gives way from its end.
    #[test]
    fn workers_rows_keep_to_the_grid() {
        let cells = |busy: usize, workers: usize| -> Vec<Piece> {
            (0..workers)
                .map(|index| {
                    if index < busy {
                        (Tone::Done, FILLED.to_owned())
                    } else {
                        (Tone::Quiet, EMPTY.to_owned())
                    }
                })
                .collect()
        };
        let words = vec![
            plain("24 of 32 busy"),
            quiet(" · "),
            plain("16,816 of 26,503"),
            quiet(" · "),
            plain("533/s"),
        ];
        let row = Row::workers(Mark::Busy, "translating", cells(24, 32), 32, words);
        let wide = live(&row, 296, &PLAIN).join("");
        assert_eq!(
            wide.trim_end(),
            format!(
                "● translating {}{}{} 24 of 32 busy · 16,816 of 26,503 · 533/s",
                FILLED.repeat(24),
                EMPTY.repeat(8),
                " ".repeat(14)
            )
        );
        let narrow = live(&row, 76, &PLAIN).join("");
        assert_eq!(
            narrow.trim_end(),
            format!(
                "● translating {}{}{} 24 of 32 busy · 16,816 of 26,503",
                FILLED.repeat(12),
                EMPTY.repeat(4),
                " ".repeat(6)
            )
        );
        let stage = Stage::new(SHADERS, None);
        stage.begin(26_503);
        stage.reach(16_816);
        let view = View {
            columns: 297,
            rows: 50,
            palette: &PLAIN,
            tick: 0,
        };
        let stage_line = stage_row(&stage, None, 296, &view, Instant::now());
        let start = |line: &str, word: &str| {
            line.char_indices()
                .position(|(at, _)| line[at..].starts_with(word))
        };
        assert_eq!(start(&wide, "24 of"), start(&stage_line, "16,816 of"));
        let shared = Row::workers(Mark::Busy, "building", cells(1, 2), 32, Vec::new());
        assert!(
            live(&shared, 76, &PLAIN)[0].starts_with(&format!("● building    {FILLED} ")),
            "{:?}",
            live(&shared, 76, &PLAIN)
        );
    }

    /// What a work does between its stages shows as a live row: busy, the
    /// step it leads to as its name, a sweep that moves with the frames,
    /// then what it does and how long it has taken. A watch sees it until
    /// it is done.
    #[test]
    fn a_hand_off_shows_as_a_live_row() {
        let (progress, watch) = Progress::silent("", "", Vec::new(), &[SHADERS], 1);
        progress.doing("translating", "reading the shader archive");
        let seen = watch.doing().unwrap();
        assert_eq!(
            (seen.label, seen.what.as_str()),
            ("translating", "reading the shader archive")
        );
        let row = |taken: u64, tick: usize| {
            activity_row(
                "translating",
                "reading the shader archive",
                Duration::from_millis(taken),
                76,
                tick,
                &PLAIN,
            )
        };
        let first = row(1_200, 0);
        assert!(first.starts_with("● translating "), "{first}");
        assert!(
            first
                .trim_end()
                .ends_with("reading the shader archive · 1.2 s"),
            "{first}"
        );
        assert_ne!(first, row(1_200, 1));
        assert_ne!(first, row(1_450, 0));
        progress.done_doing();
        assert_eq!(watch.doing(), None);
        progress.clear();
    }

    /// A stage's row too wide for its room leaves out its percentage, then
    /// its rate, never its count: the shaders translating at 80 columns
    /// keep their count and rate, at 60 their count alone.
    #[test]
    fn stage_rows_leave_out_what_does_not_fit() {
        let now = Instant::now();
        let stage = Stage::new(SHADERS, None);
        stage.begin(26_503);
        stage.reach(14_207);
        let (_, _, text) = stage.words(Some(202.0), now);
        let words = |pieces: &[Piece]| -> String {
            pieces.iter().map(|(_, words)| words.as_str()).collect()
        };
        assert_eq!(
            words(&shortened(text.clone(), 80)),
            "14,207 of 26,503 translated · 202/s · 53%"
        );
        assert_eq!(
            words(&shortened(text.clone(), 39)),
            "14,207 of 26,503 translated · 202/s"
        );
        assert_eq!(
            words(&shortened(text.clone(), 30)),
            "14,207 of 26,503 translated"
        );
        assert_eq!(words(&shortened(text, 10)), "14,207 of 26,503 translated");
    }

    /// An empty line takes no row: not in the live panel, not in the
    /// compact form and not in the frame left at the end.
    #[test]
    fn empty_lines_take_no_row() {
        let now = Instant::now();
        let shared = warm_sample(now);
        let full = drawn(&shared, 81, 40, &PLAIN);
        let compact = drawn(&shared, 60, 40, &PLAIN);
        let mut emptied = warm_sample(now);
        emptied.lines.push(Arc::new(Line::default()));
        emptied.lines.insert(0, Arc::new(Line::default()));
        assert_eq!(drawn(&emptied, 81, 40, &PLAIN).len(), full.len());
        assert_eq!(drawn(&emptied, 60, 40, &PLAIN).len(), compact.len());
        assert!(blank(&Row::text(Vec::new())));
        assert!(!blank(&Row::text(vec![plain("built 1")])));
    }

    /// The README shows the warm panel exactly as it is drawn: 80 columns
    /// wide in a console of 81 columns and 40 rows, without colour, its
    /// pipelines being built once the shaders were translated.
    #[test]
    fn readme_shows_the_warm_panel() {
        let now = Instant::now();
        let view = View {
            columns: 81,
            rows: 40,
            palette: &PLAIN,
            tick: 2,
        };
        let block = render(&building_sample(now), &view, &BUILDING_RATES, now).join("\n");
        let readme = include_str!("../../../README.md").replace("\r\n", "\n");
        assert!(
            readme.contains(&block),
            "README.md should show the warm panel as drawn:\n{block}"
        );
    }

    /// Every line of the live panel and of the last frame it leaves is
    /// exactly as wide as the frame, at every width a frame takes, coloured
    /// or not, with a header, lines and ending rows.
    #[test]
    fn lines_align() {
        let shared = warm_sample(Instant::now());
        let ending = Ending::new(vec![
            Row::status(
                Mark::Done,
                "ready",
                vec![plain("2,526 of 2,526 ready for this game, driver and card")],
            ),
            Row::status(
                Mark::Info,
                "memory",
                vec![plain(
                    "half under 1.0 MiB · 99 in 100 under 21.0 MiB · most 1.1 GiB",
                )],
            ),
        ])
        .hint("the next warm builds only what is new");
        for width in NARROWEST..=WIDEST {
            for palette in [&COLOURED, &PLAIN] {
                let lines = drawn(&shared, width + 1, 40, palette);
                assert_eq!(lines.len(), 16);
                for line in &lines {
                    assert_eq!(visible_width(line), width, "{width}: {line}");
                }
                for line in shared
                    .sheet(ending.clone(), Instant::now())
                    .framed(width + 1, palette)
                {
                    assert_eq!(visible_width(&line), width, "{width}: {line}");
                }
            }
        }
    }

    /// The live panel is never taller than the console leaves room for:
    /// the credits go first, then the header, then the oldest lines, then
    /// the frame for the compact form, the plain bottom edge kept while
    /// the frame is; no line reaches the console's last column.
    #[test]
    fn fits_height() {
        let mut shared = warm_sample(Instant::now());
        shared.lines = (1..=8)
            .map(|file| {
                let line = Arc::new(Line::default());
                line.put(Row::item(
                    Mark::Done,
                    &format!("file{file}.dll"),
                    "1.0 MiB · signed by NVIDIA",
                ));
                line
            })
            .collect();
        for rows in 1..=40 {
            for columns in [1, 30, 64, 65, 81, 120, WIDEST] {
                let lines = drawn(&shared, columns, rows, &COLOURED);
                assert!(lines.len() < rows.max(2), "{columns}x{rows}: {lines:#?}");
                for line in &lines {
                    assert!(
                        visible_width(line) < columns.max(2),
                        "{columns}x{rows}: {line}"
                    );
                }
            }
        }
        let has = |lines: &[String], text: &str| lines.iter().any(|line| line.contains(text));
        let credited = drawn(&shared, 81, 23, &PLAIN);
        assert_eq!(credited.len(), 22);
        assert!(has(&credited, "Made with"));
        let whole = drawn(&shared, 81, 22, &PLAIN);
        assert_eq!(whole.len(), 20);
        assert!(has(&whole, "graphics") && !has(&whole, "Released under"));
        assert_eq!(whole.last(), Some(&base(80, &PLAIN)));
        assert_eq!(drawn(&shared, 81, 21, &PLAIN).len(), 20);
        let headless = drawn(&shared, 81, 20, &PLAIN);
        assert_eq!(headless.len(), 18);
        assert!(!has(&headless, "graphics") && has(&headless, "file1.dll"));
        let lowest = drawn(&shared, 81, LOWEST, &PLAIN);
        assert_eq!(lowest.len(), 17);
        assert!(!has(&lowest, "file1.dll") && has(&lowest, "file8.dll"));
        let compact = drawn(&shared, 81, LOWEST - 1, &PLAIN);
        assert!(!has(&compact, "│") && compact.len() == 12);
        assert_eq!(drawn(&shared, 81, 6, &PLAIN).len(), 5);
    }

    /// A console too narrow for the frame gets the compact form: the title
    /// with the time, then each stage and each line on a line of its own.
    #[test]
    fn compact_below_narrowest() {
        let shared = warm_sample(Instant::now());
        let lines = drawn(&shared, 60, 40, &PLAIN);
        assert_eq!(
            lines[0].trim_end(),
            format!("{BRAND} · warming pipelines · 4:18")
        );
        assert_eq!(
            lines[3].trim_end(),
            "● pipelines   1,186 of 2,526 built · 6/s · 46%"
        );
        assert_eq!(lines.len(), 6);
        for line in &lines {
            assert_eq!(visible_width(line), 59, "{line}");
        }
    }

    /// Each stage's row says what it did: a running one its part, rate and
    /// percentage; one whose total still grows what is done so far; a done
    /// one how much in how long; one kept from before, one short of its
    /// work and one that failed each so.
    #[test]
    fn words_stages() {
        let now = Instant::now();
        let text = |stage: &Stage, rate: Option<f64>| {
            let (mark, _, pieces) = stage.words(rate, now);
            let text: String = pieces.iter().map(|(_, text)| text.as_str()).collect();
            (mark, text)
        };
        let stage = Stage::new(PIPELINES, None);
        assert_eq!(
            text(&stage, None),
            (Mark::Waiting, String::from("after the book"))
        );
        stage.begin(2_526);
        stage.reach(1_186);
        assert_eq!(
            text(&stage, Some(5.8)),
            (Mark::Busy, String::from("1,186 of 2,526 built · 6/s · 46%"))
        );
        stage.open();
        assert_eq!(
            text(&stage, Some(359.2)),
            (Mark::Busy, String::from("1,186 so far · 359/s"))
        );
        let download = Stage::new(
            Spec {
                name: "download",
                unit: Unit::Bytes,
                did: "",
                waits: "waiting",
            },
            None,
        );
        download.begin(70_673_203);
        download.reach(32_505_856);
        assert_eq!(
            text(&download, Some(8_493_466.0)),
            (
                Mark::Busy,
                String::from("31.0 of 67.4 MiB · 8.1 MiB/s · 45%")
            )
        );
        download.reach(70_673_203);
        download.finish();
        timed(&download, now, Duration::ZERO, Duration::from_secs(72));
        assert_eq!(
            text(&download, None),
            (Mark::Done, String::from("67.4 MiB in 1:12"))
        );
        let kept = Stage::new(SHADERS, None);
        kept.kept(26_503);
        assert_eq!(
            text(&kept, None),
            (Mark::Done, String::from("26,503 kept from an earlier warm"))
        );
        let short = Stage::new(SHADERS, None);
        short.begin(25_889);
        short.reach(25_571);
        short.short("318 refused");
        timed(&short, now, Duration::ZERO, Duration::from_secs(132));
        assert_eq!(
            text(&short, None),
            (
                Mark::Warning,
                String::from("25,571 translated in 2:12 · 318 refused")
            )
        );
        let failed = Stage::new(PIPELINES, None);
        failed.begin(28_164);
        failed.fail();
        timed(&failed, now, Duration::ZERO, Duration::from_millis(2_400));
        assert_eq!(
            text(&failed, None),
            (
                Mark::Failed,
                String::from("0 of 28,164 built · stopped after 2.4 s")
            )
        );
    }

    /// The last frame keeps the stages with the ending's rows in place of
    /// the lines and the time taken in the footer; the ending's rows and
    /// footer come back as lines for standard output.
    #[test]
    fn ends_with_rows() {
        let shared = warm_sample(Instant::now());
        let ending = Ending::new(vec![Row::status(
            Mark::Done,
            "ready",
            vec![plain("2,526 of 2,526 ready for this game, driver and card")],
        )])
        .hint("the next warm builds only what is new");
        let frame = shared.sheet(ending.clone(), shared.began + Duration::from_secs(310));
        let lines = frame.framed(81, &PLAIN);
        assert!(lines.contains(&String::from(
            "│ √ ready       2,526 of 2,526 ready for this game, driver and card            │"
        )));
        assert!(!lines.iter().any(|line| line.contains("workers")));
        assert_eq!(
            lines[lines.len() - 4],
            "│ 5:10 taken                             the next warm builds only what is new │"
        );
        let (progress, _) = told(&[PIPELINES], Glyphs::Rounded);
        progress.warn(2);
        assert_eq!(
            progress.end(ending),
            vec![
                String::from("√ ready       2,526 of 2,526 ready for this game, driver and card"),
                String::from("0:00 taken · 2 warnings  the next warm builds only what is new"),
            ]
        );
    }

    /// Work that stops while a stage runs marks the stage failed, with how
    /// far it got, whether it is dropped or ended with the error's row, and
    /// the title's words take the failed tone.
    #[test]
    fn early_error_marks_the_stage() {
        let (progress, captured) = told(&[SHADERS, PIPELINES], Glyphs::Rounded);
        progress.stage(1).begin(28_164);
        drop(progress);
        let lines = captured.lines();
        let last = lines.last().unwrap();
        assert!(
            last.starts_with("× pipelines   0 of 28,164 built · stopped after "),
            "{last}"
        );
        let (progress, captured) = told(&[PIPELINES], Glyphs::Rounded);
        progress.stage(0).begin(10);
        progress.error(1);
        let ending = progress.end(Ending::new(Vec::new()).block(vec![Row::status(
            Mark::Failed,
            "stopped",
            vec![plain("the game's image did not answer")],
        )]));
        let lines = captured.lines();
        let last = lines.last().unwrap();
        assert!(
            last.starts_with("× pipelines   0 of 10 built · stopped after "),
            "{last}"
        );
        assert_eq!(ending[0], "× stopped     the game's image did not answer");
        assert_eq!(ending[1], "0:00 taken · 1 error");
        let shared = warm_sample(Instant::now());
        shared.stages[2].fail();
        assert!(
            drawn(&shared, 81, 40, &COLOURED)[1].contains("\x1b[31mwarming pipelines"),
            "the title's words fail with the stage"
        );
    }

    /// Without a console the work is told in lines through the writer: the
    /// title, the header, each tenth of the way when asked and each stage
    /// as it ends; no colour, no frame, and in the ASCII set ASCII alone.
    #[test]
    fn plain_lines() {
        let captured = Captured::default();
        let progress = Progress::start_into(
            "warming pipelines",
            "1.0.2.1 · Xbox Series X",
            vec![(
                "graphics",
                vec![plain("NVIDIA GeForce RTX 5070 Laptop GPU")],
            )],
            &[SHADERS, PIPELINES],
            2,
            Surface::Lines {
                glyphs: Glyphs::Rounded,
            },
            Box::new(captured.clone()),
        );
        progress.stage(0).kept(26_503);
        let pipelines = progress.stage(1);
        pipelines.tell_tenths();
        pipelines.begin(28_164);
        pipelines.advance(2_817);
        pipelines.advance(2_816);
        pipelines.finish();
        let _ = progress.finish();
        let lines = captured.lines();
        assert_eq!(
            lines[..5],
            [
                format!("{BRAND} · warming pipelines · 1.0.2.1 · Xbox Series X"),
                String::from("graphics  NVIDIA GeForce RTX 5070 Laptop GPU"),
                String::from("√ shaders     26,503 kept from an earlier warm"),
                String::from("● pipelines   10% · 2,817 of 28,164 built"),
                String::from("● pipelines   20% · 5,633 of 28,164 built"),
            ]
        );
        assert!(
            lines[5].starts_with("√ pipelines   5,633 built"),
            "{}",
            lines[5]
        );
        assert_eq!(lines.len(), 6);
        for line in &lines {
            assert!(!line.contains('\x1b') && !line.contains('│'), "{line}");
        }
        let (progress, ascii) = told(&[SHADERS], Glyphs::Ascii);
        progress.stage(0).kept(1);
        drop(progress);
        assert!(ascii.lines().iter().all(|line| line.is_ascii()));
    }

    /// Work started silent is drawn nowhere and told in no lines; its
    /// watch sees each stage: waiting, kept, under way with how far it got,
    /// and done.
    #[test]
    fn watch_sees_the_stages() {
        let (progress, watch) = Progress::silent(
            "warming pipelines",
            "",
            Vec::new(),
            &[SHADERS, PIPELINES],
            2,
        );
        let marks = |watch: &Watch| -> Vec<Mark> {
            watch.snapshot().iter().map(|glance| glance.mark).collect()
        };
        assert_eq!(marks(&watch), [Mark::Waiting, Mark::Waiting]);
        progress.stage(0).kept(26_503);
        let pipelines = progress.stage(1);
        pipelines.begin(2_526);
        pipelines.reach(1_186);
        let glances = watch.snapshot();
        assert_eq!(
            glances[0],
            Glance {
                name: "shaders",
                unit: Unit::Items,
                mark: Mark::Done,
                done: 26_503,
                total: 26_503,
                rate: None,
            }
        );
        assert_eq!(
            (
                glances[1].name,
                glances[1].mark,
                glances[1].done,
                glances[1].total
            ),
            ("pipelines", Mark::Busy, 1_186, 2_526)
        );
        pipelines.finish();
        assert_eq!(marks(&watch), [Mark::Done, Mark::Done]);
        assert_eq!(progress.end(Ending::new(Vec::new())), ["0:00 taken"]);
    }

    /// The panel draws only glyphs of the rounded set, and of the square
    /// set once drawn in it; so does its source.
    #[test]
    fn draws_only_glyphs_of_its_sets() {
        assert_eq!(
            stray_glyphs(include_str!("progress.rs")),
            Vec::<char>::new()
        );
        let shared = warm_sample(Instant::now());
        shared.stages[2].open();
        for tick in 0..4 {
            let view = View {
                columns: 81,
                rows: 40,
                palette: &PLAIN,
                tick,
            };
            for line in render(&shared, &view, &RATES, Instant::now()) {
                assert_eq!(stray_glyphs(&line), Vec::<char>::new(), "{line}");
                let square = Glyphs::Square.draw(&line);
                assert!(square.chars().all(square_glyph), "{square}");
            }
        }
    }

    /// A live panel's lines cut what does not fit and leave a detail out
    /// whole, keeping the frame's width.
    #[test]
    fn lines_fit() {
        let shared = warm_sample(Instant::now());
        shared.lines[0].put(Row::item(Mark::Busy, "nvngx_dlss.dll", "21.9 of 56.2 MiB"));
        shared.lines[1].set(vec![(Tone::Accent, FILLED.repeat(200))]);
        for palette in [&COLOURED, &PLAIN] {
            for line in drawn(&shared, 81, 40, palette) {
                assert_eq!(visible_width(&line), 80, "{line}");
            }
        }
        let lines = drawn(&shared, 81, 40, &PLAIN);
        assert_eq!(
            lines[9],
            "│ ● nvngx_dlss.dll                                            21.9 of 56.2 MiB │"
        );
        assert!(lines[10].ends_with("… │"), "{}", lines[10]);
    }
}
