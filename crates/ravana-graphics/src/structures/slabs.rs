//! The card memory host structures lie in, and the scratch their builds
//! use. A structure lies in a range of a buffer of 64 MiB kept in the
//! structures' state, cut on 256 bytes from the first free range that
//! takes it; one past half a buffer has a buffer of its own, let go once
//! its range is, and one of 64 MiB no range of is taken let go once another
//! such stands spare. A range is free again once nothing holds it: not the book
//! of structures, no top level built over it and no list that built,
//! copied or read it, until that list is reset; a top level's range holds
//! the table of the bottom levels the top level the card finds built in it
//! last names (`instances`). A range keeps a slot among
//! the stamps that tell what the card built in it while it lives
//! (`stamps`). Structures take 1 GiB at
//! most. A call's builds share one scratch buffer of the card's own memory,
//! taken from a pool, the smallest kept that takes it if at most twice
//! what one made for it would be, else one made the next multiple over it
//! of a sixteenth of a power of two, 1 MiB at least; given back to the
//! pool once the list that used it is reset. The pool keeps what the most
//! scratch out at once over the last four to eight seconds needs, within a
//! thirty-second of the card's line, and with the card over its line only
//! the last four seconds' need, letting the largest go first. While the
//! caches on the card give way (`crate::memory::way`, the texture detail
//! `larp mode`), the spares' line stands for the card's line where it is
//! lower, and past it no buffer of 64 MiB stands spare, what goes counted
//! as given way.

use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_DESC,
    D3D12_RESOURCE_DIMENSION_BUFFER, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
    D3D12_RESOURCE_STATE_RAYTRACING_ACCELERATION_STRUCTURE, D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
    ID3D12Pageable, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC};
use windows::core::Interface;

use super::reserved;
use crate::host::Host;
use crate::memory::factory::{self, Buffer, Kind};
use crate::memory::way::{self, Cache};

/// What a structure's place and size are multiples of.
pub(super) const ALIGNMENT: u64 = 256;

/// The bytes of a buffer of structures.
pub(super) const SLAB: u64 = 64 << 20;

/// The most bytes buffers of structures take together.
pub(super) const MOST: u64 = 1 << 30;

/// The least bytes of a scratch buffer.
const SCRATCH_LEAST: u64 = 1 << 20;

/// The parts of the power of two over an ask that a scratch buffer made
/// for it is a multiple of one of.
const SCRATCH_PARTS: u64 = 16;

/// The scratch kept takes at most the card's line over this.
const SCRATCH_LINE_SHARE: u64 = 32;

/// The most bytes of scratch kept where the card tells no line.
const SCRATCH_KEPT_UNKNOWN: u64 = 256 << 20;

/// How long a window of the scratch's need lasts.
const SCRATCH_WINDOW: Duration = Duration::from_secs(4);

/// A range of a buffer of structures, free again once dropped.
#[derive(Debug)]
pub(super) struct Range {
    /// The buffer.
    slab: Arc<Slab>,
    /// Its bytes from the buffer's start.
    start: u64,
    /// Its bytes.
    len: u64,
    /// Its slot among the stamps telling what the card built in it; none
    /// past the slots.
    slot: Option<super::stamps::Slot>,
    /// The table of the bottom levels the top level the card finds built
    /// in it last names.
    named: super::instances::Named,
}

impl Range {
    /// Its card address.
    pub(super) fn gpu(&self) -> u64 {
        self.slab.gpu + self.start
    }

    /// The table of the bottom levels the top level the card finds built
    /// in it last names, which it holds.
    pub(super) const fn named(&self) -> &super::instances::Named {
        &self.named
    }

    /// Its bytes.
    pub(super) const fn len(&self) -> u64 {
        self.len
    }

    /// Its slot among the stamps, or [`super::stamps::NO_SLOT`] for none.
    pub(super) fn slot(&self) -> u32 {
        self.slot
            .as_ref()
            .map_or(super::stamps::NO_SLOT, super::stamps::Slot::place)
    }
}

impl Drop for Range {
    fn drop(&mut self) {
        self.slab.give(self.start, self.len);
        TAKEN.fetch_sub(self.len, Ordering::Relaxed);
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
    /// Where a range of `len` bytes, a multiple of [`ALIGNMENT`], starts,
    /// cut from the first free range that takes it; none when none does.
    fn cut(&self, len: u64) -> Option<u64> {
        take_range(
            &mut self.free.lock().unwrap_or_else(PoisonError::into_inner),
            len,
        )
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

/// The bytes of the ranges taken and not given back, read without a lock.
static TAKEN: AtomicU64 = AtomicU64::new(0);

/// The bytes of the ranges taken and not given back, read without a lock.
pub(super) fn taken() -> u64 {
    TAKEN.load(Ordering::Relaxed)
}

/// The bytes of the buffers of structures no range takes, read without
/// their locks.
pub(super) fn spare() -> u64 {
    bytes().saturating_sub(TAKEN.load(Ordering::Relaxed))
}

/// A range of `len` bytes for a structure on `host`, on [`ALIGNMENT`], with
/// a slot among the stamps where one is free: of the first buffer with
/// room, else of one made for it, the size of [`SLAB`], or its own past
/// half of one; buffers made for one structure whose range went are let go
/// first, and shared ones no range of is taken but the first such, or
/// every one while the caches on the card give way past the spares' line
/// (`crate::memory::way`), counted then. None when [`MOST`] would be passed
/// or the device refuses the buffer.
pub(super) fn take(host: &Host, len: u64) -> Option<Arc<Range>> {
    let len = len.max(1).div_ceil(ALIGNMENT) * ALIGNMENT;
    let slot = super::stamps::take(host);
    let mut slabs = SLABS.lock().unwrap_or_else(PoisonError::into_inner);
    let giving = way::now(Cache::Spares);
    let mut spare = giving;
    let (idle, kept): (Vec<_>, Vec<_>) = slabs
        .drain(..)
        .partition(|slab| let_go(slab.idle(), slab.own, &mut spare));
    *slabs = kept;
    if giving {
        let shared = idle.iter().filter(|slab| !slab.own);
        let count = u64::try_from(shared.clone().count()).unwrap_or(u64::MAX);
        way::gave(Cache::Spares, count, shared.map(|slab| slab.size).sum());
    }
    if !idle.is_empty() {
        note_bytes(&slabs);
        crate::resource::release::elsewhere(idle);
    }
    let own = len > SLAB / 2;
    let found = (!own)
        .then(|| {
            slabs
                .iter()
                .find_map(|slab| Some((Arc::clone(slab), slab.cut(len)?)))
        })
        .flatten();
    let (slab, start) = found.or_else(|| made_for(host, &mut slabs, len, own))?;
    TAKEN.fetch_add(len, Ordering::Relaxed);
    Some(Arc::new(Range {
        slab,
        start,
        len,
        slot,
        named: super::instances::Named::default(),
    }))
}

/// A buffer of structures made on `host` for a range of `len` bytes, its
/// own when `own`, else of [`SLAB`], put among `slabs`, with where the
/// range starts in it; none when [`MOST`] would be passed or the device
/// refuses the buffer.
fn made_for(
    host: &Host,
    slabs: &mut Vec<Arc<Slab>>,
    len: u64,
    own: bool,
) -> Option<(Arc<Slab>, u64)> {
    let size = if own { len } else { SLAB };
    let used: u64 = slabs.iter().map(|slab| slab.size).sum();
    if used + size > MOST {
        return None;
    }
    let slab = Arc::new(made(host, size, own)?);
    let start = slab.cut(len)?;
    slabs.push(Arc::clone(&slab));
    note_bytes(slabs);
    Some((slab, start))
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

/// The most bytes of scratch out at once over this window and the last,
/// the need the pool keeps scratch for.
#[derive(Clone, Copy, Debug)]
pub(super) struct Need {
    /// The most out at once this window.
    now: u64,
    /// The most out at once the window before.
    before: u64,
    /// When this window began, once one has.
    start: Option<Instant>,
}

impl Need {
    /// A need nothing was seen of yet.
    pub(super) const fn new() -> Self {
        Self {
            now: 0,
            before: 0,
            start: None,
        }
    }

    /// Begins a new window at `at` once this one has lasted
    /// [`SCRATCH_WINDOW`], `out` bytes out then; the window before is
    /// taken as `out` where a whole window passed unseen.
    pub(super) fn roll(&mut self, at: Instant, out: u64) {
        let start = *self.start.get_or_insert(at);
        let gone = at.saturating_duration_since(start);
        if gone < SCRATCH_WINDOW {
            return;
        }
        self.before = if gone < SCRATCH_WINDOW * 2 {
            self.now
        } else {
            out
        };
        self.now = out;
        self.start = Some(at);
    }

    /// Notes `out` bytes out at once.
    pub(super) fn saw(&mut self, out: u64) {
        self.now = self.now.max(out);
    }

    /// The bytes of scratch to keep, the card's use and line as `card`
    /// tells them: the most out at once over this window and the last,
    /// within a thirty-second of the line, or 256 MiB where the card tells
    /// none; with the card over its line, this window's alone, so the
    /// buffers of a burst past go at once.
    pub(super) fn kept(&self, card: Option<(u64, u64)>) -> u64 {
        match card {
            None => self.now.max(self.before).min(SCRATCH_KEPT_UNKNOWN),
            Some((used, line)) => {
                let need = if used > line {
                    self.now
                } else {
                    self.now.max(self.before)
                };
                need.min(line / SCRATCH_LINE_SHARE)
            }
        }
    }
}

/// The scratch pool: the buffers given back, the bytes out and the need
/// they are kept for.
struct Scratch {
    /// The buffers given back.
    kept: Vec<Buffer>,
    /// Their bytes.
    kept_bytes: u64,
    /// The bytes of the buffers taken and not given back.
    out: u64,
    /// The need.
    need: Need,
}

impl Scratch {
    /// Counts `bytes` more out.
    fn taken(&mut self, bytes: u64) {
        self.need.roll(Instant::now(), self.out);
        self.out += bytes;
        self.need.saw(self.out);
    }

    /// Takes back `buffer`, `card` the card's use and line where told,
    /// and gives up the buffers the need no longer keeps.
    fn given(&mut self, buffer: Buffer, card: Option<(u64, u64)>) -> Vec<Buffer> {
        self.need.roll(Instant::now(), self.out);
        self.out = self.out.saturating_sub(buffer.size);
        self.kept_bytes += buffer.size;
        self.kept.push(buffer);
        let sizes: Vec<u64> = self.kept.iter().map(|buffer| buffer.size).collect();
        let mut places = beyond(&sizes, self.need.kept(card));
        places.sort_unstable_by(|one, other| other.cmp(one));
        places
            .into_iter()
            .map(|place| {
                let buffer = self.kept.swap_remove(place);
                self.kept_bytes -= buffer.size;
                buffer
            })
            .collect()
    }
}

/// The scratch pool.
static SCRATCH: Mutex<Scratch> = Mutex::new(Scratch {
    kept: Vec::new(),
    kept_bytes: 0,
    out: 0,
    need: Need::new(),
});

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
    SCRATCH
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .kept_bytes
}

/// The size of the scratch buffer made for `len` bytes: the next multiple
/// of a sixteenth of the power of two over it, of 1 MiB at least.
pub(super) fn scratch_size(len: u64) -> u64 {
    let len = len.max(SCRATCH_LEAST);
    let step = (len.checked_next_power_of_two().unwrap_or(len) / SCRATCH_PARTS).max(SCRATCH_LEAST);
    len.checked_next_multiple_of(step).unwrap_or(len)
}

/// Which of buffers of `sizes` serves `len` bytes: the smallest that takes
/// them, if no more than twice what one made for them would take.
pub(super) fn fitting(sizes: impl Iterator<Item = u64>, len: u64) -> Option<usize> {
    let most = scratch_size(len).saturating_mul(2);
    sizes
        .enumerate()
        .filter(|&(_, size)| size >= len && size <= most)
        .min_by_key(|&(_, size)| size)
        .map(|(place, _)| place)
}

/// The places of the buffers of `sizes` to let go so the rest keep `most`
/// bytes at most, the largest first.
pub(super) fn beyond(sizes: &[u64], most: u64) -> Vec<usize> {
    let mut order: Vec<usize> = (0..sizes.len()).collect();
    order.sort_unstable_by_key(|&place| Reverse(sizes[place]));
    let mut left: u64 = sizes.iter().sum();
    let mut gone = Vec::new();
    for place in order {
        if left <= most {
            break;
        }
        left -= sizes[place];
        gone.push(place);
    }
    gone
}

/// A scratch buffer of the card's own memory of at least `len` bytes on
/// `host`: the kept one [`fitting`] chooses, else one made of
/// [`scratch_size`]'s size; none when the device refuses it.
pub(super) fn scratch(host: &Host, len: u64) -> Option<Buffer> {
    {
        let mut pool = SCRATCH.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(place) = fitting(pool.kept.iter().map(|buffer| buffer.size), len) {
            let buffer = pool.kept.swap_remove(place);
            pool.kept_bytes -= buffer.size;
            pool.taken(buffer.size);
            return Some(buffer);
        }
    }
    let size = scratch_size(len);
    let buffer = factory::make_for_lists(host, Kind::Unordered, size)?;
    crate::removal::name(&buffer.resource, || {
        format!("ray-tracing build scratch, {} MiB", size >> 20)
    });
    SCRATCH_MADE.fetch_add(buffer.size, Ordering::Relaxed);
    SCRATCH
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .taken(buffer.size);
    Some(buffer)
}

/// Lets go every scratch buffer the pool keeps and forgets the need it
/// kept them for, so host structures' memory holds no scratch of earlier
/// work: for a test that bounds that memory, whose bound must stand
/// against its own work alone. The buffers go on the releasing thread, out
/// of the bytes made.
#[cfg(test)]
pub(super) fn scratch_let_go() {
    let gone = {
        let mut pool = SCRATCH.lock().unwrap_or_else(PoisonError::into_inner);
        pool.kept_bytes = 0;
        pool.need = Need::new();
        std::mem::take(&mut pool.kept)
    };
    for buffer in gone {
        SCRATCH_MADE.fetch_sub(buffer.size, Ordering::Relaxed);
        crate::resource::release::elsewhere(buffer);
    }
}

/// Leaves in the pool a scratch buffer of at least `bytes` made on `host`
/// whose need has lapsed, as earlier work leaves one: the next buffer given
/// back lets it go, and host structures' memory drops by it then.
#[cfg(test)]
pub(super) fn scratch_left(host: &Host, bytes: u64) {
    let Some(buffer) = scratch(host, bytes) else {
        return;
    };
    let mut pool = SCRATCH.lock().unwrap_or_else(PoisonError::into_inner);
    pool.out = pool.out.saturating_sub(buffer.size);
    pool.kept_bytes += buffer.size;
    pool.kept.push(buffer);
    pool.need = Need::new();
}

/// Takes back `buffer`, a scratch buffer its list is done with, into the
/// pool, which keeps what the scene's need and the card's line allow
/// ([`Need::kept`]), the spares' line standing for the card's where lower
/// while the caches on the card give way (`crate::memory::way`), and lets
/// the largest beyond it go on the releasing thread, counted as given way
/// past the spares' line.
pub(super) fn scratch_back(buffer: Buffer) {
    let card = crate::host::host()
        .and_then(reserved::card)
        .map(|(used, line)| {
            let spares = way::line_now(Cache::Spares).unwrap_or(line);
            (used, line.min(spares))
        });
    let gone = SCRATCH
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .given(buffer, card);
    if way::now(Cache::Spares) {
        let count = u64::try_from(gone.len()).unwrap_or(u64::MAX);
        way::gave(
            Cache::Spares,
            count,
            gone.iter().map(|buffer| buffer.size).sum(),
        );
    }
    for buffer in gone {
        SCRATCH_MADE.fetch_sub(buffer.size, Ordering::Relaxed);
        crate::resource::release::elsewhere(buffer);
    }
}
