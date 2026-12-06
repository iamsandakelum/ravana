//! The card memory host structures lie in, and the scratch their builds
//! use. A structure lies in a range of a buffer of 64 MiB kept in the
//! structures' state, cut on 256 bytes from the first free range that
//! takes it; one past half a buffer has a buffer of its own, let go once
//! its range is, and one of 64 MiB no range of is taken let go once another
//! such stands spare. A range is free again once nothing holds it: not the book
//! of structures, no top level built over it and no list that built,
//! copied or read it, until that list is reset. Structures take 1 GiB at
//! most. A call's builds share one scratch buffer of the card's own memory,
//! taken from a pool by powers of two from 1 MiB and given back to it once
//! the list that used it is reset.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_DESC,
    D3D12_RESOURCE_DIMENSION_BUFFER, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
    D3D12_RESOURCE_STATE_RAYTRACING_ACCELERATION_STRUCTURE, D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
    ID3D12Pageable, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC};
use windows::core::Interface;

use crate::host::Host;
use crate::memory::factory::{self, Buffer, Kind};

/// What a structure's place and size are multiples of.
pub(super) const ALIGNMENT: u64 = 256;

/// The bytes of a buffer of structures.
pub(super) const SLAB: u64 = 64 << 20;

/// The most bytes buffers of structures take together.
pub(super) const MOST: u64 = 1 << 30;

/// The least bytes of a scratch buffer.
const SCRATCH_LEAST: u64 = 1 << 20;

/// The most bytes of scratch buffers the pool keeps.
const SCRATCH_KEPT: u64 = 256 << 20;

/// A range of a buffer of structures, free again once dropped.
#[derive(Debug)]
pub(super) struct Range {
    /// The buffer.
    slab: Arc<Slab>,
    /// Its bytes from the buffer's start.
    start: u64,
    /// Its bytes.
    len: u64,
}

impl Range {
    /// Its card address.
    pub(super) fn gpu(&self) -> u64 {
        self.slab.gpu + self.start
    }

    /// Its bytes.
    pub(super) const fn len(&self) -> u64 {
        self.len
    }
}

impl Drop for Range {
    fn drop(&mut self) {
        self.slab.give(self.start, self.len);
    }
}

/// A buffer of structures and its free ranges.
#[derive(Debug)]
struct Slab {
    /// The buffer, in the structures' state, kept while it is.
    _buffer: ID3D12Resource,
    /// Its card address.
    gpu: u64,
    /// Its bytes.
    size: u64,
    /// Whether it was made for one structure, let go once its range is.
    own: bool,
    /// Its free ranges, by start.
    free: Mutex<BTreeMap<u64, u64>>,
}

// SAFETY: a D3D12 resource is free-threaded, and its free ranges are kept
// behind a lock.
unsafe impl Send for Slab {}
// SAFETY: as above.
unsafe impl Sync for Slab {}

impl Slab {
    /// A range of `len` bytes, a multiple of [`ALIGNMENT`], cut from the
    /// first free range that takes it; none when none does.
    fn take(self: &Arc<Self>, len: u64) -> Option<Arc<Range>> {
        let start = take_range(
            &mut self.free.lock().unwrap_or_else(PoisonError::into_inner),
            len,
        )?;
        Some(Arc::new(Range {
            slab: Arc::clone(self),
            start,
            len,
        }))
    }

    /// Takes back the range of `len` bytes at `start`.
    fn give(&self, start: u64, len: u64) {
        give_range(
            &mut self.free.lock().unwrap_or_else(PoisonError::into_inner),
            start,
            len,
        );
    }

    /// Whether no range of it is taken.
    fn idle(&self) -> bool {
        let free = self.free.lock().unwrap_or_else(PoisonError::into_inner);
        free.len() == 1 && free.get(&0) == Some(&self.size)
    }
}

/// The start of the first free range of `ranges` that takes `len` bytes,
/// cut out of them; none when none does.
pub(super) fn take_range(ranges: &mut BTreeMap<u64, u64>, len: u64) -> Option<u64> {
    let (&start, &size) = ranges.iter().find(|&(_, &size)| size >= len)?;
    ranges.remove(&start);
    if size > len {
        ranges.insert(start + len, size - len);
    }
    Some(start)
}

/// Gives the range of `len` bytes at `start` back to `ranges`, joined to
/// the free ranges it touches.
pub(super) fn give_range(ranges: &mut BTreeMap<u64, u64>, mut start: u64, mut len: u64) {
    if let Some((&before, &size)) = ranges.range(..start).next_back()
        && before + size == start
    {
        ranges.remove(&before);
        start = before;
        len += size;
    }
    if let Some(size) = ranges.remove(&(start + len)) {
        len += size;
    }
    ranges.insert(start, len);
}

/// The buffers of structures made.
static SLABS: Mutex<Vec<Arc<Slab>>> = Mutex::new(Vec::new());

/// The bytes of the buffers of structures, as the last change to them left
/// them, read without their lock.
static BYTES: AtomicU64 = AtomicU64::new(0);

/// Notes the bytes of `slabs`, the buffers of structures as they are now.
fn note_bytes(slabs: &[Arc<Slab>]) {
    BYTES.store(slabs.iter().map(|slab| slab.size).sum(), Ordering::Relaxed);
}

/// The bytes of the buffers of structures, read without their lock.
pub(super) fn bytes() -> u64 {
    BYTES.load(Ordering::Relaxed)
}

/// A range of `len` bytes for a structure on `host`, on [`ALIGNMENT`]: of
/// the first buffer with room, else of one made for it, the size of
/// [`SLAB`], or its own past half of one; buffers made for one structure
/// whose range went are let go first, and shared ones no range of is taken
/// but the first such. None when [`MOST`] would be passed or the device
/// refuses the buffer.
pub(super) fn take(host: &Host, len: u64) -> Option<Arc<Range>> {
    let len = len.max(1).div_ceil(ALIGNMENT) * ALIGNMENT;
    let mut slabs = SLABS.lock().unwrap_or_else(PoisonError::into_inner);
    let mut spare = false;
    let (idle, kept): (Vec<_>, Vec<_>) = slabs
        .drain(..)
        .partition(|slab| let_go(slab.idle(), slab.own, &mut spare));
    *slabs = kept;
    if !idle.is_empty() {
        note_bytes(&slabs);
        crate::resource::release::elsewhere(idle);
    }
    let own = len > SLAB / 2;
    if !own && let Some(range) = slabs.iter().find_map(|slab| slab.take(len)) {
        return Some(range);
    }
    let size = if own { len } else { SLAB };
    let used: u64 = slabs.iter().map(|slab| slab.size).sum();
    if used + size > MOST {
        return None;
    }
    let slab = Arc::new(made(host, size, own)?);
    let range = slab.take(len);
    slabs.push(slab);
    note_bytes(&slabs);
    range
}

/// Whether a buffer of structures goes: `idle` when no range of it is
/// taken, `own` when made for one structure, and `spare` whether an idle
/// shared one stands kept already, which it then says.
pub(super) fn let_go(idle: bool, own: bool, spare: &mut bool) -> bool {
    let gone = idle && (own || *spare);
    *spare |= idle && !own;
    gone
}

/// The buffers of structures and their bytes.
pub(super) fn figures() -> (usize, u64) {
    let slabs = SLABS.lock().unwrap_or_else(PoisonError::into_inner);
    (slabs.len(), slabs.iter().map(|slab| slab.size).sum())
}

/// A buffer of structures of `size` bytes on `host`, in the structures'
/// state, made for one structure when `own`.
fn made(host: &Host, size: u64, own: bool) -> Option<Slab> {
    let properties = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_DEFAULT,
        ..D3D12_HEAP_PROPERTIES::default()
    };
    let description = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Alignment: 0,
        Width: size,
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
    let device = host.device();
    let mut buffer: Option<ID3D12Resource> = None;
    let made = unsafe {
        device.CreateCommittedResource(
            &raw const properties,
            crate::residency::heap_flags(D3D12_HEAP_FLAG_NONE),
            &raw const description,
            D3D12_RESOURCE_STATE_RAYTRACING_ACCELERATION_STRUCTURE,
            None,
            &raw mut buffer,
        )
    };
    if let Err(error) = made {
        crate::failure::if_lost(|| {
            format!("making a buffer of {size} bytes for ray-tracing structures")
        });
        tracing::warn!(target: "d3d12", %error, size, "a buffer for ray-tracing structures could not be made");
        return None;
    }
    let buffer = buffer?;
    crate::removal::name(&buffer, || {
        format!("ray-tracing structures, {} MiB", size >> 20)
    });
    let resident = buffer
        .cast::<ID3D12Pageable>()
        .map_err(|error| error.to_string())
        .and_then(|pageable| {
            crate::residency::make_resident(device, &pageable, crate::residency::Maker::Structure)
                .map_err(|error| error.to_string())
        });
    if let Err(error) = resident {
        tracing::warn!(target: "d3d12", %error, size, "a buffer for ray-tracing structures could not be made resident");
        return None;
    }
    let gpu = unsafe { buffer.GetGPUVirtualAddress() };
    Some(Slab {
        _buffer: buffer,
        gpu,
        size,
        own,
        free: Mutex::new(BTreeMap::from([(0, size)])),
    })
}

/// The scratch buffers given back, and their bytes.
static SCRATCH: Mutex<(Vec<Buffer>, u64)> = Mutex::new((Vec::new(), 0));

/// The bytes of the scratch buffers made and not let go, read without a
/// lock.
static SCRATCH_MADE: AtomicU64 = AtomicU64::new(0);

/// The bytes of the scratch buffers made and not let go, read without a
/// lock.
pub(super) fn scratch_made() -> u64 {
    SCRATCH_MADE.load(Ordering::Relaxed)
}

/// The bytes of the scratch buffers the pool keeps.
pub(super) fn scratch_kept() -> u64 {
    SCRATCH.lock().unwrap_or_else(PoisonError::into_inner).1
}

/// The size of the scratch buffer for `len` bytes: the next power of two
/// from 1 MiB.
pub(super) fn scratch_size(len: u64) -> u64 {
    len.max(SCRATCH_LEAST)
        .checked_next_power_of_two()
        .unwrap_or(len)
}

/// A scratch buffer of the card's own memory of at least `len` bytes on
/// `host`: one given back of [`scratch_size`]'s size, else one made so;
/// none when the device refuses it.
pub(super) fn scratch(host: &Host, len: u64) -> Option<Buffer> {
    let size = scratch_size(len);
    let kept = {
        let mut pool = SCRATCH.lock().unwrap_or_else(PoisonError::into_inner);
        let found = pool.0.iter().position(|buffer| buffer.size == size);
        found.map(|place| {
            let buffer = pool.0.swap_remove(place);
            pool.1 -= buffer.size;
            buffer
        })
    };
    if kept.is_some() {
        return kept;
    }
    let buffer = factory::make_for_lists(host, Kind::Unordered, size)?;
    crate::removal::name(&buffer.resource, || {
        format!("ray-tracing build scratch, {} MiB", size >> 20)
    });
    SCRATCH_MADE.fetch_add(buffer.size, Ordering::Relaxed);
    Some(buffer)
}

/// Takes back `buffer`, a scratch buffer its list is done with: kept while
/// the pool stays within 256 MiB, else let go on the releasing thread.
pub(super) fn scratch_back(buffer: Buffer) {
    let mut pool = SCRATCH.lock().unwrap_or_else(PoisonError::into_inner);
    if pool.1 + buffer.size > SCRATCH_KEPT {
        drop(pool);
        SCRATCH_MADE.fetch_sub(buffer.size, Ordering::Relaxed);
        crate::resource::release::elsewhere(buffer);
        return;
    }
    pool.1 += buffer.size;
    pool.0.push(buffer);
}
