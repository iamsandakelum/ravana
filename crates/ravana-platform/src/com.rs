//! COM plumbing for the objects the platform hands the game: interface
//! ids, method tables, reference-counted objects, result codes, and the
//! log of methods nobody answers yet.

use std::ffi::c_void;
use std::fmt;
use std::sync::atomic::{AtomicU32, Ordering};

/// `S_OK`.
pub const S_OK: i32 = 0;

/// `E_NOTIMPL`.
pub const E_NOTIMPL: i32 = 0x8000_4001_u32.cast_signed();

/// `E_NOINTERFACE`.
pub const E_NOINTERFACE: i32 = 0x8000_4002_u32.cast_signed();

/// `E_POINTER`.
pub const E_POINTER: i32 = 0x8000_4003_u32.cast_signed();

/// `E_ABORT`.
pub const E_ABORT: i32 = 0x8000_4004_u32.cast_signed();

/// `E_FAIL`.
pub const E_FAIL: i32 = 0x8000_4005_u32.cast_signed();

/// `E_PENDING`.
pub const E_PENDING: i32 = 0x8000_000A_u32.cast_signed();

/// `E_INVALIDARG`.
pub const E_INVALIDARG: i32 = 0x8007_0057_u32.cast_signed();

/// `E_OUTOFMEMORY`.
pub const E_OUTOFMEMORY: i32 = 0x8007_000E_u32.cast_signed();

/// `E_NOT_SUFFICIENT_BUFFER`.
pub const E_NOT_SUFFICIENT_BUFFER: i32 = 0x8007_007A_u32.cast_signed();

/// `HRESULT_FROM_WIN32(ERROR_NOT_SUPPORTED)`.
pub const NOT_SUPPORTED: i32 = 0x8007_0032_u32.cast_signed();

/// `IUnknown`'s interface id.
pub const IUNKNOWN: Guid = Guid::new(0, 0, 0, [0xC0, 0, 0, 0, 0, 0, 0, 0x46]);

/// `HRESULT_FROM_WIN32` of Win32 error `code`, `E_INVALIDARG` for none.
pub fn from_win32(code: u32) -> i32 {
    if code == 0 {
        return E_INVALIDARG;
    }
    (0x8007_0000 | (code & 0xFFFF)).cast_signed()
}

/// A COM interface id.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Guid {
    /// The first group.
    data1: u32,
    /// The second group.
    data2: u16,
    /// The third group.
    data3: u16,
    /// The last eight bytes.
    data4: [u8; 8],
}

impl Guid {
    /// The id with these parts.
    pub const fn new(data1: u32, data2: u16, data3: u16, data4: [u8; 8]) -> Self {
        Self {
            data1,
            data2,
            data3,
            data4,
        }
    }

    /// The id at `pointer`, when there is one.
    ///
    /// # Safety
    ///
    /// `pointer` must be null or point at an interface id.
    pub unsafe fn read(pointer: *const Self) -> Option<Self> {
        if pointer.is_null() {
            return None;
        }
        Some(unsafe { pointer.read_unaligned() })
    }
}

impl fmt::Display for Guid {
    /// Writes the id in its registry form.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let tail = self.data4;
        write!(
            formatter,
            "{{{:08X}-{:04X}-{:04X}-{:02X}{:02X}-",
            self.data1, self.data2, self.data3, tail[0], tail[1]
        )?;
        for byte in &tail[2..] {
            write!(formatter, "{byte:02X}")?;
        }
        formatter.write_str("}")
    }
}

/// A method table of `N` slots.
#[repr(transparent)]
#[derive(Debug)]
pub struct Table<const N: usize>(pub [*const (); N]);

unsafe impl<const N: usize> Sync for Table<N> {}

/// An object with a reference count: its method table, its count, then
/// its state. The game holds pointers to these.
#[repr(C)]
#[derive(Debug)]
pub struct Shared<T> {
    /// The method table.
    table: *const (),
    /// References held.
    count: AtomicU32,
    /// What the object knows.
    state: T,
}

impl<T> Shared<T> {
    /// A new object holding `state` with one reference; the pointer the
    /// game is handed.
    pub fn create<const N: usize>(table: &'static Table<N>, state: T) -> *mut c_void {
        let object = Box::new(Self {
            table: std::ptr::from_ref(table).cast(),
            count: AtomicU32::new(1),
            state,
        });
        Box::into_raw(object).cast()
    }

    /// The state of the object at `this`.
    ///
    /// # Safety
    ///
    /// `this` must be a live object made by [`Shared::create`] with this
    /// `T`.
    pub unsafe fn state<'a>(this: *const c_void) -> &'a T {
        unsafe { &(*this.cast::<Self>()).state }
    }
}

/// `AddRef` of a [`Shared`] object.
///
/// # Safety
///
/// `this` must be a live object made by [`Shared::create`] with this `T`.
pub unsafe extern "system" fn add_ref<T>(this: *const c_void) -> u32 {
    let object = unsafe { &*this.cast::<Shared<T>>() };
    object.count.fetch_add(1, Ordering::Relaxed) + 1
}

/// `Release` of a [`Shared`] object: the last reference frees it.
///
/// # Safety
///
/// `this` must be a live object made by [`Shared::create`] with this `T`,
/// and the caller gives up one reference.
pub unsafe extern "system" fn release<T>(this: *mut c_void) -> u32 {
    let object = this.cast::<Shared<T>>();
    let left = unsafe { &*object }.count.fetch_sub(1, Ordering::AcqRel) - 1;
    if left == 0 {
        drop(unsafe { Box::from_raw(object) });
    }
    left
}

/// `QueryInterface` of a [`Shared`] object that answers to `IUnknown`
/// alone.
///
/// # Safety
///
/// `this` must be a live object made by [`Shared::create`] with this `T`;
/// `iid` null or an interface id; `out` null or room for a pointer.
pub unsafe extern "system" fn query_unknown<T>(
    this: *mut c_void,
    iid: *const Guid,
    out: *mut *mut c_void,
) -> i32 {
    if unsafe { Guid::read(iid) } == Some(IUNKNOWN) {
        unsafe { add_ref::<T>(this) };
        return unsafe { put(out, this) };
    }
    unsafe { fail(out, E_NOINTERFACE) }
}

/// Object kinds named in [`missing`]'s log.
pub mod kind {
    /// A DirectStorage factory.
    pub const STORAGE_FACTORY: u8 = 1;
    /// A DirectStorage queue.
    pub const STORAGE_QUEUE: u8 = 2;
    /// A DirectStorage file.
    pub const STORAGE_FILE: u8 = 3;
    /// A DirectStorage status array.
    pub const STORAGE_STATUS: u8 = 4;
}

/// The name of an object kind.
fn kind_name(kind: u8) -> &'static str {
    match kind {
        kind::STORAGE_FACTORY => "storage factory",
        kind::STORAGE_QUEUE => "storage queue",
        kind::STORAGE_FILE => "storage file",
        kind::STORAGE_STATUS => "storage status array",
        _ => "object",
    }
}

/// A slot nobody needs yet: logs, the first 16 times, which slot of which
/// kind of object the game called, and fails.
pub extern "system" fn missing<const KIND: u8, const SLOT: usize>(_this: *mut c_void) -> i32 {
    static SEEN: AtomicU32 = AtomicU32::new(0);
    if SEEN.fetch_add(1, Ordering::Relaxed) < 16 {
        tracing::warn!(
            target: "com",
            object = kind_name(KIND),
            slot = format_args!("{:#x}", SLOT * 8),
            "the game called a method nobody answers yet"
        );
    }
    E_NOTIMPL
}

/// Writes `value` where the game asked: `S_OK`, or `E_POINTER` when it
/// passed nowhere.
///
/// # Safety
///
/// `out` must be null or room for a `T`.
pub unsafe fn put<T>(out: *mut T, value: T) -> i32 {
    if out.is_null() {
        return E_POINTER;
    }
    unsafe { out.write_unaligned(value) };
    S_OK
}

/// Clears an interface pointer the game passed and returns `result`.
///
/// # Safety
///
/// `out` must be null or room for a pointer.
pub unsafe fn fail(out: *mut *mut c_void, result: i32) -> i32 {
    if !out.is_null() {
        unsafe { out.write_unaligned(std::ptr::null_mut()) };
    }
    result
}

#[cfg(test)]
mod tests {
    use std::ffi::c_void;

    use super::{Guid, IUNKNOWN, Shared, Table, add_ref, from_win32, query_unknown, release};

    /// The method table of the test object.
    static TABLE: Table<1> = Table([std::ptr::null()]);

    /// Ids print in registry form; Win32 errors become results.
    #[test]
    fn ids_and_results() {
        assert_eq!(
            IUNKNOWN.to_string(),
            "{00000000-0000-0000-C000-000000000046}"
        );
        assert_eq!(from_win32(2), 0x8007_0002_u32.cast_signed());
        assert_eq!(from_win32(0), super::E_INVALIDARG);
    }

    /// Objects count references and answer to `IUnknown` alone.
    #[test]
    fn shared_objects() {
        let object = Shared::create(&TABLE, 7_u32);
        assert_eq!(unsafe { *Shared::<u32>::state(object) }, 7);
        assert_eq!(unsafe { add_ref::<u32>(object) }, 2);
        let mut out: *mut c_void = std::ptr::null_mut();
        let unknown = IUNKNOWN;
        assert_eq!(
            unsafe { query_unknown::<u32>(object, &raw const unknown, &raw mut out) },
            0
        );
        assert_eq!(out, object);
        let other = Guid::new(1, 2, 3, [4; 8]);
        assert!(unsafe { query_unknown::<u32>(object, &raw const other, &raw mut out) } < 0);
        assert!(out.is_null());
        assert_eq!(unsafe { release::<u32>(object) }, 2);
        assert_eq!(unsafe { release::<u32>(object) }, 1);
        assert_eq!(unsafe { release::<u32>(object) }, 0);
    }
}
