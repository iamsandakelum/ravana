//! Textures read back into buffers of their own, with a texture and memory
//! of the test's own.

use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::sync::PoisonError;
use std::sync::atomic::Ordering;

use windows::Win32::Graphics::Direct3D12::{
    D3D12_PLACED_SUBRESOURCE_FOOTPRINT, D3D12_SUBRESOURCE_FOOTPRINT, D3D12_TEXTURE_COPY_LOCATION,
    D3D12_TEXTURE_COPY_LOCATION_0, D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
    D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX, ID3D12GraphicsCommandList, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;
use windows::core::Interface;

use super::{
    COUNTS, Counted, TESTED, buffer_of, card_written, is_item_block, item_block, item_copy,
    item_free,
};
use crate::list::handoff::{Run, Side};
use crate::list::host::HostList;
use crate::list::object::{List, make_list};
use crate::memory::factory::{Kind, make};
use crate::object::{Object, S_OK};
use crate::resource::copies::{Ask, PcTexture, copy_of};
use crate::resource::formats::{self, ResourceDescription};
use crate::resource::objects::create_at;
use crate::tests::method;

/// The texels' rows: 64 texels of four bytes, one row of 256 bytes each.
const ROW: usize = 256;

/// The rows.
const ROWS: usize = 16;

/// Runs `list` as a submission of its own on `host`.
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

/// On the card: a texture the game reads on the processor has a buffer of
/// zeros until a list writes it; behind that list's submission its first
/// level is in the buffer, row by row at the buffer's pitch; a submission
/// whose list only reads it copies nothing.
#[test]
fn written_textures_are_copied_into_their_buffers() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    TESTED.set(true);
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
    let title = vec![0_u8; usize::try_from(texture.size).unwrap() + (64 << 10)];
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
    let cpu = unsafe { buffer_of(host, resource) }.unwrap();
    let kept = || {
        unsafe {
            std::slice::from_raw_parts(std::ptr::with_exposed_provenance::<u8>(cpu), ROW * ROWS)
        }
        .to_vec()
    };
    assert!(kept().iter().all(|&byte| byte == 0));
    let (copy, _) = unsafe { copy_of(resource, Ask::Peek) }.unwrap();
    let rows: Vec<u8> = (0..ROW * ROWS)
        .map(|at| u8::try_from((at * 7 + at / ROW) % 251).unwrap())
        .collect();
    let upload = make(host, Kind::Upload, u64::try_from(rows.len()).unwrap()).unwrap();
    assert!(ravana_sys::safe::write(upload.cpu, &rows));
    let mut list = HostList::fresh(host).unwrap();
    list.want(&copy, 0x400);
    let target = D3D12_TEXTURE_COPY_LOCATION {
        pResource: ManuallyDrop::new(Some(copy.texture().clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            SubresourceIndex: 0,
        },
    };
    let source = D3D12_TEXTURE_COPY_LOCATION {
        pResource: ManuallyDrop::new(Some(upload.resource.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                Offset: 0,
                Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                    Format: DXGI_FORMAT(28),
                    Width: 64,
                    Height: 16,
                    Depth: 1,
                    RowPitch: 256,
                },
            },
        },
    };
    unsafe {
        list.list()
            .CopyTextureRegion(&raw const target, 0, 0, 0, &raw const source, None);
    }
    drop(ManuallyDrop::into_inner(target.pResource));
    drop(ManuallyDrop::into_inner(source.pResource));
    assert!(list.close().is_ok());
    submit(host, list);
    assert_eq!(kept(), rows);
    let copies = COUNTS[Counted::Copies as usize].load(Ordering::Relaxed);
    let mut reading = HostList::fresh(host).unwrap();
    reading.want(&copy, 0x40);
    assert!(reading.close().is_ok());
    submit(host, reading);
    assert_eq!(
        COUNTS[Counted::Copies as usize].load(Ordering::Relaxed),
        copies
    );
    drop(copy);
    let release: unsafe extern "system" fn(*mut c_void) -> u32 = unsafe { method(out, 0x10) };
    assert_eq!(unsafe { release(out) }, 0);
    drop(title);
}

/// A title texture of 64 by 16 texels with `flags` at its own memory, held
/// in `title`: its resource object and its memory's address.
fn texture_with(flags: u32, title: &mut Vec<u8>) -> (usize, usize) {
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
    let texture = formats::layout(&description).unwrap();
    *title = vec![0_u8; usize::try_from(texture.size).unwrap() + (64 << 10)];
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
    (out.expose_provenance(), base)
}

/// The game's lock of the texture whose resource object is `resource`, in
/// `mode`, as the lock layout the test tells places them, its texture at
/// +0x30 the game's texture object `object`, the resource at its +0x20,
/// and the mode at +0x3C.
fn lock_of(resource: usize, mode: u8, object: &mut [u64; 8]) -> [u64; 8] {
    object[4] = u64::try_from(resource).unwrap();
    let mut lock = [0_u64; 8];
    lock[6] = u64::try_from(object.as_ptr().expose_provenance()).unwrap();
    lock[7] = u64::from(mode) << 32;
    lock
}

/// Maps the texture whose resource object is `resource` through its
/// object's Map with the read range `range` into `lock`, the game's lock:
/// the address the Map gave.
fn mapped(resource: usize, range: Option<[u64; 2]>, lock: &mut [u64; 8]) -> usize {
    let object = std::ptr::with_exposed_provenance_mut::<c_void>(resource);
    let map: unsafe extern "system" fn(*mut c_void, u32, *const c_void, *mut *mut c_void) -> i32 =
        unsafe { method(object, 0x40) };
    let range = range.as_ref().map_or(std::ptr::null(), |range| {
        std::ptr::from_ref(range).cast::<c_void>()
    });
    let out = lock.as_mut_ptr().cast::<*mut c_void>();
    assert_eq!(unsafe { map(object, 0, range, out) }, S_OK);
    usize::try_from(lock[0]).unwrap()
}

/// On the card, once the build's lock layout is told: a lock of the
/// game's that only reads, mapping a texture the card writes from its
/// start, is answered with the texture's read-back buffer; a lock that may
/// write, a read from past the start, a Map whose out pointer names
/// another texture, and a read of a texture the game fills that the card
/// never wrote, keep the texture's memory.
#[test]
fn read_locks_of_card_written_textures_take_their_buffers() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    TESTED.set(true);
    let Some(host) = crate::host::host() else {
        TESTED.set(false);
        return;
    };
    super::read_maps(super::LockLayout {
        texture: 0x30,
        resource: 0x20,
        mode: 0x3C,
    });
    let (mut target_memory, mut filled_memory) = (Vec::new(), Vec::new());
    let (target, target_at) = texture_with(0x1, &mut target_memory);
    let (filled, filled_at) = texture_with(0, &mut filled_memory);
    let mut object = [0_u64; 8];
    let mut lock = lock_of(target, 1, &mut object);
    let answered = mapped(target, None, &mut lock);
    assert_eq!(Some(answered), unsafe { buffer_of(host, target) });
    assert_ne!(answered, target_at);
    let mut writing = lock_of(target, 2, &mut object);
    assert_eq!(mapped(target, None, &mut writing), target_at);
    let mut past = lock_of(target, 1, &mut object);
    assert_eq!(mapped(target, Some([256, 512]), &mut past), target_at);
    let mut other = lock_of(filled, 1, &mut object);
    assert_eq!(mapped(target, None, &mut other), target_at);
    let mut fills = lock_of(filled, 1, &mut object);
    assert_eq!(mapped(filled, None, &mut fills), filled_at);
    TESTED.set(false);
    for resource in [target, filled] {
        let object = std::ptr::with_exposed_provenance_mut::<c_void>(resource);
        let release: unsafe extern "system" fn(*mut c_void) -> u32 =
            unsafe { method(object, 0x10) };
        assert_eq!(unsafe { release(object) }, 0);
    }
}

/// Writes `rows`, rows of [`ROW`] bytes, into the first level of `copy`
/// on the card, as a submission of its own on `host`.
fn fill_on_card(host: &crate::host::Host, copy: &std::sync::Arc<PcTexture>, rows: &[u8]) {
    let upload = make(host, Kind::Upload, u64::try_from(rows.len()).unwrap()).unwrap();
    assert!(ravana_sys::safe::write(upload.cpu, rows));
    let mut list = HostList::fresh(host).unwrap();
    list.want(copy, 0x400);
    let target = D3D12_TEXTURE_COPY_LOCATION {
        pResource: ManuallyDrop::new(Some(copy.texture().clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            SubresourceIndex: 0,
        },
    };
    let source = D3D12_TEXTURE_COPY_LOCATION {
        pResource: ManuallyDrop::new(Some(upload.resource.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                Offset: 0,
                Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                    Format: DXGI_FORMAT(28),
                    Width: 64,
                    Height: 16,
                    Depth: 1,
                    RowPitch: 256,
                },
            },
        },
    };
    unsafe {
        list.list()
            .CopyTextureRegion(&raw const target, 0, 0, 0, &raw const source, None);
    }
    drop(ManuallyDrop::into_inner(target.pResource));
    drop(ManuallyDrop::into_inner(source.pResource));
    list.hold(upload);
    assert!(list.close().is_ok());
    submit(host, list);
}

/// On the card: an item over a texture the card writes gets a block of
/// its level, rows at the item's pitch, here twice the card's; a level the
/// texture has not gets none, nor does an item over a texture the game
/// fills count as one the card writes. The item's copy, recorded through a
/// list of the game's where the game records it, fills the block from the
/// texture's copy, row by row at the item's pitch, once the list has run;
/// the block goes with the item, once, and the game's own destinations are
/// none of Ravana's.
#[test]
fn items_over_card_written_textures_copy_into_their_blocks() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    TESTED.set(true);
    let Some(host) = crate::host::host() else {
        TESTED.set(false);
        return;
    };
    let (mut target_memory, mut filled_memory) = (Vec::new(), Vec::new());
    let (target, _) = texture_with(0x1, &mut target_memory);
    let (filled, _) = texture_with(0, &mut filled_memory);
    assert!(unsafe { card_written(target) });
    assert!(!unsafe { card_written(filled) });
    assert_eq!(unsafe { item_block(host, target, (1, 0), 256, 0) }, None);
    let pitch = 2 * ROW;
    let wide = u32::try_from(pitch).unwrap();
    let block = unsafe { item_block(host, target, (0, 0), wide, 0) }.unwrap();
    assert!(is_item_block(block));
    let rows: Vec<u8> = (0..ROW * ROWS)
        .map(|at| u8::try_from((at * 5 + at / ROW * 3) % 241).unwrap())
        .collect();
    let (copy, _) = unsafe { copy_of(target, Ask::Peek) }.unwrap();
    fill_on_card(host, &copy, &rows);
    let mut list = std::ptr::null_mut();
    let id = ID3D12GraphicsCommandList::IID;
    assert_eq!(
        unsafe { make_list(0, true, &raw const id, &raw mut list) },
        S_OK
    );
    assert!(unsafe { item_copy(list, block) });
    unsafe { crate::list::thin::settle(list) };
    let recorded = unsafe { Object::<List>::state(list) }.lock().host.take();
    let mut recorded = recorded.unwrap();
    assert!(recorded.close().is_ok());
    submit(host, recorded);
    let held = unsafe {
        std::slice::from_raw_parts(std::ptr::with_exposed_provenance::<u8>(block), pitch * ROWS)
    };
    for (number, row) in rows.chunks(ROW).enumerate() {
        assert_eq!(&held[number * pitch..number * pitch + ROW], row);
    }
    assert!(item_free(block));
    assert!(!item_free(block));
    assert!(!is_item_block(block));
    assert!(!unsafe { item_copy(list, block) });
    let release: unsafe extern "system" fn(*mut c_void) -> u32 = unsafe { method(list, 0x10) };
    let _ = unsafe { release(list) };
    drop(copy);
    TESTED.set(false);
    for resource in [target, filled] {
        let object = std::ptr::with_exposed_provenance_mut::<c_void>(resource);
        let release: unsafe extern "system" fn(*mut c_void) -> u32 =
            unsafe { method(object, 0x10) };
        assert_eq!(unsafe { release(object) }, 0);
    }
}
