//! The recording of a console list into PC lists. A recording is a run of
//! parts: each part is a PC list, with the wait that must come before it
//! and the signal that follows it. A wait on title memory cuts the
//! recording before it, and a write the queues must signal cuts it after;
//! the queue turns the parts into its steps when the list is submitted.
//! One thread records a list at a time, as on the console, so nothing here
//! takes a lock.

mod barriers;
mod checkpoint;
mod copy;
mod draw;
mod indirect;
mod query;
mod snapshot;
mod spill;
#[cfg(test)]
mod tests;
mod timing;
mod unordered;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_QUERY_TYPE_TIMESTAMP, D3D12_WRITEBUFFERIMMEDIATE_MODE_MARKER_OUT,
    D3D12_WRITEBUFFERIMMEDIATE_PARAMETER, ID3D12CommandAllocator, ID3D12CommandList,
    ID3D12GraphicsCommandList7,
};
use windows::Win32::System::Performance::QueryPerformanceCounter;

pub(crate) use self::barriers::{
    Group, Legacy, counts as barrier_counts, initial_layout, layout_of_state, twin_copies,
};
pub(crate) use self::copy::{Location, counts as copy_counts};
use self::draw::{Bound, State};
pub(crate) use self::draw::{
    COMPUTE, DRAW_TIMES, Dropped, GRAPHICS, IndexView, VertexView, counts as draw_counts,
    recorded as draws_recorded,
};
pub(crate) use self::query::counts as query_counts;
pub(crate) use self::snapshot::Snapshot;
pub(crate) use self::timing::{clock as time_clock, collect as collect_times, log as log_times};
pub(crate) use self::unordered::{Values, counts as unordered_counts};
use crate::fence::Fence;
use crate::gate::{self, AddressFence, Gate, compare};
use crate::pool::{self, Kind};
use crate::ring::Cursor;
use crate::submit::{Step, Target};
use crate::sync::Signalled;
use crate::timeline::Stamp;
use crate::{barrier, submit, title};

/// The flag of a 64-bit value write that asks for the GPU's timestamp.
const GPU_TIMESTAMP: u32 = 1;

/// The flags of a 64-bit value write that ask for a timestamp instead of
/// the value: the GPU's clock, or the CPU's.
const TIMESTAMP: u32 = 1 | 2;

/// Value writes dropped because their address is not in an open arena,
/// since the last count.
static UNRESOLVED: AtomicU64 = AtomicU64::new(0);

/// Parts closed since the last count.
static PARTS: AtomicU64 = AtomicU64::new(0);

/// Lists that would not close, since the last count.
static BROKEN: AtomicU64 = AtomicU64::new(0);

/// Whether a timestamp write has been logged.
static STAMPED: AtomicBool = AtomicBool::new(false);

/// What a part waits for before it runs.
#[derive(Debug)]
pub(crate) enum Wait {
    /// A PC fence reaching a value.
    Fence(Arc<Signalled>, u64),
    /// An address fence reaching a value, waited on by the GPU.
    Address(&'static AddressFence, u64),
    /// Memory the CPU watches.
    Gate(Gate),
}

/// What follows a part once it is done.
#[derive(Debug)]
pub(crate) enum Signal {
    /// A console fence's value is written and its PC fence signalled.
    Value(Fence, u64),
    /// An address fence is signalled.
    Address(&'static AddressFence, u64),
    /// The CPU writes a value at a title address the GPU cannot reach: the
    /// address, the value, and whether it is 8 bytes rather than 4.
    Memory(u64, u64, bool),
}

/// A closed PC list, what comes before it and what follows it.
#[derive(Debug)]
pub(crate) struct Part {
    /// The list; `None` when its work was lost, as a list that would not
    /// open or close, while its wait and signal still hold.
    list: Option<ID3D12GraphicsCommandList7>,
    /// What it waits for.
    wait: Option<Wait>,
    /// What follows it.
    signal: Option<Signal>,
}

/// A console list's recording.
#[derive(Debug)]
pub(crate) struct Recorder {
    /// The kind of PC list.
    kind: Kind,
    /// The allocator lent for this recording.
    allocator: Option<ID3D12CommandAllocator>,
    /// The PC list being recorded.
    open: Option<ID3D12GraphicsCommandList7>,
    /// The parts closed so far.
    parts: Vec<Part>,
    /// PC lists of earlier recordings, to record into again.
    spare: Vec<ID3D12GraphicsCommandList7>,
    /// The wait the next part starts with.
    wait: Option<Wait>,
    /// Upload memory for values and contexts.
    ring: Cursor,
    /// Title memory for the spill tables of programs whose root parameters
    /// lie past their user-data registers.
    spills: spill::Spills,
    /// What the game set for draws and dispatches.
    state: State,
    /// What the PC list being recorded has of it.
    bound: Bound,
    /// The run of draws going on in a traced frame.
    run: Option<checkpoint::Run>,
    /// The predicate the list's work runs under: the arena bytes it reads
    /// and the operation, since `SetPredication`.
    predicate: Option<(title::Resolved, u32)>,
    /// Its draws and dispatches timed on the card.
    timed: timing::Timed,
    /// PC textures its work reads or writes directly, kept until the GPU
    /// has passed it.
    kept: Vec<Arc<crate::texture::HostTexture>>,
}

impl Recorder {
    /// An empty recording of a console list of type `kind`.
    pub(crate) fn new(kind: u32) -> Self {
        Self {
            kind: Kind::recorded(kind),
            allocator: None,
            open: None,
            parts: Vec::new(),
            spare: Vec::new(),
            wait: None,
            ring: Cursor::default(),
            spills: spill::Spills::default(),
            state: State::default(),
            bound: Bound::default(),
            run: None,
            predicate: None,
            timed: timing::Timed::default(),
            kept: Vec::new(),
        }
    }

    /// The PC list being recorded, opened the first time.
    fn list(&mut self) -> Option<&ID3D12GraphicsCommandList7> {
        if self.open.is_none() {
            if self.allocator.is_none() {
                self.allocator = pool::allocator(self.kind);
            }
            let allocator = self.allocator.as_ref()?;
            let list = self.spare.pop().or_else(|| pool::list(self.kind))?;
            if let Err(error) = unsafe { list.Reset(allocator, None) } {
                tracing::warn!(target: "d3d12", %error, "a PC list would not reset");
                self.spare.push(list);
                return None;
            }
            if let Some(predicate) = self.predicate {
                query::predicate(&list, Some(predicate));
            }
            crate::removal::opened(&list);
            self.open = Some(list);
            self.bound = Bound::default();
        }
        self.open.as_ref()
    }

    /// Closes the PC list being recorded, or an empty one, into a part
    /// with the wait before it and `signal` after it. A list that would
    /// not open or close loses its work, never the wait and signal, which
    /// other queues and the game count on.
    fn cut(&mut self, signal: Option<Signal>) {
        self.end_run();
        let opened = self.list().is_some();
        if let Some(list) = self.open.as_ref() {
            self.timed.resolve(list);
        }
        let list = self.open.take().filter(|_| opened).and_then(|list| {
            if let Err(error) = unsafe { list.Close() } {
                BROKEN.fetch_add(1, Ordering::Relaxed);
                tracing::warn!(target: "d3d12", %error, "a PC list would not close; its work is lost, its waits and signals kept");
                self.spare.push(list);
                return None;
            }
            Some(list)
        });
        if list.is_some() {
            PARTS.fetch_add(1, Ordering::Relaxed);
        } else if !opened {
            BROKEN.fetch_add(1, Ordering::Relaxed);
        }
        self.parts.push(Part {
            list,
            wait: self.wait.take(),
            signal,
        });
    }

    /// `Close`: the last part closes, so a recording always has one.
    pub(crate) fn close(&mut self) {
        if self.open.is_some() || self.wait.is_some() || self.parts.is_empty() {
            self.cut(None);
        }
    }

    /// `Reset`: what the last recording held goes back, to be used again
    /// once the GPU has passed `stamp`. The PC lists it closed go back too,
    /// as a submission held behind a gate may still have to run them; the
    /// one never closed is kept to record into.
    pub(crate) fn reset(&mut self, stamp: &Stamp) {
        if let Some(list) = self.open.take() {
            let _ = unsafe { list.Close() };
            self.spare.push(list);
        }
        for list in self.parts.drain(..).filter_map(|part| part.list) {
            pool::give_list(self.kind, list, stamp);
        }
        if let Some(allocator) = self.allocator.take() {
            pool::give_allocator(self.kind, allocator, stamp);
        }
        self.ring.give_back(stamp);
        self.spills.give_back(stamp);
        self.timed.retire(stamp);
        crate::residency::release_after(std::mem::take(&mut self.kept), stamp);
        self.wait = None;
        self.run = None;
        self.predicate = None;
    }

    /// Keeps `texture`, which the recording's work reads or writes
    /// directly, until the GPU has passed that work.
    fn keep(&mut self, texture: &Arc<crate::texture::HostTexture>) {
        if !self.kept.iter().any(|kept| Arc::ptr_eq(kept, texture)) {
            self.kept.push(Arc::clone(texture));
        }
    }

    /// Gives everything back for good, to be used again once the GPU has
    /// passed `stamp`.
    pub(crate) fn retire(&mut self, stamp: &Stamp) {
        self.reset(stamp);
        for list in self.spare.drain(..) {
            pool::give_list(self.kind, list, stamp);
        }
    }

    /// Where `bytes` at title address `va` are for the GPU's fixed-function
    /// work, counting a write it drops when they are nowhere.
    fn target(va: u64, bytes: u64) -> Option<Target> {
        let resolved = title::title().resolve_opened(va, bytes);
        if resolved.is_none() {
            UNRESOLVED.fetch_add(1, Ordering::Relaxed);
        }
        resolved.map(|resolved| Target {
            buffer: resolved.buffer.clone(),
            offset: resolved.offset,
            gpu: resolved.gpu,
        })
    }

    /// Where `bytes` at title address `va` lie in the PC's memory when they
    /// live on the card, for a write the game's CPU reads back to land there
    /// too ([`title::Title::resolve_beside`]).
    fn beside(va: u64, bytes: u64) -> Option<Target> {
        title::title()
            .resolve_beside(va, bytes)
            .map(|resolved| Target {
                buffer: resolved.buffer.clone(),
                offset: resolved.offset,
                gpu: resolved.gpu,
            })
    }

    /// `Write32BitValueBottomOfPipeX(va, value)`: written once the work
    /// before is done; a console fence's low half signals the fence.
    pub(crate) fn write32(&mut self, va: u64, value: u32) -> bool {
        if !submit::ready() {
            return false;
        }
        if let Some(fence) = Fence::at_value(va) {
            let wide = (fence.value() & !0xFFFF_FFFF) | u64::from(value);
            self.cut(Some(Signal::Value(fence, wide)));
            return true;
        }
        let Some(target) = Self::target(va, 4) else {
            self.cut(Some(Signal::Memory(va, u64::from(value), false)));
            return true;
        };
        let kind = self.kind;
        let Some(list) = self.list() else {
            return false;
        };
        let parameters = [Some(target), Self::beside(va, 4)]
            .into_iter()
            .flatten()
            .map(|target| D3D12_WRITEBUFFERIMMEDIATE_PARAMETER {
                Dest: target.gpu,
                Value: value,
            })
            .collect::<Vec<_>>();
        let modes = [D3D12_WRITEBUFFERIMMEDIATE_MODE_MARKER_OUT; 2];
        barrier::before_write(list, kind);
        unsafe {
            list.WriteBufferImmediate(
                u32::try_from(parameters.len()).unwrap_or(1),
                parameters.as_ptr(),
                Some(modes.as_ptr()),
            );
        };
        barrier::after_write(list);
        if let Some(fence) = gate::address_fence(va) {
            self.cut(Some(Signal::Address(fence, u64::from(value))));
        }
        true
    }

    /// `Write64BitValueBottomOfPipeX(va, value, flags)`: written whole once
    /// the work before is done; a console fence's value signals the fence.
    /// Flags 1 and 2 ask for a timestamp, written as the CPU's clock now.
    pub(crate) fn write64(&mut self, va: u64, value: u64, flags: u32) -> bool {
        if !submit::ready() {
            return false;
        }
        if flags & TIMESTAMP == GPU_TIMESTAMP
            && self.kind != Kind::Copy
            && Fence::at_value(va).is_none()
            && self.write_timestamp(va)
        {
            return true;
        }
        let value = if flags & TIMESTAMP == 0 {
            value
        } else {
            if !STAMPED.swap(true, Ordering::Relaxed) {
                tracing::info!(target: "d3d12", flags, "the game writes the CPU's clock from lists; it is taken at recording");
            }
            let mut now = 0_i64;
            let _ = unsafe { QueryPerformanceCounter(&raw mut now) };
            now.cast_unsigned()
        };
        if let Some(fence) = Fence::at_value(va) {
            self.cut(Some(Signal::Value(fence, value)));
            return true;
        }
        let Some(target) = Self::target(va, 8) else {
            self.cut(Some(Signal::Memory(va, value, true)));
            return true;
        };
        let Some(slice) = self.ring.take(8, 8) else {
            return false;
        };
        unsafe { slice.cpu.cast::<u64>().write_unaligned(value) };
        let kind = self.kind;
        let Some(list) = self.list() else {
            return false;
        };
        barrier::before_write(list, kind);
        for target in [Some(target), Self::beside(va, 8)].into_iter().flatten() {
            unsafe {
                list.CopyBufferRegion(&target.buffer, target.offset, slice.buffer, slice.offset, 8);
            }
        }
        barrier::after_write(list);
        if let Some(fence) = gate::address_fence(va) {
            self.cut(Some(Signal::Address(fence, value)));
        }
        true
    }

    /// Writes the GPU's timestamp at title address `va` once the work
    /// before is done: a timestamp query resolved into the arena holding
    /// `va`, which must be 8-byte aligned as resolves are. Whether it
    /// could.
    fn write_timestamp(&mut self, va: u64) -> bool {
        if !va.is_multiple_of(8) {
            return false;
        }
        let Some((heap, index)) = query::stamp() else {
            return false;
        };
        let Some(target) = Self::target(va, 8) else {
            return false;
        };
        let Some(list) = self.list() else {
            return false;
        };
        unsafe { list.EndQuery(&heap, D3D12_QUERY_TYPE_TIMESTAMP, index) };
        unsafe {
            list.ResolveQueryData(
                &heap,
                D3D12_QUERY_TYPE_TIMESTAMP,
                index,
                1,
                &target.buffer,
                target.offset,
            );
        }
        true
    }

    /// `Wait32BitValueX` and `Wait64BitValueX(va, compare, reference)`:
    /// the recording is cut before the wait. "At least" on a console
    /// fence or any 8-byte address waits on the GPU; anything else holds
    /// the queue on the CPU.
    pub(crate) fn wait(&mut self, va: u64, compare: u32, reference: u64, wide: bool) -> bool {
        if !submit::ready() {
            return false;
        }
        let reference = if wide {
            reference
        } else {
            reference & 0xFFFF_FFFF
        };
        let fence = Fence::at_value(va).filter(|_| wide);
        let wait = match (compare, fence) {
            (compare::ALWAYS, _) => return true,
            (compare::GREATER_EQUAL, Some(fence)) => match fence.host() {
                Some(host) => Wait::Fence(host, reference),
                None => return false,
            },
            (compare::GREATER_EQUAL, None) if wide => match gate::address_fence_for(va, wide) {
                Some(fence) => Wait::Address(fence, reference),
                None => return false,
            },
            _ => {
                if compare == compare::NEVER {
                    tracing::warn!(target: "d3d12", va = format_args!("{va:#x}"), "the game waits for a value that never comes");
                }
                Wait::Gate(Gate {
                    va,
                    compare,
                    reference,
                    wide,
                })
            }
        };
        if self.open.is_some() || self.wait.is_some() {
            self.cut(None);
        }
        self.wait = Some(wait);
        true
    }

    /// Adds the steps that run the parts, batching lists between waits
    /// and signals into `batch`.
    pub(crate) fn steps(&self, steps: &mut Vec<Step>, batch: &mut Vec<Option<ID3D12CommandList>>) {
        for part in &self.parts {
            if let Some(wait) = &part.wait {
                flush(steps, batch);
                steps.push(match wait {
                    Wait::Fence(fence, value) => Step::Wait(Arc::clone(fence), *value),
                    Wait::Address(fence, value) => fence.wait_step(*value),
                    Wait::Gate(gate) => Step::Gate(*gate),
                });
            }
            if let Some(list) = &part.list {
                let list: &ID3D12CommandList = list;
                batch.push(Some(list.clone()));
            }
            if let Some(signal) = &part.signal {
                flush(steps, batch);
                match signal {
                    Signal::Value(fence, value) => steps.push(value_step(*fence, *value)),
                    Signal::Address(fence, value) => {
                        if let Some(step) = fence.signal_step(*value) {
                            steps.push(step);
                        }
                    }
                    &Signal::Memory(va, value, wide) => steps.push(Step::Write { va, value, wide }),
                }
            }
        }
    }
}

/// Ends the batch so far as a step.
pub(crate) fn flush(steps: &mut Vec<Step>, batch: &mut Vec<Option<ID3D12CommandList>>) {
    if !batch.is_empty() {
        steps.push(Step::Execute(std::mem::take(batch)));
    }
}

/// The step that writes console fence `fence`'s value `value` in queue
/// order and signals its PC fence; `fence` is written by the CPU at once
/// when it has no PC fence. A fence in memory living on the card is
/// written where its memory lies in the PC's memory, which the game's CPU
/// reads.
pub(crate) fn value_step(fence: Fence, value: u64) -> Step {
    let previous = fence.ask(value);
    let Some(host) = fence.host() else {
        fence.store(value);
        return Step::Execute(Vec::new());
    };
    let address = fence.value_address();
    let title = title::title();
    Step::Value {
        fence: Some(fence),
        host,
        target: title
            .resolve_beside(address, 8)
            .or_else(|| title.resolve_opened(address, 8))
            .map(|resolved| Target {
                buffer: resolved.buffer.clone(),
                offset: resolved.offset,
                gpu: resolved.gpu,
            }),
        value,
        previous,
    }
}

/// Writes dropped for lack of an arena, parts closed and lists that would
/// not close, since the last count.
pub(crate) fn counts() -> (u64, u64, u64) {
    (
        UNRESOLVED.swap(0, Ordering::Relaxed),
        PARTS.swap(0, Ordering::Relaxed),
        BROKEN.swap(0, Ordering::Relaxed),
    )
}
