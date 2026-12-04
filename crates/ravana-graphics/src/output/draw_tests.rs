//! The back buffer drawn on WARP and the card: a picture copied whole,
//! and one copied at its own size into a black screen.

use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::sync::{Mutex, PoisonError};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMMAND_LIST_TYPE_DIRECT, D3D12_DESCRIPTOR_HEAP_DESC, D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
    D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE, D3D12_HEAP_TYPE_DEFAULT,
    D3D12_HEAP_TYPE_READBACK, D3D12_HEAP_TYPE_UPLOAD, D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
    D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_BUFFER, D3D12_RESOURCE_DIMENSION_TEXTURE2D,
    D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET, D3D12_RESOURCE_FLAG_NONE,
    D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COPY_SOURCE,
    D3D12_RESOURCE_STATE_GENERIC_READ, D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,
    D3D12_RESOURCE_STATE_PRESENT, D3D12_RESOURCE_STATES, D3D12_TEXTURE_COPY_LOCATION,
    D3D12_TEXTURE_COPY_LOCATION_0, D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
    D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX, D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
    ID3D12CommandAllocator, ID3D12DescriptorHeap, ID3D12GraphicsCommandList, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter1, IDXGIFactory4,
};
use windows::core::Interface;

use super::draw::{self, Shown, Target};
use super::plan::{Composer, Given, Overlay, Path, plan};
use crate::host::Host;

/// One drawing test at a time on a card.
static CARD: Mutex<()> = Mutex::new(());

/// Opaque black, as read back.
const BLACK_READ: [u8; 4] = [0, 0, 0, 255];

/// The bytes of a pixel of the base: its column and row, and two marks,
/// so every pixel differs and none is black.
fn base_pixel(column: u32, row: u32) -> [u8; 4] {
    let mark = |value: u32| u8::try_from(value).unwrap();
    [mark(column * 16 + 1), mark(row * 16 + 2), 0x5A, 0xC3]
}

/// Windows' software adapter.
fn warp() -> IDXGIAdapter1 {
    let factory: IDXGIFactory4 =
        unsafe { CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)) }.unwrap();
    unsafe { factory.EnumWarpAdapter() }.unwrap()
}

/// A committed resource of `description` in `heap`, in `state`.
fn committed(
    host: &Host,
    description: &D3D12_RESOURCE_DESC,
    heap: D3D12_HEAP_TYPE,
    state: D3D12_RESOURCE_STATES,
) -> ID3D12Resource {
    let properties = D3D12_HEAP_PROPERTIES {
        Type: heap,
        ..Default::default()
    };
    let mut made: Option<ID3D12Resource> = None;
    unsafe {
        host.device().CreateCommittedResource(
            &raw const properties,
            D3D12_HEAP_FLAG_NONE,
            description,
            state,
            None,
            &raw mut made,
        )
    }
    .unwrap();
    made.unwrap()
}

/// A texture of `size` in bytes, in `state`, a render target when
/// `target`.
fn texture(
    host: &Host,
    size: (u32, u32),
    state: D3D12_RESOURCE_STATES,
    target: bool,
) -> ID3D12Resource {
    let description = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: u64::from(size.0),
        Height: size.1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Flags: if target {
            D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET
        } else {
            D3D12_RESOURCE_FLAG_NONE
        },
        ..Default::default()
    };
    committed(host, &description, D3D12_HEAP_TYPE_DEFAULT, state)
}

/// A buffer of `bytes` in `heap`, in `state`.
fn buffer(
    host: &Host,
    bytes: u64,
    heap: D3D12_HEAP_TYPE,
    state: D3D12_RESOURCE_STATES,
) -> ID3D12Resource {
    let description = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: bytes,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    committed(host, &description, heap, state)
}

/// The footprint of `texture`'s only subresource, and the bytes it takes.
fn footprint(host: &Host, texture: &ID3D12Resource) -> (D3D12_PLACED_SUBRESOURCE_FOOTPRINT, u64) {
    let description = unsafe { texture.GetDesc() };
    let mut layout = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
    let mut total = 0_u64;
    unsafe {
        host.device().GetCopyableFootprints(
            &raw const description,
            0,
            1,
            0,
            Some(&raw mut layout),
            None,
            None,
            Some(&raw mut total),
        );
    }
    (layout, total)
}

/// A copy location of `buffer` laid out as `layout`.
fn laid_out(
    buffer: &ID3D12Resource,
    layout: D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
) -> D3D12_TEXTURE_COPY_LOCATION {
    D3D12_TEXTURE_COPY_LOCATION {
        pResource: ManuallyDrop::new(Some(buffer.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            PlacedFootprint: layout,
        },
    }
}

/// A copy location of `texture`'s only subresource.
fn subresource(texture: &ID3D12Resource) -> D3D12_TEXTURE_COPY_LOCATION {
    D3D12_TEXTURE_COPY_LOCATION {
        pResource: ManuallyDrop::new(Some(texture.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            SubresourceIndex: 0,
        },
    }
}

/// Lets go of the references `location` holds.
fn release(mut location: D3D12_TEXTURE_COPY_LOCATION) {
    unsafe { ManuallyDrop::drop(&mut location.pResource) };
}

/// An open direct list of `host`, with its allocator.
fn open_list(host: &Host) -> (ID3D12CommandAllocator, ID3D12GraphicsCommandList) {
    let allocator: ID3D12CommandAllocator = unsafe {
        host.device()
            .CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)
    }
    .unwrap();
    let list: ID3D12GraphicsCommandList = unsafe {
        host.device()
            .CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)
    }
    .unwrap();
    (allocator, list)
}

/// Closes `list`, runs it on `host` and waits.
fn run(host: &Host, list: &ID3D12GraphicsCommandList) {
    unsafe { list.Close() }.unwrap();
    host.run_now(&[Some(list.cast().unwrap())]).unwrap();
}

/// A base texture of `size` holding [`base_pixel`]s, in the pixel shader
/// resource state.
fn base(host: &Host, size: (u32, u32)) -> ID3D12Resource {
    let made = texture(host, size, D3D12_RESOURCE_STATE_COPY_DEST, false);
    let (layout, total) = footprint(host, &made);
    let upload = buffer(
        host,
        total,
        D3D12_HEAP_TYPE_UPLOAD,
        D3D12_RESOURCE_STATE_GENERIC_READ,
    );
    let mut mapped: *mut c_void = std::ptr::null_mut();
    unsafe { upload.Map(0, None, Some(&raw mut mapped)) }.unwrap();
    let pitch = layout.Footprint.RowPitch as usize;
    for row in 0..size.1 {
        for column in 0..size.0 {
            let at = row as usize * pitch + column as usize * 4;
            let pixel = base_pixel(column, row);
            let place = unsafe { mapped.cast::<u8>().add(at) };
            unsafe { std::ptr::copy_nonoverlapping(pixel.as_ptr(), place, 4) };
        }
    }
    unsafe { upload.Unmap(0, None) };
    let (_allocator, list) = open_list(host);
    let (destination, source) = (subresource(&made), laid_out(&upload, layout));
    let readable = draw::transition(
        &made,
        D3D12_RESOURCE_STATE_COPY_DEST,
        D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,
    );
    unsafe { list.CopyTextureRegion(&raw const destination, 0, 0, 0, &raw const source, None) };
    unsafe { list.ResourceBarrier(&[readable]) };
    run(host, &list);
    release(destination);
    release(source);
    made
}

/// The pixels of `target`, in the present state, row by row.
fn pixels(host: &Host, target: &ID3D12Resource) -> Vec<Vec<[u8; 4]>> {
    let description = unsafe { target.GetDesc() };
    let (layout, total) = footprint(host, target);
    let readback = buffer(
        host,
        total,
        D3D12_HEAP_TYPE_READBACK,
        D3D12_RESOURCE_STATE_COPY_DEST,
    );
    let (_allocator, list) = open_list(host);
    let (destination, source) = (laid_out(&readback, layout), subresource(target));
    let readable = draw::transition(
        target,
        D3D12_RESOURCE_STATE_PRESENT,
        D3D12_RESOURCE_STATE_COPY_SOURCE,
    );
    unsafe { list.ResourceBarrier(&[readable]) };
    unsafe { list.CopyTextureRegion(&raw const destination, 0, 0, 0, &raw const source, None) };
    run(host, &list);
    release(destination);
    release(source);
    let mut mapped: *mut c_void = std::ptr::null_mut();
    unsafe { readback.Map(0, None, Some(&raw mut mapped)) }.unwrap();
    let pitch = layout.Footprint.RowPitch as usize;
    let rows = (0..description.Height as usize)
        .map(|row| {
            (0..usize::try_from(description.Width).unwrap())
                .map(|column| {
                    let mut pixel = [0_u8; 4];
                    let at = row * pitch + column * 4;
                    let place = unsafe { mapped.cast::<u8>().add(at) };
                    unsafe { std::ptr::copy_nonoverlapping(place, pixel.as_mut_ptr(), 4) };
                    pixel
                })
                .collect()
        })
        .collect();
    unsafe { readback.Unmap(0, None) };
    rows
}

/// A base of `picture` shown on a back buffer of `screen` as its plan
/// says, recorded and run on `host`: the path taken and the buffer's
/// pixels.
fn shown_on(host: &Host, picture: (u32, u32), screen: (u32, u32)) -> (Path, Vec<Vec<[u8; 4]>>) {
    let base = base(host, picture);
    let target = texture(host, screen, D3D12_RESOURCE_STATE_PRESENT, true);
    let views = D3D12_DESCRIPTOR_HEAP_DESC {
        Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
        NumDescriptors: 1,
        ..Default::default()
    };
    let heap: ID3D12DescriptorHeap =
        unsafe { host.device().CreateDescriptorHeap(&raw const views) }.unwrap();
    let view = unsafe { heap.GetCPUDescriptorHandleForHeapStart() };
    unsafe { host.device().CreateRenderTargetView(&target, None, view) };
    let planned = plan(&Given {
        picture,
        format: 28,
        base_view: Some(28),
        overlay: Overlay::Absent,
        composer: Composer::Missing,
        chain: Some((screen.0, screen.1, 28)),
        client: Some(screen),
    })
    .unwrap();
    let shown = Shown {
        resource: base,
        state: D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,
        size: picture,
    };
    let into = Target {
        resource: &target,
        view,
    };
    let (_allocator, list) = open_list(host);
    assert!(draw::record(&list, &planned, &shown, into));
    draw::finish(&list, into);
    run(host, &list);
    (planned.path, pixels(host, &target))
}

/// Spec 04 3.11.3 steps 13 and 14 on WARP and the card: a picture the
/// screen's size is copied whole; a smaller one, with no composer, is
/// copied at its own size to its place's corner, the rest of the screen
/// opaque black.
#[test]
fn draws_pictures_into_the_back_buffer() {
    let _turn = CARD.lock().unwrap_or_else(PoisonError::into_inner);
    let mut adapters = vec![warp()];
    if let Some(card) = crate::adapter::chosen() {
        adapters.push(card.adapter);
    }
    for adapter in adapters {
        let host = Host::on(Some(&adapter)).unwrap();
        let (path, whole) = shown_on(&host, (6, 4), (6, 4));
        assert_eq!(path, Path::Whole);
        for (row, pixels) in (0_u32..).zip(&whole) {
            for (column, pixel) in (0_u32..).zip(pixels) {
                assert_eq!(*pixel, base_pixel(column, row), "whole at {column}, {row}");
            }
        }
        let (path, boxed) = shown_on(&host, (4, 2), (8, 8));
        assert_eq!(path, Path::AtOwnSize);
        for (row, pixels) in (0_u32..).zip(&boxed) {
            for (column, pixel) in (0_u32..).zip(pixels) {
                let inside = column < 4 && (2..4).contains(&row);
                let expected = if inside {
                    base_pixel(column, row - 2)
                } else {
                    BLACK_READ
                };
                assert_eq!(*pixel, expected, "boxed at {column}, {row}");
            }
        }
    }
}
