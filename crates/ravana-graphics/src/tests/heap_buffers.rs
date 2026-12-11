//! Spec 06 3.20's heap buffer pass on the card: a view heap's buffer
//! slots, as the slots made tell them, have their copies' ranges asked of
//! the list once a frame, kept with `RAVANA_BUFFER_KEEP=1` while what they
//! rest on stands, and with `RAVANA_BUFFER_PASS_JOB=1` found by a job and
//! asked where the pass began once the list's submission takes them; a
//! pass keeping slots by what asking does, `RAVANA_PASS_QUIET`, asks as
//! one asking every range over buffer objects, takes and copies of title
//! memory; and a bench of the pass over many slots.

use std::ffi::c_void;
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::{ID3D12DescriptorHeap, ID3D12Resource};
use windows::core::Interface;

use crate::descriptor::heap::{DescriptorHeap, create};
use crate::descriptor::write::{shader_resource, view_at};
use crate::draw::heap_pass::{
    JOB_TESTED, KEEP_TESTED, QUIET_TESTED, buffer_pass, forget_heap, kept_counted, phases_taken,
    slot_made,
};
use crate::host::Host;
use crate::list::host::{HostList, Step};
use crate::object::{Object, S_OK, release};
use crate::resource::formats::ResourceDescription;
use crate::resource::objects::{Resource, create_at};

/// A shader-visible title view heap of `count` slots.
fn view_heap(count: u32) -> *mut c_void {
    ravana_sys::probe::install();
    let description = [u64::from(count) << 32, 1, 0, 0];
    let mut out = std::ptr::null_mut();
    let id = ID3D12DescriptorHeap::IID;
    let made = unsafe {
        create(
            std::ptr::null_mut(),
            description.as_ptr().cast(),
            &raw const id,
            &raw mut out,
        )
    };
    assert_eq!(made, S_OK);
    out
}

/// A title buffer of `width` bytes at `address`.
fn buffer_at(address: u64, width: u64) -> *mut c_void {
    let description = ResourceDescription {
        dimension: 1,
        width,
        height: 1,
        depth_or_array: 1,
        mips: 1,
        samples: 1,
        layout: 1,
        ..ResourceDescription::default()
    };
    let mut out = std::ptr::null_mut();
    let made = unsafe {
        create_at(
            std::ptr::null_mut(),
            address,
            &raw const description,
            0,
            std::ptr::null(),
            &ID3D12Resource::IID,
            &raw mut out,
        )
    };
    assert_eq!(made, S_OK);
    out
}

/// A slot showing a view of a buffer, told as the title made it, has its
/// buffer's range asked of the list by the pass, and a second pass in the
/// same frame asks nothing.
#[test]
fn sweeps_buffer_slots() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let views = view_heap(16);
    let Some(host) = crate::host::host() else {
        assert_eq!(unsafe { release::<DescriptorHeap>(views) }, 0);
        return;
    };
    let heap = unsafe { Object::<DescriptorHeap>::state(views) };
    let title = vec![0_u8; 8192];
    let start = title.as_ptr().expose_provenance() as u64;
    let buffer = buffer_at(start, 8192);
    let handle = heap.handle(2).unwrap();
    unsafe { shader_resource(std::ptr::null_mut(), buffer, std::ptr::null(), handle) };
    let view = unsafe { view_at(handle) };
    assert_eq!(slot_made(heap, 2, view.as_ref(), false).len(), 0);
    let mut list = HostList::fresh(host).unwrap();
    buffer_pass(host, &mut list, heap);
    let asked: Vec<(u64, u64)> = list
        .steps()
        .iter()
        .filter_map(|step| match *step {
            Step::Refresh { from, to, .. } => Some((from, to)),
            _ => None,
        })
        .collect();
    assert_eq!(asked, [(start, start + 8192)]);
    buffer_pass(host, &mut list, heap);
    assert_eq!(list.steps().len(), 1);
    drop(list);
    forget_heap(heap);
    assert_eq!(unsafe { release::<Resource>(buffer) }, 0);
    assert_eq!(unsafe { release::<DescriptorHeap>(views) }, 0);
    drop(title);
}

/// The steps of `list` in order: each refresh's range, and each title
/// copy as its first address with a length of 0.
fn step_ranges(list: &HostList) -> Vec<(u64, u64)> {
    list.steps()
        .iter()
        .filter_map(|step| match *step {
            Step::Refresh { from, to, .. } => Some((from, to)),
            Step::Copy { to, .. } => Some((to, 0)),
            _ => None,
        })
        .collect()
}

/// With the pass run as a job: the frame's first bind begins it and the
/// list goes on, its steps untouched until its submission takes what the
/// job found; then the ranges stand at the place among its steps where the
/// pass began, between the title copies asked before and after it, as the
/// pass in the call puts them, and the list has no job left; a second pass
/// in the frame begins none; the pass in the call in the next frame asks
/// the same range.
#[test]
fn buffer_pass_jobs_ask_their_ranges_where_they_began() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let views = view_heap(16);
    let Some(host) = crate::host::host() else {
        assert_eq!(unsafe { release::<DescriptorHeap>(views) }, 0);
        return;
    };
    let heap = unsafe { Object::<DescriptorHeap>::state(views) };
    let title = vec![0_u8; 8192];
    let start = title.as_ptr().expose_provenance() as u64;
    let buffer = buffer_at(start, 8192);
    show(heap, 2, buffer);
    crate::frame_begun();
    JOB_TESTED.set(true);
    let mut list = HostList::fresh(host).unwrap();
    list.defer_copy(0x1000, 0x2000, 16);
    assert!(buffer_pass(host, &mut list, heap));
    assert!(list.has_coming());
    assert_eq!(step_ranges(&list), [(0x1000, 0)]);
    list.defer_copy(0x3000, 0x4000, 16);
    assert!(!buffer_pass(host, &mut list, heap));
    list.take_pass_finds();
    assert!(!list.has_coming());
    assert_eq!(
        step_ranges(&list),
        [(0x1000, 0), (start, start + 8192), (0x3000, 0)]
    );
    JOB_TESTED.set(false);
    drop(list);
    crate::frame_begun();
    let mut inline = HostList::fresh(host).unwrap();
    assert!(buffer_pass(host, &mut inline, heap));
    assert!(!inline.has_coming());
    assert_eq!(refreshed(&inline), [(start, start + 8192)]);
    drop(inline);
    forget_heap(heap);
    assert_eq!(unsafe { release::<Resource>(buffer) }, 0);
    assert_eq!(unsafe { release::<DescriptorHeap>(views) }, 0);
    drop(title);
}

/// With the pass run as a job, the title letting its heap go while the
/// job may still run leaves the job its heap: the list's submission still
/// takes the heap's range, and the heap goes once both have let it go; a
/// list reset with a job begun forgets it.
#[test]
fn buffer_pass_jobs_hold_their_heap() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let views = view_heap(16);
    let Some(host) = crate::host::host() else {
        assert_eq!(unsafe { release::<DescriptorHeap>(views) }, 0);
        return;
    };
    let heap = unsafe { Object::<DescriptorHeap>::state(views) };
    let title = vec![0_u8; 8192];
    let start = title.as_ptr().expose_provenance() as u64;
    let buffer = buffer_at(start, 8192);
    show(heap, 5, buffer);
    crate::frame_begun();
    JOB_TESTED.set(true);
    let mut reset = HostList::fresh(host).unwrap();
    assert!(buffer_pass(host, &mut reset, heap));
    assert!(reset.has_coming());
    reset.reset().unwrap();
    assert!(!reset.has_coming());
    drop(reset);
    crate::frame_begun();
    let mut list = HostList::fresh(host).unwrap();
    assert!(buffer_pass(host, &mut list, heap));
    assert!(unsafe { release::<DescriptorHeap>(views) } <= 2);
    list.take_pass_finds();
    JOB_TESTED.set(false);
    assert_eq!(refreshed(&list), [(start, start + 8192)]);
    drop(list);
    assert_eq!(unsafe { release::<Resource>(buffer) }, 0);
    drop(title);
}

/// With the pass run as a job over enough slots that its looks spread over
/// the helpers free to help: the ranges its list's submission takes are
/// those the pass in the call asks in the next frame, each buffer's once.
#[test]
fn buffer_pass_jobs_spread_their_looks_and_ask_alike() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let views = view_heap(2048);
    let Some(host) = crate::host::host() else {
        assert_eq!(unsafe { release::<DescriptorHeap>(views) }, 0);
        return;
    };
    let heap = unsafe { Object::<DescriptorHeap>::state(views) };
    let title = vec![0_u8; 16 * 4096];
    let start = title.as_ptr().expose_provenance() as u64;
    let buffers: Vec<*mut c_void> = (0..16_u64)
        .map(|n| buffer_at(start + n * 4096, 4096))
        .collect();
    for slot in 0..2048_u32 {
        show(heap, slot, buffers[usize::try_from(slot % 16).unwrap()]);
    }
    let every: Vec<(u64, u64)> = (0..16_u64)
        .map(|n| (start + n * 4096, start + (n + 1) * 4096))
        .collect();
    crate::frame_begun();
    JOB_TESTED.set(true);
    let mut list = HostList::fresh(host).unwrap();
    assert!(buffer_pass(host, &mut list, heap));
    list.take_pass_finds();
    JOB_TESTED.set(false);
    assert_eq!(refreshed(&list), every);
    drop(list);
    crate::frame_begun();
    let mut inline = HostList::fresh(host).unwrap();
    assert!(buffer_pass(host, &mut inline, heap));
    assert_eq!(refreshed(&inline), every);
    drop(inline);
    forget_heap(heap);
    for buffer in buffers {
        assert_eq!(unsafe { release::<Resource>(buffer) }, 0);
    }
    assert_eq!(unsafe { release::<DescriptorHeap>(views) }, 0);
    drop(title);
}

/// By events, ranges kept, over 64 slots showing four buffers in turn: a
/// pass with nothing named since the last looks at no slot, though it asks
/// every range it knows; once the answers move over the second buffer's
/// memory the next looks at the 16 slots reading it and finds them again;
/// once they move everywhere the next looks at a sixteenth in turn, 4 of
/// them; and the check's
/// sixteenth in turn finds a slot written with no event naming it, which
/// it counts, the slot written over each pass with the three buffers in
/// turn but the one it showed. Moves other tests make meanwhile may name
/// slots too, so the first two hold in one of a few tries.
#[test]
fn buffer_passes_look_where_events_name() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let views = view_heap(64);
    let Some(host) = crate::host::host() else {
        assert_eq!(unsafe { release::<DescriptorHeap>(views) }, 0);
        return;
    };
    let heap = unsafe { Object::<DescriptorHeap>::state(views) };
    let title = vec![0_u8; 4 * 4096];
    let start = title.as_ptr().expose_provenance() as u64;
    let buffers: Vec<*mut c_void> = (0..4_u64)
        .map(|n| buffer_at(start + n * 4096, 4096))
        .collect();
    for slot in 0..64_u32 {
        show(heap, slot, buffers[usize::try_from(slot % 4).unwrap()]);
    }
    let every: Vec<(u64, u64)> = (0..4_u64)
        .map(|n| (start + n * 4096, start + (n + 1) * 4096))
        .collect();
    KEEP_TESTED.set((true, false));
    crate::draw::heap_pass::EVENTS_TESTED.set((true, false));
    let looked = || {
        let [kept, found, _] = kept_counted();
        kept + found
    };
    assert_eq!(pass_over(host, heap, &[]), every);
    let quiet = (0..8).any(|_| {
        let before = looked();
        let asked = pass_over(host, heap, &[]);
        asked == every && looked() == before
    });
    let named = (0..8).any(|_| {
        crate::memory::table::answers_moved_over(start + 4096, 4096);
        let before = kept_counted()[1];
        let asked = pass_over(host, heap, &[]);
        asked == every && kept_counted()[1] - before == 16
    });
    crate::memory::table::answers_moved();
    let before = looked();
    assert_eq!(pass_over(host, heap, &[]), every);
    let everywhere = looked() - before;
    crate::draw::heap_pass::EVENTS_TESTED.set((true, true));
    let unheard = crate::draw::heap_pass::events_counted()[1];
    let handle = heap.handle(5).unwrap();
    let mut swept = false;
    for pass in 0..64_usize {
        let buffer = [buffers[0], buffers[2], buffers[3]][pass % 3];
        unsafe { shader_resource(std::ptr::null_mut(), buffer, std::ptr::null(), handle) };
        let _ = pass_over(host, heap, &[]);
        if crate::draw::heap_pass::events_counted()[1] > unheard {
            swept = true;
            break;
        }
    }
    crate::draw::heap_pass::EVENTS_TESTED.set((true, false));
    KEEP_TESTED.set((false, false));
    forget_heap(heap);
    for buffer in buffers {
        assert_eq!(unsafe { release::<Resource>(buffer) }, 0);
    }
    assert_eq!(unsafe { release::<DescriptorHeap>(views) }, 0);
    drop(title);
    assert!(quiet, "every pass with nothing named looked at slots");
    assert!(named, "no move over one buffer named just its 16 slots");
    assert_eq!(
        everywhere, 4,
        "the move everywhere did not look at a sixteenth"
    );
    assert!(
        swept,
        "the check never counted the slot written with no event"
    );
}

/// Writes a view of the whole of `buffer` into slot `slot` of `heap` and
/// tells it made, as the title would.
fn show(heap: &DescriptorHeap, slot: u32, buffer: *mut c_void) {
    let handle = heap.handle(slot).unwrap();
    unsafe { shader_resource(std::ptr::null_mut(), buffer, std::ptr::null(), handle) };
    let view = unsafe { view_at(handle) };
    slot_made(heap, slot, view.as_ref(), false);
}

/// The ranges a list asks to be brought up to date, in order.
fn refreshed(list: &HostList) -> Vec<(u64, u64)> {
    let mut asked: Vec<(u64, u64)> = list
        .steps()
        .iter()
        .filter_map(|step| match *step {
            Step::Refresh { from, to, .. } => Some((from, to)),
            _ => None,
        })
        .collect();
    asked.sort_unstable();
    asked
}

/// One frame's buffer pass over `heap` on a fresh list, the slots `slots`
/// told made again first, as the title would when it writes them again,
/// so the pass looks at each: the ranges it asks.
fn pass_over(host: &Host, heap: &DescriptorHeap, slots: &[u32]) -> Vec<(u64, u64)> {
    for &slot in slots {
        let view = unsafe { view_at(heap.handle(slot).unwrap()) };
        slot_made(heap, slot, view.as_ref(), false);
    }
    crate::frame_begun();
    let mut list = HostList::fresh(host).unwrap();
    assert!(buffer_pass(host, &mut list, heap));
    let asked = refreshed(&list);
    drop(list);
    asked
}

/// With ranges kept: buffer slots looked at again keep their ranges while
/// their records and the memory table's answers stand, the pass asking
/// what it asked when it found them; a check finding a kept range again
/// finds no difference; once the answers move they are found again; a
/// slot made over another buffer moves its range, the joined ranges
/// following it, a copy no slot reads any longer asked no more; and
/// joined afresh with ranges not kept the pass asks the same.
#[test]
fn kept_buffer_ranges_stand_while_their_rest_stands() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let views = view_heap(16);
    let Some(host) = crate::host::host() else {
        assert_eq!(unsafe { release::<DescriptorHeap>(views) }, 0);
        return;
    };
    let heap = unsafe { Object::<DescriptorHeap>::state(views) };
    let title = vec![0_u8; 16384];
    let start = title.as_ptr().expose_provenance() as u64;
    let (one, two) = (buffer_at(start, 8192), buffer_at(start + 8192, 8192));
    show(heap, 2, one);
    show(heap, 3, one);
    show(heap, 4, two);
    let slots = [2, 3, 4];
    let both = [(start, start + 8192), (start + 8192, start + 16384)];
    KEEP_TESTED.set((true, false));
    let before = kept_counted();
    assert_eq!(pass_over(host, heap, &slots), both);
    let mut kept = false;
    for _ in 0..64 {
        assert_eq!(pass_over(host, heap, &slots), both);
        if kept_counted()[0] >= before[0] + 3 {
            kept = true;
            break;
        }
    }
    assert!(kept, "no pass kept the three ranges: {:?}", kept_counted());
    KEEP_TESTED.set((true, true));
    assert_eq!(pass_over(host, heap, &slots), both);
    crate::memory::table::answers_moved();
    let found = kept_counted()[1];
    assert_eq!(pass_over(host, heap, &slots), both);
    assert_eq!(kept_counted()[1], found + 3);
    show(heap, 4, one);
    assert_eq!(pass_over(host, heap, &slots), [(start, start + 8192)]);
    show(heap, 2, two);
    assert_eq!(pass_over(host, heap, &slots), both);
    KEEP_TESTED.set((false, false));
    assert_eq!(pass_over(host, heap, &slots), both);
    assert_eq!(kept_counted()[2], before[2]);
    forget_heap(heap);
    assert_eq!(unsafe { release::<Resource>(one) }, 0);
    assert_eq!(unsafe { release::<Resource>(two) }, 0);
    assert_eq!(unsafe { release::<DescriptorHeap>(views) }, 0);
    drop(title);
}

/// With ranges kept by region: a buffer slot keeps its range through a
/// move of the answers over memory far off, standing by its regions alone,
/// found again by the check of answers and the same; after a move over its
/// buffer's memory it is found again.
#[test]
fn kept_buffer_ranges_stand_by_region() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let views = view_heap(16);
    let Some(host) = crate::host::host() else {
        assert_eq!(unsafe { release::<DescriptorHeap>(views) }, 0);
        return;
    };
    let heap = unsafe { Object::<DescriptorHeap>::state(views) };
    let title = vec![0_u8; 8192];
    let start = title.as_ptr().expose_provenance() as u64;
    let buffer = buffer_at(start, 8192);
    show(heap, 2, buffer);
    let slots = [2];
    KEEP_TESTED.set((true, false));
    crate::memory::table::BY_REGION_TESTED.set((true, true));
    assert_eq!(pass_over(host, heap, &slots), [(start, start + 8192)]);
    let before = crate::memory::table::region_counted();
    let mut stood = false;
    for _ in 0..64 {
        crate::memory::table::answers_moved_over(0x7E57_4000_0000, 0x40);
        assert_eq!(pass_over(host, heap, &slots), [(start, start + 8192)]);
        if crate::memory::table::region_counted()[0] > before[0] {
            stood = true;
            break;
        }
    }
    assert!(stood, "no range stood by its regions");
    let counted = crate::memory::table::region_counted();
    assert!(counted[1] > before[1]);
    assert_eq!(counted[2], before[2]);
    let found = kept_counted()[1];
    crate::memory::table::answers_moved_over(start, 8192);
    assert_eq!(pass_over(host, heap, &slots), [(start, start + 8192)]);
    assert_eq!(kept_counted()[1], found + 1);
    crate::memory::table::BY_REGION_TESTED.set((false, false));
    KEEP_TESTED.set((false, false));
    forget_heap(heap);
    assert_eq!(unsafe { release::<Resource>(buffer) }, 0);
    assert_eq!(unsafe { release::<DescriptorHeap>(views) }, 0);
    drop(title);
}

/// The write-combined heap's flags and protection, as the game's
/// reservations name them.
const COMBINED: (u64, u32) = (0x283, 0x2404);

/// Makes `made` as the game makes a buffer it allocates, bound `bind`, the
/// device making a resource over it inside the making: a buffer object of
/// the class bound 8, and one the card writes, taken, bound 0x80 while
/// takes are on for the thread.
fn make_buffer(bind: u16, made: crate::memory::finals::Buffer) {
    use crate::memory::uploaded::{Creating, create_ended, created, creating, registering};
    creating(Creating {
        bind,
        flags: 0,
        allocates: true,
        initial_data: false,
        ring: false,
        object_ring: false,
        taken_ring: false,
    });
    registering(
        u64::try_from(made.memory).unwrap(),
        u64::try_from(made.length).unwrap(),
    );
    let _ = created(made);
    create_ended();
}

/// One whole pass over a view heap of its own whose slots 0, 2, 4 and 6
/// show views of `resources`, kept by what asking does when `quiet`: the
/// ranges it asks and the buffer objects it notes under an open write
/// lock.
fn whole_pass(host: &Host, resources: &[*mut c_void], quiet: bool) -> (Vec<(u64, u64)>, usize) {
    QUIET_TESTED.set((quiet, false));
    let views = view_heap(16);
    let heap = unsafe { Object::<DescriptorHeap>::state(views) };
    for (slot, &resource) in (0_u32..).step_by(2).zip(resources) {
        show(heap, slot, resource);
    }
    let mut list = HostList::fresh(host).unwrap();
    assert!(buffer_pass(host, &mut list, heap));
    let asked = (refreshed(&list), list.open_uses().len());
    drop(list);
    forget_heap(heap);
    assert_eq!(unsafe { release::<DescriptorHeap>(views) }, 0);
    QUIET_TESTED.set((true, false));
    asked
}

/// On the card, over a buffer in title memory, two buffer objects, one
/// with a write lock open, and a buffer the card writes, taken: a whole
/// pass keeping slots by what asking does asks the title buffer's range
/// alone and notes the open object alone, as the pass asking every range
/// does.
#[test]
fn quiet_passes_ask_alike_over_objects_takes_and_copies() {
    use crate::memory::finals::{Buffer as Made, Lock};
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let size = 64 << 10;
    let placement = ravana_sys::vm::Placement {
        lowest: 0x1F_4000_0000,
        highest: (1 << 37) - 1,
        alignment: 64 << 10,
        top_down: false,
    };
    let Ok(memory) = ravana_sys::vm::allocate(None, size, 0x3000, 0x04, placement) else {
        return;
    };
    ravana_watch::notices::reserved(memory, size, COMBINED);
    crate::memory::uploaded::TESTED.store(true, std::sync::atomic::Ordering::Relaxed);
    crate::memory::taken::TESTED.set(true);
    let made = |offset: usize| Made {
        flags: 4,
        memory: memory + offset,
        length: 0x2000,
    };
    let (open, closed, take) = (made(0), made(0x2000), made(0x4000));
    make_buffer(8, open);
    make_buffer(8, closed);
    make_buffer(0x80, take);
    let lock = Lock {
        pointer: open.memory,
        size: open.length,
        mode: 2,
        buffer: Some(open),
    };
    assert!(crate::memory::uploaded::locked(&lock));
    let title = vec![0_u8; 8192];
    let start = title.as_ptr().expose_provenance() as u64;
    let at = |made: Made| u64::try_from(made.memory).unwrap();
    let resources = [
        buffer_at(start, 8192),
        buffer_at(at(open), 0x2000),
        buffer_at(at(closed), 0x2000),
        buffer_at(at(take), 0x2000),
    ];
    let every = whole_pass(host, &resources, false);
    let quiet = whole_pass(host, &resources, true);
    assert!(crate::memory::uploaded::unlocking(&lock));
    for resource in resources {
        assert_eq!(unsafe { release::<Resource>(resource) }, 0);
    }
    crate::memory::uploaded::released(open.memory);
    crate::memory::uploaded::released(closed.memory);
    crate::memory::taken::released(take.memory);
    crate::memory::taken::TESTED.set(false);
    ravana_watch::notices::freed(memory, size);
    let _ = unsafe { ravana_sys::vm::free(memory, 0, 0x8000) };
    drop(title);
    assert_eq!(every, (vec![(start, start + 8192)], 1));
    assert_eq!(quiet, every);
}

/// Buffer slots in the bench's view heaps.
const BENCH_SLOTS: u32 = 1 << 18;

/// Buffers the bench's slots show.
const BENCH_BUFFERS: u32 = 4096;

/// The bytes of each of them.
const BENCH_BYTES: u64 = 4096;

/// Slots made over another buffer ahead of each pass.
const BENCH_CHANGED: u32 = 2048;

/// Slots made over another buffer ahead of each pass in the cases matching
/// a busy frame of play, about 1.4 for each of its 8,000 draws.
const BENCH_CHANGED_BUSY: u32 = 12_000;

/// Passes timed after the first.
const BENCH_PASSES: u32 = 48;

/// The phases a bench took over `passes` passes, `counts` by the places
/// the passes' phases count them: the slots looked at and the milliseconds
/// choosing them, looking, noting and joining, of the passes whole and of
/// asking the lists, and the slots by what their views read, each a pass.
#[expect(
    clippy::cast_precision_loss,
    reason = "a bench's counts and nanoseconds are far below 2^52"
)]
fn phases_told(counts: [u64; 12], passes: u32) -> String {
    let passes = f64::from(passes.max(1));
    let ms = |nanos: u64| nanos as f64 / 1e6 / passes;
    let per = |count: u64| count as f64 / passes;
    format!(
        "{:.0} slots, choosing {:.2} ms, looking {:.2} ms, noting {:.2} ms, joining {:.2} ms, whole {:.2} ms, asking {:.2} ms; quiet {:.0}, objects {:.0}, asked {:.0}, nothing {:.0}",
        per(counts[1]),
        ms(counts[2]),
        ms(counts[3]),
        ms(counts[4]),
        ms(counts[5]),
        ms(counts[6]),
        ms(counts[7]),
        per(counts[8]),
        per(counts[9]),
        per(counts[10]),
        per(counts[11]),
    )
}

/// How the memory table's answers move ahead of each pass of the bench.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BenchMoves {
    /// Not at all.
    Still,
    /// Over all memory.
    Everywhere,
    /// Over one buffer's memory.
    OneBuffer,
}

/// The buffer of `count` slot `slot` shows: the buffers in turn, or,
/// `scattered`, in an order that puts far apart buffers in every 64 slots
/// in a row.
fn bench_buffer(slot: u32, count: u32, scattered: bool) -> usize {
    let at = if scattered {
        slot.wrapping_mul(0x9E37_79B9) >> 7
    } else {
        slot
    };
    usize::try_from(at % count).unwrap()
}

/// How a bench heap's passes look: spread over the helpers free to help,
/// by events, and keeping slots by what asking does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct BenchLooks {
    /// Whether the looks are spread.
    wide: bool,
    /// Whether the pass looks by events.
    events: bool,
    /// Whether the pass keeps slots by what asking does.
    quiet: bool,
}

/// A sixteenth in turn.
const SIXTEENTH: BenchLooks = BenchLooks {
    wide: false,
    events: false,
    quiet: false,
};

/// By events.
const BY_EVENTS: BenchLooks = BenchLooks {
    wide: false,
    events: true,
    quiet: false,
};

/// By events, the looks spread.
const SPREAD: BenchLooks = BenchLooks {
    wide: true,
    events: true,
    quiet: false,
};

/// By events, slots kept by what asking does.
const QUIET: BenchLooks = BenchLooks {
    wide: false,
    events: true,
    quiet: true,
};

/// A heap of the bench and what its passes took.
struct BenchHeap {
    /// How its passes look.
    looks: BenchLooks,
    /// The title heap.
    views: *mut c_void,
    /// The first pass's time and phases.
    first: (Duration, [u64; 12]),
    /// The later passes' times.
    times: Vec<Duration>,
    /// The later passes' phases, summed.
    phases: [u64; 12],
    /// The slots kept and found over every pass.
    kept: [u64; 2],
}

/// One pass of the bench over the heap of `views` on `host`, looking as
/// `looks`, ranges kept as `keeps`, its lists asked as the pass asks them:
/// its time, its phases, and the slots it kept and found.
fn bench_pass(
    host: &Host,
    views: *mut c_void,
    looks: BenchLooks,
    keeps: bool,
) -> (Duration, [u64; 12], [u64; 2]) {
    crate::draw::heap_pass::LOOKS_WIDE_TESTED.set(looks.wide);
    crate::draw::heap_pass::EVENTS_TESTED.set((looks.events, false));
    QUIET_TESTED.set((looks.quiet, false));
    KEEP_TESTED.set((keeps, false));
    let heap = unsafe { Object::<DescriptorHeap>::state(views) };
    let before = kept_counted();
    let _ = phases_taken();
    let mut list = HostList::fresh(host).unwrap();
    let at = Instant::now();
    assert!(buffer_pass(host, &mut list, heap));
    let took = at.elapsed();
    let phases = phases_taken();
    drop(list);
    let after = kept_counted();
    (took, phases, [after[0] - before[0], after[1] - before[1]])
}

/// What the passes over `bench` took, said in two lines under `case`.
#[expect(clippy::print_stdout, reason = "a bench tells its numbers")]
fn bench_told(case: &str, bench: &mut BenchHeap) {
    let looked = match (bench.looks.wide, bench.looks.events, bench.looks.quiet) {
        (true, ..) => ", looks spread",
        (false, true, true) => ", by events, slots kept by what asking does",
        (false, true, false) => ", by events",
        (false, false, _) => ", a sixteenth in turn",
    };
    bench.times.sort_unstable();
    let times = &bench.times;
    let mean = times.iter().sum::<Duration>() / BENCH_PASSES;
    let passes = u64::from(BENCH_PASSES) + 1;
    println!(
        "{case}{looked}: first pass {:.2} ms, then median {:.2} ms, mean {:.2} ms, slowest {:.2} ms; kept {} and found {} a pass",
        bench.first.0.as_secs_f64() * 1e3,
        times[times.len() / 2].as_secs_f64() * 1e3,
        mean.as_secs_f64() * 1e3,
        times[times.len() - 1].as_secs_f64() * 1e3,
        bench.kept[0] / passes,
        bench.kept[1] / passes,
    );
    println!(
        "  phases of the first pass: {}; of the later ones each: {}",
        phases_told(bench.first.1, 1),
        phases_told(bench.phases, BENCH_PASSES),
    );
}

/// The bench's cases over `kind`, buffers laid one after another from
/// `base`: as before; with ranges kept, a sixteenth in turn and by events
/// side by side, the memory table's answers still, moved everywhere or
/// over one buffer ahead of each pass, the last with the slots showing the
/// buffers in order or scattered; with the looks spread; and by events
/// with every range asked and with slots kept by what asking does side by
/// side, 2,048 and then 12,000 slots made ahead of each pass. Each look has
/// a heap of its own, its slots showing the buffers in turn unless
/// scattered; looks side by side have the same slots made and the same
/// moves, their passes taking turns at going first in every frame, so
/// both run as the machine is then. Said on two lines each.
fn bench_cases(host: &Host, kind: &str, base: u64) {
    let buffers: Vec<*mut c_void> = (0..BENCH_BUFFERS)
        .map(|n| buffer_at(base + u64::from(n) * BENCH_BYTES, BENCH_BYTES))
        .collect();
    let pair: &[BenchLooks] = &[SIXTEENTH, BY_EVENTS];
    let quiet: &[BenchLooks] = &[BY_EVENTS, QUIET];
    for (keeps, moves, scattered, changed, group) in [
        (
            false,
            BenchMoves::Still,
            false,
            BENCH_CHANGED,
            &[SIXTEENTH][..],
        ),
        (true, BenchMoves::Still, false, BENCH_CHANGED, pair),
        (true, BenchMoves::Everywhere, false, BENCH_CHANGED, pair),
        (true, BenchMoves::OneBuffer, false, BENCH_CHANGED, pair),
        (true, BenchMoves::OneBuffer, true, BENCH_CHANGED, pair),
        (true, BenchMoves::Still, false, BENCH_CHANGED, &[SPREAD][..]),
        (true, BenchMoves::Still, false, BENCH_CHANGED, quiet),
        (true, BenchMoves::Still, false, BENCH_CHANGED_BUSY, quiet),
    ] {
        let of = |n: u32| buffers[bench_buffer(n, BENCH_BUFFERS, scattered)];
        let mut heaps: Vec<BenchHeap> = group
            .iter()
            .map(|&looks| {
                let views = view_heap(BENCH_SLOTS);
                let heap = unsafe { Object::<DescriptorHeap>::state(views) };
                for slot in 0..BENCH_SLOTS {
                    show(heap, slot, of(slot));
                }
                BenchHeap {
                    looks,
                    views,
                    first: (Duration::ZERO, [0; 12]),
                    times: Vec::new(),
                    phases: [0; 12],
                    kept: [0; 2],
                }
            })
            .collect();
        crate::frame_begun();
        for bench in &mut heaps {
            let (took, phases, kept) = bench_pass(host, bench.views, bench.looks, keeps);
            bench.first = (took, phases);
            bench.kept = kept;
        }
        for pass in 0..BENCH_PASSES {
            for bench in &heaps {
                let heap = unsafe { Object::<DescriptorHeap>::state(bench.views) };
                for n in 0..changed {
                    let slot = (pass * changed + n * 127) % BENCH_SLOTS;
                    show(heap, slot, of(slot + pass + 1));
                }
            }
            match moves {
                BenchMoves::Still => {}
                BenchMoves::Everywhere => crate::memory::table::answers_moved(),
                BenchMoves::OneBuffer => crate::memory::table::answers_moved_over(
                    base + u64::from(pass % BENCH_BUFFERS) * BENCH_BYTES,
                    BENCH_BYTES,
                ),
            }
            crate::frame_begun();
            let first = usize::try_from(pass).unwrap() % heaps.len();
            for turn in 0..heaps.len() {
                let at = (first + turn) % heaps.len();
                let bench = &mut heaps[at];
                let (took, phases, kept) = bench_pass(host, bench.views, bench.looks, keeps);
                bench.times.push(took);
                for (sum, add) in bench.phases.iter_mut().zip(phases) {
                    *sum += add;
                }
                bench.kept[0] += kept[0];
                bench.kept[1] += kept[1];
            }
        }
        KEEP_TESTED.set((false, false));
        QUIET_TESTED.set((true, false));
        let kept_or_not = if keeps { "ranges kept" } else { "as before" };
        let moved = match moves {
            BenchMoves::Still => "",
            BenchMoves::Everywhere => ", answers moved everywhere each pass",
            BenchMoves::OneBuffer => ", answers moved over a buffer each pass",
        };
        let order = if scattered { ", buffers scattered" } else { "" };
        for mut bench in heaps {
            bench_told(
                &format!("{kind}, {kept_or_not}{moved}{order}, {changed} made a pass"),
                &mut bench,
            );
            forget_heap(unsafe { Object::<DescriptorHeap>::state(bench.views) });
            assert_eq!(unsafe { release::<DescriptorHeap>(bench.views) }, 0);
        }
    }
    crate::draw::heap_pass::LOOKS_WIDE_TESTED.set(false);
    crate::draw::heap_pass::EVENTS_TESTED.set((true, false));
    for buffer in buffers {
        assert_eq!(unsafe { release::<Resource>(buffer) }, 0);
    }
}

/// Bench, run alone in release: the heap buffer pass over 262,144 buffer
/// slots showing 4,096 buffers of 4 KiB, 2,048 slots made over another
/// buffer ahead of each pass, as before and with ranges kept, the memory
/// table's answers still or moved ahead of each pass, a sixteenth in turn
/// and by events taking turns, every range asked or slots kept by what
/// asking does taking turns, those also with 12,000 slots made a pass,
/// first over buffers in title memory, whose copies are asked, and then
/// over the fed heap, which this bench makes for the rest of its process:
/// the first pass's time, the median, mean and slowest of 48 more, its
/// lists asked as the pass asks them, and the slots kept and found a
/// pass.
#[test]
#[ignore = "bench: cargo test --release -p ravana-graphics buffer_passes_of_many_slots -- --ignored --nocapture"]
fn buffer_passes_of_many_slots() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let bytes = usize::try_from(u64::from(BENCH_BUFFERS) * BENCH_BYTES).unwrap();
    let title = vec![0_u8; bytes];
    bench_cases(
        host,
        "buffer objects",
        title.as_ptr().expose_provenance() as u64,
    );
    drop(title);
    let placement = ravana_sys::vm::Placement {
        lowest: 0x1E_0000_0000,
        highest: (1 << 37) - 1,
        alignment: 64 << 10,
        top_down: false,
    };
    let Ok(memory) = ravana_sys::vm::allocate(None, bytes, 0x3000, 0x04, placement) else {
        return;
    };
    ravana_watch::notices::reserved(memory, bytes, (crate::memory::feed::HEAP_FLAGS, 0x04));
    crate::memory::feed::TESTED.store(true, std::sync::atomic::Ordering::Relaxed);
    crate::memory::feed::hooked();
    bench_cases(host, "the fed heap", u64::try_from(memory).unwrap());
}
