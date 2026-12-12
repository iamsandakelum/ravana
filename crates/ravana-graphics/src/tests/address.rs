//! Spec 02 3.7: title memory by address, with values of our own.

use std::ffi::c_void;
use std::sync::PoisonError;

use windows::Win32::Graphics::Direct3D12::ID3D12DescriptorHeap;
use windows::core::Interface;

use super::method;
use crate::descriptor::heap::{create, heap_of};
use crate::list::handoff::{Run, Side};
use crate::list::host::{HostList, Step};
use crate::list::upload::{self, BLOCK};
use crate::memory::address::{
    PAGE, READ_ONLY, ReadyInputs, Use, constant_addresses, entry_at, numbered, ready,
};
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

/// On the card: a stage reading title memory by address from a root view
/// into lists' upload memory gets the directory, the fault buffer and its
/// heap's run; the page the view names is given a place in the upload
/// arena's copy at its offset there, and its range asked to be brought up
/// to date; once the list has run, the copy holds what the title wrote
/// there.
#[test]
fn title_memory_by_address() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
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
        ranges: &[],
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

/// On the card: a constant buffer a table's list gives by address, 256
/// bytes of the upload arena, is readied as a call hands it over, its page
/// given a place and its bytes asked to be brought up to date; a call after
/// it on the same thread in the same frame asking nothing new binds the
/// same and asks nothing of the list.
#[test]
fn constant_buffers_of_lists_are_readied_and_quiet_calls_ask_nothing() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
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
    let start = blocks.start as u64 + 0x200;
    let mut list = HostList::fresh(host).unwrap();
    let ranges = [(start, 256)];
    let handed = ReadyInputs {
        roots: &[],
        written: &[],
        constants: &[],
        views: &[],
        ranges: &ranges,
        used: Use::Reads,
        group: [0; 3],
    };
    let given = ready(host, &mut list, &card, &handed);
    let placed = entry_at(start / PAGE).is_some_and(|(value, _)| value & !READ_ONLY != 0);
    let refreshes = |list: &HostList| -> Vec<u64> {
        list.steps()
            .iter()
            .filter_map(|step| match *step {
                Step::Refresh { from, .. } => Some(from),
                _ => None,
            })
            .collect()
    };
    let asked = refreshes(&list);
    let steps = list.steps().len();
    let quiet = ReadyInputs {
        ranges: &[],
        ..handed
    };
    let again = ready(host, &mut list, &card, &quiet);
    let after = list.steps().len();
    drop(list);
    upload::give_back(blocks);
    drop(card);
    let release: unsafe extern "system" fn(*mut c_void) -> u32 = unsafe { method(views, 0x10) };
    assert_eq!(unsafe { release(views) }, 0);
    assert!(given.is_some() && placed);
    assert!(asked.contains(&start), "{asked:x?}");
    assert_eq!(again, given);
    assert_eq!(after, steps);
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
        ranges: &[],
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
        ranges: &[],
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
