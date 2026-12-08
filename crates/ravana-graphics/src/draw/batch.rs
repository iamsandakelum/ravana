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
use std::fmt::Write as _;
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

/// The bytes of a pass's table where runs are on: its jobs, then the words
/// of root arguments its runs' records carry, `crate::draw::runs`.
pub const RUN_JOB_LIST_BYTES: u64 = JOB_LIST_BYTES + (32 << 10);

/// The bytes of a pass's destination where runs are on, room for its runs'
/// longer records.
pub const RUN_DESTINATION_BYTES: u64 = 32 << 10;

/// The bytes of a pass's table: room for its runs' words where runs are on.
pub fn job_list_bytes() -> u64 {
    if super::runs::on() {
        RUN_JOB_LIST_BYTES
    } else {
        JOB_LIST_BYTES
    }
}

/// The bytes of a pass's destination: room for its runs' longer records
/// where runs are on.
pub fn destination_bytes() -> u64 {
    if super::runs::on() {
        RUN_DESTINATION_BYTES
    } else {
        DESTINATION_BYTES
    }
}

/// A job's fourth word for a record of a run: the flag of such a record.
const RUN_RECORD: u32 = 1 << 31;

/// The flag of the first record of a run, which writes the run's count.
const RUN_HEAD: u32 = 1 << 30;

/// The flag of a run's first record whose count runs only up to the last
/// record that asks for any work.
const RUN_TRIM: u32 = 1 << 29;

/// Where a run record's job word gives the words of root arguments ahead
/// of its own; below it, the first of them in the table.
const PREFIX_SHIFT: u32 = 18;

/// The mask of the table's dword at which a run record's words of root
/// arguments start, as its job word holds it.
const PREFIX_FIRST: u32 = (1 << PREFIX_SHIFT) - 1;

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
        let defines = [
            ("WIDEST", widest),
            ("COUNT_BYTE", COUNT_BYTE),
            ("RUN_RECORD", RUN_RECORD),
            ("RUN_HEAD", RUN_HEAD),
            ("RUN_TRIM", RUN_TRIM),
            ("PREFIX_SHIFT", PREFIX_SHIFT),
            ("PREFIX_FIRST", PREFIX_FIRST),
            ("RUN_HEADER_BYTES", crate::draw::runs::RUN_HEADER_BYTES),
        ];
        let mut source = String::new();
        for (name, value) in defines {
            let _ = writeln!(source, "#define {name} {value}u");
        }
        source.push_str(SOURCE);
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

/// A record of a run a pass writes: the words of root arguments ahead of
/// its own, and the bytes from one record of its run to the next.
#[derive(Debug, Clone, Copy)]
pub struct RunRecord<'a> {
    /// The words of root arguments, written ahead of the record's own.
    pub prefix: &'a [u32],
    /// The bytes from one record of the run to the next.
    pub stride: u32,
}

/// The run of records a table holds last: where its count lies, how many
/// records it has, where its next record goes and how far apart they lie.
#[derive(Debug, Clone, Copy)]
struct OpenRecords {
    /// The table's dword holding its count of records.
    count_word: usize,
    /// Its records so far.
    records: u32,
    /// The destination byte of its next record.
    next: u32,
    /// The bytes from one record to the next.
    stride: u32,
}

/// A pass's jobs as the processor fills them, and which record is where.
/// Places are taken one after another in the destination: a record alone
/// takes [`PLACE_BYTES`], its count at its end; a run takes the bytes of
/// its count, then its records one after another, their words of root
/// arguments kept in the table past its jobs.
#[derive(Debug)]
pub struct JobList {
    /// Where the processor writes the table.
    cpu: usize,
    /// The card addresses of the argument copies the pass reads.
    copies: [u64; COPIES],
    /// The executions each job is charged for so far.
    readers: Vec<u32>,
    /// The destination byte of each job's record.
    places: Vec<u32>,
    /// The job of each record alone, by its copy, byte and kind.
    known: HashMap<(usize, u32, u32), u32>,
    /// The destination's first byte no record holds.
    next: u32,
    /// The destination's bytes.
    room: u32,
    /// The table's first dword past its jobs no run's words hold.
    words_next: usize,
    /// The table's dwords.
    words_end: usize,
    /// The run the table holds last, while records may still join it.
    run: Option<OpenRecords>,
}

impl JobList {
    /// A table at processor address `cpu` of [`JOB_LIST_BYTES`] for a pass
    /// reading `copies` into a destination of [`DESTINATION_BYTES`], with
    /// no job yet.
    ///
    /// # Safety
    ///
    /// `cpu` is [`JOB_LIST_BYTES`] of processor-writable memory on 4 bytes,
    /// held until the list reading it has run.
    pub unsafe fn new(cpu: usize, copies: [u64; COPIES]) -> Self {
        unsafe { Self::sized(cpu, copies, (JOB_LIST_BYTES, DESTINATION_BYTES)) }
    }

    /// A table at processor address `cpu` of `bytes`, at least
    /// [`JOB_LIST_BYTES`], for a pass reading `copies` into a destination
    /// of `room` bytes, with no job yet.
    ///
    /// # Safety
    ///
    /// `cpu` is `bytes` of processor-writable memory on 4 bytes, held until
    /// the list reading it has run.
    pub unsafe fn sized(cpu: usize, copies: [u64; COPIES], (bytes, room): (u64, u64)) -> Self {
        unsafe { std::ptr::with_exposed_provenance_mut::<u32>(cpu).write_volatile(0) };
        let jobs_end = usize::try_from(JOB_LIST_BYTES / 4).unwrap_or(usize::MAX);
        Self {
            cpu,
            copies,
            readers: Vec::new(),
            places: Vec::new(),
            known: HashMap::new(),
            next: 0,
            room: u32::try_from(room).unwrap_or(u32::MAX),
            words_next: jobs_end,
            words_end: usize::try_from(bytes / 4).unwrap_or(0).max(jobs_end),
            run: None,
        }
    }

    /// Writes `word` as the table's dword `index`.
    fn write(&self, index: usize, word: u32) {
        let at = std::ptr::with_exposed_provenance_mut::<u32>(self.cpu).wrapping_add(index);
        unsafe { at.write_volatile(word) };
    }

    /// The copy's place among the pass's, the record's words and its byte
    /// there, for the record of `kind` at byte `offset` of the argument copy
    /// at card address `copy`; none when the pass reads no such copy or the
    /// record is not on 4 bytes or reaches past 32 bits.
    fn source(&self, copy: u64, offset: u64, kind: u32) -> Option<(usize, u32, u32)> {
        let source = self.copies.iter().position(|&kept| kept == copy)?;
        let words = words_of(kind)?;
        let offset = u32::try_from(offset)
            .ok()
            .filter(|offset| offset.is_multiple_of(4))?;
        offset.checked_add(words * 4)?;
        Some((source, words, offset))
    }

    /// Adds a job for the record of `kind` at `offset` of the copy at
    /// `source`, `words` long, written at destination byte `place` with the
    /// fourth word `fourth`: its index; none when the table is full.
    fn add(
        &mut self,
        (source, words, offset): (usize, u32, u32),
        kind: u32,
        (place, fourth): (u32, u32),
    ) -> Option<u32> {
        let job = u32::try_from(self.readers.len()).ok()?;
        if job == MOST_JOBS {
            return None;
        }
        let index = usize::try_from(job).ok()?;
        let copy_index = u32::try_from(source).ok()?;
        self.readers.push(1);
        self.places.push(place);
        self.write(4 + 4 * index, first_word(copy_index, kind, words, 1));
        self.write(5 + 4 * index, offset);
        self.write(6 + 4 * index, place);
        self.write(7 + 4 * index, fourth);
        self.write(0, job + 1);
        Some(job)
    }

    /// The byte of the destination an execution of the record of `kind` at
    /// byte `offset` of the argument copy at card address `copy` reads,
    /// its job added or charged once more; none when the pass reads no
    /// such copy, the record is not on 4 bytes or reaches past 32 bits, or
    /// the table or the destination is full. A run the table held last
    /// takes no record after it.
    pub fn slot_of(&mut self, copy: u64, offset: u64, kind: u32) -> Option<u32> {
        let (source, words, offset) = self.source(copy, offset, kind)?;
        let key = (source, offset, kind);
        if let Some(&job) = self.known.get(&key) {
            let index = usize::try_from(job).ok()?;
            let place = *self.places.get(index)?;
            if let Some(readers) = self
                .readers
                .get_mut(index)
                .filter(|readers| **readers < MOST_READERS)
            {
                *readers += 1;
                let copy_index = u32::try_from(source).ok()?;
                let word = first_word(copy_index, kind, words, *readers);
                self.write(4 + 4 * index, word);
                self.run = None;
                return Some(place);
            }
        }
        let place = self.next;
        if place.checked_add(PLACE_BYTES)? > self.room {
            return None;
        }
        let job = self.add((source, words, offset), kind, (place, 0))?;
        self.known.insert(key, job);
        self.next = place + PLACE_BYTES;
        self.run = None;
        Some(place)
    }

    /// Writes `prefix` into the table's words of root arguments, after
    /// `ahead` dwords kept free in front of it: the dword of the first of
    /// them, and of the prefix; none when they do not fit.
    fn keep_words(&mut self, ahead: usize, prefix: &[u32]) -> Option<(usize, usize)> {
        let first = self.words_next;
        let start = first.checked_add(ahead)?;
        let end = start.checked_add(prefix.len())?;
        if end > self.words_end || start > usize::try_from(PREFIX_FIRST).ok()? {
            return None;
        }
        for (at, &word) in (start..).zip(prefix) {
            self.write(at, word);
        }
        self.words_next = end;
        Some((first, start))
    }

    /// The fourth word of a run record whose words of root arguments start
    /// at the table's dword `start`, `length` of them, with `flags`.
    fn run_word(start: usize, length: usize, flags: u32) -> Option<u32> {
        let start = u32::try_from(start)
            .ok()
            .filter(|&start| start <= PREFIX_FIRST)?;
        let length = u32::try_from(length).ok().filter(|&length| length < 256)?;
        Some(RUN_RECORD | flags | length << PREFIX_SHIFT | start)
    }

    /// Begins a run with the record of `kind` at byte `offset` of the copy
    /// at card address `copy`, written as `record` says, its count counting
    /// only up to the last record asking for any work when `trim`: the
    /// destination byte of the record, the run's count lying
    /// [`crate::draw::runs::RUN_HEADER_BYTES`] before it, and how many records
    /// of its stride the destination holds from it; none when the pass
    /// reads no such copy, the record is refused, or the table or the
    /// destination is full.
    pub fn run_head(
        &mut self,
        (copy, offset, kind): (u64, u64, u32),
        record: RunRecord<'_>,
        trim: bool,
    ) -> Option<(u32, u32)> {
        let found = self.source(copy, offset, kind)?;
        let header = crate::draw::runs::RUN_HEADER_BYTES;
        let place = self.next.next_multiple_of(8).checked_add(header)?;
        let fits = self.room.checked_sub(place)? / record.stride.max(1);
        if fits == 0 || self.readers.len() >= usize::try_from(MOST_JOBS).ok()? {
            return None;
        }
        let saved = self.words_next;
        let (count_word, start) = self.keep_words(1, record.prefix)?;
        let flags = RUN_HEAD | if trim { RUN_TRIM } else { 0 };
        let Some(fourth) = Self::run_word(start, record.prefix.len(), flags) else {
            self.words_next = saved;
            return None;
        };
        self.write(count_word, 1);
        self.add(found, kind, (place, fourth))?;
        self.next = place + record.stride;
        self.run = Some(OpenRecords {
            count_word,
            records: 1,
            next: self.next,
            stride: record.stride,
        });
        Some((place, fits))
    }

    /// Adds the record of `kind` at byte `offset` of the copy at card
    /// address `copy`, written as `record` says, to the run the table
    /// holds last: its destination byte; none when no run is open, the
    /// record's stride is another, or the pass reads no such copy, refuses
    /// the record, or the table or the destination is full.
    pub fn run_member(
        &mut self,
        (copy, offset, kind): (u64, u64, u32),
        record: RunRecord<'_>,
    ) -> Option<u32> {
        let mut run = self.run?;
        if run.stride != record.stride || run.next != self.next {
            return None;
        }
        let found = self.source(copy, offset, kind)?;
        if run.next.checked_add(record.stride)? > self.room
            || self.readers.len() >= usize::try_from(MOST_JOBS).ok()?
        {
            return None;
        }
        let saved = self.words_next;
        let (_, start) = self.keep_words(0, record.prefix)?;
        let Some(fourth) = Self::run_word(start, record.prefix.len(), 0) else {
            self.words_next = saved;
            return None;
        };
        let place = run.next;
        self.add(found, kind, (place, fourth))?;
        run.records += 1;
        run.next = place + record.stride;
        self.write(run.count_word, run.records);
        self.next = run.next;
        self.run = Some(run);
        Some(place)
    }

    /// Takes no more records into the run the table holds last.
    pub fn end_run(&mut self) {
        self.run = None;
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
