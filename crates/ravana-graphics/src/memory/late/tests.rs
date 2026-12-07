//! What shaders wrote, landed at the game's first touch.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use ravana_sys::vm::{self, Placement};

use super::{
    HOT, LEFT, LEFT_FIRSTS, TESTED, changed, defer_in, hot_place, keep, kept, untold, watch_left,
};
use crate::memory::census::Class;

/// First touches are told as they come, each once.
#[test]
fn first_touches_are_told_as_they_come() {
    let firsts = Mutex::new(vec![1_u8, 2]);
    let told = AtomicUsize::new(0);
    assert_eq!(untold(&firsts, &told), [1, 2]);
    assert_eq!(untold(&firsts, &told), Vec::<u8>::new());
    firsts.lock().unwrap().push(3);
    assert_eq!(untold(&firsts, &told), [3]);
}

/// A page.
const PAGE: usize = 0x1000;

/// `MEM_RESERVE | MEM_COMMIT`.
const RESERVE_COMMIT: u32 = 0x3000;

/// `PAGE_READWRITE`.
const READ_WRITE: u32 = 0x04;

/// `MEM_RELEASE`.
const RELEASE: u32 = 0x8000;

/// Kept bytes over older ones cut those away, keeping what lies beside on
/// either side.
#[test]
fn newer_bytes_cut_older_ones() {
    let mut kept: BTreeMap<usize, Vec<u8>> = BTreeMap::new();
    keep(&mut kept, 100, vec![1; 10]);
    keep(&mut kept, 104, vec![2; 2]);
    keep(&mut kept, 120, vec![3; 4]);
    keep(&mut kept, 118, vec![4; 4]);
    let runs: Vec<(usize, Vec<u8>)> = kept.into_iter().collect();
    assert_eq!(
        runs,
        [
            (100, vec![1; 4]),
            (104, vec![2; 2]),
            (106, vec![1; 4]),
            (118, vec![4; 4]),
            (122, vec![3; 2]),
        ]
    );
}

/// The runs a landing changed are those of its parts where the card's
/// bytes differ from what the copy held, joined where they touch.
#[test]
fn changed_runs_within_parts() {
    let held = [0_u8; 16];
    let mut fetched = [0_u8; 16];
    fetched[2..5].fill(7);
    fetched[9] = 1;
    fetched[14] = 3;
    assert_eq!(
        changed(&fetched, &held, &[(0, 12), (13, 16)]),
        [(2, 5), (9, 10), (14, 15)]
    );
    assert_eq!(changed(&fetched, &held, &[(5, 9)]), []);
}

/// A landing held back keeps the card's changed bytes out of title memory
/// and its pages out of reach, the copy's side taking them now; the first
/// read puts them in beside the title's own bytes, and a landing in the
/// same block right after goes in at once; a window lands at once, and
/// memory freed while held lets its kept bytes go.
#[test]
fn landings_wait_for_the_first_touch() {
    TESTED.set(true);
    assert!(ravana_watch::fault::install());
    let base = vm::allocate(
        None,
        4 * PAGE,
        RESERVE_COMMIT,
        READ_WRITE,
        Placement::ANYWHERE,
    )
    .unwrap();
    let title = base + PAGE;
    assert!(ravana_sys::safe::write(title, &[0x55; 64]));
    let mut held = [0x55_u8; 64];
    let mut fetched = [0x55_u8; 64];
    fetched[8..16].fill(0xC3);
    cool(title);
    assert!(defer_in(
        Class::Heap,
        title,
        (&fetched, &mut held),
        &[(0, 64)]
    ));
    assert_eq!(held, fetched);
    assert!(!vm::readable(title, 1));
    let mut out = [0_u8; 64];
    assert!(ravana_sys::safe::read(title, &mut out));
    assert_eq!(&out[..8], &[0x55; 8]);
    assert_eq!(&out[8..16], &[0xC3; 8]);
    assert_eq!(&out[16..], &[0x55; 48]);
    let mut again = [0x55_u8; 64];
    assert!(!defer_in(
        Class::Heap,
        title,
        (&fetched, &mut again),
        &[(0, 64)]
    ));
    let mut window = [0x55_u8; 16];
    assert!(!defer_in(
        Class::Window,
        base + 3 * PAGE,
        (&fetched[..16], &mut window),
        &[(0, 16)]
    ));
    let apart = vm::allocate(None, PAGE, RESERVE_COMMIT, READ_WRITE, Placement::ANYWHERE).unwrap();
    let mut held_apart = [0_u8; 8];
    cool(apart);
    assert!(defer_in(
        Class::Heap,
        apart + 8,
        (&[9; 8], &mut held_apart),
        &[(0, 8)]
    ));
    assert!(kept().range(apart..apart + PAGE).next().is_some());
    ravana_watch::notices::freed(apart, 0);
    assert!(kept().range(apart..apart + PAGE).next().is_none());
    let _ = unsafe { vm::free(apart, 0, RELEASE) };
    let _ = unsafe { vm::free(base, 0, RELEASE) };
    TESTED.set(false);
}

/// The touches told of ranges left on the card whose run starts at `at`:
/// whether each was Ravana's own, and whether a write.
fn left_touches(at: usize) -> Vec<(bool, bool)> {
    LEFT_FIRSTS
        .lock()
        .unwrap()
        .iter()
        .filter(|&&(start, _)| start == at)
        .map(|&(_, touch)| (touch.ours, touch.write))
        .collect()
}

/// The address `at` as a `u64`.
fn wide(at: usize) -> u64 {
    u64::try_from(at).unwrap()
}

/// Forgets any touch of the block holding `at`, as memory another test
/// touched and freed may come back at the same address.
fn cool(at: usize) {
    HOT[hot_place(at)].1.store(0, Ordering::Relaxed);
}

/// A range left on the card is held with nothing kept: the game's read of
/// it runs on over title memory as it did, is told as a read and lets the
/// range go, and its block, touched just now, is not held again; one of
/// Ravana's own routines touching another is told apart.
#[test]
fn touches_of_ranges_left_on_the_card_are_counted() {
    TESTED.set(true);
    assert!(ravana_watch::fault::install());
    let base = vm::allocate(None, PAGE, RESERVE_COMMIT, READ_WRITE, Placement::ANYWHERE).unwrap();
    assert!(ravana_sys::safe::write(base, &[0x3C; 32]));
    cool(base);
    watch_left(wide(base + 4), wide(base + 20));
    assert!(!vm::readable(base, 1));
    let read =
        unsafe { std::ptr::read_volatile(std::ptr::with_exposed_provenance::<u8>(base + 8)) };
    assert_eq!(read, 0x3C);
    assert!(vm::readable(base, 1));
    assert_eq!(left_touches(base), [(false, false)]);
    assert!(
        LEFT.lock()
            .unwrap()
            .range(base..base + PAGE)
            .next()
            .is_none()
    );
    watch_left(wide(base + 4), wide(base + 20));
    assert!(vm::readable(base, 1));
    let other = vm::allocate(None, PAGE, RESERVE_COMMIT, READ_WRITE, Placement::ANYWHERE).unwrap();
    cool(other);
    watch_left(wide(other), wide(other + 16));
    assert!(!vm::readable(other, 1));
    assert!(ravana_sys::safe::write(other, &[0x7E; 16]));
    assert_eq!(left_touches(other), [(true, true)]);
    let mut out = [0_u8; 16];
    assert!(ravana_sys::safe::read(other, &mut out));
    assert_eq!(out, [0x7E; 16]);
    let _ = unsafe { vm::free(other, 0, RELEASE) };
    let _ = unsafe { vm::free(base, 0, RELEASE) };
    TESTED.set(false);
}
