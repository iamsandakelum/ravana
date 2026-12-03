//! The shuffle tests, on hosts whose waves have 32 lanes, the card here.
//! Every lane must store what `v_permlane16_b32` and `v_permlanex16_b32`
//! give for each selector, with and without fetch-inactive and bound
//! control, and what DPP moves and sums give for each row pattern and for
//! groups of eight, with row and bank masks; all under `EXEC` masks a
//! compare narrows, against a model of the ISA.

use super::card::{
    LANES, LOADED, STORED, UAV_VIEW, gpus_of_wave, lane_program, lanes_ran, lowered, validated,
    viewing,
};
use crate::encode::{DPP, LITERAL, int, sop1, vgpr, vop1, vop2, vop3_three, vopc};

/// The code of `EXEC`'s low dword.
const EXEC_LO: u32 = 126;

/// The SGPR `EXEC` is saved in.
const SAVED: u32 = 22;

/// The first SGPR of the selector pairs.
const SELECTED: u32 = 24;

/// The VGPR of the lane's value.
const VALUE: u32 = LOADED;

/// The VGPR of the lane's flag: 1 where `EXEC` holds the lane.
const FLAG: u32 = LOADED + 1;

/// The VGPR of the value a destination holds before.
const OLD: u32 = LOADED + 3;

/// The second block of VGPRs stored.
const SECOND: u32 = STORED + 4;

/// The fourth block of VGPRs stored.
const FOURTH: u32 = STORED + 12;

/// The selector pairs, low and high: in order, reversed, the first lane,
/// the last, and a scramble.
const SELECTORS: [(u32, u32); 5] = [
    (0x7654_3210, 0xFEDC_BA98),
    (0x89AB_CDEF, 0x0123_4567),
    (0, 0),
    (u32::MAX, u32::MAX),
    (0xF10E_2D3C, 0x4B5A_6978),
];

/// The `EXEC` masks: every lane, alternate lanes, the upper row, the first
/// lane, and none.
const MASKS: [u32; 5] = [u32::MAX, 0x5555_5555, 0xFFFF_0000, 1, 0];

/// The source field of an eight-lane shuffle, and of one that fetches
/// inactive lanes.
const DPP8: [u32; 2] = [0xE9, 0xEA];

/// The lanes for `EXEC` mask `mask`: a value, the lane's bit of the mask,
/// 0, and the destinations' old value.
fn lanes(mask: u32) -> Vec<[u32; 4]> {
    (0..LANES)
        .map(|lane| [1000 + 7 * lane, (mask >> lane) & 1, 0, 0xDEAD_0000 | lane])
        .collect()
}

/// The words narrowing `EXEC` to the lanes whose flag is set, `EXEC`
/// saved first.
fn narrowed() -> Vec<u32> {
    vec![
        sop1("s_mov_b32", SAVED, EXEC_LO),
        vopc("v_cmpx_ne_u32", int(0), FLAG),
    ]
}

/// The word giving `EXEC` back.
fn restored() -> u32 {
    sop1("s_mov_b32", EXEC_LO, SAVED)
}

/// The words setting VGPRs `registers` to the old value.
fn old(registers: std::ops::Range<u32>) -> Vec<u32> {
    registers
        .map(|register| vop1("v_mov_b32", register, vgpr(OLD)))
        .collect()
}

/// Runs the lane program of `body` storing `blocks` blocks of four from
/// [`STORED`] under each `EXEC` mask, and checks what `expected` gives of
/// the lanes and the lane.
fn check(body: &[u32], blocks: u32, expected: impl Fn(&[[u32; 4]], usize) -> Vec<u32>) {
    let stored: Vec<u32> = (0..blocks).map(|block| STORED + 4 * block).collect();
    let words = lane_program(body, &stored, None);
    let output = validated(&viewing(&words, UAV_VIEW, LANES));
    for mut gpu in gpus_of_wave(LANES) {
        for mask in MASKS {
            let lanes = lanes(mask);
            let ran = lanes_ran(&mut gpu, &output, [0; 4], &lanes, stored.len());
            for (lane, got) in ran.iter().enumerate() {
                let want = expected(&lanes, lane);
                assert_eq!(got, &want, "EXEC {mask:#010x}, lane {lane}");
            }
        }
    }
}

/// What a permlane gives lane `lane` of `lanes`: the old value where the
/// lane is inactive; else the value of the lane nibble (lane mod 16) of
/// the selector picks in its row, or the other row where `crossed`, where
/// inactive lanes are fetched or that lane is active; else 0 with bound
/// control, else the old value.
fn permlane(
    lanes: &[[u32; 4]],
    lane: usize,
    (low, high): (u32, u32),
    [crossed, fetch_inactive, bound]: [bool; 3],
) -> u32 {
    let [_, flag, _, old] = lanes[lane];
    if flag == 0 {
        return old;
    }
    let selector = u64::from(low) | (u64::from(high) << 32);
    let pick = usize::try_from((selector >> (4 * (lane % 16))) & 15).unwrap();
    let row = (lane & !15) ^ if crossed { 16 } else { 0 };
    let source = lanes[row | pick];
    if fetch_inactive || source[1] != 0 {
        source[0]
    } else if bound {
        0
    } else {
        old
    }
}

/// Permlanes of each form, fetching inactive lanes or not, with bound
/// control or not, for every selector under every mask; a fetch of
/// inactive lanes also sets the destination's half select, as the
/// console's code does, which a 32-bit result ignores.
#[test]
fn permlanes_read_the_lanes_selectors_pick() {
    for crossed in [false, true] {
        for fetch_inactive in [false, true] {
            for bound in [false, true] {
                let name = if crossed {
                    "v_permlanex16_b32"
                } else {
                    "v_permlane16_b32"
                };
                let flags = ((u32::from(fetch_inactive) * 0b1001) | (u32::from(bound) << 1)) << 11;
                let mut body = old(STORED + 4..STORED + 8);
                for (index, (low, high)) in (0..).zip(SELECTORS) {
                    body.extend([
                        sop1("s_mov_b32", SELECTED + 2 * index, LITERAL),
                        low,
                        sop1("s_mov_b32", SELECTED + 2 * index + 1, LITERAL),
                        high,
                    ]);
                }
                body.extend(narrowed());
                for index in 0..5 {
                    let [head, tail] = vop3_three(
                        name,
                        STORED + index,
                        vgpr(VALUE),
                        SELECTED + 2 * index,
                        SELECTED + 2 * index + 1,
                    );
                    body.extend([head | flags, tail]);
                }
                body.push(restored());
                check(&body, 2, |lanes, lane| {
                    let mut stored: Vec<u32> = SELECTORS
                        .iter()
                        .map(|&pair| permlane(lanes, lane, pair, [crossed, fetch_inactive, bound]))
                        .collect();
                    stored.extend([lanes[lane][3]; 3]);
                    stored
                });
            }
        }
    }
}

/// A DPP shuffle of rows: its control, whether it fetches inactive lanes,
/// bound control, and its row and bank masks.
#[derive(Debug, Clone, Copy)]
struct Rows {
    /// The control.
    ctrl: u32,
    /// Whether inactive lanes are read.
    fetch_inactive: bool,
    /// Whether an invalid read gives 0.
    bound: bool,
    /// The rows written.
    row_mask: u32,
    /// The banks written.
    bank_mask: u32,
}

impl Rows {
    /// A shuffle of control `ctrl`, bound when `bound`, writing every lane.
    const fn of(ctrl: u32, bound: bool) -> Self {
        Self {
            ctrl,
            fetch_inactive: false,
            bound,
            row_mask: 0xF,
            bank_mask: 0xF,
        }
    }

    /// The DPP dword of source VGPR `source`.
    fn word(self, source: u32) -> u32 {
        source
            | (self.ctrl << 8)
            | (u32::from(self.fetch_inactive) << 18)
            | (u32::from(self.bound) << 19)
            | (self.bank_mask << 24)
            | (self.row_mask << 28)
    }

    /// The lane `lane` reads, if it is in bounds.
    fn source(self, lane: usize) -> Option<usize> {
        let ctrl = usize::try_from(self.ctrl).unwrap();
        let (row, position, count) = (lane & !15, lane & 15, ctrl & 15);
        match ctrl {
            0x000..=0x0FF => Some((lane & !3) | ((ctrl >> (2 * (lane & 3))) & 3)),
            0x101..=0x10F => (position + count < 16).then_some(lane + count),
            0x111..=0x11F => (position >= count).then(|| lane - count),
            0x121..=0x12F => Some(row | (position.wrapping_sub(count) & 15)),
            0x140 => Some(lane ^ 15),
            0x141 => Some(lane ^ 7),
            0x150..=0x15F => Some(row | count),
            0x160..=0x16F => Some(lane ^ count),
            _ => None,
        }
    }

    /// The value lane `lane` of `lanes` reads, or none where it does not
    /// write.
    fn read(self, lanes: &[[u32; 4]], lane: usize) -> Option<u32> {
        let rows = (self.row_mask >> (lane >> 4)) & 1 == 1;
        let banks = (self.bank_mask >> ((lane >> 2) & 3)) & 1 == 1;
        if !(rows && banks) {
            return None;
        }
        let readable = self
            .source(lane)
            .filter(|&source| self.fetch_inactive || lanes[source][1] != 0);
        match readable {
            Some(source) => Some(lanes[source][0]),
            None if self.bound => Some(0),
            None => None,
        }
    }
}

/// The DPP moves, in order: a quad permutation, shifts left bound and
/// right unbound, a rotation, both mirrors, a lane shared by the row, a
/// masked index, a shift writing the first row's alternate banks only, and
/// a rotation fetching inactive lanes.
const MOVES: [Rows; 10] = [
    Rows::of(0x1B, false),
    Rows::of(0x101, true),
    Rows::of(0x113, false),
    Rows::of(0x125, false),
    Rows::of(0x140, false),
    Rows::of(0x141, false),
    Rows::of(0x157, false),
    Rows::of(0x165, false),
    Rows {
        row_mask: 0x1,
        bank_mask: 0x5,
        ..Rows::of(0x102, true)
    },
    Rows {
        fetch_inactive: true,
        ..Rows::of(0x123, false)
    },
];

/// The eight-lane selects reversing each group of eight.
const REVERSED: u32 = 0o0123_4567;

/// DPP moves of each row pattern, a sum of a lane's value and its row
/// neighbour's, and eight-lane reversals with and without fetching
/// inactive lanes, under every mask.
#[test]
fn dpp_shuffles_read_their_patterns() {
    let first = STORED;
    let mut body = old(SECOND..FOURTH + 4);
    body.extend(narrowed());
    for (register, rows) in (first..).zip(MOVES) {
        body.extend([vop1("v_mov_b32", register, DPP), rows.word(VALUE)]);
    }
    let sum = first + 10;
    body.extend([
        vop2("v_add_nc_u32", sum, DPP, VALUE),
        Rows::of(0x111, true).word(VALUE),
    ]);
    for (register, source) in [(sum + 1, DPP8[0]), (sum + 2, DPP8[1])] {
        body.extend([vop1("v_mov_b32", register, source), VALUE | (REVERSED << 8)]);
    }
    body.push(restored());
    check(&body, 4, |lanes, lane| {
        let [value, flag, _, old] = lanes[lane];
        let active = flag != 0;
        let mut stored: Vec<u32> = MOVES
            .iter()
            .map(|rows| rows.read(lanes, lane).filter(|_| active).unwrap_or(old))
            .collect();
        let summed = Rows::of(0x111, true)
            .read(lanes, lane)
            .map(|read| read + value);
        stored.push(summed.filter(|_| active).unwrap_or(old));
        let source = (lane & !7) | (7 - (lane & 7));
        for fetch_inactive in [false, true] {
            let read = if fetch_inactive || lanes[source][1] != 0 {
                lanes[source][0]
            } else {
                0
            };
            stored.push(if active { read } else { old });
        }
        stored.extend([old; 3]);
        stored
    });
}

/// What shuffles refuse, by reason: a DPP pattern of 64-lane waves, a DPP
/// compare whose mask a select reads, and a permlane with a source
/// modifier.
#[test]
fn refuses_shuffles_it_cannot_take() {
    let [head, tail] = vop3_three(
        "v_permlane16_b32",
        STORED,
        vgpr(VALUE),
        SELECTED,
        SELECTED + 1,
    );
    let cases = [
        (
            vec![
                vop1("v_mov_b32", STORED, DPP),
                Rows::of(0x142, false).word(VALUE),
            ],
            "a DPP lane pattern",
        ),
        (
            vec![
                vopc("v_cmp_eq_u32", DPP, VALUE),
                Rows::of(0x1B, false).word(VALUE),
                vop2("v_cndmask_b32", STORED, int(0), VALUE),
            ],
            "a DPP compare",
        ),
        (vec![head, tail | (1 << 29)], "a permlane with modifiers"),
    ];
    for (body, reason) in cases {
        let words = lane_program(&body, &[STORED], None);
        let refusal = lowered(&viewing(&words, UAV_VIEW, LANES), false).unwrap_err();
        assert_eq!(refusal.reason, reason);
    }
}
