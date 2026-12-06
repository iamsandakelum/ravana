//! Where the game's own time goes.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, PoisonError, mpsc};
use std::time::{Duration, Instant};

use windows::Win32::System::Threading::GetCurrentThreadId;

use super::{
    Doing, FROZEN, KINDS, Map, PHASE_NANOS, PHASE_THREADS, SAMPLES, Sampler, Span, TESTED, THREADS,
    WORDS, classify, copy_stack, map, phase_entered, phase_left, sampled,
};

/// A span from `start` to `end`.
const fn span(start: usize, end: usize) -> Span {
    Span { start, end }
}

/// A map of made-up places: the game's code, Ravana's, one system image
/// holding a wait and the fault dispatcher.
fn places() -> Map {
    Map {
        game: span(0x1000, 0x2000),
        game_base: 0x800,
        ravana: span(0x3000, 0x4000),
        system: vec![span(0x5000, 0x6000)],
        waits: vec![span(0x5100, 0x5120)],
        dispatcher: span(0x5200, 0x5300),
    }
}

/// A sample is the game's own code at its leaf; Ravana's when its leaf or
/// the first return address it finds is Ravana's, waiting when the leaf is
/// a wait; a wait the game made by the place in its image; the system's
/// or another library's under the game; a fault's handling when the
/// dispatcher comes before the game's return address, Ravana's handler
/// running or not; nothing known with no return address of either.
#[test]
fn samples_are_told_apart() {
    let map = places();
    assert_eq!(classify(0x1500, &[], &map), Doing::Game);
    assert_eq!(classify(0x3500, &[0x1234], &map), Doing::Ravana);
    assert_eq!(
        classify(0x5110, &[0x5050, 0x3100, 0x1200], &map),
        Doing::RavanaWait
    );
    assert_eq!(
        classify(0x5110, &[0x7000, 0x1234], &map),
        Doing::Wait(0xA34)
    );
    assert_eq!(classify(0x5400, &[0x1234], &map), Doing::System);
    assert_eq!(classify(0x9000, &[0x1234], &map), Doing::Libraries);
    assert_eq!(classify(0x5210, &[0x1234], &map), Doing::Fault);
    assert_eq!(
        classify(0x3500, &[0x3600, 0x5250, 0x1234], &map),
        Doing::Fault
    );
    assert_eq!(classify(0x9000, &[0x7000], &map), Doing::Unknown);
    let mut kinds: Vec<usize> = [
        Doing::Game,
        Doing::Ravana,
        Doing::RavanaWait,
        Doing::Fault,
        Doing::Wait(0),
        Doing::System,
        Doing::Libraries,
        Doing::Unknown,
    ]
    .iter()
    .map(|doing| doing.index())
    .collect();
    kinds.sort_unstable();
    kinds.dedup();
    assert_eq!(kinds, (0..KINDS).collect::<Vec<_>>());
}

/// A phase's time leaves out the phases it calls, which count for
/// themselves; an outermost phase's whole time counts for its thread.
#[test]
fn phases_count_without_those_they_call() {
    TESTED.set(true);
    let _ = PHASE_NANOS[120].swap(0, Ordering::Relaxed);
    let _ = PHASE_NANOS[121].swap(0, Ordering::Relaxed);
    let outer = phase_entered(120);
    std::thread::sleep(Duration::from_millis(5));
    let inner = phase_entered(121);
    std::thread::sleep(Duration::from_millis(20));
    phase_left(inner);
    phase_left(outer);
    TESTED.set(false);
    let outer_alone = PHASE_NANOS[120].swap(0, Ordering::Relaxed);
    let inner_alone = PHASE_NANOS[121].swap(0, Ordering::Relaxed);
    assert!(inner_alone >= 20_000_000, "{inner_alone}");
    assert!(
        outer_alone >= 5_000_000 && outer_alone < inner_alone,
        "{outer_alone} {inner_alone}"
    );
    let id = unsafe { GetCurrentThreadId() };
    let threads = PHASE_THREADS.lock().unwrap_or_else(PoisonError::into_inner);
    let spent = threads
        .iter()
        .find(|&&(known, _)| known == id)
        .map_or(0, |&(_, spent)| spent);
    assert!(spent >= outer_alone + inner_alone, "{spent}");
    assert_eq!(phase_entered(7).map(|_| ()), None);
}

/// A stack's words are read from its pointer up to its end, no further,
/// and none from a pointer outside it.
#[test]
fn stacks_are_read_to_their_end() {
    let stack: Vec<usize> = (0..16).collect();
    let start = stack.as_ptr().expose_provenance();
    let whole = span(start, start + 16 * 8);
    let mut words = [0_usize; WORDS];
    let count = unsafe { copy_stack(start + 10 * 8, whole, &mut words) };
    assert_eq!(count, 6);
    assert_eq!(&words[..6], &[10, 11, 12, 13, 14, 15]);
    assert_eq!(unsafe { copy_stack(start + 16 * 8, whole, &mut words) }, 0);
}

/// A busy thread sampled a hundred times is found each time, standing
/// frozen well under a millisecond for each sample; and every thread of
/// the process read twice tells this one's name and some processor time.
#[test]
#[expect(
    clippy::print_stderr,
    reason = "the freeze a sample costs is the figure the split's report quotes"
)]
fn threads_are_sampled_and_read() {
    let running = Arc::new(AtomicBool::new(true));
    let (send, given) = mpsc::channel();
    let spinning = Arc::clone(&running);
    let spinner = std::thread::Builder::new()
        .name(String::from("split-spinner"))
        .spawn(move || {
            send.send(unsafe { GetCurrentThreadId() }).unwrap();
            let mut turns = 0_u64;
            while spinning.load(Ordering::Relaxed) {
                turns = std::hint::black_box(turns.wrapping_add(1));
            }
        })
        .unwrap();
    let id = given.recv().unwrap();
    let mut sampler = Sampler::new(map(0));
    sampler.target = sampled(id);
    assert!(sampler.target.is_some());
    let before: u64 = SAMPLES
        .iter()
        .map(|count| count.load(Ordering::Relaxed))
        .sum();
    let frozen_before = FROZEN.load(Ordering::Relaxed);
    for _ in 0..100 {
        sampler.sample();
    }
    let after: u64 = SAMPLES
        .iter()
        .map(|count| count.load(Ordering::Relaxed))
        .sum();
    let frozen = FROZEN.load(Ordering::Relaxed) - frozen_before;
    assert!(after - before >= 100, "{}", after - before);
    let each = frozen / 100;
    eprintln!(
        "a sample froze the thread for {:?} on average",
        Duration::from_nanos(each)
    );
    assert!(each < 1_000_000, "{each}");
    let started = Instant::now();
    sampler.read_threads();
    while started.elapsed() < Duration::from_millis(200) {
        std::hint::black_box(started.elapsed());
    }
    sampler.read_threads();
    running.store(false, Ordering::Relaxed);
    spinner.join().unwrap();
    let (rows, _) = THREADS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    let spinner = rows.iter().find(|row| row.id == id).unwrap();
    assert_eq!(spinner.name, "split-spinner");
    assert!(spinner.spent > 0);
    sampler.let_go();
}
