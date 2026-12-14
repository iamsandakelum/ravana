//! Winsock's ways out, vetted: connections, sends with a destination,
//! binds, name lookups and the extension functions handed out through
//! `WSAIoctl`. Errors are set with Winsock's own `WSASetLastError`.

use std::ffi::{c_char, c_void};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use super::{literal, lookup_allowed, loopback, names_this_machine, refused, v4, v6};
use crate::ffi::{narrow, wide};

/// `SOCKET_ERROR`.
const SOCKET_ERROR: i32 = -1;

/// `INVALID_SOCKET`.
const INVALID_SOCKET: usize = usize::MAX;

/// `WSAEINVAL`.
const INVALID: i32 = 10_022;

/// `WSAEADDRNOTAVAIL`.
const ADDRESS_NOT_AVAILABLE: i32 = 10_049;

/// `WSAENETUNREACH`.
const UNREACHABLE: i32 = 10_051;

/// `WSASERVICE_NOT_FOUND`.
const SERVICE_NOT_FOUND: i32 = 10_108;

/// `WSAEOPNOTSUPP`: the call is not supported.
const NOT_SUPPORTED: i32 = 10_045;

/// The socket functions the compatibility layer may lack, whose calls
/// fail as not supported there.
#[cfg(test)]
pub(crate) const MAY_LACK: [&str; 2] = ["WSAConnectByList", "GetAddrInfoExA"];

/// `WSAHOST_NOT_FOUND`.
const HOST_NOT_FOUND: i32 = 11_001;

/// `AF_INET`.
const INET: u16 = 2;

/// `AF_INET6`.
const INET6: u16 = 23;

/// `SOL_SOCKET`.
const SOCKET_LEVEL: i32 = 0xFFFF;

/// `SO_TYPE`.
const SOCKET_TYPE: i32 = 0x1008;

/// `SOCK_STREAM`.
const STREAM: i32 = 1;

/// `NI_NUMERICHOST`.
const NUMERIC_HOST: i32 = 2;

/// `NI_NAMEREQD`.
const NAME_REQUIRED: i32 = 4;

/// `SIO_GET_EXTENSION_FUNCTION_POINTER`.
const EXTENSION_FUNCTION: u32 = 0xC800_0006;

/// `SIO_GET_MULTIPLE_EXTENSION_FUNCTION_POINTER`: Registered I/O, whose
/// `RIOSendEx` takes any address.
const MULTIPLE_EXTENSION_FUNCTIONS: u32 = 0xC800_0024;

/// `WSAID_CONNECTEX`, as its 16 bytes.
const CONNECT_EX: [u8; 16] = guid_bytes(
    0x25a2_07b9,
    0xddf3,
    0x4660,
    [0x8e, 0xe9, 0x76, 0xe5, 0x8c, 0x74, 0x06, 0x3e],
);

/// `WSAID_WSASENDMSG`, as its 16 bytes.
const SEND_MESSAGE: [u8; 16] = guid_bytes(
    0xa441_e712,
    0x754f,
    0x43ca,
    [0x84, 0xa7, 0x0d, 0xee, 0x44, 0xcf, 0x60, 0x6d],
);

/// The bytes of the GUID with fields `a`, `b`, `c` and `d`, as Windows
/// lays them out.
const fn guid_bytes(a: u32, b: u16, c: u16, d: [u8; 8]) -> [u8; 16] {
    let (a, b, c) = (a.to_le_bytes(), b.to_le_bytes(), c.to_le_bytes());
    [
        a[0], a[1], a[2], a[3], b[0], b[1], c[0], c[1], d[0], d[1], d[2], d[3], d[4], d[5], d[6],
        d[7],
    ]
}

/// Sets Winsock's last error for the calling thread.
fn fail(code: i32) {
    let set = system!(
        "ws2_32.dll",
        "WSASetLastError",
        unsafe extern "system" fn(i32)
    );
    unsafe { set(code) };
}

/// The bytes of the socket address of `length` bytes at `address`.
///
/// # Safety
///
/// `address` must be null or hold `length` bytes.
unsafe fn bytes_of<'a>(address: *const u8, length: i32) -> Option<&'a [u8]> {
    let length = usize::try_from(length).ok()?;
    (!address.is_null()).then(|| unsafe { std::slice::from_raw_parts(address, length) })
}

/// The IP address of a socket address: an IPv4 one of 16 bytes or more,
/// an IPv6 one of 28 or more.
fn socket_address(bytes: &[u8]) -> Option<IpAddr> {
    let family = u16::from_le_bytes(bytes.get(..2)?.try_into().ok()?);
    match family {
        INET if bytes.len() >= 16 => v4(bytes.get(4..)?).map(IpAddr::V4),
        INET6 if bytes.len() >= 28 => v6(bytes.get(8..)?).map(IpAddr::V6),
        _ => None,
    }
}

/// Whether the socket address of `length` bytes at `address` may be
/// reached for `kind`; a refusal is noted.
///
/// # Safety
///
/// `address` must be null or hold `length` bytes.
unsafe fn vetted(kind: &str, address: *const u8, length: i32) -> bool {
    let found = unsafe { bytes_of(address, length) }.and_then(socket_address);
    match found {
        Some(address) if loopback(address) => true,
        Some(address) => {
            refused(kind, &address.to_string());
            false
        }
        None => {
            refused(kind, "an address of another family");
            false
        }
    }
}

/// `connect(socket, address, length)`.
///
/// # Safety
///
/// As Winsock's.
unsafe extern "system" fn connect(socket: usize, address: *const u8, length: i32) -> i32 {
    if !unsafe { vetted("connect", address, length) } {
        fail(UNREACHABLE);
        return SOCKET_ERROR;
    }
    let host = system!(
        "ws2_32.dll",
        "connect",
        unsafe extern "system" fn(usize, *const u8, i32) -> i32
    );
    unsafe { host(socket, address, length) }
}

/// `WSAConnect(socket, address, length, outgoing data, incoming data, socket
/// quality, group quality)`.
///
/// # Safety
///
/// As Winsock's.
unsafe extern "system" fn wsa_connect(
    socket: usize,
    address: *const u8,
    length: i32,
    outgoing: *const c_void,
    incoming: *mut c_void,
    socket_quality: *const c_void,
    group_quality: *const c_void,
) -> i32 {
    if !unsafe { vetted("connect", address, length) } {
        fail(UNREACHABLE);
        return SOCKET_ERROR;
    }
    let host = system!(
        "ws2_32.dll",
        "WSAConnect",
        unsafe extern "system" fn(
            usize,
            *const u8,
            i32,
            *const c_void,
            *mut c_void,
            *const c_void,
            *const c_void,
        ) -> i32
    );
    unsafe {
        host(
            socket,
            address,
            length,
            outgoing,
            incoming,
            socket_quality,
            group_quality,
        )
    }
}

/// `WSAJoinLeaf(socket, address, length, outgoing data, incoming data, socket
/// quality, group quality, flags)`.
///
/// # Safety
///
/// As Winsock's.
unsafe extern "system" fn join_leaf(
    socket: usize,
    address: *const u8,
    length: i32,
    outgoing: *const c_void,
    incoming: *mut c_void,
    socket_quality: *const c_void,
    group_quality: *const c_void,
    flags: u32,
) -> usize {
    if !unsafe { vetted("join", address, length) } {
        fail(UNREACHABLE);
        return INVALID_SOCKET;
    }
    let host = system!(
        "ws2_32.dll",
        "WSAJoinLeaf",
        unsafe extern "system" fn(
            usize,
            *const u8,
            i32,
            *const c_void,
            *mut c_void,
            *const c_void,
            *const c_void,
            u32,
        ) -> usize
    );
    unsafe {
        host(
            socket,
            address,
            length,
            outgoing,
            incoming,
            socket_quality,
            group_quality,
            flags,
        )
    }
}

/// Whether a connection by the name `name` may go ahead; a refusal sets
/// the error: unreachable for an address, not found for a name.
fn name_vetted(name: Option<&str>) -> bool {
    let name = name.unwrap_or_default();
    if names_this_machine(name) {
        return true;
    }
    refused("connect by name", name);
    fail(if literal(name).is_some() {
        UNREACHABLE
    } else {
        HOST_NOT_FOUND
    });
    false
}

/// `WSAConnectByName`'s arguments after the socket and the two names.
type ByNameRest = (
    *mut u32,
    *mut u8,
    *mut u32,
    *mut u8,
    *const c_void,
    *mut c_void,
);

/// `WSAConnectByNameA(socket, node, service, local length, local address,
/// remote length, remote address, timeout, reserved)`.
///
/// # Safety
///
/// As Winsock's.
unsafe extern "system" fn connect_by_name_narrow(
    socket: usize,
    node: *const c_char,
    service: *const c_char,
    local_length: *mut u32,
    local: *mut u8,
    remote_length: *mut u32,
    remote: *mut u8,
    timeout: *const c_void,
    reserved: *mut c_void,
) -> i32 {
    if !name_vetted(unsafe { narrow(node) }.as_deref()) {
        return 0;
    }
    let rest: ByNameRest = (
        local_length,
        local,
        remote_length,
        remote,
        timeout,
        reserved,
    );
    let host = system!(
        "ws2_32.dll",
        "WSAConnectByNameA",
        unsafe extern "system" fn(
            usize,
            *const c_char,
            *const c_char,
            *mut u32,
            *mut u8,
            *mut u32,
            *mut u8,
            *const c_void,
            *mut c_void,
        ) -> i32
    );
    unsafe {
        host(
            socket, node, service, rest.0, rest.1, rest.2, rest.3, rest.4, rest.5,
        )
    }
}

/// `WSAConnectByNameW(...)`: as [`connect_by_name_narrow`].
///
/// # Safety
///
/// As Winsock's.
unsafe extern "system" fn connect_by_name_wide(
    socket: usize,
    node: *const u16,
    service: *const u16,
    local_length: *mut u32,
    local: *mut u8,
    remote_length: *mut u32,
    remote: *mut u8,
    timeout: *const c_void,
    reserved: *mut c_void,
) -> i32 {
    if !name_vetted(unsafe { wide(node) }.as_deref()) {
        return 0;
    }
    let rest: ByNameRest = (
        local_length,
        local,
        remote_length,
        remote,
        timeout,
        reserved,
    );
    let host = system!(
        "ws2_32.dll",
        "WSAConnectByNameW",
        unsafe extern "system" fn(
            usize,
            *const u16,
            *const u16,
            *mut u32,
            *mut u8,
            *mut u32,
            *mut u8,
            *const c_void,
            *mut c_void,
        ) -> i32
    );
    unsafe {
        host(
            socket, node, service, rest.0, rest.1, rest.2, rest.3, rest.4, rest.5,
        )
    }
}

/// Whether every address of the socket address list at `list` (a count,
/// then pointer-aligned pairs of address and length from offset 8) is
/// loopback.
///
/// # Safety
///
/// `list` must be null or a socket address list.
unsafe fn list_vetted(list: *const u8) -> bool {
    if list.is_null() {
        return false;
    }
    let count = unsafe { list.cast::<i32>().read_unaligned() };
    (0..usize::try_from(count).unwrap_or(0)).all(|index| {
        let pair = list.wrapping_add(8 + index * 16);
        let address = unsafe { pair.cast::<*const u8>().read_unaligned() };
        let length = unsafe { pair.wrapping_add(8).cast::<i32>().read_unaligned() };
        unsafe { vetted("connect by list", address, length) }
    })
}

/// `WSAConnectByList(socket, addresses, local length, local address,
/// remote length, remote address, timeout, reserved)`; where the host
/// lacks it, false with the error of a call not supported.
///
/// # Safety
///
/// As Winsock's.
unsafe extern "system" fn connect_by_list(
    socket: usize,
    list: *const u8,
    local_length: *mut u32,
    local: *mut u8,
    remote_length: *mut u32,
    remote: *mut u8,
    timeout: *const c_void,
    reserved: *mut c_void,
) -> i32 {
    if !unsafe { list_vetted(list) } {
        fail(UNREACHABLE);
        return 0;
    }
    let Some(host) = system_or_lacking!(
        "ws2_32.dll",
        "WSAConnectByList",
        unsafe extern "system" fn(
            usize,
            *const u8,
            *mut u32,
            *mut u8,
            *mut u32,
            *mut u8,
            *const c_void,
            *mut c_void,
        ) -> i32
    ) else {
        fail(NOT_SUPPORTED);
        return 0;
    };
    unsafe {
        host(
            socket,
            list,
            local_length,
            local,
            remote_length,
            remote,
            timeout,
            reserved,
        )
    }
}

/// Winsock's own `WSAIoctl`.
type Ioctl = unsafe extern "system" fn(
    usize,
    u32,
    *const c_void,
    u32,
    *mut c_void,
    u32,
    *mut u32,
    *mut c_void,
    *const c_void,
) -> i32;

/// Winsock's own `WSAIoctl`, looked up once.
fn host_ioctl() -> Ioctl {
    system!("ws2_32.dll", "WSAIoctl", Ioctl)
}

/// `WSAIoctl(socket, code, in, in size, out, out size, returned,
/// overlapped, routine)`: Registered I/O is refused as on an older
/// Windows; `ConnectEx` and `WSASendMsg` handed out are Ravana's vetted
/// ones; every other control is Winsock's.
///
/// # Safety
///
/// As Winsock's.
unsafe extern "system" fn wsa_ioctl(
    socket: usize,
    code: u32,
    input: *const c_void,
    input_size: u32,
    output: *mut c_void,
    output_size: u32,
    returned: *mut u32,
    overlapped: *mut c_void,
    routine: *const c_void,
) -> i32 {
    if code == MULTIPLE_EXTENSION_FUNCTIONS {
        refused("registered I/O", "any");
        fail(INVALID);
        return SOCKET_ERROR;
    }
    let result = unsafe {
        host_ioctl()(
            socket,
            code,
            input,
            input_size,
            output,
            output_size,
            returned,
            overlapped,
            routine,
        )
    };
    if result != 0 || code != EXTENSION_FUNCTION || input.is_null() || output.is_null() {
        return result;
    }
    if input_size < 16 || output_size < 8 {
        return result;
    }
    let mut id = [0_u8; 16];
    unsafe {
        input
            .cast::<u8>()
            .copy_to_nonoverlapping(id.as_mut_ptr(), 16);
    }
    let ours = match id {
        CONNECT_EX => connect_ex as *const () as usize,
        SEND_MESSAGE => send_message as *const () as usize,
        _ => return result,
    };
    unsafe { output.cast::<usize>().write_unaligned(ours) };
    result
}

/// A socket's own `ConnectEx`.
type ConnectEx = unsafe extern "system" fn(
    usize,
    *const u8,
    i32,
    *const c_void,
    u32,
    *mut u32,
    *mut c_void,
) -> i32;

/// Ravana's `ConnectEx(socket, address, length, data, data size, sent,
/// overlapped)`: the address vetted, then the socket's own.
///
/// # Safety
///
/// As Winsock's.
unsafe extern "system" fn connect_ex(
    socket: usize,
    address: *const u8,
    length: i32,
    data: *const c_void,
    data_size: u32,
    sent: *mut u32,
    overlapped: *mut c_void,
) -> i32 {
    if !unsafe { vetted("connect", address, length) } {
        fail(UNREACHABLE);
        return 0;
    }
    let mut own = 0_usize;
    let mut returned = 0_u32;
    let size = u32::try_from(size_of::<usize>()).unwrap_or(8);
    let found = unsafe {
        host_ioctl()(
            socket,
            EXTENSION_FUNCTION,
            CONNECT_EX.as_ptr().cast(),
            16,
            (&raw mut own).cast(),
            size,
            &raw mut returned,
            std::ptr::null_mut(),
            std::ptr::null(),
        )
    };
    if found != 0 || own == 0 {
        return 0;
    }
    let own = unsafe { std::mem::transmute::<usize, ConnectEx>(own) };
    unsafe { own(socket, address, length, data, data_size, sent, overlapped) }
}

/// Ravana's `WSASendMsg(socket, message, flags, sent, overlapped,
/// routine)`: the message's destination, when it has one, vetted.
///
/// # Safety
///
/// As Winsock's.
unsafe extern "system" fn send_message(
    socket: usize,
    message: *const u8,
    flags: u32,
    sent: *mut u32,
    overlapped: *mut c_void,
    routine: *const c_void,
) -> i32 {
    if !message.is_null() {
        let name = unsafe { message.cast::<*const u8>().read_unaligned() };
        let length = unsafe { message.wrapping_add(8).cast::<i32>().read_unaligned() };
        if !name.is_null() && !unsafe { vetted("send", name, length) } {
            fail(UNREACHABLE);
            return SOCKET_ERROR;
        }
    }
    let host = system!(
        "ws2_32.dll",
        "WSASendMsg",
        unsafe extern "system" fn(
            usize,
            *const u8,
            u32,
            *mut u32,
            *mut c_void,
            *const c_void,
        ) -> i32
    );
    unsafe { host(socket, message, flags, sent, overlapped, routine) }
}

/// Whether `socket` is a stream socket, which sends to its peer whatever
/// destination it is given.
fn stream(socket: usize) -> bool {
    let options = system!(
        "ws2_32.dll",
        "getsockopt",
        unsafe extern "system" fn(usize, i32, i32, *mut c_char, *mut i32) -> i32
    );
    let mut kind = 0_i32;
    let mut size = i32::try_from(size_of::<i32>()).unwrap_or(4);
    let asked = unsafe {
        options(
            socket,
            SOCKET_LEVEL,
            SOCKET_TYPE,
            (&raw mut kind).cast(),
            &raw mut size,
        )
    };
    asked == 0 && kind == STREAM
}

/// Whether a send on `socket` to the destination of `length` bytes at
/// `to` may go: no destination, a stream socket, or loopback.
///
/// # Safety
///
/// `to` must be null or hold `length` bytes.
unsafe fn send_vetted(socket: usize, to: *const u8, length: i32) -> bool {
    to.is_null() || stream(socket) || unsafe { vetted("send", to, length) }
}

/// `sendto(socket, buffer, length, flags, to, to length)`.
///
/// # Safety
///
/// As Winsock's.
unsafe extern "system" fn send_to(
    socket: usize,
    buffer: *const c_char,
    length: i32,
    flags: i32,
    to: *const u8,
    to_length: i32,
) -> i32 {
    if !unsafe { send_vetted(socket, to, to_length) } {
        fail(UNREACHABLE);
        return SOCKET_ERROR;
    }
    let host = system!(
        "ws2_32.dll",
        "sendto",
        unsafe extern "system" fn(usize, *const c_char, i32, i32, *const u8, i32) -> i32
    );
    unsafe { host(socket, buffer, length, flags, to, to_length) }
}

/// `WSASendTo(socket, buffers, count, sent, flags, to, to length,
/// overlapped, routine)`.
///
/// # Safety
///
/// As Winsock's.
unsafe extern "system" fn wsa_send_to(
    socket: usize,
    buffers: *const c_void,
    count: u32,
    sent: *mut u32,
    flags: u32,
    to: *const u8,
    to_length: i32,
    overlapped: *mut c_void,
    routine: *const c_void,
) -> i32 {
    if !unsafe { send_vetted(socket, to, to_length) } {
        fail(UNREACHABLE);
        return SOCKET_ERROR;
    }
    let host = system!(
        "ws2_32.dll",
        "WSASendTo",
        unsafe extern "system" fn(
            usize,
            *const c_void,
            u32,
            *mut u32,
            u32,
            *const u8,
            i32,
            *mut c_void,
            *const c_void,
        ) -> i32
    );
    unsafe {
        host(
            socket, buffers, count, sent, flags, to, to_length, overlapped, routine,
        )
    }
}

/// The socket address `bytes` with its address made loopback: the
/// unspecified address of either family narrowed to `127.0.0.1` or
/// `::1`; `None` for any other address that is not loopback.
fn narrowed(bytes: &[u8]) -> Option<Vec<u8>> {
    let address = socket_address(bytes)?;
    if loopback(address) {
        return Some(bytes.to_vec());
    }
    let mut copy = bytes.to_vec();
    match address {
        IpAddr::V4(v4) if v4.is_unspecified() => {
            copy[4..8].copy_from_slice(&Ipv4Addr::LOCALHOST.octets());
        }
        IpAddr::V6(v6) if v6.is_unspecified() => {
            copy[8..24].copy_from_slice(&Ipv6Addr::LOCALHOST.octets());
        }
        _ => return None,
    }
    tracing::info!(target: "net", %address, "a listener on every network is narrowed to loopback");
    Some(copy)
}

/// `bind(socket, address, length)`: loopback as asked, every network
/// narrowed to loopback, anything else refused.
///
/// # Safety
///
/// As Winsock's.
unsafe extern "system" fn bind(socket: usize, address: *const u8, length: i32) -> i32 {
    let Some(bytes) = (unsafe { bytes_of(address, length) }) else {
        fail(ADDRESS_NOT_AVAILABLE);
        return SOCKET_ERROR;
    };
    let Some(asked) = narrowed(bytes) else {
        let shown = socket_address(bytes).map_or_else(
            || String::from("an address of another family"),
            |address| address.to_string(),
        );
        refused("bind", &shown);
        fail(ADDRESS_NOT_AVAILABLE);
        return SOCKET_ERROR;
    };
    let host = system!(
        "ws2_32.dll",
        "bind",
        unsafe extern "system" fn(usize, *const u8, i32) -> i32
    );
    unsafe { host(socket, asked.as_ptr(), length) }
}

/// Whether a lookup of `node` may go ahead; a refusal clears `result`
/// and sets the error.
///
/// # Safety
///
/// `result` must be null or room for a pointer.
unsafe fn lookup_vetted(node: Option<&str>, result: *mut *mut c_void) -> bool {
    if lookup_allowed(node) {
        return true;
    }
    refused("lookup", node.unwrap_or_default());
    if !result.is_null() {
        unsafe { result.write_unaligned(std::ptr::null_mut()) };
    }
    fail(HOST_NOT_FOUND);
    false
}

/// `getaddrinfo(node, service, hints, result)`.
///
/// # Safety
///
/// As Winsock's.
unsafe extern "system" fn get_address_info(
    node: *const c_char,
    service: *const c_char,
    hints: *const c_void,
    result: *mut *mut c_void,
) -> i32 {
    let asked = unsafe { narrow(node) };
    if !unsafe { lookup_vetted(asked.as_deref(), result) } {
        return HOST_NOT_FOUND;
    }
    let host = system!(
        "ws2_32.dll",
        "getaddrinfo",
        unsafe extern "system" fn(
            *const c_char,
            *const c_char,
            *const c_void,
            *mut *mut c_void,
        ) -> i32
    );
    unsafe { host(node, service, hints, result) }
}

/// `GetAddrInfoW(node, service, hints, result)`.
///
/// # Safety
///
/// As Winsock's.
unsafe extern "system" fn get_address_info_wide(
    node: *const u16,
    service: *const u16,
    hints: *const c_void,
    result: *mut *mut c_void,
) -> i32 {
    let asked = unsafe { wide(node) };
    if !unsafe { lookup_vetted(asked.as_deref(), result) } {
        return HOST_NOT_FOUND;
    }
    let host = system!(
        "ws2_32.dll",
        "GetAddrInfoW",
        unsafe extern "system" fn(*const u16, *const u16, *const c_void, *mut *mut c_void) -> i32
    );
    unsafe { host(node, service, hints, result) }
}

/// `GetAddrInfoEx`'s arguments after the two names and the name space.
type InfoExRest = (
    *const c_void,
    *const c_void,
    *mut *mut c_void,
    *const c_void,
    *mut c_void,
    *const c_void,
    *mut c_void,
);

/// `GetAddrInfoExA(name, service, name space, provider, hints, result,
/// timeout, overlapped, routine, handle)`; where the host lacks it, the
/// error of a call not supported, with no result.
///
/// # Safety
///
/// As Winsock's.
unsafe extern "system" fn get_address_info_ex_narrow(
    name: *const c_char,
    service: *const c_char,
    space: u32,
    provider: *const c_void,
    hints: *const c_void,
    result: *mut *mut c_void,
    timeout: *const c_void,
    overlapped: *mut c_void,
    routine: *const c_void,
    handle: *mut c_void,
) -> i32 {
    let asked = unsafe { narrow(name) };
    if !unsafe { lookup_vetted(asked.as_deref(), result) } {
        return HOST_NOT_FOUND;
    }
    let rest: InfoExRest = (
        provider, hints, result, timeout, overlapped, routine, handle,
    );
    let Some(host) = system_or_lacking!(
        "ws2_32.dll",
        "GetAddrInfoExA",
        unsafe extern "system" fn(
            *const c_char,
            *const c_char,
            u32,
            *const c_void,
            *const c_void,
            *mut *mut c_void,
            *const c_void,
            *mut c_void,
            *const c_void,
            *mut c_void,
        ) -> i32
    ) else {
        if !result.is_null() {
            unsafe { result.write_unaligned(std::ptr::null_mut()) };
        }
        fail(NOT_SUPPORTED);
        return NOT_SUPPORTED;
    };
    unsafe {
        host(
            name, service, space, rest.0, rest.1, rest.2, rest.3, rest.4, rest.5, rest.6,
        )
    }
}

/// `GetAddrInfoExW(...)`: as [`get_address_info_ex_narrow`].
///
/// # Safety
///
/// As Winsock's.
unsafe extern "system" fn get_address_info_ex_wide(
    name: *const u16,
    service: *const u16,
    space: u32,
    provider: *const c_void,
    hints: *const c_void,
    result: *mut *mut c_void,
    timeout: *const c_void,
    overlapped: *mut c_void,
    routine: *const c_void,
    handle: *mut c_void,
) -> i32 {
    let asked = unsafe { wide(name) };
    if !unsafe { lookup_vetted(asked.as_deref(), result) } {
        return HOST_NOT_FOUND;
    }
    let rest: InfoExRest = (
        provider, hints, result, timeout, overlapped, routine, handle,
    );
    let host = system!(
        "ws2_32.dll",
        "GetAddrInfoExW",
        unsafe extern "system" fn(
            *const u16,
            *const u16,
            u32,
            *const c_void,
            *const c_void,
            *mut *mut c_void,
            *const c_void,
            *mut c_void,
            *const c_void,
            *mut c_void,
        ) -> i32
    );
    unsafe {
        host(
            name, service, space, rest.0, rest.1, rest.2, rest.3, rest.4, rest.5, rest.6,
        )
    }
}

/// `gethostbyname(name)`.
///
/// # Safety
///
/// As Winsock's.
unsafe extern "system" fn host_by_name(name: *const c_char) -> *mut c_void {
    let asked = unsafe { narrow(name) };
    if !unsafe { lookup_vetted(asked.as_deref(), std::ptr::null_mut()) } {
        return std::ptr::null_mut();
    }
    let host = system!(
        "ws2_32.dll",
        "gethostbyname",
        unsafe extern "system" fn(*const c_char) -> *mut c_void
    );
    unsafe { host(name) }
}

/// `WSAAsyncGetHostByName(window, message, name, buffer, length)`.
///
/// # Safety
///
/// As Winsock's.
unsafe extern "system" fn async_host_by_name(
    window: *mut c_void,
    message: u32,
    name: *const c_char,
    buffer: *mut c_char,
    length: i32,
) -> *mut c_void {
    let asked = unsafe { narrow(name) };
    if !unsafe { lookup_vetted(asked.as_deref(), std::ptr::null_mut()) } {
        return std::ptr::null_mut();
    }
    let host = system!(
        "ws2_32.dll",
        "WSAAsyncGetHostByName",
        unsafe extern "system" fn(*mut c_void, u32, *const c_char, *mut c_char, i32) -> *mut c_void
    );
    unsafe { host(window, message, name, buffer, length) }
}

/// `WSALookupServiceBeginA` and `...W`: name-space queries are always
/// refused, local name spaces too.
extern "system" fn lookup_service(
    _restrictions: *const c_void,
    _flags: u32,
    _lookup: *mut c_void,
) -> i32 {
    refused("name space query", "any");
    fail(SERVICE_NOT_FOUND);
    SOCKET_ERROR
}

/// Whether a raw address of `length` bytes at `address` is loopback: IPv4
/// of 4 bytes or more, IPv6 of 16 or more.
///
/// # Safety
///
/// `address` must be null or hold `length` bytes.
unsafe fn raw_loopback(address: *const u8, length: i32) -> bool {
    let Some(bytes) = (unsafe { bytes_of(address, length) }) else {
        return false;
    };
    let found = match bytes.len() {
        16.. => v6(bytes).map(IpAddr::V6),
        4.. => v4(bytes).map(IpAddr::V4),
        _ => None,
    };
    match found {
        Some(address) if loopback(address) => true,
        Some(address) => {
            refused("reverse lookup", &address.to_string());
            false
        }
        None => false,
    }
}

/// `gethostbyaddr(address, length, family)`.
///
/// # Safety
///
/// As Winsock's.
unsafe extern "system" fn host_by_address(
    address: *const u8,
    length: i32,
    family: i32,
) -> *mut c_void {
    if !unsafe { raw_loopback(address, length) } {
        fail(HOST_NOT_FOUND);
        return std::ptr::null_mut();
    }
    let host = system!(
        "ws2_32.dll",
        "gethostbyaddr",
        unsafe extern "system" fn(*const u8, i32, i32) -> *mut c_void
    );
    unsafe { host(address, length, family) }
}

/// `WSAAsyncGetHostByAddr(window, message, address, length, family,
/// buffer, buffer length)`.
///
/// # Safety
///
/// As Winsock's.
unsafe extern "system" fn async_host_by_address(
    window: *mut c_void,
    message: u32,
    address: *const u8,
    length: i32,
    family: i32,
    buffer: *mut c_char,
    buffer_length: i32,
) -> *mut c_void {
    if !unsafe { raw_loopback(address, length) } {
        fail(HOST_NOT_FOUND);
        return std::ptr::null_mut();
    }
    let host = system!(
        "ws2_32.dll",
        "WSAAsyncGetHostByAddr",
        unsafe extern "system" fn(
            *mut c_void,
            u32,
            *const u8,
            i32,
            i32,
            *mut c_char,
            i32,
        ) -> *mut c_void
    );
    unsafe {
        host(
            window,
            message,
            address,
            length,
            family,
            buffer,
            buffer_length,
        )
    }
}

/// The flags a reverse lookup of the socket address of `length` bytes at
/// `address` runs with: a name wanted for an address that is not loopback
/// comes out numeric, as without a network; `None` when a name is
/// required, which fails.
///
/// # Safety
///
/// `address` must be null or hold `length` bytes.
unsafe fn name_flags(address: *const u8, length: i32, wants_name: bool, flags: i32) -> Option<i32> {
    let found = unsafe { bytes_of(address, length) }.and_then(socket_address);
    if !wants_name || flags & NUMERIC_HOST != 0 || found.is_none_or(loopback) {
        return Some(flags);
    }
    if flags & NAME_REQUIRED != 0 {
        refused(
            "reverse lookup",
            &found.map_or_else(String::new, |address| address.to_string()),
        );
        return None;
    }
    Some(flags | NUMERIC_HOST)
}

/// `getnameinfo(address, length, node, node size, service, service size,
/// flags)`.
///
/// # Safety
///
/// As Winsock's.
unsafe extern "system" fn get_name_info(
    address: *const u8,
    length: i32,
    node: *mut c_char,
    node_size: u32,
    service: *mut c_char,
    service_size: u32,
    flags: i32,
) -> i32 {
    let wants_name = !node.is_null() && node_size > 0;
    let Some(flags) = (unsafe { name_flags(address, length, wants_name, flags) }) else {
        fail(HOST_NOT_FOUND);
        return HOST_NOT_FOUND;
    };
    let host = system!(
        "ws2_32.dll",
        "getnameinfo",
        unsafe extern "system" fn(*const u8, i32, *mut c_char, u32, *mut c_char, u32, i32) -> i32
    );
    unsafe {
        host(
            address,
            length,
            node,
            node_size,
            service,
            service_size,
            flags,
        )
    }
}

/// `GetNameInfoW(...)`: as [`get_name_info`].
///
/// # Safety
///
/// As Winsock's.
unsafe extern "system" fn get_name_info_wide(
    address: *const u8,
    length: i32,
    node: *mut u16,
    node_size: u32,
    service: *mut u16,
    service_size: u32,
    flags: i32,
) -> i32 {
    let wants_name = !node.is_null() && node_size > 0;
    let Some(flags) = (unsafe { name_flags(address, length, wants_name, flags) }) else {
        fail(HOST_NOT_FOUND);
        return HOST_NOT_FOUND;
    };
    let host = system!(
        "ws2_32.dll",
        "GetNameInfoW",
        unsafe extern "system" fn(*const u8, i32, *mut u16, u32, *mut u16, u32, i32) -> i32
    );
    unsafe {
        host(
            address,
            length,
            node,
            node_size,
            service,
            service_size,
            flags,
        )
    }
}

/// Winsock's vetted exports by name, and by the fixed Winsock 1.1
/// ordinals titles import them by.
pub(super) fn exports() -> Vec<(&'static str, usize)> {
    let named = [
        ("connect", connect as *const ()),
        ("WSAConnect", wsa_connect as *const ()),
        ("WSAJoinLeaf", join_leaf as *const ()),
        ("WSAConnectByNameA", connect_by_name_narrow as *const ()),
        ("WSAConnectByNameW", connect_by_name_wide as *const ()),
        ("WSAConnectByList", connect_by_list as *const ()),
        ("WSAIoctl", wsa_ioctl as *const ()),
        ("sendto", send_to as *const ()),
        ("WSASendTo", wsa_send_to as *const ()),
        ("WSASendMsg", send_message as *const ()),
        ("bind", bind as *const ()),
        ("getaddrinfo", get_address_info as *const ()),
        ("GetAddrInfoW", get_address_info_wide as *const ()),
        ("GetAddrInfoExA", get_address_info_ex_narrow as *const ()),
        ("GetAddrInfoExW", get_address_info_ex_wide as *const ()),
        ("gethostbyname", host_by_name as *const ()),
        ("WSAAsyncGetHostByName", async_host_by_name as *const ()),
        ("WSALookupServiceBeginA", lookup_service as *const ()),
        ("WSALookupServiceBeginW", lookup_service as *const ()),
        ("gethostbyaddr", host_by_address as *const ()),
        ("WSAAsyncGetHostByAddr", async_host_by_address as *const ()),
        ("getnameinfo", get_name_info as *const ()),
        ("GetNameInfoW", get_name_info_wide as *const ()),
    ];
    let ordinals = [
        ("#2", bind as *const ()),
        ("#4", connect as *const ()),
        ("#20", send_to as *const ()),
        ("#51", host_by_address as *const ()),
        ("#52", host_by_name as *const ()),
        ("#102", async_host_by_address as *const ()),
        ("#103", async_host_by_name as *const ()),
    ];
    named
        .into_iter()
        .chain(ordinals)
        .map(|(name, function)| (name, function as usize))
        .collect()
}

/// The ordinals Winsock 1.1 fixed, with the names they stand for.
#[cfg(test)]
pub(super) const ORDINALS: [(u16, &str); 7] = [
    (2, "bind"),
    (4, "connect"),
    (20, "sendto"),
    (51, "gethostbyaddr"),
    (52, "gethostbyname"),
    (102, "WSAAsyncGetHostByAddr"),
    (103, "WSAAsyncGetHostByName"),
];
