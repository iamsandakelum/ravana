//! Descriptor records read by address, on the card: the address map's
//! places kept current at each submission with no readying per draw,
//! `RAVANA_ADDRESS_KEPT`. A window the map names is asked of the write log
//! and brought up at the submission of a list bound for records with no
//! step of its own, and at none of a list that is not; a buffer object
//! under an open write lock whose copy the map names goes up ahead of such
//! a submission, found open as the first such bind begins the listing; with
//! the switch at `1` every submission keeps them current, at `0` none does.
//! A window a buffer handle's view shows is kept current so too, though no
//! record asks it of the map. With `RAVANA_BUFFER_RECORDS`, in processes of
//! their own: a table's list gives an entry whose record reads by address
//! the null slot, stages no view of it and readies nothing for it, and is
//! found where it lies when only such records change; and a dispatch
//! reading a buffer in the fed heap, one of a buffer object and one in a
//! split page through their records reads what it reads through its lists.
//! With `RAVANA_IMAGE_RECORDS`, nothing readied for textures whose records
//! name handles: a list gives such an entry the null slot, stages and
//! readies nothing for it and leaves its slot to the texture pass; a
//! dispatch reads a texture through its handle, the copy the handle waits
//! for made at its submission and a processor's texture following its
//! writes with no readying; a handle let go waits for the lists live then;
//! and a handle of a placed texture whose memory is away shows its null
//! past the wait and is made again as the memory comes back.

use std::ffi::c_void;
use std::sync::atomic::Ordering;
use std::sync::{Arc, MutexGuard, OnceLock, PoisonError};

use ravana_programs::dxil::container::Kind as ProgramKind;
use ravana_programs::emit::binding::{
    DIRECTORY_SLOT, FAULTS_SLOT, HostWord, IMAGE_SLOT, LISTS_SLOT, UserWord, WordKind,
};
use ravana_programs::emit::program::Finished;
use ravana_programs::emit::translate::HostProgram;
use ravana_programs::native::{Binding, ResourceKind, RootKind};
use ravana_programs::picked::Stores;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMPUTE_PIPELINE_STATE_DESC, D3D12_SHADER_BYTECODE, ID3D12RootSignature,
};

use super::address::{card_heap, release};
use crate::descriptor::buffer_handles::{self, Buffers, Tested};
use crate::descriptor::handles::{Handle, Layout, Registry};
use crate::descriptor::heap::DescriptorHeap;
use crate::descriptor::heap_image;
use crate::descriptor::write::placed_resource;
use crate::draw::binder::{Call, Fresh, Heaps};
use crate::draw::heap_pass::forget_heap;
use crate::draw::plan::TablePlan;
use crate::draw::run::{CardHeaps, READIED_TESTED, WORDS_MADE_TESTED, bind_call};
use crate::host::Host;
use crate::list::handoff::{Run, Side};
use crate::list::host::HostList;
use crate::list::state::{DrawState, Root};
use crate::memory::address::{
    MODE_TESTED, Mode, PAGE, bind_records, counted_tested, exact, exact_or_ask, pass,
};
use crate::memory::factory::{self, Buffer, Kind};
use crate::memory::feed;
use crate::memory::finals::{self, Lock};
use crate::memory::table::{self, WINDOW};
use crate::memory::uploaded::{self, Creating};
use crate::object::Object;
use crate::pipeline::host_build::{HostPipeline, StageBinding};
use crate::pipeline::intern;
use crate::pipeline::root::{RootView, StageRoots};
use crate::pipeline::translation::Translation;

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
fn bound(host: &Host, heap: &Arc<crate::descriptor::pc::PcHeap>) -> HostList {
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
) -> Option<(usize, Arc<crate::memory::copy::Copy>, u64)> {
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

/// On the card, a window a buffer handle's view shows is kept current
/// with no readying, as one the address map names is: a window of the
/// tests' write-watched memory that no record asks of the map, shown by a
/// handle, is asked of the write log and brought up at the submission of a
/// list bound for records, the card reading the bytes written and the
/// window counted; while no handle shows it, such a submission leaves its
/// new bytes out, and once one shows it again they come in.
#[test]
fn windows_buffer_handles_show_are_kept_current() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some((card, views)) = card_heap() else {
        return;
    };
    let Some(host) = crate::host::host() else {
        drop(card);
        release(views);
        return;
    };
    let Some(memory) = watched(0x1C_0000_0000) else {
        drop(card);
        release(views);
        return;
    };
    let page = memory as u64 + PAGE;
    let copy = table::find(host, page, PAGE).unwrap();
    assert!(copy.is_window() && !copy.is_fed());
    let offset = page - copy.range().0;
    let layout = Layout {
        base: 900_000,
        handles: 8,
    };
    let registry: &'static Arc<Registry<crate::descriptor::pc::Held>> = Box::leak(Box::new(
        Arc::new(Registry::new(layout, crate::descriptor::pc::let_go)),
    ));
    let buffers = Buffers::of(registry);
    let handle = Handle {
        number: 3,
        generation: 1,
    };
    buffers.shows_tested(handle, &copy, (page, page + PAGE));
    buffer_handles::TESTED.set(Tested::With(buffers));
    let length = usize::try_from(PAGE).unwrap();
    let first = pattern(length, 3);
    put(page, &first);
    let before = counted_tested();
    submit(host, bound(host, &card));
    let held = read_back(host, copy.shader_buffer(), offset, PAGE);
    assert!(
        held == first,
        "the window a handle shows was not brought up"
    );
    let [submissions, windows, _, bytes, _, _] = moved(before);
    assert_eq!(submissions, 1);
    assert!(windows >= 1 && bytes >= PAGE, "{windows} {bytes}");
    buffer_handles::TESTED.set(Tested::Off);
    let second = pattern(length, 4);
    put(page, &second);
    submit(host, bound(host, &card));
    let held = read_back(host, copy.shader_buffer(), offset, PAGE);
    assert!(held == first, "a window no handle shows was kept");
    buffer_handles::TESTED.set(Tested::With(buffers));
    submit(host, bound(host, &card));
    let held = read_back(host, copy.shader_buffer(), offset, PAGE);
    assert!(held == second, "the window's new bytes were not brought up");
    buffer_handles::TESTED.set(Tested::Switch);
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

/// The card, the heaps' images and records read turned on for this
/// process, and the host; none without a card.
pub(super) fn begin_records() -> Option<(MutexGuard<'static, ()>, &'static Host)> {
    let turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    let host = crate::host::host()?;
    heap_image::TESTED.store(true, Ordering::Relaxed);
    crate::draw::records::TESTED.store(true, Ordering::Relaxed);
    Some((turn, host))
}

/// The bytes of the tests' fed heaps.
const FED_BYTES: usize = 1 << 20;

/// A fed heap of [`FED_BYTES`] over a reservation of the graphics heap's
/// flags from `lowest` up, `before` writing into it first, its card buffer
/// made with them: its first byte.
pub(super) fn fed_heap(host: &Host, lowest: usize, before: impl FnOnce(u64)) -> Option<u64> {
    let placement = ravana_sys::vm::Placement {
        lowest,
        highest: (1 << 37) - 1,
        alignment: 64 << 10,
        top_down: false,
    };
    let memory = ravana_sys::vm::allocate(None, FED_BYTES, 0x3000, 0x04, placement).ok()?;
    let base = u64::try_from(memory).ok()?;
    before(base);
    ravana_watch::notices::reserved(memory, FED_BYTES, (feed::HEAP_FLAGS, 0x04));
    feed::TESTED.store(true, Ordering::Relaxed);
    feed::hooked();
    table::find(host, base + 0x1000, 0x100)?;
    Some(base)
}

/// Writes into `heap`'s slot `slot` a placed raw shader view of `bytes`
/// bytes at title `address`, through the device.
pub(super) fn placed_raw(heap: &DescriptorHeap, slot: u32, address: u64, bytes: u32) {
    let mut resource = [0_u32; 14];
    resource[0] = 1;
    resource[4] = bytes;
    let mut view = [0_u32; 16];
    view[..10].copy_from_slice(&[39, 1, 0x1688, 0, 0, 0, bytes / 4, 0, 1, 0]);
    view[10] = u32::try_from(address & 0xFFFF_FFFF).unwrap();
    view[11] = u32::try_from(address >> 32).unwrap();
    let handle = heap.handle(slot).unwrap();
    unsafe {
        placed_resource(
            std::ptr::null_mut(),
            &raw const resource,
            &raw const view,
            handle,
        );
    }
}

/// Whether `heap`'s slot `slot` holds a record read by address.
pub(super) fn read_by_address(heap: &DescriptorHeap, slot: u32) -> bool {
    unsafe { crate::draw::records::by_address(heap.handle(slot).unwrap()) }
}

/// The record key of `heap`'s slot `slot`.
fn key_at(heap: &DescriptorHeap, slot: u32) -> u64 {
    let handle = heap.handle(slot).unwrap();
    unsafe { crate::descriptor::record::read(handle, crate::descriptor::record::VIEW_TAG) }
        .map_or(0, |(i, g)| u64::from(g) << 32 | u64::from(i))
}

/// The plan of a table of `count` shader views from root slot `slot`, read
/// through its list, the buffers of `records` read through their records.
fn plan_reading(slot: u8, count: u32, records: &[u32]) -> TablePlan {
    let bindings: Vec<Binding> = (0..count)
        .map(|number| Binding {
            kind: ResourceKind::Srv,
            root: RootKind::Table,
            table_offset: 8 * number,
            lower_bound: 0,
            stride: 32,
            descriptor_dwords: 4,
            user_data: 0,
            slot,
        })
        .collect();
    let listed: Vec<(u8, u32)> = (0..count).map(|number| (slot, number)).collect();
    let read: Vec<(u8, u32)> = records.iter().map(|&number| (slot, number)).collect();
    TablePlan::of(&bindings, &[])
        .lists_read(Some(&listed))
        .records(&read)
}

/// The child test of a list's record entries, in a process of its own.
const SKIPS_CHILD: &str = "tests::records::skips_child";

/// In a process of its own: a table's record entries skip its list,
/// [`skips_child`].
#[test]
fn record_entries_skip_lists() {
    crate::tests::in_own_process(SKIPS_CHILD);
}

/// What one bind of a table through its list left: its words, the words
/// its list made and the entries it readied.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Listed {
    /// The words.
    words: Vec<u32>,
    /// The words its list made.
    made: u64,
    /// The entries it readied.
    readied: u64,
}

/// Binds `table` through its list on `card`: what the bind left.
fn listed(card: &mut CardHeaps<'_>, table: &Fresh<'_>) -> Listed {
    card.list.listed.begin_bind();
    WORDS_MADE_TESTED.set(0);
    READIED_TESTED.set(0);
    let words = card.list(table).unwrap().to_vec();
    Listed {
        words,
        made: WORDS_MADE_TESTED.get(),
        readied: READIED_TESTED.get(),
    }
}

/// The body of [`record_entries_skip_lists`], on a title heap as large as
/// the card's view heap, its table past the mirrored slots: a buffer in the
/// fed heap whose program reads it through its record, a buffer of the fed
/// heap read through its view, and a record entry whose range is not exact.
/// Two binds first make the copies the views read and the staged views over
/// them, so the binds after stand on the same moves. With records read, the first entry's word is the null
/// slot, no staged view is made of its record and it is not readied; the
/// others are staged and readied as before. Its record written anew over
/// other bytes of the fed heap, the list is found where it lies, no word
/// made. With records not read, every entry has its staged view and is
/// readied, and the same record written anew makes the list again.
#[test]
fn skips_child() {
    if !crate::tests::own_process(SKIPS_CHILD) {
        return;
    }
    let Some((_turn, host)) = begin_records() else {
        return;
    };
    let _calm = crate::descriptor::aside::hold_off();
    let Some(fed) = fed_heap(host, 0x1E_8000_0000, |_| {}) else {
        return;
    };
    pass(host);
    assert!(crate::memory::address::fed().is_some());
    let Some(away) = watched(0x1F_0000_0000) else {
        return;
    };
    let away = away as u64;
    let Some((views, pc)) = super::table_lists::large_heap(host) else {
        return;
    };
    let state = unsafe { Object::<DescriptorHeap>::state(views) };
    let past = pc.sizing().mirrored + 10;
    placed_raw(state, past, fed + 0x100, 64);
    placed_raw(state, past + 1, fed + 0x200, 64);
    placed_raw(state, past + 2, away + 0x100, 64);
    assert!(read_by_address(state, past) && read_by_address(state, past + 1));
    assert!(!read_by_address(state, past + 2));
    let plan = plan_reading(1, 3, &[0, 2]).slots.swap_remove(0);
    let table = Fresh {
        handle: state.handle(past).unwrap() as u64,
        count: 3,
        plan: &plan,
        selected: &[],
        stores: false,
    };
    super::table_lists::readying(true);
    crate::draw::lists::TESTED.set((true, false));
    let region = pc.staged().unwrap();
    let null = host.views().null_slot();
    let title = [views.expose_provenance(), 0];
    for _ in 0..2 {
        let mut warming = HostList::fresh(host).unwrap();
        let mut card = CardHeaps {
            host,
            list: &mut warming,
            title,
        };
        let _ = listed(&mut card, &table);
        assert!(warming.reset().is_ok());
    }
    let _ = crate::draw::records::take_counts();
    let mut on = HostList::fresh(host).unwrap();
    let mut card = CardHeaps {
        host,
        list: &mut on,
        title,
    };
    let first = listed(&mut card, &table);
    let unstaged = region.shown(key_at(state, past)).is_none();
    placed_raw(state, past, fed + 0x300, 64);
    assert!(read_by_address(state, past));
    let again = listed(&mut card, &table);
    crate::draw::records::TESTED.store(false, Ordering::Relaxed);
    let mut off = HostList::fresh(host).unwrap();
    let mut card = CardHeaps {
        host,
        list: &mut off,
        title,
    };
    let viewed = listed(&mut card, &table);
    let staged = region.shown(key_at(state, past)).is_some();
    placed_raw(state, past, fed + 0x400, 64);
    let remade = listed(&mut card, &table);
    let counted = crate::draw::records::take_counts();
    let held = [first.words[1], first.words[2], viewed.words[0]].map(|word| region.holds(word));
    super::table_lists::readying(false);
    crate::draw::lists::TESTED.set((false, false));
    assert!(on.reset().is_ok() && off.reset().is_ok());
    drop((on, off, pc));
    release(views);
    assert_eq!(first.words[0], null);
    assert_eq!(held, [true; 3]);
    assert!(unstaged, "a record read by address was staged");
    assert_eq!((first.made, first.readied), (3, 2));
    assert_eq!(again.words, first.words);
    assert_eq!(again.made, 0);
    assert!(again.readied <= 2, "{}", again.readied);
    assert!(staged, "a record read through its view was not staged");
    assert_eq!(viewed.words[1..], first.words[1..]);
    assert_eq!((viewed.made, viewed.readied), (3, 3));
    assert_eq!(remade.made, 3);
    assert_eq!(counted, [0, 0, 2, 2, 0]);
}

/// The child test of a dispatch reading through records, in a process of
/// its own.
const DRAW_CHILD: &str = "tests::records::draw_child";

/// In a process of its own: a dispatch reads through records what it reads
/// through its lists, [`draw_child`].
#[test]
fn a_dispatch_reads_through_records_as_through_lists() {
    crate::tests::in_own_process(DRAW_CHILD);
}

/// A program reading three buffers of a table as a program translated to
/// read them through their records does, Ravana's own views in the table
/// its pipeline takes them in first: each entry's kind word and
/// descriptor from the image at its table's byte, a buffer read by address
/// through the fed heap's value or the directory, a split page by its
/// sub-page's entry, and any other through its list word; sixteen dwords of
/// each written in order to `u0`. Its words: the table's byte in the image,
/// the copies' base, the fed heap's start and bytes, the image's slots and
/// the table's list; the split values from `SPLIT_FIRST`.
const READER: &str = r#"
#define ROOT "RootFlags(CBV_SRV_UAV_HEAP_DIRECTLY_INDEXED), DescriptorTable(SRV(t246, space=1), SRV(t254, space=1), UAV(u253, space=1), SRV(t255, space=1), SRV(t252, space=1)), RootConstants(num32BitConstants=8, b0), SRV(t247, space=1), UAV(u0)"
struct Words { uint table_records; uint copies_base; uint fed_start; uint fed_length; uint image_slots; uint table_list; uint unused0; uint unused1; };
ConstantBuffer<Words> words : register(b0);
ByteAddressBuffer image : register(t246, space1);
ByteAddressBuffer directory : register(t254, space1);
RWByteAddressBuffer faults : register(u253, space1);
ByteAddressBuffer lists : register(t247, space1);
RWByteAddressBuffer output : register(u0);

uint by_address(uint4 v, uint offset) {
    uint low = v.x;
    uint high = v.y & 0xFFFF;
    if (offset + 4 > v.z) { return 0; }
    uint fed_low = words.fed_start << 8;
    uint fed_high = words.fed_start >> 24;
    uint byte = low - fed_low;
    uint borrow = low < fed_low ? 1u : 0u;
    uint value;
    uint place;
    if ((high - fed_high - borrow) == 0 && byte < words.fed_length) {
        value = 1;
        place = byte;
    } else {
        uint page = (low >> 16) | ((high & 0xFF) << 16);
        uint2 entry = directory.Load2(page * 8);
        value = entry.x & 0x7FFFFFFF;
        uint start = entry.y;
        if (value >= SPLIT_FIRST) {
            uint slot = 2097152u * 8 + (value - SPLIT_FIRST) * 2176;
            uint sub = (low & 0xFFFF) >> 4;
            uint nibbles = directory.Load(slot + 128 + (sub >> 3) * 4);
            uint named = (nibbles >> ((sub & 7) * 4)) & 0xF;
            uint2 piece = directory.Load2(slot + named * 8);
            value = piece.x & 0x7FFFFFFF;
            start = piece.y;
        }
        if (value == 0) {
            faults.Store(((page % 4095) + 1) * 4, page);
            return 0;
        }
        place = start + (low & 0xFFFF);
    }
    RWByteAddressBuffer copy = ResourceDescriptorHeap[NonUniformResourceIndex(words.copies_base + value)];
    return copy.Load(place + offset);
}

uint read_entry(uint entry, uint offset) {
    uint at = words.table_records + entry * 32;
    bool held = (at >> 5) < words.image_slots;
    uint start = held ? at : 0;
    uint kind = held ? image.Load(start + 12) : 0;
    uint4 v = image.Load4(start + 16);
    if (kind == 0x52100000) {
        return by_address(v, offset);
    }
    uint word = lists.Load(((words.table_list + entry * 32) >> 5) * 4);
    ByteAddressBuffer view = ResourceDescriptorHeap[NonUniformResourceIndex(word)];
    return view.Load(offset);
}

[RootSignature(ROOT)]
[numthreads(64, 1, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    uint entry = id.x / 16;
    if (entry < 3) {
        output.Store(id.x * 4, read_entry(entry, (id.x % 16) * 4));
    }
}
"#;

/// The reader's pipeline on `host` and its compiled program, its table at
/// root slot 0 read through its list, every buffer of it through its
/// record; none without the PC's shader compiler.
fn reader(host: &Host) -> Option<HostPipeline> {
    let split = crate::memory::address::split_first();
    let source = READER.replace("SPLIT_FIRST", &format!("{split}u"));
    let code = crate::pipeline::host_build::card_tests::compiled(&source, "cs_6_6")?;
    let device = host.device();
    let root: ID3D12RootSignature = unsafe { device.CreateRootSignature(0, &code) }.unwrap();
    let description = D3D12_COMPUTE_PIPELINE_STATE_DESC {
        pRootSignature: std::mem::ManuallyDrop::new(Some(root.clone())),
        CS: D3D12_SHADER_BYTECODE {
            pShaderBytecode: code.as_ptr().cast(),
            BytecodeLength: code.len(),
        },
        ..Default::default()
    };
    let pipeline = unsafe { device.CreateComputePipelineState(&raw const description) }.unwrap();
    Some(HostPipeline {
        compute: true,
        mesh: false,
        pipeline,
        root,
        stages: vec![reader_stage()],
        vertex_slots: 0,
        inputs: Vec::new(),
        rectangles: false,
        composite: false,
        movie: false,
        name: "records reader".to_owned(),
        key: "records reader".to_owned(),
        summary: String::new(),
        folded: OnceLock::new(),
        runs: Default::default(),
    })
}

/// The reader's stage as its translation would bind it: the table of
/// Ravana's own views at parameter 0, its words at 1, the lists as root
/// view 2, its table's three entries read through their records and their
/// list words.
fn reader_stage() -> StageBinding {
    let host_word = |index: u32, slot: u32, kind: HostWord| UserWord {
        index,
        slot,
        kind: WordKind::Host(kind),
        dword: 0,
    };
    let user_words = vec![
        host_word(0, 0, HostWord::TableRecords),
        host_word(1, 0, HostWord::CopiesBase),
        host_word(2, 0, HostWord::FedStart),
        host_word(3, 0, HostWord::FedLength),
        host_word(4, 0, HostWord::ImageSlots),
        host_word(5, 0, HostWord::TableList),
    ];
    let entries = [(0, 0), (0, 1), (0, 2)];
    let program = HostProgram {
        kind: ProgramKind::Compute,
        finished: Finished {
            container: Vec::new(),
            user_dwords: 8,
            samplers: 0,
            comparisons: 0,
            root_cbvs: Vec::new(),
            root_srvs: vec![IMAGE_SLOT, DIRECTORY_SLOT, LISTS_SLOT],
            root_uavs: vec![FAULTS_SLOT],
            structures: Vec::new(),
            copies: Vec::new(),
            wave_size: None,
            inexact: Vec::new(),
            ordered: Vec::new(),
        },
        user_words,
        sampler_words: Vec::new(),
        static_samplers: Vec::new(),
        views: Vec::new(),
        structures: Vec::new(),
        lift: None,
        listed: Vec::new(),
        list_reads: Some(entries.to_vec()),
        record_reads: entries.to_vec(),
        image_reads: Vec::new(),
        effects: None,
    };
    let plan = plan_reading(0, 3, &[0, 1, 2]);
    let resources = plan.slots[0]
        .entries
        .iter()
        .map(|entry| Binding {
            kind: entry.kind,
            root: RootKind::Table,
            table_offset: entry.offset,
            lower_bound: 0,
            stride: 32,
            descriptor_dwords: 4,
            user_data: 0,
            slot: 0,
        })
        .collect();
    let view = |slot: u32, parameter: u32| RootView {
        slot,
        parameter,
        tabled: false,
    };
    StageBinding {
        shader: intern("compute", &[0xC9; 32]),
        plan,
        translation: Arc::new(Translation::held_whole(
            program,
            Stores::default(),
            [64, 1, 1],
            resources,
        )),
        roots: StageRoots {
            user: Some((1, 8)),
            cbvs: Vec::new(),
            srvs: vec![view(LISTS_SLOT, 2)],
            uavs: Vec::new(),
            structures: Vec::new(),
            copies: Vec::new(),
            ordered: None,
            table_cbvs: Vec::new(),
            own: Some(0),
        },
    }
}

/// The 48 dwords the reader writes for its table from title slot 0 of the
/// view heap `views`, dispatched once on a list of `host` whose submission
/// runs, its words and the null slot's place among them: the words its
/// list gave the table.
fn dispatched(host: &Host, made: &HostPipeline, views: *mut c_void) -> (Vec<u32>, Vec<u32>) {
    let heap = unsafe { Object::<DescriptorHeap>::state(views) };
    let output = factory::make(host, Kind::Unordered, 256).unwrap();
    let mut list = HostList::fresh(host).unwrap();
    let state = DrawState {
        compute: vec![Root::Table(heap.handle(0).unwrap() as u64)],
        ..DrawState::default()
    };
    let bound = bind_call(
        host,
        &mut list,
        (&state, [views.expose_provenance(), 0]),
        made,
        (Call::Dispatch, false, 0, 0, crate::draw::quad_mask::WHOLE),
    );
    assert!(bound, "the reader was not bound");
    let words = list.listed.taken(0).unwrap().to_vec();
    unsafe { list.list().SetComputeRootUnorderedAccessView(3, output.gpu) };
    unsafe { list.list().Dispatch(1, 1, 1) };
    submit(host, list);
    let bytes = read_back(host, &output, 0, 48 * 4);
    let read = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|word| u32::from_le_bytes(*word))
        .collect();
    (read, words)
}

/// The dword the tests write at dword `index` of entry `entry`'s buffer.
fn dword_of(entry: u32, index: u32) -> u32 {
    0x1000_0000 * (entry + 1) + index * 0x0101 + 7
}

/// Writes entry `entry`'s sixteen dwords at title `at`.
fn put_entry(at: u64, entry: u32) {
    let bytes: Vec<u8> = (0..16)
        .flat_map(|index| dword_of(entry, index).to_le_bytes())
        .collect();
    put(at, &bytes);
}

/// The buffer object over the first page of the draw test's memory.
const WHOLE_OBJECT: usize = 0x5150_0030;

/// The buffer object over the first half of its second page.
const LOW_OBJECT: usize = 0x5150_0031;

/// The buffer object over the second half of its second page.
const HIGH_OBJECT: usize = 0x5150_0032;

/// The body of [`a_dispatch_reads_through_records_as_through_lists`]: a
/// view heap of its own with an image, its table of three placed raw views
/// of 64 bytes: in the fed heap, in a buffer object over a page of its own,
/// and in the second of two buffer objects splitting a page. Written first
/// before the address map is made, then again once the helper placed their
/// ranges, all three read by address. A dispatch of a program reading them
/// through their records, its list giving each the null slot, reads what
/// the tests wrote there; with records not read, its list names their
/// views, and it reads the same.
#[test]
fn draw_child() {
    if !crate::tests::own_process(DRAW_CHILD) {
        return;
    }
    let Some((_turn, host)) = begin_records() else {
        return;
    };
    let Some(made) = reader(host) else {
        return;
    };
    let Some(fed) = fed_heap(host, 0x1E_8000_0000, |base| put_entry(base + 0x2000, 0)) else {
        return;
    };
    let placement = ravana_sys::vm::Placement {
        lowest: 0x1F_0000_0000,
        highest: (1 << 37) - 1,
        alignment: 64 << 10,
        top_down: false,
    };
    let bytes = usize::try_from(2 * PAGE).unwrap();
    let Ok(memory) = ravana_sys::vm::allocate(None, bytes, 0x20_3000, 0x04, placement) else {
        return;
    };
    let base = memory as u64;
    let objects = [
        (base, PAGE, WHOLE_OBJECT),
        (base + PAGE, PAGE / 2, LOW_OBJECT),
        (base + PAGE + PAGE / 2, PAGE / 2, HIGH_OBJECT),
    ];
    for &(start, length, object) in &objects {
        table::register(start, length, object);
    }
    let Some((card, views)) = card_heap() else {
        return;
    };
    let heap = unsafe { Object::<DescriptorHeap>::state(views) };
    let places = [fed + 0x2000, base + 0x100, base + PAGE + PAGE / 2 + 0x40];
    for (slot, &at) in (0..).zip(&places) {
        placed_raw(heap, slot, at, 64);
    }
    pass(host);
    for (slot, &at) in (0..).zip(&places) {
        placed_raw(heap, slot, at, 64);
    }
    let by_address: Vec<bool> = (0..3).map(|slot| read_by_address(heap, slot)).collect();
    put_entry(places[1], 1);
    put_entry(places[2], 2);
    let (through_records, records_words) = dispatched(host, &made, views);
    crate::draw::records::TESTED.store(false, Ordering::Relaxed);
    let (through_lists, list_words) = dispatched(host, &made, views);
    let expected: Vec<u32> = (0..3)
        .flat_map(|entry| (0..16).map(move |index| dword_of(entry, index)))
        .collect();
    let null = host.views().null_slot();
    drop(card);
    release(views);
    for &(start, _, object) in &objects {
        table::unregister(start, object);
    }
    pass(host);
    free(memory);
    assert_eq!(by_address, [true; 3]);
    assert_eq!(records_words, [null; 3]);
    assert!(
        list_words.iter().all(|&word| word != null),
        "{list_words:?}"
    );
    assert_eq!(through_records, expected, "read through records");
    assert_eq!(through_lists, expected, "read through lists");
}

/// The card, the heaps' images and textures read through their records
/// turned on for this process, nothing readied for those whose records name
/// handles where `unreadied`, and the host; none without a card.
fn begin_images(unreadied: bool) -> Option<(MutexGuard<'static, ()>, &'static Host)> {
    let begun = begin_records()?;
    crate::draw::images::TESTED[0].store(true, Ordering::Relaxed);
    crate::draw::images::TESTED[1].store(unreadied, Ordering::Relaxed);
    Some(begun)
}

/// Binds `table` through its list on `list` of `host`, the title heaps
/// `title` bound: what the bind left.
fn listed_on(
    host: &'static Host,
    (list, title): (&mut HostList, [usize; 2]),
    table: &Fresh<'_>,
) -> Listed {
    let mut card = CardHeaps { host, list, title };
    listed(&mut card, table)
}

/// The plan of a table of `count` texture views of eight dwords from root
/// slot `slot`, read through its list, the textures of `images` read
/// through their records.
fn plan_of_textures(slot: u8, count: u32, images: &[u32]) -> TablePlan {
    let bindings: Vec<Binding> = (0..count)
        .map(|number| Binding {
            kind: ResourceKind::Srv,
            root: RootKind::Table,
            table_offset: 8 * number,
            lower_bound: 0,
            stride: 32,
            descriptor_dwords: 8,
            user_data: 0,
            slot,
        })
        .collect();
    let listed: Vec<(u8, u32)> = (0..count).map(|number| (slot, number)).collect();
    let read: Vec<(u8, u32)> = images.iter().map(|&number| (slot, number)).collect();
    TablePlan::of(&bindings, &[])
        .lists_read(Some(&listed))
        .images(&read)
}

/// The child test of a list's texture entries read through their records,
/// in a process of its own.
const IMAGES_SKIP_CHILD: &str = "tests::records::images_skip_child";

/// In a process of its own: a table's texture entries whose records name
/// handles skip its list, [`images_skip_child`].
#[test]
fn image_entries_skip_lists() {
    crate::tests::in_own_process(IMAGES_SKIP_CHILD);
}

/// The body of [`image_entries_skip_lists`], on a title heap as large as
/// the card's view heap, its table past the mirrored slots, with a region
/// of handles of its own: a texture whose program reads it through its
/// record, its slot naming a handle; a texture read through its view; and a
/// constant view's slot its program reads as a texture through its record,
/// which names no handle. With nothing readied for textures read so, the
/// first entry's word is the null slot, no staged view is made of its
/// record, it is not readied and its slot is not noted as read by the
/// table; the others are staged and readied as before. Its slot written
/// anew with another texture, the list is found where it lies, no word
/// made. With textures readied as before, every entry has its staged view
/// and is readied.
#[test]
fn images_skip_child() {
    if !crate::tests::own_process(IMAGES_SKIP_CHILD) {
        return;
    }
    let Some((_turn, host)) = begin_images(true) else {
        return;
    };
    let _calm = crate::descriptor::aside::hold_off();
    let Some((views, pc)) = super::table_lists::large_heap(host) else {
        return;
    };
    let Some(named) = super::image_handles::Named::on(host, &pc, 64) else {
        drop(pc);
        release(views);
        return;
    };
    let state = unsafe { Object::<DescriptorHeap>::state(views) };
    let past = pc.sizing().mirrored + 10;
    let slot = |at: u32| state.handle(at).unwrap();
    let textures: Vec<(Vec<u8>, *mut c_void)> =
        (1..=3).map(super::image_handles::copied_texture).collect();
    super::image_handles::write_texture(textures[0].1, slot(past));
    super::image_handles::write_texture(textures[1].1, slot(past + 1));
    super::image_handles::write_constant(slot(past + 2));
    assert!(super::image_handles::named_in(&super::image_handles::words(slot(past))).is_some());
    let plan = plan_of_textures(1, 3, &[0, 2]).slots.swap_remove(0);
    let table = Fresh {
        handle: slot(past) as u64,
        count: 3,
        plan: &plan,
        selected: &[],
        stores: false,
    };
    super::table_lists::readying(true);
    crate::draw::lists::TESTED.set((true, false));
    let region = pc.staged().unwrap();
    let null = host.views().null_slot();
    let title = [views.expose_provenance(), 0];
    for _ in 0..2 {
        let mut warming = HostList::fresh(host).unwrap();
        let _ = listed_on(host, (&mut warming, title), &table);
        assert!(warming.reset().is_ok());
    }
    let _ = crate::draw::images::take_counts();
    let mut on = HostList::fresh(host).unwrap();
    let mut card = CardHeaps {
        host,
        list: &mut on,
        title,
    };
    crate::draw::heap_pass::SLOTS_NOTED_TESTED.set(Some(Vec::new()));
    let first = listed(&mut card, &table);
    let noted = crate::draw::heap_pass::SLOTS_NOTED_TESTED
        .take()
        .unwrap_or_default();
    let unstaged = region.shown(key_at(state, past)).is_none();
    super::image_handles::write_texture(textures[2].1, slot(past));
    let again = listed(&mut card, &table);
    crate::draw::images::TESTED[1].store(false, Ordering::Relaxed);
    let mut off = HostList::fresh(host).unwrap();
    let viewed = listed_on(host, (&mut off, title), &table);
    let staged = region.shown(key_at(state, past)).is_some();
    let counted = crate::draw::images::take_counts();
    super::table_lists::readying(false);
    crate::draw::lists::TESTED.set((false, false));
    assert!(on.reset().is_ok() && off.reset().is_ok());
    drop((on, off, named));
    drop(pc);
    release(views);
    for (memory, texture) in textures {
        assert_eq!(super::copy_slots::release(texture), 0);
        drop(memory);
    }
    let read_noted: Vec<u32> = noted
        .iter()
        .filter(|&&(_, read, _)| read)
        .flat_map(|(slots, _, _)| slots.iter().copied())
        .collect();
    assert_eq!(first.words[0], null);
    assert!(
        first.words[1] != null && first.words[2] != null,
        "{first:?}"
    );
    assert!(unstaged, "a texture read through its handle was staged");
    assert_eq!((first.made, first.readied), (3, 2));
    assert!(!read_noted.contains(&past), "{read_noted:?}");
    assert!(read_noted.contains(&(past + 1)), "{read_noted:?}");
    assert_eq!(again.words, first.words);
    assert_eq!(again.made, 0);
    assert!(again.readied <= 2, "{}", again.readied);
    assert!(staged, "a texture readied as before was not staged");
    assert_ne!(viewed.words[0], null);
    assert_eq!((viewed.made, viewed.readied), (3, 3));
    assert_eq!(counted[1], 2, "{counted:?}");
    assert_eq!(counted[2], 2, "{counted:?}");
}

/// The texture view a program reading textures through their records
/// takes for each of the two entries of its table, as a program translated
/// so takes it, Ravana's own views in the table its pipeline takes them in
/// first: the view of the handle the record names, below the region's
/// `HANDLES` from `HANDLE_BASE`; the null of a 2D texture of floats past them
/// for a record of another kind; the entry's list word for a record naming
/// none or no kind word at all. 32 texels of the first row of each, as
/// eight-bit RGBA, written in order to `u0`. Its words: the table's byte in
/// the image, the image's slots and the table's list.
const TEXTURES: &str = r#"
#define ROOT "RootFlags(CBV_SRV_UAV_HEAP_DIRECTLY_INDEXED), DescriptorTable(SRV(t246, space=1), SRV(t254, space=1), UAV(u253, space=1), SRV(t255, space=1), SRV(t252, space=1)), RootConstants(num32BitConstants=4, b0), SRV(t247, space=1), UAV(u0)"
struct Words { uint table_records; uint image_slots; uint table_list; uint unused; };
ConstantBuffer<Words> words : register(b0);
ByteAddressBuffer image : register(t246, space1);
ByteAddressBuffer lists : register(t247, space1);
RWByteAddressBuffer output : register(u0);

uint view_of(uint entry) {
    uint at = words.table_records + entry * 32;
    bool held = (at >> 5) < words.image_slots;
    uint kind = held ? image.Load(at + 12) : 0;
    uint number = kind - 0x52300000u;
    if (number < HANDLES) {
        return HANDLE_BASE + number;
    }
    if (kind == 0x52000000u || (kind >> 24) != 0x52u) {
        return lists.Load(((words.table_list + entry * 32) >> 5) * 4);
    }
    return HANDLE_BASE + HANDLES + 6;
}

[RootSignature(ROOT)]
[numthreads(64, 1, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    uint entry = id.x / 32;
    Texture2D<float4> texture = ResourceDescriptorHeap[NonUniformResourceIndex(view_of(entry))];
    float4 value = texture.Load(int3(id.x % 32, 0, 0));
    uint4 bytes = uint4(round(saturate(value) * 255.0));
    output.Store(id.x * 4, bytes.x | bytes.y << 8 | bytes.z << 16 | bytes.w << 24);
}
"#;

/// The texture reader's pipeline on `host` for a region of `handles`
/// handles from `base`, its table at root slot 0 read through its list,
/// both textures through their records; none without the PC's shader
/// compiler.
fn textures_reader(host: &Host, (base, handles): (u32, u32)) -> Option<HostPipeline> {
    let source = TEXTURES
        .replace("HANDLE_BASE", &format!("{base}u"))
        .replace("HANDLES", &format!("{handles}u"));
    let code = crate::pipeline::host_build::card_tests::compiled(&source, "cs_6_6")?;
    let device = host.device();
    let root: ID3D12RootSignature = unsafe { device.CreateRootSignature(0, &code) }.unwrap();
    let description = D3D12_COMPUTE_PIPELINE_STATE_DESC {
        pRootSignature: std::mem::ManuallyDrop::new(Some(root.clone())),
        CS: D3D12_SHADER_BYTECODE {
            pShaderBytecode: code.as_ptr().cast(),
            BytecodeLength: code.len(),
        },
        ..Default::default()
    };
    let pipeline = unsafe { device.CreateComputePipelineState(&raw const description) }.unwrap();
    Some(HostPipeline {
        compute: true,
        mesh: false,
        pipeline,
        root,
        stages: vec![textures_stage()],
        vertex_slots: 0,
        inputs: Vec::new(),
        rectangles: false,
        composite: false,
        movie: false,
        name: "textures reader".to_owned(),
        key: "textures reader".to_owned(),
        summary: String::new(),
        folded: OnceLock::new(),
        runs: Default::default(),
    })
}

/// The texture reader's stage as its translation would bind it: the table
/// of Ravana's own views at parameter 0, its words at 1, the lists as root
/// view 2, its table's two entries read through their records and their
/// list words.
fn textures_stage() -> StageBinding {
    let host_word = |index: u32, kind: HostWord| UserWord {
        index,
        slot: 0,
        kind: WordKind::Host(kind),
        dword: 0,
    };
    let user_words = vec![
        host_word(0, HostWord::TableRecords),
        host_word(1, HostWord::ImageSlots),
        host_word(2, HostWord::TableList),
    ];
    let program = HostProgram {
        kind: ProgramKind::Compute,
        finished: Finished {
            container: Vec::new(),
            user_dwords: 4,
            samplers: 0,
            comparisons: 0,
            root_cbvs: Vec::new(),
            root_srvs: vec![IMAGE_SLOT, LISTS_SLOT],
            root_uavs: Vec::new(),
            structures: Vec::new(),
            copies: Vec::new(),
            wave_size: None,
            inexact: Vec::new(),
            ordered: Vec::new(),
        },
        user_words,
        sampler_words: Vec::new(),
        static_samplers: Vec::new(),
        views: Vec::new(),
        structures: Vec::new(),
        lift: None,
        listed: Vec::new(),
        list_reads: Some(vec![(0, 0), (0, 1)]),
        record_reads: Vec::new(),
        image_reads: vec![(0, 0), (0, 1)],
        effects: None,
    };
    let plan = plan_of_textures(0, 2, &[0, 1]);
    let resources = plan.slots[0]
        .entries
        .iter()
        .map(|entry| Binding {
            kind: entry.kind,
            root: RootKind::Table,
            table_offset: entry.offset,
            lower_bound: 0,
            stride: 32,
            descriptor_dwords: 8,
            user_data: 0,
            slot: 0,
        })
        .collect();
    let view = |slot: u32, parameter: u32| RootView {
        slot,
        parameter,
        tabled: false,
    };
    StageBinding {
        shader: intern("compute", &[0xCA; 32]),
        plan,
        translation: Arc::new(Translation::held_whole(
            program,
            Stores::default(),
            [64, 1, 1],
            resources,
        )),
        roots: StageRoots {
            user: Some((1, 4)),
            cbvs: Vec::new(),
            srvs: vec![view(LISTS_SLOT, 2)],
            uavs: Vec::new(),
            structures: Vec::new(),
            copies: Vec::new(),
            ordered: None,
            table_cbvs: Vec::new(),
            own: Some(0),
        },
    }
}

/// What the texture reader read for its table from title slot 0 of the
/// view heap `views`, dispatched once on a list of `host` whose submission
/// runs: the 64 texels as eight-bit RGBA, the words its list gave the table,
/// and whether the bind made the list live among the lists reading
/// handles.
fn textures_dispatched(
    host: &Host,
    made: &HostPipeline,
    views: *mut c_void,
) -> (Vec<u32>, Vec<u32>, bool) {
    let heap = unsafe { Object::<DescriptorHeap>::state(views) };
    let output = factory::make(host, Kind::Unordered, 256).unwrap();
    let mut list = HostList::fresh(host).unwrap();
    let state = DrawState {
        compute: vec![Root::Table(heap.handle(0).unwrap() as u64)],
        ..DrawState::default()
    };
    let bound = bind_call(
        host,
        &mut list,
        (&state, [views.expose_provenance(), 0]),
        made,
        (Call::Dispatch, false, 0, 0, crate::draw::quad_mask::WHOLE),
    );
    assert!(bound, "the texture reader was not bound");
    let words = list.listed.taken(0).unwrap().to_vec();
    let reading = list.handles.is_live();
    unsafe { list.list().SetComputeRootUnorderedAccessView(3, output.gpu) };
    unsafe { list.list().Dispatch(1, 1, 1) };
    submit(host, list);
    let bytes = read_back(host, &output, 0, 64 * 4);
    let read = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|word| u32::from_le_bytes(*word))
        .collect();
    (read, words, reading)
}

/// The 32 texels of the first row of the test texture of pattern `seed`, as
/// eight-bit RGBA words.
fn first_row(seed: u8) -> Vec<u32> {
    super::copy_slots::pattern(seed)[..32 * 4]
        .as_chunks::<4>()
        .0
        .iter()
        .map(|texel| u32::from_le_bytes(*texel))
        .collect()
}

/// A title texture of the copy tests' size holding pattern `seed`, in
/// write-combined memory of its own from `lowest` up, as the game's
/// processor fills it: the memory and the texture.
fn combined_texture(lowest: usize, seed: u8) -> Option<(usize, *mut c_void)> {
    let (description, image) = super::copy_slots::title_image(&super::copy_slots::pattern(seed));
    let bytes = image.len().next_multiple_of(64 << 10);
    let placement = ravana_sys::vm::Placement {
        lowest,
        highest: (1 << 37) - 1,
        alignment: 64 << 10,
        top_down: false,
    };
    let memory = ravana_sys::vm::allocate(None, bytes, 0x3000, 0x04, placement).ok()?;
    ravana_watch::notices::reserved(memory, bytes, (0x283, 0x2404));
    put(memory as u64, &image);
    Some((
        memory,
        super::copy_slots::title_texture_at(memory, &description),
    ))
}

/// The child test of a dispatch reading textures through their handles, in
/// a process of its own.
const TEXTURES_CHILD: &str = "tests::records::textures_child";

/// In a process of its own: a dispatch reads textures through their
/// handles, a processor's texture following its writes with no readying,
/// [`textures_child`].
#[test]
fn a_dispatch_reads_textures_through_their_handles() {
    crate::tests::in_own_process(TEXTURES_CHILD);
}

/// The body of [`a_dispatch_reads_textures_through_their_handles`]: a view
/// heap of its own with an image and a region of handles of its own, its
/// table of a texture the processor fills in write-combined memory, with no
/// copy yet, and a constant view. A dispatch of a program reading both
/// through their records binds the image, its list live among the lists
/// reading handles, the texture's entry given the null slot: its submission
/// makes the copy the handle waits for and asks its upload, and the program
/// reads the texture through its handle and the null for the constant
/// view's record. The processor writes the texture anew, and a dispatch
/// with no readying reads the new texels, the submission asking the upload
/// of the processor's texture its handle shows. With textures readied as
/// before, the texture's entry has its word and reads the same.
#[test]
fn textures_child() {
    if !crate::tests::own_process(TEXTURES_CHILD) {
        return;
    }
    let Some((_turn, host)) = begin_images(true) else {
        return;
    };
    let Some((card, views)) = card_heap() else {
        return;
    };
    let Some(named) = super::image_handles::Named::on(host, &card, 8) else {
        drop(card);
        release(views);
        return;
    };
    let layout = named.registry.layout();
    let Some(made) = textures_reader(host, (layout.base, layout.handles)) else {
        return;
    };
    let Some((memory, texture)) = combined_texture(0x1E_C000_0000, 5) else {
        return;
    };
    let heap = unsafe { Object::<DescriptorHeap>::state(views) };
    super::image_handles::write_texture(texture, heap.handle(0).unwrap());
    super::image_handles::write_constant(heap.handle(1).unwrap());
    let handle =
        super::image_handles::named_in(&super::image_handles::words(heap.handle(0).unwrap()));
    let _ = crate::descriptor::image_handles::textures_counted();
    let (first, first_words, reading) = textures_dispatched(host, &made, views);
    let after_first = crate::descriptor::image_handles::textures_counted();
    let (_, image) = super::copy_slots::title_image(&super::copy_slots::pattern(6));
    put(memory as u64, &image);
    let (second, second_words, _) = textures_dispatched(host, &made, views);
    let after_second = crate::descriptor::image_handles::textures_counted();
    crate::draw::images::TESTED[1].store(false, Ordering::Relaxed);
    let (third, third_words, _) = textures_dispatched(host, &made, views);
    let null = host.views().null_slot();
    drop(named);
    drop(card);
    release(views);
    assert_eq!(super::copy_slots::release(texture), 0);
    unsafe { ravana_sys::vm::free(memory, 0, 0x8000) }.unwrap();
    assert!(handle.is_some(), "the texture's slot named no handle");
    assert!(reading, "the bind did not make its list read handles");
    assert_eq!(first_words[0], null);
    assert!(after_first[0] >= 1, "{after_first:?}");
    let zeros = vec![0_u32; 32];
    assert_eq!(first[..32], first_row(5), "read through the handle");
    assert_eq!(first[32..], zeros, "read the null for a constant view");
    assert_eq!(second_words[0], null);
    assert!(after_second[1] >= 1, "{after_second:?}");
    assert_eq!(second[..32], first_row(6), "the processor's writes");
    assert_ne!(third_words[0], null);
    assert_eq!(third[..32], first_row(6), "read as before");
}

/// On the card: a list made live among the lists reading handles holds a
/// handle let go meanwhile, which retires only once the card has run the
/// list; one let go while no list is live retires at once, and a list
/// begun after holds nothing; a list reset ends its hold as well.
#[test]
fn handles_wait_for_the_lists_reading_them() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let views = super::levels::view_heap(8);
    let Some(card) = (unsafe { crate::descriptor::heap::heap_of(views.expose_provenance()) })
    else {
        super::levels::release(views);
        return;
    };
    let Some(host) = crate::host::host() else {
        return;
    };
    let Some(named) = super::image_handles::Named::on(host, &card, 8) else {
        drop(card);
        super::levels::release(views);
        return;
    };
    let registry = named.registry;
    let title = unsafe { Object::<DescriptorHeap>::state(views) };
    let slot = |at: u32| title.handle(at).unwrap();
    let (memory, texture) = super::image_handles::copied_texture(41);
    let retired = || registry.counts().retired;
    super::image_handles::write_texture(texture, slot(1));
    let mut list = HostList::fresh(host).unwrap();
    crate::draw::images::begin(&mut list);
    let live = list.handles.is_live();
    let before = retired();
    super::image_handles::write_constant(slot(1));
    let held = (retired(), registry.counts().waiting);
    submit(host, list);
    let ran = retired();
    super::image_handles::write_texture(texture, slot(2));
    super::image_handles::write_constant(slot(2));
    let at_once = retired();
    let mut late = HostList::fresh(host).unwrap();
    crate::draw::images::begin(&mut late);
    super::image_handles::write_texture(texture, slot(3));
    super::image_handles::write_constant(slot(3));
    let waiting_reset = retired();
    assert!(late.reset().is_ok());
    let reset = retired();
    drop(late);
    drop(named);
    drop(card);
    super::levels::release(views);
    assert_eq!(super::copy_slots::release(texture), 0);
    drop(memory);
    assert!(live, "the list was not made live");
    assert_eq!(
        held,
        (before, 1),
        "a handle let go retired with its list live"
    );
    assert_eq!(
        ran,
        before + 1,
        "the handle did not retire once the list ran"
    );
    assert_eq!(at_once, ran + 1, "a handle no list reads waited");
    assert_eq!(
        waiting_reset, at_once,
        "a handle let go retired with a list live"
    );
    assert_eq!(reset, at_once + 1, "a reset list held its handle");
}

/// The child test of handles nulled for memory away, in a process of its
/// own.
const AWAY_CHILD: &str = "tests::records::away_child";

/// In a process of its own: a handle showing a placed texture whose memory
/// is away shows its null past the wait, and is made again as the memory
/// comes back, [`away_child`].
#[test]
fn handles_of_textures_away_show_their_nulls() {
    crate::tests::in_own_process(AWAY_CHILD);
}

/// The body of [`handles_of_textures_away_show_their_nulls`]: a placed
/// texture's view in a view heap of its own names a handle, made once the
/// texture has its copy. Its memory unmapped, a look keeps what the handle
/// shows, and one past the wait makes it show the null of a 2D texture of
/// floats, counted; mapped again, the next look makes it again, counted, the
/// handle live as before.
#[test]
fn away_child() {
    if !crate::tests::own_process(AWAY_CHILD) {
        return;
    }
    let Some((_turn, host)) = begin_images(true) else {
        return;
    };
    let views = super::levels::view_heap(4);
    let Some(card) = (unsafe { crate::descriptor::heap::heap_of(views.expose_provenance()) })
    else {
        super::levels::release(views);
        return;
    };
    let Some(named) = super::image_handles::Named::on(host, &card, 8) else {
        drop(card);
        super::levels::release(views);
        return;
    };
    let words = super::events::texture_words(256, 256);
    let size = crate::resource::formats::layout(&crate::resource::placed::description_of(&words))
        .unwrap()
        .size;
    let bytes = usize::try_from(size).unwrap().next_multiple_of(64 << 10);
    let placement = ravana_sys::vm::Placement {
        lowest: 0x1F_8000_0000,
        highest: (1 << 37) - 1,
        alignment: 64 << 10,
        top_down: false,
    };
    let Ok(memory) = ravana_sys::vm::allocate(None, bytes, 0x3000, 0x04, placement) else {
        return;
    };
    let at = memory as u64;
    super::levels::placed_gone(at, &words);
    let title = unsafe { Object::<DescriptorHeap>::state(views) };
    let slot = title.handle(1).unwrap();
    let view = super::events::view_of(at, 0);
    unsafe {
        placed_resource(
            std::ptr::null_mut(),
            &raw const words,
            &raw const view,
            slot,
        );
    }
    let handle = super::image_handles::named_in(&super::image_handles::words(slot)).unwrap();
    let object = crate::resource::placed::placed_texture(at, &words).unwrap();
    assert!(
        unsafe { crate::resource::copies::copy_of(object, crate::resource::copies::Ask::Make) }
            .is_some()
    );
    crate::descriptor::waits::release();
    let _ = crate::descriptor::image_handles::textures_counted();
    let start = std::time::Instant::now();
    let later = |seconds: u64| start + std::time::Duration::from_secs(seconds);
    let null = crate::descriptor::handles::Null::PLAIN;
    let shown = super::image_handles::handle_view(host, &card, handle);
    crate::descriptor::image_handles::look_away_at(host, start);
    unsafe { ravana_sys::vm::protect(memory, bytes, 0x01) }.unwrap();
    crate::descriptor::image_handles::look_away_at(host, later(1));
    let kept = super::image_handles::handle_view(host, &card, handle);
    crate::descriptor::image_handles::look_away_at(host, later(5));
    let nulled = super::image_handles::handle_view(host, &card, handle);
    let counted_away = crate::descriptor::image_handles::textures_counted();
    unsafe { ravana_sys::vm::protect(memory, bytes, 0x04) }.unwrap();
    crate::descriptor::image_handles::look_away_at(host, later(6));
    let counted_back = crate::descriptor::image_handles::textures_counted();
    let live = named.registry.key_of(handle).is_some();
    let null_bytes = super::image_handles::null_view(host, null);
    drop(named);
    drop(card);
    forget_heap(title);
    super::levels::release(views);
    super::levels::placed_gone(at, &words);
    unsafe { ravana_sys::vm::free(memory, 0, 0x8000) }.unwrap();
    assert_ne!(shown, null_bytes, "the handle showed no texture");
    assert_eq!(kept, shown, "the handle was nulled before the wait");
    assert_eq!(nulled, null_bytes, "the handle did not show its null");
    assert_eq!(counted_away[2], 1, "{counted_away:?}");
    assert_eq!(counted_back[3], 1, "{counted_back:?}");
    assert!(live, "the handle was let go");
}
