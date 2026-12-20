//! Spec 02 3.7: title memory by address, with values of our own, through
//! the address map and as before it.

use std::ffi::c_void;
use std::hint::black_box;
use std::sync::PoisonError;
use std::time::Instant;

use windows::Win32::Graphics::Direct3D12::{
    D3D12_BUFFER_UAV, D3D12_BUFFER_UAV_FLAG_RAW, D3D12_DESCRIPTOR_HEAP_DESC,
    D3D12_DESCRIPTOR_HEAP_FLAG_NONE, D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, D3D12_RESOURCE_DESC,
    D3D12_RESOURCE_DIMENSION_BUFFER, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
    D3D12_RESOURCE_STATE_COMMON, D3D12_TEXTURE_LAYOUT_ROW_MAJOR, D3D12_UAV_DIMENSION_BUFFER,
    D3D12_UNORDERED_ACCESS_VIEW_DESC, D3D12_UNORDERED_ACCESS_VIEW_DESC_0, ID3D12DescriptorHeap,
    ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_R32_TYPELESS, DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC,
};
use windows::core::Interface;

use super::method;
use crate::descriptor::heap::{create, heap_of};
use crate::descriptor::pc::PcHeap;
use crate::host::Host;
use crate::list::handoff::{Run, Side};
use crate::list::host::{HostList, Step};
use crate::list::upload::{self, BLOCK};
use crate::memory::address::{
    ENTRIES, OFF_TESTED, PAGE, PART, READ_ONLY, ReadyInputs, SPLIT_BYTES, Use, VIEW_ELEMENTS, bind,
    constant_addresses, directory_buffer, entry_at, exact, exact_or_ask, fault, named, numbered,
    pass, ready, split_first,
};
use crate::memory::factory::{self, Buffer, Kind};
use crate::object::S_OK;

/// 40-bit addresses in root constants: pairs with a low dword at least
/// 64 KiB in and a high one from 1 to 31; for the builder also single
/// dwords in 256-byte units.
#[test]
fn addresses_in_constants() {
    assert_eq!(
        constant_addresses(&[0x1_0000, 5, 7], false),
        [5 << 32 | 0x1_0000]
    );
    assert_eq!(constant_addresses(&[0xFFFF, 3], false), [] as [u64; 0]);
    assert_eq!(constant_addresses(&[0x1_0000, 32], false), [] as [u64; 0]);
    assert_eq!(
        constant_addresses(&[0x0200_0000], true),
        [0x0200_0000_u64 << 8]
    );
    assert_eq!(constant_addresses(&[0x0200_0000], false), [] as [u64; 0]);
}

/// A shader-visible view heap of `count` slots: the heap object.
fn view_heap(count: u32) -> *mut c_void {
    ravana_sys::probe::install();
    let description = [u64::from(count) << 32, 1, 0, 0];
    let mut out = std::ptr::null_mut();
    let id = ID3D12DescriptorHeap::IID;
    let made = unsafe {
        create(
            std::ptr::null_mut(),
            description.as_ptr().cast(),
            &raw const id,
            &raw mut out,
        )
    };
    assert_eq!(made, S_OK);
    out
}

/// On the card, through the address map: a stage reading title memory by
/// address from a root view into lists' upload memory gets the directory,
/// the fault buffer and its heap's run; the page the view names is given
/// a place in the upload arena's copy at its offset there, and its range
/// asked to be brought up to date; once the list has run, the copy holds
/// what the title wrote there.
#[test]
fn title_memory_by_address() {
    read_by_address(false);
}

/// As [`title_memory_by_address`], with the directory kept as before the
/// address map, `RAVANA_ADDRESS_MAP=0`.
#[test]
fn title_memory_by_address_as_before() {
    read_by_address(true);
}

/// The test of [`title_memory_by_address`], the address map off where
/// `off`.
fn read_by_address(off: bool) {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    OFF_TESTED.set(off);
    let views = view_heap(16);
    let Some(card) = (unsafe { heap_of(views.expose_provenance()) }) else {
        let release: unsafe extern "system" fn(*mut c_void) -> u32 = unsafe { method(views, 0x10) };
        assert_eq!(unsafe { release(views) }, 0);
        return;
    };
    let Some(host) = crate::host::host() else {
        return;
    };
    let blocks = upload::take(BLOCK).unwrap();
    let start = blocks.start as u64;
    let bytes: Vec<u8> = (0..256_usize)
        .map(|index| u8::try_from(index * 3 % 251).unwrap())
        .collect();
    let into = std::ptr::with_exposed_provenance_mut::<u8>(blocks.start);
    unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), into, bytes.len()) };
    let mut list = HostList::fresh(host).unwrap();
    let roots = [start + 16, 0];
    let inputs = ReadyInputs {
        roots: &roots,
        written: &[],
        constants: &[],
        views: &[],
        used: Use::Reads,
        group: [0; 3],
    };
    let Some(given) = ready(host, &mut list, &card, &inputs) else {
        panic!("no directory for title memory by address");
    };
    assert!(given.directory != 0 && given.faults != 0);
    assert!(numbered() >= 1);
    let page = start / PAGE;
    let Some((value, offset)) = entry_at(page) else {
        panic!("no directory entry");
    };
    OFF_TESTED.set(false);
    assert_ne!(value & !READ_ONLY, 0);
    let copy = crate::memory::table::peek(start, 1).unwrap();
    let (copy_start, _) = copy.range();
    assert_eq!(u64::from(offset), start - copy_start);
    let asked: Vec<(u64, u64)> = list
        .steps()
        .iter()
        .filter_map(|step| match *step {
            Step::Refresh { from, to, .. } => Some((from, to)),
            _ => None,
        })
        .collect();
    assert_eq!(asked.first().map(|range| range.0), Some(start + 16));
    assert!(list.close().is_ok());
    let run = Run {
        sides: vec![Side {
            host: list,
            uploads: Vec::new(),
        }],
        order: vec![0],
    };
    run.run(host);
    let held = std::ptr::with_exposed_provenance::<u8>(
        copy.buffer().cpu + usize::try_from(offset).unwrap(),
    );
    let landed = unsafe { std::slice::from_raw_parts(held.wrapping_add(16), 240) };
    assert_eq!(landed, &bytes[16..]);
    upload::give_back(blocks);
    drop((card, copy));
    let release: unsafe extern "system" fn(*mut c_void) -> u32 = unsafe { method(views, 0x10) };
    assert_eq!(unsafe { release(views) }, 0);
}

/// On the card, spec 02 3.7.10: a program that stores by address, given a
/// small title buffer as a written root view, opens it: its page's entry
/// loses the read-only bit, and the buffer is asked to be brought up to
/// date at submission so what is stored there can come back.
#[test]
fn stores_open_small_buffers() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let views = view_heap(16);
    let release = |object: *mut c_void| {
        let call: unsafe extern "system" fn(*mut c_void) -> u32 = unsafe { method(object, 0x10) };
        unsafe { call(object) }
    };
    let Some(card) = (unsafe { heap_of(views.expose_provenance()) }) else {
        assert_eq!(release(views), 0);
        return;
    };
    let Some(host) = crate::host::host() else {
        return;
    };
    let placement = ravana_sys::vm::Placement {
        lowest: 1 << 32,
        highest: (1 << 37) - 1,
        alignment: BLOCK,
        top_down: false,
    };
    let Ok(memory) = ravana_sys::vm::allocate(None, BLOCK, 0x20_3000, 0x04, placement) else {
        return;
    };
    let small = memory as u64;
    let object = 0x5150_0004_usize;
    crate::memory::table::register(small, BLOCK as u64, object);
    let mut list = HostList::fresh(host).unwrap();
    let roots = [small + 64];
    let builds = ReadyInputs {
        roots: &roots,
        written: &roots,
        constants: &[],
        views: &[],
        used: Use::Builds,
        group: [64, 1, 1],
    };
    assert!(ready(host, &mut list, &card, &builds).is_some());
    let (value, _) = entry_at(small / PAGE).unwrap();
    assert_eq!(value & READ_ONLY, 0);
    let asked = list.steps().iter().any(|step| {
        matches!(*step, Step::Refresh { from, to, .. } if from <= small && to >= small + BLOCK as u64)
    });
    assert!(asked);
    drop(list);
    crate::memory::table::unregister(small, object);
    drop(card);
    assert_eq!(release(views), 0);
}

/// A program that stores by address is readied as the builder is: 256
/// KiB from its root views and single dwords of its constants taken for
/// addresses; one that only reads gets 64 KiB and pairs alone.
#[test]
fn storing_programs_are_readied_as_the_builder() {
    use crate::memory::address::reach_of;
    assert_eq!(reach_of(Use::Reads), (64 << 10, false));
    assert_eq!(reach_of(Use::Writes), (256 << 10, true));
    assert_eq!(reach_of(Use::Builds), (256 << 10, true));
}

/// On the card, spec 02 3.7.3's bounds with memory of our own: a root view
/// naming the directory's last page, where programs read every page past
/// the directory, gives it no place even with write-watched memory there,
/// and one naming memory committed without the write watch gives its page
/// none either, so both read zeros.
#[test]
fn the_last_page_and_unwatched_memory_have_no_place() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let views = view_heap(16);
    let release = |object: *mut c_void| {
        let call: unsafe extern "system" fn(*mut c_void) -> u32 = unsafe { method(object, 0x10) };
        unsafe { call(object) }
    };
    let Some(card) = (unsafe { heap_of(views.expose_provenance()) }) else {
        assert_eq!(release(views), 0);
        return;
    };
    let Some(host) = crate::host::host() else {
        return;
    };
    let window = ravana_sys::vm::Placement {
        lowest: 1 << 32,
        highest: (1 << 37) - 1,
        alignment: BLOCK,
        top_down: false,
    };
    let final_page = (1_usize << 37) - BLOCK;
    let placed = [
        ravana_sys::vm::allocate(
            Some(final_page),
            BLOCK,
            0x20_3000,
            0x04,
            ravana_sys::vm::Placement::ANYWHERE,
        ),
        ravana_sys::vm::allocate(None, BLOCK, 0x3000, 0x04, window),
    ];
    let made: Vec<usize> = placed.into_iter().filter_map(Result::ok).collect();
    let roots: Vec<u64> = made.iter().map(|&at| at as u64 + 64).collect();
    let mut list = HostList::fresh(host).unwrap();
    let inputs = ReadyInputs {
        roots: &roots,
        written: &[],
        constants: &[],
        views: &[],
        used: Use::Reads,
        group: [0; 3],
    };
    let given = ready(host, &mut list, &card, &inputs).is_some();
    let entries: Vec<u32> = made
        .iter()
        .map(|&at| entry_at(at as u64 / PAGE).map_or(0, |(value, _)| value))
        .collect();
    drop(list);
    for &at in &made {
        unsafe { ravana_sys::vm::free(at, 0, 0x8000) }.unwrap();
    }
    drop(card);
    assert_eq!(release(views), 0);
    assert!(given);
    assert_ne!(made.len(), 0);
    assert!(entries.iter().all(|&value| value == 0), "{entries:?}");
}

/// Title memory of the tests' own below 4 GiB, write-watched, with buffer
/// objects registered over it; let go with them.
struct Below {
    /// The memory's first byte.
    base: u64,
    /// The objects, each its first byte and itself.
    objects: Vec<(u64, usize)>,
}

/// The buffer object of the first half of [`Below`]'s first page.
const LOW_OBJECT: usize = 0x5150_0010;

/// The buffer object after it, into the second page.
const HIGH_OBJECT: usize = 0x5150_0011;

/// The buffer object of the bench's third and fourth pages.
const WHOLE_OBJECT: usize = 0x5150_0012;

/// The objects of the split-page tests: one over the first half of the
/// first page, one from there into the second page.
const SPLIT_OBJECTS: [(u64, u64, usize); 2] =
    [(0, 0x8000, LOW_OBJECT), (0x8000, 0x1_0000, HIGH_OBJECT)];

impl Below {
    /// `pages` pages below 4 GiB with `objects` registered, each its
    /// offset, bytes and itself; none where no such memory can be had.
    fn make(pages: u64, objects: &[(u64, u64, usize)]) -> Option<Self> {
        let placement = ravana_sys::vm::Placement {
            lowest: 1 << 28,
            highest: (1 << 32) - 1,
            alignment: BLOCK,
            top_down: false,
        };
        let bytes = usize::try_from(pages * PAGE).ok()?;
        let memory = ravana_sys::vm::allocate(None, bytes, 0x20_3000, 0x04, placement).ok()?;
        let base = memory as u64;
        for &(offset, bytes, object) in objects {
            crate::memory::table::register(base + offset, bytes, object);
        }
        let objects = objects
            .iter()
            .map(|&(offset, _, object)| (base + offset, object))
            .collect();
        Some(Self { base, objects })
    }
}

impl Drop for Below {
    /// Forgets the objects and frees the memory.
    fn drop(&mut self) {
        for &(start, object) in &self.objects {
            crate::memory::table::unregister(start, object);
        }
        let at = usize::try_from(self.base).unwrap();
        unsafe { ravana_sys::vm::free(at, 0, 0x8000) }.unwrap();
    }
}

/// The words of `ranges` of `buffer`, each its first byte and bytes,
/// copied back on the card.
fn copied_back(host: &Host, buffer: &Buffer, ranges: &[(u64, u64)]) -> Vec<Vec<u64>> {
    let total: u64 = ranges.iter().map(|&(_, bytes)| bytes).sum();
    let out = factory::make(host, Kind::ReadBack, total).unwrap();
    let mut list = HostList::fresh(host).unwrap();
    let mut at = 0;
    for &(from, bytes) in ranges {
        unsafe {
            list.list().CopyBufferRegion(
                &out.resource,
                at,
                &buffer.resource,
                buffer.at + from,
                bytes,
            );
        };
        at += bytes;
    }
    assert!(list.close().is_ok());
    Run {
        sides: vec![Side {
            host: list,
            uploads: Vec::new(),
        }],
        order: vec![0],
    }
    .run(host);
    let mut at = 0;
    ranges
        .iter()
        .map(|&(_, bytes)| {
            let words = (0..bytes / 8)
                .map(|index| {
                    let place = out.cpu + usize::try_from(at + index * 8).unwrap();
                    unsafe { std::ptr::with_exposed_provenance::<u64>(place).read_volatile() }
                })
                .collect();
            at += bytes;
            words
        })
        .collect()
}

/// The card's view heap of a title heap of 16 slots, with the heap to
/// release; none where the card has none.
pub(super) fn card_heap() -> Option<(std::sync::Arc<PcHeap>, *mut c_void)> {
    let views = view_heap(16);
    let card = unsafe { heap_of(views.expose_provenance()) };
    if card.is_none() {
        release(views);
    }
    card.map(|card| (card, views))
}

/// Releases the title heap `views`, its last reference.
pub(super) fn release(views: *mut c_void) {
    let call: unsafe extern "system" fn(*mut c_void) -> u32 = unsafe { method(views, 0x10) };
    assert_eq!(unsafe { call(views) }, 0);
}

/// On the card, through the address map, with memory below 4 GiB: two
/// buffer objects meeting in the middle of a page split it, each half
/// exact and the range across them not; the card's directory holds the
/// page's entry, naming the split value with the first object's offset,
/// and its slot: two entries, the second's offset wrapping, and the
/// nibbles of the halves; the page after, the second object's and then
/// nothing, splits as well. The first object gone, the helper follows the
/// memory table: its half reads nothing, its value goes once the list
/// that bound the map has left.
#[test]
fn the_map_splits_pages_below_4_gib_on_the_card() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some((card, views)) = card_heap() else {
        return;
    };
    let Some(host) = crate::host::host() else {
        return;
    };
    let Some(below) = Below::make(2, &SPLIT_OBJECTS) else {
        drop(card);
        release(views);
        return;
    };
    let base = below.base;
    assert!(base < 1 << 32);
    let mut list = HostList::fresh(host).unwrap();
    assert!(bind(host, &mut list, &card).is_some());
    assert!(list.address.is_live());
    assert!(!exact_or_ask(base, 0x100));
    assert!(!exact_or_ask(base + 0x8000, 0x1_0000));
    pass(host);
    assert!(exact(base, 0x100));
    assert!(exact(base + 0x8000, 0x1_0000));
    assert!(!exact(base + 0x7FF0, 0x20));
    assert!(!exact(base, 2 * PAGE));
    let page = base / PAGE;
    let (value, offset) = entry_at(page).unwrap();
    let split = value & !READ_ONLY;
    assert!(split >= split_first());
    assert_eq!(offset, 0);
    let slot = ENTRIES * 8 + u64::from(split - split_first()) * SPLIT_BYTES;
    let directory = directory_buffer().unwrap();
    let words = copied_back(host, &directory, &[(page * 8, 8), (slot, SPLIT_BYTES)]);
    assert_eq!(words[0][0], u64::from(offset) << 32 | u64::from(value));
    let slot = &words[1];
    assert_eq!(slot[0], 0);
    let (low, high) = (slot[1] & 0xFFFF_FFFF, slot[2] & 0xFFFF_FFFF);
    assert_eq!(slot[1] >> 32, 0);
    assert_eq!(slot[2] >> 32, 0xFFFF_8000);
    assert!(
        slot[16..16 + 128]
            .iter()
            .all(|&nibbles| nibbles == 0x1111_1111_1111_1111)
    );
    assert!(
        slot[16 + 128..]
            .iter()
            .all(|&nibbles| nibbles == 0x2222_2222_2222_2222)
    );
    let low = u32::try_from(low).unwrap();
    let high = u32::try_from(high).unwrap();
    assert_eq!(
        named(low).map(|(copy, part)| (copy.range(), part)),
        Some(((base, 0x8000), 0))
    );
    assert_eq!(
        named(high).map(|(copy, part)| (copy.range(), part)),
        Some(((base + 0x8000, 0x1_0000), 0))
    );
    let (next, next_offset) = entry_at(page + 1).unwrap();
    assert!(next & !READ_ONLY >= split_first());
    assert_eq!(next_offset, 0x8000);
    crate::memory::table::unregister(base, LOW_OBJECT);
    drop(list);
    pass(host);
    assert!(!exact(base, 4));
    assert!(exact(base + 0x8000, 0x100));
    assert!(named(low).is_none());
    drop(below);
    pass(host);
    assert_eq!(entry_at(page), Some((0, 0)));
    drop(card);
    release(views);
}

/// On the card, through the address map: a page a program read with no
/// place, found in the fault buffer at the next frame, is placed by the
/// helper for the frames after, its whole object's copy at its offset.
#[test]
fn faults_place_pages_for_the_frames_after() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some((card, views)) = card_heap() else {
        return;
    };
    let Some(host) = crate::host::host() else {
        return;
    };
    let Some(below) = Below::make(2, &[(0, 2 * PAGE, WHOLE_OBJECT)]) else {
        drop(card);
        release(views);
        return;
    };
    let base = below.base;
    let mut list = HostList::fresh(host).unwrap();
    assert!(bind(host, &mut list, &card).is_some());
    let page = base / PAGE;
    assert_eq!(entry_at(page + 1), Some((0, 0)));
    fault(u32::try_from(page + 1).unwrap());
    crate::queue::count_present();
    pass(host);
    let (value, offset) = entry_at(page + 1).unwrap();
    assert_ne!(value & !READ_ONLY, 0);
    assert_eq!(offset, u32::try_from(PAGE).unwrap());
    assert!(exact(base + PAGE, PAGE));
    assert_eq!(entry_at(page), Some((0, 0)));
    drop(list);
    drop(below);
    pass(host);
    assert_eq!(entry_at(page + 1), Some((0, 0)));
    drop(card);
    release(views);
}

/// A raw view of `elements` words from the start of a buffer.
fn words_view(elements: u32) -> D3D12_UNORDERED_ACCESS_VIEW_DESC {
    D3D12_UNORDERED_ACCESS_VIEW_DESC {
        Format: DXGI_FORMAT_R32_TYPELESS,
        ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
        Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
            Buffer: D3D12_BUFFER_UAV {
                FirstElement: 0,
                NumElements: elements,
                StructureByteStride: 0,
                CounterOffsetInBytes: 0,
                Flags: D3D12_BUFFER_UAV_FLAG_RAW,
            },
        },
    }
}

/// On the card, with the debug layer where `RAVANA_D3D12_DEBUG=1`: over a
/// reserved buffer of 512 MiB and 64 KiB, a raw view of 2^27 words, 512
/// MiB, the most the address map makes, is taken with nothing said. The
/// figure is `D3D12_REQ_BUFFER_RESOURCE_TEXEL_COUNT_2_TO_EXP`, the largest
/// buffer view every driver must take; the layer refuses no larger one
/// that fits its buffer, raw, structured or typed alike, and a view past
/// its buffer removes the device, so none is made here.
#[test]
fn raw_views_reach_2_27_words() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let device = host.device();
    let description = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Alignment: 0,
        Width: PART + PAGE,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_UNKNOWN,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
    };
    let mut buffer: Option<ID3D12Resource> = None;
    let made = unsafe {
        device.CreateReservedResource(
            &raw const description,
            D3D12_RESOURCE_STATE_COMMON,
            None,
            &raw mut buffer,
        )
    };
    let Some(buffer) = buffer.filter(|_| made.is_ok()) else {
        return;
    };
    let shape = D3D12_DESCRIPTOR_HEAP_DESC {
        Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
        NumDescriptors: 1,
        Flags: D3D12_DESCRIPTOR_HEAP_FLAG_NONE,
        NodeMask: 0,
    };
    let heap: ID3D12DescriptorHeap =
        unsafe { device.CreateDescriptorHeap(&raw const shape) }.unwrap();
    let first = unsafe { heap.GetCPUDescriptorHandleForHeapStart() };
    let _ = crate::removal::layer_messages(device);
    let view = words_view(u32::try_from(VIEW_ELEMENTS).unwrap());
    unsafe { device.CreateUnorderedAccessView(&buffer, None, Some(&raw const view), first) };
    assert_eq!(crate::removal::layer_messages(device), None);
    assert_eq!(VIEW_ELEMENTS * 4, PART);
}

/// The median of `runs`, in nanoseconds a call of `calls`.
fn median(mut runs: Vec<f64>, calls: u32) -> f64 {
    runs.sort_by(f64::total_cmp);
    runs[runs.len() / 2] / f64::from(calls)
}

/// Nanoseconds `work` takes a call over `calls` calls, the median of five
/// runs.
pub(super) fn timed(calls: u32, mut work: impl FnMut()) -> f64 {
    let runs = (0..5)
        .map(|_| {
            let began = Instant::now();
            for _ in 0..calls {
                work();
            }
            began.elapsed().as_secs_f64() * 1e9
        })
        .collect();
    median(runs, calls)
}

/// Nanoseconds a call of `ready` with nothing named takes on each of
/// `threads` threads at once, each binding a list of its own in `heap`,
/// `calls` calls each, as before the map where `off`: the median of five
/// runs of the slowest thread's.
fn contended(host: &'static Host, heap: &std::sync::Arc<PcHeap>, threads: u32, off: bool) -> f64 {
    let calls = 200_000;
    let runs = (0..5)
        .map(|_| {
            std::thread::scope(|scope| {
                let workers: Vec<_> = (0..threads)
                    .map(|_| {
                        scope.spawn(move || {
                            OFF_TESTED.set(off);
                            let mut list = HostList::fresh(host).unwrap();
                            let nothing = ReadyInputs {
                                roots: &[],
                                written: &[],
                                constants: &[],
                                views: &[],
                                used: Use::Reads,
                                group: [0; 3],
                            };
                            let began = Instant::now();
                            for _ in 0..calls {
                                black_box(ready(host, &mut list, heap, &nothing));
                            }
                            began.elapsed().as_secs_f64() * 1e9
                        })
                    })
                    .collect();
                workers
                    .into_iter()
                    .map(|worker| worker.join().unwrap())
                    .fold(0.0, f64::max)
            })
        })
        .collect();
    median(runs, calls)
}

/// A bench of what the address map costs the processor, with `--ignored
/// --nocapture` in release, medians of five runs: a draw's readying of a
/// by-address program that names nothing, as before the map (one lock,
/// the faults looked at, the heap's run found under the lock) and through
/// the map (the run found with no lock), on one thread and on eight at
/// once; then the exactness of a range in a whole page, across two pages,
/// in a split page's half, and of one with no place.
#[test]
#[ignore = "a bench: run with --ignored --nocapture, in release"]
#[expect(clippy::print_stdout, reason = "a bench tells its numbers")]
fn address_costs() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some((card, views)) = card_heap() else {
        return;
    };
    let Some(host) = crate::host::host() else {
        return;
    };
    let mut objects = SPLIT_OBJECTS.to_vec();
    objects.push((2 * PAGE, 2 * PAGE, WHOLE_OBJECT));
    let Some(below) = Below::make(4, &objects) else {
        return;
    };
    let base = below.base;
    let calls = 1_000_000;
    let nothing = ReadyInputs {
        roots: &[],
        written: &[],
        constants: &[],
        views: &[],
        used: Use::Reads,
        group: [0; 3],
    };
    let mut list = HostList::fresh(host).unwrap();
    OFF_TESTED.set(true);
    assert!(ready(host, &mut list, &card, &nothing).is_some());
    let before = timed(calls, || {
        black_box(ready(host, &mut list, &card, &nothing));
    });
    OFF_TESTED.set(false);
    assert!(ready(host, &mut list, &card, &nothing).is_some());
    let mapped = timed(calls, || {
        black_box(ready(host, &mut list, &card, &nothing));
    });
    let bound = timed(calls, || {
        black_box(bind(host, &mut list, &card));
    });
    exact_or_ask(base, 0x8000);
    exact_or_ask(base + 0x8000, 0x1_0000);
    exact_or_ask(base + 2 * PAGE, 2 * PAGE);
    pass(host);
    let ranges = [
        ("a whole page", base + 2 * PAGE + 0x100, 0x1000),
        ("two whole pages", base + 2 * PAGE + 0x100, PAGE),
        ("across two pages", base + 0x8000, 0x1_0000),
        ("a split page's half", base + 0x100, 0x1000),
        ("no place", base + 0x10_0000_0000, 0x100),
    ];
    println!(
        "readying a draw that names nothing, ns: as before {before:.1}, through the map {mapped:.1}, its bind alone {bound:.1}"
    );
    let crowded = [true, false].map(|off| contended(host, &card, 8, off));
    println!(
        "the same on eight threads at once, ns a call on the slowest: as before {:.1}, through the map {:.1}",
        crowded[0], crowded[1]
    );
    for (name, start, bytes) in ranges {
        let cost = timed(calls, || {
            black_box(exact(black_box(start), black_box(bytes)));
        });
        println!(
            "exactness of a range, {name}: {} in {cost:.1} ns",
            exact(start, bytes)
        );
    }
    drop(list);
    drop(below);
    pass(host);
    drop(card);
    release(views);
}
