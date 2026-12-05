//! Guards on view memory. The kernel cannot watch writes to views of
//! sections, so the game's view memory is made read-only per 64 KiB block
//! and its first write after a copy took a block faults into the handler,
//! which notes the block written and gives write access back. The guard
//! book says which blocks are read-only by us, clean (not written since a
//! copy took them), absent (not committed, copied as zeros), held (absent
//! inside a placeholder, which only a mapping can fill), foreign (other
//! memory than views: never guarded), written by the kernel or changing
//! mapping just now, guarded together with the other views of their page,
//! and recently opened. One lock guards the book; every taker first
//! settles faults that opened blocks without it.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::hash::BuildHasherDefault;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use crate::log::{LOG, PageHasher, WHOLE};
use crate::quiet::{
    ALIAS_WRITTEN, BESIDE, BLOCK, OPENED, OPENING, QUIET, READ_ONLY, SHARED, address_of, block_of,
};
use crate::{hooks, mapping, os, settings, views};

/// Blocks of one piece of a block set (4 GiB).
const PIECE_BLOCKS: u64 = 65_536;

/// Words of one piece of a block set.
const PIECE_WORDS: usize = 1_024;

/// Entries of the recently-opened map before it is trimmed.
const OPENED_MAX: usize = 8_192;

/// The longest any opening is remembered when the map is trimmed.
const OPENED_KEEP: Duration = Duration::from_millis(50);

/// Slots of beside counters, shared by blocks of equal number modulo it.
const BESIDE_SLOTS: usize = 8_192;

/// Units a block may take beside its guard before it must be opened.
pub(crate) const BESIDE_SHARE: u32 = 32;

/// `VirtualQuery`'s state of committed memory.
const MEM_COMMIT: u32 = 0x1000;

/// `VirtualQuery`'s kind of memory of sections and mapped files.
const MEM_MAPPED: u32 = 0x4_0000;

/// A set of blocks: bits in 4 GiB pieces, each with its count.
#[derive(Debug, Default)]
pub(crate) struct BlockSet {
    /// Piece number → its bits and how many are set.
    pieces: BTreeMap<u64, (Box<[u64; PIECE_WORDS]>, u32)>,
}

impl BlockSet {
    /// An empty set.
    pub(crate) const fn new() -> Self {
        Self {
            pieces: BTreeMap::new(),
        }
    }

    /// Whether `block` is in the set.
    pub(crate) fn contains(&self, block: u64) -> bool {
        self.pieces
            .get(&(block / PIECE_BLOCKS))
            .is_some_and(|(bits, _)| {
                let index = usize::try_from(block % PIECE_BLOCKS).unwrap_or(0);
                bits[index / 64] & (1 << (index % 64)) != 0
            })
    }

    /// Adds `block`; whether it was new.
    pub(crate) fn insert(&mut self, block: u64) -> bool {
        let (bits, count) = self
            .pieces
            .entry(block / PIECE_BLOCKS)
            .or_insert_with(|| (Box::new([0; PIECE_WORDS]), 0));
        let index = usize::try_from(block % PIECE_BLOCKS).unwrap_or(0);
        let mask = 1 << (index % 64);
        let new = bits[index / 64] & mask == 0;
        if new {
            bits[index / 64] |= mask;
            *count += 1;
        }
        new
    }

    /// Takes `block` out; whether it was in.
    pub(crate) fn remove(&mut self, block: u64) -> bool {
        let piece = block / PIECE_BLOCKS;
        let Some((bits, count)) = self.pieces.get_mut(&piece) else {
            return false;
        };
        let index = usize::try_from(block % PIECE_BLOCKS).unwrap_or(0);
        let mask = 1 << (index % 64);
        let was = bits[index / 64] & mask != 0;
        if was {
            bits[index / 64] &= !mask;
            *count -= 1;
            if *count == 0 {
                self.pieces.remove(&piece);
            }
        }
        was
    }

    /// Adds blocks `[first, last)`, a word at a time.
    pub(crate) fn insert_range(&mut self, first: u64, last: u64) {
        for (piece, low, high) in pieces_of(first, last) {
            let (bits, count) = self
                .pieces
                .entry(piece)
                .or_insert_with(|| (Box::new([0; PIECE_WORDS]), 0));
            for word in low / 64..high.div_ceil(64) {
                let mask = word_mask(word, low, high);
                let slot = &mut bits[word_index(word)];
                *count += (mask & !*slot).count_ones();
                *slot |= mask;
            }
        }
    }

    /// Takes blocks `[first, last)` out, a word at a time, pieces left
    /// empty let go.
    pub(crate) fn remove_range(&mut self, first: u64, last: u64) {
        if first >= last {
            return;
        }
        let mut emptied = Vec::new();
        for (&piece, (bits, count)) in self
            .pieces
            .range_mut(first / PIECE_BLOCKS..=(last - 1) / PIECE_BLOCKS)
        {
            let (low, high) = offsets_in(piece, first, last);
            for word in low / 64..high.div_ceil(64) {
                let slot = &mut bits[word_index(word)];
                let gone = *slot & word_mask(word, low, high);
                *count -= gone.count_ones();
                *slot &= !gone;
            }
            if *count == 0 {
                emptied.push(piece);
            }
        }
        for piece in emptied {
            self.pieces.remove(&piece);
        }
    }

    /// Whether every block of `[first, last)` is in the set, a word at a
    /// time; true for an empty range.
    pub(crate) fn contains_all(&self, first: u64, last: u64) -> bool {
        pieces_of(first, last).all(|(piece, low, high)| {
            self.pieces.get(&piece).is_some_and(|(bits, _)| {
                (low / 64..high.div_ceil(64)).all(|word| {
                    let mask = word_mask(word, low, high);
                    bits[word_index(word)] & mask == mask
                })
            })
        })
    }

    /// The blocks of the set in `[first, last)`, in order: only the words
    /// over the range are read, and only their set bits visited.
    pub(crate) fn within(&self, first: u64, last: u64) -> impl Iterator<Item = u64> + '_ {
        let pieces = (first < last).then(|| first / PIECE_BLOCKS..=(last - 1) / PIECE_BLOCKS);
        pieces
            .into_iter()
            .flat_map(move |held| self.pieces.range(held))
            .flat_map(move |(&piece, (bits, _))| {
                let (low, high) = offsets_in(piece, first, last);
                let base = piece * PIECE_BLOCKS;
                (low / 64..high.div_ceil(64)).flat_map(move |word| {
                    let mut left = bits[word_index(word)] & word_mask(word, low, high);
                    std::iter::from_fn(move || {
                        (left != 0).then(|| {
                            let bit = u64::from(left.trailing_zeros());
                            left &= left - 1;
                            base + word * 64 + bit
                        })
                    })
                })
            })
    }

    /// The lowest block of the set at or after `block`.
    pub(crate) fn first_from(&self, block: u64) -> Option<u64> {
        self.within(block, u64::MAX).next()
    }

    /// The bits of blocks `[64 word, 64 word + 64)`, a bit each.
    pub(crate) fn word_of(&self, word: u64) -> u64 {
        let words = PIECE_BLOCKS / 64;
        self.pieces
            .get(&(word / words))
            .map_or(0, |(bits, _)| bits[word_index(word % words)])
    }

    /// How many blocks the set holds.
    pub(crate) fn len(&self) -> u64 {
        self.pieces
            .values()
            .map(|&(_, count)| u64::from(count))
            .sum()
    }
}

/// The pieces of a block set blocks `[first, last)` fall in, each with
/// the offsets of those blocks in it, `[low, high)`.
fn pieces_of(first: u64, last: u64) -> impl Iterator<Item = (u64, u64, u64)> {
    let mut at = first;
    std::iter::from_fn(move || {
        (at < last).then(|| {
            let piece = at / PIECE_BLOCKS;
            let (low, high) = offsets_in(piece, at, last);
            at = piece * PIECE_BLOCKS + high;
            (piece, low, high)
        })
    })
}

/// The offsets in piece `piece` of the blocks of `[first, last)` it holds,
/// `[low, high)`; empty when it holds none.
fn offsets_in(piece: u64, first: u64, last: u64) -> (u64, u64) {
    let base = piece * PIECE_BLOCKS;
    let low = first.saturating_sub(base).min(PIECE_BLOCKS);
    let high = last.saturating_sub(base).min(PIECE_BLOCKS);
    (low, high.max(low))
}

/// The bits of word `word` of a piece standing for offsets `[low, high)`.
const fn word_mask(word: u64, low: u64, high: u64) -> u64 {
    let start = word * 64;
    let from = low.saturating_sub(start);
    let to = high.saturating_sub(start);
    let to = if to > 64 { 64 } else { to };
    if from >= to {
        0
    } else {
        (u64::MAX >> (64 - (to - from))) << from
    }
}

/// Word `word` of a piece as an index into its bits.
fn word_index(word: u64) -> usize {
    usize::try_from(word).unwrap_or(0)
}

/// What a write through a recently opened block left: when it was opened
/// and the extra rest it earned by being opened again soon.
#[derive(Debug, Clone, Copy)]
struct Opening {
    /// When the block was opened.
    at: Instant,
    /// The extra rest, in microseconds.
    extension: u64,
}

/// The guard book.
#[derive(Debug)]
pub(crate) struct Book {
    /// Blocks read-only by us.
    pub(crate) read_only: BlockSet,
    /// Blocks not written since a copy took them.
    pub(crate) clean: BlockSet,
    /// Blocks not committed: copied as zeros.
    pub(crate) absent: BlockSet,
    /// Absent blocks inside placeholders, which only a mapping can fill.
    pub(crate) held: BlockSet,
    /// Blocks that were absent and turned out to be other memory than
    /// views: never guarded, copied every time.
    pub(crate) foreign: BTreeSet<u64>,
    /// Ranges `[first, last)` the kernel is writing, by window id.
    kernel_writing: Vec<(u64, u64, u64)>,
    /// The next kernel window id.
    next_window: u64,
    /// Ranges `[first, last)` unmapped in a change not done yet.
    changing: Vec<(u64, u64)>,
    /// Blocks guarded together with the other views of their page.
    pub(crate) shared: BlockSet,
    /// Blocks opened lately by faults.
    opened: HashMap<u64, Opening, BuildHasherDefault<PageHasher>>,
    /// Ranges of blocks `[first, last)` last seen uncommitted, by first.
    uncommitted: BTreeMap<u64, u64>,
    /// Where the next look at held blocks begins.
    held_cursor: u64,
}

impl Book {
    /// An empty book.
    const fn new() -> Self {
        Self {
            read_only: BlockSet::new(),
            clean: BlockSet::new(),
            absent: BlockSet::new(),
            held: BlockSet::new(),
            foreign: BTreeSet::new(),
            kernel_writing: Vec::new(),
            next_window: 1,
            changing: Vec::new(),
            shared: BlockSet::new(),
            opened: HashMap::with_hasher(BuildHasherDefault::new()),
            uncommitted: BTreeMap::new(),
            held_cursor: 0,
        }
    }

    /// Whether the kernel is writing `block`, or a change unmapped it and
    /// is not done.
    fn kernel_or_changing(&self, block: u64) -> bool {
        self.kernel_writing
            .iter()
            .any(|&(_, first, last)| (first..last).contains(&block))
            || self
                .changing
                .iter()
                .any(|&(first, last)| (first..last).contains(&block))
    }

    /// Whether `block` rests after a fault opened it: less than the longer
    /// of the cool-down and its extension has passed.
    fn resting(&self, block: u64, now: Instant) -> bool {
        let rest = settings::get().rest_us();
        self.opened.get(&block).is_some_and(|opening| {
            let span = rest.max(opening.extension);
            now.saturating_duration_since(opening.at) < Duration::from_micros(span)
        })
    }

    /// Whether `block` lies in a region last seen uncommitted.
    fn known_uncommitted(&self, block: u64) -> bool {
        self.uncommitted
            .range(..=block)
            .next_back()
            .is_some_and(|(_, &end)| block < end)
    }

    /// Asks Windows again whether `block`'s region is committed, and
    /// remembers the answer for the region's whole blocks from `block` on:
    /// a block whose region ends uncommitted inside it holds committed
    /// pages, whose writes are reported.
    fn refresh_uncommitted(&mut self, block: u64) {
        if let Some((&start, _)) = self
            .uncommitted
            .range(..=block)
            .next_back()
            .filter(|&(_, &end)| block < end)
        {
            self.uncommitted.remove(&start);
        }
        if let Ok(region) = ravana_sys::vm::query(address_of(block))
            && region.state != MEM_COMMIT
        {
            let first = block_of(region.base).max(block);
            let last = block_of(region.base.saturating_add(region.size));
            if last > first {
                self.uncommitted.insert(first, last);
            }
        }
    }

    /// Forgets what was last seen uncommitted in blocks `[first, last)`:
    /// the platform changed what is there.
    fn forget_uncommitted(&mut self, first: u64, last: u64) {
        let gone: Vec<u64> = self
            .uncommitted
            .range(..last)
            .filter(|&(_, &end)| end > first)
            .map(|(&start, _)| start)
            .collect();
        for start in gone {
            self.uncommitted.remove(&start);
        }
    }

    /// Takes `block` out of the shared set and clears its bit.
    fn unshare(&mut self, block: u64) {
        self.shared.remove(block);
        SHARED.clear(block);
    }
}

/// The guard book.
static BOOK: Mutex<Book> = Mutex::new(Book::new());

/// Everything the guards hold about `block`, for a test's failure message:
/// the book's sets, the lock-free bits and what Windows says of its
/// memory.
#[cfg(test)]
pub(crate) fn describe(block: u64) -> String {
    use crate::quiet::{OPENED, OPENING};
    let book = BOOK.lock().unwrap_or_else(PoisonError::into_inner);
    let region = ravana_sys::vm::query(address_of(block)).ok();
    format!(
        "read-only {} clean {} absent {} held {} foreign {} shared {} opened {:?} uncommitted {} kernel-or-changing {}; bits read-only {} quiet {} beside {} opening {} opened {} alias {} shared {}; region {:?}",
        book.read_only.contains(block),
        book.clean.contains(block),
        book.absent.contains(block),
        book.held.contains(block),
        book.foreign.contains(&block),
        book.shared.contains(block),
        book.opened.get(&block).map(|opening| opening.at.elapsed()),
        book.known_uncommitted(block),
        book.kernel_or_changing(block),
        READ_ONLY.test(block),
        QUIET.test(block),
        BESIDE.test(block),
        OPENING.test(block),
        OPENED.test(block),
        ALIAS_WRITTEN.test(block),
        SHARED.test(block),
        region.map(|region| (
            region.base,
            region.allocation_base,
            region.size,
            region.state,
            region.protect,
            region.kind
        )),
    )
}

/// Faults that opened a block without the lock, to settle.
static UNLOCKED: Mutex<Vec<Unlocked>> = Mutex::new(Vec::new());

/// How many such faults wait to be settled.
static UNLOCKED_COUNT: AtomicUsize = AtomicUsize::new(0);

/// Units put beside each block's guard since it was last taken, by block
/// number modulo [`BESIDE_SLOTS`].
static BESIDE_COUNTS: [AtomicU32; BESIDE_SLOTS] = [const { AtomicU32::new(0) }; BESIDE_SLOTS];

/// Whether held blocks were found committed with nobody telling, warned
/// once.
static HELD_WARNED: AtomicBool = AtomicBool::new(false);

/// Blocks of book views guarded in the books since the last count.
static BOOKED: AtomicU64 = AtomicU64::new(0);

/// Blocks of other views of guarded pages made read-only since the last
/// count.
static FURTHER_VIEWS: AtomicU64 = AtomicU64::new(0);

/// A fault that opened its block without the lock.
#[derive(Debug)]
struct Unlocked {
    /// The block.
    block: u64,
    /// When it faulted.
    at: Instant,
    /// The other views of its page, when it was shared.
    others: Option<Vec<u64>>,
    /// The hot extension in force for the fault, in microseconds.
    hot: u64,
    /// Whether the protection was changed.
    changed: bool,
}

/// The guard book, with faults opened without it settled first.
pub(crate) fn lock() -> MutexGuard<'static, Book> {
    let mut book = BOOK.lock().unwrap_or_else(PoisonError::into_inner);
    if UNLOCKED_COUNT.load(Ordering::SeqCst) > 0 {
        settle(&mut book);
    }
    book
}

/// The blocks `[first, last)` of the byte range `[start, end)`, the end
/// clamped to the address space.
pub(crate) fn blocks_of(start: usize, end: usize) -> (u64, u64) {
    let end = end.min(1 << 47);
    (
        block_of(start),
        block_of(end.saturating_add(BLOCK - 1)).max(block_of(start)),
    )
}

/// Whether `block` is being opened without the lock, or another view of
/// its page is.
pub(crate) fn unsettled(block: u64) -> bool {
    OPENING.test(block) || ALIAS_WRITTEN.test(block)
}

/// Resets `block`'s beside counter.
pub(crate) fn reset_beside(block: u64) {
    beside_slot(block).store(0, Ordering::SeqCst);
}

/// The beside counter of `block`.
fn beside_slot(block: u64) -> &'static AtomicU32 {
    &BESIDE_COUNTS[usize::try_from(block % BESIDE_SLOTS as u64).unwrap_or(0)]
}

/// Whether `[start, end)` is view memory: regions are walked from `start`
/// until one decides; a mapped region says yes, a committed region of
/// another kind no, holes are passed over (or say no with holes off), and
/// a range of nothing but holes is view memory.
pub(crate) fn is_view_memory(start: usize, end: usize) -> bool {
    let holes = settings::get().guard_holes.load(Ordering::Relaxed);
    let mut at = start;
    while at < end {
        let Ok(region) = ravana_sys::vm::query(at) else {
            return false;
        };
        if region.kind == MEM_MAPPED {
            return true;
        }
        if region.state == MEM_COMMIT || !holes {
            return false;
        }
        let next = region.base.saturating_add(region.size);
        if next <= at {
            return false;
        }
        at = next;
    }
    true
}

/// Whether block `first` is known view memory without asking Windows.
fn known_view(first: u64) -> bool {
    if settings::get().guard_ask.load(Ordering::Relaxed) {
        return false;
    }
    if READ_ONLY.test(first) {
        return true;
    }
    let book = lock();
    book.read_only.contains(first) || book.absent.contains(first)
}

/// Whether any block of `[start, end)` is read-only by the guards, asked
/// without a lock: memory views show, which the guards watch.
pub fn guarded(start: usize, end: usize) -> bool {
    let (first, last) = blocks_of(start, end);
    READ_ONLY.any_set(first, last)
}

/// Guards `[start, end)`: its blocks written since they were last taken,
/// or `None` when the range is not view memory. The caller holds the
/// range against other queries.
pub(crate) fn guard_range(start: usize, end: usize) -> Option<Vec<u64>> {
    let (first, last) = blocks_of(start, end);
    if !known_view(first) && !is_view_memory(start, end) {
        return None;
    }
    crate::fault::install();
    let (_book, written) = guard_blocks(lock(), first, last);
    Some(written)
}

/// Guards blocks `[first, last)` with the lock held, releasing it between
/// protection runs so faults get in: the written blocks are reported and
/// made read-only again where they may be. Each block is decided under the
/// hold of the lock it is acted on in: a run pending when a block cannot
/// join it is protected first, which lets the lock go, and the block is
/// decided again, as a fault may have opened it, a kernel window or a
/// mapping change begun over it, or another view's guard covered it
/// meanwhile.
pub(crate) fn guard_blocks(
    mut book: MutexGuard<'static, Book>,
    first: u64,
    last: u64,
) -> (MutexGuard<'static, Book>, Vec<u64>) {
    if book.clean.contains_all(first, last)
        && !BESIDE.any_set(first, last)
        && !OPENING.any_set(first, last)
        && !ALIAS_WRITTEN.any_set(first, last)
    {
        return (book, Vec::new());
    }
    let unsure: Vec<u64> = book
        .absent
        .within(first, last)
        .filter(|&block| !book.held.contains(block))
        .collect();
    if !unsure.is_empty() {
        drop(book);
        let back = came_back(&unsure);
        book = lock();
        for (block, view) in back {
            book.absent.remove(block);
            if !view {
                book.foreign.insert(block);
            }
        }
    }
    let written = written_blocks(&book, first, last);
    let mut run: Option<(u64, u64)> = None;
    let mut index = 0;
    while let Some(&block) = written.get(index) {
        let settled = !unsettled(block);
        let read_only = settled && book.read_only.contains(block);
        let may = settled
            && !read_only
            && !book.foreign.contains(&block)
            && !book.kernel_or_changing(block)
            && !book.resting(block, Instant::now());
        let joins = may && run.is_none_or(|(_, to)| to == block);
        if !joins && run.is_some() {
            book = protect_run(book, run.take());
            continue;
        }
        if settled && BESIDE.clear(block) {
            reset_beside(block);
        }
        if read_only && !book.clean.contains(block) && cover_block(&mut book, block) {
            book.clean.insert(block);
        }
        if may {
            run = Some(run.map_or((block, block + 1), |(from, _)| (from, block + 1)));
        }
        index += 1;
    }
    book = protect_run(book, run);
    (book, written)
}

/// The blocks of `[first, last)` a guard looks at, a word at a time: those
/// not clean, or clean and written beside their guard, unless absent, and
/// those being opened or written through another view while opened.
fn written_blocks(book: &Book, first: u64, last: u64) -> Vec<u64> {
    let mut found = Vec::new();
    for word in first / 64..last.div_ceil(64) {
        let clean = book.clean.word_of(word) & !BESIDE.word_of(word);
        let mut left = ((!clean & !book.absent.word_of(word)) | unsettled_in(word))
            & word_mask(word, first, last);
        while left != 0 {
            found.push(word * 64 + u64::from(left.trailing_zeros()));
            left &= left - 1;
        }
    }
    found
}

/// The blocks of `[64 word, 64 word + 64)` being opened or written through
/// another view while opened, a bit each.
fn unsettled_in(word: u64) -> u64 {
    OPENING.word_of(word) | ALIAS_WRITTEN.word_of(word)
}

/// Protects a run, then lets faults in by releasing the lock and taking it
/// again.
fn protect_run(
    mut book: MutexGuard<'static, Book>,
    run: Option<(u64, u64)>,
) -> MutexGuard<'static, Book> {
    let Some((from, to)) = run else {
        return book;
    };
    protect(&mut book, from, to);
    drop(book);
    in_gap();
    lock()
}

/// What runs while a guard has let the lock go between protection runs:
/// nothing.
#[cfg(not(test))]
fn in_gap() {}

/// What runs while a guard has let the lock go between protection runs:
/// what a test asked for, once.
#[cfg(test)]
fn in_gap() {
    tests::in_gap();
}

/// Which of `blocks`, absent and not held, came back (no longer wholly
/// uncommitted: committed at their start, or partly committed now), each
/// with whether it is view memory now.
fn came_back(blocks: &[u64]) -> Vec<(u64, bool)> {
    let mut back = Vec::new();
    let mut uncommitted_until = 0;
    for &block in blocks {
        if block < uncommitted_until {
            continue;
        }
        let address = address_of(block);
        match ravana_sys::vm::query(address) {
            Ok(region) if region.state != MEM_COMMIT => {
                uncommitted_until = block_of(region.base.saturating_add(region.size));
                if uncommitted_until <= block {
                    back.push((block, is_view_memory(address, address + BLOCK)));
                }
            }
            Ok(_) => back.push((block, is_view_memory(address, address + BLOCK))),
            Err(_) => {}
        }
    }
    back
}

/// Makes blocks `[from, to)` read-only: one call for the whole run when
/// it can, else block by block; blocks a book view shows whole are noted
/// with no protection change; blocks that cannot be protected are let go,
/// and noted absent (and held, in a placeholder) when wholly uncommitted.
/// Then the other views of the run's pages are covered.
fn protect(book: &mut Book, from: u64, to: u64) {
    READ_ONLY.set_range(from, to);
    let start = address_of(from);
    let len = address_of(to) - start;
    if !hooks::book_view_in(start, len) {
        match os::protect(start, len, os::READ_ONLY) {
            Some(old) if os::ours(old) => {
                book.read_only.insert_range(from, to);
                book.clean.insert_range(from, to);
                cover_range(book, from, to);
                return;
            }
            Some(old) => {
                let _ = os::protect(start, len, old);
            }
            None => {}
        }
    }
    let known_holes = settings::get().known_holes();
    for block in from..to {
        let address = address_of(block);
        if hooks::book_view_covers(address, BLOCK) {
            book.read_only.insert(block);
            book.clean.insert(block);
            BOOKED.fetch_add(1, Ordering::Relaxed);
            continue;
        }
        if !book.known_uncommitted(block) {
            match os::protect(address, BLOCK, os::READ_ONLY) {
                Some(old) if os::ours(old) => {
                    book.read_only.insert(block);
                    book.clean.insert(block);
                    continue;
                }
                Some(old) => {
                    let _ = os::protect(address, BLOCK, old);
                }
                None => {}
            }
        }
        READ_ONLY.clear(block);
        book.refresh_uncommitted(block);
        if book.known_uncommitted(block) {
            book.absent.insert(block);
            if known_holes && ravana_sys::vm::is_placeholder(address) == Some(true) {
                book.held.insert(block);
            }
        }
    }
    cover_range(book, from, to);
}

/// Covers the other views of blocks `[from, to)`: each block read-only by
/// us whose page the game shows elsewhere is marked shared and its other
/// views made read-only; a block whose other views cannot all be made
/// read-only loses clean.
fn cover_range(book: &mut Book, from: u64, to: u64) {
    if !settings::get().view_guard() {
        return;
    }
    let mut shown = Vec::new();
    views::shown_elsewhere(from, to, &mut shown);
    for (block, others) in shown {
        if book.read_only.contains(block) && !cover_with(book, block, &others) {
            book.clean.remove(block);
        }
    }
}

/// Covers the other views of one block read-only by us; whether every
/// one of them is read-only now.
fn cover_block(book: &mut Book, block: u64) -> bool {
    if !settings::get().view_guard() || !views::any_shared() {
        return true;
    }
    let others = views::other_views(block);
    others.is_empty() || cover_with(book, block, &others)
}

/// Marks `block` shared and makes each of `others` read-only; whether all
/// of them are.
fn cover_with(book: &mut Book, block: u64, others: &[u64]) -> bool {
    SHARED.set(block);
    book.shared.insert(block);
    let mut all = true;
    for &other in others {
        all &= make_other_read_only(book, other);
    }
    FURTHER_VIEWS.fetch_add(others.len() as u64, Ordering::Relaxed);
    all
}

/// Makes another view's block read-only for the guarded view of the same
/// page. Not noted clean: the copies at that address have not taken the
/// page.
fn make_other_read_only(book: &mut Book, block: u64) -> bool {
    SHARED.set(block);
    book.shared.insert(block);
    if OPENING.test(block) {
        return false;
    }
    if book.read_only.contains(block) {
        return true;
    }
    if book.kernel_or_changing(block) {
        return false;
    }
    let address = address_of(block);
    if hooks::book_view_covers(address, BLOCK) {
        READ_ONLY.set(block);
        book.read_only.insert(block);
        BOOKED.fetch_add(1, Ordering::Relaxed);
        return true;
    }
    if book.resting(block, Instant::now()) {
        return false;
    }
    READ_ONLY.set(block);
    match os::protect(address, BLOCK, os::READ_ONLY) {
        Some(old) if os::ours(old) => {
            book.read_only.insert(block);
            true
        }
        Some(old) => {
            let _ = os::protect(address, BLOCK, old);
            READ_ONLY.clear(block);
            false
        }
        None => {
            READ_ONLY.clear(block);
            false
        }
    }
}

/// Opens `[start, end)` with the lock held: the range's read-only blocks
/// get write access back and lose clean and quiet; the other views of its
/// shared pages lose clean and quiet but stay read-only (with one-view
/// opening; without it they are opened too). Returns how many blocks of
/// the range were read-only by us.
pub(crate) fn open(book: &mut Book, start: usize, end: usize) -> usize {
    let (first, last) = blocks_of(start, end);
    let read_only: Vec<u64> = book.read_only.within(first, last).collect();
    let shared: Vec<u64> = book.shared.within(first, last).collect();
    let one_view = settings::get().open_one_view();
    let mut also = Vec::new();
    for block in shared {
        book.unshare(block);
        for other in views::other_views(block) {
            if one_view {
                book.clean.remove(other);
                QUIET.clear(other);
            } else {
                book.unshare(other);
                if !(first..last).contains(&other) && book.read_only.contains(other) {
                    also.push(other);
                }
            }
        }
    }
    for &block in read_only.iter().chain(&also) {
        book.read_only.remove(block);
        book.clean.remove(block);
        QUIET.clear(block);
    }
    for &block in read_only.iter().chain(&also) {
        let address = address_of(block);
        if let Some(old) = os::protect(address, BLOCK, os::READ_WRITE)
            && !os::ours(old)
        {
            let _ = os::protect(address, BLOCK, old);
        }
        READ_ONLY.clear(block);
    }
    read_only.len()
}

/// Opens `[start, end)` under the lock; how many blocks were read-only.
pub(crate) fn open_locked(start: usize, end: usize) -> usize {
    let mut book = lock();
    open(&mut book, start, end)
}

/// Marks quiet those of `blocks` an asking found written and made clean
/// again, or that are held holes: under the lock, and taken back at once
/// from any that got a beside bit or became unsettled meanwhile.
pub(crate) fn publish(blocks: &[u64]) {
    let book = lock();
    publish_in(&book, blocks);
}

/// [`publish`] with the lock held.
fn publish_in(book: &Book, blocks: &[u64]) {
    if !settings::get().light() {
        return;
    }
    for &block in blocks {
        if (book.clean.contains(block) || book.held.contains(block)) && !unsettled(block) {
            QUIET.set(block);
            if BESIDE.test(block) || unsettled(block) {
                QUIET.clear(block);
            }
        }
    }
}

/// Notes `block` opened by a fault at `at`, with the hot extension `hot`
/// in force: the extension applies when the block was opened before and
/// is opened again within its last rest plus the hot time.
fn note_opened(book: &mut Book, block: u64, at: Instant, hot: u64) {
    if book.opened.len() >= OPENED_MAX {
        book.opened.retain(|_, opening| {
            let keep = Duration::from_micros(opening.extension).max(OPENED_KEEP);
            at.saturating_duration_since(opening.at) < keep
        });
        if book.opened.len() >= OPENED_MAX {
            book.opened.clear();
        }
    }
    reset_beside(block);
    let rest = settings::get().rest_us();
    let extension = book.opened.get(&block).map_or(0, |earlier| {
        let window = rest.max(earlier.extension) + hot;
        let since = at.saturating_duration_since(earlier.at);
        if since < Duration::from_micros(window) {
            hot
        } else {
            0
        }
    });
    book.opened.insert(block, Opening { at, extension });
}

/// Opens `[at, at + 1)` for a write fault and notes the block opened;
/// whether anything was opened.
pub(crate) fn open_for_fault(at: usize) -> bool {
    let mut book = lock();
    if open(&mut book, at, at + 1) == 0 {
        return false;
    }
    note_opened(
        &mut book,
        block_of(at),
        Instant::now(),
        settings::get().hot_us(),
    );
    true
}

/// Opens block `block` for a fault without the lock: its opening bit
/// first, beside and alias bits on it and its other views, quiet bits
/// cleared, then the protection; the fault is queued for the next lock
/// holder to settle. Whether the block is writable now; `false` when
/// another fault is opening it, or it is shared without one-view opening.
pub(crate) fn open_without_lock(block: u64) -> bool {
    if OPENING.set(block) {
        return false;
    }
    let mut others = None;
    if SHARED.test(block) {
        if !settings::get().open_one_view() {
            OPENING.clear(block);
            return false;
        }
        others = Some(views::other_views(block));
    }
    for &other in others.iter().flatten() {
        ALIAS_WRITTEN.set(other);
        BESIDE.set(other);
    }
    BESIDE.set(block);
    for &other in others.iter().flatten() {
        QUIET.clear(other);
    }
    QUIET.clear(block);
    reset_beside(block);
    let address = address_of(block);
    let changed = match os::protect(address, BLOCK, os::READ_WRITE) {
        Some(old) if os::ours(old) => {
            OPENED.set(block);
            true
        }
        Some(old) => {
            let _ = os::protect(address, BLOCK, old);
            false
        }
        None => false,
    };
    let mut queue = UNLOCKED.lock().unwrap_or_else(PoisonError::into_inner);
    queue.push(Unlocked {
        block,
        at: Instant::now(),
        others,
        hot: settings::get().hot_us(),
        changed,
    });
    UNLOCKED_COUNT.store(queue.len(), Ordering::SeqCst);
    changed
}

/// Settles faults that opened blocks without the lock: each block leaves
/// the read-only and clean sets, the other views of its page lose clean
/// and quiet, the opening is noted, and its bits are cleared last.
fn settle(book: &mut Book) {
    let entries = {
        let mut queue = UNLOCKED.lock().unwrap_or_else(PoisonError::into_inner);
        UNLOCKED_COUNT.store(0, Ordering::SeqCst);
        std::mem::take(&mut *queue)
    };
    for entry in entries {
        let block = entry.block;
        let mut others = entry.others.unwrap_or_default();
        if book.shared.contains(block) || SHARED.test(block) {
            if others.is_empty() {
                others = views::other_views(block);
            }
            book.unshare(block);
        }
        for &other in &others {
            book.clean.remove(other);
            QUIET.clear(other);
        }
        if entry.changed && book.read_only.contains(block) {
            book.read_only.remove(block);
            book.clean.remove(block);
            QUIET.clear(block);
            READ_ONLY.clear(block);
        }
        if entry.changed {
            note_opened(book, block, entry.at, entry.hot);
        }
        for &other in &others {
            ALIAS_WRITTEN.clear(other);
        }
        OPENED.clear(block);
        OPENING.clear(block);
    }
}

/// The guard batch, for the ranges a submission refreshes of copies of
/// view memory: their blocks are guarded in one round of the lock, and the
/// written ones noted in the log under one stamp and published, so the
/// refreshes find them quiet and read the log without a lock.
pub fn guard_batch(ranges: &[(usize, usize)]) {
    let settings = settings::get();
    if !settings.light()
        || !settings.guard_batch.load(Ordering::Relaxed)
        || settings.guard_ask.load(Ordering::Relaxed)
    {
        return;
    }
    let spans: Vec<(u64, u64)> = {
        let log = LOG.read();
        ranges
            .iter()
            .filter(|&&(start, end)| start < end)
            .map(|&(start, end)| blocks_of(start, end))
            .filter(|&(first, last)| !crate::quiet::quiet(first, last) && !log.covered(first, last))
            .collect()
    };
    if spans.len() < 2 {
        return;
    }
    for &(start, end) in ranges {
        hooks::make_lazy_real(start, end.saturating_sub(start));
    }
    crate::fault::install();
    let known: Vec<(u64, u64)> = {
        let book = lock();
        spans
            .into_iter()
            .filter(|&(first, _)| {
                READ_ONLY.test(first)
                    || book.read_only.contains(first)
                    || book.absent.contains(first)
            })
            .collect()
    };
    if known.len() < 2 {
        return;
    }
    let spans = crate::ask::merged(known);
    let _hold = crate::ask::hold(spans.clone());
    let mut book = lock();
    let mut written = Vec::new();
    for &(first, last) in &spans {
        let (kept, found) = guard_blocks(book, first, last);
        book = kept;
        written.extend(found);
    }
    if written.is_empty() {
        return;
    }
    drop(book);
    {
        let mut log = LOG.write();
        let stamp = LOG.next_stamp();
        for &block in &written {
            log.note(block, WHOLE, stamp);
        }
    }
    let book = lock();
    publish_in(&book, &written);
}

/// Notes the range `[at, at + len)` as written by the kernel until the
/// returned window id is let go: opened, its absent blocks forgotten (held
/// ones lose quiet), and kept from guarding meanwhile.
pub(crate) fn kernel_window(at: usize, len: usize) -> u64 {
    let mut book = lock();
    open(&mut book, at, at.saturating_add(len));
    if len == 0 {
        return 0;
    }
    let (first, last) = blocks_of(at, at.saturating_add(len));
    forget_absent(&mut book, first, last);
    let id = book.next_window;
    book.next_window += 1;
    book.kernel_writing.push((id, first, last));
    id
}

/// Lets kernel window `id` go.
pub(crate) fn end_kernel_window(id: u64) {
    if id == 0 {
        return;
    }
    lock().kernel_writing.retain(|&(window, _, _)| window != id);
}

/// Forgets the absent blocks of `[first, last)`; held ones lose quiet.
fn forget_absent(book: &mut Book, first: u64, last: u64) {
    let held: Vec<u64> = book.held.within(first, last).collect();
    for block in held {
        book.held.remove(block);
        QUIET.clear(block);
    }
    book.absent.remove_range(first, last);
}

/// Notes blocks `[first, last)` as changing in this thread's change, the
/// last record extended when contiguous.
pub(crate) fn note_changing(book: &mut Book, first: u64, last: u64) {
    if !mapping::this_thread_changing() {
        return;
    }
    mapping::note_recorded();
    match book.changing.last_mut() {
        Some(range) if range.1 == first => range.1 = last,
        _ => book.changing.push((first, last)),
    }
}

/// Clears every changing record, when the change that made them ends.
pub(crate) fn clear_changing() {
    lock().changing.clear();
}

/// What memory changing under the range forgets, with the lock held: its
/// beside bits, absent blocks (held ones lose quiet), foreign blocks and
/// shared marks, and hot resting entries.
pub(crate) fn forget_changed(book: &mut Book, first: u64, last: u64) {
    BESIDE.clear_range(first, last);
    forget_absent(book, first, last);
    book.forget_uncommitted(first, last);
    let foreign: Vec<u64> = book.foreign.range(first..last).copied().collect();
    for block in foreign {
        book.foreign.remove(&block);
    }
    let shared: Vec<u64> = book.shared.within(first, last).collect();
    for block in shared {
        book.unshare(block);
    }
    if settings::get().hot_us() > 0 {
        book.opened
            .retain(|&block, opening| opening.extension == 0 || !(first..last).contains(&block));
    }
}

/// Forgets the read-only blocks of `[first, last)` without a protection
/// change (the protection goes with the unmapping), with their clean,
/// quiet and read-only bits.
pub(crate) fn forget_read_only(book: &mut Book, first: u64, last: u64) {
    let blocks: Vec<u64> = book.read_only.within(first, last).collect();
    for block in blocks {
        book.read_only.remove(block);
        book.clean.remove(block);
        QUIET.clear(block);
        READ_ONLY.clear(block);
    }
}

/// Forgets what was noted at `at`'s allocation when the game frees it:
/// `len` bytes, or with `len` 0 the whole allocation. Absent (held ones
/// lose quiet) and foreign blocks before the end go, and the range is
/// opened.
pub(crate) fn freed(at: usize, len: usize) {
    let mut book = lock();
    let block = block_of(at);
    let lowest = [
        book.read_only.first_from(block),
        book.absent.first_from(block),
        book.foreign.range(block..).next().copied(),
    ]
    .into_iter()
    .flatten()
    .min();
    let Some(lowest) = lowest else {
        return;
    };
    let end = if len == 0 {
        reservation_limit(at, lowest)
    } else {
        at.saturating_add(len)
    };
    let last = block_of(end.saturating_add(BLOCK - 1));
    if lowest >= last {
        return;
    }
    forget_absent(&mut book, block, last);
    book.forget_uncommitted(block, last);
    let foreign: Vec<u64> = book.foreign.range(block..last).copied().collect();
    for gone in foreign {
        book.foreign.remove(&gone);
    }
    open(&mut book, address_of(block), address_of(last));
}

/// The end of the allocation starting at `at`, walking its regions from
/// block `from` on.
fn reservation_limit(at: usize, from: u64) -> usize {
    let mut end = address_of(from).max(at);
    while let Ok(region) = ravana_sys::vm::query(end) {
        if region.allocation_base != at || region.size == 0 {
            break;
        }
        end = region.base.saturating_add(region.size);
    }
    end
}

/// Forgets the held blocks of `[at, at + len)` and their quiet bits: the
/// platform allocated or committed memory there, so they are looked at
/// again at each guarding until they come back.
pub(crate) fn allocated(at: usize, len: usize) {
    if !settings::get().known_holes() {
        return;
    }
    let (first, last) = blocks_of(at, at.saturating_add(len));
    let mut book = lock();
    book.forget_uncommitted(first, last);
    let held: Vec<u64> = book.held.within(first, last).collect();
    for block in held {
        book.held.remove(block);
        QUIET.clear(block);
    }
}

/// The once-a-frame look at held blocks: a hundredth of them, plus one,
/// round-robin, are checked for having been committed with nobody
/// telling; such a block is forgotten, with one warning for the run.
pub fn check_held_holes() {
    let mut book = lock();
    let count = book.held.len();
    if count == 0 {
        return;
    }
    let take = usize::try_from(count / 100 + 1).unwrap_or(1);
    let cursor = book.held_cursor;
    let mut blocks: Vec<u64> = book.held.within(cursor, u64::MAX).take(take).collect();
    if blocks.len() < take {
        blocks.extend(book.held.within(0, cursor).take(take - blocks.len()));
    }
    book.held_cursor = blocks.last().map_or(0, |&block| block + 1);
    for block in blocks {
        let committed =
            ravana_sys::vm::query(address_of(block)).is_ok_and(|region| region.state == MEM_COMMIT);
        if committed {
            book.held.remove(block);
            book.absent.remove(block);
            QUIET.clear(block);
            if !HELD_WARNED.swap(true, Ordering::Relaxed) {
                tracing::warn!(
                    block = format_args!("{:#x}", address_of(block)),
                    "memory came to a hole in a placeholder with nobody telling"
                );
            }
        }
    }
}

/// Whether every block of `[at, at + len)` was written since a copy last
/// took it: neither clean, nor absent, nor read-only by us.
pub fn written_since_taken(at: usize, len: usize) -> bool {
    if len == 0 {
        return false;
    }
    let (first, last) = blocks_of(at, at.saturating_add(len));
    let book = lock();
    (first..last).all(|block| {
        !book.clean.contains(block)
            && !book.absent.contains(block)
            && !book.read_only.contains(block)
    })
}

/// What a put beside a guard came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Put {
    /// The bytes are in, through Ravana's own view.
    Done,
    /// The block has taken its share; it must be opened.
    Full,
    /// It cannot be done here.
    Cannot,
}

/// Puts the game's bytes for a guarded block in through Ravana's own view
/// of its page, the block staying read-only and clean: `put` is handed the
/// distance from the block's address to the own view's and says whether
/// the bytes went in. `weight` units count against the block's share.
pub fn put_beside(block: u64, weight: u32, put: impl FnOnce(isize) -> bool) -> Put {
    let settings = settings::get();
    if !settings.light() || !settings.view_guard() || !READ_ONLY.test(block) || OPENING.test(block)
    {
        return Put::Cannot;
    }
    let slot = beside_slot(block);
    if slot.load(Ordering::SeqCst) + weight > BESIDE_SHARE {
        return Put::Full;
    }
    let Some(_hold) = mapping::try_read_in_place() else {
        return Put::Cannot;
    };
    let address = address_of(block);
    let Some((own, shown)) = views::own_page(address) else {
        return Put::Cannot;
    };
    let distance = own.wrapping_sub(address).cast_signed();
    if !put(distance) {
        return Put::Cannot;
    }
    slot.fetch_add(weight, Ordering::SeqCst);
    let views: Vec<u64> = shown
        .iter()
        .filter(|&&view| view != 0)
        .map(|&view| block_of(view))
        .collect();
    for &view in &views {
        BESIDE.set(view);
    }
    for &view in &views {
        QUIET.clear(view);
    }
    Put::Done
}

/// Counts a faulting store that would leave its block as it was, while the
/// block's share allows; whether it may be left out.
pub fn nothing_put(block: u64) -> bool {
    let slot = beside_slot(block);
    slot.try_update(Ordering::SeqCst, Ordering::SeqCst, |count| {
        (count < BESIDE_SHARE).then_some(count + 1)
    })
    .is_ok()
}

/// The game is about to write block by block around `address`: that block
/// is opened under the lock and noted opened, as a fault would.
pub fn opened_for_writing(address: usize) {
    open_for_fault(address);
}

/// Whether block `block`'s whole 64 KiB is quiet.
pub fn block_quiet(block: u64) -> bool {
    crate::quiet::quiet(block, block + 1)
}

/// The 4 KiB pages (numbered by address over 4 KiB) of `[at, at + len)`.
fn pages_of(at: usize, len: usize) -> impl Iterator<Item = u64> {
    let first = (at / 0x1000) as u64;
    let last = at.saturating_add(len).min(1 << 47).div_ceil(0x1000) as u64;
    first..last
}

/// The blocks of `pages` (4 KiB page numbers, in any order) with the mask
/// of their parts, then the same blocks at every other view of their
/// pages, flagged as such.
fn landing_blocks(pages: &[u64]) -> Vec<(u64, u16, bool)> {
    let mut own: Vec<(u64, u16)> = Vec::new();
    let mut sorted = pages.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    for page in sorted {
        let (block, part) = (page / 16, page % 16);
        match own.last_mut() {
            Some((last, mask)) if *last == block => *mask |= 1 << part,
            _ => own.push((block, 1 << part)),
        }
    }
    let mut out: Vec<(u64, u16, bool)> = own
        .iter()
        .map(|&(block, mask)| (block, mask, false))
        .collect();
    for &(block, mask) in &own {
        for other in views::other_views(block) {
            out.push((other, mask, true));
        }
    }
    out
}

/// Notes the landed frame of each 4 KiB page of the blocks, as
/// [`landing_blocks`] lists them.
fn note_landed_pages(blocks: &[(u64, u16, bool)], frame: u64) {
    for &(block, mask, _) in blocks {
        for part in 0..16 {
            if mask & (1 << part) != 0 {
                crate::log::note_landed(block * 16 + part, frame);
            }
        }
    }
}

/// Write-back is about to put the card's bytes into `[at, at + len)` in
/// frame `frame`: the landed frame of each 4 KiB page, and of the same
/// pages at every other view, is stamped; then it is our own write.
pub fn landing(at: usize, len: usize, frame: u64) {
    let pages: Vec<u64> = pages_of(at, len).collect();
    note_landed_pages(&landing_blocks(&pages), frame);
    crate::kernel::our_write_coming(at, len);
}

/// Write-back put the card's bytes into the 4 KiB pages `pages` (numbered
/// by address over 4 KiB) through Ravana's own view in frame `frame`: no
/// guard was opened, so the write is noted in the log under one new
/// stamp, per block by its parts and the other views' blocks whole, after
/// the bytes are in, and a submission query standing has its coverage
/// stamped anew, as our own writes keep it true; the card's side is told.
/// Returns the stamp and, per block of the pages, its stamp before.
pub fn landed_pages(pages: &[u64], frame: u64) -> (u64, Vec<(u64, u64)>) {
    let blocks = landing_blocks(pages);
    note_landed_pages(&blocks, frame);
    let (stamp, before) = {
        let mut log = LOG.write();
        let stamp = LOG.next_stamp();
        let mut before = Vec::new();
        for &(block, mask, other) in &blocks {
            if other {
                log.note(block, WHOLE, stamp);
            } else {
                before.push((block, log.note(block, mask, stamp)));
            }
        }
        if log.standing() {
            let spans = log.coverage().to_vec();
            log.cover(spans, stamp);
        }
        (stamp, before)
    };
    for &(block, _, _) in &blocks {
        hooks::tell(hooks::Told::Changed, address_of(block), BLOCK);
    }
    (stamp, before)
}

/// [`landed_pages`] for the pages of `[at, at + len)`.
pub fn landed_beside(at: usize, len: usize, frame: u64) -> (u64, Vec<(u64, u64)>) {
    let pages: Vec<u64> = pages_of(at, len).collect();
    landed_pages(&pages, frame)
}

/// Whether 4 KiB pages of `[at, at + len)` landed within the last `frames`
/// frames before `frame`.
pub fn landed_lately(at: usize, len: usize, frame: u64, frames: u64) -> bool {
    pages_of(at, len)
        .any(|page| crate::log::landed_between(page, frame.saturating_sub(frames), Some(frame)))
}

/// A copy that alone landed in block `block` still holds it after the
/// landing noted under `now`, when its note is set, at least `before` (the
/// block's stamp before the landing), and the block is quiet: its note is
/// raised to `now`. Whether it was.
pub fn up_to_date_after_landing(block: u64, before: u64, now: u64, note: &mut u64) -> bool {
    if *note != 0 && *note >= before && block_quiet(block) {
        *note = (*note).max(now);
        return true;
    }
    false
}

#[cfg(test)]
mod stress;

/// Blocks of book views guarded in the books and blocks of other views of
/// guarded pages made read-only since the last call, for the platform's
/// 10-second line.
pub fn book_counts() -> (u64, u64) {
    (
        BOOKED.swap(0, Ordering::Relaxed),
        FURTHER_VIEWS.swap(0, Ordering::Relaxed),
    )
}

#[cfg(test)]
mod tests;
