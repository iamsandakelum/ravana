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
    COUNTS, Counted, TESTED, WHOLE_TESTED, buffer_of, card_written, is_item_block, item_block,
    item_copy, item_free,
};
use crate::list::barrier::laid;
use crate::list::barrier::layouts::{RENDER_TARGET, SHADER_RESOURCE, WHOLE};
use crate::list::barrier::scopes::{self, TitleTexture};
use crate::list::handoff::{Run, Side, read_backs_together};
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

/// Records into `list` the copy of `rows`, rows of [`ROW`] bytes, into the
/// first level of `copy` on `host`, the upload held by the list; the copy
/// in a state or layout that takes it, as the caller left it.
fn copy_rows(
    host: &crate::host::Host,
    list: &mut HostList,
    copy: &std::sync::Arc<PcTexture>,
    rows: &[u8],
) {
    let upload = make(host, Kind::Upload, u64::try_from(rows.len()).unwrap()).unwrap();
    assert!(ravana_sys::safe::write(upload.cpu, rows));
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
}

/// A list on `host` writing `rows`, rows of [`ROW`] bytes, into the first
/// level of `copy`, a copy Ravana moves, taken to copy-dest by the list's
/// use; closed.
fn writing(host: &crate::host::Host, copy: &std::sync::Arc<PcTexture>, rows: &[u8]) -> HostList {
    let mut list = HostList::fresh(host).unwrap();
    list.want(copy, 0x400);
    copy_rows(host, &mut list, copy, rows);
    assert!(list.close().is_ok());
    list
}

/// Writes `rows`, rows of [`ROW`] bytes, into the first level of `copy`
/// on the card, as a submission of its own on `host`.
fn fill_on_card(host: &crate::host::Host, copy: &std::sync::Arc<PcTexture>, rows: &[u8]) {
    submit(host, writing(host, copy, rows));
}

/// `list` as a run of its own.
fn run_of(list: HostList) -> Run {
    Run {
        sides: vec![Side {
            host: list,
            uploads: Vec::new(),
        }],
        order: vec![0],
    }
}

/// [`ROW`] times [`ROWS`] bytes, each of its place times `step` with the
/// row's number mixed in.
fn pattern(step: usize) -> Vec<u8> {
    (0..ROW * ROWS)
        .map(|at| u8::try_from((at * step + at / ROW * 3) % 239).unwrap())
        .collect()
}

/// The [`ROW`] times [`ROWS`] bytes the read-back buffer at `cpu` holds.
fn buffer_rows(cpu: usize) -> Vec<u8> {
    unsafe { std::slice::from_raw_parts(std::ptr::with_exposed_provenance::<u8>(cpu), ROW * ROWS) }
        .to_vec()
}

/// Releases the title object at `resource`, its last reference.
fn release_last(resource: usize) {
    let object = std::ptr::with_exposed_provenance_mut::<c_void>(resource);
    let release: unsafe extern "system" fn(*mut c_void) -> u32 = unsafe { method(object, 0x10) };
    assert_eq!(unsafe { release(object) }, 0);
}

/// On the card: a game submission cut at its waits into two runs, each
/// writing a texture the game reads on the processor, Ravana moving its
/// copy, is taken as one for the read-back with `RAVANA_READBACKS_WHOLE`:
/// once the first part has run the texture's buffer still holds what it
/// held before the submission, never the texture as that part left it, and
/// once the last part has run it holds what the last part wrote. With the
/// switch at 0 the runs are not taken as one and the first part's rows show
/// in the buffer between the two, as before.
#[test]
fn a_cut_submission_reads_back_behind_its_last_part() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    TESTED.set(true);
    let Some(host) = crate::host::host() else {
        TESTED.set(false);
        return;
    };
    for whole in [true, false] {
        WHOLE_TESTED.set(Some(whole));
        let mut memory = Vec::new();
        let (resource, _) = texture_with(0x1, &mut memory);
        let cpu = unsafe { buffer_of(host, resource) }.unwrap();
        let (copy, _) = unsafe { copy_of(resource, Ask::Peek) }.unwrap();
        let (early, late) = (pattern(3), pattern(11));
        let mut parts = [
            run_of(writing(host, &copy, &early)),
            run_of(writing(host, &copy, &late)),
        ];
        assert_eq!(read_backs_together(parts.iter_mut()), whole);
        let [first, last] = parts;
        first.run(host);
        if whole {
            assert!(buffer_rows(cpu).iter().all(|&byte| byte == 0));
        } else {
            assert_eq!(buffer_rows(cpu), early);
        }
        last.run(host);
        assert_eq!(buffer_rows(cpu), late);
        drop(copy);
        release_last(resource);
    }
    WHOLE_TESTED.set(None);
    TESTED.set(false);
}

/// A title render target of 64 by 16 texels of four bytes, made at
/// `address`, memory the card alone writes, in the barrier `layout`: its
/// resource object.
fn laid_target(address: u64, layout: u32) -> usize {
    let description = ResourceDescription {
        dimension: 3,
        width: 64,
        height: 16,
        depth_or_array: 1,
        mips: 1,
        format: 28,
        samples: 1,
        flags: 0x1,
        ..ResourceDescription::default()
    };
    let mut out = std::ptr::null_mut();
    let made = unsafe {
        create_at(
            std::ptr::null_mut(),
            address,
            &raw const description,
            layout,
            std::ptr::null(),
            &ID3D12Resource::IID,
            &raw mut out,
        )
    };
    assert_eq!(made, S_OK);
    out.expose_provenance()
}

/// A title entry of the whole texture `resource` from `layout[0]` to
/// `layout[1]`, every stage and any access on both sides.
const fn entry(resource: usize, layout: [u32; 2]) -> TitleTexture {
    TitleTexture {
        sync: [scopes::SYNC_ALL, scopes::SYNC_ALL],
        access: [scopes::ACCESS_COMMON, scopes::ACCESS_COMMON],
        layout,
        resource,
        range: WHOLE,
        flags: 0,
        pad: 0,
    }
}

/// Records into `list` on `host` the copy of `rows` into the first level of
/// the laid copy `copy`, found in `layout`, as work of the card's that no
/// barrier of the title's names: taken to copy-dest and back around it.
fn write_laid(
    host: &crate::host::Host,
    list: &mut HostList,
    copy: &std::sync::Arc<PcTexture>,
    layout: u32,
    rows: &[u8],
) {
    let [there, back] = laid::around(copy, WHOLE, layout, laid::ACCESS_COPY_DEST).unwrap();
    laid::record_textures(list.list(), &[there]);
    copy_rows(host, list, copy, rows);
    laid::record_textures(list.list(), &[back]);
}

/// The layout every subresource of the laid copy `copy` is in after the
/// lists submitted so far.
fn kept_layout(copy: &PcTexture) -> u32 {
    copy.laid()
        .unwrap()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .layout_of(WHOLE)
        .unwrap()
}

/// The test words a laid test sets, put back as it ends, passed or not:
/// read-backs on, [`super::whole`] as asked, and the title's barriers
/// passed with their layouts on every thread.
struct LaidWords;

impl LaidWords {
    /// Sets the words for a laid test.
    fn set() -> Self {
        scopes::TESTED.store(scopes::LAYOUTS, Ordering::Relaxed);
        TESTED.set(true);
        Self
    }
}

impl Drop for LaidWords {
    /// Puts the words back.
    fn drop(&mut self) {
        WHOLE_TESTED.set(None);
        TESTED.set(false);
        scopes::TESTED.store(0, Ordering::Relaxed);
    }
}

/// The texture of a laid test, made at `address` in the shader-resource
/// layout with its read-back buffer, on `host`: its resource object, the
/// buffer's address and its copy, laid out by the title's barriers.
fn laid_kept(host: &crate::host::Host, address: u64) -> (usize, usize, std::sync::Arc<PcTexture>) {
    let resource = laid_target(address, SHADER_RESOURCE);
    let cpu = unsafe { buffer_of(host, resource) }.unwrap();
    let (copy, _) = unsafe { copy_of(resource, Ask::Peek) }.unwrap();
    assert!(copy.laid().is_some());
    (resource, cpu, copy)
}

/// On the card with the title's barriers passed with their layouts: a game
/// submission cut at its waits whose first part takes a laid render target
/// the game reads on the processor into the render-target layout, and
/// whose last part writes it and takes it back to shader resource, copies
/// it behind the last part with `RAVANA_READBACKS_WHOLE`, its buffer
/// holding the last part's rows. With the switch at 0 it was copied behind
/// the first part, before the write, and never again: the buffer misses
/// the rows. The debug layer, when it is on, says nothing.
#[test]
fn a_laid_texture_written_after_a_wait_is_read_back() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    if !crate::list::barrier::takes_enhanced(host.device()) {
        return;
    }
    let _words = LaidWords::set();
    for (round, whole) in [(0_u64, true), (1, false)] {
        WHOLE_TESTED.set(Some(whole));
        let (resource, cpu, copy) = laid_kept(host, 0x7731_0000_0000 + (round << 24));
        let rows = pattern(7 + usize::try_from(round).unwrap());
        let mut taking = HostList::fresh(host).unwrap();
        let into = entry(resource, [SHADER_RESOURCE, RENDER_TARGET]);
        unsafe { laid::record(&mut taking, &[], &[into]) };
        assert!(taking.close().is_ok());
        let mut written = HostList::fresh(host).unwrap();
        write_laid(host, &mut written, &copy, RENDER_TARGET, &rows);
        let out = entry(resource, [RENDER_TARGET, SHADER_RESOURCE]);
        unsafe { laid::record(&mut written, &[], &[out]) };
        assert!(written.close().is_ok());
        let mut parts = [run_of(taking), run_of(written)];
        assert_eq!(read_backs_together(parts.iter_mut()), whole);
        let [first, last] = parts;
        first.run(host);
        last.run(host);
        if whole {
            assert_eq!(buffer_rows(cpu), rows);
        } else {
            assert_ne!(buffer_rows(cpu), rows);
        }
        drop(copy);
        release_last(resource);
    }
    assert_eq!(crate::removal::layer_messages(host.device()), None);
}

/// On the card with the title's barriers passed with their layouts: a list
/// whose call of the game's writes a laid render target the game reads on
/// the processor, bound as a target with no barrier of the game's taking it
/// into a layout that writes, is copied behind its submission with
/// `RAVANA_READBACKS_WHOLE`, counted, its buffer holding what the list
/// wrote. With the switch at 0 nothing in the list counted as a write and
/// the buffer missed the rows.
#[test]
fn a_laid_texture_written_by_calls_is_read_back() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    if !crate::list::barrier::takes_enhanced(host.device()) {
        return;
    }
    let _words = LaidWords::set();
    for (round, whole) in [(0_u64, true), (1, false)] {
        WHOLE_TESTED.set(Some(whole));
        let (resource, cpu, copy) = laid_kept(host, 0x7741_0000_0000 + (round << 24));
        let rows = pattern(13 + usize::try_from(round).unwrap());
        let calls = COUNTS[Counted::CallWrites as usize].load(Ordering::Relaxed);
        let mut list = HostList::fresh(host).unwrap();
        list.want(&copy, 0x4);
        write_laid(host, &mut list, &copy, kept_layout(&copy), &rows);
        assert!(list.close().is_ok());
        submit(host, list);
        let counted = COUNTS[Counted::CallWrites as usize].load(Ordering::Relaxed) - calls;
        if whole {
            assert_eq!(buffer_rows(cpu), rows);
            assert!(counted >= 1);
        } else {
            assert_ne!(buffer_rows(cpu), rows);
        }
        drop(copy);
        release_last(resource);
    }
    assert_eq!(crate::removal::layer_messages(host.device()), None);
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
