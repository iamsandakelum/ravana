//! The title's command queues: boxed objects, the header, then the type of
//! list a queue runs at 0x10, which the title reads right after the
//! header, and the queue's description in the PC's form. Queues of a
//! device made as `ID3D12Device11` take the newer layout, with two console
//! methods right before `Signal` and every slot from the old `Signal` on
//! two further; both tables have 160 slots. Every live queue is noted in
//! the registry of kinds. Also here: the submission line, generic over
//! its work.

use std::ffi::c_void;

use windows::Win32::Graphics::Direct3D12::{
    ID3D12CommandQueue, ID3D12DeviceChild, ID3D12Object, ID3D12Pageable,
};
use windows::core::{GUID, Interface};

use crate::object::{
    self, Answers, E_INVALIDARG, Kind, Object, S_OK, SLOTS, Table, unwritten_slots,
};

pub mod line;
pub mod registry;

/// Ticks a second of the times the queues' work writes: 100 MHz.
pub const TIMESTAMP_FREQUENCY: u64 = 100_000_000;

/// The first slot the newer layout moves: the old `Signal`'s.
const MOVED_FROM: usize = 14;

/// How far the newer layout moves those slots.
const MOVED_BY: usize = 2;

/// The node mask a queue made from the console's description gets.
const NODE: u32 = 1;

/// The queue methods by their slot in the old layout.
pub mod slot {
    /// `GetDevice`.
    pub const GET_DEVICE: usize = 7;
    /// `ExecuteCommandLists`.
    pub const EXECUTE: usize = 10;
    /// `SetMarker`.
    pub const SET_MARKER: usize = 11;
    /// `BeginEvent`.
    pub const BEGIN_EVENT: usize = 12;
    /// `EndEvent`.
    pub const END_EVENT: usize = 13;
    /// `Signal`.
    pub const SIGNAL: usize = 14;
    /// `Wait`.
    pub const WAIT: usize = 15;
    /// `GetTimestampFrequency`.
    pub const TIMESTAMP_FREQUENCY: usize = 16;
    /// `GetDesc`.
    pub const GET_DESC: usize = 26;
    /// `CopyPageMappingsBatchX`.
    pub const COPY_PAGE_MAPPINGS: usize = 29;
    /// `PresentX`.
    pub const PRESENT: usize = 30;
    /// `Signal2X`.
    pub const SIGNAL_2: usize = 32;
    /// `ExecuteCommandListsX`.
    pub const EXECUTE_X: usize = 33;
}

/// The slot of the method at old slot `old` in the newer layout when
/// `newer`, else in the old one.
pub const fn in_layout(old: usize, newer: bool) -> usize {
    if newer && old >= MOVED_FROM {
        old + MOVED_BY
    } else {
        old
    }
}

/// The PC's description of a queue.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Description {
    /// The type of list it runs: 0 direct, 2 compute, 3 copy.
    pub list_type: u32,
    /// Its priority.
    pub priority: i32,
    /// Its flags.
    pub flags: u32,
    /// The nodes it runs on.
    pub node_mask: u32,
}

/// The console's description of a queue, for `CreateCommandQueueX`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ConsoleDescription {
    /// The type of list it runs.
    pub list_type: u32,
    /// Its flags.
    pub flags: u32,
    /// The engine or pipe it asks for.
    pub pipe: u32,
    /// The queue on that pipe.
    pub queue: u32,
}

/// A title queue's state after the header.
#[repr(C)]
#[derive(Debug)]
pub struct Queue {
    /// The type of list it runs, which the title reads at 0x10.
    list_type: u32,
    /// Its description in the PC's form.
    description: Description,
}

impl Answers for Queue {
    const KIND: Kind = Kind::Queue;
    const IDS: &'static [GUID] = &[
        ID3D12CommandQueue::IID,
        ID3D12Pageable::IID,
        ID3D12DeviceChild::IID,
        ID3D12Object::IID,
    ];
}

impl Drop for Queue {
    /// Forgets the queue's kind once it is let go.
    fn drop(&mut self) {
        registry::forget(Object::<Self>::address_of(self));
    }
}

/// A queue table in the newer layout when `newer`, else in the old one.
const fn table(newer: bool) -> [*const (); SLOTS] {
    let mut slots = object::table(
        unwritten_slots!(Kind::Queue),
        object::query::<Queue> as *const (),
        object::release::<Queue> as *const (),
    );
    slots[slot::GET_DEVICE] = object::get_device::<Queue> as *const ();
    slots[slot::SET_MARKER] = nothing as *const ();
    slots[slot::BEGIN_EVENT] = nothing as *const ();
    slots[slot::END_EVENT] = nothing as *const ();
    slots[in_layout(slot::TIMESTAMP_FREQUENCY, newer)] = timestamp_frequency as *const ();
    slots[in_layout(slot::GET_DESC, newer)] = description as *const ();
    slots
}

/// The table of queues in the old layout.
static OLD: Table = Table(table(false));

/// The table of queues in the newer layout.
static NEWER: Table = Table(table(true));

/// Whether the queue at `this` has the newer layout.
///
/// # Safety
///
/// `this` is a live queue.
pub unsafe fn has_newer_layout(this: *const c_void) -> bool {
    let table = unsafe { this.cast::<*const *const ()>().read() };
    table == NEWER.0.as_ptr()
}

/// Makes a queue of `description`, in the newer layout when `newer`, and
/// hands it to the title as `iid`; a queue handed out is noted in the
/// registry of kinds.
///
/// # Safety
///
/// `iid` is null or an id; `out` is null or room for a pointer.
pub unsafe fn make(
    description: Description,
    newer: bool,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    let table = if newer { &NEWER } else { &OLD };
    let queue = Queue {
        list_type: description.list_type,
        description,
    };
    let made = Object::boxed(table, queue);
    let result = unsafe { object::give::<Queue>(made, iid, out) };
    if result == S_OK {
        registry::note(made.addr(), description.list_type);
    }
    result
}

/// `CreateCommandQueue(description, iid, out)`, device slot 8.
///
/// # Safety
///
/// `description` is null or the PC's description of a queue; `iid` is null
/// or an id; `out` is null or room for a pointer.
pub unsafe extern "system" fn create(
    _device: *mut c_void,
    description: *const Description,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    if description.is_null() {
        return E_INVALIDARG;
    }
    let description = unsafe { description.read_unaligned() };
    tracing::debug!(target: "d3d12", list_type = description.list_type, priority = description.priority, flags = description.flags, node_mask = description.node_mask, "the title makes a queue");
    unsafe { make(description, crate::device::newer_layouts(), iid, out) }
}

/// `CreateCommandQueueX(description, iid, out)`, device slot 48: the
/// console's description made the PC's, with priority 0 and node mask 1;
/// the host picks its engines itself.
///
/// # Safety
///
/// `description` is null or the console's description of a queue; `iid`
/// is null or an id; `out` is null or room for a pointer.
pub unsafe extern "system" fn create_x(
    _device: *mut c_void,
    description: *const ConsoleDescription,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    if description.is_null() {
        return E_INVALIDARG;
    }
    let console = unsafe { description.read_unaligned() };
    tracing::debug!(target: "d3d12", list_type = console.list_type, flags = console.flags, pipe = console.pipe, queue = console.queue, "the title makes a console queue");
    let description = Description {
        list_type: console.list_type,
        priority: 0,
        flags: console.flags,
        node_mask: NODE,
    };
    unsafe { make(description, crate::device::newer_layouts(), iid, out) }
}

/// `SetMarker`, `BeginEvent` and `EndEvent`: nothing, as only profilers
/// care.
extern "system" fn nothing(_this: *mut c_void) {}

/// `GetTimestampFrequency(out)`: 100 MHz.
///
/// # Safety
///
/// `out` is null or room for a `u64`.
unsafe extern "system" fn timestamp_frequency(_this: *mut c_void, out: *mut u64) -> i32 {
    if out.is_null() {
        return E_INVALIDARG;
    }
    unsafe { out.write_unaligned(TIMESTAMP_FREQUENCY) };
    S_OK
}

/// `GetDesc`, which returns a structure: the description in the PC's form
/// written to `out`, and `out` back, as such a method gives it.
///
/// # Safety
///
/// `this` is a live queue; `out` is null or room for a description.
unsafe extern "system" fn description(
    this: *mut c_void,
    out: *mut Description,
) -> *mut Description {
    if !out.is_null() {
        let queue = unsafe { Object::<Queue>::state(this) };
        unsafe { out.write_unaligned(queue.description) };
    }
    out
}
