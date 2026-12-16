//! The game's virtual memory. A request without a base is placed
//! bottom-up within the addresses its XMem flags allow: below 4 GiB when
//! it asks for a 32-bit address, else from 4 GiB, so the low 4 GiB stay
//! free for 32-bit requests, or from 8 GiB under the compatibility layer
//! that runs Windows programs on Linux, to 2^40, where the console keeps
//! game memory
//! and above which the game's ray-tracing builder refuses it, or to the
//! width the flags name. Such memory is write-watched so the GPU side can
//! ask Windows which pages were written. The console's page-size and
//! protection bits are taken off before Windows sees them, and a request
//! for 64 KiB pages without a commit is a placeholder for physical pages,
//! never write-watched, as no placeholder is. A 32-bit request Windows'
//! own placement refuses is made once more in the address space the
//! runtime kept below 4 GiB at start ([`low`]). A commit Windows refuses
//! for its commit limit is asked again after Ravana gives memory back
//! ([`again`]).

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};

use ravana_core::switches::{Flag, Rule};
use ravana_sys::vm::{self, Placement};
use ravana_watch::notices;

use super::again;
use super::books::{self, Touch};
use super::low;
use super::refused::{self, Commit};
use super::views;

/// `MEM_COMMIT`.
pub(crate) const MEM_COMMIT: u32 = 0x1000;

/// `MEM_RESERVE`.
pub(crate) const MEM_RESERVE: u32 = 0x2000;

/// `MEM_REPLACE_PLACEHOLDER`.
const MEM_REPLACE_PLACEHOLDER: u32 = 0x4000;

/// The end of the game's address window: translated programs read title
/// memory by address below 2^37 alone.
const WINDOW_END: usize = 1 << 37;

/// Whether game memory placed past the window was warned of.
static PAST_SAID: AtomicBool = AtomicBool::new(false);

/// `MEM_RESERVE_PLACEHOLDER`.
const MEM_RESERVE_PLACEHOLDER: u32 = 0x4_0000;

/// `MEM_WRITE_WATCH`.
const MEM_WRITE_WATCH: u32 = 0x20_0000;

/// `MEM_RELEASE`.
pub(crate) const MEM_RELEASE: u32 = 0x8000;

/// `MEM_COALESCE_PLACEHOLDERS`.
const MEM_COALESCE_PLACEHOLDERS: u32 = 0x1;

/// `MEM_PRESERVE_PLACEHOLDER`.
const MEM_PRESERVE_PLACEHOLDER: u32 = 0x2;

/// The console's kind bit for 2 MiB pages, which Windows would read as
/// large pages.
const PAGES_2_MIB: u32 = 0x2000_0000;

/// With [`PAGES_2_MIB`], the console's kind bit for 64 KiB pages, which
/// Windows would read as AWE.
const PAGES_64_KIB: u32 = 0x40_0000;

/// Both page-size bits.
const PAGE_SIZE_BITS: u32 = PAGES_2_MIB | PAGES_64_KIB;

/// `PAGE_NOACCESS`.
const PAGE_NOACCESS: u32 = 0x1;

/// `PAGE_READWRITE`.
pub(crate) const PAGE_READWRITE: u32 = 0x4;

/// The protection bits Windows knows.
const HOST_PROTECTION: u32 = 0x1FF;

/// The console's protection bit for write-combined memory.
const WRITE_COMBINED: u32 = 0x400;

/// The XMem flag asking for a 32-bit address.
pub(crate) const ADDRESS_32: u64 = 0x4;

/// 4 GiB.
const FOUR_GIB: usize = 1 << 32;

/// 2 MiB, the alignment of 2 MiB pages.
const TWO_MIB: usize = 2 << 20;

/// `MEM_COMMIT` as a region's state.
const COMMITTED: u32 = 0x1000;

/// `MEM_FREE` as a region's state.
const FREE_STATE: u32 = 0x1_0000;

/// The XMem flags the console reports for committed memory: memory both
/// processors reach.
const BOTH_PROCESSORS: u32 = 3;

/// The host's part of the console's query: `MEMORY_BASIC_INFORMATION`.
const HOST_QUERY: usize = 0x30;

/// What each kind of request asked for so far: (console protection, kind,
/// XMem flags) to calls and bytes.
static PROTECTIONS: Mutex<Option<Protections>> = Mutex::new(None);

/// Requests by (console protection, kind, XMem flags): calls and bytes.
type Protections = HashMap<(u32, u32, u64), (u64, u64)>;

/// The placeholders the game reserved for 32-bit graphics memory with no
/// fixed address: (base, bytes).
static RESERVATIONS_32: Mutex<Vec<(usize, usize)>> = Mutex::new(Vec::new());

/// `RAVANA_LAYER_GAME_FLOOR`: `0` places the game's memory from 4 GiB under
/// the compatibility layer too, among the memory the layer places there
/// of its own.
static GAME_FLOOR: Flag = Flag::new("RAVANA_LAYER_GAME_FLOOR", Rule::OnUnlessZero);

/// 8 GiB.
const EIGHT_GIB: usize = 8 << 30;

/// The lowest address of the game's memory for more than 32 bits: 8 GiB
/// under the compatibility layer (`layered`) with the floor's switch on
/// (`raised`), as the layer places memory of its own asked for with no
/// address from the bottom up to 8 GiB, so the game's never lies among
/// it; 4 GiB otherwise, as on Windows.
pub(crate) const fn floor(layered: bool, raised: bool) -> usize {
    if layered && raised {
        EIGHT_GIB
    } else {
        FOUR_GIB
    }
}

/// The addresses a request may take, from its XMem flags: lowest and
/// highest, inclusive; the lowest of one for more than 32 bits 8 GiB under
/// the compatibility layer, unless `RAVANA_LAYER_GAME_FLOOR` is `0`, and
/// 4 GiB on Windows.
pub fn range(flags: u64) -> (usize, usize) {
    if flags & ADDRESS_32 != 0 {
        return (0, 0xFFFF_FFFF);
    }
    let field = (flags >> 12) & 7;
    let top: usize = if field == 0 {
        1 << 40
    } else {
        1 << (47 - field)
    };
    let lowest = floor(ravana_sys::layer::layered(), GAME_FLOOR.on());
    (lowest, top - 1)
}

/// Whether memory placed at `address` for `size` bytes, asked for with
/// `flags` naming no more than 40 bits, ends past the game's address
/// window, where translated programs read it by address as zeros.
pub(crate) fn past_the_window(address: usize, size: usize, flags: u64) -> bool {
    range(flags).1 < 1 << 40 && address.saturating_add(size) > WINDOW_END
}

/// Warns, the first time, of game memory placed past the window, with
/// what holds the window.
fn warn_past_the_window(address: usize, size: usize, flags: u64) {
    if PAST_SAID.swap(true, Ordering::Relaxed) {
        return;
    }
    let holders = vm::holders(FOUR_GIB, WINDOW_END - 1);
    tracing::warn!(target: "xmem", size, address = format_args!("{address:#x}"), flags = format_args!("{flags:#x}"), holders = ?holders.iter().take(8).collect::<Vec<_>>(), "game memory for 40-bit addresses lies past 2^37, where translated programs read it by address as zeros; what holds the room below");
}

/// What a 32-bit request no run below 4 GiB holds is refused with:
/// `ERROR_NOT_ENOUGH_MEMORY`, as Windows' own placement would answer.
fn no_room_below_4_gib() -> ravana_sys::SysError {
    ravana_sys::SysError {
        call: "VirtualAlloc2",
        source: windows::core::Error::from(windows::core::HRESULT::from_win32(8)),
    }
}

/// The 32-bit reservation holding `[base, base + len)`, if any.
pub fn reservation_32(base: usize, len: usize) -> Option<(usize, usize)> {
    let end = base.checked_add(len)?;
    RESERVATIONS_32
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .copied()
        .find(|&(start, bytes)| start <= base && end <= start.saturating_add(bytes))
}

/// Counts a request, refused ones too at address 0; the 1st, 2nd, 4th,
/// 8th... of a kind are logged with the megabytes so far and the last
/// range, so a run tells where the title's memory lies.
fn count_request(protect: u32, kind: u32, flags: u64, address: usize, size: usize) {
    let mut protections = PROTECTIONS.lock().unwrap_or_else(PoisonError::into_inner);
    let entry = protections
        .get_or_insert_with(HashMap::new)
        .entry((protect, kind, flags))
        .or_insert((0, 0));
    entry.0 += 1;
    entry.1 = entry
        .1
        .saturating_add(u64::try_from(size).unwrap_or(u64::MAX));
    if entry.0.is_power_of_two() {
        tracing::info!(
            target: "xmem",
            protect = format_args!("{protect:#x}"),
            kind = format_args!("{kind:#x}"),
            flags = format_args!("{flags:#x}"),
            calls = entry.0,
            mib = entry.1 >> 20,
            last = format_args!("{address:#x}+{size:#x}"),
            "memory of this kind asked for"
        );
    }
}

/// Tells the watch what the game reserved `[at, at + size)` with, or split
/// so off a placeholder of its own: write-combined memory when `protect`
/// asks for it, and its XMem flags.
fn told(at: usize, size: usize, protect: u32, flags: u64, kind: u32) {
    if protect & WRITE_COMBINED != 0 {
        notices::write_combined(at, size);
    }
    notices::reserved(at, size, (flags, protect));
    if committed_heap(kind, flags, protect) {
        notices::committed_heap(at, size);
    }
}

/// The flags and protection the game reserves its write-combined heap
/// with.
const WRITE_COMBINED_HEAP: (u64, u32) = (0x283, 0x2404);

/// The protection bit of the game's coherent heaps.
const COHERENT: u32 = 0x2_0000;

/// Whether a call of `kind` with `flags` and `protect` gives one of the
/// game's heaps committed whole: it commits read-write memory for the
/// write-combined heap or a coherent one, which the runtime answers with
/// plain committed memory and no view, and which the game frees only as it
/// ends.
const fn committed_heap(kind: u32, flags: u64, protect: u32) -> bool {
    kind & MEM_COMMIT != 0
        && protect & 0xFF == 4
        && ((flags == WRITE_COMBINED_HEAP.0 && protect == WRITE_COMBINED_HEAP.1)
            || protect & COHERENT != 0)
}

/// Makes a request of `size` bytes of `kind` and `protect` below 4 GiB at
/// `alignment`, as [`low::place`] places it.
fn place_low(
    size: usize,
    alignment: usize,
    kind: u32,
    protect: u32,
) -> ravana_sys::SysResult<usize> {
    let at = |start| vm::allocate(Some(start), size, kind, protect, Placement::ANYWHERE);
    low::place(size, alignment, at, no_room_below_4_gib)
}

/// Makes a request of `size` bytes of `kind` and `protect` at `given` or
/// where `placement` allows, waiting while Ravana holds the game's address
/// window.
fn place_in_window(
    given: Option<usize>,
    size: usize,
    (kind, protect): (u32, u32),
    placement: Placement,
) -> ravana_sys::SysResult<usize> {
    let _gate = vm::WINDOW_GATE
        .read()
        .unwrap_or_else(PoisonError::into_inner);
    vm::allocate(given, size, kind, protect, placement)
}

/// `XMemVirtualAlloc(base, size, kind, flags, protect)`.
///
/// # Safety
///
/// The game's arguments to `XMemVirtualAlloc`.
pub unsafe extern "system" fn virtual_alloc(
    base: *mut c_void,
    size: usize,
    kind: u32,
    flags: u64,
    protect: u32,
) -> *mut c_void {
    let base = base.addr();
    if base != 0 {
        books::make_real(base, size, Touch::TitleCall);
    }
    let alignment = if kind & PAGE_SIZE_BITS == PAGES_2_MIB {
        TWO_MIB
    } else {
        0
    };
    let mut host_protect = match protect & HOST_PROTECTION {
        0 => PAGE_NOACCESS,
        known => known,
    };
    let placeholder = kind & PAGE_SIZE_BITS == PAGE_SIZE_BITS && kind & MEM_COMMIT == 0;
    if placeholder && kind & MEM_REPLACE_PLACEHOLDER != 0 {
        told(base, size, protect, flags, 0);
        return std::ptr::with_exposed_provenance_mut(base);
    }
    let reserves_placeholder = placeholder || kind & MEM_RESERVE_PLACEHOLDER != 0;
    if reserves_placeholder {
        host_protect = PAGE_NOACCESS;
    }
    let mut host_kind = kind & !PAGE_SIZE_BITS;
    if placeholder {
        host_kind |= MEM_RESERVE | MEM_RESERVE_PLACEHOLDER;
    }
    let constrained = base == 0;
    let placement = if constrained {
        host_kind |= MEM_RESERVE;
        if !reserves_placeholder {
            host_kind |= MEM_WRITE_WATCH;
        }
        let (lowest, highest) = range(flags);
        Placement {
            lowest,
            highest,
            alignment,
            top_down: false,
        }
    } else {
        Placement::ANYWHERE
    };
    let given = (!constrained).then_some(base);
    let below_4_gib = constrained && flags & ADDRESS_32 != 0;
    let place = || {
        if below_4_gib {
            place_low(size, alignment, host_kind, host_protect)
        } else {
            place_in_window(given, size, (host_kind, host_protect), placement)
        }
    };
    let placed = if host_kind & MEM_COMMIT != 0 {
        again::asked(Commit::VirtualMemory, size, refused_code, place)
    } else {
        place()
    };
    let address = match placed {
        Ok(address) => address,
        Err(error) => {
            if host_kind & MEM_COMMIT != 0 {
                refused::report(size, Commit::VirtualMemory, refused::code(&error.source));
            } else {
                tracing::warn!(target: "xmem", size, kind = format_args!("{kind:#x}"), flags = format_args!("{flags:#x}"), %error, "Windows refused game memory");
            }
            if below_4_gib {
                let holders = vm::holders(0, FOUR_GIB - 1);
                tracing::warn!(target: "xmem", size, holders = ?holders.iter().take(8).collect::<Vec<_>>(), "no room below 4 GiB for a 32-bit request; what holds that range");
            }
            count_request(protect, host_kind, flags, 0, size);
            return std::ptr::null_mut();
        }
    };
    if constrained {
        tracing::debug!(target: "xmem", size, kind = format_args!("{host_kind:#x}"), flags = format_args!("{flags:#x}"), address = format_args!("{address:#x}"), "game memory placed");
        if !below_4_gib && past_the_window(address, size, flags) {
            warn_past_the_window(address, size, flags);
        }
    }
    if !reserves_placeholder {
        notices::allocated(address, size);
    }
    told(address, size, protect, flags, host_kind);
    if constrained && host_kind & MEM_COMMIT == 0 && flags & ADDRESS_32 != 0 {
        RESERVATIONS_32
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((address, size));
    }
    count_request(protect, host_kind, flags, address, size);
    std::ptr::with_exposed_provenance_mut(address)
}

/// `XMemVirtualQuery(process, address, out)`: Windows' answer in the
/// console's 0x40-byte layout, every committed page reported as memory
/// both processors reach, with no tag. 0 when Windows cannot say.
///
/// # Safety
///
/// `out` must be room for 0x40 bytes; `process` a handle the game holds.
pub unsafe extern "system" fn virtual_query_console(
    process: *mut c_void,
    address: *const c_void,
    out: *mut u8,
) -> usize {
    if out.is_null() {
        return 0;
    }
    books::make_real(address.addr(), 1, Touch::TitleCall);
    let query = system!(
        "kernel32.dll",
        "VirtualQueryEx",
        unsafe extern "system" fn(*mut c_void, *const c_void, *mut u8, usize) -> usize
    );
    if unsafe { query(process, address, out, HOST_QUERY) } == 0 {
        return 0;
    }
    let mut state = [0_u8; 4];
    let state_at = out.wrapping_add(0x20);
    unsafe { state_at.copy_to_nonoverlapping(state.as_mut_ptr(), 4) };
    let flags = if u32::from_le_bytes(state) == COMMITTED {
        BOTH_PROCESSORS
    } else {
        0
    };
    let tail: [u8; 16] = {
        let mut tail = [0_u8; 16];
        tail[..4].copy_from_slice(&flags.to_le_bytes());
        tail
    };
    let tail_at = out.wrapping_add(HOST_QUERY);
    unsafe { tail_at.copy_from_nonoverlapping(tail.as_ptr(), tail.len()) };
    1
}

/// The game's `VirtualFree`: book views in the range are made real, so
/// the game frees views, not the host's placeholders, and holes recorded
/// in an allocation it releases are forgotten after; unless it keeps or
/// joins placeholders, the GPU side is told the range is freed first, as the address may be other
/// memory's the moment it is free. Then Windows', with the game's
/// arguments: a split or join of the game's placeholders goes straight to
/// Windows.
///
/// # Safety
///
/// The game's arguments to `VirtualFree`.
pub unsafe extern "system" fn virtual_free(address: *mut c_void, size: usize, kind: u32) -> i32 {
    let reach = if size == 0 {
        vm::query(address.addr()).map_or(1, |region| region.size)
    } else {
        size
    };
    books::make_real(address.addr(), reach, Touch::TitleCall);
    let released = (kind == MEM_RELEASE)
        .then(|| allocation(address.addr()))
        .flatten();
    if kind & (MEM_PRESERVE_PLACEHOLDER | MEM_COALESCE_PLACEHOLDERS) == 0 {
        notices::freed(address.addr(), size);
    }
    let free = system!(
        "kernel32.dll",
        "VirtualFree",
        unsafe extern "system" fn(*mut c_void, usize, u32) -> i32
    );
    let freed = unsafe { free(address, size, kind) };
    if freed != 0
        && let Some((start, end)) = released
    {
        views::forget_holes(start, end);
        vm::note_released(start, end);
    }
    freed
}

/// The allocation holding `address`: its start, and the end of its last
/// region.
fn allocation(address: usize) -> Option<(usize, usize)> {
    let first = vm::query(address).ok()?;
    let start = first.allocation_base;
    let mut end = first.base + first.size;
    while let Ok(next) = vm::query(end) {
        if next.allocation_base != start || next.state == FREE_STATE {
            break;
        }
        end = next.base + next.size;
    }
    Some((start, end))
}

/// The game's `VirtualQuery`, overridden while views may be kept in the
/// books: a book view there is made real first, so a view looks like a
/// view to the game.
///
/// # Safety
///
/// The game's arguments to `VirtualQuery`.
pub unsafe extern "system" fn virtual_query(
    address: *const c_void,
    out: *mut c_void,
    size: usize,
) -> usize {
    books::make_real(address.addr(), 1, Touch::TitleCall);
    let query = system!(
        "kernel32.dll",
        "VirtualQuery",
        unsafe extern "system" fn(*const c_void, *mut c_void, usize) -> usize
    );
    unsafe { query(address, out, size) }
}

/// The game's `VirtualProtect`, overridden while views may be kept in the
/// books: book views there are made real first, so a view looks like a
/// view to the game.
///
/// # Safety
///
/// The game's arguments to `VirtualProtect`.
pub unsafe extern "system" fn virtual_protect(
    address: *mut c_void,
    size: usize,
    protect: u32,
    old: *mut u32,
) -> i32 {
    books::make_real(address.addr(), size, Touch::TitleCall);
    let change = system!(
        "kernel32.dll",
        "VirtualProtect",
        unsafe extern "system" fn(*mut c_void, usize, u32, *mut u32) -> i32
    );
    unsafe { change(address, size, protect, old) }
}

/// The Win32 error of a call Windows refused.
pub(crate) fn refused_code(error: &ravana_sys::SysError) -> u32 {
    refused::code(&error.source)
}

/// Commits `[at, at + len)` read-write, asked again after a refusal for
/// the commit limit ([`again`]): `false` when Windows refuses, which is
/// reported as physical pages.
pub(crate) fn commit(at: usize, len: usize) -> bool {
    let committed = again::asked(Commit::PhysicalPages, len, refused_code, || {
        vm::allocate(
            Some(at),
            len,
            MEM_COMMIT,
            PAGE_READWRITE,
            Placement::ANYWHERE,
        )
    });
    match committed {
        Ok(_) => true,
        Err(error) => {
            refused::report(len, Commit::PhysicalPages, refused::code(&error.source));
            false
        }
    }
}

/// `MEM_RELEASE` of the whole allocation at `address`, through the game's
/// `VirtualFree`.
pub(crate) fn release(address: *mut c_void) -> bool {
    unsafe { virtual_free(address, 0, MEM_RELEASE) != 0 }
}
