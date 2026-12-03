//! Helpers the tests of every module share: one lock that keeps tests of
//! the process-wide tracking state from running at once, the game's kinds
//! of memory with the notices the platform sends for them, its plain loads
//! and stores, and settings changed for one test.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use ravana_sys::section::Section;
use ravana_sys::vm::{self, Placement};

use crate::quiet::BLOCK;
use crate::{ask, mapping, notices, settings, views};

/// Held by each test that touches the process-wide tracking state.
static SERIAL: Mutex<()> = Mutex::new(());

/// Keeps other tracking tests out until dropped.
pub(crate) fn serial() -> MutexGuard<'static, ()> {
    SERIAL.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Where the tests place the game's memory: above 4 GiB, as the platform
/// does.
pub(crate) const HIGH: Placement = Placement {
    lowest: 1 << 32,
    highest: (1 << 40) - 1,
    alignment: 0,
    top_down: false,
};

/// `MEM_RELEASE`.
const RELEASE: u32 = 0x8000;

/// `MEM_COMMIT`.
pub(crate) const COMMIT: u32 = 0x1000;

/// Stores `value` at `address` as the game would: one plain store, which
/// faults into the handler where the block is guarded. Only ever given
/// addresses of memory a test made for the game.
pub(crate) fn poke(address: usize, value: u8) {
    let pointer = std::ptr::with_exposed_provenance_mut::<u8>(address);
    unsafe { pointer.write_volatile(value) }
}

/// Loads the byte at `address` as the game would. Only ever given
/// addresses of memory a test made for the game.
pub(crate) fn peek(address: usize) -> u8 {
    let pointer = std::ptr::with_exposed_provenance::<u8>(address);
    unsafe { pointer.read_volatile() }
}

/// Unmaps the view at `address`, leaving a placeholder. Only ever given
/// views a test mapped.
pub(crate) fn unmap(address: usize) {
    unsafe { vm::unmap_view(address) }.unwrap();
}

/// Frees the allocation or placeholder at `address`. Only ever given
/// memory a test made.
pub(crate) fn release(address: usize) {
    let _ = unsafe { vm::free(address, 0, RELEASE) };
}

/// Splits `[address, address + size)` out of the placeholder holding it.
/// Only ever given placeholders a test made.
pub(crate) fn split(address: usize, size: usize) {
    let _ = unsafe { vm::split_placeholder(address, size) };
}

/// Write-watched private memory of whole blocks, freed on drop.
pub(crate) struct Watched {
    /// The first byte.
    pub(crate) base: usize,
}

impl Watched {
    /// Commits `blocks` blocks with write watch, the watch then emptied.
    pub(crate) fn new(blocks: usize) -> Self {
        let kind = 0x3000 | vm::WRITE_WATCH;
        let base = vm::allocate(None, blocks * BLOCK, kind, 0x04, HIGH).unwrap();
        let mut answer = vec![0; blocks * 16];
        vm::written_pages(base, blocks * BLOCK, &mut answer).unwrap();
        Self { base }
    }

    /// The address of block `block`, plus `offset`.
    pub(crate) fn at(&self, block: usize, offset: usize) -> usize {
        self.base + block * BLOCK + offset
    }
}

impl Drop for Watched {
    /// Frees the memory.
    fn drop(&mut self) {
        release(self.base);
    }
}

/// The next section id the tests hand out; never reused.
static NEXT_SECTION: AtomicU64 = AtomicU64::new(1 << 40);

/// A section of whole blocks shown at several places in the game's
/// memory, each a view of all of it in a placeholder of its own, made and
/// taken away with the notices the platform sends.
pub(crate) struct Shown {
    /// The section.
    pub(crate) section: Arc<Section>,
    /// Its id.
    pub(crate) id: u64,
    /// Where each view starts.
    pub(crate) views: Vec<usize>,
    /// Bytes of the section and of each view.
    pub(crate) bytes: usize,
}

impl Shown {
    /// A committed section of `blocks` blocks shown `views` times.
    pub(crate) fn new(blocks: usize, views: usize) -> Self {
        Self::of(Section::new(blocks * BLOCK).unwrap(), blocks, views, true)
    }

    /// A section of `blocks` blocks, committed or reserved as `committed`
    /// says, shown `views` times.
    pub(crate) fn of(section: Section, blocks: usize, count: usize, committed: bool) -> Self {
        let id = NEXT_SECTION.fetch_add(1, Ordering::Relaxed);
        let section = Arc::new(section);
        views::section_made(id, Arc::clone(&section), committed);
        let mut shown = Self {
            section,
            id,
            views: Vec::new(),
            bytes: blocks * BLOCK,
        };
        for _ in 0..count {
            shown.add_view();
        }
        shown
    }

    /// Shows the section once more; the new view's start.
    pub(crate) fn add_view(&mut self) -> usize {
        let base = vm::reserve_placeholder(self.bytes, HIGH).unwrap();
        self.map_at(base, 0, self.bytes);
        self.views.push(base);
        base
    }

    /// Maps `bytes` of the section from `offset` into the placeholder that
    /// covers exactly `[base, base + bytes)`, with the notices.
    pub(crate) fn map_at(&self, base: usize, offset: usize, bytes: usize) {
        let _change = mapping::change_begins();
        vm::map_view(self.section.raw_handle(), base, offset as u64, bytes).unwrap();
        notices::remapped(base, bytes);
        notices::view_mapped(base, bytes, self.id, offset as u64);
    }

    /// The address of `offset` in block `block` of view `view`.
    pub(crate) fn at(&self, view: usize, block: usize, offset: usize) -> usize {
        self.views[view] + block * BLOCK + offset
    }

    /// The range of view `view`.
    pub(crate) fn range(&self, view: usize) -> (usize, usize) {
        (self.views[view], self.views[view] + self.bytes)
    }
}

impl Drop for Shown {
    /// Unmaps every view, with the notices, and lets the section go.
    fn drop(&mut self) {
        for &base in &self.views {
            let _change = mapping::change_begins();
            notices::unmapping(base, self.bytes);
            let _ = unsafe { vm::unmap_view(base) };
            notices::freed(base, 0);
            release(base);
        }
        views::section_gone(self.id);
    }
}

/// The pages a query of `[start, end)` with guards reported written: those
/// it noted under its own stamp. `None` when it could not say.
pub(crate) fn reported(start: usize, end: usize) -> Option<Vec<u64>> {
    let mut found = Vec::new();
    let stamp = ask::query(start, end, true, &mut found)?;
    Some(
        found
            .into_iter()
            .filter(|&(_, noted)| noted == stamp)
            .map(|(page, _)| page)
            .collect(),
    )
}

/// The block numbers of `[start, end)`.
pub(crate) fn blocks(start: usize, end: usize) -> Vec<u64> {
    (crate::quiet::block_of(start)..crate::quiet::block_of(end)).collect()
}

/// Settings changed for one test, put back when dropped.
pub(crate) struct Changed {
    /// The cool-down before, in microseconds.
    rest: u64,
    /// The hot extension before, in microseconds.
    hot: u64,
    /// Whether faults opened without the lock before.
    unlocked: bool,
    /// Whether known holes were on before.
    holes: bool,
    /// Whether the game's stores went beside the guards before.
    beside: bool,
}

impl Changed {
    /// No cool-down, no hot extension and no stores beside the guards,
    /// faults opening without the lock as `unlocked` says.
    pub(crate) fn plain(unlocked: bool) -> Self {
        let settings = settings::get();
        let kept = Self {
            rest: settings.rest_us.swap(0, Ordering::Relaxed),
            hot: settings.hot_us.swap(0, Ordering::Relaxed),
            unlocked: settings.fault_unlocked.swap(unlocked, Ordering::Relaxed),
            holes: settings.known_holes.load(Ordering::Relaxed),
            beside: settings.store_beside.swap(false, Ordering::Relaxed),
        };
        settings.known_holes.store(true, Ordering::Relaxed);
        kept
    }
}

/// Sets the cool-down, in microseconds.
pub(crate) fn set_rest(micros: u64) {
    settings::get().rest_us.store(micros, Ordering::Relaxed);
}

/// Sets the hot extension, in microseconds.
pub(crate) fn set_hot(micros: u64) {
    settings::get().hot_us.store(micros, Ordering::Relaxed);
}

/// Turns known holes on or off.
pub(crate) fn set_holes(on: bool) {
    settings::get().known_holes.store(on, Ordering::Relaxed);
}

impl Drop for Changed {
    /// Puts the settings back.
    fn drop(&mut self) {
        let settings = settings::get();
        settings.rest_us.store(self.rest, Ordering::Relaxed);
        settings.hot_us.store(self.hot, Ordering::Relaxed);
        settings
            .fault_unlocked
            .store(self.unlocked, Ordering::Relaxed);
        settings.known_holes.store(self.holes, Ordering::Relaxed);
        settings.store_beside.store(self.beside, Ordering::Relaxed);
    }
}

/// A book view of the tests: (address, bytes, section, offset), where the
/// platform has a placeholder and no view yet.
type BookView = (usize, usize, Arc<Section>, usize);

/// Book views the tests keep.
static BOOK_VIEWS: Mutex<Vec<BookView>> = Mutex::new(Vec::new());

/// Whether the tests' book-view hooks are in place.
static BOOK_HOOKS: AtomicBool = AtomicBool::new(false);

/// Installs book-view hooks that answer for the tests' book views only.
pub(crate) fn book_hooks() {
    if BOOK_HOOKS.swap(true, Ordering::SeqCst) {
        return;
    }
    crate::hooks::install_books(crate::hooks::BookHooks {
        make_real: book_make_real,
        make_real_for_fault: |address, _| book_make_real(address, 1),
        read: |_, _| 0,
        runs: book_runs,
    });
}

/// Keeps `[at, at + bytes)` as a book view of `section` from `offset`, told
/// to the view book; the placeholder must cover exactly that range.
pub(crate) fn add_book_view(at: usize, bytes: usize, shown: &Shown, offset: usize) {
    BOOK_VIEWS
        .lock()
        .unwrap()
        .push((at, bytes, Arc::clone(&shown.section), offset));
    let _change = mapping::change_begins();
    notices::remapped(at, bytes);
    notices::view_mapped(at, bytes, shown.id, offset as u64);
}

/// The tests' book-view runs in `[at, at + len)`.
fn book_runs(at: usize, len: usize, out: &mut Vec<(usize, usize)>) {
    let end = at.saturating_add(len);
    for (start, bytes, _, _) in BOOK_VIEWS.lock().unwrap().iter() {
        let from = at.max(*start);
        let to = end.min(start + bytes);
        if from < to {
            out.push((from, to));
        }
    }
}

/// Maps the tests' book views touching `[at, at + len)` for real, with the
/// notice; whether any was.
fn book_make_real(at: usize, len: usize) -> bool {
    let end = at.saturating_add(len);
    let mut books = BOOK_VIEWS.lock().unwrap();
    let Some(index) = books
        .iter()
        .position(|(start, bytes, _, _)| *start < end && at < start + bytes)
    else {
        return false;
    };
    let (start, bytes, section, offset) = books.swap_remove(index);
    drop(books);
    vm::map_view(section.raw_handle(), start, offset as u64, bytes).unwrap();
    notices::made_real(start, bytes);
    true
}
