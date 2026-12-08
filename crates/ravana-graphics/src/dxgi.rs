//! The console's DXGI objects the title reaches from its device: four
//! static objects (the DXGI device, the adapter, the factory and the
//! output) with tables of their own. Each answers `IUnknown` and its own
//! ids; the DXGI device answers the graphics device's ids, `IUnknown`
//! among them, with that device, so the two keep one identity. The
//! adapter describes the console's memory, and the output lists the modes
//! a console reports for the television it is plugged into: 3840x2160, or
//! the game's output where Ravana changed the game to make a size its own
//! table of display modes does not list.

use std::ffi::c_void;
use std::ops::RangeInclusive;
use std::sync::OnceLock;

use ravana_core::switches::Text;
use windows::Win32::Graphics::Dxgi::{
    IDXGIAdapter, IDXGIAdapter1, IDXGIAdapter2, IDXGIDevice, IDXGIDevice1, IDXGIDevice2,
    IDXGIFactory, IDXGIFactory1, IDXGIFactory2, IDXGIOutput,
};
use windows::core::{GUID, Interface};

use crate::object::{
    self, E_INVALIDARG, E_POINTER, Kind, MORE_DATA, NOT_FOUND, Object, S_OK, SLOTS, Table,
    unwritten_slots,
};

/// The size of the modes listed, `WxH`.
static MODE: Text = Text::new("RAVANA_DISPLAY_MODE");

/// A second refresh rate listed besides 60 Hz.
static REFRESH: Text = Text::new("RAVANA_DISPLAY_REFRESH");

/// The game's output, where Ravana changed the game to make a size its
/// table of display modes does not list.
static GAME_OUTPUT: OnceLock<(u32, u32)> = OnceLock::new();

/// The adapter's name.
const NAME: &str = "Console graphics (Ravana)";

/// AMD's PCI vendor id, as the console's graphics report it.
const AMD: u32 = 0x1002;

/// The size listed when none is asked for.
const DEFAULT_SIZE: (u32, u32) = (3840, 2160);

/// The widths a size asked for may have.
const WIDTHS: RangeInclusive<u32> = 640..=7680;

/// The heights a size asked for may have.
const HEIGHTS: RangeInclusive<u32> = 360..=4320;

/// The second rates that may be listed.
const RATES: RangeInclusive<u32> = 61..=240;

/// The rate every list has.
const BASE_RATE: u32 = 60;

/// The DXGI device's ids.
const DEVICE_IDS: [GUID; 3] = [IDXGIDevice::IID, IDXGIDevice1::IID, IDXGIDevice2::IID];

/// The adapter's ids.
const ADAPTER_IDS: [GUID; 3] = [IDXGIAdapter::IID, IDXGIAdapter1::IID, IDXGIAdapter2::IID];

/// The factory's ids.
const FACTORY_IDS: [GUID; 3] = [IDXGIFactory::IID, IDXGIFactory1::IID, IDXGIFactory2::IID];

/// The output's id.
const OUTPUT_IDS: [GUID; 1] = [IDXGIOutput::IID];

/// `DXGI_ADAPTER_DESC`, 0x130 bytes.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub(crate) struct Description {
    /// The name, UTF-16 ending in a zero.
    pub(crate) name: [u16; 128],
    /// The PCI vendor id.
    pub(crate) vendor: u32,
    /// The PCI device id.
    pub(crate) device: u32,
    /// The PCI subsystem id.
    pub(crate) subsystem: u32,
    /// The PCI revision.
    pub(crate) revision: u32,
    /// Video memory of its own.
    pub(crate) dedicated_video: usize,
    /// System memory of its own.
    pub(crate) dedicated_system: usize,
    /// System memory it shares.
    pub(crate) shared_system: usize,
    /// Its locally unique id, low part then high.
    pub(crate) luid: [u32; 2],
}

/// A display mode as the console lists it, 32 bytes.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Mode {
    /// Width.
    pub(crate) width: u32,
    /// Height.
    pub(crate) height: u32,
    /// The refresh rate, numerator and denominator.
    pub(crate) refresh: [u32; 2],
    /// The format: any.
    pub(crate) format: u32,
    /// The scanline order: 1, progressive.
    pub(crate) scanlines: u32,
    /// The scaling: any.
    pub(crate) scaling: u32,
    /// Flags: none.
    pub(crate) flags: u32,
}

/// A table with query `query` and the shared counts filled, every other
/// slot `unwritten`'s.
#[expect(
    clippy::large_types_passed_by_value,
    reason = "a table built once, at compile time"
)]
const fn counted(unwritten: [*const (); SLOTS], query: *const ()) -> [*const (); SLOTS] {
    let mut slots = unwritten;
    slots[0] = query;
    slots[1] = object::add_ref as *const ();
    slots[2] = object::release_fixed as *const ();
    slots
}

/// The DXGI device's table: its query, `GetParent` and `GetAdapter`.
pub(crate) static DEVICE_TABLE: Table = Table({
    let mut slots = counted(
        unwritten_slots!(Kind::DxgiDevice),
        device_query as *const (),
    );
    slots[6] = adapter_parent as *const ();
    slots[7] = get_adapter as *const ();
    slots
});

/// The adapter's table: its query, `GetParent`, `EnumOutputs` and
/// `GetDesc`.
pub(crate) static ADAPTER_TABLE: Table = Table({
    let mut slots = counted(unwritten_slots!(Kind::Adapter), adapter_query as *const ());
    slots[6] = factory_parent as *const ();
    slots[7] = enum_outputs as *const ();
    slots[8] = describe as *const ();
    slots
});

/// The factory's table: its query and both adapter enumerations.
pub(crate) static FACTORY_TABLE: Table = Table({
    let mut slots = counted(unwritten_slots!(Kind::Factory), factory_query as *const ());
    slots[7] = enum_adapters as *const ();
    slots[12] = enum_adapters as *const ();
    slots
});

/// The output's table: its query, `GetParent` and, after the twelve PC
/// output methods and two of the console's, the console's mode list.
pub(crate) static OUTPUT_TABLE: Table = Table({
    let mut slots = counted(unwritten_slots!(Kind::Output), output_query as *const ());
    slots[6] = adapter_parent as *const ();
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

/// The DXGI device's address, as the title sees it.
pub fn device() -> *mut c_void {
    DEVICE.address()
}

/// Hands `object` out through `out` for `iid` when it is `IUnknown` or
/// one of `ids`; else not found, warned of as an object of kind `kind`.
///
/// # Safety
///
/// `iid` is null or an id; `out` is null or room for a pointer.
unsafe fn answer(
    object: &'static Object<()>,
    kind: Kind,
    ids: &[GUID],
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    let asked = unsafe { object::read_id(iid) };
    if asked.is_some_and(|id| id == object::UNKNOWN || ids.contains(&id)) {
        unsafe { object::hand_out(object.address(), out) }
    } else {
        unsafe { object::not_found(kind, asked, out) }
    }
}

/// An enumeration of one, `object`: index 0 hands it out, any other is
/// not found with null written.
///
/// # Safety
///
/// `out` is null or room for a pointer.
unsafe fn only(object: &'static Object<()>, index: u32, out: *mut *mut c_void) -> i32 {
    if out.is_null() {
        return E_POINTER;
    }
    if index != 0 {
        unsafe { out.write(std::ptr::null_mut()) };
        return NOT_FOUND;
    }
    unsafe { object::hand_out(object.address(), out) }
}

/// The DXGI device's query: itself for its own ids, else as the graphics
/// device answers.
///
/// # Safety
///
/// `iid` is null or an id; `out` is null or room for a pointer.
unsafe extern "system" fn device_query(
    _this: *mut c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    let asked = unsafe { object::read_id(iid) };
    if asked.is_some_and(|id| DEVICE_IDS.contains(&id)) {
        return unsafe { object::hand_out(DEVICE.address(), out) };
    }
    unsafe { crate::device::answer(Kind::DxgiDevice, iid, out) }
}

/// The adapter's query.
///
/// # Safety
///
/// `iid` is null or an id; `out` is null or room for a pointer.
unsafe extern "system" fn adapter_query(
    _this: *mut c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    unsafe { answer(&ADAPTER, Kind::Adapter, &ADAPTER_IDS, iid, out) }
}

/// The factory's query.
///
/// # Safety
///
/// `iid` is null or an id; `out` is null or room for a pointer.
unsafe extern "system" fn factory_query(
    _this: *mut c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    unsafe { answer(&FACTORY, Kind::Factory, &FACTORY_IDS, iid, out) }
}

/// The output's query.
///
/// # Safety
///
/// `iid` is null or an id; `out` is null or room for a pointer.
unsafe extern "system" fn output_query(
    _this: *mut c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    unsafe { answer(&OUTPUT, Kind::Output, &OUTPUT_IDS, iid, out) }
}

/// `GetParent` of the DXGI device and of the output: the adapter, for its
/// ids alone.
///
/// # Safety
///
/// `iid` is null or an id; `out` is null or room for a pointer.
unsafe extern "system" fn adapter_parent(
    _this: *mut c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    unsafe { answer(&ADAPTER, Kind::Adapter, &ADAPTER_IDS, iid, out) }
}

/// `GetParent` of the adapter: the factory, for its ids alone.
///
/// # Safety
///
/// `iid` is null or an id; `out` is null or room for a pointer.
unsafe extern "system" fn factory_parent(
    _this: *mut c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    unsafe { answer(&FACTORY, Kind::Factory, &FACTORY_IDS, iid, out) }
}

/// `GetAdapter`: the adapter.
///
/// # Safety
///
/// `out` is null or room for a pointer.
unsafe extern "system" fn get_adapter(_this: *mut c_void, out: *mut *mut c_void) -> i32 {
    unsafe { object::hand_out(ADAPTER.address(), out) }
}

/// `EnumOutputs(index, out)`: the one output.
///
/// # Safety
///
/// `out` is null or room for a pointer.
unsafe extern "system" fn enum_outputs(
    _this: *mut c_void,
    index: u32,
    out: *mut *mut c_void,
) -> i32 {
    unsafe { only(&OUTPUT, index, out) }
}

/// `EnumAdapters` and `EnumAdapters1(index, out)`: the one adapter.
///
/// # Safety
///
/// `out` is null or room for a pointer.
unsafe extern "system" fn enum_adapters(
    _this: *mut c_void,
    index: u32,
    out: *mut *mut c_void,
) -> i32 {
    unsafe { only(&ADAPTER, index, out) }
}

/// `GetDesc(out)`: the console's graphics, AMD's by vendor, with the
/// console's GPU-optimal memory for the title as video memory of its own
/// and its standard memory as shared system memory; locally unique id
/// (1, 0).
///
/// # Safety
///
/// `out` is null or room for a description.
unsafe extern "system" fn describe(_this: *mut c_void, out: *mut Description) -> i32 {
    if out.is_null() {
        return E_INVALIDARG;
    }
    let mut name = [0_u16; 128];
    for (unit, letter) in name.iter_mut().take(127).zip(NAME.encode_utf16()) {
        *unit = letter;
    }
    let (optimal, standard) = crate::console().title_memory();
    let description = Description {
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

/// The size in `text`, `WxH` with either case of x and spaces trimmed,
/// when its sides are within bounds.
pub(crate) fn parse_size(text: &str) -> Option<(u32, u32)> {
    let (width, height) = text.trim().split_once(['x', 'X'])?;
    let size: (u32, u32) = (width.trim().parse().ok()?, height.trim().parse().ok()?);
    (WIDTHS.contains(&size.0) && HEIGHTS.contains(&size.1)).then_some(size)
}

/// Lists `size`, the game's output, as the display's mode: for an output
/// the game's table of display modes does not list, set before the game
/// first asks for its modes. A size set already stays.
pub fn list_output(size: (u32, u32)) {
    let _ = GAME_OUTPUT.set(size);
}

/// The size the display's modes list: the one `asked`, the text of
/// `RAVANA_DISPLAY_MODE`, names when it is within bounds, else `output`,
/// the game's output where one was listed, else 3840x2160.
pub(crate) fn listed_size(asked: Option<&str>, output: Option<(u32, u32)>) -> (u32, u32) {
    asked
        .and_then(parse_size)
        .or(output)
        .unwrap_or(DEFAULT_SIZE)
}

/// The modes listed, made once: one size, `listed_size`'s, at 60 Hz and
/// at the second rate `RAVANA_DISPLAY_REFRESH` names, when it is 61 to
/// 240.
pub(crate) fn mode_list() -> &'static [Mode] {
    static MODES: OnceLock<Vec<Mode>> = OnceLock::new();
    MODES.get_or_init(|| {
        let (width, height) = listed_size(MODE.get(), GAME_OUTPUT.get().copied());
        let mut rates = vec![BASE_RATE];
        match REFRESH.get().map(|text| text.trim().parse::<u32>()) {
            Some(Ok(rate)) if RATES.contains(&rate) => rates.push(rate),
            Some(_) => tracing::warn!(target: "dxgi", "RAVANA_DISPLAY_REFRESH is not a rate from 61 to 240 Hz, so the output lists 60 Hz alone"),
            None => {}
        }
        tracing::info!(target: "dxgi", width, height, rates = ?rates, "the display modes the title is offered");
        rates
            .into_iter()
            .map(|rate| Mode {
                width,
                height,
                refresh: [rate, 1],
                format: 0,
                scanlines: 1,
                scaling: 0,
                flags: 0,
            })
            .collect()
    })
}

/// The console's mode list `(format, flags, count, modes)`: with no modes
/// pointer, the count; else as many modes as there is room for, with
/// `DXGI_ERROR_MORE_DATA` and the count left as it was when that is not
/// all of them.
///
/// # Safety
///
/// `count` is null or a `u32`; `modes` is null or room for `*count`
/// modes.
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
    let list = mode_list();
    let total = u32::try_from(list.len()).unwrap_or(u32::MAX);
    if modes.is_null() {
        unsafe { count.write_unaligned(total) };
        return S_OK;
    }
    let room = unsafe { count.read_unaligned() };
    for (index, mode) in list
        .iter()
        .take(usize::try_from(room).unwrap_or(0))
        .enumerate()
    {
        let slot = unsafe { modes.add(index) };
        unsafe { slot.write_unaligned(*mode) };
    }
    if room < total {
        return MORE_DATA;
    }
    unsafe { count.write_unaligned(total) };
    S_OK
}
