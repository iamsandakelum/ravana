//! The title's graphics heap fed on the card: made over the heap's
//! reservation at the first ask once the hooks are in, filled whole, fed at
//! the title's statements outside the card's own ranges, sent up ahead of
//! the lists, and never refreshed nor declared written by a list. The
//! tests in processes of their own decide as `RAVANA_FEED_PROMISED` says
//! whether the heap's passes are promised to submissions, with no sender:
//! each runs with it on and at 0.

use std::sync::{Arc, PoisonError};

use super::{
    Cut, Event, Feed, HEAP_FLAGS, MARKS_FORCED, Marks, Scratch, cards_own, cut_until, holds,
    hooked, made, promised_for, queued, send, send_early, send_through, settle, written,
};
use crate::list::host::HostList;
use crate::memory::arena::{Arenas, Want};
use crate::memory::copy::Copy;
use crate::memory::copy_queue::{self, Lane};
use crate::memory::factory::{Buffer, Kind, make};
use crate::memory::sender::decide_lane_tested;

/// A feed of no heap and nothing queued, its copies marked on a ring of
/// its own, for tests of its queue apart from the process's feed.
fn bare_feed() -> Feed {
    Feed {
        heap: None,
        queued: Vec::new(),
        arenas: Arenas::new(),
        cards_own: Vec::new(),
        next: Box::leak(Box::new(std::sync::atomic::AtomicU64::new(0))),
        front: 0,
        waiting: 0,
        scratch: Scratch::new(),
        held: Vec::new(),
        smalls: 0,
        backlog: (0, 0),
        rung: false,
        marks: Box::leak(Box::new(Marks::new())),
    }
}

/// The `bytes` bytes from `at` of `resource` on the card, read back by a
/// list run at once.
fn read_back(
    host: &crate::host::Host,
    resource: &windows::Win32::Graphics::Direct3D12::ID3D12Resource,
    at: u64,
    bytes: u64,
) -> Vec<u8> {
    let back = make(host, Kind::ReadBack, bytes).unwrap();
    let mut list = HostList::fresh(host).unwrap();
    unsafe {
        list.list()
            .CopyBufferRegion(&back.resource, 0, resource, at, bytes);
    }
    assert!(list.close().is_ok());
    assert!(host.run_now(&[list.command_list()]).is_ok());
    list.recycle();
    let length = usize::try_from(bytes).unwrap();
    unsafe { std::slice::from_raw_parts(std::ptr::with_exposed_provenance::<u8>(back.cpu), length) }
        .to_vec()
}

/// On the card: with a reservation made with the heap's flags and the
/// hooks in, the first ask of a buffer in it makes the heap's one copy over
/// the reservation, filled whole from title memory, and an ask of another
/// range there finds the same copy; a list asks it neither brought up nor
/// declared written. Announced bytes go up ahead of the next lists, but
/// those in the card's own ranges, and bytes written and not announced do
/// not.
#[test]
fn the_heap_is_fed_at_announcements() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let size = 256 << 10;
    let placement = ravana_sys::vm::Placement {
        lowest: 0x1D_0000_0000,
        highest: (1 << 37) - 1,
        alignment: 64 << 10,
        top_down: false,
    };
    let Ok(memory) = ravana_sys::vm::allocate(None, size, 0x3000, 0x04, placement) else {
        return;
    };
    let base = u64::try_from(memory).unwrap();
    let length = u64::try_from(size).unwrap();
    assert!(ravana_sys::safe::write(memory, &vec![0x11; size]));
    ravana_watch::notices::reserved(memory, size, (HEAP_FLAGS, 0x04));
    super::TESTED.store(true, std::sync::atomic::Ordering::Relaxed);
    hooked();
    let copy = crate::memory::table::find(host, base + 0x1000, 0x100).unwrap();
    assert!(copy.is_fed() && made() && holds(base, length));
    assert_eq!(copy.range(), (base, length));
    let again = crate::memory::table::find(host, base + 0x3_0000, 0x40).unwrap();
    assert!(Arc::ptr_eq(&copy, &again));
    let mut list = HostList::fresh(host).unwrap();
    list.refresh(&copy, base, 0x100);
    list.declare_written(&copy, base, 0x100);
    assert!(list.steps().is_empty() && list.declared().is_empty());
    list.recycle();
    assert!(ravana_sys::safe::write(memory + 0x2000, &[0x22; 0x100]));
    written(memory + 0x2000, 0x100, Event::Material);
    assert!(ravana_sys::safe::write(memory + 0x4000, &[0x33; 0x100]));
    cards_own(&[(memory + 0x4000, memory + 0x4080)]);
    written(memory + 0x4000, 0x100, Event::WriteBack);
    assert!(ravana_sys::safe::write(memory + 0x6000, &[0x44; 0x100]));
    send(host);
    cards_own(&[]);
    let read = read_back(host, &copy.shader_buffer().resource, 0, 0x8000);
    let runs = [
        (0, 0x2000, 0x11),
        (0x2000, 0x2100, 0x22),
        (0x2100, 0x4080, 0x11),
        (0x4080, 0x4100, 0x33),
        (0x4100, 0x8000, 0x11),
    ];
    for (from, to, byte) in runs {
        assert!(
            read[from..to].iter().all(|&found| found == byte),
            "{from:#x}..{to:#x} {:?}",
            &read[from..to.min(from + 32)]
        );
    }
}

/// On the card: copies go up in the order cut and only with their bytes.
/// Three copies cut in turn are numbered in turn; a send takes those cut
/// before it only once each has its bytes, whichever was marked first,
/// and leaves the one cut after it queued for the next, its mark found by
/// its number though the queue moved.
#[test]
fn copies_go_up_in_the_order_cut() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let mut memory = Want {
        length: 64,
        own: false,
    }
    .make(host);
    if memory.is_none() {
        return;
    }
    let mut feed = bare_feed();
    let start = 0x1000_usize;
    let cuts: Vec<Cut> = (0..3)
        .map(|piece| {
            let from = start + piece * 64;
            feed.cut(start, (from, from + 64), &mut memory).unwrap()
        })
        .collect();
    assert_eq!(
        cuts.iter().map(|cut| cut.number).collect::<Vec<_>>(),
        [0, 1, 2]
    );
    assert!(feed.taken_before(0) && !feed.taken_before(1));
    feed.mark(&cuts[1..2]);
    assert!(!feed.taken_before(2));
    feed.mark(&cuts[..1]);
    assert!(feed.taken_before(2) && !feed.taken_before(3));
    let sent = feed.take_before(2);
    assert_eq!(
        sent.iter()
            .map(|queued| (queued.number, queued.at))
            .collect::<Vec<_>>(),
        [(0, 0), (1, 64)]
    );
    assert_eq!((feed.front, feed.queued.len()), (2, 1));
    feed.mark(&cuts[2..]);
    assert!(feed.taken_before(3));
    assert_eq!(feed.take_before(3).len(), 1);
    assert_eq!(
        (
            feed.front,
            feed.next.load(std::sync::atomic::Ordering::SeqCst)
        ),
        (3, 3)
    );
}

/// Copies cut onto the ring of marks are taken once their bits are set,
/// in any order and with no lock, and a send's take finds them; with the
/// marks off a copy is cut off the ring and taken only once marked under
/// the lock, a bit set for it never counted. Small writes, which take no
/// upload memory; the ring's room is `marks`' own test.
#[test]
fn copies_are_marked_on_the_ring_while_it_has_room() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let mut feed = bare_feed();
    let marks = feed.marks;
    let start = 0x1000_usize;
    let mut none = None;
    let mut cut = |feed: &mut Feed, piece: usize| {
        let from = start + piece * 64;
        feed.cut(start, (from, from + 64), &mut none).unwrap()
    };
    let cuts: Vec<Cut> = (0..3).map(|piece| cut(&mut feed, piece)).collect();
    assert!(cuts.iter().all(|cut| cut.ringed));
    marks.set(cuts[2].number);
    marks.set(cuts[1].number);
    assert!(!feed.taken_before(2) && !feed.taken_before(3));
    marks.set(cuts[0].number);
    assert!(feed.taken_before(3));
    assert_eq!(feed.take_before(3).len(), 3);
    MARKS_FORCED.store(1, std::sync::atomic::Ordering::Relaxed);
    let locked = cut(&mut feed, 4);
    MARKS_FORCED.store(0, std::sync::atomic::Ordering::Relaxed);
    assert!(!locked.ringed);
    marks.set(locked.number);
    assert!(!feed.taken_before(locked.number + 1));
    feed.mark(&[locked]);
    assert!(feed.taken_before(locked.number + 1));
}

/// The sender is rung once when 256 copies or a mebibyte of them wait, and
/// again only after a send took the queue.
#[test]
fn the_sender_is_rung_once_enough_copies_wait() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let mut memory = Want {
        length: 1 << 20,
        own: false,
    }
    .make(host);
    if memory.is_none() {
        return;
    }
    let mut feed = bare_feed();
    let start = 0x1000_usize;
    let mut cut = |feed: &mut Feed, piece: usize, length: usize| {
        let from = start + piece * 4096;
        feed.cut(start, (from, from + length), &mut memory).unwrap();
    };
    for piece in 0..255 {
        cut(&mut feed, piece, 16);
        assert!(!feed.bell(), "rung at {piece}");
    }
    cut(&mut feed, 255, 16);
    assert!(feed.bell());
    cut(&mut feed, 256, 16);
    assert!(!feed.bell());
    let until = feed.next.load(std::sync::atomic::Ordering::SeqCst);
    assert_eq!(feed.take_before(until).len(), 257);
    assert!(!feed.bell());
    cut(&mut feed, 300, 1 << 20);
    assert!(feed.bell());
    assert!(!feed.bell());
}

/// A sender pass that keeps up with the cuts takes at most 1,024 copies or
/// 4 MiB of them, its first copy whatever its size.
#[test]
fn a_keeping_pass_takes_at_most_its_share() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let mut memory = Want {
        length: 16 << 20,
        own: false,
    }
    .make(host);
    if memory.is_none() {
        return;
    }
    let mut feed = bare_feed();
    let start = 0x1000_usize;
    let mut cut = |feed: &mut Feed, at: usize, length: usize| {
        let range = (start + at, start + at + length);
        if let Err(want) = feed.cut(start, range, &mut memory) {
            assert!(feed.cut(start, range, &mut want.make(host)).is_ok());
        }
    };
    for piece in 0..1_100 {
        cut(&mut feed, piece * 4096, 16);
    }
    assert_eq!(feed.capped_until(), 1_024);
    assert_eq!(feed.take_before(1_024).len(), 1_024);
    assert_eq!(
        feed.capped_until(),
        feed.next.load(std::sync::atomic::Ordering::SeqCst)
    );
    let until = feed.next.load(std::sync::atomic::Ordering::SeqCst);
    assert_eq!(feed.take_before(until).len(), 76);
    for piece in 0..3 {
        cut(&mut feed, piece << 21, 2 << 20);
    }
    assert_eq!(feed.capped_until(), until + 2);
    let until = feed.next.load(std::sync::atomic::Ordering::SeqCst);
    assert_eq!(feed.take_before(until).len(), 3);
    cut(&mut feed, 0, 8 << 20);
    cut(&mut feed, 8 << 20, 16);
    assert_eq!(feed.capped_until(), until + 1);
}

/// A sender pass that keeps up with the cuts never waits for the turn of
/// sends: while another send has it, the pass sends nothing at once, and
/// while a submission's send wants it, the pass leaves the copies queued.
#[test]
fn a_keeping_pass_never_waits_for_the_turn() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    if !super::super::sender::keeps_up() {
        return;
    }
    let held = super::turn();
    let (tell, told) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tell.send(send_early(host));
    });
    let went = told.recv_timeout(std::time::Duration::from_secs(20));
    drop(held);
    assert_eq!(went, Ok(false));
    let was = super::QUEUED.swap(true, std::sync::atomic::Ordering::AcqRel);
    super::WANTING.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    let went = send_early(host);
    super::WANTING.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
    let left = queued();
    super::QUEUED.store(was, std::sync::atomic::Ordering::Release);
    assert!(!went && left);
}

/// A submission's send waits for a sender pass that has the turn of sends,
/// and the wait is counted for the line of what goes ahead of a
/// submission's lists.
#[test]
fn a_submission_s_wait_for_the_turn_is_counted() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let held = super::turn();
    let _ = super::turn_waited_micros();
    let waiting = std::thread::spawn(move || send(host));
    while super::WANTING.load(std::sync::atomic::Ordering::Acquire) == 0 {
        std::thread::yield_now();
    }
    std::thread::sleep(std::time::Duration::from_millis(50));
    drop(held);
    assert!(waiting.join().is_ok());
    assert!(super::turn_waited_micros() >= 15_000);
}

/// The child test for merged small writes. It runs in its own process
/// because the fed heap's GPU buffer can be made only once per process.
const MERGED_CHILD: &str = "memory::feed::tests::merged_child";

/// On the GPU: small writes and large copies that overlap, touch and nest
/// arrive byte for byte as applied in cut order, a sender pass sending
/// them all as it keeps up with the cuts.
#[test]
fn small_writes_go_up_merged_byte_for_byte() {
    crate::tests::in_own_process(MERGED_CHILD);
}

/// [`small_writes_go_up_merged_byte_for_byte`] with the passes not
/// promised to submissions, `RAVANA_FEED_PROMISED=0`.
#[test]
fn small_writes_go_up_merged_byte_for_byte_in_the_shared_lane() {
    crate::tests::in_own_process_with(MERGED_CHILD, &[("RAVANA_FEED_PROMISED", "0")]);
}

/// [`small_writes_go_up_merged_byte_for_byte`] with the sender pass holding
/// the trailing small writes for the next send,
/// `RAVANA_SENDER_KEEPS_UP=0`, the passes not promised to submissions, as
/// promised passes hold none.
#[test]
fn small_writes_held_by_a_pass_go_up_merged_byte_for_byte() {
    crate::tests::in_own_process_with(
        MERGED_CHILD,
        &[
            ("RAVANA_SENDER_KEEPS_UP", "0"),
            ("RAVANA_FEED_PROMISED", "0"),
        ],
    );
}

/// The body of [`small_writes_go_up_merged_byte_for_byte`]. It makes the
/// fed heap over a 256 KiB reservation filled with 0x11 and announces
/// writes of one byte value each. It runs a sender pass, which holds the
/// trailing small writes unless the sender keeps up with the cuts, then a
/// submission send. The GPU buffer must match every write applied in cut
/// order.
#[test]
fn merged_child() {
    if !crate::tests::own_process(MERGED_CHILD) {
        return;
    }
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    decide_lane_tested();
    let size = 256 << 10;
    let placement = ravana_sys::vm::Placement {
        lowest: 0x1D_0000_0000,
        highest: (1 << 37) - 1,
        alignment: 64 << 10,
        top_down: false,
    };
    let Ok(memory) = ravana_sys::vm::allocate(None, size, 0x3000, 0x04, placement) else {
        return;
    };
    let base = u64::try_from(memory).unwrap();
    assert!(ravana_sys::safe::write(memory, &vec![0x11; size]));
    ravana_watch::notices::reserved(memory, size, (HEAP_FLAGS, 0x04));
    super::TESTED.store(true, std::sync::atomic::Ordering::Relaxed);
    hooked();
    let copy = crate::memory::table::find(host, base + 0x1000, 0x100).unwrap();
    let mut wanted = vec![0x11_u8; size];
    let mut announce = |at: usize, length: usize, byte: u8| {
        assert!(ravana_sys::safe::write(memory + at, &vec![byte; length]));
        written(memory + at, length, Event::WriteBack);
        wanted[at..at + length].fill(byte);
    };
    announce(0x1000, 0x100, 0xA1);
    announce(0x1080, 0x100, 0xA2);
    announce(0x3000, 0x2000, 0xB1);
    announce(0x3100, 0x40, 0xA3);
    announce(0x5000, 0x100, 0xA4);
    announce(0x5100, 0x100, 0xA5);
    announce(0x5200, 0x100, 0xA6);
    announce(0x5180, 0x1800, 0xB2);
    announce(0x6000, 0x80, 0xA7);
    announce(0x8000, 0x10, 0xA8);
    announce(0x8010, 0x30, 0xA9);
    send_early(host);
    announce(0x8008, 0x10, 0xAA);
    announce(0x7FF0, 0x2000, 0xB3);
    announce(0x8800, 0x20, 0xAB);
    announce(0x9000, 0xFF0, 0xAC);
    announce(0x9FF0, 0x10, 0xAD);
    send(host);
    let read = read_back(
        host,
        &copy.shader_buffer().resource,
        0,
        u64::try_from(size).unwrap(),
    );
    let first = read
        .iter()
        .zip(&wanted)
        .position(|(found, want)| found != want);
    assert_eq!(
        first,
        None,
        "{:?}",
        first.map(|at| (at, read[at], wanted[at]))
    );
}

/// The child test for random announcements, in a process of its own as
/// the fed heap's card buffer is made once a process.
const RANDOM_CHILD: &str = "memory::feed::tests::random_child";

/// On the GPU: random announcements of small writes and large copies that
/// overlap, touch, nest and come out of order, sent by sender passes and
/// submission sends between them, arrive as applied in cut order.
#[test]
fn random_writes_go_up_byte_for_byte() {
    crate::tests::in_own_process(RANDOM_CHILD);
}

/// [`random_writes_go_up_byte_for_byte`] with the passes not promised to
/// submissions, `RAVANA_FEED_PROMISED=0`.
#[test]
fn random_writes_go_up_byte_for_byte_in_the_shared_lane() {
    crate::tests::in_own_process_with(RANDOM_CHILD, &[("RAVANA_FEED_PROMISED", "0")]);
}

/// [`random_writes_go_up_byte_for_byte`] with sender passes holding the
/// trailing small writes, `RAVANA_SENDER_KEEPS_UP=0`, the passes not
/// promised to submissions, as promised passes hold none.
#[test]
fn random_writes_held_by_passes_go_up_byte_for_byte() {
    crate::tests::in_own_process_with(
        RANDOM_CHILD,
        &[
            ("RAVANA_SENDER_KEEPS_UP", "0"),
            ("RAVANA_FEED_PROMISED", "0"),
        ],
    );
}

/// [`random_writes_go_up_byte_for_byte`] with the passes promised to
/// submissions made by a sender that does not keep up with the cuts,
/// `RAVANA_SENDER_KEEPS_UP=0`: they wait for the turn and take every copy.
#[test]
fn random_writes_in_promised_passes_not_kept_up_go_up_byte_for_byte() {
    crate::tests::in_own_process_with(RANDOM_CHILD, &[("RAVANA_SENDER_KEEPS_UP", "0")]);
}

/// [`random_writes_go_up_byte_for_byte`] with the copies planned over
/// ranges and maps, `RAVANA_COPY_PLANS_SORTED=0`.
#[test]
fn random_writes_planned_over_ranges_go_up_byte_for_byte() {
    crate::tests::in_own_process_with(RANDOM_CHILD, &[("RAVANA_COPY_PLANS_SORTED", "0")]);
}

/// [`merged_child`] with the copies planned over ranges and maps,
/// `RAVANA_COPY_PLANS_SORTED=0`.
#[test]
fn small_writes_planned_over_ranges_go_up_merged_byte_for_byte() {
    crate::tests::in_own_process_with(MERGED_CHILD, &[("RAVANA_COPY_PLANS_SORTED", "0")]);
}

/// The fed heap made on `host` over a reservation of `size` bytes made
/// with the heap's flags and filled with 0x11, the hooks in: the
/// reservation's address and the heap's copy; none where the reservation
/// cannot be had.
fn fed_heap(host: &crate::host::Host, size: usize) -> Option<(usize, Arc<Copy>)> {
    let placement = ravana_sys::vm::Placement {
        lowest: 0x1D_0000_0000,
        highest: (1 << 37) - 1,
        alignment: 64 << 10,
        top_down: false,
    };
    let memory = ravana_sys::vm::allocate(None, size, 0x3000, 0x04, placement).ok()?;
    let base = u64::try_from(memory).unwrap();
    assert!(ravana_sys::safe::write(memory, &vec![0x11; size]));
    ravana_watch::notices::reserved(memory, size, (HEAP_FLAGS, 0x04));
    super::TESTED.store(true, std::sync::atomic::Ordering::Relaxed);
    hooked();
    let copy = crate::memory::table::find(host, base + 0x1000, 0x100).unwrap();
    Some((memory, copy))
}

/// Asserts that `read` holds the bytes of `wanted`, telling the first that
/// differs and the `round`.
fn assert_holds(read: &[u8], wanted: &[u8], round: usize) {
    let first = read
        .iter()
        .zip(wanted)
        .position(|(found, want)| found != want);
    assert_eq!(
        first,
        None,
        "round {round}: {:?}",
        first.map(|at| (at, read[at], wanted[at]))
    );
}

/// The body of [`random_writes_go_up_byte_for_byte`]: the fed heap over a
/// 512 KiB reservation filled with 0x11, then rounds of announcements of a
/// byte value each, mostly small, some large, at random places, sends of
/// every kind between them, with the passes promised to submissions
/// promises too, and after each round a submission's send, or its send
/// apart and with the passes promised a wait's settling, and a read back
/// of the card buffer, which must match every write applied in cut order,
/// the host's queue told to wait for the fence of the heap's lane at the
/// last send's value and the fence past it, nothing left owed. A sender
/// pass that keeps up with the cuts leaves nothing queued; a send apart
/// leaves every copy cut before it sent, and finds nothing to send right
/// after a submission's send.
#[test]
fn random_child() {
    if !crate::tests::own_process(RANDOM_CHILD) {
        return;
    }
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let promised = decide_lane_tested();
    let lane = if promised { Lane::Fed } else { Lane::Shared };
    let size = 512 << 10;
    let Some((memory, copy)) = fed_heap(host, size) else {
        return;
    };
    let mut wanted = vec![0x11_u8; size];
    let mut seed = 0xFEED_5EED_u64;
    let mut next = |below: usize| {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        usize::try_from(seed >> 33).unwrap() % below
    };
    let mut byte = 0x20_u8;
    for round in 0..12 {
        let count = 50 + next(400);
        let window = 64 << 10;
        let low = next(size - window);
        for place in 0..count {
            let large = next(10) == 0;
            let length = if large {
                4_097 + next(20_000)
            } else if next(3) == 0 {
                64 * (1 + next(16))
            } else {
                1 + next(4_096)
            };
            let at = match round % 3 {
                0 => low + next(window),
                1 => low + (place * 64) % window,
                _ => low + window - (place * 96) % window,
            }
            .min(size - length);
            byte = byte.wrapping_add(1).max(0x20);
            assert!(ravana_sys::safe::write(memory + at, &vec![byte; length]));
            written(memory + at, length, Event::WriteBack);
            wanted[at..at + length].fill(byte);
            match next(40) {
                0 => {
                    send_early(host);
                    assert!(!super::super::sender::keeps_up() || !queued());
                }
                1 => {
                    send(host);
                    assert!(!send_through(host, cut_until()));
                }
                2 => {
                    let needed = cut_until();
                    send_through(host, needed);
                    assert!(
                        super::SENT_THROUGH.load(std::sync::atomic::Ordering::Acquire) >= needed
                    );
                }
                3 if promised => {
                    let need = promised_for(host);
                    let sent = copy_queue::sent_on(Lane::Fed);
                    assert!(
                        need == sent || (need > sent && copy_queue::owed_fed() == need),
                        "round {round}: {need} against {sent}"
                    );
                }
                _ => {}
            }
        }
        if round % 2 == 0 {
            send(host);
        } else {
            send_through(host, cut_until());
            settle(host);
        }
        assert_eq!(copy_queue::owed_fed(), 0, "round {round}");
        let read = read_back(
            host,
            &copy.shader_buffer().resource,
            0,
            u64::try_from(size).unwrap(),
        );
        let sent = copy_queue::sent_on(lane);
        assert!(sent > 0, "round {round}");
        assert!(
            copy_queue::waited_on(lane) >= sent && copy_queue::finished_on(lane) >= sent,
            "round {round}"
        );
        assert_holds(&read, &wanted, round);
    }
}

/// The child test for submissions sent apart, in a process of its own as
/// the fed heap's card buffer is made once a process.
const APART_CHILD: &str = "memory::feed::tests::apart_child";

/// On the card, with flights on and submissions sent apart: the list of a
/// submission that copies the fed heap out reads every byte announced
/// before it, which the thread that sends it put on the copy queue ahead
/// of it, the thread that prepared it sending none.
#[test]
fn a_submission_sent_apart_reads_the_bytes_announced_before_it() {
    crate::tests::in_own_process(APART_CHILD);
}

/// [`a_submission_sent_apart_reads_the_bytes_announced_before_it`] with the
/// passes not promised to submissions, `RAVANA_FEED_PROMISED=0`: the thread
/// that sends the submission sends the copies.
#[test]
fn a_submission_sent_apart_in_the_shared_lane_reads_the_bytes_announced_before_it() {
    crate::tests::in_own_process_with(APART_CHILD, &[("RAVANA_FEED_PROMISED", "0")]);
}

/// [`a_submission_sent_apart_reads_the_bytes_announced_before_it`] with the
/// copies sent while the submission is prepared,
/// `RAVANA_FEED_SENT_APART=0`, the passes not promised to submissions.
#[test]
fn a_submission_sending_its_copies_reads_the_bytes_announced_before_it() {
    crate::tests::in_own_process_with(
        APART_CHILD,
        &[
            ("RAVANA_FEED_SENT_APART", "0"),
            ("RAVANA_FEED_PROMISED", "0"),
        ],
    );
}

/// A run on `host` as the title's queue numbered `title` makes it, alone on
/// the main queue, whose one list copies the `size` bytes of `copy`'s card
/// buffer out, sent and run by the card: the read-back buffer they went to.
fn run_reading(host: &crate::host::Host, copy: &Copy, size: u64, title: usize) -> Buffer {
    let back = make(host, Kind::ReadBack, size).unwrap();
    let mut list = HostList::fresh(host).unwrap();
    unsafe {
        list.list()
            .CopyBufferRegion(&back.resource, 0, &copy.shader_buffer().resource, 0, size);
    }
    list.note_work();
    assert!(list.close().is_ok());
    let run = crate::list::handoff::Run {
        sides: vec![crate::list::handoff::Side {
            host: list,
            uploads: Vec::new(),
        }],
        order: vec![0],
    };
    crate::list::beside::routed(title, crate::host::HostQueue::Main, || run.run(host));
    crate::list::send::wait_sent();
    assert!(host.run_now(&[]).is_ok());
    back
}

/// The body of [`a_submission_sent_apart_reads_the_bytes_announced_before_it`]:
/// the fed heap over a 256 KiB reservation filled with 0x11, then rounds of
/// announcements of a byte value each, mostly small, some large, each
/// round's last overlapping the one before, then a run whose one list
/// copies the whole card buffer into a read-back buffer. Once the run is
/// sent and the card has run it, the read-back buffer must hold every
/// write applied in cut order. With the passes promised to submissions the
/// run waited for a pass of the heap's lane, which the wait for the card
/// made, nothing left owed, and the thread that sent it sent nothing; else
/// with `RAVANA_FEED_SENT_APART` on that thread sent the copies, and with
/// it at 0 none.
#[test]
fn apart_child() {
    if !crate::tests::own_process(APART_CHILD) {
        return;
    }
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let promised = decide_lane_tested();
    let size = 256 << 10;
    let Some((memory, copy)) = fed_heap(host, size) else {
        return;
    };
    crate::list::send::wait_sent();
    crate::list::flights::force(true);
    if !crate::list::send::on(host) {
        return;
    }
    let apart = super::sent_apart() && !promised;
    let mut wanted = vec![0x11_u8; size];
    let mut seed = 0xA9A2_75EE_u64;
    let mut next = |below: usize| {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        usize::try_from(seed >> 33).unwrap() % below
    };
    let mut byte = 0x20_u8;
    for round in 0..6_usize {
        let mut before = (0, 0);
        for place in 0..40 + next(200) {
            let length = if next(8) == 0 {
                4_097 + next(16_000)
            } else {
                1 + next(4_096)
            };
            let at = if place % 7 == 6 {
                before.0 + before.1 / 2
            } else {
                next(size)
            }
            .min(size - length);
            before = (at, length);
            byte = byte.wrapping_add(1).max(0x20);
            assert!(ravana_sys::safe::write(memory + at, &vec![byte; length]));
            written(memory + at, length, Event::WriteBack);
            wanted[at..at + length].fill(byte);
        }
        let sent_apart = super::SENT_APART.load(std::sync::atomic::Ordering::Acquire);
        let passed = copy_queue::sent_on(Lane::Fed);
        let back = run_reading(
            host,
            &copy,
            u64::try_from(size).unwrap(),
            0x5EC1_0000 + round,
        );
        let made_apart = super::SENT_APART.load(std::sync::atomic::Ordering::Acquire) > sent_apart;
        assert_eq!(made_apart, apart, "round {round}");
        assert_eq!(
            copy_queue::sent_on(Lane::Fed) > passed,
            promised,
            "round {round}"
        );
        assert_eq!(copy_queue::owed_fed(), 0, "round {round}");
        let read = unsafe {
            std::slice::from_raw_parts(std::ptr::with_exposed_provenance::<u8>(back.cpu), size)
        };
        assert_holds(read, &wanted, round);
    }
}

/// The child test of a promised pass no sender makes, in a process of its
/// own as the fed heap's card buffer is made once a process.
const SETTLE_CHILD: &str = "memory::feed::tests::settle_child";

/// On the card, the fed heap's passes promised to submissions with no
/// sender: a list put on the host's queue behind a promised pass waits on
/// the card for it, and each wait for the card on the same thread, the
/// host's run of lists, its wait for a submission and the wait for flights
/// to land, makes the pass first, so it ends, the list reading every byte
/// announced before the promise; a wait never waits for the turn of sends
/// another thread holds.
#[test]
fn a_wait_for_the_card_makes_the_promised_pass_its_lists_wait_for() {
    crate::tests::in_own_process(SETTLE_CHILD);
}

/// A flight's landing with nothing to land, for a wait for flights to land.
struct Landed;

impl crate::list::flights::Lands for Landed {
    /// No plan.
    fn plan(&mut self) -> Option<crate::memory::back::Plan> {
        None
    }

    /// Nothing to land.
    fn land(self: Box<Self>, _host: &crate::host::Host) {}
}

/// Ten seconds: how long a watch gives a wait to make the pass owed.
const WATCHED: std::time::Duration = std::time::Duration::from_secs(10);

/// Waits a millisecond at a time while a pass of the fed heap's lane is
/// owed, up to [`WATCHED`]: whether none is owed.
fn owed_none_within() -> bool {
    let start = std::time::Instant::now();
    while copy_queue::owed_fed() != 0 && start.elapsed() < WATCHED {
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    copy_queue::owed_fed() == 0
}

/// Runs `wait`, a wait for the card on `host` behind the pass of the fed
/// heap's lane owed, beside a watch that makes the pass itself where it is
/// still owed after [`WATCHED`], so a wait that does not make it first
/// ends: what `wait` gave, and whether the watch had to make the pass.
fn waited_watched(host: &crate::host::Host, wait: impl FnOnce() -> bool) -> (bool, bool) {
    std::thread::scope(|scope| {
        let watch = scope.spawn(|| {
            let made = owed_none_within();
            if !made {
                settle(host);
            }
            !made
        });
        let ended = wait();
        (ended, watch.join().unwrap())
    })
}

/// Announces `byte` written over `[at, at + length)` of the fed heap at
/// `memory`, noted in `wanted`.
fn announce(memory: usize, wanted: &mut [u8], (at, length, byte): (usize, usize, u8)) {
    assert!(ravana_sys::safe::write(memory + at, &vec![byte; length]));
    written(memory + at, length, Event::WriteBack);
    wanted[at..at + length].fill(byte);
}

/// A list on `host` copying the `size` bytes of `copy`'s card buffer into a
/// new read-back buffer put on the main queue behind the pass of the fed
/// heap's lane `need`, then the submit fence signalled: the read-back
/// buffer, the list, kept until the card has run it, and the value
/// signalled.
fn read_behind(
    host: &crate::host::Host,
    copy: &Copy,
    size: u64,
    need: u64,
) -> (Buffer, HostList, u64) {
    let back = make(host, Kind::ReadBack, size).unwrap();
    let mut list = HostList::fresh(host).unwrap();
    unsafe {
        list.list()
            .CopyBufferRegion(&back.resource, 0, &copy.shader_buffer().resource, 0, size);
    }
    assert!(list.close().is_ok());
    host.queue_lists_needing(
        (crate::host::HostQueue::Main, None),
        &[list.command_list()],
        Some(need),
    );
    let value = host.signal_next().unwrap();
    (back, list, value)
}

/// The bytes of the read-back buffer `back`, `size` of them.
fn read_of(back: &Buffer, size: usize) -> &[u8] {
    unsafe { std::slice::from_raw_parts(std::ptr::with_exposed_provenance::<u8>(back.cpu), size) }
}

/// The body of
/// [`a_wait_for_the_card_makes_the_promised_pass_its_lists_wait_for`]: the
/// fed heap over a 256 KiB reservation filled with 0x11, small and large
/// writes announced and a pass promised for them, which a submission's
/// send makes; with nothing queued and nothing owed no pass is promised,
/// the value waited for the last signalled. Then rounds of a write more and
/// the next pass promised, no pass made: while another thread holds the
/// turn of sends a wait's settling returns at once, the pass left owed,
/// and makes it once the turn is free; then a list copying the card buffer
/// out goes on the host's queue behind the pass, which the card has not
/// passed, and the host's run of nothing, its wait for the list's
/// submission and, with flights on and the thread that lands them held,
/// the wait for them to land each end, the pass made by the waiting thread
/// itself, nothing owed, and the list read every write. Nothing where the
/// passes are not promised.
#[test]
fn settle_child() {
    if !crate::tests::own_process(SETTLE_CHILD) {
        return;
    }
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    if !decide_lane_tested() {
        return;
    }
    let size = 256 << 10;
    let bytes = u64::try_from(size).unwrap();
    let Some((memory, copy)) = fed_heap(host, size) else {
        return;
    };
    let mut wanted = vec![0x11_u8; size];
    for write in [
        (0x1000, 0x40, 0x31),
        (0x1020, 0x80, 0x32),
        (0x8000, 0x6000, 0x33),
        (0x9000, 0x10, 0x34),
    ] {
        announce(memory, &mut wanted, write);
    }
    let fill = promised_for(host);
    assert!(fill > 0 && copy_queue::owed_fed() == fill);
    send(host);
    assert_eq!(copy_queue::owed_fed(), 0);
    assert_eq!(promised_for(host), copy_queue::sent_on(Lane::Fed));
    assert_eq!(copy_queue::owed_fed(), 0);
    announce(memory, &mut wanted, (0x2000, 0x100, 0x35));
    let need = promised_for(host);
    assert!(need > fill && copy_queue::owed_fed() == need);
    settling_never_waits_for_the_turn(host, need);
    let waits: [&str; 3] = [
        "the host's run",
        "the wait for a submission",
        "the wait for flights",
    ];
    for (round, wait) in waits.into_iter().enumerate() {
        let byte = 0x36 + u8::try_from(round).unwrap();
        announce(memory, &mut wanted, (0x3000 + round * 0x200, 0x180, byte));
        let need = promised_for(host);
        assert!(copy_queue::owed_fed() == need, "{wait}");
        let (back, list, value) = read_behind(host, &copy, bytes, need);
        let short = copy_queue::finished_on(Lane::Fed) < need;
        let (ended, rescued) = match round {
            0 => waited_watched(host, || host.run_now(&[]).is_ok()),
            1 => {
                let event = crate::residency::Event::new().unwrap();
                waited_watched(host, || host.wait_for(value, &event))
            }
            _ => flights_watched(value),
        };
        assert!(host.run_now(&[]).is_ok());
        list.recycle();
        assert!(
            short,
            "{wait}: the card passed the promised pass before it was made"
        );
        assert!(ended, "{wait} did not wait");
        assert!(
            !rescued,
            "{wait} did not make the pass owed before it waited"
        );
        assert_eq!(copy_queue::owed_fed(), 0, "{wait}");
        assert!(copy_queue::finished_on(Lane::Fed) >= need, "{wait}");
        assert_holds(read_of(&back, size), &wanted, round);
    }
}

/// While another thread holds the fed heap's turn of sends, a wait's
/// settling on `host` returns within a second, the pass `need` left owed,
/// and makes it once the turn is free. The holder lets the turn go after
/// five seconds at most, so a settling that waits for it ends.
fn settling_never_waits_for_the_turn(host: &crate::host::Host, need: u64) {
    let (took, left) = std::thread::scope(|scope| {
        let (held, holding) = std::sync::mpsc::channel();
        let (go, going) = std::sync::mpsc::channel::<()>();
        let holder = scope.spawn(move || {
            let turn = super::turn();
            held.send(()).unwrap();
            let _ = going.recv_timeout(std::time::Duration::from_secs(5));
            drop(turn);
        });
        holding.recv().unwrap();
        let began = std::time::Instant::now();
        settle(host);
        let took = began.elapsed();
        let left = copy_queue::owed_fed();
        let _ = go.send(());
        holder.join().unwrap();
        (took, left)
    });
    assert!(
        took < std::time::Duration::from_secs(1),
        "a wait's settling waited {took:?} for the turn another thread held"
    );
    assert_eq!(
        left, need,
        "the pass owed was not left to the turn's holder"
    );
    settle(host);
    assert_eq!(copy_queue::owed_fed(), 0);
    assert!(copy_queue::sent_on(Lane::Fed) >= need);
}

/// With flights on for this thread and the thread that lands them held, a
/// flight behind the submit fence's `value` put in the line, the wait for
/// flights to land, beside a watch that lets the landing thread go once no
/// pass of the fed heap's lane is owed, or after [`WATCHED`], so a wait
/// that does not make the pass ends: whether the wait waited, and whether
/// the watch found the pass still owed.
fn flights_watched(value: u64) -> (bool, bool) {
    crate::list::flights::force(true);
    crate::list::flights::drain();
    crate::list::flights::hold_relay(true);
    crate::list::flights::fly(value, &[], 1, Box::new(Landed));
    let (ended, made) = std::thread::scope(|scope| {
        let watch = scope.spawn(|| {
            let made = owed_none_within();
            crate::list::flights::hold_relay(false);
            made
        });
        let ended = crate::list::flights::drain();
        (ended, watch.join().unwrap())
    });
    crate::list::flights::force(false);
    (ended, !made)
}

/// The child test of passes made by several threads at once, in a process
/// of its own as the fed heap's card buffer is made once a process.
const MAKERS_CHILD: &str = "memory::feed::tests::makers_child";

/// On the card, the fed heap's passes promised to submissions: while one
/// thread announces writes, one makes the sender's passes, another a
/// submission's promises and passes of its own and a third the passes
/// owed that threads about to wait for the card make, each pausing at
/// random, and the lane's values are signalled in rising order whoever
/// makes the passes; after each round the card buffer holds every write in
/// the order cut, so no upload memory was cut again before the card had
/// read it.
#[test]
fn passes_made_by_threads_at_once_go_up_in_order() {
    crate::tests::in_own_process(MAKERS_CHILD);
}

/// Waits a random while, by `seed`, of up to 63 yields, so threads making
/// passes meet in every order.
fn pause(seed: &mut u64) {
    *seed = seed
        .wrapping_mul(6_364_136_223_846_793_005)
        .wrapping_add(1_442_695_040_888_963_407);
    for _ in 0..(*seed >> 58) {
        std::thread::yield_now();
    }
}

/// What a thread making the fed heap's passes did: its calls, the passes
/// it sent anything in, or the calls that left a pass promised or found
/// one owed, and the calls that found one owed and after which none was.
type Made = [u64; 3];

/// Calls `call` on `host` until `stop`, once at least, pausing at random by
/// `seed` between calls, each adding to what the thread did: what it did.
fn calls_until(
    host: &'static crate::host::Host,
    stop: &std::sync::atomic::AtomicBool,
    mut seed: u64,
    call: impl Fn(&'static crate::host::Host, &mut Made),
) -> Made {
    let mut made = [0; 3];
    loop {
        made[0] += 1;
        call(host, &mut made);
        if stop.load(std::sync::atomic::Ordering::Acquire) {
            return made;
        }
        pause(&mut seed);
    }
}

/// A sender pass on `host`, counted in `made` where it sent anything.
fn sender_pass(host: &'static crate::host::Host, made: &mut Made) {
    made[1] += u64::from(send_early(host));
}

/// An ask on `host` for the value a submission waits for, as a
/// submission's thread makes it, counted in `made` where it left a pass
/// promised and where it found one owed and left none.
fn submission_ask(host: &'static crate::host::Host, made: &mut Made) {
    let before = copy_queue::owed_fed();
    let need = promised_for(host);
    let after = copy_queue::owed_fed();
    made[1] += u64::from(after != 0 && after == need);
    made[2] += u64::from(before != 0 && after == 0);
}

/// The settling of a thread about to wait for the card on `host`, counted
/// in `made` where it found a pass owed and where none was owed after.
fn waiting_settle(host: &'static crate::host::Host, made: &mut Made) {
    let before = copy_queue::owed_fed();
    settle(host);
    let after = copy_queue::owed_fed();
    made[1] += u64::from(before != 0);
    made[2] += u64::from(before != 0 && after == 0);
}

/// Each way a pass of the fed heap's lane is made on `host`, one after
/// another on this thread, a write of the heap at `memory` announced
/// before each and noted in `wanted`: an ask promises the next pass, the
/// next ask finds it owed and makes it, an ask after a write promises
/// again and a wait's settling makes it, and an ask's promise is made by a
/// sender pass. The values made, each owed till then and signalled after.
fn every_maker(host: &'static crate::host::Host, memory: usize, wanted: &mut [u8]) -> [u64; 3] {
    announce(memory, wanted, (0x4_0000, 0x40, 0x61));
    let first = promised_for(host);
    assert_eq!(copy_queue::owed_fed(), first);
    assert_eq!(promised_for(host), first);
    assert_eq!(copy_queue::owed_fed(), 0);
    announce(memory, wanted, (0x4_0100, 0x2000, 0x62));
    let second = promised_for(host);
    assert!(second > first && copy_queue::owed_fed() == second);
    settle(host);
    assert_eq!(copy_queue::owed_fed(), 0);
    announce(memory, wanted, (0x4_3000, 0x10, 0x63));
    let third = promised_for(host);
    assert!(third > second && copy_queue::owed_fed() == third);
    send_early(host);
    assert_eq!(copy_queue::owed_fed(), 0);
    assert!(copy_queue::sent_on(Lane::Fed) >= third);
    [first, second, third]
}

/// The body of [`passes_made_by_threads_at_once_go_up_in_order`]: the
/// fed heap over a 1 MiB reservation filled with 0x11, each way a pass is
/// made taken once on this thread, then rounds in which this thread
/// announces thousands of writes, mostly small, a few large, a pause after
/// each, while one thread makes sender passes, another asks for the value
/// a submission waits for, promising or making passes, and a third settles
/// as a thread about to wait for the card does; after each round a
/// submission's send and a read back that must hold every write in cut
/// order, nothing owed. Every value the lane signalled rose over the last,
/// the values each way made among them, and every thread called in every
/// round. Nothing where the passes are not promised.
#[test]
fn makers_child() {
    if !crate::tests::own_process(MAKERS_CHILD) {
        return;
    }
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    if !decide_lane_tested() {
        return;
    }
    let size = 1 << 20;
    let Some((memory, copy)) = fed_heap(host, size) else {
        return;
    };
    let mut wanted = vec![0x11_u8; size];
    let made_once = every_maker(host, memory, &mut wanted);
    let mut seed = 0x0DD5_EED5_u64;
    let mut byte = 0x20_u8;
    let mut threads = [[0_u64; 3]; 3];
    for round in 0..8_u64 {
        let stop = std::sync::atomic::AtomicBool::new(false);
        std::thread::scope(|scope| {
            let makers = [
                scope.spawn(|| calls_until(host, &stop, 0x5E4D + round, sender_pass)),
                scope.spawn(|| calls_until(host, &stop, 0x4E1F + round, submission_ask)),
                scope.spawn(|| calls_until(host, &stop, 0x5E77 + round, waiting_settle)),
            ];
            for _ in 0..20_000_usize {
                seed = seed
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                let draw = usize::try_from(seed >> 33).unwrap();
                let length = if draw % 64 == 0 {
                    4_097 + draw % 30_000
                } else {
                    1 + draw % 256
                };
                let at = (draw / 7) % (size - length);
                byte = byte.wrapping_add(1).max(0x20);
                assert!(ravana_sys::safe::write(memory + at, &vec![byte; length]));
                written(memory + at, length, Event::WriteBack);
                wanted[at..at + length].fill(byte);
                pause(&mut seed);
            }
            stop.store(true, std::sync::atomic::Ordering::Release);
            for (total, maker) in threads.iter_mut().zip(makers) {
                for (sum, made) in total.iter_mut().zip(maker.join().unwrap()) {
                    *sum += made;
                }
            }
        });
        send(host);
        assert_eq!(copy_queue::owed_fed(), 0, "round {round}");
        let read = read_back(
            host,
            &copy.shader_buffer().resource,
            0,
            u64::try_from(size).unwrap(),
        );
        assert_holds(&read, &wanted, usize::try_from(round).unwrap());
    }
    let signals = copy_queue::FED_SIGNALS_TESTED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    let backwards = signals.windows(2).position(|pair| pair[0] >= pair[1]);
    assert_eq!(
        backwards,
        None,
        "signals {:?}",
        &signals[..signals.len().min(64)]
    );
    let made = format!(
        "{} signalled, sender {:?}, submission {:?}, waiting {:?}",
        signals.len(),
        threads[0],
        threads[1],
        threads[2]
    );
    assert!(
        made_once.iter().all(|value| signals.contains(value)),
        "{made_once:?}: {made}"
    );
    assert!(threads.iter().all(|done| done[0] >= 8), "{made}");
}

/// The child test of a sender pass with a pass of the fed heap's lane owed,
/// in a process of its own as the fed heap's card buffer is made once a
/// process.
const OWED_FIRST_CHILD: &str = "memory::feed::tests::owed_first_child";

/// On the card, the fed heap's passes promised to submissions: a sender
/// pass with a pass owed makes it before the buffer objects' uploads, so
/// the pass is signalled while their send waits for its turn.
#[test]
fn a_sender_pass_makes_the_pass_owed_before_the_objects_uploads() {
    crate::tests::in_own_process(OWED_FIRST_CHILD);
}

/// The body of
/// [`a_sender_pass_makes_the_pass_owed_before_the_objects_uploads`]: the
/// fed heap over a 256 KiB reservation filled with 0x11, a write announced
/// and the next pass promised for it; while this thread holds the buffer
/// objects' turn of sends, a sender pass on another thread must signal the
/// pass owed within ten seconds, the turn then let go and the pass ended.
/// Nothing is owed after, and a read back holds the write. Nothing where
/// the passes are not promised.
#[test]
fn owed_first_child() {
    if !crate::tests::own_process(OWED_FIRST_CHILD) {
        return;
    }
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    if !decide_lane_tested() {
        return;
    }
    let size = 256 << 10;
    let Some((memory, copy)) = fed_heap(host, size) else {
        return;
    };
    let mut wanted = vec![0x11_u8; size];
    announce(memory, &mut wanted, (0x5000, 0x300, 0x71));
    let need = promised_for(host);
    assert!(need > 0 && copy_queue::owed_fed() == need);
    let objects = crate::memory::uploaded::turn_tested();
    let signalled = std::thread::scope(|scope| {
        let pass = scope.spawn(|| crate::memory::sender::pass(host));
        let start = std::time::Instant::now();
        while copy_queue::sent_on(Lane::Fed) < need && start.elapsed() < WATCHED {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        let signalled = copy_queue::sent_on(Lane::Fed) >= need;
        drop(objects);
        pass.join().unwrap();
        signalled
    });
    assert!(
        signalled,
        "the pass owed waited for the buffer objects' turn of sends"
    );
    assert_eq!(copy_queue::owed_fed(), 0);
    let read = read_back(
        host,
        &copy.shader_buffer().resource,
        0,
        u64::try_from(size).unwrap(),
    );
    assert_holds(&read, &wanted, 0);
}

/// The child bench of what a submission's fed copies cost the threads that
/// send it, in a process of its own as the fed heap's card buffer is made
/// once a process.
const COSTS_CHILD: &str = "memory::feed::tests::costs_child";

/// A bench of what a busy frame's submission's fed copies cost the threads
/// that send it, with the heap's passes promised to submissions and at
/// `RAVANA_FEED_PROMISED=0`, each in a process of its own,
/// [`costs_child`]: prints what each measured.
#[test]
#[ignore = "bench: cargo test --release -p ravana-graphics fed_copies_cost -- --ignored --nocapture"]
#[expect(clippy::print_stdout, reason = "a bench tells its numbers")]
fn fed_copies_cost() {
    for variables in [&[][..], &[("RAVANA_FEED_PROMISED", "0")][..]] {
        let told = crate::tests::in_own_process_told(COSTS_CHILD, variables);
        for line in told
            .lines()
            .filter_map(|line| line.find("fed copies").map(|at| &line[at..]))
        {
            println!("{line}");
        }
    }
}

/// The median and the 90th percentile of `times`, in microseconds to the
/// hundredth; 0 for none.
fn spread(times: &mut [std::time::Duration]) -> (String, String) {
    times.sort_unstable();
    let at = |share: usize| {
        let nanos = times
            .get((times.len() * share / 100).min(times.len().saturating_sub(1)))
            .map_or(0, std::time::Duration::as_nanos);
        format!("{}.{:02}", nanos / 1_000, nanos % 1_000 / 10)
    };
    (at(50), at(90))
}

/// The body of [`fed_copies_cost`]: the fed heap over a 4 MiB reservation,
/// then 200 rounds of about 500 writes announced, mostly of up to 4 KiB, a
/// few larger, the card caught up every 10 rounds. Timed after each round:
/// with the passes promised to submissions, the submitting thread's ask
/// for the value its lists wait for, then the pass the sender would make,
/// made here; at `RAVANA_FEED_PROMISED=0`, the send of every copy cut so
/// far a submission sent apart makes. Prints the copies taken and uploaded
/// a round and the medians and 90th percentiles in microseconds.
#[test]
#[expect(clippy::print_stdout, reason = "a bench tells its numbers")]
fn costs_child() {
    if !crate::tests::own_process(COSTS_CHILD) {
        return;
    }
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let promised = decide_lane_tested();
    let size = 4 << 20;
    let Some((memory, _copy)) = fed_heap(host, size) else {
        return;
    };
    send(host);
    let mut seed = 0xC057_5EED_u64;
    let (mut asks, mut passes) = (Vec::new(), Vec::new());
    for round in 0..200 {
        for _ in 0..500 {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            let draw = usize::try_from(seed >> 33).unwrap();
            let length = if draw % 50 == 0 {
                4_097 + draw % 60_000
            } else {
                64 + draw % 4_032
            };
            let at = (draw / 13) % (size - length);
            assert!(ravana_sys::safe::write(memory + at, &vec![0x5A; length]));
            written(memory + at, length, Event::WriteBack);
        }
        let began = std::time::Instant::now();
        if promised {
            let _ = promised_for(host);
            asks.push(began.elapsed());
            let began = std::time::Instant::now();
            settle(host);
            passes.push(began.elapsed());
        } else {
            send_through(host, cut_until());
            asks.push(began.elapsed());
        }
        if round % 10 == 9 {
            assert!(host.run_now(&[]).is_ok());
        }
    }
    assert_eq!(copy_queue::owed_fed(), 0);
    let [taken, uploaded] =
        [0, 1].map(|at| super::MERGES[at].load(std::sync::atomic::Ordering::Relaxed) / 200);
    let (ask_median, ask_tail) = spread(&mut asks);
    let (pass_median, pass_tail) = spread(&mut passes);
    println!(
        "fed copies of a 500-write submission, promised {promised}, {taken} copies taken and {uploaded} uploaded a round: the sending threads' share median {ask_median} us, p90 {ask_tail} us; the pass made apart median {pass_median} us, p90 {pass_tail} us"
    );
}

/// The child test for announcements from many threads at once, in a
/// process of its own as the fed heap's card buffer is made once a
/// process.
const MANY_CHILD: &str = "memory::feed::tests::many_child";

/// On the card: eight threads announcing writes into parts of the heap of
/// their own while this thread sends the copies cut so far, the marks on
/// the ring, leave the card buffer byte for byte as title memory.
#[test]
fn announcements_from_many_threads_go_up_byte_for_byte() {
    crate::tests::in_own_process(MANY_CHILD);
}

/// [`announcements_from_many_threads_go_up_byte_for_byte`] with the marks
/// under the feed's lock, `RAVANA_FEED_MARKS=0`.
#[test]
fn announcements_from_many_threads_marked_under_the_lock_go_up_byte_for_byte() {
    crate::tests::in_own_process_with(MANY_CHILD, &[("RAVANA_FEED_MARKS", "0")]);
}

/// [`announcements_from_many_threads_go_up_byte_for_byte`] with every
/// announcement under the feed's lock, no thread's lane taking the small
/// ones, `RAVANA_FEED_LANES=0`.
#[test]
fn announcements_from_many_threads_off_their_lanes_go_up_byte_for_byte() {
    crate::tests::in_own_process_with(MANY_CHILD, &[("RAVANA_FEED_LANES", "0")]);
}

/// The threads announcing at once in [`many_child`] and [`announcing_child`].
const ANNOUNCERS: usize = 8;

/// A thread's draws of writes for its part of `part` bytes, from `seed`:
/// mostly up to 4 KiB, one in ten up to 24 KiB, at random places in it.
fn draws(seed: u64, part: usize) -> impl FnMut() -> (usize, usize) {
    let mut seed = seed;
    move || {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        let draw = usize::try_from(seed >> 33).unwrap();
        let length = if draw.is_multiple_of(10) {
            4_097 + draw % 20_000
        } else {
            1 + draw % 4_096
        };
        (draw / 11 % (part - length), length)
    }
}

/// The body of [`announcements_from_many_threads_go_up_byte_for_byte`]:
/// the fed heap over a 2 MiB reservation filled with 0x11, then
/// [`ANNOUNCERS`] threads each writing and announcing 3,000 writes of a
/// byte value each in a part of the heap of its own while this thread
/// makes sends of every kind in turn until they are done; then a
/// submission's send, nothing left owed, and the card buffer read back,
/// which must hold every part's newest bytes.
#[test]
fn many_child() {
    if !crate::tests::own_process(MANY_CHILD) {
        return;
    }
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let _ = decide_lane_tested();
    let size = 2 << 20;
    let Some((memory, copy)) = fed_heap(host, size) else {
        return;
    };
    send(host);
    let part = size / ANNOUNCERS;
    let done = std::sync::atomic::AtomicUsize::new(0);
    let wanted: Vec<Vec<u8>> = std::thread::scope(|scope| {
        let threads: Vec<_> = (0..ANNOUNCERS)
            .map(|thread| {
                let done = &done;
                scope.spawn(move || {
                    let base = memory + thread * part;
                    let mut wanted = vec![0x11_u8; part];
                    let mut next = draws(0xA11_0CA7 + u64::try_from(thread).unwrap(), part);
                    for write in 0..3_000_usize {
                        let (at, length) = next();
                        let byte = u8::try_from(0x20 + write % 200).unwrap();
                        assert!(ravana_sys::safe::write(base + at, &vec![byte; length]));
                        written(base + at, length, Event::WriteBack);
                        wanted[at..at + length].fill(byte);
                    }
                    done.fetch_add(1, std::sync::atomic::Ordering::Release);
                    wanted
                })
            })
            .collect();
        let mut turn = 0_usize;
        while done.load(std::sync::atomic::Ordering::Acquire) < ANNOUNCERS {
            match turn % 3 {
                0 => {
                    send(host);
                }
                1 => {
                    send_early(host);
                }
                _ => {
                    send_through(host, cut_until());
                }
            }
            turn += 1;
            if turn.is_multiple_of(16) {
                assert!(host.run_now(&[]).is_ok());
            }
        }
        threads
            .into_iter()
            .map(|thread| thread.join().unwrap())
            .collect()
    });
    send(host);
    settle(host);
    assert_eq!(copy_queue::owed_fed(), 0);
    let read = read_back(
        host,
        &copy.shader_buffer().resource,
        0,
        u64::try_from(size).unwrap(),
    );
    for (thread, wanted) in wanted.iter().enumerate() {
        assert_holds(&read[thread * part..(thread + 1) * part], wanted, thread);
    }
}

/// The child bench of what announcements cost the threads that make them,
/// in a process of its own as the fed heap's card buffer is made once a
/// process.
const ANNOUNCING_CHILD: &str = "memory::feed::tests::announcing_child";

/// A bench of what announcing the fed heap's writes costs the title's
/// threads, the marks on the ring and at `RAVANA_FEED_MARKS=0` in turn,
/// three times each, every one in a process of its own,
/// [`announcing_child`]: prints what each measured.
#[test]
#[ignore = "bench: cargo test --release -p ravana-graphics announcements_cost -- --ignored --nocapture"]
#[expect(clippy::print_stdout, reason = "a bench tells its numbers")]
fn announcements_cost() {
    for _ in 0..3 {
        for variables in [&[][..], &[("RAVANA_FEED_MARKS", "0")][..]] {
            let told = crate::tests::in_own_process_told(ANNOUNCING_CHILD, variables);
            for line in told
                .lines()
                .filter_map(|line| line.find("announcements").map(|at| &line[at..]))
            {
                println!("{line}");
            }
        }
    }
}

/// The body of [`announcements_cost`]: the fed heap over a 4 MiB
/// reservation, then one thread and then [`ANNOUNCERS`] at once each
/// announcing 20,000 writes in a part of the heap of its own, mostly up to
/// 4 KiB, while this thread makes a sender's pass every half millisecond
/// and a submission's send every eighth turn, the card caught up every
/// 64th. Prints the nanoseconds an announcement took on its thread, the
/// median of the threads and the slowest, and the whole time.
#[test]
#[expect(clippy::print_stdout, reason = "a bench tells its numbers")]
fn announcing_child() {
    if !crate::tests::own_process(ANNOUNCING_CHILD) {
        return;
    }
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let _ = decide_lane_tested();
    let size = 4 << 20;
    let Some((memory, _copy)) = fed_heap(host, size) else {
        return;
    };
    send(host);
    let marks = super::marks_on();
    for threads in [1, ANNOUNCERS] {
        let part = size / threads;
        let done = std::sync::atomic::AtomicUsize::new(0);
        let began = std::time::Instant::now();
        let mut each: Vec<u128> = std::thread::scope(|scope| {
            let announcing: Vec<_> = (0..threads)
                .map(|thread| {
                    let done = &done;
                    scope.spawn(move || {
                        let base = memory + thread * part;
                        let mut next = draws(0xC0_57 + u64::try_from(thread).unwrap(), part);
                        let began = std::time::Instant::now();
                        for _ in 0..20_000 {
                            let (at, length) = next();
                            written(base + at, length, Event::WriteBack);
                        }
                        let took = began.elapsed().as_nanos() / 20_000;
                        done.fetch_add(1, std::sync::atomic::Ordering::Release);
                        took
                    })
                })
                .collect();
            let mut turn = 0_usize;
            while done.load(std::sync::atomic::Ordering::Acquire) < threads {
                std::thread::sleep(std::time::Duration::from_micros(500));
                send_early(host);
                turn += 1;
                if turn.is_multiple_of(8) {
                    send(host);
                }
                if turn.is_multiple_of(64) {
                    assert!(host.run_now(&[]).is_ok());
                }
            }
            announcing
                .into_iter()
                .map(|thread| thread.join().unwrap())
                .collect()
        });
        send(host);
        assert!(host.run_now(&[]).is_ok());
        each.sort_unstable();
        let median = each[each.len() / 2];
        let slowest = each[each.len() - 1];
        println!(
            "announcements, marks on the ring {marks}, {threads} threads: {median} ns an announcement at the median thread, {slowest} ns at the slowest, {} ms in all",
            began.elapsed().as_millis()
        );
    }
}
