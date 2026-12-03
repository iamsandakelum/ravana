//! WinHTTP's ways out, vetted: connections to servers that are not
//! loopback are refused, sessions never use a proxy, and proxy discovery,
//! which would ask the network, fails. Errors are set with `SetLastError`.

use std::ffi::c_void;

use super::{names_this_machine, refused};
use crate::ffi::{set_last_error, wide};

/// `ERROR_WINHTTP_CANNOT_CONNECT`.
const CANNOT_CONNECT: u32 = 12_029;

/// `ERROR_WINHTTP_AUTODETECTION_FAILED`.
const AUTODETECTION_FAILED: u32 = 12_180;

/// `WINHTTP_ACCESS_TYPE_NO_PROXY`.
const NO_PROXY: u32 = 1;

/// `WINHTTP_OPTION_PROXY`.
const PROXY_OPTION: u32 = 38;

/// `WinHttpConnect(session, server, port, reserved)`: loopback servers
/// only.
///
/// # Safety
///
/// As WinHTTP's.
unsafe extern "system" fn connect(
    session: *mut c_void,
    server: *const u16,
    port: u16,
    reserved: u32,
) -> *mut c_void {
    let name = unsafe { wide(server) }.unwrap_or_default();
    if !names_this_machine(&name) {
        refused("http", &name);
        set_last_error(CANNOT_CONNECT);
        return std::ptr::null_mut();
    }
    let host = system!(
        "winhttp.dll",
        "WinHttpConnect",
        unsafe extern "system" fn(*mut c_void, *const u16, u16, u32) -> *mut c_void
    );
    unsafe { host(session, server, port, reserved) }
}

/// `WinHttpOpen(agent, access type, proxy, bypass, flags)`: always without
/// a proxy.
///
/// # Safety
///
/// As WinHTTP's.
unsafe extern "system" fn open(
    agent: *const u16,
    access: u32,
    _proxy: *const u16,
    _bypass: *const u16,
    flags: u32,
) -> *mut c_void {
    if access != NO_PROXY {
        tracing::debug!(target: "net", access, "the title's proxy setting is ignored");
    }
    let host = system!(
        "winhttp.dll",
        "WinHttpOpen",
        unsafe extern "system" fn(*const u16, u32, *const u16, *const u16, u32) -> *mut c_void
    );
    unsafe { host(agent, NO_PROXY, std::ptr::null(), std::ptr::null(), flags) }
}

/// `WinHttpSetOption(handle, option, buffer, length)`: a proxy is
/// accepted and not used; other options are WinHTTP's.
///
/// # Safety
///
/// As WinHTTP's.
unsafe extern "system" fn set_option(
    handle: *mut c_void,
    option: u32,
    buffer: *const c_void,
    length: u32,
) -> i32 {
    if option == PROXY_OPTION {
        return 1;
    }
    let host = system!(
        "winhttp.dll",
        "WinHttpSetOption",
        unsafe extern "system" fn(*mut c_void, u32, *const c_void, u32) -> i32
    );
    unsafe { host(handle, option, buffer, length) }
}

/// `WinHttpDetectAutoProxyConfigUrl` and `WinHttpGetProxyForUrl`: proxy
/// discovery fails, with the error set.
extern "system" fn no_proxy_found() -> i32 {
    refused("proxy discovery", "any");
    set_last_error(AUTODETECTION_FAILED);
    0
}

/// `WinHttpGetProxyForUrlEx`, `...Ex2` and `WinHttpGetProxySettingsEx`:
/// proxy discovery fails, as the result.
extern "system" fn no_proxy_result() -> u32 {
    refused("proxy discovery", "any");
    AUTODETECTION_FAILED
}

/// WinHTTP's vetted exports.
pub(super) fn exports() -> Vec<(&'static str, usize)> {
    [
        ("WinHttpConnect", connect as *const ()),
        ("WinHttpOpen", open as *const ()),
        ("WinHttpSetOption", set_option as *const ()),
        (
            "WinHttpDetectAutoProxyConfigUrl",
            no_proxy_found as *const (),
        ),
        ("WinHttpGetProxyForUrl", no_proxy_found as *const ()),
        ("WinHttpGetProxyForUrlEx", no_proxy_result as *const ()),
        ("WinHttpGetProxyForUrlEx2", no_proxy_result as *const ()),
        ("WinHttpGetProxySettingsEx", no_proxy_result as *const ()),
    ]
    .into_iter()
    .map(|(name, function)| (name, function as usize))
    .collect()
}
