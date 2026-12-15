use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Barrier};
use std::time::{Duration, Instant};

use super::tests::{
    COMMITTED, RESERVED, allocate, free, map_at, peek, placeholder, poke, release, scatter, state,
    unmap, view_len,
};
use super::{PAGE, map, virt, write};
use crate::testing::serial;

/// `MEM_RELEASE | MEM_COALESCE_PLACEHOLDERS`: the game joining its
/// placeholders.
const JOIN: u32 = 0x8000 | 0x1;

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

/// The game joins the placeholders over `[at, at + pages)`.
fn join(at: usize, pages: usize) -> bool {
    unsafe { virt::virtual_free(super::tests::pointer(at), pages * PAGE, JOIN) != 0 }
}

/// Spins for a time below `most` drawn from `state`, a xorshift's, as a
/// thread that works between its touches of the game's memory does.
fn think(state: &mut u64, most: Duration) {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    let span = u64::try_from(most.as_nanos()).unwrap_or(u64::MAX).max(1);
    let until = Instant::now() + Duration::from_nanos(*state % span);
    while Instant::now() < until {
        std::hint::spin_loop();
    }
}

/// Sets its flag when dropped, so threads that run until the flag is set
/// end even when the test fails first.
struct Ends<'a>(&'a AtomicBool);

impl Drop for Ends<'_> {
    /// Sets the flag.
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

/// Case 8.5.1: numbers survive the game's 21-bit form; pages mapped at
/// two places show one another's writes, and writes by number; an unmap
/// of one page keeps the rest; scatters map and unmap single pages;
/// copies show a page elsewhere, unmap from 0, and fail on a page that
/// shows nothing.
#[test]
fn pages_map_scatter_and_copy() {
    let _serial = serial();
    let pages = allocate(3);
    for &number in &pages {
        assert_eq!(((number >> 4) & 0x1F_FFFF) << 4, number);
    }
    let a = placeholder(3);
    let b = placeholder(3);
    assert!(map_at(a, &pages));
    assert!(map_at(b + PAGE, &pages[2..]));
    poke(a + 2 * PAGE, 5);
    assert_eq!(peek(b + PAGE), 5);
    assert!(write::write(&pages[2..], 1, &[9]));
    assert_eq!(peek(b + PAGE + 1), 9);
    poke(a, 7);
    unmap(a + PAGE, 1);
    assert_eq!(state(a + PAGE), RESERVED);
    assert_eq!((state(a), state(a + 2 * PAGE)), (COMMITTED, COMMITTED));
    assert_eq!((peek(a), peek(a + 2 * PAGE)), (7, 5));
    assert_eq!(scatter(&[a + PAGE], &pages[..1]), 1);
    assert_eq!(peek(a + PAGE), 7);
    assert_eq!(scatter(&[a + PAGE], &[0]), 1);
    assert_eq!(state(a + PAGE), RESERVED);
    let at = |address: usize| address as u64;
    assert!(map::copy(at(b), at(a + 2 * PAGE), PAGE as u64));
    assert_eq!(peek(b), 5);
    assert!(map::copy(at(b), 0, PAGE as u64));
    assert_eq!(state(b), RESERVED);
    assert!(!map::copy(at(b), at(a + PAGE), PAGE as u64));
    release(a, 3);
    release(b, 3);
    free(&pages);
    assert_eq!(super::budget::tools_memory_available(), 0);
}

/// Case 8.5.3: pages of one section mapped in two calls copy page by page
/// and as one view, read the same; a copy with runs joins the holes into
/// one view; an unmap by a copy from 0 keeps the rest; a run copy from a
/// source with an unmapped page fails after mapping what came before.
#[test]
fn copies_page_by_page_and_in_runs() {
    let _serial = serial();
    let pages = allocate(4);
    let (a, b, c) = (placeholder(4), placeholder(4), placeholder(4));
    assert!(map_at(a, &pages[..3]));
    assert!(map_at(a + 3 * PAGE, &pages[3..]));
    for page in 0..4 {
        poke(a + page * PAGE, 10 + byte(page));
    }
    let len = 4 * PAGE as u64;
    assert!(map::copy_locked(b as u64, a as u64, len, false, false));
    assert!(map::copy_locked(c as u64, a as u64, len, true, false));
    for page in 0..4 {
        assert_eq!(peek(b + page * PAGE), 10 + byte(page));
        assert_eq!(peek(c + page * PAGE), 10 + byte(page));
        assert_eq!(view_len(b + page * PAGE), Some(PAGE));
    }
    assert_eq!(view_len(c), Some(4 * PAGE));
    assert!(map::copy_locked(b as u64, a as u64, len, true, false));
    assert_eq!(view_len(b), Some(4 * PAGE));
    assert_eq!(peek(b + 3 * PAGE), 13);
    assert!(map::copy((c + PAGE) as u64, 0, PAGE as u64));
    assert_eq!(state(c + PAGE), RESERVED);
    assert_eq!(
        (peek(c), peek(c + 2 * PAGE), peek(c + 3 * PAGE)),
        (10, 12, 13)
    );
    unmap(a + 2 * PAGE, 1);
    assert!(!map::copy_locked(c as u64, a as u64, len, true, false));
    assert_eq!(peek(c + PAGE), 11);
    assert_eq!(state(c + 2 * PAGE), RESERVED);
    release(a, 4);
    release(b, 4);
    release(c, 4);
    free(&pages);
}

/// Case 8.5.4: a reader inside the shared reading lock never sees its
/// view go while the same pages are mapped at the same address 2,000
/// times, and more until the reader has read at least once.
#[test]
fn readers_in_place_never_fault() {
    let _serial = serial();
    let pages = allocate(3);
    let a = placeholder(3);
    assert!(map_at(a, &pages));
    poke(a, 1);
    let done = Arc::new(AtomicBool::new(false));
    let reads = Arc::new(AtomicU64::new(0));
    let reader = {
        let (done, reads) = (Arc::clone(&done), Arc::clone(&reads));
        std::thread::spawn(move || {
            while !done.load(Ordering::SeqCst) {
                let _reading = ravana_watch::mapping::read_in_place();
                assert_eq!(peek(a), 1);
                reads.fetch_add(1, Ordering::SeqCst);
            }
        })
    };
    let mut maps = 0;
    while maps < 2_000 || reads.load(Ordering::SeqCst) == 0 {
        assert!(map_at(a, &pages));
        maps += 1;
    }
    done.store(true, Ordering::SeqCst);
    reader.join().unwrap();
    release(a, 3);
    free(&pages);
}

/// Case 8.5.5: a thread counting in the first word of a 4-page view with
/// no lock never faults and never reads a wrong value while pages 3, 2
/// and 1 are unmapped and mapped again one at a time, 200 rounds: the
/// console lets the game keep using pages it never gave up. Each round
/// first shows the four pages again as one view, by a copy with runs from
/// another view of them, so every unmap splits the view holding the
/// counted word.
#[test]
fn pages_kept_stay_usable_through_changes() {
    let _serial = serial();
    let pages = allocate(4);
    let (a, source) = (placeholder(4), placeholder(4));
    assert!(map_at(a, &pages));
    assert!(map_at(source, &pages));
    poke_word(a, 0);
    let done = Arc::new(AtomicBool::new(false));
    let counter = {
        let done = Arc::clone(&done);
        std::thread::spawn(move || {
            let mut count = 0_u32;
            while !done.load(Ordering::SeqCst) {
                assert_eq!(peek_word(a), count);
                count += 1;
                poke_word(a, count);
            }
            count
        })
    };
    let len = 4 * PAGE as u64;
    for _ in 0..200 {
        assert!(map::copy_locked(a as u64, source as u64, len, true, false));
        assert_eq!(view_len(a), Some(4 * PAGE));
        for page in [3, 2, 1] {
            unmap(a + page * PAGE, 1);
            assert!(map_at(a + page * PAGE, &pages[page..=page]));
        }
    }
    done.store(true, Ordering::SeqCst);
    let count = counter.join().unwrap();
    assert_eq!(peek_word(a), count);
    release(a, 4);
    release(source, 4);
    free(&pages);
}

/// Two threads reading marked words of pages 1 to 14 and one counting in
/// the first word of page 0 of a 16-page view read no wrong word and lose
/// no count while, 4,000 rounds, the pages are shown as one view again by
/// a copy with runs and the view's last page is unmapped and mapped again,
/// which maps pages 0 to 14 again as a view of their own: each round shows
/// the pages in use twice more, where the console never stops showing
/// them. Under the compatibility layer a view of a committed section first
/// opened its placeholder's own zero pages, so a thread that touched them
/// then, not having faulted while they were unmapped, read zeros and lost
/// its writes: the threads think for up to 200 µs between touches, as the
/// game's do, and the changes think as long between their calls, so the
/// threads meet each moment a view is mapped again. Each must run in the
/// rounds' second half.
#[test]
fn pages_in_use_keep_their_words_while_shown_again() {
    const PAGES: usize = 16;
    const ROUNDS: usize = 4_000;
    const MARK: u32 = 0x5a3c_c3a5;
    const THINKING: Duration = Duration::from_micros(200);
    let _serial = serial();
    let pages = allocate(PAGES);
    let (a, source) = (placeholder(PAGES), placeholder(PAGES));
    assert!(map_at(source, &pages));
    assert!(map_at(a, &pages));
    let word = size_of::<u32>();
    let marked = (PAGES - 2) * PAGE / word;
    for index in 0..marked {
        poke_word(a + PAGE + index * word, MARK);
    }
    poke_word(a, 0);
    let final_page = a + (PAGES - 1) * PAGE;
    let done = AtomicBool::new(false);
    let (wrong, lost) = (AtomicU64::new(0), AtomicU64::new(0));
    let looked = [const { AtomicU64::new(0) }; 3];
    let start = Barrier::new(4);
    let mut failed = 0_u32;
    std::thread::scope(|scope| {
        for (reader, looks) in looked[..2].iter().enumerate() {
            let (done, wrong, start) = (&done, &wrong, &start);
            scope.spawn(move || {
                let mut index = reader * 997;
                let mut state = 0x9e37_79b9_7f4a_7c15 ^ (reader as u64 + 1);
                start.wait();
                while !done.load(Ordering::Acquire) {
                    think(&mut state, THINKING);
                    index = (index + 509) % marked;
                    let read = peek_word(a + PAGE + index * word);
                    wrong.fetch_add(u64::from(read != MARK), Ordering::Relaxed);
                    looks.fetch_add(1, Ordering::Relaxed);
                }
            });
        }
        scope.spawn(|| {
            let mut count = 0_u32;
            let mut state = 0x2545_f491_4f6c_dd1d_u64;
            start.wait();
            while !done.load(Ordering::Acquire) {
                think(&mut state, THINKING);
                lost.fetch_add(u64::from(peek_word(a) != count), Ordering::Relaxed);
                count = count.wrapping_add(1);
                poke_word(a, count);
                looked[2].fetch_add(1, Ordering::Relaxed);
            }
            lost.fetch_add(u64::from(peek_word(a) != count), Ordering::Relaxed);
        });
        let ends = Ends(&done);
        let len = (PAGES * PAGE) as u64;
        let mut pace = 0x6a09_e667_f3bc_c908_u64;
        let mut round = || {
            think(&mut pace, THINKING);
            let joined = map::copy_locked(a as u64, source as u64, len, true, false);
            think(&mut pace, THINKING);
            unmap(final_page, 1);
            think(&mut pace, THINKING);
            let again = map_at(final_page, &pages[PAGES - 1..]);
            failed += u32::from(!joined) + u32::from(!again);
        };
        start.wait();
        (0..ROUNDS / 2).for_each(|_| round());
        let halfway = looked.each_ref().map(|looks| looks.load(Ordering::Relaxed));
        (0..ROUNDS / 2).for_each(|_| round());
        let moved = || {
            looked
                .iter()
                .zip(halfway)
                .all(|(looks, then)| looks.load(Ordering::Relaxed) > then)
        };
        let deadline = Instant::now() + Duration::from_secs(60);
        while !moved() && Instant::now() < deadline {
            round();
        }
        let all_moved = moved();
        drop(ends);
        assert!(
            all_moved,
            "a thread did not run in the second half: {looked:?}"
        );
    });
    assert_eq!(failed, 0, "copies or maps that failed");
    assert_eq!(
        (wrong.into_inner(), lost.into_inner()),
        (0, 0),
        "wrong reads and lost counts in {ROUNDS} rounds"
    );
    release(a, PAGES);
    release(source, PAGES);
    free(&pages);
}

/// Case 8.5.6: pages scattered and rotated keep their bytes; copies of
/// copies show the source; scatters unmap, map one page at three places
/// and fail on unknown numbers; the game joining placeholders after an
/// unmap leaves them mappable; a copy from 0 leaves nothing.
#[test]
fn scatters_rotations_and_joins() {
    let _serial = serial();
    let count = 200;
    let pages = allocate(count);
    let base = placeholder(count);
    let mut values = vec![0_u32; count];
    for round in 0..4 {
        let addresses: Vec<usize> = (0..count)
            .map(|page| base + ((page + 7 * round) % count) * PAGE)
            .collect();
        assert_eq!(scatter(&addresses, &pages), 1);
        for (page, &address) in addresses.iter().enumerate() {
            assert_eq!(
                peek_word(address),
                values[page],
                "round {round} page {page}"
            );
            values[page] = u32::try_from(1_000 * round + page).unwrap();
            poke_word(address, values[page]);
        }
    }
    let (source, first, second) = (placeholder(4), placeholder(2), placeholder(2));
    assert!(map_at(source, &pages[..4]));
    for page in 0..4 {
        poke(source + page * PAGE, 1 + byte(page));
    }
    let half = 2 * PAGE as u64;
    assert!(map::copy_many(&[
        (first as u64, source as u64, half),
        (second as u64, first as u64, half),
    ]));
    for target in [first, second] {
        assert_eq!((peek(target), peek(target + PAGE)), (1, 2));
    }
    poke(second, 99);
    assert_eq!(peek(source), 99);
    let spots = placeholder(7);
    let spot = |index: usize| spots + index * PAGE;
    let (p5, p6, p7, p8) = (pages[5], pages[6], pages[7], pages[8]);
    assert_eq!(
        scatter(
            &[spot(0), spot(1), spot(0), spot(2), spot(3), spot(0)],
            &[p5, p6, 0, 0, p7, p8]
        ),
        1
    );
    assert_eq!(state(spot(2)), RESERVED);
    assert_eq!(scatter(&[spot(2), spot(4), spot(6)], &[p8, p8, p8]), 1);
    poke(spot(2), 55);
    for index in [0, 4, 6] {
        assert_eq!(peek(spot(index)), 55);
    }
    assert_eq!(scatter(&[spot(5)], &[0x10]), 0);
    unmap(spots, 4);
    assert!(join(spots, 4));
    assert!(map_at(spots, &pages[10..14]));
    assert_eq!(peek_word(spots), values[10]);
    assert!(map::copy(spots as u64, 0, 7 * PAGE as u64));
    for index in 0..7 {
        assert_eq!(state(spot(index)), RESERVED);
        assert_eq!(view_len(spot(index)), None);
    }
    for (at, pages) in [
        (base, count),
        (source, 4),
        (first, 2),
        (second, 2),
        (spots, 7),
    ] {
        release(at, pages);
    }
    free(&pages);
}

/// Case 8.5.7: three pages moved around an 8-page placeholder for six
/// rounds keep their first and last words; each round's unmap leaves
/// placeholders, and the game joining the whole range in round 3 leaves
/// it mappable.
#[test]
fn pages_moved_around_keep_their_words() {
    let _serial = serial();
    let pages = allocate(3);
    let base = placeholder(8);
    let last = PAGE - 4;
    let mut words = [(0_u32, 0_u32); 3];
    for round in 0..6 {
        for (page, number) in pages.iter().enumerate() {
            let at = base + ((round + 2 * page) % 8) * PAGE;
            assert!(map_at(at, &[*number]));
            assert_eq!((peek_word(at), peek_word(at + last)), words[page]);
            let value = u32::try_from(round * 10 + page).unwrap();
            words[page] = (value, value + 100);
            poke_word(at, words[page].0);
            poke_word(at + last, words[page].1);
        }
        for page in 0..3 {
            let at = base + ((round + 2 * page) % 8) * PAGE;
            unmap(at, 1);
            assert_eq!(state(at), RESERVED);
        }
        if round == 3 {
            assert!(join(base, 8));
        }
    }
    release(base, 8);
    free(&pages);
}

/// Case 8.5.8: mapping 0 pages and copying 0 bytes change nothing and
/// return as a success; then an unmap of the view's second page leaves
/// its first committed.
#[test]
fn nothing_to_map_changes_nothing() {
    let _serial = serial();
    let pages = allocate(2);
    let a = placeholder(3);
    assert!(map_at(a, &pages));
    poke(a, 42);
    for at in [a, a + PAGE, a + 2 * PAGE] {
        let target = super::tests::pointer(at);
        let list = [usize::try_from(pages[0]).unwrap()];
        assert_eq!(
            unsafe { map::map_physical_pages(target, 0, list.as_ptr()) },
            target
        );
        assert_eq!(
            unsafe { map::map_physical_pages(target, 0, std::ptr::null()) },
            target
        );
        assert!(map::copy(at as u64, a as u64, 0));
        assert!(map::copy(at as u64, 0, 0));
    }
    assert_eq!(view_len(a), Some(2 * PAGE));
    assert_eq!((state(a), peek(a)), (COMMITTED, 42));
    unmap(a + PAGE, 1);
    assert_eq!((state(a), state(a + PAGE)), (COMMITTED, RESERVED));
    release(a, 3);
    free(&pages);
}
