//! Scheduling DirectStorage requests as the console's hardware runs them:
//! every queue's submitted requests on one pool of workers, in parallel,
//! started in queue order, queues served by weighted round robin over
//! three priority classes (about tenfold a level, counted in bytes), with
//! at most the staging buffer's worth of compressed source in flight. The
//! workers read, inflate or unpack, and detile and make the textures of
//! the streamed levels they bring, so with `RAVANA_STREAMING_YIELDS` (on
//! unless 0) they are twelve at most and placed as streaming work, one
//! below the threads applying the game's list calls and on the
//! efficiency cores where the processor has them: a burst of streaming
//! then takes no processor from a frame's work.
//! What stays in order is completion: a status entry is written once every
//! request enqueued before it on its queue has finished, with the first
//! failure in queue order since the status before, or success. Where a
//! request writes is asked of the streamed levels' tokens at its enqueue:
//! a request into one of their buffers holds its memory to its end and
//! says what it brought before any status after it is written, and one at
//! a token or straddling a buffer is refused unrun. A read holds its file
//! until it has run or is dropped unrun ([`super::hold`]). Each command
//! keeps when it came to where it stands, for the line a second
//! ([`super::second`]).

use std::collections::{BTreeMap, VecDeque};
use std::ffi::c_void;
use std::sync::{Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Instant;

use ravana_core::switches::{Flag, Number, Rule};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Threading::{CreateEventW, SetEvent};
use windows::core::PCWSTR;

use ravana_graphics::resource::tokens::{self, Destination};

use super::hold::FileHold;
use super::request::Request;
use super::{StatusArray, execute, log, read, second, tables};
use crate::com::{self, E_INVALIDARG, S_OK, Shared};

/// `RAVANA_DSTORAGE_WORKERS`: how many workers run requests.
static WORKERS: Number = Number::new("RAVANA_DSTORAGE_WORKERS");

/// `RAVANA_DSTORAGE_PRIORITY`: the workers' priority, -2 to 2; 0 leaves
/// them at normal.
static PRIORITY: Number = Number::new("RAVANA_DSTORAGE_PRIORITY");

/// `RAVANA_STREAMING_YIELDS`: on unless 0, the workers are as many at
/// most as the PC's memory tier gives and placed as streaming work, below
/// the threads applying the game's list calls and on the efficiency cores,
/// unless `RAVANA_DSTORAGE_WORKERS` and `RAVANA_DSTORAGE_PRIORITY` say
/// otherwise.
static YIELDS: Flag = Flag::new("RAVANA_STREAMING_YIELDS", Rule::OnUnlessZero);

/// The workers' priority without a switch and without yielding: below
/// normal.
const BELOW_NORMAL: i32 = -1;

/// How a worker places itself at its start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Placing {
    /// At this priority, -2 to 2, on any processor; 0 leaves it at normal.
    Level(i32),
    /// As streaming work (`ravana_watch::place_streaming`).
    Streaming,
}

/// How many workers run, of `processors` logical processors on a PC of
/// the memory `tier`: as many as `asked`, a number above 0, else
/// `processors`, at most twelve when they `yield_`, six with 16 GiB of
/// memory or less, as each holds its requests' buffers.
pub(crate) fn workers_for(
    asked: Option<i64>,
    processors: usize,
    yield_: bool,
    tier: ravana_sys::memory::Tier,
) -> usize {
    asked
        .and_then(|count| usize::try_from(count).ok())
        .filter(|&count| count > 0)
        .unwrap_or(if yield_ {
            processors.clamp(1, ravana_sys::memory::Tiered::of(tier).dstorage_workers)
        } else {
            processors
        })
}

/// How the workers place themselves: at the priority `asked` where set,
/// clamped to -2 to 2; else as streaming work when they `yield_`; else
/// below normal.
pub(crate) fn placing_for(asked: Option<i64>, yield_: bool) -> Placing {
    match asked {
        Some(level) => Placing::Level(i32::try_from(level.clamp(-2, 2)).unwrap_or(BELOW_NORMAL)),
        None if yield_ => Placing::Streaming,
        None => Placing::Level(BELOW_NORMAL),
    }
}

/// Places the calling worker as `placing` says.
pub(crate) fn place(placing: Placing) {
    match placing {
        Placing::Streaming => ravana_watch::place_streaming(),
        Placing::Level(0) => {}
        Placing::Level(level) => {
            let _ = ravana_sys::cpu::set_current_thread_level(level);
        }
    }
}

/// `RAVANA_DSTORAGE_STAGING_MB`: the least staging limit the game's own
/// size is raised to, in MiB.
static STAGING_MB: Number = Number::new("RAVANA_DSTORAGE_STAGING_MB");

/// `RAVANA_DSTORAGE_HALF`: `1` submits a queue once half its capacity is
/// enqueued.
static HALF: Flag = Flag::new("RAVANA_DSTORAGE_HALF", Rule::OnlyIfOne);

/// The console's staging limit until the game sets its own.
const DEFAULT_STAGING: u64 = 32 << 20;

/// The cost of a byte in each class: low, normal, high.
const COSTS: [u64; 3] = [100, 10, 1];

/// Something a queue writes once every read enqueued before it finished.
#[derive(Debug, Clone, Copy)]
pub enum Mark {
    /// A status array entry; the command holds a reference to the array.
    Status {
        /// The status array object.
        array: usize,
        /// The entry.
        index: u32,
        /// When it was enqueued, for the streaming log.
        enqueued: u64,
    },
    /// A fence signalled; the command holds a reference to the fence.
    Signal {
        /// The fence object.
        fence: usize,
        /// The value.
        value: u64,
    },
    /// An event set.
    Event(usize),
}

/// A command a queue holds.
#[derive(Debug)]
pub enum Command {
    /// A read request, when it was enqueued, for the streaming log, where
    /// its bytes go, asked at its enqueue, and its hold on its file.
    Read(Request, u64, Destination, FileHold),
    /// A mark.
    Mark(Mark),
}

/// What is done outside the lock once marks are due or dropped.
#[derive(Debug)]
pub enum Completion {
    /// A status array reference let go.
    ReleaseArray(usize),
    /// A fence signalled, then let go.
    Signal(usize, u64),
    /// A fence let go unsignalled.
    ReleaseFence(usize),
    /// An event set.
    Event(usize),
}

/// A submitted read waiting to start.
#[derive(Debug)]
struct Waiting {
    /// Its place in submission order.
    sequence: u64,
    /// The request.
    request: Request,
    /// When it was enqueued, for the streaming log.
    enqueued: u64,
    /// When it was submitted, for the streaming log.
    submitted: u64,
    /// When it was submitted, for the line a second.
    since: Instant,
    /// Where its bytes go.
    destination: Destination,
    /// Its hold on its file.
    file: FileHold,
}

/// A read running.
#[derive(Debug, Clone, Copy)]
struct Running {
    /// The range it writes when its destination is an address.
    writes: Option<(usize, usize)>,
    /// When it started.
    since: Instant,
}

/// One queue's commands.
#[derive(Debug)]
struct Lane {
    /// Its priority class: 0 low, 1 normal, 2 high.
    class: usize,
    /// Commands it holds at most.
    capacity: usize,
    /// Whether it was closed.
    closed: bool,
    /// Enqueued, not submitted.
    unsubmitted: VecDeque<Command>,
    /// When the first of the unsubmitted commands was enqueued.
    unsubmitted_since: Option<Instant>,
    /// Submitted reads waiting to start.
    reads: VecDeque<Waiting>,
    /// Submitted marks waiting to be due, by sequence, with when they were
    /// submitted.
    marks: VecDeque<(u64, Mark, Instant)>,
    /// Reads running, by sequence.
    running: BTreeMap<u64, Running>,
    /// Reads that failed, by sequence, not yet given to a status.
    failures: BTreeMap<u64, i32>,
    /// Bytes started, for picking among a class's lanes.
    clock: u64,
    /// Failures since the error record was last taken, and the first.
    errors: (u32, i32),
    /// The error event, made when asked for.
    error_event: usize,
}

impl Lane {
    /// Commands held: unsubmitted, waiting and running.
    fn held(&self) -> usize {
        self.unsubmitted.len() + self.reads.len() + self.marks.len() + self.running.len()
    }
}

/// Where the scheduler's commands stand at a moment, for the line a second:
/// how many wait in each place a load can wait in, and how long the oldest
/// of each has waited there.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Standing {
    /// Commands enqueued and not submitted, reads and marks.
    pub unsubmitted: usize,
    /// Reads submitted and not started.
    pub waiting: usize,
    /// Reads running.
    pub running: usize,
    /// Status entries, fence signals and events submitted and not yet
    /// written, an earlier read of their queue not done.
    pub unwritten: usize,
    /// The queues holding anything.
    pub queues: usize,
    /// The longest each place's oldest has stood there, in milliseconds:
    /// unsubmitted since enqueued, waiting since submitted, running since
    /// started, unwritten since submitted.
    pub oldest_ms: [u64; 4],
    /// Staging bytes the running reads hold.
    pub staged: u64,
}

impl Standing {
    /// Whether nothing stands anywhere.
    pub fn idle(&self) -> bool {
        self.unsubmitted + self.waiting + self.running + self.unwritten == 0
    }
}

/// Milliseconds from `since` to `now`, none before.
fn ms_since(since: Instant, now: Instant) -> u64 {
    u64::try_from(now.saturating_duration_since(since).as_millis()).unwrap_or(u64::MAX)
}

/// A read a worker carries out.
#[derive(Debug)]
pub struct Job {
    /// Its queue.
    pub lane: u64,
    /// Its place in submission order.
    pub sequence: u64,
    /// The request.
    pub request: Request,
    /// The staging it holds.
    pub staging: u64,
    /// When it was enqueued, for the streaming log.
    pub enqueued: u64,
    /// When it was submitted, for the streaming log.
    pub submitted: u64,
    /// Where its bytes go, asked at its enqueue.
    pub destination: Destination,
    /// Its hold on its file, let go once the job is dropped.
    pub file: FileHold,
}

/// The scheduler's state.
#[derive(Debug)]
pub struct State {
    /// The queues, by id.
    lanes: BTreeMap<u64, Lane>,
    /// The next queue id.
    next_lane: u64,
    /// The next sequence number.
    next_sequence: u64,
    /// Each class's clock: bytes started times their cost.
    class_clock: [u64; 3],
    /// Each class's lane clock at its last start.
    last_lane_clock: [u64; 3],
    /// The class clock of the last start.
    now: u64,
    /// Staging held by running reads.
    staged: u64,
    /// The staging limit.
    limit: u64,
    /// Whether a start was refused for staging since the last finish.
    starved: bool,
    /// Starts refused for staging.
    pub refusals: u64,
}

impl State {
    /// No queues, the console's staging limit.
    pub fn new() -> Self {
        Self {
            lanes: BTreeMap::new(),
            next_lane: 0,
            next_sequence: 0,
            class_clock: [0; 3],
            last_lane_clock: [0; 3],
            now: 0,
            staged: 0,
            limit: DEFAULT_STAGING,
            starved: false,
            refusals: 0,
        }
    }

    /// Sets the staging limit.
    pub fn set_limit(&mut self, limit: u64) {
        self.limit = limit;
    }

    /// Opens a queue of `capacity` and `priority`: its class is the
    /// priority clamped to -1 to 1, plus one.
    pub fn open(&mut self, capacity: u16, priority: i8) -> u64 {
        let id = self.next_lane;
        self.next_lane += 1;
        let class = usize::try_from(i32::from(priority).clamp(-1, 1) + 1).unwrap_or(1);
        self.lanes.insert(
            id,
            Lane {
                class,
                capacity: usize::from(capacity),
                closed: false,
                unsubmitted: VecDeque::new(),
                unsubmitted_since: None,
                reads: VecDeque::new(),
                marks: VecDeque::new(),
                running: BTreeMap::new(),
                failures: BTreeMap::new(),
                clock: 0,
                errors: (0, S_OK),
                error_event: 0,
            },
        );
        id
    }

    /// Adds `command` to queue `id`'s unsubmitted ones, as room allows
    /// now: `Err` gives it back while the queue is full and something
    /// else will make room, `Ok(false)` when the queue is missing or
    /// closed and it was dropped. A queue full of unsubmitted commands
    /// with nothing waiting or running submits itself first.
    ///
    /// # Errors
    ///
    /// The command, when the caller must wait for a read to finish.
    pub fn add(
        &mut self,
        id: u64,
        command: Command,
        out: &mut Vec<Completion>,
    ) -> Result<bool, Command> {
        loop {
            let Some(lane) = self.lanes.get(&id).filter(|lane| !lane.closed) else {
                drop_command(command, out);
                return Ok(false);
            };
            if lane.held() + 1 < lane.capacity.max(2) {
                break;
            }
            if lane.reads.is_empty() && lane.marks.is_empty() && lane.running.is_empty() {
                tracing::warn!(target: "dstorage", lane = id, "a queue full of commands it was not given to run submits itself");
                self.submit(id, out);
                continue;
            }
            return Err(command);
        }
        let Some(lane) = self.lanes.get_mut(&id) else {
            return Ok(false);
        };
        lane.unsubmitted_since.get_or_insert_with(Instant::now);
        lane.unsubmitted.push_back(command);
        if HALF.on() && lane.unsubmitted.len() >= (lane.capacity / 2).max(1) {
            self.submit(id, out);
        }
        Ok(true)
    }

    /// Submits queue `id`: its unsubmitted commands get their sequence
    /// numbers and wait, and marks already due are written. An idle class
    /// rejoins at the current clock, and an idle lane at its class's.
    pub fn submit(&mut self, id: u64, out: &mut Vec<Completion>) {
        let Some(class) = self.lanes.get(&id).map(|lane| lane.class) else {
            return;
        };
        let class_idle = !self
            .lanes
            .values()
            .any(|lane| lane.class == class && !lane.reads.is_empty());
        if class_idle {
            self.class_clock[class] = self.class_clock[class].max(self.now);
        }
        let last = self.last_lane_clock[class];
        let Some(lane) = self.lanes.get_mut(&id) else {
            return;
        };
        if lane.reads.is_empty() {
            lane.clock = lane.clock.max(last);
        }
        let submitted = log::stamp();
        let since = Instant::now();
        lane.unsubmitted_since = None;
        while let Some(command) = lane.unsubmitted.pop_front() {
            let sequence = self.next_sequence;
            self.next_sequence += 1;
            match command {
                Command::Read(request, enqueued, destination, file) => {
                    lane.reads.push_back(Waiting {
                        sequence,
                        request,
                        enqueued,
                        submitted,
                        since,
                        destination,
                        file,
                    });
                }
                Command::Mark(mark) => lane.marks.push_back((sequence, mark, since)),
            }
        }
        write_due(id, lane, out);
    }

    /// The next read to start: the class with the least clock, its lane
    /// with the least (lane clock, first sequence, id), within the
    /// staging limit; `None` when nothing waits or the head read does not
    /// fit, the scheduler then starved.
    pub fn pick(&mut self) -> Option<Job> {
        let class = (0..3)
            .filter(|&class| {
                self.lanes
                    .values()
                    .any(|lane| lane.class == class && !lane.reads.is_empty())
            })
            .min_by_key(|&class| (self.class_clock[class], class))?;
        let (&id, _) = self
            .lanes
            .iter()
            .filter(|(_, lane)| lane.class == class && !lane.reads.is_empty())
            .min_by_key(|&(&id, lane)| {
                (lane.clock, lane.reads.front().map(|read| read.sequence), id)
            })?;
        let lane = self.lanes.get_mut(&id)?;
        let staging = lane.reads.front()?.request.staging();
        if self.staged > 0 && self.staged + staging > self.limit {
            self.starved = true;
            self.refusals += 1;
            return None;
        }
        let read = lane.reads.pop_front()?;
        lane.running.insert(
            read.sequence,
            Running {
                writes: writes_to(&read.request),
                since: Instant::now(),
            },
        );
        self.staged += staging;
        let size = u64::from(read.request.destination_size)
            .max(u64::from(read.request.source_size))
            .max(1);
        self.now = self.class_clock[class];
        self.class_clock[class] += size * COSTS[class];
        self.last_lane_clock[class] = lane.clock;
        lane.clock += size;
        Some(Job {
            lane: id,
            sequence: read.sequence,
            request: read.request,
            staging,
            enqueued: read.enqueued,
            submitted: read.submitted,
            destination: read.destination,
            file: read.file,
        })
    }

    /// A read finished with `result`: its staging goes back, a failure is
    /// kept for the next status, and marks now due are written. Whether a
    /// start was refused for staging since.
    pub fn finish(
        &mut self,
        job: &Job,
        result: Result<(), i32>,
        out: &mut Vec<Completion>,
    ) -> bool {
        self.staged = self.staged.saturating_sub(job.staging);
        if let Some(lane) = self.lanes.get_mut(&job.lane) {
            lane.running.remove(&job.sequence);
            if let Err(code) = result {
                lane.failures.insert(job.sequence, code);
                if lane.errors.0 == 0 {
                    lane.errors.1 = code;
                }
                lane.errors.0 += 1;
                if lane.error_event != 0 {
                    out.push(Completion::Event(lane.error_event));
                }
            }
            write_due(job.lane, lane, out);
        }
        std::mem::take(&mut self.starved)
    }

    /// Closes queue `id`: what was not started is dropped, its status
    /// entries pending for good; whether reads still run, which the
    /// caller waits for before [`State::remove`].
    pub fn close(&mut self, id: u64, out: &mut Vec<Completion>) -> bool {
        let Some(lane) = self.lanes.get_mut(&id) else {
            return false;
        };
        lane.closed = true;
        lane.unsubmitted_since = None;
        for command in lane.unsubmitted.drain(..) {
            drop_command(command, out);
        }
        lane.reads.clear();
        for (_, mark, _) in lane.marks.drain(..) {
            drop_command(Command::Mark(mark), out);
        }
        !lane.running.is_empty()
    }

    /// Removes closed queue `id`.
    pub fn remove(&mut self, id: u64) {
        self.lanes.remove(&id);
    }

    /// Whether a read not finished, enqueued, waiting or running, writes
    /// any of `[at, at + len)` by address.
    pub fn writes(&self, at: usize, len: usize) -> bool {
        let end = at.saturating_add(len.max(1));
        let meets = |range: Option<(usize, usize)>| {
            range.is_some_and(|(from, bytes)| from < end && at < from.saturating_add(bytes.max(1)))
        };
        self.lanes.values().any(|lane| {
            lane.unsubmitted.iter().any(
                |command| matches!(command, Command::Read(request, ..) if meets(writes_to(request))),
            ) || lane.reads.iter().any(|read| meets(writes_to(&read.request)))
                || lane.running.values().any(|running| meets(running.writes))
        })
    }

    /// Where the commands stand at `now`: how many are unsubmitted,
    /// waiting, running and unwritten, in how many queues, the oldest of
    /// each place's age, and the staging held.
    pub fn standing(&self, now: Instant) -> Standing {
        let mut standing = Standing {
            staged: self.staged,
            ..Standing::default()
        };
        let mut oldest: [Option<Instant>; 4] = [None; 4];
        let mut older = |place: usize, since: Instant| {
            let known = oldest[place].get_or_insert(since);
            *known = (*known).min(since);
        };
        for lane in self.lanes.values() {
            standing.unsubmitted += lane.unsubmitted.len();
            standing.waiting += lane.reads.len();
            standing.running += lane.running.len();
            standing.unwritten += lane.marks.len();
            standing.queues += usize::from(lane.held() > 0);
            if let Some(since) = lane
                .unsubmitted_since
                .filter(|_| !lane.unsubmitted.is_empty())
            {
                older(0, since);
            }
            if let Some(read) = lane.reads.front() {
                older(1, read.since);
            }
            for running in lane.running.values() {
                older(2, running.since);
            }
            if let Some(&(_, _, since)) = lane.marks.front() {
                older(3, since);
            }
        }
        standing.oldest_ms = oldest.map(|since| since.map_or(0, |since| ms_since(since, now)));
        standing
    }

    /// Queue `id`'s free command slots and the commands until it submits
    /// itself.
    pub fn room(&self, id: u64) -> (u16, u16) {
        self.lanes.get(&id).map_or((0, 0), |lane| {
            let free = lane.capacity.saturating_sub(lane.held() + 1);
            let until = lane.capacity.saturating_sub(lane.unsubmitted.len() + 1);
            (
                u16::try_from(free).unwrap_or(u16::MAX),
                u16::try_from(until).unwrap_or(u16::MAX),
            )
        })
    }
}

impl Default for State {
    /// No queues, the console's staging limit.
    fn default() -> Self {
        Self::new()
    }
}

/// Where `request`'s bytes go, as the streamed levels' tokens answer for
/// the range it writes by address; title memory for a list of pages.
pub fn destination_of(request: &Request) -> Destination {
    writes_to(request).map_or(Destination::Title, |(at, bytes)| {
        tokens::layer().destination(at, bytes)
    })
}

/// The range `request` writes when its destination is an address: none
/// for a list of pages.
fn writes_to(request: &Request) -> Option<(usize, usize)> {
    if request.goes_to_pages() {
        return None;
    }
    let bytes = usize::try_from(request.destination_size).ok()?;
    Some((request.destination.addr(), bytes))
}

/// Drops a command that will never run, letting go of what it holds, a
/// read's hold on a buffer of the tokens' and on its file among it.
fn drop_command(command: Command, out: &mut Vec<Completion>) {
    match command {
        Command::Mark(Mark::Status { array, .. }) => out.push(Completion::ReleaseArray(array)),
        Command::Mark(Mark::Signal { fence, .. }) => out.push(Completion::ReleaseFence(fence)),
        Command::Read(_, _, destination, file) => drop((destination, file)),
        Command::Mark(Mark::Event(_)) => {}
    }
}

/// Writes queue `id`'s marks that are due: those with no waiting or
/// running read before them, each a status taking the first failure
/// before it since the last.
fn write_due(id: u64, lane: &mut Lane, out: &mut Vec<Completion>) {
    while let Some(&(sequence, mark, _)) = lane.marks.front() {
        let read_before = lane
            .reads
            .front()
            .is_some_and(|read| read.sequence < sequence)
            || lane
                .running
                .first_key_value()
                .is_some_and(|(&running, _)| running < sequence);
        if read_before {
            return;
        }
        lane.marks.pop_front();
        let later = lane.failures.split_off(&sequence);
        let result = lane
            .failures
            .first_key_value()
            .map_or(S_OK, |(_, &code)| code);
        lane.failures = later;
        match mark {
            Mark::Status {
                array,
                index,
                enqueued,
            } => {
                let status = unsafe {
                    Shared::<StatusArray>::state(std::ptr::with_exposed_provenance(array))
                };
                status.set(index, result);
                log::status_written(status, array, index, sequence, enqueued);
                second::count(second::Counted::Statuses, 1);
                out.push(Completion::ReleaseArray(array));
            }
            Mark::Signal { fence, value } => {
                second::count(second::Counted::Signals, 1);
                out.push(Completion::Signal(fence, value));
            }
            Mark::Event(event) => {
                second::count(second::Counted::Events, 1);
                out.push(Completion::Event(event));
            }
        }
        tracing::trace!(target: "dstorage", lane = id, sequence, result, "a mark is due");
    }
}

/// The address of method `slot` of the COM object at `object`.
fn method(object: usize, slot: usize) -> usize {
    let table = unsafe { std::ptr::with_exposed_provenance::<*const usize>(object).read() };
    let entry = table.wrapping_add(slot);
    unsafe { entry.read() }
}

/// Takes a reference to the COM object at `object`.
pub fn add_ref_object(object: usize) {
    let add_ref = unsafe {
        std::mem::transmute::<usize, unsafe extern "system" fn(usize) -> u32>(method(object, 1))
    };
    let _ = unsafe { add_ref(object) };
}

/// Lets go of a reference to the COM object at `object`.
fn release_object(object: usize) {
    let release = unsafe {
        std::mem::transmute::<usize, unsafe extern "system" fn(usize) -> u32>(method(object, 2))
    };
    let _ = unsafe { release(object) };
}

/// Carries out completions outside the lock.
pub fn complete(completions: Vec<Completion>) {
    for completion in completions {
        match completion {
            Completion::ReleaseArray(array) => {
                let _ = unsafe {
                    com::release::<StatusArray>(std::ptr::with_exposed_provenance_mut::<c_void>(
                        array,
                    ))
                };
            }
            Completion::Signal(fence, value) => {
                let signal = unsafe {
                    std::mem::transmute::<usize, unsafe extern "system" fn(usize, u64) -> i32>(
                        method(fence, 10),
                    )
                };
                let _ = unsafe { signal(fence, value) };
                release_object(fence);
            }
            Completion::ReleaseFence(fence) => release_object(fence),
            Completion::Event(event) => {
                let _ = unsafe { SetEvent(HANDLE(std::ptr::with_exposed_provenance_mut(event))) };
            }
        }
    }
}

/// The scheduler: its state, and the workers' two conditions.
#[derive(Debug)]
struct Scheduler {
    /// The state.
    state: Mutex<State>,
    /// Signalled when a read may start.
    work: Condvar,
    /// Signalled when a read finished or a queue went.
    finished: Condvar,
}

/// The scheduler, made on first use.
static SCHEDULER: OnceLock<Scheduler> = OnceLock::new();

/// The scheduler, its workers started the first time: as many as
/// `RAVANA_DSTORAGE_WORKERS` says, else logical processors, twelve at most
/// with `RAVANA_STREAMING_YIELDS`; placed as streaming work with it, else
/// below normal, unless `RAVANA_DSTORAGE_PRIORITY` says otherwise.
fn scheduler() -> &'static Scheduler {
    let mut started = false;
    let scheduler = SCHEDULER.get_or_init(|| {
        started = true;
        Scheduler {
            state: Mutex::new(State::new()),
            work: Condvar::new(),
            finished: Condvar::new(),
        }
    });
    if started {
        let yield_ = YIELDS.on();
        let workers = workers_for(
            WORKERS.get(),
            read::processors(),
            yield_,
            ravana_sys::memory::tier(),
        );
        let placing = placing_for(PRIORITY.get(), yield_);
        let running = (0..workers)
            .filter(|number| {
                std::thread::Builder::new()
                    .name(format!("dstorage {number}"))
                    .spawn(move || {
                        place(placing);
                        work();
                    })
                    .is_ok()
            })
            .count();
        tracing::info!(target: "dstorage", workers = running, placing = ?placing, "DirectStorage workers started (RAVANA_STREAMING_YIELDS)");
        second::start(running);
    }
    scheduler
}

/// The scheduler's state, held.
fn lock(scheduler: &Scheduler) -> MutexGuard<'_, State> {
    scheduler
        .state
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

/// A worker: picks a read, runs it outside the lock, says what it brought
/// to the tokens' buffer it writes into, then finishes it; one refused at
/// its enqueue fails unrun.
fn work() {
    let scheduler = scheduler();
    loop {
        let mut job = {
            let mut state = lock(scheduler);
            loop {
                if let Some(job) = state.pick() {
                    break job;
                }
                state = scheduler
                    .work
                    .wait(state)
                    .unwrap_or_else(PoisonError::into_inner);
            }
        };
        let destination = std::mem::replace(&mut job.destination, Destination::Title);
        let began = Instant::now();
        let result = if matches!(destination, Destination::Refused) {
            Err(E_INVALIDARG)
        } else {
            execute::execute(&job.request, tables::tables)
        };
        log::read_done(&job, began, result);
        second::read_done(&job.request, began.elapsed(), result.is_ok());
        tokens::layer().landed(destination, result.is_ok());
        ravana_core::held::since(ravana_core::held::Held::Streaming, began);
        let mut completions = Vec::new();
        let starved = {
            let mut state = lock(scheduler);
            state.finish(&job, result, &mut completions)
        };
        if starved {
            scheduler.work.notify_all();
        }
        scheduler.finished.notify_all();
        complete(completions);
    }
}

/// Where the scheduler's commands stand now, and the starts refused for
/// staging so far; none before the first queue.
pub fn standing() -> Option<(Standing, u64)> {
    SCHEDULER.get().map(|scheduler| {
        let state = lock(scheduler);
        (state.standing(Instant::now()), state.refusals)
    })
}

/// Whether a storage read not finished writes any of `[at, at + len)` by
/// address; `false` before the first queue.
pub fn writes(at: usize, len: usize) -> bool {
    SCHEDULER
        .get()
        .is_some_and(|scheduler| lock(scheduler).writes(at, len))
}

/// Opens a queue.
pub fn open(capacity: u16, priority: i8) -> u64 {
    lock(scheduler()).open(capacity, priority)
}

/// Adds `command` to queue `id`, waiting while it is full.
pub fn enqueue(id: u64, command: Command) {
    let scheduler = scheduler();
    let mut completions = Vec::new();
    let mut state = lock(scheduler);
    let mut command = command;
    loop {
        match state.add(id, command, &mut completions) {
            Ok(_) => break,
            Err(back) => {
                command = back;
                second::count(second::Counted::FullWaits, 1);
                scheduler.work.notify_all();
                state = scheduler
                    .finished
                    .wait(state)
                    .unwrap_or_else(PoisonError::into_inner);
            }
        }
    }
    drop(state);
    scheduler.work.notify_all();
    complete(completions);
}

/// Submits queue `id`.
pub fn submit(id: u64) {
    let scheduler = scheduler();
    let mut completions = Vec::new();
    lock(scheduler).submit(id, &mut completions);
    scheduler.work.notify_all();
    complete(completions);
}

/// Closes queue `id`, waiting for its running reads, which still write
/// the game's memory.
pub fn close(id: u64) {
    let scheduler = scheduler();
    let mut completions = Vec::new();
    let mut state = lock(scheduler);
    while state.close(id, &mut completions) {
        state = scheduler
            .finished
            .wait(state)
            .unwrap_or_else(PoisonError::into_inner);
    }
    state.remove(id);
    drop(state);
    scheduler.finished.notify_all();
    complete(completions);
}

/// Sets the staging limit the game asks for, raised to the floor
/// `RAVANA_DSTORAGE_STAGING_MB` gives, 256 MiB by default.
pub fn set_staging(bytes: u64) {
    let floor = u64::try_from(STAGING_MB.or(256)).unwrap_or(256) << 20;
    lock(scheduler()).set_limit(bytes.max(floor));
}

/// Queue `id`'s free slots and commands until it submits itself.
pub fn room(id: u64) -> (u16, u16) {
    lock(scheduler()).room(id)
}

/// Queue `id`'s error event, made the first time.
pub fn error_event(id: u64) -> usize {
    let mut state = lock(scheduler());
    let Some(lane) = state.lanes.get_mut(&id) else {
        return 0;
    };
    if lane.error_event == 0 {
        lane.error_event = unsafe { CreateEventW(None, true, false, PCWSTR::null()) }
            .map_or(0, |event| event.0.addr());
    }
    lane.error_event
}

/// Queue `id`'s failures since last asked, and the first one's result.
pub fn take_errors(id: u64) -> (u32, i32) {
    let mut state = lock(scheduler());
    state.lanes.get_mut(&id).map_or((0, S_OK), |lane| {
        std::mem::replace(&mut lane.errors, (0, S_OK))
    })
}
