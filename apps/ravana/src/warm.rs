//! `ravana warm`: the game's pipelines built on this PC ahead of play, so
//! that the game finds them in the graphics driver's cache instead of
//! waiting for them. Only those earlier play drew with or waited for are
//! built unless every one is asked for: a few thousand of the pack's tens of
//! thousands and the many more the game derives. Those waited for come first,
//! then those drawn with in the most runs, so a warm cut short has built what
//! matters. The driver keeps what it builds by program and card,
//! so the builds run in processes started as the prepared game image: each
//! builds a run of the records of the game's pipeline pack, one after
//! another, and tells of each on its output. A process that crashes or
//! stops answering costs only the record it was at, which is set aside
//! until the translator, the driver, the card or the game changes. For the
//! new runtime the records are those of the book of created pipelines it
//! keeps in its pipelines folder, in the book's order, and those its draws
//! asked for in earlier runs come first; its translations are made first
//! the same way, and its processes build from the book.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt::Write as _;
use std::fs::{File, OpenOptions};
use std::io::{BufRead as _, BufReader, IsTerminal as _, Read as _, Write as _};
use std::os::windows::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use ravana_core::Config;
use ravana_core::panel::{Mark, Piece, Surface};
use ravana_core::progress::{self, Ending, Line, Progress, Spec, Stage, Tone, Unit, Watch};
use ravana_core::sheet::{Row, Sheet};
use ravana_core::switches::{Flag, Rule};
use ravana_d3d::probe::DriverVersion;
use ravana_loader::Runtime;
use ravana_sys::console::Stream;

use crate::run::Prepared;
use crate::stopped::{KEY, Shown};

/// The warm, in its views' titles.
const WORDS: &str = "warming pipelines";

/// What the live panel's footer says while the warm runs.
const STOPPING: &str = "Ctrl+C here stops; the next warm goes on";

/// What the last frame's footer says of the next warm.
const NEXT: &str = "the next warm builds only what is new";

/// What a warm with nothing to build says of building again.
const AGAIN: &str = "ravana warm --again builds them all again";

/// The name of the warm's stage that translates the shaders.
pub(crate) const SHADERS: &str = "shaders";

/// The name of the warm's stage that reads the pipeline pack.
pub(crate) const PACK: &str = "pack";

/// The name of the warm's stage that builds the pipelines.
pub(crate) const PIPELINES: &str = "pipelines";

/// The warm's stages, as its live panel shows them: the shaders
/// translated, the pack read and the pipelines built.
const STAGES: [Spec; 3] = [
    Spec {
        name: SHADERS,
        unit: Unit::Items,
        did: "translated",
        waits: "waiting",
    },
    Spec {
        name: PACK,
        unit: Unit::Bytes,
        did: "read",
        waits: "after the shaders",
    },
    Spec {
        name: PIPELINES,
        unit: Unit::Items,
        did: "built",
        waits: "after the pack",
    },
];

/// Records a process builds before another takes its place, so that the
/// compiler's memory goes with it now and then.
const CHUNK: usize = 200;

/// How long a process may go without a word before it is taken to hang.
const HUSH: Duration = Duration::from_secs(180);

/// The longest one record may take to build before its process is taken
/// to hang, however often it says it is still building: the slowest the
/// driver has taken is a few minutes.
const LONGEST_BUILD: Duration = Duration::from_mins(20);

/// How long the first process may take to say it builds pipelines at all.
const HELLO: Duration = Duration::from_secs(60);

/// Free commit kept beside the processes, in bytes.
const COMMIT_FLOOR: u64 = 2 << 30;

/// Commit one process may take while it builds, in bytes.
const PER_PROCESS: u64 = 1 << 30;

/// Free physical memory kept beside the processes, in bytes, so the rest
/// of the PC stays responsive.
const PHYSICAL_FLOOR: u64 = 4 << 30;

/// Physical memory one process holds while it builds, in bytes: 16 of
/// them held 18 GB.
const PROCESS_RAM: u64 = 1_152 << 20;

/// The most processes building at once.
const MOST_JOBS: usize = 16;

/// How often the panel's lines are brought up to date.
const LINES_EVERY: Duration = Duration::from_millis(200);

/// Processes in a row that may end without telling of a record before the
/// warm stops.
const MOST_FRUITLESS: usize = 3;

/// How long a build may take before the workers line names it.
const SLOW: Duration = Duration::from_secs(5);

/// The file under the cache's pipelines folder that keeps how long the
/// driver took to build each slow pipeline and the memory it took, by
/// key, so that a later warm starts those first, each in a process of its
/// own once the PC has the memory free, and no process is left with
/// several of them at the end.
const SLOW_FILE: &str = "slow-pipelines.txt";

/// How long a build must take to be kept in [`SLOW_FILE`], in
/// milliseconds.
const SLOW_MS: u32 = 1000;

/// A process class below everything else the PC runs.
const IDLE_PRIORITY_CLASS: u32 = 0x40;

/// A process without a console window.
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// The game's shader archive, which holds the pipeline pack.
const ARCHIVE: &str = "shaders.rpf";

/// The new runtime's pipelines folder under the cache, which holds its
/// book of created pipelines, its play history and its pipeline library.
const BOOK_FOLDER: &str = "host-pipelines";

/// The book's file of pipelines, each a record of its length and then its
/// entry.
const BOOK_PIPELINES: &str = "known-pipelines.bin";

/// The book's file of shaders.
const BOOK_SHADERS: &str = "known-shaders.bin";

/// The new runtime's early list: the keys of the pipelines its draws asked
/// for in earlier runs, a line each.
const BOOK_EARLY: &str = "early-pipelines.txt";

/// The new runtime's list of static samplers, in the order every one of its
/// processes makes them.
const BOOK_SAMPLERS: &str = "static-samplers.txt";

/// The new runtime makes its static samplers in one order: on unless
/// `RAVANA_SAMPLER_ORDER=0`.
static SAMPLER_ORDER: Flag = Flag::new("RAVANA_SAMPLER_ORDER", Rule::OnUnlessZero);

/// Where a warm's records come from.
#[derive(Debug, Clone)]
enum Source {
    /// The pipeline pack of the game's shader archive and the pipelines the
    /// game's runs derived from it, for the runtime the game plays on by
    /// default.
    Pack {
        /// Where the pack is kept unpacked.
        pack: PathBuf,
        /// Where the game's runs keep the pipelines they derived.
        derived: PathBuf,
    },
    /// The book of created pipelines the new runtime keeps.
    Book {
        /// Its pipelines folder.
        folder: PathBuf,
    },
}

/// What a warm is asked to do.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Options {
    /// Processes building at once; by default two thirds of the
    /// processor's threads, at most [`MOST_JOBS`].
    pub(crate) jobs: Option<usize>,
    /// Builds again those built or set aside before.
    pub(crate) again: bool,
    /// Gives out at most this many records.
    pub(crate) most: Option<usize>,
    /// Gives out records for at most this long.
    pub(crate) limit: Option<Duration>,
    /// Builds every record of the pack and every derived pipeline, not only
    /// those earlier play drew with or waited for.
    pub(crate) all: bool,
    /// Builds only the pipelines earlier play waited for, as a start of the
    /// game does: the game builds the others it draws with while it plays.
    pub(crate) early: bool,
}

/// What a warm did, or found it had no need to do.
#[derive(Debug, Default, PartialEq, Eq)]
struct Outcome {
    /// Whether it had anything to build.
    started: bool,
    /// The records it took in: every record of the pack, or those earlier
    /// play asked for with those built before.
    total: u64,
    /// Those of them built or refused before.
    before: u64,
    /// Those built now.
    built: u64,
    /// Those the PC has no pipeline for, or the game makes another way,
    /// found now.
    refused: u64,
    /// Those set aside now for ending their process.
    set_aside: u64,
    /// Those of them an earlier warm set aside.
    earlier: u64,
    /// The physical memory builds took at their most, in whole MiB rounded
    /// down, sorted; a share is told as under the MiB above its value.
    memory: Vec<u32>,
}

impl Outcome {
    /// The records ready for this game, driver and card.
    const fn ready(&self) -> u64 {
        self.before + self.built + self.refused
    }

    /// The records not given out yet, which the next warm goes on with.
    const fn left(&self) -> u64 {
        self.total
            .saturating_sub(self.ready() + self.set_aside + self.earlier)
    }

    /// What it did, as rows: how many are ready, or that none were left to
    /// build, then those set aside and the memory builds took.
    fn rows(&self) -> Vec<Row> {
        let first = if self.started {
            self.ready_row()
        } else {
            self.nothing_row()
        };
        std::iter::once(first)
            .chain(self.aside_row())
            .chain(self.memory_row())
            .collect()
    }

    /// The row of a warm that ran: how many of its records are ready, and
    /// that the next warm goes on when some were not given out; or, with
    /// none taken in, that earlier play named none.
    fn ready_row(&self) -> Row {
        if self.total == 0 {
            return Row::status(
                Mark::Info,
                "ready",
                vec![
                    quiet("none named by earlier play: "),
                    plain("ravana warm --all"),
                    quiet(" builds every one"),
                ],
            );
        }
        let mark = if self.ready() >= self.total {
            Mark::Done
        } else {
            Mark::Info
        };
        let mut text = vec![
            plain(self.part()),
            quiet(" ready for this game, driver and card"),
        ];
        if self.left() > 0 {
            text.push(quiet(" · the next warm goes on"));
        }
        Row::status(mark, "ready", text)
    }

    /// The gauge of a warm that found nothing to build: how many of the
    /// pack's records are ready.
    fn nothing_row(&self) -> Row {
        let mark = if self.ready() >= self.total {
            Mark::Done
        } else {
            Mark::Info
        };
        let fraction = if self.total == 0 {
            1.0
        } else {
            share(self.ready(), self.total)
        };
        Row::gauge(
            mark,
            "pipelines",
            fraction,
            vec![plain(self.part()), quiet(" ready · none to build")],
        )
    }

    /// The ready records of all it took in: 2,526 of 2,526.
    fn part(&self) -> String {
        progress::part(Unit::Items, self.ready(), self.total)
    }

    /// The row of the records set aside, now or by an earlier warm, when
    /// there are any.
    fn aside_row(&self) -> Option<Row> {
        let count = |count: u64| plain(progress::grouped(count));
        let text = match (self.set_aside, self.earlier) {
            (0, 0) => return None,
            (now, 0) => vec![count(now), quiet(" failed in this warm")],
            (0, earlier) => vec![count(earlier), quiet(" failed in an earlier warm")],
            (now, earlier) => vec![
                count(now),
                quiet(" failed in this warm and "),
                count(earlier),
                quiet(" in an earlier one"),
            ],
        };
        Some(Row::status(Mark::Warning, "set aside", text))
    }

    /// The row of the memory builds took, when any was measured: under
    /// what half and 99 in 100 of them stayed, and the most.
    fn memory_row(&self) -> Option<Row> {
        let &most = self.memory.last()?;
        let under = |share: usize| {
            let mib = self.memory[(self.memory.len() - 1) * share / 100];
            plain(progress::bytes((u64::from(mib) + 1) << 20))
        };
        Some(Row::status(
            Mark::Info,
            "memory",
            vec![
                quiet("half under "),
                under(50),
                quiet(" · 99 in 100 under "),
                under(99),
                quiet(" · most "),
                plain(progress::bytes(u64::from(most) << 20)),
            ],
        ))
    }
}

/// `part` over `whole`, at most one.
#[expect(
    clippy::cast_precision_loss,
    reason = "counts are far below 2^52, the bar is coarse"
)]
fn share(part: u64, whole: u64) -> f64 {
    (part as f64 / whole as f64).min(1.0)
}

/// `text`, plain.
fn plain(text: impl Into<String>) -> Piece {
    (Tone::Plain, text.into())
}

/// `text`, quiet.
fn quiet(text: impl Into<String>) -> Piece {
    (Tone::Quiet, text.into())
}

/// The graphics card the pipelines are built on, as Windows names it.
#[derive(Debug, Clone)]
struct Card {
    /// Its name.
    name: String,
    /// Its driver's version, when Windows gives one.
    driver: Option<DriverVersion>,
}

impl Card {
    /// The card Ravana runs the game on.
    fn preferred() -> Self {
        let (name, driver) = ravana_d3d::probe::preferred_adapter()
            .unwrap_or_else(|_| (String::from("no graphics card"), None));
        Self { name, driver }
    }
}

/// What a warm's views show above its work: the game's build and the
/// console on the title's right, and the card and its driver in words.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Face {
    /// The build and the console.
    context: String,
    /// The card and its driver.
    card: String,
}

impl Face {
    /// The face of a warm of `game`, imitating the console `config` names,
    /// on `card`.
    fn of(config: &Config, game: &Prepared, card: &Card) -> Self {
        Self {
            context: format!(
                "{} · {}",
                crate::words::build(&game.build),
                config.console.name()
            ),
            card: crate::words::card(&card.name, card.driver),
        }
    }

    /// The header's rows: the card and its driver.
    fn header(&self) -> Vec<(&'static str, Vec<Piece>)> {
        vec![("graphics", crate::words::facts(&self.card))]
    }
}

/// What a warm came to.
#[derive(Debug)]
enum Warmed {
    /// Nothing was left to build: what it found, and its face.
    Nothing(Outcome, Face),
    /// The work was done: what it did, and its ending as lines for
    /// standard output.
    Done(Outcome, Vec<String>),
}

impl Warmed {
    /// What it found or did.
    const fn outcome(&self) -> &Outcome {
        match self {
            Self::Nothing(outcome, _) | Self::Done(outcome, _) => outcome,
        }
    }
}

/// The sheet of a warm that found nothing to build, as `outcome` says,
/// under `face`.
fn nothing_sheet(outcome: &Outcome, face: &Face) -> Sheet {
    face.header()
        .into_iter()
        .fold(
            Sheet::new(WORDS).context(&face.context),
            |sheet, (label, value)| sheet.label(label, value),
        )
        .block(outcome.rows())
        .footer(vec![plain("nothing to build")], AGAIN)
}

/// `ravana warm`: builds the pipelines not yet built for the game on this
/// PC, with a live panel unless `plain` asks for lines, whose last frame
/// says what it did; the rows of that go to standard output unless the
/// frame shows them there already. News of the cache is a row before it; a
/// warm with nothing to build prints a sheet on standard output instead.
/// The frame of a warm stopped by an error says that a key closes the
/// window when Ravana has its console to itself, `alone`.
///
/// # Errors
///
/// Returns an error when the game cannot be prepared, its pack cannot be
/// read, or its image cannot build pipelines; one the panel showed as
/// [`Shown`].
pub(crate) fn command(
    config: &Config,
    options: Options,
    plain: bool,
    alone: bool,
) -> Result<ExitCode> {
    let game = crate::run::prepare_game(config)?;
    if let Some((mark, text)) = game.renewed.row() {
        crate::terminal::note(mark, &text, plain);
    }
    let surface = crate::terminal::live(plain);
    match warm(config, &game, options, Shows::Panel { surface, alone })? {
        Warmed::Nothing(outcome, face) => {
            crate::terminal::print(&nothing_sheet(&outcome, &face), Stream::Output, plain)?;
        }
        Warmed::Done(_, lines) => crate::terminal::result(&lines, &surface, plain)?,
    }
    Ok(ExitCode::SUCCESS)
}

/// What a warm before play did, for the run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Ahead {
    /// So many of the pipelines it took in are ready.
    Ready {
        /// Those ready.
        ready: u64,
        /// Those it took in.
        total: u64,
    },
    /// The warm could not go on, for this reason.
    Failed(String),
}

impl Ahead {
    /// What a warm that came to `warmed` did.
    const fn of(warmed: &Warmed) -> Self {
        let outcome = warmed.outcome();
        Self::Ready {
            ready: outcome.ready(),
            total: outcome.total,
        }
    }
}

/// Where a warm shows its work.
enum Shows<'a> {
    /// On a live panel on `surface`, or told in lines when it is not a
    /// console; a failure's hint says that a key closes the window when
    /// `alone`.
    Panel {
        /// The panel's surface.
        surface: Surface,
        /// Whether Ravana has its console to itself.
        alone: bool,
    },
    /// On no view of its own: what its stages do is handed to the
    /// function as a [`Watch`], for the run's panel to show.
    Watched(Box<dyn FnOnce(Watch) + 'a>),
}

/// Before `ravana run` starts the game on its live panel: builds the
/// pipelines not yet built for it, drawing nothing itself; what its stages
/// do goes to `watch` as a [`Watch`], for the panel to show. What the warm
/// did; the game starts whatever it did.
pub(crate) fn before_play<'a>(
    config: &Config,
    game: &Prepared,
    watch: impl FnOnce(Watch) + 'a,
) -> Ahead {
    let early = Options {
        early: true,
        ..Options::default()
    };
    match warm(config, game, early, Shows::Watched(Box::new(watch))) {
        Ok(warmed) => Ahead::of(&warmed),
        Err(error) => Ahead::Failed(format!("{error:#}")),
    }
}

/// Before `ravana run` without its panel starts the game: builds the
/// pipelines not yet built for it, on a console only, told in lines on
/// standard error that end with the rows of what it did. What the warm
/// did, when it ran; the game starts whatever it did.
pub(crate) fn before_play_in_lines(config: &Config, game: &Prepared) -> Option<Ahead> {
    if !std::io::stderr().is_terminal() {
        return None;
    }
    let early = Options {
        early: true,
        ..Options::default()
    };
    let surface = crate::terminal::live(true);
    let alone = false;
    Some(
        match warm(config, game, early, Shows::Panel { surface, alone }) {
            Ok(warmed) => {
                if let Warmed::Done(_, lines) = &warmed {
                    for line in lines {
                        eprintln!("{}", surface.glyphs().draw(line));
                    }
                }
                Ahead::of(&warmed)
            }
            Err(error) => Ahead::Failed(format!("{error:#}")),
        },
    )
}

/// What one worker is doing, for the workers line.
#[derive(Debug, Clone, Copy)]
enum Slot {
    /// Nothing: done, or not begun.
    Idle,
    /// Waiting for free memory to start a process.
    Memory,
    /// Starting a process.
    Starting,
    /// Building `record` since `since`.
    Building {
        /// The record.
        record: usize,
        /// When it began.
        since: Instant,
    },
}

/// What the workers share.
struct Shared<'a> {
    /// The game.
    game: &'a Prepared,
    /// Ravana's configuration.
    config: &'a Config,
    /// Where the records come from.
    source: &'a Source,
    /// Runs of records not yet given to a process, in the order to build
    /// them.
    queue: Mutex<VecDeque<Vec<usize>>>,
    /// What each worker is doing.
    slots: Mutex<Vec<Slot>>,
    /// Processes running.
    running: AtomicUsize,
    /// Records built.
    built: AtomicU64,
    /// Records refused.
    refused: AtomicU64,
    /// Records set aside.
    set_aside: AtomicU64,
    /// Records not yet told of.
    left: AtomicU64,
    /// The physical memory each build took at its most, in MiB.
    memory: Mutex<Vec<u32>>,
    /// What the records are built for, which their marks start with.
    fingerprint: String,
    /// The marks of records told of.
    marks: Mutex<File>,
    /// The marks of records set aside.
    bad: Mutex<File>,
    /// The build times of slow records, by key.
    slow: Mutex<File>,
    /// Every record's key, once the first process told them.
    keys: OnceLock<Vec<Option<String>>>,
    /// The memory earlier warms saw slow records take to build, in bytes,
    /// by record.
    heavy: OnceLock<HashMap<usize, u64>>,
    /// The memory the processes building those now are counted to take
    /// beyond an ordinary one's, in bytes.
    reserved: AtomicU64,
    /// The panel's stage of records.
    stage: Arc<Stage>,
    /// The panel, which counts the records refused and set aside as
    /// warnings.
    panel: &'a Progress,
    /// Ends the processes with this one.
    group: ravana_sys::process::Group,
    /// Processes in a row that ended without telling of a record.
    fruitless: AtomicUsize,
    /// Why the warm stopped, when a worker could not go on.
    failed: Mutex<Option<String>>,
    /// Records given out so far.
    handed: AtomicUsize,
    /// The most records to give out.
    most: usize,
    /// When to stop giving out records.
    until: Option<Instant>,
}

impl Shared<'_> {
    /// Sets what worker `index` is doing.
    fn slot(&self, index: usize, slot: Slot) {
        if let Some(entry) = lock(&self.slots).get_mut(index) {
            *entry = slot;
        }
    }

    /// The next run of records, unless a worker stopped the warm or it is
    /// over its bounds.
    fn next(&self) -> Option<Vec<usize>> {
        if lock(&self.failed).is_some() || self.until.is_some_and(|until| Instant::now() >= until) {
            return None;
        }
        let mut queue = lock(&self.queue);
        let left = self
            .most
            .saturating_sub(self.handed.load(Ordering::Acquire));
        let mut run = queue.pop_front().filter(|_| left > 0)?;
        if run.len() > left {
            queue.push_front(run.split_off(left));
        }
        self.handed.fetch_add(run.len(), Ordering::AcqRel);
        Some(run)
    }

    /// Puts `records` back first in line.
    fn put_back(&self, records: &[usize]) {
        if !records.is_empty() {
            lock(&self.queue).push_front(records.to_vec());
        }
    }

    /// Stops the warm for `why`.
    fn fail(&self, why: String) {
        lock(&self.failed).get_or_insert(why);
    }

    /// Records what became of `record`, which took `ms` milliseconds and
    /// `mib` of memory at its most; a slow build's time is kept by its key,
    /// and a refusal counts as a warning.
    fn told(&self, record: usize, ms: u32, mib: u32, outcome: &str, rest: &str) {
        lock(&self.memory).push(mib);
        let built = outcome == "built";
        if !built {
            self.panel.warn(1);
        }
        if built
            && ms >= SLOW_MS
            && let Some(key) = self
                .keys
                .get()
                .and_then(|keys| keys.get(record))
                .and_then(Option::as_deref)
        {
            let _ = writeln!(lock(&self.slow), "{key} {ms} {mib}");
        }
        let counter = if built { &self.built } else { &self.refused };
        counter.fetch_add(1, Ordering::Relaxed);
        self.left.fetch_sub(1, Ordering::Relaxed);
        self.stage.advance(1);
        let _ = writeln!(
            lock(&self.marks),
            "{} {record} {outcome} {rest}",
            self.fingerprint
        );
    }

    /// What the warm did: `shown` records on the panel, `before` of them
    /// built before and `earlier` set aside by an earlier warm.
    fn outcome(&self, shown: u64, before: u64, earlier: u64) -> Outcome {
        let mut memory = std::mem::take(&mut *lock(&self.memory));
        memory.sort_unstable();
        Outcome {
            started: true,
            total: shown,
            before,
            built: self.built.load(Ordering::Relaxed),
            refused: self.refused.load(Ordering::Relaxed),
            set_aside: self.set_aside.load(Ordering::Relaxed),
            earlier,
            memory,
        }
    }

    /// Sets `record` aside for `why`, counting it as a warning.
    fn set_aside(&self, record: usize, why: &str) {
        self.set_aside.fetch_add(1, Ordering::Relaxed);
        self.left.fetch_sub(1, Ordering::Relaxed);
        self.stage.advance(1);
        self.panel.warn(1);
        let _ = writeln!(lock(&self.bad), "{} {record} {why}", self.fingerprint);
    }

    /// What the panel's lines tell of the workers now.
    fn tally(&self) -> Tally {
        Tally {
            built: self.built.load(Ordering::Relaxed),
            queued: self.left.load(Ordering::Relaxed),
            refused: self.refused.load(Ordering::Relaxed),
            set_aside: self.set_aside.load(Ordering::Relaxed),
            slots: lock(&self.slots).clone(),
        }
    }
}

/// What the panel's lines tell of the workers: the records built, queued,
/// refused and set aside so far, and what each worker is doing.
#[derive(Debug, Clone, Default)]
struct Tally {
    /// Records built.
    built: u64,
    /// Records not yet told of.
    queued: u64,
    /// Records refused.
    refused: u64,
    /// Records set aside.
    set_aside: u64,
    /// What each worker is doing.
    slots: Vec<Slot>,
}

impl Tally {
    /// Nothing done yet, by `jobs` workers none of which has begun.
    fn idle(jobs: usize) -> Self {
        Self {
            slots: vec![Slot::Idle; jobs],
            ..Self::default()
        }
    }
}

/// Locks `mutex`, whatever a panicking holder left.
fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Builds the pipelines not yet built for `game` on this PC, where `shows`
/// says: on a live panel when its surface is a console, else told in lines,
/// or watched by the run's panel. A panel is left with the rows of what the
/// warm did, or with the error that stopped it, whose hint says that a key
/// closes the window when Ravana has its console to itself. A warm with
/// nothing to build starts no panel.
///
/// # Errors
///
/// Returns an error when the pack cannot be read or written, or the image
/// cannot build pipelines; one a panel on a console showed as [`Shown`].
fn warm(config: &Config, game: &Prepared, options: Options, shows: Shows<'_>) -> Result<Warmed> {
    let archive = game.game_dir.join(ARCHIVE);
    let card = Card::preferred();
    let face = Face::of(config, game, &card);
    let (source, fingerprint, folder) = if crate::run::runtime() == Runtime::Fresh {
        let folder = config.cache_dir().join(BOOK_FOLDER);
        let gpu = ravana_d3d::Gpu::new().ok();
        let translator = crate::translation::fingerprint_on(gpu.as_ref());
        let source = book_source(&folder, SAMPLER_ORDER.on());
        let fingerprint = fingerprint(game, &translator, &source, &card);
        (
            Source::Book {
                folder: folder.clone(),
            },
            fingerprint,
            folder,
        )
    } else {
        let pack = pack_path(config, &archive)?;
        let derived = derived_path(config, &pack);
        let name = pack
            .file_name()
            .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
        let fingerprint = fingerprint(game, &ravana_shader::fingerprint(), &name, &card);
        let folder = config.cache_dir().join("pipelines");
        (Source::Pack { pack, derived }, fingerprint, folder)
    };
    config.create_dir(&folder)?;
    let (marks, (done, bad)) = marks_of(&folder, &fingerprint, options.again);
    let (known, played) = counts(&source);
    if let Some(records) = known {
        let total = records + played;
        if (0..total).all(|record| done.contains(&record) || bad.contains(&record)) {
            let outcome = Outcome {
                total: total as u64,
                before: (0..total).filter(|record| done.contains(record)).count() as u64,
                earlier: (0..total)
                    .filter(|record| !done.contains(record) && bad.contains(record))
                    .count() as u64,
                ..Outcome::default()
            };
            return Ok(Warmed::Nothing(outcome, face));
        }
    }
    let (console, alone) = match &shows {
        Shows::Panel { surface, alone } => (matches!(surface, Surface::Console { .. }), *alone),
        Shows::Watched(_) => (false, false),
    };
    let progress = match shows {
        Shows::Panel { surface, .. } => {
            Progress::start(WORDS, &face.context, face.header(), &STAGES, 2, surface)
        }
        Shows::Watched(hand) => {
            let (progress, watch) =
                Progress::silent(WORDS, &face.context, face.header(), &STAGES, 2);
            hand(watch);
            progress
        }
    };
    progress.hint(STOPPING);
    let jobs = jobs(options.jobs);
    let lines = [progress.line(0), progress.line(1)];
    show(&Tally::idle(jobs), &lines);
    let work = Work {
        config,
        game,
        archive,
        source,
        played,
        fingerprint,
        folder,
        marks,
        done,
        bad,
        known: known.is_some(),
        jobs,
        options,
    };
    match work.build(&progress, &lines) {
        Ok(outcome) => {
            let lines = progress.end(Ending::new(outcome.rows()).hint(NEXT));
            Ok(Warmed::Done(outcome, lines))
        }
        Err(error) => {
            progress.error(1);
            let stopped = Ending::new(Vec::new())
                .block(vec![crate::stopped::row(&format!("{error:#}"))])
                .hint(if alone { KEY } else { "" });
            let _ = progress.end(stopped);
            Err(if console {
                anyhow::Error::new(Shown(error))
            } else {
                error
            })
        }
    }
}

/// A warm under way: the game and Ravana's configuration, the archive,
/// where its records come from, what the marks of built records hold for
/// and where they are kept, the records built or set aside before, and what
/// was asked.
struct Work<'a> {
    /// Ravana's configuration.
    config: &'a Config,
    /// The game.
    game: &'a Prepared,
    /// The game's shader archive.
    archive: PathBuf,
    /// Where the records come from.
    source: Source,
    /// How many pipelines the game's runs derived, which follow the pack's.
    played: usize,
    /// What the records are built for, which their marks start with.
    fingerprint: String,
    /// The cache's pipelines folder.
    folder: PathBuf,
    /// The files the marks of built and set-aside records go in.
    marks: (PathBuf, PathBuf),
    /// The records built before.
    done: HashSet<usize>,
    /// The records set aside before.
    bad: HashSet<usize>,
    /// Whether the records were counted already: the pack unpacked, or the
    /// book there.
    known: bool,
    /// Processes building at once.
    jobs: usize,
    /// What was asked.
    options: Options,
}

impl Work<'_> {
    /// Translates the shaders, unpacks the pack or reads the book, and
    /// builds the records on `progress`, keeping its `lines` up to date
    /// while the workers build; what it did.
    ///
    /// # Errors
    ///
    /// Returns an error when the archive, the pack or the book cannot be
    /// read or written, or the image cannot build pipelines.
    fn build(&self, progress: &Progress, lines: &[Arc<Line>; 2]) -> Result<Outcome> {
        let records = match &self.source {
            Source::Pack { pack, .. } => {
                crate::shaders::keep_all(
                    &self.archive,
                    &self.config.cache_dir(),
                    &progress.stage(0),
                )?;
                ready_pack(&self.archive, pack, self.known, &progress.stage(1))?;
                let header = read_header(pack)?;
                let (graphics, compute) = ravana_shader::pack::record_counts(&header)
                    .with_context(|| format!("reading {}", pack.display()))?;
                graphics + compute
            }
            Source::Book { folder } => {
                crate::shaders::keep_all_fresh(
                    &self.archive,
                    &self.config.cache_dir(),
                    &progress.stage(0),
                )?;
                progress.stage(1).kept(book_bytes(folder));
                book_records(&folder.join(BOOK_PIPELINES)).unwrap_or(0)
            }
        };
        let total = records + self.played;
        let pending: Vec<usize> = (0..total)
            .filter(|record| !self.done.contains(record) && !self.bad.contains(record))
            .collect();
        let before = (0..total)
            .filter(|record| self.done.contains(record))
            .count() as u64;
        let earlier = if self.options.all {
            (0..total)
                .filter(|record| !self.done.contains(record) && self.bad.contains(record))
                .count() as u64
        } else {
            0
        };
        let stage = progress.stage(2);
        stage.tell_tenths();
        stage.begin(total as u64);
        stage.reach((total - pending.len()) as u64);
        let (marks, bad) = &self.marks;
        let shared = Shared {
            game: self.game,
            config: self.config,
            source: &self.source,
            queue: Mutex::new(VecDeque::new()),
            slots: Mutex::new(vec![Slot::Idle; self.jobs]),
            running: AtomicUsize::new(0),
            built: AtomicU64::new(0),
            refused: AtomicU64::new(0),
            set_aside: AtomicU64::new(0),
            left: AtomicU64::new(pending.len() as u64),
            memory: Mutex::new(Vec::new()),
            fingerprint: self.fingerprint.clone(),
            marks: Mutex::new(append(marks, self.options.again)?),
            bad: Mutex::new(append(bad, self.options.again)?),
            slow: Mutex::new(append(&self.folder.join(SLOW_FILE), false)?),
            keys: OnceLock::new(),
            heavy: OnceLock::new(),
            reserved: AtomicU64::new(0),
            stage: Arc::clone(&stage),
            panel: progress,
            group: ravana_sys::process::Group::new().context("grouping the build processes")?,
            fruitless: AtomicUsize::new(0),
            failed: Mutex::new(None),
            handed: AtomicUsize::new(0),
            most: self.options.most.unwrap_or(usize::MAX),
            until: self.options.limit.map(|limit| Instant::now() + limit),
        };
        let keys = greet(&shared, records)?;
        let shown = line_up(
            &shared,
            pending,
            (&keys, records),
            (before, total),
            self.options,
        );
        run_workers(&shared, lines, self.jobs);
        if let Some(why) = lock(&shared.failed).take() {
            bail!(why);
        }
        let outcome = shared.outcome(shown, before, earlier);
        stage.reach(outcome.built);
        if outcome.set_aside > 0 {
            stage.short(&format!(
                "{} set aside",
                progress::grouped(outcome.set_aside)
            ));
        } else {
            stage.finish();
        }
        Ok(outcome)
    }
}

/// Puts `pending` in the queue of `shared` in the order earlier play and
/// earlier warms say, the slow ones each in a run of its own; the pack's
/// `pack` records have the keys in `keys`. The count the panel shows, as
/// [`scope`] gives it, `before` of `total` built before.
fn line_up(
    shared: &Shared<'_>,
    pending: Vec<usize>,
    (keys, pack): (&[Option<String>], usize),
    (before, total): (u64, usize),
    options: Options,
) -> u64 {
    let earlier = match shared.source {
        Source::Pack { derived, .. } => Order::read(shared.config, derived),
        Source::Book { folder } => Order::read_book(folder),
    };
    let _ = shared.keys.set(earlier.every_key(keys));
    let (mut order, waited, asked) = earlier.sorted(pending, keys, pack);
    let asked = if options.early { waited } else { asked };
    let shown = scope(&mut order, asked, (before, total), options.all, shared);
    let slow = earlier.slow_records(&order[..asked.min(order.len())], keys, pack);
    *lock(&shared.queue) = runs(&order, asked, &slow.keys().copied().collect());
    let _ = shared.heavy.set(slow);
    shown
}

/// The count the panel shows: every record when `all` is asked, `total`
/// of them; otherwise `order` cut to its first `asked` records, those
/// earlier play drew with or waited for, with the panel's stage and the
/// count left told what that leaves, `before` of them built before.
fn scope(
    order: &mut Vec<usize>,
    asked: usize,
    (before, total): (u64, usize),
    all: bool,
    shared: &Shared<'_>,
) -> u64 {
    if all {
        return total as u64;
    }
    order.truncate(asked);
    shared.stage.begin(before + asked as u64);
    shared.stage.reach(before);
    shared.left.store(asked as u64, Ordering::Relaxed);
    before + asked as u64
}

/// Shows on `stage` the pack of the archive at `archive` kept at `pack`:
/// unpacked now unless it is `kept` already, when its size is what an
/// earlier warm kept.
///
/// # Errors
///
/// Returns an error when it cannot be unpacked.
fn ready_pack(archive: &Path, pack: &Path, kept: bool, stage: &Stage) -> Result<()> {
    if !kept {
        return unpack(archive, pack, stage);
    }
    stage.kept(std::fs::metadata(pack).map_or(0, |meta| meta.len()));
    Ok(())
}

/// The processes building at once: `asked`, or two thirds of the
/// processor's threads, at most [`MOST_JOBS`].
fn jobs(asked: Option<usize>) -> usize {
    asked
        .unwrap_or_else(|| {
            std::thread::available_parallelism().map_or(4, |threads| threads.get() * 2 / 3)
        })
        .clamp(1, MOST_JOBS)
}

/// Runs `jobs` workers until no records are left, keeping the panel's
/// `lines` up to date meanwhile.
fn run_workers(shared: &Shared<'_>, lines: &[Arc<Line>; 2], jobs: usize) {
    let over = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let workers: Vec<_> = (0..jobs)
            .map(|index| scope.spawn(move || work(shared, index)))
            .collect();
        scope.spawn(|| {
            while !over.load(Ordering::Acquire) {
                show(&shared.tally(), lines);
                std::thread::park_timeout(LINES_EVERY);
            }
            show(&shared.tally(), lines);
        });
        for worker in workers {
            let _ = worker.join();
        }
        over.store(true, Ordering::Release);
    });
}

/// Where the pack of the archive at `archive` is kept unpacked: in Ravana's
/// cache, under the archive's size and time, so a changed archive is
/// unpacked again.
///
/// # Errors
///
/// Returns an error when the archive is missing.
fn pack_path(config: &Config, archive: &Path) -> Result<PathBuf> {
    let identity = ravana_shader::pack::derived::identity(archive)
        .with_context(|| format!("reading {}", archive.display()))?;
    Ok(config
        .cache_dir()
        .join("pipelines")
        .join(format!("pack-{identity}.bin")))
}

/// Where the game's runs write down the pipelines it derives from those of
/// the pack at `pack`: in the play history.
fn derived_path(config: &Config, pack: &Path) -> PathBuf {
    let name = pack
        .file_name()
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
    config
        .play_history_dir()
        .join(name.replacen("pack-", "derived-", 1))
}

/// Unpacks the pack of the archive at `archive` into `pack`, showing it on
/// `stage`, and removes packs of other archives.
///
/// # Errors
///
/// Returns an error when the archive cannot be read, holds no pack, or the
/// pack cannot be written.
fn unpack(archive: &Path, pack: &Path, stage: &Stage) -> Result<()> {
    let mut file = File::open(archive).with_context(|| format!("opening {}", archive.display()))?;
    let size = file
        .metadata()
        .with_context(|| format!("reading {}", archive.display()))?
        .len();
    stage.begin(size);
    let mut bytes = Vec::with_capacity(usize::try_from(size)?);
    loop {
        let read = (&mut file)
            .take(8 << 20)
            .read_to_end(&mut bytes)
            .with_context(|| format!("reading {}", archive.display()))?;
        if read == 0 {
            break;
        }
        stage.reach(bytes.len() as u64);
    }
    let unpacked = ravana_shader::pack::find(&bytes)
        .with_context(|| format!("finding the pipeline pack in {}", archive.display()))?;
    drop(bytes);
    let folder = pack.parent().context("the pack has no folder")?;
    if let Ok(entries) = std::fs::read_dir(folder) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with("pack-") && entry.path() != pack {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
    let partial = pack.with_extension("partial");
    std::fs::write(&partial, &unpacked)
        .with_context(|| format!("writing {}", partial.display()))?;
    std::fs::rename(&partial, pack).with_context(|| format!("publishing {}", pack.display()))?;
    stage.finish();
    Ok(())
}

/// The records `source` holds when they can be counted without building
/// anything: the pack's once it is unpacked, or the book's, none for a
/// book not there yet; and how many pipelines the game's runs derived from
/// the pack.
fn counts(source: &Source) -> (Option<usize>, usize) {
    match source {
        Source::Pack { pack, derived } => {
            let played = std::fs::read(derived)
                .map_or(0, |bytes| ravana_shader::pack::derived::count(&bytes));
            let known = read_header(pack)
                .ok()
                .and_then(|header| ravana_shader::pack::record_counts(&header).ok())
                .map(|(graphics, compute)| graphics + compute);
            (known, played)
        }
        Source::Book { folder } => (
            Some(book_records(&folder.join(BOOK_PIPELINES)).unwrap_or(0)),
            0,
        ),
    }
}

/// How many whole records the book's pipelines file at `path` holds,
/// counted by the lengths each starts with, up to a torn last one; none
/// when it cannot be read.
fn book_records(path: &Path) -> Option<usize> {
    let bytes = std::fs::read(path).ok()?;
    let mut at = 0_usize;
    let mut records = 0;
    while let Some(head) = bytes.get(at..at + 4) {
        let length = u32::from_le_bytes([head[0], head[1], head[2], head[3]]);
        let end = usize::try_from(length)
            .ok()
            .and_then(|length| (at + 4).checked_add(length))?;
        if end > bytes.len() {
            break;
        }
        records += 1;
        at = end;
    }
    Some(records)
}

/// Where a warm of the book in `folder` says its records come from, for
/// its fingerprint: the book and, while the new runtime makes its static
/// samplers in one order, `ordered`, their list as it stands, as a
/// pipeline the driver keeps holds its samplers' places in that order.
fn book_source(folder: &Path, ordered: bool) -> String {
    let mut source = String::from("book");
    if ordered {
        source.push_str("\nstatic samplers in one order\n");
        source.push_str(&std::fs::read_to_string(folder.join(BOOK_SAMPLERS)).unwrap_or_default());
    }
    source
}

/// The bytes the book in `folder` holds, its pipelines and its shaders.
fn book_bytes(folder: &Path) -> u64 {
    [BOOK_PIPELINES, BOOK_SHADERS]
        .iter()
        .map(|name| std::fs::metadata(folder.join(name)).map_or(0, |meta| meta.len()))
        .sum()
}

/// The first bytes of the pack at `pack`, enough for its counts.
///
/// # Errors
///
/// Returns an error when the pack cannot be read.
fn read_header(pack: &Path) -> Result<Vec<u8>> {
    let mut header = Vec::with_capacity(0x80);
    File::open(pack)
        .and_then(|file| file.take(0x80).read_to_end(&mut header))
        .with_context(|| format!("reading {}", pack.display()))?;
    Ok(header)
}

/// What the marks of records built on `card` for `game` hold for: the
/// `translator`'s fingerprint, the card and its driver, the program the
/// driver keeps them for, and where the records come from, `source`: the
/// pack's file name, or the book; as 16 hex digits.
fn fingerprint(game: &Prepared, translator: &str, source: &str, card: &Card) -> String {
    let driver = card
        .driver
        .map_or_else(String::new, |driver| driver.to_string());
    let program = game.image.to_string_lossy().to_lowercase();
    let parts = [
        translator,
        card.name.as_str(),
        driver.as_str(),
        program.as_str(),
        source,
    ];
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for byte in parts.iter().flat_map(|part| part.bytes().chain([0])) {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// The files under `folder` the marks of built and set-aside records go
/// in, and the records they name for `fingerprint`; none when `again`.
fn marks_of(
    folder: &Path,
    fingerprint: &str,
    again: bool,
) -> ((PathBuf, PathBuf), (HashSet<usize>, HashSet<usize>)) {
    let marks = folder.join("warm-done.txt");
    let bad = folder.join("warm-bad.txt");
    let found = if again {
        (HashSet::new(), HashSet::new())
    } else {
        (
            records_in(&marks, fingerprint),
            records_in(&bad, fingerprint),
        )
    };
    ((marks, bad), found)
}

/// The records a marks file at `path` names for `fingerprint`: each line
/// is the fingerprint it was built for, then the record.
fn records_in(path: &Path, fingerprint: &str) -> HashSet<usize> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            (words.next()? == fingerprint).then_some(())?;
            words.next()?.parse().ok()
        })
        .collect()
}

/// The marks file at `path` opened to add to, emptied first when `fresh`.
///
/// # Errors
///
/// Returns an error when it cannot be opened.
fn append(path: &Path, fresh: bool) -> Result<File> {
    let mut options = OpenOptions::new();
    options.create(true);
    if fresh {
        options.write(true).truncate(true);
    } else {
        options.append(true);
    }
    options
        .open(path)
        .with_context(|| format!("opening {}", path.display()))
}

/// Records a process builds of those earlier play asked for, so they
/// spread over every process.
const FIRST_CHUNK: usize = 8;

/// `records`, in order, as runs of at most [`CHUNK`], the first `asked`
/// ones in runs of [`FIRST_CHUNK`] but for those in `slow`, which run
/// alone.
fn runs(records: &[usize], asked: usize, slow: &HashSet<usize>) -> VecDeque<Vec<usize>> {
    let (first, rest) = records.split_at(asked.min(records.len()));
    let mut runs = VecDeque::new();
    let mut run = Vec::with_capacity(FIRST_CHUNK);
    for &record in first {
        if slow.contains(&record) {
            runs.push_back(vec![record]);
            continue;
        }
        run.push(record);
        if run.len() == FIRST_CHUNK {
            runs.push_back(std::mem::replace(&mut run, Vec::with_capacity(FIRST_CHUNK)));
        }
    }
    if !run.is_empty() {
        runs.push_back(run);
    }
    runs.extend(rest.chunks(CHUNK).map(<[usize]>::to_vec));
    runs
}

/// What earlier play said of the pipelines: the keys of those draws waited
/// for, and in how many runs a draw drew with each, from the lists the
/// game's runs keep; the keys of the pipelines it derived; and how long
/// earlier warms took to build the slow ones.
#[derive(Debug, Default)]
struct Order {
    /// Keys draws waited for, in hex.
    waited: HashSet<String>,
    /// Runs that drew with each key, by key in hex.
    used: HashMap<String, u32>,
    /// The keys of the derived pipelines, in hex, in the file's order.
    derived: Vec<String>,
    /// The longest an earlier warm took to build each slow pipeline, in
    /// milliseconds, and the most memory it took, in MiB, by key in hex.
    slow: HashMap<String, (u32, u32)>,
}

impl Order {
    /// What the game's runs kept in the play history, the slow builds
    /// earlier warms kept in Ravana's cache, and the derivations in the
    /// file at `derived`.
    fn read(config: &Config, derived: &Path) -> Self {
        let folder = config.cache_dir().join("pipelines");
        let history = config.play_history_dir();
        let lines = |file: &str| std::fs::read_to_string(folder.join(file)).unwrap_or_default();
        let played = |file: &str| std::fs::read_to_string(history.join(file)).unwrap_or_default();
        let waited = played("early-pipelines.txt")
            .lines()
            .map(|line| line.trim().to_owned())
            .collect();
        let mut used: HashMap<String, u32> = HashMap::new();
        for line in played("used.txt").lines() {
            *used.entry(line.trim().to_owned()).or_default() += 1;
        }
        let derived = std::fs::read(derived)
            .map_or_else(
                |_| Vec::new(),
                |bytes| ravana_shader::pack::derived::decode(&bytes).0,
            )
            .iter()
            .map(|derivation| hex(&derivation.key))
            .collect();
        Self {
            waited,
            used,
            derived,
            slow: slow_of(&lines(SLOW_FILE)),
        }
    }

    /// What the new runtime's pipelines folder `folder` says of earlier
    /// play: the keys its draws asked for, which count as waited for, and
    /// how long its runs and earlier warms took to build the slow ones.
    fn read_book(folder: &Path) -> Self {
        let lines = |file: &str| std::fs::read_to_string(folder.join(file)).unwrap_or_default();
        Self {
            waited: lines(BOOK_EARLY)
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .map(str::to_owned)
                .collect(),
            slow: slow_of(&lines(SLOW_FILE)),
            ..Self::default()
        }
    }

    /// The key of `record`: the pack's `pack` records have the keys in
    /// `keys`, and the derived ones come after them.
    fn key<'a>(
        &'a self,
        record: usize,
        keys: &'a [Option<String>],
        pack: usize,
    ) -> Option<&'a str> {
        if record < pack {
            keys.get(record).and_then(Option::as_deref)
        } else {
            self.derived.get(record - pack).map(String::as_str)
        }
    }

    /// Every record's key: the pack's, in `keys`, then the derived ones.
    fn every_key(&self, keys: &[Option<String>]) -> Vec<Option<String>> {
        keys.iter()
            .cloned()
            .chain(self.derived.iter().cloned().map(Some))
            .collect()
    }

    /// Those of `records` an earlier warm took long to build, with the
    /// memory their builds took at most, in bytes; the pack's `pack`
    /// records have the keys in `keys`.
    fn slow_records(
        &self,
        records: &[usize],
        keys: &[Option<String>],
        pack: usize,
    ) -> HashMap<usize, u64> {
        records
            .iter()
            .filter_map(|&record| {
                let (_, mib) = self.slow.get(self.key(record, keys, pack)?)?;
                Some((record, u64::from(*mib) << 20))
            })
            .collect()
    }

    /// `records` in the order to build them: those draws waited for first,
    /// then those drawn with in the most runs, then the rest, the slowest
    /// to build first within each and then in record order; how many draws
    /// waited for; and how many earlier play asked for. The pack's `pack`
    /// records have the keys in `keys`; the derived ones come after them.
    fn sorted(
        &self,
        mut records: Vec<usize>,
        keys: &[Option<String>],
        pack: usize,
    ) -> (Vec<usize>, usize, usize) {
        let rank = |record: usize| {
            let key = self.key(record, keys, pack);
            let waited = key.is_some_and(|key| self.waited.contains(key));
            let used = key.and_then(|key| self.used.get(key)).copied().unwrap_or(0);
            let slow = key
                .and_then(|key| self.slow.get(key))
                .map_or(0, |&(ms, _)| ms);
            let unasked = !waited && used == 0;
            (!waited, unasked, Reverse(slow), Reverse(used))
        };
        records.sort_by_cached_key(|&record| (rank(record), record));
        let waited = records
            .iter()
            .take_while(|&&record| !rank(record).0)
            .count();
        let asked = records
            .iter()
            .take_while(|&&record| !rank(record).1)
            .count();
        (records, waited, asked)
    }
}

/// The slow builds a slow list's `text` names: the longest each key took,
/// in milliseconds, and the most memory, in MiB, 0 when no warm saw it.
fn slow_of(text: &str) -> HashMap<String, (u32, u32)> {
    let mut slow: HashMap<String, (u32, u32)> = HashMap::new();
    for line in text.lines() {
        let mut words = line.split_whitespace();
        if let (Some(key), Some(Ok(ms))) = (words.next(), words.next().map(str::parse::<u32>)) {
            let mib = words.next().and_then(|mib| mib.parse().ok()).unwrap_or(0);
            let (longest, most) = slow.entry(key.to_owned()).or_default();
            *longest = (*longest).max(ms);
            *most = (*most).max(mib);
        }
    }
    slow
}

/// `bytes` in lowercase hex.
fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    })
}

/// A process of the image building `records`, or telling the keys of the
/// pack's or the book's records when there are none, told where Ravana's
/// home, its settings file and the game are.
///
/// # Errors
///
/// Returns an error when it cannot be started.
fn start(shared: &Shared<'_>, records: &[usize]) -> Result<Child> {
    let request = if records.is_empty() {
        String::from("keys")
    } else {
        records
            .iter()
            .map(usize::to_string)
            .collect::<Vec<_>>()
            .join(",")
    };
    let mut command = Command::new(&shared.game.image);
    if let Source::Pack { pack, derived } = shared.source {
        command
            .env("RAVANA_WARM_PACK", pack)
            .env("RAVANA_WARM_DERIVED", derived);
    }
    match &shared.config.source {
        Some(source) => command.env("RAVANA_CONFIG", source),
        None => command.env_remove("RAVANA_CONFIG"),
    };
    let child = command
        .current_dir(&shared.game.game_dir)
        .env("RAVANA_WARM", request)
        .env("RAVANA_HOME", &shared.config.home)
        .env("RAVANA_GAME_DIR", &shared.game.game_dir)
        .env("RAVANA_CONSOLE", shared.config.console.key())
        .env_remove("RAVANA_LOG_FILE")
        .env_remove(ravana_core::relay::ENV)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(IDLE_PRIORITY_CLASS | CREATE_NO_WINDOW)
        .spawn()
        .with_context(|| format!("starting {}", shared.game.image.display()))?;
    let _ = shared.group.add(&child);
    Ok(child)
}

/// Has a first process tell how many records the pack or the book holds
/// and each one's key before the others start, so an image that cannot
/// build pipelines stops the warm at once; `total` is the records counted
/// here. The keys, by record. A book may have grown since it was counted
/// here, or end sooner for an entry its runtime cannot read, so its count
/// is not held against it: records past what the process knows are
/// refused as they come.
///
/// # Errors
///
/// Returns an error when the image does not answer, or counts the pack
/// otherwise.
fn greet(shared: &Shared<'_>, total: usize) -> Result<Vec<Option<String>>> {
    let mut child = start(shared, &[])?;
    let stdout = child
        .stdout
        .take()
        .context("no output from the game image")?;
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut lines = BufReader::new(stdout).lines().map_while(Result::ok);
        let _ = sender.send(lines.next().unwrap_or_default());
        let keys: Vec<String> = lines.collect();
        let _ = sender.send(keys.join("\n"));
    });
    let answer = receiver.recv_timeout(HELLO).unwrap_or_default();
    let counted = answer
        .strip_prefix("warm ")
        .and_then(|count| count.trim().parse::<usize>().ok());
    let told = if counted.is_some() {
        receiver.recv_timeout(HELLO).ok()
    } else {
        None
    };
    let status = if told.is_some() {
        child.wait().ok()
    } else {
        let _ = child.kill();
        None
    };
    let book = matches!(shared.source, Source::Book { .. });
    match counted {
        Some(count)
            if (count == total || book) && status.is_some_and(|status| status.success()) =>
        {
            let mut keys = vec![None; total];
            for line in told.unwrap_or_default().lines() {
                let mut words = line.split(' ');
                if let (Some("key"), Some(Ok(record)), Some(key)) = (
                    words.next(),
                    words.next().map(str::parse::<usize>),
                    words.next(),
                ) && let Some(slot) = keys.get_mut(record)
                {
                    *slot = Some(key.to_owned());
                }
            }
            Ok(keys)
        }
        Some(count) => bail!(
            "the game image counts {count} pipelines in the pack where this launcher counts {total}"
        ),
        None => bail!(
            "the game image did not answer as a pipeline builder; its runtime may be older than \
             this launcher"
        ),
    }
}

/// How a process ended.
struct Ended {
    /// Records it told of, from the first.
    told: usize,
    /// The record it was building when it ended, if any.
    at: Option<usize>,
    /// Whether it crashed or hung, rather than ending well or being ended
    /// from outside.
    crashed: bool,
    /// Whether it was ended because the warm's time was up.
    late: bool,
    /// How it ended, in words, when not well.
    why: String,
}

/// Whether a process that ended with `code` crashed: a Windows exception
/// status, other than the one Ctrl+C ends a process with.
fn crashed(code: Option<i32>) -> bool {
    const CONTROL_C_EXIT: u32 = 0xC000_013A;
    code.map(i32::cast_unsigned)
        .is_some_and(|code| code >= 0xC000_0000 && code != CONTROL_C_EXIT)
}

/// Runs a process building `records` for worker `index`, recording each it
/// tells of; how it ended.
///
/// # Errors
///
/// Returns an error when it cannot be started.
fn build(shared: &Shared<'_>, index: usize, records: &[usize]) -> Result<Ended> {
    let mut child = start(shared, records)?;
    let stdout = child
        .stdout
        .take()
        .context("no output from the game image")?;
    let child = Mutex::new(child);
    let heard = Mutex::new(Instant::now());
    let building = Mutex::new(None::<Instant>);
    let (over, hung, stuck, late) = (
        AtomicBool::new(false),
        AtomicBool::new(false),
        AtomicBool::new(false),
        AtomicBool::new(false),
    );
    let mut told = 0;
    let mut at = None;
    std::thread::scope(|scope| {
        scope.spawn(|| {
            while !over.load(Ordering::Acquire) {
                std::thread::park_timeout(Duration::from_millis(500));
                let silent = lock(&heard).elapsed() > HUSH;
                let long = lock(&building).is_some_and(|since| since.elapsed() > LONGEST_BUILD);
                let due = shared.until.is_some_and(|until| Instant::now() >= until);
                if silent || long || due {
                    hung.store(silent || long, Ordering::Release);
                    stuck.store(long, Ordering::Release);
                    late.store(due, Ordering::Release);
                    let _ = lock(&child).kill();
                    return;
                }
            }
        });
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            *lock(&heard) = Instant::now();
            let mut words = line.splitn(5, ' ');
            match (
                words.next(),
                words.next().and_then(|word| word.parse().ok()),
            ) {
                (Some("at"), Some(record)) => {
                    at = Some(record);
                    *lock(&building) = Some(Instant::now());
                    shared
                        .stage
                        .show(&format!("#{}", progress::grouped(record as u64)));
                    shared.slot(
                        index,
                        Slot::Building {
                            record,
                            since: Instant::now(),
                        },
                    );
                }
                (Some("made"), Some(record)) => {
                    let ms = words
                        .next()
                        .and_then(|ms| ms.split('.').next()?.parse().ok())
                        .unwrap_or(0);
                    let mib = words.next().and_then(|mib| mib.parse().ok()).unwrap_or(0);
                    let tail = words.next().unwrap_or("refused");
                    let (outcome, rest) = tail.split_once(' ').unwrap_or((tail, ""));
                    shared.told(record, ms, mib, outcome, rest);
                    told += 1;
                    at = None;
                    *lock(&building) = None;
                }
                _ => {}
            }
        }
        over.store(true, Ordering::Release);
    });
    let status = lock(&child).wait();
    let hung = hung.load(Ordering::Acquire);
    let crashed = hung
        || crashed(
            status
                .as_ref()
                .ok()
                .and_then(std::process::ExitStatus::code),
        );
    let why = if stuck.load(Ordering::Acquire) {
        format!(
            "building one pipeline for over {} minutes",
            LONGEST_BUILD.as_secs() / 60
        )
    } else if hung {
        format!("silent for {} s", HUSH.as_secs())
    } else {
        status.map_or_else(|error| error.to_string(), |status| status.to_string())
    };
    Ok(Ended {
        told,
        at,
        crashed,
        late: late.load(Ordering::Acquire),
        why,
    })
}

/// Whether free commit and free physical memory leave room for one more
/// process beside those running, which will take `extra` bytes beyond an
/// ordinary one, as do those counted in the shared reserve.
fn room(shared: &Shared<'_>, extra: u64) -> bool {
    let running = shared.running.load(Ordering::Acquire) as u64;
    let extra = extra + shared.reserved.load(Ordering::Acquire);
    ravana_sys::memory::status().is_ok_and(|status| {
        fits(
            status.commit_available,
            status.available_physical,
            running,
            extra,
        )
    })
}

/// Whether `commit` of free commit and `physical` of free physical memory
/// leave room for one more process beside `running` ones, each counted at
/// what one takes, and `extra` bytes more.
const fn fits(commit: u64, physical: u64, running: u64, extra: u64) -> bool {
    commit >= COMMIT_FLOOR + PER_PROCESS * (running + 1) + extra
        && physical >= PHYSICAL_FLOOR + PROCESS_RAM * (running + 1) + extra
}

/// The memory beyond an ordinary process's that a process building
/// `records` takes: the most an earlier warm saw one of them take.
fn heavy_of(shared: &Shared<'_>, records: &[usize]) -> u64 {
    shared.heavy.get().map_or(0, |heavy| {
        records
            .iter()
            .filter_map(|record| heavy.get(record))
            .max()
            .map_or(0, |&bytes| bytes.saturating_sub(PROCESS_RAM))
    })
}

/// Worker `index`: gives runs of records to processes until none are
/// left, setting aside the record a process ended at and handing the rest
/// of its run on.
fn work(shared: &Shared<'_>, index: usize) {
    while let Some(records) = shared.next() {
        shared.slot(index, Slot::Memory);
        let extra = heavy_of(shared, &records);
        while !room(shared, extra) && shared.running.load(Ordering::Acquire) > 0 {
            std::thread::sleep(Duration::from_secs(1));
        }
        shared.slot(index, Slot::Starting);
        shared.running.fetch_add(1, Ordering::AcqRel);
        shared.reserved.fetch_add(extra, Ordering::AcqRel);
        let ended = build(shared, index, &records);
        shared.reserved.fetch_sub(extra, Ordering::AcqRel);
        shared.running.fetch_sub(1, Ordering::AcqRel);
        shared.slot(index, Slot::Idle);
        let ended = match ended {
            Ok(ended) => ended,
            Err(error) => {
                shared.put_back(&records);
                shared.fail(format!("{error:#}"));
                return;
            }
        };
        if ended.told == 0 && ended.at.is_none() && !ended.late {
            if shared.fruitless.fetch_add(1, Ordering::AcqRel) + 1 >= MOST_FRUITLESS {
                shared.put_back(&records);
                shared.fail(format!(
                    "the game image stopped before building any pipeline: {}",
                    ended.why
                ));
                return;
            }
        } else {
            shared.fruitless.store(0, Ordering::Release);
        }
        let rest = records.get(ended.told..).unwrap_or_default();
        match ended.at {
            Some(record) if ended.crashed && room(shared, 0) => {
                shared.set_aside(record, &ended.why);
                shared.put_back(rest.get(1..).unwrap_or_default());
            }
            _ => shared.put_back(rest),
        }
    }
    shared.slot(index, Slot::Idle);
}

/// Brings the panel's `lines` up to date with `tally`: the counts, and
/// what each worker is doing.
fn show(tally: &Tally, lines: &[Arc<Line>; 2]) {
    let commit = ravana_sys::memory::status()
        .ok()
        .map(|status| status.commit_available);
    let [counts, workers] = tally_rows(tally, commit, Instant::now());
    lines[0].set(counts);
    lines[1].set(workers);
}

/// The panel's two lines for `tally` at `now`: the records built, queued,
/// refused and set aside, then a cell for each worker, how many build,
/// those waiting for memory, the slowest build at hand and the `commit`
/// left, when known.
fn tally_rows(tally: &Tally, commit: Option<u64>, now: Instant) -> [Vec<Piece>; 2] {
    let count = |tone: Tone, value: u64| {
        let tone = if value == 0 { Tone::Plain } else { tone };
        (tone, progress::grouped(value))
    };
    let counts = vec![
        quiet("built "),
        count(Tone::Done, tally.built),
        quiet(" · queued "),
        count(Tone::Plain, tally.queued),
        quiet(" · refused "),
        count(Tone::Warning, tally.refused),
        quiet(" · set aside "),
        count(Tone::Failed, tally.set_aside),
    ];
    let slots = &tally.slots;
    let mut pieces = vec![quiet("workers ")];
    let mut busy = 0;
    let mut slowest: Option<(usize, Duration)> = None;
    for slot in slots {
        let (tone, glyph) = match *slot {
            Slot::Idle => (Tone::Quiet, progress::EMPTY),
            Slot::Memory => (Tone::Warning, progress::EMPTY),
            Slot::Starting => (Tone::Accent, progress::FILLED),
            Slot::Building { record, since } => {
                busy += 1;
                let taken = now - since;
                if slowest.is_none_or(|(_, most)| taken > most) {
                    slowest = Some((record, taken));
                }
                let tone = match taken.as_secs() {
                    0..2 => Tone::Done,
                    2..30 => Tone::Warning,
                    _ => Tone::Failed,
                };
                (tone, progress::FILLED)
            }
        };
        pieces.push((tone, glyph.to_owned()));
    }
    pieces.push((Tone::Plain, format!("  {busy} of {} building", slots.len())));
    let waiting = slots
        .iter()
        .filter(|slot| matches!(slot, Slot::Memory))
        .count();
    if waiting > 0 {
        pieces.push(quiet(" · "));
        pieces.push((Tone::Warning, format!("{waiting} waiting for memory")));
    }
    if let Some((record, taken)) = slowest.filter(|&(_, taken)| taken >= SLOW) {
        pieces.push(quiet(" · slowest "));
        pieces.push((
            Tone::Warning,
            format!(
                "#{} {}",
                progress::grouped(record as u64),
                progress::duration(taken)
            ),
        ));
    }
    if let Some(commit) = commit {
        pieces.push(quiet(" · "));
        pieces.push(plain(progress::bytes(commit)));
        pieces.push(quiet(" of commit left"));
    }
    [counts, pieces]
}

#[cfg(test)]
pub(crate) mod tests {
    use std::collections::{HashMap, HashSet};
    use std::time::Instant;

    use ravana_core::panel::{COLOURED, NARROWEST, PLAIN, Piece, visible_width};
    use ravana_core::sheet::{Row, Sheet};

    use super::{
        BOOK_EARLY, BOOK_PIPELINES, BOOK_SAMPLERS, BOOK_SHADERS, CHUNK, Face, Order, Outcome,
        SLOW_FILE, Slot, Source, Tally, book_bytes, book_records, book_source, counts, crashed,
        fits, nothing_sheet, runs, slow_of, tally_rows,
    };
    use crate::guard::WIDEST;

    /// Records fall into runs in their order, none longer than a process
    /// takes.
    #[test]
    fn records_run_in_chunks() {
        let records: Vec<usize> = (0..CHUNK + 5).chain([305, 300]).collect();
        let none = HashSet::new();
        let chunks = runs(&records, 0, &none);
        assert_eq!(chunks.len(), 2);
        assert_eq!(chunks[0], (0..CHUNK).collect::<Vec<_>>());
        assert_eq!(
            chunks[1],
            vec![CHUNK, CHUNK + 1, CHUNK + 2, CHUNK + 3, CHUNK + 4, 305, 300]
        );
        assert!(runs(&[], 0, &none).is_empty());
        let asked = runs(&records, 20, &none);
        assert_eq!(asked[0], (0..8).collect::<Vec<_>>());
        assert_eq!(asked[2], vec![16, 17, 18, 19]);
        assert_eq!(asked[3].len(), records.len() - 20);
        let slow = HashSet::from([0, 3]);
        let alone = runs(&records, 12, &slow);
        assert_eq!(alone[0], vec![0]);
        assert_eq!(alone[1], vec![3]);
        assert_eq!(alone[2], vec![1, 2, 4, 5, 6, 7, 8, 9]);
        assert_eq!(alone[3], vec![10, 11]);
        assert_eq!(alone[4].len(), records.len() - 12);
    }

    /// Those draws waited for come first, then those drawn with in the most
    /// runs, then the rest in record order; pack records by their keys, and
    /// derived ones after them by theirs.
    #[test]
    fn earlier_play_orders_the_warm() {
        let order = Order {
            waited: HashSet::from([String::from("d1")]),
            used: HashMap::from([(String::from("p2"), 1), (String::from("d0"), 3)]),
            derived: vec![String::from("d0"), String::from("d1")],
            slow: HashMap::new(),
        };
        let keys = vec![Some(String::from("p0")), None, Some(String::from("p2"))];
        assert_eq!(
            order.sorted(vec![0, 1, 2, 3, 4], &keys, 3),
            (vec![4, 3, 2, 0, 1], 1, 3)
        );
    }

    /// Within those earlier play asked for, the slowest builds go first,
    /// and the records an earlier warm found slow are told apart.
    #[test]
    fn slow_builds_go_first() {
        let order = Order {
            waited: HashSet::from([String::from("p0"), String::from("p1")]),
            used: HashMap::from([(String::from("p2"), 1), (String::from("p3"), 1)]),
            derived: Vec::new(),
            slow: HashMap::from([
                (String::from("p1"), (4000, 9000)),
                (String::from("p3"), (1500, 0)),
                (String::from("p4"), (9000, 1)),
            ]),
        };
        let keys: Vec<Option<String>> = (0..5).map(|key| Some(format!("p{key}"))).collect();
        let (records, waited, asked) = order.sorted(vec![0, 1, 2, 3, 4], &keys, 5);
        assert_eq!(records, vec![1, 0, 3, 2, 4]);
        assert_eq!((waited, asked), (2, 4));
        assert_eq!(
            order.slow_records(&records[..asked], &keys, 5),
            HashMap::from([(1, 9000 << 20), (3, 0)])
        );
        assert_eq!(order.every_key(&keys).len(), 5);
    }

    /// The book's records are counted by the lengths they start with, a
    /// torn last one left out and an empty book counting none; a book not
    /// there counts none and none were derived; its bytes are both files'.
    #[test]
    fn counts_the_book() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join(BOOK_PIPELINES);
        assert_eq!(book_records(&path), None);
        let book = Source::Book {
            folder: folder.path().to_path_buf(),
        };
        assert_eq!(counts(&book), (Some(0), 0));
        let mut bytes = Vec::new();
        for length in [3_u32, 0, 5] {
            bytes.extend(length.to_le_bytes());
            bytes.extend(vec![7_u8; length as usize]);
        }
        let whole = bytes.len();
        bytes.extend(9_u32.to_le_bytes());
        bytes.extend([1, 2]);
        std::fs::write(&path, &bytes).unwrap();
        assert_eq!(book_records(&path), Some(3));
        assert_eq!(counts(&book), (Some(3), 0));
        std::fs::write(&path, &bytes[..whole + 2]).unwrap();
        assert_eq!(book_records(&path), Some(3));
        std::fs::write(&path, []).unwrap();
        assert_eq!(book_records(&path), Some(0));
        std::fs::write(&path, [1, 0, 0, 0, 4]).unwrap();
        std::fs::write(folder.path().join(BOOK_SHADERS), [0; 40]).unwrap();
        assert_eq!(book_bytes(folder.path()), 45);
    }

    /// A warm of the book holds for the static samplers' list as it stands
    /// while the samplers are made in one order: a sampler more is another
    /// fingerprint; with the order off only the book counts.
    #[test]
    fn the_sampler_list_keys_the_book() {
        let folder = tempfile::tempdir().unwrap();
        let empty = book_source(folder.path(), true);
        let list = "15 3 3 1 0 10 4 2 0 0\n";
        std::fs::write(folder.path().join(BOOK_SAMPLERS), list).unwrap();
        let one = book_source(folder.path(), true);
        assert_ne!(empty, one);
        assert!(one.ends_with(list));
        assert_eq!(book_source(folder.path(), false), "book");
    }

    /// The new runtime's early list orders a warm of its book as draws
    /// waited for, blank lines left out; its slow list, written by its runs
    /// without memory and by warms with it, keeps the longest and the most
    /// of each key.
    #[test]
    fn the_book_is_ordered_by_its_history() {
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(folder.path().join(BOOK_EARLY), "k1\n\n k3 \n").unwrap();
        std::fs::write(
            folder.path().join(SLOW_FILE),
            "k3 1200\nk3 1100 640\nk4 2500\nk5 x\n",
        )
        .unwrap();
        let order = Order::read_book(folder.path());
        assert_eq!(
            order.waited,
            HashSet::from([String::from("k1"), String::from("k3")])
        );
        assert_eq!(
            order.slow,
            HashMap::from([
                (String::from("k3"), (1200, 640)),
                (String::from("k4"), (2500, 0))
            ])
        );
        assert_eq!(slow_of(""), HashMap::new());
        let keys: Vec<Option<String>> = (0..5).map(|key| Some(format!("k{key}"))).collect();
        let (records, waited, asked) = order.sorted(vec![0, 1, 2, 3, 4], &keys, 5);
        assert_eq!(records, vec![3, 1, 4, 0, 2]);
        assert_eq!((waited, asked), (2, 2));
    }

    /// A process starts only while it leaves the PC at least 4 GiB of free
    /// memory and 2 GiB of commit, counting those running at what one
    /// takes.
    #[test]
    fn processes_leave_memory_free() {
        let gib = 1_u64 << 30;
        assert!(fits(40 * gib, 24 * gib, 0, 0));
        assert!(fits(40 * gib, 24 * gib, 8, 0));
        assert!(!fits(40 * gib, 24 * gib, 18, 0));
        assert!(!fits(40 * gib, 5 * gib, 0, 0));
        assert!(!fits(2 * gib, 24 * gib, 0, 0));
        assert!(fits(40 * gib, 24 * gib, 0, 10 * gib));
        assert!(!fits(40 * gib, 12 * gib, 0, 10 * gib));
    }

    /// Crashes are exception statuses; Ctrl+C's and ordinary codes are not.
    #[test]
    fn tells_crashes() {
        assert!(crashed(Some(0xC000_0005_u32.cast_signed())));
        assert!(crashed(Some(0xC000_0409_u32.cast_signed())));
        assert!(!crashed(Some(0xC000_013A_u32.cast_signed())));
        assert!(!crashed(Some(1)));
        assert!(!crashed(Some(143)));
        assert!(!crashed(None));
    }

    /// The rows of `outcome` as lines.
    fn lines(outcome: &Outcome) -> Vec<String> {
        outcome.rows().iter().flat_map(Row::lines).collect()
    }

    /// The text of `pieces`, without their tones.
    fn text(pieces: &[Piece]) -> String {
        pieces.iter().map(|(_, text)| text.as_str()).collect()
    }

    /// What a warm did reads as rows: how many are ready, that the next
    /// warm goes on when some were not given out, those set aside now and
    /// earlier, and the memory builds took; a warm earlier play named
    /// nothing for says so, and one with nothing to build has a gauge of
    /// what is ready.
    #[test]
    fn outcome_rows() {
        let done = Outcome {
            started: true,
            total: 2_526,
            before: 1_186,
            built: 1_340,
            memory: [vec![0; 60], vec![20; 40], vec![1_126]].concat(),
            ..Outcome::default()
        };
        assert_eq!(
            lines(&done),
            [
                "√ ready       2,526 of 2,526 ready for this game, driver and card",
                "» memory      half under 1.0 MiB · 99 in 100 under 21.0 MiB · most 1.1 GiB",
            ]
        );
        let measured = Outcome {
            memory: (1..=100).collect(),
            ..Outcome::default()
        };
        assert_eq!(
            measured.memory_row().as_ref().map(Row::lines),
            Some(vec![String::from(
                "» memory      half under 51.0 MiB · 99 in 100 under 100.0 MiB · most 100.0 MiB"
            )])
        );
        let partial = Outcome {
            started: true,
            total: 28_164,
            built: 11_404,
            ..Outcome::default()
        };
        assert_eq!(
            lines(&partial),
            [
                "» ready       11,404 of 28,164 ready for this game, driver and card · the next warm goes on"
            ]
        );
        let aside = Outcome {
            started: true,
            total: 10,
            before: 4,
            built: 3,
            set_aside: 1,
            earlier: 2,
            ..Outcome::default()
        };
        assert_eq!(
            lines(&aside),
            [
                "» ready       7 of 10 ready for this game, driver and card",
                "! set aside   1 failed in this warm and 2 in an earlier one",
            ]
        );
        let unasked = Outcome {
            started: true,
            ..Outcome::default()
        };
        assert_eq!(
            lines(&unasked),
            ["» ready       none named by earlier play: ravana warm --all builds every one"]
        );
        let nothing = Outcome {
            total: 2_526,
            before: 2_514,
            earlier: 12,
            ..Outcome::default()
        };
        assert_eq!(
            lines(&nothing),
            [
                "» pipelines   2,514 of 2,526 ready · none to build",
                "! set aside   12 failed in an earlier warm",
            ]
        );
    }

    /// The sheet of a warm with nothing to build on the reference PC.
    fn nothing() -> Sheet {
        let face = Face {
            context: String::from("1.0.2.1 · Xbox Series X"),
            card: String::from("NVIDIA GeForce RTX 5070 Laptop GPU · driver 591.44"),
        };
        let outcome = Outcome {
            total: 2_526,
            before: 2_526,
            ..Outcome::default()
        };
        nothing_sheet(&outcome, &face)
    }

    /// The sheet of a warm with nothing to build, for the guard over every
    /// view.
    pub(crate) fn samples() -> Vec<Sheet> {
        vec![nothing()]
    }

    /// A warm with nothing to build prints the sheet of its mockup, 80
    /// columns wide and without colour.
    #[test]
    fn nothing_to_build() {
        assert_eq!(nothing().framed(81, &PLAIN).join("\n"), NOTHING);
        for width in NARROWEST..=WIDEST {
            for palette in [&COLOURED, &PLAIN] {
                for line in nothing().framed(width + 1, palette) {
                    assert_eq!(visible_width(&line), width, "{width}: {line}");
                }
            }
        }
    }

    /// The sheet of a warm with nothing to build, as the mockup has it.
    const NOTHING: &str = "\
╭──────────────────────────────────────────────────────────────────────────────╮
│ RAVANA 1.0.0 · warming pipelines                     1.0.2.1 · Xbox Series X │
├──────────────────────────────────────────────────────────────────────────────┤
│ graphics  NVIDIA GeForce RTX 5070 Laptop GPU · driver 591.44                 │
├──────────────────────────────────────────────────────────────────────────────┤
│ √ pipelines   ━━━━━━━━━━━━━━━━━━━━━━ 2,526 of 2,526 ready · none to build    │
├──────────────────────────────────────────────────────────────────────────────┤
│ nothing to build                   ravana warm --again builds them all again │
├──────────────────────────────────────────────────────────────────────────────┤
│ Released under GPL-3.0 license                      Made with ♥ in Sri Lanka │
╰──────────────────────────────────────────────────────────────────────────────╯";

    /// The workers' lines read from the start, before any process builds:
    /// nothing counted, every worker idle and the commit left; then each
    /// worker building.
    #[test]
    fn workers_show_from_the_start() {
        let commit = Some((139_u64 << 30) / 10);
        let now = Instant::now();
        let [counts, workers] = tally_rows(&Tally::idle(16), commit, now);
        assert_eq!(
            text(&counts),
            "built 0 · queued 0 · refused 0 · set aside 0"
        );
        assert_eq!(
            text(&workers),
            "workers □□□□□□□□□□□□□□□□  0 of 16 building · 13.9 GiB of commit left"
        );
        let busy = Tally {
            built: 1_186,
            queued: 1_324,
            slots: (0..16)
                .map(|record| Slot::Building { record, since: now })
                .collect(),
            ..Tally::default()
        };
        let [counts, workers] = tally_rows(&busy, commit, now);
        assert_eq!(
            text(&counts),
            "built 1,186 · queued 1,324 · refused 0 · set aside 0"
        );
        assert_eq!(
            text(&workers),
            "workers ■■■■■■■■■■■■■■■■  16 of 16 building · 13.9 GiB of commit left"
        );
    }
}
