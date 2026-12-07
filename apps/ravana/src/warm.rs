//! `ravana warm`: the game's pipelines built on this PC ahead of play, so
//! that the game finds them in the graphics driver's cache instead of
//! waiting for them. The records are those of the book of created pipelines
//! the runtime keeps in its pipelines folder, in the book's order; only
//! those its draws asked for in earlier runs are built unless every one is
//! asked for, the slowest to build first, so a warm cut short has built
//! what matters. The shaders are translated first, as the runtime does.
//! The driver keeps what it builds by program and card, so the builds run
//! in processes started as the prepared game image: each builds a run of
//! the book's records, one after another, and tells of each on its output.
//! A process that crashes or stops answering costs only the record it was
//! at, which is set aside until the translator, the driver, the card or the
//! game changes. Unless `RAVANA_WARM_SHIPPED=0` the pipelines the game
//! ships are built too, with no earlier run, from books a process of the
//! image writes of the game's files, see [`shipped`]: every compute pipeline of
//! its shader archive and executable, and the graphics pipelines of its
//! pipeline pack, before play only those play asks for first. A record
//! whose pipeline was built before, by what the pipeline is rather than by
//! the record, counts as built without a build, see [`names`]. Last,
//! every pipeline built and not yet in the pipeline library goes into it,
//! see [`keep`]. What the warm before play left of those books is built
//! while the game plays, quietly, see [`during`].

pub(crate) mod during;
mod keep;
mod names;
mod shipped;

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt::Write as _;
use std::fs::{File, OpenOptions};
use std::io::{BufRead as _, BufReader, Write as _};
use std::os::windows::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use ravana_core::Config;
use ravana_core::graphics::RayTracing;
use ravana_core::panel::{Mark, Piece, Surface};
use ravana_core::progress::{self, Ending, Line, Progress, Spec, Stage, Tone, Unit, Watch};
use ravana_core::sheet::{Row, Sheet};
use ravana_core::switches::{Flag, Rule};
use ravana_d3d::probe::DriverVersion;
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

/// What a warm says of an empty book: no pipeline is known until the
/// game has made some in play.
const EMPTY_BOOK: &str =
    "none known yet: the game notes each one it makes as it plays, for the next warm";

/// What a warm with an empty book says to do.
const PLAY_FIRST: &str = "start the game once, then warm again";

/// What the pipelines stage says when the book holds no pipeline yet.
const EMPTY: &str = "the book is empty";

/// The name of the warm's stage that translates the shaders.
pub(crate) const SHADERS: &str = "shaders";

/// The name of the warm's stage that builds the game's compute pipelines.
pub(crate) const COMPUTE: &str = "compute";

/// The name of the warm's stage that builds the graphics pipelines of the
/// game's pipeline pack.
pub(crate) const GRAPHICS: &str = "graphics";

/// The name of the warm's stage that keeps what was built in the pipeline
/// library.
pub(crate) const LIBRARY: &str = "library";

/// The name of the warm's stage that records the book by starting the
/// game, when the book is empty.
pub(crate) const RECORD: &str = "record";

/// The name of the warm's stage that reads the book.
pub(crate) const BOOK: &str = "book";

/// What the recording stage says while the game records the book.
const RECORDING: &str = "the game starts for a minute and closes itself";

/// The longest the warm waits for a recording run, past the run's own
/// four minutes.
const MOST_RECORDING: Duration = Duration::from_secs(360);

/// How often the warm counts the book while the game records it.
const COUNT_EVERY: Duration = Duration::from_millis(500);

/// The name of the warm's stage that builds the pipelines.
pub(crate) const PIPELINES: &str = "pipelines";

/// The warm's stages, as its live panel shows them: the shaders
/// translated, the book recorded by starting the game when it is empty,
/// the book read and the pipelines built.
const STAGES: [Spec; 4] = [
    Spec {
        name: SHADERS,
        unit: Unit::Items,
        did: "translated",
        waits: "waiting",
    },
    Spec {
        name: RECORD,
        unit: Unit::Items,
        did: "recorded",
        waits: "after the shaders",
    },
    Spec {
        name: BOOK,
        unit: Unit::Bytes,
        did: "read",
        waits: "after recording",
    },
    Spec {
        name: PIPELINES,
        unit: Unit::Items,
        did: "built",
        waits: "after the book",
    },
];

/// The stage keeping what was built in the pipeline library, last when
/// the warm keeps it.
const LIBRARY_STAGE: Spec = Spec {
    name: LIBRARY,
    unit: Unit::Items,
    did: "kept",
    waits: "after the pipelines",
};

/// The warm's stages, with the stages of the books the game's files give,
/// `shipped`, after the shaders', and the library's last when `kept`.
fn stages(shipped: &[Spec], kept: bool) -> Vec<Spec> {
    let mut stages = STAGES.to_vec();
    for (place, &stage) in (1..).zip(shipped) {
        stages.insert(place, stage);
    }
    if kept {
        stages.push(LIBRARY_STAGE);
    }
    stages
}

/// Where the warm's stages stand on its panel, past the shaders' first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Places {
    /// The books the game's files give, whose stages follow the shaders',
    /// the first of them at 1.
    shipped: usize,
    /// The book recorded.
    record: usize,
    /// The book read.
    book: usize,
    /// The book's pipelines built.
    pipelines: usize,
    /// What was built kept in the library, when the warm keeps it.
    library: Option<usize>,
}

impl Places {
    /// The places of [`stages`] of `shipped` books and `kept`.
    const fn of(shipped: usize, kept: bool) -> Self {
        Self {
            shipped,
            record: 1 + shipped,
            book: 2 + shipped,
            pipelines: 3 + shipped,
            library: if kept { Some(4 + shipped) } else { None },
        }
    }
}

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

/// The game's shader archive.
const ARCHIVE: &str = "shaders.rpf";

/// The runtime's pipelines folder under the cache, which holds its book of
/// created pipelines, its play history and its pipeline library.
const BOOK_FOLDER: &str = crate::paths::PIPELINES;

/// The book's file of pipelines, each a record of its length and then its
/// entry.
const BOOK_PIPELINES: &str = "known-pipelines.bin";

/// The book's file of shaders.
const BOOK_SHADERS: &str = "known-shaders.bin";

/// The runtime's early list: the keys of the pipelines its draws asked for
/// in earlier runs, a line each.
const BOOK_EARLY: &str = "early-pipelines.txt";

/// The runtime's list of static samplers, in the order every one of its
/// processes makes them.
const BOOK_SAMPLERS: &str = "static-samplers.txt";

/// The mark a warm keeping host structures leaves once it has nothing
/// left to build, the fingerprint it built for in it: ray tracing on the
/// RT cores has had its pipelines built in this home.
const RT_CORES_MARK: &str = "rt-cores-warmed.txt";

/// The pipelines play asks for on any PC, by key in hex, a line each: of
/// the game's pipeline pack and of the book of created pipelines, those a
/// new game's first minutes ask for and those play on the saves Ravana is
/// tried on went on to ask for. Before play a home builds these with those
/// its own earlier play asked for, the pack's from its first start and the
/// book's once play has recorded it, so play seldom makes a pipeline the
/// first time it draws with it.
const FIRST_PIPELINES: &str = include_str!("warm/first-pipelines.txt");

/// The static samplers the game's play meets, a line each as the runtime
/// writes its list: a home without a list starts with this one, so its
/// processes make them in one order from the first warm on and the list
/// seldom grows.
const FIRST_SAMPLERS: &str = include_str!("warm/first-samplers.txt");

/// The runtime makes its static samplers in one order: on unless
/// `RAVANA_SAMPLER_ORDER=0`.
static SAMPLER_ORDER: Flag = Flag::new("RAVANA_SAMPLER_ORDER", Rule::OnUnlessZero);

/// `ravana warm` builds what a start's warm before play builds, and
/// nothing more, with no game started: `RAVANA_WARM_AS_START=1`.
static AS_START: Flag = Flag::new("RAVANA_WARM_AS_START", Rule::OnlyIfOne);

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
    /// Builds every record of the book, not only those earlier play asked
    /// for.
    pub(crate) all: bool,
    /// Where it runs, which says how much it builds.
    pub(crate) mode: Mode,
}

/// Where a warm runs, which says how much it builds.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Mode {
    /// Before play: of the game's pipeline pack it builds only those
    /// play asks for first, so a start never waits for all, and it
    /// records no empty book, as the game is about to start anyway.
    #[default]
    BeforePlay,
    /// On its own, as `ravana warm`: it records an empty book by starting
    /// the game, and builds every pipeline of the books the game's files
    /// give.
    Alone,
    /// While the game plays: it builds what the warm before play left of
    /// the books the game's files give, quietly, see [`during`].
    During,
}

/// What a warm did, or found it had no need to do.
#[derive(Debug, Default, PartialEq, Eq)]
struct Outcome {
    /// Whether it had anything to build.
    started: bool,
    /// The records it took in: every record of the book, or those earlier
    /// play asked for with those built before.
    total: u64,
    /// Those of them built or refused before.
    before: u64,
    /// Those built now.
    built: u64,
    /// Those whose pipelines were built before, found now by their names.
    identical: u64,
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
    /// What became of the books the game's files give, when the warm
    /// builds them.
    shipped: Vec<shipped::Built>,
    /// The one count of every book's pipelines, those ready and those
    /// taken in, when the books were counted together.
    counted: Option<(u64, u64)>,
}

impl Outcome {
    /// The records ready for this game, driver and card.
    const fn ready(&self) -> u64 {
        self.before + self.built + self.identical + self.refused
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
        self.shipped_rows()
            .into_iter()
            .chain(std::iter::once(first))
            .chain(self.aside_row())
            .chain(self.memory_row())
            .collect()
    }

    /// The rows of the books the game's files give, when the warm builds
    /// them.
    fn shipped_rows(&self) -> Vec<Row> {
        self.shipped.iter().map(shipped::Built::row).collect()
    }

    /// The panel's ending after a warm ran: what it did and what the next
    /// warm does; with an empty book, that the game notes the pipelines it
    /// makes as it plays, so it is to be started once first.
    fn ending(&self) -> Ending {
        if self.started {
            Ending::new(self.rows()).hint(NEXT)
        } else {
            let empty = Row::status(Mark::Info, "ready", vec![quiet(EMPTY_BOOK)]);
            Ending::new(self.shipped_rows().into_iter().chain([empty]).collect()).hint(PLAY_FIRST)
        }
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
    /// book's records are ready, or, with an empty book, that the game has
    /// not yet made a pipeline Ravana could note.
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
        let words = if self.total == 0 {
            vec![quiet(EMPTY_BOOK)]
        } else {
            vec![plain(self.part()), quiet(" ready · none to build")]
        };
        Row::gauge(mark, "pipelines", fraction, words)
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
        .footer(
            vec![plain("nothing to build")],
            if outcome.total == 0 {
                PLAY_FIRST
            } else {
                AGAIN
            },
        )
}

/// `ravana warm`: builds the pipelines not yet built for the game on this
/// PC, with a live panel unless `plain` asks for lines, whose last frame
/// says what it did; the rows of that go to standard output unless the
/// frame shows them there already. A warm with nothing to build prints a
/// sheet on standard output instead. The frame of a warm stopped by an
/// error says that a key closes the window when Ravana has its console to
/// itself, `alone`.
///
/// # Errors
///
/// Returns an error when the game cannot be prepared, the book's folder
/// cannot be written, or its image cannot build pipelines; one the panel
/// showed as [`Shown`].
pub(crate) fn command(
    config: &Config,
    options: Options,
    plain: bool,
    alone: bool,
) -> Result<ExitCode> {
    let game = crate::run::prepare_game(config)?;
    let surface = crate::terminal::live(plain);
    let options = if AS_START.on() {
        Options {
            mode: Mode::BeforePlay,
            ..options
        }
    } else {
        options
    };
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
    /// What a warm that came to `warmed` did: the one count of every book
    /// when they were counted together, else the book of created
    /// pipelines'.
    const fn of(warmed: &Warmed) -> Self {
        let outcome = warmed.outcome();
        match outcome.counted {
            Some((ready, total)) => Self::Ready { ready, total },
            None => Self::Ready {
                ready: outcome.ready(),
                total: outcome.total,
            },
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
    match warm(
        config,
        game,
        Options::default(),
        Shows::Watched(Box::new(watch)),
    ) {
        Ok(warmed) => Ahead::of(&warmed),
        Err(error) => Ahead::Failed(format!("{error:#}")),
    }
}

/// Before `ravana run` without its panel starts the game: builds the
/// pipelines not yet built for it, told in lines on standard error that
/// end with the rows of what it did, on a console or not, so a start whose
/// output another program reads warms as the player's own does. What the
/// warm did; the game starts whatever it did.
pub(crate) fn before_play_in_lines(config: &Config, game: &Prepared) -> Ahead {
    let surface = crate::terminal::live(true);
    let alone = false;
    match warm(
        config,
        game,
        Options::default(),
        Shows::Panel { surface, alone },
    ) {
        Ok(warmed) => {
            if let Warmed::Done(_, lines) = &warmed {
                for line in lines {
                    eprintln!("{}", surface.glyphs().draw(line));
                }
            }
            Ahead::of(&warmed)
        }
        Err(error) => Ahead::Failed(format!("{error:#}")),
    }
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
    /// The pipelines folder holding the book.
    folder: &'a Path,
    /// The book the game's files give that is built, by its folder's name
    /// under the pipelines folder; none for the book of created pipelines.
    book: Option<&'static str>,
    /// What a warm while the game plays shares with its workers: a run is
    /// given out only while the game's frames keep up, and none once it is
    /// to end, whose processes are then ended; none for another warm.
    quiet: Option<&'a during::Quiet>,
    /// Runs of records not yet given to a process, in the order to build
    /// them.
    queue: Mutex<VecDeque<Vec<usize>>>,
    /// What each worker is doing.
    slots: Mutex<Vec<Slot>>,
    /// Processes running.
    running: AtomicUsize,
    /// Records built.
    built: AtomicU64,
    /// Records whose pipelines were built before, found by their names.
    identical: AtomicU64,
    /// Records refused.
    refused: AtomicU64,
    /// Records set aside.
    set_aside: AtomicU64,
    /// Records not yet told of.
    left: AtomicU64,
    /// What the warm knows of the pipelines built by their names; none with
    /// names off.
    naming: Option<&'a names::Naming>,
    /// Whether records whose pipelines were built before are passed over,
    /// as they are unless every record is to be built again.
    skips: bool,
    /// The names of the records given out that were named, by record.
    names: Mutex<HashMap<usize, String>>,
    /// Records sharing a name with one given out, by that one: each is
    /// marked as it is told of.
    twins: Mutex<HashMap<usize, Vec<usize>>>,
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
    /// Whether its records are counted on the one count every book adds to.
    together: bool,
    /// The book of created pipelines' share of the one count, planned
    /// before anything was built.
    planned: Option<u64>,
    /// The panel, which counts the records refused and set aside as
    /// warnings.
    panel: &'a Progress,
    /// Ends the processes with this one.
    group: ravana_sys::process::Group,
    /// Processes in a row that ended without telling of a record.
    fruitless: AtomicUsize,
    /// Why the warm stopped, when a worker could not go on.
    failed: Mutex<Option<String>>,
    /// When the workers began.
    began: Instant,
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
        if self.quiet.is_some_and(|quiet| !quiet.wait_for_frames()) {
            return None;
        }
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
    /// `mib` of memory at its most, and of the records sharing its name; a
    /// slow build's time is kept by its key, a refusal counts as a warning,
    /// and a pipeline built is noted by its name as made, and by the name
    /// it was asked under where that differs.
    fn told(&self, record: usize, ms: u32, mib: u32, outcome: &str, rest: &str) {
        lock(&self.memory).push(mib);
        let built = outcome == "built";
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
        if built && let Some(naming) = self.naming {
            if let Some(made) = rest.split_whitespace().next() {
                naming.built.add(made);
            }
            if let Some(asked) = lock(&self.names).get(&record) {
                naming.built.add(asked);
            }
        }
        let twins = lock(&self.twins).remove(&record).unwrap_or_default();
        let counter = if built { &self.built } else { &self.refused };
        let mut marks = lock(&self.marks);
        for told in std::iter::once(record).chain(twins) {
            if !built {
                self.panel.warn(1);
            }
            counter.fetch_add(1, Ordering::Relaxed);
            self.left.fetch_sub(1, Ordering::Relaxed);
            self.stage.advance(1);
            let _ = writeln!(marks, "{} {told} {outcome} {rest}", self.fingerprint);
        }
    }

    /// Marks `record` built, its pipeline found built before under `name`.
    fn identical(&self, record: usize, name: &str) {
        self.identical.fetch_add(1, Ordering::Relaxed);
        self.left.fetch_sub(1, Ordering::Relaxed);
        self.stage.advance(1);
        let _ = writeln!(
            lock(&self.marks),
            "{} {record} built {name}",
            self.fingerprint
        );
    }

    /// Marks `record` refused for `why`, found so by its naming with
    /// nothing built, counting it as a warning.
    fn unbuilt(&self, record: usize, why: &str) {
        self.panel.warn(1);
        self.refused.fetch_add(1, Ordering::Relaxed);
        self.left.fetch_sub(1, Ordering::Relaxed);
        self.stage.advance(1);
        let _ = writeln!(
            lock(&self.marks),
            "{} {record} refused {why}",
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
            identical: self.identical.load(Ordering::Relaxed),
            refused: self.refused.load(Ordering::Relaxed),
            set_aside: self.set_aside.load(Ordering::Relaxed),
            earlier,
            memory,
            shipped: Vec::new(),
            counted: None,
        }
    }

    /// Sets `record` aside for `why`, with the records sharing its name,
    /// counting each as a warning.
    fn set_aside(&self, record: usize, why: &str) {
        let twins = lock(&self.twins).remove(&record).unwrap_or_default();
        let mut bad = lock(&self.bad);
        for aside in std::iter::once(record).chain(twins) {
            self.set_aside.fetch_add(1, Ordering::Relaxed);
            self.left.fetch_sub(1, Ordering::Relaxed);
            self.stage.advance(1);
            self.panel.warn(1);
            let _ = writeln!(bad, "{} {aside} {why}", self.fingerprint);
        }
    }

    /// What the panel's lines tell of the workers now.
    fn tally(&self) -> Tally {
        let told = self.built.load(Ordering::Relaxed)
            + self.refused.load(Ordering::Relaxed)
            + self.set_aside.load(Ordering::Relaxed);
        Tally {
            left: time_left(
                told,
                self.left.load(Ordering::Relaxed),
                self.began.elapsed(),
            ),
            built: self.built.load(Ordering::Relaxed),
            queued: self.left.load(Ordering::Relaxed),
            refused: self.refused.load(Ordering::Relaxed),
            set_aside: self.set_aside.load(Ordering::Relaxed),
            slots: lock(&self.slots).clone(),
        }
    }
}

/// How long `left` records are likely to take after `told` were told of
/// in `taken`, at that pace; none before ten were, or after none are left.
fn time_left(told: u64, left: u64, taken: Duration) -> Option<Duration> {
    (told >= 10 && left > 0).then(|| taken.mul_f64(f64_of(left) / f64_of(told)))
}

/// `count` as a float, for paces.
#[expect(
    clippy::cast_precision_loss,
    reason = "record counts are far below 2^52"
)]
const fn f64_of(count: u64) -> f64 {
    count as f64
}

/// What the panel's lines tell of the workers: the records built, queued,
/// refused and set aside so far, what each worker is doing, and how long
/// the records queued are likely to take.
#[derive(Debug, Clone, Default)]
struct Tally {
    /// How long the records queued are likely to take, at the pace the
    /// workers have kept; none before they have one.
    left: Option<Duration>,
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
/// Returns an error when the book's folder or its marks cannot be written,
/// or the image cannot build pipelines; one a panel on a console showed as
/// [`Shown`].
fn warm(config: &Config, game: &Prepared, options: Options, shows: Shows<'_>) -> Result<Warmed> {
    let archive = game.game_dir.join(ARCHIVE);
    let card = Card::preferred();
    let face = Face::of(config, game, &card);
    let folder = config.cache_dir().join(BOOK_FOLDER);
    let gpu = ravana_d3d::Gpu::new().ok();
    let translator = crate::translation::fingerprint_on(gpu.as_ref());
    let structures = structures_kept(config.graphics.ray_tracing, |name| std::env::var(name).ok());
    let translator = with_runtime(with_structures(translator, structures), game);
    let fingerprint = fingerprint(game, &translator, &book_source(SAMPLER_ORDER.on()), &card);
    let named = names::key_of(game, &card, SAMPLER_ORDER.on());
    config.create_dir(&folder)?;
    first_samplers(&folder).with_context(|| format!("{}", folder.join(BOOK_SAMPLERS).display()))?;
    let (marks, (done, bad)) = marks_of(&folder, &fingerprint, options.again);
    let total = book_records(&folder.join(BOOK_PIPELINES)).unwrap_or(0);
    let built = (0..total).all(|record| done.contains(&record) || bad.contains(&record));
    let records = total == 0 && options.mode == Mode::Alone;
    let shipped = plans(&folder, (game, &archive), (&translator, &card), options);
    let asked = Order::read(&folder).asked;
    let kept = keep::wanted();
    let books = kept_books(&fingerprint, &marks, &shipped);
    if built
        && !records
        && shipped.iter().all(|plan| {
            plan.current && pending_of(plan, scope_of(plan, options, &asked)).is_empty()
        })
        && (!kept || keep::unkept(&folder, &named, &books).is_empty() && !keep::over_cap(&folder))
        && crate::shaders::all_kept(&config.cache_dir(), gpu.as_ref())
    {
        mark_rt_cores(structures, &folder, &fingerprint);
        let outcome = found(total, (&done, &bad), &shipped);
        return Ok(Warmed::Nothing(outcome, face));
    }
    let places = Places::of(shipped.len(), kept);
    let specs: Vec<Spec> = shipped.iter().map(|plan| plan.source.stage).collect();
    let stages = stages(&specs, kept);
    let (console, alone) = match &shows {
        Shows::Panel { surface, alone } => (matches!(surface, Surface::Console { .. }), *alone),
        Shows::Watched(_) => (false, false),
    };
    let together = options.mode == Mode::BeforePlay;
    let progress = match shows {
        Shows::Panel { surface, .. } => {
            Progress::start(WORDS, &face.context, face.header(), &stages, 2, surface)
        }
        Shows::Watched(hand) => {
            let (progress, watch) =
                Progress::silent(WORDS, &face.context, face.header(), &stages, 2);
            hand(watch);
            progress
        }
    };
    progress.hint(STOPPING);
    let jobs = jobs(options.jobs);
    let lines = [progress.line(0), progress.line(1)];
    show(&Tally::idle(jobs), &lines);
    let naming = names::wanted().then(|| names::Naming::read(&folder, &named));
    let work = Work {
        config,
        game,
        archive,
        fingerprint,
        folder,
        marks,
        done,
        bad,
        jobs,
        options,
        shipped,
        asked,
        structures,
        places,
        quiet: None,
        together,
        set_aside: AtomicU64::new(0),
        planned_book: OnceLock::new(),
        naming,
        named,
    };
    match work.build(&progress, &lines) {
        Ok(outcome) => {
            let lines = progress.end(outcome.ending());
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
/// what the marks of built records hold for and where they are kept, with
/// the book, the records built or set aside before, and what was asked.
struct Work<'a> {
    /// Ravana's configuration.
    config: &'a Config,
    /// The game.
    game: &'a Prepared,
    /// The game's shader archive.
    archive: PathBuf,
    /// What the records are built for, which their marks start with.
    fingerprint: String,
    /// The runtime's pipelines folder, which holds the book.
    folder: PathBuf,
    /// The files the marks of built and set-aside records go in.
    marks: (PathBuf, PathBuf),
    /// The records built before.
    done: HashSet<usize>,
    /// The records set aside before.
    bad: HashSet<usize>,
    /// Processes building at once.
    jobs: usize,
    /// What was asked.
    options: Options,
    /// The books the game's files give, when the warm builds them.
    shipped: Vec<shipped::Plan>,
    /// The keys of the pipelines earlier play asked for, in hex.
    asked: HashSet<String>,
    /// Whether the game it warms for keeps host structures, so its
    /// book's ray programs are built with earlier play's.
    structures: bool,
    /// Where its stages stand on its panel.
    places: Places,
    /// What a warm while the game plays shares with its workers; none for
    /// another warm.
    quiet: Option<during::Quiet>,
    /// Whether every book's pipelines are counted on the pipelines' stage
    /// as one count, as a start shows the warm before play, rather than
    /// each book's on a stage of its own.
    together: bool,
    /// The records set aside by the books built so far, for the one count's
    /// end.
    set_aside: AtomicU64,
    /// The book of created pipelines' share of the one count, once planned.
    planned_book: OnceLock<u64>,
    /// The key the names of pipelines built on this card, driver and image
    /// are kept under, [`names::key_of`].
    named: String,
    /// What the warm knows of the pipelines built by their names; none with
    /// names off.
    naming: Option<names::Naming>,
}

impl Work<'_> {
    /// Translates the shaders, reads the book, and builds the records on
    /// `progress`, keeping its `lines` up to date while the workers build;
    /// what it did. An empty book builds nothing, and no builder starts, as
    /// a builder has no book to read. A warm keeping host structures that
    /// leaves nothing to build marks the RT cores' pipelines built.
    ///
    /// # Errors
    ///
    /// Returns an error when the archive cannot be read, a mark cannot be
    /// written, or the image cannot build pipelines.
    fn build(&self, progress: &Progress, lines: &[Arc<Line>; 2]) -> Result<Outcome> {
        crate::shaders::keep_all(&self.archive, &self.config.cache_dir(), &progress.stage(0))?;
        let written = (1..)
            .zip(&self.shipped)
            .map(|(place, plan)| self.write_book(plan, &progress.stage(place)))
            .collect::<Result<Vec<bool>>>()?;
        let counted = progress.stage(self.places.pipelines);
        if self.together {
            let planned = self.planned(&written);
            let _ = self.planned_book.set(planned.book);
            counted.tell_tenths();
            counted.begin(planned.total);
            counted.reach(planned.done);
        }
        let mut shipped = Vec::new();
        let mut taken = HashSet::new();
        for ((place, plan), written) in (1..).zip(&self.shipped).zip(written) {
            if !written {
                continue;
            }
            let built = self.ship(plan, &progress.stage(place), progress, lines)?;
            if built.is_some() {
                taken.extend(taken_keys(plan, self.options, &self.asked));
            }
            shipped.extend(built);
        }
        let mut outcome = self.book(progress, lines, &taken)?;
        if self.together {
            let (done, total) = counted.amounts();
            outcome.counted = Some((done, total));
            end_count(&counted, self.set_aside.load(Ordering::Relaxed));
        }
        outcome.shipped = shipped;
        if let Some(place) = self.places.library {
            let books = kept_books(&self.fingerprint, &self.marks, &self.shipped);
            let again = keep::over_cap(&self.folder);
            let pipelines = if again {
                keep::built(&books)
            } else {
                keep::unkept(&self.folder, &self.named, &books)
            };
            let group =
                ravana_sys::process::Group::new().context("grouping the build processes")?;
            keep::keep(
                &self.folder,
                (&self.named, &pipelines),
                (&progress.stage(place), again),
                |request| start_request(self.game, self.config, &group, (request, false)),
            )?;
        }
        let done = self.structures && outcome.left() == 0;
        mark_rt_cores(done, &self.folder, &self.fingerprint);
        Ok(outcome)
    }

    /// Records the book when it is empty and the warm records it, reads it,
    /// and builds its records on `progress`, keeping its `lines` up to date
    /// while the workers build; what it did. A record whose key is in
    /// `taken`, a pipeline a book the game's files give built or builds in
    /// this warm, counts as built before and is not built again; counted
    /// with those books, only records play asks for first count among those
    /// built before. An empty book builds nothing, and no builder starts, as
    /// a builder has no book to read.
    ///
    /// # Errors
    ///
    /// Returns an error when the game cannot be started to record the book,
    /// a mark cannot be written, or the image cannot build pipelines.
    fn book(
        &self,
        progress: &Progress,
        lines: &[Arc<Line>; 2],
        taken: &HashSet<String>,
    ) -> Result<Outcome> {
        let recorded = progress.stage(self.places.record);
        let known = book_records(&self.folder.join(BOOK_PIPELINES)).unwrap_or(0);
        if known == 0 && self.options.mode == Mode::Alone {
            record_book(self.config, self.game, &self.folder, &recorded)?;
        } else {
            recorded.kept(known as u64);
        }
        let reading = progress.stage(self.places.book);
        let bytes = book_bytes(&self.folder);
        reading.begin(bytes);
        let total = book_records(&self.folder.join(BOOK_PIPELINES)).unwrap_or(0);
        reading.reach(bytes);
        reading.finish();
        if total == 0 {
            if !self.together {
                progress.stage(self.places.pipelines).short(EMPTY);
            }
            return Ok(Outcome::default());
        }
        let book = book_keys(&self.folder.join(BOOK_PIPELINES)).unwrap_or_default();
        let elsewhere = records_taken(&book, taken);
        let pending: Vec<usize> = (0..total)
            .filter(|record| {
                !self.done.contains(record)
                    && !self.bad.contains(record)
                    && !elsewhere.contains(record)
            })
            .collect();
        let counted_alone = !self.together || self.options.all;
        let before = (0..total)
            .filter(|&record| {
                self.done.contains(&record)
                    || !self.bad.contains(&record) && elsewhere.contains(&record)
            })
            .filter(|&record| {
                counted_alone || book.get(record).is_some_and(|key| self.asked.contains(key))
            })
            .count() as u64;
        let earlier = if self.options.all {
            (0..total)
                .filter(|record| !self.done.contains(record) && self.bad.contains(record))
                .count() as u64
        } else {
            0
        };
        let stage = progress.stage(self.places.pipelines);
        if counted_alone {
            stage.tell_tenths();
            count_from(
                &stage,
                self.together,
                (total as u64, (total - pending.len()) as u64),
            );
        }
        let shared = self.shared(
            progress,
            &stage,
            (None, &self.fingerprint, &self.marks),
            pending.len(),
        )?;
        let (keys, rays) = greet(&shared, total)?;
        let shown = line_up(
            &shared,
            pending,
            (&keys, None, self.structures.then_some(&rays)),
            (before, total),
            self.options.all,
        );
        run_workers(&shared, lines, self.jobs);
        if let Some(why) = lock(&shared.failed).take() {
            bail!(why);
        }
        let outcome = shared.outcome(shown, before, earlier);
        if self.together {
            self.set_aside
                .fetch_add(outcome.set_aside, Ordering::Relaxed);
        } else {
            stage.reach(outcome.built);
            end_count(&stage, outcome.set_aside);
        }
        Ok(outcome)
    }

    /// What the workers of a book share, shown on `stage` of `progress`: a
    /// book the game's files give by its folder's name, or the book of
    /// created pipelines, its records' marks for `fingerprint` going in the
    /// `marks` files, with `left` records to build.
    ///
    /// # Errors
    ///
    /// Returns an error when a marks file cannot be opened or the
    /// processes cannot be grouped.
    fn shared<'s>(
        &'s self,
        progress: &'s Progress,
        stage: &Arc<Stage>,
        (book, fingerprint, marks): (Option<&'static str>, &str, &(PathBuf, PathBuf)),
        left: usize,
    ) -> Result<Shared<'s>> {
        let (done, bad) = marks;
        Ok(Shared {
            game: self.game,
            config: self.config,
            folder: &self.folder,
            book,
            quiet: self.quiet.as_ref(),
            queue: Mutex::new(VecDeque::new()),
            slots: Mutex::new(vec![Slot::Idle; self.jobs]),
            running: AtomicUsize::new(0),
            built: AtomicU64::new(0),
            identical: AtomicU64::new(0),
            refused: AtomicU64::new(0),
            set_aside: AtomicU64::new(0),
            left: AtomicU64::new(left as u64),
            naming: self.naming.as_ref(),
            skips: !self.options.again,
            names: Mutex::new(HashMap::new()),
            twins: Mutex::new(HashMap::new()),
            memory: Mutex::new(Vec::new()),
            fingerprint: fingerprint.to_owned(),
            marks: Mutex::new(append(done, self.options.again)?),
            bad: Mutex::new(append(bad, self.options.again)?),
            slow: Mutex::new(append(&self.folder.join(SLOW_FILE), false)?),
            keys: OnceLock::new(),
            heavy: OnceLock::new(),
            reserved: AtomicU64::new(0),
            stage: Arc::clone(stage),
            together: self.together,
            planned: self.planned_book.get().copied(),
            panel: progress,
            group: ravana_sys::process::Group::new().context("grouping the build processes")?,
            fruitless: AtomicUsize::new(0),
            failed: Mutex::new(None),
            began: Instant::now(),
            handed: AtomicUsize::new(0),
            most: self.options.most.unwrap_or(usize::MAX),
            until: self.options.limit.map(|limit| Instant::now() + limit),
        })
    }

    /// Has the image write the book the game's files give, `plan`, on
    /// `stage` when the game's files changed since it was written: whether
    /// the book is there to build, the stage saying why not. Counted with
    /// the other books, its stage ends here.
    ///
    /// # Errors
    ///
    /// Returns an error when the processes cannot be grouped or its mark
    /// cannot be written.
    fn write_book(&self, plan: &shipped::Plan, stage: &Arc<Stage>) -> Result<bool> {
        if !plan.current {
            stage.open();
            stage.begin(0);
            let group =
                ravana_sys::process::Group::new().context("grouping the build processes")?;
            if let Err(why) = plan
                .write(|request| start_request(self.game, self.config, &group, (request, false)))
            {
                stage.close();
                stage.short(&format!("not written: {why}"));
                return Ok(false);
            }
            plan.mark_written()?;
            stage.close();
        }
        if self.together {
            stage.finish();
        }
        Ok(true)
    }

    /// What a warm whose books are counted together takes in before
    /// anything is built, from the books written, `written`, and the book of
    /// created pipelines: so its one count starts whole, never growing as a
    /// book's turn comes.
    fn planned(&self, written: &[bool]) -> Planned {
        let mut planned = Planned::default();
        let mut taken = HashSet::new();
        for (plan, _) in self
            .shipped
            .iter()
            .zip(written)
            .filter(|(_, written)| **written)
        {
            let scope = scope_of(plan, self.options, &self.asked);
            let (before, earlier) = in_scope(plan, scope);
            let pending = pending_of(plan, scope).len() as u64;
            planned.total += before + earlier + pending;
            planned.done += before + earlier;
            taken.extend(taken_keys(plan, self.options, &self.asked));
        }
        let keys = book_keys(&self.folder.join(BOOK_PIPELINES)).unwrap_or_default();
        let elsewhere = records_taken(&keys, &taken);
        let (before, pending) = book_share(&keys, (&self.done, &self.bad), &elsewhere, &self.asked);
        planned.book = before + pending;
        planned.total += planned.book;
        planned.done += before;
        planned
    }

    /// Builds the records of the book the game's files give, `plan`, not
    /// built or set aside before, every one, or before play only those of a
    /// book built so that earlier play asked for, on `stage` of `progress`,
    /// keeping its `lines` up to date while the workers build; what became
    /// of them.
    ///
    /// # Errors
    ///
    /// Returns an error when a mark cannot be written or the image cannot
    /// build pipelines.
    fn ship(
        &self,
        plan: &shipped::Plan,
        stage: &Arc<Stage>,
        progress: &Progress,
        lines: &[Arc<Line>; 2],
    ) -> Result<Option<shipped::Built>> {
        let total = plan.total();
        let scope = scope_of(plan, self.options, &self.asked);
        let pending = pending_of(plan, scope);
        let (done, bad) = (&plan.done, &plan.bad);
        let before = (0..total).filter(|record| done.contains(record)).count() as u64;
        let earlier = (0..total)
            .filter(|record| !done.contains(record) && bad.contains(record))
            .count() as u64;
        let built = shipped::Built {
            label: plan.source.stage.name,
            ready: before,
            total: total as u64,
            set_aside: earlier,
        };
        let counted = if self.together {
            progress.stage(self.places.pipelines)
        } else {
            stage.tell_tenths();
            Arc::clone(stage)
        };
        let (shown_before, shown_earlier) = if self.together {
            in_scope(plan, scope)
        } else {
            (before, earlier)
        };
        count_from(
            &counted,
            self.together,
            (
                shown_before + shown_earlier + pending.len() as u64,
                shown_before + shown_earlier,
            ),
        );
        if pending.is_empty() {
            if !self.together {
                stage.finish();
            }
            return Ok(Some(built));
        }
        let shared = self.shared(
            progress,
            &counted,
            (Some(plan.source.folder), &plan.fingerprint, &plan.marks),
            pending.len(),
        )?;
        let (keys, _) = greet(&shared, total)?;
        let tiers = book_entries(&plan.folder.join(BOOK_PIPELINES))
            .map(|entries| play_tiers(&entries, &self.asked));
        let shown = line_up(
            &shared,
            pending,
            (&keys, tiers.as_deref(), None),
            (before, total),
            true,
        );
        run_workers(&shared, lines, self.jobs);
        if let Some(why) = lock(&shared.failed).take() {
            bail!(why);
        }
        let outcome = shared.outcome(shown, before, earlier);
        if self.together {
            self.set_aside
                .fetch_add(outcome.set_aside, Ordering::Relaxed);
        } else {
            end_count(stage, outcome.set_aside);
        }
        Ok(Some(shipped::Built {
            ready: outcome.ready(),
            set_aside: outcome.set_aside + earlier,
            ..built
        }))
    }
}

/// What a warm whose books are counted together takes in, planned before
/// anything is built.
#[derive(Debug, Default)]
struct Planned {
    /// The records it takes in.
    total: u64,
    /// Those of them ready before.
    done: u64,
    /// The book of created pipelines' share of `total`.
    book: u64,
}

/// Of the book of created pipelines whose records have the keys in `keys`,
/// those play asks for first, by `asked`: how many are ready, built before
/// by the marks `done` or by another book, `elsewhere`, and how many are
/// left to build, none set aside by `bad`.
fn book_share(
    keys: &[String],
    (done, bad): (&HashSet<usize>, &HashSet<usize>),
    elsewhere: &HashSet<usize>,
    asked: &HashSet<String>,
) -> (u64, u64) {
    let first = |record: usize| keys.get(record).is_some_and(|key| asked.contains(key));
    let ready = |record: usize| {
        done.contains(&record) || !bad.contains(&record) && elsewhere.contains(&record)
    };
    let left = |record: usize| {
        !done.contains(&record) && !bad.contains(&record) && !elsewhere.contains(&record)
    };
    let count = |test: &dyn Fn(usize) -> bool| {
        (0..keys.len())
            .filter(|&record| first(record) && test(record))
            .count() as u64
    };
    (count(&ready), count(&left))
}

/// Starts counting `total` records on `stage`, `done` of them done: a
/// count of its own, or nothing when the books count `together`, as their
/// one count was planned whole before any was built.
fn count_from(stage: &Stage, together: bool, (total, done): (u64, u64)) {
    if !together {
        stage.begin(total);
        stage.reach(done);
    }
}

/// Ends the count on `stage`: short of its work by `set_aside` records set
/// aside, or well.
fn end_count(stage: &Stage, set_aside: u64) {
    if set_aside > 0 {
        stage.short(&format!("{} set aside", progress::grouped(set_aside)));
    } else {
        stage.finish();
    }
}

/// Of the records of `plan`'s book in `scope`, every one when none is
/// given, those built before and those set aside before.
fn in_scope(plan: &shipped::Plan, scope: Option<&HashSet<String>>) -> (u64, u64) {
    let keys = scope.map(|_| book_keys(&plan.folder.join(BOOK_PIPELINES)).unwrap_or_default());
    let within = |record: usize| match (scope, &keys) {
        (Some(scope), Some(keys)) => keys.get(record).is_some_and(|key| scope.contains(key)),
        _ => true,
    };
    let records = || (0..plan.total()).filter(|&record| within(record));
    let done = records()
        .filter(|record| plan.done.contains(record))
        .count();
    let bad = records()
        .filter(|record| !plan.done.contains(record) && plan.bad.contains(record))
        .count();
    (done as u64, bad as u64)
}

/// The keys of the records of `plan`'s book this warm takes in, as
/// `options` scope it with earlier play's `asked`: those built before and
/// those given out now, pipelines the book of created pipelines holds too
/// and need not build again.
fn taken_keys(plan: &shipped::Plan, options: Options, asked: &HashSet<String>) -> HashSet<String> {
    let keys = book_keys(&plan.folder.join(BOOK_PIPELINES)).unwrap_or_default();
    let pending: HashSet<usize> = pending_of(plan, scope_of(plan, options, asked))
        .into_iter()
        .collect();
    keys.into_iter()
        .enumerate()
        .filter(|(record, _)| plan.done.contains(record) || pending.contains(record))
        .map(|(_, key)| key)
        .collect()
}

/// The records whose keys, by record in `keys`, are among `taken`.
fn records_taken(keys: &[String], taken: &HashSet<String>) -> HashSet<usize> {
    keys.iter()
        .enumerate()
        .filter(|(_, key)| taken.contains(key.as_str()))
        .map(|(record, _)| record)
        .collect()
}

/// A book's records' keys, by record, play's tiers of each when given, and the
/// records that count as earlier play's besides, when given.
type Keyed<'a> = (
    &'a [Option<String>],
    Option<&'a [u8]>,
    Option<&'a HashSet<usize>>,
);

/// Puts `pending` in the queue of `shared` in the order earlier play and
/// earlier warms say, or play's `tiers` of each record when given, the slow
/// ones each in a run of its own; the book's records have the keys in
/// `keys`, and the records of `rays`, when given, count as earlier
/// play's. The count the panel shows, as
/// [`scope`] gives it, `before` of `total` built before, every record when
/// `all` is asked.
fn line_up(
    shared: &Shared<'_>,
    pending: Vec<usize>,
    (keys, tiers, rays): Keyed<'_>,
    (before, total): (u64, usize),
    all: bool,
) -> u64 {
    let mut earlier = Order::read(shared.folder);
    if let Some(rays) = rays {
        with_rays(&mut earlier.asked, rays, keys);
    }
    let _ = shared.keys.set(keys.to_vec());
    let (mut order, asked) = earlier.sorted(pending, keys, tiers);
    let shown = scope(&mut order, asked, (before, total), all, shared);
    let (order, asked) = skip_built(shared, (order, asked), &earlier.slow);
    let slow = earlier.slow_records(&order[..asked.min(order.len())], keys);
    *lock(&shared.queue) = if shared.quiet.is_some() {
        order.chunks(FIRST_CHUNK).map(<[usize]>::to_vec).collect()
    } else {
        runs(&order, asked, &slow.keys().copied().collect())
    };
    let _ = shared.heavy.set(slow);
    shown
}

/// Of `order`, the records of `shared`'s book to give out, the first
/// `asked` of them earlier play's, with those whose pipelines were built
/// before taken out, T8 F1: a process of the image names each, made of its
/// kept translations with nothing compiled; a record whose name was built
/// is marked built, found identical; one the PC has no pipeline for is
/// marked refused; of records sharing a name only the first goes out, the
/// others marked as it is told of. The first book of a warm that finds some
/// identical builds up to 20 of them first, the slowest `slow` knows by
/// key first, and drops the names when a fifth of them build slowly, its
/// records then given out. The records left, in order, and how many of
/// them are earlier play's; `order` as it is with names off, or when no
/// process names them.
fn skip_built(
    shared: &Shared<'_>,
    (order, asked): (Vec<usize>, usize),
    slow: &HashMap<String, (u32, u32)>,
) -> (Vec<usize>, usize) {
    let Some(naming) = shared.naming.filter(|_| shared.skips) else {
        return (order, asked);
    };
    if order.is_empty() {
        return (order, asked);
    }
    let book = shared.book.unwrap_or(keep::OWN_BOOK);
    let started = start_serving(
        shared.game,
        shared.config,
        &shared.group,
        shared.quiet.is_some(),
    )
    .and_then(names::Server::of);
    let Ok(mut server) = started else {
        return (order, asked);
    };
    let named = server.names(book, &order);
    let recorded = |record: usize| {
        shared
            .keys
            .get()
            .and_then(|keys| keys.get(record))
            .and_then(Option::as_deref)
            .and_then(|key| slow.get(key))
            .map_or(0, |&(ms, _)| ms)
    };
    let mut probed = HashSet::new();
    if naming.checked().is_none() {
        let found: Vec<usize> = order
            .iter()
            .copied()
            .filter(|record| {
                matches!(named.get(record), Some(names::Named::Name(name)) if naming.built.holds(name))
            })
            .collect();
        if !found.is_empty() {
            let mut slowly = 0;
            server.build(
                book,
                &names::probes(&found, recorded),
                |record, ms, mib, outcome, rest| {
                    shared.told(record, ms, mib, outcome, rest);
                    probed.insert(record);
                    slowly += usize::from(names::slow_probe(ms, recorded(record)));
                },
            );
            naming.check(!names::drops_names(slowly, probed.len()));
        }
    }
    server.end();
    let sorted = names::sort((&order, asked), &named, |name| naming.found(name), &probed);
    for (record, name) in &sorted.identical {
        shared.identical(*record, name);
    }
    for (record, why) in &sorted.refused {
        shared.unbuilt(*record, why);
    }
    *lock(&shared.twins) = sorted.twins;
    *lock(&shared.names) = sorted.names;
    (sorted.left, sorted.asked)
}

/// The count the panel shows: every record when `all` is asked, `total`
/// of them; otherwise `order` cut to its first `asked` records, those
/// earlier play asked for, with the panel's stage and the count left told
/// what that leaves, `before` of them built before.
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
    let shown = before + asked as u64;
    match (shared.together, shared.planned) {
        (true, Some(planned)) => shared.stage.grow(shown.saturating_sub(planned)),
        (true, None) => shared.stage.grow(shown),
        (false, _) => count_from(&shared.stage, false, (shown, before)),
    }
    shared.left.store(asked as u64, Ordering::Relaxed);
    before + asked as u64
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

/// Records the book in `folder` by starting the game once, as `ravana
/// warm` does when it is empty: the prepared image starts as a start from
/// Ravana does, its saves in a temporary folder of their own, and ends
/// itself once the book has taken nothing new for 20 s after the first
/// frame, or after 4 minutes; the records so far shown on `stage`
/// meanwhile. A run past six minutes is ended. The pipelines recorded.
///
/// # Errors
///
/// Returns an error when the game cannot be started.
fn record_book(config: &Config, game: &Prepared, folder: &Path, stage: &Stage) -> Result<u64> {
    stage.open();
    stage.show(RECORDING);
    let saves = std::env::temp_dir().join(format!("ravana-record-saves-{}", std::process::id()));
    std::fs::create_dir_all(&saves).with_context(|| format!("making {}", saves.display()))?;
    let log = config.logs_dir().join(format!(
        "record-{}.log",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_secs())
    ));
    config.create_dir(&config.logs_dir())?;
    let (output, _, _) = crate::run::output(config, game.known);
    let mut command = crate::run::game_command(config, game, output, &log, false);
    command
        .env("RAVANA_RECORD_BOOK", "1")
        .env("RAVANA_PIPELINE_BOOK", "1")
        .env("RAVANA_SAVES", &saves)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut child = command
        .spawn()
        .with_context(|| format!("starting {}", game.image.display()))?;
    let started = Instant::now();
    let pipelines = folder.join(BOOK_PIPELINES);
    loop {
        let count = book_records(&pipelines).unwrap_or(0) as u64;
        stage.reach(count);
        if child.try_wait().ok().flatten().is_some() {
            break;
        }
        if started.elapsed() > MOST_RECORDING {
            let _ = child.kill();
            let _ = child.wait();
            break;
        }
        std::thread::sleep(COUNT_EVERY);
    }
    let _ = std::fs::remove_dir_all(&saves);
    let recorded = book_records(&pipelines).unwrap_or(0) as u64;
    stage.reach(recorded);
    stage.finish();
    Ok(recorded)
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

/// A record of a book as the warm orders it: its key in hex and its
/// stages' shader hashes.
type Entry = (String, Vec<[u8; 32]>);

/// The key and the shader hashes of each whole record of the book's
/// pipelines file at `path`, in order, up to a torn last one; none when it
/// cannot be read. A record is its key, its count of stages, each stage's
/// number and shader hash, and then its state.
fn book_entries(path: &Path) -> Option<Vec<Entry>> {
    let bytes = std::fs::read(path).ok()?;
    let mut entries = Vec::new();
    let mut at = 0_usize;
    while let Some(head) = bytes.get(at..at + 4) {
        let length = u32::from_le_bytes([head[0], head[1], head[2], head[3]]);
        let end = usize::try_from(length)
            .ok()
            .and_then(|length| (at + 4).checked_add(length))?;
        let Some(entry) = bytes.get(at + 4..end) else {
            break;
        };
        let key = entry.get(..16).unwrap_or_default();
        let key = key.iter().fold(String::new(), |mut text, byte| {
            let _ = write!(text, "{byte:02x}");
            text
        });
        let count = entry.get(16).copied().map_or(0, usize::from);
        let shaders = (0..count)
            .filter_map(|stage| {
                let from = 17 + stage * 33 + 1;
                entry.get(from..from + 32)?.try_into().ok()
            })
            .collect();
        entries.push((key, shaders));
        at = end;
    }
    Some(entries)
}

/// The key of each whole record of the book's pipelines file at `path`,
/// in hex, in order; none when it cannot be read.
fn book_keys(path: &Path) -> Option<Vec<String>> {
    book_entries(path).map(|entries| entries.into_iter().map(|(key, _)| key).collect())
}

/// Each of `entries`' place in play's order: 0 for those earlier play
/// asked for, by their keys in `asked`, 1 for those sharing a shader with
/// one of them, as the scenes after the ones played draw much as they did,
/// and 2 for the rest.
fn play_tiers(entries: &[Entry], asked: &HashSet<String>) -> Vec<u8> {
    let played: HashSet<&[u8; 32]> = entries
        .iter()
        .filter(|(key, _)| asked.contains(key))
        .flat_map(|(_, shaders)| shaders)
        .collect();
    entries
        .iter()
        .map(|(key, shaders)| {
            if asked.contains(key) {
                0
            } else if shaders.iter().any(|shader| played.contains(shader)) {
                1
            } else {
                2
            }
        })
        .collect()
}

/// Where a warm of the book says its records come from, for its
/// fingerprint: the book, and whether the runtime makes its static
/// samplers in one order, `ordered`, as a pipeline the driver keeps holds
/// its samplers' places in that order.
fn book_source(ordered: bool) -> String {
    samplers_source("book", ordered)
}

/// Where records come from for a warm's fingerprint, `start`, and whether
/// the runtime makes its static samplers in one order, `ordered`. Not the
/// list itself: it only grows, a sampler met later taking the line after
/// the last, so every sampler keeps its place and a pipeline built with a
/// shorter list holds the same places in a longer one.
fn samplers_source(start: &str, ordered: bool) -> String {
    if ordered {
        format!("{start}\nstatic samplers in one order")
    } else {
        start.to_owned()
    }
}

/// Gives the pipelines folder `folder` the static samplers' list a home
/// starts with, [`FIRST_SAMPLERS`], when it has none.
///
/// # Errors
///
/// When the list cannot be written.
fn first_samplers(folder: &Path) -> std::io::Result<()> {
    let path = folder.join(BOOK_SAMPLERS);
    if path.exists() {
        return Ok(());
    }
    std::fs::write(path, FIRST_SAMPLERS)
}

/// The bytes the book in `folder` holds, its pipelines and its shaders.
fn book_bytes(folder: &Path) -> u64 {
    [BOOK_PIPELINES, BOOK_SHADERS]
        .iter()
        .map(|name| std::fs::metadata(folder.join(name)).map_or(0, |meta| meta.len()))
        .sum()
}

/// Whether the game a warm builds for keeps host structures, so lifts the
/// listed programs' walks and keeps the hit resolves: ray tracing asked
/// on the card's hardware, by `RAVANA_RAY_TRACING` where Ravana's own
/// environment, as `variable` reads it, sets it, else by the settings'
/// `configured`, or `RAVANA_HOST_STRUCTURES=1` with ray tracing not off,
/// as the game's own rule takes them.
fn structures_kept(configured: RayTracing, variable: impl Fn(&str) -> Option<String>) -> bool {
    let asked = variable("RAVANA_RAY_TRACING")
        .and_then(|text| text.parse::<RayTracing>().ok())
        .unwrap_or(configured);
    let host = variable("RAVANA_HOST_STRUCTURES").as_deref() == Some("1");
    asked == RayTracing::Hardware || host && asked != RayTracing::Off
}

/// Whether ray tracing on the RT cores has had its pipelines built in
/// `config`'s home: a warm keeping host structures, as that mode keeps
/// them, has left nothing to build there, so a start in it no longer
/// builds them all first.
pub(crate) fn rt_cores_warmed(config: &Config) -> bool {
    config
        .cache_dir()
        .join(BOOK_FOLDER)
        .join(RT_CORES_MARK)
        .is_file()
}

/// Marks in `folder` that a warm keeping host structures left nothing to
/// build for `fingerprint`, when it did, `done`; a mark that cannot be
/// written leaves the launch screen saying their first start builds them.
fn mark_rt_cores(done: bool, folder: &Path, fingerprint: &str) {
    if done {
        let _ = std::fs::write(folder.join(RT_CORES_MARK), format!("{fingerprint}\n"));
    }
}

/// The `translator`'s fingerprint as a warm's marks take it: with host
/// structures `kept`, marked so, since the lifted programs and the hit
/// resolves make other pipelines, so each mode keeps marks of its own and
/// the first start in a mode builds its early pipelines before play;
/// without, as it is, so the marks kept before stand.
fn with_structures(translator: String, kept: bool) -> String {
    if kept {
        translator + "\nhost structures"
    } else {
        translator
    }
}

/// What a warm with nothing to build found: the `total` records of the
/// book of created pipelines, those built before by `done` and those set
/// aside before by `bad`, and the books the game's files give, `shipped`.
fn found(
    total: usize,
    (done, bad): (&HashSet<usize>, &HashSet<usize>),
    shipped: &[shipped::Plan],
) -> Outcome {
    Outcome {
        total: total as u64,
        before: (0..total).filter(|record| done.contains(record)).count() as u64,
        earlier: (0..total)
            .filter(|record| !done.contains(record) && bad.contains(record))
            .count() as u64,
        shipped: shipped.iter().map(shipped::Plan::found).collect(),
        ..Outcome::default()
    }
}

/// The `translator`'s fingerprint as a warm's marks take it with names on:
/// with the runtime beside `game`'s image, which makes the root signatures
/// and states its pipelines' names are made of, so a new runtime names each
/// record again, with nothing compiled, and builds only the pipelines whose
/// names it changed; with names off, as it is.
fn with_runtime(translator: String, game: &Prepared) -> String {
    if names::wanted() {
        format!("{translator}\nruntime {}", names::runtime_of(game))
    } else {
        translator
    }
}

/// What the marks of records built on `card` for `game` hold for: the
/// `translator`'s fingerprint, the card and its driver, the program the
/// driver keeps them for, and where the records come from, `source`: the
/// book; as 16 hex digits.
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

/// What earlier play said of the pipelines: the keys of those its draws
/// asked for, from the runtime's early list, with those a new game's first
/// minutes ask for, and how long its runs and earlier warms took to build
/// the slow ones.
#[derive(Debug, Default)]
struct Order {
    /// Keys draws asked for, in hex.
    asked: HashSet<String>,
    /// The longest an earlier warm took to build each slow pipeline, in
    /// milliseconds, and the most memory it took, in MiB, by key in hex.
    slow: HashMap<String, (u32, u32)>,
}

impl Order {
    /// What the runtime's pipelines folder `folder` says of earlier play:
    /// the keys its draws asked for, with [`FIRST_PIPELINES`], and how long
    /// its runs and earlier warms took to build the slow ones.
    fn read(folder: &Path) -> Self {
        let lines = |file: &str| std::fs::read_to_string(folder.join(file)).unwrap_or_default();
        Self {
            asked: lines(BOOK_EARLY)
                .lines()
                .chain(FIRST_PIPELINES.lines())
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .map(str::to_owned)
                .collect(),
            slow: slow_of(&lines(SLOW_FILE)),
        }
    }

    /// Those of `records` an earlier warm took long to build, with the
    /// memory their builds took at most, in bytes; the records have the
    /// keys in `keys`.
    fn slow_records(&self, records: &[usize], keys: &[Option<String>]) -> HashMap<usize, u64> {
        records
            .iter()
            .filter_map(|&record| {
                let key = keys.get(record)?.as_deref()?;
                let (_, mib) = self.slow.get(key)?;
                Some((record, u64::from(*mib) << 20))
            })
            .collect()
    }

    /// `records` in the order to build them: those earlier play asked for
    /// first, then the rest, or by `tiers` of each record when given, the
    /// slowest to build first within each and then in record order; and how
    /// many come first, earlier play's or the first tier's. The records have
    /// the keys in `keys`.
    fn sorted(
        &self,
        mut records: Vec<usize>,
        keys: &[Option<String>],
        tiers: Option<&[u8]>,
    ) -> (Vec<usize>, usize) {
        let rank = |record: usize| {
            let key = keys.get(record).and_then(Option::as_deref);
            let asked = key.is_some_and(|key| self.asked.contains(key));
            let tier = tiers.map_or(u8::from(!asked), |tiers| {
                tiers.get(record).copied().unwrap_or(u8::MAX)
            });
            let slow = key
                .and_then(|key| self.slow.get(key))
                .map_or(0, |&(ms, _)| ms);
            (tier, Reverse(slow))
        };
        records.sort_by_cached_key(|&record| (rank(record), record));
        let asked = records
            .iter()
            .take_while(|&&record| rank(record).0 == 0)
            .count();
        (records, asked)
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

/// The variables a warm's process takes for `config`'s `[graphics]`
/// settings, spec 15 3.1.1: the game's own, by the game's rule, the
/// upscaling left to Ravana and the frame generation the card makes, as a
/// start resolves them, those that
/// Ravana's own environment, as `set` says of each, does not set, so that
/// the warm builds what the game runs.
fn warm_environment(config: &Config, set: impl Fn(&str) -> bool) -> Vec<(&'static str, String)> {
    let (series, dlss, card_bytes) = crate::run::dlss_facts(config);
    crate::run::unset(config.graphics.environment(series, dlss, card_bytes), set)
}

/// A process of the image building `records`, or telling the keys of the
/// book's records when there are none, told where Ravana's home, its
/// settings file and the game are, and given the `[graphics]` settings'
/// variables, [`warm_environment`], where Ravana's own environment does not
/// set them, so that it builds what the game will run.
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
    let request = match shared.book {
        Some(book) => format!("{book}:{request}"),
        None => request,
    };
    start_request(
        shared.game,
        shared.config,
        &shared.group,
        (&request, shared.quiet.is_some()),
    )
}

/// The books the game's files give under the runtime's pipelines folder
/// `folder` for `game`, whose shader archive is at `archive`, built on
/// `card` by the translator of fingerprint `translator`, as `options` ask;
/// none with `RAVANA_WARM_SHIPPED=0`.
fn plans(
    folder: &Path,
    (game, archive): (&Prepared, &Path),
    (translator, card): (&str, &Card),
    options: Options,
) -> Vec<shipped::Plan> {
    if !shipped::wanted() {
        return Vec::new();
    }
    shipped::SOURCES
        .iter()
        .map(|&source| {
            shipped::Plan::of(
                (source, folder),
                (game, archive),
                (translator, card),
                (SAMPLER_ORDER.on(), options.again),
            )
        })
        .collect()
}

/// The books whose built pipelines the warm keeps in the library: the book
/// of created pipelines, whose marks for `fingerprint` go in the first of
/// `marks`, and the books the game's files give, `shipped`, that the warm
/// builds.
fn kept_books(
    fingerprint: &str,
    marks: &(PathBuf, PathBuf),
    shipped: &[shipped::Plan],
) -> Vec<keep::Book> {
    let own = keep::Book {
        name: keep::OWN_BOOK,
        fingerprint: fingerprint.to_owned(),
        marks: marks.0.clone(),
    };
    std::iter::once(own)
        .chain(shipped.iter().map(|plan| keep::Book {
            name: plan.source.folder,
            fingerprint: plan.fingerprint.clone(),
            marks: plan.marks.0.clone(),
        }))
        .collect()
}

/// The keys of the pipelines `plan`'s book is built for: those earlier
/// play asked for, `asked`, before play for a book built so, as `options`
/// say of it; none, every one, otherwise.
fn scope_of<'a>(
    plan: &shipped::Plan,
    options: Options,
    asked: &'a HashSet<String>,
) -> Option<&'a HashSet<String>> {
    (plan.source.asked_before_play && options.mode == Mode::BeforePlay && !options.all)
        .then_some(asked)
}

/// The records of `plan`'s book not built or set aside before, in order,
/// only those whose keys `scope` holds when it is given.
fn pending_of(plan: &shipped::Plan, scope: Option<&HashSet<String>>) -> Vec<usize> {
    let total = plan.total();
    let keys = scope.map(|_| book_keys(&plan.folder.join(BOOK_PIPELINES)).unwrap_or_default());
    (0..total)
        .filter(|record| !plan.done.contains(record) && !plan.bad.contains(record))
        .filter(|&record| match (scope, &keys) {
            (Some(scope), Some(keys)) => keys.get(record).is_some_and(|key| scope.contains(key)),
            _ => true,
        })
        .collect()
}

/// A process of `game`'s image asked `request`, told where Ravana's home,
/// its settings file in `config` and the game are, given the `[graphics]`
/// settings' variables, [`warm_environment`], where Ravana's own
/// environment does not set them, and told to run on the efficiency cores
/// at their lowest clocks when `quiet`, in `group`.
///
/// # Errors
///
/// Returns an error when it cannot be started.
fn start_request(
    game: &Prepared,
    config: &Config,
    group: &ravana_sys::process::Group,
    (request, quiet): (&str, bool),
) -> Result<Child> {
    let child = request_command(game, config, (request, quiet))
        .spawn()
        .with_context(|| format!("starting {}", game.image.display()))?;
    let _ = group.add(&child);
    Ok(child)
}

/// The command of a process of `game`'s image asked `request`, as
/// [`start_request`] starts it, its standard input closed.
fn request_command(game: &Prepared, config: &Config, (request, quiet): (&str, bool)) -> Command {
    let mut command = Command::new(&game.image);
    match &config.source {
        Some(source) => command.env("RAVANA_CONFIG", source),
        None => command.env_remove("RAVANA_CONFIG"),
    };
    command
        .current_dir(&game.game_dir)
        .env("RAVANA_WARM", request)
        .env("RAVANA_WARM_QUIET", if quiet { "1" } else { "0" })
        .env("RAVANA_HOME", &config.home)
        .env("RAVANA_GAME_DIR", &game.game_dir)
        .env("RAVANA_CONSOLE", config.console.key())
        .envs(warm_environment(config, |variable| {
            std::env::var_os(variable).is_some()
        }))
        .env_remove("RAVANA_LOG_FILE")
        .env_remove(ravana_core::relay::ENV)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(IDLE_PRIORITY_CLASS | CREATE_NO_WINDOW);
    command
}

/// A process of `game`'s image serving requests from its standard input,
/// started as [`start_request`] starts one, in `group`: on every logical
/// processor, or quietly on [`during::JOBS`] threads when `quiet`.
///
/// # Errors
///
/// Returns an error when it cannot be started.
fn start_serving(
    game: &Prepared,
    config: &Config,
    group: &ravana_sys::process::Group,
    quiet: bool,
) -> Result<Child> {
    let mut command = request_command(game, config, ("serve", quiet));
    command.stdin(Stdio::piped());
    if quiet {
        command.env("RAVANA_WARM_THREADS", during::JOBS.to_string());
    }
    let child = command
        .spawn()
        .with_context(|| format!("starting {}", game.image.display()))?;
    let _ = group.add(&child);
    Ok(child)
}

/// Has a first process tell how many records the book holds and each
/// one's key before the others start, so an image that cannot build
/// pipelines stops the warm at once; `total` is the records counted here.
/// The keys, by record. The book may have grown since it was counted here,
/// or end sooner for an entry the runtime cannot read, so its count is not
/// held against it: records past what the process knows are refused as
/// they come.
///
/// # Errors
///
/// Returns an error when the image does not answer as a pipeline builder.
fn greet(shared: &Shared<'_>, total: usize) -> Result<(Vec<Option<String>>, HashSet<usize>)> {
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
    match counted {
        Some(_) if status.is_some_and(|status| status.success()) => {
            Ok(keys_of(&told.unwrap_or_default(), total))
        }
        _ => bail!(
            "the game image did not answer as a pipeline builder; its runtime may be older than \
             this launcher"
        ),
    }
}

/// The keys a builder `told`, by record, of the `total` counted here, and
/// the records it marked as its ray programs: lines of `key <n> <key>`,
/// with `rays` after for those, records past `total` left out.
fn keys_of(told: &str, total: usize) -> (Vec<Option<String>>, HashSet<usize>) {
    let mut keys = vec![None; total];
    let mut rays = HashSet::new();
    for line in told.lines() {
        let mut words = line.split(' ');
        if let (Some("key"), Some(Ok(record)), Some(key)) = (
            words.next(),
            words.next().map(str::parse::<usize>),
            words.next(),
        ) && let Some(slot) = keys.get_mut(record)
        {
            *slot = Some(key.to_owned());
            if words.next() == Some("rays") {
                rays.insert(record);
            }
        }
    }
    (keys, rays)
}

/// Adds to `asked`, the keys earlier play asked for, those of the records
/// of `rays` as `keys` gives them, so they are built with earlier play's.
fn with_rays(asked: &mut HashSet<String>, rays: &HashSet<usize>, keys: &[Option<String>]) {
    asked.extend(
        rays.iter()
            .filter_map(|&record| keys.get(record).cloned().flatten()),
    );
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
                let due = shared.until.is_some_and(|until| Instant::now() >= until)
                    || shared.quiet.is_some_and(during::Quiet::stopped);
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
    let mut counts = vec![
        quiet("built "),
        count(Tone::Done, tally.built),
        quiet(" · queued "),
        count(Tone::Plain, tally.queued),
        quiet(" · refused "),
        count(Tone::Warning, tally.refused),
        quiet(" · set aside "),
        count(Tone::Failed, tally.set_aside),
    ];
    if let Some(left) = tally.left {
        counts.push(quiet(" · about "));
        counts.push(plain(progress::duration(left)));
        counts.push(quiet(" left"));
    }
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
    use std::time::{Duration, Instant};

    use ravana_core::panel::{COLOURED, NARROWEST, PLAIN, Piece, visible_width};
    use ravana_core::progress::Spec;
    use ravana_core::sheet::{Row, Sheet};

    use super::{
        BOOK_EARLY, BOOK_FOLDER, BOOK_PIPELINES, BOOK_SAMPLERS, BOOK_SHADERS, CHUNK,
        FIRST_PIPELINES, FIRST_SAMPLERS, Face, Order, Outcome, Places, SLOW_FILE, Slot, Tally,
        book_bytes, book_entries, book_keys, book_records, book_share, book_source, crashed,
        first_samplers, fits, keys_of, mark_rt_cores, nothing_sheet, play_tiers, records_taken,
        rt_cores_warmed, runs, samplers_source, shipped, slow_of, stages, structures_kept,
        tally_rows, time_left, warm_environment, with_rays, with_structures,
    };
    use crate::guard::WIDEST;

    /// The game a warm builds for keeps host structures with ray tracing on
    /// the card's hardware, Ravana's own environment asking over the
    /// settings, or with `RAVANA_HOST_STRUCTURES=1` and ray tracing not
    /// off; its marks are then kept under a fingerprint of their own, so
    /// the first start in that mode builds its pipelines before play, and
    /// without, under the fingerprint they had.
    #[test]
    fn marks_are_kept_per_ray_tracing_mode() {
        use ravana_core::graphics::RayTracing;

        let none = |_: &str| None;
        assert!(structures_kept(RayTracing::Hardware, none));
        assert!(!structures_kept(RayTracing::Off, none));
        assert!(!structures_kept(RayTracing::Software, none));
        let asked = |text: &'static str| {
            move |name: &str| (name == "RAVANA_RAY_TRACING").then(|| text.to_owned())
        };
        assert!(structures_kept(RayTracing::Off, asked("hardware")));
        assert!(!structures_kept(RayTracing::Hardware, asked("off")));
        assert!(structures_kept(RayTracing::Hardware, asked("wrong")));
        let host = |name: &str| (name == "RAVANA_HOST_STRUCTURES").then(|| String::from("1"));
        assert!(structures_kept(RayTracing::Software, host));
        assert!(!structures_kept(RayTracing::Off, host));
        let translator = String::from("build card switches");
        assert_eq!(with_structures(translator.clone(), false), translator);
        assert_ne!(with_structures(translator.clone(), true), translator);
    }

    /// A home reads its RT cores' pipelines unbuilt until a warm keeping
    /// host structures that left nothing to build marks its pipelines
    /// folder, then built, the mark holding the fingerprint built for; a
    /// warm with more left marks nothing, and a folder that is not there
    /// takes no mark and reads unbuilt still.
    #[test]
    fn rt_cores_read_warmed_once_marked() {
        let home = tempfile::tempdir().unwrap();
        let config = crate::launch::model::tests::config(home.path().to_path_buf());
        let folder = config.cache_dir().join(BOOK_FOLDER);
        mark_rt_cores(true, &folder, "0123456789abcdef");
        assert!(!rt_cores_warmed(&config));
        std::fs::create_dir_all(&folder).unwrap();
        mark_rt_cores(false, &folder, "0123456789abcdef");
        assert!(!rt_cores_warmed(&config));
        mark_rt_cores(true, &folder, "0123456789abcdef");
        assert!(rt_cores_warmed(&config));
        let marked = std::fs::read_dir(&folder).unwrap().next().unwrap().unwrap();
        assert_eq!(
            std::fs::read_to_string(marked.path()).unwrap(),
            "0123456789abcdef\n"
        );
    }

    /// A builder's keys are read by record with the ray programs it marks,
    /// records past the count left out, and where host structures are
    /// kept the ray programs' keys join earlier play's.
    #[test]
    fn ray_programs_join_earlier_play() {
        let told = "warm 3\nkey 0 aa\nkey 1 bb rays\nkey 2 cc\nkey 5 ff rays\nother";
        let (keys, rays) = keys_of(told, 3);
        assert_eq!(
            keys,
            [Some("aa"), Some("bb"), Some("cc")].map(|key| key.map(str::to_owned))
        );
        assert_eq!(rays, HashSet::from([1]));
        let mut asked = HashSet::from([String::from("aa")]);
        with_rays(&mut asked, &rays, &keys);
        assert_eq!(
            asked,
            HashSet::from([String::from("aa"), String::from("bb")])
        );
    }

    /// Case 77 of spec 15, the environment's part: a warm's process takes
    /// the `[graphics]` settings' variables as the game does, ray tracing
    /// asked as hardware giving `RAVANA_RAY_TRACING=hardware`, and a
    /// `RAVANA_RAY_TRACING` already set in Ravana's own environment wins.
    #[test]
    fn warms_take_the_graphics_settings() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("ravana.toml");
        std::fs::write(&file, "[graphics]\nray_tracing = \"hardware\"\n").unwrap();
        let config = ravana_core::Config::load(&ravana_core::ConfigOverrides {
            config_file: Some(file),
            home: Some(folder.path().to_path_buf()),
            ..ravana_core::ConfigOverrides::default()
        })
        .unwrap();
        let given = warm_environment(&config, |_| false);
        assert!(given.contains(&("RAVANA_RAY_TRACING", String::from("hardware"))));
        assert!(given.contains(&("RAVANA_FRAME_GENERATION", String::from("off"))));
        let kept = warm_environment(&config, |variable| variable == "RAVANA_RAY_TRACING");
        assert!(
            kept.iter()
                .all(|(variable, _)| *variable != "RAVANA_RAY_TRACING")
        );
    }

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

    /// Those earlier play asked for come first, then the rest in record
    /// order, records without a key last among them.
    #[test]
    fn earlier_play_orders_the_warm() {
        let order = Order {
            asked: HashSet::from([String::from("p2")]),
            slow: HashMap::new(),
        };
        let keys = vec![Some(String::from("p0")), None, Some(String::from("p2"))];
        assert_eq!(order.sorted(vec![0, 1, 2], &keys, None), (vec![2, 0, 1], 1));
    }

    /// Within those earlier play asked for, the slowest builds go first,
    /// and the records an earlier warm found slow are told apart.
    #[test]
    fn slow_builds_go_first() {
        let order = Order {
            asked: HashSet::from([String::from("p0"), String::from("p1"), String::from("p3")]),
            slow: HashMap::from([
                (String::from("p1"), (4000, 9000)),
                (String::from("p3"), (1500, 0)),
                (String::from("p4"), (9000, 1)),
            ]),
        };
        let keys: Vec<Option<String>> = (0..5).map(|key| Some(format!("p{key}"))).collect();
        let (records, asked) = order.sorted(vec![0, 1, 2, 3, 4], &keys, None);
        assert_eq!(records, vec![1, 3, 0, 4, 2]);
        assert_eq!(asked, 3);
        assert_eq!(
            order.slow_records(&records[..asked], &keys),
            HashMap::from([(1, 9000 << 20), (3, 0)])
        );
    }

    /// The book's records are counted by the lengths they start with, a
    /// torn last one left out and an empty book counting none, a book not
    /// there none at all; its bytes are both files'.
    #[test]
    fn counts_the_book() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join(BOOK_PIPELINES);
        assert_eq!(book_records(&path), None);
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
        std::fs::write(&path, &bytes[..whole + 2]).unwrap();
        assert_eq!(book_records(&path), Some(3));
        std::fs::write(&path, []).unwrap();
        assert_eq!(book_records(&path), Some(0));
        std::fs::write(&path, [1, 0, 0, 0, 4]).unwrap();
        std::fs::write(folder.path().join(BOOK_SHADERS), [0; 40]).unwrap();
        assert_eq!(book_bytes(folder.path()), 45);
    }

    /// Play's order: what earlier play asked for, then what shares a
    /// shader with it, then the rest; a record's shaders are read from its
    /// entry after its key and count of stages.
    #[test]
    fn the_pack_follows_play() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join(BOOK_PIPELINES);
        let mut bytes = Vec::new();
        for (key, shaders) in [(1_u8, vec![7_u8, 8]), (2, vec![8, 9]), (3, vec![5])] {
            let mut entry = vec![key; 16];
            entry.push(u8::try_from(shaders.len()).unwrap());
            for (stage, shader) in shaders.iter().enumerate() {
                entry.push(u8::try_from(stage).unwrap());
                entry.extend([*shader; 32]);
            }
            entry.push(0);
            bytes.extend(u32::try_from(entry.len()).unwrap().to_le_bytes());
            bytes.extend(entry);
        }
        std::fs::write(&path, &bytes).unwrap();
        let entries = book_entries(&path).unwrap();
        assert_eq!(entries[1].1, vec![[8; 32], [9; 32]]);
        let asked = HashSet::from(["01".repeat(16)]);
        assert_eq!(play_tiers(&entries, &asked), [0, 1, 2]);
        assert_eq!(play_tiers(&entries, &HashSet::new()), [2, 2, 2]);
    }

    /// The time left is the time taken so far for the records told of, as
    /// many times over as are left; none before ten were told of, or with
    /// none left.
    #[test]
    fn tells_the_time_left() {
        let minute = Duration::from_secs(60);
        assert_eq!(time_left(100, 300, minute), Some(Duration::from_secs(180)));
        assert_eq!(time_left(9, 300, minute), None);
        assert_eq!(time_left(100, 0, minute), None);
    }

    /// Each whole record's key is its entry's first 16 bytes in hex, in
    /// order, a torn last record left out; a book not there has none.
    #[test]
    fn reads_the_books_keys() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join(BOOK_PIPELINES);
        assert_eq!(book_keys(&path), None);
        let mut bytes = Vec::new();
        for byte in [0xAB_u8, 0x01] {
            bytes.extend(20_u32.to_le_bytes());
            bytes.extend([byte; 16]);
            bytes.extend([0; 4]);
        }
        bytes.extend(20_u32.to_le_bytes());
        bytes.extend([0xCD; 10]);
        std::fs::write(&path, &bytes).unwrap();
        assert_eq!(
            book_keys(&path),
            Some(vec!["ab".repeat(16), "01".repeat(16)])
        );
    }

    /// A warm's marks hold whether the samplers are made in one order,
    /// not for the list as it stands: a sampler more keeps every other's
    /// place, so marks made with a shorter list hold for a longer one.
    #[test]
    fn the_marks_hold_as_the_sampler_list_grows() {
        assert_eq!(book_source(false), "book");
        assert_eq!(book_source(true), "book\nstatic samplers in one order");
        let shipped = samplers_source("shipped 1 abc 10 20", true);
        assert!(shipped.starts_with("shipped 1 abc 10 20\n"));
        assert_eq!(
            samplers_source("shipped 1 abc 10 20", false),
            "shipped 1 abc 10 20"
        );
    }

    /// A home with no sampler list starts with the one Ravana carries, a
    /// line a sampler as the runtime writes them; a list of its own stays.
    #[test]
    fn a_home_starts_with_the_samplers_play_meets() {
        let folder = tempfile::tempdir().unwrap();
        first_samplers(folder.path()).unwrap();
        let given = std::fs::read_to_string(folder.path().join(BOOK_SAMPLERS)).unwrap();
        assert_eq!(given, FIRST_SAMPLERS);
        assert!(given.lines().count() > 10);
        assert!(given.lines().all(|line| line.split(' ').count() == 10));
        let own = "15 3 3 1 0 10 4 2 0 0\n";
        std::fs::write(folder.path().join(BOOK_SAMPLERS), own).unwrap();
        first_samplers(folder.path()).unwrap();
        assert_eq!(
            std::fs::read_to_string(folder.path().join(BOOK_SAMPLERS)).unwrap(),
            own
        );
    }

    /// The pipelines play asks for on any PC are keys of 32 hex digits, one
    /// a line, and every home asks for them besides its own early list.
    #[test]
    fn every_home_asks_for_the_first_minutes_pipelines() {
        let first: Vec<&str> = FIRST_PIPELINES.lines().collect();
        assert!(first.len() > 1000);
        assert!(
            first
                .iter()
                .all(|key| key.len() == 32 && key.bytes().all(|byte| byte.is_ascii_hexdigit()))
        );
        let empty = tempfile::tempdir().unwrap();
        let asked = Order::read(empty.path()).asked;
        assert_eq!(asked.len(), first.len());
        assert!(first.iter().all(|key| asked.contains(*key)));
    }

    /// The two pipelines a run made in play for 2.8 and 2.3 s, holding its
    /// frames for 1.5 s and 0.8 s, records of the pack and of the book of
    /// created pipelines that no earlier play in its home had asked for, are
    /// asked for by every home, and a warm before play of a home whose book
    /// holds them builds them among earlier play's, first.
    #[test]
    fn the_pipelines_play_made_late_are_warmed() {
        let made = [
            "a629722848e986c322d71a2038e9d6ef",
            "aba784be6bc92c18939cdc0bb05d9804",
        ];
        let home = tempfile::tempdir().unwrap();
        let order = Order::read(home.path());
        assert!(made.iter().all(|key| order.asked.contains(*key)));
        let keys: Vec<Option<String>> = [
            "00000000000000000000000000000001",
            made[0],
            "00000000000000000000000000000002",
            made[1],
        ]
        .map(|key| Some(key.to_owned()))
        .to_vec();
        let (sorted, asked) = order.sorted(vec![0, 1, 2, 3], &keys, None);
        assert_eq!(asked, 2);
        let mut first = sorted[..asked].to_vec();
        first.sort_unstable();
        assert_eq!(first, [1, 3]);
    }

    /// The book of created pipelines' share of the one count holds only
    /// records play asks for first: those ready, built before or by another
    /// book unless set aside, and those left to build.
    #[test]
    fn the_book_counts_only_what_play_asks_for_first() {
        let keys: Vec<String> = ["a", "b", "c", "d", "e", "f"]
            .iter()
            .map(|key| key.repeat(32))
            .collect();
        let asked: HashSet<String> = ["a", "b", "c", "d", "e"]
            .iter()
            .map(|key| key.repeat(32))
            .collect();
        let done = HashSet::from([0]);
        let bad = HashSet::from([2]);
        let elsewhere = HashSet::from([1, 2, 5]);
        assert_eq!(book_share(&keys, (&done, &bad), &elsewhere, &asked), (2, 2));
    }

    /// A record of the book of created pipelines whose key a book the
    /// game's files give took in is that pipeline, built there: found by
    /// key, whatever its record.
    #[test]
    fn records_built_by_another_book_are_found_by_key() {
        let keys = ["a".repeat(32), "b".repeat(32), "c".repeat(32)];
        let taken = HashSet::from(["c".repeat(32), "d".repeat(32)]);
        assert_eq!(records_taken(&keys, &taken), HashSet::from([2]));
        assert!(records_taken(&keys, &HashSet::new()).is_empty());
    }

    /// The stages of the books the game's files give come after the
    /// shaders' when the warm builds them, the compute pipelines' first,
    /// the others after them, and the library's last when the warm keeps
    /// what it built there; without them the stages stand as before.
    #[test]
    fn the_compute_stage_follows_the_shaders() {
        let compute = [shipped::COMPUTE.stage];
        let both = [shipped::COMPUTE.stage, shipped::PACK.stage];
        let names = |shipped: &[Spec], kept| {
            stages(shipped, kept)
                .iter()
                .map(|stage| stage.name)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            names(&[], false),
            ["shaders", "record", "book", "pipelines"]
        );
        assert_eq!(
            names(&compute, true),
            [
                "shaders",
                "compute",
                "record",
                "book",
                "pipelines",
                "library"
            ]
        );
        assert_eq!(
            names(&both, true),
            [
                "shaders",
                "compute",
                "graphics",
                "record",
                "book",
                "pipelines",
                "library"
            ]
        );
        assert_eq!(
            Places::of(2, true),
            Places {
                shipped: 2,
                record: 3,
                book: 4,
                pipelines: 5,
                library: Some(6),
            }
        );
        assert_eq!(
            Places::of(0, true),
            Places {
                shipped: 0,
                record: 1,
                book: 2,
                pipelines: 3,
                library: Some(4),
            }
        );
        assert_eq!(Places::of(1, false).library, None);
    }

    /// The runtime's early list orders a warm of its book, blank lines left
    /// out; its slow list, written by its runs without memory and by warms
    /// with it, keeps the longest and the most of each key.
    #[test]
    fn the_book_is_ordered_by_its_history() {
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(folder.path().join(BOOK_EARLY), "k1\n\n k3 \n").unwrap();
        std::fs::write(
            folder.path().join(SLOW_FILE),
            "k3 1200\nk3 1100 640\nk4 2500\nk5 x\n",
        )
        .unwrap();
        let order = Order::read(folder.path());
        assert!(order.asked.contains("k1") && order.asked.contains("k3"));
        assert_eq!(order.asked.len(), 2 + FIRST_PIPELINES.lines().count());
        assert_eq!(
            order.slow,
            HashMap::from([
                (String::from("k3"), (1200, 640)),
                (String::from("k4"), (2500, 0))
            ])
        );
        assert_eq!(slow_of(""), HashMap::new());
        let keys: Vec<Option<String>> = (0..5).map(|key| Some(format!("k{key}"))).collect();
        let (records, asked) = order.sorted(vec![0, 1, 2, 3, 4], &keys, None);
        assert_eq!(records, vec![3, 1, 4, 0, 2]);
        assert_eq!(asked, 2);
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
│ RAVANA 0.2.0-beta1 · warming pipelines               1.0.2.1 · Xbox Series X │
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
