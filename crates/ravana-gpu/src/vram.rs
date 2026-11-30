//! Video memory blocks PC textures are placed in: 64 MiB heaps handed out
//! in pieces, first fit, so a texture is made in microseconds instead of
//! the third of a millisecond a committed one takes. Render targets and
//! depth buffers take blocks of their own, as heaps of the first tier
//! require. Making a block costs as much as a committed texture, so a
//! thread of its own keeps spare blocks made ahead of need. A piece comes
//! back when its texture goes and is handed out again only a few presented
//! frames later, once work that used it has finished.

use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, Once, PoisonError};

use windows::core::Interface;

use windows::Win32::Graphics::Direct3D12::{
    D3D12_BARRIER_LAYOUT, D3D12_BARRIER_LAYOUT_COMMON, D3D12_HEAP_DESC,
    D3D12_HEAP_FLAG_ALLOW_ONLY_NON_RT_DS_TEXTURES, D3D12_HEAP_FLAG_ALLOW_ONLY_RT_DS_TEXTURES,
    D3D12_HEAP_FLAGS, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_DESC1,
    D3D12_SMALL_RESOURCE_PLACEMENT_ALIGNMENT, ID3D12Device10, ID3D12Heap, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;

/// Bytes of one block.
pub(crate) const BLOCK: u64 = 64 << 20;

/// The largest piece handed out; larger textures are committed.
const LARGEST: u64 = BLOCK / 2;

/// Presented frames a returned piece waits before it is handed out again.
const COOLING: u64 = 4;

/// Empty blocks each pool keeps made ahead of need.
const SPARE: usize = 2;

/// Resource flags of render targets and depth buffers.
const TARGET_OR_DEPTH: i32 = 1 | 2;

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
    /// Whether it is of the render-target and depth pool.
    targets: bool,
    /// The block it is of.
    block: usize,
    /// Its bytes in the block.
    bytes: Range<u64>,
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

/// What the blocks of both pools hold now.
pub(crate) fn held() -> Held {
    let mut held = Held::default();
    for targets in [false, true] {
        let pool = pool(targets);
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

/// The pool of plain textures and the pool of render targets and depth
/// buffers.
static POOLS: [Mutex<Pool>; 2] = [
    Mutex::new(Pool {
        blocks: Vec::new(),
        spare: Vec::new(),
    }),
    Mutex::new(Pool {
        blocks: Vec::new(),
        spare: Vec::new(),
    }),
];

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

/// The spare-block thread: tops each pool's spares up, then sleeps until
/// one is taken.
fn make_spares() {
    let Some(device) =
        crate::host::host().and_then(|host| host.device().cast::<ID3D12Device10>().ok())
    else {
        return;
    };
    loop {
        for targets in [false, true] {
            while pool(targets).spare.len() < SPARE {
                let Some(fresh) = block(&device, targets) else {
                    break;
                };
                pool(targets).spare.push(fresh);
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

/// The pool of textures with flags `targets`, locked.
fn pool(targets: bool) -> MutexGuard<'static, Pool> {
    POOLS[usize::from(targets)]
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

/// A new block for the pool of textures with flags `targets`.
fn block(device: &ID3D12Device10, targets: bool) -> Option<Block> {
    let flags: D3D12_HEAP_FLAGS = if targets {
        D3D12_HEAP_FLAG_ALLOW_ONLY_RT_DS_TEXTURES
    } else {
        D3D12_HEAP_FLAG_ALLOW_ONLY_NON_RT_DS_TEXTURES
    };
    let desc = D3D12_HEAP_DESC {
        SizeInBytes: BLOCK,
        Properties: D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_DEFAULT,
            ..Default::default()
        },
        Alignment: 0,
        Flags: flags,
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

/// `desc` with the alignment it is placed at, 4 KiB where the card allows
/// that for it, and the bytes and alignment it takes.
fn footprint(
    device: &ID3D12Device10,
    desc: &D3D12_RESOURCE_DESC1,
) -> Option<(D3D12_RESOURCE_DESC1, u64, u64)> {
    let small = u64::from(D3D12_SMALL_RESOURCE_PLACEMENT_ALIGNMENT);
    let mut asked = *desc;
    asked.Alignment = small;
    let info = unsafe { device.GetResourceAllocationInfo2(0, 1, &raw const asked, None) };
    if info.SizeInBytes != u64::MAX && info.Alignment == small {
        return Some((asked, info.SizeInBytes, info.Alignment));
    }
    asked.Alignment = 0;
    let info = unsafe { device.GetResourceAllocationInfo2(0, 1, &raw const asked, None) };
    (info.SizeInBytes != u64::MAX).then_some((asked, info.SizeInBytes, info.Alignment.max(1)))
}

/// The texture `desc` describes, castable to the formats `castable`
/// lists, placed in a block in PC layout `layout` or else the common one,
/// with its piece; `None` when it is too large for a block, multisampled,
/// or the card refuses.
pub(crate) fn place(
    device: &ID3D12Device10,
    desc: &D3D12_RESOURCE_DESC1,
    layout: u32,
    castable: Option<&[DXGI_FORMAT]>,
) -> Option<(ID3D12Resource, Piece)> {
    if desc.SampleDesc.Count > 1 {
        return None;
    }
    let (desc, size, alignment) = footprint(device, desc)?;
    if size > LARGEST {
        return None;
    }
    keep_spares();
    let targets = desc.Flags.0 & TARGET_OR_DEPTH != 0;
    let now = PRESENTED.load(Ordering::Relaxed);
    let mut pool = pool(targets);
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
            None => block(device, targets)?,
        };
        let start = fresh.take(size, alignment)?;
        pool.blocks.push(fresh);
        (pool.blocks.len() - 1, start)
    };
    let piece = Piece {
        targets,
        block: index,
        bytes: start..start + size,
    };
    let heap = pool.blocks.get(index)?.heap.clone();
    drop(pool);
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
    let now = PRESENTED.load(Ordering::Relaxed);
    let mut pool = pool(piece.targets);
    if let Some(block) = pool.blocks.get_mut(piece.block) {
        block.cooling.push((piece.bytes, now));
    }
}

#[cfg(test)]
mod tests {
    use super::free;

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
