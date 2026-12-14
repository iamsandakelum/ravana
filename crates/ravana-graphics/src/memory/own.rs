//! A send's own memory, spec 01 3.8 step 13 as the spec sends: what a send
//! takes to card sides is taken out of their PC sides when the send is
//! made, into upload memory of the send's own, and the card copies it
//! from there when it comes to the send, so a card side gets the bytes of
//! that moment however its PC side is written after. The memory comes in
//! pieces of at most 32 MiB, the most the kept heaps cut, so however much
//! a send takes it makes no memory in the kernel while the heaps have
//! room, and nothing lies across two pieces. Each piece is the best fit
//! of those given back, else made of at least 8 MiB and a power of two; at
//! most `RAVANA_UPLOAD_SPARE_MB` MiB of them are kept, 768 unless set, 128
//! with 16 GiB of memory or less, and no sweep lets them go. A run longer
//! than 256 bytes, or off the dword lines, lies at a 32-byte step and is
//! copied on the card a run at a time, one longer than a piece cut at the
//! pieces; shorter ones go as pairs of offset and word, a block of them
//! for each task of 4,096 runs, which one dispatch a block stores. The
//! bytes are taken on the wide helpers, the runs in tasks of 128 KiB and
//! the pairs 4,096 runs a task, through the guarded copy: a side whose PC
//! side cannot be read is copied from it as the card runs the send, as
//! every side is with `RAVANA_SEND_OWN=0`.

use std::cmp::Reverse;
use std::mem::ManuallyDrop;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Once, OnceLock, PoisonError};
use std::time::Instant;

use ravana_core::switches::{Flag, Number, Rule};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMPUTE_PIPELINE_STATE_DESC, D3D12_SHADER_BYTECODE, ID3D12Device, ID3D12PipelineState,
    ID3D12RootSignature,
};

use super::card::Ranges;
use super::factory::{self, Buffer, Kind};
use crate::host::Host;
use crate::list::host::HostList;

/// Whether sends take their bytes into memory of their own:
/// `RAVANA_SEND_OWN`, on unless 0.
static SEND_OWN: Flag = Flag::new("RAVANA_SEND_OWN", Rule::OnUnlessZero);

/// The longest run that goes as pairs, in bytes.
const SHORT: usize = 256;

/// The step runs lie at in the memory.
const RUN_STEP: u64 = 32;

/// The step a card side's pairs begin at.
const PAIRS_STEP: u64 = 16;

/// The bytes of one pair: the word's offset and the word.
const PAIR: u64 = 8;

/// The least send memory made: 8 MiB.
const LEAST: u64 = 8 << 20;

/// The most send memory kept for later sends in MiB:
/// `RAVANA_UPLOAD_SPARE_MB`, the PC's memory tier's unless set.
static SPARE_MB: Number = Number::new("RAVANA_UPLOAD_SPARE_MB");

/// The most send memory kept for later sends on a PC of `tier`, `asked`
/// MiB when set: 768 MiB, or 128 MiB with 16 GiB of memory or less.
fn kept_for(tier: ravana_sys::memory::Tier, asked: Option<i64>) -> u64 {
    asked
        .and_then(|mib| u64::try_from(mib).ok())
        .unwrap_or(ravana_sys::memory::Tiered::of(tier).upload_spare.0)
        .saturating_mul(1 << 20)
}

/// What of `spare`, pieces of the bytes `size` tells, goes for the rest to
/// hold `most` bytes at most, the largest first; `spare` is left sorted,
/// the largest first.
fn over<T>(spare: &mut Vec<T>, size: impl Fn(&T) -> u64, most: u64) -> Vec<T> {
    spare.sort_by_key(|kept| Reverse(size(kept)));
    let mut total: u64 = spare.iter().map(&size).sum();
    let mut gone = Vec::new();
    while total > most && !spare.is_empty() {
        let largest = spare.remove(0);
        total -= size(&largest);
        gone.push(largest);
    }
    gone
}

/// The most bytes of one piece of a send's memory: the most the kept heaps
/// cut, 32 MiB.
const PIECE: u64 = super::heaps::MOST;

/// The bytes of runs one task takes: 128 KiB.
const TASK: usize = 128 << 10;

/// The bytes of runs from which they are taken on the helpers when there
/// are no pairs: 256 KiB.
const WIDE_FROM: u64 = 256 << 10;

/// The short runs one task turns into pairs.
const RUNS_A_TASK: usize = 4096;

/// The threads of a group of the pairs' program.
const GROUP: u32 = 64;

/// The most pairs one dispatch stores: 65,535 groups.
const MOST_PAIRS: u32 = GROUP * 65_535;

/// The copy-dest state, a card side's after a send copied to it.
pub const COPY_DEST: u32 = 0x400;

/// The unordered-access state, a card side's after the pairs' program
/// stored to it.
pub const UNORDERED_ACCESS: u32 = 0x8;

/// Send memory given back, kept for later sends.
static SPARE: Mutex<Vec<Buffer>> = Mutex::new(Vec::new());

/// Since the meter last spoke: bytes of runs taken, the runs, the words
/// sent as pairs, and microseconds of taking them out of the PC sides.
static TAKEN: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// Whether the sends' line was given to the meter.
static SPEAKING: AtomicBool = AtomicBool::new(false);

/// The pairs' program: each thread stores one word of the pairs from byte
/// `first` of the memory into the card side at the word's offset.
const PAIRS: &str = include_str!("own.hlsl");

/// The pairs' program's root signature and pipeline.
type Program = (ID3D12RootSignature, ID3D12PipelineState);

/// The pairs' program on `device`, made the first time; none, said once,
/// where it cannot be made, when every run is copied.
fn program(device: &ID3D12Device) -> Option<&'static Program> {
    static PROGRAM: OnceLock<Option<Program>> = OnceLock::new();
    PROGRAM
        .get_or_init(|| {
            let made = build(device);
            if let Err(error) = &made {
                tracing::warn!(target: "d3d12", %error, "the program storing a send's short runs cannot be made: every run is copied");
            }
            made.ok()
        })
        .as_ref()
}

/// Makes the pairs' program on `host`'s device on a thread of its own,
/// once, as the host is made, so its compile costs no send; nothing with
/// `RAVANA_SEND_OWN=0`.
pub fn prepare(host: &'static Host) {
    static STARTED: Once = Once::new();
    if !SEND_OWN.on() {
        return;
    }
    STARTED.call_once(|| {
        let spawned = std::thread::Builder::new()
            .name("ravana-sends".into())
            .spawn(move || {
                program(host.device());
            });
        if let Err(error) = spawned {
            tracing::warn!(target: "d3d12", %error, "no thread to make the program storing a send's short runs ahead");
        }
    });
}

/// Builds the pairs' program on `device`.
fn build(device: &ID3D12Device) -> Result<Program, String> {
    let code = crate::helpers::code(PAIRS, "main", "cs_5_1").map_err(|error| error.to_string())?;
    let root: ID3D12RootSignature =
        unsafe { device.CreateRootSignature(0, &code) }.map_err(|error| error.message())?;
    let mut description = D3D12_COMPUTE_PIPELINE_STATE_DESC {
        pRootSignature: ManuallyDrop::new(Some(root.clone())),
        CS: D3D12_SHADER_BYTECODE {
            pShaderBytecode: code.as_ptr().cast(),
            BytecodeLength: code.len(),
        },
        ..Default::default()
    };
    let made = unsafe { device.CreateComputePipelineState(&raw const description) };
    drop(ManuallyDrop::into_inner(std::mem::take(
        &mut description.pRootSignature,
    )));
    let pipeline: ID3D12PipelineState = made.map_err(|error| error.message())?;
    crate::removal::name(&pipeline, || {
        "the program storing a send's short runs".to_owned()
    });
    Ok((root, pipeline))
}

/// Whether sends take short runs as pairs of offset and word, in memory
/// of their own: `RAVANA_SEND_OWN`, on unless 0.
pub fn pairs_on() -> bool {
    SEND_OWN.on()
}

/// Whether a run of `length` bytes at offset `at` of a copy goes as pairs:
/// 256 bytes or less, on the dword lines.
pub const fn short(at: u64, length: u64) -> bool {
    length <= SHORT as u64 && at.is_multiple_of(4) && length.is_multiple_of(4)
}

/// Where one card side's bytes lie in a send's memory, by places counted
/// across its pieces, each 32 MiB but the last; nothing lies across two
/// pieces.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Placed {
    /// Its runs copied: offset in the copy, place in the memory, bytes.
    pub runs: Vec<(u64, u64, u64)>,
    /// Its pairs, a block for each task of short runs: where the block
    /// begins in the memory, and how many pairs it holds.
    pub pairs: Vec<(u64, u32)>,
}

/// Where `length` bytes, at most a piece, go at `end` of a send's memory
/// or after it: there, or at the start of the next piece when they would
/// reach into it.
pub const fn fit(end: u64, length: u64) -> u64 {
    let left = PIECE - end % PIECE;
    if length > left { end + left } else { end }
}

/// Lays out what each card side of `sending` takes in a send's memory, the
/// short runs as pairs when `pairs`, else copied: runs at 32-byte steps,
/// one longer than a piece cut at the pieces, then the side's pairs at a
/// 16-byte step, a block for each task of 4,096 short runs, a run or block
/// that would reach into the next piece beginning it. Each side's places,
/// and the bytes of memory they take.
pub fn lay_out<'a>(
    sending: impl IntoIterator<Item = &'a [(u64, u64)]>,
    pairs: bool,
) -> (Vec<Placed>, u64) {
    let mut end = 0;
    let placed = sending
        .into_iter()
        .map(|runs| {
            let mut side = Placed::default();
            let mut words = Vec::new();
            for &(from, to) in runs {
                if pairs && short(from, to - from) {
                    words.push((to - from) / 4);
                    continue;
                }
                let mut at = from;
                while at < to {
                    let length = (to - at).min(PIECE);
                    end = fit(end, length);
                    side.runs.push((at, end, length));
                    end += length.next_multiple_of(RUN_STEP);
                    at += length;
                }
            }
            for task in words.chunks(RUNS_A_TASK) {
                let count: u64 = task.iter().sum();
                end = fit(end, count * PAIR);
                side.pairs
                    .push((end, u32::try_from(count).unwrap_or(u32::MAX)));
                end += (count * PAIR).next_multiple_of(PAIRS_STEP);
            }
            side
        })
        .collect();
    (placed, end)
}

/// The processor's address of place `at` of a send's memory whose pieces
/// are mapped at `pieces`; 0 past them, which the guarded copy refuses.
fn address(pieces: &[usize], at: u64) -> usize {
    let (Ok(piece), Ok(within)) = (usize::try_from(at / PIECE), usize::try_from(at % PIECE)) else {
        return 0;
    };
    pieces.get(piece).map_or(0, |&mapped| mapped + within)
}

/// A part of a run to take: the card side it is for, where it is read and
/// where written, and its bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Part {
    /// The card side's place in the send.
    pub side: usize,
    /// Where it is read, in its PC side.
    pub from: usize,
    /// Where it is written, in the memory.
    pub to: usize,
    /// Its bytes.
    pub bytes: usize,
}

/// Cuts `runs` into parts of at most 128 KiB, each a task of its own,
/// and puts shorter runs together in tasks of at most 128 KiB, in order:
/// the parts, and each task's parts as a range of them.
pub fn cut(runs: &[Part]) -> (Vec<Part>, Vec<Range<usize>>) {
    let mut parts = Vec::with_capacity(runs.len());
    let mut tasks = Vec::new();
    let (mut first, mut bytes) = (0, 0);
    for &run in runs {
        let mut left = run;
        while left.bytes > TASK {
            if bytes > 0 {
                tasks.push(first..parts.len());
                (first, bytes) = (parts.len(), 0);
            }
            parts.push(Part {
                bytes: TASK,
                ..left
            });
            tasks.push(first..parts.len());
            first = parts.len();
            left = Part {
                from: left.from + TASK,
                to: left.to + TASK,
                bytes: left.bytes - TASK,
                ..left
            };
        }
        if left.bytes == 0 {
            continue;
        }
        if bytes > 0 && bytes + left.bytes > TASK {
            tasks.push(first..parts.len());
            (first, bytes) = (parts.len(), 0);
        }
        parts.push(left);
        bytes += left.bytes;
    }
    if first < parts.len() {
        tasks.push(first..parts.len());
    }
    (parts, tasks)
}

/// Short runs one task turns into pairs: the card side they are for,
/// where its PC side is, the runs, and where their pairs go.
#[derive(Debug)]
struct Words {
    /// The card side's place in the send.
    side: usize,
    /// Where its PC side is.
    pc: usize,
    /// The runs, as offsets of the copy.
    runs: Vec<(u64, u64)>,
    /// Where their pairs go, in the memory.
    to: usize,
}

/// Taking a send's bytes, task by task: the tasks of pairs first, then
/// those of parts of runs.
#[derive(Debug)]
struct Taking {
    /// The parts of runs.
    parts: Vec<Part>,
    /// Each task's parts, as a range of `parts`.
    tasks: Vec<Range<usize>>,
    /// The tasks of pairs.
    words: Vec<Words>,
    /// Per card side, whether a read of its PC side failed.
    failed: Vec<AtomicBool>,
}

impl Taking {
    /// The tasks there are.
    fn count(&self) -> usize {
        self.words.len() + self.tasks.len()
    }

    /// Does task `index`.
    fn run(&self, index: usize) {
        if let Some(words) = self.words.get(index) {
            self.pairs(words);
            return;
        }
        let Some(task) = self.tasks.get(index - self.words.len()) else {
            return;
        };
        for part in self.parts.get(task.clone()).unwrap_or_default() {
            if !ravana_sys::safe::copy(part.to, part.from, part.bytes) {
                self.fail(part.side);
            }
        }
    }

    /// Writes the pairs of `words`: each word's offset in its copy and the
    /// word, read from the PC side.
    fn pairs(&self, words: &Words) {
        let mut held = [0_u8; SHORT];
        let mut to = words.to;
        for &(from, end) in &words.runs {
            let (Ok(offset), Ok(bytes)) = (usize::try_from(from), usize::try_from(end - from))
            else {
                self.fail(words.side);
                return;
            };
            let Some(read) = held.get_mut(..bytes) else {
                self.fail(words.side);
                return;
            };
            if !ravana_sys::safe::read(words.pc + offset, read) {
                self.fail(words.side);
                return;
            }
            for (at, word) in (from..).step_by(4).zip(read.as_chunks::<4>().0) {
                let pair = [
                    u32::try_from(at).unwrap_or(u32::MAX),
                    u32::from_le_bytes(*word),
                ];
                let place = std::ptr::with_exposed_provenance_mut::<[u32; 2]>(to);
                unsafe { place.write_unaligned(pair) };
                to += 8;
            }
        }
    }

    /// Notes that a read of the PC side of card side `side` failed.
    fn fail(&self, side: usize) {
        if let Some(failed) = self.failed.get(side) {
            failed.store(true, Ordering::Relaxed);
        }
    }
}

/// What a send's bytes are taken into, with where each card side's lie.
#[derive(Debug)]
pub struct Own {
    /// The send's memory, its pieces in order.
    pieces: Vec<Buffer>,
    /// Where each card side's bytes lie.
    placed: Vec<Placed>,
    /// Per card side, whether its PC side could not be read.
    failed: Vec<bool>,
    /// The pairs' program, when short runs go as pairs.
    program: Option<&'static Program>,
}

/// Takes what each copy of `sending` sends to its card side out of its PC
/// side now, into send memory of its own on `host`; none, nothing taken,
/// with `RAVANA_SEND_OWN=0`, when there is nothing or no memory can be
/// had.
pub fn take(host: &Host, sending: &[Ranges]) -> Option<Own> {
    if !SEND_OWN.on() {
        return None;
    }
    if !SPEAKING.swap(true, Ordering::Relaxed) {
        crate::output::meter::add_speaker(speak);
    }
    let began = Instant::now();
    let program = program(host.device());
    let (placed, size) = lay_out(
        sending.iter().map(|(_, runs)| runs.as_slice()),
        program.is_some(),
    );
    if size == 0 {
        return None;
    }
    let pieces = pieces(host, size)?;
    let mapped: Vec<usize> = pieces.iter().map(|piece| piece.cpu).collect();
    let taking = tasks(sending, &placed, &mapped);
    let bytes: usize = taking.parts.iter().map(|part| part.bytes).sum();
    let wide = taking.count() > 1 && (!taking.words.is_empty() || bytes as u64 >= WIDE_FROM);
    let taking = Arc::new(taking);
    if wide {
        let shared = Arc::clone(&taking);
        super::wide::each(taking.count(), move |index| shared.run(index));
    } else {
        (0..taking.count()).for_each(|index| taking.run(index));
    }
    let failed = taking
        .failed
        .iter()
        .map(|failed| failed.load(Ordering::Relaxed))
        .collect();
    let words: u64 = placed
        .iter()
        .flat_map(|side| &side.pairs)
        .map(|&(_, count)| u64::from(count))
        .sum();
    let runs: usize = placed.iter().map(|side| side.runs.len()).sum();
    TAKEN[0].fetch_add(bytes as u64, Ordering::Relaxed);
    TAKEN[1].fetch_add(runs as u64, Ordering::Relaxed);
    TAKEN[2].fetch_add(words, Ordering::Relaxed);
    TAKEN[3].fetch_add(
        u64::try_from(began.elapsed().as_micros()).unwrap_or(u64::MAX),
        Ordering::Relaxed,
    );
    Some(Own {
        pieces,
        placed,
        failed,
        program,
    })
}

/// The tasks that take the bytes of `sending`, laid out as `placed`, into
/// the memory whose pieces are mapped at `memory`; a side whose PC side
/// has no mapping is failed at once.
fn tasks(sending: &[Ranges], placed: &[Placed], memory: &[usize]) -> Taking {
    let failed = sending
        .iter()
        .map(|(copy, _)| AtomicBool::new(copy.buffer().cpu == 0))
        .collect();
    let mut runs = Vec::new();
    let mut words = Vec::new();
    for (side, ((copy, taken), place)) in sending.iter().zip(placed).enumerate() {
        let pc = copy.buffer().cpu;
        if pc == 0 {
            continue;
        }
        for &(offset, at, bytes) in &place.runs {
            let (Ok(offset), Ok(bytes)) = (usize::try_from(offset), usize::try_from(bytes)) else {
                continue;
            };
            runs.push(Part {
                side,
                from: pc + offset,
                to: address(memory, at),
                bytes,
            });
        }
        if place.pairs.is_empty() {
            continue;
        }
        let short: Vec<(u64, u64)> = taken
            .iter()
            .copied()
            .filter(|&(from, to)| short(from, to - from))
            .collect();
        for (chunk, &(at, _)) in short.chunks(RUNS_A_TASK).zip(&place.pairs) {
            words.push(Words {
                side,
                pc,
                runs: chunk.to_vec(),
                to: address(memory, at),
            });
        }
    }
    let (parts, tasks) = cut(&runs);
    Taking {
        parts,
        tasks,
        words,
        failed,
    }
}

impl Own {
    /// Records on `list` what brings the card sides of `sending` the bytes
    /// taken: a copy from the memory's piece for each run, then, for the
    /// sides with pairs, the pairs' program a block at a time, a side
    /// copied to first moved to unordered access; a side whose PC side
    /// could not be read is copied from it as the list runs. The list holds
    /// the pieces until it is reset, when they are kept for later sends.
    /// The state each side of `sending` is left in, in its order: copy
    /// dest, unordered access, or 0 for one the list did not touch.
    pub fn record(self, list: &mut HostList, sending: &[Ranges]) -> Vec<u32> {
        let mut stored = Vec::new();
        let mut states = Vec::with_capacity(sending.len());
        for (((copy, runs), placed), &failed) in sending.iter().zip(&self.placed).zip(&self.failed)
        {
            let Some(card) = copy.card() else {
                states.push(0);
                continue;
            };
            if failed {
                super::card::from_pc_side(list, copy, runs);
                states.push(if runs.is_empty() { 0 } else { COPY_DEST });
                continue;
            }
            for &(offset, at, bytes) in &placed.runs {
                let Some(piece) = self.piece(at) else {
                    continue;
                };
                unsafe {
                    list.list().CopyBufferRegion(
                        &card.card.resource,
                        offset,
                        &piece.resource,
                        at % PIECE,
                        bytes,
                    );
                }
            }
            let mut state = if placed.runs.is_empty() { 0 } else { COPY_DEST };
            if !placed.pairs.is_empty() {
                if !placed.runs.is_empty() {
                    crate::resource::copies::transition(
                        list.list(),
                        &card.card.resource,
                        COPY_DEST,
                        UNORDERED_ACCESS,
                    );
                }
                stored.extend(placed.pairs.iter().map(|&block| (card.card.gpu, block)));
                state = UNORDERED_ACCESS;
            }
            states.push(state);
        }
        if let Some((root, pipeline)) = self.program
            && !stored.is_empty()
        {
            let commands = list.list();
            unsafe { commands.SetComputeRootSignature(root) };
            unsafe { commands.SetPipelineState(pipeline) };
            for (side, (first, count)) in stored {
                let Some(piece) = self.piece(first) else {
                    continue;
                };
                unsafe { commands.SetComputeRootShaderResourceView(1, piece.gpu) };
                unsafe { commands.SetComputeRootUnorderedAccessView(2, side) };
                let mut done = 0;
                while done < count {
                    let pairs = (count - done).min(MOST_PAIRS);
                    let start =
                        u32::try_from(first % PIECE + u64::from(done) * PAIR).unwrap_or(u32::MAX);
                    let constants = [start, pairs];
                    unsafe {
                        commands.SetComputeRoot32BitConstants(0, 2, constants.as_ptr().cast(), 0);
                    }
                    unsafe { commands.Dispatch(pairs.div_ceil(GROUP), 1, 1) };
                    done += pairs;
                }
            }
        }
        for piece in self.pieces {
            list.hold_until_reset(piece, give_back);
        }
        states
    }

    /// The piece of its memory place `at` lies in.
    fn piece(&self, at: u64) -> Option<&Buffer> {
        self.pieces.get(usize::try_from(at / PIECE).ok()?)
    }
}

/// Send memory of at least `size` bytes on `host`, in pieces of [`PIECE`]
/// bytes but the last, each as [`piece`] has it; none when one cannot be
/// had.
fn pieces(host: &Host, size: u64) -> Option<Vec<Buffer>> {
    (0..size.div_ceil(PIECE))
        .map(|index| piece(host, (size - index * PIECE).min(PIECE)))
        .collect()
}

/// A piece of send memory of at least `size` bytes on `host`: the best fit
/// of those given back, else made of at least 8 MiB and a power of two,
/// cut from a kept heap where it can be; none when the host refuses it or
/// it has no mapping.
fn piece(host: &Host, size: u64) -> Option<Buffer> {
    let kept = {
        let mut spare = SPARE.lock().unwrap_or_else(PoisonError::into_inner);
        let best = spare
            .iter()
            .enumerate()
            .filter(|(_, buffer)| buffer.size >= size)
            .min_by_key(|(_, buffer)| buffer.size)
            .map(|(index, _)| index);
        best.map(|index| spare.swap_remove(index))
    };
    if kept.is_some() {
        return kept;
    }
    let buffer = factory::make_for_lists(
        host,
        Kind::Upload,
        size.max(LEAST).checked_next_power_of_two()?,
    )?;
    crate::removal::name(&buffer.resource, || {
        "the bytes a send takes to card sides".to_owned()
    });
    (buffer.cpu != 0).then_some(buffer)
}

/// Keeps the send memory `buffer`, its send run, for later sends: at most
/// what the switch or the PC's memory tier keeps, 768 MiB or 128 MiB, the
/// largest let go first.
pub fn give_back(buffer: Buffer) {
    let most = kept_for(ravana_sys::memory::tier(), SPARE_MB.get());
    let gone = {
        let mut spare = SPARE.lock().unwrap_or_else(PoisonError::into_inner);
        spare.push(buffer);
        over(&mut spare, |kept| kept.size, most)
    };
    drop(gone);
}

/// `count` a frame of `frames`.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's counts are far below 2^52"
)]
fn per_frame(count: u64, frames: u64) -> f64 {
    count as f64 / frames.max(1) as f64
}

/// Tells what the sends took out of the PC sides a frame in the last
/// second, when they took anything: megabytes in runs, the runs, the
/// words sent as pairs, and milliseconds of taking them.
fn speak(frames: u64, _long: bool) {
    let [bytes, runs, words, micros] = TAKEN
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed));
    if bytes + words == 0 {
        return;
    }
    tracing::info!(target: "d3d12", sent_mb = format_args!("{:.1}", per_frame(bytes, frames) / f64::from(1_u32 << 20)), runs = format_args!("{:.0}", per_frame(runs, frames)), words = format_args!("{:.0}", per_frame(words, frames)), take_ms = format_args!("{:.2}", per_frame(micros, frames) / 1000.0), "what sends took to card sides a frame, out of the PC sides into memory of their own");
}

#[cfg(test)]
mod tests {
    use super::{kept_for, over};

    /// Send memory kept for later sends holds 768 MiB at most, or 128 MiB
    /// with 16 GiB of memory or less, a switch set winning: of 40 pieces of
    /// 16 MiB given back, a small PC keeps eight, the largest going first.
    #[test]
    fn spare_held_to_its_tier() {
        use ravana_sys::memory::Tier;
        let mib = 1_u64 << 20;
        assert_eq!(kept_for(Tier::Large, None), 768 * mib);
        assert_eq!(kept_for(Tier::Limited, None), 768 * mib);
        assert_eq!(kept_for(Tier::Small, None), 128 * mib);
        assert_eq!(kept_for(Tier::Small, Some(256)), 256 * mib);
        let most = kept_for(Tier::Small, None);
        let mut spare = Vec::new();
        let mut gone = 0;
        for _ in 0..40 {
            spare.push(16 * mib);
            gone += over(&mut spare, |&size| size, most).len();
        }
        assert_eq!(spare.iter().sum::<u64>(), 128 * mib);
        assert_eq!(gone, 32);
        let mut mixed = vec![8 * mib, 64 * mib, 32 * mib, 32 * mib];
        let let_go = over(&mut mixed, |&size| size, 80 * mib);
        assert_eq!(let_go, vec![64 * mib]);
        assert_eq!(mixed, vec![32 * mib, 32 * mib, 8 * mib]);
    }
}
