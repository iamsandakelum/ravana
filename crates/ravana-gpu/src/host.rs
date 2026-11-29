//! The PC's graphics device the game's work runs on: the adapter Windows
//! ranks first for high performance, which on a laptop is the discrete card.

use std::sync::OnceLock;

use windows::Win32::Foundation::E_FAIL;
use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_1;
use windows::Win32::Graphics::Direct3D12::{D3D12CreateDevice, ID3D12Device};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE,
    IDXGIAdapter4, IDXGIFactory6,
};

/// The PC's graphics device.
#[derive(Debug)]
pub(crate) struct Host {
    /// The device.
    device: ID3D12Device,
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
        let name = String::from_utf16_lossy(&description.Description[..length]);
        let mut device: Option<ID3D12Device> = None;
        unsafe { D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_12_1, &raw mut device) }?;
        let device = device.ok_or_else(|| windows::core::Error::from(E_FAIL))?;
        tracing::info!(
            target: "d3d12",
            adapter = name,
            video_memory_mib = description.DedicatedVideoMemory >> 20,
            "the PC's graphics device"
        );
        Ok(Self { device })
    }

    /// The device.
    pub(crate) fn device(&self) -> &ID3D12Device {
        &self.device
    }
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
