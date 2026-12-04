//! The networking area, as an offline console answers it: the network
//! stack is up, which the game waits for, but reaches nothing, so the
//! connectivity hint says so and never changes; what comes from the online
//! services, such as a web address's security information, is unreachable.

use std::ffi::{c_char, c_void};

use super::calls::{self, AsyncBlock};
use super::{Interface, Methods, Object, add_ref, identity, methods, missing, put, text, token};
use crate::com::Guid;

/// The area's provider.
const PROVIDER: Guid = Guid::new(
    0x37e5_6907,
    0x2f10,
    0x41e8,
    [0xb7, 0x2f, 0x36, 0xed, 0xb1, 0x85, 0x33, 0x1a],
);

/// The area's interface id.
const IID: Guid = Guid::new(
    0xbf23_46b2,
    0x39af,
    0x4658,
    [0xb5, 0xea, 0x44, 0x71, 0x3c, 0x7e, 0x83, 0xb3],
);

/// `HRESULT_FROM_WIN32(ERROR_NETWORK_UNREACHABLE)`.
const UNREACHABLE: i32 = 0x8007_04CF_u32.cast_signed();

/// The preferred local UDP port for multiplayer: the console's default.
const UDP_PORT: u16 = 3074;

/// `XNetworkingConnectivityLevelHint::None`.
const NO_CONNECTIVITY: u32 = 1;

/// The identity of port queries.
static PORT: u8 = 0;

/// The identity of security information queries.
static SECURITY: u8 = 0;

/// `XNetworkingConnectivityHint`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ConnectivityHint {
    /// How far the console reaches.
    level: u32,
    /// What using the network costs.
    cost: u32,
    /// The network interface's IANA type.
    interface_type: u32,
    /// Whether the network stack is up.
    initialized: bool,
    /// Whether a data limit is near.
    approaching_data_limit: bool,
    /// Whether a data limit is passed.
    over_data_limit: bool,
    /// Whether the console is roaming.
    roaming: bool,
}

/// The hint of an offline console: up, reaching nothing.
const OFFLINE: ConnectivityHint = ConnectivityHint {
    level: NO_CONNECTIVITY,
    cost: 0,
    interface_type: 0,
    initialized: true,
    approaching_data_limit: false,
    over_data_limit: false,
    roaming: false,
};

/// `XNetworkingGetPreferredLocalUdpMultiplayerPort(port out)`.
///
/// # Safety
///
/// `out` is null or room for a port.
unsafe extern "system" fn udp_port(_this: *const Object, out: *mut u16) -> i32 {
    unsafe { put(out, UDP_PORT) }
}

/// `XNetworkingGetPreferredLocalUdpMultiplayerPortAsync(block)`.
///
/// # Safety
///
/// `block` is null or an async block.
unsafe extern "system" fn udp_port_async(_this: *const Object, block: *mut AsyncBlock) -> i32 {
    calls::finish(block, identity(&PORT), Ok(calls::payload(&UDP_PORT)))
}

/// `XNetworkingGetPreferredLocalUdpMultiplayerPortAsyncResult(block, port
/// out)`.
///
/// # Safety
///
/// `block` is null or an async block; `out` is null or room for a port.
unsafe extern "system" fn udp_port_result(
    _this: *const Object,
    block: *mut AsyncBlock,
    out: *mut u16,
) -> i32 {
    unsafe { calls::take(block, identity(&PORT), out) }
}

/// `XNetworkingQuerySecurityInformationForUrlAsync(address, block)`: the
/// information comes from the online services.
///
/// # Safety
///
/// `url` is null or a NUL-terminated string; `block` is null or an async
/// block.
unsafe extern "system" fn security_async(
    _this: *const Object,
    url: *const c_char,
    block: *mut AsyncBlock,
) -> i32 {
    let url = unsafe { text(url) }.unwrap_or_default();
    tracing::debug!(target: "runtime", url, "security information for an address is unreachable offline");
    calls::finish(block, identity(&SECURITY), Err(UNREACHABLE))
}

/// `XNetworkingQuerySecurityInformationForUrlAsyncResultSize(block, size
/// out)`.
///
/// # Safety
///
/// `block` is null or an async block; `out` is null or room for a size.
unsafe extern "system" fn security_size(
    _this: *const Object,
    block: *mut AsyncBlock,
    out: *mut usize,
) -> i32 {
    unsafe { calls::result_size(std::ptr::null(), block, out) }
}

/// `XNetworkingQuerySecurityInformationForUrlAsyncResult(block, size, used
/// out, buffer, information out)`.
///
/// # Safety
///
/// `block` is null or an async block; `buffer` is null or `size` bytes;
/// `used` is null or room for a size.
unsafe extern "system" fn security_result(
    _this: *const Object,
    block: *mut AsyncBlock,
    size: usize,
    used: *mut usize,
    buffer: *mut u8,
    _information: *mut *const c_void,
) -> i32 {
    let identity = std::ptr::without_provenance(identity(&SECURITY));
    unsafe { calls::result(std::ptr::null(), block, identity, size, buffer.cast(), used) }
}

/// `XNetworkingQuerySecurityInformationForUrlUtf16Async(address, block)`:
/// as [`security_async`].
///
/// # Safety
///
/// `url` is null or a NUL-terminated UTF-16 string; `block` is null or an
/// async block.
unsafe extern "system" fn security_async_wide(
    _this: *const Object,
    url: *const u16,
    block: *mut AsyncBlock,
) -> i32 {
    let url = unsafe { crate::ffi::wide(url) }.unwrap_or_default();
    tracing::debug!(target: "runtime", url, "security information for an address is unreachable offline");
    calls::finish(block, identity(&SECURITY), Err(UNREACHABLE))
}

/// `XNetworkingVerifyServerCertificate(request, information)`: without
/// security information, no certificate passes.
extern "system" fn verify_certificate(
    _this: *const Object,
    _request: *mut c_void,
    _information: *const c_void,
) -> i32 {
    UNREACHABLE
}

/// `XNetworkingGetConnectivityHint(hint out)`.
///
/// # Safety
///
/// `out` is null or room for the hint.
unsafe extern "system" fn connectivity_hint(
    _this: *const Object,
    out: *mut ConnectivityHint,
) -> i32 {
    unsafe { put(out, OFFLINE) }
}

/// `XNetworkingRegisterConnectivityHintChanged(queue, context, callback,
/// token out)` and `XNetworkingRegisterPreferredLocalUdpMultiplayerPortChanged`
/// alike: neither ever changes, so the callback never runs.
///
/// # Safety
///
/// `out` is null or room for a token.
unsafe extern "system" fn register_hint(
    _this: *const Object,
    _queue: *const c_void,
    _context: *mut c_void,
    _callback: *const c_void,
    out: *mut u64,
) -> i32 {
    unsafe { put(out, token()) }
}

/// `XNetworkingUnregisterConnectivityHintChanged(token, wait)`, and the
/// port's.
extern "system" fn unregister_hint(_this: *const Object, _token: u64, _wait: u8) -> bool {
    true
}

/// The area's methods.
static METHODS: Methods = methods([
    missing::<0> as *const (),
    add_ref as *const (),
    add_ref as *const (),
    udp_port as *const (),
    udp_port_async as *const (),
    udp_port_result as *const (),
    register_hint as *const (),
    unregister_hint as *const (),
    security_async as *const (),
    security_size as *const (),
    security_result as *const (),
    security_async_wide as *const (),
    security_size as *const (),
    security_result as *const (),
    verify_certificate as *const (),
    connectivity_hint as *const (),
    register_hint as *const (),
    unregister_hint as *const (),
]);

/// The area's object.
static OBJECT: Object = Object::new("networking", &METHODS);

/// The area's interfaces: the provider's own id, and the 2026 one.
pub(super) static INTERFACES: &[Interface] =
    &[(PROVIDER, PROVIDER, &OBJECT), (PROVIDER, IID, &OBJECT)];

#[cfg(test)]
mod tests {
    use super::super::calls::AsyncBlock;
    use super::{
        ConnectivityHint, OFFLINE, UDP_PORT, UNREACHABLE, connectivity_hint, security_async,
        security_size, udp_port_async, udp_port_result,
    };
    use crate::com::S_OK;

    /// The stack is up and reaches nothing; the port is the default; the
    /// services are unreachable.
    #[test]
    fn offline_but_up() {
        let this = std::ptr::null();
        let mut hint = ConnectivityHint {
            initialized: false,
            ..OFFLINE
        };
        assert_eq!(unsafe { connectivity_hint(this, &raw mut hint) }, S_OK);
        assert_eq!(hint, OFFLINE);
        assert_eq!(size_of::<ConnectivityHint>(), 16);
        let mut block = AsyncBlock::blank();
        let block = &raw mut block;
        assert_eq!(unsafe { udp_port_async(this, block) }, S_OK);
        let mut port = 0;
        assert_eq!(unsafe { udp_port_result(this, block, &raw mut port) }, S_OK);
        assert_eq!(port, UDP_PORT);
        let mut query = AsyncBlock::blank();
        let query = &raw mut query;
        assert_eq!(
            unsafe { security_async(this, c"https://example.com".as_ptr(), query) },
            S_OK
        );
        let mut size = 0;
        assert_eq!(
            unsafe { security_size(this, query, &raw mut size) },
            UNREACHABLE
        );
    }
}
