//! Spec 05 3.9 and spec 03's rings: target views of the title textures'
//! copies, with values of their own.

use std::ffi::c_void;
use std::mem::ManuallyDrop;

use windows::Win32::Graphics::Direct3D12::{
    D3D12_CLEAR_FLAG_DEPTH, D3D12_CLEAR_FLAG_STENCIL, D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
    D3D12_SUBRESOURCE_FOOTPRINT, D3D12_TEXTURE_COPY_LOCATION, D3D12_TEXTURE_COPY_LOCATION_0,
    D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT, D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
    ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;
use windows::core::Interface;

use super::method;
use crate::descriptor::record::{DEPTH_TAG, TARGET_TAG};
use crate::descriptor::write::{depth, render_target, target_record};
use crate::list::handoff::{Run, Side};
use crate::list::host::HostList;
use crate::memory::factory::{Kind, make};
use crate::object::S_OK;
use crate::resource::copies::{Ask, DEPTH_STENCIL, RENDER_TARGET, copy_of};
use crate::resource::formats::{ResourceDescription, typeless};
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
