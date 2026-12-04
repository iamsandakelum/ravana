//! The title's command allocators, lists and query heaps. A list starts
//! with the console's prefix the title's inlined code reads: the list type
//! at 0x10, then the put pointer and four limits, all zero, so every
//! inline "room left?" check fails and the call comes to the table, words
//! kept free, the root header words of both pipelines, the pipeline shadow
//! the title's state flush writes at 0x544 to 0x564, and room for newer
//! lists' fields up to 0x960; Ravana's own fields follow. Allocators hold
//! nothing; query heaps keep their description.

use std::cell::UnsafeCell;
use std::ffi::c_void;
use std::sync::{Mutex, PoisonError};

use windows::Win32::Graphics::Direct3D12::{
    ID3D12CommandAllocator, ID3D12CommandList, ID3D12DeviceChild, ID3D12GraphicsCommandList,
    ID3D12GraphicsCommandList1, ID3D12GraphicsCommandList2, ID3D12GraphicsCommandList3,
    ID3D12GraphicsCommandList4, ID3D12Object, ID3D12Pageable, ID3D12QueryHeap,
};
use windows::core::{GUID, Interface};

use super::upload::{self, Blocks};
use crate::object::{self, Answers, E_INVALIDARG, Kind, Object, S_OK};

/// The console's List5 id.
const LIST_5: GUID = GUID::from_u128(0x5505_0859_4024_474c_98cf_645b_51dc_4874);

/// The console's List6 id, the one the title asks for.
const LIST_6: GUID = GUID::from_u128(0xc382_7890_4024_474c_98cf_645b_51dc_4874);

/// The bytes of the console's prefix after the list type, from 0x14 to
/// 0x960.
const PREFIX: usize = 0x960 - 0x14;

/// The least alignment of upload memory handed out.
const LEAST_ALIGNMENT: usize = 16;

/// A command allocator: nothing is held by it.
#[repr(C)]
#[derive(Debug)]
pub struct Allocator {
    /// The type of list it serves.
    list_type: u32,
}

impl Answers for Allocator {
    const KIND: Kind = Kind::Allocator;
    const IDS: &'static [GUID] = &[
        ID3D12CommandAllocator::IID,
        ID3D12Pageable::IID,
        ID3D12DeviceChild::IID,
        ID3D12Object::IID,
    ];
}

/// A query heap's description: type, count, node mask.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct QueryHeapDescription {
    /// The kind of query.
    pub kind: u32,
    /// How many queries.
    pub count: u32,
    /// The nodes it is for.
    pub node_mask: u32,
}

/// A query heap: its description alone.
#[repr(C)]
#[derive(Debug)]
pub struct QueryHeap {
    /// Its description.
    description: QueryHeapDescription,
}

impl Answers for QueryHeap {
    const KIND: Kind = Kind::QueryHeap;
    const IDS: &'static [GUID] = &[
        ID3D12QueryHeap::IID,
        ID3D12Pageable::IID,
        ID3D12DeviceChild::IID,
        ID3D12Object::IID,
    ];
}

/// A title list: the console's prefix, then Ravana's fields.
#[repr(C)]
#[derive(Debug)]
pub struct List {
    /// The list type, at 0x10.
    kind: u32,
    /// The rest of the console's prefix, which the title's inlined code
    /// reads and its state flush writes: zero when made.
    prefix: UnsafeCell<[u8; PREFIX]>,
    /// Ravana's fields.
    state: Mutex<ListState>,
}

unsafe impl Sync for List {}

impl Answers for List {
    const KIND: Kind = Kind::List;
    const IDS: &'static [GUID] = &[
        ID3D12CommandList::IID,
        ID3D12GraphicsCommandList::IID,
        ID3D12GraphicsCommandList1::IID,
        ID3D12GraphicsCommandList2::IID,
        ID3D12GraphicsCommandList3::IID,
        ID3D12GraphicsCommandList4::IID,
        LIST_5,
        LIST_6,
        ID3D12DeviceChild::IID,
        ID3D12Object::IID,
    ];
}

/// Ravana's fields of a list.
#[derive(Debug, Default)]
pub struct ListState {
    /// The upload memory handed out since the last reset.
    uploads: Vec<Blocks>,
}

impl Drop for ListState {
    /// Gives the upload memory back.
    fn drop(&mut self) {
        for blocks in self.uploads.drain(..) {
            upload::give_back(blocks);
        }
    }
}

impl List {
    /// A new list of `list_type`, its prefix zero.
    pub fn new(list_type: u32) -> Self {
        Self {
            kind: list_type,
            prefix: UnsafeCell::new([0; PREFIX]),
            state: Mutex::new(ListState::default()),
        }
    }
}

/// The state of the object at `this`.
///
/// # Safety
///
/// `this` is a live object with state `T`.
unsafe fn state<'a, T>(this: *const c_void) -> &'a T {
    unsafe { Object::<T>::state(this) }
}

/// `GetType`: the list type.
///
/// # Safety
///
/// `this` is a live list.
pub unsafe extern "system" fn get_type(this: *mut c_void) -> u32 {
    unsafe { state::<List>(this) }.kind
}

/// `Close`: `S_OK`; the host list, when there is one, is closed.
pub extern "system" fn close(_this: *mut c_void) -> i32 {
    S_OK
}

/// `Reset(allocator, pipeline)` and `ResetX(allocator, pipeline, flags)`:
/// no allocator is invalid; otherwise the list's upload memory is given
/// back and it is open again.
///
/// # Safety
///
/// `this` is a live list.
pub unsafe extern "system" fn reset(
    this: *mut c_void,
    allocator: *mut c_void,
    _pipeline: *mut c_void,
) -> i32 {
    if allocator.is_null() {
        return E_INVALIDARG;
    }
    let list = unsafe { state::<List>(this) };
    let mut fields = list.state.lock().unwrap_or_else(PoisonError::into_inner);
    for blocks in fields.uploads.drain(..) {
        upload::give_back(blocks);
    }
    S_OK
}

/// `AllocateFromCommandAllocatorX(size, alignment)`: upload memory of
/// `size` bytes at an alignment of at least 16, kept with the list until
/// its reset; null for an alignment that is no power of two or a size
/// that overflows.
///
/// # Safety
///
/// `this` is a live list.
pub unsafe extern "system" fn allocate(
    this: *mut c_void,
    size: u64,
    alignment: u64,
) -> *mut c_void {
    let alignment = usize::try_from(alignment).unwrap_or(0).max(LEAST_ALIGNMENT);
    if !alignment.is_power_of_two() {
        return std::ptr::null_mut();
    }
    let Some(length) = usize::try_from(size)
        .ok()
        .and_then(|size| size.checked_add(alignment))
    else {
        return std::ptr::null_mut();
    };
    let Some(blocks) = upload::take(length) else {
        return std::ptr::null_mut();
    };
    let list = unsafe { state::<List>(this) };
    list.state
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .uploads
        .push(blocks);
    std::ptr::with_exposed_provenance_mut(blocks.start.next_multiple_of(alignment))
}

/// A method only profilers or console tuning care for: nothing.
pub extern "system" fn nothing(_this: *mut c_void) {}

/// `DriverHintX(feature, value)`: 0.
pub extern "system" fn driver_hint(_this: *mut c_void) -> u32 {
    0
}

/// `CreateCommandAllocator(type, iid, out)`, device slot 9.
///
/// # Safety
///
/// `iid` is null or an id; `out` is null or room for a pointer.
pub unsafe extern "system" fn create_allocator(
    _device: *mut c_void,
    list_type: u32,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    let made = Object::boxed(&super::methods::ALLOCATOR, Allocator { list_type });
    unsafe { object::give::<Allocator>(made, iid, out) }
}

/// `CreateQueryHeap(description, iid, out)`, device slot 39: the
/// description kept; none is invalid, out left as it is.
///
/// # Safety
///
/// `description` is null or a query heap's description; `iid` is null or
/// an id; `out` is null or room for a pointer.
pub unsafe extern "system" fn create_query_heap(
    _device: *mut c_void,
    description: *const QueryHeapDescription,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    if description.is_null() {
        return E_INVALIDARG;
    }
    let description = unsafe { description.read_unaligned() };
    let made = Object::boxed(&super::methods::QUERY_HEAP, QueryHeap { description });
    unsafe { object::give::<QueryHeap>(made, iid, out) }
}

/// A new list of `list_type` handed to the title as `iid`, in the newer
/// layout when `newer`; lists start open.
///
/// # Safety
///
/// `iid` is null or an id; `out` is null or room for a pointer.
pub unsafe fn make_list(
    list_type: u32,
    newer: bool,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    let made = Object::boxed(super::methods::list_table(newer), List::new(list_type));
    unsafe { object::give::<List>(made, iid, out) }
}

/// A new list of `list_type` handed to the title as `iid`, in the newer
/// layout when the device was made as `ID3D12Device11`.
///
/// # Safety
///
/// `iid` is null or an id; `out` is null or room for a pointer.
unsafe fn give_list(list_type: u32, iid: *const GUID, out: *mut *mut c_void) -> i32 {
    unsafe { make_list(list_type, crate::device::newer_layouts(), iid, out) }
}

/// How many blocks of upload memory the list at `this` holds.
///
/// # Safety
///
/// `this` is a live list.
#[cfg(test)]
pub(crate) unsafe fn uploads(this: *mut c_void) -> usize {
    let list = unsafe { state::<List>(this) };
    list.state
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .uploads
        .len()
}

/// `CreateCommandList(nodes, type, allocator, pipeline, iid, out)`,
/// device slot 12: no allocator is invalid.
///
/// # Safety
///
/// `iid` is null or an id; `out` is null or room for a pointer.
pub unsafe extern "system" fn create_list(
    _device: *mut c_void,
    _nodes: u32,
    list_type: u32,
    allocator: *mut c_void,
    _pipeline: *mut c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    if allocator.is_null() {
        return E_INVALIDARG;
    }
    unsafe { give_list(list_type, iid, out) }
}

/// The console's list description: type, flags, node mask, barrier batch
/// size.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct ListDescription {
    /// The list type.
    pub list_type: u32,
    /// Flags.
    pub flags: u32,
    /// The nodes it is for.
    pub node_mask: u32,
    /// How many barriers the console batches.
    pub barrier_batch: u32,
}

/// `CreateCommandListX(description, allocator, pipeline, iid, out)`,
/// device slot 73: no description or allocator is invalid.
///
/// # Safety
///
/// `description` is null or the console's list description; `iid` is null
/// or an id; `out` is null or room for a pointer.
pub unsafe extern "system" fn create_list_x(
    _device: *mut c_void,
    description: *const ListDescription,
    allocator: *mut c_void,
    _pipeline: *mut c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    if description.is_null() || allocator.is_null() {
        return E_INVALIDARG;
    }
    let description = unsafe { description.read_unaligned() };
    unsafe { give_list(description.list_type, iid, out) }
}
