//! The allocation idiom checked over compute programs in console waves of
//! 64 lanes: slots reserved by the first lane for a count of the wave, or
//! for a sum a whole-wave section makes, every lane taking the base plus
//! its place, hold; a count stored as data does not.

use super::check_local_idiom;
use crate::encode::{int, mubuf, sop1, sopp, vgpr, vop1, vop2, vop3, vopc};
use crate::lower::card::{Around, DESCRIPTOR, UAV_VIEW, descriptor, viewing};
use crate::lower::sections_tests::reduction;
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

/// The words of a compute program in console waves of 64 lanes: `total`
/// makes the count of the wave in [`COUNT`]; the first lane, found by its
/// number, adds it to the buffer's first dword and every lane takes the
/// base it returns plus its place among the lanes, at which it stores its
/// thread id; then `after`.
fn reserving(total: &[u32], after: &[u32]) -> Vec<u32> {
    let mut reservation = mubuf("buffer_atomic_add", RESERVED, 0, DESCRIPTOR, NULL, 0);
    reservation[0] |= GLC;
    [
        descriptor(Around::Plain),
        total.to_vec(),
        vop3("v_mbcnt_lo_u32_b32", PLACE, EXEC_LOW, int(0)).to_vec(),
        vop3("v_mbcnt_hi_u32_b32", PLACE, EXEC_HIGH, vgpr(PLACE)).to_vec(),
        vec![
            sop1("s_ff1_i32_b64", FIRST_FOUND, EXEC_LOW),
            vopc("v_cmp_eq_u32", FIRST_FOUND, 0),
            sop1("s_and_saveexec_b64", SAVED, VCC_LOW),
            vop1("v_mov_b32", RESERVED, COUNT),
        ],
        reservation.to_vec(),
        vec![
            sopp("s_waitcnt", 0),
            sop1("s_mov_b64", EXEC_LOW, SAVED),
            vop1("v_readfirstlane_b32", BASE, vgpr(RESERVED)),
            vop2("v_add_nc_u32", SLOT, BASE, PLACE),
            vop2("v_lshlrev_b32", SLOT, int(2), SLOT),
            vop1("v_mov_b32", DATA, vgpr(0)),
        ],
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

/// What the idiom check says of `words`.
fn checked(words: &[u32]) -> Result<(), (u32, &'static str)> {
    let native = wide(words);
    let prepared = prepare(&native).unwrap();
    check_local_idiom(&prepared.program, &prepared.lanes)
}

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
