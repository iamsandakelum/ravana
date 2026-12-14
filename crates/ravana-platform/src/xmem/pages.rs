//! Physical pages. Each `XMemAllocatePhysicalPages` call becomes one
//! pagefile section of its pages, reserved, its pages committed through
//! the first view that shows them; the game names each 64 KiB page by a
//! number counting 4 KiB frames, so a multiple of 16, keeps it as a 21-bit
//! `number >> 4` and rebuilds it with `<< 4`. Numbers start at
//! `0x10_0000` and are never reused, and 0 never names a page: the game
//! passes 0 to mean "unmap". A page still mapped stays readable through
//! its views after it is freed, as views hold their section.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, OnceLock, PoisonError, RwLock};

use ravana_core::switches::{Flag, Rule};
use ravana_sys::section::{Section, View};
use windows::Win32::Foundation::HANDLE;

use super::{PAGE, layered, virt};

/// The first page number.
const FIRST_NUMBER: u64 = 0x10_0000;

/// Page numbers count 4 KiB frames: a page takes 16.
const FRAMES: u64 = 16;

/// `RAVANA_SECTION_WINDOW`: `0` keeps no view of a page section of our
/// own; every page write then maps a view of its own.
static SECTION_WINDOW: Flag = Flag::new("RAVANA_SECTION_WINDOW", Rule::OnUnlessZero);

/// The next section's id, for the GPU side.
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// The pages of one `XMemAllocatePhysicalPages` call.
#[derive(Debug)]
pub struct PageSection {
    /// The id the GPU side knows the section by.
    id: u64,
    /// The section.
    section: Arc<Section>,
    /// Its pages.
    pages: usize,
    /// Our own view of the whole section, made on first need; `None` when
    /// Windows refused it.
    window: OnceLock<Option<View>>,
    /// One bit per page, set once the page was committed through any view.
    committed: Box<[AtomicU64]>,
}

impl PageSection {
    /// A section of `pages` pages: committed whole under the compatibility
    /// layer, else reserved, its pages committed as views show them.
    fn new(pages: usize) -> Option<Self> {
        let bytes = pages.checked_mul(PAGE)?;
        let made = if layered() {
            Section::new(bytes)
        } else {
            Section::reserved(bytes)
        };
        let section = match made {
            Ok(section) => Arc::new(section),
            Err(error) => {
                tracing::warn!(target: "xmem", pages, %error, "Windows refused physical pages");
                return None;
            }
        };
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        ravana_watch::views::section_made(id, Arc::clone(&section), layered());
        let committed = (0..pages.div_ceil(64)).map(|_| AtomicU64::new(0)).collect();
        Some(Self {
            id,
            section,
            pages,
            window: OnceLock::new(),
            committed,
        })
    }

    /// The id the GPU side knows the section by.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// Its pages.
    pub fn pages(&self) -> usize {
        self.pages
    }

    /// The section's handle, valid while the section lives.
    pub fn handle(&self) -> HANDLE {
        self.section.raw_handle()
    }

    /// Whether every page in `[first, end)` was committed.
    pub fn all_committed(&self, first: usize, end: usize) -> bool {
        (first..end).all(|page| self.is_committed(page))
    }

    /// Whether page `page` was committed.
    pub(crate) fn is_committed(&self, page: usize) -> bool {
        self.committed
            .get(page / 64)
            .is_some_and(|word| word.load(Ordering::Acquire) & (1 << (page % 64)) != 0)
    }

    /// Notes pages `[first, end)` as committed.
    pub fn mark_committed(&self, first: usize, end: usize) {
        for page in first..end.min(self.pages) {
            if let Some(word) = self.committed.get(page / 64) {
                word.fetch_or(1 << (page % 64), Ordering::AcqRel);
            }
        }
    }

    /// The address of pages `[first, first + count)` in the section window,
    /// its pages committed; `None` when the window is off or refused, or
    /// the pages run past the section.
    pub fn window(&self, first: usize, count: usize) -> Option<usize> {
        if !SECTION_WINDOW.on() || first.checked_add(count)? > self.pages {
            return None;
        }
        let base = self
            .window
            .get_or_init(|| match self.section.map() {
                Ok(view) => Some(view),
                Err(error) => {
                    tracing::warn!(target: "xmem", pages = self.pages, %error, "no window on physical pages");
                    None
                }
            })
            .as_ref()?
            .as_ptr()
            .addr();
        let mut page = first;
        while page < first + count {
            if self.is_committed(page) {
                page += 1;
                continue;
            }
            let start = page;
            while page < first + count && !self.is_committed(page) {
                page += 1;
            }
            if !layered() && !virt::commit(base + start * PAGE, (page - start) * PAGE) {
                return None;
            }
            self.mark_committed(start, page);
        }
        Some(base + first * PAGE)
    }

    /// Maps `count` pages of the section from page `first` on a view of
    /// our own, its pages committed, for a write when there is no window.
    pub fn own_view(&self, first: usize, count: usize) -> Option<View> {
        let offset = u64::try_from(first.checked_mul(PAGE)?).ok()?;
        let view = match self.section.map_part(offset, count.checked_mul(PAGE)?) {
            Ok(view) => view,
            Err(error) => {
                tracing::warn!(target: "xmem", first, count, %error, "no view on physical pages");
                return None;
            }
        };
        if !layered() && !virt::commit(view.as_ptr().addr(), view.size()) {
            return None;
        }
        self.mark_committed(first, first + count);
        Some(view)
    }
}

impl Drop for PageSection {
    /// Unmaps the window, then tells the GPU side the section is gone;
    /// the handle closes with the last holder of the section.
    fn drop(&mut self) {
        drop(self.window.take());
        ravana_watch::views::section_gone(self.id);
    }
}

/// A page section and a page of it.
#[derive(Debug, Clone)]
pub struct Slice {
    /// The section.
    pub section: Arc<PageSection>,
    /// The page.
    pub index: usize,
}

impl Slice {
    /// The slice `pages` pages after this one in the same section.
    #[must_use]
    pub fn after(&self, pages: usize) -> Self {
        Self {
            section: Arc::clone(&self.section),
            index: self.index + pages,
        }
    }

    /// Whether `next` is the page `pages` pages after this one in the same
    /// section.
    pub fn continued_by(&self, next: &Self, pages: usize) -> bool {
        Arc::ptr_eq(&self.section, &next.section) && next.index == self.index + pages
    }

    /// The slice's byte offset in its section.
    pub fn offset(&self) -> u64 {
        u64::try_from(self.index * PAGE).unwrap_or(u64::MAX)
    }
}

/// The page table: page numbers to slices, and the next number.
#[derive(Debug)]
struct Table {
    /// The next number given.
    next: u64,
    /// The pages, by number.
    pages: HashMap<u64, Slice>,
}

/// The page table; held only for a lookup or a change, never across a
/// call into Windows.
static TABLE: LazyLock<RwLock<Table>> = LazyLock::new(|| {
    RwLock::new(Table {
        next: FIRST_NUMBER,
        pages: HashMap::new(),
    })
});

/// The slices of `numbers`, `None` for numbers naming no page, from one
/// read of the table.
pub fn lookup(numbers: &[u64]) -> Vec<Option<Slice>> {
    let table = TABLE.read().unwrap_or_else(PoisonError::into_inner);
    numbers
        .iter()
        .map(|number| table.pages.get(number).cloned())
        .collect()
}

/// Why pages could not be put in address order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unarranged {
    /// The first page's section is smaller than the reservation.
    Smaller,
    /// The pages are not all of one section, or one is unknown.
    Mixed,
}

/// Gives each of `numbers`, about to be mapped at `base` inside the
/// 32-bit reservation of `bytes` from `start`, the page of its section at
/// its address's place there, swapping with the number holding that page
/// while both pages are fresh, never committed. The pages moved, and
/// those left where they were as not fresh.
///
/// # Errors
///
/// [`Unarranged`] says why nothing moved.
pub fn arrange(
    start: usize,
    bytes: usize,
    base: usize,
    numbers: &[u64],
) -> Result<(usize, usize), Unarranged> {
    let mut table = TABLE.write().unwrap_or_else(PoisonError::into_inner);
    let section = numbers
        .first()
        .and_then(|number| table.pages.get(number))
        .map(|slice| Arc::clone(&slice.section))
        .ok_or(Unarranged::Mixed)?;
    if section.pages() < bytes / PAGE {
        return Err(Unarranged::Smaller);
    }
    let of_section = |slice: &Slice| Arc::ptr_eq(&slice.section, &section);
    if !numbers
        .iter()
        .all(|number| table.pages.get(number).is_some_and(of_section))
    {
        return Err(Unarranged::Mixed);
    }
    let mut holders: HashMap<usize, u64> = table
        .pages
        .iter()
        .filter(|(_, slice)| of_section(slice))
        .map(|(&number, slice)| (slice.index, number))
        .collect();
    let place = (base - start) / PAGE;
    let (mut moved, mut left) = (0, 0);
    for (offset, &number) in numbers.iter().enumerate() {
        let wanted = place + offset;
        let Some(current) = table.pages.get(&number).map(|slice| slice.index) else {
            continue;
        };
        if current == wanted {
            continue;
        }
        if section.is_committed(current) || section.is_committed(wanted) {
            left += 1;
            continue;
        }
        match holders.get(&wanted).copied() {
            Some(other) => {
                if let Some(slice) = table.pages.get_mut(&other) {
                    slice.index = current;
                }
                holders.insert(current, other);
            }
            None => {
                holders.remove(&current);
            }
        }
        if let Some(slice) = table.pages.get_mut(&number) {
            slice.index = wanted;
        }
        holders.insert(wanted, number);
        moved += 1;
    }
    Ok((moved, left))
}

/// `XMemAllocatePhysicalPages(flags, count, pages)`: all `*count` pages or
/// none, as one section; their numbers go to `pages`. On failure `count`
/// is 0, or unchanged when it was 0 or too many.
///
/// # Safety
///
/// `count` must be null or point at the count, `pages` null or room for
/// that many numbers.
pub unsafe extern "system" fn allocate_physical_pages(
    flags: u64,
    count: *mut usize,
    pages: *mut usize,
) -> i32 {
    if count.is_null() || pages.is_null() {
        return 0;
    }
    let wanted = unsafe { count.read() };
    if wanted == 0 || wanted.checked_mul(PAGE).is_none() {
        return 0;
    }
    let Some(section) = PageSection::new(wanted) else {
        unsafe { count.write(0) };
        return 0;
    };
    tracing::debug!(target: "xmem", pages = wanted, flags = format_args!("{flags:#x}"), "physical pages allocated");
    let section = Arc::new(section);
    let numbers: Vec<u64> = {
        let mut table = TABLE.write().unwrap_or_else(PoisonError::into_inner);
        let first = table.next;
        table.next += FRAMES * u64::try_from(wanted).unwrap_or(u64::MAX / FRAMES);
        (0..wanted)
            .map(|index| {
                let number = first + FRAMES * u64::try_from(index).unwrap_or(0);
                table.pages.insert(
                    number,
                    Slice {
                        section: Arc::clone(&section),
                        index,
                    },
                );
                number
            })
            .collect()
    };
    for (index, number) in numbers.into_iter().enumerate() {
        let slot = pages.wrapping_add(index);
        unsafe { slot.write(usize::try_from(number).unwrap_or(0)) };
    }
    1
}

/// `XMemFreePhysicalPages(count, pages)`: unknown numbers are passed over;
/// a section goes when its last page and view have.
///
/// # Safety
///
/// `pages` must be null or hold `count` numbers.
pub unsafe extern "system" fn free_physical_pages(count: usize, pages: *const usize) -> i32 {
    if pages.is_null() {
        return 0;
    }
    let numbers = unsafe { std::slice::from_raw_parts(pages, count) };
    let removed: Vec<Slice> = {
        let mut table = TABLE.write().unwrap_or_else(PoisonError::into_inner);
        numbers
            .iter()
            .filter_map(|&number| table.pages.remove(&u64::try_from(number).unwrap_or(0)))
            .collect()
    };
    drop(removed);
    1
}
