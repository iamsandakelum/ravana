//! The game runtime's areas. The game's runtime stub asks `QueryApiImpl`
//! for an object per area, by a provider and an interface id, and calls
//! the area's methods through the object's first word, its method table.
//! Each area here is one static object, so counting references is a
//! no-op. Persistent local storage is the first area; the others, and the
//! runtime's exports, follow.

use std::fmt;

pub mod storage;

/// `S_OK`.
pub const S_OK: i32 = 0;

/// `E_NOTIMPL`.
pub const E_NOTIMPL: i32 = 0x8000_4001_u32.cast_signed();

/// `E_FAIL`.
pub const E_FAIL: i32 = 0x8000_4005_u32.cast_signed();

/// `E_INVALIDARG`.
pub const E_INVALIDARG: i32 = 0x8007_0057_u32.cast_signed();

/// `E_NOT_SUFFICIENT_BUFFER`.
pub const E_NOT_SUFFICIENT_BUFFER: i32 = 0x8007_007A_u32.cast_signed();

/// `HRESULT_FROM_WIN32(ERROR_NOT_SUPPORTED)`.
pub const NOT_SUPPORTED: i32 = 0x8007_0032_u32.cast_signed();

/// Slots every area's method table has room for.
const SLOTS: usize = 96;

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
static AREAS: &[&[Interface]] = &[storage::INTERFACES];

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

#[cfg(test)]
mod tests;
