//! Virtual memory: allocations within an address range, placeholders, and
//! section views mapped into placeholders.

use std::ffi::c_void;

use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Diagnostics::Debug::ReadProcessMemory;
use windows::Win32::System::Memory::{
    GetWriteWatch, MEM_ADDRESS_REQUIREMENTS, MEM_EXTENDED_PARAMETER, MEM_EXTENDED_PARAMETER_0,
    MEM_EXTENDED_PARAMETER_1, MEM_PRESERVE_PLACEHOLDER, MEM_RELEASE, MEM_REPLACE_PLACEHOLDER,
    MEM_RESERVE, MEM_RESERVE_PLACEHOLDER, MEM_UNMAP_WITH_TRANSIENT_BOOST, MEMORY_BASIC_INFORMATION,
    MapViewOfFile3, MemExtendedParameterAddressRequirements, PAGE_NOACCESS, PAGE_PROTECTION_FLAGS,
    UnmapViewOfFile2, VIRTUAL_ALLOCATION_TYPE, VIRTUAL_FREE_TYPE, VirtualAlloc2, VirtualFree,
    VirtualProtect, VirtualQuery,
};
use windows::Win32::System::ProcessStatus::GetMappedFileNameW;
use windows::Win32::System::Threading::GetCurrentProcess;

use crate::{SysError, SysResult};

/// `VirtualFree`'s flag that joins neighbouring placeholders.
const MEM_COALESCE_PLACEHOLDERS: u32 = 0x1;

/// `VirtualQuery`'s state of reserved memory.
const MEM_RESERVE_STATE: u32 = 0x2000;

/// `VirtualQuery`'s state of free addresses.
const MEM_FREE_STATE: u32 = 0x1_0000;

/// `VirtualQuery`'s state of committed memory.
const MEM_COMMIT_STATE: u32 = 0x1000;

/// `VirtualQuery`'s kind of private memory.
const MEM_PRIVATE_KIND: u32 = 0x2_0000;

/// `VirtualQuery`'s kind of memory of sections and mapped files.
const MEM_MAPPED_KIND: u32 = 0x4_0000;

/// `VirtualQuery`'s kind of memory of executables and libraries.
const MEM_IMAGE_KIND: u32 = 0x100_0000;

/// `VirtualAlloc2`'s flag that takes the highest suitable address.
const MEM_TOP_DOWN: u32 = 0x10_0000;

/// Where an allocation may be placed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Placement {
    /// Lowest acceptable start address; 0 for no lower bound.
    pub lowest: usize,
    /// Highest acceptable end address (inclusive); 0 for no upper bound.
    pub highest: usize,
    /// Required alignment of the start address; 0 for the default 64 KiB.
    pub alignment: usize,
    /// Whether the highest acceptable address is taken first.
    pub top_down: bool,
}

impl Placement {
    /// No constraint at all.
    pub const ANYWHERE: Self = Self {
        lowest: 0,
        highest: 0,
        alignment: 0,
        top_down: false,
    };
}

/// What `VirtualQuery` reports for one region.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Region {
    /// Start of the region.
    pub base: usize,
    /// Start of the allocation the region belongs to.
    pub allocation_base: usize,
    /// Protection the allocation was made with.
    pub allocation_protect: u32,
    /// Size of the region.
    pub size: usize,
    /// `MEM_COMMIT`, `MEM_RESERVE` or `MEM_FREE`.
    pub state: u32,
    /// Current protection.
    pub protect: u32,
    /// `MEM_PRIVATE`, `MEM_MAPPED` or `MEM_IMAGE`.
    pub kind: u32,
}

/// Whether every byte of the `bytes` bytes at `address` is committed and
/// readable, so a read cannot fault.
pub fn readable(address: usize, bytes: usize) -> bool {
    const COMMITTED: u32 = 0x1000;
    const NO_ACCESS: u32 = 0x01;
    const GUARD: u32 = 0x100;
    const READABLE: u32 = 0x02 | 0x04 | 0x08 | 0x20 | 0x40 | 0x80;
    let Some(end) = address.checked_add(bytes) else {
        return false;
    };
    let mut at = address;
    while at < end {
        let Ok(region) = query(at) else {
            return false;
        };
        let usable = region.state == COMMITTED
            && region.protect & (NO_ACCESS | GUARD) == 0
            && region.protect & READABLE != 0;
        if !usable || region.size == 0 {
            return false;
        }
        at = region.base.saturating_add(region.size);
    }
    true
}

/// Whether every byte of the `bytes` bytes at `address` is committed and
/// writable, so a store cannot fault.
pub fn writable(address: usize, bytes: usize) -> bool {
    const COMMITTED: u32 = 0x1000;
    const NO_ACCESS: u32 = 0x01;
    const GUARD: u32 = 0x100;
    const WRITABLE: u32 = 0x04 | 0x08 | 0x40 | 0x80;
    let Some(end) = address.checked_add(bytes.max(1)) else {
        return false;
    };
    let mut at = address;
    while at < end {
        let Ok(region) = query(at) else {
            return false;
        };
        let usable = region.state == COMMITTED
            && region.protect & (NO_ACCESS | GUARD) == 0
            && region.protect & WRITABLE != 0;
        if !usable || region.size == 0 {
            return false;
        }
        at = region.base.saturating_add(region.size);
    }
    true
}

/// Reads `out.len()` bytes at `address` of this process through the
/// kernel, which reports an address that cannot be read instead of
/// faulting; how many bytes were read.
pub fn read_own(address: usize, out: &mut [u8]) -> usize {
    let mut read = 0_usize;
    let process = unsafe { GetCurrentProcess() };
    let done = unsafe {
        ReadProcessMemory(
            process,
            address as *const c_void,
            out.as_mut_ptr().cast(),
            out.len(),
            Some(&raw mut read),
        )
    };
    if done.is_ok() { read } else { 0 }
}

/// `VirtualAlloc2`'s flag that has Windows note which pages of a private
/// reservation are written, for [`written_pages`].
pub const WRITE_WATCH: u32 = 0x20_0000;

/// Lists in `out` the 4 KiB pages of `[base, base + size)` written since
/// the last call, and forgets them, so each write is told once. The range
/// must lie in one reservation made with [`WRITE_WATCH`]; `None` when it
/// does not. Pages past `out`'s room are not listed and stay noted.
pub fn written_pages(base: usize, size: usize, out: &mut [usize]) -> Option<usize> {
    const RESET: u32 = 1;
    let mut count = out.len();
    let mut granularity = 0_u32;
    let answer = unsafe {
        GetWriteWatch(
            RESET,
            base as *const c_void,
            size,
            Some(out.as_mut_ptr().cast::<*mut c_void>()),
            Some(&raw mut count),
            Some(&raw mut granularity),
        )
    };
    (answer == 0).then_some(count.min(out.len()))
}

/// What `NtQueryVirtualMemory` reports about a region with its extended
/// region class.
#[repr(C)]
#[derive(Debug, Default)]
struct RegionInformation {
    /// Start of the allocation.
    allocation_base: usize,
    /// Protection the allocation was made with.
    allocation_protect: u32,
    /// Bits saying what the region is; 0x100 a placeholder reservation.
    region_type: u32,
    /// Bytes of the region.
    region_size: usize,
    /// Bytes committed in it.
    commit_size: usize,
    /// The memory partition.
    partition_id: usize,
    /// The preferred processor node.
    node_preference: usize,
}

#[link(name = "ntdll", kind = "raw-dylib")]
unsafe extern "system" {
    /// Windows' query of a region of a process's memory.
    fn NtQueryVirtualMemory(
        process: isize,
        address: *const c_void,
        class: u32,
        information: *mut c_void,
        length: usize,
        returned: *mut usize,
    ) -> i32;
}

/// Whether `address` lies in a placeholder reservation, where only a view
/// mapped in its place can put pages; `None` when Windows does not say.
pub fn is_placeholder(address: usize) -> Option<bool> {
    const REGION_INFORMATION_EX: u32 = 7;
    const PLACEHOLDER: u32 = 0x100;
    const CURRENT_PROCESS: isize = -1;
    let mut information = RegionInformation::default();
    let status = unsafe {
        NtQueryVirtualMemory(
            CURRENT_PROCESS,
            address as *const c_void,
            REGION_INFORMATION_EX,
            (&raw mut information).cast::<c_void>(),
            size_of::<RegionInformation>(),
            std::ptr::null_mut(),
        )
    };
    (status >= 0).then_some(information.region_type & PLACEHOLDER != 0)
}

/// Allocates `size` bytes with Windows allocation type `kind` and
/// protection `protect`, at `base` when given, else anywhere within
/// `placement`. Returns the start address.
///
/// # Errors
///
/// Returns an error when Windows refuses the allocation.
pub fn allocate(
    base: Option<usize>,
    size: usize,
    kind: u32,
    protect: u32,
    placement: Placement,
) -> SysResult<usize> {
    let kind = VIRTUAL_ALLOCATION_TYPE(if placement.top_down && base.is_none() {
        kind | MEM_TOP_DOWN
    } else {
        kind
    });
    let address = match base {
        Some(base) => unsafe {
            VirtualAlloc2(None, Some(base as *const c_void), size, kind, protect, None)
        },
        None if placement == Placement::ANYWHERE => unsafe {
            VirtualAlloc2(None, None, size, kind, protect, None)
        },
        None => {
            let mut requirements = requirements(placement);
            let mut parameters = [address_parameter(&mut requirements)];
            unsafe { VirtualAlloc2(None, None, size, kind, protect, Some(&mut parameters)) }
        }
    };
    if address.is_null() {
        return Err(SysError::new(
            "VirtualAlloc2",
            windows::core::Error::from_thread(),
        ));
    }
    Ok(address as usize)
}

/// Reserves a placeholder of `size` bytes within `placement`, into which
/// section views can later be mapped. Returns its start address.
///
/// # Errors
///
/// Returns an error when Windows refuses the reservation.
pub fn reserve_placeholder(size: usize, placement: Placement) -> SysResult<usize> {
    allocate(
        None,
        size,
        (MEM_RESERVE | MEM_RESERVE_PLACEHOLDER).0,
        PAGE_NOACCESS.0,
        placement,
    )
}

/// The region that contains `address`.
///
/// # Errors
///
/// Returns an error when Windows cannot describe the address.
pub fn query(address: usize) -> SysResult<Region> {
    let mut info = MEMORY_BASIC_INFORMATION::default();
    let written = unsafe {
        VirtualQuery(
            Some(address as *const c_void),
            &raw mut info,
            size_of::<MEMORY_BASIC_INFORMATION>(),
        )
    };
    if written == 0 {
        return Err(SysError::new(
            "VirtualQuery",
            windows::core::Error::from_thread(),
        ));
    }
    Ok(Region {
        base: info.BaseAddress as usize,
        allocation_base: info.AllocationBase as usize,
        allocation_protect: info.AllocationProtect.0,
        size: info.RegionSize,
        state: info.State.0,
        protect: info.Protect.0,
        kind: info.Type.0,
    })
}

/// Frees memory with Windows free type `kind` (`MEM_RELEASE` or
/// `MEM_DECOMMIT`).
///
/// # Errors
///
/// Returns an error when Windows refuses.
///
/// # Safety
///
/// Nothing may use the freed range afterwards.
pub unsafe fn free(address: usize, size: usize, kind: u32) -> SysResult<()> {
    unsafe { VirtualFree(address as *mut c_void, size, VIRTUAL_FREE_TYPE(kind)) }
        .map_err(|source| SysError::new("VirtualFree", source))
}

/// Splits the placeholder that contains `[address, address + size)` so that
/// this exact range becomes a placeholder of its own.
///
/// # Errors
///
/// Returns an error when the range is not inside one placeholder.
///
/// # Safety
///
/// The range must lie inside a placeholder that nothing maps yet.
pub unsafe fn split_placeholder(address: usize, size: usize) -> SysResult<()> {
    let kind = VIRTUAL_FREE_TYPE(MEM_RELEASE.0 | MEM_PRESERVE_PLACEHOLDER.0);
    unsafe { VirtualFree(address as *mut c_void, size, kind) }
        .map_err(|source| SysError::new("VirtualFree", source))
}

/// Joins the neighbouring placeholders that exactly cover
/// `[address, address + size)` into one.
///
/// # Errors
///
/// Returns an error when the range holds anything but placeholders, or
/// does not start and end on placeholder boundaries.
///
/// # Safety
///
/// The range must hold only placeholders of one original reservation.
pub unsafe fn coalesce_placeholders(address: usize, size: usize) -> SysResult<()> {
    let kind = VIRTUAL_FREE_TYPE(MEM_RELEASE.0 | MEM_COALESCE_PLACEHOLDERS);
    unsafe { VirtualFree(address as *mut c_void, size, kind) }
        .map_err(|source| SysError::new("VirtualFree", source))
}

/// Makes `address` the start of an allocation when it lies inside a
/// reservation, by splitting the placeholder that holds it. Returns whether
/// `address` starts an allocation afterwards.
///
/// # Errors
///
/// Returns an error when Windows cannot describe the address.
///
/// # Safety
///
/// A reservation holding `address` must be a placeholder.
pub unsafe fn ensure_boundary(address: usize) -> SysResult<bool> {
    let region = query(address)?;
    if region.allocation_base == address || region.allocation_base == 0 {
        return Ok(true);
    }
    if region.state != MEM_RESERVE_STATE {
        return Ok(false);
    }
    Ok(unsafe { split_placeholder(address, region.size) }.is_ok())
}

/// Maps `size` bytes of `section` starting at `offset` into the placeholder
/// that exactly covers `[address, address + size)`, read-write.
///
/// # Errors
///
/// Returns an error when Windows refuses the mapping.
pub fn map_view(section: HANDLE, address: usize, offset: u64, size: usize) -> SysResult<()> {
    let process = unsafe { GetCurrentProcess() };
    let view = unsafe {
        MapViewOfFile3(
            section,
            Some(process),
            Some(address as *const c_void),
            offset,
            size,
            MEM_REPLACE_PLACEHOLDER,
            windows::Win32::System::Memory::PAGE_READWRITE.0,
            None,
        )
    };
    if view.Value.is_null() {
        return Err(SysError::new(
            "MapViewOfFile3",
            windows::core::Error::from_thread(),
        ));
    }
    Ok(())
}

/// Maps all of the read-only file mapping `mapping` anywhere within
/// `placement`. Returns the view's start address.
///
/// # Errors
///
/// Returns an error when Windows refuses the view.
pub fn map_read_only(mapping: HANDLE, placement: Placement) -> SysResult<usize> {
    let process = unsafe { GetCurrentProcess() };
    let mut requirements = requirements(placement);
    let mut parameters = [address_parameter(&mut requirements)];
    let view = unsafe {
        MapViewOfFile3(
            mapping,
            Some(process),
            None,
            0,
            0,
            VIRTUAL_ALLOCATION_TYPE(0),
            windows::Win32::System::Memory::PAGE_READONLY.0,
            Some(&mut parameters),
        )
    };
    if view.Value.is_null() {
        return Err(SysError::new(
            "MapViewOfFile3",
            windows::core::Error::from_thread(),
        ));
    }
    Ok(view.Value as usize)
}

/// Unmaps the view at `address`, leaving a placeholder in its place.
///
/// # Errors
///
/// Returns an error when no view starts at `address`.
///
/// # Safety
///
/// Nothing may use the view's memory afterwards.
pub unsafe fn unmap_view(address: usize) -> SysResult<()> {
    let view = windows::Win32::System::Memory::MEMORY_MAPPED_VIEW_ADDRESS {
        Value: address as *mut c_void,
    };
    let flags = windows::Win32::System::Memory::UNMAP_VIEW_OF_FILE_FLAGS(
        MEM_PRESERVE_PLACEHOLDER.0 | MEM_UNMAP_WITH_TRANSIENT_BOOST.0,
    );
    let process = unsafe { GetCurrentProcess() };
    unsafe { UnmapViewOfFile2(process, view, flags) }
        .map_err(|source| SysError::new("UnmapViewOfFile2", source))
}

/// Changes the protection of the pages holding `[address, address + size)`
/// to `protection` (`PAGE_*`). Returns the protection the first page had.
///
/// # Errors
///
/// Returns an error when Windows refuses the change.
///
/// # Safety
///
/// Code still using the range must expect the new protection.
pub unsafe fn protect(address: usize, size: usize, protection: u32) -> SysResult<u32> {
    let mut old = PAGE_PROTECTION_FLAGS(0);
    unsafe {
        VirtualProtect(
            address as *const c_void,
            size,
            PAGE_PROTECTION_FLAGS(protection),
            &raw mut old,
        )
    }
    .map_err(|source| SysError::new("VirtualProtect", source))?;
    Ok(old.0)
}

/// This process's committed memory by kind, from a walk over its address
/// space.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Committed {
    /// Private pages.
    pub private: u64,
    /// Pages of sections and mapped files.
    pub mapped: u64,
    /// Pages of executables and libraries.
    pub image: u64,
    /// Committed regions walked.
    pub regions: u64,
    /// The allocations holding the most private pages: where each starts
    /// and the bytes it holds, the most first.
    pub largest: Vec<(usize, u64)>,
}

/// This process's committed memory by kind, with the `largest` private
/// allocations named.
#[must_use]
pub fn committed(largest: usize) -> Committed {
    let mut found = Committed::default();
    let mut allocations: std::collections::HashMap<usize, u64> = std::collections::HashMap::new();
    let mut at = 0_usize;
    while let Ok(region) = query(at) {
        if region.state == MEM_COMMIT_STATE {
            found.regions += 1;
            let bytes = region.size as u64;
            match region.kind {
                MEM_PRIVATE_KIND => {
                    found.private += bytes;
                    *allocations.entry(region.allocation_base).or_default() += bytes;
                }
                MEM_MAPPED_KIND => found.mapped += bytes,
                MEM_IMAGE_KIND => found.image += bytes,
                _ => {}
            }
        }
        let next = region.base.saturating_add(region.size);
        if next <= at {
            break;
        }
        at = next;
    }
    let mut biggest: Vec<(usize, u64)> = allocations.into_iter().collect();
    biggest.sort_unstable_by_key(|&(base, bytes)| (std::cmp::Reverse(bytes), base));
    biggest.truncate(largest);
    found.largest = biggest;
    found
}

/// The largest run of free addresses in `[lowest, highest]` and how many
/// free runs there are, for reports of refused requests.
pub fn largest_free(lowest: usize, highest: usize) -> (usize, usize) {
    let mut at = lowest;
    let mut largest = 0;
    let mut runs = 0;
    while at < highest {
        let Ok(region) = query(at) else {
            break;
        };
        let end = region.base.saturating_add(region.size).min(highest);
        if end <= at {
            break;
        }
        if region.state == MEM_FREE_STATE {
            runs += 1;
            largest = largest.max(end - at);
        }
        at = end;
    }
    (largest, runs)
}

/// What holds the addresses in `[lowest, highest]` that are not free, the
/// most first: each file or module mapped there by its file name, the rest
/// as private reserved or private committed memory, with the bytes each
/// holds, for reports of refused requests.
pub fn holders(lowest: usize, highest: usize) -> Vec<(String, usize)> {
    let mut held: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
    let mut at = lowest;
    while at < highest {
        let Ok(region) = query(at) else {
            break;
        };
        let end = region.base.saturating_add(region.size).min(highest);
        if end <= at {
            break;
        }
        if region.state != MEM_FREE_STATE {
            let name = mapped_name(at).unwrap_or_else(|| {
                if region.state == MEM_COMMIT_STATE {
                    String::from("private committed")
                } else {
                    String::from("private reserved")
                }
            });
            *held.entry(name).or_default() += end - at;
        }
        at = end;
    }
    let mut held: Vec<(String, usize)> = held.into_iter().collect();
    held.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    held
}

/// The file name, without its folders, of what is mapped at `address` in
/// this process; none where no file backs it.
pub fn mapped_name(address: usize) -> Option<String> {
    let mut buffer = [0_u16; 520];
    let process = unsafe { GetCurrentProcess() };
    let length = unsafe { GetMappedFileNameW(process, address as *const c_void, &mut buffer) };
    let length = usize::try_from(length).ok().filter(|&length| length > 0)?;
    let path = String::from_utf16_lossy(buffer.get(..length)?);
    Some(path.rsplit('\\').next().unwrap_or(&path).to_owned())
}

/// Windows' address requirements for a placement. Windows refuses a lowest
/// address that is not a multiple of the alignment, so it is rounded up.
pub(crate) fn requirements(placement: Placement) -> MEM_ADDRESS_REQUIREMENTS {
    let lowest = if placement.alignment > 1 {
        placement
            .lowest
            .checked_next_multiple_of(placement.alignment)
            .unwrap_or(placement.lowest)
    } else {
        placement.lowest
    };
    MEM_ADDRESS_REQUIREMENTS {
        LowestStartingAddress: lowest as *mut c_void,
        HighestEndingAddress: placement.highest as *mut c_void,
        Alignment: placement.alignment,
    }
}

/// An extended parameter that points at `requirements`.
pub(crate) fn address_parameter(
    requirements: &mut MEM_ADDRESS_REQUIREMENTS,
) -> MEM_EXTENDED_PARAMETER {
    MEM_EXTENDED_PARAMETER {
        Anonymous1: MEM_EXTENDED_PARAMETER_0 {
            _bitfield: u64::try_from(MemExtendedParameterAddressRequirements.0).unwrap_or(1),
        },
        Anonymous2: MEM_EXTENDED_PARAMETER_1 {
            Pointer: std::ptr::from_mut(requirements).cast::<c_void>(),
        },
    }
}

/// `PAGE_*` protection flags as Windows' type.
pub fn protection(flags: u32) -> PAGE_PROTECTION_FLAGS {
    PAGE_PROTECTION_FLAGS(flags)
}

#[cfg(test)]
mod tests {
    use super::{
        Placement, WRITE_WATCH, allocate, coalesce_placeholders, ensure_boundary, free, holders,
        is_placeholder, largest_free, map_view, protect, query, readable, reserve_placeholder,
        split_placeholder, unmap_view, writable, written_pages,
    };
    use crate::section::Section;

    /// Commits and reserves.
    const MEM_COMMIT_RESERVE: u32 = 0x3000;

    /// Written pages of a write-watched reservation are told once each,
    /// and memory without write watch cannot be asked.
    #[test]
    fn tells_written_pages_once() {
        const PAGE: usize = 0x1000;
        let kind = MEM_COMMIT_RESERVE | WRITE_WATCH;
        let base = allocate(None, 16 * PAGE, kind, 0x04, Placement::ANYWHERE).unwrap();
        let mut out = [0_usize; 16];
        let _ = written_pages(base, 16 * PAGE, &mut out).unwrap();
        unsafe { ((base + 3 * PAGE + 5) as *mut u8).write_volatile(1) };
        unsafe { ((base + 9 * PAGE) as *mut u8).write_volatile(1) };
        let found = written_pages(base, 16 * PAGE, &mut out).unwrap();
        assert_eq!(&out[..found], &[base + 3 * PAGE, base + 9 * PAGE]);
        assert_eq!(written_pages(base, 16 * PAGE, &mut out), Some(0));
        let plain = allocate(None, PAGE, MEM_COMMIT_RESERVE, 0x04, Placement::ANYWHERE).unwrap();
        assert_eq!(written_pages(plain, PAGE, &mut out), None);
        unsafe { free(base, 0, 0x8000) }.unwrap();
        unsafe { free(plain, 0, 0x8000) }.unwrap();
    }

    /// Placeholders are told from ordinary reservations, and pages that
    /// take stores from those that do not.
    #[test]
    fn tells_placeholders_and_writable_pages() {
        const BLOCK: usize = 1 << 16;
        let held = reserve_placeholder(4 * BLOCK, Placement::ANYWHERE).unwrap();
        assert_eq!(is_placeholder(held + BLOCK), Some(true));
        assert!(!writable(held, 1));
        let plain = allocate(None, BLOCK, MEM_COMMIT_RESERVE, 0x02, Placement::ANYWHERE).unwrap();
        assert_eq!(is_placeholder(plain), Some(false));
        assert!(readable(plain, BLOCK) && !writable(plain, 1));
        unsafe { protect(plain, BLOCK, 0x04) }.unwrap();
        assert!(writable(plain, BLOCK));
        unsafe { free(plain, 0, 0x8000) }.unwrap();
        unsafe { free(held, 0, 0x8000) }.unwrap();
    }

    /// An aligned allocation below 4 GiB lands aligned even when the lowest
    /// address is not.
    #[test]
    fn aligns_from_an_unaligned_lowest_address() {
        let placement = Placement {
            lowest: 0x1_0000,
            highest: 0xFFFF_FFFF,
            alignment: 2 << 20,
            top_down: false,
        };
        let address = allocate(None, 0x2_0000, MEM_COMMIT_RESERVE, 0x04, placement).unwrap();
        assert!(address < 1 << 32 && address.is_multiple_of(2 << 20));
        unsafe { free(address, 0, 0x8000) }.unwrap();
    }

    /// An allocation honours its placement below 4 GiB, and queries see it.
    #[test]
    fn allocates_within_placement() {
        let placement = Placement {
            lowest: 0x1_0000,
            highest: 0xFFFF_FFFF,
            alignment: 0,
            top_down: false,
        };
        let address = allocate(None, 1 << 20, MEM_COMMIT_RESERVE, 0x04, placement).unwrap();
        assert!(address < 0x1_0000_0000);
        assert_eq!(query(address).unwrap().allocation_base, address);
        unsafe { free(address, 0, 0x8000) }.unwrap();
    }

    /// Boundaries split a placeholder, and coalescing joins it again.
    #[test]
    fn splits_and_joins_placeholders() {
        const PAGE: usize = 1 << 16;
        let base = reserve_placeholder(4 * PAGE, Placement::ANYWHERE).unwrap();
        assert!(unsafe { ensure_boundary(base + PAGE) }.unwrap());
        assert!(unsafe { ensure_boundary(base + 3 * PAGE) }.unwrap());
        assert!(unsafe { ensure_boundary(base + 3 * PAGE) }.unwrap());
        assert_eq!(query(base + PAGE).unwrap().allocation_base, base + PAGE);
        assert_eq!(query(base + PAGE).unwrap().size, 2 * PAGE);
        unsafe { coalesce_placeholders(base, 4 * PAGE) }.unwrap();
        assert_eq!(query(base + 3 * PAGE).unwrap().allocation_base, base);
        unsafe { free(base, 0, 0x8000) }.unwrap();
    }

    /// Cutting a page out of a placeholder works at its start, middle and
    /// end, and fails harmlessly on a placeholder of exactly that page.
    #[test]
    fn cuts_pages_out_of_placeholders() {
        const PAGE: usize = 1 << 16;
        let base = reserve_placeholder(5 * PAGE, Placement::ANYWHERE).unwrap();
        unsafe { split_placeholder(base, PAGE) }.unwrap();
        unsafe { split_placeholder(base + 4 * PAGE, PAGE) }.unwrap();
        unsafe { split_placeholder(base + 2 * PAGE, PAGE) }.unwrap();
        assert!(unsafe { split_placeholder(base + 2 * PAGE, PAGE) }.is_err());
        for page in [0, 2, 4] {
            let region = query(base + page * PAGE).unwrap();
            assert_eq!(
                (region.allocation_base, region.size),
                (base + page * PAGE, PAGE)
            );
        }
        unsafe { coalesce_placeholders(base, 5 * PAGE) }.unwrap();
        unsafe { free(base, 0, 0x8000) }.unwrap();
    }

    /// Top-down placements take the top of their range, placeholders too,
    /// and the free-run report sees the gap they leave.
    #[test]
    fn places_from_the_top() {
        const PAGE: usize = 1 << 16;
        let placement = Placement {
            lowest: 1 << 32,
            highest: (1 << 37) - 1,
            alignment: 0,
            top_down: true,
        };
        let plain = allocate(None, PAGE, MEM_COMMIT_RESERVE, 0x04, placement).unwrap();
        let held = reserve_placeholder(4 * PAGE, placement).unwrap();
        assert!(plain > 1 << 36 && held > 1 << 36);
        assert!(plain + PAGE <= 1 << 37 && held + 4 * PAGE <= 1 << 37);
        let (largest, runs) = largest_free(1 << 32, (1 << 37) - 1);
        assert!(largest > 0 && runs > 0);
        unsafe { free(plain, 0, 0x8000) }.unwrap();
        unsafe { free(held, 0, 0x8000) }.unwrap();
    }

    /// A whole section mapped above a lowest address lands there.
    #[test]
    fn maps_sections_above_an_address() {
        const PAGE: usize = 1 << 16;
        let section = Section::new(2 * PAGE).unwrap();
        let above = Placement {
            lowest: 1 << 37,
            ..Placement::ANYWHERE
        };
        let view = section.map_within(above).unwrap();
        assert!(view.as_ptr() as usize >= 1 << 37);
        assert!(view.write(PAGE, &7_u32.to_le_bytes()));
    }

    /// One section page mapped at two addresses shows the same bytes.
    #[test]
    fn maps_one_page_at_two_addresses() {
        const PAGE: usize = 1 << 16;
        let section = Section::new(PAGE).unwrap();
        let placement = Placement {
            lowest: 0x1_0000_0000,
            highest: (1 << 40) - 1,
            alignment: 0,
            top_down: false,
        };
        let base = reserve_placeholder(2 * PAGE, placement).unwrap();
        unsafe { split_placeholder(base, PAGE) }.unwrap();
        map_view(section.raw_handle(), base, 0, PAGE).unwrap();
        map_view(section.raw_handle(), base + PAGE, 0, PAGE).unwrap();
        unsafe { (base as *mut u32).write_volatile(0xA5A5_5A5A) };
        let seen = unsafe { ((base + PAGE) as *const u32).read_volatile() };
        assert_eq!(seen, 0xA5A5_5A5A);
        unsafe { unmap_view(base) }.unwrap();
        unsafe { unmap_view(base + PAGE) }.unwrap();
    }

    /// A reservation is told among the holders of its own range as private
    /// reserved bytes, all of them, and once freed the range has none.
    #[test]
    fn names_the_holders_of_a_range() {
        let size = 1 << 20;
        let address = reserve_placeholder(size, Placement::ANYWHERE).unwrap();
        assert_eq!(
            holders(address, address + size),
            vec![(String::from("private reserved"), size)]
        );
        unsafe { free(address, 0, 0x8000) }.unwrap();
        assert_eq!(holders(address, address + size), Vec::new());
    }
}
