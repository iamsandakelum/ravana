//! Spec 03 3.10 on the card: what the relay lands of a flight before the
//! signals behind it are set, and what it leaves to the lander; and spec
//! 05 3.25.3: the scratch slots of a landed flight's lists, given back by
//! the relay rather than once the lander recycles them, and while its
//! batch's fetch runs with `RAVANA_SLOTS_AT_TAKE`.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::{D3D12_FENCE_FLAG_NONE, ID3D12Fence};
use windows::core::Interface;

use super::method;
use crate::descriptor::heap::heap_of;
use crate::host::Host;
use crate::list::flights::{self, Lands};
use crate::list::handoff::{Run, Side};
use crate::list::host::HostList;
use crate::object::S_OK;

/// `Release`.
type Count = unsafe extern "system" fn(*mut c_void) -> u32;

/// A flight's landing that notes at once what title memory shows of it,
/// and whose rest waits until the test lets it go, ten seconds at most.
struct Slow {
    /// Set once what title memory shows of it has landed.
    shown: Arc<AtomicBool>,
    /// Set once its rest has landed.
    rested: Arc<AtomicBool>,
    /// Opened by the test.
    gate: Arc<(Mutex<bool>, Condvar)>,
}

impl Lands for Slow {
    /// No plan.
    fn plan(&mut self) -> Option<crate::memory::back::Plan> {
        None
    }

    /// Notes what it shows landed.
    fn land_memory(&mut self, _host: &Host) {
        self.shown.store(true, Ordering::SeqCst);
    }

    /// Waits for the gate, ten seconds at most, then notes its rest landed.
    fn land(self: Box<Self>, _host: &Host) {
        let (open, moved) = &*self.gate;
        let until = Instant::now() + Duration::from_secs(10);
        let mut opened = open.lock().unwrap_or_else(PoisonError::into_inner);
        while !*opened {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            opened = moved
                .wait_timeout(opened, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        self.rested.store(true, Ordering::SeqCst);
    }
}

/// Polls `done` every millisecond for five seconds at most: whether it
/// said so.
fn within_seconds(done: impl Fn() -> bool) -> bool {
    let until = Instant::now() + Duration::from_secs(5);
    while !done() {
        if Instant::now() >= until {
            return false;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    true
}

/// On the card, spec 03 3.10 with flights and the lander on: a title
/// fence's signal given behind a flight held on the card goes into the
/// line, and once the card has run the flight it is set as soon as what
/// title memory shows of the flight has landed, while the rest of the
/// landing, held by the test, still waits on the lander; let go, the rest
/// lands too.
#[test]
fn signals_are_set_before_the_rest_of_a_landing() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let mut fence = std::ptr::null_mut();
    let made = unsafe {
        crate::fence::create(
            std::ptr::null_mut(),
            0,
            0,
            &ID3D12Fence::IID,
            &raw mut fence,
        )
    };
    assert_eq!(made, S_OK);
    let blocker: ID3D12Fence =
        unsafe { host.device().CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
    crate::list::send::wait_sent();
    unsafe { host.queue().Wait(&blocker, 1) }.unwrap();
    let value = host.signal_next().unwrap();
    flights::force(true);
    flights::force_lander(Some(true));
    let shown = Arc::new(AtomicBool::new(false));
    let rested = Arc::new(AtomicBool::new(false));
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let slow = Slow {
        shown: Arc::clone(&shown),
        rested: Arc::clone(&rested),
        gate: Arc::clone(&gate),
    };
    flights::fly(value, &[], 1, Box::new(slow));
    let queued = flights::behind(fence, 7);
    unsafe { blocker.Signal(1) }.unwrap();
    let set = within_seconds(|| unsafe { crate::fence::value(fence) } >= 7);
    let resting = rested.load(Ordering::SeqCst);
    let (open, moved) = &*gate;
    *open.lock().unwrap_or_else(PoisonError::into_inner) = true;
    moved.notify_all();
    flights::drain();
    let rest_landed = within_seconds(|| rested.load(Ordering::SeqCst));
    flights::force_lander(None);
    flights::force(false);
    let release: Count = unsafe { method(fence, 0x10) };
    assert_eq!(unsafe { release(fence) }, 0);
    assert!(queued, "the signal goes behind the flight");
    assert!(set, "the signal is set while the rest of the landing waits");
    assert!(shown.load(Ordering::SeqCst));
    assert!(!resting, "the rest of the landing waited for the gate");
    assert!(rest_landed, "the rest lands once let go");
}

/// On the card, spec 05 3.25.3 with flights and the lander on, the path
/// long sessions ran their scratch slots out on: a submission whose list
/// holds scratch slots lands behind one whose rest holds the lander, as a
/// lander falling behind the card does. Its slots come back as soon as the
/// relay has landed it, while the lander has yet to recycle its list, and
/// stay back once the lander has; until then they were taken until the
/// lander recycled the list.
#[test]
fn scratch_slots_come_back_before_the_lander_recycles() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let (made, views) = super::descriptor::heap(0, 1_000, 1, (0, 0));
    assert_eq!(made, S_OK);
    let Some(card) = (unsafe { heap_of(views.expose_provenance()) }) else {
        panic!("no card side of a view heap");
    };
    let mut list = HostList::fresh(host).unwrap();
    let took = [10, 100].map(|count| list.take_slots(&card, count).is_some());
    let closed = list.close().is_ok();
    let taken = card.scratch_held();
    let value = host.signal_next().unwrap();
    flights::force(true);
    flights::force_lander(Some(true));
    let shown = Arc::new(AtomicBool::new(false));
    let rested = Arc::new(AtomicBool::new(false));
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let slow = Slow {
        shown: Arc::clone(&shown),
        rested: Arc::clone(&rested),
        gate: Arc::clone(&gate),
    };
    flights::fly(value, &[], 1, Box::new(slow));
    let holding = within_seconds(|| shown.load(Ordering::SeqCst));
    Run {
        sides: vec![Side {
            host: list,
            uploads: Vec::new(),
        }],
        order: vec![0],
    }
    .run(host);
    let back = within_seconds(|| card.scratch_held() == (0, 0));
    let resting = rested.load(Ordering::SeqCst);
    let (open, moved) = &*gate;
    *open.lock().unwrap_or_else(PoisonError::into_inner) = true;
    moved.notify_all();
    flights::drain();
    let rest_landed = within_seconds(|| rested.load(Ordering::SeqCst));
    let after = card.scratch_held();
    flights::force_lander(None);
    flights::force(false);
    drop(card);
    let release: Count = unsafe { method(views, 0x10) };
    assert_eq!(unsafe { release(views) }, 0);
    assert_eq!((took, closed), ([true, true], true));
    assert_eq!(taken, (110, 0), "the list held the slots its tables read");
    assert!(holding, "the first landing reached the lander");
    assert!(back, "the slots came back once the relay landed the list");
    assert!(!resting, "the lander was still held when they came back");
    assert!(rest_landed, "the rest lands once let go");
    assert_eq!(
        after,
        (0, 0),
        "the lander's recycling gave nothing back twice"
    );
}

/// Lets the fetches a test held go on, and the relay give slots back as
/// its switch says, when dropped, as the test ends.
struct LetGo;

impl Drop for LetGo {
    /// Lets fetches go on and gives the switch back its word.
    fn drop(&mut self) {
        crate::memory::fetch::hold(false);
        flights::force_slots_at_take(None);
    }
}

/// What a flight that held scratch slots and wrote a piece of a copy with
/// a card side showed, held on the card behind a fence until a signal is
/// queued behind it and in its fetch by the test: whether its batch
/// fetched once, its slots were back while the fetch was held, the
/// signal unset then, the signal set once the fetch was let go, the slots
/// it held at the start, and those held once the lander was done.
#[derive(Debug, PartialEq, Eq)]
struct Held {
    /// Whether the batch fetched once on the copy queue.
    fetched: bool,
    /// Whether the slots were back while the fetch was held.
    back: bool,
    /// Whether the signal behind it was still unset then, and whether it
    /// was set once the fetch was let go.
    signal: (bool, bool),
    /// The slots the list held at the start.
    taken: (u32, u32),
    /// The slots held once the lander was done.
    after: (u32, u32),
}

/// Flies, on `host`, a list holding 110 scratch slots of the view heap
/// `views` that copies 16 bytes of `byte` into the piece of `copy` at
/// `offset`, declared written from title address `start`, behind a fence
/// of the card's, with a title fence's signal queued behind it, and holds
/// the fetch of its landing until its slots are back, or for `waiting`
/// where the relay gives them back after the signals, as it does without
/// `at_take`: what that showed.
fn fly_holding_slots(
    host: &Host,
    (copy, start, offset): (&Arc<crate::memory::copy::Copy>, u64, u64),
    views: *mut c_void,
    (at_take, byte, waiting): (bool, u8, Duration),
) -> Held {
    use crate::memory::factory::{Kind, make};
    let Some(heap) = (unsafe { heap_of(views.expose_provenance()) }) else {
        panic!("no card side of a view heap");
    };
    let Some(card) = copy.card() else {
        panic!("no card side of the copy");
    };
    let mut fence = std::ptr::null_mut();
    let made = unsafe {
        crate::fence::create(
            std::ptr::null_mut(),
            0,
            0,
            &ID3D12Fence::IID,
            &raw mut fence,
        )
    };
    assert_eq!(made, S_OK);
    let _let_go = LetGo;
    flights::force_slots_at_take(Some(at_take));
    let mut list = HostList::fresh(host).unwrap();
    let took = [10, 100].map(|count| list.take_slots(&heap, count).is_some());
    assert_eq!(took, [true, true]);
    list.declare_written(copy, start + offset, 64 << 10);
    let Some(upload) = make(host, Kind::Upload, 16) else {
        panic!("no upload buffer");
    };
    let at = std::ptr::with_exposed_provenance_mut::<u8>(upload.cpu);
    unsafe { at.write_bytes(byte, 16) };
    unsafe {
        list.list()
            .CopyBufferRegion(&card.card.resource, offset + 100, &upload.resource, 0, 16);
    }
    assert!(list.close().is_ok());
    let taken = heap.scratch_held();
    let blocker: ID3D12Fence =
        unsafe { host.device().CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
    crate::list::send::wait_sent();
    unsafe { host.queue().Wait(&blocker, 1) }.unwrap();
    let before = crate::memory::back::fetches();
    Run {
        sides: vec![Side {
            host: list,
            uploads: Vec::new(),
        }],
        order: vec![0],
    }
    .run(host);
    assert!(
        flights::behind(fence, 7),
        "the signal goes behind the flight"
    );
    crate::memory::fetch::hold(true);
    unsafe { blocker.Signal(1) }.unwrap();
    let back = if at_take {
        within_seconds(|| heap.scratch_held() == (0, 0))
    } else {
        std::thread::sleep(waiting);
        heap.scratch_held() == (0, 0)
    };
    let unset = unsafe { crate::fence::value(fence) } < 7;
    crate::memory::fetch::hold(false);
    let set = within_seconds(|| unsafe { crate::fence::value(fence) } >= 7);
    flights::drain();
    let after = heap.scratch_held();
    let fetched = crate::memory::back::fetches() == before + 1;
    drop(upload);
    let release: Count = unsafe { method(fence, 0x10) };
    assert_eq!(unsafe { release(fence) }, 0);
    Held {
        fetched,
        back,
        signal: (unset, set),
        taken,
        after,
    }
}

/// On the card, spec 05 3.25.3 with flights and the lander on: a flight
/// whose list holds scratch slots and writes a piece of a copy with a card
/// side lands with a fetch on the copy queue, which the test holds. With
/// `RAVANA_SLOTS_AT_TAKE` its slots come back while the fetch is held,
/// before the signal behind it is set; without, they are still out then.
/// Either way the signal is set once the fetch is let go, and the
/// lander's recycling gives nothing back twice.
#[test]
fn scratch_slots_come_back_while_the_fetch_runs() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    if !crate::memory::fetch::own_queue(host) {
        return;
    }
    let length = 2_usize << 20;
    let title = vec![0x5A_u8; length];
    let start = title.as_ptr().expose_provenance() as u64;
    let object = 0x5150_00A7_usize;
    crate::memory::table::register(start, length as u64, object);
    let Some(copy) = crate::memory::table::find(host, start, 64) else {
        panic!("no copy of a buffer object");
    };
    if copy.card().is_none() {
        crate::memory::table::unregister(start, object);
        return;
    }
    assert_eq!(copy.refresh(start, length as u64), length as u64);
    let (made, views) = super::descriptor::heap(0, 1_000, 1, (0, 0));
    assert_eq!(made, S_OK);
    flights::force(true);
    flights::force_lander(Some(true));
    crate::memory::back::force_with_flight(Some(false));
    let shown = [(true, 0x3C), (false, 0x4D)].map(|(at_take, byte)| {
        fly_holding_slots(
            host,
            (&copy, start, 1 << 20),
            views,
            (at_take, byte, Duration::from_millis(50)),
        )
    });
    crate::memory::back::force_with_flight(None);
    flights::force_lander(None);
    flights::force(false);
    drop(copy);
    crate::memory::table::unregister(start, object);
    let release: Count = unsafe { method(views, 0x10) };
    assert_eq!(unsafe { release(views) }, 0);
    let both = |back: bool| Held {
        fetched: true,
        back,
        signal: (true, true),
        taken: (110, 0),
        after: (0, 0),
    };
    assert_eq!(shown, [both(true), both(false)]);
    let place = 1 << 20;
    assert_eq!(title[place + 100..place + 116], [0x4D; 16]);
}
