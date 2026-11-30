//! Physical pages: 64 KiB frames the game allocates by number and maps into
//! its own reservations, at as many addresses as it likes. Each allocation
//! is one committed page-file section, or several of at most
//! [`MAX_SECTION`] bytes, and each page a 64 KiB slice of one.
//!
//! Ravana's books are the authority on which page every mapped address
//! shows and on the placeholders the game believes it has. The host
//! follows them: one view per mapped page, and placeholders that are the
//! game's or finer, cut where pages were mapped. The game's own splits and
//! joins of placeholders therefore change only the books; the host is cut
//! and joined when a page is mapped, a placeholder is replaced or released.

use std::collections::BTreeMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use ravana_core::memory::{Event, Section as Shown};
use ravana_sys::section::{Section, View};
use ravana_sys::vm;

use super::graphics::MAX_SECTION;
use super::{classes, events, region};
use crate::{FALSE, TRUE};

/// Bytes per page.
pub(crate) const PAGE: usize = 0x1_0000;

/// 4 KiB frames per page; page numbers count frames.
const FRAMES_PER_PAGE: usize = PAGE >> 12;

/// The first slot handed out, so that page numbers start at 4 GiB.
const FIRST_SLOT: usize = 0x1_0000;

/// Slots stay below this: the game keeps a page number in 21 bits, as the
/// number shifted right by four.
const SLOT_LIMIT: usize = 1 << 21;

/// Slots per chunk of the page table.
const CHUNK: usize = 1 << 12;

/// `MEM_RELEASE`.
const MEM_RELEASE: u32 = 0x8000;

/// Mapping failures so far, for rate-limited logging.
static FAILURES: AtomicU64 = AtomicU64::new(0);

/// Every allocated page.
static PAGES: Mutex<Pages> = Mutex::new(Pages::new());

/// What every mapped address shows, and the game's placeholders.
static BOOKS: Mutex<Books> = Mutex::new(Books::new());

/// The section behind one allocation of pages, with a view of all of it
/// that Ravana writes streamed data through.
#[derive(Debug)]
struct Backing {
    /// The section's id for the graphics layer.
    id: u64,
    /// The section.
    section: Section,
    /// A view of the whole section, made on first use; `None` when the
    /// host refused it.
    window: OnceLock<Option<View>>,
}

impl Backing {
    /// The first byte of the whole-section view.
    fn window(&self) -> Option<usize> {
        self.window
            .get_or_init(|| self.section.map_within(region::HOST_VIEWS).ok())
            .as_ref()
            .map(|view| view.as_ptr().addr())
    }

    /// The section as the graphics layer is told of it.
    fn shown(&self) -> Shown {
        Shown {
            id: self.id,
            handle: self.section.raw_handle().0.addr(),
            bytes: self.section.size() as u64,
        }
    }
}

impl Drop for Backing {
    /// Tells the graphics layer the section is gone.
    fn drop(&mut self) {
        events::emit(&Event::Released { section: self.id });
    }
}

/// One page: a 64 KiB slice of a section.
#[derive(Debug, Clone)]
struct Frame {
    /// The section holding the page.
    section: Arc<Backing>,
    /// Byte offset of the page in the section.
    offset: u64,
}

/// Every allocated page by slot, and the free slots.
#[derive(Debug)]
struct Pages {
    /// Chunks of [`CHUNK`] slots, made when first used.
    chunks: Vec<Option<Box<[Option<Frame>]>>>,
    /// Freed runs of slots below `next`: first slot to length.
    free: BTreeMap<usize, usize>,
    /// The first slot never handed out.
    next: usize,
    /// Pages allocated now.
    allocated: usize,
}

impl Pages {
    /// No pages.
    const fn new() -> Self {
        Self {
            chunks: Vec::new(),
            free: BTreeMap::new(),
            next: FIRST_SLOT,
            allocated: 0,
        }
    }

    /// Takes `count` consecutive free slots and returns the first.
    fn take(&mut self, count: usize) -> Option<usize> {
        let fit = self
            .free
            .iter()
            .find(|&(_, &length)| length >= count)
            .map(|(&start, &length)| (start, length));
        if let Some((start, length)) = fit {
            self.free.remove(&start);
            if length > count {
                self.free.insert(start + count, length - count);
            }
            return Some(start);
        }
        let start = self.next;
        self.next = start.checked_add(count).filter(|&end| end <= SLOT_LIMIT)?;
        Some(start)
    }

    /// Returns `slot` to the free slots, joined with free neighbours.
    fn give_back(&mut self, slot: usize) {
        let mut start = slot;
        let mut length = 1;
        let before = self
            .free
            .range(..slot)
            .next_back()
            .map(|(&first, &run)| (first, run));
        if let Some((first, run)) = before
            && first + run == slot
        {
            self.free.remove(&first);
            start = first;
            length += run;
        }
        if let Some(run) = self.free.remove(&(slot + 1)) {
            length += run;
        }
        if start + length == self.next {
            self.next = start;
        } else {
            self.free.insert(start, length);
        }
    }

    /// The page in `slot`.
    fn get(&self, slot: usize) -> Option<&Frame> {
        self.chunks
            .get(slot / CHUNK)?
            .as_ref()?
            .get(slot % CHUNK)?
            .as_ref()
    }

    /// Puts `frame` in `slot` and returns what was there.
    fn set(&mut self, slot: usize, frame: Option<Frame>) -> Option<Frame> {
        let index = slot / CHUNK;
        if self.chunks.len() <= index {
            self.chunks.resize_with(index + 1, || None);
        }
        let chunk = self
            .chunks
            .get_mut(index)?
            .get_or_insert_with(|| vec![None; CHUNK].into_boxed_slice());
        std::mem::replace(chunk.get_mut(slot % CHUNK)?, frame)
    }
}

/// What every mapped address shows, and the game's placeholders.
#[derive(Debug)]
struct Books {
    /// The page shown at each mapped page address.
    views: BTreeMap<usize, Frame>,
    /// The addresses each page is shown at, by its section and offset.
    shown: BTreeMap<(usize, u64), Vec<usize>>,
    /// The placeholders the game believes it has: start to size.
    placeholders: BTreeMap<usize, usize>,
}

/// The key of the page `frame` holds among the addresses pages are shown at.
fn shown_key(frame: &Frame) -> (usize, u64) {
    (Arc::as_ptr(&frame.section).addr(), frame.offset)
}

impl Books {
    /// Nothing mapped, no placeholders.
    const fn new() -> Self {
        Self {
            views: BTreeMap::new(),
            shown: BTreeMap::new(),
            placeholders: BTreeMap::new(),
        }
    }

    /// Notes `frame` as shown at `address`.
    fn place(&mut self, address: usize, frame: Frame) {
        self.shown
            .entry(shown_key(&frame))
            .or_default()
            .push(address);
        self.views.insert(address, frame);
    }

    /// Forgets the page shown at `address`; whether one was.
    fn take(&mut self, address: usize) -> bool {
        let Some(frame) = self.views.remove(&address) else {
            return false;
        };
        let key = shown_key(&frame);
        if let Some(addresses) = self.shown.get_mut(&key) {
            addresses.retain(|&shown| shown != address);
            if addresses.is_empty() {
                self.shown.remove(&key);
            }
        }
        true
    }

    /// Shows `frame` at `address` in place of what was there. A page already
    /// shown there stays as it is.
    fn show(&mut self, address: usize, frame: Frame) -> bool {
        if self.views.get(&address).is_some_and(|shown| {
            Arc::ptr_eq(&shown.section, &frame.section) && shown.offset == frame.offset
        }) {
            return true;
        }
        let replaced = self.take(address);
        if replaced {
            if let Err(error) = unsafe { vm::unmap_view(address) } {
                failed(address, &error.to_string());
                return false;
            }
        } else {
            let _ = unsafe { vm::split_placeholder(address, PAGE) };
        }
        match vm::map_view(
            frame.section.section.raw_handle(),
            address,
            frame.offset,
            PAGE,
        ) {
            Ok(()) => {
                events::emit(&Event::Mapped {
                    va: address as u64,
                    bytes: PAGE as u64,
                    section: frame.section.shown(),
                    offset: frame.offset,
                    class: classes::class_at(address),
                });
                self.place(address, frame);
                true
            }
            Err(error) => {
                if replaced {
                    unshown(address);
                }
                failed(address, &error.to_string());
                false
            }
        }
    }

    /// Takes the page at `address` away, leaving a placeholder.
    fn hide(&mut self, address: usize) -> bool {
        if !self.take(address) {
            return true;
        }
        match unsafe { vm::unmap_view(address) } {
            Ok(()) => {
                unshown(address);
                true
            }
            Err(error) => {
                failed(address, &error.to_string());
                false
            }
        }
    }

    /// Takes away every page shown in `[start, end)`.
    fn hide_range(&mut self, start: usize, end: usize) {
        let shown: Vec<usize> = self.views.range(start..end).map(|(&at, _)| at).collect();
        for address in shown {
            self.hide(address);
        }
    }

    /// The game's placeholder holding `address`: its start and size.
    fn placeholder_at(&self, address: usize) -> Option<(usize, usize)> {
        self.placeholders
            .range(..=address)
            .next_back()
            .map(|(&start, &size)| (start, size))
            .filter(|&(start, size)| address < start + size)
    }

    /// Cuts `[start, start + size)` out of the game's placeholder that holds
    /// it. Returns false when no placeholder holds all of it.
    fn split(&mut self, start: usize, size: usize) -> bool {
        let Some((first, length)) = self.placeholder_at(start) else {
            return false;
        };
        let end = start.saturating_add(size);
        if end > first + length || size == 0 {
            return false;
        }
        self.placeholders.remove(&first);
        for (piece, piece_end) in [(first, start), (start, end), (end, first + length)] {
            if piece_end > piece {
                self.placeholders.insert(piece, piece_end - piece);
            }
        }
        true
    }

    /// Joins the game's placeholders that exactly cover
    /// `[start, start + size)`. Returns false when they do not.
    fn join(&mut self, start: usize, size: usize) -> bool {
        let end = start.saturating_add(size);
        let mut at = start;
        let mut pieces = Vec::new();
        while at < end {
            match self.placeholders.get(&at) {
                Some(&length) if at + length <= end => {
                    pieces.push(at);
                    at += length;
                }
                _ => return false,
            }
        }
        for piece in pieces {
            self.placeholders.remove(&piece);
        }
        self.placeholders.insert(start, size);
        true
    }

    /// Makes `[start, start + size)` one host placeholder with nothing
    /// mapped in it. Returns whether it is one afterwards.
    fn gather(&mut self, start: usize, size: usize) -> bool {
        let end = start.saturating_add(size);
        self.hide_range(start, end);
        let _ = unsafe { vm::ensure_boundary(start) };
        let _ = unsafe { vm::ensure_boundary(end) };
        let _ = unsafe { vm::coalesce_placeholders(start, size) };
        vm::query(start).is_ok_and(|region| region.allocation_base == start && region.size == size)
    }
}

/// Tells the graphics layer the page at `address` shows nothing now.
fn unshown(address: usize) {
    events::emit(&Event::Unmapped {
        va: address as u64,
        bytes: PAGE as u64,
    });
}

/// Locks the page table.
fn pages() -> MutexGuard<'static, Pages> {
    PAGES.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Locks the books.
fn books() -> MutexGuard<'static, Books> {
    BOOKS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `XMemAllocatePhysicalPages`: `count` holds the pages wanted and receives
/// the pages given, all or none; `pages` receives their numbers.
///
/// # Safety
///
/// `count` points to a page count and `pages` to room for that many numbers,
/// or either is null.
pub(crate) unsafe extern "system" fn allocate_pages(
    flags: u64,
    count: *mut usize,
    pages: *mut usize,
) -> i32 {
    if count.is_null() || pages.is_null() {
        return FALSE;
    }
    let wanted = unsafe { count.read() };
    let numbers = allocate(wanted);
    tracing::debug!(
        target: "xmem",
        flags = format_args!("{flags:#x}"),
        wanted,
        given = numbers.len(),
        "XMemAllocatePhysicalPages"
    );
    if numbers.is_empty() {
        unsafe { count.write(0) };
        return FALSE;
    }
    unsafe { std::ptr::copy_nonoverlapping(numbers.as_ptr(), pages, numbers.len()) };
    TRUE
}

/// `XMemFreePhysicalPages`. Pages still mapped stay readable where they are
/// mapped until they are unmapped.
///
/// # Safety
///
/// `pages` points to `count` page numbers, or is null.
pub(crate) unsafe extern "system" fn free_pages(count: usize, pages: *const usize) -> i32 {
    let Some(numbers) = (unsafe { read_numbers(pages, count) }) else {
        return FALSE;
    };
    let released = {
        let mut table = self::pages();
        let mut released = Vec::with_capacity(numbers.len());
        for slot in numbers.iter().filter_map(|&number| slot_of(number)) {
            if let Some(frame) = table.set(slot, None) {
                table.give_back(slot);
                table.allocated -= 1;
                released.push(frame);
            }
        }
        released
    };
    tracing::debug!(target: "xmem", count, freed = released.len(), "XMemFreePhysicalPages");
    drop(released);
    TRUE
}

/// `XMemMapPhysicalPages`: shows `count` pages at `address`, in place of
/// what is there; null `pages` takes the pages there away. Returns
/// `address`, or null when a page is unknown or the host refuses.
///
/// # Safety
///
/// `pages` points to `count` page numbers, or is null.
pub(crate) unsafe extern "system" fn map_pages(
    address: *mut c_void,
    count: usize,
    pages: *const usize,
) -> *mut c_void {
    let base = address.addr();
    if !base.is_multiple_of(PAGE) {
        return std::ptr::null_mut();
    }
    let addresses: Vec<usize> = (0..count).map(|index| base + index * PAGE).collect();
    let numbers = if pages.is_null() {
        None
    } else {
        let Some(numbers) = (unsafe { read_numbers(pages, count) }) else {
            return std::ptr::null_mut();
        };
        Some(numbers)
    };
    if map(&addresses, numbers.as_deref()) {
        address
    } else {
        std::ptr::null_mut()
    }
}

/// `XMemMapPhysicalPagesScatter`: one page at each address; null `pages`,
/// or a page number of 0, takes the page at that address away.
///
/// # Safety
///
/// `addresses` points to `count` addresses and `pages` to `count` page
/// numbers, or is null.
pub(crate) unsafe extern "system" fn map_pages_scatter(
    addresses: *const *mut c_void,
    count: usize,
    pages: *const usize,
) -> i32 {
    let Some(addresses) = (unsafe { read_numbers(addresses.cast::<usize>(), count) }) else {
        return FALSE;
    };
    let numbers = if pages.is_null() {
        None
    } else {
        let Some(numbers) = (unsafe { read_numbers(pages, count) }) else {
            return FALSE;
        };
        Some(numbers)
    };
    if addresses
        .iter()
        .any(|address| !address.is_multiple_of(PAGE))
    {
        return FALSE;
    }
    if map(&addresses, numbers.as_deref()) {
        TRUE
    } else {
        FALSE
    }
}

/// Notes a placeholder the game reserved.
pub(crate) fn note_placeholder(start: usize, size: usize) {
    books().placeholders.insert(start, size);
}

/// Readies `[start, start + size)` of a placeholder for the game to replace
/// with memory of its own: the host's pieces there become one placeholder
/// and the books forget it.
pub(crate) fn prepare_replace(start: usize, size: usize) {
    let mut books = books();
    if books.placeholder_at(start).is_none() {
        return;
    }
    if !books.gather(start, size) {
        tracing::warn!(
            target: "xmem",
            start = format_args!("{start:#x}"),
            size = format_args!("{size:#x}"),
            "a placeholder could not be readied for replacement"
        );
    }
    if books.split(start, size) {
        books.placeholders.remove(&start);
    }
}

/// The game splits `[start, start + size)` out of one of its placeholders.
/// Returns `None` when Ravana knows no placeholder there.
pub(crate) fn split(start: usize, size: usize) -> Option<bool> {
    books().split(start, size).then_some(true)
}

/// The game joins its placeholders over `[start, start + size)`. Returns
/// `None` when they are not all known.
pub(crate) fn join(start: usize, size: usize) -> Option<bool> {
    books().join(start, size).then_some(true)
}

/// The game releases its placeholder at `start`: the pages shown in it go,
/// then the host's pieces of it. Returns `None` when Ravana knows no
/// placeholder starting there.
pub(crate) fn release(start: usize) -> Option<bool> {
    let mut books = books();
    let size = books.placeholders.get(&start).copied()?;
    books.gather(start, size);
    let released = unsafe { vm::free(start, 0, MEM_RELEASE) }.is_ok();
    if released {
        books.placeholders.remove(&start);
    }
    Some(released)
}

/// The bytes of all allocated pages.
pub(crate) fn allocated_bytes() -> usize {
    pages().allocated * PAGE
}

/// Allocates `wanted` pages, in sections of at most [`MAX_SECTION`] bytes
/// that the GPU can open, and returns their numbers, or nothing when the
/// host or the page numbers run out.
fn allocate(wanted: usize) -> Vec<usize> {
    if wanted.checked_mul(PAGE).is_none_or(|size| size == 0) {
        return Vec::new();
    }
    let per_section = MAX_SECTION / PAGE;
    let mut sections = Vec::with_capacity(wanted.div_ceil(per_section));
    let mut left = wanted;
    while left > 0 {
        let take = left.min(per_section);
        match Section::new(take * PAGE) {
            Ok(section) => sections.push((
                Arc::new(Backing {
                    id: events::section_id(),
                    section,
                    window: OnceLock::new(),
                }),
                take,
            )),
            Err(error) => {
                tracing::warn!(target: "xmem", wanted, %error, "no section for physical pages");
                return Vec::new();
            }
        }
        left -= take;
    }
    let mut table = pages();
    let Some(first) = table.take(wanted) else {
        tracing::warn!(target: "xmem", wanted, "out of physical page numbers");
        return Vec::new();
    };
    let mut numbers = Vec::with_capacity(wanted);
    let mut slot = first;
    for (section, count) in sections {
        for index in 0..count {
            let frame = Frame {
                section: Arc::clone(&section),
                offset: u64::try_from(index * PAGE).unwrap_or(u64::MAX),
            };
            table.set(slot, Some(frame));
            numbers.push(slot * FRAMES_PER_PAGE);
            slot += 1;
        }
    }
    table.allocated += wanted;
    numbers
}

/// Where Ravana writes bytes `[offset, offset + length)` of the pages
/// `numbers` (one per 64 KiB, the first starting `offset` bytes in): runs of
/// host memory, each an address and a length, joined where pages lie side
/// by side in one section. `None` when a page is unknown or a section has
/// no view.
pub(crate) fn runs(numbers: &[usize], offset: usize, length: usize) -> Option<Vec<(usize, usize)>> {
    let mut runs: Vec<(usize, usize)> = Vec::new();
    let mut previous: Option<(Arc<Backing>, u64)> = None;
    let table = pages();
    let mut position = offset;
    let end = offset.checked_add(length)?;
    while position < end {
        let index = position / PAGE;
        let within = position % PAGE;
        let take = (PAGE - within).min(end - position);
        let frame = slot_of(*numbers.get(index)?).and_then(|slot| table.get(slot))?;
        let base = frame.section.window()?;
        let address = base + usize::try_from(frame.offset).ok()? + within;
        let joins = previous.as_ref().is_some_and(|(backing, last)| {
            Arc::ptr_eq(backing, &frame.section) && *last + PAGE as u64 == frame.offset
        }) && within == 0;
        match runs.last_mut() {
            Some(run) if joins => run.1 += take,
            _ => runs.push((address, take)),
        }
        previous = Some((Arc::clone(&frame.section), frame.offset));
        position += take;
    }
    Some(runs)
}

/// The game's addresses that show bytes `[offset, offset + length)` of the
/// pages `numbers` (one per 64 KiB, the first starting `offset` bytes in):
/// each address and length, for telling who follows the game's memory
/// what a write to those pages changed.
pub(crate) fn shown_at(numbers: &[usize], offset: usize, length: usize) -> Vec<(usize, usize)> {
    let mut wanted = Vec::new();
    {
        let table = pages();
        let mut position = offset;
        let end = offset.saturating_add(length);
        while position < end {
            let within = position % PAGE;
            let take = (PAGE - within).min(end - position);
            if let Some(frame) = numbers
                .get(position / PAGE)
                .and_then(|&number| slot_of(number))
                .and_then(|slot| table.get(slot))
            {
                wanted.push((shown_key(frame), within, take));
            }
            position += take;
        }
    }
    let books = books();
    wanted
        .into_iter()
        .flat_map(|(key, within, take)| {
            books
                .shown
                .get(&key)
                .into_iter()
                .flatten()
                .map(move |&address| (address + within, take))
                .collect::<Vec<_>>()
        })
        .collect()
}

/// Shows page `numbers[i]` at `addresses[i]`, or takes the page there away
/// when `numbers` is `None` or the number is 0. Returns false when a page is
/// unknown or the host refuses.
fn map(addresses: &[usize], numbers: Option<&[usize]>) -> bool {
    let frames: Vec<Option<Frame>> = match numbers {
        None => vec![None; addresses.len()],
        Some(numbers) => {
            let table = pages();
            let mut frames = Vec::with_capacity(numbers.len());
            for &number in numbers {
                if number == 0 {
                    frames.push(None);
                    continue;
                }
                let Some(frame) = slot_of(number).and_then(|slot| table.get(slot)) else {
                    tracing::warn!(target: "xmem", number, "the game mapped an unknown page");
                    return false;
                };
                frames.push(Some(frame.clone()));
            }
            frames
        }
    };
    let mut books = books();
    let mut done = true;
    for (&address, frame) in addresses.iter().zip(frames) {
        done &= match frame {
            Some(frame) => books.show(address, frame),
            None => books.hide(address),
        };
    }
    done
}

/// Copies `count` words from the game's array at `pointer`, or `None` when
/// the pointer is null or the count absurd.
///
/// # Safety
///
/// `pointer` is null or points to `count` readable words.
unsafe fn read_numbers(pointer: *const usize, count: usize) -> Option<Vec<usize>> {
    if pointer.is_null() || count > SLOT_LIMIT {
        return None;
    }
    if count == 0 {
        return Some(Vec::new());
    }
    Some(unsafe { std::slice::from_raw_parts(pointer, count) }.to_vec())
}

/// The slot of page `number`, when it names one.
fn slot_of(number: usize) -> Option<usize> {
    if !number.is_multiple_of(FRAMES_PER_PAGE) {
        return None;
    }
    Some(number / FRAMES_PER_PAGE).filter(|slot| (FIRST_SLOT..SLOT_LIMIT).contains(slot))
}

/// Logs a mapping failure: the first few, then at every power of two.
fn failed(address: usize, error: &str) {
    let count = FAILURES.fetch_add(1, Ordering::Relaxed) + 1;
    if count <= 8 || count.is_power_of_two() {
        tracing::warn!(
            target: "xmem",
            address = format_args!("{address:#x}"),
            failures = count,
            error,
            "a physical page could not be mapped"
        );
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::c_void;

    use super::{
        Books, PAGE, Pages, allocate_pages, free_pages, map_pages, map_pages_scatter,
        note_placeholder, release, runs, shown_at, slot_of,
    };
    use ravana_sys::vm::{self, Placement};

    /// Slots are taken first-fit from freed runs, then from fresh ones.
    #[test]
    fn slots_are_reused() {
        let mut pages = Pages::new();
        let first = pages.take(4).unwrap();
        let second = pages.take(2).unwrap();
        assert_eq!(second, first + 4);
        pages.give_back(first + 1);
        pages.give_back(first + 2);
        assert_eq!(pages.take(2), Some(first + 1));
        pages.give_back(second);
        pages.give_back(second + 1);
        assert_eq!(pages.next, second);
    }

    /// Page numbers are 64 KiB-aligned frame numbers inside the slot range.
    #[test]
    fn page_numbers() {
        assert_eq!(slot_of(0x10_0000), Some(0x1_0000));
        assert_eq!(slot_of(0x10_0001), None);
        assert_eq!(slot_of(0x10), None);
    }

    /// The books follow the game's splits and joins.
    #[test]
    fn placeholders_split_and_join() {
        let mut books = Books::new();
        books.placeholders.insert(0x10_0000, 4 * PAGE);
        assert!(books.split(0x10_0000 + PAGE, PAGE));
        assert_eq!(books.placeholders.len(), 3);
        assert!(!books.split(0x10_0000, 3 * PAGE));
        assert!(books.join(0x10_0000, 4 * PAGE));
        assert_eq!(books.placeholders.get(&0x10_0000), Some(&(4 * PAGE)));
    }

    /// Streamed bytes written through the page runs show at the mapped
    /// addresses; consecutive pages of one allocation make one run.
    #[test]
    fn runs_reach_mapped_pages() {
        let placement = Placement {
            lowest: 1 << 32,
            highest: (1 << 37) - 1,
            alignment: 0,
            top_down: false,
        };
        let base = vm::reserve_placeholder(4 * PAGE, placement).unwrap();
        note_placeholder(base, 4 * PAGE);
        let mut count = 3_usize;
        let mut numbers = [0_usize; 3];
        assert_eq!(
            unsafe { allocate_pages(0, &raw mut count, numbers.as_mut_ptr()) },
            1
        );
        let at = base as *mut c_void;
        assert_eq!(unsafe { map_pages(at, 3, numbers.as_ptr()) }, at);
        let found = runs(&numbers, 100, 2 * PAGE).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].1, 2 * PAGE);
        let byte = (found[0].0 as *mut u8).wrapping_add(PAGE);
        unsafe { byte.write_volatile(0x7E) };
        let seen = unsafe { ((base + 100 + PAGE) as *const u8).read_volatile() };
        assert_eq!(seen, 0x7E);
        let scattered = [numbers[2], numbers[0]];
        assert_eq!(runs(&scattered, 0, 2 * PAGE).unwrap().len(), 2);
        assert_eq!(unsafe { free_pages(3, numbers.as_ptr()) }, 1);
        assert_eq!(release(base), Some(true));
    }

    /// A page shown at two addresses is found at both from its number, and
    /// only where it is shown.
    #[test]
    fn finds_where_pages_are_shown() {
        let placement = Placement {
            lowest: 1 << 32,
            highest: (1 << 37) - 1,
            alignment: 0,
            top_down: false,
        };
        let base = vm::reserve_placeholder(8 * PAGE, placement).unwrap();
        note_placeholder(base, 8 * PAGE);
        let mut count = 1_usize;
        let mut numbers = [0_usize; 1];
        assert_eq!(
            unsafe { allocate_pages(0, &raw mut count, numbers.as_mut_ptr()) },
            1
        );
        assert_eq!(shown_at(&numbers, 0, PAGE), Vec::new());
        let addresses = [base as *mut c_void, (base + 3 * PAGE) as *mut c_void];
        let both = [numbers[0], numbers[0]];
        assert_eq!(
            unsafe { map_pages_scatter(addresses.as_ptr(), 2, both.as_ptr()) },
            1
        );
        let mut found = shown_at(&numbers, 16, 100);
        found.sort_unstable();
        assert_eq!(found, vec![(base + 16, 100), (base + 3 * PAGE + 16, 100)]);
        assert_eq!(unsafe { free_pages(1, numbers.as_ptr()) }, 1);
        assert_eq!(release(base), Some(true));
    }

    /// A page mapped at two addresses shows the same bytes, survives a
    /// remap of one of them, and a release gives everything back.
    #[test]
    fn pages_map_alias_and_release() {
        let placement = Placement {
            lowest: 1 << 32,
            highest: (1 << 40) - 1,
            alignment: 0,
            top_down: false,
        };
        let base = vm::reserve_placeholder(8 * PAGE, placement).unwrap();
        note_placeholder(base, 8 * PAGE);
        let mut count = 2_usize;
        let mut numbers = [0_usize; 2];
        assert_eq!(
            unsafe { allocate_pages(0, &raw mut count, numbers.as_mut_ptr()) },
            1
        );
        let at = base as *mut c_void;
        assert_eq!(unsafe { map_pages(at, 2, numbers.as_ptr()) }, at);
        let addresses = [(base + 5 * PAGE) as *mut c_void];
        assert_eq!(
            unsafe { map_pages_scatter(addresses.as_ptr(), 1, numbers.as_ptr()) },
            1
        );
        unsafe { (base as *mut u32).write_volatile(0x5A5A_A5A5) };
        let seen = unsafe { ((base + 5 * PAGE) as *const u32).read_volatile() };
        assert_eq!(seen, 0x5A5A_A5A5);
        let swapped = [numbers[1], numbers[0]];
        assert_eq!(unsafe { map_pages(at, 2, swapped.as_ptr()) }, at);
        let moved = unsafe { ((base + PAGE) as *const u32).read_volatile() };
        assert_eq!(moved, 0x5A5A_A5A5);
        assert_eq!(unsafe { free_pages(2, numbers.as_ptr()) }, 1);
        assert_eq!(release(base), Some(true));
    }
}
