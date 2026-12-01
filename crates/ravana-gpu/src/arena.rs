//! Arenas: sections of the game's memory opened as heaps of the PC's GPU.
//! Each is opened from a whole view of the section of Ravana's own, above
//! the game's addresses, since the driver keeps a section opened directly
//! charged against the machine's memory until reboot. Each has one buffer
//! placed over all of it and raw views of the buffer in 256 MiB windows,
//! which reach 64 KiB past their end so that an access starting in a
//! window's last page stays inside it, as programs locate an access by its
//! first byte. The page directory names a window and an offset in it for
//! every page the game maps.
//!
//! An arena that comes to live on the card keeps its heap only until its
//! whole memory has gone up to the mirror and every queue has passed the
//! work that could still name it; the heap is released then, so its pages
//! are the PC's to page again (evicting it is not enough: the driver keeps
//! the pages of a heap opened on existing memory locked until it goes).
//! What fixed-function work writes for the CPU to read back lands through
//! small heaps over just the blocks it writes.

use std::ops::Range;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use ravana_core::memory::Class;
use ravana_sys::section::{Section, View};
use ravana_sys::vm::Placement;
use windows::Win32::Foundation::{E_FAIL, E_POINTER};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_BUFFER, D3D12_RESOURCE_FLAG_ALLOW_CROSS_ADAPTER,
    D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_FLAGS, D3D12_RESOURCE_STATE_COMMON,
    D3D12_TEXTURE_LAYOUT_ROW_MAJOR, ID3D12Device, ID3D12Device13, ID3D12Heap, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC};
use windows::core::Interface;

use crate::directory::{self, offset_of, view_of};
use crate::timeline::Stamp;
use crate::views::Views;

/// Bytes of a window: where one raw view starts after the previous one.
pub(crate) const WINDOW: u64 = 256 << 20;

/// Bytes a window reaches past its end, so an access starting in its last
/// page stays inside it.
pub(crate) const OVERLAP: u64 = 64 << 10;

/// Bytes of the blocks a heap beside the mirror covers.
const BESIDE: u64 = 2 << 20;

/// Bytes of a page the GPU needs, a page of the directory.
const PAGE_BYTES: u64 = 64 << 10;

/// How long after its whole memory went up to the mirror an arena's heap
/// is kept, for work recorded before that names it.
const RELEASE_GRACE: Duration = Duration::from_secs(2);

/// Locks `mutex`, poisoned or not.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Where the views arenas are opened from go: above every address the game
/// is given.
const VIEWS: Placement = Placement {
    lowest: 1 << 37,
    highest: 0,
    alignment: 0,
    top_down: false,
};

/// Where an arena's memory lives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tier {
    /// The section itself, in the PC's memory, which the GPU reads across
    /// the bus.
    L0,
}

/// An arena opened on the device. The buffer goes before the heap.
#[derive(Debug)]
pub(crate) struct Placed {
    /// The buffer placed over all of it.
    buffer: ID3D12Resource,
    /// The heap opened over the section, or the mirror's, kept for the
    /// buffer; none for a sparse mirror's reserved buffer.
    _heap: Option<ID3D12Heap>,
    /// The buffer's GPU address.
    gpu: u64,
}

impl Placed {
    /// The buffer placed over all of the arena.
    pub(crate) fn buffer(&self) -> &ID3D12Resource {
        &self.buffer
    }

    /// The GPU address of the arena's first byte.
    pub(crate) fn gpu(&self) -> u64 {
        self.gpu
    }
}

/// The bit of [`Arena::classes`] that `class` sets.
const fn class_bit(class: Option<Class>) -> u8 {
    match class {
        Some(Class::ShaderReadOnly {
            write_combined: false,
        }) => 1,
        Some(Class::ShaderReadOnly {
            write_combined: true,
        }) => 2,
        Some(Class::ShaderWritable {
            write_combined: false,
        }) => 4,
        Some(Class::ShaderWritable {
            write_combined: true,
        }) => 8,
        Some(Class::DeviceOnly) => 16,
        None => 32,
    }
}

/// One section of the game's memory as the GPU sees it.
#[derive(Debug)]
pub(crate) struct Arena {
    /// The section's id.
    id: u64,
    /// The section, through a handle of its own.
    section: Section,
    /// Bytes, a multiple of 64 KiB.
    bytes: u64,
    /// The heap index of its first window; the others follow.
    first_window: u32,
    /// How many windows it has.
    windows: u32,
    /// Where its memory lives.
    tier: Tier,
    /// The heap and buffer, once opened on the device; `None` when the
    /// device refused them. Kept apart so they can be released while the
    /// arena lives on ([`Arena::release_when_done`]).
    placed: OnceLock<Option<&'static Placed>>,
    /// The buffer over its mirror on the card, once shaders reach its
    /// memory there ([`Arena::live_on_card`]).
    card: OnceLock<Placed>,
    /// Microseconds opening it took.
    open_micros: AtomicU64,
    /// Whether its section is gone, set under the title's book lock.
    retired: AtomicBool,
    /// The classes it was shown with, a bit each ([`class_bit`]).
    classes: AtomicU8,
    /// Small heaps over parts of the section, opened once it lives on the
    /// card for fixed-function work that writes what the CPU reads back:
    /// each its first byte, the byte past it, and the heap.
    besides: Mutex<Vec<(u64, u64, &'static Placed)>>,
    /// When its whole memory went up to the mirror, and the stamp of every
    /// queue taken once [`RELEASE_GRACE`] had passed since.
    sent_whole: Mutex<(Option<Instant>, Option<Stamp>)>,
    /// Whether the heap over the whole section is released.
    released: AtomicBool,
    /// Its pages the GPU needs, a bit each: those buffers, views and
    /// fixed-function work of the game's name, and those its CPU writes
    /// once the arena lives on the card ([`Arena::need`]).
    needed: Box<[AtomicU64]>,
    /// Its sparse mirror, once it lives on the card in one.
    sparse: OnceLock<&'static crate::sparse::Sparse>,
    /// Ravana's whole view of the section, above the game's addresses: the
    /// heap is opened from it and the CPU reads the memory through it,
    /// even where the game keeps it from the CPU. Dropped after the heap.
    view: View,
}

impl Arena {
    /// How many windows `bytes` of section take; `None` for an empty or
    /// absurd section.
    pub(crate) fn windows_for(bytes: u64) -> Option<u32> {
        u32::try_from(bytes.div_ceil(WINDOW))
            .ok()
            .filter(|&windows| windows > 0)
    }

    /// The arena of section `id`, `bytes` long, whose windows start at heap
    /// index `first_window`.
    pub(crate) fn new(id: u64, section: Section, bytes: u64, first_window: u32) -> Option<Self> {
        let view = section.map_within(VIEWS).ok()?;
        Some(Self {
            id,
            section,
            bytes,
            first_window,
            windows: Self::windows_for(bytes)?,
            tier: Tier::L0,
            placed: OnceLock::new(),
            card: OnceLock::new(),
            open_micros: AtomicU64::new(0),
            retired: AtomicBool::new(false),
            classes: AtomicU8::new(0),
            besides: Mutex::new(Vec::new()),
            sent_whole: Mutex::new((None, None)),
            released: AtomicBool::new(false),
            needed: (0..bytes.div_ceil(PAGE_BYTES).div_ceil(64))
                .map(|_| AtomicU64::new(0))
                .collect(),
            sparse: OnceLock::new(),
            view,
        })
    }

    /// Notes that the game shows some of it as `class`.
    pub(crate) fn shown_as(&self, class: Option<Class>) {
        self.classes.fetch_or(class_bit(class), Ordering::Relaxed);
    }

    /// Whether the game shows it only as memory shaders write and the CPU
    /// writes write-combined, never reading it back: memory that may live
    /// on the card alone.
    pub(crate) fn writes_never_read(&self) -> bool {
        self.classes.load(Ordering::Relaxed)
            == class_bit(Some(Class::ShaderWritable {
                write_combined: true,
            }))
    }

    /// Makes shaders and the GPU's fixed functions reach its memory through
    /// a buffer placed over `heap`, its mirror on the card and as large as
    /// it, from the windows written next on; whether they do.
    pub(crate) fn live_on_card(&self, device: &ID3D12Device, heap: &ID3D12Heap) -> bool {
        if self.card.get().is_some() {
            return true;
        }
        let desc = buffer_desc(self.bytes, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS);
        let mut buffer: Option<ID3D12Resource> = None;
        let made = unsafe {
            device.CreatePlacedResource(
                heap,
                0,
                &raw const desc,
                D3D12_RESOURCE_STATE_COMMON,
                None,
                &raw mut buffer,
            )
        };
        let (Ok(()), Some(buffer)) = (made, buffer) else {
            return false;
        };
        let gpu = unsafe { buffer.GetGPUVirtualAddress() };
        let _ = self.card.set(Placed {
            buffer,
            _heap: Some(heap.clone()),
            gpu,
        });
        true
    }

    /// Makes shaders and the GPU's fixed functions reach its memory through
    /// the reserved buffer of `sparse`, its mirror made a tile at a time,
    /// from the windows written next on; the pages needed so far get their
    /// tiles. Whether they do.
    pub(crate) fn live_on_card_sparse(
        &'static self,
        sparse: &'static crate::sparse::Sparse,
    ) -> bool {
        if self.card.get().is_some() {
            return true;
        }
        let buffer = sparse.buffer().clone();
        let gpu = unsafe { buffer.GetGPUVirtualAddress() };
        let _ = self.sparse.set(sparse);
        let _ = self.card.set(Placed {
            buffer,
            _heap: None,
            gpu,
        });
        for (first, count) in self.needed_runs() {
            self.back(first, count);
        }
        true
    }

    /// Notes that the GPU needs `[offset, offset + bytes)` of it; where it
    /// lives on the card in a sparse mirror, pages without a tile get one,
    /// and those that got one after its whole memory went up take the
    /// section's bytes up at the next send.
    pub(crate) fn need(&'static self, offset: u64, bytes: u64) {
        let first = offset / PAGE_BYTES;
        let last = offset.saturating_add(bytes.max(1) - 1) / PAGE_BYTES;
        let mut fresh = false;
        for page in first..=last {
            let Some(word) = usize::try_from(page / 64)
                .ok()
                .and_then(|word| self.needed.get(word))
            else {
                break;
            };
            let bit = 1 << (page % 64);
            if word.load(Ordering::Relaxed) & bit == 0 {
                word.fetch_or(bit, Ordering::Relaxed);
                fresh = true;
            }
        }
        let backed = self
            .sparse
            .get()
            .is_some_and(|sparse| (first..=last).all(|page| sparse.backed(page)));
        if fresh || !backed {
            self.back(first, last + 1 - first);
        }
    }

    /// Gives pages `[first, first + count)` tiles in its sparse mirror, when
    /// it has one; those that got one after its whole memory went up take
    /// the section's bytes up at the next send.
    fn back(&'static self, first: u64, count: u64) {
        let Some(sparse) = self.sparse.get() else {
            return;
        };
        let Some(host) = crate::host::host() else {
            return;
        };
        let fresh = sparse.back(host.device(), first, count);
        if lock(&self.sent_whole).0.is_none() {
            return;
        }
        for (page, pages) in fresh {
            crate::guard::note(self, page * PAGE_BYTES, pages * PAGE_BYTES);
        }
    }

    /// The runs of its pages the GPU needs, as `(first page, count)`.
    fn needed_runs(&self) -> Vec<(u64, u64)> {
        let mut runs: Vec<(u64, u64)> = Vec::new();
        for (word, bits) in (0_u64..).zip(self.needed.iter()) {
            let mut bits = bits.load(Ordering::Relaxed);
            while bits != 0 {
                let page = word * 64 + u64::from(bits.trailing_zeros());
                bits &= bits - 1;
                match runs.last_mut() {
                    Some((from, n)) if *from + *n == page => *n += 1,
                    _ => runs.push((page, 1)),
                }
            }
        }
        runs
    }

    /// Its sparse mirror, once it lives on the card in one.
    pub(crate) fn sparse(&self) -> Option<&'static crate::sparse::Sparse> {
        self.sparse.get().copied()
    }

    /// Whether its memory lives on the card.
    pub(crate) fn on_card(&self) -> bool {
        self.card.get().is_some()
    }

    /// Notes that its whole memory went up to the mirror in work submitted
    /// now.
    pub(crate) fn sent_whole(&self) {
        let mut sent = lock(&self.sent_whole);
        if sent.0.is_none() {
            sent.0 = Some(Instant::now());
        }
    }

    /// Releases the heap over the whole section once its memory lives on
    /// the card, went up to the mirror whole, [`RELEASE_GRACE`] passed and
    /// every queue passed the work submitted by then: nothing reaches the
    /// section through that heap any more, and its pages are pinned no
    /// more. Returns whether it was released now.
    pub(crate) fn release_when_done(&self) -> bool {
        if !self.on_card() || self.released.load(Ordering::Acquire) {
            return false;
        }
        let Some(&Some(placed)) = self.placed.get() else {
            return false;
        };
        let mut sent = lock(&self.sent_whole);
        let Some(when) = sent.0 else {
            return false;
        };
        if when.elapsed() < RELEASE_GRACE {
            return false;
        }
        let Some(stamp) = sent.1 else {
            sent.1 = Some(Stamp::now());
            return false;
        };
        if !stamp.passed() {
            return false;
        }
        self.released.store(true, Ordering::Release);
        drop(unsafe { Box::from_raw(std::ptr::from_ref(placed).cast_mut()) });
        crate::ledger::arena(self.bytes, false);
        true
    }

    /// Where fixed-function work writes `[offset, offset + bytes)` of the
    /// section in the PC's memory while it lives on the card, for the CPU to
    /// read: a small heap over the blocks of [`BESIDE`] bytes holding it,
    /// opened the first time and kept. The buffer, the offset in it and the
    /// GPU address.
    pub(crate) fn beside(
        &self,
        device: &ID3D12Device,
        offset: u64,
        bytes: u64,
    ) -> Option<(&'static ID3D12Resource, u64, u64)> {
        let end = offset.checked_add(bytes.max(1))?;
        if end > self.bytes {
            return None;
        }
        let mut besides = lock(&self.besides);
        if let Some(&(start, _, placed)) = besides
            .iter()
            .find(|&&(start, stop, _)| start <= offset && end <= stop)
        {
            return Some((
                placed.buffer(),
                offset - start,
                placed.gpu() + offset - start,
            ));
        }
        let start = offset & !(BESIDE - 1);
        let stop = end.next_multiple_of(BESIDE).min(self.bytes);
        let at = self
            .view
            .as_ptr()
            .cast_const()
            .wrapping_add(usize::try_from(start).ok()?);
        let placed = place_at(device, at, stop - start)
            .inspect_err(|error| {
                tracing::warn!(target: "d3d12", section = self.id, offset, %error, "no heap beside memory living on the card; the CPU will not see what the GPU writes there");
            })
            .ok()?;
        crate::ledger::arena(stop - start, true);
        let placed: &'static Placed = Box::leak(Box::new(placed));
        besides.push((start, stop, placed));
        Some((
            placed.buffer(),
            offset - start,
            placed.gpu() + offset - start,
        ))
    }

    /// Where the GPU reaches its memory: the buffer over its mirror on the
    /// card once it lives there, else the one over its section, once open.
    pub(crate) fn gpu_side(&self) -> Option<&Placed> {
        self.card.get().or_else(|| self.placed())
    }

    /// The classes it was shown with, as letters: `r` and `R` read by
    /// shaders, `w` and `W` written by them (capitals write-combined), `g`
    /// the GPU's alone and `c` the CPU's alone.
    pub(crate) fn classes(&self) -> String {
        let bits = self.classes.load(Ordering::Relaxed);
        "rRwWgc"
            .chars()
            .zip(0..)
            .filter(|&(_, bit)| bits >> bit & 1 != 0)
            .map(|(letter, _)| letter)
            .collect()
    }

    /// Copies `out.len()` bytes from byte `offset` of the section into
    /// `out`; false when they lie past its end.
    #[cfg(test)]
    pub(crate) fn read(&self, offset: u64, out: &mut [u8]) -> bool {
        usize::try_from(offset).is_ok_and(|offset| self.view.read(offset, out))
    }

    /// Where the CPU reads the `bytes` bytes from byte `offset` of the
    /// section, through Ravana's own view of it; `None` past its end.
    pub(crate) fn at(&self, offset: u64, bytes: u64) -> Option<*const u8> {
        let end = offset.checked_add(bytes)?;
        if end > self.view.size() as u64 {
            return None;
        }
        let offset = usize::try_from(offset).ok()?;
        Some(self.view.as_ptr().cast_const().wrapping_add(offset))
    }

    /// The section's id.
    pub(crate) fn id(&self) -> u64 {
        self.id
    }

    /// The section.
    pub(crate) fn section(&self) -> &Section {
        &self.section
    }

    /// Bytes.
    pub(crate) fn bytes(&self) -> u64 {
        self.bytes
    }

    /// The heap indices of its windows.
    pub(crate) fn windows(&self) -> Range<u32> {
        self.first_window..self.first_window + self.windows
    }

    /// Where its memory lives.
    pub(crate) fn tier(&self) -> Tier {
        self.tier
    }

    /// Microseconds opening it took, 0 until it is open.
    pub(crate) fn open_micros(&self) -> u64 {
        self.open_micros.load(Ordering::Relaxed)
    }

    /// The directory entry of the page at byte `offset` of the section: the
    /// window holding it and its offset there.
    pub(crate) fn entry(&self, offset: u64) -> u64 {
        let window = offset / WINDOW;
        let view = self.first_window + u32::try_from(window).unwrap_or(0);
        let within = u32::try_from(offset - window * WINDOW).unwrap_or(0);
        directory::entry(view, within)
    }

    /// The byte of the section `entry` names, when it names one of the
    /// arena's windows.
    pub(crate) fn offset(&self, entry: u64) -> Option<u64> {
        let view = view_of(entry);
        self.windows()
            .contains(&view)
            .then(|| u64::from(view - self.first_window) * WINDOW + u64::from(offset_of(entry)))
    }

    /// Window `window`'s first dword and dword count.
    pub(crate) fn window(&self, window: u32) -> (u64, u32) {
        let start = u64::from(window) * WINDOW;
        let end = self.bytes.min(start + WINDOW + OVERLAP);
        (
            start / 4,
            u32::try_from(end.saturating_sub(start) / 4).unwrap_or(0),
        )
    }

    /// Opens the arena on `device`, once. Returns whether it is open.
    pub(crate) fn open(&self, device: &ID3D12Device) -> bool {
        self.placed
            .get_or_init(|| {
                let started = Instant::now();
                let placed = place(device, &self.view, self.bytes)
                    .inspect_err(|error| {
                        tracing::warn!(
                            target: "d3d12",
                            section = self.id,
                            bytes = self.bytes,
                            %error,
                            "a section of the game's memory could not be opened on the GPU"
                        );
                    })
                    .ok()?;
                let micros = u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);
                self.open_micros.store(micros.max(1), Ordering::Relaxed);
                crate::ledger::arena(self.bytes, true);
                Some(&*Box::leak(Box::new(placed)))
            })
            .is_some()
    }

    /// Writes its windows into `views`, once it is open. The caller holds
    /// the title's book lock and has checked that it is not retired.
    pub(crate) fn write_windows(&self, views: &Views) {
        let Some(placed) = self.gpu_side() else {
            return;
        };
        for window in 0..self.windows {
            let (first, elements) = self.window(window);
            views.raw(
                self.first_window + window,
                Some(&placed.buffer),
                first,
                elements,
            );
        }
    }

    /// Marks its section gone: it is not opened, nor its windows written,
    /// after this. Called under the title's book lock.
    pub(crate) fn retire(&self) {
        self.retired.store(true, Ordering::Release);
    }

    /// Whether its section is gone.
    pub(crate) fn retired(&self) -> bool {
        self.retired.load(Ordering::Acquire)
    }

    /// The heap and buffer over the whole section, once opened and until
    /// released.
    pub(crate) fn placed(&self) -> Option<&Placed> {
        if self.released.load(Ordering::Acquire) {
            return None;
        }
        self.placed.get().copied().flatten()
    }

    /// Writes the view of nothing over its windows.
    pub(crate) fn close_windows(&self, views: &Views) {
        for index in self.windows() {
            views.raw(index, None, 0, 0);
        }
    }
}

impl Drop for Arena {
    /// Lets its heap go and counts its memory no longer pinned, when it was
    /// open and not released, and lets the heaps beside its mirror go.
    fn drop(&mut self) {
        if let Some(placed) = self.placed() {
            crate::ledger::arena(self.bytes, false);
            drop(unsafe { Box::from_raw(std::ptr::from_ref(placed).cast_mut()) });
        }
        for (start, stop, placed) in std::mem::take(&mut *lock(&self.besides)) {
            crate::ledger::arena(stop - start, false);
            drop(unsafe { Box::from_raw(std::ptr::from_ref(placed).cast_mut()) });
        }
    }
}

/// Opens the section `view` shows whole, `bytes` long, as a heap on
/// `device`, and places a buffer over all of it that shaders read and
/// write.
///
/// # Errors
///
/// Returns the device's error when it refuses the heap or the buffer, and
/// `E_FAIL` when `bytes` does not fit the address space.
pub(crate) fn place(
    device: &ID3D12Device,
    view: &View,
    bytes: u64,
) -> windows::core::Result<Placed> {
    place_at(device, view.as_ptr().cast_const(), bytes)
}

/// Opens the `bytes` of a view of Ravana's own from `at` on, a multiple of
/// 64 KiB from a 64 KiB line, as a heap on `device`, and places a buffer
/// over all of it that shaders read and write.
///
/// # Errors
///
/// As [`place`].
fn place_at(device: &ID3D12Device, at: *const u8, bytes: u64) -> windows::core::Result<Placed> {
    let size = usize::try_from(bytes).map_err(|_| windows::core::Error::from(E_FAIL))?;
    let opener: ID3D12Device13 = device.cast()?;
    let heap: ID3D12Heap = unsafe { opener.OpenExistingHeapFromAddress1(at.cast(), size) }?;
    let desc = buffer_desc(
        bytes,
        D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS | D3D12_RESOURCE_FLAG_ALLOW_CROSS_ADAPTER,
    );
    let mut buffer: Option<ID3D12Resource> = None;
    unsafe {
        device.CreatePlacedResource(
            &heap,
            0,
            &raw const desc,
            D3D12_RESOURCE_STATE_COMMON,
            None,
            &raw mut buffer,
        )
    }?;
    let buffer = buffer.ok_or_else(|| windows::core::Error::from(E_POINTER))?;
    let gpu = unsafe { buffer.GetGPUVirtualAddress() };
    Ok(Placed {
        buffer,
        _heap: Some(heap),
        gpu,
    })
}

/// The description of a buffer of `bytes` with `flags`.
pub(crate) fn buffer_desc(bytes: u64, flags: D3D12_RESOURCE_FLAGS) -> D3D12_RESOURCE_DESC {
    D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Alignment: 0,
        Width: bytes,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_UNKNOWN,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: flags,
    }
}

#[cfg(test)]
mod tests {
    use ravana_sys::section::Section;

    use super::{Arena, OVERLAP, WINDOW};
    use crate::directory::{PAGE, entry};

    /// Pages find their window and offset; windows overlap by 64 KiB and
    /// the last stops at the section's end.
    #[test]
    fn windows_and_entries() {
        let bytes = 600 << 20;
        let section = Section::new(1 << 16).unwrap();
        let arena = Arena::new(7, section, bytes, 100).unwrap();
        assert_eq!(arena.windows(), 100..103);
        assert_eq!(arena.entry(0), entry(100, 0));
        assert_eq!(
            arena.entry(WINDOW - PAGE),
            entry(100, u32::try_from(WINDOW - PAGE).unwrap())
        );
        assert_eq!(arena.entry(WINDOW), entry(101, 0));
        assert_eq!(
            arena.offset(entry(102, 0x30000)),
            Some(2 * WINDOW + 0x30000)
        );
        assert_eq!(arena.offset(entry(103, 0)), None);
        assert_eq!(
            arena.window(0),
            (0, u32::try_from((WINDOW + OVERLAP) / 4).unwrap())
        );
        assert_eq!(
            arena.window(2),
            (
                2 * WINDOW / 4,
                u32::try_from((bytes - 2 * WINDOW) / 4).unwrap()
            )
        );
        assert!(Arena::windows_for(0).is_none());
        assert_eq!(Arena::windows_for(WINDOW + 1), Some(2));
    }

    #[link(name = "ntdll")]
    unsafe extern "system" {
        /// Windows' system information query.
        fn NtQuerySystemInformation(
            class: u32,
            info: *mut u64,
            bytes: u32,
            written: *mut u32,
        ) -> i32;
    }

    /// MiB of the PC's pages on no process's hands once this process's
    /// working set is emptied and Windows had a moment: zeroed, free,
    /// modified and standby pages. Pages a driver holds locked are on none
    /// of these lists. `None` when Windows does not say.
    fn pages_let_go() -> Option<u64> {
        use windows::Win32::System::Threading::{GetCurrentProcess, SetProcessWorkingSetSize};
        let process = unsafe { GetCurrentProcess() };
        let _ = unsafe { SetProcessWorkingSetSize(process, usize::MAX, usize::MAX) };
        std::thread::sleep(std::time::Duration::from_millis(300));
        let mut lists = [0_u64; 22];
        let status = unsafe {
            NtQuerySystemInformation(0x50, lists.as_mut_ptr(), 22 * 8, std::ptr::null_mut())
        };
        (status >= 0)
            .then(|| (lists[0] + lists[1] + lists[2] + lists[5..13].iter().sum::<u64>()) >> 8)
    }

    /// Measures whether an opened arena's heap lets its pages go back on
    /// Windows' lists, where locked pages never are, when it is evicted and
    /// when it is released: 1 GiB written, then the lists read with the
    /// heap resident, evicted, and released. On the RTX 5070 Laptop's
    /// driver opening locked 1,060 MiB, evicting gave none of it back and
    /// releasing gave back 1,023: releasing is what unpins. Run by hand on
    /// the card.
    #[test]
    #[ignore = "a measurement on the card"]
    #[expect(
        clippy::print_stderr,
        reason = "the measurement is what the test is for"
    )]
    #[expect(
        clippy::used_underscore_binding,
        reason = "the test evicts the heap an arena only keeps"
    )]
    fn releasing_an_opened_heap_lets_its_pages_go() {
        use windows::Win32::Graphics::Direct3D12::ID3D12Pageable;
        use windows::core::Interface;
        let Some(card) = crate::host::card() else {
            return;
        };
        let bytes: u64 = 1 << 30;
        let section = Section::new(usize::try_from(bytes).unwrap()).unwrap();
        let arena = Arena::new(0x6A_0100, section, bytes, 950).unwrap();
        for at in (0..usize::try_from(bytes).unwrap()).step_by(4096) {
            let page = arena.view.as_ptr().wrapping_add(at);
            unsafe { page.write_volatile(1) };
        }
        let written = pages_let_go();
        let placed = super::place(card.device(), &arena.view, bytes).unwrap();
        let resident = pages_let_go();
        let pageable: ID3D12Pageable = placed._heap.as_ref().unwrap().cast().unwrap();
        unsafe { card.device().Evict(&[Some(pageable.clone())]) }.unwrap();
        let evicted = pages_let_go();
        drop(pageable);
        drop(placed);
        let released = pages_let_go();
        eprintln!(
            "MiB of pages on Windows' lists: {written:?} written, {resident:?} with the heap resident, {evicted:?} evicted, {released:?} released"
        );
        assert!(
            released
                .zip(resident)
                .is_none_or(|(released, resident)| released > resident + 512)
        );
    }
}
