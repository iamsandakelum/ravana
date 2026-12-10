//! How long the card took over each chunk of a level's builds, measured
//! with the cost budget (`budget`): the card's clock is stamped before and
//! after each chunk into a query heap taken from a pool, the stamps are
//! resolved into read-back memory as the level's builds end, and the
//! level's list holds what was asked ([`Level`]). Once the list is reset,
//! after the card has run it, each chunk's time is read and weighed
//! against its estimate (`cost`). The ratio, held at 1 at least, is learnt
//! an eighth at a time and multiplies every estimate after it
//! ([`learnt`]); a chunk past 100 ms halves the frame's share of structure
//! work for 10 s and is told with what it held; and a build measured alone
//! in its chunk past 250 ms twice, or once past 1 s, is not built again at
//! its title address for the run ([`quarantined`]), the instances naming
//! it naming none: the card's clock counts the time it gave other
//! processes' work inside a chunk too, which one sporadic slow chunk may
//! be, while a build that truly stalls the card's builder is slow every
//! time. Chunks
//! past 250 ms are counted and the longest measured kept, for the
//! structures' line. A list reset without having run leaves its stamps
//! unwritten, which read as none.

use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_QUERY_HEAP_DESC, D3D12_QUERY_HEAP_TYPE_TIMESTAMP, D3D12_QUERY_TYPE_TIMESTAMP,
    ID3D12GraphicsCommandList, ID3D12QueryHeap,
};

use super::chunks;
use crate::host::Host;
use crate::memory::factory::{self, Buffer, Kind};

/// The chunks a heap times, two stamps each.
const CHUNKS: u32 = 64;

/// What the learnt ratio is counted in: thousandths.
const THOUSAND: u64 = 1_000;

/// The least estimate a chunk is learnt from, as a smaller one's time is
/// mostly the card's own start.
const LEARNT_FROM: u64 = 500_000;

/// A chunk measured past this halves the frame's share.
const SLOW: Duration = Duration::from_millis(100);

/// How long a slow chunk halves the frame's share.
const HALVING: Duration = Duration::from_secs(10);

/// A chunk of one build measured past this twice keeps its title address
/// from being built again.
const STUCK: Duration = Duration::from_millis(250);

/// A chunk of one build measured past this once keeps its title address
/// from being built again.
const STUCK_LONG: Duration = Duration::from_secs(1);

/// The ratio of the card's measured time to the estimate, in thousandths,
/// [`THOUSAND`] at least.
static LEARNT: AtomicU64 = AtomicU64::new(THOUSAND);

/// Until when the frame's share is halved.
static HALVED: Mutex<Option<Instant>> = Mutex::new(None);

/// The title addresses never built again.
static QUARANTINED: Mutex<Option<HashSet<u64>>> = Mutex::new(None);

/// The title addresses whose build was measured alone past [`STUCK`] once.
static STRUCK: Mutex<Option<HashSet<u64>>> = Mutex::new(None);

/// First strikes since the start: builds measured alone past [`STUCK`] at
/// an address that had none yet.
static STRIKES: AtomicU64 = AtomicU64::new(0);

/// Chunks measured past [`SLOW`], addresses quarantined and chunks measured
/// past [`STUCK`] since the start.
static COUNTS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// The longest chunk measured since the start, in nanoseconds.
static LONGEST: AtomicU64 = AtomicU64::new(0);

/// Heaps given back.
static SLABS: Mutex<Vec<Slab>> = Mutex::new(Vec::new());

#[cfg(test)]
thread_local! {
    /// The chunks weighed on this thread past [`STUCK`] and the longest
    /// weighed here, in nanoseconds: a replay's own, as it resets its
    /// lists on its own thread, whatever other tests weigh meanwhile.
    static HERE: std::cell::Cell<(u64, u64)> = const { std::cell::Cell::new((0, 0)) };
}

/// A query heap of two stamps a chunk and the read-back memory they are
/// resolved into.
#[derive(Debug)]
struct Slab {
    /// The heap.
    heap: ID3D12QueryHeap,
    /// The read-back memory, a stamp's 8 bytes each.
    back: Buffer,
}

// SAFETY: D3D12 objects are free-threaded, and the read-back memory is
// read only once the list that wrote it was reset.
unsafe impl Send for Slab {}
// SAFETY: as above.
unsafe impl Sync for Slab {}

/// A chunk timed.
#[derive(Debug, Clone, Copy)]
struct Chunk {
    /// Its estimate, in nanoseconds.
    nanos: u64,
    /// Its number in the removal records (`chunks`).
    number: u64,
    /// The title address of its build where it holds one alone.
    alone: Option<u64>,
}

/// A level's chunks timed on the card, held by its list until the list is
/// reset, when they are read.
#[derive(Debug)]
pub(super) struct Level {
    /// The heap and its read-back memory.
    slab: Option<Slab>,
    /// The chunks stamped, in order.
    chunks: Vec<Chunk>,
    /// The card's ticks a second.
    frequency: u64,
}

// SAFETY: as for [`Slab`].
unsafe impl Send for Level {}
// SAFETY: as above.
unsafe impl Sync for Level {}

impl Level {
    /// A level timed on `host`, with a heap from the pool or made; none
    /// where none can be had.
    pub(super) fn begin(host: &Host) -> Option<Self> {
        let frequency = unsafe { host.queue().GetTimestampFrequency() }.ok()?;
        let taken = SLABS.lock().unwrap_or_else(PoisonError::into_inner).pop();
        let slab = taken.or_else(|| made(host))?;
        Some(Self {
            slab: Some(slab),
            chunks: Vec::new(),
            frequency,
        })
    }

    /// Stamps on `list` the start of the chunk numbered `number`, estimated
    /// at `nanos`, of the one build at `alone` where it holds one alone;
    /// nothing past [`CHUNKS`].
    pub(super) fn before(
        &mut self,
        list: &ID3D12GraphicsCommandList,
        (nanos, number, alone): (u64, u64, Option<u64>),
    ) {
        let Some(slab) = &self.slab else {
            return;
        };
        let Ok(place) = u32::try_from(self.chunks.len()) else {
            return;
        };
        if place >= CHUNKS {
            return;
        }
        unsafe { list.EndQuery(&slab.heap, D3D12_QUERY_TYPE_TIMESTAMP, 2 * place) };
        self.chunks.push(Chunk {
            nanos,
            number,
            alone,
        });
    }

    /// Stamps on `list` the end of the chunk begun last.
    pub(super) fn after(&self, list: &ID3D12GraphicsCommandList) {
        let (Some(slab), Some(stamps)) = (&self.slab, self.stamps()) else {
            return;
        };
        unsafe { list.EndQuery(&slab.heap, D3D12_QUERY_TYPE_TIMESTAMP, stamps - 1) };
    }

    /// Resolves on `list` the stamps taken into the read-back memory.
    pub(super) fn resolve(&self, list: &ID3D12GraphicsCommandList) {
        let (Some(slab), Some(stamps)) = (&self.slab, self.stamps()) else {
            return;
        };
        let resource = &slab.back.resource;
        unsafe {
            list.ResolveQueryData(
                &slab.heap,
                D3D12_QUERY_TYPE_TIMESTAMP,
                0,
                stamps,
                resource,
                0,
            );
        };
    }

    /// The stamps the chunks taken so far stand for; none for none.
    fn stamps(&self) -> Option<u32> {
        u32::try_from(self.chunks.len())
            .ok()
            .filter(|&chunks| chunks > 0)
            .map(|chunks| 2 * chunks)
    }
}

impl Drop for Level {
    fn drop(&mut self) {
        let Some(slab) = self.slab.take() else {
            return;
        };
        let into = std::ptr::with_exposed_provenance_mut::<u64>(slab.back.cpu);
        let words = unsafe { std::slice::from_raw_parts_mut(into, 2 * self.chunks.len()) };
        let read = words.to_vec();
        words.fill(0);
        for (chunk, &[start, end]) in self.chunks.iter().zip(read.as_chunks::<2>().0) {
            if start == 0 || end <= start {
                continue;
            }
            let nanos = u128::from(end - start) * 1_000_000_000 / u128::from(self.frequency.max(1));
            weigh(chunk, u64::try_from(nanos).unwrap_or(u64::MAX));
        }
        SLABS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(slab);
    }
}

/// A heap of [`CHUNKS`] chunks' stamps and its read-back memory, zeroed,
/// made on `host`; none where the device refuses either.
fn made(host: &Host) -> Option<Slab> {
    let description = D3D12_QUERY_HEAP_DESC {
        Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP,
        Count: 2 * CHUNKS,
        NodeMask: 0,
    };
    let mut heap: Option<ID3D12QueryHeap> = None;
    unsafe {
        host.device()
            .CreateQueryHeap(&raw const description, &raw mut heap)
    }
    .ok()?;
    let back =
        factory::make(host, Kind::ReadBack, 16 * u64::from(CHUNKS)).filter(|back| back.cpu != 0)?;
    let bytes = usize::try_from(16 * CHUNKS).ok()?;
    unsafe { std::ptr::with_exposed_provenance_mut::<u8>(back.cpu).write_bytes(0, bytes) };
    Some(Slab { heap: heap?, back })
}

/// Weighs `chunk`, measured at `measured` nanoseconds: learnt from where
/// its estimate is large enough, halving the frame's share where it ran
/// past [`SLOW`], counted where it ran past [`STUCK`], where it holds one
/// build alone a first strike against that build's address the first time
/// and quarantining it the second or past [`STUCK_LONG`], and kept where
/// it is the longest yet.
fn weigh(chunk: &Chunk, measured: u64) {
    #[cfg(test)]
    HERE.with(|here| {
        let (stuck, longest) = here.get();
        let past = u64::from(Duration::from_nanos(measured) > STUCK);
        here.set((stuck + past, longest.max(measured)));
    });
    LONGEST.fetch_max(measured, Ordering::Relaxed);
    if chunk.nanos >= LEARNT_FROM {
        let ratio = u128::from(measured) * u128::from(THOUSAND) / u128::from(chunk.nanos);
        let ratio = u64::try_from(ratio).unwrap_or(u64::MAX).max(THOUSAND);
        let old = LEARNT.load(Ordering::Relaxed);
        let new = (old.saturating_mul(7).saturating_add(ratio) / 8).max(THOUSAND);
        LEARNT.store(new, Ordering::Relaxed);
    }
    let took = Duration::from_nanos(measured);
    if took > SLOW {
        *HALVED.lock().unwrap_or_else(PoisonError::into_inner) = Some(Instant::now() + HALVING);
        let count = COUNTS[0].fetch_add(1, Ordering::Relaxed) + 1;
        let held = chunks::manifest(chunk.number).unwrap_or_default();
        tracing::warn!(target: "d3d12", ms = took.as_millis(), estimated_ms = chunk.nanos / 1_000_000, count, %held, "a chunk of structure work kept the card past 100 ms: the frame's share of structure work is halved for 10 s");
    }
    if took > STUCK {
        COUNTS[2].fetch_add(1, Ordering::Relaxed);
    }
    if let Some(at) = chunk.alone.filter(|_| took > STUCK) {
        if took <= STUCK_LONG && first_strike(at) {
            STRIKES.fetch_add(1, Ordering::Relaxed);
            tracing::warn!(target: "d3d12", address = format_args!("{at:#x}"), ms = took.as_millis(), "a structure build kept the card past 250 ms once: built again, it is not built again this run if it does so twice");
            return;
        }
        let newly = QUARANTINED
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_or_insert_with(HashSet::new)
            .insert(at);
        if newly {
            COUNTS[1].fetch_add(1, Ordering::Relaxed);
            tracing::warn!(target: "d3d12", address = format_args!("{at:#x}"), ms = took.as_millis(), "a structure build kept the card past 250 ms twice, or past 1 s: its address is not built again this run");
        }
    }
}

/// Notes a build at `at` measured alone past [`STUCK`]: whether it is its
/// first strike.
fn first_strike(at: u64) -> bool {
    STRUCK
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get_or_insert_with(HashSet::new)
        .insert(at)
}

/// First strikes since the start: builds measured alone past 250 ms at an
/// address with none before.
pub(super) fn strikes() -> u64 {
    STRIKES.load(Ordering::Relaxed)
}

/// `nanos` of estimate as the card's measured time has shown it to run:
/// times the learnt ratio, which is 1 at least.
pub(super) fn learnt(nanos: u64) -> u64 {
    let ratio = LEARNT.load(Ordering::Relaxed);
    u64::try_from(u128::from(nanos) * u128::from(ratio) / u128::from(THOUSAND)).unwrap_or(u64::MAX)
}

/// Whether a slow chunk halves the frame's share now.
pub(super) fn halved() -> bool {
    HALVED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .is_some_and(|until| Instant::now() < until)
}

/// Whether the structure at title address `at` is never built again.
pub(super) fn quarantined(at: u64) -> bool {
    QUARANTINED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .is_some_and(|addresses| addresses.contains(&at))
}

/// The learnt ratio in thousandths, the chunks measured past 100 ms, the
/// addresses quarantined and the chunks measured past 250 ms since the
/// start.
pub(super) fn figures() -> (u64, u64, u64, u64) {
    (
        LEARNT.load(Ordering::Relaxed),
        COUNTS[0].load(Ordering::Relaxed),
        COUNTS[1].load(Ordering::Relaxed),
        COUNTS[2].load(Ordering::Relaxed),
    )
}

/// The longest chunk measured since the start, in nanoseconds.
pub(super) fn longest() -> u64 {
    LONGEST.load(Ordering::Relaxed)
}

/// The chunks weighed on this thread past 250 ms, and the longest weighed
/// here in nanoseconds.
#[cfg(test)]
pub(super) fn here() -> (u64, u64) {
    HERE.with(std::cell::Cell::get)
}

/// What measured chunks taught, put in place for a test while the value
/// lives and put back as it stood when it is dropped: the learnt ratio,
/// the end of the frame's share halved, and the title addresses struck
/// once or never built again.
#[cfg(test)]
pub(super) struct Lesson {
    /// The learnt ratio that stood.
    ratio: u64,
    /// The end of the halving that stood.
    halved: Option<Instant>,
    /// The addresses never built again that stood.
    quarantined: Option<HashSet<u64>>,
    /// The addresses struck once that stood.
    struck: Option<HashSet<u64>>,
}

#[cfg(test)]
impl Lesson {
    /// The ratio `ratio` in thousandths and, for `halving` where given, the
    /// frame's share halved, with no address struck or kept from being
    /// built.
    pub(super) fn new(ratio: u64, halving: Option<Duration>) -> Self {
        let until = halving.map(|halving| Instant::now() + halving);
        Self {
            ratio: LEARNT.swap(ratio.max(THOUSAND), Ordering::Relaxed),
            halved: std::mem::replace(
                &mut *HALVED.lock().unwrap_or_else(PoisonError::into_inner),
                until,
            ),
            quarantined: QUARANTINED
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take(),
            struck: STRUCK.lock().unwrap_or_else(PoisonError::into_inner).take(),
        }
    }

    /// Nothing taught: the estimates weighed as they stand, no share
    /// halved and no address struck or kept from being built.
    pub(super) fn untaught() -> Self {
        Self::new(THOUSAND, None)
    }
}

#[cfg(test)]
impl Drop for Lesson {
    /// Puts back what stood.
    fn drop(&mut self) {
        LEARNT.store(self.ratio, Ordering::Relaxed);
        *HALVED.lock().unwrap_or_else(PoisonError::into_inner) = self.halved.take();
        *QUARANTINED.lock().unwrap_or_else(PoisonError::into_inner) = self.quarantined.take();
        *STRUCK.lock().unwrap_or_else(PoisonError::into_inner) = self.struck.take();
    }
}

#[cfg(test)]
mod tests {
    use super::{Chunk, LEARNT, Lesson, THOUSAND, halved, learnt, quarantined, strikes, weigh};
    use std::sync::PoisonError;
    use std::sync::atomic::Ordering;

    /// A chunk as fast as its estimate or faster leaves the ratio at 1; a
    /// slower one moves it an eighth of the way, estimates growing with
    /// it; a chunk too small is not learnt from; a chunk past 100 ms
    /// halves the frame's share; a build alone past 250 ms once is built
    /// again, twice keeps its address from being built again, once past
    /// 1 s too, and a chunk of several does not. It takes the card's turn
    /// and puts back all it taught, so no test on the card meanwhile or
    /// after weighs its builds by what it taught.
    #[test]
    fn measured_chunks_teach_and_guard() {
        let _turn = crate::tests::host::CARD
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let _put_back = Lesson::untaught();
        let chunk = |nanos, alone| Chunk {
            nanos,
            number: 0,
            alone,
        };
        weigh(&chunk(2_000_000, None), 1_000_000);
        assert_eq!(LEARNT.load(Ordering::Relaxed), THOUSAND);
        weigh(&chunk(2_000_000, None), 18_000_000);
        assert_eq!(
            LEARNT.load(Ordering::Relaxed),
            (7 * THOUSAND + 9 * THOUSAND) / 8
        );
        assert_eq!(learnt(1_000_000), 2_000_000);
        weigh(&chunk(1_000, None), 1_000_000_000);
        assert_eq!(LEARNT.load(Ordering::Relaxed), 2 * THOUSAND);
        assert!(halved());
        weigh(&chunk(1_000, Some(0x7E90_0000_0000)), 300_000_000);
        weigh(&chunk(1_000, None), 300_000_000);
        assert!(!quarantined(0x7E90_0000_0000));
        assert!(strikes() >= 1);
        weigh(&chunk(1_000, Some(0x7E90_0000_0000)), 300_000_000);
        assert!(quarantined(0x7E90_0000_0000));
        weigh(&chunk(1_000, Some(0x7E90_0020_0000)), 1_200_000_000);
        assert!(quarantined(0x7E90_0020_0000));
        assert!(!quarantined(0x7E90_0010_0000));
    }
}
