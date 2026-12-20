//! The address map's own tests: what was kept from before the map, and
//! the map's writer and readers with copies of the tests' own.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use ravana_sys::section::Section;
use ravana_sys::vm::{self, Placement};
use ravana_watch::hooks::{self, BookHooks};
use ravana_watch::{mapping, notices, views};

use super::directory::{Directory, Run, SUB_PAGES, Spec, slot_words};
use super::legacy::{Directory as Before, to_place};
use super::live::{Live, Order, RING};
use super::map::{Change, Map, Piece, Shared, Shown, Views, spec_of};
use super::state::to_let_go;
use super::{
    FED_VALUE, LAST_PAGE, LOWEST_PAGE, PAGE, PART, READ_ONLY, VIEW_ELEMENTS, both_halves, halves,
    page_holders, part_words, store_entry, title_memory,
};
use crate::list::handoff::{Run as Ran, Side};
use crate::list::host::HostList;
use crate::memory::factory::{self, Kind};

/// An entry goes into the directory as one eight-byte store, its value
/// in the low half where programs read it first and the page's offset
/// in the high half, the entries beside it untouched; read back, it
/// gives the two again.
#[test]
fn entries_are_one_store() {
    let mut directory = [u64::MAX; 3];
    let at = directory[1..].as_mut_ptr().expose_provenance();
    unsafe { store_entry(at, 0x8000_0007, 0x0002_0000) };
    assert_eq!(directory, [u64::MAX, 0x0002_0000_8000_0007, u64::MAX]);
    assert_eq!(both_halves(0x8000_0007, 0x0002_0000), directory[1]);
    assert_eq!(halves(directory[1]), (0x8000_0007, 0x0002_0000));
}

/// On the card, with the debug layer when asked: a directory in the
/// card's memory the processor maps, where the card has it, tells the
/// processor, from its own copy, and the card, from its memory, the
/// same entries, written and one written again, the card's copied out
/// eight bytes each; the processor's reads never look at the card's
/// memory.
#[test]
fn directories_in_card_memory_read_alike() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let Some(directory) = Before::make(host, true) else {
        return;
    };
    let pages = [LOWEST_PAGE, LOWEST_PAGE + 1, 0x3_0000, LAST_PAGE - 1];
    for (number, &page) in (1_u32..).zip(&pages) {
        directory.write(page, number, number << 16);
    }
    directory.write(pages[1], 9 | READ_ONLY, 0x4_0000);
    let wanted: Vec<u64> = pages.iter().map(|&page| directory.eight(page)).collect();
    assert_eq!(
        wanted,
        [
            both_halves(1, 1 << 16),
            both_halves(9 | READ_ONLY, 0x4_0000),
            both_halves(3, 3 << 16),
            both_halves(4, 4 << 16),
        ]
    );
    let bytes = u64::try_from(pages.len() * 8).unwrap();
    let out = factory::make(host, Kind::ReadBack, bytes).unwrap();
    let mut list = HostList::fresh(host).unwrap();
    for (slot, &page) in (0_u64..).zip(&pages) {
        unsafe {
            list.list().CopyBufferRegion(
                &out.resource,
                slot * 8,
                &directory.buffer.resource,
                page * 8,
                8,
            );
        };
    }
    assert!(list.close().is_ok());
    Ran {
        sides: vec![Side {
            host: list,
            uploads: Vec::new(),
        }],
        order: vec![0],
    }
    .run(host);
    let read: Vec<u64> = (0..pages.len())
        .map(|slot| unsafe {
            std::ptr::with_exposed_provenance::<u64>(out.cpu + slot * 8).read_volatile()
        })
        .collect();
    assert_eq!(read, wanted);
    if directory.on_card() {
        let at = directory.buffer.cpu + usize::try_from(pages[3] * 8).unwrap();
        unsafe { store_entry(at, 0xDEAD, 0xBEEF) };
        assert_eq!(directory.eight(pages[3]), wanted[3]);
    }
    assert_eq!(crate::removal::layer_messages(host.device()), None);
}

/// The book views the test below keeps, as the platform's books would:
/// start and bytes.
static BOOK_VIEWS: Mutex<Vec<(usize, usize)>> = Mutex::new(Vec::new());

/// The parts of `[at, at + len)` the test's book views show.
fn book_runs(at: usize, len: usize, out: &mut Vec<(usize, usize)>) {
    let end = at.saturating_add(len);
    let views = BOOK_VIEWS.lock().unwrap_or_else(PoisonError::into_inner);
    for &(start, bytes) in views.iter() {
        let (from, to) = (at.max(start), end.min(start + bytes));
        if from < to {
            out.push((from, to));
        }
    }
}

/// Only committed memory the write log watches is title memory: a
/// write-watched page is, the same page committed without the watch is
/// not, nor is memory only reserved.
#[test]
fn title_memory_is_watched_and_committed() {
    let page = 64 << 10;
    let make = |kind: u32| vm::allocate(None, page, kind, 0x04, Placement::ANYWHERE).unwrap();
    let watched = make(0x20_3000);
    let plain = make(0x3000);
    let reserved = make(0x2000);
    let found = [watched, plain, reserved].map(|at| title_memory(at, page));
    for at in [watched, plain, reserved] {
        unsafe { vm::free(at, 0, 0x8000) }.unwrap();
    }
    assert_eq!(found, [true, false, false]);
}

/// Memory shown only by a book view gets a place, though Windows holds
/// only a placeholder there, as the spec's directory takes book views
/// for committed memory; a placeholder no view shows gets none.
#[test]
fn book_views_get_a_place() {
    let page = 64 << 10;
    hooks::install_books(BookHooks {
        make_real: |_, _| false,
        make_real_for_fault: |_, _| false,
        read: |_, _| 0,
        runs: book_runs,
    });
    let section = 1 << 42;
    views::section_made(section, Arc::new(Section::new(page).unwrap()), true);
    let high = Placement {
        lowest: 1 << 32,
        highest: (1 << 40) - 1,
        alignment: 0,
        top_down: false,
    };
    let shown = vm::reserve_placeholder(page, high).unwrap();
    let bare = vm::reserve_placeholder(page, high).unwrap();
    BOOK_VIEWS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push((shown, page));
    {
        let _change = mapping::change_begins();
        notices::remapped(shown, page);
        notices::view_mapped(shown, page, section, 0);
    }
    let readable = vm::readable(shown, 1);
    let found = [title_memory(shown, page), title_memory(bare, page)];
    BOOK_VIEWS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clear();
    for at in [shown, bare] {
        notices::freed(at, 0);
        unsafe { vm::free(at, 0, 0x8000) }.unwrap();
    }
    views::section_gone(section);
    assert!(!readable);
    assert_eq!(found, [true, false]);
}

/// Spec 02 3.7.6's bounds on faults, with pages of our own: of 300
/// pages none placed, 128 go on in a frame; with 2,000 placed before
/// only 48, and with 2,048 none; pages already placed always go on,
/// as they are only brought up to date.
#[test]
fn faults_take_places_within_their_bounds() {
    let pages: Vec<u64> = (0x100..0x100 + 300).collect();
    assert_eq!(to_place(&pages, |_| false, 0).len(), 128);
    assert_eq!(to_place(&pages, |_| false, 2_000).len(), 48);
    assert_eq!(to_place(&pages, |_| false, 2_048), Vec::<u64>::new());
    let placed = to_place(&pages, |page| page % 2 == 0, 2_048);
    assert_eq!(placed.len(), 150);
    assert!(placed.iter().all(|page| page % 2 == 0));
}

/// A page the fed heap or the allotments hold whole, or one buffer
/// object fills, has one copy, and one nothing holds none; two objects
/// in it have two, and a part of the fed heap has one of its own, the
/// objects inside that part counted with it.
#[test]
fn pages_count_the_copies_that_answer_them() {
    let page = (0x40 * PAGE, 0x41 * PAGE);
    let (start, end) = page;
    let half = start + PAGE / 2;
    let fed_from =
        |from: u64| move |at: u64, bytes: u64| at >= from && at + bytes <= from + (1 << 30);
    let unfed = |_: u64, _: u64| false;
    let unallotted = |_: u64| false;
    assert_eq!(page_holders(page, fed_from(0), unallotted, Vec::new), 1);
    assert_eq!(page_holders(page, unfed, |at| at >= start, Vec::new), 1);
    assert_eq!(page_holders(page, unfed, unallotted, Vec::new), 0);
    let whole = || vec![(start - PAGE, end + PAGE)];
    assert_eq!(page_holders(page, unfed, unallotted, whole), 1);
    let two = || vec![(start, start + 256), (start + 256, end)];
    assert_eq!(page_holders(page, unfed, unallotted, two), 2);
    let inside = || vec![(half, half + 512)];
    assert_eq!(page_holders(page, fed_from(half), unallotted, inside), 1);
    let beside = || vec![(start, start + 512), (half, half + 512)];
    assert_eq!(page_holders(page, fed_from(half), unallotted, beside), 2);
}

/// The run of the tests' maps.
const TEST_RUN: u32 = 4096;

/// The pages the tests' directories hold.
const TEST_PAGES: u64 = 1 << 16;

/// A copy of the tests' own: its serial, range and whether a window.
#[derive(Debug)]
struct Fake {
    /// Its serial.
    serial: u64,
    /// Its first byte.
    start: u64,
    /// Its bytes.
    length: u64,
    /// Whether it is a window.
    window: bool,
}

impl Shown for Fake {
    fn serial(&self) -> u64 {
        self.serial
    }

    fn range(&self) -> (u64, u64) {
        (self.start, self.length)
    }

    fn window(&self) -> bool {
        self.window
    }
}

/// What each value of a test's map shows last: the serial and part of
/// its copy, none for nothing.
#[derive(Debug, Default)]
struct Shows(
    /// What each value shows last.
    HashMap<u32, Option<(u64, u32)>>,
);

impl Views<Fake> for Shows {
    fn show(&mut self, value: u32, shown: Option<(&Fake, u32)>) {
        self.0
            .insert(value, shown.map(|(copy, part)| (copy.serial, part)));
    }
}

/// An order of the tests' own.
fn order() -> &'static Order {
    Box::leak(Box::new(Order::new()))
}

/// A map of the tests' own over a directory of the processor's side
/// alone, its values waiting for the lists of `order`.
fn test_map(order: &'static Order) -> Map<Fake> {
    let directory = Directory::bare(TEST_PAGES, TEST_RUN / 8);
    Map::new(Arc::new(Shared::new(directory, TEST_RUN, 0)), order)
}

/// A copy of serial `serial` over `[start, start + length)`, no window.
fn fake(serial: u64, start: u64, length: u64) -> Arc<Fake> {
    Arc::new(Fake {
        serial,
        start,
        length,
        window: false,
    })
}

/// Pieces of `(from, to, copy)` in a page.
fn cut(parts: &[(u32, u32, Option<&Arc<Fake>>)]) -> Vec<Piece<Fake>> {
    parts
        .iter()
        .map(|&(from, to, copy)| Piece {
            from,
            to,
            copy: copy.map(Arc::clone),
        })
        .collect()
}

/// The page `page`'s one piece, `copy` answering it all.
fn whole(copy: &Arc<Fake>) -> Vec<Piece<Fake>> {
    cut(&[(0, 1 << 16, Some(copy))])
}

/// A copy over three whole pages reads through one value: each page's
/// entry names it with the page's offset in the copy, read-only; ranges
/// inside it are exact, one reaching a page it does not place is not.
#[test]
fn whole_pages_read_through_one_value() {
    let mut map = test_map(order());
    let mut shows = Shows::default();
    let first = 0x100;
    let copy = fake(7, first * PAGE, 3 * PAGE);
    for page in first..first + 3 {
        assert_eq!(map.place(page, &whole(&copy), &mut shows), Change::Written);
    }
    let shared = Arc::clone(map.shared());
    let (value, offset) = shared.entry(first + 2);
    assert_ne!(value & !READ_ONLY, 0);
    assert_ne!(value & READ_ONLY, 0);
    assert_eq!(offset, u32::try_from(2 * PAGE).unwrap());
    assert_eq!(shared.entry(first).0, value);
    assert_eq!(shows.0[&(value & !READ_ONLY)], Some((7, 0)));
    assert!(shared.exact(first * PAGE, 3 * PAGE));
    assert!(shared.exact(first * PAGE + 100, PAGE));
    assert!(!shared.exact(first * PAGE, 3 * PAGE + 1));
    assert!(!shared.exact((first + 3) * PAGE, 4));
    assert_eq!(map.place(first, &whole(&copy), &mut shows), Change::Same);
}

/// Two copies in one page split it: its entry takes a split value whose
/// slot names both, each sub-page reading through its own, and whose
/// views, with the entry's offset, are the first piece's, as a program
/// reading the entry alone read the page before; ranges in either copy
/// are exact, one across both is not.
#[test]
fn two_copies_split_a_page() {
    let mut map = test_map(order());
    let mut shows = Shows::default();
    let page = 0x200;
    let start = page * PAGE;
    let below = fake(1, start - 0x1000, 0x9000);
    let above = fake(2, start + 0x8000, 0x10_0000);
    let pieces = cut(&[(0, 0x8000, Some(&below)), (0x8000, 1 << 16, Some(&above))]);
    assert_eq!(map.place(page, &pieces, &mut shows), Change::Written);
    let shared = Arc::clone(map.shared());
    let (value, offset) = shared.entry(page);
    assert!(value & !READ_ONLY >= shared.split_first);
    assert_eq!(offset, 0x1000);
    let slot = shared
        .directory
        .slot((value & !READ_ONLY) - shared.split_first)
        .unwrap();
    let named = slot.values();
    assert_eq!(named.len(), 2);
    assert_eq!(shows.0[&(value & !READ_ONLY)], Some((1, 0)));
    assert_eq!(shows.0[&(named[0] & !READ_ONLY)], Some((1, 0)));
    assert_eq!(shows.0[&(named[1] & !READ_ONLY)], Some((2, 0)));
    assert!(shared.exact(start, 0x100));
    assert!(shared.exact(start + 0x7FF0, 0x10));
    assert!(shared.exact(start + 0x8000, 0x8000));
    assert!(!shared.exact(start + 0x7FF0, 0x20));
    assert!(!shared.exact(start, PAGE));
    assert_eq!(slot.holding(0, 2047), Some(named[0]));
    assert_eq!(slot.holding(2048, 4095), Some(named[1]));
    assert_eq!(map.place(page, &pieces, &mut shows), Change::Same);
}

/// On the card a split slot is its 16 entries, then a nibble a sub-page,
/// sub-page `s` at bits `4 * (s % 8)` of dword `s / 8` past the entries:
/// the copies' offsets wrap where they start inside the page.
#[test]
fn split_slots_lie_on_the_card_as_said() {
    let reading = vec![
        (0, 0x10, Some((5 | READ_ONLY, 0x40))),
        (0x10, 0x8000, None),
        (0x8000, 1 << 16, Some((9, 0_u32.wrapping_sub(0x8000)))),
    ];
    let (spec, designated) = spec_of(&reading).unwrap();
    assert_eq!(designated, (5 | READ_ONLY, 0x40));
    assert_eq!(
        spec.copies,
        [(0, 0), (5 | READ_ONLY, 0x40), (9, 0xFFFF_8000)]
    );
    let words = slot_words(&spec);
    assert_eq!(words.len(), 272);
    assert_eq!(words[1], both_halves(5 | READ_ONLY, 0x40));
    assert_eq!(words[2], both_halves(9, 0xFFFF_8000));
    let nibble = |sub: usize| {
        let dword =
            u32::try_from(words[16 + sub / 16] >> (sub / 8 % 2 * 32) & 0xFFFF_FFFF).unwrap();
        dword >> (sub % 8 * 4) & 0xF
    };
    assert_eq!(nibble(0), 1);
    assert_eq!(nibble(1), 0);
    assert_eq!(nibble(2047), 0);
    assert_eq!(nibble(2048), 2);
    assert_eq!(nibble(4095), 2);
}

/// A sub-page holding bytes of two copies reads the one holding its
/// first byte and is never exact, though every other sub-page is.
#[test]
fn mixed_sub_pages_are_never_exact() {
    let mut map = test_map(order());
    let mut shows = Shows::default();
    let page = 0x400;
    let start = page * PAGE;
    let below = fake(1, start, 0x8008);
    let above = fake(2, start + 0x8008, 0x7FF8);
    let pieces = cut(&[(0, 0x8008, Some(&below)), (0x8008, 1 << 16, Some(&above))]);
    map.place(page, &pieces, &mut shows);
    let shared = map.shared();
    assert!(shared.exact(start + 0x7FF0, 0x10));
    assert!(!shared.exact(start + 0x8000, 4));
    assert!(!shared.exact(start + 0x8008, 8));
    assert!(shared.exact(start + 0x8010, 0x10));
    assert_eq!(map.take_counts().mixed, 1);
}

/// A split slot names 15 copies at most: the pieces of a sixteenth and
/// seventeenth read nothing, counted, and their values go back.
#[test]
fn a_split_page_names_fifteen_copies_at_most() {
    let mut map = test_map(order());
    let mut shows = Shows::default();
    let page = 0x500;
    let start = page * PAGE;
    let copies: Vec<Arc<Fake>> = (0..17)
        .map(|index| fake(100 + index, start + index * 0x800, 0x800))
        .collect();
    let parts: Vec<(u32, u32, Option<&Arc<Fake>>)> = (0_u32..)
        .zip(&copies)
        .map(|(index, copy)| (index * 0x800, (index + 1) * 0x800, Some(copy)))
        .chain([(17 * 0x800, 1 << 16, None)])
        .collect();
    map.place(page, &cut(&parts), &mut shows);
    let counts = map.take_counts();
    assert_eq!(counts.crowded, 2);
    let shared = map.shared();
    assert!(shared.exact(start + 14 * 0x800, 0x800));
    assert!(!shared.exact(start + 15 * 0x800, 4));
    assert!(!shared.exact(start + 16 * 0x800, 4));
    assert_eq!(map.figures().2, 15);
}

/// A retired value waits for every list live at its retirement, one that
/// joined the same epoch after it too, until the epoch moves on; one that
/// joins later holds nothing. Once the earlier lists have run, the value
/// shows nothing, is free, and is given again, the readers told.
#[test]
fn values_wait_for_the_lists_live_at_their_retirement() {
    let order = order();
    let mut map = test_map(order);
    let mut shows = Shows::default();
    let page = 0x600;
    let first = fake(1, page * PAGE, PAGE);
    let mut earlier = Live::default();
    earlier.begin_in(order);
    map.place(page, &whole(&first), &mut shows);
    let value = map.shared().entry(page).0 & !READ_ONLY;
    assert_eq!(
        map.place(page, &cut(&[(0, 1 << 16, None)]), &mut shows),
        Change::Cleared
    );
    let mut same = Live::default();
    same.begin_in(order);
    map.settle(&mut shows);
    assert_eq!(map.figures().1, 1);
    assert_eq!(shows.0[&value], Some((1, 0)));
    let mut later = Live::default();
    later.begin_in(order);
    let reuses = map.shared().reuses();
    earlier.end();
    map.settle(&mut shows);
    assert_eq!(map.figures().1, 1);
    same.end();
    map.settle(&mut shows);
    assert!(later.is_live());
    assert_eq!(map.figures().1, 0);
    assert_eq!(shows.0[&value], None);
    assert_eq!(map.shared().reuses(), reuses + 1);
    let second = fake(2, page * PAGE, PAGE);
    map.place(page, &whole(&second), &mut shows);
    assert_eq!(map.shared().entry(page).0 & !READ_ONLY, value);
    assert_eq!(shows.0[&value], Some((2, 0)));
    later.end();
    let mut again = Live::default();
    again.begin_in(order);
    drop(again);
    assert_eq!(order.lists(), 0);
}

/// The order moves on only into a place no list holds: a list live 64
/// epochs back keeps it where it is, and its epoch stays the oldest live.
#[test]
fn the_order_moves_on_only_into_free_places() {
    let order = order();
    let mut held = Live::default();
    held.begin_in(order);
    for _ in 1..RING {
        assert!(order.advance());
    }
    assert_eq!(order.epoch(), RING - 1);
    assert!(!order.advance());
    assert_eq!(order.oldest_live(), 0);
    held.end();
    assert_eq!(order.oldest_live(), RING);
    assert!(order.advance());
    let mut late = Live::default();
    late.begin_in(order);
    assert!(late.is_live());
    assert_eq!(order.oldest_live(), RING);
}

/// Entries follow the copies that answer: a page answered by a copy made
/// again reads through the new copy's value, the old one retired; one
/// nothing answers any more is cleared.
#[test]
fn entries_follow_the_copies_that_answer() {
    let mut map = test_map(order());
    let mut shows = Shows::default();
    let page = 0x700;
    let old = fake(1, page * PAGE, PAGE);
    let new = fake(2, page * PAGE, PAGE);
    map.place(page, &whole(&old), &mut shows);
    let before = map.shared().entry(page).0;
    assert_eq!(map.place(page, &whole(&new), &mut shows), Change::Written);
    let after = map.shared().entry(page).0;
    assert_ne!(before, after);
    assert_eq!(shows.0[&(after & !READ_ONLY)], Some((2, 0)));
    assert_eq!(map.take_counts().retired, 1);
    assert_eq!(
        map.place(page, &cut(&[(0, 1 << 16, None)]), &mut shows),
        Change::Cleared
    );
    assert_eq!(map.shared().entry(page), (0, 0));
    assert!(!map.has(page));
}

/// Pages below 4 GiB take places as any other, the fed heap's place at
/// 0xe0000000 among them; the directory's last page never does.
#[test]
fn pages_below_4_gib_take_places() {
    let mut map = test_map(order());
    let mut shows = Shows::default();
    let page = 0xe000;
    assert!(page < LOWEST_PAGE);
    let copy = fake(1, page * PAGE, PAGE);
    assert_eq!(map.place(page, &whole(&copy), &mut shows), Change::Written);
    assert!(map.shared().exact(page * PAGE, PAGE));
    let last = TEST_PAGES - 1;
    let end = fake(2, last * PAGE, PAGE);
    assert_eq!(map.place(last, &whole(&end), &mut shows), Change::Same);
    assert_eq!(LAST_PAGE, super::ENTRIES - 1);
}

/// The fed heap's first part reads through value 1, a page placed before
/// the fed heap was known moved there, its other value retired; a range
/// inside it is exact with no page looked at; its value is never retired.
#[test]
fn the_fed_heap_reads_through_value_one() {
    let mut map = test_map(order());
    let mut shows = Shows::default();
    let start = 0xe000 * PAGE;
    let fed = fake(9, start, 8 * PAGE);
    map.place(0xe000, &whole(&fed), &mut shows);
    let early = map.shared().entry(0xe000).0 & !READ_ONLY;
    assert_ne!(early, FED_VALUE);
    map.set_fed(9);
    map.place(0xe000, &whole(&fed), &mut shows);
    assert_eq!(map.shared().entry(0xe000).0 & !READ_ONLY, FED_VALUE);
    assert!(map.part(early).is_none());
    assert_eq!(shows.0[&FED_VALUE], Some((9, 0)));
    for page in 0xe000..0xe008 {
        map.place(page, &whole(&fed), &mut shows);
    }
    assert!(map.fed_named());
    assert_eq!(map.shared().entry(0xe003).0 & !READ_ONLY, FED_VALUE);
    assert!(!map.shared().exact(start + 8 * PAGE, 4));
    map.publish_fed(start, 8 * PAGE);
    assert_eq!(map.shared().fed(), Some((start, 8 * PAGE)));
    assert!(map.shared().exact(start + 3, 7 * PAGE));
    map.unplace(FED_VALUE, &mut shows);
    assert_eq!(map.shared().entry(0xe003).0 & !READ_ONLY, FED_VALUE);
}

/// A copy past 512 MiB takes a value for each 512 MiB of it, each view
/// of 2^27 words at most, the last of what is left; a page across two
/// parts reads each through its own, and a range across them is not
/// exact.
#[test]
fn large_copies_take_a_value_each_512_mib() {
    assert_eq!(VIEW_ELEMENTS, 1 << 27);
    assert_eq!(PART, 512 << 20);
    let length = 2 * PART + 0x1_0000;
    assert_eq!(part_words(0, length, length, 0), (0, 1 << 27));
    assert_eq!(part_words(0, length, length, 1), (1 << 27, 1 << 27));
    assert_eq!(part_words(0, length, length, 2), (2 << 27, 0x4000));
    assert_eq!(part_words(0x100, 0x1_0000, 6, 0), (0x40, 2));
    assert_eq!(part_words(0, 4, 6, 0), (0, 1));
    let mut map = test_map(order());
    let mut shows = Shows::default();
    let start = 0x10 * PAGE + 0x8000;
    let copy = fake(3, start, length);
    let across = (start + PART) / PAGE;
    map.place(across, &whole(&copy), &mut shows);
    let (value, _) = map.shared().entry(across);
    assert!(value & !READ_ONLY >= map.shared().split_first);
    let parts: Vec<Option<(u64, u32)>> = map
        .shared()
        .directory
        .slot((value & !READ_ONLY) - map.shared().split_first)
        .unwrap()
        .values()
        .iter()
        .map(|&named| shows.0[&(named & !READ_ONLY)])
        .collect();
    assert_eq!(parts, [Some((3, 0)), Some((3, 1))]);
    assert!(map.shared().exact(start + PART - 0x100, 0x100));
    assert!(map.shared().exact(start + PART, 0x100));
    assert!(!map.shared().exact(start + PART - 4, 8));
}

/// Opening a copy to stores writes its pages again without the read-only
/// bit, and pages placed after take none either; a window never carries
/// it.
#[test]
fn opened_copies_take_stores() {
    let mut map = test_map(order());
    let mut shows = Shows::default();
    let copy = fake(4, 0x800 * PAGE, 2 * PAGE);
    map.place(0x800, &whole(&copy), &mut shows);
    assert_ne!(map.shared().entry(0x800).0 & READ_ONLY, 0);
    assert!(map.open(4, &mut shows));
    assert!(!map.open(4, &mut shows));
    assert_eq!(map.shared().entry(0x800).0 & READ_ONLY, 0);
    map.place(0x801, &whole(&copy), &mut shows);
    assert_eq!(map.shared().entry(0x801).0 & READ_ONLY, 0);
    let window = Arc::new(Fake {
        serial: 5,
        start: 0x900 * PAGE,
        length: PAGE,
        window: true,
    });
    map.place(0x900, &whole(&window), &mut shows);
    assert_eq!(map.shared().entry(0x900).0 & READ_ONLY, 0);
}

/// A value let go leaves every page naming it: a whole page is cleared,
/// a split page keeps its other copy; the values of copies' parts are
/// told with their last use and whether a window.
#[test]
fn values_let_go_leave_their_pages() {
    let mut map = test_map(order());
    let mut shows = Shows::default();
    let page = 0xA00;
    let start = page * PAGE;
    let big = fake(1, start - PAGE, PAGE + 0x8000);
    let small = fake(2, start + 0x8000, 0x8000);
    map.place(page - 1, &whole(&big), &mut shows);
    let pieces = cut(&[(0, 0x8000, Some(&big)), (0x8000, 1 << 16, Some(&small))]);
    map.place(page, &pieces, &mut shows);
    let value = map.shared().entry(page - 1).0 & !READ_ONLY;
    assert_eq!(map.parts().len(), 2);
    map.unplace(value, &mut shows);
    assert!(!map.has(page - 1));
    assert!(map.has(page));
    assert!(!map.shared().exact(start, 4));
    assert!(map.shared().exact(start + 0x8000, 0x8000));
    assert_eq!(map.parts().len(), 1);
}

/// Readers take no lock and are never wrong while a writer changes pages
/// under them: a range one copy holds in every state is exact whenever
/// the answer is yes, and one across two copies never is, as the page
/// turns between two split states, its values retired and given again.
#[test]
fn readers_stay_right_while_writers_change_pages() {
    let order = order();
    let map = Arc::new(Mutex::new(test_map(order)));
    let shared = Arc::clone(map.lock().unwrap().shared());
    let page = 0xB00;
    let start = page * PAGE;
    let low = fake(1, start, 0x8000);
    let highs = [
        fake(2, start + 0x8000, 0x8000),
        fake(3, start + 0x8000, 0x8000),
    ];
    let stop = Arc::new(AtomicBool::new(false));
    let yes = Arc::new(AtomicU64::new(0));
    let writer = {
        let (map, stop) = (Arc::clone(&map), Arc::clone(&stop));
        let low = Arc::clone(&low);
        let highs = highs.clone();
        std::thread::spawn(move || {
            let mut shows = Shows::default();
            let mut turn = 0;
            while !stop.load(Ordering::Relaxed) {
                let high = &highs[turn % 2];
                let pieces = cut(&[(0, 0x8000, Some(&low)), (0x8000, 1 << 16, Some(high))]);
                let mut map = map.lock().unwrap();
                map.place(page, &pieces, &mut shows);
                map.settle(&mut shows);
                turn += 1;
            }
            turn
        })
    };
    let readers: Vec<_> = (0..3)
        .map(|_| {
            let (shared, stop, yes) = (Arc::clone(&shared), Arc::clone(&stop), Arc::clone(&yes));
            std::thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    assert!(!shared.exact(start + 0x7FF0, 0x20));
                    assert!(!shared.exact(start, PAGE));
                    if shared.exact(start, 0x100) {
                        yes.fetch_add(1, Ordering::Relaxed);
                    }
                }
            })
        })
        .collect();
    let held = map.lock().unwrap();
    let blocked = (0..1000).all(|_| !shared.exact(start + 0x7FF0, 0x20));
    drop(held);
    std::thread::sleep(std::time::Duration::from_millis(300));
    stop.store(true, Ordering::Relaxed);
    let turns = writer.join().unwrap();
    for reader in readers {
        reader.join().unwrap();
    }
    assert!(blocked);
    assert!(turns > 10);
    assert!(yes.load(Ordering::Relaxed) > 0);
}

/// A split slot with more runs than the processor keeps keeps the first
/// 63 and a last one to the page's end, mixed, so no range there is
/// exact; the card's nibbles keep every run.
#[test]
fn runs_past_the_slot_are_never_exact() {
    let directory = Directory::bare(4, 1);
    let runs: Vec<Run> = (0_u16..80)
        .map(|index| Run {
            first: index * 2,
            last: if index == 79 { 4095 } else { index * 2 + 1 },
            index: u8::try_from(index % 2 + 1).unwrap(),
            mixed: false,
        })
        .collect();
    let spec = Spec {
        copies: vec![(0, 0), (2, 0), (3, 0)],
        runs,
    };
    directory.write_slot(0, &spec);
    let slot = directory.slot(0).unwrap();
    assert_eq!(slot.holding(0, 1), Some(2));
    assert_eq!(slot.holding(122, 123), Some(3));
    assert_eq!(slot.holding(124, 125), Some(2));
    assert_eq!(slot.holding(124, 126), None);
    assert_eq!(slot.holding(126, 127), None);
    assert_eq!(slot.holding(4000, 4000), None);
    let words = slot_words(&spec);
    assert_eq!(words[16 + 160 / 16] & 0xF, 2);
    assert_eq!(SUB_PAGES, 4096);
}

/// Once a second the sweep lets go of the windows unused for 30 seconds,
/// and while fewer than a thirty-second of the run's values are spare, of
/// those unused longest, none used in the last two seconds, until a
/// sixteenth are, each let go coming spare.
#[test]
fn the_sweep_lets_go_of_idle_windows_and_old_values() {
    let parts = [
        (10, 5, true),
        (11, 50, true),
        (12, 1, false),
        (13, 3, false),
        (14, 40, false),
    ];
    assert_eq!(to_let_go(&parts, 60, 1000, 4096), (vec![10], 1));
    assert_eq!(to_let_go(&parts, 20, 1000, 4096), (vec![], 0));
    assert_eq!(to_let_go(&parts, 60, 1, 64), (vec![10], 1));
    assert_eq!(to_let_go(&parts, 60, 0, 64), (vec![10, 12, 13, 14], 1));
    assert_eq!(to_let_go(&parts, 41, 0, 64), (vec![10, 12, 13], 1));
}

/// A page told what it reads: the page, the serials and bounds of the
/// copies it reads through, whether told once stored, and its entry's
/// value then.
type Told = (u64, Vec<(u64, u32, u32)>, bool, u32);

/// What a test's map told of its pages, with the entry each page had as
/// it was told.
#[derive(Debug)]
struct Tells {
    /// The map's readers' side, to read an entry as it stood.
    shared: Arc<Shared>,
    /// Each page told, in order.
    told: Vec<Told>,
}

impl Views<Fake> for Tells {
    /// Shows nothing: the test reads what pages read.
    fn show(&mut self, _value: u32, _shown: Option<(&Fake, u32)>) {}

    /// Keeps what page `page` was told to read, and its entry then.
    fn reads(&mut self, page: u64, pieces: &[(Arc<Fake>, u32, u32)], stored: bool) {
        let read = pieces
            .iter()
            .map(|(copy, from, to)| (copy.serial, *from, *to))
            .collect();
        let (value, _) = self.shared.entry(page);
        self.told.push((page, read, stored, value & !READ_ONLY));
    }
}

/// Before a page's entry is stored the map tells the copies it will read
/// through, the entry still as it was, and once stored those it reads,
/// the entry new: one copy, then a split page's two with their bounds,
/// then, as one is let go, the other alone; a page placed as it reads
/// tells nothing, and one cleared tells no copy either side of its store.
#[test]
fn pages_tell_their_copies_around_the_store() {
    let mut map = test_map(order());
    let mut tells = Tells {
        shared: Arc::clone(map.shared()),
        told: Vec::new(),
    };
    let page = 0xB00;
    let start = page * PAGE;
    let one = fake(3, start, PAGE);
    map.place(page, &whole(&one), &mut tells);
    let first = map.shared().entry(page).0 & !READ_ONLY;
    assert_ne!(first, 0);
    let all = vec![(3, 0, 1 << 16)];
    assert_eq!(
        tells.told,
        [(page, all.clone(), false, 0), (page, all, true, first)]
    );
    tells.told.clear();
    assert_eq!(map.place(page, &whole(&one), &mut tells), Change::Same);
    assert_eq!(tells.told, [] as [Told; 0]);
    let below = fake(1, start - 0x1000, 0x9000);
    let above = fake(2, start + 0x8000, 0x10_0000);
    let pieces = cut(&[(0, 0x8000, Some(&below)), (0x8000, 1 << 16, Some(&above))]);
    map.place(page, &pieces, &mut tells);
    let split = map.shared().entry(page).0 & !READ_ONLY;
    assert!(split >= map.shared().split_first);
    let both = vec![(1, 0, 0x8000), (2, 0x8000, 1 << 16)];
    assert_eq!(
        tells.told,
        [
            (page, both.clone(), false, first),
            (page, both, true, split)
        ]
    );
    tells.told.clear();
    let low = map
        .shared()
        .directory
        .slot(split - map.shared().split_first)
        .unwrap()
        .values()[0]
        & !READ_ONLY;
    map.unplace(low, &mut tells);
    let left = map.shared().entry(page).0 & !READ_ONLY;
    let rest = vec![(2, 0x8000, 1 << 16)];
    assert_eq!(
        tells.told,
        [(page, rest.clone(), false, split), (page, rest, true, left)]
    );
    tells.told.clear();
    assert_eq!(
        map.place(page, &cut(&[(0, 1 << 16, None)]), &mut tells),
        Change::Cleared
    );
    assert_eq!(
        tells.told,
        [(page, vec![], false, left), (page, vec![], true, 0)]
    );
}
