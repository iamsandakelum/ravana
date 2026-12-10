//! The view book: which section, and where in it, every view of the game's
//! memory shows; which 64 KiB pages the game shows at several addresses;
//! and Ravana's own view of each whole section, through which bytes go in
//! beside the guards. The platform tells the book of every section it
//! makes and every view it maps or takes away; guards, landings and the
//! game's stores beside guards ask it.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::BuildHasher;
use std::sync::{Arc, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};

use ravana_sys::section::{Section, View as OwnView};

use crate::quiet::{BLOCK, block_of};

/// Views of one page beyond which the page is left to each view alone:
/// what the game maps where it has nothing.
pub const MANY_VIEWS: usize = 64;

/// Addresses the own-page query returns at most.
pub const ALIASES: usize = 8;

/// One view of a section at a game address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct View {
    /// Bytes shown.
    bytes: usize,
    /// The section's id.
    section: u64,
    /// The byte offset in the section of the view's first byte.
    offset: u64,
}

/// One section the platform made.
#[derive(Debug)]
struct Kept {
    /// The section, kept so its own view can be mapped when first needed.
    section: Arc<Section>,
    /// Whether it was made committed.
    committed: bool,
    /// Its own view: none yet, mapped, or failed for good.
    own: Own,
}

/// Ravana's own view of a section.
#[derive(Debug)]
enum Own {
    /// Not asked for yet.
    None,
    /// Mapped.
    Mapped(OwnView),
    /// Mapping failed; never tried again.
    Failed,
}

/// The book itself.
#[derive(Debug)]
struct Book {
    /// Game address → the view starting there.
    views: BTreeMap<usize, View>,
    /// (section, 64 KiB offset) → every game address showing that page.
    pages: HashMap<(u64, u64), Vec<usize>>,
    /// Page entries with two addresses or more.
    multi: usize,
    /// Sections by id.
    sections: HashMap<u64, Kept>,
}

/// The one view book of the process.
static BOOK: RwLock<Option<Book>> = RwLock::new(None);

/// A shared hold of the book.
fn read() -> RwLockReadGuard<'static, Option<Book>> {
    BOOK.read().unwrap_or_else(PoisonError::into_inner)
}

/// The book to change.
fn write() -> RwLockWriteGuard<'static, Option<Book>> {
    BOOK.write().unwrap_or_else(PoisonError::into_inner)
}

/// The book inside a write hold, made when missing.
fn made(book: &mut Option<Book>) -> &mut Book {
    book.get_or_insert_with(|| Book {
        views: BTreeMap::new(),
        pages: HashMap::new(),
        multi: 0,
        sections: HashMap::new(),
    })
}

/// How views cover a range.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Coverage {
    /// No view holds the range's first byte.
    None,
    /// Views hold only part of it.
    Gaps,
    /// Views hold all of it, but not as one run of one section.
    Mixed,
    /// All of it shows one section, from this offset of the first byte on.
    Run {
        /// The section's id.
        section: u64,
        /// The offset of the range's first byte in it.
        offset: u64,
    },
}

/// Notes that the platform made section `id` of `section.size()` bytes,
/// committed or reserved; any earlier record under the id goes.
pub fn section_made(id: u64, section: Arc<Section>, committed: bool) {
    let mut hold = write();
    made(&mut hold).sections.insert(
        id,
        Kept {
            section,
            committed,
            own: Own::None,
        },
    );
}

/// Notes that section `id` is gone, its own view with it; its game views
/// went before.
pub fn section_gone(id: u64) {
    let mut hold = write();
    if let Some(book) = hold.as_mut() {
        book.sections.remove(&id);
    }
}

/// Notes the view at `at` of `bytes` bytes, showing section `section` from
/// `offset`.
pub(crate) fn note_view(at: usize, bytes: usize, section: u64, offset: u64) {
    let mut hold = write();
    let book = made(&mut hold);
    book.views.insert(
        at,
        View {
            bytes,
            section,
            offset,
        },
    );
    for page in 0..bytes.div_ceil(BLOCK) {
        let key = (section, offset + (page * BLOCK) as u64);
        let addresses = book.pages.entry(key).or_default();
        addresses.push(at + page * BLOCK);
        if addresses.len() == 2 {
            book.multi += 1;
        }
    }
}

/// Forgets every view touching `[at, at + len)`: the one holding `at` and
/// each starting inside the range, whole.
pub(crate) fn forget(at: usize, len: usize) {
    let mut hold = write();
    let Some(book) = hold.as_mut() else {
        return;
    };
    let end = at.saturating_add(len.max(1));
    let mut gone: Vec<usize> = book.views.range(at..end).map(|(&start, _)| start).collect();
    if let Some((&start, view)) = book.views.range(..at).next_back()
        && start + view.bytes > at
    {
        gone.push(start);
    }
    for start in gone {
        let Some(view) = book.views.remove(&start) else {
            continue;
        };
        for page in 0..view.bytes.div_ceil(BLOCK) {
            let key = (view.section, view.offset + (page * BLOCK) as u64);
            let address = start + page * BLOCK;
            let Some(addresses) = book.pages.get_mut(&key) else {
                continue;
            };
            let before = addresses.len();
            addresses.retain(|&shown| shown != address);
            if before >= 2 && addresses.len() < 2 {
                book.multi -= 1;
            }
            if addresses.is_empty() {
                book.pages.remove(&key);
            }
        }
    }
}

/// The view holding `at`, with its start.
fn view_at(book: &Book, at: usize) -> Option<(usize, View)> {
    let (&start, &view) = book.views.range(..=at).next_back()?;
    (at < start + view.bytes).then_some((start, view))
}

/// How views cover `[at, at + len)`.
pub fn coverage(at: usize, len: usize) -> Coverage {
    let hold = read();
    hold.as_ref()
        .map_or(Coverage::None, |book| coverage_in(book, at, len))
}

/// [`coverage`] within a hold of the book.
fn coverage_in(book: &Book, at: usize, len: usize) -> Coverage {
    let Some((start, first)) = view_at(book, at) else {
        return Coverage::None;
    };
    let end = at.saturating_add(len);
    let offset = first.offset + (at - start) as u64;
    let mut one_run = true;
    let mut reached = start + first.bytes;
    let mut last = (first.section, first.offset + first.bytes as u64);
    while reached < end {
        let Some(&next) = book.views.get(&reached) else {
            return Coverage::Gaps;
        };
        one_run &= next.section == last.0 && next.offset == last.1;
        last = (next.section, next.offset + next.bytes as u64);
        reached += next.bytes;
    }
    if one_run {
        Coverage::Run {
            section: first.section,
            offset,
        }
    } else {
        Coverage::Mixed
    }
}

/// Ravana's own address of `[at, at + len)`, when the range shows one run
/// of one section: the section's own view is mapped the first time it is
/// needed and kept until the section goes.
pub fn own_address(at: usize, len: usize) -> Option<usize> {
    {
        let hold = read();
        let book = hold.as_ref()?;
        let Coverage::Run { section, offset } = coverage_in(book, at, len) else {
            return None;
        };
        match &book.sections.get(&section)?.own {
            Own::Mapped(view) => return own_at(view, offset),
            Own::Failed => return None,
            Own::None => {}
        }
    }
    let mut hold = write();
    let book = hold.as_mut()?;
    let Coverage::Run { section, offset } = coverage_in(book, at, len) else {
        return None;
    };
    let kept = book.sections.get_mut(&section)?;
    if matches!(kept.own, Own::None) {
        kept.own = match kept.section.map() {
            Ok(view) => Own::Mapped(view),
            Err(error) => {
                tracing::warn!(%error, section, "no own view of a section");
                Own::Failed
            }
        };
    }
    match &kept.own {
        Own::Mapped(view) => own_at(view, offset),
        _ => None,
    }
}

/// The address of byte `offset` of an own view.
fn own_at(view: &OwnView, offset: u64) -> Option<usize> {
    let offset = usize::try_from(offset).ok()?;
    (offset < view.size()).then(|| view.as_ptr().addr() + offset)
}

/// Ravana's own address of the 64 KiB game page at `page_address`, and up
/// to [`ALIASES`] game addresses showing that page (the rest zero); none
/// when the page is in no view or shown at more addresses.
pub fn own_page(page_address: usize) -> Option<(usize, [usize; ALIASES])> {
    let own = own_address(page_address, BLOCK)?;
    let hold = read();
    let book = hold.as_ref()?;
    let (start, view) = view_at(book, page_address)?;
    let key = (view.section, view.offset + (page_address - start) as u64);
    let addresses = book.pages.get(&key)?;
    if addresses.len() > ALIASES {
        return None;
    }
    let mut out = [0; ALIASES];
    for (slot, &address) in out.iter_mut().zip(addresses) {
        *slot = address;
    }
    Some((own, out))
}

/// Whether the game shows any page at several addresses.
pub(crate) fn any_shared() -> bool {
    read().as_ref().is_some_and(|book| book.multi > 0)
}

/// The blocks of `[first, last)` the game shows elsewhere too, at most
/// [`MANY_VIEWS`] times, each with the blocks of its other views.
pub(crate) fn shown_elsewhere(first: u64, last: u64, out: &mut Vec<(u64, Vec<u64>)>) {
    let hold = read();
    let Some(book) = hold.as_ref() else {
        return;
    };
    if book.multi == 0 {
        return;
    }
    for block in first..last {
        let address = crate::quiet::address_of(block);
        let Some(addresses) = page_views(book, address) else {
            continue;
        };
        if (2..=MANY_VIEWS).contains(&addresses.len()) {
            let others = addresses
                .iter()
                .filter(|&&shown| shown != address)
                .map(|&shown| block_of(shown))
                .collect();
            out.push((block, others));
        }
    }
}

/// Every address showing the page at `address`, `address` itself
/// included, when it is in a view at a page boundary of the view.
fn page_views(book: &Book, address: usize) -> Option<&Vec<usize>> {
    let (start, view) = view_at(book, address)?;
    let within = address - start;
    if !within.is_multiple_of(BLOCK) {
        return None;
    }
    book.pages.get(&(view.section, view.offset + within as u64))
}

/// The blocks of every other address showing block `block`'s page, when
/// it is shown at most [`MANY_VIEWS`] times; empty otherwise.
pub(crate) fn other_views(block: u64) -> Vec<u64> {
    let hold = read();
    let address = crate::quiet::address_of(block);
    hold.as_ref()
        .and_then(|book| page_views(book, address))
        .filter(|addresses| addresses.len() <= MANY_VIEWS)
        .map_or_else(Vec::new, |addresses| {
            addresses
                .iter()
                .filter(|&&shown| shown != address)
                .map(|&shown| block_of(shown))
                .collect()
        })
}

/// The game blocks showing bytes `[offset, offset + len)` of section
/// `section`, for pages with at most [`MANY_VIEWS`] views, as sorted,
/// joined runs `[first, last)`.
pub(crate) fn views_of(section: u64, offset: u64, len: u64) -> Vec<(u64, u64)> {
    let hold = read();
    let Some(book) = hold.as_ref() else {
        return Vec::new();
    };
    let first_page = offset / BLOCK as u64;
    let last_page = (offset + len).div_ceil(BLOCK as u64);
    let mut blocks: Vec<u64> = (first_page..last_page)
        .filter_map(|page| book.pages.get(&(section, page * BLOCK as u64)))
        .filter(|addresses| addresses.len() <= MANY_VIEWS)
        .flatten()
        .map(|&address| block_of(address))
        .collect();
    blocks.sort_unstable();
    blocks.dedup();
    let mut runs: Vec<(u64, u64)> = Vec::new();
    for block in blocks {
        match runs.last_mut() {
            Some(run) if run.1 == block => run.1 += 1,
            _ => runs.push((block, block + 1)),
        }
    }
    runs
}

/// The bytes of `[at, at + len)` that views show; Ravana's own record.
pub fn bytes_shown(at: usize, len: usize) -> usize {
    let mut runs = Vec::new();
    runs_shown(at, len, &mut runs);
    runs.iter().map(|&(start, end)| end - start).sum()
}

/// The runs `[start, end)` of `[at, at + len)` that views show, in order,
/// adjacent ones joined.
pub fn runs_shown(at: usize, len: usize, out: &mut Vec<(usize, usize)>) {
    let hold = read();
    let Some(book) = hold.as_ref() else {
        return;
    };
    let end = at.saturating_add(len);
    let first = view_at(book, at).map_or(at, |(start, _)| start);
    for (&start, view) in book.views.range(first..end) {
        let from = start.max(at);
        let to = (start + view.bytes).min(end);
        if from >= to {
            continue;
        }
        match out.last_mut() {
            Some(run) if run.1 == from => run.1 = to,
            _ => out.push((from, to)),
        }
    }
}

/// Adds to `pages` each 64 KiB page of a section that `[at, at + len)`
/// shows, as the section and the page's offset in it, so pages the game
/// shows at several addresses count once; the bytes of the range's pages
/// no view shows.
pub fn pages_shown<S: BuildHasher>(
    at: usize,
    len: usize,
    pages: &mut HashSet<(u64, u64), S>,
) -> usize {
    let hold = read();
    let first = at - at % BLOCK;
    let end = at.saturating_add(len);
    let mut unshown = 0;
    let mut page = first;
    while page < end {
        match hold.as_ref().and_then(|book| view_at(book, page)) {
            Some((start, view)) => {
                pages.insert((view.section, view.offset + (page - start) as u64));
            }
            None => unshown += BLOCK,
        }
        page += BLOCK;
    }
    unshown
}

/// Adds to `out` the section bytes `[at, at + len)` shows, a run for each
/// 64 KiB page it touches that a view shows: the section, and the offsets
/// in it of the run's first byte and of the byte past its last; the bytes
/// of the range no view shows.
pub fn sections_shown(at: usize, len: usize, out: &mut Vec<(u64, u64, u64)>) -> usize {
    let hold = read();
    let end = at.saturating_add(len);
    let mut unshown = 0;
    let mut from = at;
    while from < end {
        let next = (from - from % BLOCK).saturating_add(BLOCK).min(end);
        match hold.as_ref().and_then(|book| view_at(book, from)) {
            Some((start, view)) => {
                let offset = view.offset + (from - start) as u64;
                out.push((view.section, offset, offset + (next - from) as u64));
            }
            None => unshown += next - from,
        }
        from = next;
    }
    unshown
}

/// Whether section `id` was made committed; `None` when unknown.
pub fn committed(id: u64) -> Option<bool> {
    read()
        .as_ref()
        .and_then(|book| book.sections.get(&id))
        .map(|kept| kept.committed)
}

#[cfg(test)]
mod tests;
