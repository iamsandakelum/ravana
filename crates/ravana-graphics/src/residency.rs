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
//! before the mapping.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use ravana_core::switches::{Flag, Rule};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMMAND_LIST_TYPE_COPY, D3D12_COMMAND_QUEUE_DESC, D3D12_FENCE_FLAG_NONE,
    D3D12_HEAP_FLAG_CREATE_NOT_RESIDENT, D3D12_HEAP_FLAG_NONE, D3D12_HEAP_FLAGS,
    D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE, D3D12_HEAP_TYPE_READBACK, D3D12_HEAP_TYPE_UPLOAD,
    D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_BUFFER, D3D12_RESOURCE_STATE_COPY_DEST,
    D3D12_RESOURCE_STATE_GENERIC_READ, D3D12_RESOURCE_STATES, D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
    ID3D12CommandAllocator, ID3D12CommandList, ID3D12CommandQueue, ID3D12Device, ID3D12Fence,
    ID3D12GraphicsCommandList, ID3D12Pageable, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::core::{Interface, PCWSTR};

use crate::error::{GraphicsError, check};

/// Whether new memory is made resident, and its mapping waited for.
static WAIT_RESIDENT: Flag = Flag::new("RAVANA_WAIT_RESIDENT", Rule::OnUnlessZero);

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

    /// Adds a call since `started`; the calls so far, its total and its
    /// longest, in microseconds.
    fn add(&self, started: Instant) -> (u64, u64, u64) {
        let micros = u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);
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
    WAIT_RESIDENT.on()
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

/// Makes `object` resident on `device` while the rule holds; counted and
/// timed, and told every 1,000 calls.
///
/// # Errors
///
/// [`GraphicsError::Call`] when the device refuses.
pub fn make_resident(device: &ID3D12Device, object: &ID3D12Pageable) -> Result<(), GraphicsError> {
    if !wanted() {
        return Ok(());
    }
    let started = Instant::now();
    check("MakeResident", unsafe {
        device.MakeResident(&[Some(object.clone())])
    })?;
    let (calls, total, longest) = RESIDENT.add(started);
    if calls.is_multiple_of(RESIDENT_EVERY) {
        tracing::info!(target: "d3d12", calls, total_ms = total / 1000, longest_us = longest, "memory made resident before it is named");
    }
    Ok(())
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
        let started = Instant::now();
        let ticket = self.asked.fetch_add(1, Ordering::AcqRel) + 1;
        if !self.run_for(device, ticket)? {
            SHARED.fetch_add(1, Ordering::Relaxed);
        }
        let (calls, total, longest) = MAPPED.add(started);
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
