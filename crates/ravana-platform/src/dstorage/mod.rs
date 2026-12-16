//! The dstorage module of Ravana's import table, `xcrdapi.dll`: the
//! console's DirectStorage. A factory opens files and makes queues and
//! status arrays; queues take read requests that may inflate zlib data
//! or unpack BCPack data on the way, and write an address or physical
//! pages by number. Requests start when the game submits them, run side
//! by side on the platform's workers, and complete in queue order. Each
//! read holds its file from its enqueue until it has run ([`hold`]). This
//! is the platform's own implementation over Windows file reads; no
//! DirectStorage runtime is involved.

use std::ffi::{CStr, c_char, c_void};
use std::sync::atomic::{AtomicI32, AtomicU64, Ordering};

use windows::Win32::Foundation::HANDLE;

use self::hold::FileHold;
use self::read::Reader;
use self::request::Request;
use self::scheduler::{Command, Mark};
use crate::com::{
    self, E_INVALIDARG, E_NOINTERFACE, E_PENDING, Guid, IUNKNOWN, S_OK, Shared, Table, fail,
    from_win32, kind, missing, put, query_unknown,
};
use crate::{ffi, files};

pub mod execute;
pub mod hold;
pub mod log;
pub mod read;
pub mod request;
pub mod scheduler;
pub mod second;
pub mod tables;

#[cfg(test)]
mod pages_tests;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod yields_tests;

/// The factory interface ids the game may ask for, the one it asks for
/// first.
const FACTORIES: [Guid; 3] = [
    Guid::new(
        0x6295_9D11,
        0xD45F,
        0x4884,
        [0xA0, 0xA3, 0xF7, 0x86, 0x2E, 0xA2, 0x43, 0xAE],
    ),
    Guid::new(
        0xFB3B_54AC,
        0xBF82,
        0x463A,
        [0xB7, 0x77, 0x73, 0x19, 0x58, 0x37, 0x86, 0x4D],
    ),
    Guid::new(
        0xC74C_2A5B,
        0x1E43,
        0x46A5,
        [0xA2, 0x24, 0x91, 0x16, 0x35, 0x8E, 0x11, 0x18],
    ),
];

/// The bytes of the description the short queue maker takes; the full
/// one's adds a field after them.
const SHORT_DESCRIPTION: usize = 0x18;

/// `GENERIC_READ`.
const GENERIC_READ: u32 = 0x8000_0000;

/// `FILE_SHARE_READ`.
const SHARE_READ: u32 = 1;

/// `OPEN_EXISTING`.
const OPEN_EXISTING: u32 = 3;

/// The factory's method table.
static FACTORY_TABLE: Table<16> = Table([
    query_factory as *const (),
    static_count as *const (),
    static_count as *const (),
    create_queue_short as *const (),
    open_file as *const (),
    create_status_array as *const (),
    set_cpu_affinity as *const (),
    set_debug_flags as *const (),
    set_staging_buffer_size as *const (),
    get_stats as *const (),
    create_queue as *const (),
    missing::<{ kind::STORAGE_FACTORY }, 11> as *const (),
    missing::<{ kind::STORAGE_FACTORY }, 12> as *const (),
    missing::<{ kind::STORAGE_FACTORY }, 13> as *const (),
    missing::<{ kind::STORAGE_FACTORY }, 14> as *const (),
    missing::<{ kind::STORAGE_FACTORY }, 15> as *const (),
]);

/// A file's method table.
static FILE_TABLE: Table<12> = Table([
    query_unknown::<FileState> as *const (),
    com::add_ref::<FileState> as *const (),
    com::release::<FileState> as *const (),
    close_file as *const (),
    file_handle as *const (),
    missing::<{ kind::STORAGE_FILE }, 5> as *const (),
    missing::<{ kind::STORAGE_FILE }, 6> as *const (),
    missing::<{ kind::STORAGE_FILE }, 7> as *const (),
    missing::<{ kind::STORAGE_FILE }, 8> as *const (),
    missing::<{ kind::STORAGE_FILE }, 9> as *const (),
    missing::<{ kind::STORAGE_FILE }, 10> as *const (),
    missing::<{ kind::STORAGE_FILE }, 11> as *const (),
]);

/// A status array's method table.
static STATUS_TABLE: Table<8> = Table([
    query_unknown::<StatusArray> as *const (),
    com::add_ref::<StatusArray> as *const (),
    com::release::<StatusArray> as *const (),
    is_complete as *const (),
    status_result as *const (),
    missing::<{ kind::STORAGE_STATUS }, 5> as *const (),
    missing::<{ kind::STORAGE_STATUS }, 6> as *const (),
    missing::<{ kind::STORAGE_STATUS }, 7> as *const (),
]);

/// A queue's method table.
static QUEUE_TABLE: Table<16> = Table([
    query_unknown::<QueueState> as *const (),
    com::add_ref::<QueueState> as *const (),
    com::release::<QueueState> as *const (),
    enqueue_request as *const (),
    enqueue_status as *const (),
    enqueue_signal as *const (),
    submit as *const (),
    cancel_with_tag as *const (),
    close as *const (),
    error_event as *const (),
    error_record as *const (),
    query as *const (),
    enqueue_set_event as *const (),
    query1 as *const (),
    missing::<{ kind::STORAGE_QUEUE }, 14> as *const (),
    missing::<{ kind::STORAGE_QUEUE }, 15> as *const (),
]);

/// The one factory, shared by every caller and never freed.
static FACTORY: StaticObject = StaticObject {
    table: &FACTORY_TABLE,
};

/// An object that lives as long as the process: a pointer to its table.
#[repr(C)]
#[derive(Debug)]
struct StaticObject {
    /// The method table.
    table: &'static Table<16>,
}

/// A file the game opened.
#[derive(Debug)]
pub struct FileState {
    /// Its reader, which owns the handle.
    pub reader: Reader,
    /// The game's path, for the log.
    pub name: String,
}

/// Status entries the game polls.
#[derive(Debug)]
pub struct StatusArray {
    /// One result per entry; `E_PENDING` while waiting.
    entries: Box<[AtomicI32]>,
    /// When each entry was written, for the streaming log; 0 once seen.
    written: Box<[AtomicU64]>,
}

impl StatusArray {
    /// An array of `capacity` entries, all `S_OK`.
    fn new(capacity: u32) -> Self {
        Self {
            entries: (0..capacity).map(|_| AtomicI32::new(S_OK)).collect(),
            written: (0..capacity).map(|_| AtomicU64::new(0)).collect(),
        }
    }

    /// Entry `index`, if the array has it.
    fn entry(&self, index: u32) -> Option<&AtomicI32> {
        self.entries.get(usize::try_from(index).ok()?)
    }

    /// Sets entry `index` to `result`.
    pub fn set(&self, index: u32, result: i32) {
        if let Some(entry) = self.entry(index) {
            entry.store(result, Ordering::Release);
        }
    }

    /// The result in entry `index`; `E_INVALIDARG` for an index out of
    /// range.
    pub fn result(&self, index: u32) -> i32 {
        self.entry(index)
            .map_or(E_INVALIDARG, |entry| entry.load(Ordering::Acquire))
    }

    /// Notes when entry `index` was written.
    pub fn note_written(&self, index: u32, written: u64) {
        if let Some(slot) = usize::try_from(index)
            .ok()
            .and_then(|index| self.written.get(index))
        {
            slot.store(written, Ordering::Release);
        }
    }
}

/// The description of a queue the full queue maker takes; the short one
/// takes its first 0x18 bytes.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct QueueDescription {
    /// Where requests read from: files or memory.
    pub source_type: u64,
    /// Commands the queue holds.
    pub capacity: u16,
    /// Priority, -1 (low) to 2 (real-time).
    pub priority: i8,
    /// The game's name for the queue.
    pub name: *const c_char,
    /// A field the game sets to 1.
    pub options: u64,
}

/// A queue the game made.
#[derive(Debug)]
struct QueueState {
    /// The scheduler's queue.
    lane: u64,
    /// The description, for the queries.
    description: QueueDescription,
}

impl Drop for QueueState {
    /// Closes the scheduler's queue with the last reference.
    fn drop(&mut self) {
        scheduler::close(self.lane);
    }
}

/// The module's exports, by name.
pub fn exports() -> Vec<(&'static str, usize)> {
    vec![("DStorageGetFactory", get_factory as *const () as usize)]
}

/// `DStorageGetFactory`: the shared factory, for the interface ids the
/// game uses.
///
/// # Safety
///
/// `iid` must be null or an interface id; `out` null or room for a
/// pointer.
pub unsafe extern "system" fn get_factory(iid: *const Guid, out: *mut *mut c_void) -> i32 {
    if out.is_null() {
        return E_INVALIDARG;
    }
    match unsafe { Guid::read(iid) } {
        Some(asked) if FACTORIES.contains(&asked) => {
            tracing::info!(target: "dstorage", "the game opened DirectStorage");
            unsafe { put(out, std::ptr::from_ref(&FACTORY).cast_mut().cast()) }
        }
        asked => {
            tracing::warn!(
                target: "dstorage",
                iid = asked.map_or_else(String::new, |id| id.to_string()),
                "DirectStorage was asked for an unknown interface"
            );
            unsafe { fail(out, E_NOINTERFACE) }
        }
    }
}

/// The factory's `QueryInterface`.
///
/// # Safety
///
/// `iid` must be null or an interface id; `out` null or room for a
/// pointer.
unsafe extern "system" fn query_factory(
    this: *mut c_void,
    iid: *const Guid,
    out: *mut *mut c_void,
) -> i32 {
    match unsafe { Guid::read(iid) } {
        Some(asked) if asked == IUNKNOWN || FACTORIES.contains(&asked) => unsafe { put(out, this) },
        _ => unsafe { fail(out, E_NOINTERFACE) },
    }
}

/// `AddRef` and `Release` of objects that live as long as the process.
extern "system" fn static_count(_this: *mut c_void) -> u32 {
    1
}

/// The queue maker of the short description.
///
/// # Safety
///
/// `description` must be null or 0x18 readable bytes; `out` null or room
/// for a pointer.
unsafe extern "system" fn create_queue_short(
    this: *mut c_void,
    description: *const u8,
    iid: *const Guid,
    out: *mut *mut c_void,
) -> i32 {
    if description.is_null() {
        return unsafe { fail(out, E_INVALIDARG) };
    }
    let mut full = QueueDescription {
        source_type: 0,
        capacity: 0,
        priority: 0,
        name: std::ptr::null(),
        options: 0,
    };
    unsafe {
        description.copy_to_nonoverlapping((&raw mut full).cast::<u8>(), SHORT_DESCRIPTION);
    }
    unsafe { create_queue(this, &raw const full, iid, out) }
}

/// The queue maker the game calls, slot 0x50: a queue in the class of its
/// priority.
///
/// # Safety
///
/// `description` must be null or a full description; `out` null or room
/// for a pointer.
unsafe extern "system" fn create_queue(
    _this: *mut c_void,
    description: *const QueueDescription,
    _iid: *const Guid,
    out: *mut *mut c_void,
) -> i32 {
    if description.is_null() {
        return unsafe { fail(out, E_INVALIDARG) };
    }
    let description = unsafe { description.read_unaligned() };
    tracing::info!(
        target: "dstorage",
        name = unsafe { text(description.name) },
        source = description.source_type,
        capacity = description.capacity,
        priority = description.priority,
        options = description.options,
        "a DirectStorage queue made"
    );
    let lane = scheduler::open(description.capacity, description.priority);
    let queue = Shared::create(&QUEUE_TABLE, QueueState { lane, description });
    unsafe { put(out, queue) }
}

/// Opens the file at the game's `path` with the platform's own
/// `CreateFileW`, so the console's drives work: read access, reads
/// shared.
///
/// # Safety
///
/// `path` must be null or a NUL-terminated UTF-16 path; `out` null or
/// room for a pointer.
unsafe extern "system" fn open_file(
    _this: *mut c_void,
    path: *const u16,
    iid: *const Guid,
    out: *mut *mut c_void,
) -> i32 {
    let Some(name) = (unsafe { ffi::wide(path) }) else {
        return unsafe { fail(out, E_INVALIDARG) };
    };
    let handle = unsafe {
        files::calls::create_file_w(
            path,
            GENERIC_READ,
            SHARE_READ,
            std::ptr::null(),
            OPEN_EXISTING,
            0,
            HANDLE::default(),
        )
    };
    if handle.is_invalid() {
        let error = ffi::last_error();
        tracing::warn!(target: "dstorage", path = %name, error, "a file could not be opened");
        return unsafe { fail(out, from_win32(error)) };
    }
    let iid = unsafe { Guid::read(iid) }.map_or_else(String::new, |id| id.to_string());
    tracing::debug!(target: "dstorage", path = %name, %iid, "a file opened");
    let object = Shared::create(
        &FILE_TABLE,
        FileState {
            reader: Reader::new(handle),
            name: name.clone(),
        },
    );
    log::file_opened(object.addr(), &name);
    unsafe { put(out, object) }
}

/// Makes a status array of `capacity` entries, all `S_OK`.
///
/// # Safety
///
/// `name` must be null or NUL-terminated; `out` null or room for a
/// pointer.
unsafe extern "system" fn create_status_array(
    _this: *mut c_void,
    capacity: u32,
    name: *const c_char,
    _iid: *const Guid,
    out: *mut *mut c_void,
) -> i32 {
    tracing::debug!(target: "dstorage", capacity, name = unsafe { text(name) }, "a status array made");
    let array = Shared::create(&STATUS_TABLE, StatusArray::new(capacity));
    unsafe { put(out, array) }
}

/// The processors to run on: the platform places its own workers.
extern "system" fn set_cpu_affinity(_this: *mut c_void, _mask: u64) -> i32 {
    S_OK
}

/// Debug flags: nothing to change.
extern "system" fn set_debug_flags(_this: *mut c_void, _flags: u32) {}

/// The staging buffer's size: the most compressed bytes in flight at
/// once, never below the platform's floor.
extern "system" fn set_staging_buffer_size(_this: *mut c_void, size: u32) -> i32 {
    scheduler::set_staging(u64::from(size));
    S_OK
}

/// Statistics: 0x100 bytes of counters, all zero.
///
/// # Safety
///
/// `out` must be null or room for 0x100 bytes.
unsafe extern "system" fn get_stats(_this: *mut c_void, out: *mut [u8; 0x100]) {
    if !out.is_null() {
        unsafe { out.write_unaligned([0; 0x100]) };
    }
}

/// A file's close: its handle closes with the last reference, which a read
/// queued or running holds ([`hold`]).
extern "system" fn close_file(_this: *mut c_void) {}

/// A file's handle: a new one the game closes itself.
///
/// # Safety
///
/// `this` must be a file object of the platform's.
unsafe extern "system" fn file_handle(this: *mut c_void) -> HANDLE {
    let file = unsafe { Shared::<FileState>::state(this) };
    file.reader
        .new_handle()
        .unwrap_or(HANDLE(std::ptr::without_provenance_mut(usize::MAX)))
}

/// Whether entry `index` is done: its result is not `E_PENDING`. The
/// first time the game sees a written entry done, the streaming log says
/// so.
///
/// # Safety
///
/// `this` must be a status array of the platform's.
unsafe extern "system" fn is_complete(this: *mut c_void, index: u32) -> bool {
    let array = unsafe { Shared::<StatusArray>::state(this) };
    let done = array.result(index) != E_PENDING;
    if done
        && log::on()
        && let Some(slot) = usize::try_from(index)
            .ok()
            .and_then(|index| array.written.get(index))
    {
        let written = slot.swap(0, Ordering::AcqRel);
        if written != 0 {
            log::status_seen(this.addr(), written);
        }
    }
    done
}

/// The result of entry `index`: pending, the first failure, or success.
///
/// # Safety
///
/// `this` must be a status array of the platform's.
unsafe extern "system" fn status_result(this: *mut c_void, index: u32) -> i32 {
    unsafe { Shared::<StatusArray>::state(this) }.result(index)
}

/// The scheduler's queue behind a queue object.
///
/// # Safety
///
/// `this` must be a queue object of the platform's.
unsafe fn lane(this: *mut c_void) -> u64 {
    unsafe { Shared::<QueueState>::state(this) }.lane
}

/// Enqueues a copy of the request at `request`, with where its bytes go as
/// the streamed levels' tokens answer at its enqueue and a hold on its file
/// ([`hold`]); null does nothing.
///
/// # Safety
///
/// `this` must be a queue object of the platform's; `request` null or a
/// request.
unsafe extern "system" fn enqueue_request(this: *mut c_void, request: *const Request) {
    if request.is_null() {
        return;
    }
    let request = unsafe { request.read_unaligned() };
    let destination = scheduler::destination_of(&request);
    let file = FileHold::of(&request);
    scheduler::enqueue(
        unsafe { lane(this) },
        Command::Read(request, log::stamp(), destination, file),
    );
}

/// Enqueues status entry `index`, which reads as pending from now on; a
/// null array or an index out of range does nothing.
///
/// # Safety
///
/// `this` must be a queue object of the platform's; `array` null or a
/// status array of the platform's.
unsafe extern "system" fn enqueue_status(this: *mut c_void, array: *mut c_void, index: u32) {
    if array.is_null() {
        return;
    }
    let status = unsafe { Shared::<StatusArray>::state(array) };
    if status.entry(index).is_none() {
        tracing::warn!(target: "dstorage", index, "a status index out of range");
        return;
    }
    status.set(index, E_PENDING);
    unsafe { com::add_ref::<StatusArray>(array) };
    let mark = Mark::Status {
        array: array.addr(),
        index,
        enqueued: log::stamp(),
    };
    scheduler::enqueue(unsafe { lane(this) }, Command::Mark(mark));
}

/// Enqueues a fence signal: given once every request enqueued before it
/// has finished.
///
/// # Safety
///
/// `this` must be a queue object of the platform's; `fence` null or a
/// fence.
unsafe extern "system" fn enqueue_signal(this: *mut c_void, fence: *mut c_void, value: u64) {
    if fence.is_null() {
        return;
    }
    scheduler::add_ref_object(fence.addr());
    let mark = Mark::Signal {
        fence: fence.addr(),
        value,
    };
    scheduler::enqueue(unsafe { lane(this) }, Command::Mark(mark));
}

/// Enqueues an event: set once every request enqueued before it has
/// finished.
///
/// # Safety
///
/// `this` must be a queue object of the platform's.
unsafe extern "system" fn enqueue_set_event(this: *mut c_void, event: HANDLE) {
    if event.0.is_null() {
        return;
    }
    let mark = Mark::Event(event.0.addr());
    scheduler::enqueue(unsafe { lane(this) }, Command::Mark(mark));
}

/// Submits the queue: the game's page lists are valid from now on.
///
/// # Safety
///
/// `this` must be a queue object of the platform's.
unsafe extern "system" fn submit(this: *mut c_void) {
    scheduler::submit(unsafe { lane(this) });
}

/// Cancelling by tag: requests run to completion as usual.
extern "system" fn cancel_with_tag(_this: *mut c_void, _mask: u64, _value: u64) {}

/// Closes the queue, what the game calls: what was not started never
/// completes.
///
/// # Safety
///
/// `this` must be a queue object of the platform's.
unsafe extern "system" fn close(this: *mut c_void) {
    scheduler::close(unsafe { lane(this) });
}

/// The error event: set while failures wait to be taken.
///
/// # Safety
///
/// `this` must be a queue object of the platform's.
unsafe extern "system" fn error_event(this: *mut c_void) -> HANDLE {
    HANDLE(std::ptr::with_exposed_provenance_mut(
        scheduler::error_event(unsafe { lane(this) }),
    ))
}

/// The error record: the failures since the last call (a 32-bit count,
/// then the first one's result at 8 and its command kind at 12: -1 for
/// none, 0 for a request).
///
/// # Safety
///
/// `this` must be a queue object of the platform's; `record` null or room
/// for the record.
unsafe extern "system" fn error_record(this: *mut c_void, record: *mut u8) {
    if record.is_null() {
        return;
    }
    let (count, first) = scheduler::take_errors(unsafe { lane(this) });
    let mut head = [0_u8; 16];
    head[0..4].copy_from_slice(&count.to_le_bytes());
    head[8..12].copy_from_slice(&first.to_le_bytes());
    let kind: i32 = if count == 0 { -1 } else { 0 };
    head[12..16].copy_from_slice(&kind.to_le_bytes());
    unsafe { record.copy_from_nonoverlapping(head.as_ptr(), head.len()) };
}

/// Writes a queue's description of `length` bytes, then its free slots
/// and the commands left before it submits itself.
///
/// # Safety
///
/// `this` must be a queue object of the platform's; `out` null or room
/// for `length + 4` bytes.
unsafe fn write_info(this: *mut c_void, out: *mut u8, length: usize) {
    if out.is_null() {
        return;
    }
    let queue = unsafe { Shared::<QueueState>::state(this) };
    let (empty, until) = scheduler::room(queue.lane);
    let description = std::ptr::from_ref(&queue.description).cast::<u8>();
    unsafe { out.copy_from_nonoverlapping(description, length) };
    let counts = [empty.to_le_bytes(), until.to_le_bytes()].concat();
    let after = out.wrapping_add(length);
    unsafe { after.copy_from_nonoverlapping(counts.as_ptr(), counts.len()) };
}

/// The queue's information with the short description.
///
/// # Safety
///
/// `this` must be a queue object of the platform's; `out` null or room
/// for it.
unsafe extern "system" fn query(this: *mut c_void, out: *mut u8) {
    unsafe { write_info(this, out, SHORT_DESCRIPTION) };
}

/// The queue's information with the full description.
///
/// # Safety
///
/// `this` must be a queue object of the platform's; `out` null or room
/// for it.
unsafe extern "system" fn query1(this: *mut c_void, out: *mut u8) {
    unsafe { write_info(this, out, size_of::<QueueDescription>()) };
}

/// The NUL-terminated string at `name`, for the log.
///
/// # Safety
///
/// `name` must be null or NUL-terminated.
unsafe fn text(name: *const c_char) -> String {
    if name.is_null() {
        return String::new();
    }
    unsafe { CStr::from_ptr(name) }
        .to_string_lossy()
        .into_owned()
}
