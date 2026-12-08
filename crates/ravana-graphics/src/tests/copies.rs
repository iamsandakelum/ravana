//! Spec 07 3.3 and 3.4: PC copies of the title's textures, with values of
//! their own.

use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::sync::Arc;

use windows::Win32::Graphics::Direct3D12::{
    D3D12_BOX, D3D12_PLACED_SUBRESOURCE_FOOTPRINT, D3D12_SUBRESOURCE_FOOTPRINT,
    D3D12_TEXTURE_COPY_LOCATION, D3D12_TEXTURE_COPY_LOCATION_0,
    D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT, D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
    ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;
use windows::core::Interface;

use super::method;
use crate::host::Host;
use crate::list::handoff::{Run, Side, may_wait};
use crate::list::host::HostList;
use crate::memory::factory::{Kind, make};
use crate::object::S_OK;
use crate::resource::copies::{
    Ask, DENY_SHADER, DEPTH_STENCIL, Footprint, PcTexture, RENDER_TARGET, UNORDERED, Upload,
    ask_upload, clear_of, copy_of, detile_into, host_flags, host_format, initial_state,
    plane_format, staged, subresource, twin_format, twin_view_format,
};
use crate::resource::formats::{self, ResourceDescription};
use crate::resource::objects::create_at;

/// The host formats of copies: stand-ins only where the host refuses and
/// the copy renders or writes, typeless depth where shaders may read, the
/// console's 16-bit depth through the 24-bit one, and an sRGB format
/// written through unordered access as its typeless family.
#[test]
fn host_formats() {
    let refuses = |_: u32| true;
    let takes = |_: u32| false;
    assert_eq!(host_format(86, RENDER_TARGET, refuses), 27);
    assert_eq!(host_format(86, RENDER_TARGET, takes), 86);
    assert_eq!(host_format(115, 0, refuses), 115);
    assert_eq!(host_format(67, UNORDERED, refuses), 10);
    assert_eq!(host_format(45, DEPTH_STENCIL, takes), 44);
    assert_eq!(host_format(45, DEPTH_STENCIL | DENY_SHADER, takes), 45);
    assert_eq!(host_format(118, DEPTH_STENCIL, takes), 44);
    assert_eq!(host_format(119, DEPTH_STENCIL, takes), 46);
    assert_eq!(host_format(55, DEPTH_STENCIL, takes), 53);
    assert_eq!(host_format(29, UNORDERED, takes), 27);
    assert_eq!(host_format(29, RENDER_TARGET, takes), 27);
    assert_eq!(host_format(28, 0, takes), 27);
    assert_eq!(host_format(71, 0, takes), 70);
    assert_eq!(host_format(10, RENDER_TARGET, takes), 10);
}

/// The twins depth textures take, with descriptions of our own: the
/// family's typeless format for 32- and 16-bit depth asking unordered
/// access too; with a stencil plane, an 8-bit stencil twin and a depth
/// plane's twin, 16-bit for the console's 16-bit depth-stencil formats
/// and a 32-bit float for the others; none without both flags or
/// multisampled. Unordered views of a twin take its float, normalized or
/// 8-bit unsigned format for a depth or stencil format asked.
#[test]
fn depth_twin_formats() {
    let depth = |format: u32, flags: u32, samples: u32| ResourceDescription {
        dimension: 3,
        width: 64,
        height: 64,
        depth_or_array: 1,
        mips: 1,
        format,
        samples,
        flags,
        ..ResourceDescription::default()
    };
    let both = DEPTH_STENCIL | UNORDERED;
    assert_eq!(twin_format(&depth(40, both, 1)), Some(39));
    assert_eq!(twin_format(&depth(55, both, 1)), Some(53));
    assert_eq!(twin_format(&depth(45, both, 1)), Some(60));
    assert_eq!(twin_format(&depth(20, both, 1)), Some(60));
    assert_eq!(twin_format(&depth(118, both, 1)), Some(60));
    assert_eq!(twin_format(&depth(40, DEPTH_STENCIL, 1)), None);
    assert_eq!(twin_format(&depth(40, both, 4)), None);
    assert_eq!(twin_format(&depth(45, both, 4)), None);
    assert_eq!(plane_format(&depth(45, both, 1)), Some(39));
    assert_eq!(plane_format(&depth(20, both, 1)), Some(39));
    assert_eq!(plane_format(&depth(118, both, 1)), Some(53));
    assert_eq!(plane_format(&depth(40, both, 1)), None);
    assert_eq!(plane_format(&depth(45, DEPTH_STENCIL, 1)), None);
    assert_eq!(twin_view_format(60, 22), 62);
    assert_eq!(twin_view_format(60, 62), 62);
    assert_eq!(twin_view_format(39, 40), 41);
    assert_eq!(twin_view_format(39, 20), 41);
    assert_eq!(twin_view_format(39, 42), 42);
    assert_eq!(twin_view_format(53, 55), 56);
    assert_eq!(twin_view_format(53, 57), 57);
}

/// The flags and states a copy starts with: the console's own flags go,
/// depth with unordered access keeps depth alone, and states the flags
/// forbid or buffers alone take are dropped.
#[test]
fn flags_and_states() {
    assert_eq!(host_flags(0x30_0004), UNORDERED);
    assert_eq!(host_flags(DEPTH_STENCIL | UNORDERED), DEPTH_STENCIL);
    assert_eq!(
        host_flags(RENDER_TARGET | DENY_SHADER),
        RENDER_TARGET | DENY_SHADER
    );
    assert_eq!(initial_state(0x8, UNORDERED), 0x8);
    assert_eq!(initial_state(0x8, 0), 0);
    assert_eq!(initial_state(0x30, DEPTH_STENCIL), 0x30);
    assert_eq!(initial_state(0x30, RENDER_TARGET), 0);
    assert_eq!(initial_state(0xC0, DENY_SHADER), 0);
    assert_eq!(initial_state(0x0200_0043, 0), 0x40);
}

/// Clear values: colour words as floats in the PC format or its
/// stand-in, depth and stencil from the first two words of a depth copy.
#[test]
fn clear_values() {
    let colour = clear_of(
        [86, 0x3F80_0000, 0x3F00_0000, 0, 0x3E80_0000],
        RENDER_TARGET,
        |_| true,
    );
    assert_eq!(colour.Format.0, 28);
    assert_eq!(unsafe { colour.Anonymous.Color }, [1.0, 0.5, 0.0, 0.25]);
    let depth = clear_of([45, 0x3F40_0000, 0x7F, 0, 0], DEPTH_STENCIL, |_| false);
    assert_eq!(depth.Format.0, 45);
    let held = unsafe { depth.Anonymous.DepthStencil };
    assert_eq!((held.Depth, held.Stencil), (0.75, 0x7F));
}

/// On the card: a texture's copy is made once and found again with the
/// same serial, a peek at a texture with none finds none, and a buffer or
/// an address that is no resource has none.
#[test]
fn copies_are_made_once() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    if crate::host::host().is_none() {
        return;
    }
    let texture = |address: u64, width: u64| {
        let description = ResourceDescription {
            dimension: 3,
            width,
            height: 32,
            depth_or_array: 1,
            mips: 1,
            format: 28,
            samples: 1,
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
    };
    let first = texture(0x7710_0000_0000, 64);
    let second = texture(0x7710_0010_0000, 32);
    let at = first.expose_provenance();
    let made = unsafe { copy_of(at, Ask::Make) };
    let Some((copy, twin)) = made else {
        panic!("no copy of a 64 by 32 texture");
    };
    assert!(twin.is_none());
    assert_eq!(copy.format(), 27);
    let again = unsafe { copy_of(at, Ask::Peek) };
    assert_eq!(again.map(|(found, _)| found.serial()), Some(copy.serial()));
    assert!(unsafe { copy_of(second.expose_provenance(), Ask::Peek) }.is_none());
    let stranger = 0x1234_u64;
    assert!(unsafe { copy_of((&raw const stranger).expose_provenance(), Ask::Make) }.is_none());
    for made in [first, second] {
        let release: unsafe extern "system" fn(*mut c_void) -> u32 = unsafe { method(made, 0x10) };
        assert_eq!(unsafe { release(made) }, 0);
    }
}

/// Host subresources count levels first, then slices, then planes.
#[test]
fn subresources_in_the_hosts_order() {
    assert_eq!(subresource(0, 3, 2), (0, 0, 0));
    assert_eq!(subresource(4, 3, 2), (0, 1, 1));
    assert_eq!(subresource(6, 3, 2), (1, 0, 0));
    assert_eq!(subresource(11, 3, 2), (1, 2, 1));
}

/// Rows of a texture of two levels, `seed` making each level's bytes
/// its own.
fn pattern(width: usize, height: usize, seed: u8) -> Vec<u8> {
    (0..width * 4 * height)
        .map(|at| at.wrapping_mul(7).to_le_bytes()[0].wrapping_add(seed))
        .collect()
}

/// Title bytes laid out in the console's 4 KiB standard swizzle come back
/// as the rows they were tiled from, each level at its own footprint at
/// the host's 256-byte pitch.
#[test]
fn title_bytes_detile_into_staging() {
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
    let texture = formats::layout(&description).unwrap();
    let layer = &texture.planes[0];
    let start = usize::try_from(layer.offset).unwrap();
    let mut title = vec![0_u8; usize::try_from(texture.size).unwrap()];
    let level0 = pattern(64, 16, 1);
    let level1 = pattern(32, 8, 2);
    layer
        .layout
        .tile(&mut title[start..], 0, 0, &level0, 256, 256 * 16)
        .unwrap();
    layer
        .layout
        .tile(&mut title[start..], 1, 0, &level1, 128, 128 * 8)
        .unwrap();
    let footprints = [
        Footprint {
            offset: 0,
            row_pitch: 256,
            rows: 16,
            depth: 1,
        },
        Footprint {
            offset: 4096,
            row_pitch: 256,
            rows: 8,
            depth: 1,
        },
    ];
    let mut staging = vec![0_u8; 4096 + 256 * 8];
    detile_into(&texture, 1, &title, &footprints, &mut staging, 0).unwrap();
    for row in 0..16 {
        assert_eq!(
            staging[row * 256..row * 256 + 256],
            level0[row * 256..row * 256 + 256]
        );
    }
    for row in 0..8 {
        let at = 4096 + row * 256;
        assert_eq!(staging[at..at + 128], level1[row * 128..row * 128 + 128]);
    }
}

/// The host's total for a staging buffer ends at the last row's bytes,
/// not its pitch: a 1 by 1 texture detiles into four bytes at a 256-byte
/// pitch, and three are too few.
#[test]
fn staging_ends_at_the_last_rows_bytes() {
    let description = ResourceDescription {
        dimension: 3,
        width: 1,
        height: 1,
        depth_or_array: 1,
        mips: 1,
        format: 28,
        samples: 1,
        layout: 0x105,
        ..ResourceDescription::default()
    };
    let texture = formats::layout(&description).unwrap();
    let layer = &texture.planes[0];
    let start = usize::try_from(layer.offset).unwrap();
    let mut title = vec![0_u8; usize::try_from(texture.size).unwrap()];
    layer
        .layout
        .tile(&mut title[start..], 0, 0, &[9, 8, 7, 6], 4, 4)
        .unwrap();
    let footprint = Footprint {
        offset: 0,
        row_pitch: 256,
        rows: 1,
        depth: 1,
    };
    let mut staging = [0_u8; 4];
    detile_into(&texture, 1, &title, &[footprint], &mut staging, 0).unwrap();
    assert_eq!(staging, [9, 8, 7, 6]);
    let mut short = [0_u8; 3];
    assert!(detile_into(&texture, 1, &title, &[footprint], &mut short, 0).is_err());
}

/// On the card, a texture whose rows are narrower than the host's
/// 256-byte pitch, 24 texels across and two rows down, is staged for its
/// upload, each row at its pitch.
#[test]
fn narrow_rows_are_staged() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let description = ResourceDescription {
        dimension: 3,
        width: 24,
        height: 2,
        depth_or_array: 1,
        mips: 1,
        format: 28,
        samples: 1,
        layout: 0x105,
        ..ResourceDescription::default()
    };
    let texture = formats::layout(&description).unwrap();
    let layer = &texture.planes[0];
    let start = usize::try_from(layer.offset).unwrap();
    let mut title = vec![0_u8; usize::try_from(texture.size).unwrap() + (64 << 10)];
    let base = title
        .as_ptr()
        .expose_provenance()
        .next_multiple_of(64 << 10);
    let skip = base - title.as_ptr().expose_provenance();
    let rows = pattern(24, 2, 5);
    layer
        .layout
        .tile(&mut title[skip + start..], 0, 0, &rows, 96, 96 * 2)
        .unwrap();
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
    let (copy, _) = unsafe { copy_of(out.expose_provenance(), Ask::Make) }.unwrap();
    let upload = Upload {
        copy,
        address: base as u64,
        description,
        now: false,
        source: false,
        kept: false,
        changed: false,
    };
    let staged = staged(host, &upload).unwrap();
    assert_eq!(staged.placed[0].Footprint.RowPitch, 256);
    let read = std::ptr::with_exposed_provenance::<u8>(staged.buffer.cpu);
    let landed = unsafe { std::slice::from_raw_parts(read, 256 + 96) };
    assert_eq!(landed[..96], rows[..96]);
    assert_eq!(landed[256..], rows[96..]);
    drop((staged, upload));
    let release: unsafe extern "system" fn(*mut c_void) -> u32 = unsafe { method(out, 0x10) };
    assert_eq!(unsafe { release(out) }, 0);
    drop(title);
}

/// Records on `list` a read-back of the first `width` by `height` texels,
/// four bytes each, of the first level of `copy` into `back`, the copy
/// wanted in copy-source.
fn copy_out(
    list: &mut HostList,
    copy: &Arc<PcTexture>,
    back: &ID3D12Resource,
    (width, height): (u32, u32),
) {
    list.want(copy, 0x800);
    let target = D3D12_TEXTURE_COPY_LOCATION {
        pResource: ManuallyDrop::new(Some(back.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                Offset: 0,
                Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                    Format: DXGI_FORMAT(28),
                    Width: width,
                    Height: height,
                    Depth: 1,
                    RowPitch: width * 4,
                },
            },
        },
    };
    let source = D3D12_TEXTURE_COPY_LOCATION {
        pResource: ManuallyDrop::new(Some(copy.texture().clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            SubresourceIndex: 0,
        },
    };
    let corner = D3D12_BOX {
        left: 0,
        top: 0,
        front: 0,
        right: width,
        bottom: height,
        back: 1,
    };
    unsafe {
        list.list().CopyTextureRegion(
            &raw const target,
            0,
            0,
            0,
            &raw const source,
            Some(&raw const corner),
        );
    }
    drop(ManuallyDrop::into_inner(target.pResource));
    drop(ManuallyDrop::into_inner(source.pResource));
}

/// Runs on `host` one PC list that asks for the upload of the texture at
/// `resource` and reads its copy's first level back: the rows read, the
/// copy's uploads so far and its tracked state after.
fn upload_round(host: &Host, resource: usize) -> (Vec<u8>, u32, u32) {
    let back = make(host, Kind::ReadBack, 256 * 16).unwrap();
    let mut list = HostList::fresh(host).unwrap();
    assert!(unsafe { ask_upload(&mut list, resource) });
    assert!(unsafe { ask_upload(&mut list, resource) });
    assert_eq!(list.uploads().len(), 1);
    let (copy, _) = unsafe { copy_of(resource, Ask::Peek) }.unwrap();
    copy_out(&mut list, &copy, &back.resource, (64, 16));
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
    let landed = unsafe { std::slice::from_raw_parts(read, 256 * 16) }.to_vec();
    (landed, copy.uploads(), copy.state())
}

/// Runs on `host` one PC list for which the pass over textures picked by
/// index asks the upload of the texture at `resource`, reading its copy's
/// first level back when it was asked: the rows read and the copy's
/// uploads so far; none when the pass did not ask it.
fn pass_round(host: &Host, resource: usize) -> Option<(Vec<u8>, u32)> {
    let mut list = HostList::fresh(host).unwrap();
    if !unsafe { crate::resource::copies::ask_upload_ahead(&mut list, resource) } {
        assert!(list.uploads().is_empty());
        list.recycle();
        return None;
    }
    let back = make(host, Kind::ReadBack, 256 * 16).unwrap();
    let (copy, _) = unsafe { copy_of(resource, Ask::Peek) }.unwrap();
    copy_out(&mut list, &copy, &back.resource, (64, 16));
    assert!(list.close().is_ok());
    Run {
        sides: vec![Side {
            host: list,
            uploads: Vec::new(),
        }],
        order: vec![0],
    }
    .run(host);
    let read = std::ptr::with_exposed_provenance::<u8>(back.cpu);
    let landed = unsafe { std::slice::from_raw_parts(read, 256 * 16) }.to_vec();
    Some((landed, copy.uploads()))
}

/// On the card: a texture placed at an address in the console's 4 KiB
/// standard swizzle, asked to be uploaded by a PC list that then reads it
/// back, is uploaded in the list's lead-in at submission, its copy cut
/// from a block of the card's memory and its first upload after the
/// aliasing barrier that takes: the first level read back holds the rows
/// its title memory was tiled from, and the copy is left in copy-source. Asked again with its memory as it was, it is
/// not uploaded; with new rows tiled in, it is; once the card wrote the
/// copy, an upload is refused.
#[test]
fn uploads_bring_title_bytes_to_the_card() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let description = ResourceDescription {
        dimension: 3,
        width: 64,
        height: 16,
        depth_or_array: 1,
        mips: 1,
        format: 28,
        samples: 1,
        layout: 0x105,
        ..ResourceDescription::default()
    };
    let texture = formats::layout(&description).unwrap();
    let layer = &texture.planes[0];
    let start = usize::try_from(layer.offset).unwrap();
    let mut title = vec![0_u8; usize::try_from(texture.size).unwrap() + (64 << 10)];
    let base = title
        .as_ptr()
        .expose_provenance()
        .next_multiple_of(64 << 10);
    let skip = base - title.as_ptr().expose_provenance();
    let rows = pattern(64, 16, 3);
    layer
        .layout
        .tile(&mut title[skip + start..], 0, 0, &rows, 256, 256 * 16)
        .unwrap();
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
    assert_eq!(upload_round(host, resource), (rows.clone(), 1, 0x800));
    let (pooled, _) = unsafe { copy_of(resource, Ask::Peek) }.unwrap();
    assert!(crate::resource::pool::in_card_block(pooled.texture()));
    drop(pooled);
    assert_eq!(upload_round(host, resource), (rows, 1, 0x800));
    let fresh = pattern(64, 16, 9);
    layer
        .layout
        .tile(&mut title[skip + start..], 0, 0, &fresh, 256, 256 * 16)
        .unwrap();
    assert_eq!(upload_round(host, resource), (fresh, 2, 0x800));
    let (copy, _) = unsafe { copy_of(resource, Ask::Peek) }.unwrap();
    copy.mark_written();
    let mut list = HostList::fresh(host).unwrap();
    assert!(!unsafe { ask_upload(&mut list, resource) });
    assert!(list.uploads().is_empty());
    drop((copy, list));
    let release: unsafe extern "system" fn(*mut c_void) -> u32 = unsafe { method(out, 0x10) };
    assert_eq!(unsafe { release(out) }, 0);
    drop(title);
}

/// On the card, spec 07 3.8 staged once per submission: two lists of one
/// submission that both ask for the upload of a texture never uploaded
/// have it staged and uploaded once, in the first list's lead-in, and both
/// read back the rows its title memory was tiled from.
#[test]
fn a_submission_uploads_a_texture_once() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let description = ResourceDescription {
        dimension: 3,
        width: 64,
        height: 16,
        depth_or_array: 1,
        mips: 1,
        format: 28,
        samples: 1,
        layout: 0x105,
        ..ResourceDescription::default()
    };
    let texture = formats::layout(&description).unwrap();
    let layer = &texture.planes[0];
    let start = usize::try_from(layer.offset).unwrap();
    let mut title = vec![0_u8; usize::try_from(texture.size).unwrap() + (64 << 10)];
    let base = title
        .as_ptr()
        .expose_provenance()
        .next_multiple_of(64 << 10);
    let skip = base - title.as_ptr().expose_provenance();
    let rows = pattern(64, 16, 5);
    layer
        .layout
        .tile(&mut title[skip + start..], 0, 0, &rows, 256, 256 * 16)
        .unwrap();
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
    let backs = [
        make(host, Kind::ReadBack, 256 * 16).unwrap(),
        make(host, Kind::ReadBack, 256 * 16).unwrap(),
    ];
    let mut sides = Vec::new();
    for back in &backs {
        let mut list = HostList::fresh(host).unwrap();
        assert!(unsafe { ask_upload(&mut list, resource) });
        let (copy, _) = unsafe { copy_of(resource, Ask::Peek) }.unwrap();
        copy_out(&mut list, &copy, &back.resource, (64, 16));
        assert!(list.close().is_ok());
        sides.push(Side {
            host: list,
            uploads: Vec::new(),
        });
    }
    let run = Run {
        sides,
        order: vec![0, 1],
    };
    run.run(host);
    for back in &backs {
        let read = std::ptr::with_exposed_provenance::<u8>(back.cpu);
        assert_eq!(unsafe { std::slice::from_raw_parts(read, 256 * 16) }, rows);
    }
    let (copy, _) = unsafe { copy_of(resource, Ask::Peek) }.unwrap();
    assert_eq!(copy.uploads(), 1);
    drop(copy);
    let release: unsafe extern "system" fn(*mut c_void) -> u32 = unsafe { method(out, 0x10) };
    assert_eq!(unsafe { release(out) }, 0);
    drop(title);
}

/// On the card, spec 07's uploads ahead of the lists: with slots waiting
/// for their copies, the first upload the pass over textures picked by
/// index asks for of a texture never used goes ahead of the list instead
/// of into its uploads, and once it has landed the copy is filled, on the
/// card, uploaded once and left in the common state, and a list after it
/// reads back the rows its title memory was tiled from.
#[test]
fn first_uploads_go_ahead_of_the_lists() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let description = ResourceDescription {
        dimension: 3,
        width: 64,
        height: 16,
        depth_or_array: 1,
        mips: 1,
        format: 28,
        samples: 1,
        layout: 0x105,
        ..ResourceDescription::default()
    };
    let texture = formats::layout(&description).unwrap();
    let layer = &texture.planes[0];
    let start = usize::try_from(layer.offset).unwrap();
    let mut title = vec![0_u8; usize::try_from(texture.size).unwrap() + (64 << 10)];
    let base = title
        .as_ptr()
        .expose_provenance()
        .next_multiple_of(64 << 10);
    let skip = base - title.as_ptr().expose_provenance();
    let rows = pattern(64, 16, 7);
    layer
        .layout
        .tile(&mut title[skip + start..], 0, 0, &rows, 256, 256 * 16)
        .unwrap();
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
    crate::descriptor::standin::set_on(true);
    let mut asking = HostList::fresh(host).unwrap();
    let asked = unsafe { crate::resource::copies::ask_upload_ahead(&mut asking, resource) };
    let went = asking.uploads().is_empty();
    let (copy, _) = unsafe { copy_of(resource, Ask::Peek) }.unwrap();
    crate::resource::ahead::wait_for(&copy);
    crate::descriptor::standin::set_on(false);
    asking.recycle();
    assert!(asked && went);
    assert!(copy.filled() && crate::resource::copies::on_card(&copy));
    assert_eq!((copy.uploads(), copy.state()), (1, 0));
    let back = make(host, Kind::ReadBack, 256 * 16).unwrap();
    let mut list = HostList::fresh(host).unwrap();
    copy_out(&mut list, &copy, &back.resource, (64, 16));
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
    assert_eq!(unsafe { std::slice::from_raw_parts(read, 256 * 16) }, rows);
    drop(copy);
    let release: unsafe extern "system" fn(*mut c_void) -> u32 = unsafe { method(out, 0x10) };
    assert_eq!(unsafe { release(out) }, 0);
    drop(title);
}

/// On the card, the reference's upload ahead recording its staging buffer
/// whatever it read: a texture of 64 KiB whose memory holds only its first
/// page, all zero, stages nothing, so its upload ahead records the copy's
/// blank; the copy reads back mid grey with cover just under a half, is
/// not taken as filled, and its next asking reads title memory again.
#[test]
fn uploads_ahead_that_stage_nothing_record_the_blank() {
    use ravana_sys::vm::{self, Placement};
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    ravana_watch::fault::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let description = ResourceDescription {
        dimension: 3,
        width: 256,
        height: 64,
        depth_or_array: 1,
        mips: 1,
        format: 28,
        samples: 1,
        layout: 0x105,
        ..ResourceDescription::default()
    };
    let base = vm::allocate(None, 64 << 10, 0x2000, 0x04, Placement::ANYWHERE).unwrap();
    vm::allocate(Some(base), 4 << 10, 0x1000, 0x04, Placement::ANYWHERE).unwrap();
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
    crate::descriptor::standin::set_on(true);
    let mut asking = HostList::fresh(host).unwrap();
    let asked = unsafe { crate::resource::copies::ask_upload_ahead(&mut asking, resource) };
    let went = asking.uploads().is_empty();
    let (copy, _) = unsafe { copy_of(resource, Ask::Peek) }.unwrap();
    crate::resource::ahead::wait_for(&copy);
    crate::descriptor::standin::set_on(false);
    asking.recycle();
    assert!(asked && went);
    assert!(!copy.filled());
    let back = make(host, Kind::ReadBack, 1024 * 64).unwrap();
    let mut list = HostList::fresh(host).unwrap();
    copy_out(&mut list, &copy, &back.resource, (256, 64));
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
    let texels = unsafe { std::slice::from_raw_parts(read, 1024 * 64) };
    assert!(
        texels
            .as_chunks::<4>()
            .0
            .iter()
            .all(|texel| *texel == [0x80, 0x80, 0x80, 0x7F])
    );
    drop(copy);
    let release: unsafe extern "system" fn(*mut c_void) -> u32 = unsafe { method(out, 0x10) };
    assert_eq!(unsafe { release(out) }, 0);
    unsafe { vm::free(base, 0, 0x8000) }.unwrap();
}

/// On the card, spec 07 3.8's check made by the pass over textures picked
/// by index: a texture in write-watched title memory, uploaded once, is
/// not asked again by the pass while the write log sees no write to it,
/// nor when the bytes written are those its copy holds, nor after, its
/// copy noted as holding them; with new rows written it is asked, staged
/// at submission and read back as those rows, and then not asked again;
/// with the looks held off, as `RAVANA_PASS_LOOKS=0` holds them, it is
/// asked again and its submission finds nothing to upload.
#[test]
fn the_pass_asks_only_changed_textures() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let description = ResourceDescription {
        dimension: 3,
        width: 64,
        height: 16,
        depth_or_array: 1,
        mips: 1,
        format: 28,
        samples: 1,
        layout: 0x105,
        ..ResourceDescription::default()
    };
    let texture = formats::layout(&description).unwrap();
    let bytes = usize::try_from(texture.size).unwrap();
    let placement = ravana_sys::vm::Placement {
        lowest: 0x1C_0000_0000,
        highest: (1 << 37) - 1,
        alignment: 64 << 10,
        top_down: false,
    };
    let reserved = bytes.next_multiple_of(64 << 10);
    let Ok(memory) = ravana_sys::vm::allocate(None, reserved, 0x20_3000, 0x04, placement) else {
        return;
    };
    let layer = &texture.planes[0];
    let start = usize::try_from(layer.offset).unwrap();
    let write_rows = |seed: u8| {
        let rows = pattern(64, 16, seed);
        let mut tiled = vec![0_u8; bytes];
        layer
            .layout
            .tile(&mut tiled[start..], 0, 0, &rows, 256, 256 * 16)
            .unwrap();
        assert!(ravana_sys::safe::write(memory, &tiled));
        rows
    };
    let rows = write_rows(4);
    let mut out = std::ptr::null_mut();
    let made = unsafe {
        create_at(
            std::ptr::null_mut(),
            u64::try_from(memory).unwrap(),
            &raw const description,
            0,
            std::ptr::null(),
            &ID3D12Resource::IID,
            &raw mut out,
        )
    };
    assert_eq!(made, S_OK);
    let resource = out.expose_provenance();
    assert_eq!(upload_round(host, resource), (rows.clone(), 1, 0x800));
    assert_eq!(pass_round(host, resource), None);
    assert_eq!(write_rows(4), rows);
    assert_eq!(pass_round(host, resource), None);
    assert_eq!(pass_round(host, resource), None);
    let fresh = write_rows(6);
    assert_eq!(pass_round(host, resource), Some((fresh.clone(), 2)));
    assert_eq!(pass_round(host, resource), None);
    crate::resource::copies::LOOKS_HELD_OFF.store(true, std::sync::atomic::Ordering::Relaxed);
    let asked = pass_round(host, resource);
    crate::resource::copies::LOOKS_HELD_OFF.store(false, std::sync::atomic::Ordering::Relaxed);
    assert_eq!(asked, Some((fresh, 2)));
    let release: unsafe extern "system" fn(*mut c_void) -> u32 = unsafe { method(out, 0x10) };
    assert_eq!(unsafe { release(out) }, 0);
    let _ = unsafe { ravana_sys::vm::free(memory, 0, 0x8000) };
}

/// On the card, spec 07's first uploads ahead at submission: a first
/// upload the pass asked while it could not go ahead, the waits off,
/// reaches the submission still free to wait and goes ahead of the lists
/// there, the copy queue leaving its copy filled in the common state; one
/// a later list of the same submission also asks, reading it there, is
/// joined to that ask and uploaded in the first list's lead-in instead,
/// its copy left in copy-dest.
#[test]
fn first_uploads_that_may_wait_go_ahead_at_submission() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let (ahead_memory, ahead) = placed_square(0);
    let (joined_memory, joined) = placed_square(0);
    crate::descriptor::standin::set_on(false);
    let mut first = HostList::fresh(host).unwrap();
    for made in [ahead, joined] {
        let resource = made.expose_provenance();
        assert!(unsafe { crate::resource::copies::ask_upload_ahead(&mut first, resource) });
    }
    assert!(first.uploads().iter().all(may_wait));
    let mut second = HostList::fresh(host).unwrap();
    assert!(unsafe { ask_upload(&mut second, joined.expose_provenance()) });
    assert!(first.close().is_ok() && second.close().is_ok());
    crate::descriptor::standin::set_on(true);
    Run {
        sides: vec![
            Side {
                host: first,
                uploads: Vec::new(),
            },
            Side {
                host: second,
                uploads: Vec::new(),
            },
        ],
        order: vec![0, 1],
    }
    .run(host);
    let (went, _) = unsafe { copy_of(ahead.expose_provenance(), Ask::Peek) }.unwrap();
    crate::resource::ahead::wait_for(&went);
    crate::descriptor::standin::set_on(false);
    let (stayed, _) = unsafe { copy_of(joined.expose_provenance(), Ask::Peek) }.unwrap();
    assert!(went.filled() && stayed.filled());
    assert_eq!((went.uploads(), went.state()), (1, 0));
    assert_eq!((stayed.uploads(), stayed.state()), (1, 0x400));
    drop((went, stayed));
    for made in [ahead, joined] {
        let release: unsafe extern "system" fn(*mut c_void) -> u32 = unsafe { method(made, 0x10) };
        assert_eq!(unsafe { release(made) }, 0);
    }
    drop((ahead_memory, joined_memory));
}

/// On the card, spec 07 3.4 step 9 and 3.14 step 7: a copy made while this
/// thread asks for the PC's memory, of a texture past half a block, which
/// no free space of the card's blocks takes first, lies there, in a
/// custom heap of the PC's memory, takes its upload and reads back as the
/// rows its title memory was tiled from; let go on the way back to the
/// card, it is made on the card at its next use.
#[test]
fn copies_in_pc_memory_go_back_to_the_card() {
    use crate::resource::copies::{back_to_card, in_pc_mode};
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_CUSTOM, D3D12_MEMORY_POOL_L0,
    };
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let description = ResourceDescription {
        dimension: 3,
        width: 4096,
        height: 2064,
        depth_or_array: 1,
        mips: 1,
        format: 28,
        samples: 1,
        layout: 0x105,
        ..ResourceDescription::default()
    };
    let texture = formats::layout(&description).unwrap();
    let layer = &texture.planes[0];
    let start = usize::try_from(layer.offset).unwrap();
    let mut title = vec![0_u8; usize::try_from(texture.size).unwrap() + (64 << 10)];
    let base = title
        .as_ptr()
        .expose_provenance()
        .next_multiple_of(64 << 10);
    let skip = base - title.as_ptr().expose_provenance();
    let pitch = 4096 * 4;
    let whole = pattern(4096, 2064, 7);
    layer
        .layout
        .tile(
            &mut title[skip + start..],
            0,
            0,
            &whole,
            pitch,
            pitch * 2064,
        )
        .unwrap();
    let rows: Vec<u8> = whole
        .chunks(pitch)
        .take(16)
        .flat_map(|row| row[..256].iter().copied())
        .collect();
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
    let (copy, _) = in_pc_mode(|| unsafe { copy_of(resource, Ask::Make) }).unwrap();
    assert!(copy.in_pc());
    let mut properties = D3D12_HEAP_PROPERTIES::default();
    unsafe {
        copy.texture()
            .GetHeapProperties(Some(&raw mut properties), None)
    }
    .unwrap();
    assert_eq!(
        (properties.Type, properties.MemoryPoolPreference),
        (D3D12_HEAP_TYPE_CUSTOM, D3D12_MEMORY_POOL_L0)
    );
    drop(copy);
    assert_eq!(upload_round(host, resource).0, rows);
    assert!(back_to_card(u64::MAX, u64::MAX, u64::MAX).0 >= 1);
    assert!(unsafe { copy_of(resource, Ask::Peek) }.is_none());
    let (again, _) = unsafe { copy_of(resource, Ask::Make) }.unwrap();
    assert!(!again.in_pc());
    drop(again);
    let release: unsafe extern "system" fn(*mut c_void) -> u32 = unsafe { method(out, 0x10) };
    assert_eq!(unsafe { release(out) }, 0);
    drop(title);
}

/// On the card: uploads that may wait, first uploads of ten textures,
/// staged a round at a time on the wide helpers, stage the same bytes as
/// the same uploads of the same textures staged one at a time on this
/// thread: as many, in the same order, each with the same digest and the
/// same bytes in the footprints of its staging buffer.
#[test]
fn uploads_that_may_wait_stage_alike_on_the_helpers() {
    use super::copy_slots::{pattern, title_image, title_texture};
    use crate::list::handoff::{force_staging_wide, stage_waiting};
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let made = |seed: u8| {
        let (memory, texture) = title_texture(&pattern(seed));
        let base = memory
            .as_ptr()
            .expose_provenance()
            .next_multiple_of(64 << 10);
        let (copy, _) = unsafe { copy_of(texture.expose_provenance(), Ask::Make) }.unwrap();
        let (description, _) = title_image(&pattern(seed));
        let upload = Upload {
            copy,
            address: base as u64,
            description,
            now: false,
            kept: false,
            changed: false,
            source: false,
        };
        (memory, texture, upload)
    };
    let mut staged = Vec::new();
    let mut kept = Vec::new();
    for wide in [false, true] {
        let set: Vec<_> = (0..10_u8).map(|seed| made(70 + seed)).collect();
        let waiting = set
            .iter()
            .map(|(_, _, upload)| (0, upload.clone()))
            .collect();
        let mut sides = vec![Vec::new()];
        let mut bytes = 0;
        force_staging_wide(Some(wide));
        stage_waiting(host, waiting, &mut sides, &mut bytes);
        force_staging_wide(None);
        staged.push((sides.pop().unwrap(), bytes));
        kept.push(set);
    }
    let read = |found: &crate::resource::copies::Staged| {
        found
            .placed
            .iter()
            .flat_map(|place| {
                let footprint = place.Footprint;
                let rows = u64::from(footprint.Height) * u64::from(footprint.Depth);
                let length = u64::from(footprint.RowPitch) * rows;
                let at = found.buffer.cpu + usize::try_from(place.Offset).unwrap();
                let at = std::ptr::with_exposed_provenance::<u8>(at);
                unsafe { std::slice::from_raw_parts(at, usize::try_from(length).unwrap()) }.to_vec()
            })
            .collect::<Vec<u8>>()
    };
    let (alone, wide) = (&staged[0], &staged[1]);
    let same = alone.0.len() == wide.0.len()
        && alone.0.iter().zip(&wide.0).all(|((_, one), (_, other))| {
            one.digest() == other.digest() && read(one) == read(other)
        });
    let counts = (alone.0.len(), wide.0.len(), alone.1 == wide.1);
    for (sides, _) in staged {
        for (_, found) in sides {
            crate::memory::factory::give_back(found.buffer);
        }
    }
    for set in kept {
        for (memory, texture, upload) in set {
            drop(upload);
            assert_eq!(super::copy_slots::release(texture), 0);
            drop(memory);
        }
    }
    assert_eq!(counts, (10, 10, true));
    assert!(same, "the helpers staged other bytes");
}

/// On the card: ten textures in one write-watched allocation, asked of
/// the write log in one batch, have the title memory each upload reads
/// answered from the log while the batch stands and not once it ends, and
/// stage the same bytes as the same uploads staged without a batch: as
/// many, in the same order, each with the same digest and the same bytes
/// in the footprints of its staging buffer.
#[test]
fn uploads_asked_in_one_batch_stage_alike() {
    use super::copy_slots::{pattern, title_image, title_texture_at};
    use crate::list::handoff::{ask_staged_together, stage_waiting, upload_spans};
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let block = 64 << 10;
    let placement = ravana_sys::vm::Placement {
        lowest: 0x1E_8000_0000,
        highest: (1 << 37) - 1,
        alignment: block,
        top_down: false,
    };
    let memory = ravana_sys::vm::allocate(None, 20 * block, 0x20_3000, 0x04, placement)
        .expect("the tests' memory could not be had");
    let made = |at: usize, seed: u8| {
        let (description, image) = title_image(&pattern(seed));
        assert!(ravana_sys::safe::write(at, &image));
        let texture = title_texture_at(at, &description);
        let (copy, _) = unsafe { copy_of(texture.expose_provenance(), Ask::Make) }.unwrap();
        let upload = Upload {
            copy,
            address: at as u64,
            description,
            now: false,
            kept: false,
            changed: false,
            source: false,
        };
        (texture, upload)
    };
    let mut staged = Vec::new();
    let mut kept = Vec::new();
    for (round, batch) in [false, true].into_iter().enumerate() {
        let set: Vec<_> = (0..10_u8)
            .map(|seed| {
                made(
                    memory + (round * 10 + usize::from(seed)) * block,
                    110 + seed,
                )
            })
            .collect();
        let waiting: Vec<_> = set.iter().map(|(_, upload)| (0, upload.clone())).collect();
        let spans = upload_spans(&waiting);
        assert_eq!(spans.len(), 10);
        if batch {
            assert_eq!(ask_staged_together(&spans), 10);
            assert!(
                spans
                    .iter()
                    .all(|&(from, to)| ravana_watch::ask::covered(from, to))
            );
        }
        let mut sides = vec![Vec::new()];
        let mut bytes = 0;
        stage_waiting(host, waiting, &mut sides, &mut bytes);
        if batch {
            ravana_watch::ask::end_batch();
            assert!(
                !spans
                    .iter()
                    .any(|&(from, to)| ravana_watch::ask::covered(from, to))
            );
        }
        staged.push((sides.pop().unwrap(), bytes));
        kept.push(set);
    }
    let (counts, same) = staged_alike(staged);
    for set in kept {
        for (texture, upload) in set {
            drop(upload);
            assert_eq!(super::copy_slots::release(texture), 0);
        }
    }
    let _ = unsafe { ravana_sys::vm::free(memory, 0, 0x8000) };
    assert_eq!(counts, (10, 10, true));
    assert!(same, "the batch staged other bytes");
}

/// What two stagings of the same uploads in `staged`, each with its bytes,
/// came to: how many each staged and whether their bytes agree, and
/// whether every staged upload has the same digest and the same bytes in
/// the footprints of its staging buffer as the other's; the staging
/// buffers given back.
fn staged_alike(
    staged: Vec<(Vec<(Upload, crate::resource::copies::Staged)>, u64)>,
) -> ((usize, usize, bool), bool) {
    let read = |found: &crate::resource::copies::Staged| {
        found
            .placed
            .iter()
            .flat_map(|place| {
                let footprint = place.Footprint;
                let rows = u64::from(footprint.Height) * u64::from(footprint.Depth);
                let length = u64::from(footprint.RowPitch) * rows;
                let at = found.buffer.cpu + usize::try_from(place.Offset).unwrap();
                let at = std::ptr::with_exposed_provenance::<u8>(at);
                unsafe { std::slice::from_raw_parts(at, usize::try_from(length).unwrap()) }.to_vec()
            })
            .collect::<Vec<u8>>()
    };
    let (first, second) = (&staged[0], &staged[1]);
    let same = first.0.len() == second.0.len()
        && first.0.iter().zip(&second.0).all(|((_, one), (_, other))| {
            one.digest() == other.digest() && read(one) == read(other)
        });
    let counts = (first.0.len(), second.0.len(), first.1 == second.1);
    for (sides, _) in staged {
        for (_, found) in sides {
            crate::memory::factory::give_back(found.buffer);
        }
    }
    (counts, same)
}

/// A 64 by 16 texture with one level in format 28 and `flags`, placed in
/// title memory of its own: that memory, which outlives it, and its object.
fn placed_square(flags: u32) -> (Vec<u8>, *mut c_void) {
    let description = ResourceDescription {
        dimension: 3,
        width: 64,
        height: 16,
        depth_or_array: 1,
        mips: 1,
        format: 28,
        samples: 1,
        layout: 0x105,
        flags,
        ..ResourceDescription::default()
    };
    let bytes = formats::layout(&description).unwrap().size;
    let title = vec![0_u8; usize::try_from(bytes).unwrap() + (64 << 10)];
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
    (title, out)
}

/// Lets the relay land again once dropped, so a test that held it never
/// leaves it held, however it ends.
struct RelayHeld;

impl RelayHeld {
    /// Holds the relay from landing anything.
    fn take() -> Self {
        crate::list::flights::hold_relay(true);
        Self
    }
}

impl Drop for RelayHeld {
    /// Lets the relay land again.
    fn drop(&mut self) {
        crate::list::flights::hold_relay(false);
    }
}

/// Runs on `host` one PC list that asks for the upload of the texture at
/// `resource` and reads its first level back into `back`.
fn ask_and_read(host: &Host, resource: usize, back: &ID3D12Resource) {
    let mut list = HostList::fresh(host).unwrap();
    assert!(unsafe { ask_upload(&mut list, resource) });
    let (copy, _) = unsafe { copy_of(resource, Ask::Peek) }.unwrap();
    copy_out(&mut list, &copy, back, (64, 16));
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

/// On the card with flights on and the cap on lead-ins' staging at one
/// byte for this thread: a submission whose lead-in uploads a texture
/// holds its staging buffer on the card until it lands; the next, asking
/// an upload that may not wait while the relay is held, waits for room
/// until a watcher that sees it waiting lets the relay land the first, and
/// then stages its own; both read back their textures' bytes, and once
/// both have landed what they held is given back.
#[test]
fn staging_past_its_cap_waits_for_flights() {
    use crate::list::{flights, staging};
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let (mut first_memory, first) = placed_square(0);
    let (mut second_memory, second) = placed_square(0);
    first_memory.fill(3);
    second_memory.fill(4);
    let backs = [
        make(host, Kind::ReadBack, 256 * 16).unwrap(),
        make(host, Kind::ReadBack, 256 * 16).unwrap(),
    ];
    flights::force(true);
    staging::force(Some(1));
    let before = staging::held();
    let relay = RelayHeld::take();
    ask_and_read(host, first.expose_provenance(), &backs[0].resource);
    let holding = staging::held();
    let watcher = std::thread::spawn(move || {
        let seen = staging::wait_until_waiting(std::time::Duration::from_secs(5));
        drop(relay);
        seen
    });
    ask_and_read(host, second.expose_provenance(), &backs[1].resource);
    let waited = watcher.join().unwrap();
    flights::drain();
    let after = staging::held();
    flights::force(false);
    staging::force(None);
    let read = |back: &crate::memory::factory::Buffer| {
        let at = std::ptr::with_exposed_provenance::<u8>(back.cpu);
        unsafe { std::slice::from_raw_parts(at, 256 * 16) }.to_vec()
    };
    let rows = [read(&backs[0]), read(&backs[1])];
    for made in [first, second] {
        let release: unsafe extern "system" fn(*mut c_void) -> u32 = unsafe { method(made, 0x10) };
        assert_eq!(unsafe { release(made) }, 0);
    }
    drop((first_memory, second_memory));
    assert!(holding > before, "the first lead-in held no staging");
    assert!(waited, "the second submission did not wait for room");
    assert_eq!(after, before);
    assert_eq!(rows, [vec![3_u8; 256 * 16], vec![4_u8; 256 * 16]]);
}

/// On the card, as the reference makes copies whatever the room: while
/// the room's accounts leave none on the card or in the PC's memory, a
/// game-filled texture's copy is made on the card all the same, counted
/// as made past the line, and a render target's too; a buffer object's
/// copy waits, and is made at its next asking once the figures leave
/// room again.
#[test]
fn texture_copies_are_made_without_room() {
    use crate::memory::table::{find, register, unregister};
    use crate::resource::copies::totals;
    use crate::resource::room::{has_room, pc_has_room, read};
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let (filled_memory, filled) = placed_square(0);
    let (target_memory, target) = placed_square(RENDER_TARGET);
    let memory = vec![0_u8; 64 << 10];
    let start = u64::try_from(memory.as_ptr().expose_provenance()).unwrap();
    let object = 0x5150_0070_usize;
    register(start, 64 << 10, object);
    let full = (100_u64 << 30, 1_u64 << 30);
    read(full, full, false);
    assert!(!has_room() && !pc_has_room());
    let over = totals().over_line;
    let (copy, _) = unsafe { copy_of(filled.expose_provenance(), Ask::Make) }.unwrap();
    assert!(!copy.in_pc());
    assert_eq!(totals().over_line, over + 1);
    let (target_copy, _) = unsafe { copy_of(target.expose_provenance(), Ask::Make) }.unwrap();
    assert!(!target_copy.in_pc());
    assert!(find(host, start, 64).is_none());
    read((0, 0), (0, 0), false);
    assert!(has_room());
    assert!(find(host, start, 64).is_some());
    drop((copy, target_copy));
    unregister(start, object);
    for made in [filled, target] {
        let release: unsafe extern "system" fn(*mut c_void) -> u32 = unsafe { method(made, 0x10) };
        assert_eq!(unsafe { release(made) }, 0);
    }
    drop((filled_memory, target_memory, memory));
}

/// The PC short of memory refuses no copy, as the reference's room in the
/// PC's memory asks only its line: with the PC's memory under its line
/// and the PC short, the PC's memory has room and takes a copy, and past
/// its line it refuses as before; the pool of upload buffers, trimmed to
/// nothing, gives back the bytes it kept.
#[test]
fn short_memory_refuses_no_copy() {
    use crate::resource::room::{pc_has_room, read, take_pc};
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    read((0, 0), (1 << 30, 4 << 30), true);
    assert!(pc_has_room());
    assert!(take_pc(64 << 10));
    read((0, 0), (4 << 30, 4 << 30), false);
    assert!(!take_pc(64 << 10));
    read((0, 0), (0, 0), false);
    let Some(host) = crate::host::host() else {
        return;
    };
    let Some(buffer) = crate::memory::factory::upload(host, 64 << 10) else {
        return;
    };
    crate::memory::factory::give_back(buffer);
    assert!(crate::memory::factory::trim_uploads(0) >= 64 << 10);
    assert_eq!(crate::memory::factory::trim_uploads(0), 0);
}

/// On the card, the sweep's trim while the PC is short of memory: the pool
/// of upload buffers is trimmed to its 16 MiB floor, the largest buffers
/// first, and keeps the rest for the sends to come.
#[test]
fn the_upload_pool_keeps_its_floor() {
    use crate::memory::factory::{POOL_SHORT, give_back, trim_uploads, upload};
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    trim_uploads(0);
    let sizes = [8_u64 << 20, 8 << 20, 4 << 20, 64 << 10];
    let made: Vec<_> = sizes
        .iter()
        .filter_map(|&size| upload(host, size))
        .collect();
    if made.len() < sizes.len() {
        return;
    }
    for buffer in made {
        give_back(buffer);
    }
    assert_eq!(trim_uploads(POOL_SHORT), 8 << 20);
    assert_eq!(trim_uploads(POOL_SHORT), 0);
    let kept = upload(host, 8 << 20).map(|buffer| buffer.size);
    assert_eq!(kept, Some(8 << 20));
    assert_eq!(trim_uploads(0), (4 << 20) + (64 << 10));
}

/// The pool of upload buffers keeps its 256 MiB while the PC is short of
/// memory, as it does otherwise, since each buffer made again costs an
/// allocation and a residency call; it keeps 16 MiB while short only with
/// `RAVANA_UPLOAD_TRIM=1`.
#[test]
fn the_upload_pool_stays_while_short() {
    use crate::memory::factory::pool_limit;
    assert_eq!(pool_limit(false, false), 256 << 20);
    assert_eq!(pool_limit(true, false), 256 << 20);
    assert_eq!(pool_limit(false, true), 256 << 20);
    assert_eq!(pool_limit(true, true), 16 << 20);
}

/// Spec 07 3.13's staging budget with values of our own: by the card's
/// line, 96 MiB up to 6 GiB, 192 MiB to 12 GiB and when unknown, 256 MiB
/// over 12 GiB and 384 MiB from 20 GiB, at most 128 MiB with limited host
/// RAM. A window lets the first upload through whatever it costs, then
/// others while both its bytes and its time stay under the budget; a new
/// frame, or 33 ms on, begins a new window.
#[test]
fn staging_budget() {
    use crate::resource::copies::{Spent, stage_bytes};
    let gib = 1_u64 << 30;
    let mib = 1_u64 << 20;
    assert_eq!(stage_bytes(0, false), 192 * mib);
    assert_eq!(stage_bytes(6 * gib, false), 96 * mib);
    assert_eq!(stage_bytes(8 * gib, false), 192 * mib);
    assert_eq!(stage_bytes(13 * gib, false), 256 * mib);
    assert_eq!(stage_bytes(20 * gib, false), 384 * mib);
    assert_eq!(stage_bytes(8 * gib, true), 128 * mib);
    assert_eq!(stage_bytes(4 * gib, true), 96 * mib);
    let budget = (100, 1_000);
    let mut spent = Spent::new();
    assert!(spent.allows(1, 0, budget));
    spent.spend(1, 0, (150, 10));
    assert!(!spent.allows(1, 5, budget));
    assert!(spent.allows(2, 5, budget));
    assert!(spent.allows(1, 33, budget));
    spent.spend(1, 40, (10, 10));
    assert!(spent.allows(1, 41, budget));
    spent.spend(1, 41, (10, 2_000));
    assert!(!spent.allows(1, 42, budget));
}

/// On the card: an upload carried over from a submission whose staging
/// budget ran out is staged by the next submission's first lead-in, with
/// no list of that submission asking for it; its copy, not shown before,
/// is filled and on the card once that submission has run, which it names
/// as the one that ran its first upload.
#[test]
fn carried_uploads_run_next() {
    use crate::resource::copies::{carried, carry, on_card};
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let (memory, texture) = placed_square(0);
    let mut asking = HostList::fresh(host).unwrap();
    assert!(unsafe { ask_upload(&mut asking, texture.expose_provenance()) });
    let upload = asking.uploads()[0].clone();
    let copy = Arc::clone(&upload.copy);
    drop(carried());
    carry(&upload);
    drop(asking);
    assert!(!copy.filled() && !on_card(&copy) && copy.uploaded_in() == 0);
    let mut list = HostList::fresh(host).unwrap();
    assert!(list.close().is_ok());
    Run {
        sides: vec![Side {
            host: list,
            uploads: Vec::new(),
        }],
        order: vec![0],
    }
    .run(host);
    assert!(carried().is_empty());
    assert!(copy.filled() && copy.uploaded_in() != 0 && on_card(&copy));
    drop((copy, upload));
    let release: unsafe extern "system" fn(*mut c_void) -> u32 = unsafe { method(texture, 0x10) };
    assert_eq!(unsafe { release(texture) }, 0);
    drop(memory);
}

/// On the card: asks of one copy's upload in a list merge into one, staged
/// in its own submission whatever the window has spent once any ask says
/// so; a draw's own ask is never left to wait, the texture pass's first
/// one may; and an upload given up for good, here for a texture without a
/// console layout, notes its copy as uploaded, so it is on the card as it
/// is once a submission has finished, its slots no longer waiting for it.
#[test]
fn urgent_and_given_up_uploads() {
    use crate::resource::copies::{ask_bake_source, ask_upload_now, on_card};
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let (memory, texture) = placed_square(0);
    let resource = texture.expose_provenance();
    let mut list = HostList::fresh(host).unwrap();
    assert!(unsafe { ask_upload(&mut list, resource) });
    assert!(!list.uploads()[0].now);
    assert!(list.uploads()[0].kept && !may_wait(&list.uploads()[0]));
    let mut passed = list.uploads()[0].clone();
    passed.kept = false;
    assert!(may_wait(&passed));
    drop(passed);
    assert!(unsafe { ask_upload_now(&mut list, resource) });
    assert!(unsafe { ask_upload(&mut list, resource) });
    assert_eq!(list.uploads().len(), 1);
    assert!(list.uploads()[0].now && !list.uploads()[0].source);
    assert!(unsafe { ask_bake_source(&mut list, resource) });
    assert_eq!(list.uploads().len(), 1);
    assert!(list.uploads()[0].now && list.uploads()[0].source);
    let mut upload = list.uploads()[0].clone();
    drop(list);
    assert_eq!(upload.copy.uploaded_in(), 0);
    upload.description.layout = 0x200;
    assert!(staged(host, &upload).is_none());
    assert_eq!(upload.copy.uploaded_in(), 1);
    let mut empty = HostList::fresh(host).unwrap();
    assert!(empty.close().is_ok());
    Run {
        sides: vec![Side {
            host: empty,
            uploads: Vec::new(),
        }],
        order: vec![0],
    }
    .run(host);
    assert!(on_card(&upload.copy));
    drop(upload);
    let release: unsafe extern "system" fn(*mut c_void) -> u32 = unsafe { method(texture, 0x10) };
    assert_eq!(unsafe { release(texture) }, 0);
    drop(memory);
}

/// The title memory an upload reads, which flights in the air must not
/// be writing: from the texture's start, every byte of its layout for a
/// copy holding all its levels; none without a console layout.
#[test]
fn uploads_name_the_memory_they_read() {
    use crate::resource::copies::upload_span;
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let (memory, texture) = placed_square(0);
    let mut list = HostList::fresh(host).unwrap();
    assert!(unsafe { ask_upload(&mut list, texture.expose_provenance()) });
    let mut upload = list.uploads()[0].clone();
    drop(list);
    let size = formats::layout(&upload.description).unwrap().size;
    assert_eq!(
        upload_span(&upload),
        Some((upload.address, upload.address + size))
    );
    upload.description.layout = 0x200;
    assert_eq!(upload_span(&upload), None);
    drop(upload);
    let release: unsafe extern "system" fn(*mut c_void) -> u32 = unsafe { method(texture, 0x10) };
    assert_eq!(unsafe { release(texture) }, 0);
    drop(memory);
}

/// On the card, spec 07 3.4: a texture laid out in a pipe or bank mode,
/// here 64 KiB blocks in the render order with the pipes' XOR, is not
/// uploaded from title memory, whose bytes there are those of a target
/// the host renders: its upload is given up and its copy noted uploaded,
/// so views show it as it was made.
#[test]
fn pipe_mode_textures_are_not_uploaded() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let (memory, texture) = placed_square(0);
    let mut list = HostList::fresh(host).unwrap();
    assert!(unsafe { ask_upload(&mut list, texture.expose_provenance()) });
    let mut upload = list.uploads()[0].clone();
    drop(list);
    upload.description.layout = 0x11b;
    assert!(formats::layout(&upload.description).is_some_and(|layout| layout.swizzle.xor()));
    assert!(staged(host, &upload).is_none());
    assert_eq!(upload.copy.uploaded_in(), 1);
    drop(upload);
    let release: unsafe extern "system" fn(*mut c_void) -> u32 = unsafe { method(texture, 0x10) };
    assert_eq!(unsafe { release(texture) }, 0);
    drop(memory);
}

/// Spec 07 3.8's digest, with values of its own: the same bytes give the
/// same digest wherever they lie, taken in place or from a copy, and a
/// byte changed anywhere, or one more byte, gives another.
#[test]
fn texture_digests_tell_changes() {
    use crate::resource::copies::{digest_in_place, digest_of};
    let mut bytes: Vec<u8> = (0..100_003_u32).map(|at| (at * 31 % 251) as u8).collect();
    let first = digest_of(&bytes);
    assert_eq!(digest_of(&bytes), first);
    let at = bytes.as_ptr().expose_provenance();
    assert_eq!(digest_in_place(at, bytes.len()), Some(first));
    for place in [0, 63, 64, 65_536, 100_002] {
        bytes[place] ^= 1;
        assert_ne!(digest_of(&bytes), first, "byte {place}");
        bytes[place] ^= 1;
    }
    assert_ne!(digest_of(&bytes[..100_002]), first);
    assert_ne!(digest_of(&[0; 64]), digest_of(&[0; 65]));
}

/// On the card, spec 07 3.8 over memory partly readable: a texture of
/// 64 by 64 texels whose memory has only its first page committed, all
/// zeros, is not staged and its copy stays unfilled, so it stays due;
/// once the memory is whole and holds bytes, it is staged. The reads that
/// fault there need the safe copy's handler, put in here whatever ran
/// before.
#[test]
fn partly_readable_zeros_are_not_uploaded() {
    use windows::Win32::System::Memory::{
        MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_NOACCESS, PAGE_READWRITE, VirtualAlloc,
        VirtualFree,
    };
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let description = ResourceDescription {
        dimension: 3,
        width: 64,
        height: 64,
        depth_or_array: 1,
        mips: 1,
        format: 28,
        samples: 1,
        layout: 0x105,
        ..ResourceDescription::default()
    };
    let size = usize::try_from(formats::layout(&description).unwrap().size).unwrap();
    assert!(size > 4096);
    let reserved = unsafe { VirtualAlloc(None, size, MEM_RESERVE, PAGE_NOACCESS) };
    assert!(!reserved.is_null());
    assert!(!unsafe { VirtualAlloc(Some(reserved), 4096, MEM_COMMIT, PAGE_READWRITE) }.is_null());
    let mut out = std::ptr::null_mut();
    let made = unsafe {
        create_at(
            std::ptr::null_mut(),
            reserved.addr() as u64,
            &raw const description,
            0,
            std::ptr::null(),
            &ID3D12Resource::IID,
            &raw mut out,
        )
    };
    assert_eq!(made, S_OK);
    let mut list = HostList::fresh(host).unwrap();
    assert!(unsafe { ask_upload(&mut list, out.expose_provenance()) });
    let upload = list.uploads()[0].clone();
    drop(list);
    assert!(staged(host, &upload).is_none());
    assert!(!upload.copy.filled());
    let whole = unsafe { VirtualAlloc(Some(reserved), size, MEM_COMMIT, PAGE_READWRITE) };
    assert!(!whole.is_null());
    unsafe { whole.cast::<u8>().write_bytes(7, size) };
    assert!(staged(host, &upload).is_some());
    drop(upload);
    let release: unsafe extern "system" fn(*mut c_void) -> u32 = unsafe { method(out, 0x10) };
    assert_eq!(unsafe { release(out) }, 0);
    unsafe { VirtualFree(reserved, 0, MEM_RELEASE) }.unwrap();
}

/// On the card, the texture pool: the copy of a texture the title fills
/// is cut from a block, the piece held, and gives its piece back to rest
/// once its last reference goes; the copy of a render target keeps an
/// allocation of its own.
#[test]
fn filled_copies_are_cut_from_blocks() {
    use crate::resource::pool::{card_figures, pooled};
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    if crate::host::host().is_none() {
        return;
    }
    let (filled_memory, filled) = placed_square(0);
    let (target_memory, target) = placed_square(RENDER_TARGET);
    let (copy, _) = unsafe { copy_of(filled.expose_provenance(), Ask::Make) }.unwrap();
    let (target_copy, _) = unsafe { copy_of(target.expose_provenance(), Ask::Make) }.unwrap();
    assert!(pooled(copy.texture()));
    assert!(!pooled(target_copy.texture()));
    let (blocks, _, held, resting) = card_figures();
    assert!(blocks > 0 && held > 0);
    drop((copy, target_copy));
    for made in [filled, target] {
        let release: unsafe extern "system" fn(*mut c_void) -> u32 = unsafe { method(made, 0x10) };
        assert_eq!(unsafe { release(made) }, 0);
    }
    let (_, _, held_after, resting_after) = card_figures();
    assert!(held_after < held && resting_after > resting);
    drop((filled_memory, target_memory));
}

/// Runs `list`, closed, alone on `host` to the end.
fn run_alone(host: &Host, mut list: HostList) {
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

/// Waits, two seconds at most, for the reading thread to have read more
/// re-uploads than `before`.
fn reread_past(before: u64) {
    let started = std::time::Instant::now();
    while crate::resource::ahead::reread_totals()[0] <= before
        && started.elapsed() < std::time::Duration::from_secs(2)
    {
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}

/// Memory of this test's own, at its placement from `lowest`, that the
/// kernel watches for writes, as the write log answers for the title's,
/// holding `image` from its start, and the title texture of `description`
/// there.
fn watched_texture(
    lowest: usize,
    description: &ResourceDescription,
    image: &[u8],
) -> (usize, *mut c_void) {
    let placement = ravana_sys::vm::Placement {
        lowest,
        highest: (1 << 37) - 1,
        alignment: 64 << 10,
        top_down: false,
    };
    let size = image.len().next_multiple_of(64 << 10);
    let memory = ravana_sys::vm::allocate(None, size, 0x20_3000, 0x04, placement)
        .expect("the tests' memory could not be had");
    assert!(ravana_sys::safe::write(memory, image));
    (
        memory,
        super::copy_slots::title_texture_at(memory, description),
    )
}

/// On the card, in memory the kernel watches for writes: the re-upload of
/// a filled copy whose memory changed, handed to the reading thread, is
/// read ahead and taken by its submission's lead-in, the copy then holding
/// the new rows; one whose memory changed again after the read is found
/// changed, let go, and the lead-in reads the texture itself, the copy
/// holding the newest rows, never the ones read ahead.
#[test]
fn rereads_are_taken_only_while_memory_holds_them() {
    use super::copy_slots::{pattern, read_back, title_image};
    use crate::resource::ahead::{reread, reread_totals};
    use crate::resource::copies::{Ask, Upload};
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    crate::resource::ahead::REREAD_TESTED.store(true, std::sync::atomic::Ordering::Relaxed);
    let (description, image) = title_image(&pattern(51));
    let (memory, texture) = watched_texture(0x1F_A000_0000, &description, &image);
    let resource = texture.expose_provenance();
    let mut list = HostList::fresh(host).unwrap();
    assert!(unsafe { ask_upload(&mut list, resource) });
    run_alone(host, list);
    let (copy, _) = unsafe { copy_of(resource, Ask::Peek) }.unwrap();
    assert!(copy.filled());
    let write = |rows: &[u8]| {
        let (_, image) = title_image(rows);
        assert!(ravana_sys::safe::write(memory, &image));
    };
    let upload = Upload {
        copy: Arc::clone(&copy),
        address: memory as u64,
        description,
        now: false,
        source: false,
        kept: false,
        changed: true,
    };
    write(&pattern(52));
    let before = reread_totals();
    reread(&upload);
    reread_past(before[0]);
    let mut list = HostList::fresh(host).unwrap();
    list.ask_upload(upload.clone());
    run_alone(host, list);
    let taken = reread_totals();
    assert!(taken[1] > before[1]);
    assert_eq!(read_back(host, &copy), pattern(52));
    reread(&upload);
    reread_past(taken[0]);
    write(&pattern(53));
    let mut list = HostList::fresh(host).unwrap();
    list.ask_upload(upload);
    run_alone(host, list);
    assert!(reread_totals()[2] > taken[2]);
    assert_eq!(read_back(host, &copy), pattern(53));
    crate::resource::ahead::REREAD_TESTED.store(false, std::sync::atomic::Ordering::Relaxed);
    drop(copy);
    assert_eq!(super::copy_slots::release(texture), 0);
    let _ = unsafe { ravana_sys::vm::free(memory, 0, 0x8000) };
}

/// The side of the first level of [`chain_image`]'s texture.
const CHAIN: u32 = 256;

/// A title texture of three levels from [`CHAIN`] square in the console's
/// 4 KiB standard swizzle, and its memory with each level's rows made of
/// its seed of `seeds`, [`chain_rows`].
fn chain_image(seeds: [u8; 3]) -> (ResourceDescription, Vec<u8>) {
    let description = ResourceDescription {
        dimension: 3,
        width: u64::from(CHAIN),
        height: CHAIN,
        depth_or_array: 1,
        mips: 3,
        format: 28,
        samples: 1,
        layout: 0x105,
        ..ResourceDescription::default()
    };
    let texture = formats::layout(&description).unwrap();
    let layer = &texture.planes[0];
    let start = usize::try_from(layer.offset).unwrap();
    let mut image = vec![0_u8; usize::try_from(texture.size).unwrap()];
    for (level, seed) in (0_u32..).zip(seeds) {
        let rows = chain_rows(level, seed);
        let pitch = (CHAIN >> level) as usize * 4;
        layer
            .layout
            .tile(&mut image[start..], level, 0, &rows, pitch, rows.len())
            .unwrap();
    }
    (description, image)
}

/// The rows of level `level` of [`chain_image`]'s texture made of `seed`.
fn chain_rows(level: u32, seed: u8) -> Vec<u8> {
    let side = (CHAIN >> level) as usize;
    (0..side * side * 4)
        .map(|at| u8::try_from(at % 251).unwrap_or(0).wrapping_add(seed))
        .collect()
}

/// The rows of level `level` of `copy`, the copy of a [`chain_image`]
/// texture, read back on `host` by a PC list of its own.
fn read_level(host: &Host, copy: &Arc<PcTexture>, level: u32) -> Vec<u8> {
    let side = CHAIN >> level;
    let row = side as usize * 4;
    let pitch = row.next_multiple_of(256);
    let bytes = pitch * side as usize;
    let back = make(host, Kind::ReadBack, bytes as u64).unwrap();
    let mut list = HostList::fresh(host).unwrap();
    list.want(copy, 0x800);
    let target = D3D12_TEXTURE_COPY_LOCATION {
        pResource: ManuallyDrop::new(Some(back.resource.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                Offset: 0,
                Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                    Format: DXGI_FORMAT(28),
                    Width: side,
                    Height: side,
                    Depth: 1,
                    RowPitch: u32::try_from(pitch).unwrap(),
                },
            },
        },
    };
    let source = D3D12_TEXTURE_COPY_LOCATION {
        pResource: ManuallyDrop::new(Some(copy.texture().clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            SubresourceIndex: level,
        },
    };
    unsafe {
        list.list()
            .CopyTextureRegion(&raw const target, 0, 0, 0, &raw const source, None);
    }
    drop(ManuallyDrop::into_inner(target.pResource));
    drop(ManuallyDrop::into_inner(source.pResource));
    run_alone(host, list);
    let read = std::ptr::with_exposed_provenance::<u8>(back.cpu);
    let all = unsafe { std::slice::from_raw_parts(read, bytes) };
    all.chunks(pitch)
        .flat_map(|line| &line[..row])
        .copied()
        .collect()
}

/// On the card, in memory the kernel watches for writes: the upload of a
/// filled copy of a texture of three levels, asked by a list after its
/// memory was written, is read ahead and taken
/// by the submission's lead-in, its middle level as written; read ahead
/// again after another write, and its middle level alone written once
/// more after that read, it is refused at its take, as the write log noted
/// a write there since the read's stamp, and the lead-in reads the texture
/// itself: the copy's middle level holds the bytes written after the read
/// ahead, the levels around it those written before.
#[test]
fn reads_ahead_are_refused_once_written_after() {
    use crate::resource::ahead::{read_asked, reread_totals};
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    crate::resource::ahead::REREAD_TESTED.store(true, std::sync::atomic::Ordering::Relaxed);
    let (description, image) = chain_image([11, 12, 13]);
    let (memory, texture) = watched_texture(0x1F_A800_0000, &description, &image);
    let resource = texture.expose_provenance();
    let mut list = HostList::fresh(host).unwrap();
    assert!(unsafe { ask_upload(&mut list, resource) });
    run_alone(host, list);
    let (copy, _) = unsafe { copy_of(resource, Ask::Peek) }.unwrap();
    assert!(copy.filled() && copy.base() == 0);
    let upload = Upload {
        copy: Arc::clone(&copy),
        address: memory as u64,
        description,
        now: false,
        source: false,
        kept: false,
        changed: false,
    };
    let mut held = image;
    let mut write = |seeds: [u8; 3]| {
        let (_, image) = chain_image(seeds);
        let mut at = 0;
        while at < image.len() {
            if held[at] == image[at] {
                at += 1;
                continue;
            }
            let end = (at..image.len())
                .find(|&place| held[place] == image[place])
                .unwrap_or(image.len());
            assert!(ravana_sys::safe::write(memory + at, &image[at..end]));
            at = end;
        }
        held = image;
    };
    write([21, 22, 23]);
    let before = reread_totals();
    read_asked(&upload);
    reread_past(before[0]);
    let mut list = HostList::fresh(host).unwrap();
    list.ask_upload(upload.clone());
    run_alone(host, list);
    let taken = reread_totals();
    let first = read_level(host, &copy, 1);
    write([31, 32, 33]);
    read_asked(&upload);
    reread_past(taken[0]);
    write([31, 42, 33]);
    let mut list = HostList::fresh(host).unwrap();
    list.ask_upload(upload);
    run_alone(host, list);
    let refused = reread_totals();
    let levels = [0, 1, 2].map(|level| read_level(host, &copy, level));
    crate::resource::ahead::REREAD_TESTED.store(false, std::sync::atomic::Ordering::Relaxed);
    drop(copy);
    assert_eq!(super::copy_slots::release(texture), 0);
    let _ = unsafe { ravana_sys::vm::free(memory, 0, 0x8000) };
    assert!(
        taken[0] > before[0] && taken[1] > before[1],
        "the read ahead was not taken"
    );
    assert_eq!(first, chain_rows(1, 22));
    assert!(
        refused[2] > taken[2],
        "a read ahead was taken after a write since it"
    );
    assert_eq!(
        levels,
        [chain_rows(0, 31), chain_rows(1, 42), chain_rows(2, 33)]
    );
}

/// On the card: a copy of 16 KiB cut from a block is placed on 4 KiB where
/// the card allows it, in a block of such textures alone, and with small
/// placement off on the default placement in a block of the others.
#[test]
fn small_textures_take_four_kib() {
    use crate::resource::pool::{SMALL_OFF_TESTED, small_figures, small_placed, texture};
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_TEXTURE2D, D3D12_RESOURCE_STATE_COPY_DEST,
        D3D12_TEXTURE_LAYOUT_UNKNOWN,
    };
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC};
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let shape = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: 64,
        Height: 64,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
        ..D3D12_RESOURCE_DESC::default()
    };
    let small = D3D12_RESOURCE_DESC {
        Alignment: 4 << 10,
        ..shape
    };
    let allowed =
        unsafe { host.device().GetResourceAllocationInfo(0, &[small]) }.Alignment == 4 << 10;
    let held = small_figures().2;
    SMALL_OFF_TESTED.store(true, std::sync::atomic::Ordering::Relaxed);
    let plain = texture(host, &shape, D3D12_RESOURCE_STATE_COPY_DEST).unwrap();
    SMALL_OFF_TESTED.store(false, std::sync::atomic::Ordering::Relaxed);
    assert_ne!(unsafe { plain.GetDesc() }.Alignment, 4 << 10);
    assert_eq!(small_figures().2, held);
    let before = small_placed();
    let placed = texture(host, &shape, D3D12_RESOURCE_STATE_COPY_DEST).unwrap();
    if allowed {
        assert_eq!(unsafe { placed.GetDesc() }.Alignment, 4 << 10);
        assert!(small_placed() > before);
        assert!(small_figures().2 > held);
    }
    drop((plain, placed));
}

/// The object's `Map(0, null, out)` and `Unmap` through its table.
fn map_and_unmap_lock(object: *mut c_void) {
    let map: unsafe extern "system" fn(*mut c_void, u32, *const c_void, *mut *mut c_void) -> i32 =
        unsafe { method(object, 8 * 8) };
    let unmap: unsafe extern "system" fn(*mut c_void) = unsafe { method(object, 9 * 8) };
    let mut out = std::ptr::null_mut();
    assert_eq!(unsafe { map(object, 0, std::ptr::null(), &raw mut out) }, 0);
    assert!(!out.is_null());
    unsafe { unmap(object) };
}

/// On the card, while the registry serves slots: a lock that only reads
/// leaves a filled copy as it is; the last Unmap after a lock that writes
/// takes it as never uploaded, so its next upload reads the memory whole;
/// without serving, Map and Unmap do nothing.
#[test]
fn write_locks_fill_copies_again() {
    use super::copy_slots::{pattern, release, title_texture};
    use crate::resource::copies::{Ask, copy_of};
    use crate::resource::events::placing::TESTED;
    use crate::resource::locks::{filled, unlocking};
    use std::sync::atomic::Ordering;
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let (memory, texture) = title_texture(&pattern(61));
    let resource = texture.expose_provenance();
    let mut list = HostList::fresh(host).unwrap();
    assert!(unsafe { ask_upload(&mut list, resource) });
    assert!(list.close().is_ok());
    Run {
        sides: vec![Side {
            host: list,
            uploads: Vec::new(),
        }],
        order: vec![0],
    }
    .run(host);
    let (copy, _) = unsafe { copy_of(resource, Ask::Peek) }.unwrap();
    assert!(copy.filled());
    unlocking(Some(2));
    map_and_unmap_lock(texture);
    assert!(copy.filled());
    TESTED.store(2, Ordering::Relaxed);
    let before = filled();
    unlocking(Some(1));
    map_and_unmap_lock(texture);
    assert!(copy.filled());
    unlocking(Some(2));
    map_and_unmap_lock(texture);
    unlocking(None);
    assert!(!copy.filled());
    assert_eq!(filled(), before + 1);
    TESTED.store(0, Ordering::Relaxed);
    drop(copy);
    assert_eq!(release(texture), 0);
    drop(memory);
}

/// On the card, while the registry serves slots: the video player's
/// write-back of a plane takes the copy of the texture object the title
/// fills at the plane's address as never uploaded, so its next upload reads
/// the memory whole; without serving it does nothing.
#[test]
fn video_write_backs_fill_planes_again() {
    use super::copy_slots::{pattern, release, title_texture};
    use crate::resource::events::placing::TESTED;
    use crate::resource::locks::{video, video_written};
    use crate::resource::objects::Resource;
    use std::sync::atomic::Ordering;
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let (memory, texture) = title_texture(&pattern(71));
    let resource = texture.expose_provenance();
    let address = unsafe { crate::object::Object::<Resource>::state(texture) }.address();
    let mut list = HostList::fresh(host).unwrap();
    assert!(unsafe { ask_upload(&mut list, resource) });
    assert!(list.close().is_ok());
    Run {
        sides: vec![Side {
            host: list,
            uploads: Vec::new(),
        }],
        order: vec![0],
    }
    .run(host);
    let (copy, _) = unsafe { copy_of(resource, Ask::Peek) }.unwrap();
    assert!(copy.filled());
    video_written(address);
    assert!(copy.filled());
    TESTED.store(2, Ordering::Relaxed);
    let before = video();
    video_written(address);
    assert!(!copy.filled());
    assert_eq!(video(), before + 1);
    TESTED.store(0, Ordering::Relaxed);
    drop(copy);
    assert_eq!(release(texture), 0);
    drop(memory);
}

/// The object of a texture of `description` the title makes at `address`
/// through its device.
fn made_by_title(address: u64, description: &ResourceDescription) -> *mut c_void {
    let device = std::ptr::NonNull::<c_void>::dangling().as_ptr();
    let mut out = std::ptr::null_mut();
    let made = unsafe {
        create_at(
            device,
            address,
            &raw const *description,
            0,
            std::ptr::null(),
            &ID3D12Resource::IID,
            &raw mut out,
        )
    };
    assert_eq!(made, S_OK);
    out
}

/// The 14 words of `description` as the title writes them in a placed
/// view.
fn words_of(description: &ResourceDescription) -> [u32; 14] {
    let low = |word: u64| u32::try_from(word & 0xFFFF_FFFF).unwrap();
    let high = |word: u64| u32::try_from(word >> 32).unwrap();
    let mut words = [0_u32; 14];
    words[..13].copy_from_slice(&[
        description.dimension,
        0,
        low(description.alignment),
        high(description.alignment),
        low(description.width),
        high(description.width),
        description.height,
        u32::from(description.depth_or_array) | u32::from(description.mips) << 16,
        description.format,
        description.samples,
        description.quality,
        description.layout,
        description.flags,
    ]);
    words
}

/// A placed shader view of every level of the texture of `description` at
/// `address`.
fn placed_view(
    address: u64,
    description: &ResourceDescription,
) -> crate::descriptor::view::TitleView {
    let mut view = [0_u32; 16];
    view[..6].copy_from_slice(&[description.format, 4, 0x1688, 0, 0, u32::MAX]);
    view[10] = u32::try_from(address & 0xFFFF_FFFF).unwrap();
    view[11] = u32::try_from(address >> 32).unwrap();
    crate::descriptor::view::TitleView::Placed {
        unordered: false,
        resource: words_of(description),
        view,
    }
}

/// The registry leaves a placed view of memory where a texture object the
/// title made through its device lies, or a texture the card writes, and
/// takes no event of it, until the object is let go; a texture object made
/// with no device, as those standing for placed views are, leaves the view
/// to the registry.
#[test]
fn registry_leaves_views_of_objects() {
    use super::copy_slots::{pattern, release, title_image, title_texture_at};
    use crate::resource::events::placing::{TESTED, event};
    use crate::resource::locks::{ObjectAt, object_at};
    use std::sync::atomic::Ordering;
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let (description, image) = title_image(&pattern(91));
    let room = image.len().next_multiple_of(64 << 10);
    let memory = vec![0_u8; 2 * room + (64 << 10)];
    let base = memory
        .as_ptr()
        .expose_provenance()
        .next_multiple_of(64 << 10);
    let (made_at, written_at) = (base as u64, (base + room) as u64);
    let standing = title_texture_at(base, &description);
    assert!(object_at(made_at).is_none());
    let own = made_by_title(made_at, &description);
    assert_eq!(object_at(made_at), Some(ObjectAt::Made));
    let target = ResourceDescription {
        flags: RENDER_TARGET,
        ..description
    };
    let written = title_texture_at(base + room, &target);
    assert_eq!(object_at(written_at), Some(ObjectAt::Written));
    TESTED.store(1, Ordering::Relaxed);
    assert!(!event(&placed_view(made_at, &description)));
    assert!(!event(&placed_view(written_at, &target)));
    TESTED.store(0, Ordering::Relaxed);
    assert_eq!(release(own), 0);
    assert_eq!(release(written), 0);
    assert!(object_at(made_at).is_none());
    assert!(object_at(written_at).is_none());
    assert_eq!(release(standing), 0);
    drop(memory);
}

/// On the card, while the registry serves slots: the last Unmap after a
/// lock that writes of a texture object the title made at an address
/// through its device takes as never uploaded the copy of every texture
/// the title fills there, the texture standing for placed views of that
/// memory with its own.
#[test]
fn object_unmaps_fill_placed_textures_again() {
    use super::copy_slots::{pattern, release, title_image};
    use crate::resource::events::placing::TESTED;
    use crate::resource::locks::{filled, unlocking};
    use crate::resource::placed::{placed_texture, take};
    use std::sync::atomic::Ordering;
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let (description, image) = title_image(&pattern(93));
    let mut memory = vec![0_u8; image.len() + (64 << 10)];
    let base = memory
        .as_ptr()
        .expose_provenance()
        .next_multiple_of(64 << 10);
    let skip = base - memory.as_ptr().expose_provenance();
    memory[skip..skip + image.len()].copy_from_slice(&image);
    let address = base as u64;
    let own = made_by_title(address, &description);
    let words = words_of(&description);
    let standing = placed_texture(address, &words).unwrap();
    let objects = [own.expose_provenance(), standing];
    let mut list = HostList::fresh(host).unwrap();
    for object in objects {
        assert!(unsafe { ask_upload(&mut list, object) });
    }
    assert!(list.close().is_ok());
    Run {
        sides: vec![Side {
            host: list,
            uploads: Vec::new(),
        }],
        order: vec![0],
    }
    .run(host);
    let copies: Vec<Arc<PcTexture>> = objects
        .iter()
        .map(|&object| unsafe { copy_of(object, Ask::Peek) }.unwrap().0)
        .collect();
    assert!(copies.iter().all(|copy| copy.filled()));
    TESTED.store(2, Ordering::Relaxed);
    let before = filled();
    unlocking(Some(2));
    map_and_unmap_lock(own);
    unlocking(None);
    TESTED.store(0, Ordering::Relaxed);
    assert!(copies.iter().all(|copy| !copy.filled()));
    assert!(filled() >= before + 2);
    drop(copies);
    assert_eq!(take(address, &words), Some(standing));
    assert_eq!(release(std::ptr::with_exposed_provenance_mut(standing)), 0);
    assert_eq!(release(own), 0);
    drop(memory);
}
