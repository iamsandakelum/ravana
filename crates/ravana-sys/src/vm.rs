//! Virtual memory: allocations within an address range, placeholders, and
//! section views mapped into placeholders. Under the compatibility layer,
//! whose query of a region tells no placeholder, Ravana keeps a record of
//! the placeholders it makes and answers from it.

mod places;

use std::ffi::c_void;
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::Duration;

use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Diagnostics::Debug::ReadProcessMemory;
use windows::Win32::System::Memory::{
    DiscardVirtualMemory, GetWriteWatch, MEM_ADDRESS_REQUIREMENTS, MEM_EXTENDED_PARAMETER,
    MEM_EXTENDED_PARAMETER_0, MEM_EXTENDED_PARAMETER_1, MEM_PRESERVE_PLACEHOLDER, MEM_RELEASE,
    MEM_REPLACE_PLACEHOLDER, MEM_RESERVE, MEM_RESERVE_PLACEHOLDER, MEM_RESET,
    MEM_UNMAP_WITH_TRANSIENT_BOOST, MEMORY_BASIC_INFORMATION, MapViewOfFile3,
    MemExtendedParameterAddressRequirements, PAGE_NOACCESS, PAGE_PROTECTION_FLAGS, PAGE_READWRITE,
    UnmapViewOfFile2, VIRTUAL_ALLOCATION_TYPE, VIRTUAL_FREE_TYPE, VirtualAlloc, VirtualAlloc2,
    VirtualFree, VirtualProtect, VirtualQuery, VirtualUnlock,
};
use windows::Win32::System::ProcessStatus::{
    GetMappedFileNameW, K32QueryWorkingSetEx, PSAPI_WORKING_SET_EX_BLOCK,
    PSAPI_WORKING_SET_EX_INFORMATION,
};
use windows::Win32::System::SystemInformation::{GetSystemInfo, SYSTEM_INFO};
use windows::Win32::System::Threading::GetCurrentProcess;

use crate::{SysError, SysResult};

/// `VirtualFree`'s flag that joins neighbouring placeholders.
const MEM_COALESCE_PLACEHOLDERS: u32 = 0x1;

/// `VirtualQuery`'s state of free addresses.
const MEM_FREE_STATE: u32 = 0x1_0000;

/// `VirtualQuery`'s state of committed memory.
const MEM_COMMIT_STATE: u32 = 0x1000;

/// The line reservations start on.
const GRANULE: usize = 64 << 10;

/// The game's requests for new address space take it to read while they
/// are placed, and Ravana takes it to write while it holds the free gaps
/// of the game's address window, so a request made meanwhile waits rather
/// than finding no room.
pub static WINDOW_GATE: std::sync::RwLock<()> = std::sync::RwLock::new(());

/// `VirtualQuery`'s kind of private memory.
const MEM_PRIVATE_KIND: u32 = 0x2_0000;

/// `VirtualQuery`'s kind of memory of sections and mapped files.
const MEM_MAPPED_KIND: u32 = 0x4_0000;

/// `VirtualQuery`'s kind of memory of executables and libraries.
const MEM_IMAGE_KIND: u32 = 0x100_0000;

/// `VirtualAlloc2`'s flag that takes the highest suitable address.
const MEM_TOP_DOWN: u32 = 0x10_0000;

/// The most pages one ask of Windows whether they lie in the working set
/// looks at.
const RESIDENT_BATCH: usize = 4096;

/// `QueryWorkingSetEx`'s bit of a page that lies in the working set.
const WORKING_SET_VALID: usize = 1;

/// The bytes one step of taking pages out of the working set takes.
const LEAVE_STEP: usize = 64 << 20;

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

/// Puts the guard back on the 4 KiB page holding `address` after a touch
/// took it off: the page keeps the protection it has now, with
/// `PAGE_GUARD` added. False when the page is not committed, is guarded
/// already or cannot be changed.
pub(crate) fn guard_again(address: usize) -> bool {
    const PAGE: usize = 0x1000;
    const COMMITTED: u32 = 0x1000;
    const GUARD: u32 = 0x100;
    let page = address & !(PAGE - 1);
    let Ok(region) = query(page) else {
        return false;
    };
    if region.state != COMMITTED || region.protect == 0 || region.protect & GUARD != 0 {
        return false;
    }
    unsafe { protect(page, PAGE, region.protect | GUARD) }.is_ok()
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

/// `RAVANA_LAYER_PLACEHOLDERS`: `0` asks the compatibility layer whether
/// memory is a placeholder, which it cannot tell, and unmaps views with
/// the transient boost it ignores, as on Windows.
const LAYER_PLACEHOLDERS: &str = "RAVANA_LAYER_PLACEHOLDERS";

/// Ravana's record of the placeholder memory it makes, kept under the
/// compatibility layer.
static PLACES: Mutex<places::Places> = Mutex::new(places::Places::new());

/// Whether placeholders are known from Ravana's own record: under the
/// compatibility layer, unless `RAVANA_LAYER_PLACEHOLDERS` is `0`.
fn recorded() -> bool {
    static SWITCH: OnceLock<bool> = OnceLock::new();
    crate::layer::layered()
        && *SWITCH.get_or_init(|| std::env::var(LAYER_PLACEHOLDERS).ok().as_deref() != Some("0"))
}

/// Changes Ravana's record of placeholder memory with `change`, where it
/// is kept.
fn record(change: impl FnOnce(&mut places::Places)) {
    if recorded() {
        change(&mut PLACES.lock().unwrap_or_else(PoisonError::into_inner));
    }
}

/// Notes that `[start, end)` was released through a call that is not
/// Ravana's own, so no placeholder is left there.
pub fn note_released(start: usize, end: usize) {
    record(|places| places.released(start, end));
}

/// Whether `address` lies in a placeholder reservation, where only a view
/// mapped in its place can put pages: under the compatibility layer, which
/// cannot tell, from Ravana's record of the placeholders it made; `None`
/// when Windows does not say.
pub fn is_placeholder(address: usize) -> Option<bool> {
    const REGION_INFORMATION_EX: u32 = 7;
    const PLACEHOLDER: u32 = 0x100;
    const CURRENT_PROCESS: isize = -1;
    if recorded() {
        let places = PLACES.lock().unwrap_or_else(PoisonError::into_inner);
        return Some(places.holds(address));
    }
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
    let start = address as usize;
    let end = start.saturating_add(size);
    if kind.0 & MEM_RESERVE_PLACEHOLDER.0 != 0 {
        record(|places| places.add(start, end));
    } else if kind.0 & MEM_REPLACE_PLACEHOLDER.0 != 0 {
        record(|places| places.released(start, end));
    }
    Ok(start)
}

/// The highest address a program's memory may take, as Windows tells
/// it; found once.
pub(crate) fn highest_user_address() -> usize {
    static HIGHEST: OnceLock<usize> = OnceLock::new();
    *HIGHEST.get_or_init(|| {
        let mut info = SYSTEM_INFO::default();
        unsafe { GetSystemInfo(&raw mut info) };
        info.lpMaximumApplicationAddress.addr()
    })
}

/// Free address space Ravana holds, so what anyone asks for meanwhile
/// lands elsewhere; given back when dropped.
#[derive(Debug)]
pub struct Held {
    /// The reservations made, start and size.
    reservations: Vec<(usize, usize)>,
}

impl Held {
    /// How many gaps it holds and their bytes.
    pub fn held(&self) -> (usize, usize) {
        let bytes = self.reservations.iter().map(|&(_, size)| size).sum();
        (self.reservations.len(), bytes)
    }
}

impl Drop for Held {
    /// Gives every reservation back.
    fn drop(&mut self) {
        for &(start, _) in &self.reservations {
            let _ = unsafe { VirtualFree(start as *mut c_void, 0, MEM_RELEASE) };
        }
    }
}

/// Reserves every free gap of `[lowest, highest)`, each from the next
/// 64 KiB line on, until the holder is dropped: what anyone reserves
/// meanwhile without naming an address lands outside the range. A gap
/// Windows refuses is left as it is.
pub fn hold_free(lowest: usize, highest: usize) -> Held {
    let mut reservations = Vec::new();
    let mut at = lowest;
    while at < highest {
        let Ok(region) = query(at) else {
            break;
        };
        let end = region.base.saturating_add(region.size).min(highest);
        if region.state == MEM_FREE_STATE {
            let start = at.next_multiple_of(GRANULE);
            if start < end
                && let Ok(made) = allocate(
                    Some(start),
                    end - start,
                    MEM_RESERVE.0,
                    PAGE_NOACCESS.0,
                    Placement::ANYWHERE,
                )
            {
                reservations.push((made, end - start));
            }
        }
        if end <= at {
            break;
        }
        at = end;
    }
    Held { reservations }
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

/// Gives up the contents of the pages of `[address, address + size)`,
/// which stay committed: the system may drop them and give zeros back on
/// the next touch. Whether it took them.
///
/// # Safety
///
/// The range is committed memory of the process, page aligned, whose
/// contents nothing reads again before writing them.
pub unsafe fn discard(address: usize, size: usize) -> bool {
    if size == 0 {
        return true;
    }
    let start = std::ptr::with_exposed_provenance_mut::<u8>(address);
    let range = unsafe { std::slice::from_raw_parts_mut(start, size) };
    let refused = unsafe { DiscardVirtualMemory(range) };
    refused == 0
}

/// Marks the pages of `[address, address + size)` as holding nothing the
/// process needs: the system drops them rather than writing them out.
/// Whether it took them.
///
/// # Safety
///
/// As [`discard`].
pub unsafe fn reset(address: usize, size: usize) -> bool {
    let start = std::ptr::with_exposed_provenance::<c_void>(address);
    !unsafe { VirtualAlloc(Some(start), size, MEM_RESET, PAGE_READWRITE) }.is_null()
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
    let released = (kind == MEM_RELEASE.0)
        .then(|| recorded_extent(address))
        .flatten();
    unsafe { VirtualFree(address as *mut c_void, size, VIRTUAL_FREE_TYPE(kind)) }
        .map_err(|source| SysError::new("VirtualFree", source))?;
    if let Some((start, end)) = released {
        record(|places| places.released(start, end));
    }
    Ok(())
}

/// The region at `address`, start and end, where Ravana's record holds it
/// as a placeholder: a release there frees that placeholder.
fn recorded_extent(address: usize) -> Option<(usize, usize)> {
    if !recorded()
        || !PLACES
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .holds(address)
    {
        return None;
    }
    let region = query(address).ok()?;
    Some((region.base, region.base.saturating_add(region.size)))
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
            PAGE_READWRITE.0,
            None,
        )
    };
    if view.Value.is_null() {
        return Err(SysError::new(
            "MapViewOfFile3",
            windows::core::Error::from_thread(),
        ));
    }
    record(|places| places.mapped(address, size));
    Ok(())
}

/// Maps `size` bytes of `section` from byte `offset` read-write anywhere
/// within `placement`. Returns the view's start address.
///
/// # Errors
///
/// Returns an error when Windows refuses the view.
pub(crate) fn map_read_write(
    section: HANDLE,
    offset: u64,
    size: usize,
    placement: Placement,
) -> SysResult<usize> {
    let process = unsafe { GetCurrentProcess() };
    let mut requirements = requirements(placement);
    let mut parameters = [address_parameter(&mut requirements)];
    let view = unsafe {
        MapViewOfFile3(
            section,
            Some(process),
            None,
            offset,
            size,
            VIRTUAL_ALLOCATION_TYPE(0),
            PAGE_READWRITE.0,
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

/// Unmaps the view at `address`, leaving a placeholder in its place;
/// with a transient boost of the thread on Windows, which the
/// compatibility layer ignores and says so at each unmap.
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
    let boost = if recorded() {
        0
    } else {
        MEM_UNMAP_WITH_TRANSIENT_BOOST.0
    };
    let flags = windows::Win32::System::Memory::UNMAP_VIEW_OF_FILE_FLAGS(
        MEM_PRESERVE_PLACEHOLDER.0 | boost,
    );
    let process = unsafe { GetCurrentProcess() };
    unsafe { UnmapViewOfFile2(process, view, flags) }
        .map_err(|source| SysError::new("UnmapViewOfFile2", source))?;
    record(|places| places.unmapped(address));
    Ok(())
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

impl Region {
    /// Whether its pages are committed.
    pub const fn committed(&self) -> bool {
        self.state == MEM_COMMIT_STATE
    }

    /// Whether its pages are private memory, not a section's or an image's.
    pub const fn private(&self) -> bool {
        self.kind == MEM_PRIVATE_KIND
    }

    /// Whether its pages are a section's or a mapped file's.
    pub const fn mapped(&self) -> bool {
        self.kind == MEM_MAPPED_KIND
    }
}

/// Calls `each` with every region of this process's address space as
/// `VirtualQuery` reports it, from the lowest address up.
pub fn walk(mut each: impl FnMut(&Region)) {
    let mut at = 0_usize;
    while let Ok(region) = query(at) {
        each(&region);
        let next = region.base.saturating_add(region.size);
        if next <= at {
            break;
        }
        at = next;
    }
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

/// Whether each page holding one of `addresses` lies in this process's
/// working set, asked of Windows 4,096 pages at a time, so no ask holds
/// the working set up for long; the pages of a batch Windows refuses
/// count as out of it. Each page is looked at alone, never the
/// whole working set. None where it cannot be asked: under the
/// compatibility layer where the layer leaves the query unimplemented.
pub fn resident(addresses: &[usize]) -> Option<Vec<bool>> {
    if !crate::layer::callable("K32QueryWorkingSetEx") {
        return None;
    }
    let process = unsafe { GetCurrentProcess() };
    let mut entries =
        vec![PSAPI_WORKING_SET_EX_INFORMATION::default(); RESIDENT_BATCH.min(addresses.len())];
    let mut found = Vec::with_capacity(addresses.len());
    for batch in addresses.chunks(RESIDENT_BATCH) {
        let entries = &mut entries[..batch.len()];
        for (entry, &address) in entries.iter_mut().zip(batch) {
            entry.VirtualAddress = std::ptr::with_exposed_provenance_mut(address);
            entry.VirtualAttributes = PSAPI_WORKING_SET_EX_BLOCK::default();
        }
        let bytes = u32::try_from(size_of_val(entries)).unwrap_or(u32::MAX);
        let asked = unsafe { K32QueryWorkingSetEx(process, entries.as_mut_ptr().cast(), bytes) };
        found.extend(entries.iter().map(|entry| {
            asked.as_bool() && unsafe { entry.VirtualAttributes.Flags } & WORKING_SET_VALID != 0
        }));
    }
    Some(found)
}

/// Takes the pages of `[address, address + size)` out of this process's
/// working set, 64 MiB at a time with `pause` between steps,
/// so no step holds the working set long: pages not locked leave it as
/// `VirtualUnlock` is asked to unlock them, the clean pages of a file going
/// to the standby list, from which a touch takes them back with no read.
/// Whether it was done: not under the compatibility layer, whose Linux
/// keeps a process's pages by rules of its own and whose `VirtualUnlock`
/// takes none out.
pub fn leave_working_set(address: usize, size: usize, pause: Duration) -> bool {
    if crate::layer::layered() || !crate::layer::callable("VirtualUnlock") {
        return false;
    }
    let end = address.saturating_add(size);
    for step in (address..end).step_by(LEAVE_STEP) {
        let bytes = LEAVE_STEP.min(end - step);
        let _ = unsafe { VirtualUnlock(std::ptr::with_exposed_provenance(step), bytes) };
        if !pause.is_zero() && step + bytes < end {
            std::thread::sleep(pause);
        }
    }
    true
}

/// The file name, without its folders, of what is mapped at `address` in
/// this process; none where no file backs it, as for a section of the
/// pagefile, or where the name cannot be asked, under the compatibility
/// layer where the layer leaves the query unimplemented.
pub fn mapped_file_name(address: usize) -> Option<String> {
    mapped_name(address)
}

/// The path, as Windows names it from the volume's device, of the file
/// mapped at `address` in this process; none where no file backs it or
/// the name cannot be asked, under the compatibility layer where the layer
/// leaves the query unimplemented.
pub fn mapped_file_path(address: usize) -> Option<String> {
    if !mapped_names_known() {
        return None;
    }
    let mut buffer = [0_u16; 520];
    let process = unsafe { GetCurrentProcess() };
    let length = unsafe { GetMappedFileNameW(process, address as *const c_void, &mut buffer) };
    let length = usize::try_from(length).ok().filter(|&length| length > 0)?;
    Some(String::from_utf16_lossy(buffer.get(..length)?))
}

/// Whether the names of mapped files can be asked: not under the
/// compatibility layer where the layer leaves the query unimplemented.
pub(crate) fn mapped_names_known() -> bool {
    crate::layer::callable("GetMappedFileNameW")
}

/// The file name, without its folders, of what is mapped at `address` in
/// this process; none where no file backs it or the name cannot be asked.
fn mapped_name(address: usize) -> Option<String> {
    let path = mapped_file_path(address)?;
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
        MEM_FREE_STATE, Placement, WRITE_WATCH, allocate, coalesce_placeholders, free, hold_free,
        holders, is_placeholder, map_view, protect, query, readable, reserve_placeholder, resident,
        split_placeholder, unmap_view, writable, written_pages,
    };
    use crate::section::Section;

    /// Commits and reserves.
    const MEM_COMMIT_RESERVE: u32 = 0x3000;

    /// `MEM_RESERVE`.
    const RESERVE: u32 = 0x2000;

    /// `MEM_RELEASE`.
    const RELEASE: u32 = 0x8000;

    /// `PAGE_NOACCESS`.
    const NO_ACCESS: u32 = 0x1;

    /// Free gaps of a range are held until the holder goes: with two
    /// reservations of our own inside 16 MiB, the three gaps around them
    /// are reserved, so nothing asked for within the range fits, and once
    /// the holder is dropped the range is free again around ours.
    #[test]
    fn free_gaps_are_held_until_dropped() {
        let span = 16 << 20;
        let range = Placement {
            lowest: 1 << 33,
            highest: (1 << 36) - 1,
            alignment: 0,
            top_down: false,
        };
        let at = allocate(None, span, RESERVE, NO_ACCESS, range).unwrap();
        unsafe { free(at, 0, RELEASE) }.unwrap();
        let ours = [(at + (4 << 20), 4 << 20), (at + (12 << 20), 1 << 20)];
        for (start, size) in ours {
            allocate(Some(start), size, RESERVE, NO_ACCESS, Placement::ANYWHERE).unwrap();
        }
        let held = hold_free(at, at + span);
        let inside = Placement {
            lowest: at,
            highest: at + span - 1,
            alignment: 0,
            top_down: false,
        };
        let refused = allocate(None, 64 << 10, RESERVE, NO_ACCESS, inside).is_err();
        let states = [at, at + (9 << 20), at + (14 << 20)]
            .map(|address| query(address).map_or(0, |region| region.state));
        let gaps = held.held();
        drop(held);
        let freed = query(at).map_or(0, |region| region.state);
        for (start, _) in ours {
            unsafe { free(start, 0, RELEASE) }.unwrap();
        }
        assert!(refused, "a reservation fitted in a held range");
        assert_eq!(states, [RESERVE; 3]);
        assert_eq!(gaps, (3, span - (5 << 20)));
        assert_eq!(freed, MEM_FREE_STATE);
    }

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

    /// Pages written lie in the working set and pages committed but never
    /// touched do not, more pages than one ask of Windows takes included.
    #[test]
    fn tells_resident_pages() {
        let pages = 5000;
        let size = pages * 4096;
        let touched = allocate(None, size, MEM_COMMIT_RESERVE, 0x04, Placement::ANYWHERE).unwrap();
        assert!(crate::safe::write(touched, &vec![1; size]));
        let untouched =
            allocate(None, size, MEM_COMMIT_RESERVE, 0x04, Placement::ANYWHERE).unwrap();
        let each = |base: usize| {
            (0..pages)
                .map(|page| base + page * 4096)
                .collect::<Vec<_>>()
        };
        let found = resident(&each(touched)).unwrap();
        assert_eq!(found.len(), pages);
        assert!(found.iter().filter(|&&held| held).count() > pages * 9 / 10);
        assert!(!resident(&each(untouched)).unwrap().contains(&true));
        assert_eq!(resident(&[]), Some(Vec::new()));
        unsafe { free(touched, 0, RELEASE) }.unwrap();
        unsafe { free(untouched, 0, RELEASE) }.unwrap();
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

    /// Top-down placements take the top of their range, placeholders too.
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
        unsafe { free(plain, 0, 0x8000) }.unwrap();
        unsafe { free(held, 0, 0x8000) }.unwrap();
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

    /// Under the compatibility layer placeholders are known from Ravana's
    /// record: a reservation is one to its last byte, a view mapped into a
    /// piece of it cuts that piece out until it is unmapped, a release
    /// takes its piece out, and plain memory is none; an unmap leaves the
    /// layer's ignored boost out and works.
    #[test]
    fn records_placeholders_under_the_layer() {
        const PAGE: usize = 1 << 16;
        crate::layer::pretend(Some(true));
        let section = Section::new(PAGE).unwrap();
        let base = reserve_placeholder(2 * PAGE, Placement::ANYWHERE).unwrap();
        assert_eq!(is_placeholder(base + 2 * PAGE - 1), Some(true));
        unsafe { split_placeholder(base, PAGE) }.unwrap();
        map_view(section.raw_handle(), base, 0, PAGE).unwrap();
        assert_eq!(
            (is_placeholder(base), is_placeholder(base + PAGE)),
            (Some(false), Some(true))
        );
        unsafe { unmap_view(base) }.unwrap();
        assert_eq!(is_placeholder(base), Some(true));
        unsafe { free(base, 0, RELEASE) }.unwrap();
        assert_eq!(
            (is_placeholder(base), is_placeholder(base + PAGE)),
            (Some(false), Some(true))
        );
        unsafe { free(base + PAGE, 0, RELEASE) }.unwrap();
        assert_eq!(is_placeholder(base + PAGE), Some(false));
        let plain = allocate(None, PAGE, MEM_COMMIT_RESERVE, 0x04, Placement::ANYWHERE).unwrap();
        assert_eq!(is_placeholder(plain), Some(false));
        unsafe { free(plain, 0, RELEASE) }.unwrap();
        crate::layer::pretend(None);
    }

    /// A reservation is told among the holders of its own range as private
    /// reserved bytes, all of them, and once freed the range no longer
    /// holds it whole, whatever other tests' threads place there meanwhile.
    #[test]
    fn names_the_holders_of_a_range() {
        let size = 1 << 20;
        let address = reserve_placeholder(size, Placement::ANYWHERE).unwrap();
        let whole = vec![(String::from("private reserved"), size)];
        assert_eq!(holders(address, address + size), whole);
        unsafe { free(address, 0, 0x8000) }.unwrap();
        assert_ne!(holders(address, address + size), whole);
    }
}
