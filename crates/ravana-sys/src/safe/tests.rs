use super::{
    Merged, changed_keys, copy, differ, install, load_u8, load_u16, load_u32, load_u64, merge_with,
    read, record_keys, routine_at, write,
};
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
/// Records read where they lie give their keys: a tagged record its
/// third dword above its second, another 0; records before a page that
/// cannot be read are read and the count stops there.
#[test]
fn reads_record_keys_in_place() {
    assert!(install());
    let pages = Pages::new(2);
    let record = |tag: u32, low: u32, high: u32| {
        let mut bytes = [0_u8; 32];
        bytes[..4].copy_from_slice(&tag.to_le_bytes());
        bytes[4..8].copy_from_slice(&low.to_le_bytes());
        bytes[8..12].copy_from_slice(&high.to_le_bytes());
        bytes
    };
    let tag = 0x7676_3A52;
    pages.fill(0, &record(tag, 5, 7));
    pages.fill(32, &record(1, 5, 7));
    pages.fill(64, &record(tag, 0xFFFF_FFFF, 1));
    let mut keys = [9_u64; 3];
    assert_eq!(record_keys(pages.base, tag, &mut keys), 3);
    assert_eq!(keys, [7 << 32 | 5, 0, 1 << 32 | 0xFFFF_FFFF]);
    pages.fill(PAGE - 32, &record(tag, 2, 3));
    unsafe { vm::protect(pages.base + PAGE, PAGE, 0x01) }.unwrap();
    let mut keys = [9_u64; 4];
    assert_eq!(record_keys(pages.base + PAGE - 64, tag, &mut keys), 2);
    assert_eq!(keys[1], 3 << 32 | 2);
    unsafe { vm::protect(pages.base + PAGE, PAGE, READ_WRITE) }.unwrap();
    assert_eq!(record_keys(pages.base, tag, &mut []), 0);
}

/// The 32 bytes of a slot holding `tag` and the key words `low` and
/// `high`, the rest `fill`.
fn slot_bytes(tag: u32, (low, high): (u32, u32), fill: u8) -> [u8; 32] {
    let mut bytes = [fill; 32];
    bytes[..4].copy_from_slice(&tag.to_le_bytes());
    bytes[4..8].copy_from_slice(&low.to_le_bytes());
    bytes[8..12].copy_from_slice(&high.to_le_bytes());
    bytes
}

/// Records compared where they lie with the keys last seen: only those
/// whose key differs are found, in order, a slot of other bytes keying 0,
/// and the last seen take the new keys, so the same records again find
/// nothing; bytes past a record's key words change nothing. A page that
/// cannot be read ends the compare there, those before it found, and no
/// more records are compared than the places have room for.
#[test]
fn compares_record_keys_in_place() {
    assert!(install());
    let pages = Pages::new(2);
    let tag = 0x7676_3A52;
    let key = |low: u32, high: u32| u64::from(high) << 32 | u64::from(low);
    pages.fill(0, &slot_bytes(tag, (5, 7), 0));
    pages.fill(32, &slot_bytes(1, (5, 7), 0));
    pages.fill(64, &slot_bytes(2, (8, 8), 0));
    pages.fill(96, &slot_bytes(tag, (9, 1), 0));
    pages.fill(128, &slot_bytes(tag, (4, 4), 0));
    let mut last = [key(5, 7), 0, key(3, 3), key(9, 2), 0];
    let mut places = [77_u32; 5];
    assert_eq!(
        changed_keys(pages.base, tag, &mut last, &mut places),
        (5, 3)
    );
    assert_eq!(places[..3], [2, 3, 4]);
    assert_eq!(last, [key(5, 7), 0, 0, key(9, 1), key(4, 4)]);
    pages.fill(0, &slot_bytes(tag, (5, 7), 0xEE));
    assert_eq!(
        changed_keys(pages.base, tag, &mut last, &mut places),
        (5, 0)
    );
    let mut short = [0_u32; 2];
    let mut fresh = [0_u64; 5];
    assert_eq!(
        changed_keys(pages.base, tag, &mut fresh, &mut short),
        (2, 1)
    );
    assert_eq!(short[0], 0);
    assert_eq!(fresh, [key(5, 7), 0, 0, 0, 0]);
    pages.fill(PAGE - 32, &slot_bytes(tag, (2, 3), 0));
    unsafe { vm::protect(pages.base + PAGE, PAGE, 0x01) }.unwrap();
    let mut last = [9_u64; 4];
    let mut places = [0_u32; 4];
    assert_eq!(
        changed_keys(pages.base + PAGE - 64, tag, &mut last, &mut places),
        (2, 2)
    );
    assert_eq!(
        (places[..2].to_vec(), last),
        (vec![0, 1], [0, key(2, 3), 9, 9])
    );
    unsafe { vm::protect(pages.base + PAGE, PAGE, READ_WRITE) }.unwrap();
    assert_eq!(changed_keys(pages.base, tag, &mut [], &mut places), (0, 0));
}

/// Over a page of slots mixing records and other bytes at random, the
/// compare finds exactly the slots whose key the plain reading of keys
/// shows changed, and leaves the last seen equal to those keys.
#[test]
fn compares_like_the_keys_read() {
    assert!(install());
    let pages = Pages::new(1);
    let tag = 0x7676_3A52;
    let mut noise = Noise(0x2545_F491_4F6C_DD1D);
    let slots = PAGE / 32;
    let mut last: Vec<u64> = vec![0; slots];
    let mut places = vec![0_u32; slots];
    for round in 0..4 {
        for slot in 0..slots {
            if round == 0 || noise.below(8) == 0 {
                let tagged = if noise.below(2) == 0 { tag } else { 3 };
                let low = u32::try_from(noise.below(4)).unwrap();
                pages.fill(slot * 32, &slot_bytes(tagged, (low, 1), 0));
            }
        }
        let mut keys = vec![0_u64; slots];
        assert_eq!(record_keys(pages.base, tag, &mut keys), slots);
        let expected: Vec<u32> = (0..slots)
            .filter(|&slot| keys[slot] != last[slot])
            .map(|slot| u32::try_from(slot).unwrap())
            .collect();
        let (compared, found) = changed_keys(pages.base, tag, &mut last, &mut places);
        assert_eq!((compared, places[..found].to_vec()), (slots, expected));
        assert_eq!(last, keys);
    }
}

/// Bench, run alone: a round's compare of 32 blocks of 64 KiB, a record in
/// every other slot at random and one key in a hundred changed since the
/// last look, as rounds reread the blocks the game keeps writing: the keys
/// read into a list a piece of two blocks at a time and compared after,
/// against the compare as the records are read.
#[test]
#[ignore = "bench: cargo test --release -p ravana-sys a_rounds_compare_takes -- --ignored --nocapture"]
#[expect(clippy::print_stdout, reason = "a bench tells its numbers")]
fn a_rounds_compare_takes() {
    assert!(install());
    let block = 64 << 10;
    let blocks = 32;
    let slots = blocks * block / 32;
    let piece = 2 * block / 32;
    let pages = Pages::new(blocks * block / PAGE);
    let tag = 0x7676_3A52;
    let mut noise = Noise(0x9E37_79B9_7F4A_7C15);
    for slot in 0..slots {
        let tagged = if noise.below(2) == 0 { tag } else { 5 };
        let low = u32::try_from(noise.below(1 << 20)).unwrap();
        pages.fill(slot * 32, &slot_bytes(tagged, (low, 9), 0));
    }
    let mut last = vec![0_u64; slots];
    assert_eq!(record_keys(pages.base, tag, &mut last), slots);
    let changes: Vec<usize> = (0..slots / 100).map(|_| noise.below(slots)).collect();
    let mut places = vec![0_u32; piece];
    let mut found = 0_usize;
    let mut timed = |as_read: bool, last: &mut [u64]| {
        let mut best = std::time::Duration::MAX;
        for _ in 0..50 {
            for &slot in &changes {
                last[slot] ^= 1;
            }
            let at = std::time::Instant::now();
            for (index, part) in last.chunks_mut(piece).enumerate() {
                let records = pages.base + index * piece * 32;
                if as_read {
                    found += changed_keys(records, tag, part, &mut places).1;
                    continue;
                }
                let mut keys = vec![0_u64; part.len()];
                let read = record_keys(records, tag, &mut keys);
                for (seen, &key) in part.iter_mut().zip(&keys[..read]) {
                    if *seen != key {
                        *seen = key;
                        found += 1;
                    }
                }
            }
            best = best.min(at.elapsed());
        }
        best
    };
    let listed = timed(false, &mut last);
    let as_read = timed(true, &mut last);
    std::hint::black_box(found);
    let per = |time: std::time::Duration| {
        time.as_secs_f64() * 1e9 / f64::from(u32::try_from(slots).unwrap())
    };
    println!(
        "{slots} slots over {blocks} blocks, best of 50: keys listed then compared {:.1} us ({:.2} ns a slot), compared as read {:.1} us ({:.2} ns a slot)",
        listed.as_secs_f64() * 1e6,
        per(listed),
        as_read.as_secs_f64() * 1e6,
        per(as_read),
    );
}

#[test]
fn routines_know_their_ranges() {
    let start = super::ravana_safe_copy as *const () as usize;
    assert!(routine_at(start).is_some());
    for load in [
        super::ravana_safe_load8 as *const () as usize,
        super::ravana_safe_load16 as *const () as usize,
        super::ravana_safe_load32 as *const () as usize,
        super::ravana_safe_load64 as *const () as usize,
    ] {
        assert!(routine_at(load).is_some());
    }
    assert!(routine_at(routines_know_their_ranges as *const () as usize).is_none());
}

/// `PAGE_NOACCESS`.
const NO_ACCESS: u32 = 0x01;

/// The loads of one, two, four and eight bytes read what a copy reads, at
/// every place of a page's last 16 bytes, and fail where it fails: from a
/// page that cannot be read, across into one, from memory never
/// committed, and from a guard page, which stays guarded.
#[test]
fn loads_read_what_copies_read_and_fail_where_they_fail() {
    assert!(install());
    let pages = Pages::new(2);
    let bytes: Vec<u8> = (0..64_u8)
        .map(|byte| byte.wrapping_mul(37) ^ 0x5A)
        .collect();
    pages.fill(PAGE - 64, &bytes);
    for at in pages.base + PAGE - 16..pages.base + PAGE {
        let copied = |length: usize| {
            let mut out = [0_u8; 8];
            read(at, &mut out[..length]).then_some(u64::from_le_bytes(out))
        };
        assert_eq!(load_u8(at).map(u64::from), copied(1), "{at:#x}");
        let whole = |length: usize| at + length <= pages.base + PAGE;
        if whole(2) {
            assert_eq!(load_u16(at).map(u64::from), copied(2), "{at:#x}");
        }
        if whole(4) {
            assert_eq!(load_u32(at).map(u64::from), copied(4), "{at:#x}");
        }
        if whole(8) {
            assert_eq!(load_u64(at), copied(8), "{at:#x}");
        }
    }
    unsafe { vm::protect(pages.base + PAGE, PAGE, NO_ACCESS) }.unwrap();
    assert_eq!(load_u8(pages.base + PAGE), None);
    assert_eq!(load_u32(pages.base + PAGE - 2), None);
    assert_eq!(load_u64(pages.base + PAGE - 4), None);
    assert_eq!(
        load_u16(pages.base + PAGE - 2).map(u64::from),
        Some(u64::from(u16::from_le_bytes([bytes[62], bytes[63]])))
    );
    unsafe { vm::protect(pages.base + PAGE, PAGE, READ_WRITE | GUARD) }.unwrap();
    for _ in 0..3 {
        assert_eq!(load_u64(pages.base + PAGE), None);
        assert!(vm::query(pages.base + PAGE).unwrap().protect & GUARD != 0);
    }
    unsafe { vm::protect(pages.base + PAGE, PAGE, READ_WRITE) }.unwrap();
    let reserved = vm::allocate(None, 0x1_0000, RESERVE, READ_WRITE, Placement::ANYWHERE).unwrap();
    assert_eq!(load_u32(reserved + 0x100), None);
    assert_eq!(load_u64(0x10), None);
    unsafe { vm::free(reserved, 0, RELEASE) }.unwrap();
}

/// What a read of one, two, four and eight bytes of memory in the cache
/// costs as a copy and as one load, a bench: with `--ignored --nocapture`
/// in release, ten million reads of each width each way, five rounds, the
/// nanoseconds a read at the best round.
#[test]
#[ignore = "a bench: run with --ignored --nocapture, in release"]
#[expect(clippy::print_stdout, reason = "a bench tells its numbers")]
fn small_reads_cost() {
    assert!(install());
    let pages = Pages::new(1);
    pages.fill(0, &[0x3C; 64]);
    let at = pages.base + 8;
    let reads = 10_000_000_u32;
    let timed = |read_once: &dyn Fn(usize) -> u64| {
        (0..5)
            .map(|_| {
                let began = std::time::Instant::now();
                let mut sum = 0_u64;
                for step in 0..reads {
                    sum =
                        sum.wrapping_add(read_once(std::hint::black_box(at + (step & 7) as usize)));
                }
                std::hint::black_box(sum);
                began.elapsed().as_secs_f64() * 1e9 / f64::from(reads)
            })
            .fold(f64::MAX, f64::min)
    };
    for length in [1_usize, 2, 4, 8] {
        let copied = timed(&|at| {
            let mut out = [0_u8; 8];
            let _ = read(at, &mut out[..length]);
            u64::from_le_bytes(out)
        });
        let loaded = timed(&|at| match length {
            1 => load_u8(at).map_or(0, u64::from),
            2 => load_u16(at).map_or(0, u64::from),
            4 => load_u32(at).map_or(0, u64::from),
            _ => load_u64(at).unwrap_or(0),
        });
        println!("reads of {length} bytes: {copied:.2} ns as a copy, {loaded:.2} ns as one load");
    }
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

/// The plain handler never goes before the process's own: asked for once
/// the own handler is in place it is not added; in place before it, the
/// own handler is added after and so goes in front of it, the last added
/// running first; and an own handler that could not be placed leaves the
/// plain one wanted.
#[test]
fn the_plain_handler_never_goes_before_the_process_s_own() {
    let handled = std::sync::Mutex::new(false);
    let mut chain = Vec::new();
    assert!(super::mark_handled(&handled, || {
        chain.push("own");
        true
    }));
    assert!(super::place_plain(&handled, || {
        chain.push("plain");
        true
    }));
    assert_eq!(chain, ["own"]);
    let handled = std::sync::Mutex::new(false);
    let mut chain = Vec::new();
    assert!(super::place_plain(&handled, || {
        chain.push("plain");
        true
    }));
    assert!(super::mark_handled(&handled, || {
        chain.push("own");
        true
    }));
    assert_eq!(chain, ["plain", "own"]);
    let handled = std::sync::Mutex::new(false);
    assert!(!super::mark_handled(&handled, || false));
    let mut added = false;
    assert!(super::place_plain(&handled, || {
        added = true;
        true
    }));
    assert!(added);
}
