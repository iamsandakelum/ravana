//! COM plumbing for the objects Ravana hands the game: interface ids,
//! method tables, reference-counted objects and result codes.

use std::ffi::c_void;
use std::fmt;
use std::sync::atomic::{AtomicU32, Ordering};

/// `S_OK`.
pub(crate) const S_OK: i32 = 0;

/// `E_NOTIMPL`.
pub(crate) const E_NOTIMPL: i32 = 0x8000_4001_u32.cast_signed();

/// `E_NOINTERFACE`.
pub(crate) const E_NOINTERFACE: i32 = 0x8000_4002_u32.cast_signed();

/// `E_POINTER`.
pub(crate) const E_POINTER: i32 = 0x8000_4003_u32.cast_signed();

/// `E_PENDING`.
pub(crate) const E_PENDING: i32 = 0x8000_000A_u32.cast_signed();

/// `E_INVALIDARG`.
pub(crate) const E_INVALIDARG: i32 = 0x8007_0057_u32.cast_signed();

/// `E_FAIL`.
pub(crate) const E_FAIL: i32 = 0x8000_4005_u32.cast_signed();

/// `E_NOT_SUFFICIENT_BUFFER`.
pub(crate) const E_NOT_SUFFICIENT_BUFFER: i32 = 0x8007_007A_u32.cast_signed();

/// `IUnknown`'s interface id.
pub(crate) const IUNKNOWN: Guid = Guid::new(0, 0, 0, [0xC0, 0, 0, 0, 0, 0, 0, 0x46]);

/// A COM interface id.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Guid {
    /// First group.
    data1: u32,
    /// Second group.
    data2: u16,
    /// Third group.
    data3: u16,
    /// Last eight bytes.
    data4: [u8; 8],
}

impl Guid {
    /// The interface id with these parts.
    pub(crate) const fn new(data1: u32, data2: u16, data3: u16, data4: [u8; 8]) -> Self {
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
    /// `pointer` is null or points to an interface id.
    pub(crate) unsafe fn read(pointer: *const Self) -> Option<Self> {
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
pub(crate) struct Table<const N: usize>(pub(crate) [*const (); N]);

unsafe impl<const N: usize> Sync for Table<N> {}

/// An object with a reference count: its method table, its count, then
/// its state. The game holds pointers to these.
#[repr(C)]
#[derive(Debug)]
pub(crate) struct Shared<T> {
    /// The method table.
    table: *const (),
    /// References held.
    count: AtomicU32,
    /// What the object knows.
    state: T,
}

impl<T> Shared<T> {
    /// A new object holding `state` with one reference; returns the pointer
    /// to hand the game.
    pub(crate) fn create<const N: usize>(table: &'static Table<N>, state: T) -> *mut c_void {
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
    /// `this` is a live object made by [`Shared::create`] with this `T`.
    pub(crate) unsafe fn state<'a>(this: *const c_void) -> &'a T {
        unsafe { &(*this.cast::<Self>()).state }
    }
}

/// `AddRef` of a [`Shared`] object.
///
/// # Safety
///
/// `this` is a live object made by [`Shared::create`] with this `T`.
pub(crate) unsafe extern "system" fn add_ref<T>(this: *const c_void) -> u32 {
    let object = unsafe { &*this.cast::<Shared<T>>() };
    object.count.fetch_add(1, Ordering::Relaxed) + 1
}

/// `Release` of a [`Shared`] object: the last reference frees it.
///
/// # Safety
///
/// `this` is a live object made by [`Shared::create`] with this `T`, and
/// the caller gives up one reference.
pub(crate) unsafe extern "system" fn release<T>(this: *mut c_void) -> u32 {
    let object = this.cast::<Shared<T>>();
    let left = unsafe { &*object }.count.fetch_sub(1, Ordering::AcqRel) - 1;
    if left == 0 {
        drop(unsafe { Box::from_raw(object) });
    }
    left
}

/// `QueryInterface` of a [`Shared`] object that answers to `IUnknown` and
/// to no interface id the game might name.
///
/// # Safety
///
/// `this` is a live object made by [`Shared::create`] with this `T`; `iid`
/// is null or an interface id; `out` is null or room for a pointer.
pub(crate) unsafe extern "system" fn query_unknown<T>(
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

/// A slot nobody has needed yet: logs once which slot of which kind of
/// object the game called, and fails.
pub(crate) extern "system" fn missing<const KIND: u8, const SLOT: usize>(
    _this: *mut c_void,
) -> i32 {
    static SEEN: AtomicU32 = AtomicU32::new(0);
    if SEEN.fetch_add(1, Ordering::Relaxed) < 16 {
        tracing::warn!(
            target: "com",
            object = kind_name(KIND),
            slot = SLOT,
            "the game called a method Ravana does not implement yet"
        );
    }
    E_NOTIMPL
}

/// Object kinds named in [`missing`]'s log.
pub(crate) mod kind {
    /// A DirectStorage factory.
    pub(crate) const STORAGE_FACTORY: u8 = 1;
    /// A DirectStorage queue.
    pub(crate) const STORAGE_QUEUE: u8 = 2;
    /// A DirectStorage file.
    pub(crate) const STORAGE_FILE: u8 = 3;
    /// A DirectStorage status array.
    pub(crate) const STORAGE_STATUS: u8 = 4;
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

/// Writes `value` where the game asked, returning `S_OK`, or `E_POINTER`
/// when it passed nowhere.
///
/// # Safety
///
/// `out` is null or room for a `T`.
pub(crate) unsafe fn put<T>(out: *mut T, value: T) -> i32 {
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
/// `out` is null or room for a pointer.
pub(crate) unsafe fn fail(out: *mut *mut c_void, result: i32) -> i32 {
    if !out.is_null() {
        unsafe { out.write_unaligned(std::ptr::null_mut()) };
    }
    result
}

/// `HRESULT_FROM_WIN32` of a host error.
pub(crate) fn from_io(error: &std::io::Error) -> i32 {
    error.raw_os_error().map_or(E_INVALIDARG, |code| {
        (0x8007_0000 | (code.cast_unsigned() & 0xFFFF)).cast_signed()
    })
}

#[cfg(test)]
mod tests {
    use std::ffi::c_void;

    use super::{Guid, IUNKNOWN, Shared, Table, add_ref, query_unknown, release};

    /// The method table used by the test object.
    static TABLE: Table<1> = Table([std::ptr::null()]);

    /// Ids print in registry form.
    #[test]
    fn guid_text() {
        assert_eq!(
            IUNKNOWN.to_string(),
            "{00000000-0000-0000-C000-000000000046}"
        );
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
