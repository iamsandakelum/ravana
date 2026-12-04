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
    DEPTH_READ, DEPTH_WRITE, Target, depth_format, depth_state, in_ring, target_format, target_view,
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
/// access, and a transition's first half alone leaves its copy as it was.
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
    let state = unsafe { Object::<List>::state(list) };
    crate::list::handoff::whole(&[state], host).run(host);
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
/// access stays null.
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
    let heap: &DescriptorHeap = state;
    for slot in 0..4 {
        rebuild_slot(host, &card, heap, slot, true);
    }
    assert_eq!(
        (card.shows(0), card.shows(1), card.shows(2), card.shows(3)),
        (true, false, true, true)
    );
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
