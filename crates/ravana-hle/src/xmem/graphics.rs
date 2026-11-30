//! Committed graphics memory: memory whose protection says the GPU reaches
//! it lives in page-file sections, which the graphics layer opens as heaps
//! of the PC's GPU, so shaders reach the game's bytes where the CPU sees
//! them. Commits up to [`CHUNK`] take slices of shared chunk sections;
//! larger ones get a section of their own, so a commit is one view of one
//! section, mapped into a placeholder at the address the game gets, and its
//! pages lie side by side for the GPU as they do for the CPU. Only commits
//! larger than [`MAX_SECTION`], which the GPU cannot open as one heap, are
//! cut into several views.
//!
//! Ravana's books hold every allocation it made this way and every view in
//! it. Decommitting a whole view unmaps it and leaves its placeholder;
//! decommitting part of one zeroes that part and keeps it mapped, so other
//! threads using the rest never fault; committing there again maps fresh
//! slices into the gaps.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use ravana_core::memory::{Class, Event, Section as Shown};
use ravana_sys::section::{Section, View};
use ravana_sys::vm::{self, Placement};

use super::{budget, events, physical, region};

/// Bytes of a chunk that small commits share.
pub(crate) const CHUNK: usize = 64 << 20;

/// The unit views are cut on: the host's allocation granularity.
pub(crate) const UNIT: usize = 0x1_0000;

/// The largest section Ravana makes: the PC's GPU refuses to open one of
/// 4 GiB or more as a heap.
pub(crate) const MAX_SECTION: usize = 3 << 30;

/// The bytes of a host page, the unit of decommitment.
const HOST_PAGE: usize = 0x1000;

/// `MEM_RESERVE | MEM_RESERVE_PLACEHOLDER`.
const RESERVE_PLACEHOLDER: u32 = 0x4_2000;

/// `MEM_COMMIT`.
const MEM_COMMIT: u32 = 0x1000;

/// `MEM_RESERVE`.
const MEM_RESERVE: u32 = 0x2000;

/// `MEM_REPLACE_PLACEHOLDER`.
const MEM_REPLACE_PLACEHOLDER: u32 = 0x4000;

/// `MEM_DECOMMIT`.
const MEM_DECOMMIT: u32 = 0x4000;

/// `MEM_RELEASE`.
const MEM_RELEASE: u32 = 0x8000;

/// `VirtualFree`'s flag that keeps a placeholder.
const MEM_PRESERVE_PLACEHOLDER: u32 = 0x2;

/// `VirtualQuery`'s state of reserved memory.
const RESERVED: u32 = 0x2000;

/// `PAGE_NOACCESS`.
const PAGE_NOACCESS: u32 = 0x01;

/// `PAGE_READWRITE`, the protection views are mapped with.
const PAGE_READWRITE: u32 = 0x04;

/// Graphics commits that stayed private, so the GPU cannot reach them.
static PRIVATE: AtomicU64 = AtomicU64::new(0);

/// Protection changes on views that the host refused.
static UNPROTECTED: AtomicU64 = AtomicU64::new(0);

/// Every allocation and view of graphics memory, and the shared chunks.
static BOOKS: Mutex<Books> = Mutex::new(Books::new());

/// A section graphics memory is cut from.
#[derive(Debug)]
struct Chunk {
    /// Its id for the graphics layer.
    id: u64,
    /// The section.
    section: Section,
    /// A view of all of it, made on first use, through which Ravana zeroes
    /// memory; `None` when the host refused it.
    window: OnceLock<Option<View>>,
}

impl Chunk {
    /// A new chunk of `bytes`, or `None` when the host has no memory.
    fn new(bytes: usize) -> Option<Arc<Self>> {
        match Section::new(bytes) {
            Ok(section) => Some(Arc::new(Self {
                id: events::section_id(),
                section,
                window: OnceLock::new(),
            })),
            Err(error) => {
                tracing::warn!(target: "xmem", bytes, %error, "no section for graphics memory");
                None
            }
        }
    }

    /// The chunk as the graphics layer is told of it.
    fn shown(&self) -> Shown {
        Shown {
            id: self.id,
            handle: self.section.raw_handle().0.addr(),
            bytes: self.section.size() as u64,
        }
    }

    /// Zeroes `[offset, offset + bytes)` of the chunk. Returns false when
    /// the chunk has no view or the range runs past it.
    fn zero(&self, offset: usize, bytes: usize) -> bool {
        let Some(window) = self
            .window
            .get_or_init(|| self.section.map_within(region::HOST_VIEWS).ok())
            .as_ref()
        else {
            return false;
        };
        if offset
            .checked_add(bytes)
            .is_none_or(|end| end > window.size())
        {
            return false;
        }
        let first = window.as_ptr().wrapping_add(offset);
        unsafe { first.write_bytes(0, bytes) };
        true
    }
}

impl Drop for Chunk {
    /// Tells the graphics layer the section is gone.
    fn drop(&mut self) {
        events::emit(&Event::Released { section: self.id });
    }
}

/// Part of a chunk handed out: where it starts, and how much of it was in
/// use before and must be zeroed.
#[derive(Debug)]
struct Taken {
    /// The chunk.
    chunk: Arc<Chunk>,
    /// Where the part starts in it.
    offset: usize,
    /// Whether the chunk is shared rather than the part's own.
    shared: bool,
    /// Bytes from the start of the part that held data before.
    dirty: usize,
}

/// One view of a chunk mapped at a game address.
#[derive(Debug)]
struct Slice {
    /// Bytes mapped.
    bytes: usize,
    /// The chunk shown.
    chunk: Arc<Chunk>,
    /// Where the view starts in the chunk.
    offset: usize,
    /// Whether the chunk is shared rather than the view's own.
    shared: bool,
}

/// An allocation of graphics memory Ravana made for the game.
#[derive(Debug, Clone, Copy)]
struct Allocation {
    /// Bytes reserved, a multiple of [`UNIT`].
    bytes: usize,
    /// The host protection its views get.
    protect: u32,
    /// The class declared for it.
    class: Option<Class>,
}

/// A shared chunk, its free runs and how far it was ever handed out.
#[derive(Debug)]
struct Pool {
    /// The chunk.
    chunk: Arc<Chunk>,
    /// Free runs: offset to length.
    free: BTreeMap<usize, usize>,
    /// The end of the part ever handed out; bytes below it may hold data.
    used: usize,
}

impl Pool {
    /// A pool of a fresh chunk, all free.
    fn new(chunk: Arc<Chunk>) -> Self {
        Self {
            chunk,
            free: BTreeMap::from([(0, CHUNK)]),
            used: 0,
        }
    }

    /// Takes `bytes` first-fit: the offset, and the bytes from it that held
    /// data before.
    fn take(&mut self, bytes: usize) -> Option<(usize, usize)> {
        let (start, length) = self
            .free
            .iter()
            .find(|&(_, &length)| length >= bytes)
            .map(|(&start, &length)| (start, length))?;
        self.free.remove(&start);
        if length > bytes {
            self.free.insert(start + bytes, length - bytes);
        }
        let dirty = self.used.saturating_sub(start).min(bytes);
        self.used = self.used.max(start + bytes);
        Some((start, dirty))
    }

    /// Gives `[offset, offset + bytes)` back, joined with free neighbours.
    fn give(&mut self, offset: usize, bytes: usize) {
        let mut start = offset;
        let mut length = bytes;
        let before = self
            .free
            .range(..offset)
            .next_back()
            .map(|(&first, &run)| (first, run));
        if let Some((first, run)) = before
            && first + run == offset
        {
            self.free.remove(&first);
            start = first;
            length += run;
        }
        if let Some(run) = self.free.remove(&(offset + bytes)) {
            length += run;
        }
        self.free.insert(start, length);
    }
}

/// Every allocation and view of graphics memory, and the shared chunks.
#[derive(Debug)]
struct Books {
    /// The shared chunks.
    pools: Vec<Pool>,
    /// Allocations by start.
    allocations: BTreeMap<usize, Allocation>,
    /// Views by start.
    views: BTreeMap<usize, Slice>,
}

impl Books {
    /// Nothing allocated.
    const fn new() -> Self {
        Self {
            pools: Vec::new(),
            allocations: BTreeMap::new(),
            views: BTreeMap::new(),
        }
    }

    /// Takes `bytes` of chunk memory: a section of their own above
    /// [`CHUNK`], else part of a shared chunk.
    fn take(&mut self, bytes: usize) -> Option<Taken> {
        if bytes > CHUNK {
            return Some(Taken {
                chunk: Chunk::new(bytes)?,
                offset: 0,
                shared: false,
                dirty: 0,
            });
        }
        for pool in &mut self.pools {
            if let Some((offset, dirty)) = pool.take(bytes) {
                return Some(Taken {
                    chunk: Arc::clone(&pool.chunk),
                    offset,
                    shared: true,
                    dirty,
                });
            }
        }
        let mut pool = Pool::new(Chunk::new(CHUNK)?);
        let (offset, dirty) = pool.take(bytes)?;
        let chunk = Arc::clone(&pool.chunk);
        self.pools.push(pool);
        Some(Taken {
            chunk,
            offset,
            shared: true,
            dirty,
        })
    }

    /// Gives a view's chunk memory back: to its pool when the chunk is
    /// shared; a chunk of its own goes with its last view.
    fn give(&mut self, slice: Slice) {
        let Slice {
            bytes,
            chunk,
            offset,
            shared,
        } = slice;
        if shared
            && let Some(pool) = self
                .pools
                .iter_mut()
                .find(|pool| Arc::ptr_eq(&pool.chunk, &chunk))
        {
            pool.give(offset, bytes);
        }
        drop(chunk);
    }

    /// Maps fresh chunk memory into the placeholder that exactly covers
    /// `[at, at + bytes)`, protected as `allocation` says: one view, or one
    /// per [`MAX_SECTION`] for more. Returns false, with nothing mapped,
    /// when the host refuses.
    fn map(&mut self, at: usize, bytes: usize, allocation: Allocation) -> bool {
        let mut start = at;
        let end = at + bytes;
        while start < end {
            let piece = (end - start).min(MAX_SECTION);
            if piece < end - start {
                let _ = unsafe { vm::ensure_boundary(start + piece) };
            }
            if !self.map_piece(start, piece, allocation) {
                for view in self.views_in(at, start) {
                    self.unmap(view);
                }
                let _ = unsafe { vm::coalesce_placeholders(at, bytes) };
                return false;
            }
            start += piece;
        }
        true
    }

    /// Maps `bytes` of fresh chunk memory, at most [`MAX_SECTION`], into the
    /// placeholder that exactly covers `[at, at + bytes)`. Returns false,
    /// with the chunk memory given back, when the host refuses.
    fn map_piece(&mut self, at: usize, bytes: usize, allocation: Allocation) -> bool {
        let Some(taken) = self.take(bytes) else {
            return false;
        };
        if let Err(error) = vm::map_view(
            taken.chunk.section.raw_handle(),
            at,
            taken.offset as u64,
            bytes,
        ) {
            tracing::warn!(
                target: "xmem",
                at = format_args!("{at:#x}"),
                bytes,
                %error,
                "graphics memory could not be mapped"
            );
            self.give(Slice {
                bytes,
                chunk: taken.chunk,
                offset: taken.offset,
                shared: taken.shared,
            });
            return false;
        }
        if taken.dirty > 0 && !taken.chunk.zero(taken.offset, taken.dirty) {
            unsafe { std::ptr::with_exposed_provenance_mut::<u8>(at).write_bytes(0, taken.dirty) };
        }
        if allocation.protect != PAGE_READWRITE {
            protect(at, bytes, allocation.protect);
        }
        events::emit(&Event::Mapped {
            va: at as u64,
            bytes: bytes as u64,
            section: taken.chunk.shown(),
            offset: taken.offset as u64,
            class: allocation.class,
        });
        budget::committed(bytes);
        self.views.insert(
            at,
            Slice {
                bytes,
                chunk: taken.chunk,
                offset: taken.offset,
                shared: taken.shared,
            },
        );
        true
    }

    /// Unmaps the view at `at`, leaving its placeholder, and gives its chunk
    /// memory back zeroed when it is shared. Returns false when the host
    /// refuses.
    fn unmap(&mut self, at: usize) -> bool {
        let Some(slice) = self.views.remove(&at) else {
            return true;
        };
        if let Err(error) = unsafe { vm::unmap_view(at) } {
            tracing::warn!(target: "xmem", at = format_args!("{at:#x}"), %error, "graphics memory could not be unmapped");
            self.views.insert(at, slice);
            return false;
        }
        events::emit(&Event::Unmapped {
            va: at as u64,
            bytes: slice.bytes as u64,
        });
        budget::decommitted(slice.bytes);
        self.give(slice);
        true
    }

    /// The allocation holding `address`: its start and record.
    fn allocation_at(&self, address: usize) -> Option<(usize, Allocation)> {
        self.allocations
            .range(..=address)
            .next_back()
            .map(|(&start, &allocation)| (start, allocation))
            .filter(|&(start, allocation)| address < start + allocation.bytes)
    }

    /// The starts of the views overlapping `[start, end)`.
    fn views_in(&self, start: usize, end: usize) -> Vec<usize> {
        let first = self
            .views
            .range(..=start)
            .next_back()
            .filter(|&(&at, slice)| at + slice.bytes > start)
            .map(|(&at, _)| at);
        first
            .into_iter()
            .chain(self.views.range(start..end).map(|(&at, _)| at))
            .collect::<std::collections::BTreeSet<usize>>()
            .into_iter()
            .collect()
    }
}

/// Locks the books.
fn books() -> MutexGuard<'static, Books> {
    BOOKS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Sets the protection of `[at, at + bytes)` of views, counting refusals.
fn protect(at: usize, bytes: usize, protection: u32) {
    if let Err(error) = unsafe { vm::protect(at, bytes, protection) } {
        let count = UNPROTECTED.fetch_add(1, Ordering::Relaxed) + 1;
        if count <= 4 || count.is_power_of_two() {
            tracing::warn!(
                target: "xmem",
                at = format_args!("{at:#x}"),
                protection = format_args!("{protection:#x}"),
                refusals = count,
                %error,
                "graphics memory keeps its old protection"
            );
        }
    }
}

/// `value` rounded up to a multiple of `unit`, a power of two.
const fn round_up(value: usize, unit: usize) -> usize {
    value.saturating_add(unit - 1) & !(unit - 1)
}

/// Commits graphics memory the game asked for with host allocation type
/// `kind`, host protection `protect` and console class `class`: a fresh
/// reservation at `base` or within `placement`, the placeholder at `base`
/// the game is replacing, or more of an allocation Ravana made. Returns the
/// address, or `None` when this is not for the books or they cannot place
/// it, so the caller commits as before.
pub(crate) fn commit(
    base: usize,
    size: usize,
    kind: u32,
    protect: u32,
    placement: Placement,
    class: Option<Class>,
) -> Option<usize> {
    let allocation = Allocation {
        bytes: 0,
        protect,
        class,
    };
    let address = if kind & MEM_REPLACE_PLACEHOLDER != 0 {
        in_place(base, size, allocation)
    } else if kind & MEM_RESERVE != 0 || base == 0 {
        reserve(base, size, placement, allocation)
    } else if kind & MEM_COMMIT != 0 {
        recommit(base, size, protect)
    } else {
        None
    };
    if address.is_none() {
        let count = PRIVATE.fetch_add(1, Ordering::Relaxed) + 1;
        if count <= 4 || count.is_power_of_two() {
            tracing::warn!(
                target: "xmem",
                base = format_args!("{base:#x}"),
                size = format_args!("{size:#x}"),
                kind = format_args!("{kind:#x}"),
                private = count,
                "graphics memory stays private; the GPU cannot reach it"
            );
        }
    }
    address
}

/// A block of graphics memory of at least `size` bytes within `placement`,
/// declared `class`, as the game's default allocator hands out. Returns
/// its address, or `None` when the host has no memory.
pub(crate) fn block(size: usize, placement: Placement, class: Class) -> Option<usize> {
    reserve(
        0,
        size.max(1),
        placement,
        Allocation {
            bytes: 0,
            protect: PAGE_READWRITE,
            class: Some(class),
        },
    )
}

/// Reserves a placeholder at `base`, or within `placement` when it is 0,
/// and maps fresh chunk memory into all of it.
fn reserve(
    base: usize,
    size: usize,
    placement: Placement,
    allocation: Allocation,
) -> Option<usize> {
    let start = base & !(UNIT - 1);
    let bytes = round_up(base.checked_add(size)?, UNIT) - start;
    let requested = (base != 0).then_some(start);
    let at = vm::allocate(
        requested,
        bytes,
        RESERVE_PLACEHOLDER,
        PAGE_NOACCESS,
        placement,
    )
    .ok()?;
    let mut books = books();
    if !books.map(at, bytes, allocation) {
        let _ = unsafe { vm::free(at, 0, MEM_RELEASE) };
        return None;
    }
    books.allocations.insert(
        at,
        Allocation {
            bytes,
            ..allocation
        },
    );
    Some(at)
}

/// Maps fresh chunk memory into the game's placeholder that exactly covers
/// `[base, base + size)`, which the physical books readied for replacement.
fn in_place(base: usize, size: usize, allocation: Allocation) -> Option<usize> {
    if !base.is_multiple_of(UNIT) || !size.is_multiple_of(UNIT) || size == 0 {
        return None;
    }
    let mut books = books();
    if !books.map(base, size, allocation) {
        return None;
    }
    books.allocations.insert(
        base,
        Allocation {
            bytes: size,
            ..allocation
        },
    );
    Some(base)
}

/// Commits `[base, base + size)` of an allocation Ravana made again: fresh
/// chunk memory goes into every gap no view covers, and every view there
/// gets `protect`. `None` when Ravana made no allocation there.
fn recommit(base: usize, size: usize, protect: u32) -> Option<usize> {
    let mut books = books();
    let (first, allocation) = books.allocation_at(base)?;
    let start = base & !(UNIT - 1);
    let end = round_up(base.checked_add(size.max(1))?, UNIT).min(first + allocation.bytes);
    let mut gaps = Vec::new();
    let mut at = start;
    for view in books.views_in(start, end) {
        if view > at {
            gaps.push((at, view));
        }
        at = at.max(view + books.views.get(&view).map_or(0, |slice| slice.bytes));
    }
    if at < end {
        gaps.push((at, end));
    }
    let allocation = Allocation {
        protect,
        ..allocation
    };
    let mut mapped = Vec::new();
    for (gap, gap_end) in gaps {
        let _ = unsafe { vm::ensure_boundary(gap) };
        let _ = unsafe { vm::ensure_boundary(gap_end) };
        let _ = unsafe { vm::coalesce_placeholders(gap, gap_end - gap) };
        if !books.map(gap, gap_end - gap, allocation) {
            for (done, done_end) in mapped {
                for view in books.views_in(done, done_end) {
                    books.unmap(view);
                }
                let _ = unsafe { vm::coalesce_placeholders(done, done_end - done) };
            }
            return None;
        }
        mapped.push((gap, gap_end));
    }
    protect_views(&books, start, end, protect);
    if let Some(known) = books.allocations.get_mut(&first) {
        known.protect = protect;
    }
    Some(base)
}

/// Sets `protect` on the parts of views inside `[start, end)`.
fn protect_views(books: &Books, start: usize, end: usize, protection: u32) {
    for view in books.views_in(start, end) {
        let bytes = books.views.get(&view).map_or(0, |slice| slice.bytes);
        let from = view.max(start);
        let to = (view + bytes).min(end);
        if to > from {
            protect(from, to - from, protection);
        }
    }
}

/// `VirtualFree` and `XMemFreeDefault` on graphics memory: a release of an
/// allocation Ravana made, a decommit inside one, or a release of one back
/// to a placeholder. `None` when the address is not in such an allocation,
/// so the caller frees as before.
pub(crate) fn free(start: usize, size: usize, kind: u32) -> Option<bool> {
    match kind {
        MEM_RELEASE => release(start),
        MEM_DECOMMIT => decommit(start, size),
        _ if kind == MEM_RELEASE | MEM_PRESERVE_PLACEHOLDER => to_placeholder(start, size),
        _ => None,
    }
}

/// Releases the allocation starting at `start`: its views go, then its
/// placeholders.
fn release(start: usize) -> Option<bool> {
    let mut books = books();
    let (first, allocation) = books.allocation_at(start)?;
    if first != start {
        return Some(false);
    }
    let end = start + allocation.bytes;
    let mut done = true;
    for view in books.views_in(start, end) {
        done &= books.unmap(view);
    }
    if !done {
        return Some(false);
    }
    books.allocations.remove(&start);
    drop(books);
    Some(free_placeholders(start, end))
}

/// Gives the allocation starting at `start`, `size` bytes, back to the game
/// as one placeholder, which the physical books then hold.
fn to_placeholder(start: usize, size: usize) -> Option<bool> {
    let mut books = books();
    let (first, allocation) = books.allocation_at(start)?;
    if first != start || (size != 0 && size != allocation.bytes) {
        return Some(false);
    }
    let end = start + allocation.bytes;
    let mut done = true;
    for view in books.views_in(start, end) {
        done &= books.unmap(view);
    }
    if !done {
        return Some(false);
    }
    books.allocations.remove(&start);
    drop(books);
    let _ = unsafe { vm::coalesce_placeholders(start, allocation.bytes) };
    physical::note_placeholder(start, allocation.bytes);
    Some(true)
}

/// Decommits `[start, start + size)` of an allocation Ravana made, or all
/// of it from `start` when `size` is 0: views wholly inside go, leaving
/// their placeholders; parts of views are zeroed and stay.
fn decommit(start: usize, size: usize) -> Option<bool> {
    let mut books = books();
    let (first, allocation) = books.allocation_at(start)?;
    let end = if size == 0 {
        first + allocation.bytes
    } else {
        round_up(start.checked_add(size)?, HOST_PAGE).min(first + allocation.bytes)
    };
    let start = start & !(HOST_PAGE - 1);
    let mut done = true;
    for view in books.views_in(start, end) {
        let Some(slice) = books.views.get(&view) else {
            continue;
        };
        if view >= start && view + slice.bytes <= end {
            done &= books.unmap(view);
            continue;
        }
        let from = view.max(start);
        let to = (view + slice.bytes).min(end);
        if !slice.chunk.zero(slice.offset + (from - view), to - from) {
            done = false;
        }
    }
    Some(done)
}

/// Releases every placeholder in `[start, end)`. Returns whether all went.
fn free_placeholders(start: usize, end: usize) -> bool {
    let mut at = start;
    let mut done = true;
    while at < end {
        let Ok(region) = vm::query(at) else {
            return false;
        };
        let next = region.base.saturating_add(region.size).max(at + UNIT);
        if region.state == RESERVED && region.allocation_base == at {
            done &= unsafe { vm::free(at, 0, MEM_RELEASE) }.is_ok();
        }
        at = next;
    }
    done
}

#[cfg(test)]
mod tests {
    use ravana_core::memory::{Class, Event};
    use ravana_sys::vm::{self, Placement};

    use super::{
        CHUNK, MEM_COMMIT, MEM_DECOMMIT, MEM_RELEASE, MEM_RESERVE, UNIT, block, commit, free,
    };
    use crate::xmem::events::tests::{listen, seen, seen_in};

    /// Where test memory goes: above 4 GiB.
    const HIGH: Placement = Placement {
        lowest: 1 << 32,
        highest: (1 << 37) - 1,
        alignment: 0,
        top_down: false,
    };

    /// The class tests declare.
    const WRITABLE: Option<Class> = Some(Class::ShaderWritable {
        write_combined: false,
    });

    /// The byte at `address`.
    fn byte(address: usize) -> u8 {
        unsafe { std::ptr::with_exposed_provenance::<u8>(address).read_volatile() }
    }

    /// Writes `value` at `address`.
    fn poke(address: usize, value: u8) {
        unsafe { std::ptr::with_exposed_provenance_mut::<u8>(address).write_volatile(value) };
    }

    /// The last mapping event at `address`: its bytes and section.
    fn last_mapped(address: usize) -> (u64, ravana_core::memory::Section) {
        seen_in(address as u64, address as u64 + 1, &[])
            .iter()
            .rev()
            .find_map(|event| match *event {
                Event::Mapped { bytes, section, .. } => Some((bytes, section)),
                _ => None,
            })
            .unwrap()
    }

    /// A small commit is a view of a shared chunk, readable and writable,
    /// that the graphics layer hears of; its release unmaps and frees it.
    #[test]
    fn small_commits_share_chunks() {
        listen();
        let first = commit(0, 0x5000, MEM_COMMIT | MEM_RESERVE, 0x04, HIGH, WRITABLE).unwrap();
        let second = commit(0, 3 * UNIT, MEM_COMMIT | MEM_RESERVE, 0x04, HIGH, WRITABLE).unwrap();
        poke(first + 0x4FFF, 0x5A);
        poke(second + 3 * UNIT - 1, 0xA5);
        assert_eq!(byte(first + 0x4FFF), 0x5A);
        let region = vm::query(second).unwrap();
        assert_eq!((region.allocation_base, region.size), (second, 3 * UNIT));
        let (bytes, section) = last_mapped(first);
        assert_eq!(bytes, UNIT as u64);
        assert_eq!(section.bytes, CHUNK as u64);
        let before = seen().len();
        assert_eq!(free(first, 0, MEM_RELEASE), Some(true));
        assert_eq!(free(second, 0, MEM_RELEASE), Some(true));
        assert_eq!(vm::query(second).unwrap().state, 0x1_0000);
        let unmapped = seen()[before..].iter().any(|event| {
            *event
                == Event::Unmapped {
                    va: first as u64,
                    bytes: UNIT as u64,
                }
        });
        assert!(unmapped);
    }

    /// Chunk memory handed out again reads zero, as a fresh commit does.
    #[test]
    fn reused_memory_is_zeroed() {
        for _ in 0..4 {
            let at = commit(0, UNIT, MEM_COMMIT | MEM_RESERVE, 0x04, HIGH, WRITABLE).unwrap();
            assert_eq!(byte(at + 100), 0);
            poke(at + 100, 0x77);
            assert_eq!(free(at, 0, MEM_RELEASE), Some(true));
        }
    }

    /// A commit larger than a chunk has a section of its own, sized to it,
    /// which goes when the commit does.
    #[test]
    fn large_commits_get_their_own_section() {
        listen();
        let size = CHUNK + 5 * UNIT;
        let at = commit(0, size, MEM_COMMIT | MEM_RESERVE, 0x04, HIGH, WRITABLE).unwrap();
        poke(at + size - 1, 1);
        let (_, section) = last_mapped(at);
        let id = section.id;
        assert_eq!(section.bytes, size as u64);
        assert_eq!(free(at, 0, MEM_RELEASE), Some(true));
        assert!(
            seen_in(0, 0, &[id])
                .iter()
                .any(|event| matches!(event, Event::Released { .. }))
        );
    }

    /// Decommitting a whole view unmaps it; committing again maps fresh,
    /// zeroed memory; decommitting part of a view zeroes that part.
    #[test]
    fn decommit_and_commit_again() {
        let at = commit(0, 4 * UNIT, MEM_COMMIT | MEM_RESERVE, 0x04, HIGH, WRITABLE).unwrap();
        poke(at + UNIT + 8, 9);
        poke(at + 3 * UNIT, 7);
        assert_eq!(free(at + UNIT, 0x1000, MEM_DECOMMIT), Some(true));
        assert_eq!(byte(at + UNIT + 8), 0);
        assert_eq!(byte(at + 3 * UNIT), 7);
        assert_eq!(free(at, 0, MEM_DECOMMIT), Some(true));
        assert_eq!(vm::query(at).unwrap().state, 0x2000);
        assert_eq!(
            commit(at + UNIT, UNIT, MEM_COMMIT, 0x04, HIGH, WRITABLE),
            Some(at + UNIT)
        );
        assert_eq!(byte(at + UNIT + 8), 0);
        poke(at + UNIT + 8, 3);
        assert_eq!(vm::query(at).unwrap().state, 0x2000);
        assert_eq!(free(at, 0, MEM_RELEASE), Some(true));
        assert_eq!(vm::query(at).unwrap().state, 0x1_0000);
    }

    /// A range earlier decommits left as several placeholders commits again
    /// as one, and each request's protection reaches the views it covers.
    #[test]
    fn recommits_across_placeholders() {
        let at = commit(0, 4 * UNIT, MEM_COMMIT | MEM_RESERVE, 0x04, HIGH, WRITABLE).unwrap();
        assert_eq!(free(at, 0, MEM_DECOMMIT), Some(true));
        assert_eq!(
            commit(at, 2 * UNIT, MEM_COMMIT, 0x04, HIGH, WRITABLE),
            Some(at)
        );
        assert_eq!(free(at, 2 * UNIT, MEM_DECOMMIT), Some(true));
        assert_eq!(
            commit(at, 4 * UNIT, MEM_COMMIT, 0x04, HIGH, WRITABLE),
            Some(at)
        );
        poke(at + 3 * UNIT, 5);
        assert_eq!(byte(at + 3 * UNIT), 5);
        assert_eq!(commit(at, UNIT, MEM_COMMIT, 0x02, HIGH, WRITABLE), Some(at));
        assert_eq!(vm::query(at).unwrap().protect, 0x02);
        assert_eq!(
            commit(at + 2 * UNIT, UNIT, MEM_COMMIT, 0x04, HIGH, WRITABLE),
            Some(at + 2 * UNIT)
        );
        assert_eq!(commit(at, UNIT, MEM_COMMIT, 0x04, HIGH, WRITABLE), Some(at));
        assert_eq!(vm::query(at).unwrap().protect, 0x04);
        assert_eq!(free(at, 0, MEM_RELEASE), Some(true));
    }

    /// Read-only and no-access protections reach the view.
    #[test]
    fn views_keep_protection() {
        let at = commit(0, UNIT, MEM_COMMIT | MEM_RESERVE, 0x02, HIGH, WRITABLE).unwrap();
        assert_eq!(vm::query(at).unwrap().protect, 0x02);
        assert_eq!(free(at, 0, MEM_RELEASE), Some(true));
        let low = Placement {
            lowest: 0x1_0000,
            highest: 0xFFFF_FFFF,
            alignment: 2 << 20,
            top_down: false,
        };
        let at = block(100_000, low, Class::DeviceOnly).unwrap();
        assert!(at < 1 << 32 && at.is_multiple_of(2 << 20));
        assert_eq!(free(at, 0, MEM_RELEASE), Some(true));
    }

    /// Memory Ravana did not make is not for these books.
    #[test]
    fn other_memory_is_left_alone() {
        assert_eq!(free(0x1234_0000, 0, MEM_RELEASE), None);
        assert_eq!(
            commit(0x1234_0000, UNIT, MEM_COMMIT, 0x04, HIGH, WRITABLE),
            None
        );
    }
}
