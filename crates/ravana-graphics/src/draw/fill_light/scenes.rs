//! The fill light's passes on the card over pictures of a floor, the tiles
//! and the grid made from nothing so that the estimate is dark: with the
//! game's light held everywhere the floor's diffuse light is held down to
//! the estimate under the open sky as under a roof, no share of the sky
//! flooring it; held only under a ceiling, the floor keeps the game's
//! light wherever no ceiling over it is seen.

use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::sync::PoisonError;

use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMMAND_LIST_TYPE_DIRECT, D3D12_CPU_DESCRIPTOR_HANDLE,
    D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING, D3D12_DESCRIPTOR_HEAP_DESC,
    D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE, D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
    D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE, D3D12_HEAP_TYPE_DEFAULT,
    D3D12_HEAP_TYPE_READBACK, D3D12_HEAP_TYPE_UPLOAD, D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
    D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_BUFFER, D3D12_RESOURCE_DIMENSION_TEXTURE2D,
    D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_FLAG_NONE,
    D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COPY_SOURCE,
    D3D12_RESOURCE_STATE_GENERIC_READ, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
    D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATES, D3D12_SHADER_RESOURCE_VIEW_DESC,
    D3D12_SHADER_RESOURCE_VIEW_DESC_0, D3D12_SRV_DIMENSION_TEXTURE2D, D3D12_TEX2D_SRV,
    D3D12_TEX2D_UAV, D3D12_TEXTURE_COPY_LOCATION, D3D12_TEXTURE_COPY_LOCATION_0,
    D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT, D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
    D3D12_TEXTURE_LAYOUT_ROW_MAJOR, D3D12_UAV_DIMENSION_TEXTURE2D,
    D3D12_UNORDERED_ACCESS_VIEW_DESC, D3D12_UNORDERED_ACCESS_VIEW_DESC_0, ID3D12CommandAllocator,
    ID3D12DescriptorHeap, ID3D12GraphicsCommandList, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_R32_FLOAT, DXGI_FORMAT_R32_UINT, DXGI_SAMPLE_DESC,
};
use windows::core::Interface;

use super::passes::{GAME_LENS, Passes, constants, record, steps};
use super::{Amount, Gloss, OPAQUE_LAYER, Program, Reflected, Settings, Targets, filled_by};
use crate::host::Host;
use crate::output::draw::transition;

/// The picture's depth, in texels across and down.
const PICTURE: [u32; 2] = [96, 64];

/// How far below the eye the floor lies, in metres.
const BELOW: f32 = 1.6;

/// How far above the eye the roof lies, in metres.
const ABOVE: f32 = 2.4;

/// What stands above the floor in a picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Above {
    /// The sky.
    Sky,
    /// A roof over the floor.
    Roof,
}

/// The depth the picture of a floor with `above` over it stores at
/// `column`, `row`: reversed about the game's near plane, the sky's 0.
fn stored(above: Above, column: u32, row: u32) -> f32 {
    #[expect(
        clippy::cast_precision_loss,
        reason = "a test picture's texels are few"
    )]
    let across = [
        (column as f32 + 0.5) / PICTURE[0] as f32 * 2.0 - 1.0,
        (row as f32 + 0.5) / PICTURE[1] as f32 * 2.0 - 1.0,
    ];
    let down = across[1] * GAME_LENS.half_height;
    let away = if down > 0.0 {
        BELOW / down
    } else {
        match above {
            Above::Sky => return 0.0,
            Above::Roof => ABOVE / -down,
        }
    };
    GAME_LENS.near / away.min(1_000.0)
}

/// A committed resource of `description` in `heap`, in `state`.
pub(super) fn committed(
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

/// A buffer of `bytes` in `heap`, in `state`.
pub(super) fn buffer(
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

/// A 2D texture's description of `format`, `size`, `writable` or not.
pub(super) fn described(
    format: DXGI_FORMAT,
    size: [u32; 2],
    writable: bool,
) -> D3D12_RESOURCE_DESC {
    D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: u64::from(size[0]),
        Height: size[1],
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Flags: if writable {
            D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS
        } else {
            D3D12_RESOURCE_FLAG_NONE
        },
        ..Default::default()
    }
}

/// The copyable footprint of `description` on `host`, and its bytes.
pub(super) fn footprint(
    host: &Host,
    description: &D3D12_RESOURCE_DESC,
) -> (D3D12_PLACED_SUBRESOURCE_FOOTPRINT, u64) {
    let mut layout = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
    let mut total = 0_u64;
    unsafe {
        host.device().GetCopyableFootprints(
            description,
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

/// The two places a copy goes between: a texture's only level and a
/// buffer laid out as `layout`.
pub(super) fn places(
    texture: &ID3D12Resource,
    buffer: &ID3D12Resource,
    layout: D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
) -> [D3D12_TEXTURE_COPY_LOCATION; 2] {
    [
        D3D12_TEXTURE_COPY_LOCATION {
            pResource: ManuallyDrop::new(Some(texture.clone())),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                SubresourceIndex: 0,
            },
        },
        D3D12_TEXTURE_COPY_LOCATION {
            pResource: ManuallyDrop::new(Some(buffer.clone())),
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                PlacedFootprint: layout,
            },
        },
    ]
}

/// Lets go of the references `places` hold.
pub(super) fn release(places: [D3D12_TEXTURE_COPY_LOCATION; 2]) {
    for mut place in places {
        unsafe { ManuallyDrop::drop(&mut place.pResource) };
    }
}

/// An open direct list of `host`, with its allocator.
pub(super) fn open_list(host: &Host) -> (ID3D12CommandAllocator, ID3D12GraphicsCommandList) {
    let kind = D3D12_COMMAND_LIST_TYPE_DIRECT;
    let allocator: ID3D12CommandAllocator =
        unsafe { host.device().CreateCommandAllocator(kind) }.unwrap();
    let list: ID3D12GraphicsCommandList =
        unsafe { host.device().CreateCommandList(0, kind, &allocator, None) }.unwrap();
    (allocator, list)
}

/// Closes `list`, runs it on `host` and waits.
pub(super) fn run(host: &Host, list: &ID3D12GraphicsCommandList) {
    unsafe { list.Close() }.unwrap();
    host.run_now(&[Some(list.cast().unwrap())]).unwrap();
}

/// A texture of `format` and `size` holding `words`, a dword a texel, row
/// by row, in `state`, made on `host` for writing where `writable`.
pub(super) fn texture(
    host: &Host,
    (format, size, writable): (DXGI_FORMAT, [u32; 2], bool),
    words: &[u32],
    state: D3D12_RESOURCE_STATES,
) -> ID3D12Resource {
    let description = described(format, size, writable);
    let made = committed(
        host,
        &description,
        D3D12_HEAP_TYPE_DEFAULT,
        D3D12_RESOURCE_STATE_COPY_DEST,
    );
    let (layout, total) = footprint(host, &description);
    let upload = buffer(
        host,
        total,
        D3D12_HEAP_TYPE_UPLOAD,
        D3D12_RESOURCE_STATE_GENERIC_READ,
    );
    let mut mapped: *mut c_void = std::ptr::null_mut();
    unsafe { upload.Map(0, None, Some(&raw mut mapped)) }.unwrap();
    let pitch = usize::try_from(layout.Footprint.RowPitch).unwrap();
    let width = usize::try_from(size[0]).unwrap();
    let texel = words.len() / width / usize::try_from(size[1]).unwrap();
    for (row, line) in words.chunks(width * texel).enumerate() {
        let place = unsafe { mapped.cast::<u8>().add(row * pitch) };
        unsafe { std::ptr::copy_nonoverlapping(line.as_ptr().cast::<u8>(), place, line.len() * 4) };
    }
    unsafe { upload.Unmap(0, None) };
    let (_allocator, list) = open_list(host);
    let [destination, source] = places(&made, &upload, layout);
    unsafe { list.CopyTextureRegion(&raw const destination, 0, 0, 0, &raw const source, None) };
    let ready = transition(&made, D3D12_RESOURCE_STATE_COPY_DEST, state);
    unsafe { list.ResourceBarrier(&[ready]) };
    run(host, &list);
    release([destination, source]);
    made
}

/// The dwords of `texture`, of `description`, `texel` dwords a texel, row
/// by row, taken back from the unordered access state on `list`, which is
/// then run on `host`.
pub(super) fn read_back(
    host: &Host,
    list: &ID3D12GraphicsCommandList,
    (texture, description): (&ID3D12Resource, &D3D12_RESOURCE_DESC),
    texel: usize,
) -> Vec<u32> {
    let (layout, total) = footprint(host, description);
    let back = buffer(
        host,
        total,
        D3D12_HEAP_TYPE_READBACK,
        D3D12_RESOURCE_STATE_COPY_DEST,
    );
    let copied = transition(
        texture,
        D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
        D3D12_RESOURCE_STATE_COPY_SOURCE,
    );
    unsafe { list.ResourceBarrier(&[copied]) };
    let [source, destination] = places(texture, &back, layout);
    unsafe { list.CopyTextureRegion(&raw const destination, 0, 0, 0, &raw const source, None) };
    run(host, list);
    release([source, destination]);
    let mut mapped: *mut c_void = std::ptr::null_mut();
    unsafe { back.Map(0, None, Some(&raw mut mapped)) }.unwrap();
    let pitch = usize::try_from(layout.Footprint.RowPitch).unwrap();
    let width = usize::try_from(description.Width).unwrap();
    let mut words = Vec::new();
    for row in 0..usize::try_from(description.Height).unwrap() {
        let start = unsafe { mapped.cast::<u8>().add(row * pitch) };
        let line = unsafe { std::slice::from_raw_parts(start, width * texel * 4) };
        words.extend(
            line.as_chunks::<4>()
                .0
                .iter()
                .map(|&bytes| u32::from_le_bytes(bytes)),
        );
    }
    unsafe { back.Unmap(0, None) };
    words
}

/// The image's unordered view and the depth's shader view in a heap of
/// their own on `host`, the image's first; the heap and both views'
/// addresses on the card.
fn views(
    host: &Host,
    (image, format): (&ID3D12Resource, DXGI_FORMAT),
    depth: &ID3D12Resource,
) -> (ID3D12DescriptorHeap, [u64; 2]) {
    let description = D3D12_DESCRIPTOR_HEAP_DESC {
        Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
        NumDescriptors: 2,
        Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
        NodeMask: 0,
    };
    let heap: ID3D12DescriptorHeap =
        unsafe { host.device().CreateDescriptorHeap(&raw const description) }.unwrap();
    let step = unsafe {
        host.device()
            .GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV)
    };
    let step = usize::try_from(step).unwrap();
    let start = unsafe { heap.GetCPUDescriptorHandleForHeapStart() };
    let unordered = D3D12_UNORDERED_ACCESS_VIEW_DESC {
        Format: format,
        ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
        Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
            Texture2D: D3D12_TEX2D_UAV {
                MipSlice: 0,
                PlaneSlice: 0,
            },
        },
    };
    let read = D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: DXGI_FORMAT_R32_FLOAT,
        ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
            Texture2D: D3D12_TEX2D_SRV {
                MostDetailedMip: 0,
                MipLevels: 1,
                PlaneSlice: 0,
                ResourceMinLODClamp: 0.0,
            },
        },
    };
    let second = D3D12_CPU_DESCRIPTOR_HANDLE {
        ptr: start.ptr + step,
    };
    unsafe {
        host.device()
            .CreateUnorderedAccessView(image, None, Some(&raw const unordered), start);
    }
    unsafe {
        host.device()
            .CreateShaderResourceView(depth, Some(&raw const read), second);
    }
    let card = unsafe { heap.GetGPUDescriptorHandleForHeapStart() }.ptr;
    (heap, [card, card + u64::try_from(step).unwrap()])
}

/// Runs the fill light's passes after `program` on `host` over `image`, of
/// `format` and `size`, its words `texel` dwords a texel, with the
/// picture of a floor with `above` over it as their depth, giving `share`
/// and an `even` level, the game's light held only under a ceiling as
/// `open` says: the image's words after them.
fn after_passes(
    host: &Host,
    program: Program,
    (format, size, texel): (DXGI_FORMAT, [u32; 2], usize),
    (words, above): (&[u32], Above),
    (share, even, open): (f32, f32, bool),
) -> Vec<u32> {
    let passes = Passes::new(host).unwrap();
    let ground: Vec<u32> = (0..PICTURE[1])
        .flat_map(|row| (0..PICTURE[0]).map(move |column| stored(above, column, row).to_bits()))
        .collect();
    let depth = texture(
        host,
        (DXGI_FORMAT_R32_FLOAT, PICTURE, false),
        &ground,
        D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
    );
    let image = texture(
        host,
        (format, size, true),
        words,
        D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
    );
    let (heap, [unordered, read]) = views(host, (&image, format), &depth);
    let targets = Targets {
        image: unordered,
        depth: read,
        size,
        layers: 1,
        depth_size: PICTURE,
        origin: None,
        camera: None,
        kept: None,
    };
    let settings = Settings {
        amount: Amount::Estimate(share),
        reflected: Some(Reflected { share, sky: even }),
        haze: 0.0,
        particles: 0.0,
        creases: [1.0, 0.6],
        floor: 0.0,
        own_only: false,
        alpha_too: true,
        gloss: Gloss::UNSET,
        sky_seen: true,
        game_cones: true,
        sky_far: true,
        sky_steady: true,
        cover: true,
        hold_settle: true,
        gather: true,
        smooth: true,
        thin: true,
        open,
        split: true,
        roofs: true,
        open_soft: true,
    };
    let (_allocator, list) = open_list(host);
    unsafe { list.SetDescriptorHeaps(&[Some(heap.clone())]) };
    let given = constants(
        (share, even),
        &targets,
        &settings,
        (GAME_LENS, OPAQUE_LAYER),
    );
    let fill = filled_by(&settings, OPAQUE_LAYER);
    record(
        &list,
        &passes,
        &targets,
        &given,
        &steps(program, &targets, (false, fill)),
    );
    let description = described(format, size, true);
    read_back(host, &list, (&image, &description), texel)
}

/// The light a texel of the diffuse image holds, R9G9B9E5 as a dword: its
/// green, as grey light here.
fn grey_of(packed: u32) -> f32 {
    let mantissa = (packed >> 9) & 511;
    #[expect(clippy::cast_precision_loss, reason = "a mantissa of nine bits")]
    let mantissa = mantissa as f32;
    mantissa * 2.0_f32.powi(i32::try_from(packed >> 27).unwrap() - 24)
}

/// Grey light of `level`, a power of two from a quarter to two, as the
/// diffuse image holds it.
fn grey(level: f32) -> u32 {
    let exponent = level.log2().floor() + 16.0;
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a small exponent"
    )]
    let exponent = exponent as u32;
    let mantissa = 256_u32;
    mantissa | (mantissa << 9) | (mantissa << 18) | (exponent << 27)
}

/// The first row of the floor within 6 metres of the eye in the picture,
/// the roof over it 4 metres up lying above the picture's top.
const NEAR_ROW: u32 = 57;

/// The floor's texels of an image `size` across and down, rows below the
/// picture's lower quarter, where the floor lies near the eye, short of the
/// last two, whose depth has no row below to give their normal.
fn floor_texels(size: [u32; 2]) -> impl Iterator<Item = usize> {
    let [width, height] = size.map(|side| usize::try_from(side).unwrap());
    (height * 3 / 4 + 1..height - 2)
        .flat_map(move |row| (width / 4..width * 3 / 4).map(move |column| row * width + column))
}

/// On the card, with the estimate dark and the game's light held under it
/// everywhere (`RAVANA_AMBIENT_OPEN=0`), the floor's diffuse light under
/// the open sky is held down to the estimate as under a roof: the share of
/// the sky its ways reach floors none of it, so open ground keeps no more
/// of the game's own light than the ceiling over the estimate lets stand.
/// Held only under a ceiling, the floor keeps the game's 0.5 under the open
/// sky, and under a roof 2.4 metres up on its rows within 6 metres of the
/// eye, over which the picture shows none of the roof, as nothing there
/// tells a ceiling.
#[test]
fn open_ground_keeps_the_games_light_where_no_ceiling_is_seen() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let left: Vec<u32> = (0..PICTURE[0] * PICTURE[1]).map(|_| grey(0.5)).collect();
    let image = (DXGI_FORMAT_R32_UINT, PICTURE, 1);
    for open in [false, true] {
        let under_sky = after_passes(
            host,
            Program::Diffuse,
            image,
            (&left, Above::Sky),
            (0.8, 0.0, open),
        );
        let roofed = after_passes(
            host,
            Program::Diffuse,
            image,
            (&left, Above::Roof),
            (0.8, 0.0, open),
        );
        let near_rows = usize::try_from(PICTURE[0] * NEAR_ROW).unwrap();
        for at in floor_texels(PICTURE) {
            let (under_sky, roofed) = (grey_of(under_sky[at]), grey_of(roofed[at]));
            if open {
                assert!(under_sky > 0.45, "open sky at {at}: {under_sky}");
                assert!(
                    at < near_rows || roofed > 0.45,
                    "roof unseen at {at}: {roofed}"
                );
            } else {
                assert!(under_sky < 0.05, "open sky at {at}: {under_sky}");
                assert!(roofed < 0.05, "roofed at {at}: {roofed}");
            }
        }
    }
}
