//! Spec 07 3.5: copies of textures the title places in its own memory hold
//! only the levels the title views, with values of their own.

use std::ffi::c_void;
use std::sync::{Arc, PoisonError};

use windows::Win32::Graphics::Direct3D12::ID3D12Resource;
use windows::core::Interface;

use super::method;
use crate::descriptor::heap::{DescriptorHeap, heap_of};
use crate::descriptor::pc::{rebuild_slot, shifted};
use crate::descriptor::write::shader_resource;
use crate::list::handoff::{Run, Side};
use crate::list::host::HostList;
use crate::object::{Object, S_OK};
use crate::resource::copies::{
    Ask, DEPTH_STENCIL, Footprint, RENDER_TARGET, ask_upload, copy_of, detile_into,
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

/// Releases the title object at `object`, its last reference.
fn release(object: *mut c_void) {
    let call: unsafe extern "system" fn(*mut c_void) -> u32 = unsafe { method(object, 0x10) };
    assert_eq!(unsafe { call(object) }, 0);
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
    let description = texture(256, 256, 9, 28, 9, 0);
    let size = usize::try_from(layout(&description).unwrap().size).unwrap();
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
            &raw const description,
            0,
            std::ptr::null(),
            &ID3D12Resource::IID,
            &raw mut out,
        )
    };
    assert_eq!(made, S_OK);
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
