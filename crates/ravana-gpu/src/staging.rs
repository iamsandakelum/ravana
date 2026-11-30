//! Upload memory for texture copies: blocks the CPU writes and the copy
//! queue reads, cut into pieces one after another. A block is cut again
//! only once every piece cut from it went out in a batch the copy queue has
//! passed, so nothing is made per upload and the memory stays bounded. The
//! first two blocks are kept for the run; more are made while memory
//! allows, up to a cap the memory pressure sets, and let go once idle.
//! Blocks lie in video memory the CPU writes through Resizable BAR; one
//! the card refuses for want of memory is asked for again once the idle
//! blocks are let go, then made in system memory unless memory is short,
//! and growth then rests for half a second.

use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE, D3D12_HEAP_TYPE_GPU_UPLOAD,
    D3D12_HEAP_TYPE_UPLOAD, D3D12_RANGE, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COMMON,
    D3D12_RESOURCE_STATE_GENERIC_READ, D3D12_RESOURCE_STATES, ID3D12Device, ID3D12Resource,
};

/// Bytes of a block.
pub(crate) const BLOCK: u64 = 16 << 20;

/// Where a piece may start: copies read placed footprints from multiples
/// of this.
pub(crate) const ALIGNMENT: u64 = 512;

/// Blocks kept for the run whatever the memory.
const KEPT: usize = 2;

/// Blocks in system memory at most, made when the card refuses one.
const SYSTEM_MOST: usize = 2;

/// How long a block past the kept ones may sit unused before it goes.
const IDLE: Duration = Duration::from_secs(2);

/// How long growth rests after a block was refused.
const REST: Duration = Duration::from_millis(500);

/// How long a memory level is used before it is worked out again.
const LEVEL_EVERY: Duration = Duration::from_millis(250);

/// Mebibytes, for the thresholds.
const MIB: u64 = 1 << 20;

/// How short memory is, which caps the blocks made past the kept ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Level {
    /// Memory to spare.
    Fine,
    /// Free memory or the card's budget runs low.
    Tight,
    /// Commit nearly gone, the card at its budget, or memory just refused.
    Critical,
}

impl Level {
    /// The blocks held at most at this level.
    const fn blocks(self) -> usize {
        match self {
            Self::Fine => 8,
            Self::Tight => 4,
            Self::Critical => KEPT,
        }
    }

    /// The level stored as `value`.
    const fn from_u8(value: u8) -> Self {
        match value {
            0 => Self::Fine,
            1 => Self::Tight,
            _ => Self::Critical,
        }
    }
}

/// The memory level last worked out, as a [`Level`]'s index.
static LEVEL: AtomicU8 = AtomicU8::new(0);

/// Milliseconds since [`epoch`] when the level was last worked out, plus
/// one; 0 before the first time.
static LEVEL_AT: AtomicU64 = AtomicU64::new(0);

/// Milliseconds since [`epoch`] until which memory counts as just refused.
static REFUSED_UNTIL: AtomicU64 = AtomicU64::new(0);

/// When the process's clocks for the level started.
fn epoch() -> Instant {
    static EPOCH: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    *EPOCH.get_or_init(Instant::now)
}

/// Milliseconds since [`epoch`].
fn now_ms() -> u64 {
    u64::try_from(epoch().elapsed().as_millis()).unwrap_or(u64::MAX)
}

/// Notes that the PC refused memory just now: memory counts as critical
/// for the next half second.
pub(crate) fn refused_memory() {
    REFUSED_UNTIL.fetch_max(now_ms().saturating_add(500), Ordering::Relaxed);
}

/// How short memory is now: worked out at most every [`LEVEL_EVERY`]
/// from the PC's free memory and commit and the card's use against its
/// budget, and critical while memory was just refused.
pub(crate) fn level() -> Level {
    let now = now_ms();
    if now < REFUSED_UNTIL.load(Ordering::Relaxed) {
        return Level::Critical;
    }
    let at = LEVEL_AT.load(Ordering::Relaxed);
    let every = u64::try_from(LEVEL_EVERY.as_millis()).unwrap_or(u64::MAX);
    if at != 0 && now < (at - 1).saturating_add(every) {
        return Level::from_u8(LEVEL.load(Ordering::Relaxed));
    }
    let was = Level::from_u8(LEVEL.load(Ordering::Relaxed));
    let card = crate::host::host().and_then(crate::host::Host::video_memory);
    let level = ravana_sys::memory::status().map_or(was, |status| {
        judge(
            was,
            status.available_physical,
            status.commit_available,
            card.map(|[local, _]| local),
        )
    });
    LEVEL.store(level as u8, Ordering::Relaxed);
    LEVEL_AT.store(now + 1, Ordering::Relaxed);
    level
}

/// The level after `was` with `ram` bytes of physical memory free, `commit`
/// bytes of commit left and the card's `card` bytes used of its budget:
/// critical under 1.5 GiB of commit or at 97% of the card's budget; tight
/// at 3 GiB of free memory, 4 GiB of commit or 90% of the budget, which
/// clears at 5 GiB and 6 GiB and under 85%.
fn judge(was: Level, ram: u64, commit: u64, card: Option<(u64, u64)>) -> Level {
    let share = |percent: u64| {
        card.is_some_and(|(used, budget)| budget > 0 && used * 100 >= budget * percent)
    };
    if commit < 1536 * MIB || share(97) {
        return Level::Critical;
    }
    let tight = if was == Level::Fine {
        ram <= 3072 * MIB || commit <= 4096 * MIB || share(90)
    } else {
        ram < 5120 * MIB || commit < 6144 * MIB || share(85)
    };
    if tight { Level::Tight } else { Level::Fine }
}

/// A piece of upload memory lent to one copy: the buffer, the piece's
/// first byte in it, its length and where the CPU writes it. It goes back
/// when dropped, at the batch value it was sealed with, if any.
#[derive(Debug)]
pub(crate) struct Piece {
    /// The block's buffer.
    pub(crate) buffer: ID3D12Resource,
    /// The piece's first byte in the buffer.
    pub(crate) offset: u64,
    /// Where the CPU writes it, write-combined.
    cpu: *mut u8,
    /// The block it is cut from.
    block: u64,
    /// The batch that reads it, once sealed.
    sealed: Option<u64>,
}

unsafe impl Send for Piece {}

impl Piece {
    /// Where the CPU writes the piece's first byte. Valid while the piece
    /// lives; the memory is write-combined and never read.
    pub(crate) const fn cpu(&self) -> *mut u8 {
        self.cpu
    }

    /// Notes that the batch of value `value` reads the piece.
    pub(crate) fn seal(&mut self, value: u64) {
        self.sealed = Some(value);
    }
}

impl Drop for Piece {
    /// Gives the piece back to its block.
    fn drop(&mut self) {
        let mut ring = ring();
        if let Some(block) = ring.blocks.iter_mut().find(|block| block.id == self.block) {
            block.open = block.open.saturating_sub(1);
            if let Some(value) = self.sealed {
                block.last = block.last.max(value);
            }
        }
    }
}

/// One block.
#[derive(Debug)]
struct Block {
    /// Its id, never reused.
    id: u64,
    /// The buffer.
    buffer: ID3D12Resource,
    /// Where the CPU writes its first byte.
    cpu: *mut u8,
    /// Bytes cut since it was last reset.
    used: u64,
    /// Pieces lent and not yet given back.
    open: u32,
    /// The highest batch value that read it.
    last: u64,
    /// When a piece was last cut from it.
    touched: Instant,
    /// Whether it lies in system memory.
    system: bool,
}

unsafe impl Send for Block {}

impl Block {
    /// Whether it may be cut again from its start: no piece is lent and
    /// the copy queue has passed every batch that read it.
    fn free(&self) -> bool {
        self.open == 0 && crate::transfer::passed(self.last)
    }

    /// Cuts `bytes` from it.
    fn cut(&mut self, bytes: u64) -> Piece {
        let offset = self.used;
        self.used += bytes;
        self.open += 1;
        self.touched = Instant::now();
        Piece {
            buffer: self.buffer.clone(),
            offset,
            cpu: self
                .cpu
                .wrapping_add(usize::try_from(offset).unwrap_or(usize::MAX)),
            block: self.id,
            sealed: None,
        }
    }
}

/// The blocks and which one pieces are cut from.
#[derive(Debug, Default)]
struct Ring {
    /// The blocks, the kept ones first.
    blocks: Vec<Block>,
    /// The id of the block pieces are cut from.
    current: u64,
    /// The next block's id.
    next_id: u64,
    /// Until when growth rests after a refusal.
    rest_until: Option<Instant>,
    /// Whether the first block's cost was logged.
    told: bool,
}

/// The blocks.
static RING: Mutex<Ring> = Mutex::new(Ring {
    blocks: Vec::new(),
    current: 0,
    next_id: 1,
    rest_until: None,
    told: false,
});

/// The ring, locked.
fn ring() -> MutexGuard<'static, Ring> {
    RING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Blocks refused for want of memory so far, for the heartbeat.
static REFUSED: AtomicU64 = AtomicU64::new(0);

/// A piece of `bytes`, rounded up to [`ALIGNMENT`]: cut from the current
/// block, else from the start of a block nothing reads any more, else from
/// a new block if memory allows. `None` when every block is in use or the
/// piece is larger than a block; the caller then lets a batch pass.
pub(crate) fn take(bytes: u64) -> Option<Piece> {
    let bytes = bytes.max(1).next_multiple_of(ALIGNMENT);
    if bytes > BLOCK {
        return None;
    }
    let mut ring = ring();
    let current = ring.current;
    if let Some(block) = ring
        .blocks
        .iter_mut()
        .find(|block| block.id == current && block.used + bytes <= BLOCK)
    {
        return Some(block.cut(bytes));
    }
    if let Some(block) = ring.blocks.iter_mut().find(|block| block.free()) {
        block.used = 0;
        let piece = block.cut(bytes);
        ring.current = piece.block;
        return Some(piece);
    }
    let id = grow(&mut ring)?;
    ring.current = id;
    let block = ring.blocks.iter_mut().find(|block| block.id == id)?;
    Some(block.cut(bytes))
}

/// Makes a block if the memory level and the rest after a refusal allow:
/// in video memory, asked for again once after idle blocks are let go when
/// refused for want of memory, then in system memory unless memory is
/// critical. The new block's id.
fn grow(ring: &mut Ring) -> Option<u64> {
    let level = level();
    if ring.blocks.len() >= level.blocks().max(KEPT)
        || ring.rest_until.is_some_and(|until| Instant::now() < until)
    {
        return None;
    }
    let device = crate::host::host()?.device();
    let before = (ring.blocks.is_empty() && !ring.told).then(Usage::now);
    let refused = |made: &windows::core::Result<(ID3D12Resource, *mut u8)>| {
        made.as_ref().is_err_and(crate::pressure::out_of_memory)
    };
    let mut made = make(device, D3D12_HEAP_TYPE_GPU_UPLOAD);
    if refused(&made) && let_go(ring, Duration::ZERO) > 0 {
        made = make(device, D3D12_HEAP_TYPE_GPU_UPLOAD);
    }
    let system_held = ring.blocks.iter().filter(|block| block.system).count();
    let mut system = false;
    if made.is_err() && level < Level::Critical && system_held < SYSTEM_MOST {
        made = make(device, D3D12_HEAP_TYPE_UPLOAD);
        system = true;
    }
    match made {
        Ok((buffer, cpu)) => {
            let id = ring.next_id;
            ring.next_id += 1;
            ring.blocks.push(Block {
                id,
                buffer,
                cpu,
                used: 0,
                open: 0,
                last: 0,
                touched: Instant::now(),
                system,
            });
            if let Some(before) = before {
                ring.told = true;
                before.tell(&Usage::now(), system);
            }
            Some(id)
        }
        Err(error) => {
            if crate::pressure::out_of_memory(&error) {
                refused_memory();
            }
            ring.rest_until = Some(Instant::now() + REST);
            let refused = REFUSED.fetch_add(1, Ordering::Relaxed) + 1;
            if refused.is_power_of_two() {
                tracing::warn!(
                    target: "d3d12",
                    %error,
                    refused,
                    blocks = ring.blocks.len(),
                    memory = crate::pressure::figures(),
                    "upload memory for texture copies was refused; copies wait for the blocks there are"
                );
            }
            None
        }
    }
}

/// A mapped buffer of [`BLOCK`] bytes in a heap of type `heap`, and where
/// the CPU writes it.
fn make(
    device: &ID3D12Device,
    heap: D3D12_HEAP_TYPE,
) -> windows::core::Result<(ID3D12Resource, *mut u8)> {
    let properties = D3D12_HEAP_PROPERTIES {
        Type: heap,
        ..Default::default()
    };
    let desc = crate::arena::buffer_desc(BLOCK, D3D12_RESOURCE_FLAG_NONE);
    let state: D3D12_RESOURCE_STATES = if heap == D3D12_HEAP_TYPE_UPLOAD {
        D3D12_RESOURCE_STATE_GENERIC_READ
    } else {
        D3D12_RESOURCE_STATE_COMMON
    };
    let mut resource: Option<ID3D12Resource> = None;
    unsafe {
        device.CreateCommittedResource(
            &raw const properties,
            D3D12_HEAP_FLAG_NONE,
            &raw const desc,
            state,
            None,
            &raw mut resource,
        )
    }?;
    let resource = resource
        .ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_POINTER))?;
    let mut cpu: *mut std::ffi::c_void = std::ptr::null_mut();
    let read = D3D12_RANGE { Begin: 0, End: 0 };
    unsafe { resource.Map(0, Some(&raw const read), Some(&raw mut cpu)) }?;
    if cpu.is_null() {
        return Err(windows::core::Error::from(
            windows::Win32::Foundation::E_POINTER,
        ));
    }
    Ok((resource, cpu.cast()))
}

/// Makes the blocks kept for the run, so uploads have memory however
/// short it runs later; the device's thread calls this once the device
/// exists.
pub(crate) fn warm() {
    let mut ring = ring();
    while ring.blocks.len() < KEPT {
        if grow(&mut ring).is_none() {
            break;
        }
    }
    ring.current = ring.blocks.first().map_or(0, |block| block.id);
}

/// Lets go of the blocks past the kept ones that are free and have been
/// unused for `idle` or longer; how many went.
fn let_go(ring: &mut Ring, idle: Duration) -> usize {
    let before = ring.blocks.len();
    let mut index = 0;
    ring.blocks.retain(|block| {
        index += 1;
        index <= KEPT || !block.free() || block.touched.elapsed() < idle
    });
    if !ring.blocks.iter().any(|block| block.id == ring.current) {
        ring.current = ring.blocks.first().map_or(0, |block| block.id);
    }
    before - ring.blocks.len()
}

/// Lets go of the blocks past the kept ones that are free and idle for
/// [`IDLE`], and of free ones past the cap the memory level sets.
pub(crate) fn trim() {
    let cap = level().blocks().max(KEPT);
    let mut ring = ring();
    let_go(&mut ring, IDLE);
    while ring.blocks.len() > cap {
        let Some(at) = ring
            .blocks
            .iter()
            .enumerate()
            .skip(KEPT)
            .rev()
            .find(|(_, block)| block.free())
            .map(|(at, _)| at)
        else {
            break;
        };
        ring.blocks.remove(at);
    }
    if !ring.blocks.iter().any(|block| block.id == ring.current) {
        ring.current = ring.blocks.first().map_or(0, |block| block.id);
    }
}

/// The blocks held and the most the memory level allows, in bytes.
pub(crate) fn held() -> (u64, u64) {
    let blocks = ring().blocks.len() as u64;
    (blocks * BLOCK, level().blocks().max(KEPT) as u64 * BLOCK)
}

/// Blocks refused for want of memory since this was last asked.
pub(crate) fn refused() -> u64 {
    REFUSED.swap(0, Ordering::Relaxed)
}

/// Memory figures around the first block, which tell what a block of
/// video memory the CPU writes charges the PC.
#[derive(Debug, Clone, Copy)]
struct Usage {
    /// The process's private bytes.
    private: u64,
    /// Commit left on the PC.
    commit: u64,
    /// The card's own memory in use.
    card: u64,
}

impl Usage {
    /// The figures now.
    fn now() -> Self {
        let commit = ravana_sys::memory::status().map_or(0, |status| status.commit_available);
        let card = crate::host::host()
            .and_then(crate::host::Host::video_memory)
            .map_or(0, |[(local, _), _]| local);
        Self {
            private: ravana_sys::memory::process().private,
            commit,
            card,
        }
    }

    /// Logs what the first block cost, from these figures to `after`.
    fn tell(&self, after: &Self, system: bool) {
        tracing::info!(
            target: "d3d12",
            block_mib = BLOCK / MIB,
            system,
            private_mib = format_args!("{} -> {}", self.private / MIB, after.private / MIB),
            free_commit_mib = format_args!("{} -> {}", self.commit / MIB, after.commit / MIB),
            card_mib = format_args!("{} -> {}", self.card / MIB, after.card / MIB),
            "upload memory for texture copies"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::{Level, MIB, judge};

    /// Memory levels follow free memory, commit and the card's budget, and
    /// a tight level clears only well above where it began.
    #[test]
    fn levels() {
        let plenty = 16384 * MIB;
        assert_eq!(judge(Level::Fine, plenty, plenty, None), Level::Fine);
        assert_eq!(judge(Level::Fine, 2048 * MIB, plenty, None), Level::Tight);
        assert_eq!(judge(Level::Tight, 4096 * MIB, plenty, None), Level::Tight);
        assert_eq!(judge(Level::Tight, 8192 * MIB, plenty, None), Level::Fine);
        assert_eq!(
            judge(Level::Fine, plenty, 1024 * MIB, None),
            Level::Critical
        );
        assert_eq!(
            judge(Level::Fine, plenty, plenty, Some((98, 100))),
            Level::Critical
        );
        assert_eq!(
            judge(Level::Fine, plenty, plenty, Some((91, 100))),
            Level::Tight
        );
        assert_eq!(
            judge(Level::Tight, plenty, plenty, Some((86, 100))),
            Level::Tight
        );
        assert_eq!(
            judge(Level::Tight, plenty, plenty, Some((80, 100))),
            Level::Fine
        );
    }
}
