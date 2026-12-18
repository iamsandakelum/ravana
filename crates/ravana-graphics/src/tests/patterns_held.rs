//! Placed views' patterns numbered from the patterns a thread holds
//! (`RAVANA_PATTERNS_HELD`), placed by either hash
//! (`RAVANA_PATTERNS_HASH_WIDE`): the words are those the view table gives,
//! for patterns held, new and pushed out of their place by others, and a
//! bench of what writing placed views costs the threads that write them.

use std::sync::atomic::{AtomicUsize, Ordering};

use crate::descriptor::record::{self, Named};
use crate::descriptor::table::{HELD_TESTED, WIDE_TESTED, decode, encode};
use crate::descriptor::view::TitleView;

/// A placed view of texture `shape` at `address`: `shape` sets the
/// resource's width, height and levels and the view's format and first
/// level; `noise` fills words that making views alike clears.
fn placed(shape: u32, address: u64, noise: u32, unordered: bool) -> TitleView {
    let mut resource = [0_u32; 14];
    resource[0] = 3;
    resource[1] = noise;
    resource[2] = 64 + 16 * (shape % 97);
    resource[3] = 32 + 8 * (shape / 97);
    resource[4] = 1;
    resource[5] = 1 + shape % 5;
    resource[6] = 28;
    resource[13] = noise.rotate_left(7);
    let mut view = [0_u32; 16];
    view[0] = 28 + shape % 3;
    view[1] = 4;
    view[2] = 0x1688;
    view[4] = shape % 4;
    view[5] = 1;
    view[8] = noise;
    view[10] = u32::try_from(address & 0xFFFF_FFFF).unwrap_or(0);
    view[11] = u32::try_from(address >> 32).unwrap_or(0);
    view[12] = 3;
    TitleView::Placed {
        unordered,
        resource,
        view,
    }
}

/// The next of a run of draws from `seed`.
fn draw(seed: &mut u64) -> u32 {
    *seed = seed
        .wrapping_mul(6_364_136_223_846_793_005)
        .wrapping_add(1_442_695_040_888_963_407);
    u32::try_from(*seed >> 33).unwrap_or(0)
}

/// 3,000 shapes, far more than a thread holds, written in random order at
/// random addresses three times over, read and unordered, give the same
/// words with the patterns held and not, placed by either hash, on fresh
/// threads and on this one, each named whole at its address by a pattern
/// that decodes to the view made alike, and one pattern a shape and kind.
#[test]
fn held_patterns_give_the_table_s_words() {
    let mut seed = 0x9A77_E125_u64;
    let views: Vec<TitleView> = (0..9_000_u32)
        .map(|at| {
            let shape = draw(&mut seed) % 3_000;
            let address = 0x2_0000_0000 + u64::from(draw(&mut seed) % 4_096) * 256;
            placed(shape, address, draw(&mut seed), at % 7 == 0)
        })
        .collect();
    let words = |held: bool, wide: bool| -> Vec<(u32, u32)> {
        HELD_TESTED.set(Some(held));
        WIDE_TESTED.set(Some(wide));
        let words = views.iter().map(|view| encode(view.clone())).collect();
        HELD_TESTED.set(None);
        WIDE_TESTED.set(None);
        words
    };
    let fresh = |held: bool, wide: bool| {
        let views = views.clone();
        std::thread::spawn(move || {
            HELD_TESTED.set(Some(held));
            WIDE_TESTED.set(Some(wide));
            views.into_iter().map(encode).collect::<Vec<_>>()
        })
        .join()
        .unwrap()
    };
    let table = words(false, false);
    for wide in [false, true] {
        assert_eq!(words(true, wide), table);
        assert_eq!(words(true, wide), table);
        assert_eq!(fresh(true, wide), table);
    }
    assert_eq!(fresh(false, false), table);
    let mut patterns = std::collections::HashMap::new();
    for (view, &(i, g)) in views.iter().zip(&table) {
        let TitleView::Placed {
            unordered,
            resource,
            view,
        } = view
        else {
            unreachable!();
        };
        let Named::Placed { address, pattern } = record::named(i, g) else {
            panic!("a placed view was not named whole");
        };
        assert_eq!(address, crate::descriptor::view::placed_address(view));
        let shape = (
            *unordered,
            resource[2],
            resource[3],
            resource[5],
            view[0],
            view[4],
        );
        assert_eq!(*patterns.entry(shape).or_insert(pattern), pattern);
        let Some(TitleView::Placed {
            unordered: read, ..
        }) = decode(i, g)
        else {
            panic!("a placed view did not decode");
        };
        assert_eq!(read, *unordered);
    }
}

/// The patterns the bench's threads write views of, as a frame's
/// materials might.
const BENCH_SHAPES: u32 = 400;

/// The views each of the bench's threads writes a round.
const BENCH_WRITES: u32 = 200_000;

/// A bench, with `--ignored --nocapture` in release: one thread and then
/// eight at once write placed views of [`BENCH_SHAPES`] shapes at random
/// addresses, [`BENCH_WRITES`] each, with the patterns not held, held by
/// the hash of one word after another, and held by the hash in four lanes,
/// in turn, five rounds of each; it tells the nanoseconds a write took on
/// the median thread of each way at the median round, and the ratios.
#[test]
#[ignore = "a bench: run with --ignored --nocapture, in release"]
#[expect(clippy::print_stdout, reason = "a bench tells its times")]
fn patterns_held_bench() {
    for threads in [1_usize, 8] {
        let mut taken = [Vec::new(), Vec::new(), Vec::new()];
        for round in 0..15_u32 {
            let way = round % 3;
            let (held, wide) = (way > 0, way == 2);
            let started = AtomicUsize::new(0);
            let mut each: Vec<f64> = std::thread::scope(|scope| {
                let writers: Vec<_> = (0..threads)
                    .map(|thread| {
                        let started = &started;
                        scope.spawn(move || {
                            HELD_TESTED.set(Some(held));
                            WIDE_TESTED.set(Some(wide));
                            let mut seed = 0xBE_4C_u64 + u64::try_from(thread).unwrap_or(0);
                            let views: Vec<TitleView> = (0..4_096)
                                .map(|_| {
                                    let shape = draw(&mut seed) % BENCH_SHAPES;
                                    let address = 0x3_0000_0000 + u64::from(draw(&mut seed)) * 64;
                                    placed(shape, address & 0xFF_FFFF_FFC0, draw(&mut seed), false)
                                })
                                .collect();
                            started.fetch_add(1, Ordering::AcqRel);
                            while started.load(Ordering::Acquire) < threads {
                                std::hint::spin_loop();
                            }
                            let began = std::time::Instant::now();
                            let mut kept = 0_u32;
                            for at in 0..BENCH_WRITES {
                                let view = views[usize::try_from(at % 4_096).unwrap_or(0)].clone();
                                kept ^= encode(view).0;
                            }
                            std::hint::black_box(kept);
                            began.elapsed().as_secs_f64() * 1e9 / f64::from(BENCH_WRITES)
                        })
                    })
                    .collect();
                writers
                    .into_iter()
                    .map(|writer| writer.join().unwrap())
                    .collect()
            });
            each.sort_unstable_by(f64::total_cmp);
            taken[usize::try_from(way).unwrap_or(0)].push(each[each.len() / 2]);
        }
        let median = |times: &mut Vec<f64>| {
            times.sort_unstable_by(f64::total_cmp);
            times[times.len() / 2]
        };
        let [off, on, wide] = taken.each_mut().map(median);
        println!(
            "placed views written, {threads} threads: {off:.1} ns a write with the table's numbers, {on:.1} ns with the patterns held, {wide:.1} ns held by the wide hash, {:.2} of the time held, {:.2} of held by the wide hash",
            on / off,
            wide / on
        );
    }
}
