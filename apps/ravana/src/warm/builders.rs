//! The warm's builders, T9 F1 to F4: a few long-lived processes of the
//! image, each serving on several threads (`serve`), fed one record at a
//! time from one queue across every book, instead of a process for each run
//! of records. A builder keeps at most its threads' worth of records in
//! flight and is given the next the moment one is told of, so no process is
//! left with a tail of slow records while others stand idle.
//!
//! - Sizing: on mains power, before play and for `ravana warm`, three
//!   quarters of the logical processors compile at once (24 of 32), in
//!   builders of 8 threads, below normal priority, each builder asking
//!   Windows for full speed rather than efficiency; on battery a quarter of
//!   them, Windows left to choose; `--jobs` sets the count. The warm while
//!   the game plays stays quiet: one builder of two threads at idle
//!   priority, held to the efficiency cores at their lowest clocks, none of
//!   its builds on the performance cores, given nothing while the game is
//!   busy.
//! - Ending: past `--for`, or once the game ends the warm while it plays,
//!   every builder is ended at once, its records in flight left for the next
//!   warm; past `--most`, or when the image cannot build, nothing more is
//!   given out and the records in flight are built.
//! - Order: before play everything in scope must finish before the game
//!   starts, so the longest expected build goes first whatever book it is
//!   of; `ravana warm` keeps earlier play's records first, a warm cut short
//!   having built what play needs, and the longest first within each part.
//!   A record's expected time is the slow list's when it knows its key, else
//!   follows the size of its programs as its name was told with: 4 s from
//!   256 KiB, 1 s from 64 KiB, 0.15 s below.
//! - Memory: a record starts only while the free physical memory read now,
//!   less the expected peaks of the records in flight given out in the last
//!   two seconds, stays above 4 GiB and its own expected peak, and free
//!   commit likewise above 2 GiB, or when nothing is building. A record told
//!   of has given its memory back and counts no more. At most four records
//!   expected over 512 MiB build at once; while four do, the next record
//!   under 512 MiB goes ahead of the heavy ones waiting, so the other
//!   workers keep building. A record's expected peak is the slow list's
//!   MiB, else 128 MiB, or 384 MiB for programs of 256 KiB or more.
//! - Long builds: a record expected at 8 s or more is built on a thread held
//!   on the performance cores while it builds, at most one a performance
//!   core.
//! - A builder that crashes or goes silent for three minutes costs only its
//!   records in flight: they go to a quarantine builder of one thread, which
//!   builds them one at a time, and a record that ends it is set aside as
//!   before. A record building for 20 minutes is set aside and its builder
//!   ended once its other records are told of, or two minutes on. A builder
//!   is drained and replaced after 600 records, so the compiler's memory
//!   goes with it now and then.

use std::collections::VecDeque;
use std::io::{BufRead as _, BufReader, Write as _};
use std::path::Path;
use std::process::{Child, ChildStdin};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use ravana_core::progress::Line;
use ravana_sys::power::PowerSource;

use super::{LINES, Shared, Slot, Tally, f64_of, settle, show, time_left};

/// A process class below normal programs, above idle ones.
pub(super) const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x4000;

/// A process class below everything else the PC runs.
pub(super) const IDLE_PRIORITY_CLASS: u32 = 0x40;

/// Threads a builder serves on.
const THREADS: usize = 8;

/// Threads the warm while the game plays builds and names records on.
pub(super) const QUIET_THREADS: usize = 2;

/// The most compiles in flight `--jobs` may ask for.
const MOST_COMPILES: usize = 64;

/// Records a builder is told of before it is drained and replaced.
const RECYCLE: usize = 600;

/// How long a builder may go without a word while it builds before it is
/// taken to hang.
const HUSH: Duration = Duration::from_secs(180);

/// The longest one record may take to build before it is set aside.
const LONGEST_BUILD: Duration = Duration::from_mins(20);

/// How long a builder with a record past [`LONGEST_BUILD`] is given for
/// its other records before it is ended.
const STUCK_GRACE: Duration = Duration::from_secs(120);

/// How long a builder may take to say it serves.
const HELLO: Duration = Duration::from_secs(60);

/// Builders in a row that may end without telling of a record before the
/// warm stops.
const MOST_FRUITLESS: usize = 3;

/// How often the panel's lines are brought up to date and the builders
/// looked at.
const LOOK_EVERY: Duration = Duration::from_millis(200);

/// Free physical memory kept beside the builds, in bytes.
const PHYSICAL_FLOOR: u64 = 4 << 30;

/// Free commit kept beside the builds, in bytes.
const COMMIT_FLOOR: u64 = 2 << 30;

/// How long a started record's expected peak is counted against the free
/// memory read, before its build is taken to hold it already.
const RECENT: Duration = Duration::from_secs(2);

/// The expected peak past which a record is heavy, in MiB.
const HEAVY_MIB: u32 = 512;

/// The most heavy records building at once.
const MOST_HEAVY: usize = 4;

/// The expected peak of a record no warm measured, in MiB.
const PLAIN_MIB: u32 = 128;

/// The expected peak of a record of large programs no warm measured, in
/// MiB. It stays under [`HEAVY_MIB`]: nearly all builds measured slow peak
/// far below it, and the free memory read holds back the rare large one.
const LARGE_MIB: u32 = 384;

/// The bytes of programs from which a record is large.
const LARGE_BYTES: u64 = 256 << 10;

/// The bytes of programs from which a record is middling.
const MIDDLING_BYTES: u64 = 64 << 10;

/// The expected milliseconds of a record of large, middling and small
/// programs no warm measured.
const EXPECTED_MS: [u32; 3] = [4_000, 1_000, 150];

/// The expected milliseconds from which a record is built on a thread held
/// on the performance cores.
const PERFORMANCE_CORE_MS: u32 = 8_000;

/// How many compiles run at once, in how many builders, at which priority.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Sizing {
    /// Builders building at once, the quarantine's not counted.
    pub(super) builders: usize,
    /// Threads each serves on.
    pub(super) threads: usize,
    /// The builders' process class.
    pub(super) priority: u32,
    /// Whether they run quietly, as while the game plays.
    pub(super) quiet: bool,
}

/// The sizing for `logical` processors on `power`: `jobs` compiles when
/// asked, 1 to 64, else three quarters of the processors on mains power and
/// a quarter on battery, at least one, in builders of 8 threads below normal
/// priority; one builder of two threads at idle priority when `quiet`.
pub(super) fn sizing(
    jobs: Option<usize>,
    logical: usize,
    power: PowerSource,
    quiet: bool,
) -> Sizing {
    if quiet {
        return Sizing {
            builders: 1,
            threads: QUIET_THREADS,
            priority: IDLE_PRIORITY_CLASS,
            quiet: true,
        };
    }
    let share = match power {
        PowerSource::Battery => logical / 4,
        PowerSource::Mains | PowerSource::Unknown => logical * 3 / 4,
    };
    let compiles = jobs.unwrap_or(share).clamp(1, MOST_COMPILES);
    let threads = compiles.min(THREADS);
    Sizing {
        builders: compiles.div_ceil(threads),
        threads,
        priority: BELOW_NORMAL_PRIORITY_CLASS,
        quiet: false,
    }
}

/// A record to build: its book's place among the books built, its number
/// there, its expected milliseconds and MiB, and whether it is earlier
/// play's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Item {
    /// Its book's place.
    pub(super) book: usize,
    /// Its number in its book.
    pub(super) record: usize,
    /// How long it is expected to take, in milliseconds.
    pub(super) ms: u32,
    /// The memory it is expected to take at its most, in MiB.
    pub(super) mib: u32,
    /// Whether earlier play asked for it.
    pub(super) asked: bool,
}

/// What is expected of a record: the slow list's milliseconds and MiB
/// where it has them, `slow`, else as its programs of `bytes` say, the
/// smallest when not named.
pub(super) fn expected(slow: Option<(u32, u32)>, bytes: Option<u64>) -> (u32, u32) {
    let size = bytes.unwrap_or(0);
    let (ms, mib) = if size >= LARGE_BYTES {
        (EXPECTED_MS[0], LARGE_MIB)
    } else if size >= MIDDLING_BYTES {
        (EXPECTED_MS[1], PLAIN_MIB)
    } else {
        (EXPECTED_MS[2], PLAIN_MIB)
    };
    match slow {
        Some((known_ms, 0)) => (known_ms, mib),
        Some((known_ms, known_mib)) => (known_ms, known_mib),
        None => (ms, mib),
    }
}

/// Puts `items` in the order to build them: the longest expected first,
/// with earlier play's first of all when `by_play`, as `ravana warm` keeps
/// them, and in book and record order between equals.
pub(super) fn order(items: &mut [Item], by_play: bool) {
    items.sort_by_key(|item| {
        (
            by_play && !item.asked,
            std::cmp::Reverse(item.ms),
            item.book,
            item.record,
        )
    });
}

/// The memory a builder's next record must find free: whether `free` bytes
/// of physical memory and `commit` of free commit, less the `recent`
/// expected peaks of records started in the last two seconds, leave the
/// floors and the record's `expected` peak, with `heavy` heavy records
/// building; one more heavy than four never starts. With nothing building,
/// `idle`, a record starts whatever the memory, so a warm never waits for
/// itself.
pub(super) const fn admits(
    (free, commit): (u64, u64),
    recent: u64,
    (expected, heavy): (u32, usize),
    idle: bool,
) -> bool {
    if expected > HEAVY_MIB && heavy >= MOST_HEAVY {
        return false;
    }
    if idle {
        return true;
    }
    let need = (expected as u64) << 20;
    free.saturating_sub(recent) >= PHYSICAL_FLOOR + need
        && commit.saturating_sub(recent) >= COMMIT_FLOOR + need
}

/// The longest builds' hold on the performance cores: how many may build at
/// once, one a performance core, none on a processor of one core kind.
pub(super) fn long_slots(fast_logical: usize) -> usize {
    fast_logical / 2
}

/// What the build pass is told of a builder.
enum Event {
    /// A line builder `.0` said.
    Line(usize, String),
    /// Builder `.0`'s output closed: it ended.
    Ended(usize),
}

/// A record in flight on a builder.
#[derive(Debug, Clone, Copy)]
struct Flight {
    /// The record.
    item: Item,
    /// When it was given out, then when the builder began it.
    since: Instant,
    /// Whether its thread is held on the performance cores.
    long: bool,
}

/// A builder running.
struct Builder {
    /// Its number, which its events carry.
    id: usize,
    /// The process.
    child: Child,
    /// Its standard input, until it is closed.
    input: Option<ChildStdin>,
    /// The threads it serves on.
    threads: usize,
    /// Its records in flight.
    flights: Vec<Flight>,
    /// Records it told of.
    told: usize,
    /// When it last said anything.
    heard: Instant,
    /// When it started.
    started: Instant,
    /// Whether it said it serves.
    ready: bool,
    /// Whether it is the quarantine, building one record at a time.
    quarantine: bool,
    /// Whether it is given no more records, to be ended once its records
    /// in flight are told of.
    draining: bool,
    /// Its record past the longest build, and since when that was seen.
    stuck: Option<(Item, Instant)>,
    /// Why it was ended, when the pass ended it.
    ended: Option<&'static str>,
}

impl Builder {
    /// Asks it to build `item`, its thread held on the performance cores
    /// when `long`; false when it no longer listens.
    fn give(&mut self, word: &str, item: Item, long: bool) -> bool {
        let Some(input) = self.input.as_mut() else {
            return false;
        };
        let hold = if long { " long" } else { "" };
        let line = format!("build {word} {}{hold}\n", item.record);
        if input
            .write_all(line.as_bytes())
            .and_then(|()| input.flush())
            .is_err()
        {
            return false;
        }
        self.flights.push(Flight {
            item,
            since: Instant::now(),
            long,
        });
        true
    }

    /// Ends it now, for `why`, its peak commit counted first.
    fn end(&mut self, why: &'static str) {
        self.note_peak();
        self.ended.get_or_insert(why);
        drop(self.input.take());
        let _ = self.child.kill();
    }

    /// Counts its process's peak commit into [`PEAK_COMMIT`].
    fn note_peak(&self) {
        use std::os::windows::io::AsHandle as _;
        let peak = ravana_sys::memory::process_of(self.child.as_handle()).peak_private;
        PEAK_COMMIT.fetch_max(peak, Ordering::Relaxed);
    }
}

/// The most memory a builder committed, of those counted since the start.
static PEAK_COMMIT: AtomicU64 = AtomicU64::new(0);

/// The most memory a builder committed, of those counted since the start.
pub(super) fn peak_commit() -> u64 {
    PEAK_COMMIT.load(Ordering::Relaxed)
}

/// What the build pass works with: the books built, by place, each with
/// the word requests name it by; how big and how quiet the builders are;
/// how to start one, on so many threads at a process class; the panel's
/// lines; the most records to give out, and when to end.
pub(super) struct Pass<'p, 'a> {
    /// The books, by place.
    pub(super) books: Vec<&'p Shared<'a>>,
    /// The builders' sizing.
    pub(super) sizing: Sizing,
    /// Starts a builder serving on the threads asked at the class asked.
    pub(super) start: &'p dyn Fn(usize, u32) -> anyhow::Result<Child>,
    /// The panel's lines of the builders: the workers graph and the
    /// build's notes.
    pub(super) lines: &'p [Arc<Line>; LINES],
    /// The most workers the workers graph shows, which keeps its cells one
    /// size from the translation to the builders.
    pub(super) span: usize,
    /// The most records to give out.
    pub(super) most: usize,
    /// When to end the builders, their records in flight left for the next
    /// warm.
    pub(super) until: Option<Instant>,
    /// What a warm while the game plays shares with its builders.
    pub(super) quiet: Option<&'p super::during::Quiet>,
    /// The file the count of records left goes in every two seconds, for
    /// the game's figures; none but for the warm while the game plays.
    pub(super) status: Option<&'p Path>,
}

/// The word requests name the book at `place` among `books` by.
fn word_of(books: &[&Shared<'_>], place: usize) -> &'static str {
    books
        .get(place)
        .and_then(|shared| shared.book)
        .unwrap_or(super::keep::OWN_BOOK)
}

/// The place among `books` of the book requests name `word`.
fn place_of(books: &[&Shared<'_>], word: &str) -> Option<usize> {
    books
        .iter()
        .position(|shared| shared.book.unwrap_or(super::keep::OWN_BOOK) == word)
}

/// The build pass's state between looks.
struct State {
    /// Records not given out yet, in order.
    queue: VecDeque<Item>,
    /// Records of builders that crashed or hung, to build one at a time.
    quarantine: VecDeque<Item>,
    /// The builders running.
    builders: Vec<Builder>,
    /// The next builder's number.
    next: usize,
    /// Builders in a row that ended without telling of a record.
    fruitless: usize,
    /// Records given out.
    handed: usize,
    /// Whether the next record waits for memory.
    waiting: bool,
    /// Why the pass stopped, when a builder could not go on.
    failed: Option<String>,
    /// How many long builds may hold the performance cores at once.
    long_most: usize,
    /// Records told of before the builders began, as the names found them
    /// built or refused, which the pace leaves out.
    told_before: u64,
}

/// Builds `items` of `pass`'s books, in their order, on its builders,
/// telling each book of its records as the builders tell of them and
/// keeping the panel's lines up to date, until they are built or the pass
/// is due to end; why it stopped, when the image could not build
/// pipelines.
pub(super) fn run(pass: &Pass<'_, '_>, items: Vec<Item>) -> Option<String> {
    let (sender, events) = std::sync::mpsc::channel();
    let fast = ravana_sys::cpu::fast_sets().unwrap_or_default();
    let mut state = State {
        queue: items.into(),
        quarantine: VecDeque::new(),
        builders: Vec::new(),
        next: 0,
        fruitless: 0,
        handed: 0,
        waiting: false,
        failed: None,
        long_most: if pass.quiet.is_some() {
            0
        } else {
            long_slots(fast.len())
        },
        told_before: told(pass),
    };
    let began = Instant::now();
    let mut told = None;
    loop {
        if due(pass) {
            while let Ok(event) = events.try_recv() {
                if let Event::Line(id, line) = event {
                    heard(pass, &mut state, id, &line);
                }
            }
            end_all(&mut state);
            break;
        }
        let stopping = state.failed.is_some() || state.handed >= pass.most;
        if stopping {
            state.queue.clear();
            state.quarantine.clear();
        }
        start_wanted(pass, &mut state, &sender);
        let frames_keep_up = pass.quiet.is_none_or(super::during::Quiet::keeps_up);
        if frames_keep_up {
            feed(pass, &mut state);
        }
        if state.queue.is_empty()
            && state.quarantine.is_empty()
            && state
                .builders
                .iter()
                .all(|builder| builder.flights.is_empty())
        {
            break;
        }
        match events.recv_timeout(LOOK_EVERY) {
            Ok(Event::Line(id, line)) => heard(pass, &mut state, id, &line),
            Ok(Event::Ended(id)) => ended(pass, &mut state, id),
            Err(_) => {}
        }
        watch(&mut state);
        let counted = tally(pass, &state, began);
        tell_left(pass.status, counted.queued, &mut told);
        show(&counted, pass.lines, pass.span);
    }
    let last = tally(pass, &state, began);
    if last.queued == 0 {
        settle(&last, pass.lines);
    } else {
        show(&last, pass.lines, pass.span);
    }
    for builder in &mut state.builders {
        drop(builder.input.take());
    }
    for mut builder in state.builders {
        let deadline = Instant::now() + Duration::from_secs(10);
        while builder.child.try_wait().ok().flatten().is_none() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = builder.child.kill();
        let _ = builder.child.wait();
    }
    state.failed
}

/// How often the count of records left is written for the game's figures.
const STATUS_EVERY: Duration = Duration::from_secs(2);

/// Writes `left`, the records left, to `status` when it is given and two
/// seconds have passed since it was last written, at `told`.
fn tell_left(status: Option<&Path>, left: u64, told: &mut Option<Instant>) {
    let Some(path) = status else {
        return;
    };
    if told.is_some_and(|at| at.elapsed() < STATUS_EVERY) {
        return;
    }
    *told = Some(Instant::now());
    let _ = write_left(path, left);
}

/// Writes `left` to `path` whole: to a file beside it, then in its place,
/// so a reader never finds half a number.
///
/// # Errors
///
/// Returns the file system's error.
pub(super) fn write_left(path: &Path, left: u64) -> std::io::Result<()> {
    let part = path.with_extension("part");
    std::fs::write(
        &part,
        format!(
            "{left}
"
        ),
    )?;
    std::fs::rename(part, path)
}

/// Whether `pass` is due to end now: past its time, or a warm while the
/// game plays that was ended.
fn due(pass: &Pass<'_, '_>) -> bool {
    pass.until.is_some_and(|until| Instant::now() >= until)
        || pass.quiet.is_some_and(super::during::Quiet::stopped)
}

/// Ends every builder of `state` at once, its records in flight left
/// unmarked for the next warm.
fn end_all(state: &mut State) {
    for builder in &mut state.builders {
        builder.end("the warm was ended");
        builder.flights.clear();
    }
}

/// Starts the builders `state` wants: one more while fewer than the
/// sizing's build and records wait, and the quarantine while records wait
/// in it and none runs; a builder that cannot start stops the pass.
fn start_wanted(pass: &Pass<'_, '_>, state: &mut State, sender: &Sender<Event>) {
    let regular = state
        .builders
        .iter()
        .filter(|builder| !builder.quarantine && !builder.draining)
        .count();
    let quarantined = state.builders.iter().any(|builder| builder.quarantine);
    let wanted = if !state.quarantine.is_empty() && !quarantined {
        Some((1, true))
    } else if !state.queue.is_empty() && regular < pass.sizing.builders {
        Some((pass.sizing.threads, false))
    } else {
        None
    };
    let Some((threads, quarantine)) = wanted else {
        return;
    };
    match (pass.start)(threads, pass.sizing.priority) {
        Ok(mut child) => {
            let id = state.next;
            state.next += 1;
            let input = child.stdin.take();
            if let Some(output) = child.stdout.take() {
                let sender = sender.clone();
                std::thread::spawn(move || {
                    for line in BufReader::new(output).lines().map_while(Result::ok) {
                        if sender.send(Event::Line(id, line)).is_err() {
                            return;
                        }
                    }
                    let _ = sender.send(Event::Ended(id));
                });
            }
            let now = Instant::now();
            state.builders.push(Builder {
                id,
                child,
                input,
                threads,
                flights: Vec::new(),
                told: 0,
                heard: now,
                started: now,
                ready: false,
                quarantine,
                draining: false,
                stuck: None,
                ended: None,
            });
        }
        Err(error) => {
            state.failed.get_or_insert(format!("{error:#}"));
        }
    }
}

/// Gives the ready builders of `state` records while they have threads
/// free and the memory admits them: the quarantine one at a time from its
/// own queue, the others from the queue in order, [`next_place`]; a record
/// expected long holds its thread on the performance cores while such
/// holds are free.
fn feed(pass: &Pass<'_, '_>, state: &mut State) {
    state.waiting = false;
    let now = Instant::now();
    let memory = ravana_sys::memory::status().map_or((u64::MAX, u64::MAX), |status| {
        (status.available_physical, status.commit_available)
    });
    for index in 0..state.builders.len() {
        loop {
            let builder = &state.builders[index];
            if !builder.ready || builder.draining || builder.flights.len() >= builder.threads {
                break;
            }
            let quarantine = builder.quarantine;
            let flights = state.builders.iter().flat_map(|builder| &builder.flights);
            let heavy = flights
                .clone()
                .filter(|flight| flight.item.mib > HEAVY_MIB)
                .count();
            let longs = flights.clone().filter(|flight| flight.long).count();
            let idle = flights.clone().count() == 0;
            let recent = recent_peaks(flights, now);
            let source = if quarantine {
                &state.quarantine
            } else {
                &state.queue
            };
            let place = if quarantine {
                source.front().map(|_| 0)
            } else {
                next_place(source, heavy)
            };
            let Some((place, item)) =
                place.and_then(|place| source.get(place).map(|&item| (place, item)))
            else {
                if source.is_empty() {
                    break;
                }
                state.waiting = true;
                return;
            };
            if !admits(memory, recent, (item.mib, heavy), idle) {
                state.waiting = true;
                return;
            }
            let long = item.ms >= PERFORMANCE_CORE_MS && longs < state.long_most;
            let word = word_of(&pass.books, item.book);
            if !state.builders[index].give(word, item, long) {
                break;
            }
            if quarantine {
                state.quarantine.pop_front();
            } else {
                state.queue.remove(place);
                state.handed += 1;
            }
        }
    }
}

/// Where in `queue` the next record to give out stands, with `heavy` heavy
/// records building: the first, unless it is heavy while [`MOST_HEAVY`]
/// build, when the first record behind it under [`HEAVY_MIB`] goes ahead
/// of it; none when the queue is empty, or holds only heavy records then.
fn next_place(queue: &VecDeque<Item>, heavy: usize) -> Option<usize> {
    let first = queue.front()?;
    if first.mib <= HEAVY_MIB || heavy < MOST_HEAVY {
        return Some(0);
    }
    queue.iter().position(|item| item.mib <= HEAVY_MIB)
}

/// The expected peaks of `flights` given out in the last [`RECENT`] at
/// `now`, in bytes: memory their builds are about to take that the free
/// memory read may not show yet. A record told of has left its flight and
/// given its memory back, so it counts no more.
fn recent_peaks<'f>(flights: impl Iterator<Item = &'f Flight>, now: Instant) -> u64 {
    flights
        .filter(|flight| now.duration_since(flight.since) <= RECENT)
        .map(|flight| u64::from(flight.item.mib) << 20)
        .sum()
}

/// The workers graph's cells for `flights`, `capacity` of them, as many as
/// the builders compile at once: one for each record in flight, then one
/// for each of the `starting` threads of builders not yet ready, then idle
/// ones, the first of them waiting for memory when `waiting`. A builder
/// drained beside its replacement and the quarantine add no cells, so the
/// graph keeps its size while builders turn over.
fn slots_of<'f>(
    flights: impl Iterator<Item = &'f Flight>,
    starting: usize,
    capacity: usize,
    waiting: bool,
) -> Vec<Slot> {
    let mut slots: Vec<Slot> = flights
        .map(|flight| Slot::Building {
            record: flight.item.record,
            since: flight.since,
        })
        .collect();
    slots.extend(std::iter::repeat_n(Slot::Starting, starting));
    slots.truncate(capacity);
    slots.resize(capacity, Slot::Idle);
    if waiting && let Some(slot) = slots.iter_mut().find(|slot| matches!(slot, Slot::Idle)) {
        *slot = Slot::Memory;
    }
    slots
}

/// Takes in `line`, said by builder `id` of `state`: it serves, began a
/// record, told of one, which goes to its book, or is still building.
fn heard(pass: &Pass<'_, '_>, state: &mut State, id: usize, line: &str) {
    let Some(builder) = state.builders.iter_mut().find(|builder| builder.id == id) else {
        return;
    };
    builder.heard = Instant::now();
    let mut words = line.splitn(7, ' ');
    let verb = words.next().unwrap_or_default();
    if verb == "serve" {
        builder.ready = true;
        return;
    }
    let (Some(word), Some(Ok(record))) = (words.next(), words.next().map(str::parse::<usize>))
    else {
        return;
    };
    let Some(place) = place_of(&pass.books, word) else {
        return;
    };
    let at = builder
        .flights
        .iter()
        .position(|flight| flight.item.book == place && flight.item.record == record);
    match (verb, at) {
        ("at", Some(at)) => {
            builder.flights[at].since = Instant::now();
            if let Some(shared) = pass.books.get(place) {
                shared.stage.show(&format!(
                    "#{}",
                    ravana_core::progress::grouped(record as u64)
                ));
            }
        }
        ("made", Some(at)) => {
            builder.flights.swap_remove(at);
            builder.told += 1;
            state.fruitless = 0;
            let ms = words
                .next()
                .and_then(|ms| ms.split('.').next()?.parse().ok())
                .unwrap_or(0);
            let mib = words.next().and_then(|mib| mib.parse().ok()).unwrap_or(0);
            let outcome = words.next().unwrap_or("refused");
            let rest = words.next().unwrap_or_default();
            if let Some(shared) = pass.books.get(place) {
                shared.told(record, ms, mib, outcome, rest);
            }
            if !builder.quarantine && builder.told >= RECYCLE && !builder.draining {
                builder.draining = true;
            }
            if builder.draining && builder.flights.is_empty() {
                drop(builder.input.take());
            }
        }
        _ => {}
    }
}

/// Takes in builder `id` of `state` ending: records it still held go to
/// the quarantine, or are set aside when it was the quarantine or it was
/// ended for a record past the longest build, the rest of its records
/// given out again; a builder that ended without telling of a record
/// counts towards the pass stopping.
fn ended(pass: &Pass<'_, '_>, state: &mut State, id: usize) {
    let Some(index) = state.builders.iter().position(|builder| builder.id == id) else {
        return;
    };
    let mut builder = state.builders.swap_remove(index);
    let status = builder.child.wait().ok();
    let why = builder.ended.map_or_else(
        || status.map_or_else(|| String::from("it ended"), |status| status.to_string()),
        String::from,
    );
    if let Some((stuck, _)) = builder.stuck {
        set_aside(pass, stuck, &why);
        for flight in builder.flights.iter().rev() {
            if flight.item != stuck {
                state.queue.push_front(flight.item);
            }
        }
    } else if builder.quarantine {
        for flight in &builder.flights {
            set_aside(pass, flight.item, &why);
        }
    } else {
        for flight in builder.flights.iter().rev() {
            state.quarantine.push_front(flight.item);
        }
    }
    let unasked = builder.input.is_some() || builder.ended.is_some();
    if builder.told == 0 && unasked && !builder.quarantine {
        state.fruitless += 1;
        if state.fruitless >= MOST_FRUITLESS {
            state.failed.get_or_insert(format!(
                "the game image stopped before building any pipeline: {why}"
            ));
        }
    }
}

/// Sets `item` aside in its book for `why`.
fn set_aside(pass: &Pass<'_, '_>, item: Item, why: &str) {
    if let Some(shared) = pass.books.get(item.book) {
        shared.set_aside(item.record, why);
    }
}

/// Looks at `state`'s builders: one not ready within a minute, or silent for
/// three minutes while it builds, is ended; one with a record past the
/// longest build is drained, and ended once its other records are told of
/// or two minutes on.
fn watch(state: &mut State) {
    let now = Instant::now();
    for builder in &mut state.builders {
        if builder.ended.is_some() {
            continue;
        }
        if !builder.ready && now.duration_since(builder.started) > HELLO {
            builder.end("it did not answer as a pipeline builder");
            continue;
        }
        if !builder.flights.is_empty() && now.duration_since(builder.heard) > HUSH {
            builder.end("silent for 180 s");
            continue;
        }
        if builder.stuck.is_none()
            && let Some(flight) = builder
                .flights
                .iter()
                .find(|flight| now.duration_since(flight.since) > LONGEST_BUILD)
        {
            builder.stuck = Some((flight.item, now));
            builder.draining = true;
        }
        if let Some((stuck, seen)) = builder.stuck {
            let alone = builder.flights.iter().all(|flight| flight.item == stuck);
            if alone || now.duration_since(seen) > STUCK_GRACE {
                builder.end("building one pipeline for over 20 minutes");
            }
        }
    }
}

/// What the panel's lines tell of `state` after `began`: the books' counts
/// summed, the refusals apart from the records left out by choice, and the
/// workers graph's cells, as [`slots_of`] gives them.
fn tally(pass: &Pass<'_, '_>, state: &State, began: Instant) -> Tally {
    let sum = |count: fn(&Shared<'_>) -> u64| pass.books.iter().map(|shared| count(shared)).sum();
    let built: u64 = sum(|shared| shared.built.load(std::sync::atomic::Ordering::Relaxed));
    let identical: u64 = sum(|shared| shared.identical.load(std::sync::atomic::Ordering::Relaxed));
    let refused: u64 = sum(|shared| shared.refused.load(std::sync::atomic::Ordering::Relaxed));
    let left_out: u64 = sum(|shared| shared.left_out.load(std::sync::atomic::Ordering::Relaxed));
    let left_out_why = pass.books.iter().fold(0, |bits, shared| {
        bits | shared
            .left_out_why
            .load(std::sync::atomic::Ordering::Relaxed)
    });
    let set_aside: u64 = sum(|shared| shared.set_aside.load(std::sync::atomic::Ordering::Relaxed));
    let queued: u64 = sum(|shared| shared.left.load(std::sync::atomic::Ordering::Relaxed));
    let starting = state
        .builders
        .iter()
        .filter(|builder| !builder.ready && !builder.quarantine && !builder.draining)
        .map(|builder| builder.threads.saturating_sub(builder.flights.len()))
        .sum();
    let slots = slots_of(
        state.builders.iter().flat_map(|builder| &builder.flights),
        starting,
        pass.sizing.builders * pass.sizing.threads,
        state.waiting,
    );
    let now_told = (built + identical + refused + set_aside).saturating_sub(state.told_before);
    let taken = began.elapsed();
    let seconds = taken.as_secs_f64();
    Tally {
        left: time_left(now_told, queued, taken),
        built,
        identical,
        queued,
        refused: refused.saturating_sub(left_out),
        left_out,
        left_out_why,
        set_aside,
        slots,
        pace: (seconds >= 1.0).then(|| f64_of(now_told) / seconds),
        starting: state.handed == 0,
        taken,
    }
}

/// The records `pass`'s books have told of so far: built, found built,
/// refused or set aside.
fn told(pass: &Pass<'_, '_>) -> u64 {
    let ordering = std::sync::atomic::Ordering::Relaxed;
    pass.books
        .iter()
        .map(|shared| {
            shared.built.load(ordering)
                + shared.identical.load(ordering)
                + shared.refused.load(ordering)
                + shared.set_aside.load(ordering)
        })
        .sum()
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::process::Child;
    use std::sync::Arc;
    use std::sync::atomic::Ordering;
    use std::time::{Duration, Instant};

    use ravana_core::progress::Progress;
    use ravana_sys::power::PowerSource;

    use super::{
        BELOW_NORMAL_PRIORITY_CLASS, Flight, HEAVY_MIB, IDLE_PRIORITY_CLASS, Item, Pass, Sizing,
        Slot, admits, expected, long_slots, next_place, order, recent_peaks, run, sizing, slots_of,
        write_left,
    };
    use crate::warm::during::Quiet;
    use crate::warm::tests::silent_server;

    /// A pass past its time, or whose warm while the game plays was ended,
    /// ends its builders at once and leaves their records in flight, where
    /// waiting for them would never end: the builder here says it serves
    /// and then tells of nothing.
    #[test]
    fn ends_its_builders_at_once() {
        let group = ravana_sys::process::Group::new().unwrap();
        let start = |_: usize, _: u32| -> anyhow::Result<Child> { Ok(silent_server(&group)?) };
        let (progress, _watch) = Progress::silent("", "", Vec::new(), &[], super::LINES);
        let lines: [Arc<ravana_core::progress::Line>; super::LINES] =
            std::array::from_fn(|place| progress.line(place));
        let items: Vec<Item> = (0..4)
            .map(|record| Item {
                book: 0,
                record,
                ms: 150,
                mib: 128,
                asked: false,
            })
            .collect();
        let quiet = Quiet::new(Arc::new(|| false));
        let began = Instant::now();
        let mut pass = Pass {
            books: Vec::new(),
            sizing: sizing(Some(2), 2, PowerSource::Mains, false),
            start: &start,
            lines: &lines,
            span: 4,
            most: usize::MAX,
            until: Some(began + Duration::from_secs(1)),
            quiet: None,
            status: None,
        };
        assert_eq!(run(&pass, items.clone()), None);
        assert!(began.elapsed() < Duration::from_secs(6));
        let stop = Arc::clone(&quiet.stop);
        let stopper = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(1));
            stop.store(true, Ordering::Release);
        });
        pass.until = None;
        pass.quiet = Some(&quiet);
        let began = Instant::now();
        assert_eq!(run(&pass, items), None);
        assert!(began.elapsed() < Duration::from_secs(6));
        stopper.join().unwrap();
    }

    /// The count of records left for the game's figures is written whole, a
    /// number and a line's end, each time in place of the last.
    #[test]
    fn writes_the_count_left_whole() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("warming.txt");
        write_left(&path, 1_234).unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "1234
"
        );
        write_left(&path, 7).unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "7
"
        );
        assert!(!path.with_extension("part").exists());
    }

    /// T9 F1 and F4: on mains power three quarters of the logical
    /// processors compile, 24 of 32 in three builders of 8, below normal
    /// priority; on battery a quarter, 8 in one; `--jobs` sets the count,
    /// 1 to 64, a count under 8 in one builder of that many threads; while
    /// the game plays one builder of two threads at idle priority.
    #[test]
    fn sizes_the_builders() {
        let made = |jobs, logical, power| sizing(jobs, logical, power, false);
        let builders = |count, threads| Sizing {
            builders: count,
            threads,
            priority: BELOW_NORMAL_PRIORITY_CLASS,
            quiet: false,
        };
        assert_eq!(made(None, 32, PowerSource::Mains), builders(3, 8));
        assert_eq!(made(None, 32, PowerSource::Unknown), builders(3, 8));
        assert_eq!(made(None, 32, PowerSource::Battery), builders(1, 8));
        assert_eq!(made(None, 16, PowerSource::Mains), builders(2, 8));
        assert_eq!(made(None, 2, PowerSource::Battery), builders(1, 1));
        assert_eq!(made(Some(28), 32, PowerSource::Battery), builders(4, 8));
        assert_eq!(made(Some(5), 32, PowerSource::Mains), builders(1, 5));
        assert_eq!(made(Some(500), 32, PowerSource::Mains), builders(8, 8));
        assert_eq!(made(Some(0), 32, PowerSource::Mains), builders(1, 1));
        assert_eq!(
            sizing(Some(24), 32, PowerSource::Mains, true),
            Sizing {
                builders: 1,
                threads: 2,
                priority: IDLE_PRIORITY_CLASS,
                quiet: true,
            }
        );
    }

    /// T9 F3: a record's expected time and memory are the slow list's
    /// where it has them, its memory from its programs' size where the list
    /// measured none; else 4 s and 384 MiB from 256 KiB of programs, 1 s
    /// from 64 KiB and 0.15 s below, 128 MiB both.
    #[test]
    fn expects_from_the_slow_list_or_the_size() {
        assert_eq!(expected(Some((9_000, 2_300)), Some(10)), (9_000, 2_300));
        assert_eq!(expected(Some((9_000, 0)), Some(300 << 10)), (9_000, 384));
        assert_eq!(expected(None, Some(256 << 10)), (4_000, 384));
        assert_eq!(expected(None, Some((256 << 10) - 1)), (1_000, 128));
        assert_eq!(expected(None, Some(64 << 10)), (1_000, 128));
        assert_eq!(expected(None, Some(100)), (150, 128));
        assert_eq!(expected(None, None), (150, 128));
    }

    /// Before play the longest expected goes first whatever book it is of;
    /// for `ravana warm` earlier play's go first, the longest first within
    /// each part; equals keep book and record order.
    #[test]
    fn orders_the_longest_first() {
        let item = |book, record, ms, asked| Item {
            book,
            record,
            ms,
            mib: 128,
            asked,
        };
        let mut items = vec![
            item(0, 5, 150, true),
            item(1, 2, 9_000, false),
            item(0, 1, 4_000, true),
            item(1, 1, 150, true),
            item(0, 3, 9_000, true),
        ];
        let records = |items: &[Item]| -> Vec<(usize, usize)> {
            items.iter().map(|item| (item.book, item.record)).collect()
        };
        order(&mut items, false);
        assert_eq!(
            records(&items),
            vec![(0, 3), (1, 2), (0, 1), (0, 5), (1, 1)]
        );
        order(&mut items, true);
        assert_eq!(
            records(&items),
            vec![(0, 3), (0, 1), (0, 5), (1, 1), (1, 2)]
        );
    }

    /// T9 F2: a record starts while free memory, less what records started
    /// in the last two seconds are expected to take, leaves 4 GiB and its
    /// own expected peak, and free commit 2 GiB and the same; a fifth heavy
    /// record never starts beside four; with nothing building one starts
    /// whatever the memory, but never a fifth heavy one.
    #[test]
    fn admits_records_by_their_memory() {
        let gib = |count: u64| count << 30;
        assert!(admits((gib(5), gib(3)), 0, (128, 0), false));
        assert!(!admits((gib(4), gib(3)), 0, (128, 0), false));
        assert!(!admits((gib(5), gib(2)), 0, (128, 0), false));
        assert!(!admits((gib(5), gib(3)), gib(1), (128, 0), false));
        assert!(admits((gib(10), gib(10)), 0, (2_300, 3), false));
        assert!(!admits((gib(10), gib(10)), 0, (2_300, 4), false));
        assert!(admits((gib(10), gib(10)), 0, (512, 4), false));
        assert!(admits((gib(1), gib(1)), 0, (2_300, 0), true));
        assert!(!admits((gib(64), gib(64)), 0, (600, 4), true));
    }

    /// The user's warm before play after a translation change: every record
    /// of large programs went first as heavy, four built and the other
    /// twenty workers stood idle behind them. A heavy record held back while
    /// four heavy ones build lets the first record behind it under 512 MiB
    /// go ahead; with fewer building, or a light record first, the first
    /// goes; with only heavy records left beside four building, none does.
    #[test]
    fn lighter_records_pass_heavy_ones_held_back() {
        let item = |record, mib| Item {
            book: 0,
            record,
            ms: 4_000,
            mib,
            asked: false,
        };
        let queue: VecDeque<Item> =
            [item(0, 640), item(1, 2_300), item(2, 384), item(3, 128)].into();
        assert_eq!(next_place(&queue, 3), Some(0));
        assert_eq!(next_place(&queue, 4), Some(2));
        let heavy_only: VecDeque<Item> = [item(0, 640), item(1, 2_300)].into();
        assert_eq!(next_place(&heavy_only, 4), None);
        assert_eq!(next_place(&VecDeque::new(), 0), None);
        let light_first: VecDeque<Item> = [item(0, 128), item(1, 2_300)].into();
        assert_eq!(next_place(&light_first, 4), Some(0));
        assert!(expected(None, Some(256 << 10)).1 <= HEAVY_MIB);
    }

    /// Long builds are held one a performance core: two logical processors
    /// a core, none on a processor of one core kind.
    #[test]
    fn holds_long_builds_one_a_core() {
        assert_eq!(long_slots(16), 8);
        assert_eq!(long_slots(0), 0);
    }
    /// The memory gate on the user's numbers, two minutes into a warm before
    /// play on 31.6 GB of RAM with 39.2 GiB of commit free, records of 128
    /// MiB told of at 118 a second. Counting every record given out in the
    /// last two seconds held 236 of them, 29.5 GiB, against the free memory:
    /// more than all the RAM less its 4 GiB floor, so the gate shut with one
    /// record building whatever was free. Counting only the records still in
    /// flight, at most the 24 workers' worth, lets them all build.
    #[test]
    fn the_gate_counts_only_records_in_flight() {
        let now = Instant::now();
        let mib = |count: u64| count << 20;
        let free = (mib(32_358), mib(40_141));
        let before = 236 * mib(128);
        assert!(!admits(free, before, (128, 0), false));
        let plain = Item {
            book: 0,
            record: 0,
            ms: 150,
            mib: 128,
            asked: false,
        };
        let flights: Vec<Flight> = (0..23)
            .map(|record| Flight {
                item: Item { record, ..plain },
                since: now,
                long: false,
            })
            .collect();
        let recent = recent_peaks(flights.iter(), now);
        assert_eq!(recent, 23 * mib(128));
        assert!(admits(free, recent, (128, 0), false));
        assert!(admits((mib(12_288), mib(40_141)), recent, (128, 0), false));
        let earlier = Flight {
            since: now.checked_sub(Duration::from_secs(3)).unwrap(),
            ..flights[0]
        };
        assert_eq!(recent_peaks([earlier].iter(), now), 0);
    }

    /// The workers graph keeps the builders' compiles at once as its cells,
    /// 24 here: a builder drained beside its replacement adds none, though
    /// its records still build. Records in flight come first, then threads
    /// still starting, then idle ones, the first of them waiting for memory
    /// when the gate waits.
    #[test]
    fn the_graph_keeps_its_cells_while_builders_turn_over() {
        let now = Instant::now();
        let flight = |record| Flight {
            item: Item {
                book: 0,
                record,
                ms: 150,
                mib: 128,
                asked: false,
            },
            since: now,
            long: false,
        };
        let flights: Vec<Flight> = (0..30).map(flight).collect();
        let turning = slots_of(flights.iter(), 0, 24, false);
        assert_eq!(turning.len(), 24);
        assert!(
            turning
                .iter()
                .all(|slot| matches!(slot, Slot::Building { .. }))
        );
        let starting = slots_of(flights[..4].iter(), 8, 24, true);
        let kinds = |wanted: fn(&Slot) -> bool| starting.iter().filter(|slot| wanted(slot)).count();
        assert_eq!(starting.len(), 24);
        assert_eq!(kinds(|slot| matches!(slot, Slot::Building { .. })), 4);
        assert_eq!(kinds(|slot| matches!(slot, Slot::Starting)), 8);
        assert_eq!(kinds(|slot| matches!(slot, Slot::Memory)), 1);
        assert_eq!(kinds(|slot| matches!(slot, Slot::Idle)), 11);
    }
}
