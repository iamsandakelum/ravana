//! Views kept in the books. Every host view costs a map and an unmap, each
//! waiting for a kernel lock the guards' protection changes take too: in
//! one run the game's 360,000 mapping calls took 23.8 s and its 3,300
//! page-mapping copies 33.7 s, one copy 467 ms of a 608 ms frame. A book
//! view is a view only in the books, over a placeholder of exactly its
//! range: it costs one split the first time its addresses are used and no
//! call after. DirectStorage writes its pages through the section window,
//! copies read it from the view book, and the GPU side reads its bytes
//! from the pages and guards it in its books; the game's processor, and
//! anything else that touches it, makes it real first: a fault, the
//! kernel's writes, and the game's calls that ask about memory.
//!
//! `RAVANA_SOFT_VIEWS` keeps the page-mapping copies in the books by
//! default (`copies`), the game's own mapping calls too with `1`, those
//! alone with `pool`, and none with anything else; `RAVANA_LAZY_VIEWS=1`,
//! the older scheme, keeps only the game's own mapping calls, made real
//! by the fault handler alone.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{OnceLock, PoisonError, RwLock};
use std::time::Duration;

use ravana_core::switches::{Flag, Rule, Text};
use ravana_watch::hooks::{self, BookHooks};
use ravana_watch::notices;

use super::PAGE;
use super::pages::Slice;
use super::views::{self, Book};
use crate::process::record;

/// `RAVANA_SOFT_VIEWS`: which views go to the books.
static SOFT_VIEWS: Text = Text::new("RAVANA_SOFT_VIEWS");

/// `RAVANA_LAZY_VIEWS`: `1` keeps the game's own mapping calls in the
/// books, the older scheme.
static LAZY_VIEWS: Flag = Flag::new("RAVANA_LAZY_VIEWS", Rule::OnlyIfOne);

/// Book views are counted per piece of this many bytes.
const PIECE: usize = 256 << 20;

/// Pieces counted: those of the first 2^40 bytes.
const PIECES: usize = 4096;

/// Past this, every range may hold book views.
const COUNTED: usize = PIECE * PIECES;

/// From this many pieces on, a range may hold book views.
const WIDE: usize = 16;

/// `MEM_RESERVE` as a region's state.
const RESERVED: u32 = 0x2000;

/// Which views go to the books.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Kinds {
    /// The game's own mapping calls.
    pub pool: bool,
    /// The GPU's page-mapping copies.
    pub copies: bool,
}

impl Kinds {
    /// Whether any kind is kept.
    pub fn any(self) -> bool {
        self.pool || self.copies
    }
}

/// The kinds `RAVANA_SOFT_VIEWS`'s text keeps: unset, the copies, as the
/// launcher always set it; `1` both; `pool` or `copies` the one; anything
/// else none.
pub fn kinds_of(text: Option<&str>) -> Kinds {
    match text.map(str::trim) {
        None | Some("copies") => Kinds {
            pool: false,
            copies: true,
        },
        Some("1") => Kinds {
            pool: true,
            copies: true,
        },
        Some("pool") => Kinds {
            pool: true,
            copies: false,
        },
        Some(_) => Kinds::default(),
    }
}

/// The kinds kept, read once; the first read installs the hooks when any
/// are.
pub fn kinds() -> Kinds {
    static KINDS: OnceLock<Kinds> = OnceLock::new();
    *KINDS.get_or_init(|| {
        let kinds = kinds_of(SOFT_VIEWS.get());
        if kinds.any() {
            install();
            tracing::info!(target: "xmem", pool = kinds.pool, copies = kinds.copies, "views kept in the books");
        }
        kinds
    })
}

/// Whether the game's own mapping calls keep their views in the books:
/// the older lazy scheme, or the pool kind.
pub fn pool_in_books() -> bool {
    lazy() || kinds().pool
}

/// Whether page-mapping copies keep their views in the books.
pub fn copies_in_books() -> bool {
    kinds().copies
}

/// Whether the older lazy scheme is on; the first read installs its hook.
pub fn lazy() -> bool {
    static LAZY: OnceLock<bool> = OnceLock::new();
    *LAZY.get_or_init(|| {
        let on = LAZY_VIEWS.on();
        if on {
            hooks::install_lazy(hook_make_real);
        }
        on
    })
}

/// Installs the write watch's hooks for book views and starts the
/// 10-second line, once.
pub(crate) fn install() {
    static INSTALLED: OnceLock<()> = OnceLock::new();
    INSTALLED.get_or_init(|| {
        hooks::install_books(BookHooks {
            make_real: hook_make_real,
            make_real_for_fault: hook_fault,
            read: hook_read,
            runs,
        });
        let _ = std::thread::Builder::new()
            .name(String::from("ravana-soft-views"))
            .spawn(|| {
                loop {
                    std::thread::sleep(Duration::from_secs(10));
                    if let Some(line) = line() {
                        tracing::info!(target: "xmem", "{line}");
                    }
                }
            });
    });
}

/// Who noted a book view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Owner {
    /// The game's own mapping call.
    Pool,
    /// A page-mapping copy.
    Copy,
}

/// What made a book view real.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Touch {
    /// A fault of the code at this address.
    Fault(usize),
    /// The GPU side asked.
    Asked,
    /// One of the game's calls about memory.
    TitleCall,
}

/// A view kept in the books: its length and first slice.
#[derive(Debug, Clone)]
struct Kept {
    /// Its length in bytes.
    len: usize,
    /// The slice at its start.
    first: Slice,
}

/// The book views by start; written only with the view book held.
static KEPT: RwLock<BTreeMap<usize, Kept>> = RwLock::new(BTreeMap::new());

/// Book views now.
static COUNT: AtomicUsize = AtomicUsize::new(0);

/// Book views touching each piece of the first 2^40 bytes.
static PIECE_COUNTS: [AtomicU32; PIECES] = [const { AtomicU32::new(0) }; PIECES];

/// What was done with book views since the last line.
#[derive(Debug)]
struct Counters {
    /// Noted by the game's mapping calls.
    noted_pool: AtomicU64,
    /// Noted by page-mapping copies.
    noted_copies: AtomicU64,
    /// Let go with no map and no unmap.
    let_go: AtomicU64,
    /// Made real by a fault of the game's code.
    title_faults: AtomicU64,
    /// Made real by a fault of other code.
    other_faults: AtomicU64,
    /// Made real when the GPU side asked.
    asked: AtomicU64,
    /// Made real by one of the game's calls.
    title_calls: AtomicU64,
    /// GPU reads served from the pages.
    reads: AtomicU64,
    /// Their bytes.
    read_bytes: AtomicU64,
    /// The address and code of the last fault of the game's code.
    last_title: (AtomicUsize, AtomicUsize),
    /// The address and code of the last fault of other code.
    last_other: (AtomicUsize, AtomicUsize),
}

/// The counters.
static COUNTERS: Counters = Counters {
    noted_pool: AtomicU64::new(0),
    noted_copies: AtomicU64::new(0),
    let_go: AtomicU64::new(0),
    title_faults: AtomicU64::new(0),
    other_faults: AtomicU64::new(0),
    asked: AtomicU64::new(0),
    title_calls: AtomicU64::new(0),
    reads: AtomicU64::new(0),
    read_bytes: AtomicU64::new(0),
    last_title: (AtomicUsize::new(0), AtomicUsize::new(0)),
    last_other: (AtomicUsize::new(0), AtomicUsize::new(0)),
};

/// What was done with book views, counted since the process began.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Totals {
    /// Noted by an owner.
    pub noted: u64,
    /// Noted by the game's mapping calls.
    pub noted_pool: u64,
    /// Noted by page-mapping copies.
    pub noted_copies: u64,
    /// Let go untouched.
    pub let_go: u64,
    /// Made real.
    pub made_real: u64,
    /// Made real by a fault of other code than the game's.
    pub other_faults: u64,
    /// GPU reads served.
    pub reads: u64,
}

/// The process's running totals, which the line's counts never reset.
static TOTALS: [AtomicU64; 7] = [const { AtomicU64::new(0) }; 7];

/// Adds one to `counter` and to running total `total`.
fn count(counter: &AtomicU64, total: usize) {
    counter.fetch_add(1, Ordering::Relaxed);
    TOTALS[total].fetch_add(1, Ordering::Relaxed);
}

/// The running totals.
pub fn totals() -> Totals {
    let total = |index: usize| TOTALS[index].load(Ordering::Relaxed);
    Totals {
        noted: total(0) + total(1),
        noted_pool: total(0),
        noted_copies: total(1),
        let_go: total(2),
        made_real: total(3) + total(4),
        other_faults: total(4),
        reads: total(5),
    }
}

/// The pieces `[at, at + len)` touches, within the counted ones.
fn pieces(at: usize, len: usize) -> std::ops::Range<usize> {
    let end = at.saturating_add(len.max(1)).min(COUNTED);
    if at >= COUNTED {
        return 0..0;
    }
    at / PIECE..end.div_ceil(PIECE)
}

/// Adds `delta` to the piece counters of `[at, at + len)`.
fn count_pieces(at: usize, len: usize, add: bool) {
    for piece in pieces(at, len) {
        if add {
            PIECE_COUNTS[piece].fetch_add(1, Ordering::AcqRel);
        } else {
            PIECE_COUNTS[piece].fetch_sub(1, Ordering::AcqRel);
        }
    }
}

/// Whether a book view may touch `[at, at + len)`: never without book
/// views; always for 16 pieces or more or past the counted bytes; else
/// when a piece the range touches counts one. The game's heaps, which the
/// GPU side reads far more often than its views, cost no lock this way.
pub fn may_touch(at: usize, len: usize) -> bool {
    if COUNT.load(Ordering::Acquire) == 0 {
        return false;
    }
    let end = at.saturating_add(len.max(1));
    if end > COUNTED {
        return true;
    }
    let span = pieces(at, len);
    span.len() >= WIDE
        || span
            .into_iter()
            .any(|piece| PIECE_COUNTS[piece].load(Ordering::Acquire) != 0)
}

/// Book views now.
pub fn count_now() -> usize {
    COUNT.load(Ordering::Acquire)
}

/// Keeps the book view `[at, at + len)` from `first`, replacing one there.
fn keep(at: usize, len: usize, first: Slice) {
    let mut kept = KEPT.write().unwrap_or_else(PoisonError::into_inner);
    if let Some(old) = kept.insert(at, Kept { len, first }) {
        count_pieces(at, old.len, false);
    } else {
        COUNT.fetch_add(1, Ordering::AcqRel);
    }
    count_pieces(at, len, true);
}

/// Stops keeping the book view at `at`; whether there was one.
fn unkeep(at: usize) -> bool {
    let mut kept = KEPT.write().unwrap_or_else(PoisonError::into_inner);
    let Some(old) = kept.remove(&at) else {
        return false;
    };
    count_pieces(at, old.len, false);
    COUNT.fetch_sub(1, Ordering::AcqRel);
    true
}

/// The book view at `at` was let go with its range unmapped: no map, no
/// unmap.
pub(crate) fn let_go(at: usize) {
    if unkeep(at) {
        count(&COUNTERS.let_go, 2);
    }
}

/// Whether `[at, at + len)` is now exactly one placeholder of its own.
fn own_placeholder(at: usize, len: usize) -> bool {
    ravana_sys::vm::query(at).is_ok_and(|region| {
        region.state == RESERVED
            && region.allocation_base == at
            && region.base == at
            && region.size == len
    })
}

/// Notes `[at, at + len)` from `first` as a book view, with its owner when
/// it is new. Where the section window cannot hold the run, or the range
/// will not be a placeholder of its own, the view is mapped for real
/// instead. False when that fails.
pub fn note(book: &mut Book, at: usize, len: usize, first: Slice, owner: Option<Owner>) -> bool {
    if first.section.window(first.index, len / PAGE).is_none() {
        return views::map_run(book, at, len, first, false);
    }
    if book.holes.get(&at) == Some(&len) {
        book.holes.remove(&at);
    } else {
        views::split(at, len);
        if !own_placeholder(at, len) {
            return views::map_run(book, at, len, first, false);
        }
    }
    keep(at, len, first.clone());
    views::record(book, at, len, first, true);
    match owner {
        Some(Owner::Pool) => count(&COUNTERS.noted_pool, 0),
        Some(Owner::Copy) => count(&COUNTERS.noted_copies, 1),
        None => {}
    }
    true
}

/// The starts of the book views overlapping `[at, at + len)`.
fn overlapping(at: usize, len: usize) -> Vec<usize> {
    let end = at.saturating_add(len.max(1));
    let kept = KEPT.read().unwrap_or_else(PoisonError::into_inner);
    let before = kept
        .range(..=at)
        .next_back()
        .filter(|&(&start, view)| start + view.len > at)
        .map(|(&start, _)| start);
    let inside = kept
        .range(at.saturating_add(1)..end)
        .map(|(&start, _)| start);
    before.into_iter().chain(inside).collect()
}

/// The main image's start and end, once its base is known.
fn title_image() -> Option<(usize, usize)> {
    static IMAGE: OnceLock<(usize, usize)> = OnceLock::new();
    if let Some(&image) = IMAGE.get() {
        return Some(image);
    }
    let base = record::main_image();
    if base == 0 {
        return None;
    }
    let mut header = [0_u8; 4];
    if ravana_sys::vm::read_own(base + 0x3C, &mut header) != 4 {
        return None;
    }
    let pe = base + usize::try_from(u32::from_le_bytes(header)).ok()?;
    if ravana_sys::vm::read_own(pe + 0x50, &mut header) != 4 {
        return None;
    }
    let size = usize::try_from(u32::from_le_bytes(header)).ok()?;
    Some(*IMAGE.get_or_init(|| (base, base + size)))
}

/// Counts a book view made real by `touch` at `at`.
fn count_touch(touch: Touch, at: usize) {
    match touch {
        Touch::Fault(code) => {
            let in_title = title_image().is_some_and(|(start, end)| (start..end).contains(&code));
            let (counter, last, total) = if in_title {
                (&COUNTERS.title_faults, &COUNTERS.last_title, 3)
            } else {
                (&COUNTERS.other_faults, &COUNTERS.last_other, 4)
            };
            count(counter, total);
            last.0.store(at, Ordering::Relaxed);
            last.1.store(code, Ordering::Relaxed);
        }
        Touch::Asked => count(&COUNTERS.asked, 3),
        Touch::TitleCall => count(&COUNTERS.title_calls, 3),
    }
}

/// Makes the book views in `[at, at + len)` real, as `touch` asks: each
/// shown on the host in its own placeholder, with only the view book held,
/// never the mapping lock, as the bytes do not change. True when there
/// was one and all were made; false on a thread holding the view book,
/// which no mapping call of ours touching game memory does.
pub fn make_real(at: usize, len: usize, touch: Touch) -> bool {
    if !may_touch(at, len) || overlapping(at, len).is_empty() || views::holding() {
        return false;
    }
    let mut book = views::hold();
    let listed = overlapping(at, len);
    if listed.is_empty() {
        return false;
    }
    let mut all = true;
    for start in listed {
        let Some(view) = book.views.get(&start).filter(|view| view.book).cloned() else {
            unkeep(start);
            all = false;
            continue;
        };
        if !views::show(start, view.len, &view.first, true, false) {
            all = false;
            continue;
        }
        unkeep(start);
        if let Some(shown) = book.views.get_mut(&start) {
            shown.book = false;
        }
        notices::made_real(start, view.len);
        count_touch(touch, at);
    }
    all
}

/// The write watch's hook: make real what its caller touches.
fn hook_make_real(at: usize, len: usize) -> bool {
    make_real(at, len, Touch::Asked)
}

/// The fault handler's hook: make real the book view a fault of the code
/// at `code` touched; whether the access may run again.
fn hook_fault(at: usize, code: usize) -> bool {
    make_real(at, 1, Touch::Fault(code))
}

/// A GPU read of `out.len()` bytes at `at` from a book view's pages:
/// whether it was served, and the bytes it covered or, unserved, the bytes
/// the caller reads otherwise: those before the next book view, or the
/// part a view it could not read covers, made real for the next time.
pub fn read(at: usize, out: &mut [u8]) -> (bool, usize) {
    let len = out.len();
    if len == 0 || !may_touch(at, len) {
        return (false, len);
    }
    let found = {
        let kept = KEPT.read().unwrap_or_else(PoisonError::into_inner);
        match kept.range(..=at).next_back() {
            Some((&start, view)) if at < start + view.len => Ok((start, view.clone())),
            _ => Err(kept
                .range(at.saturating_add(1)..)
                .next()
                .map_or(len, |(&start, _)| start - at)),
        }
    };
    let (start, view) = match found {
        Ok(found) => found,
        Err(gap) => return (false, gap.min(len)),
    };
    let covered = (start + view.len - at).min(len);
    let offset = at - start;
    let first_page = offset / PAGE;
    let pages = (offset + covered).div_ceil(PAGE) - first_page;
    let Some(window) = view
        .first
        .section
        .window(view.first.index + first_page, pages)
    else {
        make_real(at, covered, Touch::Asked);
        return (false, covered);
    };
    let source: *const u8 = std::ptr::with_exposed_provenance(window + offset - first_page * PAGE);
    unsafe { source.copy_to_nonoverlapping(out.as_mut_ptr(), covered) };
    count(&COUNTERS.reads, 5);
    COUNTERS.read_bytes.fetch_add(
        u64::try_from(covered).unwrap_or(u64::MAX),
        Ordering::Relaxed,
    );
    (true, covered)
}

/// The write watch's read hook: the bytes served, 0 when none were.
fn hook_read(at: usize, out: &mut [u8]) -> usize {
    match read(at, out) {
        (true, covered) => covered,
        (false, _) => 0,
    }
}

/// Appends the parts of `[at, at + len)` book views cover, in address
/// order with touching parts joined, as `(start, end)`.
pub fn runs(at: usize, len: usize, out: &mut Vec<(usize, usize)>) {
    if len == 0 || !may_touch(at, len) {
        return;
    }
    let end = at.saturating_add(len);
    let kept = KEPT.read().unwrap_or_else(PoisonError::into_inner);
    let before = kept
        .range(..=at)
        .next_back()
        .filter(|&(&start, view)| start + view.len > at);
    let inside = kept.range(at.saturating_add(1)..end);
    let first = out.len();
    for (&start, view) in before.into_iter().chain(inside) {
        let part = (start.max(at), (start + view.len).min(end));
        let joins = out.len() > first && out.last().is_some_and(|last| last.1 == part.0);
        match out.last_mut() {
            Some(last) if joins => last.1 = part.1,
            _ => out.push(part),
        }
    }
}

/// The 10-second line: what was done with book views since the last one,
/// and how many there are; `None` when there is nothing to say.
pub fn line() -> Option<String> {
    let take = |counter: &AtomicU64| counter.swap(0, Ordering::Relaxed);
    let c = &COUNTERS;
    let (pool, copies, let_go) = (take(&c.noted_pool), take(&c.noted_copies), take(&c.let_go));
    let (title, other) = (take(&c.title_faults), take(&c.other_faults));
    let (asked, calls) = (take(&c.asked), take(&c.title_calls));
    let (reads, bytes) = (take(&c.reads), take(&c.read_bytes));
    let (guarded, further) = ravana_watch::guards::book_counts();
    let now = count_now();
    let counts = [
        pool, copies, let_go, title, other, asked, calls, reads, guarded, further,
    ];
    if now == 0 && counts.iter().all(|&count| count == 0) {
        return None;
    }
    let base = title_image().map_or(0, |(start, _)| start);
    let at = |pair: &(AtomicUsize, AtomicUsize)| {
        (
            pair.0.load(Ordering::Relaxed),
            pair.1.load(Ordering::Relaxed),
        )
    };
    let (title_at, title_code) = at(&c.last_title);
    let (other_at, other_code) = at(&c.last_other);
    Some(format!(
        "book views: {} noted with no view of the host's ({pool} by the game's mapping calls, {copies} by page-mapping copies), {let_go} let go untouched, {} made real ({title} by a fault of the game's code (the last at {title_at:#x} by title+{:#x}), {other} by a fault of other code (the last at {other_at:#x} by {other_code:#x}), {asked} asked by the GPU side, {calls} by a game call), {reads} reads served ({}.{} MB), {guarded} blocks guarded in the books and {further} further views of guarded pages; {now} book views now",
        pool + copies,
        title + other + asked + calls,
        title_code.saturating_sub(base),
        bytes / 1_000_000,
        bytes / 100_000 % 10,
    ))
}
