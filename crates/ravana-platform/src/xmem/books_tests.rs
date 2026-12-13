use std::time::Duration;

use super::books::{self, Kinds, Touch, kinds_of};
use super::groups::{self, Asked, asked_of, lift_from, pressed_after};
use super::tests::{
    COMMITTED, RESERVED, allocate, free, map_at, peek, placeholder, pointer, poke, release, state,
    unmap, view_len,
};
use super::{PAGE, arrange, map, pages, views, virt, write};
use crate::testing::serial;

/// Maps `numbers` at `at` as the game's mapping call does with its views
/// kept in the books; whether it worked.
fn map_in_books(at: usize, numbers: &[u64]) -> bool {
    let list: Vec<usize> = numbers
        .iter()
        .map(|&number| usize::try_from(number).unwrap())
        .collect();
    !unsafe { map::map_pages(pointer(at), list.len(), list.as_ptr(), true) }.is_null()
}

/// Whether the view the book has at `at` is kept only in the books.
fn in_books(at: usize) -> bool {
    views::hold().views.get(&at).is_some_and(|view| view.book)
}

/// A page-mapping copy with its views kept in the books.
fn copy_in_books(to: usize, from: usize, len: usize) -> bool {
    map::copy_locked(to as u64, from as u64, len as u64, false, true)
}

/// A GPU read of `len` bytes at `at` from book views, into a buffer of
/// `0xEE` bytes: whether it was served, the bytes it covered, the buffer.
fn read(at: usize, len: usize) -> (bool, usize, Vec<u8>) {
    let mut out = vec![0xEE_u8; len];
    let (served, covered) = books::read(at, &mut out);
    (served, covered, out)
}

/// The book-view runs of `[at, at + len)`.
fn runs(at: usize, len: usize) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    books::runs(at, len, &mut out);
    out
}

/// `value` as a byte.
fn byte(value: usize) -> u8 {
    u8::try_from(value).unwrap()
}

/// The dword at `at`.
fn peek_word(at: usize) -> u32 {
    let word: *const u32 = std::ptr::with_exposed_provenance(at);
    unsafe { word.read_volatile() }
}

/// Writes the dword `value` at `at`.
fn poke_word(at: usize, value: u32) {
    let word: *mut u32 = std::ptr::with_exposed_provenance_mut(at);
    unsafe { word.write_volatile(value) };
}

/// The switches' texts: book views of copies by default, as the launcher
/// set; one mapping thread by default, eight for text that is no number.
#[test]
fn switch_texts() {
    let copies = Kinds {
        pool: false,
        copies: true,
    };
    assert_eq!(kinds_of(None), copies);
    assert_eq!(kinds_of(Some("copies")), copies);
    assert_eq!(
        kinds_of(Some("1")),
        Kinds {
            pool: true,
            copies: true
        }
    );
    assert_eq!(
        kinds_of(Some(" pool ")),
        Kinds {
            pool: true,
            copies: false
        }
    );
    assert!(!kinds_of(Some("0")).any() && !kinds_of(Some("yes")).any());
    assert_eq!(asked_of(None), Asked::Threads(1));
    assert_eq!(asked_of(Some("auto")), Asked::Auto);
    assert_eq!(asked_of(Some("4")), Asked::Threads(4));
    assert_eq!(asked_of(Some("99")), Asked::Threads(32));
    assert_eq!(asked_of(Some("0")), Asked::Threads(1));
    assert_eq!(asked_of(Some("many")), Asked::Threads(8));
}

/// Case 8.5.9: over a 250 ms window, idle turns busy above 62.5 ms and
/// busy stays busy above 12.5 ms; 5 ms of 4 s is idle.
#[test]
fn mapping_pressure() {
    let ms = Duration::from_millis;
    assert!(!pressed_after(ms(60), ms(250), false));
    assert!(pressed_after(ms(70), ms(250), false));
    assert!(pressed_after(ms(15), ms(250), true));
    assert!(!pressed_after(ms(12), ms(250), true));
    assert!(!pressed_after(ms(5), ms(4_000), false));
}

/// Case 8.5.2: a 4-page 32-bit placeholder is a 32-bit reservation; pages
/// arranged for their addresses before they are mapped hold the slices of
/// their addresses, and pages mapped once are no longer fresh to move.
#[test]
fn the_32_bit_heap_in_address_order() {
    let _serial = serial();
    let base = unsafe {
        virt::virtual_alloc(
            std::ptr::null_mut(),
            4 * PAGE,
            0x2000 | 0x2040_0000,
            3 | 4,
            1,
        )
    }
    .addr();
    assert_eq!(virt::reservation_32(base, 4 * PAGE), Some((base, 4 * PAGE)));
    let numbers = allocate(4);
    arrange::arrange(base + 2 * PAGE, &numbers[..2]);
    assert!(map_at(base + 2 * PAGE, &numbers[..2]));
    arrange::arrange(base, &numbers[2..]);
    assert!(map_at(base, &numbers[2..]));
    let indexes = || -> Vec<usize> {
        pages::lookup(&numbers)
            .into_iter()
            .map(|slice| slice.unwrap().index)
            .collect()
    };
    assert_eq!(indexes(), vec![2, 3, 0, 1]);
    arrange::arrange(base, &numbers[..2]);
    assert_eq!(indexes(), vec![2, 3, 0, 1]);
    release(base, 4);
    free(&numbers);
}

/// Case 8.5.10: a scatter in groups maps as one call a page does, a
/// repeated address cuts its group so the later page wins, and a number
/// no page has fails and unmaps its address; copies in groups read what
/// an earlier copy of the list put in place, and unaligned ones are left
/// to the copy one by one.
#[test]
fn groups_map_as_single_pages_do() {
    let _serial = serial();
    let count = 130;
    let numbers = allocate(count);
    let base = placeholder(count);
    let mut values = vec![0_u32; count];
    for round in 0..3 {
        let addresses: Vec<usize> = (0..count)
            .map(|page| base + ((page + 7 * round) % count) * PAGE)
            .collect();
        assert!(groups::scatter(&addresses, &numbers));
        for (page, &address) in addresses.iter().enumerate() {
            assert_eq!(
                peek_word(address),
                values[page],
                "round {round} page {page}"
            );
            values[page] = u32::try_from(round * 1_000 + page).unwrap();
            poke_word(address, values[page]);
        }
    }
    let spots = placeholder(3);
    assert!(groups::scatter(
        &[spots, spots + PAGE, spots],
        &numbers[..3]
    ));
    assert_eq!(peek_word(spots), values[2]);
    assert!(!groups::scatter(&[spots + 2 * PAGE], &[0x10]));
    assert_eq!(state(spots + 2 * PAGE), RESERVED);
    let (first, second) = (placeholder(2), placeholder(2));
    assert_eq!(
        groups::copy_many(&[(first, base, 2 * PAGE), (second, first, 2 * PAGE)]),
        Some(true)
    );
    assert_eq!(peek_word(second + PAGE), peek_word(base + PAGE));
    assert_eq!(groups::copy_many(&[(first + 1, base, PAGE)]), None);
    for (at, pages) in [(base, count), (spots, 3), (first, 2), (second, 2)] {
        release(at, pages);
    }
    free(&numbers);
}

/// Case 8.6.1: views kept in the books by the game's own mapping calls
/// show nothing on the host until touched; a read faults and makes the
/// whole view real; one unmapped untouched never was; the parts of a cut
/// one stay in the books; asking makes one real once, and the console's
/// query makes the view it asks about real.
#[test]
fn views_kept_by_the_games_mapping_calls() {
    let _serial = serial();
    books::install();
    let numbers = allocate(3);
    let (a, b, c, d) = (
        placeholder(3),
        placeholder(3),
        placeholder(3),
        placeholder(3),
    );
    assert!(map_at(a, &numbers));
    for page in 0..3 {
        poke(a + page * PAGE, byte(20 + page));
    }
    assert!(map_in_books(b, &numbers));
    assert!(in_books(b));
    assert_eq!(view_len(b), Some(3 * PAGE));
    assert_eq!(state(b), RESERVED);
    assert_eq!(peek(b + PAGE), 21);
    assert_eq!(state(b + 2 * PAGE), COMMITTED);
    assert!(!in_books(b));
    poke(b + 2 * PAGE, 42);
    assert_eq!(peek(a + 2 * PAGE), 42);
    assert!(map_in_books(c, &numbers));
    unmap(c, 3);
    assert_eq!((state(c), view_len(c)), (RESERVED, None));
    assert!(map_at(c, &numbers));
    assert_eq!(peek(c), 20);
    assert!(map_in_books(d, &numbers));
    unmap(d + PAGE, 1);
    assert!(in_books(d) && in_books(d + 2 * PAGE));
    assert_eq!(view_len(d + PAGE), None);
    assert!(books::make_real(d + 2 * PAGE, 1, Touch::Asked));
    assert_eq!(peek(d + 2 * PAGE), 42);
    assert!(in_books(d));
    assert_eq!(state(d + PAGE), RESERVED);
    let mut query = [0_u8; 0x40];
    let process = std::ptr::without_provenance_mut(usize::MAX);
    assert_eq!(
        unsafe { virt::virtual_query_console(process, pointer(d), query.as_mut_ptr()) },
        1
    );
    assert_eq!(&query[0x20..0x24], &(COMMITTED).to_le_bytes());
    assert!(!books::make_real(d, 1, Touch::Asked));
    for at in [a, b, c, d] {
        release(at, 3);
    }
    free(&numbers);
}

/// Spec 01 3.28: the graphics side's reads of title memory take book
/// views' bytes from their pages and leave the views in the books, a
/// read across a real view and a book view among them, and a title copy
/// from a book view lands whole with its source still in the books.
#[test]
fn graphics_reads_leave_book_views_in_the_books() {
    let _serial = serial();
    books::install();
    let numbers = allocate(3);
    let (real, kept, target) = (placeholder(3), placeholder(3), placeholder(3));
    assert!(map_at(real, &numbers));
    for page in 0..3 {
        poke(real + page * PAGE, byte(60 + page));
        poke(real + page * PAGE + 1, byte(90 + page));
    }
    assert!(map_in_books(kept, &numbers));
    assert!(in_books(kept));
    let mut out = vec![0_u8; 3 * PAGE];
    ravana_graphics::memory::copy::read_title(kept, &mut out);
    assert_eq!(
        (out[0], out[1], out[PAGE], out[2 * PAGE + 1]),
        (60, 90, 61, 92)
    );
    assert!(in_books(kept));
    let mut across = vec![0_u8; 2];
    ravana_graphics::memory::copy::read_title(kept + PAGE, &mut across);
    assert_eq!(across, [61, 91]);
    assert!(map_at(target, &numbers));
    let (to, from) = (target as u64 + 16, kept as u64 + 2 * PAGE as u64);
    assert!(ravana_graphics::memory::copy::copy_title(to, from, 2));
    assert_eq!((peek(target + 16), peek(target + 17)), (62, 92));
    assert!(in_books(kept));
    for at in [real, kept, target] {
        release(at, 3);
    }
    free(&numbers);
}

/// Case 8.6.2: views kept in the books by page-mapping copies: no view on
/// the host, runs of them, GPU reads served from the pages and none made
/// real by them, copies over them and from 0, a fault of other code
/// making one real, a write through it seen by a GPU read of another book
/// view of its page, an unmap letting one go; the counts and the line.
#[test]
fn views_kept_by_page_mapping_copies() {
    let _serial = serial();
    books::install();
    let before = books::totals();
    let numbers = allocate(4);
    let (pool, heap) = (placeholder(4), placeholder(4));
    for page in 0..4 {
        assert!(map_in_books(pool + page * PAGE, &numbers[page..=page]));
        assert!(write::write(
            &numbers[page..=page],
            0,
            &vec![byte(page + 1); PAGE]
        ));
    }
    assert!(copy_in_books(heap, pool + 2 * PAGE, PAGE));
    assert!(copy_in_books(heap + PAGE, pool, PAGE));
    assert!(copy_in_books(heap + 2 * PAGE, pool + 3 * PAGE, PAGE));
    for at in (0..4)
        .map(|page| pool + page * PAGE)
        .chain((0..3).map(|page| heap + page * PAGE))
    {
        assert!(in_books(at) && state(at) == RESERVED, "{at:#x}");
    }
    assert_eq!(view_len(heap + 3 * PAGE), None);
    assert_eq!(runs(heap, 4 * PAGE), vec![(heap, heap + 3 * PAGE)]);
    assert_eq!(
        runs(heap + PAGE / 2, PAGE),
        vec![(heap + PAGE / 2, heap + 3 * PAGE / 2)]
    );
    assert_eq!(runs(heap + 3 * PAGE, PAGE), vec![]);
    for (page, expected) in [(0, 3_u8), (1, 1), (2, 4)] {
        let (served, covered, out) = read(heap + page * PAGE, 3 * PAGE);
        assert!(served && covered == PAGE);
        assert!(out[..PAGE].iter().all(|&value| value == expected));
        assert!(out[PAGE..].iter().all(|&value| value == 0xEE));
    }
    let (served, covered, out) = read(heap + PAGE - 4, 8);
    assert!(served && covered == 4);
    assert_eq!(&out[..4], &[3; 4]);
    assert_eq!(read(heap + 3 * PAGE, PAGE).1, PAGE);
    assert!(!read(heap + 3 * PAGE, PAGE).0);
    assert!((0..3).all(|page| in_books(heap + page * PAGE)));
    assert!(copy_in_books(heap, pool + PAGE, PAGE));
    assert!(in_books(heap));
    assert_eq!(read(heap, 1).2, vec![2]);
    assert!(copy_in_books(heap + PAGE, 0, PAGE));
    assert_eq!(view_len(heap + PAGE), None);
    assert_eq!(
        runs(heap, 4 * PAGE),
        vec![(heap, heap + PAGE), (heap + 2 * PAGE, heap + 3 * PAGE)]
    );
    let (served, covered, _) = read(heap + PAGE, PAGE);
    assert!(!served && covered == PAGE);
    assert_eq!(peek(heap + 2 * PAGE), 4);
    assert_eq!(state(heap + 2 * PAGE), COMMITTED);
    poke(heap + 2 * PAGE, 77);
    let (served, covered, out) = read(pool + 3 * PAGE, 2);
    assert!(served && covered == 2);
    assert_eq!(out, vec![77, 4]);
    assert!(!read(heap + 2 * PAGE, 1).0);
    unmap(pool + 3 * PAGE, 1);
    assert_eq!(view_len(pool + 3 * PAGE), None);
    assert_eq!(peek(heap + 2 * PAGE), 77);
    let after = books::totals();
    assert!(after.noted - before.noted >= 8);
    assert!(after.noted_pool - before.noted_pool >= 4);
    assert!(after.noted_copies - before.noted_copies >= 4);
    assert!(after.let_go - before.let_go >= 3);
    assert!(after.made_real - before.made_real >= 1);
    assert!(after.other_faults - before.other_faults >= 1);
    assert!(after.reads - before.reads >= 6);
    let line = books::line().unwrap();
    assert!(line.contains("noted with no view of the host's"), "{line}");
    assert!(
        line.contains("by a fault of other code (the last at"),
        "{line}"
    );
    release(pool, 4);
    release(heap, 4);
    free(&numbers);
}

/// Case 8.6.3: a thread inside the shared reading lock faults on a book
/// view while the main thread waits for the mapping lock to map the same
/// pages elsewhere: the fault makes the view real without the mapping
/// lock and reads its byte, then the mapping goes on.
#[test]
fn a_fault_under_the_reading_lock_does_not_deadlock() {
    let _serial = serial();
    books::install();
    let numbers = allocate(3);
    let (a, b) = (placeholder(3), placeholder(3));
    assert!(map_in_books(a, &numbers));
    assert!(write::write(&numbers, 0, &[9]));
    let reader = std::thread::spawn(move || {
        let reading = ravana_watch::mapping::read_in_place();
        std::thread::sleep(Duration::from_millis(50));
        let value = peek(a);
        drop(reading);
        value
    });
    std::thread::sleep(Duration::from_millis(10));
    assert!(map_in_books(b, &numbers));
    assert_eq!(reader.join().unwrap(), 9);
    release(a, 3);
    release(b, 3);
    free(&numbers);
}

/// Case 8.6.4: the game's `VirtualQuery` and `VirtualProtect` over a book
/// view make it real first, so the game sees a view, not a placeholder.
#[test]
fn the_games_memory_calls_see_views() {
    let _serial = serial();
    books::install();
    let numbers = allocate(2);
    let at = placeholder(2);
    assert!(map_in_books(at, &numbers));
    let mut basic = [0_u8; 0x30];
    let size = basic.len();
    assert_eq!(
        unsafe { virt::virtual_query(pointer(at), basic.as_mut_ptr().cast(), size) },
        size
    );
    assert_eq!(&basic[0x20..0x24], &(COMMITTED).to_le_bytes());
    assert!(!in_books(at));
    unmap(at, 2);
    assert!(map_in_books(at, &numbers));
    let mut old = 0_u32;
    assert_ne!(
        unsafe { virt::virtual_protect(pointer(at + PAGE), PAGE, 0x02, &raw mut old) },
        0
    );
    assert!(!in_books(at));
    release(at, 2);
    free(&numbers);
}

/// A thread below normal that maps is lifted above normal for the call and
/// goes back to its own priority after it; one at normal, or with the
/// switch off, is left as it is.
#[test]
fn a_lift_lasts_for_the_call() {
    std::thread::spawn(|| {
        let level = || ravana_sys::cpu::current_thread().priority;
        ravana_sys::cpu::set_current_thread_level(-1).unwrap();
        {
            let _lifted = lift_from(true, level());
            assert_eq!(level(), 1);
        }
        assert_eq!(level(), -1);
        {
            let _lifted = lift_from(false, level());
            assert_eq!(level(), -1);
        }
        ravana_sys::cpu::set_current_thread_level(0).unwrap();
        {
            let _lifted = lift_from(true, level());
            assert_eq!(level(), 0);
        }
        assert_eq!(level(), 0);
    })
    .join()
    .unwrap();
}
