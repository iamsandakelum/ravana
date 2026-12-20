//! Tests of the census of the tables' entries.

use std::ffi::c_void;

use ravana_programs::native::ResourceKind;
use windows::Win32::Graphics::Direct3D12::ID3D12DescriptorHeap;
use windows::core::Interface;

use super::{
    CHANGED, COUNTED, FIRST, KINDS, Kind, LISTS_MADE, MADE, MEMORY, MEMORY_ONLY, NAMES, READ, SAME,
    TABLES, by_name, changes, counted, index_of,
};
use crate::descriptor::heap::{DescriptorHeap, create};
use crate::descriptor::view::Shown;
use crate::descriptor::write::constant;
use crate::draw::binder::{Fresh, Heaps};
use crate::draw::plan::{Entry, SlotPlan};
use crate::draw::run::CardHeaps;
use crate::list::host::HostList;
use crate::object::{Object, S_OK, release};

/// Every kind has a name and a place of its own.
#[test]
fn every_kind_is_counted_apart() {
    assert_eq!(KINDS.len(), NAMES.len());
    for (place, &kind) in KINDS.iter().enumerate() {
        assert_eq!(index_of(kind), place);
    }
}

/// A list made with no list before at its slot counts as first; one whose
/// read entries all stand as before as the same; one changing only a
/// constant as changing memory only, its changed entry counted by kind;
/// one changing a texture as neither; entries the program does not read
/// count for nothing.
#[test]
fn lists_made_are_told_by_what_changed() {
    let texture = Kind::View(Shown::Texture);
    let constant = Kind::View(Shown::Constant);
    let kinds = [texture, constant, texture];
    let reads = |entry: u32| entry < 2;
    let mut counts = [0_u64; COUNTED];
    changes(&mut counts, (&[1, 2, 3], &kinds), (None, &reads));
    assert_eq!((counts[LISTS_MADE], counts[FIRST]), (1, 1));
    let last = vec![1, 2, 3];
    let mut counts = [0_u64; COUNTED];
    changes(&mut counts, (&[1, 2, 9], &kinds), (Some(&last), &reads));
    assert_eq!(counts[SAME], 1);
    let mut counts = [0_u64; COUNTED];
    changes(&mut counts, (&[1, 7, 3], &kinds), (Some(&last), &reads));
    assert_eq!(counts[MEMORY_ONLY], 1);
    assert_eq!(counts[CHANGED + index_of(constant)], 1);
    let mut counts = [0_u64; COUNTED];
    changes(&mut counts, (&[5, 7, 3], &kinds), (Some(&last), &reads));
    assert_eq!((counts[SAME], counts[MEMORY_ONLY]), (0, 0));
    assert_eq!(counts[CHANGED + index_of(texture)], 1);
}

/// The line's counts by name leave out those at 0 and give the rest a
/// frame.
#[test]
fn counts_are_told_by_name_a_frame() {
    let mut counts = [0_u64; COUNTED];
    counts[CHANGED] = 30;
    counts[CHANGED + 4] = 15;
    assert_eq!(
        by_name(&counts, CHANGED, &NAMES, 30.0),
        "null 1.0 constant 0.5"
    );
}

/// On the card, with the census taken: a table of a constant buffer in
/// title memory outside the fed heap and an empty slot, read through a
/// list twice on one list, has both entries read counted each time by
/// kind, the constant's memory told as lying in neither the fed heap nor a
/// buffer object, and its list counted made once, the first at its root
/// slot.
#[test]
fn entries_read_through_lists_are_told_by_kind() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let description = [16_u64 << 32, 1, 0, 0];
    let mut views: *mut c_void = std::ptr::null_mut();
    let id = ID3D12DescriptorHeap::IID;
    let made = unsafe {
        create(
            std::ptr::null_mut(),
            description.as_ptr().cast(),
            &raw const id,
            &raw mut views,
        )
    };
    assert_eq!(made, S_OK);
    let Some(host) = crate::host::host() else {
        assert_eq!(unsafe { release::<DescriptorHeap>(views) }, 0);
        return;
    };
    let state = unsafe { Object::<DescriptorHeap>::state(views) };
    let title = vec![0_u8; 1024];
    let start = title.as_ptr().expose_provenance() as u64 + 16;
    let words = [
        u32::try_from(start & 0xFFFF_FFFF).unwrap(),
        u32::try_from(start >> 32).unwrap(),
        256,
        0,
    ];
    let first = state.handle(2).unwrap();
    unsafe { constant(std::ptr::null_mut(), &raw const words, first) };
    let entries = vec![
        Entry {
            offset: 0,
            kind: ResourceKind::Cbv,
        },
        Entry {
            offset: 8,
            kind: ResourceKind::Srv,
        },
    ];
    let slot = SlotPlan {
        slot: 1,
        cbv: true,
        uav: false,
        highest: 8,
        entries,
        views: Vec::new(),
        descriptors: vec![(0, 0), (1, 1)],
        given: Vec::new(),
        given_key: 0,
        listed: None,
        listed_key: 0,
        records: Vec::new(),
        images: Vec::new(),
    };
    let table = Fresh {
        handle: first as u64,
        count: 2,
        plan: &slot,
        selected: &[],
        stores: false,
    };
    crate::draw::census::TESTED.set(true);
    let before = counted();
    let mut list = HostList::fresh(host).unwrap();
    let mut card = CardHeaps {
        host,
        list: &mut list,
        title: [views.expose_provenance(), 0],
    };
    assert!(card.list(&table).is_some());
    assert!(card.list(&table).is_some());
    let after = counted();
    crate::draw::census::TESTED.set(false);
    let grew = |at: usize| after[at] - before[at];
    let constant = index_of(Kind::View(Shown::Constant));
    assert_eq!(
        (grew(READ + constant), grew(READ + index_of(Kind::Null))),
        (2, 2)
    );
    assert_eq!(
        [
            grew(MEMORY),
            grew(MEMORY + 1),
            grew(MEMORY + 2) + grew(MEMORY + 3)
        ],
        [0, 0, 2]
    );
    assert_eq!((TABLES..TABLES + 4).map(grew).sum::<u64>(), 2);
    assert_eq!((grew(LISTS_MADE), grew(FIRST)), (1, 1));
    assert_eq!(grew(MADE + constant), 1);
    drop(list);
    assert_eq!(unsafe { release::<DescriptorHeap>(views) }, 0);
    drop(title);
}
