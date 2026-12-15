//! A Direct3D 12 device with one direct queue that runs work to completion.
//!
//! Threads take turns at the card: while one thread's devices or [`Turn`]s
//! live, other threads wait for theirs. Work submitted from several threads
//! at once, each on a queue of its own, now and then never finishes, or ends
//! the process with an access violation.

use std::sync::{Condvar, Mutex, PoisonError};
use std::thread::ThreadId;

use windows::Win32::Foundation::{CloseHandle, E_POINTER, HANDLE, LUID, WAIT_OBJECT_0};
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
use crate::probe::{Chip, Vendor, wide_text};
use crate::{D3dError, D3dResult};

/// The longest [`Gpu::run`] waits for the GPU, in milliseconds: work that
/// takes longer fails instead of holding its caller for ever.
pub(crate) const RUN_LIMIT_MS: u32 = 60_000;

/// The milliseconds a wait for the card's work lasts before it asks whether
/// the device was lost, which a lost device's work never says.
const WAIT_SLICE_MS: u32 = 100;

/// The thread whose turn it is at the card, and how many of its turns live.
static HOLDER: Mutex<(Option<ThreadId>, usize)> = Mutex::new((None, 0));

/// Wakes the threads waiting for their turn when one ends.
static TURN_ENDED: Condvar = Condvar::new();

/// A thread's turn at the card, held while it lives: a [`Gpu`] holds one,
/// and work on other queues of the device takes one around itself.
#[derive(Debug)]
pub struct Turn {
    /// Keeps turns from being made but by [`Turn::take`].
    _taken: (),
}

impl Turn {
    /// Waits until no other thread holds a turn, then takes one, or joins
    /// this thread's own.
    pub fn take() -> Self {
        let me = std::thread::current().id();
        let mut holder = HOLDER.lock().unwrap_or_else(PoisonError::into_inner);
        while holder.0.is_some_and(|thread| thread != me) {
            holder = TURN_ENDED
                .wait(holder)
                .unwrap_or_else(PoisonError::into_inner);
        }
        holder.0 = Some(me);
        holder.1 += 1;
        Self { _taken: () }
    }
}

impl Drop for Turn {
    /// Ends the thread's turn with the last of its holds.
    fn drop(&mut self) {
        let mut holder = HOLDER.lock().unwrap_or_else(PoisonError::into_inner);
        holder.1 = holder.1.saturating_sub(1);
        if holder.1 == 0 {
            holder.0 = None;
            TURN_ENDED.notify_all();
        }
    }
}

/// A DXGI factory.
///
/// # Errors
///
/// Returns an error when DXGI makes none.
fn factory() -> D3dResult<IDXGIFactory6> {
    check("CreateDXGIFactory2", unsafe {
        CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0))
    })
}

/// The locally unique id `luid`, numbered as [`crate::probe::Adapter::luid`]
/// numbers it, its high part over its low part, as Windows takes it.
fn luid_of(luid: u64) -> LUID {
    let [low, high] = [luid, luid >> 32].map(|part| u32::try_from(part & 0xFFFF_FFFF).unwrap_or(0));
    LUID {
        LowPart: low,
        HighPart: high.cast_signed(),
    }
}

/// The completion event's handle, which any thread may wait on or close.
#[derive(Debug)]
struct Event(HANDLE);

unsafe impl Send for Event {}

unsafe impl Sync for Event {}

/// A device on the high-performance adapter with one direct queue. Threads
/// may share one to make pipelines on it at once: only its making thread's
/// turn at the card stands for them.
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
    event: Event,
    /// Queue timestamp ticks per second.
    timestamp_frequency: u64,
    /// This thread's turn at the card, given up after everything above.
    _turn: Turn,
}

impl Gpu {
    /// Creates a device on the adapter DXGI ranks first for high performance,
    /// once no other thread's device lives.
    ///
    /// # Errors
    ///
    /// Returns an error when no Direct3D 12 device can be created.
    pub fn new() -> D3dResult<Self> {
        let _turn = Turn::take();
        let factory = factory()?;
        let adapter: IDXGIAdapter4 = check("EnumAdapterByGpuPreference", unsafe {
            factory.EnumAdapterByGpuPreference(0, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE)
        })?;
        Self::on(&adapter)
    }

    /// Creates a device on Windows' software adapter, once no other
    /// thread's device lives.
    ///
    /// # Errors
    ///
    /// Returns an error when the software adapter or its device cannot be
    /// had.
    pub fn warp() -> D3dResult<Self> {
        let _turn = Turn::take();
        let factory = factory()?;
        let adapter: IDXGIAdapter4 =
            check("EnumWarpAdapter", unsafe { factory.EnumWarpAdapter() })?;
        Self::on(&adapter)
    }

    /// Creates a device on the card whose locally unique id is `luid`, as
    /// [`crate::probe::Adapter::luid`] gives it, once no other thread's
    /// device lives.
    ///
    /// # Errors
    ///
    /// Returns an error when no card has that id or it makes no Direct3D 12
    /// device.
    pub fn on_card(luid: u64) -> D3dResult<Self> {
        let _turn = Turn::take();
        let adapter: IDXGIAdapter4 = check("EnumAdapterByLuid", unsafe {
            factory()?.EnumAdapterByLuid(luid_of(luid))
        })?;
        Self::on(&adapter)
    }

    /// Creates a device on `adapter`, with what runs work on it.
    ///
    /// # Errors
    ///
    /// Returns an error when the adapter makes no Direct3D 12 device.
    fn on(adapter: &IDXGIAdapter4) -> D3dResult<Self> {
        let mut device: Option<ID3D12Device> = None;
        check("D3D12CreateDevice", unsafe {
            D3D12CreateDevice(adapter, D3D_FEATURE_LEVEL_12_0, &raw mut device)
        })?;
        let device = device.ok_or_else(|| D3dError::new("D3D12CreateDevice", E_POINTER.into()))?;
        Self::with_device(device)
    }

    /// One direct queue, with what runs work on it, on an existing
    /// `device`, once no other thread's device lives: a device made
    /// elsewhere, as the runtime's own, runs short work of its own beside
    /// whatever else it runs.
    ///
    /// # Errors
    ///
    /// Returns an error when the device refuses the queue or its parts.
    pub(crate) fn with_device(device: ID3D12Device) -> D3dResult<Self> {
        let turn = Turn::take();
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
            event: Event(event),
            timestamp_frequency,
            _turn: turn,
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

    /// The vendor of the adapter the device is on.
    ///
    /// # Errors
    ///
    /// Returns an error when DXGI cannot name the device's adapter.
    pub fn vendor(&self) -> D3dResult<Vendor> {
        let luid = unsafe { self.device.GetAdapterLuid() };
        let adapter: IDXGIAdapter4 = check("EnumAdapterByLuid", unsafe {
            factory()?.EnumAdapterByLuid(luid)
        })?;
        let description = check("GetDesc3", unsafe { adapter.GetDesc3() })?;
        let name = wide_text(&description.Description);
        Ok(Vendor::of_adapter(description.VendorId, &name))
    }

    /// The chip of the AMD card the device is on, by its device id or its
    /// name; none on another maker's card, for a chip the table lacks, or
    /// where DXGI cannot name the device's adapter.
    pub fn chip(&self) -> Option<Chip> {
        let luid = unsafe { self.device.GetAdapterLuid() };
        let adapter: IDXGIAdapter4 = unsafe { factory().ok()?.EnumAdapterByLuid(luid) }.ok()?;
        let description = unsafe { adapter.GetDesc3() }.ok()?;
        let name = wide_text(&description.Description);
        (Vendor::of_adapter(description.VendorId, &name) == Vendor::Amd)
            .then(|| Chip::of(description.DeviceId, &name))
            .flatten()
    }

    /// Whether the device still answers.
    ///
    /// # Errors
    ///
    /// Returns why the device was lost.
    pub fn alive(&self) -> D3dResult<()> {
        check("GetDeviceRemovedReason", unsafe {
            self.device.GetDeviceRemovedReason()
        })
    }

    /// Records commands with `record`, executes them and waits until they
    /// finish, for a minute at most, asking every tenth of a second whether
    /// the device was lost.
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
                .SetEventOnCompletion(self.fence_value, self.event.0)
        })?;
        let mut waited_ms = 0;
        while unsafe { WaitForSingleObject(self.event.0, WAIT_SLICE_MS) } != WAIT_OBJECT_0 {
            self.alive()?;
            waited_ms += WAIT_SLICE_MS;
            if waited_ms >= RUN_LIMIT_MS {
                return Err(D3dError::Timeout(RUN_LIMIT_MS / 1000));
            }
        }
        self.alive()
    }
}

impl Drop for Gpu {
    /// Closes the completion event, unless work it waits for still runs: a
    /// late completion would set whatever came to hold the handle next.
    fn drop(&mut self) {
        if unsafe { self.fence.GetCompletedValue() } >= self.fence_value {
            let _ = unsafe { CloseHandle(self.event.0) };
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    use windows::Win32::Foundation::LUID;

    use super::{Gpu, luid_of};
    use crate::probe::{Vendor, adapters};

    /// Compiles only for a type threads may share.
    fn shared<T: Send + Sync>() {}

    /// A device can be shared by threads making pipelines on it.
    #[test]
    fn threads_share_a_device() {
        shared::<Gpu>();
    }

    /// A locally unique id numbered as the probe numbers it goes back to
    /// its low and high parts, a high part with its top bit set negative.
    #[test]
    fn ids_go_back_to_their_parts() {
        let parts = |luid: LUID| (luid.LowPart, luid.HighPart);
        assert_eq!(parts(luid_of((7 << 32) | 9)), (9, 7));
        assert_eq!(parts(luid_of(0xFFFF_FFFF_0000_0001)), (1, -1));
    }

    /// A device is made on each hardware card that makes one by its locally
    /// unique id, on a card of that card's maker, and none on an id no card
    /// has.
    #[test]
    fn devices_are_made_on_a_card_by_its_id() {
        for card in adapters()
            .unwrap()
            .iter()
            .filter(|card| !card.software && card.capabilities.is_some())
        {
            let gpu = Gpu::on_card(card.luid).unwrap();
            assert_eq!(gpu.vendor().unwrap(), card.vendor, "{}", card.name);
            if card.vendor != Vendor::Amd {
                assert_eq!(gpu.chip(), None, "{}", card.name);
            }
        }
        assert!(Gpu::on_card(u64::MAX).is_err());
    }

    /// Devices made on several threads at once take turns: no two threads'
    /// devices live at the same time, while one thread may hold several.
    #[test]
    fn threads_take_turns_at_the_card() {
        let spans = Mutex::new(Vec::new());
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    let Ok(first) = Gpu::new() else {
                        return;
                    };
                    let start = Instant::now();
                    let second = Gpu::new().unwrap();
                    std::thread::sleep(Duration::from_millis(25));
                    drop(second);
                    let end = Instant::now();
                    drop(first);
                    spans.lock().unwrap().push((start, end));
                });
            }
        });
        let mut spans = spans.into_inner().unwrap();
        spans.sort_unstable();
        for pair in spans.windows(2) {
            assert!(pair[0].1 <= pair[1].0, "two threads held devices at once");
        }
    }
}
