//! Spec 08 cases 8.5, 8.6, 8.37, 8.38 and 8.46: the device made, its ids
//! and layouts, the refused deserializers and the removal reason.

use std::ffi::c_void;

use windows::Win32::Graphics::Direct3D12::{
    ID3D12Device, ID3D12Device5, ID3D12Device11, ID3D12Fence, ID3D12Resource,
};
use windows::core::{GUID, Interface};

use super::{Bare, ask, method};
use crate::device::{self, Fields};
use crate::object::{E_INVALIDARG, E_NOINTERFACE, E_NOTIMPL, Object, S_FALSE, S_OK};
use crate::resource::HeapProperties;

/// A deserializer: a description and an id in, a pipeline out.
type Deserialize =
    unsafe extern "system" fn(*mut c_void, *const c_void, *const GUID, *mut *mut c_void) -> i32;

/// `CreateCommittedResource(properties, flags, description, state, clear,
/// iid, out)`.
type Committed = unsafe extern "system" fn(
    *mut c_void,
    *const HeapProperties,
    u32,
    *const c_void,
    u32,
    *const c_void,
    *const GUID,
    *mut *mut c_void,
) -> i32;

/// `CreateFence(initial, flags, iid, out)`.
type MakeFence =
    unsafe extern "system" fn(*mut c_void, u64, u32, *const GUID, *mut *mut c_void) -> i32;

/// The resource at an address: (address, description, layout, clear, iid,
/// out).
type At = unsafe extern "system" fn(
    *mut c_void,
    u64,
    *const c_void,
    u32,
    *const c_void,
    *const GUID,
    *mut *mut c_void,
) -> i32;

/// Creates the device as `id`, its parameters naming interface version
/// `version`: the result and what came out.
fn create(id: &GUID, version: u32) -> (i32, *mut c_void) {
    let parameters = [version, 0x40, 0x80, 0, 0, 0];
    let mut out = std::ptr::null_mut();
    let result = unsafe {
        device::create(
            std::ptr::null_mut(),
            parameters.as_ptr().cast(),
            id,
            &raw mut out,
        )
    };
    (result, out)
}

/// Cases 8.5 and 8.46: made as `ID3D12Device` with version 2.4, or with
/// another version, the one device of 0x58 bytes comes back, its byte at
/// 0x18 not zero; an id it does not have is refused, missing parameters
/// or id are invalid, and no room for the device says so; it has one
/// node, and an unwritten slot fails.
#[test]
fn the_device_is_made() {
    assert_eq!(size_of::<Object<Fields>>(), 0x58);
    let (result, made) = create(&ID3D12Device::IID, 0x0002_0004);
    assert_eq!((result, made), (S_OK, device::address()));
    let marker = unsafe { made.cast::<u8>().add(0x18) };
    assert_ne!(unsafe { marker.read() }, 0);
    assert_eq!(create(&ID3D12Device::IID, 0x0002_0003), (S_OK, made));
    assert_eq!(create(&GUID::zeroed(), 0x0002_0004).0, E_NOINTERFACE);
    let parameters = [0x0002_0004_u32];
    let mut out = std::ptr::null_mut();
    let no_id = unsafe {
        device::create(
            std::ptr::null_mut(),
            parameters.as_ptr().cast(),
            std::ptr::null(),
            &raw mut out,
        )
    };
    let no_parameters = unsafe {
        device::create(
            std::ptr::null_mut(),
            std::ptr::null(),
            &ID3D12Device::IID,
            &raw mut out,
        )
    };
    assert_eq!((no_id, no_parameters), (E_INVALIDARG, E_INVALIDARG));
    let nowhere = unsafe {
        device::create(
            std::ptr::null_mut(),
            parameters.as_ptr().cast(),
            &ID3D12Device::IID,
            std::ptr::null_mut(),
        )
    };
    assert_eq!(nowhere, S_FALSE);
    let node_count: unsafe extern "system" fn(*mut c_void) -> u32 = unsafe { method(made, 0x38) };
    assert_eq!(unsafe { node_count(made) }, 1);
    let unwritten: Bare = unsafe { method(made, 0xF8) };
    assert_eq!(unsafe { unwritten() }, E_NOTIMPL);
}

/// Case 8.6: made as `ID3D12Device11`, the same device comes back with
/// the newer layouts on; asked for `ID3D12Device5` it answers itself, and
/// a slot past the known interfaces fails.
#[test]
fn the_newest_device_turns_newer_layouts_on() {
    let (result, made) = create(&ID3D12Device11::IID, 0x0002_0004);
    assert_eq!((result, made), (S_OK, device::address()));
    assert!(device::newer_layouts());
    assert_eq!(ask(made, 0, &ID3D12Device5::IID), (S_OK, made));
    let unwritten: Bare = unsafe { method(made, 0x4B0) };
    assert_eq!(unsafe { unwritten() }, E_NOTIMPL);
}

/// Case 8.37: both deserializers refuse with their out nulled, again and
/// again.
#[test]
fn deserializers_are_refused() {
    let made = device::address();
    let description = [0x11_u64, 0x22, 0x33];
    for offset in [0x1C8, 0x218] {
        let deserialize: Deserialize = unsafe { method(made, offset) };
        for _ in 0..3 {
            let mut out = std::ptr::dangling_mut::<c_void>();
            let result = unsafe {
                deserialize(
                    made,
                    description.as_ptr().cast(),
                    &ID3D12Device::IID,
                    &raw mut out,
                )
            };
            assert_eq!(result, E_NOTIMPL);
            assert!(out.is_null());
        }
    }
}

/// Every creator in the device's table is its told stand-in, which
/// answers as the creator does: a fence made through 0x120 is handed out,
/// its room written; a committed resource with no heap properties at 0xd8
/// and a resource at address 0 at 0x428 are invalid, their rooms left as
/// the title had them.
#[test]
fn creators_answer_through_their_stand_ins() {
    let made = device::address();
    let stand_ins: [(usize, *const ()); 20] = [
        (0x40, crate::made::queue as *const ()),
        (0x48, crate::made::allocator as *const ()),
        (0x50, crate::made::graphics as *const ()),
        (0x58, crate::made::compute as *const ()),
        (0x60, crate::made::list as *const ()),
        (0x70, crate::made::descriptor_heap as *const ()),
        (0x80, crate::made::root_signature as *const ()),
        (0xD8, crate::made::committed as *const ()),
        (0xE0, crate::made::heap as *const ()),
        (0xE8, crate::made::placed as *const ()),
        (0x120, crate::made::fence as *const ()),
        (0x138, crate::made::query_heap as *const ()),
        (0x148, crate::made::command_signature as *const ()),
        (0x180, crate::made::queue_x as *const ()),
        (0x1F0, crate::made::compute_x as *const ()),
        (0x248, crate::made::list_x as *const ()),
        (0x260, crate::made::committed_x as *const ()),
        (0x2B0, crate::made::stream as *const ()),
        (0x3F8, crate::made::committed_3 as *const ()),
        (0x428, crate::made::at as *const ()),
    ];
    for (offset, stand_in) in stand_ins {
        let held: *const () = unsafe { method(made, offset) };
        assert_eq!(held, stand_in, "slot {offset:#x}");
    }
    let fence: MakeFence = unsafe { method(made, 0x120) };
    let mut out = std::ptr::null_mut();
    let result = unsafe { fence(made, 7, 0, &ID3D12Fence::IID, &raw mut out) };
    assert_eq!(result, S_OK);
    assert!(!out.is_null());
    let release: unsafe extern "system" fn(*mut c_void) -> u32 = unsafe { method(out, 0x10) };
    assert_eq!(unsafe { release(out) }, 0);
    let left = std::ptr::dangling_mut::<c_void>();
    let committed: Committed = unsafe { method(made, 0xD8) };
    let mut room = left;
    let description = [0_u64; 7];
    let result = unsafe {
        committed(
            made,
            std::ptr::null(),
            0,
            description.as_ptr().cast(),
            0,
            std::ptr::null(),
            &ID3D12Resource::IID,
            &raw mut room,
        )
    };
    assert_eq!((result, room), (E_INVALIDARG, left));
    let at: At = unsafe { method(made, 0x428) };
    let result = unsafe {
        at(
            made,
            0,
            description.as_ptr().cast(),
            0,
            std::ptr::null(),
            &ID3D12Resource::IID,
            &raw mut room,
        )
    };
    assert_eq!((result, room), (E_INVALIDARG, left));
}

/// Case 8.38: with no host device removed, the removal reason is `S_OK`,
/// and the debugging setting at 0x228 is accepted.
#[test]
fn a_healthy_device_was_not_removed() {
    let made = device::address();
    let removed: unsafe extern "system" fn(*mut c_void) -> i32 = unsafe { method(made, 0x128) };
    assert_eq!(unsafe { removed(made) }, S_OK);
    let setting: unsafe extern "system" fn(*mut c_void) -> i32 = unsafe { method(made, 0x228) };
    assert_eq!(unsafe { setting(made) }, S_OK);
}

/// Spec 07 case 8.5: through device slot 26, a read-back heap on no
/// nodes is custom, written back, in the one pool, on node 1; the card's
/// own memory is not mapped for the processor; an unknown kind is left
/// unknown. The answer's room comes first and the device second, as the
/// title passes them, and the device is left as it was.
#[test]
fn custom_heap_properties() {
    let made = device::address();
    let call: unsafe extern "system" fn(
        *mut HeapProperties,
        *mut c_void,
        u32,
        i32,
    ) -> *mut HeapProperties = unsafe { method(made, 0xD0) };
    let table = unsafe { made.cast::<usize>().read() };
    let mut given = HeapProperties::default();
    assert_eq!(unsafe { call(&raw mut given, made, 0, 3) }, &raw mut given);
    let read_back = HeapProperties {
        kind: 4,
        cpu_page: 3,
        pool: 1,
        creation_nodes: 1,
        visible_nodes: 1,
    };
    assert_eq!(given, read_back);
    unsafe { call(&raw mut given, made, 2, 1) };
    assert_eq!(
        (given.cpu_page, given.pool, given.creation_nodes),
        (1, 1, 2)
    );
    unsafe { call(&raw mut given, made, 1, 9) };
    assert_eq!((given.kind, given.cpu_page, given.pool), (4, 0, 0));
    assert_eq!(unsafe { made.cast::<usize>().read() }, table);
}
