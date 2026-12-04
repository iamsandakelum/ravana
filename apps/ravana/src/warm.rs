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
//! until the translator, the driver, the card or the game changes.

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
use ravana_core::panel::Surface;
use ravana_core::progress::{self, Line, Progress, Spec, Stage, Tone, Unit};

use crate::run::Prepared;

/// The warm's stages, as its live panel shows them: the shaders
/// translated, the pack read and the pipelines built.
const STAGES: [Spec; 3] = [
    Spec {
        name: "shaders",
        unit: Unit::Items,
        did: "translated",
        waits: "waiting",
    },
    Spec {
        name: "pack",
        unit: Unit::Bytes,
        did: "read",
        waits: "after the shaders",
    },
    Spec {
        name: "pipelines",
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

/// What a warm did.
#[derive(Debug, Default)]
struct Outcome {
    /// Whether it had anything to build.
    started: bool,
    /// The pack's records.
    total: u64,
    /// Those built or refused before.
    before: u64,
    /// Those built now.
    built: u64,
    /// Those the PC has no pipeline for, or the game makes another way.
    refused: u64,
    /// Those set aside for ending their process.
    set_aside: u64,
    /// How long it took.
    taken: Duration,
    /// The physical memory builds took at their most, in whole MiB rounded
    /// down, sorted; a share is told as under the MiB above its value.
    memory: Vec<u32>,
}

impl Outcome {
    /// What it did, in one line.
    fn summary(&self) -> String {
        let ready = progress::grouped(self.before + self.built + self.refused);
        let total = progress::grouped(self.total);
        if !self.started {
            let mut summary =
                format!("Pipelines: {ready} of {total} ready for this game, driver and card.");
            if self.set_aside > 0 {
                let _ = write!(
                    summary,
                    " {} were set aside earlier when their build process failed; `ravana warm --again` builds them again.",
                    progress::grouped(self.set_aside)
                );
            }
            return summary;
        }
        let mut summary = format!(
            "Pipelines: {} built, {} refused, {} set aside in {}; {ready} of {total} ready.",
            progress::grouped(self.built),
            progress::grouped(self.refused),
            progress::grouped(self.set_aside),
            progress::duration(self.taken)
        );
        if let Some(&most) = self.memory.last() {
            let at = |share: usize| {
                let mib = self.memory[(self.memory.len() - 1) * share / 100];
                progress::bytes((u64::from(mib) + 1) << 20)
            };
            let _ = write!(
                summary,
                " Memory a build took: half took under {}, 99 in 100 under {}, the most {}.",
                at(50),
                at(99),
                progress::bytes(u64::from(most) << 20)
            );
        }
        summary
    }
}

/// `ravana warm`: builds the pipelines not yet built for the game on this
/// PC, with a live panel unless `plain` asks for lines; news of the cache
/// is a row before it.
///
/// # Errors
///
/// Returns an error when the game cannot be prepared, its pack cannot be
/// read, or its image cannot build pipelines.
pub(crate) fn command(config: &Config, options: Options, plain: bool) -> Result<ExitCode> {
    let game = crate::run::prepare_game(config)?;
    if let Some((mark, text)) = game.renewed.row() {
        crate::terminal::note(mark, &text, plain);
    }
    let outcome = warm(config, &game, options, plain)?;
    println!("{}", outcome.summary());
    Ok(ExitCode::SUCCESS)
}

/// What a warm before play did, for the run's panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ahead {
    /// So many of the pack's pipelines are ready.
    Ready {
        /// Those ready.
        ready: u64,
        /// The pack's pipelines.
        total: u64,
    },
    /// The warm could not go on.
    Failed,
}

/// Before `ravana run` starts the game: builds the pipelines not yet built
/// for it, on a console only, where the panel shows it. A warm that cannot
/// go on is told of, unless `quiet`, and the game starts all the same;
/// what the warm did, when it ran.
pub(crate) fn before_play(config: &Config, game: &Prepared, quiet: bool) -> Option<Ahead> {
    if !std::io::stderr().is_terminal() {
        return None;
    }
    let early = Options {
        early: true,
        ..Options::default()
    };
    match warm(config, game, early, false) {
        Ok(outcome) => {
            if outcome.started && !quiet {
                eprintln!("{}\n", outcome.summary());
            }
            Some(Ahead::Ready {
                ready: outcome.before + outcome.built + outcome.refused,
                total: outcome.total,
            })
        }
        Err(error) => {
            if !quiet {
                eprintln!(
                    "Pipelines were not built ahead: {error:#}. They are built while the game plays.\n"
                );
            }
            Some(Ahead::Failed)
        }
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
    /// The unpacked pack.
    pack: &'a Path,
    /// The pipelines the game derived in earlier play.
    derived: &'a Path,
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
    /// `mib` of memory at its most; a slow build's time is kept by its key.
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
    /// built before, since `began`.
    fn outcome(&self, shown: u64, before: u64, began: Instant) -> Outcome {
        let mut memory = std::mem::take(&mut *lock(&self.memory));
        memory.sort_unstable();
        Outcome {
            started: true,
            total: shown,
            before,
            built: self.built.load(Ordering::Relaxed),
            refused: self.refused.load(Ordering::Relaxed),
            set_aside: self.set_aside.load(Ordering::Relaxed),
            taken: began.elapsed(),
            memory,
        }
    }

    /// Sets `record` aside for `why`.
    fn set_aside(&self, record: usize, why: &str) {
        self.set_aside.fetch_add(1, Ordering::Relaxed);
        self.left.fetch_sub(1, Ordering::Relaxed);
        self.stage.advance(1);
        let _ = writeln!(lock(&self.bad), "{} {record} {why}", self.fingerprint);
    }
}

/// Locks `mutex`, whatever a panicking holder left.
fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Builds the pipelines not yet built for `game` on this PC, showing them
/// on a live panel when there is a console and `plain` does not ask for
/// lines.
///
/// # Errors
///
/// Returns an error when the pack cannot be read or written, or the image
/// cannot build pipelines.
fn warm(config: &Config, game: &Prepared, options: Options, plain: bool) -> Result<Outcome> {
    let archive = game.game_dir.join(ARCHIVE);
    let pack = pack_path(config, &archive)?;
    let derived = derived_path(config, &pack);
    let played =
        std::fs::read(&derived).map_or(0, |bytes| ravana_shader::pack::derived::count(&bytes));
    let (card, fingerprint) = fingerprint(game, &pack);
    let folder = config.cache_dir().join("pipelines");
    config.create_dir(&folder)?;
    let ((marks_path, bad_path), (done, bad)) = marks_of(&folder, &fingerprint, options.again);
    let known = read_header(&pack)
        .ok()
        .and_then(|header| ravana_shader::pack::record_counts(&header).ok());
    if let Some((graphics, compute)) = known {
        let total = graphics + compute + played;
        if (0..total).all(|record| done.contains(&record) || bad.contains(&record)) {
            return Ok(Outcome {
                total: total as u64,
                before: (0..total).filter(|record| done.contains(record)).count() as u64,
                set_aside: (0..total)
                    .filter(|record| !done.contains(record) && bad.contains(record))
                    .count() as u64,
                ..Outcome::default()
            });
        }
    }
    let began = Instant::now();
    let panel = Progress::start(
        "warming pipelines",
        &card,
        Vec::new(),
        &STAGES,
        2,
        surface(plain),
    );
    crate::shaders::keep_all(&archive, &config.cache_dir(), &panel.stage(0))?;
    ready_pack(&archive, &pack, known.is_some(), &panel.stage(1))?;
    let header = read_header(&pack)?;
    let (graphics, compute) = ravana_shader::pack::record_counts(&header)
        .with_context(|| format!("reading {}", pack.display()))?;
    let total = graphics + compute + played;
    let pending: Vec<usize> = (0..total)
        .filter(|record| !done.contains(record) && !bad.contains(record))
        .collect();
    let before = (0..total).filter(|record| done.contains(record)).count() as u64;
    let stage = panel.stage(2);
    stage.tell_tenths();
    stage.begin(total as u64);
    stage.reach((total - pending.len()) as u64);
    let jobs = jobs(options.jobs);
    let shared = Shared {
        game,
        config,
        pack: &pack,
        derived: &derived,
        queue: Mutex::new(VecDeque::new()),
        slots: Mutex::new(vec![Slot::Idle; jobs]),
        running: AtomicUsize::new(0),
        built: AtomicU64::new(0),
        refused: AtomicU64::new(0),
        set_aside: AtomicU64::new(0),
        left: AtomicU64::new(pending.len() as u64),
        memory: Mutex::new(Vec::new()),
        fingerprint: fingerprint.clone(),
        marks: Mutex::new(append(&marks_path, options.again)?),
        bad: Mutex::new(append(&bad_path, options.again)?),
        slow: Mutex::new(append(&folder.join(SLOW_FILE), false)?),
        keys: OnceLock::new(),
        heavy: OnceLock::new(),
        reserved: AtomicU64::new(0),
        stage: Arc::clone(&stage),
        group: ravana_sys::process::Group::new().context("grouping the build processes")?,
        fruitless: AtomicUsize::new(0),
        failed: Mutex::new(None),
        handed: AtomicUsize::new(0),
        most: options.most.unwrap_or(usize::MAX),
        until: options.limit.map(|limit| Instant::now() + limit),
    };
    let keys = greet(&shared, graphics + compute)?;
    let shown = line_up(
        &shared,
        pending,
        (&keys, graphics + compute),
        (before, total),
        options,
    );
    run_workers(&shared, &[panel.line(0), panel.line(1)], jobs);
    if let Some(why) = lock(&shared.failed).take() {
        stage.fail();
        drop(panel);
        bail!(why);
    }
    stage.finish();
    let _ = panel.finish();
    Ok(shared.outcome(shown, before, began))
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
    let earlier = Order::read(shared.config, shared.derived);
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
/// unpacked now unless it is `kept` already.
///
/// # Errors
///
/// Returns an error when it cannot be unpacked.
fn ready_pack(archive: &Path, pack: &Path, kept: bool, stage: &Stage) -> Result<()> {
    if !kept {
        return unpack(archive, pack, stage);
    }
    let size = std::fs::metadata(pack).map_or(0, |meta| meta.len());
    stage.begin(size);
    stage.reach(size);
    stage.finish();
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
                show(shared, lines);
                std::thread::park_timeout(LINES_EVERY);
            }
            show(shared, lines);
        });
        for worker in workers {
            let _ = worker.join();
        }
        over.store(true, Ordering::Release);
    });
}

/// The surface of the live panel on standard error: a console, or lines
/// when there is none or `plain` asks for them.
fn surface(plain: bool) -> Surface {
    crate::terminal::live(plain)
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

/// The card the pipelines are built on, in words, and what the marks of
/// built ones hold for: the translator, the card and its driver, the
/// program the driver keeps them for, and the pack, as 16 hex digits.
fn fingerprint(game: &Prepared, pack: &Path) -> (String, String) {
    let (name, driver) = ravana_d3d::probe::preferred_adapter()
        .unwrap_or_else(|_| (String::from("no graphics card"), None));
    let driver = driver.map_or_else(String::new, |driver| driver.to_string());
    let program = game.image.to_string_lossy().to_lowercase();
    let pack = pack
        .file_name()
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
    let translator = ravana_shader::fingerprint();
    let parts = [
        translator.as_str(),
        name.as_str(),
        driver.as_str(),
        program.as_str(),
        pack.as_str(),
    ];
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for byte in parts.iter().flat_map(|part| part.bytes().chain([0])) {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    let card = if driver.is_empty() {
        name
    } else {
        format!("{name} · driver {driver}")
    };
    (card, format!("{hash:016x}"))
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
        let mut slow: HashMap<String, (u32, u32)> = HashMap::new();
        for line in lines(SLOW_FILE).lines() {
            let mut words = line.split_whitespace();
            if let (Some(key), Some(Ok(ms))) = (words.next(), words.next().map(str::parse::<u32>)) {
                let mib = words.next().and_then(|mib| mib.parse().ok()).unwrap_or(0);
                let (longest, most) = slow.entry(key.to_owned()).or_default();
                *longest = (*longest).max(ms);
                *most = (*most).max(mib);
            }
        }
        Self {
            waited,
            used,
            derived,
            slow,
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

/// `bytes` in lowercase hex.
fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    })
}

/// A process of the image building `records`, or telling the pack's keys
/// when there are none.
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
    let child = Command::new(&shared.game.image)
        .current_dir(&shared.game.game_dir)
        .env("RAVANA_WARM", request)
        .env("RAVANA_WARM_PACK", shared.pack)
        .env("RAVANA_WARM_DERIVED", shared.derived)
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

/// Has a first process tell how many records the pack holds and each one's
/// key before the others start, so an image that cannot build pipelines
/// stops the warm at once; `total` is the pack's records. The keys, by
/// record.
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
    match counted {
        Some(count) if count == total && status.is_some_and(|status| status.success()) => {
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

/// Brings the panel's `lines` up to date: the counts, and what each
/// worker is doing.
fn show(shared: &Shared<'_>, lines: &[Arc<Line>; 2]) {
    let quiet = |text: &str| (Tone::Quiet, text.to_owned());
    let count = |tone: Tone, value: u64| {
        let tone = if value == 0 { Tone::Plain } else { tone };
        (tone, progress::grouped(value))
    };
    lines[0].set(vec![
        quiet("built "),
        count(Tone::Done, shared.built.load(Ordering::Relaxed)),
        quiet(" · queued "),
        count(Tone::Plain, shared.left.load(Ordering::Relaxed)),
        quiet(" · refused "),
        count(Tone::Warning, shared.refused.load(Ordering::Relaxed)),
        quiet(" · set aside "),
        count(Tone::Failed, shared.set_aside.load(Ordering::Relaxed)),
    ]);
    let slots = lock(&shared.slots).clone();
    let now = Instant::now();
    let mut pieces = vec![quiet("workers ")];
    let mut busy = 0;
    let mut slowest: Option<(usize, Duration)> = None;
    for slot in &slots {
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
    if let Ok(status) = ravana_sys::memory::status() {
        pieces.push(quiet(" · free memory "));
        pieces.push((Tone::Plain, progress::bytes(status.commit_available)));
    }
    lines[1].set(pieces);
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};

    use super::{CHUNK, Order, Outcome, crashed, fits, runs};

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

    /// The summary counts what was built and what is ready.
    #[test]
    fn sums_up() {
        let outcome = Outcome {
            started: true,
            total: 84_663,
            before: 40_000,
            built: 44_000,
            refused: 600,
            set_aside: 63,
            taken: std::time::Duration::from_secs(462),
            memory: Vec::new(),
        };
        assert_eq!(
            outcome.summary(),
            "Pipelines: 44,000 built, 600 refused, 63 set aside in 7:42; 84,600 of 84,663 ready."
        );
        let measured = Outcome {
            memory: (1..=100).collect(),
            ..outcome
        };
        assert!(
            measured.summary().ends_with(
                "half took under 51.0 MiB, 99 in 100 under 100.0 MiB, the most 100.0 MiB."
            ),
            "{}",
            measured.summary()
        );
        let small = Outcome {
            memory: vec![0, 0, 0, 3],
            ..measured
        };
        assert!(
            small
                .summary()
                .ends_with("half took under 1.0 MiB, 99 in 100 under 1.0 MiB, the most 3.0 MiB."),
            "{}",
            small.summary()
        );
        let idle = Outcome {
            total: 10,
            before: 10,
            ..Outcome::default()
        };
        assert_eq!(
            idle.summary(),
            "Pipelines: 10 of 10 ready for this game, driver and card."
        );
        let stuck = Outcome {
            total: 10,
            before: 4,
            set_aside: 6,
            ..Outcome::default()
        };
        assert_eq!(
            stuck.summary(),
            "Pipelines: 4 of 10 ready for this game, driver and card. 6 were set aside earlier when their build process failed; `ravana warm --again` builds them again."
        );
    }
}
