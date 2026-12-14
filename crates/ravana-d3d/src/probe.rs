//! Adapter, display and Direct3D 12 capability queries, and the rule that
//! picks the card the game runs on: the first hardware card whose name
//! holds `RAVANA_ADAPTER`, else the one with the most memory of its own.
//! Windows' first card is often the processor's own graphics, where a
//! device made without naming a card would run.

use std::ffi::c_void;
use std::fmt;

use ravana_core::switches::Text;

use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
use windows::Win32::Graphics::Direct3D12::{
    D3D_SHADER_MODEL, D3D12_FEATURE, D3D12_FEATURE_ARCHITECTURE1, D3D12_FEATURE_D3D12_OPTIONS,
    D3D12_FEATURE_D3D12_OPTIONS1, D3D12_FEATURE_D3D12_OPTIONS3, D3D12_FEATURE_D3D12_OPTIONS4,
    D3D12_FEATURE_D3D12_OPTIONS5, D3D12_FEATURE_D3D12_OPTIONS7, D3D12_FEATURE_D3D12_OPTIONS9,
    D3D12_FEATURE_D3D12_OPTIONS11, D3D12_FEATURE_D3D12_OPTIONS12, D3D12_FEATURE_D3D12_OPTIONS16,
    D3D12_FEATURE_D3D12_OPTIONS19, D3D12_FEATURE_DATA_ARCHITECTURE1,
    D3D12_FEATURE_DATA_D3D12_OPTIONS, D3D12_FEATURE_DATA_D3D12_OPTIONS1,
    D3D12_FEATURE_DATA_D3D12_OPTIONS3, D3D12_FEATURE_DATA_D3D12_OPTIONS4,
    D3D12_FEATURE_DATA_D3D12_OPTIONS5, D3D12_FEATURE_DATA_D3D12_OPTIONS7,
    D3D12_FEATURE_DATA_D3D12_OPTIONS9, D3D12_FEATURE_DATA_D3D12_OPTIONS11,
    D3D12_FEATURE_DATA_D3D12_OPTIONS12, D3D12_FEATURE_DATA_D3D12_OPTIONS16,
    D3D12_FEATURE_DATA_D3D12_OPTIONS19, D3D12_FEATURE_DATA_SHADER_MODEL,
    D3D12_FEATURE_SHADER_MODEL, D3D12CreateDevice, ID3D12Device, ID3D12Device3, ID3D12Device13,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, DXGI_ADAPTER_FLAG3_SOFTWARE, DXGI_CREATE_FACTORY_FLAGS,
    DXGI_ERROR_NOT_FOUND, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE, DXGI_MEMORY_SEGMENT_GROUP_LOCAL,
    DXGI_QUERY_VIDEO_MEMORY_INFO, IDXGIAdapter, IDXGIAdapter4, IDXGIDevice, IDXGIFactory6,
    IDXGIOutput,
};
use windows::core::Interface;

use crate::{D3dError, D3dResult};

mod monitors;
mod radeon;

pub use monitors::monitors;
pub use radeon::{Chip, Driver};

/// A graphics vendor, identified by its PCI vendor id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Vendor {
    /// NVIDIA.
    Nvidia,
    /// AMD.
    Amd,
    /// Intel.
    Intel,
    /// Microsoft (the software rasterizer).
    Microsoft,
    /// Any other vendor, with its PCI id.
    Other(u32),
}

impl Vendor {
    /// The vendor with PCI vendor id `id`.
    pub(crate) fn from_pci_id(id: u32) -> Self {
        match id {
            0x10DE => Self::Nvidia,
            0x1002 | 0x1022 => Self::Amd,
            0x8086 => Self::Intel,
            0x1414 => Self::Microsoft,
            other => Self::Other(other),
        }
    }

    /// The vendor of an adapter whose PCI vendor id is `id` and whose
    /// description is `description`: AMD's id beside a description naming
    /// NVIDIA is an NVIDIA card a translation layer reports under AMD's id,
    /// and is NVIDIA's.
    pub fn of_adapter(id: u32, description: &str) -> Self {
        match Self::from_pci_id(id) {
            Self::Amd if description.to_ascii_uppercase().contains("NVIDIA") => Self::Nvidia,
            vendor => vendor,
        }
    }
}

impl Vendor {
    /// Its PCI vendor id.
    pub(crate) const fn pci_id(self) -> u32 {
        match self {
            Self::Nvidia => 0x10DE,
            Self::Amd => 0x1002,
            Self::Intel => 0x8086,
            Self::Microsoft => 0x1414,
            Self::Other(id) => id,
        }
    }
}

impl fmt::Display for Vendor {
    /// Writes the vendor's name, or its PCI id for an unknown vendor.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Nvidia => formatter.write_str("NVIDIA"),
            Self::Amd => formatter.write_str("AMD"),
            Self::Intel => formatter.write_str("Intel"),
            Self::Microsoft => formatter.write_str("Microsoft"),
            Self::Other(id) => write!(formatter, "vendor {id:#06x}"),
        }
    }
}

/// A user-mode driver version as DXGI reports it: four 16-bit parts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DriverVersion(pub [u16; 4]);

impl DriverVersion {
    /// Splits the packed 64-bit version DXGI returns.
    pub(crate) fn from_packed(packed: i64) -> Self {
        let bytes = packed.to_be_bytes();
        Self([
            u16::from_be_bytes([bytes[0], bytes[1]]),
            u16::from_be_bytes([bytes[2], bytes[3]]),
            u16::from_be_bytes([bytes[4], bytes[5]]),
            u16::from_be_bytes([bytes[6], bytes[7]]),
        ])
    }

    /// NVIDIA's release number, such as "621.40" for version 32.0.16.2140:
    /// the last digit of the third part followed by the fourth part.
    pub fn nvidia_release(self) -> String {
        let combined = self.nvidia_number();
        format!("{}.{:02}", combined / 100, combined % 100)
    }

    /// NVIDIA's release as one number, a hundred times the release, such
    /// as 62140 for version 32.0.16.2140, for comparing releases.
    pub fn nvidia_number(self) -> u32 {
        u32::from(self.0[2] % 10) * 10_000 + u32::from(self.0[3])
    }
}

impl fmt::Display for DriverVersion {
    /// Writes the version as four dotted parts.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [a, b, c, d] = self.0;
        write!(formatter, "{a}.{b}.{c}.{d}")
    }
}

/// A display output connected to an adapter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Output {
    /// The output's device name, such as `\\.\DISPLAY1`.
    pub device_name: String,
    /// Whether the output is part of the desktop.
    pub attached_to_desktop: bool,
    /// Desktop width in pixels.
    pub width: u32,
    /// Desktop height in pixels.
    pub height: u32,
}

/// What a Direct3D 12 device on an adapter supports.
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent capability flags"
)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Capabilities {
    /// The highest shader model, as `(major, minor)`.
    pub shader_model: (u8, u8),
    /// Whether wave (subgroup) operations are supported.
    pub wave_ops: bool,
    /// The smallest wave size the hardware runs.
    pub wave_lanes_min: u32,
    /// The largest wave size the hardware runs.
    pub wave_lanes_max: u32,
    /// The mesh shader tier (0: none, 10: tier 1).
    pub mesh_shader_tier: i32,
    /// The ray tracing tier (0: none, 10: 1.0, 11: 1.1).
    pub raytracing_tier: i32,
    /// The resource binding tier (1 to 3).
    pub resource_binding_tier: i32,
    /// The tiled resources tier (0 to 4).
    pub tiled_resources_tier: i32,
    /// Whether enhanced barriers are supported.
    pub enhanced_barriers: bool,
    /// Whether GPU upload heaps (CPU-visible video memory through Resizable
    /// BAR) are supported.
    pub gpu_upload_heap: bool,
    /// Whether heaps can be opened over file mappings (`ID3D12Device3`).
    pub existing_heap_from_file_mapping: bool,
    /// Whether heaps can be opened over address ranges (`ID3D12Device13`).
    pub existing_heap_from_address_range: bool,
    /// Whether the adapter shares memory with the processor (unified memory).
    pub uma: bool,
    /// Whether typed unordered-access loads cover the additional formats.
    pub typed_uav_loads: bool,
    /// Whether programs can use 64-bit integers.
    pub int64_ops: bool,
    /// Whether programs can use native 16-bit types.
    pub native_16_bit: bool,
    /// Whether pixel programs can read barycentrics and attributes at
    /// vertices.
    pub barycentrics: bool,
    /// Whether 64-bit atomics work on typed resources.
    pub atomic_int64_typed: bool,
    /// Whether 64-bit atomics work on resources in descriptor heaps.
    pub atomic_int64_heap: bool,
    /// Whether formats of one family cast freely.
    pub relaxed_format_casting: bool,
    /// The most descriptors a shader-visible view heap may hold, 0 when
    /// the runtime does not say.
    pub max_view_heap: u32,
    /// The most descriptors a shader-visible sampler heap may hold, 0 when
    /// the runtime does not say.
    pub max_sampler_heap: u32,
    /// Whether samplers filter anisotropically with point mips.
    pub aniso_point_mip: bool,
}

impl Capabilities {
    /// What the translated programs and the runtime need that the device
    /// lacks, by name; empty when it has everything.
    #[must_use]
    pub fn missing(&self) -> Vec<&'static str> {
        [
            (self.shader_model >= (6, 7), "shader model 6.7"),
            (self.resource_binding_tier >= 3, "resource binding tier 3"),
            (self.mesh_shader_tier >= 10, "mesh shaders"),
            (self.enhanced_barriers, "enhanced barriers"),
            (self.gpu_upload_heap, "GPU upload heaps"),
            (
                self.existing_heap_from_file_mapping,
                "heaps over file mappings",
            ),
            (self.typed_uav_loads, "typed unordered-access loads"),
            (self.wave_ops, "wave operations"),
            (self.int64_ops, "64-bit integers in programs"),
            (self.native_16_bit, "native 16-bit types in programs"),
            (self.barycentrics, "barycentrics"),
            (self.tiled_resources_tier >= 2, "tiled resources tier 2"),
        ]
        .into_iter()
        .filter(|&(has, _)| !has)
        .map(|(_, what)| what)
        .collect()
    }
}

/// The answers about one adapter.
#[derive(Debug, Clone)]
pub struct Adapter {
    /// Position in DXGI's high-performance order (0 is preferred).
    pub preference: u32,
    /// The adapter's description, such as `NVIDIA GeForce RTX 5070 Laptop GPU`.
    pub name: String,
    /// The vendor.
    pub vendor: Vendor,
    /// Its locally unique id, which Windows' display configuration gives
    /// the displays it drives, for as long as the PC runs.
    pub luid: u64,
    /// The PCI device id.
    pub device_id: u32,
    /// Dedicated video memory in bytes.
    pub dedicated_video_memory: u64,
    /// System memory the adapter may share, in bytes.
    pub shared_system_memory: u64,
    /// Whether this is a software adapter.
    pub software: bool,
    /// The user-mode driver version, if DXGI reports one.
    pub driver: Option<DriverVersion>,
    /// The local (video) memory budget the OS grants this process, in bytes.
    pub local_budget: Option<u64>,
    /// The displays this adapter drives right now.
    pub outputs: Vec<Output>,
    /// What a Direct3D 12 device on it supports; `None` for software
    /// adapters or when no device could be created.
    pub capabilities: Option<Capabilities>,
}

/// Text the name of the card the game runs on holds, where it is not the
/// one with the most memory of its own.
static ADAPTER: Text = Text::new("RAVANA_ADAPTER");

/// Which of `cards` (names and own memory, in Windows' order) is chosen:
/// the first whose name holds `named` in any case, trimmed, empty text
/// counting as none; else the one with the most own memory, the first of
/// equals.
pub fn choose(cards: &[(&str, u64)], named: Option<&str>) -> Option<usize> {
    let named = named
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_lowercase);
    let by_name = named.and_then(|named| {
        cards
            .iter()
            .position(|(name, _)| name.to_lowercase().contains(&named))
    });
    by_name.or_else(|| {
        cards
            .iter()
            .enumerate()
            .fold(
                None,
                |best: Option<(usize, u64)>, (index, &(_, memory))| match best {
                    Some((_, most)) if memory <= most => best,
                    _ => Some((index, memory)),
                },
            )
            .map(|(index, _)| index)
    })
}

/// Which of `cards`, the hardware cards' names and own memory in Windows'
/// order, the game runs on: as [`choose`] picks with `RAVANA_ADAPTER`.
pub fn chosen(cards: &[(&str, u64)]) -> Option<usize> {
    choose(cards, ADAPTER.get())
}

/// The graphics card Ravana makes its device on, as known without making
/// one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Card {
    /// Its name, such as `NVIDIA GeForce RTX 5070 Laptop GPU`.
    pub name: String,
    /// Its maker.
    pub vendor: Vendor,
    /// Its locally unique id, which Windows' display configuration gives
    /// the displays it drives, for as long as the PC runs.
    pub luid: u64,
    /// Its own memory, in bytes.
    pub memory: u64,
    /// Its user-mode driver's version, if DXGI reports one.
    pub driver: Option<DriverVersion>,
}

/// The main display, the one whose part of the desktop starts at its
/// origin, with its device name and size, without making a device; `None`
/// when no adapter drives it.
#[must_use]
pub fn main_output() -> Option<Output> {
    let factory: IDXGIFactory6 =
        unsafe { CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)) }.ok()?;
    (0_u32..)
        .map_while(|index| unsafe { factory.EnumAdapters1(index) }.ok())
        .flat_map(|adapter| {
            (0_u32..).map_while(move |index| unsafe { adapter.EnumOutputs(index) }.ok())
        })
        .filter_map(|output| unsafe { output.GetDesc() }.ok())
        .find(|description| {
            let area = description.DesktopCoordinates;
            description.AttachedToDesktop.as_bool() && area.left == 0 && area.top == 0
        })
        .and_then(|description| {
            let area = description.DesktopCoordinates;
            Some(Output {
                device_name: wide_text(&description.DeviceName),
                attached_to_desktop: true,
                width: u32::try_from(area.right - area.left).ok()?,
                height: u32::try_from(area.bottom - area.top).ok()?,
            })
        })
}

/// The size in pixels of the main display, the one whose part of the
/// desktop starts at its origin, without making a device; `None` when no
/// adapter drives it.
#[must_use]
pub fn main_display() -> Option<(u32, u32)> {
    main_output().map(|output| (output.width, output.height))
}

/// The graphics card Ravana makes its device on: of the hardware cards in
/// Windows' order, the one [`chosen`] picks, with its name, maker, LUID,
/// memory and driver, without making a device.
///
/// # Errors
///
/// Returns an error when DXGI cannot create a factory or list the cards,
/// or finds no hardware card.
pub fn preferred_card() -> D3dResult<Card> {
    let factory: IDXGIFactory6 = unsafe { CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)) }
        .map_err(|source| D3dError::new("CreateDXGIFactory2", source))?;
    let mut cards = Vec::new();
    for index in 0_u32.. {
        let adapter = match unsafe { factory.EnumAdapters1(index) } {
            Ok(adapter) => adapter,
            Err(error) if error.code() == DXGI_ERROR_NOT_FOUND => break,
            Err(error) => return Err(D3dError::new("EnumAdapters1", error)),
        };
        let adapter: IDXGIAdapter4 = adapter
            .cast()
            .map_err(|source| D3dError::new("QueryInterface", source))?;
        let description =
            unsafe { adapter.GetDesc3() }.map_err(|source| D3dError::new("GetDesc3", source))?;
        if description.Flags.0 & DXGI_ADAPTER_FLAG3_SOFTWARE.0 == 0 {
            cards.push((adapter, description));
        }
    }
    let names: Vec<String> = cards
        .iter()
        .map(|(_, description)| wide_text(&description.Description))
        .collect();
    let listed: Vec<(&str, u64)> = names
        .iter()
        .zip(&cards)
        .map(|(name, (_, description))| {
            (
                name.as_str(),
                u64::try_from(description.DedicatedVideoMemory).unwrap_or(0),
            )
        })
        .collect();
    let none = || D3dError::new("EnumAdapters1", DXGI_ERROR_NOT_FOUND.into());
    let index = chosen(&listed).ok_or_else(none)?;
    let ((adapter, description), name) = cards.get(index).zip(names.get(index)).ok_or_else(none)?;
    Ok(Card {
        name: name.clone(),
        vendor: Vendor::of_adapter(description.VendorId, name),
        luid: luid_number(description.AdapterLuid),
        memory: u64::try_from(description.DedicatedVideoMemory).unwrap_or(0),
        driver: driver_version(adapter),
    })
}

/// The name and driver of the card Ravana makes its device on,
/// [`preferred_card`], without making a device.
///
/// # Errors
///
/// Returns an error as [`preferred_card`] does.
pub fn preferred_adapter() -> D3dResult<(String, Option<DriverVersion>)> {
    preferred_card().map(|card| (card.name, card.driver))
}

/// Every adapter, in DXGI's high-performance order.
///
/// # Errors
///
/// Returns an error when DXGI cannot create a factory or fails to enumerate.
pub fn adapters() -> D3dResult<Vec<Adapter>> {
    let factory: IDXGIFactory6 = unsafe { CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)) }
        .map_err(|source| D3dError::new("CreateDXGIFactory2", source))?;
    let mut list = Vec::new();
    for preference in 0_u32.. {
        let enumerated: windows::core::Result<IDXGIAdapter4> = unsafe {
            factory.EnumAdapterByGpuPreference(preference, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE)
        };
        match enumerated {
            Ok(adapter) => list.push(describe(&adapter, preference)?),
            Err(error) if error.code() == DXGI_ERROR_NOT_FOUND => break,
            Err(error) => return Err(D3dError::new("EnumAdapterByGpuPreference", error)),
        }
    }
    Ok(list)
}

/// Everything known about one adapter.
///
/// # Errors
///
/// Returns an error when the adapter cannot describe itself.
fn describe(adapter: &IDXGIAdapter4, preference: u32) -> D3dResult<Adapter> {
    let description =
        unsafe { adapter.GetDesc3() }.map_err(|source| D3dError::new("GetDesc3", source))?;
    let software = description.Flags.0 & DXGI_ADAPTER_FLAG3_SOFTWARE.0 != 0;
    Ok(Adapter {
        preference,
        name: wide_text(&description.Description),
        vendor: Vendor::of_adapter(description.VendorId, &wide_text(&description.Description)),
        luid: luid_number(description.AdapterLuid),
        device_id: description.DeviceId,
        dedicated_video_memory: u64::try_from(description.DedicatedVideoMemory).unwrap_or(0),
        shared_system_memory: u64::try_from(description.SharedSystemMemory).unwrap_or(0),
        software,
        driver: driver_version(adapter),
        local_budget: local_budget(adapter),
        outputs: outputs(adapter),
        capabilities: if software {
            None
        } else {
            capabilities(adapter)
        },
    })
}

/// `luid` as one number, its high part over its low part, as Windows'
/// display configuration's adapter ids read the same way.
fn luid_number(luid: windows::Win32::Foundation::LUID) -> u64 {
    (u64::from(luid.HighPart.cast_unsigned()) << 32) | u64::from(luid.LowPart)
}

/// The user-mode driver version DXGI reports for `adapter`.
fn driver_version(adapter: &IDXGIAdapter4) -> Option<DriverVersion> {
    driver_of(adapter)
}

/// The user-mode driver version DXGI reports for `adapter`, if it reports
/// one.
pub fn driver_of(adapter: &IDXGIAdapter) -> Option<DriverVersion> {
    unsafe { adapter.CheckInterfaceSupport(&IDXGIDevice::IID) }
        .ok()
        .map(DriverVersion::from_packed)
}

/// The local memory budget the OS grants this process on `adapter`.
fn local_budget(adapter: &IDXGIAdapter4) -> Option<u64> {
    let mut info = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
    unsafe { adapter.QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &raw mut info) }
        .ok()
        .map(|()| info.Budget)
}

/// The displays `adapter` drives right now.
fn outputs(adapter: &IDXGIAdapter4) -> Vec<Output> {
    (0_u32..)
        .map_while(|index| output_at(adapter, index))
        .filter_map(|output| describe_output(&output))
        .collect()
}

/// The output at `index` on `adapter`, or `None` past the last one.
fn output_at(adapter: &IDXGIAdapter4, index: u32) -> Option<IDXGIOutput> {
    unsafe { adapter.EnumOutputs(index) }.ok()
}

/// The description of one output.
fn describe_output(output: &IDXGIOutput) -> Option<Output> {
    let description = unsafe { output.GetDesc() }.ok()?;
    let area = description.DesktopCoordinates;
    Some(Output {
        device_name: wide_text(&description.DeviceName),
        attached_to_desktop: description.AttachedToDesktop.as_bool(),
        width: u32::try_from(area.right - area.left).unwrap_or(0),
        height: u32::try_from(area.bottom - area.top).unwrap_or(0),
    })
}

/// What a Direct3D 12 device on `adapter` supports, or `None` when the
/// adapter cannot create a feature level 12.0 device.
fn capabilities(adapter: &IDXGIAdapter4) -> Option<Capabilities> {
    let mut device: Option<ID3D12Device> = None;
    unsafe { D3D12CreateDevice(adapter, D3D_FEATURE_LEVEL_12_0, &raw mut device) }.ok()?;
    Some(device_capabilities(&device?))
}

/// What `device` supports.
#[must_use]
pub fn device_capabilities(device: &ID3D12Device) -> Capabilities {
    let options: D3D12_FEATURE_DATA_D3D12_OPTIONS =
        feature(device, D3D12_FEATURE_D3D12_OPTIONS).unwrap_or_default();
    let waves: D3D12_FEATURE_DATA_D3D12_OPTIONS1 =
        feature(device, D3D12_FEATURE_D3D12_OPTIONS1).unwrap_or_default();
    let ray_tracing: D3D12_FEATURE_DATA_D3D12_OPTIONS5 =
        feature(device, D3D12_FEATURE_D3D12_OPTIONS5).unwrap_or_default();
    let mesh: D3D12_FEATURE_DATA_D3D12_OPTIONS7 =
        feature(device, D3D12_FEATURE_D3D12_OPTIONS7).unwrap_or_default();
    let barriers: D3D12_FEATURE_DATA_D3D12_OPTIONS12 =
        feature(device, D3D12_FEATURE_D3D12_OPTIONS12).unwrap_or_default();
    let upload: D3D12_FEATURE_DATA_D3D12_OPTIONS16 =
        feature(device, D3D12_FEATURE_D3D12_OPTIONS16).unwrap_or_default();
    let architecture: D3D12_FEATURE_DATA_ARCHITECTURE1 =
        feature(device, D3D12_FEATURE_ARCHITECTURE1).unwrap_or_default();
    let interpolation: D3D12_FEATURE_DATA_D3D12_OPTIONS3 =
        feature(device, D3D12_FEATURE_D3D12_OPTIONS3).unwrap_or_default();
    let low_precision: D3D12_FEATURE_DATA_D3D12_OPTIONS4 =
        feature(device, D3D12_FEATURE_D3D12_OPTIONS4).unwrap_or_default();
    let typed_atomics: D3D12_FEATURE_DATA_D3D12_OPTIONS9 =
        feature(device, D3D12_FEATURE_D3D12_OPTIONS9).unwrap_or_default();
    let heap_atomics: D3D12_FEATURE_DATA_D3D12_OPTIONS11 =
        feature(device, D3D12_FEATURE_D3D12_OPTIONS11).unwrap_or_default();
    let heaps: D3D12_FEATURE_DATA_D3D12_OPTIONS19 =
        feature(device, D3D12_FEATURE_D3D12_OPTIONS19).unwrap_or_default();
    Capabilities {
        shader_model: shader_model(device),
        wave_ops: waves.WaveOps.as_bool(),
        wave_lanes_min: waves.WaveLaneCountMin,
        wave_lanes_max: waves.WaveLaneCountMax,
        mesh_shader_tier: mesh.MeshShaderTier.0,
        raytracing_tier: ray_tracing.RaytracingTier.0,
        resource_binding_tier: options.ResourceBindingTier.0,
        tiled_resources_tier: options.TiledResourcesTier.0,
        enhanced_barriers: barriers.EnhancedBarriersSupported.as_bool(),
        gpu_upload_heap: upload.GPUUploadHeapSupported.as_bool(),
        existing_heap_from_file_mapping: device.cast::<ID3D12Device3>().is_ok(),
        existing_heap_from_address_range: device.cast::<ID3D12Device13>().is_ok(),
        uma: architecture.UMA.as_bool(),
        typed_uav_loads: options.TypedUAVLoadAdditionalFormats.as_bool(),
        int64_ops: waves.Int64ShaderOps.as_bool(),
        native_16_bit: low_precision.Native16BitShaderOpsSupported.as_bool(),
        barycentrics: interpolation.BarycentricsSupported.as_bool(),
        atomic_int64_typed: typed_atomics.AtomicInt64OnTypedResourceSupported.as_bool(),
        atomic_int64_heap: heap_atomics
            .AtomicInt64OnDescriptorHeapResourceSupported
            .as_bool(),
        relaxed_format_casting: barriers.RelaxedFormatCastingSupported.as_bool(),
        max_view_heap: heaps.MaxViewDescriptorHeapSize,
        max_sampler_heap: heaps.MaxSamplerDescriptorHeapSize,
        aniso_point_mip: heaps.AnisoFilterWithPointMipSupported.as_bool(),
    }
}

/// One feature-support structure, or `None` when the runtime does not know
/// the feature.
fn feature<T: Default>(device: &ID3D12Device, which: D3D12_FEATURE) -> Option<T> {
    let mut data = T::default();
    let size = u32::try_from(size_of::<T>()).ok()?;
    let pointer = (&raw mut data).cast::<c_void>();
    unsafe { device.CheckFeatureSupport(which, pointer, size) }
        .ok()
        .map(|()| data)
}

/// The highest shader model the device supports, as `(major, minor)`. The
/// runtime refuses a requested model it does not know, so the request
/// starts high and steps down until one is accepted.
fn shader_model(device: &ID3D12Device) -> (u8, u8) {
    (0x60_u8..=0x69)
        .rev()
        .find_map(|candidate| shader_model_at_most(device, candidate))
        .map_or((0, 0), |model| (model >> 4, model & 0x0F))
}

/// The highest shader model up to `candidate`, if the runtime knows `candidate`.
fn shader_model_at_most(device: &ID3D12Device, candidate: u8) -> Option<u8> {
    let mut data = D3D12_FEATURE_DATA_SHADER_MODEL {
        HighestShaderModel: D3D_SHADER_MODEL(i32::from(candidate)),
    };
    let size = u32::try_from(size_of::<D3D12_FEATURE_DATA_SHADER_MODEL>()).ok()?;
    let pointer = (&raw mut data).cast::<c_void>();
    unsafe { device.CheckFeatureSupport(D3D12_FEATURE_SHADER_MODEL, pointer, size) }.ok()?;
    u8::try_from(data.HighestShaderModel.0).ok()
}

/// The UTF-16 text in a fixed-size buffer, up to its first NUL.
pub(crate) fn wide_text(units: &[u16]) -> String {
    let end = units
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(units.len());
    String::from_utf16_lossy(units.get(..end).unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::{
        DriverVersion, Vendor, adapters, choose, main_display, main_output, preferred_card,
    };

    /// The packed driver version splits into its four parts and NVIDIA's
    /// release number.
    #[test]
    fn driver_version_parts() {
        let packed = (32_i64 << 48) | (16_i64 << 16) | 0x085C;
        let version = DriverVersion::from_packed(packed);
        assert_eq!(version.to_string(), "32.0.16.2140");
        assert_eq!(version.nvidia_release(), "621.40");
        assert_eq!(version.nvidia_number(), 62_140);
        assert_eq!(DriverVersion([32, 0, 16, 1714]).nvidia_number(), 61_714);
    }

    /// Vendor ids map to names, unknown ones keep their id.
    #[test]
    fn vendors() {
        assert_eq!(Vendor::from_pci_id(0x10DE), Vendor::Nvidia);
        assert_eq!(Vendor::from_pci_id(0x1234).to_string(), "vendor 0x1234");
    }

    /// AMD's id is AMD's card unless the description names NVIDIA, as a
    /// translation layer reports an NVIDIA card under AMD's id.
    #[test]
    fn amd_id_beside_an_nvidia_name() {
        let radeon = "AMD Radeon RX 7900 XTX";
        assert_eq!(Vendor::of_adapter(0x1002, radeon), Vendor::Amd);
        assert_eq!(
            Vendor::of_adapter(0x1002, "NVIDIA GeForce GTX 1660 SUPER"),
            Vendor::Nvidia
        );
        assert_eq!(
            Vendor::of_adapter(0x10DE, "NVIDIA GeForce RTX 5070 Laptop GPU"),
            Vendor::Nvidia
        );
        assert_eq!(Vendor::of_adapter(0x8086, "Intel Arc A770"), Vendor::Intel);
    }

    /// Every Windows machine lists at least the software adapter.
    #[test]
    fn this_machine_has_adapters() {
        assert_ne!(adapters().unwrap().len(), 0);
    }

    /// A main display, where there is one, has a size and a device name.
    #[test]
    fn main_display_has_a_size() {
        if let Some((width, height)) = main_display() {
            assert!(width > 0 && height > 0);
        }
        if let Some(output) = main_output() {
            assert!(
                output.device_name.starts_with(r"\\.\"),
                "{}",
                output.device_name
            );
        }
    }

    /// The card Ravana runs on is a hardware card of the full list, named
    /// and numbered as the list has it; while `RAVANA_ADAPTER` names none,
    /// no other hardware card has more memory of its own.
    #[test]
    fn preferred_card_is_listed() {
        let card = preferred_card().unwrap();
        let listed = adapters().unwrap();
        assert!(listed.iter().any(|adapter| adapter.name == card.name
            && adapter.luid == card.luid
            && !adapter.software));
        if std::env::var_os("RAVANA_ADAPTER").is_none() {
            assert!(
                listed
                    .iter()
                    .filter(|adapter| !adapter.software)
                    .all(|adapter| adapter.dedicated_video_memory <= card.memory)
            );
        }
    }

    /// The card is chosen by a name it holds, in any case, else by the most
    /// memory of its own, the first of equals; a name nothing holds falls
    /// back to memory, and no cards choose nothing.
    #[test]
    fn the_card_is_chosen() {
        let cards = [
            ("Built-in Graphics 770", 128 << 20),
            ("Discrete Card 12 GB", 12 << 30),
            ("Second Discrete Card", 12 << 30),
        ];
        assert_eq!(choose(&cards, None), Some(1));
        assert_eq!(choose(&cards, Some("  built-IN ")), Some(0));
        assert_eq!(choose(&cards, Some("second")), Some(2));
        assert_eq!(choose(&cards, Some("absent")), Some(1));
        assert_eq!(choose(&cards, Some("   ")), Some(1));
        assert_eq!(choose(&[], Some("card")), None);
    }
}
