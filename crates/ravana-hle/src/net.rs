//! The game's network calls, answered as a console with no network: Ravana
//! never lets the game reach the internet, not even its crash uploader.
//! Sockets, name lookups and HTTP sessions fail with a "network down"
//! error; purely local helpers (byte order, address parsing, the host name)
//! work, and URL parsing stays the host's.

use std::ffi::{c_char, c_void};

use windows::Win32::Foundation::{SetLastError, WIN32_ERROR};

/// `WSAENETDOWN`.
const NETWORK_DOWN: u32 = 10_050;

/// `WSAHOST_NOT_FOUND`.
const HOST_NOT_FOUND: i32 = 11_001;

/// `ERROR_WINHTTP_CANNOT_CONNECT`.
const CANNOT_CONNECT: u32 = 12_029;

/// `SOCKET_ERROR`.
const SOCKET_ERROR: i32 = -1;

/// `INVALID_SOCKET`.
const INVALID_SOCKET: usize = usize::MAX;

/// `INADDR_NONE`.
const ADDRESS_NONE: u32 = u32::MAX;

/// Bytes of `WSADATA` on 64-bit Windows.
const WSADATA_SIZE: usize = 408;

/// Ravana's replacement for the socket function `name`. Everything that
/// could reach the network is answered offline, including functions not
/// listed here; only pure helpers stay the host's.
pub(crate) fn find_socket(name: &str) -> Option<*const ()> {
    let function = match name {
        "htonl" | "htons" | "ntohl" | "ntohs" | "inet_ntoa" | "inet_ntop" | "inet_pton"
        | "InetNtopW" | "InetPtonW" | "WSASetLastError" => return None,
        "getaddrinfo" | "GetAddrInfoW" | "GetAddrInfoExW" => lookup_failed as *const (),
        "freeaddrinfo" | "FreeAddrInfoW" | "FreeAddrInfoExW" => free_nothing as *const (),
        "WSAStartup" => startup as *const (),
        "WSACleanup" => cleanup as *const (),
        "WSAGetLastError" => last_error as *const (),
        "socket" | "accept" | "WSASocketA" | "WSASocketW" | "WSAAccept" => no_socket as *const (),
        "gethostbyname" | "gethostbyaddr" => host_not_found as *const (),
        "gethostname" => host_name as *const (),
        "__WSAFDIsSet" => not_in_set as *const (),
        _ => socket_failed as *const (),
    };
    Some(function)
}

/// Ravana's replacement for the socket function with `ordinal`, closed in
/// the same way: only the pure helpers stay the host's.
pub(crate) fn find_socket_ordinal(ordinal: u16) -> Option<*const ()> {
    let function = match ordinal {
        8 | 12 | 14 | 15 | 112 => return None,
        1 | 23 => no_socket as *const (),
        9 => host_to_network_short as *const (),
        11 => parse_address as *const (),
        51 | 52 => host_not_found as *const (),
        57 => host_name as *const (),
        111 => last_error as *const (),
        115 => startup as *const (),
        116 => cleanup as *const (),
        151 => not_in_set as *const (),
        _ => socket_failed as *const (),
    };
    Some(function)
}

/// Ravana's replacement for the WinHTTP function `name`: every call that
/// could reach a server is answered offline; URL and time conversions stay
/// the host's.
pub(crate) fn find_http(name: &str) -> Option<*const ()> {
    let function = match name {
        "WinHttpCrackUrl"
        | "WinHttpCreateUrl"
        | "WinHttpTimeFromSystemTime"
        | "WinHttpTimeToSystemTime" => {
            return None;
        }
        "WinHttpOpen"
        | "WinHttpConnect"
        | "WinHttpOpenRequest"
        | "WinHttpWebSocketCompleteUpgrade" => no_handle as *const (),
        "WinHttpCloseHandle" => close_handle as *const (),
        "WinHttpSetStatusCallback" => no_callback as *const (),
        _ => http_failed as *const (),
    };
    Some(function)
}

/// Sets the thread's last error.
fn fail_with(code: u32) {
    unsafe { SetLastError(WIN32_ERROR(code)) };
}

/// `WSAStartup`: succeeds, so the game's code goes on to find no network.
///
/// # Safety
///
/// `data` is null or room for a `WSADATA`.
unsafe extern "system" fn startup(version: u16, data: *mut u8) -> i32 {
    if !data.is_null() {
        unsafe { data.write_bytes(0, WSADATA_SIZE) };
        let words = [version.to_le_bytes(), 0x0202_u16.to_le_bytes()].concat();
        unsafe { data.copy_from_nonoverlapping(words.as_ptr(), words.len()) };
    }
    tracing::debug!(target: "net", "the game started sockets; the network stays off");
    0
}

/// `WSACleanup`.
extern "system" fn cleanup() -> i32 {
    0
}

/// `WSAGetLastError`.
extern "system" fn last_error() -> i32 {
    i32::try_from(unsafe { windows::Win32::Foundation::GetLastError() }.0).unwrap_or(i32::MAX)
}

/// `socket` and `accept`: no socket, the network is down.
extern "system" fn no_socket() -> usize {
    fail_with(NETWORK_DOWN);
    INVALID_SOCKET
}

/// Every call on a socket: the network is down.
extern "system" fn socket_failed() -> i32 {
    fail_with(NETWORK_DOWN);
    SOCKET_ERROR
}

/// `getaddrinfo`: no host is found; the result is cleared.
///
/// # Safety
///
/// `result` is null or room for a pointer.
unsafe extern "system" fn lookup_failed(
    _node: *const c_char,
    _service: *const c_char,
    _hints: *const c_void,
    result: *mut *mut c_void,
) -> i32 {
    if !result.is_null() {
        unsafe { result.write(std::ptr::null_mut()) };
    }
    tracing::debug!(target: "net", "the game looked up a host; the network stays off");
    fail_with(HOST_NOT_FOUND.cast_unsigned());
    HOST_NOT_FOUND
}

/// `freeaddrinfo`: nothing was handed out.
extern "system" fn free_nothing(_list: *mut c_void) {}

/// `gethostbyname`: no host.
extern "system" fn host_not_found(_name: *const c_char) -> *mut c_void {
    fail_with(HOST_NOT_FOUND.cast_unsigned());
    std::ptr::null_mut()
}

/// `gethostname`: the console's name for itself.
///
/// # Safety
///
/// `name` is null or room for `length` bytes.
unsafe extern "system" fn host_name(name: *mut c_char, length: i32) -> i32 {
    const NAME: &[u8] = b"console\0";
    if name.is_null() || usize::try_from(length).unwrap_or(0) < NAME.len() {
        fail_with(10_014);
        return SOCKET_ERROR;
    }
    let target = name.cast::<u8>();
    unsafe { target.copy_from_nonoverlapping(NAME.as_ptr(), NAME.len()) };
    0
}

/// `htons`.
extern "system" fn host_to_network_short(value: u16) -> u16 {
    value.to_be()
}

/// `inet_addr`: a dotted address in network order, or `INADDR_NONE`.
///
/// # Safety
///
/// `text` is null or a NUL-terminated string.
unsafe extern "system" fn parse_address(text: *const c_char) -> u32 {
    if text.is_null() {
        return ADDRESS_NONE;
    }
    let text = unsafe { std::ffi::CStr::from_ptr(text) }.to_string_lossy();
    text.trim()
        .parse::<std::net::Ipv4Addr>()
        .map_or(ADDRESS_NONE, |address| u32::from_ne_bytes(address.octets()))
}

/// `__WSAFDIsSet`: no socket is in any set.
extern "system" fn not_in_set(_socket: usize, _set: *const c_void) -> i32 {
    0
}

/// `WinHttpOpen`, `WinHttpConnect` and `WinHttpOpenRequest`: no handle,
/// the server cannot be reached.
extern "system" fn no_handle() -> *mut c_void {
    tracing::debug!(target: "net", "the game opened an HTTP session; the network stays off");
    fail_with(CANNOT_CONNECT);
    std::ptr::null_mut()
}

/// Every other WinHTTP call: the server cannot be reached.
extern "system" fn http_failed() -> i32 {
    fail_with(CANNOT_CONNECT);
    crate::FALSE
}

/// `WinHttpCloseHandle`: nothing was opened.
extern "system" fn close_handle(_handle: *mut c_void) -> i32 {
    crate::TRUE
}

/// `WinHttpSetStatusCallback`: refused, as with no session.
extern "system" fn no_callback() -> *mut c_void {
    fail_with(CANNOT_CONNECT);
    usize::MAX as *mut c_void
}

#[cfg(test)]
mod tests {
    use super::{
        find_http, find_socket_ordinal, host_to_network_short, no_handle, no_socket, parse_address,
    };

    /// Nothing reaches the network; local helpers work.
    #[test]
    fn offline() {
        assert!(no_handle().is_null());
        assert_eq!(no_socket(), usize::MAX);
        assert_eq!(host_to_network_short(0x1234), 0x3412);
        let parsed = unsafe { parse_address(c"10.0.0.1".as_ptr()) };
        assert_eq!(parsed.to_ne_bytes(), [10, 0, 0, 1]);
        assert!(find_http("WinHttpSendRequest").is_some());
        assert!(find_http("WinHttpCrackUrl").is_none());
        assert!(find_socket_ordinal(4).is_some());
        assert!(find_socket_ordinal(8).is_none());
        assert!(find_socket_ordinal(300).is_some());
        assert!(super::find_socket("WSAConnect").is_some());
        assert!(super::find_socket("htonl").is_none());
    }
}
