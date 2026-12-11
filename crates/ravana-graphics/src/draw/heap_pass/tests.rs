//! Spec 05 3.13 step 2, 3.16 and 3.17.1 through a title view heap: slots
//! made showing textures queued, others taken out, tables' reads taking
//! them out and the title's writes soon after waiting 8 frames; sampler
//! heaps keep nothing; spec 06 3.20's slots held back without room; the
//! buffer pass asking lists alike whether it keeps slots by what asking
//! does or asks every range; and slots made over quiet copies named to the
//! pass only where it may ask something for them.

use std::ffi::c_void;

use windows::Win32::Graphics::Direct3D12::ID3D12DescriptorHeap;
use windows::core::Interface;

use std::sync::Arc;
use std::time::Duration;

use super::{
    Admitted, Budget, HeapState, admission, bursts, caught_up, every_state, forget_heap,
    frame_bytes, frame_cap, hold_back, nulled, placed_at, placed_span, slot_made, span_left,
    state_of, table_slot, texture_object,
};
use crate::descriptor::heap::{DescriptorHeap, create};
use crate::descriptor::view::TitleView;
use crate::object::{Object, S_OK, release};

/// A title heap of `kind` with `count` slots, shader visible.
fn title_heap(kind: u32, count: u32) -> *mut c_void {
    ravana_sys::probe::install();
    let description = [u64::from(kind) | u64::from(count) << 32, 1, 0, 0];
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

/// A shader-visible view heap of `count` slots placed in memory at `at`,
/// 32 bytes a slot.
fn placed_heap(count: u32, at: u64) -> *mut c_void {
    ravana_sys::probe::install();
    let description = [u64::from(count) << 32, 1, at, u64::from(count) * 32];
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

/// A shader-resource view of a placed 2D texture of 64 by 32 texels at
/// `address`, one level of eight-bit RGBA.
fn placed(address: u64) -> TitleView {
    let mut resource = [0; 14];
    resource[0] = 3;
    resource[4] = 64;
    resource[6] = 32;
    resource[7] = 1 | 1 << 16;
    resource[8] = 28;
    resource[9] = 1;
    let mut view = [0; 16];
    view[10] = u32::try_from(address & 0xFFFF_FFFF).unwrap();
    view[11] = u32::try_from(address >> 32).unwrap();
    TitleView::Placed {
        unordered: false,
        resource,
        view,
    }
}

/// Whether `slot` of `heap` is queued in its backlog.
fn queued(heap: &DescriptorHeap, slot: u32) -> bool {
    state_of(heap).unwrap().backlog.lock().unwrap().queued(slot)
}

/// A placed texture written over the start of another with another size
/// makes the older view stale, out of the backlog and handed back; a view
/// a draw made there is left out and makes nothing stale.
#[test]
fn stales_older_textures() {
    let views = title_heap(0, 16);
    let heap = unsafe { Object::<DescriptorHeap>::state(views) };
    let older = placed(0x4_0000_0000);
    assert_eq!(slot_made(heap, 6, Some(&older), false).len(), 0);
    assert!(queued(heap, 6));
    let mut wider = placed(0x4_0000_0000);
    if let TitleView::Placed { resource, .. } = &mut wider {
        resource[4] = 1024;
        resource[6] = 1024;
    }
    assert_eq!(slot_made(heap, 7, Some(&wider), true), Vec::<u32>::new());
    assert_eq!(slot_made(heap, 7, Some(&wider), false), [6]);
    assert!(!queued(heap, 6));
    assert!(queued(heap, 7));
    forget_heap(heap);
    assert_eq!(unsafe { release::<DescriptorHeap>(views) }, 0);
}

/// A slot made null for room is queued again, not due before 64 frames
/// have passed and due after them.
#[test]
fn queues_nulled_slots() {
    let views = title_heap(0, 16);
    let heap = unsafe { Object::<DescriptorHeap>::state(views) };
    let frame = crate::frames_begun();
    nulled(heap, 9);
    assert!(queued(heap, 9));
    let state = state_of(heap).unwrap();
    let early = state.backlog.lock().unwrap().scan(frame + 1);
    assert!(early.fresh.iter().all(|due| due.slot != 9));
    let late = state.backlog.lock().unwrap().scan(frame + 72);
    assert!(late.fresh.iter().any(|due| due.slot == 9));
    forget_heap(heap);
    assert_eq!(unsafe { release::<DescriptorHeap>(views) }, 0);
}

/// A slot the title makes showing a placed texture is queued and one
/// showing nothing is not; a table's read takes it out; the title's
/// write queues it again and a write of nothing takes it out; a sampler
/// heap keeps no backlog.
#[test]
fn queues_texture_slots() {
    let views = title_heap(0, 16);
    let heap = unsafe { Object::<DescriptorHeap>::state(views) };
    let texture = placed(0x3_0000_0000);
    assert_eq!(slot_made(heap, 3, Some(&texture), false).len(), 0);
    slot_made(heap, 4, None, false);
    assert!(queued(heap, 3));
    assert!(!queued(heap, 4));
    table_slot(heap, 3, true);
    assert!(!queued(heap, 3));
    slot_made(heap, 3, Some(&texture), false);
    assert!(queued(heap, 3));
    slot_made(heap, 3, None, false);
    assert!(!queued(heap, 3));
    let samplers = title_heap(1, 16);
    let sampler_heap = unsafe { Object::<DescriptorHeap>::state(samplers) };
    assert!(state_of(sampler_heap).is_none());
    slot_made(heap, 5, Some(&texture), false);
    assert!(queued(heap, 5));
    forget_heap(heap);
    assert_eq!(unsafe { release::<DescriptorHeap>(views) }, 0);
    assert_eq!(unsafe { release::<DescriptorHeap>(samplers) }, 0);
}

/// A view heap the title lets go takes its slots' notes with it: a heap
/// placed later at its start has none of them queued.
#[test]
fn heaps_let_go_forget_their_slots() {
    let mut memory = vec![0_u64; 16 * 4];
    let at = u64::try_from(memory.as_mut_ptr().expose_provenance()).unwrap();
    let first = placed_heap(16, at);
    let heap = unsafe { Object::<DescriptorHeap>::state(first) };
    slot_made(heap, 3, Some(&placed(0x3_0000_0000)), false);
    assert!(queued(heap, 3));
    assert_eq!(unsafe { release::<DescriptorHeap>(first) }, 0);
    let second = placed_heap(16, at);
    let heap = unsafe { Object::<DescriptorHeap>::state(second) };
    assert!(!queued(heap, 3));
    forget_heap(heap);
    assert_eq!(unsafe { release::<DescriptorHeap>(second) }, 0);
    drop(memory);
}

/// Each view heap keeps its own state, made once: asked twice it is the
/// same, and two heaps placed at one start at once keep theirs apart, a
/// slot queued in one not queued in the other; a heap let go takes its
/// state out of those every heap's readers look at.
#[test]
fn heaps_keep_states_of_their_own() {
    let mut memory = vec![0_u64; 16 * 4];
    let at = u64::try_from(memory.as_mut_ptr().expose_provenance()).unwrap();
    let (first, second) = (placed_heap(16, at), placed_heap(16, at));
    let one = unsafe { Object::<DescriptorHeap>::state(first) };
    let other = unsafe { Object::<DescriptorHeap>::state(second) };
    assert!(std::ptr::eq(state_of(one).unwrap(), state_of(one).unwrap()));
    assert!(!std::ptr::eq(
        state_of(one).unwrap(),
        state_of(other).unwrap()
    ));
    slot_made(one, 3, Some(&placed(0x3_0000_0000)), false);
    assert!(queued(one, 3) && !queued(other, 3));
    let kept = Arc::clone(one.passes_made().unwrap());
    let tracked =
        |state: &Arc<HeapState>| every_state().iter().any(|known| Arc::ptr_eq(known, state));
    assert!(tracked(&kept));
    assert_eq!(unsafe { release::<DescriptorHeap>(first) }, 0);
    assert!(!tracked(&kept));
    assert_eq!(unsafe { release::<DescriptorHeap>(second) }, 0);
    drop(memory);
}

/// Spec 06 3.20 with no room, as the reference's pass decides: slots are
/// held back 4,000 frames over the milliseconds since the last pass, from
/// 16 to 256; with room on the card a slot is made on the card; without
/// it a slot whose texture has its copy is refreshed there while copies
/// are refreshed when full, the others made in the PC's memory while it
/// has room and held back while it has none, or made small on the card
/// when textures shown are never held back.
#[test]
fn holds_slots_back_without_room() {
    assert_eq!(hold_back(0), 256);
    assert_eq!(hold_back(16), 250);
    assert_eq!(hold_back(100), 40);
    assert_eq!(hold_back(1_000), 16);
    for shown in [false, true] {
        let small = shown.then_some(Admitted::Small);
        assert_eq!(
            admission((true, false), false, true, shown),
            Some(Admitted::Card)
        );
        assert_eq!(
            admission((true, false), true, false, shown),
            Some(Admitted::Card)
        );
        assert_eq!(
            admission((false, false), true, true, shown),
            Some(Admitted::Card)
        );
        assert_eq!(
            admission((false, true), true, true, shown),
            Some(Admitted::Card)
        );
        assert_eq!(
            admission((false, true), false, true, shown),
            Some(Admitted::Pc)
        );
        assert_eq!(
            admission((false, true), true, false, shown),
            Some(Admitted::Pc)
        );
        assert_eq!(admission((false, false), true, false, shown), small);
        assert_eq!(admission((false, false), false, true, shown), small);
    }
}

/// The pass's rooms: with the card full and the PC's memory under its
/// line, copies go to the PC's memory only while the PC is not short of
/// memory, as they take the very memory it lacks; with room on the card,
/// the PC's is not asked.
#[test]
fn pc_room_needs_the_pc_not_short() {
    use crate::resource::room::read;
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let full = (100_u64 << 30, 1_u64 << 30);
    read(full, (0, 4 << 30), true);
    assert_eq!(super::rooms(), (false, false));
    read(full, (0, 4 << 30), false);
    assert_eq!(super::rooms(), (false, true));
    read((0, 0), (0, 4 << 30), false);
    assert_eq!(super::rooms(), (true, false));
    read((0, 0), (0, 0), false);
}

/// A heap's state notes which slots may hold a footprint: none at first,
/// a slot once noted, and none again once forgotten; a slot past the heap
/// may always.
#[test]
fn notes_which_slots_may_hold_footprints() {
    let state = HeapState::new(130);
    assert!(!state.spanned(0) && !state.spanned(129));
    state.mark_spanned(129, true);
    state.mark_spanned(64, true);
    assert!(state.spanned(129) && state.spanned(64) && !state.spanned(65));
    state.mark_spanned(129, false);
    assert!(!state.spanned(129) && state.spanned(64));
    assert!(state.spanned(192));
}

/// A frame's passes other than a bake's share 8 ms, twice that over a 12
/// GiB card line with room while the PC is not short of memory, 1,000 at
/// most; the frame pass's bytes count the frame's whole, another's go on
/// top of what the frame's passes asked.
#[test]
fn frame_passes_share_their_time_and_bytes() {
    let ms = Duration::from_millis;
    assert_eq!(span_left(16, 8, 0), ms(8));
    assert_eq!(span_left(4, 8, 0), ms(4));
    assert_eq!(span_left(16, 8, 5_000_000), ms(3));
    assert_eq!(span_left(16, 8, 9_000_000), Duration::ZERO);
    let gib = 1_u64 << 30;
    assert_eq!(frame_cap(8, 16 * gib, true, false), 16);
    assert_eq!(frame_cap(8, 16 * gib, false, false), 8);
    assert_eq!(frame_cap(8, 16 * gib, true, true), 8);
    assert_eq!(frame_cap(8, 8 * gib, true, false), 8);
    assert_eq!(frame_cap(800, 16 * gib, true, false), 1_000);
    let mib = 1_u64 << 20;
    let early = Budget {
        milliseconds: 12,
        bytes: 64 * mib,
        bake: false,
        frame: false,
    };
    let whole = Budget {
        bytes: 192 * mib,
        frame: true,
        ..early
    };
    assert_eq!(frame_bytes(early, 100 * mib), 164 * mib);
    assert_eq!(frame_bytes(whole, 100 * mib), 192 * mib);
}

/// A pass catches up with its switch on, 1,024 or more slots due, room
/// for copies and the PC not short of memory: three times its time and
/// bytes; not with fewer due, for a bake, without room, while short, or
/// with the switch off. With textures shown never held back a pass takes
/// a burst of 256 or more due slots so, but not for a bake.
#[test]
fn passes_catch_up_on_long_backlogs() {
    assert!(bursts(256, false, true));
    assert!(!bursts(255, false, true));
    assert!(!bursts(4_096, true, true));
    assert!(!bursts(4_096, false, false));
    let budget = Budget {
        milliseconds: 16,
        bytes: 192 << 20,
        bake: false,
        frame: true,
    };
    let caught = caught_up(budget, (true, false), 1_024, (false, true));
    assert_eq!(caught.0.milliseconds, 48);
    assert_eq!(caught.0.bytes, 576 << 20);
    assert!(caught.1);
    for (on, short, due, baking, room) in [
        (true, false, 1_023, false, true),
        (true, false, 4_096, true, true),
        (true, false, 4_096, false, false),
        (true, true, 4_096, false, true),
        (false, false, 4_096, false, true),
    ] {
        let (kept, catching_up) = caught_up(budget, (on, short), due, (baking, room));
        assert_eq!(kept, budget);
        assert!(!catching_up);
    }
}

/// A view of a token's texture is no address: no texture object and no
/// place stand for it, and a slot the title makes showing one is neither
/// queued for the texture pass nor noted in the footprints.
#[test]
fn token_views_are_no_addresses() {
    let token = crate::resource::tokens::TOKEN_BIT | 1 << 24 | 7;
    let view = placed(token);
    assert_eq!(texture_object(&view), None);
    assert_eq!(placed_at(&view), None);
    assert_eq!(placed_span(&view), None);
    let views = title_heap(0, 16);
    let heap = unsafe { Object::<DescriptorHeap>::state(views) };
    assert_eq!(slot_made(heap, 2, Some(&view), false).len(), 0);
    assert!(!queued(heap, 2));
    forget_heap(heap);
    assert_eq!(unsafe { release::<DescriptorHeap>(views) }, 0);
}

/// A slot made showing a buffer view is marked among the buffer slots and
/// those changed; made again showing no buffer it leaves the first and is
/// changed again; a slot that never showed one changes nothing; the
/// pass's taking leaves none changed. No lock is taken for any of it.
#[test]
fn marks_buffer_slots_without_a_lock() {
    let views = title_heap(0, 16);
    let heap = unsafe { Object::<DescriptorHeap>::state(views) };
    let mut resource = [0; 14];
    resource[0] = 1;
    resource[4] = 256;
    let mut view = [0; 16];
    view[10] = 0x5000;
    view[11] = 0x2;
    let buffer = TitleView::Placed {
        unordered: false,
        resource,
        view,
    };
    slot_made(heap, 4, Some(&buffer), false);
    let state = state_of(heap).unwrap();
    assert!(state.buffer_slots.is_marked(4));
    assert_eq!(state.changed_buffers.take_marked(), [4]);
    slot_made(heap, 4, None, false);
    assert!(!state.buffer_slots.is_marked(4));
    assert_eq!(state.changed_buffers.take_marked(), [4]);
    slot_made(heap, 5, None, false);
    assert_eq!(state.changed_buffers.take_marked(), Vec::<u32>::new());
    forget_heap(heap);
    assert_eq!(unsafe { release::<DescriptorHeap>(views) }, 0);
}

/// With `RAVANA_QUIET_SLOTS`, a buffer slot's mark: a view made over a
/// quiet copy leaves its slot unnamed while the pass holds nothing for it,
/// and named once the pass holds something; a view made over any other
/// copy, or not made, names it, as a mark let go unmade does; the slot
/// stays among the buffer slots either way. Without the switch a slot is
/// named at once and no mark is held. The slots a pass began to hold
/// something for are named again only where their records changed since
/// the look.
#[test]
fn buffer_marks_name_what_the_pass_may_ask() {
    let views = title_heap(0, 16);
    let heap = unsafe { Object::<DescriptorHeap>::state(views) };
    let mut resource = [0; 14];
    resource[0] = 1;
    resource[4] = 256;
    let mut view = [0; 16];
    view[10] = 0x5000;
    view[11] = 0x2;
    let buffer = TitleView::Placed {
        unordered: false,
        resource,
        view,
    };
    let made = |slot: u32| super::slot_made_with(heap, (slot, Some(&buffer), false), None);
    let state = state_of(heap).unwrap();
    made(4).mark.unwrap().made(true);
    assert!(state.buffer_slots.is_marked(4));
    assert_eq!(state.changed_buffers.take_marked(), Vec::<u32>::new());
    made(4).mark.unwrap().made(false);
    assert_eq!(state.changed_buffers.take_marked(), [4]);
    drop(made(6));
    assert_eq!(state.changed_buffers.take_marked(), [6]);
    state.asking.mark_one(4);
    made(4).mark.unwrap().made(true);
    assert_eq!(state.changed_buffers.take_marked(), [4]);
    super::QUIET_TESTED.set((true, false, false));
    assert!(made(7).mark.is_none());
    super::QUIET_TESTED.set((true, false, true));
    assert_eq!(state.changed_buffers.take_marked(), [7]);
    let records = |slot: u32| if slot == 5 { 0x55 } else { 0x99 };
    super::quiet::named_again(state, &[(5, 0x55), (9, 0x90)], records);
    assert_eq!(state.changed_buffers.take_marked(), [9]);
    forget_heap(heap);
    assert_eq!(unsafe { release::<DescriptorHeap>(views) }, 0);
}

/// A part's mask holds the places of the slots in that part in every word
/// of slot bits, as testing each slot's number would pick them; the whole
/// heap's holds every place.
#[test]
fn part_masks_pick_their_parts() {
    assert_eq!(super::part_mask(true, 5), u64::MAX);
    for part in 0..super::SPREAD_PARTS {
        let mask = super::part_mask(false, part);
        for slot in 0..256_u32 {
            let held = (mask >> (slot % 64)) & 1 == 1;
            assert_eq!(
                held,
                slot % super::SPREAD_PARTS == part,
                "part {part} slot {slot}"
            );
        }
    }
}

/// The slots by memory: a move names the slots whose memory it meets and
/// no other, one ending where a slot's memory starts or starting where it
/// ends naming none; several moves at once name what each meets; a slot
/// that reads other memory is named by that and not by what it read, one
/// reading none by nothing; a row's bounds widen as its slots read memory
/// further out and narrow to what they read now once a move looks through
/// it, a row reading none met by nothing; a slot past the last reading
/// none adds no row.
#[test]
fn slots_by_memory_name_what_moves_meet() {
    let mut by = super::by_memory::ByMemory::default();
    for slot in 0..130_u32 {
        by.place(slot, Some((0x10_0000 + u64::from(slot) * 0x1000, 0x1000)));
    }
    assert_eq!(by.named_by(&[(0x10_3000, 0x1000)]), [3]);
    assert_eq!(by.named_by(&[(0x10_3800, 1)]), [3]);
    assert_eq!(by.named_by(&[(0x10_3fff, 2)]), [3, 4]);
    assert_eq!(
        by.named_by(&[(0x10_0000 + 130 * 0x1000, 0x1000)]),
        Vec::<u32>::new()
    );
    assert_eq!(by.named_by(&[(0x0f_f000, 0x1000)]), Vec::<u32>::new());
    assert_eq!(
        by.named_by(&[
            (0x10_1000, 0x1000),
            (0x10_2000, 0x1000),
            (0x10_4000 + 64 * 0x1000, 1)
        ]),
        [1, 2, 68]
    );
    by.place(3, Some((0x90_0000, 0x100)));
    by.place(70, None);
    assert_eq!(by.named_by(&[(0x10_3000, 0x1000)]), Vec::<u32>::new());
    assert_eq!(by.named_by(&[(0x90_0080, 4)]), [3]);
    assert_eq!(
        by.named_by(&[(0x10_0000 + 70 * 0x1000, 0x1000)]),
        Vec::<u32>::new()
    );
    assert_eq!(by.rows()[0], (0x10_0000, 0x90_0100));
    by.place(3, Some((0x10_3000, 0x1000)));
    assert_eq!(by.rows()[0], (0x10_0000, 0x90_0100));
    assert_eq!(by.named_by(&[(0x10_0000, 0x40_0000)]).len(), 129);
    assert_eq!(by.rows()[0], (0x10_0000, 0x10_0000 + 64 * 0x1000));
    by.place(200, None);
    assert_eq!(by.rows().len(), 3);
    by.place(128, None);
    by.place(129, None);
    assert_eq!(
        by.named_by(&[(0x10_0000 + 129 * 0x1000, 1)]),
        Vec::<u32>::new()
    );
    assert_eq!(by.rows()[2], (u64::MAX, 0));
    assert_eq!(by.named_by(&[(0, u64::MAX)]).len(), 127);
}

/// Changes handed over are named by the next move whether a helper placed
/// them yet or not, in the order handed: a slot that moved is named by
/// what it reads now and not by what it read, one that reads none by
/// nothing, over many hands placed meanwhile.
#[test]
fn handed_changes_are_named_in_order() {
    let placing = Arc::new(super::by_memory::Placing::default());
    placing.hand(vec![
        (5, Some((0x20_0000, 0x1000))),
        (9, Some((0x30_0000, 0x1000))),
    ]);
    placing.hand(vec![(5, Some((0x40_0000, 0x1000))), (9, None)]);
    assert_eq!(placing.named_by(&[(0x20_0000, 0x1000)]), Vec::<u32>::new());
    assert_eq!(placing.named_by(&[(0x40_0000, 1)]), [5]);
    assert_eq!(placing.named_by(&[(0x30_0000, 0x1000)]), Vec::<u32>::new());
    for round in 0..64_u64 {
        placing.hand(vec![(7, Some((0x50_0000 + round * 0x1000, 0x1000)))]);
    }
    assert_eq!(placing.named_by(&[(0x50_0000 + 63 * 0x1000, 1)]), [7]);
    assert_eq!(
        placing.named_by(&[(0x50_0000, 62 * 0x1000)]),
        Vec::<u32>::new()
    );
}

/// The buffer pass's findings by slot: the table grows to the next power of
/// two past each slot noted, keeps what a slot's range was found from where
/// it was put, and forgets every such finding at once.
#[test]
fn findings_are_kept_by_slot() {
    let mut found = super::Found::default();
    assert!(found.shown(5).is_none() && found.looked(5).is_none());
    let looked = super::keep::Looked {
        record: 7,
        rests: 1,
        memory: (0x1000, 64),
    };
    if let Some(place) = found.place(5) {
        place.looked = Some(looked);
    }
    found.looked += 1;
    let grown = found.slots.len();
    let _ = found.place(9);
    assert_eq!((grown, found.slots.len()), (8, 16));
    assert_eq!(found.looked(5), Some(&looked));
    assert!(found.looked(9).is_none() && found.looked(40).is_none());
    found.clear_looked();
    assert!(found.looked(5).is_none());
    assert!(found.shown(5).is_some_and(super::Shown::is_nothing));
    assert_eq!(
        (found.looked, found.ranges, found.asked().count()),
        (0, 0, 0)
    );
}

/// A copy of the `length` bytes of title memory at `start` on `host`, as
/// `make` makes one over a buffer of its own and the reference it will be
/// shared by.
fn copy_on(
    host: &crate::host::Host,
    (start, length): (u64, u64),
    make: impl FnOnce(
        u64,
        u64,
        crate::memory::factory::Buffer,
        std::sync::Weak<crate::memory::copy::Copy>,
    ) -> crate::memory::copy::Copy,
) -> Arc<crate::memory::copy::Copy> {
    let kind = crate::memory::factory::Kind::Shared;
    let buffer = crate::memory::factory::make(host, kind, length.next_multiple_of(4096)).unwrap();
    Arc::new_cyclic(|myself| make(start, length, buffer, myself.clone()))
}

/// The next of a run of numbers from `state`, the same run every time.
fn next(state: &mut u64) -> u64 {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    *state
}

/// What asking a list as a pass asks, `asked`, leaves on a fresh list on
/// `host`: each refresh's copy and range, sorted, and the objects noted
/// under open write locks, by address, sorted.
fn asked_of(host: &crate::host::Host, asked: &super::Asked) -> (Vec<(u64, u64, u64)>, Vec<usize>) {
    let mut list = crate::list::host::HostList::fresh(host).unwrap();
    super::ask_of(&mut list, asked);
    let mut steps: Vec<(u64, u64, u64)> = list
        .steps()
        .iter()
        .filter_map(|step| match step {
            crate::list::host::Step::Refresh { copy, from, to } => {
                Some((copy.serial(), *from, *to))
            }
            _ => None,
        })
        .collect();
    steps.sort_unstable();
    let mut noted: Vec<usize> = list
        .open_uses()
        .iter()
        .map(|object| Arc::as_ptr(object).addr())
        .collect();
    noted.sort_unstable();
    (steps, noted)
}

/// The objects of the class behind every span of `spans`, once each, by
/// address, sorted, as the pass made them before it kept slots by what
/// asking does.
fn objects_behind(spans: &[super::Range]) -> Vec<usize> {
    let mut objects: Vec<usize> = spans
        .iter()
        .filter_map(|(copy, _, _)| copy.object())
        .filter(|object| object.in_class())
        .map(|object| Arc::as_ptr(&object).addr())
        .collect();
    objects.sort_unstable();
    objects.dedup();
    objects
}

/// The addresses of `objects`, sorted.
fn addresses(objects: &[Arc<crate::memory::uploaded::Object>]) -> Vec<usize> {
    let mut addresses: Vec<usize> = objects
        .iter()
        .map(|object| Arc::as_ptr(object).addr())
        .collect();
    addresses.sort_unstable();
    addresses
}

/// The copies the recorded run makes slots over, on `host`: two not fed,
/// one fed with no object, the copies of three buffer objects, the first
/// and last with a write lock open, and one of an object gone; with the
/// objects.
fn recorded_copies(
    host: &crate::host::Host,
) -> (
    [Arc<crate::memory::uploaded::Object>; 3],
    Vec<Arc<crate::memory::copy::Copy>>,
) {
    use crate::memory::copy::Copy as TitleCopy;
    use crate::memory::uploaded::Object as BufferObject;
    let at = |offset: u64| 0x7E_5100_0000_u64 + offset;
    let object_at = |n: u64| at(0x4_0000 + 0x1_0000 * n);
    let objects = [
        BufferObject::tested(usize::try_from(object_at(0)).unwrap(), 0x1_0000, 1),
        BufferObject::tested(usize::try_from(object_at(1)).unwrap(), 0x1_0000, 0),
        BufferObject::tested(usize::try_from(object_at(2)).unwrap(), 0x1_0000, 1),
    ];
    let mut copies = vec![
        copy_on(host, (at(0), 0x1_0000), |start, length, buffer, me| {
            TitleCopy::new(start, length, (buffer, None), false, me)
        }),
        copy_on(host, (at(0x1_0000), 0x8000), |start, length, buffer, me| {
            TitleCopy::new(start, length, (buffer, None), true, me)
        }),
        copy_on(host, (at(0x2_0000), 0x2_0000), TitleCopy::fed),
    ];
    for (n, object) in (0..).zip(&objects) {
        let weak = Arc::downgrade(object);
        copies.push(copy_on(
            host,
            (object_at(n), 0x1_0000),
            |start, length, buffer, me| TitleCopy::uploaded(start, length, buffer, weak, me),
        ));
    }
    copies.push(copy_on(
        host,
        (at(0x7_0000), 0x1_0000),
        |start, length, buffer, me| {
            TitleCopy::uploaded(start, length, buffer, std::sync::Weak::new(), me)
        },
    ));
    (objects, copies)
}

/// The next slot of the recorded run, of 256, and the range its view
/// reads, drawn from `state`: over one of `copies` or none, inside its
/// copy on 16 bytes, or past its end, of up to 8 KiB or of none.
fn recorded_slot(
    copies: &[Arc<crate::memory::copy::Copy>],
    state: &mut u64,
) -> (u32, Option<super::Range>) {
    let slot = u32::try_from(next(state) % 256).unwrap();
    let pick = next(state) % u64::try_from(copies.len() + 1).unwrap();
    let range = copies.get(usize::try_from(pick).unwrap()).map(|copy| {
        let (start, length) = copy.range();
        let roll = next(state);
        let address = match roll % 8 {
            0 => start + length + roll % 64,
            _ => start + (roll >> 8) % length / 16 * 16,
        };
        let bytes = match roll % 5 {
            0 => 0,
            _ => 16 + (roll >> 16) % 0x2000,
        };
        (Arc::clone(copy), address, bytes)
    });
    (slot, range)
}

/// On the card, over a recorded run of slots made over copies not fed, a
/// fed copy with no object, buffer objects' copies with their write locks
/// open and closed, one whose object left the class and one whose object
/// is gone, with ranges inside their copies, empty, and past their ends:
/// a pass keeping slots by what asking does asks every list exactly what
/// the pass asking every range asks, the same refreshes and the same
/// objects noted under open locks, and keeps the same objects behind them
/// as joining every span made them, with ranges kept in step or joined
/// afresh; it joins no fed copy with no object, and its check finds
/// nothing apart.
#[test]
fn quiet_passes_ask_what_every_range_asked() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let (objects, copies) = recorded_copies(host);
    let before = super::quiet_differed();
    for keeps in [true, false] {
        let mut every = super::BufferSlots::default();
        let mut quiet = super::BufferSlots {
            check: Some(Box::new(super::quiet::Check::begun(false))),
            ..super::BufferSlots::default()
        };
        let (mut open_every, mut open_quiet) = (Vec::new(), Vec::new());
        let mut state = 0x9E37_79B9_7F4A_7C15_u64;
        for round in 0..16 {
            if round == 6 && keeps {
                objects[2].leave(crate::memory::uploaded::Leave::ShaderWrites);
            }
            for _ in 0..48 {
                let (slot, range) = recorded_slot(&copies, &mut state);
                let shown = super::Shown::of(range.clone(), false);
                every.put((slot, None), (shown, None), false);
                if let Some(check) = quiet.check.as_deref_mut() {
                    check.put(slot, range.clone());
                }
                quiet.put((slot, None), (super::Shown::of(range, true), None), false);
            }
            let asked_every = every.asking(keeps, &mut open_every);
            let asked_quiet = quiet.asking(keeps, &mut open_quiet);
            assert!(asked_every.fed.is_empty());
            assert!(
                !asked_quiet
                    .spans
                    .iter()
                    .any(|(copy, _, _)| copy.is_fed() && !copy.has_object()),
                "a fed copy with no object was joined"
            );
            assert_eq!(
                asked_of(host, &asked_every),
                asked_of(host, &asked_quiet),
                "round {round}, ranges kept {keeps}"
            );
            let behind = objects_behind(&asked_every.spans);
            assert_eq!(addresses(&open_every), behind, "round {round}");
            assert_eq!(addresses(&open_quiet), behind, "round {round}");
        }
    }
    assert_eq!(super::quiet_differed(), before);
}
