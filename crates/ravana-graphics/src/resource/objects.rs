//! The title's heaps and resources. Heap memory comes from Ravana's own
//! title allocator, zeroed; a committed resource's from the title's own
//! allocator, which the game hooks to place graphics memory itself, with
//! the allocation attributes the console's runtime would plausibly give,
//! then zeroed; a placed resource lies in its heap, which it keeps; a
//! resource at an address lies in memory the title mapped itself. Both
//! allocators are the platform's, handed over when the device is made.
//! The card sees a buffer's memory through the copies of title memory,
//! which it is registered with, and a texture's through its PC copy.

use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};

use windows::Win32::Graphics::Direct3D12::{
    ID3D12DeviceChild, ID3D12Heap, ID3D12Object, ID3D12Pageable, ID3D12Resource,
};
use windows::core::{GUID, Interface};

use super::HeapProperties;
use super::copies::PcSide;
use super::formats::{BUFFER, ResourceDescription, footprint};
use crate::list::barrier::layouts::of_state;
use crate::object::{self, Answers, E_INVALIDARG, Kind, Object, S_OK, Table, unwritten_slots};

/// `E_OUTOFMEMORY`.
const E_OUTOFMEMORY: i32 = 0x8007_000E_u32.cast_signed();

/// `D3D12_HEAP_TYPE_DEFAULT`.
const DEFAULT: i32 = 1;

/// The least alignment of heap memory.
const HEAP_ALIGNMENT: u64 = 1 << 16;

/// Heap memory from this size on is logged.
const LARGE_HEAP: u64 = 32 << 20;

/// Resources this large take large pages.
const LARGE_PAGE: u64 = 2 << 20;

/// The allocator id of the graphics runtime in the attributes.
const GRAPHICS_ALLOCATOR: u64 = 128;

/// Refusals logged before only every 64th is.
const REFUSALS_LOGGED: u32 = 8;

/// `D3D12_RESOURCE_STATE_COMMON`.
const COMMON: u32 = 0;

/// Refusals of memory so far, shared by every kind.
static REFUSALS: AtomicU32 = AtomicU32::new(0);

/// The page pools the title registered: each its first address and pages,
/// `None` once unregistered; a pool's handle is its index plus 1.
static POOLS: Mutex<Vec<Option<(u64, u32)>>> = Mutex::new(Vec::new());

/// A title allocator: allocation and free routines taking the console's
/// allocation attributes.
#[derive(Debug, Clone, Copy)]
pub struct Allocator {
    /// Allocates `size` bytes as `attributes` ask; null when refused.
    pub allocate: unsafe extern "system" fn(usize, u64) -> *mut c_void,
    /// Frees what `allocate` gave, with the same attributes.
    pub free: unsafe extern "system" fn(*mut c_void, u64),
    /// Whether what `allocate` gives comes zeroed.
    pub zeroed: bool,
}

/// The two title allocators the platform hands over.
#[derive(Debug, Clone, Copy)]
pub struct Allocators {
    /// The title's own, its hooks honoured: committed resources.
    pub game: Allocator,
    /// Ravana's own: heaps.
    pub own: Allocator,
}

/// The allocators, once handed over.
static ALLOCATORS: OnceLock<Allocators> = OnceLock::new();

/// Hands the platform's title allocators over; only the first counts.
pub fn set_allocators(allocators: Allocators) -> bool {
    ALLOCATORS.set(allocators).is_ok()
}

/// The allocation attributes of `size` bytes at `alignment` for a heap of
/// `kind`: the graphics runtime's allocator id, large pages from 2 MiB, the
/// alignment's log2 and the memory type, write-combined for the card's own
/// heaps and cacheable for the rest.
pub const fn attributes(size: u64, alignment: u64, kind: i32) -> u64 {
    let pages: u64 = if size >= LARGE_PAGE { 2 } else { 1 };
    let memory: u64 = if kind == DEFAULT { 1 } else { 3 };
    let log2 = if alignment == 0 {
        0
    } else {
        alignment.trailing_zeros() as u64
    };
    pages << 14 | GRAPHICS_ALLOCATOR << 16 | (log2 & 0x1F) << 24 | memory << 29
}

/// Logs a refusal of title memory: the first 8 and every 64th after.
fn refused(result: i32, size: u64, kind: i32, dimension: u32) {
    let count = REFUSALS.fetch_add(1, Ordering::Relaxed) + 1;
    if count <= REFUSALS_LOGGED || count.is_multiple_of(64) {
        tracing::warn!(target: "d3d12", result = format_args!("{result:#010x}"), size, kind, dimension, count, "memory for the title could not be had");
    }
}

/// `size` zeroed bytes at `attributes` from `allocator`, written zero only
/// when it does not hand over zeroed memory; `None` when it refuses.
fn zeroed(allocator: Allocator, size: u64, attributes: u64) -> Option<usize> {
    let length = usize::try_from(size).ok()?;
    let block = unsafe { (allocator.allocate)(length, attributes) };
    if block.is_null() {
        return None;
    }
    if !allocator.zeroed {
        unsafe { std::ptr::write_bytes(block.cast::<u8>(), 0, length) };
    }
    Some(block.expose_provenance())
}

/// `D3D12_HEAP_DESC`, 48 bytes.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HeapDescription {
    /// Its bytes.
    pub size: u64,
    /// Its properties.
    pub properties: HeapProperties,
    /// The alignment asked for; 0 for the default.
    pub alignment: u64,
    /// Its flags.
    pub flags: u32,
}

/// A heap: its description and its title memory.
#[derive(Debug)]
pub struct Heap {
    /// Its description, the alignment as made.
    description: HeapDescription,
    /// Its memory's first byte.
    address: usize,
    /// The attributes its memory was asked with.
    attributes: u64,
}

impl Answers for Heap {
    const KIND: Kind = Kind::Heap;
    const IDS: &'static [GUID] = &[
        ID3D12Heap::IID,
        ID3D12Pageable::IID,
        ID3D12DeviceChild::IID,
        ID3D12Object::IID,
    ];
}

impl Drop for Heap {
    /// Gives the heap's memory back to Ravana's allocator.
    fn drop(&mut self) {
        if let Some(allocators) = ALLOCATORS.get() {
            let block = std::ptr::with_exposed_provenance_mut(self.address);
            unsafe { (allocators.own.free)(block, self.attributes) };
        }
    }
}

/// How a resource holds its memory.
#[derive(Debug)]
enum Backing {
    /// Its own block from the title's allocator, freed with these attributes.
    Committed {
        /// The block's first byte.
        address: usize,
        /// The attributes it was asked with.
        attributes: u64,
    },
    /// In a heap, which it keeps a reference to.
    Placed {
        /// The heap.
        heap: usize,
        /// Where in it.
        offset: u64,
    },
    /// Memory the title mapped itself.
    At {
        /// The first byte.
        address: usize,
    },
}

/// A resource: its description, heap properties and flags, how it holds
/// its memory, and the state and clear value a PC copy is made with.
#[derive(Debug)]
pub struct Resource {
    /// Its description.
    description: ResourceDescription,
    /// Its heap's properties.
    properties: HeapProperties,
    /// Its heap's flags.
    heap_flags: u32,
    /// Its memory.
    backing: Backing,
    /// The state it was made in.
    creation_state: u32,
    /// The layout it was made in, or the one its state stands for.
    creation_layout: u32,
    /// Its clear value: format then four words.
    clear: [u32; 5],
    /// A texture's PC side: its copy on the card, made at first use;
    /// unused for a buffer.
    pc: PcSide,
}

impl Answers for Resource {
    const KIND: Kind = Kind::Resource;
    const IDS: &'static [GUID] = &[
        ID3D12Resource::IID,
        ID3D12Pageable::IID,
        ID3D12DeviceChild::IID,
        ID3D12Object::IID,
    ];
}

impl Resource {
    /// The state it was made in, which its PC copy starts in.
    pub fn creation_state(&self) -> u32 {
        self.creation_state
    }

    /// The layout it was made in, or the one its state stands for, which
    /// its PC copy starts in with the title's barriers passed with their
    /// layouts.
    pub fn creation_layout(&self) -> u32 {
        self.creation_layout
    }

    /// Its clear value, format then four words, which its PC copy is made
    /// with.
    pub fn clear_value(&self) -> [u32; 5] {
        self.clear
    }

    /// Its description.
    pub fn description(&self) -> &ResourceDescription {
        &self.description
    }

    /// A texture's PC side; none for a buffer, or for an object at a
    /// loaded token, whose texture is the token's and no copy.
    pub fn pc_side(&self) -> Option<&PcSide> {
        (!self.is_buffer() && self.token().is_none()).then_some(&self.pc)
    }

    /// The loaded token it stands at; none for an object of title memory.
    pub fn token(&self) -> Option<u64> {
        match self.backing {
            Backing::At { address } => u64::try_from(address)
                .ok()
                .filter(|&at| super::tokens::is_token(at)),
            Backing::Committed { .. } | Backing::Placed { .. } => None,
        }
    }

    /// Whether it is a buffer.
    pub fn is_buffer(&self) -> bool {
        self.description.dimension == BUFFER
    }

    /// Whether it lies in memory the title placed it in, a heap of its own
    /// or an address it mapped, rather than a block of its own.
    pub fn placed(&self) -> bool {
        !matches!(self.backing, Backing::Committed { .. })
    }

    /// A buffer's memory: the title address it starts at and its bytes;
    /// `None` for a texture.
    pub fn buffer_memory(&self) -> Option<(u64, u64)> {
        self.is_buffer()
            .then(|| (self.address(), self.description.width))
    }

    /// The title address its memory starts at.
    pub fn address(&self) -> u64 {
        match self.backing {
            Backing::Committed { address, .. } | Backing::At { address } => address as u64,
            Backing::Placed { heap, offset } => {
                let heap =
                    unsafe { Object::<Heap>::state(std::ptr::with_exposed_provenance(heap)) };
                heap.address as u64 + offset
            }
        }
    }
}

impl Drop for Resource {
    /// Lets the views naming it go, a buffer's entry in the copies' table
    /// and a texture's read-back buffer and place among the writers alias
    /// copies read from, then
    /// gives its memory back: a committed block to the title's allocator
    /// with the same attributes, a placed resource's reference to its heap;
    /// one at an address leaves the alias pool's members.
    fn drop(&mut self) {
        let object = Object::<Self>::address_of(self);
        crate::descriptor::table::released(object);
        crate::descriptor::waits::forget(object);
        if let Some((address, _)) = self.buffer_memory() {
            crate::memory::table::unregister(address, object);
        }
        if !self.is_buffer() {
            super::read_backs::forget(object);
            super::alias::forget_writer(object, self.address());
            super::locks::forget_filled(object, self.address());
        }
        match self.backing {
            Backing::Committed {
                address,
                attributes,
            } => {
                if let Some(allocators) = ALLOCATORS.get() {
                    let block = std::ptr::with_exposed_provenance_mut(address);
                    unsafe { (allocators.game.free)(block, attributes) };
                }
            }
            Backing::Placed { heap, .. } => {
                unsafe { object::release::<Heap>(std::ptr::with_exposed_provenance_mut(heap)) };
            }
            Backing::At { address } => {
                if let Some(token) = self.token() {
                    super::tokens::layer().object_gone(token);
                }
                super::shared::gone(object, address as u64);
            }
        }
    }
}

/// The loaded token the resource object at `resource` stands at; none for
/// no object of Ravana's or one of title memory.
///
/// # Safety
///
/// `resource` is 0, a live object, or memory that is no object of
/// Ravana's.
pub unsafe fn token_of(resource: usize) -> Option<u64> {
    if !is_resource(resource) {
        return None;
    }
    let object = std::ptr::with_exposed_provenance::<c_void>(resource);
    unsafe { Object::<Resource>::state(object) }.token()
}

/// The heaps' table: the object methods, `GetDevice` and `GetDesc`.
pub(crate) static HEAP_TABLE: Table = Table({
    let mut slots = object::table(
        unwritten_slots!(Kind::Heap),
        object::query::<Heap> as *const (),
        object::release::<Heap> as *const (),
    );
    slots[7] = object::get_device::<Heap> as *const ();
    slots[8] = heap_description as *const ();
    slots
});

/// The resources' table: the object methods, `GetDevice`, `Map`,
/// `Unmap`, `GetDesc`, `GetGPUVirtualAddress` and `GetHeapProperties`.
pub(crate) static RESOURCE_TABLE: Table = Table({
    let mut slots = object::table(
        unwritten_slots!(Kind::Resource),
        object::query::<Resource> as *const (),
        object::release::<Resource> as *const (),
    );
    slots[7] = object::get_device::<Resource> as *const ();
    slots[8] = map as *const ();
    slots[9] = unmap as *const ();
    slots[10] = resource_description as *const ();
    slots[11] = gpu_address as *const ();
    slots[14] = heap_properties as *const ();
    slots
});

/// Whether `address` holds one of Ravana's resource objects: its first
/// word, read without faulting, is the resources' table; a token, which is
/// no address, is not read. A freed object whose memory nothing has taken
/// yet still reads as one.
pub fn is_resource(address: usize) -> bool {
    let mut first = [0_u8; 8];
    address != 0
        && !u64::try_from(address).is_ok_and(super::tokens::is_token)
        && ravana_sys::safe::read(address, &mut first)
        && usize::try_from(u64::from_le_bytes(first)).ok() == Some(RESOURCE_TABLE.0.as_ptr().addr())
}

/// The description of the resource object at `address` when it is one of
/// Ravana's, with its dimension, size, levels and DXGI format; `None`
/// otherwise.
///
/// # Safety
///
/// `address` is 0, a live object, or memory that is no object of Ravana's.
pub unsafe fn description_at(address: usize) -> Option<ResourceDescription> {
    if !is_resource(address) {
        return None;
    }
    let object = std::ptr::with_exposed_provenance::<c_void>(address);
    Some(unsafe { Object::<Resource>::state(object) }.description)
}

/// The title memory of the buffer object at `address` when it is one of
/// Ravana's: its first address and bytes; `None` for a texture or
/// anything else.
///
/// # Safety
///
/// `address` is 0, a live object, or memory that is no object of Ravana's.
pub unsafe fn buffer_memory_at(address: usize) -> Option<(u64, u64)> {
    if !is_resource(address) {
        return None;
    }
    let object = std::ptr::with_exposed_provenance::<c_void>(address);
    unsafe { Object::<Resource>::state(object) }.buffer_memory()
}

/// A heap's `GetDesc`, which returns a structure: the room for it comes
/// first and the heap second; written to `out`, and `out` given back.
///
/// # Safety
///
/// `out` is null or room for a description; `this` is a live heap.
unsafe extern "system" fn heap_description(first: *mut c_void, second: *mut c_void) -> *mut c_void {
    let (out, this) = object::room_and_object(first, second, &[&HEAP_TABLE], "ID3D12Heap::GetDesc");
    if !out.is_null() {
        let heap = unsafe { Object::<Heap>::state(this) };
        let room = out.cast::<HeapDescription>();
        unsafe { room.write_unaligned(heap.description) };
    }
    out
}

/// `CreateHeap(description, iid, out)`, device slot 28: zeroed memory of
/// the size asked at an alignment of at least 64 KiB from Ravana's own
/// title allocator; no description, an alignment that is no power of two
/// or a size of 0 is invalid, and memory refused is out of memory.
///
/// # Safety
///
/// `description` is null or a heap description; `iid` is null or an id;
/// `out` is null or room for a pointer.
pub unsafe extern "system" fn create_heap(
    _device: *mut c_void,
    description: *const HeapDescription,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    if description.is_null() {
        return E_INVALIDARG;
    }
    let description = unsafe { description.read_unaligned() };
    let aligned = description.alignment == 0 || description.alignment.is_power_of_two();
    if description.size == 0 || !aligned {
        return E_INVALIDARG;
    }
    let alignment = description.alignment.max(HEAP_ALIGNMENT);
    let attributes = attributes(description.size, alignment, description.properties.kind);
    let memory = ALLOCATORS
        .get()
        .and_then(|allocators| zeroed(allocators.own, description.size, attributes));
    let Some(address) = memory else {
        refused(
            E_OUTOFMEMORY,
            description.size,
            description.properties.kind,
            0,
        );
        return E_OUTOFMEMORY;
    };
    if description.size >= LARGE_HEAP {
        tracing::info!(target: "d3d12", mib = description.size >> 20, kind = description.properties.kind, "the title made a large heap");
    }
    let heap = Heap {
        description,
        address,
        attributes,
    };
    unsafe { object::give::<Heap>(Object::boxed(&HEAP_TABLE, heap), iid, out) }
}

/// A new resource handed to the title as `iid`, a buffer registered with
/// the copies of title memory, and told to the buffer objects, which
/// decide a buffer the title is making there now, and a texture the card
/// writes noted as the writer at its address for alias copies.
///
/// # Safety
///
/// `iid` is null or an id; `out` is null or room for a pointer.
unsafe fn make(resource: Resource, iid: *const GUID, out: *mut *mut c_void) -> i32 {
    let made = Object::boxed(&RESOURCE_TABLE, resource);
    let state = unsafe { Object::<Resource>::state(made) };
    if let Some((address, width)) = state.buffer_memory() {
        crate::memory::table::register(address, width, made.expose_provenance());
        crate::memory::uploaded::registering(address, width);
    }
    super::alias::note_writer(
        made.expose_provenance(),
        state.address(),
        state.description(),
    );
    super::locks::note_filled(
        made.expose_provenance(),
        state.address(),
        state.description(),
    );
    unsafe { object::give::<Resource>(made, iid, out) }
}

/// The clear value at `clear`: format then four words; zeros for none.
///
/// # Safety
///
/// `clear` is null or five readable words.
unsafe fn clear_value(clear: *const [u32; 5]) -> [u32; 5] {
    if clear.is_null() {
        [0; 5]
    } else {
        unsafe { clear.read_unaligned() }
    }
}

/// A committed resource of `description` in a heap of `properties` and
/// `flags`, made in `state` and `layout`: its footprint's bytes from the title's
/// allocator, zeroed; no size is invalid with a warning, and memory
/// refused is out of memory.
///
/// # Safety
///
/// `clear` is null or a clear value; `iid` is null or an id; `out` is
/// null or room for a pointer.
unsafe fn committed(
    properties: HeapProperties,
    flags: u32,
    description: ResourceDescription,
    (state, layout): (u32, u32),
    clear: *const [u32; 5],
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    let Some((size, alignment)) = footprint(&description) else {
        tracing::warn!(target: "d3d12", dimension = description.dimension, format = description.format, layout = format_args!("{:#x}", description.layout), "no size for this resource");
        return E_INVALIDARG;
    };
    let attributes = attributes(size, alignment, properties.kind);
    let memory = ALLOCATORS
        .get()
        .and_then(|allocators| zeroed(allocators.game, size, attributes));
    let Some(address) = memory else {
        refused(E_OUTOFMEMORY, size, properties.kind, description.dimension);
        return E_OUTOFMEMORY;
    };
    let resource = Resource {
        description,
        properties,
        heap_flags: flags,
        backing: Backing::Committed {
            address,
            attributes,
        },
        creation_state: state,
        creation_layout: layout,
        clear: unsafe { clear_value(clear) },
        pc: PcSide::default(),
    };
    unsafe { make(resource, iid, out) }
}

/// `CreateCommittedResource` and `CreateCommittedResourceX(properties,
/// flags, description, state, clear, iid, out)`, device slots 27 and 76.
///
/// # Safety
///
/// The title's arguments, each null or what it names.
pub unsafe extern "system" fn create_committed(
    _device: *mut c_void,
    properties: *const HeapProperties,
    flags: u32,
    description: *const ResourceDescription,
    state: u32,
    clear: *const [u32; 5],
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    if properties.is_null() || description.is_null() {
        return E_INVALIDARG;
    }
    let properties = unsafe { properties.read_unaligned() };
    let description = unsafe { description.read_unaligned() };
    let made_in = (state, of_state(state));
    unsafe { committed(properties, flags, description, made_in, clear, iid, out) }
}

/// `CreateCommittedResource3(properties, flags, description, layout, clear,
/// protected session, castable count, castable formats, iid, out)`, device
/// slot 127: as `CreateCommittedResource`, from the newer description's
/// plain start, made in the common state and keeping `layout`.
///
/// # Safety
///
/// The title's arguments, each null or what it names.
pub unsafe extern "system" fn create_committed_3(
    _device: *mut c_void,
    properties: *const HeapProperties,
    flags: u32,
    description: *const ResourceDescription,
    layout: u32,
    clear: *const [u32; 5],
    _session: *mut c_void,
    _castable_count: u32,
    _castable: *const u32,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    if properties.is_null() || description.is_null() {
        return E_INVALIDARG;
    }
    let properties = unsafe { properties.read_unaligned() };
    let description = unsafe { description.read_unaligned() };
    unsafe {
        committed(
            properties,
            flags,
            description,
            (COMMON, layout),
            clear,
            iid,
            out,
        )
    }
}

/// `CreatePlacedResource(heap, offset, description, state, clear, iid,
/// out)`, device slot 29: the resource must fit its heap, from an offset
/// its alignment divides; it keeps a reference to the heap.
///
/// # Safety
///
/// `heap` is null or a live heap; the rest the title's arguments.
pub unsafe extern "system" fn create_placed(
    _device: *mut c_void,
    heap: *mut c_void,
    offset: u64,
    description: *const ResourceDescription,
    state: u32,
    clear: *const [u32; 5],
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    if heap.is_null() || description.is_null() {
        return E_INVALIDARG;
    }
    let description = unsafe { description.read_unaligned() };
    let held = unsafe { Object::<Heap>::state(heap) };
    let fits = footprint(&description).is_some_and(|(size, alignment)| {
        let end = offset.checked_add(size);
        offset.is_multiple_of(alignment) && end.is_some_and(|end| end <= held.description.size)
    });
    if !fits {
        tracing::warn!(target: "d3d12", dimension = description.dimension, format = description.format, offset, heap_size = held.description.size, "placed resource does not fit");
        return E_INVALIDARG;
    }
    unsafe { object::add_ref(heap) };
    let resource = Resource {
        description,
        properties: held.description.properties,
        heap_flags: held.description.flags,
        backing: Backing::Placed {
            heap: heap.expose_provenance(),
            offset,
        },
        creation_state: state,
        creation_layout: of_state(state),
        clear: unsafe { clear_value(clear) },
        pc: PcSide::default(),
    };
    unsafe { make(resource, iid, out) }
}

/// The layouts a resource is made in that write it: an object at a loaded
/// token made in one is said.
const WRITING_LAYOUTS: [u32; 9] = [2, 3, 4, 8, 10, 20, 23, 26, 29];

/// A resource at an address (`CreatePlacedResourceX`, device slot 133):
/// the newer description's plain start, in the card's own memory as a
/// default heap gives, made in the common state; no description or
/// address 0 is invalid. At a streamed level set's token, whose levels the
/// card alone holds, it succeeds with no object, counted; at a loaded
/// token it is an object standing for the token's texture, which no copy
/// is made of, its layout field taken from the token's description where
/// it leaves the pick to the library, said when made in a layout that
/// writes, and the token living while it does. A texture the title makes
/// through its device, at no token, is noted as its own object at that
/// address, which the placed views of its memory are left to; one it makes
/// there in the alias pool, a texture the card writes or a buffer, is a
/// member of the pool's shared memory (`super::shared`). Made while
/// the game makes a streamed buffer with an allotment, at the arena
/// address of its bytes, it lies at the allotment
/// (`crate::memory::allotted::making`).
///
/// # Safety
///
/// `description` is null or a newer resource description; the rest the
/// title's arguments.
pub unsafe extern "system" fn create_at(
    device: *mut c_void,
    address: u64,
    description: *const ResourceDescription,
    layout: u32,
    clear: *const [u32; 5],
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    if description.is_null() || address == 0 {
        return E_INVALIDARG;
    }
    let tokens = super::tokens::layer();
    let loaded = super::tokens::is_token(address) && tokens.is_loaded(address);
    if super::tokens::is_token(address) && !loaded {
        tokens.object_asked();
        if !out.is_null() {
            unsafe { out.write(std::ptr::null_mut()) };
        }
        return S_OK;
    }
    let address = crate::memory::allotted::named(address);
    let token = address;
    let Ok(address) = usize::try_from(address) else {
        return E_INVALIDARG;
    };
    let mut description = unsafe { description.read_unaligned() };
    if loaded {
        if WRITING_LAYOUTS.contains(&layout) {
            tokens.object_misused(token, "made in a layout that writes");
        }
        if description.layout == 0
            && let Some(key) = tokens.key(token)
        {
            description.layout = key[11];
        }
    }
    let properties = HeapProperties {
        kind: DEFAULT,
        cpu_page: 0,
        pool: 0,
        creation_nodes: 1,
        visible_nodes: 1,
    };
    let resource = Resource {
        description,
        properties,
        heap_flags: 0,
        backing: Backing::At { address },
        creation_state: COMMON,
        creation_layout: layout,
        clear: unsafe { clear_value(clear) },
        pc: PcSide::default(),
    };
    let made = unsafe { make(resource, iid, out) };
    if loaded && made == S_OK {
        tokens.object_made(token);
    }
    if made == S_OK && !loaded && !device.is_null() && !out.is_null() {
        let object = unsafe { out.read() }.expose_provenance();
        super::shared::member(object, token, &description);
        if description.dimension != BUFFER {
            super::locks::note_addressed(object, token);
        }
    }
    made
}

/// `Map(subresource, range, out)`: the memory is always mapped; its
/// address is written to `out` when there is one, at an allotment the
/// arena memory its bytes were made from, and the Map noted for the
/// title's lock events, as [`super::locks::mapped`] says; a texture's
/// read-back buffer in its place where [`super::read_backs::read_map`]
/// answers with one. An object at a loaded token has no memory the
/// processor may reach: refused, and said.
///
/// # Safety
///
/// `this` is a live resource; `out` is null or room for a pointer.
unsafe extern "system" fn map(
    this: *mut c_void,
    _subresource: u32,
    range: *const c_void,
    out: *mut *mut c_void,
) -> i32 {
    let resource = unsafe { Object::<Resource>::state(this) };
    if let Some(token) = resource.token() {
        super::tokens::layer().object_misused(token, "mapped for the processor");
        if !out.is_null() {
            unsafe { out.write(std::ptr::null_mut()) };
        }
        return E_INVALIDARG;
    }
    if !out.is_null() {
        let answered = (!resource.is_buffer())
            .then(|| unsafe { super::read_backs::read_map(this.addr(), range, out) })
            .flatten();
        let address = answered
            .or_else(|| crate::memory::allotted::system(resource.address()))
            .unwrap_or_else(|| usize::try_from(resource.address()).unwrap_or(0));
        unsafe { out.write(std::ptr::with_exposed_provenance_mut(address)) };
    }
    super::locks::mapped(this.expose_provenance());
    S_OK
}

/// `Unmap`: the title's lock events, as [`super::locks::unmapped`] says.
///
/// # Safety
///
/// `this` is a live resource.
unsafe extern "system" fn unmap(this: *mut c_void) {
    unsafe { super::locks::unmapped(this.expose_provenance()) };
}

/// A resource's `GetDesc`, which returns a structure: the room for it
/// comes first and the resource second; written to `out`, and `out` given
/// back.
///
/// # Safety
///
/// `out` is null or room for a description; `this` is a live resource.
unsafe extern "system" fn resource_description(
    first: *mut c_void,
    second: *mut c_void,
) -> *mut c_void {
    let (out, this) =
        object::room_and_object(first, second, &[&RESOURCE_TABLE], "ID3D12Resource::GetDesc");
    if !out.is_null() {
        let resource = unsafe { Object::<Resource>::state(this) };
        let room = out.cast::<ResourceDescription>();
        unsafe { room.write_unaligned(resource.description) };
    }
    out
}

/// `GetGPUVirtualAddress`: the address of its memory, the title's own.
///
/// # Safety
///
/// `this` is a live resource.
unsafe extern "system" fn gpu_address(this: *mut c_void) -> u64 {
    unsafe { Object::<Resource>::state(this) }.address()
}

/// `GetHeapProperties(properties, flags)`: its heap's.
///
/// # Safety
///
/// `this` is a live resource; each pointer is null or room for its value.
unsafe extern "system" fn heap_properties(
    this: *mut c_void,
    properties: *mut HeapProperties,
    flags: *mut u32,
) -> i32 {
    let resource = unsafe { Object::<Resource>::state(this) };
    if !properties.is_null() {
        unsafe { properties.write_unaligned(resource.properties) };
    }
    if !flags.is_null() {
        unsafe { flags.write_unaligned(resource.heap_flags) };
    }
    S_OK
}

/// `RegisterPagePoolX(address, pages, handle)`, device slot 74: no handle
/// pointer, no pages or an address 64 KiB does not divide is invalid;
/// else the handle is the pool's index plus 1.
///
/// # Safety
///
/// `handle` is null or room for a handle.
pub unsafe extern "system" fn register_pool(
    _device: *mut c_void,
    address: u64,
    pages: u32,
    handle: *mut u64,
) -> i32 {
    if handle.is_null() || pages == 0 || !address.is_multiple_of(HEAP_ALIGNMENT) {
        return E_INVALIDARG;
    }
    let mut pools = POOLS.lock().unwrap_or_else(PoisonError::into_inner);
    pools.push(Some((address, pages)));
    let given = u64::try_from(pools.len()).unwrap_or(u64::MAX);
    unsafe { handle.write_unaligned(given) };
    S_OK
}

/// `UnregisterPagePoolX(handle)`, device slot 75: a pool registered is let
/// go; any other handle is invalid.
pub extern "system" fn unregister_pool(_device: *mut c_void, handle: u64) -> i32 {
    let mut pools = POOLS.lock().unwrap_or_else(PoisonError::into_inner);
    let entry = usize::try_from(handle)
        .ok()
        .and_then(|handle| handle.checked_sub(1))
        .and_then(|index| pools.get_mut(index));
    match entry {
        Some(pool @ Some(_)) => {
            *pool = None;
            S_OK
        }
        _ => E_INVALIDARG,
    }
}
