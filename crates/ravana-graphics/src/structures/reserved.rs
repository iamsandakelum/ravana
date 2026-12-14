//! A buffer of the card's own memory reserved whole and given memory 4 MiB
//! at a time as what lies in it needs, so its addresses never move while
//! its memory follows the need: each chunk a heap of its own, mapped from
//! the buffer's start on the host's queue before any of it is given out,
//! so every list that names it, sent after, runs behind the mapping; the
//! lists sent before name none of it, so the mapping takes no turn among
//! the submissions. It always grows to a sixteenth of the line texture
//! copies are kept under, however full the card, the copies giving way to
//! it, and past that while the card's use stays under the line; a heap is
//! made zeroed, as the card makes every heap. Chunks past what lies in it
//! are given back from its end ([`Reserved::shrink`]): mapped to nothing on
//! the host's queue, their heaps let go once the card has run that far.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_HEAP_DESC, D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS, D3D12_HEAP_FLAG_NONE,
    D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_DESC,
    D3D12_RESOURCE_DIMENSION_BUFFER, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
    D3D12_RESOURCE_STATE_COMMON, D3D12_TEXTURE_LAYOUT_ROW_MAJOR, D3D12_TILE_MAPPING_FLAG_NONE,
    D3D12_TILE_RANGE_FLAG_NONE, D3D12_TILE_RANGE_FLAG_NULL, D3D12_TILE_REGION_SIZE,
    D3D12_TILED_RESOURCE_COORDINATE, ID3D12Heap, ID3D12Pageable, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC};
use windows::core::Interface;

use crate::host::Host;

/// The bytes of a chunk.
pub(super) const CHUNK: u64 = 4 << 20;

/// The bytes of a tile, as the card maps them.
const TILE: u64 = 64 << 10;

/// A buffer takes the card's line over this whatever the card's use.
const LINE_SHARE: u64 = 16;

/// The most bytes a buffer takes where the card tells no line.
const UNTOLD: u64 = 256 << 20;

/// The most bytes a buffer made whole takes, where no tiled resource is
/// made: all of it is the card's from the start.
const WHOLE_MOST: u64 = 256 << 20;

/// A reserved buffer and the chunks of memory mapped into it.
pub(super) struct Reserved {
    /// The buffer, reserved whole.
    resource: ID3D12Resource,
    /// Its card address.
    gpu: u64,
    /// Its bytes reserved, the most it may map.
    most: u64,
    /// The chunks mapped, from its start.
    chunks: Mutex<Vec<ID3D12Heap>>,
    /// The bytes mapped, read without the lock.
    mapped: AtomicU64,
}

// SAFETY: D3D12 objects are free-threaded, and the chunks are kept behind a
// lock.
unsafe impl Send for Reserved {}
// SAFETY: as above.
unsafe impl Sync for Reserved {}

/// Whether a buffer with `mapped` bytes mapped may map `grow` more, the
/// card's use and line as `card` tells them: always up to a sixteenth of
/// the line, however full the card, and past that while the card's use
/// with the growth stays under the line; up to 256 MiB where the card
/// tells none.
pub(super) fn may_grow(mapped: u64, grow: u64, card: Option<(u64, u64)>) -> bool {
    let after = mapped.saturating_add(grow);
    match card {
        None => after <= UNTOLD,
        Some((used, line)) => after <= line / LINE_SHARE || used.saturating_add(grow) <= line,
    }
}

/// The card's use of its own memory and the line copies are kept under,
/// as the card on `host` tells them; none where it tells no budget.
pub(super) fn card(host: &Host) -> Option<(u64, u64)> {
    host.adapter()
        .and_then(crate::video::video_memory)
        .filter(|memory| memory.budget != 0)
        .map(|memory| (memory.used, crate::resource::room::card_line(memory.budget)))
}

impl Reserved {
    /// A buffer of `most` bytes reserved on `host`, named by `name`, its
    /// first chunk mapped; where `host` makes no tiled resource, one made
    /// whole of [`WHOLE_MOST`] bytes at most ([`Self::whole`]).
    ///
    /// # Errors
    ///
    /// Returns the device's refusal.
    pub(super) fn new(host: &Host, most: u64, name: &str) -> Result<Self, String> {
        if crate::layer::no_tiles(host) {
            return Self::whole(host, most.min(WHOLE_MOST), name);
        }
        let description = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Alignment: 0,
            Width: most.max(CHUNK).next_multiple_of(CHUNK),
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: DXGI_FORMAT_UNKNOWN,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        };
        let mut resource: Option<ID3D12Resource> = None;
        unsafe {
            host.device().CreateReservedResource(
                &raw const description,
                D3D12_RESOURCE_STATE_COMMON,
                None,
                &raw mut resource,
            )
        }
        .map_err(|error| error.message())?;
        let resource = resource.ok_or("no reserved buffer")?;
        crate::removal::name(&resource, || name.to_owned());
        let reserved = Self {
            gpu: unsafe { resource.GetGPUVirtualAddress() },
            resource,
            most: description.Width,
            chunks: Mutex::new(Vec::new()),
            mapped: AtomicU64::new(0),
        };
        reserved
            .grow(host, CHUNK, 0)
            .filter(|&(_, bytes)| bytes > 0)
            .ok_or("its first chunk could not be mapped")?;
        Ok(reserved)
    }

    /// A buffer of `most` bytes, to the next chunk, made whole of the card's
    /// own memory on `host`, resident, named by `name`: all of it mapped
    /// from the start, so it never grows and gives nothing back, as no
    /// chunk of it is a heap of its own.
    ///
    /// # Errors
    ///
    /// Returns the device's refusal.
    fn whole(host: &Host, most: u64, name: &str) -> Result<Self, String> {
        let width = most.max(CHUNK).next_multiple_of(CHUNK);
        let properties = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_DEFAULT,
            ..D3D12_HEAP_PROPERTIES::default()
        };
        let description = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Alignment: 0,
            Width: width,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: DXGI_FORMAT_UNKNOWN,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        };
        let device = host.device();
        let mut resource: Option<ID3D12Resource> = None;
        unsafe {
            device.CreateCommittedResource(
                &raw const properties,
                crate::residency::heap_flags(D3D12_HEAP_FLAG_NONE),
                &raw const description,
                D3D12_RESOURCE_STATE_COMMON,
                None,
                &raw mut resource,
            )
        }
        .map_err(|error| error.message())?;
        let resource = resource.ok_or("no whole buffer")?;
        crate::removal::name(&resource, || name.to_owned());
        let pageable = resource
            .cast::<ID3D12Pageable>()
            .map_err(|error| error.message())?;
        crate::residency::make_resident(device, &pageable, crate::residency::Maker::Structure)
            .map_err(|error| error.to_string())?;
        Ok(Self {
            gpu: unsafe { resource.GetGPUVirtualAddress() },
            resource,
            most: width,
            chunks: Mutex::new(Vec::new()),
            mapped: AtomicU64::new(width),
        })
    }

    /// Its card address.
    pub(super) const fn gpu(&self) -> u64 {
        self.gpu
    }

    /// The buffer.
    #[cfg(test)]
    pub(super) const fn resource(&self) -> &ID3D12Resource {
        &self.resource
    }

    /// The bytes mapped, read without the lock.
    pub(super) fn mapped(&self) -> u64 {
        self.mapped.load(Ordering::Acquire)
    }

    /// Maps on `host` the chunks after those mapped that `len` more bytes
    /// take, when the reservation and the card's line allow, the caller
    /// having seen `seen` bytes mapped: where they start and their bytes;
    /// no bytes where another caller mapped some since, which the caller
    /// then takes; none when refused.
    pub(super) fn grow(&self, host: &Host, len: u64, seen: u64) -> Option<(u64, u64)> {
        let mut chunks = self.chunks.lock().unwrap_or_else(PoisonError::into_inner);
        let mapped = self.mapped.load(Ordering::Acquire);
        if mapped != seen {
            return Some((mapped, 0));
        }
        let bytes = len.max(1).div_ceil(CHUNK) * CHUNK;
        if mapped + bytes > self.most {
            return None;
        }
        if !may_grow(mapped, bytes, card(host)) {
            return None;
        }
        let made: Vec<ID3D12Heap> = (0..bytes / CHUNK)
            .map(|_| heap(host))
            .collect::<Option<_>>()?;
        for (place, heap) in made.iter().enumerate() {
            let start = mapped + CHUNK * u64::try_from(place).unwrap_or(0);
            let coordinate = D3D12_TILED_RESOURCE_COORDINATE {
                X: u32::try_from(start / TILE).unwrap_or(u32::MAX),
                Y: 0,
                Z: 0,
                Subresource: 0,
            };
            let tiles = u32::try_from(CHUNK / TILE).unwrap_or(0);
            let size = D3D12_TILE_REGION_SIZE {
                NumTiles: tiles,
                UseBox: false.into(),
                Width: tiles,
                Height: 1,
                Depth: 1,
            };
            let flags = D3D12_TILE_RANGE_FLAG_NONE;
            let (offset, count) = (0_u32, tiles);
            unsafe {
                host.queue().UpdateTileMappings(
                    &self.resource,
                    1,
                    Some(&raw const coordinate),
                    Some(&raw const size),
                    heap,
                    1,
                    Some(&raw const flags),
                    Some(&raw const offset),
                    Some(&raw const count),
                    D3D12_TILE_MAPPING_FLAG_NONE,
                );
            };
        }
        chunks.extend(made);
        self.mapped.store(mapped + bytes, Ordering::Release);
        Some((mapped, bytes))
    }
}

/// Heaps of chunks given back, let go together once the card has run past
/// their unmapping.
struct Unmapped(
    #[expect(
        dead_code,
        reason = "held so that the heaps are let go only once the card has run past their unmapping"
    )]
    Vec<ID3D12Heap>,
);

// SAFETY: D3D12 objects are free-threaded; nothing reads these heaps once
// their chunks are mapped to nothing.
unsafe impl Send for Unmapped {}

impl Reserved {
    /// Gives back on `host` the chunks mapped past the bytes `keep` leaves:
    /// `keep` is given the bytes mapped and gives those to keep, under the
    /// lock that grows the buffer, the caller taking every byte past them
    /// out of use there; they are kept to the next chunk, one chunk at
    /// least. The chunks past them are mapped to nothing on the host's
    /// queue, behind every list sent before, which alone could name bytes
    /// the caller took out of use, and their heaps let go once the card has
    /// run the next submission. The bytes given back.
    pub(super) fn shrink(&self, host: &Host, keep: impl FnOnce(u64) -> u64) -> u64 {
        let mut chunks = self.chunks.lock().unwrap_or_else(PoisonError::into_inner);
        let mapped = self.mapped.load(Ordering::Acquire);
        let kept = keep(mapped).max(CHUNK).next_multiple_of(CHUNK).min(mapped);
        let Ok(first) = usize::try_from(kept / CHUNK) else {
            return 0;
        };
        if kept >= mapped || first >= chunks.len() {
            return 0;
        }
        let tiles = u32::try_from((mapped - kept) / TILE).unwrap_or(0);
        let coordinate = D3D12_TILED_RESOURCE_COORDINATE {
            X: u32::try_from(kept / TILE).unwrap_or(u32::MAX),
            Y: 0,
            Z: 0,
            Subresource: 0,
        };
        let size = D3D12_TILE_REGION_SIZE {
            NumTiles: tiles,
            UseBox: false.into(),
            Width: tiles,
            Height: 1,
            Depth: 1,
        };
        let flags = D3D12_TILE_RANGE_FLAG_NULL;
        let (offset, count) = (0_u32, tiles);
        unsafe {
            host.queue().UpdateTileMappings(
                &self.resource,
                1,
                Some(&raw const coordinate),
                Some(&raw const size),
                None,
                1,
                Some(&raw const flags),
                Some(&raw const offset),
                Some(&raw const count),
                D3D12_TILE_MAPPING_FLAG_NONE,
            );
        };
        let gone = Unmapped(chunks.drain(first..).collect());
        self.mapped.store(kept, Ordering::Release);
        drop(chunks);
        let number = if crate::resource::release::in_air() {
            crate::host::numbered() + 1
        } else {
            0
        };
        crate::resource::release::after(number, gone);
        mapped - kept
    }
}

/// A chunk's heap of the card's own memory on `host`, resident; none,
/// said, when the device refuses it.
fn heap(host: &Host) -> Option<ID3D12Heap> {
    let description = D3D12_HEAP_DESC {
        SizeInBytes: CHUNK,
        Properties: D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_DEFAULT,
            ..D3D12_HEAP_PROPERTIES::default()
        },
        Alignment: 0,
        Flags: crate::residency::heap_flags(D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS),
    };
    let device = host.device();
    let mut heap: Option<ID3D12Heap> = None;
    if let Err(error) = unsafe { device.CreateHeap(&raw const description, &raw mut heap) } {
        crate::failure::if_lost(|| String::from("making a heap for a reserved buffer's chunk"));
        tracing::warn!(target: "d3d12", %error, "a chunk of a reserved buffer could not be made");
        return None;
    }
    let heap = heap?;
    let resident = heap
        .cast::<ID3D12Pageable>()
        .map_err(|error| error.to_string())
        .and_then(|pageable| {
            crate::residency::make_resident(device, &pageable, crate::residency::Maker::Structure)
                .map_err(|error| error.to_string())
        });
    if let Err(error) = resident {
        tracing::warn!(target: "d3d12", %error, "a chunk of a reserved buffer could not be made resident");
        return None;
    }
    Some(heap)
}

#[cfg(test)]
mod tests {
    use std::sync::PoisonError;

    use super::{CHUNK, Reserved, may_grow};

    /// On the card, a buffer of 8 MiB made where no tiled resource is made,
    /// as a test thread that takes the process to run under the
    /// compatibility layer makes it on an NVIDIA card, is all mapped at
    /// once and neither grows nor gives anything back; elsewhere it starts
    /// with its first chunk mapped.
    #[test]
    fn buffers_are_made_whole_where_no_tiles_are_made_on_the_card() {
        let _turn = crate::tests::host::CARD
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let Some(host) = crate::host::host() else {
            return;
        };
        let most = 8 << 20;
        ravana_sys::layer::pretend(Some(true));
        let made = Reserved::new(host, most, "a test's whole buffer");
        ravana_sys::layer::pretend(None);
        let made = made.unwrap();
        if host.nvidia() {
            assert_eq!(made.mapped(), most);
            assert_eq!(made.grow(host, CHUNK, most), None);
            assert_eq!(made.shrink(host, |_| 0), 0);
            assert_eq!(made.mapped(), most);
        } else {
            assert_eq!(made.mapped(), CHUNK);
        }
        let reserved = Reserved::new(host, most, "a test's reserved buffer").unwrap();
        assert_eq!(reserved.mapped(), CHUNK);
        assert_eq!(crate::removal::layer_messages(host.device()), None);
    }

    /// Tiled resources are left out only under the compatibility layer, on
    /// an NVIDIA card, with the switch on.
    #[test]
    fn tiles_are_left_out_only_under_the_layer_on_nvidia() {
        assert!(crate::layer::tiles_left_out(true, true, true));
        assert!(!crate::layer::tiles_left_out(false, true, true));
        assert!(!crate::layer::tiles_left_out(true, false, true));
        assert!(!crate::layer::tiles_left_out(true, true, false));
    }

    /// A buffer always grows to a sixteenth of the card's line, the card
    /// over its line or not, and past that only while the card's use, with
    /// the growth, stays under the line; where the card tells no line, to
    /// 256 MiB.
    #[test]
    fn grows_to_a_share_of_the_line_then_under_it() {
        let (mib, gib) = (1_u64 << 20, 1_u64 << 30);
        let line = 6 * gib;
        assert!(may_grow(0, 384 * mib, Some((8 * gib, line))));
        assert!(!may_grow(384 * mib, CHUNK, Some((8 * gib, line))));
        assert!(!may_grow(384 * mib, CHUNK, Some((line, line))));
        assert!(may_grow(384 * mib, CHUNK, Some((5 * gib, line))));
        assert!(may_grow(0, 256 * mib, None));
        assert!(!may_grow(256 * mib, CHUNK, None));
    }
}
