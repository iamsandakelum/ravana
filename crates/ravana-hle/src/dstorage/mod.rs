//! `xcrdapi.dll`: the console's DirectStorage. A factory opens files and
//! makes queues and status arrays; queues take read requests that may
//! inflate zlib data on the way and write an address or physical pages by
//! number. Requests start when the game submits them, run side by side on
//! Ravana's workers, and complete in queue order. This is Ravana's own
//! implementation over Windows file reads; no DirectStorage runtime is
//! involved.

mod engine;
mod packed;
mod request;

use std::ffi::{CStr, c_char, c_void};
use std::sync::atomic::{AtomicI32, Ordering};

use ravana_sys::file::ReadOnlyFile;
use windows::Win32::Foundation::HANDLE;

use self::engine::Command;
pub(crate) use self::engine::scratch_kept;
use self::request::Request;
use crate::com::{
    self, E_INVALIDARG, E_NOINTERFACE, E_PENDING, Guid, IUNKNOWN, S_OK, Shared, Table, fail,
    from_io, kind, missing, put, query_unknown,
};
use crate::vfs;

/// The factory interface ids the game may ask for, newest first.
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

/// The bytes of the description `CreateQueue` takes; `CreateQueue1`'s adds
/// options after them.
const SHORT_DESCRIPTION: usize = 0x18;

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
pub(crate) struct FileState {
    /// The open file.
    pub(crate) file: ReadOnlyFile,
    /// The game's path, for the log.
    pub(crate) name: String,
}

/// Status entries the game polls.
#[derive(Debug)]
pub(crate) struct StatusArray {
    /// One result per entry; `E_PENDING` while waiting.
    entries: Box<[AtomicI32]>,
}

impl StatusArray {
    /// Writes the outcome of the requests before entry `index`.
    pub(crate) fn finish(&self, index: u32, result: i32) {
        if let Some(entry) = self
            .entries
            .get(usize::try_from(index).unwrap_or(usize::MAX))
        {
            entry.store(result, Ordering::Release);
        }
    }
}

/// The queue description `CreateQueue1` takes; `CreateQueue`'s is its
/// first 0x18 bytes.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
struct QueueDescription {
    /// Where requests read from: files or memory.
    source_type: u64,
    /// Commands the queue holds.
    capacity: u16,
    /// Priority, -1 (low) to 2 (real-time).
    priority: i8,
    /// The game's name for the queue.
    name: *const c_char,
    /// Options.
    options: u64,
}

/// A queue the game made.
#[derive(Debug)]
struct QueueState {
    /// The engine's queue.
    lane: u64,
    /// The description, for `Query`.
    description: QueueDescription,
}

impl Drop for QueueState {
    /// Closes the engine's queue with the last reference.
    fn drop(&mut self) {
        engine::close(self.lane);
    }
}

/// Ravana's implementation of the `xcrdapi.dll` export `name`, if any.
pub(crate) fn find(name: &str) -> Option<*const ()> {
    (name == "DStorageGetFactory").then_some(get_factory as *const ())
}

/// `DStorageGetFactory`: the shared factory, for the interface ids the game
/// uses.
///
/// # Safety
///
/// `iid` is null or an interface id; `out` is null or room for a pointer.
unsafe extern "system" fn get_factory(iid: *const Guid, out: *mut *mut c_void) -> i32 {
    match unsafe { Guid::read(iid) } {
        Some(asked) if FACTORIES.contains(&asked) => {
            tracing::info!(target: "storage", "the game opened DirectStorage");
            unsafe { put(out, std::ptr::from_ref(&FACTORY).cast_mut().cast()) }
        }
        asked => {
            tracing::warn!(
                target: "storage",
                iid = asked.map_or_else(String::new, |id| id.to_string()),
                "DirectStorage asked for an unknown interface"
            );
            unsafe { fail(out, E_NOINTERFACE) }
        }
    }
}

/// The factory's `QueryInterface`.
///
/// # Safety
///
/// `iid` is null or an interface id; `out` is null or room for a pointer.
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

/// `CreateQueue` with the short description.
///
/// # Safety
///
/// `description` is null or 0x18 readable bytes; `out` is null or room for
/// a pointer.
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

/// `CreateQueue1`.
///
/// # Safety
///
/// `description` is null or a full description; `out` is null or room for
/// a pointer.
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
    let lane = engine::open(description.capacity, description.priority);
    tracing::debug!(
        target: "storage",
        name = unsafe { text(description.name) },
        capacity = description.capacity,
        priority = description.priority,
        source = description.source_type,
        "queue made"
    );
    let queue = Shared::create(&QUEUE_TABLE, QueueState { lane, description });
    unsafe { put(out, queue) }
}

/// `OpenFile`: the path goes through the console's drive letters; the file
/// is opened for reading only.
///
/// # Safety
///
/// `path` is null or a NUL-terminated UTF-16 path; `out` is null or room
/// for a pointer.
unsafe extern "system" fn open_file(
    _this: *mut c_void,
    path: *const u16,
    _iid: *const Guid,
    out: *mut *mut c_void,
) -> i32 {
    let Some(host) = (unsafe { vfs::resolve_wide(path) }) else {
        return unsafe { fail(out, E_INVALIDARG) };
    };
    match ReadOnlyFile::open(&host.wide) {
        Ok(file) => {
            tracing::debug!(target: "storage", path = host.display(), "file opened");
            let state = FileState {
                file,
                name: host.display(),
            };
            unsafe { put(out, Shared::create(&FILE_TABLE, state)) }
        }
        Err(error) => {
            tracing::warn!(target: "storage", path = host.display(), %error, "a file could not be opened");
            let code = from_io(&std::io::Error::from_raw_os_error(
                error.source.code().0 & 0xFFFF,
            ));
            unsafe { fail(out, code) }
        }
    }
}

/// `CreateStatusArray`.
///
/// # Safety
///
/// `name` is null or NUL-terminated; `out` is null or room for a pointer.
unsafe extern "system" fn create_status_array(
    _this: *mut c_void,
    capacity: u32,
    name: *const c_char,
    _iid: *const Guid,
    out: *mut *mut c_void,
) -> i32 {
    let entries = (0..capacity).map(|_| AtomicI32::new(S_OK)).collect();
    tracing::debug!(target: "storage", capacity, name = unsafe { text(name) }, "status array made");
    let array = Shared::create(&STATUS_TABLE, StatusArray { entries });
    unsafe { put(out, array) }
}

/// `SetCpuAffinity`: Ravana places its own workers.
extern "system" fn set_cpu_affinity(_this: *mut c_void, _mask: u64) -> i32 {
    S_OK
}

/// `SetDebugFlags`: nothing to change.
extern "system" fn set_debug_flags(_this: *mut c_void, _flags: u32) {}

/// `SetStagingBufferSize`: the most compressed bytes in flight at once,
/// never below Ravana's floor.
extern "system" fn set_staging_buffer_size(_this: *mut c_void, size: u32) -> i32 {
    engine::set_staging(u64::from(size));
    S_OK
}

/// `GetStats`: 0x100 bytes of counters, all zero.
///
/// # Safety
///
/// `out` is null or room for 0x100 bytes.
unsafe extern "system" fn get_stats(_this: *mut c_void, out: *mut [u8; 0x100]) {
    if !out.is_null() {
        unsafe { out.write_unaligned([0; 0x100]) };
    }
}

/// `IDStorageFileX::Close`: reads already running hold the file, so its
/// handle closes with the last reference.
extern "system" fn close_file(_this: *mut c_void) {}

/// `IDStorageFileX::GetHandle`: a new handle the game closes itself.
///
/// # Safety
///
/// `this` is a file object of Ravana's.
unsafe extern "system" fn file_handle(this: *mut c_void) -> HANDLE {
    let file = unsafe { Shared::<FileState>::state(this) };
    file.file
        .duplicate()
        .unwrap_or(HANDLE(-1_isize as *mut c_void))
}

/// `IsComplete`: whether the requests before entry `index` have finished.
///
/// # Safety
///
/// `this` is a status array of Ravana's.
unsafe extern "system" fn is_complete(this: *mut c_void, index: u32) -> bool {
    let result = unsafe { status_result(this, index) };
    result != E_PENDING
}

/// `GetHResult`: pending, the first failure, or success.
///
/// # Safety
///
/// `this` is a status array of Ravana's.
unsafe extern "system" fn status_result(this: *mut c_void, index: u32) -> i32 {
    let array = unsafe { Shared::<StatusArray>::state(this) };
    array
        .entries
        .get(usize::try_from(index).unwrap_or(usize::MAX))
        .map_or(E_INVALIDARG, |entry| entry.load(Ordering::Acquire))
}

/// The engine's queue behind a queue object.
///
/// # Safety
///
/// `this` is a queue object of Ravana's.
unsafe fn lane(this: *mut c_void) -> u64 {
    unsafe { Shared::<QueueState>::state(this) }.lane
}

/// `EnqueueRequest`.
///
/// # Safety
///
/// `this` is a queue object of Ravana's; `request` is null or a request.
unsafe extern "system" fn enqueue_request(this: *mut c_void, request: *const Request) {
    if request.is_null() {
        return;
    }
    let request = unsafe { request.read_unaligned() };
    engine::enqueue(unsafe { lane(this) }, Command::Read(request));
}

/// `EnqueueStatus`: the entry reads as pending from now on.
///
/// # Safety
///
/// `this` is a queue object of Ravana's; `array` is null or a status array
/// of Ravana's.
unsafe extern "system" fn enqueue_status(this: *mut c_void, array: *mut c_void, index: u32) {
    if array.is_null() {
        return;
    }
    unsafe { Shared::<StatusArray>::state(array) }.finish(index, E_PENDING);
    unsafe { com::add_ref::<StatusArray>(array) };
    let command = Command::Status {
        array: array.addr(),
        index,
    };
    engine::enqueue(unsafe { lane(this) }, command);
}

/// `EnqueueSignal`: the fence is signalled once every request enqueued
/// before it has finished.
///
/// # Safety
///
/// `this` is a queue object of Ravana's; `fence` is null or a fence.
unsafe extern "system" fn enqueue_signal(this: *mut c_void, fence: *mut c_void, value: u64) {
    if fence.is_null() {
        return;
    }
    engine::add_ref_object(fence.addr());
    let command = Command::Signal {
        fence: fence.addr(),
        value,
    };
    engine::enqueue(unsafe { lane(this) }, command);
}

/// `EnqueueSetEvent`: the event is set once every request enqueued before
/// it has finished.
///
/// # Safety
///
/// `this` is a queue object of Ravana's.
unsafe extern "system" fn enqueue_set_event(this: *mut c_void, event: HANDLE) {
    if event.0.is_null() {
        return;
    }
    engine::enqueue(unsafe { lane(this) }, Command::Event(event.0.addr()));
}

/// `Submit`: where the game's page lists have become valid.
///
/// # Safety
///
/// `this` is a queue object of Ravana's.
unsafe extern "system" fn submit(this: *mut c_void) {
    engine::submit(unsafe { lane(this) });
}

/// `CancelRequestsWithTag`: requests run to completion as usual.
extern "system" fn cancel_with_tag(_this: *mut c_void, _mask: u64, _value: u64) {}

/// `Close`: what was not started never completes.
///
/// # Safety
///
/// `this` is a queue object of Ravana's.
unsafe extern "system" fn close(this: *mut c_void) {
    engine::close(unsafe { lane(this) });
}

/// `GetErrorEvent`: set while failures wait to be retrieved.
///
/// # Safety
///
/// `this` is a queue object of Ravana's.
unsafe extern "system" fn error_event(this: *mut c_void) -> HANDLE {
    HANDLE(engine::error_event(unsafe { lane(this) }) as *mut c_void)
}

/// `RetrieveErrorRecord`: the failures since the last call (a 32-bit count,
/// then the first one's result at 8 and its command kind at 12: -1 for
/// none, 0 for a request); the error event is reset.
///
/// # Safety
///
/// `this` is a queue object of Ravana's; `record` is null or room for the
/// record.
unsafe extern "system" fn error_record(this: *mut c_void, record: *mut u8) {
    if record.is_null() {
        return;
    }
    let (count, first) = engine::take_errors(unsafe { lane(this) });
    let mut head = [0_u8; 16];
    head[0..4].copy_from_slice(&count.to_le_bytes());
    head[8..12].copy_from_slice(&first.to_le_bytes());
    let kind: i32 = if count == 0 { -1 } else { 0 };
    head[12..16].copy_from_slice(&kind.to_le_bytes());
    unsafe { record.copy_from_nonoverlapping(head.as_ptr(), head.len()) };
}

/// Writes a queue's description of `length` bytes, then its free slots and
/// the commands left before it submits itself.
///
/// # Safety
///
/// `this` is a queue object of Ravana's; `out` is null or room for
/// `length + 4` bytes.
unsafe fn write_info(this: *mut c_void, out: *mut u8, length: usize) {
    if out.is_null() {
        return;
    }
    let queue = unsafe { Shared::<QueueState>::state(this) };
    let (empty, until) = engine::room(queue.lane);
    let description = std::ptr::from_ref(&queue.description).cast::<u8>();
    unsafe { out.copy_from_nonoverlapping(description, length) };
    let counts = [empty.to_le_bytes(), until.to_le_bytes()].concat();
    let after = out.wrapping_add(length);
    unsafe { after.copy_from_nonoverlapping(counts.as_ptr(), counts.len()) };
}

/// `Query`: `DSTORAGE_QUEUE_INFO`.
///
/// # Safety
///
/// `this` is a queue object of Ravana's; `out` is null or room for it.
unsafe extern "system" fn query(this: *mut c_void, out: *mut u8) {
    unsafe { write_info(this, out, SHORT_DESCRIPTION) };
}

/// `Query1`: `DSTORAGE_QUEUE_INFO1`.
///
/// # Safety
///
/// `this` is a queue object of Ravana's; `out` is null or room for it.
unsafe extern "system" fn query1(this: *mut c_void, out: *mut u8) {
    unsafe { write_info(this, out, size_of::<QueueDescription>()) };
}

/// The NUL-terminated string at `name`, for the log.
///
/// # Safety
///
/// `name` is null or NUL-terminated.
unsafe fn text(name: *const c_char) -> String {
    if name.is_null() {
        return String::new();
    }
    unsafe { CStr::from_ptr(name) }
        .to_string_lossy()
        .into_owned()
}

#[cfg(test)]
mod tests {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;

    use super::{FACTORIES, QueueDescription, get_factory};
    use crate::com::E_PENDING;

    /// The factory's `OpenFile`.
    type Open =
        unsafe extern "system" fn(*mut c_void, *const u16, *const c_void, *mut *mut c_void) -> i32;
    /// The factory's `CreateStatusArray`.
    type Status = unsafe extern "system" fn(
        *mut c_void,
        u32,
        *const i8,
        *const c_void,
        *mut *mut c_void,
    ) -> i32;
    /// The factory's `CreateQueue1`.
    type Queue = unsafe extern "system" fn(
        *mut c_void,
        *const QueueDescription,
        *const c_void,
        *mut *mut c_void,
    ) -> i32;
    /// A queue's `EnqueueRequest`.
    type Enqueue = unsafe extern "system" fn(*mut c_void, *const super::Request);
    /// A queue's `EnqueueStatus`.
    type EnqueueStatus = unsafe extern "system" fn(*mut c_void, *mut c_void, u32);
    /// A queue's `Submit`.
    type Submit = unsafe extern "system" fn(*mut c_void);
    /// A status array's `GetHResult`.
    type Result = unsafe extern "system" fn(*mut c_void, u32) -> i32;
    /// `Release` of any object.
    type Release = unsafe extern "system" fn(*mut c_void) -> u32;

    /// A method of the COM object at `object`.
    fn method(object: *mut c_void, slot: usize) -> usize {
        let table = unsafe { object.cast::<*const usize>().read() };
        let entry = table.wrapping_add(slot);
        unsafe { entry.read() }
    }

    /// The game's path: a file read through a queue lands in memory, and
    /// the status entry completes after it.
    #[test]
    fn reads_a_file_through_a_queue() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("pack.bin");
        let bytes: Vec<u8> = (0..4096_u32).map(|value| (value % 251) as u8).collect();
        std::fs::write(&path, &bytes).unwrap();
        let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
        wide.push(0);

        let mut factory: *mut c_void = std::ptr::null_mut();
        let id = FACTORIES[0];
        assert_eq!(unsafe { get_factory(&raw const id, &raw mut factory) }, 0);
        let open: Open = unsafe { std::mem::transmute(method(factory, 4)) };
        let make_status: Status = unsafe { std::mem::transmute(method(factory, 5)) };
        let make_queue: Queue = unsafe { std::mem::transmute(method(factory, 10)) };
        let mut file = std::ptr::null_mut();
        assert_eq!(
            unsafe { open(factory, wide.as_ptr(), std::ptr::null(), &raw mut file) },
            0
        );
        let mut status = std::ptr::null_mut();
        assert_eq!(
            unsafe {
                make_status(
                    factory,
                    2,
                    std::ptr::null(),
                    std::ptr::null(),
                    &raw mut status,
                )
            },
            0
        );
        let description = QueueDescription {
            source_type: 0,
            capacity: 64,
            priority: 0,
            name: std::ptr::null(),
            options: 0,
        };
        let mut queue = std::ptr::null_mut();
        assert_eq!(
            unsafe {
                make_queue(
                    factory,
                    &raw const description,
                    std::ptr::null(),
                    &raw mut queue,
                )
            },
            0
        );

        let mut out = vec![0_u8; 1000];
        let request = super::Request {
            options: 0,
            destination: out.as_mut_ptr().cast(),
            page_offset: 0,
            destination_size: 1000,
            source: file,
            offset: 96,
            source_size: 1000,
            intermediate_size: 0,
            tag: 0,
            name: std::ptr::null(),
        };
        let enqueue: Enqueue = unsafe { std::mem::transmute(method(queue, 3)) };
        let enqueue_status: EnqueueStatus = unsafe { std::mem::transmute(method(queue, 4)) };
        let submit: Submit = unsafe { std::mem::transmute(method(queue, 6)) };
        let result: Result = unsafe { std::mem::transmute(method(status, 4)) };
        unsafe { enqueue(queue, &raw const request) };
        unsafe { enqueue_status(queue, status, 0) };
        assert_eq!(unsafe { result(status, 0) }, E_PENDING);
        unsafe { submit(queue) };
        let started = std::time::Instant::now();
        while unsafe { result(status, 0) } == E_PENDING {
            assert!(started.elapsed().as_secs() < 10, "the read never completed");
            std::thread::yield_now();
        }
        assert_eq!(unsafe { result(status, 0) }, 0);
        assert_eq!(&out[..], &bytes[96..1096]);
        let release_queue: Release = unsafe { std::mem::transmute(method(queue, 2)) };
        let release_status: Release = unsafe { std::mem::transmute(method(status, 2)) };
        let release_file: Release = unsafe { std::mem::transmute(method(file, 2)) };
        unsafe { release_queue(queue) };
        unsafe { release_status(status) };
        unsafe { release_file(file) };
    }
}
