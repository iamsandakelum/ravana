//! The large buffers of allotments as reserved buffers whose 64 KiB tiles
//! have memory only where allotments lie, behind `RAVANA_ALLOTTED_TILES`
//! (on unless 0) where the device has tiled resources of the second tier.
//! A large buffer held its whole slot of the card's memory however few
//! allotments lay in it, and an allotment stays where it was made, as the
//! game keeps its address, so a buffer nearly empty stayed whole. Reserved,
//! a buffer's tile takes a tile of a heap of the pool ([`Pool`], heaps of
//! 4 MiB made as they are needed) once an allotment's units reach it, and
//! its mapping goes on the copy queue ahead of the next send's copies, so
//! the bytes going up into it and every list sent after find it mapped. A
//! tile no allotment reaches any more, its units free again once the card
//! has finished what read them, stays mapped [`IDLE_MS`] more, as units
//! let go are soon taken again, and is then mapped to no memory ahead of a
//! later send, its heap's tile free again once the copy queue has run that
//! send. A read past an allotment's end that reaches a tile with no memory
//! reads zeros and a write there is dropped, as the second tier has it;
//! below that tier, or where the device refuses a reserved buffer, a large
//! buffer is made whole as before. A heap whose tiles are all free goes,
//! but one. On an AMD card large buffers are made whole too, unless
//! `RAVANA_AMD_WHOLE_ALLOTMENTS=0`: the copy queue maps a reserved
//! buffer's tiles while the host's queue may still read other tiles of it,
//! which Direct3D 12 leaves to a queue no other uses the buffer on, and
//! AMD's driver lost the card with a page fault in a tile heap let go.

use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::Once;
#[cfg(test)]
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::atomic::{AtomicI32, Ordering};

use ravana_core::switches::{Flag, Rule};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_FEATURE_D3D12_OPTIONS, D3D12_FEATURE_DATA_D3D12_OPTIONS, D3D12_HEAP_DESC,
    D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_DEFAULT,
    D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_BUFFER,
    D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COMMON,
    D3D12_TEXTURE_LAYOUT_ROW_MAJOR, D3D12_TILED_RESOURCES_TIER_2, ID3D12Heap, ID3D12Pageable,
    ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC};
use windows::core::Interface;

use super::SLOT;
use crate::host::Host;
use crate::memory::copy_queue::Tile as Mapping;
use crate::memory::factory::Buffer;

/// Whether large buffers of allotments are reserved, their tiles given
/// memory where allotments lie: `RAVANA_ALLOTTED_TILES`, on unless 0.
#[cfg_attr(
    test,
    expect(
        dead_code,
        reason = "tests reserve large buffers only where a test turns it on"
    )
)]
static ALLOTTED_TILES: Flag = Flag::new("RAVANA_ALLOTTED_TILES", Rule::OnUnlessZero);

/// Whether an AMD card's large buffers of allotments are made whole, never
/// reserved: `RAVANA_AMD_WHOLE_ALLOTMENTS`, on unless 0.
static AMD_WHOLE: Flag = Flag::new("RAVANA_AMD_WHOLE_ALLOTMENTS", Rule::OnUnlessZero);

/// Whether the tests reserve large buffers whatever the switch says.
#[cfg(test)]
pub(crate) static TESTED: AtomicBool = AtomicBool::new(false);

/// How long the tests leave a tile no allotment reaches mapped, in
/// milliseconds; [`IDLE_MS`] while it holds `u64::MAX`.
#[cfg(test)]
pub(crate) static IDLE_TESTED: AtomicU64 = AtomicU64::new(u64::MAX);

/// The bytes of a tile, as the card maps them.
pub(super) const TILE: u64 = 64 << 10;

/// The tiles of a large buffer.
#[expect(
    clippy::cast_possible_truncation,
    reason = "a slot holds far fewer than 2^32 tiles"
)]
const TILES: u32 = (SLOT / TILE) as u32;

/// The tiles of a heap of the pool, a bit each of its word.
pub(super) const HEAP_TILES: u32 = u64::BITS;

/// The bytes of a heap of the pool, its [`HEAP_TILES`] tiles.
pub(super) const HEAP_BYTES: u64 = TILE * 64;

/// How long a tile no allotment reaches stays mapped, in milliseconds.
const IDLE_MS: u64 = 2_000;

/// The least tiled resources tier a large buffer is reserved at: the
/// second, where a read of a tile with no memory gives zeros.
const LEAST_TIER: i32 = D3D12_TILED_RESOURCES_TIER_2.0;

/// The device's tiled resources tier, asked once; -1 before.
static TIER: AtomicI32 = AtomicI32::new(-1);

/// Whether large buffers of allotments are reserved on `host`:
/// `RAVANA_ALLOTTED_TILES`, on unless 0, in tests only where a test turned
/// it on, on a device of tiled resources tier 2 or above, but where it
/// makes no tiled resource ([`crate::layer::no_tiles`]) and on an AMD card
/// that makes them whole ([`made_whole`]), said once.
pub(super) fn on(host: &Host) -> bool {
    #[cfg(test)]
    let wanted = TESTED.load(Ordering::Relaxed);
    #[cfg(not(test))]
    let wanted = ALLOTTED_TILES.on();
    if wanted && made_whole(host.amd(), AMD_WHOLE.on()) {
        static SAID: Once = Once::new();
        SAID.call_once(|| {
            tracing::info!(target: "d3d12", "on an AMD card the large buffers of streamed buffers' allotments are made whole, so the copy queue maps no tile of a buffer the card reads (RAVANA_AMD_WHOLE_ALLOTMENTS)");
        });
        return false;
    }
    wanted && tier(host) >= LEAST_TIER && !crate::layer::no_tiles(host)
}

/// Whether a card's large buffers of allotments are made whole whatever
/// `RAVANA_ALLOTTED_TILES` says: on an AMD card, as `amd` says, with
/// `RAVANA_AMD_WHOLE_ALLOTMENTS` on, as `switch` says. The copy queue maps
/// a reserved buffer's tiles while the host's queue may run lists reading
/// other tiles of it; Direct3D 12 leaves a reserved resource's mappings to
/// a queue no other queue is using it on, and AMD's driver lost the card
/// with a page fault in a heap of such tiles just let go.
pub(super) const fn made_whole(amd: bool, switch: bool) -> bool {
    amd && switch
}

/// The tiled resources tier of `host`'s device, asked once and said; 0
/// where it does not say.
fn tier(host: &Host) -> i32 {
    let known = TIER.load(Ordering::Relaxed);
    if known >= 0 {
        return known;
    }
    let mut data = D3D12_FEATURE_DATA_D3D12_OPTIONS::default();
    let size = u32::try_from(size_of::<D3D12_FEATURE_DATA_D3D12_OPTIONS>()).unwrap_or(0);
    let pointer = (&raw mut data).cast::<c_void>();
    let tier = match unsafe {
        host.device()
            .CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS, pointer, size)
    } {
        Ok(()) => data.TiledResourcesTier.0,
        Err(_) => 0,
    };
    if TIER.swap(tier, Ordering::Relaxed) < 0 {
        tracing::info!(target: "d3d12", tier, reserved = tier >= LEAST_TIER, "the large buffers of streamed buffers' allotments are reserved, their tiles given memory only where allotments lie, from tiled resources tier 2 (RAVANA_ALLOTTED_TILES)");
    }
    tier
}

/// The milliseconds a tile no allotment reaches stays mapped.
fn idle_ms() -> u64 {
    #[cfg(test)]
    {
        let tested = IDLE_TESTED.load(Ordering::Relaxed);
        if tested != u64::MAX {
            return tested;
        }
    }
    IDLE_MS
}

/// The first and the last tile `[offset, offset + length)` reaches, a byte
/// at least.
pub(super) fn reach(offset: u64, length: u64) -> (u32, u32) {
    let last = offset.saturating_add(length.max(1) - 1);
    let tile = |at: u64| u32::try_from(at / TILE).unwrap_or(u32::MAX);
    (tile(offset), tile(last))
}

/// A reserved buffer of a slot's bytes on `host`, with unordered access
/// and no tile mapped; none where the device refuses it, said once, the
/// caller then making the buffer whole.
pub(super) fn reserve(host: &Host) -> Option<Buffer> {
    static SAID: Once = Once::new();
    let description = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Alignment: 0,
        Width: SLOT,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_UNKNOWN,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
    };
    let mut resource: Option<ID3D12Resource> = None;
    let made = unsafe {
        host.device().CreateReservedResource(
            &raw const description,
            D3D12_RESOURCE_STATE_COMMON,
            None,
            &raw mut resource,
        )
    };
    let resource = match (made, resource) {
        (Ok(()), Some(resource)) => resource,
        (made, _) => {
            crate::failure::if_lost(|| String::from("making a reserved buffer of allotments"));
            SAID.call_once(|| {
                let error = made.err().map_or(0, |error| error.code().0);
                tracing::warn!(target: "d3d12", error = format_args!("{error:#010x}"), "a reserved buffer of allotments could not be made; large buffers of allotments are made whole (said once)");
            });
            return None;
        }
    };
    crate::removal::name(&resource, || {
        String::from("allotments of streamed buffers, reserved")
    });
    let gpu = unsafe { resource.GetGPUVirtualAddress() };
    Some(Buffer {
        resource,
        at: 0,
        gpu,
        cpu: 0,
        size: SLOT,
        lease: None,
    })
}

/// A heap of the card's own memory for [`HEAP_TILES`] tiles on `host`,
/// resident and counted in the ledger; none where the device refuses it,
/// said once.
pub(super) fn heap(host: &Host) -> Option<ID3D12Heap> {
    static SAID: Once = Once::new();
    let description = D3D12_HEAP_DESC {
        SizeInBytes: HEAP_BYTES,
        Properties: D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_DEFAULT,
            ..D3D12_HEAP_PROPERTIES::default()
        },
        Alignment: 0,
        Flags: crate::residency::heap_flags(D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS),
    };
    let device = host.device();
    let mut heap: Option<ID3D12Heap> = None;
    if let Err(error) = unsafe { device.CreateHeap(&raw const description, &raw mut heap) } {
        crate::failure::if_lost(|| String::from("making a heap for tiles of allotments"));
        SAID.call_once(|| {
            tracing::warn!(target: "d3d12", %error, "a heap for tiles of allotments could not be made; the allotment is refused (said once)");
        });
        return None;
    }
    let heap = heap?;
    let resident = heap
        .cast::<ID3D12Pageable>()
        .map_err(|error| error.to_string())
        .and_then(|pageable| {
            crate::residency::make_resident(device, &pageable, crate::residency::Maker::Heap)
                .map_err(|error| error.to_string())
        });
    if let Err(error) = resident {
        SAID.call_once(|| {
            tracing::warn!(target: "d3d12", %error, "a heap for tiles of allotments could not be made resident; the allotment is refused (said once)");
        });
        return None;
    }
    crate::removal::name(&heap, || {
        String::from("tiles of allotments of streamed buffers")
    });
    crate::memory::ledger::hold(&heap, "tiles of allotments", true, HEAP_BYTES);
    Some(heap)
}

/// A tile of a heap of the pool: the heap's place in the pool and the tile
/// there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Spot {
    /// The heap's place in the pool.
    heap: u32,
    /// The tile in the heap.
    tile: u32,
}

/// A heap of the pool and its free tiles, a bit each.
#[derive(Debug)]
struct Kept<H> {
    /// The heap.
    heap: H,
    /// Its free tiles.
    free: u64,
}

/// The heaps tiles take memory from, and the tiles mapped to no memory in
/// a send, each free again once the copy queue has passed the value
/// signalled behind that send. The heaps are the card's, but for tests.
#[derive(Debug)]
pub(super) struct Pool<H = ID3D12Heap> {
    /// The heaps, by place; none where one went.
    heaps: Vec<Option<Kept<H>>>,
    /// The tiles mapped to no memory, with the value they wait for.
    resting: VecDeque<(u64, Spot)>,
}

impl<H> Default for Pool<H> {
    fn default() -> Self {
        Self {
            heaps: Vec::new(),
            resting: VecDeque::new(),
        }
    }
}

impl<H: Clone> Pool<H> {
    /// The free tiles of every heap.
    pub(super) fn free(&self) -> u32 {
        self.heaps
            .iter()
            .flatten()
            .map(|kept| kept.free.count_ones())
            .sum()
    }

    /// Takes `heap` in, every tile of it free, at the first free place.
    pub(super) fn add(&mut self, heap: H) {
        let kept = Kept {
            heap,
            free: u64::MAX,
        };
        match self.heaps.iter_mut().find(|place| place.is_none()) {
            Some(place) => *place = Some(kept),
            None => self.heaps.push(Some(kept)),
        }
    }

    /// A free tile of the fullest heap that has one, taken; none where
    /// every tile is taken.
    fn take(&mut self) -> Option<Spot> {
        let (place, kept) = self
            .heaps
            .iter_mut()
            .enumerate()
            .filter_map(|(place, kept)| kept.as_mut().map(|kept| (place, kept)))
            .filter(|(_, kept)| kept.free != 0)
            .min_by_key(|(place, kept)| (kept.free.count_ones(), *place))?;
        let tile = kept.free.trailing_zeros();
        kept.free &= !(1_u64 << tile);
        Some(Spot {
            heap: u32::try_from(place).ok()?,
            tile,
        })
    }

    /// Gives `spot` back free.
    fn put(&mut self, spot: Spot) {
        if let Some(Some(kept)) = usize::try_from(spot.heap)
            .ok()
            .and_then(|place| self.heaps.get_mut(place))
        {
            kept.free |= 1_u64 << spot.tile;
        }
    }

    /// The heap of `spot` and its tile there, as a mapping names them.
    fn memory(&self, spot: Spot) -> Option<(H, u32)> {
        let place = usize::try_from(spot.heap).ok()?;
        self.heaps
            .get(place)?
            .as_ref()
            .map(|kept| (kept.heap.clone(), spot.tile))
    }

    /// Notes `spot`, mapped to no memory in the send signalled with
    /// `value`, to be free once the copy queue has passed it.
    pub(super) fn rest(&mut self, value: u64, spot: Spot) {
        self.resting.push_back((value, spot));
    }

    /// Frees the tiles resting behind values up to `finished`, which the
    /// copy queue has passed, and lets go of every heap all of whose tiles
    /// are free but the first: those that went.
    pub(super) fn settle(&mut self, finished: u64) -> Vec<H> {
        while let Some(&(value, spot)) = self.resting.front()
            && value <= finished
        {
            self.resting.pop_front();
            self.put(spot);
        }
        let mut kept_one = false;
        let mut gone = Vec::new();
        for place in &mut self.heaps {
            if place.as_ref().is_some_and(|kept| kept.free == u64::MAX) {
                if kept_one {
                    gone.extend(place.take().map(|kept| kept.heap));
                } else {
                    kept_one = true;
                }
            }
        }
        gone
    }

    /// Its heaps.
    pub(super) fn heaps(&self) -> u64 {
        u64::try_from(self.heaps.iter().flatten().count()).unwrap_or(u64::MAX)
    }
}

/// Tiles of a buffer due for a mapping, each with its heap's tile.
type Due = Vec<(u32, Spot)>;

/// A tile of a reserved large buffer: the allotments whose units reach it,
/// its heap's tile, whether its mapping was sent and since when no
/// allotment reaches it.
#[derive(Debug, Clone, Copy, Default)]
struct Held {
    /// The allotments whose units reach it.
    users: u32,
    /// Its memory.
    spot: Option<Spot>,
    /// Whether its mapping was sent.
    mapped: bool,
    /// When the last allotment reaching it went, in milliseconds.
    idle_since: u64,
}

/// The tiles of a reserved large buffer, those given memory and not yet
/// mapped, and those mapped that no allotment reaches, by when, oldest
/// first.
#[derive(Debug)]
pub(super) struct Tiles {
    /// Every tile of the buffer.
    every: Vec<Held>,
    /// The tiles given memory since the last send.
    to_map: Vec<u32>,
    /// The tiles no allotment reaches, with when the last went.
    idle: VecDeque<(u64, u32)>,
}

impl Default for Tiles {
    fn default() -> Self {
        Self::new()
    }
}

impl Tiles {
    /// A large buffer's tiles, none with memory.
    pub(super) fn new() -> Self {
        Self {
            every: vec![Held::default(); TILES as usize],
            to_map: Vec::new(),
            idle: VecDeque::new(),
        }
    }

    /// The tiles `first` to `last`.
    fn range(&self, (first, last): (u32, u32)) -> impl Iterator<Item = &Held> {
        let from = usize::try_from(first).unwrap_or(usize::MAX);
        let to = usize::try_from(last).unwrap_or(usize::MAX);
        self.every
            .iter()
            .skip(from)
            .take(to.saturating_sub(from) + 1)
    }

    /// How many of the tiles `reach` names have no memory.
    pub(super) fn wanting(&self, reach: (u32, u32)) -> u32 {
        u32::try_from(self.range(reach).filter(|held| held.spot.is_none()).count())
            .unwrap_or(u32::MAX)
    }

    /// An allotment whose units reach the tiles `reach` names holds them:
    /// each counts it, and one with no memory takes a tile of `pool`, to be
    /// mapped at the next send. False, nothing held, where the pool has
    /// fewer free tiles than those wanting.
    pub(super) fn hold<H: Clone>(&mut self, (first, last): (u32, u32), pool: &mut Pool<H>) -> bool {
        if pool.free() < self.wanting((first, last)) {
            return false;
        }
        for at in first..=last {
            let Some(held) = self.every.get_mut(at as usize) else {
                continue;
            };
            held.users += 1;
            if held.spot.is_none() {
                held.spot = pool.take();
                held.mapped = false;
                self.to_map.push(at);
            }
        }
        true
    }

    /// An allotment whose units reach the tiles `reach` names holds them
    /// as [`Tiles::hold`] does, with `made`, the heaps made for it while
    /// the allotments' lock was let go: they go into `pool` only once they
    /// and its free tiles hold every tile wanting memory, and the allotment
    /// holds its tiles at once. A settle of the pool lets go of every heap
    /// whose tiles are all free but one, so a heap taken in before the
    /// allotment could hold would go again at the next round's settle, and
    /// an allotment wanting more than a heap's tiles past the free ones
    /// would make heaps for ever.
    ///
    /// # Errors
    ///
    /// The tiles the pool and `made` lack, nothing held and `made` kept.
    pub(super) fn hold_with<H: Clone>(
        &mut self,
        reach: (u32, u32),
        pool: &mut Pool<H>,
        made: &mut Vec<H>,
    ) -> Result<(), u32> {
        let wanting = self.wanting(reach);
        let heaps = u32::try_from(made.len()).unwrap_or(u32::MAX);
        let room = pool.free().saturating_add(heaps.saturating_mul(HEAP_TILES));
        if room < wanting {
            return Err(wanting - room);
        }
        for heap in made.drain(..) {
            pool.add(heap);
        }
        if self.hold(reach, pool) {
            Ok(())
        } else {
            Err(self.wanting(reach).saturating_sub(pool.free()).max(1))
        }
    }

    /// An allotment whose units reached the tiles `reach` names holds them
    /// no more, at `now`: a tile no allotment reaches gives its memory back
    /// to `pool` at once where its mapping was not sent, else stands idle
    /// from now.
    pub(super) fn give<H: Clone>(
        &mut self,
        (first, last): (u32, u32),
        now: u64,
        pool: &mut Pool<H>,
    ) {
        for at in first..=last {
            let Some(held) = self.every.get_mut(at as usize) else {
                continue;
            };
            held.users = held.users.saturating_sub(1);
            if held.users > 0 {
                continue;
            }
            if held.mapped {
                held.idle_since = now;
                self.idle.push_back((now, at));
            } else if let Some(spot) = held.spot.take() {
                pool.put(spot);
                self.to_map.retain(|&waiting| waiting != at);
            }
        }
    }

    /// The tiles a send maps at `now`, marked so: each given memory since
    /// the last send, with its heap's tile, and each no allotment has
    /// reached for `idle` milliseconds, mapped to no memory, with the
    /// heap's tile it gives up.
    fn due(&mut self, now: u64, idle: u64) -> (Due, Due) {
        let mut map = Vec::new();
        for at in self.to_map.drain(..) {
            let Some(held) = self.every.get_mut(at as usize) else {
                continue;
            };
            if let Some(spot) = held.spot
                && !held.mapped
            {
                held.mapped = true;
                map.push((at, spot));
            }
        }
        let mut unmap = Vec::new();
        while let Some(&(since, at)) = self.idle.front()
            && since.saturating_add(idle) <= now
        {
            self.idle.pop_front();
            let Some(held) = self.every.get_mut(at as usize) else {
                continue;
            };
            if held.users > 0 || !held.mapped || held.idle_since != since {
                continue;
            }
            held.mapped = false;
            if let Some(spot) = held.spot.take() {
                unmap.push((at, spot));
            }
        }
        (map, unmap)
    }

    /// The mappings a send puts ahead of its copies for this buffer,
    /// `resource`, at `now`, into `mappings`: each tile given memory since
    /// the last send mapped to its tile of a heap of `pool`, and each tile
    /// no allotment has reached for [`IDLE_MS`] mapped to no memory, its
    /// heap's tile into `freed`. The tiles mapped and those mapped to no
    /// memory.
    pub(super) fn mappings(
        &mut self,
        resource: &ID3D12Resource,
        (now, pool): (u64, &Pool),
        mappings: &mut Vec<Mapping>,
        freed: &mut Vec<Spot>,
    ) -> (u64, u64) {
        let (map, unmap) = self.due(now, idle_ms());
        let counted = |list: &[(u32, Spot)]| u64::try_from(list.len()).unwrap_or(u64::MAX);
        let counts = (counted(&map), counted(&unmap));
        mappings.extend(map.into_iter().filter_map(|(tile, spot)| {
            pool.memory(spot).map(|memory| Mapping {
                resource: resource.clone(),
                at: tile,
                memory: Some(memory),
            })
        }));
        for (tile, spot) in unmap {
            freed.push(spot);
            mappings.push(Mapping {
                resource: resource.clone(),
                at: tile,
                memory: None,
            });
        }
        counts
    }

    /// The tiles an allotment reaches, those with memory, and those mapped.
    pub(super) fn figures(&self) -> (u64, u64, u64) {
        self.every
            .iter()
            .fold((0, 0, 0), |(reached, with_memory, mapped), held| {
                (
                    reached + u64::from(held.users > 0),
                    with_memory + u64::from(held.spot.is_some()),
                    mapped + u64::from(held.mapped),
                )
            })
    }
}

#[cfg(test)]
mod tests;
