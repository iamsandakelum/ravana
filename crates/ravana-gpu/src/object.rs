//! What every console graphics object starts with, and what all objects
//! share: method tables, reference counts, interface answers, and a logged
//! failure for each method Ravana has not written yet, naming its table
//! slot so that a run shows what to write next.

use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use windows::core::{GUID, IUnknown, Interface};

/// `S_OK`.
pub(crate) const S_OK: i32 = 0;

/// `S_FALSE`.
pub(crate) const S_FALSE: i32 = 1;

/// `E_NOTIMPL`.
pub(crate) const E_NOTIMPL: i32 = 0x8000_4001_u32.cast_signed();

/// `E_NOINTERFACE`.
pub(crate) const E_NOINTERFACE: i32 = 0x8000_4002_u32.cast_signed();

/// `E_POINTER`.
pub(crate) const E_POINTER: i32 = 0x8000_4003_u32.cast_signed();

/// `E_INVALIDARG`.
pub(crate) const E_INVALIDARG: i32 = 0x8007_0057_u32.cast_signed();

/// `E_OUTOFMEMORY`.
pub(crate) const E_OUTOFMEMORY: i32 = 0x8007_000E_u32.cast_signed();

/// `DXGI_ERROR_NOT_FOUND`: no such private data.
pub(crate) const NOT_FOUND: i32 = 0x887A_0002_u32.cast_signed();

/// Slots in every table; more than any console interface has.
pub(crate) const SLOTS: usize = 160;

/// Kinds of object, for logs.
pub(crate) mod kind {
    /// The device.
    pub(crate) const DEVICE: u8 = 0;
    /// A command queue.
    pub(crate) const QUEUE: u8 = 1;
    /// A command allocator.
    pub(crate) const ALLOCATOR: u8 = 2;
    /// A command list.
    pub(crate) const LIST: u8 = 3;
    /// A descriptor heap.
    pub(crate) const DESCRIPTOR_HEAP: u8 = 4;
    /// A fence.
    pub(crate) const FENCE: u8 = 5;
    /// A memory heap.
    pub(crate) const HEAP: u8 = 6;
    /// A resource.
    pub(crate) const RESOURCE: u8 = 7;
    /// A root signature.
    pub(crate) const ROOT_SIGNATURE: u8 = 8;
    /// A pipeline state.
    pub(crate) const PIPELINE: u8 = 9;
    /// A query heap.
    pub(crate) const QUERY_HEAP: u8 = 10;
    /// A command signature.
    pub(crate) const COMMAND_SIGNATURE: u8 = 11;
    /// A blob of bytes.
    pub(crate) const BLOB: u8 = 12;
    /// A texture computer of the console's texture layout library.
    pub(crate) const TEXTURE_COMPUTER: u8 = 13;
}

/// Kinds of object logged so far, one bit per slot.
static REPORTED: [[AtomicU64; 3]; 24] = [const { [const { AtomicU64::new(0) }; 3] }; 24];

/// What the game's inlined code expects at the start of every object: the
/// method table, bookkeeping bits (all zero: device 0) and a reference
/// count.
#[repr(C)]
#[derive(Debug)]
pub(crate) struct Header {
    /// The method table.
    table: *const *const (),
    /// Device index and bookkeeping bits.
    bits: u32,
    /// References held.
    count: AtomicU32,
}

/// A method table.
#[repr(transparent)]
#[derive(Debug)]
pub(crate) struct Table(pub(crate) [*const (); SLOTS]);

unsafe impl Sync for Table {}

/// An object: the header, then what the console lays out after it, then
/// Ravana's own state, all in `T`.
#[repr(C)]
#[derive(Debug)]
pub(crate) struct Object<T> {
    /// The header.
    header: Header,
    /// The console fields and Ravana's state.
    inner: T,
}

unsafe impl<T: Sync> Sync for Object<T> {}

unsafe impl<T: Send> Send for Object<T> {}

impl<T> Object<T> {
    /// An object that lives as long as the process.
    pub(crate) const fn fixed(table: &'static Table, inner: T) -> Self {
        Self {
            header: Header {
                table: table.0.as_ptr(),
                bits: 0,
                count: AtomicU32::new(1),
            },
            inner,
        }
    }

    /// A new object with one reference; returns the pointer handed to the
    /// game.
    pub(crate) fn create(table: &'static Table, inner: T) -> *mut c_void {
        Box::into_raw(Box::new(Self::fixed(table, inner))).cast()
    }

    /// The state of the object at `this`.
    ///
    /// # Safety
    ///
    /// `this` is a live object of this type.
    pub(crate) unsafe fn get<'a>(this: *const c_void) -> &'a T {
        unsafe { &(*this.cast::<Self>()).inner }
    }
}

/// What an object answers to.
pub(crate) trait Kind {
    /// The interface ids the object answers to, `IUnknown` included.
    const IIDS: &'static [GUID];
}

/// `AddRef`.
///
/// # Safety
///
/// `this` is a live object made by [`Object::create`] with this `T`.
pub(crate) unsafe extern "system" fn add_ref<T>(this: *mut c_void) -> u32 {
    let object = unsafe { &*this.cast::<Object<T>>() };
    object.header.count.fetch_add(1, Ordering::Relaxed) + 1
}

/// Takes a reference to the object at `this` unless its last one is
/// already gone; whether it took one.
///
/// # Safety
///
/// `this` is an object made by [`Object::create`] with this `T` whose
/// memory is not yet freed.
pub(crate) unsafe fn try_add_ref<T>(this: *mut c_void) -> bool {
    let object = unsafe { &*this.cast::<Object<T>>() };
    object
        .header
        .count
        .try_update(Ordering::AcqRel, Ordering::Acquire, |count| {
            (count > 0).then_some(count + 1)
        })
        .is_ok()
}

/// `Release`: the last reference frees the object.
///
/// # Safety
///
/// `this` is a live object made by [`Object::create`] with this `T`, and
/// the caller gives up one reference.
pub(crate) unsafe extern "system" fn release<T>(this: *mut c_void) -> u32 {
    let object = this.cast::<Object<T>>();
    let left = unsafe { &*object }
        .header
        .count
        .fetch_sub(1, Ordering::AcqRel)
        - 1;
    if left == 0 {
        drop(unsafe { Box::from_raw(object) });
    }
    left
}

/// Drops one reference of the object at `this` without freeing it, for
/// objects whose memory is not a box of their own; returns how many are
/// left.
///
/// # Safety
///
/// `this` is a live object of this type and the caller gives up one
/// reference.
pub(crate) unsafe fn unreference<T>(this: *mut c_void) -> u32 {
    let object = unsafe { &*this.cast::<Object<T>>() };
    object.header.count.fetch_sub(1, Ordering::AcqRel) - 1
}

/// `AddRef` and `Release` of an object that lives as long as the process.
pub(crate) extern "system" fn fixed_count(_this: *mut c_void) -> u32 {
    1
}

/// `QueryInterface` for objects of kind `T`.
///
/// # Safety
///
/// `this` is a live object of kind `T`; `iid` is null or an interface id;
/// `out` is null or room for a pointer.
pub(crate) unsafe extern "system" fn query<T: Kind>(
    this: *mut c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    if out.is_null() {
        return E_POINTER;
    }
    let asked = if iid.is_null() {
        None
    } else {
        Some(unsafe { iid.read_unaligned() })
    };
    if asked.is_some_and(|asked| T::IIDS.contains(&asked)) {
        unsafe { add_ref::<T>(this) };
        unsafe { out.write(this) };
        return S_OK;
    }
    tracing::debug!(
        target: "d3d12",
        iid = asked.map_or_else(String::new, |id| format!("{id:?}")),
        "an object was asked for an interface it does not have"
    );
    unsafe { out.write(std::ptr::null_mut()) };
    E_NOINTERFACE
}

/// Hands a new object to the game as `iid`, dropping the creation
/// reference: the game's own reference is the only one.
///
/// # Safety
///
/// `object` is a new object of kind `T` with one reference; `iid` is null
/// or an interface id; `out` is null or room for a pointer.
pub(crate) unsafe fn hand_over<T: Kind>(
    object: *mut c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    unsafe { hand_over_with::<T>(object, iid, out, release::<T>) }
}

/// [`hand_over`] for an object whose last reference is dropped by
/// `release`.
///
/// # Safety
///
/// As [`hand_over`]; `release` drops one reference of objects of kind `T`.
pub(crate) unsafe fn hand_over_with<T: Kind>(
    object: *mut c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
) -> i32 {
    if out.is_null() || iid.is_null() {
        unsafe { release(object) };
        return if out.is_null() { S_FALSE } else { E_INVALIDARG };
    }
    let result = unsafe { query::<T>(object, iid, out) };
    unsafe { release(object) };
    result
}

/// The interface ids every pageable object answers to besides its own.
pub(crate) const PAGEABLE: [GUID; 4] = [
    IUnknown::IID,
    windows::Win32::Graphics::Direct3D12::ID3D12Object::IID,
    windows::Win32::Graphics::Direct3D12::ID3D12DeviceChild::IID,
    windows::Win32::Graphics::Direct3D12::ID3D12Pageable::IID,
];

/// `ID3D12Object::GetPrivateData`: nothing is kept.
extern "system" fn get_private_data(
    _this: *mut c_void,
    _guid: *const GUID,
    _size: *mut u32,
    _data: *mut c_void,
) -> i32 {
    NOT_FOUND
}

/// `ID3D12Object::SetPrivateData` and `SetPrivateDataInterface`: accepted.
extern "system" fn set_private_data(
    _this: *mut c_void,
    _guid: *const GUID,
    _size: u32,
    _data: *const c_void,
) -> i32 {
    S_OK
}

/// `ID3D12Object::SetName`: accepted.
extern "system" fn set_name(_this: *mut c_void, _name: *const u16) -> i32 {
    S_OK
}

/// `ID3D12DeviceChild::GetDevice`: the one device.
///
/// # Safety
///
/// `iid` is null or an interface id; `out` is null or room for a pointer.
unsafe extern "system" fn get_device(
    _this: *mut c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    unsafe { crate::device::answer(iid, out) }
}

/// A table for an object of kind `kind`: every slot logged as missing,
/// then `IUnknown`, the object methods and `GetDevice` filled in.
#[expect(
    clippy::large_types_passed_by_value,
    reason = "a constant table built at compile time"
)]
pub(crate) const fn table(
    missing: [*const (); SLOTS],
    query: *const (),
    add_ref: *const (),
    release: *const (),
) -> [*const (); SLOTS] {
    let mut slots = missing;
    slots[0] = query;
    slots[1] = add_ref;
    slots[2] = release;
    slots[3] = get_private_data as *const ();
    slots[4] = set_private_data as *const ();
    slots[5] = set_private_data as *const ();
    slots[6] = set_name as *const ();
    slots[7] = get_device as *const ();
    slots
}

/// A method Ravana has not written yet: logs once which slot of which kind
/// of object the game called, and fails.
pub(crate) extern "system" fn missing<const KIND: u8, const SLOT: usize>(
    _this: *mut c_void,
) -> i32 {
    report(KIND, SLOT);
    E_NOTIMPL
}

/// Logs a missing method the first time it is called.
fn report(kind: u8, slot: usize) {
    let Some(words) = REPORTED.get(usize::from(kind)) else {
        return;
    };
    let Some(word) = words.get(slot / 64) else {
        return;
    };
    let bit = 1_u64 << (slot % 64);
    if word.fetch_or(bit, Ordering::Relaxed) & bit == 0 {
        tracing::warn!(
            target: "d3d12",
            object = kind_name(kind),
            slot = format_args!("{:#x}", slot * 8),
            method = crate::names::method(kind, slot),
            "the game called a graphics method Ravana does not implement yet"
        );
    }
}

/// The name of an object kind.
fn kind_name(kind: u8) -> &'static str {
    match kind {
        kind::DEVICE => "device",
        kind::QUEUE => "command queue",
        kind::ALLOCATOR => "command allocator",
        kind::LIST => "command list",
        kind::DESCRIPTOR_HEAP => "descriptor heap",
        kind::FENCE => "fence",
        kind::HEAP => "heap",
        kind::RESOURCE => "resource",
        kind::ROOT_SIGNATURE => "root signature",
        kind::PIPELINE => "pipeline state",
        kind::QUERY_HEAP => "query heap",
        kind::COMMAND_SIGNATURE => "command signature",
        kind::BLOB => "blob",
        kind::TEXTURE_COMPUTER => "texture computer",
        20 => "DXGI device",
        21 => "DXGI adapter",
        22 => "DXGI factory",
        23 => "DXGI output",
        _ => "object",
    }
}

/// Every slot of a table of kind `$kind` logged as missing.
macro_rules! missing_slots {
    ($kind:expr) => {
        $crate::object::missing_list!($kind;
            0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24 25 26 27 28 29
            30 31 32 33 34 35 36 37 38 39 40 41 42 43 44 45 46 47 48 49 50 51 52 53 54 55 56
            57 58 59 60 61 62 63 64 65 66 67 68 69 70 71 72 73 74 75 76 77 78 79 80 81 82 83
            84 85 86 87 88 89 90 91 92 93 94 95 96 97 98 99 100 101 102 103 104 105 106 107
            108 109 110 111 112 113 114 115 116 117 118 119 120 121 122 123 124 125 126 127
            128 129 130 131 132 133 134 135 136 137 138 139 140 141 142 143 144 145 146 147
            148 149 150 151 152 153 154 155 156 157 158 159)
    };
}

/// The missing-method entries for the listed slots.
macro_rules! missing_list {
    ($kind:expr; $($slot:literal)*) => {
        [$($crate::object::missing::<{ $kind }, $slot> as *const ()),*]
    };
}

pub(crate) use {missing_list, missing_slots};

#[cfg(test)]
mod tests {
    use super::{Header, Object};

    /// The header is the console's 16 bytes and objects follow it.
    #[test]
    fn layout() {
        assert_eq!(size_of::<Header>(), 16);
        assert_eq!(std::mem::offset_of!(Object<u32>, inner), 16);
    }
}
