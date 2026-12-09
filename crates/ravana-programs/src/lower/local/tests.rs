//! The allocation idiom checked over compute programs in console waves of
//! 64 lanes: slots reserved by the first lane for a count of the wave, or
//! for a sum a whole-wave section makes, every lane taking the base plus
//! its place, hold; a count stored as data does not. With the further
//! rules a place times a size by a 24-bit multiply-add, a guarded write
//! read under its own guard and, for a group sharing a counter in LDS, a
//! reservation there hold too, also in a loop each lane leaves on its own,
//! whose masks are control. A program ruled to take local waves first,
//! its first lane elected by its lane number, takes them before its
//! first emission; under another key it does not.

use super::{Rules, check_local_idiom};
use crate::emit::ladder::Rung;
use crate::emit::switches::LadderSwitches;
use crate::encode::{int, mubuf, sop1, sopp, vgpr, vop1, vop2, vop3, vop3_three, vopc};
use crate::lower::card::{Around, DESCRIPTOR, MINUS_ONE, UAV_VIEW, descriptor, viewing};
use crate::lower::halves_tests::{looped_appends, shared};
use crate::lower::sections_tests::reduction;
use crate::lower::widen_tests::laddered_keyed;
use crate::native;
use crate::prepare::prepare;

/// The SGPR code of VCC's low dword.
const VCC_LOW: u32 = 106;

/// The SGPR code of `EXEC`'s low dword.
const EXEC_LOW: u32 = 126;

/// The SGPR code of `EXEC`'s high dword.
const EXEC_HIGH: u32 = 127;

/// The SGPR code that reads as 0.
const NULL: u32 = 125;

/// The bit of a buffer atomic's first dword that returns the old value.
const GLC: u32 = 1 << 14;

/// The SGPR the count of the wave is made in.
const COUNT: u32 = 24;

/// The SGPR the first lane's number is made in.
const FIRST_FOUND: u32 = 25;

/// The SGPR pair `EXEC` is saved in around the reservation.
const SAVED: u32 = 26;

/// The SGPR the reserved base is read into.
const BASE: u32 = 28;

/// The VGPR a thread's place among the lanes is made in.
const PLACE: u32 = 2;

/// The VGPR the reservation adds and returns through.
const RESERVED: u32 = 3;

/// The VGPR a thread's slot is made in.
const SLOT: u32 = 4;

/// The VGPR a thread stores.
const DATA: u32 = 5;

/// The VGPR an LDS reservation's address is made in.
const COUNTER: u32 = 6;

/// The VGPR a lane's number is counted in.
const LANE_NUMBER: u32 = 7;

/// The words of a compute program in console waves of 64 lanes: `total`
/// makes the count of the wave in [`COUNT`]; the first lane, found by its
/// number, adds it to the buffer's first dword and every lane takes the
/// base it returns plus its place among the lanes, at which it stores its
/// thread id; then `after`.
fn reserving(total: &[u32], after: &[u32]) -> Vec<u32> {
    let mut reservation = mubuf("buffer_atomic_add", RESERVED, 0, DESCRIPTOR, NULL, 0);
    reservation[0] |= GLC;
    reserving_by(
        total,
        (&elected_by_thread(), &reservation),
        &plain_slot(),
        after,
    )
}

/// The words making each lane's byte offset in [`SLOT`]: the base in
/// [`BASE`] plus the lane's place in [`PLACE`], four bytes a place.
fn plain_slot() -> Vec<u32> {
    vec![
        vop2("v_add_nc_u32", SLOT, BASE, PLACE),
        vop2("v_lshlrev_b32", SLOT, int(2), SLOT),
    ]
}

/// The words electing the wave's first lane by its thread id: its number
/// found, compared with each lane's thread id, `EXEC` saved and narrowed
/// to the lane.
fn elected_by_thread() -> Vec<u32> {
    vec![
        sop1("s_ff1_i32_b64", FIRST_FOUND, EXEC_LOW),
        vopc("v_cmp_eq_u32", FIRST_FOUND, 0),
        sop1("s_and_saveexec_b64", SAVED, VCC_LOW),
    ]
}

/// The words electing the wave's first lane by its lane number, which
/// `v_mbcnt` counts of the constant mask -1 into [`LANE_NUMBER`].
fn elected_by_lane() -> Vec<u32> {
    [
        vop3("v_mbcnt_lo_u32_b32", LANE_NUMBER, MINUS_ONE, int(0)).to_vec(),
        vop3(
            "v_mbcnt_hi_u32_b32",
            LANE_NUMBER,
            MINUS_ONE,
            vgpr(LANE_NUMBER),
        )
        .to_vec(),
        vec![
            sop1("s_ff1_i32_b64", FIRST_FOUND, EXEC_LOW),
            vopc("v_cmp_eq_u32", FIRST_FOUND, LANE_NUMBER),
            sop1("s_and_saveexec_b64", SAVED, VCC_LOW),
        ],
    ]
    .concat()
}

/// The words of [`reserving`] with the first lane elected by `elect` and
/// its reservation `reservation`, adding [`RESERVED`] and returning the
/// base there, and each lane's byte offset made in [`SLOT`] by `slot` from
/// the base in [`BASE`] and the lane's place in [`PLACE`].
fn reserving_by(
    total: &[u32],
    (elect, reservation): (&[u32], &[u32]),
    slot: &[u32],
    after: &[u32],
) -> Vec<u32> {
    [
        descriptor(Around::Plain),
        total.to_vec(),
        vop3("v_mbcnt_lo_u32_b32", PLACE, EXEC_LOW, int(0)).to_vec(),
        vop3("v_mbcnt_hi_u32_b32", PLACE, EXEC_HIGH, vgpr(PLACE)).to_vec(),
        vec![vop1("v_mov_b32", COUNTER, int(0))],
        elect.to_vec(),
        vec![vop1("v_mov_b32", RESERVED, COUNT)],
        reservation.to_vec(),
        vec![
            sopp("s_waitcnt", 0),
            sop1("s_mov_b64", EXEC_LOW, SAVED),
            vop1("v_readfirstlane_b32", BASE, vgpr(RESERVED)),
        ],
        slot.to_vec(),
        vec![vop1("v_mov_b32", DATA, vgpr(0))],
        mubuf("buffer_store_dword", DATA, SLOT, DESCRIPTOR, NULL, 0).to_vec(),
        after.to_vec(),
        vec![sopp("s_endpgm", 0)],
    ]
    .concat()
}

/// The program of `words` in a group of 128 threads in console waves of 64
/// lanes.
fn wide(words: &[u32]) -> native::Program {
    let mut native = viewing(words, UAV_VIEW, 128);
    native.wave64 = true;
    native
}

/// What the idiom check says of `words`, with its own rules alone.
fn checked(words: &[u32]) -> Result<(), (u32, &'static str)> {
    checked_by(words, Rules::default())
}

/// What the idiom check says of `words` with `rules`.
fn checked_by(words: &[u32], rules: Rules) -> Result<(), (u32, &'static str)> {
    let native = wide(words);
    let prepared = prepare(&native).unwrap();
    check_local_idiom(&prepared.program, &prepared.lanes, rules)
}

/// The further rules, without a counter in LDS.
const FURTHER: Rules = Rules {
    further: true,
    lds_counter: false,
};

/// Spec 11 3.14.8: a count of the wave's lanes, the first lane reserving
/// that many slots by an atomic add under a mask of itself, every lane
/// taking the base plus its place among the lanes, holds.
#[test]
fn counted_reservations_hold() {
    let total = [sop1("s_bcnt1_i32_b64", COUNT, EXEC_LOW)];
    assert_eq!(checked(&reserving(&total, &[])), Ok(()));
}

/// Spec 11 3.14.8: a sum a whole-wave section makes of each lane's plain
/// value, reserved the same way, holds: the section's sum is a total.
#[test]
fn section_sums_reserved_hold() {
    let total = [
        vec![vop2("v_and_b32", 1, int(3), 0)],
        reduction("v_add_nc_u32", 1, 0, COUNT),
    ]
    .concat();
    assert_eq!(checked(&reserving(&total, &[])), Ok(()));
}

/// Spec 11 3.14.8: the count stored as data is refused at its store.
#[test]
fn counts_stored_as_data_are_refused() {
    let total = [sop1("s_bcnt1_i32_b64", COUNT, EXEC_LOW)];
    let after = [
        vec![vop1("v_mov_b32", DATA, COUNT)],
        mubuf("buffer_store_dword", DATA, 0, DESCRIPTOR, NULL, 4).to_vec(),
    ]
    .concat();
    let refused = checked(&reserving(&total, &after)).unwrap_err();
    assert_eq!(refused.1, "a count or sum over the wave used as data");
}

/// The further rules: a place times a plain size by `v_mad_u32_u24` onto
/// the reserved base is the base, so slots so made hold; without them the
/// place is refused there.
#[test]
fn places_sized_by_a_multiply_add_hold_with_the_further_rules() {
    let total = [sop1("s_bcnt1_i32_b64", COUNT, EXEC_LOW)];
    let mut reservation = mubuf("buffer_atomic_add", RESERVED, 0, DESCRIPTOR, NULL, 0);
    reservation[0] |= GLC;
    let slot = vop3_three("v_mad_u32_u24", SLOT, vgpr(PLACE), int(4), BASE);
    let words = reserving_by(&total, (&elected_by_thread(), &reservation), &slot, &[]);
    assert_eq!(checked_by(&words, FURTHER), Ok(()));
    let refused = checked(&words).unwrap_err();
    assert_eq!(
        refused.1,
        "a lane's place in the wave used without a reserved base"
    );
}

/// The further rules: a guarded write of a plain value over a lane's
/// place, and a write over that, are plain to the store under the same
/// guard in the same block; without them the store is refused.
#[test]
fn guarded_writes_read_under_their_guard_hold_with_the_further_rules() {
    let total = [sop1("s_bcnt1_i32_b64", COUNT, EXEC_LOW)];
    let after = [
        vec![
            vopc("v_cmpx_gt_u32", int(5), 0),
            vop1("v_mov_b32", PLACE, vgpr(0)),
            vop2("v_add_nc_u32", PLACE, int(1), PLACE),
        ],
        mubuf("buffer_store_dword", PLACE, SLOT, DESCRIPTOR, NULL, 0).to_vec(),
    ]
    .concat();
    let words = reserving(&total, &after);
    assert_eq!(checked_by(&words, FURTHER), Ok(()));
    let refused = checked(&words).unwrap_err();
    assert_eq!(
        refused.1,
        "a value that depends on the wave on some paths only"
    );
}

/// For a group sharing a counter in LDS, the first lane's add with return
/// there is its reservation; without the counter it is a write of the
/// first lane's other than its reservation.
#[test]
fn reservations_on_a_counter_in_lds_hold_where_the_group_shares_one() {
    let total = [sop1("s_bcnt1_i32_b64", COUNT, EXEC_LOW)];
    let reservation = shared("ds_add_rtn_u32", RESERVED, COUNTER, RESERVED);
    let words = reserving_by(
        &total,
        (&elected_by_thread(), &reservation),
        &plain_slot(),
        &[],
    );
    let counter = Rules {
        further: true,
        lds_counter: true,
    };
    assert_eq!(checked_by(&words, counter), Ok(()));
    let refused = checked_by(&words, FURTHER).unwrap_err();
    assert_eq!(
        refused.1,
        "a write by the wave's first lane other than its reservation"
    );
}

/// The further rules: a lane's number `v_mbcnt` counts of the constant
/// mask -1 is plain, so a first lane elected by comparing its number with
/// the wave's first-lane number reserves as one elected by its thread id;
/// without them the number is a place and the election is refused.
#[test]
fn lanes_elected_by_their_number_hold_with_the_further_rules() {
    let total = [sop1("s_bcnt1_i32_b64", COUNT, EXEC_LOW)];
    let mut reservation = mubuf("buffer_atomic_add", RESERVED, 0, DESCRIPTOR, NULL, 0);
    reservation[0] |= GLC;
    let words = reserving_by(
        &total,
        (&elected_by_lane(), &reservation),
        &plain_slot(),
        &[],
    );
    assert_eq!(checked_by(&words, FURTHER), Ok(()));
    assert!(checked(&words).is_err());
}

/// A loop each lane leaves on its own, its lanes kept in a mask that each
/// round narrows and `EXEC` saved, restored and anded with it, whose rounds
/// reserve on a counter in LDS for the wave's kept lanes, as the triangle
/// collections walk their triangles: the masks are control, and the old
/// words the loop's writes keep no operand, so with the further rules and
/// the counter the idiom holds; without the counter the first lane's add
/// there is a write other than its reservation.
#[test]
fn looped_reservations_hold_with_their_masks_as_control() {
    let words = looped_appends();
    let counter = Rules {
        further: true,
        lds_counter: true,
    };
    assert_eq!(checked_by(&words, counter), Ok(()));
    let refused = checked_by(&words, FURTHER).unwrap_err();
    assert_eq!(
        refused.1,
        "a write by the wave's first lane other than its reservation"
    );
}

/// The short key of the water's tile list, ruled to take local waves
/// first.
const TILE_LIST: u64 = 0x1AA2_47ED_3653_B616;

/// A count of the wave's lanes reserved by the first lane, elected by its
/// lane number, as the water's tile list elects its: under the tile list's
/// key the ladder takes local waves before the first emission, the further
/// rules taken for it, and they lower in waves of 32; under another key it
/// does not.
#[test]
fn a_program_ruled_to_take_local_waves_first_takes_them() {
    let total = [sop1("s_bcnt1_i32_b64", COUNT, EXEC_LOW)];
    let mut reservation = mubuf("buffer_atomic_add", RESERVED, 0, DESCRIPTOR, NULL, 0);
    reservation[0] |= GLC;
    let words = reserving_by(
        &total,
        (&elected_by_lane(), &reservation),
        &plain_slot(),
        &[],
    );
    let native = wide(&words);
    let (made, rung) = laddered_keyed(&native, LadderSwitches::default(), TILE_LIST);
    assert_eq!(rung, Rung::LocalExact);
    let made = made.unwrap();
    assert!(made.finished.wave_size.is_none_or(|wave| wave <= 32));
    let (_, other) = laddered_keyed(&native, LadderSwitches::default(), 0);
    assert_ne!(other, Rung::LocalExact);
}
