//! The tables' census: records counted distinct by frame from the bits
//! their hashes set, entries read other than whole, the programs reading
//! them, and on the card a table made afresh told by where its constants
//! lie and the records it names.

use std::ffi::c_void;

use ravana_programs::native::ResourceKind;
use windows::Win32::Graphics::Direct3D12::ID3D12DescriptorHeap;
use windows::core::Interface;

use super::{
    CONSTANTS_ELSEWHERE, FRESH, LAST, MAPS, MOST, PROGRAMS, READS, Stage, TABLES_ELSEWHERE, TESTED,
    WORDS, counted, distinct, read_as_words, record_in, stage, taken,
};
use crate::descriptor::heap::{DescriptorHeap, create};
use crate::descriptor::write::constant;
use crate::draw::binder::{Fresh, Heaps};
use crate::draw::plan::{Entry, SlotPlan};
use crate::draw::run::CardHeaps;
use crate::list::host::HostList;
use crate::object::{Object, S_OK, release};

/// A table plan of `entries` in root slot 1.
fn plan(entries: Vec<Entry>) -> SlotPlan {
    SlotPlan {
        slot: 1,
        cbv: entries.iter().any(|entry| entry.kind == ResourceKind::Cbv),
        uav: false,
        highest: entries.iter().map(|entry| entry.offset).max().unwrap_or(0),
        entries,
        views: Vec::new(),
        descriptors: Vec::new(),
        given: Vec::new(),
        given_key: 0,
        listed: None,
        listed_key: 0,
        records: Vec::new(),
        images: Vec::new(),
    }
}

/// Distinct records are counted near exactly from the bits their hashes
/// set, a few to a few thousand.
#[test]
fn counts_by_bits_are_near_exact() {
    assert_eq!(distinct(0), 0);
    assert_eq!(distinct(1), 1);
    let thousand = distinct(1000);
    assert!((1000..=1001).contains(&thousand), "{thousand}");
    assert!(distinct(100_000) > 100_000 && distinct(100_000) < 101_500);
}

/// The records of a frame are counted when the next one begins, the most
/// kept, and the second's map holds both frames' records; under the card's
/// turn, as the meter's second, which takes that map, comes with presents.
#[test]
fn records_count_by_frame() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let frame = 1_u64 << 40;
    for record in 0..1000_u64 {
        record_in(record * 7919 + 1, frame);
    }
    for record in 1..=10_u64 {
        record_in(record * 7919 + 1, frame + 1);
    }
    for record in 0..5_u64 {
        record_in(record * 104_729 + 3, frame + 1);
    }
    let last = LAST.load(std::sync::atomic::Ordering::Relaxed);
    assert!((998..=1000).contains(&last), "{last}");
    assert!(MOST.load(std::sync::atomic::Ordering::Relaxed) >= last);
    let second = taken(&MAPS.second);
    assert!((1003..=1005).contains(&second), "{second}");
}

/// An entry of no known kind, or read from a dword inside a descriptor,
/// is read as words; whole views, constants and samplers are not.
#[test]
fn words_are_entries_not_read_whole() {
    let slot = plan(vec![
        Entry {
            offset: 0,
            kind: ResourceKind::Cbv,
        },
        Entry {
            offset: 8,
            kind: ResourceKind::Srv,
        },
        Entry {
            offset: 20,
            kind: ResourceKind::Srv,
        },
        Entry {
            offset: 24,
            kind: ResourceKind::Other(9),
        },
        Entry {
            offset: 36,
            kind: ResourceKind::Sampler,
        },
    ]);
    assert_eq!(read_as_words(&slot), 2);
}

/// A stage's bind is counted, and a program reading entries as words is
/// kept with them.
#[test]
fn stages_count_and_keep_word_programs() {
    let before = counted();
    stage(
        "7e57c0de00000001",
        Stage {
            fresh: 2,
            reads: 5,
            words: 3,
            ..Stage::default()
        },
    );
    let after = counted();
    assert_eq!(after[FRESH] - before[FRESH], 2);
    assert_eq!(after[READS] - before[READS], 5);
    assert_eq!(after[WORDS] - before[WORDS], 3);
    let programs = PROGRAMS.lock().unwrap();
    assert!(
        programs
            .get("7e57c0de00000001")
            .is_some_and(|&words| words >= 3)
    );
}

/// On the card, with the census taken: a table made afresh whose constant
/// buffer lies in title memory outside the fed heap is told as one with
/// constants elsewhere, its constant entry so.
#[test]
fn tables_tell_where_their_constants_lie() {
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
    let slot = plan(vec![
        Entry {
            offset: 0,
            kind: ResourceKind::Cbv,
        },
        Entry {
            offset: 8,
            kind: ResourceKind::Srv,
        },
    ]);
    let table = Fresh {
        handle: first as u64,
        count: 2,
        plan: &slot,
        selected: &[],
        stores: false,
    };
    TESTED.set(true);
    let before = counted();
    let mut list = HostList::fresh(host).unwrap();
    let mut card = CardHeaps {
        host,
        list: &mut list,
        title: [views.expose_provenance(), 0],
    };
    assert!(card.fresh(&table).is_some());
    let after = counted();
    TESTED.set(false);
    assert_eq!(after[CONSTANTS_ELSEWHERE] - before[CONSTANTS_ELSEWHERE], 1);
    assert_eq!(after[TABLES_ELSEWHERE] - before[TABLES_ELSEWHERE], 1);
    drop(list);
    assert_eq!(unsafe { release::<DescriptorHeap>(views) }, 0);
    drop(title);
}
