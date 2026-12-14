//! The DirectStorage workers' count and placement with
//! `RAVANA_STREAMING_YIELDS`, and a bench of a streaming burst against a
//! frame's work.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Barrier};
use std::time::{Duration, Instant};

use zlib_rs::{DeflateConfig, InflateConfig, compress_bound, compress_slice, decompress_slice};

use super::scheduler::{Placing, place, placing_for, workers_for};

/// Yielding, the workers are twelve at most unless the count is set, six
/// with 16 GiB of memory or less, and placed as streaming work unless the
/// priority is; without, they are as many as the logical processors,
/// below normal.
#[test]
fn workers_and_their_placing() {
    use ravana_sys::memory::Tier;
    let large = Tier::Large;
    assert_eq!(workers_for(None, 32, true, large), 12);
    assert_eq!(workers_for(None, 32, false, large), 32);
    assert_eq!(workers_for(None, 8, true, large), 8);
    assert_eq!(workers_for(None, 0, true, large), 1);
    assert_eq!(workers_for(Some(20), 32, true, large), 20);
    assert_eq!(workers_for(Some(0), 32, true, large), 12);
    assert_eq!(workers_for(Some(-3), 4, false, large), 4);
    assert_eq!(workers_for(None, 32, true, Tier::Limited), 12);
    assert_eq!(workers_for(None, 32, true, Tier::Small), 6);
    assert_eq!(workers_for(None, 4, true, Tier::Small), 4);
    assert_eq!(workers_for(Some(10), 32, true, Tier::Small), 10);
    assert_eq!(workers_for(None, 32, false, Tier::Small), 32);
    assert_eq!(placing_for(None, true), Placing::Streaming);
    assert_eq!(placing_for(None, false), Placing::Level(-1));
    assert_eq!(placing_for(Some(0), true), Placing::Level(0));
    assert_eq!(placing_for(Some(-9), false), Placing::Level(-2));
}

/// The bytes a streaming worker inflates and lays out at a time.
const BLOCK: usize = 4 << 20;

/// The bytes a frame's thread works over.
const WORKING_SET: usize = 256 << 10;

/// The threads applying list calls in the bench, as many as the game's
/// run has.
const LIST_THREADS: usize = 16;

/// The game's own threads in the bench, which keep to the fast cores.
const GAME_THREADS: usize = 2;

/// The milliseconds of work each list thread does a frame, uncrowded.
const LIST_MS: u32 = 12;

/// The milliseconds of work each game thread does a frame, uncrowded.
const GAME_MS: u32 = 20;

/// Frames run before those measured.
const WARM_FRAMES: usize = 8;

/// Frames measured.
const FRAMES: usize = 60;

/// The workers busy at once in the paced bursts, in tenths: the busiest
/// seconds of the evidence's sessions kept DirectStorage's 32 workers busy
/// a fifth of the time.
const BUSY_TENTHS: u64 = 64;

/// A streaming burst in the bench: how many workers, how they place
/// themselves, and the bytes a second they lay out between them when
/// paced; none for a quiet frame.
#[derive(Debug, Clone, Copy)]
struct Burst {
    /// Its name in the bench's lines.
    name: &'static str,
    /// The workers.
    workers: usize,
    /// How they place themselves.
    placing: Placing,
    /// The bytes a second they lay out between them; none for as many as
    /// they can.
    paced: Option<u64>,
}

/// Bytes that pack about as a streamed texture's: runs and noise.
fn texture_like(bytes: usize) -> Vec<u8> {
    let mut seed = 0x5EED_u64;
    (0..bytes)
        .map(|index| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            if index % 64 < 40 {
                u8::try_from(index / 64 % 251).unwrap_or(0)
            } else {
                seed.to_le_bytes()[0]
            }
        })
        .collect()
}

/// `bytes` packed with zlib.
fn packed(bytes: &[u8]) -> Vec<u8> {
    let mut out = vec![0; compress_bound(bytes.len())];
    let (packed, _) = compress_slice(&mut out, bytes, DeflateConfig::default());
    packed.to_vec()
}

/// One unit of a frame's work over `memory`: a walk that reads and writes
/// it as applying list calls reads and writes its state; a value to keep.
fn unit(memory: &mut [u64], seed: &mut u64) -> u64 {
    let mut sum = 0_u64;
    let len = memory.len();
    for _ in 0..4096 {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        let at = usize::try_from(*seed % u64::try_from(len).unwrap_or(1)).unwrap_or(0);
        memory[at] = memory[at].wrapping_add(*seed);
        sum = sum.wrapping_add(memory[at]);
    }
    sum
}

/// How many units take about a millisecond on this thread, uncrowded.
fn units_a_millisecond() -> u32 {
    let mut memory = vec![0_u64; WORKING_SET / 8];
    let mut seed = 0x1234_u64;
    let mut kept = 0_u64;
    let began = Instant::now();
    let mut done = 0_u32;
    while began.elapsed() < Duration::from_millis(200) {
        kept = kept.wrapping_add(unit(&mut memory, &mut seed));
        done += 1;
    }
    std::hint::black_box(kept);
    (done / 200).max(1)
}

/// Inflates `source` into `inflated` and lays the bytes out in `laid` in
/// 256-byte tiles in another order, as detiling does: the bytes laid out.
fn block(source: &[u8], inflated: &mut [u8], laid: &mut [u8]) -> usize {
    let (out, _) = decompress_slice(inflated, source, InflateConfig::default());
    let len = out.len();
    let tiles = len / 256;
    for tile in 0..tiles {
        let to = (tile * 97 % tiles.max(1)) * 256;
        laid[to..to + 256].copy_from_slice(&inflated[tile * 256..tile * 256 + 256]);
    }
    std::hint::black_box(&laid);
    len
}

/// The bytes a second one thread lays out, uncrowded.
fn laid_a_second(source: &[u8]) -> u64 {
    let (mut inflated, mut laid) = (vec![0_u8; BLOCK], vec![0_u8; BLOCK]);
    let began = Instant::now();
    let mut bytes = 0_u64;
    while began.elapsed() < Duration::from_millis(300) {
        bytes += u64::try_from(block(source, &mut inflated, &mut laid)).unwrap_or(0);
    }
    let micros = u64::try_from(began.elapsed().as_micros())
        .unwrap_or(1)
        .max(1);
    bytes.saturating_mul(1_000_000) / micros
}

/// A streaming worker of `burst` until `stop`: lays out blocks of `source`
/// ([`block`]) one after another, or paced to its share of the burst's
/// bytes a second, counting the bytes laid out in `bytes`.
fn stream(burst: Burst, source: &[u8], stop: &AtomicBool, bytes: &AtomicU64) {
    place(burst.placing);
    let (mut inflated, mut laid) = (vec![0_u8; BLOCK], vec![0_u8; BLOCK]);
    let every = burst.paced.map(|rate| {
        let share = (rate / u64::try_from(burst.workers.max(1)).unwrap_or(1)).max(1);
        Duration::from_micros(u64::try_from(BLOCK).unwrap_or(0).saturating_mul(1_000_000) / share)
    });
    let mut due = Instant::now();
    while !stop.load(Ordering::Relaxed) {
        let len = block(source, &mut inflated, &mut laid);
        bytes.fetch_add(u64::try_from(len).unwrap_or(0), Ordering::Relaxed);
        if let Some(every) = every {
            due += every;
            std::thread::sleep(due.saturating_duration_since(Instant::now()));
        }
    }
}

/// The times of `frames`, sorted, at the half, the 90th and 99th
/// percentile and the longest, in milliseconds.
fn spread(frames: &mut [f64]) -> [f64; 4] {
    frames.sort_by(f64::total_cmp);
    let last = frames.len().saturating_sub(1);
    let at = |percent: usize| {
        frames
            .get((last * percent + 50) / 100)
            .copied()
            .unwrap_or(0.0)
    };
    [
        at(50),
        at(90),
        at(99),
        frames.last().copied().unwrap_or(0.0),
    ]
}

/// `bytes` in megabytes.
#[expect(
    clippy::cast_precision_loss,
    reason = "a bench's bytes stay far below 2^52"
)]
fn megabytes(bytes: u64) -> f64 {
    bytes as f64 / f64::from(1_u32 << 20)
}

/// Runs [`FRAMES`] frames of a frame's work, the list threads placed as
/// the run places them and the game's on the fast cores the plan gives
/// them, with `burst` streaming beside them: each frame's time, from all
/// threads let go to the last done, and the streaming bytes laid out a
/// second.
fn run(burst: Option<Burst>, per_ms: u32, source: &Arc<Vec<u8>>) -> (Vec<f64>, f64) {
    let threads = LIST_THREADS + GAME_THREADS;
    let gates = Arc::new((Barrier::new(threads + 1), Barrier::new(threads + 1)));
    let total = WARM_FRAMES + FRAMES;
    let workers: Vec<_> = (0..threads)
        .map(|index| {
            let gates = Arc::clone(&gates);
            std::thread::spawn(move || {
                let list = index < LIST_THREADS;
                if list {
                    ravana_watch::place_list_thread();
                } else {
                    let _ = ravana_sys::cpu::set_current_thread_level(0);
                    let _ = ravana_sys::cpu::keep_current_thread_on(ravana_watch::title_sets());
                }
                let units = per_ms * if list { LIST_MS } else { GAME_MS };
                let mut memory = vec![0_u64; WORKING_SET / 8];
                let mut seed = 0x9E37_u64 + u64::try_from(index).unwrap_or(0);
                let mut kept = 0_u64;
                for _ in 0..total {
                    gates.0.wait();
                    for _ in 0..units {
                        kept = kept.wrapping_add(unit(&mut memory, &mut seed));
                    }
                    gates.1.wait();
                }
                std::hint::black_box(kept);
            })
        })
        .collect();
    let stop = Arc::new(AtomicBool::new(false));
    let bytes = Arc::new(AtomicU64::new(0));
    let streams: Vec<_> = burst
        .into_iter()
        .flat_map(|burst| (0..burst.workers).map(move |_| burst))
        .map(|burst| {
            let (stop, bytes, source) = (Arc::clone(&stop), Arc::clone(&bytes), Arc::clone(source));
            std::thread::spawn(move || stream(burst, &source, &stop, &bytes))
        })
        .collect();
    std::thread::sleep(Duration::from_millis(100));
    let mut frames = Vec::with_capacity(FRAMES);
    let (mut measured_from, mut measured_bytes) = (Instant::now(), 0_u64);
    for frame in 0..total {
        if frame == WARM_FRAMES {
            measured_from = Instant::now();
            measured_bytes = bytes.load(Ordering::Relaxed);
        }
        gates.0.wait();
        let began = Instant::now();
        gates.1.wait();
        if frame >= WARM_FRAMES {
            frames.push(began.elapsed().as_secs_f64() * 1e3);
        }
    }
    let seconds = measured_from.elapsed().as_secs_f64();
    let streamed = bytes.load(Ordering::Relaxed) - measured_bytes;
    stop.store(true, Ordering::Relaxed);
    for thread in workers.into_iter().chain(streams) {
        let _ = thread.join();
    }
    (frames, megabytes(streamed) / seconds)
}

/// A bench of a streaming burst against a frame's work: sixteen threads
/// placed as the threads applying the game's list calls do 12 ms of work
/// each a frame and two at normal priority on the fast cores 20 ms, as the
/// game's own, while streaming workers inflate and lay out 4 MiB blocks,
/// as DirectStorage's do in a burst: none, as many as the logical
/// processors below normal anywhere (the workers before
/// `RAVANA_STREAMING_YIELDS`), and twelve placed as streaming work (with
/// it), each without pause and paced to 6.4 workers' worth between them,
/// the share the evidence's busiest seconds kept busy. Prints each case's
/// frame times at the half, the 90th and 99th percentile and the longest,
/// and the megabytes the workers laid out a second.
#[test]
#[ignore = "bench: cargo test --release -p ravana-platform streaming_burst_against_frames -- --ignored --nocapture --exact"]
#[expect(clippy::print_stdout, reason = "a bench tells its numbers")]
fn streaming_burst_against_frames() {
    ravana_watch::plan_placement();
    let per_ms = units_a_millisecond();
    let source = Arc::new(packed(&texture_like(BLOCK)));
    let paced = laid_a_second(&source) * BUSY_TENTHS / 10;
    let processors = super::read::processors();
    let before = Burst {
        name: "below normal, anywhere",
        workers: workers_for(None, processors, false, ravana_sys::memory::Tier::Large),
        placing: placing_for(None, false),
        paced: None,
    };
    let yielding = Burst {
        name: "yielding",
        workers: workers_for(None, processors, true, ravana_sys::memory::Tier::Large),
        placing: placing_for(None, true),
        paced: None,
    };
    let cases = [
        None,
        Some(before),
        Some(yielding),
        Some(Burst {
            name: "below normal, paced",
            paced: Some(paced),
            ..before
        }),
        Some(Burst {
            name: "yielding, paced",
            paced: Some(paced),
            ..yielding
        }),
    ];
    for round in 0..5 {
        for burst in cases {
            let (mut frames, streamed) = run(burst, per_ms, &source);
            let [half, ninety, ninety_nine, longest] = spread(&mut frames);
            let name = burst.map_or("quiet", |burst| burst.name);
            let workers = burst.map_or(0, |burst| burst.workers);
            println!(
                "round {round} {name:<24} workers {workers:>2}: frame ms p50 {half:6.2} p90 {ninety:6.2} p99 {ninety_nine:6.2} max {longest:6.2}; streamed {streamed:7.0} MB/s"
            );
        }
    }
}
