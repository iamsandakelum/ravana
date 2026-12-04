//! `d3d12_xs.dll`, the graphics entry points: the graphics virtual-memory
//! setup the title asks for before its first graphics allocation, the
//! device interface id it imports as data, device creation, which hands
//! the graphics crate the failure handler and has it make the PC's device
//! before it answers with the console's, and root signatures, which the
//! graphics crate does not write yet: each fails, said once.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};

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

/// The root-signature entry points the title called, each warned of once:
/// serializing, serializing a versioned one, and making a deserializer.
static ROOT_SIGNATURES_CALLED: [AtomicBool; 3] = [const { AtomicBool::new(false) }; 3];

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
/// graphics crate takes the host-GPU failure handler, [`host_gpu_failure`],
/// the page mappers its queues' page-mapping copies go through, and the
/// title allocators of its resources (the title's own, its hooks honoured,
/// for committed resources; Ravana's own for heaps), and makes the PC's
/// device (a card that cannot run the translated programs
/// ends the run there), then answers with the console's device.
///
/// # Safety
///
/// The title's arguments: `parameters` null or its creation parameters,
/// `iid` null or an interface id, `out` null or room for a pointer.
unsafe extern "system" fn create_device(
    adapter: *mut c_void,
    parameters: *const c_void,
    iid: *const c_void,
    out: *mut *mut c_void,
) -> i32 {
    ravana_graphics::failure::on_failure(host_gpu_failure);
    ravana_graphics::queue::pages::set_mappers(ravana_graphics::queue::pages::Mappers {
        one: crate::xmem::map::copy,
        many: crate::xmem::map::copy_many,
    });
    ravana_graphics::resource::objects::set_allocators(
        ravana_graphics::resource::objects::Allocators {
            game: ravana_graphics::resource::objects::Allocator {
                allocate: crate::xmem::alloc::alloc,
                free: crate::xmem::alloc::free,
            },
            own: ravana_graphics::resource::objects::Allocator {
                allocate: crate::xmem::alloc::alloc_default,
                free: crate::xmem::alloc::free_default,
            },
        },
    );
    let _ = ravana_graphics::host::host();
    unsafe { ravana_graphics::device::create(adapter, parameters, iid.cast(), out) }
}

/// A root-signature entry point the graphics crate does not write yet,
/// numbered `index` and named `name`: warned of the first time, and
/// failed.
fn root_signatures_unwritten(index: usize, name: &'static str) -> i32 {
    let called = ROOT_SIGNATURES_CALLED
        .get(index)
        .is_none_or(|called| called.swap(true, Ordering::Relaxed));
    if !called {
        tracing::warn!(target: "d3d12", export = name, "the title called a root-signature entry point Ravana has not written");
    }
    E_FAIL
}

/// `D3D12SerializeRootSignature(description, version, blob out, error
/// out)`: not written yet.
extern "system" fn serialize(
    _description: *const c_void,
    _version: u32,
    _blob: *mut *mut c_void,
    _error: *mut *mut c_void,
) -> i32 {
    root_signatures_unwritten(0, "D3D12SerializeRootSignature")
}

/// `D3D12SerializeVersionedRootSignature(description, blob out, error
/// out)`: not written yet.
extern "system" fn serialize_versioned(
    _description: *const c_void,
    _blob: *mut *mut c_void,
    _error: *mut *mut c_void,
) -> i32 {
    root_signatures_unwritten(1, "D3D12SerializeVersionedRootSignature")
}

/// `D3D12CreateRootSignatureDeserializer(data, size, iid, deserializer
/// out)`: not written yet.
extern "system" fn create_deserializer(
    _data: *const c_void,
    _size: usize,
    _iid: *const c_void,
    _out: *mut *mut c_void,
) -> i32 {
    root_signatures_unwritten(2, "D3D12CreateRootSignatureDeserializer")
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

    /// Spec 08 case 8.9: the configuration is the console's
    /// 32 bytes, the range is user space with a heap allocation inside it,
    /// and no configuration is invalid.
    #[test]
    fn fills_in_the_range() {
        assert_eq!(size_of::<VirtualMemory>(), 0x20);
        let mut configuration = VirtualMemory::default();
        assert_eq!(
            unsafe { configure_virtual_memory(&raw mut configuration) },
            0
        );
        assert!(configuration.lowest > 0 && configuration.highest > 1 << 40);
        let held = Box::new([0x3C_u8; 48]);
        let address = std::ptr::from_ref(&*held).addr() as u64;
        assert!((configuration.lowest..configuration.highest).contains(&address));
        assert!(unsafe { configure_virtual_memory(std::ptr::null_mut()) } < 0);
    }

    /// The root-signature entry points the graphics crate does not write
    /// yet fail, every time.
    #[test]
    fn root_signatures_fail_for_now() {
        for _ in 0..2 {
            let failed = super::serialize(
                std::ptr::null(),
                1,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            );
            assert_eq!(failed, crate::com::E_FAIL);
        }
        let failed =
            super::create_deserializer(std::ptr::null(), 0, std::ptr::null(), std::ptr::null_mut());
        assert_eq!(failed, crate::com::E_FAIL);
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
