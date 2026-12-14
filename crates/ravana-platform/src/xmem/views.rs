//! The view book and the shown index. A view shows consecutive pages of
//! one section at a game address; a hole is a placeholder that is exactly
//! one former view's range, so the next view there needs no split. One
//! mutex, the view book, covers every map, unmap, split and commit of the
//! game's views, taken after the write watch's mapping lock. The shown
//! index is the book read the other way, from a page to the addresses
//! showing it, for DirectStorage's notices; it has a lock of its own so
//! they never wait for a mapping call.
//!
//! A partial unmap of a view is an unmap of all of it and a map of what
//! stays, so for a moment pages the game never gave up are not mapped.
//! That is safe only because every mapping change holds the mapping lock,
//! so no in-place read of game memory runs, and because the write watch's
//! fault handler sends a game thread that faulted during a change back to
//! its access once the change is over.

use std::cell::Cell;
use std::collections::{BTreeMap, HashMap};
use std::ops::{Deref, DerefMut};
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError, RwLock};

use ravana_sys::vm;
use ravana_watch::notices;

use super::pages::Slice;
use super::{PAGE, books, costs, layered, lean, virt};

/// Views of more pages than this are kept apart in the shown index.
const LONG_VIEW: usize = 64;

/// A view: `len` bytes of one section, from `first`, on the host or only
/// in the books.
#[derive(Debug, Clone)]
pub struct View {
    /// Its length in bytes.
    pub len: usize,
    /// The slice at its start.
    pub first: Slice,
    /// Whether it is kept only in the books, over a placeholder.
    pub book: bool,
}

impl View {
    /// The slice shown `offset` bytes into the view.
    pub fn part_at(&self, offset: usize) -> Slice {
        self.first.after(offset / PAGE)
    }
}

/// The view book: views and holes by start address.
#[derive(Debug, Default)]
pub struct Book {
    /// The views.
    pub views: BTreeMap<usize, View>,
    /// The holes, start to length.
    pub holes: BTreeMap<usize, usize>,
}

/// The view book.
static BOOK: Mutex<Book> = Mutex::new(Book {
    views: BTreeMap::new(),
    holes: BTreeMap::new(),
});

thread_local! {
    /// Whether this thread holds the view book.
    static HOLDING: Cell<bool> = const { Cell::new(false) };
}

/// The view book, held.
#[derive(Debug)]
pub struct Held(MutexGuard<'static, Book>);

impl Deref for Held {
    type Target = Book;

    /// The book.
    fn deref(&self) -> &Book {
        &self.0
    }
}

impl DerefMut for Held {
    /// The book.
    fn deref_mut(&mut self) -> &mut Book {
        &mut self.0
    }
}

impl Drop for Held {
    /// Notes that this thread no longer holds the book.
    fn drop(&mut self) {
        HOLDING.set(false);
    }
}

/// Takes the view book, counting the wait.
pub fn hold() -> Held {
    let timing = costs::start();
    let guard = BOOK.lock().unwrap_or_else(PoisonError::into_inner);
    costs::waited(timing);
    HOLDING.set(true);
    Held(guard)
}

/// Whether this thread holds the view book.
pub fn holding() -> bool {
    HOLDING.get()
}

/// The reverse of the view book: each page shown by a view of at most
/// [`LONG_VIEW`] pages, to the addresses showing it, and longer views as
/// they are.
#[derive(Debug, Default)]
struct Shown {
    /// (section, page) to addresses.
    pages: HashMap<(u64, usize), Vec<usize>>,
    /// Longer views: address, bytes, section, first page.
    long: Vec<(usize, usize, u64, usize)>,
}

/// The shown index.
static SHOWN: LazyLock<RwLock<Shown>> = LazyLock::new(RwLock::default);

/// Notes the view of `len` bytes from `first` at `at` in the shown index.
fn note_shown(at: usize, len: usize, first: &Slice) {
    let pages = len / PAGE;
    let section = first.section.id();
    let mut shown = SHOWN.write().unwrap_or_else(PoisonError::into_inner);
    if pages > LONG_VIEW {
        shown.long.push((at, len, section, first.index));
        return;
    }
    for page in 0..pages {
        shown
            .pages
            .entry((section, first.index + page))
            .or_default()
            .push(at + page * PAGE);
    }
}

/// Forgets the view of `len` bytes from `first` at `at` in the shown index.
pub(crate) fn forget_shown(at: usize, len: usize, first: &Slice) {
    let pages = len / PAGE;
    let section = first.section.id();
    let mut shown = SHOWN.write().unwrap_or_else(PoisonError::into_inner);
    if pages > LONG_VIEW {
        shown.long.retain(|&(start, ..)| start != at);
        return;
    }
    for page in 0..pages {
        let key = (section, first.index + page);
        if let Some(addresses) = shown.pages.get_mut(&key) {
            addresses.retain(|&address| address != at + page * PAGE);
            if addresses.is_empty() {
                shown.pages.remove(&key);
            }
        }
    }
}

/// Every game address showing page `index` of section `section`.
pub fn addresses_of(section: u64, index: usize) -> Vec<usize> {
    let shown = SHOWN.read().unwrap_or_else(PoisonError::into_inner);
    let mut addresses = shown
        .pages
        .get(&(section, index))
        .cloned()
        .unwrap_or_default();
    addresses.extend(
        shown
            .long
            .iter()
            .filter(|&&(_, bytes, id, first)| {
                id == section && first <= index && index < first + bytes / PAGE
            })
            .map(|&(at, _, _, first)| at + (index - first) * PAGE),
    );
    addresses
}

/// What `address` shows now, from the book.
pub fn shown_at(book: &Book, address: usize) -> Option<Slice> {
    let (&start, view) = book.views.range(..=address).next_back()?;
    (address < start + view.len).then(|| view.part_at(address - start))
}

/// Commits `[at, at + len)` of a view; under the compatibility layer
/// sections are committed whole.
fn commit_range(at: usize, len: usize) -> bool {
    if layered() {
        return true;
    }
    let timing = costs::start();
    let committed = virt::commit(at, len);
    costs::commit(timing);
    committed
}

/// Commits what a view of `len` bytes from `first` at `at` shows, unless
/// lean mapping knows every page of it committed. Committed through one
/// view is committed for all.
fn commit_view_pages(first: &Slice, at: usize, len: usize) -> bool {
    let section = &first.section;
    let end = (first.index + len / PAGE).min(section.pages());
    if lean() && section.all_committed(first.index, end) {
        return true;
    }
    if !commit_range(at, len) {
        return false;
    }
    section.mark_committed(first.index, end);
    true
}

/// Splits `[at, at + len)` out of the placeholder holding it; harmless
/// when it already is the whole placeholder.
pub(crate) fn split(at: usize, len: usize) {
    let timing = costs::start();
    let _ = unsafe { vm::split_placeholder(at, len) };
    costs::split(timing);
}

/// Maps `len` bytes of `first`'s section from its page at `at`, into the
/// placeholder there; whether it landed.
fn map(first: &Slice, at: usize, len: usize) -> bool {
    let timing = costs::start();
    let mapped = vm::map_view(first.section.handle(), at, first.offset(), len).is_ok();
    costs::map(timing);
    mapped
}

/// Shows `len` bytes from `first` at `at`: straight into the placeholder
/// when it is known to be exactly the range (`own`), else after splitting
/// the range out; then commits what it shows. Quiet asks for no warning
/// when it does not land.
pub(crate) fn show(at: usize, len: usize, first: &Slice, own: bool, quiet: bool) -> bool {
    let landed = (own && map(first, at, len)) || {
        split(at, len);
        map(first, at, len)
    };
    if !landed {
        if !quiet {
            tracing::warn!(target: "xmem", at = format_args!("{at:#x}"), len, "a view did not land: not a placeholder?");
        }
        return false;
    }
    if !commit_view_pages(first, at, len) {
        let _ = unsafe { vm::unmap_view(at) };
        return false;
    }
    true
}

/// Maps the run of `len` bytes from `first` at `at` on the host and
/// records it. A hole of exactly the run's length is its own placeholder.
pub fn map_run(book: &mut Book, at: usize, len: usize, first: Slice, quiet: bool) -> bool {
    let own = book.holes.get(&at) == Some(&len);
    if own {
        book.holes.remove(&at);
    }
    if !show(at, len, &first, own && lean(), quiet) {
        return false;
    }
    record(book, at, len, first, false);
    true
}

/// Records a view now shown at `at`, on the host or in the books: holes
/// it covers are holes no more; it goes into the shown index, the GPU side
/// is told the range was remapped and is a view of its section, and it
/// goes into the book.
pub(crate) fn record(book: &mut Book, at: usize, len: usize, first: Slice, in_books: bool) {
    let covered: Vec<usize> = book
        .holes
        .range(at..at.saturating_add(len))
        .map(|(&start, _)| start)
        .collect();
    for start in covered {
        book.holes.remove(&start);
    }
    note_shown(at, len, &first);
    notices::remapped(at, len);
    notices::view_mapped(at, len, first.section.id(), first.offset());
    book.views.insert(
        at,
        View {
            len,
            first,
            book: in_books,
        },
    );
}

/// The start of every view overlapping `[base, end)`: the one starting at
/// or before `base` that reaches past it, and every one starting inside.
fn overlapping(book: &Book, base: usize, end: usize) -> Vec<usize> {
    let before = book
        .views
        .range(..=base)
        .next_back()
        .filter(|&(&start, view)| start + view.len > base)
        .map(|(&start, _)| start);
    let inside = book
        .views
        .range(base.saturating_add(1)..end)
        .map(|(&start, _)| start);
    before.into_iter().chain(inside).collect()
}

/// Unmaps `[base, base + len)`. Each view overlapping it goes, the GPU
/// side told first; a view wholly inside leaves a hole, and of a view
/// reaching outside, the parts outside are mapped again. A book view goes
/// with no call to Windows, the parts outside it kept in the books.
pub fn unmap_range(book: &mut Book, base: usize, len: usize) {
    if len == 0 {
        return;
    }
    let end = base.saturating_add(len);
    for start in overlapping(book, base, end) {
        let Some(view) = book.views.remove(&start) else {
            continue;
        };
        forget_shown(start, view.len, &view.first);
        let view_end = start + view.len;
        let inside = start >= base && view_end <= end;
        if !inside {
            notices::view_splitting(start, view.len);
        }
        notices::unmapping(start, view.len);
        if view.book {
            books::let_go(start);
            if inside {
                book.holes.insert(start, view.len);
            }
            if start < base {
                books::note(book, start, base - start, view.first.clone(), None);
            }
            if view_end > end {
                books::note(book, end, view_end - end, view.part_at(end - start), None);
            }
            continue;
        }
        let timing = costs::start();
        let unmapped = unsafe { vm::unmap_view(start) }.is_ok();
        costs::unmap(timing);
        if unmapped && inside {
            book.holes.insert(start, view.len);
        }
        if start < base {
            map_run(book, start, base - start, view.first.clone(), false);
        }
        if view_end > end {
            map_run(book, end, view_end - end, view.part_at(end - start), false);
        }
    }
}

/// Makes `[base, base + len)` one placeholder from the holes recorded
/// there: true at once for one hole of exactly the range; else the holes
/// from `base` on must cover it exactly, at least two of them, and Windows
/// must join them.
pub fn join_holes(book: &mut Book, base: usize, len: usize) -> bool {
    if book.holes.get(&base) == Some(&len) {
        return true;
    }
    let end = base.saturating_add(len);
    let mut parts = Vec::new();
    let mut reached = base;
    for (&start, &size) in book.holes.range(base..end) {
        if start != reached || size == 0 || start + size > end {
            return false;
        }
        parts.push(start);
        reached = start + size;
    }
    if reached != end || parts.len() < 2 {
        return false;
    }
    let timing = costs::start();
    let joined = unsafe { vm::coalesce_placeholders(base, len) }.is_ok();
    costs::split(timing);
    if joined {
        for part in parts {
            book.holes.remove(&part);
        }
        book.holes.insert(base, len);
    }
    joined
}

/// Forgets the holes recorded in `[start, end)`, which the game released:
/// the addresses may be another reservation's next. Nothing on a thread
/// holding the view book.
pub fn forget_holes(start: usize, end: usize) {
    if holding() {
        return;
    }
    let mut book = hold();
    let gone: Vec<usize> = book.holes.range(start..end).map(|(&at, _)| at).collect();
    for at in gone {
        book.holes.remove(&at);
    }
}

/// Whether a hole is recorded at any page of `[base, base + len)`.
pub fn any_hole(book: &Book, base: usize, len: usize) -> bool {
    book.holes
        .range(base..base.saturating_add(len))
        .next()
        .is_some()
}
