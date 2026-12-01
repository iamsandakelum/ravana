//! Submission to the PC's queues. Each console queue has a line and a
//! timeline of its own, and all of them run on one PC queue of graphics
//! work ([`one_queue`]), or each on a PC queue of its own type. Work reaches
//! the PC queue in the order the game submits it, as steps: run a batch of
//! lists, wait for a fence,
//! signal a fence, write a console fence's value, copy page-directory
//! entries, or a gate that holds what follows on the CPU until memory
//! satisfies it. While a queue is held its later steps wait in line behind
//! the gate, in order; the gate thread lets them go.
//!
//! Nothing runs on the GPU before the device exists and every arena the
//! game has made so far is open, so the first submission waits for both;
//! after that, a submission made while arenas are still being opened waits
//! in line, as behind a gate, until every arena made before it is open,
//! and one made while textures are being uploaded until those queued
//! before it are done.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMMAND_QUEUE_DESC, D3D12_COMMAND_QUEUE_FLAG_NONE, D3D12_COMMAND_QUEUE_PRIORITY_HIGH,
    D3D12_COMMAND_QUEUE_PRIORITY_NORMAL, D3D12_FENCE_FLAG_NONE, D3D12_WRITEBUFFERIMMEDIATE_MODE,
    D3D12_WRITEBUFFERIMMEDIATE_MODE_MARKER_OUT, D3D12_WRITEBUFFERIMMEDIATE_PARAMETER,
    ID3D12CommandAllocator, ID3D12CommandList, ID3D12CommandQueue, ID3D12Device, ID3D12Fence,
    ID3D12GraphicsCommandList7, ID3D12Resource,
};
use windows::core::HSTRING;

use crate::fence::Fence;
use crate::gate::Gate;
use crate::pool::{self, Kind};
use crate::remap::Remap;
use crate::ring::{self, Cursor};
use crate::stats::Histogram;
use crate::sync::Signalled;
use crate::timeline::{self, MOST_QUEUES, Stamp, Timeline};
use crate::{barrier, title};

/// How long the first submission waits for the views and the page
/// directory, which the device's thread makes right after the device.
const ATTACH_WAIT: Duration = Duration::from_secs(5);

/// How long the first submission waits for the game's arenas to open.
const OPEN_WAIT: Duration = Duration::from_secs(20);

/// How long a queue's work may wait behind a gate before it is logged.
const LONG_HOLD: Duration = Duration::from_secs(2);

/// Lists a queue records for itself with one allocator before it takes
/// another.
const OWN_USES: u32 = 256;

/// The console's queue priority that asks for a high one.
const HIGH_PRIORITY: i32 = 100;

/// Submissions' times, for the heartbeat.
pub(crate) static SUBMIT_TIMES: Histogram = Histogram::new();

/// How long queues' work was held before it ran, by what held it: arenas
/// opening, texture uploads, memory a gate compares, and signals not yet
/// submitted; for the heartbeat.
pub(crate) static HOLD_TIMES: [Histogram; 4] = [const { Histogram::new() }; 4];

/// The kind of hold `step` would make, as [`HOLD_TIMES`] indexes it.
const fn hold_kind(step: &Step) -> usize {
    match step {
        Step::Open(_) => 0,
        Step::Uploads(_) => 1,
        Step::Gate(_) => 2,
        _ => 3,
    }
}

/// Console fence values written on the GPU and on the CPU instead, for the
/// heartbeat.
static VALUES: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Queues with steps held behind a gate.
static HELD: AtomicUsize = AtomicUsize::new(0);

/// The PC queues made, by timeline index.
static QUEUES: [OnceLock<&'static HostQueue>; MOST_QUEUES] =
    [const { OnceLock::new() }; MOST_QUEUES];

/// Where a value is written on the GPU: a buffer, the byte in it, and the
/// byte's GPU address.
#[derive(Debug, Clone)]
pub(crate) struct Target {
    /// The buffer.
    pub(crate) buffer: ID3D12Resource,
    /// The byte's offset in the buffer.
    pub(crate) offset: u64,
    /// The byte's GPU address.
    pub(crate) gpu: u64,
}

/// What step `step` does, for traces: fences by their PC fences'
/// addresses, so a wait and the signal it waits for read alike.
pub(crate) fn describe(step: &Step) -> String {
    match step {
        Step::Execute(lists) => format!("run {}", lists.len()),
        Step::Wait(fence, value) => format!("wait {:#x} >= {value}", Arc::as_ptr(fence).addr()),
        Step::Signal(fence, value) => format!("signal {:#x} = {value}", Arc::as_ptr(fence).addr()),
        Step::Value { host, value, .. } => {
            format!("value {:#x} = {value}", Arc::as_ptr(host).addr())
        }
        Step::Gate(gate) => format!(
            "gate {:#x} compare {} reference {}",
            gate.va, gate.compare, gate.reference
        ),
        Step::Open(generation) => format!("open {generation}"),
        Step::Uploads(generation) => format!("uploads {generation}"),
        Step::Remap(_) => String::from("remap"),
        Step::Timeline(value) => format!("timeline {value}"),
        Step::Write { va, value, .. } => format!("write {va:#x} = {value}"),
    }
}

/// Whether every console queue runs its work on one PC queue of graphics
/// work, in the order the game submits it (`RAVANA_ONE_QUEUE`, on unless
/// `0`). The game orders its queues by fences and by waits on memory its
/// other queues write; on one PC queue no queue runs ahead of work it
/// depends on, whichever of those the game used, while each console queue
/// keeps a line of its own, so a wait for a fence another queue has yet to
/// be given holds only its own queue's work.
pub(crate) fn one_queue() -> bool {
    static ONE: OnceLock<bool> = OnceLock::new();
    *ONE.get_or_init(|| std::env::var_os("RAVANA_ONE_QUEUE").is_none_or(|value| value != "0"))
}

/// The PC queue of graphics work every console queue runs on under
/// [`one_queue`], made the first time; `None` when the device makes none.
fn shared_queue(device: &ID3D12Device) -> Option<ID3D12CommandQueue> {
    static SHARED: OnceLock<Option<ID3D12CommandQueue>> = OnceLock::new();
    SHARED
        .get_or_init(|| {
            let desc = D3D12_COMMAND_QUEUE_DESC {
                Type: Kind::Direct.list_type(),
                Priority: D3D12_COMMAND_QUEUE_PRIORITY_NORMAL.0,
                Flags: D3D12_COMMAND_QUEUE_FLAG_NONE,
                NodeMask: 0,
            };
            let queue: Option<ID3D12CommandQueue> =
                unsafe { device.CreateCommandQueue(&raw const desc) }
                    .inspect_err(
                        |error| tracing::error!(target: "d3d12", %error, "no shared PC queue"),
                    )
                    .ok();
            queue
        })
        .clone()
}

/// One thing a queue does, in order.
#[derive(Debug)]
pub(crate) enum Step {
    /// Runs a batch of lists.
    Execute(Vec<Option<ID3D12CommandList>>),
    /// Waits until a fence reaches a value: on the GPU once a signal of
    /// the value is on its way, in line on the CPU until then.
    Wait(Arc<Signalled>, u64),
    /// Signals a fence once the work before is done.
    Signal(Arc<Signalled>, u64),
    /// Writes a console fence's value once the work before is done, then
    /// signals its PC fence.
    Value {
        /// The console fence, written from the CPU once its PC fence gets
        /// there when there is no target.
        fence: Option<Fence>,
        /// Its PC fence.
        host: Arc<Signalled>,
        /// Where its value is on the GPU.
        target: Option<Target>,
        /// The value.
        value: u64,
        /// The value written before, whose high half tells whether one
        /// 4-byte write suffices.
        previous: u64,
    },
    /// Holds what follows until memory satisfies it.
    Gate(Gate),
    /// Holds what follows until the first this many arenas put in line to
    /// open are open.
    Open(u64),
    /// Holds what follows until the first this many texture uploads queued
    /// are done, then waits on the GPU for their copies.
    Uploads(u64),
    /// Copies page-directory entries in queue order.
    Remap(Remap),
    /// Signals the queue's timeline.
    Timeline(u64),
    /// Writes a value from the CPU once the work before is done, for
    /// memory the GPU cannot reach.
    Write {
        /// The title address.
        va: u64,
        /// The value.
        value: u64,
        /// Whether it is 8 bytes rather than 4.
        wide: bool,
    },
}

/// What a queue records for itself: values, directory copies.
#[derive(Debug, Default)]
struct Own {
    /// The allocator in use.
    allocator: Option<ID3D12CommandAllocator>,
    /// The list, reset for each use.
    list: Option<ID3D12GraphicsCommandList7>,
    /// Upload memory for values and directory entries.
    ring: Cursor,
    /// Lists recorded with the allocator.
    uses: u32,
}

/// A queue's line: the steps held behind a gate, and what it records for
/// itself.
#[derive(Debug, Default)]
struct Line {
    /// Steps held, the gate first.
    held: VecDeque<Step>,
    /// What it records for itself.
    own: Own,
    /// The last value signalled on the drain fence.
    drained: u64,
    /// Since when the step at the front has been held, and whether that
    /// was logged.
    held_since: Option<(Instant, bool)>,
}

/// A PC queue behind a console queue.
#[derive(Debug)]
pub(crate) struct HostQueue {
    /// Its timeline's index.
    index: usize,
    /// The queue.
    queue: ID3D12CommandQueue,
    /// The kind of list it runs.
    kind: Kind,
    /// Its timeline.
    timeline: &'static Timeline,
    /// A fence it signals and waits on to finish everything before a step.
    drain: ID3D12Fence,
    /// Its line.
    line: Mutex<Line>,
}

impl HostQueue {
    /// A PC queue for a console queue of type `kind` with console priority
    /// `priority`; `None` without a device or past [`MOST_QUEUES`].
    pub(crate) fn new(kind: u32, priority: i32) -> Option<&'static Self> {
        let device = crate::host::host()?.device();
        let kind = Kind::recorded(kind);
        let queue = if one_queue() {
            shared_queue(device)?
        } else {
            let desc = D3D12_COMMAND_QUEUE_DESC {
                Type: kind.list_type(),
                Priority: if priority == HIGH_PRIORITY {
                    D3D12_COMMAND_QUEUE_PRIORITY_HIGH.0
                } else {
                    D3D12_COMMAND_QUEUE_PRIORITY_NORMAL.0
                },
                Flags: D3D12_COMMAND_QUEUE_FLAG_NONE,
                NodeMask: 0,
            };
            unsafe { device.CreateCommandQueue(&raw const desc) }
                .inspect_err(|error| tracing::error!(target: "d3d12", %error, "no PC queue"))
                .ok()?
        };
        if kind != Kind::Copy {
            crate::record::time_clock(&queue);
        }
        let fence: ID3D12Fence = unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.ok()?;
        let drain: ID3D12Fence = unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.ok()?;
        let Some(index) = timeline::register(fence) else {
            tracing::error!(target: "d3d12", most = MOST_QUEUES, "too many queues to follow");
            return None;
        };
        if !one_queue() {
            let name = HSTRING::from(format!("{kind:?} queue {index}"));
            let _ = unsafe { queue.SetName(&name) };
        }
        let made: &'static Self = Box::leak(Box::new(Self {
            index,
            queue,
            kind,
            timeline: timeline::get(index)?,
            drain,
            line: Mutex::new(Line::default()),
        }));
        let _ = QUEUES.get(index)?.set(made);
        tracing::debug!(target: "d3d12", index, ?kind, priority, "PC queue");
        Some(made)
    }

    /// Its timeline's index.
    pub(crate) fn index(&self) -> usize {
        self.index
    }

    /// The PC queue.
    pub(crate) fn queue(&self) -> &ID3D12CommandQueue {
        &self.queue
    }

    /// The kind of list it runs.
    pub(crate) fn kind(&self) -> Kind {
        self.kind
    }

    /// The line, locked.
    fn line(&self) -> MutexGuard<'_, Line> {
        self.line.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Runs `steps` in order, then signals the timeline; steps behind a
    /// closed gate wait in line. Returns the timeline value that tells
    /// when all of it is done.
    pub(crate) fn submit(&self, steps: impl IntoIterator<Item = Step>) -> u64 {
        let started = Instant::now();
        title::publish();
        let generation = title::title().generation();
        let uploads = crate::upload::generation();
        let mut line = self.line();
        let value = self.timeline.next();
        self.send_guarded(&mut line);
        self.send_sampled(&mut line, value);
        let was_held = !line.held.is_empty();
        if !title::title().opened_through(generation) {
            line.held.push_back(Step::Open(generation));
        }
        if crate::upload::outstanding(uploads) {
            line.held.push_back(Step::Uploads(uploads));
        }
        line.held.extend(steps);
        line.held.push_back(Step::Timeline(value));
        self.run_held(&mut line);
        let held = !line.held.is_empty();
        match (was_held, held) {
            (false, true) => {
                HELD.fetch_add(1, Ordering::AcqRel);
                Gate::count_held();
            }
            (true, false) => {
                HELD.fetch_sub(1, Ordering::AcqRel);
            }
            _ => {}
        }
        drop(line);
        if held {
            crate::gate::wake();
        }
        SUBMIT_TIMES.since(started);
        value
    }

    /// Runs the steps in line from the front until a gate is closed.
    fn run_held(&self, line: &mut Line) {
        while let Some(step) = line.held.pop_front() {
            let closed = match &step {
                Step::Wait(fence, value) => !fence.on_its_way(*value),
                Step::Gate(gate) => !gate.open(),
                Step::Open(generation) => !title::title().opened_through(*generation),
                Step::Uploads(generation) => !crate::upload::done_through(*generation),
                _ => false,
            };
            if closed {
                line.held.push_front(step);
                if line.held_since.is_none() {
                    line.held_since = Some((Instant::now(), false));
                }
                return;
            }
            if let Some((since, _)) = line.held_since.take() {
                HOLD_TIMES[hold_kind(&step)].since(since);
            }
            self.run(line, step);
        }
    }

    /// Logs once the step that has held the queue's work longer than
    /// [`LONG_HOLD`], with what it waits for.
    fn note_long_hold(&self, line: &mut Line) {
        let Some((since, false)) = line.held_since else {
            return;
        };
        if since.elapsed() < LONG_HOLD {
            return;
        }
        line.held_since = Some((since, true));
        let waiting = line.held.len();
        match line.held.front() {
            Some(Step::Gate(gate)) => tracing::warn!(
                target: "d3d12",
                queue = self.index,
                waiting,
                va = format_args!("{:#x}", gate.va),
                compare = gate.compare,
                reference = gate.reference,
                memory = ?gate.memory(),
                "a queue's work has waited over two seconds for memory"
            ),
            Some(Step::Open(generation)) => tracing::warn!(
                target: "d3d12",
                queue = self.index,
                waiting,
                arenas = generation,
                done = title::title().done(),
                "a queue's work has waited over two seconds for arenas to open"
            ),
            Some(Step::Uploads(generation)) => tracing::warn!(
                target: "d3d12",
                queue = self.index,
                waiting,
                uploads = generation,
                done = crate::transfer::through(),
                "a queue's work has waited over two seconds for texture uploads"
            ),
            Some(Step::Wait(fence, value)) => tracing::warn!(
                target: "d3d12",
                queue = self.index,
                waiting,
                wanted = value,
                reached = unsafe { fence.fence().GetCompletedValue() },
                "a queue's work has waited over two seconds for a signal nobody has submitted"
            ),
            _ => {}
        }
    }

    /// Lets held steps go if their gate has opened; whether any are still
    /// held.
    fn release(&self) -> bool {
        let mut line = self.line();
        if line.held.is_empty() {
            return false;
        }
        self.run_held(&mut line);
        let held = !line.held.is_empty();
        if held {
            self.note_long_hold(&mut line);
        } else {
            HELD.fetch_sub(1, Ordering::AcqRel);
        }
        held
    }

    /// Runs one step.
    fn run(&self, line: &mut Line, step: Step) {
        match step {
            Step::Execute(lists) => {
                if !lists.is_empty() {
                    unsafe { self.queue.ExecuteCommandLists(&lists) };
                }
            }
            Step::Wait(fence, value) => {
                crate::waits::waited_on(fence.fence());
                if unsafe { fence.fence().GetCompletedValue() } < value
                    && let Err(error) = unsafe { self.queue.Wait(fence.fence(), value) }
                {
                    tracing::warn!(target: "d3d12", %error, "a PC queue would not wait");
                }
            }
            Step::Signal(fence, value) => {
                if let Err(error) = unsafe { self.queue.Signal(fence.fence(), value) } {
                    tracing::warn!(target: "d3d12", %error, "a PC queue would not signal");
                }
                fence.submitted(value);
                crate::gate::wake_if_held();
            }
            Step::Value {
                fence,
                host,
                target,
                value,
                previous,
            } => self.write_value(line, fence, &host, target.as_ref(), value, previous),
            Step::Gate(_) | Step::Open(_) => {}
            Step::Uploads(_) => crate::upload::wait_for(&self.queue),
            Step::Remap(plan) => self.record_remap(line, &plan),
            Step::Timeline(value) => {
                let _ = unsafe { self.queue.Signal(self.timeline.fence(), value) };
            }
            Step::Write { va, value, wide } => {
                let at = self.relay(line);
                crate::gate::mirror_write(va, value, wide, &self.drain, at);
            }
        }
    }

    /// Signals the drain fence's next value once everything before is
    /// done, without waiting for it; the value, for the CPU to wait on.
    fn relay(&self, line: &mut Line) -> u64 {
        line.drained += 1;
        let value = line.drained;
        let _ = unsafe { self.queue.Signal(&self.drain, value) };
        value
    }

    /// Opens the list the queue records for itself.
    fn own_list(&self, line: &mut Line) -> Option<ID3D12GraphicsCommandList7> {
        let own = &mut line.own;
        if own.uses >= OWN_USES
            && let Some(allocator) = own.allocator.take()
        {
            let mut stamp = Stamp::default();
            stamp.mark(self.index, self.timeline.submitted());
            pool::give_allocator(self.kind, allocator, &stamp);
            own.ring.give_back(&stamp);
            own.uses = 0;
        }
        if own.allocator.is_none() {
            own.allocator = pool::allocator(self.kind);
        }
        if own.list.is_none() {
            own.list = pool::list(self.kind);
            if let Some(list) = own.list.as_ref() {
                let name = HSTRING::from(format!(
                    "{:?} queue {}, its own list",
                    self.kind, self.index
                ));
                let _ = unsafe { list.SetName(&name) };
            }
        }
        let (Some(allocator), Some(list)) = (own.allocator.as_ref(), own.list.as_ref()) else {
            return None;
        };
        unsafe { list.Reset(allocator, None) }
            .inspect_err(|error| tracing::warn!(target: "d3d12", %error, "a queue's own list would not reset"))
            .ok()?;
        own.uses += 1;
        Some(list.clone())
    }

    /// Closes and runs the list the queue recorded for itself. A list that
    /// would not close is let go, never reset again, and its allocator is
    /// given back for a fresh one; the callers do its work another way.
    fn run_own(&self, line: &mut Line, list: &ID3D12GraphicsCommandList7) -> bool {
        if let Err(error) = unsafe { list.Close() } {
            let memory = if crate::pressure::out_of_memory(&error) {
                crate::ledger::out_of_memory(&error);
                crate::pressure::figures()
            } else {
                String::new()
            };
            tracing::warn!(target: "d3d12", %error, memory, "a queue's own list would not close");
            line.own.list = None;
            line.own.uses = OWN_USES;
            return false;
        }
        let base: &ID3D12CommandList = list;
        unsafe { self.queue.ExecuteCommandLists(&[Some(base.clone())]) };
        true
    }

    /// Finishes everything before this point on the GPU before anything
    /// after it starts.
    fn drain(&self, line: &mut Line) {
        line.drained += 1;
        let value = line.drained;
        let _ = unsafe { self.queue.Signal(&self.drain, value) };
        crate::waits::waited_on(&self.drain);
        let _ = unsafe { self.queue.Wait(&self.drain, value) };
    }

    /// Writes `value` at `target` once everything before is done, then
    /// signals `host`: one 4-byte write when the high half stays, else an
    /// 8-byte copy after the queue drains, so the value never tears. With
    /// no target, the CPU writes the console fence once `host` gets
    /// there.
    fn write_value(
        &self,
        line: &mut Line,
        fence: Option<Fence>,
        host: &Signalled,
        target: Option<&Target>,
        value: u64,
        previous: u64,
    ) {
        let written = target.is_some_and(|target| {
            if value >> 32 == previous >> 32 {
                self.write_low(line, target, value)
            } else {
                self.write_wide(line, target, value)
            }
        });
        match fence.filter(|_| !written) {
            Some(fence) => {
                let at = self.relay(line);
                crate::gate::mirror(fence, host.fence(), value, &self.drain, at);
            }
            None => {
                if let Err(error) = unsafe { self.queue.Signal(host.fence(), value) } {
                    tracing::warn!(target: "d3d12", %error, "a PC queue would not signal a fence");
                }
            }
        }
        host.submitted(value);
        crate::gate::wake_if_held();
        VALUES[usize::from(!written)].fetch_add(1, Ordering::Relaxed);
        crate::gate::probe(host.fence(), value);
    }

    /// Writes the low half of `value` at `target` once everything before
    /// is done.
    fn write_low(&self, line: &mut Line, target: &Target, value: u64) -> bool {
        let Some(list) = self.own_list(line) else {
            return false;
        };
        let parameter = D3D12_WRITEBUFFERIMMEDIATE_PARAMETER {
            Dest: target.gpu,
            Value: (value & 0xFFFF_FFFF) as u32,
        };
        let mode: D3D12_WRITEBUFFERIMMEDIATE_MODE = D3D12_WRITEBUFFERIMMEDIATE_MODE_MARKER_OUT;
        unsafe { list.WriteBufferImmediate(1, &raw const parameter, Some(&raw const mode)) };
        self.run_own(line, &list)
    }

    /// Copies all 8 bytes of `value` to `target` after the queue drains.
    fn write_wide(&self, line: &mut Line, target: &Target, value: u64) -> bool {
        let Some(slice) = line.own.ring.take(8, 8) else {
            return false;
        };
        unsafe { slice.cpu.cast::<u64>().write_unaligned(value) };
        let Some(list) = self.own_list(line) else {
            return false;
        };
        unsafe {
            list.CopyBufferRegion(&target.buffer, target.offset, slice.buffer, slice.offset, 8);
        }
        self.drain(line);
        self.run_own(line, &list)
    }

    /// Sends up what the game's CPU wrote into memory living on the card
    /// since the last send ([`crate::guard`]), on the PC queue now, ahead of
    /// this submission's work: arenas that have just come to live on the
    /// card whole from their place in the PC's memory, written runs through
    /// upload memory.
    fn send_guarded(&self, line: &mut Line) {
        crate::sparse::apply(&self.queue);
        let send = crate::guard::take();
        if send.whole.is_empty() && send.runs.is_empty() {
            return;
        }
        let Some(list) = self.own_list(line) else {
            return;
        };
        barrier::before_write(&list, self.kind);
        let mut larges = Vec::new();
        for arena in &send.whole {
            if let (Some(card), Some(place)) = (arena.gpu_side(), arena.placed()) {
                match arena.sparse() {
                    Some(sparse) => {
                        let runs = sparse.backed_runs();
                        crate::sparse::apply(&self.queue);
                        for (first, count) in runs {
                            let (at, bytes) = (first * ring::PAGE, count * ring::PAGE);
                            unsafe {
                                list.CopyBufferRegion(card.buffer(), at, place.buffer(), at, bytes);
                            }
                        }
                    }
                    None => unsafe {
                        list.CopyBufferRegion(card.buffer(), 0, place.buffer(), 0, arena.bytes());
                    },
                }
                arena.sent_whole();
            }
        }
        for (arena, runs) in &send.runs {
            let Some(card) = arena.gpu_side() else {
                continue;
            };
            if arena.sparse().is_some() {
                for &(offset, bytes) in runs {
                    arena.need(offset, bytes);
                }
                crate::sparse::apply(&self.queue);
            }
            for &(offset, bytes) in runs {
                let Some(source) = arena.at(offset, bytes) else {
                    continue;
                };
                let staged = if bytes <= ring::PAGE {
                    line.own
                        .ring
                        .take(bytes, 16)
                        .map(|slice| (slice.buffer.clone(), slice.offset, slice.cpu))
                } else {
                    ring::large(bytes).map(|large| {
                        let staged = (large.buffer.clone(), 0, large.cpu);
                        larges.push(large.buffer);
                        staged
                    })
                };
                let Some((buffer, at, cpu)) = staged else {
                    continue;
                };
                let Ok(count) = usize::try_from(bytes) else {
                    continue;
                };
                unsafe { std::ptr::copy_nonoverlapping(source, cpu, count) };
                unsafe { list.CopyBufferRegion(card.buffer(), offset, &buffer, at, bytes) };
            }
        }
        crate::directory::publish();
        barrier::after_write(&list);
        self.run_own(line, &list);
        if !larges.is_empty() {
            let mut stamp = Stamp::default();
            stamp.mark(self.index, self.timeline.submitted());
            for large in larges {
                ring::keep_large(large, &stamp);
            }
        }
    }

    /// Copies the sampled bitmap back and clears it, once a presented
    /// frame, ahead of this submission's work, whose timeline value is
    /// `value`, on a graphics queue; and tells the residency what the
    /// bitmaps the GPU has finished say ([`crate::sampled`]).
    fn send_sampled(&self, line: &mut Line, value: u64) {
        if self.kind == Kind::Direct
            && crate::sampled::due()
            && let Some(list) = self.own_list(line)
        {
            if crate::sampled::record(&list, self.index, value) {
                self.run_own(line, &list);
            } else {
                let _ = unsafe { list.Close() };
            }
        }
        crate::sampled::note();
    }

    /// Copies the entries of `plan` into the directory's GPU copy, in
    /// queue order; without a GPU copy, writes them at once.
    fn record_remap(&self, line: &mut Line, plan: &Remap) {
        let title = title::title();
        let bytes = plan.upload_bytes();
        let Some(directory) = title.directory_copy() else {
            plan.apply_now(title.directory());
            return;
        };
        if bytes == 0 {
            return;
        }
        let (buffer, offset, cpu, large) = if bytes <= ring::PAGE {
            let Some(slice) = line.own.ring.take(bytes, 8) else {
                plan.apply_now(title.directory());
                return;
            };
            (slice.buffer.clone(), slice.offset, slice.cpu, None)
        } else {
            let Some(large) = ring::large(bytes) else {
                plan.apply_now(title.directory());
                return;
            };
            (large.buffer.clone(), 0, large.cpu, Some(large.buffer))
        };
        let Some(list) = self.own_list(line) else {
            plan.apply_now(title.directory());
            return;
        };
        barrier::before_write(&list, self.kind);
        unsafe { plan.record(&list, directory, &buffer, offset, cpu) };
        barrier::after_write(&list);
        if !self.run_own(line, &list) {
            plan.apply_now(title.directory());
        }
        if let Some(large) = large {
            let mut stamp = Stamp::default();
            stamp.mark(self.index, self.timeline.submitted());
            ring::keep_large(large, &stamp);
        }
    }
}

/// Whether any queue has steps held behind a gate.
pub(crate) fn held() -> bool {
    HELD.load(Ordering::Acquire) > 0
}

/// Lets held steps go on every queue whose gate has opened.
pub(crate) fn release_held() {
    if !held() {
        return;
    }
    for queue in QUEUES.iter().filter_map(OnceLock::get) {
        queue.release();
    }
}

/// Whether work can run on the GPU: the device exists and the game's
/// arenas are open. The first call waits for both and logs how long that
/// took.
pub(crate) fn ready() -> bool {
    static READY: OnceLock<bool> = OnceLock::new();
    *READY.get_or_init(|| {
        let started = Instant::now();
        if crate::host::host().is_none() {
            tracing::warn!(target: "d3d12", "no PC device: the game's GPU work is done as soon as it is submitted");
            return false;
        }
        let device_ms = started.elapsed().as_millis();
        let title = title::title();
        let open = title.wait_attached(ATTACH_WAIT) && title.wait_open(OPEN_WAIT);
        tracing::info!(
            target: "d3d12",
            device_wait_ms = device_ms,
            arena_wait_ms = started.elapsed().as_millis() - device_ms,
            arenas_open = open,
            "the game's GPU work runs on the PC's queues"
        );
        true
    })
}

/// Console fence values written on the GPU and on the CPU since the last
/// count.
pub(crate) fn values() -> (u64, u64) {
    (
        VALUES[0].swap(0, Ordering::Relaxed),
        VALUES[1].swap(0, Ordering::Relaxed),
    )
}
