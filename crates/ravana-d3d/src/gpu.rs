//! A Direct3D 12 device with one direct queue that runs work to completion.

use windows::Win32::Foundation::{CloseHandle, E_POINTER, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMMAND_LIST_TYPE_DIRECT, D3D12_COMMAND_QUEUE_DESC, D3D12_FENCE_FLAG_NONE,
    D3D12CreateDevice, ID3D12CommandAllocator, ID3D12CommandList, ID3D12CommandQueue, ID3D12Device,
    ID3D12Fence, ID3D12GraphicsCommandList,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE,
    IDXGIAdapter4, IDXGIFactory6,
};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::core::{Interface, PCWSTR};

use crate::commands::Commands;
use crate::error::check;
use crate::{D3dError, D3dResult};

/// The longest [`Gpu::run`] waits for the GPU, in milliseconds: work that
/// takes longer fails instead of holding its caller for ever.
pub(crate) const RUN_LIMIT_MS: u32 = 60_000;

/// A device on the high-performance adapter with one direct queue.
#[derive(Debug)]
pub struct Gpu {
    /// The device.
    device: ID3D12Device,
    /// The direct queue.
    queue: ID3D12CommandQueue,
    /// Allocator reused by every run.
    allocator: ID3D12CommandAllocator,
    /// Command list reused by every run.
    list: ID3D12GraphicsCommandList,
    /// Completion fence.
    fence: ID3D12Fence,
    /// Last value signalled on the fence.
    fence_value: u64,
    /// Event set when the fence reaches a value.
    event: HANDLE,
    /// Queue timestamp ticks per second.
    timestamp_frequency: u64,
}

impl Gpu {
    /// Creates a device on the adapter DXGI ranks first for high performance.
    ///
    /// # Errors
    ///
    /// Returns an error when no Direct3D 12 device can be created.
    pub fn new() -> D3dResult<Self> {
        let factory: IDXGIFactory6 = check("CreateDXGIFactory2", unsafe {
            CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0))
        })?;
        let adapter: IDXGIAdapter4 = check("EnumAdapterByGpuPreference", unsafe {
            factory.EnumAdapterByGpuPreference(0, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE)
        })?;
        let mut device: Option<ID3D12Device> = None;
        check("D3D12CreateDevice", unsafe {
            D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_12_0, &raw mut device)
        })?;
        let device = device.ok_or_else(|| D3dError::new("D3D12CreateDevice", E_POINTER.into()))?;
        Self::with_device(device)
    }

    /// One direct queue, with what runs work on it, on an existing
    /// `device`.
    ///
    /// # Errors
    ///
    /// Returns an error when the device refuses the queue or its parts.
    pub fn with_device(device: ID3D12Device) -> D3dResult<Self> {
        let queue_desc = D3D12_COMMAND_QUEUE_DESC {
            Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
            ..Default::default()
        };
        let queue: ID3D12CommandQueue = check("CreateCommandQueue", unsafe {
            device.CreateCommandQueue(&raw const queue_desc)
        })?;
        let allocator: ID3D12CommandAllocator = check("CreateCommandAllocator", unsafe {
            device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)
        })?;
        let list: ID3D12GraphicsCommandList = check("CreateCommandList", unsafe {
            device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)
        })?;
        check("Close", unsafe { list.Close() })?;
        let fence: ID3D12Fence = check("CreateFence", unsafe {
            device.CreateFence(0, D3D12_FENCE_FLAG_NONE)
        })?;
        let event = check("CreateEventW", unsafe {
            CreateEventW(None, false, false, PCWSTR::null())
        })?;
        let timestamp_frequency = check("GetTimestampFrequency", unsafe {
            queue.GetTimestampFrequency()
        })?;
        Ok(Self {
            device,
            queue,
            allocator,
            list,
            fence,
            fence_value: 0,
            event,
            timestamp_frequency,
        })
    }

    /// The device.
    pub fn device(&self) -> &ID3D12Device {
        &self.device
    }

    /// Queue timestamp ticks per second.
    pub fn timestamp_frequency(&self) -> u64 {
        self.timestamp_frequency
    }

    /// Records commands with `record`, executes them and waits until they
    /// finish, for a minute at most.
    ///
    /// # Errors
    ///
    /// Returns an error when recording, submission or the wait fails or the
    /// device was lost doing the work, and [`D3dError::Timeout`] when the
    /// GPU has not finished in time.
    pub fn run(&mut self, record: impl FnOnce(&mut Commands<'_>)) -> D3dResult<()> {
        check("Reset", unsafe { self.allocator.Reset() })?;
        check("Reset", unsafe { self.list.Reset(&self.allocator, None) })?;
        record(&mut Commands::new(&self.list));
        check("Close", unsafe { self.list.Close() })?;
        let list: ID3D12CommandList = check("cast", self.list.cast())?;
        unsafe { self.queue.ExecuteCommandLists(&[Some(list)]) };
        self.fence_value += 1;
        check("Signal", unsafe {
            self.queue.Signal(&self.fence, self.fence_value)
        })?;
        check("SetEventOnCompletion", unsafe {
            self.fence
                .SetEventOnCompletion(self.fence_value, self.event)
        })?;
        let waited = unsafe { WaitForSingleObject(self.event, RUN_LIMIT_MS) };
        if waited != WAIT_OBJECT_0 {
            return Err(D3dError::Timeout(RUN_LIMIT_MS / 1000));
        }
        check("GetDeviceRemovedReason", unsafe {
            self.device.GetDeviceRemovedReason()
        })
    }
}

impl Drop for Gpu {
    /// Closes the completion event.
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.event) };
    }
}
