//! The title's command queues: boxed objects, the header, then the type of
//! list a queue runs at 0x10, which the title reads right after the
//! header, and the queue's description in the PC's form. Queues of a
//! device made as `ID3D12Device11` take the newer layout, with two console
//! methods right before `Signal` and every slot from the old `Signal` on
//! two further; both tables have 160 slots. Every live queue is noted in
//! the registry of kinds. A queue made while the submission line runs puts
//! its submissions, signals, waits and presents into it, for the line's
//! thread to do; otherwise the title's threads do them, holding a queue's
//! work behind its waits. Page mappings keep their queue's place either
//! way. Also here: the line, generic over its work, and its work; what
//! queues hold while their waits stand with the line off; the page
//! mappings; and the values written when lists have run.

use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, PoisonError};

use windows::Win32::Graphics::Direct3D12::{
    ID3D12CommandQueue, ID3D12DeviceChild, ID3D12Object, ID3D12Pageable,
};
use windows::core::{GUID, Interface};

use crate::list::handoff;
use crate::list::object::List;
use crate::object::{
    self, Answers, E_INVALIDARG, Kind, Object, S_OK, SLOTS, Table, unwritten_slots,
};

pub mod fallback;
pub mod jobs;
pub mod line;
pub mod pages;
pub mod present;
pub mod registry;
pub mod values;

use fallback::Held;
pub use present::{Present, set_output};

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
    /// What it holds while a wait of its stands, in order, with the line
    /// off.
    held: Mutex<Vec<Held>>,
    /// Whether its work goes into the submission line.
    lined: bool,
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
    /// Takes the queue out of the waiting set and forgets its kind and
    /// its last job in the line once it is let go; what it still holds is
    /// dropped, signals never set, while its work in the line is still
    /// done.
    fn drop(&mut self) {
        let address = Object::<Self>::address_of(self);
        fallback::remove(address);
        registry::forget(address);
        crate::list::beside::forget(address);
        jobs::forget(address);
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
    slots[slot::EXECUTE] = execute as *const ();
    slots[in_layout(slot::EXECUTE_X, newer)] = execute_x as *const ();
    slots[in_layout(slot::SIGNAL, newer)] = signal as *const ();
    slots[in_layout(slot::PRESENT, newer)] = present_x as *const ();
    slots[in_layout(slot::WAIT, newer)] = wait as *const ();
    slots[in_layout(slot::GET_DESC, newer)] = description as *const ();
    slots[in_layout(slot::COPY_PAGE_MAPPINGS, newer)] = pages::copy_page_mappings as *const ();
    slots[in_layout(slot::SIGNAL_2, newer)] = signal_2 as *const ();
    slots
}

/// The table of queues in the old layout.
pub(crate) static OLD: Table = Table(table(false));

/// The table of queues in the newer layout.
pub(crate) static NEWER: Table = Table(table(true));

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
/// hands it to the title as `iid`; its work goes into the submission line
/// when the line is wanted. A queue handed out is noted in the registry of
/// kinds.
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
    unsafe { make_queue(description, newer, jobs::wanted(), iid, out) }
}

/// As [`make`], the queue's work going into the submission line whenever
/// the line's thread runs, whatever its switch: for the tests of the
/// line's work.
///
/// # Safety
///
/// As [`make`].
#[cfg(test)]
pub(crate) unsafe fn make_lined(
    description: Description,
    newer: bool,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    let lined = jobs::line().is_some();
    unsafe { make_queue(description, newer, lined, iid, out) }
}

/// As [`make`], the queue's work going into the submission line when
/// `lined`.
///
/// # Safety
///
/// As [`make`].
unsafe fn make_queue(
    description: Description,
    newer: bool,
    lined: bool,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    let table = if newer { &NEWER } else { &OLD };
    let queue = Queue {
        list_type: description.list_type,
        description,
        held: Mutex::new(Vec::new()),
        lined,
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

/// `GetDesc`, which returns a structure: the console passes the room for
/// it first and the queue second; the description in the PC's form is
/// written to `out`, and `out` given back.
///
/// # Safety
///
/// `out` is null or room for a description; `this` is a live queue.
unsafe extern "system" fn description(first: *mut c_void, second: *mut c_void) -> *mut c_void {
    let (out, this) = object::room_and_object(
        first,
        second,
        &[&OLD, &NEWER],
        "ID3D12CommandQueue::GetDesc",
    );
    if !out.is_null() {
        let queue = unsafe { Object::<Queue>::state(this) };
        unsafe { out.cast::<Description>().write_unaligned(queue.description) };
    }
    out
}

/// Waits the queues were given that were logged so far.
static WAITS_LOGGED: AtomicU32 = AtomicU32::new(0);

/// How many waits are logged.
const WAITS_TOLD: u32 = 8;

/// Whether presents pass waits nothing meets: `RAVANA_WAIT_FORCE`, on
/// unless 0.
pub(crate) fn forces() -> bool {
    WAIT_FORCE.on()
}

/// Whether the queue at `this` puts its work into the submission line.
///
/// # Safety
///
/// `this` is null or a live queue.
unsafe fn lined(this: *mut c_void) -> bool {
    !this.is_null() && unsafe { Object::<Queue>::state(this) }.lined
}

/// Puts the page mappings `mapping` of the queue at `this` behind the work
/// it was given before them and has not done, keeping their place: on a
/// queue on the line behind what it has there, otherwise held behind what
/// it holds. Gives them back when the queue has nothing before them, or
/// `this` is null, to be made at once.
///
/// # Safety
///
/// `this` is null or a live queue.
pub(crate) unsafe fn keep_place(
    this: *mut c_void,
    mapping: pages::Mapping,
) -> Option<pages::Mapping> {
    if this.is_null() {
        return Some(mapping);
    }
    if unsafe { lined(this) } {
        return jobs::map(this.addr(), mapping);
    }
    let queue = unsafe { Object::<Queue>::state(this) };
    let mut held = queue.held.lock().unwrap_or_else(PoisonError::into_inner);
    if held.is_empty() {
        return Some(mapping);
    }
    held.push(Held::Map(mapping));
    None
}

/// `Signal(fence, value)`: on a queue on the line, put behind what the
/// queue has in it, or set now when that is nothing; otherwise held
/// behind what the queue holds, else the fence set now and the queues let
/// release what they hold.
///
/// # Safety
///
/// `this` is a live queue; `fence` is null or a live fence.
unsafe extern "system" fn signal(this: *mut c_void, fence: *mut c_void, value: u64) -> i32 {
    if fence.is_null() {
        return E_INVALIDARG;
    }
    if unsafe { lined(this) } {
        unsafe { jobs::signal(this.addr(), fence, value) };
        return S_OK;
    }
    let queue = unsafe { Object::<Queue>::state(this) };
    {
        let mut held = queue.held.lock().unwrap_or_else(PoisonError::into_inner);
        if !held.is_empty() {
            held.push(unsafe { fallback::signal(fence, value) });
            return S_OK;
        }
    }
    unsafe { crate::fence::set(fence, value) };
    fallback::release(false);
    S_OK
}

/// `Signal2X(fence, value, bottom sync, top sync)`: as `Signal`, the
/// console's sync settings left aside.
///
/// # Safety
///
/// As [`signal`].
unsafe extern "system" fn signal_2(
    this: *mut c_void,
    fence: *mut c_void,
    value: u64,
    _bottom: u32,
    _top: u32,
) -> i32 {
    unsafe { signal(this, fence, value) }
}

/// `Wait(fence, value)`: on the console a queue runs nothing it is given
/// until the fence reaches the value, which is how the title orders work
/// between its queues. On a queue on the line the wait keeps the queue's
/// place in it, whatever comes after it standing there with it and
/// nothing else; otherwise a queue holding anything, or a fence below the
/// value, holds the wait, unless waits are not honoured. A wait for a
/// value reached, with nothing in the line or held, is nothing.
///
/// # Safety
///
/// `this` is a live queue; `fence` is null or a live fence.
unsafe extern "system" fn wait(this: *mut c_void, fence: *mut c_void, value: u64) -> i32 {
    if fence.is_null() {
        return E_INVALIDARG;
    }
    let reached = unsafe { crate::fence::value(fence) };
    if unsafe { lined(this) } {
        let kept = unsafe { jobs::wait(this.addr(), fence, value) };
        if kept && WAITS_LOGGED.fetch_add(1, Ordering::Relaxed) < WAITS_TOLD {
            tracing::debug!(target: "d3d12", queue = format_args!("{:#x}", this.addr()), value, reached, "a queue's wait keeps its place in the line");
        }
        return S_OK;
    }
    let queue = unsafe { Object::<Queue>::state(this) };
    let honoured = fallback::waits_honoured();
    let behind = {
        let mut held = queue.held.lock().unwrap_or_else(PoisonError::into_inner);
        let behind = !held.is_empty() || reached < value;
        if behind && honoured {
            held.push(unsafe { fallback::wait(fence, value) });
        }
        behind
    };
    if behind && WAITS_LOGGED.fetch_add(1, Ordering::Relaxed) < WAITS_TOLD {
        tracing::debug!(target: "d3d12", queue = format_args!("{:#x}", this.addr()), value, reached, "a queue holds its work behind a wait");
    }
    if behind && honoured {
        fallback::add(this.addr());
        fallback::release(false);
    }
    S_OK
}

/// Whether lists submitted with no host device were said.
static NO_HOST_SAID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Submissions cut at waits that were logged so far.
static CUT_SUBMISSIONS_LOGGED: AtomicU32 = AtomicU32::new(0);

/// How many submissions cut at waits are logged.
const CUT_SUBMISSIONS_TOLD: u32 = 8;

/// `ExecuteCommandLists(count, lists)`. On a queue on the line with
/// `RAVANA_THIN` each list's stream takes its PC side out once the calls
/// before are applied, the line holding the submission until they have;
/// otherwise once the lists' calls written down are applied. On a queue on
/// the line the lists' PC sides are taken now and put into the line, for
/// its thread to run.
/// With the line off and lists cut at their waits: when the queue holds
/// nothing, the lists before the first one cut at a wait run at once and
/// are waited for; the rest go behind what the queue holds, part by part,
/// each part behind its waits, and the queues release what they hold; the
/// runs are taken as one for the textures read back behind them
/// (`handoff::read_backs_together`).
/// Without a host device nothing runs, said once. While frame generation
/// runs, a submission may end the simulation of the frame the latency
/// markers await (`crate::upscale::markers`).
///
/// # Safety
///
/// `this` is a live queue; `lists` is null or `count` pointers, each null
/// or a live list.
unsafe extern "system" fn execute(this: *mut c_void, count: u32, lists: *const *mut c_void) {
    crate::upscale::markers::game_submits();
    crate::output::refresh::submitted();
    if lists.is_null() {
        return;
    }
    let Some(host) = crate::host::made() else {
        if !NO_HOST_SAID.swap(true, Ordering::Relaxed) {
            tracing::warn!(target: "d3d12", "the title submits lists with no host device to run them");
        }
        return;
    };
    let length = usize::try_from(count).unwrap_or(0);
    let pointers = unsafe { std::slice::from_raw_parts(lists, length) };
    if crate::list::thin::THIN.on() && unsafe { lined(this) } {
        let written: Vec<usize> = pointers
            .iter()
            .filter(|pointer| !pointer.is_null())
            .map(|pointer| pointer.expose_provenance())
            .collect();
        unsafe { jobs::submit_written(this.addr(), &written, host) };
        crate::memory::tell(host);
        return;
    }
    let titles: Vec<&List> = pointers
        .iter()
        .filter(|pointer| !pointer.is_null())
        .map(|&pointer| unsafe { Object::<List>::state(pointer) })
        .collect();
    for list in &titles {
        list.stream().settle();
    }
    if unsafe { lined(this) } {
        jobs::submit(this.addr(), &titles, host);
        crate::memory::tell(host);
        return;
    }
    let queue = unsafe { Object::<Queue>::state(this) };
    let holds = !queue
        .held
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .is_empty();
    let first = if holds {
        0
    } else {
        titles
            .iter()
            .position(|list| handoff::is_cut(list))
            .unwrap_or(titles.len())
    };
    let mut run = (first > 0).then(|| handoff::whole(&titles[..first], host));
    let mut entries = if first < titles.len() {
        handoff::in_parts(&titles[first..], host)
    } else {
        Vec::new()
    };
    handoff::read_backs_together(
        run.iter_mut()
            .chain(entries.iter_mut().map(|(_, part)| part)),
    );
    if let Some(mut run) = run.filter(|run| !run.is_empty()) {
        run.sent_on(this.addr());
        run.run(host);
    }
    if first < titles.len() {
        if CUT_SUBMISSIONS_LOGGED.fetch_add(1, Ordering::Relaxed) < CUT_SUBMISSIONS_TOLD {
            let waits: usize = entries.iter().map(|(waits, _)| waits.len()).sum();
            tracing::debug!(target: "d3d12", lists = titles.len() - first, parts = entries.len(), waits, "a submission goes behind its waits");
        }
        let mut held = queue.held.lock().unwrap_or_else(PoisonError::into_inner);
        for (waits, mut run) in entries {
            held.extend(waits.into_iter().map(fallback::memory));
            if !run.is_empty() {
                run.sent_on(this.addr());
                held.push(Held::Run(run));
            }
        }
        drop(held);
        fallback::add(this.addr());
    }
    fallback::release(false);
    crate::memory::tell(host);
}

/// `ExecuteCommandListsX(count, lists, frame token, flags)`: as
/// `ExecuteCommandLists`; frames are paced elsewhere.
///
/// # Safety
///
/// As [`execute`].
unsafe extern "system" fn execute_x(
    this: *mut c_void,
    count: u32,
    lists: *const *mut c_void,
    _token: u64,
    _flags: u32,
) {
    unsafe { execute(this, count, lists) };
}

/// Whether presents pass waits nothing meets: `RAVANA_WAIT_FORCE`, on
/// unless 0.
static WAIT_FORCE: ravana_core::switches::Flag = ravana_core::switches::Flag::new(
    "RAVANA_WAIT_FORCE",
    ravana_core::switches::Rule::OnUnlessZero,
);

/// The presents so far.
static PRESENTS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Whether a present with nothing to show it on was said.
static UNSHOWN_SAID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The presents so far.
pub fn presents() -> u64 {
    PRESENTS.load(Ordering::Relaxed)
}

/// Counts a present with nothing presented, for benches whose frames end
/// as a present ends one: what is told by the frame count moves on.
#[cfg(test)]
pub(crate) fn count_present() {
    PRESENTS.fetch_add(1, Ordering::Relaxed);
}

/// When the title last presented, in the room's milliseconds.
static LAST_PRESENT_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The longest gap between presents, in milliseconds, at which the title
/// still counts as presenting frames.
const PRESENTING_GAP_MS: u64 = 100;

/// Whether the title presents frames now: two presents or more so far
/// and the last one within the last 100 ms.
pub fn presenting() -> bool {
    presenting_at(
        presents(),
        LAST_PRESENT_MS.load(Ordering::Relaxed),
        crate::resource::room::now_ms(),
    )
}

/// Whether a title that presented `presents` times, the last at `last`
/// milliseconds, presents frames at `now`: two presents or more, the last
/// within the last 100 ms.
pub const fn presenting_at(presents: u64, last: u64, now: u64) -> bool {
    presents >= 2 && now.saturating_sub(last) <= PRESENTING_GAP_MS
}

/// `PresentX(planes, plane parameters, parameters)`: the present is
/// counted and its time noted, told at frames that are powers of two, and
/// its planes read now, where they are shown kept as the last present's.
/// On a queue on the line it goes behind everything
/// given before it, in every queue, for the line's thread to give to the
/// output, the call returning once no more presents than the line allows
/// are in it; the line passes waits nothing meets itself, once one has
/// stood with the present behind it for `RAVANA_WAIT_FORCE_MS`. With the
/// line off, what the queues hold is released first, forced past waits
/// nothing meets unless `RAVANA_WAIT_FORCE=0`, as waits are not kept
/// across frames, and the present goes to the output at once, below
/// flights' stage 3 once they have all landed. While frame generation
/// runs, the call ends the frame's render submission for the latency
/// markers and its return starts the next frame's simulation
/// (`crate::upscale::markers`); otherwise the frame waits for Ravana's
/// present of it, which ends its render submission for NVIDIA Reflex
/// (`crate::reflex`).
///
/// # Safety
///
/// `this` is null or a live queue.
unsafe extern "system" fn present_x(
    this: *mut c_void,
    planes: u32,
    plane_parameters: *const c_void,
    parameters: *const c_void,
) -> i32 {
    let on_line = unsafe { lined(this) };
    if !on_line {
        fallback::release(WAIT_FORCE.on());
        crate::list::flights::settle_for_present();
    }
    LAST_PRESENT_MS.store(crate::resource::room::now_ms(), Ordering::Relaxed);
    let frame = PRESENTS.fetch_add(1, Ordering::Relaxed) + 1;
    if frame.is_power_of_two() {
        tracing::info!(target: "d3d12", frame, "the title presents");
    }
    let given = present::read(frame, planes, plane_parameters.addr(), parameters.addr());
    present::keep_placements(&given);
    crate::upscale::markers::game_presents(frame);
    crate::reflex::game_presents(frame);
    if on_line {
        jobs::present(this.addr(), given);
    } else {
        show(&given);
    }
    crate::upscale::markers::game_presented(frame);
    S_OK
}

/// Gives the present `given` to the output once one is set; while no
/// output shows the picture, that is said once.
fn show(given: &Present) {
    if !present::show(given) && !UNSHOWN_SAID.swap(true, Ordering::Relaxed) {
        tracing::warn!(target: "d3d12", "the title presents, but the output that shows its picture is not written yet");
    }
}
