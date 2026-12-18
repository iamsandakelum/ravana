//! The streams of list calls: each applies its calls in the order they
//! were written down, chunk after chunk, many streams side by side keep
//! each its own order, settling waits for a call a thread is still
//! applying, abandoning drops the calls behind it, dropping what no
//! submission named keeps the calls of submitted recordings, catching up
//! waits only for the chunks handed over before, a bake's bind waits for
//! every list's calls before it, and closures of every size and alignment
//! are applied and dropped once; the kind of core a thread runs on is
//! told; the threads are counted by the switch where set, else by the
//! room the run's placement leaves them, eight at least; and with streams
//! due first a thread takes a stream holding calls of a submitted
//! recording before streams recorded ahead that came first, the one with
//! the most chunks waiting first with the largest first, and with streams
//! put back for those due takes it at the next chunk's start of a stream
//! recorded ahead it applies.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use super::{Chunk, Cost, Stream, core_kind, count_of, take_next, top, trimmed};

/// A stream and what its calls added as they were applied.
type Written = (Arc<Stream>, Arc<Mutex<Vec<u32>>>);

/// The turn of the tests that set the threads' words on the order they
/// take streams in, which every thread reads.
static ORDER_TURN: Mutex<()> = Mutex::new(());

/// The calls `count` writes down on `stream`, each adding its number to
/// `seen` as it is applied.
fn write_down(stream: &Arc<Stream>, seen: &Arc<Mutex<Vec<u32>>>, count: u32) {
    for number in 0..count {
        let seen = Arc::clone(seen);
        stream.defer(move || {
            seen.lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(number);
        });
    }
}

/// A stream in line, holding calls of a submitted recording when `due`.
fn in_line(due: bool) -> Arc<Stream> {
    let stream = Arc::new(Stream::default());
    stream.due.store(due, Ordering::Release);
    stream
}

/// The threads take the streams in line in the order they came; with
/// streams due first, those holding calls of a submitted recording first,
/// in the order they came, then the rest in theirs.
#[test]
fn streams_due_go_first_when_asked() {
    let streams: Vec<Arc<Stream>> = [false, false, true, false, true]
        .into_iter()
        .map(in_line)
        .collect();
    let order = |due_first: bool| {
        let mut waiting: VecDeque<Arc<Stream>> = streams.iter().cloned().collect();
        let mut taken = Vec::new();
        while let Some(stream) = take_next(&mut waiting, due_first, false) {
            let at = streams.iter().position(|known| Arc::ptr_eq(known, &stream));
            taken.push(at.unwrap_or(usize::MAX));
        }
        taken
    };
    assert_eq!(order(false), [0, 1, 2, 3, 4]);
    assert_eq!(order(true), [2, 4, 0, 1, 3]);
}

/// A stream in line with `chunks` chunks waiting, holding calls of a
/// submitted recording when `due`.
fn in_line_with((due, chunks): (bool, usize)) -> Arc<Stream> {
    let stream = in_line(due);
    stream.waiting.store(chunks, Ordering::Release);
    stream
}

/// With the largest first, of the streams in line holding calls of a
/// submitted recording a thread takes the one with the most chunks
/// waiting, the first of those on a tie, then the rest in the order they
/// came; oldest first, those holding such calls in the order they came.
#[test]
fn the_largest_stream_due_goes_first() {
    let streams: Vec<Arc<Stream>> = [
        (false, 9),
        (true, 1),
        (true, 3),
        (false, 2),
        (true, 3),
        (true, 5),
    ]
    .into_iter()
    .map(in_line_with)
    .collect();
    let order = |largest: bool| {
        let mut waiting: VecDeque<Arc<Stream>> = streams.iter().cloned().collect();
        let mut taken = Vec::new();
        while let Some(stream) = take_next(&mut waiting, true, largest) {
            let at = streams.iter().position(|known| Arc::ptr_eq(known, &stream));
            taken.push(at.unwrap_or(usize::MAX));
        }
        taken
    };
    assert_eq!(order(true), [5, 2, 4, 1, 0, 3]);
    assert_eq!(order(false), [1, 2, 4, 5, 0, 3]);
}

/// Waits until `gate` opens.
fn wait_gate(gate: &(Mutex<bool>, Condvar)) {
    let (open, wake) = gate;
    let mut open = open.lock().unwrap_or_else(PoisonError::into_inner);
    while !*open {
        open = wake.wait(open).unwrap_or_else(PoisonError::into_inner);
    }
}

/// Opens `gate`.
fn open_gate(gate: &(Mutex<bool>, Condvar)) {
    let (open, wake) = gate;
    *open.lock().unwrap_or_else(PoisonError::into_inner) = true;
    wake.notify_all();
}

/// With every thread held, a stream recorded ahead for each thread handed
/// over, each held in its first call, then a stream holding a submitted
/// recording: let go with streams due first, a thread takes the submitted
/// one first, its call running while the threads that took streams
/// recorded ahead are held; in the order they came, the threads take the
/// streams recorded ahead and the submitted one stays in line until one of
/// them is done. Each stream's calls run in their order either way.
#[test]
fn a_submitted_stream_goes_before_streams_recorded_ahead() {
    let _turn = ORDER_TURN.lock().unwrap_or_else(PoisonError::into_inner);
    let mut early = Vec::new();
    for due_first in [true, false] {
        super::force_due_first(Some(due_first));
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        let hold = super::hold_every_thread();
        let ahead: Vec<Written> = (0..super::threads())
            .map(|_| {
                let (stream, seen) = (Arc::new(Stream::default()), Arc::default());
                let shut = Arc::clone(&gate);
                stream.defer(move || wait_gate(&shut));
                write_down(&stream, &seen, 3);
                stream.flush();
                (stream, seen)
            })
            .collect();
        let submitted = Arc::new(Stream::default());
        let ran = Arc::new(AtomicBool::new(false));
        let marked = Arc::clone(&ran);
        submitted.defer_submitted(move || marked.store(true, Ordering::Release));
        hold.release();
        let started = Instant::now();
        while !ran.load(Ordering::Acquire) && started.elapsed() < Duration::from_millis(500) {
            std::thread::sleep(Duration::from_millis(1));
        }
        early.push(ran.load(Ordering::Acquire));
        open_gate(&gate);
        submitted.settle();
        for (stream, seen) in &ahead {
            stream.settle();
            let seen = seen.lock().unwrap_or_else(PoisonError::into_inner);
            assert_eq!(*seen, [0, 1, 2]);
        }
    }
    super::force_due_first(None);
    assert_eq!(early, [true, false]);
}

/// A stream applies 5,000 calls in the order they were written down, over
/// many chunks.
#[test]
fn streams_apply_their_calls_in_order() {
    let stream = Arc::new(Stream::default());
    let seen = Arc::new(Mutex::new(Vec::new()));
    write_down(&stream, &seen, 5000);
    stream.settle();
    let seen = seen.lock().unwrap_or_else(PoisonError::into_inner);
    assert_eq!(*seen, (0..5000).collect::<Vec<_>>());
}

/// Twelve streams written down by turns, applied by the threads side by
/// side, keep each its own order.
#[test]
fn many_streams_keep_each_order() {
    let streams: Vec<Written> = (0..12)
        .map(|_| {
            (
                Arc::new(Stream::default()),
                Arc::new(Mutex::new(Vec::new())),
            )
        })
        .collect();
    for turn in 0..10 {
        for (stream, seen) in &streams {
            for number in 0..200 {
                let seen = Arc::clone(seen);
                stream.defer(move || {
                    seen.lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push(turn * 200 + number);
                });
            }
        }
    }
    for (stream, seen) in &streams {
        stream.settle();
        let seen = seen.lock().unwrap_or_else(PoisonError::into_inner);
        assert_eq!(*seen, (0..2000).collect::<Vec<_>>());
    }
}

/// Settling waits for a call a thread is still applying.
#[test]
fn settling_waits_for_the_call_being_applied() {
    let stream = Arc::new(Stream::default());
    let done = Arc::new(AtomicBool::new(false));
    let marked = Arc::clone(&done);
    stream.defer(move || {
        std::thread::sleep(Duration::from_millis(50));
        marked.store(true, Ordering::Release);
    });
    stream.settle();
    assert!(done.load(Ordering::Acquire));
}

/// Abandoning a stream waits for the call a thread is applying and drops
/// the calls behind it in its chunk, which are never applied.
#[test]
fn abandoning_drops_the_calls_behind_the_one_applied() {
    let stream = Arc::new(Stream::default());
    let (began, done) = (
        Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicBool::new(false)),
    );
    let (marked_began, marked_done) = (Arc::clone(&began), Arc::clone(&done));
    stream.defer(move || {
        marked_began.store(true, Ordering::Release);
        std::thread::sleep(Duration::from_millis(50));
        marked_done.store(true, Ordering::Release);
    });
    let seen = Arc::new(Mutex::new(Vec::new()));
    write_down(&stream, &seen, 20);
    stream.flush();
    while !began.load(Ordering::Acquire) {
        std::thread::yield_now();
    }
    stream.abandon();
    assert!(done.load(Ordering::Acquire));
    assert_eq!(*seen.lock().unwrap_or_else(PoisonError::into_inner), []);
}

/// The calls up to a submission's last are applied though the calls after
/// it are dropped, as a reset drops what no submission named.
#[test]
fn dropping_keeps_the_calls_submitted() {
    let stream = Arc::new(Stream::default());
    let (open, gate) = std::sync::mpsc::channel::<()>();
    stream.defer(move || {
        let _ = gate.recv();
    });
    let seen = Arc::new(Mutex::new(Vec::new()));
    write_down(&stream, &seen, 3);
    let last = Arc::clone(&seen);
    stream.defer_submitted(move || {
        last.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(100);
    });
    write_down(&stream, &seen, 5);
    stream.flush();
    write_down(&stream, &seen, 5);
    stream.drop_unsubmitted();
    let _ = open.send(());
    stream.settle();
    assert_eq!(
        *seen.lock().unwrap_or_else(PoisonError::into_inner),
        [0, 1, 2, 100]
    );
}

/// With chunks coming with their room and without, a list's calls are
/// applied in order across chunks handed over full, submissions and the
/// resets after them; with the room, a list at rest after a submission or
/// a reset holds an empty chunk with no room, and its next call takes one
/// with room for a whole chunk.
#[test]
fn chunks_with_room_keep_every_call_in_order() {
    let _turn = ORDER_TURN.lock().unwrap_or_else(PoisonError::into_inner);
    for room in [false, true] {
        super::force_room(Some(room));
        let stream = Arc::new(Stream::default());
        let seen = Arc::new(Mutex::new(Vec::new()));
        for recording in 0..20_u32 {
            for number in 0..700 {
                let seen = Arc::clone(&seen);
                stream.defer(move || {
                    seen.lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push(recording * 700 + number);
                });
            }
            stream.defer_submitted(|| {});
            stream.drop_unsubmitted();
            let front = super::locked(&stream.front);
            assert!(front.is_empty());
            assert!(!front.roomy(), "room {room}");
        }
        stream.defer(|| {});
        assert_eq!(super::locked(&stream.front).roomy(), room);
        stream.settle();
        let seen = seen.lock().unwrap_or_else(PoisonError::into_inner);
        assert_eq!(*seen, (0..14_000).collect::<Vec<_>>(), "room {room}");
    }
    super::force_room(None);
}

/// Catching up waits for the chunks handed over before it, held until
/// they may go, and not for calls written down after.
#[test]
fn catching_up_waits_for_the_calls_before() {
    let stream = Arc::new(Stream::default());
    let (open, gate) = std::sync::mpsc::channel::<()>();
    stream.defer(move || {
        let _ = gate.recv();
    });
    let seen = Arc::new(Mutex::new(Vec::new()));
    write_down(&stream, &seen, 2);
    stream.flush();
    let caught = Arc::new(AtomicBool::new(false));
    let waiting = {
        let (stream, caught) = (Arc::clone(&stream), Arc::clone(&caught));
        std::thread::spawn(move || {
            stream.wait_handed();
            caught.store(true, Ordering::Release);
        })
    };
    std::thread::sleep(Duration::from_millis(30));
    assert!(!caught.load(Ordering::Acquire), "held behind the gate");
    let (later, late_gate) = std::sync::mpsc::channel::<()>();
    stream.defer(move || {
        let _ = late_gate.recv();
    });
    let _ = open.send(());
    assert!(waiting.join().is_ok());
    assert!(caught.load(Ordering::Acquire));
    assert_eq!(*seen.lock().unwrap_or_else(PoisonError::into_inner), [0, 1]);
    let _ = later.send(());
    stream.settle();
}

/// A closure of each size, from none to many words, and one asking for
/// more than a word's alignment are each applied once, and dropped once
/// when their calls are dropped unapplied.
#[test]
fn closures_of_every_shape_are_applied_and_dropped_once() {
    #[repr(align(64))]
    struct Wide([u8; 64]);
    let stream = Arc::new(Stream::default());
    let applied = Arc::new(AtomicUsize::new(0));
    let alive = Arc::new(());
    let noted = || (Arc::clone(&applied), Arc::clone(&alive));
    let (count, held) = noted();
    stream.defer(move || {
        drop(held);
        count.fetch_add(1, Ordering::Relaxed);
    });
    let ((count, held), seven) = (noted(), [7_u8; 7]);
    stream.defer(move || {
        assert_eq!(seven, [7; 7]);
        drop(held);
        count.fetch_add(1, Ordering::Relaxed);
    });
    let ((count, held), nine) = (noted(), [9_u8; 9]);
    stream.defer(move || {
        assert_eq!(nine, [9; 9]);
        drop(held);
        count.fetch_add(1, Ordering::Relaxed);
    });
    let ((count, held), hundred) = (noted(), [100_u8; 100]);
    stream.defer(move || {
        assert_eq!(hundred, [100; 100]);
        drop(held);
        count.fetch_add(1, Ordering::Relaxed);
    });
    let ((count, held), many) = (noted(), [1_u8; 4000]);
    stream.defer(move || {
        assert_eq!(many, [1; 4000]);
        drop(held);
        count.fetch_add(1, Ordering::Relaxed);
    });
    let ((count, held), wide) = (noted(), Wide([3; 64]));
    stream.defer(move || {
        assert_eq!(wide.0[63], 3);
        drop(held);
        count.fetch_add(1, Ordering::Relaxed);
    });
    stream.settle();
    assert_eq!(applied.load(Ordering::Relaxed), 6);
    assert_eq!(Arc::strong_count(&alive), 1);
    for _ in 0..5 {
        let held = Arc::clone(&alive);
        stream.defer(move || drop(held));
    }
    stream.drop_unsubmitted();
    assert_eq!(Arc::strong_count(&alive), 1);
}

/// With `RAVANA_THIN`, a list binding a bake's pipeline waits until the
/// calls another list handed over before are applied, then is applied at
/// its calls, each counted so, until it binds another pipeline.
#[test]
fn a_bake_bind_waits_for_every_list_before_it() {
    use windows::Win32::Graphics::Direct3D12::{ID3D12GraphicsCommandList, ID3D12PipelineState};
    use windows::core::Interface;

    use crate::list::object::{List, make_list};
    use crate::list::state::set_pipeline;
    use crate::object::{Object, S_OK, release};
    use crate::pipeline::{Bytecode, GraphicsHead, Pipeline, create_graphics};

    if !super::THIN.on() || crate::host::host().is_none() {
        return;
    }
    let made = || {
        let mut list = std::ptr::null_mut();
        let id = ID3D12GraphicsCommandList::IID;
        assert_eq!(
            unsafe { make_list(0, false, &raw const id, &raw mut list) },
            S_OK
        );
        list
    };
    let (other, list) = (made(), made());
    let head = GraphicsHead {
        root: 0,
        stages: [Bytecode {
            at: std::ptr::null(),
            length: 0,
        }; 5],
    };
    let mut pipeline = std::ptr::null_mut();
    let id = ID3D12PipelineState::IID;
    let created = unsafe {
        create_graphics(
            std::ptr::null_mut(),
            &raw const head,
            &raw const id,
            &raw mut pipeline,
        )
    };
    assert_eq!(created, S_OK);
    super::TEST_BAKE.store(pipeline.addr(), Ordering::Relaxed);
    let (open, gate) = std::sync::mpsc::channel::<()>();
    let hold = move |_| {
        let _ = gate.recv();
    };
    unsafe { super::write(other, hold) };
    let applied = Arc::new(AtomicBool::new(false));
    let marked = Arc::clone(&applied);
    let mark = move |_| marked.store(true, Ordering::Release);
    unsafe { super::write(other, mark) };
    unsafe { super::send_written(other) };
    let bound = Arc::new(AtomicBool::new(false));
    let binding = {
        let (at, bake, bound) = (
            list.expose_provenance(),
            pipeline.expose_provenance(),
            Arc::clone(&bound),
        );
        std::thread::spawn(move || {
            let list = std::ptr::with_exposed_provenance_mut(at);
            let bake = std::ptr::with_exposed_provenance_mut(bake);
            unsafe { set_pipeline(list, bake) };
            bound.store(true, Ordering::Release);
        })
    };
    std::thread::sleep(Duration::from_millis(30));
    assert!(
        !bound.load(Ordering::Acquire),
        "the bind waits for the other list"
    );
    let _ = open.send(());
    assert!(binding.join().is_ok());
    assert!(
        applied.load(Ordering::Acquire),
        "the other list's call came first"
    );
    let at_once = Arc::new(AtomicBool::new(false));
    let noted = Arc::clone(&at_once);
    let counted = super::CALLS[2].load(Ordering::Relaxed);
    unsafe { super::write(list, move |_| noted.store(true, Ordering::Release)) };
    assert!(at_once.load(Ordering::Acquire), "applied at the call");
    assert!(
        super::CALLS[2].load(Ordering::Relaxed) > counted,
        "counted as applied at the call"
    );
    unsafe { set_pipeline(list, std::ptr::null_mut()) };
    assert!(
        !unsafe { Object::<List>::state(list) }
            .stream()
            .at_call
            .load(Ordering::Relaxed)
    );
    super::TEST_BAKE.store(0, Ordering::Relaxed);
    for object in [other, list] {
        assert_eq!(unsafe { release::<List>(object) }, 0);
    }
    assert_eq!(unsafe { release::<Pipeline>(pipeline) }, 0);
}

/// A thread times one list call in sixteen: of its first 32, the 16th and
/// the 32nd.
#[test]
fn one_call_in_sixteen_is_timed() {
    let timed = std::thread::spawn(|| (1..=32).filter(|_| super::timed_now()).count())
        .join()
        .unwrap();
    assert_eq!(timed, 2);
}

/// A thread's time inside list calls reaches the calls' totals in
/// nanoseconds, with the timed calls, once it holds eight stretches, and
/// what can hold a frame in whole microseconds, the rest kept for later.
#[test]
fn time_inside_reaches_the_totals_in_batches() {
    use ravana_core::held::{Held, read};

    let added = std::thread::spawn(|| {
        let before = [
            super::CALLS[0].load(Ordering::Relaxed),
            super::CALLS[1].load(Ordering::Relaxed),
            read()[Held::ListCalls as usize],
        ];
        for _ in 0..8 {
            super::hold_inside(1_300, 16);
        }
        [
            super::CALLS[0].load(Ordering::Relaxed) - before[0],
            super::CALLS[1].load(Ordering::Relaxed) - before[1],
            read()[Held::ListCalls as usize] - before[2],
        ]
    })
    .join()
    .unwrap();
    assert!(added[0] >= 128, "{added:?}");
    assert!(added[1] >= 10_400, "{added:?}");
    assert!(added[2] >= 10, "{added:?}");
}

/// A thread's calls applied at the call reach the calls' totals at once
/// and what can hold a frame in whole microseconds, the time under one
/// kept for its next: two calls of 600 nanoseconds give one.
#[test]
fn time_at_the_call_keeps_what_is_under_a_microsecond() {
    use ravana_core::held::{Held, read};

    let added = std::thread::spawn(|| {
        let before = [
            super::CALLS[2].load(Ordering::Relaxed),
            super::CALLS[3].load(Ordering::Relaxed),
            read()[Held::AtCall as usize],
        ];
        super::hold_at_call(600);
        super::hold_at_call(600);
        [
            super::CALLS[2].load(Ordering::Relaxed) - before[0],
            super::CALLS[3].load(Ordering::Relaxed) - before[1],
            read()[Held::AtCall as usize] - before[2],
        ]
    })
    .join()
    .unwrap();
    assert!(added[0] >= 2, "{added:?}");
    assert!(added[1] >= 1_200, "{added:?}");
    assert!(added[2] >= 1, "{added:?}");
}

/// A kind of call the costs test writes down.
fn kind_one() -> &'static str {
    "ravana_graphics::list::methods::draw::{{closure}}"
}

/// Another kind of call the costs test writes down.
fn kind_two() -> &'static str {
    "ravana_graphics::list::methods::copy::{{closure}}::{{closure}}"
}

/// A chunk applied with costs counts each call it applies under its kind,
/// and none it drops; the kinds come longest first by their trimmed names,
/// kinds of one name joined.
#[test]
fn applied_calls_are_counted_by_kind() {
    let mut chunk = Chunk::default();
    for _ in 0..3 {
        chunk.push(|| std::thread::sleep(Duration::from_micros(200)), kind_one);
    }
    for _ in 0..2 {
        chunk.push(|| {}, kind_two);
    }
    let mut costs: Vec<Cost> = Vec::new();
    assert_eq!(chunk.apply(|| false, Some(&mut costs)), (5, 0));
    let counted: Vec<(&str, u64)> = costs
        .iter()
        .map(|cost| ((cost.kind)(), cost.calls))
        .collect();
    assert_eq!(counted, vec![(kind_one(), 3), (kind_two(), 2)]);
    assert_eq!(trimmed(kind_one()), "list::methods::draw");
    assert_eq!(trimmed(kind_two()), "list::methods::copy");
    let doubled = [costs[0], costs[1], costs[0]];
    let told = top(&doubled, 1);
    assert_eq!(told.len(), 1);
    assert_eq!((told[0].0, told[0].1), ("list::methods::draw", 6));
    chunk.push(|| {}, kind_two);
    let mut none: Vec<Cost> = Vec::new();
    assert_eq!(chunk.apply(|| true, Some(&mut none)), (0, 1));
    assert!(none.is_empty());
}

/// The kind of core a thread runs on is told, a performance or an
/// efficiency core, never left untold where Windows reports its CPU sets.
#[test]
fn the_kind_of_core_is_told() {
    assert!(core_kind() < 2);
}

/// `RAVANA_THIN_THREADS` counts the threads where it is a count, from 1 to
/// 32; unset or not a count, the room the placement leaves them does, from
/// 8 to 32, sixteen on an i9-14900HX; with no room, 8. A PC of 12 logical
/// processors or fewer counted by them has half of them, 2 at the least:
/// 6 on six cores of two threads each, where the room gave 8 or more; 14
/// or more count by the room as before.
#[test]
fn the_threads_are_counted_by_the_switch_or_the_room_left() {
    assert_eq!(count_of(Some(12), Some(16), None), 12);
    assert_eq!(count_of(Some(0), Some(16), None), 1);
    assert_eq!(count_of(Some(99), None, None), 32);
    assert_eq!(count_of(Some(-3), Some(16), None), 16);
    assert_eq!(count_of(None, Some(16), None), 16);
    assert_eq!(count_of(None, Some(12), None), 12);
    assert_eq!(count_of(None, Some(4), None), 8);
    assert_eq!(count_of(None, Some(60), None), 32);
    assert_eq!(count_of(None, None, None), 8);
    for (logical, threads) in [(4, 2), (8, 4), (12, 6), (14, 16), (16, 16), (32, 16)] {
        assert_eq!(
            count_of(None, Some(16), Some(logical)),
            threads,
            "{logical}"
        );
    }
    assert_eq!(count_of(None, Some(6), Some(12)), 6);
    assert_eq!(count_of(None, Some(6), None), 8);
    assert_eq!(count_of(None, None, Some(2)), 2);
    assert_eq!(count_of(Some(10), Some(6), Some(12)), 10);
}

/// The calls each bench writer writes down.
const BENCH_CALLS: u32 = 200_000;

/// The calls a bench writer's list takes before it is closed, as the
/// game's busiest lists take.
const BENCH_PER_LIST: u32 = 400;

/// The words of the memory each bench writer works through beside its
/// calls, as the game's threads work through their own: 8 MiB.
const BENCH_GAME_WORDS: usize = 1 << 20;

/// The words of its memory a bench writer touches before each call.
const BENCH_TOUCHES: u32 = 24;

/// What a bench writer does before each call: `touches` words of `game`
/// stepped to in turn from `seed`, each added to, standing for the game's
/// own work between its calls; the seed for the next.
fn game_work(game: &mut [u64], seed: u64, touches: u32) -> u64 {
    let mut seed = seed;
    for _ in 0..touches {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        let at = usize::try_from(seed).unwrap_or(0) & (game.len() - 1);
        game[at] = game[at].wrapping_add(1);
    }
    seed
}

/// Eight writers' nanoseconds a call at the median, the lowest and the
/// highest, each writing [`BENCH_CALLS`] calls down into a stream of its
/// own, closed every [`BENCH_PER_LIST`], with `touches` words of its own
/// memory touched before each, the threads applying list calls taking them
/// as they come; `call` makes each call's closure from its number. With
/// `written` false the calls are not written and only the work is timed.
fn writers_cost<F: FnOnce() + Send + 'static>(
    touches: u32,
    written: bool,
    call: fn(u32) -> F,
) -> (f64, f64, f64) {
    let writers = 8;
    let met = Arc::new(std::sync::Barrier::new(writers));
    let threads: Vec<_> = (0..writers)
        .map(|writer| {
            let met = Arc::clone(&met);
            std::thread::spawn(move || {
                let stream = Arc::new(Stream::default());
                let mut game = vec![0_u64; BENCH_GAME_WORDS];
                let mut seed = 0x9E37_79B9_7F4A_7C15_u64 ^ (writer as u64 + 1);
                met.wait();
                let began = Instant::now();
                for number in 0..BENCH_CALLS {
                    seed = game_work(&mut game, seed, touches);
                    if !written {
                        continue;
                    }
                    stream.defer(call(number));
                    if number % BENCH_PER_LIST == BENCH_PER_LIST - 1 {
                        stream.flush();
                    }
                }
                let spent = began.elapsed();
                stream.settle();
                std::hint::black_box(&game);
                spent
            })
        })
        .collect();
    let mut each: Vec<f64> = threads
        .into_iter()
        .map(|thread| thread.join().unwrap().as_secs_f64() * 1e9 / f64::from(BENCH_CALLS))
        .collect();
    each.sort_by(f64::total_cmp);
    (each[each.len() / 2], each[0], each[each.len() - 1])
}

/// A call of 24 bytes, shaped as a draw's.
fn small_call(number: u32) -> impl FnOnce() + Send + 'static {
    let words = (number, 3_u32, 5_u32, 7_u32, 11_u32, 13_u32);
    move || {
        std::hint::black_box(words);
    }
}

/// A call of 48 bytes, a draw's with 24 more, as a call's entry is 24
/// bytes more than it needs.
fn larger_call(number: u32) -> impl FnOnce() + Send + 'static {
    let words = (number, 3_u32, 5_u32, 7_u32, 11_u32, 13_u32);
    let more = (number, 17_u32, 19_u32, 23_u32, 29_u32, 31_u32);
    move || {
        std::hint::black_box((words, more));
    }
}

/// The cost of writing calls down on the game's threads, a bench: with
/// `--ignored --nocapture` in release, eight threads each write 200,000
/// calls into a list of its own closed after every 400, the threads
/// applying list calls taking them as they come: the nanoseconds a call
/// took its writer at the median, with no other work and with 24 words of
/// the writer's own 8 MiB touched before each call, as the game's threads
/// work through their own memory between calls, that work timed alone and
/// taken away; for calls of 24 bytes, shaped as a draw's, and of 48. Beside
/// them, the same calls pushed into a chunk of one thread's own, with no
/// lock and no hand-over, and a lock taken and let go alone.
#[test]
#[ignore = "a bench: run with --ignored --nocapture, in release"]
#[expect(clippy::print_stdout, reason = "a bench tells its numbers")]
#[expect(
    clippy::cast_precision_loss,
    reason = "a bench's nanoseconds are far below 2^52"
)]
fn written_down_cost() {
    let quiet = writers_cost(0, true, small_call);
    let work = writers_cost(BENCH_TOUCHES, false, small_call);
    let busy = writers_cost(BENCH_TOUCHES, true, small_call);
    let larger = writers_cost(BENCH_TOUCHES, true, larger_call);
    let mut chunk = Chunk::default();
    let began = Instant::now();
    for number in 0..BENCH_CALLS {
        chunk.push(small_call(number), kind_one);
        if chunk.full() {
            chunk.discard();
        }
    }
    let alone = began.elapsed().as_nanos() as f64 / f64::from(BENCH_CALLS);
    let lock = Mutex::new(0_u32);
    let began = Instant::now();
    for number in 0..BENCH_CALLS {
        *super::locked(&lock) = number;
    }
    let locking = began.elapsed().as_nanos() as f64 / f64::from(BENCH_CALLS);
    println!(
        "written down, 8 writers, ns a call at the median (lowest to highest): quiet {:.1} ({:.1} to {:.1}); amid their own work {:.1} for 24 bytes and {:.1} for 48, the work alone {:.1} taken away; pushed into a chunk of its own {alone:.1}; a lock alone {locking:.1}",
        quiet.0,
        quiet.1,
        quiet.2,
        busy.0 - work.0,
        larger.0 - work.0,
        work.0,
    );
}

/// Lists handed over while the threads look at the empty line and while
/// they sleep are all applied, with the looks and without: eight writers
/// each hand over 300 lists of one call, pausing between some for longer
/// than a look, and every call is applied, each writer's settle returning.
#[test]
fn hand_overs_reach_a_thread_looking_or_asleep() {
    let _turn = ORDER_TURN.lock().unwrap_or_else(PoisonError::into_inner);
    for look in [0, 30] {
        super::force_look(Some(look));
        let applied = Arc::new(AtomicUsize::new(0));
        let writers: Vec<_> = (0..8_u32)
            .map(|writer| {
                let applied = Arc::clone(&applied);
                std::thread::spawn(move || {
                    let stream = Arc::new(Stream::default());
                    for list in 0..300_u32 {
                        let applied = Arc::clone(&applied);
                        stream.defer(move || {
                            applied.fetch_add(1, Ordering::Relaxed);
                        });
                        stream.flush();
                        if (list + writer).is_multiple_of(37) {
                            std::thread::sleep(Duration::from_micros(100));
                        }
                    }
                    stream.settle();
                })
            })
            .collect();
        for writer in writers {
            writer.join().unwrap();
        }
        assert_eq!(applied.load(Ordering::Relaxed), 8 * 300, "looks {look}");
    }
    super::force_look(None);
}

/// The lists each game-shaped bench writer records into in turn.
const BENCH_LISTS: usize = 4;

/// The calls of the game-shaped bench's small lists, as most of the
/// game's lists take few.
const BENCH_SMALL_LIST: u32 = 24;

/// Eight writers' nanoseconds a call at the median, each recording
/// [`BENCH_CALLS`] calls of 24 bytes in lists of `per_list` as the game
/// records them, a list reset, its calls written down with `touches`
/// words of its own memory touched before each, closed and submitted, in
/// turn over [`BENCH_LISTS`] lists of its own; with the processor
/// milliseconds the threads applying list calls had meanwhile. With
/// `written` false nothing is written and only the work is timed.
fn game_writers_cost(per_list: u32, touches: u32, written: bool) -> (f64, f64) {
    let writers = 8;
    let _ = super::take_processor_ms();
    let met = Arc::new(std::sync::Barrier::new(writers));
    let threads: Vec<_> = (0..writers)
        .map(|writer| {
            let met = Arc::clone(&met);
            std::thread::spawn(move || {
                let lists: Vec<Arc<Stream>> = (0..BENCH_LISTS)
                    .map(|_| Arc::new(Stream::default()))
                    .collect();
                let mut game = vec![0_u64; BENCH_GAME_WORDS];
                let mut seed = 0x9E37_79B9_7F4A_7C15_u64 ^ (writer as u64 + 1);
                met.wait();
                let began = Instant::now();
                for recording in 0..BENCH_CALLS / per_list {
                    let list = &lists[usize::try_from(recording).unwrap_or(0) % BENCH_LISTS];
                    if written {
                        list.drop_unsubmitted();
                    }
                    for number in 0..per_list {
                        seed = game_work(&mut game, seed, touches);
                        if written {
                            list.defer(small_call(number));
                        }
                    }
                    if written {
                        list.flush();
                        list.defer_submitted(|| {});
                    }
                }
                let spent = began.elapsed();
                for list in &lists {
                    list.settle();
                }
                std::hint::black_box(&game);
                spent
            })
        })
        .collect();
    let mut each: Vec<f64> = threads
        .into_iter()
        .map(|thread| thread.join().unwrap().as_secs_f64() * 1e9 / f64::from(BENCH_CALLS))
        .collect();
    each.sort_by(f64::total_cmp);
    (each[each.len() / 2], super::take_processor_ms())
}

/// The cost of the game's recordings to its threads by the chunks' room
/// and the threads' looks at the empty line, a bench: with `--ignored
/// --nocapture` in release, [`game_writers_cost`] for lists of
/// [`BENCH_SMALL_LIST`] calls and of [`BENCH_PER_LIST`], each call after
/// [`BENCH_TOUCHES`] words of the writer's own work, with neither, with
/// chunks coming with their room, and with both, the threads looking for
/// 30 microseconds before they sleep, five rounds of each in turn: the
/// nanoseconds a call took its writer at the median round of each way,
/// the work alone taken away, and the processor milliseconds the threads
/// applying the calls had.
#[test]
#[ignore = "a bench: run with --ignored --nocapture, in release"]
#[expect(clippy::print_stdout, reason = "a bench tells its numbers")]
fn game_recordings_cost() {
    let _turn = ORDER_TURN.lock().unwrap_or_else(PoisonError::into_inner);
    let ways = [(false, 0), (true, 0), (true, 30)];
    for per_list in [BENCH_SMALL_LIST, BENCH_PER_LIST] {
        let work = game_writers_cost(per_list, BENCH_TOUCHES, false).0;
        let mut taken: Vec<Vec<(f64, f64)>> = vec![Vec::new(); ways.len()];
        for _ in 0..5 {
            for (way, &(room, look)) in ways.iter().enumerate() {
                super::force_room(Some(room));
                super::force_look(Some(look));
                taken[way].push(game_writers_cost(per_list, BENCH_TOUCHES, true));
            }
        }
        super::force_room(None);
        super::force_look(None);
        for (&(room, look), times) in ways.iter().zip(&mut taken) {
            times.sort_by(|a, b| a.0.total_cmp(&b.0));
            let (call, processor) = times[times.len() / 2];
            let calls: Vec<String> = times
                .iter()
                .map(|time| format!("{:.1}", time.0 - work))
                .collect();
            println!(
                "game-shaped recordings of {per_list} calls a list, room {room}, looks {look} us: {:.1} ns a call at the median round past {work:.1} of work ({}), the list threads {processor:.0} ms on a processor",
                call - work,
                calls.join(" ")
            );
        }
    }
}

/// With every thread applying a stream recorded ahead of eight chunks,
/// each held in its first, and a stream holding a submitted recording
/// handed over then: with streams put back for those due, a thread takes
/// the submitted one at its next chunk's start, before any stream recorded
/// ahead is done; without, it waits until one is. Each stream's calls run
/// in their order either way.
#[test]
fn a_submitted_stream_goes_between_chunks_of_streams_recorded_ahead() {
    let _turn = ORDER_TURN.lock().unwrap_or_else(PoisonError::into_inner);
    let mut done_first = Vec::new();
    for yielding in [true, false] {
        super::force_due_first(Some(true));
        super::force_yield_to_due(Some(yielding));
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        let hold = super::hold_every_thread();
        let threads = super::threads();
        let (entered, finished) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let ahead: Vec<Written> = (0..threads)
            .map(|_| {
                let (stream, seen) = (Arc::new(Stream::default()), Arc::default());
                let (shut, came) = (Arc::clone(&gate), Arc::clone(&entered));
                stream.defer(move || {
                    came.fetch_add(1, Ordering::SeqCst);
                    wait_gate(&shut);
                });
                stream.flush();
                for chunk in 0..7_u32 {
                    let seen: Arc<Mutex<Vec<u32>>> = Arc::clone(&seen);
                    stream.defer(move || {
                        std::thread::sleep(Duration::from_millis(2));
                        seen.lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .push(chunk);
                    });
                    if chunk == 6 {
                        let done = Arc::clone(&finished);
                        stream.defer(move || {
                            done.fetch_add(1, Ordering::SeqCst);
                        });
                    }
                    stream.flush();
                }
                (stream, seen)
            })
            .collect();
        hold.release();
        let started = Instant::now();
        while entered.load(Ordering::SeqCst) < threads && started.elapsed() < Duration::from_secs(5)
        {
            std::thread::sleep(Duration::from_millis(1));
        }
        let submitted = Arc::new(Stream::default());
        let at_submission = Arc::new(AtomicUsize::new(usize::MAX));
        let (seen_done, mark) = (Arc::clone(&finished), Arc::clone(&at_submission));
        submitted.defer_submitted(move || {
            mark.store(seen_done.load(Ordering::SeqCst), Ordering::SeqCst);
        });
        open_gate(&gate);
        submitted.settle();
        done_first.push(at_submission.load(Ordering::SeqCst));
        for (stream, seen) in &ahead {
            stream.settle();
            let seen = seen.lock().unwrap_or_else(PoisonError::into_inner);
            assert_eq!(*seen, [0, 1, 2, 3, 4, 5, 6]);
        }
    }
    super::force_yield_to_due(None);
    super::force_due_first(None);
    assert_eq!(done_first[0], 0);
    assert!(done_first[1] > 0, "{done_first:?}");
}

/// Keeps the thread busy for `micros` microseconds, as a list call's
/// work does.
fn busy_for(micros: u64) {
    let until = Instant::now() + Duration::from_micros(micros);
    while Instant::now() < until {
        std::hint::spin_loop();
    }
}

/// Bench of a submitted list's wait for a thread while every thread
/// applies lists recorded ahead, two for each thread, each of eight chunks
/// of 125 calls of 8 microseconds, a millisecond a chunk: nine rounds with
/// lists put back for those due and nine without, by turns, streams due
/// first; the medians of the milliseconds from the submitted list's
/// hand-over to its call's run.
#[test]
#[ignore = "a bench: run with --ignored --nocapture, in release"]
#[expect(clippy::print_stdout, reason = "a bench tells its figures")]
fn a_submitted_list_waits_behind_lists_recorded_ahead() {
    let _turn = ORDER_TURN.lock().unwrap_or_else(PoisonError::into_inner);
    super::force_due_first(Some(true));
    let mut waited: [Vec<f64>; 2] = Default::default();
    for _ in 0..9 {
        for (slot, yielding) in [false, true].into_iter().enumerate() {
            super::force_yield_to_due(Some(yielding));
            let hold = super::hold_every_thread();
            let threads = super::threads();
            let entered = Arc::new(AtomicUsize::new(0));
            let ahead: Vec<Arc<Stream>> = (0..2 * threads)
                .map(|_| {
                    let stream = Arc::new(Stream::default());
                    let came = Arc::clone(&entered);
                    stream.defer(move || {
                        came.fetch_add(1, Ordering::SeqCst);
                    });
                    for _ in 0..8 {
                        for _ in 0..125 {
                            stream.defer(|| busy_for(8));
                        }
                        stream.flush();
                    }
                    stream
                })
                .collect();
            hold.release();
            let started = Instant::now();
            while entered.load(Ordering::SeqCst) < threads
                && started.elapsed() < Duration::from_secs(5)
            {
                std::thread::sleep(Duration::from_micros(100));
            }
            let ran = Arc::new(AtomicBool::new(false));
            let mark = Arc::clone(&ran);
            let submitted = Arc::new(Stream::default());
            let handed = Instant::now();
            submitted.defer_submitted(move || mark.store(true, Ordering::Release));
            while !ran.load(Ordering::Acquire) && handed.elapsed() < Duration::from_secs(10) {
                std::hint::spin_loop();
            }
            waited[slot].push(handed.elapsed().as_secs_f64() * 1000.0);
            submitted.settle();
            for stream in &ahead {
                stream.settle();
            }
        }
    }
    super::force_yield_to_due(None);
    super::force_due_first(None);
    for (slot, told) in ["applied whole once taken", "put back for those due"]
        .into_iter()
        .enumerate()
    {
        let mut times = waited[slot].clone();
        times.sort_by(f64::total_cmp);
        println!(
            "a submitted list behind lists recorded ahead, lists {told}: its call ran after {:.2} ms (median of {:?})",
            times[times.len() / 2],
            waited[slot]
                .iter()
                .map(|ms| (ms * 100.0).round() / 100.0)
                .collect::<Vec<f64>>()
        );
    }
}

/// Bench of a submission whose lists are of uneven length, all handed over
/// while every thread is held: two short lists for each thread, a chunk
/// of 125 calls of 8 microseconds each, then one long one of eight such
/// chunks; nine rounds, streams due first: the median of the milliseconds
/// from the threads' release until every list is applied, as
/// `RAVANA_THIN_DUE_LARGEST` has the threads take them.
#[test]
#[ignore = "a bench: run with --ignored --nocapture, in release"]
#[expect(clippy::print_stdout, reason = "a bench tells its figures")]
fn a_submission_of_uneven_lists_is_applied() {
    let _turn = ORDER_TURN.lock().unwrap_or_else(PoisonError::into_inner);
    super::force_due_first(Some(true));
    let mut took = Vec::new();
    for _ in 0..9 {
        let hold = super::hold_every_thread();
        let threads = super::threads();
        let lists: Vec<Arc<Stream>> = (0..=2 * threads)
            .map(|list| {
                let stream = Arc::new(Stream::default());
                let chunks = if list == 2 * threads { 8 } else { 1 };
                for chunk in 0..chunks {
                    for _ in 0..124 {
                        stream.defer(|| busy_for(8));
                    }
                    if chunk + 1 == chunks {
                        stream.defer_submitted(|| busy_for(8));
                    } else {
                        stream.defer(|| busy_for(8));
                        stream.flush();
                    }
                }
                stream
            })
            .collect();
        let released = Instant::now();
        hold.release();
        for stream in &lists {
            stream.settle();
        }
        took.push(released.elapsed().as_secs_f64() * 1000.0);
    }
    super::force_due_first(None);
    let mut sorted = took.clone();
    sorted.sort_by(f64::total_cmp);
    println!(
        "a submission of uneven lists, the largest first: {}: applied after {:.2} ms (median of {:?})",
        super::DUE_LARGEST.on(),
        sorted[sorted.len() / 2],
        took.iter()
            .map(|ms| (ms * 100.0).round() / 100.0)
            .collect::<Vec<f64>>()
    );
}
