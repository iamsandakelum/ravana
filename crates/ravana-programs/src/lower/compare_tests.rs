//! The compare tests: every vector compare sets each lane's bit of the
//! mask it writes as a model of the ISA says, on WARP and on the card,
//! and folded on constants where it folds; a select by the mask stores
//! the bit. A host may flush subnormal floats to zero as a float compare
//! reads them, and a run may give either bit where that changes it. They
//! cover every test of the float and half compares, the class tests and
//! the integer compares of 16, 32 and 64 bits, signed and not, in the
//! short, long and SDWA encodings, with source modifiers, `op_sel`, SDWA
//! selections, signs and destinations, and constant sources, about
//! zeros, extremes, infinities, NaNs and subnormals; masks in VCC and in
//! SGPRs; `v_cmpx` narrowing EXEC for the instructions after it and for a
//! store, a compare under it clear in the lanes outside, and EXEC saved
//! and restored; masks of a wave of 64 lanes, folded; and what is
//! refused, by reason.

use std::cmp::Ordering;
use std::num::FpCategory;

use super::card::{LOADED, STORED, lowered};
use super::checks::{
    A, B, C, Case, D, HALF_SIGN, INTEGER_MODIFIERS, Mods, Want, check_all, check_folded,
    check_folded_wide, program, widened,
};
use crate::encode::{DPP, LITERAL, Random, SDWA, int, sdwa, sop1, vop1, vop3, vop3_three, vopc};

/// The SGPR the first long compare's mask goes to, the others after it.
const MASK: u32 = 20;

/// The SGPRs EXEC is saved in.
const SAVED: u32 = 28;

/// The SGPR code of `vcc_lo`.
const VCC_LO: u32 = 106;

/// The SGPR code of `exec_lo`.
const EXEC_LO: u32 = 126;

/// The mask each place of a check writes: VCC for the short encoding,
/// then an SGPR each.
const SGPRS: [u32; 4] = [VCC_LO, MASK, MASK + 1, MASK + 2];

/// The inline constant -1.
const MINUS_ONE: u32 = 193;

/// The inline constant -16.
const MINUS_SIXTEEN: u32 = 208;

/// The inline constant 1.0.
const INLINE_ONE: u32 = 242;

/// The SDWA selection of byte 1.
const BYTE_ONE: u32 = 1;

/// The SDWA selection of the low word.
const LOW_WORD: u32 = 4;

/// The SDWA selection of the high word.
const HIGH_WORD: u32 = 5;

/// The SDWA selection of the whole dword.
const DWORD: u32 = 6;

/// The SDWA bit that sends a compare's mask to the SGPR in bits 8 to 14
/// rather than to VCC.
const SDWA_SGPR: u32 = 1 << 15;

/// The SDWA bit negating source 0.
const SDWA_NEGATE_FIRST: u32 = 1 << 20;

/// The SDWA bit taking source 0's absolute value.
const SDWA_ABS_FIRST: u32 = 1 << 21;

/// The SDWA bit taking source 1's absolute value.
const SDWA_ABS_SECOND: u32 = 1 << 29;

/// The sign of a float.
const FLOAT_SIGN: u32 = 0x8000_0000;

/// The bit that makes a float NaN quiet.
const FLOAT_QUIET: u32 = 0x0040_0000;

/// The bit that makes a half NaN quiet.
const HALF_QUIET: u32 = 0x0200;

/// The half 1.0.
const HALF_ONE: u32 = 0x3C00;

/// The bits of -π.
const MINUS_PI: u32 = 0xC049_0FDB;

/// The class mask of the NaNs.
const NANS: u32 = 3;

/// The class mask of the infinities.
const INFINITIES: u32 = 0x204;

/// A literal of a 64-bit compare, its sign set.
const PAIR_LITERAL: u32 = 0x8000_0001;

/// The stride that scatters a cross product over the lanes, so that the
/// first lanes, which also fold, mix its values.
const SCATTER: usize = 97;

/// The tests of the float compares, in opcode order.
const FLOAT_TESTS: [&str; 16] = [
    "f", "lt", "eq", "le", "gt", "lg", "ge", "o", "u", "nge", "nlg", "ngt", "nle", "neq", "nlt",
    "tru",
];

/// The tests of the 32- and 64-bit integer compares.
const INTEGER_TESTS: [&str; 8] = ["f", "lt", "eq", "le", "gt", "ne", "ge", "t"];

/// The tests of the 16-bit integer compares.
const SHORT_TESTS: [&str; 6] = ["lt", "eq", "le", "gt", "ne", "ge"];

/// The labels of the float compare cases.
const FLOAT_CASES: [&str; 4] = [
    "floats f to le",
    "floats gt to o",
    "floats u to ngt",
    "floats nle to tru",
];

/// The labels of the half compare cases.
const HALF_CASES: [&str; 4] = [
    "halves f to le",
    "halves gt to o",
    "halves u to ngt",
    "halves nle to tru",
];

/// The labels of the 32-bit integer compare cases.
const WORD_CASES: [&str; 4] = ["u32 f to le", "u32 gt to t", "i32 f to le", "i32 gt to t"];

/// The labels of the 16-bit integer compare cases.
const SHORT_CASES: [&str; 3] = [
    "u16 lt to gt",
    "u16 ne and ge, i16 lt and eq",
    "i16 le to ge",
];

/// The labels of the 64-bit integer compare cases.
const PAIR_CASES: [&str; 4] = ["u64 f to le", "u64 gt to t", "i64 f to le", "i64 gt to t"];

/// Floats about every edge a compare has: zeros of both signs, 1, -1 and
/// the float after 1, the largest floats, infinities, NaNs quiet and
/// signalling, with payloads and a sign, subnormals, the least normal
/// float and π.
const FLOATS: [u32; 16] = [
    0x0000_0000,
    0x8000_0000,
    0x3F80_0000,
    0xBF80_0000,
    0x3F80_0001,
    0x7F7F_FFFF,
    0xFF7F_FFFF,
    0x7F80_0000,
    0xFF80_0000,
    0x7FC0_0000,
    0xFFC0_0001,
    0x7F80_0001,
    0x0000_0001,
    0x807F_FFFF,
    0x0080_0000,
    0x4049_0FDB,
];

/// The halves of [`FLOATS`]' kinds.
const HALVES: [u32; 16] = [
    0x0000, 0x8000, 0x3C00, 0xBC00, 0x3C01, 0x7BFF, 0xFBFF, 0x7C00, 0xFC00, 0x7E00, 0xFE01, 0x7C01,
    0x0001, 0x83FF, 0x0400, 0x4248,
];

/// Floats of every class: signalling and quiet NaNs of both signs and
/// with every payload bit, infinities, normal and subnormal floats of
/// both signs at their edges, and zeros.
const CLASSED: [u32; 16] = [
    0x7F80_0001,
    0xFFBF_FFFF,
    0x7FC0_0000,
    0xFFC0_0001,
    0xFF80_0000,
    0xBF80_0000,
    0x807F_FFFF,
    0x8000_0000,
    0x0000_0000,
    0x0000_0001,
    0x0080_0000,
    0x7F7F_FFFF,
    0x7F80_0000,
    0x3F80_0000,
    0x8000_0001,
    0x7FFF_FFFF,
];

/// The halves of [`CLASSED`]' kinds.
const HALF_CLASSED: [u32; 16] = [
    0x7C01, 0xFDFF, 0x7E00, 0xFE01, 0xFC00, 0xBC00, 0x83FF, 0x8000, 0x0000, 0x0001, 0x0400, 0x7BFF,
    0x7C00, 0x3C00, 0x8001, 0x7FFF,
];

/// Class masks: each class alone, every class, none, every other one and
/// only bits above the classes.
const CLASS_MASKS: [u32; 14] = [
    1,
    2,
    4,
    8,
    0x10,
    0x20,
    0x40,
    0x80,
    0x100,
    0x200,
    0x3FF,
    0,
    0x155,
    0xFFFF_FC00,
];

/// Dwords about every edge of a 32-bit compare, signed and not, and of
/// the byte and word SDWA picks, with and without their signs.
const WORDS: [u32; 12] = [
    0,
    1,
    2,
    0x7FFF_FFFF,
    0x8000_0000,
    0x8000_0001,
    0xFFFF_FFFF,
    0xFFFF_FFFE,
    0x0000_FFFF,
    0x0001_0000,
    0x0000_80FF,
    0xFF7F_0080,
];

/// Halves about every edge of a 16-bit compare, signed and not.
const SHORTS: [u32; 12] = [
    0, 1, 2, 0x7FFF, 0x8000, 0x8001, 0xFFFF, 0xFFFE, 0x00FF, 0x0100, 0x1234, 0xFEDC,
];

/// 64-bit integers about every edge of a 64-bit compare, signed and not:
/// high dwords that differ, and equal ones whose low dwords differ in
/// their sign.
const LONGS: [u64; 11] = [
    0,
    1,
    u64::MAX,
    1 << 63,
    (1 << 63) - 1,
    1 << 32,
    0xFFFF_FFFF,
    0xFFFF_FFFF_0000_0000,
    0x8000_0000_FFFF_FFFF,
    0x7FFF_FFFF_0000_0000,
    0x0000_0001_8000_0000,
];

/// The modifiers of each place's float check: none, none, the first's
/// absolute value and the second negated, and the first negated and the
/// second's absolute value.
const FLOAT_MODS: [Mods; 4] = [
    Mods::NONE,
    Mods::NONE,
    Mods {
        abs: 1,
        neg: 2,
        ..Mods::NONE
    },
    Mods {
        abs: 2,
        neg: 1,
        ..Mods::NONE
    },
];

/// Which halves each place's half check reads, the high one where set.
const HALF_HIGHS: [[bool; 2]; 4] = [[false, false], [true, true], [true, false], [true, false]];

/// The modifiers of each place's class check: none, the absolute value,
/// the negation, and both.
const CLASS_MODS: [Mods; 4] = [
    Mods::NONE,
    Mods {
        abs: 1,
        ..Mods::NONE
    },
    Mods {
        neg: 1,
        ..Mods::NONE
    },
    Mods {
        abs: 1,
        neg: 1,
        ..Mods::NONE
    },
];

/// What a lane stores for a compare, from its dwords.
type Holds = Box<dyn Fn([u32; 4]) -> Want>;

/// A compare by name, with its test and whether its integers are signed.
struct Named {
    /// Its name.
    name: String,
    /// Its test.
    test: &'static str,
    /// Whether its integers are signed.
    signed: bool,
}

/// A compare checked in each lane.
struct Check {
    /// Its words.
    words: Vec<u32>,
    /// The SGPR its mask goes to.
    mask: u32,
    /// What a lane stores for it, from its dwords.
    holds: Holds,
}

impl Check {
    /// `name` of `src0` and VGPR `vsrc1` in the short encoding, its mask
    /// in VCC.
    fn short(
        name: &str,
        src0: u32,
        vsrc1: u32,
        holds: impl Fn([u32; 4]) -> Want + 'static,
    ) -> Self {
        Self {
            words: vec![vopc(name, src0, vsrc1)],
            mask: VCC_LO,
            holds: Box::new(holds),
        }
    }

    /// `name` of `sources` in the long encoding with `mods` and the
    /// `op_sel` bits `opsel`, its mask in `sdst`.
    fn long(
        name: &str,
        sdst: u32,
        [src0, src1]: [u32; 2],
        (mods, opsel): (Mods, u32),
        holds: impl Fn([u32; 4]) -> Want + 'static,
    ) -> Self {
        let [head, tail] = vop3(name, sdst, src0, src1);
        Self {
            words: mods.on([head | (opsel << 11), tail]),
            mask: sdst,
            holds: Box::new(holds),
        }
    }

    /// `name` of VGPRs 2 and 3 with SDWA: their selections, the sign
    /// extension bits `sext` and the modifier bits `extra`; its mask in
    /// `sdst`, or in VCC for none.
    fn sub_dword(
        name: &str,
        sdst: Option<u32>,
        (selections, sext, extra): ([u32; 2], u32, u32),
        holds: impl Fn([u32; 4]) -> Want + 'static,
    ) -> Self {
        let destination = sdst.map_or(0, |sgpr| SDWA_SGPR | (sgpr << 8));
        Self {
            words: vec![
                vopc(name, SDWA, LOADED + 1),
                sdwa(LOADED, [0, 0], selections, sext) | destination | extra,
            ],
            mask: sdst.unwrap_or(VCC_LO),
            holds: Box::new(holds),
        }
    }

    /// The same with the literal `literal` after its words.
    #[must_use]
    fn then(mut self, literal: u32) -> Self {
        self.words.push(literal);
        self
    }
}

/// Whether the float compare `test` holds of `a` and `b` as the ISA
/// defines it: `lg` ordered and unequal, and each n form the negation of
/// its test, so true where the two are unordered.
fn float_holds(test: &str, a: f32, b: f32) -> bool {
    let order = a.partial_cmp(&b);
    let less = order == Some(Ordering::Less);
    let equal = order == Some(Ordering::Equal);
    let greater = order == Some(Ordering::Greater);
    match test {
        "f" => false,
        "lt" => less,
        "eq" => equal,
        "le" => less || equal,
        "gt" => greater,
        "lg" => less || greater,
        "ge" => greater || equal,
        "o" => order.is_some(),
        "u" => order.is_none(),
        "nge" => !(greater || equal),
        "nlg" => !(less || greater),
        "ngt" => !greater,
        "nle" => !(less || equal),
        "neq" => !equal,
        "nlt" => !less,
        "tru" => true,
        _ => panic!("no float test {test}"),
    }
}

/// The bit a compare stores, 1 where it `holds`.
fn bit(holds: bool) -> Want {
    Want::Bits(u32::from(holds))
}

/// The float `x`, a subnormal one flushed to a zero of its sign as a host
/// may flush it.
fn flushed(x: f32) -> f32 {
    if x.is_subnormal() {
        0.0_f32.copysign(x)
    } else {
        x
    }
}

/// `exact`, or `flushed` on a run where the two differ.
fn either(exact: u32, flushed: u32) -> Want {
    if exact == flushed {
        Want::Bits(exact)
    } else {
        Want::Flushed(exact, flushed)
    }
}

/// The bit of the float compare `test` of `a` and `b`, either with
/// subnormal floats flushed where a run may flush them.
fn float_bit(test: &str, a: f32, b: f32) -> Want {
    let exact = float_holds(test, a, b);
    let flush = float_holds(test, flushed(a), flushed(b));
    either(u32::from(exact), u32::from(flush))
}

/// Whether the integer compare `test` holds of two operands, the first
/// `order` to the second.
fn integer_holds(test: &str, order: Ordering) -> bool {
    match test {
        "f" => false,
        "lt" => order.is_lt(),
        "eq" => order.is_eq(),
        "le" => order.is_le(),
        "gt" => order.is_gt(),
        "ne" => order.is_ne(),
        "ge" => order.is_ge(),
        "t" => true,
        _ => panic!("no integer test {test}"),
    }
}

/// How `a` is ordered to `b` as integers of their low `bits` bits, signed
/// when `signed`.
fn ordered(a: u64, b: u64, bits: u32, signed: bool) -> Ordering {
    let [a, b] = [a, b].map(|x| x << (64 - bits));
    if signed {
        a.cast_signed().cmp(&b.cast_signed())
    } else {
        a.cmp(&b)
    }
}

/// The class `v_cmp_class_f32` numbers the float `bits` with: 0 a
/// signalling NaN and 1 a quiet one, then -infinity, a negative normal
/// float, a negative subnormal one and -0 from 2 to 5, and their positive
/// forms from 9 down to 6.
fn float_class(bits: u32) -> u32 {
    let x = f32::from_bits(bits);
    let class = match x.classify() {
        FpCategory::Nan => return u32::from(bits & FLOAT_QUIET != 0),
        FpCategory::Zero => 6,
        FpCategory::Subnormal => 7,
        FpCategory::Normal => 8,
        FpCategory::Infinite => 9,
    };
    if x.is_sign_negative() {
        11 - class
    } else {
        class
    }
}

/// The class `v_cmp_class_f16` numbers the half `bits` with, as
/// [`float_class`] numbers a float's.
fn half_class(bits: u32) -> u32 {
    let exponent = (bits >> 10) & 0x1F;
    let fraction = bits & 0x3FF;
    let class = match (exponent, fraction) {
        (0x1F, 0) => 9,
        (0x1F, _) => return u32::from(bits & HALF_QUIET != 0),
        (0, 0) => 6,
        (0, _) => 7,
        _ => 8,
    };
    if bits & HALF_SIGN == 0 {
        class
    } else {
        11 - class
    }
}

/// Whether the class mask `mask` has the bit of the class `class`.
const fn in_class(mask: u32, class: u32) -> bool {
    (mask >> class) & 1 == 1
}

/// The bits `bits`, whose sign bit is `sign`, as source 0 reads them:
/// their absolute value, then negated, as `mods` says.
const fn signed_bits(bits: u32, sign: u32, mods: Mods) -> u32 {
    let size = if mods.abs & 1 == 1 {
        bits & !sign
    } else {
        bits
    };
    if mods.neg & 1 == 1 { size ^ sign } else { size }
}

/// The dword `x` as the SDWA selection `select` reads it: a byte or a
/// word moved down, extended by its sign when `sext`, or the dword.
const fn selected(x: u32, select: u32, sext: bool) -> u32 {
    let (at, bits) = match select {
        0..=3 => (8 * select, 8),
        4 | 5 => (16 * (select - 4), 16),
        _ => return x,
    };
    let field = (x >> at) & ((1 << bits) - 1);
    if sext && field >> (bits - 1) == 1 {
        field | (u32::MAX << bits)
    } else {
        field
    }
}

/// The low half of `x`, or the high one when `high`.
const fn half(x: u32, high: bool) -> u32 {
    if high { x >> 16 } else { x & 0xFFFF }
}

/// The 64-bit integer whose dwords are `low` and `high`.
fn joined(low: u32, high: u32) -> u64 {
    (u64::from(high) << 32) | u64::from(low)
}

/// The dwords of `x`, the low one first.
fn split(x: u64) -> [u32; 2] {
    [x & u64::from(u32::MAX), x >> 32].map(|dword| u32::try_from(dword).unwrap())
}

/// Every pair of a value of `first` and one of `second`, scattered so
/// that the first lanes, which also fold, mix them.
fn crossed<T: Copy>(first: &[T], second: &[T]) -> Vec<[T; 2]> {
    let count = first.len() * second.len();
    (0..count)
        .map(|index| {
            let at = index * SCATTER % count;
            [first[at / second.len()], second[at % second.len()]]
        })
        .collect()
}

/// Lanes whose first two dwords hold in their low halves every pair of
/// `pool`, and in their high halves every pair again in another order.
fn halved(pool: &[u32]) -> Vec<[u32; 4]> {
    let low = crossed(pool, pool);
    low.iter()
        .enumerate()
        .map(|(index, &[a, b])| {
            let [c, d] = low[(index * 7 + 3) % low.len()];
            [a | (c << 16), b | (d << 16), 0, 0]
        })
        .collect()
}

/// The compares of each of `kinds`, signed or not, for each of `tests`.
fn named(kinds: &[(&str, bool)], tests: &[&'static str]) -> Vec<Named> {
    kinds
        .iter()
        .flat_map(|&(kind, signed)| {
            tests.iter().map(move |&test| Named {
                name: format!("v_cmp_{test}_{kind}"),
                test,
                signed,
            })
        })
        .collect()
}

/// A select of 1 into `stored` where the mask in the SGPR `mask` has the
/// lane's bit, else of 0.
fn select(stored: u32, mask: u32) -> [u32; 2] {
    vop3_three("v_cndmask_b32", stored, int(0), int(1), mask)
}

/// The case `label`: each of `checks`, its mask selected into the next of
/// VGPRs 6 to 9, run in `lanes`.
fn case(label: &'static str, checks: Vec<Check>, lanes: Vec<[u32; 4]>) -> Case {
    let mut body = Vec::new();
    let mut tests = Vec::new();
    for (check, stored) in checks.into_iter().zip(STORED..) {
        body.extend(check.words);
        body.extend(select(stored, check.mask));
        tests.push(check.holds);
    }
    Case::dwords(label, body, lanes, move |lane| {
        let mut wanted = [Want::Bits(lane[3]); 4];
        for (want, holds) in wanted.iter_mut().zip(&tests) {
            *want = holds(lane);
        }
        wanted
    })
}

/// The cases of `compares`, four to a case labelled from `labels`, each
/// made by `check` in its place in the case and run in `lanes`.
fn cases_of(
    compares: &[Named],
    labels: &[&'static str],
    lanes: &[[u32; 4]],
    check: fn(&Named, usize) -> Check,
) -> Vec<Case> {
    assert_eq!(compares.len(), 4 * labels.len());
    compares
        .chunks(4)
        .zip(labels)
        .map(|(chunk, &label)| {
            let checks = chunk
                .iter()
                .enumerate()
                .map(|(place, compare)| check(compare, place))
                .collect();
            case(label, checks, lanes.to_vec())
        })
        .collect()
}

/// Checks each of `cases` folded on constants at the dwords `folding`,
/// then run.
fn checked(cases: &[Case], folding: &[usize]) {
    for case in cases {
        check_folded(case, folding);
    }
    check_all(cases);
}

/// The float compare `compare` of the lane's first two dwords in place
/// `place`: short; long; long of the first's absolute value and the
/// second negated; and SDWA of the first negated and the second's
/// absolute value, to an SGPR.
fn float_check(compare: &Named, place: usize) -> Check {
    let (name, test) = (compare.name.as_str(), compare.test);
    let mods = FLOAT_MODS[place];
    let holds = move |[a, b, ..]: [u32; 4]| {
        let [x, y] = [a, b].map(f32::from_bits);
        float_bit(test, mods.source(x, 0), mods.source(y, 1))
    };
    match place {
        0 => Check::short(name, A, LOADED + 1, holds),
        1 | 2 => Check::long(name, SGPRS[place], [A, B], (mods, 0), holds),
        _ => Check::sub_dword(
            name,
            Some(SGPRS[place]),
            ([DWORD, DWORD], 0, SDWA_NEGATE_FIRST | SDWA_ABS_SECOND),
            holds,
        ),
    }
}

/// The half compare `compare` of halves of the lane's first two dwords in
/// place `place`: short of the low halves; long of the high halves; long
/// of the first's high half and the second's low one with modifiers; and
/// SDWA of the same with modifiers, to an SGPR.
fn half_check(compare: &Named, place: usize) -> Check {
    let (name, test) = (compare.name.as_str(), compare.test);
    let mods = FLOAT_MODS[place];
    let [first, second] = HALF_HIGHS[place];
    let holds = move |[a, b, ..]: [u32; 4]| {
        let [x, y] = [half(a, first), half(b, second)].map(widened);
        bit(float_holds(test, mods.source(x, 0), mods.source(y, 1)))
    };
    match place {
        0 => Check::short(name, A, LOADED + 1, holds),
        1 => Check::long(name, SGPRS[place], [A, B], (mods, 0b11), holds),
        2 => Check::long(name, SGPRS[place], [A, B], (mods, 0b01), holds),
        _ => Check::sub_dword(
            name,
            Some(SGPRS[place]),
            (
                [HIGH_WORD, LOW_WORD],
                0,
                SDWA_NEGATE_FIRST | SDWA_ABS_SECOND,
            ),
            holds,
        ),
    }
}

/// The 32-bit integer compare `compare` in place `place`: short and long
/// of the lane's first two dwords; long of the first and -1; and SDWA of
/// the first's byte 1 and the second's low word, each extended by its
/// sign, to an SGPR.
fn word_check(compare: &Named, place: usize) -> Check {
    let (name, test, signed) = (compare.name.as_str(), compare.test, compare.signed);
    let holds =
        move |x: u32, y: u32| bit(integer_holds(test, ordered(x.into(), y.into(), 32, signed)));
    match place {
        0 => Check::short(name, A, LOADED + 1, move |[a, b, ..]| holds(a, b)),
        1 => Check::long(
            name,
            SGPRS[place],
            [A, B],
            (Mods::NONE, 0),
            move |[a, b, ..]| holds(a, b),
        ),
        2 => Check::long(
            name,
            SGPRS[place],
            [A, MINUS_ONE],
            (Mods::NONE, 0),
            move |[a, ..]| holds(a, u32::MAX),
        ),
        _ => Check::sub_dword(
            name,
            Some(SGPRS[place]),
            ([BYTE_ONE, LOW_WORD], 0b11, 0),
            move |[a, b, ..]| holds(selected(a, BYTE_ONE, true), selected(b, LOW_WORD, true)),
        ),
    }
}

/// The 16-bit integer compare `compare` in place `place`: short of the
/// low halves of the lane's first two dwords; long of their high halves;
/// SDWA of the first's high half and the second's low one, to an SGPR;
/// and long of the first's high half and -1.
fn short_check(compare: &Named, place: usize) -> Check {
    let (name, test, signed) = (compare.name.as_str(), compare.test, compare.signed);
    let holds =
        move |x: u32, y: u32| bit(integer_holds(test, ordered(x.into(), y.into(), 16, signed)));
    match place {
        0 => Check::short(name, A, LOADED + 1, move |[a, b, ..]| {
            holds(half(a, false), half(b, false))
        }),
        1 => Check::long(
            name,
            SGPRS[place],
            [A, B],
            (Mods::NONE, 0b11),
            move |[a, b, ..]| holds(half(a, true), half(b, true)),
        ),
        2 => Check::sub_dword(
            name,
            Some(SGPRS[place]),
            ([HIGH_WORD, LOW_WORD], 0, 0),
            move |[a, b, ..]| holds(half(a, true), half(b, false)),
        ),
        _ => Check::long(
            name,
            SGPRS[place],
            [A, MINUS_ONE],
            (Mods::NONE, 0b01),
            move |[a, ..]| holds(half(a, true), 0xFFFF),
        ),
    }
}

/// The 64-bit integer compare `compare` in place `place`: short and long
/// of the pairs in the lane's first two dwords and its last two; long of
/// the first pair and a literal, extended by its sign for a signed
/// compare; and short of -16 and the first pair.
fn pair_check(compare: &Named, place: usize) -> Check {
    let (name, test, signed) = (compare.name.as_str(), compare.test, compare.signed);
    let holds = move |x: u64, y: u64| bit(integer_holds(test, ordered(x, y, 64, signed)));
    let literal = joined(PAIR_LITERAL, if signed { u32::MAX } else { 0 });
    match place {
        0 => Check::short(name, A, LOADED + 2, move |[a, b, c, d]| {
            holds(joined(a, b), joined(c, d))
        }),
        1 => Check::long(
            name,
            SGPRS[place],
            [A, C],
            (Mods::NONE, 0),
            move |[a, b, c, d]| holds(joined(a, b), joined(c, d)),
        ),
        2 => Check::long(
            name,
            SGPRS[place],
            [A, LITERAL],
            (Mods::NONE, 0),
            move |[a, b, ..]| holds(joined(a, b), literal),
        )
        .then(PAIR_LITERAL),
        _ => Check::short(name, MINUS_SIXTEEN, LOADED, move |[a, b, ..]| {
            holds((-16_i64).cast_unsigned(), joined(a, b))
        }),
    }
}

/// Every float compare in lanes of every pair of [`FLOATS`]; and compares
/// of floats with constants: SDWA to VCC, long of an inline constant,
/// short of a literal and long of a negated float and inline 0. Run, and
/// folded where no modifier takes a float's absolute value or negates it,
/// as the host's do not fold.
#[test]
fn float_compares() {
    let lanes: Vec<[u32; 4]> = crossed(&FLOATS, &FLOATS)
        .into_iter()
        .map(|[a, b]| [a, b, b, a])
        .collect();
    let compares = named(&[("f32", false)], &FLOAT_TESTS);
    let cases = cases_of(&compares, &FLOAT_CASES, &lanes, float_check);
    let constants = vec![
        Check::sub_dword(
            "v_cmp_gt_f32",
            None,
            ([DWORD, DWORD], 0, 0),
            |[a, b, ..]| float_bit("gt", f32::from_bits(a), f32::from_bits(b)),
        ),
        Check::long(
            "v_cmp_le_f32",
            MASK,
            [A, INLINE_ONE],
            (Mods::NONE, 0),
            |[a, ..]| float_bit("le", f32::from_bits(a), 1.0),
        ),
        Check::short("v_cmp_lg_f32", LITERAL, LOADED + 1, |[_, b, ..]| {
            float_bit("lg", f32::from_bits(MINUS_PI), f32::from_bits(b))
        })
        .then(MINUS_PI),
        Check::long(
            "v_cmp_u_f32",
            MASK + 1,
            [A, int(0)],
            (CLASS_MODS[2], 0),
            |[a, ..]| float_bit("u", -f32::from_bits(a), 0.0),
        ),
    ];
    checked(&cases, &[0, 1]);
    checked(
        &[case("floats and constants", constants, lanes)],
        &[0, 1, 2],
    );
}

/// Every half compare in lanes whose low and high halves each hold every
/// pair of [`HALVES`], run; a half widened does not fold.
#[test]
fn half_compares() {
    let compares = named(&[("f16", false)], &FLOAT_TESTS);
    check_all(&cases_of(
        &compares,
        &HALF_CASES,
        &halved(&HALVES),
        half_check,
    ));
}

/// The class tests in lanes of a float of every class and each of
/// [`CLASS_MASKS`]: short, and long of the float's absolute value, of it
/// negated and of its absolute value negated; of the low half or the high
/// one, picked by `op_sel` or SDWA, of dwords holding halves of every
/// class, with their signs changed, and of 1.0 negated; and of constant
/// masks and a constant float, and SDWA's negation. Folded and run.
#[test]
fn class_tests() {
    let floats: Vec<[u32; 4]> = crossed(&CLASSED, &CLASS_MASKS)
        .into_iter()
        .map(|[x, mask]| [x, mask, x, mask])
        .collect();
    let halves: Vec<[u32; 4]> = crossed(&HALF_CLASSED, &CLASS_MASKS)
        .into_iter()
        .enumerate()
        .map(|(index, [x, mask])| {
            let high = HALF_CLASSED[(index * 5 + 3) % HALF_CLASSED.len()];
            [x | (high << 16), mask, 0, 0]
        })
        .collect();
    let float_checks = CLASS_MODS
        .into_iter()
        .enumerate()
        .map(|(place, mods)| {
            let holds = move |[a, b, ..]: [u32; 4]| {
                bit(in_class(b, float_class(signed_bits(a, FLOAT_SIGN, mods))))
            };
            match place {
                0 => Check::short("v_cmp_class_f32", A, LOADED + 1, holds),
                _ => Check::long("v_cmp_class_f32", SGPRS[place], [A, B], (mods, 0), holds),
            }
        })
        .collect();
    let half_checks = vec![
        Check::short("v_cmp_class_f16", A, LOADED + 1, |[a, b, ..]| {
            bit(in_class(b, half_class(half(a, false))))
        }),
        Check::long(
            "v_cmp_class_f16",
            MASK,
            [A, B],
            (CLASS_MODS[2], 0b01),
            |[a, b, ..]| bit(in_class(b, half_class(half(a, true) ^ HALF_SIGN))),
        ),
        Check::sub_dword(
            "v_cmp_class_f16",
            Some(MASK + 1),
            ([HIGH_WORD, DWORD], 0, SDWA_ABS_FIRST),
            |[a, b, ..]| bit(in_class(b, half_class(half(a, true) & !HALF_SIGN))),
        ),
        Check::long(
            "v_cmp_class_f16",
            MASK + 2,
            [INLINE_ONE, B],
            (CLASS_MODS[3], 0),
            |[_, b, ..]| bit(in_class(b, half_class(HALF_ONE | HALF_SIGN))),
        ),
    ];
    let constant_checks = vec![
        Check::long(
            "v_cmp_class_f32",
            MASK,
            [A, int(NANS)],
            (Mods::NONE, 0),
            |[a, ..]| bit(in_class(NANS, float_class(a))),
        ),
        Check::long(
            "v_cmp_class_f32",
            MASK + 1,
            [A, LITERAL],
            (Mods::NONE, 0),
            |[a, ..]| bit(in_class(INFINITIES, float_class(a))),
        )
        .then(INFINITIES),
        Check::short("v_cmp_class_f32", INLINE_ONE, LOADED + 1, |[_, b, ..]| {
            bit(in_class(b, float_class(1.0_f32.to_bits())))
        }),
        Check::sub_dword(
            "v_cmp_class_f32",
            Some(MASK + 2),
            ([DWORD, DWORD], 0, SDWA_NEGATE_FIRST),
            |[a, b, ..]| bit(in_class(b, float_class(a ^ FLOAT_SIGN))),
        ),
    ];
    let cases = [
        case("float classes", float_checks, floats.clone()),
        case("half classes", half_checks, halves),
        case("classes of constants", constant_checks, floats),
    ];
    checked(&cases, &[0, 1, 2, 3]);
}

/// Every 32-bit integer compare, signed and not, in lanes of every pair of
/// [`WORDS`], folded and run.
#[test]
fn word_compares() {
    let lanes: Vec<[u32; 4]> = crossed(&WORDS, &WORDS)
        .into_iter()
        .map(|[a, b]| [a, b, b, a])
        .collect();
    let compares = named(&[("u32", false), ("i32", true)], &INTEGER_TESTS);
    checked(
        &cases_of(&compares, &WORD_CASES, &lanes, word_check),
        &[0, 1, 2, 3],
    );
}

/// Every 16-bit integer compare, signed and not, in lanes whose low and
/// high halves each hold every pair of [`SHORTS`], folded and run.
#[test]
fn short_compares() {
    let compares = named(&[("u16", false), ("i16", true)], &SHORT_TESTS);
    let cases = cases_of(&compares, &SHORT_CASES, &halved(&SHORTS), short_check);
    checked(&cases, &[0, 1, 2, 3]);
}

/// Every 64-bit integer compare, signed and not, in lanes of every pair of
/// [`LONGS`], folded and run.
#[test]
fn pair_compares() {
    let lanes: Vec<[u32; 4]> = crossed(&LONGS, &LONGS)
        .into_iter()
        .map(|[a, b]| {
            let ([a0, a1], [b0, b1]) = (split(a), split(b));
            [a0, a1, b0, b1]
        })
        .collect();
    let compares = named(&[("u64", false), ("i64", true)], &INTEGER_TESTS);
    checked(
        &cases_of(&compares, &PAIR_CASES, &lanes, pair_check),
        &[0, 1, 2, 3],
    );
}

/// `v_cmpx` narrows EXEC to the lanes whose compare holds: a move after it
/// writes only those lanes, a copy of EXEC is the compare's mask and a
/// compare under it is clear in the other lanes; a long `v_cmpx` of a
/// negated source does the same; and EXEC saved before each and restored
/// after lets every lane store. Folded and run.
#[test]
fn compares_into_exec() {
    let mut random = Random(0x00C0_3E7C);
    let body = [
        vec![
            sop1("s_mov_b32", SAVED, EXEC_LO),
            vopc("v_cmpx_lt_f32", A, LOADED + 1),
            vop1("v_mov_b32", STORED, int(1)),
            sop1("s_mov_b32", MASK, EXEC_LO),
            vopc("v_cmp_gt_u32", C, LOADED + 3),
            sop1("s_mov_b32", EXEC_LO, SAVED),
        ],
        select(STORED + 1, MASK).to_vec(),
        select(STORED + 2, VCC_LO).to_vec(),
        CLASS_MODS[2].on(vop3("v_cmpx_class_f32", EXEC_LO, A, D)),
        vec![
            vop1("v_mov_b32", STORED + 3, int(1)),
            sop1("s_mov_b32", EXEC_LO, SAVED),
        ],
    ]
    .concat();
    let lanes = crossed(&FLOATS, &FLOATS)
        .into_iter()
        .map(|[a, b]| {
            let [c, d] = split(random.next());
            [a, b, c, d]
        })
        .collect();
    let case = Case::dwords("v_cmpx", body, lanes, |[a, b, c, d]| {
        let [x, y] = [a, b].map(f32::from_bits);
        let exact = float_holds("lt", x, y);
        let flush = float_holds("lt", flushed(x), flushed(y));
        let classed = in_class(d, float_class(a ^ FLOAT_SIGN));
        [
            either(if exact { 1 } else { d }, if flush { 1 } else { d }),
            either(exact.into(), flush.into()),
            either((exact && c > d).into(), (flush && c > d).into()),
            Want::Bits(if classed { 1 } else { d }),
        ]
    });
    check_folded(&case, &[0, 1, 2, 3]);
    check_all(&[case]);
}

/// A store after `v_cmpx` writes only the lanes whose compare holds, and
/// a long `v_cmpx` narrows them further: the other lanes store nothing.
#[test]
fn exec_guards_a_store() {
    let body = [
        vec![vopc("v_cmpx_ne_u32", A, LOADED + 1)],
        vop3("v_cmpx_class_f32", EXEC_LO, C, D).to_vec(),
    ]
    .concat();
    let lanes = crossed(&CLASSED, &CLASS_MASKS)
        .into_iter()
        .zip(0_u32..)
        .map(|([x, mask], index)| [index % 3, index % 2, x, mask])
        .collect();
    let case = Case::dwords("v_cmpx guarding a store", body, lanes, |[a, b, c, d]| {
        let stores = a != b && in_class(d, float_class(c));
        [Want::Bits(if stores { d } else { 0 }); 4]
    });
    check_all(&[case]);
}

/// In a wave of 64 lanes a mask is an SGPR pair: VCC, a long compare's
/// destination, an SDWA compare's, or EXEC saved and restored as a pair;
/// a select reads the lane's bit through it. Folded.
#[test]
fn wave64_masks() {
    let mut random = Random(0x0064_3E7C);
    let body = [
        vec![vopc("v_cmp_lt_u32", A, LOADED + 1)],
        select(STORED, VCC_LO).to_vec(),
        vop3("v_cmp_ge_i64", MASK, A, C).to_vec(),
        select(STORED + 1, MASK).to_vec(),
        vec![
            vopc("v_cmp_le_i16", SDWA, LOADED + 1),
            sdwa(LOADED, [0, 0], [HIGH_WORD, LOW_WORD], 0) | SDWA_SGPR | ((MASK + 2) << 8),
        ],
        select(STORED + 2, MASK + 2).to_vec(),
        vec![
            sop1("s_mov_b64", SAVED, EXEC_LO),
            vopc("v_cmpx_class_f32", A, LOADED + 1),
            vop1("v_mov_b32", STORED + 3, int(1)),
            sop1("s_mov_b64", EXEC_LO, SAVED),
        ],
    ]
    .concat();
    let lanes = crossed(&CLASSED, &CLASS_MASKS)
        .into_iter()
        .map(|[a, b]| {
            let [c, d] = split(random.next());
            [a, b, c, d]
        })
        .collect();
    let case = Case::dwords("wave64 masks", body, lanes, |[a, b, c, d]| {
        let shorts = ordered(half(a, true).into(), half(b, false).into(), 16, true);
        [
            bit(a < b),
            bit(ordered(joined(a, b), joined(c, d), 64, true).is_ge()),
            bit(shorts.is_le()),
            Want::Bits(if in_class(b, float_class(a)) { 1 } else { d }),
        ]
    });
    check_folded_wide(&case, &[0, 1, 2, 3]);
}

/// What the compares refuse, by reason: compares of doubles by name,
/// modifiers on integers and on a class's mask, SDWA on 64-bit operands,
/// a byte of a 16-bit operand, and a DPP compare.
#[test]
fn refuses_compares_it_does_not_take() {
    let selected = |words: Vec<u32>, mask: u32| [words, select(STORED, mask).to_vec()].concat();
    let modified = |name: &str, sources: [u32; 2], abs: u32, neg: u32| {
        let mods = Mods {
            abs,
            neg,
            ..Mods::NONE
        };
        selected(mods.on(vop3(name, MASK, sources[0], sources[1])), MASK)
    };
    let refusals = [
        (
            selected(vec![vopc("v_cmp_lt_f64", A, LOADED + 2)], VCC_LO),
            "v_cmp_lt_f64",
        ),
        (
            vec![vopc("v_cmpx_class_f64", A, LOADED + 2)],
            "v_cmpx_class_f64",
        ),
        (modified("v_cmp_lt_u32", [A, B], 1, 0), INTEGER_MODIFIERS),
        (modified("v_cmp_eq_i16", [A, B], 0, 2), INTEGER_MODIFIERS),
        (modified("v_cmp_gt_u64", [A, C], 0, 1), INTEGER_MODIFIERS),
        (modified("v_cmp_class_f32", [A, B], 2, 0), INTEGER_MODIFIERS),
        (
            selected(
                vec![
                    vopc("v_cmp_eq_u64", SDWA, LOADED + 2),
                    sdwa(LOADED, [0, 0], [DWORD, DWORD], 0),
                ],
                VCC_LO,
            ),
            "SDWA on a 64-bit operand",
        ),
        (
            selected(
                vec![
                    vopc("v_cmp_lt_u16", SDWA, LOADED + 1),
                    sdwa(LOADED, [0, 0], [BYTE_ONE, LOW_WORD], 0),
                ],
                VCC_LO,
            ),
            "a byte of a 16-bit operand",
        ),
        (
            selected(
                vec![
                    vopc("v_cmp_eq_u32", DPP, LOADED + 1),
                    LOADED | (0xB1 << 8) | (0xFF << 24),
                ],
                VCC_LO,
            ),
            "a DPP compare",
        ),
    ];
    for (body, reason) in refusals {
        let refusal = lowered(&program(&body), false).unwrap_err();
        assert_eq!(refusal.reason, reason, "{body:x?}");
    }
}
