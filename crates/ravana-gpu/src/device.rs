//! The device the game gets from device creation, laid out as its inlined
//! code expects: the object header, then the device fields. Its table
//! starts like the PC device interface, with the console's own methods
//! after; slots Ravana has not written log their offset and fail.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::Graphics::Direct3D12::{
    ID3D12Device, ID3D12Device1, ID3D12Device2, ID3D12Device3, ID3D12Device4, ID3D12Device5,
    ID3D12Device6, ID3D12Device7, ID3D12Device8, ID3D12Device9, ID3D12Device10, ID3D12Device11,
    ID3D12Object,
};
use windows::core::{GUID, IUnknown, Interface};

use crate::object::{
    E_INVALIDARG, E_NOINTERFACE, E_NOTIMPL, E_POINTER, Object, S_FALSE, S_OK, SLOTS, Table,
    fixed_count, kind, missing_slots,
};
use crate::{descriptor, features, fence, frame, list, pipeline, queue, resource, sampler, target};

/// The interface version the layouts are known for: 2.4.
const KNOWN_VERSION: u32 = 0x0002_0004;

/// The interface ids the device answers to.
const IIDS: [GUID; 14] = [
    IUnknown::IID,
    ID3D12Object::IID,
    ID3D12Device::IID,
    ID3D12Device1::IID,
    ID3D12Device2::IID,
    ID3D12Device3::IID,
    ID3D12Device4::IID,
    ID3D12Device5::IID,
    ID3D12Device6::IID,
    ID3D12Device7::IID,
    ID3D12Device8::IID,
    ID3D12Device9::IID,
    ID3D12Device10::IID,
    ID3D12Device11::IID,
];

/// The device's method table.
static TABLE: Table = Table({
    let mut slots: [*const (); SLOTS] = missing_slots!(kind::DEVICE);
    slots[0] = query as *const ();
    slots[1] = fixed_count as *const ();
    slots[2] = fixed_count as *const ();
    slots[7] = node_count as *const ();
    slots[8] = queue::create as *const ();
    slots[9] = list::create_allocator as *const ();
    slots[10] = pipeline::create_graphics as *const ();
    slots[11] = pipeline::create_compute as *const ();
    slots[12] = list::create_list as *const ();
    slots[13] = features::check as *const ();
    slots[14] = descriptor::create_heap as *const ();
    slots[15] = descriptor::increment_size as *const ();
    slots[16] = pipeline::create_root_signature as *const ();
    slots[17] = descriptor::create_constant_buffer_view as *const ();
    slots[18] = descriptor::create_shader_resource_view as *const ();
    slots[19] = descriptor::create_unordered_access_view as *const ();
    slots[20] = target::create_render_target_view as *const ();
    slots[21] = target::create_depth_stencil_view as *const ();
    slots[22] = sampler::create_sampler as *const ();
    slots[23] = descriptor::copy as *const ();
    slots[24] = descriptor::copy_simple as *const ();
    slots[25] = resource::allocation_info as *const ();
    slots[26] = resource::custom_heap_properties as *const ();
    slots[27] = resource::create_committed as *const ();
    slots[28] = resource::create_heap as *const ();
    slots[29] = resource::create_placed as *const ();
    slots[36] = fence::create as *const ();
    slots[37] = removed_reason as *const ();
    slots[38] = resource::copyable_footprints as *const ();
    slots[39] = pipeline::create_query_heap as *const ();
    slots[41] = pipeline::create_command_signature as *const ();
    slots[48] = queue::create_x as *const ();
    slots[57] = pipeline::deserialize_graphics as *const ();
    slots[61] = sampler::create_sampler_x as *const ();
    slots[62] = pipeline::create_compute_x as *const ();
    slots[67] = pipeline::deserialize_compute as *const ();
    slots[69] = accept as *const ();
    slots[70] = descriptor::create_placed_shader_resource_view as *const ();
    slots[71] = descriptor::create_placed_unordered_access_view as *const ();
    slots[73] = list::create_list_x as *const ();
    slots[74] = resource::register_page_pool as *const ();
    slots[75] = resource::unregister_page_pool as *const ();
    slots[76] = resource::create_committed as *const ();
    slots[78] = frame::set_interval as *const ();
    slots[79] = frame::schedule as *const ();
    slots[80] = frame::wait as *const ();
    slots[81] = frame::statistics as *const ();
    slots[86] = pipeline::create_stream as *const ();
    slots[108] = resource::allocation_info2 as *const ();
    slots[55] = unknown_1b8 as *const ();
    slots[127] = resource::create_committed3 as *const ();
    slots[133] = resource::create_at_address as *const ();
    slots
});

/// The fields the game's inlined code reads after the header.
#[repr(C)]
#[derive(Debug)]
pub(crate) struct DeviceFields {
    /// GPU address of a null constant buffer; none.
    null_constant_buffer: u64,
    /// Byte 0 non-zero: calls the game would otherwise inline come to the
    /// table. The rest is reserved.
    out_of_line: [u32; 16],
}

/// The one device, as on the console.
static DEVICE: Object<DeviceFields> = Object::fixed(
    &TABLE,
    DeviceFields {
        null_constant_buffer: 0,
        out_of_line: [1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
    },
);

/// The device as the game sees it.
pub(crate) fn pointer() -> *mut c_void {
    std::ptr::from_ref(&DEVICE).cast_mut().cast()
}

/// Hands the device to the game as `iid`.
///
/// # Safety
///
/// `iid` is null or an interface id; `out` is null or room for a pointer.
pub(crate) unsafe fn answer(iid: *const GUID, out: *mut *mut c_void) -> i32 {
    unsafe { query(pointer(), iid, out) }
}

/// `D3D12XboxCreateDevice(adapter, parameters, iid, out)`: the shared
/// device. The parameters start with the interface version; the ring and
/// scratch sizes after it mean nothing here.
///
/// # Safety
///
/// `parameters` is null or the game's parameters; `iid` is null or an
/// interface id; `out` is null or room for a pointer.
pub(crate) unsafe extern "system" fn create(
    _adapter: *mut c_void,
    parameters: *const u32,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    if parameters.is_null() || iid.is_null() {
        return E_INVALIDARG;
    }
    let version = unsafe { parameters.read_unaligned() };
    if version == KNOWN_VERSION {
        tracing::info!(target: "d3d12", "the game created its graphics device");
    } else {
        tracing::warn!(
            target: "d3d12",
            version = format_args!("{version:#x}"),
            "the game asked for a graphics interface version Ravana's layouts were not checked against"
        );
    }
    if out.is_null() {
        return S_FALSE;
    }
    unsafe { answer(iid, out) }
}

/// The device's `QueryInterface`.
///
/// # Safety
///
/// `iid` is null or an interface id; `out` is null or room for a pointer.
unsafe extern "system" fn query(this: *mut c_void, iid: *const GUID, out: *mut *mut c_void) -> i32 {
    if out.is_null() {
        return E_POINTER;
    }
    let asked = (!iid.is_null()).then(|| unsafe { iid.read_unaligned() });
    if asked.is_some_and(|asked| IIDS.contains(&asked)) {
        unsafe { out.write(this) };
        return S_OK;
    }
    if let Some(dxgi) = asked.and_then(crate::dxgi::device_for) {
        unsafe { out.write(dxgi) };
        return S_OK;
    }
    tracing::debug!(
        target: "d3d12",
        iid = asked.map_or_else(String::new, |id| format!("{id:?}")),
        "the device was asked for an interface it does not have"
    );
    unsafe { out.write(std::ptr::null_mut()) };
    E_NOINTERFACE
}

/// `GetNodeCount`: one GPU.
extern "system" fn node_count(_this: *mut c_void) -> u32 {
    1
}

/// `GetDeviceRemovedReason`: never removed.
extern "system" fn removed_reason(_this: *mut c_void) -> i32 {
    S_OK
}

/// Methods that only configure console debugging: accepted.
extern "system" fn accept(_this: *mut c_void) -> i32 {
    S_OK
}

/// Device method 0x1b8, which Ravana does not know: the first call's
/// arguments, and the first words where each points when it is readable,
/// are logged; it fails as methods Ravana lacks do.
extern "system" fn unknown_1b8(
    _this: *mut c_void,
    first: u64,
    second: u64,
    third: u64,
    fourth: u64,
    fifth: u64,
    sixth: u64,
) -> i32 {
    static LOGGED: AtomicBool = AtomicBool::new(false);
    if !LOGGED.swap(true, Ordering::Relaxed) {
        let arguments = [first, second, third, fourth, fifth, sixth];
        let memory = arguments.map(|argument| {
            usize::try_from(argument)
                .ok()
                .filter(|&address| ravana_sys::vm::readable(address, 64))
                .map(|address| unsafe {
                    std::ptr::with_exposed_provenance::<[u32; 16]>(address).read_unaligned()
                })
        });
        let callers = crate::watch::callers();
        tracing::warn!(
            target: "d3d12",
            arguments = format_args!("{arguments:#x?}"),
            memory = format_args!("{memory:08x?}"),
            callers = format_args!("{callers:#x?}"),
            "device method 0x1b8, which Ravana does not know, was called"
        );
    }
    E_NOTIMPL
}

#[cfg(test)]
mod tests {
    use std::ffi::c_void;

    use windows::Win32::Graphics::Direct3D12::ID3D12Device11;
    use windows::core::Interface;

    use super::{DeviceFields, create};

    /// The device is the console's 0x58 bytes and is created as
    /// `ID3D12Device11`.
    #[test]
    fn creation() {
        assert_eq!(16 + size_of::<DeviceFields>(), 0x58);
        let parameters = [0x0002_0004_u32, 0, 0, 0];
        let iid = ID3D12Device11::IID;
        let mut device: *mut c_void = std::ptr::null_mut();
        let result = unsafe {
            create(
                std::ptr::null_mut(),
                parameters.as_ptr(),
                &raw const iid,
                &raw mut device,
            )
        };
        assert_eq!(result, 0);
        assert!(!device.is_null());
    }
}
