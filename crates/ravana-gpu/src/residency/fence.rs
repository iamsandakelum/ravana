//! New memory of the card is mapped into its address space by work of the
//! system's that runs after the memory is made, so lists already on the
//! card may meet it unmapped. A copy of a few bytes sent to a queue of
//! Ravana's own after the memory was made, and waited for, tells that
//! every mapping asked for before it is done: one such round covers every
//! allocation counted before it.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

use windows::Win32::Foundation::HANDLE;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMMAND_LIST_TYPE_COPY, D3D12_COMMAND_QUEUE_DESC, D3D12_FENCE_FLAG_NONE,
    D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE, D3D12_HEAP_TYPE_READBACK,
    D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_BUFFER,
    D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_GENERIC_READ, D3D12_RESOURCE_STATES,
    D3D12_TEXTURE_LAYOUT_ROW_MAJOR, ID3D12CommandAllocator, ID3D12CommandList, ID3D12CommandQueue,
    ID3D12Device, ID3D12Fence, ID3D12GraphicsCommandList, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use windows::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};
use windows::core::Interface;

/// Allocations of the card's memory counted so far.
static ALLOCATED: AtomicU64 = AtomicU64::new(0);

/// The allocations a finished round covers: every one counted before it.
static COVERED: AtomicU64 = AtomicU64::new(0);

/// Rounds run, and the microseconds they took in all.
static ROUNDS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// The queue rounds run on, made the first time.
static ASIDE: Mutex<Option<Aside>> = Mutex::new(None);

/// A copy queue of Ravana's own with a list that copies 16 bytes.
#[derive(Debug)]
struct Aside {
    /// The queue.
    queue: ID3D12CommandQueue,
    /// The list, recorded once and run each round.
    list: ID3D12CommandList,
    /// Signalled after each round.
    fence: ID3D12Fence,
    /// Set when the fence reaches the value waited for.
    event: HANDLE,
    /// The last value signalled.
    value: u64,
    /// The allocator and both buffers the list names, kept.
    _kept: (ID3D12CommandAllocator, [ID3D12Resource; 2]),
}

unsafe impl Send for Aside {}

/// Counts a new allocation of the card's memory: a heap, or a committed
/// resource. Its number, which [`ensure_mapped`] takes.
pub(crate) fn allocated() -> u64 {
    ALLOCATED.fetch_add(1, Ordering::AcqRel) + 1
}

/// Whether allocation `allocation` is known mapped without a round.
pub(crate) fn covered(allocation: u64) -> bool {
    allocation == 0 || COVERED.load(Ordering::Acquire) >= allocation
}

/// Rounds run so far, and the milliseconds they took.
pub(crate) fn rounds() -> (u64, u64) {
    (
        ROUNDS[0].load(Ordering::Relaxed),
        ROUNDS[1].load(Ordering::Relaxed) / 1000,
    )
}

/// Returns once allocation `allocation`, and every one counted before it,
/// is mapped for every queue: at once when a round already covered it,
/// else after a round of its own. False when no round could run.
pub(crate) fn ensure_mapped(allocation: u64) -> bool {
    if covered(allocation) {
        return true;
    }
    let mut aside = ASIDE.lock().unwrap_or_else(PoisonError::into_inner);
    if covered(allocation) {
        return true;
    }
    if aside.is_none() {
        *aside = crate::host::host().and_then(|host| Aside::new(host.device()));
    }
    let Some(aside) = aside.as_mut() else {
        return false;
    };
    let upto = ALLOCATED.load(Ordering::Acquire);
    let started = std::time::Instant::now();
    if !aside.round() {
        return false;
    }
    COVERED.fetch_max(upto, Ordering::AcqRel);
    ROUNDS[0].fetch_add(1, Ordering::Relaxed);
    ROUNDS[1].fetch_add(
        u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX),
        Ordering::Relaxed,
    );
    true
}

/// A buffer of 256 bytes in a heap of type `kind`, in state `state`.
fn buffer(
    device: &ID3D12Device,
    kind: D3D12_HEAP_TYPE,
    state: D3D12_RESOURCE_STATES,
) -> Option<ID3D12Resource> {
    let heap = D3D12_HEAP_PROPERTIES {
        Type: kind,
        ..Default::default()
    };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: 256,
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
    unsafe {
        device.CreateCommittedResource(
            &raw const heap,
            D3D12_HEAP_FLAG_NONE,
            &raw const desc,
            state,
            None,
            &raw mut made,
        )
    }
    .ok()?;
    made
}

impl Aside {
    /// The queue, its list and fence on `device`; `None` when the device
    /// refuses one, which is logged.
    fn new(device: &ID3D12Device) -> Option<Self> {
        let made = Self::make(device);
        if made.is_none() {
            tracing::warn!(target: "d3d12", "no queue to tell when new card memory is mapped");
        }
        made
    }

    /// As [`Aside::new`], unlogged.
    fn make(device: &ID3D12Device) -> Option<Self> {
        let from = buffer(
            device,
            D3D12_HEAP_TYPE_UPLOAD,
            D3D12_RESOURCE_STATE_GENERIC_READ,
        )?;
        let to = buffer(
            device,
            D3D12_HEAP_TYPE_READBACK,
            D3D12_RESOURCE_STATE_COPY_DEST,
        )?;
        let desc = D3D12_COMMAND_QUEUE_DESC {
            Type: D3D12_COMMAND_LIST_TYPE_COPY,
            ..Default::default()
        };
        let queue: ID3D12CommandQueue =
            unsafe { device.CreateCommandQueue(&raw const desc) }.ok()?;
        let allocator: ID3D12CommandAllocator =
            unsafe { device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_COPY) }.ok()?;
        let list: ID3D12GraphicsCommandList =
            unsafe { device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_COPY, &allocator, None) }
                .ok()?;
        unsafe { list.CopyBufferRegion(&to, 0, &from, 0, 16) };
        unsafe { list.Close() }.ok()?;
        let fence: ID3D12Fence = unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.ok()?;
        let event = unsafe { CreateEventW(None, false, false, None) }.ok()?;
        Some(Self {
            queue,
            list: list.cast().ok()?,
            fence,
            event,
            value: 0,
            _kept: (allocator, [from, to]),
        })
    }

    /// Runs the copy and waits for it; whether it ran.
    fn round(&mut self) -> bool {
        unsafe { self.queue.ExecuteCommandLists(&[Some(self.list.clone())]) };
        self.value += 1;
        if unsafe { self.queue.Signal(&self.fence, self.value) }.is_err() {
            return false;
        }
        while unsafe { self.fence.GetCompletedValue() } < self.value {
            if unsafe { self.fence.SetEventOnCompletion(self.value, self.event) }.is_err() {
                return false;
            }
            let _ = unsafe { WaitForSingleObject(self.event, INFINITE) };
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::{allocated, covered, ensure_mapped};

    /// A round covers every allocation counted before it, and one counted
    /// after is covered by the next.
    #[test]
    fn rounds_cover_earlier_allocations() {
        let Some(_card) = crate::host::card() else {
            return;
        };
        let first = allocated();
        let second = allocated();
        assert!(ensure_mapped(first));
        assert!(covered(second));
        let third = allocated();
        assert!(ensure_mapped(third));
        assert!(covered(third));
        assert!(covered(0));
    }
}
