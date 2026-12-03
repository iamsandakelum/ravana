//! `d3d12_xs.dll`, the graphics entry points: the graphics virtual-memory
//! setup the title asks for before its first graphics allocation, the
//! device interface id it imports as data, and device creation and root
//! signatures, which are the graphics layer's: it hands them over with
//! [`set_graphics`]. Until it has, a title asking for a device ends there,
//! cleanly, with "graphics not ready".

use std::ffi::c_void;
use std::sync::OnceLock;

use windows::Win32::System::SystemInformation::{GetSystemInfo, SYSTEM_INFO};
use windows::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};

use crate::com::{E_FAIL, E_INVALIDARG, S_OK};

/// `IID_ID3D12Device`, the interface id the graphics layer creates
/// devices by, as its 16 bytes.
static DEVICE_IID: [u8; 16] = [
    0xf1, 0x19, 0x98, 0x18, 0xb6, 0x1d, 0x57, 0x4b, 0xbe, 0x54, 0x18, 0x21, 0x33, 0x9b, 0x85, 0xf7,
];

/// `DXGI_ERROR_DEVICE_REMOVED`, the exit code of a run whose host GPU
/// failed.
const DEVICE_REMOVED: u32 = 0x887A_0005;

/// What `D3D12ConfigureVirtualMemoryX` takes and fills in.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VirtualMemory {
    /// Configuration flags.
    flags: u32,
    /// The size of the GPU page table, in 4 MiB pages.
    page_table_pages: u32,
    /// Memory kept across title processes for the frame buffer.
    preserved_bytes: u32,
    /// Out: the lowest graphics address.
    lowest: u64,
    /// Out: the highest graphics address.
    highest: u64,
}

/// `D3D12XboxCreateDevice(adapter, parameters, iid, device out)`.
pub type CreateDevice =
    unsafe extern "system" fn(*mut c_void, *const c_void, *const c_void, *mut *mut c_void) -> i32;

/// `D3D12SerializeRootSignature(description, version, blob out, error
/// out)`.
pub type Serialize =
    unsafe extern "system" fn(*const c_void, u32, *mut *mut c_void, *mut *mut c_void) -> i32;

/// `D3D12SerializeVersionedRootSignature(description, blob out, error
/// out)`.
pub type SerializeVersioned =
    unsafe extern "system" fn(*const c_void, *mut *mut c_void, *mut *mut c_void) -> i32;

/// `D3D12CreateRootSignatureDeserializer(data, size, iid, deserializer
/// out)`.
pub type CreateDeserializer =
    unsafe extern "system" fn(*const c_void, usize, *const c_void, *mut *mut c_void) -> i32;

/// The graphics layer's entry points.
#[derive(Debug, Clone, Copy)]
pub struct Graphics {
    /// Device creation: it first takes the title's general allocator and
    /// the console memory's page-alias mappers for resource memory, and
    /// the host-GPU failure handler, [`host_gpu_failure`].
    pub create_device: CreateDevice,
    /// Root signatures serialized.
    pub serialize: Serialize,
    /// Versioned root signatures serialized.
    pub serialize_versioned: SerializeVersioned,
    /// Root signature deserializers.
    pub create_deserializer: CreateDeserializer,
}

/// The graphics layer's entry points, once handed over.
static GRAPHICS: OnceLock<Graphics> = OnceLock::new();

/// Hands the graphics layer's entry points over; only the first counts.
pub fn set_graphics(graphics: Graphics) {
    let _ = GRAPHICS.set(graphics);
}

/// The address of the device interface id the title imports as data.
pub fn device_iid() -> usize {
    DEVICE_IID.as_ptr().expose_provenance()
}

/// Ends the run as the console ends a title whose GPU failed: the crash
/// log says what failed, and the process ends with
/// `DXGI_ERROR_DEVICE_REMOVED`.
pub fn host_gpu_failure(what: &str) -> ! {
    crate::loader::crash_note(&format!("Ravana: the graphics card failed: {what}"));
    let process = unsafe { GetCurrentProcess() };
    let _ = unsafe { TerminateProcess(process, DEVICE_REMOVED) };
    std::process::abort()
}

/// The lowest and highest addresses of user space.
fn user_space() -> (u64, u64) {
    let mut info = SYSTEM_INFO::default();
    unsafe { GetSystemInfo(&raw mut info) };
    (
        info.lpMinimumApplicationAddress.addr() as u64,
        info.lpMaximumApplicationAddress.addr() as u64,
    )
}

/// `D3D12ConfigureVirtualMemoryX(configuration)`, called before any
/// graphics allocation. The inputs size console structures Ravana does
/// not have; the range out is all of user space, as graphics addresses
/// are the title's own addresses here.
///
/// # Safety
///
/// `configuration` must be null or the title's configuration.
unsafe extern "system" fn configure_virtual_memory(configuration: *mut VirtualMemory) -> i32 {
    if configuration.is_null() {
        return E_INVALIDARG;
    }
    let mut asked = unsafe { configuration.read_unaligned() };
    let (lowest, highest) = user_space();
    tracing::info!(
        target: "d3d12",
        flags = format_args!("{:#x}", asked.flags),
        page_table_mib = u64::from(asked.page_table_pages) * 4,
        preserved_mib = asked.preserved_bytes >> 20,
        "graphics virtual memory configured"
    );
    asked.lowest = lowest;
    asked.highest = highest;
    unsafe { configuration.write_unaligned(asked) };
    S_OK
}

/// `D3D12XboxCreateDevice(adapter, parameters, iid, device out)`: the
/// graphics layer's; without one, the run ends here, cleanly.
///
/// # Safety
///
/// As the graphics layer's.
unsafe extern "system" fn create_device(
    adapter: *mut c_void,
    parameters: *const c_void,
    iid: *const c_void,
    out: *mut *mut c_void,
) -> i32 {
    if let Some(graphics) = GRAPHICS.get() {
        return unsafe { (graphics.create_device)(adapter, parameters, iid, out) };
    }
    tracing::error!(target: "d3d12", "graphics not ready: the title asked for its device");
    crate::lifecycle::end("graphics not ready", None);
    loop {
        std::thread::park();
    }
}

/// `D3D12SerializeRootSignature(description, version, blob out, error
/// out)`: the graphics layer's.
///
/// # Safety
///
/// As the graphics layer's.
unsafe extern "system" fn serialize(
    description: *const c_void,
    version: u32,
    blob: *mut *mut c_void,
    error: *mut *mut c_void,
) -> i32 {
    match GRAPHICS.get() {
        Some(graphics) => unsafe { (graphics.serialize)(description, version, blob, error) },
        None => E_FAIL,
    }
}

/// `D3D12SerializeVersionedRootSignature(description, blob out, error
/// out)`: the graphics layer's.
///
/// # Safety
///
/// As the graphics layer's.
unsafe extern "system" fn serialize_versioned(
    description: *const c_void,
    blob: *mut *mut c_void,
    error: *mut *mut c_void,
) -> i32 {
    match GRAPHICS.get() {
        Some(graphics) => unsafe { (graphics.serialize_versioned)(description, blob, error) },
        None => E_FAIL,
    }
}

/// `D3D12CreateRootSignatureDeserializer(data, size, iid, deserializer
/// out)`: the graphics layer's.
///
/// # Safety
///
/// As the graphics layer's.
unsafe extern "system" fn create_deserializer(
    data: *const c_void,
    size: usize,
    iid: *const c_void,
    out: *mut *mut c_void,
) -> i32 {
    match GRAPHICS.get() {
        Some(graphics) => unsafe { (graphics.create_deserializer)(data, size, iid, out) },
        None => E_FAIL,
    }
}

/// The graphics entry points, and the device interface id as data.
pub fn exports() -> Vec<(&'static str, usize)> {
    vec![
        (
            "D3D12ConfigureVirtualMemoryX",
            configure_virtual_memory as *const () as usize,
        ),
        ("D3D12XboxCreateDevice", create_device as *const () as usize),
        (
            "D3D12SerializeRootSignature",
            serialize as *const () as usize,
        ),
        (
            "D3D12SerializeVersionedRootSignature",
            serialize_versioned as *const () as usize,
        ),
        (
            "D3D12CreateRootSignatureDeserializer",
            create_deserializer as *const () as usize,
        ),
        ("IID_ID3D12Device", device_iid()),
    ]
}

#[cfg(test)]
mod tests {
    use super::{DEVICE_IID, VirtualMemory, configure_virtual_memory, device_iid};
    use crate::com::Guid;
    use crate::imports;

    /// The configuration is the console's 32 bytes, and the range covers
    /// user space.
    #[test]
    fn fills_in_the_range() {
        assert_eq!(size_of::<VirtualMemory>(), 0x20);
        let mut configuration = VirtualMemory::default();
        assert_eq!(
            unsafe { configure_virtual_memory(&raw mut configuration) },
            0
        );
        assert!(configuration.lowest > 0 && configuration.highest > 1 << 40);
        assert!(unsafe { configure_virtual_memory(std::ptr::null_mut()) } < 0);
    }

    /// Case 8.9.1: `IID_ID3D12Device` binds to the 16 bytes of the device
    /// interface id, data rather than code.
    #[test]
    fn the_device_id_is_data() {
        let bound = imports::ravana("d3d12_xs.dll", "IID_ID3D12Device").unwrap();
        assert_eq!(bound, device_iid());
        let id = unsafe { Guid::read(std::ptr::with_exposed_provenance(bound)) }.unwrap();
        let expected = Guid::new(
            0x1898_19f1,
            0x1db6,
            0x4b57,
            [0xbe, 0x54, 0x18, 0x21, 0x33, 0x9b, 0x85, 0xf7],
        );
        assert_eq!(id, expected);
        assert_eq!(DEVICE_IID.len(), 16);
    }
}
