//! `ravana warm`: the game's pipelines built on this PC ahead of play, so
//! that the game finds them in the graphics driver's cache instead of
//! waiting for them. The driver keeps what it builds by program and card,
//! so the builds run in processes started as the prepared game image: each
//! builds a run of the records of the game's pipeline pack, one after
//! another, and tells of each on its output. A process that crashes or
//! stops answering costs only the record it was at, which is set aside
//! until the translator, the driver, the card or the game changes.

use std::collections::{HashSet, VecDeque};
use std::fmt::Write as _;
use std::fs::{File, OpenOptions};
use std::io::{BufRead as _, BufReader, IsTerminal as _, Read as _, Write as _};
use std::os::windows::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use ravana_core::Config;
use ravana_core::progress::{self, Line, Progress, Stage, Surface, Tone, Unit};

use crate::run::Prepared;

/// Records a process builds before another takes its place, so that the
/// compiler's memory goes with it now and then.
const CHUNK: usize = 200;

/// How long a process may go without a word before it is taken to hang.
const HUSH: Duration = Duration::from_secs(180);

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
    /// The physical memory builds took at their most, in MiB, sorted.
    memory: Vec<u32>,
}

impl Outcome {
    /// What it did, in one line.
    fn summary(&self) -> String {
        let ready = progress::grouped(self.before + self.built + self.refused);
        let total = progress::grouped(self.total);
        if !self.started {
            return format!("Pipelines: {ready} of {total} ready for this game, driver and card.");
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
                progress::bytes(u64::from(self.memory[(self.memory.len() - 1) * share / 100]) << 20)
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
/// PC.
///
/// # Errors
///
/// Returns an error when the game cannot be prepared, its pack cannot be
/// read, or its image cannot build pipelines.
pub(crate) fn command(config: &Config, options: Options) -> Result<ExitCode> {
    let game = crate::run::prepare_game(config)?;
    let outcome = warm(config, &game, options)?;
    println!("{}", outcome.summary());
    Ok(ExitCode::SUCCESS)
}

/// Before `ravana run` starts the game: builds the pipelines not yet built
/// for it, on a console only, where the panel shows it. A warm that cannot
/// go on is told of, and the game starts all the same.
pub(crate) fn before_play(config: &Config, game: &Prepared) {
    if !std::io::stderr().is_terminal() {
        return;
    }
    match warm(config, game, Options::default()) {
        Ok(outcome) if outcome.started => eprintln!("{}\n", outcome.summary()),
        Ok(_) => {}
        Err(error) => eprintln!(
            "Pipelines were not built ahead: {error:#}. They are built while the game plays.\n"
        ),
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
    /// Runs of records not yet given to a process: first and count.
    queue: Mutex<VecDeque<(usize, usize)>>,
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
    /// The marks of records told of.
    marks: Mutex<File>,
    /// The marks of records set aside.
    bad: Mutex<File>,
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

    /// The next run of records, unless a worker stopped the warm.
    fn next(&self) -> Option<(usize, usize)> {
        if lock(&self.failed).is_some() || self.until.is_some_and(|until| Instant::now() >= until) {
            return None;
        }
        let mut queue = lock(&self.queue);
        let left = self
            .most
            .saturating_sub(self.handed.load(Ordering::Acquire));
        let (first, count) = queue.pop_front().filter(|_| left > 0)?;
        let given = count.min(left);
        if given < count {
            queue.push_front((first + given, count - given));
        }
        self.handed.fetch_add(given, Ordering::AcqRel);
        Some((first, given))
    }

    /// Puts the run of `count` records from `first` back first in line.
    fn put_back(&self, first: usize, count: usize) {
        if count > 0 {
            lock(&self.queue).push_front((first, count));
        }
    }

    /// Stops the warm for `why`.
    fn fail(&self, why: String) {
        lock(&self.failed).get_or_insert(why);
    }

    /// Records what became of `record`, which took `mib` of memory at its
    /// most.
    fn told(&self, record: usize, mib: u32, outcome: &str, rest: &str) {
        lock(&self.memory).push(mib);
        let counter = if outcome == "built" {
            &self.built
        } else {
            &self.refused
        };
        counter.fetch_add(1, Ordering::Relaxed);
        self.left.fetch_sub(1, Ordering::Relaxed);
        self.stage.advance(1);
        let _ = writeln!(lock(&self.marks), "{record} {outcome} {rest}");
    }

    /// Sets `record` aside for `why`.
    fn set_aside(&self, record: usize, why: &str) {
        self.set_aside.fetch_add(1, Ordering::Relaxed);
        self.left.fetch_sub(1, Ordering::Relaxed);
        self.stage.advance(1);
        let _ = writeln!(lock(&self.bad), "{record} {why}");
    }
}

/// Locks `mutex`, whatever a panicking holder left.
fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Builds the pipelines not yet built for `game` on this PC, showing them
/// on a live panel when there is a console.
///
/// # Errors
///
/// Returns an error when the pack cannot be read or written, or the image
/// cannot build pipelines.
fn warm(config: &Config, game: &Prepared, options: Options) -> Result<Outcome> {
    let archive = game.game_dir.join(ARCHIVE);
    let pack = pack_path(config, &archive)?;
    let derived = derived_path(&pack);
    let played =
        std::fs::read(&derived).map_or(0, |bytes| ravana_shader::pack::derived::count(&bytes));
    let (card, fingerprint) = fingerprint(game, &pack);
    let folder = config.cache_dir().join("pipelines").join("warm");
    config.create_dir(&folder)?;
    let marks_path = folder.join(format!("{fingerprint}.done"));
    let bad_path = folder.join(format!("{fingerprint}.bad"));
    let (done, bad) = if options.again {
        (HashSet::new(), HashSet::new())
    } else {
        (records_in(&marks_path), records_in(&bad_path))
    };
    let known = read_header(&pack)
        .ok()
        .and_then(|header| ravana_shader::pack::record_counts(&header).ok());
    if let Some((graphics, compute)) = known {
        let total = graphics + compute + played;
        if (0..total).all(|record| done.contains(&record) || bad.contains(&record)) {
            return Ok(Outcome {
                total: total as u64,
                before: (0..total).filter(|record| done.contains(record)).count() as u64,
                ..Outcome::default()
            });
        }
    }
    let began = Instant::now();
    let panel = Progress::start_with_lines(
        "warming pipelines",
        card,
        &[("pack", Unit::Bytes), ("pipelines", Unit::Items)],
        2,
        surface(),
    );
    ready_pack(&archive, &pack, known.is_some(), &panel.stage(0))?;
    let header = read_header(&pack)?;
    let (graphics, compute) = ravana_shader::pack::record_counts(&header)
        .with_context(|| format!("reading {}", pack.display()))?;
    let total = graphics + compute + played;
    let pending: Vec<usize> = (0..total)
        .filter(|record| !done.contains(record) && !bad.contains(record))
        .collect();
    let before = (0..total).filter(|record| done.contains(record)).count() as u64;
    let stage = panel.stage(1);
    stage.tell_tenths();
    stage.begin(total as u64);
    stage.reach((total - pending.len()) as u64);
    let jobs = options
        .jobs
        .unwrap_or_else(|| {
            std::thread::available_parallelism().map_or(4, |threads| threads.get() * 2 / 3)
        })
        .clamp(1, MOST_JOBS);
    let shared = Shared {
        game,
        config,
        pack: &pack,
        derived: &derived,
        queue: Mutex::new(runs(&pending)),
        slots: Mutex::new(vec![Slot::Idle; jobs]),
        running: AtomicUsize::new(0),
        built: AtomicU64::new(0),
        refused: AtomicU64::new(0),
        set_aside: AtomicU64::new(0),
        left: AtomicU64::new(pending.len() as u64),
        memory: Mutex::new(Vec::new()),
        marks: Mutex::new(append(&marks_path, options.again)?),
        bad: Mutex::new(append(&bad_path, options.again)?),
        stage: Arc::clone(&stage),
        group: ravana_sys::process::Group::new().context("grouping the build processes")?,
        fruitless: AtomicUsize::new(0),
        failed: Mutex::new(None),
        handed: AtomicUsize::new(0),
        most: options.most.unwrap_or(usize::MAX),
        until: options.limit.map(|limit| Instant::now() + limit),
    };
    greet(&shared, graphics + compute)?;
    run_workers(&shared, &[panel.line(0), panel.line(1)], jobs);
    if let Some(why) = lock(&shared.failed).take() {
        stage.fail();
        drop(panel);
        bail!(why);
    }
    stage.finish();
    let _ = panel.finish();
    let mut memory = std::mem::take(&mut *lock(&shared.memory));
    memory.sort_unstable();
    Ok(Outcome {
        started: true,
        total: total as u64,
        before,
        built: shared.built.load(Ordering::Relaxed),
        refused: shared.refused.load(Ordering::Relaxed),
        set_aside: shared.set_aside.load(Ordering::Relaxed),
        taken: began.elapsed(),
        memory,
    })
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

/// The live panel on standard error, when it is a console.
fn surface() -> Option<Surface> {
    if !std::io::stderr().is_terminal() {
        return None;
    }
    ravana_sys::console::enable_colour();
    ravana_sys::console::restore_on_interrupt();
    Some(Surface {
        colour: std::env::var_os("NO_COLOR").is_none(),
        width: ravana_sys::console::width,
    })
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
/// the pack at `pack`.
fn derived_path(pack: &Path) -> PathBuf {
    let name = pack
        .file_name()
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
    pack.with_file_name(name.replacen("pack-", "derived-", 1))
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
    let parts = [
        ravana_shader::FINGERPRINT,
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

/// The records a marks file at `path` names, each line's first word.
fn records_in(path: &Path) -> HashSet<usize> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| line.split_whitespace().next()?.parse().ok())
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

/// `records`, in order, as runs of consecutive records of at most
/// [`CHUNK`]: first and count.
fn runs(records: &[usize]) -> VecDeque<(usize, usize)> {
    let mut runs: VecDeque<(usize, usize)> = VecDeque::new();
    for &record in records {
        match runs.back_mut() {
            Some((first, count)) if *first + *count == record && *count < CHUNK => *count += 1,
            _ => runs.push_back((record, 1)),
        }
    }
    runs
}

/// A process of the image building `count` records from `first`.
///
/// # Errors
///
/// Returns an error when it cannot be started.
fn start(shared: &Shared<'_>, first: usize, count: usize) -> Result<Child> {
    let child = Command::new(&shared.game.image)
        .current_dir(&shared.game.game_dir)
        .env("RAVANA_WARM", format!("{first}+{count}"))
        .env("RAVANA_WARM_PACK", shared.pack)
        .env("RAVANA_WARM_DERIVED", shared.derived)
        .env("RAVANA_HOME", &shared.config.home)
        .env("RAVANA_GAME_DIR", &shared.game.game_dir)
        .env("RAVANA_CONSOLE", shared.config.console.key())
        .env_remove("RAVANA_LOG_FILE")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(IDLE_PRIORITY_CLASS | CREATE_NO_WINDOW)
        .spawn()
        .with_context(|| format!("starting {}", shared.game.image.display()))?;
    let _ = shared.group.add(&child);
    Ok(child)
}

/// Has a first process tell how many records the pack holds before the
/// others start, so an image that cannot build pipelines stops the warm
/// at once; `total` is the pack's records.
///
/// # Errors
///
/// Returns an error when the image does not answer, or counts the pack
/// otherwise.
fn greet(shared: &Shared<'_>, total: usize) -> Result<()> {
    let mut child = start(shared, 0, 0)?;
    let stdout = child
        .stdout
        .take()
        .context("no output from the game image")?;
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        let _ = BufReader::new(stdout).read_line(&mut line);
        let _ = sender.send(line);
    });
    let answer = receiver.recv_timeout(HELLO).unwrap_or_default();
    let status = if answer.is_empty() {
        let _ = child.kill();
        None
    } else {
        child.wait().ok()
    };
    let counted = answer
        .strip_prefix("warm ")
        .and_then(|count| count.trim().parse::<usize>().ok());
    match counted {
        Some(count) if count == total && status.is_some_and(|status| status.success()) => Ok(()),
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

/// Runs a process building `count` records from `first` for worker
/// `index`, recording each it tells of; how it ended.
///
/// # Errors
///
/// Returns an error when it cannot be started.
fn build(shared: &Shared<'_>, index: usize, first: usize, count: usize) -> Result<Ended> {
    let mut child = start(shared, first, count)?;
    let stdout = child
        .stdout
        .take()
        .context("no output from the game image")?;
    let child = Mutex::new(child);
    let heard = Mutex::new(Instant::now());
    let (over, hung, late) = (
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
                let due = shared.until.is_some_and(|until| Instant::now() >= until);
                if silent || due {
                    hung.store(silent, Ordering::Release);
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
                    let mib = words.nth(1).and_then(|mib| mib.parse().ok()).unwrap_or(0);
                    let tail = words.next().unwrap_or("refused");
                    let (outcome, rest) = tail.split_once(' ').unwrap_or((tail, ""));
                    shared.told(record, mib, outcome, rest);
                    told += 1;
                    at = None;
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
    let why = if hung {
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
/// process beside those running.
fn room(shared: &Shared<'_>) -> bool {
    let running = shared.running.load(Ordering::Acquire) as u64;
    ravana_sys::memory::status()
        .is_ok_and(|status| fits(status.commit_available, status.available_physical, running))
}

/// Whether `commit` of free commit and `physical` of free physical memory
/// leave room for one more process beside `running` ones, each counted at
/// what one takes.
const fn fits(commit: u64, physical: u64, running: u64) -> bool {
    commit >= COMMIT_FLOOR + PER_PROCESS * (running + 1)
        && physical >= PHYSICAL_FLOOR + PROCESS_RAM * (running + 1)
}

/// Worker `index`: gives runs of records to processes until none are
/// left, setting aside the record a process ended at and handing the rest
/// of its run on.
fn work(shared: &Shared<'_>, index: usize) {
    while let Some((first, count)) = shared.next() {
        shared.slot(index, Slot::Memory);
        while !room(shared) && shared.running.load(Ordering::Acquire) > 0 {
            std::thread::sleep(Duration::from_secs(1));
        }
        shared.slot(index, Slot::Starting);
        shared.running.fetch_add(1, Ordering::AcqRel);
        let ended = build(shared, index, first, count);
        shared.running.fetch_sub(1, Ordering::AcqRel);
        shared.slot(index, Slot::Idle);
        let ended = match ended {
            Ok(ended) => ended,
            Err(error) => {
                shared.put_back(first, count);
                shared.fail(format!("{error:#}"));
                return;
            }
        };
        if ended.told == 0 && ended.at.is_none() && !ended.late {
            if shared.fruitless.fetch_add(1, Ordering::AcqRel) + 1 >= MOST_FRUITLESS {
                shared.put_back(first, count);
                shared.fail(format!(
                    "the game image stopped before building any pipeline: {}",
                    ended.why
                ));
                return;
            }
        } else {
            shared.fruitless.store(0, Ordering::Release);
        }
        let end = first + count;
        match ended.at {
            Some(record) if ended.crashed && room(shared) => {
                shared.set_aside(record, &ended.why);
                shared.put_back(record + 1, end - record - 1);
            }
            Some(record) => shared.put_back(record, end - record),
            None => shared.put_back(first + ended.told, count - ended.told.min(count)),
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
            Slot::Idle => (Tone::Quiet, "▱"),
            Slot::Memory => (Tone::Warning, "▱"),
            Slot::Starting => (Tone::Accent, "▰"),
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
                (tone, "▰")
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
    use std::collections::VecDeque;

    use super::{CHUNK, Outcome, crashed, fits, runs};

    /// Records fall into runs of consecutive ones, none longer than a
    /// process takes.
    #[test]
    fn records_run_in_chunks() {
        let records: Vec<usize> = (0..CHUNK + 5).chain([300, 301, 305]).collect();
        assert_eq!(
            runs(&records),
            VecDeque::from([(0, CHUNK), (CHUNK, 5), (300, 2), (305, 1)])
        );
        assert!(runs(&[]).is_empty());
    }

    /// A process starts only while it leaves the PC at least 4 GiB of free
    /// memory and 2 GiB of commit, counting those running at what one
    /// takes.
    #[test]
    fn processes_leave_memory_free() {
        let gib = 1_u64 << 30;
        assert!(fits(40 * gib, 24 * gib, 0));
        assert!(fits(40 * gib, 24 * gib, 8));
        assert!(!fits(40 * gib, 24 * gib, 18));
        assert!(!fits(40 * gib, 5 * gib, 0));
        assert!(!fits(2 * gib, 24 * gib, 0));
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
                "half took under 50.0 MiB, 99 in 100 under 99.0 MiB, the most 100.0 MiB."
            ),
            "{}",
            measured.summary()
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
    }
}
