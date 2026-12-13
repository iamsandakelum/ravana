//! The streams of list calls: each applies its calls in the order they
//! were written down, chunk after chunk, many streams side by side keep
//! each its own order, settling waits for a call a thread is still
//! applying, abandoning drops the calls behind it, dropping what no
//! submission named keeps the calls of submitted recordings, catching up
//! waits only for the chunks handed over before, a bake's bind waits for
//! every list's calls before it, and closures of every size and alignment
//! are applied and dropped once; the kind of core a thread runs on is
//! told; the threads are counted by the switch where set, else by the
//! room the run's placement leaves them, eight at least.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use super::{Chunk, Cost, Stream, core_kind, count_of, top, trimmed};

/// A stream and what its calls added as they were applied.
type Written = (Arc<Stream>, Arc<Mutex<Vec<u32>>>);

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
/// 8 to 32, sixteen on an i9-14900HX; with no room, 8.
#[test]
fn the_threads_are_counted_by_the_switch_or_the_room_left() {
    assert_eq!(count_of(Some(12), Some(16)), 12);
    assert_eq!(count_of(Some(0), Some(16)), 1);
    assert_eq!(count_of(Some(99), None), 32);
    assert_eq!(count_of(Some(-3), Some(16)), 16);
    assert_eq!(count_of(None, Some(16)), 16);
    assert_eq!(count_of(None, Some(12)), 12);
    assert_eq!(count_of(None, Some(4)), 8);
    assert_eq!(count_of(None, Some(60)), 32);
    assert_eq!(count_of(None, None), 8);
}
