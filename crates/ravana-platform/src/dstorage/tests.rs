use std::ffi::c_void;
use std::path::Path;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::HANDLE;
use zlib_rs::{DeflateConfig, compress_bound, compress_slice};

use super::execute::{self, END_OF_FILE, INVALID_DATA};
use super::hold::FileHold;
use super::read::{Mode, Reader};
use super::request::{MEMORY_SOURCE, PAGE_DESTINATION, Request, ZLIB};
use super::scheduler::{Command, Job, Mark, State};
use super::{
    FACTORIES, FileState, QueueDescription, STATUS_TABLE, StatusArray, get_factory, tables,
};
use crate::com::{E_INVALIDARG, E_NOINTERFACE, E_NOTIMPL, E_PENDING, S_OK, Shared};
use crate::testing::{serial, wide};
use ravana_graphics::resource::tokens::{self, Count, Destination, Kind, Range};

/// The 88-byte BC4 BCPack stream of two blocks, packed for the test
/// tables.
const PACKED_BC4: [u8; 88] = [
    0, 0, 0, 0, 0, 0, 0, 0, 5, 5, 5, 5, 4, 4, 4, 4, 1, 1, 1, 1, 16, 16, 16, 16, 2, 1, 0, 0, 0, 0,
    0, 0, 0, 0, 20, 5, 32, 104, 176, 248, 3, 3, 2, 2, 36, 36, 36, 36, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 4, 4, 4, 4, 16, 16, 16, 16, 0, 0, 0, 0, 32, 104, 176, 248, 36, 36, 36, 36, 0, 0, 0, 0, 0,
    0, 0, 0,
];

/// The two BC4 blocks the stream unpacks to.
const BC4_BLOCKS: [u8; 16] = [
    138, 125, 208, 88, 63, 208, 88, 63, 139, 126, 26, 235, 7, 26, 235, 7,
];

/// A table file of uniform models, rank tables that pass residuals
/// through and no BC7 control words: model group g has buckets below
/// g + 2 each of frequency 2^(15 - g).
fn table_bytes() -> Vec<u8> {
    let mut bytes = Vec::new();
    for model in 0..128_u32 {
        let group = model / 16;
        for bucket in 0..9 {
            let frequency: u16 = if bucket < group + 2 {
                1 << (15 - group)
            } else {
                0
            };
            bytes.extend(frequency.to_le_bytes());
        }
    }
    let pairs: Vec<u8> = (0..64_u8)
        .map(|value| (value & 7) | (value >> 3 & 7) << 4)
        .collect();
    bytes.extend(0..=255_u8);
    bytes.extend(&pairs);
    bytes.extend(0..=255_u8);
    bytes.extend(&pairs);
    bytes.extend(&pairs);
    bytes.extend([0_u8; 1024]);
    bytes.resize(ravana_formats::bcpack::TABLES_BYTES, 0);
    bytes
}

/// Points the tables at a folder holding the test table file, once.
fn test_tables() {
    static FOLDER: OnceLock<tempfile::TempDir> = OnceLock::new();
    let folder = FOLDER.get_or_init(|| {
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(
            folder.path().join(ravana_formats::bcpack::TABLES_FILE),
            table_bytes(),
        )
        .unwrap();
        folder
    });
    tables::set_folder(folder.path());
}

/// `pattern(i)` for `count` bytes.
fn pattern(count: usize) -> Vec<u8> {
    (0..count)
        .map(|at| u8::try_from((at * 7 + at / 251) % 256).unwrap())
        .collect()
}

/// The zlib stream of `bytes`.
fn zlib(bytes: &[u8]) -> Vec<u8> {
    let mut out = vec![0_u8; compress_bound(bytes.len())];
    let (packed, code) = compress_slice(&mut out, bytes, DeflateConfig::default());
    assert_eq!(code, zlib_rs::ReturnCode::Ok);
    packed.to_vec()
}

/// A request with no options from nowhere to nowhere.
fn request() -> Request {
    Request {
        options: 0,
        destination: std::ptr::null_mut(),
        page_offset: 0,
        destination_size: 0,
        source: std::ptr::null(),
        offset: 0,
        source_size: 0,
        intermediate_size: 0,
        tag: 0,
        name: std::ptr::null(),
    }
}

/// A request reading `size` bytes of memory at `source` into `out`.
fn from_memory(source: &[u8], out: &mut [u8]) -> Request {
    Request {
        options: MEMORY_SOURCE,
        destination: out.as_mut_ptr().cast(),
        destination_size: u32::try_from(out.len()).unwrap(),
        source: source.as_ptr().cast(),
        source_size: u32::try_from(source.len()).unwrap(),
        ..request()
    }
}

/// The method at `slot` of the COM object at `object`.
fn method(object: *mut c_void, slot: usize) -> usize {
    let table = unsafe { object.cast::<*const usize>().read() };
    let entry = table.wrapping_add(slot);
    unsafe { entry.read() }
}

/// The objects a test drives through the methods the game calls.
pub(super) struct Game {
    /// The factory.
    factory: *mut c_void,
}

impl Game {
    /// The factory, by the interface id the game asks for.
    pub(super) fn new() -> Self {
        let mut factory = std::ptr::null_mut();
        let id = FACTORIES[0];
        assert_eq!(
            unsafe { get_factory(&raw const id, &raw mut factory) },
            S_OK
        );
        Self { factory }
    }

    /// Opens `path` as a file object.
    pub(super) fn open(&self, path: &Path) -> *mut c_void {
        let open = unsafe {
            std::mem::transmute::<
                usize,
                unsafe extern "system" fn(
                    *mut c_void,
                    *const u16,
                    *const c_void,
                    *mut *mut c_void,
                ) -> i32,
            >(method(self.factory, 4))
        };
        let name = wide(&path.to_string_lossy());
        let mut file = std::ptr::null_mut();
        assert_eq!(
            unsafe { open(self.factory, name.as_ptr(), std::ptr::null(), &raw mut file) },
            S_OK
        );
        file
    }

    /// A status array of `capacity` entries.
    pub(super) fn statuses(&self, capacity: u32) -> *mut c_void {
        let make = unsafe {
            std::mem::transmute::<
                usize,
                unsafe extern "system" fn(
                    *mut c_void,
                    u32,
                    *const i8,
                    *const c_void,
                    *mut *mut c_void,
                ) -> i32,
            >(method(self.factory, 5))
        };
        let mut array = std::ptr::null_mut();
        assert_eq!(
            unsafe {
                make(
                    self.factory,
                    capacity,
                    std::ptr::null(),
                    std::ptr::null(),
                    &raw mut array,
                )
            },
            S_OK
        );
        array
    }

    /// A queue of `capacity` and `priority`.
    pub(super) fn queue(&self, capacity: u16, priority: i8) -> *mut c_void {
        let make = unsafe {
            std::mem::transmute::<
                usize,
                unsafe extern "system" fn(
                    *mut c_void,
                    *const QueueDescription,
                    *const c_void,
                    *mut *mut c_void,
                ) -> i32,
            >(method(self.factory, 10))
        };
        let description = QueueDescription {
            source_type: 0,
            capacity,
            priority,
            name: std::ptr::null(),
            options: 1,
        };
        let mut queue = std::ptr::null_mut();
        assert_eq!(
            unsafe {
                make(
                    self.factory,
                    &raw const description,
                    std::ptr::null(),
                    &raw mut queue,
                )
            },
            S_OK
        );
        queue
    }
}

/// Enqueues `request` on `queue`.
pub(super) fn enqueue(queue: *mut c_void, request: &Request) {
    let call = unsafe {
        std::mem::transmute::<usize, unsafe extern "system" fn(*mut c_void, *const Request)>(
            method(queue, 3),
        )
    };
    unsafe { call(queue, std::ptr::from_ref(request)) };
}

/// Enqueues status entry `index` of `array` on `queue`.
pub(super) fn enqueue_status(queue: *mut c_void, array: *mut c_void, index: u32) {
    let call = unsafe {
        std::mem::transmute::<usize, unsafe extern "system" fn(*mut c_void, *mut c_void, u32)>(
            method(queue, 4),
        )
    };
    unsafe { call(queue, array, index) };
}

/// Submits `queue`.
pub(super) fn submit(queue: *mut c_void) {
    let call = unsafe {
        std::mem::transmute::<usize, unsafe extern "system" fn(*mut c_void)>(method(queue, 6))
    };
    unsafe { call(queue) };
}

/// Closes `queue`, as the game does.
pub(super) fn close(queue: *mut c_void) {
    let call = unsafe {
        std::mem::transmute::<usize, unsafe extern "system" fn(*mut c_void)>(method(queue, 8))
    };
    unsafe { call(queue) };
}

/// Lets go of a COM object.
pub(super) fn release(object: *mut c_void) {
    let call = unsafe {
        std::mem::transmute::<usize, unsafe extern "system" fn(*mut c_void) -> u32>(method(
            object, 2,
        ))
    };
    unsafe { call(object) };
}

/// The result in entry `index` of `array`.
fn result(array: *mut c_void, index: u32) -> i32 {
    let call = unsafe {
        std::mem::transmute::<usize, unsafe extern "system" fn(*mut c_void, u32) -> i32>(method(
            array, 4,
        ))
    };
    unsafe { call(array, index) }
}

/// Whether entry `index` of `array` is done.
fn complete(array: *mut c_void, index: u32) -> bool {
    let call = unsafe {
        std::mem::transmute::<usize, unsafe extern "system" fn(*mut c_void, u32) -> bool>(method(
            array, 3,
        ))
    };
    unsafe { call(array, index) }
}

/// Waits for entry `index` of `array` and gives its result.
pub(super) fn wait(array: *mut c_void, index: u32) -> i32 {
    let began = Instant::now();
    while !complete(array, index) {
        assert!(
            began.elapsed() < Duration::from_secs(20),
            "entry {index} never completed"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
    result(array, index)
}

/// A file of `bytes` in a fresh folder.
pub(super) fn file_of(bytes: &[u8]) -> (tempfile::TempDir, std::path::PathBuf) {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("pack.bin");
    std::fs::write(&path, bytes).unwrap();
    (folder, path)
}

/// Case 8.10.1: the request's and the queue description's layouts.
#[test]
fn layouts() {
    assert_eq!(size_of::<Request>(), 0x48);
    assert_eq!(std::mem::offset_of!(Request, destination_size), 0x18);
    assert_eq!(std::mem::offset_of!(Request, source), 0x20);
    assert_eq!(std::mem::offset_of!(Request, source_size), 0x30);
    assert_eq!(std::mem::offset_of!(Request, name), 0x40);
    assert_eq!(std::mem::offset_of!(QueueDescription, options), 0x18);
}

/// Cases 8.10.2 and 8.10.3: a raw read and a zlib read of a file, a status
/// pending until submitted and `S_OK` after; a zlib memory source.
#[test]
fn reads_raw_and_zlib() {
    let _serial = serial();
    let data = pattern(300_000);
    let packed = zlib(&data);
    let (_folder, path) = file_of(&[data.clone(), packed.clone()].concat());
    let game = Game::new();
    let file = game.open(&path);
    let array = game.statuses(1);
    let queue = game.queue(64, 0);
    let mut raw = vec![0_u8; 1000];
    let mut inflated = vec![0_u8; 300_000];
    enqueue(
        queue,
        &Request {
            destination: raw.as_mut_ptr().cast(),
            destination_size: 1000,
            source: file,
            offset: 5000,
            source_size: 1000,
            ..request()
        },
    );
    enqueue(
        queue,
        &Request {
            options: ZLIB,
            destination: inflated.as_mut_ptr().cast(),
            destination_size: 300_000,
            source: file,
            offset: 300_000,
            source_size: u32::try_from(packed.len()).unwrap(),
            ..request()
        },
    );
    enqueue_status(queue, array, 0);
    std::thread::sleep(Duration::from_millis(20));
    assert_eq!(result(array, 0), E_PENDING);
    submit(queue);
    assert_eq!(wait(array, 0), S_OK);
    assert_eq!(&raw[..], &data[5000..6000]);
    assert_eq!(inflated, data);
    let memory = zlib(&data[..70_000]);
    let mut out = vec![0_u8; 70_000];
    let mut memory_request = from_memory(&memory, &mut out);
    memory_request.options |= ZLIB;
    assert_eq!(execute::execute(&memory_request, tables::tables), Ok(()));
    assert_eq!(&out[..], &data[..70_000]);
    close(queue);
    for object in [queue, array, file] {
        release(object);
    }
}

/// The references the file object at `file` holds now.
fn references(file: *mut c_void) -> u32 {
    let held = unsafe { crate::com::add_ref::<FileState>(file) };
    let _ = unsafe { crate::com::release::<FileState>(file) };
    held - 1
}

/// A read held takes a reference to its file object and lets it go when
/// dropped; one from memory, or with the switch off, takes none. A read
/// queued from a file the game lets go of before the queue is submitted
/// still reads it whole, the hold keeping the file open until it ran.
#[test]
fn queued_reads_hold_their_file() {
    let _serial = serial();
    let data = pattern(64 << 10);
    let (_folder, path) = file_of(&data);
    let game = Game::new();
    let file = game.open(&path);
    let mut out = vec![0_u8; 4096];
    let read = Request {
        destination: out.as_mut_ptr().cast(),
        destination_size: 4096,
        source: file,
        offset: 8192,
        source_size: 4096,
        ..request()
    };
    assert_eq!(references(file), 1);
    let hold = FileHold::taken(&read, true);
    assert!(hold.holds());
    assert_eq!(references(file), 2);
    drop(hold);
    assert_eq!(references(file), 1);
    assert!(!FileHold::taken(&read, false).holds());
    let mut copied = vec![0_u8; 16];
    assert!(!FileHold::taken(&from_memory(&data[..16], &mut copied), true).holds());
    assert_eq!(references(file), 1);
    let array = game.statuses(1);
    let queue = game.queue(16, 0);
    enqueue(queue, &read);
    enqueue_status(queue, array, 0);
    release(file);
    submit(queue);
    assert_eq!(wait(array, 0), S_OK);
    assert_eq!(&out[..], &data[8192..8192 + 4096]);
    close(queue);
    for object in [queue, array] {
        release(object);
    }
}

/// Case 8.10.4: each status takes the first failure in queue order since
/// the one before; a BCPack request with no source fails to decode.
#[test]
fn statuses_take_the_first_failure() {
    let _serial = serial();
    test_tables();
    let data = pattern(4096);
    let (_folder, path) = file_of(&data);
    let game = Game::new();
    let file = game.open(&path);
    let array = game.statuses(3);
    let queue = game.queue(64, 0);
    let mut buffers = vec![vec![0_u8; 16]; 4];
    let read = |out: &mut Vec<u8>, offset: u64, options: u64| Request {
        options,
        destination: out.as_mut_ptr().cast(),
        destination_size: 16,
        source: file,
        offset,
        source_size: 16,
        ..request()
    };
    let past_end = read(&mut buffers[0], 4090, 0);
    let not_zlib = read(&mut buffers[1], 0, ZLIB);
    let first = read(&mut buffers[2], 100, 0);
    let second = read(&mut buffers[3], 200, 0);
    enqueue(queue, &past_end);
    enqueue(queue, &not_zlib);
    enqueue_status(queue, array, 0);
    enqueue(queue, &first);
    enqueue(queue, &second);
    enqueue_status(queue, array, 1);
    submit(queue);
    let mut blocks = [0_u8; 16];
    enqueue(
        queue,
        &Request {
            options: 7 << 1,
            destination: blocks.as_mut_ptr().cast(),
            destination_size: 16,
            source: file,
            source_size: 0,
            ..request()
        },
    );
    enqueue_status(queue, array, 2);
    submit(queue);
    assert_eq!(wait(array, 2), INVALID_DATA);
    assert_eq!(wait(array, 0), END_OF_FILE);
    assert_eq!(wait(array, 1), S_OK);
    assert_eq!(&buffers[2][..], &data[100..116]);
    assert_eq!(&buffers[3][..], &data[200..216]);
    close(queue);
    for object in [queue, array, file] {
        release(object);
    }
}

/// Cases 8.10.13 and 8.10.14: a zlib stream of BC4 BCPack data from memory
/// and the BCPack data alone from a file unpack into the same blocks.
#[test]
fn bcpack_unpacks() {
    let _serial = serial();
    test_tables();
    let packed = zlib(&PACKED_BC4);
    let mut blocks = [0_u8; 16];
    let mut packed_request = from_memory(&packed, &mut blocks);
    packed_request.options |= ZLIB | (4 << 1);
    packed_request.intermediate_size = 88;
    assert_eq!(execute::execute(&packed_request, tables::tables), Ok(()));
    assert_eq!(blocks, BC4_BLOCKS);
    let (_folder, path) = file_of(&[vec![0xEE; 100], PACKED_BC4.to_vec()].concat());
    let game = Game::new();
    let file = game.open(&path);
    let mut again = [0_u8; 16];
    let from_file = Request {
        options: 4 << 1,
        destination: again.as_mut_ptr().cast(),
        destination_size: 16,
        source: file,
        offset: 100,
        source_size: 88,
        ..request()
    };
    assert_eq!(execute::execute(&from_file, tables::tables), Ok(()));
    assert_eq!(again, BC4_BLOCKS);
    release(file);
}

/// Case 8.10.6: a queue full of commands it was not given to run submits
/// itself.
#[test]
fn queues_full_of_requests_submit_unasked() {
    let _serial = serial();
    let data = pattern(4096);
    let (_folder, path) = file_of(&data);
    let game = Game::new();
    let file = game.open(&path);
    let array = game.statuses(1);
    let queue = game.queue(4, 0);
    let mut buffers = vec![vec![0_u8; 32]; 4];
    let requests: Vec<Request> = buffers
        .iter_mut()
        .enumerate()
        .map(|(index, out)| Request {
            destination: out.as_mut_ptr().cast(),
            destination_size: 32,
            source: file,
            offset: u64::try_from(index * 100).unwrap(),
            source_size: 32,
            ..request()
        })
        .collect();
    enqueue(queue, &requests[0]);
    enqueue(queue, &requests[1]);
    enqueue_status(queue, array, 0);
    std::thread::sleep(Duration::from_millis(20));
    assert_eq!(result(array, 0), E_PENDING);
    enqueue(queue, &requests[2]);
    enqueue(queue, &requests[3]);
    assert_eq!(wait(array, 0), S_OK);
    assert_eq!(&buffers[0][..], &data[..32]);
    assert_eq!(&buffers[1][..], &data[100..132]);
    submit(queue);
    close(queue);
    for object in [queue, array, file] {
        release(object);
    }
}

/// Case 8.10.15: a closed queue's commands never run: its status stays
/// pending and the destination untouched.
#[test]
fn a_closed_queue_runs_nothing() {
    let _serial = serial();
    let data = pattern(4096);
    let (_folder, path) = file_of(&data);
    let game = Game::new();
    let file = game.open(&path);
    let array = game.statuses(1);
    let queue = game.queue(16, 0);
    let mut out = vec![0x11_u8; 64];
    enqueue(
        queue,
        &Request {
            destination: out.as_mut_ptr().cast(),
            destination_size: 64,
            source: file,
            source_size: 64,
            ..request()
        },
    );
    enqueue_status(queue, array, 0);
    close(queue);
    submit(queue);
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(result(array, 0), E_PENDING);
    assert!(out.iter().all(|&byte| byte == 0x11));
    for object in [queue, array, file] {
        release(object);
    }
}

/// A read job of `source` bytes with `options`, for the scheduler's own
/// tests: a file source that is no file, never run.
fn job_request(options: u64, source: u32, destination: u32) -> Request {
    Request {
        options,
        destination: std::ptr::without_provenance_mut(0x1000),
        destination_size: destination,
        source: std::ptr::without_provenance(0x2000),
        source_size: source,
        ..request()
    }
}

/// Case 8.10.10: two high lanes and a normal one, all submitted: of 330
/// starts the high class takes 300, its lanes within one of each other,
/// and the normal one 30.
#[test]
fn priority_classes_share_by_weight() {
    let mut state = State::new();
    let lanes = [
        state.open(1024, 0),
        state.open(1024, 1),
        state.open(1024, 2),
    ];
    let mut out = Vec::new();
    for &lane in &lanes {
        for _ in 0..400 {
            let added = state.add(
                lane,
                Command::Read(
                    job_request(0, 4096, 4096),
                    0,
                    Destination::Title,
                    FileHold::NONE,
                ),
                &mut out,
            );
            assert!(matches!(added, Ok(true)));
        }
        state.submit(lane, &mut out);
    }
    let mut starts = [0_u32; 3];
    for _ in 0..330 {
        let job = state.pick().unwrap();
        starts[usize::try_from(job.lane).unwrap() - usize::try_from(lanes[0]).unwrap()] += 1;
    }
    assert_eq!(starts[0], 30);
    assert_eq!(starts[1] + starts[2], 300);
    assert!(starts[1].abs_diff(starts[2]) <= 1);
}

/// Case 8.10.11: a staging limit of 100 lets one buffered read of 60 run,
/// refuses the next until it finishes, never holds back a raw read, and
/// lets a read larger than the limit start once nothing is held.
#[test]
fn staging_bounds_buffered_reads() {
    let mut state = State::new();
    state.set_limit(100);
    let lane = state.open(64, 0);
    let mut out = Vec::new();
    for request in [
        job_request(ZLIB, 60, 1000),
        job_request(ZLIB, 60, 1000),
        job_request(0, 1000, 1000),
    ] {
        state
            .add(
                lane,
                Command::Read(request, 0, Destination::Title, FileHold::NONE),
                &mut out,
            )
            .unwrap();
    }
    state.submit(lane, &mut out);
    let first = state.pick().unwrap();
    assert_eq!(first.staging, 60);
    assert!(state.pick().is_none());
    assert_eq!(state.refusals, 1);
    assert!(state.finish(&first, Ok(()), &mut out));
    let second = state.pick().unwrap();
    let raw = state.pick().unwrap();
    assert_eq!((second.staging, raw.staging), (60, 0));
    state
        .add(
            lane,
            Command::Read(
                job_request(ZLIB, 500, 1000),
                0,
                Destination::Title,
                FileHold::NONE,
            ),
            &mut out,
        )
        .unwrap();
    state.submit(lane, &mut out);
    assert!(state.pick().is_none());
    state.finish(&second, Ok(()), &mut out);
    state.finish(&raw, Ok(()), &mut out);
    assert_eq!(state.pick().unwrap().staging, 500);
}

/// A read writes its destination's range from its enqueue until it
/// finishes, not yet submitted, waiting or running; a read into pages
/// writes no range.
#[test]
fn reads_write_their_destination_until_done() {
    let mut state = State::new();
    let lane = state.open(64, 0);
    let mut out = Vec::new();
    let pages = Request {
        destination: std::ptr::without_provenance_mut(0x10_0000),
        ..job_request(PAGE_DESTINATION, 4096, 0x1_0000)
    };
    for request in [job_request(0, 4096, 0x2000), pages] {
        state
            .add(
                lane,
                Command::Read(request, 0, Destination::Title, FileHold::NONE),
                &mut out,
            )
            .unwrap();
    }
    assert!(state.writes(0x2000, 0x1000));
    assert!(!state.writes(0x3000, 0x1000));
    assert!(!state.writes(0x10_0000, 0x1000));
    state.submit(lane, &mut out);
    assert!(state.writes(0xFFF, 2));
    let first = state.pick().unwrap();
    assert!(state.writes(0x1000, 1));
    state.finish(&first, Ok(()), &mut out);
    assert!(!state.writes(0x1000, 0x2000));
}

/// Case 8.10.12: statuses wait for every read before them, however the
/// reads finish, and take the first failure before them.
#[test]
fn statuses_complete_in_queue_order() {
    let mut state = State::new();
    let lane = state.open(64, 0);
    let array = Shared::create(&STATUS_TABLE, StatusArray::new(2));
    let status = unsafe { Shared::<StatusArray>::state(array) };
    status.set(0, E_PENDING);
    status.set(1, E_PENDING);
    let mut out = Vec::new();
    let read = || {
        Command::Read(
            job_request(0, 16, 16),
            0,
            Destination::Title,
            FileHold::NONE,
        )
    };
    let mark = |index| {
        Command::Mark(Mark::Status {
            array: array.addr(),
            index,
            enqueued: 0,
        })
    };
    for command in [read(), read(), mark(0), read(), mark(1)] {
        state.add(lane, command, &mut out).unwrap();
    }
    state.submit(lane, &mut out);
    let jobs: Vec<Job> = (0..3).map(|_| state.pick().unwrap()).collect();
    state.finish(&jobs[2], Ok(()), &mut out);
    state.finish(&jobs[0], Ok(()), &mut out);
    assert_eq!((status.result(0), status.result(1)), (E_PENDING, E_PENDING));
    state.finish(&jobs[1], Err(INVALID_DATA), &mut out);
    assert_eq!((status.result(0), status.result(1)), (INVALID_DATA, S_OK));
    drop(out);
    let _ = unsafe { crate::com::release::<StatusArray>(array) };
}

/// The line a second's standing follows a command through every place a
/// load waits in: enqueued and not submitted, submitted and not started,
/// running, and a mark submitted behind a read not done, each place
/// counted with its oldest's age, until nothing stands once the read
/// finishes and the mark is written; a queue that holds nothing is not
/// counted.
#[test]
fn standing_follows_commands_through_each_place() {
    let mut state = State::new();
    let lane = state.open(64, 0);
    let _idle = state.open(64, 0);
    let mut out = Vec::new();
    let began = Instant::now();
    assert!(state.standing(began).idle());
    for command in [
        Command::Read(
            job_request(ZLIB, 40, 4096),
            0,
            Destination::Title,
            FileHold::NONE,
        ),
        Command::Mark(Mark::Event(0)),
    ] {
        state.add(lane, command, &mut out).unwrap();
    }
    let unsubmitted = state.standing(Instant::now() + Duration::from_millis(250));
    assert_eq!(
        (
            unsubmitted.unsubmitted,
            unsubmitted.waiting,
            unsubmitted.queues
        ),
        (2, 0, 1)
    );
    assert!(unsubmitted.oldest_ms[0] >= 250);
    assert_eq!(unsubmitted.oldest_ms[1..], [0, 0, 0]);
    state.submit(lane, &mut out);
    let submitted = state.standing(Instant::now() + Duration::from_millis(100));
    assert_eq!(
        (
            submitted.unsubmitted,
            submitted.waiting,
            submitted.running,
            submitted.unwritten
        ),
        (0, 1, 0, 1)
    );
    assert!(submitted.oldest_ms[1] >= 100 && submitted.oldest_ms[3] >= 100);
    assert_eq!(submitted.oldest_ms[0], 0);
    let job = state.pick().unwrap();
    let running = state.standing(Instant::now() + Duration::from_millis(60));
    assert_eq!(
        (
            running.waiting,
            running.running,
            running.unwritten,
            running.staged
        ),
        (0, 1, 1, 40)
    );
    assert!(running.oldest_ms[2] >= 60);
    state.finish(&job, Ok(()), &mut out);
    let done = state.standing(Instant::now());
    assert!(done.idle());
    assert_eq!((done.queues, done.oldest_ms, done.staged), (0, [0; 4], 0));
}

/// The line a second says nothing for a second with nothing counted,
/// refused or standing; says a second with only a command standing, or
/// only starts refused; and gives the workers' busy share in percent of
/// their time in the second, at most 100.
#[test]
fn the_line_a_second_speaks_only_with_work() {
    use super::scheduler::Standing;
    use super::second::{COUNTED, Counted, figures};
    let second = Duration::from_secs(1);
    let quiet = [0_u64; COUNTED];
    assert_eq!(figures(quiet, Standing::default(), 0, 32, second), None);
    let waiting = Standing {
        waiting: 3,
        oldest_ms: [0, 1500, 0, 0],
        ..Standing::default()
    };
    let said = figures(quiet, waiting, 0, 32, second).expect("a read waiting said nothing");
    assert_eq!((said.standing, said.busy_percent), (waiting, 0));
    assert!(figures(quiet, Standing::default(), 2, 32, second).is_some());
    let mut counts = quiet;
    counts[Counted::Done as usize] = 10;
    counts[Counted::BusyNs as usize] = 8_000_000_000;
    let busy = figures(counts, Standing::default(), 0, 32, second).unwrap();
    assert_eq!(busy.busy_percent, 25);
    counts[Counted::BusyNs as usize] = 64_000_000_000;
    assert_eq!(
        figures(counts, Standing::default(), 0, 32, second)
            .unwrap()
            .busy_percent,
        100
    );
    assert_eq!(
        figures(counts, Standing::default(), 0, 0, Duration::ZERO)
            .unwrap()
            .busy_percent,
        100
    );
}

/// Case 8.10.18: inflating takes a stream that ends within the output,
/// and nothing else.
#[test]
fn inflating() {
    let data = pattern(65_537);
    let packed = zlib(&data);
    let mut exact = vec![0_u8; 65_537];
    assert_eq!(execute::inflate(&packed, &mut exact), Ok(65_537));
    assert_eq!(exact, data);
    let mut more = vec![0x77_u8; 65_537 + 32];
    assert_eq!(execute::inflate(&packed, &mut more), Ok(65_537));
    assert_eq!(&more[..65_537], &data[..]);
    assert!(more[65_537..].iter().all(|&byte| byte == 0x77));
    let empty = zlib(&[]);
    assert_eq!(execute::inflate(&empty, &mut []), Ok(0));
    assert_eq!(execute::inflate(&empty, &mut [0; 4]), Ok(0));
    let mut short = vec![0_u8; 65_536];
    assert_eq!(execute::inflate(&packed, &mut short), Err(INVALID_DATA));
    assert_eq!(execute::inflate(&packed, &mut []), Err(INVALID_DATA));
    let mut room = vec![0_u8; 70_000];
    assert_eq!(
        execute::inflate(&packed[..packed.len() - 1], &mut room),
        Err(INVALID_DATA)
    );
    assert_eq!(
        execute::inflate(&packed[..packed.len() / 2], &mut room),
        Err(INVALID_DATA)
    );
    assert_eq!(execute::inflate(&[], &mut room), Err(INVALID_DATA));
    let mut flipped = packed.clone();
    let last = flipped.len() - 1;
    flipped[last] ^= 1;
    assert_eq!(execute::inflate(&flipped, &mut room), Err(INVALID_DATA));
    let mut damaged = packed.clone();
    damaged[10] ^= 0xFF;
    damaged[11] ^= 0xFF;
    assert_eq!(execute::inflate(&damaged, &mut room), Err(INVALID_DATA));
}

/// Case 8.10.9: every read mode reads the same bytes, short at the end
/// of the file and nothing past it.
#[test]
fn read_modes_agree() {
    let data = pattern(300_001);
    let (_folder, path) = file_of(&data);
    for mode in [Mode::One, Mode::Handles, Mode::Overlapped, Mode::Direct] {
        let name = wide(&path.to_string_lossy());
        let handle = unsafe {
            crate::files::calls::create_file_w(
                name.as_ptr(),
                0x8000_0000,
                1,
                std::ptr::null(),
                3,
                0,
                HANDLE::default(),
            )
        };
        assert!(!handle.is_invalid());
        let reader = Reader::with_mode(handle, mode);
        let read_all = |offset: u64, len: usize| -> Vec<u8> {
            let mut out = vec![0_u8; len];
            let mut done = 0;
            while done < len {
                let read = reader
                    .read_at(&mut out[done..], offset + done as u64)
                    .unwrap();
                if read == 0 {
                    break;
                }
                done += read;
            }
            out.truncate(done);
            out
        };
        for (offset, len) in [
            (0, 4096),
            (1, 100),
            (4095, 2),
            (8192, 200_000),
            (12_345, 250_000),
            (299_990, 11),
            (300_000, 1),
        ] {
            let start = usize::try_from(offset).unwrap();
            assert_eq!(
                read_all(offset, len),
                &data[start..start + len],
                "{mode:?} {offset} {len}"
            );
        }
        assert_eq!(read_all(299_999, 16).len(), 2, "{mode:?}");
        assert_eq!(read_all(300_001, 16).len(), 0, "{mode:?}");
        assert_eq!(read_all(400_000, 16).len(), 0, "{mode:?}");
    }
}

/// Case 8.10.19: the factory refuses other interface ids; requests with
/// other options, without a source or destination, or raw ones larger
/// than their destination fail; an entry out of range reads done.
#[test]
fn refusals() {
    let _serial = serial();
    let other = crate::com::Guid::new(1, 2, 3, [4; 8]);
    let mut out = std::ptr::null_mut();
    assert_eq!(
        unsafe { get_factory(&raw const other, &raw mut out) },
        E_NOINTERFACE
    );
    let source = [0_u8; 32];
    let mut destination = [0_u8; 16];
    let mut odd = from_memory(&source[..16], &mut destination);
    odd.options |= 1 << 23;
    assert_eq!(execute::execute(&odd, tables::tables), Err(E_NOTIMPL));
    let nowhere = Request {
        options: MEMORY_SOURCE,
        ..request()
    };
    assert_eq!(
        execute::execute(&nowhere, tables::tables),
        Err(E_INVALIDARG)
    );
    let larger = from_memory(&source, &mut destination);
    assert_eq!(execute::execute(&larger, tables::tables), Err(E_INVALIDARG));
    let game = Game::new();
    let array = game.statuses(1);
    assert!(complete(array, 5));
    assert_eq!(result(array, 5), E_INVALIDARG);
    release(array);
    let _ = PAGE_DESTINATION;
}

/// Case 8.11.10, run when `RAVANA_BCPACK_TABLES` names the real table
/// file and `RAVANA_BCPACK_CASES` a folder of chunks kept outside the
/// repository: every `<name>.bc<n>` unpacks to `<name>.out` byte for byte,
/// and at least one case exists.
#[test]
fn reference_chunks() {
    let (Some(tables), Some(cases)) = (
        std::env::var_os("RAVANA_BCPACK_TABLES"),
        std::env::var_os("RAVANA_BCPACK_CASES"),
    ) else {
        return;
    };
    let tables = ravana_formats::bcpack::Tables::parse(&std::fs::read(tables).unwrap()).unwrap();
    let mut cases_run = 0;
    for entry in std::fs::read_dir(cases).unwrap() {
        let path = entry.unwrap().path();
        let Some(number) = path
            .extension()
            .and_then(|extension| extension.to_str())
            .and_then(|extension| extension.strip_prefix("bc"))
            .and_then(|number| number.parse::<u8>().ok())
        else {
            continue;
        };
        let expected = std::fs::read(path.with_extension("out")).unwrap();
        let packed = std::fs::read(&path).unwrap();
        let format = ravana_formats::bcpack::Packing::from_number(number).unwrap();
        let mut blocks = vec![0_u8; expected.len()];
        ravana_formats::bcpack::unpack(format, &packed, &mut blocks, &tables).unwrap();
        assert_eq!(blocks, expected, "{}", path.display());
        cases_run += 1;
    }
    assert!(cases_run > 0);
}

/// A read into a buffer of a streamed level's token is held there from its
/// enqueue; its requests land out of the buffer's order, and every byte of
/// the buffer has landed, and was taken to be detiled, before the status
/// entry after them is written.
#[test]
fn token_buffers_land_before_their_status() {
    let _serial = serial();
    test_tables();
    let layer = tokens::layer();
    let mut description = [0_u32; 14];
    description[0] = 3;
    description[4] = 64;
    description[6] = 64;
    description[7] = 1 | 1 << 16;
    description[8] = 28;
    description[9] = 1;
    let size = 64 * 64 * 4;
    let token = layer.hand_out(&Range {
        kind: Kind::Whole,
        texinfo: 0x2000,
        class: 1,
        description,
        first: 0,
        size: u64::try_from(size).unwrap(),
        cpu_read: false,
        shifted: false,
        content: None,
    });
    let at = layer.read_into(token, 0, u64::try_from(size).unwrap());
    layer.issued(token);
    let half = size / 2;
    assert!(matches!(
        layer.destination(at + half, half),
        Destination::Buffer(_)
    ));
    let source = pattern(size);
    let piece = |from: usize| Request {
        options: MEMORY_SOURCE,
        destination: std::ptr::with_exposed_provenance_mut(at + from),
        destination_size: u32::try_from(half).unwrap(),
        source: source[from..].as_ptr().cast(),
        source_size: u32::try_from(half).unwrap(),
        ..request()
    };
    let before = layer.count(Count::NoUpload);
    let game = Game::new();
    let array = game.statuses(1);
    let queue = game.queue(16, 0);
    enqueue(queue, &piece(half));
    enqueue(queue, &piece(0));
    enqueue_status(queue, array, 0);
    submit(queue);
    assert_eq!(wait(array, 0), S_OK);
    assert_eq!(layer.gauges().buffers, 0);
    assert_eq!(layer.count(Count::NoUpload), before + 1);
    close(queue);
    for object in [queue, array] {
        release(object);
    }
    layer.release(token);
}
