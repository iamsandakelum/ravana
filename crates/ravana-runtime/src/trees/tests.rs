//! Tests of the trees' sites against the game's executable and of the
//! multiple asked.

use super::{
    BOUNDS, BOUNDS_START, CALLS, CHECKED, GRID_IN_STORE, GROUP_CLASS, LAST, MAP_STORE, MOST,
    SCALE_SLOT, SELECTION, SELECTION_CALLER, SELECTION_SLOT, TREE_VTABLE, TYPES, multiple_of,
};

/// The address the 32-bit displacement at `field` names, for code at `at`
/// whose instruction ends at `end`.
fn named(code: &[u8], at: usize, field: usize, end: usize) -> usize {
    let displacement = i32::from_le_bytes(code[field..field + 4].try_into().unwrap());
    (at + end).wrapping_add_signed(isize::try_from(displacement).unwrap())
}

/// The code checked at `offset`.
fn checked(offset: usize) -> &'static [u8] {
    CHECKED
        .iter()
        .find(|(at, _)| *at == offset)
        .map(|(_, code)| *code)
        .unwrap()
}

/// The multiple is a whole number from 1 to 10, 1 where unset, and none
/// for any other.
#[test]
fn the_multiple_is_1_to_10() {
    assert_eq!(multiple_of(None), Some(1));
    assert_eq!(multiple_of(Some(1)), Some(1));
    assert_eq!(multiple_of(Some(MOST)), Some(10));
    assert_eq!(multiple_of(Some(0)), None);
    assert_eq!(multiple_of(Some(11)), None);
    assert_eq!(multiple_of(Some(-3)), None);
}

/// The checked code names the class made for class 12, the types' address
/// and their stride, an actor's type, a type's billboard flag, a
/// drawable's size, margin and last distance, the map store's grid, the
/// filter's job, group and count, a group's flags, the job's start and the
/// compact columns, and the per-view choice's 1.0.
#[test]
fn the_checked_code_names_the_places() {
    let maker = checked(0x32_8328);
    assert_eq!(maker[1], 12);
    assert_eq!(named(maker, 0x32_8328, 18, 22), GROUP_CLASS);
    let types = checked(0x4EF_3620);
    assert_eq!(types[5], 0xE0);
    assert_eq!(named(types, 0x4EF_3620, 12, 16), TYPES);
    let lane = checked(0xDE_1DB9);
    assert_eq!(&lane[2..4], &[0xEC, 0x00]);
    assert_eq!(&lane[25..29], &[0x80, 0x78, 0x24, 0x00]);
    let around = checked(0xDE_1DDC);
    assert_eq!(&around[5..7], &[0x28, 0x03]);
    assert_eq!(&around[21..23], &[0x34, 0x03]);
    assert_eq!(
        &checked(0x4E6_5394)[2..4],
        &u16::try_from(LAST).unwrap().to_le_bytes()
    );
    let grid = checked(0x3E5_CC37);
    assert_eq!(named(grid, 0x3E5_CC37, 3, 7), MAP_STORE + GRID_IN_STORE);
    assert_eq!(named(grid, 0x3E5_CC37, 16, 20), BOUNDS);
    assert_eq!(
        &checked(0x4F2_C0C8)[13..20],
        &[0x4C, 0x8B, 0x87, 0xE0, 0x01, 0x00, 0x00]
    );
    assert_eq!(checked(0x4F2_EB1D)[4], 0x28);
    assert_eq!(&checked(0x4F2_EDEE)[2..4], &[0xEC, 0x01]);
    assert_eq!(checked(0x4F2_EDEE)[9], 0x50);
    let caller = checked(SELECTION_CALLER);
    assert_eq!(named(caller, SELECTION_CALLER, 8, 12), 0x5FC_6ED8);
    assert_eq!(SELECTION_CALLER + caller.len(), SELECTION.site);
}

/// Where `RAVANA_GAME_DIR` names the game's folder, its executable holds
/// every call to its function, every piece of checked code, the bounds
/// writer's start and the tree drawable's vtable's two slots.
#[test]
fn the_games_executable_holds_the_trees_sites() {
    let Some(game) = crate::tests::game_executable() else {
        return;
    };
    let read = |offset: usize, len: usize| {
        crate::tests::image_bytes(&game, u32::try_from(offset).unwrap(), len).unwrap()
    };
    for call in CALLS {
        let code = read(call.site, 5);
        assert_eq!(code[0], 0xE8, "{}", call.name);
        assert_eq!(named(&code, call.site, 1, 5), call.target, "{}", call.name);
    }
    for (offset, code) in CHECKED {
        assert_eq!(read(offset, code.len()), code.to_vec(), "{offset:#x}");
    }
    assert_eq!(read(BOUNDS, BOUNDS_START.len()), BOUNDS_START.to_vec());
    for (slot, function) in [(SELECTION_SLOT, SELECTION_CALLER), (SCALE_SLOT, 0x4E6_56E0)] {
        let pointer = u64::from_le_bytes(read(TREE_VTABLE + slot, 8).try_into().unwrap());
        assert_eq!(pointer, 0x1_4000_0000 + u64::try_from(function).unwrap());
    }
}
