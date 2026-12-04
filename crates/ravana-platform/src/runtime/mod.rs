//! The game runtime's areas. The game's runtime stub asks `QueryApiImpl`
//! for an object per area, by a provider and an interface id, and calls
//! the area's methods through the object's first word, its method table.
//! Each area here is one static object, so counting references is a
//! no-op. Persistent local storage is the first area; the others, and the
//! runtime's exports, follow.

use std::collections::HashMap;
use std::ffi::{CStr, CString, c_char, c_void};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

pub use crate::com::{
    E_FAIL, E_INVALIDARG, E_NOT_SUFFICIENT_BUFFER, E_NOTIMPL, E_POINTER, Guid, NOT_SUPPORTED, S_OK,
};

pub mod calls;
pub mod display;
pub mod networking;
pub mod package;
pub mod saves;
pub mod speech;
pub mod storage;
pub mod store;
pub mod system;
pub mod tasks;
pub mod title;
pub mod ui;
pub mod user;

/// Slots every area's method table has room for.
const SLOTS: usize = 96;

/// An area's object as the game calls it: its first word is its method
/// table.
#[repr(C)]
#[derive(Debug)]
pub struct Object {
    /// The method table.
    methods: &'static Methods,
    /// The area's name, for logs.
    area: &'static str,
}

impl Object {
    /// The object of `area` with `methods`.
    pub const fn new(area: &'static str, methods: &'static Methods) -> Self {
        Self { methods, area }
    }

    /// The area's name.
    pub fn area(&self) -> &'static str {
        self.area
    }
}

/// An area's method table: `QueryInterface`, `AddRef` and `Release`, then
/// the area's methods, the rest of its slots logging calls nobody
/// answers.
#[derive(Debug)]
pub struct Methods(
    #[expect(
        dead_code,
        reason = "read by the game through each object's first word"
    )]
    [*const (); SLOTS],
);

unsafe impl Sync for Methods {}

/// A provider and interface id the game asks for, and the object
/// answering.
pub type Interface = (Guid, Guid, &'static Object);

/// Every area's interfaces.
static AREAS: &[&[Interface]] = &[
    errors::INTERFACES,
    tasks::INTERFACES,
    system::INTERFACES,
    title::INTERFACES,
    user::INTERFACES,
    package::INTERFACES,
    storage::INTERFACES,
    saves::INTERFACES,
    display::INTERFACES,
    networking::INTERFACES,
    speech::INTERFACES,
    store::INTERFACES,
    ui::INTERFACES,
];

/// The object answering `provider` and `iid`, if any area does.
pub fn find(provider: Guid, iid: Guid) -> Option<&'static Object> {
    AREAS
        .iter()
        .flat_map(|area| area.iter())
        .find(|&&(known_provider, known_iid, _)| known_provider == provider && known_iid == iid)
        .map(|&(_, _, object)| object)
}

/// `AddRef` and `Release` of a static object.
pub extern "system" fn add_ref(_this: *const Object) -> u32 {
    1
}

/// A method nobody answers yet: logged with its area and slot.
///
/// # Safety
///
/// `this` must be null or one of Ravana's area objects.
pub unsafe extern "system" fn missing<const SLOT: usize>(this: *const Object) -> i32 {
    let area = if this.is_null() {
        "?"
    } else {
        unsafe { (*this).area }
    };
    tracing::warn!(target: "runtime", area, slot = format_args!("{:#x}", SLOT * 8), "the game called a runtime method nobody answers");
    E_NOTIMPL
}

/// The logging entries for the listed slots.
macro_rules! unanswered {
    ($($slot:literal)*) => {
        [$(missing::<$slot> as *const ()),*]
    };
}

/// A method table: `known` first, then logging entries for the rest.
pub const fn methods<const K: usize>(known: [*const (); K]) -> Methods {
    let mut table: [*const (); SLOTS] = unanswered!(
        0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23
        24 25 26 27 28 29 30 31 32 33 34 35 36 37 38 39 40 41 42 43 44 45 46 47
        48 49 50 51 52 53 54 55 56 57 58 59 60 61 62 63 64 65 66 67 68 69 70 71
        72 73 74 75 76 77 78 79 80 81 82 83 84 85 86 87 88 89 90 91 92 93 94 95
    );
    let mut index = 0;
    while index < K {
        table[index] = known[index];
        index += 1;
    }
    Methods(table)
}

/// Writes `text` and a NUL into the game's `buffer` of `size` bytes, and
/// the bytes written through `used`.
///
/// # Safety
///
/// `buffer` is null or `size` bytes; `used` is null or room for a size.
pub unsafe fn put_text(text: &str, size: usize, buffer: *mut u8, used: *mut usize) -> i32 {
    let length = text.len() + 1;
    if buffer.is_null() || size < length {
        return E_NOT_SUFFICIENT_BUFFER;
    }
    unsafe { buffer.copy_from_nonoverlapping(text.as_ptr(), text.len()) };
    unsafe { buffer.wrapping_add(text.len()).write(0) };
    if !used.is_null() {
        unsafe { used.write_unaligned(length) };
    }
    S_OK
}

/// Writes `value` through the game's `out`; `E_INVALIDARG` when it is
/// null.
///
/// # Safety
///
/// `out` is null or room for a `T`.
pub unsafe fn put<T>(out: *mut T, value: T) -> i32 {
    if out.is_null() {
        return E_INVALIDARG;
    }
    unsafe { out.write_unaligned(value) };
    S_OK
}

/// The game's NUL-terminated string at `text`, if any.
///
/// # Safety
///
/// `text` is null or a NUL-terminated string.
pub unsafe fn text(text: *const c_char) -> Option<String> {
    (!text.is_null()).then(|| {
        unsafe { CStr::from_ptr(text) }
            .to_string_lossy()
            .into_owned()
    })
}

/// `text` for the game, NUL-terminated, without inner NULs.
pub fn c_string(text: &str) -> CString {
    CString::new(text.replace('\0', "")).unwrap_or_default()
}

/// The identity an async call of Ravana's own is begun with: the address
/// of a marker of its own.
pub fn identity(marker: &'static u8) -> usize {
    std::ptr::from_ref(marker).addr()
}

/// Objects handed to the game, by handle: each one's address, valid until
/// the game closes it. A handle never handed out, or closed, finds nothing.
#[derive(Debug)]
pub(crate) struct Handles<T> {
    /// The objects by address.
    objects: LazyLock<Mutex<HashMap<usize, Arc<T>>>>,
}

impl<T> Handles<T> {
    /// No objects yet.
    pub(crate) const fn new() -> Self {
        Self {
            objects: LazyLock::new(Mutex::default),
        }
    }

    /// Hands `value` out, returning its handle.
    pub(crate) fn add(&self, value: T) -> *mut c_void {
        let object = Arc::new(value);
        let handle = Arc::as_ptr(&object).cast::<c_void>().cast_mut();
        self.objects
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(handle.addr(), object);
        handle
    }

    /// The object behind `handle`, while the game holds it.
    pub(crate) fn get(&self, handle: *const c_void) -> Option<Arc<T>> {
        self.objects
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&handle.addr())
            .cloned()
    }

    /// Takes `handle` back.
    pub(crate) fn remove(&self, handle: *const c_void) -> Option<Arc<T>> {
        self.objects
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&handle.addr())
    }
}

/// A new token for an event registration. Offline, no registered event
/// ever fires.
pub fn token() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// Ravana's function for the runtime export `name`, if any.
fn find_export(name: &str) -> Option<*const ()> {
    let function = match name {
        "XGameRuntimeInitialize" => initialize as *const (),
        "XGameRuntimeUninitialize" | "UninitializeApiImpl" => uninitialize as *const (),
        "InitializeApiImpl" => initialize_api as *const (),
        "InitializeApiImplEx" => initialize_api_ex as *const (),
        "InitializeApiImplEx2" => initialize_api_ex2 as *const (),
        "QueryApiImpl" => query_api as *const (),
        "XErrorReport" => errors::report as *const (),
        _ => return None,
    };
    Some(function)
}

/// `XGameRuntimeInitialize`.
extern "system" fn initialize() -> i32 {
    tracing::info!(target: "runtime", "the game runtime started, offline");
    S_OK
}

/// `XGameRuntimeUninitialize` and `UninitializeApiImpl`.
extern "system" fn uninitialize() {}

/// `InitializeApiImpl(version, build)`: the game's runtime stub
/// identifies itself.
extern "system" fn initialize_api(version: u64, build: u64) -> i32 {
    tracing::info!(target: "runtime", version, build, "the game runtime started, offline");
    S_OK
}

/// `InitializeApiImplEx(version, build, flags)`.
extern "system" fn initialize_api_ex(version: u64, build: u64, _flags: u64) -> i32 {
    initialize_api(version, build)
}

/// `InitializeApiImplEx2(version, build, flags, options)`.
extern "system" fn initialize_api_ex2(
    version: u64,
    build: u64,
    _flags: u64,
    _options: *const c_void,
) -> i32 {
    initialize_api(version, build)
}

/// `QueryApiImpl(provider, interface id, object out)`: the object of an
/// implemented area; any other fails as unsupported, each pair logged once.
///
/// # Safety
///
/// `provider` and `iid` are null or interface ids; `out` is null or room
/// for a pointer.
pub unsafe extern "system" fn query_api(
    provider: *const Guid,
    iid: *const Guid,
    out: *mut *mut c_void,
) -> i32 {
    static MISSED: Mutex<Vec<(Guid, Guid)>> = Mutex::new(Vec::new());
    let (Some(provider), Some(iid)) = (unsafe { Guid::read(provider) }, unsafe { Guid::read(iid) })
    else {
        return NOT_SUPPORTED;
    };
    if let Some(object) = find(provider, iid)
        && !out.is_null()
    {
        unsafe { out.write(std::ptr::from_ref(object).cast_mut().cast()) };
        return S_OK;
    }
    let mut missed = MISSED.lock().unwrap_or_else(PoisonError::into_inner);
    if !missed.contains(&(provider, iid)) {
        missed.push((provider, iid));
        tracing::warn!(target: "runtime", %provider, %iid, "the game asked for a runtime area nobody answers yet");
    }
    NOT_SUPPORTED
}

/// The error area: reports from the game's runtime stub.
mod errors {
    use super::{CStr, Guid, Interface, Methods, Object, add_ref, c_char, methods};

    /// The area's provider and interface id.
    const AREA: Guid = Guid::new(
        0x8ca4_67f7,
        0x22e8,
        0x4096,
        [0x84, 0x56, 0xbb, 0x8a, 0xa1, 0x3f, 0x79, 0xd8],
    );

    /// The area's methods: report, set a callback, set options.
    static METHODS: Methods = methods([
        super::missing::<0> as *const (),
        add_ref as *const (),
        add_ref as *const (),
        method_report as *const (),
        set_callback as *const (),
        set_options as *const (),
    ]);

    /// The area's object.
    static OBJECT: Object = Object::new("errors", &METHODS);

    /// The area's interfaces.
    pub(super) static INTERFACES: &[Interface] = &[(AREA, AREA, &OBJECT)];

    /// `XErrorReport(result, message)`: logged.
    ///
    /// # Safety
    ///
    /// `message` is null or a NUL-terminated string.
    pub(super) unsafe extern "system" fn report(result: i32, message: *const c_char) {
        let text = if message.is_null() {
            String::new()
        } else {
            unsafe { CStr::from_ptr(message) }
                .to_string_lossy()
                .into_owned()
        };
        tracing::warn!(target: "runtime", result = format_args!("{:#010x}", result.cast_unsigned()), message = %text, "the game reported a runtime error");
    }

    /// The area's `XErrorReport`.
    ///
    /// # Safety
    ///
    /// As [`report`].
    unsafe extern "system" fn method_report(
        _this: *const Object,
        result: i32,
        message: *const c_char,
    ) {
        unsafe { report(result, message) };
    }

    /// `XErrorSetCallback(callback, context)`: errors are only logged.
    extern "system" fn set_callback(_this: *const Object, _callback: *const (), _context: *mut ()) {
    }

    /// `XErrorSetOptions(with debugger, without debugger)`: errors are only
    /// logged.
    extern "system" fn set_options(_this: *const Object, _debugger: u32, _no_debugger: u32) {}
}

/// The runtime's exports, by name.
pub fn exports() -> Vec<(&'static str, usize)> {
    [
        "XGameRuntimeInitialize",
        "XGameRuntimeUninitialize",
        "UninitializeApiImpl",
        "InitializeApiImpl",
        "InitializeApiImplEx",
        "InitializeApiImplEx2",
        "QueryApiImpl",
        "XErrorReport",
    ]
    .into_iter()
    .filter_map(|name| Some((name, find_export(name)? as usize)))
    .collect()
}

#[cfg(test)]
mod tests;
