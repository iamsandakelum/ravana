//! The one device the title gets: a static object laid out as the title's
//! inlined code reads it (the header, the address of a null constant
//! buffer, then sixteen words whose first byte is not zero, so that the
//! inlined fast paths call the table instead), answering the device ids
//! the console knows, turning the newer layouts of queues and lists on
//! when the title asks for the newest device, and refusing the two
//! pipeline deserializers.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use windows::Win32::Graphics::Direct3D12::{
    ID3D12Device, ID3D12Device1, ID3D12Device2, ID3D12Device3, ID3D12Device4, ID3D12Device5,
    ID3D12Device6, ID3D12Device7, ID3D12Device11,
};
use windows::Win32::Graphics::Dxgi::{IDXGIDevice, IDXGIDevice1, IDXGIDevice2};
use windows::core::{GUID, Interface};

use crate::object::{
    self, E_INVALIDARG, E_NOINTERFACE, E_NOTIMPL, Kind, Object, S_FALSE, S_OK, Table,
    unwritten_slots,
};

/// The interface version the console's layouts were checked against: 2.4.
const KNOWN_VERSION: u32 = 0x0002_0004;

/// The id the console lists as the device's eighth level, which is not
/// the PC's.
const EIGHTH: GUID = GUID::from_u128(0x728f_1fa2_ea11_4a9f_9b52_9b42_a484_d5c9);

/// The ids the device answers to besides `IUnknown`: `ID3D12Device`, its
/// levels 1 to 7, the console's eighth and 11; not 9 or 10.
pub const IDS: [GUID; 10] = [
    ID3D12Device::IID,
    ID3D12Device1::IID,
    ID3D12Device2::IID,
    ID3D12Device3::IID,
    ID3D12Device4::IID,
    ID3D12Device5::IID,
    ID3D12Device6::IID,
    ID3D12Device7::IID,
    EIGHTH,
    ID3D12Device11::IID,
];

/// The DXGI device's ids, answered by the DXGI device.
const DXGI_IDS: [GUID; 3] = [IDXGIDevice::IID, IDXGIDevice1::IID, IDXGIDevice2::IID];

/// The calls before refused deserializations are only warned of at powers
/// of two.
const WARNED_CALLS: u64 = 4;

/// Whether queues and lists made from now on take the newer layouts.
static NEWER: AtomicBool = AtomicBool::new(false);

/// Calls of the two refused deserializers.
static REFUSED: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// What the title's inlined code reads after the header.
#[repr(C)]
#[derive(Debug)]
pub struct Fields {
    /// The GPU address of a null constant buffer: none.
    null_constant_buffer: u64,
    /// The first byte not zero: what the title would inline comes to the
    /// table.
    out_of_line: [u32; 16],
}

/// The device's table.
pub(crate) static TABLE: Table = Table({
    let mut slots = object::table(
        unwritten_slots!(Kind::Device),
        query as *const (),
        object::release_fixed as *const (),
    );
    slots[7] = node_count as *const ();
    slots[8] = crate::queue::create as *const ();
    slots[9] = crate::list::object::create_allocator as *const ();
    slots[10] = crate::pipeline::create_graphics as *const ();
    slots[11] = crate::pipeline::create_compute as *const ();
    slots[12] = crate::list::object::create_list as *const ();
    slots[13] = crate::features::check as *const ();
    slots[14] = crate::descriptor::heap::create as *const ();
    slots[15] = crate::descriptor::increment_size as *const ();
    slots[16] = crate::descriptor::signature::create_root_signature as *const ();
    slots[17] = crate::descriptor::write::constant as *const ();
    slots[18] = crate::descriptor::write::shader_resource as *const ();
    slots[19] = crate::descriptor::write::unordered as *const ();
    slots[20] = crate::descriptor::write::render_target as *const ();
    slots[21] = crate::descriptor::write::depth as *const ();
    slots[22] = crate::descriptor::write::sampler as *const ();
    slots[23] = crate::descriptor::copy::many as *const ();
    slots[24] = crate::descriptor::copy::simple as *const ();
    slots[25] = crate::resource::sizes::allocation_info as *const ();
    slots[26] = crate::resource::custom_heap_properties as *const ();
    slots[27] = crate::resource::objects::create_committed as *const ();
    slots[28] = crate::resource::objects::create_heap as *const ();
    slots[29] = crate::resource::objects::create_placed as *const ();
    slots[36] = crate::fence::create as *const ();
    slots[37] = removed_reason as *const ();
    slots[38] = crate::resource::sizes::copyable_footprints as *const ();
    slots[39] = crate::list::object::create_query_heap as *const ();
    slots[41] = crate::descriptor::signature::create_command_signature as *const ();
    slots[48] = crate::queue::create_x as *const ();
    slots[57] = refuse_graphics as *const ();
    slots[62] = crate::pipeline::create_compute_x as *const ();
    slots[61] = crate::descriptor::write::console_sampler as *const ();
    slots[67] = refuse_compute as *const ();
    slots[69] = accept as *const ();
    slots[70] = crate::descriptor::write::placed_resource as *const ();
    slots[71] = crate::descriptor::write::placed_unordered as *const ();
    slots[73] = crate::list::object::create_list_x as *const ();
    slots[74] = crate::resource::objects::register_pool as *const ();
    slots[75] = crate::resource::objects::unregister_pool as *const ();
    slots[76] = crate::resource::objects::create_committed as *const ();
    slots[78] = crate::pacing::set_interval as *const ();
    slots[79] = crate::pacing::schedule as *const ();
    slots[80] = crate::pacing::wait as *const ();
    slots[81] = crate::pacing::statistics as *const ();
    slots[86] = crate::pipeline::create_stream as *const ();
    slots[108] = crate::resource::sizes::allocation_info_2 as *const ();
    slots[127] = crate::resource::objects::create_committed_3 as *const ();
    slots[133] = crate::resource::objects::create_at as *const ();
    slots
});

/// The one device.
static DEVICE: Object<Fields> = Object::fixed(
    &TABLE,
    Fields {
        null_constant_buffer: 0,
        out_of_line: [1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
    },
);

/// The device's address, as the title sees it.
pub fn address() -> *mut c_void {
    DEVICE.address()
}

/// Whether queues and lists made from now on take the newer layouts.
pub fn newer_layouts() -> bool {
    NEWER.load(Ordering::Acquire)
}

/// Hands the device out through `out` for `iid` when it answers to that
/// id, as its children's `GetDevice` and the DXGI device's query do; else
/// not found, warned of as an object of kind `kind`.
///
/// # Safety
///
/// `iid` is null or an id; `out` is null or room for a pointer.
pub unsafe fn answer(kind: Kind, iid: *const GUID, out: *mut *mut c_void) -> i32 {
    let asked = unsafe { object::read_id(iid) };
    if asked.is_some_and(|id| id == object::UNKNOWN || IDS.contains(&id)) {
        unsafe { object::hand_out(address(), out) }
    } else {
        unsafe { object::not_found(kind, asked, out) }
    }
}

/// The device's `QueryInterface`: itself for its ids, the DXGI device for
/// the DXGI device's.
///
/// # Safety
///
/// `iid` is null or an id; `out` is null or room for a pointer.
unsafe extern "system" fn query(
    _this: *mut c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    let asked = unsafe { object::read_id(iid) };
    if asked.is_some_and(|id| DXGI_IDS.contains(&id)) {
        return unsafe { object::hand_out(crate::dxgi::device(), out) };
    }
    unsafe { answer(Kind::Device, iid, out) }
}

/// `D3D12XboxCreateDevice(adapter, parameters, iid, out)`: the one
/// device, once the parameters' first word, the interface version, is
/// logged. Asked for as `ID3D12Device11`, it turns the newer layouts on.
///
/// # Safety
///
/// `parameters` is null or the title's creation parameters; `iid` is null
/// or an id; `out` is null or room for a pointer.
pub unsafe extern "system" fn create(
    _adapter: *mut c_void,
    parameters: *const c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    if parameters.is_null() || iid.is_null() {
        return E_INVALIDARG;
    }
    let version = unsafe { parameters.cast::<u32>().read_unaligned() };
    tracing::info!(target: "d3d12", version = format_args!("{version:#x}"), "the title creates its graphics device");
    if version != KNOWN_VERSION {
        tracing::warn!(target: "d3d12", version = format_args!("{version:#x}"), "the title asked for an interface version other than 2.4, the one the console's layouts follow");
    }
    let asked = unsafe { object::read_id(iid) };
    let Some(id) = asked.filter(|&id| id == object::UNKNOWN || IDS.contains(&id)) else {
        let text = asked.map_or_else(String::new, |id| object::id_text(&id));
        tracing::warn!(target: "d3d12", id = text, "the title asked for its device by an id the device does not have");
        return E_NOINTERFACE;
    };
    if out.is_null() {
        return S_FALSE;
    }
    if id == ID3D12Device11::IID && !NEWER.swap(true, Ordering::AcqRel) {
        tracing::info!(target: "d3d12", "the title asked for the newest device: its queues and lists take the newer layouts");
    }
    unsafe { object::hand_out(address(), out) }
}

/// `GetNodeCount`: one.
extern "system" fn node_count(_this: *mut c_void) -> u32 {
    1
}

/// `GetDeviceRemovedReason`: the host device's removal code when it was
/// removed, else `S_OK`. The unwritten method's `E_NOTIMPL` would read to
/// the title as a lost device.
extern "system" fn removed_reason(_this: *mut c_void) -> i32 {
    crate::host::removed_reason().unwrap_or(S_OK)
}

/// A console setting only debugging uses: accepted.
extern "system" fn accept(_this: *mut c_void) -> i32 {
    S_OK
}

/// A refused deserialization at table slot `slot`, its counter `counter`:
/// counted, warned of at its first calls and at powers of two with the
/// description's first 16 words and the 16 its first word points at, its
/// out nulled; `E_NOTIMPL`, so the title makes that pipeline another way.
///
/// # Safety
///
/// `out` is null or room for a pointer.
unsafe fn refuse(
    slot: usize,
    counter: usize,
    description: *const c_void,
    out: *mut *mut c_void,
) -> i32 {
    let calls = REFUSED[counter].fetch_add(1, Ordering::Relaxed) + 1;
    if calls <= WARNED_CALLS || calls.is_power_of_two() {
        let described = words(description.addr());
        let first = described[0].and_then(|word| usize::try_from(word).ok());
        let pointed = words(first.unwrap_or(0));
        tracing::warn!(target: "d3d12", slot = format_args!("{:#x}", slot * 8), calls, description = text(&described), first_word_names = text(&pointed), "a pipeline the title deserializes is refused");
    }
    if !out.is_null() {
        unsafe { out.write(std::ptr::null_mut()) };
    }
    E_NOTIMPL
}

/// The 16 words from `address`, each `None` where it cannot be read; all
/// `None` from address 0.
fn words(address: usize) -> [Option<u64>; 16] {
    std::array::from_fn(|index| {
        (address != 0)
            .then(|| address.checked_add(index * 8))
            .flatten()
            .and_then(ravana_sys::probe::read_u64)
    })
}

/// `words` as text: hexadecimal, `?` for each that could not be read.
fn text(words: &[Option<u64>]) -> String {
    words
        .iter()
        .map(|word| word.map_or_else(|| String::from("?"), |word| format!("{word:x}")))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Slot 57 (byte 0x1C8): a graphics pipeline deserialized, refused.
///
/// # Safety
///
/// The title's arguments: `out` is null or room for a pointer.
unsafe extern "system" fn refuse_graphics(
    _this: *mut c_void,
    description: *const c_void,
    _iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    unsafe { refuse(57, 0, description, out) }
}

/// Slot 67 (byte 0x218): a compute pipeline deserialized, refused.
///
/// # Safety
///
/// The title's arguments: `out` is null or room for a pointer.
unsafe extern "system" fn refuse_compute(
    _this: *mut c_void,
    description: *const c_void,
    _iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    unsafe { refuse(67, 1, description, out) }
}
