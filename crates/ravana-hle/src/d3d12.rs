//! `d3d12_xs.dll`: the graphics virtual memory setup the game asks for
//! before its first graphics allocation. Device creation and the rest of
//! the graphics API follow with the graphics layer.

use windows::Win32::System::SystemInformation::{GetSystemInfo, SYSTEM_INFO};

/// `S_OK`.
const S_OK: i32 = 0;

/// `E_INVALIDARG`.
const E_INVALIDARG: i32 = 0x8007_0057_u32.cast_signed();

/// What `D3D12ConfigureVirtualMemoryX` takes and fills in.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct VirtualMemory {
    /// Configuration flags.
    flags: u32,
    /// The size of the GPU page table, in 4 MiB pages.
    page_table_pages: u32,
    /// Memory kept across game processes for the frame buffer.
    preserved_bytes: u32,
    /// Out: the lowest graphics address.
    lowest: u64,
    /// Out: the highest graphics address.
    highest: u64,
}

/// Ravana's implementation of the `d3d12_xs.dll` export `name`, if any.
pub(crate) fn find(name: &str) -> Option<*const ()> {
    let function = match name {
        "D3D12ConfigureVirtualMemoryX" => configure_virtual_memory as *const (),
        _ => return None,
    };
    Some(function)
}

/// `D3D12ConfigureVirtualMemoryX`, called before any graphics allocation.
/// The inputs size console structures Ravana does not have; the range out
/// is all of user space, since graphics addresses are the game's own
/// addresses here.
///
/// # Safety
///
/// `config` is null or points to the game's configuration.
unsafe extern "system" fn configure_virtual_memory(config: *mut VirtualMemory) -> i32 {
    if config.is_null() {
        return E_INVALIDARG;
    }
    let mut asked = unsafe { config.read_unaligned() };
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
    unsafe { config.write_unaligned(asked) };
    S_OK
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

#[cfg(test)]
mod tests {
    use super::{VirtualMemory, configure_virtual_memory};

    /// The structure is the console's 32 bytes, and the range covers user
    /// space.
    #[test]
    fn fills_in_the_range() {
        assert_eq!(size_of::<VirtualMemory>(), 0x20);
        let mut config = VirtualMemory::default();
        assert_eq!(unsafe { configure_virtual_memory(&raw mut config) }, 0);
        assert!(config.lowest > 0 && config.highest > 1 << 40);
        assert!(unsafe { configure_virtual_memory(std::ptr::null_mut()) } < 0);
    }
}
