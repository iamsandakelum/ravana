//! Video memory blocks PC textures are placed in: 64 MiB heaps handed out
//! in pieces, first fit, so a texture is made in microseconds instead of
//! the third of a millisecond a committed one takes. Every texture is
//! placed at a multiple of 64 KiB, which the card maps whole; with
//! `RAVANA_SMALL_TEXTURES=1` small ones are placed at 4 KiB, in blocks of
//! their own. Render targets and depth buffers are committed. Making a
//! block costs as much as a committed texture, so a thread of its own
//! keeps spare blocks made ahead of need. A piece comes back when its
//! texture goes and is handed out again only a few presented frames later,
//! once work that used it has finished.

use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, Once, OnceLock, PoisonError};

use windows::core::Interface;

use windows::Win32::Graphics::Direct3D12::{
    D3D12_BARRIER_LAYOUT, D3D12_BARRIER_LAYOUT_COMMON, D3D12_HEAP_DESC,
    D3D12_HEAP_FLAG_ALLOW_ONLY_NON_RT_DS_TEXTURES, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_DEFAULT,
    D3D12_RESOURCE_DESC1, D3D12_SMALL_RESOURCE_PLACEMENT_ALIGNMENT, ID3D12Device10, ID3D12Heap,
    ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;

/// Bytes of one block.
pub(crate) const BLOCK: u64 = 64 << 20;

/// The largest piece handed out; larger textures are committed.
const LARGEST: u64 = BLOCK / 2;

/// Presented frames a returned piece waits before it is handed out again.
const COOLING: u64 = 4;

/// Empty blocks each pool in use keeps made ahead of need.
const SPARE: usize = 2;

/// Resource flags of render targets and depth buffers.
const TARGET_OR_DEPTH: i32 = 1 | 2;

/// Textures that take at most this at 64 KiB are asked what they would
/// take at 4 KiB: the card places only textures whose first level takes
/// 64 KiB or less there.
const SMALL_ASKED: u64 = 128 << 10;

/// Bytes the pieces alive take past what they would at 4 KiB.
static SMALL_WASTE: AtomicU64 = AtomicU64::new(0);

/// Bytes the pieces alive take past what they would at 4 KiB.
pub(crate) fn small_waste() -> u64 {
    SMALL_WASTE.load(Ordering::Relaxed)
}

/// Whether small textures are placed at 4 KiB, in blocks of their own:
/// `RAVANA_SMALL_TEXTURES=1`.
fn small_textures() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("RAVANA_SMALL_TEXTURES").is_some_and(|value| value == "1"))
}

/// The blocks a piece is cut from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shelf {
    /// Those of textures placed at 64 KiB.
    Plain,
    /// Those of textures placed at 4 KiB.
    Small,
}

impl Shelf {
    /// Every shelf.
    const ALL: [Self; 2] = [Self::Plain, Self::Small];

    /// Whether its pool keeps spare blocks: the small one only while small
    /// textures are placed apart.
    fn spared(self) -> bool {
        self == Self::Plain || small_textures()
    }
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
}

impl Piece {
    /// Its bytes.
    pub(crate) const fn len(&self) -> u64 {
        self.bytes.end - self.bytes.start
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
}

/// What the blocks of every pool hold now.
pub(crate) fn held() -> Held {
    let mut held = Held::default();
    for shelf in Shelf::ALL {
        let pool = pool(shelf);
        held.blocks += pool.blocks.len() as u64;
        held.spare += pool.spare.len() as u64;
        for block in &pool.blocks {
            let free: u64 = block.free.iter().map(|range| range.end - range.start).sum();
            held.used += BLOCK.saturating_sub(free);
        }
    }
    held
}

/// One block: its heap, its free ranges in order, and the ranges given
/// back that are not yet free, with the frame each came back in.
#[derive(Debug)]
struct Block {
    /// The heap.
    heap: ID3D12Heap,
    /// Free ranges, in address order, none touching another.
    free: Vec<Range<u64>>,
    /// Ranges given back and the frame they came back in.
    cooling: Vec<(Range<u64>, u64)>,
}

impl Block {
    /// Moves cooled ranges to the free ones, `now` being the frame.
    fn settle(&mut self, now: u64) {
        let mut index = 0;
        while index < self.cooling.len() {
            if now >= self.cooling[index].1 + COOLING {
                let (range, _) = self.cooling.swap_remove(index);
                free(&mut self.free, range);
            } else {
                index += 1;
            }
        }
    }

    /// The start of `size` bytes aligned to `alignment`, taken from the
    /// first free range they fit in.
    fn take(&mut self, size: u64, alignment: u64) -> Option<u64> {
        let (index, start) = self.free.iter().enumerate().find_map(|(index, range)| {
            let start = range.start.next_multiple_of(alignment);
            (start.checked_add(size)? <= range.end).then_some((index, start))
        })?;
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
    /// Its blocks, in the order they were made.
    blocks: Vec<Block>,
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
}

/// The pools, by [`Shelf`].
static POOLS: [Mutex<Pool>; 2] = [const { Mutex::new(Pool::new()) }; 2];

/// Woken when a pool took a spare block.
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

/// The spare-block thread: tops the spares of each pool that keeps them
/// up, then sleeps until one is taken.
fn make_spares() {
    let Some(device) =
        crate::host::host().and_then(|host| host.device().cast::<ID3D12Device10>().ok())
    else {
        return;
    };
    loop {
        for shelf in Shelf::ALL.into_iter().filter(|shelf| shelf.spared()) {
            while pool(shelf).spare.len() < SPARE {
                let Some(fresh) = block(&device) else {
                    break;
                };
                pool(shelf).spare.push(fresh);
            }
        }
        let mut taken = TAKEN.0.lock().unwrap_or_else(PoisonError::into_inner);
        while !*taken {
            taken = TAKEN.1.wait(taken).unwrap_or_else(PoisonError::into_inner);
        }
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

/// A new block of textures that are neither render targets nor depth.
fn block(device: &ID3D12Device10) -> Option<Block> {
    let desc = D3D12_HEAP_DESC {
        SizeInBytes: BLOCK,
        Properties: D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_DEFAULT,
            ..Default::default()
        },
        Alignment: 0,
        Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_NON_RT_DS_TEXTURES,
    };
    let mut heap: Option<ID3D12Heap> = None;
    unsafe { device.CreateHeap(&raw const desc, &raw mut heap) }
        .inspect_err(|error| {
            crate::ledger::out_of_memory(error);
            tracing::warn!(target: "d3d12", %error, "no block of texture memory");
        })
        .ok()?;
    crate::budget::made(BLOCK);
    Some(Block {
        heap: heap?,
        free: std::iter::once(0..BLOCK).collect(),
        cooling: Vec::new(),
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

/// How the texture `desc` describes is placed: at 64 KiB, or when `small`
/// at 4 KiB in blocks of their own where the card allows that for it; with
/// what it takes past what it would at 4 KiB. `None` when the card refuses
/// it.
fn footprint(
    device: &ID3D12Device10,
    desc: &D3D12_RESOURCE_DESC1,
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
        shelf: Shelf::Plain,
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
            shelf: Shelf::Small,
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
/// lists, placed in a block in PC layout `layout` or else the common one,
/// with its piece; `None` when it is too large for a block, multisampled,
/// a render target or depth, or the card refuses.
pub(crate) fn place(
    device: &ID3D12Device10,
    desc: &D3D12_RESOURCE_DESC1,
    layout: u32,
    castable: Option<&[DXGI_FORMAT]>,
) -> Option<(ID3D12Resource, Piece)> {
    if desc.SampleDesc.Count > 1 || desc.Flags.0 & TARGET_OR_DEPTH != 0 {
        return None;
    }
    let Footprint {
        desc,
        shelf,
        size,
        alignment,
        waste,
    } = footprint(device, desc, small_textures())?;
    if size > LARGEST {
        return None;
    }
    keep_spares();
    let now = PRESENTED.load(Ordering::Relaxed);
    let mut pool = pool(shelf);
    let found = pool
        .blocks
        .iter_mut()
        .enumerate()
        .find_map(|(index, block)| {
            block.settle(now);
            block.take(size, alignment).map(|start| (index, start))
        });
    let (index, start) = if let Some(found) = found {
        found
    } else {
        let mut fresh = match pool.spare.pop() {
            Some(spare) => {
                spare_taken();
                spare
            }
            None => block(device)?,
        };
        let start = fresh.take(size, alignment)?;
        pool.blocks.push(fresh);
        (pool.blocks.len() - 1, start)
    };
    let piece = Piece {
        shelf,
        block: index,
        bytes: start..start + size,
        waste,
    };
    let heap = pool.blocks.get(index)?.heap.clone();
    drop(pool);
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
        Some((resource, piece))
    } else {
        give_back(piece);
        None
    }
}

/// Gives `piece` back: it is handed out again after [`COOLING`] frames.
pub(crate) fn give_back(piece: Piece) {
    SMALL_WASTE.fetch_sub(piece.waste, Ordering::Relaxed);
    let now = PRESENTED.load(Ordering::Relaxed);
    let mut pool = pool(piece.shelf);
    if let Some(block) = pool.blocks.get_mut(piece.block) {
        block.cooling.push((piece.bytes, now));
    }
}

#[cfg(test)]
mod tests {
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_RESOURCE_DESC1, D3D12_RESOURCE_DIMENSION_TEXTURE2D, ID3D12Device10,
    };
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC};
    use windows::core::Interface;

    use super::{Shelf, footprint, free, give_back, place};

    /// Textures are placed at 64 KiB, small ones too, with what 4 KiB would
    /// save counted; asked to, the card places small ones at 4 KiB.
    #[test]
    fn textures_place_at_64_kib() {
        let Some(card) = crate::host::card() else {
            return;
        };
        let device: ID3D12Device10 = card.device().cast().unwrap();
        let desc = D3D12_RESOURCE_DESC1 {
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
        };
        let plain = footprint(&device, &desc, false).unwrap();
        assert_eq!((plain.shelf, plain.alignment), (Shelf::Plain, 64 << 10));
        let small = footprint(&device, &desc, true).unwrap();
        assert_eq!((small.shelf, small.alignment), (Shelf::Small, 4 << 10));
        assert!(small.size < plain.size);
        assert_eq!(plain.waste, plain.size - small.size);
        assert_eq!(small.waste, 0);
        let (texture, piece) = place(&device, &desc, 0, None).unwrap();
        assert_eq!(piece.bytes.start % (64 << 10), 0);
        assert_eq!(piece.len(), plain.size);
        drop(texture);
        give_back(piece);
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
