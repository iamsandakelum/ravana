//! Descriptor records read by address, on the card: the address map's
//! places kept current at each submission with no readying per draw,
//! `RAVANA_ADDRESS_KEPT`. A window the map names is asked of the write
//! log and brought up at the submission of a list bound for records with
//! no step of its own, and at none of a list that is not; a buffer object
//! under an open write lock whose copy the map names goes up ahead of such
//! a submission, found open as the first such bind begins the listing;
//! with the switch at `1` every submission keeps them current, at `0`
//! none does.

use std::sync::PoisonError;
use std::sync::atomic::Ordering;

use super::address::{card_heap, release};
use crate::host::Host;
use crate::list::handoff::{Run, Side};
use crate::list::host::HostList;
use crate::memory::address::{
    MODE_TESTED, Mode, PAGE, bind_records, counted_tested, exact, exact_or_ask, pass,
};
use crate::memory::factory::{self, Buffer, Kind};
use crate::memory::finals::{self, Lock};
use crate::memory::table::{self, WINDOW};
use crate::memory::uploaded::{self, Creating};

/// The memory table's name for the tests' buffer object.
const OBJECT: usize = 0x5150_0020;

/// Buffer objects registered whatever their switch says, while held, and
/// as it says once let go, a failed test's too.
#[derive(Debug)]
struct Objects;

impl Objects {
    /// Registers buffer objects from now on.
    fn on() -> Self {
        uploaded::TESTED.store(true, Ordering::Relaxed);
        Self
    }
}

impl Drop for Objects {
    /// Registers them as the switch says again.
    fn drop(&mut self) {
        uploaded::TESTED.store(false, Ordering::Relaxed);
    }
}

/// Write-watched memory of the tests' own, a window's bytes from `lowest`
/// up on the windows' grid, which the write log answers for: its first
/// byte; none where none can be had.
fn watched(lowest: usize) -> Option<usize> {
    let bytes = usize::try_from(WINDOW).ok()?;
    let placement = ravana_sys::vm::Placement {
        lowest,
        highest: (1 << 37) - 1,
        alignment: bytes,
        top_down: false,
    };
    ravana_sys::vm::allocate(None, bytes, 0x20_3000, 0x04, placement).ok()
}

/// Write-combined memory of the tests' own, a page from `lowest` up,
/// marked so for the class of buffer objects: its first byte; none where
/// none can be had.
fn combined(lowest: usize) -> Option<usize> {
    let bytes = usize::try_from(PAGE).ok()?;
    let placement = ravana_sys::vm::Placement {
        lowest,
        highest: (1 << 37) - 1,
        alignment: bytes,
        top_down: false,
    };
    let memory = ravana_sys::vm::allocate(None, bytes, 0x3000, 0x04, placement).ok()?;
    ravana_watch::notices::reserved(memory, bytes, (0x283, 0x2404));
    Some(memory)
}

/// A buffer object the processor writes over the page of write-combined
/// memory at `memory`, made as the title makes one whose making allocates
/// its memory, and registered in the memory table as the device would:
/// the buffer made.
fn object(memory: usize) -> finals::Buffer {
    let length = usize::try_from(PAGE).unwrap();
    let made = finals::Buffer {
        flags: 4,
        memory,
        length,
    };
    uploaded::creating(Creating {
        bind: 8,
        flags: 0,
        allocates: true,
        initial_data: false,
        ring: false,
        object_ring: false,
        taken_ring: false,
    });
    assert!(uploaded::created(made));
    uploaded::create_ended();
    table::register(memory as u64, PAGE, OBJECT);
    made
}

/// Frees the tests' memory at `memory`.
fn free(memory: usize) {
    unsafe { ravana_sys::vm::free(memory, 0, 0x8000) }.unwrap();
}

/// `length` bytes of a pattern of `seed`.
fn pattern(length: usize, seed: usize) -> Vec<u8> {
    (0..length)
        .map(|index| u8::try_from((index * 7 + seed * 31) % 251).unwrap())
        .collect()
}

/// Writes `bytes` into the tests' memory at `at`, as the game's processor
/// would.
fn put(at: u64, bytes: &[u8]) {
    let into = std::ptr::with_exposed_provenance_mut::<u8>(usize::try_from(at).unwrap());
    unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), into, bytes.len()) };
}

/// Runs `list`, closed, as a submission of its own on `host`, the card
/// waited for.
fn submit(host: &Host, mut list: HostList) {
    assert!(list.close().is_ok());
    Run {
        sides: vec![Side {
            host: list,
            uploads: Vec::new(),
        }],
        order: vec![0],
    }
    .run(host);
}

/// A list bound for programs reading records by address in `heap`.
fn bound(host: &Host, heap: &std::sync::Arc<crate::descriptor::pc::PcHeap>) -> HostList {
    let mut list = HostList::fresh(host).unwrap();
    assert!(bind_records(host, &mut list, heap).is_some());
    assert!(list.address.reads_records() && list.steps().is_empty());
    list
}

/// `bytes` bytes from byte `at` of `buffer` as the card holds them, copied
/// back by a list run at once.
fn read_back(host: &Host, buffer: &Buffer, at: u64, bytes: u64) -> Vec<u8> {
    let back = factory::make(host, Kind::ReadBack, bytes).unwrap();
    let mut list = HostList::fresh(host).unwrap();
    unsafe {
        list.list().CopyBufferRegion(
            &back.resource,
            back.at,
            &buffer.resource,
            buffer.at + at,
            bytes,
        );
    }
    assert!(list.close().is_ok());
    assert!(host.run_now(&[list.command_list()]).is_ok());
    list.recycle();
    let length = usize::try_from(bytes).unwrap();
    unsafe { std::slice::from_raw_parts(std::ptr::with_exposed_provenance::<u8>(back.cpu), length) }
        .to_vec()
}

/// What the counts of this thread's keeping moved by from `before`: the
/// submissions, the windows and other copies asked, the bytes brought up,
/// the objects sent and the microseconds.
fn moved<const N: usize>(before: [u64; N]) -> [u64; N] {
    let after = counted_tested();
    std::array::from_fn(|at| after[at] - before[at])
}

/// A range of the tests' write-watched memory from `lowest` up placed in a
/// window, as a record naming it asks: the memory, and the window's copy
/// with the page's offset in it; none where the memory cannot be had.
fn placed_window(
    host: &Host,
    lowest: usize,
) -> Option<(usize, std::sync::Arc<crate::memory::copy::Copy>, u64)> {
    let memory = watched(lowest)?;
    let page = memory as u64 + PAGE;
    assert!(!exact_or_ask(page + 0x100, 0x400));
    pass(host);
    assert!(exact(page + 0x100, 0x400));
    let copy = table::existing(page, PAGE).unwrap();
    assert!(copy.is_window());
    let offset = page - copy.range().0;
    Some((memory, copy, offset))
}

/// On the card, a window the address map names is kept current with no
/// readying: a range a record asks is placed in a window of the tests'
/// write-watched memory; the submission of a list bound for records, with
/// no step of its own, asks the write log about it and brings it up, the
/// card reading the bytes written; new bytes stay out at the submission of
/// a list not bound for records and come in at the next one bound for
/// them. Each keeping submission is counted, with the window asked and the
/// bytes brought up.
#[test]
fn windows_are_kept_current_without_readying() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some((card, views)) = card_heap() else {
        return;
    };
    let Some(host) = crate::host::host() else {
        return;
    };
    let Some((memory, copy, offset)) = placed_window(host, 0x1B_0000_0000) else {
        drop(card);
        release(views);
        return;
    };
    let page = memory as u64 + PAGE;
    let length = usize::try_from(PAGE).unwrap();
    let first = pattern(length, 1);
    put(page, &first);
    let before = counted_tested();
    submit(host, bound(host, &card));
    let held = read_back(host, copy.shader_buffer(), offset, PAGE);
    assert!(held == first, "the window was not brought up");
    let [submissions, windows, _, bytes, _, _] = moved(before);
    assert_eq!(submissions, 1);
    assert!(windows >= 1 && bytes >= PAGE, "{windows} {bytes}");
    let second = pattern(length, 2);
    put(page, &second);
    let before = counted_tested();
    submit(host, HostList::fresh(host).unwrap());
    let held = read_back(host, copy.shader_buffer(), offset, PAGE);
    assert!(
        held == first,
        "a list not bound for records kept the window"
    );
    assert_eq!(moved(before)[0], 0);
    submit(host, bound(host, &card));
    let held = read_back(host, copy.shader_buffer(), offset, PAGE);
    assert!(held == second, "the window's new bytes were not brought up");
    drop(copy);
    free(memory);
    drop(card);
    release(views);
}

/// On the card, a buffer object under an open write lock whose copy the
/// address map names goes up with no readying: placed for a record, its
/// copy takes the bytes it held; a write lock opens on it and the game
/// writes under it; the submission of a list not bound for records leaves
/// the copy as it was, nothing listed yet; the first bind for records
/// lists the object found open, and its list's submission, with no step
/// and no open use of its own, sends the new bytes up ahead of it,
/// counted. Its lock closed and its memory released, the listing lets it
/// go.
#[test]
fn objects_under_open_locks_go_up_without_readying() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    let Some((card, views)) = card_heap() else {
        return;
    };
    let Some(host) = crate::host::host() else {
        return;
    };
    let Some(memory) = combined(0x1B_8000_0000) else {
        drop(card);
        release(views);
        return;
    };
    let objects = Objects::on();
    let at = memory as u64;
    let length = usize::try_from(PAGE).unwrap();
    let first = pattern(length, 3);
    put(at, &first);
    let made = object(memory);
    assert!(!exact_or_ask(at, PAGE));
    pass(host);
    assert!(exact(at, PAGE));
    let copy = uploaded::copy_holding(at, PAGE).unwrap();
    let lock = Lock {
        pointer: memory,
        size: length,
        mode: 2,
        buffer: Some(made),
    };
    assert!(uploaded::locked(&lock));
    let second = pattern(length, 4);
    put(at, &second);
    submit(host, HostList::fresh(host).unwrap());
    let held = read_back(host, copy.shader_buffer(), 0, PAGE);
    assert!(
        held == first,
        "the object went up with no list bound for records"
    );
    let before = counted_tested();
    submit(host, bound(host, &card));
    let held = read_back(host, copy.shader_buffer(), 0, PAGE);
    assert!(
        held == second,
        "the object under an open lock did not go up"
    );
    let [submissions, _, _, _, open, _] = moved(before);
    assert_eq!((submissions, open), (1, 1));
    assert!(uploaded::unlocking(&lock));
    uploaded::released(memory);
    table::unregister(at, OBJECT);
    assert!(uploaded::open_named(|_| true).is_empty());
    pass(host);
    drop((copy, objects));
    free(memory);
    drop(card);
    release(views);
}

/// On the card, `RAVANA_ADDRESS_KEPT=1` has the submission of a list not
/// bound for records keep the places current too, and `0` not even that of
/// a list bound for them.
#[test]
fn the_switch_keeps_every_submission_or_none() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some((card, views)) = card_heap() else {
        return;
    };
    let Some(host) = crate::host::host() else {
        return;
    };
    let Some((memory, copy, offset)) = placed_window(host, 0x1C_8000_0000) else {
        drop(card);
        release(views);
        return;
    };
    let page = memory as u64 + PAGE;
    let length = usize::try_from(PAGE).unwrap();
    let first = pattern(length, 5);
    put(page, &first);
    MODE_TESTED.set(Mode::Every);
    let before = counted_tested();
    submit(host, HostList::fresh(host).unwrap());
    let every = (
        read_back(host, copy.shader_buffer(), offset, PAGE) == first,
        moved(before)[0],
    );
    let second = pattern(length, 6);
    put(page, &second);
    MODE_TESTED.set(Mode::Never);
    let before = counted_tested();
    submit(host, bound(host, &card));
    let never = (
        read_back(host, copy.shader_buffer(), offset, PAGE) == first,
        moved(before)[0],
    );
    MODE_TESTED.set(Mode::Records);
    drop(copy);
    free(memory);
    drop(card);
    release(views);
    assert_eq!(every, (true, 1));
    assert_eq!(never, (true, 0));
}

/// Nanoseconds a call of `work` takes, `calls` calls with `before` run
/// ahead of each and `after` behind it, both left out of the time: the
/// median of five runs.
fn timed_apart(
    calls: u32,
    mut before: impl FnMut(u32),
    mut work: impl FnMut(),
    mut after: impl FnMut(),
) -> f64 {
    let mut runs: Vec<f64> = (0..5)
        .map(|_| {
            let mut spent = std::time::Duration::ZERO;
            for call in 0..calls {
                before(call);
                let began = std::time::Instant::now();
                work();
                spent += began.elapsed();
                after();
            }
            spent.as_secs_f64() * 1e9 / f64::from(calls)
        })
        .collect();
    runs.sort_by(f64::total_cmp);
    runs[2]
}

/// A bench of what keeping the places current costs the submitting
/// thread, with `--ignored --nocapture` in release, medians of five runs:
/// a submission whose lists read no records; then, every submission
/// keeping them, a window of 64 placed pages with nothing written since,
/// with 64 bytes of one page written before each, and a buffer object
/// under an open write lock sent.
#[test]
#[ignore = "a bench: run with --ignored --nocapture, in release"]
#[expect(clippy::print_stdout, reason = "a bench tells its numbers")]
fn keeping_costs() {
    use std::hint::black_box;

    use crate::memory::address::keep;
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    let Some((card, views)) = card_heap() else {
        return;
    };
    let Some(host) = crate::host::host() else {
        return;
    };
    let (Some(memory), Some(combined)) = (watched(0x1D_8000_0000), combined(0x1E_4000_0000)) else {
        drop(card);
        release(views);
        return;
    };
    let base = memory as u64;
    for page in 0..WINDOW / PAGE {
        exact_or_ask(base + page * PAGE, PAGE);
    }
    pass(host);
    let unbound = HostList::fresh(host).unwrap();
    let idle = super::address::timed(1_000_000, || {
        black_box(keep(black_box(&[&unbound])));
    });
    MODE_TESTED.set(Mode::Every);
    let standing = |_| ravana_watch::ask::submission(&[]);
    let kept = || {
        black_box(keep(&[]));
    };
    let ended = ravana_watch::ask::end_standing;
    standing(0);
    kept();
    ended();
    let quiet = timed_apart(1000, standing, kept, ended);
    let written = timed_apart(
        1000,
        |call| {
            let page = u64::from(call) % (WINDOW / PAGE);
            put(base + page * PAGE, &[u8::try_from(call % 251).unwrap(); 64]);
            ravana_watch::ask::submission(&[]);
        },
        kept,
        ended,
    );
    let objects = Objects::on();
    let at = combined as u64;
    let length = usize::try_from(PAGE).unwrap();
    let made = object(combined);
    exact_or_ask(at, PAGE);
    pass(host);
    let lock = Lock {
        pointer: combined,
        size: length,
        mode: 2,
        buffer: Some(made),
    };
    assert!(uploaded::locked(&lock));
    let sent = timed_apart(100, standing, kept, || {
        ended();
        uploaded::send(host);
    });
    assert!(uploaded::unlocking(&lock));
    uploaded::released(combined);
    table::unregister(at, OBJECT);
    pass(host);
    MODE_TESTED.set(Mode::Records);
    println!(
        "keeping places current, a submission: lists reading no records {idle:.1} ns; a window of 64 pages, nothing written {:.1} us, 64 bytes of a page written {:.1} us; an object under an open lock sent {:.1} us",
        quiet / 1e3,
        written / 1e3,
        sent / 1e3
    );
    drop((unbound, objects));
    free(combined);
    free(memory);
    drop(card);
    release(views);
}
