//! Title copies joined end to end, and resets ahead of the card, with
//! values of our own.

use std::sync::PoisonError;
use std::sync::atomic::Ordering;

use windows::Win32::Graphics::Direct3D12::D3D12_VIEWPORT;

use super::{EARLY_EVER, HostList, Step, UNFINISHED, UNSENT, WAITED, goes_on};

/// On the card, with the title's barriers merged: a call of global
/// barriers is held back, recording nothing; a second merges into it; the
/// next use of the list puts them on it first as one call, counted as
/// recorded, and nothing is held after.
#[test]
fn title_barriers_wait_for_the_next_recording() {
    use crate::list::barrier::scopes::Scope;
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let mut list = HostList::fresh(host).unwrap();
    let writes = Scope {
        sync: [0x80, 0x200],
        access: [0x10, 0x800],
    };
    let copies = Scope {
        sync: [0x200, 0x80],
        access: [0x800, 0x80],
    };
    let before = list.recorded();
    assert!(!list.title_barrier(&[writes]));
    assert!(list.holds_barriers());
    assert!(list.title_barrier(&[copies]));
    assert_eq!(list.recorded(), before);
    assert!(list.card_work());
    unsafe {
        list.list()
            .ResourceBarrier(&[crate::list::barrier::every_access()]);
    }
    assert!(!list.holds_barriers());
    assert_eq!(list.recorded(), before + 2);
    assert!(list.close().is_ok());
    assert!(list.reset().is_ok());
    assert!(!list.holds_barriers());
}

/// On the card: state set on a list's state side is counted as recorded
/// but is no work, so a list given nothing else does nothing on the card;
/// any use of the list itself to record into is work, and a reset starts
/// again with none.
#[test]
fn state_alone_is_no_work() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let mut list = HostList::fresh(host).unwrap();
    assert!(!list.card_work());
    let viewport = D3D12_VIEWPORT {
        Width: 64.0,
        Height: 16.0,
        MaxDepth: 1.0,
        ..Default::default()
    };
    let before = list.recorded();
    unsafe { list.state_list().RSSetViewports(&[viewport]) };
    unsafe { list.state_list().OMSetStencilRef(3) };
    assert!(!list.card_work());
    assert_eq!(list.recorded(), before + 2);
    unsafe {
        list.list()
            .ResourceBarrier(&[crate::list::barrier::every_access()]);
    }
    assert!(list.card_work());
    assert!(list.close().is_ok());
    assert!(list.reset().is_ok());
    assert!(!list.card_work());
}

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

/// On the card: a table slot's fill of a constant view the PC makes on 256
/// bytes reads, for the plan with fills planned by the bytes their views
/// read, only what the title's view reads, the most of the slots sharing
/// the piece; without that, or once something else reads the piece, all
/// of it.
#[test]
fn slot_fills_read_what_their_views_read() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    crate::list::card_steps::force_true_size(Some(true));
    let mut list = HostList::fresh(host).unwrap();
    let from = 0x71_0000;
    let gpu = list.fill_for_slot(host, (from, 768), (0x1000, 768, 560));
    let into = list
        .steps()
        .iter()
        .find_map(|step| match *step {
            Step::Fill { from: at, into, .. } if at == from => Some(into),
            _ => None,
        })
        .unwrap();
    let first = list.fill_read(into, 768);
    let again = list.fill_for_slot(host, (from, 768), (0x1040, 768, 700));
    let most = list.fill_read(into, 768);
    crate::list::card_steps::force_true_size(Some(false));
    let off = list.fill_read(into, 768);
    crate::list::card_steps::force_true_size(Some(true));
    let plain = list.fill(host, from, 768);
    let shared = list.fill_read(into, 768);
    crate::list::card_steps::force_true_size(None);
    list.recycle();
    assert!(gpu.is_some());
    assert_eq!(again, gpu);
    assert_eq!(plain, gpu);
    assert_eq!((first, most, off, shared), (560, 700, 768, 768));
}

/// On the card: a list whose submission's value is not on the queue yet
/// is set aside at once, a fresh list in its place, counted as reset
/// ahead of its sending, and one whose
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

/// On the card, with the card's clock stamped by program: a list reset
/// untouched, left open with nothing recorded since its last reset, keeps
/// the stamps whose query heap the start recorded then names, so the heap
/// never goes to another list while that start may still run; and a list
/// let go gives its stamps' heap back to the pool for the lists to come
/// rather than releasing it.
#[test]
fn untouched_resets_keep_their_stamps() {
    use crate::output::card_times;
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    card_times::TESTED.set(true);
    let mut list = HostList::fresh(host).unwrap();
    assert!(list.close().is_ok());
    assert!(list.reset().is_ok());
    let heap = list.card_times.as_ref().map(card_times::heap_of);
    assert!(heap.is_some());
    assert!(list.leave_open().is_ok());
    assert!(list.reset().is_ok());
    assert_eq!(list.card_times.as_ref().map(card_times::heap_of), heap);
    let mut other = HostList::fresh(host).unwrap();
    assert!(other.close().is_ok());
    assert!(other.reset().is_ok());
    let others = other.card_times.as_ref().map(card_times::heap_of);
    let kept = card_times::kept();
    drop(other);
    let given = card_times::kept();
    drop(list);
    card_times::TESTED.set(false);
    assert!(others.is_some());
    assert_ne!(others, heap);
    assert_eq!(given, kept + 1);
}

/// The pool's trim lets lists go while the PC is short of memory, and
/// whatever the PC's memory as `RAVANA_LIST_TRIM` has it.
#[test]
fn the_pool_trims_short_or_always() {
    use super::trims;
    assert!(trims(true, false));
    assert!(trims(false, true));
    assert!(trims(true, true));
    assert!(!trims(false, false));
}

/// On the card, with lists trimmed whatever the PC's memory: 40 lists made
/// count among the lists made since the start, and at the end of a whole
/// window in which no submission took a list from the pool, timed by the
/// test, the pool lets go of its lists past 32 though the PC is not short.
#[test]
fn idle_lists_go_though_the_pc_is_not_short() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let made = super::lists_made();
    for _ in 0..40 {
        HostList::make(host).unwrap().recycle();
    }
    assert!(super::lists_made() >= made + 40);
    let (held, trimmed) = super::pooled();
    assert!(held >= 40);
    let first = u64::MAX / 4;
    let _ = super::trim_pool(false, first);
    let _ = super::trim_pool(false, first + 10_001);
    let _ = super::trim_pool(false, first + 20_002);
    let (left, trimmed_now) = super::pooled();
    super::TRIM_BEGAN.store(0, Ordering::Relaxed);
    assert!(left <= 32, "{left} lists left in the pool");
    assert!(trimmed_now >= trimmed + u64::try_from(held - 32).unwrap());
}

/// The pool's trim lets go of the lists no submission took the whole
/// window, as many as the pool never went below, keeping 32: none when the
/// pool went down to the floor or below, and none of those taken since.
#[test]
fn the_pool_lets_go_of_lists_no_submission_took() {
    use super::surplus;
    assert_eq!(surplus(200, 300), 168);
    assert_eq!(surplus(400, 300), 268);
    assert_eq!(surplus(32, 300), 0);
    assert_eq!(surplus(10, 300), 0);
    assert_eq!(surplus(0, 0), 0);
}
