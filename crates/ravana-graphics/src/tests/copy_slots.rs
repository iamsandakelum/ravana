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
use crate::list::copy::{Location, host_index};
use crate::list::handoff::{self, Run, Side};
use crate::list::host::HostList;
use crate::list::methods::{in_layout, slot};
use crate::list::object::{List, create_allocator, make_list};
use crate::memory::factory::{Kind, make};
use crate::object::{Object, S_OK};
use crate::resource::copies::{Ask, PcTexture, copy_of};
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
fn open_list() -> (*mut c_void, *mut c_void) {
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
fn slot_of<F: Copy>(list: *mut c_void, index: usize) -> F {
    unsafe { method(list, index * 8) }
}

/// Closes the title list at `list`, runs its PC side to the end on
/// `host`, and lets it and its allocator go.
fn close_and_run(host: &Host, (list, allocator): (*mut c_void, *mut c_void)) {
    let close: Close = slot_of(list, slot::CLOSE);
    assert_eq!(unsafe { close(list) }, S_OK);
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

/// A title texture of [`SIZE`] in the console's 4 KiB standard swizzle
/// holding `rows`, placed in memory of its own, which it returns.
pub(super) fn title_texture(rows: &[u8]) -> (Vec<u8>, *mut c_void) {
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
    let mut memory = vec![0_u8; usize::try_from(texture.size).unwrap() + (64 << 10)];
    let base = memory
        .as_ptr()
        .expose_provenance()
        .next_multiple_of(64 << 10);
    let skip = base - memory.as_ptr().expose_provenance();
    let bytes = PITCH * SIZE.1 as usize;
    layer
        .layout
        .tile(&mut memory[skip + start..], 0, 0, rows, PITCH, bytes)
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
/// written by the card; a region copied into a third lands at its corner
/// over that texture's own rows, which are brought up first; a texture
/// copied onto itself records nothing.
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
    let made = open_list();
    let copy: CopyResource = slot_of(made.0, in_layout(slot::COPY_RESOURCE_X, true));
    unsafe { copy(made.0, whole, source, 0) };
    unsafe { copy(made.0, source, source, 0) };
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
    unsafe {
        region(
            made.0,
            &raw const to,
            32,
            10,
            0,
            &raw const from,
            &raw const corner,
            0,
        );
    }
    close_and_run(host, made);
    let copy_at = |resource: *mut c_void| {
        unsafe { copy_of(resource.expose_provenance(), Ask::Peek) }
            .map(|(copy, _)| copy)
            .unwrap()
    };
    let (copied, regioned) = (copy_at(whole), copy_at(part));
    assert!(copied.is_written() && regioned.is_written());
    assert_eq!(read_back(host, &copied), rows);
    let landed = read_back(host, &regioned);
    for row in 0..SIZE.1 as usize {
        for column in 0..SIZE.0 as usize {
            let at = row * PITCH + column * 4;
            let inside = (32..48).contains(&column) && (10..14).contains(&row);
            let wanted = if inside {
                let from = (row - 8) * PITCH + (column - 24) * 4;
                &rows[from..from + 4]
            } else {
                &ground[at..at + 4]
            };
            assert_eq!(&landed[at..at + 4], wanted, "texel {column}, {row}");
        }
    }
    drop((copied, regioned));
    assert_eq!((release(source), release(whole), release(part)), (0, 0, 0));
    drop((source_memory, whole_memory, part_memory));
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
