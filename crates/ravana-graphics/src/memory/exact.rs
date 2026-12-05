//! Exact copies of buffer views, spec 01 3.5. A console buffer view may
//! start at any address, while a PC view counts its first element from its
//! buffer's start, so a view that does not start on an element of its
//! buffer's copy was refused and its slot read zeros. An exact copy starts
//! at the view's own address and holds the view's bytes alone; whenever a
//! list brings title memory over it up to date, the exact copies inside
//! are brought up to date with it, and what shaders write into one through
//! an unordered view goes back to title memory as any copy's writes do.
//! Copies are kept by address and length. Their buffers come from a pool
//! by size, powers of two from 64 KiB: once 256 copies are kept, a make
//! now and then lets go of those that stood two frames unasked that the
//! table alone holds, and their buffers rest until two frames have passed
//! and the card has finished every submission begun before, then wait for
//! another copy of their size, the bytes the last one left zeroed first.
//! The pool holds `RAVANA_EXACT_POOL_MB` MiB, else 256 with limited host
//! RAM and 320 without; at 0 there is no pool and each copy's buffer is
//! cut to 256 bytes.

use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, PoisonError, RwLock};

use ravana_core::switches::Number;

use super::copy::Copy;
use super::factory::{self, Buffer, Kind};
use crate::host::Host;

/// The most bytes an exact copy holds.
pub const MOST: u64 = 64 << 20;

/// The copies kept before a make looks for idle ones to let go.
const KEPT: usize = 256;

/// The frames an exact copy stands unasked before it may go, and a buffer
/// let go rests before another copy may take it.
const IDLE_FRAMES: u64 = 2;

/// The smallest buffer the pool hands out.
const LEAST: u64 = 64 << 10;

/// `RAVANA_EXACT_POOL_MB`: the pool's size in MiB; 0 for no pool.
static POOL_MB: Number = Number::new("RAVANA_EXACT_POOL_MB");

/// An exact copy and the frame it was last asked for in.
#[derive(Debug)]
struct Exact {
    /// The copy.
    copy: Arc<Copy>,
    /// The frame it was last asked for in.
    frame: AtomicU64,
}

/// A buffer an exact copy let go: its size, a power of two, the buffer,
/// and the bytes from its start the copy may have left in it.
#[derive(Debug)]
pub struct Rested {
    /// Its bytes.
    size: u64,
    /// The buffer.
    buffer: Buffer,
    /// The bytes to zero before another copy takes it.
    dirty: u64,
}

/// The pool's buffers: resting, each with the frame and the finished
/// submission it waits for, oldest first; ready; and the bytes of all.
#[derive(Debug, Default)]
pub struct Pool {
    /// Buffers resting.
    resting: VecDeque<(u64, u64, Rested)>,
    /// Buffers ready for another copy.
    ready: Vec<Rested>,
    /// The bytes of every buffer in the pool.
    bytes: u64,
}

impl Pool {
    /// Puts `buffer`, its last copy having left `dirty` bytes in it, to
    /// rest from frame `frame` until the card has finished submission
    /// `after`, when its size is a power of two and the pool stays within
    /// `limit` bytes with it; the buffer back when it is not taken.
    pub fn rest(
        &mut self,
        buffer: Buffer,
        dirty: u64,
        (frame, after): (u64, u64),
        limit: u64,
    ) -> Option<Buffer> {
        let size = buffer.size;
        if !size.is_power_of_two() || self.bytes.saturating_add(size) > limit {
            return Some(buffer);
        }
        self.bytes += size;
        self.resting.push_back((
            frame,
            after,
            Rested {
                size,
                buffer,
                dirty: dirty.min(size),
            },
        ));
        None
    }

    /// Makes ready, oldest first, the resting buffers whose frame and
    /// submission have passed at frame `frame` with the card at
    /// `finished`, stopping at the first that must rest on.
    pub fn graduate(&mut self, frame: u64, finished: u64) {
        while self.resting.front().is_some_and(|&(at, after, _)| {
            at.saturating_add(IDLE_FRAMES) <= frame && after <= finished
        }) {
            if let Some((_, _, rested)) = self.resting.pop_front() {
                self.ready.push(rested);
            }
        }
    }

    /// A ready buffer of `size` bytes, taken out of the pool, with the
    /// bytes its last copy may have left in it.
    pub fn take(&mut self, size: u64) -> Option<(Buffer, u64)> {
        let at = self.ready.iter().position(|rested| rested.size == size)?;
        let rested = self.ready.swap_remove(at);
        self.bytes = self.bytes.saturating_sub(rested.size);
        Some((rested.buffer, rested.dirty))
    }

    /// Every ready buffer, taken out of the pool.
    pub fn drain(&mut self) -> Vec<Buffer> {
        let ready = std::mem::take(&mut self.ready);
        let bytes: u64 = ready.iter().map(|rested| rested.size).sum();
        self.bytes = self.bytes.saturating_sub(bytes);
        ready.into_iter().map(|rested| rested.buffer).collect()
    }

    /// How many buffers rest and are ready, and the bytes of all.
    pub fn counts(&self) -> (usize, usize, u64) {
        (self.resting.len(), self.ready.len(), self.bytes)
    }
}

/// The exact copies by (address, length).
static EXACT: LazyLock<RwLock<BTreeMap<(u64, u64), Exact>>> =
    LazyLock::new(|| RwLock::new(BTreeMap::new()));

/// The pool.
static POOL: LazyLock<Mutex<Pool>> = LazyLock::new(|| Mutex::new(Pool::default()));

/// Makes asked so far: the tick letting copies go waits for.
static TICKS: AtomicU64 = AtomicU64::new(0);

/// The tick the next letting go may come at.
static NEXT_LET_GO: AtomicU64 = AtomicU64::new(0);

/// Whether a thread is letting copies go.
static LETTING_GO: AtomicBool = AtomicBool::new(false);

/// Exact copies made so far, and those whose buffers came from the pool.
static MADE: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];

/// Whether an exact copy may hold `length` bytes from title `address`:
/// some bytes, at most 64 MiB, from a dword.
pub const fn fits(address: u64, length: u64) -> bool {
    length > 0 && length <= MOST && address.is_multiple_of(4)
}

/// The pool's bytes: `RAVANA_EXACT_POOL_MB` MiB when set, else 256 MiB
/// with limited host RAM and 320 MiB without.
fn limit() -> u64 {
    POOL_MB.get().map_or_else(
        || {
            if crate::resource::room::limited_ram() {
                256 << 20
            } else {
                320 << 20
            }
        },
        |mib| u64::try_from(mib).unwrap_or(0) << 20,
    )
}

/// The bytes of the buffer of an exact copy of `length` bytes: with the
/// pool, the power of two holding it from 64 KiB, at most 64 MiB; without,
/// a multiple of 256.
pub fn size_for(length: u64, pooled: bool) -> u64 {
    if pooled {
        length.max(LEAST).next_power_of_two().min(MOST)
    } else {
        length.next_multiple_of(256)
    }
}

/// Resets the letting-go flag when dropped, even while unwinding.
struct LettingGo;

impl Drop for LettingGo {
    /// Lets another thread let copies go.
    fn drop(&mut self) {
        LETTING_GO.store(false, Ordering::Release);
    }
}

/// Lets go, at make `tick` in frame `frame`, of the exact copies that
/// stood two frames unasked and that the table alone holds, once 256 are
/// kept and the tick has come, one thread at a time; the next time waits
/// for half the copies left in makes, at least 256. Their buffers rest in
/// the pool while it has room, until the card has finished the submission
/// after those it may still have; the rest go.
fn let_go(host: &Host, tick: u64, frame: u64) {
    if tick < NEXT_LET_GO.load(Ordering::Relaxed) || LETTING_GO.swap(true, Ordering::AcqRel) {
        return;
    }
    let _reset = LettingGo;
    let gone: Vec<Arc<Copy>> = {
        let mut exact = EXACT.write().unwrap_or_else(PoisonError::into_inner);
        if exact.len() < KEPT {
            return;
        }
        let mut gone = Vec::new();
        exact.retain(|_, kept| {
            let idle = Arc::strong_count(&kept.copy) == 1
                && kept
                    .frame
                    .load(Ordering::Relaxed)
                    .saturating_add(IDLE_FRAMES)
                    <= frame;
            if idle {
                gone.push(Arc::clone(&kept.copy));
            }
            !idle
        });
        let next = u64::try_from((exact.len() / 2).max(KEPT)).unwrap_or(u64::MAX);
        NEXT_LET_GO.store(tick.saturating_add(next), Ordering::Relaxed);
        gone
    };
    let after = host.finished().saturating_add(1);
    let limit = limit();
    let dropped: Vec<Buffer> = {
        let mut pool = POOL.lock().unwrap_or_else(PoisonError::into_inner);
        gone.iter()
            .filter_map(|copy| {
                let dirty = copy.range().1.next_multiple_of(256);
                pool.rest(copy.buffer().clone(), dirty, (frame, after), limit)
            })
            .collect()
    };
    drop((gone, dropped));
}

/// `buffer` with its first `dirty` bytes, at most its own, zeroed where the
/// processor reaches it, so no bytes of the copy before leak into the
/// next.
pub fn zeroed(buffer: Buffer, dirty: u64) -> Buffer {
    if buffer.cpu != 0
        && let Ok(dirty) = usize::try_from(dirty.min(buffer.size))
    {
        let at = std::ptr::with_exposed_provenance_mut::<u8>(buffer.cpu);
        unsafe { at.write_bytes(0, dirty) };
    }
    buffer
}

/// A ready buffer of `size` bytes from the pool, made ready first where
/// its rest is over, the bytes its last copy left zeroed; none when there
/// is none.
fn from_pool(host: &Host, size: u64, frame: u64) -> Option<Buffer> {
    let (buffer, dirty) = {
        let mut pool = POOL.lock().unwrap_or_else(PoisonError::into_inner);
        pool.graduate(frame, host.finished());
        pool.take(size)?
    };
    Some(zeroed(buffer, dirty))
}

/// A new buffer of `size` bytes for exact copies, named, when the PC's
/// memory has room for it and the host makes it.
fn new_buffer(host: &Host, size: u64) -> Option<Buffer> {
    if !crate::resource::room::take_pc(size) {
        return None;
    }
    let buffer = factory::make(host, Kind::Shared, size)?;
    crate::removal::name(&buffer.resource, || {
        format!("exact copy of title memory, {size} bytes")
    });
    Some(buffer)
}

/// The exact copy of `length` bytes from title `address`, made when there
/// is none, its frame noted; none where no exact copy may hold them, the
/// PC's memory has no room for a new buffer, or no buffer can be made. A
/// new copy takes a ready buffer of its size from the pool when there is
/// one; when another thread made the same copy meanwhile, that one is
/// taken, and the buffer had for nothing goes to the pool.
pub fn get_or_make(host: &Host, address: u64, length: u64) -> Option<Arc<Copy>> {
    if !fits(address, length) {
        return None;
    }
    let frame = crate::queue::presents();
    let key = (address, length);
    if let Some(exact) = EXACT
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&key)
    {
        exact.frame.store(frame, Ordering::Relaxed);
        return Some(Arc::clone(&exact.copy));
    }
    let limit = limit();
    let size = size_for(length, limit > 0);
    let tick = TICKS.fetch_add(1, Ordering::Relaxed) + 1;
    let_go(host, tick, frame);
    let pooled = if limit > 0 {
        from_pool(host, size, frame)
    } else {
        None
    };
    let reused = pooled.is_some();
    let buffer = pooled.or_else(|| new_buffer(host, size))?;
    let mut exact = EXACT.write().unwrap_or_else(PoisonError::into_inner);
    if let Some(kept) = exact.get(&key) {
        kept.frame.store(frame, Ordering::Relaxed);
        let copy = Arc::clone(&kept.copy);
        drop(exact);
        let spare =
            POOL.lock()
                .unwrap_or_else(PoisonError::into_inner)
                .rest(buffer, 0, (0, 0), limit);
        drop(spare);
        return Some(copy);
    }
    let copy =
        Arc::new_cyclic(|myself| Copy::new(address, length, (buffer, None), false, myself.clone()));
    exact.insert(
        key,
        Exact {
            copy: Arc::clone(&copy),
            frame: AtomicU64::new(frame),
        },
    );
    let kept = exact.len();
    drop(exact);
    let made = MADE[0].fetch_add(1, Ordering::Relaxed) + 1;
    let from_pool = MADE[1].fetch_add(u64::from(reused), Ordering::Relaxed) + u64::from(reused);
    if made == 1 || made.is_power_of_two() {
        tracing::info!(target: "d3d12", made, from_pool, kept, "exact copies of buffer views made");
    }
    Some(copy)
}

/// The sweep's turn at the pool, spec 01 3.18 step 1: resting buffers
/// whose rest is over made ready, and while the PC is `short` of memory,
/// every ready buffer let go, dropped on the releasing thread.
pub fn trim(host: &Host, short: bool) {
    let frame = crate::queue::presents();
    let drained = {
        let mut pool = POOL.lock().unwrap_or_else(PoisonError::into_inner);
        pool.graduate(frame, host.finished());
        if short { pool.drain() } else { Vec::new() }
    };
    if !drained.is_empty() {
        crate::resource::release::elsewhere(drained);
    }
}

/// Brings the exact copies over title memory `[from, to)` up to date, as
/// a list brings that memory up to date for its commands: the bytes
/// taken.
pub fn refresh_within(from: u64, to: u64) -> u64 {
    let within: Vec<Arc<Copy>> = {
        let exact = EXACT.read().unwrap_or_else(PoisonError::into_inner);
        if exact.is_empty() {
            return 0;
        }
        exact
            .range((from.saturating_sub(MOST), 0)..(to, 0))
            .filter(|((start, length), _)| start.saturating_add(*length) > from)
            .map(|(_, kept)| Arc::clone(&kept.copy))
            .collect()
    };
    within
        .iter()
        .map(|copy| {
            let (start, length) = copy.range();
            copy.refresh(start, length)
        })
        .sum()
}

/// How many exact copies are kept.
pub fn kept() -> usize {
    EXACT.read().unwrap_or_else(PoisonError::into_inner).len()
}

/// How many exact copies are kept and their buffers' bytes.
pub fn totals() -> (u64, u64) {
    EXACT
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .values()
        .fold((0, 0), |(count, bytes), kept| {
            (count + 1, bytes + kept.copy.buffer().size)
        })
}

/// How many buffers rest in the pool and wait there ready, and the bytes
/// of all.
pub fn pooled() -> (usize, usize, u64) {
    POOL.lock().unwrap_or_else(PoisonError::into_inner).counts()
}
