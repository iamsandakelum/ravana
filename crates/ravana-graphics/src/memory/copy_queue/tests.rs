//! The copy queue of bytes sent up: copies cut into runs that write no
//! byte twice, copies whose bytes later ones write left out, copies that
//! go on where the one before ended joined, lists put on the host's queue
//! behind what was sent, the buffers sent into kept until the copies
//! into them have run, and passes of sends promised to submissions whose
//! lists wait for them on the card.

use windows::Win32::Graphics::Direct3D12::ID3D12Resource;
use windows::core::Interface;

use super::{
    Handing, Lane, Up, begin_fed, bucket, bucket_top, finished_on, joins, needs_of, pass,
    percentile, promise, promise_fed, put_fed, runs, send, send_in, sent_on, tell, to_wait, waited,
    waited_on,
};
use crate::memory::arena::{Arenas, Piece, Want};
use crate::memory::factory::{Buffer, Kind, make};

/// The copy of `length` bytes from `past` bytes into `piece` to `at` of
/// `to`.
fn copy_of<'a>(
    to: &'a ID3D12Resource,
    at: u64,
    piece: &'a Piece,
    past: u64,
    length: u64,
) -> Up<'a> {
    Up {
        to,
        at,
        from: &piece.buffer.resource,
        offset: piece.offset + past,
        length,
    }
}

/// A copy all of whose bytes later copies of the send write is left out;
/// one that shares a byte with an earlier copy of its run begins the next
/// run; copies to other buffers, or apart in one, share a run.
#[test]
fn runs_write_each_byte_once() {
    assert_eq!(runs(&[]), Vec::<Vec<usize>>::new());
    assert_eq!(
        runs(&[(1, 0, 16), (1, 16, 16), (2, 0, 16)]),
        [vec![0, 1, 2]]
    );
    assert_eq!(runs(&[(1, 0, 16), (1, 0, 16)]), [vec![1]]);
    assert_eq!(
        runs(&[(1, 0, 32), (1, 8, 8), (1, 0, 8)]),
        [vec![0], vec![1, 2]]
    );
    assert_eq!(runs(&[(1, 8, 8), (1, 0, 32)]), [vec![1]]);
    assert_eq!(
        runs(&[(1, 0, 16), (2, 0, 16), (1, 8, 16), (2, 16, 4)]),
        [vec![0, 1], vec![2, 3]]
    );
}

/// A copy joins the one before it only when it goes on where that one
/// ended both in the buffer it writes and in the upload buffer it reads;
/// a gap, another buffer or a step back on either side begins a copy of
/// its own, and a run of many joins whole.
#[test]
fn copies_that_go_on_join() {
    assert_eq!(joins(&[]), Vec::<(usize, u64)>::new());
    assert_eq!(
        joins(&[(1, 0, 9, 0, 16), (1, 16, 9, 16, 16), (1, 32, 9, 32, 8)]),
        [(0, 40)]
    );
    assert_eq!(
        joins(&[(1, 0, 9, 0, 16), (1, 20, 9, 16, 16)]),
        [(0, 16), (1, 16)]
    );
    assert_eq!(
        joins(&[(1, 0, 9, 0, 16), (1, 16, 9, 20, 16)]),
        [(0, 16), (1, 16)]
    );
    assert_eq!(
        joins(&[(1, 0, 9, 0, 16), (2, 16, 9, 16, 16), (2, 32, 8, 32, 4)]),
        [(0, 16), (1, 16), (2, 4)]
    );
    assert_eq!(
        joins(&[(1, 16, 9, 16, 16), (1, 0, 9, 0, 16)]),
        [(0, 16), (1, 16)]
    );
}

/// On the card: bytes cut from an arena and sent up into a buffer of the
/// card's own, the later of two sends writing over part of the earlier,
/// are there for a list put on the host's queue after them, which waits for
/// the copy queue, and the copy queue's fence passes the second send.
#[test]
fn lists_go_behind_what_was_sent_up() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let target = make(host, Kind::Unordered, 4096).unwrap();
    let mut arenas = Arenas::new();
    let mut made = Some(
        Want {
            length: 256,
            own: false,
        }
        .make(host)
        .unwrap(),
    );
    let first = arenas.cut_from(256, &mut made, 0).unwrap();
    first.fill(&[0x21; 256]);
    let sent = send(
        host,
        &[copy_of(&target.resource, 0, &first, 0, 256)],
        Vec::new(),
    )
    .unwrap();
    let second = arenas.cut(64, 0).unwrap();
    second.fill(&[0x43; 64]);
    let later = send(
        host,
        &[copy_of(&target.resource, 128, &second, 0, 64)],
        Vec::new(),
    )
    .unwrap();
    assert_eq!(later, sent + 1);
    let back = make(host, Kind::ReadBack, 256).unwrap();
    let mut list = crate::list::host::HostList::fresh(host).unwrap();
    unsafe {
        list.list()
            .CopyBufferRegion(&back.resource, 0, &target.resource, 0, 256);
    }
    assert!(list.close().is_ok());
    assert!(host.run_now(&[list.command_list()]).is_ok());
    list.recycle();
    let read = unsafe {
        std::slice::from_raw_parts(std::ptr::with_exposed_provenance::<u8>(back.cpu), 256)
    };
    assert!(read[..128].iter().all(|&byte| byte == 0x21), "{read:?}");
    assert!(read[128..192].iter().all(|&byte| byte == 0x43), "{read:?}");
    assert!(read[192..].iter().all(|&byte| byte == 0x21), "{read:?}");
    assert!(super::finished() >= later);
}

/// On the card: a buffer let go by its maker as soon as copies into it are
/// sent is kept once, however many of the send's copies write it, until
/// the copy queue's fence has passed the send, and let go at the next send
/// after that; the test lets go of nothing a send still reads or writes.
#[test]
fn sends_keep_what_they_write_until_they_have_run() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let held = |raw: usize| {
        super::track(Lane::Shared)
            .held
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .filter(|(_, resource)| resource.as_raw().addr() == raw)
            .count()
    };
    let run_behind = || {
        let mut list = crate::list::host::HostList::fresh(host).unwrap();
        assert!(list.close().is_ok());
        assert!(host.run_now(&[list.command_list()]).is_ok());
        list.recycle();
    };
    let target = make(host, Kind::Unordered, 4096).unwrap();
    let other = make(host, Kind::Unordered, 4096).unwrap();
    let (raw, other_raw) = (
        target.resource.as_raw().addr(),
        other.resource.as_raw().addr(),
    );
    let mut arenas = Arenas::new();
    let mut made = Some(
        Want {
            length: 256,
            own: false,
        }
        .make(host)
        .unwrap(),
    );
    let piece = arenas.cut_from(256, &mut made, 0).unwrap();
    piece.fill(&[0x5a; 256]);
    let up = |to: &Buffer, at: u64| (to.resource.clone(), at);
    let send_to = |copies: &[(ID3D12Resource, u64)]| {
        let ups: Vec<Up<'_>> = copies
            .iter()
            .map(|(to, at)| copy_of(to, *at, &piece, *at, 128))
            .collect();
        send(host, &ups, Vec::new())
    };
    let sent = send_to(&[up(&target, 0), up(&target, 128)]).unwrap();
    drop(target);
    assert_eq!(held(raw), 1);
    run_behind();
    assert!(super::finished() >= sent);
    let later = send_to(&[up(&other, 0)]).unwrap();
    assert_eq!(held(raw), 0);
    assert_eq!(held(other_raw), 1);
    run_behind();
    assert!(super::finished() >= later);
}

/// On the card: a send whose copies write two buffers by turns keeps each
/// of them once until the copy queue's fence has passed it, and its bytes
/// are there after.
#[test]
fn a_send_keeps_each_buffer_it_writes_once() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let held = |raw: usize| {
        super::track(Lane::Shared)
            .held
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .filter(|(_, resource)| resource.as_raw().addr() == raw)
            .count()
    };
    let one = make(host, Kind::Unordered, 4096).unwrap();
    let two = make(host, Kind::Unordered, 4096).unwrap();
    let mut arenas = Arenas::new();
    let mut made = Some(
        Want {
            length: 512,
            own: false,
        }
        .make(host)
        .unwrap(),
    );
    let piece = arenas.cut_from(512, &mut made, 0).unwrap();
    piece.fill(&[0x3c; 512]);
    let ups = [
        copy_of(&one.resource, 0, &piece, 0, 128),
        copy_of(&two.resource, 0, &piece, 0, 128),
        copy_of(&one.resource, 128, &piece, 128, 128),
        copy_of(&two.resource, 128, &piece, 128, 128),
        copy_of(&one.resource, 256, &piece, 256, 128),
    ];
    let sent = send(host, &ups, Vec::new()).unwrap();
    assert_eq!(held(one.resource.as_raw().addr()), 1);
    assert_eq!(held(two.resource.as_raw().addr()), 1);
    let back = make(host, Kind::ReadBack, 384).unwrap();
    let mut list = crate::list::host::HostList::fresh(host).unwrap();
    unsafe {
        list.list()
            .CopyBufferRegion(&back.resource, 0, &one.resource, 0, 384);
    }
    assert!(list.close().is_ok());
    assert!(host.run_now(&[list.command_list()]).is_ok());
    list.recycle();
    let read = unsafe {
        std::slice::from_raw_parts(std::ptr::with_exposed_provenance::<u8>(back.cpu), 384)
    };
    assert!(read.iter().all(|&byte| byte == 0x3c), "{read:?}");
    assert!(super::finished() >= sent);
}

/// On WARP beside the card: while bytes sent up on the card's copy queue
/// are held back there behind a fence nothing has signalled, a submission
/// of a host made on WARP runs and is waited for, its queue not told to
/// wait for the copy queue's fence, which WARP's device would refuse and
/// the run end on; once the fence is signalled, a submission of the card's
/// host waits for the copies, which then have run. The WARP host is made
/// before the copy queue is held: making it waits for WARP's turn, and a
/// test holding that turn may itself wait for the copy queue.
#[test]
fn only_the_copy_queue_s_device_waits_for_it() {
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_COMMAND_LIST_TYPE_DIRECT, D3D12_FENCE_FLAG_NONE, ID3D12CommandAllocator, ID3D12Fence,
        ID3D12GraphicsCommandList,
    };
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter1, IDXGIFactory4,
    };
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let target = make(host, Kind::Unordered, 4096).unwrap();
    let mut arenas = Arenas::new();
    let mut made = Some(
        Want {
            length: 256,
            own: false,
        }
        .make(host)
        .unwrap(),
    );
    let piece = arenas.cut_from(256, &mut made, 0).unwrap();
    piece.fill(&[0x66; 256]);
    let factory: IDXGIFactory4 =
        unsafe { CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)) }.unwrap();
    let adapter: IDXGIAdapter1 = unsafe { factory.EnumWarpAdapter() }.unwrap();
    let warp = crate::host::Host::on(Some(&adapter)).unwrap();
    let allocator: ID3D12CommandAllocator = unsafe {
        warp.device()
            .CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)
    }
    .unwrap();
    let list: ID3D12GraphicsCommandList = unsafe {
        warp.device()
            .CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)
    }
    .unwrap();
    unsafe { list.Close() }.unwrap();
    let copies = super::queue(host).unwrap();
    let gate: ID3D12Fence = unsafe { host.device().CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
    unsafe { copies.queue.Wait(&gate, 1) }.unwrap();
    let up = Up {
        to: &target.resource,
        at: 0,
        from: &piece.buffer.resource,
        offset: piece.offset,
        length: 256,
    };
    let sent = send(host, &[up], Vec::new()).unwrap();
    assert!(super::finished() < sent);
    assert!(warp.run_now(&[Some(list.cast().unwrap())]).is_ok());
    assert!(super::finished() < sent);
    unsafe { gate.Signal(1) }.unwrap();
    let mut after = crate::list::host::HostList::fresh(host).unwrap();
    assert!(after.close().is_ok());
    assert!(host.run_now(&[after.command_list()]).is_ok());
    after.recycle();
    assert!(super::finished() >= sent);
}

/// The fence's values: each handed out above the last; a promise hands out
/// one value for the next pass, the same however often it is asked, which
/// that pass takes as owed as it begins, the pass after it a new one.
#[test]
fn promises_go_to_the_next_pass() {
    let mut handing = Handing {
        last: 7,
        ..Handing::new()
    };
    assert_eq!(handing.begin(), (8, false));
    assert_eq!(handing.promise(), 9);
    assert_eq!(handing.promise(), 9);
    assert_eq!(handing.begin(), (9, true));
    assert_eq!(handing.begin(), (10, false));
    assert_eq!(handing.promise(), 11);
    assert_eq!(handing.begin(), (11, true));
    assert_eq!(handing.hand(), 12);
}

/// On the card: a list put on the host's queue after a promise waits there
/// for the pass promised, which another thread makes only once that queue
/// was told to wait for it, and reads the bytes the pass sent up, the
/// fence signalled to the value promised; a pass promised with nothing to
/// send still signals its value, and one neither promised nor sending
/// signals nothing.
#[test]
fn lists_wait_on_the_card_for_a_promised_pass() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let target = make(host, Kind::Unordered, 4096).unwrap();
    let mut arenas = Arenas::new();
    let mut made = Some(
        Want {
            length: 256,
            own: false,
        }
        .make(host)
        .unwrap(),
    );
    let piece = arenas.cut_from(256, &mut made, 0).unwrap();
    piece.fill(&[0x7c; 256]);
    let (to, from, offset) = (
        target.resource.clone(),
        piece.buffer.resource.clone(),
        piece.offset,
    );
    let back = make(host, Kind::ReadBack, 256).unwrap();
    let mut list = crate::list::host::HostList::fresh(host).unwrap();
    unsafe {
        list.list()
            .CopyBufferRegion(&back.resource, 0, &target.resource, 0, 256);
    }
    assert!(list.close().is_ok());
    let promised = promise(host).unwrap();
    let (told, went, signalled) = std::thread::scope(|scope| {
        let passer = scope.spawn(move || {
            let began = std::time::Instant::now();
            while waited() < promised && began.elapsed() < std::time::Duration::from_secs(20) {
                std::thread::yield_now();
            }
            let told = waited() >= promised;
            let up = Up {
                to: &to,
                at: 0,
                from: &from,
                offset,
                length: 256,
            };
            let mut went = false;
            let signalled = pass(host, |pass| {
                went = send_in(pass, host, &[up], Vec::new());
            });
            (told, went, signalled)
        });
        let ran = host.run_now(&[list.command_list()]).is_ok();
        let outcome = passer.join().unwrap();
        assert!(ran);
        outcome
    });
    list.recycle();
    assert!(told, "the host's queue was not told to wait for the pass");
    assert!(went);
    assert_eq!(signalled, Some(promised));
    let read = unsafe {
        std::slice::from_raw_parts(std::ptr::with_exposed_provenance::<u8>(back.cpu), 256)
    };
    assert!(read.iter().all(|&byte| byte == 0x7c), "{read:?}");
    assert!(super::finished() >= promised);
    let owed = promise(host).unwrap();
    assert!(owed > promised);
    assert_eq!(pass(host, |_| {}), Some(owed));
    assert_eq!(pass(host, |_| {}), None);
    let mut after = crate::list::host::HostList::fresh(host).unwrap();
    assert!(after.close().is_ok());
    assert!(host.run_now(&[after.command_list()]).is_ok());
    after.recycle();
    assert!(super::finished() >= owed);
}

/// A run's lists wait for the pass of the fed heap's lane promised to their
/// own submission: promised the next pass, which begins with that value,
/// then the next submission promised the pass after, the host's queue
/// queueing the first's lists is told to wait for the first value, not the
/// later one every pass so far would give; the later is told after, and a
/// need below what a queue was told puts no wait. The lanes are told
/// apart.
#[test]
fn each_submission_waits_for_its_own_fed_pass() {
    let mut handing = Handing::new();
    let first = handing.promise();
    assert_eq!(handing.begin(), (first, true));
    let second = handing.promise();
    assert!(second > first);
    let mut told = [0, 0];
    assert!(tell(&mut told, Lane::Fed, first));
    assert_eq!(told, [0, first]);
    assert!(tell(&mut told, Lane::Shared, 3));
    assert!(tell(&mut told, Lane::Fed, second));
    assert!(!tell(&mut told, Lane::Fed, first));
    assert!(!tell(&mut told, Lane::Fed, second));
    assert_eq!(told, [3, second]);
}

/// What a host's queue is told to wait for as lists are put on it, each
/// queue told apart: a run's lists put after the next run was promised the
/// pass after theirs wait for their own pass of the fed heap's lane, the
/// next run's lists for the next; lists needing no more than the queue was
/// told, or Ravana's own needing the passes already on the queue, put no
/// wait; another queue's own lists wait for the passes already on the
/// queue and the shared lane's value promised, not the fed pass promised;
/// a lane whose fence has passed a value puts no wait, the value still
/// told.
#[test]
fn a_queue_waits_for_the_fed_pass_its_lists_need() {
    let mut handing = Handing::new();
    let first = handing.promise();
    assert_eq!(handing.begin(), (first, true));
    let second = handing.promise();
    let none = |_: Lane| 0;
    let (mut main, mut other) = ([0, 0], [0, 0]);
    assert_eq!(
        to_wait(&mut main, needs_of((3, 0), Some(first), 0), none),
        [Some(3), Some(first)]
    );
    assert_eq!(
        to_wait(&mut main, needs_of((3, 0), Some(second), first), none),
        [None, Some(second)]
    );
    assert_eq!(
        to_wait(&mut main, needs_of((3, 0), Some(first), first), none),
        [None, None]
    );
    assert_eq!(
        to_wait(&mut main, needs_of((3, 0), None, first), none),
        [None, None]
    );
    assert_eq!(
        to_wait(&mut other, needs_of((3, 5), None, first), none),
        [Some(5), Some(first)]
    );
    let fed_passed = |lane: Lane| if lane == Lane::Fed { second } else { 0 };
    assert_eq!(
        to_wait(
            &mut other,
            needs_of((3, 5), Some(second), first),
            fed_passed
        ),
        [None, None]
    );
    assert_eq!((main, other), ([3, second], [5, second]));
}

/// The times from a promise to its pass's signal fall in buckets of a
/// microsecond each to 4, then four a doubling, each bucket's top above
/// every time in it and at or below the next's first; the share of times
/// below a bound is read from the buckets' tops.
#[test]
fn promise_times_fall_in_quarter_doublings() {
    for micros in (0..5_000).chain([65_535, 1 << 20, u64::MAX]) {
        let at = bucket(micros);
        assert!(
            micros < bucket_top(at) || at == super::BUCKETS - 1,
            "{micros}"
        );
        assert!(at == 0 || micros >= bucket_top(at - 1), "{micros}");
    }
    let mut times = [0_u64; super::BUCKETS];
    times[bucket(900)] += 98;
    times[bucket(30_000)] += 2;
    assert_eq!(percentile(&times, 50), bucket_top(bucket(900)));
    assert_eq!(percentile(&times, 98), bucket_top(bucket(900)));
    assert_eq!(percentile(&times, 99), bucket_top(bucket(30_000)));
    assert_eq!(percentile(&[0; super::BUCKETS], 50), 0);
}

/// On the card: a submission promised a pass of the fed heap's lane, the
/// pass begun with that value and the next submission promised the pass
/// after it, the first's list put on the host's queue behind its own pass
/// tells that queue the first value, not the second; both passes signal
/// with nothing to send, as promised, and the list runs.
#[test]
fn a_list_is_told_its_own_fed_pass() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let first = promise_fed(host).unwrap();
    let begun = begin_fed(host).unwrap();
    let second = promise_fed(host).unwrap();
    let mut list = crate::list::host::HostList::fresh(host).unwrap();
    assert!(list.close().is_ok());
    host.queue_lists_needing(
        (crate::host::HostQueue::Main, None),
        &[list.command_list()],
        Some(first),
    );
    let told = waited_on(Lane::Fed);
    let signalled = put_fed(host, begun, &[], Vec::new());
    let next = begin_fed(host).unwrap();
    let then = put_fed(host, next, &[], Vec::new());
    assert!(host.run_now(&[]).is_ok());
    list.recycle();
    assert_eq!((begun.value(), begun.owed()), (first, true));
    assert!(second > first);
    assert_eq!(
        told, first,
        "the queue was told {told}, the pass was {first}"
    );
    assert_eq!(signalled, Some(first));
    assert_eq!((next.value(), then), (second, Some(second)));
    assert_eq!(super::owed_fed(), 0);
    assert!(finished_on(Lane::Fed) >= second);
}

/// The test of sends that overlap, touch and come out of order, run in a
/// process of its own with the copy queue's runs planned over maps.
const ORDER_GIVEN: &str =
    "memory::copy_queue::tests::sends_leave_on_the_card_the_bytes_the_order_given_leaves";

/// [`sends_leave_on_the_card_the_bytes_the_order_given_leaves`] with
/// `RAVANA_COPY_PLANS_SORTED=0`, in a process of its own as the switch is
/// read once.
#[test]
fn sends_planned_over_maps_leave_the_same_bytes() {
    crate::tests::in_own_process_with(ORDER_GIVEN, &[("RAVANA_COPY_PLANS_SORTED", "0")]);
}

/// On the card: rounds of sends whose copies overlap, touch, nest and come
/// out of order, from pieces of upload memory each filled with a byte of
/// its own, leave in the buffer they write the bytes that writing every
/// copy in the order given leaves, read back after each round by a list
/// the host's queue runs behind them; each send's value is above the
/// last, the host's queue was told to wait for it and the fence has passed
/// it, and a send of several runs made one call where they go in one
/// list.
#[test]
fn sends_leave_on_the_card_the_bytes_the_order_given_leaves() {
    order_given(Lane::Shared);
}

/// [`sends_leave_on_the_card_the_bytes_the_order_given_leaves`] with the
/// sends made as passes of the fed heap's lane, each begun and put in turn.
#[test]
fn fed_passes_leave_on_the_card_the_bytes_the_order_given_leaves() {
    order_given(Lane::Fed);
}

/// A send of `ups` on `host` in `lane`: a send of the shared lane, or a
/// pass of the fed heap's begun and put at once; its value.
fn send_on(host: &crate::host::Host, lane: Lane, ups: &[Up<'_>]) -> Option<u64> {
    match lane {
        Lane::Shared => send(host, ups, Vec::new()),
        Lane::Fed => put_fed(host, begin_fed(host)?, ups, Vec::new()),
    }
}

/// The body of [`sends_leave_on_the_card_the_bytes_the_order_given_leaves`],
/// its sends made in `lane`.
fn order_given(lane: Lane) {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let size = 8192_usize;
    let target = make(host, Kind::Unordered, 8192).unwrap();
    let back = make(host, Kind::ReadBack, 8192).unwrap();
    let mut arenas = Arenas::new();
    let mut made = Want {
        length: 1 << 20,
        own: false,
    }
    .make(host);
    let mut seed = 0x51F1_5EED_u64;
    let mut next = |below: u64| {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (seed >> 33) % below
    };
    let mut wanted = vec![0_u8; size];
    let mut pieces: Vec<Piece> = Vec::new();
    let mut sent_before = None;
    let one_list = super::ONE_LIST.on() && crate::list::barrier::enhanced(host.device());
    let mut runs_seen = 0;
    for round in 0..32_u64 {
        let count = 1 + next(160);
        let mut copies: Vec<(u64, u64, Piece)> = Vec::new();
        for place in 0..count {
            let (at, length) = match round % 4 {
                0 => (place * 48 % 8_000, 48),
                1 => (next(8_000 / 16) * 16, 16 + next(8) * 16),
                2 => (next(7_900), 1 + next(300)),
                _ => (8_000 - (place * 64 % 8_000), 64 + next(2) * 32),
            };
            let length = length.min(8_192 - at);
            let piece = arenas.cut_from(length, &mut made, 0).unwrap();
            let byte = u8::try_from((round * 37 + place) % 251 + 1).unwrap();
            piece.fill(&vec![byte; usize::try_from(length).unwrap()]);
            let from = usize::try_from(at).unwrap();
            wanted[from..from + usize::try_from(length).unwrap()].fill(byte);
            copies.push((at, length, piece));
        }
        let ups: Vec<Up<'_>> = copies
            .iter()
            .map(|(at, length, piece)| copy_of(&target.resource, *at, piece, 0, *length))
            .collect();
        let planned = planned_runs(&ups);
        runs_seen = runs_seen.max(planned);
        let value = send_on(host, lane, &ups).unwrap();
        let wanted_calls = if one_list { 1 } else { planned };
        assert_eq!(
            super::LAST_CALLS.get(),
            u64::try_from(wanted_calls).unwrap(),
            "round {round}"
        );
        if let Some(before) = sent_before {
            assert!(value > before, "round {round}");
        }
        sent_before = Some(value);
        assert!(sent_on(lane) >= value);
        pieces.extend(copies.into_iter().map(|(.., piece)| piece));
        let mut list = crate::list::host::HostList::fresh(host).unwrap();
        unsafe {
            list.list()
                .CopyBufferRegion(&back.resource, 0, &target.resource, 0, 8192);
        }
        assert!(list.close().is_ok());
        assert!(host.run_now(&[list.command_list()]).is_ok());
        list.recycle();
        assert!(waited_on(lane) >= value, "round {round}");
        assert!(finished_on(lane) >= value, "round {round}");
        let read = unsafe {
            std::slice::from_raw_parts(std::ptr::with_exposed_provenance::<u8>(back.cpu), size)
        };
        let first = read
            .iter()
            .zip(&wanted)
            .position(|(found, want)| found != want);
        assert_eq!(
            first,
            None,
            "round {round}: {:?}",
            first.map(|at| (at, read[at], wanted[at]))
        );
    }
    assert!(runs_seen > 1, "no send needed a second run");
}

/// How many runs the copy queue plans for `ups`, as the switches say.
fn planned_runs(ups: &[Up<'_>]) -> usize {
    let places: Vec<(usize, u64, u64)> = ups
        .iter()
        .map(|up| (up.to.as_raw().addr(), up.at, up.length))
        .collect();
    if super::sorted_plans() {
        super::plan::Planner::default().runs(&places).each().count()
    } else {
        runs(&places).len()
    }
}

/// [`sends_leave_on_the_card_the_bytes_the_order_given_leaves`] with each
/// run a list and a call of its own, `RAVANA_COPIES_ONE_LIST=0`.
#[test]
fn sends_of_a_list_a_run_leave_the_same_bytes() {
    crate::tests::in_own_process_with(ORDER_GIVEN, &[("RAVANA_COPIES_ONE_LIST", "0")]);
}

/// [`sends_leave_on_the_card_the_bytes_the_order_given_leaves`] with each
/// send's lists recorded under the lock of sends,
/// `RAVANA_COPIES_RECORDED_UNLOCKED=0`.
#[test]
fn sends_recorded_under_the_lock_leave_the_same_bytes() {
    crate::tests::in_own_process_with(ORDER_GIVEN, &[("RAVANA_COPIES_RECORDED_UNLOCKED", "0")]);
}

/// On the card: two threads send at once, each rounds of copies that
/// overlap and come out of order into a buffer of its own, their lists
/// recorded side by side; after each round the buffer holds the bytes its
/// copies leave in the order given, and each thread's values rise.
#[test]
fn sends_from_two_threads_at_once_leave_their_bytes() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let sides: Vec<std::thread::JoinHandle<()>> = (0..2_u64)
        .map(|side| std::thread::spawn(move || send_rounds(host, side)))
        .collect();
    for side in sides {
        assert!(side.join().is_ok());
    }
}

/// Rounds of sends on `host` from this thread into a buffer of its own,
/// seeded by `side`, the buffer read back after each round and held to
/// the bytes its copies leave in the order given; each send's value above
/// the one before.
fn send_rounds(host: &crate::host::Host, side: u64) {
    let whole = 4096_usize;
    let target = make(host, Kind::Unordered, 4096).unwrap();
    let back = make(host, Kind::ReadBack, 4096).unwrap();
    let mut arenas = Arenas::new();
    let mut made = Want {
        length: 1 << 20,
        own: false,
    }
    .make(host);
    let mut seed = 0x7A11_5EED_u64 + side;
    let mut next = |below: u64| {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (seed >> 33) % below
    };
    let mut wanted = vec![0_u8; whole];
    let mut pieces: Vec<Piece> = Vec::new();
    let mut before = 0;
    for round in 0..40_u64 {
        let mut copies: Vec<(u64, u64, Piece)> = Vec::new();
        for place in 0..=next(40) {
            let at = next(4_000);
            let length = (1 + next(64)).min(4_096 - at);
            let piece = arenas.cut_from(length, &mut made, 0).unwrap();
            let byte = u8::try_from((side * 101 + round * 7 + place) % 251 + 1).unwrap();
            piece.fill(&vec![byte; usize::try_from(length).unwrap()]);
            let from = usize::try_from(at).unwrap();
            wanted[from..from + usize::try_from(length).unwrap()].fill(byte);
            copies.push((at, length, piece));
        }
        let ups: Vec<Up<'_>> = copies
            .iter()
            .map(|(at, length, piece)| copy_of(&target.resource, *at, piece, 0, *length))
            .collect();
        let value = send(host, &ups, Vec::new()).unwrap();
        assert!(value > before, "side {side} round {round}");
        before = value;
        pieces.extend(copies.into_iter().map(|(.., piece)| piece));
        let mut list = crate::list::host::HostList::fresh(host).unwrap();
        unsafe {
            list.list()
                .CopyBufferRegion(&back.resource, 0, &target.resource, 0, 4096);
        }
        assert!(list.close().is_ok());
        assert!(host.run_now(&[list.command_list()]).is_ok());
        list.recycle();
        let read = unsafe {
            std::slice::from_raw_parts(std::ptr::with_exposed_provenance::<u8>(back.cpu), whole)
        };
        let first = read
            .iter()
            .zip(&wanted)
            .position(|(found, want)| found != want);
        assert_eq!(
            first,
            None,
            "side {side} round {round}: {:?}",
            first.map(|at| (at, read[at], wanted[at]))
        );
    }
}
