//! Zeros for the alias pool's textures the title takes into use for its
//! shaders, `RAVANA_POOL_ZEROS`. The title takes a texture of its pool
//! into use from no layout with the discard flag straight into a layout
//! its shaders read or write, and then reads texels it has not written:
//! on the console the discard leaves a compressed target's metadata
//! saying cleared, so those reads give zero. The card's discard leaves
//! the memory as it was, the last writes of the members sharing it, so a
//! copy in the pool's heaps showed them where the console shows zeros.
//! Such a copy is given zeros at that entry: a render target cleared, a
//! texture written only through unordered views given a copy of zeros.
//! The entry takes it to the layout the zeros are written in, they are
//! recorded behind the call's barriers, and one barrier takes it on to
//! the layout the title named. An entry into a layout only draws, clears,
//! copies or resolves write is left to them; a texture of several
//! samples, one neither drawn nor written through unordered views, a
//! typeless target with no typed format of its family, or one the call
//! names twice is left as it is, counted.

use std::cell::RefCell;
use std::mem::ManuallyDrop;
use std::sync::{Arc, Mutex, PoisonError};

use ravana_core::switches::{Flag, Rule};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_CPU_DESCRIPTOR_HANDLE, D3D12_DESCRIPTOR_HEAP_DESC, D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
    D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_DEFAULT,
    D3D12_PLACED_SUBRESOURCE_FOOTPRINT, D3D12_RENDER_TARGET_VIEW_DESC,
    D3D12_RENDER_TARGET_VIEW_DESC_0, D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_BUFFER,
    D3D12_RESOURCE_DIMENSION_TEXTURE1D, D3D12_RESOURCE_DIMENSION_TEXTURE3D,
    D3D12_RESOURCE_STATE_COMMON, D3D12_RTV_DIMENSION_TEXTURE1D, D3D12_RTV_DIMENSION_TEXTURE1DARRAY,
    D3D12_RTV_DIMENSION_TEXTURE2D, D3D12_RTV_DIMENSION_TEXTURE2DARRAY,
    D3D12_RTV_DIMENSION_TEXTURE3D, D3D12_SUBRESOURCE_FOOTPRINT, D3D12_TEX1D_ARRAY_RTV,
    D3D12_TEX1D_RTV, D3D12_TEX2D_ARRAY_RTV, D3D12_TEX2D_RTV, D3D12_TEX3D_RTV,
    D3D12_TEXTURE_COPY_LOCATION, D3D12_TEXTURE_COPY_LOCATION_0,
    D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT, D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
    D3D12_TEXTURE_LAYOUT_ROW_MAJOR, ID3D12DescriptorHeap, ID3D12Device, ID3D12GraphicsCommandList,
    ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC};
use windows::core::Interface;

use super::super::layouts::{self, COPY_DEST, RENDER_TARGET, UNDEFINED};
use super::super::scopes::TitleTexture;
use super::{Counted, DISCARD, tally, unordered};
use crate::resource::copies::{PcTexture, RENDER_TARGET as ALLOW_TARGET, UNORDERED};

/// Whether pool textures the title takes into use for its shaders are
/// given zeros: `RAVANA_POOL_ZEROS`, on unless 0.
static ZEROS: Flag = Flag::new("RAVANA_POOL_ZEROS", Rule::OnUnlessZero);

thread_local! {
    /// Whether a test on this thread takes `RAVANA_POOL_ZEROS` to say
    /// otherwise than the environment.
    #[cfg(test)]
    pub(crate) static TESTED: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };

    /// This thread's render target views for its clears, and how many the
    /// heap holds: a clear reads its view as it is recorded, so the views
    /// are free again once the call is.
    static VIEWS: RefCell<Option<(ID3D12DescriptorHeap, u32)>> = const { RefCell::new(None) };
}

/// Whether pool textures are given zeros, as `RAVANA_POOL_ZEROS` or a
/// test on this thread says.
fn on() -> bool {
    #[cfg(test)]
    if let Some(tested) = TESTED.with(std::cell::Cell::get) {
        return tested;
    }
    ZEROS.on()
}

/// The render targets' sync.
const SYNC_RENDER_TARGET: u32 = 0x40;

/// The copies' sync.
const SYNC_COPY: u32 = 0x200;

/// A render target's access.
const ACCESS_RENDER_TARGET: u32 = 0x8;

/// A copy's writes.
const ACCESS_COPY_DEST: u32 = 0x400;

/// The bytes of zeros copies are made from: a 3840x2160 texture of eight
/// bytes a texel takes eight copies of it.
const ZERO_BYTES: u64 = 8 << 20;

/// How a copy taken into use is given zeros.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum How {
    /// Cleared as a render target in this DXGI format.
    Clear(u32),
    /// Given a copy of zeros.
    Copy,
}

/// A copy given zeros at an entry of the title's: where, how, and the
/// layout, access and sync the title's entry leaves it in.
#[derive(Debug)]
pub(super) struct Zeroing {
    /// The copy.
    copy: Arc<PcTexture>,
    /// Its subresources the entry names.
    range: [u32; 6],
    /// How they are given zeros.
    how: How,
    /// The entry's side after, as the PC takes it: layout, access, sync.
    after: (u32, u32, u32),
}

impl Zeroing {
    /// The entry recorded in the call's barriers in place of `barrier`:
    /// taken to the layout the zeros are written in.
    pub(super) fn entry(&self, barrier: &TitleTexture) -> TitleTexture {
        let (layout, access, sync) = match self.how {
            How::Clear(_) => (RENDER_TARGET, ACCESS_RENDER_TARGET, SYNC_RENDER_TARGET),
            How::Copy => (COPY_DEST, ACCESS_COPY_DEST, SYNC_COPY),
        };
        TitleTexture {
            sync: [barrier.sync[0], sync],
            access: [barrier.access[0], access],
            layout: [barrier.layout[0], layout],
            ..*barrier
        }
    }

    /// The barrier taking the copy on from the zeros' layout to the one the
    /// title's entry named.
    fn onward(&self) -> TitleTexture {
        let (from_layout, from_access, from_sync) = match self.how {
            How::Clear(_) => (RENDER_TARGET, ACCESS_RENDER_TARGET, SYNC_RENDER_TARGET),
            How::Copy => (COPY_DEST, ACCESS_COPY_DEST, SYNC_COPY),
        };
        let (layout, access, sync) = self.after;
        TitleTexture {
            sync: [from_sync, sync],
            access: [from_access, access],
            layout: [from_layout, layout],
            resource: self.copy.texture().as_raw().addr(),
            range: self.range,
            flags: 0,
            pad: 0,
        }
    }
}

/// How the entry `entry` of a call of `entries`, taking `copy`, a copy in
/// the alias pool's heaps, into use from no layout as the PC's `barrier`,
/// gives it zeros: none where the title's own discard is not on it, where
/// it is taken into a layout only draws, clears, copies or resolves write,
/// or with `RAVANA_POOL_ZEROS=0`; one counted as left where its zeros
/// cannot be written.
pub(super) fn plan(
    entry: &TitleTexture,
    entries: &[TitleTexture],
    copy: &Arc<PcTexture>,
    barrier: &TitleTexture,
) -> Option<Zeroing> {
    let after = layouts::general(entry.layout[1]);
    if !on() || entry.flags & DISCARD == 0 || after == UNDEFINED {
        return None;
    }
    if layouts::written(after) && !unordered(after) {
        return None;
    }
    let named = entries
        .iter()
        .filter(|other| other.resource == entry.resource)
        .count();
    let how = how_of(copy).filter(|_| named == 1);
    let Some(how) = how else {
        tally(Counted::ZerosLeft, 1);
        return None;
    };
    tally(
        match how {
            How::Clear(_) => Counted::ZerosCleared,
            How::Copy => Counted::ZerosCopied,
        },
        1,
    );
    Some(Zeroing {
        copy: Arc::clone(copy),
        range: entry.range,
        how,
        after: (barrier.layout[1], barrier.access[1], barrier.sync[1]),
    })
}

/// How `copy` is given zeros: cleared where it may be a render target of a
/// format a view takes, else copied into where it is written through
/// unordered views; none for several samples or anything else.
fn how_of(copy: &PcTexture) -> Option<How> {
    let flags = copy.flags();
    let samples = unsafe { copy.texture().GetDesc() }.SampleDesc.Count;
    if samples > 1 {
        return None;
    }
    if flags & ALLOW_TARGET != 0
        && let Some(format) = view_format(copy.format())
    {
        return Some(How::Clear(format));
    }
    (flags & UNORDERED != 0).then_some(How::Copy)
}

/// The DXGI format a render target view of a texture of `format` is made
/// in: its own, or the plain member of a typeless family Ravana makes
/// castable; none for another typeless format.
const fn view_format(format: u32) -> Option<u32> {
    match format {
        27 => Some(28),
        90 => Some(87),
        92 => Some(88),
        1 | 5 | 9 | 15 | 19 | 23 | 33 | 39 | 44 | 48 | 53 | 60 | 70 | 73 | 76 | 79 | 82 | 94
        | 97 => None,
        format => Some(format),
    }
}

/// Records on `list`, behind the call's barriers, which took each copy of
/// `zeroed` to the layout its zeros are written in, those zeros, and then
/// one call of the barriers taking each on to the layout the title named.
pub(super) fn record(list: &ID3D12GraphicsCommandList, zeroed: &[Zeroing]) {
    let Some(host) = crate::host::made() else {
        return;
    };
    let device = host.device();
    for zeroing in zeroed {
        match zeroing.how {
            How::Clear(format) => clear(device, list, zeroing, format),
            How::Copy => copy_zeros(device, list, zeroing),
        }
    }
    let onward: Vec<TitleTexture> = zeroed.iter().map(Zeroing::onward).collect();
    super::record_textures(list, &onward);
}

/// The mips and slices the barrier range `range` names of a texture of
/// `mips` levels and `slices` slices: all, the one subresource an index
/// names, or a range of each, cut to the texture's.
fn named(mips: u32, slices: u32, range: [u32; 6]) -> (std::ops::Range<u32>, std::ops::Range<u32>) {
    let (mips, slices) = (mips.max(1), slices.max(1));
    if range[0] == u32::MAX {
        (0..mips, 0..slices)
    } else if range[1] == 0 {
        let (mip, slice) = (range[0] % mips, range[0] / mips % slices);
        (mip..mip + 1, slice..slice + 1)
    } else {
        let mip_end = range[0].saturating_add(range[1]).min(mips);
        let slice_end = range[2].saturating_add(range[3].max(1)).min(slices);
        (
            range[0].min(mip_end)..mip_end,
            range[2].min(slice_end)..slice_end,
        )
    }
}

/// The slices of `shape` a range names: its array slices, one for a
/// volume, whose depth a view of a level takes whole.
fn slices_of(shape: &D3D12_RESOURCE_DESC) -> u32 {
    if shape.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE3D {
        1
    } else {
        u32::from(shape.DepthOrArraySize)
    }
}

/// Clears to zero the subresources of `zeroing` on `list`, in the render
/// target layout, through views of `format` made in this thread's heap.
fn clear(device: &ID3D12Device, list: &ID3D12GraphicsCommandList, zeroing: &Zeroing, format: u32) {
    let texture = zeroing.copy.texture();
    let shape = unsafe { texture.GetDesc() };
    let (mips, slices) = named(u32::from(shape.MipLevels), slices_of(&shape), zeroing.range);
    let wanted = u32::try_from(mips.len() * slices.len()).unwrap_or(u32::MAX);
    let Some((start, step)) = views(device, wanted) else {
        return;
    };
    let mut slot = 0_usize;
    for mip in mips {
        for slice in slices.clone() {
            let Some(view) = view_of(&shape, format, mip, slice) else {
                continue;
            };
            let at = D3D12_CPU_DESCRIPTOR_HANDLE {
                ptr: start + slot * step,
            };
            slot += 1;
            unsafe { device.CreateRenderTargetView(texture, Some(&raw const view), at) };
            unsafe { list.ClearRenderTargetView(at, &[0.0; 4], None) };
        }
    }
}

/// The render target view of level `mip` and slice `slice` of a texture of
/// `shape` in `format`; none for a buffer.
fn view_of(
    shape: &D3D12_RESOURCE_DESC,
    format: u32,
    mip: u32,
    slice: u32,
) -> Option<D3D12_RENDER_TARGET_VIEW_DESC> {
    let array = shape.DepthOrArraySize > 1;
    let (dimension, anonymous) = match shape.Dimension {
        D3D12_RESOURCE_DIMENSION_BUFFER => return None,
        D3D12_RESOURCE_DIMENSION_TEXTURE3D => (
            D3D12_RTV_DIMENSION_TEXTURE3D,
            D3D12_RENDER_TARGET_VIEW_DESC_0 {
                Texture3D: D3D12_TEX3D_RTV {
                    MipSlice: mip,
                    FirstWSlice: 0,
                    WSize: u32::MAX,
                },
            },
        ),
        D3D12_RESOURCE_DIMENSION_TEXTURE1D if array => (
            D3D12_RTV_DIMENSION_TEXTURE1DARRAY,
            D3D12_RENDER_TARGET_VIEW_DESC_0 {
                Texture1DArray: D3D12_TEX1D_ARRAY_RTV {
                    MipSlice: mip,
                    FirstArraySlice: slice,
                    ArraySize: 1,
                },
            },
        ),
        D3D12_RESOURCE_DIMENSION_TEXTURE1D => (
            D3D12_RTV_DIMENSION_TEXTURE1D,
            D3D12_RENDER_TARGET_VIEW_DESC_0 {
                Texture1D: D3D12_TEX1D_RTV { MipSlice: mip },
            },
        ),
        _ if array => (
            D3D12_RTV_DIMENSION_TEXTURE2DARRAY,
            D3D12_RENDER_TARGET_VIEW_DESC_0 {
                Texture2DArray: D3D12_TEX2D_ARRAY_RTV {
                    MipSlice: mip,
                    FirstArraySlice: slice,
                    ArraySize: 1,
                    PlaneSlice: 0,
                },
            },
        ),
        _ => (
            D3D12_RTV_DIMENSION_TEXTURE2D,
            D3D12_RENDER_TARGET_VIEW_DESC_0 {
                Texture2D: D3D12_TEX2D_RTV {
                    MipSlice: mip,
                    PlaneSlice: 0,
                },
            },
        ),
    };
    Some(D3D12_RENDER_TARGET_VIEW_DESC {
        Format: DXGI_FORMAT(format.cast_signed()),
        ViewDimension: dimension,
        Anonymous: anonymous,
    })
}

/// This thread's heap of render target views, grown to hold at least
/// `wanted` on `device`: its first view and the step between views; none
/// where the device refuses one.
fn views(device: &ID3D12Device, wanted: u32) -> Option<(usize, usize)> {
    VIEWS.with(|kept| {
        let mut kept = kept.borrow_mut();
        if kept.as_ref().is_none_or(|(_, held)| *held < wanted) {
            let held = wanted.max(16);
            let description = D3D12_DESCRIPTOR_HEAP_DESC {
                Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
                NumDescriptors: held,
                ..Default::default()
            };
            let made: ID3D12DescriptorHeap =
                unsafe { device.CreateDescriptorHeap(&raw const description) }.ok()?;
            *kept = Some((made, held));
        }
        let (heap, _) = kept.as_ref()?;
        let start = unsafe { heap.GetCPUDescriptorHandleForHeapStart() }.ptr;
        let step =
            unsafe { device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_RTV) };
        Some((start, usize::try_from(step).ok()?))
    })
}

/// Each device's buffer of [`ZERO_BYTES`] zeros on the card, by the
/// device's identity.
static ZERO_BUFFERS: Mutex<Vec<(usize, ID3D12Resource)>> = Mutex::new(Vec::new());

/// The buffer of [`ZERO_BYTES`] zeros on `device`'s card, made at first
/// ask, committed, so the system hands it over zeroed, and never written;
/// none where the device refuses it.
fn zero_buffer(device: &ID3D12Device) -> Option<ID3D12Resource> {
    let key = device.as_raw().addr();
    let mut made = ZERO_BUFFERS.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((_, buffer)) = made.iter().find(|(device, _)| *device == key) {
        return Some(buffer.clone());
    }
    let properties = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_DEFAULT,
        ..Default::default()
    };
    let description = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: ZERO_BYTES,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_UNKNOWN,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    let mut buffer: Option<ID3D12Resource> = None;
    unsafe {
        device.CreateCommittedResource(
            &raw const properties,
            D3D12_HEAP_FLAG_NONE,
            &raw const description,
            D3D12_RESOURCE_STATE_COMMON,
            None,
            &raw mut buffer,
        )
    }
    .ok()?;
    let buffer = buffer?;
    crate::removal::name(&buffer, || {
        String::from("zeros for the alias pool's textures taken into use for shaders")
    });
    made.push((key, buffer.clone()));
    Some(buffer)
}

/// The boxes `[y, z, rows, slices]` in which a level of `height` rows of
/// `pitch` bytes and `depth` slices is given zeros from [`ZERO_BYTES`]:
/// whole slices, as many as the zeros hold, or rows of one slice.
fn boxes(height: u32, depth: u32, pitch: u32) -> Vec<[u32; 4]> {
    let slice = u64::from(height) * u64::from(pitch);
    let (rows, slices) = if slice <= ZERO_BYTES {
        (height, ZERO_BYTES / slice.max(1))
    } else {
        (
            u32::try_from(ZERO_BYTES / u64::from(pitch.max(1))).unwrap_or(u32::MAX),
            1,
        )
    };
    let (rows, slices) = (
        rows.max(1),
        u32::try_from(slices).unwrap_or(u32::MAX).max(1),
    );
    let mut made = Vec::new();
    let mut z = 0;
    while z < depth.max(1) {
        let mut y = 0;
        while y < height.max(1) {
            made.push([
                y,
                z,
                rows.min(height.max(1) - y),
                slices.min(depth.max(1) - z),
            ]);
            y = y.saturating_add(rows);
        }
        z = z.saturating_add(slices);
    }
    made
}

/// Copies zeros over the subresources of `zeroing` on `list`, in the copy
/// destination layout, from the device's buffer of zeros.
fn copy_zeros(device: &ID3D12Device, list: &ID3D12GraphicsCommandList, zeroing: &Zeroing) {
    let Some(zeros) = zero_buffer(device) else {
        return;
    };
    let texture = zeroing.copy.texture();
    let shape = unsafe { texture.GetDesc() };
    let levels = u32::from(shape.MipLevels).max(1);
    let (mips, slices) = named(levels, slices_of(&shape), zeroing.range);
    for slice in slices {
        for mip in mips.clone() {
            let index = mip + slice * levels;
            let mut whole = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
            unsafe {
                device.GetCopyableFootprints(
                    &raw const shape,
                    index,
                    1,
                    0,
                    Some(&raw mut whole),
                    None,
                    None,
                    None,
                );
            };
            let footprint = whole.Footprint;
            for [y, z, rows, depth] in boxes(footprint.Height, footprint.Depth, footprint.RowPitch)
            {
                let to = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: ManuallyDrop::new(Some(texture.clone())),
                    Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                        SubresourceIndex: index,
                    },
                };
                let from = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: ManuallyDrop::new(Some(zeros.clone())),
                    Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                        PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                            Offset: 0,
                            Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                                Height: rows,
                                Depth: depth,
                                ..footprint
                            },
                        },
                    },
                };
                unsafe { list.CopyTextureRegion(&raw const to, 0, y, z, &raw const from, None) };
                drop(ManuallyDrop::into_inner(to.pResource));
                drop(ManuallyDrop::into_inner(from.pResource));
            }
        }
    }
}

#[cfg(test)]
mod tests;
