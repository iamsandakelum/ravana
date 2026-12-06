//! Title copies joined end to end, and resets ahead of the card, with
//! values of our own.

use std::sync::PoisonError;
use std::sync::atomic::Ordering;

use super::{EARLY_EVER, HostList, Step, UNFINISHED, UNSENT, WAITED, goes_on};

/// A copy goes on from the one before only when both its ends do and the
/// two as one read none of the bytes they write.
#[test]
fn copies_go_on_only_end_to_end_and_apart() {
    assert!(goes_on((1000, 5000, 16), (1016, 5016, 32)));
    assert!(goes_on((5000, 1000, 16), (5016, 1016, 32)));
    assert!(!goes_on((1000, 5000, 16), (1020, 5016, 32)));
    assert!(!goes_on((1000, 5000, 16), (1016, 5020, 32)));
    assert!(!goes_on((1000, 5000, 16), (1000, 5000, 16)));
    assert!(!goes_on((1000, 1016, 16), (1016, 1032, 16)));
    assert!(!goes_on((1016, 1000, 16), (1032, 1016, 16)));
    assert!(goes_on((1000, 1032, 16), (1016, 1048, 16)));
    assert!(!goes_on((u64::MAX - 8, 0, 8), (0, 8, 8)));
}

/// On the card: with `RAVANA_JOIN_COPIES` off, as it is by default, a
/// title copy going on from the one recorded just before it stands on its
/// own, as every copy does.
#[test]
fn copies_stand_alone_by_default() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let mut list = HostList::fresh(host).unwrap();
    list.defer_copy(0x10_0000, 0x50_0000, 16);
    list.defer_copy(0x10_0010, 0x50_0010, 32);
    assert!(list.fill(host, 0x70_0000, 64).is_some());
    list.defer_copy(0x10_0030, 0x50_0030, 16);
    let copies: Vec<(u64, u64, u64)> = list
        .steps()
        .iter()
        .filter_map(|step| match *step {
            Step::Copy { to, from, length } => Some((to, from, length)),
            _ => None,
        })
        .collect();
    assert!(list.close().is_ok());
    assert_eq!(
        copies,
        [
            (0x10_0000, 0x50_0000, 16),
            (0x10_0010, 0x50_0010, 32),
            (0x10_0030, 0x50_0030, 16)
        ]
    );
}

/// On the card: a list whose submission's value is not on the queue yet
/// is reset at once, counted as reset ahead of its sending, and one whose
/// value the card has passed is reset with nothing counted; a list taken
/// for a submission while still recorded is closed and counted, one left
/// open for the title's next reset is closed uncounted and a closed one is
/// left as it is.
#[test]
fn resets_wait_only_for_submissions_on_the_queue() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let unsent = || EARLY_EVER[UNSENT].load(Ordering::Relaxed);
    let waited = || EARLY_EVER[WAITED].load(Ordering::Relaxed);
    let mut ahead = HostList::fresh(host).unwrap();
    assert!(ahead.close().is_ok());
    ahead.sent_under(crate::host::signalled() + 1_000_000);
    let before = (unsent(), waited());
    assert!(ahead.reset().is_ok());
    assert_eq!((unsent(), waited()), (before.0 + 1, before.1));
    let mut run = HostList::fresh(host).unwrap();
    assert!(run.close().is_ok());
    assert!(host.run_now(&[run.command_list()]).is_ok());
    run.sent_under(host.finished());
    let before = (unsent(), waited());
    assert!(run.reset().is_ok());
    assert_eq!((unsent(), waited()), before);
    let unfinished = || EARLY_EVER[UNFINISHED].load(Ordering::Relaxed);
    let mut recorded = HostList::fresh(host).unwrap();
    let before = unfinished();
    assert!(recorded.close_for_submission("a test's list").is_ok());
    assert_eq!(unfinished(), before + 1);
    assert!(recorded.close_for_submission("a test's list").is_ok());
    assert_eq!(unfinished(), before + 1);
    let mut left = HostList::fresh(host).unwrap();
    assert!(left.leave_open().is_ok());
    assert!(left.close_for_submission("a test's list").is_ok());
    assert_eq!(unfinished(), before + 1);
    assert!(
        host.run_now(&[recorded.command_list(), left.command_list()])
            .is_ok()
    );
}
