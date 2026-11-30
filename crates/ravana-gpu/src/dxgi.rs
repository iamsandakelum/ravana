//! The DXGI side of the device: one adapter with one output, reached from
//! the device by interface query. Tables follow the PC interfaces' order,
//! with the console's own methods where the console puts them.

use std::ffi::c_void;

use windows::Win32::Graphics::Dxgi::{
    IDXGIAdapter, IDXGIAdapter1, IDXGIAdapter2, IDXGIDevice, IDXGIDevice1, IDXGIDevice2,
    IDXGIFactory, IDXGIFactory1, IDXGIFactory2, IDXGIObject, IDXGIOutput,
};
use windows::core::{GUID, IUnknown, Interface};

use crate::object::{
    E_INVALIDARG, E_NOINTERFACE, E_POINTER, NOT_FOUND, Object, S_OK, SLOTS, Table, fixed_count,
};

/// `DXGI_ERROR_MORE_DATA`.
const MORE_DATA: i32 = 0x887A_0003_u32.cast_signed();

/// AMD's PCI vendor id, as the console's GPU reports.
const AMD: u32 = 0x1002;

/// The display mode the game is offered: 1440p, the Series X's own render
/// size. It does not set the game's output: the game still makes 3840x2160
/// front buffers, which the presenter scales to the display.
const MODE_SIZE: (u32, u32) = (2560, 1440);

/// The refresh rate offered: 60 Hz, which keeps the game on its 30 fps
/// cadence.
const REFRESH: u32 = 60;

/// Kinds of DXGI object, for their tables.
mod part {
    /// The DXGI device.
    pub(super) const DEVICE: u8 = 20;
    /// The adapter.
    pub(super) const ADAPTER: u8 = 21;
    /// The factory.
    pub(super) const FACTORY: u8 = 22;
    /// The output.
    pub(super) const OUTPUT: u8 = 23;
}

/// The DXGI device's ids.
const DEVICE_IIDS: [GUID; 5] = [
    IUnknown::IID,
    IDXGIObject::IID,
    IDXGIDevice::IID,
    IDXGIDevice1::IID,
    IDXGIDevice2::IID,
];

/// The adapter's ids.
const ADAPTER_IIDS: [GUID; 5] = [
    IUnknown::IID,
    IDXGIObject::IID,
    IDXGIAdapter::IID,
    IDXGIAdapter1::IID,
    IDXGIAdapter2::IID,
];

/// The factory's ids.
const FACTORY_IIDS: [GUID; 5] = [
    IUnknown::IID,
    IDXGIObject::IID,
    IDXGIFactory::IID,
    IDXGIFactory1::IID,
    IDXGIFactory2::IID,
];

/// The output's ids.
const OUTPUT_IIDS: [GUID; 3] = [IUnknown::IID, IDXGIObject::IID, IDXGIOutput::IID];

/// The DXGI device's table.
static DEVICE_TABLE: Table = Table({
    let mut slots = base(crate::object::missing_slots!(part::DEVICE));
    slots[0] = device_query as *const ();
    slots[6] = device_parent as *const ();
    slots[7] = device_adapter as *const ();
    slots
});

/// The adapter's table.
static ADAPTER_TABLE: Table = Table({
    let mut slots = base(crate::object::missing_slots!(part::ADAPTER));
    slots[0] = adapter_query as *const ();
    slots[6] = adapter_parent as *const ();
    slots[7] = adapter_outputs as *const ();
    slots[8] = adapter_description as *const ();
    slots
});

/// The factory's table.
static FACTORY_TABLE: Table = Table({
    let mut slots = base(crate::object::missing_slots!(part::FACTORY));
    slots[0] = factory_query as *const ();
    slots[7] = factory_adapters as *const ();
    slots[12] = factory_adapters as *const ();
    slots
});

/// The output's table.
static OUTPUT_TABLE: Table = Table({
    let mut slots = base(crate::object::missing_slots!(part::OUTPUT));
    slots[0] = output_query as *const ();
    slots[6] = output_parent as *const ();
    slots[21] = modes as *const ();
    slots
});

/// The DXGI device.
static DEVICE: Object<()> = Object::fixed(&DEVICE_TABLE, ());

/// The adapter.
static ADAPTER: Object<()> = Object::fixed(&ADAPTER_TABLE, ());

/// The factory.
static FACTORY: Object<()> = Object::fixed(&FACTORY_TABLE, ());

/// The output.
static OUTPUT: Object<()> = Object::fixed(&OUTPUT_TABLE, ());

/// `DXGI_ADAPTER_DESC`.
#[repr(C)]
#[derive(Debug)]
struct AdapterDescription {
    /// The adapter's name.
    name: [u16; 128],
    /// PCI vendor id.
    vendor: u32,
    /// PCI device id.
    device: u32,
    /// PCI subsystem id.
    subsystem: u32,
    /// PCI revision.
    revision: u32,
    /// Dedicated video memory.
    dedicated_video: usize,
    /// Dedicated system memory.
    dedicated_system: usize,
    /// Shared system memory.
    shared_system: usize,
    /// The adapter's locally unique id.
    luid: [u32; 2],
}

/// A display mode as the console lists it.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
struct Mode {
    /// Width.
    width: u32,
    /// Height.
    height: u32,
    /// Refresh rate as a fraction.
    refresh: [u32; 2],
    /// Format.
    format: u32,
    /// Scanline order: progressive.
    scanlines: u32,
    /// Scaling.
    scaling: u32,
    /// Flags.
    flags: u32,
}

/// A table with `IUnknown` counts and `IDXGIObject`'s data methods filled
/// in; `QueryInterface` and `GetParent` are each object's own.
#[expect(
    clippy::large_types_passed_by_value,
    reason = "a constant table built at compile time"
)]
const fn base(missing: [*const (); SLOTS]) -> [*const (); SLOTS] {
    let mut slots = missing;
    slots[1] = fixed_count as *const ();
    slots[2] = fixed_count as *const ();
    slots[3] = accept as *const ();
    slots[4] = accept as *const ();
    slots[5] = no_data as *const ();
    slots
}

/// The pointer the game gets for a static object.
fn pointer(object: &'static Object<()>) -> *mut c_void {
    std::ptr::from_ref(object).cast_mut().cast()
}

/// Answers `iid` with `object` when it is one of `known`.
///
/// # Safety
///
/// `iid` is null or an interface id; `out` is null or room for a pointer.
unsafe fn answer(
    iid: *const GUID,
    known: &[GUID],
    object: *mut c_void,
    out: *mut *mut c_void,
) -> i32 {
    if out.is_null() {
        return E_POINTER;
    }
    let asked = (!iid.is_null()).then(|| unsafe { iid.read_unaligned() });
    let found = asked.is_some_and(|asked| known.contains(&asked));
    unsafe { out.write(if found { object } else { std::ptr::null_mut() }) };
    if found { S_OK } else { E_NOINTERFACE }
}

/// The DXGI device when `iid` names one of its interfaces.
pub(crate) fn device_for(iid: GUID) -> Option<*mut c_void> {
    DEVICE_IIDS[2..].contains(&iid).then(|| pointer(&DEVICE))
}

/// `SetPrivateData` and `SetPrivateDataInterface`: accepted.
extern "system" fn accept(_this: *mut c_void) -> i32 {
    S_OK
}

/// `GetPrivateData`: nothing kept.
extern "system" fn no_data(_this: *mut c_void) -> i32 {
    NOT_FOUND
}

/// The DXGI device's `QueryInterface`, which also answers for the
/// Direct3D 12 device.
///
/// # Safety
///
/// `iid` is null or an interface id; `out` is null or room for a pointer.
unsafe extern "system" fn device_query(
    this: *mut c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    let found = unsafe { answer(iid, &DEVICE_IIDS, this, out) };
    if found == S_OK {
        return found;
    }
    unsafe { crate::device::answer(iid, out) }
}

/// The DXGI device's `GetParent`: the adapter.
///
/// # Safety
///
/// `iid` is null or an interface id; `out` is null or room for a pointer.
unsafe extern "system" fn device_parent(
    _this: *mut c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    unsafe { answer(iid, &ADAPTER_IIDS, pointer(&ADAPTER), out) }
}

/// `IDXGIDevice::GetAdapter`.
///
/// # Safety
///
/// `out` is null or room for a pointer.
unsafe extern "system" fn device_adapter(_this: *mut c_void, out: *mut *mut c_void) -> i32 {
    if out.is_null() {
        return E_POINTER;
    }
    unsafe { out.write(pointer(&ADAPTER)) };
    S_OK
}

/// The adapter's `QueryInterface`.
///
/// # Safety
///
/// `iid` is null or an interface id; `out` is null or room for a pointer.
unsafe extern "system" fn adapter_query(
    this: *mut c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    unsafe { answer(iid, &ADAPTER_IIDS, this, out) }
}

/// The adapter's `GetParent`: the factory.
///
/// # Safety
///
/// `iid` is null or an interface id; `out` is null or room for a pointer.
unsafe extern "system" fn adapter_parent(
    _this: *mut c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    unsafe { answer(iid, &FACTORY_IIDS, pointer(&FACTORY), out) }
}

/// `EnumOutputs`: one output.
///
/// # Safety
///
/// `out` is null or room for a pointer.
unsafe extern "system" fn adapter_outputs(
    _this: *mut c_void,
    index: u32,
    out: *mut *mut c_void,
) -> i32 {
    unsafe { enumerate(index, pointer(&OUTPUT), out) }
}

/// `IDXGIAdapter::GetDesc`: the console's AMD GPU with the game's memory
/// split.
///
/// # Safety
///
/// `out` is null or room for a description.
unsafe extern "system" fn adapter_description(
    _this: *mut c_void,
    out: *mut AdapterDescription,
) -> i32 {
    if out.is_null() {
        return E_INVALIDARG;
    }
    let mut name = [0_u16; 128];
    for (slot, unit) in name.iter_mut().zip("Ravana console GPU".encode_utf16()) {
        *slot = unit;
    }
    let (optimal, standard) = crate::console().title_memory();
    let description = AdapterDescription {
        name,
        vendor: AMD,
        device: 0,
        subsystem: 0,
        revision: 0,
        dedicated_video: optimal,
        dedicated_system: 0,
        shared_system: standard,
        luid: [1, 0],
    };
    unsafe { out.write_unaligned(description) };
    S_OK
}

/// The factory's `QueryInterface`.
///
/// # Safety
///
/// `iid` is null or an interface id; `out` is null or room for a pointer.
unsafe extern "system" fn factory_query(
    this: *mut c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    unsafe { answer(iid, &FACTORY_IIDS, this, out) }
}

/// `EnumAdapters` and `EnumAdapters1`: one adapter.
///
/// # Safety
///
/// `out` is null or room for a pointer.
unsafe extern "system" fn factory_adapters(
    _this: *mut c_void,
    index: u32,
    out: *mut *mut c_void,
) -> i32 {
    unsafe { enumerate(index, pointer(&ADAPTER), out) }
}

/// The output's `QueryInterface`.
///
/// # Safety
///
/// `iid` is null or an interface id; `out` is null or room for a pointer.
unsafe extern "system" fn output_query(
    this: *mut c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    unsafe { answer(iid, &OUTPUT_IIDS, this, out) }
}

/// The output's `GetParent`: the adapter.
///
/// # Safety
///
/// `iid` is null or an interface id; `out` is null or room for a pointer.
unsafe extern "system" fn output_parent(
    _this: *mut c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    unsafe { answer(iid, &ADAPTER_IIDS, pointer(&ADAPTER), out) }
}

/// The console's display mode list `(format, flags, count, modes)`: the
/// count alone when `modes` is null; as DXGI, a short buffer gets what fits
/// and `DXGI_ERROR_MORE_DATA`.
///
/// # Safety
///
/// `count` is null or the game's count; `modes` is null or room for that
/// many modes.
unsafe extern "system" fn modes(
    _this: *mut c_void,
    _format: u32,
    _flags: u32,
    count: *mut u32,
    modes: *mut Mode,
) -> i32 {
    if count.is_null() {
        return E_INVALIDARG;
    }
    if modes.is_null() {
        unsafe { count.write_unaligned(1) };
        return S_OK;
    }
    if unsafe { count.read_unaligned() } == 0 {
        return MORE_DATA;
    }
    let mode = Mode {
        width: MODE_SIZE.0,
        height: MODE_SIZE.1,
        refresh: [REFRESH, 1],
        format: 0,
        scanlines: 1,
        scaling: 0,
        flags: 0,
    };
    unsafe { modes.write_unaligned(mode) };
    unsafe { count.write_unaligned(1) };
    S_OK
}

/// The one item of an enumeration, or `DXGI_ERROR_NOT_FOUND` past it with
/// the output cleared.
///
/// # Safety
///
/// `out` is null or room for a pointer.
unsafe fn enumerate(index: u32, item: *mut c_void, out: *mut *mut c_void) -> i32 {
    if out.is_null() {
        return E_POINTER;
    }
    if index != 0 {
        unsafe { out.write(std::ptr::null_mut()) };
        return NOT_FOUND;
    }
    unsafe { out.write(item) };
    S_OK
}

#[cfg(test)]
mod tests {
    use std::ffi::c_void;

    use windows::Win32::Graphics::Dxgi::IDXGIDevice;
    use windows::core::Interface;

    use super::{AdapterDescription, Mode, adapter_outputs, device_adapter, device_for, modes};

    /// The walk the game makes: DXGI device, adapter, output, mode list.
    #[test]
    fn device_to_modes() {
        assert_eq!(size_of::<AdapterDescription>(), 0x130);
        assert_eq!(size_of::<Mode>(), 32);
        let device = device_for(IDXGIDevice::IID).unwrap();
        let mut adapter: *mut c_void = std::ptr::null_mut();
        assert_eq!(unsafe { device_adapter(device, &raw mut adapter) }, 0);
        let mut output: *mut c_void = std::ptr::null_mut();
        assert_eq!(unsafe { adapter_outputs(adapter, 0, &raw mut output) }, 0);
        assert!(unsafe { adapter_outputs(adapter, 1, &raw mut output) } < 0);
        let mut count = 0_u32;
        assert_eq!(
            unsafe { modes(output, 0, 0, &raw mut count, std::ptr::null_mut()) },
            0
        );
        assert_eq!(count, 1);
    }
}
