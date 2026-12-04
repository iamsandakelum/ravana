//! The game's virtual memory: console page sizes, protections and address
//! limits translated to the host's, and the bytes the game has committed.

use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, Ordering};

use ravana_sys::vm::{self, Placement};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Memory::{MEMORY_BASIC_INFORMATION, VirtualQueryEx};

use super::classes::Class;
use super::{budget, classes, graphics, physical};
use crate::{FALSE, TRUE};

/// `MEM_COMMIT`, also the committed state `VirtualQuery` reports.
pub(crate) const MEM_COMMIT: u32 = 0x1000;

/// `MEM_RESERVE`.
const MEM_RESERVE: u32 = 0x2000;

/// `MEM_REPLACE_PLACEHOLDER`.
const MEM_REPLACE_PLACEHOLDER: u32 = 0x4000;

/// `MEM_RESERVE_PLACEHOLDER`.
const MEM_RESERVE_PLACEHOLDER: u32 = 0x4_0000;

/// The other host allocation types the game may pass through: `MEM_RESET`,
/// `MEM_TOP_DOWN`, `MEM_WRITE_WATCH` and `MEM_RESET_UNDO`.
const HOST_EXTRAS: u32 = 0x8_0000 | 0x10_0000 | 0x20_0000 | 0x100_0000;

/// Every host allocation type the game may pass through.
const HOST_KINDS: u32 =
    MEM_COMMIT | MEM_RESERVE | MEM_REPLACE_PLACEHOLDER | MEM_RESERVE_PLACEHOLDER | HOST_EXTRAS;

/// The console's 2 MiB page flag; the host reads it as large pages, which
/// need a privilege.
const PAGES_2M: u32 = 0x2000_0000;

/// Together with [`PAGES_2M`]: 64 KiB pages; the host reads it as AWE.
const PAGES_64K_BIT: u32 = 0x40_0000;

/// The console's 4 MiB page flag.
const PAGES_4M: u32 = 0x8000_0000;

/// Every page size bit.
const PAGE_SIZES: u32 = PAGES_2M | PAGES_64K_BIT | PAGES_4M;

/// The host's protections and `PAGE_GUARD`. The console adds caching and
/// GPU access bits above them, which mean nothing to the host.
const HOST_PROTECTION: u32 = 0x1ff;

/// `PAGE_NOACCESS`.
const PAGE_NOACCESS: u32 = 0x01;

/// XMem flag: the memory must lie below 4 GiB.
const ADDRESS_32BIT: u64 = 0x4;

/// Shift of the XMem field that limits the address width.
const WIDTH_SHIFT: u64 = 12;

/// Mask of the XMem field that limits the address width.
const WIDTH_MASK: u64 = 0x7;

/// XMem flags of memory both processors reach, which here is all of it.
pub(crate) const GRAPHICS: u64 = 0x3;

/// XMem flag `XMEM_2MB_ALIGN`: a 2 MiB-aligned address whatever the page
/// size.
pub(crate) const ALIGN_2M: u64 = 0x40;

/// The highest address bit of game memory: the graphics layer's page
/// directory reaches 2^37 bytes (128 GiB) at 64 KiB a page, and the
/// console's 40-bit limit for ray-tracing structures holds below it.
const REACH_BITS: u64 = 37;

/// Where memory above 4 GiB starts. The low 4 GiB stay free for the
/// 32-bit requests the large pools would otherwise crowd out.
const ABOVE_4G: usize = 1 << 32;

/// Where Ravana's own views of game memory go: above every address the
/// game is given, so they never take room it asks for later.
pub(crate) const HOST_VIEWS: Placement = Placement {
    lowest: 1 << REACH_BITS,
    highest: 0,
    alignment: 0,
    top_down: false,
};

/// The highest address of the low 4 GiB.
const BELOW_4G: usize = 0xFFFF_FFFF;

/// How many holders of a range below 4 GiB a refused request names.
const HOLDERS_SHOWN: usize = 8;

/// The lowest address Windows hands out.
const LOWEST_ADDRESS: usize = 0x1_0000;

/// The alignment of 2 MiB pages.
pub(crate) const TWO_MIB: usize = 2 << 20;

/// The bytes of a host page, the unit of commitment.
const HOST_PAGE: usize = 0x1000;

/// Unknown allocation type bits already reported.
static REPORTED: AtomicU32 = AtomicU32::new(0);

/// What the host makes of a console allocation request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Plan {
    /// Nothing to do on the host: hand this address back.
    Keep(usize),
    /// An allocation on the host.
    Host {
        /// Host allocation type.
        kind: u32,
        /// Host protection.
        protect: u32,
        /// Where the host may place it, when the game names no address.
        placement: Placement,
    },
}

/// What `XMemVirtualQuery` fills in: the host's description of the region,
/// whose layout the console shares, then the XMem flags and tag.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub(crate) struct BasicInformation {
    /// The host's description of the region.
    host: MEMORY_BASIC_INFORMATION,
    /// The XMem flags of the region.
    flags: u64,
    /// The allocation tag's code.
    tag_code: u32,
    /// The allocation tag.
    tag: [u8; 4],
}

/// `XMemVirtualAlloc`: [`allocate`] with the game's arguments.
pub(crate) extern "system" fn virtual_alloc(
    base: *mut c_void,
    size: usize,
    kind: u32,
    flags: u64,
    protect: u32,
) -> *mut c_void {
    let address = allocate(base.addr(), size, kind, flags, protect);
    tracing::debug!(
        target: "xmem",
        base = format_args!("{:#x}", base.addr()),
        size = format_args!("{size:#x}"),
        kind = format_args!("{kind:#x}"),
        flags = format_args!("{flags:#x}"),
        protect = format_args!("{protect:#x}"),
        at = format_args!("{address:#x}"),
        "XMemVirtualAlloc"
    );
    address as *mut c_void
}

/// `XMemVirtualQuery`. Committed memory reports as graphics memory, since
/// both processors reach all of it here, and nothing carries a tag.
///
/// # Safety
///
/// `out` is null or points to room for a [`BasicInformation`].
pub(crate) unsafe extern "system" fn virtual_query(
    process: HANDLE,
    address: *const c_void,
    out: *mut BasicInformation,
) -> i32 {
    if out.is_null() {
        return FALSE;
    }
    let mut host = MEMORY_BASIC_INFORMATION::default();
    let written = unsafe {
        VirtualQueryEx(
            process,
            Some(address),
            &raw mut host,
            size_of::<MEMORY_BASIC_INFORMATION>(),
        )
    };
    if written == 0 {
        return FALSE;
    }
    let flags = if host.State.0 == MEM_COMMIT {
        GRAPHICS
    } else {
        0
    };
    let information = BasicInformation {
        host,
        flags,
        tag_code: 0,
        tag: [0; 4],
    };
    unsafe { out.write_unaligned(information) };
    TRUE
}

/// Reserves or commits memory for the game as the console would: page size
/// bits become placement and alignment, 64 KiB page reservations become
/// placeholders for physical pages, commits the GPU reaches become views of
/// sections it can open, and console protection bits go. Returns the
/// address, or 0 when the host refuses.
pub(crate) fn allocate(base: usize, size: usize, kind: u32, flags: u64, protect: u32) -> usize {
    report_unknown(kind);
    let asked = protect;
    let (host_kind, protect, placement) = match plan(base, kind, flags, protect) {
        Plan::Keep(address) => {
            classes::note(address, size, asked);
            return address;
        }
        Plan::Host {
            kind,
            protect,
            placement,
        } => (kind, protect, placement),
    };
    if host_kind & MEM_REPLACE_PLACEHOLDER != 0 {
        physical::prepare_replace(base, size);
    }
    let class = Class::of(asked);
    if host_kind & MEM_COMMIT != 0
        && class.is_some()
        && let Some(address) = graphics::commit(base, size, host_kind, protect, placement, class)
    {
        classes::note(address, size, asked);
        return address;
    }
    let fresh = if base != 0 && host_kind & MEM_COMMIT != 0 {
        committed_in(base, base.saturating_add(size))
    } else {
        0
    };
    let requested = (base != 0).then_some(base);
    match vm::allocate(requested, size, host_kind, protect, placement) {
        Ok(address) => {
            classes::note(address, size, asked);
            if host_kind & MEM_RESERVE_PLACEHOLDER != 0 {
                physical::note_placeholder(address, size);
            }
            if host_kind & MEM_COMMIT != 0 {
                budget::committed(round_up(size, HOST_PAGE).saturating_sub(fresh));
            }
            address
        }
        Err(error) => {
            let (largest, runs) = vm::largest_free(placement.lowest, placement.highest);
            let held = if placement.highest <= BELOW_4G {
                low_holders(placement.lowest, placement.highest)
            } else {
                String::new()
            };
            tracing::warn!(
                target: "xmem",
                base = format_args!("{base:#x}"),
                size = format_args!("{size:#x}"),
                kind = format_args!("{kind:#x}"),
                flags = format_args!("{flags:#x}"),
                %error,
                largest_free_mib = largest >> 20,
                free_runs = runs,
                held_by = %held,
                "the host refused a memory request"
            );
            0
        }
    }
}

/// The largest holders of `[lowest, highest]`, a range below 4 GiB a
/// 32-bit request was refused in, as `name MiB` pairs, most first.
fn low_holders(lowest: usize, highest: usize) -> String {
    vm::holders(lowest, highest)
        .iter()
        .take(HOLDERS_SHOWN)
        .map(|(name, bytes)| format!("{name} {} MiB", bytes >> 20))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The bytes committed in `[start, end)`.
pub(crate) fn committed_in(start: usize, end: usize) -> usize {
    let mut total = 0;
    let mut at = start;
    while at < end {
        let Ok(region) = vm::query(at) else {
            break;
        };
        let region_end = region.base.saturating_add(region.size).min(end);
        if region.state == MEM_COMMIT {
            total += region_end - at;
        }
        if region_end <= at {
            break;
        }
        at = region_end;
    }
    total
}

/// The bytes committed in the allocation that starts at `base`.
pub(crate) fn committed_in_allocation(base: usize) -> usize {
    let mut total = 0;
    let mut at = base;
    while let Ok(region) = vm::query(at) {
        if region.allocation_base != base || region.size == 0 {
            break;
        }
        if region.state == MEM_COMMIT {
            total += region.size;
        }
        at = region.base.saturating_add(region.size);
    }
    total
}

/// Plans a console request for the host.
fn plan(base: usize, kind: u32, flags: u64, protect: u32) -> Plan {
    let sizes = kind & (PAGES_2M | PAGES_64K_BIT);
    let physical = sizes == PAGES_2M | PAGES_64K_BIT && kind & MEM_COMMIT == 0;
    if physical && kind & MEM_REPLACE_PLACEHOLDER != 0 {
        return Plan::Keep(base);
    }
    let mut host_kind = kind & HOST_KINDS;
    if physical {
        host_kind |= MEM_RESERVE | MEM_RESERVE_PLACEHOLDER;
    }
    if base == 0 {
        host_kind |= MEM_RESERVE;
    }
    let protect = match protect & HOST_PROTECTION {
        _ if host_kind & MEM_RESERVE_PLACEHOLDER != 0 => PAGE_NOACCESS,
        0 => PAGE_NOACCESS,
        host => host,
    };
    let alignment = if sizes == PAGES_2M || flags & ALIGN_2M != 0 {
        TWO_MIB
    } else {
        0
    };
    let placement = if base == 0 {
        placement(flags, alignment)
    } else {
        Placement::ANYWHERE
    };
    Plan::Host {
        kind: host_kind,
        protect,
        placement,
    }
}

/// Where memory with XMem `flags` may lie: the low 4 GiB for 32-bit memory,
/// else from 4 GiB up to the width the field at bit 12 allows (47 bits
/// less the field), 40 bits when it is 0, and never above the graphics
/// layer's reach. The console keeps the game's memory below 2^40, and its
/// ray-tracing builder refuses memory above. The game's memory is placed
/// from the top of its range down while the host's grows from the bottom
/// up, so drivers filling the range cannot leave the game's large pools
/// without room.
pub(crate) fn placement(flags: u64, alignment: usize) -> Placement {
    if flags & ADDRESS_32BIT != 0 {
        return Placement {
            lowest: LOWEST_ADDRESS,
            highest: BELOW_4G,
            alignment,
            top_down: true,
        };
    }
    let bits = match (flags >> WIDTH_SHIFT) & WIDTH_MASK {
        0 => 40,
        field => 47 - field,
    };
    Placement {
        lowest: ABOVE_4G,
        highest: (1_usize << bits.min(REACH_BITS)) - 1,
        alignment,
        top_down: true,
    }
}

/// Logs allocation type bits Ravana does not know, once per bit.
fn report_unknown(kind: u32) {
    let unknown = kind & !(HOST_KINDS | PAGE_SIZES);
    if unknown == 0 {
        return;
    }
    let before = REPORTED.fetch_or(unknown, Ordering::Relaxed);
    if before & unknown != unknown {
        tracing::warn!(
            target: "xmem",
            bits = format_args!("{unknown:#x}"),
            "unknown allocation type bits dropped"
        );
    }
}

/// `value` rounded up to a multiple of `unit`, a power of two.
const fn round_up(value: usize, unit: usize) -> usize {
    value.saturating_add(unit - 1) & !(unit - 1)
}

#[cfg(test)]
mod tests {
    use super::{
        ABOVE_4G, BasicInformation, MEM_COMMIT, MEM_RESERVE, PAGES_2M, PAGES_64K_BIT, Plan,
        allocate, placement, plan,
    };

    /// 32-bit memory stays low; the address width field narrows the rest.
    #[test]
    fn placement_follows_flags() {
        assert_eq!(placement(0x4, 0).highest, 0xFFFF_FFFF);
        assert_eq!(placement(0, 0).highest, (1 << 37) - 1);
        assert_eq!(placement(1 << 12, 0).highest, (1 << 37) - 1);
        assert_eq!(placement(7 << 12, 0).lowest, ABOVE_4G);
    }

    /// 64 KiB page reservations become placeholders; a replacement of one
    /// keeps it; 2 MiB pages are aligned.
    #[test]
    fn plans_console_page_sizes() {
        let Plan::Host { kind, protect, .. } =
            plan(0, MEM_RESERVE | PAGES_2M | PAGES_64K_BIT, 0x3, 0x2004)
        else {
            panic!("no host plan");
        };
        assert_eq!(kind, 0x4_2000);
        assert_eq!(protect, 0x01);
        assert_eq!(
            plan(0x5000_0000, 0x4000 | PAGES_2M | PAGES_64K_BIT, 0, 4),
            Plan::Keep(0x5000_0000)
        );
        let Plan::Host { placement, .. } = plan(0, MEM_COMMIT | PAGES_2M, 0x3, 4) else {
            panic!("no host plan");
        };
        assert_eq!(placement.alignment, 2 << 20);
    }

    /// A committed 2 MiB page allocation lands aligned below 2^40.
    #[test]
    fn allocates_like_the_console() {
        let address = allocate(0, 4 << 20, MEM_COMMIT | PAGES_2M, 0x3, 0x2004);
        assert_ne!(address, 0);
        assert_eq!(address % (2 << 20), 0);
        assert!((ABOVE_4G..1 << 37).contains(&address));
        assert_eq!(crate::xmem::graphics::free(address, 0, 0x8000), Some(true));
    }

    /// The structure is the console's 64 bytes.
    #[test]
    fn query_layout() {
        assert_eq!(size_of::<BasicInformation>(), 64);
    }
}
