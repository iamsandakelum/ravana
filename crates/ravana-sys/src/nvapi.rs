//! NVIDIA's driver interface, `nvapi64.dll`, loaded at run time from
//! System32 where NVIDIA's driver installs it, spec 15 3.8.3: whether
//! variable refresh is on for a display. Nothing is fetched or shipped;
//! where the library is missing, does not start or does not know the
//! display, there is no answer. Its functions are found by the ids of
//! NVIDIA's published interface header.

use std::ffi::{CString, c_char};
use std::sync::OnceLock;

use crate::library;

/// The library's one export, which gives every function by its id.
const QUERY: &str = "nvapi_QueryInterface";

/// `NvAPI_Initialize`'s id.
const INITIALIZE: u32 = 0x0150_E828;

/// `NvAPI_DISP_GetDisplayIdByDisplayName`'s id.
const DISPLAY_BY_NAME: u32 = 0xAE45_7190;

/// `NvAPI_Disp_GetVRRInfo`'s id.
const VRR_INFO: u32 = 0xDF8F_DA57;

/// `NV_GET_VRR_INFO`'s version 1: its 24 bytes, and 1 in the high half.
const VRR_INFO_VERSION: u32 = 0x18 | 1 << 16;

/// The status of a call that worked.
const OK: i32 = 0;

/// `nvapi_QueryInterface`: an id in, a function out, or none.
type Query = unsafe extern "system" fn(u32) -> usize;

/// `NvAPI_Initialize`.
type Initialize = unsafe extern "system" fn() -> i32;

/// `NvAPI_DISP_GetDisplayIdByDisplayName`: a GDI display name in, its id
/// out.
type DisplayByName = unsafe extern "system" fn(*const c_char, *mut u32) -> i32;

/// `NvAPI_Disp_GetVRRInfo`: a display id in, its variable refresh out.
type VrrInfo = unsafe extern "system" fn(u32, *mut VrrBlock) -> i32;

/// `NV_GET_VRR_INFO_V1`, spec 15 7.1: its version, the five flags, and four
/// words kept.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
struct VrrBlock {
    /// [`VRR_INFO_VERSION`].
    version: u32,
    /// Bit 0 on, 1 possible, 2 asked for, 3 its indicator on, 4 the
    /// display in variable refresh.
    flags: u32,
    /// Kept by NVIDIA.
    reserved: [u32; 4],
}

/// The functions found, once the library started.
#[derive(Debug, Clone, Copy)]
struct Api {
    /// The display's id by its name.
    display_by_name: DisplayByName,
    /// The display's variable refresh.
    vrr_info: VrrInfo,
}

/// What NVIDIA's driver says of variable refresh for a display: the
/// flags of its answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VrrAnswer(pub u32);

impl VrrAnswer {
    /// Variable refresh is on for the display.
    pub const fn enabled(self) -> bool {
        self.0 & 1 != 0
    }

    /// The display can take it.
    pub const fn possible(self) -> bool {
        self.0 & 2 != 0
    }

    /// It was asked for.
    pub const fn requested(self) -> bool {
        self.0 & 4 != 0
    }

    /// Its indicator is on.
    pub const fn indicator(self) -> bool {
        self.0 & 8 != 0
    }

    /// The display is in variable refresh now.
    pub const fn in_vrr_mode(self) -> bool {
        self.0 & 16 != 0
    }
}

/// The library's functions, found and started once; none where the
/// library is missing or does not start.
fn api() -> Option<Api> {
    static API: OnceLock<Option<Api>> = OnceLock::new();
    *API.get_or_init(|| {
        let module = library::load_system32("nvapi64.dll")?;
        let query = library::procedure(module, QUERY)?;
        let query: Query = unsafe { std::mem::transmute::<usize, Query>(query) };
        let found = |id: u32| Some(unsafe { query(id) }).filter(|&function| function != 0);
        let initialize: Initialize =
            unsafe { std::mem::transmute::<usize, Initialize>(found(INITIALIZE)?) };
        if unsafe { initialize() } != OK {
            return None;
        }
        Some(Api {
            display_by_name: unsafe {
                std::mem::transmute::<usize, DisplayByName>(found(DISPLAY_BY_NAME)?)
            },
            vrr_info: unsafe { std::mem::transmute::<usize, VrrInfo>(found(VRR_INFO)?) },
        })
    })
}

/// The driver's answer for the display Windows names `device`, such as
/// `\\.\DISPLAY1`; none where the library is missing or does not start,
/// or where it does not know the display.
pub fn vrr(device: &str) -> Option<VrrAnswer> {
    let api = api()?;
    let name = CString::new(device).ok()?;
    let mut id = 0_u32;
    if unsafe { (api.display_by_name)(name.as_ptr(), &raw mut id) } != OK {
        return None;
    }
    let mut block = VrrBlock {
        version: VRR_INFO_VERSION,
        ..VrrBlock::default()
    };
    if unsafe { (api.vrr_info)(id, &raw mut block) } != OK {
        return None;
    }
    Some(VrrAnswer(block.flags))
}

#[cfg(test)]
mod tests {
    use super::{VRR_INFO_VERSION, VrrAnswer, VrrBlock, vrr};

    /// Spec 15 7.1's block: 24 bytes, its version 0x10018; the flags read
    /// bit by bit.
    #[test]
    fn the_block_and_its_flags() {
        assert_eq!(size_of::<VrrBlock>(), 24);
        assert_eq!(VRR_INFO_VERSION, 0x0001_0018);
        let answer = VrrAnswer(0b1_0011);
        assert!(answer.enabled() && answer.possible() && answer.in_vrr_mode());
        assert!(!answer.requested() && !answer.indicator());
        assert!(!VrrAnswer(0).enabled());
    }

    /// A display no driver knows has no answer, with or without the
    /// library.
    #[test]
    fn unknown_displays_have_no_answer() {
        assert_eq!(vrr(r"\\.\NO_SUCH_DISPLAY"), None);
    }
}
