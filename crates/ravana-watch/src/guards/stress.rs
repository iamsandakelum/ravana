use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Barrier};

use super::{Put, guard_batch, landed_beside, put_beside};
use crate::log::LOG;
use crate::quiet::{BLOCK, block_of, quiet};
use crate::tests::{Changed, HIGH, Shown, poke, release, reported, serial, set_rest, split, unmap};
use crate::{kernel, mapping, notices, settings, views};

/// The log's stamp of the page holding `address`.
fn stamp_at(address: usize) -> u64 {
    LOG.read().stamp_of(block_of(address))
}

/// A small, repeatable source of noise per thread.
struct Noise(u64);

impl Noise {
    /// A number below `bound`.
    fn below(&mut self, bound: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 % u64::try_from(bound).unwrap()).unwrap()
    }
}

/// Case 8.9.81: simultaneous faults on one block all go on: eight threads
/// write through both views of two blocks, three rounds in four without
/// the guard lock, and after each round every view reports each written
/// block at a stamp above the one before.
#[test]
fn simultaneous_faults_all_go_on() {
    let _serial = serial();
    let _settings = Changed::plain(true);
    let shown = Arc::new(Shown::new(2, 2));
    let mut last = [[0_u64; 2]; 2];
    for round in 0..100 {
        settings::get()
            .fault_unlocked
            .store(round % 4 != 0, Ordering::Relaxed);
        let start = Arc::new(Barrier::new(8));
        let threads: Vec<_> = (0..8)
            .map(|thread| {
                let shown = Arc::clone(&shown);
                let start = Arc::clone(&start);
                std::thread::spawn(move || {
                    start.wait();
                    let view = thread % 2;
                    let block = (thread / 2) % 2;
                    poke(shown.at(view, block, thread * 8), 1);
                })
            })
            .collect();
        for thread in threads {
            thread.join().unwrap();
        }
        for (view, seen) in last.iter_mut().enumerate() {
            let (from, to) = shown.range(view);
            reported(from, to).unwrap();
            for (block, previous) in seen.iter_mut().enumerate() {
                let stamp = stamp_at(shown.at(view, block, 0));
                assert!(stamp > *previous, "round {round} view {view} block {block}");
                *previous = stamp;
            }
        }
    }
}

/// What the threads of case 8.9.83 did, counted.
#[derive(Default)]
struct Counts {
    /// Bytes put beside guards.
    put: AtomicUsize,
    /// Landings beside guards through Ravana's own view.
    landed: AtomicUsize,
    /// Queries a range quiet beforehand.
    quiet: AtomicUsize,
}

/// How one run of case 8.9.83 is set up.
#[derive(Debug, Clone, Copy)]
struct Setup {
    /// Views of the section.
    views: usize,
    /// Whether faults open their block without the guard lock.
    unlocked: bool,
    /// The cool-down, in microseconds.
    rest: u64,
    /// Whether half the queries follow a guard batch.
    batches: bool,
}

/// One write of a worker at `at`, by `action`: a plain store, a put
/// beside the guard (a store when it cannot be), a landing through
/// Ravana's own view (a store when there is none), or an announced write.
fn write_once(at: usize, action: usize, counts: &Counts, frame: &AtomicU64) {
    match action {
        0 => poke(at, 1),
        1 => {
            let put = put_beside(block_of(at), 8, |distance| {
                ravana_sys::safe::write(at.wrapping_add_signed(distance), &[2])
            });
            if put == Put::Done {
                counts.put.fetch_add(1, Ordering::Relaxed);
            } else {
                poke(at, 2);
            }
        }
        2 => {
            if let Some((own, _)) = views::own_page(at & !(BLOCK - 1)) {
                ravana_sys::safe::write(own + (at & (BLOCK - 1)), &[3]);
                landed_beside(at, 1, frame.fetch_add(1, Ordering::Relaxed));
                counts.landed.fetch_add(1, Ordering::Relaxed);
            } else {
                poke(at, 3);
            }
        }
        _ => {
            kernel::our_write_coming(at, 1);
            ravana_sys::safe::write(at, &[4]);
        }
    }
}

/// One worker's 300 rounds: a write through a view, then a query of a view
/// that must report the page above the stamp the worker last copied it at.
fn worker(shown: &Shown, counts: &Counts, frame: &AtomicU64, thread: u64, setup: Setup) {
    let mut noise = Noise(0x9E37_79B9_7F4A_7C15 + thread);
    let mut copied = vec![[0_u64; 12]; shown.views.len()];
    for round in 0..300 {
        let block = noise.below(12);
        let view = noise.below(shown.views.len());
        let offset = usize::try_from(thread).unwrap() * 64 + round % 64;
        let action = noise.below(4);
        write_once(shown.at(view, block, offset), action, counts, frame);
        let looked = noise.below(shown.views.len());
        let (from, to) = shown.range(looked);
        if setup.batches && round % 2 == 0 {
            let ranges: Vec<(usize, usize)> =
                (0..shown.views.len()).map(|v| shown.range(v)).collect();
            guard_batch(&ranges);
        }
        if quiet(block_of(from), block_of(to)) {
            counts.quiet.fetch_add(1, Ordering::Relaxed);
        }
        let mut found = Vec::new();
        let was_quiet = quiet(block_of(from), block_of(to));
        let stamp = crate::ask::query(from, to, true, &mut found).unwrap();
        let page = block_of(shown.at(looked, block, 0));
        let noted = LOG.read().stamp_of(page);
        assert!(
            noted > copied[looked][block],
            "a write was lost: page {page:#x} noted {noted}, copied {}, answer {stamp}, action {action}, view {view}, looked {looked}, {setup:?}, quiet before {was_quiet}, views at {:x?}; {}",
            copied[looked][block],
            shown.views,
            super::describe(page),
        );
        copied[looked] = [stamp; 12];
    }
}

/// One run of case 8.9.83 over a section of 12 blocks: eight workers
/// write and query while another view is mapped, written and unmapped 300
/// times. The mapper stops early when a worker fails, so nothing of this
/// run reaches the next test.
fn no_write_is_lost(setup: Setup) -> Counts {
    let _settings = Changed::plain(setup.unlocked);
    set_rest(setup.rest);
    let shown = Arc::new(Shown::new(12, setup.views));
    let counts = Arc::new(Counts::default());
    let stop = Arc::new(AtomicBool::new(false));
    let frame = Arc::new(AtomicU64::new(1_000));
    let mapper = {
        let shown = Arc::clone(&shown);
        let stop = Arc::clone(&stop);
        std::thread::spawn(move || {
            for round in 0..300 {
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                let base = ravana_sys::vm::reserve_placeholder(shown.bytes, HIGH).unwrap();
                shown.map_at(base, 0, shown.bytes);
                poke(base + (round % 12) * BLOCK + 16, 7);
                let _change = mapping::change_begins();
                notices::unmapping(base, shown.bytes);
                unmap(base);
                notices::freed(base, 0);
                release(base);
            }
        })
    };
    let workers: Vec<_> = (0..8)
        .map(|thread| {
            let (shown, counts, frame) =
                (Arc::clone(&shown), Arc::clone(&counts), Arc::clone(&frame));
            std::thread::spawn(move || worker(&shown, &counts, &frame, thread, setup))
        })
        .collect();
    let results: Vec<_> = workers
        .into_iter()
        .map(std::thread::JoinHandle::join)
        .collect();
    stop.store(true, Ordering::SeqCst);
    mapper.join().unwrap();
    for result in results {
        if let Err(panic) = result {
            std::panic::resume_unwind(panic);
        }
    }
    Arc::into_inner(counts).unwrap_or_default()
}

/// Case 8.9.83: no write to views is lost between askers, with one view or
/// three, locked and unlocked faults, a cool-down of 50 µs, and guard
/// batches before half the queries; quiet bits answered some queries,
/// bytes went in beside the guards and landings through Ravana's own view.
#[test]
fn no_write_to_views_is_lost() {
    let _serial = serial();
    let mut total = Counts::default();
    for (views, unlocked, rest, batches) in [
        (1, false, 0, false),
        (3, false, 0, false),
        (3, true, 0, false),
        (3, true, 50, false),
        (3, true, 0, true),
    ] {
        let counts = no_write_is_lost(Setup {
            views,
            unlocked,
            rest,
            batches,
        });
        *total.put.get_mut() += counts.put.into_inner();
        *total.landed.get_mut() += counts.landed.into_inner();
        *total.quiet.get_mut() += counts.quiet.into_inner();
    }
    assert!(*total.put.get_mut() > 0);
    assert!(*total.landed.get_mut() > 0);
    assert!(*total.quiet.get_mut() > 0);
}

/// Case 8.9.85: no mapping is lost between askers: four threads map,
/// write, write again and unmap blocks of a placeholder 120 times each
/// while three query overlapping ranges; each write is reported to its
/// mapper above the stamp before, and at the end one query leaves all of
/// it quiet.
#[test]
fn no_mapping_is_lost() {
    let _serial = serial();
    let _settings = Changed::plain(true);
    let shown = Arc::new(Shown::new(16, 0));
    let base = ravana_sys::vm::reserve_placeholder(16 * BLOCK, HIGH).unwrap();
    for block in 1..16 {
        split(base + block * BLOCK, BLOCK);
    }
    let done = Arc::new(AtomicBool::new(false));
    let askers: Vec<_> = (0..3)
        .map(|thread| {
            let done = Arc::clone(&done);
            std::thread::spawn(move || {
                let mut noise = Noise(77 + thread);
                while !done.load(Ordering::SeqCst) {
                    let first = noise.below(12);
                    let span = 1 + noise.below(4);
                    let from = base + first * BLOCK;
                    reported(from, from + span * BLOCK);
                }
            })
        })
        .collect();
    let mappers: Vec<_> = (0..4)
        .map(|thread| {
            let shown = Arc::clone(&shown);
            std::thread::spawn(move || {
                let mut noise = Noise(1_000 + thread as u64);
                let mut last = [0_u64; 4];
                for _ in 0..120 {
                    let own = noise.below(4);
                    let block = thread * 4 + own;
                    let at = base + block * BLOCK;
                    shown.map_at(at, block * BLOCK, BLOCK);
                    for byte in [1_u8, 2] {
                        poke(at + 8, byte);
                        reported(at, at + BLOCK).unwrap();
                        let stamp = stamp_at(at);
                        assert!(
                            stamp > last[own],
                            "block {block}: {stamp} after {}",
                            last[own]
                        );
                        last[own] = stamp;
                    }
                    let _change = mapping::change_begins();
                    notices::unmapping(at, BLOCK);
                    unmap(at);
                }
            })
        })
        .collect();
    for mapper in mappers {
        mapper.join().unwrap();
    }
    done.store(true, Ordering::SeqCst);
    for asker in askers {
        asker.join().unwrap();
    }
    reported(base, base + 16 * BLOCK).unwrap();
    assert!(quiet(block_of(base), block_of(base) + 16));
    notices::freed(base, 16 * BLOCK);
    for block in 0..16 {
        release(base + block * BLOCK);
    }
}
