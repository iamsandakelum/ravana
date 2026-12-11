//! Times the binder's work for each table entry (`ravana-bench binds`).
//! A table of 64 slots in memory holds records of constant, buffer and
//! placed views. Each section times the old way and the new way, and prints
//! the median nanoseconds per entry.

use std::hint::black_box;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ravana_graphics::descriptor::pc::constant_view;
use ravana_graphics::descriptor::record::{self, VIEW_TAG};
use ravana_graphics::descriptor::table;
use ravana_graphics::descriptor::view::TitleView;
use ravana_graphics::descriptor::write::view_at;
use ravana_graphics::draw::clamp::Kept;
use ravana_graphics::draw::tables::{Readied, Rested};

/// How many times each way is timed. The median is printed.
const ROUNDS: usize = 101;

/// How many passes over the table one round times.
const PASSES: usize = 2_000;

/// The table's slots, as many as a large table holds.
pub(crate) const SLOTS: usize = 64;

/// The bytes between two slots of a title heap.
pub(crate) const SLOT_BYTES: usize = 32;

/// How many binds of the table one readied round times. Each follows a
/// texture state change.
const BINDS: usize = 20_000;

/// How many times each readied way is timed. The median is printed.
const READIED_ROUNDS: usize = 11;

/// The draws in one recording of the keeping bench.
const DRAWS: usize = 4_000;

/// The pipelines those draws bind, in runs of [`RUN`].
const PIPELINES: usize = 48;

/// How many draws in a row bind the same pipeline.
const RUN: usize = 4;

/// How many recordings one keeping round times.
const RECORDINGS: usize = 100;

/// The threads of the crowded keeping bench.
const THREADS: usize = 4;

/// Runs the benchmark.
pub(crate) fn run() {
    let slots = filled_slots();
    let handles: Vec<usize> = (0..SLOTS)
        .map(|slot| slots.as_ptr().expose_provenance() + slot * SLOT_BYTES)
        .collect();
    let before = median(|| twice_decoded(&handles));
    let after = median(|| once_decoded(&handles));
    println!(
        "table records readied: {:.1} ns per entry before, {:.1} ns with RAVANA_RECORDS_ONCE",
        per_entry(before),
        per_entry(after),
    );
    let (old, old_again) = readied_median(&handles, false);
    let (new, new_again) = readied_median(&handles, true);
    println!(
        "readied binds after a texture state change: {old:.1} ns per bind and {old_again:.0} of {SLOTS} entries readied again before, {new:.1} ns and {new_again:.0} with RAVANA_READY_BY_KIND",
    );
    let pipelines: Vec<Arc<u64>> = (0..PIPELINES)
        .map(|number| Arc::new(u64::try_from(number).unwrap_or(0)))
        .collect();
    let old = per_draw(median(|| keeping(&pipelines, false)));
    let new = per_draw(median(|| keeping(&pipelines, true)));
    let old_crowded = per_draw(median(|| keeping_crowded(&pipelines, false)));
    let new_crowded = per_draw(median(|| keeping_crowded(&pipelines, true)));
    println!(
        "draws keeping their pipelines: {old:.1} ns per draw before, {new:.1} ns with RAVANA_KEEP_ONCE; on {THREADS} threads at once, {old_crowded:.1} ns and {new_crowded:.1} ns",
    );
    drop(slots);
}

/// A table of [`SLOTS`] slots, each holding a view record. One slot in four
/// holds a constant view and one in four a placed buffer view. The rest
/// hold shader views of buffer objects, entered in the view table.
pub(crate) fn filled_slots() -> Vec<u8> {
    let mut slots = vec![0_u8; SLOTS * SLOT_BYTES];
    for slot in 0..SLOTS {
        let number = u32::try_from(slot).unwrap_or(0);
        let view = match slot % 4 {
            0 => TitleView::Constant {
                address: 0x5_0000_0000 + u64::from(number) * 0x400,
                size: 256,
            },
            1 => placed_buffer(0x6_0000_0000 + u64::from(number) * 0x1_0000),
            _ => TitleView::Resource {
                resource: 0x7000_0000 + usize::try_from(number).unwrap_or(0) * 0x100,
                description: Some([41, 1, 0x1688, 0, number, 0, 64, 0, 0, 0]),
            },
        };
        let words = table::encode(view);
        let handle = slots.as_mut_ptr().expose_provenance() + slot * SLOT_BYTES;
        unsafe { record::write(handle, VIEW_TAG, words) };
    }
    slots
}

/// A placed raw view of a buffer of 4 KiB at `address`.
fn placed_buffer(address: u64) -> TitleView {
    let mut resource = [0_u32; 14];
    resource[0] = 1;
    resource[4] = 4_096;
    let mut view = [0_u32; 16];
    view[0] = 39;
    view[1] = 1;
    view[2] = 0x1688;
    view[6] = 1_024;
    view[8] = 1;
    view[10] = u32::try_from(address & 0xFFFF_FFFF).unwrap_or(0);
    view[11] = u32::try_from(address >> 32).unwrap_or(0);
    TitleView::Placed {
        unordered: false,
        resource,
        view,
    }
}

/// Times [`PASSES`] passes over the entries at `handles` the old way. Each
/// record is read for its key, then read and decoded for the constant
/// check, then read and decoded again to ready any other view.
fn twice_decoded(handles: &[usize]) -> Duration {
    let began = Instant::now();
    for _ in 0..PASSES {
        for &handle in handles {
            let key = unsafe { record::read(handle, VIEW_TAG) }
                .map_or(0, |(i, g)| u64::from(g) << 32 | u64::from(i));
            black_box(key);
            if unsafe { constant_view(handle) }.is_none() {
                black_box(unsafe { view_at(handle) });
            }
        }
    }
    began.elapsed()
}

/// Times [`PASSES`] passes over the entries at `handles` the new way. Each
/// record is read once. Constant views are recognised from the words, and
/// other views are decoded once.
pub(crate) fn once_decoded(handles: &[usize]) -> Duration {
    let began = Instant::now();
    for _ in 0..PASSES {
        for &handle in handles {
            let words = unsafe { record::read(handle, VIEW_TAG) };
            let key = words.map_or(0, |(i, g)| u64::from(g) << 32 | u64::from(i));
            black_box(key);
            if words.is_none_or(|(i, g)| record::named_constant(i, g).is_none()) {
                black_box(words.and_then(|(i, g)| table::decode(i, g)));
            }
        }
    }
    began.elapsed()
}

/// The median of [`ROUNDS`] timings of `round`.
fn median(mut round: impl FnMut() -> Duration) -> Duration {
    let mut times: Vec<Duration> = (0..ROUNDS).map(|_| round()).collect();
    times.sort_unstable();
    times[ROUNDS / 2]
}

/// The nanoseconds per entry of a round that took `spent`.
fn per_entry(spent: Duration) -> f64 {
    let entries = f64::from(u32::try_from(PASSES * SLOTS).unwrap_or(u32::MAX));
    spent.as_secs_f64() * 1e9 / entries
}

/// Times [`BINDS`] binds of the table at `handles`, readied by kind as
/// `by_kind` says. Before each bind the stamp's first word, the list's
/// texture state changes, moves on and the rest stay. An entry that is not
/// readied is decoded again and noted: one in four as a texture view, the
/// rest as views of title memory. Returns the time and how many entries
/// were readied again.
fn readied_binds(handles: &[usize], by_kind: bool) -> (Duration, usize) {
    let mut readied = Readied::default();
    let mut again = 0;
    let began = Instant::now();
    for bind in 0..BINDS {
        let stamp = [u64::try_from(bind).unwrap_or(0) + 1, 2, 3, 4];
        for (entry, &handle) in handles.iter().enumerate() {
            let words = unsafe { record::read(handle, VIEW_TAG) };
            let key = words.map_or(0, |(i, g)| u64::from(g) << 32 | u64::from(i));
            if readied
                .again(stamp, (key, false), (by_kind, false, false))
                .is_none()
            {
                again += 1;
                black_box(words.and_then(|(i, g)| table::decode(i, g)));
                let rested = if entry % 4 == 3 {
                    Rested::Pending
                } else {
                    Rested::Memory {
                        at: 0,
                        span: (0, 0),
                        opened: None,
                    }
                };
                readied.rests((key, false), rested);
            }
        }
    }
    (began.elapsed(), again)
}

/// The median of [`READIED_ROUNDS`] rounds of [`readied_binds`]: the
/// nanoseconds per bind, and the entries readied again per bind.
fn readied_median(handles: &[usize], by_kind: bool) -> (f64, f64) {
    let mut rounds: Vec<(Duration, usize)> = (0..READIED_ROUNDS)
        .map(|_| readied_binds(handles, by_kind))
        .collect();
    rounds.sort_unstable();
    let (spent, again) = rounds[READIED_ROUNDS / 2];
    let binds = f64::from(u32::try_from(BINDS).unwrap_or(u32::MAX));
    let again = f64::from(u32::try_from(again).unwrap_or(u32::MAX));
    (spent.as_secs_f64() * 1e9 / binds, again / binds)
}

/// Times [`RECORDINGS`] recordings of [`DRAWS`] draws that keep
/// `pipelines`, kept once as `once` says. Each recording starts with
/// nothing kept.
fn keeping(pipelines: &[Arc<u64>], once: bool) -> Duration {
    let began = Instant::now();
    for _ in 0..RECORDINGS {
        let mut kept = Kept::default();
        for draw in 0..DRAWS {
            kept.keep(&pipelines[draw / RUN % PIPELINES], once);
        }
        black_box(kept.items().len());
    }
    began.elapsed()
}

/// Times [`keeping`] on [`THREADS`] threads at once over the same
/// `pipelines`, whose reference counts they share. Returns the longest time
/// a thread took.
fn keeping_crowded(pipelines: &[Arc<u64>], once: bool) -> Duration {
    std::thread::scope(|scope| {
        let threads: Vec<_> = (0..THREADS)
            .map(|_| scope.spawn(|| keeping(pipelines, once)))
            .collect();
        threads
            .into_iter()
            .filter_map(|thread| thread.join().ok())
            .max()
            .unwrap_or_default()
    })
}

/// The nanoseconds per draw of a keeping round that took `spent`.
fn per_draw(spent: Duration) -> f64 {
    let draws = f64::from(u32::try_from(RECORDINGS * DRAWS).unwrap_or(u32::MAX));
    spent.as_secs_f64() * 1e9 / draws
}
