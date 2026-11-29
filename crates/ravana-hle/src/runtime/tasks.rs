//! Task queues (`XTaskQueue`), the area that also holds async calls and
//! the thread checks. A queue has a work port and a completion port, each
//! run by the game when it dispatches (manual), on the thread pool, on a
//! thread of its own one at a time (serialized) or at once on the
//! submitting thread (immediate). A null queue handle means the process
//! queue. Terminating a queue cancels what is still queued, each callback
//! learning it was canceled, and calls the game's termination callback once
//! the last has run.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HANDLE, INVALID_HANDLE_VALUE};
use windows::Win32::System::Threading::{
    INFINITE, RegisterWaitForSingleObject, UnregisterWaitEx, WT_EXECUTEONLYONCE,
};

use super::{Interface, Methods, Object, add_ref, calls, methods, missing};
use crate::com::{E_INVALIDARG, Guid, S_OK};

/// `E_ABORT`: the queue was terminated, or the call canceled.
pub(crate) const E_ABORT: i32 = 0x8000_4004_u32.cast_signed();

/// The work port.
pub(crate) const WORK: u32 = 0;

/// The completion port.
pub(crate) const COMPLETION: u32 = 1;

/// A dispatch that waits as long as it takes.
const FOREVER: u32 = u32::MAX;

/// How long an idle pool thread waits for work before it ends.
const IDLE_EXIT: Duration = Duration::from_secs(30);

/// The most pool threads.
const POOL_LIMIT: usize = 256;

/// How often a serialized port's thread looks whether its port is gone.
const PORT_CHECK_MS: u32 = 1000;

/// A queued callback: `(context, canceled)`.
pub(crate) type Callback = unsafe extern "system" fn(*mut c_void, bool);

/// A monitor: `(context, queue, port)`, told of every submission.
type MonitorCallback = unsafe extern "system" fn(*mut c_void, *const c_void, u32);

/// The game's termination callback: `(context)`.
type TerminatedCallback = unsafe extern "system" fn(*mut c_void);

/// Work of Ravana's own for the pool or the timer.
type Job = Box<dyn FnOnce() + Send>;

thread_local! {
    /// The queues whose callbacks this thread is inside of, innermost last.
    static RUNNING: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };

    /// `XThreadSetTimeSensitive` of this thread.
    static TIME_SENSITIVE: Cell<bool> = const { Cell::new(false) };
}

/// A lock, whether or not a panicking thread held it.
pub(super) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// How a port runs its callbacks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// When the game dispatches.
    Manual,
    /// On the thread pool.
    ThreadPool,
    /// On a thread of its own, one at a time.
    Serialized,
    /// On the submitting thread, at once.
    Immediate,
}

impl Mode {
    /// The mode numbered `value` in `XTaskQueueDispatchMode`.
    const fn from_number(value: u32) -> Option<Self> {
        match value {
            0 => Some(Self::Manual),
            1 => Some(Self::ThreadPool),
            2 => Some(Self::Serialized),
            3 => Some(Self::Immediate),
            _ => None,
        }
    }
}

/// A callback waiting to run, and the queue that counts it until it has.
#[derive(Debug, Clone)]
pub(crate) struct Task {
    /// The callback.
    callback: Callback,
    /// Its context, as an address.
    context: usize,
    /// The queue it was submitted to.
    queue: Weak<Queue>,
}

impl Task {
    /// A task of `callback` with `context`.
    pub(crate) fn new(context: *mut c_void, callback: Callback) -> Self {
        Self {
            callback,
            context: context.expose_provenance(),
            queue: Weak::new(),
        }
    }

    /// Runs the callback, then lets its queue count it done.
    pub(crate) fn run(self, canceled: bool) {
        let queue = self.queue.as_ptr().addr();
        RUNNING.with_borrow_mut(|running| running.push(queue));
        let context = std::ptr::with_exposed_provenance_mut(self.context);
        unsafe { (self.callback)(context, canceled) };
        RUNNING.with_borrow_mut(Vec::pop);
        if let Some(queue) = self.queue.upgrade() {
            queue.ran();
        }
    }

    /// Whether the task was submitted to `queue`.
    fn of(&self, queue: &Arc<Queue>) -> bool {
        std::ptr::eq(self.queue.as_ptr(), Arc::as_ptr(queue))
    }
}

/// One port: how it runs callbacks, and those waiting in it.
#[derive(Debug)]
struct Port {
    /// How it runs callbacks.
    mode: Mode,
    /// Callbacks waiting, in manual and serialized ports.
    tasks: Mutex<VecDeque<Task>>,
    /// Woken when a callback arrives or a queue on the port ends.
    ready: Condvar,
}

/// Live ports by handle, for composite queues.
static PORTS: LazyLock<Mutex<HashMap<usize, Weak<Port>>>> = LazyLock::new(Mutex::default);

impl Port {
    /// A port of `mode`; a serialized one gets a thread of its own, which
    /// ends after the port.
    fn new(mode: Mode) -> Arc<Self> {
        let port = Arc::new(Self {
            mode,
            tasks: Mutex::default(),
            ready: Condvar::new(),
        });
        lock(&PORTS).insert(Arc::as_ptr(&port).addr(), Arc::downgrade(&port));
        if mode == Mode::Serialized {
            let weak = Arc::downgrade(&port);
            let spawned = std::thread::Builder::new()
                .name(String::from("ravana queue"))
                .spawn(move || Self::serve(&weak));
            if spawned.is_err() {
                tracing::warn!(target: "runtime", "no thread for a serialized task queue port");
            }
        }
        port
    }

    /// A serialized port's thread: its callbacks one at a time, until the
    /// port is gone.
    fn serve(weak: &Weak<Self>) {
        while let Some(port) = weak.upgrade() {
            let task = port.take(PORT_CHECK_MS, || false);
            drop(port);
            if let Some(task) = task {
                task.run(false);
            }
        }
    }

    /// Hands `task` on as the port's mode says.
    fn push(&self, task: Task) {
        match self.mode {
            Mode::Immediate => task.run(false),
            Mode::ThreadPool => POOL.submit(Pooled::Task(task)),
            Mode::Manual | Mode::Serialized => {
                lock(&self.tasks).push_back(task);
                self.ready.notify_one();
            }
        }
    }

    /// The next waiting callback, waiting up to `timeout_ms` unless `ended`
    /// says none will come.
    fn take(&self, timeout_ms: u32, ended: impl Fn() -> bool) -> Option<Task> {
        let waiting = |tasks: &mut VecDeque<Task>| tasks.is_empty() && !ended();
        let tasks = lock(&self.tasks);
        let mut tasks = if timeout_ms == FOREVER {
            self.ready
                .wait_while(tasks, waiting)
                .unwrap_or_else(PoisonError::into_inner)
        } else {
            let timeout = Duration::from_millis(timeout_ms.into());
            self.ready
                .wait_timeout_while(tasks, timeout, waiting)
                .unwrap_or_else(PoisonError::into_inner)
                .0
        };
        tasks.pop_front()
    }

    /// Takes out the callbacks of `queue` waiting here, leaving those of
    /// other queues on the port in order.
    fn take_of(&self, queue: &Arc<Queue>) -> Vec<Task> {
        let mut tasks = lock(&self.tasks);
        let (ours, others): (VecDeque<Task>, VecDeque<Task>) = std::mem::take(&mut *tasks)
            .into_iter()
            .partition(|task| task.of(queue));
        *tasks = others;
        ours.into()
    }
}

impl Drop for Port {
    /// Forgets the port's handle.
    fn drop(&mut self) {
        lock(&PORTS).remove(&std::ptr::from_ref(self).addr());
    }
}

/// What waits in the pool.
enum Pooled {
    /// A game callback.
    Task(Task),
    /// Ravana's own work.
    Job(Job),
}

impl Pooled {
    /// Runs it.
    fn run(self) {
        match self {
            Self::Task(task) => task.run(false),
            Self::Job(job) => job(),
        }
    }
}

/// The pool's books.
struct PoolState {
    /// Work waiting for a thread.
    work: VecDeque<Pooled>,
    /// Threads waiting for work.
    idle: usize,
    /// All threads.
    threads: usize,
}

/// The thread pool behind thread-pool ports. A thread starts whenever work
/// waits and none is idle, so a callback that blocks on another queued one
/// never starves it; idle threads end after [`IDLE_EXIT`].
struct Pool {
    /// Its books.
    state: Mutex<PoolState>,
    /// Woken when work arrives.
    ready: Condvar,
}

/// The one pool.
static POOL: Pool = Pool {
    state: Mutex::new(PoolState {
        work: VecDeque::new(),
        idle: 0,
        threads: 0,
    }),
    ready: Condvar::new(),
};

impl Pool {
    /// Queues `work`, starting a thread when none is idle.
    fn submit(&'static self, work: Pooled) {
        let mut state = lock(&self.state);
        state.work.push_back(work);
        if state.work.len() > state.idle && state.threads < POOL_LIMIT {
            let spawned = std::thread::Builder::new()
                .name(String::from("ravana pool"))
                .spawn(move || self.serve());
            if spawned.is_ok() {
                state.threads += 1;
            }
        }
        self.ready.notify_one();
    }

    /// A pool thread.
    fn serve(&self) {
        let mut state = lock(&self.state);
        loop {
            if let Some(work) = state.work.pop_front() {
                drop(state);
                work.run();
                state = lock(&self.state);
                continue;
            }
            state.idle += 1;
            let (guard, waited) = self
                .ready
                .wait_timeout(state, IDLE_EXIT)
                .unwrap_or_else(PoisonError::into_inner);
            state = guard;
            state.idle -= 1;
            if waited.timed_out() && state.work.is_empty() {
                state.threads -= 1;
                return;
            }
        }
    }

    /// Takes out the callbacks of `queue` waiting in the pool.
    fn take_of(&self, queue: &Arc<Queue>) -> Vec<Task> {
        let mut state = lock(&self.state);
        let (ours, others): (VecDeque<Pooled>, VecDeque<Pooled>) = std::mem::take(&mut state.work)
            .into_iter()
            .partition(|work| matches!(work, Pooled::Task(task) if task.of(queue)));
        state.work = others;
        drop(state);
        ours.into_iter()
            .filter_map(|work| match work {
                Pooled::Task(task) => Some(task),
                Pooled::Job(_) => None,
            })
            .collect()
    }
}

/// The timer's books.
struct TimerState {
    /// Jobs by due time and arrival.
    jobs: BTreeMap<(Instant, u64), Job>,
    /// Whether the timer's thread runs.
    running: bool,
}

/// Runs `job` on the thread pool.
pub(crate) fn spawn(job: impl FnOnce() + Send + 'static) {
    POOL.submit(Pooled::Job(Box::new(job)));
}

/// One thread that waits out every delay and hands each job to the pool
/// when it is due, so a slow callback holds up no other.
struct Timer {
    /// Its books.
    state: Mutex<TimerState>,
    /// Woken when a job arrives.
    ready: Condvar,
}

/// The one timer.
static TIMER: Timer = Timer {
    state: Mutex::new(TimerState {
        jobs: BTreeMap::new(),
        running: false,
    }),
    ready: Condvar::new(),
};

impl Timer {
    /// Runs `job` on the pool after `delay`.
    fn after(&'static self, delay: Duration, job: Job) {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let now = Instant::now();
        let due = now.checked_add(delay).unwrap_or(now);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let mut state = lock(&self.state);
        state.jobs.insert((due, id), job);
        if !state.running {
            let spawned = std::thread::Builder::new()
                .name(String::from("ravana timer"))
                .spawn(move || self.serve());
            state.running = spawned.is_ok();
        }
        self.ready.notify_one();
    }

    /// The timer's thread.
    fn serve(&self) {
        let mut state = lock(&self.state);
        loop {
            let now = Instant::now();
            state = match state.jobs.first_key_value().map(|(&(due, _), _)| due) {
                None => self
                    .ready
                    .wait(state)
                    .unwrap_or_else(PoisonError::into_inner),
                Some(due) if due > now => {
                    self.ready
                        .wait_timeout(state, due.saturating_duration_since(now))
                        .unwrap_or_else(PoisonError::into_inner)
                        .0
                }
                Some(_) => {
                    if let Some((_, job)) = state.jobs.pop_first() {
                        POOL.submit(Pooled::Job(job));
                    }
                    state
                }
            };
        }
    }
}

/// A queue: its two ports, monitors, and the callbacks it has out.
#[derive(Debug)]
pub(crate) struct Queue {
    /// The work and completion ports.
    ports: [Arc<Port>; 2],
    /// Monitors: token, context address and callback.
    monitors: Mutex<Vec<(u64, usize, MonitorCallback)>>,
    /// Whether the queue was terminated.
    terminated: AtomicBool,
    /// Delayed callbacks still waiting out their delay, by number: their
    /// port and the callback.
    delayed: Mutex<BTreeMap<u64, (u32, Task)>>,
    /// Callbacks submitted and not yet run, and the termination callback
    /// (context address and callback) that waits for them.
    outstanding: Mutex<(usize, Option<(usize, TerminatedCallback)>)>,
    /// Woken whenever one of its callbacks has run.
    idle: Condvar,
}

impl Queue {
    /// A queue over `ports`.
    fn new(ports: [Arc<Port>; 2]) -> Arc<Self> {
        Arc::new(Self {
            ports,
            monitors: Mutex::default(),
            terminated: AtomicBool::new(false),
            delayed: Mutex::default(),
            outstanding: Mutex::new((0, None)),
            idle: Condvar::new(),
        })
    }

    /// Submits `task` to `port`, after `delay_ms` unless that is zero.
    pub(crate) fn submit(self: &Arc<Self>, port: u32, delay_ms: u32, mut task: Task) -> i32 {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        if port > COMPLETION {
            return E_INVALIDARG;
        }
        if self.terminated.load(Ordering::Acquire) {
            return E_ABORT;
        }
        task.queue = Arc::downgrade(self);
        if delay_ms == 0 {
            return self.deliver(port, task, false);
        }
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        {
            let mut delayed = lock(&self.delayed);
            if self.terminated.load(Ordering::Acquire) {
                return E_ABORT;
            }
            lock(&self.outstanding).0 += 1;
            delayed.insert(id, (port, task));
        }
        let queue = Arc::clone(self);
        TIMER.after(
            Duration::from_millis(delay_ms.into()),
            Box::new(move || {
                let due = lock(&queue.delayed).remove(&id);
                if let Some((port, task)) = due {
                    queue.deliver(port, task, true);
                }
            }),
        );
        S_OK
    }

    /// Hands `task` to `port`, unless the queue was terminated: a new task
    /// is then refused, and one counted already (delayed) is canceled.
    fn deliver(self: &Arc<Self>, port: u32, task: Task, counted: bool) -> i32 {
        let Some(target) = self.ports.get(port as usize) else {
            return E_INVALIDARG;
        };
        let inline = {
            let mut outstanding = lock(&self.outstanding);
            if self.terminated.load(Ordering::Acquire) {
                drop(outstanding);
                if counted {
                    task.run(true);
                }
                return E_ABORT;
            }
            outstanding.0 += usize::from(!counted);
            if target.mode == Mode::Immediate {
                Some(task)
            } else {
                target.push(task);
                None
            }
        };
        if let Some(task) = inline {
            task.run(false);
        }
        self.tell_monitors(port);
        S_OK
    }

    /// Tells every monitor of a submission to `port`.
    fn tell_monitors(self: &Arc<Self>, port: u32) {
        let monitors = lock(&self.monitors).clone();
        let handle: *const c_void = Arc::as_ptr(self).cast();
        for (_, context, callback) in monitors {
            unsafe { callback(std::ptr::with_exposed_provenance_mut(context), handle, port) };
        }
    }

    /// One of its callbacks has run; the last after termination ends it.
    fn ran(&self) {
        let ended = {
            let mut outstanding = lock(&self.outstanding);
            outstanding.0 = outstanding.0.saturating_sub(1);
            self.idle.notify_all();
            if outstanding.0 > 0 {
                return;
            }
            outstanding.1.take()
        };
        if let Some((context, callback)) = ended {
            unsafe { callback(std::ptr::with_exposed_provenance_mut(context)) };
        }
    }

    /// Terminates the queue: what is queued or waiting out a delay is
    /// canceled and new work is refused. Termination is over, and
    /// `callback` runs, once the callbacks under way have returned too:
    /// here with `wait`, else on the thread of the last. Called from one of
    /// the queue's own callbacks, it waits for all but those it is inside.
    fn terminate(
        self: &Arc<Self>,
        wait: bool,
        context: usize,
        callback: Option<TerminatedCallback>,
    ) {
        {
            let _outstanding = lock(&self.outstanding);
            self.terminated.store(true, Ordering::Release);
        }
        let mut canceled: Vec<Task> = std::mem::take(&mut *lock(&self.delayed))
            .into_values()
            .map(|(_, task)| task)
            .collect();
        for port in &self.ports {
            canceled.extend(port.take_of(self));
            port.ready.notify_all();
        }
        canceled.extend(POOL.take_of(self));
        for task in canceled {
            task.run(true);
        }
        let me = Arc::as_ptr(self).addr();
        let own =
            RUNNING.with_borrow(|running| running.iter().filter(|&&queue| queue == me).count());
        let mut outstanding = lock(&self.outstanding);
        if wait {
            let outstanding = self
                .idle
                .wait_while(outstanding, |state| state.0 > own)
                .unwrap_or_else(PoisonError::into_inner);
            drop(outstanding);
        } else if outstanding.0 > 0 {
            outstanding.1 = callback.map(|callback| (context, callback));
            return;
        } else {
            drop(outstanding);
        }
        if let Some(callback) = callback {
            unsafe { callback(std::ptr::with_exposed_provenance_mut(context)) };
        }
    }

    /// Runs one callback waiting in manual `port`, waiting up to
    /// `timeout_ms`; whether one ran. A wait ends when the queue is
    /// terminated, as a dispatching thread's loop expects.
    fn dispatch(&self, port: u32, timeout_ms: u32) -> bool {
        let Some(target) = self.ports.get(port as usize) else {
            return false;
        };
        if target.mode != Mode::Manual {
            return false;
        }
        match target.take(timeout_ms, || self.terminated.load(Ordering::Acquire)) {
            Some(task) => {
                task.run(false);
                true
            }
            None => false,
        }
    }
}

/// Queues by handle, each with how many handles the game holds.
type Handles = HashMap<usize, (Arc<Queue>, usize)>;

/// Queue handles the game holds.
static QUEUES: LazyLock<Mutex<Handles>> = LazyLock::new(Mutex::default);

/// The process queue's handle: `None` until first needed, `Some(0)` once
/// the game cleared it.
static PROCESS: Mutex<Option<usize>> = Mutex::new(None);

/// Files `queue` with one handle and returns it.
fn register(queue: Arc<Queue>) -> usize {
    let handle = Arc::as_ptr(&queue).addr();
    lock(&QUEUES).insert(handle, (queue, 1));
    handle
}

/// The queue behind `handle`; null means the process queue.
pub(crate) fn queue(handle: *const c_void) -> Option<Arc<Queue>> {
    let handle = if handle.is_null() {
        process_handle()?
    } else {
        handle.addr()
    };
    lock(&QUEUES)
        .get(&handle)
        .map(|(queue, _)| Arc::clone(queue))
}

/// Adds a handle to the queue behind `handle`.
fn add_reference(handle: usize) -> bool {
    lock(&QUEUES).get_mut(&handle).is_some_and(|entry| {
        entry.1 += 1;
        true
    })
}

/// Drops a handle to the queue behind `handle`, the last closing it.
fn drop_reference(handle: usize) {
    let mut queues = lock(&QUEUES);
    let last = queues.get_mut(&handle).is_some_and(|entry| {
        entry.1 = entry.1.saturating_sub(1);
        entry.1 == 0
    });
    if last {
        queues.remove(&handle);
    }
}

/// The process queue's handle, made with two thread-pool ports the first
/// time; `None` once the game cleared it.
fn process_handle() -> Option<usize> {
    let mut process = lock(&PROCESS);
    match *process {
        Some(0) => None,
        Some(handle) => Some(handle),
        None => {
            let queue = Queue::new([Port::new(Mode::ThreadPool), Port::new(Mode::ThreadPool)]);
            let handle = register(queue);
            *process = Some(handle);
            Some(handle)
        }
    }
}

/// Writes `value` through `out`, unless null.
///
/// # Safety
///
/// `out` is null or room for a `T`.
unsafe fn hand_out<T>(out: *mut T, value: T) {
    if !out.is_null() {
        unsafe { out.write(value) };
    }
}

/// `XTaskQueueCreate(work mode, completion mode, queue out)`.
///
/// # Safety
///
/// `out` is null or room for a handle.
pub(super) unsafe extern "system" fn create(
    _this: *const Object,
    work: u32,
    completion: u32,
    out: *mut *const c_void,
) -> i32 {
    let (Some(work), Some(completion)) = (Mode::from_number(work), Mode::from_number(completion))
    else {
        return E_INVALIDARG;
    };
    if out.is_null() {
        return E_INVALIDARG;
    }
    let handle = register(Queue::new([Port::new(work), Port::new(completion)]));
    unsafe { hand_out(out, std::ptr::with_exposed_provenance(handle)) };
    S_OK
}

/// `XTaskQueueCreateComposite(work port, completion port, queue out)`.
///
/// # Safety
///
/// `out` is null or room for a handle.
unsafe extern "system" fn create_composite(
    _this: *const Object,
    work: *const c_void,
    completion: *const c_void,
    out: *mut *const c_void,
) -> i32 {
    let port = |handle: *const c_void| lock(&PORTS).get(&handle.addr()).and_then(Weak::upgrade);
    let (Some(work), Some(completion)) = (port(work), port(completion)) else {
        return E_INVALIDARG;
    };
    if out.is_null() {
        return E_INVALIDARG;
    }
    let handle = register(Queue::new([work, completion]));
    unsafe { hand_out(out, std::ptr::with_exposed_provenance(handle)) };
    S_OK
}

/// `XTaskQueueGetPort(queue, port, port out)`.
///
/// # Safety
///
/// `out` is null or room for a handle.
unsafe extern "system" fn get_port(
    _this: *const Object,
    handle: *const c_void,
    port: u32,
    out: *mut *const c_void,
) -> i32 {
    let Some(queue) = queue(handle) else {
        return E_INVALIDARG;
    };
    let Some(found) = queue.ports.get(port as usize) else {
        return E_INVALIDARG;
    };
    if out.is_null() {
        return E_INVALIDARG;
    }
    unsafe { hand_out(out, Arc::as_ptr(found).cast()) };
    S_OK
}

/// `XTaskQueueDuplicateHandle(queue, handle out)`.
///
/// # Safety
///
/// `out` is null or room for a handle.
unsafe extern "system" fn duplicate(
    _this: *const Object,
    handle: *const c_void,
    out: *mut *const c_void,
) -> i32 {
    let handle = if handle.is_null() {
        process_handle().unwrap_or(0)
    } else {
        handle.addr()
    };
    if out.is_null() || !add_reference(handle) {
        return E_INVALIDARG;
    }
    unsafe { hand_out(out, std::ptr::with_exposed_provenance(handle)) };
    S_OK
}

/// `XTaskQueueDispatch(queue, port, timeout)`.
pub(super) extern "system" fn dispatch(
    _this: *const Object,
    handle: *const c_void,
    port: u32,
    timeout_ms: u32,
) -> bool {
    queue(handle).is_some_and(|queue| queue.dispatch(port, timeout_ms))
}

/// `XTaskQueueCloseHandle(queue)`.
pub(super) extern "system" fn close(_this: *const Object, handle: *const c_void) {
    if !handle.is_null() {
        drop_reference(handle.addr());
    }
}

/// `XTaskQueueSubmitCallback(queue, port, context, callback)`.
extern "system" fn submit(
    this: *const Object,
    handle: *const c_void,
    port: u32,
    context: *mut c_void,
    callback: Option<Callback>,
) -> i32 {
    submit_delayed(this, handle, port, 0, context, callback)
}

/// `XTaskQueueSubmitDelayedCallback(queue, port, delay, context, callback)`.
extern "system" fn submit_delayed(
    _this: *const Object,
    handle: *const c_void,
    port: u32,
    delay_ms: u32,
    context: *mut c_void,
    callback: Option<Callback>,
) -> i32 {
    let (Some(queue), Some(callback)) = (queue(handle), callback) else {
        return E_INVALIDARG;
    };
    queue.submit(port, delay_ms, Task::new(context, callback))
}

/// `XTaskQueueTerminate(queue, wait, context, callback)`.
extern "system" fn terminate(
    _this: *const Object,
    handle: *const c_void,
    wait: u8,
    context: *mut c_void,
    callback: Option<TerminatedCallback>,
) -> i32 {
    let Some(queue) = queue(handle) else {
        return E_INVALIDARG;
    };
    queue.terminate(wait != 0, context.expose_provenance(), callback);
    S_OK
}

/// Tokens of monitors and waiters.
static TOKENS: AtomicU64 = AtomicU64::new(1);

/// `XTaskQueueRegisterMonitor(queue, context, callback, token out)`.
///
/// # Safety
///
/// `token` is null or room for a token.
unsafe extern "system" fn register_monitor(
    _this: *const Object,
    handle: *const c_void,
    context: *mut c_void,
    callback: Option<MonitorCallback>,
    token: *mut u64,
) -> i32 {
    let (Some(queue), Some(callback)) = (queue(handle), callback) else {
        return E_INVALIDARG;
    };
    if token.is_null() {
        return E_INVALIDARG;
    }
    let id = TOKENS.fetch_add(1, Ordering::Relaxed);
    lock(&queue.monitors).push((id, context.expose_provenance(), callback));
    unsafe { hand_out(token, id) };
    S_OK
}

/// `XTaskQueueUnregisterMonitor(queue, token)`.
extern "system" fn unregister_monitor(_this: *const Object, handle: *const c_void, token: u64) {
    if let Some(queue) = queue(handle) {
        lock(&queue.monitors).retain(|&(id, _, _)| id != token);
    }
}

/// A callback waiting on a handle, and where it goes once signaled.
struct Waiter {
    /// The queue.
    queue: Arc<Queue>,
    /// The port.
    port: u32,
    /// The callback.
    task: Task,
}

/// Registered waits by token: the system's wait and the boxed waiter, as
/// addresses.
static WAITERS: LazyLock<Mutex<HashMap<u64, (usize, usize)>>> = LazyLock::new(Mutex::default);

/// Submits a waiter's callback once its handle is signaled.
///
/// # Safety
///
/// `waiter` is a boxed [`Waiter`], alive until its wait is unregistered.
unsafe extern "system" fn signaled(waiter: *mut c_void, _timed_out: bool) {
    let waiter = unsafe { &*waiter.cast::<Waiter>() };
    let result = waiter.queue.submit(waiter.port, 0, waiter.task.clone());
    if result < 0 {
        tracing::warn!(target: "runtime", result = format_args!("{:#010x}", result.cast_unsigned()), "a signaled waiter's callback was refused");
    }
}

/// `XTaskQueueRegisterWaiter(queue, port, handle, context, callback, token
/// out)`: once `object` is signaled, the callback is submitted to the port,
/// once.
///
/// # Safety
///
/// `object` is a waitable handle; `token` is null or room for a token.
unsafe extern "system" fn register_waiter(
    _this: *const Object,
    handle: *const c_void,
    port: u32,
    object: *mut c_void,
    context: *mut c_void,
    callback: Option<Callback>,
    token: *mut u64,
) -> i32 {
    let (Some(queue), Some(callback)) = (queue(handle), callback) else {
        return E_INVALIDARG;
    };
    if token.is_null() || object.is_null() || port > COMPLETION {
        return E_INVALIDARG;
    }
    let waiter = Box::into_raw(Box::new(Waiter {
        queue,
        port,
        task: Task::new(context, callback),
    }));
    let mut wait = HANDLE::default();
    let registered = unsafe {
        RegisterWaitForSingleObject(
            &raw mut wait,
            HANDLE(object),
            Some(signaled),
            Some(waiter.cast_const().cast()),
            INFINITE,
            WT_EXECUTEONLYONCE,
        )
    };
    if registered.is_err() {
        drop(unsafe { Box::from_raw(waiter) });
        return E_INVALIDARG;
    }
    let id = TOKENS.fetch_add(1, Ordering::Relaxed);
    lock(&WAITERS).insert(id, (wait.0.expose_provenance(), waiter.expose_provenance()));
    unsafe { hand_out(token, id) };
    S_OK
}

/// `XTaskQueueUnregisterWaiter(queue, token)`: after the callback's
/// submission, if that is under way.
extern "system" fn unregister_waiter(_this: *const Object, _handle: *const c_void, token: u64) {
    let Some((wait, waiter)) = lock(&WAITERS).remove(&token) else {
        return;
    };
    let wait = HANDLE(std::ptr::with_exposed_provenance_mut(wait));
    let _ = unsafe { UnregisterWaitEx(wait, Some(INVALID_HANDLE_VALUE)) };
    drop(unsafe { Box::from_raw(std::ptr::with_exposed_provenance_mut::<Waiter>(waiter)) });
}

/// `XTaskQueueGetCurrentProcessTaskQueue(queue out)`: a new handle to the
/// process queue; false when the game cleared it.
///
/// # Safety
///
/// `out` is null or room for a handle.
unsafe extern "system" fn process_queue(_this: *const Object, out: *mut *const c_void) -> bool {
    let handle = process_handle().filter(|&handle| add_reference(handle));
    let pointer = handle.map_or(std::ptr::null(), std::ptr::with_exposed_provenance);
    unsafe { hand_out(out, pointer) };
    handle.is_some()
}

/// `XTaskQueueSetCurrentProcessTaskQueue(queue)`: the process queue from
/// now on, or none.
extern "system" fn set_process_queue(_this: *const Object, handle: *const c_void) {
    let new = if handle.is_null() {
        0
    } else if add_reference(handle.addr()) {
        handle.addr()
    } else {
        return;
    };
    let old = lock(&PROCESS).replace(new);
    if let Some(old) = old.filter(|&old| old != 0) {
        drop_reference(old);
    }
}

/// `XThreadSetTimeSensitive(sensitive)`: remembered; the console's checks
/// on such threads are debug asserts.
extern "system" fn set_time_sensitive(_this: *const Object, sensitive: u8) -> i32 {
    TIME_SENSITIVE.set(sensitive != 0);
    S_OK
}

/// `XThreadIsTimeSensitive`.
extern "system" fn is_time_sensitive(_this: *const Object) -> bool {
    TIME_SENSITIVE.get()
}

/// The check every runtime call makes that its thread is not time
/// sensitive: a debug assert on the console.
extern "system" fn check_thread(_this: *const Object) {}

/// The area's provider and interface id.
const AREA: Guid = Guid::new(
    0x073b_7dcb,
    0x1fcf,
    0x4030,
    [0x94, 0xbe, 0xe3, 0xc9, 0xeb, 0x62, 0x34, 0x28],
);

/// The area's methods: async calls, task queues, then the thread checks.
static METHODS: Methods = methods([
    missing::<0> as *const (),
    add_ref as *const (),
    add_ref as *const (),
    calls::status as *const (),
    calls::result_size as *const (),
    calls::cancel as *const (),
    calls::run as *const (),
    calls::begin as *const (),
    calls::begin_alloc as *const (),
    calls::schedule as *const (),
    calls::complete as *const (),
    calls::result as *const (),
    create as *const (),
    create_composite as *const (),
    get_port as *const (),
    duplicate as *const (),
    dispatch as *const (),
    close as *const (),
    submit as *const (),
    submit_delayed as *const (),
    register_waiter as *const (),
    unregister_waiter as *const (),
    terminate as *const (),
    register_monitor as *const (),
    unregister_monitor as *const (),
    process_queue as *const (),
    set_process_queue as *const (),
    set_time_sensitive as *const (),
    missing::<28> as *const (),
    check_thread as *const (),
    is_time_sensitive as *const (),
]);

/// The area's object.
static OBJECT: Object = Object::new("tasks", &METHODS);

/// The area's interfaces.
pub(super) static INTERFACES: &[Interface] = &[(AREA, AREA, &OBJECT)];

#[cfg(test)]
mod tests {
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::time::{Duration, Instant};

    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{CreateEventW, SetEvent};

    use super::{
        COMPLETION, E_ABORT, WORK, close, create, create_composite, dispatch, duplicate, get_port,
        is_time_sensitive, process_queue, register_monitor, register_waiter, set_time_sensitive,
        submit, submit_delayed, terminate, unregister_waiter,
    };

    /// A context the test callbacks count into: runs, cancellations.
    #[derive(Debug, Default)]
    struct Counts {
        /// Callbacks run.
        ran: AtomicU32,
        /// Callbacks canceled.
        canceled: AtomicU32,
    }

    impl Counts {
        /// The context to hand a callback.
        fn context(&self) -> *mut c_void {
            std::ptr::from_ref(self).cast_mut().cast()
        }
    }

    /// Counts a run or a cancellation.
    unsafe extern "system" fn count(context: *mut c_void, canceled: bool) {
        let counts = unsafe { &*context.cast::<Counts>() };
        let field = if canceled {
            &counts.canceled
        } else {
            &counts.ran
        };
        field.fetch_add(1, Ordering::SeqCst);
    }

    /// Counts the termination callback in `ran`.
    unsafe extern "system" fn ended(context: *mut c_void) {
        unsafe { count(context, false) };
    }

    /// Terminates, waiting, the queue whose handle the context holds.
    unsafe extern "system" fn end_own(context: *mut c_void, _canceled: bool) {
        let queue = unsafe { context.cast::<*const c_void>().read() };
        assert_eq!(
            terminate(std::ptr::null(), queue, 1, std::ptr::null_mut(), None),
            0
        );
    }

    /// Counts a monitor's call in `ran`.
    unsafe extern "system" fn heard(context: *mut c_void, _queue: *const c_void, _port: u32) {
        unsafe { count(context, false) };
    }

    /// A new queue of these modes.
    fn queue(work: u32, completion: u32) -> *const c_void {
        let mut handle = std::ptr::null();
        assert_eq!(
            unsafe { create(std::ptr::null(), work, completion, &raw mut handle) },
            0
        );
        handle
    }

    /// Waits up to five seconds for `done`.
    fn until(done: impl Fn() -> bool) -> bool {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !done() {
            if Instant::now() > deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        true
    }

    /// Manual ports run on dispatch, immediate ones at once; termination
    /// cancels what is left, refuses new work and calls back.
    #[test]
    fn manual_and_immediate_ports() {
        let this = std::ptr::null();
        let counts = Counts::default();
        let queue = queue(0, 3);
        assert_eq!(
            submit(this, queue, COMPLETION, counts.context(), Some(count)),
            0
        );
        assert_eq!(counts.ran.load(Ordering::SeqCst), 1);
        assert_eq!(submit(this, queue, WORK, counts.context(), Some(count)), 0);
        assert_eq!(counts.ran.load(Ordering::SeqCst), 1);
        assert!(dispatch(this, queue, WORK, 0));
        assert_eq!(counts.ran.load(Ordering::SeqCst), 2);
        assert!(!dispatch(this, queue, WORK, 0));
        assert!(!dispatch(this, queue, COMPLETION, 0));
        assert_eq!(submit(this, queue, WORK, counts.context(), Some(count)), 0);
        let ends = Counts::default();
        assert_eq!(terminate(this, queue, 1, ends.context(), Some(ended)), 0);
        assert_eq!(counts.canceled.load(Ordering::SeqCst), 1);
        assert_eq!(ends.ran.load(Ordering::SeqCst), 1);
        assert_eq!(
            submit(this, queue, WORK, counts.context(), Some(count)),
            E_ABORT
        );
        close(this, queue);
    }

    /// Thread-pool and serialized ports run every callback.
    #[test]
    fn pooled_and_serialized_ports() {
        let this = std::ptr::null();
        let counts = Counts::default();
        let queue = queue(1, 2);
        for _ in 0..16 {
            assert_eq!(submit(this, queue, WORK, counts.context(), Some(count)), 0);
            assert_eq!(
                submit(this, queue, COMPLETION, counts.context(), Some(count)),
                0
            );
        }
        assert!(until(|| counts.ran.load(Ordering::SeqCst) == 32));
        assert_eq!(terminate(this, queue, 1, std::ptr::null_mut(), None), 0);
        close(this, queue);
    }

    /// A delayed callback waits out its delay; one still waiting when the
    /// queue ends is canceled.
    #[test]
    fn delayed_callbacks() {
        let this = std::ptr::null();
        let counts = Counts::default();
        let queue = queue(3, 3);
        let start = Instant::now();
        assert_eq!(
            submit_delayed(this, queue, WORK, 30, counts.context(), Some(count)),
            0
        );
        assert!(until(|| counts.ran.load(Ordering::SeqCst) == 1));
        assert!(start.elapsed() >= Duration::from_millis(30));
        assert_eq!(
            submit_delayed(this, queue, WORK, 60_000, counts.context(), Some(count)),
            0
        );
        assert_eq!(terminate(this, queue, 1, std::ptr::null_mut(), None), 0);
        assert_eq!(counts.canceled.load(Ordering::SeqCst), 1);
        close(this, queue);
    }

    /// Termination from inside one of the queue's own callbacks, waiting,
    /// returns.
    #[test]
    fn a_callback_may_terminate_its_own_queue() {
        let this = std::ptr::null();
        let mut handle = queue(0, 0);
        assert_eq!(
            submit(this, handle, WORK, (&raw mut handle).cast(), Some(end_own)),
            0
        );
        assert!(dispatch(this, handle, WORK, 0));
        close(this, handle);
    }

    /// Monitors hear of submissions; a composite queue shares its ports.
    #[test]
    fn monitors_and_composites() {
        let this = std::ptr::null();
        let counts = Counts::default();
        let heard_counts = Counts::default();
        let queue = queue(0, 0);
        let mut token = 0;
        assert_eq!(
            unsafe {
                register_monitor(
                    this,
                    queue,
                    heard_counts.context(),
                    Some(heard),
                    &raw mut token,
                )
            },
            0
        );
        let (mut work, mut completion) = (std::ptr::null(), std::ptr::null());
        assert_eq!(unsafe { get_port(this, queue, WORK, &raw mut work) }, 0);
        assert_eq!(
            unsafe { get_port(this, queue, COMPLETION, &raw mut completion) },
            0
        );
        let mut composite = std::ptr::null();
        assert_eq!(
            unsafe { create_composite(this, work, completion, &raw mut composite) },
            0
        );
        assert_eq!(
            submit(this, composite, WORK, counts.context(), Some(count)),
            0
        );
        assert!(dispatch(this, queue, WORK, 0));
        assert_eq!(counts.ran.load(Ordering::SeqCst), 1);
        assert_eq!(submit(this, queue, WORK, counts.context(), Some(count)), 0);
        assert_eq!(heard_counts.ran.load(Ordering::SeqCst), 1);
        assert!(dispatch(this, composite, WORK, 0));
        close(this, composite);
        close(this, queue);
    }

    /// A waiter's callback is submitted once its handle is signaled.
    #[test]
    fn waiters() {
        let this = std::ptr::null();
        let counts = Counts::default();
        let queue = queue(1, 1);
        let event = unsafe { CreateEventW(None, true, false, None) };
        let Ok(event) = event else {
            return;
        };
        let mut token = 0;
        assert_eq!(
            unsafe {
                register_waiter(
                    this,
                    queue,
                    WORK,
                    event.0,
                    counts.context(),
                    Some(count),
                    &raw mut token,
                )
            },
            0
        );
        assert_eq!(counts.ran.load(Ordering::SeqCst), 0);
        assert!(unsafe { SetEvent(event) }.is_ok());
        assert!(until(|| counts.ran.load(Ordering::SeqCst) == 1));
        unregister_waiter(this, queue, token);
        assert!(unsafe { CloseHandle(event) }.is_ok());
        close(this, queue);
    }

    /// Handles count: a duplicate outlives the first close. The process
    /// queue hands out handles; threads keep their own time sensitivity.
    #[test]
    fn handles_and_the_process_queue() {
        let this = std::ptr::null();
        let counts = Counts::default();
        let queue = queue(3, 3);
        let mut copy = std::ptr::null();
        assert_eq!(unsafe { duplicate(this, queue, &raw mut copy) }, 0);
        close(this, queue);
        assert_eq!(submit(this, copy, WORK, counts.context(), Some(count)), 0);
        close(this, copy);
        assert_ne!(submit(this, copy, WORK, counts.context(), Some(count)), 0);
        let mut process = std::ptr::null();
        assert!(unsafe { process_queue(this, &raw mut process) });
        assert!(!process.is_null());
        close(this, process);
        assert!(set_time_sensitive(this, 1) == 0 && is_time_sensitive(this));
        assert!(set_time_sensitive(this, 0) == 0 && !is_time_sensitive(this));
    }
}
