use super::{Merged, copy, differ, install, merge_with, read, routine_at, write};
use crate::vm::{self, Placement};

/// Reserve and commit.
const COMMIT_RESERVE: u32 = 0x3000;

/// `MEM_RESERVE`.
const RESERVE: u32 = 0x2000;

/// `PAGE_READONLY`.
const READ_ONLY: u32 = 0x02;

/// `PAGE_READWRITE`.
const READ_WRITE: u32 = 0x04;

/// `PAGE_GUARD`.
const GUARD: u32 = 0x100;

/// `MEM_RELEASE`.
const RELEASE: u32 = 0x8000;

/// A page of 4 KiB.
const PAGE: usize = 0x1000;

/// Memory of `pages` 4 KiB pages, committed read-write, freed on drop.
struct Pages {
    /// The first byte.
    base: usize,
}

impl Pages {
    /// Commits `pages` pages.
    fn new(pages: usize) -> Self {
        let base = vm::allocate(
            None,
            pages * PAGE,
            COMMIT_RESERVE,
            READ_WRITE,
            Placement::ANYWHERE,
        )
        .unwrap();
        Self { base }
    }

    /// Fills `len` bytes at `offset` from `bytes`.
    fn fill(&self, offset: usize, bytes: &[u8]) {
        assert!(write(self.base + offset, bytes));
    }

    /// The `len` bytes at `offset`.
    fn bytes(&self, offset: usize, len: usize) -> Vec<u8> {
        let mut out = vec![0; len];
        assert!(read(self.base + offset, &mut out));
        out
    }
}

impl Drop for Pages {
    /// Frees the pages.
    fn drop(&mut self) {
        unsafe { vm::free(self.base, 0, RELEASE) }.unwrap();
    }
}

/// A small, repeatable source of noise.
struct Noise(u64);

impl Noise {
    /// The next 64 bits.
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    /// A number below `bound`.
    fn below(&mut self, bound: usize) -> usize {
        usize::try_from(self.next() % u64::try_from(bound).unwrap()).unwrap()
    }

    /// `len` bytes from a small alphabet, so equal bytes are common.
    fn bytes(&mut self, len: usize) -> Vec<u8> {
        (0..len)
            .map(|_| u8::try_from(self.next() % 3).unwrap())
            .collect()
    }
}

/// A copy onto a page made read-only reports failure, leaves the page
/// alone and does not end the process; a copy from reserved memory that
/// was never committed does the same.
#[test]
fn copies_over_guarded_pages_fail_safely() {
    assert!(install());
    let pages = Pages::new(2);
    pages.fill(PAGE, &[7; 64]);
    unsafe { vm::protect(pages.base + PAGE, PAGE, READ_ONLY) }.unwrap();
    let bytes = [1_u8; 64];
    assert!(!write(pages.base + PAGE + 8, &bytes));
    assert!(!copy(pages.base + PAGE - 16, bytes.as_ptr().addr(), 64));
    assert_eq!(pages.bytes(PAGE, 64), vec![7; 64]);
    unsafe { vm::protect(pages.base + PAGE, PAGE, READ_WRITE) }.unwrap();
    assert!(write(pages.base + PAGE + 8, &bytes));
    let reserved = vm::allocate(None, 0x1_0000, RESERVE, READ_WRITE, Placement::ANYWHERE).unwrap();
    let mut out = [0_u8; 16];
    assert!(!read(reserved + 0x100, &mut out));
    assert!(!read(0x10, &mut out));
    unsafe { vm::free(reserved, 0, RELEASE) }.unwrap();
}

/// A copy that reaches a guard page, as a read of a thread's stack does,
/// fails without ending the process and leaves the page guarded however
/// often it is touched, from or to; the page before it reads as ever, and
/// once its owner takes the guard off the page reads too, unchanged.
#[test]
fn guard_pages_fail_copies_and_stay_guarded() {
    assert!(install());
    let pages = Pages::new(3);
    pages.fill(0, &[3; 64]);
    pages.fill(PAGE, &[5; 64]);
    unsafe { vm::protect(pages.base + PAGE, PAGE, READ_WRITE | GUARD) }.unwrap();
    let guarded = || vm::query(pages.base + PAGE).unwrap().protect & GUARD != 0;
    let mut out = vec![0_u8; 3 * PAGE];
    for _ in 0..3 {
        assert!(!read(pages.base, &mut out));
        assert!(guarded());
    }
    assert!(!write(pages.base + PAGE + 8, &[1; 8]));
    assert!(guarded());
    assert_eq!(pages.bytes(0, 64), vec![3; 64]);
    unsafe { vm::protect(pages.base + PAGE, PAGE, READ_WRITE) }.unwrap();
    assert_eq!(pages.bytes(PAGE, 64), vec![5; 64]);
}

/// Only the routines' own instructions are theirs.
#[test]
fn routines_know_their_ranges() {
    let start = super::ravana_safe_copy as *const () as usize;
    assert!(routine_at(start).is_some());
    assert!(routine_at(routines_know_their_ranges as *const () as usize).is_none());
}

/// What a merge should leave: the game's memory and the held bytes.
fn expected(title: &[u8], now: &[u8], held: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let merged = title
        .iter()
        .zip(now.iter().zip(held))
        .map(|(&title, (&card, &kept))| if card == kept { title } else { card })
        .collect();
    (merged, now.to_vec())
}

/// Merges into writable memory put exactly the card's changed bytes in,
/// keep every other byte of the game's memory, and leave `held` equal to
/// the card's bytes, at every alignment and length inside one page, with
/// the AVX2 kernel and the scalar one alike.
#[test]
fn merges_match_the_model() {
    assert!(install());
    let pages = Pages::new(1);
    let mut noise = Noise(0x9E37_79B9_7F4A_7C15);
    for wide in [true, false] {
        for _ in 0..600 {
            let start = noise.below(PAGE - 8);
            let len = noise.below(PAGE - start).min(300);
            let title = noise.bytes(len);
            let now = noise.bytes(len);
            let mut held = noise.bytes(len);
            pages.fill(start, &title);
            let (want_title, want_held) = expected(&title, &now, &held);
            let merged = merge_with(pages.base + start, &now, &mut held, false, wide);
            assert!(merged.reached);
            assert_eq!(pages.bytes(start, len), want_title, "{wide} {start} {len}");
            assert_eq!(held, want_held);
        }
    }
}

/// One aligned block with three changed dwords stores those three and
/// counts one new block; stored bytes beside them stay the game's.
#[test]
fn merges_count_blocks_and_dwords() {
    assert!(install());
    let pages = Pages::new(1);
    for wide in [true, false] {
        pages.fill(64, &[9; 32]);
        let mut held = [0_u8; 32];
        let mut now = [0_u8; 32];
        now[0] = 1;
        now[9] = 2;
        now[31] = 3;
        let merged = merge_with(pages.base + 64, &now, &mut held, false, wide);
        assert_eq!(
            merged,
            Merged {
                new_units: 1,
                stored: 3,
                reached: true
            }
        );
        let mut want = [9_u8; 32];
        want[0] = 1;
        want[9] = 2;
        want[31] = 3;
        assert_eq!(pages.bytes(64, 32), want);
        assert_eq!(held, now);
        let again = merge_with(pages.base + 64, &now, &mut held, false, wide);
        assert_eq!(again.new_units, 0);
    }
}

/// A merge into memory made read-only does not reach it: the memory and
/// the held bytes stay, or the held bytes take the card's with `take`.
#[test]
fn merges_into_guarded_pages_report_and_keep() {
    assert!(install());
    let pages = Pages::new(1);
    pages.fill(0, &[5; 256]);
    unsafe { vm::protect(pages.base, PAGE, READ_ONLY) }.unwrap();
    for wide in [true, false] {
        for take in [false, true] {
            let now = [6_u8; 101];
            let mut held = [0_u8; 101];
            let merged = merge_with(pages.base + 3, &now, &mut held, take, wide);
            assert!(!merged.reached);
            assert_eq!(merged.stored, 0);
            assert_eq!(held, if take { now } else { [0; 101] });
            assert_eq!(pages.bytes(0, 256), vec![5; 256]);
        }
    }
    unsafe { vm::protect(pages.base, PAGE, READ_WRITE) }.unwrap();
}

/// Differences are found wherever they are, in whole groups and tails.
#[test]
fn finds_differences() {
    let mut noise = Noise(77);
    for len in [0, 1, 31, 127, 128, 129, 1000, 4096] {
        let a = noise.bytes(len);
        assert!(!differ(&a, &a.clone()));
        for _ in 0..8.min(len) {
            let mut b = a.clone();
            let at = noise.below(len);
            b[at] = b[at].wrapping_add(1);
            assert!(differ(&a, &b));
        }
    }
    assert!(differ(&[1, 2], &[1]));
}
