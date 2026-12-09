//! The buffer atomic tests, on WARP and on the card, lowered tidied and
//! untidied, the host's heap holding a raw buffer for writing at the slot
//! a descriptor table names. Every lane must store the old value an atomic
//! with `glc` returns and the dword read back after it, for each operation
//! on a dword of its own; a compare-swap that matches in alternate lanes;
//! an atomic without `glc`, which leaves the data alone; one under an
//! `EXEC` a compare narrows, which lanes outside it neither make nor see;
//! a counter every lane adds to, whose old values are each count once; and,
//! for an AMD card, a store, a barrier and a load through a view made
//! globally coherent, which read back the same.

use ravana_d3d::BufferView;

use super::card::{
    HeapView, Held, LANES, LOADED, STORED, gpus, lane_program, lanes_ran_in_heap, table_program,
    validated_with,
};
use super::options::{AmdForms, HostFacts, LowerSwitches};
use crate::encode::{int, mubuf, smem, sop1, sopp, vgpr, vop1, vop2, vopc};
use crate::native::ResourceKind;

/// The heap slot the table starts at.
const TABLE: u32 = 2;

/// The user data: the table's start in the heap, in bytes of console
/// descriptors, at user dword 6.
const USER_DATA: [u32; 8] = [0, 0, 0, 0, 0, 0, TABLE * 32, 0];

/// The SGPRs the table's address is built in.
const ADDRESS: u32 = 12;

/// The SGPRs the buffer's descriptor is loaded into.
const DESCRIPTOR: u32 = 16;

/// The VGPR a lane's byte is made in.
const BYTE: u32 = 14;

/// The code of the null scalar offset.
const NULL: u32 = 125;

/// The bit of a buffer instruction that returns the old value.
const GLC: u32 = 1 << 14;

/// The code of `EXEC`'s low dword.
const EXEC_LO: u32 = 126;

/// The SGPR `EXEC` is saved in.
const SAVED: u32 = 22;

/// What an operation makes of the old dword and the data.
type Made = fn(u32, u32) -> u32;

/// The operations: each name and what it makes.
const OPERATIONS: [(&str, Made); 10] = [
    ("buffer_atomic_add", u32::wrapping_add),
    ("buffer_atomic_sub", u32::wrapping_sub),
    ("buffer_atomic_and", |old, data| old & data),
    ("buffer_atomic_or", |old, data| old | data),
    ("buffer_atomic_xor", |old, data| old ^ data),
    ("buffer_atomic_smin", |old, data| {
        old.cast_signed().min(data.cast_signed()).cast_unsigned()
    }),
    ("buffer_atomic_smax", |old, data| {
        old.cast_signed().max(data.cast_signed()).cast_unsigned()
    }),
    ("buffer_atomic_umin", u32::min),
    ("buffer_atomic_umax", u32::max),
    ("buffer_atomic_swap", |_, data| data),
];

/// The dword a region holds for `lane` before any atomic.
const fn initial(lane: u32) -> u32 {
    lane.wrapping_mul(0x9E37_79B9) ^ 0x8000_0001
}

/// The data `lane` gives an atomic.
const fn data(lane: u32) -> u32 {
    lane.wrapping_mul(0x85EB_CA6B).rotate_left(7)
}

/// The lanes: the lane, its data, a comparand equal to its dword in even
/// lanes and not in odd ones, and 0.
fn lanes() -> Vec<[u32; 4]> {
    (0..LANES)
        .map(|lane| [lane, data(lane), initial(lane) ^ (lane & 1), 0])
        .collect()
}

/// The words loading the buffer's descriptor and making a lane's byte.
fn prologue() -> Vec<u32> {
    [
        vec![
            sop1("s_mov_b32", ADDRESS, 6),
            sop1("s_mov_b32", ADDRESS + 1, int(0)),
        ],
        smem("s_load_dwordx4", DESCRIPTOR, ADDRESS, 0).to_vec(),
        vec![vop2("v_lshlrev_b32", BYTE, int(2), LOADED)],
    ]
    .concat()
}

/// The buffer instruction `name` of VGPR `data` at the lane's byte plus
/// `offset`, returning the old value where `glc`.
fn access(name: &str, data: u32, offset: u32, glc: bool) -> [u32; 2] {
    let [head, tail] = mubuf(name, data, BYTE, DESCRIPTOR, NULL, offset);
    [if glc { head | GLC } else { head }, tail]
}

/// Checks that every lane of `body` stores what `expected` gives of its
/// lane and dwords, the buffer holding [`initial`] of each lane.
fn check(body: &[u32], expected: impl Fn(u32, [u32; 4]) -> [u32; 4]) {
    check_on(body, HostFacts::default(), expected);
}

/// As [`check`], the program lowered for `host`.
fn check_on(body: &[u32], host: HostFacts, expected: impl Fn(u32, [u32; 4]) -> [u32; 4]) {
    let initial: Vec<u32> = (0..LANES).map(initial).collect();
    let views = [HeapView {
        slot: TABLE,
        writable: true,
        held: Held::Buffer(BufferView::Raw, &initial),
    }];
    let words = lane_program(body, &[STORED], None);
    let native = table_program(&words, &[(ResourceKind::Uav, 0, 0)], false);
    let output = validated_with(&native, host, LowerSwitches::default());
    let lanes = lanes();
    for mut gpu in gpus() {
        let ran = lanes_ran_in_heap(&mut gpu, &output, &USER_DATA, (&lanes, 1), &views);
        for (got, (lane, dwords)) in ran.iter().zip((0..).zip(&lanes)) {
            assert_eq!(
                got.as_slice(),
                expected(lane, *dwords).as_slice(),
                "lane {lane}"
            );
        }
    }
}

/// Each operation with `glc` returns the dword's old value, and a load
/// after it reads what it made.
#[test]
fn atomics_return_and_make_their_values() {
    for (name, made) in OPERATIONS {
        let body = [
            prologue(),
            vec![vop1("v_mov_b32", STORED, vgpr(LOADED + 1))],
            access(name, STORED, 0, true).to_vec(),
            access("buffer_load_dword", STORED + 1, 0, true).to_vec(),
        ]
        .concat();
        check(&body, |lane, _| {
            [initial(lane), made(initial(lane), data(lane)), 0, 0]
        });
    }
}

/// A compare-swap puts the data in where the comparand matches, in even
/// lanes, and returns the old value everywhere.
#[test]
fn compare_swap_matches_in_alternate_lanes() {
    let body = [
        prologue(),
        vec![
            vop1("v_mov_b32", STORED, vgpr(LOADED + 1)),
            vop1("v_mov_b32", STORED + 1, vgpr(LOADED + 2)),
        ],
        access("buffer_atomic_cmpswap", STORED, 0, true).to_vec(),
        access("buffer_load_dword", STORED + 2, 0, true).to_vec(),
    ]
    .concat();
    check(&body, |lane, [_, data, comparand, _]| {
        let old = initial(lane);
        let made = if old == comparand { data } else { old };
        [old, comparand, made, 0]
    });
}

/// Without `glc` the data stays; under an `EXEC` narrowed to even lanes,
/// odd lanes keep their data and their dword.
#[test]
fn atomics_without_return_or_outside_the_guard() {
    let body = [
        prologue(),
        vec![
            vop1("v_mov_b32", STORED, vgpr(LOADED + 1)),
            vop1("v_mov_b32", STORED + 1, vgpr(LOADED + 1)),
        ],
        access("buffer_atomic_xor", STORED, 0, false).to_vec(),
        vec![
            vop2("v_and_b32", STORED + 3, int(1), LOADED),
            sop1("s_mov_b32", SAVED, EXEC_LO),
            vopc("v_cmpx_eq_u32", int(0), STORED + 3),
        ],
        access("buffer_atomic_add", STORED + 1, 0, true).to_vec(),
        vec![sop1("s_mov_b32", EXEC_LO, SAVED)],
        access("buffer_load_dword", STORED + 2, 0, true).to_vec(),
        vec![vop1("v_mov_b32", STORED + 3, int(0))],
    ]
    .concat();
    check(&body, |lane, [_, data, _, _]| {
        let xored = initial(lane) ^ data;
        if lane & 1 == 0 {
            [data, xored, xored.wrapping_add(data), 0]
        } else {
            [data, data, xored, 0]
        }
    });
}

/// Every lane adds 1 to one counter, first 0: the old values are each
/// count from 0 to 31 once.
#[test]
fn a_counter_every_lane_adds_to() {
    let body = [
        prologue(),
        vec![
            vop1("v_mov_b32", BYTE, int(0)),
            vop1("v_mov_b32", STORED, int(1)),
        ],
        access("buffer_atomic_add", STORED, 4 * LANES, true).to_vec(),
    ]
    .concat();
    let initial: Vec<u32> = vec![0; 2 * usize::try_from(LANES).unwrap()];
    let views = [HeapView {
        slot: TABLE,
        writable: true,
        held: Held::Buffer(BufferView::Raw, &initial),
    }];
    let words = lane_program(&body, &[STORED], None);
    let native = table_program(&words, &[(ResourceKind::Uav, 0, 0)], false);
    let output = validated_with(&native, HostFacts::default(), LowerSwitches::default());
    let lanes = lanes();
    for mut gpu in gpus() {
        let ran = lanes_ran_in_heap(&mut gpu, &output, &USER_DATA, (&lanes, 1), &views);
        let mut counts: Vec<u32> = ran.iter().map(|got| got[0]).collect();
        counts.sort_unstable();
        assert_eq!(counts, (0..LANES).collect::<Vec<_>>());
    }
}

/// On an AMD card a program that writes memory, meets its group at a
/// barrier and reads memory through the caches, no `glc` load making the
/// view coherent on every card, takes its view for writing globally
/// coherent, another program from the one any other card takes, and each
/// lane reads back after the barrier what it stored before it, on WARP and
/// the card; with the form's switch off the program is the plain one.
#[test]
fn an_amd_card_takes_views_coherent_across_a_barrier() {
    let body = [
        prologue(),
        vec![vop1("v_mov_b32", STORED, vgpr(LOADED + 1))],
        access("buffer_store_dword", STORED, 0, false).to_vec(),
        vec![sopp("s_barrier", 0)],
        access("buffer_load_dword", STORED + 1, 0, false).to_vec(),
        vec![
            vop1("v_mov_b32", STORED + 2, int(0)),
            vop1("v_mov_b32", STORED + 3, int(0)),
        ],
    ]
    .concat();
    let words = lane_program(&body, &[STORED], None);
    let native = table_program(&words, &[(ResourceKind::Uav, 0, 0)], false);
    let amd = HostFacts {
        amd: true,
        ..HostFacts::default()
    };
    let plain = validated_with(&native, HostFacts::default(), LowerSwitches::default());
    let coherent = validated_with(&native, amd, LowerSwitches::default());
    assert_ne!(coherent.finished.container, plain.finished.container);
    let left = LowerSwitches {
        amd: AmdForms::ALL.without(AmdForms::COHERENT_VIEWS),
        ..LowerSwitches::default()
    };
    let without = validated_with(&native, amd, left);
    assert_eq!(without.finished.container, plain.finished.container);
    check_on(&body, amd, |_, [_, data, _, _]| [data, data, 0, 0]);
}
