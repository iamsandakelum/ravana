//! The title's command allocators, lists and query heaps. A list starts
//! with the console's prefix the title's inlined code reads: the list type
//! at 0x10, then the put pointer and four limits, all zero, so every
//! inline "room left?" check fails and the call comes to the table, words
//! kept free, the root header words of both pipelines, the pipeline shadow
//! the title's state flush writes at 0x544 to 0x564, and room for newer
//! lists' fields up to 0x960; Ravana's own fields follow. Allocators hold
//! nothing; query heaps keep their description.

use std::cell::UnsafeCell;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use windows::Win32::Graphics::Direct3D12::{
    ID3D12CommandAllocator, ID3D12CommandList, ID3D12DeviceChild, ID3D12GraphicsCommandList,
    ID3D12GraphicsCommandList1, ID3D12GraphicsCommandList2, ID3D12GraphicsCommandList3,
    ID3D12GraphicsCommandList4, ID3D12Object, ID3D12Pageable, ID3D12QueryHeap,
};
use windows::core::{GUID, Interface};

use super::host::{Deferred, HostList};
use super::record::{self, Recorded};
use super::state::DrawState;
use super::thin::Stream;
use super::upload::{self, Blocks};
use super::wait::ValueWait;
use crate::object::{self, Answers, E_INVALIDARG, Kind, Object, S_OK};
use crate::queue::values::{self, Written};

/// The console's List5 id.
const LIST_5: GUID = GUID::from_u128(0x5505_0859_4024_474c_98cf_645b_51dc_4874);

/// The console's List6 id, the one the title asks for.
const LIST_6: GUID = GUID::from_u128(0xc382_7890_4024_474c_98cf_645b_51dc_4874);

/// The bytes of the console's prefix after the list type, from 0x14 to
/// 0x960.
const PREFIX: usize = 0x960 - 0x14;

/// The least alignment of upload memory handed out.
const LEAST_ALIGNMENT: usize = 16;

/// A command allocator: nothing is held by it.
#[repr(C)]
#[derive(Debug)]
pub struct Allocator {
    /// The type of list it serves.
    list_type: u32,
}

impl Answers for Allocator {
    const KIND: Kind = Kind::Allocator;
    const IDS: &'static [GUID] = &[
        ID3D12CommandAllocator::IID,
        ID3D12Pageable::IID,
        ID3D12DeviceChild::IID,
        ID3D12Object::IID,
    ];
}

/// A query heap's description: type, count, node mask.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct QueryHeapDescription {
    /// The kind of query.
    pub kind: u32,
    /// How many queries.
    pub count: u32,
    /// The nodes it is for.
    pub node_mask: u32,
}

/// A query heap: its description alone.
#[repr(C)]
#[derive(Debug)]
pub struct QueryHeap {
    /// Its description.
    description: QueryHeapDescription,
}

impl Answers for QueryHeap {
    const KIND: Kind = Kind::QueryHeap;
    const IDS: &'static [GUID] = &[
        ID3D12QueryHeap::IID,
        ID3D12Pageable::IID,
        ID3D12DeviceChild::IID,
        ID3D12Object::IID,
    ];
}

/// A title list: the console's prefix, then Ravana's fields.
#[repr(C)]
#[derive(Debug)]
pub struct List {
    /// The list type, at 0x10.
    kind: u32,
    /// The rest of the console's prefix, which the title's inlined code
    /// reads and its state flush writes: zero when made.
    prefix: UnsafeCell<[u8; PREFIX]>,
    /// Ravana's fields.
    state: Mutex<ListState>,
    /// Its calls written down and not applied yet, `RAVANA_THIN`.
    thin: Arc<Stream>,
}

unsafe impl Sync for List {}

impl Answers for List {
    const KIND: Kind = Kind::List;
    const IDS: &'static [GUID] = &[
        ID3D12CommandList::IID,
        ID3D12GraphicsCommandList::IID,
        ID3D12GraphicsCommandList1::IID,
        ID3D12GraphicsCommandList2::IID,
        ID3D12GraphicsCommandList3::IID,
        ID3D12GraphicsCommandList4::IID,
        LIST_5,
        LIST_6,
        ID3D12DeviceChild::IID,
        ID3D12Object::IID,
    ];
}

/// A closed part of a list cut at a wait: the waits before it and the PC
/// list it recorded into.
#[derive(Debug)]
pub struct Part {
    /// The waits it stands behind.
    pub waits: Vec<ValueWait>,
    /// Its PC list, closed.
    pub host: HostList,
}

/// Ravana's fields of a list.
#[derive(Debug, Default)]
pub struct ListState {
    /// The upload memory handed out since the last reset.
    pub uploads: Vec<Blocks>,
    /// The PC list the calls record into; none without a host device.
    pub host: Option<HostList>,
    /// The closed parts before `host`, in order.
    pub earlier: Vec<Part>,
    /// The waits recorded before the first work of `host`.
    pub gate: Vec<ValueWait>,
    /// What the list set that a PC list continuing it is given again.
    pub recorded: Recorded,
    /// The title's view and sampler heaps bound, 0 for none.
    pub heaps: [usize; 2],
    /// What the list binds for its draws and dispatches.
    pub state: DrawState,
    /// Whether the list went to a submission since its last reset.
    pub taken: bool,
    /// Whether the PC list it first went with since its last reset held
    /// work.
    pub taken_worked: bool,
}

impl Drop for ListState {
    /// Gives the upload memory back.
    fn drop(&mut self) {
        for blocks in self.uploads.drain(..) {
            upload::give_back(blocks);
        }
    }
}

impl List {
    /// A new list of `list_type`, its prefix zero, recording into a PC list
    /// of the host device when there is one.
    pub fn new(list_type: u32) -> Self {
        let host = crate::host::made().and_then(|host| match HostList::fresh(host) {
            Ok(mut list) => {
                record::start(&mut list);
                Some(list)
            }
            Err(error) => {
                tracing::warn!(target: "d3d12", %error, "a title list has no PC list: nothing it records will run");
                None
            }
        });
        Self {
            kind: list_type,
            prefix: UnsafeCell::new([0; PREFIX]),
            state: Mutex::new(ListState {
                uploads: Vec::new(),
                host,
                earlier: Vec::new(),
                gate: Vec::new(),
                recorded: Recorded::default(),
                heaps: [0; 2],
                state: DrawState::default(),
                taken: false,
                taken_worked: false,
            }),
            thin: Stream::opened(),
        }
    }

    /// Ravana's fields, locked.
    pub fn lock(&self) -> MutexGuard<'_, ListState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Its stream of calls written down, `RAVANA_THIN`.
    pub fn stream(&self) -> &Arc<Stream> {
        &self.thin
    }
}

impl Drop for List {
    /// Drops its calls written down for no submission, which will not run,
    /// and waits until the rest are applied, as they name it.
    fn drop(&mut self) {
        self.thin.abandon();
    }
}

/// Upload memory handed out at a call and not kept by its list yet: given
/// back if the call is dropped unapplied, as its recording will not run.
struct Handed(Option<Blocks>);

impl Drop for Handed {
    /// Gives the memory back when the list never kept it.
    fn drop(&mut self) {
        if let Some(blocks) = self.0.take() {
            upload::give_back(blocks);
        }
    }
}

/// The state of the object at `this`.
///
/// # Safety
///
/// `this` is a live object with state `T`.
unsafe fn state<'a, T>(this: *const c_void) -> &'a T {
    unsafe { Object::<T>::state(this) }
}

/// `GetType`: the list type.
///
/// # Safety
///
/// `this` is a live list.
pub unsafe extern "system" fn get_type(this: *mut c_void) -> u32 {
    unsafe { state::<List>(this) }.kind
}

/// `Close`: the PC list, when there is one, is closed; a command recorded
/// into it that the driver refuses is fatal to the run. Written down with
/// `RAVANA_THIN`, the list's calls handed to the threads with it.
///
/// # Safety
///
/// `this` is a live list.
pub unsafe extern "system" fn close(this: *mut c_void) -> i32 {
    let closed = |this: *mut c_void| unsafe { close_now(this) };
    unsafe { super::thin::write(this, closed) };
    unsafe { super::thin::send_written(this) };
    S_OK
}

/// [`close`] applied on the list at `this`.
///
/// # Safety
///
/// `this` is a live list.
unsafe fn close_now(this: *mut c_void) {
    let list = unsafe { state::<List>(this) };
    let mut fields = list.lock();
    if let Some(host) = fields.host.as_mut() {
        host.title_call();
        if let Err(error) = host.close() {
            crate::failure::fail(&format!(
                "a list's commands were refused when it closed: {error}"
            ));
        }
    }
}

/// `Reset(allocator, pipeline)` and `ResetX(allocator, pipeline, flags)`:
/// no allocator is invalid; otherwise the calls written down for no
/// submission are dropped, as they will not run, and, written down with
/// `RAVANA_THIN`, the list's upload memory is given back, its parts, waits
/// and the state it set dropped, `pipeline` bound as it starts, and its PC
/// list reset, a failure of which is fatal to the run, and given the
/// scissor PC lists start without. The reset is counted as a title call
/// only once done, so a PC list left open at a submission and untouched
/// since is not reset again.
///
/// # Safety
///
/// `this` is a live list.
pub unsafe extern "system" fn reset(
    this: *mut c_void,
    allocator: *mut c_void,
    pipeline: *mut c_void,
) -> i32 {
    if allocator.is_null() {
        return E_INVALIDARG;
    }
    unsafe { super::thin::drop_unsubmitted(this) };
    unsafe { super::thin::pipeline_set(this, pipeline) };
    let bound = pipeline.expose_provenance();
    let started = move |this: *mut c_void| {
        let pipeline = std::ptr::with_exposed_provenance_mut::<c_void>(bound);
        unsafe { reset_now(this, pipeline) };
    };
    unsafe { super::thin::write(this, started) };
    S_OK
}

/// [`reset`] applied on the list at `this`, `pipeline` bound as it starts.
///
/// # Safety
///
/// `this` is a live list; `pipeline` is null or a live pipeline.
unsafe fn reset_now(this: *mut c_void, pipeline: *mut c_void) {
    let list = unsafe { state::<List>(this) };
    let mut fields = list.lock();
    for blocks in fields.uploads.drain(..) {
        upload::give_back(blocks);
    }
    for part in fields.earlier.drain(..) {
        part.host.recycle();
    }
    fields.gate.clear();
    fields.taken = false;
    fields.taken_worked = false;
    fields.recorded = Recorded::default();
    fields.heaps = [0; 2];
    fields.state = DrawState::default();
    unsafe { super::state::start_with(&mut fields.state, pipeline) };
    if let Some(host) = fields.host.as_mut() {
        if let Err(error) = host.reset() {
            crate::failure::fail(&format!("a list could not be reset: {error}"));
        }
        record::start(host);
        host.title_call();
    }
}

/// `AllocateFromCommandAllocatorX(size, alignment)`: upload memory of
/// `size` bytes at an alignment of at least 16, kept with the list until
/// its reset; null for an alignment that is no power of two or a size
/// that overflows.
///
/// # Safety
///
/// `this` is a live list.
pub unsafe extern "system" fn allocate(
    this: *mut c_void,
    size: u64,
    alignment: u64,
) -> *mut c_void {
    let alignment = usize::try_from(alignment).unwrap_or(0).max(LEAST_ALIGNMENT);
    let length = usize::try_from(size)
        .ok()
        .and_then(|size| size.checked_add(alignment));
    let Some(blocks) = length
        .filter(|_| alignment.is_power_of_two())
        .and_then(upload::take)
    else {
        if !EMPTY_SAID.swap(true, Ordering::Relaxed) {
            tracing::warn!(target: "d3d12", size, alignment, "a list's upload memory comes back empty");
        }
        return std::ptr::null_mut();
    };
    let place = blocks.start.next_multiple_of(alignment);
    let handed = Handed(Some(blocks));
    let kept = move |this: *mut c_void| {
        let mut handed = handed;
        if let Some(blocks) = handed.0.take() {
            let list = unsafe { state::<List>(this) };
            list.lock().uploads.push(blocks);
        }
    };
    unsafe { super::thin::write(this, kept) };
    std::ptr::with_exposed_provenance_mut(place)
}

/// A method only profilers or console tuning care for: nothing.
pub extern "system" fn nothing(_this: *mut c_void) {}

/// `DriverHintX(feature, value)`: 0.
pub extern "system" fn driver_hint(_this: *mut c_void) -> u32 {
    0
}

/// `CreateCommandAllocator(type, iid, out)`, device slot 9.
///
/// # Safety
///
/// `iid` is null or an id; `out` is null or room for a pointer.
pub unsafe extern "system" fn create_allocator(
    _device: *mut c_void,
    list_type: u32,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    let made = Object::boxed(&super::methods::ALLOCATOR, Allocator { list_type });
    unsafe { object::give::<Allocator>(made, iid, out) }
}

/// `CreateQueryHeap(description, iid, out)`, device slot 39: the
/// description kept; none is invalid, out left as it is.
///
/// # Safety
///
/// `description` is null or a query heap's description; `iid` is null or
/// an id; `out` is null or room for a pointer.
pub unsafe extern "system" fn create_query_heap(
    _device: *mut c_void,
    description: *const QueryHeapDescription,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    if description.is_null() {
        return E_INVALIDARG;
    }
    let description = unsafe { description.read_unaligned() };
    let made = Object::boxed(&super::methods::QUERY_HEAP, QueryHeap { description });
    unsafe { object::give::<QueryHeap>(made, iid, out) }
}

/// A new list of `list_type` handed to the title as `iid`, in the newer
/// layout when `newer`; lists start open.
///
/// # Safety
///
/// `iid` is null or an id; `out` is null or room for a pointer.
pub unsafe fn make_list(
    list_type: u32,
    newer: bool,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    let made = Object::boxed(super::methods::list_table(newer), List::new(list_type));
    unsafe { object::give::<List>(made, iid, out) }
}

/// A new list of `list_type` handed to the title as `iid`, in the newer
/// layout when the device was made as `ID3D12Device11`.
///
/// # Safety
///
/// `iid` is null or an id; `out` is null or room for a pointer.
unsafe fn give_list(list_type: u32, iid: *const GUID, out: *mut *mut c_void) -> i32 {
    unsafe { make_list(list_type, crate::device::newer_layouts(), iid, out) }
}

/// How many blocks of upload memory the list at `this` holds, once its
/// calls written down are applied.
///
/// # Safety
///
/// `this` is a live list.
#[cfg(test)]
pub(crate) unsafe fn uploads(this: *mut c_void) -> usize {
    unsafe { super::thin::settle(this) };
    let list = unsafe { state::<List>(this) };
    list.state
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .uploads
        .len()
}

/// The list just handed out through `out` by `made`, when it succeeded,
/// started with `pipeline` bound.
///
/// # Safety
///
/// `out` is null or holds the list just made when `made` succeeded;
/// `pipeline` is null or a live pipeline.
unsafe fn started(made: i32, out: *mut *mut c_void, pipeline: *mut c_void) -> i32 {
    if made == S_OK && !out.is_null() && !pipeline.is_null() {
        let list = unsafe { out.read() };
        if !list.is_null() {
            unsafe { super::thin::pipeline_set(list, pipeline) };
            let fields = unsafe { state::<List>(list) };
            unsafe { super::state::start_with(&mut fields.lock().state, pipeline) };
        }
    }
    made
}

/// `CreateCommandList(nodes, type, allocator, pipeline, iid, out)`,
/// device slot 12: no allocator is invalid; the list starts with
/// `pipeline` bound.
///
/// # Safety
///
/// `iid` is null or an id; `out` is null or room for a pointer;
/// `pipeline` is null or a live pipeline.
pub unsafe extern "system" fn create_list(
    _device: *mut c_void,
    _nodes: u32,
    list_type: u32,
    allocator: *mut c_void,
    pipeline: *mut c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    if allocator.is_null() {
        return E_INVALIDARG;
    }
    let made = unsafe { give_list(list_type, iid, out) };
    unsafe { started(made, out, pipeline) }
}

/// The console's list description: type, flags, node mask, barrier batch
/// size.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct ListDescription {
    /// The list type.
    pub list_type: u32,
    /// Flags.
    pub flags: u32,
    /// The nodes it is for.
    pub node_mask: u32,
    /// How many barriers the console batches.
    pub barrier_batch: u32,
}

/// `CreateCommandListX(description, allocator, pipeline, iid, out)`,
/// device slot 73: no description or allocator is invalid; the list
/// starts with `pipeline` bound.
///
/// # Safety
///
/// `description` is null or the console's list description; `iid` is null
/// or an id; `out` is null or room for a pointer; `pipeline` is null or a
/// live pipeline.
pub unsafe extern "system" fn create_list_x(
    _device: *mut c_void,
    description: *const ListDescription,
    allocator: *mut c_void,
    pipeline: *mut c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    if description.is_null() || allocator.is_null() {
        return E_INVALIDARG;
    }
    let description = unsafe { description.read_unaligned() };
    let made = unsafe { give_list(description.list_type, iid, out) };
    unsafe { started(made, out, pipeline) }
}

/// Waits logged so far, with whether they were met.
static WAITS_LOGGED: AtomicU32 = AtomicU32::new(0);

/// How many waits are logged.
const WAITS_TOLD: u32 = 12;

/// Cuts logged so far.
static CUTS_LOGGED: AtomicU32 = AtomicU32::new(0);

/// How many cuts are logged.
const CUTS_TOLD: u32 = 4;

/// Whether a cut without a fresh PC list was said.
static NO_FRESH_SAID: AtomicBool = AtomicBool::new(false);

/// Whether a wait recorded with cuts off was said.
static NO_CUTS_SAID: AtomicBool = AtomicBool::new(false);

/// Whether upload memory of a list coming back empty was said.
static EMPTY_SAID: AtomicBool = AtomicBool::new(false);

/// A write done once the list at `this` has run, or at once without a PC
/// list.
///
/// # Safety
///
/// `this` is a live list; `address` is 0 or `bytes` writable bytes.
unsafe fn write_after(this: *mut c_void, address: u64, bytes: usize, written: Written) {
    let address = usize::try_from(address).unwrap_or(0);
    let list = unsafe { state::<List>(this) };
    let mut fields = list.lock();
    match fields.host.as_mut() {
        Some(host) => {
            host.title_call();
            host.defer(Deferred {
                address,
                bytes,
                written,
            });
        }
        None => unsafe { values::write(address, bytes, written) },
    }
}

/// `Write32BitValueBottomOfPipeX(address, value, flush, flags)`: the value
/// written once the list has run.
///
/// # Safety
///
/// `this` is a live list; `address` is 0 or 4 writable bytes.
pub unsafe extern "system" fn write_32(
    this: *mut c_void,
    address: u64,
    value: u32,
    _flush: u32,
    _flags: u32,
) -> i32 {
    let written =
        move |this| unsafe { write_after(this, address, 4, Written::Plain(u64::from(value))) };
    unsafe { super::thin::write(this, written) };
    S_OK
}

/// `Write64BitValueBottomOfPipeX(address, value, flush, flags)`: flags 1
/// write the GPU clock, 2 the performance counter, any other the value,
/// once the list has run.
///
/// # Safety
///
/// `this` is a live list; `address` is 0 or 8 writable bytes.
pub unsafe extern "system" fn write_64(
    this: *mut c_void,
    address: u64,
    value: u64,
    _flush: u32,
    flags: u32,
) -> i32 {
    let written =
        move |this| unsafe { write_after(this, address, 8, Written::from_flags(flags, value)) };
    unsafe { super::thin::write(this, written) };
    S_OK
}

/// A wait the list at `this` records, logged at first: with cuts, the
/// list is cut at it when work was recorded since its current PC list
/// opened and a fresh one can be had, which is given the state the list
/// set; else it joins the waits before the current one. A list without a
/// PC list loses it.
///
/// # Safety
///
/// `this` is a live list.
unsafe fn record_wait(this: *mut c_void, wait: ValueWait) {
    if WAITS_LOGGED.fetch_add(1, Ordering::Relaxed) < WAITS_TOLD {
        tracing::debug!(target: "d3d12", address = format_args!("{:#x}", wait.address), compare = wait.compare, reference = wait.reference, wide = wait.wide, met = wait.met(), "a list waits for a value");
    }
    if !crate::queue::fallback::cuts_at_waits() {
        if !NO_CUTS_SAID.swap(true, Ordering::Relaxed) {
            tracing::warn!(target: "d3d12", "waits kept without cuts are not written yet: the waits lists record are dropped");
        }
        return;
    }
    let list = unsafe { state::<List>(this) };
    let mut fields = list.lock();
    let Some(current) = fields.host.as_mut() else {
        return;
    };
    current.title_call();
    if !current.worked() {
        fields.gate.push(wait);
        return;
    }
    let fresh = crate::host::made().and_then(|host| HostList::fresh(host).ok());
    let Some(fresh) = fresh else {
        if !NO_FRESH_SAID.swap(true, Ordering::Relaxed) {
            tracing::warn!(target: "d3d12", "no fresh PC list for a cut: the wait stands before the list's current part");
        }
        fields.gate.push(wait);
        return;
    };
    let Some(mut closed) = fields.host.replace(fresh) else {
        return;
    };
    if let Err(error) = closed.close() {
        crate::failure::fail(&format!(
            "a list's commands were refused when it was cut at a wait: {error}"
        ));
    }
    let ListState {
        host,
        recorded,
        state,
        ..
    } = &mut *fields;
    if let Some(current) = host.as_mut() {
        record::replay(current, recorded);
        if let Some(device) = crate::host::made() {
            unsafe {
                crate::draw::targets::bind_targets(device, current, &state.targets, state.depth);
            }
        }
    }
    let waits = std::mem::replace(&mut fields.gate, vec![wait]);
    fields.earlier.push(Part {
        waits,
        host: closed,
    });
    if CUTS_LOGGED.fetch_add(1, Ordering::Relaxed) < CUTS_TOLD {
        tracing::debug!(target: "d3d12", parts = fields.earlier.len() + 1, "a list is cut at a wait");
    }
}

/// `Wait32BitValueX(address, compare, reference)`.
///
/// # Safety
///
/// `this` is a live list.
pub unsafe extern "system" fn wait_32(
    this: *mut c_void,
    address: u64,
    compare: u32,
    reference: u64,
) -> i32 {
    let recorded = ValueWait {
        address,
        compare,
        reference,
        wide: false,
    };
    let waited = move |this| unsafe { record_wait(this, recorded) };
    unsafe { super::thin::write(this, waited) };
    S_OK
}

/// `Wait64BitValueX(address, compare, reference)`.
///
/// # Safety
///
/// `this` is a live list.
pub unsafe extern "system" fn wait_64(
    this: *mut c_void,
    address: u64,
    compare: u32,
    reference: u64,
) -> i32 {
    let recorded = ValueWait {
        address,
        compare,
        reference,
        wide: true,
    };
    let waited = move |this| unsafe { record_wait(this, recorded) };
    unsafe { super::thin::write(this, waited) };
    S_OK
}
