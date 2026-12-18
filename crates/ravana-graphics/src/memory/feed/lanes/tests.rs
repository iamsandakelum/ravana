//! The threads' lanes on the processor alone: a heap fed to an image of
//! its card buffer in memory, sent as a send plans and lays its copies, so
//! the tests run with no card. Each runs in a process of its own, as the
//! feed is made once a process.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use super::super::{Event, Planned, cards_own, feed, hooked, written};

/// The child test for many threads announcing small writes, in a process
/// of its own.
const IMAGE_CHILD: &str = "memory::feed::lanes::tests::image_child";

/// Eight threads announcing small writes all over the heap at once, each
/// write made before its announcement, while sends lay them into the card
/// buffer's image, leave the image byte for byte as title memory, then
/// keep a range the card owns as it was; every block let go once the
/// threads ended. With the lanes.
#[test]
fn small_writes_from_many_threads_reach_the_image_byte_for_byte() {
    crate::tests::in_own_process(IMAGE_CHILD);
}

/// [`small_writes_from_many_threads_reach_the_image_byte_for_byte`] with
/// every announcement under the feed's lock, `RAVANA_FEED_LANES=0`.
#[test]
fn small_writes_under_the_lock_reach_the_image_byte_for_byte() {
    crate::tests::in_own_process_with(IMAGE_CHILD, &[("RAVANA_FEED_LANES", "0")]);
}

/// The threads announcing at once.
const ANNOUNCERS: usize = 8;

/// A heap of `size` bytes of title memory filled with 0x11, fed as its
/// first fill leaves it with no card buffer, nothing queued: its title
/// address.
fn image_heap(size: usize) -> usize {
    let placement = ravana_sys::vm::Placement {
        lowest: 0x1E_0000_0000,
        highest: (1 << 37) - 1,
        alignment: 64 << 10,
        top_down: false,
    };
    let memory = ravana_sys::vm::allocate(None, size, 0x3000, 0x04, placement).unwrap();
    assert!(ravana_sys::safe::write(memory, &vec![0x11; size]));
    super::super::TESTED.store(true, Ordering::Relaxed);
    hooked();
    feed().heap = Some(super::super::Heap {
        start: memory,
        end: memory + size,
    });
    super::super::RANGE[0].store(u64::try_from(memory).unwrap(), Ordering::Release);
    super::super::RANGE[1].store(u64::try_from(memory + size).unwrap(), Ordering::Release);
    memory
}

/// Sends every copy cut so far into `image`, the card buffer's bytes, as a
/// send plans and lays them out, small writes merged with the newest
/// winning, then gives their cached memory back: the copies sent. With no
/// image the bytes are not laid, for the bench.
fn send_into(mut image: Option<&mut [u8]>) -> usize {
    let mut turn = super::super::turn();
    if !super::super::QUEUED.swap(false, Ordering::AcqRel) {
        return 0;
    }
    let waits = AtomicU64::new(0);
    let (entries, _) = super::super::take_until_now(false, &waits);
    let sent = entries.len();
    let (planned, kept, chunks) = super::super::plan_entries(entries, false, &mut turn);
    assert!(kept.is_empty());
    for planned in planned {
        let Planned::Merged(writes, spans) = planned else {
            panic!("a copy with upload memory of its own");
        };
        let Some(image) = image.as_deref_mut() else {
            continue;
        };
        for span in spans {
            let at = usize::try_from(span.at).unwrap();
            let length = usize::try_from(span.length).unwrap();
            super::super::merge::lay(&span, &writes, &mut image[at..at + length]);
        }
    }
    let mut held = feed();
    let locked = chunks.iter().filter(|&&(_, laned)| !laned).count();
    held.smalls = held.smalls.saturating_sub(locked);
    for (chunk, _) in chunks {
        held.scratch.give_back(chunk);
    }
    sent
}

/// A thread's draws of writes over `size` bytes from `seed`: up to 4 KiB,
/// one in four up to 64 bytes, at random places.
fn draws(seed: u64, size: usize) -> impl FnMut() -> (usize, usize) {
    let mut seed = seed;
    move || {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        let draw = usize::try_from(seed >> 33).unwrap();
        let length = if draw.is_multiple_of(4) {
            1 + draw % 64
        } else {
            1 + draw % 4_096
        };
        (draw / 7 % (size - length), length)
    }
}

/// Title memory `[memory, memory + size)`, read.
fn title(memory: usize, size: usize) -> Vec<u8> {
    let mut read = vec![0_u8; size];
    assert!(ravana_sys::safe::read(memory, &mut read));
    read
}

/// Asserts `image` holds `wanted`, telling the first byte that differs;
/// first that no small write found the cached memory full, as with no card
/// it would have been lost.
fn assert_same(image: &[u8], wanted: &[u8], what: &str) {
    let past = super::super::MERGES[3].load(Ordering::Relaxed);
    assert_eq!(
        past, 0,
        "{what}: {past} small writes found the cached memory full"
    );
    if let Some(at) = image.iter().zip(wanted).position(|(a, b)| a != b) {
        panic!(
            "{what}: byte {at:#x} is {:#x} in the image, {:#x} in title memory",
            image[at], wanted[at]
        );
    }
}

/// `threads` threads each making and announcing `writes` writes of a byte
/// of its own all over the heap at `memory`, `size` bytes, while this
/// thread sends into `image` and tells the card's own ranges `own` again
/// every eighth turn. A thread waits for a send every 64 writes, as with
/// no card a small write finding the cached memory full would be lost.
fn announce_all(
    (memory, size): (usize, usize),
    image: &mut [u8],
    (threads, writes): (usize, usize),
    own: &[(usize, usize)],
) {
    let done = AtomicUsize::new(0);
    let sends = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for thread in 0..threads {
            let (done, sends) = (&done, &sends);
            scope.spawn(move || {
                let mut next = draws(0x1A_4E5 + u64::try_from(thread).unwrap(), size);
                let mut byte = u8::try_from(thread).unwrap() * 29 + 0x20;
                let mut seen = sends.load(Ordering::Acquire);
                for write in 0..writes {
                    if write % 64 == 63 {
                        while sends.load(Ordering::Acquire) == seen {
                            std::thread::yield_now();
                        }
                        seen = sends.load(Ordering::Acquire);
                    }
                    let (at, length) = next();
                    byte = byte.wrapping_add(1).max(0x20);
                    assert!(ravana_sys::safe::write(memory + at, &vec![byte; length]));
                    written(memory + at, length, Event::WriteBack);
                }
                done.fetch_add(1, Ordering::Release);
            });
        }
        let mut turn = 0_usize;
        while done.load(Ordering::Acquire) < threads {
            std::thread::sleep(std::time::Duration::from_micros(100));
            send_into(Some(&mut *image));
            sends.fetch_add(1, Ordering::Release);
            turn += 1;
            if turn.is_multiple_of(8) {
                cards_own(own);
            }
        }
    });
    send_into(Some(image));
}

/// The body of the image tests: [`announce_all`] over a 1 MiB heap on one
/// thread and then on [`ANNOUNCERS`], the image then title memory byte for
/// byte each time; then again with a range the card owns, which keeps the
/// bytes it had while the rest follows title memory; every chunk of cached
/// memory free once the threads ended, and the lanes used where they are
/// on and not where they are off.
#[test]
fn image_child() {
    if !crate::tests::own_process(IMAGE_CHILD) {
        return;
    }
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    let on = super::on();
    let size = 1 << 20;
    let memory = image_heap(size);
    let mut image = vec![0x11_u8; size];
    announce_all((memory, size), &mut image, (1, 3_000), &[]);
    assert_same(&image, &title(memory, size), "on one thread");
    announce_all((memory, size), &mut image, (ANNOUNCERS, 3_000), &[]);
    assert_same(&image, &title(memory, size), "all over the heap");
    let (low, high) = (size / 4 + 100, size / 2 - 300);
    let own = [(memory + low, memory + high)];
    cards_own(&own);
    let owned = image[low..high].to_vec();
    announce_all((memory, size), &mut image, (ANNOUNCERS, 1_500), &own);
    let mut wanted = title(memory, size);
    wanted[low..high].copy_from_slice(&owned);
    assert_same(&image, &wanted, "beside a range the card owns");
    cards_own(&[]);
    assert_free("once the threads ended");
    let [laned, ..] = super::told();
    assert_eq!(laned > 0, on, "{laned} writes on lanes with the lanes {on}");
    let mut before = image.clone();
    idle_lane_lets_go(memory, &mut image);
    before[64..96].fill(0x7E);
    assert_same(&image, &before, "after an idle thread's write");
}

/// Asserts every chunk of cached memory free and no small write waiting.
fn assert_free(when: &str) {
    let held = feed();
    assert!(
        held.scratch.chunks.iter().all(|chunk| chunk.live == 0),
        "{when}: cached memory still held: {:?}",
        held.scratch.chunks
    );
    assert_eq!(held.smalls, 0, "{when}");
}

/// A thread that makes and announces one write at `memory` and stays,
/// announcing no more: two sends into `image` later its lane's block is let
/// go and every chunk is free while the thread lives.
fn idle_lane_lets_go(memory: usize, image: &mut [u8]) {
    let (said, heard) = std::sync::mpsc::channel::<()>();
    let (stay, go) = std::sync::mpsc::channel::<()>();
    std::thread::scope(|scope| {
        scope.spawn(move || {
            assert!(ravana_sys::safe::write(memory + 64, &[0x7E; 32]));
            written(memory + 64, 32, Event::WriteBack);
            said.send(()).unwrap();
            go.recv().unwrap();
        });
        heard.recv().unwrap();
        for _ in 0..2 {
            super::super::QUEUED.store(true, Ordering::SeqCst);
            send_into(Some(&mut *image));
        }
        assert_free("with an idle thread's lane");
        stay.send(()).unwrap();
    });
}

/// The child bench of the lanes' cost, in a process of its own.
const COST_CHILD: &str = "memory::feed::lanes::tests::cost_child";

/// A bench of what announcing small writes costs the game's threads with
/// the lanes and under the feed's lock, in turn in one process,
/// [`cost_child`]: prints what it measured.
#[test]
#[ignore = "bench: cargo test --release -p ravana-graphics lanes_cost -- --ignored --nocapture"]
#[expect(clippy::print_stdout, reason = "a bench tells its numbers")]
fn lanes_cost() {
    let told = crate::tests::in_own_process_told(COST_CHILD, &[]);
    for line in told.lines().filter(|line| line.contains("announcements")) {
        println!("{line}");
    }
}

/// The body of [`lanes_cost`]: over a 4 MiB heap, five rounds of each way
/// in turn, lanes and the lock, of one thread and then [`ANNOUNCERS`] at
/// once each announcing 20,000 writes of up to 4 KiB in a part of the
/// heap of its own, 64 at a time, each 64 timed alone and the next begun
/// once this thread, taking the copies over and over without laying them,
/// took them again, so the cached memory never fills. Prints the
/// nanoseconds an announcement took at the median thread and the slowest
/// each round, and the small writes that found the cached memory full,
/// which would have gone to upload memory.
#[test]
#[expect(clippy::print_stdout, reason = "a bench tells its numbers")]
fn cost_child() {
    if !crate::tests::own_process(COST_CHILD) {
        return;
    }
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    let size = 4 << 20;
    let memory = image_heap(size);
    for round in 0..5 {
        for lanes in [true, false] {
            super::LANES_FORCED.store(if lanes { 2 } else { 1 }, Ordering::SeqCst);
            for threads in [1, ANNOUNCERS] {
                let part = size / threads;
                let done = AtomicUsize::new(0);
                let sends = AtomicUsize::new(0);
                let mut each: Vec<u128> = std::thread::scope(|scope| {
                    let announcing: Vec<_> = (0..threads)
                        .map(|thread| {
                            let (done, sends) = (&done, &sends);
                            scope.spawn(move || {
                                let base = memory + thread * part;
                                let mut next =
                                    draws(0xC0_57 + u64::try_from(thread).unwrap(), part);
                                let mut took = std::time::Duration::ZERO;
                                for _ in 0..20_000 / 64 {
                                    let seen = sends.load(Ordering::Acquire);
                                    while sends.load(Ordering::Acquire) == seen {
                                        std::hint::spin_loop();
                                    }
                                    let began = std::time::Instant::now();
                                    for _ in 0..64 {
                                        let (at, length) = next();
                                        written(base + at, length, Event::WriteBack);
                                    }
                                    took += began.elapsed();
                                }
                                done.fetch_add(1, Ordering::Release);
                                took.as_nanos() / (20_000 / 64 * 64)
                            })
                        })
                        .collect();
                    while done.load(Ordering::Acquire) < threads {
                        send_into(None);
                        sends.fetch_add(1, Ordering::Release);
                        std::thread::yield_now();
                    }
                    announcing
                        .into_iter()
                        .map(|thread| thread.join().unwrap())
                        .collect()
                });
                send_into(None);
                each.sort_unstable();
                let full = super::super::MERGES[3].swap(0, Ordering::Relaxed);
                println!(
                    "announcements, round {round}, lanes {lanes}, {threads} threads: {} ns an announcement at the median thread, {} ns at the slowest, {full} finding the cached memory full",
                    each[each.len() / 2],
                    each[each.len() - 1]
                );
            }
        }
    }
}
