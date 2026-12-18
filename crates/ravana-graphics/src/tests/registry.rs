//! The registry of shader-visible heaps kept whole in shards
//! (`RAVANA_HEAP_REGISTRY_SHARDED`): threads reading their own shards and
//! threads reading the first find the same heap and slot for every
//! handle, none once a heap is released, and a bench of what a look at
//! the registry costs the threads writing descriptors.

use std::ffi::c_void;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::descriptor::heap;
use crate::descriptor::heap::{SHARDED_TESTED, holding};

/// `Release` on the object at `this`: the references left.
fn release(this: *mut c_void) -> u32 {
    let call: unsafe extern "system" fn(*mut c_void) -> u32 = unsafe { super::method(this, 0x10) };
    unsafe { call(this) }
}

/// The CPU start of the heap at `this`.
fn start(this: *mut c_void) -> usize {
    let call: unsafe extern "system" fn(*mut c_void) -> usize =
        unsafe { super::method(this, 0x48) };
    unsafe { call(this) }
}

/// The slot `handle` lies at in the heap holding it, as a thread reading
/// its own shard or the first sees it, `sharded`.
fn found(handle: usize, sharded: bool) -> Option<u32> {
    SHARDED_TESTED.set(Some(sharded));
    let slot = holding(handle, |_, slot| slot);
    SHARDED_TESTED.set(None);
    slot
}

/// Three shader-visible heaps of views: eight threads, half reading their
/// own shards and half the first, find every slot of each at its handle,
/// and once one is released none finds its handles while the others stay.
#[test]
fn shards_find_the_same_heaps() {
    let heaps: Vec<*mut c_void> = (0..3).map(|_| heap(0, 64, 1, (0, 0)).1).collect();
    let starts: Vec<usize> = heaps.iter().map(|&this| start(this)).collect();
    let look = |starts: &[usize], gone: Option<usize>| {
        std::thread::scope(|scope| {
            for thread in 0..8_usize {
                scope.spawn(move || {
                    for (index, &first) in starts.iter().enumerate() {
                        for slot in 0..64_u32 {
                            let handle = first + usize::try_from(slot).unwrap() * 32;
                            let wanted = (gone != Some(index)).then_some(slot);
                            assert_eq!(found(handle, thread % 2 == 0), wanted);
                        }
                    }
                });
            }
        });
    };
    look(&starts, None);
    assert_eq!(release(heaps[1]), 0);
    look(&starts, Some(1));
    assert_eq!(release(heaps[0]), 0);
    assert_eq!(release(heaps[2]), 0);
}

/// The looks each of the bench's threads makes a round.
const BENCH_LOOKS: u32 = 2_000_000;

/// A bench, with `--ignored --nocapture` in release: one thread and then
/// eight at once look a shader-visible heap's handles up in the registry,
/// [`BENCH_LOOKS`] each, reading their own shards and the first in turn,
/// five rounds of each; it tells the nanoseconds a look took on the median
/// thread of each way at the median round, and the ratio.
#[test]
#[ignore = "a bench: run with --ignored --nocapture, in release"]
#[expect(clippy::print_stdout, reason = "a bench tells its times")]
fn registry_looks_bench() {
    let (_, this) = heap(0, 4_096, 1, (0, 0));
    let first = start(this);
    for threads in [1_usize, 8] {
        let mut taken = [Vec::new(), Vec::new()];
        for round in 0..10_u32 {
            let sharded = round % 2 == 1;
            let started = AtomicUsize::new(0);
            let mut each: Vec<f64> = std::thread::scope(|scope| {
                let lookers: Vec<_> = (0..threads)
                    .map(|thread| {
                        let started = &started;
                        scope.spawn(move || {
                            SHARDED_TESTED.set(Some(sharded));
                            started.fetch_add(1, Ordering::AcqRel);
                            while started.load(Ordering::Acquire) < threads {
                                std::hint::spin_loop();
                            }
                            let began = std::time::Instant::now();
                            let mut kept = 0_u32;
                            for look in 0..BENCH_LOOKS {
                                let slot =
                                    (look + u32::try_from(thread).unwrap_or(0) * 512) % 4_096;
                                let handle = first + usize::try_from(slot).unwrap_or(0) * 32;
                                kept ^= holding(handle, |_, slot| slot).unwrap_or(0);
                            }
                            std::hint::black_box(kept);
                            began.elapsed().as_secs_f64() * 1e9 / f64::from(BENCH_LOOKS)
                        })
                    })
                    .collect();
                lookers
                    .into_iter()
                    .map(|looker| looker.join().unwrap())
                    .collect()
            });
            each.sort_unstable_by(f64::total_cmp);
            taken[usize::from(sharded)].push(each[each.len() / 2]);
        }
        let [one, own] = taken.each_mut().map(|times| {
            times.sort_unstable_by(f64::total_cmp);
            times[times.len() / 2]
        });
        println!(
            "registry looks, {threads} threads: {one:.1} ns a look with one lock, {own:.1} ns reading shards of their own, {:.2} of the time",
            own / one
        );
    }
    assert_eq!(release(this), 0);
}
