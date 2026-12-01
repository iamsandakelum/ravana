//! The game's barriers on the PC. Enhanced barriers have the PC's layout
//! and go across one to one: buffer barriers become global barriers, since
//! translated programs reach every buffer through the memory windows;
//! texture barriers name the PC texture behind the game's; global barriers
//! keep only what the PC allows in them. The older barriers and the
//! console's pipe syncs become enhanced barriers first.
//!
//! The PC refuses a whole list at its close for one barrier it does not
//! take, so each new form of barrier is tried once on a list of its own,
//! with a stand-in resource like the real one, and a form the PC refuses
//! is replaced by one it takes: a full barrier for global and buffer
//! barriers, and for texture barriers the accesses each layout has.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_BARRIER_ACCESS, D3D12_BARRIER_ACCESS_COMMON, D3D12_BARRIER_ACCESS_NO_ACCESS,
    D3D12_BARRIER_GROUP, D3D12_BARRIER_GROUP_0, D3D12_BARRIER_LAYOUT,
    D3D12_BARRIER_SUBRESOURCE_RANGE, D3D12_BARRIER_SYNC, D3D12_BARRIER_SYNC_ALL,
    D3D12_BARRIER_SYNC_NONE, D3D12_BARRIER_TYPE_TEXTURE, D3D12_CLEAR_VALUE,
    D3D12_COMMAND_LIST_FLAG_NONE, D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES,
    D3D12_HEAP_TYPE_DEFAULT, D3D12_PLACED_SUBRESOURCE_FOOTPRINT, D3D12_RESOURCE_DESC,
    D3D12_RESOURCE_DESC1, D3D12_RESOURCE_DIMENSION_TEXTURE2D, D3D12_RESOURCE_DIMENSION_TEXTURE3D,
    D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL, D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
    D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_FLAGS, D3D12_TEXTURE_BARRIER,
    D3D12_TEXTURE_BARRIER_FLAGS, D3D12_TEXTURE_COPY_LOCATION, D3D12_TEXTURE_COPY_LOCATION_0,
    D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT, D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
    ID3D12CommandAllocator, ID3D12Device4, ID3D12Device10, ID3D12GraphicsCommandList7,
    ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_SAMPLE_DESC};
use windows::core::Interface;

use super::Recorder;
use crate::pool::Kind;
use crate::texture::{HostTexture, Twins};

/// The sync bits the PC knows.
const SYNC_MASK: u32 = 0x8180_FFFF;

/// The access bits the PC knows.
const ACCESS_MASK: u32 = 0x8001_FFFF;

/// Access to buffers through views that translated programs make through
/// the memory windows instead: constant and shader-resource reads.
const VIEW_READS: u32 = 0x2 | 0x80;

/// Unordered access.
const UNORDERED: u32 = 0x10;

/// Copies' reads and writes.
const COPIES: u32 = 0x400 | 0x800;

/// Shader reads of textures.
const SHADER_READS: u32 = 0x80;

/// The highest texture layout the PC has.
const LAST_LAYOUT: u32 = 30;

/// Legacy split barrier flags: the first half, which only starts it.
const BEGIN_ONLY: u32 = 1;

/// The accesses global barriers may name on each kind of queue: buffer
/// accesses only, and only copies on copy queues.
const fn global_accesses(kind: Kind) -> u32 {
    match kind {
        Kind::Direct => 0x1 | 0x2 | 0x4 | 0x10 | 0x80 | 0x100 | 0x200 | COPIES,
        Kind::Compute => 0x2 | 0x10 | 0x80 | 0x200 | COPIES,
        Kind::Copy => COPIES,
    }
}

/// Barrier group types.
mod group {
    /// Global barriers.
    pub(super) const GLOBAL: u32 = 0;
    /// Texture barriers.
    pub(super) const TEXTURE: u32 = 1;
    /// Buffer barriers.
    pub(super) const BUFFER: u32 = 2;
}

/// Barriers whose form the PC refused, replaced, and dropped, and the
/// game's texture barriers from the undefined layout and those
/// discarding, since the last count.
static REPLACED: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// Copies between depth textures and their colour twins since the last
/// count.
static TWIN_COPIES: AtomicU64 = AtomicU64::new(0);

/// The copy sync.
const COPY_SYNC: u32 = 0x200;

/// The accesses of render targets, depth buffers and resolves, which global
/// barriers cannot name.
const TARGET_ACCESSES: u32 = 0x8 | 0x20 | 0x40 | 0x1000 | 0x2000;

/// Depth and stencil tests and writes.
const DEPTH_SYNC: u32 = 0x20;

/// Pixel shading.
const PIXEL_SYNC: u32 = 0x10;

/// Writes to a depth texture.
const DEPTH_WRITE: u32 = 0x20;

/// Shader reads.
const SHADER_READ: u32 = 0x80;

/// Whether PC layout `layout` is one of unordered access.
const fn unordered(layout: u32) -> bool {
    matches!(layout, 3 | 20 | 26)
}

/// Records into `list` the copy of the stencil plane of depth texture
/// `depth` into its twin `twin` (`into_twin`), or of the twin into the
/// plane, through buffer `through`: every level and slice of the plane
/// into the buffer, laid out as the PC lays the plane out for copies, then
/// from the buffer into the other side, after any copy out of the buffer
/// recorded before. The depth texture is in the copy layout of its side.
fn copy_stencil(
    list: &ID3D12GraphicsCommandList7,
    depth: &ID3D12Resource,
    twin: &ID3D12Resource,
    through: &ID3D12Resource,
    into_twin: bool,
) {
    let Some(host) = crate::host::host() else {
        return;
    };
    let desc: D3D12_RESOURCE_DESC = unsafe { depth.GetDesc() };
    let planes = u32::from(desc.MipLevels.max(1)) * u32::from(desc.DepthOrArraySize.max(1));
    let mut footprints =
        vec![D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default(); usize::try_from(planes).unwrap_or(0)];
    unsafe {
        host.device().GetCopyableFootprints(
            &raw const desc,
            planes,
            planes,
            0,
            Some(footprints.as_mut_ptr()),
            None,
            None,
            None,
        );
    }
    let (from, from_first, to, to_first) = if into_twin {
        (depth, planes, twin, 0)
    } else {
        (twin, 0, depth, planes)
    };
    let subresource = |resource: &ID3D12Resource, index: u32| D3D12_TEXTURE_COPY_LOCATION {
        pResource: ManuallyDrop::new(Some(resource.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            SubresourceIndex: index,
        },
    };
    let placed = |footprint: &D3D12_PLACED_SUBRESOURCE_FOOTPRINT| D3D12_TEXTURE_COPY_LOCATION {
        pResource: ManuallyDrop::new(Some(through.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            PlacedFootprint: *footprint,
        },
    };
    let copy = |destination: D3D12_TEXTURE_COPY_LOCATION, source: D3D12_TEXTURE_COPY_LOCATION| {
        unsafe { list.CopyTextureRegion(&raw const destination, 0, 0, 0, &raw const source, None) };
        drop(ManuallyDrop::into_inner(destination.pResource));
        drop(ManuallyDrop::into_inner(source.pResource));
    };
    record_global(
        list,
        Global {
            sync: [COPY_SYNC, COPY_SYNC],
            access: [0x800, 0x400],
        },
    );
    for (index, footprint) in (0..planes).zip(&footprints) {
        copy(placed(footprint), subresource(from, from_first + index));
    }
    record_global(
        list,
        Global {
            sync: [COPY_SYNC, COPY_SYNC],
            access: [0x400, 0x800],
        },
    );
    for (index, footprint) in (0..planes).zip(&footprints) {
        copy(subresource(to, to_first + index), placed(footprint));
    }
}

/// Records into `list` a copy of subresources `range` of PC texture `from`
/// into the same subresources of `to`, which has the same shape.
fn copy_sides(
    list: &ID3D12GraphicsCommandList7,
    from: &ID3D12Resource,
    to: &ID3D12Resource,
    range: D3D12_BARRIER_SUBRESOURCE_RANGE,
) {
    if range.IndexOrFirstMipLevel == u32::MAX {
        unsafe { list.CopyResource(to, from) };
        return;
    }
    let desc: D3D12_RESOURCE_DESC = unsafe { from.GetDesc() };
    let levels = u32::from(desc.MipLevels.max(1));
    let indices: Vec<u32> = if range.NumMipLevels == 0 {
        vec![range.IndexOrFirstMipLevel]
    } else {
        (range.FirstArraySlice..range.FirstArraySlice + range.NumArraySlices.max(1))
            .flat_map(|slice| {
                (range.IndexOrFirstMipLevel..range.IndexOrFirstMipLevel + range.NumMipLevels)
                    .map(move |level| level + slice * levels)
            })
            .collect()
    };
    for index in indices {
        let side = |resource: &ID3D12Resource| D3D12_TEXTURE_COPY_LOCATION {
            pResource: ManuallyDrop::new(Some(resource.clone())),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                SubresourceIndex: index,
            },
        };
        let (destination, source) = (side(to), side(from));
        unsafe { list.CopyTextureRegion(&raw const destination, 0, 0, 0, &raw const source, None) };
        drop(ManuallyDrop::into_inner(destination.pResource));
        drop(ManuallyDrop::into_inner(source.pResource));
    }
}

/// Copies between depth textures and their colour twins since the last
/// count.
pub(crate) fn twin_copies() -> u64 {
    TWIN_COPIES.swap(0, Ordering::Relaxed)
}

/// A group of barriers, as the game passes it.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub(crate) struct Group {
    /// Global, texture or buffer barriers.
    kind: u32,
    /// How many.
    count: u32,
    /// The barriers.
    barriers: u64,
}

/// A global barrier: syncs and accesses before and after.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
struct Global {
    /// Sync before and after.
    sync: [u32; 2],
    /// Access before and after.
    access: [u32; 2],
}

/// A texture barrier, as the game passes it.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
struct Texture {
    /// Sync before and after.
    sync: [u32; 2],
    /// Access before and after.
    access: [u32; 2],
    /// Layout before and after.
    layout: [u32; 2],
    /// The console resource.
    resource: u64,
    /// First level or subresource index, levels, first slice, slices,
    /// first plane, planes.
    subresources: [u32; 6],
    /// Flags: 1 discards.
    flags: u32,
    /// Padding to 64 bytes.
    _padding: u32,
}

/// A buffer barrier, as the game passes it.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
struct Buffer {
    /// Sync before and after.
    sync: [u32; 2],
    /// Access before and after.
    access: [u32; 2],
    /// The console resource.
    resource: u64,
    /// First byte.
    offset: u64,
    /// Bytes.
    size: u64,
}

/// A legacy barrier, as the game passes it.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub(crate) struct Legacy {
    /// Transition 0, aliasing 1, unordered access 2.
    kind: u32,
    /// Split flags.
    flags: u32,
    /// The resource, or the resource before for aliasing.
    resource: u64,
    /// The subresource and the states before and after; for aliasing, the
    /// resource after.
    rest: [u32; 4],
}

/// What makes a texture barrier valid or not on the PC beyond its own
/// fields: the texture's kind, as bits of [`class`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct Class(u8);

/// The bits of a texture's class.
mod class {
    /// Render targets allowed.
    pub(super) const TARGET: u8 = 1;
    /// Depth allowed.
    pub(super) const DEPTH: u8 = 2;
    /// Unordered access allowed.
    pub(super) const UNORDERED: u8 = 4;
    /// Multisampled.
    pub(super) const SAMPLES: u8 = 8;
    /// Three-dimensional.
    pub(super) const VOLUME: u8 = 16;
}

impl Class {
    /// Whether it has `bit`.
    const fn has(self, bit: u8) -> bool {
        self.0 & bit != 0
    }
}

/// One form of barrier, as the cache of what the PC takes knows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct Form {
    /// The kind of queue.
    kind: u8,
    /// Syncs and accesses.
    global: Global,
    /// Layouts, flags and the texture's class, for texture barriers.
    texture: Option<([u32; 2], u32, Class)>,
}

/// What tries forms on lists of their own: a list per kind of queue and
/// stand-in textures per class.
#[derive(Debug, Default)]
struct Trials {
    /// Forms tried and whether the PC took them.
    taken: HashMap<Form, bool>,
    /// An allocator and a list per kind of queue.
    lists: HashMap<u8, (ID3D12CommandAllocator, ID3D12GraphicsCommandList7)>,
    /// Stand-in textures per class.
    textures: HashMap<Class, Option<ID3D12Resource>>,
}

/// The cache of forms tried.
static TRIALS: Mutex<Option<Trials>> = Mutex::new(None);

/// The cache, locked.
fn trials() -> MutexGuard<'static, Option<Trials>> {
    TRIALS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The kind of queue's number in forms.
const fn kind_number(kind: Kind) -> u8 {
    match kind {
        Kind::Direct => 0,
        Kind::Compute => 1,
        Kind::Copy => 2,
    }
}

/// A texture of `class`, small, to try barriers on.
fn stand_in(class: Class) -> Option<ID3D12Resource> {
    let device: ID3D12Device10 = crate::host::host()?.device().cast().ok()?;
    let mut flags = 0;
    if class.has(class::TARGET) {
        flags |= D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET.0;
    }
    if class.has(class::DEPTH) {
        flags |= D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL.0;
    }
    if class.has(class::UNORDERED) && !class.has(class::SAMPLES) {
        flags |= D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS.0;
    }
    let format = if class.has(class::DEPTH) { 40 } else { 28 };
    let desc = D3D12_RESOURCE_DESC1 {
        Dimension: if class.has(class::VOLUME) {
            D3D12_RESOURCE_DIMENSION_TEXTURE3D
        } else {
            D3D12_RESOURCE_DIMENSION_TEXTURE2D
        },
        Width: 8,
        Height: 8,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT(format),
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: if class.has(class::SAMPLES) { 4 } else { 1 },
            Quality: 0,
        },
        Flags: D3D12_RESOURCE_FLAGS(flags),
        ..Default::default()
    };
    let properties = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_DEFAULT,
        ..Default::default()
    };
    let mut resource: Option<ID3D12Resource> = None;
    unsafe {
        device.CreateCommittedResource3(
            &raw const properties,
            D3D12_HEAP_FLAG_NONE,
            &raw const desc,
            D3D12_BARRIER_LAYOUT(0),
            None::<*const D3D12_CLEAR_VALUE>,
            None,
            None,
            &raw mut resource,
        )
    }
    .ok()?;
    resource
}

/// Whether the PC takes a global barrier `global` on a list of `kind`, or
/// a texture barrier when `texture` gives its layouts, flags and texture.
fn takes(kind: Kind, global: Global, texture: Option<([u32; 2], u32, Class)>) -> bool {
    let form = Form {
        kind: kind_number(kind),
        global,
        texture,
    };
    let mut guard = trials();
    let trials = guard.get_or_insert_with(Trials::default);
    if let Some(&taken) = trials.taken.get(&form) {
        return taken;
    }
    let taken = try_form(trials, kind, form).unwrap_or(false);
    trials.taken.insert(form, taken);
    if !taken {
        tracing::debug!(target: "d3d12", ?form, "a form of barrier the PC does not take");
    }
    taken
}

/// Tries `form` on a list of its own; whether it closes, or `None` when
/// there is no list or stand-in to try it on.
fn try_form(trials: &mut Trials, kind: Kind, form: Form) -> Option<bool> {
    if let Entry::Vacant(vacant) = trials.lists.entry(form.kind) {
        let device = crate::host::host()?.device();
        let allocator: ID3D12CommandAllocator =
            unsafe { device.CreateCommandAllocator(kind.list_type()) }.ok()?;
        let device4: ID3D12Device4 = device.cast().ok()?;
        let list: ID3D12GraphicsCommandList7 = unsafe {
            device4.CreateCommandList1(0, kind.list_type(), D3D12_COMMAND_LIST_FLAG_NONE)
        }
        .ok()?;
        vacant.insert((allocator, list));
    }
    let resource = match form.texture {
        Some((_, _, class)) => Some(
            trials
                .textures
                .entry(class)
                .or_insert_with(|| stand_in(class))
                .clone()?,
        ),
        None => None,
    };
    let (allocator, list) = trials.lists.get(&form.kind)?;
    unsafe { allocator.Reset() }.ok()?;
    unsafe { list.Reset(allocator, None) }.ok()?;
    match (form.texture, resource) {
        (Some((layout, flags, _)), Some(resource)) => {
            let all = D3D12_BARRIER_SUBRESOURCE_RANGE {
                IndexOrFirstMipLevel: u32::MAX,
                ..Default::default()
            };
            record_texture(list, form.global, layout, flags, &resource, all);
        }
        _ => record_global(list, form.global),
    }
    let closed = unsafe { list.Close() }.is_ok();
    if !closed {
        trials.lists.remove(&form.kind);
    }
    Some(closed)
}

/// Records global barrier `global` into `list`.
fn record_global(list: &ID3D12GraphicsCommandList7, global: Global) {
    crate::barrier::global(
        list,
        (
            D3D12_BARRIER_SYNC(global.sync[0].cast_signed()),
            D3D12_BARRIER_SYNC(global.sync[1].cast_signed()),
        ),
        (
            D3D12_BARRIER_ACCESS(global.access[0].cast_signed()),
            D3D12_BARRIER_ACCESS(global.access[1].cast_signed()),
        ),
    );
}

/// Records a texture barrier on `resource` with `global`'s syncs and
/// accesses, `layout` and `flags`, over `subresources`.
fn record_texture(
    list: &ID3D12GraphicsCommandList7,
    global: Global,
    layout: [u32; 2],
    flags: u32,
    resource: &ID3D12Resource,
    subresources: D3D12_BARRIER_SUBRESOURCE_RANGE,
) {
    let barrier = D3D12_TEXTURE_BARRIER {
        SyncBefore: D3D12_BARRIER_SYNC(global.sync[0].cast_signed()),
        SyncAfter: D3D12_BARRIER_SYNC(global.sync[1].cast_signed()),
        AccessBefore: D3D12_BARRIER_ACCESS(global.access[0].cast_signed()),
        AccessAfter: D3D12_BARRIER_ACCESS(global.access[1].cast_signed()),
        LayoutBefore: D3D12_BARRIER_LAYOUT(layout[0].cast_signed()),
        LayoutAfter: D3D12_BARRIER_LAYOUT(layout[1].cast_signed()),
        pResource: ManuallyDrop::new(Some(resource.clone())),
        Subresources: subresources,
        Flags: D3D12_TEXTURE_BARRIER_FLAGS(flags.cast_signed()),
    };
    let group = D3D12_BARRIER_GROUP {
        Type: D3D12_BARRIER_TYPE_TEXTURE,
        NumBarriers: 1,
        Anonymous: D3D12_BARRIER_GROUP_0 {
            pTextureBarriers: &raw const barrier,
        },
    };
    unsafe { list.Barrier(&[group]) };
    drop(ManuallyDrop::into_inner(barrier.pResource));
}

/// Records into `list` a barrier moving all of PC texture `resource` from
/// `before` to `after`, each a sync, an access and a layout; a texture of
/// simultaneous access stays in the common layout and takes a global
/// barrier of the syncs alone.
pub(super) fn texture_transition(
    list: &ID3D12GraphicsCommandList7,
    resource: &ID3D12Resource,
    before: (u32, u32, u32),
    after: (u32, u32, u32),
) {
    let desc: D3D12_RESOURCE_DESC = unsafe { resource.GetDesc() };
    if crate::texture::simultaneous(desc.Flags.0.cast_unsigned()) {
        record_global(
            list,
            Global {
                sync: [before.0, after.0],
                access: [D3D12_BARRIER_ACCESS_COMMON.0.cast_unsigned(); 2],
            },
        );
        return;
    }
    let all = D3D12_BARRIER_SUBRESOURCE_RANGE {
        IndexOrFirstMipLevel: u32::MAX,
        ..Default::default()
    };
    let global = Global {
        sync: [before.0, after.0],
        access: [before.1, after.1],
    };
    record_texture(list, global, [before.2, after.2], 0, resource, all);
}

/// Records into `list` the full barrier: everything before done and seen
/// by everything after.
pub(super) fn full_barrier(list: &ID3D12GraphicsCommandList7) {
    record_global(list, FULL);
}

/// Records into `list` the barrier an indirect call's arguments need:
/// everything before it done, and its shader and copy writes seen by the
/// fetch of the arguments.
pub(super) fn indirect_barrier(list: &ID3D12GraphicsCommandList7) {
    record_global(list, BEFORE_INDIRECT);
}

/// The barrier before an indirect call: the console's command processor
/// reads arguments the work before wrote, while the PC fetches them apart
/// from the shaders' caches and needs a barrier naming that fetch.
const BEFORE_INDIRECT: Global = Global {
    sync: [D3D12_BARRIER_SYNC_ALL.0.cast_unsigned(), EXECUTE_INDIRECT],
    access: [UNORDERED | COPY_WRITES, INDIRECT_ARGUMENTS],
};

/// The sync of indirect calls' argument fetches.
const EXECUTE_INDIRECT: u32 = 0x800;

/// The access of indirect calls' argument fetches.
const INDIRECT_ARGUMENTS: u32 = 0x200;

/// The access of copies' writes.
const COPY_WRITES: u32 = 0x400;

/// The full barrier every queue takes: everything before done and seen by
/// everything after.
const FULL: Global = Global {
    sync: [D3D12_BARRIER_SYNC_ALL.0.cast_unsigned(); 2],
    access: [D3D12_BARRIER_ACCESS_COMMON.0.cast_unsigned(); 2],
};

/// The PC layout of the game's layout `layout`: the same where the PC has
/// it, else the common layout. The console has layouts of its own the PC
/// lacks, such as the one its front buffers are presented in; each is
/// logged the first time.
pub(crate) fn pc_layout(layout: u32) -> u32 {
    static NOTED: AtomicU64 = AtomicU64::new(0);
    if layout <= LAST_LAYOUT || layout == u32::MAX {
        return layout;
    }
    let bit = 1_u64 << (layout - LAST_LAYOUT - 1).min(63);
    if NOTED.fetch_or(bit, Ordering::Relaxed) & bit == 0 {
        tracing::info!(target: "d3d12", layout, "the game uses a texture layout the PC does not have; it is taken as the common layout");
    }
    0
}

/// The PC layout a texture the game makes in its layout `layout` starts
/// in: the undefined layout starts as the common one.
pub(crate) fn initial_layout(layout: u32) -> u32 {
    match pc_layout(layout) {
        u32::MAX => 0,
        pc => pc,
    }
}

/// The PC layout a texture the game makes in legacy state `state` starts
/// in.
pub(crate) const fn layout_of_state(state: u32) -> u32 {
    texture_side(state).1
}

/// The texture accesses PC layout `layout` allows beyond its own.
const fn layout_allows(layout: u32) -> u32 {
    match layout {
        0 | 18 | 24 => SHADER_READS | COPIES,
        1 | 19 | 25 => SHADER_READS | 0x800,
        4 => 0x20 | 0x40,
        5 => 0x40 | SHADER_READS,
        _ => layout_access(layout),
    }
}

/// The texture accesses legacy state `state` stands for, bit by bit.
const fn state_access(state: u32) -> u32 {
    let pairs: [(u32, u32); 11] = [
        (0x4, 0x8),
        (0x8, UNORDERED),
        (0x10, 0x20),
        (0x20, 0x40),
        (0x40, SHADER_READS),
        (0x80, SHADER_READS),
        (0x400, 0x400),
        (0x800, 0x800),
        (0x1000, 0x1000),
        (0x2000, 0x2000),
        (0x100_0000, 0x1_0000),
    ];
    let mut access = 0;
    let mut index = 0;
    while index < pairs.len() {
        if state & pairs[index].0 != 0 {
            access |= pairs[index].1;
        }
        index += 1;
    }
    access
}

/// The number of planes textures of PC format `format` have.
const fn planes_of(format: i32) -> u32 {
    match format {
        19..=22 | 44..=47 => 2,
        _ => 1,
    }
}

/// The access layout `layout` has, for texture barriers made again from
/// their layouts.
const fn layout_access(layout: u32) -> u32 {
    match layout {
        0 | 18 | 24 | 30 => 0,
        2 => 0x8,
        3 | 20 | 26 => UNORDERED,
        4 => 0x20,
        5 => 0x40,
        6 | 21 | 27 => 0x80,
        7 | 22 | 28 => 0x800,
        8 | 23 | 29 => 0x400,
        9 => 0x2000,
        10 => 0x1000,
        11 => 0x1_0000,
        1 | 19 | 25 => 0x80 | 0x800,
        _ => D3D12_BARRIER_ACCESS_NO_ACCESS.0.cast_unsigned(),
    }
}

/// A global barrier of `kind`'s queue made from `global`'s bits: unknown
/// bits dropped, buffer reads through views as unordered access, and only
/// the accesses global barriers may name, nothing left meaning no access.
/// An access a global barrier cannot name, such as writes to a render
/// target, becomes the common access, which covers every access: as no
/// access, the writes of a target every queue shares in the common layout
/// would not be made visible to the passes reading it next.
fn global_of(kind: Kind, global: Global) -> Global {
    let allowed = global_accesses(kind);
    let access = global.access.map(|access| {
        let access = access & ACCESS_MASK;
        if access == 0 || access == D3D12_BARRIER_ACCESS_NO_ACCESS.0.cast_unsigned() {
            return access;
        }
        let mut access = access;
        if access & VIEW_READS != 0 && kind != Kind::Copy {
            access = (access & !VIEW_READS) | UNORDERED;
        }
        if access & !allowed & TARGET_ACCESSES != 0 {
            return D3D12_BARRIER_ACCESS_COMMON.0.cast_unsigned();
        }
        match access & allowed {
            0 => D3D12_BARRIER_ACCESS_NO_ACCESS.0.cast_unsigned(),
            kept => kept,
        }
    });
    widened(
        kind,
        Global {
            sync: global.sync.map(|sync| sync & SYNC_MASK),
            access,
        },
    )
}

/// `global` also holding the fetch of indirect calls' arguments when it
/// follows shader or copy writes: the console's command processor reads
/// arguments in order after the game's barrier, while the PC fetches them
/// apart and only waits where a barrier names that fetch. So the game's own
/// barriers, placed where its passes write the arguments, order them, and
/// indirect calls need no barrier of their own, which would make the card
/// finish all work before each of them.
fn widened(kind: Kind, global: Global) -> Global {
    let [before, after] = global.access;
    let [sync_before, sync_after] = global.sync;
    let no_access = D3D12_BARRIER_ACCESS_NO_ACCESS.0.cast_unsigned();
    let common = D3D12_BARRIER_ACCESS_COMMON.0.cast_unsigned();
    let writes = before == common || before & (UNORDERED | COPY_WRITES) != 0;
    let all = D3D12_BARRIER_SYNC_ALL.0.cast_unsigned();
    let none = D3D12_BARRIER_SYNC_NONE.0.cast_unsigned();
    if kind == Kind::Copy
        || !writes
        || before == no_access
        || after == no_access
        || sync_before == none
        || sync_after == none
    {
        return global;
    }
    Global {
        sync: [
            sync_before,
            if sync_after == all {
                all
            } else {
                sync_after | EXECUTE_INDIRECT
            },
        ],
        access: [
            before,
            if after == common {
                common
            } else {
                after | INDIRECT_ARGUMENTS
            },
        ],
    }
}

/// The class of the PC texture `resource`.
fn class_of(resource: &ID3D12Resource) -> Class {
    let desc: D3D12_RESOURCE_DESC = unsafe { resource.GetDesc() };
    let flags = desc.Flags.0;
    let bits = [
        (
            flags & D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET.0 != 0,
            class::TARGET,
        ),
        (
            flags & D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL.0 != 0,
            class::DEPTH,
        ),
        (
            flags & D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS.0 != 0,
            class::UNORDERED,
        ),
        (desc.SampleDesc.Count > 1, class::SAMPLES),
        (
            desc.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE3D,
            class::VOLUME,
        ),
    ];
    Class(
        bits.iter()
            .filter(|&&(set, _)| set)
            .fold(0, |all, &(_, bit)| all | bit),
    )
}

/// The game's subresources `range` of the PC texture `resource`, all of
/// them when the range does not fit it.
fn subresources_of(range: [u32; 6], resource: &ID3D12Resource) -> D3D12_BARRIER_SUBRESOURCE_RANGE {
    let desc: D3D12_RESOURCE_DESC = unsafe { resource.GetDesc() };
    let levels = u32::from(desc.MipLevels.max(1));
    let slices = if desc.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE3D {
        1
    } else {
        u32::from(desc.DepthOrArraySize.max(1))
    };
    let planes = planes_of(desc.Format.0);
    let [
        first,
        count,
        first_slice,
        slice_count,
        first_plane,
        plane_count,
    ] = range;
    let fits = first == u32::MAX
        || (first.checked_add(count).is_some_and(|end| end <= levels)
            && first_slice
                .checked_add(slice_count)
                .is_some_and(|end| end <= slices)
            && first_plane
                .checked_add(plane_count)
                .is_some_and(|end| end <= planes));
    if first != u32::MAX && count == 0 {
        let whole = if first < levels * slices * planes {
            first
        } else {
            u32::MAX
        };
        return D3D12_BARRIER_SUBRESOURCE_RANGE {
            IndexOrFirstMipLevel: whole,
            ..Default::default()
        };
    }
    if !fits || first == u32::MAX {
        return D3D12_BARRIER_SUBRESOURCE_RANGE {
            IndexOrFirstMipLevel: u32::MAX,
            ..Default::default()
        };
    }
    D3D12_BARRIER_SUBRESOURCE_RANGE {
        IndexOrFirstMipLevel: first,
        NumMipLevels: count,
        FirstArraySlice: first_slice,
        NumArraySlices: slice_count,
        FirstPlane: first_plane,
        NumPlanes: plane_count,
    }
}

/// Barriers replaced and dropped since the last count, and the game's
/// texture barriers from the undefined layout and those discarding.
pub(crate) fn counts() -> [u64; 4] {
    REPLACED
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed))
}

/// The console's states as the enhanced barrier's sync, texture layout and
/// buffer access they stand for.
const fn state_parts(state: u32) -> (u32, u32, u32) {
    let state = state & 0x01FF_FFFF;
    match state {
        0x1 => (0x8 | 0x1000, u32::MAX, 0x1 | UNORDERED),
        0x2 => (0x4, u32::MAX, 0x4),
        0x4 => (0x40, 2, 0),
        0x8 => (0x1000, 3, UNORDERED),
        0x10 => (0x20, 4, 0),
        0x20 => (0x20, 5, 0),
        0x40 => (0x2000, 6, UNORDERED),
        0x80 => (0x10, 6, UNORDERED),
        0xC0 => (0x1000, 6, UNORDERED),
        0x60 => (0x20 | 0x2000, 5, UNORDERED),
        0xA0 => (0x20 | 0x10, 5, UNORDERED),
        0xE0 => (0x20 | 0x1000, 5, UNORDERED),
        0x200 => (0x800, u32::MAX, 0x200),
        0x400 => (0x200, 8, 0x400),
        0x800 => (0x200, 7, 0x800),
        0x1000 => (0x400, 10, 0x1000),
        0x2000 => (0x400, 9, 0x2000),
        0xAC3 => (0x1, 1, 0x1 | 0x4 | 0x200 | 0x800 | UNORDERED),
        _ => (0x1, 0, 0),
    }
}

/// A texture barrier's sync, layout and access on one side of a legacy
/// transition to or from `state`: every access the state's bits stand for
/// that its layout allows, else the layout's own.
const fn texture_side(state: u32) -> (u32, u32, u32) {
    let (sync, layout, _) = state_parts(state);
    let layout = if layout == u32::MAX { 0 } else { layout };
    let access = state_access(state) & (layout_access(layout) | layout_allows(layout));
    let access = if access == 0 {
        layout_access(layout)
    } else {
        access
    };
    (sync, layout, access)
}

impl Recorder {
    /// Records global barrier `global`, as given or replaced by the full
    /// barrier when the PC would not take it.
    fn record_global_barrier(&mut self, global: Global) {
        let kind = self.kind;
        let global = if takes(kind, global, None) {
            global
        } else {
            REPLACED[0].fetch_add(1, Ordering::Relaxed);
            FULL
        };
        if let Some(list) = self.list() {
            record_global(list, global);
        }
    }

    /// Records a texture barrier on the PC texture behind console resource
    /// `resource`: as given, or with each layout's accesses and full syncs
    /// when the PC would not take it, or not at all when it would take
    /// neither. Textures the game made for reading are uploaded and stay in
    /// the common layout, so only their barriers' syncs and accesses are
    /// kept, as a global barrier, for the copies and shader writes the game
    /// still makes into them.
    fn record_texture_barrier(
        &mut self,
        global: Global,
        layout: [u32; 2],
        flags: u32,
        resource: u64,
        subresources: [u32; 6],
    ) {
        if crate::trace::frame().is_some() {
            self.end_run_into(resource);
        }
        let console = std::ptr::with_exposed_provenance_mut(usize::try_from(resource).unwrap_or(0));
        let Some(texture) = (unsafe { crate::resource::written_texture(console) }) else {
            if unsafe { crate::residency::current(console) }.is_some() {
                let kind = self.kind;
                self.record_global_barrier(global_of(kind, global));
            }
            return;
        };
        let layout = layout.map(pc_layout);
        if layout[0] == u32::MAX {
            REPLACED[2].fetch_add(1, Ordering::Relaxed);
        }
        if flags & 1 != 0 {
            REPLACED[3].fetch_add(1, Ordering::Relaxed);
        }
        if let Some(twins) = texture.made_twin()
            && self.twin_barrier(&texture, twins, global, layout, subresources)
        {
            return;
        }
        let pc = texture.resource();
        let kind = self.kind;
        let desc: D3D12_RESOURCE_DESC = unsafe { pc.GetDesc() };
        if crate::texture::simultaneous(desc.Flags.0.cast_unsigned()) {
            if let Some(frame) = crate::trace::frame() {
                tracing::debug!(
                    target: "d3d12",
                    frame,
                    list = format_args!("{:#x}", std::ptr::from_ref(self).addr()),
                    resource = format_args!("{resource:#x}"),
                    ?layout,
                    sync = ?global.sync,
                    access = ?global.access,
                    "traced texture barrier kept as a global one"
                );
            }
            self.record_global_barrier(global_of(kind, global));
            return;
        }
        let class = class_of(pc);
        let flags = flags & 1;
        let global = Global {
            sync: global.sync.map(|sync| sync & SYNC_MASK),
            access: global.access.map(|access| access & ACCESS_MASK),
        };
        let chosen = if takes(kind, global, Some((layout, flags, class))) {
            Some(global)
        } else {
            REPLACED[0].fetch_add(1, Ordering::Relaxed);
            let before = if layout[0] == u32::MAX {
                (
                    D3D12_BARRIER_SYNC_NONE.0.cast_unsigned(),
                    D3D12_BARRIER_ACCESS_NO_ACCESS.0.cast_unsigned(),
                )
            } else {
                (
                    D3D12_BARRIER_SYNC_ALL.0.cast_unsigned(),
                    layout_access(layout[0]),
                )
            };
            let remade = Global {
                sync: [before.0, D3D12_BARRIER_SYNC_ALL.0.cast_unsigned()],
                access: [before.1, layout_access(layout[1])],
            };
            takes(kind, remade, Some((layout, flags, class))).then_some(remade)
        };
        if let Some(frame) = crate::trace::frame() {
            tracing::debug!(
                target: "d3d12",
                frame,
                list = format_args!("{:#x}", std::ptr::from_ref(self).addr()),
                resource = format_args!("{resource:#x}"),
                ?layout,
                sync = ?global.sync,
                access = ?global.access,
                taken = ?chosen.map(|taken| (taken.sync, taken.access)),
                "traced texture barrier"
            );
        }
        let Some(global) = chosen else {
            REPLACED[1].fetch_add(1, Ordering::Relaxed);
            return;
        };
        let range = subresources_of(subresources, pc);
        if let Some(list) = self.list() {
            record_texture(list, global, layout, flags, pc, range);
        }
    }

    /// A barrier the game makes on depth texture `texture`, which shaders
    /// write through its colour twins `twins`: moving it into unordered
    /// access copies the depth texture into the twin, as shaders write the
    /// twin from then on; moving it out of unordered access copies the twin
    /// back before the depth texture is used again; staying in unordered
    /// access orders the twin's writes. The depth texture waits in the
    /// copy-source layout while the twin is in use. Depth with stencil
    /// copies its stencil plane both ways through the stencil twin's buffer,
    /// and its depth plane takes the depth twin's values through a pass on
    /// the way out ([`crate::plane`]), on graphics lists. Whether the
    /// barrier was one of these.
    fn twin_barrier(
        &mut self,
        texture: &Arc<HostTexture>,
        twins: &Twins,
        global: Global,
        layout: [u32; 2],
        subresources: [u32; 6],
    ) -> bool {
        let depth = texture.resource();
        let twin = twins.depth.resource();
        let into = !unordered(layout[0]) && unordered(layout[1]);
        let out = unordered(layout[0]) && !unordered(layout[1]);
        let kind = self.kind;
        if !into && !out {
            if unordered(layout[0]) {
                self.record_global_barrier(global_of(kind, global));
                return true;
            }
            return false;
        }
        let range = subresources_of(subresources, depth);
        let sync = global.sync.map(|sync| match sync & SYNC_MASK {
            0 => D3D12_BARRIER_SYNC_ALL.0.cast_unsigned(),
            sync => sync,
        });
        let class = class_of(depth);
        let move_depth = |list: &ID3D12GraphicsCommandList7, sides: [(u32, u32, u32); 2]| {
            let form = Global {
                sync: [sides[0].0, sides[1].0],
                access: [sides[0].1, sides[1].1],
            };
            let layouts = [sides[0].2, sides[1].2];
            let global = if takes(kind, form, Some((layouts, 0, class))) {
                form
            } else {
                FULL
            };
            record_texture(list, global, layouts, 0, depth, range);
        };
        let Some(list) = self.list().cloned() else {
            return true;
        };
        let copy_source = (COPY_SYNC, 0x800, 7);
        if into {
            let before = if layout[0] == u32::MAX {
                (
                    D3D12_BARRIER_SYNC_NONE.0.cast_unsigned(),
                    D3D12_BARRIER_ACCESS_NO_ACCESS.0.cast_unsigned(),
                    u32::MAX,
                )
            } else {
                (sync[0], layout_access(layout[0]), layout[0])
            };
            move_depth(&list, [before, copy_source]);
            if layout[0] != u32::MAX {
                match &twins.stencil {
                    Some((stencil, through)) => {
                        copy_stencil(&list, depth, stencil.resource(), through, true);
                    }
                    None => copy_sides(&list, depth, twin, range),
                }
            }
            record_global(
                &list,
                Global {
                    sync: [COPY_SYNC, sync[1]],
                    access: [0x400, UNORDERED],
                },
            );
        } else {
            record_global(
                &list,
                Global {
                    sync: [sync[0], COPY_SYNC],
                    access: [UNORDERED, 0x800],
                },
            );
            move_depth(&list, [copy_source, (COPY_SYNC, 0x400, 8)]);
            let held = if let Some((stencil, through)) = &twins.stencil {
                copy_stencil(&list, depth, stencil.resource(), through, false);
                self.draw_plane(&list, texture, twins, &move_depth)
            } else {
                copy_sides(&list, twin, depth, range);
                (COPY_SYNC, 0x400, 8)
            };
            move_depth(
                &list,
                [held, (sync[1], layout_access(layout[1]), layout[1])],
            );
        }
        TWIN_COPIES.fetch_add(1, Ordering::Relaxed);
        true
    }

    /// Draws the depth twin of `texture` into its depth plane, which waits
    /// in the copy-destination layout, with `move_depth` moving the depth
    /// texture; the list's view heap is set first, as the pass reads the
    /// twin through it. On a list that cannot draw, or when the pass cannot
    /// be made, the plane keeps what it held, which is logged once. The
    /// sync, access and layout the depth texture is left in.
    fn draw_plane(
        &mut self,
        list: &ID3D12GraphicsCommandList7,
        texture: &Arc<HostTexture>,
        twins: &Twins,
        move_depth: &impl Fn(&ID3D12GraphicsCommandList7, [(u32, u32, u32); 2]),
    ) -> (u32, u32, u32) {
        let copied = (COPY_SYNC, 0x400, 8);
        if self.kind != Kind::Direct {
            static NOTED: std::sync::Once = std::sync::Once::new();
            NOTED.call_once(|| tracing::warn!(target: "d3d12", "a depth plane shaders wrote on a list that cannot draw keeps what it held"));
            return copied;
        }
        let written = (DEPTH_SYNC, DEPTH_WRITE, 4);
        move_depth(list, [copied, written]);
        record_global(
            list,
            Global {
                sync: [D3D12_BARRIER_SYNC_ALL.0.cast_unsigned(), PIXEL_SYNC],
                access: [UNORDERED, SHADER_READ],
            },
        );
        if self.ready_list(super::draw::GRAPHICS).is_ok()
            && crate::plane::record(list, texture, twins)
        {
            self.unbind_graphics();
        }
        record_global(
            list,
            Global {
                sync: [PIXEL_SYNC, D3D12_BARRIER_SYNC_ALL.0.cast_unsigned()],
                access: [SHADER_READ, UNORDERED],
            },
        );
        written
    }

    /// `Barrier(groups, count)`: the enhanced barriers, group by group.
    ///
    /// # Safety
    ///
    /// `groups` is null or points to `count` groups whose barriers are
    /// readable.
    pub(crate) unsafe fn barrier(&mut self, count: u32, groups: *const Group) {
        if groups.is_null() {
            return;
        }
        let kind = self.kind;
        for index in 0..usize::try_from(count).unwrap_or(0) {
            let group = unsafe { groups.wrapping_add(index).read_unaligned() };
            let barriers = usize::try_from(group.barriers).unwrap_or(0);
            if barriers == 0 {
                continue;
            }
            for at in 0..usize::try_from(group.count).unwrap_or(0) {
                match group.kind {
                    group::GLOBAL => {
                        let global = unsafe {
                            std::ptr::with_exposed_provenance::<Global>(barriers)
                                .wrapping_add(at)
                                .read_unaligned()
                        };
                        self.record_global_barrier(global_of(kind, global));
                    }
                    group::TEXTURE => {
                        let texture = unsafe {
                            std::ptr::with_exposed_provenance::<Texture>(barriers)
                                .wrapping_add(at)
                                .read_unaligned()
                        };
                        let global = Global {
                            sync: texture.sync,
                            access: texture.access,
                        };
                        self.record_texture_barrier(
                            global,
                            texture.layout,
                            texture.flags,
                            texture.resource,
                            texture.subresources,
                        );
                    }
                    group::BUFFER => {
                        let buffer = unsafe {
                            std::ptr::with_exposed_provenance::<Buffer>(barriers)
                                .wrapping_add(at)
                                .read_unaligned()
                        };
                        let global = Global {
                            sync: buffer.sync,
                            access: buffer.access,
                        };
                        self.record_global_barrier(global_of(kind, global));
                    }
                    _ => {}
                }
            }
        }
    }

    /// `ResourceBarrier(count, barriers)`: each legacy barrier as the
    /// enhanced barrier it stands for. A split transition is made whole at
    /// its second half; PC textures never alias, so aliasing barriers only
    /// order the work.
    ///
    /// # Safety
    ///
    /// `barriers` is null or points to `count` legacy barriers.
    pub(crate) unsafe fn resource_barrier(&mut self, count: u32, barriers: *const Legacy) {
        if barriers.is_null() {
            return;
        }
        let kind = self.kind;
        for index in 0..usize::try_from(count).unwrap_or(0) {
            let legacy = unsafe { barriers.wrapping_add(index).read_unaligned() };
            match legacy.kind {
                0 if legacy.flags & BEGIN_ONLY != 0 => {}
                0 => {
                    let [_, before, after, _] = legacy.rest;
                    let console = std::ptr::with_exposed_provenance_mut(
                        usize::try_from(legacy.resource).unwrap_or(0),
                    );
                    if unsafe { crate::resource::buffer_address(console) }.is_some() {
                        let (sync_before, _, access_before) = state_parts(before);
                        let (sync_after, _, access_after) = state_parts(after);
                        let global = Global {
                            sync: [sync_before, sync_after],
                            access: [access_before, access_after],
                        };
                        self.record_global_barrier(global_of(kind, global));
                    } else {
                        let (sync_before, layout_before, access_before) = texture_side(before);
                        let (sync_after, layout_after, access_after) = texture_side(after);
                        let subresource = legacy.rest[0];
                        let range = if subresource == u32::MAX {
                            [u32::MAX, 0, 0, 0, 0, 0]
                        } else {
                            [subresource, 0, 0, 0, 0, 0]
                        };
                        self.record_texture_barrier(
                            Global {
                                sync: [sync_before, sync_after],
                                access: [access_before, access_after],
                            },
                            [layout_before, layout_after],
                            0,
                            legacy.resource,
                            range,
                        );
                    }
                }
                1 => self.record_global_barrier(FULL),
                _ => self.sync_pipe(),
            }
        }
    }

    /// `SyncTopOfPipeX` and `SyncBottomOfPipeX`, and unordered-access
    /// barriers: everything before done, its writes seen by everything
    /// after.
    pub(crate) fn sync_pipe(&mut self) {
        let kind = self.kind;
        let writes = match kind {
            Kind::Direct | Kind::Compute => UNORDERED | 0x400,
            Kind::Copy => 0x400,
        };
        self.record_global_barrier(Global {
            sync: [D3D12_BARRIER_SYNC_ALL.0.cast_unsigned(); 2],
            access: [writes, D3D12_BARRIER_ACCESS_COMMON.0.cast_unsigned()],
        });
    }
}

/// Whether the cache of forms exists, for tests.
#[cfg(test)]
fn tried() -> usize {
    trials().as_ref().map_or(0, |trials| trials.taken.len())
}

#[cfg(test)]
mod tests {
    use super::{
        FULL, Global, Kind, global_of, initial_layout, layout_access, layout_of_state, pc_layout,
        state_parts, takes, texture_side, tried,
    };

    /// Global barriers keep only what the PC allows in them: view reads
    /// become unordered access, render-target access becomes the common
    /// access, which covers it, copy queues keep copies.
    #[test]
    fn globals_keep_what_the_pc_allows() {
        let read = global_of(
            Kind::Direct,
            Global {
                sync: [1, 1],
                access: [0x80, 0x8 | 0x10],
            },
        );
        assert_eq!(read.access, [0x10, 0]);
        let drawn = global_of(
            Kind::Direct,
            Global {
                sync: [0x40, 0x10],
                access: [0x8, 0x80],
            },
        );
        assert_eq!(drawn.access, [0, 0x10 | 0x200]);
        let copy = global_of(
            Kind::Copy,
            Global {
                sync: [0x200, 0x200],
                access: [0x10, 0x400],
            },
        );
        assert_eq!(copy.access, [0x8000_0000, 0x400]);
        assert_eq!(global_of(Kind::Direct, FULL), FULL);
    }

    /// A barrier after shader writes also holds the fetch of indirect
    /// calls' arguments, so the calls need no barrier of their own; one
    /// after reads only, one waiting for nothing, and copy queues' keep what
    /// the game gave.
    #[test]
    fn barriers_after_writes_hold_argument_fetches() {
        let culled = global_of(
            Kind::Compute,
            Global {
                sync: [0x80, 0x80],
                access: [0x10, 0x80],
            },
        );
        assert_eq!(culled.sync, [0x80, 0x80 | 0x800]);
        assert_eq!(culled.access, [0x10, 0x10 | 0x200]);
        let read = Global {
            sync: [0x80, 0x80],
            access: [0x1, 0x2],
        };
        assert_eq!(global_of(Kind::Direct, read).sync, [0x80, 0x80]);
        let unblocking = Global {
            sync: [0x80, 0],
            access: [0x10, 0x8000_0000],
        };
        assert_eq!(global_of(Kind::Direct, unblocking).sync, [0x80, 0]);
        let copied = Global {
            sync: [0x200, 0x200],
            access: [0x400, 0x400],
        };
        assert_eq!(global_of(Kind::Copy, copied), copied);
    }

    /// The legacy states stand for the enhanced barrier's parts of the
    /// design's table.
    #[test]
    fn states_map_to_enhanced_parts() {
        assert_eq!(state_parts(0x4), (0x40, 2, 0));
        assert_eq!(state_parts(0x400), (0x200, 8, 0x400));
        assert_eq!(state_parts(0x8), (0x1000, 3, 0x10));
        assert_eq!(state_parts(0x8 | 1 << 25), (0x1000, 3, 0x10));
        assert_eq!(layout_access(2), 0x8);
        assert_eq!(layout_access(u32::MAX), 0x8000_0000);
        assert_eq!(texture_side(0x20 | 0x80), (0x20 | 0x10, 5, 0x40 | 0x80));
        assert_eq!(texture_side(0x4), (0x40, 2, 0x8));
        assert_eq!(texture_side(0), (0x1, 0, 0));
        assert_eq!(pc_layout(31), 0);
        assert_eq!(pc_layout(8), 8);
        assert_eq!(initial_layout(u32::MAX), 0);
        assert_eq!(layout_of_state(0x10), 4);
    }

    /// Forms the PC takes and refuses are told apart on lists of their own,
    /// and remembered.
    #[test]
    fn forms_are_tried_once() {
        let Some(_card) = crate::host::card() else {
            return;
        };
        assert!(takes(Kind::Copy, FULL, None));
        let refused = Global {
            sync: [1, 1],
            access: [0x10, 0x10],
        };
        assert!(!takes(Kind::Copy, refused, None));
        let before = tried();
        assert!(!takes(Kind::Copy, refused, None));
        assert_eq!(tried(), before);
    }
}
