//! Tests of the allocator of streamed memory over an arena of the test's
//! own, its pages committed and decommitted through the game's own calls,
//! with the pager's lock and counters on a page of the test's.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};

use ravana_sys::vm::{self, Placement};

use super::arena::{Arena, Calls, first_fit, given_back, longest_free, slot_bits};
use super::budget::{CATEGORIES, asked, from_card, gpu_memory, lower_to};
use super::{
    BREACHES, Count, Fit, GAME, Locked, ResourceMap, SECOND, Title, block_back, block_out,
    charge_in, estimate, fit, give_up_in, headroom_for, map_chunks, unmap_chunks, used_after,
};

/// Streamed memory may pass the game's budget by 1,024 MiB unless a PC has
/// 16 GiB of memory or less, where it has none, as on the console; a
/// switch set wins either way.
#[test]
fn no_headroom_on_small_pcs() {
    use ravana_sys::memory::Tier;
    assert_eq!(headroom_for(Tier::Small, None), 0);
    assert_eq!(headroom_for(Tier::Limited, None), 1_024 << 20);
    assert_eq!(headroom_for(Tier::Large, None), 1_024 << 20);
    assert_eq!(headroom_for(Tier::Small, Some(512)), 512 << 20);
    assert_eq!(headroom_for(Tier::Large, Some(0)), 0);
    assert_eq!(headroom_for(Tier::Large, Some(-3)), 0);
}

/// One test at a time: the counts are the process's.
static TURN: Mutex<()> = Mutex::new(());

/// Whether a storage read writes everything, for the resting test.
static READ_WRITES: AtomicBool = AtomicBool::new(false);

/// The pager's lock function, which the tests need not take.
unsafe extern "system" fn lock(_lock: usize) {}

/// Whether [`READ_WRITES`] says a read writes anything.
fn reads(_at: usize, _len: usize) -> bool {
    READ_WRITES.load(Ordering::Relaxed)
}

/// The arena's calls in the tests: the game's commits and decommits, and
/// the test's reads.
const CALLS: Calls = Calls {
    commit: GAME.commit,
    decommit: GAME.decommit,
    writes: reads,
};

/// An arena of `pages` pages reserved as the game's windows are, and a
/// title whose counters lie on a page of the test's, the budget `budget`.
struct Setup {
    /// The arena.
    arena: Arena,
    /// Its first byte.
    base: usize,
    /// The title.
    title: Title,
    /// The page of the counters.
    counters: usize,
}

impl Setup {
    /// The arena and title.
    fn new(pages: usize, budget: u64) -> Self {
        let base = super::reserve(pages * super::arena::PAGE).unwrap();
        let counters = vm::allocate(None, 0x1000, 0x3000, 0x04, Placement::ANYWHERE).unwrap();
        let take = lock as *const () as usize;
        let title = Title {
            lock: counters,
            take_lock: take,
            give_lock: take,
            used: counters + 8,
            budget: counters + 16,
            starved: counters + 24,
            peak: counters + 32,
            categories: counters + 64,
        };
        unsafe { std::ptr::with_exposed_provenance_mut::<u64>(title.budget).write(budget) };
        Self {
            arena: Arena::new(base, pages, CALLS),
            base,
            title,
            counters,
        }
    }

    /// Hands out `map`'s memory, nothing allowed past the budget.
    fn map(&mut self, map: &mut Map) -> bool {
        self.map_past(map, 0)
    }

    /// Hands out `map`'s memory with `past` bytes allowed past the budget.
    fn map_past(&mut self, map: &mut Map, past: u64) -> bool {
        let locked = Locked::take(self.title);
        map_chunks(&mut self.arena, &locked, map.view(), past)
    }

    /// Charges `bytes` to the pool with `past` bytes allowed past the
    /// budget.
    fn charge(&self, bytes: u64, past: u64) -> bool {
        charge_in(&Locked::take(self.title), bytes, past)
    }

    /// Gives `map`'s memory back.
    fn unmap(&mut self, map: &mut Map) {
        let locked = Locked::take(self.title);
        unmap_chunks(&mut self.arena, &locked, map.view());
    }

    /// Whether the page at `at` is committed.
    fn committed(at: usize) -> bool {
        vm::query(at).is_ok_and(|region| region.state == 0x1000)
    }
}

impl Drop for Setup {
    /// Lets the arena and the counters go.
    fn drop(&mut self) {
        let _ = unsafe { vm::free(self.base, 0, 0x8000) };
        let _ = unsafe { vm::free(self.counters, 0, 0x8000) };
    }
}

/// The word of a title's counters at `at`.
fn word(at: usize) -> u64 {
    unsafe { std::ptr::with_exposed_provenance::<u64>(at).read() }
}

/// A resource map of the test's: header, base, and chunks of source,
/// destination and size.
struct Map(Vec<u64>);

impl Map {
    /// A map of `processor` chunk sizes then `card` ones, page count `kept`.
    fn new(processor: &[u64], card: &[u64], kept: u16) -> Self {
        let header = u64::try_from(processor.len()).unwrap()
            | u64::try_from(card.len()).unwrap() << 8
            | u64::from(kept) << 16;
        let mut words = vec![header, 0];
        for &size in processor.iter().chain(card) {
            words.extend([0, 0, size]);
        }
        Self(words)
    }

    /// The map as the allocator reads it.
    fn view(&mut self) -> ResourceMap {
        unsafe { ResourceMap::new(self.0.as_mut_ptr().cast()) }
    }

    /// Chunk `index`'s destination.
    fn at(&self, index: usize) -> usize {
        usize::try_from(self.0[2 + 3 * index + 1]).unwrap()
    }

    /// Sets chunk `index`'s size, as a map changed under the allocator
    /// would hold it.
    fn set_size(&mut self, index: usize, size: u64) {
        self.0[2 + 3 * index + 2] = size;
    }

    /// The map's base.
    fn base(&self) -> u64 {
        self.0[1]
    }
}

/// A block and a run of slots are handed out committed and writable, the
/// map's base its first chunk's, counted as the pager counts them; given
/// back, the count returns to nothing and the pages to the system.
#[test]
fn blocks_and_slots_go_out_and_come_back() {
    let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
    let mut setup = Setup::new(64, 64 << 20);
    let mut map = Map::new(&[0x2000], &[200 << 10], 0);
    assert!(setup.map(&mut map));
    let (slots, block) = (map.at(0), map.at(1));
    assert_eq!(map.base(), u64::try_from(slots).unwrap());
    let end = setup.base + 64 * super::arena::PAGE;
    assert!(slots >= setup.base && slots + 0x2000 <= end && block + (256 << 10) <= end);
    assert_eq!(block % (256 << 10), setup.base % (256 << 10));
    for at in [slots, slots + 0x1FFF, block, block + (200 << 10) - 1] {
        unsafe { std::ptr::with_exposed_provenance_mut::<u8>(at).write(7) };
    }
    assert_eq!(word(setup.title.used), (64 << 10) + (256 << 10));
    assert_eq!(word(setup.title.peak), (64 << 10) + (256 << 10));
    setup.unmap(&mut map);
    assert_eq!(word(setup.title.used), 0);
    assert!(!Setup::committed(block));
    assert!(!Setup::committed(slots));
    assert_eq!(setup.arena.held(), (0, 0));
}

/// The pages wholly inside a placed range of a map's card chunk, where
/// loaded textures lie, are given up only with the card chunks asked for,
/// discarded or reset, none kept; with the processor chunks alone they are
/// kept, as before.
#[test]
fn placed_pages_in_card_chunks_are_given_up() {
    let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
    let mut setup = Setup::new(64, 64 << 20);
    let mut map = Map::new(&[0x2000], &[256 << 10], 0);
    assert!(setup.map(&mut map));
    let block = map.at(1);
    for at in (block..block + (256 << 10)).step_by(0x1000) {
        unsafe { std::ptr::with_exposed_provenance_mut::<u8>(at).write(7) };
    }
    let placed = [(block + 0x800, 64 << 10)];
    let arena = &setup.arena;
    let in_arena = |first: usize, end: usize| arena.holds(first) && arena.holds(end - 1);
    let processor = unsafe { give_up_in(map.view(), &placed, false, in_arena) };
    assert_eq!(processor, (0, 0, 60 << 10));
    let (discarded, reset, kept) = unsafe { give_up_in(map.view(), &placed, true, in_arena) };
    assert_eq!((discarded + reset, kept), (60 << 10, 0));
    let outside = [(setup.base + 64 * super::arena::PAGE, 64 << 10)];
    let far = unsafe { give_up_in(map.view(), &outside, true, in_arena) };
    assert_eq!(far, (0, 0, 64 << 10));
    setup.unmap(&mut map);
}

/// Small chunks of one side share a page, slot after slot; the card's
/// never share the processor's.
#[test]
fn small_chunks_share_pages_by_side() {
    let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
    let mut setup = Setup::new(16, 64 << 20);
    let mut first = Map::new(&[0x1000], &[], 0);
    let mut second = Map::new(&[0x800], &[], 0);
    let mut card = Map::new(&[], &[0x1000], 0);
    assert!(setup.map(&mut first) && setup.map(&mut second) && setup.map(&mut card));
    assert_eq!(second.at(0), first.at(0) + 0x1000);
    assert_ne!(card.at(0) & !0xFFFF, first.at(0) & !0xFFFF);
    assert_eq!(word(setup.title.used), 2 << 16);
    setup.unmap(&mut first);
    setup.unmap(&mut second);
    setup.unmap(&mut card);
    assert_eq!(word(setup.title.used), 0);
}

/// A map whose estimate passes the budget is refused, the starved byte
/// set and nothing handed out; one refused for room is undone whole.
#[test]
fn refused_maps_hand_out_nothing() {
    let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
    let mut setup = Setup::new(4, 128 << 10);
    let mut big = Map::new(&[], &[192 << 10], 0);
    assert!(!setup.map(&mut big));
    assert_eq!(word(setup.title.starved) & 0xFF, 1);
    assert_eq!(setup.arena.held(), (0, 0));
    let mut setup = Setup::new(4, 64 << 20);
    let mut two = Map::new(&[192 << 10], &[192 << 10], 0);
    assert!(!setup.map(&mut two));
    assert_eq!(word(setup.title.used), 0);
    assert_eq!(setup.arena.held(), (0, 0));
    assert_eq!(setup.arena.free_pages(), 4);
}

/// With room allowed past the budget a map that passes it is handed out,
/// counted as past it and the starved byte left clear; one that passes
/// the room too is refused as at the budget. Charges for texture levels
/// stand the same way, and the use past the budget comes back under it as
/// maps and charges go back.
#[test]
fn maps_and_charges_pass_the_budget_within_the_room() {
    let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
    let mut setup = Setup::new(64, 256 << 10);
    let past_before = SECOND[Count::PastBudget as usize].load(Ordering::Relaxed);
    let mut first = Map::new(&[], &[192 << 10], 0);
    assert!(setup.map_past(&mut first, 1 << 20));
    let mut second = Map::new(&[192 << 10], &[], 0);
    assert!(setup.map_past(&mut second, 1 << 20));
    assert_eq!(word(setup.title.used), 384 << 10);
    assert_eq!(word(setup.title.starved) & 0xFF, 0);
    assert!(SECOND[Count::PastBudget as usize].load(Ordering::Relaxed) > past_before);
    let mut third = Map::new(&[], &[1 << 20], 0);
    assert!(!setup.map_past(&mut third, 1 << 20));
    assert_eq!(word(setup.title.starved) & 0xFF, 1);
    assert_eq!(word(setup.title.used), 384 << 10);
    assert!(setup.charge(256 << 10, 1 << 20));
    assert_eq!(word(setup.title.used), 640 << 10);
    assert_eq!(word(setup.title.peak), 640 << 10);
    assert!(!setup.charge(1 << 20, 1 << 20));
    assert!(!setup.charge(64 << 10, 0));
    assert_eq!(word(setup.title.used), 640 << 10);
    setup.unmap(&mut first);
    setup.unmap(&mut second);
    assert_eq!(word(setup.title.used), 256 << 10);
    assert!(setup.charge(0, 0));
}

/// A small page past the budget comes with room allowed past it, and none
/// at the budget without.
#[test]
fn small_pages_pass_the_budget_within_the_room() {
    let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
    let mut setup = Setup::new(16, 128 << 10);
    let mut big = Map::new(&[], &[128 << 10], 0);
    assert!(setup.map(&mut big));
    let mut small = Map::new(&[8 << 10], &[], 0);
    assert!(!setup.map(&mut small));
    assert!(setup.map_past(&mut small, 1 << 20));
    assert_eq!(word(setup.title.used), 192 << 10);
}

/// The use stands under the budget, past it within the room, or refused.
#[test]
fn fits_stand_against_the_budget() {
    assert_eq!(fit(100, 100, 0), Fit::Under);
    assert_eq!(fit(101, 100, 0), Fit::Refused);
    assert_eq!(fit(101, 100, 1), Fit::Past);
    assert_eq!(fit(102, 100, 1), Fit::Refused);
    assert_eq!(fit(u64::MAX, u64::MAX - 1, u64::MAX), Fit::Past);
}

/// A release of memory not handed out is refused and counted, and changes
/// nothing.
#[test]
fn releases_of_nothing_are_refused() {
    let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
    let mut setup = Setup::new(16, 64 << 20);
    let mut map = Map::new(&[], &[128 << 10], 0);
    assert!(setup.map(&mut map));
    setup.unmap(&mut map);
    let before = BREACHES.load(Ordering::Relaxed);
    setup.unmap(&mut map);
    assert_eq!(BREACHES.load(Ordering::Relaxed), before + 1);
    assert_eq!(word(setup.title.used), 0);
    assert_eq!(setup.arena.free_pages(), 16);
}

/// A block given back while a storage read writes it rests, kept from the
/// next hand-out, and goes back to the free ones once the read is done.
#[test]
fn blocks_rest_while_reads_write_them() {
    let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
    let mut setup = Setup::new(16, 64 << 20);
    let mut first = Map::new(&[], &[128 << 10], 0);
    assert!(setup.map(&mut first));
    READ_WRITES.store(true, Ordering::Relaxed);
    setup.unmap(&mut first);
    assert_eq!(setup.arena.held().1, 1);
    let mut second = Map::new(&[], &[128 << 10], 0);
    assert!(setup.map(&mut second));
    assert_ne!(second.at(0), first.at(0));
    READ_WRITES.store(false, Ordering::Relaxed);
    let mut third = Map::new(&[], &[128 << 10], 0);
    assert!(setup.map(&mut third));
    assert_eq!(third.at(0), first.at(0));
    assert_eq!(setup.arena.held().1, 0);
    setup.unmap(&mut second);
    setup.unmap(&mut third);
    assert_eq!(word(setup.title.used), 0);
}

/// A map with a page count keeps its last processor chunk's first slots:
/// a one-page block becomes a small page whose later slots go to the next
/// small chunk.
#[test]
fn page_counts_trim_the_last_processor_chunk() {
    let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
    let mut setup = Setup::new(16, 64 << 20);
    let mut map = Map::new(&[64 << 10], &[], 3);
    assert!(setup.map(&mut map));
    let page = map.at(0);
    setup.unmap(&mut map);
    assert_eq!(word(setup.title.used), 64 << 10);
    let mut small = Map::new(&[0x1000], &[], 0);
    assert!(setup.map(&mut small));
    assert_eq!(small.at(0), page + 3 * 0x1000);
}

/// The pager's estimate, the free runs of a small page and the slots that
/// fit in it.
#[test]
fn estimates_and_runs() {
    let mut map = Map::new(&[0x1000, 0x1800, 1 << 20], &[], 0);
    assert_eq!(estimate(map.view(), 3), (1 << 20) + 0x1_0000);
    assert_eq!(longest_free(0), (0, 16));
    assert_eq!(longest_free(0b0000_0000_0000_0111), (3, 13));
    assert_eq!(longest_free(u16::MAX), (0, 0));
    assert_eq!(first_fit(0b0000_0000_0000_0101, 1), Some(1));
    assert_eq!(first_fit(0b0000_0000_0000_0101, 2), Some(3));
    assert_eq!(first_fit(u16::MAX, 1), None);
    assert_eq!(slot_bits(2, 3), 0b11100);
    assert_eq!(slot_bits(0, 16), u16::MAX);
}

/// The game's budgets lowered to 4428 MiB from 6236: the pool's to the ask
/// on 64 KiB, each category's in the same ratio on 64 KiB; an ask at or
/// above the game's, or under a page, changes nothing.
#[test]
fn budgets_are_lowered_in_ratio() {
    let setup = Setup::new(1, 64 << 20);
    let title = setup.title;
    let mib = |count: u64| count << 20;
    let categories = [1855, 246, 200, 80, 100, 64, 8, 64, 1, 0].map(mib);
    let write = |at: usize, value: u64| unsafe {
        std::ptr::with_exposed_provenance_mut::<u64>(at).write(value);
    };
    write(title.budget, mib(6236));
    for (index, &budget) in categories.iter().enumerate() {
        write(title.categories + 8 * index, budget);
    }
    assert!(lower_to(&title, mib(6236)).is_none());
    assert!(lower_to(&title, mib(7000)).is_none());
    assert!(lower_to(&title, 0x8000).is_none());
    assert_eq!(word(title.budget), mib(6236));
    let lowered = lower_to(&title, mib(4428) + 0x1234).unwrap();
    assert_eq!(word(title.budget), mib(4428));
    assert_eq!(lowered.len(), CATEGORIES);
    for (index, &old) in categories.iter().enumerate() {
        let new = word(title.categories + 8 * index);
        let ratio = u128::from(old) * u128::from(mib(4428)) / u128::from(mib(6236));
        assert_eq!(new, u64::try_from(ratio).unwrap() & !0xFFFF);
        assert_eq!(lowered[index], [old, new]);
    }
}

/// A card with less memory than the console gives the pool their ratio on
/// 64 KiB; one with as much or more keeps the game's.
#[test]
fn the_card_gives_its_ratio() {
    let gib = |count: u64| count << 30;
    assert_eq!(from_card(gib(6), gib(5), gib(10)), Some(gib(3)));
    assert_eq!(from_card(gib(6), gib(10), gib(10)), None);
    assert_eq!(from_card(gib(6), gib(12), gib(10)), None);
    let budget = from_card(6236 << 20, 7270 << 20, gib(10)).unwrap();
    assert_eq!(budget & 0xFFFF, 0);
    assert!(budget > 4400 << 20 && budget < 4440 << 20);
}

/// The laptop card set against a Series X: the pool keeps the console's
/// ratio, 4,337 MiB of the game's 6,236; a budget named in MiB stands, and
/// 0 keeps the game's.
#[test]
fn a_named_budget_stands_over_the_ratio() {
    let mib = |count: u64| count << 20;
    let laptop = (Some(mib(7123)), Some(10 << 30));
    let own = mib(6236);
    let asked_mib = |named| asked(own, named, laptop).map(|bytes| bytes >> 20);
    assert_eq!(asked_mib(None), Some(4337));
    assert_eq!(asked_mib(Some(3000)), Some(3000));
    assert_eq!(asked_mib(Some(0)), None);
}

/// A Series X is set against the card by its GPU-optimal memory; a Series
/// S keeps no memory apart for its GPU, so no card is set against it and
/// the game keeps its pool budget.
#[test]
fn only_a_console_keeping_gpu_memory_apart_meets_the_card() {
    use ravana_core::console::Console;
    assert_eq!(gpu_memory(Console::SeriesX.title_memory()), Some(10 << 30));
    assert_eq!(gpu_memory(Console::SeriesS.title_memory()), None);
    assert_eq!(gpu_memory((0, 1 << 30)), None);
}

/// A block for texture levels goes out committed and aligned to its size,
/// the pool's count left to its caller, and comes back decommitted; an
/// address outside the arena is let be, one given back twice is refused
/// and counted, and a block larger than the arena is none.
#[test]
fn level_blocks_go_out_and_come_back() {
    let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
    let mut setup = Setup::new(16, 64 << 20);
    let at = block_out(&mut setup.arena, 200 << 10);
    assert_ne!(at, 0);
    assert_eq!((at - setup.base) % (256 << 10), 0);
    unsafe { std::ptr::with_exposed_provenance_mut::<u8>(at + (200 << 10) - 1).write(1) };
    assert_eq!(word(setup.title.used), 0);
    assert_eq!(setup.arena.held().0, 256 << 10);
    let before = BREACHES.load(Ordering::Relaxed);
    block_back(&mut setup.arena, setup.base + (64 << 20), 200 << 10);
    assert_eq!(BREACHES.load(Ordering::Relaxed), before);
    block_back(&mut setup.arena, at, 200 << 10);
    assert!(!Setup::committed(at));
    assert_eq!(setup.arena.held().0, 0);
    block_back(&mut setup.arena, at, 200 << 10);
    assert_eq!(BREACHES.load(Ordering::Relaxed), before + 1);
    assert_eq!(block_out(&mut setup.arena, 2 << 20), 0);
}

/// The arena hands out no more than its capacity by its own count: a block
/// past it is refused, and a new small page, while a level block past it
/// goes out all the same, counted, as the game takes the answer as an
/// address; what goes back makes room again.
#[test]
fn the_capacity_bounds_what_goes_out() {
    let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
    let mut setup = Setup::new(16, 64 << 20);
    setup.arena.cap(192 << 10);
    let mut first = Map::new(&[], &[128 << 10], 0);
    assert!(setup.map(&mut first));
    let mut second = Map::new(&[], &[128 << 10], 0);
    assert!(!setup.map(&mut second));
    let past = SECOND[Count::PastCapacity as usize].load(Ordering::Relaxed);
    let level = block_out(&mut setup.arena, 128 << 10);
    assert_ne!(level, 0);
    assert_eq!(setup.arena.held().0, 256 << 10);
    assert_eq!(
        SECOND[Count::PastCapacity as usize].load(Ordering::Relaxed),
        past + 1
    );
    block_back(&mut setup.arena, level, 128 << 10);
    let mut small = Map::new(&[0x1000], &[], 0);
    assert!(setup.map(&mut small));
    let mut card_small = Map::new(&[], &[0x1000], 0);
    assert!(!setup.map(&mut card_small));
    assert_eq!(setup.arena.held().0, 192 << 10);
    setup.unmap(&mut first);
    assert!(setup.map(&mut second));
    setup.unmap(&mut second);
    setup.unmap(&mut small);
    assert_eq!(setup.arena.held().0, 0);
}

/// A block of a map of two pages and a byte goes back only for its own
/// size: given back with a size of four pages, two pages, 2^64 - 1 bytes or
/// none it is refused, counted once each, the pool's use and the arena's
/// count left at its three pages; with its size it gives all three back.
#[test]
fn a_block_goes_back_only_for_its_size() {
    let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
    let page = 64_u64 << 10;
    let mut setup = Setup::new(16, 64 << 20);
    let mut map = Map::new(&[], &[2 * page + 1], 0);
    assert!(setup.map(&mut map));
    assert_eq!(word(setup.title.used), 3 * page);
    for wrong in [4 * page, 2 * page, u64::MAX, 0] {
        map.set_size(0, wrong);
        let before = BREACHES.load(Ordering::Relaxed);
        setup.unmap(&mut map);
        assert_eq!(BREACHES.load(Ordering::Relaxed), before + 1, "{wrong:#x}");
        assert_eq!(word(setup.title.used), 3 * page, "{wrong:#x}");
        assert_eq!(setup.arena.held().0, 3 * page, "{wrong:#x}");
    }
    map.set_size(0, 2 * page + 1);
    setup.unmap(&mut map);
    assert_eq!(word(setup.title.used), 0);
    assert_eq!(setup.arena.held(), (0, 0));
    assert_eq!(setup.arena.free_pages(), 16);
}

/// A block of four pages, three committed, matches only a size of three
/// pages exactly, its committed bytes coming off; before, any size it had
/// room for matched, that size coming off, none for 2^64 - 1 bytes.
#[test]
fn a_block_matches_its_committed_pages() {
    let page = 64_u64 << 10;
    let (room, committed) = (4 * page, 3 * page);
    for (bytes, exact, old) in [
        (2 * page + 1, Some(3 * page), Some(3 * page)),
        (3 * page, Some(3 * page), Some(3 * page)),
        (4 * page, None, Some(4 * page)),
        (2 * page, None, Some(2 * page)),
        (u64::MAX, None, Some(0)),
        (0, None, Some(0)),
        (4 * page + 1, None, None),
    ] {
        assert_eq!(
            given_back(bytes, room, committed, true),
            exact,
            "{bytes:#x}"
        );
        assert_eq!(given_back(bytes, room, committed, false), old, "{bytes:#x}");
    }
}

/// A release past the pool's use stops it at none, counted once; before,
/// it wrapped the use to nearly 2^64 bytes.
#[test]
fn a_release_past_the_use_stops_at_none() {
    let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
    let page = 64_u64 << 10;
    let before = BREACHES.load(Ordering::Relaxed);
    assert_eq!(used_after(1, page, true), 0);
    assert_eq!(BREACHES.load(Ordering::Relaxed), before + 1);
    assert_eq!(used_after(3 * page, page, true), 2 * page);
    assert_eq!(used_after(1, page, false), u64::MAX - page + 2);
}
