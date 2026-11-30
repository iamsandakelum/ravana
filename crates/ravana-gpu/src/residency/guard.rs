//! The guard: textures of zeros a group of views shows while the texture
//! it is of has no PC texture ready, or had its PC texture let go. One per
//! numeric class (float, unsigned and signed) and shape (a 2D array of six
//! slices, which cube views also read, a volume and a 1D array), placed
//! 64 KiB apart at the start of a heap of 64 MiB of its own: a view torn
//! between the guard and a real texture reads no further than the heap for
//! any texture the guard stands in for, as only textures that take 1 MiB
//! less than the heap are ([`super::residence::guard_covers`]). Each view
//! of the guard reads what a view of a texture of zeros would through the
//! group's component mapping.

use std::ops::Range;
use std::sync::OnceLock;

use windows::Win32::Graphics::Direct3D12::{
    D3D12_BARRIER_LAYOUT_COMMON, D3D12_HEAP_DESC, D3D12_HEAP_FLAG_ALLOW_ONLY_NON_RT_DS_TEXTURES,
    D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_DESC1, D3D12_RESOURCE_DIMENSION,
    ID3D12Device10, ID3D12Heap, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_SAMPLE_DESC};
use windows::core::Interface;

use crate::group::{self, Key};
use crate::views::Views;

/// Bytes of the guard's heap.
pub(super) const BYTES: u64 = 64 << 20;

/// Bytes between the guard's textures.
const STEP: u64 = 64 << 10;

/// The format of each numeric class's guard: 8-bit normalized, unsigned
/// and signed.
const FORMATS: [u32; 3] = [61, 62, 64];

/// The guard's shapes: resource dimension, width, height, and depth or
/// slices.
const SHAPES: [(i32, u64, u32, u16); 3] = [(3, 4, 4, 6), (4, 4, 4, 4), (2, 4, 1, 1)];

/// The shape of the guard a 2D or cube view reads.
const PLANE: usize = 0;

/// The shape of the guard a volume view reads.
const VOLUME: usize = 1;

/// The shape of the guard a 1D view reads.
const ROW: usize = 2;

/// Slices of the guard's 2D array.
const SLICES: u32 = 6;

/// The guard.
#[derive(Debug)]
struct Guard {
    /// The heap, kept.
    _heap: ID3D12Heap,
    /// Its textures, by class and then shape.
    textures: Vec<ID3D12Resource>,
}

/// The guard, made the first time; `None` when the card refused it.
fn guard() -> Option<&'static Guard> {
    static GUARD: OnceLock<Option<Guard>> = OnceLock::new();
    GUARD
        .get_or_init(|| {
            let made = make();
            if made.is_none() {
                tracing::warn!(target: "d3d12", "no guard for views of textures not yet made");
            }
            made
        })
        .as_ref()
}

/// Makes the guard's heap and textures, mapped for every list.
fn make() -> Option<Guard> {
    let device: ID3D12Device10 = crate::host::host()?.device().cast().ok()?;
    let desc = D3D12_HEAP_DESC {
        SizeInBytes: BYTES,
        Properties: D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_DEFAULT,
            ..Default::default()
        },
        Alignment: 0,
        Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_NON_RT_DS_TEXTURES,
    };
    let mut heap: Option<ID3D12Heap> = None;
    unsafe { device.CreateHeap(&raw const desc, &raw mut heap) }.ok()?;
    let heap = heap?;
    let allocation = super::fence::allocated();
    let mut textures = Vec::with_capacity(FORMATS.len() * SHAPES.len());
    for (at, (format, (dimension, width, height, depth))) in FORMATS
        .iter()
        .flat_map(|format| SHAPES.iter().map(move |shape| (format, shape)))
        .enumerate()
    {
        let texture = D3D12_RESOURCE_DESC1 {
            Dimension: D3D12_RESOURCE_DIMENSION(*dimension),
            Width: *width,
            Height: *height,
            DepthOrArraySize: *depth,
            MipLevels: 1,
            Format: DXGI_FORMAT(format.cast_signed()),
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            ..Default::default()
        };
        let mut resource: Option<ID3D12Resource> = None;
        unsafe {
            device.CreatePlacedResource2(
                &heap,
                at as u64 * STEP,
                &raw const texture,
                D3D12_BARRIER_LAYOUT_COMMON,
                None,
                None,
                &raw mut resource,
            )
        }
        .ok()?;
        textures.push(resource?);
    }
    super::fence::ensure_mapped(allocation);
    crate::ledger::add(crate::ledger::Kind::Guard, BYTES, false);
    Some(Guard {
        _heap: heap,
        textures,
    })
}

/// Makes the guard ahead of its first use.
pub(super) fn warm() {
    let _ = guard();
}

/// Component mapping `mapping` with every channel read from memory reading
/// zero instead, the forced zeros and ones kept.
fn zeroed(mapping: u32) -> u32 {
    (0..4).fold(1 << 12, |zeroed, channel| {
        let source = (mapping >> (3 * channel)) & 7;
        let kept = if source == 5 { 5 } else { 4 };
        zeroed | kept << (3 * channel)
    })
}

/// The guard's shape and the PC view of it that stands in for PC view
/// `words` of class `class`; `None` for multisampled views, which the
/// guard does not stand in for.
fn stand_in(words: [u32; 10], class: usize) -> Option<(usize, [u32; 10])> {
    let format = *FORMATS.get(class)?;
    let mapping = zeroed(words[2]);
    match words[1] {
        3 => Some((ROW, [format, 3, mapping, 0, 0, 1, 0, 1, 0, 0])),
        8 => Some((VOLUME, [format, 8, mapping, 0, 0, 1, 0, 0, 0, 0])),
        10 => Some((PLANE, [format, 10, mapping, 0, 0, 1, 0, 1, 0, 0])),
        5 => Some((
            PLANE,
            [
                format,
                5,
                mapping,
                0,
                0,
                1,
                0,
                words[7].clamp(1, SLICES),
                0,
                0,
            ],
        )),
        _ => None,
    }
}

/// Writes the guard's views over `slots`, the read group `key` names;
/// false when there is no guard or it cannot stand in for the group.
pub(super) fn show(views: &Views, key: &Key, slots: &Range<u32>) -> bool {
    let Some(guard) = guard() else {
        return false;
    };
    let class = usize::try_from(group::class(key.format)).unwrap_or(0);
    let all = group::shader_resource_views(&key.shape, key.format, key.mapping);
    let Some(stand_ins) = all
        .into_iter()
        .map(|words| stand_in(words, class))
        .collect::<Option<Vec<_>>>()
    else {
        return false;
    };
    for (index, (shape, words)) in slots.clone().zip(stand_ins) {
        let Some(texture) = guard.textures.get(class * SHAPES.len() + shape) else {
            return false;
        };
        views.shader_resource(index, Some(texture), &group::shader_resource_desc(words));
    }
    true
}

/// Whether the guard can stand in for read groups of console view
/// dimension `dimension`: all but multisampled ones.
pub(super) const fn stands_in(dimension: u32) -> bool {
    !matches!(dimension, 6 | 7)
}

#[cfg(test)]
mod tests {
    use super::{PLANE, ROW, VOLUME, show, stand_in, zeroed};
    use crate::group::{Key, Shape};

    /// The guard is made, and its views of every kind of read group are
    /// written into the shader-visible heap with the card well.
    #[test]
    fn guard_views_are_taken() {
        let Some(card) = crate::host::card() else {
            return;
        };
        crate::title::attach_for_tests(card.device());
        let Some(views) = crate::title::title().views() else {
            return;
        };
        let slots = crate::views::reserve(2).unwrap();
        for (dimension, format) in [(4, 28), (5, 42), (9, 28), (10, 61), (8, 64), (3, 57)] {
            let key = Key {
                shape: Shape {
                    dimension,
                    mip: 1,
                    levels: u32::MAX,
                    first: 0,
                    slices: 1,
                    plane: 0,
                    min_lod: 0,
                },
                format,
                mapping: 0x1688,
                writable: false,
            };
            assert!(show(views, &key, &slots));
        }
        assert!(unsafe { card.device().GetDeviceRemovedReason() }.is_ok());
        crate::views::release(slots);
    }

    /// Channels read from memory read zero; forced ones stay.
    #[test]
    fn mapping_reads_zero() {
        assert_eq!(zeroed(0x1688), 0x1000 | 4 | 4 << 3 | 4 << 6 | 4 << 9);
        let alpha_one = 0x1000 | 2 | 1 << 3 | 5 << 9;
        assert_eq!(zeroed(alpha_one), 0x1000 | 4 | 4 << 3 | 4 << 6 | 5 << 9);
    }

    /// Each kind of view reads the guard of its shape, from its first
    /// level and slice, cube faces at most six.
    #[test]
    fn views_stand_in_by_kind() {
        let faces = [28, 5, 0x1688, 0, 2, 3, 0, 12, 0, 0];
        assert_eq!(
            stand_in(faces, 0),
            Some((PLANE, [61, 5, zeroed(0x1688), 0, 0, 1, 0, 6, 0, 0]))
        );
        assert_eq!(
            stand_in([42, 8, 0x1688, 0, 1, 2, 0, 0, 0, 0], 1).map(|(shape, _)| shape),
            Some(VOLUME)
        );
        assert_eq!(
            stand_in([42, 3, 0x1688, 0, 0, 1, 0, 1, 0, 0], 2)
                .map(|(shape, words)| (shape, words[0])),
            Some((ROW, 64))
        );
        assert_eq!(stand_in([28, 7, 0x1688, 0, 0, 1, 0, 0, 0, 0], 0), None);
    }
}
