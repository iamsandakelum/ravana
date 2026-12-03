//! The system area: the console's identity as one offline retail console
//! (its id, the retail sandbox, and the id this game has for the device),
//! and the analytics area, which describes the device and its system.

use super::{Interface, Methods, Object, add_ref, methods, missing, put_text};
use crate::com::Guid;

/// The system area's provider.
const PROVIDER: Guid = Guid::new(
    0xe349_bd1a,
    0xfc20,
    0x4e40,
    [0xb9, 0x9c, 0x41, 0x78, 0xcc, 0x6b, 0x40, 0x9f],
);

/// The system area's interface id in the older table, with the same
/// slots.
const OLDER_IID: Guid = Guid::new(
    0x6fd7_1f09,
    0x7513,
    0x49f0,
    [0x89, 0xbc, 0xbf, 0xaf, 0x5d, 0xf6, 0xf8, 0x52],
);

/// The system area's interface id.
const IID: Guid = Guid::new(
    0x1861_cf2e,
    0xe18b,
    0x4834,
    [0xa9, 0xf5, 0xb4, 0xa4, 0xe6, 0xef, 0xb4, 0xcf],
);

/// The analytics area's provider and interface id.
const ANALYTICS: Guid = Guid::new(
    0xb884_675d,
    0xb738,
    0x4a9c,
    [0x81, 0x5d, 0x9a, 0x9a, 0x1e, 0x0c, 0x6c, 0x9b],
);

/// The console id: 38 characters.
const CONSOLE_ID: &str = "524156414E4100000000000000000000000001";

/// The sandbox of retail consoles, which the game insists on.
const SANDBOX: &str = "RETAIL";

/// The id this game has for the device: 32 bytes in base64.
const DEVICE_ID: &str = "UmF2YW5hIG9mZmxpbmUgY29uc29sZSBpZGVudGl0eS4=";

/// The console system's version: one the game treats as current.
const SYSTEM_VERSION: Version = Version {
    major: 10,
    minor: 0,
    build: 26_100,
    revision: 9_628,
};

/// `XVersion`, as the game reads it: major first.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
struct Version {
    /// Major version.
    major: u16,
    /// Minor version.
    minor: u16,
    /// Build.
    build: u16,
    /// Revision.
    revision: u16,
}

/// `XSystemAnalyticsInfo`.
#[repr(C)]
#[derive(Debug)]
struct AnalyticsInfo {
    /// The system's version.
    system: Version,
    /// The hosting system's version.
    hosting: Version,
    /// The device family, NUL-terminated.
    family: [u8; 64],
    /// The device form, NUL-terminated.
    form: [u8; 64],
}

/// `text` as a NUL-terminated field.
fn field(text: &str) -> [u8; 64] {
    let mut out = [0; 64];
    let length = text.len().min(63);
    out[..length].copy_from_slice(&text.as_bytes()[..length]);
    out
}

/// `XSystemGetConsoleId(size, buffer, used out)`.
///
/// # Safety
///
/// `buffer` is null or `size` bytes; `used` is null or room for a size.
unsafe extern "system" fn console_id(
    _this: *const Object,
    size: usize,
    buffer: *mut u8,
    used: *mut usize,
) -> i32 {
    unsafe { put_text(CONSOLE_ID, size, buffer, used) }
}

/// `XSystemGetXboxLiveSandboxId(size, buffer, used out)`.
///
/// # Safety
///
/// As [`console_id`].
unsafe extern "system" fn sandbox_id(
    _this: *const Object,
    size: usize,
    buffer: *mut u8,
    used: *mut usize,
) -> i32 {
    unsafe { put_text(SANDBOX, size, buffer, used) }
}

/// `XSystemGetAppSpecificDeviceId(size, buffer, used out)`.
///
/// # Safety
///
/// As [`console_id`].
unsafe extern "system" fn device_id(
    _this: *const Object,
    size: usize,
    buffer: *mut u8,
    used: *mut usize,
) -> i32 {
    unsafe { put_text(DEVICE_ID, size, buffer, used) }
}

/// `XSystemGetAnalyticsInfo()`: a structure this large comes back through
/// the caller's buffer, whose address is returned.
///
/// # Safety
///
/// `out` is room for the structure.
unsafe extern "system" fn analytics_info(
    _this: *const Object,
    out: *mut AnalyticsInfo,
) -> *mut AnalyticsInfo {
    if !out.is_null() {
        let info = AnalyticsInfo {
            system: SYSTEM_VERSION,
            hosting: SYSTEM_VERSION,
            family: field("Xbox"),
            form: field(crate::xmem::budget::console().name()),
        };
        unsafe { out.write_unaligned(info) };
    }
    out
}

/// The system area's methods.
static METHODS: Methods = methods([
    missing::<0> as *const (),
    add_ref as *const (),
    add_ref as *const (),
    console_id as *const (),
    sandbox_id as *const (),
    device_id as *const (),
]);

/// The analytics area's methods.
static ANALYTICS_METHODS: Methods = methods([
    missing::<0> as *const (),
    add_ref as *const (),
    add_ref as *const (),
    analytics_info as *const (),
]);

/// The system area's object.
static OBJECT: Object = Object::new("system", &METHODS);

/// The analytics area's object.
static ANALYTICS_OBJECT: Object = Object::new("analytics", &ANALYTICS_METHODS);

/// Both areas' interfaces.
pub(super) static INTERFACES: &[Interface] = &[
    (PROVIDER, OLDER_IID, &OBJECT),
    (PROVIDER, IID, &OBJECT),
    (ANALYTICS, ANALYTICS, &ANALYTICS_OBJECT),
];

#[cfg(test)]
mod tests {
    use super::{AnalyticsInfo, SANDBOX, analytics_info, console_id, device_id, sandbox_id};
    use crate::com::{E_NOT_SUFFICIENT_BUFFER, S_OK};

    /// The ids fit the game's buffers, NUL included; a short buffer is
    /// refused.
    #[test]
    fn identity() {
        let this = std::ptr::null();
        let mut buffer = [0_u8; 64];
        let mut used = 0;
        assert_eq!(
            unsafe { sandbox_id(this, 32, buffer.as_mut_ptr(), &raw mut used) },
            S_OK
        );
        assert_eq!(&buffer[..used], b"RETAIL\0");
        assert_eq!(used, SANDBOX.len() + 1);
        assert_eq!(
            unsafe { console_id(this, 39, buffer.as_mut_ptr(), &raw mut used) },
            S_OK
        );
        assert_eq!(used, 39);
        assert_eq!(
            unsafe { device_id(this, 45, buffer.as_mut_ptr(), &raw mut used) },
            S_OK
        );
        assert_eq!(used, 45);
        assert_eq!(
            unsafe { device_id(this, 44, buffer.as_mut_ptr(), &raw mut used) },
            E_NOT_SUFFICIENT_BUFFER
        );
    }

    /// The analytics describe a current console system, major version
    /// first.
    #[test]
    fn analytics() {
        let mut info = std::mem::MaybeUninit::<AnalyticsInfo>::uninit();
        let out = unsafe { analytics_info(std::ptr::null(), info.as_mut_ptr()) };
        assert_eq!(out, info.as_mut_ptr());
        let info = unsafe { info.assume_init() };
        assert_eq!((info.system.major, info.system.build), (10, 26_100));
        assert_eq!(&info.family[..5], b"Xbox\0");
        assert!(info.form.starts_with(b"Xbox Series "));
    }
}
