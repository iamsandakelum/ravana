//! Spec 07 3.5: copies of textures the title places in its own memory hold
//! only the levels the title views, with values of their own.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, PoisonError};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, ID3D12Resource,
};
use windows::core::Interface;

use super::method;
use crate::descriptor::heap::{DescriptorHeap, heap_of};
use crate::descriptor::pc::{PcHeap, rebuild_slot, remake_holding, shifted};
use crate::descriptor::write::shader_resource;
use crate::list::handoff::{Run, Side};
use crate::list::host::HostList;
use crate::object::{Object, S_OK};
use crate::resource::copies::{
    Ask, DEPTH_STENCIL, Footprint, PcTexture, RENDER_TARGET, ask_upload, copy_of, detile_into,
};
use crate::resource::formats::{ResourceDescription, layout};
use crate::resource::levels::{base_level, cut, read_from, shape_fits};
use crate::resource::objects::create_at;

/// A 2D texture of `width` by `height` texels and `mips` levels in
/// `format`, laid out in the console's `mode`, with `flags`.
fn texture(
    width: u64,
    height: u32,
    mips: u16,
    format: u32,
    mode: u32,
    flags: u32,
) -> ResourceDescription {
    ResourceDescription {
        dimension: 3,
        width,
        height,
        depth_or_array: 1,
        mips,
        format,
        samples: 1,
        layout: 0x100 | mode,
        flags,
        ..ResourceDescription::default()
    }
}

/// The shapes whose copies may hold only some levels: a game-filled 2D
/// texture of one slice and many levels in a mode that does not hang on
/// the pipes; not one rendered to or holding depth, one of a single
/// level, an array, a multisampled one or one in a pipe mode.
#[test]
fn shapes_that_hold_some_levels() {
    let plain = texture(256, 256, 9, 28, 9, 0);
    assert!(shape_fits(&plain));
    assert!(!shape_fits(&texture(256, 256, 9, 28, 9, RENDER_TARGET)));
    assert!(!shape_fits(&texture(256, 256, 9, 40, 9, DEPTH_STENCIL)));
    assert!(!shape_fits(&texture(256, 256, 1, 28, 9, 0)));
    assert!(!shape_fits(&ResourceDescription {
        depth_or_array: 2,
        ..plain
    }));
    assert!(!shape_fits(&ResourceDescription {
        samples: 4,
        ..plain
    }));
    assert!(!shape_fits(&texture(256, 256, 9, 28, 25, 0)));
}

/// The census of held levels tells the rule a texture breaks first,
/// written before its shape and its shape before its pipes, and counts the
/// title's views of 2D textures by first level up to 3, 2D arrays and
/// others from the first level and above it.
#[test]
fn census_tells_why_copies_start_where_they_do() {
    use crate::resource::levels::{Start, unfit, view_bucket};
    let plain = texture(256, 256, 9, 28, 9, 0);
    assert_eq!(unfit(&plain), None);
    assert_eq!(
        unfit(&texture(256, 256, 1, 28, 25, RENDER_TARGET)),
        Some(Start::Written)
    );
    assert_eq!(unfit(&texture(256, 256, 1, 28, 25, 0)), Some(Start::Shape));
    assert_eq!(unfit(&texture(256, 256, 9, 28, 25, 0)), Some(Start::Pipes));
    let buckets = [
        (4, 0),
        (4, 1),
        (4, 2),
        (4, 3),
        (4, 9),
        (5, 0),
        (5, 2),
        (9, 0),
        (9, 1),
    ]
    .map(|(dimension, first)| view_bucket(dimension, first));
    assert_eq!(buckets, [0, 1, 2, 3, 3, 4, 5, 6, 7]);
}

/// Base levels of a 256 by 256 texture of four-byte texels in 64 KiB
/// blocks, whose levels from the third share the first block: views from
/// the first level hold all; from the second, the levels from there;
/// from the third or any smaller one, the shared block's levels. A
/// block-compressed texture 1000 texels across steps down to a level
/// whose sides are whole blocks. Cut descriptions keep the levels from
/// the base.
#[test]
fn base_levels_and_cuts() {
    let plain = texture(256, 256, 9, 28, 9, 0);
    let plane = layout(&plain).unwrap().planes[0].layout.clone();
    assert_eq!(plane.first_tail_mip, 2);
    assert_eq!(
        (
            read_from(&plane, 0),
            read_from(&plane, 1),
            read_from(&plane, 7)
        ),
        (0, 1, 2)
    );
    assert_eq!(
        (
            base_level(&plain, 0),
            base_level(&plain, 1),
            base_level(&plain, 2),
            base_level(&plain, 15)
        ),
        (0, 1, 2, 2)
    );
    let compressed = texture(1000, 1000, 10, 71, 9, 0);
    let base = base_level(&compressed, 3);
    assert!(base < 3 && base > 0, "{base}");
    assert_eq!((1000_u64 >> base) % 4, 0);
    assert_ne!((1000_u64 >> (base + 1)) % 4, 0);
    let cut_plain = cut(&plain, 2);
    assert_eq!(
        (cut_plain.width, cut_plain.height, cut_plain.mips),
        (64, 64, 7)
    );
    let whole_chain = cut(&texture(256, 256, 0, 28, 9, 0), 2);
    assert_eq!(whole_chain.mips, 7);
    assert_eq!(cut(&plain, 0), plain);
}

/// Shader views of a copy starting at level 2: a 2D view from level 3
/// shows the copy from its level 1; one from level 1 shows the copy from
/// its first level, the level it lost taken from its count and its clamp
/// on detail moved down; unordered views and whole copies stay.
#[test]
fn views_shift_to_held_levels() {
    let one = 1.0_f32.to_bits();
    let view = [28, 4, 0x1688, 0, 3, 2, 0, 0, 0, 0];
    assert_eq!(
        shifted(view, 2, false),
        [28, 4, 0x1688, 0, 1, 2, 0, 0, 0, 0]
    );
    let lower = [28, 4, 0x1688, 0, 1, 5, 0, 3.0_f32.to_bits(), 0, 0];
    assert_eq!(
        shifted(lower, 2, false),
        [28, 4, 0x1688, 0, 0, 4, 0, one, 0, 0]
    );
    let array = [28, 5, 0x1688, 0, 2, u32::MAX, 0, 1, 0, 0];
    assert_eq!(
        shifted(array, 2, false),
        [28, 5, 0x1688, 0, 0, u32::MAX, 0, 1, 0, 0]
    );
    assert_eq!(shifted(view, 2, true), view);
    assert_eq!(shifted(view, 0, false), view);
}

/// A copy starting at level 1 of a 64 by 16 texture of four-byte texels
/// detiles the texture's second level into its first footprint.
#[test]
fn held_levels_detile_from_their_base() {
    let description = ResourceDescription {
        dimension: 3,
        width: 64,
        height: 16,
        depth_or_array: 1,
        mips: 2,
        format: 28,
        samples: 1,
        layout: 0x105,
        ..ResourceDescription::default()
    };
    let texture = layout(&description).unwrap();
    let plane = &texture.planes[0];
    let mut title = vec![0_u8; usize::try_from(texture.size).unwrap()];
    let level1: Vec<u8> = (0..32 * 8 * 4_u32)
        .map(|at| u8::try_from(at % 251).unwrap())
        .collect();
    plane
        .layout
        .tile(
            &mut title[usize::try_from(plane.offset).unwrap()..],
            1,
            0,
            &level1,
            128,
            128 * 8,
        )
        .unwrap();
    let footprint = Footprint {
        offset: 0,
        row_pitch: 256,
        rows: 8,
        depth: 1,
    };
    let mut staging = vec![0_u8; 256 * 7 + 128];
    detile_into(&texture, 1, &title, &[footprint], &mut staging, 1).unwrap();
    for row in 0..8 {
        assert_eq!(
            staging[row * 256..row * 256 + 128],
            level1[row * 128..row * 128 + 128]
        );
    }
}

/// A view heap of `count` slots the shaders see.
pub(super) fn view_heap(count: u32) -> *mut c_void {
    let description = [u64::from(count) << 32, 1, 0, 0];
    let mut out = std::ptr::null_mut();
    let id = windows::Win32::Graphics::Direct3D12::ID3D12DescriptorHeap::IID;
    let made = unsafe {
        crate::descriptor::heap::create(
            std::ptr::null_mut(),
            description.as_ptr().cast(),
            &raw const id,
            &raw mut out,
        )
    };
    assert_eq!(made, S_OK);
    out
}

/// Releases the title object at `object`, its last reference.
pub(super) fn release(object: *mut c_void) {
    let call: unsafe extern "system" fn(*mut c_void) -> u32 = unsafe { method(object, 0x10) };
    assert_eq!(unsafe { call(object) }, 0);
}

/// Lets go of the object standing for the placed texture `words` at
/// `address`, if one does: the tests that place a texture in memory of
/// their own call it first, as their memory may land where an earlier
/// test's was, with a copy of its own levels, and last, with their memory.
pub(super) fn placed_gone(address: u64, words: &[u32; 14]) {
    let Some(made) = crate::resource::placed::take(address, words) else {
        return;
    };
    let object = std::ptr::with_exposed_provenance_mut::<c_void>(made);
    let call: unsafe extern "system" fn(*mut c_void) -> u32 = unsafe { method(object, 0x10) };
    unsafe { call(object) };
}

/// A texture of `description` placed in title memory of its own: that
/// memory, which outlives the texture, and the texture's object.
fn placed(description: &ResourceDescription) -> (Vec<u8>, *mut c_void) {
    let size = usize::try_from(layout(description).unwrap().size).unwrap();
    let title = vec![0_u8; size + (64 << 10)];
    let base = title
        .as_ptr()
        .expose_provenance()
        .next_multiple_of(64 << 10);
    let mut out = std::ptr::null_mut();
    let made = unsafe {
        create_at(
            std::ptr::null_mut(),
            base as u64,
            &raw const *description,
            0,
            std::ptr::null(),
            &ID3D12Resource::IID,
            &raw mut out,
        )
    };
    assert_eq!(made, S_OK);
    (title, out)
}

/// On the card, spec 07 3.5: a texture placed in title memory and viewed
/// from its third level gets a copy holding the levels from there, 64 by
/// 64 with seven levels. A view from its first level grows it: both slots
/// show the old copy until the new one, with every level, is uploaded,
/// the slot that asked for it taken as not built so draws ask again;
/// and once that submission has run both show the new copy.
#[test]
fn held_levels_grow() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let views = view_heap(4);
    let Some(card) = (unsafe { heap_of(views.expose_provenance()) }) else {
        release(views);
        return;
    };
    let Some(host) = crate::host::host() else {
        return;
    };
    let (title, out) = placed(&texture(256, 256, 9, 28, 9, 0));
    let resource = out.expose_provenance();
    let state = unsafe { Object::<DescriptorHeap>::state(views) };
    let heap: &DescriptorHeap = state;
    let from_third: [u32; 10] = [28, 4, 0x1688, 0, 2, u32::MAX, 0, 0, 0, 0];
    let from_first: [u32; 10] = [28, 4, 0x1688, 0, 0, u32::MAX, 0, 0, 0, 0];
    let null = std::ptr::null_mut();
    unsafe { shader_resource(null, out, &raw const from_third, state.handle(0).unwrap()) };
    rebuild_slot(host, &card, heap, 0, true);
    let (held, _) = unsafe { copy_of(resource, Ask::Peek) }.unwrap();
    let shape = unsafe { held.texture().GetDesc() };
    assert_eq!(held.base(), 2);
    assert_eq!((shape.Width, shape.Height, shape.MipLevels), (64, 64, 7));
    unsafe { shader_resource(null, out, &raw const from_first, state.handle(1).unwrap()) };
    rebuild_slot(host, &card, heap, 1, true);
    let (grown, _) = unsafe { copy_of(resource, Ask::Peek) }.unwrap();
    assert_eq!(grown.base(), 0);
    assert!(grown.is_grown());
    let mut old = card.holding(|copy| Arc::ptr_eq(copy, &held));
    old.sort_unstable();
    assert_eq!(old, [0, 1]);
    assert!(card.built_key(0) != 0);
    assert_eq!(card.built_key(1), 0);
    let mut list = HostList::fresh(host).unwrap();
    assert!(unsafe { ask_upload(&mut list, resource) });
    assert!(list.close().is_ok());
    let run = Run {
        sides: vec![Side {
            host: list,
            uploads: Vec::new(),
        }],
        order: vec![0],
    };
    run.run(host);
    assert!(!grown.is_grown());
    let mut showing = card.holding(|copy| Arc::ptr_eq(copy, &grown));
    showing.sort_unstable();
    assert_eq!(showing, [0, 1]);
    assert!(card.built_key(0) != 0 && card.built_key(1) != 0);
    drop((held, grown, card));
    release(out);
    release(views);
    drop(title);
}

/// On the card, as the reference forgets the levels asked of a copy with
/// it: a texture placed in title memory and viewed from its first level
/// gets a copy with every level; once no slot shows it and it is let go, a
/// view from the third level, as the texture's memory holds by then, gets
/// a copy holding the levels from there, 64 by 64 with seven levels.
#[test]
fn levels_asked_go_with_the_copy() {
    use crate::resource::copies::let_go;
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let views = view_heap(4);
    let Some(card) = (unsafe { heap_of(views.expose_provenance()) }) else {
        release(views);
        return;
    };
    let Some(host) = crate::host::host() else {
        return;
    };
    let (title, out) = placed(&texture(256, 256, 9, 28, 9, 0));
    let resource = out.expose_provenance();
    let state = unsafe { Object::<DescriptorHeap>::state(views) };
    let heap: &DescriptorHeap = state;
    let from_third: [u32; 10] = [28, 4, 0x1688, 0, 2, u32::MAX, 0, 0, 0, 0];
    let from_first: [u32; 10] = [28, 4, 0x1688, 0, 0, u32::MAX, 0, 0, 0, 0];
    let null = std::ptr::null_mut();
    unsafe { shader_resource(null, out, &raw const from_first, state.handle(0).unwrap()) };
    rebuild_slot(host, &card, heap, 0, true);
    let (whole, _) = unsafe { copy_of(resource, Ask::Peek) }.unwrap();
    assert_eq!(whole.base(), 0);
    unsafe { shader_resource(null, null, std::ptr::null(), state.handle(0).unwrap()) };
    rebuild_slot(host, &card, heap, 0, true);
    assert_eq!(
        card.holding(|copy| Arc::ptr_eq(copy, &whole)),
        Vec::<u32>::new()
    );
    assert!(unsafe { let_go(resource, whole) });
    unsafe { shader_resource(null, out, &raw const from_third, state.handle(1).unwrap()) };
    rebuild_slot(host, &card, heap, 1, true);
    let (held, _) = unsafe { copy_of(resource, Ask::Peek) }.unwrap();
    let shape = unsafe { held.texture().GetDesc() };
    assert_eq!(held.base(), 2);
    assert_eq!((shape.Width, shape.Height, shape.MipLevels), (64, 64, 7));
    drop((held, card));
    release(out);
    release(views);
    drop(title);
}

/// On the card: with no room on the card, a draw's copy of a texture
/// placed in title memory and viewed from its first level starts coarse,
/// held from its second level, 1024 by 1024 with eleven levels of a 2048
/// by 2048 texture's twelve; once the card has room, the sweep's growing
/// makes its slot again, which takes it out for a copy with every level,
/// the slot showing the coarse one until that is uploaded and the new one
/// once that submission has run. The room's turn is held throughout, so no
/// submission's sweep reads the card's own figures over the test's or grows
/// the copy first.
#[test]
fn coarse_copies_grow_with_room() {
    use crate::resource::levels::{MOST_GROWN, grow_coarse};
    use crate::resource::room::{has_room, hold, read};
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let _room = hold();
    ravana_sys::probe::install();
    let views = view_heap(4);
    let Some(card) = (unsafe { heap_of(views.expose_provenance()) }) else {
        release(views);
        return;
    };
    let Some(host) = crate::host::host() else {
        return;
    };
    let (title, out) = placed(&texture(2048, 2048, 12, 28, 9, 0));
    let resource = out.expose_provenance();
    let state = unsafe { Object::<DescriptorHeap>::state(views) };
    let heap: &DescriptorHeap = state;
    let from_first: [u32; 10] = [28, 4, 0x1688, 0, 0, u32::MAX, 0, 0, 0, 0];
    let null = std::ptr::null_mut();
    unsafe { shader_resource(null, out, &raw const from_first, state.handle(0).unwrap()) };
    let full = (100_u64 << 30, 1_u64 << 30);
    read(full, full, false);
    assert!(!has_room());
    rebuild_slot(host, &card, heap, 0, true);
    let (coarse, _) = unsafe { copy_of(resource, Ask::Peek) }.unwrap();
    let shape = unsafe { coarse.texture().GetDesc() };
    assert_eq!(coarse.base(), 1);
    assert_eq!(
        (shape.Width, shape.Height, shape.MipLevels),
        (1024, 1024, 11)
    );
    read((0, 0), (0, 0), false);
    assert!(has_room());
    assert!(grow_coarse(host, MOST_GROWN) >= 1);
    let (grown, _) = unsafe { copy_of(resource, Ask::Peek) }.unwrap();
    assert_eq!(grown.base(), 0);
    assert!(grown.is_grown());
    assert_eq!(card.holding(|copy| Arc::ptr_eq(copy, &coarse)), [0]);
    assert_eq!(card.built_key(0), 0);
    let mut list = HostList::fresh(host).unwrap();
    assert!(unsafe { ask_upload(&mut list, resource) });
    assert!(list.close().is_ok());
    submit(host, list);
    assert!(!grown.is_grown());
    assert_eq!(card.holding(|copy| Arc::ptr_eq(copy, &grown)), [0]);
    drop((coarse, grown, card));
    release(out);
    release(views);
    drop(title);
}

/// A copy made small for want of room starts at the first level whose
/// levels take 256 KiB or fewer of the console's layout: a 2048 by 2048
/// texture of four bytes a texel and twelve levels at a level whose bytes
/// from it on fit, the level before not fitting, and at its base when that
/// is coarser; a texture that fits whole, or of one level, starts where it
/// would.
#[test]
fn small_copies_fit_a_quarter_mebibyte() {
    use crate::resource::levels::{SMALL_MOST, small_base};
    let large = texture(2048, 2048, 12, 28, 9, 0);
    let small = small_base(&large, 0);
    let texture_layout = layout(&large).unwrap();
    let plane = &texture_layout.planes[0].layout;
    assert!(small > 0);
    assert!(plane.bytes_from(read_from(plane, small)) <= SMALL_MOST);
    assert!(plane.bytes_from(read_from(plane, small - 1)) > SMALL_MOST);
    assert_eq!(small_base(&large, small + 1), small + 1);
    assert_eq!(small_base(&texture(128, 128, 8, 28, 9, 0), 0), 0);
    assert_eq!(small_base(&texture(2048, 2048, 1, 28, 9, 0), 0), 0);
}

/// On the card, with textures shown never held back: the texture pass
/// takes the slot of a texture placed in title memory while neither the
/// card nor the PC's memory has room and makes it at once, the copy
/// holding the levels from the first whose levels fit 256 KiB and its
/// upload asked of the pass's list, so the slot shows those levels once
/// that submission has run, never the null; once the card has room the
/// sweep's growing makes the slot again with a copy of every level. The
/// room's turn is held throughout, as in [`coarse_copies_grow_with_room`].
#[test]
fn shown_textures_come_small_when_full() {
    use crate::descriptor::write::view_at;
    use crate::draw::heap_pass::{Budget, forget_heap, slot_made, texture_pass};
    use crate::resource::levels::{MOST_GROWN, grow_coarse, small_base};
    use crate::resource::room::{SHOWN_TESTED, has_room, hold, read};
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let _room = hold();
    ravana_sys::probe::install();
    let views = view_heap(4);
    let Some(card) = (unsafe { heap_of(views.expose_provenance()) }) else {
        release(views);
        return;
    };
    let Some(host) = crate::host::host() else {
        return;
    };
    let description = texture(2048, 2048, 12, 28, 9, 0);
    let (title, out) = placed(&description);
    let resource = out.expose_provenance();
    let state = unsafe { Object::<DescriptorHeap>::state(views) };
    let heap: &DescriptorHeap = state;
    forget_heap(heap);
    let from_first: [u32; 10] = [28, 4, 0x1688, 0, 0, u32::MAX, 0, 0, 0, 0];
    let handle = state.handle(0).unwrap();
    unsafe { shader_resource(std::ptr::null_mut(), out, &raw const from_first, handle) };
    slot_made(heap, 0, unsafe { view_at(handle) }.as_ref(), false);
    let full = (100_u64 << 30, 1_u64 << 30);
    read(full, full, true);
    assert!(!has_room());
    SHOWN_TESTED.store(true, Ordering::Relaxed);
    let mut list = HostList::fresh(host).unwrap();
    let budget = Budget {
        milliseconds: 1_000,
        bytes: 1 << 30,
        bake: false,
        frame: false,
    };
    let served = unsafe { texture_pass(host, &mut list, views.expose_provenance(), budget, None) };
    SHOWN_TESTED.store(false, Ordering::Relaxed);
    assert!(served.bytes > 0);
    let (small, _) = unsafe { copy_of(resource, Ask::Peek) }.unwrap();
    assert_eq!(small.base(), small_base(&description, 0));
    assert!(small.base() >= 3);
    assert_eq!(card.holding(|copy| Arc::ptr_eq(copy, &small)), [0]);
    assert!(list.close().is_ok());
    submit(host, list);
    assert!(small.filled());
    read((0, 0), (0, 0), false);
    assert!(has_room());
    assert!(grow_coarse(host, MOST_GROWN) >= 1);
    let (grown, _) = unsafe { copy_of(resource, Ask::Peek) }.unwrap();
    assert_eq!(grown.base(), 0);
    drop((small, grown, card));
    forget_heap(heap);
    release(out);
    release(views);
    drop(title);
}

/// On the card, with the pool's blocks kept under the card's line and
/// full: a draw's copy the blocks cannot take, neither a free piece nor
/// another block, is made from the levels that fit 256 KiB, apart from the
/// blocks, and shown by its slot; once the blocks may take it, the sweep's
/// growing makes the slot again with a copy of every level cut from them.
/// The room's turn is held throughout, as in
/// [`coarse_copies_grow_with_room`].
#[test]
fn budget_copies_come_small_when_blocks_cannot_grow() {
    use crate::resource::levels::{MOST_GROWN, grow_coarse, small_base};
    use crate::resource::pool::{BUDGET_TESTED, FULL_TESTED, pooled};
    use crate::resource::room::{has_room, hold, read};
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let _room = hold();
    ravana_sys::probe::install();
    let views = view_heap(4);
    let Some(card) = (unsafe { heap_of(views.expose_provenance()) }) else {
        release(views);
        return;
    };
    let Some(host) = crate::host::host() else {
        return;
    };
    let description = texture(2048, 2048, 12, 28, 9, 0);
    let (title, out) = placed(&description);
    let resource = out.expose_provenance();
    let state = unsafe { Object::<DescriptorHeap>::state(views) };
    let heap: &DescriptorHeap = state;
    let from_first: [u32; 10] = [28, 4, 0x1688, 0, 0, u32::MAX, 0, 0, 0, 0];
    let null = std::ptr::null_mut();
    unsafe { shader_resource(null, out, &raw const from_first, state.handle(0).unwrap()) };
    read((0, 0), (0, 0), false);
    assert!(has_room());
    BUDGET_TESTED.store(true, Ordering::Relaxed);
    FULL_TESTED.store(true, Ordering::Relaxed);
    rebuild_slot(host, &card, heap, 0, true);
    FULL_TESTED.store(false, Ordering::Relaxed);
    let (small, _) = unsafe { copy_of(resource, Ask::Peek) }.unwrap();
    assert_eq!(small.base(), small_base(&description, 0));
    assert!(small.base() >= 3);
    assert!(!pooled(small.texture()));
    assert_eq!(card.holding(|copy| Arc::ptr_eq(copy, &small)), [0]);
    assert!(grow_coarse(host, MOST_GROWN) >= 1);
    BUDGET_TESTED.store(false, Ordering::Relaxed);
    let (grown, _) = unsafe { copy_of(resource, Ask::Peek) }.unwrap();
    assert_eq!(grown.base(), 0);
    assert!(pooled(grown.texture()));
    drop((small, grown, card));
    release(out);
    release(views);
    drop(title);
}

/// On the card, with textures shown never held back, the room kept for
/// buffer copies stays as it is without the switch, and a texture shown
/// while the card's use with that room stands at its line comes small,
/// from the levels that fit 256 KiB, rather than taking the room.
#[test]
fn shown_textures_leave_the_buffers_room() {
    use crate::memory::card::room_kept;
    use crate::resource::levels::small_base;
    use crate::resource::room::{SHOWN_TESTED, has_room, keep, read};
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let views = view_heap(4);
    let Some(card) = (unsafe { heap_of(views.expose_provenance()) }) else {
        release(views);
        return;
    };
    let Some(host) = crate::host::host() else {
        return;
    };
    let gib = 1_u64 << 30;
    let budget = 7 * gib;
    let kept = room_kept(Some(budget));
    SHOWN_TESTED.store(true, Ordering::Relaxed);
    assert_eq!(room_kept(Some(budget)), kept);
    let description = texture(2048, 2048, 12, 28, 9, 0);
    let (title, out) = placed(&description);
    let resource = out.expose_provenance();
    let state = unsafe { Object::<DescriptorHeap>::state(views) };
    let heap: &DescriptorHeap = state;
    let from_first: [u32; 10] = [28, 4, 0x1688, 0, 0, u32::MAX, 0, 0, 0, 0];
    let null = std::ptr::null_mut();
    unsafe { shader_resource(null, out, &raw const from_first, state.handle(0).unwrap()) };
    read((100 * gib, 6 * gib), (100 * gib, gib), true);
    keep(budget, 4 * gib, gib, 0);
    assert!(!has_room());
    rebuild_slot(host, &card, heap, 0, true);
    SHOWN_TESTED.store(false, Ordering::Relaxed);
    let (small, _) = unsafe { copy_of(resource, Ask::Peek) }.unwrap();
    assert_eq!(small.base(), small_base(&description, 0));
    assert!(small.base() >= 3);
    read((0, 0), (0, 0), false);
    drop((small, card));
    release(out);
    release(views);
    drop(title);
}

/// On the card, the card's account counts the texture pool's blocks, not
/// the copies cut from them: a pooled copy takes from it nothing but the
/// bytes of any block made for it, a copy made apart its own bytes; the
/// totals tell the copies made apart and the card-level textures, and the
/// sweep's live totals every figure of theirs but the card-level
/// textures'.
#[test]
fn card_account_counts_blocks() {
    use crate::resource::copies::{Totals, card_levels, live_totals, totals};
    use crate::resource::room::{accounts, read};
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let gib = 1_u64 << 30;
    read((gib, 100 * gib), (0, 0), false);
    let (pooled_title, pooled) = placed(&texture(256, 256, 9, 28, 9, 0));
    let (copy, _) = unsafe { copy_of(pooled.expose_provenance(), Ask::Make) }.unwrap();
    let grew = accounts()[0].0 - gib;
    assert!(crate::resource::pool::pooled(copy.texture()));
    assert_eq!(grew % (64 << 20), 0);
    let before = totals();
    let (apart_title, apart) = placed(&texture(256, 256, 1, 28, 9, RENDER_TARGET));
    let in_use = accounts()[0].0;
    let (written, _) = unsafe { copy_of(apart.expose_provenance(), Ask::Make) }.unwrap();
    assert_eq!(accounts()[0].0 - in_use, written.bytes());
    assert_eq!(totals().apart.0, before.apart.0 + 1);
    let level = card_levels(host, &texture(256, 256, 9, 28, 9, 0), 2).unwrap();
    let all = totals();
    assert_eq!(all.card_levels.0, before.card_levels.0 + 1);
    assert_eq!(
        live_totals(),
        Totals {
            card_levels: (0, 0),
            card_levels_apart: (0, 0),
            ..all
        }
    );
    read((0, 0), (0, 0), false);
    drop((copy, written, level));
    release(pooled);
    release(apart);
    drop((pooled_title, apart_title));
}

/// On the card: the card levels of a small texture, cut on 4 KiB from the
/// blocks of such textures where the card allows it, count the bytes they
/// took there, a quarter of the 64 KiB the default placement takes; with
/// small placement off they count the default placement's.
#[test]
fn small_card_levels_count_what_they_take() {
    use crate::resource::copies::card_levels;
    use crate::resource::pool::SMALL_OFF_TESTED;
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let shape = texture(64, 64, 1, 28, 9, 0);
    let small = card_levels(host, &shape, 0).unwrap();
    let placed = unsafe { small.texture().GetDesc() };
    let taken = unsafe { host.device().GetResourceAllocationInfo(0, &[placed]) }.SizeInBytes;
    assert_eq!(small.bytes(), taken);
    if placed.Alignment == 4 << 10 {
        assert_eq!(small.bytes(), 16 << 10);
    }
    SMALL_OFF_TESTED.store(true, Ordering::Relaxed);
    let plain = card_levels(host, &shape, 0).unwrap();
    SMALL_OFF_TESTED.store(false, Ordering::Relaxed);
    assert_eq!(plain.bytes(), 64 << 10);
    drop((small, plain));
}

/// On the card, with blocks given back past the card's line: a block only
/// an idle copy holds comes back, its copy let go so its texture is made
/// again at its next use, while a copy a slot shows is never let go and its
/// block stays.
#[test]
fn idle_blocks_come_back_past_the_line() {
    use crate::resource::pool::{FRESH_TESTED, GIVE_BACK_TESTED, given_back, sweep};
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let views = view_heap(4);
    let Some(card) = (unsafe { heap_of(views.expose_provenance()) }) else {
        release(views);
        return;
    };
    let Some(host) = crate::host::host() else {
        return;
    };
    let description = texture(256, 256, 9, 28, 9, 0);
    let (idle_title, idle) = placed(&description);
    let (shown_title, shown) = placed(&description);
    let state = unsafe { Object::<DescriptorHeap>::state(views) };
    let heap: &DescriptorHeap = state;
    let from_first: [u32; 10] = [28, 4, 0x1688, 0, 0, u32::MAX, 0, 0, 0, 0];
    let null = std::ptr::null_mut();
    unsafe { shader_resource(null, shown, &raw const from_first, state.handle(0).unwrap()) };
    FRESH_TESTED.store(true, Ordering::Relaxed);
    let (copy, _) = unsafe { copy_of(idle.expose_provenance(), Ask::Make) }.unwrap();
    rebuild_slot(host, &card, heap, 0, true);
    FRESH_TESTED.store(false, Ordering::Relaxed);
    drop(copy);
    let (copy, _) = unsafe { copy_of(shown.expose_provenance(), Ask::Peek) }.unwrap();
    let shown_copy = Arc::downgrade(&copy);
    drop(copy);
    let before = given_back();
    GIVE_BACK_TESTED.store(true, Ordering::Relaxed);
    let gib = 1_u64 << 30;
    sweep(Some((100 * gib, 7 * gib)), false);
    GIVE_BACK_TESTED.store(false, Ordering::Relaxed);
    assert!(unsafe { copy_of(idle.expose_provenance(), Ask::Peek) }.is_none());
    let after = given_back();
    assert!(after.0 > before.0 && after.1 > before.1);
    let kept = shown_copy.upgrade().unwrap();
    assert_eq!(card.holding(|copy| Arc::ptr_eq(copy, &kept)), [0]);
    drop((kept, card));
    release(idle);
    release(shown);
    release(views);
    drop((idle_title, shown_title));
}

/// On the card, with the pool kept to the card's line and the card past
/// it: a texture that finds no free piece, the card levels of a streamed
/// texture or a copy made small for want of room, has a block made for it
/// all the same and is cut from it, never made apart, each such block
/// counted.
#[test]
fn past_line_textures_take_a_block_all_the_same() {
    use crate::resource::copies::card_levels;
    use crate::resource::levels::small_base;
    use crate::resource::pool::{BUDGET_TESTED, FRESH_TESTED, made_past_line, pooled};
    use crate::resource::room::read;
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let gib = 1_u64 << 30;
    read((100 * gib, gib), (0, 0), false);
    let description = texture(2048, 2048, 12, 28, 9, 0);
    let (title, out) = placed(&description);
    BUDGET_TESTED.store(true, Ordering::Relaxed);
    FRESH_TESTED.store(true, Ordering::Relaxed);
    let before = made_past_line();
    let level = card_levels(host, &texture(256, 256, 9, 28, 9, 0), 0).unwrap();
    let (copy, _) = unsafe { copy_of(out.expose_provenance(), Ask::Make) }.unwrap();
    FRESH_TESTED.store(false, Ordering::Relaxed);
    BUDGET_TESTED.store(false, Ordering::Relaxed);
    read((0, 0), (0, 0), false);
    assert!(pooled(level.texture()));
    assert!(made_past_line() >= before + 2);
    assert_eq!(copy.base(), small_base(&description, 0));
    assert!(pooled(copy.texture()));
    drop((level, copy));
    release(out);
    drop(title);
}

/// On the card, spec 07 3.5 as the spec keeps what the card wrote: a copy
/// holding the levels from the third that the card wrote is not grown for
/// a view from the first level, as the copy made in its place would be
/// filled from title memory over the card's writes; the texture keeps it.
#[test]
fn written_held_levels_stay() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let views = view_heap(4);
    let Some(card) = (unsafe { heap_of(views.expose_provenance()) }) else {
        release(views);
        return;
    };
    let Some(host) = crate::host::host() else {
        return;
    };
    let (title, out) = placed(&texture(256, 256, 9, 28, 9, 0));
    let resource = out.expose_provenance();
    let state = unsafe { Object::<DescriptorHeap>::state(views) };
    let heap: &DescriptorHeap = state;
    let from_third: [u32; 10] = [28, 4, 0x1688, 0, 2, u32::MAX, 0, 0, 0, 0];
    let from_first: [u32; 10] = [28, 4, 0x1688, 0, 0, u32::MAX, 0, 0, 0, 0];
    let null = std::ptr::null_mut();
    unsafe { shader_resource(null, out, &raw const from_third, state.handle(0).unwrap()) };
    rebuild_slot(host, &card, heap, 0, true);
    let (held, _) = unsafe { copy_of(resource, Ask::Peek) }.unwrap();
    assert_eq!(held.base(), 2);
    held.mark_written();
    unsafe { shader_resource(null, out, &raw const from_first, state.handle(1).unwrap()) };
    rebuild_slot(host, &card, heap, 1, true);
    let (kept, _) = unsafe { copy_of(resource, Ask::Peek) }.unwrap();
    assert!(Arc::ptr_eq(&kept, &held) && !kept.is_grown());
    drop((held, kept, card));
    release(out);
    release(views);
    drop(title);
}

/// The bytes of PC slot `slot` of `card`, `size` of them; none where the
/// card's heap cannot be read.
fn slot_bytes(card: &PcHeap, slot: u32, size: usize) -> Option<Vec<u8>> {
    let mut bytes = vec![0_u8; size];
    ravana_sys::safe::read(card.cpu(slot).ptr, &mut bytes).then_some(bytes)
}

/// What slot 1 of `card` shows and whether it holds `held` and `grown`,
/// looked at under its gate.
type Seen = (Vec<u8>, bool, bool);

/// Runs `list`, closed, alone in a submission.
fn submit(host: &crate::host::Host, list: HostList) {
    Run {
        sides: vec![Side {
            host: list,
            uploads: Vec::new(),
        }],
        order: vec![0],
    }
    .run(host);
}

/// Two threads making again every slot of `card` that holds `held` or
/// `grown`, looking at slot 1 after each turn; once each has seen the
/// slots made 40 times over, a submission uploads the title texture at
/// `resource`, `grown` its copy, and submissions follow until that copy
/// is filled and its slots settled, then 40 more turns are seen. What the
/// threads saw.
fn race(
    host: &crate::host::Host,
    card: &PcHeap,
    (held, grown): (&Arc<PcTexture>, &Arc<PcTexture>),
    resource: usize,
    size: usize,
) -> Vec<Seen> {
    let ours = |copy: &Arc<PcTexture>| Arc::ptr_eq(copy, held) || Arc::ptr_eq(copy, grown);
    let look = || {
        let _gate = card.gate(1);
        let holds =
            |copy: &Arc<PcTexture>| card.holding(|kept| Arc::ptr_eq(kept, copy)).contains(&1);
        (
            slot_bytes(card, 1, size).unwrap_or_default(),
            holds(held),
            holds(grown),
        )
    };
    let turns = AtomicUsize::new(0);
    let stop = AtomicBool::new(false);
    let reached = |count: usize| {
        let deadline = Instant::now() + Duration::from_secs(30);
        while turns.load(Ordering::Acquire) < count {
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::yield_now();
        }
        true
    };
    std::thread::scope(|scope| {
        let racers: Vec<_> = (0..2)
            .map(|_| {
                scope.spawn(|| {
                    let mut seen = Vec::new();
                    while !stop.load(Ordering::Acquire) {
                        remake_holding(host, ours);
                        seen.push(look());
                        turns.fetch_add(1, Ordering::AcqRel);
                    }
                    seen
                })
            })
            .collect();
        let before = reached(40);
        let mut list = HostList::fresh(host).unwrap();
        assert!(unsafe { ask_upload(&mut list, resource) });
        assert!(list.close().is_ok());
        submit(host, list);
        for _ in 0..8 {
            if !grown.is_grown() {
                break;
            }
            let mut list = HostList::fresh(host).unwrap();
            assert!(list.close().is_ok());
            submit(host, list);
        }
        let after = reached(turns.load(Ordering::Acquire) + 40);
        stop.store(true, Ordering::Release);
        let seen = racers
            .into_iter()
            .flat_map(|racer| racer.join().unwrap())
            .collect();
        assert!(before && after);
        seen
    })
}

/// On the card, spec 07 3.5 and spec 05 3.12 step 7.6: two threads make
/// one slot again and again over a texture whose grown copy waits to be
/// filled, while a submission fills it and its settle gives the replaced
/// copy up. Looked at under the slot's gate after each turn, the slot
/// always holds the copy its view shows: the replaced one while its
/// descriptor matches a slot made over that copy from the same record, the
/// grown one while it matches a slot made over the grown copy afterwards.
/// Both are seen, and the grown one is what the slot holds and shows last.
#[test]
fn slots_hold_what_they_show() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    let views = view_heap(4);
    let Some(card) = (unsafe { heap_of(views.expose_provenance()) }) else {
        release(views);
        return;
    };
    let Some(host) = crate::host::host() else {
        return;
    };
    let size = unsafe {
        host.device()
            .GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV)
    };
    let size = usize::try_from(size).unwrap();
    let (title, out) = placed(&texture(256, 256, 9, 28, 9, 0));
    let resource = out.expose_provenance();
    let state = unsafe { Object::<DescriptorHeap>::state(views) };
    let heap: &DescriptorHeap = state;
    let from_third: [u32; 10] = [28, 4, 0x1688, 0, 2, u32::MAX, 0, 0, 0, 0];
    let from_first: [u32; 10] = [28, 4, 0x1688, 0, 0, u32::MAX, 0, 0, 0, 0];
    let made = |slot: u32, words: &[u32; 10]| {
        let at = state.handle(slot).unwrap();
        unsafe { shader_resource(std::ptr::null_mut(), out, &raw const *words, at) };
        rebuild_slot(host, &card, heap, slot, true);
        slot_bytes(&card, slot, size)
    };
    made(0, &from_third);
    let (held, _) = unsafe { copy_of(resource, Ask::Peek) }.unwrap();
    made(1, &from_first);
    let (grown, _) = unsafe { copy_of(resource, Ask::Peek) }.unwrap();
    assert!(grown.is_grown());
    let replaced_view = made(2, &from_first).unwrap();
    let seen = race(host, &card, (&held, &grown), resource, size);
    assert!(!grown.is_grown());
    let grown_view = made(3, &from_first).unwrap();
    assert_ne!(replaced_view, grown_view);
    for (shown, holds_held, holds_grown) in &seen {
        let replaced = *shown == replaced_view && *holds_held && !*holds_grown;
        let filled = *shown == grown_view && *holds_grown && !*holds_held;
        assert!(replaced || filled);
    }
    assert!(seen.iter().any(|(shown, _, _)| *shown == replaced_view));
    assert!(seen.iter().any(|(shown, _, _)| *shown == grown_view));
    let holds = |copy: &Arc<PcTexture>| card.holding(|kept| Arc::ptr_eq(kept, copy));
    assert_eq!(slot_bytes(&card, 1, size), Some(grown_view));
    assert!(holds(&grown).contains(&1) && !holds(&held).contains(&1));
    drop((held, grown, card));
    release(out);
    release(views);
    drop(title);
}

/// On the card, spec 05 2.13 and 07 3.5: a placed view the title writes
/// from the third level of a texture of 256 by 256 texels and nine levels
/// notes that level for the texture's memory, so a copy made of it before
/// any view of it is made holds the levels from there, 64 by 64 with
/// seven levels.
#[test]
fn copies_start_at_the_level_the_heaps_view() {
    use crate::descriptor::view::TitleView;
    use crate::draw::heap_pass::{first_viewed, forget_heap, slot_made};
    use crate::resource::placed::placed_texture;
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let views = view_heap(4);
    if crate::host::host().is_none() {
        release(views);
        return;
    }
    let description = texture(256, 256, 9, 28, 9, 0);
    let size = usize::try_from(layout(&description).unwrap().size).unwrap();
    let title = vec![0_u8; size + (64 << 10)];
    let base = title
        .as_ptr()
        .expose_provenance()
        .next_multiple_of(64 << 10) as u64;
    let mut resource = [0_u32; 14];
    resource[..12].copy_from_slice(&[3, 0, 0, 0, 256, 0, 256, 1 | 9 << 16, 28, 1, 0, 0x109]);
    let mut view = [0_u32; 16];
    view[..6].copy_from_slice(&[28, 4, 0x1688, 0, 2, u32::MAX]);
    view[10] = u32::try_from(base & 0xFFFF_FFFF).unwrap();
    view[11] = u32::try_from(base >> 32).unwrap();
    let heap = unsafe { Object::<DescriptorHeap>::state(views) };
    forget_heap(heap);
    placed_gone(base, &resource);
    let written = TitleView::Placed {
        unordered: false,
        resource,
        view,
    };
    slot_made(heap, 0, Some(&written), false);
    assert_eq!(first_viewed(base), Some(2));
    let object = placed_texture(base, &resource).unwrap();
    let (copy, _) = unsafe { copy_of(object, Ask::Make) }.unwrap();
    let shape = unsafe { copy.texture().GetDesc() };
    assert_eq!(copy.base(), 2);
    assert_eq!((shape.Width, shape.Height, shape.MipLevels), (64, 64, 7));
    drop(copy);
    forget_heap(heap);
    release(views);
    placed_gone(base, &resource);
    drop(title);
}

/// On the card, with levels by views: a texture placed in title memory
/// that every slot of a view heap views from its third level has its copy
/// made from there even after another view asked for its first level;
/// and a copy holding every level, older than a second, is made again
/// from the third level once the slots view no lower one, the whole one
/// kept beside it for the views that show it until then. Each step views
/// the textures from a heap of its own, the one before let go with its
/// views.
#[test]
fn copies_follow_the_levels_the_heaps_view() {
    use crate::descriptor::view::TitleView;
    use crate::draw::heap_pass::slot_made;
    use crate::resource::copies::{replaced_of, want_level};
    use crate::resource::placed::placed_texture;
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let views = view_heap(4);
    if crate::host::host().is_none() {
        release(views);
        return;
    }
    let description = texture(256, 256, 9, 28, 9, 0);
    let size = usize::try_from(layout(&description).unwrap().size).unwrap();
    let apart = (size as u64).next_multiple_of(64 << 10);
    let title = vec![0_u8; 2 * size + (192 << 10)];
    let base = title
        .as_ptr()
        .expose_provenance()
        .next_multiple_of(64 << 10) as u64;
    let mut resource = [0_u32; 14];
    resource[..12].copy_from_slice(&[3, 0, 0, 0, 256, 0, 256, 1 | 9 << 16, 28, 1, 0, 0x109]);
    let viewing = |at: u64, first: u32| {
        let mut view = [0_u32; 16];
        view[..6].copy_from_slice(&[28, 4, 0x1688, 0, first, u32::MAX]);
        view[10] = u32::try_from(at & 0xFFFF_FFFF).unwrap();
        view[11] = u32::try_from(at >> 32).unwrap();
        TitleView::Placed {
            unordered: false,
            resource,
            view,
        }
    };
    let viewed = |views: *mut c_void, slot: u32, view: &TitleView| {
        let heap = unsafe { Object::<DescriptorHeap>::state(views) };
        slot_made(heap, slot, Some(view), false);
    };
    let at = base + apart;
    placed_gone(base, &resource);
    placed_gone(at, &resource);
    viewed(views, 0, &viewing(base, 2));
    let object = placed_texture(base, &resource).unwrap();
    assert!(unsafe { want_level(object, 0) }.is_none());
    let (copy, _) = unsafe { copy_of(object, Ask::Make) }.unwrap();
    assert_eq!(copy.base(), 2);
    drop(copy);
    release(views);
    let views = view_heap(4);
    viewed(views, 1, &viewing(at, 0));
    let object = placed_texture(at, &resource).unwrap();
    let (whole, _) = unsafe { copy_of(object, Ask::Make) }.unwrap();
    assert_eq!(whole.base(), 0);
    std::thread::sleep(Duration::from_millis(1100));
    release(views);
    let views = view_heap(4);
    viewed(views, 2, &viewing(at, 2));
    let taken = unsafe { want_level(object, 2) }.unwrap();
    assert!(Arc::ptr_eq(&taken, &whole));
    assert!(unsafe { replaced_of(object) }.is_some_and(|kept| Arc::ptr_eq(&kept, &whole)));
    let (held, _) = unsafe { copy_of(object, Ask::Make) }.unwrap();
    assert_eq!(held.base(), 2);
    drop((held, taken, whole));
    release(views);
    placed_gone(base, &resource);
    placed_gone(at, &resource);
    drop(title);
}

/// The first base whose memory is there: a texture's levels lie from its
/// start smallest first, so memory there up to the end of the base its
/// fourth level takes gives that base from level 0, a base asked above it
/// gives the base asked once all is there, and memory with nothing there
/// gives none.
#[test]
fn first_levels_there() {
    use crate::resource::copies::held_bytes;
    use crate::resource::levels::first_there;
    let description = texture(256, 256, 9, 28, 9, 0);
    let laid = layout(&description).unwrap();
    let ends: Vec<u64> = (0..9).map(|level| held_bytes(&laid, level)).collect();
    assert!(ends.windows(2).all(|pair| pair[0] >= pair[1]));
    let coarse = base_level(&description, 3);
    assert!(coarse > 1);
    let gap = held_bytes(&laid, coarse);
    let there = |bytes: u64| bytes <= gap;
    assert_eq!(first_there(&description, &laid, 0, there), Some(coarse));
    assert_eq!(first_there(&description, &laid, 1, |_| true), Some(1));
    assert_eq!(first_there(&description, &laid, 0, |_| true), Some(0));
    assert_eq!(first_there(&description, &laid, 0, |_| false), None);
}

/// Title memory of `size` bytes reserved, the first `there` of them, if
/// any, committed and written with 9s, and a texture of `description` created
/// at its start: the memory and the texture's object.
fn partly_mapped(
    description: &ResourceDescription,
    size: usize,
    there: usize,
) -> (*mut c_void, *mut c_void) {
    use windows::Win32::System::Memory::{
        MEM_COMMIT, MEM_RESERVE, PAGE_NOACCESS, PAGE_READWRITE, VirtualAlloc,
    };
    let memory = unsafe { VirtualAlloc(None, size, MEM_RESERVE, PAGE_NOACCESS) };
    assert!(!memory.is_null());
    if there > 0 {
        assert!(
            !unsafe { VirtualAlloc(Some(memory), there, MEM_COMMIT, PAGE_READWRITE) }.is_null()
        );
        unsafe { memory.cast::<u8>().write_bytes(9, there) };
    }
    let mut out = std::ptr::null_mut();
    let made = unsafe {
        create_at(
            std::ptr::null_mut(),
            memory.addr() as u64,
            &raw const *description,
            0,
            std::ptr::null(),
            &ID3D12Resource::IID,
            &raw mut out,
        )
    };
    assert_eq!(made, S_OK);
    (memory, out)
}

/// On the card, as the console shows a texture's coarser levels while the
/// finer ones stream in: a texture placed in memory of which only its
/// smaller levels' pages are mapped, viewed from its first level, gets a
/// copy from the first level whose memory, with every level after it, is
/// there, filled whole, never with zeros for the missing pages. Once the
/// rest is mapped and written the sweep grows it: the slot keeps showing
/// the coarse copy until the copy with every level is filled, then shows
/// that one.
#[test]
fn copies_hold_the_levels_there() {
    use crate::resource::copies::held_bytes;
    use crate::resource::levels::{MOST_LOOKED, grow_floored};
    use windows::Win32::System::Memory::{
        MEM_COMMIT, MEM_RELEASE, PAGE_READWRITE, VirtualAlloc, VirtualFree,
    };
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    let views = view_heap(4);
    let Some(card) = (unsafe { heap_of(views.expose_provenance()) }) else {
        release(views);
        return;
    };
    let Some(host) = crate::host::host() else {
        return;
    };
    let description = texture(256, 256, 9, 28, 9, 0);
    let laid = layout(&description).unwrap();
    let size = usize::try_from(laid.size).unwrap();
    let coarse = base_level(&description, 3);
    let there = usize::try_from(held_bytes(&laid, coarse))
        .unwrap()
        .next_multiple_of(4096);
    assert!(there < usize::try_from(held_bytes(&laid, coarse - 1)).unwrap());
    let (memory, out) = partly_mapped(&description, size, there);
    let resource = out.expose_provenance();
    let state = unsafe { Object::<DescriptorHeap>::state(views) };
    let heap: &DescriptorHeap = state;
    let from_first: [u32; 10] = [28, 4, 0x1688, 0, 0, u32::MAX, 0, 0, 0, 0];
    let null = std::ptr::null_mut();
    unsafe { shader_resource(null, out, &raw const from_first, state.handle(0).unwrap()) };
    rebuild_slot(host, &card, heap, 0, true);
    let (held, _) = unsafe { copy_of(resource, Ask::Peek) }.unwrap();
    assert_eq!(held.base(), coarse);
    let mut list = HostList::fresh(host).unwrap();
    assert!(unsafe { ask_upload(&mut list, resource) });
    assert!(list.close().is_ok());
    submit(host, list);
    assert!(held.filled());
    assert_eq!(grow_floored(host, MOST_LOOKED), 0);
    assert!(!unsafe { VirtualAlloc(Some(memory), size, MEM_COMMIT, PAGE_READWRITE) }.is_null());
    unsafe { memory.cast::<u8>().write_bytes(7, size) };
    assert!(grow_floored(host, MOST_LOOKED) >= 1);
    let (grown, _) = unsafe { copy_of(resource, Ask::Peek) }.unwrap();
    assert_eq!(grown.base(), 0);
    assert!(grown.is_grown());
    assert_eq!(card.holding(|copy| Arc::ptr_eq(copy, &held)), [0]);
    let mut list = HostList::fresh(host).unwrap();
    assert!(unsafe { ask_upload(&mut list, resource) });
    assert!(list.close().is_ok());
    submit(host, list);
    assert!(grown.filled() && !grown.is_grown());
    assert_eq!(card.holding(|copy| Arc::ptr_eq(copy, &grown)), [0]);
    drop((held, grown, card));
    release(out);
    release(views);
    unsafe { VirtualFree(memory, 0, MEM_RELEASE) }.unwrap();
}

/// On the card: a copy no upload filled whose read finds the memory of its
/// finer levels gone is left out, nothing staged with zeros, and its next
/// asking makes a copy from the first level whose memory is all there;
/// that copy is filled whole.
#[test]
fn unfilled_copies_go_coarse() {
    use crate::resource::copies::{held_bytes, staged, want_level};
    use windows::Win32::System::Memory::{MEM_DECOMMIT, MEM_RELEASE, VirtualFree};
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let description = texture(256, 256, 9, 28, 9, 0);
    let laid = layout(&description).unwrap();
    let size = usize::try_from(laid.size).unwrap();
    let coarse = base_level(&description, 3);
    let there = usize::try_from(held_bytes(&laid, coarse))
        .unwrap()
        .next_multiple_of(4096);
    let (memory, out) = partly_mapped(&description, size, size);
    let resource = out.expose_provenance();
    assert!(unsafe { want_level(resource, 0) }.is_none());
    let (whole, _) = unsafe { copy_of(resource, Ask::Make) }.unwrap();
    assert_eq!(whole.base(), 0);
    let rest = memory.wrapping_byte_add(there);
    unsafe { VirtualFree(rest, size - there, MEM_DECOMMIT) }.unwrap();
    let mut list = HostList::fresh(host).unwrap();
    assert!(unsafe { ask_upload(&mut list, resource) });
    let upload = list.uploads()[0].clone();
    drop(list);
    assert!(staged(host, &upload).is_none());
    assert!(!whole.filled());
    assert_eq!(whole.coarser(), Some(coarse));
    drop(upload);
    let (held, _) = unsafe { copy_of(resource, Ask::Make) }.unwrap();
    assert!(!Arc::ptr_eq(&held, &whole));
    assert_eq!(held.base(), coarse);
    let mut list = HostList::fresh(host).unwrap();
    assert!(unsafe { ask_upload(&mut list, resource) });
    let upload = list.uploads()[0].clone();
    drop(list);
    assert!(staged(host, &upload).is_some());
    drop((upload, held, whole));
    release(out);
    unsafe { VirtualFree(memory, 0, MEM_RELEASE) }.unwrap();
}

/// The blanks of copies before their first upload: mid grey with cover
/// just under a half for colour formats with cover, a flat normal's halves
/// for two channels, zeros for floats; a BC7 block in mode 6 with its
/// endpoints grey and that cover.
#[test]
fn blanks_are_neutral() {
    use crate::resource::copies::blank_of;
    assert_eq!(blank_of(28), [0x80, 0x80, 0x80, 0x7F]);
    assert_eq!(blank_of(88), [0x80, 0x80, 0x80, 0xFF]);
    assert_eq!(
        blank_of(83),
        [0x80, 0x80, 0, 0, 0, 0, 0, 0, 0x80, 0x80, 0, 0, 0, 0, 0, 0]
    );
    assert_eq!(blank_of(10), [0]);
    let bake = crate::resource::copies::bake_blank_of;
    assert_eq!(bake(83), blank_of(83));
    assert_eq!(bake(28), [0]);
    assert_eq!(bake(98), [0]);
    let bc1 = blank_of(71);
    assert!(u16::from_le_bytes([bc1[0], bc1[1]]) > u16::from_le_bytes([bc1[2], bc1[3]]));
    let bc7 = u128::from_le_bytes(blank_of(98).try_into().unwrap());
    assert_eq!(bc7 & 0x7F, 0x40);
    assert_eq!((bc7 >> 7) & 0x7F, 0x40);
    assert_eq!((bc7 >> 49) & 0x7F, 0x3F);
    assert_eq!(bc7 >> 65, 0);
}

/// On the card, at a cut, when the memory of no level of a texture is
/// mapped yet: its copy starts at its coarsest level, a draw's lead-in
/// records that copy's blank once, so the draw reads a neutral surface
/// rather than black, and the copy stays unfilled; once the smallest
/// levels' memory is mapped the copy is filled from it.
#[test]
fn unmapped_textures_read_blank_then_fill() {
    use crate::resource::copies::blanked_count;
    use crate::resource::levels::coarsest;
    use windows::Win32::System::Memory::{
        MEM_COMMIT, MEM_RELEASE, PAGE_READWRITE, VirtualAlloc, VirtualFree,
    };
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let description = texture(256, 256, 9, 28, 9, 0);
    let laid = layout(&description).unwrap();
    let size = usize::try_from(laid.size).unwrap();
    let (memory, out) = partly_mapped(&description, size, 0);
    let resource = out.expose_provenance();
    assert!(unsafe { crate::resource::copies::want_level(resource, 0) }.is_none());
    let (held, _) = unsafe { copy_of(resource, Ask::Make) }.unwrap();
    let coarse = coarsest(&description);
    assert_eq!(held.base(), coarse);
    let blanked = blanked_count();
    let mut list = HostList::fresh(host).unwrap();
    assert!(unsafe { ask_upload(&mut list, resource) });
    assert!(list.close().is_ok());
    submit(host, list);
    assert!(!held.filled());
    assert_eq!(blanked_count(), blanked + 1);
    assert_eq!(held.uploads(), 1);
    let tail = usize::try_from(crate::resource::copies::held_bytes(&laid, coarse))
        .unwrap()
        .next_multiple_of(4096);
    assert!(!unsafe { VirtualAlloc(Some(memory), tail, MEM_COMMIT, PAGE_READWRITE) }.is_null());
    unsafe { memory.cast::<u8>().write_bytes(5, tail) };
    let mut list = HostList::fresh(host).unwrap();
    assert!(unsafe { ask_upload(&mut list, resource) });
    assert!(list.close().is_ok());
    submit(host, list);
    assert!(held.filled());
    assert_eq!(blanked_count(), blanked + 1);
    drop(held);
    release(out);
    unsafe { VirtualFree(memory, 0, MEM_RELEASE) }.unwrap();
}

/// On the card: a copy no upload filled whose memory went away whole is
/// left out; once only its smallest levels' memory comes back, the next
/// look notes the coarser level there without reading the rest, and the
/// next asking makes a copy from there.
#[test]
fn unfilled_copies_take_the_first_levels_mapped() {
    use crate::resource::copies::{held_bytes, staged};
    use crate::resource::levels::coarsest;
    use windows::Win32::System::Memory::{
        MEM_COMMIT, MEM_DECOMMIT, MEM_RELEASE, PAGE_READWRITE, VirtualAlloc, VirtualFree,
    };
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let description = texture(256, 256, 9, 28, 9, 0);
    let laid = layout(&description).unwrap();
    let size = usize::try_from(laid.size).unwrap();
    let (memory, out) = partly_mapped(&description, size, size);
    let resource = out.expose_provenance();
    assert!(unsafe { crate::resource::copies::want_level(resource, 0) }.is_none());
    let (whole, _) = unsafe { copy_of(resource, Ask::Make) }.unwrap();
    assert_eq!(whole.base(), 0);
    unsafe { VirtualFree(memory, size, MEM_DECOMMIT) }.unwrap();
    let mut list = HostList::fresh(host).unwrap();
    assert!(unsafe { ask_upload(&mut list, resource) });
    let upload = list.uploads()[0].clone();
    drop(list);
    assert!(staged(host, &upload).is_none());
    assert_eq!(whole.coarser(), None);
    let coarse = coarsest(&description);
    let tail = usize::try_from(held_bytes(&laid, coarse))
        .unwrap()
        .next_multiple_of(4096);
    assert!(!unsafe { VirtualAlloc(Some(memory), tail, MEM_COMMIT, PAGE_READWRITE) }.is_null());
    assert!(staged(host, &upload).is_none());
    assert_eq!(whole.coarser(), Some(coarse));
    drop(upload);
    let (held, _) = unsafe { copy_of(resource, Ask::Make) }.unwrap();
    assert_eq!(held.base(), coarse);
    drop((held, whole));
    release(out);
    unsafe { VirtualFree(memory, 0, MEM_RELEASE) }.unwrap();
}

/// On the card, as a bake keeps what it makes of its sources for the run:
/// with no room on the card a texture viewed from its first level gets a
/// copy coarse for room, which its views keep while there is none rather
/// than making another as coarse; a bake's view of it takes it out for one
/// with every level, whatever the room.
#[test]
fn bakes_read_every_level() {
    use crate::resource::copies::exact_levels;
    use crate::resource::room::{has_room, read};
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let views = view_heap(4);
    let Some(card) = (unsafe { heap_of(views.expose_provenance()) }) else {
        release(views);
        return;
    };
    let Some(host) = crate::host::host() else {
        return;
    };
    let (title, out) = placed(&texture(2048, 2048, 12, 28, 9, 0));
    let resource = out.expose_provenance();
    let state = unsafe { Object::<DescriptorHeap>::state(views) };
    let heap: &DescriptorHeap = state;
    let from_first: [u32; 10] = [28, 4, 0x1688, 0, 0, u32::MAX, 0, 0, 0, 0];
    let null = std::ptr::null_mut();
    unsafe { shader_resource(null, out, &raw const from_first, state.handle(0).unwrap()) };
    let full = (100_u64 << 30, 1_u64 << 30);
    read(full, full, false);
    assert!(!has_room());
    rebuild_slot(host, &card, heap, 0, true);
    let (coarse, _) = unsafe { copy_of(resource, Ask::Peek) }.unwrap();
    assert_eq!(coarse.base(), 1);
    rebuild_slot(host, &card, heap, 0, true);
    let (kept, _) = unsafe { copy_of(resource, Ask::Peek) }.unwrap();
    assert!(Arc::ptr_eq(&kept, &coarse));
    exact_levels(|| crate::descriptor::pc::remake_slot(host, &card, heap, 0, true));
    let (exact, _) = unsafe { copy_of(resource, Ask::Peek) }.unwrap();
    assert_eq!(exact.base(), 0);
    read((0, 0), (0, 0), false);
    drop((coarse, kept, exact, card));
    release(out);
    release(views);
    drop(title);
}

/// On the card, as a slot is held only for the same texture: a slot
/// showing a filled texture, rewritten with a view of another texture of
/// the same description placed in memory none of which is mapped yet,
/// shows the new texture's copy at once, never the old texture in its
/// place; once that copy is filled it shows it filled.
#[test]
fn slots_hold_only_the_same_texture() {
    use crate::descriptor::standin::swap;
    use crate::descriptor::write::placed_resource;
    use crate::resource::placed::placed_texture;
    use windows::Win32::System::Memory::{
        MEM_COMMIT, MEM_RELEASE, PAGE_READWRITE, VirtualAlloc, VirtualFree,
    };
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    let views = view_heap(4);
    let Some(card) = (unsafe { heap_of(views.expose_provenance()) }) else {
        release(views);
        return;
    };
    let Some(host) = crate::host::host() else {
        return;
    };
    let description = texture(256, 256, 9, 28, 9, 0);
    let size = usize::try_from(layout(&description).unwrap().size).unwrap();
    let title = vec![3_u8; size + (64 << 10)];
    let first = title
        .as_ptr()
        .expose_provenance()
        .next_multiple_of(64 << 10) as u64;
    let (memory, object) = partly_mapped(&description, size, 0);
    let second = memory.addr() as u64;
    let mut resource = [0_u32; 14];
    resource[..12].copy_from_slice(&[3, 0, 0, 0, 256, 0, 256, 1 | 9 << 16, 28, 1, 0, 0x109]);
    let viewing = |at: u64| {
        let mut view = [0_u32; 16];
        view[..6].copy_from_slice(&[28, 4, 0x1688, 0, 0, u32::MAX]);
        view[10] = u32::try_from(at & 0xFFFF_FFFF).unwrap();
        view[11] = u32::try_from(at >> 32).unwrap();
        view
    };
    let state = unsafe { Object::<DescriptorHeap>::state(views) };
    let heap: &DescriptorHeap = state;
    let handle = state.handle(0).unwrap();
    let null = std::ptr::null_mut();
    placed_gone(first, &resource);
    placed_gone(second, &resource);
    let view = viewing(first);
    unsafe { placed_resource(null, &raw const resource, &raw const view, handle) };
    rebuild_slot(host, &card, heap, 0, true);
    let shown = placed_texture(first, &resource).unwrap();
    let (old, _) = unsafe { copy_of(shown, Ask::Peek) }.unwrap();
    let mut list = HostList::fresh(host).unwrap();
    assert!(unsafe { ask_upload(&mut list, shown) });
    assert!(list.close().is_ok());
    submit(host, list);
    assert!(old.filled());
    let view = viewing(second);
    unsafe { placed_resource(null, &raw const resource, &raw const view, handle) };
    rebuild_slot(host, &card, heap, 0, true);
    let moved = placed_texture(second, &resource).unwrap();
    let (new, _) = unsafe { copy_of(moved, Ask::Peek) }.unwrap();
    assert!(!new.filled());
    assert_eq!(
        card.holding(|copy| Arc::ptr_eq(copy, &old)),
        Vec::<u32>::new()
    );
    assert_eq!(card.holding(|copy| Arc::ptr_eq(copy, &new)), [0]);
    assert!(!unsafe { VirtualAlloc(Some(memory), size, MEM_COMMIT, PAGE_READWRITE) }.is_null());
    unsafe { memory.cast::<u8>().write_bytes(7, size) };
    let mut list = HostList::fresh(host).unwrap();
    assert!(unsafe { ask_upload(&mut list, moved) });
    assert!(list.close().is_ok());
    submit(host, list);
    assert!(new.filled());
    swap(host);
    assert_eq!(
        card.holding(|copy| Arc::ptr_eq(copy, &old)),
        Vec::<u32>::new()
    );
    assert_eq!(card.holding(|copy| Arc::ptr_eq(copy, &new)), [0]);
    drop((old, new, card));
    release(object);
    release(views);
    placed_gone(first, &resource);
    placed_gone(second, &resource);
    drop(title);
    unsafe { VirtualFree(memory, 0, MEM_RELEASE) }.unwrap();
}

/// On the card, with bakes reading the coarser levels that are there: a
/// texture of which only its smallest levels' memory is mapped gets, for a
/// bake, a copy from the first level whose memory is all there rather than
/// from its view's first level; once filled, a bake's view keeps that copy
/// while the finer levels' memory is not there, rather than take it out for
/// one it would fill with zeros, and takes it out once that memory comes.
#[test]
fn bakes_read_the_finest_levels_there() {
    use crate::resource::copies::{COARSER_TESTED, exact_levels, held_bytes, want_level};
    use crate::resource::levels::coarsest;
    use windows::Win32::System::Memory::{
        MEM_COMMIT, MEM_RELEASE, PAGE_READWRITE, VirtualAlloc, VirtualFree,
    };
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let description = texture(256, 256, 9, 28, 9, 0);
    let laid = layout(&description).unwrap();
    let size = usize::try_from(laid.size).unwrap();
    let coarse = coarsest(&description);
    let tail = usize::try_from(held_bytes(&laid, coarse))
        .unwrap()
        .next_multiple_of(4096);
    let (memory, out) = partly_mapped(&description, size, tail);
    let resource = out.expose_provenance();
    COARSER_TESTED.store(true, Ordering::Relaxed);
    let made = exact_levels(|| unsafe { copy_of(resource, Ask::Make) });
    let (held, _) = made.unwrap();
    assert!(held.base() > 0 && held.base() <= coarse);
    let mut list = HostList::fresh(host).unwrap();
    assert!(unsafe { ask_upload(&mut list, resource) });
    assert!(list.close().is_ok());
    submit(host, list);
    assert!(held.filled());
    assert!(exact_levels(|| unsafe { want_level(resource, 0) }).is_none());
    assert!(!unsafe { VirtualAlloc(Some(memory), size, MEM_COMMIT, PAGE_READWRITE) }.is_null());
    let taken = exact_levels(|| unsafe { want_level(resource, 0) });
    assert!(taken.is_some_and(|taken| Arc::ptr_eq(&taken, &held)));
    COARSER_TESTED.store(false, Ordering::Relaxed);
    drop(held);
    release(out);
    unsafe { VirtualFree(memory, 0, MEM_RELEASE) }.unwrap();
}
