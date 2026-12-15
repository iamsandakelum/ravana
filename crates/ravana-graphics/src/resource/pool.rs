//! Memory for the copies of textures the title fills, cut from blocks
//! made once. A copy made on its own took a committed allocation, its
//! residency and a wait for the card's mappings, some hundreds of
//! microseconds each, so a texture pass made a few dozen a frame where a
//! scene asks thousands as it loads; one cut from a block made resident
//! before takes a placed resource alone. Blocks are 64 MiB in the card's
//! memory (`RAVANA_TEXTURE_BLOCK_MB`, a power of two from 8 to 256) and
//! 16 MiB in the PC's; a copy of more than half a block keeps an
//! allocation of its own, as does one the card renders, holds depth in or
//! writes, one of many samples or with a clear value, and one laid out in
//! a pipe or bank mode. A piece is the tightest free range of the
//! fullest block with one for it at its alignment, so the emptier blocks
//! drain as textures go; unless `RAVANA_POOL_INDEX=0` each block keeps its
//! free ranges by length as well as by start, so that range is found among
//! those near the piece's length, not by looking at every one, and a block
//! with none long enough is passed over. A piece comes back when the last
//! reference to its texture goes, an object the texture holds telling so,
//! and is used again once the card has finished every submission given a
//! value by then, those published to be sent and not yet signalled among them, as
//! a slot or list sent before may still read it; with
//! `RAVANA_POOL_CARD_REST=0`, 2.5 seconds later, as before. Each sweep lets go of the empty blocks past those kept:
//! one, none while the card uses its budget, and in the PC's memory at
//! most 8, 1 while the PC is short and none while its commit is critical;
//! the PC's pool makes 64 blocks at most, a GiB, and none while the PC is
//! short or upload buffers are refused. `RAVANA_TEXTURE_PACK=0` takes the
//! first block with a place instead and keeps 64 empty blocks while the
//! card uses under 85 % of its budget, else 2. A copy the card has no
//! room for takes free space in the card's blocks before the PC's memory.
//! `RAVANA_TEXTURE_POOL=0` gives every copy an allocation of its own
//! again. Textures placed on 4 KiB, those of 128 KiB or less unless
//! `RAVANA_SMALL_TEXTURES=0`, are cut from blocks of their own in the
//! card's memory, as tens of thousands of pieces of a few KiB taken and
//! given back among pieces of megabytes leave free space in which no
//! larger texture fits. With `RAVANA_POOL_BUDGET=1` a card block is made
//! only while the card's use with it stays under its line: past it a copy
//! takes the free space of the blocks there are, and one that finds none
//! is made small, from the levels that fit 256 KiB; a texture that
//! still finds no free piece, a small copy or one with no smaller form as
//! the card levels of streamed textures, has a block made for it all the
//! same, counted, as a texture the title shows, never an allocation of
//! its own, which takes 64 KiB however small the texture. With the memory
//! keeper on (`crate::memory::keeper`), each pool of the card's memory that
//! holds a block and has less than a block's bytes free is made one ahead
//! on the keeper's thread, while the sweep keeps an empty block and one
//! more stays under the card's line, so a texture rarely makes one for
//! itself on the thread that needs it; one that does is counted. With
//! `RAVANA_POOL_GIVE_BACK=1`, while the card stands past its line, each
//! sweep gives back the two emptiest card blocks whose pieces only idle
//! copies hold, those copies let go as the idle sweep lets copies go, so
//! blocks that hold a few stray pieces leave the card rather than stand
//! all but empty. While the card's use stands past the kept textures'
//! target, no higher than the line, unless `RAVANA_POOL_LEAVE=0`, each
//! sweep chooses the emptiest card
//! blocks, half full or less, to leave the card, one for every 128 MiB past
//! it and one more, four a sweep and eight at once at the most, while the
//! free space of the other blocks still holds the reserve the kept textures
//! keep after taking what they hold: no piece is cut from a block leaving,
//! the textures in it move to the others (`super::tokens`, `super::copies`),
//! and it goes once whole, a block not whole within 20 seconds staying and
//! not chosen again for a minute;
//! neither pool keeps an empty block then. Under the target, unless
//! `RAVANA_POOL_TIDY=0`, once more than 256 MiB lie free in the card's
//! blocks and none is leaving, one block half full or less is chosen to
//! leave a sweep on the same terms. So the free space textures leave
//! behind as the game drops them is given back to the card rather than
//! standing in blocks some pieces still hold. While the caches on the card
//! give way (`crate::memory::way`, the texture detail `larp mode`), past the
//! spares' line the card's pools keep no empty block and the keeper makes
//! none ahead that would take the card's use past it, and the emptiest
//! blocks leave from the blocks' line, under the target, on the same terms,
//! what left counted. The meter's longer line tells the blocks and what
//! lies in them. With `RAVANA_HEAPS_UNLOCKED`, on unless 0, the blocks a
//! pool lets go are dropped on the releasing thread once its lock is let
//! go, and a block a texture needs is made with the lock let go, so no
//! texture taking or giving back a piece waits on the pool for the driver
//! to make or free a block.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use ravana_core::switches::{Flag, Number, Rule};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_CPU_PAGE_PROPERTY_NOT_AVAILABLE, D3D12_HEAP_DESC,
    D3D12_HEAP_FLAG_ALLOW_ONLY_NON_RT_DS_TEXTURES, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_CUSTOM,
    D3D12_HEAP_TYPE_DEFAULT, D3D12_MEMORY_POOL_L0, D3D12_RESOURCE_ALIASING_BARRIER,
    D3D12_RESOURCE_ALLOCATION_INFO, D3D12_RESOURCE_BARRIER, D3D12_RESOURCE_BARRIER_0,
    D3D12_RESOURCE_BARRIER_FLAG_NONE, D3D12_RESOURCE_BARRIER_TYPE_ALIASING, D3D12_RESOURCE_DESC,
    D3D12_RESOURCE_STATES, ID3D12Device, ID3D12GraphicsCommandList, ID3D12Heap, ID3D12Pageable,
    ID3D12Resource,
};
use windows::core::{GUID, HRESULT, IUnknown, Interface};

use super::room::now_ms;
use crate::host::Host;
use crate::memory::way::{self, Cache};
use crate::residency;

/// Whether copies are cut from blocks: `RAVANA_TEXTURE_POOL`, on unless 0.
static POOL: Flag = Flag::new("RAVANA_TEXTURE_POOL", Rule::OnUnlessZero);

/// Whether a piece comes from the fullest block with a place for it and
/// the card keeps one empty block, none while it uses its budget:
/// `RAVANA_TEXTURE_PACK`, on unless 0.
static PACK: Flag = Flag::new("RAVANA_TEXTURE_PACK", Rule::OnUnlessZero);

/// The empty blocks the card keeps, its blocks packed, while it uses less
/// than its budget.
const PACKED_KEPT: usize = 1;

/// Whether each block keeps its free ranges by length as well as by start,
/// so a piece's tightest place is found among the ranges near its length
/// and a block with none long enough is passed over: `RAVANA_POOL_INDEX`,
/// on unless 0.
static POOL_INDEX: Flag = Flag::new("RAVANA_POOL_INDEX", Rule::OnUnlessZero);

/// Whether a card block is made only while the card's use with it stays
/// under its line: `RAVANA_POOL_BUDGET`, on unless 0.
#[cfg_attr(
    test,
    expect(dead_code, reason = "tests budget the pool only where a test has it")
)]
static POOL_BUDGET: Flag = Flag::new("RAVANA_POOL_BUDGET", Rule::OnUnlessZero);

/// Whether the tests keep the card's blocks to the budget whatever the
/// switch says.
#[cfg(test)]
pub(crate) static BUDGET_TESTED: AtomicBool = AtomicBool::new(false);

/// Whether the tests have the card's blocks full: no free piece in them
/// and no block made.
#[cfg(test)]
pub(crate) static FULL_TESTED: AtomicBool = AtomicBool::new(false);

/// Whether card blocks are made only under the card's line, as
/// `RAVANA_POOL_BUDGET` says, on unless 0; in tests only as a test has it.
pub fn budget() -> bool {
    #[cfg(test)]
    {
        BUDGET_TESTED.load(Ordering::Relaxed)
    }
    #[cfg(not(test))]
    {
        POOL_BUDGET.on()
    }
}

/// Whether a card block of `size` bytes may be made, the pool's budget
/// `on` or not, with the card's use as far as copies know and its line,
/// `card`: always with the budget off or no line known; else while the use
/// with the block stays at or under the line.
pub const fn block_fits(on: bool, card: (u64, u64), size: u64) -> bool {
    let (used, line) = card;
    !on || line == 0 || used.saturating_add(size) <= line
}

/// Whether a card block may be made now, as [`block_fits`] says with the
/// card's account and the card's block size.
pub fn card_block_fits() -> bool {
    let size = lock(&CARD).block_size();
    block_fits(budget(), super::room::accounts()[0], size)
}

/// Notes a copy made small and apart, the card's blocks having neither a
/// free piece for it nor room for another block under the card's line.
pub fn note_made_small() {
    COUNTS[3].fetch_add(1, Ordering::Relaxed);
}

/// Whether the card's emptiest blocks are given back while the card stands
/// past its line, the idle copies alone holding their pieces let go:
/// `RAVANA_POOL_GIVE_BACK`, on unless 0.
#[cfg_attr(
    test,
    expect(dead_code, reason = "tests give blocks back only where a test has it")
)]
static GIVE_BACK: Flag = Flag::new("RAVANA_POOL_GIVE_BACK", Rule::OnUnlessZero);

/// Whether the tests give blocks back whatever the switch says, taking
/// every copy as idle and no sweep's most.
#[cfg(test)]
pub(crate) static GIVE_BACK_TESTED: AtomicBool = AtomicBool::new(false);

/// Whether the tests cut each texture from a block of its own.
#[cfg(test)]
pub(crate) static FRESH_TESTED: AtomicBool = AtomicBool::new(false);

/// The card blocks a sweep gives back at most, so the copies let go are
/// not all made again at once.
const GIVE_BACK_MOST: usize = 2;

/// The milliseconds and frames a copy stands unasked before it counts as
/// idle for a block given back.
const GIVE_BACK_IDLE: (u64, u64) = (2_000, 60);

/// Whether blocks are given back, as `RAVANA_POOL_GIVE_BACK` says, on
/// unless 0; in tests only as a test has it.
fn give_back_on() -> bool {
    #[cfg(test)]
    {
        GIVE_BACK_TESTED.load(Ordering::Relaxed)
    }
    #[cfg(not(test))]
    {
        GIVE_BACK.on()
    }
}

/// The milliseconds and frames a copy stands unasked before it counts as
/// idle for a block given back, none for a test giving blocks back, and
/// the blocks a sweep gives back at most.
fn give_back_terms() -> ((u64, u64), usize) {
    #[cfg(test)]
    if GIVE_BACK_TESTED.load(Ordering::Relaxed) {
        return ((0, 0), usize::MAX);
    }
    (GIVE_BACK_IDLE, GIVE_BACK_MOST)
}

/// Whether a test cuts the texture it makes from a block of its own.
#[cfg(test)]
fn fresh_block() -> bool {
    FRESH_TESTED.load(Ordering::Relaxed)
}

/// Whether a test cuts the texture it makes from a block of its own: never
/// outside the tests.
#[cfg(not(test))]
const fn fresh_block() -> bool {
    false
}

/// Card blocks textures made for themselves while the memory keeper ran,
/// since the start.
static BY_TEXTURES: AtomicU64 = AtomicU64::new(0);

/// Card blocks textures made for themselves while the memory keeper ran,
/// since the start.
pub fn made_by_textures_while_kept() -> u64 {
    BY_TEXTURES.load(Ordering::Relaxed)
}

/// Whether `pool` holds a block, has less than a block's bytes free, and
/// may make one, the host having refused none lately.
fn short_of_blocks(pool: &'static Mutex<Pool>) -> bool {
    let pool = lock(pool);
    let (blocks, free, _, _) = pool.figures();
    blocks > 0 && free < pool.block_size() && now_ms() >= pool.retry_at
}

/// Makes each pool of the card's memory, the one of textures placed on
/// 4 KiB among them, a block ahead on `host` when it holds a block already,
/// has less than a block's bytes free, the sweep keeps an empty block, and
/// one more block stays under the card's line, and under the spares' line
/// while the caches give way (`crate::memory::way`): the memory keeper's
/// turn (`crate::memory::keeper`). The blocks made. A block a texture made
/// for itself meanwhile may leave one empty block more than the sweep
/// keeps, which it lets go.
pub fn keep_room(host: &Host) -> u64 {
    if !POOL.on() || SPARES.load(Ordering::Relaxed) == 0 {
        return 0;
    }
    let mut made = 0;
    for pool in [&CARD, &SMALL_POOL] {
        if !short_of_blocks(pool) {
            continue;
        }
        let size = lock(pool).block_size();
        if !block_fits(budget(), super::room::accounts()[0], size) || way::near(Cache::Spares, size)
        {
            continue;
        }
        let Some(heap) = make_block(host, size, false) else {
            lock(pool).retry_at = now_ms() + RETRY_MS;
            continue;
        };
        lock(pool).add(heap, size);
        made += 1;
    }
    made
}

/// The card blocks made past the card's line all the same, since the start.
pub fn made_past_line() -> u64 {
    COUNTS[6].load(Ordering::Relaxed)
}

/// The card blocks given back and the copies let go for them, since the
/// start.
pub fn given_back() -> (u64, u64) {
    (
        COUNTS[4].load(Ordering::Relaxed),
        COUNTS[5].load(Ordering::Relaxed),
    )
}

/// The blocks to give back of those `held`, each a pool's index, a block's
/// place and the bytes its pieces hold, given the bytes idle copies hold in
/// each, `idle`: those holding something whose every held byte an idle
/// copy holds, emptiest first, `most` of them at most.
fn chosen(
    held: &[((usize, usize), u64)],
    idle: &HashMap<(usize, usize), u64>,
    most: usize,
) -> Vec<(usize, usize)> {
    let mut found: Vec<(u64, (usize, usize))> = held
        .iter()
        .filter(|&&(at, bytes)| bytes > 0 && idle.get(&at).is_some_and(|&idle| idle >= bytes))
        .map(|&(at, bytes)| (bytes, at))
        .collect();
    found.sort_unstable();
    found.into_iter().take(most).map(|(_, at)| at).collect()
}

/// The card's pool a texture was cut from, its own (0) or that of textures
/// placed on 4 KiB (1), with its piece; none for one of the PC's pool or
/// one made apart.
fn piece_of(texture: &ID3D12Resource) -> Option<(usize, Piece)> {
    let mut size = u32::try_from(size_of::<*mut c_void>()).ok()?;
    let mut object: *mut c_void = std::ptr::null_mut();
    unsafe { texture.GetPrivateData(&KEY, &raw mut size, Some((&raw mut object).cast())) }.ok()?;
    if object.is_null() {
        return None;
    }
    let (pool, piece) = {
        let reclaim = unsafe { &*object.cast::<Reclaim>() };
        (reclaim.pool, reclaim.piece)
    };
    unsafe { release(object) };
    if std::ptr::eq(pool, &raw const CARD) {
        Some((0, piece))
    } else if std::ptr::eq(pool, &raw const SMALL_POOL) {
        Some((1, piece))
    } else {
        None
    }
}

/// The bytes idle copies hold in a block, with those copies and their
/// title textures.
type IdleIn = (u64, Vec<(usize, Arc<super::copies::PcTexture>)>);

/// Gives back, while blocks are given back and the card's use `card`, its
/// bytes used and budget, stands past its line, the emptiest card blocks
/// whose pieces only idle copies hold, two a sweep at most: those copies,
/// unasked two seconds and 60 frames, are let go as the idle sweep lets
/// copies go, so the block is whole once their pieces have rested and goes
/// with the empty blocks past those kept. A copy a slot, list or upload
/// still names is never let go, and its block stays. Counted.
fn give_back(card: Option<(u64, u64)>) {
    let Some((used, budget)) = card else {
        return;
    };
    if !give_back_on() || budget == 0 || used <= super::room::card_line(budget) {
        return;
    }
    let ((idle_ms, idle_frames), most) = give_back_terms();
    let now = now_ms();
    let frame = crate::queue::presents();
    let idle = super::copies::idle(
        now.saturating_sub(idle_ms),
        frame.saturating_sub(idle_frames),
    );
    let mut by_block: HashMap<(usize, usize), IdleIn> = HashMap::new();
    for (resource, copy) in idle {
        if let Some((pool, piece)) = piece_of(copy.texture()) {
            let entry = by_block.entry((pool, piece.block)).or_default();
            entry.0 += piece.len;
            entry.1.push((resource, copy));
        }
    }
    let idle_bytes: HashMap<(usize, usize), u64> = by_block
        .iter()
        .map(|(&at, (bytes, _))| (at, *bytes))
        .collect();
    let held: Vec<((usize, usize), u64)> = [&CARD, &SMALL_POOL]
        .into_iter()
        .enumerate()
        .flat_map(|(index, pool)| {
            lock(pool)
                .held_by_block()
                .into_iter()
                .map(move |(block, bytes)| ((index, block), bytes))
        })
        .collect();
    for at in chosen(&held, &idle_bytes, most) {
        let Some((_, copies)) = by_block.remove(&at) else {
            continue;
        };
        let mut whole = true;
        for (resource, copy) in copies {
            if unsafe { super::copies::let_go(resource, copy) } {
                COUNTS[5].fetch_add(1, Ordering::Relaxed);
            } else {
                whole = false;
            }
        }
        if whole {
            COUNTS[4].fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// Whether a texture of 128 KiB or less at the default 64 KiB placement is
/// placed on 4 KiB where the host allows it and it then takes less, as the
/// title streams tens of thousands of textures smaller than 64 KiB, each
/// taking that at the default, cut in the card's memory from blocks of
/// such textures alone: `RAVANA_SMALL_TEXTURES`, on unless 0.
static SMALL_TEXTURES: Flag = Flag::new("RAVANA_SMALL_TEXTURES", Rule::OnUnlessZero);

/// Whether the tests place small textures on the default placement
/// whatever the switch says.
#[cfg(test)]
pub(crate) static SMALL_OFF_TESTED: AtomicBool = AtomicBool::new(false);

/// The bytes, at the default placement, up to which a texture is placed on
/// 4 KiB where the host allows it.
const SMALL: u64 = 128 << 10;

/// The host's small placement: 4 KiB.
const SMALL_ALIGNMENT: u64 = 4 << 10;

/// Textures placed on 4 KiB since the start.
static SMALL_PLACED: AtomicU64 = AtomicU64::new(0);

/// Textures placed on 4 KiB since the start.
pub fn small_placed() -> u64 {
    SMALL_PLACED.load(Ordering::Relaxed)
}

/// Whether small textures are placed on 4 KiB, as `RAVANA_SMALL_TEXTURES`
/// says, unless a test has them on the default placement.
fn small_textures() -> bool {
    #[cfg(test)]
    if SMALL_OFF_TESTED.load(Ordering::Relaxed) {
        return false;
    }
    SMALL_TEXTURES.on()
}

/// The description and allocation `shape` is placed with on `device`, the
/// default placement's `info` given, and whether that is on 4 KiB: so
/// where small textures are, it takes 128 KiB or less at the default, and
/// the host allows 4 KiB and then gives it fewer bytes; else as it is.
fn small_placement(
    device: &ID3D12Device,
    shape: D3D12_RESOURCE_DESC,
    info: D3D12_RESOURCE_ALLOCATION_INFO,
) -> (D3D12_RESOURCE_DESC, D3D12_RESOURCE_ALLOCATION_INFO, bool) {
    if !small_textures() || info.SizeInBytes > SMALL {
        return (shape, info, false);
    }
    let small = D3D12_RESOURCE_DESC {
        Alignment: SMALL_ALIGNMENT,
        ..shape
    };
    let asked = unsafe { device.GetResourceAllocationInfo(0, std::slice::from_ref(&small)) };
    if asked.Alignment == SMALL_ALIGNMENT && asked.SizeInBytes < info.SizeInBytes {
        SMALL_PLACED.fetch_add(1, Ordering::Relaxed);
        (small, asked, true)
    } else {
        (shape, info, false)
    }
}

/// The MiB of a block in the card's memory, when set to a power of two
/// from 8 to 256: `RAVANA_TEXTURE_BLOCK_MB`.
static BLOCK_MB: Number = Number::new("RAVANA_TEXTURE_BLOCK_MB");

/// The bytes of a block in the card's memory unless set otherwise.
const BLOCK: u64 = 64 << 20;

/// The bytes of a block in the PC's memory.
const PC_BLOCK: u64 = 16 << 20;

/// The empty blocks the card's pool keeps while its use is near its budget.
const SPARE: usize = 2;

/// The empty blocks it keeps while the card uses under 85 % of its budget.
const SPARE_KEPT: usize = 64;

/// The most empty blocks the PC's pool keeps.
const PC_KEPT: usize = 8;

/// The most blocks the PC's pool makes: 64, a GiB, as copies the card read
/// over the bus past that took the memory the PC lacked until the card was
/// lost, at 272 blocks in combined-12 and combined-16.
const PC_MOST: usize = 64;

/// The milliseconds a piece given back rests before it is used again
/// with `RAVANA_POOL_CARD_REST=0`.
const REST_MS: u64 = 2_500;

/// Whether a piece given back rests until the card has finished every
/// submission given a value by then, rather than [`REST_MS`]:
/// `RAVANA_POOL_CARD_REST`, on unless 0.
static CARD_REST: Flag = Flag::new("RAVANA_POOL_CARD_REST", Rule::OnUnlessZero);

/// The milliseconds a pool waits to make a block after the host refused
/// one.
const RETRY_MS: u64 = 500;

/// The empty blocks the card's pool keeps now.
static SPARES: AtomicUsize = AtomicUsize::new(SPARE);

/// The empty blocks the PC's pool keeps now.
static PC_SPARES: AtomicUsize = AtomicUsize::new(PC_KEPT);

/// The private data under which a pooled texture holds its [`Reclaim`].
const KEY: GUID = GUID::from_u128(0x2a6f_93c1_5d0e_4b7a_9c31_e84d_06b2_f5a7);

/// Whether the pools' line was given to the meter.
static TELLING: AtomicBool = AtomicBool::new(false);

/// Blocks made, pieces the host refused a placed texture in, card blocks
/// not made for the card's line, copies made small for it, card blocks
/// given back past it and the copies let go for them, card blocks made
/// past it all the same, card blocks chosen to leave that left, and those
/// given up still holding pieces, since the start.
static COUNTS: [AtomicU64; 9] = [const { AtomicU64::new(0) }; 9];

/// The free ranges of a block, by start, no two touching, and their bytes;
/// by length too unless `RAVANA_POOL_INDEX=0`.
#[derive(Debug)]
pub(crate) struct Ranges {
    /// Each free range's length by its start.
    free: BTreeMap<u64, u64>,
    /// The same ranges by length, where kept.
    lengths: Option<Lengths>,
    /// The bytes free.
    bytes: u64,
}

impl Ranges {
    /// The ranges of a block of `size` bytes, all free, kept by length too
    /// unless `RAVANA_POOL_INDEX=0`.
    pub(crate) fn new(size: u64) -> Self {
        Self::kept(size, POOL_INDEX.on())
    }

    /// The ranges of a block of `size` bytes, all free, kept by length too
    /// when `by_length`.
    fn kept(size: u64, by_length: bool) -> Self {
        let mut ranges = Self {
            free: BTreeMap::new(),
            lengths: by_length.then(Lengths::new),
            bytes: size,
        };
        ranges.insert(0, size);
        ranges
    }

    /// The tightest place for `len` bytes at a multiple of `align`: the
    /// free range with the least left after it, the lowest on a tie; the
    /// range's start and length, and the place. Found by length where the
    /// ranges are kept so, else by looking at each.
    fn place(&self, len: u64, align: u64) -> Option<(u64, u64, u64)> {
        match &self.lengths {
            Some(lengths) => lengths.place(len, align),
            None => self.scan(len, align),
        }
    }

    /// The tightest place for `len` bytes at a multiple of `align`, found
    /// by looking at every free range by start: the one with the least
    /// left after it, the lowest on a tie, an exact fit ending the look;
    /// the range's start and length, and the place.
    fn scan(&self, len: u64, align: u64) -> Option<(u64, u64, u64)> {
        let mut best: Option<(u64, u64, u64, u64)> = None;
        for (&start, &size) in &self.free {
            let at = start.next_multiple_of(align);
            if at + len > start + size {
                continue;
            }
            let left = start + size - at - len;
            if left == 0 {
                return Some((start, size, at));
            }
            if best.is_none_or(|(least, ..)| left < least) {
                best = Some((left, start, size, at));
            }
        }
        best.map(|(_, start, size, at)| (start, size, at))
    }

    /// Takes the tightest place for `len` bytes at a multiple of `align`:
    /// its start.
    pub(crate) fn take(&mut self, len: u64, align: u64) -> Option<u64> {
        let (start, size, at) = self.place(len, align)?;
        self.bytes -= len;
        self.remove(start);
        if at > start {
            self.insert(start, at - start);
        }
        if at + len < start + size {
            self.insert(at + len, start + size - at - len);
        }
        Some(at)
    }

    /// Gives back the `len` bytes at `start`, joined to the free ranges
    /// they touch.
    pub(crate) fn give(&mut self, start: u64, len: u64) {
        self.bytes += len;
        let (mut start, mut len) = (start, len);
        if let Some((&before, &size)) = self.free.range(..start).next_back()
            && before + size == start
        {
            self.remove(before);
            (start, len) = (before, len + size);
        }
        if let Some(size) = self.remove(start + len) {
            len += size;
        }
        self.insert(start, len);
    }

    /// Adds the free range of `len` bytes at `start`, by length too where
    /// kept, in place of one starting there.
    fn insert(&mut self, start: u64, len: u64) {
        let before = self.free.insert(start, len);
        if let Some(lengths) = &mut self.lengths {
            if let Some(before) = before {
                lengths.remove(start, before);
            }
            lengths.insert(start, len);
        }
    }

    /// Takes out the free range at `start`, by length too where kept: its
    /// length; none where no free range starts there.
    fn remove(&mut self, start: u64) -> Option<u64> {
        let len = self.free.remove(&start)?;
        if let Some(lengths) = &mut self.lengths {
            lengths.remove(start, len);
        }
        Some(len)
    }

    /// Whether the whole block of `size` bytes is free.
    pub(crate) fn whole(&self, size: u64) -> bool {
        self.free.get(&0) == Some(&size)
    }

    /// The bytes free.
    pub(crate) const fn bytes(&self) -> u64 {
        self.bytes
    }

    /// The length of the longest free range, 0 for none: kept where the
    /// ranges are kept by length, else found by looking at each.
    fn longest(&self) -> u64 {
        self.lengths.as_ref().map_or_else(
            || self.free.values().copied().max().unwrap_or(0),
            |lengths| lengths.longest,
        )
    }
}

/// A block's free ranges by length, kept beside those by start, with the
/// longest and the low zero bits of their starts.
#[derive(Debug)]
struct Lengths {
    /// Each free range as its length and start.
    ranges: BTreeSet<(u64, u64)>,
    /// The length of the longest free range, 0 for none.
    longest: u64,
    /// The free ranges whose start, not 0, has each count of trailing zero
    /// bits.
    zeros: [u32; 64],
    /// A bit for each count of trailing zero bits some free range's start,
    /// not 0, has.
    seen: u64,
}

impl Lengths {
    /// No ranges.
    const fn new() -> Self {
        Self {
            ranges: BTreeSet::new(),
            longest: 0,
            zeros: [0; 64],
            seen: 0,
        }
    }

    /// Adds the free range of `len` bytes at `start`.
    fn insert(&mut self, start: u64, len: u64) {
        self.ranges.insert((len, start));
        self.longest = self.longest.max(len);
        if start != 0 {
            let zeros = start.trailing_zeros();
            self.zeros[zeros as usize] += 1;
            self.seen |= 1 << zeros;
        }
    }

    /// Takes out the free range of `len` bytes at `start`.
    fn remove(&mut self, start: u64, len: u64) {
        self.ranges.remove(&(len, start));
        if len == self.longest {
            self.longest = self.ranges.last().map_or(0, |&(len, _)| len);
        }
        if start != 0 {
            let zeros = start.trailing_zeros();
            self.zeros[zeros as usize] -= 1;
            if self.zeros[zeros as usize] == 0 {
                self.seen &= !(1 << zeros);
            }
        }
    }

    /// The most bytes a free range lies before the first multiple of
    /// `align` from its start: none where `align` is a power of two every
    /// start is a multiple of, as each start not 0 has as many trailing
    /// zero bits as `align` or more, else under `align`.
    const fn slack(&self, align: u64) -> u64 {
        if align.is_power_of_two() && self.seen & (align - 1) == 0 {
            0
        } else {
            align - 1
        }
    }

    /// The tightest place for `len` bytes at a multiple of `align`, the one
    /// [`Ranges::scan`] finds: of the ranges it fits, the one leaving the
    /// least after it, the lowest start on a tie; its start and length, and
    /// the place. No range shorter than `len` fits, so the walk goes by
    /// length from `len` up, a length's ranges by start. A range lies at
    /// most [`Self::slack`] bytes before its place, so one of `size` bytes
    /// leaves at least `size` less `len` and the slack, its floor: at a
    /// floor past the best's left the walk ends, as no longer range does
    /// better; once the best's left is no more than the floor and the best
    /// starts no later than the range just seen, the rest of that length is
    /// passed over, as they leave no less and start later. An exact fit does
    /// not end the walk: a longer range starting lower may fit exactly after
    /// its padding, and the scan takes the lower. With no slack every range
    /// of `len` bytes or more fits, at its start, leaving its length less
    /// `len`: the first of the walk is the place.
    fn place(&self, len: u64, align: u64) -> Option<(u64, u64, u64)> {
        let slack = self.slack(align);
        let mut walk = self.ranges.range((len, 0)..);
        if slack == 0 {
            return walk.next().map(|&(size, start)| (start, size, start));
        }
        let mut best: Option<(u64, u64, u64, u64)> = None;
        while let Some(&(size, start)) = walk.next() {
            let floor = (size - len).saturating_sub(slack);
            if best.is_some_and(|(least, ..)| floor > least) {
                break;
            }
            let at = start.next_multiple_of(align);
            if at + len <= start + size {
                let left = start + size - at - len;
                if best.is_none_or(|(least, first, ..)| (left, start) < (least, first)) {
                    best = Some((left, start, size, at));
                }
            }
            if best.is_some_and(|(least, first, ..)| least <= floor && first <= start) {
                walk = self.ranges.range((size + 1, 0)..);
            }
        }
        best.map(|(_, start, size, at)| (start, size, at))
    }
}

/// A part of a block: the block's place in its pool, its start and bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Piece {
    /// The block's place.
    block: usize,
    /// Its first byte in the block.
    start: u64,
    /// Its bytes.
    len: u64,
}

/// A piece given back, and when it may be cut again: once the card has
/// finished the submission given the value `stamp`, or with none, at
/// `ready` in milliseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Rest {
    /// The piece.
    piece: Piece,
    /// When it may be cut again by the clock, in milliseconds.
    ready: u64,
    /// The value of the submit fence the card must have finished first.
    stamp: Option<u64>,
}

impl Rest {
    /// Whether it may be cut again at `now`, the card having finished every
    /// submission up to the value `finished`.
    const fn due(&self, now: u64, finished: u64) -> bool {
        match self.stamp {
            Some(stamp) => stamp <= finished,
            None => self.ready <= now,
        }
    }
}

/// A block and its free ranges, its memory a heap but in tests.
#[derive(Debug)]
struct Block<H = ID3D12Heap> {
    /// Its memory.
    heap: H,
    /// What lies free in it.
    free: Ranges,
    /// When it was chosen to leave the card, in milliseconds: no piece is
    /// cut from it then, and it goes once whole; none while it stays.
    leaving: Option<u64>,
    /// When it last stayed after being chosen to leave, in milliseconds; 0
    /// for never.
    stayed: u64,
}

/// The blocks of one memory and the pieces resting before they are used
/// again, their memory heaps but in tests.
#[derive(Debug)]
struct Pool<H = ID3D12Heap> {
    /// The blocks; none where one was let go, its place used again.
    blocks: Vec<Option<Block<H>>>,
    /// The pieces given back, each with when it may be used again.
    resting: VecDeque<Rest>,
    /// The bytes of the pieces resting.
    resting_bytes: u64,
    /// The bytes of the pieces textures hold.
    held: u64,
    /// The bytes of a block; 0 for the card's, as `RAVANA_TEXTURE_BLOCK_MB`
    /// says.
    size: u64,
    /// When the next block may be made after the host refused one.
    retry_at: u64,
    /// The memory of the blocks let go, to drop once the lock is let go.
    gone: Vec<H>,
}

/// What a pool found for a piece.
#[derive(Debug)]
enum Found<H> {
    /// The piece and its block's memory.
    Piece(Piece, H),
    /// No place, and a block may be made for it.
    Room,
    /// No place, and none may be made.
    Nothing,
}

impl<H: Clone> Pool<H> {
    /// An empty pool of blocks of `size` bytes, 0 for the card's.
    const fn new(size: u64) -> Self {
        Self {
            blocks: Vec::new(),
            resting: VecDeque::new(),
            resting_bytes: 0,
            held: 0,
            size,
            retry_at: 0,
            gone: Vec::new(),
        }
    }

    /// The bytes of its blocks.
    fn block_size(&self) -> u64 {
        if self.size != 0 {
            return self.size;
        }
        u64::try_from(BLOCK_MB.get().unwrap_or(0))
            .ok()
            .filter(|mb| mb.is_power_of_two() && (8..=256).contains(mb))
            .map_or(BLOCK, |mb| mb << 20)
    }

    /// A piece of `len` bytes at a multiple of `align` and the block it
    /// lies in, at `now`, keeping `kept` empty blocks: from the first block
    /// staying with a place for it, else, where one may be made, from a
    /// block leaving, which stays then, else from one `make` makes; none
    /// for nothing or more than half a block, or no block with a place and
    /// none made.
    fn take(
        &mut self,
        (len, align): (u64, u64),
        (now, kept): (u64, usize),
        (may_make, make): (bool, impl FnOnce() -> Option<H>),
    ) -> Option<(Piece, H)> {
        match self.find((len, align), (now, kept), may_make) {
            Found::Piece(piece, heap) => Some((piece, heap)),
            Found::Nothing => None,
            Found::Room => {
                let Some(heap) = make() else {
                    self.refused(now);
                    return None;
                };
                self.take_made(heap, len, align)
            }
        }
    }

    /// What [`Pool::take`] finds before it makes a block: a piece from the
    /// first block staying with a place for it, else, where one may be
    /// made, from a block leaving, which stays then; else [`Found::Room`]
    /// where one may be made and the host refused none lately; nothing for
    /// nothing or more than half a block.
    fn find(
        &mut self,
        (len, align): (u64, u64),
        (now, kept): (u64, usize),
        may_make: bool,
    ) -> Found<H> {
        let size = self.block_size();
        if len == 0 || len > size / 2 {
            return Found::Nothing;
        }
        self.reclaim(now, kept, false);
        let found = if fresh_block() {
            None
        } else {
            cut(
                &mut self.blocks,
                (len, align),
                false,
                (PACK.on(), POOL_INDEX.on()),
            )
        };
        let found = found.or_else(|| {
            if !may_make || fresh_block() {
                return None;
            }
            self.take_leaving(len, align)
        });
        match found {
            Some((at, start)) => self
                .held_piece(at, start, len)
                .map_or(Found::Nothing, |(piece, heap)| Found::Piece(piece, heap)),
            None if may_make && now >= self.retry_at => Found::Room,
            None => Found::Nothing,
        }
    }

    /// A piece of `len` bytes at a multiple of `align` from a block over
    /// `heap`, made for it and added in the first place free.
    fn take_made(&mut self, heap: H, len: u64, align: u64) -> Option<(Piece, H)> {
        let size = self.block_size();
        let at = self.add(heap, size);
        let start = self.blocks.get_mut(at)?.as_mut()?.free.take(len, align)?;
        self.held_piece(at, start, len)
    }

    /// The host refused a block at `now`: none is made for [`RETRY_MS`].
    fn refused(&mut self, now: u64) {
        self.retry_at = now + RETRY_MS;
    }

    /// The piece of `len` bytes cut at `start` of the block at `at`, held,
    /// and the block's memory.
    fn held_piece(&mut self, at: usize, start: u64, len: u64) -> Option<(Piece, H)> {
        let heap = self.blocks.get(at)?.as_ref()?.heap.clone();
        self.held += len;
        Some((
            Piece {
                block: at,
                start,
                len,
            },
            heap,
        ))
    }

    /// A piece of `len` bytes at a multiple of `align` from the fullest
    /// block leaving with a place for it, that block staying from then on,
    /// counted: what no other block had room for comes back to a block
    /// leaving before one is made for it. Its place and start.
    fn take_leaving(&mut self, len: u64, align: u64) -> Option<(usize, u64)> {
        let (at, start) = cut(
            &mut self.blocks,
            (len, align),
            true,
            (true, POOL_INDEX.on()),
        )?;
        if let Some(block) = self.blocks.get_mut(at).and_then(Option::as_mut) {
            block.leaving = None;
            block.stayed = now_ms();
        }
        COUNTS[8].fetch_add(1, Ordering::Relaxed);
        Some((at, start))
    }

    /// Adds a block of `size` bytes over `heap`, in the first place free:
    /// its place.
    fn add(&mut self, heap: H, size: u64) -> usize {
        let block = Some(Block {
            heap,
            free: Ranges::new(size),
            leaving: None,
            stayed: 0,
        });
        if let Some(at) = self.blocks.iter().position(Option::is_none) {
            self.blocks[at] = block;
            return at;
        }
        self.blocks.push(block);
        self.blocks.len() - 1
    }

    /// Takes `piece` back at `now`, to rest before it is used again: until
    /// the card has finished every submission given a value by then, or
    /// [`REST_MS`] with `RAVANA_POOL_CARD_REST=0`.
    fn give(&mut self, piece: Piece, now: u64) {
        self.held = self.held.saturating_sub(piece.len);
        self.resting_bytes += piece.len;
        self.resting.push_back(Rest {
            piece,
            ready: now + REST_MS,
            stamp: CARD_REST.on().then(crate::host::numbered),
        });
    }

    /// Frees the pieces that rested long enough by `now`, the card having
    /// finished what they waited for, and lets go of the empty blocks past
    /// `kept` when one became empty or on a `sweep`, every empty block
    /// chosen to leave among them, counted, their memory kept to drop once
    /// the lock is let go ([`unlock`]): the empty blocks let go past `kept`.
    fn reclaim(&mut self, now: u64, kept: usize, sweep: bool) -> usize {
        let size = self.block_size();
        let finished = crate::host::made().map_or(0, Host::finished);
        let mut emptied = false;
        while let Some(&Rest { piece, .. }) =
            self.resting.front().filter(|rest| rest.due(now, finished))
        {
            self.resting.pop_front();
            self.resting_bytes = self.resting_bytes.saturating_sub(piece.len);
            if let Some(block) = self.blocks.get_mut(piece.block).and_then(Option::as_mut) {
                block.free.give(piece.start, piece.len);
                emptied |= block.free.whole(size);
            }
        }
        if !(emptied || sweep) {
            return 0;
        }
        let mut empty = 0;
        let mut left = 0_u64;
        for block in &mut self.blocks {
            let Some(whole) = block.as_ref().filter(|block| block.free.whole(size)) else {
                continue;
            };
            if whole.leaving.is_some() {
                self.gone.extend(block.take().map(|block| block.heap));
                left += 1;
                continue;
            }
            empty += 1;
            if empty > kept {
                self.gone.extend(block.take().map(|block| block.heap));
            }
        }
        if left > 0 {
            COUNTS[7].fetch_add(left, Ordering::Relaxed);
            crate::failure::note(format!(
                "{left} blocks of {} MiB for textures chosen to leave the card let go",
                size >> 20
            ));
        }
        if empty > kept {
            crate::failure::note(format!(
                "{} empty blocks of {} MiB for textures let go",
                empty - kept,
                size >> 20
            ));
        }
        empty.saturating_sub(kept)
    }

    /// Each live block's place and the bytes the pieces textures hold in
    /// it: the block's bytes less those lying free and those resting.
    fn held_by_block(&self) -> Vec<(usize, u64)> {
        let size = self.block_size();
        let mut resting = vec![0_u64; self.blocks.len()];
        for Rest { piece, .. } in &self.resting {
            if let Some(bytes) = resting.get_mut(piece.block) {
                *bytes += piece.len;
            }
        }
        self.blocks
            .iter()
            .zip(resting)
            .enumerate()
            .filter_map(|(at, (block, rests))| {
                let block = block.as_ref()?;
                Some((
                    at,
                    size.saturating_sub(block.free.bytes())
                        .saturating_sub(rests),
                ))
            })
            .collect()
    }

    /// The blocks it has, the bytes they lie free in them, and the bytes
    /// of the pieces textures hold and of those resting.
    fn figures(&self) -> (usize, u64, u64, u64) {
        let live = self.blocks.iter().flatten();
        let blocks = live.clone().count();
        let free = live.map(|block| block.free.bytes).sum();
        (blocks, free, self.held, self.resting_bytes)
    }
}

/// The order the blocks with `free` bytes lying free, none where a block
/// was let go, are tried in for a piece of `len` bytes: by their place;
/// with `pack`, the fullest first, those with fewer free bytes than the
/// piece passed over, a tie by place.
fn order(free: &[Option<u64>], len: u64, pack: bool) -> Vec<usize> {
    let mut order: Vec<(u64, usize)> = free
        .iter()
        .enumerate()
        .filter_map(|(at, bytes)| Some(((*bytes)?, at)))
        .filter(|&(bytes, _)| !pack || bytes >= len)
        .collect();
    if pack {
        order.sort_unstable();
    }
    order.into_iter().map(|(_, at)| at).collect()
}

/// The place and start of a piece of `len` bytes at a multiple of `align`
/// cut from `blocks`, none where a block was let go: of those chosen to
/// leave the card when `leaving`, else of those staying, the first by
/// place with a place for it, or with `pack` the first so in the order
/// [`order`] gives, the fullest first, a tie by place. `indexed`, a block
/// whose longest free range is under `len` is passed over unasked, having
/// no place for the piece, and the next block in that order is found by a
/// look over the blocks rather than a sort; a block that has no place
/// for the piece is left as it was, so the block found is the one the
/// tries in order find.
fn cut<H>(
    blocks: &mut [Option<Block<H>>],
    (len, align): (u64, u64),
    leaving: bool,
    (pack, indexed): (bool, bool),
) -> Option<(usize, u64)> {
    let asked = |block: &Block<H>| {
        block.leaving.is_some() == leaving && (!indexed || block.free.longest() >= len)
    };
    if !pack {
        return blocks.iter_mut().enumerate().find_map(|(at, block)| {
            let block = block.as_mut().filter(|block| asked(block))?;
            Some((at, block.free.take(len, align)?))
        });
    }
    if !indexed {
        let free: Vec<Option<u64>> = blocks
            .iter()
            .map(|block| {
                block
                    .as_ref()
                    .filter(|block| asked(block))
                    .map(|block| block.free.bytes())
            })
            .collect();
        return order(&free, len, true).into_iter().find_map(|at| {
            let block = blocks.get_mut(at)?.as_mut()?;
            Some((at, block.free.take(len, align)?))
        });
    }
    let mut tried: Option<(u64, usize)> = None;
    loop {
        let next = blocks
            .iter()
            .enumerate()
            .filter_map(|(at, block)| {
                let block = block.as_ref().filter(|block| asked(block))?;
                Some((block.free.bytes(), at))
            })
            .filter(|&next| tried.is_none_or(|tried| next > tried))
            .min()?;
        let block = blocks.get_mut(next.1)?.as_mut()?;
        if let Some(start) = block.free.take(len, align) {
            return Some((next.1, start));
        }
        tried = Some(next);
    }
}

/// The card's pool.
static CARD: Mutex<Pool> = Mutex::new(Pool::new(0));

/// The card's pool of textures placed on 4 KiB, apart from the others.
static SMALL_POOL: Mutex<Pool> = Mutex::new(Pool::new(0));

/// The bytes of the small pool's blocks no texture holds, lying free or
/// resting, at the last sweep that held the pool.
static SMALL_FREE: AtomicU64 = AtomicU64::new(0);

/// The bytes of the card pool's blocks no texture holds, lying free or
/// resting, at the last sweep that held the pool.
static CARD_FREE: AtomicU64 = AtomicU64::new(0);

/// The bytes of the card's blocks no texture holds at the last sweep that
/// held their pool, those of textures placed on 4 KiB with them, for
/// Ravana's panels.
pub fn card_free() -> u64 {
    CARD_FREE.load(Ordering::Relaxed) + SMALL_FREE.load(Ordering::Relaxed)
}

/// Whether the PC's pool may make another block with `blocks` made, the PC
/// `short` of memory or not and upload buffers `refused` or not: under its
/// most blocks, the PC not short and no upload buffer refused.
pub const fn pc_grows(blocks: usize, short: bool, refused: bool) -> bool {
    blocks < PC_MOST && !short && !refused
}

/// Whether the PC's pool has made its most blocks, so no copy goes to the
/// PC's memory and the texture pass holds its slots back until it has
/// room on the card.
pub fn pc_capped() -> bool {
    lock(&PC).figures().0 >= PC_MOST
}

/// The PC's pool.
static PC: Mutex<Pool> = Mutex::new(Pool::new(PC_BLOCK));

/// `pool`, locked.
fn lock(pool: &'static Mutex<Pool>) -> MutexGuard<'static, Pool> {
    pool.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Lets go of `held`, a pool's lock, and of the memory of the blocks the
/// pool let go under it: when `unlocked`, on the releasing thread once the
/// lock is let go; else under the lock, as before.
fn unlock<H: Clone + Send + 'static>(mut held: MutexGuard<'_, Pool<H>>, unlocked: bool) {
    let gone = std::mem::take(&mut held.gone);
    if !unlocked {
        drop(gone);
        return;
    }
    let count = u64::try_from(gone.len()).unwrap_or(u64::MAX);
    let bytes = held.block_size().saturating_mul(count);
    drop(held);
    if !gone.is_empty() {
        super::release::elsewhere_bytes(bytes, gone);
    }
}

/// What `work` does with `pool` locked, the memory of the blocks it let go
/// let go as [`unlock`] says.
fn locked<H: Clone + Send + 'static, R>(
    pool: &Mutex<Pool<H>>,
    unlocked: bool,
    work: impl FnOnce(&mut Pool<H>) -> R,
) -> R {
    let mut held = pool.lock().unwrap_or_else(PoisonError::into_inner);
    let done = work(&mut held);
    unlock(held, unlocked);
    done
}

/// The methods of `IUnknown`, in their order.
#[repr(C)]
#[derive(Debug)]
struct Methods {
    /// `QueryInterface`.
    query: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    /// `AddRef`.
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    /// `Release`.
    release: unsafe extern "system" fn(*mut c_void) -> u32,
}

/// The methods every [`Reclaim`] has.
static METHODS: Methods = Methods {
    query,
    add_ref,
    release,
};

/// An object a pooled texture holds, which gives the texture's piece back
/// to its pool when the last reference to the texture, and so to it, goes.
#[repr(C)]
#[derive(Debug)]
struct Reclaim {
    /// Its methods.
    methods: &'static Methods,
    /// The references to it.
    references: AtomicU32,
    /// The piece it gives back.
    piece: Piece,
    /// The pool it gives the piece back to.
    pool: &'static Mutex<Pool>,
}

/// `QueryInterface` of a [`Reclaim`]: itself as `IUnknown`, nothing else.
///
/// # Safety
///
/// `this` is a live [`Reclaim`]; `iid` and `out` are null or valid.
unsafe extern "system" fn query(
    this: *mut c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    const E_POINTER: HRESULT = HRESULT(0x8000_4003_u32.cast_signed());
    const E_NOINTERFACE: HRESULT = HRESULT(0x8000_4002_u32.cast_signed());
    if out.is_null() {
        return E_POINTER;
    }
    let asks_unknown = unsafe { iid.as_ref() }.is_some_and(|iid| *iid == IUnknown::IID);
    if asks_unknown {
        unsafe { add_ref(this) };
        unsafe { out.write(this) };
        return HRESULT(0);
    }
    unsafe { out.write(std::ptr::null_mut()) };
    E_NOINTERFACE
}

/// `AddRef` of a [`Reclaim`].
///
/// # Safety
///
/// `this` is a live [`Reclaim`].
unsafe extern "system" fn add_ref(this: *mut c_void) -> u32 {
    let reclaim = unsafe { &*this.cast::<Reclaim>() };
    reclaim.references.fetch_add(1, Ordering::Relaxed) + 1
}

/// `Release` of a [`Reclaim`]: at the last, the piece back to its pool,
/// and the object freed.
///
/// # Safety
///
/// `this` is a live [`Reclaim`] made by [`hold_piece`].
unsafe extern "system" fn release(this: *mut c_void) -> u32 {
    let reclaim = unsafe { &*this.cast::<Reclaim>() };
    let left = reclaim.references.fetch_sub(1, Ordering::AcqRel) - 1;
    if left == 0 {
        let gone = unsafe { Box::from_raw(this.cast::<Reclaim>()) };
        lock(gone.pool).give(gone.piece, now_ms());
    }
    left
}

/// Makes `texture` give `piece` back to `pool` when the last reference to
/// it goes. A texture that would not hold the object keeps its piece for
/// good.
fn hold_piece(texture: &ID3D12Resource, piece: Piece, pool: &'static Mutex<Pool>) {
    let made = Box::into_raw(Box::new(Reclaim {
        methods: &METHODS,
        references: AtomicU32::new(1),
        piece,
        pool,
    }));
    let object = unsafe { IUnknown::from_raw(made.cast()) };
    if unsafe { texture.SetPrivateDataInterface(&KEY, &object) }.is_err() {
        std::mem::forget(object);
    }
}

/// Whether `texture` was cut from a block.
pub fn pooled(texture: &ID3D12Resource) -> bool {
    let mut size = 0_u32;
    unsafe { texture.GetPrivateData(&KEY, &raw mut size, None) }.is_ok()
}

/// The card's blocks, those of textures placed on 4 KiB with them, the
/// bytes lying free in them, and the bytes of the pieces textures hold and
/// of those resting before reuse.
pub fn card_figures() -> (usize, u64, u64, u64) {
    let (blocks, free, held, resting) = lock(&CARD).figures();
    let (small, small_free, small_held, small_resting) = small_figures();
    (
        blocks + small,
        free + small_free,
        held + small_held,
        resting + small_resting,
    )
}

/// The same of the blocks of textures placed on 4 KiB alone.
pub fn small_figures() -> (usize, u64, u64, u64) {
    lock(&SMALL_POOL).figures()
}

/// The card's pools, its own and that of textures placed on 4 KiB: each
/// one's blocks' bytes, then the bytes of the pieces textures hold, of
/// those lying free and of those resting before reuse.
pub fn card_blocks() -> [(u64, u64, u64, u64); 2] {
    [&CARD, &SMALL_POOL].map(|pool| {
        let pool = lock(pool);
        let (blocks, free, held, resting) = pool.figures();
        let blocks = u64::try_from(blocks).unwrap_or(u64::MAX);
        (
            blocks.saturating_mul(pool.block_size()),
            held,
            free,
            resting,
        )
    })
}

/// The bytes of the PC's pool's blocks, in the PC's memory the card reads.
pub fn pc_blocks() -> u64 {
    let pool = lock(&PC);
    let blocks = u64::try_from(pool.figures().0).unwrap_or(u64::MAX);
    blocks.saturating_mul(pool.block_size())
}

/// The bytes of the card's blocks, those of textures placed on 4 KiB with
/// them, no texture holds and no piece rests in: the card's memory in use
/// that new copies take first, as the reference counts it. Resting pieces
/// are not counted, as they are free only once each has rested.
pub fn card_room() -> u64 {
    [&CARD, &SMALL_POOL]
        .into_iter()
        .map(|pool| {
            let pool = lock(pool);
            let blocks = u64::try_from(pool.blocks.iter().flatten().count()).unwrap_or(u64::MAX);
            blocks
                .saturating_mul(pool.block_size())
                .saturating_sub(pool.held)
                .saturating_sub(pool.resting_bytes)
        })
        .fold(0, u64::saturating_add)
}

/// Whether `texture` was cut from a block of the card's memory: placed in
/// a heap of the card's own, not the PC's, and not an allocation of its
/// own, on which the host refuses an aliasing barrier.
pub fn in_card_block(texture: &ID3D12Resource) -> bool {
    let mut properties = D3D12_HEAP_PROPERTIES::default();
    pooled(texture)
        && unsafe { texture.GetHeapProperties(Some(&raw mut properties), None) }
            .is_ok_and(|()| properties.Type == D3D12_HEAP_TYPE_DEFAULT)
}

/// Records into `list` the aliasing barrier `texture`, cut from a block of
/// the card's memory, takes before its first upload, as its piece may have
/// held another texture before: that one is done with.
pub fn begin_use(list: &ID3D12GraphicsCommandList, texture: &ID3D12Resource) {
    let barrier = D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_ALIASING,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            Aliasing: ManuallyDrop::new(D3D12_RESOURCE_ALIASING_BARRIER {
                pResourceBefore: ManuallyDrop::new(None),
                pResourceAfter: ManuallyDrop::new(Some(texture.clone())),
            }),
        },
    };
    unsafe { list.ResourceBarrier(std::slice::from_ref(&barrier)) };
    let made = ManuallyDrop::into_inner(unsafe { barrier.Anonymous.Aliasing });
    drop(ManuallyDrop::into_inner(made.pResourceAfter));
}

/// Whether copies are cut from blocks.
pub fn on() -> bool {
    POOL.on()
}

/// The heap properties of a block, in the PC's memory when `in_pc`, which
/// the card reads over the bus and no processor maps.
fn properties(in_pc: bool) -> D3D12_HEAP_PROPERTIES {
    if in_pc {
        D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_CUSTOM,
            CPUPageProperty: D3D12_CPU_PAGE_PROPERTY_NOT_AVAILABLE,
            MemoryPoolPreference: D3D12_MEMORY_POOL_L0,
            ..Default::default()
        }
    } else {
        D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_DEFAULT,
            ..Default::default()
        }
    }
}

/// A block of `size` bytes on `host`, in the PC's memory when `in_pc`, for
/// textures only, made resident with the card's mappings waited for, one of
/// the card's given the low residency priority, as textures are what the
/// card best reads from the PC's memory when the system must move some
/// there; none, warned of at powers of two, when the host refuses it.
fn make_block(host: &Host, size: u64, in_pc: bool) -> Option<ID3D12Heap> {
    let device = host.device();
    let description = D3D12_HEAP_DESC {
        SizeInBytes: size,
        Properties: properties(in_pc),
        Alignment: 0,
        Flags: residency::heap_flags(D3D12_HEAP_FLAG_ALLOW_ONLY_NON_RT_DS_TEXTURES),
    };
    let mut heap: Option<ID3D12Heap> = None;
    let created = unsafe { device.CreateHeap(&raw const description, &raw mut heap) };
    let heap = created.ok().and(heap);
    let ready = heap.as_ref().is_some_and(|heap| {
        heap.cast::<ID3D12Pageable>().is_ok_and(|pageable| {
            if !in_pc {
                residency::prioritise(device, &pageable, residency::Priority::Low);
            }
            residency::make_resident(device, &pageable, residency::Maker::Block).is_ok()
        }) && host.mapped().wait(device).is_ok()
    });
    if !ready {
        crate::failure::if_lost(|| format!("making a block of {} MiB for textures", size >> 20));
        tracing::warn!(target: "d3d12", mib = size >> 20, in_pc, "no block of memory for copies of the title's textures");
        return None;
    }
    if in_pc {
        super::room::count_pc(size);
    } else {
        super::room::count_card(size);
    }
    let made = COUNTS[0].fetch_add(1, Ordering::Relaxed) + 1;
    let memory = if in_pc { "PC's" } else { "card's" };
    if let Some(heap) = &heap {
        crate::removal::name(heap, || {
            format!(
                "Ravana's block {made} of {} MiB for textures in the {memory} memory",
                size >> 20
            )
        });
    }
    crate::failure::note(format!(
        "block {made} of {} MiB made for textures in the {memory} memory",
        size >> 20
    ));
    if made.is_power_of_two() {
        tracing::info!(target: "d3d12", made, mib = size >> 20, in_pc, "blocks of memory made for copies of the title's textures");
    }
    if !TELLING.swap(true, Ordering::Relaxed) {
        crate::output::meter::add_speaker(speak);
    }
    heap
}

/// A piece of `pool` as [`Pool::take`] takes it, with `RAVANA_HEAPS_UNLOCKED`
/// the block made for it made with the lock let go and the blocks let go
/// dropped after it.
fn take_piece(
    pool: &'static Mutex<Pool>,
    (len, align): (u64, u64),
    times: (u64, usize),
    (may_make, make): (bool, impl FnOnce() -> Option<ID3D12Heap>),
) -> Option<(Piece, ID3D12Heap)> {
    if !super::release::unlocked() {
        return locked(pool, false, |pool| {
            pool.take((len, align), times, (may_make, make))
        });
    }
    match locked(pool, true, |pool| pool.find((len, align), times, may_make)) {
        Found::Piece(piece, heap) => Some((piece, heap)),
        Found::Nothing => None,
        Found::Room => {
            let Some(heap) = make() else {
                locked(pool, true, |pool| pool.refused(times.0));
                return None;
            };
            locked(pool, true, |pool| pool.take_made(heap, len, align))
        }
    }
}

/// A texture of `shape` in `state`, cut from a block of `pool`, in the
/// PC's memory when `in_pc`, on `host`, or of the card's blocks of
/// textures placed on 4 KiB when it is one; a block made for it when none
/// has a place and `grow`. None when copies are not cut from blocks, the
/// texture takes more than half a block, no block has a place and none is
/// made, or the host refuses the placed texture, said at powers of two.
fn texture_in(
    host: &Host,
    (pool, in_pc, grow): (&'static Mutex<Pool>, bool, bool),
    shape: &D3D12_RESOURCE_DESC,
    state: D3D12_RESOURCE_STATES,
) -> Option<ID3D12Resource> {
    if !POOL.on() {
        return None;
    }
    let device = host.device();
    let shape = D3D12_RESOURCE_DESC {
        Alignment: 0,
        ..*shape
    };
    let info = unsafe { device.GetResourceAllocationInfo(0, std::slice::from_ref(&shape)) };
    if info.SizeInBytes == u64::MAX {
        return None;
    }
    let (shape, info, small) = small_placement(device, shape, info);
    let pool = if small && !in_pc { &SMALL_POOL } else { pool };
    #[cfg(test)]
    if !in_pc && FULL_TESTED.load(Ordering::Relaxed) {
        return None;
    }
    let now = now_ms();
    let kept = if in_pc { &PC_SPARES } else { &SPARES }.load(Ordering::Relaxed);
    let (size, blocks) = {
        let pool = lock(pool);
        (pool.block_size(), pool.figures().0)
    };
    let grows =
        grow && (!in_pc || pc_grows(blocks, super::room::short(), super::room::uploads_refused()));
    let past = !in_pc && !block_fits(budget(), super::room::accounts()[0], size);
    let may_pass = !super::copies::pool_only();
    let new_block = || {
        let made = make_block(host, size, in_pc);
        if past && made.is_some() {
            COUNTS[6].fetch_add(1, Ordering::Relaxed);
        }
        if made.is_some() && !in_pc && crate::memory::keeper::on() {
            BY_TEXTURES.fetch_add(1, Ordering::Relaxed);
        }
        made
    };
    let taken = take_piece(
        pool,
        (info.SizeInBytes, info.Alignment.max(1)),
        (now, kept),
        (grows && (!past || may_pass), new_block),
    );
    if !in_pc && crate::memory::keeper::on() && short_of_blocks(pool) {
        crate::memory::keeper::wake();
    }
    let Some((piece, heap)) = taken else {
        if grows && past && !may_pass {
            COUNTS[2].fetch_add(1, Ordering::Relaxed);
        }
        return None;
    };
    let mut made: Option<ID3D12Resource> = None;
    let created = unsafe {
        device.CreatePlacedResource(
            &heap,
            piece.start,
            &raw const shape,
            state,
            None,
            &raw mut made,
        )
    };
    if let (Ok(()), Some(texture)) = (created, &made) {
        hold_piece(texture, piece, pool);
        return made;
    }
    lock(pool).give(piece, now);
    let refused = COUNTS[1].fetch_add(1, Ordering::Relaxed) + 1;
    if refused.is_power_of_two() {
        tracing::warn!(target: "d3d12", refused, bytes = info.SizeInBytes, width = shape.Width, height = shape.Height, format = shape.Format.0, in_pc, "a copy of a title texture could not be placed in a block");
    }
    None
}

/// A texture of `shape` in `state` cut from a block of the card's memory
/// on `host`, a block made when none has a place; none where copies are
/// not cut from blocks, the texture takes more than half a block, no block
/// is made, or the host refuses the placed texture.
pub fn texture(
    host: &Host,
    shape: &D3D12_RESOURCE_DESC,
    state: D3D12_RESOURCE_STATES,
) -> Option<ID3D12Resource> {
    texture_in(host, (&CARD, false, true), shape, state)
}

/// The same in free space of the card's blocks made already, none made
/// for it, so the card's memory in use does not grow: for a copy the card
/// has no room for, before the PC's memory.
pub fn texture_in_holes(
    host: &Host,
    shape: &D3D12_RESOURCE_DESC,
    state: D3D12_RESOURCE_STATES,
) -> Option<ID3D12Resource> {
    texture_in(host, (&CARD, false, false), shape, state)
}

/// The same cut from a block of the PC's memory, which the card reads
/// over the bus.
pub fn texture_pc(
    host: &Host,
    shape: &D3D12_RESOURCE_DESC,
    state: D3D12_RESOURCE_STATES,
) -> Option<ID3D12Resource> {
    texture_in(host, (&PC, true, true), shape, state)
}

/// Sets the empty blocks each pool keeps from the card's `use` and
/// `budget`, when read, and whether the PC is `short` of memory, and frees
/// the rested pieces and lets go of the empty blocks past those kept, as a
/// sweep does once a second, noting what lies free in the card's blocks,
/// and counting the card's blocks let go while its spares give way
/// (`crate::memory::way`); a pool another thread holds is left for the
/// next.
pub fn sweep(card: Option<(u64, u64)>, short: bool) -> Vec<Spot> {
    let (kept, pc_kept) = kept_for(card, short, super::room::critical(), PACK.on());
    SPARES.store(kept, Ordering::Relaxed);
    PC_SPARES.store(pc_kept, Ordering::Relaxed);
    let giving = card.is_some_and(|(used, budget)| way::gives_way(Cache::Spares, used, budget));
    let now = now_ms();
    let unlocked = super::release::unlocked();
    for (pool, free) in [(&CARD, &CARD_FREE), (&SMALL_POOL, &SMALL_FREE)] {
        if let Ok(mut pool) = pool.try_lock() {
            let gone = u64::try_from(pool.reclaim(now, kept, true)).unwrap_or(u64::MAX);
            if giving {
                way::gave(Cache::Spares, gone, gone.saturating_mul(pool.block_size()));
            }
            let (_, lying, _, resting) = pool.figures();
            free.store(lying + resting, Ordering::Relaxed);
            unlock(pool, unlocked);
        }
    }
    if let Ok(mut pool) = PC.try_lock() {
        pool.reclaim(now, pc_kept, true);
        unlock(pool, unlocked);
    }
    give_back(card);
    leave(card, now)
}

/// Whether the emptiest card blocks leave the card while its use stands
/// past the kept textures' target: `RAVANA_POOL_LEAVE`, on unless 0.
static POOL_LEAVE: Flag = Flag::new("RAVANA_POOL_LEAVE", Rule::OnUnlessZero);

/// Whether a block leaves under the kept textures' target too while more
/// than [`TIDY_ROOM`] lie free in the card's blocks: `RAVANA_POOL_TIDY`, on
/// unless 0.
static POOL_TIDY: Flag = Flag::new("RAVANA_POOL_TIDY", Rule::OnUnlessZero);

/// The bytes lying free in the card's blocks past which one leaves under
/// the target: four blocks of the default size.
pub const TIDY_ROOM: u64 = 256 << 20;

/// How long a block chosen to leave may take to empty before it stays
/// after all, a copy in use or a texture that cannot move holding a piece
/// of it, in milliseconds.
const LEAVE_FOR_MS: u64 = 20_000;

/// The blocks chosen to leave in one sweep at most, so the textures moved
/// out of them are not all copied at once: one for every 128 MiB the card's
/// use stands past its target and one more, four at the most.
const LEAVE_EACH: usize = 4;

/// The bytes past the target each further block chosen in a sweep stands
/// for.
const LEAVE_STEP: u64 = 128 << 20;

/// The blocks leaving at once at most.
const LEAVING_MOST: usize = 8;

/// How long a block that stayed after being chosen to leave is not chosen
/// again, in milliseconds, as what kept it is likely to keep it still.
const STAYED_FOR_MS: u64 = 60_000;

/// The blocks to choose in one sweep with the card's use `over` bytes past
/// its target: one for every 128 MiB and one more, four at the most.
pub fn leave_each(over: u64) -> usize {
    usize::try_from(over / LEAVE_STEP)
        .unwrap_or(LEAVE_EACH)
        .saturating_add(1)
        .min(LEAVE_EACH)
}

/// Where a texture cut from the card's blocks lies: its pool, the card's
/// own (0) or that of textures placed on 4 KiB (1), and its block's place.
pub type Spot = (usize, usize);

/// A block that may be chosen to leave: where it is, the bytes its pieces
/// hold and the bytes lying free in it.
pub type Candidate = (Spot, u64, u64);

/// The blocks to choose in one sweep: [`leave_each`] of `past`, the bytes
/// the card's use stands past its target, when it does, as many as
/// `leaving` now allow; else with `tidy` one while none is leaving and more
/// than [`TIDY_ROOM`] lie free in the card's blocks, `lying`; else none.
pub fn leave_most(past: Option<u64>, lying: u64, leaving: usize, tidy: bool) -> usize {
    match past {
        Some(past) => leave_each(past).min(LEAVING_MOST.saturating_sub(leaving)),
        None => usize::from(tidy && leaving == 0 && lying > TIDY_ROOM),
    }
}

/// The card's pool a texture was cut from and its block's place; none for
/// one of the PC's pool or one made apart.
pub fn spot_of(texture: &ID3D12Resource) -> Option<Spot> {
    piece_of(texture).map(|(pool, piece)| (pool, piece.block))
}

/// Whether a card using `used` bytes of `budget` stands past the kept
/// textures' target ([`way::aims`]), where the card's blocks keep no empty
/// one, its kept heaps of buffers one each, and its emptiest blocks leave.
pub fn over(used: u64, budget: u64) -> bool {
    budget > 0 && used > way::aims(budget).0
}

/// The use past which the emptiest blocks leave a card of `budget` bytes:
/// the kept textures' target, or the blocks' line under it while the caches
/// give way (`crate::memory::way`).
pub fn leave_line(budget: u64) -> u64 {
    let target = way::aims(budget).0;
    way::line_on(Cache::Blocks, budget).map_or(target, |line| line.min(target))
}

/// Of `candidates`, the blocks to leave, the emptiest first: each taken
/// while the bytes lying free in its pool's blocks, `free` by pool, less
/// those lying in it and those its pieces hold, which move to that pool's
/// other blocks, are none short, and the bytes lying free in both pools
/// less the same still leave `reserve` free; `most` at most.
pub fn to_leave(
    mut candidates: Vec<Candidate>,
    mut free: [u64; 2],
    reserve: u64,
    most: usize,
) -> Vec<Spot> {
    candidates.sort_by_key(|&(spot, held, _)| (held, spot));
    let mut chosen = Vec::new();
    for ((pool, at), held, lying) in candidates {
        if chosen.len() >= most {
            break;
        }
        let Some(own) = free.get(pool).copied() else {
            continue;
        };
        let other = free.iter().sum::<u64>().saturating_sub(own);
        let after = own
            .checked_sub(lying)
            .and_then(|left| left.checked_sub(held));
        if let Some(after) = after.filter(|&after| after.saturating_add(other) >= reserve) {
            free[pool] = after;
            chosen.push((pool, at));
        }
    }
    chosen
}

impl Pool {
    /// The blocks that may leave at `now`, as pool `index`: those not
    /// leaving, not whole and not staying for the last minute after being
    /// chosen, whose pieces hold half the block or less, each with the bytes
    /// its pieces hold and those lying free in it; and the bytes lying free
    /// in the blocks that stay.
    fn candidates(&self, index: usize, now: u64) -> (Vec<Candidate>, u64) {
        let size = self.block_size();
        let held: HashMap<usize, u64> = self.held_by_block().into_iter().collect();
        let mut found = Vec::new();
        let mut free = 0_u64;
        for (at, block) in self.blocks.iter().enumerate() {
            let Some(block) = block.as_ref().filter(|block| block.leaving.is_none()) else {
                continue;
            };
            if block.free.whole(size) {
                continue;
            }
            let lying = block.free.bytes();
            free = free.saturating_add(lying);
            let bytes = held.get(&at).copied().unwrap_or(0);
            let rested = block.stayed == 0 || now >= block.stayed.saturating_add(STAYED_FOR_MS);
            if rested && bytes.saturating_mul(2) <= size {
                found.push(((index, at), bytes, lying));
            }
        }
        (found, free)
    }

    /// Chooses block `at` to leave at `now`.
    fn mark(&mut self, at: usize, now: u64) {
        if let Some(block) = self.blocks.get_mut(at).and_then(Option::as_mut) {
            block.leaving = Some(now);
        }
    }

    /// The blocks chosen to leave [`LEAVE_FOR_MS`] or more before `now`
    /// stay after all: how many.
    fn expire(&mut self, now: u64) -> u64 {
        let mut stayed = 0;
        for block in self.blocks.iter_mut().flatten() {
            if block
                .leaving
                .is_some_and(|since| now >= since.saturating_add(LEAVE_FOR_MS))
            {
                block.leaving = None;
                block.stayed = now;
                stayed += 1;
            }
        }
        stayed
    }

    /// The places of the blocks leaving.
    fn leaving(&self) -> Vec<usize> {
        self.blocks
            .iter()
            .enumerate()
            .filter(|(_, block)| block.as_ref().is_some_and(|block| block.leaving.is_some()))
            .map(|(at, _)| at)
            .collect()
    }
}

/// Chooses, while the card's use `card`, its bytes used and budget, stands
/// past the line blocks leave from ([`leave_line`]), the kept textures'
/// target or the blocks' line under it while the caches give way, the
/// card's blocks to leave at `now`, [`to_leave`] choosing them,
/// [`leave_each`] a sweep and eight leaving at once at most, and under that
/// line with `RAVANA_POOL_TIDY` one a sweep while more than [`TIDY_ROOM`]
/// lie free in them and none is leaving ([`leave_most`]): no piece is cut
/// from them from then on, the textures in them move to the other blocks,
/// and each goes once whole; one not whole in 20 seconds stays, counted.
/// Those chosen past the blocks' line and under the target are counted as
/// the blocks giving way, with the bytes lying free in them. Every block
/// leaving now, for the textures in them to move.
fn leave(card: Option<(u64, u64)>, now: u64) -> Vec<Spot> {
    let pools = [&CARD, &SMALL_POOL];
    let stayed: u64 = pools.iter().map(|pool| lock(pool).expire(now)).sum();
    if stayed > 0 {
        COUNTS[8].fetch_add(stayed, Ordering::Relaxed);
        tracing::info!(target: "d3d12", stayed, "blocks of textures chosen to leave the card stay, pieces still held in them");
    }
    let leaving: usize = pools.iter().map(|pool| lock(pool).leaving().len()).sum();
    let known = card.filter(|_| POOL_LEAVE.on());
    let past = known.filter(|&(used, budget)| budget > 0 && used > leave_line(budget));
    let tidy = POOL_TIDY.on();
    if let Some((used, budget)) = known
        && leaving < LEAVING_MOST
        && (past.is_some() || (tidy && leaving == 0))
    {
        let mut candidates = Vec::new();
        let mut free = [0_u64; 2];
        for (index, pool) in pools.iter().enumerate() {
            let (found, lying) = lock(pool).candidates(index, now);
            candidates.extend(found);
            free[index] = lying;
        }
        let (target, reserve) = way::aims(budget);
        let line = leave_line(budget);
        let most = leave_most(
            past.map(|_| used.saturating_sub(line)),
            free.iter().sum(),
            leaving,
            tidy,
        );
        let lying: HashMap<Spot, u64> = candidates
            .iter()
            .map(|&(spot, _, lying)| (spot, lying))
            .collect();
        let chosen = to_leave(candidates, free, reserve, most);
        for &(index, at) in &chosen {
            lock(pools[index]).mark(at, now);
        }
        let giving = past.is_some() && used <= target;
        if giving {
            let count = u64::try_from(chosen.len()).unwrap_or(u64::MAX);
            let bytes = chosen.iter().filter_map(|spot| lying.get(spot)).sum();
            way::gave(Cache::Blocks, count, bytes);
        }
        if !chosen.is_empty() {
            tracing::info!(target: "d3d12", chosen = chosen.len(), leaving = leaving + chosen.len(), used_mib = used >> 20, target_mib = target >> 20, line_mib = line >> 20, free_mib = free[0] >> 20, small_free_mib = free[1] >> 20, reserve_mib = reserve >> 20, under_target = used <= target, giving_way = giving, "blocks of textures chosen to leave the card, their textures moved to the other blocks");
        }
    }
    pools
        .iter()
        .enumerate()
        .flat_map(|(index, pool)| lock(pool).leaving().into_iter().map(move |at| (index, at)))
        .collect()
}

/// Chooses the block at `spot` to leave when `leaving`, else has it stay,
/// for a test of what moves out of a block leaving the card.
#[cfg(test)]
pub(crate) fn leaving_tested(spot: Spot, leaving: bool) {
    let pool = if spot.0 == 0 { &CARD } else { &SMALL_POOL };
    let mut pool = lock(pool);
    if let Some(block) = pool.blocks.get_mut(spot.1).and_then(Option::as_mut) {
        block.leaving = leaving.then(now_ms);
    }
}

/// The card's blocks leaving now.
pub fn leaving_now() -> u64 {
    [&CARD, &SMALL_POOL]
        .iter()
        .map(|pool| u64::try_from(lock(pool).leaving().len()).unwrap_or(0))
        .sum()
}

/// The card's blocks that left once chosen, and those that stayed still
/// holding pieces, since the start.
pub fn left() -> (u64, u64) {
    (
        COUNTS[7].load(Ordering::Relaxed),
        COUNTS[8].load(Ordering::Relaxed),
    )
}

/// What one card pool's blocks hold, for the ledger of allocations.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Held {
    /// The live blocks.
    pub blocks: u64,
    /// Blocks by the share of their bytes pieces hold: under a tenth, a
    /// quarter, a half, three quarters, and the rest.
    pub filled: [u64; 5],
    /// The largest free range of any block, and the largest free ranges
    /// of all summed.
    pub largest: (u64, u64),
    /// Blocks holding a piece of a copy in use, of levels only the card
    /// holds, only pieces of idle copies, and pieces nothing counted holds.
    pub kinds: [u64; 4],
    /// The bytes of the pieces idle copies, copies in use and levels hold,
    /// and those nothing counted holds.
    pub bytes: [u64; 4],
}

/// The share bounds of [`Held::filled`], in hundredths.
const FILLED_BOUNDS: [u64; 4] = [10, 25, 50, 75];

/// What the card's own pool's blocks and those of textures placed on
/// 4 KiB hold, each a [`Held`], with the textures holding their pieces
/// `holders`; and the bytes of levels only the card holds in each pool's
/// blocks and elsewhere.
pub fn held_by(
    holders: &[(Arc<super::copies::PcTexture>, super::copies::Holder)],
) -> ([Held; 2], [u64; 3]) {
    use super::copies::Holder;
    let mut owned: HashMap<(usize, usize), [u64; 3]> = HashMap::new();
    let mut levels = [0_u64; 3];
    for (copy, holder) in holders {
        let found = piece_of(copy.texture());
        if *holder == Holder::CardLevels {
            let at = found.as_ref().map_or(2, |&(pool, _)| pool);
            levels[at] += copy.bytes();
        }
        let Some((pool, piece)) = found else {
            continue;
        };
        let column = match holder {
            Holder::IdleCopy => 0,
            Holder::BusyCopy => 1,
            Holder::CardLevels => 2,
        };
        owned.entry((pool, piece.block)).or_default()[column] += piece.len;
    }
    let pools = [&CARD, &SMALL_POOL];
    let held = std::array::from_fn(|index| {
        let pool = lock(pools[index]);
        let size = pool.block_size();
        let by_block: HashMap<usize, u64> = pool.held_by_block().into_iter().collect();
        let mut held = Held::default();
        for (at, block) in pool.blocks.iter().enumerate() {
            let Some(block) = block else {
                continue;
            };
            held.blocks += 1;
            let bytes = by_block.get(&at).copied().unwrap_or(0);
            let share = bytes.saturating_mul(100) / size.max(1);
            let bin = FILLED_BOUNDS
                .iter()
                .position(|&bound| share < bound)
                .unwrap_or(FILLED_BOUNDS.len());
            held.filled[bin] += 1;
            let largest = block.free.longest();
            held.largest.0 = held.largest.0.max(largest);
            held.largest.1 += largest;
            let [idle, busy, level] = owned.get(&(index, at)).copied().unwrap_or_default();
            let counted = idle + busy + level;
            held.bytes[0] += idle;
            held.bytes[1] += busy;
            held.bytes[2] += level;
            held.bytes[3] += bytes.saturating_sub(counted);
            let kind = if busy > 0 {
                0
            } else if level > 0 {
                1
            } else if idle > 0 && idle >= bytes {
                2
            } else if bytes > counted {
                3
            } else {
                continue;
            };
            held.kinds[kind] += 1;
        }
        held
    });
    (held, levels)
}

/// The empty blocks the card's pool and the PC's keep, by the card's use
/// and budget when read, whether the PC is `short` of memory, whether its
/// commit is `critical` and whether the card's blocks are packed: the
/// card 64 while it uses under 85 % of its budget, else 2, or packed one,
/// none while its use stands past the kept textures' target, and none
/// past the spares' line while the caches give way (`crate::memory::way`);
/// the PC as many as the card's unpacked up to 8, 1 while short and none
/// while critical.
pub(crate) fn kept_for(
    card: Option<(u64, u64)>,
    short: bool,
    critical: bool,
    pack: bool,
) -> (usize, usize) {
    let spare = match card {
        Some((used, budget)) if u128::from(used) * 100 < u128::from(budget) * 85 => SPARE_KEPT,
        _ => SPARE,
    };
    let kept = match card {
        Some((used, budget)) if pack && over(used, budget) => 0,
        Some((used, budget)) if way::gives_way(Cache::Spares, used, budget) => 0,
        _ if pack => PACKED_KEPT,
        _ => spare,
    };
    let pc_kept = if critical {
        0
    } else if short {
        1
    } else {
        PC_KEPT.min(spare)
    };
    (kept, pc_kept)
}

/// Tells, on the meter's longer lines, each pool's blocks and the MiB its
/// textures hold, lying free in its blocks and resting before reuse, with
/// the card blocks not made for the card's line and the copies made small
/// and apart for it, the card blocks given back past it with the copies
/// let go for them, and the card blocks chosen to leave that left and that
/// stayed, since the start.
fn speak(_frames: u64, long: bool) {
    if !long {
        return;
    }
    let (blocks, free, held, resting) = lock(&CARD).figures();
    let (small_blocks, small_free, small_held, small_resting) = small_figures();
    let (pc_blocks, pc_free, pc_held, pc_resting) = lock(&PC).figures();
    let levels_apart = super::copies::totals().card_levels_apart;
    tracing::info!(
        target: "d3d12",
        blocks,
        held_mib = held >> 20,
        free_mib = free >> 20,
        resting_mib = resting >> 20,
        small_blocks,
        small_held_mib = small_held >> 20,
        small_free_mib = small_free >> 20,
        small_resting_mib = small_resting >> 20,
        pc_blocks,
        pc_held_mib = pc_held >> 20,
        pc_free_mib = pc_free >> 20,
        pc_resting_mib = pc_resting >> 20,
        refused_for_line = COUNTS[2].load(Ordering::Relaxed),
        made_small_for_line = COUNTS[3].load(Ordering::Relaxed),
        made_past_line = COUNTS[6].load(Ordering::Relaxed),
        card_levels_apart = levels_apart.0,
        card_levels_apart_mib = levels_apart.1 >> 20,
        blocks_given_back = COUNTS[4].load(Ordering::Relaxed),
        copies_let_go_for_room = COUNTS[5].load(Ordering::Relaxed),
        blocks_left = COUNTS[7].load(Ordering::Relaxed),
        blocks_stayed = COUNTS[8].load(Ordering::Relaxed),
        "blocks of memory the copies of the title's textures are cut from"
    );
}

#[cfg(test)]
mod tests;
