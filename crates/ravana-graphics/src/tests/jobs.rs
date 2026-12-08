//! Spec 08 3.7 and 3.8.4 with the line's own work: queues on the line put
//! their submissions, signals, waits, page mappings and presents into it,
//! and its thread does them. Each test takes the card's turn, as they share the one line,
//! where a present passes the waits of every queue. Presents go into the
//! line straight, not through `PresentX`, whose count of the title's
//! presents would have other tests' uploads staged as for frames.

use std::ffi::c_void;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::{
    ID3D12CommandAllocator, ID3D12CommandQueue, ID3D12Fence, ID3D12GraphicsCommandList,
};
use windows::core::Interface;

use super::method;
use crate::list::methods;
use crate::object::S_OK;
use crate::queue::pages::{self, Batch, Mappers, Range};
use crate::queue::present::Placement;
use crate::queue::{self, Description, Present, in_layout, jobs, slot};

/// `ExecuteCommandLists`.
type Execute = unsafe extern "system" fn(*mut c_void, u32, *const *mut c_void);

/// A queue's `Signal` and `Wait`.
type QueueCall = unsafe extern "system" fn(*mut c_void, *mut c_void, u64) -> i32;

/// `Write64BitValueBottomOfPipeX`.
type Write = unsafe extern "system" fn(*mut c_void, u64, u64, u32, u32) -> i32;

/// `Wait64BitValueX`.
type Wait = unsafe extern "system" fn(*mut c_void, u64, u32, u64) -> i32;

/// A list's `Close`.
type Close = unsafe extern "system" fn(*mut c_void) -> i32;

/// A list's `Reset`.
type Reset = unsafe extern "system" fn(*mut c_void, *mut c_void, *mut c_void) -> i32;

/// `Release`.
type Release = unsafe extern "system" fn(*mut c_void) -> u32;

/// The comparison a wait for an equal value asks.
const EQUAL: u32 = 3;

/// How long a test gives the line's thread to do what it should.
const GIVEN_TIME: Duration = Duration::from_secs(2);

/// A queue of `list_type` on the line, in the newer layout.
fn lined_queue(list_type: u32) -> *mut c_void {
    let description = Description {
        list_type,
        ..Description::default()
    };
    let mut out = std::ptr::null_mut();
    let id = ID3D12CommandQueue::IID;
    let made = unsafe { queue::make_lined(description, true, &raw const id, &raw mut out) };
    assert_eq!(made, S_OK);
    out
}

/// The method at old slot `old` of the newer-layout queue at `queue`.
fn queue_method<F: Copy>(queue: *mut c_void, old: usize) -> F {
    unsafe { method(queue, in_layout(old, true) * 8) }
}

/// The method at old slot `old` of the newer-layout list at `list`.
fn list_method<F: Copy>(list: *mut c_void, old: usize) -> F {
    unsafe { method(list, methods::in_layout(old, true) * 8) }
}

/// A direct title list in the newer layout, recorded by `record` and
/// closed.
fn title_list(record: impl FnOnce(*mut c_void)) -> *mut c_void {
    let mut list = std::ptr::null_mut();
    let id = ID3D12GraphicsCommandList::IID;
    let made = unsafe { crate::list::object::make_list(0, true, &raw const id, &raw mut list) };
    assert_eq!(made, S_OK);
    record(list);
    let close: Close = list_method(list, methods::slot::CLOSE);
    assert_eq!(unsafe { close(list) }, S_OK);
    list
}

/// Records into `list` a write of `value` at `address`, done once the
/// list has run.
fn write_after(list: *mut c_void, address: u64, value: u64) {
    let write: Write = list_method(list, methods::slot::WRITE_64);
    assert_eq!(unsafe { write(list, address, value, 0, 0) }, S_OK);
}

/// Records into `list` a wait for the eight bytes at `address` to hold
/// `value`.
fn wait_for(list: *mut c_void, address: u64, value: u64) {
    let wait: Wait = list_method(list, methods::slot::WAIT_64);
    assert_eq!(unsafe { wait(list, address, EQUAL, value) }, S_OK);
}

/// Submits `list` alone to `queue`.
fn submit(queue: *mut c_void, list: *mut c_void) {
    let execute: Execute = queue_method(queue, slot::EXECUTE);
    unsafe { execute(queue, 1, &raw const list) };
}

/// A fence made at 0.
fn new_fence() -> *mut c_void {
    let mut out = std::ptr::null_mut();
    let id = ID3D12Fence::IID;
    let made =
        unsafe { crate::fence::create(std::ptr::null_mut(), 0, 0, &raw const id, &raw mut out) };
    assert_eq!(made, S_OK);
    out
}

/// The value the fence at `fence` has reached.
fn reached(fence: *mut c_void) -> u64 {
    unsafe { crate::fence::value(fence) }
}

/// Releases the object at `this` once.
fn release(this: *mut c_void) {
    let call: Release = unsafe { method(this, 0x10) };
    unsafe { call(this) };
}

/// Whether `done` comes to hold within [`GIVEN_TIME`].
fn soon(done: impl Fn() -> bool) -> bool {
    let started = Instant::now();
    while !done() {
        if started.elapsed() > GIVEN_TIME {
            return false;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    true
}

/// Whether the line holds nothing and does nothing, within
/// [`GIVEN_TIME`].
fn line_empties() -> bool {
    jobs::line().is_some_and(|line| soon(|| line.counts() == (0, 0, 0)))
}

/// On the card, with the line: a compute queue told to wait for a fence
/// nothing has reached keeps that wait's place, so the list submitted to
/// it after the wait stands, and with it 65 more submissions, past the
/// line's room for 64, while the title's thread goes on, never kept
/// behind the wait; a direct queue's list submitted meanwhile runs. When
/// the direct queue signals the fence, later, the line's thread runs the
/// compute queue's lists with nothing more from the title. A compute list
/// cut at a wait for a value in memory then runs its part before the wait
/// at once and its part behind it once the processor writes the value,
/// with no call at all to bring it.
#[test]
fn a_wait_signalled_later_by_another_queue() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    if crate::host::host().is_none() || jobs::line().is_none() {
        return;
    }
    let words: &'static mut [u64; 4] = Box::leak(Box::new([0; 4]));
    let at = words.as_mut_ptr();
    let base = at.expose_provenance() as u64;
    let read = |index: usize| unsafe { at.wrapping_add(index).read_volatile() };
    let (direct, compute) = (lined_queue(0), lined_queue(2));
    let fence = new_fence();
    let wait: QueueCall = queue_method(compute, slot::WAIT);
    assert_eq!(unsafe { wait(compute, fence, 1) }, S_OK);
    let held = title_list(|list| write_after(list, base, 21));
    for _ in 0..66 {
        submit(compute, held);
    }
    let free = title_list(|list| write_after(list, base + 8, 34));
    submit(direct, free);
    assert!(soon(|| read(1) == 34), "the direct queue's list ran");
    assert_eq!(
        read(0),
        0,
        "the compute queue's lists stand behind its wait"
    );
    let signal: QueueCall = queue_method(direct, slot::SIGNAL);
    assert_eq!(unsafe { signal(direct, fence, 1) }, S_OK);
    assert!(
        soon(|| read(0) == 21),
        "the signal let the compute queue run"
    );
    assert_eq!(reached(fence), 1);
    assert!(line_empties());
    let cut = title_list(|list| {
        write_after(list, base + 24, 1);
        wait_for(list, base + 16, 5);
        write_after(list, base + 24, 55);
    });
    submit(compute, cut);
    assert!(soon(|| read(3) == 1), "the part before the wait ran");
    std::thread::sleep(Duration::from_millis(20));
    assert_eq!(read(3), 1, "the part behind the wait stands");
    unsafe { at.wrapping_add(2).write_volatile(5) };
    assert!(soon(|| read(3) == 55), "the value written let the part run");
    assert!(line_empties());
    for object in [held, free, cut, direct, compute, fence] {
        release(object);
    }
}

/// Spec 08 cases 8.11, 8.17 and 8.28 with the line, and a wait passed at
/// a present: on a queue with nothing in the line a signal sets its fence
/// at once and a wait for a value reached puts nothing in; a wait for a
/// value not reached keeps its queue's place, a signal of the same queue
/// stands behind it while another queue's signal is set at once, and a
/// present of the other queue passes the wait, nothing having met it, so
/// the signal is set once the present goes.
#[test]
fn signals_and_waits_keep_their_places() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(line) = jobs::line() else {
        return;
    };
    let (first, second) = (lined_queue(2), lined_queue(0));
    let (waited, signalled, other) = (new_fence(), new_fence(), new_fence());
    let signal: QueueCall = queue_method(first, slot::SIGNAL);
    let wait: QueueCall = queue_method(first, slot::WAIT);
    assert_eq!(unsafe { signal(first, signalled, 3) }, S_OK);
    assert_eq!(reached(signalled), 3);
    assert_eq!(unsafe { wait(first, waited, 0) }, S_OK);
    assert_eq!(line.counts(), (0, 0, 0));
    assert_eq!(unsafe { wait(first, waited, 4) }, S_OK);
    assert_eq!(unsafe { signal(first, signalled, 5) }, S_OK);
    let other_signal: QueueCall = queue_method(second, slot::SIGNAL);
    assert_eq!(unsafe { other_signal(second, other, 6) }, S_OK);
    assert_eq!(reached(other), 6);
    std::thread::sleep(Duration::from_millis(20));
    assert_eq!(reached(signalled), 3, "behind the wait");
    let shown = Present {
        frame: 1,
        base: None,
        overlay: None,
        parameters: 0,
        placements: [Placement::NONE; 2],
    };
    jobs::present(second.addr(), shown);
    assert!(
        soon(|| reached(signalled) == 5),
        "the present passed the wait"
    );
    assert_eq!(reached(waited), 0);
    assert!(line_empties());
    for object in [first, second, waited, signalled, other] {
        release(object);
    }
}

/// The destinations the line test's mappers were given, in order.
static MAPPED: Mutex<Vec<u64>> = Mutex::new(Vec::new());

/// The line test's one-copy mapper: notes the destination.
fn note_one(to: u64, _from: u64, _bytes: u64) -> bool {
    MAPPED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(to);
    true
}

/// The line test's many-copy mapper: notes the destinations.
fn note_many(copies: &[(u64, u64, u64)]) -> bool {
    MAPPED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .extend(copies.iter().map(|&(to, _, _)| to));
    true
}

/// The line test's source lookup: nothing shown anywhere.
fn no_sources(_from: u64, bytes: u64, out: &mut Vec<u64>) {
    out.extend((0..bytes.div_ceil(0x1_0000)).map(|_| 0));
}

/// Whether the line test's mappers were given `destination`.
fn mapped(destination: u64) -> bool {
    MAPPED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .contains(&destination)
}

/// Maps the one page of a pool at `destination` for the queue at `queue`,
/// through the line test's mappers.
fn map_for(queue: *mut c_void, destination: u64) {
    let range = Range {
        kind: 0,
        start: 0,
        count: 1,
    };
    let batch = Batch {
        destination,
        count: 1,
        ranges: &raw const range,
    };
    let mappers = Mappers {
        one: note_one,
        many: note_many,
        sources: no_sources,
    };
    let pool = 0x0003_0000_0000;
    let result = unsafe { pages::copy_on(queue, Some(&mappers), 1, &raw const batch, pool, 1) };
    assert_eq!(result, S_OK);
}

/// Spec 08 3.8.4 with the line, for page mappings: behind a queue's wait
/// for a fence nothing has reached, which keeps its place, the mappings
/// given to that queue keep theirs, while another queue's, with nothing
/// in the line, are made at once; when the other queue signals the fence,
/// the line's thread makes the held ones.
#[test]
fn page_mappings_keep_their_place_in_the_line() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if jobs::line().is_none() {
        return;
    }
    let (first, second) = (lined_queue(2), lined_queue(0));
    let fence = new_fence();
    let wait: QueueCall = queue_method(first, slot::WAIT);
    assert_eq!(unsafe { wait(first, fence, 1) }, S_OK);
    let (held, other) = (0x000D_0000_0000, 0x000D_0010_0000);
    map_for(first, held);
    map_for(second, other);
    assert!(mapped(other), "the other queue's mappings are made at once");
    std::thread::sleep(Duration::from_millis(20));
    assert!(!mapped(held), "the mappings stand behind the wait");
    let signal: QueueCall = queue_method(second, slot::SIGNAL);
    assert_eq!(unsafe { signal(second, fence, 1) }, S_OK);
    assert!(soon(|| mapped(held)), "the signal let the line make them");
    assert!(line_empties());
    for object in [first, second, fence] {
        release(object);
    }
}

/// With `RAVANA_THIN` a submission does not wait for its list's calls:
/// while the list's stream is held the line holds the submission, and a
/// reset, a second recording and its submission after it keep their
/// order; once the calls are applied both recordings run. Without the
/// switch both run as before.
#[test]
fn submissions_wait_in_the_line_for_their_calls() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    if crate::host::host().is_none() || jobs::line().is_none() {
        return;
    }
    let words: &'static mut [u64; 2] = Box::leak(Box::new([0; 2]));
    let at = words.as_mut_ptr();
    let base = at.expose_provenance() as u64;
    let read = |index: usize| unsafe { at.wrapping_add(index).read_volatile() };
    let queue = lined_queue(0);
    let thin = crate::list::thin::THIN.on();
    let (open, gate) = std::sync::mpsc::channel::<()>();
    let list = title_list(|list| {
        if thin {
            let hold = move |_| {
                let _ = gate.recv();
            };
            unsafe { crate::list::thin::write(list, hold) };
        }
        write_after(list, base, 77);
    });
    submit(queue, list);
    let mut allocator = std::ptr::null_mut();
    let id = ID3D12CommandAllocator::IID;
    let made = unsafe {
        crate::list::object::create_allocator(
            std::ptr::null_mut(),
            0,
            &raw const id,
            &raw mut allocator,
        )
    };
    assert_eq!(made, S_OK);
    let reset: Reset = list_method(list, methods::slot::RESET);
    assert_eq!(
        unsafe { reset(list, allocator, std::ptr::null_mut()) },
        S_OK
    );
    write_after(list, base + 8, 88);
    let close: Close = list_method(list, methods::slot::CLOSE);
    assert_eq!(unsafe { close(list) }, S_OK);
    submit(queue, list);
    if thin {
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!((read(0), read(1)), (0, 0), "the list's calls are held");
        assert_eq!(
            jobs::line().map(queue::line::SubmitLine::counts),
            Some((0, 2, 2)),
            "both submissions wait in the line"
        );
    }
    let _ = open.send(());
    assert!(
        soon(|| read(0) == 77 && read(1) == 88),
        "both recordings ran"
    );
    assert!(line_empties());
    for object in [list, queue, allocator] {
        release(object);
    }
}
