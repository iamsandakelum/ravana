//! The vector ALU's tests: every integer operation gives what a model of
//! the ISA gives, folded when a lane's dwords are constants, and on WARP
//! and on the card in every lane of a group from dwords each lane loads
//! through a root view and stores back through it. They cover the short
//! and long encodings, SDWA, carries and selects by the masks carries
//! make, 64-bit results, relative moves, swaps, a parked scalar taken
//! back and writes under a guard; the three-source extremes over every
//! triple of the dwords at each sign's edges; and the scalar cases the
//! card must run: quad masks, a field of a whole dword and SCC across a
//! branch to its own fall-through. What the lowering does not take
//! refuses a store of what it would have written, by name.

use ravana_d3d::Gpu;

use super::card::{
    LANES, LOADED, MINUS_ONE, STORED, UAV_VIEW, gpus, gpus_of_wave, lane_program, lanes_ran,
    lowered, lowered_with, validated, viewing,
};
use super::checks::{INTEGER_MODIFIERS, INTEGER_RESULT};
use super::options::{HostFacts, LowerSwitches};
use super::tests::{constant_in, walked_on};
use crate::emit::switches::lower_switches;
use crate::encode::{
    LITERAL, Random, SDWA, find, int, sdwa, sop1, sop2, sopc, sopp, vgpr, vop1, vop2, vop3,
    vop3_carry, vop3_three, vop3p, vopc,
};
use crate::isa::Encoding;
use crate::isa::effects::Register;

/// The lanes whose dwords a case is folded on.
const FOLDED: usize = 12;

/// The VGPRs a program has.
const VGPRS: u32 = 24;

/// The first VGPR an indexed case fills.
const INDEXED: u32 = 10;

/// The SGPR a carry mask goes to; another goes two above it.
const CARRY: u32 = 20;

/// The SGPR code of `vcc_lo`.
const VCC_LO: u32 = 106;

/// The SGPR code of `exec_lo`.
const EXEC_LO: u32 = 126;

/// The SGPR code of M0.
const M0: u32 = 124;

/// The SDWA selection of the whole dword.
const DWORD: u32 = 6;

/// The SDWA destination fill extending the field's sign.
const SEXT: u32 = 1;

/// The SDWA destination fill keeping the register's other bits.
const PRESERVE: u32 = 2;

/// The bits of a 24-bit factor.
const LOW_24: u32 = 0xFF_FFFF;

/// The table's integer operations of one dword that fold.
const TABLE: &[&str] = &[
    "v_mov_b32",
    "v_not_b32",
    "v_bfrev_b32",
    "v_ffbl_b32",
    "v_ffbh_u32",
    "v_ffbh_i32",
    "v_and_b32",
    "v_or_b32",
    "v_xor_b32",
    "v_xnor_b32",
    "v_add_nc_u32",
    "v_sub_nc_u32",
    "v_subrev_nc_u32",
    "v_mul_lo_u32",
    "v_mul_hi_u32",
    "v_mul_hi_i32",
    "v_lshlrev_b32",
    "v_lshrrev_b32",
    "v_ashrrev_i32",
    "v_mul_u32_u24",
    "v_mul_hi_u32_u24",
    "v_mul_i32_i24",
    "v_mul_hi_i32_i24",
    "v_min_u32",
    "v_max_u32",
    "v_min_i32",
    "v_max_i32",
    "v_bcnt_u32_b32",
    "v_bfm_b32",
    "v_and_or_b32",
    "v_or3_b32",
    "v_xad_u32",
    "v_add3_u32",
    "v_xor3_b32",
    "v_lshl_add_u32",
    "v_lshl_or_b32",
    "v_add_lshl_u32",
    "v_mad_u32_u24",
    "v_mad_i32_i24",
    "v_bfe_u32",
    "v_bfe_i32",
    "v_bfi_b32",
    "v_min3_u32",
    "v_max3_u32",
    "v_min3_i32",
    "v_max3_i32",
    "v_med3_u32",
    "v_med3_i32",
    "v_alignbit_b32",
    "v_alignbyte_b32",
    "v_sad_u8",
    "v_sad_hi_u8",
    "v_sad_u16",
    "v_sad_u32",
    "v_msad_u8",
    "v_perm_b32",
];

/// An SDWA instruction: its name, its destination's selection and fill,
/// its sources' selections and their sign extensions, one bit each.
type Addressed = (&'static str, [u32; 2], [u32; 2], u32);

/// SDWA instructions four to a case: bytes, words and dwords selected,
/// signed and not, every fill.
const ADDRESSED: [[Addressed; 4]; 2] = [
    [
        ("v_add_nc_u32", [1, 0], [5, 2], 0),
        ("v_sub_nc_u32", [5, SEXT], [3, 4], 3),
        ("v_mov_b32", [2, PRESERVE], [1, DWORD], 1),
        ("v_max_i32", [4, PRESERVE], [4, 1], 3),
    ],
    [
        ("v_lshlrev_b32", [3, SEXT], [0, 5], 0),
        ("v_not_b32", [5, 0], [5, DWORD], 0),
        ("v_mul_u32_u24", [DWORD, 0], [2, 4], 1),
        ("v_xor_b32", [0, SEXT], [DWORD, 3], 2),
    ],
];

/// What a lane must store, block by block, from its four dwords and the
/// root constants.
type Expect = Box<dyn Fn([u32; 4], [u32; 4]) -> Vec<u32>>;

/// Instructions run once a lane's four dwords are in VGPRs 2 to 5 and
/// VGPRs 6 to 9 hold the fourth, and what the lane must then store.
struct Case {
    /// What it checks.
    label: String,
    /// Its instructions.
    body: Vec<u32>,
    /// The first of the four VGPRs stored in each block after the lanes'
    /// dwords.
    stored: Vec<u32>,
    /// Root constants 0 to 3 of each run.
    runs: Vec<[u32; 4]>,
    /// Whether what it stores folds when the dwords are constants.
    folds: bool,
    /// What a lane stores.
    expect: Expect,
}

impl Case {
    /// The case `label` running `body` once with root constants of 0 and
    /// storing VGPRs 6 to 9 as `expect` says of a lane's dwords.
    fn new(
        label: impl Into<String>,
        body: Vec<u32>,
        expect: impl Fn([u32; 4]) -> Vec<u32> + 'static,
    ) -> Self {
        Self {
            label: label.into(),
            body,
            stored: vec![STORED],
            runs: vec![[0; 4]],
            folds: true,
            expect: Box::new(move |lane, _| expect(lane)),
        }
    }

    /// The case `label` running `body` with each of `runs` as its root
    /// constants and storing the blocks from `stored` as `expect` says.
    fn runs(
        label: impl Into<String>,
        body: Vec<u32>,
        stored: Vec<u32>,
        runs: Vec<[u32; 4]>,
        expect: impl Fn([u32; 4], [u32; 4]) -> Vec<u32> + 'static,
    ) -> Self {
        Self {
            label: label.into(),
            body,
            stored,
            runs,
            folds: true,
            expect: Box::new(expect),
        }
    }
}

/// The low dword of `x`.
fn low(x: u64) -> u32 {
    u32::try_from(x & u64::from(u32::MAX)).unwrap()
}

/// The high dword of `x`.
fn high(x: u64) -> u32 {
    u32::try_from(x >> 32).unwrap()
}

/// The 64 bits of `bottom` below `top`.
fn joined(bottom: u32, top: u32) -> u64 {
    (u64::from(top) << 32) | u64::from(bottom)
}

/// The low 24 bits of `x`, extended by bit 23.
fn i24(x: u32) -> i32 {
    (x << 8).cast_signed() >> 8
}

/// A search's answer of `count` bits: all ones when it went through all
/// 32 without finding the bit.
fn found(count: u32) -> u32 {
    if count == 32 { u32::MAX } else { count }
}

/// What the table's operation `name` gives a lane whose sources are `a`,
/// `b` and `c`.
fn model(name: &str, [a, b, c]: [u32; 3]) -> u32 {
    unary(name, a)
        .or_else(|| binary(name, a, b))
        .or_else(|| ternary(name, [a, b, c]))
        .or_else(|| bytewise(name, [a, b, c]))
        .unwrap()
}

/// What an operation of one source gives, if `name` is one.
fn unary(name: &str, a: u32) -> Option<u32> {
    Some(match name {
        "v_mov_b32" => a,
        "v_not_b32" => !a,
        "v_bfrev_b32" => a.reverse_bits(),
        "v_ffbl_b32" => found(a.trailing_zeros()),
        "v_ffbh_u32" => found(a.leading_zeros()),
        "v_ffbh_i32" => (1..32)
            .find(|&bit| (a >> (31 - bit)) & 1 != a >> 31)
            .unwrap_or(u32::MAX),
        _ => return None,
    })
}

/// What an operation of two sources gives, if `name` is one.
fn binary(name: &str, a: u32, b: u32) -> Option<u32> {
    let signed = [a, b].map(|x| i64::from(x.cast_signed()));
    let parts = [a, b].map(|x| i64::from(i24(x)));
    Some(match name {
        "v_and_b32" => a & b,
        "v_or_b32" => a | b,
        "v_xor_b32" => a ^ b,
        "v_xnor_b32" => !(a ^ b),
        "v_add_nc_u32" => a.wrapping_add(b),
        "v_sub_nc_u32" => a.wrapping_sub(b),
        "v_subrev_nc_u32" => b.wrapping_sub(a),
        "v_mul_lo_u32" => a.wrapping_mul(b),
        "v_mul_hi_u32" => high(u64::from(a) * u64::from(b)),
        "v_mul_hi_i32" => high((signed[0] * signed[1]).cast_unsigned()),
        "v_lshlrev_b32" => b << (a & 31),
        "v_lshrrev_b32" => b >> (a & 31),
        "v_ashrrev_i32" => (b.cast_signed() >> (a & 31)).cast_unsigned(),
        "v_mul_u32_u24" => (a & LOW_24).wrapping_mul(b & LOW_24),
        "v_mul_hi_u32_u24" => high(u64::from(a & LOW_24) * u64::from(b & LOW_24)),
        "v_mul_i32_i24" => low((parts[0] * parts[1]).cast_unsigned()),
        "v_mul_hi_i32_i24" => high((parts[0] * parts[1]).cast_unsigned()),
        "v_min_u32" => a.min(b),
        "v_max_u32" => a.max(b),
        "v_min_i32" => a.cast_signed().min(b.cast_signed()).cast_unsigned(),
        "v_max_i32" => a.cast_signed().max(b.cast_signed()).cast_unsigned(),
        "v_bcnt_u32_b32" => a.count_ones().wrapping_add(b),
        "v_bfm_b32" => ((1 << (a & 31)) - 1) << (b & 31),
        _ => return None,
    })
}

/// What an operation of three dwords gives, if `name` is one.
fn ternary(name: &str, [a, b, c]: [u32; 3]) -> Option<u32> {
    let signed = [a, b, c].map(u32::cast_signed);
    let wide = joined(b, a);
    Some(match name {
        "v_and_or_b32" => (a & b) | c,
        "v_or3_b32" => a | b | c,
        "v_xad_u32" => (a ^ b).wrapping_add(c),
        "v_add3_u32" => a.wrapping_add(b).wrapping_add(c),
        "v_xor3_b32" => a ^ b ^ c,
        "v_lshl_add_u32" => (a << (b & 31)).wrapping_add(c),
        "v_lshl_or_b32" => (a << (b & 31)) | c,
        "v_add_lshl_u32" => a.wrapping_add(b) << (c & 31),
        "v_mad_u32_u24" => (a & LOW_24).wrapping_mul(b & LOW_24).wrapping_add(c),
        "v_mad_i32_i24" => i24(a).wrapping_mul(i24(b)).cast_unsigned().wrapping_add(c),
        "v_bfe_u32" => extracted(a, b, c, false),
        "v_bfe_i32" => extracted(a, b, c, true),
        "v_bfi_b32" => (a & b) | (!a & c),
        "v_min3_u32" => a.min(b).min(c),
        "v_max3_u32" => a.max(b).max(c),
        "v_min3_i32" => signed[0].min(signed[1]).min(signed[2]).cast_unsigned(),
        "v_max3_i32" => signed[0].max(signed[1]).max(signed[2]).cast_unsigned(),
        "v_med3_u32" => median([a, b, c]),
        "v_med3_i32" => median(signed).cast_unsigned(),
        "v_alignbit_b32" => low(wide >> (c & 31)),
        "v_alignbyte_b32" => low(wide >> (8 * (c & 3))),
        _ => return None,
    })
}

/// The middle of `three`.
fn median<T: Ord + Copy>(mut three: [T; 3]) -> T {
    three.sort_unstable();
    three[1]
}

/// The field of `a` from bit `b & 31`, `c & 31` bits wide, shifted down
/// with its sign and extended by its top bit when `signed`; 0 for no bits.
fn extracted(a: u32, b: u32, c: u32, signed: bool) -> u32 {
    let (offset, width) = (b & 31, c & 31);
    if width == 0 {
        return 0;
    }
    let up = 32 - width;
    if signed {
        let field = (a.cast_signed() >> offset).cast_unsigned() & ((1 << width) - 1);
        ((field << up).cast_signed() >> up).cast_unsigned()
    } else {
        (a >> offset) & ((1 << width) - 1)
    }
}

/// What a byte-wise operation gives, if `name` is one: the sums of
/// absolute differences and the permute.
fn bytewise(name: &str, [a, b, c]: [u32; 3]) -> Option<u32> {
    Some(match name {
        "v_sad_u8" => absolute_sum(a, b, 8, false).wrapping_add(c),
        "v_sad_hi_u8" => (absolute_sum(a, b, 8, false) << 16).wrapping_add(c),
        "v_sad_u16" => absolute_sum(a, b, 16, false).wrapping_add(c),
        "v_sad_u32" => a.abs_diff(b).wrapping_add(c),
        "v_msad_u8" => absolute_sum(a, b, 8, true).wrapping_add(c),
        "v_perm_b32" => (0..4)
            .map(|byte| permuted(a, b, (c >> (8 * byte)) & 0xFF) << (8 * byte))
            .fold(0, |made, byte| made | byte),
        _ => return None,
    })
}

/// The sum of the absolute differences of `a`'s and `b`'s parts of
/// `width` bits, leaving out those where `b`'s is 0 when `masked`.
fn absolute_sum(a: u32, b: u32, width: u32, masked: bool) -> u32 {
    let ones = (1 << width) - 1;
    (0..32 / width)
        .map(|index| {
            let (left, right) = ((a >> (index * width)) & ones, (b >> (index * width)) & ones);
            if masked && right == 0 {
                0
            } else {
                left.abs_diff(right)
            }
        })
        .sum()
}

/// The byte the permute's selector `selector` picks from `a` above `b`: a
/// byte of the eight, the sign of byte 1, 3, 5 or 7 as a byte, 0 or 0xFF.
fn permuted(a: u32, b: u32, selector: u32) -> u32 {
    let data = joined(b, a);
    match selector {
        0..=7 => low(data >> (8 * selector)) & 0xFF,
        8..=11 => {
            if (data >> (16 * (selector - 8) + 15)) & 1 == 1 {
                0xFF
            } else {
                0
            }
        }
        12 => 0,
        _ => 0xFF,
    }
}

/// The dot product of the signed bytes of `a` and `b`.
fn dot(a: u32, b: u32) -> u32 {
    (0..4)
        .map(|byte| signed_byte(a, byte) * signed_byte(b, byte))
        .sum::<i32>()
        .cast_unsigned()
}

/// Byte `index` of `x` as a signed number.
fn signed_byte(x: u32, index: u32) -> i32 {
    i32::from(
        u8::try_from((x >> (8 * index)) & 0xFF)
            .unwrap()
            .cast_signed(),
    )
}

/// `x` with its low half the high one when `low_high`, and its high half
/// the high one when `high_high`.
fn halves(x: u32, low_high: bool, high_high: bool) -> u32 {
    let half = |upper: bool| if upper { x >> 16 } else { x & 0xFFFF };
    (half(high_high) << 16) | half(low_high)
}

/// The dword and the carry or borrow out the add or subtract `name` gives
/// of `a` and `b`, `carry` carried or borrowed in.
fn carried(name: &str, a: u32, b: u32, carry: bool) -> (u32, bool) {
    let carry = u64::from(carry);
    if name.starts_with("v_add") {
        let sum = u64::from(a) + u64::from(b) + carry;
        return (low(sum), sum >> 32 != 0);
    }
    let (minuend, subtrahend) = if name.starts_with("v_subrev") {
        (b, a)
    } else {
        (a, b)
    };
    let taken = u64::from(subtrahend) + carry;
    (
        low(u64::from(minuend).wrapping_sub(taken)),
        taken > u64::from(minuend),
    )
}

/// The bit an SDWA selection starts at and its width; none for the whole
/// dword.
fn part(select: u32) -> Option<(u32, u32)> {
    match select {
        0..=3 => Some((8 * select, 8)),
        4 | 5 => Some((16 * (select - 4), 16)),
        _ => None,
    }
}

/// What source selection `select` makes of `x`, extended by its sign when
/// `signed`.
fn selected(x: u32, select: u32, signed: bool) -> u32 {
    let Some((at, width)) = part(select) else {
        return x;
    };
    let field = (x >> at) & ((1 << width) - 1);
    let up = 32 - width;
    if signed {
        ((field << up).cast_signed() >> up).cast_unsigned()
    } else {
        field
    }
}

/// `made` written as destination selection `select` and fill `fill` say
/// to a register that held `old`.
fn placed(made: u32, old: u32, select: u32, fill: u32) -> u32 {
    let Some((at, width)) = part(select) else {
        return made;
    };
    let ones = (1_u32 << width) - 1;
    let field = (made & ones) << at;
    match fill {
        SEXT => {
            (((made & ones) << (32 - width)).cast_signed() >> (32 - width - at)).cast_unsigned()
        }
        PRESERVE => (old & !(ones << at)) | field,
        _ => field,
    }
}

/// A seeded random dword.
fn dword(random: &mut Random) -> u32 {
    u32::try_from(random.next() >> 32).unwrap()
}

/// The four dwords each lane starts with: edge values first, then seeded
/// random ones, every other lane's third dword of bytes a permute selects
/// by and every third lane's second with zero bytes.
fn inputs() -> Vec<[u32; 4]> {
    let mut lanes = vec![
        [0, 0, 0, 0],
        [u32::MAX; 4],
        [0x8000_0000, 0x7FFF_FFFF, 31, 1],
        [0x7FFF_FFFF, 0x8000_0000, 32, u32::MAX],
        [1, u32::MAX, 0x0C0B_0A09, 0x0807_0605],
        [0x8000_8000, 0x0080_8000, 0x0D08_0C00, 0x0403_0201],
        [0xFFFF_FF80, 0x0000_007F, 63, 0x8000_0001],
        [0x00FF_FF00, 0xFF00_00FF, 0x0006_0504, 33],
    ];
    let mut random = Random(0x9E37_79B9_7F4A_7C15);
    while lanes.len() < LANES as usize {
        let mut lane = [0; 4].map(|_: u32| dword(&mut random));
        if lanes.len() % 2 == 0 {
            lane[2] = u32::from_le_bytes([0; 4].map(|_: u8| random.below(14_u8)));
        }
        if lanes.len() % 3 == 0 {
            lane[1] &= 0xFF00_FF00;
        }
        lanes.push(lane);
    }
    lanes
}

/// The words of `case`, its dwords set as literals with the root
/// constants when `constant` gives them.
fn program(case: &Case, constant: Option<([u32; 4], [u32; 4])>) -> Vec<u32> {
    lane_program(&case.body, &case.stored, constant)
}

/// Checks that each run of `case` on each of `lanes` as constants stores
/// the constants it must.
fn check_folded(case: &Case, lanes: &[[u32; 4]]) {
    if !case.folds {
        return;
    }
    for &constants in &case.runs {
        for &lane in lanes {
            let native = viewing(&program(case, Some((lane, constants))), UAV_VIEW, LANES);
            let stored = walked_on(&native, |prepared, attempt| {
                let program = &prepared.program;
                let mut dwords = Vec::new();
                for (nth, &first) in case.stored.iter().enumerate() {
                    let op = program.op(find(program, "buffer_store_dwordx4", nth));
                    for register in first..first + 4 {
                        let register = Register::vector(u16::try_from(register).unwrap());
                        let value = op.read(register).unwrap();
                        dwords.push(constant_in(attempt, attempt.values[value.0 as usize]));
                    }
                }
                dwords
            });
            let expected: Vec<_> = (case.expect)(lane, constants)
                .into_iter()
                .map(|dword| Some(Ok(dword)))
                .collect();
            assert_eq!(stored, expected, "{} {lane:x?} {constants:x?}", case.label);
        }
    }
}

/// Checks that `case` validates tidied and untidied, and that in each run
/// every lane stores what it must on each of `gpus`, from its dwords in
/// `lanes`.
fn check_card(case: &Case, gpus: &mut [Gpu], lanes: &[[u32; 4]]) {
    let output = validated(&viewing(&program(case, None), UAV_VIEW, LANES));
    for &constants in &case.runs {
        for gpu in gpus.iter_mut() {
            let stored = lanes_ran(gpu, &output, constants, lanes, case.stored.len());
            for (index, (stored, &lane)) in stored.iter().zip(lanes).enumerate() {
                assert_eq!(
                    *stored,
                    (case.expect)(lane, constants),
                    "{} lane {index} {lane:x?} {constants:x?}",
                    case.label
                );
            }
        }
    }
}

/// Folds every case and runs it on WARP and the card.
fn check_all(cases: &[Case]) {
    check_all_on(cases, gpus());
}

/// Folds every case and runs it on each of `gpus`.
fn check_all_on(cases: &[Case], mut gpus: Vec<Gpu>) {
    let lanes = inputs();
    for case in cases {
        check_folded(case, &lanes[..FOLDED]);
        check_card(case, &mut gpus, &lanes);
    }
}

/// Whether `encoding`'s table has an opcode named `name`.
fn has(encoding: Encoding, name: &str) -> bool {
    encoding.table().iter().flatten().any(|op| op.name == name)
}

/// The words of `name` writing VGPR `to` from VGPRs 2, 3 and 4, in its
/// short encoding unless it has none or `long`.
fn encoded(name: &str, to: u32, long: bool) -> Vec<u32> {
    let sources = [vgpr(LOADED), vgpr(LOADED + 1), vgpr(LOADED + 2)];
    if !long && has(Encoding::Vop1, name) {
        return vec![vop1(name, to, sources[0])];
    }
    if !long && has(Encoding::Vop2, name) {
        return vec![vop2(name, to, sources[0], LOADED + 1)];
    }
    vop3_three(name, to, sources[0], sources[1], sources[2]).to_vec()
}

/// The table's operations four to a case, in their short encodings, or
/// those with one in their long encodings when `long`.
fn table_cases(long: bool) -> Vec<Case> {
    let names: Vec<&'static str> = TABLE
        .iter()
        .copied()
        .filter(|name| !long || has(Encoding::Vop1, name) || has(Encoding::Vop2, name))
        .collect();
    names
        .chunks(4)
        .map(|chunk| {
            let chunk = chunk.to_vec();
            let body = (STORED..)
                .zip(&chunk)
                .flat_map(|(to, name)| encoded(name, to, long))
                .collect();
            Case::new(chunk.join(" "), body, move |[a, b, c, d]| {
                (0..4)
                    .map(|index| chunk.get(index).map_or(d, |name| model(name, [a, b, c])))
                    .collect()
            })
        })
        .collect()
}

/// Carries and borrows out to SGPRs and VCC, in again from them, and
/// selects by them, short and long.
fn carry_cases() -> Vec<Case> {
    let chain = |first: &'static str, then: &'static str| {
        let body = [
            vop3_carry(first, STORED, CARRY, [vgpr(LOADED), vgpr(LOADED + 1), 0]),
            vop3_three("v_cndmask_b32", STORED + 1, int(0), int(1), CARRY),
            vop3_carry(
                then,
                STORED + 2,
                CARRY + 2,
                [vgpr(LOADED + 2), vgpr(LOADED + 3), CARRY],
            ),
            vop3_three("v_cndmask_b32", STORED + 3, int(0), int(1), CARRY + 2),
        ]
        .concat();
        Case::new(first, body, move |[a, b, c, d]| {
            let (made, out) = carried(first, a, b, false);
            let (chained, last) = carried(then, c, d, out);
            vec![made, out.into(), chained, last.into()]
        })
    };
    let mut cases = vec![
        chain("v_add_co_u32", "v_add_co_ci_u32"),
        chain("v_sub_co_u32", "v_sub_co_ci_u32"),
    ];
    let body = [
        vop3_carry(
            "v_subrev_co_u32",
            STORED,
            VCC_LO,
            [vgpr(LOADED), vgpr(LOADED + 1), 0],
        )
        .to_vec(),
        vec![
            vop2(
                "v_subrev_co_ci_u32",
                STORED + 1,
                vgpr(LOADED + 2),
                LOADED + 3,
            ),
            vop2("v_cndmask_b32", STORED + 2, vgpr(LOADED), LOADED + 1),
            vop2("v_add_co_ci_u32", STORED + 3, vgpr(STORED + 2), LOADED),
        ],
    ]
    .concat();
    cases.push(Case::new("carries in VCC", body, |[a, b, c, d]| {
        let (made, borrow) = carried("v_subrev", a, b, false);
        let (chained, again) = carried("v_subrev", c, d, borrow);
        let chosen = if again { b } else { a };
        vec![made, chained, chosen, carried("v_add", chosen, a, again).0]
    }));
    cases
}

/// 64-bit shifts of register pairs, a literal and an inline constant, and
/// the 64-bit multiply-add with its carry.
fn wide_cases() -> Vec<Case> {
    let shift = |name: &str, to: u32, source: u32| vop3(name, to, vgpr(LOADED + 2), source);
    let literal = 0x8000_0001;
    let moved = |x: u64, c: u32, kind: &str| match kind {
        "left" => x << (c & 63),
        "right" => x >> (c & 63),
        _ => (x.cast_signed() >> (c & 63)).cast_unsigned(),
    };
    let pair = |x: u64| [low(x), high(x)];
    vec![
        Case::new(
            "64-bit shifts of pairs",
            [
                shift("v_lshlrev_b64", STORED, vgpr(LOADED)),
                shift("v_ashrrev_i64", STORED + 2, vgpr(LOADED)),
            ]
            .concat(),
            move |[a, b, c, _]| {
                [
                    pair(moved(joined(a, b), c, "left")),
                    pair(moved(joined(a, b), c, "sign")),
                ]
                .concat()
            },
        ),
        Case::new(
            "64-bit shifts of literals",
            [
                shift("v_lshrrev_b64", STORED, vgpr(LOADED)).to_vec(),
                shift("v_ashrrev_i64", STORED + 2, LITERAL).to_vec(),
                vec![literal],
            ]
            .concat(),
            move |[a, b, c, _]| {
                let extended = joined(literal, u32::MAX);
                [
                    pair(moved(joined(a, b), c, "right")),
                    pair(moved(extended, c, "sign")),
                ]
                .concat()
            },
        ),
        Case::new(
            "64-bit shifts of constants",
            [
                shift("v_lshrrev_b64", STORED, LITERAL).to_vec(),
                vec![literal],
                shift("v_lshlrev_b64", STORED + 2, MINUS_ONE).to_vec(),
            ]
            .concat(),
            move |[_, _, c, _]| {
                [
                    pair(moved(u64::from(literal), c, "right")),
                    pair(moved(u64::MAX, c, "left")),
                ]
                .concat()
            },
        ),
        Case::new(
            "v_mad_u64_u32",
            [
                vop3_carry(
                    "v_mad_u64_u32",
                    STORED,
                    CARRY,
                    [vgpr(LOADED), vgpr(LOADED + 1), vgpr(LOADED + 2)],
                ),
                vop3_three("v_cndmask_b32", STORED + 2, int(0), int(1), CARRY),
            ]
            .concat(),
            |[a, b, c, d]| {
                let (sum, carry) = (u64::from(a) * u64::from(b)).overflowing_add(joined(c, d));
                vec![low(sum), high(sum), carry.into(), d]
            },
        ),
    ]
}

/// The SDWA instructions of [`ADDRESSED`], four to a case.
fn addressed_cases() -> Vec<Case> {
    ADDRESSED
        .iter()
        .map(|&group| {
            let body = (STORED..)
                .zip(group)
                .flat_map(|(to, (name, destination, sources, sext))| {
                    let head = if has(Encoding::Vop1, name) {
                        vop1(name, to, SDWA)
                    } else {
                        vop2(name, to, SDWA, LOADED + 1)
                    };
                    [head, sdwa(LOADED, destination, sources, sext)]
                })
                .collect();
            Case::new("SDWA", body, move |[a, b, _, d]| {
                group
                    .iter()
                    .map(|&(name, [select, fill], [first, second], sext)| {
                        let a = selected(a, first, sext & 1 != 0);
                        let b = selected(b, second, sext & 2 != 0);
                        placed(model(name, [a, b, 0]), d, select, fill)
                    })
                    .collect()
            })
        })
        .collect()
}

/// The words giving VGPRs 10 to 23 the lane's first dword plus their
/// number, and M0 root constant 0.
fn indexing() -> Vec<u32> {
    let mut words: Vec<u32> = (INDEXED..VGPRS)
        .map(|register| vop2("v_add_nc_u32", register, int(register), LOADED))
        .collect();
    words.push(sop1("s_mov_b32", M0, 0));
    words
}

/// The VGPRs from 0 a lane holds after [`indexing`]: 0 for the two below
/// its dwords, which it never reads.
fn indexed(lane: [u32; 4]) -> Vec<u32> {
    let mut registers = vec![0, 0];
    registers.extend(lane);
    registers.extend([lane[3]; 4]);
    registers.extend((INDEXED..VGPRS).map(|register| lane[0].wrapping_add(register)));
    registers
}

/// The registers from 10 an indexed case stores.
fn indexed_stored(registers: &[u32]) -> Vec<u32> {
    [10, 14, 18, 20]
        .into_iter()
        .flat_map(|first| registers[first..first + 4].iter().copied())
        .collect()
}

/// Each relative move with M0 picking registers in and out of range, and
/// swaps, of two registers and of one with itself.
fn moving_cases() -> Vec<Case> {
    let picks: Vec<[u32; 4]> = [0, 3, 9, 12, 13, 21, 22, 40]
        .map(|m0| [m0, 0, 0, 0])
        .to_vec();
    let all = vec![INDEXED, INDEXED + 4, INDEXED + 8, INDEXED + 10];
    let at = |m0: u32, base: u32| usize::try_from(base + m0).unwrap();
    vec![
        Case::runs(
            "v_movrels_b32",
            [
                indexing(),
                vec![vop1("v_movrels_b32", STORED, vgpr(LOADED))],
            ]
            .concat(),
            vec![STORED],
            picks.clone(),
            move |lane, [m0, ..]| {
                let registers = indexed(lane);
                let picked = registers.get(at(m0, LOADED)).copied().unwrap_or(0);
                vec![picked, lane[3], lane[3], lane[3]]
            },
        ),
        Case::runs(
            "v_movreld_b32",
            [
                indexing(),
                vec![vop1("v_movreld_b32", INDEXED, vgpr(LOADED + 1))],
            ]
            .concat(),
            all.clone(),
            picks.clone(),
            move |lane, [m0, ..]| {
                let mut registers = indexed(lane);
                if let Some(register) = registers.get_mut(at(m0, INDEXED)) {
                    *register = lane[1];
                }
                indexed_stored(&registers)
            },
        ),
        Case::runs(
            "v_movrelsd_b32",
            [
                indexing(),
                vec![vop1("v_movrelsd_b32", INDEXED, vgpr(INDEXED + 4))],
            ]
            .concat(),
            all,
            picks,
            move |lane, [m0, ..]| {
                let mut registers = indexed(lane);
                let picked = registers.get(at(m0, INDEXED + 4)).copied().unwrap_or(0);
                if let Some(register) = registers.get_mut(at(m0, INDEXED)) {
                    *register = picked;
                }
                indexed_stored(&registers)
            },
        ),
        Case::new(
            "v_swap_b32",
            vec![
                vop1("v_mov_b32", STORED + 1, vgpr(LOADED + 1)),
                vop1("v_swap_b32", STORED, vgpr(STORED + 1)),
                vop1("v_swap_b32", STORED + 2, vgpr(STORED + 2)),
                vop1("v_swap_b32", STORED + 3, vgpr(LOADED + 2)),
                vop2("v_add_nc_u32", STORED + 2, vgpr(LOADED + 2), STORED + 2),
            ],
            |[_, b, c, d]| vec![b, d, d.wrapping_add(d), c],
        ),
    ]
}

/// Writes under a guard a carry makes: plain, SDWA keeping the other
/// bits, a swap, a 64-bit shift, a relative move, and a carry out read
/// once the guard is lifted.
fn guarded_cases() -> Vec<Case> {
    let open = [
        vop3_carry(
            "v_add_co_u32",
            INDEXED,
            CARRY,
            [vgpr(LOADED), vgpr(LOADED + 1), 0],
        )
        .to_vec(),
        vec![sop1("s_and_saveexec_b32", CARRY + 1, CARRY)],
    ]
    .concat();
    let close = sop1("s_mov_b32", EXEC_LO, CARRY + 1);
    let held = |[a, b, ..]: [u32; 4]| carried("v_add", a, b, false).1;
    let first = [
        vec![vop1("v_mov_b32", STORED + 3, vgpr(LOADED))],
        open.clone(),
        vec![
            vop2("v_xor_b32", STORED, vgpr(LOADED), LOADED + 1),
            vop2("v_add_nc_u32", STORED + 1, SDWA, LOADED + 1),
            sdwa(LOADED, [1, PRESERVE], [0, 3], 0),
            vop1("v_swap_b32", STORED + 2, vgpr(STORED + 3)),
            close,
        ],
    ]
    .concat();
    let second = [
        indexing(),
        open,
        vop3("v_lshrrev_b64", STORED, vgpr(LOADED + 2), vgpr(LOADED)).to_vec(),
        vec![vop1("v_movreld_b32", INDEXED, vgpr(LOADED + 3))],
        vop3_carry(
            "v_add_co_u32",
            STORED + 2,
            CARRY + 2,
            [vgpr(LOADED + 1), vgpr(LOADED + 2), 0],
        )
        .to_vec(),
        vec![close],
        vop3_three("v_cndmask_b32", STORED + 3, int(0), int(1), CARRY + 2).to_vec(),
    ]
    .concat();
    vec![
        Case::new("guarded", first, move |lane @ [a, b, _, d]| {
            if held(lane) {
                let sum = selected(a, 0, false).wrapping_add(selected(b, 3, false));
                vec![a ^ b, placed(sum, d, 1, PRESERVE), a, d]
            } else {
                vec![d, d, d, a]
            }
        }),
        Case::runs(
            "guarded wide and indexed",
            second,
            vec![STORED, INDEXED],
            [0, 2, 3, 40].map(|m0| [m0, 0, 0, 0]).to_vec(),
            move |lane @ [a, b, c, d], [m0, ..]| {
                let mut registers = indexed(lane);
                registers[usize::try_from(INDEXED).unwrap()] = a.wrapping_add(b);
                let inside = held(lane);
                let (sum, out) = carried("v_add", b, c, false);
                let mut stored = if inside {
                    let shifted = joined(a, b) >> (c & 63);
                    if let Some(register) =
                        registers.get_mut(usize::try_from(INDEXED + m0).unwrap())
                    {
                        *register = d;
                    }
                    vec![low(shifted), high(shifted), sum, u32::from(out)]
                } else {
                    vec![d, d, d, 0]
                };
                stored.extend(&registers[10..14]);
                stored
            },
        ),
    ]
}

/// The integer operations of the table fold to what the model gives and
/// compute it in every lane, in the short and long encodings.
#[test]
fn integer_operations() {
    let mut cases = table_cases(false);
    cases.extend(table_cases(true));
    check_all(&cases);
}

/// Carries out of sums and differences select and carry in again, and
/// 64-bit shifts and the 64-bit multiply-add give what the model gives.
#[test]
fn carries_and_wide_results() {
    let mut cases = carry_cases();
    cases.extend(wide_cases());
    check_all(&cases);
}

/// SDWA selects the parts of sources and places a result's part as its
/// fill says.
#[test]
fn sub_dword_addressing() {
    check_all(&addressed_cases());
}

/// The relative moves pick their registers by M0, giving 0 for one past
/// the program's VGPRs, and swaps exchange registers.
#[test]
fn moves_across_registers() {
    check_all(&moving_cases());
}

/// Lanes outside a guard keep what their registers held, and a carry out
/// under a guard is set only in its lanes.
#[test]
fn writes_under_a_guard() {
    check_all(&guarded_cases());
}

/// The dot products add the products of signed bytes, the packed one of
/// the halves its selections pick, in every lane on WARP and the card.
#[test]
fn dot_products() {
    let sources = [vgpr(LOADED), vgpr(LOADED + 1), vgpr(LOADED + 2)];
    let packed = |to: u32, sources: [u32; 3], selections: [u32; 3]| {
        vop3p("v_dot4_i32_i8", to, sources, selections).to_vec()
    };
    let shapes = Case {
        folds: false,
        ..Case::new(
            "dot products",
            [
                vec![vop2("v_dot4c_i32_i8", STORED, vgpr(LOADED), LOADED + 1)],
                packed(STORED + 1, sources, [0, 7, 0]),
                packed(STORED + 2, sources, [1, 6, 0]),
                packed(STORED + 3, sources, [2, 4, 0]),
            ]
            .concat(),
            |[a, b, c, d]| {
                vec![
                    dot(a, b).wrapping_add(d),
                    dot(a, b).wrapping_add(c),
                    dot(halves(a, true, false), b).wrapping_add(c),
                    dot(halves(a, false, false), halves(b, true, false)).wrapping_add(c),
                ]
            },
        )
    };
    let long = Case {
        folds: false,
        ..Case::new(
            "dot products, long",
            [
                vop3("v_dot4c_i32_i8", STORED, vgpr(LOADED + 2), vgpr(LOADED + 1)).to_vec(),
                packed(STORED + 1, [sources[0], sources[2], MINUS_ONE], [0, 7, 0]),
            ]
            .concat(),
            |[a, b, c, d]| vec![dot(c, b).wrapping_add(d), dot(a, c).wrapping_sub(1), d, d],
        )
    };
    check_all(&[shapes, long]);
}

/// The inline constant 2.0.
const TWO: u32 = 244;

/// The inline constant 1.
const ONE: u32 = 129;

/// `op_sel` and `op_sel_hi` swapping the halves of source 1 alone, as the
/// console's compiler writes a dot product's constant whose low half is
/// the high half of an inline constant.
const SOURCE_1_SWAPPED: [u32; 3] = [0b010, 0b101, 0];

/// The packed dot product's source 1 for the inline constant `constant`,
/// 2.0, 1 or -1, under `selections`, as the console reads it: the dword
/// the code stands for, 2.0 in single precision and the integers
/// sign-extended, whose halves `op_sel` and `op_sel_hi` then pick.
fn dot_constant(constant: u32, selections: [u32; 3]) -> u32 {
    let dword = match constant {
        TWO => 0x4000_0000,
        ONE => 1,
        _ => u32::MAX,
    };
    halves(dword, selections[0] & 2 != 0, selections[1] & 2 != 0)
}

/// The packed dot product reads an inline constant in source 1 as the
/// console does: the dword its code stands for, an integer sign-extended
/// or a float in single precision, never a half, with its halves picked
/// as `op_sel` and `op_sel_hi` say. 2.0 with its halves swapped is 0x4000,
/// the second byte by 64; 1 swapped is 0x10000, the third byte alone; -1
/// is -1 in every byte however its halves are picked; 2.0 as it stands is
/// the fourth byte by 64. Worked by hand for a lane whose bytes are 1,
/// 127, 64 and -128 over 1000, and on WARP and the card in every lane.
#[test]
fn dot_products_of_inline_constants() {
    let product = |to: u32, constant: u32, selections: [u32; 3]| {
        vop3p(
            "v_dot4_i32_i8",
            to,
            [vgpr(LOADED), constant, vgpr(LOADED + 2)],
            selections,
        )
        .to_vec()
    };
    let read = [
        (TWO, SOURCE_1_SWAPPED),
        (ONE, SOURCE_1_SWAPPED),
        (MINUS_ONE, SOURCE_1_SWAPPED),
        (TWO, [0, 7, 0]),
    ];
    let body = (0..)
        .zip(read)
        .flat_map(|(slot, (constant, selections))| product(STORED + slot, constant, selections))
        .collect();
    let model = move |[a, _, c, _]: [u32; 4]| {
        read.map(|(constant, selections)| {
            dot(a, dot_constant(constant, selections)).wrapping_add(c)
        })
        .to_vec()
    };
    let worked = [9128, 1064, 936, (-7192_i32).cast_unsigned()];
    assert_eq!(model([0x8040_7F01, 0, 1000, 0]), worked);
    let case = Case {
        folds: false,
        ..Case::new("dot products of inline constants", body, model)
    };
    check_all(&[case]);
}

/// A scalar parked in a lane of a VGPR the program also uses otherwise,
/// so that the lane moves stay, is the scalar when read back; the lane
/// write makes it a program of 32-lane waves, run where the host's waves
/// can have 32 lanes.
#[test]
fn restores_a_parked_scalar() {
    let body = [
        vop3("v_writelane_b32", INDEXED, 0, int(3)).to_vec(),
        vop3("v_readlane_b32", CARRY, vgpr(INDEXED), int(3)).to_vec(),
        vec![
            vop1("v_mov_b32", STORED, CARRY),
            vop1("v_mov_b32", INDEXED + 1, vgpr(INDEXED)),
        ],
    ]
    .concat();
    let case = Case::runs(
        "parked",
        body,
        vec![STORED],
        vec![[0x1234_5678, 0, 0, 0], [u32::MAX, 0, 0, 0]],
        |[.., d], [parked, ..]| vec![parked, d, d, d],
    );
    let native = viewing(&program(&case, None), UAV_VIEW, LANES);
    walked_on(&native, |_, attempt| {
        assert_eq!(attempt.trace.restored.len(), 1);
    });
    check_all_on(&[case], gpus_of_wave(32));
}

/// In a wave of 64 lanes, a carry's lane bit is read through the SGPR
/// pair that holds it.
#[test]
fn wave64_carries() {
    let case = Case::new(
        "wave64",
        [
            vop3_carry(
                "v_add_co_u32",
                STORED,
                CARRY,
                [vgpr(LOADED), vgpr(LOADED + 1), 0],
            ),
            vop3_three("v_cndmask_b32", STORED + 1, int(0), int(1), CARRY),
        ]
        .concat(),
        |[a, b, _, d]| {
            let (made, out) = carried("v_add", a, b, false);
            vec![made, out.into(), d, d]
        },
    );
    for lane in &inputs()[..FOLDED] {
        let mut native = viewing(&program(&case, Some((*lane, [0; 4]))), UAV_VIEW, 64);
        native.wave64 = true;
        let stored = walked_on(&native, |prepared, attempt| {
            let program = &prepared.program;
            let op = program.op(find(program, "buffer_store_dwordx4", 0));
            (STORED..STORED + 4)
                .map(|register| {
                    let value = op
                        .read(Register::vector(u16::try_from(register).unwrap()))
                        .unwrap();
                    constant_in(attempt, attempt.values[value.0 as usize])
                })
                .collect::<Vec<_>>()
        });
        let expected: Vec<_> = (case.expect)(*lane, [0; 4])
            .into_iter()
            .map(|dword| Some(Ok(dword)))
            .collect();
        assert_eq!(stored, expected, "{lane:x?}");
    }
}

/// The first two loaded VGPRs as sources.
const PAIR: [u32; 2] = [vgpr(LOADED), vgpr(LOADED + 1)];

/// The words of `[head, tail]` with `first` and `second` set in them.
fn with_bits([head, tail]: [u32; 2], first: u32, second: u32) -> Vec<u32> {
    vec![head | first, tail | second]
}

/// Modifiers an integer operation cannot take, with the reasons they
/// refuse a store of the result.
fn modifier_refusals() -> Vec<(Vec<u32>, &'static str)> {
    let product = vop3p("v_dot4_i32_i8", STORED, [PAIR[0], PAIR[1], 0], [0, 7, 0]);
    let two = |name: &str| vop3(name, STORED, PAIR[0], PAIR[1]);
    vec![
        (with_bits(two("v_add_nc_u32"), 1 << 15, 0), INTEGER_RESULT),
        (with_bits(two("v_xor_b32"), 0, 1 << 27), INTEGER_RESULT),
        (with_bits(two("v_and_b32"), 0, 2 << 29), INTEGER_MODIFIERS),
        (with_bits(two("v_or_b32"), 1 << 8, 0), INTEGER_MODIFIERS),
        (
            vec![
                vop2("v_add_nc_u32", STORED, SDWA, LOADED + 1),
                sdwa(LOADED, [DWORD, 0], [DWORD, DWORD], 0) | (1 << 20),
            ],
            INTEGER_MODIFIERS,
        ),
        (with_bits(product, 1 << 8, 0), INTEGER_MODIFIERS),
        (with_bits(product, 1 << 15, 0), INTEGER_RESULT),
    ]
}

/// A compare of doubles, lane masks read as numbers and an indexed
/// scalar, with the reasons they refuse a store of the result.
fn other_refusals() -> Vec<(Vec<u32>, &'static str)> {
    vec![
        (
            vec![
                vopc("v_cmp_gt_f64", PAIR[0], LOADED + 2),
                vop2("v_cndmask_b32", STORED, PAIR[0], LOADED + 1),
            ],
            "v_cmp_gt_f64",
        ),
        (
            vec![
                sop1("s_mov_b32", M0, int(1)),
                vop1("v_movrels_b32", STORED, 0),
            ],
            "v_movrels_b32",
        ),
    ]
}

/// A compare of doubles, modifiers an integer operation cannot take, a lane
/// mask read as a number and an indexed scalar each refuse a store of the
/// result, by name.
#[test]
fn refuses_what_it_does_not_take() {
    for (body, reason) in modifier_refusals().into_iter().chain(other_refusals()) {
        let case = Case::new(reason, body, |lane| lane.to_vec());
        let refusal = lowered(&viewing(&program(&case, None), UAV_VIEW, LANES), false).unwrap_err();
        assert_eq!(refusal.reason, reason);
    }
}

/// The scalar card cases' root constants and what each run stores: the
/// quad masks of s0 and of s0 and s1 with SCC in bit 16, the second's
/// high dword, and the field of s2 that s3 names, signed, a whole dword
/// among them.
const SCALAR_RUNS: [([u32; 4], [u32; 4]); 4] = [
    ([0, 0, 0x8000_1234, 0x0020_0000], [0, 0, 0, 0x8000_1234]),
    (
        [0x8000_0420, 0x0100_0001, 0x0000_F000, 0x0004_000C],
        [0x1_0086, 0x1_4186, 0, u32::MAX],
    ),
    (
        [0, 0x8000_0000, 0x8000_0000, 0x0008_001C],
        [0, 0x1_8000, 0, 0xFFFF_FFF8],
    ),
    (
        [u32::MAX, u32::MAX, 0x0000_F000, 0x0000_000C],
        [0x1_00FF, 0x1_FFFF, 0, 0],
    ),
];

/// The scalar cases run on the card from root constants, folded and run:
/// `s_quadmask_b32` and `_b64` with the SCC they set and the latter's
/// high dword 0, `s_bfe_i32` of a whole dword and of fields running past
/// it, and SCC kept across a branch to its own fall-through, so a lane
/// stores whether s0 and s1 are equal.
#[test]
fn scalar_card_cases() {
    let scc = 13;
    let flagged = |to: u32| {
        vec![
            sop2("s_cselect_b32", scc, LITERAL, int(0)),
            0x1_0000,
            sop2("s_or_b32", to, to, scc),
        ]
    };
    let masks = [
        vec![sop1("s_quadmask_b32", 12, 0)],
        flagged(12),
        vec![sop1("s_quadmask_b64", 14, 0)],
        flagged(14),
        vec![
            sop2("s_bfe_i32", 16, 2, 3),
            vop1("v_mov_b32", STORED, 12),
            vop1("v_mov_b32", STORED + 1, 14),
            vop1("v_mov_b32", STORED + 2, 15),
            vop1("v_mov_b32", STORED + 3, 16),
        ],
    ]
    .concat();
    let branch = vec![
        sopc("s_cmp_eq_u32", 0, 1),
        sopp("s_cbranch_scc1", 0),
        sop2("s_cselect_b32", 12, int(1), int(0)),
        vop1("v_mov_b32", STORED, 12),
    ];
    let pairs = vec![
        [5, 5, 0, 0],
        [5, 6, 0, 0],
        [0, u32::MAX, 0, 0],
        [u32::MAX, u32::MAX, 0, 0],
    ];
    check_all(&[
        Case::runs(
            "scalar quad masks and fields",
            masks,
            vec![STORED],
            SCALAR_RUNS.map(|(run, _)| run).to_vec(),
            |_, constants| {
                let (_, stored) = SCALAR_RUNS
                    .iter()
                    .find(|(run, _)| *run == constants)
                    .unwrap();
                stored.to_vec()
            },
        ),
        Case::runs(
            "a branch to its fall-through",
            branch,
            vec![STORED],
            pairs,
            |lane, [first, second, ..]| vec![u32::from(first == second), lane[3], lane[3], lane[3]],
        ),
    ]);
}

/// The three-source minima, maxima and medians of 32-bit integers, signed
/// and not, over every triple of 0, 1 and the largest and least dwords of
/// each sign, the medians also of the triple rotated; folded and run.
#[test]
fn three_source_extremes() {
    let values = [0, 1, 0x7FFF_FFFF, 0x8000_0000, u32::MAX];
    let lanes: Vec<[u32; 4]> = (0..125)
        .map(|index| {
            [
                values[index / 25],
                values[index / 5 % 5],
                values[index % 5],
                0,
            ]
        })
        .collect();
    let ops: [(&str, [usize; 3]); 8] = [
        ("v_min3_i32", [0, 1, 2]),
        ("v_min3_u32", [0, 1, 2]),
        ("v_max3_i32", [0, 1, 2]),
        ("v_max3_u32", [0, 1, 2]),
        ("v_med3_i32", [0, 1, 2]),
        ("v_med3_u32", [0, 1, 2]),
        ("v_med3_i32", [2, 0, 1]),
        ("v_med3_u32", [1, 2, 0]),
    ];
    let source = |index: usize| vgpr(LOADED + u32::try_from(index).unwrap());
    let body = (STORED..)
        .zip(ops)
        .flat_map(|(to, (name, [a, b, c]))| vop3_three(name, to, source(a), source(b), source(c)))
        .collect();
    let case = Case::runs(
        "three-source extremes over the edges",
        body,
        vec![STORED, STORED + 4],
        vec![[0; 4]],
        move |lane, _| {
            ops.map(|(name, picks)| ternary(name, picks.map(|pick| lane[pick])).unwrap())
                .to_vec()
        },
    );
    check_folded(&case, &lanes);
    check_card(&case, &mut gpus(), &lanes);
}

/// Literal selectors of byte permutes, four to a case: bytes of one source
/// moved by one distance with others and alone, each source whole and
/// turned round, the signs of each half over part of a dword and all of
/// it, and 0 and 0xFF bytes alone and among the rest.
const SELECTORS: [[u32; 4]; 4] = [
    [0x0C06_0500, 0x0100_0504, 0x0302_0706, 0x0706_0504],
    [0x0302_0100, 0x0001_0203, 0x0D0C_0908, 0x0A0B_0809],
    [0x0C0C_0C0C, 0xFFFF_FFFF, 0x0505_0505, 0x0E0D_0C0B],
    [0x0B0B_0B0B, 0x0408_000D, 0x0607_0203, 0x0500_0C07],
];

/// The words of a byte permute of VGPRs 2 and 3 into VGPR `to` by the
/// literal `selector`.
fn literal_permute(to: u32, selector: u32) -> [u32; 3] {
    let [head, tail] = vop3_three("v_perm_b32", to, vgpr(LOADED), vgpr(LOADED + 1), LITERAL);
    [head, tail, selector]
}

/// A byte permute by a literal selector gives the console's bytes, folded
/// and in every lane on WARP and the card.
#[test]
fn permutes_by_literal_selectors() {
    let cases: Vec<Case> = SELECTORS
        .iter()
        .map(|&selectors| {
            let body = (STORED..)
                .zip(selectors)
                .flat_map(|(to, selector)| literal_permute(to, selector))
                .collect();
            Case::new(
                format!("v_perm_b32 by {selectors:08x?}"),
                body,
                move |[a, b, ..]| {
                    selectors
                        .map(|selector| bytewise("v_perm_b32", [a, b, selector]).unwrap())
                        .to_vec()
                },
            )
        })
        .collect();
    check_all(&cases);
}

/// The container of `body`'s lane program lowered with byte moves on or
/// off, tidied.
fn moved(body: &[u32], moves: bool) -> Vec<u8> {
    let native = viewing(&lane_program(body, &[STORED], None), UAV_VIEW, LANES);
    let switches = LowerSwitches {
        byte_moves: moves,
        ..LowerSwitches::default()
    };
    lowered_with(&native, false, HostFacts::default(), switches)
        .unwrap()
        .finished
        .container
}

/// Byte moves make a smaller program of permutes by literal selectors.
#[test]
fn byte_moves_make_smaller_programs() {
    let permutes: Vec<u32> = (STORED..)
        .zip(SELECTORS[0])
        .flat_map(|(to, selector)| literal_permute(to, selector))
        .collect();
    let (on, off) = (moved(&permutes, true).len(), moved(&permutes, false).len());
    assert!(on < off, "on {on}, off {off}");
}

/// Byte moves are on unless `RAVANA_BYTE_MOVES` is `0`.
#[test]
fn byte_moves_are_on_unless_switched_off() {
    assert!(LowerSwitches::default().byte_moves);
    assert!(lower_switches(|_| None).byte_moves);
    let off = lower_switches(|name| (name == "RAVANA_BYTE_MOVES").then(|| String::from("0")));
    assert!(!off.byte_moves);
}
