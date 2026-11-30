//! The DirectStorage engine: every queue's commands, a pool of workers that
//! runs submitted reads side by side on every core, and completion in
//! queue order. A status entry, signal or event completes once every read
//! enqueued before it on its queue has finished; reads themselves finish in
//! any order.

use std::collections::{HashMap, VecDeque};
use std::ffi::c_void;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, OnceLock, PoisonError};

use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Threading::{CreateEventW, ResetEvent, SetEvent};
use windows::core::PCWSTR;

use super::StatusArray;
use super::request::{self, Request, Scratch};
use crate::com::{self, S_OK};

/// Source bytes in flight at most, unless nothing is: at least 256 MiB, or
/// the game's staging buffer when that is larger.
const STAGING_FLOOR: u64 = 256 << 20;

/// Cost weights per priority class (low, normal, high, real-time): about
/// tenfold per level, counted against request sizes.
const WEIGHTS: [u64; 4] = [100, 10, 1, 1];

/// The one engine, started on first use.
static ENGINE: OnceLock<Engine> = OnceLock::new();

/// Bytes the workers keep in buffers between requests.
static SCRATCH_KEPT: AtomicUsize = AtomicUsize::new(0);

/// Bytes the workers keep in buffers between requests.
pub(crate) fn scratch_kept() -> usize {
    SCRATCH_KEPT.load(Ordering::Relaxed)
}

/// A command a queue holds.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Command {
    /// A read request.
    Read(Request),
    /// Write the outcome so far into a status array entry; the array holds
    /// a reference of the command's.
    Status {
        /// The status array.
        array: usize,
        /// The entry.
        index: u32,
    },
    /// Signal a fence; the fence holds a reference of the command's.
    Signal {
        /// The fence.
        fence: usize,
        /// The value.
        value: u64,
    },
    /// Set an event.
    Event(usize),
}

/// A submitted command waiting for its turn to complete.
#[derive(Debug)]
enum Issued {
    /// A read; `None` until it has run.
    Read(Option<i32>),
    /// A status entry to write.
    Status {
        /// The status array.
        array: usize,
        /// The entry.
        index: u32,
    },
    /// A fence to signal.
    Signal {
        /// The fence.
        fence: usize,
        /// The value.
        value: u64,
    },
    /// An event to set.
    Event(usize),
}

/// Something to do once the engine's lock is let go.
#[derive(Debug)]
enum Completion {
    /// Signal a fence and drop the command's reference.
    Signal {
        /// The fence.
        fence: usize,
        /// The value.
        value: u64,
    },
    /// Set an event.
    Event(usize),
    /// Drop a command's reference to a status array.
    ReleaseArray(usize),
    /// Drop a command's reference to a fence.
    ReleaseFence(usize),
}

/// One queue's commands.
#[derive(Debug)]
struct Lane {
    /// Commands the queue holds at most.
    capacity: usize,
    /// Priority class, 0 (low) to 3 (real-time).
    class: usize,
    /// Commands enqueued and not yet submitted.
    pending: Vec<Command>,
    /// Commands submitted and not yet completed, in order.
    issued: VecDeque<Issued>,
    /// Sequence number of the first issued command.
    first: u64,
    /// Reads of this queue running now.
    running: usize,
    /// The first failure since the last status entry, or `S_OK`.
    failure: i32,
    /// Failures since the error record was last read.
    errors: u32,
    /// The first of those failures, or `S_OK`.
    first_error: i32,
    /// The error event, made on first use; 0 before.
    error_event: usize,
    /// Closed: nothing more is taken or started.
    closed: bool,
}

/// A read ready for a worker.
#[derive(Debug)]
struct Job {
    /// The queue.
    lane: u64,
    /// Its sequence number in the queue.
    sequence: u64,
    /// The request.
    request: Request,
}

/// Everything the engine knows.
#[derive(Debug)]
struct State {
    /// Every queue, by id.
    lanes: HashMap<u64, Lane>,
    /// The next queue id.
    next_lane: u64,
    /// Reads ready to start, per priority class.
    ready: [VecDeque<Job>; 4],
    /// Weighted bytes served per class.
    served: [u64; 4],
    /// Source bytes being worked on.
    in_flight: u64,
    /// The most source bytes in flight at once.
    staging: u64,
}

/// The engine: its state and the conditions workers and callers wait on.
#[derive(Debug)]
struct Engine {
    /// The state.
    state: Mutex<State>,
    /// A read became ready, or staging room was freed.
    work: Condvar,
    /// A command completed.
    finished: Condvar,
}

impl Engine {
    /// Locks the state.
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The engine, starting it and its workers on first use.
fn engine() -> &'static Engine {
    ENGINE.get_or_init(|| {
        let workers = std::thread::available_parallelism()
            .map_or(4, std::num::NonZero::get)
            .max(2);
        for index in 0..workers {
            let spawned = std::thread::Builder::new()
                .name(format!("ravana-io-{index}"))
                .spawn(work);
            if let Err(error) = spawned {
                tracing::warn!(target: "storage", %error, "a storage worker could not start");
            }
        }
        tracing::info!(target: "storage", workers, "storage engine started");
        Engine {
            state: Mutex::new(State {
                lanes: HashMap::new(),
                next_lane: 1,
                ready: Default::default(),
                served: [0; 4],
                in_flight: 0,
                staging: STAGING_FLOOR,
            }),
            work: Condvar::new(),
            finished: Condvar::new(),
        }
    })
}

/// Opens a queue of `capacity` commands at `priority` and returns its id.
pub(crate) fn open(capacity: u16, priority: i8) -> u64 {
    let engine = engine();
    let mut state = engine.lock();
    let id = state.next_lane;
    state.next_lane += 1;
    let class = usize::try_from((i16::from(priority) + 1).clamp(0, 3)).unwrap_or(1);
    state.lanes.insert(
        id,
        Lane {
            capacity: usize::from(capacity).max(2),
            class,
            pending: Vec::new(),
            issued: VecDeque::new(),
            first: 0,
            running: 0,
            failure: S_OK,
            errors: 0,
            first_error: S_OK,
            error_event: 0,
            closed: false,
        },
    );
    id
}

/// Adds `command` to queue `id`, waiting while the queue is full. A queue
/// full of commands nobody submitted submits itself, since nothing else
/// could make room.
pub(crate) fn enqueue(id: u64, command: Command) {
    let engine = engine();
    let mut state = engine.lock();
    loop {
        let Some(lane) = state.lanes.get(&id).filter(|lane| !lane.closed) else {
            drop(state);
            discard(command);
            return;
        };
        if lane.pending.len() + lane.issued.len() + 1 < lane.capacity {
            break;
        }
        if lane.issued.is_empty() && lane.running == 0 && !lane.pending.is_empty() {
            tracing::debug!(target: "storage", queue = id, "a full queue submitted itself");
            let completions = submit_locked(&mut state, id);
            engine.work.notify_all();
            drop(state);
            complete(completions);
            state = engine.lock();
            continue;
        }
        state = engine
            .finished
            .wait(state)
            .unwrap_or_else(PoisonError::into_inner);
    }
    if let Some(lane) = state.lanes.get_mut(&id) {
        lane.pending.push(command);
    }
}

/// Submits everything queue `id` holds.
pub(crate) fn submit(id: u64) {
    let engine = engine();
    let mut state = engine.lock();
    let completions = submit_locked(&mut state, id);
    engine.work.notify_all();
    drop(state);
    complete(completions);
}

/// Closes queue `id`: what was not started never completes, and this
/// returns once the reads already running have finished.
pub(crate) fn close(id: u64) {
    let engine = engine();
    let mut state = engine.lock();
    let Some(lane) = state.lanes.get_mut(&id) else {
        return;
    };
    lane.closed = true;
    let pending = std::mem::take(&mut lane.pending);
    for queue in &mut state.ready {
        queue.retain(|job| job.lane != id);
    }
    while state.lanes.get(&id).is_some_and(|lane| lane.running > 0) {
        state = engine
            .finished
            .wait(state)
            .unwrap_or_else(PoisonError::into_inner);
    }
    let issued = state
        .lanes
        .remove(&id)
        .map(|lane| (lane.issued, lane.error_event));
    engine.finished.notify_all();
    drop(state);
    for command in pending {
        discard(command);
    }
    if let Some((issued, event)) = issued {
        for entry in issued {
            match entry {
                Issued::Status { array, .. } => complete(vec![Completion::ReleaseArray(array)]),
                Issued::Signal { fence, .. } => complete(vec![Completion::ReleaseFence(fence)]),
                Issued::Read(_) | Issued::Event(_) => {}
            }
        }
        if event != 0 {
            let _ =
                unsafe { windows::Win32::Foundation::CloseHandle(HANDLE(event as *mut c_void)) };
        }
    }
}

/// The error event of queue `id`, made on first use and set while failures
/// wait to be read.
pub(crate) fn error_event(id: u64) -> usize {
    let mut state = engine().lock();
    let Some(lane) = state.lanes.get_mut(&id) else {
        return 0;
    };
    if lane.error_event == 0 {
        let event = unsafe { CreateEventW(None, true, lane.errors > 0, PCWSTR::null()) };
        lane.error_event = event.map_or(0, |handle| handle.0.addr());
    }
    lane.error_event
}

/// Failures of queue `id` since the last call and the first one's result;
/// the error event is reset.
pub(crate) fn take_errors(id: u64) -> (u32, i32) {
    let mut state = engine().lock();
    let Some(lane) = state.lanes.get_mut(&id) else {
        return (0, S_OK);
    };
    if lane.error_event != 0 {
        let _ = unsafe { ResetEvent(HANDLE(lane.error_event as *mut c_void)) };
    }
    (
        std::mem::take(&mut lane.errors),
        std::mem::replace(&mut lane.first_error, S_OK),
    )
}

/// Empty slots of queue `id`, and commands still to enqueue before it would
/// submit itself.
pub(crate) fn room(id: u64) -> (u16, u16) {
    let state = engine().lock();
    state.lanes.get(&id).map_or((0, 0), |lane| {
        let used = lane.pending.len() + lane.issued.len() + 1;
        let empty = lane.capacity.saturating_sub(used);
        let until = lane.capacity.saturating_sub(lane.pending.len() + 1);
        (
            u16::try_from(empty).unwrap_or(u16::MAX),
            u16::try_from(until).unwrap_or(u16::MAX),
        )
    })
}

/// Raises the bytes in flight to the game's staging buffer when it is
/// larger than the floor.
pub(crate) fn set_staging(bytes: u64) {
    let engine = engine();
    engine.lock().staging = bytes.max(STAGING_FLOOR);
    engine.work.notify_all();
}

/// Moves queue `id`'s pending commands into its submitted line and readies
/// its reads. Returns what completed at once.
fn submit_locked(state: &mut State, id: u64) -> Vec<Completion> {
    let Some(lane) = state.lanes.get_mut(&id) else {
        return Vec::new();
    };
    let class = lane.class;
    let mut jobs = Vec::new();
    for command in std::mem::take(&mut lane.pending) {
        let sequence = lane.first + u64::try_from(lane.issued.len()).unwrap_or(u64::MAX);
        let issued = match command {
            Command::Read(request) => {
                jobs.push(Job {
                    lane: id,
                    sequence,
                    request,
                });
                Issued::Read(None)
            }
            Command::Status { array, index } => Issued::Status { array, index },
            Command::Signal { fence, value } => Issued::Signal { fence, value },
            Command::Event(event) => Issued::Event(event),
        };
        lane.issued.push_back(issued);
    }
    let completions = retire(lane);
    state.ready[class].extend(jobs);
    completions
}

/// Completes the front of a queue's line as far as it can.
fn retire(lane: &mut Lane) -> Vec<Completion> {
    let mut completions = Vec::new();
    loop {
        let entry = match lane.issued.front() {
            Some(Issued::Read(None)) | None => break,
            Some(_) => lane.issued.pop_front(),
        };
        lane.first += 1;
        match entry {
            Some(Issued::Read(Some(result))) if result < 0 => {
                if lane.failure == S_OK {
                    lane.failure = result;
                }
                if lane.first_error == S_OK {
                    lane.first_error = result;
                }
                lane.errors += 1;
                if lane.error_event != 0 {
                    completions.push(Completion::Event(lane.error_event));
                }
            }
            Some(Issued::Status { array, index }) => {
                let status = unsafe { com::Shared::<StatusArray>::state(array as *const c_void) };
                status.finish(index, std::mem::replace(&mut lane.failure, S_OK));
                completions.push(Completion::ReleaseArray(array));
            }
            Some(Issued::Signal { fence, value }) => {
                completions.push(Completion::Signal { fence, value });
            }
            Some(Issued::Event(event)) => completions.push(Completion::Event(event)),
            Some(Issued::Read(_)) | None => {}
        }
    }
    completions
}

/// Carries out completions outside the engine's lock.
fn complete(completions: Vec<Completion>) {
    for completion in completions {
        match completion {
            Completion::Signal { fence, value } => {
                let signal: unsafe extern "system" fn(usize, u64) -> i32 =
                    unsafe { std::mem::transmute(method(fence, 10)) };
                let _ = unsafe { signal(fence, value) };
                release_object(fence);
            }
            Completion::Event(event) => {
                let _ = unsafe { SetEvent(HANDLE(event as *mut c_void)) };
            }
            Completion::ReleaseArray(array) => {
                let _ = unsafe { com::release::<StatusArray>(array as *mut c_void) };
            }
            Completion::ReleaseFence(fence) => release_object(fence),
        }
    }
}

/// Drops a command that will never run, letting go of what it holds.
fn discard(command: Command) {
    match command {
        Command::Status { array, .. } => complete(vec![Completion::ReleaseArray(array)]),
        Command::Signal { fence, .. } => complete(vec![Completion::ReleaseFence(fence)]),
        Command::Read(_) | Command::Event(_) => {}
    }
}

/// The address of method `slot` of the COM object at `object`.
fn method(object: usize, slot: usize) -> usize {
    let table = unsafe { (object as *const *const usize).read() };
    let entry = table.wrapping_add(slot);
    unsafe { entry.read() }
}

/// Takes a reference to the COM object at `object`.
pub(crate) fn add_ref_object(object: usize) {
    let add_ref: unsafe extern "system" fn(usize) -> u32 =
        unsafe { std::mem::transmute(method(object, 1)) };
    let _ = unsafe { add_ref(object) };
}

/// Lets go of a reference to the COM object at `object`.
fn release_object(object: usize) {
    let release: unsafe extern "system" fn(usize) -> u32 =
        unsafe { std::mem::transmute(method(object, 2)) };
    let _ = unsafe { release(object) };
}

/// A worker: takes ready reads by priority within the staging budget and
/// runs them.
fn work() {
    let engine = engine();
    let mut scratch = Scratch::default();
    let mut kept = 0;
    loop {
        let job = {
            let mut state = engine.lock();
            loop {
                if let Some(job) = take(&mut state) {
                    break job;
                }
                state = engine
                    .work
                    .wait(state)
                    .unwrap_or_else(PoisonError::into_inner);
            }
        };
        let cost = job.request.cost();
        let result = match request::execute(&job.request, &mut scratch) {
            Ok(()) => S_OK,
            Err(code) => code,
        };
        let now = scratch.settle();
        if now >= kept {
            SCRATCH_KEPT.fetch_add(now - kept, Ordering::Relaxed);
        } else {
            SCRATCH_KEPT.fetch_sub(kept - now, Ordering::Relaxed);
        }
        kept = now;
        let completions = {
            let mut state = engine.lock();
            state.in_flight = state.in_flight.saturating_sub(cost);
            let completions = state
                .lanes
                .get_mut(&job.lane)
                .map_or_else(Vec::new, |lane| {
                    lane.running = lane.running.saturating_sub(1);
                    let index = usize::try_from(job.sequence.saturating_sub(lane.first))
                        .unwrap_or(usize::MAX);
                    if let Some(Issued::Read(slot)) = lane.issued.get_mut(index) {
                        *slot = Some(result);
                    }
                    retire(lane)
                });
            engine.finished.notify_all();
            engine.work.notify_all();
            completions
        };
        complete(completions);
    }
}

/// Takes the next read to start, if one fits the staging budget: the class
/// with the fewest weighted bytes served goes first.
fn take(state: &mut State) -> Option<Job> {
    let class = (0..4)
        .filter(|&class| !state.ready[class].is_empty())
        .min_by_key(|&class| state.served[class])?;
    let cost = state.ready[class].front()?.request.cost();
    if state.in_flight > 0 && state.in_flight + cost > state.staging {
        return None;
    }
    let job = state.ready[class].pop_front()?;
    state.served[class] = state.served[class].saturating_add(cost.saturating_mul(WEIGHTS[class]));
    if state.ready.iter().all(VecDeque::is_empty) {
        state.served = [0; 4];
    }
    state.in_flight += cost;
    if let Some(lane) = state.lanes.get_mut(&job.lane) {
        lane.running += 1;
    }
    Some(job)
}
