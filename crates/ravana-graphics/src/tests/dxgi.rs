//! Spec 04 cases 8.46 to 8.48: the walk from the device through the DXGI
//! device, adapter, factory and output, enumerations past their one item,
//! the adapter's description and the mode list.

use std::ffi::c_void;

use windows::Win32::Graphics::Direct3D12::ID3D12Device;
use windows::Win32::Graphics::Dxgi::{
    IDXGIAdapter, IDXGIDevice1, IDXGIDevice3, IDXGIFactory1, IDXGIOutput,
};
use windows::core::Interface;

use super::{Enumerate, ask, method};
use crate::device;
use crate::dxgi::{self, Description, Mode, listed_size, parse_size};
use crate::object::{E_INVALIDARG, E_NOINTERFACE, MORE_DATA, NOT_FOUND, S_OK};

/// `GetDesc`.
type Describe = unsafe extern "system" fn(*mut c_void, *mut Description) -> i32;

/// The mode list: format, flags, count and modes.
type Modes = unsafe extern "system" fn(*mut c_void, u32, u32, *mut u32, *mut Mode) -> i32;

/// `GetAdapter`.
type GetAdapter = unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> i32;

/// Calls the enumeration at byte `offset` of the object at `this` for
/// `index`: the result and what came out, null when nothing did.
fn enumerate(this: *mut c_void, offset: usize, index: u32) -> (i32, *mut c_void) {
    let call: Enumerate = unsafe { method(this, offset) };
    let mut out = std::ptr::dangling_mut::<c_void>();
    let result = unsafe { call(this, index, &raw mut out) };
    (result, out)
}

/// The adapter, reached from the device through the DXGI device.
fn adapter() -> *mut c_void {
    let (_, dxgi) = ask(device::address(), 0, &IDXGIDevice1::IID);
    let get_adapter: GetAdapter = unsafe { method(dxgi, 0x38) };
    let mut adapter = std::ptr::null_mut();
    assert_eq!(unsafe { get_adapter(dxgi, &raw mut adapter) }, S_OK);
    adapter
}

/// Case 8.46: a DXGI device id the console does not have is refused with
/// null written; an older one gives the DXGI device, whose adapter is
/// AMD's and whose parent is that adapter; the adapter's parent as a
/// factory is the factory, whose first adapter is the same adapter; the
/// first output exists, is the adapter's child, and the next is not
/// found.
#[test]
fn the_walk_from_the_device() {
    let made = device::address();
    assert_eq!(
        ask(made, 0, &IDXGIDevice3::IID),
        (E_NOINTERFACE, std::ptr::null_mut())
    );
    let (result, dxgi) = ask(made, 0, &IDXGIDevice1::IID);
    assert_eq!((result, dxgi), (S_OK, dxgi::device()));
    let adapter = adapter();
    assert_eq!(ask(dxgi, 0x30, &IDXGIAdapter::IID), (S_OK, adapter));
    let describe: Describe = unsafe { method(adapter, 0x40) };
    let mut description = std::mem::MaybeUninit::<Description>::zeroed();
    assert_eq!(unsafe { describe(adapter, description.as_mut_ptr()) }, S_OK);
    let description = unsafe { description.assume_init() };
    assert_eq!(description.vendor, 0x1002);
    assert_eq!(description.luid, [1, 0]);
    let (optimal, standard) = crate::console().title_memory();
    assert_eq!(
        (description.dedicated_video, description.shared_system),
        (optimal, standard)
    );
    assert_ne!(description.name[0], 0);
    assert_eq!(description.name[127], 0);
    assert_eq!(
        unsafe { describe(adapter, std::ptr::null_mut()) },
        E_INVALIDARG
    );
    let (result, factory) = ask(adapter, 0x30, &IDXGIFactory1::IID);
    assert_eq!(result, S_OK);
    assert_eq!(ask(adapter, 0x30, &ID3D12Device::IID).0, E_NOINTERFACE);
    assert_eq!(enumerate(factory, 0x60, 0), (S_OK, adapter));
    let (result, output) = enumerate(adapter, 0x38, 0);
    assert_eq!(result, S_OK);
    assert_eq!(ask(output, 0, &IDXGIOutput::IID), (S_OK, output));
    assert_eq!(ask(output, 0x30, &IDXGIAdapter::IID), (S_OK, adapter));
    assert_eq!(
        enumerate(adapter, 0x38, 2),
        (NOT_FOUND, std::ptr::null_mut())
    );
}

/// Case 8.47: every enumeration past its one item answers not found and
/// clears what the caller passed.
#[test]
fn enumerations_hold_one() {
    let adapter = adapter();
    let (_, factory) = ask(adapter, 0x30, &IDXGIFactory1::IID);
    assert_eq!(
        enumerate(factory, 0x38, 5),
        (NOT_FOUND, std::ptr::null_mut())
    );
    assert_eq!(
        enumerate(factory, 0x60, 3),
        (NOT_FOUND, std::ptr::null_mut())
    );
    assert_eq!(
        enumerate(adapter, 0x38, 4),
        (NOT_FOUND, std::ptr::null_mut())
    );
    assert_eq!(enumerate(factory, 0x38, 0), (S_OK, adapter));
}

/// Case 8.48: the description is 0x130 bytes and a mode 32; the count
/// alone is the list's length, one mode by default; no room is more data
/// with the count left, and room enough gives the modes, the size the
/// console's television has and 60 Hz first.
#[test]
fn the_mode_list() {
    assert_eq!(size_of::<Description>(), 0x130);
    assert_eq!(size_of::<Mode>(), 32);
    let (_, output) = enumerate(adapter(), 0x38, 0);
    let modes: Modes = unsafe { method(output, 0xA8) };
    let listed = u32::try_from(dxgi::mode_list().len()).unwrap();
    let mut count = 99_u32;
    assert_eq!(
        unsafe { modes(output, 28, 0, &raw mut count, std::ptr::null_mut()) },
        S_OK
    );
    assert_eq!(count, listed);
    if std::env::var_os("RAVANA_DISPLAY_REFRESH").is_none() {
        assert_eq!(count, 1);
    }
    let mut room = 0_u32;
    let mut list = [Mode {
        width: 0,
        height: 0,
        refresh: [0, 0],
        format: 9,
        scanlines: 9,
        scaling: 9,
        flags: 9,
    }; 4];
    assert_eq!(
        unsafe { modes(output, 28, 0, &raw mut room, list.as_mut_ptr()) },
        MORE_DATA
    );
    assert_eq!(room, 0);
    room = 4;
    assert_eq!(
        unsafe { modes(output, 28, 0, &raw mut room, list.as_mut_ptr()) },
        S_OK
    );
    assert_eq!(room, listed);
    let first = list[0];
    assert_eq!(
        (
            first.refresh,
            first.format,
            first.scanlines,
            first.scaling,
            first.flags
        ),
        ([60, 1], 0, 1, 0, 0)
    );
    if std::env::var_os("RAVANA_DISPLAY_MODE").is_none() {
        assert_eq!((first.width, first.height), (3840, 2160));
    }
    assert_eq!(
        unsafe { modes(output, 28, 0, std::ptr::null_mut(), list.as_mut_ptr()) },
        E_INVALIDARG
    );
}

/// A size asked for is read with either x and spaces about it, and only
/// within bounds.
#[test]
fn sizes_asked_for() {
    assert_eq!(parse_size(" 2560 x 1440 "), Some((2560, 1440)));
    assert_eq!(parse_size("1920X1080"), Some((1920, 1080)));
    assert_eq!(parse_size("7680x4320"), Some((7680, 4320)));
    assert_eq!(parse_size("639x480"), None);
    assert_eq!(parse_size("1280x359"), None);
    assert_eq!(parse_size("wide"), None);
}

/// The display lists 3840x2160 for an output the game's table lists, the
/// output's own size for one it does not, and a size asked for in bounds
/// above both.
#[test]
fn the_listed_size_follows_an_unlisted_output() {
    assert_eq!(listed_size(None, None), (3840, 2160));
    assert_eq!(listed_size(None, Some((3440, 1440))), (3440, 1440));
    assert_eq!(
        listed_size(Some("2560x1600"), Some((3440, 1440))),
        (2560, 1600)
    );
    assert_eq!(listed_size(Some("wide"), Some((3440, 1440))), (3440, 1440));
    assert_eq!(listed_size(Some("wide"), None), (3840, 2160));
}
