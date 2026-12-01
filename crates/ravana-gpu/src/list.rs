//! Command allocators and command lists. The game's inlined code writes GPU
//! packets into a list only while the list's put pointer is below a limit,
//! and calls the list's method otherwise; Ravana keeps the pointer and
//! every limit at zero, so every command arrives as a call, and records it
//! into PC lists. Calls not translated yet are taken, counted and dropped.

use std::cell::UnsafeCell;
use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

use windows::Win32::Graphics::Direct3D12::{
    ID3D12CommandAllocator, ID3D12CommandList, ID3D12GraphicsCommandList,
    ID3D12GraphicsCommandList1, ID3D12GraphicsCommandList2, ID3D12GraphicsCommandList3,
    ID3D12GraphicsCommandList4, ID3D12GraphicsCommandList5, ID3D12GraphicsCommandList6,
    ID3D12GraphicsCommandList7, ID3D12GraphicsCommandList8,
};
use windows::core::{GUID, Interface};

use crate::object::{
    E_INVALIDARG, Kind, Object, PAGEABLE, S_OK, SLOTS, Table, add_ref, hand_over, kind,
    missing_slots, query, release, table,
};
use crate::record::Recorder;
use crate::submit::Step;
use crate::timeline::Stamp;

/// Calls taken and dropped, one bit per slot, for the log.
static TAKEN: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// Calls taken and dropped per slot since they were last counted.
static DROPPED: [AtomicU64; SLOTS] = [const { AtomicU64::new(0) }; SLOTS];

/// The calls taken and dropped per slot since the last count, by slot,
/// the busiest first.
pub(crate) fn dropped_calls() -> Vec<(usize, u64)> {
    let mut calls: Vec<(usize, u64)> = DROPPED
        .iter()
        .enumerate()
        .map(|(slot, count)| (slot, count.swap(0, Ordering::Relaxed)))
        .filter(|&(_, count)| count > 0)
        .collect();
    calls.sort_unstable_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    calls
}

/// The allocator's method table.
static ALLOCATOR_TABLE: Table = Table({
    let mut slots: [*const (); SLOTS] = table(
        missing_slots!(kind::ALLOCATOR),
        query::<AllocatorState> as *const (),
        add_ref::<AllocatorState> as *const (),
        release::<AllocatorState> as *const (),
    );
    slots[8] = allocator_reset as *const ();
    slots[9] = allocator_reset as *const ();
    slots
});

/// The list's method table: the calls Ravana answers, the rest taken.
static LIST_TABLE: Table = Table({
    let mut slots: [*const (); SLOTS] = table(
        taken_slots(),
        query::<ListState> as *const (),
        add_ref::<ListState> as *const (),
        release::<ListState> as *const (),
    );
    slots[8] = list_type as *const ();
    slots[9] = close as *const ();
    slots[10] = reset as *const ();
    slots[71] = write32 as *const ();
    slots[72] = write64 as *const ();
    slots[73] = wait32 as *const ();
    slots[74] = wait64 as *const ();
    slots[139] = reset_x as *const ();
    slots[148] = allocate_upload as *const ();
    let mut index = 0;
    while index < crate::calls::SLOTS.len() {
        let (slot, method) = crate::calls::SLOTS[index];
        slots[slot] = method;
        index += 1;
    }
    slots
});

/// A command allocator.
#[repr(C)]
#[derive(Debug)]
pub(crate) struct AllocatorState {
    /// The list type.
    kind: u32,
}

impl Kind for AllocatorState {
    const IIDS: &'static [GUID] = &[
        PAGEABLE[0],
        PAGEABLE[1],
        PAGEABLE[2],
        PAGEABLE[3],
        ID3D12CommandAllocator::IID,
    ];
}

/// A command list, laid out as the game's inlined code reads it.
#[repr(C)]
#[derive(Debug)]
pub(crate) struct ListState {
    /// The list type.
    kind: u32,
    /// The put pointer, then the plain, draw, API and unbiased API limits,
    /// at offset 0x18: all zero, so every inline check fails.
    put: [u64; 5],
    /// Reserved by the console.
    reserved: [u32; 64],
    /// Root argument state the inline code keeps for graphics.
    graphics_root: [u32; 128],
    /// Root argument state the inline code keeps for compute.
    compute_root: [u32; 128],
    /// A pipeline's 32 bytes the game's state flush copies in, ending at
    /// offset 0x560.
    pipeline_shadow: [u32; 8],
    /// Room the newer layout uses past 0x560.
    newer: [u32; 256],
    /// Memory handed out for uploads, kept until the list is reset and
    /// the GPU has passed its last submission.
    uploads: Mutex<Uploads>,
    /// The recording into PC lists.
    recording: Recording,
    /// What the GPU must pass before the recording's memory is used again:
    /// the queues it was submitted to and when.
    stamp: Mutex<Stamp>,
}

/// A list's recording, used by one thread at a time: the game records a
/// list on one thread and submits it only once it is closed.
#[derive(Debug)]
struct Recording(UnsafeCell<Recorder>);

impl Drop for ListState {
    /// Gives the recording's PC lists, allocator and memory back, to be
    /// used again once the GPU has passed the list's last submission.
    fn drop(&mut self) {
        let stamp = *self.stamp.get_mut().unwrap_or_else(PoisonError::into_inner);
        self.recording.0.get_mut().retire(&stamp);
        self.uploads
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner)
            .give_back(&stamp);
    }
}

/// Runs `record` on the recording of the list at `this`.
///
/// # Safety
///
/// `this` is a list of Ravana's that no other thread records or submits
/// meanwhile.
pub(crate) unsafe fn recording<R>(this: *mut c_void, record: impl FnOnce(&mut Recorder) -> R) -> R {
    let started = std::time::Instant::now();
    let list = unsafe { Object::<ListState>::get(this) };
    let result = record(unsafe { &mut *list.recording.0.get() });
    CALL_TIMES.since(started);
    note_slow(started.elapsed());
    result
}

/// Logs where a list call that took `took` spent it, with the stack of the
/// call, when it took at least `RAVANA_SLOW_CALL_MS` milliseconds; the
/// first 24 such calls only.
#[inline(never)]
fn note_slow(took: std::time::Duration) {
    static LEAST: std::sync::OnceLock<Option<u128>> = std::sync::OnceLock::new();
    static NOTED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let Some(least) = *LEAST.get_or_init(|| {
        std::env::var("RAVANA_SLOW_CALL_MS")
            .ok()
            .and_then(|value| value.trim().parse().ok())
    }) else {
        return;
    };
    if took.as_millis() < least || NOTED.fetch_add(1, Ordering::Relaxed) >= 24 {
        return;
    }
    tracing::info!(
        target: "d3d12",
        ms = took.as_millis(),
        stack = %std::backtrace::Backtrace::force_capture(),
        "a list call took long"
    );
}

/// The time each list call the recording took took.
pub(crate) static CALL_TIMES: crate::stats::Histogram = crate::stats::Histogram::new();

/// Adds the steps that run the closed list at `this` to `steps`, batching
/// its PC lists into `batch`.
///
/// # Safety
///
/// `this` is a closed list of Ravana's that no thread records meanwhile.
pub(crate) unsafe fn steps(
    this: *mut c_void,
    steps: &mut Vec<Step>,
    batch: &mut Vec<Option<ID3D12CommandList>>,
) {
    let list = unsafe { Object::<ListState>::get(this) };
    unsafe { &*list.recording.0.get() }.steps(steps, batch);
}

/// The address of the recorder of the list at `this`, which traces name
/// the list by.
///
/// # Safety
///
/// `this` is a list of Ravana's.
pub(crate) unsafe fn recorder_address(this: *mut c_void) -> usize {
    let list = unsafe { Object::<ListState>::get(this) };
    list.recording.0.get().addr()
}

/// Notes that the list at `this` was submitted to the queue with timeline
/// `index`, done once it passes `value`.
///
/// # Safety
///
/// `this` is a list of Ravana's.
pub(crate) unsafe fn submitted(this: *mut c_void, index: usize, value: u64) {
    let list = unsafe { Object::<ListState>::get(this) };
    list.stamp
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .mark(index, value);
}

/// Upload memory a list has handed out: chunks of title memory of
/// Ravana's own, the last one being filled, and pieces too large for one.
#[derive(Debug, Default)]
struct Uploads {
    /// Chunks in use; the last one is being filled.
    chunks: Vec<usize>,
    /// Bytes used of the last chunk.
    used: usize,
    /// Pieces too large for a chunk.
    large: Vec<crate::own::Own>,
}

impl Uploads {
    /// `bytes` aligned to `alignment`, a power of two; its address, or
    /// `None` when there is no memory or the alignment is beyond what a
    /// chunk or a section has.
    fn take(&mut self, bytes: usize, alignment: usize) -> Option<usize> {
        if bytes > crate::own::CHUNK {
            if alignment > 64 << 10 {
                return None;
            }
            let piece = crate::own::large(bytes)?;
            let base = piece.base();
            self.large.push(piece);
            return Some(base);
        }
        if alignment > crate::own::CHUNK {
            return None;
        }
        let start = self.used.next_multiple_of(alignment);
        let start = if !self.chunks.is_empty() && start + bytes <= crate::own::CHUNK {
            start
        } else {
            self.chunks.push(crate::own::chunk()?);
            0
        };
        self.used = start + bytes;
        Some(self.chunks.last()? + start)
    }

    /// Gives every chunk and piece back, to be lent again once the GPU has
    /// passed `stamp`.
    fn give_back(&mut self, stamp: &Stamp) {
        for chunk in self.chunks.drain(..) {
            crate::own::give_chunk(chunk, stamp);
        }
        for piece in self.large.drain(..) {
            crate::own::give_large(piece, stamp);
        }
        self.used = 0;
    }
}

impl Kind for ListState {
    const IIDS: &'static [GUID] = &[
        PAGEABLE[0],
        PAGEABLE[1],
        PAGEABLE[2],
        PAGEABLE[3],
        ID3D12CommandList::IID,
        ID3D12GraphicsCommandList::IID,
        ID3D12GraphicsCommandList1::IID,
        ID3D12GraphicsCommandList2::IID,
        ID3D12GraphicsCommandList3::IID,
        ID3D12GraphicsCommandList4::IID,
        ID3D12GraphicsCommandList5::IID,
        ID3D12GraphicsCommandList6::IID,
        ID3D12GraphicsCommandList7::IID,
        ID3D12GraphicsCommandList8::IID,
        CONSOLE_LIST5,
        CONSOLE_LIST6,
    ];
}

/// The console's own `ID3D12GraphicsCommandList5`, whose id differs from
/// the PC's.
const CONSOLE_LIST5: GUID = GUID::from_u128(0x5505_0859_4024_474c_98cf_645b_51dc_4874);

/// The console's own `ID3D12GraphicsCommandList6`, which the game asks
/// for.
const CONSOLE_LIST6: GUID = GUID::from_u128(0xc382_7890_4024_474c_98cf_645b_51dc_4874);

/// The console's list description for `CreateCommandListX`.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub(crate) struct ListDesc {
    /// The list type.
    kind: u32,
    /// Flags.
    flags: u32,
    /// Node mask.
    nodes: u32,
    /// Barrier batching.
    barrier_batch: u32,
}

/// `CreateCommandAllocator(type, iid, out)`.
///
/// # Safety
///
/// `iid` is null or an interface id; `out` is null or room for a pointer.
pub(crate) unsafe extern "system" fn create_allocator(
    _device: *mut c_void,
    kind: u32,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    let allocator = Object::create(&ALLOCATOR_TABLE, AllocatorState { kind });
    unsafe { hand_over::<AllocatorState>(allocator, iid, out) }
}

/// Makes an open list of `kind` with `pipeline` set.
///
/// # Safety
///
/// `pipeline` is null or a pipeline state of Ravana's; `iid` is null or an
/// interface id; `out` is null or room for a pointer.
unsafe fn make(kind: u32, pipeline: *mut c_void, iid: *const GUID, out: *mut *mut c_void) -> i32 {
    let mut recorder = Recorder::new(kind);
    unsafe { recorder.clear_state(pipeline) };
    let list = Object::create(
        &LIST_TABLE,
        ListState {
            kind,
            put: [0; 5],
            reserved: [0; 64],
            graphics_root: [0; 128],
            compute_root: [0; 128],
            pipeline_shadow: [0; 8],
            newer: [0; 256],
            uploads: Mutex::new(Uploads::default()),
            recording: Recording(UnsafeCell::new(recorder)),
            stamp: Mutex::new(Stamp::default()),
        },
    );
    unsafe { hand_over::<ListState>(list, iid, out) }
}

/// `CreateCommandList(nodes, type, allocator, pipeline, iid, out)`.
///
/// # Safety
///
/// `pipeline` is null or a pipeline state of Ravana's; `iid` is null or an
/// interface id; `out` is null or room for a pointer.
pub(crate) unsafe extern "system" fn create_list(
    _device: *mut c_void,
    _nodes: u32,
    kind: u32,
    _allocator: *mut c_void,
    pipeline: *mut c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    unsafe { make(kind, pipeline, iid, out) }
}

/// `CreateCommandListX(desc, allocator, pipeline, iid, out)`.
///
/// # Safety
///
/// `desc` is null or a console description; `pipeline` is null or a
/// pipeline state of Ravana's; `iid` is null or an interface id; `out` is
/// null or room for a pointer.
pub(crate) unsafe extern "system" fn create_list_x(
    _device: *mut c_void,
    desc: *const ListDesc,
    _allocator: *mut c_void,
    pipeline: *mut c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    if desc.is_null() {
        return E_INVALIDARG;
    }
    let desc = unsafe { desc.read_unaligned() };
    unsafe { make(desc.kind, pipeline, iid, out) }
}

/// `ID3D12CommandAllocator::Reset`.
extern "system" fn allocator_reset(_this: *mut c_void) -> i32 {
    S_OK
}

/// `GetType`.
///
/// # Safety
///
/// `this` is a list of Ravana's.
unsafe extern "system" fn list_type(this: *mut c_void) -> u32 {
    unsafe { Object::<ListState>::get(this) }.kind
}

/// `Close`: the recording's last part closes.
///
/// # Safety
///
/// `this` is a list of Ravana's.
unsafe extern "system" fn close(this: *mut c_void) -> i32 {
    unsafe { recording(this, Recorder::close) };
    S_OK
}

/// `Reset(allocator, pipeline)`: upload memory goes back, and what the
/// last recording held goes back once the GPU has passed it.
///
/// # Safety
///
/// `this` is a list of Ravana's.
unsafe extern "system" fn reset(
    this: *mut c_void,
    _allocator: *mut c_void,
    pipeline: *mut c_void,
) -> i32 {
    let list = unsafe { Object::<ListState>::get(this) };
    let stamp = std::mem::take(&mut *list.stamp.lock().unwrap_or_else(PoisonError::into_inner));
    list.uploads
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .give_back(&stamp);
    let record = |recorder: &mut Recorder| {
        recorder.reset(&stamp);
        unsafe { recorder.clear_state(pipeline) };
    };
    unsafe { recording(this, record) };
    S_OK
}

/// Counts a call of `slot` the recording did not take.
pub(crate) fn drop_call(slot: usize) {
    if let Some(count) = DROPPED.get(slot) {
        count.fetch_add(1, Ordering::Relaxed);
    }
}

/// `Write32BitValueBottomOfPipeX(va, value, flush, flags)`.
///
/// # Safety
///
/// `this` is a list of Ravana's.
unsafe extern "system" fn write32(
    this: *mut c_void,
    va: u64,
    value: u32,
    _flush: u32,
    _flags: u32,
) -> i32 {
    if !unsafe { recording(this, |recorder| recorder.write32(va, value)) } {
        drop_call(71);
    }
    S_OK
}

/// `Write64BitValueBottomOfPipeX(va, value, flush, flags)`.
///
/// # Safety
///
/// `this` is a list of Ravana's.
unsafe extern "system" fn write64(
    this: *mut c_void,
    va: u64,
    value: u64,
    _flush: u32,
    flags: u32,
) -> i32 {
    if !unsafe { recording(this, |recorder| recorder.write64(va, value, flags)) } {
        drop_call(72);
    }
    S_OK
}

/// `Wait32BitValueX(va, compare, reference)`.
///
/// # Safety
///
/// `this` is a list of Ravana's.
unsafe extern "system" fn wait32(this: *mut c_void, va: u64, compare: u32, reference: u64) -> i32 {
    if !unsafe {
        recording(this, |recorder| {
            recorder.wait(va, compare, reference, false)
        })
    } {
        drop_call(73);
    }
    S_OK
}

/// `Wait64BitValueX(va, compare, reference)`.
///
/// # Safety
///
/// `this` is a list of Ravana's.
unsafe extern "system" fn wait64(this: *mut c_void, va: u64, compare: u32, reference: u64) -> i32 {
    if !unsafe { recording(this, |recorder| recorder.wait(va, compare, reference, true)) } {
        drop_call(74);
    }
    S_OK
}

/// `ResetX(allocator, pipeline, flags)`.
///
/// # Safety
///
/// `this` is a list of Ravana's.
unsafe extern "system" fn reset_x(
    this: *mut c_void,
    allocator: *mut c_void,
    pipeline: *mut c_void,
    _flags: u32,
) -> i32 {
    unsafe { reset(this, allocator, pipeline) }
}

/// `AllocateFromCommandAllocatorX(size, alignment)`: memory the list owns
/// until it is reset, written by the CPU and read by the GPU at the same
/// address; null when there is none.
///
/// # Safety
///
/// `this` is a list of Ravana's.
unsafe extern "system" fn allocate_upload(this: *mut c_void, size: u64, alignment: u64) -> *mut u8 {
    let list = unsafe { Object::<ListState>::get(this) };
    let (Ok(size), Ok(alignment)) = (usize::try_from(size), usize::try_from(alignment.max(1)))
    else {
        return std::ptr::null_mut();
    };
    if !alignment.is_power_of_two() {
        return std::ptr::null_mut();
    }
    let address = list
        .uploads
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take(size, alignment);
    address.map_or(std::ptr::null_mut(), std::ptr::with_exposed_provenance_mut)
}

/// The taken-call entries for the listed slots.
macro_rules! taken_list {
    ($($slot:literal)*) => {
        [$(taken::<$slot> as *const ()),*]
    };
}

/// Every list slot taken and dropped.
const fn taken_slots() -> [*const (); SLOTS] {
    taken_list!(
        0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24 25 26 27 28 29
        30 31 32 33 34 35 36 37 38 39 40 41 42 43 44 45 46 47 48 49 50 51 52 53 54 55 56
        57 58 59 60 61 62 63 64 65 66 67 68 69 70 71 72 73 74 75 76 77 78 79 80 81 82 83
        84 85 86 87 88 89 90 91 92 93 94 95 96 97 98 99 100 101 102 103 104 105 106 107
        108 109 110 111 112 113 114 115 116 117 118 119 120 121 122 123 124 125 126 127
        128 129 130 131 132 133 134 135 136 137 138 139 140 141 142 143 144 145 146 147
        148 149 150 151 152 153 154 155 156 157 158 159
    )
}

/// A list call taken and dropped until the translation records it: the
/// first of each slot is logged for the list of what the game uses.
pub(crate) extern "system" fn taken<const SLOT: usize>(_this: *mut c_void) -> i32 {
    drop_call(SLOT);
    let bit = 1_u64 << (SLOT % 64);
    if let Some(word) = TAKEN.get(SLOT / 64)
        && word.fetch_or(bit, Ordering::Relaxed) & bit == 0
    {
        tracing::debug!(
            target: "d3d12",
            slot = format_args!("{:#x}", SLOT * 8),
            method = crate::names::method(kind::LIST, SLOT),
            "command list call taken"
        );
    }
    S_OK
}

#[cfg(test)]
mod tests {
    use std::ffi::c_void;

    use windows::Win32::Graphics::Direct3D12::ID3D12GraphicsCommandList;
    use windows::core::Interface;

    use super::{ListState, allocate_upload, create_list, list_type};

    /// The put pointer is at 0x18 and the pipeline copy ends at 0x560.
    #[test]
    fn layout() {
        assert_eq!(16 + std::mem::offset_of!(ListState, put), 0x18);
        assert_eq!(
            16 + std::mem::offset_of!(ListState, pipeline_shadow) + 32,
            0x560
        );
    }

    /// Lists report their type, start with zero limits and hand out
    /// aligned upload memory.
    #[test]
    fn lists() {
        let iid = ID3D12GraphicsCommandList::IID;
        let mut list: *mut c_void = std::ptr::null_mut();
        let result = unsafe {
            create_list(
                std::ptr::null_mut(),
                0,
                2,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &raw const iid,
                &raw mut list,
            )
        };
        assert_eq!(result, 0);
        assert_eq!(unsafe { list_type(list) }, 2);
        let mut limits = [0_u64; 5];
        let field = list.cast::<u8>().wrapping_add(0x18);
        unsafe { field.copy_to_nonoverlapping(limits.as_mut_ptr().cast::<u8>(), 40) };
        assert_eq!(limits, [0; 5]);
        let first = unsafe { allocate_upload(list, 100, 256) };
        let second = unsafe { allocate_upload(list, 100, 256) };
        assert!(!first.is_null() && first.addr() % 256 == 0);
        assert_eq!(second.addr() - first.addr(), 256);
    }
}
