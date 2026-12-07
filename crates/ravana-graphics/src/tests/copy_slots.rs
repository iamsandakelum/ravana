//! Spec 06 3.14's copies at their plainest, with values of their own:
//! title lists call the copy slots through their tables and are run to
//! the end through the handoff, on WARP or the card, whichever the host
//! gives.

use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::sync::Arc;

use windows::Win32::Graphics::Direct3D12::{
    D3D12_BOX, D3D12_PLACED_SUBRESOURCE_FOOTPRINT, D3D12_SUBRESOURCE_FOOTPRINT,
    D3D12_TEXTURE_COPY_LOCATION, D3D12_TEXTURE_COPY_LOCATION_0,
    D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT, D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
    ID3D12CommandAllocator, ID3D12GraphicsCommandList, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;
use windows::core::Interface;

use super::method;
use crate::host::Host;
use crate::list::copy::{Location, host_index, single_channel_plane};
use crate::list::handoff::{self, Run, Side};
use crate::list::host::HostList;
use crate::list::methods::{in_layout, slot};
use crate::list::object::{List, create_allocator, make_list};
use crate::memory::factory::{Kind, make};
use crate::object::{Object, S_OK};
use crate::resource::copies::{Ask, DEPTH_STENCIL, PcTexture, UNORDERED, copy_of};
use crate::resource::formats::{self, ResourceDescription};
use crate::resource::objects::create_at;

/// `CopyMemoryToMemoryX(destination, source, length, flags)`.
type CopyMemory = unsafe extern "system" fn(*mut c_void, u64, u64, u64, u32);

/// `CopyBufferRegion(destination, offset, source, offset, length)`.
type CopyBuffer = unsafe extern "system" fn(*mut c_void, *mut c_void, u64, *mut c_void, u64, u64);

/// `CopyResourceX(destination, source, flags)`.
type CopyResource = unsafe extern "system" fn(*mut c_void, *mut c_void, *mut c_void, u32);

/// `CopyTextureRegionX(destination, x, y, z, source, region, flags)`.
type CopyRegion = unsafe extern "system" fn(
    *mut c_void,
    *const Location,
    u32,
    u32,
    u32,
    *const Location,
    *const D3D12_BOX,
    u32,
);

/// `Close()`.
type Close = unsafe extern "system" fn(*mut c_void) -> i32;

/// The textures' width and height in texels.
const SIZE: (u32, u32) = (64, 16);

/// The host's row pitch of a texture of [`SIZE`]: 64 texels of 4 bytes.
const PITCH: usize = 256;

/// Releases the object at `this` once: the references left.
pub(super) fn release(this: *mut c_void) -> u32 {
    let call: unsafe extern "system" fn(*mut c_void) -> u32 = unsafe { method(this, 0x10) };
    unsafe { call(this) }
}

/// A new direct list of the newer layout, open, and its allocator.
pub(super) fn open_list() -> (*mut c_void, *mut c_void) {
    let mut allocator = std::ptr::null_mut();
    let id = ID3D12CommandAllocator::IID;
    let made =
        unsafe { create_allocator(std::ptr::null_mut(), 0, &raw const id, &raw mut allocator) };
    assert_eq!(made, S_OK);
    let mut list = std::ptr::null_mut();
    let id = ID3D12GraphicsCommandList::IID;
    let made = unsafe { make_list(0, true, &raw const id, &raw mut list) };
    assert_eq!(made, S_OK);
    (list, allocator)
}

/// The method at newer slot `index` of the list at `list`.
pub(super) fn slot_of<F: Copy>(list: *mut c_void, index: usize) -> F {
    unsafe { method(list, index * 8) }
}

/// Closes the title list at `list`, runs its PC side to the end on
/// `host`, and lets it and its allocator go.
pub(super) fn close_and_run(host: &Host, (list, allocator): (*mut c_void, *mut c_void)) {
    let close: Close = slot_of(list, slot::CLOSE);
    assert_eq!(unsafe { close(list) }, S_OK);
    unsafe { crate::list::thin::settle(list) };
    let state = unsafe { Object::<List>::state(list) };
    handoff::whole(&[state], host).run(host);
    assert_eq!((release(list), release(allocator)), (0, 0));
}

/// On WARP or the card: title copies between ranges of title memory are
/// done once the list runs, in the order recorded, a later copy over the
/// same bytes winning; a copy naming address 0 is left out.
#[test]
fn memory_copies_run_at_submission() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let source: Vec<u8> = (0..=255).collect();
    let mut destination = vec![0_u8; 256];
    let made = open_list();
    let copy: CopyMemory = slot_of(made.0, in_layout(slot::COPY_MEMORY_X, true));
    let to = destination.as_mut_ptr().expose_provenance() as u64;
    let from = source.as_ptr().expose_provenance() as u64;
    unsafe { copy(made.0, to, from, 128, 0) };
    unsafe { copy(made.0, to + 64, from + 192, 64, 0) };
    unsafe { copy(made.0, 0, from, 16, 0) };
    close_and_run(host, made);
    assert_eq!(&destination[..64], &source[..64]);
    assert_eq!(&destination[64..128], &source[192..]);
    assert!(destination[128..].iter().all(|&byte| byte == 0));
}

/// A title buffer of `bytes` at the start of `memory`: the object.
fn title_buffer(memory: &mut [u8]) -> *mut c_void {
    let description = ResourceDescription {
        dimension: 1,
        width: memory.len() as u64,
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
            memory.as_mut_ptr().expose_provenance() as u64,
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

/// On WARP or the card: a region of one title buffer copied into another
/// lands at its offset once the list runs; a region past either buffer is
/// dropped; two buffers copied whole take the shorter length.
#[test]
fn buffer_copies_run_at_submission() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let mut source: Vec<u8> = (0..=255).collect();
    let mut destination = vec![0_u8; 512];
    let mut short = vec![0_u8; 32];
    let (from, to, small) = (
        title_buffer(&mut source),
        title_buffer(&mut destination),
        title_buffer(&mut short),
    );
    let made = open_list();
    let region: CopyBuffer = slot_of(made.0, slot::COPY_BUFFER_REGION);
    unsafe { region(made.0, to, 100, from, 16, 32) };
    unsafe { region(made.0, to, 500, from, 0, 32) };
    unsafe { region(made.0, to, 0, from, 250, 16) };
    let whole: CopyResource = slot_of(made.0, in_layout(slot::COPY_RESOURCE_X, true));
    unsafe { whole(made.0, small, from, 0) };
    close_and_run(host, made);
    assert_eq!(&destination[100..132], &source[16..48]);
    assert!(destination[..100].iter().all(|&byte| byte == 0));
    assert!(destination[132..].iter().all(|&byte| byte == 0));
    assert_eq!(&short[..], &source[..32]);
    assert_eq!((release(from), release(to), release(small)), (0, 0, 0));
}

/// Rows of a texture of [`SIZE`], `seed` making its bytes its own.
pub(super) fn pattern(seed: u8) -> Vec<u8> {
    let bytes = PITCH * SIZE.1 as usize;
    (0..bytes)
        .map(|at| u8::try_from(at % 251).unwrap_or(0).wrapping_add(seed))
        .collect()
}

/// The description of a title texture of [`SIZE`] in the console's 4 KiB
/// standard swizzle, and its memory holding `rows`.
pub(super) fn title_image(rows: &[u8]) -> (ResourceDescription, Vec<u8>) {
    let description = ResourceDescription {
        dimension: 3,
        width: u64::from(SIZE.0),
        height: SIZE.1,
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
    let mut image = vec![0_u8; usize::try_from(texture.size).unwrap()];
    let bytes = PITCH * SIZE.1 as usize;
    layer
        .layout
        .tile(&mut image[start..], 0, 0, rows, PITCH, bytes)
        .unwrap();
    (description, image)
}

/// The object of a title texture of `description` created at `address`.
pub(super) fn title_texture_at(address: usize, description: &ResourceDescription) -> *mut c_void {
    let mut out = std::ptr::null_mut();
    let made = unsafe {
        create_at(
            std::ptr::null_mut(),
            address as u64,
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

/// A title texture of [`SIZE`] in the console's 4 KiB standard swizzle
/// holding `rows`, placed in memory of its own, which it returns.
pub(super) fn title_texture(rows: &[u8]) -> (Vec<u8>, *mut c_void) {
    let (description, image) = title_image(rows);
    let mut memory = vec![0_u8; image.len() + (64 << 10)];
    let base = memory
        .as_ptr()
        .expose_provenance()
        .next_multiple_of(64 << 10);
    let skip = base - memory.as_ptr().expose_provenance();
    memory[skip..skip + image.len()].copy_from_slice(&image);
    let out = title_texture_at(base, &description);
    (memory, out)
}

/// The rows of the first level of `copy`, read back on `host` by a PC list
/// of its own.
pub(super) fn read_back(host: &Host, copy: &Arc<PcTexture>) -> Vec<u8> {
    let bytes = PITCH * SIZE.1 as usize;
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
                    Width: SIZE.0,
                    Height: SIZE.1,
                    Depth: 1,
                    RowPitch: u32::try_from(PITCH).unwrap(),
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
    unsafe {
        list.list()
            .CopyTextureRegion(&raw const target, 0, 0, 0, &raw const source, None);
    }
    drop(ManuallyDrop::into_inner(target.pResource));
    drop(ManuallyDrop::into_inner(source.pResource));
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
    unsafe { std::slice::from_raw_parts(read, bytes) }.to_vec()
}

/// The location of subresource 0 of the title texture at `resource`.
fn whole_subresource(resource: *mut c_void) -> Location {
    Location {
        resource: resource.expose_provenance(),
        ..Location::default()
    }
}

/// On the card: a title texture copied whole into another by the title's
/// list holds the source's title rows once the list runs, the source
/// brought up from title memory first and the destination then marked
/// written by the card; a region copied into a third, never filled and
/// not used by the list before, lands at its corner over zeros, as the
/// texture's title memory holds nothing the card made; into a fourth the
/// list read first, over that texture's own rows, which are brought up
/// first; a texture copied onto itself records nothing.
#[test]
fn texture_copies_run_on_the_card() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let (rows, ground) = (pattern(3), pattern(40));
    let (source_memory, source) = title_texture(&rows);
    let (whole_memory, whole) = title_texture(&pattern(0));
    let (part_memory, part) = title_texture(&ground);
    let (used_memory, used) = title_texture(&ground);
    let (read_memory, read) = title_texture(&pattern(0));
    let made = open_list();
    let copy: CopyResource = slot_of(made.0, in_layout(slot::COPY_RESOURCE_X, true));
    unsafe { copy(made.0, whole, source, 0) };
    unsafe { copy(made.0, source, source, 0) };
    unsafe { copy(made.0, read, used, 0) };
    let region: CopyRegion = slot_of(made.0, in_layout(slot::COPY_TEXTURE_REGION_X, true));
    let (to, from) = (whole_subresource(part), whole_subresource(source));
    let corner = D3D12_BOX {
        left: 8,
        top: 2,
        front: 0,
        right: 24,
        bottom: 6,
        back: 1,
    };
    let into_used = whole_subresource(used);
    for target in [&to, &into_used] {
        unsafe {
            region(
                made.0,
                std::ptr::from_ref(target),
                32,
                10,
                0,
                &raw const from,
                &raw const corner,
                0,
            );
        }
    }
    close_and_run(host, made);
    let copy_at = |resource: *mut c_void| {
        unsafe { copy_of(resource.expose_provenance(), Ask::Peek) }
            .map(|(copy, _)| copy)
            .unwrap()
    };
    let (copied, regioned, over) = (copy_at(whole), copy_at(part), copy_at(used));
    assert!(copied.is_written() && regioned.is_written() && over.is_written());
    assert_eq!(read_back(host, &copied), rows);
    let zeros = [0_u8; 4];
    for (landed, around) in [
        (read_back(host, &regioned), None),
        (read_back(host, &over), Some(&ground)),
    ] {
        for row in 0..SIZE.1 as usize {
            for column in 0..SIZE.0 as usize {
                let at = row * PITCH + column * 4;
                let inside = (32..48).contains(&column) && (10..14).contains(&row);
                let wanted = if inside {
                    let from = (row - 8) * PITCH + (column - 24) * 4;
                    &rows[from..from + 4]
                } else {
                    around.map_or(&zeros[..], |ground| &ground[at..at + 4])
                };
                assert_eq!(&landed[at..at + 4], wanted, "texel {column}, {row}");
            }
        }
    }
    drop((copied, regioned, over));
    assert_eq!(
        (
            release(source),
            release(whole),
            release(part),
            release(used),
            release(read)
        ),
        (0, 0, 0, 0, 0)
    );
    drop((
        source_memory,
        whole_memory,
        part_memory,
        used_memory,
        read_memory,
    ));
}

/// A title texture at `address`, of [`SIZE`], in `format` with `flags`,
/// whose memory no copy reads.
fn written_texture(address: u64, format: u32, flags: u32) -> *mut c_void {
    let description = ResourceDescription {
        dimension: 3,
        width: u64::from(SIZE.0),
        height: SIZE.1,
        depth_or_array: 1,
        mips: 1,
        format,
        samples: 1,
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

/// The footprint of 32-bit floats of [`SIZE`], rows [`PITCH`] bytes
/// apart, at byte 0 of a buffer.
fn float_rows() -> D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
    D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
        Offset: 0,
        Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
            Format: DXGI_FORMAT(41),
            Width: SIZE.0,
            Height: SIZE.1,
            Depth: 1,
            RowPitch: u32::try_from(PITCH).unwrap(),
        },
    }
}

/// Records on `list` the copy of `buffer` at [`float_rows`] into
/// subresource 0 of `texture`, or of the texture into the buffer when
/// `out`.
fn copy_floats(list: &HostList, (texture, buffer): (&ID3D12Resource, &ID3D12Resource), out: bool) {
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
            PlacedFootprint: float_rows(),
        },
    };
    let (to, from) = if out {
        (&bytes, &level)
    } else {
        (&level, &bytes)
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

/// The 32-bit floats of the first level of `copy`, read back on `host` by
/// a PC list of its own.
fn read_floats(host: &Host, copy: &Arc<PcTexture>) -> Vec<u8> {
    let bytes = PITCH * SIZE.1 as usize;
    let back = make(host, Kind::ReadBack, bytes as u64).unwrap();
    let mut list = HostList::fresh(host).unwrap();
    list.want(copy, 0x800);
    copy_floats(&list, (copy.texture(), &back.resource), true);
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
    unsafe { std::slice::from_raw_parts(read, bytes) }.to_vec()
}

/// On the card: the title's copy of the depth plane of a 32-bit float
/// depth texture with 8-bit stencil into a 32-bit float texture, one plane
/// of the one into a texture of the other's texels, runs plane by plane,
/// in the list that wrote the depth plane's twin once the list has given
/// the twin back to the plane by a copy, and in a later list from the
/// plane as it was left: each copy read back holds the floats written
/// into the twin.
#[test]
fn depth_planes_copy_into_colour_textures() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let depth = written_texture(0x7750_0000_0000, 20, DEPTH_STENCIL | UNORDERED);
    let colour = written_texture(0x7751_0000_0000, 41, UNORDERED);
    let later = written_texture(0x7752_0000_0000, 41, UNORDERED);
    let (copy, _) = unsafe { copy_of(depth.expose_provenance(), Ask::Make) }.unwrap();
    let plane = copy.plane().cloned().unwrap();
    let floats: Vec<u8> = (0..SIZE.0 * SIZE.1)
        .flat_map(|index| (f32::from(u16::try_from(index).unwrap()) / 2048.0).to_le_bytes())
        .collect();
    let staging = make(host, Kind::Upload, floats.len() as u64).unwrap();
    let at = std::ptr::with_exposed_provenance_mut::<u8>(staging.cpu);
    unsafe { std::ptr::copy_nonoverlapping(floats.as_ptr(), at, floats.len()) };
    let made = open_list();
    {
        let state = unsafe { Object::<List>::state(made.0) };
        let mut fields = state.lock();
        let pc = fields.host.as_mut().unwrap();
        pc.want(&plane, 0x400);
        copy_floats(pc, (plane.texture(), &staging.resource), false);
        pc.twins_written();
        pc.hold(staging);
    }
    let region: CopyRegion = slot_of(made.0, in_layout(slot::COPY_TEXTURE_REGION_X, true));
    let (to, from) = (whole_subresource(colour), whole_subresource(depth));
    unsafe {
        region(
            made.0,
            &raw const to,
            0,
            0,
            0,
            &raw const from,
            std::ptr::null(),
            0,
        );
    }
    close_and_run(host, made);
    let copy_at = |resource: *mut c_void| {
        unsafe { copy_of(resource.expose_provenance(), Ask::Peek) }
            .map(|(copy, _)| copy)
            .unwrap()
    };
    assert_eq!(read_floats(host, &copy_at(colour)), floats);
    assert_eq!(copy.behind(), 0);
    let made = open_list();
    let (to, from) = (whole_subresource(later), whole_subresource(depth));
    unsafe {
        region(
            made.0,
            &raw const to,
            0,
            0,
            0,
            &raw const from,
            std::ptr::null(),
            0,
        );
    }
    close_and_run(host, made);
    assert_eq!(read_floats(host, &copy_at(later)), floats);
    drop((copy, plane));
    assert_eq!((release(depth), release(colour), release(later)), (0, 0, 0));
}

/// Memory for a title buffer holding `rows` from a 64 KiB boundary, and
/// where that boundary lies in it.
fn aligned_rows(rows: &[u8]) -> (Vec<u8>, usize) {
    let mut memory = vec![0_u8; rows.len() + (64 << 10)];
    let start = memory.as_ptr().expose_provenance();
    let skip = start.next_multiple_of(64 << 10) - start;
    memory[skip..skip + rows.len()].copy_from_slice(rows);
    (memory, skip)
}

/// The placed footprint at byte 0 of the title buffer at `resource`: rows
/// of [`SIZE`] texels of four bytes, [`PITCH`] apart.
fn footprint_at(resource: *mut c_void) -> Location {
    Location {
        resource: resource.expose_provenance(),
        kind: 1,
        first: 0,
        footprint: [28, SIZE.0, SIZE.1, 1, u32::try_from(PITCH).unwrap()],
        ..Location::default()
    }
}

/// On the card: rows of a title buffer copied into a texture through a
/// placed footprint land in the texture's copy once the list runs, and a
/// texture copied into a placed footprint of another buffer lands in that
/// buffer's title memory, row for row.
#[test]
fn footprint_copies_run_on_the_card() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let (rows, texels) = (pattern(7), pattern(11));
    let (mut source_memory, source_at) = aligned_rows(&rows);
    let (mut back_memory, back_at) = aligned_rows(&vec![0; rows.len()]);
    let from_buffer = title_buffer(&mut source_memory[source_at..source_at + rows.len()]);
    let into_buffer = title_buffer(&mut back_memory[back_at..back_at + rows.len()]);
    let target = written_texture(0x7753_0000_0000, 28, UNORDERED);
    let (texture_memory, texture) = title_texture(&texels);
    let made = open_list();
    let region: CopyRegion = slot_of(made.0, in_layout(slot::COPY_TEXTURE_REGION_X, true));
    let copies = [
        (whole_subresource(target), footprint_at(from_buffer)),
        (footprint_at(into_buffer), whole_subresource(texture)),
    ];
    for (to, from) in &copies {
        unsafe {
            region(
                made.0,
                std::ptr::from_ref(to),
                0,
                0,
                0,
                std::ptr::from_ref(from),
                std::ptr::null(),
                0,
            );
        }
    }
    close_and_run(host, made);
    let landed = unsafe { copy_of(target.expose_provenance(), Ask::Peek) }
        .map(|(copy, _)| copy)
        .unwrap();
    assert!(landed.is_written());
    assert_eq!(read_back(host, &landed), rows);
    assert_eq!(&back_memory[back_at..back_at + rows.len()], &texels[..]);
    drop(landed);
    assert_eq!(
        (
            release(from_buffer),
            release(into_buffer),
            release(target),
            release(texture)
        ),
        (0, 0, 0, 0)
    );
    drop((source_memory, back_memory, texture_memory));
}

/// The copies told by the far-depth log: into a 2D texture of one level
/// and one slice in a 32-bit single-channel format, typeless, float,
/// integer or depth; not into one of two levels, two slices, two channels
/// or a volume.
#[test]
fn far_depth_copies_are_told() {
    let plane = |dimension: u32, mips: u16, depth_or_array: u16, format: u32| {
        single_channel_plane(&ResourceDescription {
            dimension,
            width: 960,
            height: 540,
            depth_or_array,
            mips,
            format,
            samples: 1,
            ..ResourceDescription::default()
        })
    };
    for format in [39, 40, 41, 42, 43] {
        assert!(plane(formats::TEXTURE_2D, 1, 1, format), "{format}");
    }
    assert!(!plane(formats::TEXTURE_2D, 2, 1, 41));
    assert!(!plane(formats::TEXTURE_2D, 1, 2, 41));
    assert!(!plane(formats::TEXTURE_2D, 1, 1, 16));
    assert!(!plane(4, 1, 1, 41));
}

/// A title subresource names the PC subresource of the same level less
/// the copy's base, slices counted at the copy's levels; a level below
/// the base names none.
#[test]
fn subresources_of_copies() {
    assert_eq!(host_index(0, 1, 0), Some(0));
    assert_eq!(host_index(5, 4, 0), Some(5));
    assert_eq!(host_index(5, 4, 1), Some(3));
    assert_eq!(host_index(4, 4, 1), None);
    assert_eq!(host_index(7, 4, 2), Some(3));
}
