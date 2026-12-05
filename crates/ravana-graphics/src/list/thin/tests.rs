//! The streams of list calls: each applies its calls in the order they
//! were written down, many streams side by side keep each its own order,
//! and settling waits for a call a thread is still applying.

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
