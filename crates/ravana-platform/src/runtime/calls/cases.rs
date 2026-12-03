//! Spec 14's cases 8.5.1 to 8.5.13: task queues and async calls, as the
//! title drives them.

use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::super::tasks::{
    COMPLETION, E_ABORT, WORK, close, create, create_composite, dispatch, get_port, submit,
    submit_delayed, terminate,
};
use super::{
    AsyncBlock, BEGIN, CANCEL, CLEANUP, DO_WORK, GET_RESULT, ProviderData, begin, cancel, complete,
    result, result_size, run, schedule, status,
};
use crate::com::{E_INVALIDARG, E_NOT_SUFFICIENT_BUFFER, E_PENDING, S_OK};

/// `S_FALSE`.
const S_FALSE: i32 = 1;

/// The identity the cases' calls begin with.
const IDENTITY: *const c_void = std::ptr::without_provenance(0x85);

/// Waits forever, for `XTaskQueueDispatch`.
const FOREVER: u32 = u32::MAX;

/// The modes of `XTaskQueueDispatchMode`.
mod mode {
    /// The title dispatches.
    pub(super) const MANUAL: u32 = 0;
    /// The thread pool.
    pub(super) const POOL: u32 = 1;
    /// On the submitting thread.
    pub(super) const IMMEDIATE: u32 = 3;
}

/// A new queue of the two modes.
fn queue(work: u32, completion: u32) -> *const c_void {
    let mut handle = std::ptr::null();
    assert_eq!(
        unsafe { create(std::ptr::null(), work, completion, &raw mut handle) },
        S_OK
    );
    handle
}

/// What a case's provider and routine saw.
#[derive(Debug, Default)]
struct Seen {
    /// Completion routines run.
    routines: AtomicU32,
    /// Cancels.
    cancels: AtomicU32,
    /// Cleanups.
    cleanups: AtomicU32,
    /// Work run.
    work: AtomicU32,
    /// What the provider's get-result writes.
    value: AtomicUsize,
    /// How long a cleanup blocks, in milliseconds.
    cleanup_ms: AtomicU32,
    /// A provider to begin anew from the routine, when not 0.
    next: AtomicUsize,
}

impl Seen {
    /// As a context.
    fn context(&self) -> *mut c_void {
        std::ptr::from_ref(self).cast_mut().cast()
    }

    /// A count.
    fn of(counter: &AtomicU32) -> u32 {
        counter.load(Ordering::SeqCst)
    }
}

/// The `Seen` behind a provider's data.
///
/// # Safety
///
/// `data` is provider data whose context is a `Seen`.
unsafe fn seen<'a>(data: *const ProviderData) -> &'a Seen {
    let context = unsafe { (*data).context };
    unsafe { &*context.cast::<Seen>() }
}

/// The `Seen` behind a block's context.
///
/// # Safety
///
/// `block` is a block whose context is a `Seen`.
unsafe fn seen_of<'a>(block: *mut AsyncBlock) -> &'a Seen {
    let context = unsafe { (*block).context };
    unsafe { &*context.cast::<Seen>() }
}

/// A block on `queue` whose routine counts into `seen`.
fn new_block(queue: *const c_void, seen: &Seen) -> AsyncBlock {
    AsyncBlock {
        queue,
        context: seen.context(),
        callback: Some(routine),
        internal: [0; 4],
    }
}

/// Counts a completion routine, and begins the next call on the same
/// block when the `Seen` names a provider for it.
unsafe extern "system" fn routine(block: *mut AsyncBlock) {
    let seen = unsafe { seen_of(block) };
    seen.routines.fetch_add(1, Ordering::SeqCst);
    let next = seen.next.swap(0, Ordering::SeqCst);
    if next != 0 {
        let provider = unsafe { std::mem::transmute::<usize, Provider>(next) };
        unsafe { (*block).internal = [0; 4] };
        let begun = unsafe {
            begin(
                std::ptr::null(),
                block,
                seen.context(),
                IDENTITY,
                std::ptr::null(),
                Some(provider),
            )
        };
        assert_eq!(begun, S_OK);
    }
}

/// A provider.
type Provider = unsafe extern "system" fn(u32, *const ProviderData) -> i32;

/// Begins a call of `provider` on `block` with `seen` as context.
fn begin_with(block: *mut AsyncBlock, seen: &Seen, provider: Provider) -> i32 {
    unsafe {
        begin(
            std::ptr::null(),
            block,
            seen.context(),
            IDENTITY,
            std::ptr::null(),
            Some(provider),
        )
    }
}

/// Schedules its work, which completes with eight bytes; writes the
/// `Seen`'s value; counts cancels and cleanups.
unsafe extern "system" fn schedules(op: u32, data: *const ProviderData) -> i32 {
    let seen = unsafe { seen(data) };
    let block = unsafe { (*data).block };
    match op {
        BEGIN => unsafe { schedule(std::ptr::null(), block, 0) },
        DO_WORK => {
            seen.work.fetch_add(1, Ordering::SeqCst);
            unsafe { complete(std::ptr::null(), block, S_OK, 8) };
            S_OK
        }
        GET_RESULT => {
            let value = seen.value.load(Ordering::SeqCst) as u64;
            let buffer = unsafe { (*data).buffer };
            unsafe { buffer.cast::<u64>().write_unaligned(value) };
            S_OK
        }
        CANCEL => {
            seen.cancels.fetch_add(1, Ordering::SeqCst);
            S_OK
        }
        CLEANUP => {
            seen.cleanups.fetch_add(1, Ordering::SeqCst);
            S_OK
        }
        _ => E_INVALIDARG,
    }
}

/// Stays pending: its begin does nothing; counts cancels and cleanups.
unsafe extern "system" fn stays(op: u32, data: *const ProviderData) -> i32 {
    let seen = unsafe { seen(data) };
    match op {
        CANCEL => {
            seen.cancels.fetch_add(1, Ordering::SeqCst);
        }
        CLEANUP => {
            seen.cleanups.fetch_add(1, Ordering::SeqCst);
        }
        _ => {}
    }
    S_OK
}

/// Completes at begin with `S_OK` and eight bytes of the `Seen`'s value;
/// counts cancels and cleanups.
unsafe extern "system" fn at_once(op: u32, data: *const ProviderData) -> i32 {
    let seen = unsafe { seen(data) };
    let block = unsafe { (*data).block };
    match op {
        BEGIN => unsafe { complete(std::ptr::null(), block, S_OK, 8) },
        GET_RESULT => {
            let value = seen.value.load(Ordering::SeqCst) as u64;
            let buffer = unsafe { (*data).buffer };
            unsafe { buffer.cast::<u64>().write_unaligned(value) };
        }
        CANCEL => {
            seen.cancels.fetch_add(1, Ordering::SeqCst);
        }
        CLEANUP => {
            seen.cleanups.fetch_add(1, Ordering::SeqCst);
        }
        _ => {}
    }
    S_OK
}

/// Completes at begin with `S_FALSE` and eight bytes of the `Seen`'s
/// value.
unsafe extern "system" fn falsely(op: u32, data: *const ProviderData) -> i32 {
    let seen = unsafe { seen(data) };
    let block = unsafe { (*data).block };
    match op {
        BEGIN => unsafe { complete(std::ptr::null(), block, S_FALSE, 8) },
        GET_RESULT => {
            let value = seen.value.load(Ordering::SeqCst) as u64;
            let buffer = unsafe { (*data).buffer };
            unsafe { buffer.cast::<u64>().write_unaligned(value) };
        }
        _ => {}
    }
    S_OK
}

/// Its cleanup blocks for the `Seen`'s time.
unsafe extern "system" fn slow_cleanup(op: u32, data: *const ProviderData) -> i32 {
    let seen = unsafe { seen(data) };
    if op == CLEANUP {
        let millis = seen.cleanup_ms.load(Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(u64::from(millis)));
        seen.cleanups.fetch_add(1, Ordering::SeqCst);
    }
    S_OK
}

/// Waits up to five seconds for `done`.
fn until(done: impl Fn() -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !done() {
        if Instant::now() > deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    true
}

/// Contexts the cases' queued callbacks saw, with whether canceled.
static HEARD: Mutex<Vec<(usize, bool)>> = Mutex::new(Vec::new());

/// Notes a queued callback's context and whether it was canceled.
unsafe extern "system" fn heard(context: *mut c_void, canceled: bool) {
    HEARD.lock().unwrap().push((context.addr(), canceled));
}

/// Case 8.5.1: a completion callback on a manual queue waits for its
/// dispatch; an empty port's dispatch is false; the dispatch runs it once
/// with its context, and the next finds nothing.
#[test]
fn manual_dispatch() {
    let this = std::ptr::null();
    let queue = queue(mode::MANUAL, mode::MANUAL);
    let context = std::ptr::without_provenance_mut::<c_void>(5);
    let before = HEARD.lock().unwrap().len();
    assert_eq!(submit(this, queue, COMPLETION, context, Some(heard)), S_OK);
    assert_eq!(HEARD.lock().unwrap().len(), before);
    assert!(!dispatch(this, queue, WORK, 0));
    assert!(dispatch(this, queue, COMPLETION, 0));
    assert!(HEARD.lock().unwrap()[before..].contains(&(5, false)));
    assert!(!dispatch(this, queue, COMPLETION, 0));
    close(this, queue);
}

/// Case 8.5.2: a block whose call holds a result cannot begin again
/// until zeroed, which cleans the old call up first; a zeroed block over
/// a call not over is refused, and completing that call with `E_ABORT`
/// removes it.
#[test]
fn blocks_are_reused_when_zeroed() {
    let this = std::ptr::null();
    let queue = queue(mode::IMMEDIATE, mode::IMMEDIATE);
    let seen = Seen::default();
    seen.value.store(9, Ordering::SeqCst);
    let mut block = new_block(queue, &seen);
    let block = &raw mut block;
    assert_eq!(begin_with(block, &seen, at_once), S_OK);
    assert_eq!(begin_with(block, &seen, at_once), E_INVALIDARG);
    assert_eq!(Seen::of(&seen.cleanups), 0);
    unsafe { (*block).internal = [0; 4] };
    assert_eq!(begin_with(block, &seen, at_once), S_OK);
    assert_eq!(Seen::of(&seen.cleanups), 1);
    let mut value = 0_u64;
    let taken = unsafe {
        result(
            this,
            block,
            IDENTITY,
            8,
            (&raw mut value).cast(),
            std::ptr::null_mut(),
        )
    };
    assert_eq!((taken, value), (S_OK, 9));
    let pending = Seen::default();
    let mut other = new_block(queue, &pending);
    let other = &raw mut other;
    assert_eq!(begin_with(other, &pending, stays), S_OK);
    unsafe { (*other).internal = [0; 4] };
    assert_eq!(begin_with(other, &pending, stays), E_INVALIDARG);
    unsafe { complete(this, other, E_ABORT, 0) };
    unsafe { (*other).internal = [0; 4] };
    assert_eq!(begin_with(other, &pending, stays), S_OK);
    unsafe { cancel(this, other) };
    close(this, queue);
}

/// Case 8.5.3: work on the thread pool, completion on a manual port: the
/// waiting status is `S_OK` with size 8 before the routine has run, the
/// routine runs only at the completion port's dispatch, a short buffer is
/// refused, and the result is 42 with 8 used, after which the call is
/// gone.
#[test]
fn pool_work_and_manual_completion() {
    let this = std::ptr::null();
    let queue = queue(mode::POOL, mode::MANUAL);
    let seen = Seen::default();
    seen.value.store(42, Ordering::SeqCst);
    let mut block = new_block(queue, &seen);
    let block = &raw mut block;
    assert_eq!(begin_with(block, &seen, schedules), S_OK);
    let address = block.expose_provenance();
    let waiter = std::thread::spawn(move || {
        let block = std::ptr::with_exposed_provenance_mut::<AsyncBlock>(address);
        unsafe { status(std::ptr::null(), block, 1) }
    });
    assert!(
        until(|| waiter.is_finished()),
        "the wait outlasted the call"
    );
    assert_eq!(waiter.join().unwrap(), S_OK);
    let mut size = 0;
    assert_eq!(unsafe { result_size(this, block, &raw mut size) }, S_OK);
    assert_eq!(size, 8);
    assert_eq!(Seen::of(&seen.routines), 0);
    assert!(dispatch(this, queue, COMPLETION, 0));
    assert_eq!(Seen::of(&seen.routines), 1);
    let mut value = 0_u64;
    let mut used = 0;
    let buffer = (&raw mut value).cast();
    let short = unsafe { result(this, block, IDENTITY, 4, buffer, &raw mut used) };
    assert_eq!(short, E_NOT_SUFFICIENT_BUFFER);
    assert_eq!(
        unsafe { result(this, block, IDENTITY, 8, buffer, &raw mut used) },
        S_OK
    );
    assert_eq!((value, used), (42, 8));
    assert_eq!(Seen::of(&seen.cleanups), 1);
    let again = unsafe { result(this, block, IDENTITY, 8, buffer, &raw mut used) };
    assert_ne!(again, S_OK);
    close(this, queue);
}

/// Case 8.5.4: a routine that begins the next call on the same block: the
/// finished call's work leaves the next call pending, with one completion
/// so far, and a later cancel ends it with `E_ABORT`.
#[test]
fn the_next_call_from_the_routine() {
    let this = std::ptr::null();
    let queue = queue(mode::IMMEDIATE, mode::IMMEDIATE);
    let seen = Seen::default();
    seen.next
        .store(stays as *const () as usize, Ordering::SeqCst);
    let mut block = new_block(queue, &seen);
    let block = &raw mut block;
    assert_eq!(begin_with(block, &seen, schedules), S_OK);
    assert_eq!(Seen::of(&seen.routines), 1);
    assert_eq!(unsafe { status(this, block, 0) }, E_PENDING);
    unsafe { cancel(this, block) };
    assert_eq!(unsafe { status(this, block, 1) }, E_ABORT);
    assert_eq!(Seen::of(&seen.routines), 2);
    close(this, queue);
}

/// Case 8.5.5: a canceled call whose routine begins the next call: the
/// old work item, dispatched later, does not run the next call's work,
/// which stays pending until canceled.
#[test]
fn old_work_leaves_the_next_call() {
    let this = std::ptr::null();
    let queue = queue(mode::MANUAL, mode::IMMEDIATE);
    let seen = Seen::default();
    seen.next
        .store(schedules as *const () as usize, Ordering::SeqCst);
    let mut block = new_block(queue, &seen);
    let block = &raw mut block;
    assert_eq!(begin_with(block, &seen, schedules), S_OK);
    unsafe { cancel(this, block) };
    assert_eq!(Seen::of(&seen.routines), 1);
    assert!(dispatch(this, queue, WORK, 0));
    assert_eq!(Seen::of(&seen.work), 0);
    assert_eq!(unsafe { status(this, block, 0) }, E_PENDING);
    unsafe { cancel(this, block) };
    assert_eq!(unsafe { status(this, block, 0) }, E_ABORT);
    while dispatch(this, queue, WORK, 0) {}
    assert_eq!(Seen::of(&seen.work), 0);
    close(this, queue);
}

/// Case 8.5.6: a completion with `S_FALSE` and 8 bytes: status and size
/// return `S_FALSE` with size 8, and the result is delivered with `S_OK`.
#[test]
fn s_false_results() {
    let this = std::ptr::null();
    let queue = queue(mode::IMMEDIATE, mode::IMMEDIATE);
    let seen = Seen::default();
    seen.value.store(6, Ordering::SeqCst);
    let mut block = new_block(queue, &seen);
    let block = &raw mut block;
    assert_eq!(begin_with(block, &seen, falsely), S_OK);
    assert_eq!(unsafe { status(this, block, 0) }, S_FALSE);
    let mut size = 0;
    assert_eq!(unsafe { result_size(this, block, &raw mut size) }, S_FALSE);
    assert_eq!(size, 8);
    let mut value = 0_u64;
    let taken = unsafe {
        result(
            this,
            block,
            IDENTITY,
            8,
            (&raw mut value).cast(),
            std::ptr::null_mut(),
        )
    };
    assert_eq!((taken, value), (S_OK, 6));
    close(this, queue);
}

/// Case 8.5.7: canceling a call completed in begin does not ask the
/// provider; the status stays `S_OK` and the result is still there.
#[test]
fn canceling_a_finished_call() {
    let this = std::ptr::null();
    let queue = queue(mode::IMMEDIATE, mode::IMMEDIATE);
    let seen = Seen::default();
    seen.value.store(7, Ordering::SeqCst);
    let mut block = new_block(queue, &seen);
    let block = &raw mut block;
    assert_eq!(begin_with(block, &seen, at_once), S_OK);
    unsafe { cancel(this, block) };
    assert_eq!(Seen::of(&seen.cancels), 0);
    assert_eq!(unsafe { status(this, block, 0) }, S_OK);
    let mut value = 0_u64;
    let taken = unsafe {
        result(
            this,
            block,
            IDENTITY,
            8,
            (&raw mut value).cast(),
            std::ptr::null_mut(),
        )
    };
    assert_eq!((taken, value), (S_OK, 7));
    close(this, queue);
}

/// Case 8.5.8: while a cleanup blocks and another thread completes the
/// call with `E_ABORT`, a status read without waiting is `E_PENDING` and
/// a waiting one is `E_ABORT` once the cleanup is over.
#[test]
fn status_during_a_cleanup() {
    let this = std::ptr::null();
    let queue = queue(mode::IMMEDIATE, mode::IMMEDIATE);
    let seen = Seen::default();
    seen.cleanup_ms.store(300, Ordering::SeqCst);
    let mut block = new_block(queue, &seen);
    let block = &raw mut block;
    assert_eq!(begin_with(block, &seen, slow_cleanup), S_OK);
    let address = block.expose_provenance();
    let completer = std::thread::spawn(move || {
        let block = std::ptr::with_exposed_provenance_mut::<AsyncBlock>(address);
        unsafe { complete(std::ptr::null(), block, E_ABORT, 0) };
    });
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(Seen::of(&seen.cleanups), 0);
    assert_eq!(unsafe { status(this, block, 0) }, E_PENDING);
    assert_eq!(unsafe { status(this, block, 1) }, E_ABORT);
    assert_eq!(Seen::of(&seen.cleanups), 1);
    completer.join().unwrap();
    close(this, queue);
}

/// `XAsyncRun` work that fails with `E_ABORT`.
unsafe extern "system" fn aborts(_block: *mut AsyncBlock) -> i32 {
    E_ABORT
}

/// Case 8.5.9: `XAsyncRun` with work returning `E_ABORT` returns `S_OK`,
/// and the waiting status is `E_ABORT`; the block lives until its routine
/// has run on the pool, as a title's must.
#[test]
fn run_with_failing_work() {
    let this = std::ptr::null();
    let queue = queue(mode::POOL, mode::POOL);
    let seen = Seen::default();
    let mut block = new_block(queue, &seen);
    let block = &raw mut block;
    assert_eq!(unsafe { run(this, block, Some(aborts)) }, S_OK);
    assert_eq!(unsafe { status(this, block, 1) }, E_ABORT);
    assert!(until(|| Seen::of(&seen.routines) == 1));
    close(this, queue);
}

/// The two pool callbacks of case 8.5.10: the first waits for the second.
static SECOND_RAN: AtomicU32 = AtomicU32::new(0);

/// What the first pool callback of case 8.5.10 saw.
static FIRST_SAW: AtomicU32 = AtomicU32::new(0);

/// The first pool callback: waits up to five seconds for the second.
unsafe extern "system" fn first_waits(_context: *mut c_void, _canceled: bool) {
    let saw = until(|| SECOND_RAN.load(Ordering::SeqCst) > 0);
    FIRST_SAW.store(if saw { 1 } else { 2 }, Ordering::SeqCst);
}

/// The second pool callback.
unsafe extern "system" fn second_runs(_context: *mut c_void, _canceled: bool) {
    SECOND_RAN.store(1, Ordering::SeqCst);
}

/// Case 8.5.10: two thread-pool callbacks, the first waiting for the
/// second: the first sees the second ran.
#[test]
fn pool_callbacks_do_not_starve() {
    let this = std::ptr::null();
    let queue = queue(mode::POOL, mode::POOL);
    let none = std::ptr::null_mut();
    assert_eq!(submit(this, queue, WORK, none, Some(first_waits)), S_OK);
    assert_eq!(submit(this, queue, WORK, none, Some(second_runs)), S_OK);
    assert!(until(|| FIRST_SAW.load(Ordering::SeqCst) != 0));
    assert_eq!(FIRST_SAW.load(Ordering::SeqCst), 1);
    close(this, queue);
}

/// Callbacks dispatched by case 8.5.11's loop.
static DISPATCHED: AtomicU32 = AtomicU32::new(0);

/// Counts a dispatched callback.
unsafe extern "system" fn dispatched(_context: *mut c_void, _canceled: bool) {
    DISPATCHED.fetch_add(1, Ordering::SeqCst);
}

/// Case 8.5.11: a loop dispatching queue `a`'s work port forever runs a
/// callback; terminating a composite `b` on `a`'s ports does not end it,
/// and another callback still runs; terminating `a` ends it within five
/// seconds; a terminated queue's dispatch is false.
#[test]
fn a_dispatch_loop_ends_with_its_queue() {
    let this = std::ptr::null();
    let a = queue(mode::MANUAL, mode::MANUAL);
    let (mut work_port, mut completion_port) = (std::ptr::null(), std::ptr::null());
    assert_eq!(unsafe { get_port(this, a, WORK, &raw mut work_port) }, S_OK);
    assert_eq!(
        unsafe { get_port(this, a, COMPLETION, &raw mut completion_port) },
        S_OK
    );
    let mut b = std::ptr::null();
    assert_eq!(
        unsafe { create_composite(this, work_port, completion_port, &raw mut b) },
        S_OK
    );
    let address = a.addr();
    let ended = Arc::new(AtomicU32::new(0));
    let looped = Arc::clone(&ended);
    let dispatcher = std::thread::spawn(move || {
        let a = std::ptr::with_exposed_provenance::<c_void>(address);
        while dispatch(std::ptr::null(), a, WORK, FOREVER) {}
        looped.store(1, Ordering::SeqCst);
    });
    let _ = a.expose_provenance();
    let none = std::ptr::null_mut();
    assert_eq!(submit(this, a, WORK, none, Some(dispatched)), S_OK);
    assert!(until(|| DISPATCHED.load(Ordering::SeqCst) == 1));
    assert_eq!(terminate(this, b, 0, none, None), S_OK);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(ended.load(Ordering::SeqCst), 0);
    assert_eq!(submit(this, a, WORK, none, Some(dispatched)), S_OK);
    assert!(until(|| DISPATCHED.load(Ordering::SeqCst) == 2));
    assert_eq!(terminate(this, a, 0, none, None), S_OK);
    assert!(until(|| ended.load(Ordering::SeqCst) == 1));
    dispatcher.join().unwrap();
    assert!(!dispatch(this, a, WORK, 0));
    close(this, b);
    close(this, a);
}

/// Termination callbacks of cases 8.5.12 and 8.5.13, by context.
static ENDED: Mutex<Vec<usize>> = Mutex::new(Vec::new());

/// Notes a termination callback's context.
unsafe extern "system" fn ended(context: *mut c_void) {
    ENDED.lock().unwrap().push(context.addr());
}

/// Case 8.5.12: terminating runs what is queued, canceled, then the
/// termination callback; a later submit is `E_ABORT`.
#[test]
fn terminate_cancels_the_queued() {
    let this = std::ptr::null();
    let queue = queue(mode::MANUAL, mode::MANUAL);
    let queued = std::ptr::without_provenance_mut::<c_void>(12);
    assert_eq!(submit(this, queue, WORK, queued, Some(heard)), S_OK);
    let mark = std::ptr::without_provenance_mut::<c_void>(1_200);
    assert_eq!(terminate(this, queue, 1, mark, Some(ended)), S_OK);
    assert!(HEARD.lock().unwrap().contains(&(12, true)));
    assert!(ENDED.lock().unwrap().contains(&1_200));
    assert_eq!(submit(this, queue, WORK, queued, Some(heard)), E_ABORT);
    close(this, queue);
}

/// Case 8.5.13: terminating runs a long-delayed callback canceled, and
/// it never runs again when its delay ends.
#[test]
fn terminate_cancels_the_delayed() {
    let this = std::ptr::null();
    let queue = queue(mode::IMMEDIATE, mode::IMMEDIATE);
    let delayed = std::ptr::without_provenance_mut::<c_void>(13);
    assert_eq!(
        submit_delayed(this, queue, WORK, 200, delayed, Some(heard)),
        S_OK
    );
    assert_eq!(terminate(this, queue, 1, std::ptr::null_mut(), None), S_OK);
    let count = || {
        HEARD
            .lock()
            .unwrap()
            .iter()
            .filter(|&&(context, _)| context == 13)
            .count()
    };
    assert!(HEARD.lock().unwrap().contains(&(13, true)));
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(count(), 1);
    close(this, queue);
}
