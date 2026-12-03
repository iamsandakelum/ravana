use std::ffi::{CStr, c_char};

use super::{
    INVALID_STRING_UUID, OK, create, from_string_narrow, from_string_wide, string_free,
    to_string_narrow, to_string_wide,
};
use crate::imports::{PassThrough, Provenance, classify};

/// `text` as UTF-16 with a NUL.
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// The UUID `text` spells, through `UuidFromStringA`, or its result.
fn parsed(text: &CStr) -> Result<[u8; 16], i32> {
    let mut bytes = [0_u8; 16];
    match unsafe { from_string_narrow(text.as_ptr(), bytes.as_mut_ptr()) } {
        OK => Ok(bytes),
        code => Err(code),
    }
}

/// The text of `bytes`, through `UuidToStringA` and `RpcStringFreeA`,
/// which nulls the pointer.
fn narrow_text(bytes: &[u8; 16]) -> String {
    let mut text: *mut u8 = std::ptr::null_mut();
    assert_eq!(
        unsafe { to_string_narrow(bytes.as_ptr(), &raw mut text) },
        OK
    );
    let shown = unsafe { CStr::from_ptr(text.cast::<c_char>()) }
        .to_string_lossy()
        .into_owned();
    assert_eq!(unsafe { string_free(&raw mut text) }, OK);
    assert!(text.is_null());
    shown
}

/// The text of `bytes`, through `UuidToStringW` and `RpcStringFreeW`.
fn wide_text(bytes: &[u8; 16]) -> String {
    let mut text: *mut u16 = std::ptr::null_mut();
    assert_eq!(unsafe { to_string_wide(bytes.as_ptr(), &raw mut text) }, OK);
    let units = unsafe { crate::ffi::wide_units(text) }.unwrap();
    assert_eq!(unsafe { string_free((&raw mut text).cast()) }, OK);
    assert!(text.is_null());
    String::from_utf16(&units).unwrap()
}

/// Case 8.8.3: UUIDs to text and back, in either case and in braces;
/// short, trailing-dash and stray-letter texts refused; the fields of a
/// UUID in their order; strings freed once with the pointer nulled; null
/// pointers fine.
#[test]
fn uuid_text() {
    let text = "1234abcd-00ef-4a5b-8012-3456789abcde";
    let bytes = parsed(c"1234abcd-00ef-4a5b-8012-3456789abcde").unwrap();
    assert_eq!(bytes[..4], [0xcd, 0xab, 0x34, 0x12]);
    assert_eq!(narrow_text(&bytes), text);
    assert_eq!(wide_text(&bytes), text);
    assert_eq!(parsed(c"{1234ABCD-00EF-4A5B-8012-3456789ABCDE}"), Ok(bytes));
    let mut out = [0_u8; 16];
    let upper = wide("{1234ABCD-00EF-4A5B-8012-3456789ABCDE}");
    assert_eq!(
        unsafe { from_string_wide(upper.as_ptr(), out.as_mut_ptr()) },
        OK
    );
    assert_eq!(out, bytes);
    for refused in [
        c"1234",
        c"1234abcd-00ef-4a5b-8012-3456789abcde-",
        c"1234abcd-00ef-4a5b-8012-3456789abcdeZ",
        c"nope",
    ] {
        assert_eq!(parsed(refused), Err(INVALID_STRING_UUID), "{refused:?}");
    }
    let mut fields = [0_u8; 16];
    fields[..4].copy_from_slice(&1_u32.to_le_bytes());
    fields[4..6].copy_from_slice(&2_u16.to_le_bytes());
    fields[6..8].copy_from_slice(&3_u16.to_le_bytes());
    fields[8..].copy_from_slice(&[4, 5, 6, 7, 8, 9, 10, 11]);
    assert_eq!(narrow_text(&fields), "00000001-0002-0003-0405-060708090a0b");
    assert_eq!(wide_text(&fields), "00000001-0002-0003-0405-060708090a0b");
    assert_eq!(unsafe { string_free(std::ptr::null_mut()) }, OK);
    let mut nothing: *mut u8 = std::ptr::null_mut();
    assert_eq!(unsafe { string_free(&raw mut nothing) }, OK);
    let mut text_out: *mut u8 = std::ptr::null_mut();
    assert_eq!(
        unsafe { to_string_narrow(std::ptr::null(), &raw mut text_out) },
        INVALID_STRING_UUID
    );
    assert_eq!(unsafe { create(std::ptr::null_mut()) }, INVALID_STRING_UUID);
}

/// Case 8.8.3: 64 new UUIDs are version 4 with variant bits `10`, never
/// all zero, and differ.
#[test]
fn new_uuids_are_random() {
    let mut seen = std::collections::HashSet::new();
    for _ in 0..64 {
        let mut bytes = [0_u8; 16];
        assert_eq!(unsafe { create(bytes.as_mut_ptr()) }, OK);
        assert_eq!(bytes[7] >> 4, 4);
        assert_eq!(bytes[8] >> 6, 0b10);
        assert_ne!(bytes, [0; 16]);
        assert!(seen.insert(bytes));
    }
}

/// Spec 13 case 8.1.5: the GUID calls are Ravana's; the rest of the RPC
/// runtime is missing, as `rpcrt4.dll` is not passed through.
#[test]
fn only_the_guid_calls_are_offered() {
    for name in [
        "UuidCreate",
        "UuidCreateSequential",
        "UuidFromStringA",
        "UuidFromStringW",
        "UuidToStringA",
        "UuidToStringW",
        "RpcStringFreeA",
        "RpcStringFreeW",
    ] {
        assert_eq!(
            classify("rpcrt4.dll", name, PassThrough::Default),
            Provenance::Ravana,
            "{name}"
        );
    }
    assert_eq!(
        classify("rpcrt4.dll", "RpcServerRegisterIf", PassThrough::Default),
        Provenance::Missing
    );
}
