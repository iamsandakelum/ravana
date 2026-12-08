//! The indirect argument clamp of many executions in one pass, spec 06
//! 3.10.2: the title's indirect executions of one record with no count,
//! nearly all of them, are clamped together. A pass is recorded at the
//! first of them and reads a table of jobs in the list's scratch, which
//! the processor goes on filling as the next ones are recorded, so the
//! pass is as wide as the table and threads past its count do nothing.
//! Each job names a record in one of the four argument copies the pass
//! reads, its kind and how many executions read it, and its place in the
//! destination, where those executions read it clamped. A record two
//! executions ask for is clamped once and charged to the list's budget
//! for both, 31 times at most, past which it takes a job of its own. A
//! dispatch whose program takes the word of a folded dispatch is a job of
//! its own kind, folded past the widest the card runs and written with its
//! word first. Each place ends in a count, 1 when its record runs anything
//! and 0 when it runs nothing, which an execution reads unless
//! `RAVANA_CLAMP_EMPTY=0`, so the card skips an empty one rather than
//! running it empty: the count comes from the record written, so a record
//! with any work always runs. `RAVANA_CLAMP_TOGETHER=0` clamps each
//! execution alone.

use std::collections::HashMap;
use std::mem::ManuallyDrop;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use ravana_core::switches::{Flag, Rule};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMPUTE_PIPELINE_STATE_DESC, D3D12_RESOURCE_STATE_INDIRECT_ARGUMENT,
    D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATES, D3D12_SHADER_BYTECODE,
    ID3D12Device, ID3D12GraphicsCommandList, ID3D12PipelineState, ID3D12Resource,
    ID3D12RootSignature,
};

use super::clamp::{all_written, moved, widest};
use super::{fold, indirect};
use crate::host::Host;

/// The pass's program.
const SOURCE: &str = include_str!("batch.hlsl");

/// The jobs one pass takes.
pub const MOST_JOBS: u32 = 256;

/// The bytes of a pass's table: the count and 12 bytes of nothing, then
/// 16 bytes a job.
pub const JOB_LIST_BYTES: u64 = 16 + 16 * MOST_JOBS as u64;

/// The bytes of a clamped record's place in the destination.
pub const PLACE_BYTES: u32 = 32;

/// The byte of a place holding its count: 1 when the record clamped there
/// runs anything, else 0, past the longest record of five words.
pub const COUNT_BYTE: u32 = PLACE_BYTES - 4;

/// The bytes of the destination: a place a job.
pub const DESTINATION_BYTES: u64 = PLACE_BYTES as u64 * MOST_JOBS as u64;

/// The argument copies one pass reads.
pub const COPIES: usize = 4;

/// The most executions one job is charged for: the largest record's
/// cost, 2^26, as many times as still fits 32 bits.
pub const MOST_READERS: u32 = 31;

/// The records the pass groups take.
const GROUP: u32 = 64;

/// Whether a pass that could not be made was said.
static UNMADE_SAID: AtomicBool = AtomicBool::new(false);

/// Whether executions are clamped together: `RAVANA_CLAMP_TOGETHER`, on
/// unless 0.
pub static TOGETHER: Flag = Flag::new("RAVANA_CLAMP_TOGETHER", Rule::OnUnlessZero);

/// Whether a pass stays open past dispatches until the title waits, a
/// barrier or a pipeline sync, or executes an indirect draw:
/// `RAVANA_CLAMP_PAST_DISPATCHES`, on unless 0. What a dispatch writes is
/// not there for a later command without such a wait, and dispatches the
/// title runs side by side are not held apart by passes of ours.
pub static PAST_DISPATCHES: Flag = Flag::new("RAVANA_CLAMP_PAST_DISPATCHES", Rule::OnUnlessZero);

/// Whether a pass closes on every call of the title that records, as it did
/// before it closed on the title's copies and clears alone:
/// `RAVANA_CLAMP_PASS_CALLS`, only if 1.
pub static ON_CALLS: Flag = Flag::new("RAVANA_CLAMP_PASS_CALLS", Rule::OnlyIfOne);

/// Whether an execution reading its record from a pass's place reads its
/// count there too, so one whose record runs nothing is skipped:
/// `RAVANA_CLAMP_EMPTY`, on unless 0.
pub static EMPTY: Flag = Flag::new("RAVANA_CLAMP_EMPTY", Rule::OnUnlessZero);

/// The pass's pipeline and root signature.
#[derive(Debug)]
pub struct BatchClamp {
    /// The root signature the program declares.
    root: ID3D12RootSignature,
    /// The pipeline.
    pipeline: ID3D12PipelineState,
}

impl BatchClamp {
    /// The pass made on `device` for a card whose dispatches reach
    /// `widest` groups along X.
    ///
    /// # Errors
    ///
    /// Returns the compiler's or the device's refusal.
    pub fn new(device: &ID3D12Device, widest: u32) -> Result<Self, String> {
        let source =
            format!("#define WIDEST {widest}u\n#define COUNT_BYTE {COUNT_BYTE}u\n{SOURCE}");
        let code = ravana_d3d::compile_hlsl(&source, "main", "cs_5_1")
            .map_err(|error| error.to_string())?;
        let root: ID3D12RootSignature =
            unsafe { device.CreateRootSignature(0, &code) }.map_err(|error| error.message())?;
        let description = D3D12_COMPUTE_PIPELINE_STATE_DESC {
            pRootSignature: ManuallyDrop::new(Some(root.clone())),
            CS: D3D12_SHADER_BYTECODE {
                pShaderBytecode: code.as_ptr().cast(),
                BytecodeLength: code.len(),
            },
            ..Default::default()
        };
        let made = unsafe { device.CreateComputePipelineState(&raw const description) };
        drop(ManuallyDrop::into_inner(description.pRootSignature));
        let pipeline = made.map_err(|error| error.message())?;
        Ok(Self { root, pipeline })
    }
}

/// The run's pass, made the first time on `host`'s device; none, said
/// once, when it cannot be.
pub fn shared(host: &Host) -> Option<&'static BatchClamp> {
    static PASS: OnceLock<Option<BatchClamp>> = OnceLock::new();
    PASS.get_or_init(|| {
        BatchClamp::new(host.device(), widest(host))
            .inspect_err(|error| {
                if !UNMADE_SAID.swap(true, Ordering::Relaxed) {
                    tracing::warn!(target: "d3d12", %error, "the pass that clamps indirect executions together cannot be made: each is clamped alone");
                }
            })
            .ok()
    })
    .as_ref()
}

/// The words of a record of `kind` an execution reads, a folded dispatch's
/// as a dispatch's; none for a kind not run.
pub fn words_of(kind: u32) -> Option<u32> {
    let read = if kind == fold::FOLDED {
        indirect::DISPATCH
    } else {
        kind
    };
    indirect::least_stride(read).map(|bytes| bytes / 4)
}

/// A job's first word: its copy, the record's kind and words, and the
/// executions charged for it.
const fn first_word(copy: u32, kind: u32, words: u32, readers: u32) -> u32 {
    copy | kind << 4 | words << 8 | readers << 16
}

/// A pass's jobs as the processor fills them, and which record is where.
#[derive(Debug)]
pub struct JobList {
    /// Where the processor writes the table.
    cpu: usize,
    /// The card addresses of the argument copies the pass reads.
    copies: [u64; COPIES],
    /// The executions each job is charged for so far.
    readers: Vec<u32>,
    /// The job of each record, by its copy, byte and kind.
    known: HashMap<(usize, u32, u32), u32>,
}

impl JobList {
    /// A table at processor address `cpu` for a pass reading `copies`,
    /// with no job yet.
    ///
    /// # Safety
    ///
    /// `cpu` is [`JOB_LIST_BYTES`] of processor-writable memory on 4 bytes,
    /// held until the list reading it has run.
    pub unsafe fn new(cpu: usize, copies: [u64; COPIES]) -> Self {
        unsafe { std::ptr::with_exposed_provenance_mut::<u32>(cpu).write_volatile(0) };
        Self {
            cpu,
            copies,
            readers: Vec::new(),
            known: HashMap::new(),
        }
    }

    /// Writes `word` as the table's dword `index`.
    fn write(&self, index: usize, word: u32) {
        let at = std::ptr::with_exposed_provenance_mut::<u32>(self.cpu).wrapping_add(index);
        unsafe { at.write_volatile(word) };
    }

    /// The byte of the destination an execution of the record of `kind` at
    /// byte `offset` of the argument copy at card address `copy` reads,
    /// its job added or charged once more; none when the pass reads no
    /// such copy, the record is not on 4 bytes or reaches past 32 bits, or
    /// the table is full.
    pub fn slot_of(&mut self, copy: u64, offset: u64, kind: u32) -> Option<u32> {
        let source = self.copies.iter().position(|&kept| kept == copy)?;
        let words = words_of(kind)?;
        let offset = u32::try_from(offset)
            .ok()
            .filter(|offset| offset.is_multiple_of(4))?;
        offset.checked_add(words * 4)?;
        let copy_index = u32::try_from(source).ok()?;
        let key = (source, offset, kind);
        if let Some(&job) = self.known.get(&key) {
            let index = usize::try_from(job).ok()?;
            if let Some(readers) = self
                .readers
                .get_mut(index)
                .filter(|readers| **readers < MOST_READERS)
            {
                *readers += 1;
                let word = first_word(copy_index, kind, words, *readers);
                self.write(4 + 4 * index, word);
                return Some(job * PLACE_BYTES);
            }
        }
        let job = u32::try_from(self.readers.len()).ok()?;
        if job == MOST_JOBS {
            return None;
        }
        let index = usize::try_from(job).ok()?;
        self.readers.push(1);
        self.known.insert(key, job);
        self.write(4 + 4 * index, first_word(copy_index, kind, words, 1));
        self.write(5 + 4 * index, offset);
        self.write(6 + 4 * index, job * PLACE_BYTES);
        self.write(7 + 4 * index, 0);
        self.write(0, job + 1);
        Some(job * PLACE_BYTES)
    }
}

/// Records on `list` the pass of `clamp` over the table at card address
/// `table` into `destination`, in state `before` and left readable as
/// arguments, reading the argument copies at `copies` and charging the
/// budget at card address `budget`: after every unordered access before
/// it, the title's writes of the arguments among them.
pub fn record(
    list: &ID3D12GraphicsCommandList,
    clamp: &BatchClamp,
    (destination, before): (&ID3D12Resource, D3D12_RESOURCE_STATES),
    (copies, table, budget): ([u64; COPIES], u64, u64),
) {
    let place = unsafe { destination.GetGPUVirtualAddress() };
    unsafe {
        list.ResourceBarrier(&[
            all_written(),
            moved(destination, before, D3D12_RESOURCE_STATE_UNORDERED_ACCESS),
        ]);
    }
    unsafe { list.SetComputeRootSignature(&clamp.root) };
    unsafe { list.SetPipelineState(&clamp.pipeline) };
    for (parameter, copy) in (0..).zip(copies) {
        unsafe { list.SetComputeRootShaderResourceView(parameter, copy) };
    }
    let after = u32::try_from(COPIES).unwrap_or(4);
    unsafe { list.SetComputeRootShaderResourceView(after, table) };
    unsafe { list.SetComputeRootUnorderedAccessView(after + 1, place) };
    unsafe { list.SetComputeRootUnorderedAccessView(after + 2, budget) };
    unsafe { list.Dispatch(MOST_JOBS.div_ceil(GROUP), 1, 1) };
    unsafe {
        list.ResourceBarrier(&[moved(
            destination,
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
            D3D12_RESOURCE_STATE_INDIRECT_ARGUMENT,
        )]);
    }
}

/// Records on `list`, of `host`'s device, a quiet pass of `clamp` over the
/// table at card address `table`, writing its places at `place`, a region
/// of its own no execution before it read, reading the argument copies at
/// `copies` and charging the budget at `budget`: with no state moved, and
/// one enhanced barrier after it, from compute's writes to the argument
/// fetches, as the places stay in the common state; what may have written
/// the records it reads was waited for before it.
pub fn record_quiet(
    host: &Host,
    list: &ID3D12GraphicsCommandList,
    clamp: &BatchClamp,
    place: u64,
    (copies, table, budget): ([u64; COPIES], u64, u64),
) {
    unsafe { list.SetComputeRootSignature(&clamp.root) };
    unsafe { list.SetPipelineState(&clamp.pipeline) };
    for (parameter, copy) in (0..).zip(copies) {
        unsafe { list.SetComputeRootShaderResourceView(parameter, copy) };
    }
    let after = u32::try_from(COPIES).unwrap_or(4);
    unsafe { list.SetComputeRootShaderResourceView(after, table) };
    unsafe { list.SetComputeRootUnorderedAccessView(after + 1, place) };
    unsafe { list.SetComputeRootUnorderedAccessView(after + 2, budget) };
    unsafe { list.Dispatch(MOST_JOBS.div_ceil(GROUP), 1, 1) };
    crate::list::barrier::arguments_after_clamps(host.device(), list);
}

#[cfg(test)]
mod tests;
