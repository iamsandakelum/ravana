//! Runs of the game's memory held back until their first touch.

use std::sync::{Mutex, MutexGuard, PoisonError};

use ravana_sys::vm;

use super::{Touch, forget, hold, install, land_over, runs};
use crate::tests::{COMMIT, HIGH, peek, poke, release, serial};

/// A page.
const PAGE: usize = 0x1000;

/// `PAGE_READWRITE`.
const READ_WRITE: u32 = 0x04;

/// `PAGE_READONLY`.
const READ_ONLY: u32 = 0x02;

/// `MEM_RESERVE`.
const RESERVE: u32 = 0x2000;

/// What the test's lander puts in: each run of bytes by its first byte.
static PUT: Mutex<Vec<(usize, Vec<u8>)>> = Mutex::new(Vec::new());

/// The runs the lander was asked for, with whether Ravana's own routine
/// touched each.
static ASKED: Mutex<Vec<(usize, usize, bool)>> = Mutex::new(Vec::new());

/// Whether each touch the lander was told of was a write.
static WRITES: Mutex<Vec<bool>> = Mutex::new(Vec::new());

/// The runs the forgetter was told of.
static FORGOTTEN: Mutex<Vec<(usize, usize)>> = Mutex::new(Vec::new());

/// A held list of the test's.
fn lock<T>(list: &'static Mutex<T>) -> MutexGuard<'static, T> {
    list.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The test's forgetter: notes the run.
fn forgetter(start: usize, end: usize) {
    lock(&FORGOTTEN).push((start, end));
}

/// The test's lander: puts in every run of bytes kept for the run's pages
/// and notes the ask.
fn lander(start: usize, end: usize, touch: Touch) {
    lock(&ASKED).push((start, end, touch.ours));
    lock(&WRITES).push(touch.write);
    for (at, bytes) in lock(&PUT).iter() {
        if *at >= start && at + bytes.len() <= end {
            assert!(ravana_sys::safe::write(*at, bytes));
        }
    }
}

/// Four committed pages above 4 GiB, read-write, let go and freed on drop.
struct Pages {
    /// The first byte.
    base: usize,
}

impl Pages {
    /// Commits four pages, the handler and the test's lander installed, the
    /// lists emptied.
    fn new() -> Self {
        assert!(crate::fault::install());
        let _ = install(lander, forgetter);
        lock(&PUT).clear();
        lock(&ASKED).clear();
        lock(&WRITES).clear();
        lock(&FORGOTTEN).clear();
        let base = vm::allocate(None, 4 * PAGE, RESERVE | COMMIT, READ_WRITE, HIGH).unwrap();
        Self { base }
    }

    /// The first byte of page `index`.
    const fn page(&self, index: usize) -> usize {
        self.base + index * PAGE
    }
}

impl Drop for Pages {
    /// Lets the runs go and frees the pages.
    fn drop(&mut self) {
        forget(self.base, 0);
        release(self.base);
    }
}

/// A run is held as whole pages, out of reach; a read of one of Ravana's
/// own routines lands it, the lander told whose touch it was, and reads
/// what was put in, the pages readable again and nothing held after.
#[test]
fn a_first_read_lands_its_run() {
    let _serial = serial();
    let pages = Pages::new();
    let at = pages.page(1) + 100;
    lock(&PUT).push((at, vec![0xAB; 64]));
    assert_eq!(hold(at, at + 64), Some((pages.page(1), pages.page(2))));
    assert!(!vm::readable(at, 1));
    let mut out = [0_u8; 64];
    assert!(ravana_sys::safe::read(at, &mut out));
    assert_eq!(out, [0xAB; 64]);
    assert!(vm::readable(at, 64));
    assert_eq!(*lock(&ASKED), [(pages.page(1), pages.page(2), true)]);
    assert_eq!(runs(), Vec::<(usize, usize)>::new());
}

/// The plain handler of the fault-tolerant routines, asked for once the
/// watch's handler is in place, as a test of another crate may ask for it
/// at any moment, is not put in front of it: a read of one of Ravana's own
/// routines still lands a held run rather than failing before the watch's
/// handler sees it.
#[test]
fn the_plain_handler_stays_behind_the_watch() {
    let _serial = serial();
    let pages = Pages::new();
    assert!(ravana_sys::safe::install());
    let at = pages.page(3) + 32;
    lock(&PUT).push((at, vec![0x5D; 16]));
    assert!(hold(at, at + 16).is_some());
    let mut out = [0_u8; 16];
    assert!(ravana_sys::safe::read(at, &mut out));
    assert_eq!(out, [0x5D; 16]);
}

/// The game's store lands the run first, its own byte going in after what
/// was put in, the lander told it was the game's touch; the game's load of
/// another held run lands that one.
#[test]
fn the_game_s_touches_land_first() {
    let _serial = serial();
    let pages = Pages::new();
    let at = pages.page(2) + 8;
    lock(&PUT).push((at, vec![0x11; 16]));
    lock(&PUT).push((pages.page(0), vec![0x22; 4]));
    assert!(hold(at, at + 16).is_some());
    assert!(hold(pages.page(0), pages.page(0) + 4).is_some());
    poke(at + 3, 0x77);
    assert_eq!(peek(at), 0x11);
    assert_eq!(peek(at + 3), 0x77);
    assert_eq!(peek(pages.page(0) + 1), 0x22);
    let asked = lock(&ASKED).clone();
    assert_eq!(
        asked,
        [
            (pages.page(2), pages.page(3), false),
            (pages.page(0), pages.page(1), false)
        ]
    );
    assert_eq!(*lock(&WRITES), [true, false]);
}

/// Ranges that share a page join one run, and a range meeting two runs
/// joins them all; ranges on pages of their own stay apart.
#[test]
fn runs_sharing_pages_join() {
    let _serial = serial();
    let pages = Pages::new();
    assert!(hold(pages.page(0) + 10, pages.page(0) + 20).is_some());
    assert!(hold(pages.page(1) + 10, pages.page(1) + 20).is_some());
    assert_eq!(
        runs(),
        [
            (pages.page(0), pages.page(1)),
            (pages.page(1), pages.page(2))
        ]
    );
    assert_eq!(
        hold(pages.page(0) + 4000, pages.page(2) + 1),
        Some((pages.page(0), pages.page(3)))
    );
    assert_eq!(runs(), [(pages.page(0), pages.page(3))]);
    assert!(!vm::readable(pages.page(2), 1));
    assert_eq!(land_over(pages.page(2), pages.page(2) + 1), 1);
    assert!(vm::readable(pages.page(0), 3 * PAGE));
}

/// A reader that cannot fault has the runs it meets landed as asked, and
/// those it does not left held; memory the game frees lets its runs go
/// with nothing put in, the forgetter told of each.
#[test]
fn asked_and_freed_runs() {
    let _serial = serial();
    let pages = Pages::new();
    assert!(hold(pages.page(0), pages.page(0) + 1).is_some());
    assert!(hold(pages.page(3), pages.page(3) + 1).is_some());
    assert_eq!(land_over(pages.page(0), pages.page(1)), 1);
    assert_eq!(runs(), [(pages.page(3), pages.page(4))]);
    forget(pages.base, 0);
    assert_eq!(runs(), Vec::<(usize, usize)>::new());
    assert_eq!(lock(&ASKED).len(), 1);
    assert_eq!(*lock(&FORGOTTEN), [(pages.page(3), pages.page(4))]);
}

/// Pages of more than one protection, and empty ranges, are not held, and
/// nothing changes for them.
#[test]
fn mixed_protections_are_refused() {
    let _serial = serial();
    let pages = Pages::new();
    assert!(unsafe { vm::protect(pages.page(1), PAGE, READ_ONLY) }.is_ok());
    assert_eq!(hold(pages.page(0), pages.page(2)), None);
    assert!(vm::readable(pages.page(0), 2 * PAGE));
    assert_eq!(hold(pages.page(3), pages.page(3)), None);
    assert_eq!(runs(), Vec::<(usize, usize)>::new());
}
