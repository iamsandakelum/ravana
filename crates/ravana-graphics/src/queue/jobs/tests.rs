//! Spec 03's joined parts as the line's thread takes them, on the card:
//! the jobs are made here and done on the test's thread, with flights on
//! for it; why the line parks at a memory wait under a flight's writes;
//! what a patient line passes while flights in the air may meet its
//! memory waits, and how it waits for a value the processor stores; and
//! the seconds that tell where its thread waited.

use std::sync::PoisonError;
use std::sync::atomic::Ordering;
use std::time::Instant;

use windows::Win32::Graphics::Direct3D12::ID3D12Fence;
use windows::core::Interface;

use super::{ACROSS_TESTED, Count, FenceHold, LineJob, LineWork, Stand, UNDONE, Work};
use crate::host::Host;
use crate::list::flights;
use crate::list::handoff::{Run, Side};
use crate::list::host::HostList;
use crate::output::card_times::{Program, TESTED};
use crate::queue::line::Standing;

/// A submission of `count` empty lists on `host`.
fn empty_run(host: &Host, count: usize) -> Run {
    let sides = (0..count)
        .map(|_| {
            let mut list = HostList::fresh(host).unwrap();
            assert!(list.close().is_ok());
            Side {
                host: list,
                uploads: Vec::new(),
            }
        })
        .collect();
    Run {
        sides,
        order: (0..count).collect(),
    }
}

/// A submission of one empty list on `host` carrying `nanos` of estimated
/// ray-tracing structure work, holding an item that goes to the card alone
/// when `alone`.
fn structure_run(host: &Host, nanos: u64, alone: bool) -> Run {
    let mut run = empty_run(host, 1);
    if let Some(side) = run.sides.first_mut() {
        side.host.set_structure_work(nanos, alone);
    }
    run
}

/// A submission of one list on `host` that stamped the card's clock for a
/// pass of Ravana's own, the card's time stamped for this thread.
fn stamped_run(host: &Host) -> Run {
    let mut list = HostList::fresh(host).unwrap();
    list.time_work(host, Program::Own("joined"));
    assert!(list.close().is_ok());
    Run {
        sides: vec![Side {
            host: list,
            uploads: Vec::new(),
        }],
        order: vec![0],
    }
}

/// On the card with flights on for this thread: a queue's submission of
/// two lists takes along its signal, a wait for the fence at the value
/// that signal sets, and its next submission, which begins third in the
/// joined order; it takes nothing of another queue, and no part past the
/// most. Done while the relay is held from landing, the fence keeps its
/// value until the joined parts have landed, then takes the signal's. The
/// card itself is never held: other tests' work on the host's queue, with
/// the queue's lock taken while they wait for the card, would stop this
/// one's sending.
#[test]
fn a_submission_takes_along_what_follows_it() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    flights::force(true);
    let mut fence = std::ptr::null_mut();
    let id = ID3D12Fence::IID;
    let made =
        unsafe { crate::fence::create(std::ptr::null_mut(), 1, 0, &raw const id, &raw mut fence) };
    assert_eq!(made, crate::object::S_OK);
    let held = unsafe { FenceHold::take(fence) };
    let mut job = LineJob::new(1, Work::Run(empty_run(host, 2)));
    let signal = Work::Signal {
        fence: held.clone(),
        value: 7,
    };
    let wait = Work::Fence {
        fence: held.clone(),
        value: 7,
        put: Instant::now(),
    };
    let taken = [
        job.take_along(LineJob::new(1, signal)).ok(),
        job.take_along(LineJob::new(1, wait)).ok(),
        job.take_along(LineJob::new(1, Work::Run(empty_run(host, 1))))
            .ok(),
    ];
    let other = job
        .take_along(LineJob::new(2, Work::Run(empty_run(host, 1))))
        .is_err();
    let parts = match &job.work {
        Work::Joined { parts, .. } => parts.clone(),
        _ => Vec::new(),
    };
    let past_most = job.work.takes(&Work::Run(empty_run(host, 1)), (2, 48));
    flights::hold_relay(true);
    UNDONE.fetch_add(2, Ordering::AcqRel);
    job.run(false);
    let while_held = held.value();
    flights::hold_relay(false);
    flights::drain();
    flights::force(false);
    let landed = held.value();
    drop(held);
    unsafe { crate::fence::let_go(fence) };
    assert_eq!(taken, [Some(false), Some(false), Some(true)]);
    assert!(other, "another queue's submission was taken along");
    assert_eq!(parts, [2]);
    assert!(!past_most, "a part past the most of two was taken along");
    assert_eq!((while_held, landed), (1, 7));
}

/// On the card with flights on for this thread: with joins across queues
/// on, a submission takes along another queue's submission, counted among
/// its other queues, and says it joins other queues; another queue's
/// signal or wait, even one met already, is never taken; with joins across
/// queues off, another queue's submission is not taken either.
#[test]
fn other_queues_join_only_their_submissions() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    flights::force(true);
    let mut fence = std::ptr::null_mut();
    let id = ID3D12Fence::IID;
    let made =
        unsafe { crate::fence::create(std::ptr::null_mut(), 1, 0, &raw const id, &raw mut fence) };
    assert_eq!(made, crate::object::S_OK);
    let held = unsafe { FenceHold::take(fence) };
    ACROSS_TESTED.set(true);
    let mut job = LineJob::new(1, Work::Run(empty_run(host, 1)));
    let joins = job.joins_queues();
    let signal = Work::Signal {
        fence: held.clone(),
        value: 3,
    };
    let wait = Work::Fence {
        fence: held.clone(),
        value: 0,
        put: Instant::now(),
    };
    let refused = [
        job.take_along(LineJob::new(2, signal)).is_err(),
        job.take_along(LineJob::new(2, wait)).is_err(),
    ];
    let taken = job
        .take_along(LineJob::new(2, Work::Run(empty_run(host, 1))))
        .ok();
    let others = match &job.work {
        Work::Joined { others, .. } => others.clone(),
        _ => Vec::new(),
    };
    ACROSS_TESTED.set(false);
    let mut alone = LineJob::new(1, Work::Run(empty_run(host, 1)));
    let off = alone
        .take_along(LineJob::new(3, Work::Run(empty_run(host, 1))))
        .is_err();
    let joins_off = alone.joins_queues();
    drop((job, alone));
    flights::force(false);
    drop(held);
    unsafe { crate::fence::let_go(fence) };
    assert!(joins);
    assert_eq!(refused, [true, true]);
    assert_eq!(taken, Some(true));
    assert_eq!(others, [2]);
    assert!(
        off,
        "another queue's submission was taken with joins across queues off"
    );
    assert!(!joins_off);
}

/// On the card with flights on and the card's time stamped for this thread:
/// a submission's lists carry its own queue from the moment it is a job,
/// and with joins across queues on, another queue's submission taken along
/// keeps that queue's, so the card's time by queue tells each queue's lists
/// apart.
#[test]
fn joined_queues_keep_their_own_for_card_times() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    flights::force(true);
    TESTED.set(true);
    ACROSS_TESTED.set(true);
    let mut job = LineJob::new(1, Work::Run(stamped_run(host)));
    let taken = job
        .take_along(LineJob::new(2, Work::Run(stamped_run(host))))
        .ok();
    let queues: Vec<usize> = match &job.work {
        Work::Joined { run, .. } => run
            .sides
            .iter()
            .map(|side| side.host.sent_queue())
            .collect(),
        _ => Vec::new(),
    };
    ACROSS_TESTED.set(false);
    TESTED.set(false);
    drop(job);
    flights::force(false);
    assert_eq!(taken, Some(true));
    assert_eq!(queues, [1, 2]);
}

/// On the card with flights on and questions asked ahead for this thread:
/// a submission the line takes out lifts its lists' stamps to the last wait
/// its queue let go; a wait taken along notes its queue's going first, so a
/// submission taken along after it is lifted past it, while the lists taken
/// out before keep theirs; a list its submit gave no stamp keeps none. The
/// group then runs, its question answered from what was asked ahead, and
/// leaves no query standing.
#[test]
fn submissions_taken_out_answer_only_past_their_queues_waits() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    flights::force(true);
    crate::list::ahead::TESTED.set(true);
    let mut fence = std::ptr::null_mut();
    let id = ID3D12Fence::IID;
    let made =
        unsafe { crate::fence::create(std::ptr::null_mut(), 1, 0, &raw const id, &raw mut fence) };
    assert_eq!(made, crate::object::S_OK);
    let held = unsafe { FenceHold::take(fence) };
    let mut first = empty_run(host, 2);
    let put = crate::list::ahead::submitted();
    for side in &mut first.sides {
        side.host.given_at(put);
    }
    crate::list::ahead::wait_went(1);
    let went_before = crate::list::ahead::went(1);
    let mut later = empty_run(host, 1);
    later.sides[0]
        .host
        .given_at(crate::list::ahead::submitted());
    let unstamped = empty_run(host, 1);
    let mut job = LineJob::new(1, Work::Run(first));
    job.taken_out();
    let wait = Work::Fence {
        fence: held.clone(),
        value: 0,
        put: Instant::now(),
    };
    let taken = [
        job.take_along(LineJob::new(1, wait)).ok(),
        job.take_along(LineJob::new(1, Work::Run(later))).ok(),
        job.take_along(LineJob::new(1, Work::Run(unstamped))).ok(),
    ];
    let went_after = crate::list::ahead::went(1);
    let stamps: Vec<(u64, u64)> = match &job.work {
        Work::Joined { run, .. } => run
            .sides
            .iter()
            .map(|side| side.host.ask_stamps())
            .collect(),
        _ => Vec::new(),
    };
    UNDONE.fetch_add(3, Ordering::AcqRel);
    job.run(false);
    flights::drain();
    let standing = ravana_watch::standing();
    crate::list::ahead::TESTED.set(false);
    flights::force(false);
    drop(held);
    unsafe { crate::fence::let_go(fence) };
    assert_eq!(taken, [Some(false), Some(true), Some(true)]);
    assert!(put != 0 && went_before > put && went_after > went_before);
    assert_eq!(stamps.len(), 4);
    assert_eq!(&stamps[..2], [(put, went_before), (put, went_before)]);
    assert!(stamps[2].0 > went_before && stamps[2].0 < went_after);
    assert_eq!(stamps[2].1, went_after);
    assert_eq!(stamps[3], (0, 0));
    assert!(
        !standing,
        "the preparation answered ahead left its query standing"
    );
}

/// On the card with flights on for this thread: a submission of 30 ms of
/// estimated structure work takes along one of 15 ms but not one of 10 ms
/// more, which would take the group past the 50 ms cap; one holding an item
/// that goes to the card alone takes nothing along and is taken by
/// nothing; with pacing off for the thread, the 10 ms one is taken.
#[test]
fn structure_work_caps_what_goes_together() {
    const MS: u64 = 1_000_000;
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    flights::force(true);
    let mut job = LineJob::new(1, Work::Run(structure_run(host, 30 * MS, false)));
    let fifteen = job
        .take_along(LineJob::new(
            1,
            Work::Run(structure_run(host, 15 * MS, false)),
        ))
        .ok();
    let ten = job
        .take_along(LineJob::new(
            1,
            Work::Run(structure_run(host, 10 * MS, false)),
        ))
        .is_err();
    let mut alone = LineJob::new(1, Work::Run(structure_run(host, 60 * MS, true)));
    let into_alone = alone
        .take_along(LineJob::new(1, Work::Run(empty_run(host, 1))))
        .is_err();
    let mut plain = LineJob::new(1, Work::Run(empty_run(host, 1)));
    let alone_taken = plain
        .take_along(LineJob::new(
            1,
            Work::Run(structure_run(host, 60 * MS, true)),
        ))
        .is_err();
    crate::list::pacing::force(Some(false));
    let mut unpaced = LineJob::new(1, Work::Run(structure_run(host, 45 * MS, false)));
    let off = unpaced
        .take_along(LineJob::new(
            1,
            Work::Run(structure_run(host, 10 * MS, false)),
        ))
        .ok();
    crate::list::pacing::force(None);
    drop((job, alone, plain, unpaced));
    flights::force(false);
    assert_eq!(fifteen, Some(true));
    assert!(ten, "a group past the cap was joined");
    assert!(
        into_alone && alone_taken,
        "an item that goes alone was joined"
    );
    assert_eq!(off, Some(true));
}

/// On the card: what the line's thread spends on a job is counted apart by
/// its kind, a submission's as submissions' and a signal's as fences', and
/// nothing apart for a wait.
#[test]
fn line_time_is_counted_by_kind() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let mut fence = std::ptr::null_mut();
    let id = ID3D12Fence::IID;
    let made =
        unsafe { crate::fence::create(std::ptr::null_mut(), 1, 0, &raw const id, &raw mut fence) };
    assert_eq!(made, crate::object::S_OK);
    let held = unsafe { FenceHold::take(fence) };
    let run = Work::Run(empty_run(host, 1));
    let signal = Work::Signal {
        fence: held.clone(),
        value: 1,
    };
    let wait = Work::Fence {
        fence: held.clone(),
        value: 0,
        put: Instant::now(),
    };
    let kinds = [
        run.kind_of_work(),
        signal.kind_of_work(),
        wait.kind_of_work(),
    ];
    drop((run, signal, wait, held));
    unsafe { crate::fence::let_go(fence) };
    assert!(
        matches!(kinds, [Some(Count::OnRuns), Some(Count::OnSignals), None]),
        "{kinds:?}"
    );
}

/// A second in which the line counted nothing else still tells its gaps:
/// with no count of the line's own, a line of the test's whose gaps are
/// counted, a gap of the card's opened and closed on it, has its gaps told
/// and taken, the gap among them, and the fence waits counted in that
/// second are taken with them; a line whose gaps are not counted, or none,
/// tells none.
#[test]
fn a_second_counting_nothing_else_tells_the_gaps() {
    use super::{COUNTS, FENCES_PUT, SubmitLine, WAITS, speak_second};
    let line = SubmitLine::<LineJob>::new(true).measured(true);
    line.card_idle();
    line.card_fed();
    let many = 1_u64 << 40;
    WAITS[FENCES_PUT].fetch_add(many, Ordering::Relaxed);
    let told = speak_second(&[0; COUNTS], Some(&line), 1);
    let left = WAITS[FENCES_PUT].load(Ordering::Relaxed);
    assert_eq!(told.map(|gaps| gaps.gaps), Some(1));
    assert!(left < many, "the second's fence waits stayed: {left}");
    assert_eq!(line.take_gaps().gaps, 0);
    let unmeasured = SubmitLine::<LineJob>::new(true);
    assert_eq!(speak_second(&[0; COUNTS], Some(&unmeasured), 1), None);
    assert_eq!(speak_second(&[0; COUNTS], None, 1), None);
}

/// The line's processor time is told in milliseconds a frame over the
/// second's frames, none when the clock went back, and over one frame at
/// least.
#[test]
fn processor_time_is_told_a_frame() {
    assert!((super::processor_ms(3_000_000, 1_000_000, 10.0) - 20.0).abs() < 1e-9);
    assert!(super::processor_ms(5, 9, 10.0).abs() < 1e-9);
    assert!((super::processor_ms(20_000, 0, 0.0) - 2.0).abs() < 1e-9);
}

/// A flight's landing with nothing to land.
struct Nothing;

impl flights::Lands for Nothing {
    /// No plan.
    fn plan(&mut self) -> Option<crate::memory::back::Plan> {
        None
    }

    /// Nothing to land.
    fn land(self: Box<Self>, _host: &Host) {}
}

/// On the card with flights on for this thread, for the line's gaps: a
/// memory wait whose place a flight in the air may write, as its shaders
/// declare, with no value of its own written there, parks the line for
/// that flight's landing, which alone can meet it; once the flight has
/// landed, for its writer. A fence wait parks for its fence.
#[test]
fn a_wait_under_a_flights_writes_parks_for_its_landing() {
    use crate::list::wait::ValueWait;
    use crate::queue::line::Park;
    use windows::Win32::Graphics::Direct3D12::D3D12_FENCE_FLAG_NONE;
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let place = Box::new(0_u64);
    let address = u64::try_from(std::ptr::from_ref(place.as_ref()).expose_provenance()).unwrap();
    let wait = ValueWait {
        address,
        compare: 3,
        reference: 5,
        wide: true,
    };
    let parks = || LineJob::parks_at(&Stand::Memory(wait, 1));
    flights::force(true);
    let blocker: ID3D12Fence =
        unsafe { host.device().CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
    crate::list::send::wait_sent();
    unsafe { host.queue().Wait(&blocker, 1) }.unwrap();
    let value = host.signal_next().unwrap();
    flights::fly(value, &[(address, address + 8)], 1, Box::new(Nothing));
    let in_the_air = parks();
    let met_in_the_air = flights::meets(&wait);
    unsafe { blocker.Signal(1) }.unwrap();
    flights::drain();
    let landed = parks();
    flights::force(false);
    let mut fence = std::ptr::null_mut();
    let id = ID3D12Fence::IID;
    let made =
        unsafe { crate::fence::create(std::ptr::null_mut(), 1, 0, &raw const id, &raw mut fence) };
    assert_eq!(made, crate::object::S_OK);
    let held = unsafe { FenceHold::take(fence) };
    let fenced = LineJob::parks_at(&Stand::Fence(held.clone(), 2));
    drop(held);
    unsafe { crate::fence::let_go(fence) };
    assert_eq!(met_in_the_air, None);
    assert_eq!(
        (in_the_air, landed, fenced),
        (Park::Landing, Park::Writer, Park::Fence)
    );
    assert_eq!(*place, 0);
}

/// On the card: a submission whose lists write a value behind them over a
/// memory wait's place brings the wait, whatever the value; one writing
/// beside the place does not. A signal brings a fence wait at its value or
/// below and not above, and submissions prepared as one bring it through
/// the signals they took along. A line holding the wait alone tells it
/// unseen, and with the submission that writes it, of another queue, not
/// sent yet, unsent.
#[test]
fn what_a_job_writes_brings_a_wait() {
    use crate::list::host::Deferred;
    use crate::queue::values::Written;
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let place = Box::new(0_u64);
    let address = u64::try_from(std::ptr::from_ref(place.as_ref()).expose_provenance()).unwrap();
    let write_at = |at: u64, value: u64| {
        let mut run = empty_run(host, 1);
        if let Some(side) = run.sides.first_mut() {
            side.host.defer(Deferred {
                address: usize::try_from(at).unwrap(),
                bytes: 8,
                written: Written::Plain(value),
            });
        }
        run
    };
    let memory = Stand::Memory(equal(address, 5), TEST_QUEUES[0]);
    let over = LineJob::new(TEST_QUEUES[1], Work::Run(write_at(address, 3)));
    let beside = LineJob::new(TEST_QUEUES[1], Work::Run(write_at(address + 8, 5)));
    let writes = (over.brings(&memory), beside.brings(&memory));
    let mut fence = std::ptr::null_mut();
    let id = ID3D12Fence::IID;
    let made =
        unsafe { crate::fence::create(std::ptr::null_mut(), 1, 0, &raw const id, &raw mut fence) };
    assert_eq!(made, crate::object::S_OK);
    let held = unsafe { FenceHold::take(fence) };
    let signal = LineJob::new(
        TEST_QUEUES[1],
        Work::Signal {
            fence: held.clone(),
            value: 7,
        },
    );
    let joined = LineJob::new(
        TEST_QUEUES[1],
        Work::Joined {
            run: empty_run(host, 1),
            parts: Vec::new(),
            signals: vec![(held.clone(), 7)],
            others: Vec::new(),
        },
    );
    let at = |value: u64| Stand::Fence(held.clone(), value);
    let signals = [
        signal.brings(&at(5)),
        signal.brings(&at(7)),
        signal.brings(&at(9)),
        joined.brings(&at(7)),
        joined.brings(&at(9)),
        over.brings(&at(1)),
    ];
    let line = crate::queue::line::SubmitLine::<LineJob>::new(true);
    line.put(
        TEST_QUEUES[0],
        vec![memory_job(TEST_QUEUES[0], equal(address, 5))],
    );
    let alone = line.standings();
    line.put(TEST_QUEUES[1], vec![over]);
    let written = line.standings();
    drop((beside, signal, joined, held, line));
    unsafe { crate::fence::let_go(fence) };
    forget_test_queues();
    assert_eq!(writes, (true, false));
    assert_eq!(signals, [true, true, false, true, false, false]);
    assert_eq!(alone, [(0, Standing::Unseen)]);
    assert_eq!(written, [(0, Standing::Unsent)]);
    assert_eq!(*place, 0);
}

/// A flight's landing whose lists write `values` once they have run, as a
/// submission's deferred writes are told; it lands none of them itself.
struct Writes(Vec<crate::list::host::Deferred>);

impl flights::Lands for Writes {
    /// No plan.
    fn plan(&mut self) -> Option<crate::memory::back::Plan> {
        None
    }

    /// Nothing to land.
    fn land(self: Box<Self>, _host: &Host) {}

    /// The values its lists write.
    fn values(&self) -> Vec<crate::list::host::Deferred> {
        self.0.clone()
    }
}

/// The queues the patient line's card tests put their work in.
const TEST_QUEUES: [usize; 3] = [0x7E57_0A10, 0x7E57_0A20, 0x7E57_0A30];

/// The address of `place`, a wait's place in the test's memory.
fn address_of(place: &std::sync::atomic::AtomicU64) -> u64 {
    u64::try_from(place.as_ptr().expose_provenance()).unwrap()
}

/// A wait for the 64-bit value at `address` to equal `reference`.
const fn equal(address: u64, reference: u64) -> crate::list::wait::ValueWait {
    crate::list::wait::ValueWait {
        address,
        compare: 3,
        reference,
        wide: true,
    }
}

/// A job of `queue` that waits for `wait`, put now.
fn memory_job(queue: usize, wait: crate::list::wait::ValueWait) -> LineJob {
    LineJob::new(
        queue,
        Work::Memory {
            wait,
            put: Instant::now(),
        },
    )
}

/// A present of `queue` with nothing to show, counted as work not done.
fn present_job(queue: usize) -> LineJob {
    use crate::queue::present::{Placement, Present};
    UNDONE.fetch_add(1, Ordering::AcqRel);
    let present = Present {
        frame: 0,
        base: None,
        overlay: None,
        parameters: 0,
        placements: [Placement::NONE; 2],
    };
    LineJob::new(queue, Work::Present(present))
}

/// Lets the test queues go.
fn forget_test_queues() {
    for queue in TEST_QUEUES {
        super::forget(queue);
        crate::list::beside::forget(queue);
    }
}

/// On the card with flights on for this thread, at the stage whose presents
/// wait for no landing, the choice of a line patient with no time to spare,
/// a present behind a queue's memory wait:
/// while a flight in the air may write the wait's place, as its shaders
/// declare, the wait is one a landing may meet and is not passed; another
/// queue's wait whose value a flight in the air writes is met by it and
/// goes, a wait a landing will meet, which a line with flights' values
/// not counted as met would leave to the landing; once the flights have
/// landed and memory still does not meet the first wait, nothing to come
/// may meet it, and the line passes it by force, the present after it.
#[test]
fn a_patient_line_leaves_waits_flights_may_meet_to_their_landing() {
    use crate::list::host::Deferred;
    use crate::queue::line::SubmitLine;
    use crate::queue::values::Written;
    use std::sync::atomic::AtomicU64;
    use windows::Win32::Graphics::Direct3D12::D3D12_FENCE_FLAG_NONE;
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let places = (Box::new(AtomicU64::new(0)), Box::new(AtomicU64::new(0)));
    let (first, second) = (address_of(&places.0), address_of(&places.1));
    let queues = TEST_QUEUES;
    let line = SubmitLine::<LineJob>::new(true).patient(Some(std::time::Duration::ZERO));
    let look = || line.look(line.limit());
    flights::force_stage(3);
    flights::drain();
    let blocker: ID3D12Fence =
        unsafe { host.device().CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
    crate::list::send::wait_sent();
    unsafe { host.queue().Wait(&blocker, 1) }.unwrap();
    let value = host.signal_next().unwrap();
    flights::fly(value, &[(first, first + 8)], 1, Box::new(Nothing));
    line.put(queues[0], vec![memory_job(queues[0], equal(first, 5))]);
    line.put(queues[1], vec![present_job(queues[1])]);
    look();
    let first_stand = Stand::Memory(equal(first, 5), queues[0]);
    let under_writes = (line.counts(), LineJob::lands(&first_stand));
    let seven = Deferred {
        address: usize::try_from(second).unwrap(),
        bytes: 8,
        written: Written::Plain(7),
    };
    let value = host.signal_next().unwrap();
    flights::fly(value, &[], 1, Box::new(Writes(vec![seven])));
    let second_stand = Stand::Memory(equal(second, 7), queues[2]);
    let landing_meets = LineJob::lands(&second_stand);
    line.put(queues[2], vec![memory_job(queues[2], equal(second, 7))]);
    look();
    let met_in_the_air = line.counts();
    unsafe { blocker.Signal(1) }.unwrap();
    flights::drain();
    let landed = (LineJob::lands(&first_stand), LineJob::is_met(&first_stand));
    look();
    let passed = line.counts();
    flights::force(false);
    forget_test_queues();
    assert_eq!(under_writes, ((1, 0, 2), true));
    assert!(landing_meets, "a flight's value meets the wait on landing");
    assert_eq!(met_in_the_air, (1, 0, 2));
    assert_eq!(landed, (false, false));
    assert_eq!(passed, (0, 0, 0));
    assert_eq!(
        (
            places.0.load(Ordering::Acquire),
            places.1.load(Ordering::Acquire)
        ),
        (0, 0)
    );
}

/// On the card with flights on for this thread, at the stage whose presents
/// wait for no landing: the game's line is as patient as the switch says,
/// and a line patient for the 100 milliseconds the switch gives unless set
/// holds a present behind a queue's wait for a value the processor stores
/// only after the present was put, no flight writing its place: the first
/// look leaves it, which begins the wait's stand, no landing to come; the
/// store frees the wait, nothing passed, and the present goes after it. A
/// wait for a value never stored stands at the first look too and is
/// passed by force once it has stood the patience, the present after it,
/// its place as it was.
#[test]
fn a_patient_line_waits_for_a_value_the_processor_stores() {
    use crate::queue::line::SubmitLine;
    use std::sync::atomic::AtomicU64;
    use std::time::Duration;
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    if crate::host::host().is_none() {
        return;
    }
    let places = (Box::new(AtomicU64::new(0)), Box::new(AtomicU64::new(0)));
    let (first, second) = (address_of(&places.0), address_of(&places.1));
    let queues = TEST_QUEUES;
    let patience = Duration::from_millis(super::WAIT_FORCE_MS_DEFAULT);
    let games = super::line().map(SubmitLine::patience);
    let line = SubmitLine::<LineJob>::new(true).patient(Some(patience));
    let look = || line.look(line.limit());
    let told = || super::FORCED_TOLD.load(Ordering::Acquire);
    flights::force_stage(3);
    flights::drain();
    let before = told();
    line.put(queues[0], vec![memory_job(queues[0], equal(first, 5))]);
    line.put(queues[1], vec![present_job(queues[1])]);
    look();
    let standing = (
        line.counts(),
        LineJob::lands(&Stand::Memory(equal(first, 5), queues[0])),
    );
    places.0.store(5, Ordering::Release);
    look();
    let stored = (line.counts(), told() - before);
    line.put(queues[0], vec![memory_job(queues[0], equal(second, 7))]);
    line.put(queues[1], vec![present_job(queues[1])]);
    look();
    let held = line.counts();
    std::thread::sleep(patience);
    look();
    let passed = (line.counts(), told() - before);
    flights::force(false);
    forget_test_queues();
    assert_eq!(games, Some(super::patience()));
    assert_eq!(standing, ((1, 0, 2), false));
    assert_eq!(stored, ((0, 0, 0), 0));
    assert_eq!(held, (1, 0, 2));
    assert_eq!(passed.0, (0, 0, 0));
    assert!(passed.1 >= 1, "the wait never stored was not passed");
    assert_eq!(places.1.load(Ordering::Acquire), 0);
}
