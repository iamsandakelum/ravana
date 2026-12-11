//! How fast one thread works on each kind of this PC's cores, alone and
//! beside other work, and how soon a thread held to a core of its own runs
//! once woken (`ravana-bench cores`). Two kinds of work are timed: the
//! binder's decoding of a table's records (the binds bench's once-decoded
//! passes) and a pass comparing 1.2 million records of 32 bytes with the
//! hashes kept of them, as a record round compares the game's records.
//! Each is timed held to one logical processor of a fast core: alone,
//! beside the same work on the core's second logical processor, and with
//! every other fast logical processor busy; and, on a processor that mixes
//! core kinds, on an efficiency core alone and beside the three numbered
//! after it. Then a thread is woken at gaps of 0.2 to 2 ms by one on
//! another core: keeping to the fast cores as the line's thread does
//! without a core of its own, then held to the last fast core with the
//! core's second logical processor idle and then busy; the time from each
//! wake to its run is told at the median, the 90th, 99th and 999th
//! thousandths and its longest, with the share over 100 us.

use std::hint::black_box;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use ravana_sys::cpu::CpuSet;

/// How many times a kind of work is timed in each case; the median is
/// told.
const ROUNDS: usize = 11;

/// The records the record pass compares.
const RECORDS: usize = 1_200_000;

/// The words of a record.
const RECORD_WORDS: usize = 4;

/// The wakes timed at each gap.
const WAKES: usize = 1_000;

/// The gaps between wakes, in microseconds.
const GAPS: [u64; 4] = [200, 500, 1_000, 2_000];

/// A kind of work timed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Work {
    /// The binder's decoding of a table's records.
    Binder,
    /// A pass comparing records with the hashes kept of them.
    Records,
}

impl Work {
    /// Its name in the lines told.
    fn name(self) -> &'static str {
        match self {
            Self::Binder => "binder",
            Self::Records => "records",
        }
    }
}

/// What the work reads, made once and shared by every thread.
#[derive(Debug)]
struct Data {
    /// The binder's table of view records.
    slots: Vec<u8>,
    /// The records compared, [`RECORD_WORDS`] words each.
    records: Vec<u64>,
    /// The hashes kept of them.
    hashes: Vec<u64>,
}

impl Data {
    /// The data, made.
    fn new() -> Self {
        let slots = crate::binds::filled_slots();
        let records: Vec<u64> = (0..RECORDS * RECORD_WORDS)
            .map(|word| {
                u64::try_from(word)
                    .unwrap_or(0)
                    .wrapping_mul(0x9E37_79B9_7F4A_7C15)
            })
            .collect();
        let hashes = records
            .as_chunks::<RECORD_WORDS>()
            .0
            .iter()
            .map(hash)
            .collect();
        Self {
            slots,
            records,
            hashes,
        }
    }

    /// The addresses of the table's entries.
    fn handles(&self) -> Vec<usize> {
        (0..crate::binds::SLOTS)
            .map(|slot| self.slots.as_ptr().expose_provenance() + slot * crate::binds::SLOT_BYTES)
            .collect()
    }

    /// Does `work` once: the time it took.
    fn once(&self, work: Work) -> Duration {
        match work {
            Work::Binder => crate::binds::once_decoded(&self.handles()),
            Work::Records => {
                let began = Instant::now();
                let differ = self
                    .records
                    .as_chunks::<RECORD_WORDS>()
                    .0
                    .iter()
                    .zip(&self.hashes)
                    .filter(|&(record, &kept)| hash(record) != kept)
                    .count();
                black_box(differ);
                began.elapsed()
            }
        }
    }
}

/// A record's hash, as cheap as the rounds' comparison.
fn hash(record: &[u64; RECORD_WORDS]) -> u64 {
    record.iter().fold(0xCBF2_9CE4_8422_2325, |hash, &word| {
        (hash ^ word)
            .wrapping_mul(0x0000_0100_0000_01B3)
            .rotate_left(17)
    })
}

/// This PC's processors, as the bench places its threads.
#[derive(Debug)]
struct Layout {
    /// A fast core's two logical processors in group 0, neither core 0's
    /// nor the last fast core's.
    measured: (u8, u8),
    /// Every fast logical processor in group 0.
    fast: Vec<u8>,
    /// Every fast logical processor's CPU set in group 0.
    fast_sets: Vec<u32>,
    /// The first efficiency core's logical processor and the three numbered
    /// after it, where the processor mixes core kinds.
    slow: Option<(u8, [u8; 3])>,
    /// The last fast core's two logical processors.
    kept: (u8, u8),
    /// A logical processor of another fast core, for the waking thread.
    waker: u8,
}

/// This PC's layout; none where it has fewer than three fast cores of two
/// logical processors in group 0.
fn layout(sets: &[CpuSet]) -> Option<Layout> {
    let group: Vec<&CpuSet> = sets.iter().filter(|set| set.group == 0).collect();
    let fastest = group.iter().map(|set| set.class).max()?;
    let mut cores: Vec<u8> = group
        .iter()
        .filter(|set| set.class == fastest)
        .map(|set| set.core)
        .collect();
    cores.sort_unstable();
    cores.dedup();
    let pairs: Vec<(u8, u8)> = cores
        .iter()
        .filter_map(|&core| {
            let mut logical = group
                .iter()
                .filter(|set| set.core == core)
                .map(|set| set.logical);
            Some((logical.next()?, logical.next()?))
        })
        .collect();
    let [first, .., measured, kept] = pairs.as_slice() else {
        return None;
    };
    let fast = group
        .iter()
        .filter(|set| set.class == fastest)
        .map(|set| set.logical)
        .collect();
    let fast_sets = group
        .iter()
        .filter(|set| set.class == fastest)
        .map(|set| set.id)
        .collect();
    let slow: Vec<u8> = group
        .iter()
        .filter(|set| set.class < fastest)
        .map(|set| set.logical)
        .collect();
    let slow = match slow.as_slice() {
        [one, two, three, four, ..] => Some((*one, [*two, *three, *four])),
        _ => None,
    };
    Some(Layout {
        measured: *measured,
        fast,
        fast_sets,
        slow,
        kept: *kept,
        waker: first.0,
    })
}

/// Holds the calling thread to the logical processor `logical` of group 0.
fn hold(logical: u8) {
    let mask = 1_u64.checked_shl(u32::from(logical)).unwrap_or(0);
    if let Err(error) = ravana_sys::cpu::hold_current_thread_to(0, mask) {
        eprintln!("ravana-bench cores: processor {logical} refused: {error}");
    }
}

/// The median time of `work` on `logical` while threads held to each of
/// `busy` do the same work over and over.
fn timed(data: &Arc<Data>, work: Work, logical: u8, busy: &[u8]) -> Duration {
    let stop = Arc::new(AtomicBool::new(false));
    let noise: Vec<_> = busy
        .iter()
        .map(|&other| {
            let (data, stop) = (Arc::clone(data), Arc::clone(&stop));
            std::thread::spawn(move || {
                hold(other);
                while !stop.load(Ordering::Relaxed) {
                    black_box(data.once(work));
                }
            })
        })
        .collect();
    let measured = {
        let data = Arc::clone(data);
        std::thread::spawn(move || {
            hold(logical);
            std::thread::sleep(Duration::from_millis(20));
            let mut times: Vec<Duration> = (0..ROUNDS).map(|_| data.once(work)).collect();
            times.sort_unstable();
            times[ROUNDS / 2]
        })
    };
    let median = measured.join().unwrap_or_default();
    stop.store(true, Ordering::Relaxed);
    for thread in noise {
        let _ = thread.join();
    }
    median
}

/// `part` against `whole`, as a factor.
fn factor(part: Duration, whole: Duration) -> f64 {
    part.as_secs_f64() / whole.as_secs_f64().max(f64::MIN_POSITIVE)
}

/// Tells each kind of work's times on `layout`.
fn work_cases(data: &Arc<Data>, layout: &Layout) {
    let (one, two) = layout.measured;
    let others: Vec<u8> = layout
        .fast
        .iter()
        .copied()
        .filter(|&logical| logical != one)
        .collect();
    for work in [Work::Binder, Work::Records] {
        let alone = timed(data, work, one, &[]);
        let sibling = timed(data, work, one, &[two]);
        let crowded = timed(data, work, one, &others);
        println!(
            "{}: fast core alone {:.2} ms; its second logical processor busy {:.2} ms ({:.2}x); every fast logical processor busy {:.2} ms ({:.2}x)",
            work.name(),
            alone.as_secs_f64() * 1e3,
            sibling.as_secs_f64() * 1e3,
            factor(sibling, alone),
            crowded.as_secs_f64() * 1e3,
            factor(crowded, alone),
        );
        if let Some((slow, mates)) = layout.slow {
            let single = timed(data, work, slow, &[]);
            let cluster = timed(data, work, slow, &mates);
            println!(
                "{}: efficiency core alone {:.2} ms ({:.2}x the fast core alone); beside three busy ones {:.2} ms ({:.2}x)",
                work.name(),
                single.as_secs_f64() * 1e3,
                factor(single, alone),
                cluster.as_secs_f64() * 1e3,
                factor(cluster, alone),
            );
        }
    }
}

/// A waiting thread's wake: the time it was rung, in nanoseconds since the
/// bench's start, and whether one is due.
#[derive(Debug, Default)]
struct Bell {
    /// When the waker rang, in nanoseconds since the start; 0 when not.
    rung: u64,
    /// Whether the waiter is to end.
    done: bool,
}

/// Where a woken thread runs.
#[derive(Debug, Clone)]
enum Waiter {
    /// Keeping to these CPU sets, as Windows may let go of.
    Sets(Vec<u32>),
    /// Held to this logical processor of group 0.
    Held(u8),
}

/// The wake-to-run times, in microseconds, of a thread placed by `waiter`
/// woken [`WAKES`] times at `gap` by one held to `waker`, with the times
/// taken from `start`.
fn wakes(waiter: &Waiter, waker: u8, gap: Duration, start: Instant) -> Vec<f64> {
    let bell = Arc::new((Mutex::new(Bell::default()), Condvar::new()));
    let ready = Arc::new(AtomicU64::new(0));
    let woken = {
        let (bell, ready, waiter) = (Arc::clone(&bell), Arc::clone(&ready), waiter.clone());
        std::thread::spawn(move || {
            match &waiter {
                Waiter::Sets(sets) => {
                    let _ = ravana_sys::cpu::keep_current_thread_on(sets);
                }
                Waiter::Held(logical) => hold(*logical),
            }
            let (lock, rang) = &*bell;
            let mut times = Vec::with_capacity(WAKES);
            let mut held = lock.lock().unwrap_or_else(PoisonError::into_inner);
            loop {
                ready.fetch_add(1, Ordering::Release);
                while held.rung == 0 && !held.done {
                    held = rang.wait(held).unwrap_or_else(PoisonError::into_inner);
                }
                if held.done {
                    break;
                }
                let now = u64::try_from(start.elapsed().as_nanos()).unwrap_or(u64::MAX);
                times.push(Duration::from_nanos(now.saturating_sub(held.rung)).as_secs_f64() * 1e6);
                held.rung = 0;
            }
            times
        })
    };
    hold(waker);
    let (lock, rang) = &*bell;
    for wake in 0..WAKES {
        while ready.load(Ordering::Acquire) <= u64::try_from(wake).unwrap_or(u64::MAX) {
            std::hint::spin_loop();
        }
        let due = Instant::now() + gap;
        while Instant::now() < due {
            std::hint::spin_loop();
        }
        let mut held = lock.lock().unwrap_or_else(PoisonError::into_inner);
        held.rung = u64::try_from(start.elapsed().as_nanos())
            .unwrap_or(u64::MAX)
            .max(1);
        drop(held);
        rang.notify_one();
    }
    while ready.load(Ordering::Acquire) <= u64::try_from(WAKES).unwrap_or(u64::MAX) {
        std::hint::spin_loop();
    }
    lock.lock().unwrap_or_else(PoisonError::into_inner).done = true;
    rang.notify_one();
    woken.join().unwrap_or_default()
}

/// The value `thousandths` thousandths of the way through `sorted`.
fn at(sorted: &[f64], thousandths: usize) -> f64 {
    let last = sorted.len().saturating_sub(1);
    sorted
        .get((last * thousandths + 500) / 1_000)
        .copied()
        .unwrap_or(0.0)
}

/// Sorted wake times as told: median, 90th, 99th and 999th thousandths,
/// the longest and the share over 100 us.
fn told(sorted: &[f64]) -> String {
    let over = sorted.iter().filter(|&&time| time > 100.0).count();
    format!(
        "{:.1} / {:.1} / {:.1} / {:.1} / {:.0} us, {:.1}% over 100 us",
        at(sorted, 500),
        at(sorted, 900),
        at(sorted, 990),
        at(sorted, 999),
        sorted.last().copied().unwrap_or(0.0),
        f64::from(u32::try_from(over).unwrap_or(u32::MAX)) * 100.0
            / f64::from(u32::try_from(sorted.len().max(1)).unwrap_or(u32::MAX)),
    )
}

/// Tells the wake-to-run times of a thread keeping to the fast cores of
/// `layout`, then held to its last fast core with the core's second
/// logical processor idle and then busy.
fn wake_cases(data: &Arc<Data>, layout: &Layout) {
    let (kept, second) = layout.kept;
    let start = Instant::now();
    for (waiter, busy, name) in [
        (
            Waiter::Sets(layout.fast_sets.clone()),
            false,
            String::from("keeping to the fast cores"),
        ),
        (
            Waiter::Held(kept),
            false,
            format!("held to processor {kept}, {second} idle"),
        ),
        (
            Waiter::Held(kept),
            true,
            format!("held to processor {kept}, {second} busy"),
        ),
    ] {
        let stop = Arc::new(AtomicBool::new(false));
        let noise = busy.then(|| {
            let (data, stop) = (Arc::clone(data), Arc::clone(&stop));
            std::thread::spawn(move || {
                hold(second);
                while !stop.load(Ordering::Relaxed) {
                    black_box(data.once(Work::Binder));
                }
            })
        });
        let lines: Vec<String> = GAPS
            .iter()
            .map(|&gap| {
                let mut times = wakes(&waiter, layout.waker, Duration::from_micros(gap), start);
                times.sort_unstable_by(f64::total_cmp);
                format!("{gap} us gaps {}", told(&times))
            })
            .collect();
        stop.store(true, Ordering::Relaxed);
        if let Some(thread) = noise {
            let _ = thread.join();
        }
        println!(
            "wake to run {name} (median / 90th / 99th / 999th thousandth / longest): {}",
            lines.join("; ")
        );
    }
}

/// Runs the benchmark.
///
/// # Errors
///
/// Returns an error when Windows cannot report the CPU sets, or the PC has
/// fewer than three fast cores of two logical processors.
pub(crate) fn run() -> anyhow::Result<()> {
    let sets = ravana_sys::cpu::cpu_set_list()?;
    let layout = layout(&sets)
        .ok_or_else(|| anyhow::anyhow!("fewer than three fast cores of two logical processors"))?;
    println!(
        "measured on processors {} and {}; efficiency cores from {}; kept core {} and {}; waker on {}",
        layout.measured.0,
        layout.measured.1,
        layout
            .slow
            .map_or_else(|| String::from("none"), |(first, _)| first.to_string()),
        layout.kept.0,
        layout.kept.1,
        layout.waker,
    );
    let data = Arc::new(Data::new());
    work_cases(&data, &layout);
    wake_cases(&data, &layout);
    drop(data);
    Ok(())
}

#[cfg(test)]
mod tests {
    use ravana_sys::cpu::CpuSet;

    use super::{at, hash, layout};

    /// An i9-14900HX's sets: eight fast cores of two logical processors and
    /// sixteen efficiency cores.
    fn raptor_lake_hx() -> Vec<CpuSet> {
        (0_u8..32)
            .map(|logical| CpuSet {
                id: 256 + u32::from(logical),
                group: 0,
                core: if logical < 16 { logical & !1 } else { logical },
                logical,
                cache: 0,
                class: u8::from(logical < 16),
                flags: 0,
            })
            .collect()
    }

    /// On an i9-14900HX the bench measures core 6, wakes on core 7 from
    /// core 0, and takes the efficiency cores from 16 with 17 to 19 beside;
    /// a processor of two fast cores has no layout.
    #[test]
    fn places_its_threads_by_the_layout() {
        let found = layout(&raptor_lake_hx()).unwrap();
        assert_eq!(found.measured, (12, 13));
        assert_eq!(found.kept, (14, 15));
        assert_eq!(found.waker, 0);
        assert_eq!(found.slow, Some((16, [17, 18, 19])));
        assert_eq!(found.fast.len(), 16);
        assert!(layout(&raptor_lake_hx()[..4]).is_none());
    }

    /// The median and 99th hundredth of sorted times, and a record's hash
    /// changes with any word.
    #[test]
    fn reads_shares_and_hashes() {
        let times: Vec<f64> = (0..100).map(f64::from).collect();
        assert!((at(&times, 500) - 50.0).abs() < 1.0);
        assert!((at(&times, 990) - 98.0).abs() < 1.0);
        assert!(at(&[], 500).abs() < f64::EPSILON);
        assert!(super::told(&times).ends_with("99 us, 0.0% over 100 us"));
        assert_ne!(hash(&[1, 2, 3, 4]), hash(&[1, 2, 3, 5]));
    }
}
