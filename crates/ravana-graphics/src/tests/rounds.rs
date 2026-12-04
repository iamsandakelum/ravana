//! Spec 05 3.23 at its plainest: rounds follow the title's own writes into
//! its placed shader-visible descriptor heaps, with values of their own.

use std::ffi::c_void;

use windows::Win32::Graphics::Direct3D12::ID3D12DescriptorHeap;
use windows::core::Interface;

use super::method;
use crate::descriptor::heap::{DescriptorHeap, create};
use crate::descriptor::record::VIEW_TAG;
use crate::descriptor::round::{Shape, round, with_records};
use crate::descriptor::write::sampler;
use crate::object::{Object, S_OK};

/// A heap of `kind` with `count` slots and `flags`, at the placement
/// address and size when they are given: the result and the heap.
pub(super) fn heap(kind: u32, count: u32, flags: u32, placement: (u64, u64)) -> (i32, *mut c_void) {
    ravana_sys::probe::install();
    let description = [
        u64::from(kind) | u64::from(count) << 32,
        u64::from(flags),
        placement.0,
        placement.1,
    ];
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
    (made, out)
}

/// Releases the object at `this` once: the references left.
pub(super) fn release(this: *mut c_void) -> u32 {
    let call: unsafe extern "system" fn(*mut c_void) -> u32 = unsafe { method(this, 0x10) };
    unsafe { call(this) }
}

/// The slots a range of memory touches are the whole ones under it, cut
/// to the mirrored slots; a range outside them touches none.
#[test]
fn finds_the_slots_a_range_touches() {
    let shape = Shape {
        start: 0x1000,
        step: 32,
        count: 100,
    };
    assert_eq!(shape.end(), 0x1000 + 3_200);
    assert_eq!(shape.slots((0x1000, 0x1040)), (0, 2));
    assert_eq!(shape.slots((0x1010, 0x1041)), (0, 3));
    assert_eq!(shape.slots((0x0, 0x9000)), (0, 100));
    assert_eq!(shape.slots((0x3000, 0x4000)), (0, 0));
    assert_eq!(shape.slots((0x1c40, 0x1c41)), (98, 99));
}

/// A slot holds a record when its first four bytes are the record tag.
#[test]
fn finds_records_in_slots() {
    let shape = Shape {
        start: 0,
        step: 16,
        count: 8,
    };
    let mut bytes = vec![0_u8; 3 * 16];
    bytes[16..20].copy_from_slice(&VIEW_TAG.to_le_bytes());
    bytes[32] = 1;
    assert_eq!(
        with_records(shape, 4, &bytes),
        vec![(4, false), (5, true), (6, false)]
    );
}

/// A point sampler clamping every way, in the PC's thirteen words.
pub(super) fn point_sampler() -> [u32; 13] {
    [0, 3, 3, 3, 0, 1, 1, 0, 0, 0, 0, 0, f32::MAX.to_bits()]
}

/// On the card: a sampler record the title copies as bytes into a placed
/// shader-visible heap with a card side shows only once a round has run,
/// and shows nothing again once the bytes are cleared and a round has
/// run; a heap in Ravana's own memory is left to the title's calls.
#[test]
fn rounds_follow_raw_writes() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let (made, scratch) = heap(1, 4, 0, (0, 0));
    assert_eq!(made, S_OK);
    let source = unsafe { Object::<DescriptorHeap>::state(scratch) }.start();
    let words = point_sampler();
    unsafe { sampler(std::ptr::null_mut(), &raw const words, source) };
    let mut memory = vec![0_u64; 16 * 2];
    let at = memory.as_mut_ptr().expose_provenance();
    let (made, placed) = heap(1, 16, 1, (at as u64, 16 * 16));
    assert_eq!(made, S_OK);
    let title = unsafe { Object::<DescriptorHeap>::state(placed) };
    assert!(title.placed());
    let Some(card) = title.card_side() else {
        panic!("no card side of a placed sampler heap");
    };
    let slot = at + 5 * 16;
    let copy = |to: usize| unsafe {
        std::ptr::copy_nonoverlapping(
            std::ptr::with_exposed_provenance::<u8>(source),
            std::ptr::with_exposed_provenance_mut::<u8>(to),
            16,
        );
    };
    copy(slot);
    assert!(!card.shows(5));
    round(host);
    assert!(card.shows(5));
    assert!(!card.shows(4));
    unsafe { std::ptr::write_bytes(std::ptr::with_exposed_provenance_mut::<u8>(slot), 0, 16) };
    round(host);
    assert!(!card.shows(5));
    let (made, own) = heap(1, 16, 1, (0, 0));
    assert_eq!(made, S_OK);
    let unplaced = unsafe { Object::<DescriptorHeap>::state(own) };
    assert!(!unplaced.placed());
    let Some(own_card) = unplaced.card_side() else {
        panic!("no card side of a sampler heap");
    };
    copy(unplaced.start() + 2 * 16);
    round(host);
    assert!(!own_card.shows(2));
    assert_eq!((release(scratch), release(placed), release(own)), (0, 0, 0));
    drop(memory);
}
