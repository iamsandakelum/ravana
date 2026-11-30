//! Tests of texture uploads on this PC's graphics card: console layouts,
//! planes from the process's memory and from title memory, and textures
//! only some of whose levels are mapped.

use ravana_formats::{Dimension, Texture, TextureDesc};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMMAND_LIST_TYPE_DIRECT, D3D12_COMMAND_QUEUE_DESC, D3D12_FENCE_FLAG_NONE,
    D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_READBACK,
    D3D12_PLACED_SUBRESOURCE_FOOTPRINT, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COPY_DEST,
    D3D12_TEXTURE_COPY_LOCATION, D3D12_TEXTURE_COPY_LOCATION_0,
    D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT, D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
    ID3D12CommandAllocator, ID3D12CommandList, ID3D12CommandQueue, ID3D12Fence,
    ID3D12GraphicsCommandList, ID3D12Resource,
};
use windows::core::Interface;

use super::{drain, enqueue};
use crate::host::host;

/// `MEM_COMMIT | MEM_RESERVE`.
const COMMIT_RESERVE: u32 = 0x3000;

/// `PAGE_READWRITE`.
const READ_WRITE: u32 = 0x04;

/// `PAGE_NOACCESS`.
const NO_ACCESS: u32 = 0x01;

/// `MEM_RELEASE`.
const MEM_RELEASE: u32 = 0x8000;

/// Level 0 of the PC texture `texture`, row by row, `row_bytes` a row.
pub(crate) fn read_back(
    texture: &ID3D12Resource,
    row_bytes: usize,
    rows: usize,
) -> Option<Vec<u8>> {
    read_subresource(texture, 0, row_bytes, rows)
}

/// Subresource `index` of the PC texture `texture`, row by row,
/// `row_bytes` a row.
fn read_subresource(
    texture: &ID3D12Resource,
    index: u32,
    row_bytes: usize,
    rows: usize,
) -> Option<Vec<u8>> {
    let device = host()?.device();
    let desc = unsafe { texture.GetDesc() };
    let mut footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
    let mut total = 0_u64;
    unsafe {
        device.GetCopyableFootprints(
            &raw const desc,
            index,
            1,
            0,
            Some(&raw mut footprint),
            None,
            None,
            Some(&raw mut total),
        );
    }
    let heap = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_READBACK,
        ..Default::default()
    };
    let buffer_desc = crate::arena::buffer_desc(total, D3D12_RESOURCE_FLAG_NONE);
    let mut buffer: Option<ID3D12Resource> = None;
    unsafe {
        device.CreateCommittedResource(
            &raw const heap,
            D3D12_HEAP_FLAG_NONE,
            &raw const buffer_desc,
            D3D12_RESOURCE_STATE_COPY_DEST,
            None,
            &raw mut buffer,
        )
    }
    .ok()?;
    let buffer = buffer?;
    let queue_desc = D3D12_COMMAND_QUEUE_DESC {
        Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
        ..Default::default()
    };
    let queue: ID3D12CommandQueue =
        unsafe { device.CreateCommandQueue(&raw const queue_desc) }.ok()?;
    let allocator: ID3D12CommandAllocator =
        unsafe { device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT) }.ok()?;
    let list: ID3D12GraphicsCommandList =
        unsafe { device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None) }
            .ok()?;
    let destination = D3D12_TEXTURE_COPY_LOCATION {
        pResource: std::mem::ManuallyDrop::new(Some(buffer.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                Offset: 0,
                ..footprint
            },
        },
    };
    let source = D3D12_TEXTURE_COPY_LOCATION {
        pResource: std::mem::ManuallyDrop::new(Some(texture.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            SubresourceIndex: index,
        },
    };
    unsafe { list.CopyTextureRegion(&raw const destination, 0, 0, 0, &raw const source, None) };
    drop(std::mem::ManuallyDrop::into_inner(destination.pResource));
    drop(std::mem::ManuallyDrop::into_inner(source.pResource));
    unsafe { list.Close() }.ok()?;
    let list: ID3D12CommandList = list.cast().ok()?;
    unsafe { queue.ExecuteCommandLists(&[Some(list)]) };
    let fence: ID3D12Fence = unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.ok()?;
    unsafe { queue.Signal(&fence, 1) }.ok()?;
    while unsafe { fence.GetCompletedValue() } < 1 {
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    let mut mapped = std::ptr::null_mut();
    unsafe { buffer.Map(0, None, Some(&raw mut mapped)) }.ok()?;
    let pitch = usize::try_from(footprint.Footprint.RowPitch).ok()?;
    let mut rows_out = Vec::with_capacity(row_bytes * rows);
    for row in 0..rows {
        let start = mapped.cast::<u8>().wrapping_add(row * pitch);
        let bytes = unsafe { std::slice::from_raw_parts(start, row_bytes) };
        rows_out.extend_from_slice(bytes);
    }
    unsafe { buffer.Unmap(0, None) };
    Some(rows_out)
}

/// A 3840x2160 plane of a byte a texel, laid out linear as the console
/// does.
fn plane_desc() -> TextureDesc {
    TextureDesc {
        dimension: Dimension::D2,
        width: 3840,
        height: 2160,
        depth_or_array: 1,
        mips: 1,
        format: 61,
        samples: 1,
        layout: ravana_formats::texture::LAYOUT_ROW_MAJOR,
        flags: 0,
    }
}

/// Rows of a 4K plane, a pattern of `step`.
fn plane_rows(step: u32) -> Vec<u8> {
    (0..3840 * 2160_u32)
        .map(|at| u8::try_from((at * step + at / 3840) % 251).unwrap())
        .collect()
}

/// A texture tiled as the console lays it out reaches the PC texture as
/// the rows it was made from.
#[test]
fn uploads_console_layouts() {
    let Some(_card) = crate::host::card() else {
        return;
    };
    let desc = TextureDesc {
        dimension: Dimension::D2,
        width: 64,
        height: 32,
        depth_or_array: 1,
        mips: 1,
        format: 28,
        samples: 1,
        layout: 0,
        flags: 0,
    };
    let console = Texture::new(&desc, crate::pipes()).unwrap();
    let plane = console.planes.first().unwrap();
    let rows: Vec<u8> = (0..64 * 32 * 4_u32)
        .map(|at| u8::try_from((at * 7 + at / 251) % 251).unwrap())
        .collect();
    let mut tiled = vec![0_u8; usize::try_from(console.size).unwrap()];
    let start = usize::try_from(plane.offset).unwrap();
    plane
        .layout
        .tile(&mut tiled[start..], 0, 0, &rows, 64 * 4, 64 * 4 * 32)
        .unwrap();
    let made = crate::texture::make(&desc, 0).unwrap();
    enqueue(
        std::sync::Arc::clone(&made),
        desc,
        tiled.as_ptr() as u64,
        None,
    );
    drain();
    let read = read_back(made.resource(), 64 * 4, 32).unwrap();
    assert_eq!(read, rows);
}

/// Two different 4K planes of a byte a texel in the process's memory,
/// queued one after the other, each reach their own texture exactly.
#[test]
fn uploads_planes_back_to_back() {
    let Some(_card) = crate::host::card() else {
        return;
    };
    let desc = plane_desc();
    let planes: Vec<Vec<u8>> = [3_u32, 5].iter().map(|&step| plane_rows(step)).collect();
    let made: Vec<_> = planes
        .iter()
        .map(|_| crate::texture::make(&desc, 0).unwrap())
        .collect();
    for (texture, rows) in made.iter().zip(&planes) {
        enqueue(
            std::sync::Arc::clone(texture),
            desc,
            rows.as_ptr() as u64,
            None,
        );
    }
    drain();
    for (texture, rows) in made.iter().zip(&planes) {
        let read = read_back(texture.resource(), 3840, 2160).unwrap();
        assert!(read == *rows, "a plane read back other bytes");
    }
}

/// A 4K plane in title memory, whose arena is open, is copied by the GPU
/// from the arena exactly, and again once its bytes change.
#[test]
fn uploads_a_plane_from_title_memory() {
    let Some(host) = crate::host::card() else {
        return;
    };
    crate::title::attach_for_tests(host.device());
    let desc = plane_desc();
    let bytes: usize = 3840 * 2160;
    let (section, view, base, _) = crate::own::section(bytes.next_multiple_of(1 << 16)).unwrap();
    assert!(crate::title::title().wait_open(std::time::Duration::from_secs(20)));
    let va = base as u64;
    assert!(crate::title::title().resolve(va, bytes as u64).is_some());
    let made = crate::texture::make(&desc, 0).unwrap();
    for step in [7_u32, 11] {
        let rows = plane_rows(step);
        assert!(view.write(0, &rows));
        enqueue(std::sync::Arc::clone(&made), desc, va, None);
        drain();
        let read = read_back(made.resource(), 3840, 2160).unwrap();
        assert!(read == rows, "the plane read back other bytes");
    }
    std::mem::forget(view);
    std::mem::forget(section);
}

/// A texture of nine levels whose large levels are not yet mapped gets its
/// small levels and zeros for the rest; once all of it is mapped, its next
/// upload brings the large levels as well.
#[test]
fn uploads_the_mapped_levels() {
    let Some(_card) = crate::host::card() else {
        return;
    };
    let desc = TextureDesc {
        dimension: Dimension::D2,
        width: 1024,
        height: 1024,
        depth_or_array: 1,
        mips: 9,
        format: 71,
        samples: 1,
        layout: 0,
        flags: 0,
    };
    let console = Texture::new(&desc, crate::pipes()).unwrap();
    let layout = &console.planes.first().unwrap().layout;
    let size = usize::try_from(console.size).unwrap();
    let mut tiled = vec![0_u8; size];
    let mut levels = Vec::new();
    for mip in 0..9 {
        let level = layout.mips[mip as usize];
        let row_bytes = level.width as usize * 8;
        let rows: Vec<u8> = (0..row_bytes * level.height as usize)
            .map(|at| u8::try_from((at * 13 + at / 97 + mip as usize) % 251).unwrap())
            .collect();
        layout
            .tile(
                &mut tiled,
                mip,
                0,
                &rows,
                row_bytes,
                row_bytes * level.height as usize,
            )
            .unwrap();
        levels.push((row_bytes, level.height as usize, rows));
    }
    let region = size.next_multiple_of(1 << 16);
    let base = ravana_sys::vm::allocate(
        None,
        region,
        COMMIT_RESERVE,
        READ_WRITE,
        ravana_sys::vm::Placement::ANYWHERE,
    )
    .unwrap();
    unsafe { std::ptr::copy_nonoverlapping(tiled.as_ptr(), base as *mut u8, size) };
    let large = layout.span(0, 0).unwrap();
    let boundary = usize::try_from(large.start).unwrap() & !0xFFFF;
    unsafe { ravana_sys::vm::protect(base + boundary, region - boundary, NO_ACCESS) }.unwrap();
    let made = crate::texture::make(&desc, 0).unwrap();
    enqueue(std::sync::Arc::clone(&made), desc, base as u64, None);
    drain();
    for (mip, (row_bytes, rows, expected)) in (0_u32..).zip(&levels) {
        let read = read_subresource(made.resource(), mip, *row_bytes, *rows).unwrap();
        let span = layout.span(mip, 0).unwrap();
        if span.end <= boundary as u64 {
            assert!(read == *expected, "level {mip} read back other bytes");
        } else {
            assert!(
                read.iter().all(|&byte| byte == 0),
                "level {mip} is not clear"
            );
        }
    }
    unsafe { ravana_sys::vm::protect(base + boundary, region - boundary, READ_WRITE) }.unwrap();
    enqueue(std::sync::Arc::clone(&made), desc, base as u64, None);
    drain();
    for (mip, (row_bytes, rows, expected)) in (0_u32..).zip(&levels) {
        let read = read_subresource(made.resource(), mip, *row_bytes, *rows).unwrap();
        assert!(
            read == *expected,
            "level {mip} read back other bytes once mapped"
        );
    }
    unsafe { ravana_sys::vm::free(base, 0, MEM_RELEASE) }.unwrap();
}
