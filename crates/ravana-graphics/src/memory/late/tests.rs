//! What shaders wrote, landed at the game's first touch.

use std::collections::BTreeMap;

use ravana_sys::vm::{self, Placement};

use super::{TESTED, changed, defer_in, keep, kept};
use crate::memory::census::Class;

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
