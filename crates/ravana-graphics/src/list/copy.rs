//! The title's copies on its lists, spec 06 3.14: `CopyBufferRegion`,
//! `CopyMemoryToMemoryX` and `CopyResource` of two buffers copy title
//! memory, on the card at their place in the list where spec 04 3.4 can,
//! else by the processor at submission in the order recorded together
//! with the refreshes; `CopyResource` of two textures, `CopyTextureRegion`
//! and their console forms copy textures on the card between their PC
//! copies, the source brought up to date from title memory first and the
//! destination marked written by the card. A copy between a texture and
//! a buffer is not done yet, said once. The first 64 copies into a 2D
//! texture of one level and one 32-bit channel, such as the far depth a
//! frame keeps for the next, are told with their frame, so a play shows
//! whether one lands every frame.

use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_BOX, D3D12_PLACED_SUBRESOURCE_FOOTPRINT, D3D12_SUBRESOURCE_FOOTPRINT,
    D3D12_TEXTURE_COPY_LOCATION, D3D12_TEXTURE_COPY_LOCATION_0,
    D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT, D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
    ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;

use super::host::HostList;
use super::object::{List, ListState};
use crate::object::Object;
use crate::resource::copies::{self, Ask, PcTexture};
use crate::resource::formats::{ResourceDescription, TEXTURE_2D, element, family};
use crate::resource::objects::{buffer_memory_at, description_at};

/// The copy-destination state.
const COPY_DEST: u32 = 0x400;

/// The copy-source state.
const COPY_SOURCE: u32 = 0x800;

/// A copy location as the title gives it, 48 bytes: the resource, the
/// kind (0 a subresource, 1 a placed footprint) and, from byte 16, the
/// subresource index or the placed footprint.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Location {
    /// The title resource, as an address.
    pub resource: usize,
    /// 0 for a subresource, 1 for a placed footprint.
    pub kind: u32,
    /// Padding before the subresource or footprint.
    pub padding: u32,
    /// The subresource index in its low half, or the footprint's offset.
    pub first: u64,
    /// The footprint's format, width, height, depth and row pitch.
    pub footprint: [u32; 5],
    /// Padding to the end.
    pub tail: u32,
}

/// Whether a buffer copy outside its buffers was said.
static OUTSIDE_SAID: AtomicBool = AtomicBool::new(false);

/// Whether a copy with no PC copy on one side was said.
static UNCOPIED_SAID: AtomicBool = AtomicBool::new(false);

/// Whether a copy between texels of different sizes was said.
static SIZES_SAID: AtomicBool = AtomicBool::new(false);

/// Whether a copy between a texture and a buffer the host cannot place
/// was said.
static FOOTPRINT_SAID: AtomicBool = AtomicBool::new(false);

/// The alignment the host asks of a placed footprint's offset.
const PLACEMENT: u64 = 512;

/// The alignment the host asks of a placed footprint's row pitch.
const PITCH: u32 = 256;

/// Copies of a texture onto itself.
static SELF_COPIES: AtomicU64 = AtomicU64::new(0);

/// The copies told into a texture [`single_channel_plane`] names.
static PLANE_COPIES: AtomicU64 = AtomicU64::new(0);

/// How many copies into such a texture are told.
const PLANE_COPIES_TOLD: u64 = 64;

/// The typeless format of the family of one 32-bit channel.
const SINGLE_CHANNEL: u32 = 39;

/// Whether a texture of `description` is a 2D texture of one level, one
/// slice and one 32-bit channel, depth or float or integer: what the
/// title keeps a frame's far depth in for the next.
pub fn single_channel_plane(description: &ResourceDescription) -> bool {
    description.dimension == TEXTURE_2D
        && description.mips == 1
        && description.depth_or_array <= 1
        && family(description.format) == SINGLE_CHANNEL
}

/// Tells the copy by `method` from the title texture at `source` into the
/// one at `destination` where the destination is a texture
/// [`single_channel_plane`] names, with the frame it is recorded in, both
/// textures and the destination's size, the first
/// [`PLANE_COPIES_TOLD`] of them.
fn tell_plane_copy(method: &'static str, destination: usize, source: usize) {
    let Some(description) = (unsafe { description_at(destination) }) else {
        return;
    };
    if !single_channel_plane(&description)
        || PLANE_COPIES.fetch_add(1, Ordering::Relaxed) >= PLANE_COPIES_TOLD
    {
        return;
    }
    tracing::info!(
        target: "d3d12",
        method,
        frame = crate::queue::presents(),
        to = format_args!("{destination:#x}"),
        from = format_args!("{source:#x}"),
        width = description.width,
        height = description.height,
        format = description.format,
        "a texture copy into a one-level single-channel 32-bit texture"
    );
}

/// Runs `record` with the PC list of the list at `this`, as a title call;
/// nothing without a PC list; written down with `RAVANA_THIN`, what it
/// reads taken at the call.
///
/// # Safety
///
/// `this` is a live list.
pub(crate) unsafe fn recording(
    this: *mut c_void,
    record: impl FnOnce(&mut HostList) + Send + 'static,
) {
    let recorded = move |this: *mut c_void| {
        let list = unsafe { Object::<List>::state(this) };
        let mut fields = list.lock();
        let ListState { host, .. } = &mut *fields;
        if let Some(host) = host.as_mut() {
            host.title_call();
            host.title_write();
            record(host);
        }
    };
    unsafe { super::thin::write(this, recorded) };
}

/// The title memory of the buffer object at `resource`: its first address
/// and bytes; none for a texture or no resource of Ravana's.
fn buffer(resource: *mut c_void) -> Option<(u64, u64)> {
    unsafe { buffer_memory_at(resource.addr()) }
}

/// `CopyBufferRegion(destination, offset, source, offset, length)`, list
/// slot 15: both ranges inside their buffers' title memory, else dropped,
/// said once; then a title copy, on the card at its place where it can.
///
/// # Safety
///
/// `this` is a live list; the resources are null, live objects, or memory
/// that is no object of Ravana's.
pub unsafe extern "system" fn copy_buffer_region(
    this: *mut c_void,
    destination: *mut c_void,
    destination_offset: u64,
    source: *mut c_void,
    source_offset: u64,
    length: u64,
) {
    let inside = |resource: *mut c_void, offset: u64| {
        let (start, bytes) = buffer(resource)?;
        (offset.checked_add(length)? <= bytes).then(|| start + offset)
    };
    let ranges = inside(destination, destination_offset).zip(inside(source, source_offset));
    let record = move |host: &mut HostList| match ranges {
        Some((to, from)) => super::placed::copy(host, to, from, length),
        None => {
            if !OUTSIDE_SAID.swap(true, Ordering::Relaxed) {
                tracing::warn!(target: "d3d12", length, "a buffer copy outside its buffers is dropped");
            }
        }
    };
    unsafe { recording(this, record) };
}

/// `CopyMemoryToMemoryX(destination, source, length, flags)`, list slot
/// 60 (62 in the newer layout): a title copy, on the card at its place
/// where it can, when both addresses are given.
///
/// # Safety
///
/// `this` is a live list.
pub unsafe extern "system" fn copy_memory(
    this: *mut c_void,
    destination: u64,
    source: u64,
    length: u64,
    _flags: u32,
) {
    let record = move |host: &mut HostList| {
        if destination != 0 && source != 0 {
            super::placed::copy(host, destination, source, length);
        }
    };
    unsafe { recording(this, record) };
}

/// Whether a copy of one subresource between copies in the `to` and
/// `from` formats moves a plane of a depth format with a stencil plane and
/// a colour format of that plane's texels, which the host copies plane by
/// plane: a 32-bit float depth plane and a 32-bit family, or a stencil
/// plane and an 8-bit family.
fn plane_pair(to: u32, from: u32) -> bool {
    matches!(
        (family(to), family(from)),
        (19, 39 | 60) | (39 | 60, 19) | (44, 60) | (60, 44)
    )
}

/// The PC copies of the textures at `destination` and `source`, made when
/// missing, when their texels are the same size, or, for a copy of one
/// subresource when `planes`, a plane of a depth-stencil copy and a colour
/// copy of that plane's texels; none, said once, when either has none or
/// the sizes differ otherwise.
fn texture_pair(
    destination: *mut c_void,
    source: *mut c_void,
    planes: bool,
) -> Option<(Arc<PcTexture>, Arc<PcTexture>)> {
    let made = |resource: *mut c_void| unsafe { copies::copy_of(resource.addr(), Ask::Make) };
    let (Some((to, _)), Some((from, _))) = (made(destination), made(source)) else {
        if !UNCOPIED_SAID.swap(true, Ordering::Relaxed) {
            tracing::warn!(target: "d3d12", "a texture copy with no PC copy on a side is dropped");
        }
        return None;
    };
    let bytes = |copy: &PcTexture| element(copy.format()).map(|(bytes, _)| bytes);
    if bytes(&to) != bytes(&from) && !(planes && plane_pair(to.format(), from.format())) {
        if !SIZES_SAID.swap(true, Ordering::Relaxed) {
            tracing::warn!(target: "d3d12", to = to.format(), from = from.format(), "a copy between texels of different sizes is dropped");
        }
        return None;
    }
    Some((to, from))
}

/// Records into `host` the copy `copy` between the PC copies `to` and
/// `from` of the title textures `destination` and `source`: the source
/// brought up to date from title memory and moved to copy source; when
/// the copy covers only `part` of the destination and the card never
/// wrote it, the destination brought up first too, or, never filled from
/// title memory and not used by the list yet, filled with zeros in the
/// list, as the spec copies over such a texture, whose title memory holds
/// nothing the card made; the destination marked written by the card and
/// moved to copy destination. A texture copied onto itself is counted,
/// the first said, and nothing recorded. The card's clock is stamped for
/// the title's copies first, with card times on.
fn copy_textures(
    host: &mut HostList,
    (to, from): (&Arc<PcTexture>, &Arc<PcTexture>),
    (destination, source): (*mut c_void, *mut c_void),
    part: bool,
    copy: impl FnOnce(&HostList),
) {
    if Arc::ptr_eq(to, from) {
        if SELF_COPIES.fetch_add(1, Ordering::Relaxed) == 0 {
            tracing::info!(target: "d3d12", "a texture is copied onto itself; nothing is recorded");
        }
        return;
    }
    host.time_title(crate::output::card_times::TITLE_COPIES);
    let _ = unsafe { copies::ask_upload(host, source.addr()) };
    let first = part && !to.is_written();
    let zeros = first && !to.filled() && host.state_of(to).is_none();
    if first && !zeros {
        let _ = unsafe { copies::ask_upload(host, destination.addr()) };
    }
    to.mark_written();
    host.want(from, COPY_SOURCE);
    host.want(to, COPY_DEST);
    if zeros {
        copies::record_zeros(host, to);
    }
    copy(host);
}

/// `CopyResource(destination, source)`, list slot 17: two buffers copied
/// as a title copy, the shorter length, on the card at its place where it
/// can; two textures copied on the card between their PC copies.
///
/// # Safety
///
/// `this` is a live list; the resources are null, live objects, or memory
/// that is no object of Ravana's.
pub unsafe extern "system" fn copy_resource(
    this: *mut c_void,
    destination: *mut c_void,
    source: *mut c_void,
) {
    let buffers = buffer(destination).zip(buffer(source));
    let named = (destination.expose_provenance(), source.expose_provenance());
    let record = move |host: &mut HostList| {
        if let Some(((to, to_bytes), (from, from_bytes))) = buffers {
            super::placed::copy(host, to, from, to_bytes.min(from_bytes));
            return;
        }
        let pair = (
            std::ptr::with_exposed_provenance_mut::<c_void>(named.0),
            std::ptr::with_exposed_provenance_mut::<c_void>(named.1),
        );
        tell_plane_copy("CopyResource", named.0, named.1);
        let Some((to, from)) = texture_pair(pair.0, pair.1, false) else {
            return;
        };
        copy_textures(host, (&to, &from), pair, false, |host| {
            unsafe { host.list().CopyResource(to.texture(), from.texture()) };
        });
    };
    unsafe { recording(this, record) };
}

/// `CopyResourceX(destination, source, flags)`, list slot 84 (86 in the
/// newer layout): as [`copy_resource`].
///
/// # Safety
///
/// As [`copy_resource`].
pub unsafe extern "system" fn copy_resource_x(
    this: *mut c_void,
    destination: *mut c_void,
    source: *mut c_void,
    _flags: u32,
) {
    unsafe { copy_resource(this, destination, source) };
}

/// The levels of a texture of `description`: those it gives, the whole
/// chain for 0.
fn levels(description: &ResourceDescription) -> u32 {
    if description.mips > 0 {
        return u32::from(description.mips);
    }
    let side = description.width.max(u64::from(description.height)).max(1);
    64 - side.leading_zeros()
}

/// The PC subresource of title subresource `index` of a texture of
/// `levels` levels whose copy `copy` starts at its title level `base`;
/// none for a level the copy has not.
pub fn host_index(index: u32, levels: u32, base: u32) -> Option<u32> {
    let levels = levels.max(1);
    let (level, rest) = (index % levels, index / levels);
    let level = level.checked_sub(base)?;
    Some(level + rest * levels.checked_sub(base)?)
}

/// The location of subresource `index` of `texture`; it holds no reference
/// of its own to the texture.
fn subresource(texture: &ID3D12Resource, index: u32) -> D3D12_TEXTURE_COPY_LOCATION {
    D3D12_TEXTURE_COPY_LOCATION {
        pResource: unsafe {
            std::mem::transmute_copy::<ID3D12Resource, ManuallyDrop<Option<ID3D12Resource>>>(
                texture,
            )
        },
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            SubresourceIndex: index,
        },
    }
}

/// The PC subresource of the title subresource `at` names in its PC copy
/// `copy`.
fn pc_subresource(at: &Location, copy: &PcTexture) -> Option<u32> {
    let description = unsafe { description_at(at.resource) }?;
    let index = u32::try_from(at.first & u64::from(u32::MAX)).ok()?;
    host_index(index, levels(&description), copy.base())
}

/// `CopyTextureRegion(destination, x, y, z, source, region)`, list slot
/// 16: between two texture subresources on the card, at the title's
/// corner and box, between their PC copies, a plane of a depth-stencil
/// copy and a colour copy of its texels plane by plane, a depth copy
/// whose twins this list wrote given them first; between a subresource
/// and a placed
/// footprint of a title buffer through the buffer's copy on the card, as
/// `footprint_copy` says, a footprint the host cannot place dropped, said
/// once.
///
/// # Safety
///
/// `this` is a live list; the locations are null or readable locations
/// naming live objects or memory that is no object of Ravana's; `region`
/// is null or a box.
pub unsafe extern "system" fn copy_texture_region(
    this: *mut c_void,
    destination: *const Location,
    x: u32,
    y: u32,
    z: u32,
    source: *const Location,
    region: *const D3D12_BOX,
) {
    let read = |at: *const Location| (!at.is_null()).then(|| unsafe { at.read_unaligned() });
    let (to_at, from_at) = (read(destination), read(source));
    let region = (!region.is_null()).then(|| unsafe { region.read_unaligned() });
    let record = move |host: &mut HostList| {
        let (Some(to_at), Some(from_at)) = (to_at, from_at) else {
            return;
        };
        if to_at.kind != 0 || from_at.kind != 0 {
            if !footprint_copy(host, (&to_at, &from_at), (x, y, z), region.as_ref())
                && !FOOTPRINT_SAID.swap(true, Ordering::Relaxed)
            {
                tracing::warn!(target: "d3d12", to = to_at.kind, from = from_at.kind, "a copy between a texture and a buffer the host cannot place is dropped");
            }
            return;
        }
        let pair = (
            std::ptr::with_exposed_provenance_mut::<c_void>(to_at.resource),
            std::ptr::with_exposed_provenance_mut::<c_void>(from_at.resource),
        );
        tell_plane_copy("CopyTextureRegion", to_at.resource, from_at.resource);
        let Some((to, from)) = texture_pair(pair.0, pair.1, true) else {
            return;
        };
        let (Some(to_sub), Some(from_sub)) =
            (pc_subresource(&to_at, &to), pc_subresource(&from_at, &from))
        else {
            return;
        };
        copy_textures(host, (&to, &from), pair, true, |host| {
            let (target, origin) = (
                subresource(to.texture(), to_sub),
                subresource(from.texture(), from_sub),
            );
            let boxed = region.as_ref().map(std::ptr::from_ref);
            unsafe {
                host.list()
                    .CopyTextureRegion(&raw const target, x, y, z, &raw const origin, boxed);
            }
        });
    };
    unsafe { recording(this, record) };
}

/// The bytes of title memory the placed footprint at `at` covers from its
/// offset: its rows of blocks, each a row pitch apart, over its depth, the
/// last row as long as its blocks; none for a format of unknown size or a
/// footprint of no texels.
fn footprint_bytes(at: &Location) -> Option<u64> {
    let [format, width, height, depth, pitch] = at.footprint;
    let (bytes, side) = element(crate::resource::formats::pc_format(format))?;
    let side = u32::try_from(side).ok()?.max(1);
    let (columns, rows) = (width.div_ceil(side), height.div_ceil(side));
    if columns == 0 || rows == 0 || depth == 0 {
        return None;
    }
    let row = u64::from(columns).checked_mul(bytes)?;
    let rows_in_all = u64::from(rows).checked_mul(u64::from(depth))?;
    u64::from(pitch)
        .checked_mul(rows_in_all - 1)?
        .checked_add(row)
}

/// A copy between a texture subresource and a placed footprint of a
/// title buffer, recorded into `host`, spec 06's copies at their plainest:
/// the footprint taken in the card's copy of the buffer's title memory,
/// whose bytes there are brought up to date first; a footprint read into
/// the texture's copy, which is marked written by the card, or the texture
/// written into the footprint, those bytes declared written by the list so
/// that they come back to title memory once it has run, a buffer object
/// there taken out of its class first. False, recording
/// nothing, for two footprints or two subresources, a footprint outside
/// its buffer, of a format of unknown size, off the host's 512-byte
/// placement or 256-byte row pitch, or a side without a copy. The card's
/// clock is stamped for the title's copies first, with card times on.
fn footprint_copy(
    host: &mut HostList,
    (to_at, from_at): (&Location, &Location),
    (x, y, z): (u32, u32, u32),
    region: Option<&D3D12_BOX>,
) -> bool {
    let into_texture = match (to_at.kind, from_at.kind) {
        (0, 1) => true,
        (1, 0) => false,
        _ => return false,
    };
    let (texture_at, rows_at) = if into_texture {
        (to_at, from_at)
    } else {
        (from_at, to_at)
    };
    let Some(running) = crate::host::made() else {
        return false;
    };
    let Some((memory, width)) = (unsafe { buffer_memory_at(rows_at.resource) }) else {
        return false;
    };
    let Some(bytes) = footprint_bytes(rows_at) else {
        return false;
    };
    let start = memory.saturating_add(rows_at.first);
    if rows_at.first.saturating_add(bytes) > width || rows_at.footprint[4] % PITCH != 0 {
        return false;
    }
    if !into_texture {
        crate::memory::uploaded::destination(start, bytes);
    }
    let Some(memory_copy) = crate::memory::table::find(running, start, bytes) else {
        return false;
    };
    let offset = memory_copy.shader_buffer().at + start.saturating_sub(memory_copy.range().0);
    if offset % PLACEMENT != 0 {
        return false;
    }
    let object = std::ptr::with_exposed_provenance_mut::<c_void>(texture_at.resource);
    let Some((texture, _)) = (unsafe { copies::copy_of(object.addr(), Ask::Make) }) else {
        return false;
    };
    let Some(index) = pc_subresource(texture_at, &texture) else {
        return false;
    };
    host.time_title(crate::output::card_times::TITLE_COPIES);
    host.refresh(&memory_copy, start, bytes);
    if into_texture {
        let _ = unsafe { copies::ask_upload(host, object.addr()) };
        texture.mark_written();
        host.want(&texture, COPY_DEST);
    } else {
        let _ = unsafe { copies::ask_upload(host, object.addr()) };
        host.want(&texture, COPY_SOURCE);
    }
    let [_, width, height, depth, pitch] = rows_at.footprint;
    let placed = D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
        Offset: offset,
        Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
            Format: DXGI_FORMAT(texture.format().cast_signed()),
            Width: width,
            Height: height,
            Depth: depth,
            RowPitch: pitch,
        },
    };
    let rows = D3D12_TEXTURE_COPY_LOCATION {
        pResource: ManuallyDrop::new(Some(memory_copy.shader_buffer().resource.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            PlacedFootprint: placed,
        },
    };
    let level = subresource(texture.texture(), index);
    let (target, origin) = if into_texture {
        (&level, &rows)
    } else {
        (&rows, &level)
    };
    let commands = host.list();
    super::barrier::everything(running.device(), commands);
    let boxed = region.map(std::ptr::from_ref);
    unsafe {
        commands.CopyTextureRegion(
            std::ptr::from_ref(target),
            x,
            y,
            z,
            std::ptr::from_ref(origin),
            boxed,
        );
    }
    super::barrier::everything(running.device(), commands);
    drop(ManuallyDrop::into_inner(rows.pResource));
    if !into_texture {
        host.declare_written(&memory_copy, start, bytes);
    }
    true
}

/// `CopyTextureRegionX(destination, x, y, z, source, region, flags)`, list
/// slot 83 (85 in the newer layout): as [`copy_texture_region`].
///
/// # Safety
///
/// As [`copy_texture_region`].
pub unsafe extern "system" fn copy_texture_region_x(
    this: *mut c_void,
    destination: *const Location,
    x: u32,
    y: u32,
    z: u32,
    source: *const Location,
    region: *const D3D12_BOX,
    _flags: u32,
) {
    unsafe { copy_texture_region(this, destination, x, y, z, source, region) };
}
