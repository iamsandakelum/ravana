//! Copies between the game's buffers and between its textures. Buffers
//! live in title memory, so a copy between them copies between the arenas
//! that hold them; textures copy between their PC textures, and a copy
//! between a texture and a buffer laid out as the PC lays out copies (as
//! the game's footprints are, since Ravana answers them) goes between the
//! PC texture and the arena. A copy whose memory is not in an open arena
//! is dropped and counted.

use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_BOX, D3D12_PLACED_SUBRESOURCE_FOOTPRINT, D3D12_RESOLVE_MODE_AVERAGE,
    D3D12_SUBRESOURCE_FOOTPRINT, D3D12_TEXTURE_COPY_LOCATION, D3D12_TEXTURE_COPY_LOCATION_0,
    D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT, D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
    ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;

use super::Recorder;
use crate::residency::Use;
use crate::texture::HostTexture;

/// Copies recorded, and those dropped, since the last count.
static COPIES: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Copies recorded and dropped since the last count.
pub(crate) fn counts() -> [u64; 2] {
    COPIES
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed))
}

/// Counts a copy recorded when `recorded`, else one dropped.
fn count(recorded: bool) {
    COPIES[usize::from(!recorded)].fetch_add(1, Ordering::Relaxed);
}

/// Dropped copies logged so far.
static LOGGED: AtomicU32 = AtomicU32::new(0);

/// Dropped copies logged at most: the first show what kinds are dropped.
const MOST_LOGGED: u32 = 32;

/// Logs a dropped copy, `call` between the sides `sides` describes, while
/// fewer than [`MOST_LOGGED`] have been.
#[cold]
fn log_dropped(call: &'static str, sides: impl FnOnce() -> String) {
    if LOGGED.fetch_add(1, Ordering::Relaxed) < MOST_LOGGED {
        tracing::info!(target: "d3d12", call, sides = sides(), "a copy was dropped");
    }
}

/// The most bytes of a read back's first row a traced frame logs.
const READ_BACK_BYTES: u64 = 96;

/// Logs, in traced frame `frame`, the floats the first row of read back
/// destination `location` holds as the copy is recorded: what the GPU last
/// left there for the game's CPU, such as its exposure metering.
#[cold]
fn log_read_back(frame: u64, location: &Location) {
    let [format, width, height, _, pitch] = location.footprint;
    let console =
        std::ptr::with_exposed_provenance_mut(usize::try_from(location.resource).unwrap_or(0));
    let Some(start) = (unsafe { crate::resource::buffer_address(console) }) else {
        return;
    };
    let address = start + location.offset;
    let bytes = u64::from(pitch).min(READ_BACK_BYTES) & !3;
    let readable = usize::try_from(address)
        .is_ok_and(|at| ravana_sys::vm::readable(at, usize::try_from(bytes).unwrap_or(0)));
    if !readable || bytes == 0 {
        return;
    }
    let floats: Vec<f32> = (0..bytes / 4)
        .map(|index| unsafe {
            std::ptr::with_exposed_provenance::<f32>(
                usize::try_from(address + index * 4).unwrap_or(0),
            )
            .read_unaligned()
        })
        .collect();
    tracing::info!(
        target: "d3d12",
        frame,
        address = format_args!("{address:#x}"),
        format,
        size = format_args!("{width}x{height}"),
        ?floats,
        "a read back holds"
    );
}

/// Copy side `location` as a dropped copy's log line tells it, `found`
/// when Ravana has its PC side.
fn describe(location: &Location, found: bool) -> String {
    let found = if found { "found" } else { "missing" };
    let [format, width, height, depth, pitch] = location.footprint;
    if location.kind == 0 {
        format!(
            "texture {:#x} subresource {} ({found})",
            location.resource,
            location.subresource()
        )
    } else {
        format!(
            "buffer {:#x} at {:#x}, format {format} {width}x{height}x{depth} pitch {pitch} ({found})",
            location.resource, location.offset
        )
    }
}

/// One side of a texture copy, as the game passes it: a texture's
/// subresource, or a footprint in a buffer.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub(crate) struct Location {
    /// The console resource.
    resource: u64,
    /// 0 for a subresource, 1 for a footprint.
    kind: u32,
    /// Padding.
    _padding: u32,
    /// The subresource index in its low half, or the footprint's first
    /// byte in the buffer.
    offset: u64,
    /// The footprint's format, width, height, depth and row pitch.
    footprint: [u32; 5],
    /// Padding to 48 bytes.
    _tail: u32,
}

impl Location {
    /// The subresource index of a texture side: the union's low half only,
    /// as the game may leave what the union held before in the high half.
    fn subresource(&self) -> u32 {
        u32::try_from(self.offset & u64::from(u32::MAX)).unwrap_or_default()
    }
}

/// Whether DXGI format `format` is block-compressed, four rows to a row of
/// blocks.
const fn compressed(format: u32) -> bool {
    matches!(format, 70..=84 | 94..=99)
}

/// The PC side of the copy side `location`, which the copy writes when
/// `written`: the PC texture's subresource, with the PC texture, or the
/// footprint in the arena holding the buffer's bytes; `None` when there is
/// neither.
///
/// # Safety
///
/// `location`'s resource is null or a resource of Ravana's.
unsafe fn pc_location(
    location: &Location,
    written: bool,
) -> Option<(D3D12_TEXTURE_COPY_LOCATION, Option<Arc<HostTexture>>)> {
    let console = std::ptr::with_exposed_provenance_mut(usize::try_from(location.resource).ok()?);
    if location.kind == 0 {
        let index = location.subresource();
        let use_ = if written {
            Use::Destination
        } else {
            let mips = u32::from(unsafe { crate::residency::full_desc(console) }?.MipLevels);
            Use::Source(index % mips.max(1))
        };
        let direct = unsafe { crate::residency::now(console, use_) }?;
        let location = D3D12_TEXTURE_COPY_LOCATION {
            pResource: ManuallyDrop::new(Some(direct.texture.resource().clone())),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                SubresourceIndex: direct.subresource(index)?,
            },
        };
        return Some((location, Some(direct.texture)));
    }
    let (start, bytes) = unsafe { footprint_bytes(location) }?;
    let resolved = crate::title::title().resolve_opened(start, bytes)?;
    Some((footprint_location(location, &resolved), None))
}

/// The game's memory the buffer side `location` spans: its first address
/// and its bytes.
///
/// # Safety
///
/// `location`'s resource is null or a resource of Ravana's.
unsafe fn footprint_bytes(location: &Location) -> Option<(u64, u64)> {
    let console = std::ptr::with_exposed_provenance_mut(usize::try_from(location.resource).ok()?);
    let [format, _, height, depth, pitch] = location.footprint;
    let rows = if compressed(format) {
        height.div_ceil(4)
    } else {
        height
    };
    let bytes = u64::from(pitch) * u64::from(rows.max(1)) * u64::from(depth.max(1));
    let start = unsafe { crate::resource::buffer_address(console) }? + location.offset;
    Some((start, bytes))
}

/// The PC side of the buffer side `location` at `resolved`.
fn footprint_location(
    location: &Location,
    resolved: &crate::title::Resolved,
) -> D3D12_TEXTURE_COPY_LOCATION {
    let [format, width, height, depth, pitch] = location.footprint;
    D3D12_TEXTURE_COPY_LOCATION {
        pResource: ManuallyDrop::new(Some(resolved.buffer.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                Offset: resolved.offset,
                Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                    Format: DXGI_FORMAT(crate::texture::pc_format(format).cast_signed()),
                    Width: width,
                    Height: height,
                    Depth: depth,
                    RowPitch: pitch,
                },
            },
        },
    }
}

/// The buffer side `location` again where its memory lies in the PC's
/// memory, when it lives on the card ([`crate::title::Title::resolve_beside`]):
/// a copy the game's CPU reads back lands there too.
///
/// # Safety
///
/// `location`'s resource is null or a resource of Ravana's.
unsafe fn beside_location(location: &Location) -> Option<D3D12_TEXTURE_COPY_LOCATION> {
    if location.kind != 1 {
        return None;
    }
    let (start, bytes) = unsafe { footprint_bytes(location) }?;
    let resolved = crate::title::title().resolve_beside(start, bytes)?;
    Some(footprint_location(location, &resolved))
}

/// Lets go of the resource a copy side holds.
fn release(location: D3D12_TEXTURE_COPY_LOCATION) {
    drop(ManuallyDrop::into_inner(location.pResource));
}

/// Whether PC textures `one` and `other` have the same shape and format
/// family, as a whole copy between them needs.
fn alike(one: &ID3D12Resource, other: &ID3D12Resource) -> bool {
    let (one, other) = (unsafe { one.GetDesc() }, unsafe { other.GetDesc() });
    one.Dimension == other.Dimension
        && one.Width == other.Width
        && one.Height == other.Height
        && one.DepthOrArraySize == other.DepthOrArraySize
        && one.MipLevels == other.MipLevels
        && one.SampleDesc.Count == other.SampleDesc.Count
        && one.Format == other.Format
}

impl Recorder {
    /// `CopyTextureRegion(destination, x, y, z, source, region)` and
    /// `CopyTextureRegionX` with its flags.
    ///
    /// # Safety
    ///
    /// Both sides are null or readable copy sides naming resources of
    /// Ravana's; `region` is null or a readable box.
    pub(crate) unsafe fn copy_texture(
        &mut self,
        destination: *const Location,
        at: [u32; 3],
        source: *const Location,
        region: *const D3D12_BOX,
    ) {
        if destination.is_null() || source.is_null() {
            log_dropped("CopyTextureRegion", || String::from("a side is null"));
            count(false);
            return;
        }
        let to = unsafe { destination.read_unaligned() };
        let from = unsafe { source.read_unaligned() };
        let beside = unsafe { beside_location(&to) };
        if to.kind == 1
            && from.kind == 0
            && let Some(frame) = crate::trace::frame()
        {
            log_read_back(frame, &to);
        }
        let (to_side, from_side) = ((to.resource, to.kind), (from.resource, from.kind));
        let sides = (unsafe { pc_location(&to, true) }, unsafe {
            pc_location(&from, false)
        });
        let (Some((to, to_texture)), Some((from, from_texture))) = sides else {
            log_dropped("CopyTextureRegion", || {
                format!(
                    "to {}, from {}",
                    describe(&to, sides.0.is_some()),
                    describe(&from, sides.1.is_some())
                )
            });
            if let Some((side, _)) = sides.0 {
                release(side);
            }
            if let Some((side, _)) = sides.1 {
                release(side);
            }
            if let Some(beside) = beside {
                release(beside);
            }
            count(false);
            return;
        };
        for texture in [to_texture, from_texture].iter().flatten() {
            self.keep(texture);
        }
        let region = (!region.is_null()).then(|| unsafe { region.read_unaligned() });
        let recorded = self.list().is_some_and(|list| {
            for side in std::iter::once(&to).chain(beside.as_ref()) {
                unsafe {
                    list.CopyTextureRegion(
                        std::ptr::from_ref(side),
                        at[0],
                        at[1],
                        at[2],
                        &raw const from,
                        region.as_ref().map(std::ptr::from_ref),
                    );
                }
            }
            true
        });
        release(to);
        release(from);
        if let Some(beside) = beside {
            release(beside);
        }
        count(recorded);
        if let Some(frame) = crate::trace::frame() {
            trace_copy(frame, [to_side, from_side], recorded);
        }
    }

    /// Copies `bytes` from title address `source` to title address
    /// `destination` between the arenas holding them; whether it could.
    fn copy_memory(&mut self, destination: u64, source: u64, bytes: u64) -> bool {
        if bytes == 0 {
            return true;
        }
        let title = crate::title::title();
        let (Some(to), Some(from)) = (
            title.resolve_opened(destination, bytes),
            title.resolve_opened(source, bytes),
        ) else {
            return false;
        };
        let beside = title.resolve_beside(destination, bytes);
        let Some(list) = self.list() else {
            return false;
        };
        unsafe { list.CopyBufferRegion(to.buffer, to.offset, from.buffer, from.offset, bytes) };
        if let Some(beside) = beside {
            unsafe {
                list.CopyBufferRegion(
                    beside.buffer,
                    beside.offset,
                    from.buffer,
                    from.offset,
                    bytes,
                );
            };
        }
        true
    }

    /// `CopyBufferRegion(destination, offset, source, offset, bytes)`.
    ///
    /// # Safety
    ///
    /// Both resources are null or resources of Ravana's.
    pub(crate) unsafe fn copy_buffer(
        &mut self,
        destination: *mut c_void,
        destination_offset: u64,
        source: *mut c_void,
        source_offset: u64,
        bytes: u64,
    ) {
        let addresses = (
            unsafe { crate::resource::buffer_address(destination) },
            unsafe { crate::resource::buffer_address(source) },
        );
        let recorded = match addresses {
            (Some(to), Some(from)) => {
                self.copy_memory(to + destination_offset, from + source_offset, bytes)
            }
            _ => false,
        };
        if !recorded {
            log_dropped("CopyBufferRegion", || {
                format!(
                    "to {:x?} from {:x?}, {bytes} bytes",
                    addresses.0.map(|to| to + destination_offset),
                    addresses.1.map(|from| from + source_offset)
                )
            });
        }
        count(recorded);
    }

    /// `CopyMemoryToMemoryX(destination, source, bytes, flags)`.
    pub(crate) fn copy_memory_x(&mut self, destination: u64, source: u64, bytes: u64) {
        let recorded = self.copy_memory(destination, source, bytes);
        if !recorded {
            log_dropped("CopyMemoryToMemoryX", || {
                format!("to {destination:#x} from {source:#x}, {bytes} bytes")
            });
        }
        count(recorded);
    }

    /// `ResolveSubresource(destination, its subresource, source, its
    /// subresource, format)`: between the PC textures behind both, the
    /// source clipped to the destination when it is larger; whether it
    /// was recorded.
    ///
    /// # Safety
    ///
    /// Both are null or resources of Ravana's.
    pub(crate) unsafe fn resolve(
        &mut self,
        destination: *mut c_void,
        to: u32,
        source: *mut c_void,
        from: u32,
        format: u32,
    ) -> bool {
        let textures = (
            unsafe { crate::residency::now(destination, Use::Destination) },
            unsafe { crate::residency::now(source, Use::Source(0)) },
        );
        let (Some(target), Some(samples)) = textures else {
            log_dropped("ResolveSubresource", || {
                format!(
                    "to {:#x} ({}), from {:#x} ({})",
                    destination.addr(),
                    textures.0.is_some(),
                    source.addr(),
                    textures.1.is_some()
                )
            });
            count(false);
            return false;
        };
        self.keep(&target.texture);
        self.keep(&samples.texture);
        let (Some(to), Some(from)) = (target.subresource(to), samples.subresource(from)) else {
            count(false);
            return false;
        };
        let (target, samples) = (target.texture, samples.texture);
        let format = DXGI_FORMAT(target.view_format(format).cast_signed());
        let (wide, high) = (unsafe { target.resource().GetDesc() }, unsafe {
            samples.resource().GetDesc()
        });
        let clipped = RECT {
            left: 0,
            top: 0,
            right: i32::try_from(wide.Width.min(high.Width)).unwrap_or(i32::MAX),
            bottom: i32::try_from(wide.Height.min(high.Height)).unwrap_or(i32::MAX),
        };
        let whole = wide.Width == high.Width && wide.Height == high.Height;
        let recorded = self.list().is_some_and(|list| {
            if whole {
                unsafe {
                    list.ResolveSubresource(
                        target.resource(),
                        to,
                        samples.resource(),
                        from,
                        format,
                    );
                };
            } else {
                unsafe {
                    list.ResolveSubresourceRegion(
                        target.resource(),
                        to,
                        0,
                        0,
                        samples.resource(),
                        from,
                        Some(&raw const clipped),
                        format,
                        D3D12_RESOLVE_MODE_AVERAGE,
                    );
                }
            }
            true
        });
        count(recorded);
        recorded
    }

    /// `CopyResource(destination, source)`: buffers whole between their
    /// arenas, textures between their PC textures.
    ///
    /// # Safety
    ///
    /// Both resources are null or resources of Ravana's.
    pub(crate) unsafe fn copy_resource(&mut self, destination: *mut c_void, source: *mut c_void) {
        let buffers = (
            unsafe { crate::resource::buffer_address(destination) },
            unsafe { crate::resource::buffer_address(source) },
            unsafe { crate::resource::buffer_bytes(source) },
        );
        let recorded = if let (Some(to), Some(from), Some(bytes)) = buffers {
            self.copy_memory(to, from, bytes)
        } else {
            let textures = (
                unsafe { crate::residency::now(destination, Use::Destination) },
                unsafe { crate::residency::now(source, Use::Source(0)) },
            );
            for texture in [&textures.0, &textures.1].into_iter().flatten() {
                self.keep(&texture.texture);
            }
            match textures {
                (Some(to), Some(from)) if alike(to.texture.resource(), from.texture.resource()) => {
                    let (to, from) = (to.texture, from.texture);
                    self.list().is_some_and(|list| {
                        unsafe { list.CopyResource(to.resource(), from.resource()) };
                        true
                    })
                }
                _ => false,
            }
        };
        if !recorded {
            log_dropped("CopyResource", || {
                format!(
                    "to {:#x} from {:#x}, buffers {:x?} {:x?}, {:?} bytes",
                    destination.addr(),
                    source.addr(),
                    buffers.0,
                    buffers.1,
                    buffers.2
                )
            });
        }
        count(recorded);
        if let Some(frame) = crate::trace::frame() {
            let sides = [destination, source].map(|resource| (resource.addr() as u64, 0));
            trace_copy(frame, sides, recorded);
        }
    }
}

/// Logs a copy of the traced frame `frame` between `sides`, each a
/// console resource and 0 for a texture or 1 for a buffer footprint, and
/// notes a texture it wrote.
#[cold]
fn trace_copy(frame: u64, [to, from]: [(u64, u32); 2], recorded: bool) {
    tracing::debug!(
        target: "d3d12",
        frame,
        to = format_args!("{:#x}/{}", to.0, to.1),
        from = format_args!("{:#x}/{}", from.0, from.1),
        recorded,
        "traced copy"
    );
    if recorded && to.1 == 0 {
        crate::trace::touch(to.0, 0, "copied");
    }
}

#[cfg(test)]
mod tests {
    use windows::Win32::Graphics::Direct3D12::D3D12_TEXTURE_COPY_LOCATION;

    use super::{Location, compressed};

    /// A copy side has the PC's layout, and block-compressed formats are
    /// told apart.
    #[test]
    fn copy_sides() {
        assert_eq!(
            size_of::<Location>(),
            size_of::<D3D12_TEXTURE_COPY_LOCATION>()
        );
        assert_eq!(size_of::<Location>(), 48);
        assert!(compressed(71) && compressed(98) && !compressed(28));
    }

    /// A texture side's subresource is the union's low half, whatever the
    /// game left in the high half.
    #[test]
    fn subresources_ignore_the_high_half() {
        let side = Location {
            resource: 0x31d0_1a2e0,
            kind: 0,
            _padding: 0,
            offset: 0x13_0000_0005,
            footprint: [0; 5],
            _tail: 0,
        };
        assert_eq!(side.subresource(), 5);
    }
}
