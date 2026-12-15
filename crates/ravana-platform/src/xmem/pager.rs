//! Ravana's allocator of streamed memory, in the place of the game's
//! streaming pager. The pager hands streamed resources ranges of two
//! windows, one the processor reads and one the card reads, and maps pool
//! pages under both on a copy queue of its own. Here both windows are one
//! arena of plain game memory, reserved and write-watched as the game's own
//! reservations are, and nothing is mapped in it: the runtime puts its own
//! functions in the place of the pager's, and they call this module.
//!
//! The arena's pages are committed where the pager mapped pool pages and
//! decommitted where it unmapped them, through the game's own memory calls
//! ([`super::virt`]), so the write watch and the card's copies hear of them
//! as of the game's: a block's first pages, as many as its chunk's size
//! rounded to 64 KiB, or a small page, when handed out; all of them when
//! the block or the emptied small page goes back.
//!
//! As the pager hands them out:
//! - a chunk of 61442 bytes or more gets a block of its own, a power of two
//!   of 64 KiB pages aligned to its size, the lowest free one that fits;
//! - a smaller chunk gets 4 KiB slots in a small page of sixteen, the first
//!   run that fits in the lowest page that has one, and the processor's
//!   chunks and the card's never share a page;
//! - a map with a page count gives back all of its last processor chunk
//!   but its first slots, which stay handed out in a small page.
//!
//! Texture levels' memory comes past the resource maps, from the pager's
//! own blocks: those are blocks of the arena too, committed whole, given
//! back by address, the pool's count left to their caller as the pager's
//! leaves it; their page commands, which mark pool pages and record
//! mappings for the pager's copy queue, do nothing, and a range's pages
//! count as busy while a storage read still writes it.
//!
//! The pool's count of bytes in use is kept as the pager keeps it, under
//! the pager's own lock, taken through its own functions: a block adds its
//! chunk's size rounded to 64 KiB when its map succeeds, a new small page
//! adds 64 KiB and an emptied one takes it back. A map whose estimate does
//! not fit under the budget is refused and sets the starved byte, and a new
//! small page is refused while the count stands at the budget. The peak is
//! kept.
//!
//! The game answers a refusal by shrinking what its world streams until
//! the starved byte stays clear: ground and trees go for a second and
//! come back. With the pool's charge for texture levels taken over too
//! ([`charge`]), maps and charges go past the budget, up to
//! `RAVANA_STREAM_HEADROOM_MB` (1,024) more, while the PC is not short of
//! memory: the budget the game reads stays the console's, so its own fit
//! drops texture levels until its use is back under it, and the arena,
//! plain memory, holds the rest. `0` refuses at the budget, as the
//! console does.
//!
//! The pool's budget is lowered when the card has less memory than the GPU
//! memory of a console that keeps it apart, the Series X (`budget`).
//!
//! A storage read still writing a block or an emptied small page keeps it
//! from the free ones until it is done, as the pager's count of a block's
//! users does. Every hand-out comes from free space, so no two overlap;
//! every release is checked against what is handed out there, and one that
//! does not match is refused and logged. With `RAVANA_PAGER_EXACT` (on
//! unless 0) a block goes back only for a size whose 64 KiB pages are the
//! ones committed for it, its committed bytes coming off both counts, and
//! the pool's count stops at none, a release past it logged, where it went
//! back for any size it had room for, the count lowered by the size asked,
//! and a release past the count wrapped it to nearly 2^64 bytes in use.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

use ravana_core::switches::{Flag, Number, Rule};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

use arena::{Arena, Calls, SLOT, SLOTS, Side};

use super::virt;

mod arena;
mod buddy;
mod budget;

#[cfg(test)]
mod tests;

/// The least chunk that gets a block of its own; the pager gives smaller
/// ones slots.
const BIG: u64 = 61_442;

/// The bytes of a page, as the counters count them.
const PAGE_BYTES: u64 = 0x1_0000;

/// `MEM_DECOMMIT`.
const MEM_DECOMMIT: u32 = 0x4000;

/// The processor's page, the smallest piece whose contents are given up.
const PAGE: usize = 0x1000;

/// The XMem flags of the arena's reservation: from 4 GiB to 2^40, as the
/// pager's windows.
const ARENA_FLAGS: u64 = 0x21;

/// The broken invariants told before only their count is.
const TOLD_BREACHES: u64 = 64;

/// `RAVANA_STREAM_HEADROOM_MB`: the MiB past the game's pool budget that
/// maps and charges may take while the PC is not short of memory; unset
/// the PC's memory tier's, `0` none.
static HEADROOM_MB: Number = Number::new("RAVANA_STREAM_HEADROOM_MB");

/// The bytes past the budget the pool may take, from [`take_charges`]:
/// none until the pool's charge is Ravana's, as the game's own would
/// refuse every texture level while the use stands past the budget.
static HEADROOM: AtomicU64 = AtomicU64::new(0);

/// The bytes past the budget asked for: `RAVANA_STREAM_HEADROOM_MB`, else
/// the PC's memory tier's.
fn headroom_asked() -> u64 {
    headroom_for(ravana_sys::memory::tier(), HEADROOM_MB.get())
}

/// The bytes past the budget on a PC of `tier`, `asked` MiB when set:
/// 1,024 MiB unless set, none with 16 GiB of memory or less, where the
/// game is refused at its budget as on the console.
fn headroom_for(tier: ravana_sys::memory::Tier, asked: Option<i64>) -> u64 {
    asked
        .map_or(
            ravana_sys::memory::Tiered::of(tier).stream_headroom_mib,
            |mib| u64::try_from(mib).unwrap_or(0),
        )
        .saturating_mul(1 << 20)
}

/// Whether any bytes past the budget are asked for, so the pool's charge
/// is worth taking over.
pub fn headroom_wanted() -> bool {
    headroom_asked() > 0
}

/// The pool's charge is Ravana's from now on: the bytes past the budget
/// asked for are allowed, said once. Called before the game hands
/// anything out.
pub fn take_charges() {
    let bytes = headroom_asked();
    HEADROOM.store(bytes, Ordering::Relaxed);
    tracing::info!(target: "xmem", headroom_mib = bytes >> 20, "streamed memory may pass the game's pool budget by this much while the PC has memory, so the game is not refused where the console's would grant (RAVANA_STREAM_HEADROOM_MB)");
}

/// The bytes past the budget the pool may take now: none while the PC is
/// short of memory.
fn headroom_now() -> u64 {
    if ravana_graphics::resource::room::short() {
        0
    } else {
        HEADROOM.load(Ordering::Relaxed)
    }
}

/// How `wanted` bytes in use stand against `budget` with `past` bytes
/// allowed past it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fit {
    /// At or under the budget.
    Under,
    /// Past the budget, within what is allowed past it.
    Past,
    /// Past that too: refused.
    Refused,
}

/// How `wanted` bytes in use stand against `budget` with `past` more
/// allowed.
const fn fit(wanted: u64, budget: u64, past: u64) -> Fit {
    if wanted <= budget {
        Fit::Under
    } else if wanted <= budget.saturating_add(past) {
        Fit::Past
    } else {
        Fit::Refused
    }
}

/// Where the game keeps the pager's lock and counters, as addresses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Title {
    /// The pager's lock.
    pub lock: usize,
    /// `fn(&lock)`, which takes it.
    pub take_lock: usize,
    /// `fn(&lock)`, which gives it.
    pub give_lock: usize,
    /// The pool's bytes in use, eight bytes.
    pub used: usize,
    /// The pool's budget, eight bytes.
    pub budget: usize,
    /// The byte set when a map is refused for the budget.
    pub starved: usize,
    /// The highest the bytes in use stood, eight bytes.
    pub peak: usize,
    /// The ten category budgets, eight bytes each, set with the pool's.
    pub categories: usize,
}

/// The game's lock and counters, from [`install`].
static TITLE: OnceLock<Title> = OnceLock::new();

/// Told of each range of the arena given back, its start and bytes,
/// before it may be handed out again, as the texture registry asks.
static RELEASES: OnceLock<fn(u64, u64)> = OnceLock::new();

/// Has `told` told of each range of the arena given back from now on, its
/// start and bytes, before the range may be handed out again; the first
/// asking stands.
pub fn tell_releases(told: fn(u64, u64)) {
    let _ = RELEASES.set(told);
}

/// Tells of the `size` bytes at `at` given back, when one asked.
fn released(at: usize, size: u64) {
    if let Some(told) = RELEASES.get() {
        told(u64::try_from(at).unwrap_or(0), size);
    }
}

/// The arena, from [`open`].
static ARENA: Mutex<Option<Arena>> = Mutex::new(None);

/// The arena's first address and the address past its end, read without
/// its lock; none before [`open`].
static SPAN: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];

/// Whether all of `[at, at + length)` lies in the arena.
pub fn holds(at: usize, length: usize) -> bool {
    let (start, end) = (
        SPAN[0].load(Ordering::Acquire),
        SPAN[1].load(Ordering::Acquire),
    );
    at >= start && at.saturating_add(length.max(1)) <= end && end != 0
}

/// Whether the line was given to the meter.
static SPEAKING: AtomicBool = AtomicBool::new(false);

/// What the allocator counts each second.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Count {
    /// Blocks handed out for the processor.
    BlocksProcessor,
    /// Blocks handed out for the card.
    BlocksCard,
    /// Runs of slots handed out for the processor.
    SlotsProcessor,
    /// Runs of slots handed out for the card.
    SlotsCard,
    /// Blocks of the processor given back.
    GivenProcessor,
    /// Blocks of the card given back.
    GivenCard,
    /// Runs of slots of the processor given back.
    GivenSlotsProcessor,
    /// Runs of slots of the card given back.
    GivenSlotsCard,
    /// Small pages made.
    SmallPages,
    /// Small pages emptied.
    SmallEmptied,
    /// One-page blocks made small pages.
    MadeSmall,
    /// Chunks trimmed to a page count.
    Trims,
    /// Hand-outs refused for the budget.
    RefusedBudget,
    /// Maps undone when a chunk was refused.
    RefusedMaps,
    /// Hand-outs refused for room or a refused commit.
    RefusedRoom,
    /// Hand-outs refused past the pool the game asked for.
    RefusedCapacity,
    /// Blocks given back while a storage read wrote them.
    Rested,
    /// Commits of the arena's pages.
    Commits,
    /// Bytes committed.
    Committed,
    /// Decommits of the arena's pages.
    Decommits,
    /// Bytes decommitted.
    Decommitted,
    /// Blocks for texture levels handed out.
    LevelBlocks,
    /// Blocks for texture levels given back.
    GivenLevelBlocks,
    /// Blocks for texture levels handed out past the capacity.
    PastCapacity,
    /// Maps handed out past the budget, within the headroom.
    PastBudget,
    /// Charges taken past the budget, within the headroom.
    ChargesPast,
    /// Charges refused for the budget.
    ChargesRefused,
}

/// How many counts there are.
const COUNTS: usize = 27;

/// The counts of the second.
static SECOND: [AtomicU64; COUNTS] = [const { AtomicU64::new(0) }; COUNTS];

/// The arena's bytes committed now.
static COMMITTED: AtomicU64 = AtomicU64::new(0);

/// The arena's bytes committed now.
pub fn committed() -> u64 {
    COMMITTED.load(Ordering::Relaxed)
}

/// Broken invariants since the start.
static BREACHES: AtomicU64 = AtomicU64::new(0);

/// Whether a block goes back only for its committed pages and the pool's
/// count stops at none: `RAVANA_PAGER_EXACT`, on unless 0.
static EXACT: Flag = Flag::new("RAVANA_PAGER_EXACT", Rule::OnUnlessZero);

/// Whether the counts are exact, `RAVANA_PAGER_EXACT`.
fn exact() -> bool {
    EXACT.on()
}

/// The pool's count of `used` bytes after a release of `bytes`: when
/// `exact` none at the least, a release past the count a breach; else
/// wrapping, as before.
fn used_after(used: u64, bytes: u64, exact: bool) -> u64 {
    if !exact {
        return used.wrapping_sub(bytes);
    }
    if bytes > used {
        breach(format_args!(
            "a release of {bytes:#x} bytes past the {used:#x} in use; the use stops at none"
        ));
    }
    used.saturating_sub(bytes)
}

/// Adds `n` to `count` for this second.
fn add(count: Count, n: u64) {
    SECOND[count as usize].fetch_add(n, Ordering::Relaxed);
    match count {
        Count::Committed => {
            COMMITTED.fetch_add(n, Ordering::Relaxed);
        }
        Count::Decommitted => {
            COMMITTED.fetch_sub(n, Ordering::Relaxed);
        }
        _ => {}
    }
}

/// Something the allocator was asked that does not match what it holds:
/// told loudly, the first 64, and counted.
fn breach(what: std::fmt::Arguments<'_>) {
    let seen = BREACHES.fetch_add(1, Ordering::Relaxed) + 1;
    if seen <= TOLD_BREACHES {
        tracing::error!(target: "xmem", seen, "streamed memory: {what}, an invariant of the allocator broken");
    } else if seen == TOLD_BREACHES + 1 {
        tracing::error!(target: "xmem", "streamed memory: further broken invariants are only counted");
    }
}

/// `bytes` rounded up to 64 KiB, as the pager rounds.
fn round_page(bytes: u64) -> u64 {
    bytes.wrapping_add(PAGE_BYTES - 1) & !(PAGE_BYTES - 1)
}

/// The slots of a small chunk of `size` bytes: one at least, so that a
/// chunk of no bytes has an address of its own.
fn slots_for(size: u64) -> usize {
    usize::try_from(size.wrapping_add(0xFFF) >> 12)
        .unwrap_or(SLOTS)
        .clamp(1, SLOTS)
}

/// The time from its making to its drop, counted as the game's time in
/// the allocator, its locks' waits with it, for what held a frame.
#[derive(Debug)]
struct InPager(std::time::Instant);

impl InPager {
    /// Counting from now.
    fn new() -> Self {
        Self(std::time::Instant::now())
    }
}

impl Drop for InPager {
    /// Counts the time since its making.
    fn drop(&mut self) {
        ravana_core::held::since(ravana_core::held::Held::Pager, self.0);
    }
}

/// The pager's lock, held while this lives, and the counters it guards.
#[derive(Debug)]
struct Locked(Title);

impl Locked {
    /// Takes the lock of `title` through the game's function.
    fn take(title: Title) -> Self {
        let take = unsafe {
            std::mem::transmute::<usize, unsafe extern "system" fn(usize)>(title.take_lock)
        };
        unsafe { take(title.lock) };
        Self(title)
    }

    /// The pool's bytes in use.
    fn used(&self) -> u64 {
        unsafe { std::ptr::with_exposed_provenance::<u64>(self.0.used).read_volatile() }
    }

    /// Sets the pool's bytes in use.
    fn set_used(&self, bytes: u64) {
        unsafe { std::ptr::with_exposed_provenance_mut::<u64>(self.0.used).write_volatile(bytes) };
    }

    /// Takes `bytes` released off the pool's bytes in use, as
    /// [`used_after`] says.
    fn release_used(&self, bytes: u64) {
        self.set_used(used_after(self.used(), bytes, exact()));
    }

    /// The pool's budget.
    fn budget(&self) -> u64 {
        unsafe { std::ptr::with_exposed_provenance::<u64>(self.0.budget).read_volatile() }
    }

    /// Sets the starved byte.
    fn starve(&self) {
        unsafe { std::ptr::with_exposed_provenance_mut::<u8>(self.0.starved).write_volatile(1) };
    }

    /// Raises the peak to the bytes in use when they stand higher.
    fn raise_peak(&self) {
        let used = self.used();
        let peak = std::ptr::with_exposed_provenance_mut::<u64>(self.0.peak);
        if unsafe { peak.read_volatile() } < used {
            unsafe { peak.write_volatile(used) };
        }
    }
}

impl Drop for Locked {
    /// Gives the lock back through the game's function.
    fn drop(&mut self) {
        let give = unsafe {
            std::mem::transmute::<usize, unsafe extern "system" fn(usize)>(self.0.give_lock)
        };
        unsafe { give(self.0.lock) };
    }
}

/// A resource map as the game lays it out: its processor chunks' count at
/// +0, its card chunks' at +1, its page count at +2, its base at +8 and its
/// chunks from +16, 24 bytes each of source, destination and size, the
/// processor's first.
#[derive(Debug, Clone, Copy)]
struct ResourceMap(usize);

impl ResourceMap {
    /// The map at `at`.
    ///
    /// # Safety
    ///
    /// `at` is a resource map the game passed, alive and the caller's for
    /// as long as the value is used, its chunks as many as it counts.
    unsafe fn new(at: *mut u8) -> Self {
        Self(at.expose_provenance())
    }

    /// Its processor chunks.
    fn processor(self) -> usize {
        usize::from(unsafe { std::ptr::with_exposed_provenance::<u8>(self.0).read() })
    }

    /// Its card chunks.
    fn card(self) -> usize {
        usize::from(unsafe { std::ptr::with_exposed_provenance::<u8>(self.0 + 1).read() })
    }

    /// Its page count: the slots its last processor chunk keeps when it
    /// goes back.
    fn kept(self) -> u16 {
        unsafe { std::ptr::with_exposed_provenance::<u16>(self.0 + 2).read_unaligned() }
    }

    /// The address of word `word` of chunk `index`: 0 its source, 1 its
    /// destination, 2 its size.
    fn word(self, index: usize, word: usize) -> usize {
        self.0 + 16 + 24 * index + 8 * word
    }

    /// Chunk `index`'s size.
    fn size(self, index: usize) -> u64 {
        unsafe { std::ptr::with_exposed_provenance::<u64>(self.word(index, 2)).read_unaligned() }
    }

    /// Chunk `index`'s destination.
    fn destination(self, index: usize) -> usize {
        let at = unsafe {
            std::ptr::with_exposed_provenance::<u64>(self.word(index, 1)).read_unaligned()
        };
        usize::try_from(at).unwrap_or(0)
    }

    /// Writes chunk `index`'s destination.
    fn set_destination(self, index: usize, at: usize) {
        let value = u64::try_from(at).unwrap_or(0);
        let at = std::ptr::with_exposed_provenance_mut::<u64>(self.word(index, 1));
        unsafe { at.write_unaligned(value) };
    }

    /// Takes the first chunk's destination as its base, whatever that word
    /// holds when it has no chunks.
    fn take_base(self) {
        let first =
            unsafe { std::ptr::with_exposed_provenance::<u64>(self.word(0, 1)).read_unaligned() };
        unsafe { std::ptr::with_exposed_provenance_mut::<u64>(self.0 + 8).write_unaligned(first) };
    }
}

/// The runtime put its functions in the pager's place; `title` is where
/// the game keeps the pager's lock and counters. Called before the game
/// runs.
pub fn install(title: Title) {
    let _ = TITLE.set(title);
}

/// Reserves `len` bytes for the arena through the game's own call, as the
/// pager reserves its windows: its first byte, `None` when refused.
pub fn reserve(len: usize) -> Option<usize> {
    let placed = unsafe {
        virt::virtual_alloc(
            std::ptr::null_mut(),
            len,
            virt::MEM_RESERVE,
            ARENA_FLAGS,
            virt::PAGE_READWRITE,
        )
    };
    (!placed.is_null()).then(|| placed.expose_provenance())
}

/// The arena `[base, base + len)` was reserved in the place of the pager's
/// windows, for a pool of `pool` bytes: hand-outs come from it from now on,
/// under a pool budget lowered for the card when it has less memory than
/// a Series X keeps for its GPU, and no more by the arena's own count than
/// the pool the game asked for or that budget, as the pool held no more
/// pages.
pub fn open(base: usize, len: usize, pool: u64) {
    let pages = len / arena::PAGE;
    let mut arena_now = Arena::new(base, pages, GAME);
    if let Some(title) = TITLE.get() {
        budget::lower(title);
        let lowered =
            unsafe { std::ptr::with_exposed_provenance::<u64>(title.budget).read_volatile() };
        let capacity = match (pool, lowered) {
            (0, 0) => u64::MAX,
            (0, budget) | (budget, 0) => budget,
            (pool, budget) => pool.min(budget),
        }
        .saturating_add(HEADROOM.load(Ordering::Relaxed));
        arena_now.cap(capacity);
        tracing::info!(target: "xmem", pool_mib = pool >> 20, capacity_mib = capacity >> 20, "the arena hands out no more than the pool the game asked for");
    }
    *arena() = Some(arena_now);
    SPAN[0].store(base, Ordering::Release);
    SPAN[1].store(base.saturating_add(pages * arena::PAGE), Ordering::Release);
    if !SPEAKING.swap(true, Ordering::Relaxed) {
        ravana_graphics::output::meter::add_speaker(speak);
    }
    ravana_sys::named::name_base(base, "streamed_arena");
    tracing::info!(target: "xmem", base = format_args!("{base:#x}"), bytes = pages * arena::PAGE, "streamed memory comes from one arena of plain memory, both of the streaming pager's windows");
}

/// The arena, held.
fn arena() -> MutexGuard<'static, Option<Arena>> {
    ARENA.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What a running game's arena asks of the system: the game's own commits
/// and decommits, and the storage reads' destinations.
const GAME: Calls = Calls {
    commit: commit_pages,
    decommit: decommit_pages,
    writes: crate::dstorage::scheduler::writes,
};

/// Commits `[at, at + len)` read-write through the game's own call.
fn commit_pages(at: usize, len: usize) -> bool {
    let placed = unsafe {
        virt::virtual_alloc(
            std::ptr::with_exposed_provenance_mut::<c_void>(at),
            len,
            virt::MEM_COMMIT,
            0,
            virt::PAGE_READWRITE,
        )
    };
    !placed.is_null()
}

/// Decommits `[at, at + len)` through the game's own call.
fn decommit_pages(at: usize, len: usize) -> bool {
    unsafe {
        virt::virtual_free(
            std::ptr::with_exposed_provenance_mut::<c_void>(at),
            len,
            MEM_DECOMMIT,
        ) != 0
    }
}

/// In the place of the pager's `map(commands, map)`: memory for every
/// chunk of `map`, each chunk's destination written in it and its base the
/// first's, or for none; whether every chunk got its memory.
///
/// # Safety
///
/// `map` is the game's resource map, alive and the caller's for the call.
pub unsafe fn map(map: *mut u8) -> bool {
    let _timed = InPager::new();
    let Some(&title) = TITLE.get() else {
        breach(format_args!(
            "a resource map's hand-out before the allocator was installed; it is refused"
        ));
        return false;
    };
    let locked = Locked::take(title);
    let mut held = arena();
    let Some(arena) = held.as_mut() else {
        breach(format_args!(
            "a resource map's hand-out before the arena was opened; it is refused"
        ));
        return false;
    };
    map_chunks(
        arena,
        &locked,
        unsafe { ResourceMap::new(map) },
        headroom_now(),
    )
}

/// In the place of the pool's charge, `charge(bytes) -> bool`, through
/// which the mip streaming's jobs count their texture levels in the pool:
/// the use with `bytes` more kept when it stays under the budget, or past
/// it within the headroom while the PC has memory, the peak raised; else
/// the starved byte set and nothing kept, as the game's own does at the
/// budget. Whether the bytes were taken.
pub fn charge(bytes: u64) -> bool {
    let _timed = InPager::new();
    let Some(&title) = TITLE.get() else {
        return false;
    };
    charge_in(&Locked::take(title), bytes, headroom_now())
}

/// [`charge`] under the pager's lock, `title`, with `past` bytes allowed
/// past the budget.
fn charge_in(title: &Locked, bytes: u64, past: u64) -> bool {
    let wanted = title.used().wrapping_add(bytes);
    match fit(wanted, title.budget(), past) {
        Fit::Refused => {
            title.starve();
            add(Count::ChargesRefused, 1);
            false
        }
        held => {
            if held == Fit::Past {
                add(Count::ChargesPast, 1);
            }
            title.set_used(wanted);
            title.raise_peak();
            true
        }
    }
}

/// In the place of the pager's `unmap(commands, map)`: the map's chunks go
/// back; with a page count its last processor chunk keeps its first slots,
/// and the walk takes one chunk fewer from the first, as the pager's does.
///
/// # Safety
///
/// As [`map`].
pub unsafe fn unmap(map: *mut u8) {
    let _timed = InPager::new();
    let Some(&title) = TITLE.get() else {
        breach(format_args!(
            "a resource map's release before the allocator was installed; nothing is given back"
        ));
        return;
    };
    let locked = Locked::take(title);
    let mut held = arena();
    let Some(arena) = held.as_mut() else {
        breach(format_args!(
            "a resource map's release before the arena was opened; nothing is given back"
        ));
        return;
    };
    unmap_chunks(arena, &locked, unsafe { ResourceMap::new(map) });
}

/// The 4 KiB pages wholly inside each of `ranges`, each a start and its
/// bytes, that one of the processor chunks of the resource map at `map`
/// holds, or with `card` one of its card chunks too, where loaded
/// textures lie, in the arena, given up: their contents discarded where
/// the system can, else reset. The bytes discarded, those reset, and
/// those of the ranges' pages kept, outside the chunks or the arena or
/// refused.
///
/// # Safety
///
/// As [`map`]; nothing reads the ranges' contents again before writing
/// them.
pub unsafe fn give_up_pages(
    map: *mut u8,
    ranges: &[(usize, usize)],
    card: bool,
) -> (u64, u64, u64) {
    let map = unsafe { ResourceMap::new(map) };
    let in_arena = |first: usize, end: usize| {
        arena()
            .as_ref()
            .is_some_and(|arena| arena.holds(first) && arena.holds(end - 1))
    };
    unsafe { give_up_in(map, ranges, card, in_arena) }
}

/// [`give_up_pages`] of `map`, `in_arena` saying whether the pages from
/// a first byte to an end lie in the arena.
///
/// # Safety
///
/// As [`give_up_pages`].
unsafe fn give_up_in(
    map: ResourceMap,
    ranges: &[(usize, usize)],
    card: bool,
    in_arena: impl Fn(usize, usize) -> bool,
) -> (u64, u64, u64) {
    let count = map.processor() + if card { map.card() } else { 0 };
    let chunks: Vec<(usize, usize)> = (0..count)
        .map(|index| {
            (
                map.destination(index),
                usize::try_from(map.size(index)).unwrap_or(0),
            )
        })
        .collect();
    let (mut discarded, mut reset, mut kept) = (0_u64, 0_u64, 0_u64);
    for &(start, bytes) in ranges {
        let first = start.next_multiple_of(PAGE);
        let end = start.saturating_add(bytes) / PAGE * PAGE;
        if end <= first {
            continue;
        }
        let length = u64::try_from(end - first).unwrap_or(0);
        let in_chunk = chunks
            .iter()
            .any(|&(at, size)| first >= at && end <= at.saturating_add(size));
        if !in_chunk || !in_arena(first, end) {
            kept += length;
        } else if unsafe { ravana_sys::vm::discard(first, end - first) } {
            discarded += length;
        } else if unsafe { ravana_sys::vm::reset(first, end - first) } {
            reset += length;
        } else {
            kept += length;
        }
    }
    (discarded, reset, kept)
}

/// In the place of the pager's `alloc_block(size)`: a block of the arena
/// holding `size` bytes, its pages committed, at its address, past the
/// arena's capacity too, or 0 when none is free or the system refused its
/// commit, said, as the game makes its texture at what it gets; the
/// pool's count is its caller's, as the pager's block leaves it.
pub fn alloc_block(size: u64) -> usize {
    let _timed = InPager::new();
    let Some(&title) = TITLE.get() else {
        return 0;
    };
    let _locked = Locked::take(title);
    arena().as_mut().map_or(0, |arena| block_out(arena, size))
}

/// In the place of the pager's `free_block(address, size)`: the block at
/// `address` given back; an address outside the arena is let be, as the
/// pager lets one outside its windows be.
pub fn free_block(address: usize, size: u64) {
    let _timed = InPager::new();
    let Some(&title) = TITLE.get() else {
        return;
    };
    let _locked = Locked::take(title);
    if let Some(arena) = arena().as_mut() {
        block_back(arena, address, size);
    }
}

/// In the place of the pager's question whether a pool page under
/// `[address, address + size)` is busy: whether a storage read still
/// writes it.
pub fn busy(address: usize, size: u64) -> bool {
    crate::dstorage::scheduler::writes(address, usize::try_from(size).unwrap_or(usize::MAX))
}

/// A block of `arena` for texture levels holding `size` bytes, or 0, a
/// refusal said with the arena's figures: the game makes a texture at
/// address 0 next, which the device refuses.
fn block_out(arena: &mut Arena, size: u64) -> usize {
    let Some(at) = arena.level_block(round_page(size.max(1))) else {
        let (held, resting) = arena.held();
        tracing::warn!(target: "xmem", size, held_mib = held >> 20, capacity_mib = arena.capacity() >> 20, free_mib = (arena.free_pages() * arena::PAGE) >> 20, resting, "the arena has no block for texture levels; the game makes their texture at address 0");
        return 0;
    };
    add(Count::LevelBlocks, 1);
    at
}

/// Gives back to `arena` the block for texture levels at `address`, of
/// `size` bytes; an address outside the arena is let be.
fn block_back(arena: &mut Arena, address: usize, size: u64) {
    released(address, size);
    let what = "a block for texture levels";
    if arena.holds(address)
        && arena
            .unblock(address, size.max(1), Side::Card, what)
            .is_some()
    {
        add(Count::GivenLevelBlocks, 1);
    }
}

/// The pager's estimate of a map's bytes before any hand-out: blocks by
/// their 64 KiB pages, the small chunks' 4 KiB slots, summed in 32 bits,
/// by the 64 KiB pages they would fill together.
fn estimate(map: ResourceMap, count: usize) -> u64 {
    let (mut slots, mut blocks) = (0_u32, 0_u64);
    for index in 0..count {
        let size = map.size(index);
        let rounded = size.wrapping_add(0xFFF);
        if rounded < PAGE_BYTES {
            slots = slots.wrapping_add(u32::try_from(rounded & 0xF000).unwrap_or(0));
        } else {
            blocks = blocks.wrapping_add(round_page(size));
        }
    }
    blocks.wrapping_add(u64::from(slots.wrapping_add(0xFFFF) & 0xFFFF_0000))
}

/// Hands out memory for every chunk of `map` from `arena`, counted in
/// `title`'s counters, or for none: refused, the starved byte set, when
/// its estimate passes the budget by more than `past` bytes.
fn map_chunks(arena: &mut Arena, title: &Locked, map: ResourceMap, past: u64) -> bool {
    let processor = map.processor();
    let count = processor + map.card();
    let standing = fit(
        title.used().wrapping_add(estimate(map, count)),
        title.budget(),
        past,
    );
    if standing == Fit::Refused {
        title.starve();
        add(Count::RefusedBudget, 1);
        return false;
    }
    let mut done = 0;
    for index in 0..count {
        let size = map.size(index);
        let card = index >= processor;
        let at = if size < BIG {
            arena.slots(title, slots_for(size), card, past)
        } else {
            arena.block(round_page(size), Side::of(card))
        };
        let Some(at) = at else {
            break;
        };
        map.set_destination(index, at);
        done += 1;
    }
    if done < count {
        for index in (0..done).rev() {
            let (at, size) = (map.destination(index), map.size(index));
            let what = "a refused map's hand-out going back";
            if size < BIG {
                arena.unslot(title, at, slots_for(size), what);
            } else {
                arena.unblock(at, size, Side::of(index >= processor), what);
            }
        }
        add(Count::RefusedMaps, 1);
        return false;
    }
    for index in 0..count {
        let size = map.size(index);
        let card = index >= processor;
        if size >= BIG {
            title.set_used(title.used().wrapping_add(round_page(size)));
            add(
                if card {
                    Count::BlocksCard
                } else {
                    Count::BlocksProcessor
                },
                1,
            );
        } else {
            add(
                if card {
                    Count::SlotsCard
                } else {
                    Count::SlotsProcessor
                },
                1,
            );
        }
    }
    title.raise_peak();
    map.take_base();
    if standing == Fit::Past {
        add(Count::PastBudget, 1);
    }
    true
}

/// Gives back `map`'s chunks to `arena`, counted in `title`'s counters.
fn unmap_chunks(arena: &mut Arena, title: &Locked, map: ResourceMap) {
    let (mut processor, card, kept) = (map.processor(), map.card(), map.kept());
    let first_card = processor;
    if kept != 0 && processor != 0 {
        let index = processor - 1;
        trim(
            arena,
            title,
            (map.destination(index), map.size(index)),
            kept,
        );
        processor -= 1;
    } else if kept != 0 {
        breach(format_args!(
            "a map with a page count and no processor chunk; the count is not read"
        ));
    }
    if kept != 0 && card != 0 {
        breach(format_args!(
            "a map with a page count and {card} card chunks: the pager's release walks its chunks from the first to one before the last, as here"
        ));
    }
    for index in 0..processor + card {
        let (at, size) = (map.destination(index), map.size(index));
        released(at, size);
        let on_card = index >= first_card;
        if size < BIG {
            arena.unslot(title, at, slots_for(size), "a map's small chunk");
            add(
                if on_card {
                    Count::GivenSlotsCard
                } else {
                    Count::GivenSlotsProcessor
                },
                1,
            );
            continue;
        }
        if let Some(bytes) = arena.unblock(at, size, Side::of(on_card), "a map's chunk") {
            title.release_used(bytes);
            add(
                if on_card {
                    Count::GivenCard
                } else {
                    Count::GivenProcessor
                },
                1,
            );
        }
    }
}

/// Trims the chunk at `at` of `size` bytes to its first `kept` slots, as
/// the pager's release of a map with a page count does: the slots past
/// them go back, a one-page block made a small page first.
fn trim(arena: &mut Arena, title: &Locked, (at, size): (usize, u64), kept: u16) {
    add(Count::Trims, 1);
    let keep = (u64::from(kept) << 12).wrapping_add(0xFFFF) & 0x1FFF_0000;
    let gone = (size.wrapping_add(0xFFF) & !0xFFFF).wrapping_sub(keep);
    let kept_slots = usize::from(kept);
    if size >= BIG {
        let Some(order) = arena.block_order(at) else {
            breach(format_args!(
                "a trim of {at:#x}+{size:#x}, which is no block; nothing is given back"
            ));
            return;
        };
        if order != 0 || gone != 0 {
            breach(format_args!(
                "a trim of {at:#x}+{size:#x} to {kept} slots, a block of {} pages: not a shape the pager makes; the chunk is kept whole",
                1_u64 << order.min(63)
            ));
            return;
        }
        if kept_slots % SLOTS != 0 {
            arena.unslot(
                title,
                at + kept_slots * SLOT,
                SLOTS - kept_slots % SLOTS,
                "a trim",
            );
        }
        return;
    }
    if gone != 0 {
        breach(format_args!(
            "a trim of the small chunk {at:#x}+{size:#x} to {kept} slots, which the pager's release would mishandle; its slots past those go back"
        ));
    }
    let slots = slots_for(size);
    if kept_slots < slots {
        arena.unslot(
            title,
            at + kept_slots * SLOT,
            slots - kept_slots,
            "a trim of a small chunk",
        );
    }
}

/// Tells the second's hand-outs and releases when there were any, with
/// what is held and committed.
fn speak(_frames: u64, _long: bool) {
    let counts: [u64; COUNTS] =
        std::array::from_fn(|index| SECOND[index].swap(0, Ordering::Relaxed));
    if counts.iter().all(|&count| count == 0) {
        return;
    }
    let count = |which: Count| counts[which as usize];
    let ((held, resting), free) = arena()
        .as_ref()
        .map_or(((0, 0), 0), |arena| (arena.held(), arena.free_pages()));
    let (used, budget) = TITLE.get().map_or((0, 0), |title| {
        let read =
            |at: usize| unsafe { std::ptr::with_exposed_provenance::<u64>(at).read_volatile() };
        (read(title.used), read(title.budget))
    });
    tracing::info!(
        target: "xmem",
        blocks = count(Count::BlocksProcessor) + count(Count::BlocksCard),
        card_blocks = count(Count::BlocksCard),
        slot_runs = count(Count::SlotsProcessor) + count(Count::SlotsCard),
        card_slot_runs = count(Count::SlotsCard),
        small_pages = count(Count::SmallPages),
        given_blocks = count(Count::GivenProcessor) + count(Count::GivenCard),
        given_slot_runs = count(Count::GivenSlotsProcessor) + count(Count::GivenSlotsCard),
        emptied = count(Count::SmallEmptied),
        made_small = count(Count::MadeSmall),
        trims = count(Count::Trims),
        level_blocks = count(Count::LevelBlocks),
        given_level_blocks = count(Count::GivenLevelBlocks),
        level_blocks_past_capacity = count(Count::PastCapacity),
        refused_budget = count(Count::RefusedBudget),
        past_budget = count(Count::PastBudget),
        charges_past = count(Count::ChargesPast),
        charges_refused = count(Count::ChargesRefused),
        refused_maps = count(Count::RefusedMaps),
        refused_room = count(Count::RefusedRoom),
        refused_capacity = count(Count::RefusedCapacity),
        rested = count(Count::Rested),
        resting,
        commits = count(Count::Commits),
        decommits = count(Count::Decommits),
        held_mib = held >> 20,
        used_mib = used >> 20,
        budget_mib = budget >> 20,
        committed_mib = COMMITTED.load(Ordering::Relaxed) >> 20,
        free_mib = (free * arena::PAGE) >> 20,
        breaches = BREACHES.load(Ordering::Relaxed),
        "streamed memory in the last second"
    );
}
