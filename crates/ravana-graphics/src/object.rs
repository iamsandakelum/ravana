//! What every console graphics object starts with, and what all objects
//! share: the 16-byte header the title's inlined code reads, method tables
//! longer than any interface known, whose every slot not yet written logs
//! its first call and fails, interface answers that keep one identity, a
//! store of private data by object and id, and names.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

use ravana_core::switches::{Flag, Rule};
use windows::core::{GUID, IUnknown, Interface};

/// Whether every creator's answer is logged: `RAVANA_LOG_CREATES=1`.
static LOG_CREATES: Flag = Flag::new("RAVANA_LOG_CREATES", Rule::OnlyIfOne);

/// Whether boxed objects are kept whole past their last release instead of
/// freed: `RAVANA_KEEP_FREED=1`, so that a pointer the title keeps past it
/// still finds the object, and a run shows whether that was its fault.
static KEEP_FREED: Flag = Flag::new("RAVANA_KEEP_FREED", Rule::OnlyIfOne);

/// `S_OK`.
pub const S_OK: i32 = 0;

/// `S_FALSE`.
pub const S_FALSE: i32 = 1;

/// `E_NOTIMPL`.
pub const E_NOTIMPL: i32 = 0x8000_4001_u32.cast_signed();

/// `E_NOINTERFACE`.
pub const E_NOINTERFACE: i32 = 0x8000_4002_u32.cast_signed();

/// `E_POINTER`.
pub const E_POINTER: i32 = 0x8000_4003_u32.cast_signed();

/// `E_INVALIDARG`.
pub const E_INVALIDARG: i32 = 0x8007_0057_u32.cast_signed();

/// `E_OUTOFMEMORY`.
pub const E_OUTOFMEMORY: i32 = 0x8007_000E_u32.cast_signed();

/// `DXGI_ERROR_NOT_FOUND`: no such item, or no such private data.
pub const NOT_FOUND: i32 = 0x887A_0002_u32.cast_signed();

/// `DXGI_ERROR_MORE_DATA`: the caller's room is too small.
pub const MORE_DATA: i32 = 0x887A_0003_u32.cast_signed();

/// Slots in every table: more than any console interface has, so that a
/// method a newer title adds logs instead of jumping past the table.
pub const SLOTS: usize = 160;

/// `IUnknown`'s id, which every object answers with itself.
pub const UNKNOWN: GUID = IUnknown::IID;

/// Words of flags per kind, one bit a slot.
const WORDS: usize = SLOTS.div_ceil(64);

/// How many kinds there are.
const KINDS: usize = 18;

/// The longest name read, in UTF-16 units.
const LONGEST_NAME: usize = 4096;

/// Kinds of object, in the order logs number them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Kind {
    /// The device.
    Device,
    /// The DXGI device.
    DxgiDevice,
    /// The DXGI adapter.
    Adapter,
    /// The DXGI factory.
    Factory,
    /// The DXGI output.
    Output,
    /// A memory heap.
    Heap,
    /// A resource.
    Resource,
    /// A fence.
    Fence,
    /// A command queue.
    Queue,
    /// A command allocator.
    Allocator,
    /// A command list.
    List,
    /// A descriptor heap.
    DescriptorHeap,
    /// A root signature.
    RootSignature,
    /// A query heap.
    QueryHeap,
    /// A command signature.
    CommandSignature,
    /// A pipeline state.
    Pipeline,
    /// A texture layout computer.
    TextureComputer,
    /// A blob of bytes.
    Blob,
}

impl Kind {
    /// Its name in logs.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Device => "device",
            Self::DxgiDevice => "DXGI device",
            Self::Adapter => "adapter",
            Self::Factory => "factory",
            Self::Output => "output",
            Self::Heap => "heap",
            Self::Resource => "resource",
            Self::Fence => "fence",
            Self::Queue => "command queue",
            Self::Allocator => "command allocator",
            Self::List => "command list",
            Self::DescriptorHeap => "descriptor heap",
            Self::RootSignature => "root signature",
            Self::QueryHeap => "query heap",
            Self::CommandSignature => "command signature",
            Self::Pipeline => "pipeline state",
            Self::TextureComputer => "texture computer",
            Self::Blob => "blob",
        }
    }

    /// The kind numbered `number`.
    const fn from_number(number: u8) -> Option<Self> {
        Some(match number {
            0 => Self::Device,
            1 => Self::DxgiDevice,
            2 => Self::Adapter,
            3 => Self::Factory,
            4 => Self::Output,
            5 => Self::Heap,
            6 => Self::Resource,
            7 => Self::Fence,
            8 => Self::Queue,
            9 => Self::Allocator,
            10 => Self::List,
            11 => Self::DescriptorHeap,
            12 => Self::RootSignature,
            13 => Self::QueryHeap,
            14 => Self::CommandSignature,
            15 => Self::Pipeline,
            16 => Self::TextureComputer,
            17 => Self::Blob,
            _ => return None,
        })
    }
}

/// The unwritten slots called so far, one bit per kind and slot.
static CALLED: [[AtomicU64; WORDS]; KINDS] =
    [const { [const { AtomicU64::new(0) }; WORDS] }; KINDS];

/// The kinds and ids a query found nothing for, each warned of once.
static UNANSWERED: Mutex<BTreeSet<(u8, [u8; 16])>> = Mutex::new(BTreeSet::new());

/// Tables of objects the title asked for a structure with the object
/// first, each told once.
static OBJECT_FIRST: Mutex<BTreeSet<usize>> = Mutex::new(BTreeSet::new());

/// Private data by the owner's address and the id's bytes.
type Store = BTreeMap<(usize, [u8; 16]), Vec<u8>>;

/// Every object's private data.
static PRIVATE: Mutex<Store> = Mutex::new(BTreeMap::new());

/// What the title's inlined code expects at the start of every object:
/// the method table, bookkeeping bits (the device index in the lowest
/// three, always 0, and [`LET_GO`] once the last reference is gone) and a
/// reference count.
#[repr(C)]
#[derive(Debug)]
pub struct Header {
    /// The method table.
    table: *const *const (),
    /// The device index and bookkeeping bits.
    bits: AtomicU32,
    /// References held.
    count: AtomicU32,
}

/// The bookkeeping bit marking an object whose last reference is gone:
/// a reference taken or given back after that is refused and told, so a
/// pointer the title keeps past the last release frees nothing twice.
pub const LET_GO: u32 = 1 << 31;

/// A method table.
#[repr(transparent)]
#[derive(Debug)]
pub struct Table(pub [*const (); SLOTS]);

unsafe impl Sync for Table {}

/// An object: the header, then what the console lays out after it, then
/// Ravana's own state, all in `T`.
#[repr(C)]
#[derive(Debug)]
pub struct Object<T> {
    /// The header.
    header: Header,
    /// The console's fields and Ravana's state.
    inner: T,
}

unsafe impl<T: Sync> Sync for Object<T> {}

unsafe impl<T: Send> Send for Object<T> {}

impl<T> Object<T> {
    /// An object with table `table` and state `inner` and no references
    /// yet: a static one, or one about to be boxed.
    pub const fn fixed(table: &'static Table, inner: T) -> Self {
        Self {
            header: Header {
                table: table.0.as_ptr(),
                bits: AtomicU32::new(0),
                count: AtomicU32::new(0),
            },
            inner,
        }
    }

    /// A new boxed object with no references yet; its address, for
    /// [`give`].
    pub fn boxed(table: &'static Table, inner: T) -> *mut c_void {
        Box::into_raw(Box::new(Self::fixed(table, inner))).cast()
    }

    /// Its address as the title sees it.
    pub fn address(&self) -> *mut c_void {
        std::ptr::from_ref(self).cast_mut().cast()
    }

    /// The address of the object whose state is `inner`, as the title
    /// sees it: what a state's drop needs to name its object.
    pub fn address_of(inner: &T) -> usize {
        std::ptr::from_ref(inner).addr() - std::mem::offset_of!(Self, inner)
    }

    /// The state of the object at `this`.
    ///
    /// # Safety
    ///
    /// `this` is a live object with state `T` that outlives `'a`.
    pub unsafe fn state<'a>(this: *const c_void) -> &'a T {
        unsafe { &(*this.cast::<Self>()).inner }
    }
}

/// What objects whose state is the implementing type answer to.
pub trait Answers {
    /// Their kind.
    const KIND: Kind;
    /// The interface ids they answer to besides `IUnknown`.
    const IDS: &'static [GUID];
}

/// Whether objects with state `T` answer to `asked`.
fn answers<T: Answers>(asked: Option<GUID>) -> bool {
    asked.is_some_and(|asked| asked == UNKNOWN || T::IDS.contains(&asked))
}

/// The id at `iid`; `None` for a null pointer.
///
/// # Safety
///
/// `iid` is null or 16 readable bytes.
pub unsafe fn read_id(iid: *const GUID) -> Option<GUID> {
    (!iid.is_null()).then(|| unsafe { iid.read_unaligned() })
}

/// `AddRef`: one reference more; the count after. An object already let
/// go keeps its count of 0, and the call is told, as it would bring the
/// object back for a second free.
///
/// # Safety
///
/// `this` is a live object, or one let go whose memory is still there.
pub unsafe extern "system" fn add_ref(this: *mut c_void) -> u32 {
    let header = unsafe { &*this.cast::<Header>() };
    if header.bits.load(Ordering::Acquire) & LET_GO != 0 {
        tell_misuse(this.addr(), "AddRef");
        return 0;
    }
    header.count.fetch_add(1, Ordering::Relaxed).wrapping_add(1)
}

/// `Release` of a boxed object with state `T`: one reference fewer unless
/// none is left; the last one lets the object go: it removes the object's
/// private data, then frees it, told with `RAVANA_LOG_CREATES=1`, or with
/// `RAVANA_KEEP_FREED=1` keeps it whole, its memory and state as they
/// were, and tells so. A release of an object already let go, or of one
/// holding no reference, changes nothing and is told. The count after.
///
/// # Safety
///
/// `this` is a live object made by [`Object::boxed`] with state `T`, or
/// one let go whose memory is still there.
pub unsafe extern "system" fn release<T>(this: *mut c_void) -> u32 {
    let header = unsafe { &*this.cast::<Header>() };
    if header.bits.load(Ordering::Acquire) & LET_GO != 0 {
        tell_misuse(this.addr(), "Release");
        return 0;
    }
    let before = header
        .count
        .try_update(Ordering::AcqRel, Ordering::Acquire, |count| {
            count.checked_sub(1)
        });
    match before {
        Ok(1) => {
            unsafe { let_go::<T>(this, KEEP_FREED.on()) };
            0
        }
        Ok(count) => count - 1,
        Err(_) => {
            tell_misuse(this.addr(), "Release with no reference held");
            0
        }
    }
}

/// What the last release of the boxed object at `this` does: it marks the
/// object [`LET_GO`]; then with `keep` it keeps the object whole and tells
/// so, else it removes the object's private data, frees it and tells so
/// with `RAVANA_LOG_CREATES=1`.
///
/// # Safety
///
/// `this` is a live object made by [`Object::boxed`] with state `T`, and
/// no reference to it is left; unless `keep`, it is gone after.
pub unsafe fn let_go<T>(this: *mut c_void, keep: bool) {
    let header = unsafe { &*this.cast::<Header>() };
    header.bits.fetch_or(LET_GO, Ordering::AcqRel);
    if keep {
        tell_kept(this.addr());
        return;
    }
    forget_private(this.addr());
    drop(unsafe { Box::from_raw(this.cast::<Object<T>>()) });
    tell_freed(this.addr());
}

/// `Release` of an object that lives as long as the process: one
/// reference fewer unless none is left, and never freed. The count after.
///
/// # Safety
///
/// `this` is a live object.
pub unsafe extern "system" fn release_fixed(this: *mut c_void) -> u32 {
    let header = unsafe { &*this.cast::<Header>() };
    header
        .count
        .try_update(Ordering::AcqRel, Ordering::Acquire, |count| {
            count.checked_sub(1)
        })
        .map_or(0, |count| count - 1)
}

/// `QueryInterface` of objects with state `T`: the object itself for
/// `IUnknown` and its kind's ids, else not found.
///
/// # Safety
///
/// `this` is a live object with state `T`; `iid` is null or an id; `out`
/// is null or room for a pointer.
pub unsafe extern "system" fn query<T: Answers>(
    this: *mut c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    let asked = unsafe { read_id(iid) };
    if answers::<T>(asked) {
        unsafe { hand_out(this, out) }
    } else {
        unsafe { not_found(T::KIND, asked, out) }
    }
}

/// Hands the object at `this` out through `out`, a reference added;
/// `E_POINTER` for a null `out`.
///
/// # Safety
///
/// `this` is a live object; `out` is null or room for a pointer.
pub unsafe fn hand_out(this: *mut c_void, out: *mut *mut c_void) -> i32 {
    if out.is_null() {
        return E_POINTER;
    }
    unsafe { add_ref(this) };
    unsafe { out.write(this) };
    S_OK
}

/// A query nothing answers, of an object of kind `kind` for `asked`: a
/// warning the first time for that kind and id, null written and
/// `E_NOINTERFACE`; `E_POINTER` for a null `out`.
///
/// # Safety
///
/// `out` is null or room for a pointer.
pub unsafe fn not_found(kind: Kind, asked: Option<GUID>, out: *mut *mut c_void) -> i32 {
    if out.is_null() {
        return E_POINTER;
    }
    let key = (kind as u8, asked.map_or([0; 16], |id| id_bytes(&id)));
    let first = UNANSWERED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(key);
    if first {
        tracing::warn!(target: "d3d12", object = kind.name(), id = asked.map_or_else(String::new, |id| id_text(&id)), "an object was asked for an interface it does not have");
    }
    unsafe { out.write(std::ptr::null_mut()) };
    E_NOINTERFACE
}

/// Hands the new boxed object at `object`, with state `T` and no
/// references yet, to the title as `iid`: an id it does not answer to
/// drops it and answers as a query nothing answers, a null `out` drops it
/// with `S_FALSE`, and otherwise the title's reference is its first.
///
/// # Safety
///
/// `object` is a new object made by [`Object::boxed`] with state `T` and
/// handed out nowhere else; `iid` is null or an id; `out` is null or room
/// for a pointer.
pub unsafe fn give<T: Answers>(
    object: *mut c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    let asked = unsafe { read_id(iid) };
    if !answers::<T>(asked) {
        drop(unsafe { Box::from_raw(object.cast::<Object<T>>()) });
        return unsafe { not_found(T::KIND, asked, out) };
    }
    if out.is_null() {
        drop(unsafe { Box::from_raw(object.cast::<Object<T>>()) });
        return S_FALSE;
    }
    unsafe { hand_out(object, out) }
}

/// The text form of `id`: lowercase `8-4-4-4-12`.
pub fn id_text(id: &GUID) -> String {
    let tail = &id.data4;
    format!(
        "{:08x}-{:04x}-{:04x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        id.data1,
        id.data2,
        id.data3,
        tail[0],
        tail[1],
        tail[2],
        tail[3],
        tail[4],
        tail[5],
        tail[6],
        tail[7]
    )
}

/// The bytes of `id` as it lies in memory: the first three fields
/// little-endian, then the last eight bytes as they are.
pub fn id_bytes(id: &GUID) -> [u8; 16] {
    let mut bytes = [0_u8; 16];
    bytes[..4].copy_from_slice(&id.data1.to_le_bytes());
    bytes[4..6].copy_from_slice(&id.data2.to_le_bytes());
    bytes[6..8].copy_from_slice(&id.data3.to_le_bytes());
    bytes[8..].copy_from_slice(&id.data4);
    bytes
}

/// Removes every private-data entry of the object at `address`, whatever
/// its id.
fn forget_private(address: usize) {
    let mut store = PRIVATE.lock().unwrap_or_else(PoisonError::into_inner);
    let owned: Vec<(usize, [u8; 16])> = store
        .range((address, [0; 16])..=(address, [0xFF; 16]))
        .map(|(key, _)| *key)
        .collect();
    for key in &owned {
        store.remove(key);
    }
}

/// How many private-data entries the object at `address` has.
#[cfg(test)]
pub(crate) fn private_entries(address: usize) -> usize {
    PRIVATE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .range((address, [0; 16])..=(address, [0xFF; 16]))
        .count()
}

/// `GetPrivateData(id, size, data)`: `size` says the entry's length, and
/// the bytes are copied when `data` has room for them.
///
/// # Safety
///
/// `id` is null or an id; `size` is null or a `u32`; `data` is null or
/// room for `*size` bytes.
pub unsafe extern "system" fn get_private_data(
    this: *mut c_void,
    id: *const GUID,
    size: *mut u32,
    data: *mut c_void,
) -> i32 {
    let Some(id) = (unsafe { read_id(id) }) else {
        return E_INVALIDARG;
    };
    if size.is_null() {
        return E_INVALIDARG;
    }
    let store = PRIVATE.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(bytes) = store.get(&(this.addr(), id_bytes(&id))) else {
        unsafe { size.write_unaligned(0) };
        return NOT_FOUND;
    };
    let room = unsafe { size.read_unaligned() };
    let length = u32::try_from(bytes.len()).unwrap_or(u32::MAX);
    unsafe { size.write_unaligned(length) };
    if data.is_null() {
        return S_OK;
    }
    if room < length {
        return MORE_DATA;
    }
    unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), data.cast::<u8>(), bytes.len()) };
    S_OK
}

/// `SetPrivateData(id, size, data)`: null data removes the entry; any
/// other, a size of 0 included, is kept as a copy.
///
/// # Safety
///
/// `id` is null or an id; `data` is null or `size` readable bytes.
pub unsafe extern "system" fn set_private_data(
    this: *mut c_void,
    id: *const GUID,
    size: u32,
    data: *const c_void,
) -> i32 {
    let Some(id) = (unsafe { read_id(id) }) else {
        return E_INVALIDARG;
    };
    let key = (this.addr(), id_bytes(&id));
    let mut store = PRIVATE.lock().unwrap_or_else(PoisonError::into_inner);
    if data.is_null() {
        store.remove(&key);
        return S_OK;
    }
    let length = usize::try_from(size).unwrap_or(0);
    let bytes = unsafe { std::slice::from_raw_parts(data.cast::<u8>(), length) };
    store.insert(key, bytes.to_vec());
    S_OK
}

/// `SetName(name)`: logged with the object's address at debug level.
///
/// # Safety
///
/// `name` is null or a NUL-terminated UTF-16 string.
pub unsafe extern "system" fn set_name(this: *mut c_void, name: *const u16) -> i32 {
    let text = if name.is_null() {
        String::new()
    } else {
        let length = (0..LONGEST_NAME)
            .map(|index| unsafe { name.add(index) })
            .take_while(|&unit| unsafe { unit.read_unaligned() } != 0)
            .count();
        String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(name, length) })
    };
    tracing::debug!(target: "d3d12", object = format_args!("{:#x}", this.addr()), name = text, "an object was named");
    S_OK
}

/// `GetDevice(iid, out)`, slot 7 of the device's children with state
/// `T`: the device, for any id it answers to.
///
/// # Safety
///
/// `iid` is null or an id; `out` is null or room for a pointer.
pub unsafe extern "system" fn get_device<T: Answers>(
    _this: *mut c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    unsafe { crate::device::answer(T::KIND, iid, out) }
}

/// A table whose slots are first those of `unwritten`, then `query`, the
/// shared `AddRef`, `release`, and the object methods: private data in
/// slots 3 and 4 and the name in slot 6. Slot 5, the private data that is
/// an interface, stays unwritten.
#[expect(
    clippy::large_types_passed_by_value,
    reason = "a table built once, at compile time"
)]
pub const fn table(
    unwritten: [*const (); SLOTS],
    query: *const (),
    release: *const (),
) -> [*const (); SLOTS] {
    let mut slots = unwritten;
    slots[0] = query;
    slots[1] = add_ref as *const ();
    slots[2] = release;
    slots[3] = get_private_data as *const ();
    slots[4] = set_private_data as *const ();
    slots[6] = set_name as *const ();
    slots
}

/// A method Ravana has not written, at slot `SLOT` of the kind numbered
/// `KIND`: its first call logs the kind, the slot's byte offset and where
/// the title called from, and every call fails. It reads no arguments, so
/// a call of any signature may land here.
pub extern "system" fn unwritten<const KIND: u8, const SLOT: usize>() -> i32 {
    note_unwritten(KIND, SLOT);
    E_NOTIMPL
}

/// Logs the first call of the unwritten `slot` of the kind numbered
/// `kind`.
fn note_unwritten(kind: u8, slot: usize) {
    let word = CALLED
        .get(usize::from(kind))
        .and_then(|words| words.get(slot / 64));
    let (Some(kind), Some(word)) = (Kind::from_number(kind), word) else {
        return;
    };
    let bit = 1_u64 << (slot % 64);
    if word.fetch_or(bit, Ordering::Relaxed) & bit != 0 {
        return;
    }
    let caller = title_caller().map_or_else(String::new, place);
    tracing::warn!(target: "d3d12", object = kind.name(), slot = format_args!("{:#x}", slot * 8), caller, "the title called a graphics method Ravana has not written");
}

/// What the room `out` a creator was given holds before the call, when
/// creators' answers are logged; `None` when they are not.
pub fn room_before(out: *mut *mut c_void) -> Option<u64> {
    LOG_CREATES.on().then(|| room(out)).flatten()
}

/// The pointer the room `out` holds, read without faulting; `None` for no
/// room or one that cannot be read.
fn room(out: *mut *mut c_void) -> Option<u64> {
    let mut bytes = [0_u8; 8];
    (!out.is_null() && ravana_sys::safe::read(out.addr(), &mut bytes))
        .then(|| u64::from_le_bytes(bytes))
}

/// With `RAVANA_LOG_CREATES=1`, logs in one line what the creator named
/// `creator` answered: its result, the room the title gave for the new
/// object, what the room held before the call and holds after it, read
/// without faulting, whether that changed, and where the title called
/// from. A room left as it was shows what the title will read there.
pub fn tell_made(creator: &str, result: i32, out: *mut *mut c_void, before: Option<u64>) {
    if !LOG_CREATES.on() {
        return;
    }
    let after = room(out);
    let shown = |value: Option<u64>| {
        value.map_or_else(|| String::from("unread"), |value| format!("{value:#x}"))
    };
    let caller = title_caller().map_or_else(String::new, place);
    tracing::info!(target: "d3d12", creator, result = format_args!("{:#010x}", result.cast_unsigned()), out = format_args!("{:#x}", out.addr()), before = shown(before), after = shown(after), written = before != after, caller, "a creator answered");
}

/// With `RAVANA_LOG_CREATES=1`, logs in one line that the object at
/// `address` was freed at its last release, and where the title called
/// from, so a pointer the title keeps past it can be matched.
fn tell_freed(address: usize) {
    if !LOG_CREATES.on() {
        return;
    }
    let caller = title_caller().map_or_else(String::new, place);
    tracing::info!(target: "d3d12", object = format_args!("{address:#x}"), caller, "an object was freed at its last release");
}

/// Warns that the title called `call` on the object at `address` after its
/// last reference was gone, and where it called from: the reference it
/// keeps is one Ravana never counted, or one it gave back already.
fn tell_misuse(address: usize, call: &str) {
    let caller = title_caller().map_or_else(String::new, place);
    tracing::warn!(target: "d3d12", object = format_args!("{address:#x}"), call, caller, "the title used an object's reference count after its last reference was gone");
}

/// Logs in one line that the object at `address` was kept whole at its
/// last release, as `RAVANA_KEEP_FREED=1` asks, and where the title called
/// from.
fn tell_kept(address: usize) {
    let caller = title_caller().map_or_else(String::new, place);
    tracing::info!(target: "d3d12", object = format_args!("{address:#x}"), caller, "an object was kept whole past its last release");
}

/// Which of `first` and `second`, the first two arguments of the method
/// `getter` that gives back a structure, is the room for it and which the
/// object: the title's device calls pass the room first and the object
/// second, so that is taken, unless `second` is no object of one of
/// `tables` while `first` is one, when the call passed the object first;
/// that is told once per table with the getter and where the title called
/// from. Taken the other way, the structure was written over the object
/// itself.
pub fn room_and_object(
    first: *mut c_void,
    second: *mut c_void,
    tables: &[&Table],
    getter: &str,
) -> (*mut c_void, *mut c_void) {
    if has_table(second.addr(), tables) || !has_table(first.addr(), tables) {
        return (first, second);
    }
    let key = tables.first().map_or(0, |table| table.0.as_ptr().addr());
    let fresh = OBJECT_FIRST
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(key);
    if fresh {
        let caller = title_caller().map_or_else(String::new, place);
        tracing::warn!(target: "d3d12", getter, object = format_args!("{:#x}", first.addr()), caller, "the title asked an object for a structure with the object first; the room is taken second");
    }
    (second, first)
}

/// Whether the word at `address`, read without faulting, is the start of
/// one of `tables`: the address holds an object of one of them.
fn has_table(address: usize, tables: &[&Table]) -> bool {
    let mut word = [0_u8; 8];
    address != 0
        && ravana_sys::safe::read(address, &mut word)
        && tables.iter().any(|table| {
            usize::try_from(u64::from_le_bytes(word)).ok() == Some(table.0.as_ptr().addr())
        })
}

/// `address` as the module holding it and the offset into it, such as
/// `game.exe+0x1f00`; bare when no module holds it.
fn place(address: usize) -> String {
    match ravana_sys::process::module_at(address) {
        Some((module, base)) => format!("{module}+{:#x}", address - base),
        None => format!("{address:#x}"),
    }
}

/// The first return address on the calling thread's stack outside the
/// module that holds this code: where the title made its call.
fn title_caller() -> Option<usize> {
    let base = |address: usize| ravana_sys::process::module_at(address).map(|(_, base)| base);
    let own = base(title_caller as *const () as usize);
    ravana_sys::process::return_addresses(0, 8)
        .into_iter()
        .find(|&address| base(address) != own)
}

/// Every slot of a table of kind `$kind`, its unwritten method.
macro_rules! unwritten_slots {
    ($kind:expr) => {
        $crate::object::unwritten_list!($kind;
            0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24 25 26 27 28 29
            30 31 32 33 34 35 36 37 38 39 40 41 42 43 44 45 46 47 48 49 50 51 52 53 54 55 56
            57 58 59 60 61 62 63 64 65 66 67 68 69 70 71 72 73 74 75 76 77 78 79 80 81 82 83
            84 85 86 87 88 89 90 91 92 93 94 95 96 97 98 99 100 101 102 103 104 105 106 107
            108 109 110 111 112 113 114 115 116 117 118 119 120 121 122 123 124 125 126 127
            128 129 130 131 132 133 134 135 136 137 138 139 140 141 142 143 144 145 146 147
            148 149 150 151 152 153 154 155 156 157 158 159)
    };
}

/// The unwritten methods of kind `$kind` at the listed slots.
macro_rules! unwritten_list {
    ($kind:expr; $($slot:literal)*) => {
        [$($crate::object::unwritten::<{ $kind as u8 }, $slot> as *const ()),*]
    };
}

pub(crate) use {unwritten_list, unwritten_slots};
