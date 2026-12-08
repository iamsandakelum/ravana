//! The order between the host's two queues, with values of our own: what
//! submissions reach and when they meet, and what a run waits behind.

use super::{Order, Reach, Why, placed};
use crate::host::HostQueue;

/// A reach of `textures` and `memory`.
fn reach(textures: &[usize], memory: &[(u64, u64)]) -> Reach {
    Reach::new(textures.to_vec(), memory.to_vec())
}

/// A reach's memory is sorted and joined where ranges touch or overlap,
/// empty ranges left out, and its textures each kept once; two reaches meet
/// on a texture both name or memory both reach, not on ranges that only
/// touch or on nothing shared.
#[test]
fn reaches_join_and_meet() {
    let joined = reach(
        &[9, 3, 9],
        &[(40, 50), (0, 10), (10, 20), (45, 60), (70, 70)],
    );
    assert_eq!(joined, reach(&[3, 9], &[(0, 20), (40, 60)]));
    assert!(joined.meets(&reach(&[9], &[])));
    assert!(joined.meets(&reach(&[], &[(59, 61)])));
    assert!(!joined.meets(&reach(&[4], &[(20, 40), (60, 70)])));
    assert!(!joined.meets(&Reach::default()));
}

/// A run the line routed to the second queue goes to the main queue while
/// it holds ray-tracing structure work, and stays where it was routed
/// without; two runs holding structure work meet whatever else they reach,
/// so a main run holding some goes behind an unfinished second-queue
/// submission holding some, and one holding none does not.
#[test]
fn structure_work_keeps_one_order() {
    let plain = reach(&[1], &[(0, 16)]);
    let built = reach(&[], &[]).with_structures();
    assert!(built.holds_structures() && !plain.holds_structures());
    assert_eq!(placed(HostQueue::Second, &plain), HostQueue::Second);
    assert_eq!(placed(HostQueue::Second, &built), HostQueue::Main);
    assert_eq!(placed(HostQueue::Main, &built), HostQueue::Main);
    assert!(built.meets(&reach(&[9], &[(100, 200)]).with_structures()));
    assert!(!built.meets(&plain));
    let mut order = Order::default();
    order.sent(
        0x300,
        20,
        HostQueue::Second,
        reach(&[], &[]).with_structures(),
    );
    assert_eq!(
        order.behind((10, 15), HostQueue::Main, 0x400, &built),
        (20, Some(Why::Met))
    );
    assert_eq!(
        order.behind((10, 15), HostQueue::Main, 0x400, &plain),
        (0, None)
    );
}

/// A run to the second queue waits behind the main queue's last submission
/// not yet finished; a run to the main queue behind the newest second-queue
/// submission it meets that the card may still run, not one it does not
/// meet nor one finished; nothing at all before anything was sent.
#[test]
fn runs_wait_behind_what_they_meet() {
    let mut order = Order::default();
    let (title, other) = (0x100, 0x200);
    let texture = reach(&[7], &[]);
    assert_eq!(
        order.behind((0, 0), HostQueue::Main, title, &texture),
        (0, None)
    );
    assert_eq!(
        order.behind((3, 5), HostQueue::Second, title, &texture),
        (5, Some(Why::Before))
    );
    assert_eq!(
        order.behind((5, 5), HostQueue::Second, title, &texture),
        (0, None)
    );
    order.sent(other, 10, HostQueue::Second, reach(&[7], &[(0, 64)]));
    order.sent(other, 12, HostQueue::Second, reach(&[8], &[(100, 164)]));
    assert_eq!(
        order.behind((5, 9), HostQueue::Main, title, &texture),
        (10, Some(Why::Met))
    );
    assert_eq!(
        order.behind((5, 9), HostQueue::Main, title, &reach(&[], &[(120, 130)])),
        (12, Some(Why::Met))
    );
    assert_eq!(
        order.behind((5, 9), HostQueue::Main, title, &reach(&[1], &[(64, 100)])),
        (0, None)
    );
    assert_eq!(
        order.behind((10, 9), HostQueue::Main, title, &texture),
        (0, None)
    );
}

/// A game queue's run goes behind its own last run where that went to the
/// other queue, and a run to the main queue behind the second-queue
/// submission a memory wait its game queue passed relies on, once, as
/// long as the card may still run it; a wait passed for a submission the
/// order does not hold, or none, is not kept.
#[test]
fn game_queues_keep_their_order() {
    let mut order = Order::default();
    let (title, other) = (0x300, 0x400);
    let nothing = Reach::default();
    order.sent(title, 20, HostQueue::Second, nothing.clone());
    assert_eq!(
        order.behind((15, 18), HostQueue::Main, title, &nothing),
        (20, Some(Why::Queue))
    );
    order.sent(title, 21, HostQueue::Main, nothing.clone());
    order.sent(other, 22, HostQueue::Second, nothing.clone());
    order.passed(title, 22);
    order.passed(title, 99);
    order.passed(other, 0);
    assert_eq!(
        order.behind((15, 21), HostQueue::Main, title, &nothing),
        (22, Some(Why::Passed))
    );
    assert_eq!(
        order.behind((15, 21), HostQueue::Main, title, &nothing),
        (0, None)
    );
    order.passed(title, 22);
    assert_eq!(
        order.behind((22, 21), HostQueue::Main, title, &nothing),
        (0, None)
    );
}
