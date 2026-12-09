//! Title copies joined end to end, and resets ahead of the card, with
//! values of our own; and lists sent noted with their submission for the
//! card's time between lists.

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

/// The test [`held_barriers_pass_state_calls`] runs in a process of its own
/// with `RAVANA_BARRIERS_PAST_STATE=0`.
const PAST_STATE_OFF: &str = "list::host::tests::barriers_past_state_off_child";

/// On the card, with the title's barriers merged: 256 bytes copied up,
/// then copied back after a held call of global barriers, two state calls
/// and a second call, arrive as written. With `RAVANA_BARRIERS_PAST_STATE`
/// on, the state calls leave the barriers held and the second call merges
/// into them. With it off, in a process of its own, the first state call
/// records them and the second call is held alone. The bytes are the same
/// either way, and the debug layer, when on, stays silent.
#[test]
fn held_barriers_pass_state_calls() {
    copies_across_state(super::PAST_STATE.on());
    crate::tests::in_own_process_with(PAST_STATE_OFF, &[("RAVANA_BARRIERS_PAST_STATE", "0")]);
}

/// The body of [`held_barriers_pass_state_calls`] with the switch off.
#[test]
fn barriers_past_state_off_child() {
    if !crate::tests::own_process(PAST_STATE_OFF) {
        return;
    }
    assert!(!super::PAST_STATE.on());
    copies_across_state(false);
}

/// Copies 256 bytes up to the card's memory and back on a fresh list, with
/// a held call of the title's global barriers, two state calls and a
/// second call between the copies. Checks that the second call merged only
/// when `past_state`, and that the bytes came back as written.
fn copies_across_state(past_state: bool) {
    use crate::list::barrier::scopes::Scope;
    use crate::memory::factory::{self, Kind};
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    if !super::MERGE_BARRIERS.on() || !crate::list::barrier::takes_enhanced(host.device()) {
        return;
    }
    let written: Vec<u8> = (0..=255).collect();
    let up = factory::make(host, Kind::Upload, 256).unwrap();
    let into = std::ptr::with_exposed_provenance_mut::<u8>(up.cpu);
    unsafe { std::ptr::copy_nonoverlapping(written.as_ptr(), into, written.len()) };
    let card = factory::make(host, Kind::Unordered, 256).unwrap();
    let back = factory::make(host, Kind::ReadBack, 256).unwrap();
    let copied = Scope {
        sync: [0x200, 0x200],
        access: [0x400, 0x800],
    };
    let read = Scope {
        sync: [0x200, 0x80],
        access: [0x400, 0x80],
    };
    let viewport = D3D12_VIEWPORT {
        Width: 64.0,
        Height: 16.0,
        MaxDepth: 1.0,
        ..Default::default()
    };
    let mut list = HostList::fresh(host).unwrap();
    unsafe {
        list.list()
            .CopyBufferRegion(&card.resource, 0, &up.resource, 0, 256);
    }
    assert!(!list.title_barrier(&[copied]));
    unsafe { list.state_list().RSSetViewports(&[viewport]) };
    unsafe { list.state_list().OMSetStencilRef(3) };
    assert_eq!(list.holds_barriers(), past_state);
    assert_eq!(list.title_barrier(&[read]), past_state);
    unsafe {
        list.list()
            .CopyBufferRegion(&back.resource, 0, &card.resource, 0, 256);
    }
    assert!(!list.holds_barriers());
    list.close().unwrap();
    host.run_now(&[list.command_list()]).unwrap();
    assert_eq!(crate::removal::layer_messages(host.device()), None);
    let from = std::ptr::with_exposed_provenance::<u8>(back.cpu);
    let landed: Vec<u8> = (0..written.len())
        .map(|at| unsafe { from.wrapping_add(at).read_volatile() })
        .collect();
    assert_eq!(landed, written);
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

/// On the card, with the card's clock stamped by program: the title's
/// clears and copies after one of its barriers stamp stretches of their
/// own, so the barriers' stretch ends at them rather than at the next
/// pass, and calls of one kind in a row stand as one stretch.
#[test]
fn clears_and_copies_end_the_title_s_barriers() {
    use crate::output::card_times::{
        self, BETWEEN_BARRIERS, LIST_START, Program, TITLE_CLEARS, TITLE_COPIES,
    };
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
    list.time_work(host, Program::Own("a pass"));
    list.time_barrier(host);
    list.time_title(TITLE_CLEARS);
    list.time_title(TITLE_CLEARS);
    list.time_barrier(host);
    list.time_title(TITLE_COPIES);
    list.time_work(host, Program::Own("a pass"));
    let stretches = list.card_times.as_ref().map(card_times::stretches_of);
    card_times::TESTED.set(false);
    let named = |name: &str, calls: u64| (String::from(name), calls);
    assert_eq!(
        stretches,
        Some(vec![
            named(LIST_START, 1),
            named("a pass", 1),
            named(BETWEEN_BARRIERS, 1),
            named(TITLE_CLEARS, 2),
            named(BETWEEN_BARRIERS, 1),
            named(TITLE_COPIES, 1),
            named("a pass", 1),
        ])
    );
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

/// On the card, with the card's clock stamped by program: the clamps' pass
/// an indirect execution opens stamps the clamp, and an execution joining
/// that pass, which records nothing, takes no stamp, so the work around it
/// stands as one stretch.
#[test]
fn executions_joining_a_pass_take_no_stamp() {
    use crate::draw::clamp::STAMPED;
    use crate::draw::indirect::DISPATCH;
    use crate::memory::factory::{self, Kind};
    use crate::output::card_times::{self, LIST_START, Program};
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let Some(source) = factory::make(host, Kind::Upload, 256) else {
        return;
    };
    card_times::TESTED.set(true);
    let mut list = HostList::fresh(host).unwrap();
    assert!(list.close().is_ok());
    assert!(list.reset().is_ok());
    let recording = list.list().clone();
    let place = |list: &mut HostList, offset: u64| {
        let (indirect, scratch, mut stamp) = list.clamp_parts(host);
        indirect
            .batched(
                host,
                &recording,
                scratch,
                (source.gpu, offset, DISPATCH, 0),
                &mut stamp,
            )
            .map(|(_, place)| place)
    };
    let opened = place(&mut list, 0);
    list.time_work(host, Program::Own("a pass"));
    let joined = place(&mut list, 16);
    list.time_work(host, Program::Own("a pass"));
    list.indirect.close(&recording);
    let stretches = list.card_times.as_ref().map(card_times::stretches_of);
    card_times::TESTED.set(false);
    assert_eq!(opened, Some(0));
    assert!(joined.is_some_and(|place| place > 0));
    let named = |name: &str, calls: u64| (String::from(name), calls);
    assert_eq!(
        stretches,
        Some(vec![
            named(LIST_START, 1),
            named(STAMPED, 1),
            named("a pass", 2),
        ])
    );
}

/// On the card, with the card's clock stamped: a list sent to the main
/// queue is noted with a submission of its own and the queue's clock read
/// before the send, behind the wait put on the queue since lists were last
/// sent; the note is taken once, and the list's stamps land with it.
#[test]
fn lists_sent_are_noted_with_their_submission() {
    use crate::host::HostQueue;
    use crate::output::card_times::{self, between};
    use windows::core::Interface;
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
    assert!(list.close().is_ok());
    let address = list.command_list().map_or(0, |sent| sent.as_raw().addr());
    between::waited(HostQueue::Main, between::WAIT_COPY);
    let ran = host.run_now(&[list.command_list()]).is_ok();
    let sent = between::sent_of(address);
    let again = between::sent_of(address);
    drop(list);
    card_times::TESTED.set(false);
    assert!(ran && address != 0);
    let sent = sent.expect("the list sent was not noted");
    assert!(sent.submission > 0 && sent.clock > 0);
    assert_ne!(sent.waits & between::WAIT_COPY, 0);
    assert_eq!(again, None);
}
