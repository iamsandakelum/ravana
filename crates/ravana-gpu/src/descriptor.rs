//! Descriptor heaps and views. The game hands newer heaps memory of its
//! own for the descriptors, or none to have the heap allocate; handles are
//! addresses in that memory, the same for the CPU and the GPU. Buffer views
//! become V#s of the game's memory; texture views become T#s naming a group
//! of PC views in the shader-visible heap, as translated programs read
//! them.

use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering};

use windows::Win32::Graphics::Direct3D12::{D3D12_RESOURCE_DESC, ID3D12DescriptorHeap};
use windows::core::{GUID, Interface};

use crate::group::{self, Shape};
use crate::memory::Block;
use crate::object::{
    E_INVALIDARG, E_OUTOFMEMORY, Kind, Object, PAGEABLE, SLOTS, Table, add_ref, hand_over, kind,
    missing_slots, query, release, table,
};
use crate::{resource, title, view, views};

/// Descriptor sizes by heap type: views, samplers, render targets, depth
/// targets.
const INCREMENTS: [u32; 4] = [32, 16, 128, 128];

/// The heap's method table.
static TABLE: Table = Table({
    let mut slots: [*const (); SLOTS] = table(
        missing_slots!(kind::DESCRIPTOR_HEAP),
        query::<HeapState> as *const (),
        add_ref::<HeapState> as *const (),
        release::<HeapState> as *const (),
    );
    slots[8] = desc as *const ();
    slots[9] = start as *const ();
    slots[10] = start as *const ();
    slots
});

/// `D3D12_DESCRIPTOR_HEAP_DESC`.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub(crate) struct HeapDesc {
    /// Heap type.
    kind: u32,
    /// Descriptors.
    count: u32,
    /// Flags.
    flags: u32,
    /// Node mask.
    nodes: u32,
}

/// The memory newer games pass after the description: an address and its
/// size, or a null address to have the heap allocate.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
struct Placement {
    /// First byte.
    address: u64,
    /// Bytes.
    size: u64,
}

/// A descriptor heap.
#[repr(C)]
#[derive(Debug)]
pub(crate) struct HeapState {
    /// The description.
    desc: HeapDesc,
    /// The first descriptor.
    start: u64,
    /// Memory of the heap's own, when the game gave none.
    memory: Option<Block>,
}

impl Kind for HeapState {
    const IIDS: &'static [GUID] = &[
        PAGEABLE[0],
        PAGEABLE[1],
        PAGEABLE[2],
        PAGEABLE[3],
        ID3D12DescriptorHeap::IID,
    ];
}

/// The type and first descriptor's address of the descriptor heap at
/// `object`: 0 views, 1 samplers, 2 render targets, 3 depth buffers.
///
/// # Safety
///
/// `object` is null or a descriptor heap of Ravana's.
pub(crate) unsafe fn heap_start(object: *const c_void) -> Option<(u32, u64)> {
    if object.is_null() {
        return None;
    }
    let heap = unsafe { Object::<HeapState>::get(object) };
    Some((heap.desc.kind, heap.start))
}

/// The descriptor size of heap type `kind`.
fn increment(kind: u32) -> Option<u32> {
    INCREMENTS.get(usize::try_from(kind).ok()?).copied()
}

/// `CreateDescriptorHeap(desc, iid, out)`: placed in the game's memory when
/// it passed some of exactly the heap's size.
///
/// # Safety
///
/// `desc` is null or a description, followed by a placement in newer
/// games; `iid` is null or an interface id; `out` is null or room for a
/// pointer.
pub(crate) unsafe extern "system" fn create_heap(
    _device: *mut c_void,
    desc: *const HeapDesc,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    if desc.is_null() {
        return E_INVALIDARG;
    }
    let heap = unsafe { desc.read_unaligned() };
    let Some(size) =
        increment(heap.kind).map(|step| u64::from(step) * u64::from(heap.count.max(1)))
    else {
        return E_INVALIDARG;
    };
    let mut words = [0_u8; 16];
    let after = desc.wrapping_add(1).cast::<u8>();
    unsafe { after.copy_to_nonoverlapping(words.as_mut_ptr(), words.len()) };
    let (address, rest) = words.split_at(8);
    let placement = Placement {
        address: u64::from_le_bytes(address.try_into().unwrap_or_default()),
        size: u64::from_le_bytes(rest.try_into().unwrap_or_default()),
    };
    let (start, memory) = if placement.address != 0 && placement.size == size {
        (placement.address, None)
    } else {
        let Some(block) = Block::new(usize::try_from(size).unwrap_or(usize::MAX), 256) else {
            return E_OUTOFMEMORY;
        };
        (block.address(), Some(block))
    };
    tracing::trace!(target: "d3d12", kind = heap.kind, count = heap.count, placed = memory.is_none(), "descriptor heap");
    let object = Object::create(
        &TABLE,
        HeapState {
            desc: heap,
            start,
            memory,
        },
    );
    unsafe { hand_over::<HeapState>(object, iid, out) }
}

/// `GetDescriptorHandleIncrementSize(type)`.
pub(crate) extern "system" fn increment_size(_device: *mut c_void, kind: u32) -> u32 {
    increment(kind).unwrap_or(0)
}

/// `GetDesc`, through the hidden pointer after `this`.
///
/// # Safety
///
/// `this` is a heap of Ravana's; `out` is null or room for a description.
unsafe extern "system" fn desc(this: *mut c_void, out: *mut HeapDesc) -> *mut HeapDesc {
    if !out.is_null() {
        let heap = unsafe { Object::<HeapState>::get(this) };
        unsafe { out.write_unaligned(heap.desc) };
    }
    out
}

/// `GetCPUDescriptorHandleForHeapStart` and the GPU twin, returned in a
/// register on the console.
///
/// # Safety
///
/// `this` is a heap of Ravana's.
unsafe extern "system" fn start(this: *mut c_void) -> u64 {
    unsafe { Object::<HeapState>::get(this) }.start
}

/// The view dimension of a buffer, in both shader-resource and
/// unordered-access descriptions.
const BUFFER_VIEW: u32 = 1;

/// The flag of a raw buffer view.
const RAW_VIEW: u32 = 1;

/// Writes the V# `words` at `destination`, zeroing the rest of its slot.
///
/// # Safety
///
/// `destination` is 0 or a 32-byte descriptor slot.
unsafe fn write_buffer_view(destination: u64, words: [u32; 4]) {
    crate::trace::note_descriptor(destination, "buffer view", words);
    if let Some((base, bytes, _)) = view::extent(words) {
        crate::ledger::census::note(base, bytes, crate::ledger::census::Evidence::View);
    }
    if words == [0; 4] {
        static NOTED: AtomicU64 = AtomicU64::new(0);
        if NOTED.fetch_add(1, Ordering::Relaxed) < 16 {
            tracing::debug!(target: "d3d12", destination = format_args!("{destination:#x}"), "a buffer view of nothing is written");
        }
    }
    if destination != 0 {
        let slot = [words[0], words[1], words[2], words[3], 0, 0, 0, 0];
        unsafe { std::ptr::write_unaligned(destination as *mut [u32; 8], slot) };
    }
}

/// Texture views written as T#s naming a group of PC views.
static NAMED: AtomicU64 = AtomicU64::new(0);

/// Texture views written as T#s of nothing: the texture or the view could
/// not be had.
static UNNAMED: AtomicU64 = AtomicU64::new(0);

/// Groups of PC views made.
static GROUPS: AtomicU64 = AtomicU64::new(0);

/// Texture views the card would not take, of those written as T#s of
/// nothing.
static UNFIT: AtomicU64 = AtomicU64::new(0);

/// How many views the card would not take are described in the log.
const UNFIT_LOGGED: u64 = 16;

/// Placed views of textures that show nothing, since the start.
static PLACED_TEXTURES: AtomicU64 = AtomicU64::new(0);

/// How many placed views of textures are described in the log.
const PLACED_LOGGED: u64 = 8;

/// Texture views written so far.
#[derive(Debug, Clone, Copy)]
pub(crate) struct TextureViews {
    /// Those naming a group of PC views.
    pub(crate) named: u64,
    /// Those of nothing.
    pub(crate) unnamed: u64,
    /// Groups of PC views made for them.
    pub(crate) groups: u64,
    /// Of those of nothing, the views the card would not take.
    pub(crate) unfit: u64,
    /// Placed textures and views.
    pub(crate) placed: crate::placed::Placed,
}

/// The texture views written so far.
pub(crate) fn texture_views() -> TextureViews {
    TextureViews {
        named: NAMED.load(Ordering::Relaxed),
        unnamed: UNNAMED.load(Ordering::Relaxed),
        groups: GROUPS.load(Ordering::Relaxed),
        unfit: UNFIT.load(Ordering::Relaxed),
        placed: crate::placed::counts(),
    }
}

/// Writes at `destination` the T# of view `desc` of texture `resource`,
/// writable or not, with the group of PC views it names made the first
/// time; a T# of nothing when either cannot be had.
///
/// # Safety
///
/// `resource` is null or a resource of Ravana's; `destination` is 0 or a
/// 32-byte descriptor slot.
unsafe fn write_texture_view(
    resource: *mut c_void,
    desc: &[u32; 10],
    writable: bool,
    destination: u64,
) {
    if destination == 0 {
        return;
    }
    let words = unsafe { texture_view(resource, desc, writable) };
    let counter = if words.is_some() { &NAMED } else { &UNNAMED };
    counter.fetch_add(1, Ordering::Relaxed);
    let words = words.unwrap_or_else(|| group::null_words(desc[1], writable));
    crate::trace::note_descriptor(
        destination,
        "texture view",
        [words[4], words[5], words[6], words[7]],
    );
    unsafe { std::ptr::write_unaligned(destination as *mut [u32; 8], words) };
}

/// Writes at `destination` the T# of the view D3D12 makes of all of texture
/// `resource` when it is given no description, writable or not; a T# of
/// nothing for a buffer or no resource.
///
/// # Safety
///
/// `resource` is null or a resource of Ravana's; `destination` is 0 or a
/// 32-byte descriptor slot.
unsafe fn write_default_view(resource: *mut c_void, writable: bool, destination: u64) {
    let texture = unsafe { resource::host_texture(resource) }
        .map(|host| unsafe { host.resource().GetDesc() });
    let desc = texture.map_or([0, 4, 0, 0, 0, 0, 0, 0, 0, 0], |texture| {
        group::default_view(&texture, writable)
    });
    unsafe { write_texture_view(resource, &desc, writable, destination) };
}

/// The shader-visible view heap, waited for while the device is being
/// attached; `None` when there is no device.
fn ready_views() -> Option<&'static views::Views> {
    crate::host::host()?;
    for _ in 0..500 {
        if let Some(views) = title::title().views() {
            return Some(views);
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    None
}

/// The T# of view `desc` of texture `resource`, writable or not, with the
/// group of PC views it names made the first time.
///
/// # Safety
///
/// `resource` is null or a resource of Ravana's.
unsafe fn texture_view(
    resource: *mut c_void,
    desc: &[u32; 10],
    writable: bool,
) -> Option<[u32; 8]> {
    let address = unsafe { resource::address(resource) }?;
    let host = unsafe { resource::host_texture(resource) }?;
    let shown = if writable {
        host.twin()
            .map_or_else(|| host.resource().clone(), |twin| twin.resource().clone())
    } else {
        host.resource().clone()
    };
    let texture = unsafe { shown.GetDesc() };
    let layers = u32::from(texture.DepthOrArraySize);
    let own = host.view_format(desc[0]);
    let (shape, format, mapping) = if writable {
        let shape = Shape::of_unordered_access(desc, layers)?;
        (shape, group::writable(own), view::IDENTITY)
    } else {
        let format = group::readable(own);
        let shape = Shape::of_shader_resource(desc, layers)?;
        let plane = shape.plane.max(group::plane(format));
        (Shape { plane, ..shape }, format, desc[2])
    };
    if !fits(&host, &texture, &shape, format, writable, desc) {
        return None;
    }
    let key = group::Key {
        shape,
        format,
        mapping,
        writable,
    };
    let first = host.group(key, || {
        let views = ready_views()?;
        GROUPS.fetch_add(1, Ordering::Relaxed);
        if !writable {
            unsafe { crate::residency::group_made(resource, &host, shape.mip) };
        }
        if !crate::capture::wanted().is_empty() && unsafe { resource::written_texture(resource) }.is_some() {
            static NAMED: AtomicU64 = AtomicU64::new(0);
            if NAMED.fetch_add(1, Ordering::Relaxed) < 64 {
                let callers = crate::watch::callers();
                tracing::debug!(target: "d3d12", resource = format_args!("{:#x}", resource.addr()), writable, format, width = texture.Width, height = texture.Height, callers = format_args!("{callers:#x?}"), "a view group of a texture the GPU draws");
            }
        }
        if writable {
            let slots = views::reserve(1)?;
            let pc = group::unordered_access_desc(group::unordered_access_view(&shape, format));
            views.unordered(slots.start, Some(&shown), &pc);
            return Some(slots);
        }
        let all = group::shader_resource_views(&shape, format, mapping);
        let slots = views::reserve(u32::try_from(all.len()).ok()?)?;
        for (index, words) in (slots.start..).zip(all) {
            views.shader_resource(
                index,
                Some(host.resource()),
                &group::shader_resource_desc(words),
            );
        }
        Some(slots)
    })?;
    crate::trace::note_group(
        first,
        crate::trace::Shown {
            resource: resource.addr() as u64,
            format,
            size: [
                u32::try_from(texture.Width).unwrap_or(u32::MAX),
                texture.Height,
            ],
            written: unsafe { resource::written_texture(resource) }.is_some(),
        },
    );
    Some(group::words(
        first,
        &texture,
        &shape,
        address,
        [format, mapping],
        writable,
    ))
}

/// Whether the card takes view `desc` of `shape` in PC format `format`,
/// writable or not, of `texture`, the PC texture of `host` or its twin; a
/// view it would not take is counted and logged.
fn fits(
    host: &crate::texture::HostTexture,
    texture: &D3D12_RESOURCE_DESC,
    shape: &Shape,
    format: u32,
    writable: bool,
    desc: &[u32; 10],
) -> bool {
    let made_in = texture.Format.0.cast_unsigned();
    let family = |view: u32| {
        crate::texture::typeless(view).or_else(|| host.casts_to(view).then_some(made_in))
    };
    let Some(reason) = group::unfit(
        texture,
        shape,
        format,
        writable,
        family,
        crate::texture::typed_writes,
    ) else {
        return true;
    };
    if UNFIT.fetch_add(1, Ordering::Relaxed) < UNFIT_LOGGED {
        tracing::warn!(
            target: "d3d12",
            reason,
            view = ?desc,
            format,
            texture_format = texture.Format.0,
            flags = format_args!("{:#x}", texture.Flags.0),
            dimension = texture.Dimension.0,
            mips = texture.MipLevels,
            layers = texture.DepthOrArraySize,
            samples = texture.SampleDesc.Count,
            "a texture view the card would not take"
        );
    }
    false
}

/// `CreateConstantBufferView(desc, destination)`: a V# of the buffer's
/// title memory.
///
/// # Safety
///
/// `desc` is null or a location and size; `destination` is 0 or a slot.
pub(crate) unsafe extern "system" fn create_constant_buffer_view(
    _device: *mut c_void,
    desc: *const [u32; 3],
    destination: u64,
) {
    let given = (!desc.is_null()).then(|| unsafe { desc.read_unaligned() });
    let words = given.map_or([0; 4], |[low, high, bytes]| {
        view::constant(u64::from(low) | u64::from(high) << 32, bytes)
    });
    if words == [0; 4] {
        static NOTED: AtomicU64 = AtomicU64::new(0);
        if NOTED.fetch_add(1, Ordering::Relaxed) < 16 {
            tracing::debug!(target: "d3d12", destination = format_args!("{destination:#x}"), desc = ?given, "a constant buffer view of nothing is written");
        }
    }
    unsafe { write_buffer_view(destination, words) };
}

/// `CreateShaderResourceView(resource, desc, destination)`: buffers become
/// V#s, textures T#s of view groups.
///
/// # Safety
///
/// `resource` is null or a resource of Ravana's; `desc` is null or a
/// shader-resource view description; `destination` is 0 or a slot.
pub(crate) unsafe extern "system" fn create_shader_resource_view(
    _device: *mut c_void,
    resource: *mut c_void,
    desc: *const [u32; 10],
    destination: u64,
) {
    if desc.is_null() {
        unsafe { write_default_view(resource, false, destination) };
        return;
    }
    let desc = unsafe { desc.read_unaligned() };
    if desc[1] != BUFFER_VIEW {
        unsafe { write_texture_view(resource, &desc, false, destination) };
        return;
    }
    let words = unsafe { resource::buffer_address(resource) }.map_or([0; 4], |address| {
        view::buffer(
            address,
            [desc[4], desc[5], desc[6], desc[7]],
            desc[8] & RAW_VIEW != 0,
            desc[0],
            desc[2],
        )
    });
    unsafe { write_buffer_view(destination, words) };
}

/// `CreateUnorderedAccessView(resource, counter, desc, destination)`:
/// buffers become V#s, textures T#s of view groups.
///
/// # Safety
///
/// `resource` is null or a resource of Ravana's; `desc` is null or an
/// unordered-access view description; `destination` is 0 or a slot.
pub(crate) unsafe extern "system" fn create_unordered_access_view(
    _device: *mut c_void,
    resource: *mut c_void,
    counter: *mut c_void,
    desc: *const [u32; 10],
    destination: u64,
) {
    if desc.is_null() {
        unsafe { write_default_view(resource, true, destination) };
        return;
    }
    let desc = unsafe { desc.read_unaligned() };
    if desc[1] != BUFFER_VIEW {
        unsafe { write_texture_view(resource, &desc, true, destination) };
        return;
    }
    if !counter.is_null() {
        tracing::warn!(target: "d3d12", "a buffer view with a counter, which Ravana does not keep");
    }
    let words = unsafe { resource::buffer_address(resource) }.map_or([0; 4], |address| {
        view::buffer(
            address,
            [desc[2], desc[3], desc[4], desc[5]],
            desc[8] & RAW_VIEW != 0,
            desc[0],
            view::IDENTITY,
        )
    });
    unsafe { write_buffer_view(destination, words) };
}

/// Where a placed view's memory starts: the address its view words 10 and
/// 11 hold.
fn placed_address(view: &[u32; 16]) -> u64 {
    u64::from(view[10]) | u64::from(view[11]) << 32
}

/// Writes at `destination` the T# of placed view `view`, writable or not,
/// of the texture of resource description `resource` the game placed at the
/// view's address, through the resource the view shows; a view of nothing,
/// noted, when there is none.
///
/// # Safety
///
/// `resource` is null or the game's 14-word resource description;
/// `destination` is 0 or a 32-byte descriptor slot.
unsafe fn write_placed_texture(
    resource: *const [u32; 14],
    view: &[u32; 16],
    writable: bool,
    destination: u64,
) {
    let shown = if resource.is_null() {
        Err("it comes with no description")
    } else {
        crate::placed::resource(
            unsafe { resource.read_unaligned() },
            placed_address(view),
            view[0],
        )
    };
    let why = match shown {
        Ok(shown) => {
            let mut desc = [0_u32; 10];
            desc.copy_from_slice(&view[..10]);
            unsafe { write_texture_view(shown, &desc, writable, destination) };
            return;
        }
        Err(why) => why,
    };
    if PLACED_TEXTURES.fetch_add(1, Ordering::Relaxed) < PLACED_LOGGED {
        tracing::warn!(
            target: "d3d12",
            dimension = view[1],
            format = view[0],
            address = format_args!("{:#x}", placed_address(view)),
            writable,
            why,
            "a placed view of a texture shows nothing"
        );
    }
    if destination != 0 {
        let words = group::null_words(view[1], writable);
        unsafe { std::ptr::write_unaligned(destination as *mut [u32; 8], words) };
    }
}

/// `CreatePlacedRawShaderResourceViewX(resource, view, destination)`: a
/// view of memory the game placed itself, at the address view words 10 and
/// 11 hold, with no resource object. A buffer view becomes a V# there; a
/// texture view, the T# of the texture Ravana makes over the memory from
/// the game's description of it.
///
/// # Safety
///
/// `resource` is null or the game's 14-word resource description; `view`
/// is null or the game's 16-word view description; `destination` is 0 or a
/// slot.
pub(crate) unsafe extern "system" fn create_placed_shader_resource_view(
    _device: *mut c_void,
    resource: *const [u32; 14],
    view: *const [u32; 16],
    destination: u64,
) {
    if view.is_null() {
        return;
    }
    let view = unsafe { view.read_unaligned() };
    if view[1] != BUFFER_VIEW {
        unsafe { write_placed_texture(resource, &view, false, destination) };
        return;
    }
    let words = view::buffer(
        placed_address(&view),
        [view[4], view[5], view[6], view[7]],
        view[8] & RAW_VIEW != 0,
        view[0],
        view[2],
    );
    unsafe { write_buffer_view(destination, words) };
}

/// `CreatePlacedRawUnorderedAccessViewX(resource, view, destination)`: as
/// [`create_placed_shader_resource_view`], writable.
///
/// # Safety
///
/// `resource` is null or the game's 14-word resource description; `view`
/// is null or the game's 16-word view description; `destination` is 0 or a
/// slot.
pub(crate) unsafe extern "system" fn create_placed_unordered_access_view(
    _device: *mut c_void,
    resource: *const [u32; 14],
    view: *const [u32; 16],
    destination: u64,
) {
    if view.is_null() {
        return;
    }
    let view = unsafe { view.read_unaligned() };
    if view[1] != BUFFER_VIEW {
        unsafe { write_placed_texture(resource, &view, true, destination) };
        return;
    }
    let words = view::buffer(
        placed_address(&view),
        [view[2], view[3], view[4], view[5]],
        view[8] & RAW_VIEW != 0,
        view[0],
        view::IDENTITY,
    );
    unsafe { write_buffer_view(destination, words) };
}

/// `CopyDescriptorsSimple(count, destination, source, type)`: descriptors
/// are bytes at their handles.
///
/// # Safety
///
/// Both handles address `count` descriptors of heap type `kind`.
pub(crate) unsafe extern "system" fn copy_simple(
    _device: *mut c_void,
    count: u32,
    destination: u64,
    source: u64,
    kind: u32,
) {
    let Some(step) = increment(kind) else {
        return;
    };
    let bytes = usize::try_from(u64::from(count) * u64::from(step)).unwrap_or(0);
    if destination == 0 || source == 0 || bytes == 0 {
        return;
    }
    for index in 0..u64::from(count) {
        let at = u64::from(step) * index;
        crate::trace::note_descriptor(
            destination + at,
            "copy",
            [low(source + at), high(source + at), 0, 0],
        );
    }
    unsafe { std::ptr::copy(source as *const u8, destination as *mut u8, bytes) };
}

/// The low half of `value`, for logs.
const fn low(value: u64) -> u32 {
    (value & 0xFFFF_FFFF) as u32
}

/// The high half of `value`, for logs.
const fn high(value: u64) -> u32 {
    (value >> 32) as u32
}

/// One side of a descriptor copy: its ranges' starts and sizes.
#[derive(Debug, Clone, Copy)]
struct Ranges {
    /// The start of each range.
    starts: *const u64,
    /// The size of each range; null for one descriptor each.
    sizes: *const u32,
    /// How many ranges there are.
    count: u32,
}

impl Ranges {
    /// Range `index`: its start and size.
    ///
    /// # Safety
    ///
    /// `index` is below the count, and the arrays hold that many entries.
    unsafe fn get(&self, index: u32) -> (u64, u32) {
        let at = usize::try_from(index).unwrap_or(0);
        let start = self.starts.wrapping_add(at);
        let start = unsafe { start.read_unaligned() };
        let size = if self.sizes.is_null() {
            1
        } else {
            let size = self.sizes.wrapping_add(at);
            unsafe { size.read_unaligned() }
        };
        (start, size)
    }
}

/// A cursor over the descriptors of [`Ranges`], one at a time.
#[derive(Debug)]
struct Cursor {
    /// The ranges walked.
    ranges: Ranges,
    /// The next range.
    next: u32,
    /// The next descriptor's address, 0 inside a null range.
    at: u64,
    /// Descriptors left in the current range.
    left: u32,
}

impl Cursor {
    /// A cursor at the first descriptor of `ranges`.
    const fn new(ranges: Ranges) -> Self {
        Self {
            ranges,
            next: 0,
            at: 0,
            left: 0,
        }
    }

    /// The next descriptor's address, 0 for one in a null range, or `None`
    /// once every range is used.
    ///
    /// # Safety
    ///
    /// The ranges' arrays hold their counts of entries.
    unsafe fn step(&mut self, bytes: u64) -> Option<u64> {
        while self.left == 0 {
            if self.next >= self.ranges.count {
                return None;
            }
            let (start, size) = unsafe { self.ranges.get(self.next) };
            self.next += 1;
            (self.at, self.left) = (start, size);
        }
        self.left -= 1;
        let address = self.at;
        if address != 0 {
            self.at += bytes;
        }
        Some(address)
    }
}

/// `CopyDescriptors(destination ranges, source ranges, type)`: walks both
/// lists of ranges side by side, one descriptor at a time, skipping the
/// descriptors of null ranges on either side.
///
/// # Safety
///
/// The arrays hold their counts of handles and sizes; every handle
/// addresses its range's descriptors of heap type `kind`.
pub(crate) unsafe extern "system" fn copy(
    _device: *mut c_void,
    destination_count: u32,
    destination_starts: *const u64,
    destination_sizes: *const u32,
    source_count: u32,
    source_starts: *const u64,
    source_sizes: *const u32,
    kind: u32,
) {
    let Some(step) = increment(kind) else {
        return;
    };
    if destination_starts.is_null() || source_starts.is_null() {
        return;
    }
    let mut destinations = Cursor::new(Ranges {
        starts: destination_starts,
        sizes: destination_sizes,
        count: destination_count,
    });
    let mut sources = Cursor::new(Ranges {
        starts: source_starts,
        sizes: source_sizes,
        count: source_count,
    });
    let bytes = u64::from(step);
    let length = usize::try_from(step).unwrap_or(0);
    loop {
        let to = unsafe { destinations.step(bytes) };
        let from = unsafe { sources.step(bytes) };
        let (Some(to), Some(from)) = (to, from) else {
            return;
        };
        if to != 0 && from != 0 {
            crate::trace::note_descriptor(to, "copies", [low(from), high(from), 0, 0]);
            unsafe { std::ptr::copy(from as *const u8, to as *mut u8, length) };
        }
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::c_void;

    use windows::Win32::Graphics::Direct3D12::ID3D12DescriptorHeap;
    use windows::core::Interface;

    use super::{
        HeapDesc, Placement, copy, copy_simple, create_heap, create_placed_shader_resource_view,
        create_placed_unordered_access_view, start,
    };
    use crate::{group, view};

    /// A placed buffer's resource description: a buffer of `width` bytes.
    fn placed_buffer(width: u32) -> [u32; 14] {
        [1, 0, 0, 0, width, 0, 1, 0x1_0001, 0, 1, 0, 1, 0, 0]
    }

    /// A raw view of the game's own memory, as the game makes the 128 bytes
    /// of matrices a blit reads, becomes the raw V# of that memory; a
    /// structured unordered view takes its stride; a view of a placed
    /// texture shows nothing.
    #[test]
    fn placed_views_name_the_game_memory() {
        let address = 0xF5C9_62E0_u32;
        let raw = [39, 1, 0x1688, 0, 0, 0, 32, 0, 1, 0, address, 0, 0, 0, 0, 0];
        let (small, large) = (placed_buffer(128), placed_buffer(1024));
        let mut slot = [0xAA_u32; 8];
        unsafe {
            create_placed_shader_resource_view(
                std::ptr::null_mut(),
                &raw const small,
                &raw const raw,
                slot.as_mut_ptr() as u64,
            );
        }
        let expected = view::raw(u64::from(address), 128);
        assert_eq!(slot[..4], expected);
        assert_eq!(slot[4..], [0; 4]);
        let structured = [0, 1, 2, 0, 3, 48, 0, 0, 0, 0, 0x2000, 0x7, 0, 0, 0, 0];
        unsafe {
            create_placed_unordered_access_view(
                std::ptr::null_mut(),
                &raw const large,
                &raw const structured,
                slot.as_mut_ptr() as u64,
            );
        }
        assert_eq!(slot[..4], view::structured(0x7_0000_2000 + 2 * 48, 48, 3));
        let texture = [28, 4, 0x1688, 0, 0, 1, 0, 0, 0, 0, 0x4000, 0, 0, 0, 0, 0];
        unsafe {
            create_placed_shader_resource_view(
                std::ptr::null_mut(),
                std::ptr::null(),
                &raw const texture,
                slot.as_mut_ptr() as u64,
            );
        }
        assert_eq!(slot, group::null_words(4, false));
    }

    /// A description followed by a placement, as newer games pass it.
    #[repr(C)]
    struct WithPlacement {
        /// The description.
        desc: HeapDesc,
        /// The game's memory.
        placement: Placement,
    }

    /// A heap given the game's memory starts there; one without allocates.
    #[test]
    fn placement() {
        let mut memory = vec![0_u8; 32 * 4];
        let placed = WithPlacement {
            desc: HeapDesc {
                kind: 0,
                count: 4,
                flags: 1,
                nodes: 0,
            },
            placement: Placement {
                address: u64::try_from(memory.as_mut_ptr().addr()).unwrap(),
                size: 128,
            },
        };
        let iid = ID3D12DescriptorHeap::IID;
        let mut heap: *mut c_void = std::ptr::null_mut();
        let made = unsafe {
            create_heap(
                std::ptr::null_mut(),
                &raw const placed.desc,
                &raw const iid,
                &raw mut heap,
            )
        };
        assert_eq!(made, 0);
        assert_eq!(unsafe { start(heap) }, placed.placement.address);
        let base = placed.placement.address;
        unsafe { (base as *mut u8).write(0x5A) };
        unsafe { copy_simple(std::ptr::null_mut(), 1, base + 64, base, 0) };
        assert_eq!(memory[64], 0x5A);
    }

    /// Copies walk both sides' ranges one sampler descriptor at a time,
    /// and a null range takes its share without being written or read.
    #[test]
    fn copies_ranges_in_step() {
        let source: Vec<[u8; 16]> = (1..=4).map(|value| [value; 16]).collect();
        let mut first = [[0_u8; 16]; 2];
        let mut second = [[0_u8; 16]; 1];
        let destinations = [first.as_mut_ptr() as u64, 0, second.as_mut_ptr() as u64];
        let destination_sizes = [2_u32, 1, 1];
        let sources = [source.as_ptr() as u64];
        let source_sizes = [4_u32];
        unsafe {
            copy(
                std::ptr::null_mut(),
                3,
                destinations.as_ptr(),
                destination_sizes.as_ptr(),
                1,
                sources.as_ptr(),
                source_sizes.as_ptr(),
                1,
            );
        }
        assert_eq!(first, [[1; 16], [2; 16]]);
        assert_eq!(second, [[4; 16]]);
    }
}
