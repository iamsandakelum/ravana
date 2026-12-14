use std::ffi::{CStr, c_char, c_void};
use std::io::Read as _;
use std::net::{IpAddr, SocketAddr, TcpListener, UdpSocket};
use std::sync::Once;

use super::exports;
use super::sockets::{MAY_LACK, ORDINALS};
use crate::host;

/// The guard's export `name`, as the title binds it.
fn ours<F: Copy>(name: &str) -> F {
    let address = exports()
        .into_iter()
        .find(|&(export, _)| export == name)
        .map(|(_, address)| address)
        .unwrap();
    assert_eq!(size_of::<F>(), size_of::<usize>());
    unsafe { std::mem::transmute_copy::<usize, F>(&address) }
}

/// Windows' own function `name` of `dll`.
fn theirs<F: Copy>(dll: &str, name: &str) -> F {
    let address = host::procedure(dll, name).unwrap();
    assert_eq!(size_of::<F>(), size_of::<usize>());
    unsafe { std::mem::transmute_copy::<usize, F>(&address) }
}

/// Starts Winsock for this process, once.
fn started() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let start: unsafe extern "system" fn(u16, *mut u8) -> i32 =
            theirs("ws2_32.dll", "WSAStartup");
        let mut data = [0_u8; 512];
        assert_eq!(unsafe { start(0x0202, data.as_mut_ptr()) }, 0);
    });
}

/// Winsock's last error on this thread.
fn last_error() -> i32 {
    let get: unsafe extern "system" fn() -> i32 = theirs("ws2_32.dll", "WSAGetLastError");
    unsafe { get() }
}

/// The socket address of `address`, as Winsock lays it out.
fn laid_out(address: SocketAddr) -> Vec<u8> {
    let mut bytes = Vec::new();
    match address.ip() {
        IpAddr::V4(v4) => {
            bytes.extend(2_u16.to_le_bytes());
            bytes.extend(address.port().to_be_bytes());
            bytes.extend(v4.octets());
            bytes.extend([0; 8]);
        }
        IpAddr::V6(v6) => {
            bytes.extend(23_u16.to_le_bytes());
            bytes.extend(address.port().to_be_bytes());
            bytes.extend([0; 4]);
            bytes.extend(v6.octets());
            bytes.extend([0; 4]);
        }
    }
    bytes
}

/// The length of `bytes`, as Winsock takes it.
fn length(bytes: &[u8]) -> i32 {
    i32::try_from(bytes.len()).unwrap()
}

/// A new IPv4 socket: a stream for `stream`, else datagrams.
fn socket(stream: bool) -> usize {
    let make: unsafe extern "system" fn(i32, i32, i32) -> usize = theirs("ws2_32.dll", "socket");
    let created = if stream {
        unsafe { make(2, 1, 6) }
    } else {
        unsafe { make(2, 2, 17) }
    };
    assert_ne!(created, usize::MAX);
    created
}

/// Closes `socket`.
fn close(socket: usize) {
    let close: unsafe extern "system" fn(usize) -> i32 = theirs("ws2_32.dll", "closesocket");
    assert_eq!(unsafe { close(socket) }, 0);
}

/// An address of the documentation network, never reached.
fn abroad() -> SocketAddr {
    "192.0.2.1:80".parse().unwrap()
}

/// A lookup call by narrow name.
type Lookup =
    unsafe extern "system" fn(*const c_char, *const c_char, *const c_void, *mut *mut c_void) -> i32;

/// A lookup call by wide name.
type LookupWide =
    unsafe extern "system" fn(*const u16, *const u16, *const c_void, *mut *mut c_void) -> i32;

/// An extended lookup call, narrow names as bytes or wide ones as units.
type LookupEx<T> = unsafe extern "system" fn(
    *const T,
    *const T,
    u32,
    *const c_void,
    *const c_void,
    *mut *mut c_void,
    *const c_void,
    *mut c_void,
    *const c_void,
    *mut c_void,
) -> i32;

/// A non-null result pointer, to see it cleared.
fn preset() -> *mut c_void {
    std::ptr::NonNull::<c_void>::dangling().as_ptr()
}

/// A connect call by a list of addresses.
type ConnectByList = unsafe extern "system" fn(
    usize,
    *const u8,
    *mut u32,
    *mut u8,
    *mut u32,
    *mut u8,
    *const c_void,
    *mut c_void,
) -> i32;

/// A call of a socket function the host lacks fails as not supported under
/// the compatibility layer, unless its switch is off, and ends the process
/// elsewhere; where the host lacks one, as the test lane's layer does, the
/// guard's call fails so: a connect by an empty list is false and a lookup
/// of this machine gives the error and clears its result, the last error
/// told either way. On Windows, which has both, neither is called.
#[test]
fn lacking_socket_functions_fail_as_not_supported() {
    assert!(crate::ffi::soft(true, true));
    assert!(!crate::ffi::soft(true, false));
    assert!(!crate::ffi::soft(false, true));
    started();
    let last: unsafe extern "system" fn() -> i32 = theirs("ws2_32.dll", "WSAGetLastError");
    let (none, null): (*const c_void, *mut c_void) = (std::ptr::null(), std::ptr::null_mut());
    if host::procedure("ws2_32.dll", "WSAConnectByList").is_none() {
        let connect: ConnectByList = ours("WSAConnectByList");
        let empty = [0_u8; 8];
        let (local, remote) = (std::ptr::null_mut(), std::ptr::null_mut());
        let made = unsafe {
            connect(
                usize::MAX,
                empty.as_ptr(),
                local,
                remote,
                local,
                remote,
                none,
                null,
            )
        };
        assert_eq!((made, unsafe { last() }), (0, 10_045));
    }
    if host::procedure("ws2_32.dll", "GetAddrInfoExA").is_none() {
        let lookup: LookupEx<c_char> = ours("GetAddrInfoExA");
        let mut slot = preset();
        let found = unsafe {
            lookup(
                c"localhost".as_ptr(),
                none.cast(),
                0,
                none,
                none,
                &raw mut slot,
                none,
                null,
                none,
                null,
            )
        };
        assert_eq!((found, unsafe { last() }), (10_045, 10_045));
        assert!(slot.is_null());
    }
}

/// Case 8.8.1: lookups of a name fail with host not found, clear a result
/// pointer given and accept none.
#[test]
fn blocked_lookups() {
    started();
    let none: *const c_void = std::ptr::null();
    let narrow_name = c"blocked.invalid".as_ptr();
    let wide_name: Vec<u16> = "blocked.invalid\0".encode_utf16().collect();
    let lookup: Lookup = ours("getaddrinfo");
    let lookup_wide: LookupWide = ours("GetAddrInfoW");
    let lookup_ex: LookupEx<c_char> = ours("GetAddrInfoExA");
    let lookup_ex_wide: LookupEx<u16> = ours("GetAddrInfoExW");
    for result in [preset(), std::ptr::null_mut()] {
        let mut slot = result;
        let out = if result.is_null() {
            std::ptr::null_mut()
        } else {
            &raw mut slot
        };
        assert_eq!(
            unsafe { lookup(narrow_name, none.cast(), none, out) },
            11_001
        );
        assert_eq!(
            unsafe { lookup_wide(wide_name.as_ptr(), none.cast(), none, out) },
            11_001
        );
        let null = std::ptr::null_mut();
        let ex = unsafe {
            lookup_ex(
                narrow_name,
                none.cast(),
                0,
                none,
                none,
                out,
                none,
                null,
                none,
                null,
            )
        };
        assert_eq!(ex, 11_001);
        let ex_wide = unsafe {
            lookup_ex_wide(
                wide_name.as_ptr(),
                none.cast(),
                0,
                none,
                none,
                out,
                none,
                null,
                none,
                null,
            )
        };
        assert_eq!(ex_wide, 11_001);
        assert!(slot.is_null());
    }
    let mut found = std::ptr::null_mut();
    assert_eq!(
        unsafe { lookup(c"127.0.0.1".as_ptr(), none.cast(), none, &raw mut found) },
        0
    );
    assert!(!found.is_null());
    let free: unsafe extern "system" fn(*mut c_void) = theirs("ws2_32.dll", "freeaddrinfo");
    unsafe { free(found) };
}

/// A connect call.
type Connect = unsafe extern "system" fn(usize, *const u8, i32) -> i32;

/// A send call with a destination.
type SendTo = unsafe extern "system" fn(usize, *const c_char, i32, i32, *const u8, i32) -> i32;

/// Case 8.8.2, connections and sends: loopback is reached, abroad is not;
/// a connected stream socket sends to its peer whatever it is given; the
/// `ConnectEx` `WSAIoctl` hands out is Ravana's; a listener on every
/// network is narrowed to loopback.
#[test]
fn loopback_only() {
    started();
    let connect: Connect = ours("connect");
    let send_to: SendTo = ours("sendto");
    let far = laid_out(abroad());
    let stream = socket(true);
    assert_eq!(unsafe { connect(stream, far.as_ptr(), length(&far)) }, -1);
    assert_eq!(last_error(), 10_051);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let near = laid_out(listener.local_addr().unwrap());
    assert_eq!(unsafe { connect(stream, near.as_ptr(), length(&near)) }, 0);
    let (mut peer, _) = listener.accept().unwrap();
    let sent = unsafe { send_to(stream, c"x".as_ptr(), 1, 0, far.as_ptr(), length(&far)) };
    assert_eq!(sent, 1);
    let mut byte = [0_u8; 1];
    peer.read_exact(&mut byte).unwrap();
    assert_eq!(&byte, b"x");
    close(stream);
    let datagrams = socket(false);
    let receiver = UdpSocket::bind("127.0.0.1:0").unwrap();
    let home = laid_out(receiver.local_addr().unwrap());
    let refused = unsafe { send_to(datagrams, c"y".as_ptr(), 1, 0, far.as_ptr(), length(&far)) };
    assert_eq!(refused, -1);
    assert_eq!(last_error(), 10_051);
    let arrived = unsafe { send_to(datagrams, c"y".as_ptr(), 1, 0, home.as_ptr(), length(&home)) };
    assert_eq!(arrived, 1);
    let mut inbox = [0_u8; 4];
    assert_eq!(receiver.recv(&mut inbox).unwrap(), 1);
    close(datagrams);
    connect_ex_is_vetted(&far);
    binds_are_narrowed();
}

/// The `ConnectEx` handed out by `WSAIoctl` refuses an address abroad.
fn connect_ex_is_vetted(far: &[u8]) {
    type Ioctl = unsafe extern "system" fn(
        usize,
        u32,
        *const u8,
        u32,
        *mut usize,
        u32,
        *mut u32,
        *mut c_void,
        *const c_void,
    ) -> i32;
    type ConnectEx = unsafe extern "system" fn(
        usize,
        *const u8,
        i32,
        *const c_void,
        u32,
        *mut u32,
        *mut c_void,
    ) -> i32;
    let ioctl: Ioctl = ours("WSAIoctl");
    let id: [u8; 16] = [
        0xb9, 0x07, 0xa2, 0x25, 0xf3, 0xdd, 0x60, 0x46, 0x8e, 0xe9, 0x76, 0xe5, 0x8c, 0x74, 0x06,
        0x3e,
    ];
    let stream = socket(true);
    let mut function = 0_usize;
    let mut returned = 0_u32;
    let none = std::ptr::null();
    let asked = unsafe {
        ioctl(
            stream,
            0xC800_0006,
            id.as_ptr(),
            16,
            &raw mut function,
            8,
            &raw mut returned,
            std::ptr::null_mut(),
            none,
        )
    };
    assert_eq!(asked, 0);
    let connect_ex = unsafe { std::mem::transmute::<usize, ConnectEx>(function) };
    let mut sent = 0_u32;
    let result = unsafe {
        connect_ex(
            stream,
            far.as_ptr(),
            length(far),
            none,
            0,
            &raw mut sent,
            std::ptr::null_mut(),
        )
    };
    assert_eq!(result, 0);
    assert_eq!(last_error(), 10_051);
    let many = unsafe {
        ioctl(
            stream,
            0xC800_0024,
            id.as_ptr(),
            16,
            &raw mut function,
            8,
            &raw mut returned,
            std::ptr::null_mut(),
            none,
        )
    };
    assert_eq!(many, -1);
    assert_eq!(last_error(), 10_022);
    close(stream);
}

/// A bind to every network is narrowed to loopback; one abroad is
/// refused.
fn binds_are_narrowed() {
    type Name = unsafe extern "system" fn(usize, *mut u8, *mut i32) -> i32;
    let bind: Connect = ours("bind");
    let name: Name = theirs("ws2_32.dll", "getsockname");
    let stream = socket(true);
    let any = laid_out("0.0.0.0:0".parse().unwrap());
    assert_eq!(unsafe { bind(stream, any.as_ptr(), length(&any)) }, 0);
    let mut bound = [0_u8; 16];
    let mut size = 16_i32;
    assert_eq!(
        unsafe { name(stream, bound.as_mut_ptr(), &raw mut size) },
        0
    );
    assert_eq!(bound[4..8], [127, 0, 0, 1]);
    close(stream);
    let stream = socket(true);
    let far = laid_out(abroad());
    assert_eq!(unsafe { bind(stream, far.as_ptr(), length(&far)) }, -1);
    assert_eq!(last_error(), 10_049);
    close(stream);
}

/// Case 8.8.2, names: connecting by a name abroad, looking it up or up
/// in reverse fails; a reverse lookup of an address abroad is numeric;
/// name-space queries are refused.
#[test]
fn names_stay_home() {
    type ByName = unsafe extern "system" fn(
        usize,
        *const c_char,
        *const c_char,
        *mut u32,
        *mut u8,
        *mut u32,
        *mut u8,
        *const c_void,
        *mut c_void,
    ) -> i32;
    type NameInfo =
        unsafe extern "system" fn(*const u8, i32, *mut c_char, u32, *mut c_char, u32, i32) -> i32;
    type ByAddress = unsafe extern "system" fn(*const u8, i32, i32) -> *mut c_void;
    type Service = unsafe extern "system" fn(*const c_void, u32, *mut c_void) -> i32;
    started();
    let by_name: ByName = ours("WSAConnectByNameA");
    let stream = socket(true);
    let null = std::ptr::null_mut();
    let none = std::ptr::null();
    let connected = unsafe {
        by_name(
            stream,
            c"example.com".as_ptr(),
            c"80".as_ptr(),
            null,
            null.cast(),
            null,
            null.cast(),
            none,
            null.cast(),
        )
    };
    assert_eq!(connected, 0);
    assert_eq!(last_error(), 11_001);
    close(stream);
    let lookup: Lookup = ours("getaddrinfo");
    let mut found = preset();
    assert_eq!(
        unsafe { lookup(c"example.com".as_ptr(), none.cast(), none, &raw mut found) },
        11_001
    );
    let lookup_wide: LookupWide = ours("GetAddrInfoW");
    let wide_name: Vec<u16> = "example.com\0".encode_utf16().collect();
    assert_eq!(
        unsafe { lookup_wide(wide_name.as_ptr(), none.cast(), none, &raw mut found) },
        11_001
    );
    let name_info: NameInfo = ours("getnameinfo");
    let far = laid_out(abroad());
    let mut host_name = [0_i8; 64];
    let shown = unsafe {
        name_info(
            far.as_ptr(),
            length(&far),
            host_name.as_mut_ptr(),
            64,
            null.cast(),
            0,
            0,
        )
    };
    assert_eq!(shown, 0);
    let text = unsafe { CStr::from_ptr(host_name.as_ptr()) }
        .to_string_lossy()
        .into_owned();
    assert_eq!(text, "192.0.2.1");
    let required = unsafe {
        name_info(
            far.as_ptr(),
            length(&far),
            host_name.as_mut_ptr(),
            64,
            null.cast(),
            0,
            4,
        )
    };
    assert_eq!(required, 11_001);
    let by_address: ByAddress = ours("gethostbyaddr");
    assert!(unsafe { by_address([192, 0, 2, 1].as_ptr(), 4, 2) }.is_null());
    let service: Service = ours("WSALookupServiceBeginA");
    assert_eq!(unsafe { service(none, 0, null.cast()) }, -1);
    assert_eq!(last_error(), 10_108);
}

/// Case 8.8.2, WinHTTP: connecting to a name fails with cannot connect;
/// proxy discovery fails.
#[test]
fn http_stays_home() {
    type Open =
        unsafe extern "system" fn(*const u16, u32, *const u16, *const u16, u32) -> *mut c_void;
    type Connect = unsafe extern "system" fn(*mut c_void, *const u16, u16, u32) -> *mut c_void;
    type ProxyEx = unsafe extern "system" fn(*mut c_void, *const u16, *const c_void, usize) -> u32;
    type CloseHandle = unsafe extern "system" fn(*mut c_void) -> i32;
    let open: Open = ours("WinHttpOpen");
    let agent: Vec<u16> = "test\0".encode_utf16().collect();
    let session = unsafe { open(agent.as_ptr(), 0, std::ptr::null(), std::ptr::null(), 0) };
    assert!(!session.is_null());
    let connect: Connect = ours("WinHttpConnect");
    let server: Vec<u16> = "example.com\0".encode_utf16().collect();
    assert!(unsafe { connect(session, server.as_ptr(), 80, 0) }.is_null());
    assert_eq!(crate::ffi::last_error(), 12_029);
    let proxy: ProxyEx = ours("WinHttpGetProxyForUrlEx");
    let url: Vec<u16> = "http://example.com/\0".encode_utf16().collect();
    assert_eq!(
        unsafe { proxy(session, url.as_ptr(), std::ptr::null(), 0) },
        12_180
    );
    let close: CloseHandle = theirs("winhttp.dll", "WinHttpCloseHandle");
    assert_eq!(unsafe { close(session) }, 1);
}

/// Case 8.8.2, exports: each ordinal is Windows' function of that name
/// and Ravana's of it; every named export exists in Windows, but for one
/// only newer versions have.
#[test]
fn exports_match_windows() {
    for (ordinal, name) in ORDINALS {
        let by_ordinal = host::procedure_ordinal("ws2_32.dll", ordinal);
        assert_eq!(
            by_ordinal,
            host::procedure("ws2_32.dll", name),
            "#{ordinal}"
        );
        let ravana_ordinal = exports()
            .into_iter()
            .find(|(export, _)| *export == format!("#{ordinal}"));
        let ravana_name = exports().into_iter().find(|(export, _)| export == &name);
        assert_eq!(
            ravana_ordinal.map(|(_, address)| address),
            ravana_name.map(|(_, address)| address)
        );
    }
    for (name, _) in exports() {
        if name.starts_with('#')
            || name == "WinHttpGetProxySettingsEx"
            || (ravana_sys::layer::layered() && MAY_LACK.contains(&name))
        {
            continue;
        }
        let dll = if name.starts_with("WinHttp") {
            "winhttp.dll"
        } else {
            "ws2_32.dll"
        };
        assert!(host::procedure(dll, name).is_some(), "{dll}!{name}");
    }
}
