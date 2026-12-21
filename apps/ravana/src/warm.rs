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
//! pipeline pack, before play only those play asks for first. Before the
//! book is read it gains the quad-mask variants earlier play asked for,
//! which the runtime starts as the game creates their pipelines, see
//! [`variants`]. A record whose pipeline was built before, by what the
//! pipeline is rather than by the record, counts as built without a build,
//! see [`names`]. Last, every pipeline built and not yet in the pipeline
//! library goes into it, see [`keep`]. What the warm before play left of
//! those books is built while the game plays, quietly, see [`during`].

mod builders;
pub(crate) mod during;
mod keep;
mod names;
mod shipped;
mod variants;

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::fs::{File, OpenOptions};
use std::io::{BufRead as _, BufReader, Write as _};
use std::os::windows::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use ravana_core::Config;
use ravana_core::graphics::RayTracing;
use ravana_core::panel::{Mark, Piece, Surface, clock};
use ravana_core::pipelines::FIRST_PIPELINES;
use ravana_core::progress::{self, Ending, Line, Progress, Spec, Stage, Tone, Unit, Watch};
use ravana_core::recording::{self, Snapshot};
use ravana_core::sheet::{Row, Sheet, Under};
use ravana_core::switches::{Flag, Rule};
use ravana_d3d::probe::DriverVersion;
use ravana_sys::console::Stream;
use ravana_sys::power;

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
const RECORDING: &str =
    "the game opens, goes past its first screens by itself and closes itself; leave it open";

/// The longest the warm waits for a recording run, past the run's own
/// five minutes.
const MOST_RECORDING: Duration = Duration::from_secs(420);

/// The file beside the book that counts the runs started to record it,
/// a line each, so a book a run never makes whole is recorded at most
/// [`RECORD_TRIES`] times.
const BOOK_TRIES: &str = "known-tries.txt";

/// The most runs started to record a book that is not whole.
const RECORD_TRIES: usize = 2;

/// How often the warm counts the book while the game records it.
const COUNT_EVERY: Duration = Duration::from_millis(500);

/// How often the translation's lines are brought up to date.
const TRANSLATION_EVERY: Duration = Duration::from_millis(250);

/// The panel's lines: the workers graph, which follows the translation
/// and then the builders, then the build's notes, a row for each kind, as
/// [`note_rows`] gives them.
const LINES: usize = 7;

/// The records a build counts, built and still to tell, from which it is
/// a whole build, as after an update of Ravana or of the graphics driver,
/// and the panel says it runs once.
const WHOLE_BUILD: u64 = 10_000;

/// The pipelines built after which a whole build goes faster, most of the
/// programs they share built by then.
const FASTER_AFTER: u64 = 10_000;

/// The workers graph's name while the shaders are translated.
const TRANSLATING: &str = "translating";

/// The workers graph's name while the pipelines are built.
const BUILDING: &str = "building";

/// What the pipelines' stage says after the count of those left while it
/// waits.
const TO_BUILD: &str = "to build";

/// What the pipelines' stage waits for while the shaders are translated.
const FOR_SHADERS: &str = "waiting for the shaders";

/// What a stage with nothing to do says.
const NOTHING_TO_DO: &str = "nothing to do";

/// The quiet dot between the parts of a line.
const DOT: &str = " · ";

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

/// How long the first process may take to say it builds pipelines at all.
const HELLO: Duration = Duration::from_secs(60);

/// How long a build may take before the build's notes name it.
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

/// The file the runtime writes beside the book once the game made its
/// render phases with the book kept: the book then holds their pipelines.
const BOOK_WHOLE: &str = "known-whole.txt";

/// The runtime's early list: the keys of the pipelines its draws asked for
/// in earlier runs, a line each.
const BOOK_EARLY: &str = "early-pipelines.txt";

/// The runtime's list of static samplers, in the order every one of its
/// processes makes them.
const BOOK_SAMPLERS: &str = "static-samplers.txt";

/// The file beside the library the warm keeps the keys it built in for
/// the runtime, without host structures: the translator's fingerprint, then
/// `complete` once every record of the book of created pipelines is built,
/// refused or built by another book, else `partial`, then a key a line.
const BUILT_KEYS: &str = "built-keys.txt";

/// The file of the keys built with host structures, as [`BUILT_KEYS`].
const BUILT_KEYS_RAYS: &str = "built-keys-rays.txt";

/// The fingerprint the runtime's translator gives of the warm's
/// `translator`'s: its first line, without the replacements' digest.
fn runtime_fingerprint(translator: &str) -> String {
    translator.lines().next().unwrap_or_default().to_owned()
}

/// Writes to `path`, whole, `translator`'s fingerprint, whether every
/// record of `keys` is `ready`, and the key of each ready one, a line each.
///
/// # Errors
///
/// Returns the file system's error.
fn write_built_keys(
    path: &Path,
    translator: &str,
    keys: &[String],
    ready: impl Fn(usize) -> bool,
) -> std::io::Result<()> {
    let complete = (0..keys.len()).all(&ready);
    let state = if complete { "complete" } else { "partial" };
    let mut text = format!("{translator}\n{state}\n");
    for (record, key) in keys.iter().enumerate() {
        if ready(record) {
            text.push_str(key);
            text.push('\n');
        }
    }
    let part = path.with_extension("part");
    std::fs::write(&part, text)?;
    std::fs::rename(part, path)
}

/// The file in the pipelines folder the warm while the game plays keeps the
/// count of its records left in, for the game's figures: a number and a
/// line's end, written whole every two seconds, gone once the warm ends.
const WARMING: &str = "warming.txt";

/// The mark a warm keeping host structures leaves once it has nothing
/// left to build, the fingerprint it built for in it: ray tracing on the
/// RT cores has had its pipelines built in this home.
const RT_CORES_MARK: &str = "rt-cores-warmed.txt";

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
    /// Compiles at once; by default three quarters of the processor's
    /// threads on mains power and a quarter on battery, in builders of up
    /// to 8 threads, [`builders::sizing`].
    pub(crate) jobs: Option<usize>,
    /// Builds again those built or set aside before.
    pub(crate) again: bool,
    /// Gives out at most this many records.
    pub(crate) most: Option<usize>,
    /// Gives out records for at most this long.
    pub(crate) limit: Option<Duration>,
    /// Builds every record of the books, not only those earlier play asked
    /// for: every warm but the one while the game plays.
    pub(crate) all: bool,
    /// Where it runs, which says how much it builds.
    pub(crate) mode: Mode,
}

/// Where a warm runs, which says how much it builds.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Mode {
    /// Before play: it records a book that is not whole by starting the
    /// game, and builds every pipeline of every book, so the game builds
    /// none while it loads.
    #[default]
    BeforePlay,
    /// On its own, as `ravana warm`: as before play, on a panel of its own.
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
    /// The quad-mask variants earlier play asked for that the book of
    /// created pipelines gained in this warm, among its records.
    variants: u64,
    /// How long the warm took from its start.
    took: Duration,
    /// How long translating the game's shaders took, beside the builds;
    /// nothing when they were kept before.
    translating: Duration,
    /// How long writing, naming and building the books took.
    building: Duration,
}

impl Outcome {
    /// It, for a warm begun at `began` and ending now.
    fn taking(self, began: Instant) -> Self {
        Self {
            took: began.elapsed(),
            ..self
        }
    }

    /// What it did as a line's fields for the logs, T8 F6: the records
    /// ready of those it took in, those built, found by their names,
    /// refused and set aside now and before, and those left, each book the
    /// game's files give, the quad-mask variants the book gained, and how
    /// long it took, translating and building.
    fn fields(&self) -> Vec<(&'static str, String)> {
        let (ready, total) = self.counted.unwrap_or((self.ready(), self.total));
        let books: Vec<String> = self
            .shipped
            .iter()
            .map(|book| format!("{} {}/{}", book.label, book.ready, book.total))
            .collect();
        let seconds = |time: Duration| format!("{:.1}", time.as_secs_f64());
        vec![
            ("ready", ready.to_string()),
            ("total", total.to_string()),
            ("built", self.built.to_string()),
            ("identical", self.identical.to_string()),
            ("refused", self.refused.to_string()),
            ("set_aside", self.set_aside.to_string()),
            ("set_aside_before", self.earlier.to_string()),
            ("left", self.left().to_string()),
            ("books", books.join(", ")),
            ("variants", self.variants.to_string()),
            ("took_s", seconds(self.took)),
            ("translating_s", seconds(self.translating)),
            ("building_s", seconds(self.building)),
        ]
    }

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
        /// What it did, as the fields of its line in the logs.
        fields: Vec<(&'static str, String)>,
    },
    /// The warm could not go on, for this reason.
    Failed(String),
}

impl Ahead {
    /// What a warm that came to `warmed` did: the one count of every book
    /// when they were counted together, else the book of created
    /// pipelines', with its line's fields.
    fn of(warmed: &Warmed) -> Self {
        let outcome = warmed.outcome();
        let (ready, total) = outcome.counted.unwrap_or((outcome.ready(), outcome.total));
        Self::Ready {
            ready,
            total,
            fields: outcome.fields(),
        }
    }

    /// Its line in the game's log, T8 F6: what it says and its fields, the
    /// reason when the warm could not go on.
    pub(crate) fn line(&self) -> (&'static str, Vec<(&'static str, String)>) {
        match self {
            Self::Ready { fields, .. } => ("the warm before play is done", fields.clone()),
            Self::Failed(reason) => (
                "the warm before play could not go on",
                vec![("reason", reason.clone())],
            ),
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
        Options {
            all: true,
            ..Options::default()
        },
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
        Options {
            all: true,
            ..Options::default()
        },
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
    /// What a warm while the game plays shares with its builders: a record
    /// is given out only while the game's frames keep up, and none once it
    /// is to end, whose builders are then ended; none for another warm.
    quiet: Option<&'a during::Quiet>,
    /// Records built.
    built: AtomicU64,
    /// Records whose pipelines were built before, found by their names.
    identical: AtomicU64,
    /// Records refused, those left out by choice among them.
    refused: AtomicU64,
    /// Records left out by choice, as the hit resolves of traced rays are
    /// while no structures are built.
    left_out: AtomicU64,
    /// Why records were left out by choice: a bit of [`WHY_LEFT_OUT`] for
    /// each reason seen.
    left_out_why: AtomicU8,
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
    /// The bytes of the programs of the records given out that were named,
    /// by record, which say how long each is likely to take.
    sizes: Mutex<HashMap<usize, u64>>,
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
    /// The panel's stage of records.
    stage: Arc<Stage>,
    /// Whether its records are counted on the one count every book adds to.
    together: bool,
    /// The book of created pipelines' share of the one count, planned
    /// before anything was built.
    planned: Option<u64>,
    /// The panel, which counts the records refused and set aside as
    /// warnings, but for those left out by choice.
    panel: &'a Progress,
    /// Ends the processes with this one.
    group: ravana_sys::process::Group,
}

impl Shared<'_> {
    /// Records what became of `record`, which took `ms` milliseconds and
    /// `mib` of memory at its most, and of the records sharing its name; a
    /// slow build's time is kept by its key, a refusal counts as a warning
    /// unless it was left out by choice, and a pipeline built is noted by its name as made, and by the name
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
            if !built && chosen(rest) {
                self.left_out.fetch_add(1, Ordering::Relaxed);
                self.left_out_why
                    .fetch_or(left_out_bit(rest), Ordering::Relaxed);
            } else if !built {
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
    /// nothing built, counting it as a warning unless it was left out by
    /// choice.
    fn unbuilt(&self, record: usize, why: &str) {
        if chosen(why) {
            self.left_out.fetch_add(1, Ordering::Relaxed);
            self.left_out_why
                .fetch_or(left_out_bit(why), Ordering::Relaxed);
        } else {
            self.panel.warn(1);
        }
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
            ..Outcome::default()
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
}

/// Whether a refusal for `why` is a record left out by choice, as the
/// hit resolves of traced rays are while no structures are built: no
/// warning, as nothing went wrong.
fn chosen(why: &str) -> bool {
    why.starts_with("never built, by choice")
}

/// The reasons records are left out by choice, each as the words its
/// refusal holds and as the panel names it, in the order the panel names
/// them; a bit each, the first the lowest. A reason none of them holds is
/// one a program `RAVANA_LEAVE_OUT` lists gives.
const WHY_LEFT_OUT: [(&str, &str); 5] = [
    ("traced rays' hits", "ray tracing off"),
    ("probes' ray activation", "probe rays off"),
    ("heap compaction pass", "heap compaction"),
    ("mist pass", "mist"),
    ("RAVANA_AMD_LEAVE_OUT", "AMD list"),
];

/// The panel's name for a reason none of [`WHY_LEFT_OUT`] holds.
const LISTED_LEFT_OUT: &str = "RAVANA_LEAVE_OUT";

/// The bit of [`WHY_LEFT_OUT`] for the reason `why` gives, the bit past
/// them for any other.
fn left_out_bit(why: &str) -> u8 {
    WHY_LEFT_OUT
        .iter()
        .position(|(words, _)| why.contains(words))
        .map_or(1 << WHY_LEFT_OUT.len(), |at| 1 << at)
}

/// The panel's names for the reasons in `bits`, in the order of
/// [`WHY_LEFT_OUT`], joined.
fn left_out_names(bits: u8) -> String {
    WHY_LEFT_OUT
        .iter()
        .map(|&(_, name)| name)
        .chain(std::iter::once(LISTED_LEFT_OUT))
        .enumerate()
        .filter(|&(at, _)| bits & (1 << at) != 0)
        .map(|(_, name)| name)
        .collect::<Vec<_>>()
        .join(", ")
}

/// How long `left` records are likely to take after `told` were told of
/// in `taken`, at that pace; none before ten were, while the pace still
/// settles, or after none are left.
fn time_left(told: u64, left: u64, taken: Duration) -> Option<Duration> {
    (told >= 10 && left > 0 && taken >= SETTLED).then(|| taken.mul_f64(f64_of(left) / f64_of(told)))
}

/// How long a phase runs before its time left shows: its pace settles
/// first.
const SETTLED: Duration = Duration::from_secs(10);

/// About how long `left` is, as an estimate says it: seconds under a
/// minute, whole minutes under an hour, then hours and minutes.
fn about(left: Duration) -> String {
    let seconds = left.as_secs();
    match seconds {
        0..60 => format!("{seconds} s"),
        60..3600 => format!("{} min", (seconds + 30) / 60),
        _ => format!("{} h {} min", seconds / 3600, seconds / 60 % 60),
    }
}

/// `count` as a float, for paces.
#[expect(
    clippy::cast_precision_loss,
    reason = "record counts are far below 2^52"
)]
const fn f64_of(count: u64) -> f64 {
    count as f64
}

/// What the workers graph and the build's notes tell of the builders: the
/// records built, found built, queued, refused, left out by choice and set
/// aside so far, what each worker is doing, the pace and how long the
/// records queued are likely to take, and whether the builders still
/// start.
#[derive(Debug, Clone, Default)]
struct Tally {
    /// How long the records queued are likely to take, at the pace the
    /// workers have kept; none before they have one.
    left: Option<Duration>,
    /// Records built.
    built: u64,
    /// Records found built before, by their pipelines' names.
    identical: u64,
    /// Records not yet told of.
    queued: u64,
    /// Records refused, those left out by choice not among them.
    refused: u64,
    /// Records left out by choice.
    left_out: u64,
    /// Why they were: a bit of [`WHY_LEFT_OUT`] for each reason seen.
    left_out_why: u8,
    /// Records set aside.
    set_aside: u64,
    /// What each worker is doing.
    slots: Vec<Slot>,
    /// Records told of a second since the builders began; none before a
    /// second has passed.
    pace: Option<f64>,
    /// Whether the builders still start, no record given out yet.
    starting: bool,
    /// How long the builders have been at it.
    taken: Duration,
}

impl Tally {
    /// Builders about to start, `jobs` workers of them, nothing told yet.
    #[cfg(test)]
    fn starting(jobs: usize) -> Self {
        Self {
            slots: vec![Slot::Starting; jobs],
            starting: true,
            ..Self::default()
        }
    }

    /// The records told of so far: built, found built, refused, left out
    /// by choice or set aside.
    const fn told(&self) -> u64 {
        self.built + self.identical + self.refused + self.left_out + self.set_aside
    }
}

/// Locks `mutex`, whatever a panicking holder left.
fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Builds the pipelines not yet built for `game` on this PC, where `shows`
/// says: on a live panel when its surface is a console, else told in lines,
/// or watched by the run's panel. The book of created pipelines first gains
/// the quad-mask variants earlier play asked for, [`variants`], which a
/// book it cannot write goes without. A panel is left with the rows of what
/// the warm did, or with the error that stopped it, whose hint says that a
/// key closes the window when Ravana has its console to itself. A warm with
/// nothing to build starts no panel.
///
/// # Errors
///
/// Returns an error when the book's folder or its marks cannot be written,
/// or the image cannot build pipelines; one a panel on a console showed as
/// [`Shown`].
fn warm(config: &Config, game: &Prepared, options: Options, shows: Shows<'_>) -> Result<Warmed> {
    let began = Instant::now();
    let archive = game.game_dir.join(ARCHIVE);
    let card = Card::preferred();
    let face = Face::of(config, game, &card);
    let folder = config.cache_dir().join(BOOK_FOLDER);
    let translator = crate::translation::fingerprint_on(ravana_d3d::Gpu::new().ok().as_ref());
    let keyed = runtime_fingerprint(&translator);
    let structures = structures_kept(config.graphics.ray_tracing, |name| std::env::var(name).ok());
    let translator = with_runtime(with_structures(translator, structures), game);
    let fingerprint = fingerprint(game, &translator, &book_source(SAMPLER_ORDER.on()), &card);
    let named = names::key_of(game, &card, SAMPLER_ORDER.on());
    config.create_dir(&folder)?;
    first_samplers(&folder).with_context(|| format!("{}", folder.join(BOOK_SAMPLERS).display()))?;
    let (marks, (done, bad)) = marks_of(&folder, &fingerprint, options.again);
    let asked = Order::read(&folder).asked;
    let gained = variants::add(&folder.join(BOOK_PIPELINES), &asked).unwrap_or(0) as u64;
    let total = book_records(&folder.join(BOOK_PIPELINES)).unwrap_or(0);
    let built = (0..total).all(|record| done.contains(&record) || bad.contains(&record));
    let records = wants_record(&folder, options.mode);
    let shipped = plans(&folder, (game, &archive), (&translator, &card), options);
    let kept = keep::wanted();
    let books = kept_books(&fingerprint, &marks, &shipped);
    if built
        && !records
        && shipped.iter().all(|plan| {
            plan.current && pending_of(plan, scope_of(plan, options, &asked)).is_empty()
        })
        && (!kept || keep::unkept(&folder, &named, &books).is_empty() && !keep::over_cap(&folder))
        && crate::shaders::all_kept(&config.cache_dir(), ravana_d3d::Gpu::new().ok().as_ref())
    {
        mark_rt_cores(structures, &folder, &fingerprint);
        let outcome = found(total, (&done, &bad), &shipped).taking(began);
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
            Progress::start(WORDS, &face.context, face.header(), &stages, LINES, surface)
        }
        Shows::Watched(hand) => {
            let (progress, watch) =
                Progress::silent(WORDS, &face.context, face.header(), &stages, LINES);
            hand(watch);
            progress
        }
    };
    progress.hint(STOPPING);
    let lines: [Arc<Line>; LINES] = std::array::from_fn(|place| progress.line(place));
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
        keyed,
        named,
        variants: AtomicU64::new(gained),
    };
    match work.build(&progress, &lines) {
        Ok(outcome) => {
            let outcome = outcome.taking(began);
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
    /// The fingerprint the runtime's translator gives, heading the keys the
    /// warm writes for it.
    keyed: String,
    /// The key the names of pipelines built on this card, driver and image
    /// are kept under, [`names::key_of`].
    named: String,
    /// What the warm knows of the pipelines built by their names; none with
    /// names off.
    naming: Option<names::Naming>,
    /// The quad-mask variants earlier play asked for that the book of
    /// created pipelines gained in this warm.
    variants: AtomicU64,
}

impl Work<'_> {
    /// Translates every shader of the game on `progress` first, on every
    /// core, then builds the books as [`Work::build_books`] does; what it
    /// did, with how long each took. The workers graph on the first of
    /// `lines` follows the translation as [`follow_translation`] draws it,
    /// then the builders. Before, between and after them, `progress` says
    /// what the warm does, so a live row shows each hand-off from its first
    /// instant: reading the archive, getting the builders ready, reading
    /// keys, naming records, keeping the library. Where the books count together,
    /// the pipelines' stage holds what is ready and what is left to build
    /// while the shaders are translated. The translation makes a device of
    /// its own, which waits for any other thread's turn at the card, so the
    /// warm's own thread holds none while it waits for the translation.
    ///
    /// # Errors
    ///
    /// Returns an error when the archive cannot be read, a mark cannot be
    /// written, or the image cannot build pipelines.
    fn build(&self, progress: &Progress, lines: &[Arc<Line>; LINES]) -> Result<Outcome> {
        let cache = self.config.cache_dir();
        let shaders = progress.stage(0);
        shaders.rate_elsewhere();
        let left = self.count_ahead(progress);
        let span = self.span();
        let translators = crate::shaders::Translators::default();
        let translated = AtomicBool::new(false);
        let started = Instant::now();
        progress.doing(TRANSLATING, "reading the shader archive");
        let translating = std::thread::scope(|scope| {
            scope.spawn(|| {
                follow_translation(
                    (&shaders, &translators, progress),
                    &lines[0],
                    &translated,
                    span,
                );
            });
            let done =
                crate::shaders::keep_all(&self.archive, &cache, &shaders, Some(&translators))
                    .map(|()| started.elapsed());
            translated.store(true, Ordering::Release);
            done
        })?;
        progress.stage(self.places.pipelines).go();
        lines[0].set(Vec::new());
        if left == Some(0) {
            progress.done_doing();
        } else {
            progress.doing(BUILDING, "getting the builders ready");
        }
        let started = Instant::now();
        let built = self.build_books(progress, lines);
        lines[0].set(Vec::new());
        progress.done_doing();
        Ok(Outcome {
            translating,
            building: started.elapsed(),
            ..built?
        })
    }

    /// Counts the pipelines on their stage before the shaders are
    /// translated, where the books count together and the books the game's
    /// files give are up to date: what is ready, and what is left to build,
    /// held while the shaders are translated. How many are left to build,
    /// where counted.
    fn count_ahead(&self, progress: &Progress) -> Option<u64> {
        if !self.together || self.shipped.iter().any(|plan| !plan.current) {
            return None;
        }
        let planned = self.planned(&vec![true; self.shipped.len()]);
        let counted = progress.stage(self.places.pipelines);
        counted.begin(planned.total);
        counted.reach(planned.done);
        counted.ready(planned.done);
        counted.hold(TO_BUILD, FOR_SHADERS);
        Some(planned.total.saturating_sub(planned.done))
    }

    /// The builders' workers on this PC, as [`builders::sizing`] sizes
    /// them.
    fn slots(&self) -> usize {
        let sizing = builders::sizing(
            self.options.jobs,
            logical(),
            power::source(),
            self.quiet.is_some(),
        );
        sizing.builders * sizing.threads
    }

    /// The most workers the workers graph shows in either of its phases:
    /// the translation's or the builders'.
    fn span(&self) -> usize {
        crate::shaders::workers().max(self.slots())
    }

    /// Reads the book, and builds the records of every book in one pass on
    /// `progress`, keeping its `lines` up to date while the builders build;
    /// what it did. An empty book builds nothing. A warm keeping host
    /// structures that leaves nothing to build marks the RT cores'
    /// pipelines built.
    ///
    /// # Errors
    ///
    /// Returns an error when a mark cannot be written or the image cannot
    /// build pipelines.
    fn build_books(&self, progress: &Progress, lines: &[Arc<Line>; LINES]) -> Result<Outcome> {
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
            counted.ready(planned.done);
            counted.rate_elsewhere();
        }
        let mut shipping = Vec::new();
        let mut taken = HashSet::new();
        for ((place, plan), written) in (1..).zip(&self.shipped).zip(written) {
            if !written {
                continue;
            }
            shipping.push(self.ready_ship(plan, &progress.stage(place), progress)?);
            taken.extend(taken_keys(plan, self.options, &self.asked));
        }
        let booking = self.ready_book(progress, &taken)?;
        let readies: Vec<&Ready<'_>> = shipping
            .iter()
            .filter_map(|shipping| shipping.ready.as_ref())
            .chain(booking.ready.as_ref())
            .collect();
        self.build_ready(progress, &readies, lines)?;
        let shipped: Vec<shipped::Built> = shipping
            .into_iter()
            .map(|shipping| self.end_ship(shipping))
            .collect();
        let mut outcome = self.end_book(booking);
        if self.together {
            let (done, total) = counted.amounts();
            outcome.counted = Some((done, total));
            end_count(&counted, self.set_aside.load(Ordering::Relaxed));
        }
        outcome.shipped = shipped;
        outcome.variants = self.variants.load(Ordering::Relaxed);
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
            progress.doing(
                LIBRARY,
                format!(
                    "keeping {} pipelines in the library",
                    progress::grouped(pipelines.len() as u64)
                ),
            );
            keep::keep(
                &self.folder,
                (&self.named, &pipelines),
                (&progress.stage(place), again),
                |request| start_request(self.game, self.config, &group, (request, false)),
            )?;
            progress.done_doing();
        }
        let done = self.structures && outcome.left() == 0;
        mark_rt_cores(done, &self.folder, &self.fingerprint);
        self.keep_keys(&taken);
        Ok(outcome)
    }

    /// Writes beside the library, for the runtime, the keys of the book of
    /// created pipelines' records built, refused or found built by another
    /// book, those of `taken`, as its marks now say, headed by the
    /// runtime's translator's fingerprint and whether every record is so;
    /// in the file of this warm's way of ray tracing. A book of no records
    /// writes nothing.
    fn keep_keys(&self, taken: &HashSet<String>) {
        let keys = book_keys(&self.folder.join(BOOK_PIPELINES)).unwrap_or_default();
        if keys.is_empty() {
            return;
        }
        let (_, (done, bad)) = marks_of(&self.folder, &self.fingerprint, false);
        let elsewhere = records_taken(&keys, taken);
        let name = if self.structures {
            BUILT_KEYS_RAYS
        } else {
            BUILT_KEYS
        };
        let _ = write_built_keys(&self.folder.join(name), &self.keyed, &keys, |record| {
            done.contains(&record) || bad.contains(&record) || elsewhere.contains(&record)
        });
    }

    /// Builds the records of `readies` in one pass, the longest expected
    /// first, or before that earlier play's unless it is before play, on
    /// builders sized for the PC and its power, keeping the panel's `lines`
    /// up to date.
    ///
    /// # Errors
    ///
    /// Returns an error when the builders cannot be grouped or the image
    /// cannot build pipelines.
    fn build_ready(
        &self,
        progress: &Progress,
        readies: &[&Ready<'_>],
        lines: &[Arc<Line>; LINES],
    ) -> Result<()> {
        if readies.iter().all(|ready| ready.records.is_empty()) {
            return Ok(());
        }
        let slow = Order::read(&self.folder).slow;
        let mut items = Vec::new();
        for (book, ready) in readies.iter().enumerate() {
            let keys = ready.shared.keys.get();
            let sizes = lock(&ready.shared.sizes);
            for &(record, asked) in &ready.records {
                let known = keys
                    .and_then(|keys| keys.get(record))
                    .and_then(Option::as_deref)
                    .and_then(|key| slow.get(key))
                    .copied();
                let (ms, mib) = builders::expected(known, sizes.get(&record).copied());
                items.push(builders::Item {
                    book,
                    record,
                    ms,
                    mib,
                    asked,
                });
            }
        }
        builders::order(&mut items, self.options.mode != Mode::BeforePlay);
        let quiet = self.quiet.is_some();
        let sizing = builders::sizing(self.options.jobs, logical(), power::source(), quiet);
        let group = ravana_sys::process::Group::new().context("grouping the build processes")?;
        let start = |threads: usize, priority: u32| {
            start_builder(self.game, self.config, &group, (threads, priority, quiet))
        };
        let warming = self.folder.join(WARMING);
        let pass = builders::Pass {
            books: readies.iter().map(|ready| &ready.shared).collect(),
            sizing,
            start: &start,
            lines,
            span: self.span(),
            most: self.options.most.unwrap_or(usize::MAX),
            until: self.options.limit.map(|limit| Instant::now() + limit),
            quiet: self.quiet.as_ref(),
            status: self.quiet.is_some().then_some(warming.as_path()),
        };
        progress.done_doing();
        match builders::run(&pass, items) {
            Some(why) => bail!(why),
            None => Ok(()),
        }
    }

    /// Records the book on `progress` when it is empty and the warm records
    /// it, the book then gaining the quad-mask variants the recording asked
    /// for, counted on the one count where the books count together; else
    /// counts the records it holds as kept.
    ///
    /// # Errors
    ///
    /// Returns an error when the game cannot be started to record the book.
    fn record_first(&self, progress: &Progress) -> Result<()> {
        let recorded = progress.stage(self.places.record);
        let known = book_records(&self.folder.join(BOOK_PIPELINES)).unwrap_or(0);
        if !wants_record(&self.folder, self.options.mode) {
            recorded.kept(known as u64);
            return Ok(());
        }
        progress.done_doing();
        let line = progress.line(0);
        let now = record_book(self.config, self.game, &self.folder, (&recorded, &line))?;
        let asked = Order::read(&self.folder).asked;
        let gained = variants::add(&self.folder.join(BOOK_PIPELINES), &asked).unwrap_or(0) as u64;
        self.variants.fetch_add(gained, Ordering::Relaxed);
        if self.together {
            progress
                .stage(self.places.pipelines)
                .grow(now.saturating_sub(known as u64) + gained);
        }
        Ok(())
    }

    /// Records the book when it is empty and the warm records it, the book
    /// then gaining the quad-mask variants the recording asked for, reads
    /// it, and readies its records to build on `progress`: those not built
    /// or set aside before but those whose keys are in `taken`, pipelines a
    /// book the game's files give built or builds in this warm, which count
    /// as built before; counted with those books, only records play asks
    /// for first count among those built before. An empty book readies
    /// nothing, and no builder starts, as a builder has no book to read.
    ///
    /// # Errors
    ///
    /// Returns an error when the game cannot be started to record the book,
    /// a mark cannot be written, or the image cannot tell its keys.
    fn ready_book<'s>(
        &'s self,
        progress: &'s Progress,
        taken: &HashSet<String>,
    ) -> Result<Booking<'s>> {
        self.record_first(progress)?;
        let reading = progress.stage(self.places.book);
        let bytes = book_bytes(&self.folder);
        reading.begin(bytes);
        let total = book_records(&self.folder.join(BOOK_PIPELINES)).unwrap_or(0);
        reading.reach(bytes);
        reading.finish();
        let stage = progress.stage(self.places.pipelines);
        if total == 0 {
            if !self.together {
                stage.short(EMPTY);
            }
            return Ok(Booking {
                before: 0,
                earlier: 0,
                stage,
                ready: None,
            });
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
        progress.doing(BUILDING, "reading the keys of the book of pipelines");
        let (keys, rays) = greet(&shared, total)?;
        progress.doing(
            BUILDING,
            format!(
                "naming {} pipelines of the book",
                progress::grouped(pending.len() as u64)
            ),
        );
        let (records, shown) = line_up(
            &shared,
            pending,
            (&keys, None, self.structures.then_some(&rays)),
            (before, total),
            self.options.all,
        );
        Ok(Booking {
            before,
            earlier,
            stage,
            ready: Some(Ready {
                shared,
                records,
                shown,
            }),
        })
    }

    /// What the book of created pipelines came to once `booking`'s records
    /// were built; nothing for an empty book.
    fn end_book(&self, booking: Booking<'_>) -> Outcome {
        let Some(ready) = booking.ready else {
            return Outcome::default();
        };
        let outcome = ready
            .shared
            .outcome(ready.shown, booking.before, booking.earlier);
        if self.together {
            self.set_aside
                .fetch_add(outcome.set_aside, Ordering::Relaxed);
        } else {
            end_count(&booking.stage, outcome.set_aside);
        }
        outcome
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
            built: AtomicU64::new(0),
            identical: AtomicU64::new(0),
            refused: AtomicU64::new(0),
            left_out: AtomicU64::new(0),
            left_out_why: AtomicU8::new(0),
            set_aside: AtomicU64::new(0),
            left: AtomicU64::new(left as u64),
            naming: self.naming.as_ref(),
            skips: !self.options.again,
            names: Mutex::new(HashMap::new()),
            sizes: Mutex::new(HashMap::new()),
            twins: Mutex::new(HashMap::new()),
            memory: Mutex::new(Vec::new()),
            fingerprint: fingerprint.to_owned(),
            marks: Mutex::new(append(done, self.options.again)?),
            bad: Mutex::new(append(bad, self.options.again)?),
            slow: Mutex::new(append(&self.folder.join(SLOW_FILE), false)?),
            keys: OnceLock::new(),
            stage: Arc::clone(stage),
            together: self.together,
            planned: self.planned_book.get().copied(),
            panel: progress,
            group: ravana_sys::process::Group::new().context("grouping the build processes")?,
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
            stage.finish_saying(counted_with(self.scope_count(plan)));
        }
        Ok(true)
    }

    /// The records of the book the game's files give, `plan`, in this
    /// warm's scope: those the one count holds of it.
    fn scope_count(&self, plan: &shipped::Plan) -> u64 {
        let scope = scope_of(plan, self.options, &self.asked);
        let (before, earlier) = in_scope(plan, scope);
        before + earlier + pending_of(plan, scope).len() as u64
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
        let (before, pending) = book_share(
            &keys,
            (&self.done, &self.bad),
            &elsewhere,
            (&self.asked, self.options.all),
        );
        planned.book = before + pending;
        planned.total += planned.book;
        planned.done += before;
        planned
    }

    /// Readies the records of the book the game's files give, `plan`, not
    /// built or set aside before, every one, or before play only those of a
    /// book built so that earlier play asked for, counted on `stage` of
    /// `progress`, or on the one count with the other books.
    ///
    /// # Errors
    ///
    /// Returns an error when a mark cannot be written or the image cannot
    /// tell its keys.
    fn ready_ship<'s>(
        &'s self,
        plan: &'s shipped::Plan,
        stage: &Arc<Stage>,
        progress: &'s Progress,
    ) -> Result<Shipping<'s>> {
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
        let mut shipping = Shipping {
            built,
            before,
            earlier,
            stage: Arc::clone(stage),
            ready: None,
        };
        if pending.is_empty() {
            return Ok(shipping);
        }
        let shared = self.shared(
            progress,
            &counted,
            (Some(plan.source.folder), &plan.fingerprint, &plan.marks),
            pending.len(),
        )?;
        let name = plan.source.stage.name;
        progress.doing(
            BUILDING,
            format!("reading the keys of the {name} pipelines"),
        );
        let (keys, _) = greet(&shared, total)?;
        progress.doing(
            BUILDING,
            format!(
                "naming {} {name} pipelines",
                progress::grouped(pending.len() as u64)
            ),
        );
        let tiers = book_entries(&plan.folder.join(BOOK_PIPELINES))
            .map(|entries| play_tiers(&entries, &self.asked));
        let (records, shown) = line_up(
            &shared,
            pending,
            (&keys, tiers.as_deref(), None),
            (before, total),
            true,
        );
        shipping.ready = Some(Ready {
            shared,
            records,
            shown,
        });
        Ok(shipping)
    }

    /// What became of the book the game's files give that `shipping`
    /// readied, once its records were built.
    fn end_ship(&self, shipping: Shipping<'_>) -> shipped::Built {
        let Some(ready) = shipping.ready else {
            if !self.together {
                shipping.stage.finish();
            }
            return shipping.built;
        };
        let outcome = ready
            .shared
            .outcome(ready.shown, shipping.before, shipping.earlier);
        if self.together {
            self.set_aside
                .fetch_add(outcome.set_aside, Ordering::Relaxed);
        } else {
            end_count(&shipping.stage, outcome.set_aside);
        }
        shipped::Built {
            ready: outcome.ready(),
            set_aside: outcome.set_aside + shipping.earlier,
            ..shipping.built
        }
    }
}

/// A book's records made ready to build: what their builds share, the
/// records to give out in order, each with whether earlier play asked for
/// it, and the count the panel shows of the book.
struct Ready<'s> {
    /// What the book's builds share.
    shared: Shared<'s>,
    /// The records to give out, in order, each with whether earlier play
    /// asked for it.
    records: Vec<(usize, bool)>,
    /// The count the panel shows of the book.
    shown: u64,
}

/// A book the game's files give, made ready: what an earlier warm left of
/// it, the stage it is counted on alone, and its records to build, none
/// when none are left.
struct Shipping<'s> {
    /// What an earlier warm left of it.
    built: shipped::Built,
    /// Its records built before.
    before: u64,
    /// Its records set aside before.
    earlier: u64,
    /// Its stage on the panel.
    stage: Arc<Stage>,
    /// Its records to build.
    ready: Option<Ready<'s>>,
}

/// The book of created pipelines, made ready: its records built and set
/// aside before, the stage it is counted on, and its records to build, none
/// for an empty book.
struct Booking<'s> {
    /// Its records built before, as counted.
    before: u64,
    /// Its records set aside before, as counted.
    earlier: u64,
    /// The pipelines' stage on the panel.
    stage: Arc<Stage>,
    /// Its records to build.
    ready: Option<Ready<'s>>,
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
/// every one when `all`, else those play asks for first, by `asked`: how
/// many are ready, built before by the marks `done` or by another book,
/// `elsewhere`, and how many are left to build, none set aside by `bad`.
fn book_share(
    keys: &[String],
    (done, bad): (&HashSet<usize>, &HashSet<usize>),
    elsewhere: &HashSet<usize>,
    (asked, all): (&HashSet<String>, bool),
) -> (u64, u64) {
    let first = |record: usize| all || keys.get(record).is_some_and(|key| asked.contains(key));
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

/// Starts counting `total` records on `stage`, `done` of them done before
/// and shown as ready, its rate left to the workers graph: a count of its
/// own, or nothing when the books count `together`, as their one count was
/// planned whole before any was built.
fn count_from(stage: &Stage, together: bool, (total, done): (u64, u64)) {
    if !together {
        stage.begin(total);
        stage.reach(done);
        stage.ready(done);
        stage.rate_elsewhere();
    }
}

/// What a book the game's files give says when its records count with the
/// pipelines': how many it adds, or that it has nothing to do.
fn counted_with(count: u64) -> Vec<Piece> {
    if count == 0 {
        return vec![quiet(NOTHING_TO_DO)];
    }
    vec![
        plain(progress::grouped(count)),
        quiet(" counted with the pipelines"),
    ]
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

/// The records of `pending` of `shared`'s book to build, in the order
/// earlier play and earlier warms say, or play's `tiers` of each record
/// when given, each with whether earlier play asked for it, those whose
/// pipelines were built before left out, [`skip_built`]; the book's records
/// have the keys in `keys`, and the records of `rays`, when given, count
/// as earlier play's. With them the count the panel shows, as [`scope`]
/// gives it, `before` of `total` built before, every record when `all` is
/// asked.
fn line_up(
    shared: &Shared<'_>,
    pending: Vec<usize>,
    (keys, tiers, rays): Keyed<'_>,
    (before, total): (u64, usize),
    all: bool,
) -> (Vec<(usize, bool)>, u64) {
    let mut earlier = Order::read(shared.folder);
    if let Some(rays) = rays {
        with_rays(&mut earlier.asked, rays, keys);
    }
    let _ = shared.keys.set(keys.to_vec());
    let (mut order, asked) = earlier.sorted(pending, keys, tiers);
    let shown = scope(&mut order, asked, (before, total), all, shared);
    let (order, asked) = skip_built(shared, (order, asked), &earlier.slow);
    let records = order
        .into_iter()
        .enumerate()
        .map(|(place, record)| (record, place < asked))
        .collect();
    (records, shown)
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
/// records then given out. A warm while the game plays that is ended
/// meanwhile names and probes no more, its process ended at once and the
/// names neither kept nor dropped. The records left, in order, and how many
/// of them are earlier play's; `order` as it is with names off, when no
/// process names them, or when the warm was ended.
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
    let stopped = || shared.quiet.is_some_and(during::Quiet::stopped);
    let named = server.names(book, &order, stopped);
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
    if naming.checked().is_none() && !stopped() {
        let found: Vec<usize> = order
            .iter()
            .copied()
            .filter(|record| {
                matches!(named.get(record), Some(names::Named::Name(name, _)) if naming.built.holds(name))
            })
            .collect();
        if !found.is_empty() {
            let mut slowly = 0;
            server.build(
                book,
                &names::probes(&found, recorded),
                stopped,
                |record, ms, mib, outcome, rest| {
                    shared.told(record, ms, mib, outcome, rest);
                    probed.insert(record);
                    slowly += usize::from(names::slow_probe(ms, recorded(record)));
                },
            );
            if !stopped() {
                naming.check(!names::drops_names(slowly, probed.len()));
            }
        }
    }
    if stopped() {
        server.kill();
        return (order, asked);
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
    *lock(&shared.sizes) = sorted.sizes;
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

/// The size of the recording's window: small enough to leave the player
/// the desktop, the game's picture made at the size a start makes it.
const RECORDING_WINDOW: &str = "1280x720";

/// Records the book in `folder` by starting the game once, as `ravana
/// warm` does when it is empty: the prepared image starts as a start from
/// Ravana does, in a window of [`RECORDING_WINDOW`] that never takes the
/// front, with no frame generation, which makes frames only in front, its
/// picture at the size a start makes it, its saves in a temporary folder
/// of their own, and ends
/// itself once the game has made its render phases and the book has then
/// taken nothing new for 30 s, or after 5 minutes. Meanwhile `stage` shows
/// the most pipelines counted so far, in the game's book as it tells it
/// beside the book or on disk where its line does not read, and `line` the
/// recording's progress, [`recording_row`], each read every half second;
/// the line is emptied at the end. A run past seven minutes is ended. The
/// pipelines recorded.
///
/// # Errors
///
/// Returns an error when the game cannot be started.
fn record_book(
    config: &Config,
    game: &Prepared,
    folder: &Path,
    (stage, line): (&Stage, &Line),
) -> Result<u64> {
    stage.open();
    stage.show(RECORDING);
    let told = folder.join(recording::FILE);
    let _ = std::fs::remove_file(&told);
    let saves = std::env::temp_dir().join(format!("ravana-record-saves-{}", std::process::id()));
    std::fs::create_dir_all(&saves).with_context(|| format!("making {}", saves.display()))?;
    copy_profiles(&config.data_dir(), &saves);
    let log = config.logs_dir().join(format!(
        "record-{}.log",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_secs())
    ));
    config.create_dir(&config.logs_dir())?;
    let (handed, made, _) = crate::run::output(config, game.known);
    let mut command = crate::run::game_command(config, game, handed.map(|_| made), &log, false);
    note_try(folder);
    command
        .env("RAVANA_RECORD_BOOK", "1")
        .env("RAVANA_WINDOWED", "1")
        .env("RAVANA_RESOLUTION", RECORDING_WINDOW)
        .env("RAVANA_FRAME_GENERATION", "off")
        .env("RAVANA_PIPELINE_BOOK", "1")
        .env("RAVANA_PHASES_HOLD", "0")
        .env("RAVANA_FIRST_EARLY", "0")
        .env("RAVANA_SAVES", &saves)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut child = command
        .spawn()
        .with_context(|| format!("starting {}", game.image.display()))?;
    let started = Instant::now();
    let pipelines = folder.join(BOOK_PIPELINES);
    let mut counted = book_records(&pipelines).unwrap_or(0) as u64;
    let mut shown = recording::Shown::default();
    loop {
        let heard = std::fs::read_to_string(&told)
            .ok()
            .and_then(|text| Snapshot::read(&text));
        let count = match heard {
            Some((now, at)) => {
                line.put(recording_row(&now, shown.reach(at)));
                now.book
            }
            None => book_records(&pipelines).unwrap_or(0) as u64,
        };
        counted = counted.max(count);
        stage.reach(counted);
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
    let _ = std::fs::remove_file(&told);
    line.set(Vec::new());
    let recorded = book_records(&pipelines).unwrap_or(0) as u64;
    stage.reach(recorded);
    stage.finish();
    Ok(recorded)
}

/// The line under the stages while the game records the book, `now` with
/// `shown` thousandths of its bar shown, saying what the cover over the
/// game's picture says: the step's place with the bar, what the run does
/// and the percentage; under them the pipelines learned and the book's
/// count, against a whole book's where [`Snapshot::against`] gives one;
/// then whether the render phases are made, the time taken and the time
/// left.
fn recording_row(now: &Snapshot, shown: u16) -> Row {
    let mut counts = vec![
        plain(progress::grouped(now.learned)),
        quiet(" learned · "),
        plain(progress::grouped(now.book)),
    ];
    if let Some(against) = now.against() {
        counts.push(quiet(format!(" {against}")));
    }
    counts.push(quiet(" in the book"));
    let time = vec![
        quiet("render phases made: "),
        plain(now.phases_made()),
        quiet(" · "),
        plain(clock(now.elapsed, false)),
        quiet(" elapsed · "),
        plain(now.left().words()),
    ];
    Row::Status {
        mark: Mark::Busy,
        name: now.place(),
        bar: Some((f64::from(shown) / f64::from(recording::WHOLE), Tone::Accent)),
        text: vec![
            plain(now.doing()),
            quiet(" · "),
            plain(format!("{}%", recording::percent(shown))),
        ],
        more: [counts, time]
            .into_iter()
            .map(|text| Under {
                text,
                detail: String::new(),
            })
            .collect(),
    }
}

/// Copies the game's own folders of the player's data in `data`, those
/// named by a title's eight hexadecimal digits, with its settings and
/// saves, into the recording's saves folder `saves`: a profile that has
/// passed the game's first screens starts the recording at its start
/// screen. A home with none, or a copy that fails, records from a new
/// profile; the player's own files are only read.
fn copy_profiles(data: &Path, saves: &Path) {
    let Ok(entries) = std::fs::read_dir(data) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let title = name.len() == 8 && name.chars().all(|c| c.is_ascii_hexdigit());
        if title && entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            let target = saves.join(&name);
            if crate::launch::saves::copy_tree(&entry.path(), &target, None).is_err() {
                let _ = std::fs::remove_dir_all(&target);
            }
        }
    }
}

/// Notes in the book's folder `folder` that a run starts to record it.
fn note_try(folder: &Path) {
    let path = folder.join(BOOK_TRIES);
    let tried = std::fs::read_to_string(&path).unwrap_or_default();
    let _ = std::fs::write(&path, format!("{tried}tried\n"));
}

/// Whether a warm in `mode` records the book in `folder` before building
/// it: not while the game plays, nor once the book is whole, as a run
/// that made the game's render phases said, nor after [`RECORD_TRIES`]
/// runs that did not.
fn wants_record(folder: &Path, mode: Mode) -> bool {
    let tries =
        std::fs::read_to_string(folder.join(BOOK_TRIES)).map_or(0, |tried| tried.lines().count());
    mode != Mode::During && !folder.join(BOOK_WHOLE).is_file() && tries < RECORD_TRIES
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
/// and states its pipelines' names are made of, so another build of the
/// runtime names each record again, with nothing compiled, and builds only
/// the pipelines whose names it changed; with names off, as it is.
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
    crate::run::unset(
        config.graphics.environment(crate::run::card_facts(config)),
        set,
    )
}

/// A process of the image telling the keys of the records of `shared`'s
/// book, told where Ravana's home, its settings file and the game are,
/// and given the `[graphics]` settings' variables, [`warm_environment`],
/// where Ravana's own environment does not set them.
///
/// # Errors
///
/// Returns an error when it cannot be started.
fn start_keys(shared: &Shared<'_>) -> Result<Child> {
    let request = match shared.book {
        Some(book) => format!("{book}:keys"),
        None => String::from("keys"),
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
        .creation_flags(builders::IDLE_PRIORITY_CLASS | CREATE_NO_WINDOW);
    command
}

/// A process of `game`'s image naming records from its standard input, in
/// `group`: on every logical processor below normal priority, or quietly
/// on [`builders::QUIET_THREADS`] threads at idle priority when `quiet`.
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
    let (threads, priority) = if quiet {
        (builders::QUIET_THREADS, builders::IDLE_PRIORITY_CLASS)
    } else {
        (logical(), builders::BELOW_NORMAL_PRIORITY_CLASS)
    };
    start_builder(game, config, group, (threads, priority, quiet))
}

/// A builder: a process of `game`'s image serving requests from its
/// standard input on `threads` threads at the process class `priority`,
/// quietly when `quiet`, told where Ravana's home, its settings file and
/// the game are as [`start_request`] tells one, in `group`.
///
/// # Errors
///
/// Returns an error when it cannot be started.
fn start_builder(
    game: &Prepared,
    config: &Config,
    group: &ravana_sys::process::Group,
    (threads, priority, quiet): (usize, u32, bool),
) -> Result<Child> {
    let mut command = request_command(game, config, ("serve", quiet));
    command
        .stdin(Stdio::piped())
        .env("RAVANA_WARM_THREADS", threads.to_string())
        .creation_flags(priority | CREATE_NO_WINDOW);
    let child = command
        .spawn()
        .with_context(|| format!("starting {}", game.image.display()))?;
    let _ = group.add(&child);
    Ok(child)
}

/// The logical processors of this PC, 4 when Windows does not say.
fn logical() -> usize {
    std::thread::available_parallelism().map_or(4, usize::from)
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
    let mut child = start_keys(shared)?;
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

/// Brings the panel's `lines` up to date with `tally`: the workers graph,
/// on a grid with room for `span` workers, then the build's notes.
fn show(tally: &Tally, lines: &[Arc<Line>; LINES], span: usize) {
    let now = Instant::now();
    lines[0].put(building_row(tally, span, now));
    for (line, row) in lines[1..].iter().zip(note_rows(tally, now, true)) {
        line.put(row);
    }
}

/// Leaves the panel's `lines` in their done form once every record of
/// `tally` is told of: no workers graph, and only the notes that stay.
fn settle(tally: &Tally, lines: &[Arc<Line>; LINES]) {
    lines[0].set(Vec::new());
    for (line, row) in lines[1..]
        .iter()
        .zip(note_rows(tally, Instant::now(), false))
    {
        line.put(row);
    }
}

/// The build's notes from `tally` at `now`, each a row of the panel's grid
/// for one kind, and an empty row, which takes no room, where there is
/// nothing to tell. While a whole build is `building`, a note in the accent
/// says it runs once, and until its first 10,000 pipelines are built that
/// it goes faster after them. Then come the records left out by choice,
/// with the reasons seen, as the hit resolves of traced rays are while no
/// structures are built. While `building`, the workers waiting for memory
/// with the commit left follow, then the slowest build at hand once it
/// takes long. Last come the records refused and those set aside.
fn note_rows(tally: &Tally, now: Instant, building: bool) -> [Row; LINES - 1] {
    let none = || Row::text(Vec::new());
    let count = |value: u64| plain(progress::grouped(value));
    let once = if building && tally.built + tally.queued >= WHOLE_BUILD {
        let row = Row::status(
            Mark::Info,
            "one time",
            vec![(
                Tone::Accent,
                String::from("again only after a Ravana or graphics driver update"),
            )],
        );
        if tally.built < FASTER_AFTER {
            row.more(vec![vec![(
                Tone::Accent,
                format!(
                    "builds speed up after the first {} pipelines",
                    progress::grouped(FASTER_AFTER)
                ),
            )]])
        } else {
            row
        }
    } else {
        none()
    };
    let left_out = if tally.left_out > 0 {
        Row::status(
            Mark::Info,
            "left out",
            vec![
                count(tally.left_out),
                quiet(format!(
                    " by design ({})",
                    left_out_names(tally.left_out_why)
                )),
            ],
        )
    } else {
        none()
    };
    let waiting = tally
        .slots
        .iter()
        .filter(|slot| matches!(slot, Slot::Memory))
        .count();
    let memory = if building && waiting > 0 {
        let mut text = vec![plain(waiting.to_string()), quiet(" waiting")];
        if let Ok(status) = ravana_sys::memory::status() {
            text.push(quiet(DOT));
            text.push(plain(progress::bytes(status.commit_available)));
            text.push(quiet(" of commit left"));
        }
        Row::status(Mark::Warning, "memory", text)
    } else {
        none()
    };
    let slowest = tally
        .slots
        .iter()
        .filter_map(|slot| match *slot {
            Slot::Building { record, since } => Some((record, now - since)),
            Slot::Idle | Slot::Memory | Slot::Starting => None,
        })
        .max_by_key(|&(_, taken)| taken)
        .filter(|&(_, taken)| building && taken >= SLOW)
        .map_or_else(none, |(record, taken)| {
            Row::status(
                Mark::Warning,
                "slowest",
                vec![
                    plain(format!("#{}", progress::grouped(record as u64))),
                    quiet(DOT),
                    plain(progress::duration(taken)),
                ],
            )
        });
    let refused = if tally.refused > 0 {
        Row::status(Mark::Warning, "refused", vec![count(tally.refused)])
    } else {
        none()
    };
    let set_aside = if tally.set_aside > 0 {
        Row::status(Mark::Failed, "set aside", vec![count(tally.set_aside)])
    } else {
        none()
    };
    [once, left_out, memory, slowest, refused, set_aside]
}

/// The cell of a worker in `slot` at `now`: empty while idle, in a
/// warning's tone while it waits for memory and in the accent while it
/// starts; filled while it builds, in a tone for how long the build has
/// taken so far.
fn cell_of(slot: Slot, now: Instant) -> Piece {
    let (tone, glyph) = match slot {
        Slot::Idle => (Tone::Quiet, progress::EMPTY),
        Slot::Memory => (Tone::Warning, progress::EMPTY),
        Slot::Starting => (Tone::Accent, progress::EMPTY),
        Slot::Building { since, .. } => {
            let tone = match (now - since).as_secs() {
                0..2 => Tone::Done,
                2..30 => Tone::Warning,
                _ => Tone::Failed,
            };
            (tone, progress::FILLED)
        }
    };
    (tone, glyph.to_owned())
}

/// `busy` of `workers` busy, both padded to the digits of `span`, the most
/// workers the graph shows, so that the figures after them stay put when
/// the phase changes.
fn busy_of(busy: usize, workers: usize, span: usize) -> String {
    let width = span.max(workers).to_string().len();
    format!("{busy:>width$} of {workers:>width$} busy")
}

/// `done` of `total`, `done` padded to the width of `total`, so that what
/// follows stays put as it grows.
fn done_of(done: u64, total: u64) -> String {
    let total = progress::grouped(total);
    let width = total.chars().count();
    format!("{:>width$} of {total}", progress::grouped(done))
}

/// Adds to the workers graph's `text` the `pace` a second, where it is
/// more than none, and about how long is `left`, each after a quiet dot.
fn pace_and_left(text: &mut Vec<Piece>, pace: Option<f64>, left: Option<Duration>) {
    if let Some(pace) = pace.map(f64::round).filter(|pace| *pace >= 1.0) {
        text.push(quiet(DOT));
        text.push(plain(format!("{pace:.0}/s")));
    }
    if let Some(left) = left {
        text.push(quiet(DOT));
        text.push(quiet("about "));
        text.push(plain(about(left)));
        text.push(quiet(" left"));
    }
}

/// The workers graph while the pipelines are built, from `tally` at
/// `now`, on a grid with room for `span` workers: a cell for each worker,
/// how many build, the records built of those to build, the pace and
/// about how long is left. Until the first record goes out it says that
/// the builders start.
fn building_row(tally: &Tally, span: usize, now: Instant) -> Row {
    let cells = tally.slots.iter().map(|slot| cell_of(*slot, now)).collect();
    let busy = tally
        .slots
        .iter()
        .filter(|slot| matches!(slot, Slot::Building { .. }))
        .count();
    let mut text = vec![plain(busy_of(busy, tally.slots.len(), span))];
    let told = tally.told();
    if tally.starting {
        text.push(quiet(DOT));
        text.push(quiet("starting"));
        if tally.taken >= Duration::from_millis(100) {
            text.push(quiet(DOT));
            text.push(plain(progress::duration(tally.taken)));
        }
    } else if told + tally.queued > 0 {
        text.push(quiet(DOT));
        text.push(plain(done_of(told, told + tally.queued)));
        text.push(quiet(" built"));
        pace_and_left(&mut text, tally.pace, tally.left);
    }
    Row::workers(Mark::Busy, BUILDING, cells, span, text)
}

/// What the workers graph tells of the translation: the shaders
/// translated and their total, the workers and those with a shader in
/// hand, and how long it has taken.
#[derive(Debug, Clone, Copy, Default)]
struct Translation {
    /// Shaders translated.
    done: u64,
    /// Shaders to translate; none before it begins.
    total: u64,
    /// The workers translating; none where nothing is translated.
    workers: usize,
    /// Those with a shader in hand.
    busy: usize,
    /// How long it has taken.
    taken: Duration,
}

/// Keeps the workers graph on `graph` up to date while `stage` translates
/// on `translators`, every [`TRANSLATION_EVERY`], until `ended` holds, on
/// a grid with room for `span` workers. The hand-off `progress` says is
/// over once a worker starts.
fn follow_translation(
    (stage, translators, progress): (&Stage, &crate::shaders::Translators, &Progress),
    graph: &Line,
    ended: &AtomicBool,
    span: usize,
) {
    let began = Instant::now();
    let mut started = false;
    while !ended.load(Ordering::Acquire) {
        let (done, total) = stage.amounts();
        let (workers, busy) = translators.now();
        if !started && workers > 0 && total > 0 {
            started = true;
            progress.done_doing();
        }
        let at = Translation {
            done,
            total,
            workers,
            busy,
            taken: began.elapsed(),
        };
        graph.put(translating_row(&at, span));
        std::thread::sleep(TRANSLATION_EVERY);
    }
}

/// The workers graph while the shaders are translated, at `at`, on a grid
/// with room for `span` workers: a cell for each worker, filled for those
/// with a shader in hand, how many those are, the shaders translated of
/// the total, the pace and about how long is left. None before a worker
/// starts, as when every shader was kept from before.
fn translating_row(at: &Translation, span: usize) -> Row {
    if at.workers == 0 || at.total == 0 {
        return Row::text(Vec::new());
    }
    let busy = at.busy.min(at.workers);
    let cells = (0..at.workers)
        .map(|index| {
            if index < busy {
                (Tone::Done, progress::FILLED.to_owned())
            } else {
                (Tone::Quiet, progress::EMPTY.to_owned())
            }
        })
        .collect();
    let seconds = at.taken.as_secs_f64();
    let pace = (seconds >= 1.0).then(|| f64_of(at.done) / seconds);
    let mut text = vec![
        plain(busy_of(busy, at.workers, span)),
        quiet(DOT),
        plain(done_of(at.done, at.total)),
    ];
    let left = time_left(at.done, at.total.saturating_sub(at.done), at.taken);
    pace_and_left(&mut text, pace, left);
    Row::workers(Mark::Busy, TRANSLATING, cells, span, text)
}

#[cfg(test)]
pub(crate) mod tests {
    use std::collections::{HashMap, HashSet};
    use std::process::{Child, Command, Stdio};
    use std::time::{Duration, Instant};

    use ravana_core::panel::{COLOURED, NARROWEST, PLAIN, visible_width};
    use ravana_core::progress::{EMPTY, FILLED, Spec};
    use ravana_core::recording::{Snapshot, Step};
    use ravana_core::sheet::{Row, Sheet};

    use super::{
        Ahead, BOOK_EARLY, BOOK_FOLDER, BOOK_PIPELINES, BOOK_SAMPLERS, BOOK_SHADERS,
        FIRST_PIPELINES, FIRST_SAMPLERS, Face, LINES, Order, Outcome, Places, SLOW_FILE, Slot,
        Tally, Translation, about, book_bytes, book_entries, book_keys, book_records, book_share,
        book_source, building_row, chosen, first_samplers, keys_of, left_out_bit, left_out_names,
        mark_rt_cores, note_rows, nothing_sheet, play_tiers, recording_row, records_taken,
        rt_cores_warmed, runtime_fingerprint, samplers_source, shipped, slow_of, stages,
        structures_kept, time_left, translating_row, warm_environment, with_rays, with_structures,
        write_built_keys,
    };
    use crate::guard::WIDEST;

    /// A record left out by choice, as the hit resolves of traced rays are
    /// while no structures are built, is no warning; a pipeline the device
    /// refuses and a program with no lowering are.
    #[test]
    fn records_left_out_by_choice_warn_of_nothing() {
        assert!(chosen(
            "never built, by choice: a resolve of traced rays' hits while no structures are built"
        ));
        assert!(chosen("never built, by choice"));
        assert!(!chosen("a pipeline the device refuses"));
        assert!(!chosen(
            "refused at byte 0x0: no wave32 lowering for this wave64 program"
        ));
    }

    /// The keys the warm built go beside the library for the runtime: the
    /// fingerprint its translator gives, without the replacements' digest,
    /// then whether every record is built, refused or built by another
    /// book, then the keys of those that are, a line each, each time whole.
    #[test]
    fn writes_the_keys_built() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("built-keys.txt");
        let keys: Vec<String> = ["aa", "bb", "cc"].map(String::from).to_vec();
        write_built_keys(&path, "f00d", &keys, |record| record != 1).unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "f00d\npartial\naa\ncc\n"
        );
        write_built_keys(&path, "f00d", &keys, |_| true).unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "f00d\ncomplete\naa\nbb\ncc\n"
        );
        assert!(!path.with_extension("part").exists());
        assert_eq!(runtime_fingerprint("f00d\nreplacements 12"), "f00d");
        assert_eq!(runtime_fingerprint("f00d"), "f00d");
    }

    /// A stand-in for a serving process of the image, in `group`: it says it
    /// serves on two threads and then tells of nothing for two minutes.
    pub(super) fn silent_server(group: &ravana_sys::process::Group) -> std::io::Result<Child> {
        use std::os::windows::process::CommandExt as _;

        let child = Command::new("cmd")
            .raw_arg("/d /c \"echo serve 2 10& ping -n 120 127.0.0.1 >nul\"")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let _ = group.add(&child);
        Ok(child)
    }

    /// T8 F6: a warm's line in the logs tells the records ready of those it
    /// took in, from the one count when its books were counted together,
    /// what became of them and those left, each book the game's files give,
    /// the quad-mask variants the book gained, and how long it took,
    /// translating and building; one that could not go on tells why.
    #[test]
    fn tells_a_warm_in_one_line() {
        let outcome = Outcome {
            total: 10,
            before: 2,
            built: 3,
            identical: 1,
            refused: 1,
            set_aside: 1,
            shipped: vec![shipped::Built {
                label: "compute",
                ready: 4,
                total: 5,
                set_aside: 0,
            }],
            counted: Some((12, 20)),
            variants: 3,
            took: Duration::from_millis(66_600),
            translating: Duration::from_millis(1_300),
            building: Duration::from_secs(60),
            ..Outcome::default()
        };
        let fields: HashMap<&str, String> = outcome.fields().into_iter().collect();
        for (name, value) in [
            ("ready", "12"),
            ("total", "20"),
            ("built", "3"),
            ("identical", "1"),
            ("refused", "1"),
            ("set_aside", "1"),
            ("set_aside_before", "0"),
            ("left", "2"),
            ("books", "compute 4/5"),
            ("variants", "3"),
            ("took_s", "66.6"),
            ("translating_s", "1.3"),
            ("building_s", "60.0"),
        ] {
            assert_eq!(fields[name], value, "{name}");
        }
        let (said, failed) = Ahead::Failed(String::from("no card")).line();
        assert_eq!(said, "the warm before play could not go on");
        assert_eq!(failed, [("reason", String::from("no card"))]);
    }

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

    /// Within those earlier play asked for, the slowest builds go first.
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
    /// records play asks for first, or every one when all are asked: those
    /// ready, built before or by another book unless set aside, and those
    /// left to build.
    #[test]
    fn the_book_counts_what_the_warm_takes_in() {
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
        let share = |all: bool| book_share(&keys, (&done, &bad), &elsewhere, (&asked, all));
        assert_eq!(share(false), (2, 2));
        assert_eq!(share(true), (3, 2));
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

    /// The rows of `outcome` as lines.
    fn lines(outcome: &Outcome) -> Vec<String> {
        outcome.rows().iter().flat_map(Row::lines).collect()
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
            card: String::from("NVIDIA GeForce RTX 5070 Laptop GPU · driver 621.47"),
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
│ RAVANA 0.9.0-beta2 · warming pipelines               1.0.2.1 · Xbox Series X │
├──────────────────────────────────────────────────────────────────────────────┤
│ graphics  NVIDIA GeForce RTX 5070 Laptop GPU · driver 621.47                 │
├──────────────────────────────────────────────────────────────────────────────┤
│ √ pipelines   ━━━━━━━━━━━━━━━━━━━━━━ 2,526 of 2,526 ready · none to build    │
├──────────────────────────────────────────────────────────────────────────────┤
│ nothing to build                   ravana warm --again builds them all again │
├──────────────────────────────────────────────────────────────────────────────┤
│ Released under GPL-3.0 license                      Made with ♥ in Sri Lanka │
╰──────────────────────────────────────────────────────────────────────────────╯";

    /// `row` as a live panel draws it, `inner` columns wide, without
    /// colour, its lines joined and their ends trimmed.
    fn drawn(row: &Row, inner: usize) -> String {
        ravana_core::progress::live(row, inner, &PLAIN)
            .iter()
            .map(|line| line.trim_end().to_owned())
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// The column, counted in characters, where `word` first starts in
    /// `line`.
    fn column(line: &str, word: &str) -> Option<usize> {
        line.char_indices()
            .position(|(at, _)| line[at..].starts_with(word))
    }

    /// While the shaders are translated, the workers graph shows a cell for
    /// each worker, those with a shader in hand filled, how many those are,
    /// the shaders translated of the total, the pace and about how long is
    /// left. On a panel 80 columns wide two workers share a cell and the
    /// last parts give way; on a wide one each worker has a cell and all of
    /// it shows. Nothing shows before a worker starts.
    #[test]
    fn the_graph_follows_the_translation() {
        let at = Translation {
            done: 16_816,
            total: 26_503,
            workers: 32,
            busy: 32,
            taken: Duration::from_millis(31_550),
        };
        let row = translating_row(&at, 32);
        assert_eq!(
            drawn(&row, 76),
            format!(
                "● translating {}{}32 of 32 busy · 16,816 of 26,503",
                FILLED.repeat(16),
                " ".repeat(7)
            )
        );
        assert_eq!(
            drawn(&row, 296),
            format!(
                "● translating {}{}32 of 32 busy · 16,816 of 26,503 · 533/s · about 18 s left",
                FILLED.repeat(32),
                " ".repeat(15)
            )
        );
        let half = translating_row(&Translation { busy: 8, ..at }, 32);
        assert!(
            drawn(&half, 296).contains(" 8 of 32 busy"),
            "{}",
            drawn(&half, 296)
        );
        assert_eq!(drawn(&translating_row(&Translation::default(), 32), 76), "");
        let settling = translating_row(
            &Translation {
                done: 2_665,
                taken: Duration::from_secs(5),
                ..at
            },
            32,
        );
        assert!(
            drawn(&settling, 296).ends_with("2,665 of 26,503 · 533/s"),
            "{}",
            drawn(&settling, 296)
        );
    }

    /// While the game records the book, the line under the stages says
    /// what the cover over its picture says: the step's place with the bar
    /// at the share shown, what the run does and the percentage; under
    /// them the pipelines learned and the book's count, against a whole
    /// book's where one was counted and the book holds fewer; then whether
    /// the render phases are made, the time taken and the time left.
    /// Settling, it tells how long nothing new came, and at the first
    /// screen that the driver went on without seeing it. On a panel 80
    /// columns wide every line of every step reads whole, with counts as
    /// long as a book's.
    #[test]
    fn the_line_follows_the_recording() {
        let now = Snapshot {
            step: Step::Phases,
            elapsed: Duration::from_secs(72),
            began: Duration::from_secs(30),
            learned: 23_481,
            book: 60_012,
            ..Snapshot::start()
        };
        let wide = drawn(&recording_row(&now, 452), 296);
        let lines: Vec<&str> = wide.lines().collect();
        assert_eq!(lines.len(), 3, "{wide}");
        assert!(lines[0].starts_with("● step 6 of 8 "), "{wide}");
        assert!(
            lines[0].ends_with(" waiting for the render phases · 45%"),
            "{wide}"
        );
        assert_eq!(lines[1].trim(), "23,481 learned · 60,012 in the book");
        assert_eq!(
            lines[2].trim(),
            "render phases made: not yet · 1:12 elapsed · at most 3:48 left"
        );
        let known = Snapshot {
            expected: Some(88_798),
            ..now
        };
        let against = drawn(&recording_row(&known, 452), 296);
        assert!(
            against.contains("23,481 learned · 60,012 of about 88,798 in the book"),
            "{against}"
        );
        let settling = Snapshot {
            step: Step::Settling,
            elapsed: Duration::from_secs(52),
            began: Duration::from_secs(40),
            phases: Some(Duration::from_secs(40)),
            last_new: Duration::from_secs(40),
            ..now
        };
        let late = drawn(&recording_row(&settling, 760), 296);
        assert!(
            late.contains("settling: nothing new for 0:12 · 76%"),
            "{late}"
        );
        assert!(
            late.contains("render phases made: yes · 0:52 elapsed · about 0:18 left"),
            "{late}"
        );
        let longest = Snapshot {
            learned: 188_798,
            book: 188_798,
            expected: Some(188_799),
            unseen: true,
            ..settling
        };
        let widest = drawn(&recording_row(&longest, 999), 296);
        assert!(
            widest.contains("188,798 learned · 188,798 of about 188,799 in the book"),
            "{widest}"
        );
        let past = Snapshot {
            book: 190_000,
            ..longest
        };
        let alone = drawn(&recording_row(&past, 999), 296);
        assert!(
            alone.contains("188,798 learned · 190,000 in the book"),
            "{alone}"
        );
        let unseen = Snapshot {
            step: Step::FirstScreen,
            ..longest
        };
        let going_on = drawn(&recording_row(&unseen, 110), 296);
        assert!(
            going_on.contains("first screen not seen: going on · 11%"),
            "{going_on}"
        );
        for step in Step::ALL {
            for at in [now, longest] {
                let row = recording_row(&Snapshot { step, ..at }, 1_000);
                let narrow = drawn(&row, 76);
                for line in narrow.lines() {
                    assert!(visible_width(line) <= 76, "{line}");
                    assert!(!line.contains('…'), "{step:?} cut: {narrow}");
                }
            }
        }
    }

    /// An estimate reads plainly: seconds under a minute, whole minutes
    /// under an hour, then hours and minutes.
    #[test]
    fn estimates_read_plainly() {
        assert_eq!(about(Duration::from_secs(18)), "18 s");
        assert_eq!(about(Duration::from_secs(80)), "1 min");
        assert_eq!(about(Duration::from_secs(211)), "4 min");
        assert_eq!(about(Duration::from_mins(65)), "1 h 5 min");
    }

    /// Once the shaders are translated, the same graph shows the builders
    /// on the same columns: first starting, then how many build, the
    /// records done of those to build, the pace and about how long is left.
    /// The counts start where the translation's did, and grow in place.
    #[test]
    fn the_graph_turns_to_the_builders() {
        let now = Instant::now();
        let translating = drawn(
            &translating_row(
                &Translation {
                    done: 26_400,
                    total: 26_503,
                    workers: 32,
                    busy: 12,
                    taken: Duration::from_secs(50),
                },
                32,
            ),
            296,
        );
        let starting = drawn(&building_row(&Tally::starting(24), 32, now), 296);
        assert_eq!(
            starting,
            format!(
                "● building    {}{} 0 of 24 busy · starting",
                EMPTY.repeat(24),
                " ".repeat(23)
            )
        );
        let tally = Tally {
            built: 190,
            identical: 10,
            queued: 1_310,
            slots: (0..24)
                .map(|record| Slot::Building { record, since: now })
                .collect(),
            pace: Some(6.2),
            left: Some(Duration::from_secs(211)),
            ..Tally::default()
        };
        let building = drawn(&building_row(&tally, 32, now), 296);
        assert_eq!(
            building,
            format!(
                "● building    {}{}24 of 24 busy ·   200 of 1,510 built · 6/s · about 4 min left",
                FILLED.repeat(24),
                " ".repeat(23)
            )
        );
        for line in [&starting, &building] {
            assert_eq!(column(line, "busy"), column(&translating, "busy"), "{line}");
        }
        let later = Tally {
            built: 1_190,
            queued: 310,
            ..tally
        };
        let grown = drawn(&building_row(&later, 32, now), 296);
        assert_eq!(column(&grown, "of 1,510"), column(&building, "of 1,510"));
    }

    /// The build's notes are rows of the panel's grid, a mark, a name and
    /// text, one for each kind there is, and none while the build goes
    /// well: the records left out by choice; while building, the workers
    /// waiting for memory and a slow build; the records refused and set
    /// aside. Done, only the counts that stay are left.
    #[test]
    fn notes_are_rows_of_the_grid() {
        let now = Instant::now();
        let well = Tally {
            built: 10,
            queued: 5,
            slots: vec![
                Slot::Building {
                    record: 1,
                    since: now
                };
                4
            ],
            ..Tally::default()
        };
        assert!(
            note_rows(&well, now, true)
                .iter()
                .all(|row| drawn(row, 76).is_empty())
        );
        let noted = Tally {
            refused: 2,
            left_out: 1_002,
            left_out_why: left_out_bit(RAYS_OFF_WHY),
            set_aside: 1,
            slots: vec![
                Slot::Memory,
                Slot::Building {
                    record: 1_234,
                    since: now.checked_sub(Duration::from_secs(45)).unwrap(),
                },
            ],
            ..well
        };
        let building: Vec<String> = note_rows(&noted, now, true)
            .iter()
            .map(|row| drawn(row, 76))
            .collect();
        assert_eq!(building[0], "");
        assert_eq!(
            building[1],
            "» left out    1,002 by design (ray tracing off)"
        );
        assert!(
            building[2].starts_with("! memory      1 waiting · "),
            "{}",
            building[2]
        );
        assert_eq!(building[3], "! slowest     #1,234 · 45 s");
        assert_eq!(building[4], "! refused     2");
        assert_eq!(building[5], "× set aside   1");
        let done: Vec<String> = note_rows(&noted, now, false)
            .iter()
            .map(|row| drawn(row, 76))
            .collect();
        assert_eq!(
            done,
            [
                "",
                "» left out    1,002 by design (ray tracing off)",
                "",
                "",
                "! refused     2",
                "× set aside   1"
            ]
        );
    }

    /// The refusal of a hit resolve while no structures are built, as the
    /// builders tell it.
    const RAYS_OFF_WHY: &str =
        "never built, by choice: a resolve of traced rays' hits while no structures are built";

    /// Records left out by choice name the reasons seen, in a set order:
    /// with ray tracing on, the heap compaction and mist passes, and no
    /// word of ray tracing; a reason none names is the list's.
    #[test]
    fn left_out_names_its_reasons() {
        let heap = "never built, by choice: the heap compaction pass, which RAVANA_LEAVE_OUT leaves out by default";
        let mist = "never built, by choice: the mist pass, which RAVANA_MIST_PASS=0 or RAVANA_LEAVE_OUT leaves out";
        let listed = "never built, by choice: a program RAVANA_LEAVE_OUT names";
        assert_eq!(
            left_out_names(left_out_bit(mist) | left_out_bit(heap)),
            "heap compaction, mist"
        );
        assert_eq!(
            left_out_names(left_out_bit(RAYS_OFF_WHY) | left_out_bit(heap)),
            "ray tracing off, heap compaction"
        );
        assert_eq!(left_out_names(left_out_bit(listed)), "RAVANA_LEAVE_OUT");
        let tally = Tally {
            left_out: 2,
            left_out_why: left_out_bit(heap) | left_out_bit(mist),
            ..Tally::default()
        };
        assert_eq!(
            drawn(&note_rows(&tally, Instant::now(), false)[1], 76),
            "» left out    2 by design (heap compaction, mist)"
        );
    }

    /// A whole build says in the accent that it runs once, and until its
    /// first 10,000 pipelines are built that it speeds up after them; a
    /// smaller build, and a build that is done, say nothing of it.
    #[test]
    fn a_whole_build_says_it_runs_once() {
        let now = Instant::now();
        let whole = Tally {
            built: 1_200,
            queued: 25_690,
            ..Tally::default()
        };
        assert_eq!(
            drawn(&note_rows(&whole, now, true)[0], 76),
            "» one time    again only after a Ravana or graphics driver update\n              builds speed up after the first 10,000 pipelines"
        );
        let later = Tally {
            built: 12_000,
            queued: 14_890,
            ..Tally::default()
        };
        assert_eq!(
            drawn(&note_rows(&later, now, true)[0], 76),
            "» one time    again only after a Ravana or graphics driver update"
        );
        let small = Tally {
            built: 1_200,
            queued: 310,
            ..Tally::default()
        };
        assert_eq!(drawn(&note_rows(&small, now, true)[0], 76), "");
        assert_eq!(drawn(&note_rows(&whole, now, false)[0], 76), "");
    }

    /// A moment of a warm before play, for the run panel's tests.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(crate) enum Moment {
        /// The shaders being translated.
        Translating,
        /// The shaders just translated and the builders starting.
        Switching,
        /// The pipelines being built.
        Building,
        /// Everything done.
        Done,
    }

    /// The warm's lines at `moment`, as the warm writes them on a PC that
    /// translates on 32 workers and builds on 24, ray tracing off: the
    /// workers graph, then the build's notes, the records left out by
    /// choice among them once the builders build.
    pub(crate) fn lines_at(moment: Moment) -> Vec<Row> {
        let now = Instant::now();
        let graph = match moment {
            Moment::Translating => translating_row(
                &Translation {
                    done: 16_816,
                    total: 26_503,
                    workers: 32,
                    busy: 32,
                    taken: Duration::from_millis(31_550),
                },
                32,
            ),
            Moment::Switching => building_row(&Tally::starting(24), 32, now),
            Moment::Building => {
                let tally = Tally {
                    built: 1_190,
                    identical: 10,
                    queued: 310,
                    slots: (0..24)
                        .map(|record| Slot::Building {
                            record,
                            since: now.checked_sub(Duration::from_millis(400)).unwrap(),
                        })
                        .collect(),
                    pace: Some(6.2),
                    left: Some(Duration::from_secs(52)),
                    ..Tally::default()
                };
                building_row(&tally, 32, now)
            }
            Moment::Done => Row::text(Vec::new()),
        };
        let mut lines = vec![graph];
        let left_out = Tally {
            left_out: 1_002,
            left_out_why: left_out_bit(RAYS_OFF_WHY),
            ..Tally::default()
        };
        if matches!(moment, Moment::Building | Moment::Done) {
            lines.extend(note_rows(&left_out, now, moment == Moment::Building));
        } else {
            lines.extend((1..LINES).map(|_| Row::text(Vec::new())));
        }
        lines
    }
}
