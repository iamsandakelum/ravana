//! Spec 06 cases 8.1 to 8.4 and 8.6 to 8.8: lists, allocators and query
//! heaps as objects, and upload memory, with values of their own.

use std::ffi::c_void;

use windows::Win32::Graphics::Direct3D12::{
    ID3D12CommandAllocator, ID3D12GraphicsCommandList, ID3D12Heap, ID3D12QueryHeap,
};
use windows::core::{GUID, Interface};

use super::{ask, method};
use crate::list::barrier::{
    ALIASING, BEGIN_ONLY, Named, Plan, TRANSITION, TitleBarrier, UNORDERED, plan,
};
use crate::list::host::Deferred;
use crate::list::methods::{in_layout, newer_only, slot};
use crate::list::object::{
    QueryHeapDescription, create_allocator, create_query_heap, make_list, uploads,
};
use crate::list::query::{
    BINARY_OCCLUSION, OCCLUSION, PIPELINE_STATISTICS, SAMPLES, TIMESTAMP, result, writes,
};
use crate::list::record::{
    LINE_LOOP, QUAD_STRIP, QUADS, RECTANGLE_LIST, TRIANGLE_FAN, TRIANGLE_LIST, host_topology,
};
use crate::list::upload::{self, ARENA, BLOCK};
use crate::list::wait::{ValueWait, compares};
use crate::object::{E_INVALIDARG, E_NOINTERFACE, E_POINTER, S_FALSE, S_OK};
use crate::queue::values::Written;

/// The console's List6 id, the one the title asks for.
const LIST_6: GUID = GUID::from_u128(0xc382_7890_4024_474c_98cf_645b_51dc_4874);

/// A method taking only the object and giving a count.
type Count = unsafe extern "system" fn(*mut c_void) -> u32;

/// `Reset(allocator, pipeline)`.
type Reset = unsafe extern "system" fn(*mut c_void, *mut c_void, *mut c_void) -> i32;

/// `AllocateFromCommandAllocatorX(size, alignment)`.
type Allocate = unsafe extern "system" fn(*mut c_void, u64, u64) -> *mut c_void;

/// Releases the object at `this` once: the references left.
fn release(this: *mut c_void) -> u32 {
    let call: Count = unsafe { method(this, 0x10) };
    unsafe { call(this) }
}

/// Adds a reference to the object at `this`: the references after.
fn add_ref(this: *mut c_void) -> u32 {
    let call: Count = unsafe { method(this, 0x08) };
    unsafe { call(this) }
}

/// A new allocator of `list_type`.
fn allocator(list_type: u32) -> *mut c_void {
    let mut out = std::ptr::null_mut();
    let id = ID3D12CommandAllocator::IID;
    let made =
        unsafe { create_allocator(std::ptr::null_mut(), list_type, &raw const id, &raw mut out) };
    assert_eq!(made, S_OK);
    out
}

/// A new list of `list_type`, in the newer layout when `newer`.
fn list(list_type: u32, newer: bool) -> *mut c_void {
    let mut out = std::ptr::null_mut();
    let id = ID3D12GraphicsCommandList::IID;
    let made = unsafe { make_list(list_type, newer, &raw const id, &raw mut out) };
    assert_eq!(made, S_OK);
    out
}

/// The word of 8 bytes at byte `offset` of the object at `this`.
fn word(this: *mut c_void, offset: usize) -> u64 {
    let at = unsafe { this.cast::<u64>().add(offset / 8) };
    unsafe { at.read() }
}

/// Cases 8.1 to 8.3: a new list reads zero where the title's inlined code
/// looks for room, so every call comes to the table; the console's List6
/// id answers with the list; `GetType` gives the type, `Close` succeeds, a
/// reset without an allocator is invalid and with one succeeds.
#[test]
fn lists_as_objects() {
    let pool = allocator(3);
    for newer in [false, true] {
        let made = list(3, newer);
        for offset in [0x18, 0x20, 0x28, 0x30, 0x38] {
            assert_eq!(word(made, offset), 0);
        }
        assert_eq!(ask(made, 0, &LIST_6), (S_OK, made));
        assert_eq!(release(made), 1);
        let get_type: Count = unsafe { method(made, slot::GET_TYPE * 8) };
        assert_eq!(unsafe { get_type(made) }, 3);
        let close: unsafe extern "system" fn(*mut c_void) -> i32 =
            unsafe { method(made, slot::CLOSE * 8) };
        assert_eq!(unsafe { close(made) }, S_OK);
        let reset: Reset = unsafe { method(made, slot::RESET * 8) };
        let null = std::ptr::null_mut();
        assert_eq!(unsafe { reset(made, null, null) }, E_INVALIDARG);
        assert_eq!(unsafe { reset(made, pool, null) }, S_OK);
        let reset_x: Reset = unsafe { method(made, in_layout(slot::RESET_X, newer) * 8) };
        assert_eq!(unsafe { reset_x(made, pool, null) }, S_OK);
        assert_eq!(release(made), 0);
    }
    assert_eq!(release(pool), 0);
}

/// Case 8.4: upload memory from a list of the newer layout is aligned as
/// asked and writable; an alignment that is no power of two gives none; a
/// reset gives the memory back.
#[test]
fn upload_memory_from_lists() {
    let pool = allocator(0);
    let made = list(0, true);
    let allocate: Allocate = unsafe { method(made, newer_only::ALLOCATE * 8) };
    let block = unsafe { allocate(made, 72, 0x200) };
    assert!(!block.is_null());
    assert!(block.addr().is_multiple_of(0x200));
    unsafe { std::ptr::write_bytes(block.cast::<u8>(), 0x6D, 72) };
    assert!(unsafe { allocate(made, 72, 0x60) }.is_null());
    assert_eq!(unsafe { uploads(made) }, 1);
    let reset: Reset = unsafe { method(made, slot::RESET * 8) };
    assert_eq!(unsafe { reset(made, pool, std::ptr::null_mut()) }, S_OK);
    assert_eq!(unsafe { uploads(made) }, 0);
    assert_eq!(release(made), 0);
    assert_eq!(release(pool), 0);
}

/// The query heap's description of the tests.
static QUERIES: QueryHeapDescription = QueryHeapDescription {
    kind: 1,
    count: 24,
    node_mask: 0,
};

/// Cases 8.6 and 8.7: no description is invalid with out left as it was;
/// no out gives `S_FALSE`; no id is `E_NOINTERFACE` with out cleared; a
/// heap answers its ids with itself, refuses others, wants an out; four
/// answers make five references, given back one by one.
#[test]
fn query_heaps() {
    let id = ID3D12QueryHeap::IID;
    let null = std::ptr::null_mut();
    let mut out = std::ptr::dangling_mut::<c_void>();
    let none = unsafe { create_query_heap(null, std::ptr::null(), &raw const id, &raw mut out) };
    assert_eq!((none, out), (E_INVALIDARG, std::ptr::dangling_mut()));
    let nowhere =
        unsafe { create_query_heap(null, &raw const QUERIES, &raw const id, null.cast()) };
    assert_eq!(nowhere, S_FALSE);
    let no_id =
        unsafe { create_query_heap(null, &raw const QUERIES, std::ptr::null(), &raw mut out) };
    assert_eq!((no_id, out), (E_NOINTERFACE, std::ptr::null_mut()));
    assert_eq!(
        unsafe { create_query_heap(null, &raw const QUERIES, &raw const id, &raw mut out) },
        S_OK
    );
    let heap = out;
    assert_eq!(
        ask(heap, 0, &ID3D12Heap::IID),
        (E_NOINTERFACE, std::ptr::null_mut())
    );
    let query: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> i32 =
        unsafe { method(heap, 0) };
    assert_eq!(
        unsafe { query(heap, &raw const id, std::ptr::null_mut()) },
        E_POINTER
    );
    for _ in 0..4 {
        assert_eq!(ask(heap, 0, &id), (S_OK, heap));
    }
    assert_eq!(add_ref(heap), 6);
    for left in (0..6).rev() {
        assert_eq!(release(heap), left);
    }
}

/// Case 8.8: upload blocks lie between 4 GiB and 2^40, aligned to 64 KiB
/// and apart; a block given back comes again zeroed; more than an arena
/// gets one of its own, taken again once given back; every arena lies in
/// a buffer the copies of title memory know, so the card sees it. The
/// large request is of more blocks than any other test asks, so no arena
/// another test made or left takes it, whatever ran before or beside it,
/// and its buffer is found by lying around it, as a neighbouring arena's
/// may share it.
#[test]
fn upload_blocks() {
    if std::env::var_os("RAVANA_UPLOAD_LOW").is_some() {
        return;
    }
    let first = upload::take(BLOCK).unwrap();
    let second = upload::take(3 * BLOCK).unwrap();
    for blocks in [first, second] {
        assert!((1 << 32..1 << 40).contains(&blocks.start));
        assert!(blocks.start.is_multiple_of(BLOCK));
    }
    assert!(
        first.start + first.bytes <= second.start || second.start + second.bytes <= first.start
    );
    let written = std::ptr::with_exposed_provenance_mut::<u8>(first.start);
    unsafe { std::ptr::write_bytes(written, 0x5A, BLOCK) };
    upload::give_back(first);
    let again = upload::take(BLOCK).unwrap();
    let bytes = unsafe {
        std::slice::from_raw_parts(std::ptr::with_exposed_provenance::<u8>(again.start), BLOCK)
    };
    assert!(bytes.iter().all(|&byte| byte == 0));
    for blocks in [again, second] {
        let (start, end, _) =
            crate::memory::table::containing(blocks.start as u64 + 16, 64).unwrap();
        assert!(start <= blocks.start as u64 && end >= (blocks.start + blocks.bytes) as u64);
    }
    let large = upload::take(2 * ARENA + BLOCK).unwrap();
    assert_eq!(large.bytes, 2 * ARENA + BLOCK);
    let held = crate::memory::table::containing(large.start as u64, large.bytes as u64);
    assert!(held.is_some_and(|(start, end, _)| {
        start <= large.start as u64 && end >= (large.start + large.bytes) as u64
    }));
    upload::give_back(large);
    let later = upload::take(2 * ARENA + 100).unwrap();
    assert_eq!(later.start, large.start);
    for blocks in [again, second, later] {
        upload::give_back(blocks);
    }
}

/// The room kept at start lies between 4 GiB and 2^37, short of the last
/// block, and an arena asked after it is committed from it, write-watched
/// and zeroed.
#[test]
fn arenas_come_from_the_room_kept_at_start() {
    if std::env::var_os("RAVANA_UPLOAD_LOW").is_some() {
        return;
    }
    upload::keep_room();
    let (start, room) = upload::kept().unwrap();
    assert!(start >= 1 << 32 && start + room <= (1 << 37) - BLOCK);
    let own = upload::take(ARENA + 7 * BLOCK).unwrap();
    assert!((start..start + room).contains(&own.start));
    let bytes = unsafe {
        std::slice::from_raw_parts(
            std::ptr::with_exposed_provenance::<u8>(own.start),
            own.bytes,
        )
    };
    assert!(bytes.iter().all(|&byte| byte == 0));
    upload::give_back(own);
}

/// Views of Ravana's own of whole sections, as the platform's section
/// windows and the watch's own views map them, lie above the title's
/// 40-bit range, so an arena of upload memory asked after them still lies
/// between 4 GiB and 2^37, where translated programs read it by address.
#[test]
fn own_views_leave_room_for_upload_arenas() {
    if std::env::var_os("RAVANA_UPLOAD_LOW").is_some() {
        return;
    }
    let sections: Vec<ravana_sys::section::Section> = (0..4)
        .map(|_| ravana_sys::section::Section::new(64 << 20).unwrap())
        .collect();
    let views: Vec<ravana_sys::section::View> = sections
        .iter()
        .map(|section| section.map().unwrap())
        .collect();
    for view in &views {
        assert!(view.as_ptr().addr() >= 1 << 41);
    }
    let blocks = upload::take(ARENA + BLOCK).unwrap();
    assert!(blocks.start >= 1 << 32);
    assert!(blocks.start + blocks.bytes <= 1 << 37);
    upload::give_back(blocks);
    drop(views);
}

/// Spec 06 3.15's rules for a wait being met: address 0 and memory that
/// cannot be read meet any wait; values compare with the reference as
/// asked, a 32-bit wait by the low halves, an unknown comparison meeting
/// it.
#[test]
fn value_waits_meet_as_asked() {
    ravana_sys::probe::install();
    let table = [
        (1, false, false, false),
        (2, true, false, false),
        (3, false, true, false),
    ];
    for (compare, less, equal, greater) in table {
        assert_eq!(compares(4, compare, 5), less);
        assert_eq!(compares(5, compare, 5), equal);
        assert_eq!(compares(6, compare, 5), greater);
    }
    assert!(compares(5, 4, 5) && compares(6, 5, 5) && compares(4, 6, 5) && compares(5, 7, 5));
    assert!(compares(0, 9, 5));
    let word = 0x0000_0001_0000_0009_u64;
    let at = std::ptr::from_ref(&word).expose_provenance() as u64;
    let wait = |address, compare, reference, wide| ValueWait {
        address,
        compare,
        reference,
        wide,
    };
    assert!(wait(0, 1, 0, true).met());
    assert!(wait(0x10, 1, 0, true).met());
    assert!(wait(at, 3, 0x0000_0001_0000_0009, true).met());
    assert!(!wait(at, 3, 9, true).met());
    assert!(wait(at, 3, 0x0000_0007_0000_0009, false).met());
    assert!(!wait(at, 5, 9, false).met());
}

/// Spec 06 3.5's topologies: a rectangle list is drawn as a triangle
/// list, fans, line loops, quads and quad strips too, said; the PC's own
/// topologies pass as they are.
#[test]
fn topologies_on_the_pc() {
    assert_eq!(host_topology(RECTANGLE_LIST), (TRIANGLE_LIST, false));
    for odd in [TRIANGLE_FAN, LINE_LOOP, QUADS, QUAD_STRIP] {
        assert_eq!(host_topology(odd), (TRIANGLE_LIST, true));
    }
    for same in [1, 2, 3, 4, 5, 11, 40] {
        assert_eq!(host_topology(same), (same, false));
    }
}

/// Spec 06 3.13's barriers while no resource has a PC copy: a barrier
/// naming a buffer, even a transition's first half, or an
/// unordered-access barrier naming nothing waits for every unordered
/// access; aliasing between nothing and nothing stays; a texture is
/// dropped and said; aliasing naming a buffer and unknown kinds give
/// nothing.
#[test]
fn barriers_on_the_pc() {
    let named = |resource: usize| match resource {
        0 => Named::Nothing,
        0x40 => Named::Buffer,
        _ => Named::Texture,
    };
    let barrier = |kind, flags, resource, after| TitleBarrier {
        kind,
        flags,
        resource,
        after,
        rest: 0,
    };
    let access = Plan {
        every_access: true,
        ..Plan::default()
    };
    let texture = Plan {
        texture: true,
        ..Plan::default()
    };
    assert_eq!(plan(&[], named), Plan::default());
    assert_eq!(plan(&[barrier(TRANSITION, 0, 0x40, 0)], named), access);
    assert_eq!(
        plan(&[barrier(TRANSITION, BEGIN_ONLY, 0x40, 0)], named),
        access
    );
    assert_eq!(plan(&[barrier(TRANSITION, 0, 0x80, 0)], named), texture);
    assert_eq!(
        plan(&[barrier(TRANSITION, BEGIN_ONLY, 0x80, 0)], named),
        Plan::default()
    );
    assert_eq!(plan(&[barrier(TRANSITION, 2, 0x80, 0)], named), texture);
    assert_eq!(plan(&[barrier(UNORDERED, 0, 0, 0)], named), access);
    assert_eq!(plan(&[barrier(UNORDERED, 0, 0x40, 0)], named), access);
    assert_eq!(plan(&[barrier(UNORDERED, 0, 0x80, 0)], named), texture);
    let aliasing = Plan {
        any_aliasing: true,
        ..Plan::default()
    };
    assert_eq!(plan(&[barrier(ALIASING, 0, 0, 0)], named), aliasing);
    assert_eq!(
        plan(&[barrier(ALIASING, 0, 0x40, 0)], named),
        Plan::default()
    );
    assert_eq!(plan(&[barrier(ALIASING, 0, 0, 0x80)], named), texture);
    assert_eq!(plan(&[barrier(5, 0, 0x40, 0)], named), Plan::default());
    let all = [
        barrier(ALIASING, 0, 0, 0),
        barrier(TRANSITION, 0, 0x80, 0),
        barrier(TRANSITION, 0, 0x40, 0),
    ];
    let expected = Plan {
        every_access: true,
        any_aliasing: true,
        texture: true,
    };
    assert_eq!(plan(&all, named), expected);
}

/// Spec 06 3.16's results and case 8.5 with values of its own: each kind
/// gives its bytes and first value, the rest zeros, from the offset; an
/// offset near the end of the address space or results past the buffer
/// give nothing.
#[test]
fn query_results() {
    assert_eq!(result(OCCLUSION), (8, Written::Plain(SAMPLES)));
    assert_eq!(result(BINARY_OCCLUSION), (8, Written::Plain(1)));
    assert_eq!(result(TIMESTAMP), (8, Written::GpuClock));
    assert_eq!(result(PIPELINE_STATISTICS), (88, Written::Plain(0)));
    assert_eq!(result(6), (16, Written::Plain(0)));
    let occluded = writes(0x7000, 48, OCCLUSION, 3, 24);
    let places: Vec<usize> = occluded.iter().map(|write| write.address).collect();
    assert_eq!(places, [0x7018, 0x7020, 0x7028]);
    assert!(
        occluded
            .iter()
            .all(|write| write.bytes == 8 && write.written == Written::Plain(SAMPLES))
    );
    let statistics = writes(0x7000, 200, PIPELINE_STATISTICS, 2, 0);
    assert_eq!(statistics.len(), 22);
    assert!(
        statistics
            .iter()
            .all(|write| write.written == Written::Plain(0))
    );
    assert_eq!(statistics[11].address, 0x7058);
    let other = writes(0x7000, 32, 7, 2, 0);
    assert_eq!(other.len(), 4);
    assert_eq!(writes(0x7000, 48, OCCLUSION, 4, 24), [] as [Deferred; 0]);
    assert_eq!(
        writes(0x7000, 128, PIPELINE_STATISTICS, 3, u64::MAX - 4),
        [] as [Deferred; 0]
    );
    assert_eq!(
        writes(u64::MAX - 16, 64, OCCLUSION, 1, 32),
        [] as [Deferred; 0]
    );
}

/// An allocator's second reset form at slot 9 succeeds; heaps set and
/// clears recorded on a list return as the title expects, a clear naming
/// memory that cannot be read left out.
#[test]
fn allocator_resets_heaps_and_clears() {
    ravana_sys::safe::install();
    let made = allocator(0);
    let second: unsafe extern "system" fn(*mut c_void) -> i32 = unsafe { method(made, 0x48) };
    assert_eq!(unsafe { second(made) }, S_OK);
    assert_eq!(release(made), 0);
    let recording = list(0, true);
    let heaps: unsafe extern "system" fn(*mut c_void, u32, *const *mut c_void) =
        unsafe { method(recording, in_layout(slot::SET_DESCRIPTOR_HEAPS, true) * 8) };
    unsafe { heaps(recording, 0, std::ptr::null()) };
    let clear: unsafe extern "system" fn(*mut c_void, usize, *const [f32; 4], u32, *const c_void) =
        unsafe { method(recording, in_layout(slot::CLEAR_TARGET, true) * 8) };
    let colour = [0.25_f32, 0.5, 0.75, 1.0];
    unsafe { clear(recording, 0x1000, &raw const colour, 0, std::ptr::null()) };
    assert_eq!(release(recording), 0);
}

/// Spec 06 3.5's binding with values of its own: root parameters grow with
/// nothing and count rebinds only on change; constants are made at their
/// offset and count changes of values; vertex buffers clear where no view
/// is given and ignore slots past 32; a missing index buffer is the zero
/// view.
#[test]
fn draw_state_binding() {
    use crate::list::state::{DrawState, Root};
    let mut state = DrawState::default();
    state.bind_root(false, 3, Root::Table(0x9000));
    assert_eq!(
        state.graphics,
        [Root::None, Root::None, Root::None, Root::Table(0x9000)]
    );
    state.bind_root(false, 3, Root::Table(0x9000));
    assert_eq!(state.rebinds, 1);
    state.bind_constants(true, 1, 2, &[5, 6]);
    assert_eq!(state.compute[1], Root::Constants(vec![0, 0, 5, 6]));
    assert_eq!((state.rebinds, state.constant_changes), (2, 1));
    state.bind_constants(true, 1, 2, &[5, 6]);
    assert_eq!(state.constant_changes, 1);
    state.bind_constants(true, 1, 0, &[9]);
    assert_eq!(
        (state.compute[1].clone(), state.constant_changes),
        (Root::Constants(vec![9, 0, 5, 6]), 2)
    );
    let view = [0x1000, 0, 256, 16];
    state.bind_vertex_buffers(30, &[Some(view), Some(view), Some(view)]);
    assert_eq!(
        (state.vertex_buffers[30], state.vertex_buffers[31]),
        (view, view)
    );
    state.bind_vertex_buffers(30, &[None]);
    assert_eq!(state.vertex_buffers[30], [0; 4]);
    state.bind_index_buffer(Some([0x2000, 0, 64, 42]));
    state.bind_index_buffer(None);
    assert_eq!(state.index_buffer, [0; 4]);
}

/// On WARP or the card, as the spec keeps one slot per address a list
/// binds: a one-view table a list made is found again for the same view,
/// not for another address, kind or copy range, and no longer once the
/// list is reset.
#[test]
fn one_view_tables_are_found_again() {
    use crate::list::host::{HostList, OneView};
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let view = OneView {
        heap: 0x1000,
        address: 0x7770_0000,
        writes: false,
        resource: 0x2000,
        first: 4,
        elements: 64,
    };
    let mut list = HostList::fresh(host).unwrap();
    list.keep_one_view(view, 17, None);
    assert_eq!(list.one_view(&view), Some(17));
    for other in [
        OneView {
            address: 0x7770_0010,
            ..view
        },
        OneView {
            writes: true,
            ..view
        },
        OneView {
            elements: 60,
            ..view
        },
    ] {
        assert_eq!(list.one_view(&other), None);
    }
    assert!(list.reset().is_ok());
    assert_eq!(list.one_view(&view), None);
}

/// A discard is passed only for copies in the alias pool's heaps, its slot
/// written in both layouts; the newer layout's event marker, at the slot
/// the older layout's indirect execution keeps, does nothing.
#[test]
fn discards_and_event_markers() {
    use crate::list::methods::list_table;
    use crate::list::object::nothing;
    use crate::list::record::discard_resource;
    let quiet = nothing as *const ();
    for newer in [false, true] {
        let table = &list_table(newer).0;
        assert_eq!(table[slot::DISCARD_RESOURCE], discard_resource as *const ());
    }
    assert_eq!(list_table(true).0[newer_only::EVENT_MARKER], quiet);
    assert_eq!(
        list_table(false).0[newer_only::EVENT_MARKER],
        crate::draw::run::execute_indirect as *const ()
    );
}

/// A call reading the title's words gets them whole, in order, of every
/// count up to past the most kept in place, with the words kept in the
/// call's own words and copied into vectors of their own alike.
#[test]
fn words_kept_in_place_reach_their_call_whole() {
    use std::sync::{Arc, Mutex, PoisonError};

    use crate::list::thin::{WORDS_TESTED, settle, write_words};
    let made = list(3, false);
    let counts = [0_u32, 1, 3, 4, 5, 15, 16, 17, 40];
    let wanted: Vec<Vec<u32>> = counts
        .iter()
        .map(|&count| (0..count).map(|word| word * 7 + count).collect())
        .collect();
    for in_place in [false, true] {
        WORDS_TESTED.set(Some(in_place));
        let seen = Arc::new(Mutex::new(Vec::new()));
        for given in &wanted {
            let seen = Arc::clone(&seen);
            unsafe {
                write_words(made, given, move |_, words| {
                    seen.lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push(words.to_vec());
                });
            }
        }
        unsafe { settle(made) };
        assert_eq!(
            *seen.lock().unwrap_or_else(PoisonError::into_inner),
            wanted,
            "in place {in_place}"
        );
    }
    WORDS_TESTED.set(None);
    assert_eq!(release(made), 0);
}

/// A bench, with `--ignored --nocapture` in release: 200,000 calls each
/// reading four of the title's words written down on one list, kept in
/// place and copied into vectors in turn, five rounds of each, the list's
/// calls applied after each round; the nanoseconds a call took its writer
/// at the median round of each way.
#[test]
#[ignore = "a bench: run with --ignored --nocapture, in release"]
#[expect(clippy::print_stdout, reason = "a bench tells its times")]
fn words_in_place_bench() {
    use crate::list::thin::{WORDS_TESTED, settle, write_words};
    let made = list(3, false);
    let given = [1_u32, 2, 3, 4];
    let mut taken = [Vec::new(), Vec::new()];
    for round in 0..10 {
        let in_place = round % 2 == 1;
        WORDS_TESTED.set(Some(in_place));
        let began = std::time::Instant::now();
        for _ in 0..200_000 {
            unsafe {
                write_words(made, &given, |_, words| {
                    std::hint::black_box(words);
                });
            }
        }
        taken[usize::from(in_place)].push(began.elapsed().as_secs_f64() * 1e9 / 200_000.0);
        unsafe { settle(made) };
    }
    WORDS_TESTED.set(None);
    for times in &mut taken {
        times.sort_by(f64::total_cmp);
    }
    println!(
        "calls reading four words written down: {:.1} ns a call copied into vectors, {:.1} ns kept in place",
        taken[0][2], taken[1][2]
    );
    assert_eq!(release(made), 0);
}
