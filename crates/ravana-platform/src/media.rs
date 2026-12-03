//! Media Foundation's source resolver, guarded. Media Foundation is
//! Windows' own but for `MFCreateSourceResolver`: Windows' resolver would
//! fetch `http`, `rtsp` and other addresses over the network, past the
//! network guard. The title gets a proxy that opens local files only,
//! paths on the console's drives rewritten to their host folders, and
//! hands everything else to Windows' resolver.

use std::collections::HashSet;
use std::ffi::c_void;
use std::sync::{Mutex, PoisonError};

use crate::com::{
    E_NOINTERFACE, E_POINTER, Guid, IUNKNOWN, S_OK, Shared, Table, add_ref, put, release,
};
use crate::files::drives;

/// The resolver's interface id.
const RESOLVER: Guid = Guid::new(
    0xfbe5_a32d,
    0xa497,
    0x4b61,
    [0xbb, 0x85, 0x97, 0xb1, 0xa8, 0x48, 0xa6, 0xe3],
);

/// `MF_E_UNSUPPORTED_SCHEME`: no handler for the address.
const NO_HANDLER: i32 = 0xC00D_36C3_u32.cast_signed();

/// What the address rule makes of an address.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Verdict {
    /// Windows' resolver gets it as the title gave it.
    AsGiven,
    /// Windows' resolver gets this path instead, with a NUL.
    Path(Vec<u16>),
    /// Refused: its scheme and host, for the log.
    Refused(String, String),
}

/// Whether `character` separates path parts.
fn separator(character: char) -> bool {
    character == '/' || character == '\\'
}

/// Whether `text` starts with a drive letter and a colon.
fn drive_path(text: &str) -> bool {
    let mut characters = text.chars();
    characters
        .next()
        .is_some_and(|letter| letter.is_ascii_alphabetic())
        && characters.next() == Some(':')
}

/// The first part of the path `text`.
fn first_part(text: &str) -> String {
    text.split(separator).next().unwrap_or_default().to_owned()
}

/// The UNC path `text`, after its prefix, refused by its server.
fn share(text: &str) -> Verdict {
    let rest = text
        .get(..4)
        .filter(|head| head.eq_ignore_ascii_case("UNC\\"))
        .map_or(text, |_| &text[4..]);
    Verdict::Refused(String::from("unc"), first_part(rest))
}

/// The path `text` on a console drive translated to its host form; any
/// other path as it is, with a NUL.
fn translated(text: &str) -> Verdict {
    let units: Vec<u16> = text.encode_utf16().collect();
    Verdict::Path(
        drives::translate(&units)
            .unwrap_or_else(|| units.into_iter().chain(std::iter::once(0)).collect()),
    )
}

/// `text` with every `%` and two hex digits decoded, and nothing else.
fn percent_decoded(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let pair = bytes
            .get(at + 1..at + 3)
            .and_then(|pair| std::str::from_utf8(pair).ok());
        match (
            bytes[at],
            pair.and_then(|pair| u8::from_str_radix(pair, 16).ok()),
        ) {
            (b'%', Some(byte))
                if pair.is_some_and(|pair| pair.bytes().all(|digit| digit.is_ascii_hexdigit())) =>
            {
                out.push(byte);
                at += 3;
            }
            (byte, _) => {
                out.push(byte);
                at += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The scheme of `text` and what follows its colon, when it has one: two
/// or more letters, digits, `+`, `-` or `.` before the first `:`.
fn scheme(text: &str) -> Option<(String, &str)> {
    let (scheme, rest) = text.split_once(':')?;
    let valid = scheme.len() >= 2
        && scheme.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '+' | '-' | '.')
        });
    valid.then(|| (scheme.to_ascii_lowercase(), rest))
}

/// What a `file` address with `rest` after its colon comes to.
fn file(rest: &str) -> Verdict {
    let (authority, path) = match rest.strip_prefix("//") {
        Some(after) => {
            let end = after.find(separator).unwrap_or(after.len());
            (Some(&after[..end]), &after[end..])
        }
        None => (None, rest),
    };
    let local = authority.is_some_and(|host| host.eq_ignore_ascii_case("localhost"));
    if let Some(host) = authority
        && !host.is_empty()
        && !local
    {
        return Verdict::Refused(String::from("file"), host.to_owned());
    }
    let decoded = percent_decoded(path);
    let windows_path = decoded.trim_start_matches(separator).replace('/', "\\");
    if drive_path(&windows_path) {
        return translated(&windows_path);
    }
    let mut leading = decoded.chars();
    let is_share = leading.next().is_some_and(separator) && leading.next().is_some_and(separator);
    if !local && is_share {
        return Verdict::Refused(
            String::from("file"),
            first_part(decoded.trim_start_matches(separator)),
        );
    }
    Verdict::AsGiven
}

/// What the address `url` comes to: local files only, paths on the
/// console's drives translated.
fn vet(url: &str) -> Verdict {
    if let Some(rest) = url.strip_prefix(r"\\?\") {
        return if drive_path(rest) {
            translated(url)
        } else {
            share(rest)
        };
    }
    if let Some(rest) = url.strip_prefix(r"\??\") {
        return if drive_path(rest) {
            Verdict::AsGiven
        } else {
            share(rest)
        };
    }
    let mut leading = url.chars();
    if leading.next().is_some_and(separator) && leading.next().is_some_and(separator) {
        return Verdict::Refused(
            String::from("unc"),
            first_part(url.trim_start_matches(separator)),
        );
    }
    if drive_path(url) {
        return translated(url);
    }
    match scheme(url) {
        Some((scheme, rest)) if scheme == "file" => file(rest),
        Some((scheme, rest)) => {
            let host = rest.strip_prefix("//").map_or_else(String::new, first_part);
            Verdict::Refused(scheme, host)
        }
        None => Verdict::AsGiven,
    }
}

/// Logs a refusal of `scheme` and `host`, the first time only.
fn refused(scheme: &str, host: &str) {
    static SEEN: Mutex<Option<HashSet<(String, String)>>> = Mutex::new(None);
    let mut seen = SEEN.lock().unwrap_or_else(PoisonError::into_inner);
    if seen
        .get_or_insert_with(HashSet::new)
        .insert((scheme.to_owned(), host.to_owned()))
    {
        tracing::warn!(target: "net", scheme, host, "the title's media address was refused: local files only");
    }
}

/// The address the title's `url` is opened as, as UTF-16 with a NUL kept
/// alive by `kept`; `None` when it is refused.
///
/// # Safety
///
/// `url` must be a NUL-terminated UTF-16 string.
unsafe fn checked(url: *const u16, kept: &mut Vec<u16>) -> Option<*const u16> {
    let text = unsafe { crate::ffi::wide(url) }.unwrap_or_default();
    match vet(&text) {
        Verdict::AsGiven => Some(url),
        Verdict::Path(path) => {
            *kept = path;
            Some(kept.as_ptr())
        }
        Verdict::Refused(scheme, host) => {
            refused(&scheme, &host);
            None
        }
    }
}

/// The proxy's state: Windows' resolver, released with the proxy.
#[derive(Debug)]
struct Resolver {
    /// Windows' resolver.
    host: *mut c_void,
}

impl Drop for Resolver {
    fn drop(&mut self) {
        let release =
            unsafe { method::<unsafe extern "system" fn(*mut c_void) -> u32>(self.host, 2) };
        unsafe { release(self.host) };
    }
}

/// Method `slot` of the COM object `object`, as `F`.
///
/// # Safety
///
/// `object` must be a live COM object whose method `slot` is an `F`.
unsafe fn method<F: Copy>(object: *mut c_void, slot: usize) -> F {
    let table = unsafe { object.cast::<*const usize>().read() };
    let address = unsafe { table.wrapping_add(slot).read() };
    unsafe { std::mem::transmute_copy::<usize, F>(&address) }
}

/// Windows' resolver behind the proxy `this`.
///
/// # Safety
///
/// `this` must be a live proxy.
unsafe fn host(this: *mut c_void) -> *mut c_void {
    unsafe { Shared::<Resolver>::state(this) }.host
}

/// `QueryInterface`: `IUnknown` and the resolver's own id give the proxy,
/// never Windows' object.
///
/// # Safety
///
/// `this` must be a live proxy; `iid` null or an id; `out` null or room
/// for a pointer.
unsafe extern "system" fn query(this: *mut c_void, iid: *const Guid, out: *mut *mut c_void) -> i32 {
    if iid.is_null() || out.is_null() {
        return E_POINTER;
    }
    let asked = unsafe { Guid::read(iid) };
    if asked == Some(IUNKNOWN) || asked == Some(RESOLVER) {
        unsafe { add_ref::<Resolver>(this) };
        return unsafe { put(out, this) };
    }
    unsafe { out.write_unaligned(std::ptr::null_mut()) };
    E_NOINTERFACE
}

/// Slot 3, `CreateObjectFromURL(url, flags, properties, type out, object
/// out)`: local files only.
///
/// # Safety
///
/// As the resolver's.
unsafe extern "system" fn create_from_url(
    this: *mut c_void,
    url: *const u16,
    flags: u32,
    properties: *mut c_void,
    kind: *mut u32,
    object: *mut *mut c_void,
) -> i32 {
    if url.is_null() {
        return E_POINTER;
    }
    let mut kept = Vec::new();
    let Some(url) = (unsafe { checked(url, &mut kept) }) else {
        if !object.is_null() {
            unsafe { object.write_unaligned(std::ptr::null_mut()) };
        }
        return NO_HANDLER;
    };
    let host = unsafe { host(this) };
    let create = unsafe {
        method::<
            unsafe extern "system" fn(
                *mut c_void,
                *const u16,
                u32,
                *mut c_void,
                *mut u32,
                *mut *mut c_void,
            ) -> i32,
        >(host, 3)
    };
    unsafe { create(host, url, flags, properties, kind, object) }
}

/// Slot 5, `BeginCreateObjectFromURL(url, flags, properties, cookie out,
/// callback, state)`: local files only.
///
/// # Safety
///
/// As the resolver's.
unsafe extern "system" fn begin_from_url(
    this: *mut c_void,
    url: *const u16,
    flags: u32,
    properties: *mut c_void,
    cookie: *mut *mut c_void,
    callback: *mut c_void,
    state: *mut c_void,
) -> i32 {
    if url.is_null() {
        return E_POINTER;
    }
    let mut kept = Vec::new();
    let Some(url) = (unsafe { checked(url, &mut kept) }) else {
        return NO_HANDLER;
    };
    let host = unsafe { host(this) };
    let begin = unsafe {
        method::<
            unsafe extern "system" fn(
                *mut c_void,
                *const u16,
                u32,
                *mut c_void,
                *mut *mut c_void,
                *mut c_void,
                *mut c_void,
            ) -> i32,
        >(host, 5)
    };
    unsafe { begin(host, url, flags, properties, cookie, callback, state) }
}

/// Slot 4, `CreateObjectFromByteStream`: Windows' own.
///
/// # Safety
///
/// As the resolver's.
unsafe extern "system" fn create_from_stream(
    this: *mut c_void,
    stream: *mut c_void,
    url: *const u16,
    flags: u32,
    properties: *mut c_void,
    kind: *mut u32,
    object: *mut *mut c_void,
) -> i32 {
    let host = unsafe { host(this) };
    let create = unsafe {
        method::<
            unsafe extern "system" fn(
                *mut c_void,
                *mut c_void,
                *const u16,
                u32,
                *mut c_void,
                *mut u32,
                *mut *mut c_void,
            ) -> i32,
        >(host, 4)
    };
    unsafe { create(host, stream, url, flags, properties, kind, object) }
}

/// Slots 6 and 8, `EndCreateObjectFromURL` and
/// `EndCreateObjectFromByteStream`: Windows' own.
///
/// # Safety
///
/// As the resolver's.
unsafe fn end(
    this: *mut c_void,
    slot: usize,
    result: *mut c_void,
    kind: *mut u32,
    object: *mut *mut c_void,
) -> i32 {
    let host = unsafe { host(this) };
    let end = unsafe {
        method::<
            unsafe extern "system" fn(*mut c_void, *mut c_void, *mut u32, *mut *mut c_void) -> i32,
        >(host, slot)
    };
    unsafe { end(host, result, kind, object) }
}

/// Slot 6, `EndCreateObjectFromURL`: Windows' own.
///
/// # Safety
///
/// As the resolver's.
unsafe extern "system" fn end_from_url(
    this: *mut c_void,
    result: *mut c_void,
    kind: *mut u32,
    object: *mut *mut c_void,
) -> i32 {
    unsafe { end(this, 6, result, kind, object) }
}

/// Slot 8, `EndCreateObjectFromByteStream`: Windows' own.
///
/// # Safety
///
/// As the resolver's.
unsafe extern "system" fn end_from_stream(
    this: *mut c_void,
    result: *mut c_void,
    kind: *mut u32,
    object: *mut *mut c_void,
) -> i32 {
    unsafe { end(this, 8, result, kind, object) }
}

/// Slot 7, `BeginCreateObjectFromByteStream`: Windows' own.
///
/// # Safety
///
/// As the resolver's.
unsafe extern "system" fn begin_from_stream(
    this: *mut c_void,
    stream: *mut c_void,
    url: *const u16,
    flags: u32,
    properties: *mut c_void,
    cookie: *mut *mut c_void,
    callback: *mut c_void,
    state: *mut c_void,
) -> i32 {
    let host = unsafe { host(this) };
    let begin = unsafe {
        method::<
            unsafe extern "system" fn(
                *mut c_void,
                *mut c_void,
                *const u16,
                u32,
                *mut c_void,
                *mut *mut c_void,
                *mut c_void,
                *mut c_void,
            ) -> i32,
        >(host, 7)
    };
    unsafe {
        begin(
            host, stream, url, flags, properties, cookie, callback, state,
        )
    }
}

/// Slot 9, `CancelObjectCreation`: Windows' own.
///
/// # Safety
///
/// As the resolver's.
unsafe extern "system" fn cancel(this: *mut c_void, cookie: *mut c_void) -> i32 {
    let host = unsafe { host(this) };
    let cancel =
        unsafe { method::<unsafe extern "system" fn(*mut c_void, *mut c_void) -> i32>(host, 9) };
    unsafe { cancel(host, cookie) }
}

/// The proxy's methods.
static TABLE: Table<10> = Table([
    query as *const (),
    add_ref::<Resolver> as *const (),
    release::<Resolver> as *const (),
    create_from_url as *const (),
    create_from_stream as *const (),
    begin_from_url as *const (),
    end_from_url as *const (),
    begin_from_stream as *const (),
    end_from_stream as *const (),
    cancel as *const (),
]);

/// `MFCreateSourceResolver(out)`: Windows' resolver, behind the proxy.
///
/// # Safety
///
/// `out` must be null or room for a pointer.
unsafe extern "system" fn create_source_resolver(out: *mut *mut c_void) -> i32 {
    if out.is_null() {
        return E_POINTER;
    }
    let Some(creator) = crate::host::procedure("mfplat.dll", "MFCreateSourceResolver") else {
        return NO_HANDLER;
    };
    let creator = unsafe {
        std::mem::transmute::<usize, unsafe extern "system" fn(*mut *mut c_void) -> i32>(creator)
    };
    let mut host = std::ptr::null_mut();
    let made = unsafe { creator(&raw mut host) };
    if made < 0 || host.is_null() {
        return if made < 0 { made } else { NO_HANDLER };
    }
    let proxy = Shared::create(&TABLE, Resolver { host });
    unsafe { out.write_unaligned(proxy) };
    S_OK
}

/// Media Foundation's guarded export.
pub fn exports() -> Vec<(&'static str, usize)> {
    vec![(
        "MFCreateSourceResolver",
        create_source_resolver as *const () as usize,
    )]
}

#[cfg(test)]
mod tests;
