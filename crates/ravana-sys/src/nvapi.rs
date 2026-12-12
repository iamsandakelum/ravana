//! NVIDIA's driver interface, `nvapi64.dll`, loaded at run time from
//! System32 where NVIDIA's driver installs it, spec 15 3.8.3: whether
//! variable refresh is on for a display, and the driver's low latency
//! mode for a device, Reflex: the mode with its boost, the sleep before a
//! frame's simulation, the markers of a frame's stages and the mode the
//! driver holds. Nothing is fetched or shipped; where the library is
//! missing, does not start or does not know the display, there is no
//! answer. Its functions are found by the ids of NVIDIA's published
//! interface header.

use std::ffi::{CString, c_char, c_void};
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

/// `NvAPI_D3D_SetSleepMode`'s id.
const SET_SLEEP_MODE: u32 = 0xAC1C_A9E0;

/// `NvAPI_D3D_GetSleepStatus`'s id.
const SLEEP_STATUS: u32 = 0xAEF9_6CA1;

/// `NvAPI_D3D_Sleep`'s id.
const SLEEP: u32 = 0x852C_D1D2;

/// `NvAPI_D3D_SetLatencyMarker`'s id.
const LATENCY_MARKER: u32 = 0xD998_4C05;

/// The status of a call that worked.
const OK: i32 = 0;

/// `NVAPI_LIBRARY_NOT_FOUND`: the status Ravana gives a low latency call
/// where the library or the function is not there.
pub const NOT_THERE: i32 = -2;

/// `nvapi_QueryInterface`: an id in, a function out, or none.
type Query = unsafe extern "system" fn(u32) -> usize;

/// `NvAPI_Initialize`.
type Initialize = unsafe extern "system" fn() -> i32;

/// `NvAPI_DISP_GetDisplayIdByDisplayName`: a GDI display name in, its id
/// out.
type DisplayByName = unsafe extern "system" fn(*const c_char, *mut u32) -> i32;

/// `NvAPI_Disp_GetVRRInfo`: a display id in, its variable refresh out.
type VrrInfo = unsafe extern "system" fn(u32, *mut VrrBlock) -> i32;

/// `NvAPI_D3D_SetSleepMode`: a device and the mode asked for.
type SetSleepMode = unsafe extern "system" fn(*mut c_void, *mut SleepModeBlock) -> i32;

/// `NvAPI_D3D_GetSleepStatus`: a device in, the mode the driver holds out.
type ReadSleepStatus = unsafe extern "system" fn(*mut c_void, *mut SleepStatusBlock) -> i32;

/// `NvAPI_D3D_Sleep`: a device; returns once the driver's sleep is over.
type DriverSleep = unsafe extern "system" fn(*mut c_void) -> i32;

/// `NvAPI_D3D_SetLatencyMarker`: a device and a frame's marker.
type SetMarker = unsafe extern "system" fn(*mut c_void, *mut MarkerBlock) -> i32;

/// `NV_SET_SLEEP_MODE_PARAMS`' version 1: its 44 bytes, and 1 in the high
/// half.
const SLEEP_MODE_VERSION: u32 = 0x2C | 1 << 16;

/// `NV_GET_SLEEP_STATUS_PARAMS`' version 1: its 136 bytes, and 1 in the
/// high half.
const SLEEP_STATUS_VERSION: u32 = 0x88 | 1 << 16;

/// `NV_LATENCY_MARKER_PARAMS`' version 1: its 88 bytes, and 1 in the high
/// half.
const MARKER_VERSION: u32 = 0x58 | 1 << 16;

/// `NV_SET_SLEEP_MODE_PARAMS_V1`: the low latency mode, its boost, the
/// shortest frame the driver's sleep allows, and whether the markers tune
/// the sleep.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
struct SleepModeBlock {
    /// [`SLEEP_MODE_VERSION`].
    version: u32,
    /// The low latency mode, 1 on.
    low_latency: u8,
    /// The boost, 1 on: the card's clocks held up whatever its load.
    boost: u8,
    /// The shortest time from one frame to the next the sleep allows, in
    /// microseconds; 0 for none.
    minimum_interval_us: u32,
    /// Whether the markers tune the sleep, 1 on.
    use_markers: u8,
    /// Kept by NVIDIA.
    reserved: [u8; 31],
}

/// `NV_GET_SLEEP_STATUS_PARAMS_V1`: the mode the driver holds for the
/// device.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
struct SleepStatusBlock {
    /// [`SLEEP_STATUS_VERSION`].
    version: u32,
    /// Whether the low latency mode is on, 1 on.
    low_latency: u8,
    /// Whether the device presents full screen with variable refresh.
    fullscreen_vrr: u8,
    /// Whether the control panel forces vertical sync on.
    control_panel_vsync: u8,
    /// Kept by NVIDIA.
    reserved: [u8; 126],
}

/// `NV_LATENCY_MARKER_PARAMS_V1`: a frame's number and the stage it marks.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
struct MarkerBlock {
    /// [`MARKER_VERSION`].
    version: u32,
    /// The frame's number, the same for each of its markers.
    frame: u64,
    /// The stage, `NV_LATENCY_MARKER_TYPE`.
    marker: u32,
    /// Kept by NVIDIA.
    reserved: [u8; 64],
}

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

/// The low latency functions found, once the library started.
#[derive(Debug, Clone, Copy)]
struct Latency {
    /// Sets the mode.
    set_sleep_mode: SetSleepMode,
    /// Reads the mode the driver holds; none where the driver lacks it.
    sleep_status: Option<ReadSleepStatus>,
    /// The driver's sleep.
    sleep: DriverSleep,
    /// Sets a frame's marker.
    marker: SetMarker,
}

/// The library's export that gives each function by its id, once the
/// library is loaded from System32 and started; none where it is missing
/// or does not start.
fn query() -> Option<Query> {
    static QUERY_FOUND: OnceLock<Option<Query>> = OnceLock::new();
    *QUERY_FOUND.get_or_init(|| {
        let module = library::load_system32("nvapi64.dll")?;
        let query = library::procedure(module, QUERY)?;
        let query: Query = unsafe { std::mem::transmute::<usize, Query>(query) };
        let initialize = found(query, INITIALIZE)?;
        let initialize: Initialize =
            unsafe { std::mem::transmute::<usize, Initialize>(initialize) };
        (unsafe { initialize() } == OK).then_some(query)
    })
}

/// The function `query` gives for `id`; none where it gives none.
fn found(query: Query, id: u32) -> Option<usize> {
    Some(unsafe { query(id) }).filter(|&function| function != 0)
}

/// The variable refresh functions, found once; none where the library or
/// one of them is missing.
fn api() -> Option<Api> {
    static API: OnceLock<Option<Api>> = OnceLock::new();
    *API.get_or_init(|| {
        let query = query()?;
        Some(Api {
            display_by_name: unsafe {
                std::mem::transmute::<usize, DisplayByName>(found(query, DISPLAY_BY_NAME)?)
            },
            vrr_info: unsafe { std::mem::transmute::<usize, VrrInfo>(found(query, VRR_INFO)?) },
        })
    })
}

/// The low latency functions, found once; none where the library or one
/// of the three it cannot do without is missing.
fn latency() -> Option<Latency> {
    static LATENCY: OnceLock<Option<Latency>> = OnceLock::new();
    *LATENCY.get_or_init(|| {
        let query = query()?;
        Some(Latency {
            set_sleep_mode: unsafe {
                std::mem::transmute::<usize, SetSleepMode>(found(query, SET_SLEEP_MODE)?)
            },
            sleep_status: found(query, SLEEP_STATUS)
                .map(|function| unsafe { std::mem::transmute::<usize, ReadSleepStatus>(function) }),
            sleep: unsafe { std::mem::transmute::<usize, DriverSleep>(found(query, SLEEP)?) },
            marker: unsafe {
                std::mem::transmute::<usize, SetMarker>(found(query, LATENCY_MARKER)?)
            },
        })
    })
}

/// The low latency mode asked of the driver for a device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SleepMode {
    /// The low latency mode: the driver's sleep holds a frame's simulation
    /// back until the card can take the frame.
    pub low_latency: bool,
    /// The boost: the card's clocks held up whatever its load, with the
    /// low latency mode or without it.
    pub boost: bool,
    /// The shortest time from one frame to the next the sleep allows, in
    /// microseconds; 0 for none.
    pub minimum_interval_us: u32,
}

/// The mode the driver holds for a device, as it tells it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SleepStatus {
    /// Whether the low latency mode is on.
    pub low_latency: bool,
    /// Whether the device presents full screen with variable refresh.
    pub fullscreen_vrr: bool,
    /// Whether the control panel forces vertical sync on.
    pub control_panel_vsync: bool,
}

/// Whether the driver offers the low latency mode: the library started
/// and its mode, sleep and marker functions found.
pub fn latency_offered() -> bool {
    latency().is_some()
}

/// Asks the driver for `mode` on `device`: the driver's status, 0 when it
/// took it, [`NOT_THERE`] where the function is missing.
///
/// # Safety
///
/// `device` is a live Direct3D device.
pub unsafe fn set_sleep_mode(device: *mut c_void, mode: SleepMode) -> i32 {
    let Some(latency) = latency() else {
        return NOT_THERE;
    };
    let mut block = SleepModeBlock {
        version: SLEEP_MODE_VERSION,
        low_latency: u8::from(mode.low_latency),
        boost: u8::from(mode.boost),
        minimum_interval_us: mode.minimum_interval_us,
        use_markers: 0,
        reserved: [0; 31],
    };
    unsafe { (latency.set_sleep_mode)(device, &raw mut block) }
}

/// The mode the driver holds for `device`; none where the function is
/// missing or the driver does not answer.
///
/// # Safety
///
/// `device` is a live Direct3D device.
pub unsafe fn sleep_status(device: *mut c_void) -> Option<SleepStatus> {
    let status = latency()?.sleep_status?;
    let mut block = SleepStatusBlock {
        version: SLEEP_STATUS_VERSION,
        low_latency: 0,
        fullscreen_vrr: 0,
        control_panel_vsync: 0,
        reserved: [0; 126],
    };
    (unsafe { status(device, &raw mut block) } == OK).then_some(SleepStatus {
        low_latency: block.low_latency != 0,
        fullscreen_vrr: block.fullscreen_vrr != 0,
        control_panel_vsync: block.control_panel_vsync != 0,
    })
}

/// The driver's sleep for `device`, which returns once the card can take
/// the frame whose simulation starts next: the driver's status, 0 when it
/// slept or had nothing to sleep, [`NOT_THERE`] where the function is
/// missing.
///
/// # Safety
///
/// `device` is a live Direct3D device.
pub unsafe fn sleep(device: *mut c_void) -> i32 {
    let Some(latency) = latency() else {
        return NOT_THERE;
    };
    unsafe { (latency.sleep)(device) }
}

/// Sets `marker`, an `NV_LATENCY_MARKER_TYPE`, of frame `frame` on
/// `device`: the driver's status, 0 when it took it, [`NOT_THERE`] where
/// the function is missing.
///
/// # Safety
///
/// `device` is a live Direct3D device.
pub unsafe fn latency_marker(device: *mut c_void, frame: u64, marker: u32) -> i32 {
    let Some(latency) = latency() else {
        return NOT_THERE;
    };
    let mut block = MarkerBlock {
        version: MARKER_VERSION,
        frame,
        marker,
        reserved: [0; 64],
    };
    unsafe { (latency.marker)(device, &raw mut block) }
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
    use super::{
        MARKER_VERSION, MarkerBlock, SLEEP_MODE_VERSION, SLEEP_STATUS_VERSION, SleepModeBlock,
        SleepStatusBlock, VRR_INFO_VERSION, VrrAnswer, VrrBlock, vrr,
    };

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

    /// The low latency blocks are laid out as NVIDIA's header has them:
    /// the mode 44 bytes with its interval at byte 8, the status 136, the
    /// marker 88 with its frame at byte 8 and its stage at byte 16; each
    /// version word its size with version 1 above it.
    #[test]
    fn the_low_latency_blocks() {
        assert_eq!(size_of::<SleepModeBlock>(), 44);
        assert_eq!(std::mem::offset_of!(SleepModeBlock, minimum_interval_us), 8);
        assert_eq!(std::mem::offset_of!(SleepModeBlock, use_markers), 12);
        assert_eq!(SLEEP_MODE_VERSION, 0x0001_002C);
        assert_eq!(size_of::<SleepStatusBlock>(), 136);
        assert_eq!(SLEEP_STATUS_VERSION, 0x0001_0088);
        assert_eq!(size_of::<MarkerBlock>(), 88);
        assert_eq!(std::mem::offset_of!(MarkerBlock, frame), 8);
        assert_eq!(std::mem::offset_of!(MarkerBlock, marker), 16);
        assert_eq!(MARKER_VERSION, 0x0001_0058);
    }

    /// A display no driver knows has no answer, with or without the
    /// library.
    #[test]
    fn unknown_displays_have_no_answer() {
        assert_eq!(vrr(r"\\.\NO_SUCH_DISPLAY"), None);
    }
}
