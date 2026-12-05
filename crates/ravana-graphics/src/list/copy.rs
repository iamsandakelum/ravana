//! The title's copies on its lists, spec 06 3.14: `CopyBufferRegion`,
//! `CopyMemoryToMemoryX` and `CopyResource` of two buffers copy title
//! memory, on the card at their place in the list where spec 04 3.4 can,
//! else by the processor at submission in the order recorded together
//! with the refreshes; `CopyResource` of two textures, `CopyTextureRegion`
//! and their console forms copy textures on the card between their PC
//! copies, the source brought up to date from title memory first and the
//! destination marked written by the card. A copy between a texture and
//! a buffer is not done yet, said once.

use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_BOX, D3D12_TEXTURE_COPY_LOCATION, D3D12_TEXTURE_COPY_LOCATION_0,
    D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX, ID3D12Resource,
};

use super::host::HostList;
use super::object::{List, ListState};
use crate::object::Object;
use crate::resource::copies::{self, Ask, DEPTH_BEHIND, PcTexture};
use crate::resource::formats::{ResourceDescription, element, family};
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

/// Whether a copy between a texture and a buffer was said.
static FOOTPRINT_SAID: AtomicBool = AtomicBool::new(false);

/// Copies of a texture onto itself.
static SELF_COPIES: AtomicU64 = AtomicU64::new(0);

/// Runs `record` with the PC list of the list at `this`, as a title call;
/// nothing without a PC list.
///
/// # Safety
///
/// `this` is a live list.
unsafe fn recording(this: *mut c_void, record: impl FnOnce(&mut HostList)) {
    let list = unsafe { Object::<List>::state(this) };
    let mut fields = list.lock();
    let ListState { host, .. } = &mut *fields;
    if let Some(host) = host.as_mut() {
        host.title_call();
        host.title_write();
        record(host);
    }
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
    let record = |host: &mut HostList| match ranges {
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
    let record = |host: &mut HostList| {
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
/// wrote it, the destination brought up first too; the destination marked
/// written by the card and moved to copy destination. A texture copied
/// onto itself is counted, the first said, and nothing recorded.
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
    let _ = unsafe { copies::ask_upload(host, source.addr()) };
    if part && !to.is_written() {
        let _ = unsafe { copies::ask_upload(host, destination.addr()) };
    }
    to.mark_written();
    host.want(from, COPY_SOURCE);
    host.want(to, COPY_DEST);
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
    let record = |host: &mut HostList| {
        if let Some(((to, to_bytes), (from, from_bytes))) = buffers {
            super::placed::copy(host, to, from, to_bytes.min(from_bytes));
            return;
        }
        let Some((to, from)) = texture_pair(destination, source, false) else {
            return;
        };
        copy_textures(host, (&to, &from), (destination, source), false, |host| {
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

/// Where a copy reads subresource `index` of the copy `from`: the twin of
/// its depth plane, at the same index, when `from` is a depth copy with a
/// stencil plane whose twins this list wrote since it was last given them
/// and the index lies in its depth plane, as the pass draws that plane
/// only when the list closes; else `from` itself.
fn plane_source(from: Arc<PcTexture>, index: u32) -> (Arc<PcTexture>, u32) {
    let Some(plane) = from.plane().cloned() else {
        return (from, index);
    };
    let shape = unsafe { from.texture().GetDesc() };
    let planes = u32::from(shape.MipLevels) * u32::from(shape.DepthOrArraySize);
    if from.behind() & DEPTH_BEHIND != 0 && index < planes {
        (plane, index)
    } else {
        (from, index)
    }
}

/// `CopyTextureRegion(destination, x, y, z, source, region)`, list slot
/// 16: between two texture subresources on the card, at the title's
/// corner and box, between their PC copies, a plane of a depth-stencil
/// copy and a colour copy of its texels plane by plane, a depth plane its
/// twin is ahead of read from the twin; a side that is a placed footprint
/// is not done yet, said once.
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
    let record = |host: &mut HostList| {
        let (Some(to_at), Some(from_at)) = (to_at, from_at) else {
            return;
        };
        if to_at.kind != 0 || from_at.kind != 0 {
            if !FOOTPRINT_SAID.swap(true, Ordering::Relaxed) {
                tracing::warn!(target: "d3d12", "a copy between a texture and a buffer is not done yet");
            }
            return;
        }
        let pair = (
            std::ptr::with_exposed_provenance_mut::<c_void>(to_at.resource),
            std::ptr::with_exposed_provenance_mut::<c_void>(from_at.resource),
        );
        let Some((to, from)) = texture_pair(pair.0, pair.1, true) else {
            return;
        };
        let (Some(to_sub), Some(from_sub)) =
            (pc_subresource(&to_at, &to), pc_subresource(&from_at, &from))
        else {
            return;
        };
        let (from, from_sub) = plane_source(from, from_sub);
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
