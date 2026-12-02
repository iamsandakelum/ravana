//! The PC's graphics device the game's work runs on: the adapter Windows
//! ranks first for high performance, which on a laptop is the discrete card.

use std::sync::OnceLock;
use std::time::Instant;

use windows::Win32::Foundation::E_FAIL;
use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_1;
use windows::Win32::Graphics::Direct3D12::{D3D12CreateDevice, ID3D12Device};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE,
    DXGI_MEMORY_SEGMENT_GROUP, DXGI_MEMORY_SEGMENT_GROUP_LOCAL,
    DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL, DXGI_QUERY_VIDEO_MEMORY_INFO, IDXGIAdapter4,
    IDXGIFactory6,
};

/// The PC's graphics device.
#[derive(Debug)]
pub(crate) struct Host {
    /// The adapter it runs on.
    adapter: IDXGIAdapter4,
    /// The device.
    device: ID3D12Device,
    /// What it supports.
    capabilities: ravana_d3d::probe::Capabilities,
    /// Bytes of memory the card has of its own.
    own_memory: u64,
}

impl Host {
    /// The device on the high-performance adapter.
    fn new() -> windows::core::Result<Self> {
        let factory: IDXGIFactory6 = unsafe { CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)) }?;
        let adapter: IDXGIAdapter4 =
            unsafe { factory.EnumAdapterByGpuPreference(0, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE) }?;
        let description = unsafe { adapter.GetDesc3() }?;
        let length = description
            .Description
            .iter()
            .position(|&unit| unit == 0)
            .unwrap_or(description.Description.len());
        let name = String::from_utf16_lossy(&description.Description[..length])
            .trim()
            .to_owned();
        crate::removal::enable_records();
        let mut device: Option<ID3D12Device> = None;
        unsafe { D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_12_1, &raw mut device) }?;
        let device = device.ok_or_else(|| windows::core::Error::from(E_FAIL))?;
        let capabilities = ravana_d3d::probe::device_capabilities(&device);
        tracing::info!(
            target: "d3d12",
            adapter = name,
            video_memory_mib = description.DedicatedVideoMemory >> 20,
            shader_model = format_args!("{}.{}", capabilities.shader_model.0, capabilities.shader_model.1),
            view_heap = capabilities.max_view_heap,
            sampler_heap = capabilities.max_sampler_heap,
            tiled_tier = capabilities.tiled_resources_tier,
            typed_atomics64 = capabilities.atomic_int64_typed,
            heap_atomics64 = capabilities.atomic_int64_heap,
            relaxed_casting = capabilities.relaxed_format_casting,
            "the PC's graphics device"
        );
        let missing = capabilities.missing();
        if !missing.is_empty() {
            tracing::error!(
                target: "d3d12",
                missing = missing.join(", "),
                "the graphics card lacks what the game's graphics need"
            );
            return Err(windows::core::Error::from(E_FAIL));
        }
        Ok(Self {
            adapter,
            device,
            capabilities,
            own_memory: u64::try_from(description.DedicatedVideoMemory).unwrap_or(0),
        })
    }

    /// Bytes of memory the card has of its own.
    pub(crate) const fn own_memory(&self) -> u64 {
        self.own_memory
    }

    /// Bytes in use and the budget Windows grants, of the card's own
    /// memory and of the system memory it reaches.
    pub(crate) fn video_memory(&self) -> Option<[(u64, u64); 2]> {
        let local = self.memory(DXGI_MEMORY_SEGMENT_GROUP_LOCAL)?;
        let shared = self.memory(DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL)?;
        Some([
            (local.CurrentUsage, local.Budget),
            (shared.CurrentUsage, shared.Budget),
        ])
    }

    /// What Windows says of memory group `group` for this process: its
    /// use, budget, and what could be and is reserved of it.
    pub(crate) fn memory(
        &self,
        group: DXGI_MEMORY_SEGMENT_GROUP,
    ) -> Option<DXGI_QUERY_VIDEO_MEMORY_INFO> {
        let mut info = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
        unsafe { self.adapter.QueryVideoMemoryInfo(0, group, &raw mut info) }
            .ok()
            .map(|()| info)
    }

    /// The adapter the device runs on.
    pub(crate) const fn adapter(&self) -> &IDXGIAdapter4 {
        &self.adapter
    }

    /// What the device supports.
    pub(crate) const fn capabilities(&self) -> &ravana_d3d::probe::Capabilities {
        &self.capabilities
    }

    /// The device.
    pub(crate) fn device(&self) -> &ID3D12Device {
        &self.device
    }
}

/// Makes the PC's graphics device on a thread of its own, so it is ready
/// by the time the game's graphics need it; callers before then wait.
pub(crate) fn prepare() {
    let started = Instant::now();
    let spawned = std::thread::Builder::new()
        .name(String::from("ravana gpu"))
        .spawn(move || {
            if let Some(host) = host() {
                tracing::info!(
                    target: "d3d12",
                    ms = started.elapsed().as_millis(),
                    "the PC's graphics device is ready"
                );
                ravana_core::vitals::card_from(card_memory);
                crate::removal::watch();
                crate::ring::warm(host.device());
                crate::staging::warm();
                crate::own::warm();
                crate::title::attach(host.device());
                crate::residency::start();
            }
        });
    if let Err(error) = spawned {
        tracing::error!(target: "d3d12", %error, "no thread to make the graphics device");
    }
}

/// The card's own memory in use and the budget Windows grants of it, in
/// bytes.
fn card_memory() -> Option<(u64, u64)> {
    host().and_then(Host::video_memory).map(|[local, _]| local)
}

/// The PC's graphics device, made the first time; `None` when there is
/// none fit for the game.
pub(crate) fn host() -> Option<&'static Host> {
    static HOST: OnceLock<Option<Host>> = OnceLock::new();
    HOST.get_or_init(|| {
        Host::new()
            .inspect_err(
                |error| tracing::error!(target: "d3d12", %error, "no graphics device for the game"),
            )
            .ok()
    })
    .as_ref()
}

/// The PC's graphics device for a test, held with the test thread's turn
/// at the card while it lives, as tests from several threads at once now
/// and then stall the driver; `None` without a device.
#[cfg(test)]
pub(crate) fn card() -> Option<Card> {
    let turn = ravana_d3d::Turn::take();
    host().map(|host| Card { host, _turn: turn })
}

/// The PC's graphics device with a test's turn at the card.
#[cfg(test)]
#[derive(Debug)]
pub(crate) struct Card {
    /// The device.
    host: &'static Host,
    /// The turn, given up when the test lets the card go.
    _turn: ravana_d3d::Turn,
}

#[cfg(test)]
impl std::ops::Deref for Card {
    type Target = Host;

    /// The device.
    fn deref(&self) -> &Host {
        self.host
    }
}

/// Keeps the calling thread, which frames wait for and `what` names, on
/// the processor's fastest cores and ahead of ordinary threads, so neither
/// a slow core nor a busy program beside the game delays it.
pub(crate) fn keep_on_fast_cores(what: &str) {
    let sets = ravana_sys::cpu::performance_sets().unwrap_or_default();
    let placed = ravana_sys::cpu::keep_current_thread_on(&sets).is_ok();
    let raised =
        ravana_sys::cpu::set_current_thread_priority(ravana_sys::cpu::Priority::AboveNormal)
            .is_ok();
    tracing::debug!(
        target: "d3d12",
        what,
        fast_cores = sets.len(),
        placed,
        raised,
        "a thread frames wait for runs on the fastest cores, ahead of ordinary threads"
    );
}
