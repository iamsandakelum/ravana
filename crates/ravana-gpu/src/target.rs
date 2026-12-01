//! Render-target and depth-stencil views. A view the game makes becomes a
//! PC view in a heap of Ravana's, made once per texture and description,
//! and the game's 128-byte descriptor slot holds a record naming it: a
//! magic word, the PC slot and its generation, the PC format, the console
//! resource, the description as given and the view's shape. Binding and
//! clearing check the record, so a stale or foreign slot is skipped
//! instead of used.

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_CPU_DESCRIPTOR_HANDLE, D3D12_DEPTH_STENCIL_VIEW_DESC, D3D12_DESCRIPTOR_HEAP_DESC,
    D3D12_DESCRIPTOR_HEAP_FLAG_NONE, D3D12_DESCRIPTOR_HEAP_TYPE, D3D12_DESCRIPTOR_HEAP_TYPE_DSV,
    D3D12_DESCRIPTOR_HEAP_TYPE_RTV, D3D12_DSV_DIMENSION, D3D12_RENDER_TARGET_VIEW_DESC,
    D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_TEXTURE1D, D3D12_RESOURCE_DIMENSION_TEXTURE3D,
    D3D12_RTV_DIMENSION, ID3D12DescriptorHeap,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;

use crate::host::host;
use crate::resource;
use crate::texture::HostTexture;

/// The first word of a render-target record: `RVRT`.
const RENDER_TARGET: u32 = 0x5452_5652;

/// The first word of a depth-stencil record: `RVDS`.
const DEPTH_STENCIL: u32 = 0x5344_5652;

/// Views each heap holds.
const SLOTS: u32 = 65_536;

/// View dimensions of render targets and depth buffers, as both
/// descriptions number them where they agree.
mod dimension {
    /// A 1D texture.
    pub(super) const TEXTURE_1D: u32 = 2;
    /// A 1D texture array.
    pub(super) const TEXTURE_1D_ARRAY: u32 = 3;
    /// A 2D texture.
    pub(super) const TEXTURE_2D: u32 = 4;
    /// A 2D texture array.
    pub(super) const TEXTURE_2D_ARRAY: u32 = 5;
    /// A multisampled 2D texture.
    pub(super) const TEXTURE_2D_MS: u32 = 6;
    /// A multisampled 2D texture array.
    pub(super) const TEXTURE_2D_MS_ARRAY: u32 = 7;
    /// A 3D texture, for render targets.
    pub(super) const TEXTURE_3D: u32 = 8;
}

/// The depth-stencil view dimensions, which number from 1 without buffers.
mod depth_dimension {
    /// A 1D texture.
    pub(super) const TEXTURE_1D: u32 = 1;
    /// A 1D texture array.
    pub(super) const TEXTURE_1D_ARRAY: u32 = 2;
    /// A 2D texture.
    pub(super) const TEXTURE_2D: u32 = 3;
    /// A 2D texture array.
    pub(super) const TEXTURE_2D_ARRAY: u32 = 4;
    /// A multisampled 2D texture.
    pub(super) const TEXTURE_2D_MS: u32 = 5;
    /// A multisampled 2D texture array.
    pub(super) const TEXTURE_2D_MS_ARRAY: u32 = 6;
}

/// The record in a game's render-target or depth-stencil descriptor slot.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Record {
    /// [`RENDER_TARGET`] or [`DEPTH_STENCIL`].
    magic: u32,
    /// The PC view's slot in Ravana's heap.
    slot: u32,
    /// The slot's generation when the view was made.
    generation: u32,
    /// The PC view's DXGI format.
    format: u32,
    /// The console resource viewed.
    resource: u64,
    /// The description the game gave, or zeros for none.
    desc: [u32; 6],
    /// Width and height of the viewed level, then its first slice and
    /// slice count.
    shape: [u32; 4],
    /// The viewed level.
    mip: u32,
    /// Samples per pixel.
    samples: u32,
    /// Unused to the end of the slot.
    rest: [u32; 14],
}

/// Slots of one heap: free ones, generations and the views made.
#[derive(Debug, Default)]
struct Slots {
    /// Slots freed, to reuse.
    free: Vec<u32>,
    /// The first slot never used.
    next: u32,
    /// Each used slot's generation.
    generations: Vec<u32>,
    /// The slot of each view made, by texture and PC description.
    made: HashMap<(usize, [u32; 6]), u32>,
    /// The slots of each texture's views.
    owned: HashMap<usize, Vec<(u32, [u32; 6])>>,
}

/// One CPU-only heap of views.
#[derive(Debug)]
struct Views {
    /// The heap, held so its handles stay valid.
    #[expect(dead_code, reason = "held only to keep the heap alive")]
    heap: ID3D12DescriptorHeap,
    /// Its first slot's address.
    start: usize,
    /// Bytes between slots.
    increment: usize,
    /// Its slots.
    slots: Mutex<Slots>,
}

impl Views {
    /// A heap of [`SLOTS`] views of `kind`.
    fn new(kind: D3D12_DESCRIPTOR_HEAP_TYPE) -> Option<Self> {
        let device = host()?.device();
        let desc = D3D12_DESCRIPTOR_HEAP_DESC {
            Type: kind,
            NumDescriptors: SLOTS,
            Flags: D3D12_DESCRIPTOR_HEAP_FLAG_NONE,
            NodeMask: 0,
        };
        let heap: ID3D12DescriptorHeap = unsafe { device.CreateDescriptorHeap(&raw const desc) }
            .inspect_err(|error| tracing::error!(target: "d3d12", %error, "no heap for render-target or depth views"))
            .ok()?;
        Some(Self {
            start: unsafe { heap.GetCPUDescriptorHandleForHeapStart() }.ptr,
            increment: usize::try_from(unsafe { device.GetDescriptorHandleIncrementSize(kind) })
                .ok()?,
            heap,
            slots: Mutex::new(Slots::default()),
        })
    }

    /// The handle of slot `slot`.
    fn handle(&self, slot: u32) -> D3D12_CPU_DESCRIPTOR_HANDLE {
        D3D12_CPU_DESCRIPTOR_HANDLE {
            ptr: self.start + usize::try_from(slot).unwrap_or(0) * self.increment,
        }
    }

    /// The slots, locked.
    fn lock(&self) -> MutexGuard<'_, Slots> {
        self.slots.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The slot and generation of the view of `texture` that `desc`
    /// describes, made with `make` at its handle when new; `None` when the
    /// heap is full.
    fn view(
        &self,
        texture: usize,
        desc: [u32; 6],
        make: impl FnOnce(D3D12_CPU_DESCRIPTOR_HANDLE),
    ) -> Option<(u32, u32)> {
        let mut slots = self.lock();
        if let Some(&slot) = slots.made.get(&(texture, desc)) {
            let generation = slots
                .generations
                .get(usize::try_from(slot).ok()?)
                .copied()?;
            return Some((slot, generation));
        }
        let slot = match slots.free.pop() {
            Some(slot) => slot,
            None if slots.next < SLOTS => {
                slots.next += 1;
                slots.generations.push(0);
                slots.next - 1
            }
            None => {
                if slots.next == SLOTS {
                    slots.next += 1;
                    tracing::warn!(target: "d3d12", slots = SLOTS, "render-target or depth views ran out");
                }
                return None;
            }
        };
        make(self.handle(slot));
        slots.made.insert((texture, desc), slot);
        slots.owned.entry(texture).or_default().push((slot, desc));
        let generation = slots
            .generations
            .get(usize::try_from(slot).ok()?)
            .copied()?;
        Some((slot, generation))
    }

    /// Frees every view of `texture`: each slot's generation moves on, so
    /// records still naming it no longer match.
    fn forget(&self, texture: usize) {
        let mut slots = self.lock();
        let Some(owned) = slots.owned.remove(&texture) else {
            return;
        };
        for (slot, desc) in owned {
            slots.made.remove(&(texture, desc));
            if let Some(generation) = usize::try_from(slot)
                .ok()
                .and_then(|at| slots.generations.get_mut(at))
            {
                *generation = generation.wrapping_add(1);
            }
            slots.free.push(slot);
        }
    }
}

/// Ravana's render-target view heap, once made.
static RENDER_TARGETS: OnceLock<Option<Views>> = OnceLock::new();

/// Ravana's depth-stencil view heap, once made.
static DEPTH_STENCILS: OnceLock<Option<Views>> = OnceLock::new();

/// Ravana's render-target view heap, made the first time.
fn render_targets() -> Option<&'static Views> {
    RENDER_TARGETS
        .get_or_init(|| Views::new(D3D12_DESCRIPTOR_HEAP_TYPE_RTV))
        .as_ref()
}

/// Ravana's depth-stencil view heap, made the first time.
fn depth_stencils() -> Option<&'static Views> {
    DEPTH_STENCILS
        .get_or_init(|| Views::new(D3D12_DESCRIPTOR_HEAP_TYPE_DSV))
        .as_ref()
}

/// The handle of depth-stencil view `view` of PC texture `texture`, made
/// the first time and let go with the texture's other views; `None` when
/// there is no device or the heap is full.
pub(crate) fn depth_view(
    texture: &std::sync::Arc<HostTexture>,
    view: &D3D12_DEPTH_STENCIL_VIEW_DESC,
) -> Option<D3D12_CPU_DESCRIPTOR_HANDLE> {
    let views = depth_stencils()?;
    let device = host()?.device();
    let identity = std::sync::Arc::as_ptr(texture).addr();
    let (slot, _) = views.view(identity, words_of(view), |handle| unsafe {
        device.CreateDepthStencilView(texture.resource(), Some(std::ptr::from_ref(view)), handle);
    })?;
    Some(views.handle(slot))
}

/// Frees the render-target and depth views of the texture at `texture`,
/// in the heaps made so far.
pub(crate) fn forget(texture: usize) {
    for views in [&RENDER_TARGETS, &DEPTH_STENCILS]
        .into_iter()
        .filter_map(|heap| heap.get().and_then(Option::as_ref))
    {
        views.forget(texture);
    }
}

/// The words of a 24-byte view description.
fn words_of<T: Copy>(desc: &T) -> [u32; 6] {
    unsafe { std::ptr::from_ref(desc).cast::<[u32; 6]>().read_unaligned() }
}

/// The first slice and slice count of the PC render-target view `desc`.
fn target_slices(desc: &D3D12_RENDER_TARGET_VIEW_DESC) -> [u32; 2] {
    let words = words_of(desc);
    match desc.ViewDimension.0.cast_unsigned() {
        dimension::TEXTURE_1D_ARRAY | dimension::TEXTURE_2D_ARRAY | dimension::TEXTURE_3D => {
            [words[3], words[4]]
        }
        dimension::TEXTURE_2D_MS_ARRAY => [words[2], words[3]],
        _ => [0, 1],
    }
}

/// The level of the PC render-target view `desc`.
fn target_mip(desc: &D3D12_RENDER_TARGET_VIEW_DESC) -> u32 {
    match desc.ViewDimension.0.cast_unsigned() {
        dimension::TEXTURE_2D_MS | dimension::TEXTURE_2D_MS_ARRAY => 0,
        _ => words_of(desc)[2],
    }
}

/// The PC render-target view of the whole of level 0 of `texture`.
fn default_target(texture: &D3D12_RESOURCE_DESC, format: u32) -> D3D12_RENDER_TARGET_VIEW_DESC {
    let layers = u32::from(texture.DepthOrArraySize).max(1);
    let multisampled = texture.SampleDesc.Count > 1;
    let (kind, words) = if texture.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE3D {
        (dimension::TEXTURE_3D, [0, 0, u32::MAX, 0])
    } else if texture.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE1D {
        if layers > 1 {
            (dimension::TEXTURE_1D_ARRAY, [0, 0, layers, 0])
        } else {
            (dimension::TEXTURE_1D, [0; 4])
        }
    } else {
        match (multisampled, layers > 1) {
            (false, false) => (dimension::TEXTURE_2D, [0; 4]),
            (false, true) => (dimension::TEXTURE_2D_ARRAY, [0, 0, layers, 0]),
            (true, false) => (dimension::TEXTURE_2D_MS, [0; 4]),
            (true, true) => (dimension::TEXTURE_2D_MS_ARRAY, [0, layers, 0, 0]),
        }
    };
    let all = [format, kind, words[0], words[1], words[2], words[3]];
    unsafe {
        std::ptr::from_ref(&all)
            .cast::<D3D12_RENDER_TARGET_VIEW_DESC>()
            .read_unaligned()
    }
}

/// The PC depth-stencil view of the whole of level 0 of `texture`.
fn default_depth(texture: &D3D12_RESOURCE_DESC, format: u32) -> D3D12_DEPTH_STENCIL_VIEW_DESC {
    let layers = u32::from(texture.DepthOrArraySize).max(1);
    let multisampled = texture.SampleDesc.Count > 1;
    let (kind, words) = if texture.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE1D {
        if layers > 1 {
            (depth_dimension::TEXTURE_1D_ARRAY, [0, 0, layers])
        } else {
            (depth_dimension::TEXTURE_1D, [0; 3])
        }
    } else {
        match (multisampled, layers > 1) {
            (false, false) => (depth_dimension::TEXTURE_2D, [0; 3]),
            (false, true) => (depth_dimension::TEXTURE_2D_ARRAY, [0, 0, layers]),
            (true, false) => (depth_dimension::TEXTURE_2D_MS, [0; 3]),
            (true, true) => (depth_dimension::TEXTURE_2D_MS_ARRAY, [0, layers, 0]),
        }
    };
    let all = [format, kind, 0, words[0], words[1], words[2]];
    unsafe {
        std::ptr::from_ref(&all)
            .cast::<D3D12_DEPTH_STENCIL_VIEW_DESC>()
            .read_unaligned()
    }
}

/// The first slice, slice count and level of the PC depth view `desc`.
fn depth_shape(desc: &D3D12_DEPTH_STENCIL_VIEW_DESC) -> ([u32; 2], u32) {
    let words = words_of(desc);
    match desc.ViewDimension.0.cast_unsigned() {
        depth_dimension::TEXTURE_1D_ARRAY | depth_dimension::TEXTURE_2D_ARRAY => {
            ([words[4], words[5]], words[3])
        }
        depth_dimension::TEXTURE_2D_MS_ARRAY => ([words[3], words[4]], 0),
        depth_dimension::TEXTURE_2D_MS => ([0, 1], 0),
        _ => ([0, 1], words[3]),
    }
}

/// Writes `record` at `destination`.
///
/// # Safety
///
/// `destination` is 0 or a 128-byte descriptor slot.
unsafe fn write(destination: u64, record: Record) {
    if destination != 0 {
        unsafe { std::ptr::write_unaligned(destination as *mut Record, record) };
    }
}

/// The shape of level `mip` of `texture`, with slices `slices`.
fn shape(texture: &D3D12_RESOURCE_DESC, mip: u32, slices: [u32; 2]) -> [u32; 4] {
    let width = u32::try_from(texture.Width >> mip.min(31))
        .unwrap_or(u32::MAX)
        .max(1);
    let height = (texture.Height >> mip.min(31)).max(1);
    [width, height, slices[0], slices[1]]
}

/// The PC texture behind `resource` with its description, or `None`.
///
/// # Safety
///
/// `resource` is null or a resource of Ravana's.
unsafe fn texture_of(
    resource: *mut c_void,
) -> Option<(std::sync::Arc<HostTexture>, D3D12_RESOURCE_DESC)> {
    let texture = unsafe { resource::written_texture(resource) }?;
    let desc = unsafe { texture.resource().GetDesc() };
    Some((texture, desc))
}

/// `CreateRenderTargetView(resource, desc, destination)`: a PC view in
/// Ravana's heap and a record of it in the game's slot.
///
/// # Safety
///
/// `resource` is null or a resource of Ravana's; `desc` is null or a
/// render-target view description; `destination` is 0 or a slot.
pub(crate) unsafe extern "system" fn create_render_target_view(
    _device: *mut c_void,
    resource: *mut c_void,
    desc: *const [u32; 6],
    destination: u64,
) {
    let given = if desc.is_null() {
        [0; 6]
    } else {
        unsafe { desc.read_unaligned() }
    };
    let record = unsafe { texture_of(resource) }.and_then(|(texture, shape_desc)| {
        let views = render_targets()?;
        let format = texture.view_format(given[0]);
        let view = if desc.is_null() {
            default_target(&shape_desc, format)
        } else {
            let mut view: D3D12_RENDER_TARGET_VIEW_DESC = unsafe {
                std::ptr::from_ref(&given)
                    .cast::<D3D12_RENDER_TARGET_VIEW_DESC>()
                    .read_unaligned()
            };
            view.Format = DXGI_FORMAT(format.cast_signed());
            view
        };
        if view.ViewDimension == D3D12_RTV_DIMENSION(1) {
            return None;
        }
        let key = words_of(&view);
        let device = host()?.device();
        let identity = std::sync::Arc::as_ptr(&texture).addr();
        let (slot, generation) = views.view(identity, key, |handle| unsafe {
            device.CreateRenderTargetView(texture.resource(), Some(&raw const view), handle);
        })?;
        let mip = target_mip(&view);
        Some(Record {
            magic: RENDER_TARGET,
            slot,
            generation,
            format,
            resource: resource.addr() as u64,
            desc: given,
            shape: shape(&shape_desc, mip, target_slices(&view)),
            mip,
            samples: shape_desc.SampleDesc.Count,
            rest: [0; 14],
        })
    });
    unsafe { write(destination, record.unwrap_or_default()) };
}

/// `CreateDepthStencilView(resource, desc, destination)`: a PC view in
/// Ravana's heap and a record of it in the game's slot.
///
/// # Safety
///
/// `resource` is null or a resource of Ravana's; `desc` is null or a
/// depth-stencil view description; `destination` is 0 or a slot.
pub(crate) unsafe extern "system" fn create_depth_stencil_view(
    _device: *mut c_void,
    resource: *mut c_void,
    desc: *const [u32; 6],
    destination: u64,
) {
    let given = if desc.is_null() {
        [0; 6]
    } else {
        unsafe { desc.read_unaligned() }
    };
    let record = unsafe { texture_of(resource) }.and_then(|(texture, shape_desc)| {
        let views = depth_stencils()?;
        let format = texture.view_format(given[0]);
        let view = if desc.is_null() {
            default_depth(&shape_desc, format)
        } else {
            let mut view: D3D12_DEPTH_STENCIL_VIEW_DESC = unsafe {
                std::ptr::from_ref(&given)
                    .cast::<D3D12_DEPTH_STENCIL_VIEW_DESC>()
                    .read_unaligned()
            };
            view.Format = DXGI_FORMAT(format.cast_signed());
            view
        };
        if view.ViewDimension == D3D12_DSV_DIMENSION(0) {
            return None;
        }
        let key = words_of(&view);
        let device = host()?.device();
        let identity = std::sync::Arc::as_ptr(&texture).addr();
        let (slot, generation) = views.view(identity, key, |handle| unsafe {
            device.CreateDepthStencilView(texture.resource(), Some(&raw const view), handle);
        })?;
        let (slices, mip) = depth_shape(&view);
        Some(Record {
            magic: DEPTH_STENCIL,
            slot,
            generation,
            format,
            resource: resource.addr() as u64,
            desc: given,
            shape: shape(&shape_desc, mip, slices),
            mip,
            samples: shape_desc.SampleDesc.Count,
            rest: [0; 14],
        })
    });
    unsafe { write(destination, record.unwrap_or_default()) };
}

/// A view a record names, as bound: its PC handle and the console
/// resource it views.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct View {
    /// The PC view.
    pub(crate) handle: D3D12_CPU_DESCRIPTOR_HANDLE,
    /// The console resource viewed, as an address.
    pub(crate) resource: u64,
    /// The PC view's DXGI format.
    pub(crate) format: u32,
}

/// The view a render-target record at `slot_address` names, if the record
/// is one and still current.
///
/// # Safety
///
/// `slot_address` is 0 or a readable 128-byte descriptor slot.
pub(crate) unsafe fn render_target_view(slot_address: u64) -> Option<View> {
    unsafe { current(slot_address, RENDER_TARGET, render_targets()?) }
}

/// The view a depth-stencil record at `slot_address` names, if the record
/// is one and still current.
///
/// # Safety
///
/// `slot_address` is 0 or a readable 128-byte descriptor slot.
pub(crate) unsafe fn depth_stencil_view(slot_address: u64) -> Option<View> {
    unsafe { current(slot_address, DEPTH_STENCIL, depth_stencils()?) }
}

/// The view of the record at `slot_address` when it has `magic` and its
/// slot's current generation in `views`.
///
/// # Safety
///
/// `slot_address` is 0 or a readable 128-byte descriptor slot.
unsafe fn current(slot_address: u64, magic: u32, views: &Views) -> Option<View> {
    if slot_address == 0 {
        return None;
    }
    let record = unsafe { (slot_address as *const Record).read_unaligned() };
    if record.magic != magic {
        return None;
    }
    let generation = views
        .lock()
        .generations
        .get(usize::try_from(record.slot).ok()?)
        .copied()?;
    (generation == record.generation).then(|| View {
        handle: views.handle(record.slot),
        resource: record.resource,
        format: record.format,
    })
}

#[cfg(test)]
mod tests {
    use ravana_formats::{Dimension, TextureDesc};

    use super::{Record, current, depth_stencils, render_targets};

    /// A record fills its 128-byte slot exactly.
    #[test]
    fn records_fill_their_slot() {
        assert_eq!(size_of::<Record>(), 128);
    }

    /// Views are made once per texture and description, records name
    /// them, and a forgotten texture's records stop matching.
    #[test]
    fn makes_views_and_records() {
        let Some(_card) = crate::host::card() else {
            return;
        };
        let desc = TextureDesc {
            dimension: Dimension::D2,
            width: 256,
            height: 128,
            depth_or_array: 1,
            mips: 1,
            format: 28,
            samples: 1,
            layout: 0,
            flags: 1,
        };
        let texture = crate::texture::make(&desc, 0).unwrap();
        let views = render_targets().unwrap();
        let identity = std::sync::Arc::as_ptr(&texture).addr();
        let mut made = 0;
        let key = [28, 4, 0, 0, 0, 0];
        let first = views.view(identity, key, |_| made += 1).unwrap();
        let again = views.view(identity, key, |_| made += 1).unwrap();
        assert_eq!((first, made), (again, 1));
        let record = Record {
            magic: super::RENDER_TARGET,
            slot: first.0,
            generation: first.1,
            ..Record::default()
        };
        let address = std::ptr::from_ref(&record).addr() as u64;
        assert!(unsafe { current(address, super::RENDER_TARGET, views) }.is_some());
        assert!(unsafe { current(address, super::DEPTH_STENCIL, views) }.is_none());
        views.forget(identity);
        assert!(unsafe { current(address, super::RENDER_TARGET, views) }.is_none());
        assert!(depth_stencils().is_some());
    }
}
