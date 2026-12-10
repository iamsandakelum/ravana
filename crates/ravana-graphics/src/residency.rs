//! New memory is resident and mapped before anything names it. While
//! `RAVANA_WAIT_RESIDENT` holds (unless 0), every heap or resource the
//! runtime makes is made not resident and then made resident at once,
//! before it is mapped or named. Memory that lists already sent may reach
//! through descriptor heaps then waits for the system's mapping of it into
//! the card's address space: a 16-byte copy on a private copy queue, which
//! the system starts only once every mapping asked for so far is done,
//! waited for. A resource is resident when made, but its mapping is system
//! work that runs later and that only lists sent after it wait for; a list
//! sent before reads its descriptor heaps as they are and faults on a slot
//! that names new memory, and making memory resident alone came back
//! before the mapping. With `RAVANA_WAIT_RESIDENT=heaps` that is done for
//! heaps and for memory descriptors may name alone: a buffer only lists
//! sent after it use is made resident as it is made, with no call of its
//! own, the lists sent after it waiting for its memory themselves, and a
//! buffer placed in a heap waited for already waits for nothing. Each
//! meter second that made memory resident or waited for mappings says how
//! often and for how long, by what the memory was made for, and how much
//! of it the memory keeper's thread did ahead of need (`crate::memory::
//! keeper`).

use std::cell::Cell;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use ravana_core::switches::Text;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMMAND_LIST_TYPE_COPY, D3D12_COMMAND_QUEUE_DESC, D3D12_FENCE_FLAG_NONE,
    D3D12_HEAP_FLAG_CREATE_NOT_RESIDENT, D3D12_HEAP_FLAG_NONE, D3D12_HEAP_FLAGS,
    D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE, D3D12_HEAP_TYPE_READBACK, D3D12_HEAP_TYPE_UPLOAD,
    D3D12_RESIDENCY_PRIORITY, D3D12_RESIDENCY_PRIORITY_HIGH, D3D12_RESIDENCY_PRIORITY_LOW,
    D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_BUFFER, D3D12_RESOURCE_STATE_COPY_DEST,
    D3D12_RESOURCE_STATE_GENERIC_READ, D3D12_RESOURCE_STATES, D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
    ID3D12CommandAllocator, ID3D12CommandList, ID3D12CommandQueue, ID3D12Device, ID3D12Device1,
    ID3D12Fence, ID3D12GraphicsCommandList, ID3D12Pageable, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::core::{Interface, PCWSTR};

use crate::error::{GraphicsError, check};

/// Which new memory is made resident by hand, and named memory's mapping
/// waited for: `RAVANA_WAIT_RESIDENT`, read by [`Wait::from_text`].
static WAIT_RESIDENT: Text = Text::new("RAVANA_WAIT_RESIDENT");

/// The rule, once read.
static RULE: OnceLock<Wait> = OnceLock::new();

/// Which new memory is made not resident and then resident at once, named
/// memory's mapping waited for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wait {
    /// None, for diagnosis: `0`.
    Never,
    /// Every heap and resource the runtime makes: unset, or anything else.
    Every,
    /// Heaps, and resources descriptors may name: `heaps`. A buffer only
    /// lists sent after it use is made resident as it is made.
    Heaps,
}

impl Wait {
    /// The rule `text` asks for, `None` when unset: `0` none, `heaps` in
    /// any case heaps and named memory alone, anything else every heap and
    /// resource.
    pub fn from_text(text: Option<&str>) -> Self {
        match text {
            Some("0") => Self::Never,
            Some(text) if text.trim().eq_ignore_ascii_case("heaps") => Self::Heaps,
            _ => Self::Every,
        }
    }
}

/// The rule in force.
pub fn rule() -> Wait {
    *RULE.get_or_init(|| Wait::from_text(WAIT_RESIDENT.get()))
}

/// Memory made resident: how often, for how long.
static RESIDENT: Timings = Timings::new();

/// Mappings waited for: how often, for how long.
static MAPPED: Timings = Timings::new();

/// Waits a run of the kit for another wait covered, so they ran nothing.
static SHARED: AtomicU64 = AtomicU64::new(0);

/// Calls between the lines that tell how memory was made resident.
const RESIDENT_EVERY: u64 = 1000;

/// Calls between the lines that tell how mappings were waited for.
const MAPPED_EVERY: u64 = 200;

/// The bytes of each of the kit's two buffers.
const KIT_BYTES: u64 = 256;

/// The bytes the kit copies.
const COPIED: u64 = 16;

/// The longest a wait for mappings may take, in milliseconds.
const WAIT_LIMIT_MS: u32 = 10_000;

/// What new memory is made resident for, as the line a second tells it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Maker {
    /// An upload buffer for lists sent after it.
    Upload,
    /// A buffer of another kind for lists sent after it.
    ForLists,
    /// A buffer descriptors may name.
    Named,
    /// A texture with memory of its own: a copy, a twin or a target.
    Texture,
    /// A block copies of textures are cut from.
    Block,
    /// A heap buffers are cut from.
    Heap,
    /// A buffer host structures lie in.
    Structure,
    /// A window on title memory, in the PC's memory or the card's mapped
    /// memory.
    Window,
}

/// The makers.
const MAKERS: usize = 8;

/// The makers' names in the line a second, in [`Maker`]'s order.
const MAKER_NAMES: [&str; MAKERS] = [
    "upload",
    "for_lists",
    "named",
    "texture",
    "block",
    "heap",
    "structure",
    "window",
];

/// Memory made resident by maker since the run began.
static MADE: [AtomicU64; MAKERS] = [const { AtomicU64::new(0) }; MAKERS];

/// Calls and microseconds of making memory resident by maker since the
/// last line a second.
static SECOND: [[AtomicU64; 2]; MAKERS] =
    [const { [AtomicU64::new(0), AtomicU64::new(0)] }; MAKERS];

/// The longest call making memory resident since the last line a second,
/// in microseconds.
static SECOND_LONGEST: AtomicU64 = AtomicU64::new(0);

/// Mapping waits and their microseconds since the last line a second.
static SECOND_MAPPED: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];

/// Residency calls and mapping waits the memory keeper's thread made since
/// the last line a second, ahead of need.
static SECOND_AHEAD: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];

thread_local! {
    /// Whether this thread is the memory keeper's, whose residency calls and
    /// mapping waits are made ahead of need.
    static KEEPER_THREAD: Cell<bool> = const { Cell::new(false) };
}

/// Marks the calling thread as the memory keeper's: its residency calls
/// and mapping waits are told apart as made ahead.
pub fn keeper_thread() {
    KEEPER_THREAD.set(true);
}

/// Counts a residency call, `at` 0, or a mapping wait, `at` 1, when the
/// calling thread is the memory keeper's.
fn count_ahead(at: usize) {
    if KEEPER_THREAD.get() {
        SECOND_AHEAD[at].fetch_add(1, Ordering::Relaxed);
    }
}

/// Gives the line a second to the meter, once.
static TELLING: std::sync::Once = std::sync::Once::new();

/// Memory made resident for `maker` since the run began.
pub fn made_by(maker: Maker) -> u64 {
    MADE[maker as usize].load(Ordering::Relaxed)
}

/// Says for the second just measured how often memory was made resident
/// and for how long, by maker, with the mapping waits: nothing when
/// neither happened.
fn speak(_frames: u64, _long: bool) {
    let taken: [[u64; 2]; MAKERS] = std::array::from_fn(|maker| {
        [
            SECOND[maker][0].swap(0, Ordering::Relaxed),
            SECOND[maker][1].swap(0, Ordering::Relaxed),
        ]
    });
    let longest = SECOND_LONGEST.swap(0, Ordering::Relaxed);
    let mapped = SECOND_MAPPED[0].swap(0, Ordering::Relaxed);
    let mapped_us = SECOND_MAPPED[1].swap(0, Ordering::Relaxed);
    let ahead = SECOND_AHEAD[0].swap(0, Ordering::Relaxed);
    let mapped_ahead = SECOND_AHEAD[1].swap(0, Ordering::Relaxed);
    let calls: u64 = taken.iter().map(|counts| counts[0]).sum();
    if calls == 0 && mapped == 0 {
        return;
    }
    let micros: u64 = taken.iter().map(|counts| counts[1]).sum();
    let makers = taken
        .iter()
        .zip(MAKER_NAMES)
        .filter(|(counts, _)| counts[0] > 0)
        .map(|(counts, name)| format!("{name} {} ({} ms)", counts[0], counts[1] / 1000))
        .collect::<Vec<_>>()
        .join(", ");
    tracing::info!(target: "d3d12", calls, ms = micros / 1000, longest_us = longest, mapped, mapped_ms = mapped_us / 1000, ahead, mapped_ahead, %makers, "memory made resident this second");
}

/// How often something was done and how long it took, in microseconds.
#[derive(Debug)]
struct Timings {
    /// Calls.
    calls: AtomicU64,
    /// Their time in all.
    total: AtomicU64,
    /// The longest.
    longest: AtomicU64,
}

impl Timings {
    /// None yet.
    const fn new() -> Self {
        Self {
            calls: AtomicU64::new(0),
            total: AtomicU64::new(0),
            longest: AtomicU64::new(0),
        }
    }

    /// Adds a call of `micros` microseconds; the calls so far, its total
    /// and its longest, in microseconds.
    fn add(&self, micros: u64) -> (u64, u64, u64) {
        let calls = self.calls.fetch_add(1, Ordering::Relaxed) + 1;
        let total = self
            .total
            .fetch_add(micros, Ordering::Relaxed)
            .saturating_add(micros);
        let longest = self
            .longest
            .fetch_max(micros, Ordering::Relaxed)
            .max(micros);
        (calls, total, longest)
    }
}

/// Whether new heaps and resources are made not resident and then
/// resident at once.
pub fn wanted() -> bool {
    rule() != Wait::Never
}

/// Whether a buffer only lists sent after it use is made not resident and
/// then resident at once too, as every resource is by default; with
/// `RAVANA_WAIT_RESIDENT=heaps` it is made resident as it is made.
pub fn lists_by_hand() -> bool {
    rule() == Wait::Every
}

/// The flags a heap or resource is made with: `flags`, made not resident
/// while the rule holds.
pub fn heap_flags(flags: D3D12_HEAP_FLAGS) -> D3D12_HEAP_FLAGS {
    if wanted() {
        flags | D3D12_HEAP_FLAG_CREATE_NOT_RESIDENT
    } else {
        flags
    }
}

/// Whether a residency call or priority given a placed resource was told.
static PLACED_TOLD: AtomicBool = AtomicBool::new(false);

/// Whether `object` is a resource placed in memory Ravana keeps, a buffer
/// cut from a kept heap, a texture cut from a block or a copy placed in a
/// heap of the alias pool's: it takes no residency call or priority of its
/// own, as its heap took them, and the device is removed for an invalid
/// call when it is given one. Warned of the first time.
fn placed(object: &ID3D12Pageable) -> bool {
    let placed = object.cast::<ID3D12Resource>().is_ok_and(|resource| {
        crate::memory::heaps::is_cut(&resource)
            || crate::resource::pool::pooled(&resource)
            || crate::resource::shared::placed(&resource)
    });
    if placed && !PLACED_TOLD.swap(true, Ordering::Relaxed) {
        tracing::warn!(target: "d3d12", "a resource placed in memory Ravana keeps was given a residency call or priority of its own; its heap holds both, so the call is left out");
    }
    placed
}

/// Makes `object`, new memory made for `maker`, resident on `device` while
/// the rule holds; counted and timed by maker, told every 1,000 calls and
/// in a line each meter second that had any. A resource placed in memory
/// Ravana keeps is left out, as its heap was made resident.
///
/// # Errors
///
/// [`GraphicsError::Call`] when the device refuses.
pub fn make_resident(
    device: &ID3D12Device,
    object: &ID3D12Pageable,
    maker: Maker,
) -> Result<(), GraphicsError> {
    if !wanted() || placed(object) {
        return Ok(());
    }
    TELLING.call_once(|| crate::output::meter::add_speaker(speak));
    let started = Instant::now();
    check("MakeResident", unsafe {
        device.MakeResident(&[Some(object.clone())])
    })?;
    let micros = u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);
    crate::output::frame_records::add(
        crate::output::frame_records::Event::Resident,
        started.elapsed(),
    );
    let (calls, total, longest) = RESIDENT.add(micros);
    MADE[maker as usize].fetch_add(1, Ordering::Relaxed);
    SECOND[maker as usize][0].fetch_add(1, Ordering::Relaxed);
    SECOND[maker as usize][1].fetch_add(micros, Ordering::Relaxed);
    SECOND_LONGEST.fetch_max(micros, Ordering::Relaxed);
    count_ahead(0);
    if calls.is_multiple_of(RESIDENT_EVERY) {
        tracing::info!(target: "d3d12", calls, total_ms = total / 1000, longest_us = longest, "memory made resident before it is named");
    }
    Ok(())
}

/// How readily the system moves memory out of the card's own once the
/// process stands past its budget: what the card reads most stays, what it
/// can best read from the PC's memory goes first; memory given no priority
/// is the system's normal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Priority {
    /// Goes before memory of the normal priority: the blocks streamed and
    /// game-filled textures are cut from, and streamed levels made apart.
    Low,
    /// Goes after it: render targets, depth and textures shaders write.
    High,
}

/// Objects given each priority since the run began, low then high.
static PRIORITISED: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];

/// Objects given each priority since the run began: low, then high.
pub fn prioritised() -> (u64, u64) {
    (
        PRIORITISED[0].load(Ordering::Relaxed),
        PRIORITISED[1].load(Ordering::Relaxed),
    )
}

/// The value the system takes for `priority`.
const fn value_of(priority: Priority) -> D3D12_RESIDENCY_PRIORITY {
    match priority {
        Priority::Low => D3D12_RESIDENCY_PRIORITY_LOW,
        Priority::High => D3D12_RESIDENCY_PRIORITY_HIGH,
    }
}

/// Gives `object`, new memory on `device`, `priority`, counted; nothing
/// where the device takes no priorities or refuses, nor for a resource
/// placed in memory Ravana keeps, whose heap takes the priority.
pub fn prioritise(device: &ID3D12Device, object: &ID3D12Pageable, priority: Priority) {
    if placed(object) {
        return;
    }
    let Ok(device) = device.cast::<ID3D12Device1>() else {
        return;
    };
    let objects = [Some(object.clone())];
    let values = [value_of(priority)];
    let given = unsafe { device.SetResidencyPriority(1, objects.as_ptr(), values.as_ptr()) };
    if given.is_ok() {
        let at = match priority {
            Priority::Low => 0,
            Priority::High => 1,
        };
        PRIORITISED[at].fetch_add(1, Ordering::Relaxed);
    }
}

/// An auto-reset event, closed when dropped; one thread at a time waits
/// on it.
#[derive(Debug)]
pub(crate) struct Event(pub(crate) HANDLE);

unsafe impl Send for Event {}

unsafe impl Sync for Event {}

impl Event {
    /// A new auto-reset event, not set.
    ///
    /// # Errors
    ///
    /// [`GraphicsError::Call`] when Windows makes none.
    pub(crate) fn new() -> Result<Self, GraphicsError> {
        check("CreateEventW", unsafe {
            CreateEventW(None, false, false, PCWSTR::null())
        })
        .map(Self)
    }
}

impl Drop for Event {
    /// Closes the handle.
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// What waits for the card's mappings: a private copy queue, a closed list
/// copying 16 bytes between two small buffers, a fence and its last value.
#[derive(Debug)]
struct Kit {
    /// The queue.
    queue: ID3D12CommandQueue,
    /// The list's allocator, kept while the list is.
    _allocator: ID3D12CommandAllocator,
    /// The closed list.
    list: ID3D12CommandList,
    /// The buffers it copies between, kept while the list is.
    _buffers: [ID3D12Resource; 2],
    /// The fence signalled after each copy.
    fence: ID3D12Fence,
    /// The last value signalled.
    last: u64,
    /// Set when the fence reaches a value waited for.
    event: Event,
}

/// A buffer of `bytes` in a heap of type `heap`, in state `state`.
///
/// # Errors
///
/// [`GraphicsError::Call`] when the device refuses.
pub(crate) fn buffer(
    device: &ID3D12Device,
    heap: D3D12_HEAP_TYPE,
    bytes: u64,
    state: D3D12_RESOURCE_STATES,
) -> Result<ID3D12Resource, GraphicsError> {
    let properties = D3D12_HEAP_PROPERTIES {
        Type: heap,
        ..Default::default()
    };
    let description = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: bytes,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    let mut made: Option<ID3D12Resource> = None;
    check("CreateCommittedResource", unsafe {
        device.CreateCommittedResource(
            &raw const properties,
            D3D12_HEAP_FLAG_NONE,
            &raw const description,
            state,
            None,
            &raw mut made,
        )
    })?;
    made.ok_or(GraphicsError::Call {
        call: "CreateCommittedResource",
        source: windows::core::Error::empty(),
    })
}

impl Kit {
    /// The kit, made on `device`.
    ///
    /// # Errors
    ///
    /// [`GraphicsError::Call`] when the device refuses a part.
    fn make(device: &ID3D12Device) -> Result<Self, GraphicsError> {
        let description = D3D12_COMMAND_QUEUE_DESC {
            Type: D3D12_COMMAND_LIST_TYPE_COPY,
            ..Default::default()
        };
        let queue: ID3D12CommandQueue = check("CreateCommandQueue", unsafe {
            device.CreateCommandQueue(&raw const description)
        })?;
        crate::removal::name(&queue, || String::from("the mapping check's copy queue"));
        let allocator: ID3D12CommandAllocator = check("CreateCommandAllocator", unsafe {
            device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_COPY)
        })?;
        let source = buffer(
            device,
            D3D12_HEAP_TYPE_UPLOAD,
            KIT_BYTES,
            D3D12_RESOURCE_STATE_GENERIC_READ,
        )?;
        let target = buffer(
            device,
            D3D12_HEAP_TYPE_READBACK,
            KIT_BYTES,
            D3D12_RESOURCE_STATE_COPY_DEST,
        )?;
        let list: ID3D12GraphicsCommandList = check("CreateCommandList", unsafe {
            device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_COPY, &allocator, None)
        })?;
        crate::removal::name(&list, || String::from("the mapping check's list"));
        unsafe { list.CopyBufferRegion(&target, 0, &source, 0, COPIED) };
        check("Close", unsafe { list.Close() })?;
        let fence: ID3D12Fence = check("CreateFence", unsafe {
            device.CreateFence(0, D3D12_FENCE_FLAG_NONE)
        })?;
        let event = Event::new()?;
        Ok(Self {
            queue,
            _allocator: allocator,
            list: check("a list's base interface", list.cast())?,
            _buffers: [source, target],
            fence,
            last: 0,
            event,
        })
    }

    /// Sends the copy and waits for it.
    ///
    /// # Errors
    ///
    /// [`GraphicsError::Call`] when the queue or fence refuses, and
    /// [`GraphicsError::Timeout`] when the copy takes over ten seconds.
    fn run(&mut self) -> Result<(), GraphicsError> {
        unsafe { self.queue.ExecuteCommandLists(&[Some(self.list.clone())]) };
        crate::failure::if_lost(|| String::from("the mapping check's copy"));
        self.last += 1;
        check("Signal", unsafe {
            self.queue.Signal(&self.fence, self.last)
        })?;
        if unsafe { self.fence.GetCompletedValue() } >= self.last {
            return Ok(());
        }
        check("SetEventOnCompletion", unsafe {
            self.fence.SetEventOnCompletion(self.last, self.event.0)
        })?;
        let deadline = Instant::now() + Duration::from_millis(u64::from(WAIT_LIMIT_MS));
        while unsafe { self.fence.GetCompletedValue() } < self.last {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(GraphicsError::Timeout {
                    what: "a wait for the card's mappings",
                    seconds: u64::from(WAIT_LIMIT_MS / 1000),
                });
            }
            let millis = u32::try_from(left.as_millis())
                .unwrap_or(WAIT_LIMIT_MS)
                .max(1);
            let _ = unsafe { WaitForSingleObject(self.event.0, millis) };
        }
        Ok(())
    }
}

/// Waits for the card's mappings of one device, its kit made at the first
/// wait.
#[derive(Debug, Default)]
pub struct MappedWait {
    /// The kit, once made.
    kit: Mutex<Option<Kit>>,
    /// Waits asked for so far.
    asked: AtomicU64,
    /// The waits asked for before the last kit run began, all of them
    /// covered by it.
    covered: AtomicU64,
}

impl MappedWait {
    /// Waits until the system has made every mapping into the card's
    /// address space it was asked for on `device` so far; nothing while
    /// the rule does not hold. One run of the kit covers every wait asked
    /// for before it began, so a wait finding a later run done, or done
    /// while it waited for the kit, runs nothing. Counted, timed, and told
    /// at the first and every 200th wait.
    ///
    /// # Errors
    ///
    /// [`GraphicsError::Call`] when the kit cannot be made or run, and
    /// [`GraphicsError::Timeout`] when the copy takes over ten seconds.
    pub fn wait(&self, device: &ID3D12Device) -> Result<(), GraphicsError> {
        if !wanted() {
            return Ok(());
        }
        TELLING.call_once(|| crate::output::meter::add_speaker(speak));
        let started = Instant::now();
        let ticket = self.asked.fetch_add(1, Ordering::AcqRel) + 1;
        if !self.run_for(device, ticket)? {
            SHARED.fetch_add(1, Ordering::Relaxed);
        }
        let micros = u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);
        crate::output::frame_records::add(
            crate::output::frame_records::Event::Mapping,
            started.elapsed(),
        );
        SECOND_MAPPED[0].fetch_add(1, Ordering::Relaxed);
        SECOND_MAPPED[1].fetch_add(micros, Ordering::Relaxed);
        count_ahead(1);
        let (calls, total, longest) = MAPPED.add(micros);
        if calls == 1 || calls.is_multiple_of(MAPPED_EVERY) {
            let shared = SHARED.load(Ordering::Relaxed);
            tracing::info!(target: "d3d12", calls, shared, total_ms = total / 1000, longest_us = longest, "the card's mappings waited for");
        }
        Ok(())
    }

    /// The waits asked for so far, and how many of them the last run of
    /// the kit covered.
    pub fn counts(&self) -> (u64, u64) {
        (
            self.asked.load(Ordering::Acquire),
            self.covered.load(Ordering::Acquire),
        )
    }

    /// Runs the kit for the wait numbered `ticket` unless a run that began
    /// after it was asked for is done, checked again once the kit is
    /// free; whether it ran.
    ///
    /// # Errors
    ///
    /// As [`MappedWait::wait`].
    fn run_for(&self, device: &ID3D12Device, ticket: u64) -> Result<bool, GraphicsError> {
        if self.covered.load(Ordering::Acquire) >= ticket {
            return Ok(false);
        }
        let mut kit = self.kit.lock().unwrap_or_else(PoisonError::into_inner);
        if self.covered.load(Ordering::Acquire) >= ticket {
            return Ok(false);
        }
        let kit = match &mut *kit {
            Some(kit) => kit,
            empty => empty.insert(Kit::make(device)?),
        };
        let covering = self.asked.load(Ordering::Acquire);
        kit.run()?;
        self.covered.fetch_max(covering, Ordering::AcqRel);
        Ok(true)
    }
}
