//! The copy queue the landing fetches flagged pieces on, spec 03 3.10:
//! with flights in the air a fetch put on the queue that draws runs behind
//! every flight sent since, most of a frame, and everything waiting for
//! the landing waits with it; on a copy queue of its own it runs once its
//! own flights are done, beside later work. Card sides stay common, so
//! the copy queue reads them as they are; a later flight's bytes may be
//! among what it fetches, which that flight's landing then finds merged.
//! `RAVANA_RELAY_COPY=0` keeps fetches on the queue that draws.

use std::sync::{Mutex, PoisonError};

use ravana_core::switches::{Flag, Rule};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMMAND_LIST_TYPE_COPY, D3D12_COMMAND_QUEUE_DESC, D3D12_FENCE_FLAG_NONE,
    ID3D12CommandAllocator, ID3D12CommandList, ID3D12CommandQueue, ID3D12Fence,
    ID3D12GraphicsCommandList,
};
use windows::Win32::System::Threading::{INFINITE, WaitForSingleObject};
use windows::core::Interface;

use crate::error::{GraphicsError, check};
use crate::host::Host;
use crate::residency::Event;

/// Whether fetches go on a copy queue of their own while flights are on:
/// `RAVANA_RELAY_COPY`, on unless 0.
static RELAY_COPY: Flag = Flag::new("RAVANA_RELAY_COPY", Rule::OnUnlessZero);

/// The copy queue, its list and what waits for it.
struct Kit {
    /// The queue.
    queue: ID3D12CommandQueue,
    /// The list's allocator.
    allocator: ID3D12CommandAllocator,
    /// The list, closed between fetches.
    list: ID3D12GraphicsCommandList,
    /// The fence signalled after each fetch.
    fence: ID3D12Fence,
    /// The last value signalled.
    value: u64,
    /// Set when the fence reaches a value waited for.
    event: Event,
}

/// The kit once made, and whether it was refused, which is not asked
/// again.
static KIT: Mutex<(Option<Kit>, bool)> = Mutex::new((None, false));

impl Kit {
    /// The kit, made on `host`'s device.
    ///
    /// # Errors
    ///
    /// [`GraphicsError::Call`] when the device refuses a part.
    fn make(host: &Host) -> Result<Self, GraphicsError> {
        let device = host.device();
        let description = D3D12_COMMAND_QUEUE_DESC {
            Type: D3D12_COMMAND_LIST_TYPE_COPY,
            ..Default::default()
        };
        let queue: ID3D12CommandQueue = check("CreateCommandQueue", unsafe {
            device.CreateCommandQueue(&raw const description)
        })?;
        let allocator: ID3D12CommandAllocator = check("CreateCommandAllocator", unsafe {
            device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_COPY)
        })?;
        let list: ID3D12GraphicsCommandList = check("CreateCommandList", unsafe {
            device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_COPY, &allocator, None)
        })?;
        check("Close", unsafe { list.Close() })?;
        let fence: ID3D12Fence = check("CreateFence", unsafe {
            device.CreateFence(0, D3D12_FENCE_FLAG_NONE)
        })?;
        Ok(Self {
            queue,
            allocator,
            list,
            fence,
            value: 0,
            event: Event::new()?,
        })
    }

    /// Records `record` on the list and runs it on the queue, waiting for
    /// it.
    ///
    /// # Errors
    ///
    /// [`GraphicsError::Call`] when the list, the queue or the fence
    /// refuses.
    fn run(
        &mut self,
        record: impl FnOnce(&ID3D12GraphicsCommandList),
    ) -> Result<(), GraphicsError> {
        check("Reset", unsafe { self.allocator.Reset() })?;
        check("Reset", unsafe { self.list.Reset(&self.allocator, None) })?;
        record(&self.list);
        check("Close", unsafe { self.list.Close() })?;
        let list: ID3D12CommandList = check("a list's base interface", self.list.cast())?;
        unsafe { self.queue.ExecuteCommandLists(&[Some(list)]) };
        self.value += 1;
        check("Signal", unsafe {
            self.queue.Signal(&self.fence, self.value)
        })?;
        if unsafe { self.fence.GetCompletedValue() } < self.value {
            check("SetEventOnCompletion", unsafe {
                self.fence.SetEventOnCompletion(self.value, self.event.0)
            })?;
            let _ = unsafe { WaitForSingleObject(self.event.0, INFINITE) };
        }
        Ok(())
    }
}

/// Records `record` on the copy queue's list and runs it there, waiting:
/// whether it ran. Nothing runs, and false is given, with
/// `RAVANA_RELAY_COPY=0` or when no copy queue can be made, said once.
pub fn run(host: &Host, record: impl FnOnce(&ID3D12GraphicsCommandList)) -> bool {
    if !RELAY_COPY.on() {
        return false;
    }
    let mut kit = KIT.lock().unwrap_or_else(PoisonError::into_inner);
    if kit.0.is_none() && !kit.1 {
        match Kit::make(host) {
            Ok(made) => {
                tracing::info!(target: "d3d12", "the landing fetches what shaders wrote on a copy queue of its own (RAVANA_RELAY_COPY)");
                kit.0 = Some(made);
            }
            Err(error) => {
                tracing::warn!(target: "d3d12", %error, "no copy queue for the landing's fetches: they go on the queue that draws");
                kit.1 = true;
            }
        }
    }
    let Some(made) = kit.0.as_mut() else {
        return false;
    };
    match made.run(record) {
        Ok(()) => true,
        Err(error) => {
            tracing::warn!(target: "d3d12", %error, "a fetch on the copy queue was refused");
            false
        }
    }
}
