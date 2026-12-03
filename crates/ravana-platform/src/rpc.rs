//! The GUID calls titles load the RPC runtime for: new random UUIDs, and
//! UUIDs to and from text. Nothing else of the RPC runtime is offered:
//! its own Winsock imports would be a way out the network guard never
//! sees.

use std::alloc::Layout;
use std::ffi::c_char;
use std::fmt::Write as _;

use windows::Win32::Security::Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom};

/// `RPC_S_OK`.
const OK: i32 = 0;

/// `RPC_S_OUT_OF_MEMORY`.
const OUT_OF_MEMORY: i32 = 14;

/// `RPC_S_INVALID_STRING_UUID`.
const INVALID_STRING_UUID: i32 = 1705;

/// The size of the word before each string handed out, holding the
/// allocation's size.
const HEADER: usize = size_of::<usize>();

/// 16 random bytes made a version 4 UUID, as Windows lays it out.
fn random_uuid() -> Option<[u8; 16]> {
    let mut bytes = [0_u8; 16];
    let made = unsafe { BCryptGenRandom(None, &mut bytes, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
    if made.is_err() {
        return None;
    }
    bytes[7] = (bytes[7] & 0x0F) | 0x40;
    bytes[8] = (bytes[8] & 0x3F) | 0x80;
    Some(bytes)
}

/// `UuidCreate(out)` and `UuidCreateSequential(out)`: a sequential UUID
/// carries a network address and a clock on Windows, which a title must
/// not learn about this machine, so both are random.
///
/// # Safety
///
/// `out` must be null or room for a UUID.
unsafe extern "system" fn create(out: *mut u8) -> i32 {
    if out.is_null() {
        return INVALID_STRING_UUID;
    }
    let Some(bytes) = random_uuid() else {
        return OUT_OF_MEMORY;
    };
    unsafe { out.copy_from_nonoverlapping(bytes.as_ptr(), 16) };
    OK
}

/// The UUID `text` spells: 32 hex digits in either case, dashes skipped
/// anywhere, one `{` allowed before them and only `}` after them, where
/// reading stops; fields big-endian as written.
fn parse(text: &str) -> Option<[u8; 16]> {
    let mut characters = text.chars().peekable();
    if characters.peek() == Some(&'{') {
        characters.next();
    }
    let mut digits = Vec::with_capacity(32);
    while digits.len() < 32 {
        match characters.next()? {
            '-' => {}
            character => digits.push(u8::try_from(character.to_digit(16)?).ok()?),
        }
    }
    match characters.next() {
        None | Some('}') => {}
        Some(_) => return None,
    }
    let mut written = [0_u8; 16];
    for (byte, pair) in written.iter_mut().zip(digits.as_chunks::<2>().0) {
        *byte = (pair[0] << 4) | pair[1];
    }
    let mut bytes = written;
    bytes[..4].reverse();
    bytes[4..6].reverse();
    bytes[6..8].reverse();
    Some(bytes)
}

/// The text of the UUID `bytes`: lower case, dashed.
fn format(bytes: &[u8; 16]) -> String {
    let data1 = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    let data2 = u16::from_le_bytes([bytes[4], bytes[5]]);
    let data3 = u16::from_le_bytes([bytes[6], bytes[7]]);
    let mut text = format!(
        "{data1:08x}-{data2:04x}-{data3:04x}-{:02x}{:02x}-",
        bytes[8], bytes[9]
    );
    for byte in &bytes[10..] {
        let _ = write!(text, "{byte:02x}");
    }
    text
}

/// Writes the UUID `text` parsed through `out`.
///
/// # Safety
///
/// `out` must be null or room for a UUID.
unsafe fn parsed_into(text: Option<&str>, out: *mut u8) -> i32 {
    let (Some(text), false) = (text, out.is_null()) else {
        return INVALID_STRING_UUID;
    };
    let Some(bytes) = parse(text) else {
        return INVALID_STRING_UUID;
    };
    unsafe { out.copy_from_nonoverlapping(bytes.as_ptr(), 16) };
    OK
}

/// `UuidFromStringA(text, out)`.
///
/// # Safety
///
/// `text` must be null or NUL-terminated; `out` null or room for a UUID.
unsafe extern "system" fn from_string_narrow(text: *const c_char, out: *mut u8) -> i32 {
    let text = unsafe { crate::ffi::narrow(text) };
    unsafe { parsed_into(text.as_deref(), out) }
}

/// `UuidFromStringW(text, out)`.
///
/// # Safety
///
/// `text` must be null or NUL-terminated; `out` null or room for a UUID.
unsafe extern "system" fn from_string_wide(text: *const u16, out: *mut u8) -> i32 {
    let text = unsafe { crate::ffi::wide(text) };
    unsafe { parsed_into(text.as_deref(), out) }
}

/// The layout of an allocation of `size` bytes handed out as a string.
fn layout(size: usize) -> Option<Layout> {
    Layout::from_size_align(size, HEADER).ok()
}

/// `units` in a new allocation whose first word holds its size, so either
/// free releases it whole: the address of the units, or null.
fn hand_out<T: Copy>(units: &[T]) -> *mut T {
    let size = HEADER + size_of_val(units);
    let Some(layout) = layout(size) else {
        return std::ptr::null_mut();
    };
    let base = unsafe { std::alloc::alloc(layout) };
    if base.is_null() {
        return std::ptr::null_mut();
    }
    unsafe { base.cast::<[u8; HEADER]>().write(size.to_ne_bytes()) };
    let text = base.wrapping_add(HEADER).cast::<T>();
    unsafe { text.copy_from_nonoverlapping(units.as_ptr(), units.len()) };
    text
}

/// Writes the text of the UUID at `uuid` through `out`, as units of `T`
/// made by `units`.
///
/// # Safety
///
/// `uuid` must be null or a UUID; `out` null or room for a pointer.
unsafe fn to_string<T: Copy>(uuid: *const u8, out: *mut *mut T, units: fn(&str) -> Vec<T>) -> i32 {
    if uuid.is_null() || out.is_null() {
        return INVALID_STRING_UUID;
    }
    let mut bytes = [0_u8; 16];
    unsafe { uuid.copy_to_nonoverlapping(bytes.as_mut_ptr(), 16) };
    let text = hand_out(&units(&format(&bytes)));
    if text.is_null() {
        return OUT_OF_MEMORY;
    }
    unsafe { out.write_unaligned(text) };
    OK
}

/// `text` as bytes with a NUL.
fn narrow_units(text: &str) -> Vec<u8> {
    text.bytes().chain(std::iter::once(0)).collect()
}

/// `text` as UTF-16 with a NUL.
fn wide_units(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// `UuidToStringA(uuid, out)`.
///
/// # Safety
///
/// `uuid` must be null or a UUID; `out` null or room for a pointer.
unsafe extern "system" fn to_string_narrow(uuid: *const u8, out: *mut *mut u8) -> i32 {
    unsafe { to_string(uuid, out, narrow_units) }
}

/// `UuidToStringW(uuid, out)`.
///
/// # Safety
///
/// `uuid` must be null or a UUID; `out` null or room for a pointer.
unsafe extern "system" fn to_string_wide(uuid: *const u8, out: *mut *mut u16) -> i32 {
    unsafe { to_string(uuid, out, wide_units) }
}

/// `RpcStringFreeA(string)` and `RpcStringFreeW(string)`: the string
/// handed out freed whole, by the size in the word before it, and the
/// caller's pointer nulled.
///
/// # Safety
///
/// `string` must be null or point at null or a string handed out here.
unsafe extern "system" fn string_free(string: *mut *mut u8) -> i32 {
    if string.is_null() {
        return OK;
    }
    let text = unsafe { string.read_unaligned() };
    if text.is_null() {
        return OK;
    }
    let base = text.wrapping_sub(HEADER);
    let size = usize::from_ne_bytes(unsafe { base.cast::<[u8; HEADER]>().read() });
    if let Some(layout) = layout(size) {
        unsafe { std::alloc::dealloc(base, layout) };
    }
    unsafe { string.write_unaligned(std::ptr::null_mut()) };
    OK
}

/// The RPC runtime's exports.
pub fn exports() -> Vec<(&'static str, usize)> {
    [
        ("UuidCreate", create as *const ()),
        ("UuidCreateSequential", create as *const ()),
        ("UuidFromStringA", from_string_narrow as *const ()),
        ("UuidFromStringW", from_string_wide as *const ()),
        ("UuidToStringA", to_string_narrow as *const ()),
        ("UuidToStringW", to_string_wide as *const ()),
        ("RpcStringFreeA", string_free as *const ()),
        ("RpcStringFreeW", string_free as *const ()),
    ]
    .into_iter()
    .map(|(name, function)| (name, function as usize))
    .collect()
}

#[cfg(test)]
mod tests;
