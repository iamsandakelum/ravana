//! The streams of list calls: each applies its calls in the order they
//! were written down, many streams side by side keep each its own order,
//! settling waits for a call a thread is still applying, abandoning drops
//! the calls behind it, dropping what no submission named keeps the calls
//! of submitted recordings, catching up waits only for the calls written
//! down before, and a bake's bind waits for every list's calls before it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use super::Stream;

/// A stream and what its calls added as they were applied.
type Written = (Arc<Stream>, Arc<Mutex<Vec<u32>>>);

/// The calls `count` writes down on `stream`, each adding its number to
/// `seen` as it is applied.
fn write_down(stream: &Arc<Stream>, seen: &Arc<Mutex<Vec<u32>>>, count: u32) {
    for number in 0..count {
        let seen = Arc::clone(seen);
        stream.defer(Box::new(move || {
            seen.lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(number);
        }));
    }
}

/// A stream applies 200 calls in the order they were written down.
#[test]
fn streams_apply_their_calls_in_order() {
    let stream = Arc::new(Stream::default());
    let seen = Arc::new(Mutex::new(Vec::new()));
    write_down(&stream, &seen, 200);
    stream.settle();
    let seen = seen.lock().unwrap_or_else(PoisonError::into_inner);
    assert_eq!(*seen, (0..200).collect::<Vec<_>>());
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
            for number in 0..20 {
                let seen = Arc::clone(seen);
                stream.defer(Box::new(move || {
                    seen.lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push(turn * 20 + number);
                }));
            }
        }
    }
    for (stream, seen) in &streams {
        stream.settle();
        let seen = seen.lock().unwrap_or_else(PoisonError::into_inner);
        assert_eq!(*seen, (0..200).collect::<Vec<_>>());
    }
}

/// Settling waits for a call a thread is still applying.
#[test]
fn settling_waits_for_the_call_being_applied() {
    let stream = Arc::new(Stream::default());
    let done = Arc::new(AtomicBool::new(false));
    let marked = Arc::clone(&done);
    stream.defer(Box::new(move || {
        std::thread::sleep(Duration::from_millis(50));
        marked.store(true, Ordering::Release);
    }));
    stream.settle();
    assert!(done.load(Ordering::Acquire));
}

/// Abandoning a stream waits for the call a thread is applying and drops
/// the calls behind it, which are never applied.
#[test]
fn abandoning_drops_the_calls_behind_the_one_applied() {
    let stream = Arc::new(Stream::default());
    let (began, done) = (
        Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicBool::new(false)),
    );
    let (marked_began, marked_done) = (Arc::clone(&began), Arc::clone(&done));
    stream.defer(Box::new(move || {
        marked_began.store(true, Ordering::Release);
        std::thread::sleep(Duration::from_millis(50));
        marked_done.store(true, Ordering::Release);
    }));
    let seen = Arc::new(Mutex::new(Vec::new()));
    write_down(&stream, &seen, 20);
    while !began.load(Ordering::Acquire) {
        std::thread::yield_now();
    }
    stream.abandon();
    assert!(done.load(Ordering::Acquire));
    stream.settle();
    assert_eq!(*seen.lock().unwrap_or_else(PoisonError::into_inner), []);
}

/// The calls up to a submission's last are applied though the calls after
/// it are dropped, as a reset drops what no submission named.
#[test]
fn dropping_keeps_the_calls_submitted() {
    let stream = Arc::new(Stream::default());
    let (open, gate) = std::sync::mpsc::channel::<()>();
    stream.defer(Box::new(move || {
        let _ = gate.recv();
    }));
    let seen = Arc::new(Mutex::new(Vec::new()));
    write_down(&stream, &seen, 3);
    let last = Arc::clone(&seen);
    stream.defer_submitted(Box::new(move || {
        last.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(100);
    }));
    write_down(&stream, &seen, 5);
    stream.drop_unsubmitted();
    let _ = open.send(());
    stream.settle();
    assert_eq!(
        *seen.lock().unwrap_or_else(PoisonError::into_inner),
        [0, 1, 2, 100]
    );
}

/// Catching up waits for the calls written down before it, held until
/// they may go, and not for one written down after.
#[test]
fn catching_up_waits_for_the_calls_before() {
    let stream = Arc::new(Stream::default());
    let (open, gate) = std::sync::mpsc::channel::<()>();
    stream.defer(Box::new(move || {
        let _ = gate.recv();
    }));
    let seen = Arc::new(Mutex::new(Vec::new()));
    write_down(&stream, &seen, 2);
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
    stream.defer(Box::new(move || {
        let _ = late_gate.recv();
    }));
    let _ = open.send(());
    assert!(waiting.join().is_ok());
    assert!(caught.load(Ordering::Acquire));
    assert_eq!(*seen.lock().unwrap_or_else(PoisonError::into_inner), [0, 1]);
    let _ = later.send(());
    stream.settle();
}

/// With `RAVANA_THIN`, a list binding a bake's pipeline waits until the
/// calls another list wrote down before are applied, then is applied at
/// its calls, until it binds another pipeline.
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
    unsafe { super::write(list, move |_| noted.store(true, Ordering::Release)) };
    assert!(at_once.load(Ordering::Acquire), "applied at the call");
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
