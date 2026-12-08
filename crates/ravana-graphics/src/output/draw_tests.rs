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
    D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX, D3D12_TEXTURE_LAYOUT_ROW_MAJOR, D3D12_VIEWPORT,
    ID3D12CommandAllocator, ID3D12DescriptorHeap, ID3D12GraphicsCommandList, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter1, IDXGIFactory4,
};
use windows::core::Interface;

use super::capture::Copy;
use super::composer::Composer;
use super::draw::{self, Shown, Target};
use super::fit::{Place, within};
use super::places::Checked;
use super::plan::{self, Given, Overlay, Path, plan};
use crate::host::Host;
use crate::queue::present::Rects;

/// One drawing test at a time on a card.
pub(super) static CARD: Mutex<()> = Mutex::new(());

/// Opaque black, as read back.
const BLACK_READ: [u8; 4] = [0, 0, 0, 255];

/// The bytes of a pixel of the base: its column and row, and two marks,
/// so every pixel differs and none is black.
fn base_pixel(column: u32, row: u32) -> [u8; 4] {
    let mark = |value: u32| u8::try_from(value).unwrap();
    [mark(column * 16 + 1), mark(row * 16 + 2), 0x5A, 0xC3]
}

/// Windows' software adapter.
pub(super) fn warp() -> IDXGIAdapter1 {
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
pub(super) fn texture(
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
pub(super) fn open_list(host: &Host) -> (ID3D12CommandAllocator, ID3D12GraphicsCommandList) {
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
pub(super) fn run(host: &Host, list: &ID3D12GraphicsCommandList) {
    unsafe { list.Close() }.unwrap();
    host.run_now(&[Some(list.cast().unwrap())]).unwrap();
}

/// A base texture of `size` holding [`base_pixel`]s, in the pixel shader
/// resource state.
fn base(host: &Host, size: (u32, u32)) -> ID3D12Resource {
    filled(host, size, base_pixel)
}

/// A texture of `size` whose pixel at each column and row `pixel` gives,
/// in the pixel shader resource state.
fn filled(host: &Host, size: (u32, u32), pixel: fn(u32, u32) -> [u8; 4]) -> ID3D12Resource {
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
            let value = pixel(column, row);
            let place = unsafe { mapped.cast::<u8>().add(at) };
            unsafe { std::ptr::copy_nonoverlapping(value.as_ptr(), place, 4) };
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
pub(super) fn pixels(host: &Host, target: &ID3D12Resource) -> Vec<Vec<[u8; 4]>> {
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
        composer: plan::Composer::Missing,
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

/// The scene plane's colour in the composer test.
fn scene_pixel(_column: u32, _row: u32) -> [u8; 4] {
    [102, 102, 102, 255]
}

/// The interface plane's colour in the composer test: dark red at about
/// half cover, premultiplied.
fn interface_pixel(_column: u32, _row: u32) -> [u8; 4] {
    [64, 0, 0, 128]
}

/// A render target of `size` in the present state with a view, on `host`.
fn render_target(host: &Host, size: (u32, u32)) -> (ID3D12Resource, ID3D12DescriptorHeap) {
    let target = texture(host, size, D3D12_RESOURCE_STATE_PRESENT, true);
    let views = D3D12_DESCRIPTOR_HEAP_DESC {
        Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
        NumDescriptors: 1,
        ..Default::default()
    };
    let heap: ID3D12DescriptorHeap =
        unsafe { host.device().CreateDescriptorHeap(&raw const views) }.unwrap();
    let view = unsafe { heap.GetCPUDescriptorHandleForHeapStart() };
    unsafe { host.device().CreateRenderTargetView(&target, None, view) };
    (target, heap)
}

/// Whether two read-back pixels agree within one step a channel.
fn near(got: [u8; 4], wanted: [u8; 4]) -> bool {
    got.iter()
        .zip(wanted)
        .all(|(&got, wanted)| got.abs_diff(wanted) <= 1)
}

/// Spec 04 3.11.4 and 3.11.3 steps 12 and 13.3 on WARP and the card: a
/// picture of one colour drawn scaled by the composer fills its place with
/// that colour, opaque, the rest of the screen black; two planes drawn
/// together into the same place, the interface larger than the scene as
/// the title presents them, give the interface's premultiplied colour
/// over the scene's there.
#[test]
fn composes_and_scales_pictures() {
    let _turn = CARD.lock().unwrap_or_else(PoisonError::into_inner);
    let mut adapters = vec![warp()];
    if let Some(card) = crate::adapter::chosen() {
        adapters.push(card.adapter);
    }
    for adapter in adapters {
        let host = Host::on(Some(&adapter)).unwrap();
        let mut composer = Composer::new(host.device(), 28).unwrap();
        let scene = filled(&host, (4, 2), scene_pixel);
        let (target, heap) = render_target(&host, (8, 8));
        let view = unsafe { heap.GetCPUDescriptorHandleForHeapStart() };
        let given = Given {
            picture: (4, 2),
            format: 28,
            base_view: Some(28),
            overlay: Overlay::Absent,
            composer: plan::Composer::Ready,
            chain: Some((8, 8, 28)),
            client: Some((8, 8)),
        };
        let planned = plan(&given).unwrap();
        assert_eq!(planned.path, Path::Scaled);
        let shown = Shown {
            resource: scene.clone(),
            state: D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,
            size: (4, 2),
        };
        let into = Target {
            resource: &target,
            view,
        };
        let (_allocator, list) = open_list(&host);
        draw::record_scaled(&list, &planned, (&shown, 28), into, (&mut composer, 0));
        draw::finish(&list, into);
        run(&host, &list);
        for (row, line) in (0_u32..).zip(&pixels(&host, &target)) {
            for (column, &pixel) in (0_u32..).zip(line) {
                let wanted = if (2..6).contains(&row) {
                    scene_pixel(column, row)
                } else {
                    BLACK_READ
                };
                assert!(near(pixel, wanted), "scaled at {column}, {row}: {pixel:?}");
            }
        }
        let together = plan(&Given {
            overlay: Overlay::Drawable(28),
            ..given
        })
        .unwrap();
        assert_eq!(together.path, Path::Composed);
        let interface = Shown {
            resource: filled(&host, (6, 3), interface_pixel),
            state: D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,
            size: (6, 3),
        };
        let (both, both_heap) = render_target(&host, (8, 8));
        let into = Target {
            resource: &both,
            view: unsafe { both_heap.GetCPUDescriptorHandleForHeapStart() },
        };
        let (_allocator, list) = open_list(&host);
        let planes = [(&shown, 28), (&interface, 28)];
        draw::record_composed(
            &list,
            &together,
            planes,
            into,
            (&mut composer, 0),
            [Checked::default(); 2],
        );
        draw::finish(&list, into);
        run(&host, &list);
        for (row, line) in (0_u32..).zip(&pixels(&host, &both)) {
            for (column, &pixel) in (0_u32..).zip(line) {
                let wanted = if (2..6).contains(&row) {
                    [115, 51, 51, 255]
                } else {
                    BLACK_READ
                };
                assert!(
                    near(pixel, wanted),
                    "composed at {column}, {row}: {pixel:?}"
                );
            }
        }
    }
}

/// A plane of a test: its width and height, and its pixel at each column
/// and row.
type Filled = ((u32, u32), fn(u32, u32) -> [u8; 4]);

/// A case of the own-shape test: the scene's size, the interface, the
/// screen's size and the interface's own place wanted.
type Case = ((u32, u32), Filled, (u32, u32), Place);

/// A byte of a test pixel from a small count.
fn mark(value: u32) -> u8 {
    u8::try_from(value).unwrap()
}

/// The scene's pixel in the own-shape test: marked by its column and row,
/// opaque.
fn scenery(column: u32, row: u32) -> [u8; 4] {
    [0x20, mark(column * 5 + 3), mark(row * 11 + 5), 255]
}

/// The pixel of a scene twice as wide in the placed test: marked by its
/// column and row, opaque.
fn broad(column: u32, row: u32) -> [u8; 4] {
    [0x30, mark(column * 3 + 2), mark(row * 11 + 5), 255]
}

/// The interface's pixel in the own-shape test: opaque and marked by its
/// column and row on one square in two, clear on the rest, so both where
/// it lands and the scene through it read.
fn cell(column: u32, row: u32) -> [u8; 4] {
    if (column + row).is_multiple_of(2) {
        [mark(column * 7 + 1), mark(row * 13 + 1), 0x40, 255]
    } else {
        [0, 0, 0, 0]
    }
}

/// The interface of [`cell`]s at twice their size, each in a square of
/// four pixels.
fn doubled(column: u32, row: u32) -> [u8; 4] {
    cell(column / 2, row / 2)
}

/// A scene of `scene` filled with [`scenery`] and the interface plane
/// `interface` drawn together on `host` by `composer` into a back buffer
/// of `screen`, as a present plans it: the picture's place, the
/// interface's own and the buffer's pixels.
fn composed_on(
    (host, composer): (&Host, &mut Composer),
    scene: (u32, u32),
    interface: Filled,
    screen: (u32, u32),
) -> (Place, Place, Vec<Vec<[u8; 4]>>) {
    let together = plan(&Given {
        picture: scene,
        format: 28,
        base_view: Some(28),
        overlay: Overlay::Drawable(28),
        composer: plan::Composer::Ready,
        chain: Some((screen.0, screen.1, 28)),
        client: Some(screen),
    })
    .unwrap();
    assert_eq!(together.path, Path::Composed);
    let base = Shown {
        resource: filled(host, scene, scenery),
        state: D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,
        size: scene,
    };
    let over = Shown {
        resource: filled(host, interface.0, interface.1),
        state: D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,
        size: interface.0,
    };
    let (target, heap) = render_target(host, screen);
    let into = Target {
        resource: &target,
        view: unsafe { heap.GetCPUDescriptorHandleForHeapStart() },
    };
    let (_allocator, list) = open_list(host);
    let planes = [(&base, 28), (&over, 28)];
    draw::record_composed(
        &list,
        &together,
        planes,
        into,
        (composer, 0),
        [Checked::default(); 2],
    );
    draw::finish(&list, into);
    run(host, &list);
    let place = together.place;
    (place, within(interface.0, place), pixels(host, &target))
}

/// The pixel a composed back buffer holds at `column` and `row`, the
/// picture at `place` and the interface of [`cell`]s at `own`, drawn as
/// the console's display lays one plane over the other: black around the
/// picture, the interface's opaque pixels and the scene through its clear
/// ones within its own place, the scene alone elsewhere.
fn laid_at(place: Place, own: Place, (column, row): (u32, u32)) -> [u8; 4] {
    let inside = |at: Place| {
        (at.left..at.left + at.width).contains(&column)
            && (at.top..at.top + at.height).contains(&row)
    };
    if !inside(place) {
        return BLACK_READ;
    }
    let below = scenery(column - place.left, row - place.top);
    if !inside(own) {
        return below;
    }
    let over = cell(column - own.left, row - own.top);
    if over[3] == 255 { over } else { below }
}

/// On WARP and the card, an interface plane of another shape than the
/// scene's is drawn at its own, centred over the scene and never
/// stretched, pixel for pixel: a 16:9 interface over a 21:9 scene, itself
/// shown between bars on a taller screen, with the scene alone at its
/// sides, and over a 16:10 scene with the scene alone above and below it;
/// a 16:9 interface of twice the size over a 16:9 scene is drawn over all
/// of it, as before.
#[test]
fn draws_the_interface_at_its_own_shape() {
    let _turn = CARD.lock().unwrap_or_else(PoisonError::into_inner);
    let mut adapters = vec![warp()];
    if let Some(card) = crate::adapter::chosen() {
        adapters.push(card.adapter);
    }
    let at = |left, top, width, height| Place {
        left,
        top,
        width,
        height,
    };
    let cases: [Case; 3] = [
        ((42, 18), ((32, 18), cell), (42, 22), at(5, 2, 32, 18)),
        ((32, 20), ((32, 18), cell), (32, 20), at(0, 1, 32, 18)),
        ((32, 18), ((64, 36), doubled), (32, 18), at(0, 0, 32, 18)),
    ];
    for adapter in adapters {
        let host = Host::on(Some(&adapter)).unwrap();
        let mut composer = Composer::new(host.device(), 28).unwrap();
        for (scene, interface, screen, wanted) in cases {
            let (place, own, shown) = composed_on((&host, &mut composer), scene, interface, screen);
            assert_eq!(own, wanted, "{scene:?} under {:?}", interface.0);
            let size = (usize::try_from(screen.0), usize::try_from(screen.1));
            assert_eq!((Ok(shown[0].len()), Ok(shown.len())), size);
            for (row, line) in (0_u32..).zip(&shown) {
                for (column, &pixel) in (0_u32..).zip(line) {
                    assert_eq!(
                        pixel,
                        laid_at(place, own, (column, row)),
                        "{scene:?} under {:?} at {column}, {row}",
                        interface.0
                    );
                }
            }
        }
    }
}

/// On WARP and the card, planes the title gives a source rectangle and a
/// destination are each drawn from their part into their place, pixel for
/// pixel: the middle half of a scene twice the screen's width over the
/// whole picture, and an interface of half the screen's width into the
/// middle half of it, its opaque squares over the scene and the scene
/// through the rest, the scene alone at its sides.
#[test]
fn draws_each_plane_from_its_part_into_its_place() {
    let _turn = CARD.lock().unwrap_or_else(PoisonError::into_inner);
    let mut adapters = vec![warp()];
    if let Some(card) = crate::adapter::chosen() {
        adapters.push(card.adapter);
    }
    let screen = (32, 18);
    let rects = |source: Option<[i32; 4]>, destination: Option<[f32; 4]>| Rects {
        source,
        destination: destination.map(|shares| shares.map(f32::to_bits)),
    };
    let checked = [
        Checked::of(rects(Some([16, 0, 48, 18]), None), (64, 18)),
        Checked::of(rects(None, Some([0.25, 0.0, 0.75, 1.0])), (16, 18)),
    ];
    for adapter in adapters {
        let host = Host::on(Some(&adapter)).unwrap();
        let mut composer = Composer::new(host.device(), 28).unwrap();
        let together = plan(&Given {
            picture: screen,
            format: 28,
            base_view: Some(28),
            overlay: Overlay::Drawable(28),
            composer: plan::Composer::Ready,
            chain: Some((screen.0, screen.1, 28)),
            client: Some(screen),
        })
        .unwrap();
        let base = Shown {
            resource: filled(&host, (64, 18), broad),
            state: D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,
            size: (64, 18),
        };
        let over = Shown {
            resource: filled(&host, (16, 18), cell),
            state: D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,
            size: (16, 18),
        };
        let (target, heap) = render_target(&host, screen);
        let into = Target {
            resource: &target,
            view: unsafe { heap.GetCPUDescriptorHandleForHeapStart() },
        };
        let (_allocator, list) = open_list(&host);
        let planes = [(&base, 28), (&over, 28)];
        draw::record_composed(&list, &together, planes, into, (&mut composer, 0), checked);
        draw::finish(&list, into);
        run(&host, &list);
        for (row, line) in (0_u32..).zip(&pixels(&host, &target)) {
            for (column, &pixel) in (0_u32..).zip(line) {
                let below = broad(column + 16, row);
                let wanted = if (8..24).contains(&column) {
                    let laid = cell(column - 8, row);
                    if laid[3] == 255 { laid } else { below }
                } else {
                    below
                };
                assert_eq!(pixel, wanted, "at {column}, {row}");
            }
        }
    }
}

/// On WARP and the card, a stage of another shape than its target is
/// drawn at the place the interface composite's fit gives it, pixel for
/// pixel: a 16:9 stage of 32 by 18 over the whole of a 42 by 18 target
/// lands in the 32 columns from the fifth, whole and unstretched, the
/// target black around it.
#[test]
fn draws_a_stage_of_another_shape_centred() {
    let _turn = CARD.lock().unwrap_or_else(PoisonError::into_inner);
    let mut adapters = vec![warp()];
    if let Some(card) = crate::adapter::chosen() {
        adapters.push(card.adapter);
    }
    let (stage, screen) = ((32, 18), (42, 18));
    let whole = D3D12_VIEWPORT {
        TopLeftX: 0.0,
        TopLeftY: 0.0,
        Width: 42.0,
        Height: 18.0,
        MinDepth: 0.0,
        MaxDepth: 1.0,
    };
    let place = crate::draw::canvas::stage_place(stage, screen, Some(whole)).unwrap();
    assert_eq!(
        place,
        Place {
            left: 5,
            top: 0,
            width: 32,
            height: 18
        }
    );
    for adapter in adapters {
        let host = Host::on(Some(&adapter)).unwrap();
        let mut composer = Composer::new(host.device(), 28).unwrap();
        let fitted = plan(&Given {
            picture: stage,
            format: 28,
            base_view: Some(28),
            overlay: Overlay::Absent,
            composer: plan::Composer::Ready,
            chain: Some((screen.0, screen.1, 28)),
            client: Some(screen),
        })
        .unwrap();
        assert_eq!(fitted.place, place);
        let shown = Shown {
            resource: filled(&host, stage, scenery),
            state: D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,
            size: stage,
        };
        let (target, heap) = render_target(&host, screen);
        let into = Target {
            resource: &target,
            view: unsafe { heap.GetCPUDescriptorHandleForHeapStart() },
        };
        let (_allocator, list) = open_list(&host);
        draw::record_scaled(&list, &fitted, (&shown, 28), into, (&mut composer, 0));
        draw::finish(&list, into);
        run(&host, &list);
        for (row, line) in (0_u32..).zip(&pixels(&host, &target)) {
            for (column, &pixel) in (0_u32..).zip(line) {
                let wanted = if (5..37).contains(&column) {
                    scenery(column - 5, row)
                } else {
                    BLACK_READ
                };
                assert_eq!(pixel, wanted, "at {column}, {row}");
            }
        }
    }
}

/// PLAN 3.3 on WARP and the card: a picture copied back by a list reads
/// as its pixels, row by row, numbered as the frame it shows.
#[test]
fn keeps_pictures_copied_back() {
    let _turn = CARD.lock().unwrap_or_else(PoisonError::into_inner);
    let mut adapters = vec![warp()];
    if let Some(card) = crate::adapter::chosen() {
        adapters.push(card.adapter);
    }
    for adapter in adapters {
        let host = Host::on(Some(&adapter)).unwrap();
        let picture = base(&host, (3, 2));
        let (_allocator, list) = open_list(&host);
        let shown = (&picture, D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE);
        let copy = Copy::record(host.device(), &list, shown, 28, false).unwrap();
        run(&host, &list);
        let frame = copy.read(7).unwrap();
        assert_eq!(
            (frame.number, frame.screen, frame.width, frame.height),
            (7, false, 3, 2)
        );
        assert_eq!((frame.format, frame.row_bytes), (28, 12));
        let wanted: Vec<u8> = (0..2)
            .flat_map(|row| (0..3).flat_map(move |column| base_pixel(column, row)))
            .collect();
        assert_eq!(frame.pixels, wanted);
    }
}

/// On WARP and the card, the frame without the interface of a picture
/// drawn scaled is drawn the same way into a frame the size of the
/// picture's place: the picture's one colour over the whole of it, opaque,
/// and the frame left read by pixel shaders.
#[test]
fn scales_the_frame_without_the_interface_into_its_place() {
    use super::scene::{SCENE_REST, Scene};
    let _turn = CARD.lock().unwrap_or_else(PoisonError::into_inner);
    let mut adapters = vec![warp()];
    if let Some(card) = crate::adapter::chosen() {
        adapters.push(card.adapter);
    }
    for adapter in adapters {
        let host = Host::on(Some(&adapter)).unwrap();
        let mut composer = Composer::new(host.device(), 28).unwrap();
        let source = filled(&host, (6, 3), scene_pixel);
        let scene = Scene::made(host.device(), (8, 4), 28).unwrap();
        let (_allocator, list) = open_list(&host);
        let read = (&source, D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE, 28);
        assert!(scene.record(&list, read, (&mut composer, 4)));
        let presentable =
            draw::transition(&scene.texture, SCENE_REST, D3D12_RESOURCE_STATE_PRESENT);
        unsafe { list.ResourceBarrier(&[presentable]) };
        run(&host, &list);
        let shown = pixels(&host, &scene.texture);
        assert_eq!((shown[0].len(), shown.len()), (8, 4));
        for (row, line) in (0_u32..).zip(&shown) {
            for (column, &pixel) in (0_u32..).zip(line) {
                assert!(
                    near(pixel, scene_pixel(column, row)),
                    "at {column}, {row}: {pixel:?}"
                );
            }
        }
    }
}
