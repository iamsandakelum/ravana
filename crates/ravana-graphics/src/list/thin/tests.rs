//! The streams of list calls: each applies its calls in the order they
//! were written down, many streams side by side keep each its own order,
//! settling waits for a call a thread is still applying, abandoning drops
//! the calls behind it, and dropping what no submission named keeps the
//! calls of submitted recordings.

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
