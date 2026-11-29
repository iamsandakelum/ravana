//! Frames shown in the game's window: a swap chain on the PC's graphics
//! device, driven by the game's own presents from a thread of its own, so
//! the game's render thread never waits on the display. Until the game's
//! drawing is translated, each frame shown is black.

use std::mem::ManuallyDrop;
use std::sync::{Condvar, Mutex, MutexGuard, Once, PoisonError};

use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, RECT};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMMAND_LIST_TYPE_DIRECT, D3D12_COMMAND_QUEUE_DESC, D3D12_CPU_DESCRIPTOR_HANDLE,
    D3D12_DESCRIPTOR_HEAP_DESC, D3D12_DESCRIPTOR_HEAP_TYPE_RTV, D3D12_FENCE_FLAG_NONE,
    D3D12_RESOURCE_BARRIER, D3D12_RESOURCE_BARRIER_0, D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
    D3D12_RESOURCE_BARRIER_FLAG_NONE, D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
    D3D12_RESOURCE_STATE_PRESENT, D3D12_RESOURCE_STATE_RENDER_TARGET, D3D12_RESOURCE_STATES,
    D3D12_RESOURCE_TRANSITION_BARRIER, ID3D12CommandAllocator, ID3D12CommandList,
    ID3D12CommandQueue, ID3D12DescriptorHeap, ID3D12Device, ID3D12Fence, ID3D12GraphicsCommandList,
    ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, DXGI_MWA_NO_ALT_ENTER, DXGI_PRESENT,
    DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_CHAIN_FLAG,
    DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT, DXGI_SWAP_EFFECT_FLIP_DISCARD,
    DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIFactory1, IDXGIFactory2, IDXGISwapChain2,
    IDXGISwapChain3,
};
use windows::Win32::System::Threading::{
    CreateEventW, INFINITE, WaitForSingleObject, WaitForSingleObjectEx,
};
use windows::Win32::UI::WindowsAndMessaging::GetClientRect;
use windows::core::Interface;

use crate::host;

/// Buffers the swap chain cycles through.
const BUFFERS: u32 = 3;

/// How long a present waits for the display at most, in milliseconds.
const DISPLAY_WAIT_MS: u32 = 1000;

/// The colour shown until the game's frames are.
const BLANK: [f32; 4] = [0.0, 0.0, 0.0, 1.0];

/// Frames the game has finished, and woken as each one is.
static FRAMES: (Mutex<u64>, Condvar) = (Mutex::new(0), Condvar::new());

/// A lock, whether or not a panicking thread held it.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Starts showing frames in `window`, once.
pub(crate) fn start(window: usize) {
    static STARTED: Once = Once::new();
    STARTED.call_once(|| {
        let spawned = std::thread::Builder::new()
            .name(String::from("ravana present"))
            .spawn(move || serve(window));
        if let Err(error) = spawned {
            tracing::error!(target: "d3d12", %error, "no thread to show frames");
        }
    });
}

/// Tells the presenter the game has finished a frame.
pub(crate) fn frame() {
    *lock(&FRAMES.0) += 1;
    FRAMES.1.notify_one();
}

/// The presenter's thread: one frame shown for each the game finishes,
/// skipping those it falls behind on.
fn serve(window: usize) {
    let window = HWND(std::ptr::with_exposed_provenance_mut(window));
    let mut presenter = match Presenter::new(window) {
        Ok(presenter) => presenter,
        Err(error) => {
            tracing::error!(target: "d3d12", %error, "frames cannot be shown in the game's window");
            return;
        }
    };
    let mut shown = 0_u64;
    loop {
        shown = *FRAMES
            .1
            .wait_while(lock(&FRAMES.0), |frames| *frames == shown)
            .unwrap_or_else(PoisonError::into_inner);
        if let Err(error) = presenter.present() {
            tracing::warn!(target: "d3d12", %error, "a frame could not be shown");
        }
    }
}

/// The client size of `window`.
fn client_size(window: HWND) -> (u32, u32) {
    let mut area = RECT::default();
    if unsafe { GetClientRect(window, &raw mut area) }.is_err() {
        return (0, 0);
    }
    (
        u32::try_from(area.right - area.left).unwrap_or(0),
        u32::try_from(area.bottom - area.top).unwrap_or(0),
    )
}

/// A barrier moving all of `resource` from `before` to `after`. It does not
/// hold a reference of its own to the resource.
fn transition(
    resource: &ID3D12Resource,
    before: D3D12_RESOURCE_STATES,
    after: D3D12_RESOURCE_STATES,
) -> D3D12_RESOURCE_BARRIER {
    D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            Transition: ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                pResource: unsafe {
                    std::mem::transmute_copy::<ID3D12Resource, ManuallyDrop<Option<ID3D12Resource>>>(
                        resource,
                    )
                },
                Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                StateBefore: before,
                StateAfter: after,
            }),
        },
    }
}

/// The swap chain in the game's window and what drawing into it takes.
struct Presenter {
    /// The window.
    window: HWND,
    /// The device.
    device: ID3D12Device,
    /// The queue frames are shown from.
    queue: ID3D12CommandQueue,
    /// The swap chain.
    swap_chain: IDXGISwapChain3,
    /// Signalled when the display can take another frame.
    waitable: HANDLE,
    /// Render target views of the buffers.
    targets: ID3D12DescriptorHeap,
    /// The size of one render target view.
    target_size: usize,
    /// The swap chain's buffers.
    buffers: Vec<ID3D12Resource>,
    /// An allocator per buffer.
    allocators: Vec<ID3D12CommandAllocator>,
    /// The list frames are recorded in.
    list: ID3D12GraphicsCommandList,
    /// Counts the queue's finished frames.
    fence: ID3D12Fence,
    /// The fence value each buffer's last frame signals.
    pending: Vec<u64>,
    /// The last value signalled.
    signalled: u64,
    /// Set when the fence reaches a value waited for.
    event: HANDLE,
    /// The swap chain's size.
    size: (u32, u32),
    /// The swap chain's flags.
    flags: DXGI_SWAP_CHAIN_FLAG,
}

impl Presenter {
    /// A swap chain on the PC's graphics device in `window`.
    fn new(window: HWND) -> windows::core::Result<Self> {
        let host = host::host()
            .ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_FAIL))?;
        let device = host.device().clone();
        let queue_desc = D3D12_COMMAND_QUEUE_DESC {
            Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
            ..Default::default()
        };
        let queue: ID3D12CommandQueue =
            unsafe { device.CreateCommandQueue(&raw const queue_desc) }?;
        let factory: IDXGIFactory2 = unsafe { CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)) }?;
        let size = client_size(window);
        let size = (size.0.max(1), size.1.max(1));
        let flags = DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT;
        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: size.0,
            Height: size.1,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: BUFFERS,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
            Flags: flags.0.cast_unsigned(),
            ..Default::default()
        };
        let swap_chain: IDXGISwapChain3 =
            unsafe { factory.CreateSwapChainForHwnd(&queue, window, &raw const desc, None, None) }?
                .cast()?;
        let parent: IDXGIFactory1 = unsafe { swap_chain.GetParent() }?;
        let _ = unsafe { parent.MakeWindowAssociation(window, DXGI_MWA_NO_ALT_ENTER) };
        let latency: IDXGISwapChain2 = swap_chain.cast()?;
        unsafe { latency.SetMaximumFrameLatency(1) }?;
        let waitable = unsafe { latency.GetFrameLatencyWaitableObject() };
        let heap_desc = D3D12_DESCRIPTOR_HEAP_DESC {
            Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
            NumDescriptors: BUFFERS,
            ..Default::default()
        };
        let targets: ID3D12DescriptorHeap =
            unsafe { device.CreateDescriptorHeap(&raw const heap_desc) }?;
        let target_size = usize::try_from(unsafe {
            device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_RTV)
        })
        .unwrap_or(0);
        let allocators = (0..BUFFERS)
            .map(|_| unsafe { device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT) })
            .collect::<windows::core::Result<Vec<ID3D12CommandAllocator>>>()?;
        let list: ID3D12GraphicsCommandList = unsafe {
            device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocators[0], None)
        }?;
        unsafe { list.Close() }?;
        let fence: ID3D12Fence = unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }?;
        let event = unsafe { CreateEventW(None, false, false, None) }?;
        let mut presenter = Self {
            window,
            device,
            queue,
            swap_chain,
            waitable,
            targets,
            target_size,
            buffers: Vec::new(),
            allocators,
            list,
            fence,
            pending: vec![0; BUFFERS as usize],
            signalled: 0,
            event,
            size,
            flags,
        };
        presenter.make_targets()?;
        tracing::info!(target: "d3d12", width = size.0, height = size.1, "frames are shown in the game's window");
        Ok(presenter)
    }

    /// The render target view of buffer `index`.
    fn target(&self, index: usize) -> D3D12_CPU_DESCRIPTOR_HANDLE {
        let start = unsafe { self.targets.GetCPUDescriptorHandleForHeapStart() };
        D3D12_CPU_DESCRIPTOR_HANDLE {
            ptr: start.ptr + index * self.target_size,
        }
    }

    /// Takes the swap chain's buffers and makes their render target views.
    fn make_targets(&mut self) -> windows::core::Result<()> {
        self.buffers.clear();
        for index in 0..BUFFERS {
            let buffer: ID3D12Resource = unsafe { self.swap_chain.GetBuffer(index) }?;
            unsafe {
                self.device
                    .CreateRenderTargetView(&buffer, None, self.target(index as usize));
            };
            self.buffers.push(buffer);
        }
        Ok(())
    }

    /// Waits until the fence reaches `value`.
    fn wait_for(&self, value: u64) -> windows::core::Result<()> {
        if unsafe { self.fence.GetCompletedValue() } < value {
            unsafe { self.fence.SetEventOnCompletion(value, self.event) }?;
            let _ = unsafe { WaitForSingleObject(self.event, INFINITE) };
        }
        Ok(())
    }

    /// Follows the window's size: the buffers are remade at the new one.
    fn resize(&mut self, size: (u32, u32)) -> windows::core::Result<()> {
        self.wait_for(self.signalled)?;
        self.buffers.clear();
        unsafe {
            self.swap_chain
                .ResizeBuffers(BUFFERS, size.0, size.1, DXGI_FORMAT_UNKNOWN, self.flags)
        }?;
        self.size = size;
        self.make_targets()
    }

    /// Shows one frame.
    fn present(&mut self) -> windows::core::Result<()> {
        let _ = unsafe { WaitForSingleObjectEx(self.waitable, DISPLAY_WAIT_MS, true) };
        let size = client_size(self.window);
        if size.0 == 0 || size.1 == 0 {
            return Ok(());
        }
        if size != self.size {
            self.resize(size)?;
        }
        let index = unsafe { self.swap_chain.GetCurrentBackBufferIndex() } as usize;
        self.wait_for(self.pending[index])?;
        let allocator = &self.allocators[index];
        unsafe { allocator.Reset() }?;
        unsafe { self.list.Reset(allocator, None) }?;
        let buffer = &self.buffers[index];
        unsafe {
            self.list.ResourceBarrier(&[transition(
                buffer,
                D3D12_RESOURCE_STATE_PRESENT,
                D3D12_RESOURCE_STATE_RENDER_TARGET,
            )]);
        }
        unsafe {
            self.list
                .ClearRenderTargetView(self.target(index), &BLANK, None);
        };
        unsafe {
            self.list.ResourceBarrier(&[transition(
                buffer,
                D3D12_RESOURCE_STATE_RENDER_TARGET,
                D3D12_RESOURCE_STATE_PRESENT,
            )]);
        }
        unsafe { self.list.Close() }?;
        let list: ID3D12CommandList = self.list.cast()?;
        unsafe { self.queue.ExecuteCommandLists(&[Some(list)]) };
        self.signalled += 1;
        unsafe { self.queue.Signal(&self.fence, self.signalled) }?;
        self.pending[index] = self.signalled;
        unsafe { self.swap_chain.Present(1, DXGI_PRESENT(0)) }.ok()
    }
}

impl Drop for Presenter {
    /// Lets the queue finish and closes the events.
    fn drop(&mut self) {
        let _ = self.wait_for(self.signalled);
        let _ = unsafe { CloseHandle(self.event) };
    }
}
