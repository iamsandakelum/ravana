//! The host's second queue beside the main one, on WARP and the card: one
//! count of submissions across both queues, finished only as far as both
//! ran, and a queue put behind the other's submissions.

use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::{D3D12_FENCE_FLAG_NONE, ID3D12Fence};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter1, IDXGIFactory4,
};

use crate::host::{Host, HostQueue};

/// Hosts with a second queue on WARP and on the card when there is one.
fn hosts() -> Vec<Host> {
    let factory: Option<IDXGIFactory4> =
        unsafe { CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)) }.ok();
    let warp: Option<IDXGIAdapter1> =
        factory.and_then(|factory| unsafe { factory.EnumWarpAdapter() }.ok());
    let card = crate::adapter::chosen().map(|card| card.adapter);
    let hosts: Vec<Host> = [warp, card]
        .into_iter()
        .flatten()
        .filter_map(|adapter| Host::with_queues(Some(&adapter), true).ok())
        .collect();
    assert!(hosts.iter().all(Host::has_second));
    hosts
}

/// A fence of `host`'s device at 0, to hold a queue with.
fn gate(host: &Host) -> ID3D12Fence {
    unsafe { host.device().CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap()
}

/// Whether `done` comes within a second, looked at every millisecond.
fn within_a_second(done: impl Fn() -> bool) -> bool {
    let until = Instant::now() + Duration::from_secs(1);
    while Instant::now() < until {
        if done() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    done()
}

/// One count of submissions runs across both queues, and the host counts
/// as finished only what both ran: a submission held on the second queue
/// keeps itself and every later one unfinished, those the main queue ran
/// among them, until it runs; then all are.
#[test]
fn finished_is_what_both_queues_ran() {
    for host in hosts() {
        let gate = gate(&host);
        unsafe { host.queue_on(HostQueue::Second).Wait(&gate, 1) }.unwrap();
        let held = host.signal_next_on(HostQueue::Second).unwrap();
        let after = host.signal_next_on(HostQueue::Main).unwrap();
        assert_eq!(after, held + 1);
        assert_eq!(
            (
                host.last_on(HostQueue::Second),
                host.last_on(HostQueue::Main)
            ),
            (held, after)
        );
        assert!(within_a_second(
            || host.completed_on(HostQueue::Main) >= after
        ));
        assert!(host.finished() < held);
        unsafe { gate.Signal(1) }.unwrap();
        assert!(within_a_second(|| host.finished() >= after));
    }
}

/// A queue put behind the other's submission runs nothing sent after the
/// wait until that one ran; no second wait is put for as much, nor one
/// for what ran.
#[test]
fn a_queue_waits_for_the_other() {
    for host in hosts() {
        let gate = gate(&host);
        unsafe { host.queue_on(HostQueue::Second).Wait(&gate, 1) }.unwrap();
        let held = host.signal_next_on(HostQueue::Second).unwrap();
        assert!(host.order(HostQueue::Main, held));
        assert!(!host.order(HostQueue::Main, held));
        let behind = host.signal_next_on(HostQueue::Main).unwrap();
        std::thread::sleep(Duration::from_millis(50));
        assert!(host.completed_on(HostQueue::Main) < behind);
        unsafe { gate.Signal(1) }.unwrap();
        assert!(within_a_second(
            || host.completed_on(HostQueue::Main) >= behind
        ));
        let ran = host.signal_next_on(HostQueue::Second).unwrap();
        assert!(within_a_second(|| host.finished() >= ran));
        assert!(!host.order(HostQueue::Main, ran));
    }
}
