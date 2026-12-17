//! Spec 01 cases 8.1.1 to 8.1.6, the pieces copies are cut into, stale
//! planning, the tables of copies and the first-show meter, with values
//! of their own.

use std::time::{Duration, Instant};

use crate::memory::card::{Limits, join_last, limits_for, under_line};
use crate::memory::copy::{Notes, PAGE as PAGE_BYTES, Run};
use crate::memory::meter::{Meter, Reading};
use crate::memory::pieces::{
    PIECE, count, hashed, holding, join_ranges, join_runs, piece_runs, skew, span,
};
use crate::memory::table::{WINDOW, containing, peek, register, unregister, window_of};

/// No runs.
const NONE: [(u64, u64); 0] = [];

/// A small generator of numbers for the cases that ask for many.
struct Numbers(u64);

impl Numbers {
    /// The next number below `below`.
    fn below(&mut self, below: u64) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) % below.max(1)
    }
}

/// The runs of `start`'s copy of `length` bytes holding `ranges`, one bit
/// per piece set and read back as runs.
fn runs_by_bits(start: u64, length: u64, ranges: &[(u64, u64)]) -> Vec<(u64, u64)> {
    let mut bits = vec![false; usize::try_from(count(start, length)).unwrap_or(0)];
    for &(from, to) in ranges {
        let to = to.min(length);
        if from >= to {
            continue;
        }
        let (first, last) = holding(start, from, to);
        for piece in first..=last {
            if let Some(bit) = bits.get_mut(usize::try_from(piece).unwrap_or(usize::MAX)) {
                *bit = true;
            }
        }
    }
    let mut runs: Vec<(u64, u64)> = Vec::new();
    for (piece, &set) in bits.iter().enumerate() {
        let piece = piece as u64;
        if !set {
            continue;
        }
        match runs.last_mut() {
            Some((first, count)) if *first + *count == piece => *count += 1,
            _ => runs.push((piece, 1)),
        }
    }
    runs
}

/// Case 8.1.1: joining each range's pieces gives the runs one bit per
/// piece gives, for set copies and many drawn ones; nothing gives
/// nothing.
#[test]
fn piece_runs_two_ways() {
    let set = [
        (
            0x3000_2468_u64,
            150 * PIECE + 901,
            vec![(0, 1), (PIECE - 1, PIECE + 2), (9 * PIECE, 140 * PIECE)],
        ),
        (0x5000_0000, 48 * PIECE, vec![(0, 48 * PIECE), (3, 4)]),
    ];
    for (start, length, ranges) in set {
        assert_eq!(
            piece_runs(start, length, &ranges),
            runs_by_bits(start, length, &ranges)
        );
    }
    let mut numbers = Numbers(0x5EED);
    for start in [0x2000_0000_u64, 0x2000_2468, 0x2000_ffe0, 0] {
        for _ in 0..40 {
            let length = numbers.below(170 * PIECE + 61);
            let ranges: Vec<(u64, u64)> = (0..numbers.below(20))
                .map(|_| {
                    let from = numbers.below(length + PIECE);
                    (from, from + numbers.below(9 * PIECE))
                })
                .collect();
            assert_eq!(
                piece_runs(start, length, &ranges),
                runs_by_bits(start, length, &ranges),
                "{start:#x} {length}"
            );
        }
    }
    assert_eq!(piece_runs(0x1000, 4 * PIECE, &[]), NONE);
    assert_eq!(piece_runs(0x1000, 0, &[(0, 64)]), NONE);
    assert_eq!(piece_runs(0x1000, PIECE, &[(9, 9), (40, 12)]), NONE);
}

/// Case 8.1.2 and 8.1.5: runs and ranges join where they overlap or
/// touch, each piece once.
#[test]
fn runs_and_ranges_join() {
    let runs = [
        (70, 1),
        (6, 2),
        (7, 1),
        (8, 3),
        (70, 1),
        (12, 1),
        (71, 2),
        (200, 1),
    ];
    assert_eq!(join_runs(&runs), [(6, 5), (12, 1), (70, 3), (200, 1)]);
    assert_eq!(join_runs(&[]), NONE);
    let ranges = [(18, 25), (2, 7), (7, 9), (24, 40), (50, 51)];
    assert_eq!(join_ranges(&ranges), [(2, 9), (18, 40), (50, 51)]);
}

/// Case 8.1.3: the pieces of a span follow one another without gaps,
/// none over 64 KiB, and the compare's arithmetic cuts the same offsets.
#[test]
fn card_and_processor_cut_alike() {
    let length = 5 * PIECE + 8192;
    for start in [
        0,
        8192,
        PIECE - 32,
        PIECE,
        3 * PIECE + 0x2e00,
        0xc_a6f0_ce00,
    ] {
        let spans = [
            (0, length),
            (0, 1),
            (32, PIECE),
            (PIECE - 8, PIECE + 8),
            (2 * PIECE, length),
            (23_456, 4 * PIECE + 9),
        ];
        for (from, to) in spans {
            let (first, last) = holding(start, from, to);
            let mut next = from;
            for piece in first..=last {
                let (low, high) = span(start, length, piece);
                let shader_low = (piece * PIECE).saturating_sub(skew(start));
                let shader_high = ((piece + 1) * PIECE - skew(start)).min(length);
                assert_eq!((low, high), (shader_low, shader_high));
                let (cut_low, cut_high) = (low.max(from), high.min(to));
                assert_eq!(cut_low, next, "{start:#x} {from} {to} {piece}");
                assert!(cut_high - cut_low <= PIECE);
                next = cut_high;
            }
            assert_eq!(next, to);
        }
    }
}

/// Case 8.1.4: the bytes hashed of each piece are its offsets widened to
/// 16 bytes, the end at most the hash size.
#[test]
fn hashed_bytes_agree() {
    for start in [0, 0x20_0000, 0xc_4ead_b6c0, 0x11_2233_4408] {
        for size in [PIECE, 5 * PIECE, 2 << 20] {
            let length = size - 24;
            let hash_size = length.div_ceil(16) * 16;
            for piece in 0..count(start, length) {
                let (from, to) = span(start, length, piece);
                let (low, high) = hashed(start, length, piece, hash_size);
                assert_eq!(low, from / 16 * 16);
                assert_eq!(high, (to.div_ceil(16) * 16).min(hash_size));
            }
        }
    }
}

/// Case 8.1.6: the pieces cover a copy from its start to its end, each
/// cut at a 64 KiB line of title addresses, and a piece's own first and
/// last bytes are held by it alone.
#[test]
fn pieces_cover_a_copy() {
    let starts = [0, 3, 8192, PIECE - 3, PIECE, PIECE + 91, 5 * PIECE + 23_456];
    let lengths = [1, 300, PIECE - 3, PIECE, PIECE + 3, 3 * PIECE + 777];
    for start in starts {
        for length in lengths {
            let mut next = 0;
            for piece in 0..count(start, length) {
                let (from, to) = span(start, length, piece);
                assert_eq!(from, next);
                assert!(to > from);
                if piece > 0 {
                    assert_eq!((start + from) % PIECE, 0);
                }
                assert_eq!(holding(start, from, from + 1), (piece, piece));
                assert_eq!(holding(start, to - 1, to), (piece, piece));
                next = to;
            }
            assert_eq!(next, length);
        }
    }
}

/// The meter: a request waits until first shown, once; a forgotten one
/// waits no more; a reading tells what waits, the middle and the 99th
/// hundredth of the waits that ended, and the oldest wait, and clears the
/// ended ones.
#[test]
fn the_first_show_meter() {
    let mut meter = Meter::default();
    let start = Instant::now();
    let at = |millis: u64| start + Duration::from_millis(millis);
    for key in 0..100 {
        meter.requested(key, at(key));
    }
    meter.requested(7, at(5_000));
    for key in 0..98 {
        meter.shown(key, at(key + 10 + key * 2));
    }
    meter.shown(3, at(9_999));
    meter.requested(500, at(200));
    meter.forget(500);
    let reading = meter.read(at(2_100));
    let expected = Reading {
        waiting: 2,
        ended: 98,
        middle: Duration::from_millis(10 + 2 * 48),
        high: Duration::from_millis(10 + 2 * 97),
        oldest: Duration::from_millis(2_100 - 98),
    };
    assert_eq!(reading, expected);
    assert!(
        reading
            .line()
            .starts_with("first show: 2 waiting, 98 shown, p50 106 ms")
    );
    assert_eq!(meter.read(at(2_200)).ended, 0);
}

/// Spec 01 3.9's stale planning with values of its own: never-taken
/// pages are stale and unknown, pages written since they were taken are
/// stale and known, knowledge splits runs, pages wholly inside a range
/// are noted taken, and with light refresh a range taken whole stands for
/// the pages it holds in part.
#[test]
fn stale_runs() {
    let start = 0x20_0000_u64;
    let page = start / PAGE_BYTES;
    let mut notes = Notes {
        taken: vec![0; 3],
        ..Notes::default()
    };
    let run = |from: u64, to: u64, known: bool| Run { from, to, known };
    let bounds = (start, start + 3 * PAGE_BYTES);
    let first = notes.stale(
        bounds,
        (start + 0x100, start + 2 * PAGE_BYTES + 0x10),
        &[],
        4,
        false,
    );
    assert_eq!(
        first,
        [run(start + 0x100, start + 2 * PAGE_BYTES + 0x10, false)]
    );
    assert_eq!(notes.taken, [0, 4, 0]);
    let whole = (start, start + 3 * PAGE_BYTES);
    let second = notes.stale(bounds, whole, &[(page + 1, 6)], 9, false);
    assert_eq!(
        second,
        [
            run(start, start + PAGE_BYTES, false),
            run(start + PAGE_BYTES, start + 2 * PAGE_BYTES, true),
            run(start + 2 * PAGE_BYTES, start + 3 * PAGE_BYTES, false),
        ]
    );
    assert_eq!(notes.taken, [9, 9, 9]);
    assert_eq!(notes.stale(bounds, whole, &[(page, 5)], 11, false), []);
    let inside = (start + 0x40, start + 0x80);
    let third = notes.stale(bounds, inside, &[(page, 10)], 12, true);
    assert_eq!(third, [run(start + 0x40, start + 0x80, true)]);
    assert_eq!(notes.taken, [9, 9, 9]);
    assert_eq!(notes.stale(bounds, inside, &[(page, 10)], 13, true), []);
}

/// Spec 02 3.4's landing beside a change of mapping, with memory of its
/// own: title memory reserved and not committed reads as away at once
/// while no change is under way; a read begun while a change is under way,
/// which commits the page and writes it before it ends, lands once the
/// change is done.
#[test]
fn landings_wait_for_a_change_of_mapping() {
    use windows::Win32::System::Memory::{
        MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_NOACCESS, PAGE_READWRITE, VirtualAlloc,
        VirtualFree,
    };
    ravana_sys::probe::install();
    let reserved = unsafe { VirtualAlloc(None, 64 << 10, MEM_RESERVE, PAGE_NOACCESS) };
    assert!(!reserved.is_null());
    let at = reserved.addr();
    let mut bytes = [0_u8; 16];
    assert!(!crate::memory::copy::read_landing(at, &mut bytes));
    let (began, wait) = std::sync::mpsc::channel();
    let change = std::thread::spawn(move || {
        let changing = ravana_watch::mapping::change_begins();
        began.send(()).unwrap();
        std::thread::sleep(Duration::from_millis(50));
        let page = std::ptr::with_exposed_provenance_mut::<std::ffi::c_void>(at);
        let committed = unsafe { VirtualAlloc(Some(page), 4096, MEM_COMMIT, PAGE_READWRITE) };
        assert!(!committed.is_null());
        unsafe { committed.cast::<u8>().write_bytes(9, 16) };
        drop(changing);
    });
    wait.recv().unwrap();
    let landed = crate::memory::copy::read_landing(at, &mut bytes);
    change.join().unwrap();
    assert!(landed);
    assert_eq!(bytes, [9; 16]);
    unsafe { VirtualFree(reserved, 0, MEM_RELEASE) }.unwrap();
}

/// Spec 01 3.9's stale planning at a copy's edges, with values of its own:
/// a copy starting 4 KiB past a 64 KiB line and ending 2 KiB past one has
/// its first and last pages noted taken by a refresh of all of it, as their
/// parts in the copy lie inside the range, so the next refresh with
/// nothing written finds nothing stale; a range holding only part of an
/// edge page's part leaves it unnoted.
#[test]
fn stale_runs_at_copy_edges() {
    let start = 0x20_1000_u64;
    let end = 0x22_0800_u64;
    let mut notes = Notes {
        taken: vec![0; 3],
        ..Notes::default()
    };
    let first = notes.stale((start, end), (start, end), &[], 4, false);
    assert_eq!(
        first,
        [Run {
            from: start,
            to: end,
            known: false,
        }]
    );
    assert_eq!(notes.taken, [4, 4, 4]);
    assert_eq!(notes.stale((start, end), (start, end), &[], 5, false), []);
    let mut part = Notes {
        taken: vec![0; 3],
        ..Notes::default()
    };
    part.stale((start, end), (start + 0x1000, end), &[], 6, false);
    assert_eq!(part.taken, [0, 6, 6]);
}

/// Spec 01 3.1 and 3.4 with values of their own: the innermost buffer
/// object holding a range is found looking back, a range past every
/// object is in none, forgetting an object leaves the one around it, and
/// windows are cut on 4 MiB lines.
#[test]
fn buffer_objects_and_windows() {
    let outer = (0x7A00_0000_u64, 0x3000_u64, 0x7A11_usize);
    let inner = (0x7A00_1000_u64, 0x800_u64, 0x7A22_usize);
    register(outer.0, outer.1, outer.2);
    register(inner.0, inner.1, inner.2);
    assert_eq!(
        containing(0x7A00_1100, 0x100),
        Some((inner.0, inner.0 + inner.1, inner.2))
    );
    assert_eq!(
        containing(0x7A00_1700, 0x200),
        Some((outer.0, outer.0 + outer.1, outer.2))
    );
    assert_eq!(containing(0x7A00_4000, 4), None);
    assert!(peek(0x7A00_1100, 0x100).is_none());
    unregister(inner.0, inner.2);
    assert_eq!(
        containing(0x7A00_1100, 0x100),
        Some((outer.0, outer.0 + outer.1, outer.2))
    );
    unregister(outer.0, outer.2);
    assert_eq!(containing(0x7A00_1100, 0x100), None);
    assert_eq!(window_of(0x1234_5678, 0x1234_5680), (0x1200_0000, WINDOW));
    assert_eq!(
        window_of(0x123F_FFF0, 0x1240_0010),
        (0x1200_0000, 2 * WINDOW)
    );
}

/// Spec 01 3.16's limits with budgets of their own: an unknown card, cards
/// of 6, 8, 11 and 12 GiB, 14 and 18 GiB, and 24 and 48 GiB, every known
/// one giving card sides from 64 KiB, PLAN decision 6.1.28; this laptop's
/// budget of 7,123 MiB keeps copies' sides within 1,282 MiB.
#[test]
fn card_side_limits() {
    const KIB: u64 = 1 << 10;
    const MIB: u64 = 1 << 20;
    const GIB: u64 = 1 << 30;
    let limits = |budget: Option<u64>| {
        let found = limits_for(budget);
        (found.least / KIB, found.most / MIB, found.windows / MIB)
    };
    assert_eq!(limits(None), (64, 512, 0));
    assert_eq!(limits(Some(6 * GIB)), (64, 1105, 0));
    assert_eq!(limits(Some(7_123 * MIB)), (64, 1282, 0));
    assert_eq!(limits(Some(8 * GIB)), (64, 1474, 737));
    assert_eq!(limits(Some(11 * GIB)), (64, 2027, 1013));
    assert_eq!(limits(Some(12 * GIB)), (64, 2048, 1024));
    assert_eq!(limits(Some(14 * GIB)), (64, 2048, 1024));
    assert_eq!(limits(Some(18 * GIB)), (64, 2048, 1024));
    assert_eq!(limits(Some(24 * GIB)), (64, 6144, 1024));
    assert_eq!(limits(Some(48 * GIB)), (64, 8192, 1024));
    assert_eq!(
        limits_for(Some(2 * GIB)),
        Limits {
            least: 64 * KIB,
            most: 512 * MIB,
            windows: 0
        }
    );
    assert!(under_line(9_000, 10_000, 700, 97));
    assert!(!under_line(9_000, 10_000, 800, 97));
    assert!(!under_line(7_500, 10_000, 600, 80));
}

/// Changed runs join the last run when they overlap or touch, and follow
/// it otherwise.
#[test]
fn changed_runs_join_the_last() {
    let mut runs = Vec::new();
    for (from, to) in [(100, 200), (200, 260), (150, 180), (300, 310), (90, 95)] {
        join_last(&mut runs, from, to);
    }
    assert_eq!(runs, [(100, 260), (300, 310), (90, 95)]);
}

/// The card's compare program compiles with the system's compiler.
#[test]
fn the_compare_program_compiles() {
    assert!(crate::memory::compare::compiled().is_some());
}

/// On the card, a window, which has no card side on a card of under 8 GiB,
/// does not wait in the first-show meter, as shaders read its PC buffer:
/// the meter's waiting count stands as it was. On a larger card, whose
/// windows have sides, there is nothing to see.
#[test]
fn copies_without_card_sides_do_not_wait() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let memory = vec![0_u8; usize::try_from(3 * PAGE_BYTES).unwrap()];
    let start = u64::try_from(memory.as_ptr().expose_provenance())
        .unwrap()
        .next_multiple_of(PAGE_BYTES);
    let before = crate::memory::meter::read().waiting;
    let copy = crate::memory::table::find(host, start, 16).unwrap();
    if copy.card().is_none() {
        assert_eq!(crate::memory::meter::read().waiting, before);
    }
    drop(copy);
    drop(memory);
}

/// Title copies go through the safe path: bytes copied between places in
/// a buffer of our own land whole, overlapping ranges as if through a
/// buffer between, and a copy from memory nothing maps puts zeros where it
/// cannot read, as unmapped pages of a tiled source read as zeros.
#[test]
fn title_copies_go_through_the_safe_path() {
    use crate::memory::copy::copy_title;
    ravana_sys::safe::install();
    let mut bytes: Vec<u8> = (0..=255).collect();
    let base = u64::try_from(bytes.as_mut_ptr().expose_provenance()).unwrap();
    assert!(copy_title(base + 128, base, 64));
    assert_eq!(bytes[128..192], (0..64).collect::<Vec<u8>>()[..]);
    assert!(copy_title(base + 8, base, 16));
    assert_eq!(bytes[8..24], (0..16).collect::<Vec<u8>>()[..]);
    assert!(copy_title(base + 200, 0x1000, 16));
    assert_eq!(bytes[200..216], [0; 16]);
}

/// Spec 01 3.28: reading title memory never faults, even over the top of
/// a thread's stack, which Windows places among the title's memory where a
/// window may hold it. The page reserved only and the guard page read as
/// zeros, the committed pages whole, and the guard page keeps its guard
/// after every read, so the stack can still grow.
#[test]
fn title_reads_pass_over_stack_guard_pages() {
    use crate::memory::copy::read_title;
    use ravana_sys::vm::{self, Placement};
    const PAGE: usize = 0x1000;
    const GUARD: u32 = 0x100;
    ravana_watch::fault::install();
    let base = vm::allocate(None, 4 * PAGE, 0x2000, 0x04, Placement::ANYWHERE).unwrap();
    vm::allocate(
        Some(base + PAGE),
        PAGE,
        0x1000,
        0x04 | GUARD,
        Placement::ANYWHERE,
    )
    .unwrap();
    vm::allocate(
        Some(base + 2 * PAGE),
        2 * PAGE,
        0x1000,
        0x04,
        Placement::ANYWHERE,
    )
    .unwrap();
    assert!(ravana_sys::safe::write(base + 2 * PAGE, &[7; 2 * PAGE]));
    for _ in 0..2 {
        let mut out = vec![9_u8; 4 * PAGE];
        read_title(base, &mut out);
        assert!(out[..2 * PAGE].iter().all(|&byte| byte == 0));
        assert!(out[2 * PAGE..].iter().all(|&byte| byte == 7));
        assert_ne!(vm::query(base + PAGE).unwrap().protect & GUARD, 0);
    }
    unsafe { vm::free(base, 0, 0x8000) }.unwrap();
}

/// The 64 KiB blocks of title memory a read cannot read whole, as told of
/// uploads left out: of four blocks with the second and fourth reserved
/// only, those two, with no book view there; a range starting inside the
/// first counts each block it touches once.
#[test]
fn unread_blocks_of_reserved_memory() {
    use crate::memory::copy::{Unread, unread_blocks};
    use ravana_sys::vm::{self, Placement};
    const BLOCK: usize = 64 << 10;
    ravana_watch::fault::install();
    let base = vm::allocate(None, 4 * BLOCK, 0x2000, 0x04, Placement::ANYWHERE).unwrap();
    for block in [0, 2] {
        vm::allocate(
            Some(base + block * BLOCK),
            BLOCK,
            0x1000,
            0x04,
            Placement::ANYWHERE,
        )
        .unwrap();
    }
    let whole = Unread {
        blocks: 4,
        without_book: 2,
        in_book: 0,
    };
    assert_eq!(unread_blocks(base, 4 * BLOCK), whole);
    let inside = Unread {
        blocks: 3,
        without_book: 1,
        in_book: 0,
    };
    assert_eq!(unread_blocks(base + BLOCK / 2, 2 * BLOCK), inside);
    unsafe { vm::free(base, 0, 0x8000) }.unwrap();
}

/// Spec 01 3.18's idle time for windows by the PC's free memory, with
/// figures of our own: five minutes with 16 GiB free, and under 12 GiB
/// three times spec 03's term, thirty seconds with 8, fifteen with 3 and
/// six with 1.
#[test]
fn window_idle_terms() {
    use crate::memory::table::idle_ms;
    assert_eq!(idle_ms(16 << 30), 300_000);
    assert_eq!(idle_ms(12 << 30), 300_000);
    assert_eq!(idle_ms(8 << 30), 30_000);
    assert_eq!(idle_ms(3 << 30), 15_000);
    assert_eq!(idle_ms(1 << 30), 6_000);
}

/// On the card, spec 01 3.18: a window stays while something besides the
/// table holds it, while it was asked for within the idle time, and while
/// fewer than four frames passed since; held by the table alone and idle
/// long enough, the sweep lets it go, and the next ask makes it again.
#[test]
fn idle_windows_go() {
    use crate::memory::table::{find, has_window, sweep_windows};
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let memory = vec![0_u8; 64 << 10];
    let address = u64::try_from(memory.as_ptr().expose_provenance()).unwrap() + 16;
    let held = find(host, address, 64).unwrap();
    assert!(has_window(address));
    let now = crate::resource::room::now_ms();
    let later = now + 1_000_000;
    sweep_windows(later, 1_000, 1_000);
    assert!(has_window(address));
    drop(held);
    sweep_windows(now, 1_000, 10_000);
    assert!(has_window(address));
    sweep_windows(later, 2, 1_000);
    assert!(has_window(address));
    let (count, bytes) = sweep_windows(later, 1_000, 1_000);
    assert!(count >= 1 && bytes >= WINDOW, "{count} {bytes}");
    assert!(!has_window(address));
    let again = find(host, address, 64).unwrap();
    assert!(has_window(address));
    drop(again);
    sweep_windows(later, 1_000, 1_000);
    drop(memory);
}

/// On the card, eight threads asking at once for a window not made yet all
/// get the one copy, made by one of them while the others waited for it
/// alone, and the table holds it.
#[test]
fn a_window_asked_for_at_once_is_made_once() {
    use crate::memory::table::{find, has_window, sweep_windows};
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let size = 4 << 20;
    let placement = ravana_sys::vm::Placement {
        lowest: 0x1F_0000_0000,
        highest: (1 << 37) - 1,
        alignment: 4 << 20,
        top_down: false,
    };
    let Ok(memory) = ravana_sys::vm::allocate(None, size, 0x20_3000, 0x04, placement) else {
        return;
    };
    let address = u64::try_from(memory).unwrap() + 0x1000;
    assert!(!has_window(address));
    let copies: Vec<std::sync::Arc<crate::memory::copy::Copy>> = std::thread::scope(|scope| {
        let asking: Vec<_> = (0..8)
            .map(|_| scope.spawn(|| find(host, address, 64)))
            .collect();
        asking
            .into_iter()
            .filter_map(|ask| ask.join().ok().flatten())
            .collect()
    });
    assert_eq!(copies.len(), 8);
    assert!(
        copies
            .windows(2)
            .all(|pair| std::sync::Arc::ptr_eq(&pair[0], &pair[1]))
    );
    assert!(has_window(address));
    drop(copies);
    sweep_windows(crate::resource::room::now_ms() + 1_000_000, 1_000, 1_000);
    let _ = unsafe { ravana_sys::vm::free(memory, 0, 0x8000) };
}

/// On the card, spec 01 3.18 at the clock's start: a window last asked
/// for at the clock's first millisecond has not stood idle ten seconds
/// while the clock reads less, so a sweep then lets it stay, and one at
/// ten seconds lets it go.
#[test]
fn windows_stay_while_the_clock_is_young() {
    use crate::memory::table::{find, has_window, sweep_windows};
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let memory = vec![0_u8; 64 << 10];
    let address = u64::try_from(memory.as_ptr().expose_provenance()).unwrap() + 16;
    let window = find(host, address, 64).unwrap();
    window.touch(0, 0);
    drop(window);
    assert_eq!(sweep_windows(9_999, 1_000, 10_000), (0, 0));
    assert!(has_window(address));
    let (count, _) = sweep_windows(10_000, 1_000, 10_000);
    assert!(count >= 1);
    assert!(!has_window(address));
    drop(memory);
}

/// Spec 01 3.5's limits on exact copies: some bytes, at most 64 MiB, from
/// a dword.
#[test]
fn exact_copy_limits() {
    use crate::memory::exact::{MOST, fits};
    assert!(fits(0x1000, 16));
    assert!(fits(0x1004, MOST));
    assert!(!fits(0x1000, 0));
    assert!(!fits(0x1000, MOST + 1));
    assert!(!fits(0x1002, 16));
}

/// On the card, spec 01 3.5: a shader-resource view of four 16-byte
/// texels starting 8 bytes into a buffer object of title memory starts on
/// no element of the object's copy, so it reads an exact copy of its own
/// 64 bytes, counted from its first; reading the view asks that exact copy
/// to be brought up to date, which brings the title's bytes into it. An
/// unordered view of the same bytes writes that same exact copy, counted
/// alike.
#[test]
fn views_off_their_elements_read_exact_copies() {
    use crate::descriptor::pc::{buffer_source, read_buffer};
    use crate::list::host::{HostList, Step};
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let mut memory = vec![0_u8; 256 << 10];
    let base = u64::try_from(memory.as_ptr().expose_provenance()).unwrap();
    let object = 0x5150_0020_usize;
    register(base, 256 << 10, object);
    let texels: Vec<u8> = (0..64_u8)
        .map(|at| at.wrapping_mul(3).wrapping_add(1))
        .collect();
    memory[8..72].copy_from_slice(&texels);
    let read: [u32; 10] = [2, 1, 0x1688, 0, 0, 0, 4, 0, 0, 0];
    let written: [u32; 10] = [2, 1, 0, 0, 4, 0, 0, 0, 0, 0];
    let (exact, view) = buffer_source(host, base + 8, 64, &read, false).unwrap();
    assert_eq!(exact.range(), (base + 8, 64));
    assert_eq!((view.first, view.count), (0, 4));
    let (writes, view) = buffer_source(host, base + 8, 64, &written, true).unwrap();
    assert!(std::sync::Arc::ptr_eq(&writes, &exact));
    assert_eq!((view.first, view.count), (0, 4));
    drop(writes);
    let mut list = HostList::fresh(host).unwrap();
    read_buffer(host, &mut list, (base + 8, 64), Some(read), None);
    let asked = list.steps().iter().any(|step| {
        matches!(step, Step::Refresh { copy, from, to }
            if std::sync::Arc::ptr_eq(copy, &exact) && (*from, *to) == (base + 8, base + 72))
    });
    assert!(asked);
    drop(list);
    assert!(exact.refresh(base + 8, 64) >= 64);
    let landed = std::ptr::with_exposed_provenance::<u8>(exact.buffer().cpu);
    let landed = unsafe { std::slice::from_raw_parts(landed, 64) };
    assert_eq!(landed, &texels[..]);
    drop(exact);
    unregister(base, object);
    drop(memory);
}

/// On the card, spec 01 3.22: a submission asks the write log once about
/// what all its lists bring up to date, a query that stands while their
/// refreshes run and ends with them; the bytes the title wrote into
/// write-watched memory before each of two submissions reach the copy at
/// both places two lists read.
#[test]
fn submissions_ask_the_log_once() {
    use crate::list::handoff::{Run, Side};
    use crate::list::host::HostList;
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let size = 256 << 10;
    let placement = ravana_sys::vm::Placement {
        lowest: 0x18_0000_0000,
        highest: (1 << 37) - 1,
        alignment: 64 << 10,
        top_down: false,
    };
    let Ok(memory) = ravana_sys::vm::allocate(None, size, 0x20_3000, 0x04, placement) else {
        return;
    };
    let base = u64::try_from(memory).unwrap();
    let object = 0x5150_0030_usize;
    register(base, u64::try_from(size).unwrap(), object);
    let far = 128 << 10;
    for byte in [7_u8, 9] {
        assert!(ravana_sys::safe::write(memory + 64, &[byte; 64]));
        assert!(ravana_sys::safe::write(memory + far, &[byte; 64]));
        let mut near_list = HostList::fresh(host).unwrap();
        let mut far_list = HostList::fresh(host).unwrap();
        assert!(near_list.find(host, base + 64, 64).is_some());
        assert!(
            far_list
                .find(host, base + u64::try_from(far).unwrap(), 64)
                .is_some()
        );
        assert!(near_list.close().is_ok() && far_list.close().is_ok());
        let run = Run {
            sides: vec![
                Side {
                    host: near_list,
                    uploads: Vec::new(),
                },
                Side {
                    host: far_list,
                    uploads: Vec::new(),
                },
            ],
            order: vec![0, 1],
        };
        run.run(host);
        assert!(!ravana_watch::standing());
        let copy = peek(base, 1).unwrap();
        let cpu = copy.buffer().cpu;
        let at = |offset: usize| unsafe { *std::ptr::with_exposed_provenance::<u8>(cpu + offset) };
        assert_eq!(
            (at(64), at(127), at(far), at(far + 63)),
            (byte, byte, byte, byte)
        );
    }
    unregister(base, object);
    let _ = unsafe { ravana_sys::vm::free(memory, 0, 0x8000) };
}

/// On the card, spec 01 3.10: with a query standing over write-watched
/// title memory, a copy that took its pages and finds nothing written
/// since takes nothing and asks nothing; new bytes written there are
/// taken at the next refresh. The memory is written whole first, as the
/// kernel's write watch counts the first touch of a fresh page, the copy's
/// own read among them, as a write.
#[test]
fn nothing_new_takes_nothing() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let size = 128 << 10;
    let placement = ravana_sys::vm::Placement {
        lowest: 0x1A_0000_0000,
        highest: (1 << 37) - 1,
        alignment: 64 << 10,
        top_down: false,
    };
    let Ok(memory) = ravana_sys::vm::allocate(None, size, 0x20_3000, 0x04, placement) else {
        return;
    };
    let base = u64::try_from(memory).unwrap();
    let length = u64::try_from(size).unwrap();
    let object = 0x5150_0040_usize;
    register(base, length, object);
    let copy = crate::memory::table::find(host, base, length).unwrap();
    let range = [(memory, memory + size)];
    let refreshed = |copy: &crate::memory::copy::Copy| {
        ravana_watch::ask::submission(&range);
        let taken = copy.refresh(base, length);
        ravana_watch::ask::end_standing();
        taken
    };
    assert!(ravana_sys::safe::write(memory, &vec![1; size]));
    assert!(ravana_sys::safe::write(memory + 64, &[5; 64]));
    assert!(refreshed(&copy) >= 64);
    assert_eq!(refreshed(&copy), 0);
    assert!(ravana_sys::safe::write(memory + 4096, &[6; 64]));
    assert!(refreshed(&copy) >= 64);
    let at = |offset: usize| unsafe {
        *std::ptr::with_exposed_provenance::<u8>(copy.buffer().cpu + offset)
    };
    assert_eq!((at(64), at(4096)), (5, 6));
    drop(copy);
    unregister(base, object);
    let _ = unsafe { ravana_sys::vm::free(memory, 0, 0x8000) };
}

/// On the card, spec 01 3.5: a placed unordered view of four 16-byte
/// elements 8 bytes into a buffer object of title memory starts on no
/// element of the object's copy, so it writes an exact copy of its own 64
/// bytes. Made readable for storing, the object's memory is asked to be
/// brought up to date and the exact copy declared written; what the list
/// writes into the exact copy reaches title memory after the submission,
/// and the bytes beside it keep the title's own.
#[test]
fn unordered_exact_copies_write_back() {
    use crate::descriptor::heap::DescriptorHeap;
    use crate::descriptor::pc::{buffer_source, readable};
    use crate::descriptor::write::placed_unordered;
    use crate::list::handoff::{Run, Side};
    use crate::list::host::HostList;
    use crate::memory::factory::{self, Kind};
    use crate::object::Object;
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let mut memory = vec![0x22_u8; 256 << 10];
    let base = u64::try_from(memory.as_mut_ptr().expose_provenance()).unwrap();
    let object = 0x5150_0060_usize;
    register(base, 256 << 10, object);
    let views = super::levels::view_heap(4);
    let state = unsafe { Object::<DescriptorHeap>::state(views) };
    let words: [u32; 10] = [2, 1, 0, 0, 4, 0, 0, 0, 0, 0];
    let mut resource = [0_u32; 14];
    resource[0] = 1;
    resource[4] = 64;
    let mut view = [0_u32; 16];
    view[..10].copy_from_slice(&words);
    view[10] = u32::try_from((base + 8) & 0xFFFF_FFFF).unwrap();
    view[11] = u32::try_from((base + 8) >> 32).unwrap();
    let null = std::ptr::null_mut();
    let at = state.handle(0).unwrap();
    unsafe { placed_unordered(null, &raw const resource, &raw const view, at) };
    let mut list = HostList::fresh(host).unwrap();
    readable(host, &mut list, state, 0, true);
    let (exact, _) = buffer_source(host, base + 8, 64, &words, true).unwrap();
    assert_eq!(exact.range(), (base + 8, 64));
    let upload = factory::make(host, Kind::Upload, 256).unwrap();
    let values: Vec<u8> = (0..64_u8)
        .map(|at| at.wrapping_mul(5).wrapping_add(7))
        .collect();
    let into = std::ptr::with_exposed_provenance_mut::<u8>(upload.cpu);
    unsafe { into.copy_from_nonoverlapping(values.as_ptr(), 64) };
    let target = &exact.buffer().resource;
    unsafe {
        list.list()
            .CopyBufferRegion(target, 0, &upload.resource, 0, 64);
    }
    assert!(list.close().is_ok());
    Run {
        sides: vec![Side {
            host: list,
            uploads: Vec::new(),
        }],
        order: vec![0],
    }
    .run(host);
    assert_eq!(&memory[8..72], &values[..]);
    assert_eq!((memory[7], memory[72]), (0x22, 0x22));
    drop((exact, upload));
    unregister(base, object);
    super::levels::release(views);
    drop(memory);
}

/// Spec 01 3.5's pool sizes with values of our own: with the pool, the
/// power of two holding a copy from 64 KiB on, at most 64 MiB; without,
/// the copy's bytes rounded up to 256.
#[test]
fn exact_pool_sizes() {
    use crate::memory::exact::size_for;
    assert_eq!(size_for(1, true), 64 << 10);
    assert_eq!(size_for(64 << 10, true), 64 << 10);
    assert_eq!(size_for((64 << 10) + 1, true), 128 << 10);
    assert_eq!(size_for(64 << 20, true), 64 << 20);
    assert_eq!(size_for(100, false), 256);
    assert_eq!(size_for(257, false), 512);
}

/// On the card, spec 01 3.5's pool with buffers of our own: buffers of a
/// power of two rest while the pool stays within its bytes, others go
/// back; a resting buffer is ready only once two frames have passed and
/// the card has finished the submission it waits for, oldest first; a
/// ready one of the size asked comes out with the bytes its last copy left
/// zeroed, and the rest drain.
#[test]
fn exact_pool_rests_then_serves() {
    use crate::memory::exact::{Pool, zeroed};
    use crate::memory::factory::{Kind, make};
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let small = 64_u64 << 10;
    let made = |size: u64| make(host, Kind::Shared, size).unwrap();
    let mut pool = Pool::default();
    assert!(pool.rest(made(small), 256, (10, 5), 4 * small).is_none());
    assert!(
        pool.rest(made(2 * small), 512, (10, 5), 4 * small)
            .is_none()
    );
    assert!(pool.rest(made(small), 0, (11, 6), 4 * small).is_none());
    assert!(pool.rest(made(small), 0, (11, 6), 4 * small).is_some());
    assert!(
        pool.rest(made(small + 256), 0, (11, 6), 8 * small)
            .is_some()
    );
    assert_eq!(pool.counts(), (3, 0, 4 * small));
    pool.graduate(11, 9);
    assert_eq!(pool.counts().1, 0);
    pool.graduate(12, 4);
    assert_eq!(pool.counts().1, 0);
    pool.graduate(12, 5);
    assert_eq!(pool.counts(), (1, 2, 4 * small));
    let (buffer, dirty) = pool.take(2 * small).unwrap();
    assert_eq!(dirty, 512);
    let bytes = std::ptr::with_exposed_provenance_mut::<u8>(buffer.cpu);
    unsafe { bytes.write_bytes(0xAB, 1024) };
    let buffer = zeroed(buffer, dirty);
    let seen = unsafe { std::slice::from_raw_parts(bytes, 1024) };
    assert!(seen[..512].iter().all(|&byte| byte == 0));
    assert!(seen[512..].iter().all(|&byte| byte == 0xAB));
    assert!(pool.take(32 << 10).is_none());
    pool.graduate(13, 6);
    assert_eq!(pool.drain().len(), 2);
    assert_eq!(pool.counts(), (0, 0, 0));
    drop(buffer);
}

/// On the card, spec 01 3.9 step 3: a flush of forty copies' spans goes
/// over the helpers in chunks, each copy of memory nothing watches taking
/// its span whole, and is counted for the counts line as one flush of
/// forty spans, none known unchanged, all spread.
#[test]
fn flushes_spread_over_the_helpers() {
    use crate::list::host::HostList;
    use crate::list::pending;
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let (objects, size) = (40_usize, 4096_usize);
    let title: Vec<u8> = (0..objects * size)
        .map(|index| u8::try_from(index * 11 % 239).unwrap_or(0))
        .collect();
    let start = title.as_ptr().expose_provenance() as u64;
    let object = |index: usize| 0x5150_0100_usize + index;
    let first = |index: usize| start + (index * size) as u64;
    for index in 0..objects {
        register(first(index), size as u64, object(index));
    }
    let mut list = HostList::fresh(host).unwrap();
    for index in 0..objects {
        assert!(list.find(host, first(index) + 96, 1000).is_some());
    }
    let before = pending::counts();
    assert_eq!(pending::prepare(&[&list]), (40 * 1000, 0));
    let after = pending::counts();
    let counted: Vec<u64> = after
        .iter()
        .zip(before)
        .map(|(now, was)| now - was)
        .collect();
    assert_eq!(counted, [1, 40, 0, 40]);
    for index in 0..objects {
        let copy = peek(first(index) + 96, 1000).unwrap();
        let at = std::ptr::with_exposed_provenance::<u8>(copy.buffer().cpu + 96);
        let held = unsafe { std::slice::from_raw_parts(at, 1000) };
        assert_eq!(held, &title[index * size + 96..index * size + 1096]);
    }
    drop(list);
    for index in 0..objects {
        unregister(first(index), object(index));
    }
}

/// On the card, spec 01 3.9's taking of runs: 2 MiB of write-watched
/// title memory never taken is one stale run, taken in parts on the
/// helpers, every byte of it; brought up again with nothing written
/// since, it takes nothing.
#[test]
fn long_runs_are_taken_in_parts() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let size = 2 << 20;
    let placement = ravana_sys::vm::Placement {
        lowest: 0x1A_0000_0000,
        highest: (1 << 37) - 1,
        alignment: 64 << 10,
        top_down: false,
    };
    let Ok(memory) = ravana_sys::vm::allocate(None, size, 0x20_3000, 0x04, placement) else {
        return;
    };
    let base = u64::try_from(memory).unwrap();
    let length = u64::try_from(size).unwrap();
    let object = 0x5150_0041_usize;
    register(base, length, object);
    let copy = crate::memory::table::find(host, base, length).unwrap();
    let pattern: Vec<u8> = (0..size)
        .map(|index| u8::try_from(index % 253).unwrap_or(0))
        .collect();
    assert!(ravana_sys::safe::write(memory, &pattern));
    let range = [(memory, memory + size)];
    let refreshed = |copy: &crate::memory::copy::Copy| {
        ravana_watch::ask::submission(&range);
        let taken = copy.refresh(base, length);
        ravana_watch::ask::end_standing();
        taken
    };
    assert_eq!(refreshed(&copy), length);
    let at = std::ptr::with_exposed_provenance::<u8>(copy.buffer().cpu);
    let held = unsafe { std::slice::from_raw_parts(at, size) };
    assert!(held == pattern.as_slice());
    assert_eq!(refreshed(&copy), 0);
    drop(copy);
    unregister(base, object);
    let _ = unsafe { ravana_sys::vm::free(memory, 0, 0x8000) };
}

/// Spec 01 3.9's take of changes only, with values of our own: the
/// dwords of title memory that hold a changed byte go whole, cut to the
/// slices, neighbours joined; the same bytes give no runs.
#[test]
fn changed_dwords_go_whole() {
    use crate::memory::copy::changed_dwords;
    let held = vec![0_u8; 40];
    let mut title = held.clone();
    for at in [1, 13, 14, 39] {
        title[at] = 9;
    }
    let mut runs = Vec::new();
    changed_dwords(0x7002, &title, &held, &mut runs);
    assert_eq!(runs, [(0, 2), (10, 18), (38, 40)]);
    changed_dwords(0x7000, &held, &held, &mut runs);
    assert_eq!(runs, [] as [(usize, usize); 0]);
}

/// On the card, spec 01 3.6 and 3.9: a two-sided copy that keeps stores
/// takes its first run whole, as both sides began as zeros together, and
/// after the game writes eight bytes takes only the three dwords holding
/// them, marked for its card side, where the page they lie in went up
/// whole.
#[test]
fn kept_stores_take_changed_dwords() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let size = 128 << 10;
    let placement = ravana_sys::vm::Placement {
        lowest: 0x1A_0000_0000,
        highest: (1 << 37) - 1,
        alignment: 64 << 10,
        top_down: false,
    };
    let Ok(memory) = ravana_sys::vm::allocate(None, size, 0x20_3000, 0x04, placement) else {
        return;
    };
    let base = u64::try_from(memory).unwrap();
    let length = u64::try_from(size).unwrap();
    let object = 0x5150_0042_usize;
    register(base, length, object);
    let copy = crate::memory::table::find(host, base, length).unwrap();
    if copy.card().is_some() {
        let pattern: Vec<u8> = (0..size)
            .map(|index| u8::try_from(index % 251).unwrap_or(0))
            .collect();
        assert!(ravana_sys::safe::write(memory, &pattern));
        copy.keep_stores();
        let range = [(memory, memory + size)];
        let refreshed = |copy: &crate::memory::copy::Copy| {
            ravana_watch::ask::submission(&range);
            let taken = copy.refresh(base, length);
            ravana_watch::ask::end_standing();
            taken
        };
        assert_eq!(refreshed(&copy), length);
        assert_eq!(copy.take_changes(), [(0, length)]);
        assert!(ravana_sys::safe::write(memory + 70_002, &[0xEE; 8]));
        assert!(refreshed(&copy) > 0);
        assert_eq!(copy.take_changes(), [(70_000, 70_012)]);
        let at = std::ptr::with_exposed_provenance::<u8>(copy.buffer().cpu + 70_002);
        assert_eq!(unsafe { std::slice::from_raw_parts(at, 8) }, [0xEE; 8]);
    }
    drop(copy);
    unregister(base, object);
    let _ = unsafe { ravana_sys::vm::free(memory, 0, 0x8000) };
}

/// Spec 01 case 24 with values of our own: a known run is cut to the 4 KiB
/// parts the log marks written since its taking, neighbours joined across
/// the page line; a page with every part marked, a page the log gives no
/// parts for and a run never taken stay whole.
#[test]
fn stale_runs_cut_to_parts() {
    use crate::memory::copy::cut_to_parts;
    let at = |page: u64, part: u64, bytes: u64| page * PAGE_BYTES + part * 4096 + bytes;
    let known = |from: u64, to: u64| Run {
        from,
        to,
        known: true,
    };
    let runs = vec![
        known(at(20, 2, 40), at(22, 0, 0)),
        Run {
            from: at(22, 0, 0),
            to: at(23, 0, 0),
            known: false,
        },
        known(at(25, 0, 0), at(25, 11, 9)),
        known(at(30, 0, 0), at(31, 0, 0)),
        known(at(33, 0, 0), at(33, 4, 0)),
    ];
    let again = [(20, 3), (21, 3), (25, 7), (30, 7)];
    let masks = [0b1000_0000_0000_1100, 0b10_0001, 1 << 11, u16::MAX];
    assert_eq!(
        cut_to_parts(runs, &again, &masks),
        [
            known(at(20, 2, 40), at(20, 4, 0)),
            known(at(20, 15, 0), at(21, 1, 0)),
            known(at(21, 5, 0), at(21, 6, 0)),
            Run {
                from: at(22, 0, 0),
                to: at(23, 0, 0),
                known: false,
            },
            known(at(25, 11, 0), at(25, 11, 9)),
            known(at(30, 0, 0), at(31, 0, 0)),
            known(at(33, 0, 0), at(33, 4, 0)),
        ]
    );
}

/// On the card, spec 01 3.9: a copy of 128 KiB of write-watched title
/// memory, taken whole, takes after the game writes eight bytes only the
/// 4 KiB part they lie in, not their 64 KiB page.
#[test]
fn known_pages_take_written_parts() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let size = 128 << 10;
    let placement = ravana_sys::vm::Placement {
        lowest: 0x1A_0000_0000,
        highest: (1 << 37) - 1,
        alignment: 64 << 10,
        top_down: false,
    };
    let Ok(memory) = ravana_sys::vm::allocate(None, size, 0x20_3000, 0x04, placement) else {
        return;
    };
    let base = u64::try_from(memory).unwrap();
    let length = u64::try_from(size).unwrap();
    let object = 0x5150_0043_usize;
    register(base, length, object);
    let copy = crate::memory::table::find(host, base, length).unwrap();
    assert!(ravana_sys::safe::write(memory, &vec![3; size]));
    let range = [(memory, memory + size)];
    let refreshed = |copy: &crate::memory::copy::Copy| {
        ravana_watch::ask::submission(&range);
        let taken = copy.refresh(base, length);
        ravana_watch::ask::end_standing();
        taken
    };
    assert_eq!(refreshed(&copy), length);
    assert!(ravana_sys::safe::write(memory + 70_002, &[9; 8]));
    assert_eq!(refreshed(&copy), 4096);
    let at = std::ptr::with_exposed_provenance::<u8>(copy.buffer().cpu + 70_000);
    assert_eq!(
        unsafe { std::slice::from_raw_parts(at, 12) },
        [3, 3, 9, 9, 9, 9, 9, 9, 9, 9, 3, 3]
    );
    drop(copy);
    unregister(base, object);
    let _ = unsafe { ravana_sys::vm::free(memory, 0, 0x8000) };
}

/// On the card, spec 01 3.9's landing-echo take: after a landing puts the
/// card's bytes into title memory and the PC side alike, a two-sided copy
/// of write-watched memory finds the written part as the landing left it
/// and marks nothing for its card side; once the game writes there too,
/// the part is taken and marked.
#[test]
fn landings_are_not_sent_again() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let size = 128 << 10;
    let placement = ravana_sys::vm::Placement {
        lowest: 0x1A_0000_0000,
        highest: (1 << 37) - 1,
        alignment: 64 << 10,
        top_down: false,
    };
    let Ok(memory) = ravana_sys::vm::allocate(None, size, 0x20_3000, 0x04, placement) else {
        return;
    };
    let base = u64::try_from(memory).unwrap();
    let length = u64::try_from(size).unwrap();
    let object = 0x5150_0044_usize;
    register(base, length, object);
    let copy = crate::memory::table::find(host, base, length).unwrap();
    if copy.card().is_some() {
        assert!(ravana_sys::safe::write(memory, &vec![3; size]));
        let range = [(memory, memory + size)];
        let refreshed = |copy: &crate::memory::copy::Copy| {
            ravana_watch::ask::submission(&range);
            let taken = copy.refresh(base, length);
            ravana_watch::ask::end_standing();
            taken
        };
        assert_eq!(refreshed(&copy), length);
        let _ = copy.take_changes();
        let mut fetched = vec![3_u8; 4096];
        fetched[368..384].fill(7);
        copy.merge(
            69_632,
            &fetched,
            &mut ravana_watch::merge::Landings::default(),
        );
        let _ = copy.take_changes();
        assert_eq!(refreshed(&copy), 4096);
        assert_eq!(copy.take_changes(), []);
        assert!(ravana_sys::safe::write(memory + 70_100, &[5; 4]));
        assert_eq!(refreshed(&copy), 4096);
        assert_eq!(copy.take_changes(), [(69_632, 73_728)]);
        let at = std::ptr::with_exposed_provenance::<u8>(copy.buffer().cpu + 69_998);
        assert_eq!(unsafe { std::slice::from_raw_parts(at, 4) }, [3, 3, 7, 7]);
    }
    drop(copy);
    unregister(base, object);
    let _ = unsafe { ravana_sys::vm::free(memory, 0, 0x8000) };
}

/// On the card, spec 01 3.8 step 13 as the spec sends: the bytes a send
/// takes to a card side are those of its moment, though title memory is
/// written and its PC side refreshed over them before the card runs the
/// send's list.
#[test]
fn sends_take_the_bytes_of_their_moment() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let size = 128 << 10;
    let placement = ravana_sys::vm::Placement {
        lowest: 0x1B_0000_0000,
        highest: (1 << 37) - 1,
        alignment: 64 << 10,
        top_down: false,
    };
    let Ok(memory) = ravana_sys::vm::allocate(None, size, 0x20_3000, 0x04, placement) else {
        return;
    };
    let base = u64::try_from(memory).unwrap();
    let length = u64::try_from(size).unwrap();
    let object = 0x5150_0081_usize;
    register(base, length, object);
    let copy = crate::memory::table::find(host, base, length).unwrap();
    if let Some(card) = copy.card() {
        assert!(ravana_sys::safe::write(memory, &vec![6; size]));
        let range = [(memory, memory + size)];
        ravana_watch::ask::submission(&range);
        assert_eq!(copy.refresh(base, length), length);
        ravana_watch::ask::end_standing();
        let (_, list) = crate::memory::card::send(host);
        assert!(ravana_sys::safe::write(memory, &vec![8; size]));
        ravana_watch::ask::submission(&range);
        assert_eq!(copy.refresh(base, length), length);
        ravana_watch::ask::end_standing();
        assert!(host.run_now(&[]).is_ok());
        if let Some(list) = list {
            list.recycle();
        }
        assert_eq!(read_from_card(host, card, 4096, 64), vec![6; 64]);
    }
    drop(copy);
    unregister(base, object);
    let _ = unsafe { ravana_sys::vm::free(memory, 0, 0x8000) };
}

/// Sends what the copies' PC sides changed to their card sides on `host`
/// and waits for the card, the send's list recycled after.
fn sent_and_run(host: &crate::host::Host) {
    let (_, list) = crate::memory::card::send(host);
    assert!(host.run_now(&[]).is_ok());
    if let Some(list) = list {
        list.recycle();
    }
}

/// Copies `bytes` to `at` of `card` on `host` from upload memory, as a
/// shader's write would put them there, and waits for the card.
fn written_on_card(
    host: &crate::host::Host,
    card: &crate::memory::card::CardSide,
    at: u64,
    bytes: &[u8],
) {
    use crate::memory::factory::{Kind, make};
    let length = bytes.len() as u64;
    let Some(upload) = make(host, Kind::Upload, length) else {
        panic!("no upload buffer");
    };
    let into = std::ptr::with_exposed_provenance_mut::<u8>(upload.cpu);
    unsafe { into.copy_from_nonoverlapping(bytes.as_ptr(), bytes.len()) };
    let mut list = crate::list::host::HostList::fresh(host).unwrap();
    unsafe {
        list.list()
            .CopyBufferRegion(&card.card.resource, at, &upload.resource, 0, length);
    }
    assert!(list.close().is_ok());
    assert!(host.run_now(&[list.command_list()]).is_ok());
    list.recycle();
}

/// The `count` bytes at `at` of `card` on `host`, read back through the
/// card.
pub(super) fn read_from_card(
    host: &crate::host::Host,
    card: &crate::memory::card::CardSide,
    at: u64,
    count: usize,
) -> Vec<u8> {
    use crate::memory::factory::{Kind, make};
    let length = count as u64;
    let Some(back) = make(host, Kind::ReadBack, length) else {
        panic!("no read-back buffer");
    };
    let mut list = crate::list::host::HostList::fresh(host).unwrap();
    unsafe {
        list.list()
            .CopyBufferRegion(&back.resource, 0, &card.card.resource, at, length);
    }
    assert!(list.close().is_ok());
    assert!(host.run_now(&[list.command_list()]).is_ok());
    list.recycle();
    let from = std::ptr::with_exposed_provenance::<u8>(back.cpu);
    unsafe { std::slice::from_raw_parts(from, count) }.to_vec()
}

/// On the card, spec 01 3.19 with values of our own and
/// `RAVANA_WC_KEEP_STORES` on for this thread: in a copy of 2 MiB that
/// write-combined memory holds, whose shaders' writes stay on the card, a
/// write on the card survives a later refresh of its part, whose
/// page the notes call never held as only parts of it were ever taken and
/// another range is now the copy's last and longest, since only dwords
/// title memory changed go up; a dword the title then writes there goes up
/// beside it, the card's write kept.
#[test]
fn writes_left_on_the_card_survive_refreshes() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let size = 2 << 20;
    let placement = ravana_sys::vm::Placement {
        lowest: 0x1E_0000_0000,
        highest: (1 << 37) - 1,
        alignment: 64 << 10,
        top_down: false,
    };
    let Ok(memory) = ravana_sys::vm::allocate(None, size, 0x20_3000, 0x04, placement) else {
        return;
    };
    let base = u64::try_from(memory).unwrap();
    let length = u64::try_from(size).unwrap();
    ravana_watch::notices::write_combined(memory, size);
    let object = 0x5150_007A_usize;
    register(base, length, object);
    let copy = crate::memory::table::find(host, base, length).unwrap();
    if let Some(card) = copy.card().filter(|_| copy.combined()) {
        crate::memory::back::force_keep_stores(true);
        assert!(ravana_sys::safe::write(memory, &vec![3; size]));
        let range = [(memory, memory + size)];
        let refreshed = |from: u64, bytes: u64| {
            ravana_watch::ask::submission(&range);
            let taken = copy.refresh(base + from, bytes);
            ravana_watch::ask::end_standing();
            taken
        };
        assert_eq!(refreshed(70_000, 200), 200);
        sent_and_run(host);
        let mut list = crate::list::host::HostList::fresh(host).unwrap();
        list.declare_written(&copy, base + 69_632, 4096);
        assert!(list.declared().is_empty());
        list.recycle();
        written_on_card(host, card, 70_100, &[7; 16]);
        assert!(refreshed(300_000, 5_000) > 0);
        sent_and_run(host);
        refreshed(70_000, 200);
        sent_and_run(host);
        let kept = read_from_card(host, card, 70_100, 16);
        assert!(ravana_sys::safe::write(memory + 70_150, &[9; 4]));
        refreshed(70_000, 200);
        sent_and_run(host);
        let both = read_from_card(host, card, 70_100, 54);
        crate::memory::back::force_keep_stores(false);
        assert_eq!(
            kept, [7; 16],
            "a refresh put title memory over the card's write"
        );
        assert_eq!(
            (both[..16].to_vec(), both[50..54].to_vec()),
            (vec![7; 16], vec![9; 4])
        );
        assert_eq!(both[16..50], [3; 34]);
    }
    drop(copy);
    unregister(base, object);
    ravana_watch::notices::freed(memory, size);
    let _ = unsafe { ravana_sys::vm::free(memory, 0, 0x8000) };
}

/// On the card, spec 01 3.7 for a root unordered view with values of our
/// own: a program that stores through one declares the copy holding its
/// address written from there to the copy's end, which its submission
/// keeps pending until it lands, as it does the view's own refresh; in a
/// copy whose writes stay on the card, write-combined and of 2 MiB,
/// nothing is declared and the bytes are counted as left there.
#[test]
fn root_unordered_views_declare_the_rest_of_their_copy() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let length = 256_usize << 10;
    let title = vec![0_u8; length];
    let start = title.as_ptr().expose_provenance() as u64;
    let object = 0x5150_007B_usize;
    register(start, length as u64, object);
    let mut list = crate::list::host::HostList::fresh(host).unwrap();
    crate::draw::run::declare_root(host, &mut list, start + 0x1000);
    let declared: Vec<(u64, u64)> = list
        .declared()
        .iter()
        .map(|(_, from, to)| (*from, *to))
        .collect();
    list.recycle();
    unregister(start, object);
    drop(title);
    assert_eq!(declared, [(0x1000, length as u64)]);
    let combined = 2_usize << 20;
    let held = vec![0_u8; combined];
    let at = held.as_ptr().expose_provenance();
    ravana_watch::notices::write_combined(at, combined);
    let object = 0x5150_007C_usize;
    register(at as u64, combined as u64, object);
    let left = crate::memory::table::find(host, at as u64, 64)
        .is_some_and(|copy| copy.card().is_some() && copy.combined());
    let mut list = crate::list::host::HostList::fresh(host).unwrap();
    let before = crate::memory::back::left_total();
    crate::draw::run::declare_root(host, &mut list, at as u64 + 0x100);
    let nothing = list.declared().is_empty();
    let counted = crate::memory::back::left_total() - before;
    list.recycle();
    unregister(at as u64, object);
    ravana_watch::notices::freed(at, combined);
    drop(held);
    if left {
        assert!(nothing);
        assert_eq!(counted, combined as u64 - 0x100);
    }
}

/// A root unordered view's writes are declared over the copy its bind
/// found, through the list's kept answers, with no find asked of the memory
/// table again (`RAVANA_FINDS_ONCE`); without it the table is asked again,
/// and the same range is declared either way.
#[test]
fn root_unordered_views_declare_over_the_copy_their_bind_found() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let length = 256_usize << 10;
    let title = vec![0_u8; length];
    let start = title.as_ptr().expose_provenance() as u64;
    let object = 0x5150_00A0_usize;
    register(start, length as u64, object);
    let address = start + 0x1000;
    let mut asked = Vec::new();
    let mut declared = Vec::new();
    for once in [true, false] {
        crate::list::found::TESTED.set(true);
        crate::draw::run::FINDS_ONCE_TESTED.set(Some(once));
        let mut list = crate::list::host::HostList::fresh(host).unwrap();
        assert!(list.find(host, address, 0).is_some());
        let before = crate::memory::table::finds_tested();
        crate::draw::run::declare_root(host, &mut list, address);
        asked.push(crate::memory::table::finds_tested() - before);
        let ranges: Vec<(u64, u64)> = list
            .declared()
            .iter()
            .map(|(_, from, to)| (*from, *to))
            .collect();
        declared.push(ranges);
        list.recycle();
    }
    crate::draw::run::FINDS_ONCE_TESTED.set(None);
    crate::list::found::TESTED.set(false);
    unregister(start, object);
    drop(title);
    assert_eq!(asked, [0, 1]);
    assert_eq!(declared[0], [(0x1000, length as u64)]);
    assert_eq!(declared[0], declared[1]);
}

/// On the card, spec 01 3.13 with values of our own: a landing in flight
/// takes a byte the card changed for a shader write, but not where the PC
/// side holds game bytes that have not gone up yet, nor those of a send
/// after the one its fetch ran behind; it marks nothing to go back up.
#[test]
fn landings_in_flight_leave_out_bytes_not_sent() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let size = 128 << 10;
    let placement = ravana_sys::vm::Placement {
        lowest: 0x1B_0000_0000,
        highest: (1 << 37) - 1,
        alignment: 64 << 10,
        top_down: false,
    };
    let Ok(memory) = ravana_sys::vm::allocate(None, size, 0x20_3000, 0x04, placement) else {
        return;
    };
    let base = u64::try_from(memory).unwrap();
    let length = u64::try_from(size).unwrap();
    let object = 0x5150_0075_usize;
    register(base, length, object);
    let copy = crate::memory::table::find(host, base, length).unwrap();
    if copy.card().is_some() {
        crate::list::flights::force(true);
        assert!(ravana_sys::safe::write(memory, &vec![3; size]));
        let range = [(memory, memory + size)];
        let refreshed = |copy: &crate::memory::copy::Copy| {
            ravana_watch::ask::submission(&range);
            let taken = copy.refresh(base, length);
            ravana_watch::ask::end_standing();
            taken
        };
        assert_eq!(refreshed(&copy), length);
        let _ = copy.take_changes();
        let title = |at: usize, count: usize| {
            let mut out = vec![0_u8; count];
            assert!(ravana_sys::safe::read(memory + at, &mut out));
            out
        };
        assert!(ravana_sys::safe::write(memory + 71_632, &[5; 16]));
        assert_eq!(refreshed(&copy), 4096);
        let mut fetched = vec![3_u8; 8192];
        fetched[100..116].fill(7);
        let behind = crate::memory::card::sends();
        let mut landings = ravana_watch::merge::Landings::default();
        copy.merge_in_flight(65_536, &fetched, behind, &mut landings);
        assert_eq!(title(65_636, 16), [7; 16]);
        assert_eq!(title(71_632, 16), [5; 16]);
        assert_eq!(copy.held(65_636, 65_652), [7; 16]);
        assert_eq!(copy.held(71_632, 71_648), [5; 16]);
        let (_, list) = crate::memory::card::send(host);
        assert!(host.run_now(&[]).is_ok());
        if let Some(list) = list {
            list.recycle();
        }
        assert_eq!(crate::memory::card::sends(), behind + 1);
        assert!(ravana_sys::safe::write(memory + 65_700, &[8; 4]));
        fetched[100..116].fill(9);
        copy.merge_in_flight(65_536, &fetched, behind, &mut landings);
        assert_eq!(title(65_636, 16), [9; 16]);
        assert_eq!(title(65_700, 4), [8; 4]);
        assert_eq!(title(71_632, 16), [5; 16]);
        fetched[6096..6112].fill(5);
        fetched[6000..6004].fill(6);
        copy.merge_in_flight(65_536, &fetched, behind + 1, &mut landings);
        assert_eq!(title(71_536, 4), [6; 4]);
        assert_eq!(title(71_632, 16), [5; 16]);
        assert_eq!(copy.take_changes(), []);
        crate::list::flights::force(false);
    }
    drop(copy);
    unregister(base, object);
    let _ = unsafe { ravana_sys::vm::free(memory, 0, 0x8000) };
}

/// Spec 01 3.13 for a copy with no card side, an exact copy, with values
/// of our own: a landing in flight puts in title memory the bytes the copy
/// changed while the title kept the snapshot's, keeps the title's own new
/// bytes between them, and leaves the copy as it is; a waited landing has
/// the copy take the title's bytes too.
#[test]
fn landings_in_flight_leave_the_copy_alone() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let mut memory = vec![3_u8; 16 << 10];
    let base = u64::try_from(memory.as_mut_ptr().expose_provenance()).unwrap();
    let object = 0x5150_0076_usize;
    register(base, 16 << 10, object);
    let Some(copy) = crate::memory::exact::get_or_make(host, base + 64, 256) else {
        unregister(base, object);
        return;
    };
    assert!(copy.card().is_none());
    assert_ne!(copy.buffer().cpu, 0);
    assert_eq!(copy.refresh(base + 64, 256), 256);
    let shader = std::ptr::with_exposed_provenance_mut::<u8>(copy.buffer().cpu);
    for flying in [true, false] {
        let before = copy.held(0, 64);
        unsafe { shader.wrapping_add(10).write_bytes(9, 10) };
        unsafe { shader.wrapping_add(40).write_bytes(9, 4) };
        memory[94..98].fill(5);
        copy.merge_snapshot(0, &before, flying);
        assert_eq!(memory[74..84], [9; 10]);
        assert_eq!(memory[104..108], [9; 4]);
        assert_eq!(memory[94..98], [5; 4]);
        assert_eq!(copy.held(30, 34), if flying { [3; 4] } else { [5; 4] });
        memory[64..128].fill(3);
        unsafe { shader.write_bytes(3, 64) };
    }
    drop(copy);
    unregister(base, object);
    drop(memory);
}

/// On the card, spec 01 3.14 with values of our own: game bytes written
/// into a range a flight may be writing go into the PC side and are
/// marked for the card side, while those outside it are left to the
/// refresh; the page merged whole is noted taken, so the range is no
/// longer stale. A short dword run, which a send stores as pairs of one
/// dispatch, is not taken from the budget, as the spec sends these bytes
/// by whole words; a run past 256 bytes is, and with no runs left the
/// merge asks for the wait and merges nothing. A copy with no card side
/// always asks for it.
#[test]
fn game_bytes_merge_under_flights_writes() {
    use crate::memory::copy::Unmerged;
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let size = 128 << 10;
    let placement = ravana_sys::vm::Placement {
        lowest: 0x1C_0000_0000,
        highest: (1 << 37) - 1,
        alignment: 64 << 10,
        top_down: false,
    };
    let Ok(memory) = ravana_sys::vm::allocate(None, size, 0x20_3000, 0x04, placement) else {
        return;
    };
    let base = u64::try_from(memory).unwrap();
    let length = u64::try_from(size).unwrap();
    let object = 0x5150_0077_usize;
    register(base, length, object);
    let copy = crate::memory::table::find(host, base, length).unwrap();
    if copy.card().is_some() {
        assert!(ravana_sys::safe::write(memory, &vec![3; size]));
        let range = [(memory, memory + size)];
        ravana_watch::ask::submission(&range);
        assert_eq!(copy.refresh(base, length), length);
        ravana_watch::ask::end_standing();
        let _ = copy.take_changes();
        copy.declare((65_536, 131_072), u64::MAX - 7);
        assert!(ravana_sys::safe::write(memory + 70_000, &[5; 16]));
        assert!(ravana_sys::safe::write(memory + 10_000, &[6; 4]));
        ravana_watch::ask::submission(&range);
        let mut budget = 4096;
        assert_eq!(
            copy.merge_under_writes(base, base + length, &mut budget),
            None
        );
        let pairs = crate::memory::own::pairs_on();
        assert_eq!(budget, if pairs { 4096 } else { 4095 });
        assert_eq!(copy.held(70_000, 70_016), [5; 16]);
        assert_eq!(copy.held(10_000, 10_004), [3; 4]);
        assert_eq!(copy.take_changes(), [(70_000, 70_016)]);
        let reading = ravana_watch::reading();
        let stale = copy.written_since_taken(&reading, base + 65_536, base + length);
        drop(reading);
        assert!(!stale, "the merged page is still stale");
        ravana_watch::ask::end_standing();
        assert!(ravana_sys::safe::write(memory + 80_000, &[7; 512]));
        ravana_watch::ask::submission(&range);
        let mut spent = 0;
        let refused = copy.merge_under_writes(base, base + length, &mut spent);
        ravana_watch::ask::end_standing();
        assert_eq!(refused, Some(Unmerged::Budget));
        assert_eq!(copy.held(80_000, 80_004), [3; 4]);
        assert_eq!(copy.take_changes(), []);
        copy.done(&[(65_536, 131_072)]);
        if let Some(exact) = crate::memory::exact::get_or_make(host, base + 200, 64) {
            exact.declare((0, 64), u64::MAX - 7);
            let refused = exact.merge_under_writes(base + 200, base + 264, &mut budget);
            exact.done(&[(0, 64)]);
            assert_eq!(refused, Some(Unmerged::OneSided));
        }
    }
    drop(copy);
    unregister(base, object);
    let _ = unsafe { ravana_sys::vm::free(memory, 0, 0x8000) };
}

/// On the card: while a landing merges into a copy, the game's bytes do
/// not go in under shaders' writes to it, as the spec's copies keep a
/// merging lock; the merge under writes waits for the landing to end, then
/// merges.
#[test]
fn merges_under_writes_wait_for_landings() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let size = 128 << 10;
    let placement = ravana_sys::vm::Placement {
        lowest: 0x1C_8000_0000,
        highest: (1 << 37) - 1,
        alignment: 64 << 10,
        top_down: false,
    };
    let Ok(memory) = ravana_sys::vm::allocate(None, size, 0x20_3000, 0x04, placement) else {
        return;
    };
    let base = u64::try_from(memory).unwrap();
    let length = u64::try_from(size).unwrap();
    let object = 0x5150_0078_usize;
    register(base, length, object);
    let copy = crate::memory::table::find(host, base, length).unwrap();
    if copy.card().is_some() {
        assert!(ravana_sys::safe::write(memory, &vec![3; size]));
        let range = [(memory, memory + size)];
        ravana_watch::ask::submission(&range);
        assert_eq!(copy.refresh(base, length), length);
        ravana_watch::ask::end_standing();
        let _ = copy.take_changes();
        copy.declare((65_536, 131_072), u64::MAX - 9);
        assert!(ravana_sys::safe::write(memory + 70_000, &[5; 16]));
        ravana_watch::ask::submission(&range);
        let landing = copy.landing_turn();
        let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let merging = {
            let (copy, done) = (std::sync::Arc::clone(&copy), std::sync::Arc::clone(&done));
            std::thread::spawn(move || {
                let mut budget = 4096;
                let refused = copy.merge_under_writes(base, base + length, &mut budget);
                done.store(true, std::sync::atomic::Ordering::SeqCst);
                refused
            })
        };
        std::thread::sleep(Duration::from_millis(100));
        let waited = !done.load(std::sync::atomic::Ordering::SeqCst);
        drop(landing);
        let refused = merging.join().unwrap();
        ravana_watch::ask::end_standing();
        assert!(
            waited,
            "the merge under writes did not wait for the landing"
        );
        assert_eq!(refused, None);
        assert_eq!(copy.held(70_000, 70_016), [5; 16]);
        copy.done(&[(65_536, 131_072)]);
    }
    drop(copy);
    unregister(base, object);
    let _ = unsafe { ravana_sys::vm::free(memory, 0, 0x8000) };
}

/// On the card, spec 03 3.9 and 3.10 with flights on: a submission whose
/// list writes into an exact copy goes to the card without a wait, a
/// fence a queue signals after it goes behind it, and once the line has
/// landed title memory holds what the list wrote, the bytes beside it the
/// title's own, and the fence its value.
#[test]
fn flights_land_what_their_lists_wrote() {
    use crate::descriptor::heap::DescriptorHeap;
    use crate::descriptor::pc::{buffer_source, readable};
    use crate::descriptor::write::placed_unordered;
    use crate::list::flights;
    use crate::list::handoff::{Run, Side};
    use crate::list::host::HostList;
    use crate::memory::factory::{self, Kind};
    use crate::object::Object;
    use windows::Win32::Graphics::Direct3D12::ID3D12Fence;
    use windows::core::Interface;
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    flights::force(true);
    let mut memory = vec![0x33_u8; 256 << 10];
    let base = u64::try_from(memory.as_mut_ptr().expose_provenance()).unwrap();
    let object = 0x5150_0061_usize;
    register(base, 256 << 10, object);
    let views = super::levels::view_heap(4);
    let state = unsafe { Object::<DescriptorHeap>::state(views) };
    let words: [u32; 10] = [2, 1, 0, 0, 4, 0, 0, 0, 0, 0];
    let mut resource = [0_u32; 14];
    resource[0] = 1;
    resource[4] = 64;
    let mut view = [0_u32; 16];
    view[..10].copy_from_slice(&words);
    view[10] = u32::try_from((base + 24) & 0xFFFF_FFFF).unwrap();
    view[11] = u32::try_from((base + 24) >> 32).unwrap();
    let at = state.handle(0).unwrap();
    unsafe {
        placed_unordered(
            std::ptr::null_mut(),
            &raw const resource,
            &raw const view,
            at,
        );
    }
    let mut list = HostList::fresh(host).unwrap();
    readable(host, &mut list, state, 0, true);
    let (exact, _) = buffer_source(host, base + 24, 64, &words, true).unwrap();
    let upload = factory::make(host, Kind::Upload, 256).unwrap();
    let values: Vec<u8> = (0..64_u8)
        .map(|at| at.wrapping_mul(3).wrapping_add(9))
        .collect();
    let into = std::ptr::with_exposed_provenance_mut::<u8>(upload.cpu);
    unsafe { into.copy_from_nonoverlapping(values.as_ptr(), 64) };
    unsafe {
        list.list()
            .CopyBufferRegion(&exact.buffer().resource, 0, &upload.resource, 0, 64);
    }
    assert!(list.close().is_ok());
    let mut fence = std::ptr::null_mut();
    let id = ID3D12Fence::IID;
    let made =
        unsafe { crate::fence::create(std::ptr::null_mut(), 0, 0, &raw const id, &raw mut fence) };
    assert_eq!(made, crate::object::S_OK);
    Run {
        sides: vec![Side {
            host: list,
            uploads: Vec::new(),
        }],
        order: vec![0],
    }
    .run(host);
    unsafe { crate::fence::set(fence, 3) };
    flights::drain();
    flights::force(false);
    assert_eq!(&memory[24..88], &values[..]);
    assert_eq!((memory[23], memory[88]), (0x33, 0x33));
    assert_eq!(unsafe { crate::fence::value(fence) }, 3);
    let release: unsafe extern "system" fn(*mut std::ffi::c_void) -> u32 =
        unsafe { super::method(fence, 0x10) };
    assert_eq!(unsafe { release(fence) }, 0);
    drop((exact, upload));
    unregister(base, object);
    super::levels::release(views);
    drop(memory);
}

/// A fence the host's queue waits on, signalled when dropped so the queue
/// runs on whatever a test finds.
struct Unblock(windows::Win32::Graphics::Direct3D12::ID3D12Fence);

impl Drop for Unblock {
    /// Signals the fence to 1, which the queue waits for.
    fn drop(&mut self) {
        let _ = unsafe { self.0.Signal(1) };
    }
}

/// On the card, spec 03 3.7 step 7 with flights on for this thread: of two
/// flights writing exact copies apart, the second held on the card behind
/// a fence the test signals, a wait for what the first writes ends once
/// the first has landed, its bytes in title memory, while the second stays
/// in the air, its range still the title's; once the fence is signalled
/// the line lands the second too.
#[test]
fn flights_wait_only_for_those_they_reach() {
    use crate::descriptor::heap::DescriptorHeap;
    use crate::descriptor::pc::{buffer_source, readable};
    use crate::descriptor::write::placed_unordered;
    use crate::list::flights::{self, Why};
    use crate::list::handoff::{Run, Side};
    use crate::list::host::HostList;
    use crate::memory::factory::{self, Kind};
    use crate::object::Object;
    use windows::Win32::Graphics::Direct3D12::{D3D12_FENCE_FLAG_NONE, ID3D12Fence};
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    flights::force(true);
    let mut memory = vec![0x33_u8; 256 << 10];
    let base = u64::try_from(memory.as_mut_ptr().expose_provenance()).unwrap();
    let object = 0x5150_0074_usize;
    register(base, 256 << 10, object);
    let views = super::levels::view_heap(4);
    let state = unsafe { Object::<DescriptorHeap>::state(views) };
    let words: [u32; 10] = [2, 1, 0, 0, 4, 0, 0, 0, 0, 0];
    let mut resource = [0_u32; 14];
    resource[0] = 1;
    resource[4] = 64;
    let places = [24_usize, (128 << 10) + 24];
    let mut kept = Vec::new();
    let mut runs = Vec::new();
    for (slot, &place) in (0_u8..).zip(&places) {
        let address = base + place as u64;
        let mut view = [0_u32; 16];
        view[..10].copy_from_slice(&words);
        view[10] = u32::try_from(address & 0xFFFF_FFFF).unwrap();
        view[11] = u32::try_from(address >> 32).unwrap();
        let at = state.handle(u32::from(slot)).unwrap();
        unsafe {
            placed_unordered(
                std::ptr::null_mut(),
                &raw const resource,
                &raw const view,
                at,
            );
        }
        let mut list = HostList::fresh(host).unwrap();
        readable(host, &mut list, state, u32::from(slot), true);
        let (exact, _) = buffer_source(host, address, 64, &words, true).unwrap();
        let upload = factory::make(host, Kind::Upload, 256).unwrap();
        let values: Vec<u8> = (0..64_u8)
            .map(|at| at.wrapping_mul(5).wrapping_add(slot + 1))
            .collect();
        let into = std::ptr::with_exposed_provenance_mut::<u8>(upload.cpu);
        unsafe { into.copy_from_nonoverlapping(values.as_ptr(), 64) };
        unsafe {
            list.list()
                .CopyBufferRegion(&exact.buffer().resource, 0, &upload.resource, 0, 64);
        }
        assert!(list.close().is_ok());
        runs.push(Run {
            sides: vec![Side {
                host: list,
                uploads: Vec::new(),
            }],
            order: vec![0],
        });
        kept.push((exact, upload, values));
    }
    let blocker: ID3D12Fence =
        unsafe { host.device().CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
    let mut runs = runs.into_iter();
    runs.next().unwrap().run(host);
    crate::list::send::wait_sent();
    unsafe { host.queue().Wait(&blocker, 1) }.unwrap();
    let unblock = Unblock(blocker);
    runs.next().unwrap().run(host);
    let [first, second] = places.map(|place| (base + place as u64, base + place as u64 + 64));
    flights::settle(Why::Read, || flights::touches(&[first]));
    let first_landed = memory[places[0]..places[0] + 64] == kept[0].2[..];
    let second_flying = flights::touches(&[second]);
    let second_untouched = memory[places[1]..places[1] + 64]
        .iter()
        .all(|&byte| byte == 0x33);
    drop(unblock);
    flights::drain();
    flights::force(false);
    assert!(first_landed, "the first flight had not landed");
    assert!(second_flying, "the wait landed the second flight too");
    assert!(
        second_untouched,
        "the second flight's range changed before it landed"
    );
    assert_eq!(&memory[places[1]..places[1] + 64], &kept[1].2[..]);
    for &place in &places {
        assert_eq!((memory[place - 1], memory[place + 64]), (0x33, 0x33));
    }
    drop(kept);
    unregister(base, object);
    super::levels::release(views);
    drop(memory);
}

/// On the card, spec 03 3.9 point 2 with flights on for this thread: a
/// submission declaring writes to the same range of a copy with a card
/// side as a flight still held on the card behind a fence goes on without
/// waiting for it, both in the air at once; once the fence is signalled
/// the line lands both. Should it wait, a watchdog signals the fence after
/// five seconds, so the test fails rather than hangs.
#[test]
fn writes_to_card_sides_do_not_wait_for_flights() {
    use crate::list::flights;
    use crate::list::handoff::{Run, Side};
    use crate::list::host::HostList;
    use windows::Win32::Graphics::Direct3D12::{D3D12_FENCE_FLAG_NONE, ID3D12Fence};
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let size = 256 << 10;
    let placement = ravana_sys::vm::Placement {
        lowest: 0x1D_0000_0000,
        highest: (1 << 37) - 1,
        alignment: 64 << 10,
        top_down: false,
    };
    let Ok(memory) = ravana_sys::vm::allocate(None, size, 0x20_3000, 0x04, placement) else {
        return;
    };
    let base = u64::try_from(memory).unwrap();
    let length = u64::try_from(size).unwrap();
    let object = 0x5150_0078_usize;
    register(base, length, object);
    let copy = crate::memory::table::find(host, base, length).unwrap();
    if copy.card().is_some() {
        flights::force(true);
        let blocker: ID3D12Fence =
            unsafe { host.device().CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
        crate::list::send::wait_sent();
        unsafe { host.queue().Wait(&blocker, 1) }.unwrap();
        let unblock = Unblock(blocker.clone());
        let (told, heard) = std::sync::mpsc::channel::<()>();
        let watchdog = std::thread::spawn(move || {
            if heard.recv_timeout(Duration::from_secs(5)).is_err() {
                let _ = unsafe { blocker.Signal(1) };
            }
        });
        let run = || {
            let mut list = HostList::fresh(host).unwrap();
            list.declare_written(&copy, base, 64 << 10);
            assert!(list.close().is_ok());
            Run {
                sides: vec![Side {
                    host: list,
                    uploads: Vec::new(),
                }],
                order: vec![0],
            }
            .run(host);
        };
        run();
        let started = Instant::now();
        run();
        let took = started.elapsed();
        let both_flying = flights::touches(&[(base, base + (64 << 10))]) && !flights::idle();
        let _ = told.send(());
        let _ = watchdog.join();
        drop(unblock);
        flights::drain();
        flights::force(false);
        assert!(
            took < Duration::from_secs(2),
            "the second submission waited {took:?} for the first"
        );
        assert!(both_flying, "the flights were not both in the air");
    }
    drop(copy);
    unregister(base, object);
    let _ = unsafe { ravana_sys::vm::free(memory, 0, 0x8000) };
}

/// On the card, spec 03's steps on the card with flights at stage 2 for
/// this thread: a fill of a constant buffer whose bytes a flight still held
/// on the card behind a fence writes is copied on the card behind it, and
/// its submission does not wait; once the fence is signalled, the buffer
/// its slot was pointed at holds the flight's bytes where it wrote and the
/// title's beside them. Should it wait, a watchdog signals the fence after
/// five seconds, so the test fails rather than hangs.
#[test]
fn fills_flights_write_are_done_on_the_card() {
    use crate::list::host::HostList;
    use crate::list::{card_steps, flights};
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_DESCRIPTOR_HEAP_DESC, D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, D3D12_FENCE_FLAG_NONE,
        ID3D12DescriptorHeap, ID3D12Fence,
    };
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let size = 256 << 10;
    let placement = ravana_sys::vm::Placement {
        lowest: 0x1D_0000_0000,
        highest: (1 << 37) - 1,
        alignment: 64 << 10,
        top_down: false,
    };
    let Ok(memory) = ravana_sys::vm::allocate(None, size, 0x20_3000, 0x04, placement) else {
        return;
    };
    assert!(ravana_sys::safe::write(memory, &vec![0x5A; size]));
    let base = u64::try_from(memory).unwrap();
    let length = u64::try_from(size).unwrap();
    let object = 0x5150_0090_usize;
    register(base, length, object);
    let copy = crate::memory::table::find(host, base, length).unwrap();
    if let Some(card) = copy.card() {
        flights::force_stage(2);
        card_steps::force(Some(2));
        copy.refresh(base, length);
        let description = D3D12_DESCRIPTOR_HEAP_DESC {
            Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
            NumDescriptors: 1,
            ..Default::default()
        };
        let slots: ID3D12DescriptorHeap =
            unsafe { host.device().CreateDescriptorHeap(&raw const description) }.unwrap();
        let slot = unsafe { slots.GetCPUDescriptorHandleForHeapStart() }.ptr;
        let blocker: ID3D12Fence =
            unsafe { host.device().CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
        crate::list::send::wait_sent();
        unsafe { host.queue().Wait(&blocker, 1) }.unwrap();
        let unblock = Unblock(blocker.clone());
        let (told, heard) = std::sync::mpsc::channel::<()>();
        let watchdog = std::thread::spawn(move || {
            if heard.recv_timeout(Duration::from_secs(5)).is_err() {
                let _ = unsafe { blocker.Signal(1) };
            }
        });
        let (offset, place) = (64_u64 << 10, 0x300_u64);
        let mut list = HostList::fresh(host).unwrap();
        list.declare_written(&copy, base + offset, 64 << 10);
        let upload = written_by_card(&list, &card.card, offset + place, 0x3C);
        submit_alone(host, list);
        let started = Instant::now();
        let mut list = HostList::fresh(host).unwrap();
        let filled = list.fill_for_slot(host, (base + offset + place, 256), (slot, 256, 256));
        submit_alone(host, list);
        let took = started.elapsed();
        let flying = !flights::idle();
        let made = card_steps::last();
        let _ = told.send(());
        let _ = watchdog.join();
        drop(unblock);
        flights::drain();
        card_steps::force(None);
        flights::force(false);
        assert!(filled.is_some(), "no scratch for the fill");
        assert!(
            took < Duration::from_secs(2),
            "the fill's submission waited {took:?} for the flight"
        );
        assert!(flying, "the flight had landed before the fill's submission");
        let (between, pointed) = made.expect("the fill was not done on the card");
        assert_eq!(pointed.len(), 1);
        let (pointed_slot, at, bytes) = pointed[0];
        assert_eq!((pointed_slot, bytes), (slot, 256));
        let read = read_back(host, &between.resource, at, 256);
        assert_eq!(read[..16], [0x3C; 16]);
        assert!(read[16..].iter().all(|&byte| byte == 0x5A), "{read:?}");
        drop((upload, slots));
    }
    drop(copy);
    unregister(base, object);
    let _ = unsafe { ravana_sys::vm::free(memory, 0, 0x8000) };
}

/// On the card, with flights at stage 2 for this thread, no steps done on
/// the card and read waits left to the lists: a submission of two lists,
/// the second filling from bytes a flight held on the card behind a fence
/// still writes, waits for that flight before the second list's steps, and
/// that fill takes the bytes the flight wrote once it landed, while the
/// first list's fill of bytes no flight writes was done before the wait: it
/// holds the title's bytes as they were, not those a thread writes there a
/// quarter of a second in, before it signals the fence at half a second.
#[test]
fn read_waits_wait_before_their_own_list() {
    use crate::list::handoff::{LATE_TESTED, Run, Side};
    use crate::list::host::{HostList, Step};
    use crate::list::{card_steps, flights};
    use windows::Win32::Graphics::Direct3D12::{D3D12_FENCE_FLAG_NONE, ID3D12Fence};
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let size = 256 << 10;
    let placement = ravana_sys::vm::Placement {
        lowest: 0x1D_8000_0000,
        highest: (1 << 37) - 1,
        alignment: 64 << 10,
        top_down: false,
    };
    let Ok(memory) = ravana_sys::vm::allocate(None, size, 0x20_3000, 0x04, placement) else {
        return;
    };
    assert!(ravana_sys::safe::write(memory, &vec![0x5A; size]));
    let base = u64::try_from(memory).unwrap();
    let length = u64::try_from(size).unwrap();
    let object = 0x5150_00A0_usize;
    register(base, length, object);
    let copy = crate::memory::table::find(host, base, length).unwrap();
    if let Some(card) = copy.card() {
        flights::force_stage(2);
        card_steps::force(Some(0));
        LATE_TESTED.store(true, std::sync::atomic::Ordering::Relaxed);
        copy.refresh(base, length);
        let blocker: ID3D12Fence =
            unsafe { host.device().CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
        crate::list::send::wait_sent();
        unsafe { host.queue().Wait(&blocker, 1) }.unwrap();
        let unblock = Unblock(blocker.clone());
        let (offset, place) = (64_u64 << 10, 0x300_u64);
        let mut list = HostList::fresh(host).unwrap();
        list.declare_written(&copy, base + offset, 64 << 10);
        let upload = written_by_card(&list, &card.card, offset + place, 0x3C);
        submit_alone(host, list);
        let early = memory + (128 << 10);
        let watchdog = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(250));
            assert!(ravana_sys::safe::write(early, &[0x77; 256]));
            std::thread::sleep(Duration::from_millis(250));
            let _ = unsafe { blocker.Signal(1) };
        });
        let filled_at = |list: &HostList| {
            list.steps().iter().find_map(|step| match step {
                Step::Fill { into, .. } => Some(*into),
                _ => None,
            })
        };
        let mut first = HostList::fresh(host).unwrap();
        assert!(first.fill(host, base + (128 << 10), 256).is_some());
        let mut second = HostList::fresh(host).unwrap();
        assert!(second.fill(host, base + offset + place, 256).is_some());
        let (first_into, second_into) = (filled_at(&first).unwrap(), filled_at(&second).unwrap());
        assert!(first.close().is_ok() && second.close().is_ok());
        let started = Instant::now();
        let sides = [first, second].map(|host| Side {
            host,
            uploads: Vec::new(),
        });
        Run {
            sides: Vec::from(sides),
            order: vec![0, 1],
        }
        .run(host);
        let took = started.elapsed();
        let read = |at: usize| {
            let mut bytes = vec![0_u8; 256];
            assert!(ravana_sys::safe::read(at, &mut bytes));
            bytes
        };
        let (first_bytes, second_bytes) = (read(first_into), read(second_into));
        let _ = watchdog.join();
        drop(unblock);
        flights::drain();
        LATE_TESTED.store(false, std::sync::atomic::Ordering::Relaxed);
        card_steps::force(None);
        flights::force(false);
        assert!(
            took >= Duration::from_millis(300),
            "the submission did not wait for the flight: {took:?}"
        );
        assert!(first_bytes.iter().all(|&byte| byte == 0x5A));
        assert_eq!(second_bytes[..16], [0x3C; 16]);
        assert!(second_bytes[16..].iter().all(|&byte| byte == 0x5A));
        drop(upload);
    }
    drop(copy);
    unregister(base, object);
    let _ = unsafe { ravana_sys::vm::free(memory, 0, 0x8000) };
}

/// A descriptor heap of one view slot on `host`, and that slot's processor
/// handle.
fn one_slot(
    host: &crate::host::Host,
) -> (
    windows::Win32::Graphics::Direct3D12::ID3D12DescriptorHeap,
    usize,
) {
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_DESCRIPTOR_HEAP_DESC, D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, ID3D12DescriptorHeap,
    };
    let description = D3D12_DESCRIPTOR_HEAP_DESC {
        Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
        NumDescriptors: 1,
        ..Default::default()
    };
    let slots: ID3D12DescriptorHeap =
        unsafe { host.device().CreateDescriptorHeap(&raw const description) }.unwrap();
    let slot = unsafe { slots.GetCPUDescriptorHandleForHeapStart() }.ptr;
    (slots, slot)
}

/// Where the first fill among the steps of `list` puts its bytes.
fn first_fill(list: &crate::list::host::HostList) -> Option<usize> {
    list.steps().iter().find_map(|step| match step {
        crate::list::host::Step::Fill { into, .. } => Some(*into),
        _ => None,
    })
}

/// On the card, with flights at stage 2 for this thread, read waits left to
/// the lists and steps taken group by group: a submission of two lists,
/// the first filling a table slot from bytes a flight held on the card
/// behind a fence still writes, the second filling from the same bytes a
/// constant buffer something besides table slots reads, which cannot go to
/// the card, has the first fill done on the card behind the flight, where
/// the whole submission was refused before, and the second list waiting
/// for the flight before its steps; the slot's buffer and the second fill
/// both hold the bytes the flight wrote beside the title's.
#[test]
fn groups_that_cannot_go_wait_in_their_lists() {
    use crate::list::handoff::{LATE_TESTED, Run, Side};
    use crate::list::host::HostList;
    use crate::list::{card_steps, flights};
    use windows::Win32::Graphics::Direct3D12::{D3D12_FENCE_FLAG_NONE, ID3D12Fence};
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let size = 256 << 10;
    let placement = ravana_sys::vm::Placement {
        lowest: 0x1E_8000_0000,
        highest: (1 << 37) - 1,
        alignment: 64 << 10,
        top_down: false,
    };
    let Ok(memory) = ravana_sys::vm::allocate(None, size, 0x20_3000, 0x04, placement) else {
        return;
    };
    assert!(ravana_sys::safe::write(memory, &vec![0x5A; size]));
    let base = u64::try_from(memory).unwrap();
    let length = u64::try_from(size).unwrap();
    let object = 0x5150_00B2_usize;
    register(base, length, object);
    let copy = crate::memory::table::find(host, base, length).unwrap();
    if let Some(card) = copy.card() {
        flights::force_stage(2);
        card_steps::force(Some(2));
        card_steps::force_each(Some(true));
        LATE_TESTED.store(true, std::sync::atomic::Ordering::Relaxed);
        copy.refresh(base, length);
        let (slots, slot) = one_slot(host);
        let blocker: ID3D12Fence =
            unsafe { host.device().CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
        crate::list::send::wait_sent();
        unsafe { host.queue().Wait(&blocker, 1) }.unwrap();
        let unblock = Unblock(blocker.clone());
        let (offset, place) = (64_u64 << 10, 0x300_u64);
        let mut list = HostList::fresh(host).unwrap();
        list.declare_written(&copy, base + offset, 64 << 10);
        let upload = written_by_card(&list, &card.card, offset + place, 0x3C);
        submit_alone(host, list);
        let watchdog = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(500));
            let _ = unsafe { blocker.Signal(1) };
        });
        let mut first = HostList::fresh(host).unwrap();
        let filled = first.fill_for_slot(host, (base + offset + place, 256), (slot, 256, 256));
        let mut second = HostList::fresh(host).unwrap();
        assert!(second.fill(host, base + offset + place, 256).is_some());
        let second_into = first_fill(&second).unwrap();
        assert!(first.close().is_ok() && second.close().is_ok());
        let started = Instant::now();
        let sides = [first, second].map(|host| Side {
            host,
            uploads: Vec::new(),
        });
        Run {
            sides: Vec::from(sides),
            order: vec![0, 1],
        }
        .run(host);
        let took = started.elapsed();
        let mut second_bytes = vec![0_u8; 256];
        assert!(ravana_sys::safe::read(second_into, &mut second_bytes));
        let made = card_steps::last();
        let _ = watchdog.join();
        drop(unblock);
        flights::drain();
        LATE_TESTED.store(false, std::sync::atomic::Ordering::Relaxed);
        card_steps::force_each(None);
        card_steps::force(None);
        flights::force(false);
        assert!(filled.is_some(), "no scratch for the slot's fill");
        assert!(
            took >= Duration::from_millis(300),
            "the second list did not wait for the flight: {took:?}"
        );
        assert_eq!(second_bytes[..16], [0x3C; 16]);
        assert!(second_bytes[16..].iter().all(|&byte| byte == 0x5A));
        let (between, pointed) = made.expect("the slot's fill was not done on the card");
        assert_eq!(pointed.len(), 1);
        let read = read_back(host, &between.resource, pointed[0].1, 256);
        assert_eq!(read[..16], [0x3C; 16]);
        assert!(read[16..].iter().all(|&byte| byte == 0x5A), "{read:?}");
        drop((upload, slots));
    }
    drop(copy);
    unregister(base, object);
    let _ = unsafe { ravana_sys::vm::free(memory, 0, 0x8000) };
}

/// On the card, with flights at stage 2 for this thread, copies at their
/// place taken in order and fills after writes of their own list left to
/// the submission (`RAVANA_FILLS_AFTER_WRITES=0`): a list copying at its
/// place out of bytes a flight still held on the card behind a fence
/// writes, then filling a table slot from the copy's destination, has the
/// fill read the copy's source on the card behind the flight, where the
/// copy in its way refused the submission before, so the submission does
/// not wait; the slot's buffer holds the flight's bytes beside the
/// title's, and so does title memory at the destination once the line has
/// landed.
#[test]
fn fills_behind_copies_in_lists_read_their_sources() {
    use crate::list::host::HostList;
    use crate::list::{card_steps, fills_after, flights, placed};
    use windows::Win32::Graphics::Direct3D12::{D3D12_FENCE_FLAG_NONE, ID3D12Fence};
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let size = 256 << 10;
    let placement = ravana_sys::vm::Placement {
        lowest: 0x1F_8000_0000,
        highest: (1 << 37) - 1,
        alignment: 64 << 10,
        top_down: false,
    };
    let Ok(memory) = ravana_sys::vm::allocate(None, size, 0x20_3000, 0x04, placement) else {
        return;
    };
    assert!(ravana_sys::safe::write(memory, &vec![0x5A; size]));
    let base = u64::try_from(memory).unwrap();
    let length = u64::try_from(size).unwrap();
    let object = 0x5150_00B4_usize;
    register(base, length, object);
    let copy = crate::memory::table::find(host, base, length).unwrap();
    if let Some(card) = copy.card() {
        flights::force_stage(2);
        card_steps::force(Some(2));
        card_steps::force_ordered(Some(true));
        fills_after::force(Some(false));
        copy.refresh(base, length);
        let (slots, slot) = one_slot(host);
        let blocker: ID3D12Fence =
            unsafe { host.device().CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
        crate::list::send::wait_sent();
        unsafe { host.queue().Wait(&blocker, 1) }.unwrap();
        let unblock = Unblock(blocker.clone());
        let (told, heard) = std::sync::mpsc::channel::<()>();
        let watchdog = std::thread::spawn(move || {
            if heard.recv_timeout(Duration::from_secs(5)).is_err() {
                let _ = unsafe { blocker.Signal(1) };
            }
        });
        let (offset, place, target) = (64_u64 << 10, 0x300_u64, 0x1000_u64);
        let mut list = HostList::fresh(host).unwrap();
        list.declare_written(&copy, base + offset, 64 << 10);
        let upload = written_by_card(&list, &card.card, offset + place, 0x3C);
        submit_alone(host, list);
        let started = Instant::now();
        let mut list = HostList::fresh(host).unwrap();
        placed::copy(&mut list, base + target, base + offset + place, 256);
        let filled = list.fill_for_slot(host, (base + target, 256), (slot, 256, 256));
        submit_alone(host, list);
        let took = started.elapsed();
        let made = card_steps::last();
        let _ = told.send(());
        let _ = watchdog.join();
        drop(unblock);
        flights::drain();
        fills_after::force(None);
        card_steps::force_ordered(None);
        card_steps::force(None);
        flights::force(false);
        assert!(filled.is_some(), "no scratch for the fill");
        assert!(
            took < Duration::from_secs(2),
            "the submission waited {took:?} for the flight"
        );
        let (between, pointed) = made.expect("the fill was not done on the card");
        assert_eq!(pointed.len(), 1);
        let read = read_back(host, &between.resource, pointed[0].1, 256);
        assert_eq!(read[..16], [0x3C; 16]);
        assert!(read[16..].iter().all(|&byte| byte == 0x5A), "{read:?}");
        let mut title = vec![0_u8; 256];
        assert!(ravana_sys::safe::read(
            memory + usize::try_from(target).unwrap(),
            &mut title
        ));
        assert_eq!(title, read);
        drop((upload, slots));
    }
    drop(copy);
    unregister(base, object);
    let _ = unsafe { ravana_sys::vm::free(memory, 0, 0x8000) };
}

/// On the card, with flights at stage 2 for this thread, copies at their
/// place taken in order, fills planned by the bytes their views read and
/// fills after writes of their own list left to the submission
/// (`RAVANA_FILLS_AFTER_WRITES=0`): a list copying 0x230 bytes at its place
/// out of bytes a flight still held on the card behind a fence writes,
/// then filling a table slot from the copy's destination through a
/// constant view the PC makes 768 bytes long, has the fill read the copy's
/// source on the card behind the flight, as the title's view reads only
/// what the copy writes, so the submission does not wait; the slot's bytes
/// the title's view reads hold the flight's beside the title's.
#[test]
fn fills_rounded_up_behind_copies_read_their_sources() {
    use crate::list::host::HostList;
    use crate::list::{card_steps, fills_after, flights, placed};
    use windows::Win32::Graphics::Direct3D12::{D3D12_FENCE_FLAG_NONE, ID3D12Fence};
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let size = 256 << 10;
    let placement = ravana_sys::vm::Placement {
        lowest: 0x1F_C000_0000,
        highest: (1 << 37) - 1,
        alignment: 64 << 10,
        top_down: false,
    };
    let Ok(memory) = ravana_sys::vm::allocate(None, size, 0x20_3000, 0x04, placement) else {
        return;
    };
    assert!(ravana_sys::safe::write(memory, &vec![0x5A; size]));
    let base = u64::try_from(memory).unwrap();
    let length = u64::try_from(size).unwrap();
    let object = 0x5150_00B5_usize;
    register(base, length, object);
    let copy = crate::memory::table::find(host, base, length).unwrap();
    if let Some(card) = copy.card() {
        flights::force_stage(2);
        card_steps::force(Some(2));
        card_steps::force_ordered(Some(true));
        card_steps::force_true_size(Some(true));
        fills_after::force(Some(false));
        copy.refresh(base, length);
        let (slots, slot) = one_slot(host);
        let blocker: ID3D12Fence =
            unsafe { host.device().CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
        crate::list::send::wait_sent();
        unsafe { host.queue().Wait(&blocker, 1) }.unwrap();
        let unblock = Unblock(blocker.clone());
        let (told, heard) = std::sync::mpsc::channel::<()>();
        let watchdog = std::thread::spawn(move || {
            if heard.recv_timeout(Duration::from_secs(5)).is_err() {
                let _ = unsafe { blocker.Signal(1) };
            }
        });
        let (offset, place, target) = (64_u64 << 10, 0x300_u64, 0x1000_u64);
        let mut list = HostList::fresh(host).unwrap();
        list.declare_written(&copy, base + offset, 64 << 10);
        let upload = written_by_card(&list, &card.card, offset + place, 0x3C);
        submit_alone(host, list);
        let started = Instant::now();
        let mut list = HostList::fresh(host).unwrap();
        placed::copy(&mut list, base + target, base + offset + place, 0x230);
        let filled = list.fill_for_slot(host, (base + target, 768), (slot, 768, 0x230));
        submit_alone(host, list);
        let took = started.elapsed();
        let made = card_steps::last();
        let _ = told.send(());
        let _ = watchdog.join();
        drop(unblock);
        flights::drain();
        fills_after::force(None);
        card_steps::force_true_size(None);
        card_steps::force_ordered(None);
        card_steps::force(None);
        flights::force(false);
        assert!(filled.is_some(), "no scratch for the fill");
        assert!(
            took < Duration::from_secs(2),
            "the submission waited {took:?} for the flight"
        );
        let (between, pointed) = made.expect("the fill was not done on the card");
        assert_eq!(pointed.len(), 1);
        assert_eq!(pointed[0].2, 768);
        let read = read_back(host, &between.resource, pointed[0].1, 0x230);
        assert_eq!(read[..16], [0x3C; 16]);
        assert!(read[16..].iter().all(|&byte| byte == 0x5A), "{read:?}");
        drop((upload, slots));
    }
    drop(copy);
    unregister(base, object);
    let _ = unsafe { ravana_sys::vm::free(memory, 0, 0x8000) };
}

/// On the card, with flights at stage 2 for this thread and copies at
/// their place leaving title memory to their landing: a list copying at
/// its place out of bytes a flight still held on the card behind a fence
/// writes, with nothing after it reading the destination on the processor,
/// does not wait for the flight; once the line has landed, title memory at
/// the destination holds what the card copied, the flight's bytes beside
/// the title's.
#[test]
fn copies_in_lists_leave_title_memory_to_their_landing() {
    use crate::list::host::HostList;
    use crate::list::{flights, placed};
    use windows::Win32::Graphics::Direct3D12::{D3D12_FENCE_FLAG_NONE, ID3D12Fence};
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let size = 256 << 10;
    let placement = ravana_sys::vm::Placement {
        lowest: 0x1F_E000_0000,
        highest: (1 << 37) - 1,
        alignment: 64 << 10,
        top_down: false,
    };
    let Ok(memory) = ravana_sys::vm::allocate(None, size, 0x20_3000, 0x04, placement) else {
        return;
    };
    assert!(ravana_sys::safe::write(memory, &vec![0x5A; size]));
    let base = u64::try_from(memory).unwrap();
    let length = u64::try_from(size).unwrap();
    let object = 0x5150_00B6_usize;
    register(base, length, object);
    let copy = crate::memory::table::find(host, base, length).unwrap();
    if let Some(card) = copy.card() {
        flights::force_stage(2);
        placed::force_no_wait(Some(true));
        copy.refresh(base, length);
        let blocker: ID3D12Fence =
            unsafe { host.device().CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
        crate::list::send::wait_sent();
        unsafe { host.queue().Wait(&blocker, 1) }.unwrap();
        let unblock = Unblock(blocker.clone());
        let (told, heard) = std::sync::mpsc::channel::<()>();
        let watchdog = std::thread::spawn(move || {
            if heard.recv_timeout(Duration::from_secs(5)).is_err() {
                let _ = unsafe { blocker.Signal(1) };
            }
        });
        let (offset, place, target) = (64_u64 << 10, 0x300_u64, 0x1000_u64);
        let mut list = HostList::fresh(host).unwrap();
        list.declare_written(&copy, base + offset, 64 << 10);
        let upload = written_by_card(&list, &card.card, offset + place, 0x3C);
        submit_alone(host, list);
        let started = Instant::now();
        let mut list = HostList::fresh(host).unwrap();
        placed::copy(&mut list, base + target, base + offset + place, 256);
        submit_alone(host, list);
        let took = started.elapsed();
        let _ = told.send(());
        let _ = watchdog.join();
        drop(unblock);
        flights::drain();
        placed::force_no_wait(None);
        flights::force(false);
        assert!(
            took < Duration::from_secs(2),
            "the submission waited {took:?} for the flight"
        );
        let mut title = vec![0_u8; 256];
        assert!(ravana_sys::safe::read(
            memory + usize::try_from(target).unwrap(),
            &mut title
        ));
        assert_eq!(title[..16], [0x3C; 16]);
        assert!(title[16..].iter().all(|&byte| byte == 0x5A), "{title:?}");
        drop(upload);
    }
    drop(copy);
    unregister(base, object);
    let _ = unsafe { ravana_sys::vm::free(memory, 0, 0x8000) };
}

/// On the card, spec 03's steps on the card for title copies, with flights
/// at stage 2 for this thread: a title copy whose source a flight still
/// held on the card behind a fence writes is done on the card behind it,
/// and a fill reading the copy's destination after it is taken along, so
/// the submission does not wait; once the fence is signalled and the line
/// has landed, title memory at the destination holds the flight's bytes
/// where it wrote and the title's beside them, as the slot's buffer does.
#[test]
fn title_copies_flights_reach_are_done_on_the_card() {
    use crate::list::host::HostList;
    use crate::list::{card_steps, flights};
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_DESCRIPTOR_HEAP_DESC, D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, D3D12_FENCE_FLAG_NONE,
        ID3D12DescriptorHeap, ID3D12Fence,
    };
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let size = 256 << 10;
    let placement = ravana_sys::vm::Placement {
        lowest: 0x1D_0000_0000,
        highest: (1 << 37) - 1,
        alignment: 64 << 10,
        top_down: false,
    };
    let Ok(memory) = ravana_sys::vm::allocate(None, size, 0x20_3000, 0x04, placement) else {
        return;
    };
    assert!(ravana_sys::safe::write(memory, &vec![0x5A; size]));
    let base = u64::try_from(memory).unwrap();
    let length = u64::try_from(size).unwrap();
    let object = 0x5150_0091_usize;
    register(base, length, object);
    let copy = crate::memory::table::find(host, base, length).unwrap();
    if let Some(card) = copy.card() {
        flights::force_stage(2);
        card_steps::force(Some(2));
        copy.refresh(base, length);
        let description = D3D12_DESCRIPTOR_HEAP_DESC {
            Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
            NumDescriptors: 1,
            ..Default::default()
        };
        let slots: ID3D12DescriptorHeap =
            unsafe { host.device().CreateDescriptorHeap(&raw const description) }.unwrap();
        let slot = unsafe { slots.GetCPUDescriptorHandleForHeapStart() }.ptr;
        let blocker: ID3D12Fence =
            unsafe { host.device().CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
        crate::list::send::wait_sent();
        unsafe { host.queue().Wait(&blocker, 1) }.unwrap();
        let unblock = Unblock(blocker.clone());
        let (told, heard) = std::sync::mpsc::channel::<()>();
        let watchdog = std::thread::spawn(move || {
            if heard.recv_timeout(Duration::from_secs(5)).is_err() {
                let _ = unsafe { blocker.Signal(1) };
            }
        });
        let (offset, place, target) = (64_u64 << 10, 0x300_u64, 0x1000_u64);
        let mut list = HostList::fresh(host).unwrap();
        list.declare_written(&copy, base + offset, 64 << 10);
        let upload = written_by_card(&list, &card.card, offset + place, 0x3C);
        submit_alone(host, list);
        let started = Instant::now();
        let mut list = HostList::fresh(host).unwrap();
        list.defer_copy(base + target, base + offset + place, 256);
        let filled = list.fill_for_slot(host, (base + target, 256), (slot, 256, 256));
        submit_alone(host, list);
        let took = started.elapsed();
        let flying = !flights::idle();
        let made = card_steps::last();
        let _ = told.send(());
        let _ = watchdog.join();
        drop(unblock);
        flights::drain();
        card_steps::force(None);
        flights::force(false);
        assert!(filled.is_some(), "no scratch for the fill");
        assert!(
            took < Duration::from_secs(2),
            "the copy's submission waited {took:?} for the flight"
        );
        assert!(flying, "the flight had landed before the copy's submission");
        let mut title = vec![0_u8; 256];
        assert!(ravana_sys::safe::read(
            memory + usize::try_from(target).unwrap(),
            &mut title
        ));
        assert_eq!(title[..16], [0x3C; 16]);
        assert!(title[16..].iter().all(|&byte| byte == 0x5A), "{title:?}");
        let (between, pointed) = made.expect("the steps were not done on the card");
        assert_eq!(pointed.len(), 1);
        let read = read_back(host, &between.resource, pointed[0].1, 256);
        assert_eq!(read, title);
        drop((upload, slots));
    }
    drop(copy);
    unregister(base, object);
    let _ = unsafe { ravana_sys::vm::free(memory, 0, 0x8000) };
}

/// On the card, spec 03's steps on the card take the copy the flights write
/// through, as the spec's holder does: a fill of bytes a flight still held
/// on the card behind a fence writes through the copy of an outer buffer
/// object, where the copy of an inner object is the one found for those
/// bytes, is copied on the card out of the outer copy behind the flight,
/// and its submission does not wait. Should it wait, a watchdog signals the
/// fence after five seconds, so the test fails rather than hangs.
#[test]
fn steps_take_the_copy_flights_write_through() {
    use crate::list::host::HostList;
    use crate::list::{card_steps, flights};
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_DESCRIPTOR_HEAP_DESC, D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, D3D12_FENCE_FLAG_NONE,
        ID3D12DescriptorHeap, ID3D12Fence,
    };
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let size = 256 << 10;
    let placement = ravana_sys::vm::Placement {
        lowest: 0x1D_8000_0000,
        highest: (1 << 37) - 1,
        alignment: 64 << 10,
        top_down: false,
    };
    let Ok(memory) = ravana_sys::vm::allocate(None, size, 0x20_3000, 0x04, placement) else {
        return;
    };
    assert!(ravana_sys::safe::write(memory, &vec![0x5A; size]));
    let base = u64::try_from(memory).unwrap();
    let length = u64::try_from(size).unwrap();
    let (offset, place, inner_length) = (64_u64 << 10, 0x300_u64, 64_u64 << 10);
    let (outer_object, inner_object) = (0x5150_00A0_usize, 0x5150_00A1_usize);
    register(base, length, outer_object);
    let outer = crate::memory::table::find(host, base, length).unwrap();
    register(base + offset, inner_length, inner_object);
    let inner = crate::memory::table::find(host, base + offset, inner_length).unwrap();
    assert_ne!(outer.serial(), inner.serial());
    if let (Some(card), Some(_)) = (outer.card(), inner.card()) {
        flights::force_stage(2);
        card_steps::force(Some(2));
        outer.refresh(base, length);
        inner.refresh(base + offset, inner_length);
        let description = D3D12_DESCRIPTOR_HEAP_DESC {
            Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
            NumDescriptors: 1,
            ..Default::default()
        };
        let slots: ID3D12DescriptorHeap =
            unsafe { host.device().CreateDescriptorHeap(&raw const description) }.unwrap();
        let slot = unsafe { slots.GetCPUDescriptorHandleForHeapStart() }.ptr;
        let blocker: ID3D12Fence =
            unsafe { host.device().CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
        crate::list::send::wait_sent();
        unsafe { host.queue().Wait(&blocker, 1) }.unwrap();
        let unblock = Unblock(blocker.clone());
        let (told, heard) = std::sync::mpsc::channel::<()>();
        let watchdog = std::thread::spawn(move || {
            if heard.recv_timeout(Duration::from_secs(5)).is_err() {
                let _ = unsafe { blocker.Signal(1) };
            }
        });
        let mut list = HostList::fresh(host).unwrap();
        list.declare_written(&outer, base + offset, inner_length);
        let upload = written_by_card(&list, &card.card, offset + place, 0x3C);
        submit_alone(host, list);
        let started = Instant::now();
        let mut list = HostList::fresh(host).unwrap();
        let filled = list.fill_for_slot(host, (base + offset + place, 256), (slot, 256, 256));
        submit_alone(host, list);
        let took = started.elapsed();
        let flying = !flights::idle();
        let made = card_steps::last();
        let _ = told.send(());
        let _ = watchdog.join();
        drop(unblock);
        flights::drain();
        card_steps::force(None);
        flights::force(false);
        assert!(filled.is_some(), "no scratch for the fill");
        assert!(
            took < Duration::from_secs(2),
            "the fill's submission waited {took:?} for the flight"
        );
        assert!(flying, "the flight had landed before the fill's submission");
        let (between, pointed) = made.expect("the fill was not done on the card");
        assert_eq!(pointed.len(), 1);
        let read = read_back(host, &between.resource, pointed[0].1, 256);
        assert_eq!(read[..16], [0x3C; 16]);
        assert!(read[16..].iter().all(|&byte| byte == 0x5A), "{read:?}");
        drop((upload, slots));
    }
    drop((outer, inner));
    unregister(base + offset, inner_object);
    unregister(base, outer_object);
    let _ = unsafe { ravana_sys::vm::free(memory, 0, 0x8000) };
}

/// On the card, a fill over two neighbouring buffer objects that flights
/// behind a fence write, each through its own copy, with title memory
/// before them, is done on the card piece by piece: each object's bytes
/// out of its copy and the title's out of a copy holding them, laid side
/// by side where the fill's slot points; its submission does not wait.
/// Should it wait, a watchdog signals the fence after five seconds.
#[test]
fn steps_take_fills_piece_by_piece() {
    use crate::list::host::HostList;
    use crate::list::{card_steps, flights};
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_DESCRIPTOR_HEAP_DESC, D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, D3D12_FENCE_FLAG_NONE,
        ID3D12DescriptorHeap, ID3D12Fence,
    };
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let size = 256 << 10;
    let Some(memory) = title_block(0x1E_0000_0000, size) else {
        return;
    };
    let base = u64::try_from(memory).unwrap();
    let (first, second, small) = (base + 0x1_0100, base + 0x1_0200, 0x100_u64);
    let (first_object, second_object) = (0x5150_00B0_usize, 0x5150_00B1_usize);
    register(first, small, first_object);
    register(second, small, second_object);
    let one = crate::memory::table::find(host, first, small).unwrap();
    let two = crate::memory::table::find(host, second, small).unwrap();
    assert_ne!(one.serial(), two.serial());
    if let (Some(one_card), Some(two_card)) = (one.card(), two.card()) {
        flights::force_stage(2);
        card_steps::force(Some(2));
        one.refresh(first, small);
        two.refresh(second, small);
        let description = D3D12_DESCRIPTOR_HEAP_DESC {
            Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
            NumDescriptors: 1,
            ..Default::default()
        };
        let slots: ID3D12DescriptorHeap =
            unsafe { host.device().CreateDescriptorHeap(&raw const description) }.unwrap();
        let slot = unsafe { slots.GetCPUDescriptorHandleForHeapStart() }.ptr;
        let blocker: ID3D12Fence =
            unsafe { host.device().CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
        crate::list::send::wait_sent();
        unsafe { host.queue().Wait(&blocker, 1) }.unwrap();
        let unblock = Unblock(blocker.clone());
        let (told, heard) = std::sync::mpsc::channel::<()>();
        let watchdog = std::thread::spawn(move || {
            if heard.recv_timeout(Duration::from_secs(5)).is_err() {
                let _ = unsafe { blocker.Signal(1) };
            }
        });
        let mut list = HostList::fresh(host).unwrap();
        list.declare_written(&one, first, small);
        list.declare_written(&two, second, small);
        let uploads = (
            written_by_card(&list, &one_card.card, 0, 0x3C),
            written_by_card(&list, &two_card.card, 0, 0x4D),
        );
        submit_alone(host, list);
        let started = Instant::now();
        let mut list = HostList::fresh(host).unwrap();
        let filled = list.fill_for_slot(host, (base + 0x1_0000, 0x300), (slot, 0x300, 0x300));
        submit_alone(host, list);
        let took = started.elapsed();
        let flying = !flights::idle();
        let made = card_steps::last();
        let _ = told.send(());
        let _ = watchdog.join();
        drop(unblock);
        flights::drain();
        card_steps::force(None);
        flights::force(false);
        assert!(filled.is_some(), "no scratch for the fill");
        assert!(
            took < Duration::from_secs(2),
            "the fill's submission waited {took:?} for the flights"
        );
        assert!(
            flying,
            "the flights had landed before the fill's submission"
        );
        let (between, pointed) = made.expect("the fill was not done on the card");
        assert_eq!(pointed.len(), 1);
        let mut expected = vec![0x5A_u8; 0x300];
        expected[0x100..0x110].fill(0x3C);
        expected[0x200..0x210].fill(0x4D);
        assert_eq!(
            read_back(host, &between.resource, pointed[0].1, 0x300),
            expected
        );
        drop((uploads, slots));
    }
    drop((one, two));
    unregister(second, second_object);
    unregister(first, first_object);
    let _ = unsafe { ravana_sys::vm::free(memory, 0, 0x8000) };
}

/// `size` bytes of write-watched memory of the game's at `lowest` or
/// above, every byte 0x5A; none when it cannot be had.
fn title_block(lowest: usize, size: usize) -> Option<usize> {
    let placement = ravana_sys::vm::Placement {
        lowest,
        highest: (1 << 37) - 1,
        alignment: 64 << 10,
        top_down: false,
    };
    let memory = ravana_sys::vm::allocate(None, size, 0x20_3000, 0x04, placement).ok()?;
    assert!(ravana_sys::safe::write(memory, &vec![0x5A; size]));
    Some(memory)
}

/// On the card, with flights at stage 2 for this thread, buffers taken as
/// the card's and fills over takes left to the submission, as
/// `RAVANA_FILLS_OVER_TAKES` copies them at their bind instead: a fill of a
/// table slot over a take, after a list wrote into the take's copy what its
/// title memory never holds, is done on the card from that copy though no
/// flight writes it, so the slot reads the card's bytes where they were
/// written and the take's first bytes beside them, not the title memory's.
#[test]
fn fills_over_takes_read_their_copies() {
    use crate::list::host::HostList;
    use crate::list::{card_steps, flights};
    use crate::memory::finals::Buffer as Made;
    use crate::memory::uploaded::{Creating, create_ended, created, creating, registering};
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let size = 64 << 10;
    let placement = ravana_sys::vm::Placement {
        lowest: 0x1E_E000_0000,
        highest: (1 << 37) - 1,
        alignment: 64 << 10,
        top_down: false,
    };
    let Ok(memory) = ravana_sys::vm::allocate(None, size, 0x3000, 0x04, placement) else {
        return;
    };
    ravana_watch::notices::reserved(memory, size, (0x283, 0x2404));
    assert!(ravana_sys::safe::write(memory, &vec![0x51; size]));
    crate::memory::taken::TESTED.set(true);
    creating(Creating {
        bind: 0x80,
        flags: 0,
        allocates: true,
        initial_data: true,
        ring: false,
        object_ring: false,
        taken_ring: false,
    });
    let at = u64::try_from(memory).unwrap();
    registering(at, 0x1_0000);
    let took = created(Made {
        flags: 4,
        memory,
        length: 0x1_0000,
    });
    create_ended();
    let copy = crate::memory::taken::copy_for(host, at, 0x2000);
    if let (true, Some(copy)) = (took, copy) {
        crate::memory::uploaded::send(host);
        let list = HostList::fresh(host).unwrap();
        let upload = written_by_card(&list, copy.shader_buffer(), 0x100, 0x3C);
        submit_alone(host, list);
        flights::drain();
        flights::force_stage(2);
        card_steps::force(Some(2));
        crate::list::fills_after::takes::force(Some(false));
        let (slots, slot) = one_slot(host);
        let mut list = HostList::fresh(host).unwrap();
        let filled = list.fill_for_slot(host, (at + 0x100, 256), (slot, 256, 256));
        submit_alone(host, list);
        let made = card_steps::last();
        flights::drain();
        crate::list::fills_after::takes::force(None);
        card_steps::force(None);
        flights::force(false);
        drop((upload, slots));
        assert!(filled.is_some(), "no scratch for the fill");
        let (between, pointed) = made.expect("the fill over the take was not done on the card");
        assert_eq!(pointed.len(), 1);
        let read = read_back(host, &between.resource, pointed[0].1, 256);
        assert_eq!(read[..16], [0x3C; 16]);
        assert!(read[16..].iter().all(|&byte| byte == 0x51), "{read:?}");
    }
    crate::memory::taken::released(memory);
    crate::memory::taken::TESTED.set(false);
    let _ = unsafe { ravana_sys::vm::free(memory, 0, 0x8000) };
}

/// On the card, with buffers taken as the card's: a read lock on a take
/// takes it out of the class for good, what a list wrote into its copy
/// coming into its title memory before the lock returns and the bytes
/// beside it staying as they were; the take is gone, its close is no
/// longer the class's, and its copy waits for its slots to be made again.
#[test]
fn read_locks_bring_takes_bytes_back_and_take_them_out() {
    use crate::list::flights;
    use crate::list::host::HostList;
    use crate::memory::finals::{Buffer as Made, Lock};
    use crate::memory::taken;
    use crate::memory::uploaded::{Creating, create_ended, created, creating, registering};
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let size = 64 << 10;
    let placement = ravana_sys::vm::Placement {
        lowest: 0x1E_E000_0000,
        highest: (1 << 37) - 1,
        alignment: 64 << 10,
        top_down: false,
    };
    let Ok(memory) = ravana_sys::vm::allocate(None, size, 0x3000, 0x04, placement) else {
        return;
    };
    ravana_watch::notices::reserved(memory, size, (0x283, 0x2404));
    assert!(ravana_sys::safe::write(memory, &vec![0x51; size]));
    taken::TESTED.set(true);
    creating(Creating {
        bind: 0x80,
        flags: 0,
        allocates: true,
        initial_data: true,
        ring: false,
        object_ring: false,
        taken_ring: false,
    });
    let at = u64::try_from(memory).unwrap();
    registering(at, 0x1_0000);
    let buffer = Made {
        flags: 4,
        memory,
        length: 0x1_0000,
    };
    let took = created(buffer);
    create_ended();
    let copy = taken::copy_for(host, at, 0x2000);
    if let (true, Some(copy)) = (took, copy) {
        crate::memory::uploaded::send(host);
        let list = HostList::fresh(host).unwrap();
        let upload = written_by_card(&list, copy.shader_buffer(), 0x100, 0x3C);
        submit_alone(host, list);
        flights::drain();
        drop(upload);
        let lock = Lock {
            pointer: memory,
            size: 0x1_0000,
            mode: 1,
            buffer: Some(buffer),
        };
        assert!(taken::locked(&lock));
        let mut title = vec![0; 0x120];
        assert!(ravana_sys::safe::read(memory + 0x80, &mut title));
        assert!(title[..0x80].iter().all(|&byte| byte == 0x51), "{title:?}");
        assert_eq!(title[0x80..0x90], [0x3C; 16]);
        assert!(title[0x90..].iter().all(|&byte| byte == 0x51), "{title:?}");
        assert!(taken::copy_holding(at, 0x10).is_none());
        assert!(!taken::unlocking(&lock));
        assert!(
            taken::take_left()
                .iter()
                .any(|left| std::sync::Arc::ptr_eq(left, &copy))
        );
    }
    taken::released(memory);
    taken::TESTED.set(false);
    let _ = unsafe { ravana_sys::vm::free(memory, 0, 0x8000) };
}

/// On the card, with flights at stage 2 for this thread and the alias
/// pool the card's: a fill of a table slot over a buffer in the pool,
/// after a list wrote into its copy what title memory never holds, is done
/// on the card from that copy though no flight writes it, so the slot
/// reads the card's bytes where they were written.
#[test]
fn fills_over_the_owned_pool_read_its_copies() {
    use crate::list::host::HostList;
    use crate::list::{card_steps, flights};
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let size = 256 << 10;
    let placement = ravana_sys::vm::Placement {
        lowest: 0x1E_F000_0000,
        highest: (1 << 37) - 1,
        alignment: 64 << 10,
        top_down: false,
    };
    let Ok(memory) = ravana_sys::vm::allocate(None, size, 0x3000, 0x04, placement) else {
        return;
    };
    ravana_watch::notices::reserved(memory, size, (0x23, 0x2404));
    assert!(ravana_sys::safe::write(memory, &vec![0x47; size]));
    crate::memory::owned::TESTED.set(true);
    let at = u64::try_from(memory).unwrap();
    let object = 0x5150_00B9_usize;
    register(at + 0x1_0000, 0x2_0000, object);
    let copy = crate::memory::table::find(host, at + 0x1_0000, 0x2_0000);
    if let Some(copy) = copy.filter(|copy| copy.is_fed()) {
        let list = HostList::fresh(host).unwrap();
        let mut written = vec![written_by_card(&list, copy.shader_buffer(), 0x100, 0x3C)];
        for line in 1..16 {
            written.push(written_by_card(
                &list,
                copy.shader_buffer(),
                0x100 + line * 16,
                0x47,
            ));
        }
        submit_alone(host, list);
        flights::drain();
        flights::force_stage(2);
        card_steps::force(Some(2));
        let (slots, slot) = one_slot(host);
        let mut list = HostList::fresh(host).unwrap();
        let filled = list.fill_for_slot(host, (at + 0x1_0100, 256), (slot, 256, 256));
        submit_alone(host, list);
        let made = card_steps::last();
        flights::drain();
        card_steps::force(None);
        flights::force(false);
        drop((written, slots));
        assert!(filled.is_some(), "no scratch for the fill");
        let (between, pointed) =
            made.expect("the fill over the owned pool was not done on the card");
        assert_eq!(pointed.len(), 1);
        let read = read_back(host, &between.resource, pointed[0].1, 256);
        assert_eq!(read[..16], [0x3C; 16]);
        assert!(read[16..].iter().all(|&byte| byte == 0x47), "{read:?}");
    }
    unregister(at + 0x1_0000, object);
    crate::memory::owned::TESTED.set(false);
    let _ = unsafe { ravana_sys::vm::free(memory, 0, 0x8000) };
}

/// On the card, with buffers taken as the card's: a window over the page
/// of a take smaller than a page, refreshed by a list after another list
/// wrote into the take's copy, leaves the take's bytes alone and takes
/// them from the take's copy ahead of the list, so the list reads the
/// card's bytes in the window where they were written and the title's
/// around them.
#[test]
fn windows_over_takes_take_their_copies_bytes() {
    use crate::list::host::HostList;
    use crate::memory::finals::Buffer as Made;
    use crate::memory::uploaded::{Creating, create_ended, created, creating, registering};
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let size = 64 << 10;
    let placement = ravana_sys::vm::Placement {
        lowest: 0x1F_2000_0000,
        highest: (1 << 37) - 1,
        alignment: 64 << 10,
        top_down: false,
    };
    let Ok(memory) = ravana_sys::vm::allocate(None, size, 0x3000, 0x04, placement) else {
        return;
    };
    ravana_watch::notices::reserved(memory, size, (0x283, 0x2404));
    assert!(ravana_sys::safe::write(memory, &vec![0x51; size]));
    crate::memory::taken::TESTED.set(true);
    creating(Creating {
        bind: 0x80,
        flags: 0,
        allocates: true,
        initial_data: true,
        ring: false,
        object_ring: false,
        taken_ring: false,
    });
    let at = u64::try_from(memory).unwrap();
    registering(at + 0x1000, 0x2000);
    let took = created(Made {
        flags: 4,
        memory: memory + 0x1000,
        length: 0x2000,
    });
    create_ended();
    let take = crate::memory::taken::copy_for(host, at + 0x1000, 0x2000);
    let window = crate::memory::table::find(host, at, 64 << 10);
    if let (true, Some(take), Some(window)) = (took, take, window.filter(|copy| !copy.is_fed())) {
        crate::memory::uploaded::send(host);
        let list = HostList::fresh(host).unwrap();
        let upload = written_by_card(&list, take.shader_buffer(), 0x100, 0x3C);
        submit_alone(host, list);
        crate::list::flights::drain();
        let back =
            crate::memory::factory::make(host, crate::memory::factory::Kind::ReadBack, 64).unwrap();
        let mut list = HostList::fresh(host).unwrap();
        list.refresh(&window, at, 0x4000);
        let offset = at + 0x10F8 - window.range().0;
        unsafe {
            list.list().CopyBufferRegion(
                &back.resource,
                0,
                &window.shader_buffer().resource,
                offset,
                64,
            );
        }
        submit_alone(host, list);
        crate::list::flights::drain();
        drop(upload);
        let read = std::ptr::with_exposed_provenance::<u8>(back.cpu);
        let read = unsafe { std::slice::from_raw_parts(read, 64) }.to_vec();
        assert_eq!(read[..8], [0x51; 8], "{read:?}");
        assert_eq!(read[8..24], [0x3C; 16], "{read:?}");
        assert!(read[24..].iter().all(|&byte| byte == 0x51), "{read:?}");
    }
    crate::memory::taken::released(memory + 0x1000);
    crate::memory::taken::TESTED.set(false);
    let _ = unsafe { ravana_sys::vm::free(memory, 0, 0x8000) };
}

/// Records into `list` a copy of 16 bytes of `byte` to `at` in `card`, a
/// piece of a shelf's buffer from its start there, as a shader of the list
/// would write them: the upload buffer they come from, held until the list
/// has run.
fn written_by_card(
    list: &crate::list::host::HostList,
    card: &crate::memory::factory::Buffer,
    at: u64,
    byte: u8,
) -> crate::memory::factory::Buffer {
    use crate::memory::factory::{Kind, make};
    let upload = make(crate::host::host().unwrap(), Kind::Upload, 16).unwrap();
    let into = std::ptr::with_exposed_provenance_mut::<u8>(upload.cpu);
    unsafe { into.write_bytes(byte, 16) };
    unsafe {
        list.list()
            .CopyBufferRegion(&card.resource, card.at + at, &upload.resource, 0, 16);
    }
    upload
}

/// Closes `list` and runs it alone as a submission on `host`.
fn submit_alone(host: &crate::host::Host, mut list: crate::list::host::HostList) {
    use crate::list::handoff::{Run, Side};
    assert!(list.close().is_ok());
    Run {
        sides: vec![Side {
            host: list,
            uploads: Vec::new(),
        }],
        order: vec![0],
    }
    .run(host);
}

/// `bytes` bytes of `resource` at `at`, read back from the card on `host`.
fn read_back(
    host: &crate::host::Host,
    resource: &windows::Win32::Graphics::Direct3D12::ID3D12Resource,
    at: u64,
    bytes: u64,
) -> Vec<u8> {
    use crate::memory::factory::{Kind, make};
    let back = make(host, Kind::ReadBack, bytes).unwrap();
    let mut list = crate::list::host::HostList::fresh(host).unwrap();
    unsafe {
        list.list()
            .CopyBufferRegion(&back.resource, 0, resource, at, bytes);
    }
    assert!(list.close().is_ok());
    assert!(host.run_now(&[list.command_list()]).is_ok());
    list.recycle();
    let length = usize::try_from(bytes).unwrap();
    unsafe { std::slice::from_raw_parts(std::ptr::with_exposed_provenance::<u8>(back.cpu), length) }
        .to_vec()
}

/// On the card, spec 03 3.10 with flights on for this thread: two flights
/// writing the same piece of a copy with a card side, held on the card
/// behind a fence and then by the relay until the card has run both, land
/// as one batch: one fetch brings the piece down once, both writes reach
/// title memory and the bytes beside them stay the title's.
#[test]
fn a_batch_of_flights_fetches_once() {
    use crate::list::flights;
    use crate::list::handoff::{Run, Side};
    use crate::list::host::HostList;
    use crate::memory::factory::{Kind, make};
    use windows::Win32::Graphics::Direct3D12::{D3D12_FENCE_FLAG_NONE, ID3D12Fence};
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let length = 2_usize << 20;
    let title = vec![0x5A_u8; length];
    let start = title.as_ptr().expose_provenance() as u64;
    let object = 0x5150_0079_usize;
    register(start, length as u64, object);
    let Some(copy) = crate::memory::table::find(host, start, 64) else {
        panic!("no copy of a buffer object");
    };
    let Some(card) = copy.card() else {
        unregister(start, object);
        return;
    };
    flights::force(true);
    assert_eq!(copy.refresh(start, length as u64), length as u64);
    let offset = 1_u64 << 20;
    let blocker: ID3D12Fence =
        unsafe { host.device().CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
    crate::list::send::wait_sent();
    unsafe { host.queue().Wait(&blocker, 1) }.unwrap();
    let unblock = Unblock(blocker);
    flights::hold_relay(true);
    let mut kept = Vec::new();
    for (place, byte) in [(300_u64, 0x3C_u8), (600, 0x4D)] {
        let mut list = HostList::fresh(host).unwrap();
        list.declare_written(&copy, start + offset, 64 << 10);
        let Some(upload) = make(host, Kind::Upload, 16) else {
            panic!("no upload buffer");
        };
        let at = std::ptr::with_exposed_provenance_mut::<u8>(upload.cpu);
        unsafe { at.write_bytes(byte, 16) };
        unsafe {
            list.list().CopyBufferRegion(
                &card.card.resource,
                offset + place,
                &upload.resource,
                0,
                16,
            );
        }
        assert!(list.close().is_ok());
        Run {
            sides: vec![Side {
                host: list,
                uploads: Vec::new(),
            }],
            order: vec![0],
        }
        .run(host);
        kept.push(upload);
    }
    let fetches = crate::memory::back::fetches();
    drop(unblock);
    let ran = host.run_now(&[]).is_ok();
    flights::hold_relay(false);
    flights::drain();
    flights::force(false);
    assert!(ran);
    assert_eq!(crate::memory::back::fetches(), fetches + 1);
    let place = usize::try_from(offset).unwrap_or(0);
    assert_eq!(title[place + 300..place + 316], [0x3C; 16]);
    assert_eq!(title[place + 600..place + 616], [0x4D; 16]);
    assert_eq!((title[place + 299], title[place + 316]), (0x5A, 0x5A));
    assert_eq!((title[place + 599], title[place + 616]), (0x5A, 0x5A));
    drop(kept);
    unregister(start, object);
}

/// Sends a flight over `copy` from title address `start` with flights on
/// for this thread: its list declares the 64 KiB piece at `offset`
/// written and copies 16 bytes of `byte` to `place` inside it; landed,
/// the landings that brought pieces back for it, by a fetch or from the
/// copies made with its flight.
fn fly_one(
    host: &crate::host::Host,
    copy: &std::sync::Arc<crate::memory::copy::Copy>,
    start: u64,
    (offset, place): (u64, u64),
    byte: u8,
) -> u64 {
    use crate::list::flights;
    use crate::list::handoff::{Run, Side};
    use crate::list::host::HostList;
    use crate::memory::factory::{Kind, make};
    let Some(card) = copy.card() else {
        panic!("no card side");
    };
    let brought = || crate::memory::back::fetches() + crate::memory::back::from_flights();
    let before = brought();
    let mut list = HostList::fresh(host).unwrap();
    list.declare_written(copy, start + offset, 64 << 10);
    let Some(upload) = make(host, Kind::Upload, 16) else {
        panic!("no upload buffer");
    };
    let at = std::ptr::with_exposed_provenance_mut::<u8>(upload.cpu);
    unsafe { at.write_bytes(byte, 16) };
    unsafe {
        list.list()
            .CopyBufferRegion(&card.card.resource, offset + place, &upload.resource, 0, 16);
    }
    assert!(list.close().is_ok());
    Run {
        sides: vec![Side {
            host: list,
            uploads: Vec::new(),
        }],
        order: vec![0],
    }
    .run(host);
    flights::drain();
    drop(upload);
    brought() - before
}

/// On the card, spec 03 3.10's cut of a flagged piece: a list declares 4
/// KiB of a piece written and copies 16 bytes inside that range and 16
/// beside it in the same piece; its landing brings back the bytes inside
/// the declared range, and title memory beside it keeps the title's own,
/// as only the declared part of the piece is fetched and merged; and the
/// card side has nothing to send back up, as it holds what was brought.
#[test]
fn landings_take_only_the_declared_part_of_a_piece() {
    use crate::list::handoff::{Run, Side};
    use crate::list::host::HostList;
    use crate::memory::factory::{Kind, make};
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let length = 2_usize << 20;
    let title = vec![0x5A_u8; length];
    let start = title.as_ptr().expose_provenance() as u64;
    let object = 0x5150_007E_usize;
    register(start, length as u64, object);
    let Some(copy) = crate::memory::table::find(host, start, 64) else {
        panic!("no copy of a buffer object");
    };
    let Some(card) = copy.card() else {
        unregister(start, object);
        return;
    };
    assert_eq!(copy.refresh(start, length as u64), length as u64);
    let offset = 1_u64 << 20;
    let mut list = HostList::fresh(host).unwrap();
    list.declare_written(&copy, start + offset, 4 << 10);
    let Some(upload) = make(host, Kind::Upload, 32) else {
        panic!("no upload buffer");
    };
    let at = std::ptr::with_exposed_provenance_mut::<u8>(upload.cpu);
    unsafe { at.write_bytes(0x3C, 16) };
    unsafe { at.wrapping_add(16).write_bytes(0x4D, 16) };
    for (to, from) in [(offset + 100, 0), (offset + 8192, 16)] {
        unsafe {
            list.list()
                .CopyBufferRegion(&card.card.resource, to, &upload.resource, from, 16);
        }
    }
    assert!(list.close().is_ok());
    Run {
        sides: vec![Side {
            host: list,
            uploads: Vec::new(),
        }],
        order: vec![0],
    }
    .run(host);
    let place = usize::try_from(offset).unwrap_or(0);
    assert_eq!(title[place + 100..place + 116], [0x3C; 16]);
    assert_eq!(title[place + 8192..place + 8208], [0x5A; 16]);
    assert_eq!(card.take(None), Vec::<(u64, u64)>::new());
    drop(upload);
    unregister(start, object);
}

/// On the card, spec 03 3.8's compare modes with flights on for this
/// thread: a flight writing 16 bytes of a piece brings the piece back
/// once, from the copies made with it; a second writing the same bytes
/// again finds the piece as the first's compare stored it and brings
/// nothing back. Without storing, a flight writing other bytes is fetched,
/// and the next one writing them again is fetched too, its compare finding
/// the hash from before both; the title's memory holds the last bytes and
/// the title's own beside them.
#[test]
fn flown_compares_store_their_hashes() {
    use crate::list::flights;
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let length = 2_usize << 20;
    let title = vec![0x5A_u8; length];
    let start = title.as_ptr().expose_provenance() as u64;
    let object = 0x5150_007D_usize;
    register(start, length as u64, object);
    let Some(copy) = crate::memory::table::find(host, start, 64) else {
        panic!("no copy of a buffer object");
    };
    if copy.card().is_none() {
        unregister(start, object);
        return;
    }
    flights::force(true);
    assert_eq!(copy.refresh(start, length as u64), length as u64);
    let piece = (1_u64 << 20, 300_u64);
    crate::memory::back::force_compare_stores(Some(true));
    let stored = [
        fly_one(host, &copy, start, piece, 0x3C),
        fly_one(host, &copy, start, piece, 0x3C),
    ];
    crate::memory::back::force_compare_stores(Some(false));
    let flagged = [
        fly_one(host, &copy, start, piece, 0x4D),
        fly_one(host, &copy, start, piece, 0x4D),
    ];
    crate::memory::back::force_compare_stores(None);
    flights::force(false);
    assert_eq!(
        stored,
        [1, 0],
        "storing: the second flight found its piece unchanged"
    );
    assert_eq!(
        flagged,
        [1, 1],
        "flagging alone: the second flight's piece was fetched again"
    );
    let place = usize::try_from(piece.0 + piece.1).unwrap_or(0);
    assert_eq!(title[place..place + 16], [0x4D; 16]);
    assert_eq!((title[place - 1], title[place + 16]), (0x5A, 0x5A));
    unregister(start, object);
}

/// On the card, spec 03 case 34 with values of our own and flights on for
/// this thread: a queue's signal of a fence while a flight is held on the
/// card behind another fence leaves the fence at its value until the
/// flight has landed, and sets it once the line has.
#[test]
fn signals_behind_flights_wait_for_them() {
    use crate::list::flights;
    use crate::list::handoff::{Run, Side};
    use crate::list::host::HostList;
    use windows::Win32::Graphics::Direct3D12::{D3D12_FENCE_FLAG_NONE, ID3D12Fence};
    use windows::core::Interface;
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    flights::force(true);
    let mut fence = std::ptr::null_mut();
    let id = ID3D12Fence::IID;
    let made =
        unsafe { crate::fence::create(std::ptr::null_mut(), 1, 0, &raw const id, &raw mut fence) };
    assert_eq!(made, crate::object::S_OK);
    let blocker: ID3D12Fence =
        unsafe { host.device().CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
    crate::list::send::wait_sent();
    unsafe { host.queue().Wait(&blocker, 1) }.unwrap();
    let unblock = Unblock(blocker);
    let mut list = HostList::fresh(host).unwrap();
    assert!(list.close().is_ok());
    Run {
        sides: vec![Side {
            host: list,
            uploads: Vec::new(),
        }],
        order: vec![0],
    }
    .run(host);
    unsafe { crate::fence::set(fence, 6) };
    let held = unsafe { crate::fence::value(fence) };
    drop(unblock);
    flights::drain();
    flights::force(false);
    let landed = unsafe { crate::fence::value(fence) };
    let release: unsafe extern "system" fn(*mut std::ffi::c_void) -> u32 =
        unsafe { super::method(fence, 0x10) };
    assert_eq!(unsafe { release(fence) }, 0);
    assert_eq!((held, landed), (1, 6));
}

/// On the card, spec 03 3.7 with flights on for this thread and the most
/// lists in the air set to 2: a submission of three lists, past the most,
/// leaves the line uncrowded once it is sent, as sending waited until the
/// card had run it and the relay took it to land, and it lands with a
/// drain; one of a single list, under it, lands with a drain too.
#[test]
fn flights_past_the_most_lists_wait_for_landings() {
    use crate::list::flights;
    use crate::list::handoff::{Run, Side};
    use crate::list::host::HostList;
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    flights::force(true);
    flights::force_most(2);
    let run = |count: usize| {
        let sides = (0..count)
            .map(|_| {
                let mut list = HostList::fresh(host).unwrap();
                assert!(list.close().is_ok());
                Side {
                    host: list,
                    uploads: Vec::new(),
                }
            })
            .collect();
        Run {
            sides,
            order: (0..count).collect(),
        }
        .run(host);
    };
    flights::drain();
    run(3);
    let crowded_past = flights::crowded();
    flights::drain();
    let landed_past = flights::idle();
    run(1);
    flights::drain();
    let landed_under = flights::idle();
    flights::force_most(0);
    flights::force(false);
    assert!(
        !crowded_past,
        "a submission past the most lists left the line crowded once sent"
    );
    assert!(landed_past && landed_under);
}

/// On the card, spec 01 case 19 with values of our own: a range stays
/// pending until every submission that declared it is done with it. Range
/// a declared three times by submission 3 and b by 3, then a by 4: done
/// with a and b frees b alone; a declared by 5, done frees nothing, done
/// again frees a. A range declared whole by submission 6 and a range
/// inside it by 7: done with the whole range leaves the inner one pending,
/// its own writer not done yet. A refresh meanwhile leaves the pending
/// range alone and brings up only the gaps beside it.
#[test]
fn ranges_stay_pending_while_declared() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let title = vec![4_u8; 64 << 10];
    let start = title.as_ptr().expose_provenance() as u64;
    let object = 0x5150_0046_usize;
    register(start, 64 << 10, object);
    let copy = crate::memory::table::find(host, start, 64 << 10).unwrap();
    let (a, b) = ((1_000, 1_500), (3_000, 4_000));
    for _ in 0..3 {
        copy.declare(a, 3);
    }
    copy.declare(b, 3);
    copy.declare(a, 4);
    assert_eq!(copy.refresh(start, 8_000), 6_500);
    copy.done(&[a, b]);
    assert_eq!(copy.pending(), [a]);
    copy.declare(a, 5);
    copy.done(&[a]);
    assert_eq!(copy.pending(), [a]);
    copy.done(&[a]);
    assert_eq!(copy.pending(), [] as [(u64, u64); 0]);
    let (whole, inside) = ((0, 8_000), (2_000, 2_500));
    copy.declare(whole, 6);
    copy.declare(inside, 7);
    copy.done(&[whole]);
    assert_eq!(copy.pending(), [inside]);
    copy.done(&[inside]);
    assert_eq!(copy.pending(), [] as [(u64, u64); 0]);
    assert_eq!(copy.refresh(start, 8_000), 8_000);
    drop(copy);
    unregister(start, object);
    drop(title);
}

/// What a submission [`writing_run`] makes holds until it has landed: the
/// exact copy it writes, its upload buffer and the bytes it writes.
struct Writing {
    /// The exact copy.
    _exact: std::sync::Arc<crate::memory::copy::Copy>,
    /// The upload buffer the bytes come from.
    _upload: crate::memory::factory::Buffer,
    /// The bytes.
    values: Vec<u8>,
}

/// A submission on `host` of one list writing 64 bytes made from `seed` at
/// `address` of title memory, through the exact copy an unordered view
/// placed in slot `slot` of `heap` shows there, with what it holds.
fn writing_run(
    host: &crate::host::Host,
    heap: &crate::descriptor::heap::DescriptorHeap,
    slot: u32,
    address: u64,
    seed: u8,
) -> (crate::list::handoff::Run, Writing) {
    use crate::descriptor::pc::{buffer_source, readable};
    use crate::descriptor::write::placed_unordered;
    use crate::list::handoff::{Run, Side};
    use crate::list::host::HostList;
    use crate::memory::factory::{self, Kind};
    let words: [u32; 10] = [2, 1, 0, 0, 4, 0, 0, 0, 0, 0];
    let mut resource = [0_u32; 14];
    resource[0] = 1;
    resource[4] = 64;
    let mut view = [0_u32; 16];
    view[..10].copy_from_slice(&words);
    view[10] = u32::try_from(address & 0xFFFF_FFFF).unwrap();
    view[11] = u32::try_from(address >> 32).unwrap();
    let at = heap.handle(slot).unwrap();
    unsafe {
        placed_unordered(
            std::ptr::null_mut(),
            &raw const resource,
            &raw const view,
            at,
        );
    }
    let mut list = HostList::fresh(host).unwrap();
    readable(host, &mut list, heap, slot, true);
    let (exact, _) = buffer_source(host, address, 64, &words, true).unwrap();
    let upload = factory::make(host, Kind::Upload, 256).unwrap();
    let values: Vec<u8> = (0..64_u8)
        .map(|at| at.wrapping_mul(5).wrapping_add(seed))
        .collect();
    let into = std::ptr::with_exposed_provenance_mut::<u8>(upload.cpu);
    unsafe { into.copy_from_nonoverlapping(values.as_ptr(), 64) };
    unsafe {
        list.list()
            .CopyBufferRegion(&exact.buffer().resource, 0, &upload.resource, 0, 64);
    }
    assert!(list.close().is_ok());
    let run = Run {
        sides: vec![Side {
            host: list,
            uploads: Vec::new(),
        }],
        order: vec![0],
    };
    let writing = Writing {
        _exact: exact,
        _upload: upload,
        values,
    };
    (run, writing)
}

/// On the card, spec 03's joined parts with flights on for this thread:
/// two submissions writing the same 64 bytes of title memory through one
/// exact copy, the second joined behind the first and beginning second in
/// the order, run as one in two calls; once landed the title holds the
/// second's bytes, as its writes ran after the first's.
#[test]
fn joined_parts_run_in_their_order() {
    use crate::descriptor::heap::DescriptorHeap;
    use crate::list::flights;
    use crate::object::Object;
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    flights::force(true);
    let mut memory = vec![0x33_u8; 64 << 10];
    let base = u64::try_from(memory.as_mut_ptr().expose_provenance()).unwrap();
    let object = 0x5150_0081_usize;
    register(base, 64 << 10, object);
    let views = super::levels::view_heap(4);
    let state = unsafe { Object::<DescriptorHeap>::state(views) };
    let (mut first, written_first) = writing_run(host, state, 0, base + 24, 7);
    let (second, written_second) = writing_run(host, state, 0, base + 24, 11);
    let begins = first.join(second);
    first.run_parts(host, &[begins]);
    flights::drain();
    flights::force(false);
    assert_eq!(begins, 1);
    assert_ne!(written_first.values, written_second.values);
    assert_eq!(&memory[24..88], &written_second.values[..]);
    assert_eq!((memory[23], memory[88]), (0x33, 0x33));
    drop((written_first, written_second));
    unregister(base, object);
    super::levels::release(views);
    drop(memory);
}

/// On the card, spec 03's joined parts with values of our own: a
/// submission joins the one before it unless what it reads at submission
/// is declared written by that one's shaders or written by a value behind
/// its lists, or it does a title copy on the processor; a wait between
/// them is met behind the first by the last value its lists write over
/// its place, never where its shaders write, and elsewhere as memory
/// holds.
#[test]
fn what_joins_the_submission_before() {
    use crate::list::handoff::{Run, Side};
    use crate::list::host::{Deferred, HostList};
    use crate::list::wait::ValueWait;
    use crate::queue::values::Written;
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let title = vec![0_u8; 64 << 10];
    let start = title.as_ptr().expose_provenance() as u64;
    let object = 0x5150_0082_usize;
    register(start, 64 << 10, object);
    let copy = crate::memory::table::find(host, start, 64 << 10).unwrap();
    let alone = |list: HostList| Run {
        sides: vec![Side {
            host: list,
            uploads: Vec::new(),
        }],
        order: vec![0],
    };
    let mut ahead = HostList::fresh(host).unwrap();
    ahead.declare_written(&copy, start + 0x1000, 0x100);
    ahead.defer(Deferred {
        address: usize::try_from(start + 0x2000).unwrap(),
        bytes: 8,
        written: Written::Plain(5),
    });
    assert!(ahead.close().is_ok());
    let ahead = alone(ahead);
    let reading = |from: u64| {
        let mut list = HostList::fresh(host).unwrap();
        assert!(list.fill(host, from, 64).is_some());
        assert!(list.close().is_ok());
        alone(list)
    };
    let mut copying = HostList::fresh(host).unwrap();
    copying.defer_copy(start + 0x5000, start + 0x6000, 64);
    assert!(copying.close().is_ok());
    let nexts = [
        reading(start + 0x1040),
        reading(start + 0x2000),
        reading(start + 0x4000),
        alone(copying),
    ];
    let joins = nexts.map(|next| ahead.joins(&next));
    let equal = |address: u64, reference: u64| ValueWait {
        address,
        compare: 3,
        reference,
        wide: true,
    };
    let waits = [
        equal(start + 0x2000, 5),
        equal(start + 0x2000, 6),
        equal(start + 0x1000, 0),
        equal(start + 0x3000, 0),
    ];
    let met = waits.map(|wait| ahead.meets_behind(&wait));
    drop((ahead, copy));
    unregister(start, object);
    drop(title);
    assert_eq!(joins, [false, false, true, false]);
    assert_eq!(met, [true, false, false, true]);
}

/// On the card, spec 03 3.11 with flights on for this thread: two
/// submissions writing the same 64 bytes of title memory, each prepared on
/// this thread and sent apart by the sender in the order published; once
/// landed the title holds the second's bytes, and the sender signalled
/// both.
#[test]
fn submissions_sent_apart_keep_their_order() {
    use crate::descriptor::heap::DescriptorHeap;
    use crate::list::{flights, send};
    use crate::object::Object;
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    flights::force(true);
    if !send::on(host) {
        flights::force(false);
        return;
    }
    let mut memory = vec![0x33_u8; 64 << 10];
    let base = u64::try_from(memory.as_mut_ptr().expose_provenance()).unwrap();
    let object = 0x5150_0083_usize;
    register(base, 64 << 10, object);
    let views = super::levels::view_heap(4);
    let state = unsafe { Object::<DescriptorHeap>::state(views) };
    let before = send::sent();
    let (first, written_first) = writing_run(host, state, 0, base + 24, 3);
    let (second, written_second) = writing_run(host, state, 0, base + 24, 9);
    first.run(host);
    second.run(host);
    flights::drain();
    flights::force(false);
    let sent = send::sent() - before;
    assert!(sent >= 2, "the sender signalled {sent} submissions");
    assert_ne!(written_first.values, written_second.values);
    assert_eq!(&memory[24..88], &written_second.values[..]);
    assert_eq!((memory[23], memory[88]), (0x33, 0x33));
    drop((written_first, written_second));
    unregister(base, object);
    super::levels::release(views);
    drop(memory);
}

/// Memory with no view at its address yet whose page mapping waits, its pool
/// page there, is there ahead and reads as the pool page; once the mapping
/// is no longer waiting it is neither.
#[test]
fn pages_read_through_their_waiting_mappings() {
    use crate::memory::copy::{read_gap_ahead, whole_there_ahead};
    use crate::queue::pages::{made_for_test, pending_for_test, pending_source};
    use windows::Win32::System::Memory::{
        MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_NOACCESS, PAGE_READWRITE, VirtualAlloc,
        VirtualFree,
    };
    ravana_sys::safe::install();
    let page = 64_usize << 10;
    let shown = unsafe { VirtualAlloc(None, page, MEM_RESERVE, PAGE_NOACCESS) };
    let pool = unsafe { VirtualAlloc(None, page, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) };
    assert!(!shown.is_null() && !pool.is_null());
    unsafe { pool.cast::<u8>().write_bytes(0x5A, page) };
    let (at, from) = (shown.expose_provenance(), pool.expose_provenance());
    assert!(!whole_there_ahead(at, page));
    let number = pending_for_test(&[(at as u64, from as u64, page as u64)]);
    assert_eq!(pending_source(at as u64 + 5), Some(from as u64 + 5));
    assert!(whole_there_ahead(at, page));
    let mut read = vec![0_u8; page];
    assert_eq!(read_gap_ahead(at, &mut read), None);
    assert!(read.iter().all(|&byte| byte == 0x5A));
    made_for_test(number);
    assert_eq!(pending_source(at as u64), None);
    assert!(!whole_there_ahead(at, page));
    unsafe { VirtualFree(shown, 0, MEM_RELEASE) }.unwrap();
    unsafe { VirtualFree(pool, 0, MEM_RELEASE) }.unwrap();
}

/// Records into `list` a copy of `bytes` bytes of `copy`'s card buffer at
/// title address `at` into a read-back buffer of their own, held until the
/// list has run.
fn copied_out(
    host: &crate::host::Host,
    list: &crate::list::host::HostList,
    copy: &crate::memory::copy::Copy,
    (at, bytes): (u64, u64),
) -> crate::memory::factory::Buffer {
    use crate::memory::factory::{Kind, make};
    let back = make(host, Kind::ReadBack, bytes).unwrap();
    unsafe {
        list.list().CopyBufferRegion(
            &back.resource,
            0,
            &copy.shader_buffer().resource,
            copy.shader_buffer().at + at - copy.range().0,
            bytes,
        );
    }
    back
}

/// The bytes of read-back buffer `back`, `bytes` of them.
fn read_out(back: &crate::memory::factory::Buffer, bytes: usize) -> Vec<u8> {
    let read = std::ptr::with_exposed_provenance::<u8>(back.cpu);
    unsafe { std::slice::from_raw_parts(read, bytes) }.to_vec()
}

/// On the card, a streamed chunk final from its placement: a list reading
/// it through its window reads the chunk's bytes; the game's bytes written
/// over it afterwards and told as a fill of a vertex copy are taken again,
/// so the next list reading it reads them, not the bytes the window took
/// at the placement.
#[test]
fn streamed_chunks_filled_after_their_placement_are_taken_again() {
    use crate::list::host::HostList;
    use crate::memory::streamed::{filled, placed, released};
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let memory = title_block(0x1F_B000_0000, 0x1_0000).expect("the tests' memory could not be had");
    let start = u64::try_from(memory).unwrap();
    placed(&[(memory, 0x8000)]);
    let window = crate::memory::table::find(host, start, 0x1_0000);
    if let Some(window) = window.filter(|copy| !copy.is_fed()) {
        let read = || {
            let mut list = HostList::fresh(host).unwrap();
            list.refresh(&window, start, 0x8000);
            let back = copied_out(host, &list, &window, (start + 0x100, 0x40));
            submit_alone(host, list);
            crate::list::flights::drain();
            read_out(&back, 0x40)
        };
        assert_eq!(read(), [0x5A; 0x40]);
        assert!(ravana_sys::safe::write(memory + 0x100, &[0x66; 0x40]));
        filled(memory + 0x100, 0x40);
        assert_eq!(read(), [0x66; 0x40]);
    }
    released(memory, 0x8000);
    let _ = unsafe { ravana_sys::vm::free(memory, 0, 0x8000) };
}

/// Fresh runs on a page a refresh holds only part of, which the notes
/// cannot mark taken, are counted at the range's first and last page alone,
/// and only where the page's part in the copy lies outside the range: a
/// range inside one page counts its fresh run, a range of whole pages none,
/// and runs the copy held before none.
#[test]
fn fresh_runs_on_partly_held_pages_are_counted() {
    use crate::memory::copy::{PAGE, Run, fresh_on_partial_pages};
    let start = 0x40_0000_u64;
    let bounds = (start, start + 4 * PAGE);
    let run = |from: u64, to: u64, known: bool| Run { from, to, known };
    let inside = (start + 0x100, start + 0x900);
    assert_eq!(
        fresh_on_partial_pages(&[run(inside.0, inside.1, false)], bounds, inside),
        0x800
    );
    let whole = (start, start + 2 * PAGE);
    assert_eq!(
        fresh_on_partial_pages(&[run(whole.0, whole.1, false)], bounds, whole),
        0
    );
    let across = (start + PAGE - 0x100, start + 2 * PAGE + 0x200);
    let runs = [
        run(across.0, start + PAGE, false),
        run(start + PAGE, start + 2 * PAGE, false),
        run(start + 2 * PAGE, across.1, true),
    ];
    assert_eq!(fresh_on_partial_pages(&runs, bounds, across), 0x100);
}

/// Spec 01 3.9's stale planning with the parts of pages taken in part
/// noted, with values of its own: a range inside one page is fresh the
/// first time and then not stale while nothing is written there; a write
/// to the page after it makes the range stale and known, from the oldest
/// stamp of the parts it reaches; a range reaching a part never taken is
/// fresh; and a range holding the page whole notes it whole, its parts
/// forgotten.
#[test]
fn stale_runs_note_the_parts_of_pages_taken_in_part() {
    let start = 0x30_0000_u64;
    let page = start / PAGE_BYTES;
    let mut notes = Notes {
        taken: vec![0; 2],
        note_parts: true,
        ..Notes::default()
    };
    let bounds = (start, start + 2 * PAGE_BYTES);
    let run = |from: u64, to: u64, known: bool| Run { from, to, known };
    let inside = (start + 0x1000, start + 0x3000);
    assert_eq!(
        notes.stale(bounds, inside, &[], 4, false),
        [run(inside.0, inside.1, false)]
    );
    assert_eq!(notes.taken, [0, 0]);
    assert_eq!(notes.stale(bounds, inside, &[], 5, false), []);
    assert_eq!(
        notes.stale(bounds, inside, &[(page, 6)], 7, false),
        [run(inside.0, inside.1, true)]
    );
    assert_eq!(notes.again, [(page, 4)]);
    let reaching = (start + 0x2000, start + 0x5000);
    assert_eq!(
        notes.stale(bounds, reaching, &[], 8, false),
        [run(reaching.0, reaching.1, false)]
    );
    let whole = (start, start + PAGE_BYTES);
    assert_eq!(
        notes.stale(bounds, whole, &[], 9, false),
        [run(whole.0, whole.1, false)]
    );
    assert_eq!(notes.taken, [9, 0]);
    assert!(notes.parts.is_empty());
}

/// On the card, with the parts of pages taken in part noted: a window over
/// write-watched memory takes a range inside one page, then two others, so
/// no whole-range note holds the first; that range again takes nothing,
/// as nothing was written there. The game's write into one of its parts
/// has that part alone taken; a write into another part of the page,
/// which the range does not reach, has nothing taken for it, and a range
/// reaching that part takes it; a list reading both reads the game's new
/// bytes.
#[test]
fn copies_noting_parts_skip_only_what_was_not_written() {
    use crate::list::host::HostList;
    use crate::memory::copy::NOTE_PARTS_TESTED;
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let memory = title_block(0x1F_9000_0000, 0x1_0000).expect("the tests' memory could not be had");
    let at = u64::try_from(memory).unwrap();
    NOTE_PARTS_TESTED.store(true, std::sync::atomic::Ordering::Relaxed);
    let window = crate::memory::table::find(host, at, 0x1_0000);
    NOTE_PARTS_TESTED.store(false, std::sync::atomic::Ordering::Relaxed);
    if let Some(window) = window.filter(|copy| !copy.is_fed()) {
        assert_eq!(window.refresh(at + 0x1000, 0x2000), 0x2000);
        assert_eq!(window.refresh(at + 0x9000, 0x3000), 0x3000);
        assert_eq!(window.refresh(at + 0x5000, 0x1000), 0x1000);
        assert_eq!(window.refresh(at + 0x1000, 0x2000), 0);
        assert!(ravana_sys::safe::write(memory + 0x1800, &[0x77; 0x10]));
        assert_eq!(window.refresh(at + 0x1000, 0x2000), 0x1000);
        assert!(ravana_sys::safe::write(memory + 0xE000, &[0x88; 0x10]));
        assert_eq!(window.refresh(at + 0x1000, 0x2000), 0);
        assert_eq!(window.refresh(at + 0xE000, 0x10), 0x10);
        let mut list = HostList::fresh(host).unwrap();
        list.refresh(&window, at + 0x1000, 0x2000);
        list.refresh(&window, at + 0xE000, 0x10);
        let first = copied_out(host, &list, &window, (at + 0x1800, 0x10));
        let second = copied_out(host, &list, &window, (at + 0xE000, 0x10));
        submit_alone(host, list);
        crate::list::flights::drain();
        assert_eq!(read_out(&first, 0x10), [0x77; 0x10]);
        assert_eq!(read_out(&second, 0x10), [0x88; 0x10]);
    }
    let _ = unsafe { ravana_sys::vm::free(memory, 0, 0x8000) };
}

/// The one budget for copies that have their variant in the PC's memory
/// the card reads: with the card's budget known, such a copy may go on
/// the card while its use, with what was taken since the last reading,
/// stays at or under four fifths of the budget; the target, a sixteenth
/// under the budget, bounds what asks against it, taken or only looked
/// at; and with no budget known everything may.
#[test]
fn copies_go_on_the_card_under_four_fifths_of_its_budget() {
    use crate::resource::room::{
        keep, may_place, read, stays_under_target, take_under_target, target,
    };
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let gib = 1_u64 << 30;
    read((5 * gib, 7 * gib), (0, 0), false);
    keep(8 * gib, 0, 0, 0);
    assert_eq!(target(), 8 * gib - gib / 2);
    assert!(may_place(gib));
    assert!(!may_place(gib / 2));
    assert!(stays_under_target(gib));
    assert!(!stays_under_target(2 * gib));
    assert!(take_under_target(gib));
    assert!(!take_under_target(gib));
    read((5 * gib, 7 * gib), (0, 0), false);
    assert!(may_place(16 * gib));
    read((0, 0), (0, 0), false);
}

/// On the card, the card past four fifths of its budget: a buffer that has
/// its variant in the PC's memory the card reads is made there, mapped for
/// the processor; with room it is made in the card's own memory.
#[test]
fn placeable_buffers_follow_the_card_room() {
    use crate::memory::factory::placeable;
    use crate::resource::room::{keep, read};
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let gib = 1_u64 << 30;
    read((7 * gib, 0), (0, 0), false);
    keep(8 * gib, 0, 0, 0);
    let past = placeable(host, 64 << 10);
    read((gib, 0), (0, 0), false);
    keep(8 * gib, 0, 0, 0);
    let under = placeable(host, 64 << 10);
    read((0, 0), (0, 0), false);
    let (past, on_card) = past.expect("no buffer past four fifths");
    assert!(!on_card && past.cpu != 0);
    let (under, on_card) = under.expect("no buffer under four fifths");
    assert!(on_card && under.cpu == 0);
}

/// A move over a range is kept against its regions: an answer for memory
/// there found before it no longer stands by its regions, while one for
/// memory in a region far off still does, unless a move over a region
/// hashed to the same place came between, which the retries ride out; a
/// move everywhere, or over more regions than are kept apart, reaches
/// every answer.
#[test]
fn answers_move_by_region() {
    use crate::memory::table::{answers, answers_moved, answers_moved_over, answers_over};
    let (near, far) = (0x7E57_0000_0000_u64, 0x7E57_4000_0000_u64);
    let mut stood = false;
    for _ in 0..64 {
        let at = answers();
        answers_moved_over(near + 0x100, 0x40);
        if answers_over(far, 0x1000) <= at {
            stood = true;
            assert!(answers_over(near, 0x1000) > at);
            break;
        }
    }
    assert!(stood, "a move over one region reached a far one every time");
    let at = answers();
    answers_moved_over(near + 0xFFF0, 0x20);
    assert!(answers_over(near, 0x1_0000) > at);
    assert!(answers_over(near + 0x1_0000, 0x10) > at);
    let at = answers();
    answers_moved_over(near, 1 << 40);
    assert!(answers_over(far, 0x10) > at);
    let at = answers();
    answers_moved();
    assert!(answers_over(far + 0x1234_5678, 0x10) > at);
    let now = answers();
    assert!(answers_over(0, u64::MAX) >= now);
}

/// A change of the card's budget brings the room's sweep forward, but to
/// no sooner than half a second after the last: changes told 7.4 times a
/// second for ten seconds sweep twice a second, where sweeping at once on
/// each, as before, swept at every one; with no change the sweep comes a
/// second after the last; and the card's memory is itemized the first time
/// and then a second after the last.
#[test]
fn budget_changes_bring_the_sweep_forward_at_most_twice_a_second() {
    use crate::resource::room::{due_at, itemized_due, soonest_ms};
    let sweeps = |soonest: u64| {
        let (mut last, mut brought, mut count) = (0_u64, false, 0_u32);
        for now in 1..=10_000_u64 {
            brought |= now % 135 == 0;
            if due_at(now, last, brought, soonest) {
                (last, brought) = (now, false);
                count += 1;
            }
        }
        count
    };
    assert_eq!(soonest_ms(None), 500);
    assert_eq!(soonest_ms(Some(0)), 0);
    assert_eq!(soonest_ms(Some(-5)), 0);
    assert_eq!(soonest_ms(Some(250)), 250);
    assert_eq!(sweeps(500), 20);
    assert_eq!(sweeps(0), 74);
    assert!(!due_at(1_999, 1_000, false, 500));
    assert!(due_at(2_000, 1_000, false, 500));
    assert!(itemized_due(700, 0));
    assert!(!itemized_due(1_699, 700));
    assert!(itemized_due(1_700, 700));
}

/// The sweep's parts are told a frame each by name, the part that took
/// most found, none with no time.
#[test]
fn the_sweep_tells_its_parts() {
    use crate::resource::room::Swept;
    let swept = Swept {
        parts: [400, 0, 2_600, 0, 600, 0, 0, 1_000],
        sweeps: 2,
        early: 1,
    };
    assert_eq!(swept.top(), Some(2));
    assert_eq!(
        swept.told(2),
        "figures 0.2, blocks 0.0, copies 1.3, registry 0.0, windows 0.3, pools 0.0, heaps 0.0, lines 0.5"
    );
    assert_eq!(Swept::default().top(), None);
}
