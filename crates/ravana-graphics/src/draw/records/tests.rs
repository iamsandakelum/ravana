//! Buffers read through their records: the words the translator and the
//! draws share agree; the entries a bind reads by address are walked in
//! order and keyed apart; buffers and textures read through records are
//! met in one order; the fed heap's words.

use ravana_programs::emit::binding::{
    self, BY_ADDRESS, BY_HANDLE, DESCRIPTOR_BYTE, DIRECTORY_PAGES, FED_START_SHIFT, IMAGE_SLOT,
    KIND_BYTE, NOT_EXACT, SPLIT_ENTRIES, SPLIT_SLOT_BYTES, SUB_PAGE_SHIFT, SUB_PAGES,
    VIEW_DESCRIPTOR_BYTES,
};

use super::{Given, fed_words, read_through};
use crate::descriptor::heap_image::{IMAGE_REGISTER, SLOT};
use crate::descriptor::record::{KIND_DWORD, Kind, MAGIC, kind_word};
use crate::draw::plan::TablePlan;
use crate::memory::address::{self, ENTRIES, FED_VALUE, PAGE, PART, SPLIT_BYTES, SUB_PAGE};

/// What the translator reads and what Ravana writes agree: the kind words'
/// mark and kinds; the kind word and the descriptor's places in a slot of
/// 32 bytes; a split page's slot of 2,176 bytes, its 16 entries then a
/// nibble for each 16-byte sub-page; the fed heap's value 1; a directory of
/// 2^21 pages; the image at t246; the run's first split value; and a fed
/// heap's start counted in 256 bytes.
#[test]
fn the_shared_words_agree() {
    assert_eq!(BY_ADDRESS, kind_word(Kind::ByAddress, 0));
    assert_eq!(BY_HANDLE, kind_word(Kind::ByHandle, 0));
    assert_eq!(NOT_EXACT, kind_word(Kind::Inexact, 0));
    assert_eq!(BY_ADDRESS >> 24, MAGIC);
    assert_eq!(BY_ADDRESS >> 20 & 0xF, Kind::ByAddress as u32);
    assert_eq!(NOT_EXACT >> 20 & 0xF, Kind::Inexact as u32);
    assert_eq!(KIND_BYTE as usize, KIND_DWORD * 4);
    assert_eq!(DESCRIPTOR_BYTE as usize, (KIND_DWORD + 1) * 4);
    assert_eq!(u64::from(VIEW_DESCRIPTOR_BYTES), SLOT);
    assert_eq!(SPLIT_BYTES, 2176);
    assert_eq!(u64::from(SPLIT_SLOT_BYTES), SPLIT_BYTES);
    assert_eq!(1 << SUB_PAGE_SHIFT, SUB_PAGE);
    assert_eq!(u64::from(SUB_PAGES), PAGE / SUB_PAGE);
    assert_eq!(
        u64::from(SPLIT_ENTRIES) * 8 + u64::from(SUB_PAGES) / 2,
        SPLIT_BYTES
    );
    assert_eq!(binding::FED_VALUE, FED_VALUE);
    assert_eq!(FED_VALUE, 1);
    assert_eq!(u64::from(DIRECTORY_PAGES), ENTRIES);
    assert_eq!(ENTRIES, 1 << 21);
    assert_eq!(IMAGE_SLOT, IMAGE_REGISTER);
    assert_eq!(IMAGE_SLOT, 246);
    assert_eq!(
        binding::split_first(address::run_slots()),
        address::split_first()
    );
    assert_eq!(FED_START_SHIFT, 8);
}

/// A walk answers each entry asked in ascending order, skipping those
/// passed; the entries' key is 0 for none and tells sets apart.
#[test]
fn walks_and_keys_the_entries_given() {
    let mut given = Given::default();
    for number in [2, 5, 9] {
        given.0.push(number);
    }
    let mut walk = given.walk();
    let asked: Vec<bool> = [0, 2, 3, 5, 6, 9, 10]
        .map(|number| walk.at(number))
        .to_vec();
    assert_eq!(asked, [false, true, false, true, false, true, false]);
    let mut late = given.walk();
    assert!(late.at(9) && !late.at(12));
    assert_eq!(Given::default().key(), 0);
    let mut other = Given::default();
    for number in [2, 5] {
        other.0.push(number);
    }
    assert_ne!(given.key(), 0);
    assert_ne!(given.key(), other.key());
}

/// The descriptors a plan reads through records come by number, buffers'
/// and textures' merged, a descriptor read both ways as a buffer's first;
/// the texture entries given are asked of by number.
#[test]
fn meets_buffers_and_textures_in_one_order() {
    let bindings: Vec<ravana_programs::native::Binding> = (0..8)
        .map(|number| ravana_programs::native::Binding {
            kind: ravana_programs::native::ResourceKind::Srv,
            root: ravana_programs::native::RootKind::Table,
            table_offset: 8 * number,
            lower_bound: 0,
            stride: 32,
            descriptor_dwords: 8,
            user_data: 0,
            slot: 1,
        })
        .collect();
    let plan = TablePlan::of(&bindings, &[])
        .records(&[(1, 4), (1, 0), (1, 6)])
        .images(&[(1, 5), (1, 1), (1, 6), (2, 3)])
        .slots
        .swap_remove(0);
    let met: Vec<(u32, bool)> = read_through(&plan).collect();
    assert_eq!(
        met,
        [
            (0, false),
            (1, true),
            (4, false),
            (5, true),
            (6, false),
            (6, true)
        ]
    );
    let mut given = Given::default();
    for number in [1, 4, 5] {
        given.0.push(number);
    }
    for number in [1, 5] {
        given.1.push(number);
    }
    assert!(given.has_image(5) && !given.has_image(4));
    assert_eq!(given.images(), [1, 5]);
}

/// The fed heap's words: its start in 256 bytes and its bytes, at most 512
/// MiB; none where it is not placed or starts off 256 bytes or past 2^40.
#[test]
fn counts_the_fed_heap_in_its_words() {
    assert_eq!(fed_words(None), (0, 0));
    assert_eq!(
        fed_words(Some((0xE000_0000, 193_986_560))),
        (0x00E0_0000, 193_986_560)
    );
    assert_eq!(
        fed_words(Some((0x1_0000, 2 * PART))),
        (0x100, u32::try_from(PART).unwrap())
    );
    assert_eq!(fed_words(Some((0xE000_0010, 4096))), (0, 0));
    assert_eq!(fed_words(Some((1 << 40, 4096))), (0, 0));
}
