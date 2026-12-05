//! Spec 08 cases 8.36 and 8.44: page mappings planned from the title's
//! batches and handed to the page mappers, with values of their own, in
//! their queue's order and behind the flights that may write where they
//! map.

use std::ffi::c_void;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use windows::Win32::Graphics::Direct3D12::{
    D3D12_FENCE_FLAG_NONE, ID3D12CommandQueue, ID3D12Fence,
};
use windows::core::Interface;

use crate::object::{E_INVALIDARG, S_OK};
use crate::queue::pages::{Batch, Mappers, PAGE, Range, copy_on, plan};
use crate::queue::{self, Description, has_newer_layout, in_layout, slot};

/// A queue's `Wait`.
type QueueCall = unsafe extern "system" fn(*mut c_void, *mut c_void, u64) -> i32;

/// A fence's `Signal` from the processor.
type FenceSignal = unsafe extern "system" fn(*mut c_void, u64) -> i32;

/// `Release`.
type Release = unsafe extern "system" fn(*mut c_void) -> u32;

/// The copies the tests' mappers were given, in order.
static GIVEN: Mutex<Vec<(u64, u64, u64)>> = Mutex::new(Vec::new());

/// The tests' one-copy mapper: notes the copy.
fn one(to: u64, from: u64, bytes: u64) -> bool {
    GIVEN
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push((to, from, bytes));
    true
}

/// The tests' many-copy mapper: notes the copies.
fn many(copies: &[(u64, u64, u64)]) -> bool {
    GIVEN
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .extend_from_slice(copies);
    true
}

/// The tests' source lookup: a word per page, the page's address.
fn sources(from: u64, bytes: u64, out: &mut Vec<u64>) {
    out.extend((0..bytes.div_ceil(0x1_0000)).map(|page| from + page * 0x1_0000));
}

/// The tests' mappers.
const MAPPERS: Mappers = Mappers { one, many, sources };

/// The pool the tests map from, and its pages.
const POOL: (u64, u32) = (0x0002_0000_0000, 6);

/// Case 8.36's planning: a run of pool pages maps in one copy, a repeated
/// page at each page, an unmapping from address 0, kept pages not at all;
/// a range past the pool or of an unknown kind is left out and makes the
/// plan not whole, the ranges after it still going on from their place.
#[test]
fn ranges_become_copies() {
    let at = 0x0007_0000_0000;
    let ranges = [
        Range {
            kind: 0,
            start: 2,
            count: 3,
        },
        Range {
            kind: 1,
            start: 5,
            count: 2,
        },
        Range {
            kind: 3,
            start: 0,
            count: 4,
        },
        Range {
            kind: 2,
            start: 0,
            count: 1,
        },
    ];
    let mut copies = Vec::new();
    assert!(plan(at, &ranges, POOL.0, POOL.1, &mut copies));
    let pool_page = |page: u64| POOL.0 + page * PAGE;
    let expected = vec![
        (at, pool_page(2), 3 * PAGE),
        (at + 3 * PAGE, pool_page(5), PAGE),
        (at + 4 * PAGE, pool_page(5), PAGE),
        (at + 9 * PAGE, 0, PAGE),
    ];
    assert_eq!(copies, expected);
    let past = [
        Range {
            kind: 0,
            start: 4,
            count: 3,
        },
        Range {
            kind: 9,
            start: 0,
            count: 1,
        },
        Range {
            kind: 1,
            start: 6,
            count: 1,
        },
        Range {
            kind: 2,
            start: 0,
            count: 2,
        },
    ];
    copies.clear();
    assert!(!plan(at, &past, POOL.0, POOL.1, &mut copies));
    assert_eq!(copies, vec![(at + 5 * PAGE, 0, 2 * PAGE)]);
}

/// Case 8.44 and case 8.36's call: without mappers the call is invalid
/// whatever it asks; with them no batches map nothing and succeed, counted
/// batches without a pointer are invalid, a batch without ranges is passed
/// by, and a call with a bad range still maps the rest and succeeds.
#[test]
fn the_call_through_the_mappers() {
    let ranges = [
        Range {
            kind: 0,
            start: 1,
            count: 2,
        },
        Range {
            kind: 7,
            start: 0,
            count: 1,
        },
    ];
    let batches = [
        Batch {
            destination: 0x0009_0000_0000,
            count: 2,
            ranges: ranges.as_ptr(),
        },
        Batch {
            destination: 0x000A_0000_0000,
            count: 5,
            ranges: std::ptr::null(),
        },
    ];
    let none = std::ptr::null_mut();
    let call = |mappers: Option<&Mappers>, count: u32, batches: *const Batch| unsafe {
        copy_on(none, mappers, count, batches, POOL.0, POOL.1)
    };
    assert_eq!(call(None, 0, std::ptr::null()), E_INVALIDARG);
    assert_eq!(call(Some(&MAPPERS), 0, std::ptr::null()), S_OK);
    assert_eq!(call(Some(&MAPPERS), 2, std::ptr::null()), E_INVALIDARG);
    assert_eq!(call(Some(&MAPPERS), 2, batches.as_ptr()), S_OK);
    assert!(given(&(0x0009_0000_0000, POOL.0 + PAGE, 2 * PAGE)));
}

/// Whether the tests' mappers were given `copy`.
fn given(copy: &(u64, u64, u64)) -> bool {
    GIVEN
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .contains(copy)
}

/// One range of pool page 3 at `destination`, mapped through the tests'
/// mappers for the queue at `queue`: the copy it makes.
fn map_one(queue: *mut c_void, destination: u64) -> (u64, u64, u64) {
    let range = Range {
        kind: 0,
        start: 3,
        count: 1,
    };
    let batch = Batch {
        destination,
        count: 1,
        ranges: &raw const range,
    };
    let result = unsafe { copy_on(queue, Some(&MAPPERS), 1, &raw const batch, POOL.0, POOL.1) };
    assert_eq!(result, S_OK);
    (destination, POOL.0 + 3 * PAGE, PAGE)
}

/// A queue of `list_type` with the line off, as the crate's tests make
/// them.
fn queue_of(list_type: u32) -> *mut c_void {
    let description = Description {
        list_type,
        ..Description::default()
    };
    let mut out = std::ptr::null_mut();
    let id = ID3D12CommandQueue::IID;
    let made = unsafe { queue::make(description, false, &raw const id, &raw mut out) };
    assert_eq!(made, S_OK);
    out
}

/// A fence made at 0.
fn fence_at_zero() -> *mut c_void {
    let mut out = std::ptr::null_mut();
    let id = ID3D12Fence::IID;
    let made =
        unsafe { crate::fence::create(std::ptr::null_mut(), 0, 0, &raw const id, &raw mut out) };
    assert_eq!(made, S_OK);
    out
}

/// Spec 08 3.8.4's order for page mappings with the line off: a queue
/// holding its work behind a wait holds the mappings it is given after
/// it, while another queue's are made at once; once the processor signals
/// the waited fence the held mappings are made, and the queue, holding
/// nothing then, makes its next ones at once.
#[test]
fn mappings_keep_their_queues_place_behind_a_wait() {
    let (first, second) = (queue_of(3), queue_of(0));
    let waited = fence_at_zero();
    let newer = unsafe { has_newer_layout(first) };
    let wait: QueueCall = unsafe { super::method(first, in_layout(slot::WAIT, newer) * 8) };
    assert_eq!(unsafe { wait(first, waited, 2) }, S_OK);
    let held = map_one(first, 0x000B_0000_0000);
    let other = map_one(second, 0x000B_0010_0000);
    assert!(given(&other), "the other queue's mappings are made at once");
    assert!(!given(&held), "the mappings stand behind the wait");
    let processor: FenceSignal = unsafe { super::method(waited, 0x50) };
    assert_eq!(unsafe { processor(waited, 2) }, S_OK);
    assert!(given(&held), "the signal let the mappings go");
    let next = map_one(first, 0x000B_0020_0000);
    assert!(given(&next));
    for object in [first, second, waited] {
        let release: Release = unsafe { super::method(object, 0x10) };
        assert_eq!(unsafe { release(object) }, 0);
    }
}

/// A flight's landing that does nothing, for the order alone.
struct Nothing;

impl crate::list::flights::Lands for Nothing {
    /// No plan.
    fn plan(&mut self) -> Option<crate::memory::back::Plan> {
        None
    }

    /// Nothing to land.
    fn land(self: Box<Self>, _host: &crate::host::Host) {}
}

/// A flight's landing that writes nothing, saying it writes the values it
/// holds.
struct Writes(Vec<crate::list::host::Deferred>);

impl crate::list::flights::Lands for Writes {
    /// No plan.
    fn plan(&mut self) -> Option<crate::memory::back::Plan> {
        None
    }

    /// Nothing to land.
    fn land(self: Box<Self>, _host: &crate::host::Host) {}

    /// What it says it writes.
    fn values(&self) -> Vec<crate::list::host::Deferred> {
        self.0.clone()
    }
}

/// On the card, spec 03 3.9 with flights on: while a flight that writes 5
/// at an address is held on the card behind a fence the test signals, a
/// wait there for 5 counts as met by it, though memory holds 0, and a wait
/// for 6 does not; once it has landed nothing in the air meets either.
#[test]
fn waits_met_by_a_flight_in_the_air() {
    use crate::list::flights;
    use crate::list::host::Deferred;
    use crate::list::wait::ValueWait;
    use crate::queue::values::Written;
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let word: &'static mut u64 = Box::leak(Box::new(0));
    let address = std::ptr::from_mut(word).expose_provenance();
    let wait = |reference: u64| ValueWait {
        address: address as u64,
        compare: 3,
        reference,
        wide: true,
    };
    let blocker: ID3D12Fence =
        unsafe { host.device().CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
    crate::list::send::wait_sent();
    unsafe { host.queue().Wait(&blocker, 1) }.unwrap();
    let value = host.signal_next().unwrap();
    flights::force(true);
    let writes = vec![Deferred {
        address,
        bytes: 8,
        written: Written::Plain(5),
    }];
    flights::fly(value, &[], 1, Box::new(Writes(writes)));
    let in_the_air = (
        wait(5).met_or_ahead(),
        wait(6).met_or_ahead(),
        wait(5).met(),
    );
    unsafe { blocker.Signal(1) }.unwrap();
    flights::drain();
    let landed = (flights::meets(&wait(5)), flights::meets(&wait(6)));
    flights::force(false);
    assert_eq!(in_the_air, (true, false, false));
    assert_eq!(landed, (Some(false), Some(false)));
}

/// On the card, spec 03 3.9 point 1 at stage 3: with a flight held on
/// the card behind a fence the test signals, a present's wait returns at
/// once and leaves it in the air, where at stage 2 the present would wait
/// for it; once the fence is signalled it lands.
#[test]
fn presents_wait_for_no_flight_at_stage_three() {
    use crate::list::flights;
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let blocker: ID3D12Fence =
        unsafe { host.device().CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
    crate::list::send::wait_sent();
    unsafe { host.queue().Wait(&blocker, 1) }.unwrap();
    let value = host.signal_next().unwrap();
    flights::force_stage(3);
    flights::fly(value, &[], 1, Box::new(Nothing));
    let waited = flights::settle_for_present();
    let flying = !flights::idle();
    unsafe { blocker.Signal(1) }.unwrap();
    flights::drain();
    flights::force(false);
    assert!(!waited, "the present waited for nothing");
    assert!(flying, "the flight stayed in the air");
    assert!(flights::idle());
}

/// On the card, spec 03 3.9 with flights on: mappings over memory a flight
/// in the air may write wait until it has landed, as its writes are for
/// the pages mapped there before; held on the card behind a fence the test
/// signals, the flight keeps them waiting, and once the fence is signalled
/// they are made.
#[test]
fn mappings_wait_for_the_flights_writing_there() {
    use crate::list::flights;
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let destination = 0x000C_0000_0000;
    let blocker: ID3D12Fence =
        unsafe { host.device().CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
    crate::list::send::wait_sent();
    unsafe { host.queue().Wait(&blocker, 1) }.unwrap();
    let value = host.signal_next().unwrap();
    flights::force(true);
    flights::fly(
        value,
        &[(destination, destination + PAGE)],
        1,
        Box::new(Nothing),
    );
    let mapping = std::thread::spawn(move || {
        flights::force(true);
        map_one(std::ptr::null_mut(), destination)
    });
    std::thread::sleep(Duration::from_millis(50));
    let copy = (destination, POOL.0 + 3 * PAGE, PAGE);
    let early = given(&copy);
    unsafe { blocker.Signal(1) }.unwrap();
    let made = mapping.join().unwrap();
    flights::drain();
    flights::force(false);
    assert!(!early, "the mappings waited for the flight");
    assert_eq!(made, copy);
    assert!(given(&copy), "made once it landed");
}

/// The pool pages a mapping's copies take at its call and when it is made
/// are told apart: pages that differ and pages only one side holds count,
/// and the first copy taking pool pages whose pages moved is named, an
/// unmapping taking none.
#[test]
fn moved_pool_pages_are_counted() {
    use crate::queue::pages::{changed, moved_copy};
    assert_eq!(changed(&[1, 2, 3], &[1, 2, 3]), 0);
    assert_eq!(changed(&[1, 2, 3], &[1, 9, 3]), 1);
    assert_eq!(changed(&[1, 2], &[1, 2, 3]), 1);
    let copies = [
        (0x0010_0000, 0, PAGE),
        (0x0020_0000, 0x0050_0000, 2 * PAGE),
        (0x0030_0000, 0x0060_0000, PAGE),
    ];
    assert_eq!(moved_copy(&copies, &[5, 6, 7], &[5, 6, 7]), None);
    assert_eq!(
        moved_copy(&copies, &[5, 6, 7], &[5, 6, 8]),
        Some((0x0030_0000, 0x0060_0000))
    );
    assert_eq!(
        moved_copy(&copies, &[5, 6, 7], &[5, 9, 7]),
        Some((0x0020_0000, 0x0050_0000))
    );
}
