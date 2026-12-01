//! Mirrors of the game's memory made a 64 KiB tile at a time. A mirror as
//! large as its arena holds card memory for pages nothing ever writes: of
//! the game's 2.2 GB pool of memory its shaders write, 27 % had been
//! written after minutes of play. A sparse mirror is a reserved buffer as
//! large as the arena, through which shaders and fixed-function work reach
//! it as before, whose pages take card memory, a tile from heaps of 64 MiB,
//! only once something needs them: a buffer or a view the game makes over
//! them, fixed-function work on them, a target placed on them, or a write
//! of the game's CPU ([`crate::arena::Arena::need`]). A target is a
//! reserved texture whose tiles are the tiles of its pages, so targets
//! share card memory exactly where they share the console's, as in a whole
//! mirror. A page without a tile reads zeros and drops writes, as a page of
//! a whole mirror nothing wrote held zeros, to shaders: the card's copies
//! fault on such pages, so copies only ever reach pages with tiles, mapped
//! before the copy runs. The mappings go to a queue of their own, which
//! waits for nothing, and every queue waits on the GPU for the mappings
//! sent so far ahead of its next submission's work ([`apply`]): mappings
//! sent to whichever queue came first let another queue's copies run
//! before them.
//! Only with `RAVANA_SPARSE_MIRRORS=1`: the game also reaches its memory
//! through addresses its own code computes, never through a view or buffer
//! of Ravana's, and the vertices it reads from pages without a tile come
//! out as zeros, stretched into spikes across the picture.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_BARRIER_LAYOUT, D3D12_COMMAND_LIST_TYPE_COMPUTE, D3D12_COMMAND_QUEUE_DESC,
    D3D12_COMMAND_QUEUE_FLAG_NONE, D3D12_COMMAND_QUEUE_PRIORITY_HIGH, D3D12_FENCE_FLAG_NONE,
    D3D12_HEAP_DESC, D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_DEFAULT,
    D3D12_PACKED_MIP_INFO, D3D12_RESOURCE_DESC, D3D12_RESOURCE_DESC1,
    D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COMMON,
    D3D12_SUBRESOURCE_TILING, D3D12_TEXTURE_LAYOUT_64KB_UNDEFINED_SWIZZLE,
    D3D12_TILE_MAPPING_FLAG_NONE, D3D12_TILE_RANGE_FLAG_NONE, D3D12_TILE_RANGE_FLAGS,
    D3D12_TILE_REGION_SIZE, D3D12_TILED_RESOURCE_COORDINATE, ID3D12CommandQueue, ID3D12Device,
    ID3D12Device10, ID3D12Fence, ID3D12Heap, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;
use windows::core::{Interface as _, w};

use crate::arena::Arena;

/// Bytes of a tile, a page of the directory.
const TILE: u64 = 64 << 10;

/// Tiles of one heap of the pool: 64 MiB.
const HEAP_TILES: u32 = 1024;

/// Bytes of the heaps the sparse mirrors took, for the ledger and the log.
static HELD: AtomicU64 = AtomicU64::new(0);

/// Whether mirrors are sparse: with `RAVANA_SPARSE_MIRRORS=1`.
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("RAVANA_SPARSE_MIRRORS").is_some_and(|value| value == "1"))
}

/// Bytes the sparse mirrors' heaps hold.
pub(crate) fn held() -> u64 {
    HELD.load(Ordering::Relaxed)
}

/// Locks `mutex`, poisoned or not.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The heaps tiles are cut from, and the next tile not yet given.
#[derive(Debug, Default)]
struct Pool {
    /// The heaps, [`HEAP_TILES`] tiles each.
    heaps: Vec<ID3D12Heap>,
    /// The next tile given, counted over all heaps.
    next: u32,
}

/// One run of tiles to map: the resource's first tile, the pool's first
/// tile, and how many follow.
type Run = (u32, u32, u32);

/// Mappings of one resource waiting for the queue.
#[derive(Debug)]
struct Update {
    /// The resource.
    resource: ID3D12Resource,
    /// The mirror whose pool the tiles come from.
    mirror: &'static Sparse,
    /// For a texture, its subresources' tilings, to find where a tile of it
    /// lies; empty for the buffer.
    tilings: Vec<D3D12_SUBRESOURCE_TILING>,
    /// The runs.
    runs: Vec<Run>,
}

/// Mappings waiting for the queue, oldest first.
static PENDING: Mutex<Vec<Update>> = Mutex::new(Vec::new());

/// What the mapping queue was sent.
#[derive(Debug, Default)]
struct Sent {
    /// The fence value of the last batch of mappings.
    value: u64,
    /// The value each queue last waited for, by the queue's address.
    waited: HashMap<usize, u64>,
    /// The resources of each batch, kept until the fence passes its value.
    kept: VecDeque<(u64, Vec<ID3D12Resource>)>,
}

/// The queue the mappings go to, which waits for nothing, so a queue
/// waiting on its fence waits only for mappings.
#[derive(Debug)]
struct Mapper {
    /// The queue.
    queue: ID3D12CommandQueue,
    /// Its fence, signalled after each batch.
    fence: ID3D12Fence,
    /// What it was sent.
    sent: Mutex<Sent>,
}

unsafe impl Send for Mapper {}

unsafe impl Sync for Mapper {}

/// The mapping queue, made with the first sparse mirror; `None` when the
/// card refuses it, and the mappings then go to the queue that needs them.
static MAPPER: OnceLock<Option<Mapper>> = OnceLock::new();

/// Makes the mapping queue on `device`, once.
fn make_mapper(device: &ID3D12Device) {
    MAPPER.get_or_init(|| {
        let desc = D3D12_COMMAND_QUEUE_DESC {
            Type: D3D12_COMMAND_LIST_TYPE_COMPUTE,
            Priority: D3D12_COMMAND_QUEUE_PRIORITY_HIGH.0,
            Flags: D3D12_COMMAND_QUEUE_FLAG_NONE,
            NodeMask: 0,
        };
        let queue: ID3D12CommandQueue = unsafe { device.CreateCommandQueue(&raw const desc) }
            .inspect_err(|error| tracing::warn!(target: "d3d12", %error, "no queue of their own for tile mappings; they go to the queue that needs them"))
            .ok()?;
        let _ = unsafe { queue.SetName(w!("tile mappings")) };
        let fence: ID3D12Fence = unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.ok()?;
        Some(Mapper {
            queue,
            fence,
            sent: Mutex::new(Sent::default()),
        })
    });
}

/// A mirror of one arena made a tile at a time.
#[derive(Debug)]
pub(crate) struct Sparse {
    /// The reserved buffer over all of it.
    buffer: ID3D12Resource,
    /// Per page of the arena: its tile in the pool plus one, 0 while it has
    /// none.
    tiles: Box<[AtomicU32]>,
    /// The pool its tiles come from.
    pool: Mutex<Pool>,
}

impl Sparse {
    /// A sparse mirror of `arena`, its reserved buffer made on `device`;
    /// `None` when the card refuses it.
    pub(crate) fn new(device: &ID3D12Device, arena: &'static Arena) -> Option<&'static Self> {
        make_mapper(device);
        let desc =
            crate::arena::buffer_desc(arena.bytes(), D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS);
        let mut buffer: Option<ID3D12Resource> = None;
        let made = unsafe {
            device.CreateReservedResource(
                &raw const desc,
                D3D12_RESOURCE_STATE_COMMON,
                None,
                &raw mut buffer,
            )
        };
        if let Err(error) = made {
            tracing::warn!(target: "d3d12", section = arena.id(), %error, "the card refused a sparse mirror; the mirror is made whole");
            return None;
        }
        let pages = usize::try_from(arena.bytes().div_ceil(TILE)).ok()?;
        Some(Box::leak(Box::new(Self {
            buffer: buffer?,
            tiles: (0..pages).map(|_| AtomicU32::new(0)).collect(),
            pool: Mutex::new(Pool::default()),
        })))
    }

    /// The reserved buffer over the arena.
    pub(crate) fn buffer(&self) -> &ID3D12Resource {
        &self.buffer
    }

    /// Whether page `page` of the arena has a tile.
    pub(crate) fn backed(&self, page: u64) -> bool {
        usize::try_from(page)
            .ok()
            .and_then(|page| self.tiles.get(page))
            .is_some_and(|tile| tile.load(Ordering::Acquire) != 0)
    }

    /// Gives the arena's pages `[first, first + count)` a tile where they
    /// have none, mapped into the buffer ahead of the next submission's
    /// work; the runs of pages that got one now, as `(first page, count)`.
    /// The tiles are noted with the waiting mappings locked, so whoever
    /// sees a page backed and then applies the mappings maps it first.
    pub(crate) fn back(
        &'static self,
        device: &ID3D12Device,
        first: u64,
        count: u64,
    ) -> Vec<(u64, u64)> {
        let end = first
            .saturating_add(count)
            .min(u64::try_from(self.tiles.len()).unwrap_or(0));
        if (first..end).all(|page| self.backed(page)) {
            return Vec::new();
        }
        let mut pool = lock(&self.pool);
        let mut pending = lock(&PENDING);
        let mut runs: Vec<Run> = Vec::new();
        let mut fresh: Vec<(u64, u64)> = Vec::new();
        for page in first..end {
            let Some(slot) = usize::try_from(page)
                .ok()
                .and_then(|page| self.tiles.get(page))
            else {
                continue;
            };
            if slot.load(Ordering::Acquire) != 0 {
                continue;
            }
            let Some(tile) = take(&mut pool, device) else {
                break;
            };
            slot.store(tile + 1, Ordering::Release);
            let Ok(index) = u32::try_from(page) else {
                continue;
            };
            match runs.last_mut() {
                Some((from, at, n))
                    if *from + *n == index && *at + *n == tile && tile % HEAP_TILES != 0 =>
                {
                    *n += 1;
                }
                _ => runs.push((index, tile, 1)),
            }
            match fresh.last_mut() {
                Some((from, n)) if *from + *n == page => *n += 1,
                _ => fresh.push((page, 1)),
            }
        }
        if !runs.is_empty() {
            pending.push(Update {
                resource: self.buffer.clone(),
                mirror: self,
                tilings: Vec::new(),
                runs,
            });
        }
        drop(pending);
        drop(pool);
        fresh
    }

    /// A reserved texture of `pc`, starting in `layout` and castable to
    /// `castable`, whose tiles are those of the arena's pages from byte
    /// `offset` on, `bytes` of the console's: the pages get tiles where
    /// they have none, and the texture is mapped onto them ahead of the next
    /// submission's work. `None` when the card refuses it, or when it takes
    /// more tiles than the console's pages or packs levels into shared
    /// tiles.
    pub(crate) fn texture(
        &'static self,
        device: &ID3D12Device10,
        pc: &D3D12_RESOURCE_DESC1,
        layout: D3D12_BARRIER_LAYOUT,
        castable: Option<&[DXGI_FORMAT]>,
        (offset, bytes): (u64, u64),
    ) -> Option<ID3D12Resource> {
        let mut desc = descriptor(pc);
        desc.Layout = D3D12_TEXTURE_LAYOUT_64KB_UNDEFINED_SWIZZLE;
        let mut resource: Option<ID3D12Resource> = None;
        unsafe {
            device.CreateReservedResource2(
                &raw const desc,
                layout,
                None,
                None,
                castable,
                &raw mut resource,
            )
        }
        .ok()?;
        let resource = resource?;
        let (tiles, tilings) = tiling(device, &resource)?;
        let first = offset / TILE;
        if u64::from(tiles) > bytes.div_ceil(TILE) {
            return None;
        }
        let base: &ID3D12Device = device;
        let _ = self.back(base, first, u64::from(tiles));
        let mut runs: Vec<Run> = Vec::new();
        for index in 0..tiles {
            let page = usize::try_from(first + u64::from(index)).ok()?;
            let tile = self
                .tiles
                .get(page)?
                .load(Ordering::Acquire)
                .checked_sub(1)?;
            match runs.last_mut() {
                Some((from, at, n))
                    if *from + *n == index && *at + *n == tile && tile % HEAP_TILES != 0 =>
                {
                    *n += 1;
                }
                _ => runs.push((index, tile, 1)),
            }
        }
        let runs = split_by_subresource(&runs, &tilings);
        lock(&PENDING).push(Update {
            resource: resource.clone(),
            mirror: self,
            tilings,
            runs,
        });
        Some(resource)
    }

    /// Heap `index` of its pool.
    fn heap(&self, index: u32) -> Option<ID3D12Heap> {
        lock(&self.pool)
            .heaps
            .get(usize::try_from(index).ok()?)
            .cloned()
    }

    /// The runs of the arena's pages that have tiles, as `(first page,
    /// count)`: the only memory of the buffer copies may reach, as the
    /// card's copies fault on pages without one.
    pub(crate) fn backed_runs(&self) -> Vec<(u64, u64)> {
        let mut runs: Vec<(u64, u64)> = Vec::new();
        for (page, tile) in (0_u64..).zip(self.tiles.iter()) {
            if tile.load(Ordering::Acquire) == 0 {
                continue;
            }
            match runs.last_mut() {
                Some((from, n)) if *from + *n == page => *n += 1,
                _ => runs.push((page, 1)),
            }
        }
        runs
    }

    /// Pages of the arena that have tiles, and all its pages.
    pub(crate) fn census(&self) -> (u64, u64) {
        let backed = self
            .tiles
            .iter()
            .filter(|tile| tile.load(Ordering::Relaxed) != 0)
            .count();
        (
            u64::try_from(backed).unwrap_or(0),
            u64::try_from(self.tiles.len()).unwrap_or(0),
        )
    }
}

/// The next tile of `pool`, a new heap made on `device` when the last is
/// full; `None` when the card refuses a heap.
fn take(pool: &mut Pool, device: &ID3D12Device) -> Option<u32> {
    if pool.next == u32::try_from(pool.heaps.len()).ok()? * HEAP_TILES {
        let desc = D3D12_HEAP_DESC {
            SizeInBytes: u64::from(HEAP_TILES) * TILE,
            Properties: D3D12_HEAP_PROPERTIES {
                Type: D3D12_HEAP_TYPE_DEFAULT,
                ..Default::default()
            },
            Alignment: 0,
            Flags: D3D12_HEAP_FLAG_NONE,
        };
        let mut heap: Option<ID3D12Heap> = None;
        if let Err(error) = unsafe { device.CreateHeap(&raw const desc, &raw mut heap) } {
            crate::ledger::out_of_memory(&error);
            tracing::warn!(target: "d3d12", %error, "the card refused tiles for a sparse mirror; pages without one read zeros");
            return None;
        }
        let heap = heap?;
        crate::budget::keep(&heap, crate::budget::Keep::Hot);
        HELD.fetch_add(desc.SizeInBytes, Ordering::Relaxed);
        crate::ledger::add(crate::ledger::Kind::Targets, desc.SizeInBytes, false);
        pool.heaps.push(heap);
    }
    let tile = pool.next;
    pool.next += 1;
    Some(tile)
}

/// `pc` as the older description reserved resources are made from.
fn descriptor(pc: &D3D12_RESOURCE_DESC1) -> D3D12_RESOURCE_DESC {
    D3D12_RESOURCE_DESC {
        Dimension: pc.Dimension,
        Alignment: 0,
        Width: pc.Width,
        Height: pc.Height,
        DepthOrArraySize: pc.DepthOrArraySize,
        MipLevels: pc.MipLevels,
        Format: pc.Format,
        SampleDesc: pc.SampleDesc,
        Layout: pc.Layout,
        Flags: pc.Flags,
    }
}

/// The tiles reserved texture `resource` takes and its subresources'
/// tilings; `None` when it packs levels into shared tiles.
fn tiling(
    device: &ID3D12Device10,
    resource: &ID3D12Resource,
) -> Option<(u32, Vec<D3D12_SUBRESOURCE_TILING>)> {
    let desc = unsafe { resource.GetDesc() };
    let subresources = u32::from(desc.MipLevels)
        * if desc.Dimension.0 == 4 {
            1
        } else {
            u32::from(desc.DepthOrArraySize)
        };
    let mut tiles = 0_u32;
    let mut packed = D3D12_PACKED_MIP_INFO::default();
    let mut count = subresources;
    let mut tilings =
        vec![D3D12_SUBRESOURCE_TILING::default(); usize::try_from(subresources).ok()?];
    unsafe {
        device.GetResourceTiling(
            resource,
            Some(&raw mut tiles),
            Some(&raw mut packed),
            None,
            Some(&raw mut count),
            0,
            tilings.as_mut_ptr(),
        );
    }
    (packed.NumPackedMips == 0 && tiles > 0).then_some((tiles, tilings))
}

/// `runs` of a texture's tiles cut where one subresource's tiles end and
/// the next's begin, so each run starts and stays in one subresource.
fn split_by_subresource(runs: &[Run], tilings: &[D3D12_SUBRESOURCE_TILING]) -> Vec<Run> {
    let mut ends: Vec<u32> = tilings
        .iter()
        .map(|tiling| {
            tiling.StartTileIndexInOverallResource
                + tiling.WidthInTiles
                    * u32::from(tiling.HeightInTiles)
                    * u32::from(tiling.DepthInTiles)
        })
        .collect();
    ends.sort_unstable();
    let mut out = Vec::with_capacity(runs.len());
    for &(mut from, mut at, mut n) in runs {
        while n > 0 {
            let end = ends
                .iter()
                .copied()
                .find(|&end| end > from)
                .unwrap_or(from + n);
            let step = n.min(end - from);
            out.push((from, at, step));
            from += step;
            at += step;
            n -= step;
        }
    }
    out
}

/// Where tile `index` of a resource lies: the buffer's tile `index`, or in
/// a texture the subresource whose tiles hold it and its tile there.
fn coordinate(index: u32, tilings: &[D3D12_SUBRESOURCE_TILING]) -> D3D12_TILED_RESOURCE_COORDINATE {
    let found = tilings.iter().zip(0_u32..).find(|(tiling, _)| {
        let tiles =
            tiling.WidthInTiles * u32::from(tiling.HeightInTiles) * u32::from(tiling.DepthInTiles);
        (tiling.StartTileIndexInOverallResource..tiling.StartTileIndexInOverallResource + tiles)
            .contains(&index)
    });
    let Some((tiling, subresource)) = found else {
        return D3D12_TILED_RESOURCE_COORDINATE {
            X: index,
            Y: 0,
            Z: 0,
            Subresource: 0,
        };
    };
    let local = index - tiling.StartTileIndexInOverallResource;
    let width = tiling.WidthInTiles.max(1);
    let height = u32::from(tiling.HeightInTiles).max(1);
    D3D12_TILED_RESOURCE_COORDINATE {
        X: local % width,
        Y: (local / width) % height,
        Z: local / (width * height),
        Subresource: subresource,
    }
}

/// Notes that the GPU needs the game's memory `[va, va + bytes)`, run by
/// run of pages lying one after another in one arena
/// ([`Arena::need`]).
pub(crate) fn needed(va: u64, bytes: u64) {
    let title = crate::title::title();
    let first = va / TILE;
    let last = va.saturating_add(bytes.max(1) - 1) / TILE;
    let mut run: Option<(&'static Arena, u64, u64)> = None;
    for page in first..=last {
        let Some((arena, offset)) = usize::try_from(page)
            .ok()
            .and_then(|page| title.locate(page))
        else {
            if let Some((arena, from, to)) = run.take() {
                arena.need(from, to - from);
            }
            continue;
        };
        match run.as_mut() {
            Some((at, _, to)) if at.id() == arena.id() && *to == offset => *to += TILE,
            _ => {
                if let Some((arena, from, to)) = run.take() {
                    arena.need(from, to - from);
                }
                run = Some((arena, offset, offset + TILE));
            }
        }
    }
    if let Some((arena, from, to)) = run {
        arena.need(from, to - from);
    }
}

/// Sends every mapping waiting to the mapping queue, then has `queue` wait
/// on the GPU for all mappings sent so far, through any queue's call: the
/// call that comes first in each submission, and before copies into a
/// mirror's tiles. Without the mapping queue they go to `queue` itself.
pub(crate) fn apply(queue: &ID3D12CommandQueue) {
    let Some(Some(mapper)) = MAPPER.get() else {
        for update in std::mem::take(&mut *lock(&PENDING)) {
            map(queue, &update);
        }
        return;
    };
    let mut sent = lock(&mapper.sent);
    let pending = std::mem::take(&mut *lock(&PENDING));
    if !pending.is_empty() {
        for update in &pending {
            map(&mapper.queue, update);
        }
        let value = sent.value + 1;
        if unsafe { mapper.queue.Signal(&mapper.fence, value) }.is_ok() {
            sent.value = value;
            let resources = pending.into_iter().map(|update| update.resource).collect();
            sent.kept.push_back((value, resources));
        }
    }
    let done = unsafe { mapper.fence.GetCompletedValue() };
    while sent.kept.front().is_some_and(|&(value, _)| value <= done) {
        sent.kept.pop_front();
    }
    let value = sent.value;
    let waited = sent.waited.entry(queue.as_raw() as usize).or_insert(0);
    if *waited < value && unsafe { queue.Wait(&mapper.fence, value) }.is_ok() {
        *waited = value;
    }
}

/// Maps on `queue` the runs of `update`, a resource's runs in one heap in
/// one call.
fn map(queue: &ID3D12CommandQueue, update: &Update) {
    let mut heaps: Vec<u32> = update
        .runs
        .iter()
        .map(|&(_, at, _)| at / HEAP_TILES)
        .collect();
    heaps.sort_unstable();
    heaps.dedup();
    for index in heaps {
        let Some(heap) = update.mirror.heap(index) else {
            continue;
        };
        let runs: Vec<Run> = update
            .runs
            .iter()
            .copied()
            .filter(|&(_, at, _)| at / HEAP_TILES == index)
            .collect();
        let starts: Vec<D3D12_TILED_RESOURCE_COORDINATE> = runs
            .iter()
            .map(|&(from, _, _)| coordinate(from, &update.tilings))
            .collect();
        let sizes: Vec<D3D12_TILE_REGION_SIZE> = runs
            .iter()
            .map(|&(_, _, n)| D3D12_TILE_REGION_SIZE {
                NumTiles: n,
                ..Default::default()
            })
            .collect();
        let flags: Vec<D3D12_TILE_RANGE_FLAGS> = vec![D3D12_TILE_RANGE_FLAG_NONE; runs.len()];
        let places: Vec<u32> = runs.iter().map(|&(_, at, _)| at % HEAP_TILES).collect();
        let counts: Vec<u32> = runs.iter().map(|&(_, _, n)| n).collect();
        let Ok(regions) = u32::try_from(runs.len()) else {
            continue;
        };
        unsafe {
            queue.UpdateTileMappings(
                &update.resource,
                regions,
                Some(starts.as_ptr()),
                Some(sizes.as_ptr()),
                &heap,
                regions,
                Some(flags.as_ptr()),
                Some(places.as_ptr()),
                Some(counts.as_ptr()),
                D3D12_TILE_MAPPING_FLAG_NONE,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use windows::Win32::Graphics::Direct3D12::D3D12_SUBRESOURCE_TILING;

    use super::{coordinate, split_by_subresource};

    /// The tiling of one subresource `width` by `height` tiles starting at
    /// tile `start`.
    fn tiling(width: u32, height: u16, start: u32) -> D3D12_SUBRESOURCE_TILING {
        D3D12_SUBRESOURCE_TILING {
            WidthInTiles: width,
            HeightInTiles: height,
            DepthInTiles: 1,
            StartTileIndexInOverallResource: start,
        }
    }

    /// A texture's tiles are found in their subresource, row by row, and a
    /// buffer's tiles are their index.
    #[test]
    fn tiles_are_found_where_they_lie() {
        let tilings = [tiling(4, 2, 0), tiling(4, 2, 8)];
        let at = coordinate(5, &tilings);
        assert_eq!((at.X, at.Y, at.Z, at.Subresource), (1, 1, 0, 0));
        let at = coordinate(9, &tilings);
        assert_eq!((at.X, at.Y, at.Z, at.Subresource), (1, 0, 0, 1));
        let at = coordinate(300, &[]);
        assert_eq!((at.X, at.Subresource), (300, 0));
    }

    /// Runs are cut where a subresource's tiles end.
    #[test]
    fn runs_stay_in_one_subresource() {
        let tilings = [tiling(4, 2, 0), tiling(4, 2, 8)];
        assert_eq!(
            split_by_subresource(&[(6, 100, 5)], &tilings),
            [(6, 100, 2), (8, 102, 3)]
        );
        assert_eq!(split_by_subresource(&[(0, 7, 3)], &[]), [(0, 7, 3)]);
    }
}
