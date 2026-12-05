//! Spec 03's joined parts as the line's thread takes them, on the card:
//! the jobs are made here and done on the test's thread, with flights on
//! for it.

use std::sync::PoisonError;
use std::sync::atomic::Ordering;
use std::time::Instant;

use windows::Win32::Graphics::Direct3D12::ID3D12Fence;
use windows::core::Interface;

use super::{FenceHold, LineJob, LineWork, UNDONE, Work};
use crate::host::Host;
use crate::list::flights;
use crate::list::handoff::{Run, Side};
use crate::list::host::HostList;

/// A submission of `count` empty lists on `host`.
fn empty_run(host: &Host, count: usize) -> Run {
    let sides = (0..count)
        .map(|_| {
            let mut list = HostList::fresh(host).unwrap();
            assert!(list.close().is_ok());
            Side {
                host: list,
                uploads: Vec::new(),
            }
        })
        .collect();
    Run {
        sides,
        order: (0..count).collect(),
    }
}

/// On the card with flights on for this thread: a queue's submission of
/// two lists takes along its signal, a wait for the fence at the value
/// that signal sets, and its next submission, which begins third in the
/// joined order; it takes nothing of another queue, and no part past the
/// most. Done while the relay is held from landing, the fence keeps its
/// value until the joined parts have landed, then takes the signal's. The
/// card itself is never held: other tests' work on the host's queue, with
/// the queue's lock taken while they wait for the card, would stop this
/// one's sending.
#[test]
fn a_submission_takes_along_what_follows_it() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    flights::force(true);
    let mut fence = std::ptr::null_mut();
    let id = ID3D12Fence::IID;
    let made =
        unsafe { crate::fence::create(std::ptr::null_mut(), 1, 0, &raw const id, &raw mut fence) };
    assert_eq!(made, crate::object::S_OK);
    let held = unsafe { FenceHold::take(fence) };
    let mut job = LineJob::new(1, Work::Run(empty_run(host, 2)));
    let signal = Work::Signal {
        fence: held.clone(),
        value: 7,
    };
    let wait = Work::Fence {
        fence: held.clone(),
        value: 7,
        put: Instant::now(),
    };
    let taken = [
        job.take_along(LineJob::new(1, signal)).ok(),
        job.take_along(LineJob::new(1, wait)).ok(),
        job.take_along(LineJob::new(1, Work::Run(empty_run(host, 1))))
            .ok(),
    ];
    let other = job
        .take_along(LineJob::new(2, Work::Run(empty_run(host, 1))))
        .is_err();
    let parts = match &job.work {
        Work::Joined { parts, .. } => parts.clone(),
        _ => Vec::new(),
    };
    let past_most = job.work.takes(&Work::Run(empty_run(host, 1)), (2, 48));
    flights::hold_relay(true);
    UNDONE.fetch_add(2, Ordering::AcqRel);
    job.run(false);
    let while_held = held.value();
    flights::hold_relay(false);
    flights::drain();
    flights::force(false);
    let landed = held.value();
    drop(held);
    unsafe { crate::fence::let_go(fence) };
    assert_eq!(taken, [Some(false), Some(false), Some(true)]);
    assert!(other, "another queue's submission was taken along");
    assert_eq!(parts, [2]);
    assert!(!past_most, "a part past the most of two was taken along");
    assert_eq!((while_held, landed), (1, 7));
}
