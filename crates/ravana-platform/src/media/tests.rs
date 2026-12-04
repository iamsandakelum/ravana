use std::ffi::c_void;

use super::{NO_HANDLER, RESOLVER, Verdict, create_source_resolver, percent_decoded, vet};
use crate::com::{E_NOINTERFACE, E_POINTER, Guid, IUNKNOWN, S_OK};
use crate::files::drives::{self, Access};
use crate::testing::serial;

/// A refusal of `scheme` and `host`.
fn refusal(scheme: &str, host: &str) -> Verdict {
    Verdict::Refused(scheme.to_owned(), host.to_owned())
}

/// `text` as UTF-16 with a NUL.
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Case 8.8.4, decoding: `%` and two hex digits decode, nothing else.
#[test]
fn percent_signs() {
    assert_eq!(percent_decoded("a%20b"), "a b");
    for kept in ["%+1", "%2", "a%2Gb"] {
        assert_eq!(percent_decoded(kept), kept);
    }
    assert_eq!(percent_decoded("%%20"), "% ");
}

/// Case 8.8.4, refusals: other schemes, shares however they are spelled,
/// and `file` addresses on another host.
#[test]
fn only_local_files() {
    assert_eq!(
        vet("https://cdn.example.com/a.mp4"),
        refusal("https", "cdn.example.com")
    );
    assert_eq!(
        vet("RTSP://10.0.0.1:554/x"),
        refusal("rtsp", "10.0.0.1:554")
    );
    assert_eq!(vet("mms://h/x"), refusal("mms", "h"));
    assert_eq!(vet(r"\\server\share\a.mp4"), refusal("unc", "server"));
    assert_eq!(vet("file://server/share/a.mp4"), refusal("file", "server"));
    for spelled in [
        r"/\server\share\a.mp4",
        r"\/server/share/a.mp4",
        r"\??\UNC\server\share\a.mp4",
        "file:////server/share/a.mp4",
        "file://///server/share/a.mp4",
        r"file:\\server\share\a.mp4",
        "file:/%5Cserver/share/a.mp4",
        "file:///%5C%5Cserver/share/a.mp4",
    ] {
        assert!(
            matches!(vet(spelled), Verdict::Refused(_, ref host) if host == "server"),
            "{spelled}"
        );
    }
}

/// Case 8.8.4, local files: a file on a console drive reaches its host
/// file; drive paths in `file` addresses become Windows paths; relative
/// paths, other prefixed paths and a share on `localhost` go to Windows'
/// resolver as given.
#[test]
fn local_files() {
    let _serial = serial();
    let folder = tempfile::tempdir().unwrap();
    drives::mount_at('X', folder.path(), Access::ReadOnly);
    let host = |tail: &str| {
        let expected: Vec<u16> =
            drives::translate(&wide(tail)[..tail.encode_utf16().count()]).unwrap();
        Verdict::Path(expected)
    };
    assert_eq!(vet(r"X:\movies\intro.mp4"), host(r"X:\movies\intro.mp4"));
    assert_eq!(
        vet("file:///X:/movies/intro%20a.mp4"),
        host(r"X:\movies\intro a.mp4")
    );
    let windows = Verdict::Path(wide(r"C:\Windows\a.wav"));
    assert_eq!(vet("file:///C:/Windows/a.wav"), windows);
    assert_eq!(vet("file:////C:/Windows/a.wav"), windows);
    for given in [
        "clip.mp4",
        r"\movies\a.mp4",
        "file:///movies/a.mp4",
        r"\??\C:\Windows\a.wav",
        "file://localhost//server/share/a.mp4",
    ] {
        assert_eq!(vet(given), Verdict::AsGiven, "{given}");
    }
    drives::unmount_all();
}

/// Case 8.8.4, the proxy: the resolver's own id and `IUnknown` give the
/// proxy, any other id nothing; a refused address fails before Windows'
/// resolver sees it, the object pointer cleared; the last release frees
/// the proxy and Windows' resolver.
#[test]
fn the_proxy() {
    type Query = unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> i32;
    type Count = unsafe extern "system" fn(*mut c_void) -> u32;
    type Create = unsafe extern "system" fn(
        *mut c_void,
        *const u16,
        u32,
        *mut c_void,
        *mut u32,
        *mut *mut c_void,
    ) -> i32;
    assert_eq!(
        RESOLVER,
        Guid::new(
            0xfbe5_a32d,
            0xa497,
            0x4b61,
            [0xbb, 0x85, 0x97, 0xb1, 0xa8, 0x48, 0xa6, 0xe3]
        )
    );
    assert_eq!(
        unsafe { create_source_resolver(std::ptr::null_mut()) },
        E_POINTER
    );
    let mut proxy = std::ptr::null_mut();
    assert_eq!(unsafe { create_source_resolver(&raw mut proxy) }, S_OK);
    let query: Query = unsafe { super::method(proxy, 0) };
    let add_ref: Count = unsafe { super::method(proxy, 1) };
    let release: Count = unsafe { super::method(proxy, 2) };
    let create: Create = unsafe { super::method(proxy, 3) };
    for id in [IUNKNOWN, RESOLVER] {
        let mut same = std::ptr::null_mut();
        assert_eq!(unsafe { query(proxy, &raw const id, &raw mut same) }, S_OK);
        assert_eq!(same, proxy);
        assert_eq!(unsafe { release(proxy) }, 1);
    }
    let other = Guid::new(1, 2, 3, [4; 8]);
    let mut nothing = proxy;
    assert_eq!(
        unsafe { query(proxy, &raw const other, &raw mut nothing) },
        E_NOINTERFACE
    );
    assert!(nothing.is_null());
    assert_eq!(
        unsafe { query(proxy, std::ptr::null(), &raw mut nothing) },
        E_POINTER
    );
    let url = wide("https://cdn.example.com/a.mp4");
    let mut kind = 0_u32;
    let mut object = proxy;
    let refused = unsafe {
        create(
            proxy,
            url.as_ptr(),
            1,
            std::ptr::null_mut(),
            &raw mut kind,
            &raw mut object,
        )
    };
    assert_eq!(refused, NO_HANDLER);
    assert!(object.is_null());
    assert_eq!(
        unsafe {
            create(
                proxy,
                std::ptr::null(),
                1,
                std::ptr::null_mut(),
                &raw mut kind,
                &raw mut object,
            )
        },
        E_POINTER
    );
    assert_eq!(unsafe { add_ref(proxy) }, 2);
    assert_eq!(unsafe { release(proxy) }, 1);
    assert_eq!(unsafe { release(proxy) }, 0);
}
