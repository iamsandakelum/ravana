use std::ffi::c_void;

use ravana_sys::vm;

use super::alloc::{self, alignment};
use super::budget::{self, WorkingSet};
use super::refused::{Commit, message};
use super::virt::{self, MEM_COMMIT, MEM_RESERVE, PAGE_READWRITE};
use super::{PAGE, map, pages, views, write};
use crate::testing::serial;

/// `MEM_RELEASE`.
const MEM_RELEASE: u32 = 0x8000;

/// A region's state when committed.
pub(crate) const COMMITTED: u32 = 0x1000;

/// A region's state when reserved.
pub(crate) const RESERVED: u32 = 0x2000;

/// A region's state when free.
const FREE: u32 = 0x1_0000;

/// The console's kind bits for 64 KiB pages.
const PAGES_64_KIB: u32 = 0x2040_0000;

/// The console's kind bit for 2 MiB pages.
const PAGES_2_MIB: u32 = 0x2000_0000;

/// `PAGE_NOACCESS`.
const NO_ACCESS: u32 = 0x1;

/// `MEM_REPLACE_PLACEHOLDER`.
const REPLACE_PLACEHOLDER: u32 = 0x4000;

/// The pointer the game would pass for `at`.
pub(crate) fn pointer(at: usize) -> *mut c_void {
    std::ptr::with_exposed_provenance_mut(at)
}

/// `count` physical pages, by number.
pub(crate) fn allocate(count: usize) -> Vec<u64> {
    let mut wanted = count;
    let mut numbers = vec![0_usize; count];
    let made = unsafe { pages::allocate_physical_pages(0, &raw mut wanted, numbers.as_mut_ptr()) };
    assert_eq!((made, wanted), (1, count));
    numbers
        .into_iter()
        .map(|number| u64::try_from(number).unwrap())
        .collect()
}

/// Frees physical pages.
pub(crate) fn free(numbers: &[u64]) {
    let list: Vec<usize> = numbers
        .iter()
        .map(|&number| usize::try_from(number).unwrap())
        .collect();
    assert_eq!(
        unsafe { pages::free_physical_pages(list.len(), list.as_ptr()) },
        1
    );
}

/// A placeholder of `count` pages, reserved as the game reserves one for
/// physical pages.
pub(crate) fn placeholder(count: usize) -> usize {
    let at = unsafe {
        virt::virtual_alloc(
            std::ptr::null_mut(),
            count * PAGE,
            MEM_RESERVE | PAGES_64_KIB,
            3,
            NO_ACCESS,
        )
    };
    assert!(!at.is_null());
    at.addr()
}

/// Unmaps `count` pages at `at` and releases every placeholder there.
pub(crate) fn release(at: usize, count: usize) {
    unmap(at, count);
    let end = at + count * PAGE;
    let mut place = at;
    while place < end {
        let region = vm::query(place).unwrap();
        if region.state != FREE {
            let start = pointer(region.allocation_base);
            assert_ne!(unsafe { virt::virtual_free(start, 0, MEM_RELEASE) }, 0);
        }
        place = region.base + region.size;
    }
}

/// Maps `numbers` at `at` through the game's call; whether it worked.
pub(crate) fn map_at(at: usize, numbers: &[u64]) -> bool {
    let list: Vec<usize> = numbers
        .iter()
        .map(|&number| usize::try_from(number).unwrap())
        .collect();
    let mapped = unsafe { map::map_physical_pages(pointer(at), list.len(), list.as_ptr()) };
    if mapped.is_null() {
        return false;
    }
    assert_eq!(mapped.addr(), at);
    true
}

/// Unmaps `count` pages at `at` through the game's call.
pub(crate) fn unmap(at: usize, count: usize) {
    let result = unsafe { map::map_physical_pages(pointer(at), count, std::ptr::null()) };
    assert_eq!(result.addr(), at);
}

/// The game's scatter call.
pub(crate) fn scatter(addresses: &[usize], numbers: &[u64]) -> i32 {
    let list: Vec<usize> = numbers
        .iter()
        .map(|&number| usize::try_from(number).unwrap())
        .collect();
    unsafe { map::map_physical_pages_scatter(addresses.as_ptr(), addresses.len(), list.as_ptr()) }
}

/// The byte at `at`.
pub(crate) fn peek(at: usize) -> u8 {
    let byte: *const u8 = std::ptr::with_exposed_provenance(at);
    unsafe { byte.read_volatile() }
}

/// Writes `value` at `at`.
pub(crate) fn poke(at: usize, value: u8) {
    let byte: *mut u8 = std::ptr::with_exposed_provenance_mut(at);
    unsafe { byte.write_volatile(value) };
}

/// The state Windows gives `at`.
pub(crate) fn state(at: usize) -> u32 {
    vm::query(at).unwrap().state
}

/// The length of the view the book has at `at`.
pub(crate) fn view_len(at: usize) -> Option<usize> {
    views::hold().views.get(&at).map(|view| view.len)
}

/// Case 8.4.1: the general allocator aligns as asked, its blocks are
/// writable and go back with the same attributes; a 32-bit block lies
/// below 4 GiB.
#[test]
fn the_general_allocator_aligns() {
    let _serial = serial();
    for (field, aligned) in [(0_u64, 16_usize), (4, 16), (0xC, 4096), (0x10, 65_536)] {
        let attributes = (field << 24) | (1 << 29);
        assert_eq!(alignment(attributes), aligned);
        let block = unsafe { alloc::alloc(100, attributes) };
        assert!(!block.is_null());
        assert_eq!(block.addr() % aligned, 0);
        let bytes: *mut u8 = block.cast();
        unsafe { bytes.write_bytes(0xAB, 100) };
        unsafe { alloc::free(block, attributes) };
    }
    let low = unsafe { alloc::alloc(4096, 1 << 33) };
    assert!(!low.is_null());
    assert!(low.addr() + 4096 <= 1 << 32);
    unsafe { low.cast::<u8>().write(1) };
    unsafe { alloc::free(low, 1 << 33) };
}

/// Spec 02 3.10's split: a default block comes from the process heap and
/// goes back by its own words whatever alignment the free's attributes
/// name, the words vouching for a start before the pointer within its
/// alignment's room; a block whose words were clobbered is kept rather
/// than given back, and goes back once they are whole again.
#[test]
fn default_blocks_go_back_by_their_own_words() {
    let _serial = serial();
    ravana_sys::probe::install();
    for (given, freed) in [(0xC_u64, 0_u64), (0, 0x10), (0x10, 0xC), (4, 4)] {
        let attributes = (given << 24) | (1 << 29);
        let block = unsafe { alloc::alloc_default(200, attributes) };
        assert!(!block.is_null());
        assert_eq!(block.addr() % alignment(attributes), 0);
        let room = alignment(attributes) + 16;
        let start = alloc::vouched(block.addr());
        assert!(start.is_some_and(|start| start < block.addr() && block.addr() - start <= room));
        unsafe { block.cast::<u8>().write_bytes(0x5C, 200) };
        unsafe { alloc::free_default(block, (freed << 24) | (1 << 29)) };
    }
    let block = unsafe { alloc::alloc_default(64, 1 << 29) };
    let below = block.cast::<usize>().wrapping_sub(1);
    let vouch = unsafe { below.read() };
    unsafe { below.write(vouch ^ 1) };
    assert_eq!(alloc::vouched(block.addr()), None);
    unsafe { alloc::free_default(block, 1 << 29) };
    unsafe { below.write(vouch) };
    assert!(alloc::vouched(block.addr()).is_some());
    unsafe { alloc::free_default(block, 1 << 29) };
}

/// A zeroed default block comes zeroed from Ravana's allocator, however
/// aligned, and goes back by its own words.
#[test]
fn zeroed_default_blocks_come_zeroed() {
    let _serial = serial();
    ravana_sys::probe::install();
    for given in [0_u64, 0xC, 0x10] {
        let attributes = (given << 24) | (1 << 29);
        let block = unsafe { alloc::alloc_default_zeroed(70_000, attributes) };
        assert!(!block.is_null());
        assert_eq!(block.addr() % alignment(attributes), 0);
        let bytes = unsafe { std::slice::from_raw_parts(block.cast::<u8>(), 70_000) };
        assert!(bytes.iter().all(|&byte| byte == 0));
        assert!(alloc::vouched(block.addr()).is_some());
        unsafe { alloc::free_default(block, attributes) };
    }
}

/// The 32-bit attribute does not pick the way back: a 32-bit block freed
/// without it is still released whole, and a heap block freed with it
/// still goes back to the heap.
#[test]
fn the_32_bit_attribute_does_not_pick_the_way_back() {
    let _serial = serial();
    ravana_sys::probe::install();
    let low = unsafe { alloc::alloc_default(4096, 1 << 33) };
    assert!(!low.is_null());
    assert_eq!(alloc::vouched(low.addr()), None);
    unsafe { alloc::free_default(low, 0) };
    assert_eq!(
        vm::query(low.addr()).map(|region| region.state).ok(),
        Some(FREE)
    );
    let block = unsafe { alloc::alloc_default(128, 1 << 29) };
    assert!(alloc::vouched(block.addr()).is_some());
    unsafe { alloc::free_default(block, 1 << 33) };
}

/// The little-endian dword at `offset` of `bytes`.
fn word(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

/// Case 8.4.2: memory with 2 MiB pages and an address-width field is
/// aligned, below its limit, committed read-write with the flags of
/// memory both processors reach, and write-watched; freed, it reports no
/// flags. A large reservation lies between 4 GiB and 2^40.
#[test]
fn virtual_memory_is_placed_and_watched() {
    let _serial = serial();
    let size = 4 << 20;
    let memory = unsafe {
        virt::virtual_alloc(
            std::ptr::null_mut(),
            size,
            PAGES_2_MIB | MEM_RESERVE | MEM_COMMIT,
            3 | (7 << 12),
            PAGE_READWRITE | 0x2000,
        )
    };
    assert!(!memory.is_null());
    let at = memory.addr();
    assert_eq!(at % (2 << 20), 0);
    assert!(at + size <= 1 << 40);
    let mut query = [0_u8; 0x40];
    let process = std::ptr::without_provenance_mut(usize::MAX);
    assert_eq!(
        unsafe { virt::virtual_query_console(process, memory, query.as_mut_ptr()) },
        1
    );
    assert_eq!(
        (word(&query, 0x20), word(&query, 0x24)),
        (COMMITTED, PAGE_READWRITE)
    );
    assert_eq!(word(&query, 0x30) & 3, 3);
    let mut written = [0_usize; 4];
    assert!(vm::written_pages(at, size, &mut written).is_some());
    assert_ne!(unsafe { virt::virtual_free(memory, 0, MEM_RELEASE) }, 0);
    assert_eq!(
        unsafe { virt::virtual_query_console(process, memory, query.as_mut_ptr()) },
        1
    );
    assert_eq!(word(&query, 0x30), 0);
    let large = 16 << 30;
    let reserved =
        unsafe { virt::virtual_alloc(std::ptr::null_mut(), large, MEM_RESERVE, 3, NO_ACCESS) };
    assert!(!reserved.is_null());
    assert!(reserved.addr() >= 1 << 32 && reserved.addr() + large <= 1 << 40);
    assert_ne!(unsafe { virt::virtual_free(reserved, 0, MEM_RELEASE) }, 0);
}

/// The game's memory for more than 32 bits starts at 8 GiB under the
/// compatibility layer with the floor's switch on, and at 4 GiB with it
/// at 0 and on Windows; a thread taking the process to run under the
/// layer finds requests placed so, and 32-bit ones below 4 GiB either
/// way. In the test lane on Linux a reservation for 40 bits lands at
/// 8 GiB or above.
#[test]
fn game_memory_starts_past_the_layers_own() {
    let gib = 1_usize << 30;
    assert_eq!(virt::floor(true, true), 8 * gib);
    assert_eq!(virt::floor(true, false), 4 * gib);
    assert_eq!(virt::floor(false, true), 4 * gib);
    for (layered, lowest) in [(true, 8 * gib), (false, 4 * gib)] {
        std::thread::spawn(move || {
            ravana_sys::layer::pretend(Some(layered));
            assert_eq!(virt::range(3), (lowest, (1 << 40) - 1));
            assert_eq!(virt::range(virt::ADDRESS_32), (0, 0xFFFF_FFFF));
        })
        .join()
        .unwrap();
    }
    if std::env::var_os("RAVANA_LANE").is_some() {
        let _serial = serial();
        let reserved =
            unsafe { virt::virtual_alloc(std::ptr::null_mut(), gib, MEM_RESERVE, 3, NO_ACCESS) };
        assert!(reserved.addr() >= 8 * gib, "{:#x}", reserved.addr());
        assert_ne!(unsafe { virt::virtual_free(reserved, 0, MEM_RELEASE) }, 0);
    }
}

/// Cases 8.4.3 and 8.4.6: the game reads its use; a transfer of almost
/// 128 MiB takes 128 MiB off its limit, one of tools memory or past the
/// standard budget fails, and one of 0 bytes succeeds and changes
/// nothing; a null output reads nothing.
#[test]
fn the_budget_and_transfers() {
    let _serial = serial();
    let mut statistics = WorkingSet::default();
    let out = (&raw mut statistics).cast::<c_void>();
    assert_eq!(
        unsafe { budget::working_set_statistics(0x2000_0001, out) },
        1
    );
    if !ravana_sys::layer::layered() {
        assert!(statistics.title_used > 0);
    }
    assert_eq!(statistics.gpu_optimal_limit, 10 << 30);
    let before = statistics.title_limit;
    assert_eq!(budget::transfer_memory(0, (128 << 20) - 1), 1);
    assert_eq!(budget::transfer_memory(2, 2 << 20), 0);
    assert_eq!(budget::transfer_memory(0, 7 << 29), 0);
    assert_eq!(budget::transfer_memory(5, 0), 1);
    assert_eq!(unsafe { budget::working_set_statistics(0, out) }, 1);
    assert_eq!(before - statistics.title_limit, 128 << 20);
    assert_eq!(
        unsafe { budget::working_set_statistics(0, std::ptr::null_mut()) },
        0
    );
    assert_eq!(budget::tools_memory_available(), 0);
}

/// Case 8.4.4: the working set is 0x50 bytes with the GPU-optimal limit
/// at 0x28, and the console's query writes 0x40 bytes and no more.
#[test]
fn layouts() {
    let _serial = serial();
    assert_eq!(size_of::<WorkingSet>(), 0x50);
    assert_eq!(std::mem::offset_of!(WorkingSet, gpu_optimal_limit), 0x28);
    let local = 7_u8;
    let mut query = [0xEE_u8; 0x48];
    let process = std::ptr::without_provenance_mut(usize::MAX);
    let address = (&raw const local).cast::<c_void>();
    assert_eq!(
        unsafe { virt::virtual_query_console(process, address, query.as_mut_ptr()) },
        1
    );
    assert_eq!(&query[0x40..], &[0xEE; 8]);
    assert_eq!(&query[0x34..0x40], &[0; 12]);
}

/// Case 8.4.5: the commit-limit report names the bytes, what they were
/// for, Windows' error and the system's commit, and what to do; without
/// the system's figures it leaves them out.
#[test]
fn the_commit_limit_report() {
    let pages = message(
        4 << 20,
        Commit::PhysicalPages,
        1455,
        Some((512 * 4096, 768 * 4096)),
    );
    for part in [
        "4194304 bytes for physical pages",
        "2 MiB of 3 MiB in use",
        "os error 1455",
        "Windows paging file size",
    ] {
        assert!(pages.contains(part), "{pages}");
    }
    let memory = message(4 << 20, Commit::VirtualMemory, 1455, None);
    assert!(
        memory.contains("4194304 bytes for virtual memory"),
        "{memory}"
    );
    assert!(memory.contains("Windows paging file size"));
    assert!(!memory.contains("System commit:"));
}

/// A request for game memory made while Ravana holds the game's address
/// window waits until the window is let go, then is placed.
#[test]
fn requests_wait_while_the_window_is_held() {
    let _serial = serial();
    let gate = vm::WINDOW_GATE
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let (told, heard) = std::sync::mpsc::channel();
    let request = std::thread::spawn(move || {
        let at = unsafe {
            virt::virtual_alloc(
                std::ptr::null_mut(),
                PAGE,
                MEM_RESERVE | MEM_COMMIT,
                0,
                PAGE_READWRITE,
            )
        };
        told.send(()).unwrap();
        at.addr()
    });
    let waited = heard
        .recv_timeout(std::time::Duration::from_millis(200))
        .is_err();
    drop(gate);
    let at = request.join().unwrap();
    assert!(waited, "a request went on while the window was held");
    assert_ne!(at, 0);
    unsafe { vm::free(at, 0, MEM_RELEASE) }.unwrap();
}

/// Memory for 40-bit addresses ending past 2^37 lies past the game's
/// window, memory ending at it does not, and neither does memory asked for
/// with a wider address field.
#[test]
fn memory_past_the_window() {
    let window = 1_usize << 37;
    let wider = 1_u64 << 12;
    assert!(!virt::past_the_window(window - PAGE, PAGE, 0));
    assert!(virt::past_the_window(window - PAGE, 2 * PAGE, 0));
    assert!(virt::past_the_window(window << 1, PAGE, 0));
    assert!(!virt::past_the_window(window << 1, PAGE, wider));
}

/// Case 8.4.6: a placeholder request that replaces a placeholder returns
/// its base without asking Windows.
#[test]
fn replacing_a_placeholder_asks_nothing() {
    let _serial = serial();
    let base = pointer(0x1234_0000);
    let result = unsafe {
        virt::virtual_alloc(base, PAGE, PAGES_64_KIB | REPLACE_PLACEHOLDER, 3, NO_ACCESS)
    };
    assert_eq!(result, base);
}

/// A piece of a placeholder replaced write-combined, as the 32-bit heap's
/// are, is noted write-combined as memory placed so is, so the card side
/// knows the game's processor alone writes it; one replaced plain is not.
#[test]
fn write_combined_pieces_of_placeholders_are_noted() {
    let _serial = serial();
    let (combined, plain) = (0x5678_0000_usize, 0x5679_0000_usize);
    for (at, protect) in [(combined, 0x1404), (plain, 0x4)] {
        let result = unsafe {
            virt::virtual_alloc(
                pointer(at),
                PAGE,
                PAGES_64_KIB | REPLACE_PLACEHOLDER,
                3,
                protect,
            )
        };
        assert_eq!(result, pointer(at));
    }
    let noted = [combined, plain].map(|at| ravana_watch::combined::contains(at, PAGE));
    ravana_watch::notices::freed(combined, PAGE);
    assert_eq!(noted, [true, false]);
}

/// Runs of three pages `a` and one `b` as case 8.7.1 lists them.
fn runs_of(list: &[u64], offset: usize, len: usize) -> Option<Vec<usize>> {
    write::runs(list, offset, len).map(|runs| runs.iter().map(|&(_, count)| count).collect())
}

/// Case 8.7.1: runs of a byte range of a page list.
#[test]
fn runs_of_page_lists() {
    let _serial = serial();
    let a = allocate(3);
    let b = allocate(1);
    assert_eq!(runs_of(&a, 0, 3 * PAGE), Some(vec![3]));
    assert_eq!(runs_of(&a, PAGE + 5, 10), Some(vec![1]));
    assert_eq!(runs_of(&a, PAGE - 1, 2), Some(vec![2]));
    assert_eq!(runs_of(&a, 0, 0), Some(vec![]));
    assert_eq!(
        runs_of(&[a[0], a[2], a[1]], 0, 3 * PAGE),
        Some(vec![1, 1, 1])
    );
    assert_eq!(runs_of(&[a[1], a[2], b[0]], 0, 3 * PAGE), Some(vec![2, 1]));
    assert_eq!(runs_of(&[b[0], a[1]], 0, 2 * PAGE), Some(vec![1, 1]));
    assert_eq!(runs_of(&a, 0, 3 * PAGE + 1), None);
    assert_eq!(runs_of(&[a[0], 0x10], 0, 2 * PAGE), None);
    assert_eq!(runs_of(&a, usize::MAX, 2), None);
    assert!(write::known(&a, 0, 3 * PAGE));
    assert!(!write::known(&[a[0], 0x10], 0, 2 * PAGE));
    free(&a);
    free(&b);
}

/// Case 8.7.2: writes into pages by number land exactly, between zeros;
/// a list too short or a page unknown refuses them.
#[test]
fn writing_pages_by_number() {
    let _serial = serial();
    let a = allocate(2);
    let b = allocate(1);
    let list = [a[0], a[1], b[0]];
    let data: Vec<u8> = (0..2 * PAGE + 64)
        .map(|at| u8::try_from(at % 251).unwrap() + 1)
        .collect();
    assert!(!write::write(&list, PAGE - 32, &data));
    let data = &data[..2 * PAGE];
    assert!(write::write(&list, PAGE - 32, data));
    assert!(!write::write(&[a[0], 0x10], 0, &data[..=PAGE]));
    let at = placeholder(3);
    assert!(map_at(at, &list));
    let mut seen = vec![0_u8; 3 * PAGE];
    for (place, byte) in seen.iter_mut().enumerate() {
        *byte = peek(at + place);
    }
    assert!(seen[..PAGE - 32].iter().all(|&byte| byte == 0));
    assert_eq!(&seen[PAGE - 32..3 * PAGE - 32], data);
    assert!(seen[3 * PAGE - 32..].iter().all(|&byte| byte == 0));
    release(at, 3);
    free(&a);
    free(&b);
}

/// Case 8.7.3: where the game sees bytes of pages: nowhere before they are
/// mapped; at each view, cut to the bytes and joined; after unmaps,
/// only where they still show.
#[test]
fn where_pages_are_shown() {
    let _serial = serial();
    let pages = allocate(3);
    assert_eq!(write::shown_at(&pages, 0, 3 * PAGE), vec![]);
    let a = placeholder(3);
    let b = placeholder(3);
    assert!(map_at(a, &pages));
    assert!(map_at(b + PAGE, &pages[1..]));
    assert_eq!(write::shown_at(&pages, 0, PAGE), vec![(a, PAGE)]);
    assert_eq!(
        write::shown_at(&pages, 0x4000, 0x3000),
        vec![(a + 0x4000, 0x3000)]
    );
    assert_eq!(
        write::shown_at(&pages, PAGE + 1, PAGE),
        vec![(a + PAGE + 1, PAGE), (b + PAGE + 1, PAGE)]
    );
    unmap(a + PAGE, 1);
    assert_eq!(
        write::shown_at(&pages, 0, 3 * PAGE),
        vec![(a, PAGE), (a + 2 * PAGE, PAGE), (b + PAGE, 2 * PAGE)]
    );
    assert_eq!(write::shown_at(&pages, 0, 3 * PAGE + 1), vec![]);
    release(a, 3);
    release(b, 3);
    assert_eq!(write::shown_at(&pages, 0, 3 * PAGE), vec![]);
    free(&pages);
}

/// Case 8.7.4: a window on a byte range of one run writes exactly its
/// bytes; pages of two sections, out of order or unknown give none, and
/// only the pages under the range count.
#[test]
fn windows_on_pages() {
    let _serial = serial();
    let a = allocate(3);
    let b = allocate(1);
    let window = write::window(&a, PAGE + 3, PAGE).unwrap();
    assert_eq!(window.len, PAGE);
    let bytes: *mut u8 = std::ptr::with_exposed_provenance_mut(window.at);
    unsafe { bytes.write_bytes(0x5A, window.len) };
    drop(window);
    let at = placeholder(3);
    assert!(map_at(at, &a));
    for place in 0..3 * PAGE {
        let expected = if (PAGE + 3..2 * PAGE + 3).contains(&place) {
            0x5A
        } else {
            0
        };
        assert_eq!(peek(at + place), expected, "{place:#x}");
    }
    release(at, 3);
    assert!(write::window(&[a[0], b[0]], 0, PAGE + 1).is_none());
    assert!(write::window(&[a[1], a[0]], 0, PAGE + 1).is_none());
    assert!(write::window(&[0x10], 0, 1).is_none());
    assert!(write::window(&[a[0], b[0]], 0, PAGE).is_some());
    free(&a);
    free(&b);
}

/// The game reads its own committed memory where `RAVANA_TITLE_USED` asks
/// it, in any case, and under the compatibility layer, which counts no
/// private commit for a process, unless `RAVANA_LAYER_TITLE_USED` is `0`.
#[test]
fn the_layer_reads_the_titles_own_use() {
    assert!(budget::own_asked(Some("own"), false, false));
    assert!(budget::own_asked(Some(" OWN "), false, false));
    assert!(!budget::own_asked(None, false, true));
    assert!(!budget::own_asked(Some("process"), false, true));
    assert!(budget::own_asked(None, true, true));
    assert!(!budget::own_asked(None, true, false));
}

/// The game reads the process's private commit less the card's memory in
/// use as its use, or the whole commit with that left in, unless asked to
/// read its own committed memory, which it reads once a walk has found
/// any; a card's figure past the commit reads as nothing used.
#[test]
fn the_titles_use_is_its_own_where_asked() {
    let gib = 1_u64 << 30;
    let read = budget::used_as_read;
    assert_eq!(read(21 * gib, 6 * gib, 9 * gib, (false, false)), 21 * gib);
    assert_eq!(read(21 * gib, 6 * gib, 9 * gib, (false, true)), 15 * gib);
    assert_eq!(read(21 * gib, 6 * gib, 9 * gib, (true, true)), 9 * gib);
    assert_eq!(read(21 * gib, 6 * gib, 0, (true, true)), 15 * gib);
    assert_eq!(read(21 * gib, 6 * gib, 0, (true, false)), 21 * gib);
    assert_eq!(read(gib, 2 * gib, 0, (false, true)), 0);
}
