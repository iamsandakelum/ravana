//! The card's time each draw and dispatch takes, when `RAVANA_GPU_TIMES` is
//! set: a timestamp before and after each call, in a ring of pairs that
//! recordings take a chunk at a time and resolve into a read-back buffer as
//! each PC list closes. A recording hands its pairs over when the game
//! resets the list, with the stamp the GPU must pass; once it has, they are
//! read, added to the time of the call's programs and zeroed, so a list
//! that never ran adds nothing. Each heartbeat logs the programs the card's
//! time went to, by the digests `ravana shaders --show` takes.
//!
//! A timestamp is written once the work before it is done, so a call's time
//! runs from the end of the work before it to its own end: calls that
//! overlap on the card share their time out, and a frame's sum is the
//! card's time in its calls.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_QUERY_HEAP_DESC, D3D12_QUERY_HEAP_TYPE_TIMESTAMP, D3D12_QUERY_TYPE_TIMESTAMP,
    ID3D12CommandQueue, ID3D12GraphicsCommandList7, ID3D12QueryHeap, ID3D12Resource,
};

use crate::pipeline::StageInfo;
use crate::timeline::Stamp;

/// Pairs a recording takes at a time.
const CHUNK: u32 = 64;

/// Chunks in the ring.
const CHUNKS: u32 = 2048;

/// Pairs in the ring.
const PAIRS: u32 = CHUNK * CHUNKS;

/// Bytes of a pair in the read-back buffer.
const PAIR_BYTES: u32 = 16;

/// Programs each heartbeat names.
const SHOWN: usize = 24;

/// The longest a call is taken to last, in nanoseconds: a stamp left from
/// an earlier round of the ring cannot add hours.
const LONGEST_NS: u64 = 10_000_000_000;

/// Whether each chunk is held by a recording or waits to be read.
static BUSY: [AtomicBool; CHUNKS as usize] = [const { AtomicBool::new(false) }; CHUNKS as usize];

/// The chunk tried first next time.
static NEXT: AtomicU32 = AtomicU32::new(0);

/// Ticks a second of the card's timestamps, from the first PC queue made
/// while calls are timed.
static FREQUENCY: AtomicU64 = AtomicU64::new(0);

/// Pairs handed over and not read yet.
static PENDING: Mutex<Vec<Batch>> = Mutex::new(Vec::new());

/// What the calls read since the last log took.
static SUMS: Mutex<Sums> = Mutex::new(Sums {
    by_label: BTreeMap::new(),
    unwritten: 0,
    untimed: 0,
});

/// Whether a test turned timing on.
#[cfg(test)]
static FORCED: AtomicBool = AtomicBool::new(false);

/// What a timed call ran: the call and its pipeline's programs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct Label {
    /// The call, as traces name it.
    pub(crate) call: &'static str,
    /// The digests of its pipeline's programs: the compute, vertex or mesh
    /// program, then any pixel program; zero for none.
    pub(crate) programs: [u128; 2],
}

impl Label {
    /// The label of `call` with a pipeline of `stages`.
    pub(crate) fn of(call: &'static str, stages: &[StageInfo]) -> Self {
        let mut programs = [0; 2];
        for (program, stage) in programs.iter_mut().zip(stages) {
            *program = u128::from_be_bytes(stage.digest);
        }
        Self { call, programs }
    }

    /// Its programs as the log names them, each after its name in the
    /// game's shader archive when it has one.
    pub(crate) fn named(&self) -> String {
        self.programs
            .iter()
            .filter(|&&program| program != 0)
            .map(|&program| {
                let digest = format!("{program:032x}");
                match crate::pipeline::program_name(&program.to_be_bytes()) {
                    Some(name) => format!("{name} {digest}"),
                    None => digest,
                }
            })
            .collect::<Vec<_>>()
            .join(", ")
    }
}

impl fmt::Display for Label {
    /// The programs' digests as the log names programs.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.programs {
            [0, _] => write!(formatter, "no program"),
            [first, 0] => write!(formatter, "{first:032x}"),
            [first, second] => write!(formatter, "{first:032x} {second:032x}"),
        }
    }
}

/// The ring: the timestamps' heap and the read-back buffer they resolve
/// into, mapped for good.
#[derive(Debug)]
struct Ring {
    /// Two timestamps a pair.
    heap: ID3D12QueryHeap,
    /// Sixteen bytes a pair.
    back: ID3D12Resource,
    /// Where the read-back buffer is mapped.
    mapped: usize,
}

/// Pairs a recording handed over and the stamp the GPU must pass before
/// they are read.
#[derive(Debug)]
struct Batch {
    /// What the GPU must pass.
    stamp: Stamp,
    /// The chunks the pairs lie in, freed once they are read.
    chunks: Vec<u32>,
    /// Each timed call: its pair and what it ran.
    calls: Vec<(u32, Label)>,
}

/// The card's time in the calls of one label.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Taken {
    /// The calls.
    pub(crate) calls: u64,
    /// Their nanoseconds.
    pub(crate) nanos: u64,
    /// The longest one's.
    pub(crate) longest: u64,
}

/// What the calls read since the last log took.
#[derive(Debug, Default)]
struct Sums {
    /// By label.
    by_label: BTreeMap<Label, Taken>,
    /// Calls whose pair the card never wrote: the list was reset before it
    /// ran, or would not close.
    unwritten: u64,
    /// Calls not timed, every chunk of the ring being held.
    untimed: u64,
}

/// Whether calls are timed: `RAVANA_GPU_TIMES` set to anything but 0.
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    #[cfg(test)]
    if FORCED.load(Ordering::Relaxed) {
        return true;
    }
    *ON.get_or_init(|| std::env::var_os("RAVANA_GPU_TIMES").is_some_and(|value| value != "0"))
}

/// Times calls from now on, for tests.
#[cfg(test)]
pub(crate) fn time_for_tests() {
    FORCED.store(true, Ordering::Relaxed);
}

/// What the calls of `label` read so far took, for tests.
#[cfg(test)]
pub(crate) fn taken_for_tests(label: &Label) -> Option<Taken> {
    sums().by_label.get(label).copied()
}

/// The sums, locked.
fn sums() -> MutexGuard<'static, Sums> {
    SUMS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The ring, made the first time it is asked for; `None` without a device.
fn ring() -> Option<&'static Ring> {
    static RING: OnceLock<Option<Ring>> = OnceLock::new();
    RING.get_or_init(|| {
        let device = crate::host::host()?.device();
        let desc = D3D12_QUERY_HEAP_DESC {
            Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP,
            Count: 2 * PAIRS,
            NodeMask: 0,
        };
        let mut heap: Option<ID3D12QueryHeap> = None;
        unsafe { device.CreateQueryHeap(&raw const desc, &raw mut heap) }.ok()?;
        let back =
            crate::capture::readback(device, u64::from(PAIRS) * u64::from(PAIR_BYTES)).ok()?;
        let mut mapped = std::ptr::null_mut();
        unsafe { back.Map(0, None, Some(&raw mut mapped)) }.ok()?;
        if mapped.is_null() {
            return None;
        }
        tracing::info!(target: "d3d12", "the card's time is measured call by call (RAVANA_GPU_TIMES)");
        Some(Ring {
            heap: heap?,
            back,
            mapped: mapped.expose_provenance(),
        })
    })
    .as_ref()
}

/// A free chunk, now held; `None` when every chunk is held.
fn take_chunk() -> Option<u32> {
    (0..CHUNKS).find_map(|_| {
        let chunk = NEXT.fetch_add(1, Ordering::Relaxed) % CHUNKS;
        let busy = BUSY.get(chunk as usize)?;
        (!busy.swap(true, Ordering::AcqRel)).then_some(chunk)
    })
}

/// Takes the timestamp rate of `queue`, a PC queue just made, while calls
/// are timed.
pub(crate) fn clock(queue: &ID3D12CommandQueue) {
    if on()
        && FREQUENCY.load(Ordering::Relaxed) == 0
        && let Ok(frequency) = unsafe { queue.GetTimestampFrequency() }
    {
        FREQUENCY.store(frequency, Ordering::Relaxed);
    }
}

/// A recording's timed calls.
#[derive(Debug, Default)]
pub(super) struct Timed {
    /// The chunk being filled and its next pair.
    filling: Option<(u32, u32)>,
    /// The chunks taken since the last reset.
    chunks: Vec<u32>,
    /// Runs of pairs the open PC list has not resolved: the first and how
    /// many.
    unresolved: Vec<(u32, u32)>,
    /// Each timed call: its pair and what it ran.
    calls: Vec<(u32, Label)>,
}

impl Timed {
    /// Takes a pair and writes its first timestamp on `list`; `None` when
    /// calls are not timed or no pair is free.
    pub(super) fn begin(&mut self, list: &ID3D12GraphicsCommandList7) -> Option<u32> {
        if !on() {
            return None;
        }
        let ring = ring()?;
        let (chunk, next) = match self.filling {
            Some((chunk, next)) if next < CHUNK => (chunk, next),
            _ => {
                let Some(chunk) = take_chunk() else {
                    sums().untimed += 1;
                    return None;
                };
                self.chunks.push(chunk);
                (chunk, 0)
            }
        };
        self.filling = Some((chunk, next + 1));
        let pair = chunk * CHUNK + next;
        unsafe { list.EndQuery(&ring.heap, D3D12_QUERY_TYPE_TIMESTAMP, 2 * pair) };
        Some(pair)
    }

    /// Writes the second timestamp of `pair` on `list`, after a call that
    /// ran `label`.
    pub(super) fn end(&mut self, list: &ID3D12GraphicsCommandList7, pair: u32, label: Label) {
        let Some(ring) = ring() else {
            return;
        };
        unsafe { list.EndQuery(&ring.heap, D3D12_QUERY_TYPE_TIMESTAMP, 2 * pair + 1) };
        match self.unresolved.last_mut() {
            Some((first, count)) if *first + *count == pair => *count += 1,
            _ => self.unresolved.push((pair, 1)),
        }
        self.calls.push((pair, label));
    }

    /// Resolves the pairs of `list`, about to close, into the read-back
    /// buffer.
    pub(super) fn resolve(&mut self, list: &ID3D12GraphicsCommandList7) {
        if self.unresolved.is_empty() {
            return;
        }
        let Some(ring) = ring() else {
            return;
        };
        for (first, count) in self.unresolved.drain(..) {
            unsafe {
                list.ResolveQueryData(
                    &ring.heap,
                    D3D12_QUERY_TYPE_TIMESTAMP,
                    2 * first,
                    2 * count,
                    &ring.back,
                    u64::from(first) * u64::from(PAIR_BYTES),
                );
            }
        }
    }

    /// Hands the recording's pairs over, to be read once the GPU has passed
    /// `stamp`.
    pub(super) fn retire(&mut self, stamp: &Stamp) {
        self.filling = None;
        self.unresolved.clear();
        if self.chunks.is_empty() {
            return;
        }
        let batch = Batch {
            stamp: *stamp,
            chunks: std::mem::take(&mut self.chunks),
            calls: std::mem::take(&mut self.calls),
        };
        PENDING
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(batch);
    }
}

/// Nanoseconds between timestamps `begin` and `end` of a clock of
/// `frequency` ticks a second; `None` for a pair the card did not write.
fn nanos(begin: u64, end: u64, frequency: u64) -> Option<u64> {
    if begin == 0 || end < begin || frequency == 0 {
        return None;
    }
    let nanos = u128::from(end - begin) * 1_000_000_000 / u128::from(frequency);
    Some(u64::try_from(nanos).unwrap_or(u64::MAX).min(LONGEST_NS))
}

/// Reads the pairs of the batches the GPU has passed into the sums, zeroes
/// them and frees their chunks.
pub(crate) fn collect() {
    if !on() {
        return;
    }
    let ready: Vec<Batch> = {
        let mut pending = PENDING.lock().unwrap_or_else(PoisonError::into_inner);
        if pending.is_empty() {
            return;
        }
        let (ready, waiting) = std::mem::take(&mut *pending)
            .into_iter()
            .partition(|batch| batch.stamp.passed());
        *pending = waiting;
        ready
    };
    let Some(ring) = ring() else {
        return;
    };
    let frequency = FREQUENCY.load(Ordering::Relaxed);
    let mut sums = sums();
    for batch in ready {
        for (pair, label) in batch.calls {
            let at = std::ptr::with_exposed_provenance_mut::<[u64; 2]>(
                ring.mapped + pair as usize * PAIR_BYTES as usize,
            );
            let [begin, end] = unsafe { at.read_volatile() };
            unsafe { at.write_volatile([0, 0]) };
            match nanos(begin, end, frequency) {
                Some(nanos) => {
                    let taken = sums.by_label.entry(label).or_default();
                    taken.calls += 1;
                    taken.nanos += nanos;
                    taken.longest = taken.longest.max(nanos);
                }
                None => sums.unwritten += 1,
            }
        }
        for chunk in batch.chunks {
            if let Some(busy) = BUSY.get(chunk as usize) {
                busy.store(false, Ordering::Release);
            }
        }
    }
}

/// `value` as a float, for the log.
#[expect(
    clippy::cast_precision_loss,
    reason = "times are logged, not computed with"
)]
fn float(value: u64) -> f64 {
    value as f64
}

/// Logs the card's time in the calls read over the last `frames` frames,
/// by program and call, the busiest first.
pub(crate) fn log(frames: u32) {
    if !on() || frames == 0 {
        return;
    }
    let taken = std::mem::take(&mut *sums());
    if taken.by_label.is_empty() {
        return;
    }
    let mut table: Vec<(Label, Taken)> = taken.by_label.into_iter().collect();
    table.sort_by_key(|&(_, time)| std::cmp::Reverse(time.nanos));
    let frames = f64::from(frames);
    let per_frame = |value: u64| float(value) / frames;
    let total: u64 = table.iter().map(|(_, time)| time.nanos).sum();
    let calls: u64 = table.iter().map(|(_, time)| time.calls).sum();
    tracing::info!(
        target: "d3d12",
        ms_per_frame = format_args!("{:.2}", per_frame(total) / 1e6),
        calls_per_frame = format_args!("{:.0}", per_frame(calls)),
        kinds = table.len(),
        unwritten = taken.unwritten,
        untimed = taken.untimed,
        "the card's time in draws and dispatches"
    );
    for (label, time) in table.into_iter().take(SHOWN) {
        tracing::info!(
            target: "d3d12",
            ms_per_frame = format_args!("{:.3}", per_frame(time.nanos) / 1e6),
            calls_per_frame = format_args!("{:.1}", per_frame(time.calls)),
            us_each = format_args!("{:.1}", float(time.nanos) / float(time.calls.max(1)) / 1e3),
            us_longest = format_args!("{:.1}", float(time.longest) / 1e3),
            call = label.call,
            programs = label.named(),
            "card time"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::{CHUNKS, Label, nanos, take_chunk};

    /// A pair's length is in nanoseconds of the queue's clock; a pair not
    /// written, or written the wrong way round, has none, and a stale
    /// second stamp cannot add hours.
    #[test]
    fn pairs_last_nanoseconds_of_the_clock() {
        assert_eq!(nanos(1_000, 11_000, 10_000_000), Some(1_000_000));
        assert_eq!(nanos(7, 7, 1_000_000_000), Some(0));
        assert_eq!(nanos(0, 5, 1_000), None);
        assert_eq!(nanos(9, 5, 1_000), None);
        assert_eq!(nanos(1, 2, 0), None);
        assert_eq!(nanos(1, u64::MAX, 1), Some(super::LONGEST_NS));
    }

    /// A chunk is handed out once until it is freed.
    #[test]
    fn chunks_are_held_until_freed() {
        let first = take_chunk().unwrap();
        let second = take_chunk().unwrap();
        assert_ne!(first, second);
        assert!(first < CHUNKS && second < CHUNKS);
        super::BUSY[first as usize].store(false, std::sync::atomic::Ordering::Release);
        super::BUSY[second as usize].store(false, std::sync::atomic::Ordering::Release);
    }

    /// A call is named by its programs' digests as the log names programs.
    #[test]
    fn labels_name_the_programs() {
        let label = |programs| Label {
            call: "draw",
            programs,
        };
        assert_eq!(label([0, 0]).to_string(), "no program");
        assert_eq!(label([0x5B, 0]).to_string(), format!("{:032x}", 0x5B));
        assert_eq!(label([1, 2]).to_string(), format!("{:032x} {:032x}", 1, 2));
    }
}
