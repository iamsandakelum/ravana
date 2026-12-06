//! What the handoff's places hold and how the overlay's thread fills them:
//! the output a drawing is for, an upload buffer the panels' texels are
//! written into, a texture on the card for each panel, the drawing's
//! number and the number the textures hold, how far the card must be
//! before the place is filled again, a layer for frame generation offered
//! to the presenter, the program covered panels are laid over the picture
//! with, and what the presenter gave back to let go. An opaque panel's
//! texture is of the back buffer's format and is copied; a covered panel's
//! holds its colour premultiplied by its cover, with a view the program
//! reads it through. Every card object is made here, on the overlay's
//! thread, never by the presenter; a place is filled again, and what it
//! held let go, only once the card is past the last list that read it.

use std::sync::Arc;

use windows::Win32::Graphics::Direct3D12::{
    D3D12_CPU_DESCRIPTOR_HANDLE, D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
    D3D12_DESCRIPTOR_HEAP_DESC, D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
    D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, D3D12_DESCRIPTOR_HEAP_TYPE_RTV, D3D12_HEAP_FLAG_NONE,
    D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_DEFAULT, D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
    D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_TEXTURE2D,
    D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_FLAGS,
    D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
    D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE, D3D12_RESOURCE_STATES,
    D3D12_SHADER_RESOURCE_VIEW_DESC, D3D12_SHADER_RESOURCE_VIEW_DESC_0,
    D3D12_SRV_DIMENSION_TEXTURE2D, D3D12_SUBRESOURCE_FOOTPRINT, D3D12_TEX2D_SRV,
    D3D12_TEXTURE_DATA_PITCH_ALIGNMENT, D3D12_TEXTURE_DATA_PLACEMENT_ALIGNMENT,
    D3D12_TEXTURE_LAYOUT_UNKNOWN, ID3D12DescriptorHeap, ID3D12Device, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_SAMPLE_DESC};

use super::blend::Blender;
use super::paint::Picture;
use super::texels::{self, Texel};
use crate::host::Host;
use crate::memory::factory::{self, Buffer, Kind};

/// The most panels a drawing holds.
pub(super) const MOST_SHEETS: usize = 4;

/// The DXGI format of a covered panel's texture, `R8G8B8A8_UNORM`: red,
/// green and blue premultiplied by the cover, then the cover.
pub(super) const COVER_FORMAT: u32 = 28;

/// The bytes of a covered panel's texel.
const COVER_TEXEL: u32 = 4;

/// What a panel's texture is rounded up to, so a panel growing a little
/// keeps its texture.
const ROOM_STEP: u32 = 64;

/// The state a layer rests in between presents: read by shaders, as frame
/// generation reads it.
pub(crate) const LAYER_STATE: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATES(
    D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE.0 | D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE.0,
);

/// The output a drawing is for: the back buffer's width, height and DXGI
/// format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Output {
    /// The width in pixels.
    pub width: u32,
    /// The height in pixels.
    pub height: u32,
    /// The DXGI format.
    pub format: u32,
}

impl Output {
    /// As one word: the width and height in 20 bits each, the format in
    /// the 24 above; 0 for none.
    pub(super) fn word(self) -> u64 {
        let field = |value: u32, bits: u32| u64::from(value) & ((1 << bits) - 1);
        field(self.width, 20) | (field(self.height, 20) << 20) | (field(self.format, 24) << 40)
    }

    /// The output a word gives; none for 0.
    pub(super) fn from_word(word: u64) -> Option<Self> {
        let field =
            |shift: u32, bits: u32| u32::try_from((word >> shift) & ((1 << bits) - 1)).unwrap_or(0);
        (word != 0).then(|| Self {
            width: field(0, 20),
            height: field(20, 20),
            format: field(40, 24),
        })
    }
}

/// A panel on the card: a texture of the back buffer's format holding it,
/// resting as a copy source, or for a covered panel one of
/// [`COVER_FORMAT`] resting read by pixel shaders, with its view.
#[derive(Debug)]
pub(crate) struct Sheet {
    /// Where its top left corner goes in the back buffer.
    pub at: (u32, u32),
    /// The panel's width and height.
    pub size: (u32, u32),
    /// Where its texels lie in the place's upload buffer.
    pub footprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
    /// The texture.
    pub texture: ID3D12Resource,
    /// The texture's width and height, at least the panel's.
    pub room: (u32, u32),
    /// For a covered panel, a heap shaders see holding one view of its
    /// texture.
    pub views: Option<ID3D12DescriptorHeap>,
}

/// A layer the size of the back buffer, of its format, clear but for the
/// panels, which frame generation lays over the frames it makes: a render
/// target, to be cleared, with a view of its own; it rests read by
/// shaders.
#[derive(Debug)]
pub(crate) struct Layer {
    /// The texture.
    pub texture: ID3D12Resource,
    /// The output it was made for.
    pub output: Output,
    /// The heap of its one render-target view.
    pub views: ID3D12DescriptorHeap,
    /// Whether it was ever cleared whole.
    pub cleared: bool,
    /// The number of the drawing it holds; 0 for none.
    pub holds: u64,
    /// Where that drawing's panels lie in it: left, top, right, bottom.
    pub boxes: [[u32; 4]; MOST_SHEETS],
    /// How many of those there are.
    pub boxed: usize,
}

impl Layer {
    /// Its render-target view.
    pub(crate) fn view(&self) -> D3D12_CPU_DESCRIPTOR_HANDLE {
        unsafe { self.views.GetCPUDescriptorHandleForHeapStart() }
    }
}

/// One of the handoff's three places.
#[derive(Debug, Default)]
pub(crate) struct Slot {
    /// The output its drawing is for.
    pub output: Output,
    /// The upload buffer its panels' texels lie in.
    pub upload: Option<Buffer>,
    /// Its panels on the card.
    pub sheets: Vec<Sheet>,
    /// Its drawing's number; 0 for none.
    pub number: u64,
    /// The number of the drawing its textures hold.
    pub uploaded: u64,
    /// The submit fence's value behind the last list that read it.
    pub read_until: u64,
    /// A layer offered to the presenter.
    pub layer: Option<Layer>,
    /// Layers the presenter gave back, let go once the card is past the
    /// place's lists.
    pub retired: Vec<Layer>,
    /// The program its covered panels are laid with, for its output's
    /// format.
    pub blender: Option<Arc<Blender>>,
}

/// `value` rounded up to a multiple of `step`, a power of two.
const fn up(value: u64, step: u64) -> u64 {
    (value + step - 1) & !(step - 1)
}

/// A texture of `format` and `size` in the card's own memory, in `state`,
/// with `flags`; none when the device refuses it.
fn texture(
    device: &ID3D12Device,
    format: u32,
    size: (u32, u32),
    flags: D3D12_RESOURCE_FLAGS,
    state: D3D12_RESOURCE_STATES,
) -> Option<ID3D12Resource> {
    let properties = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_DEFAULT,
        ..Default::default()
    };
    let description = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: u64::from(size.0),
        Height: size.1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT(i32::try_from(format).ok()?),
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
        Flags: flags,
        ..Default::default()
    };
    let mut made: Option<ID3D12Resource> = None;
    unsafe {
        device.CreateCommittedResource(
            &raw const properties,
            D3D12_HEAP_FLAG_NONE,
            &raw const description,
            state,
            None,
            &raw mut made,
        )
    }
    .ok()?;
    let made = made?;
    crate::removal::name(&made, || String::from("a panel of Ravana's"));
    Some(made)
}

/// A heap shaders see holding one view of `texture`, of [`COVER_FORMAT`];
/// none when the device refuses it.
fn view_heap(device: &ID3D12Device, texture: &ID3D12Resource) -> Option<ID3D12DescriptorHeap> {
    let description = D3D12_DESCRIPTOR_HEAP_DESC {
        Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
        NumDescriptors: 1,
        Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
        NodeMask: 0,
    };
    let heap: ID3D12DescriptorHeap =
        unsafe { device.CreateDescriptorHeap(&raw const description) }.ok()?;
    let view = D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: DXGI_FORMAT(i32::try_from(COVER_FORMAT).ok()?),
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
    let at = unsafe { heap.GetCPUDescriptorHandleForHeapStart() };
    unsafe { device.CreateShaderResourceView(texture, Some(&raw const view), at) };
    Some(heap)
}

/// A layer for `output` on `device`, cleared at its first use; none when
/// the device refuses it.
pub(super) fn layer(device: &ID3D12Device, output: Output) -> Option<Layer> {
    let made = texture(
        device,
        output.format,
        (output.width, output.height),
        D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
        LAYER_STATE,
    )?;
    let description = D3D12_DESCRIPTOR_HEAP_DESC {
        Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
        NumDescriptors: 1,
        ..Default::default()
    };
    let views: ID3D12DescriptorHeap =
        unsafe { device.CreateDescriptorHeap(&raw const description) }.ok()?;
    let view = unsafe { views.GetCPUDescriptorHandleForHeapStart() };
    unsafe { device.CreateRenderTargetView(&made, None, view) };
    Some(Layer {
        texture: made,
        output,
        views,
        cleared: false,
        holds: 0,
        boxes: [[0; 4]; MOST_SHEETS],
        boxed: 0,
    })
}

/// A panel's picture and where it goes in the back buffer.
#[derive(Debug, Clone, Copy)]
pub(super) struct Placed<'a> {
    /// The picture.
    pub picture: &'a Picture,
    /// Its top left corner in the back buffer.
    pub at: (u32, u32),
}

/// Whether `picture` is covered: drawn with a cover for each pixel.
fn covered(picture: &Picture) -> bool {
    !picture.alpha.is_empty()
}

/// Where `panels`' texels lie in an upload buffer for `output`, whose
/// texels are `texel`s, a covered panel's of [`COVER_FORMAT`], one after
/// another as the card wants them placed; and the bytes they take in all.
fn footprints(
    panels: &[Placed<'_>],
    output: Output,
    texel: Texel,
) -> (Vec<D3D12_PLACED_SUBRESOURCE_FOOTPRINT>, u64) {
    let mut footprints = Vec::with_capacity(panels.len());
    let mut end = 0_u64;
    for placed in panels {
        let (bytes, format) = if covered(placed.picture) {
            (COVER_TEXEL, COVER_FORMAT)
        } else {
            (texel.bytes(), output.format)
        };
        let pitch = up(
            u64::from(placed.picture.width * bytes),
            u64::from(D3D12_TEXTURE_DATA_PITCH_ALIGNMENT),
        );
        let offset = up(end, u64::from(D3D12_TEXTURE_DATA_PLACEMENT_ALIGNMENT));
        end = offset + pitch * u64::from(placed.picture.height);
        footprints.push(D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
            Offset: offset,
            Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                Format: DXGI_FORMAT(i32::try_from(format).unwrap_or(0)),
                Width: placed.picture.width,
                Height: placed.picture.height,
                Depth: 1,
                RowPitch: u32::try_from(pitch).unwrap_or(u32::MAX),
            },
        });
    }
    (footprints, end)
}

/// Fills `slot`, whose lists the card is past, on `host` with drawing
/// `number` of `panels` for `output`, covered ones to be laid with
/// `blender`: an upload buffer big enough, kept when it is, the panels'
/// texels written into it, a texture for each panel, kept when it has room
/// and the format; whether it was filled. A covered panel without a
/// program fills nothing.
pub(super) fn fill(
    slot: &mut Slot,
    host: &Host,
    output: Output,
    panels: &[Placed<'_>],
    (number, blender): (u64, Option<&Arc<Blender>>),
) -> bool {
    let Some(texel) = Texel::of(output.format) else {
        return false;
    };
    let panels = &panels[..panels.len().min(MOST_SHEETS)];
    let laid = panels.iter().any(|placed| covered(placed.picture));
    if laid && blender.is_none_or(|blender| blender.format() != output.format) {
        return false;
    }
    let (footprints, end) = footprints(panels, output, texel);
    if slot.upload.as_ref().is_none_or(|upload| upload.size < end) {
        slot.upload = factory::make_for_lists(host, Kind::Upload, end.max(1));
    }
    let Some(upload) = slot.upload.as_ref().filter(|upload| upload.cpu != 0) else {
        return false;
    };
    let Ok(length) = usize::try_from(upload.size) else {
        return false;
    };
    let mapped = std::ptr::with_exposed_provenance_mut::<u8>(upload.cpu);
    let memory = unsafe { std::slice::from_raw_parts_mut(mapped, length) };
    for (placed, footprint) in panels.iter().zip(&footprints) {
        let start = usize::try_from(footprint.Offset).unwrap_or(usize::MAX);
        let pitch = usize::try_from(footprint.Footprint.RowPitch).unwrap_or(0);
        if let Some(out) = memory.get_mut(start..) {
            if covered(placed.picture) {
                texels::encode_covered(placed.picture, out, pitch);
            } else {
                texels::encode(placed.picture, texel, out, pitch);
            }
        }
    }
    let same_format = slot.output.format == output.format;
    let mut kept: Vec<Sheet> = std::mem::take(&mut slot.sheets);
    for (index, (placed, footprint)) in panels.iter().zip(footprints).enumerate() {
        let size = (placed.picture.width, placed.picture.height);
        let cover = covered(placed.picture);
        let reuse = kept
            .get(index)
            .filter(|sheet| {
                same_format
                    && sheet.views.is_some() == cover
                    && sheet.room.0 >= size.0
                    && sheet.room.1 >= size.1
            })
            .map(|sheet| (sheet.texture.clone(), sheet.room, sheet.views.clone()));
        let made = reuse.or_else(|| {
            let room = (
                u32::try_from(up(u64::from(size.0), u64::from(ROOM_STEP))).unwrap_or(size.0),
                u32::try_from(up(u64::from(size.1), u64::from(ROOM_STEP))).unwrap_or(size.1),
            );
            let (format, state) = if cover {
                (COVER_FORMAT, D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE)
            } else {
                (output.format, D3D12_RESOURCE_STATE_COPY_SOURCE)
            };
            let texture = texture(host.device(), format, room, D3D12_RESOURCE_FLAG_NONE, state)?;
            let views = if cover {
                Some(view_heap(host.device(), &texture)?)
            } else {
                None
            };
            Some((texture, room, views))
        });
        let Some((texture, room, views)) = made else {
            kept.clear();
            slot.number = 0;
            return false;
        };
        slot.sheets.push(Sheet {
            at: placed.at,
            size,
            footprint,
            texture,
            room,
            views,
        });
    }
    kept.clear();
    slot.blender = blender.filter(|_| laid).cloned();
    slot.output = output;
    slot.number = number;
    slot.retired.reserve(MOST_SHEETS);
    true
}
