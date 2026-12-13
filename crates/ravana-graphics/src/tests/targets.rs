//! Spec 05 3.9 and spec 03's rings: target views of the title textures'
//! copies, with values of their own.

use std::ffi::c_void;
use std::mem::ManuallyDrop;

use windows::Win32::Graphics::Direct3D12::{
    D3D12_CLEAR_FLAG_DEPTH, D3D12_CLEAR_FLAG_STENCIL, D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
    D3D12_SUBRESOURCE_FOOTPRINT, D3D12_TEXTURE_COPY_LOCATION, D3D12_TEXTURE_COPY_LOCATION_0,
    D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT, D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
    ID3D12GraphicsCommandList, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;
use windows::core::Interface;

use super::method;
use crate::descriptor::record::{DEPTH_TAG, TARGET_TAG};
use crate::descriptor::write::{depth, render_target, target_record};
use crate::draw::targets::take_back;
use crate::list::barrier::{BEGIN_ONLY, TRANSITION, TitleBarrier, resource_barrier};
use crate::list::handoff::{Run, Side};
use crate::list::host::HostList;
use crate::list::object::{List, make_list};
use crate::list::record::{clear_depth, clear_target};
use crate::memory::factory::{Kind, make};
use crate::object::{Object, S_OK};
use crate::resource::copies::{Ask, DEPTH_STENCIL, RENDER_TARGET, copy_of};
use crate::resource::formats::{ResourceDescription, linear, read_format, typeless};
use crate::resource::objects::create_at;
use crate::resource::targets::{
    DEPTH_READ, DEPTH_WRITE, Shape, Target, depth_format, depth_state, fit, in_ring, target_format,
    target_view, whole,
};

/// Target formats: a typed copy keeps its own, a stand-in's among them; a
/// typeless copy takes the asked format of its family and refuses
/// another or none; depth views take the depth format of their family,
/// the console's 16-bit depth reads included.
#[test]
fn target_formats() {
    assert_eq!(target_format(28, 0, false), Some(28));
    assert_eq!(target_format(28, 29, false), Some(28));
    assert_eq!(target_format(28, 86, false), Some(28));
    assert_eq!(target_format(27, 86, false), Some(28));
    assert_eq!(target_format(27, 28, false), Some(28));
    assert_eq!(target_format(27, 29, false), Some(29));
    assert_eq!(target_format(27, 0, false), None);
    assert_eq!(target_format(27, 41, false), None);
    assert_eq!(target_format(44, 45, true), Some(45));
    assert_eq!(target_format(44, 0, true), Some(45));
    assert_eq!(target_format(44, 119, true), Some(45));
    assert_eq!(target_format(39, 41, true), Some(40));
    assert_eq!(target_format(53, 55, true), Some(55));
    assert_eq!(target_format(45, 45, true), Some(45));
    assert_eq!(
        (depth_format(46), depth_format(21), depth_format(28)),
        (45, 20, 28)
    );
    assert!(typeless(47) && typeless(90) && !typeless(86) && !typeless(0));
}

/// Depth views read only where their flags cover every plane: one for
/// the depth formats without stencil, two for those with it.
#[test]
fn depth_states() {
    assert_eq!(depth_state(45, 1), DEPTH_WRITE);
    assert_eq!(depth_state(45, 3), DEPTH_READ);
    assert_eq!(depth_state(20, 2), DEPTH_WRITE);
    assert_eq!(depth_state(40, 1), DEPTH_READ);
    assert_eq!(depth_state(55, 0), DEPTH_WRITE);
}

/// A title resource at `address` with `format`, `flags` and `dimension`,
/// 64 by 32 texels or 4 KiB of buffer.
fn resource(address: u64, format: u32, flags: u32, dimension: u32) -> *mut c_void {
    let buffer = dimension == 1;
    let description = ResourceDescription {
        dimension,
        width: if buffer { 4096 } else { 64 },
        height: if buffer { 1 } else { 32 },
        depth_or_array: 1,
        mips: 1,
        format: if buffer { 0 } else { format },
        samples: 1,
        layout: u32::from(buffer),
        flags,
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

/// The target view of the record at `at` with `tag`.
fn view(host: &crate::host::Host, at: usize, tag: u32) -> Option<Target> {
    let record = unsafe { target_record(at, tag) }?;
    unsafe { target_view(host, &record) }
}

/// Records on `list` a copy of the first level of the 64 by 32 texture
/// `texture` into `back` at a 256-byte pitch.
fn copy_out(list: &HostList, texture: &ID3D12Resource, back: &ID3D12Resource) {
    let target = D3D12_TEXTURE_COPY_LOCATION {
        pResource: ManuallyDrop::new(Some(back.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                Offset: 0,
                Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                    Format: DXGI_FORMAT(28),
                    Width: 64,
                    Height: 32,
                    Depth: 1,
                    RowPitch: 256,
                },
            },
        },
    };
    let source = D3D12_TEXTURE_COPY_LOCATION {
        pResource: ManuallyDrop::new(Some(texture.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            SubresourceIndex: 0,
        },
    };
    unsafe {
        list.list()
            .CopyTextureRegion(&raw const target, 0, 0, 0, &raw const source, None);
    };
    drop(ManuallyDrop::into_inner(target.pResource));
    drop(ManuallyDrop::into_inner(source.pResource));
}

/// Clears the render target `colour` and the depth target `depths` on a
/// PC list, reads the render target back and runs the list: the bytes
/// read back and the copies' states after.
fn clears_run(host: &crate::host::Host, colour: &Target, depths: &Target) -> (Vec<u8>, u32, u32) {
    let back = make(host, Kind::ReadBack, 256 * 32).unwrap();
    let copy = colour.copy.clone().unwrap();
    let depth_copy = depths.copy.clone().unwrap();
    let mut list = HostList::fresh(host).unwrap();
    list.want(&copy, colour.state);
    unsafe {
        list.list()
            .ClearRenderTargetView(colour.at, &[0.2, 0.6, 1.0, 0.0], None);
    };
    list.want(&depth_copy, depths.state);
    let both = D3D12_CLEAR_FLAG_DEPTH | D3D12_CLEAR_FLAG_STENCIL;
    unsafe {
        list.list()
            .ClearDepthStencilView(depths.at, both, 0.5, 7, None);
    };
    list.want(&copy, 0x800);
    copy_out(&list, copy.texture(), &back.resource);
    assert!(list.close().is_ok());
    let run = Run {
        sides: vec![Side {
            host: list,
            uploads: Vec::new(),
        }],
        order: vec![0],
    };
    run.run(host);
    let read = std::ptr::with_exposed_provenance::<u8>(back.cpu);
    let landed = unsafe { std::slice::from_raw_parts(read, 256 * 32) }.to_vec();
    (landed, copy.state(), depth_copy.state())
}

/// On the card: a render target's undescribed record gives a 2D view of
/// its copy in the render-target ring, wanted as a render target, and two
/// views take two slots; a depth record gives a view in the depth ring,
/// written unless read-only for both planes; a buffer's record gives a
/// null view when described and none else. A clear through the view,
/// run, reads back the clear's bytes, and the depth view clears.
#[test]
fn target_views_on_copies() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let colour = resource(0x7720_0000_0000, 28, RENDER_TARGET, 3);
    let depths = resource(0x7720_0010_0000, 45, DEPTH_STENCIL, 3);
    let buffer = resource(0x7720_0020_0000, 0, 0, 1);
    let mut slots = [0_u64; 5 * 5];
    let base = slots.as_mut_ptr().expose_provenance();
    let at = |index: usize| base + index * 40;
    let null = std::ptr::null_mut();
    unsafe { render_target(null, colour, std::ptr::null(), at(0)) };
    let read_only = [45_u32, 3, 3, 0, 0, 0];
    unsafe { depth(null, depths, std::ptr::null(), at(1)) };
    unsafe { depth(null, depths, &raw const read_only, at(2)) };
    let described = [28_u32, 4, 0, 0, 0, 0];
    unsafe { render_target(null, buffer, &raw const described, at(3)) };
    unsafe { render_target(null, buffer, std::ptr::null(), at(4)) };
    let Some(first) = view(host, at(0), TARGET_TAG) else {
        panic!("no view of a render target's copy");
    };
    let second = view(host, at(0), TARGET_TAG).unwrap();
    let (made, _) = unsafe { copy_of(colour.expose_provenance(), Ask::Peek) }.unwrap();
    assert_eq!(
        first.copy.as_ref().map(|copy| copy.serial()),
        Some(made.serial())
    );
    assert_eq!(first.state, 0x4);
    assert!(in_ring(host, first.at, false) && in_ring(host, second.at, false));
    assert!(!in_ring(host, first.at, true));
    assert_ne!(first.at.ptr, second.at.ptr);
    let Some(written) = view(host, at(1), DEPTH_TAG) else {
        panic!("no view of a depth texture's copy");
    };
    assert_eq!(written.state, DEPTH_WRITE);
    assert!(in_ring(host, written.at, true));
    let read = view(host, at(2), DEPTH_TAG).map(|view| view.state);
    assert_eq!(read, Some(DEPTH_READ));
    let blank = view(host, at(3), TARGET_TAG).unwrap();
    assert!(blank.copy.is_none());
    assert!(view(host, at(4), TARGET_TAG).is_none());
    let (landed, colour_state, depth_state) = clears_run(host, &first, &written);
    assert_eq!((colour_state, depth_state), (0x800, DEPTH_WRITE));
    assert_eq!(&landed[..8], &[51, 153, 255, 0, 51, 153, 255, 0]);
    assert_eq!(&landed[256 * 31 + 252..], &[51, 153, 255, 0]);
    drop((first, second, written, blank, made));
    for object in [colour, depths, buffer] {
        let release: unsafe extern "system" fn(*mut c_void) -> u32 =
            unsafe { method(object, 0x10) };
        assert_eq!(unsafe { release(object) }, 0);
    }
}

/// Runs on `host` one PC list reading back the first level of `copy`, a
/// 64 by 32 texture: the bytes read.
fn read_back(
    host: &crate::host::Host,
    copy: &std::sync::Arc<crate::resource::copies::PcTexture>,
) -> Vec<u8> {
    let back = make(host, Kind::ReadBack, 256 * 32).unwrap();
    let mut list = HostList::fresh(host).unwrap();
    list.want(copy, 0x800);
    copy_out(&list, copy.texture(), &back.resource);
    assert!(list.close().is_ok());
    let run = Run {
        sides: vec![Side {
            host: list,
            uploads: Vec::new(),
        }],
        order: vec![0],
    };
    run.run(host);
    let read = std::ptr::with_exposed_provenance::<u8>(back.cpu);
    unsafe { std::slice::from_raw_parts(read, 256 * 32) }.to_vec()
}

/// On the card, spec 06 3.14: a title list's clear of a render target
/// through its record clears the target's copy, which the list leaves in
/// the render-target state, and its clear of a depth target leaves the
/// depth copy in depth write; a clear naming a slot with no record is
/// left out.
#[test]
fn title_clears_reach_the_copies() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let colour = resource(0x7720_0030_0000, 28, RENDER_TARGET, 3);
    let depths = resource(0x7720_0040_0000, 45, DEPTH_STENCIL, 3);
    let mut slots = [0_u64; 3 * 5];
    let base = slots.as_mut_ptr().expose_provenance();
    let at = |index: usize| base + index * 40;
    let null = std::ptr::null_mut();
    unsafe { render_target(null, colour, std::ptr::null(), at(0)) };
    unsafe { depth(null, depths, std::ptr::null(), at(1)) };
    let mut out = std::ptr::null_mut();
    let id = ID3D12GraphicsCommandList::IID;
    assert_eq!(
        unsafe { make_list(0, true, &raw const id, &raw mut out) },
        S_OK
    );
    let list = out;
    let shade = [0.2_f32, 0.6, 1.0, 0.0];
    let none = std::ptr::null();
    unsafe { clear_target(list, at(0), &raw const shade, 0, none) };
    unsafe { clear_depth(list, at(1), 3, 0.5, 7, 0, none) };
    unsafe { clear_target(list, at(2), &raw const shade, 0, none) };
    let close: unsafe extern "system" fn(*mut c_void) -> i32 = unsafe { method(list, 0x48) };
    assert_eq!(unsafe { close(list) }, S_OK);
    unsafe { crate::list::thin::settle(list) };
    let state = unsafe { Object::<List>::state(list) };
    crate::list::handoff::whole(&[state], host).run(host);
    let (copy, _) = unsafe { copy_of(colour.expose_provenance(), Ask::Peek) }.unwrap();
    let (depth_copy, _) = unsafe { copy_of(depths.expose_provenance(), Ask::Peek) }.unwrap();
    assert_eq!((copy.state(), depth_copy.state()), (0x4, DEPTH_WRITE));
    let landed = read_back(host, &copy);
    assert_eq!(&landed[..8], &[51, 153, 255, 0, 51, 153, 255, 0]);
    drop((copy, depth_copy));
    for object in [list, colour, depths] {
        let release: unsafe extern "system" fn(*mut c_void) -> u32 =
            unsafe { method(object, 0x10) };
        assert_eq!(unsafe { release(object) }, 0);
    }
}

/// A transition of `resource` to `after` as the title lays it out, whole
/// or, for `begin_only`, its first half alone.
fn transition_to(resource: *mut c_void, after: u32, begin_only: bool) -> TitleBarrier {
    TitleBarrier {
        kind: TRANSITION,
        flags: if begin_only { BEGIN_ONLY } else { 0 },
        resource: resource.expose_provenance(),
        after: 0xFFFF_FFFF,
        rest: u64::from(after),
    }
}

/// On the card, spec 06 3.13: a title list's transitions move the copies
/// of the textures they name to the states they end in as each copy can
/// take them: a render target to the render-target state, a texture that
/// is no unordered-access target to the common state for unordered
/// access, and a transition's first half alone leaves its copy as it was;
/// so too with the lead-ins of lists of state alone left out
/// (`RAVANA_STATE_LEAD_INS_OUT`), as a list holding only transitions is
/// one and its lead-in alone makes them.
#[test]
fn title_barriers_move_copies() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let target = resource(0x7720_0050_0000, 28, RENDER_TARGET, 3);
    let plain = resource(0x7720_0060_0000, 28, 0, 3);
    let kept = resource(0x7720_0070_0000, 28, 0, 3);
    let copies: Vec<_> = [target, plain, kept]
        .iter()
        .map(|&made| {
            unsafe { copy_of(made.expose_provenance(), Ask::Make) }
                .unwrap()
                .0
        })
        .collect();
    let before: Vec<u32> = copies.iter().map(|copy| copy.state()).collect();
    let mut out = std::ptr::null_mut();
    let id = ID3D12GraphicsCommandList::IID;
    assert_eq!(
        unsafe { make_list(0, true, &raw const id, &raw mut out) },
        S_OK
    );
    let list = out;
    let barriers = [
        transition_to(target, 0x4, false),
        transition_to(plain, 0x8, false),
        transition_to(kept, 0x4, true),
    ];
    assert_eq!(unsafe { resource_barrier(list, 3, barriers.as_ptr()) }, 0);
    let close: unsafe extern "system" fn(*mut c_void) -> i32 = unsafe { method(list, 0x48) };
    assert_eq!(unsafe { close(list) }, S_OK);
    unsafe { crate::list::thin::settle(list) };
    let state = unsafe { Object::<List>::state(list) };
    crate::list::handoff::STATE_LEAD_INS_TESTED.set(Some(true));
    crate::list::handoff::whole(&[state], host).run(host);
    crate::list::handoff::STATE_LEAD_INS_TESTED.set(None);
    let after: Vec<u32> = copies.iter().map(|copy| copy.state()).collect();
    assert_eq!(after, [0x4, 0, before[2]]);
    drop(copies);
    for object in [list, target, plain, kept] {
        let release: unsafe extern "system" fn(*mut c_void) -> u32 =
            unsafe { method(object, 0x10) };
        assert_eq!(unsafe { release(object) }, 0);
    }
}

/// On the card, spec 03 3.6: a list wanting a state a copy's flags forbid
/// takes the copy in what is left of it: a texture that is no render
/// target, asked for the render-target state, in the common state; a
/// depth texture denied to shaders, asked for the shader-read states, in
/// the common state too, and in depth write where that is asked beside
/// them.
#[test]
fn wanted_states_lose_forbidden_bits() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let plain = resource(0x7720_0080_0000, 28, 0, 3);
    let denied = resource(0x7720_0090_0000, 45, DEPTH_STENCIL | 0x8, 3);
    let copies: Vec<_> = [plain, denied]
        .iter()
        .map(|&made| {
            unsafe { copy_of(made.expose_provenance(), Ask::Make) }
                .unwrap()
                .0
        })
        .collect();
    let mut list = HostList::fresh(host).unwrap();
    list.want(&copies[0], 0x4);
    list.want(&copies[1], 0xC0);
    let starts: Vec<u32> = list.noted().iter().map(|noted| noted.start).collect();
    assert_eq!(starts, [0, 0]);
    list.want(&copies[1], 0x10 | 0xC0);
    assert_eq!(list.noted()[1].end, 0x10);
    drop((list, copies));
    for object in [plain, denied] {
        let release: unsafe extern "system" fn(*mut c_void) -> u32 =
            unsafe { method(object, 0x10) };
        assert_eq!(unsafe { release(object) }, 0);
    }
}

/// On the card: a list moving many copies finds each one's state by the
/// copy, the order it first moved them in kept and a copy moved again
/// changing only its own end, and a list from the pool after a reset knows
/// none of them.
#[test]
fn a_lists_states_are_found_by_copy() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let made: Vec<*mut c_void> = (0..40_u64)
        .map(|at| resource(0x7721_0000_0000 + at * 0x10_0000, 28, RENDER_TARGET, 3))
        .collect();
    let copies: Vec<_> = made
        .iter()
        .map(|&object| {
            unsafe { copy_of(object.expose_provenance(), Ask::Make) }
                .unwrap()
                .0
        })
        .collect();
    let mut list = HostList::fresh(host).unwrap();
    for copy in &copies {
        list.want(copy, 0xC0);
    }
    list.want(&copies[7], 0x4);
    list.want(&copies[31], 0x4);
    for (at, copy) in copies.iter().enumerate() {
        let wanted = if at == 7 || at == 31 { 0x4 } else { 0xC0 };
        assert_eq!(list.state_of(copy), Some(wanted));
        assert!(std::sync::Arc::ptr_eq(&list.noted()[at].copy, copy));
        assert_eq!(list.noted()[at].start, 0xC0);
    }
    list.recycle();
    let again = HostList::fresh(host).unwrap();
    assert!(copies.iter().all(|copy| again.state_of(copy).is_none()));
    again.recycle();
    drop(copies);
    for object in made {
        let release: unsafe extern "system" fn(*mut c_void) -> u32 =
            unsafe { method(object, 0x10) };
        assert_eq!(unsafe { release(object) }, 0);
    }
}

/// The formats views read with: a depth format's depth through its own
/// readable format, an sRGB format written through its linear one.
#[test]
fn read_and_linear_formats() {
    assert_eq!(
        (
            read_format(45),
            read_format(44),
            read_format(40),
            read_format(55)
        ),
        (46, 46, 41, 56)
    );
    assert_eq!((read_format(20), read_format(28)), (21, 28));
    assert_eq!(
        (linear(29), linear(91), linear(99), linear(28)),
        (28, 87, 98, 28)
    );
}

/// A shader-visible view heap of `count` slots: the heap object.
fn view_heap(count: u32) -> *mut c_void {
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

/// On the card, spec 05 3.14.6: an undescribed view of a typeless copy is
/// made in the title texture's own format, a depth texture's in the
/// format that reads its depth; a view asking the sRGB format of a
/// typeless copy takes it; an unordered view of a copy without unordered
/// access stays null; so does a view from a level past the copy's, while
/// an array view of more slices than the copy has is cut to its one.
#[test]
fn views_fit_their_copies() {
    use crate::descriptor::heap::{DescriptorHeap, heap_of};
    use crate::descriptor::pc::rebuild_slot;
    use crate::descriptor::write::{shader_resource, unordered};
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let views = view_heap(8);
    let Some(card) = (unsafe { heap_of(views.expose_provenance()) }) else {
        let release: unsafe extern "system" fn(*mut c_void) -> u32 = unsafe { method(views, 0x10) };
        assert_eq!(unsafe { release(views) }, 0);
        return;
    };
    let Some(host) = crate::host::host() else {
        return;
    };
    let state = unsafe { Object::<DescriptorHeap>::state(views) };
    let colour = resource(0x7720_00A0_0000, 28, 0, 3);
    let depths = resource(0x7720_00B0_0000, 45, DEPTH_STENCIL, 3);
    let handle = |slot: u32| state.handle(slot).unwrap();
    let null = std::ptr::null_mut();
    let srgb: [u32; 10] = [29, 4, 0x1688, 0, 0, 1, 0, 0, 0, 0];
    unsafe { shader_resource(null, colour, std::ptr::null(), handle(0)) };
    unsafe { unordered(null, colour, null, std::ptr::null(), handle(1)) };
    unsafe { shader_resource(null, depths, std::ptr::null(), handle(2)) };
    unsafe { shader_resource(null, colour, &raw const srgb, handle(3)) };
    let past: [u32; 10] = [28, 4, 0x1688, 0, 1, 1, 0, 0, 0, 0];
    let wide: [u32; 10] = [28, 5, 0x1688, 0, 0, 1, 0, 4, 0, 0];
    unsafe { shader_resource(null, colour, &raw const past, handle(4)) };
    unsafe { shader_resource(null, colour, &raw const wide, handle(5)) };
    let heap: &DescriptorHeap = state;
    for slot in 0..6 {
        rebuild_slot(host, &card, heap, slot, true);
    }
    assert_eq!(
        (card.shows(0), card.shows(1), card.shows(2), card.shows(3)),
        (true, false, true, true)
    );
    assert_eq!((card.shows(4), card.shows(5)), (false, true));
    let (copy, _) = unsafe { copy_of(colour.expose_provenance(), Ask::Peek) }.unwrap();
    assert!(typeless(copy.format()));
    drop((copy, card));
    for object in [colour, depths, views] {
        let release: unsafe extern "system" fn(*mut c_void) -> u32 =
            unsafe { method(object, 0x10) };
        assert_eq!(unsafe { release(object) }, 0);
    }
}

/// On the card, spec 05 2.8: a slot keeps the copy its view shows alive
/// after the title lets its texture go, and lets the copy go once the
/// slot shows something else.
#[test]
fn slots_keep_their_copies() {
    use crate::descriptor::heap::{DescriptorHeap, heap_of};
    use crate::descriptor::pc::rebuild_slot;
    use crate::descriptor::write::shader_resource;
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let views = view_heap(8);
    let release = |object: *mut c_void| {
        let call: unsafe extern "system" fn(*mut c_void) -> u32 = unsafe { method(object, 0x10) };
        unsafe { call(object) }
    };
    let Some(card) = (unsafe { heap_of(views.expose_provenance()) }) else {
        assert_eq!(release(views), 0);
        return;
    };
    let Some(host) = crate::host::host() else {
        return;
    };
    let state: &DescriptorHeap = unsafe { Object::<DescriptorHeap>::state(views) };
    let texture = resource(0x7720_00C0_0000, 28, 0, 3);
    let handle = state.handle(0).unwrap();
    let null = std::ptr::null_mut();
    unsafe { shader_resource(null, texture, std::ptr::null(), handle) };
    rebuild_slot(host, &card, state, 0, true);
    assert!(card.holds(0));
    let (copy, _) = unsafe { copy_of(texture.expose_provenance(), Ask::Peek) }.unwrap();
    assert_eq!(release(texture), 0);
    assert_eq!(std::sync::Arc::strong_count(&copy), 2);
    let other = resource(0x7720_00D0_0000, 28, 0, 3);
    unsafe { shader_resource(null, other, std::ptr::null(), handle) };
    assert!(!card.holds(0));
    assert_eq!(std::sync::Arc::strong_count(&copy), 1);
    drop((copy, card));
    assert_eq!(release(other), 0);
    assert_eq!(release(views), 0);
}

/// Spec 07 3.13's line with values of our own: an 8 GiB card keeps 768
/// MiB under its budget, a 16 GiB one a twentieth, a 4 GiB one a tenth;
/// a share asked for is held between 50 and 97 percent. The card has room
/// for more copies under its line, and when no budget is known.
#[test]
fn room_lines() {
    use crate::resource::room::{line, room_at};
    assert_eq!(line(8 << 30, None), 7424 << 20);
    assert_eq!(line(16 << 30, None), (16 << 30) - (16_u64 << 30) / 20);
    assert_eq!(line(4 << 30, None), (4_u64 << 30) / 10 * 9);
    assert_eq!(line(8 << 30, Some(80)), (8_u64 << 30) / 100 * 80);
    assert_eq!(line(8 << 30, Some(99)), (8_u64 << 30) / 100 * 97);
    assert!(room_at(7000 << 20, 8 << 30, None));
    assert!(!room_at(7424 << 20, 8 << 30, None));
    assert!(!room_at(13_722 << 20, 7123 << 20, None));
    assert!(room_at(13_722 << 20, 0, None));
}

/// Spec 07 3.13's room accounting with figures of our own: with no line
/// known every copy is taken; read at 6 GiB in use under a 7 GiB line,
/// a copy of 512 MiB is taken and one of 600 MiB is not, the room left
/// shrinking with what was taken; copies of 500 and 12 MiB fill it to the
/// line, leaving no room; a copy made whatever the room is still counted;
/// and a new reading of 5 GiB in use gives room back, a copy of 1 GiB
/// taken again. The PC is short of memory at 3 GiB physical or 4 GiB
/// commit and no longer only at 5 and 6 GiB, holding its state between;
/// copies in the PC's memory are kept under three quarters of its budget.
#[test]
fn room_accounts() {
    use crate::resource::room::{Account, pc_line, short_after};
    let gib = 1_u64 << 30;
    let mib = 1_u64 << 20;
    let account = Account::new();
    assert!(account.take(64 * gib) && account.has_room());
    account.read(6 * gib, 7 * gib);
    assert_eq!(account.in_use(), 6 * gib);
    assert!(account.take(512 * mib));
    assert!(!account.take(600 * mib));
    assert_eq!(account.in_use(), 6 * gib + 512 * mib);
    assert!(account.take(500 * mib) && account.has_room());
    assert!(account.take(12 * mib));
    assert!(!account.has_room() && !account.take(1));
    account.count(256 * mib);
    assert_eq!(account.in_use(), 7 * gib + 256 * mib);
    account.read(5 * gib, 7 * gib);
    assert!(account.has_room() && account.take(gib));
    assert!(short_after(false, 3 * gib, 20 * gib));
    assert!(short_after(false, 10 * gib, 4 * gib));
    assert!(!short_after(false, 4 * gib, 5 * gib));
    assert!(short_after(true, 4 * gib, 5 * gib));
    assert!(!short_after(true, 5 * gib, 6 * gib));
    assert_eq!(pc_line(16 * gib), 12 * gib);
    assert_eq!(pc_line(0), 0);
}

/// Spec 07 3.13's room check and spec 01 3.16's room kept, with figures of
/// our own: the floor is a quarter of the budget up to 2 GiB, none with no
/// budget; read at 5 GiB in use under a 6 GiB line with 600 MiB kept, a
/// copy of 512 MiB is not taken and one of 256 MiB is, given back again;
/// render targets record growth of a step, restarting the clock, and a
/// fall without it; their room is what they lack, none once they hold half
/// and stood still long enough, and kept for the run with no settling;
/// buffer copies keep their maximum up to 1 GiB less those alive and
/// refused.
#[test]
fn room_kept_for_buffers_and_targets() {
    use crate::memory::card::kept_for;
    use crate::resource::room::{Account, floor, targets_after, targets_kept};
    let gib = 1_u64 << 30;
    let mib = 1_u64 << 20;
    assert_eq!(floor(6 * gib), 1536 * mib);
    assert_eq!(floor(16 * gib), 2 * gib);
    assert_eq!(floor(0), 0);
    let account = Account::new();
    account.read(5 * gib, 6 * gib);
    assert!(!account.take_keeping(512 * mib, 600 * mib));
    assert!(account.take_keeping(256 * mib, 600 * mib));
    assert!(account.has_room_keeping(200 * mib) && !account.has_room_keeping(800 * mib));
    account.give_back(256 * mib);
    assert_eq!(account.in_use(), 5 * gib);
    assert_eq!(targets_after(0, 0, 100 * mib, 10), (100 * mib, 10));
    assert_eq!(targets_after(100 * mib, 10, 150 * mib, 40), (100 * mib, 10));
    assert_eq!(targets_after(100 * mib, 10, 170 * mib, 70), (170 * mib, 70));
    assert_eq!(targets_after(170 * mib, 70, 90 * mib, 99), (90 * mib, 70));
    assert_eq!(targets_kept(3 * gib, gib, 30_000, 20_000), 2 * gib);
    assert_eq!(targets_kept(3 * gib, 2 * gib, 30_000, 20_000), 0);
    assert_eq!(targets_kept(3 * gib, 2 * gib, 10_000, 20_000), gib);
    assert_eq!(targets_kept(3 * gib, 2 * gib, 30_000, 0), gib);
    assert_eq!(kept_for(1282 * mib, 1159 * mib, 0), 0);
    assert_eq!(kept_for(512 * mib, 100 * mib, 12 * mib), 400 * mib);
    assert_eq!(kept_for(2 * gib, 300 * mib, 124 * mib), 600 * mib);
}

/// Spec 07 3.13's room for render targets under DLSS, with combined-12's
/// figures: the 3,072 MiB profile scaled by Balanced's sides of 58 % keeps
/// 1,033 MiB, so render targets holding 516 MiB leave 517 MiB kept and a
/// card at 3,900 MiB of a 6,410 MiB line has room, where the whole
/// profile kept 2,556 MiB and left none; DLAA and no DLSS keep the whole.
#[test]
fn room_for_targets_follows_the_render_size() {
    use crate::resource::room::{Account, scaled_for_targets, targets_kept};
    use crate::upscale::abi::{MODE_BALANCED, MODE_DLAA};
    use crate::upscale::plan::area_share;
    let mib = 1_u64 << 20;
    let most = scaled_for_targets(3_072 * mib, area_share(MODE_BALANCED));
    assert_eq!(most >> 20, 1_033);
    let kept = targets_kept(most, 516 * mib, 0, 20_000);
    assert_eq!(kept >> 20, 517);
    let account = Account::new();
    account.read(3_900 * mib, 6_410 * mib);
    assert!(account.has_room_keeping(kept));
    assert!(!account.has_room_keeping(targets_kept(3_072 * mib, 516 * mib, 0, 20_000)));
    assert_eq!(
        scaled_for_targets(3_072 * mib, area_share(MODE_DLAA)),
        3_072 * mib
    );
    assert_eq!(scaled_for_targets(3_072 * mib, None), 3_072 * mib);
}

/// The room for render targets follows a DLSS mode's share on a Series X
/// alone, where the game draws at it: a Series S keeps its own sizes
/// whatever upscales them, so DLSS answering its upscaling keeps its whole
/// profile, as FSR and the game's own do on either console.
#[test]
fn targets_follow_dlss_on_a_series_x_alone() {
    use crate::resource::room::target_share;
    use crate::upscale::abi::MODE_BALANCED;
    use crate::upscale::plan::area_share;
    use ravana_core::console::Console;
    use ravana_core::graphics::{DlssMode, FsrMode, Upscaling};
    assert_eq!(
        target_share(Console::SeriesX, Upscaling::Dlss(DlssMode::Balanced)),
        area_share(MODE_BALANCED)
    );
    assert_eq!(
        target_share(Console::SeriesS, Upscaling::Dlss(DlssMode::Quality)),
        None
    );
    assert_eq!(
        target_share(Console::SeriesX, Upscaling::Fsr(FsrMode::Quality)),
        None
    );
    assert_eq!(target_share(Console::SeriesS, Upscaling::Game), None);
}

/// Spec 07 3.13's room with what lies free in the pool's card blocks
/// counted, as the reference counts it: a card at 6,300 MiB of a 6,410 MiB
/// line with 300 MiB kept has no room, and has it with 256 MiB free in its
/// blocks; a copy of 64 MiB is taken with that credit and not without.
#[test]
fn free_space_in_blocks_counts_as_room() {
    use crate::resource::room::Account;
    let mib = 1_u64 << 20;
    let account = Account::new();
    account.read(6_300 * mib, 6_410 * mib);
    assert!(!account.has_room_keeping(300 * mib));
    assert!(account.has_room_crediting(300 * mib, 256 * mib));
    assert!(!account.take_keeping(64 * mib, 300 * mib));
    assert!(account.take_crediting(64 * mib, 300 * mib, 256 * mib));
}

/// Spec 07 3.14's sweep terms on an 8 GiB card: ten minutes and no cap
/// well under the line, fifteen seconds down to five steps under it near
/// the line, five seconds above it, fifteen seconds and no cap without a
/// budget, and fifteen at most while the PC is short.
#[test]
fn sweep_terms() {
    use crate::resource::room::{IDLE, line, terms};
    let budget = 8_u64 << 30;
    let line = line(budget, None);
    let aim = line - 5 * (budget / 100);
    assert_eq!(terms(6 << 30, budget, None, IDLE), (600_000, None));
    assert_eq!(terms(line, budget, None, IDLE), (15_000, Some(line - aim)));
    assert_eq!(
        terms(budget, budget, None, IDLE),
        (5_000, Some(budget - aim))
    );
    assert_eq!(terms(budget, 0, None, IDLE), (15_000, None));
    assert_eq!(IDLE.short, 15_000);
}

/// On the card, spec 07 3.14: a sweep lets go of the idle copy of a
/// game-filled texture its texture alone holds, which comes again at the
/// next use, and keeps a copy something else holds and a render target's.
#[test]
fn idle_copies_go() {
    use crate::resource::room::{now_ms, sweep_with};
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    if crate::host::host().is_none() {
        return;
    }
    let alone = resource(0x7720_00E0_0000, 28, 0, 3);
    let held = resource(0x7720_00F0_0000, 28, 0, 3);
    let target = resource(0x7720_0100_0000, 28, RENDER_TARGET, 3);
    let copy = |object: *mut c_void, ask| unsafe { copy_of(object.expose_provenance(), ask) };
    let first = copy(alone, Ask::Make).unwrap().0.serial();
    let kept = copy(held, Ask::Make).unwrap().0;
    let rendered = copy(target, Ask::Make).unwrap().0.serial();
    let later = now_ms() + 60_000;
    let frame = crate::queue::presents() + 100;
    let (count, bytes) = sweep_with(later, frame, 0, None);
    assert!(count >= 1 && bytes > 0);
    assert!(copy(alone, Ask::Peek).is_none());
    let again = copy(alone, Ask::Make).unwrap().0.serial();
    assert_ne!(again, first);
    assert_eq!(
        copy(held, Ask::Peek).map(|(found, _)| found.serial()),
        Some(kept.serial())
    );
    assert_eq!(
        copy(target, Ask::Peek).map(|(found, _)| found.serial()),
        Some(rendered)
    );
    drop(kept);
    for object in [alone, held, target] {
        let release: unsafe extern "system" fn(*mut c_void) -> u32 =
            unsafe { method(object, 0x10) };
        assert_eq!(unsafe { release(object) }, 0);
    }
}

/// A 2D description of 64 by 64 texels, one level, in `format` with
/// `flags`.
fn square(format: u32, flags: u32) -> ResourceDescription {
    ResourceDescription {
        dimension: 3,
        width: 64,
        height: 64,
        depth_or_array: 1,
        mips: 1,
        format,
        samples: 1,
        flags,
        ..ResourceDescription::default()
    }
}

/// Spec 07 3.7's alias rule with values of our own: a placed texture in
/// the shared-exponent format is the alias of one of 32-bit unsigned
/// words the card writes, alike in shape; not of one of another width, a
/// depth texture, one in a stand-in's copy or one of other texel bytes,
/// and not when the placed one is itself written.
#[test]
fn alias_rules() {
    use crate::resource::alias::aliases;
    let placed = square(67, 0);
    let written = square(42, RENDER_TARGET | 0x4);
    assert!(aliases(&placed, &written, false));
    assert!(!aliases(&placed, &written, true));
    let wider = ResourceDescription {
        width: 128,
        ..written
    };
    assert!(!aliases(&placed, &wider, false));
    assert!(!aliases(&placed, &square(40, DEPTH_STENCIL), false));
    assert!(!aliases(&square(10, 0), &written, false));
    assert!(!aliases(&square(67, RENDER_TARGET), &written, false));
}

/// The footprint of the first level of a 64 by 64 texture of four-byte
/// texels in `format`, rows 256 bytes apart.
const fn square_rows(format: u32) -> D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
    D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
        Offset: 0,
        Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
            Format: DXGI_FORMAT(format.cast_signed()),
            Width: 64,
            Height: 64,
            Depth: 1,
            RowPitch: 256,
        },
    }
}

/// Records on `list` a copy between level 0 of `texture` and `buffer`
/// laid out as `rows`: into the texture when `into_texture`, out of it
/// else.
fn copy_rows(
    list: &HostList,
    (texture, buffer): (&ID3D12Resource, &ID3D12Resource),
    rows: D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
    into_texture: bool,
) {
    let level = D3D12_TEXTURE_COPY_LOCATION {
        pResource: ManuallyDrop::new(Some(texture.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            SubresourceIndex: 0,
        },
    };
    let bytes = D3D12_TEXTURE_COPY_LOCATION {
        pResource: ManuallyDrop::new(Some(buffer.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            PlacedFootprint: rows,
        },
    };
    let (to, from) = if into_texture {
        (&level, &bytes)
    } else {
        (&bytes, &level)
    };
    unsafe {
        list.list().CopyTextureRegion(
            std::ptr::from_ref(to),
            0,
            0,
            0,
            std::ptr::from_ref(from),
            None,
        );
    }
    drop(ManuallyDrop::into_inner(level.pResource));
    drop(ManuallyDrop::into_inner(bytes.pResource));
}

/// Closes `list` and runs it on `host`.
fn run_alone(host: &crate::host::Host, mut list: HostList) {
    assert!(list.close().is_ok());
    let run = Run {
        sides: vec![Side {
            host: list,
            uploads: Vec::new(),
        }],
        order: vec![0],
    };
    run.run(host);
}

/// On the card, spec 07 3.7: a placed texture in the shared-exponent
/// format at the address of a texture of 32-bit unsigned words the card
/// writes is filled from the writer's copy when a list reads it, word for
/// word, left in copy-dest and counted filled, so views show it; through a
/// buffer cut from the kept heaps for the list alone, which leaves no
/// buffer kept for the placed copy, and with `RAVANA_ALIAS_FILLS_KEPT=0`
/// through the placed copy's own buffer, kept after.
#[test]
fn alias_copies_fill_placed_textures() {
    use crate::resource::alias::{KEPT_TESTED, own_buffers};
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    for (address, kept) in [(0x7730_0000_0000_u64, true), (0x7731_0000_0000, false)] {
        let before = own_buffers();
        KEPT_TESTED.set(Some(kept));
        fill_an_alias(host, address);
        KEPT_TESTED.set(None);
        assert_eq!(own_buffers(), before + usize::from(!kept), "kept {kept}");
    }
}

/// Fills a placed texture at `address` from the copy of the texture of
/// 32-bit words there the card wrote, on `host`, and reads it back word
/// for word, as [`alias_copies_fill_placed_textures`] tells.
fn fill_an_alias(host: &crate::host::Host, address: u64) {
    use crate::resource::placed::placed_texture;
    let shape = square(42, 0x4);
    let mut out = std::ptr::null_mut();
    let made = unsafe {
        create_at(
            std::ptr::null_mut(),
            address,
            &raw const shape,
            0,
            std::ptr::null(),
            &ID3D12Resource::IID,
            &raw mut out,
        )
    };
    assert_eq!(made, S_OK);
    let writer = out;
    let (written, _) = unsafe { copy_of(writer.expose_provenance(), Ask::Make) }.unwrap();
    let words: Vec<u8> = (0..64 * 4 * 64_u32)
        .map(|index| u8::try_from(index * 5 % 251).unwrap())
        .collect();
    let staging = make(host, Kind::Upload, 256 * 64).unwrap();
    unsafe {
        std::ptr::copy_nonoverlapping(
            words.as_ptr(),
            std::ptr::with_exposed_provenance_mut(staging.cpu),
            words.len(),
        );
    }
    let mut list = HostList::fresh(host).unwrap();
    list.want(&written, 0x400);
    copy_rows(
        &list,
        (written.texture(), &staging.resource),
        square_rows(42),
        true,
    );
    let mut placed_words = [0_u32; 14];
    placed_words[..10].copy_from_slice(&[3, 0, 0, 0, 64, 0, 64, 1 | 1 << 16, 67, 1]);
    let object = placed_texture(address, &placed_words).unwrap();
    assert!(unsafe { crate::resource::alias::fill(host, &mut list, object, address) });
    let (placed, _) = unsafe { copy_of(object, Ask::Peek) }.unwrap();
    assert_eq!(list.state_of(&placed), Some(0x400));
    assert!(placed.filled());
    list.hold(staging);
    run_alone(host, list);
    let back = make(host, Kind::ReadBack, 256 * 64).unwrap();
    let mut list = HostList::fresh(host).unwrap();
    list.want(&placed, 0x800);
    copy_rows(
        &list,
        (placed.texture(), &back.resource),
        square_rows(67),
        false,
    );
    run_alone(host, list);
    let read = std::ptr::with_exposed_provenance::<u8>(back.cpu);
    let landed = unsafe { std::slice::from_raw_parts(read, words.len()) };
    assert_eq!(landed, &words[..]);
    drop((written, placed));
    let release: unsafe extern "system" fn(*mut c_void) -> u32 = unsafe { method(writer, 0x10) };
    assert_eq!(unsafe { release(writer) }, 0);
}

/// On the card with casts off: a list fills a placed texture from its
/// writer's copy once, and a second read in the same list fills nothing
/// and moves nothing while the list gave the card the writer to write
/// nothing since; a read after the writer is wanted written, or after a
/// draw renders to it, fills again, each such write making the views
/// readied before ready again. With `RAVANA_ALIAS_FILL_ONCE=0` every read
/// fills, as the writer goes back to unordered access after each fill.
#[test]
fn alias_fills_again_only_after_a_write() {
    use crate::resource::alias::{ONCE_TESTED, fill, fills_made};
    use crate::resource::placed::placed_texture;
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    crate::resource::casts::TESTED.set(Some(false));
    crate::draw::tables::READY_TESTED.set(true);
    for (address, once) in [(0x7736_0000_0000_u64, true), (0x7737_0000_0000, false)] {
        ONCE_TESTED.set(Some(once));
        let shape = square(42, 0x4);
        let mut out = std::ptr::null_mut();
        let made = unsafe {
            create_at(
                std::ptr::null_mut(),
                address,
                &raw const shape,
                0,
                std::ptr::null(),
                &ID3D12Resource::IID,
                &raw mut out,
            )
        };
        assert_eq!(made, S_OK);
        let writer = out;
        let (written, _) = unsafe { copy_of(writer.expose_provenance(), Ask::Make) }.unwrap();
        written.mark_written();
        let mut placed_words = [0_u32; 14];
        placed_words[..10].copy_from_slice(&[3, 0, 0, 0, 64, 0, 64, 1 | 1 << 16, 67, 1]);
        let object = placed_texture(address, &placed_words).unwrap();
        let mut list = HostList::fresh(host).unwrap();
        list.want(&written, 0x8);
        let start = fills_made();
        assert!(unsafe { fill(host, &mut list, object, address) });
        let filled = list.ready_stamp(None);
        assert!(unsafe { fill(host, &mut list, object, address) });
        let read = list.ready_stamp(None);
        let twice = fills_made() - start;
        list.want(&written, 0x8);
        let wanted = list.ready_stamp(None);
        assert!(unsafe { fill(host, &mut list, object, address) });
        let after_want = fills_made() - start;
        list.targets
            .bound(vec![std::sync::Arc::clone(&written)], None);
        let bound = list.ready_stamp(None);
        list.drawn();
        let drawn = list.ready_stamp(None);
        assert!(unsafe { fill(host, &mut list, object, address) });
        let after_draw = fills_made() - start;
        list.targets.bound(Vec::new(), None);
        list.recycle();
        drop(written);
        let release: unsafe extern "system" fn(*mut c_void) -> u32 =
            unsafe { method(writer, 0x10) };
        assert_eq!(unsafe { release(writer) }, 0);
        assert_eq!(
            twice,
            if once { 1 } else { 2 },
            "two reads fill as once is {once}"
        );
        assert_eq!(
            once,
            filled == read,
            "a read that fills nothing moves nothing"
        );
        assert_ne!(
            wanted, read,
            "a write after a fill makes the views ready again"
        );
        assert_eq!(
            after_want,
            twice + 1,
            "a read after the writer is wanted written fills"
        );
        assert_ne!(
            drawn, bound,
            "a draw to the writer makes the views ready again"
        );
        assert_eq!(
            after_draw,
            after_want + 1,
            "a read after a draw to the writer fills"
        );
    }
    ONCE_TESTED.set(None);
    crate::draw::tables::READY_TESTED.set(false);
    crate::resource::casts::TESTED.set(None);
}

/// Target views fit their copies, with shapes of our own: whole views
/// take the kind each shape needs; a 2D view of an array is its first
/// slice; slices past the end are cut, a first slice or level past it
/// refused; kinds of another dimension or samples are refused; a colour
/// view's plane is the first, and a depth view keeps a read-only stencil
/// only for a format with stencil.
#[test]
fn target_views_fit_their_shapes() {
    let flat = Shape {
        dimension: 3,
        samples: 1,
        slices: 1,
        levels: 4,
    };
    let array = Shape { slices: 6, ..flat };
    let sampled = Shape {
        samples: 4,
        levels: 1,
        ..flat
    };
    let volume = Shape {
        dimension: 4,
        slices: 8,
        ..flat
    };
    assert_eq!(whole(28, flat, false), Some([28, 4, 0, 0, 0, 0]));
    assert_eq!(whole(40, flat, true), Some([40, 3, 0, 0, 0, 0]));
    assert_eq!(whole(28, array, false), Some([28, 5, 0, 0, 6, 0]));
    assert_eq!(whole(40, array, true), Some([40, 4, 0, 0, 0, 6]));
    assert_eq!(whole(28, sampled, false), Some([28, 6, 0, 0, 0, 0]));
    assert_eq!(
        whole(
            28,
            Shape {
                slices: 2,
                ..sampled
            },
            false
        ),
        Some([28, 7, 0, 2, 0, 0])
    );
    assert_eq!(whole(28, volume, false), Some([28, 8, 0, 0, u32::MAX, 0]));
    assert_eq!(whole(40, volume, true), None);
    assert_eq!(
        fit([28, 4, 2, 1, 0, 0], array, false),
        Some([28, 5, 2, 0, 1, 0])
    );
    assert_eq!(
        fit([40, 3, 0, 1, 0, 0], array, true),
        Some([40, 4, 0, 1, 0, 1])
    );
    assert_eq!(fit([28, 4, 4, 0, 0, 0], flat, false), None);
    assert_eq!(
        fit([28, 5, 0, 4, 10, 0], array, false),
        Some([28, 5, 0, 4, 2, 0])
    );
    assert_eq!(fit([28, 5, 0, 6, 1, 0], array, false), None);
    assert_eq!(
        fit([28, 5, 0, 1, 0, 0], array, false),
        Some([28, 5, 0, 1, 5, 0])
    );
    assert_eq!(fit([28, 4, 0, 0, 0, 0], sampled, false), None);
    assert_eq!(fit([28, 6, 0, 0, 0, 0], flat, false), None);
    assert_eq!(fit([28, 8, 0, 0, 0, 0], flat, false), None);
    assert_eq!(fit([28, 1, 0, 0, 0, 0], flat, false), None);
    assert_eq!(
        fit([28, 4, 1, 1, 0, 0], flat, false),
        Some([28, 4, 1, 0, 0, 0])
    );
    assert_eq!(
        fit([28, 8, 1, 2, u32::MAX, 0], volume, false),
        Some([28, 8, 1, 2, u32::MAX, 0])
    );
    assert_eq!(
        fit([28, 8, 1, 2, 9, 0], volume, false),
        Some([28, 8, 1, 2, 2, 0])
    );
    assert_eq!(
        fit([40, 3, 3, 0, 0, 0], flat, true),
        Some([40, 3, 1, 0, 0, 0])
    );
    assert_eq!(
        fit([45, 3, 3, 0, 0, 0], flat, true),
        Some([45, 3, 3, 0, 0, 0])
    );
}

/// On the card, a colour view of a texture made without render targets
/// is left out, and a 2D colour view the title described for an array's
/// copy is made of its first slice.
#[test]
fn target_views_fit_their_copies() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let plain = resource(0x7730_0000_0000, 28, 0, 3);
    let layered = ResourceDescription {
        depth_or_array: 4,
        ..square(28, RENDER_TARGET)
    };
    let mut out = std::ptr::null_mut();
    let made = unsafe {
        create_at(
            std::ptr::null_mut(),
            0x7730_0010_0000,
            &raw const layered,
            0,
            std::ptr::null(),
            &ID3D12Resource::IID,
            &raw mut out,
        )
    };
    assert_eq!(made, S_OK);
    let mut slots = [0_u64; 2 * 5];
    let base = slots.as_mut_ptr().expose_provenance();
    let null = std::ptr::null_mut();
    let described = [28_u32, 4, 0, 0, 0, 0];
    unsafe { render_target(null, plain, std::ptr::null(), base) };
    unsafe { render_target(null, out, &raw const described, base + 40) };
    assert!(view(host, base, TARGET_TAG).is_none());
    let Some(first) = view(host, base + 40, TARGET_TAG) else {
        panic!("no view of an array's copy");
    };
    assert!(first.copy.is_some());
    drop(first);
    for object in [plain, out] {
        let release: unsafe extern "system" fn(*mut c_void) -> u32 =
            unsafe { method(object, 0x10) };
        assert_eq!(unsafe { release(object) }, 0);
    }
}

/// The footprint of the first level of a 64 by 32 texture of four-byte
/// texels in `format`, rows 256 bytes apart.
const fn wide_rows(format: u32) -> D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
    D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
        Offset: 0,
        Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
            Format: DXGI_FORMAT(format.cast_signed()),
            Width: 64,
            Height: 32,
            Depth: 1,
            RowPitch: 256,
        },
    }
}

/// On the card, spec 07 3.6 at its plainest: a 32-bit depth texture
/// shaders also write gets a colour twin beside its copy, in the family's
/// typeless format; what a list writes into the twin leaves the depth
/// side behind, the list's next use of the depth side copies the twin
/// into it first, and the depth copy read back holds what was written.
#[test]
fn depth_twins_keep_in_step() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let texture = resource(0x7740_0000_0000, 40, DEPTH_STENCIL | 0x4, 3);
    let (copy, _) = unsafe { copy_of(texture.expose_provenance(), Ask::Make) }.unwrap();
    let twin = copy.twin().cloned().unwrap();
    assert_eq!((copy.format(), twin.format()), (39, 39));
    assert!(std::sync::Arc::ptr_eq(&twin.depth_of().unwrap(), &copy));
    let words: Vec<u8> = (0..64 * 32_u32)
        .flat_map(|index| (f32::from(u16::try_from(index).unwrap()) / 4096.0).to_le_bytes())
        .collect();
    let staging = make(host, Kind::Upload, 256 * 32).unwrap();
    unsafe {
        std::ptr::copy_nonoverlapping(
            words.as_ptr(),
            std::ptr::with_exposed_provenance_mut(staging.cpu),
            words.len(),
        );
    }
    let mut list = HostList::fresh(host).unwrap();
    list.want(&twin, 0x400);
    copy_rows(
        &list,
        (twin.texture(), &staging.resource),
        wide_rows(41),
        true,
    );
    list.twins_written();
    list.want(&copy, 0x800);
    let back = make(host, Kind::ReadBack, 256 * 32).unwrap();
    copy_rows(
        &list,
        (copy.texture(), &back.resource),
        wide_rows(39),
        false,
    );
    list.hold(staging);
    run_alone(host, list);
    let read = std::ptr::with_exposed_provenance::<u8>(back.cpu);
    let landed = unsafe { std::slice::from_raw_parts(read, words.len()) };
    assert_eq!(landed, &words[..]);
    drop((copy, twin));
    let release: unsafe extern "system" fn(*mut c_void) -> u32 = unsafe { method(texture, 0x10) };
    assert_eq!(unsafe { release(texture) }, 0);
}

/// The footprint of subresource `index` of `texture` on `host`'s device.
fn footprint(
    host: &crate::host::Host,
    texture: &ID3D12Resource,
    index: u32,
) -> D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
    let shape = unsafe { texture.GetDesc() };
    let mut place = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
    unsafe {
        host.device().GetCopyableFootprints(
            &raw const shape,
            index,
            1,
            0,
            Some(&raw mut place),
            None,
            None,
            None,
        );
    }
    place
}

/// Records on `list` the copy of subresource `index` of `texture` into
/// `buffer` at `rows`.
fn read_rows(
    list: &HostList,
    (texture, buffer): (&ID3D12Resource, &ID3D12Resource),
    rows: D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
    index: u32,
) {
    let level = D3D12_TEXTURE_COPY_LOCATION {
        pResource: ManuallyDrop::new(Some(texture.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            SubresourceIndex: index,
        },
    };
    let bytes = D3D12_TEXTURE_COPY_LOCATION {
        pResource: ManuallyDrop::new(Some(buffer.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            PlacedFootprint: rows,
        },
    };
    unsafe {
        list.list()
            .CopyTextureRegion(&raw const bytes, 0, 0, 0, &raw const level, None);
    }
    drop(ManuallyDrop::into_inner(level.pResource));
    drop(ManuallyDrop::into_inner(bytes.pResource));
}

/// On the card, spec 07 3.6 for a depth format with a stencil plane: a
/// 32-bit float depth texture with 8-bit stencil shaders also write gets
/// an 8-bit twin of its stencil plane, a 32-bit float twin of its depth
/// plane and a buffer between; what a list writes into both twins leaves
/// the depth side behind, the list's next use of the depth side gives
/// both back at once, the stencil twin through the buffer and the depth
/// plane's twin by a copy, and the two planes read back hold what was
/// written, bit for bit.
#[test]
fn depth_stencil_twins_keep_in_step() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let texture = resource(0x7748_0000_0000, 20, DEPTH_STENCIL | 0x4, 3);
    let (copy, _) = unsafe { copy_of(texture.expose_provenance(), Ask::Make) }.unwrap();
    let stencil = copy.twin().cloned().unwrap();
    let plane = copy.plane().cloned().unwrap();
    assert!(copy.through().is_some());
    assert_eq!((stencil.format(), plane.format()), (60, 39));
    assert!(std::sync::Arc::ptr_eq(&plane.depth_of().unwrap(), &copy));
    let depths: Vec<f32> = (0..64 * 32_u16)
        .map(|index| f32::from(index % 1000) / 1000.0)
        .collect();
    let masks: Vec<u8> = (0..64 * 32_u32)
        .map(|index| u8::try_from(index * 7 % 256).unwrap())
        .collect();
    let staging = make(host, Kind::Upload, 256 * 32 * 2).unwrap();
    let depth_bytes: Vec<u8> = depths
        .iter()
        .flat_map(|depth| depth.to_le_bytes())
        .collect();
    let mut mask_rows = vec![0_u8; 256 * 32];
    for (row, chunk) in masks.chunks(64).enumerate() {
        mask_rows[row * 256..row * 256 + 64].copy_from_slice(chunk);
    }
    let at = std::ptr::with_exposed_provenance_mut::<u8>(staging.cpu);
    unsafe { std::ptr::copy_nonoverlapping(depth_bytes.as_ptr(), at, depth_bytes.len()) };
    let masks_at = at.wrapping_add(256 * 32);
    unsafe { std::ptr::copy_nonoverlapping(mask_rows.as_ptr(), masks_at, mask_rows.len()) };
    let mut list = HostList::fresh(host).unwrap();
    list.want(&plane, 0x400);
    copy_rows(
        &list,
        (plane.texture(), &staging.resource),
        wide_rows(41),
        true,
    );
    list.want(&stencil, 0x400);
    let mut stencil_rows = wide_rows(62);
    stencil_rows.Offset = 256 * 32;
    copy_rows(
        &list,
        (stencil.texture(), &staging.resource),
        stencil_rows,
        true,
    );
    list.twins_written();
    list.want(&copy, 0x800);
    list.hold(staging);
    run_alone(host, list);
    let mut list = HostList::fresh(host).unwrap();
    list.want(&copy, 0x800);
    let (depth_at, stencil_at) = (
        footprint(host, copy.texture(), 0),
        footprint(host, copy.texture(), 1),
    );
    let pitches = (
        usize::try_from(depth_at.Footprint.RowPitch).unwrap(),
        usize::try_from(stencil_at.Footprint.RowPitch).unwrap(),
    );
    let back = make(host, Kind::ReadBack, 2 << 20).unwrap();
    let mut stencil_back = stencil_at;
    stencil_back.Offset = 1 << 20;
    read_rows(&list, (copy.texture(), &back.resource), depth_at, 0);
    read_rows(&list, (copy.texture(), &back.resource), stencil_back, 1);
    run_alone(host, list);
    let read = |at: usize| unsafe {
        std::ptr::with_exposed_provenance::<u8>(back.cpu + at).read_volatile()
    };
    for row in 0..32 {
        for column in 0..64 {
            let at = row * pitches.0 + column * 4;
            let bits = u32::from_le_bytes([read(at), read(at + 1), read(at + 2), read(at + 3)]);
            assert_eq!(
                f32::from_bits(bits).to_bits(),
                depths[row * 64 + column].to_bits(),
                "depth at {column},{row}"
            );
            let mask = read((1 << 20) + row * pitches.1 + column);
            assert_eq!(mask, masks[row * 64 + column], "stencil at {column},{row}");
        }
    }
    drop((copy, stencil, plane));
    let release: unsafe extern "system" fn(*mut c_void) -> u32 = unsafe { method(texture, 0x10) };
    assert_eq!(unsafe { release(texture) }, 0);
}

/// Spec 07 3.13's PC room and 3.14 step 7's way back, with figures of our
/// own: the PC's memory has room under three quarters of a known shared
/// budget; copies go back to an 8 GiB card with what is left under its
/// line, at most 64 MiB a sweep, and none at or over it. Copies may lie in
/// the PC's memory only with no target, depth, unordered access or denial
/// of shaders, and no clear value.
#[test]
fn pc_memory_terms() {
    use crate::resource::copies::{DENY_SHADER, pc_fit};
    use crate::resource::room::{back_room, pc_room_at};
    assert!(!pc_room_at(0, 0));
    assert!(pc_room_at(11 << 30, 15 << 30));
    assert!(!pc_room_at(12 << 30, 15 << 30));
    assert_eq!(back_room(6000 << 20, 8 << 30, None), 64 << 20);
    assert_eq!(back_room(7400 << 20, 8 << 30, None), 24 << 20);
    assert_eq!(back_room(8000 << 20, 8 << 30, None), 0);
    assert_eq!(back_room(1 << 30, 0, None), 0);
    let plain = square(28, 0);
    assert!(pc_fit(&plain, [0; 5]));
    assert!(!pc_fit(&square(28, RENDER_TARGET), [0; 5]));
    assert!(!pc_fit(&square(28, DENY_SHADER), [0; 5]));
    assert!(!pc_fit(&plain, [28, 0, 0, 0, 0]));
}

/// The state `list` leaves `copy` in.
fn left_in(list: &HostList, copy: &std::sync::Arc<crate::resource::copies::PcTexture>) -> u32 {
    list.noted()
        .iter()
        .find(|noted| std::sync::Arc::ptr_eq(&noted.copy, copy))
        .map_or(0, |noted| noted.end)
}

/// Draws take the targets back to the states they render in, spec 06 3.5:
/// a draw that samples the depth it tests read-only takes it to depth-read
/// with shader reads, the next draw back to depth-read; a render target a
/// read moved goes back to rendering at the first draw after the title
/// waited; and a dispatch reads that depth in shader reads alone.
#[test]
fn draws_take_their_targets_back() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let colour = resource(0x7720_00A0_0000, 28, RENDER_TARGET, 3);
    let depth = resource(0x7720_00B0_0000, 45, DEPTH_STENCIL, 3);
    let [colour_copy, depth_copy] = [colour, depth].map(|made| {
        unsafe { copy_of(made.expose_provenance(), Ask::Make) }
            .unwrap()
            .0
    });
    let mut list = HostList::fresh(host).unwrap();
    list.want(&colour_copy, 0x4);
    list.want(&depth_copy, DEPTH_READ);
    list.targets.bound(
        vec![std::sync::Arc::clone(&colour_copy)],
        Some((std::sync::Arc::clone(&depth_copy), DEPTH_READ)),
    );
    list.targets.begin();
    let read = list.targets.read_state(&depth_copy);
    list.want(&depth_copy, read);
    take_back(&mut list);
    assert_eq!(left_in(&list, &depth_copy), DEPTH_READ | 0xC0);
    list.targets.begin();
    take_back(&mut list);
    assert_eq!(left_in(&list, &depth_copy), DEPTH_READ);
    list.want(&colour_copy, 0xC0);
    list.targets.begin();
    take_back(&mut list);
    assert_eq!(left_in(&list, &colour_copy), 0xC0);
    list.targets.waited();
    list.targets.begin();
    take_back(&mut list);
    assert_eq!(left_in(&list, &colour_copy), 0x4);
    assert_eq!(list.targets.read_state(&depth_copy), 0xC0);
    drop((list, colour_copy, depth_copy));
    for object in [colour, depth] {
        let release: unsafe extern "system" fn(*mut c_void) -> u32 =
            unsafe { method(object, 0x10) };
        assert_eq!(unsafe { release(object) }, 0);
    }
}

/// A texture pass runs with 512 MiB of commit free, a bake's with 256 MiB;
/// what one asks a frame is held to 16 MiB while the commit is critical and
/// 64 MiB while the PC is short of memory, and left as it is otherwise.
#[test]
fn commit_gates_texture_passes() {
    use crate::resource::room::{pass_reserve, prefetch_most};
    let mib = 1_u64 << 20;
    for (commit, bake, runs) in [
        (128 * mib, true, false),
        (256 * mib, true, true),
        (256 * mib, false, false),
        (512 * mib, false, true),
    ] {
        assert_eq!(pass_reserve(commit, bake), runs, "{commit} {bake}");
    }
    assert_eq!(prefetch_most(512 * mib, true, true), 16 * mib);
    assert_eq!(prefetch_most(512 * mib, false, true), 64 * mib);
    assert_eq!(prefetch_most(512 * mib, false, false), 512 * mib);
    assert_eq!(prefetch_most(8 * mib, true, false), 8 * mib);
}

/// The movie box takes the draw's one render target with a depth target
/// bound beside it, as the interface stage binds its own: a viewport over
/// the whole 64 by 32 target, planned as the stage, takes the centred 16:9
/// box, and the bars around it are filled with opaque black while the box
/// keeps what the target held, read back from the card. Two render
/// targets, a viewport over part of the target, a target that is not the
/// stage, or a draw that does not lay a movie are left as the game drew
/// them.
#[test]
fn movies_are_boxed_beside_a_depth_target() {
    use std::sync::Arc;

    use windows::Win32::Graphics::Direct3D12::D3D12_VIEWPORT;

    use crate::draw::canvas::fit_movie;
    use crate::list::record::Recorded;
    use crate::output::fit::{Place, within};
    use crate::resource::targets::whole_view;

    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let colour = resource(0x7720_0110_0000, 28, RENDER_TARGET, 3);
    let other = resource(0x7720_0120_0000, 28, RENDER_TARGET, 3);
    let depth = resource(0x7720_0130_0000, 45, DEPTH_STENCIL, 3);
    let [colour_copy, other_copy, depth_copy] = [colour, other, depth].map(|made| {
        unsafe { copy_of(made.expose_provenance(), Ask::Make) }
            .unwrap()
            .0
    });
    let back = make(host, Kind::ReadBack, 256 * 32).unwrap();
    let mut list = HostList::fresh(host).unwrap();
    list.want(&colour_copy, 0x4);
    let white = whole_view(host, &colour_copy).unwrap();
    unsafe {
        list.list()
            .ClearRenderTargetView(white, &[1.0, 1.0, 1.0, 1.0], None);
    };
    crate::output::shapes::plan_stage((64, 32));
    let over = |width: f32, height: f32| Recorded {
        viewports: vec![D3D12_VIEWPORT {
            TopLeftX: 0.0,
            TopLeftY: 0.0,
            Width: width,
            Height: height,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        }],
        ..Recorded::default()
    };
    list.targets.bound(
        vec![Arc::clone(&colour_copy)],
        Some((Arc::clone(&depth_copy), DEPTH_WRITE)),
    );
    assert!(list.targets.sole_colour().is_none());
    assert!(list.targets.only_colour().is_some());
    assert_eq!(list.targets.bound_counts(), (1, true));
    assert!(fit_movie(&mut list, &over(64.0, 32.0), true));
    assert!(!fit_movie(&mut list, &over(64.0, 32.0), false));
    assert!(!fit_movie(&mut list, &over(32.0, 32.0), true));
    crate::output::shapes::plan_stage((128, 64));
    assert!(!fit_movie(&mut list, &over(64.0, 32.0), true));
    crate::output::shapes::plan_stage((64, 32));
    list.targets.bound(
        vec![Arc::clone(&colour_copy), Arc::clone(&other_copy)],
        Some((Arc::clone(&depth_copy), DEPTH_WRITE)),
    );
    assert!(!fit_movie(&mut list, &over(64.0, 32.0), true));
    list.targets.bound(vec![Arc::clone(&colour_copy)], None);
    assert!(fit_movie(&mut list, &over(64.0, 32.0), true));
    crate::output::shapes::plan_stage((0, 0));
    list.want(&colour_copy, 0x800);
    copy_out(&list, colour_copy.texture(), &back.resource);
    run_alone(host, list);
    let read = std::ptr::with_exposed_provenance::<u8>(back.cpu);
    let landed = unsafe { std::slice::from_raw_parts(read, 256 * 32) };
    let place = within(
        (3840, 2160),
        Place {
            left: 0,
            top: 0,
            width: 64,
            height: 32,
        },
    );
    assert!(place.width < 64 && place.height == 32, "{place:?}");
    for y in 0..32_u32 {
        for x in 0..64_u32 {
            let at = usize::try_from(y * 256 + x * 4).unwrap();
            let boxed = (place.left..place.left + place.width).contains(&x);
            let wanted = if boxed { [255; 4] } else { [0, 0, 0, 255] };
            assert_eq!(landed[at..at + 4], wanted, "{x} {y}");
        }
    }
    drop((colour_copy, other_copy, depth_copy));
    for object in [colour, other, depth] {
        let release: unsafe extern "system" fn(*mut c_void) -> u32 =
            unsafe { method(object, 0x10) };
        assert_eq!(unsafe { release(object) }, 0);
    }
}

/// On the card: the copy of a game-filled texture lying in a block that
/// leaves the card is taken out of its texture even while a view still
/// holds it, as `RAVANA_LEAVE_HELD` has it. The texture's next lookup makes
/// a copy of its own, and the old copy goes, and its piece of the block
/// with it, once that view lets it go. With the switch off the held copy
/// stays, as before, and keeps its block on the card.
#[test]
fn held_copies_leave_blocks_leaving_the_card() {
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use crate::resource::pool::leaving_tested;

    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let texture = resource(0x7720_0140_0000, 28, 0, 3);
    let made = texture.expose_provenance();
    let release = |object: *mut c_void| {
        let release: unsafe extern "system" fn(*mut c_void) -> u32 =
            unsafe { method(object, 0x10) };
        unsafe { release(object) }
    };
    let copy = unsafe { copy_of(made, Ask::Make) }.map(|copies| copies.0);
    let Some((copy, spot)) = copy.and_then(|copy| copy.spot().map(|spot| (copy, spot))) else {
        assert_eq!(release(texture), 0);
        return;
    };
    let gone = Arc::downgrade(&copy);
    let held = copy;
    leaving_tested(spot, true);
    let elsewhere = (spot.0, spot.1 + 1_000);
    let past = u64::MAX / 2;
    let missed = crate::resource::copies::leave_as(host, &[elsewhere], (past, past), true);
    let _ = crate::resource::copies::leave_as(host, &[spot], (past, past), false);
    let stayed = !held.is_taken_out();
    let (count, bytes) = crate::resource::copies::leave_as(host, &[spot], (past, past), true);
    leaving_tested(spot, false);
    assert_eq!(missed, (0, 0));
    assert!(stayed, "a held copy left with RAVANA_LEAVE_HELD off");
    assert!(count >= 1 && bytes > 0);
    assert!(held.is_taken_out());
    let again = unsafe { copy_of(made, Ask::Make) }.unwrap().0;
    assert!(!Arc::ptr_eq(&again, &held));
    drop(held);
    let waited = Instant::now();
    while gone.upgrade().is_some() && waited.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(gone.upgrade().is_none());
    drop(again);
    assert_eq!(release(texture), 0);
}

/// On the card: the moves a list records by legacy barriers are counted
/// by where they fall. A copy's first use moves nothing. A move after
/// another with nothing but state calls and barriers recorded between
/// joins it: state set through the list or through a handle to it taken
/// before, as a bind sets each stage's arguments between readying its
/// stages' tables, a barrier of the title's held until the move, and
/// barriers recorded through `barrier_list`. A move after work does not.
/// A move after work of the title's is late until a barrier of the
/// title's is recorded, held or not. A move for a call of the title's
/// barriers is the title's, never late. The counts go to the line as the
/// list closes, and a reset list starts with none and no work.
#[test]
fn moves_are_counted_by_where_they_fall() {
    use crate::list::barrier::scopes::Scope;
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let made: Vec<*mut c_void> = (0..2_u64)
        .map(|at| resource(0x7722_0000_0000 + at * 0x10_0000, 28, RENDER_TARGET, 3))
        .collect();
    let copies: Vec<_> = made
        .iter()
        .map(|&object| {
            unsafe { copy_of(object.expose_provenance(), Ask::Make) }
                .unwrap()
                .0
        })
        .collect();
    let work = |list: &HostList| {
        unsafe {
            list.list()
                .ResourceBarrier(&[crate::list::barrier::every_access()]);
        }
        list.recorded_work();
    };
    let mut list = HostList::fresh(host).unwrap();
    let kept = list.state_list().clone();
    list.want(&copies[0], 0xC0);
    list.want(&copies[1], 0xC0);
    assert_eq!(list.moved(), [0, 0, 0, 0]);
    list.want(&copies[0], 0x4);
    unsafe { list.state_list().OMSetStencilRef(1) };
    unsafe { kept.OMSetStencilRef(2) };
    list.want(&copies[1], 0x4);
    assert_eq!(list.moved(), [2, 0, 0, 1]);
    let fetch = Scope {
        sync: [0x80, 0x800],
        access: [0x10, 0x200],
    };
    list.title_barrier(&[fetch]);
    list.want(&copies[0], 0xC0);
    assert_eq!(list.moved(), [3, 0, 0, 2]);
    unsafe {
        list.barrier_list()
            .ResourceBarrier(&[crate::list::barrier::every_access()]);
    }
    list.want(&copies[1], 0xC0);
    assert_eq!(list.moved(), [4, 0, 0, 3]);
    work(&list);
    assert!(list.worked_since_barrier());
    list.want(&copies[0], 0x4);
    assert_eq!(list.moved(), [5, 0, 1, 3]);
    list.title_barrier(&[fetch]);
    list.want(&copies[1], 0x4);
    assert!(!list.worked_since_barrier());
    assert_eq!(list.moved(), [6, 0, 1, 4]);
    work(&list);
    list.title_moves(true);
    list.want(&copies[0], 0xC0);
    list.title_moves(false);
    assert_eq!(list.moved(), [7, 1, 1, 4]);
    drop(kept);
    assert!(list.close().is_ok());
    assert_eq!(list.moved(), [0, 0, 0, 0]);
    assert!(list.reset().is_ok());
    assert!(!list.worked_since_barrier());
    list.recycle();
    drop(copies);
    for object in made {
        let release: unsafe extern "system" fn(*mut c_void) -> u32 =
            unsafe { method(object, 0x10) };
        assert_eq!(unsafe { release(object) }, 0);
    }
}
