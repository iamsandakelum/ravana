use std::io::{Read as _, Write as _};
use std::time::Duration;

use super::{BlockSet, Book, Put, UNLOCKED, UNLOCKED_COUNT, Unlocked, lock, put_beside};
use crate::quiet::{ALIAS_WRITTEN, BESIDE, BLOCK, OPENING, QUIET, READ_ONLY, block_of, quiet};
use crate::tests::{
    COMMIT, Changed, HIGH, Shown, add_book_view, blocks, book_hooks, peek, poke, release, reported,
    serial, set_holes, set_hot, set_rest, split, unmap,
};
use crate::{kernel, mapping, notices};

/// Reads `len` bytes of a file into the game's memory at `address` through
/// the kernel, as the game's file reads do; whether the read landed. Only
/// ever given memory a test made for the game.
fn kernel_read(address: usize, len: usize) -> bool {
    let mut file = tempfile::tempfile().unwrap();
    file.write_all(&vec![0xAB; len]).unwrap();
    let mut file = file;
    std::io::Seek::rewind(&mut file).unwrap();
    let target = std::ptr::with_exposed_provenance_mut::<u8>(address);
    let bytes = unsafe { std::slice::from_raw_parts_mut(target, len) };
    file.read(bytes).is_ok_and(|read| read == len)
}

/// Whether the game could store at `address` without a fault now.
fn writable(address: usize) -> bool {
    ravana_sys::vm::writable(address, 1)
}

/// The guard book, for a look.
fn book() -> std::sync::MutexGuard<'static, Book> {
    lock()
}

/// What runs the next time a guard lets the lock go between protection
/// runs.
type Gap = Box<dyn FnOnce() + Send>;

/// The next gap's work, set by a test.
static GAP: std::sync::Mutex<Option<Gap>> = std::sync::Mutex::new(None);

/// Runs the work a test set for this gap, once.
pub(super) fn in_gap() {
    let work = GAP
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take();
    if let Some(work) = work {
        work();
    }
}

/// Case 8.9.88: a block a fault opens while a guard has let the lock go
/// between protection runs is not taken for clean. Block 1 of view 0 is
/// read-only but not clean (its page was written through view 1), block 0
/// is open, so a query protects block 0 first and lets the lock go, and in
/// that gap a fault opens block 1: the query reports block 1, leaves it
/// unclean, and the next query reports a write made after it.
#[test]
fn blocks_opened_between_runs_stay_unclean() {
    let _serial = serial();
    let _settings = Changed::plain(false);
    let shown = Shown::new(2, 2);
    let view = shown.range(0);
    reported(view.0, view.1).unwrap();
    poke(shown.at(1, 1, 8), 1);
    poke(shown.at(0, 0, 8), 2);
    let second = block_of(shown.at(0, 1, 0));
    assert!(book().read_only.contains(second));
    assert!(!book().clean.contains(second));
    let opened = shown.at(0, 1, 24);
    *GAP.lock().unwrap() = Some(Box::new(move || {
        assert!(super::open_for_fault(opened));
    }));
    let found = reported(view.0, view.1).unwrap();
    assert!(GAP.lock().unwrap().is_none());
    assert!(found.contains(&second));
    {
        let book = book();
        assert!(!book.clean.contains(second) || book.read_only.contains(second));
    }
    poke(shown.at(0, 1, 32), 3);
    assert!(reported(view.0, view.1).unwrap().contains(&second));
}

/// Case 8.9.49: a kernel read into a guarded block fails; opened first,
/// it lands, and the block counts as written at the next guarding.
#[test]
fn kernel_reads_need_their_window() {
    let _serial = serial();
    let _settings = Changed::plain(true);
    let shown = Shown::new(1, 1);
    let (start, end) = shown.range(0);
    assert_eq!(reported(start, end).unwrap(), blocks(start, end));
    assert_eq!(reported(start, end).unwrap(), Vec::<u64>::new());
    assert!(!kernel_read(start + 64, 128));
    let window = kernel::kernel_will_write(start + 64, 128);
    assert!(kernel_read(start + 64, 128));
    drop(window);
    assert_eq!(peek(start + 64), 0xAB);
    assert_eq!(reported(start, end).unwrap(), blocks(start, end));
}

/// Case 8.9.50: a refresh between "the kernel will write" and the write
/// leaves the block open, reported and not quiet; once the window is gone
/// it is reported once more and made read-only, then nothing.
#[test]
fn refreshes_leave_kernel_windows_open() {
    let _serial = serial();
    let _settings = Changed::plain(true);
    let shown = Shown::new(1, 1);
    let (start, end) = shown.range(0);
    reported(start, end).unwrap();
    reported(start, end).unwrap();
    let window = kernel::kernel_will_write(start, 4096);
    assert_eq!(reported(start, end).unwrap(), blocks(start, end));
    assert!(writable(start));
    assert!(!quiet(block_of(start), block_of(end)));
    assert!(kernel_read(start, 4096));
    drop(window);
    assert_eq!(reported(start, end).unwrap(), blocks(start, end));
    assert!(!writable(start));
    assert_eq!(reported(start, end).unwrap(), Vec::<u64>::new());
}

/// Case 8.9.51: kernel-written and changing ranges are no known holes.
#[test]
fn kernel_and_changing_ranges_are_no_known_holes() {
    let _serial = serial();
    let _settings = Changed::plain(true);
    let base = ravana_sys::vm::reserve_placeholder(3 * BLOCK, HIGH).unwrap();
    let (start, end) = (base, base + 3 * BLOCK);
    let (first, last) = (block_of(start), block_of(end));
    reported(start, end).unwrap();
    assert!(quiet(first, last));
    let window = kernel::kernel_will_write(base + BLOCK, 16);
    assert!(!quiet(first + 1, first + 2));
    let one = reported(start, end).unwrap();
    let two = reported(start, end).unwrap();
    assert_eq!((one, two), (vec![first + 1], vec![first + 1]));
    assert!(!book().held.contains(first + 1));
    drop(window);
    reported(start, end).unwrap();
    assert!(quiet(first, last));
    {
        let _change = mapping::change_begins();
        notices::unmapping(base + 2 * BLOCK, BLOCK);
        assert!(!quiet(first + 2, first + 3));
        assert!(!book().held.contains(first + 2));
        reported(start, end).unwrap();
        assert!(!quiet(first + 2, first + 3));
    }
    reported(start, end).unwrap();
    assert!(quiet(first, last));
    notices::freed(base, BLOCK);
    assert!(!quiet(first, first + 1));
    assert!(!book().held.contains(first));
    notices::freed(base, 3 * BLOCK);
    release(base);
}

/// Case 8.9.52: nothing is guarded between forgetting and unmapping, and
/// nothing of a change stays recorded once it is done.
#[test]
fn nothing_is_guarded_between_forgetting_and_unmapping() {
    let _serial = serial();
    let _settings = Changed::plain(true);
    let shown = Shown::new(1, 1);
    let (start, end) = shown.range(0);
    let block = block_of(start);
    reported(start, end).unwrap();
    reported(start, end).unwrap();
    {
        let _change = mapping::change_begins();
        notices::unmapping(start, BLOCK);
        reported(start, end).unwrap();
        let held = book();
        assert!(!held.read_only.contains(block) && !held.clean.contains(block));
        drop(held);
        assert!(!READ_ONLY.test(block) && !QUIET.test(block));
    }
    assert_eq!(book().changing.len(), 0);
}

/// Case 8.9.53: other memory at a guarded address keeps its protection,
/// and is copied every time.
#[test]
fn other_memory_keeps_its_protection() {
    let _serial = serial();
    let _settings = Changed::plain(true);
    set_holes(false);
    let shown = Shown::new(1, 0);
    let base = ravana_sys::vm::reserve_placeholder(3 * BLOCK, HIGH).unwrap();
    split(base + BLOCK, BLOCK);
    shown.map_at(base + BLOCK, 0, BLOCK);
    let (start, end) = (base, base + 3 * BLOCK);
    reported(start, end).unwrap();
    reported(start, end).unwrap();
    {
        let _change = mapping::change_begins();
        unmap(base + BLOCK);
    }
    split(base + BLOCK, BLOCK);
    release(base);
    release(base + BLOCK);
    release(base + 2 * BLOCK);
    for (block, protection) in [(0, 0x20), (1, 0x04), (2, 0x40)] {
        let at = base + block * BLOCK;
        ravana_sys::vm::allocate(Some(at), BLOCK, 0x3000, protection, HIGH).unwrap();
    }
    let first = block_of(base);
    for _ in 0..2 {
        if let Some(found) = reported(start, end) {
            assert!(found.contains(&first) && found.contains(&(first + 2)));
        }
    }
    kernel::our_write_coming(start, 3 * BLOCK);
    for (block, protection) in [(0, 0x20), (2, 0x40)] {
        let region = ravana_sys::vm::query(base + block * BLOCK).unwrap();
        assert_eq!(region.protect, protection);
    }
    let held = book();
    assert!(!held.held.contains(first) && !held.absent.contains(first));
    assert!(!held.absent.contains(first + 2));
    drop(held);
    notices::freed(base, 3 * BLOCK);
    for block in 0..3 {
        release(base + block * BLOCK);
    }
}

/// Case 8.9.54: freed memory leaves no notes.
#[test]
fn freed_memory_leaves_no_notes() {
    let _serial = serial();
    let _settings = Changed::plain(true);
    let base = ravana_sys::vm::reserve_placeholder(4 * BLOCK, HIGH).unwrap();
    for block in 0..3 {
        split(base + block * BLOCK, BLOCK);
    }
    let (start, end) = (base, base + 4 * BLOCK);
    let first = block_of(base);
    reported(start, end).unwrap();
    assert!((first..first + 4).all(|block| book().absent.contains(block)));
    notices::freed(base + BLOCK, 0);
    assert!(!book().absent.contains(first + 1));
    assert!(book().absent.contains(first) && book().absent.contains(first + 2));
    notices::freed(base + 2 * BLOCK, 2 * BLOCK);
    assert!(!book().absent.contains(first + 2) && !book().absent.contains(first + 3));
    assert!(book().absent.contains(first));
    let other = ravana_sys::vm::reserve_placeholder(BLOCK, HIGH).unwrap();
    notices::freed(other, 0);
    assert!(book().absent.contains(first));
    notices::freed(base, 0);
    for block in 0..4 {
        release(base + block * BLOCK);
    }
    release(other);
}

/// Case 8.9.55: a block guarded before the platform told of its view can
/// be written once the remap notice comes, and is reported and guarded
/// again.
#[test]
fn blocks_guarded_before_the_notice_open() {
    let _serial = serial();
    let _settings = Changed::plain(true);
    let shown = Shown::new(2, 1);
    let (start, end) = shown.range(0);
    reported(start, end).unwrap();
    assert!(!writable(start) && !writable(start + BLOCK));
    notices::remapped(start, 2 * BLOCK);
    assert!(writable(start) && writable(start + BLOCK));
    poke(start + 5, 1);
    assert_eq!(reported(start, end).unwrap(), blocks(start, end));
    assert!(!writable(start) && !writable(start + BLOCK));
}

/// Case 8.9.56: blocks of a reserved section partly committed are all
/// reported the first time; then a block wholly uncommitted is absent and
/// left out, one whose first page is uncommitted but which holds a
/// committed page cannot be guarded and is reported at every asking, and
/// a committed block only once written since.
#[test]
fn partly_committed_view_blocks() {
    let _serial = serial();
    let _settings = Changed::plain(true);
    let section = ravana_sys::section::Section::reserved(3 * BLOCK).unwrap();
    let shown = Shown::of(section, 3, 1, false);
    let (start, end) = shown.range(0);
    ravana_sys::vm::allocate(Some(start), BLOCK, COMMIT, 0x04, HIGH).unwrap();
    ravana_sys::vm::allocate(Some(start + BLOCK + 0x5000), 0x1000, COMMIT, 0x04, HIGH).unwrap();
    assert_eq!(reported(start, end).unwrap(), blocks(start, end));
    let partly = block_of(start) + 1;
    assert_eq!(reported(start, end).unwrap(), vec![partly]);
    poke(start + 9, 1);
    assert_eq!(reported(start, end).unwrap(), vec![block_of(start), partly]);
}

/// Cases 8.9.57 and 58: a range starting in an unmapped block is view
/// memory; unmapped blocks are reported once until a view comes there.
#[test]
fn ranges_starting_in_holes() {
    let _serial = serial();
    let _settings = Changed::plain(true);
    let shown = Shown::new(2, 0);
    let base = ravana_sys::vm::reserve_placeholder(2 * BLOCK, HIGH).unwrap();
    split(base + BLOCK, BLOCK);
    shown.map_at(base + BLOCK, BLOCK, BLOCK);
    let (start, end) = (base, base + 2 * BLOCK);
    assert_eq!(reported(start, end).unwrap(), blocks(start, end));
    assert_eq!(reported(start, end).unwrap(), Vec::<u64>::new());
    poke(base + BLOCK + 3, 1);
    assert_eq!(reported(start, end).unwrap(), vec![block_of(base + BLOCK)]);
    shown.map_at(base, 0, BLOCK);
    assert_eq!(reported(start, end).unwrap(), vec![block_of(base)]);
    assert_eq!(reported(start, end).unwrap(), Vec::<u64>::new());
    for at in [base, base + BLOCK] {
        let _change = mapping::change_begins();
        notices::unmapping(at, BLOCK);
        unmap(at);
    }
    notices::freed(base, 2 * BLOCK);
    release(base);
    release(base + BLOCK);
}

/// Case 8.9.59: a write through another view is reported at the guarded
/// one, and only once.
fn other_view_writes(unlocked: bool) {
    let _settings = Changed::plain(unlocked);
    let shown = Shown::new(1, 2);
    let (a, b) = (shown.range(0), shown.range(1));
    reported(a.0, a.1).unwrap();
    reported(b.0, b.1).unwrap();
    assert_eq!(reported(a.0, a.1).unwrap(), Vec::<u64>::new());
    poke(shown.at(1, 0, 40), 2);
    assert_eq!(reported(a.0, a.1).unwrap(), blocks(a.0, a.1));
    assert_eq!(reported(a.0, a.1).unwrap(), Vec::<u64>::new());
}

/// Case 8.9.59, locked and (case 8.9.78) unlocked.
#[test]
fn writes_through_other_views_are_reported_once() {
    let _serial = serial();
    other_view_writes(false);
    other_view_writes(true);
}

/// Case 8.9.60: a view mapped beside a guarded one makes it check again.
#[test]
fn new_views_make_guarded_ones_check_again() {
    let _serial = serial();
    let _settings = Changed::plain(true);
    let mut shown = Shown::new(1, 1);
    let a = shown.range(0);
    reported(a.0, a.1).unwrap();
    assert_eq!(reported(a.0, a.1).unwrap(), Vec::<u64>::new());
    shown.add_view();
    let b = shown.range(1);
    assert_eq!(reported(a.0, a.1).unwrap(), blocks(a.0, a.1));
    assert_eq!(reported(b.0, b.1).unwrap(), blocks(b.0, b.1));
}

/// Memory a book view shows counts as mapped though Windows has only a
/// placeholder there, before and after it is made real, while a
/// placeholder no view shows does not.
#[test]
fn book_views_count_as_mapped() {
    let _serial = serial();
    book_hooks();
    let shown = Shown::new(1, 1);
    let at = ravana_sys::vm::reserve_placeholder(BLOCK, HIGH).unwrap();
    assert!(!crate::hooks::mapped(at, 1));
    add_book_view(at, BLOCK, &shown, 0);
    assert!(!ravana_sys::vm::readable(at, 1));
    assert!(crate::hooks::mapped(at, 1));
    assert!(crate::hooks::make_real(at, 1));
    assert!(crate::hooks::mapped(at, 1));
}

/// Case 8.9.61: a books-only view is guarded in the books, and a real one
/// once made real.
#[test]
fn book_views_are_guarded_in_the_books() {
    let _serial = serial();
    let _settings = Changed::plain(true);
    book_hooks();
    let shown = Shown::new(1, 1);
    let real = shown.range(0);
    let at = ravana_sys::vm::reserve_placeholder(BLOCK, HIGH).unwrap();
    add_book_view(at, BLOCK, &shown, 0);
    let books = (at, at + BLOCK);
    assert_eq!(
        reported(books.0, books.1).unwrap(),
        blocks(books.0, books.1)
    );
    assert_eq!(reported(real.0, real.1).unwrap(), blocks(real.0, real.1));
    assert!(!book().absent.contains(block_of(at)));
    poke(real.0 + 8, 3);
    assert_eq!(
        reported(books.0, books.1).unwrap(),
        blocks(books.0, books.1)
    );
    assert_eq!(reported(real.0, real.1).unwrap(), blocks(real.0, real.1));
    kernel::our_write_coming(at + 16, 4);
    assert_eq!(
        reported(books.0, books.1).unwrap(),
        blocks(books.0, books.1)
    );
    assert_eq!(reported(real.0, real.1).unwrap(), blocks(real.0, real.1));
    poke(at + 32, 9);
    assert_eq!(peek(real.0 + 32), 9);
    assert_eq!(
        reported(books.0, books.1).unwrap(),
        blocks(books.0, books.1)
    );
    assert_eq!(reported(real.0, real.1).unwrap(), blocks(real.0, real.1));
    assert_eq!(reported(books.0, books.1).unwrap(), Vec::<u64>::new());
    poke(at + 40, 1);
    assert_eq!(reported(real.0, real.1).unwrap(), blocks(real.0, real.1));
    {
        let _change = mapping::change_begins();
        notices::unmapping(at, BLOCK);
        unmap(at);
    }
    notices::freed(at, 0);
    release(at);
}

/// Case 8.9.62: a write announced at one view is reported at the others,
/// for one block and for a range straddling two.
#[test]
fn announced_writes_reach_other_views() {
    let _serial = serial();
    let _settings = Changed::plain(true);
    let shown = Shown::new(2, 2);
    let (a, b) = (shown.range(0), shown.range(1));
    reported(a.0, a.1).unwrap();
    reported(b.0, b.1).unwrap();
    kernel::our_write_coming(shown.at(0, 0, 100), 10);
    assert_eq!(reported(b.0, b.1).unwrap(), vec![block_of(b.0)]);
    reported(a.0, a.1).unwrap();
    kernel::our_write_coming(shown.at(0, 0, BLOCK - 8), 16);
    assert_eq!(reported(b.0, b.1).unwrap(), blocks(b.0, b.1));
}

/// Case 8.9.63: a write is reported at every checked view, whichever is
/// checked first; guarding one view does not mark the other clean.
fn every_view_reports(unlocked: bool) {
    let _settings = Changed::plain(unlocked);
    let shown = Shown::new(1, 2);
    let (a, b) = (shown.range(0), shown.range(1));
    reported(a.0, a.1).unwrap();
    assert_eq!(reported(b.0, b.1).unwrap(), blocks(b.0, b.1));
    poke(a.0 + 1, 1);
    assert_eq!(reported(b.0, b.1).unwrap(), blocks(b.0, b.1));
    assert_eq!(reported(a.0, a.1).unwrap(), blocks(a.0, a.1));
    poke(b.0 + 1, 1);
    assert_eq!(reported(a.0, a.1).unwrap(), blocks(a.0, a.1));
    assert_eq!(reported(b.0, b.1).unwrap(), blocks(b.0, b.1));
}

/// Case 8.9.63, locked and (case 8.9.78) unlocked.
#[test]
fn writes_are_reported_at_every_view() {
    let _serial = serial();
    every_view_reports(false);
    every_view_reports(true);
}

/// Case 8.9.64: a write opens the view it goes through and no other; an
/// announcement opens the view it names.
fn writes_open_their_view(unlocked: bool) {
    let _settings = Changed::plain(unlocked);
    let shown = Shown::new(1, 2);
    let (a, b) = (shown.range(0), shown.range(1));
    reported(a.0, a.1).unwrap();
    reported(b.0, b.1).unwrap();
    poke(a.0 + 7, 7);
    assert!(writable(a.0) && !writable(b.0));
    assert_eq!(reported(b.0, b.1).unwrap(), blocks(b.0, b.1));
    reported(a.0, a.1).unwrap();
    reported(b.0, b.1).unwrap();
    poke(b.0 + 7, 8);
    assert!(writable(b.0));
    reported(a.0, a.1).unwrap();
    reported(b.0, b.1).unwrap();
    assert!(!writable(a.0));
    kernel::our_write_coming(a.0, 4);
    assert!(writable(a.0) && !writable(b.0));
}

/// Case 8.9.64, locked and (case 8.9.78) unlocked.
#[test]
fn writes_open_only_their_view() {
    let _serial = serial();
    writes_open_their_view(false);
    writes_open_their_view(true);
}

/// Case 8.9.65: a block just written rests: with a long cool-down it is
/// reported at each query, stays writable and is not quiet; with none it
/// is guarded again at the next query.
fn written_blocks_rest(unlocked: bool) {
    let _settings = Changed::plain(unlocked);
    set_rest(10_000_000);
    let shown = Shown::new(1, 2);
    let (a, b) = (shown.range(0), shown.range(1));
    reported(a.0, a.1).unwrap();
    reported(b.0, b.1).unwrap();
    poke(b.0 + 3, 3);
    for _ in 0..3 {
        assert_eq!(reported(a.0, a.1).unwrap(), blocks(a.0, a.1));
        assert_eq!(reported(b.0, b.1).unwrap(), blocks(b.0, b.1));
        assert!(writable(b.0));
        assert!(!quiet(block_of(a.0), block_of(a.1)) && !quiet(block_of(b.0), block_of(b.1)));
    }
    set_rest(0);
    reported(b.0, b.1).unwrap();
    reported(a.0, a.1).unwrap();
    assert!(!writable(a.0) && !writable(b.0));
}

/// Case 8.9.65, locked and (case 8.9.78) unlocked.
#[test]
fn written_blocks_rest_before_they_are_guarded() {
    let _serial = serial();
    written_blocks_rest(false);
    written_blocks_rest(true);
}

/// Case 8.9.66: a block written again right after its rest rests the hot
/// time (a second here, for a busy machine, where the case says 300 ms),
/// open across queries, the other view not clean meanwhile; after it both
/// are guarded and queries report nothing.
#[test]
fn blocks_written_again_rest_longer() {
    let _serial = serial();
    let _settings = Changed::plain(true);
    set_rest(3_000);
    set_hot(1_000_000);
    let shown = Shown::new(1, 2);
    let (a, b) = (shown.range(0), shown.range(1));
    reported(a.0, a.1).unwrap();
    reported(b.0, b.1).unwrap();
    std::thread::sleep(Duration::from_millis(1_010));
    reported(b.0, b.1).unwrap();
    reported(a.0, a.1).unwrap();
    assert!(!writable(b.0));
    poke(b.0 + 3, 3);
    std::thread::sleep(Duration::from_millis(10));
    reported(b.0, b.1).unwrap();
    reported(a.0, a.1).unwrap();
    assert!(!writable(b.0));
    poke(b.0 + 3, 4);
    for _ in 0..3 {
        std::thread::sleep(Duration::from_millis(10));
        assert_eq!(reported(b.0, b.1).unwrap(), blocks(b.0, b.1));
        assert!(writable(b.0));
        assert_eq!(reported(a.0, a.1).unwrap(), blocks(a.0, a.1));
    }
    std::thread::sleep(Duration::from_millis(1_050));
    reported(b.0, b.1).unwrap();
    reported(a.0, a.1).unwrap();
    assert!(!writable(a.0) && !writable(b.0));
    assert_eq!(reported(a.0, a.1).unwrap(), Vec::<u64>::new());
    assert_eq!(reported(b.0, b.1).unwrap(), Vec::<u64>::new());
}

/// Case 8.9.71: block sets behave as sets under random inserts and
/// removes, ranges across 4 GiB pieces included.
#[test]
fn block_sets_are_sets() {
    let mut set = BlockSet::new();
    let mut model = std::collections::BTreeSet::new();
    let mut noise: u64 = 0x1234_5678_9ABC_DEF1;
    for _ in 0..40_000 {
        noise ^= noise << 13;
        noise ^= noise >> 7;
        noise ^= noise << 17;
        let block = 65_536 * 3 - 200 + noise % 400;
        if noise >> 60 < 9 {
            assert_eq!(set.insert(block), model.insert(block));
        } else {
            assert_eq!(set.remove(block), model.remove(&block));
        }
    }
    let first = 65_536 * 3 - 150;
    let last = 65_536 * 3 + 120;
    let inside: Vec<u64> = model.range(first..last).copied().collect();
    assert_eq!(set.within(first, last).collect::<Vec<_>>(), inside);
    assert_eq!(set.first_from(first), inside.first().copied());
    set.remove_range(first, last);
    set.insert_range(first + 10, first + 20);
    for block in first..last {
        model.remove(&block);
    }
    for block in first + 10..first + 20 {
        model.insert(block);
    }
    assert_eq!(
        set.within(0, u64::MAX).collect::<Vec<_>>(),
        model.iter().copied().collect::<Vec<_>>()
    );
    assert_eq!(set.len(), model.len() as u64);
    assert!(set.contains_all(first + 10, first + 20));
    assert!(!set.contains_all(first + 9, first + 20));
}

/// Block sets agree with a plain set of blocks under random ranges added
/// and taken out across words and 4 GiB pieces: the blocks of a range,
/// the first from a place on, whether a range is whole, and the count.
#[test]
fn block_set_ranges_agree_with_a_plain_set() {
    let mut set = BlockSet::new();
    let mut model = std::collections::BTreeSet::new();
    let mut noise: u64 = 0x0F1E_2D3C_4B5A_6978;
    let mut next = |below: u64| {
        noise ^= noise << 13;
        noise ^= noise >> 7;
        noise ^= noise << 17;
        noise % below
    };
    let around = 65_536 * 5 - 3_000;
    for _ in 0..2_000 {
        let first = around + next(6_000);
        let last = first + next(300);
        match next(4) {
            0 | 1 => {
                set.insert_range(first, last);
                model.extend(first..last);
            }
            2 => {
                set.remove_range(first, last);
                for block in first..last {
                    model.remove(&block);
                }
            }
            _ => {}
        }
        let from = around + next(6_000);
        let to = from + next(700);
        assert_eq!(
            set.within(from, to).collect::<Vec<_>>(),
            model.range(from..to).copied().collect::<Vec<_>>()
        );
        assert_eq!(set.first_from(from), model.range(from..).next().copied());
        assert_eq!(
            set.contains_all(from, to),
            (from..to).all(|block| model.contains(&block))
        );
        assert_eq!(set.len(), model.len() as u64);
    }
}

/// A guard's look and the publishing of quiet blocks go a word at a time
/// and agree with a look block by block, over random clean, absent and
/// held blocks and blocks written beside, being opened or written through
/// another view, in ranges across words, far from any memory a test maps.
#[test]
fn looks_by_words_agree_with_looks_by_blocks() {
    let _serial = serial();
    let settings = crate::settings::get();
    let light = settings
        .light
        .swap(true, std::sync::atomic::Ordering::Relaxed);
    let mut book = Book::new();
    let base = 1_500_000_000_u64;
    let span = 640;
    let mut noise: u64 = 0x5DEE_CE66_D1CE_4E5B;
    let mut next = |below: u64| {
        noise ^= noise << 13;
        noise ^= noise >> 7;
        noise ^= noise << 17;
        noise % below
    };
    for block in base..base + span {
        match next(8) {
            0..=3 => {
                book.clean.insert(block);
            }
            4 => {
                book.absent.insert(block);
            }
            5 => {
                book.held.insert(block);
            }
            _ => {}
        }
        for (bits, one_in) in [(&BESIDE, 5), (&OPENING, 9), (&ALIAS_WRITTEN, 11)] {
            if next(one_in) == 0 {
                bits.set(block);
            }
        }
    }
    let unsettled = |block: u64| OPENING.test(block) || ALIAS_WRITTEN.test(block);
    for _ in 0..300 {
        let first = base + next(span);
        let last = (first + next(200)).min(base + span);
        let by_blocks: Vec<u64> = (first..last)
            .filter(|&block| {
                let clean = book.clean.contains(block) && !BESIDE.test(block);
                (!clean && !book.absent.contains(block)) || unsettled(block)
            })
            .collect();
        assert_eq!(super::written_blocks(&book, first, last), by_blocks);
    }
    let (first, last) = (base + 37, base + span - 41);
    let found: Vec<u64> = (first..last).collect();
    super::publish_in(&book, &found);
    for block in base..base + span {
        let settled = book.clean.contains(block) || book.held.contains(block);
        let quiet =
            (first..last).contains(&block) && settled && !unsettled(block) && !BESIDE.test(block);
        assert_eq!(QUIET.test(block), quiet, "block {}", block - base);
    }
    for bits in [&BESIDE, &OPENING, &ALIAS_WRITTEN, &QUIET] {
        bits.clear_range(base, base + span);
    }
    settings
        .light
        .store(light, std::sync::atomic::Ordering::Relaxed);
}

/// The lock-free guard query finds a range guarded when any of its blocks
/// is read-only by the guards, and not otherwise, far from any memory a
/// test maps.
#[test]
fn ranges_with_read_only_blocks_are_guarded() {
    let base = 1_600_000_000_u64;
    let at = |block: u64| usize::try_from(block << 16).unwrap();
    READ_ONLY.set(base + 3);
    let found = [
        super::guarded(at(base), at(base + 3)),
        super::guarded(at(base), at(base + 4)),
        super::guarded(at(base + 3) + 100, at(base + 3) + 200),
    ];
    READ_ONLY.clear(base + 3);
    assert_eq!(found, [false, true, true]);
}

/// Case 8.9.72: bits go at every view: queried alternately both views
/// become quiet; a write through one view's second block leaves the first
/// blocks quiet at both and the second blocks quiet at neither, and both
/// views then report it at a stamp above the earlier one.
fn bits_go_at_every_view(unlocked: bool) {
    let _settings = Changed::plain(unlocked);
    let shown = Shown::new(2, 2);
    let (a, b) = (shown.range(0), shown.range(1));
    for _ in 0..3 {
        reported(a.0, a.1).unwrap();
        reported(b.0, b.1).unwrap();
    }
    let (a0, b0) = (block_of(a.0), block_of(b.0));
    assert!(quiet(a0, a0 + 2) && quiet(b0, b0 + 2));
    let before = crate::log::LOG.read().stamp_of(a0 + 1);
    poke(shown.at(0, 1, 9), 1);
    assert!(quiet(a0, a0 + 1) && quiet(b0, b0 + 1));
    assert!(!quiet(a0 + 1, a0 + 2) && !quiet(b0 + 1, b0 + 2));
    assert_eq!(reported(a.0, a.1).unwrap(), vec![a0 + 1]);
    assert_eq!(reported(b.0, b.1).unwrap(), vec![b0 + 1]);
    assert!(crate::log::LOG.read().stamp_of(a0 + 1) > before);
    assert!(crate::log::LOG.read().stamp_of(b0 + 1) > before);
}

/// Case 8.9.72, locked and (case 8.9.78) unlocked.
#[test]
fn bits_go_with_every_view() {
    let _serial = serial();
    bits_go_at_every_view(false);
    bits_go_at_every_view(true);
}

/// Case 8.9.73: what the kernel writes through one view is not guarded at
/// another while it writes, and is reported once more after.
#[test]
fn kernel_writes_through_one_view() {
    let _serial = serial();
    let _settings = Changed::plain(true);
    let shown = Shown::new(1, 2);
    let (one, two) = (shown.range(0), shown.range(1));
    reported(one.0, one.1).unwrap();
    reported(two.0, two.1).unwrap();
    let window = kernel::kernel_will_write(two.0, 64);
    for _ in 0..2 {
        assert_eq!(reported(one.0, one.1).unwrap(), blocks(one.0, one.1));
        assert!(writable(two.0));
    }
    assert!(!super::written_since_taken(one.0, 64));
    assert!(kernel_read(two.0, 64));
    drop(window);
    assert_eq!(reported(one.0, one.1).unwrap(), blocks(one.0, one.1));
    reported(two.0, two.1).unwrap();
    assert!(!writable(two.0));
    assert_eq!(reported(one.0, one.1).unwrap(), Vec::<u64>::new());
    poke(two.0 + 1, 1);
    assert_eq!(reported(two.0, two.1).unwrap(), blocks(two.0, two.1));
}

/// Case 8.9.74: bytes landed beside the guard at one view are reported at
/// the other at a higher stamp, and the 4 KiB page landed lately while the
/// next did not.
#[test]
fn landings_beside_guards_reach_every_view() {
    let _serial = serial();
    let _settings = Changed::plain(true);
    let shown = Shown::new(1, 2);
    let (a, b) = (shown.range(0), shown.range(1));
    reported(a.0, a.1).unwrap();
    reported(b.0, b.1).unwrap();
    let before = crate::log::LOG.read().stamp_of(block_of(b.0));
    let (stamp, previous) = super::landed_beside(a.0 + 0x2000, 0x100, 500);
    assert_eq!(previous.len(), 1);
    assert!(stamp > before);
    let mut found = Vec::new();
    crate::ask::query(b.0, b.1, true, &mut found).unwrap();
    assert_eq!(found, vec![(block_of(b.0), stamp)]);
    assert!(super::landed_lately(a.0 + 0x2000, 1, 500, 2));
    assert!(super::landed_lately(b.0 + 0x2000, 1, 500, 2));
    assert!(!super::landed_lately(a.0 + 0x3000, 1, 500, 2));
}

/// Case 8.9.75: a view being split leaves its pages unguarded elsewhere
/// during the change; after it, one more report, then nothing.
#[test]
fn split_views_leave_other_views_open() {
    let _serial = serial();
    let _settings = Changed::plain(true);
    let shown = Shown::new(3, 1);
    let other = ravana_sys::vm::reserve_placeholder(3 * BLOCK, HIGH).unwrap();
    shown.map_at(other, 0, 3 * BLOCK);
    let a = shown.range(0);
    let b = (other, other + 3 * BLOCK);
    reported(a.0, a.1).unwrap();
    reported(b.0, b.1).unwrap();
    {
        let _change = mapping::change_begins();
        notices::view_splitting(b.0, 3 * BLOCK);
        notices::unmapping(b.0, 3 * BLOCK);
        unmap(b.0);
        split(b.0, BLOCK);
        split(b.0 + BLOCK, BLOCK);
        assert_eq!(reported(a.0, a.1).unwrap(), blocks(a.0, a.1));
        assert_eq!(reported(a.0, a.1).unwrap(), blocks(a.0, a.1));
        for block in [0, 2] {
            let at = b.0 + block * BLOCK;
            ravana_sys::vm::map_view(
                shown.section.raw_handle(),
                at,
                (block * BLOCK) as u64,
                BLOCK,
            )
            .unwrap();
            notices::remapped(at, BLOCK);
            notices::view_mapped(at, BLOCK, shown.id, (block * BLOCK) as u64);
        }
    }
    assert_eq!(reported(a.0, a.1).unwrap(), blocks(a.0, a.1));
    assert_eq!(reported(a.0, a.1).unwrap(), Vec::<u64>::new());
    reported(b.0, b.1).unwrap();
    assert!(!writable(b.0) && !writable(b.0 + 2 * BLOCK));
    assert!(!writable(a.0) && !writable(a.0 + BLOCK));
    for block in [0, 2] {
        let at = b.0 + block * BLOCK;
        let _change = mapping::change_begins();
        notices::unmapping(at, BLOCK);
        unmap(at);
    }
    notices::freed(b.0, 3 * BLOCK);
    for block in 0..3 {
        release(b.0 + block * BLOCK);
    }
}

/// Case 8.9.76: a page shown at more than 64 places is guarded one view at
/// a time.
fn many_views_one_at_a_time(unlocked: bool) {
    let _settings = Changed::plain(unlocked);
    let mut shown = Shown::new(1, 2);
    for _ in 0..64 {
        shown.add_view();
    }
    let (a, b) = (shown.range(0), shown.range(1));
    reported(a.0, a.1).unwrap();
    assert!(writable(b.0));
    poke(a.0 + 4, 4);
    assert_eq!(reported(a.0, a.1).unwrap(), blocks(a.0, a.1));
}

/// Case 8.9.76, locked and (case 8.9.78) unlocked.
#[test]
fn pages_of_many_views_are_guarded_alone() {
    let _serial = serial();
    many_views_one_at_a_time(false);
    many_views_one_at_a_time(true);
}

/// Case 8.9.77: ranges past the end of the address space cover up to the
/// end without overflow.
#[test]
fn ranges_past_the_end_do_not_overflow() {
    let _serial = serial();
    let _settings = Changed::plain(true);
    let at = (1 << 47) - BLOCK;
    drop(kernel::kernel_will_write(at, usize::MAX - at + 7));
    kernel::our_write_coming(at, usize::MAX);
    kernel::memory_written(at, usize::MAX, true);
    notices::freed(at, usize::MAX);
    assert_eq!(super::blocks_of(at, usize::MAX), (block_of(at), 1 << 31));
}

/// Case 8.9.84: holes are known until the platform tells.
#[test]
fn holes_are_known_until_told() {
    let _serial = serial();
    let _settings = Changed::plain(true);
    let shown = Shown::new(3, 0);
    let base = ravana_sys::vm::reserve_placeholder(8 * BLOCK, HIGH).unwrap();
    for block in 1..8 {
        split(base + block * BLOCK, BLOCK);
    }
    shown.map_at(base + BLOCK, 0, BLOCK);
    shown.map_at(base + 5 * BLOCK, BLOCK, BLOCK);
    let (start, end) = (base, base + 8 * BLOCK);
    let first = block_of(base);
    assert_eq!(reported(start, end).unwrap(), blocks(start, end));
    assert!(quiet(first, first + 8));
    poke(base + 5 * BLOCK + 1, 1);
    assert!(!quiet(first, first + 8));
    assert_eq!(reported(start, end).unwrap(), vec![first + 5]);
    shown.map_at(base + 2 * BLOCK, 2 * BLOCK, BLOCK);
    let found = reported(start, end).unwrap();
    assert!(found.contains(&(first + 2)));
    poke(base + 2 * BLOCK, 2);
    assert!(reported(start, end).unwrap().contains(&(first + 2)));
    {
        let _change = mapping::change_begins();
        notices::unmapping(base + 5 * BLOCK, BLOCK);
        unmap(base + 5 * BLOCK);
    }
    assert!(reported(start, end).unwrap().contains(&(first + 5)));
    reported(start, end).unwrap();
    assert!(quiet(first, first + 8));
    notices::allocated(base, BLOCK);
    assert!(!quiet(first, first + 1));
    let found = reported(start, end).unwrap();
    assert!(!found.contains(&first));
    assert!(!quiet(first, first + 1));
    assert_eq!(ravana_sys::vm::is_placeholder(base), Some(true));
    let plain = ravana_sys::vm::allocate(None, BLOCK, 0x2000, 0x04, HIGH).unwrap();
    assert_eq!(ravana_sys::vm::is_placeholder(plain), Some(false));
    release(plain);
    super::check_held_holes();
    assert!(quiet(first + 3, first + 5));
    for at in [base + BLOCK, base + 2 * BLOCK] {
        let _change = mapping::change_begins();
        notices::unmapping(at, BLOCK);
        unmap(at);
    }
    notices::freed(base, 8 * BLOCK);
    for block in 0..8 {
        release(base + block * BLOCK);
    }
}

/// Case 8.9.86: bits go with everything that makes a block the game's to
/// write or forgets it: remap, a write, an announcement, and an unmap then
/// a remap each leave block 0 not quiet and block 1 quiet.
#[test]
fn bits_go_with_every_change() {
    let _serial = serial();
    let _settings = Changed::plain(true);
    let shown = Shown::new(2, 0);
    let base = ravana_sys::vm::reserve_placeholder(2 * BLOCK, HIGH).unwrap();
    split(base + BLOCK, BLOCK);
    shown.map_at(base, 0, BLOCK);
    shown.map_at(base + BLOCK, BLOCK, BLOCK);
    let (start, end) = (base, base + 2 * BLOCK);
    let first = block_of(start);
    let settle = || {
        reported(start, end).unwrap();
        reported(start, end).unwrap();
        assert!(quiet(first, first + 2));
    };
    settle();
    notices::remapped(start, BLOCK);
    notices::view_mapped(start, BLOCK, shown.id, 0);
    assert!(!quiet(first, first + 1) && quiet(first + 1, first + 2));
    settle();
    poke(start + 2, 2);
    assert!(!quiet(first, first + 1) && quiet(first + 1, first + 2));
    settle();
    kernel::our_write_coming(start + 3, 1);
    assert!(!quiet(first, first + 1) && quiet(first + 1, first + 2));
    settle();
    {
        let _change = mapping::change_begins();
        notices::unmapping(start, BLOCK);
        unmap(start);
    }
    shown.map_at(start, 0, BLOCK);
    assert!(!quiet(first, first + 1) && quiet(first + 1, first + 2));
    for at in [base, base + BLOCK] {
        let _change = mapping::change_begins();
        notices::unmapping(at, BLOCK);
        unmap(at);
    }
    notices::freed(base, 2 * BLOCK);
    release(base);
    release(base + BLOCK);
}

/// Puts `byte` beside the guard of the block holding `address`, through
/// Ravana's own view of its page, with `weight` units.
fn put_byte(address: usize, byte: u8, weight: u32) -> Put {
    put_beside(block_of(address), weight, |distance| {
        ravana_sys::safe::write(address.wrapping_add_signed(distance), &[byte])
    })
}

/// Case 8.9.67: bytes put beside a guard are reported once at every view,
/// the block staying read-only and not quiet; past its share of 32 units
/// a put is full, and a query takes the share back; once the game writes
/// through the view itself, puts are refused.
#[test]
fn puts_beside_guards() {
    let _serial = serial();
    let _settings = Changed::plain(true);
    let shown = Shown::new(1, 2);
    let (a, b) = (shown.range(0), shown.range(1));
    for _ in 0..2 {
        reported(a.0, a.1).unwrap();
        reported(b.0, b.1).unwrap();
    }
    assert_eq!(put_byte(a.0 + 10, 0x5A, 8), Put::Done);
    assert_eq!(peek(a.0 + 10), 0x5A);
    assert_eq!(peek(b.0 + 10), 0x5A);
    assert!(!writable(a.0));
    assert!(!quiet(block_of(a.0), block_of(a.1)) && !quiet(block_of(b.0), block_of(b.1)));
    assert_eq!(reported(a.0, a.1).unwrap(), blocks(a.0, a.1));
    assert_eq!(reported(b.0, b.1).unwrap(), blocks(b.0, b.1));
    assert_eq!(reported(a.0, a.1).unwrap(), Vec::<u64>::new());
    assert_eq!(reported(b.0, b.1).unwrap(), Vec::<u64>::new());
    for round in 0..4 {
        assert_eq!(put_byte(a.0 + 20 + round, 1, 8), Put::Done);
    }
    assert_eq!(put_byte(a.0 + 30, 1, 8), Put::Full);
    assert_eq!(reported(a.0, a.1).unwrap(), blocks(a.0, a.1));
    assert_eq!(put_byte(a.0 + 30, 2, 8), Put::Done);
    poke(a.0 + 40, 3);
    assert_eq!(put_byte(a.0 + 50, 4, 8), Put::Cannot);
}

/// Case 8.9.79: an unlocked fault is settled by the next lock holder.
#[test]
fn unlocked_faults_are_settled() {
    let _serial = serial();
    let _settings = Changed::plain(true);
    let shown = Shown::new(1, 2);
    let (one, two) = (shown.range(0), shown.range(1));
    for _ in 0..2 {
        reported(one.0, one.1).unwrap();
        reported(two.0, two.1).unwrap();
    }
    let (first_one, first_two) = (block_of(one.0), block_of(two.0));
    assert!(quiet(first_one, first_one + 1) && quiet(first_two, first_two + 1));
    poke(two.0 + 6, 6);
    assert!(writable(two.0) && !writable(one.0));
    assert!(!quiet(first_one, first_one + 1) && !quiet(first_two, first_two + 1));
    {
        let held = book();
        assert!(!OPENING.test(first_two) && !ALIAS_WRITTEN.test(first_one));
        assert!(!held.read_only.contains(first_two) && !held.clean.contains(first_two));
        assert!(held.read_only.contains(first_one) && !held.clean.contains(first_one));
    }
    assert_eq!(reported(two.0, two.1).unwrap(), blocks(two.0, two.1));
    assert_eq!(reported(one.0, one.1).unwrap(), blocks(one.0, one.1));
    assert!(!writable(one.0) && !writable(two.0));
    assert_eq!(reported(one.0, one.1).unwrap(), Vec::<u64>::new());
    assert_eq!(reported(two.0, two.1).unwrap(), Vec::<u64>::new());
}

/// Case 8.9.80: an unsettled block is reported and left alone until its
/// settle entry is taken by the next lock holder.
#[test]
fn unsettled_blocks_are_left_alone() {
    let _serial = serial();
    let _settings = Changed::plain(true);
    let shown = Shown::new(1, 2);
    let (one, two) = (shown.range(0), shown.range(1));
    for _ in 0..2 {
        reported(one.0, one.1).unwrap();
        reported(two.0, two.1).unwrap();
    }
    let (first_one, first_two) = (block_of(one.0), block_of(two.0));
    OPENING.set(first_two);
    BESIDE.set(first_one);
    BESIDE.set(first_two);
    ALIAS_WRITTEN.set(first_one);
    QUIET.clear(first_one);
    QUIET.clear(first_two);
    for _ in 0..2 {
        assert_eq!(reported(one.0, one.1).unwrap(), blocks(one.0, one.1));
        assert_eq!(reported(two.0, two.1).unwrap(), blocks(two.0, two.1));
        assert!(!writable(one.0) && !writable(two.0));
        assert!(!quiet(first_one, first_one + 1) && !quiet(first_two, first_two + 1));
    }
    assert!(!super::make_other_read_only(&mut book(), first_two));
    crate::os::protect(two.0, BLOCK, crate::os::READ_WRITE).unwrap();
    {
        let mut queue = UNLOCKED.lock().unwrap();
        queue.push(Unlocked {
            block: first_two,
            at: std::time::Instant::now(),
            others: Some(vec![first_one]),
            hot: 0,
            changed: true,
        });
        UNLOCKED_COUNT.store(queue.len(), std::sync::atomic::Ordering::SeqCst);
    }
    {
        let held = book();
        assert!(!OPENING.test(first_two) && !ALIAS_WRITTEN.test(first_one));
        assert!(!held.read_only.contains(first_two) && !held.clean.contains(first_two));
        assert!(held.read_only.contains(first_one) && !held.clean.contains(first_one));
    }
    assert_eq!(reported(two.0, two.1).unwrap(), blocks(two.0, two.1));
    assert_eq!(reported(one.0, one.1).unwrap(), blocks(one.0, one.1));
    assert_eq!(reported(one.0, one.1).unwrap(), Vec::<u64>::new());
}
