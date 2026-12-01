//! Video memory blocks PC textures are placed in: 64 MiB heaps handed out
//! in pieces, cut from the fullest block a piece fits in, so a texture is
//! made in microseconds instead of the third of a millisecond a committed
//! one takes, and blocks empty as a whole. Textures are placed at a
//! multiple of 64 KiB, which the card maps whole, and small ones, whose
//! first level takes 64 KiB or less, at 4 KiB in blocks of their own, as
//! the card maps a block in pages of one size or the other; with
//! `RAVANA_SMALL_TEXTURES=0` small ones are placed at 64 KiB too. Textures
//! that may be let go live apart from those kept for good. Render targets
//! and depth buffers are committed.
//!
//! A block is made not resident and made resident by Windows on a thread
//! of its own, which keeps spare blocks ahead of need; it is cut only once
//! a round has mapped it and every queue has passed the work submitted
//! before it, so no list already on the card meets it unmapped. A piece
//! comes back when its texture goes and is handed out again once the GPU
//! has passed the work submitted until then; a block left empty beyond
//! the spares goes back to Windows.

use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, Once, OnceLock, PoisonError};
use std::time::Duration;

use windows::Win32::Foundation::HANDLE;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_BARRIER_LAYOUT, D3D12_BARRIER_LAYOUT_COMMON, D3D12_FENCE_FLAG_NONE, D3D12_HEAP_DESC,
    D3D12_HEAP_FLAG_ALLOW_ONLY_NON_RT_DS_TEXTURES, D3D12_HEAP_FLAG_CREATE_NOT_RESIDENT,
    D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESIDENCY_FLAG_DENY_OVERBUDGET,
    D3D12_RESOURCE_DESC1, D3D12_SMALL_RESOURCE_PLACEMENT_ALIGNMENT, ID3D12Device3, ID3D12Device10,
    ID3D12Fence, ID3D12Heap, ID3D12Pageable, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;
use windows::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};
use windows::core::Interface;

use crate::residency::fence;
use crate::timeline::Stamp;

/// Bytes of one block.
pub(crate) const BLOCK: u64 = 64 << 20;

/// The largest piece handed out; larger textures are committed.
const LARGEST: u64 = BLOCK / 2;

/// Resource flags of render targets and depth buffers.
const TARGET_OR_DEPTH: i32 = 1 | 2;

/// Textures that take at most this at 64 KiB are asked what they would
/// take at 4 KiB: the card places only textures whose first level takes
/// 64 KiB or less there.
const SMALL_ASKED: u64 = 128 << 10;

/// How long the spare thread sleeps when nothing wakes it.
const SPARE_NAP: Duration = Duration::from_millis(500);

/// Bytes the pieces alive take past what they would at 4 KiB.
static SMALL_WASTE: AtomicU64 = AtomicU64::new(0);

/// Blocks made, refused by Windows, and made on a caller's thread for want
/// of a ripe one; and textures that found no ripe room.
static COUNTS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// Bytes the pieces alive take past what they would at 4 KiB.
pub(crate) fn small_waste() -> u64 {
    SMALL_WASTE.load(Ordering::Relaxed)
}

/// Blocks made, refused by Windows and made on a caller's thread, and
/// textures that found no ripe room, so far.
pub(crate) fn counts() -> [u64; 4] {
    COUNTS.each_ref().map(|count| count.load(Ordering::Relaxed))
}

/// Whether small textures are placed at 4 KiB, in blocks of their own:
/// unless `RAVANA_SMALL_TEXTURES=0`.
fn small_textures() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("RAVANA_SMALL_TEXTURES").is_none_or(|value| value != "0"))
}

/// The blocks a piece is cut from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Shelf {
    /// Those of textures placed at 64 KiB that may be let go.
    Plain,
    /// Those of textures placed at 64 KiB kept for good.
    Kept,
    /// Those of small textures placed at 4 KiB that may be let go.
    SmallPlain,
    /// Those of small textures placed at 4 KiB kept for good.
    SmallKept,
}

impl Shelf {
    /// Every shelf.
    const ALL: [Self; 4] = [Self::Plain, Self::Kept, Self::SmallPlain, Self::SmallKept];

    /// Empty blocks its pool keeps made ahead of need: two for textures
    /// that come and go and one for small ones; none for those kept, which
    /// come mostly with the game's start.
    const fn spares(self) -> usize {
        match self {
            Self::Plain => 2,
            Self::SmallPlain => 1,
            Self::Kept | Self::SmallKept => 0,
        }
    }

    /// The shelf of small textures beside this one.
    const fn small(self) -> Self {
        match self {
            Self::Plain | Self::SmallPlain => Self::SmallPlain,
            Self::Kept | Self::SmallKept => Self::SmallKept,
        }
    }

    /// The alignment its pieces are placed at.
    const fn alignment(self) -> u64 {
        match self {
            Self::Plain | Self::Kept => 64 << 10,
            Self::SmallPlain | Self::SmallKept => 4 << 10,
        }
    }
}

/// Why a texture was not placed in a block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Unplaced {
    /// It is not placed at all: too large, multisampled, a render target
    /// or depth, or refused by the card; it is committed instead.
    Never,
    /// No block a list on the card cannot meet unmapped has room yet.
    Unripe,
}

/// Frames presented so far, as the queues count them.
static PRESENTED: AtomicU64 = AtomicU64::new(0);

/// Counts a presented frame.
pub(crate) fn presented() {
    PRESENTED.fetch_add(1, Ordering::Relaxed);
}

/// Frames presented so far.
pub(crate) fn frames() -> u64 {
    PRESENTED.load(Ordering::Relaxed)
}

/// A piece of a block a texture is placed in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Piece {
    /// The blocks it is cut from.
    shelf: Shelf,
    /// The block it is of.
    block: usize,
    /// Its bytes in the block.
    bytes: Range<u64>,
    /// Bytes it takes past what it would at 4 KiB.
    waste: u64,
    /// The block's allocation, for [`fence::ensure_mapped`]; 0 when the
    /// block was ripe.
    allocation: u64,
}

impl Piece {
    /// Its bytes.
    pub(crate) const fn len(&self) -> u64 {
        self.bytes.end - self.bytes.start
    }

    /// The blocks it is cut from.
    pub(crate) const fn shelf(&self) -> Shelf {
        self.shelf
    }

    /// The allocation to see mapped before a view shows it; 0 for none.
    pub(crate) const fn allocation(&self) -> u64 {
        self.allocation
    }

    /// The block it is of.
    pub(crate) const fn block(&self) -> usize {
        self.block
    }
}

/// What the blocks hold.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Held {
    /// Blocks textures are placed in.
    pub(crate) blocks: u64,
    /// Empty blocks made ahead of need.
    pub(crate) spare: u64,
    /// Bytes of the blocks textures take, those given back not yet free
    /// included.
    pub(crate) used: u64,
    /// Bytes free in ripe blocks, which a texture can take at once.
    pub(crate) free_ripe: u64,
}

/// What the blocks of every pool hold now.
pub(crate) fn held() -> Held {
    let mut held = Held::default();
    for shelf in Shelf::ALL {
        let pool = pool(shelf);
        held.spare += pool.spare.len() as u64;
        for block in pool.blocks.iter().flatten() {
            let free: u64 = block.free.iter().map(|range| range.end - range.start).sum();
            held.blocks += 1;
            held.used += BLOCK.saturating_sub(free);
            if block.ripe(false) {
                held.free_ripe += free;
            }
        }
    }
    held
}

/// One block: its heap, its free ranges in order, the ranges given back
/// that are not yet free with the stamp each waits for, and when it is
/// ripe.
#[derive(Debug)]
struct Block {
    /// The heap.
    heap: ID3D12Heap,
    /// Free ranges, in address order, none touching another.
    free: Vec<Range<u64>>,
    /// Ranges given back and the stamp the GPU passes before they are free.
    cooling: Vec<(Range<u64>, Stamp)>,
    /// The work submitted when it was made; it is ripe once that is done.
    made: Stamp,
    /// Its allocation, for [`fence::ensure_mapped`].
    allocation: u64,
}

impl Block {
    /// Moves ranges whose stamp the GPU has passed to the free ones.
    fn settle(&mut self) {
        let mut index = 0;
        while index < self.cooling.len() {
            if self.cooling[index].1.passed() {
                let (range, _) = self.cooling.swap_remove(index);
                free(&mut self.free, range);
            } else {
                index += 1;
            }
        }
    }

    /// Whether lists already on the card can never meet it unmapped: a
    /// round mapped it and the GPU passed the work submitted before it was
    /// made; with `map`, a round is run for it when none covered it yet.
    fn ripe(&self, map: bool) -> bool {
        let mapped = if map {
            fence::ensure_mapped(self.allocation)
        } else {
            fence::covered(self.allocation)
        };
        mapped && self.made.passed()
    }

    /// Bytes free in it.
    fn free_bytes(&self) -> u64 {
        self.free.iter().map(|range| range.end - range.start).sum()
    }

    /// Whether nothing is placed in it nor coming back.
    fn empty(&self) -> bool {
        self.cooling.is_empty() && self.free_bytes() == BLOCK
    }

    /// Where `size` bytes aligned to `alignment` would start, in the first
    /// free range they fit in.
    fn fits(&self, size: u64, alignment: u64) -> Option<(usize, u64)> {
        self.free.iter().enumerate().find_map(|(index, range)| {
            let start = range.start.next_multiple_of(alignment);
            (start.checked_add(size)? <= range.end).then_some((index, start))
        })
    }

    /// The start of `size` bytes aligned to `alignment`, taken from the
    /// first free range they fit in.
    fn take(&mut self, size: u64, alignment: u64) -> Option<u64> {
        let (index, start) = self.fits(size, alignment)?;
        let range = self.free.remove(index);
        let mut rest = Vec::with_capacity(2);
        if range.start < start {
            rest.push(range.start..start);
        }
        if start + size < range.end {
            rest.push(start + size..range.end);
        }
        for (offset, piece) in rest.into_iter().enumerate() {
            self.free.insert(index + offset, piece);
        }
        Some(start)
    }
}

/// Puts `range` back among `ranges`, joining it to its neighbours.
fn free(ranges: &mut Vec<Range<u64>>, range: Range<u64>) {
    let at = ranges.partition_point(|other| other.start < range.start);
    ranges.insert(at, range);
    if at + 1 < ranges.len() && ranges[at].end == ranges[at + 1].start {
        let next = ranges.remove(at + 1);
        ranges[at].end = next.end;
    }
    if at > 0 && ranges[at - 1].end == ranges[at].start {
        let this = ranges.remove(at);
        ranges[at - 1].end = this.end;
    }
}

/// The blocks of one pool.
#[derive(Debug, Default)]
struct Pool {
    /// Its blocks by index, `None` where one went back to Windows.
    blocks: Vec<Option<Block>>,
    /// Empty blocks made ahead of need.
    spare: Vec<Block>,
}

impl Pool {
    /// No blocks yet.
    const fn new() -> Self {
        Self {
            blocks: Vec::new(),
            spare: Vec::new(),
        }
    }

    /// Puts `block` in a free index, or a new one; the index.
    fn add(&mut self, block: Block) -> usize {
        if let Some(index) = self.blocks.iter().position(Option::is_none) {
            self.blocks[index] = Some(block);
            return index;
        }
        self.blocks.push(Some(block));
        self.blocks.len() - 1
    }

    /// The fullest block `size` bytes at `alignment` fit in, ripe ones only
    /// when `ripe`; its index and the piece's start.
    fn fullest(&mut self, size: u64, alignment: u64, ripe: bool) -> Option<(usize, u64)> {
        let mut best: Option<(u64, usize)> = None;
        for (index, block) in self.blocks.iter_mut().enumerate() {
            let Some(block) = block.as_mut() else {
                continue;
            };
            block.settle();
            if block.fits(size, alignment).is_none() || (ripe && !block.ripe(false)) {
                continue;
            }
            let free = block.free_bytes();
            if best.is_none_or(|(least, _)| free < least) {
                best = Some((free, index));
            }
        }
        let (_, index) = best?;
        let start = self
            .blocks
            .get_mut(index)?
            .as_mut()?
            .take(size, alignment)?;
        Some((index, start))
    }
}

/// The pools, by [`Shelf`].
static POOLS: [Mutex<Pool>; 4] = [const { Mutex::new(Pool::new()) }; 4];

/// Woken when a pool took a spare block or found no ripe room.
static TAKEN: (Mutex<bool>, Condvar) = (Mutex::new(false), Condvar::new());

/// Starts the thread that keeps spare blocks made, once.
fn keep_spares() {
    static STARTED: Once = Once::new();
    STARTED.call_once(|| {
        let spawned = std::thread::Builder::new()
            .name(String::from("ravana blocks"))
            .spawn(make_spares);
        if let Err(error) = spawned {
            tracing::warn!(target: "d3d12", %error, "no thread to make texture memory ahead");
        }
    });
}

/// The spare-block thread: tops the spares of each pool up while the card
/// has room for them, then sleeps until one is taken or a while passed.
fn make_spares() {
    let Some(device) =
        crate::host::host().and_then(|host| host.device().cast::<ID3D12Device10>().ok())
    else {
        return;
    };
    loop {
        for shelf in Shelf::ALL {
            while pool(shelf).spare.len() < shelf.spares() && crate::residency::room_for_block() {
                let Some(fresh) = block(&device) else {
                    break;
                };
                let _ = fresh.ripe(true);
                pool(shelf).spare.push(fresh);
            }
        }
        let taken = TAKEN.0.lock().unwrap_or_else(PoisonError::into_inner);
        let (mut taken, _) = TAKEN
            .1
            .wait_timeout_while(taken, SPARE_NAP, |taken| !*taken)
            .unwrap_or_else(PoisonError::into_inner);
        *taken = false;
    }
}

/// Wakes the spare-block thread.
fn spare_taken() {
    *TAKEN.0.lock().unwrap_or_else(PoisonError::into_inner) = true;
    TAKEN.1.notify_one();
}

/// The pool of `shelf`, locked.
fn pool(shelf: Shelf) -> MutexGuard<'static, Pool> {
    POOLS[shelf as usize]
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

/// What makes new memory resident: the device, a fence and its event.
#[derive(Debug)]
struct Resident {
    /// The device.
    device: ID3D12Device3,
    /// Signalled when memory asked for is resident.
    fence: ID3D12Fence,
    /// Set when the fence reaches the value waited for.
    event: HANDLE,
    /// The last value asked for.
    value: u64,
}

unsafe impl Send for Resident {}

impl Resident {
    /// What makes memory resident on `device`.
    fn new(device: &ID3D12Device10) -> Option<Self> {
        let device: ID3D12Device3 = device.cast().ok()?;
        let fence: ID3D12Fence = unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.ok()?;
        let event = unsafe { CreateEventW(None, false, false, None) }.ok()?;
        Some(Self {
            device,
            fence,
            event,
            value: 0,
        })
    }

    /// Asks Windows to make `heap` resident within the budget, and waits;
    /// the error when it refuses.
    fn make(&mut self, heap: &ID3D12Heap) -> windows::core::Result<()> {
        let pageable: ID3D12Pageable = heap.cast()?;
        self.value += 1;
        unsafe {
            self.device.EnqueueMakeResident(
                D3D12_RESIDENCY_FLAG_DENY_OVERBUDGET,
                &[Some(pageable)],
                &self.fence,
                self.value,
            )
        }?;
        while unsafe { self.fence.GetCompletedValue() } < self.value {
            unsafe { self.fence.SetEventOnCompletion(self.value, self.event) }?;
            let _ = unsafe { WaitForSingleObject(self.event, INFINITE) };
        }
        Ok(())
    }
}

/// What makes new blocks resident, made the first time.
static RESIDENT: Mutex<Option<Resident>> = Mutex::new(None);

/// A new block of textures that are neither render targets nor depth,
/// made not resident and then made resident by Windows within the budget;
/// `None` when the card or Windows refuses, each counted and logged.
fn block(device: &ID3D12Device10) -> Option<Block> {
    let desc = D3D12_HEAP_DESC {
        SizeInBytes: BLOCK,
        Properties: D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_DEFAULT,
            ..Default::default()
        },
        Alignment: 0,
        Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_NON_RT_DS_TEXTURES | D3D12_HEAP_FLAG_CREATE_NOT_RESIDENT,
    };
    let mut heap: Option<ID3D12Heap> = None;
    unsafe { device.CreateHeap(&raw const desc, &raw mut heap) }
        .inspect_err(|error| {
            crate::ledger::out_of_memory(error);
            tracing::warn!(target: "d3d12", %error, "no block of texture memory");
        })
        .ok()?;
    let heap = heap?;
    let allocation = fence::allocated();
    let mut resident = RESIDENT.lock().unwrap_or_else(PoisonError::into_inner);
    if resident.is_none() {
        *resident = Resident::new(device);
    }
    let made = resident.as_mut().map(|resident| resident.make(&heap));
    drop(resident);
    if let Some(Err(error)) = made {
        COUNTS[1].fetch_add(1, Ordering::Relaxed);
        tracing::warn!(target: "d3d12", %error, card = ?crate::budget::card(), "Windows would not make a block of texture memory resident within the card's budget");
        return None;
    }
    COUNTS[0].fetch_add(1, Ordering::Relaxed);
    crate::budget::made(BLOCK);
    Some(Block {
        heap,
        free: std::iter::once(0..BLOCK).collect(),
        cooling: Vec::new(),
        made: Stamp::now(),
        allocation,
    })
}

/// How a texture is placed.
#[derive(Debug, Clone, Copy)]
struct Footprint {
    /// Its description, with the alignment asked.
    desc: D3D12_RESOURCE_DESC1,
    /// The blocks it is cut from.
    shelf: Shelf,
    /// Bytes it takes.
    size: u64,
    /// Their alignment.
    alignment: u64,
    /// Bytes it takes past what it would at 4 KiB.
    waste: u64,
}

/// How the texture `desc` describes is placed: at 64 KiB on `shelf`, or
/// when `small` at 4 KiB in blocks of their own where the card allows that
/// for it; with what it takes past what it would at 4 KiB. `None` when the
/// card refuses it.
fn footprint(
    device: &ID3D12Device10,
    desc: &D3D12_RESOURCE_DESC1,
    shelf: Shelf,
    small: bool,
) -> Option<Footprint> {
    let at = |alignment: u64| {
        let mut asked = *desc;
        asked.Alignment = alignment;
        let info = unsafe { device.GetResourceAllocationInfo2(0, 1, &raw const asked, None) };
        (info.SizeInBytes != u64::MAX).then_some((asked, info.SizeInBytes, info.Alignment.max(1)))
    };
    let (asked, size, alignment) = at(0)?;
    let plain = Footprint {
        desc: asked,
        shelf,
        size,
        alignment,
        waste: 0,
    };
    let little = u64::from(D3D12_SMALL_RESOURCE_PLACEMENT_ALIGNMENT);
    let Some((asked, least, _)) = (size <= SMALL_ASKED)
        .then(|| at(little))
        .flatten()
        .filter(|&(_, _, granted)| granted == little)
    else {
        return Some(plain);
    };
    Some(if small {
        Footprint {
            desc: asked,
            shelf: shelf.small(),
            size: least,
            alignment: little,
            waste: 0,
        }
    } else {
        Footprint {
            waste: size.saturating_sub(least),
            ..plain
        }
    })
}

/// The texture `desc` describes, castable to the formats `castable`
/// lists, placed in a block of `shelf` in PC layout `layout` or else the
/// common one, with its piece. With `ripe`, only blocks no list on the
/// card can meet unmapped are cut, and a texture with no such room waits,
/// counted; without, a block is made on this thread when none has room,
/// and the piece names it for [`fence::ensure_mapped`].
///
/// # Errors
///
/// [`Unplaced::Never`] for a texture too large for a block, multisampled,
/// a render target or depth, or one the card refuses there;
/// [`Unplaced::Unripe`] when `ripe` found no room.
pub(crate) fn place(
    device: &ID3D12Device10,
    desc: &D3D12_RESOURCE_DESC1,
    layout: u32,
    castable: Option<&[DXGI_FORMAT]>,
    shelf: Shelf,
    ripe: bool,
) -> Result<(ID3D12Resource, Piece), Unplaced> {
    if desc.SampleDesc.Count > 1 || desc.Flags.0 & TARGET_OR_DEPTH != 0 {
        return Err(Unplaced::Never);
    }
    let Footprint {
        desc,
        shelf,
        size,
        alignment,
        waste,
    } = footprint(device, desc, shelf, small_textures()).ok_or(Unplaced::Never)?;
    if size > LARGEST {
        return Err(Unplaced::Never);
    }
    keep_spares();
    let mut pool = pool(shelf);
    let (index, start) = if let Some(found) = pool.fullest(size, alignment, ripe) {
        found
    } else {
        let spare = pool
            .spare
            .iter()
            .position(|spare| !ripe || spare.ripe(false));
        let mut fresh = match spare {
            Some(at) => {
                spare_taken();
                pool.spare.swap_remove(at)
            }
            None if ripe => {
                drop(pool);
                COUNTS[3].fetch_add(1, Ordering::Relaxed);
                spare_taken();
                return Err(Unplaced::Unripe);
            }
            None => {
                drop(pool);
                let fresh = block(device).ok_or(Unplaced::Never)?;
                COUNTS[2].fetch_add(1, Ordering::Relaxed);
                pool = self::pool(shelf);
                fresh
            }
        };
        let start = fresh.take(size, alignment).ok_or(Unplaced::Never)?;
        (pool.add(fresh), start)
    };
    let block = pool
        .blocks
        .get(index)
        .and_then(Option::as_ref)
        .ok_or(Unplaced::Never)?;
    let heap = block.heap.clone();
    let allocation = if block.ripe(false) {
        0
    } else {
        block.allocation
    };
    drop(pool);
    let piece = Piece {
        shelf,
        block: index,
        bytes: start..start + size,
        waste,
        allocation,
    };
    SMALL_WASTE.fetch_add(waste, Ordering::Relaxed);
    let placed = |layout: D3D12_BARRIER_LAYOUT| {
        let mut resource: Option<ID3D12Resource> = None;
        let made = unsafe {
            device.CreatePlacedResource2(
                &heap,
                start,
                &raw const desc,
                layout,
                None,
                castable,
                &raw mut resource,
            )
        };
        made.ok().and(resource)
    };
    let made = placed(D3D12_BARRIER_LAYOUT(layout.cast_signed())).or_else(|| {
        (layout != 0)
            .then(|| placed(D3D12_BARRIER_LAYOUT_COMMON))
            .flatten()
    });
    if let Some(resource) = made {
        Ok((resource, piece))
    } else {
        give_back(piece, &Stamp::default());
        Err(Unplaced::Never)
    }
}

/// Bytes a texture of `desc` asked for on `shelf` takes placed in a block,
/// and the shelf it goes to; `None` when it is not placed: too large,
/// multisampled, a render target or depth, or refused by the card.
pub(crate) fn placed_size(
    device: &ID3D12Device10,
    desc: &D3D12_RESOURCE_DESC1,
    shelf: Shelf,
) -> Option<(u64, Shelf)> {
    if desc.SampleDesc.Count > 1 || desc.Flags.0 & TARGET_OR_DEPTH != 0 {
        return None;
    }
    let footprint = footprint(device, desc, shelf, small_textures())?;
    (footprint.size <= LARGEST).then_some((footprint.size, footprint.shelf))
}

/// Whether a ripe block of `shelf` has a free range `size` bytes fit in,
/// so placing a texture there takes no new memory.
pub(crate) fn fits_ripe(size: u64, shelf: Shelf) -> bool {
    let mut pool = pool(shelf);
    pool.blocks.iter_mut().flatten().any(|block| {
        block.settle();
        block.fits(size, shelf.alignment()).is_some() && block.ripe(false)
    })
}

/// Bytes free in each block of `shelf`, by the block's place; a block given
/// back counts as empty.
pub(crate) fn free_by_block(shelf: Shelf) -> Vec<u64> {
    let mut pool = pool(shelf);
    pool.blocks
        .iter_mut()
        .map(|block| {
            block.as_mut().map_or(BLOCK, |block| {
                block.settle();
                block.free_bytes()
            })
        })
        .collect()
}

/// Gives `piece` back: it is handed out again once the GPU has passed
/// `stamp`.
pub(crate) fn give_back(piece: Piece, stamp: &Stamp) {
    SMALL_WASTE.fetch_sub(piece.waste, Ordering::Relaxed);
    let mut pool = pool(piece.shelf);
    if let Some(Some(block)) = pool.blocks.get_mut(piece.block) {
        block.cooling.push((piece.bytes, *stamp));
    }
}

/// Settles what came back in every block, keeps empty blocks as spares
/// while a pool has fewer than it keeps, and gives the others back to
/// Windows; the bytes given back.
pub(crate) fn tick() -> u64 {
    let mut released = 0;
    for shelf in Shelf::ALL {
        let mut gone = Vec::new();
        let mut pool = pool(shelf);
        for index in 0..pool.blocks.len() {
            let empty = pool.blocks[index].as_mut().is_some_and(|block| {
                block.settle();
                block.empty()
            });
            if !empty {
                continue;
            }
            let Some(block) = pool.blocks[index].take() else {
                continue;
            };
            if pool.spare.len() < shelf.spares() {
                pool.spare.push(block);
            } else {
                gone.push(block);
            }
        }
        drop(pool);
        released += gone.len() as u64 * BLOCK;
    }
    released
}

#[cfg(test)]
mod tests {
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_RESOURCE_DESC1, D3D12_RESOURCE_DIMENSION_TEXTURE2D, ID3D12Device10,
    };
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC};
    use windows::core::Interface;

    use super::{BLOCK, Block, Shelf, footprint, free, give_back, place};
    use crate::timeline::Stamp;

    /// A 64 by 64 colour texture.
    fn small_texture() -> D3D12_RESOURCE_DESC1 {
        D3D12_RESOURCE_DESC1 {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: 64,
            Height: 64,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            ..Default::default()
        }
    }

    /// Small textures are placed at 4 KiB on a small shelf beside the one
    /// asked for, others at 64 KiB; at 64 KiB a small one counts what 4 KiB
    /// would save.
    #[test]
    fn small_textures_place_at_4_kib() {
        let Some(card) = crate::host::card() else {
            return;
        };
        let device: ID3D12Device10 = card.device().cast().unwrap();
        let desc = small_texture();
        let plain = footprint(&device, &desc, Shelf::Plain, false).unwrap();
        assert_eq!((plain.shelf, plain.alignment), (Shelf::Plain, 64 << 10));
        let small = footprint(&device, &desc, Shelf::Plain, true).unwrap();
        assert_eq!((small.shelf, small.alignment), (Shelf::SmallPlain, 4 << 10));
        let kept = footprint(&device, &desc, Shelf::Kept, true).unwrap();
        assert_eq!(kept.shelf, Shelf::SmallKept);
        assert!(small.size < plain.size);
        assert_eq!(plain.waste, plain.size - small.size);
        assert_eq!(small.waste, 0);
        let (texture, piece) = place(&device, &desc, 0, None, Shelf::Kept, false).unwrap();
        assert_eq!(piece.shelf(), Shelf::SmallKept);
        assert_eq!(piece.bytes.start % (4 << 10), 0);
        assert_eq!(piece.len(), small.size);
        drop(texture);
        give_back(piece, &Stamp::default());
        let large = D3D12_RESOURCE_DESC1 {
            Width: 1024,
            Height: 1024,
            ..desc
        };
        let (texture, piece) = place(&device, &large, 0, None, Shelf::Plain, false).unwrap();
        assert_eq!(piece.shelf(), Shelf::Plain);
        assert_eq!(piece.bytes.start % (64 << 10), 0);
        drop(texture);
        give_back(piece, &Stamp::default());
    }

    /// A block of `free` bytes, ripe.
    fn block(
        heap: windows::Win32::Graphics::Direct3D12::ID3D12Heap,
        free: std::ops::Range<u64>,
    ) -> Block {
        Block {
            heap,
            free: std::iter::once(free).collect(),
            cooling: Vec::new(),
            made: Stamp::default(),
            allocation: 0,
        }
    }

    /// Pieces come from the fullest block they fit in, and a piece given
    /// back is free again once its stamp has passed.
    #[test]
    fn fullest_block_first() {
        let Some(card) = crate::host::card() else {
            return;
        };
        let device: ID3D12Device10 = card.device().cast().unwrap();
        let Some(made) = super::block(&device) else {
            return;
        };
        let heap = made.heap.clone();
        let mut pool = super::Pool::new();
        pool.add(block(heap.clone(), 0..BLOCK));
        pool.add(block(heap.clone(), 0..BLOCK / 4));
        pool.add(block(heap, 0..1 << 16));
        assert_eq!(pool.fullest(1 << 20, 1 << 16, true), Some((1, 0)));
        assert_eq!(pool.fullest(1 << 16, 1 << 16, true), Some((2, 0)));
        assert_eq!(pool.fullest(BLOCK / 2, 1 << 16, true), Some((0, 0)));
        let block = pool.blocks[1].as_mut().unwrap();
        block.cooling.push((0..1 << 20, Stamp::default()));
        block.settle();
        assert_eq!(block.free.first(), Some(&(0..BLOCK / 4)));
        assert!(made.ripe(true));
    }

    /// Ranges put back join their neighbours.
    #[test]
    fn joins_free_ranges() {
        let mut ranges = vec![0..10, 20..30];
        free(&mut ranges, 10..20);
        assert_eq!(ranges, vec![0..30]);
        free(&mut ranges, 40..50);
        assert_eq!(ranges, vec![0..30, 40..50]);
        free(&mut ranges, 35..40);
        assert_eq!(ranges, vec![0..30, 35..50]);
    }
}
