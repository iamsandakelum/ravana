//! The display areas: HDR mode, which stays off while frames are presented
//! in SDR; screen timeout deferrals, which keep the display on as on the
//! console; opening addresses, which an offline console does not do; and
//! screenshots, which wait for frames to be presented.

use std::ffi::{c_char, c_void};

use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Power::{
    PowerClearRequest, PowerCreateRequest, PowerRequestDisplayRequired, PowerSetRequest,
};
use windows::Win32::System::Threading::{
    POWER_REQUEST_CONTEXT_SIMPLE_STRING, REASON_CONTEXT, REASON_CONTEXT_0,
};
use windows::core::PWSTR;

use super::{Handles, Interface, Methods, Object, add_ref, methods, missing, put, text};
use crate::com::{E_INVALIDARG, Guid};

/// The HDR area's provider.
const HDR_PROVIDER: Guid = Guid::new(
    0x03f0_fe74,
    0xfdd9,
    0x4e5c,
    [0xb6, 0x30, 0xf9, 0x33, 0x9c, 0x47, 0xac, 0xc5],
);

/// The HDR area's interface id.
const HDR_IID: Guid = Guid::new(
    0x35f0_7670,
    0x706e,
    0x4bfb,
    [0x94, 0x76, 0x09, 0x07, 0x98, 0xc5, 0xeb, 0xf3],
);

/// The shell area's provider and interface id: addresses and deferrals.
const SHELL: Guid = Guid::new(
    0x1b33_9674,
    0x328d,
    0x4283,
    [0xa2, 0x00, 0x31, 0x71, 0xf1, 0x8d, 0x36, 0x39],
);

/// The capture area's provider.
const CAPTURE_PROVIDER: Guid = Guid::new(
    0xa4f1_aee2,
    0x4bf1,
    0x4485,
    [0xb0, 0x08, 0xa7, 0xc2, 0x6d, 0x52, 0xac, 0x27],
);

/// The capture area's interface id.
const CAPTURE_IID: Guid = Guid::new(
    0x22e6_72d7,
    0xb4e3,
    0x406c,
    [0xbd, 0x50, 0x8f, 0x0d, 0x25, 0x23, 0x6f, 0x9e],
);

/// `HRESULT_FROM_WIN32(ERROR_NOT_SUPPORTED)`.
const NOT_SUPPORTED: i32 = 0x8007_0032_u32.cast_signed();

/// `XDisplayHdrModeResult::Disabled`.
const HDR_DISABLED: u32 = 2;

/// `XDisplayHdrModeResult::Enabled`.
const HDR_ENABLED: u32 = 1;

/// The documented HDR display range, in nits: what `RAVANA_HDR_INFO=1`
/// gives the title.
const HDR_DEFAULTS: [f32; 3] = [0.01, 1000.0, 1000.0];

/// `XDisplayHdrModeInfo`, in nits.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
struct HdrModeInfo {
    /// The darkest the display shows.
    darkest: f32,
    /// The brightest it shows on part of the screen.
    brightest: f32,
    /// The brightest it shows over the whole screen.
    brightest_full_frame: f32,
}

/// A screen timeout deferral: the power request that keeps the display on
/// until it is dropped.
#[derive(Debug)]
struct Deferral(HANDLE);

unsafe impl Send for Deferral {}

unsafe impl Sync for Deferral {}

impl Drop for Deferral {
    /// Lets the display sleep again.
    fn drop(&mut self) {
        let _ = unsafe { PowerClearRequest(self.0, PowerRequestDisplayRequired) };
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// The deferrals the game holds.
static DEFERRALS: Handles<Deferral> = Handles::new();

/// The display range `RAVANA_HDR_INFO` gives the title: `1` for the
/// documented HDR defaults, or exactly three numbers, the darkest, the
/// brightest and the brightest over the whole screen.
fn info_switch(value: &str) -> Option<HdrModeInfo> {
    let numbers: Vec<f32> = if value.trim() == "1" {
        HDR_DEFAULTS.to_vec()
    } else {
        value
            .split(',')
            .map(|number| number.trim().parse().ok())
            .collect::<Option<Vec<f32>>>()?
    };
    let [darkest, brightest, brightest_full_frame] = numbers[..] else {
        return None;
    };
    Some(HdrModeInfo {
        darkest,
        brightest,
        brightest_full_frame,
    })
}

/// `XDisplayTryEnableHdrMode(preference, info)`: disabled, as frames are
/// presented in SDR, and the title's display range left as it had it,
/// unless `RAVANA_HDR_INFO` gives one; `RAVANA_HDR_ENABLED=1` answers
/// enabled instead, for tests only.
///
/// # Safety
///
/// `info` is null or the title's information.
unsafe extern "system" fn try_enable_hdr(
    _this: *const Object,
    preference: u32,
    info: *mut HdrModeInfo,
) -> u32 {
    let before = (!info.is_null()).then(|| unsafe { info.read_unaligned() });
    let given = std::env::var("RAVANA_HDR_INFO")
        .ok()
        .and_then(|value| info_switch(&value));
    if let Some(given) = given {
        let _ = unsafe { put(info, given) };
    }
    let after = (!info.is_null()).then(|| unsafe { info.read_unaligned() });
    let enabled = std::env::var_os("RAVANA_HDR_ENABLED").is_some_and(|value| value == "1");
    tracing::info!(target: "runtime", preference, ?before, ?after, enabled, "the game asked for HDR; frames are presented in SDR");
    if enabled { HDR_ENABLED } else { HDR_DISABLED }
}

/// `XLaunchUri(user, address)`: an offline console opens no addresses.
///
/// # Safety
///
/// `uri` is null or a NUL-terminated string.
unsafe extern "system" fn launch_uri(
    _this: *const Object,
    _user: *const c_void,
    uri: *const c_char,
) -> i32 {
    let uri = unsafe { text(uri) }.unwrap_or_default();
    tracing::info!(target: "runtime", uri, "the game asked to open an address; Ravana stays offline");
    NOT_SUPPORTED
}

/// `XDisplayAcquireTimeoutDeferral(deferral out)`: the display stays on
/// while the game holds the deferral, as on the console.
///
/// # Safety
///
/// `out` is null or room for a handle.
unsafe extern "system" fn acquire_deferral(_this: *const Object, out: *mut *mut c_void) -> i32 {
    if out.is_null() {
        return E_INVALIDARG;
    }
    let mut reason: Vec<u16> = "The game keeps the display on\0".encode_utf16().collect();
    let context = REASON_CONTEXT {
        Version: 0,
        Flags: POWER_REQUEST_CONTEXT_SIMPLE_STRING,
        Reason: REASON_CONTEXT_0 {
            SimpleReasonString: PWSTR(reason.as_mut_ptr()),
        },
    };
    let request = match unsafe { PowerCreateRequest(&raw const context) } {
        Ok(request) => Deferral(request),
        Err(error) => return error.code().0,
    };
    if let Err(error) = unsafe { PowerSetRequest(request.0, PowerRequestDisplayRequired) } {
        return error.code().0;
    }
    unsafe { put(out, DEFERRALS.add(request)) }
}

/// `XDisplayCloseTimeoutDeferralHandle(deferral)`.
extern "system" fn close_deferral(_this: *const Object, deferral: *mut c_void) {
    DEFERRALS.remove(deferral);
}

/// `XAppCaptureTakeScreenshot(user, result out)`: not until frames are
/// presented.
extern "system" fn take_screenshot(
    _this: *const Object,
    _user: *const c_void,
    _result: *mut c_void,
) -> i32 {
    tracing::info!(target: "runtime", "the game asked for a screenshot; none can be taken until frames are presented");
    NOT_SUPPORTED
}

/// The HDR area's methods.
static HDR_METHODS: Methods = methods([
    missing::<0> as *const (),
    add_ref as *const (),
    add_ref as *const (),
    missing::<3> as *const (),
    try_enable_hdr as *const (),
]);

/// The shell area's methods.
static SHELL_METHODS: Methods = methods([
    missing::<0> as *const (),
    add_ref as *const (),
    add_ref as *const (),
    launch_uri as *const (),
    acquire_deferral as *const (),
    close_deferral as *const (),
]);

/// The capture area's methods.
static CAPTURE_METHODS: Methods = methods([
    missing::<0> as *const (),
    add_ref as *const (),
    add_ref as *const (),
    missing::<3> as *const (),
    missing::<4> as *const (),
    take_screenshot as *const (),
]);

/// The HDR area's object.
static HDR_OBJECT: Object = Object::new("hdr", &HDR_METHODS);

/// The shell area's object.
static SHELL_OBJECT: Object = Object::new("shell", &SHELL_METHODS);

/// The capture area's object.
static CAPTURE_OBJECT: Object = Object::new("capture", &CAPTURE_METHODS);

/// The three areas' interfaces.
pub(super) static INTERFACES: &[Interface] = &[
    (HDR_PROVIDER, HDR_IID, &HDR_OBJECT),
    (SHELL, SHELL, &SHELL_OBJECT),
    (CAPTURE_PROVIDER, CAPTURE_IID, &CAPTURE_OBJECT),
];

#[cfg(test)]
mod tests {
    use super::{
        DEFERRALS, HDR_DISABLED, HdrModeInfo, NOT_SUPPORTED, acquire_deferral, close_deferral,
        info_switch, launch_uri, try_enable_hdr,
    };

    /// Case 8.6.11: HDR stays off with the title's display range left as
    /// it was; addresses stay closed.
    #[test]
    fn sdr_and_offline() {
        let this = std::ptr::null();
        let mut info = HdrModeInfo {
            darkest: -1.0,
            brightest: -1.0,
            brightest_full_frame: -1.0,
        };
        assert_eq!(
            unsafe { try_enable_hdr(this, 0, &raw mut info) },
            HDR_DISABLED
        );
        if std::env::var_os("RAVANA_HDR_INFO").is_none() {
            assert!((info.brightest + 1.0).abs() < f32::EPSILON);
        }
        let uri = c"https://example.com".as_ptr();
        assert_eq!(
            unsafe { launch_uri(this, std::ptr::null(), uri) },
            NOT_SUPPORTED
        );
    }

    /// `RAVANA_HDR_INFO`: `1` gives the documented HDR range, three
    /// numbers give themselves, anything else nothing.
    #[test]
    fn hdr_info_switch() {
        let defaults = info_switch("1").unwrap();
        assert!((defaults.darkest - 0.01).abs() < f32::EPSILON);
        assert!((defaults.brightest_full_frame - 1000.0).abs() < f32::EPSILON);
        let given = info_switch(" 0.5, 600 ,400").unwrap();
        assert!((given.brightest - 600.0).abs() < f32::EPSILON);
        for refused in ["", "2", "1,2", "1,2,3,4", "a,b,c"] {
            assert!(info_switch(refused).is_none(), "{refused}");
        }
    }

    /// A deferral is held until closed.
    #[test]
    fn deferrals() {
        let this = std::ptr::null();
        let mut deferral = std::ptr::null_mut();
        assert_eq!(unsafe { acquire_deferral(this, &raw mut deferral) }, 0);
        assert!(DEFERRALS.get(deferral).is_some());
        close_deferral(this, deferral);
        assert!(DEFERRALS.get(deferral).is_none());
    }
}
