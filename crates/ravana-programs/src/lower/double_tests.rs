//! The lane tests of doubles narrowed to floats: each lane's dwords taken
//! as doubles, every result held to the float nearest on WARP and on the
//! card, scaled and clamped where the modifiers say, and folded on
//! constants.

use super::card::{LOADED, STORED, lowered};
use super::checks::{A, B, C, Case, GROUP, Mods, Want, check_all, check_folded, program};
use crate::encode::{LITERAL, Random, SDWA, int, sdwa, vop1, vop3};

/// The bit of a dword's sign.
const SIGN: u32 = 0x8000_0000;

/// The bits of the quiet NaN a double's NaN becomes, the top of its
/// payload below them.
const QUIET_NAN: u32 = 0x7FC0_0000;

/// The source code of the inline constant 0.
const INLINE_ZERO: u32 = 128;

/// The source code of the inline constant -4.0.
const INLINE_MINUS_FOUR: u32 = 247;

/// The source code of the inline constant 1/(2π).
const INLINE_TURN: u32 = 248;

/// The high dword of the double nearest π, a literal's.
const PI_HIGH: u32 = 0x4009_21FB;

/// The SDWA selection of a whole dword.
const DWORD: u32 = 6;

/// Doubles about the floats' range: zeros and the least and largest
/// subnormal doubles; 1, the ties above it with an even and an odd last
/// place, and the doubles either side of a tie; the largest float, the
/// tie past it and the double below that, a negative double past it, and
/// 2^128; infinities and NaNs, quiet, signalling, with payloads and all
/// ones; the least subnormal float, the tie below it and the double past
/// that, a negative double below it, and the exponent below; the largest
/// subnormal float and the tie above it, the least normal float, 2^-127,
/// three times the least subnormal float and a tie after one.
const EDGES: [u64; 32] = [
    0x0000_0000_0000_0000,
    0x8000_0000_0000_0000,
    0x0000_0000_0000_0001,
    0x800F_FFFF_FFFF_FFFF,
    0x3FF0_0000_0000_0000,
    0xBFF0_0000_0000_0000,
    0x3FF0_0000_1000_0000,
    0x3FF0_0000_3000_0000,
    0x3FF0_0000_1000_0001,
    0x3FF0_0000_0FFF_FFFF,
    0x47EF_FFFF_E000_0000,
    0x47EF_FFFF_F000_0000,
    0x47EF_FFFF_EFFF_FFFF,
    0xC7EF_FFFF_F000_0001,
    0x47F0_0000_0000_0000,
    0x7FF0_0000_0000_0000,
    0xFFF0_0000_0000_0000,
    0x7FF8_0000_0000_0000,
    0xFFF0_0000_0000_0001,
    0x7FF4_0000_0000_0000,
    0x7FFF_FFFF_FFFF_FFFF,
    0x36A0_0000_0000_0000,
    0x3690_0000_0000_0000,
    0x3690_0000_0000_0001,
    0xB68F_FFFF_FFFF_FFFF,
    0x3680_0000_0000_0000,
    0x380F_FFFF_C000_0000,
    0x380F_FFFF_E000_0000,
    0x3810_0000_0000_0000,
    0x3800_0000_0000_0000,
    0x36B8_0000_0000_0000,
    0x36A8_0000_0000_0000,
];

/// The double's dwords, low first.
fn dwords(double: u64) -> [u32; 2] {
    [
        u32::try_from(double & 0xFFFF_FFFF).unwrap(),
        u32::try_from(double >> 32).unwrap(),
    ]
}

/// The float nearest the double whose dwords are `low` and `high`, as the
/// console's conversion gives it: to nearest even, subnormals kept, and a
/// NaN quiet with its sign and the top of its payload.
#[expect(
    clippy::cast_possible_truncation,
    reason = "the conversion rounds to nearest even as the console's does"
)]
fn nearest(low: u32, high: u32) -> f32 {
    let double = f64::from_bits((u64::from(high) << 32) | u64::from(low));
    if double.is_nan() {
        let payload = ((high & 0x000F_FFFF) << 3) | (low >> 29);
        return f32::from_bits((high & SIGN) | QUIET_NAN | payload);
    }
    double as f32
}

/// Doubles whose bits below a float's last place are exactly halfway, or
/// halfway with one lower bit set, of either sign and with random bits
/// above, for every exponent field that makes a subnormal float and some
/// that make normal ones.
fn ties(random: &mut Random) -> Vec<u64> {
    let mut made = Vec::new();
    for exponent in (874_u64..=900).chain([1000, 1149, 1150]) {
        let below = 29 + 897_u64.saturating_sub(exponent);
        for sticky in [false, true, false, true] {
            let fraction = random.next() & 0x000F_FFFF_FFFF_FFFF;
            let above = fraction >> below << below;
            let lower = if sticky {
                1 << random.below(below - 1)
            } else {
                0
            };
            let sign = random.next() & (1 << 63);
            made.push(sign | (exponent << 52) | above | (1 << (below - 1)) | lower);
        }
    }
    made
}

/// A random double, its exponent field from 860 to 1160 three times in
/// four, so that most fall about the floats' range.
fn random_double(random: &mut Random, index: usize) -> u64 {
    let bits = random.next();
    if index % 4 == 3 {
        return bits;
    }
    let exponent = 860 + random.below(301_u64);
    (bits & !(0x7FF << 52)) | (exponent << 52)
}

/// Lanes of two doubles each, low dwords first, from `doubles`, then
/// random ones from `fill` until the lanes fill whole groups.
fn lanes_of(mut doubles: Vec<u64>, fill: impl Fn(&mut Random, usize) -> u64) -> Vec<[u32; 4]> {
    let mut random = Random(0x9E37_79B9_7F4A_7C15);
    let mut index = 0;
    while doubles.len() < 8 * GROUP || !doubles.len().is_multiple_of(2 * GROUP) {
        doubles.push(fill(&mut random, index));
        index += 1;
    }
    doubles
        .chunks(2)
        .map(|pair| {
            let [[a, b], [c, d]] = [dwords(pair[0]), dwords(pair[1])];
            [a, b, c, d]
        })
        .collect()
}

/// The edges, ties and random doubles.
fn double_lanes() -> Vec<[u32; 4]> {
    let mut doubles = EDGES.to_vec();
    doubles.extend(ties(&mut Random(0x2545_F491_4F6C_DD1D)));
    lanes_of(doubles, random_double)
}

/// Doubles whose floats are normal even when halved, or zeros or
/// infinities: zeros, ones, halves, the largest float, the tie past it
/// and infinities, then random ones with exponent fields from 899 to
/// 1150.
fn scaled_lanes() -> Vec<[u32; 4]> {
    let doubles = vec![
        0x0000_0000_0000_0000,
        0x8000_0000_0000_0000,
        0x3FF0_0000_0000_0000,
        0xBFF0_0000_0000_0000,
        0x3FE0_0000_0000_0000,
        0xBFE0_0000_0000_0000,
        0x47EF_FFFF_E000_0000,
        0x47EF_FFFF_F000_0000,
        0x7FF0_0000_0000_0000,
        0xFFF0_0000_0000_0000,
    ];
    lanes_of(doubles, |random, _| {
        let exponent = 899 + random.below(252_u64);
        (random.next() & !(0x7FF << 52)) | (exponent << 52)
    })
}

/// The float nearest each double in each lane, both encodings, a pair
/// starting on an odd register, and the absolute value and negation
/// taken on the double's sign; folded on constants.
#[test]
fn floats_nearest_doubles() {
    let size = Mods {
        abs: 1,
        ..Mods::NONE
    };
    let negated = Mods {
        neg: 1,
        ..Mods::NONE
    };
    let body = [
        vec![
            vop1("v_cvt_f32_f64", STORED, A),
            vop1("v_cvt_f32_f64", STORED + 1, C),
        ],
        size.on(vop3("v_cvt_f32_f64", STORED + 2, B, 0)),
        negated.on(vop3("v_cvt_f32_f64", STORED + 3, C, 0)),
    ]
    .concat();
    let case = Case::dwords(
        "floats nearest doubles",
        body,
        double_lanes(),
        |[a, b, c, d]| {
            [
                Want::of(nearest(a, b)),
                Want::of(nearest(c, d)),
                Want::of(nearest(b, c & !SIGN)),
                Want::of(nearest(c, d ^ SIGN)),
            ]
        },
    );
    check_folded(&case, &[0, 1, 2, 3]);
    check_all(&[case]);
}

/// The float nearest a double scaled by each output modifier and
/// clamped, with the double's sign modified first.
#[test]
fn scaled_floats_of_doubles() {
    let doubled = Mods {
        omod: 1,
        ..Mods::NONE
    };
    let halved = Mods {
        abs: 1,
        neg: 1,
        omod: 3,
        ..Mods::NONE
    };
    let quadrupled = Mods {
        neg: 1,
        omod: 2,
        clamp: true,
        ..Mods::NONE
    };
    let body = [
        doubled.on(vop3("v_cvt_f32_f64", STORED, A, 0)),
        Mods::CLAMP.on(vop3("v_cvt_f32_f64", STORED + 1, C, 0)),
        halved.on(vop3("v_cvt_f32_f64", STORED + 2, A, 0)),
        quadrupled.on(vop3("v_cvt_f32_f64", STORED + 3, C, 0)),
    ]
    .concat();
    check_all(&[Case::dwords(
        "scaled and clamped floats of doubles",
        body,
        scaled_lanes(),
        move |[a, b, c, d]| {
            [
                doubled.plain(nearest(a, b)),
                Mods::CLAMP.plain(nearest(c, d)),
                halved.plain(nearest(a, b | SIGN)),
                quadrupled.plain(nearest(c, d ^ SIGN)),
            ]
        },
    )]);
}

/// The floats of the doubles the inline constants and a literal give,
/// folded and run.
#[test]
fn floats_of_double_constants() {
    let negated = Mods {
        neg: 1,
        ..Mods::NONE
    };
    let body = [
        vec![
            vop1("v_cvt_f32_f64", STORED, INLINE_ZERO),
            vop1("v_cvt_f32_f64", STORED + 1, INLINE_TURN),
            vop1("v_cvt_f32_f64", STORED + 2, LITERAL),
            PI_HIGH,
        ],
        negated.on(vop3("v_cvt_f32_f64", STORED + 3, INLINE_MINUS_FOUR, 0)),
    ]
    .concat();
    let case = Case::dwords("floats of double constants", body, double_lanes(), |_| {
        [
            Want::of(0.0),
            Want::of(nearest(0x6DC9_C882, 0x3FC4_5F30)),
            Want::of(nearest(0, PI_HIGH)),
            Want::of(4.0),
        ]
    });
    check_folded(&case, &[0, 1, 2, 3]);
    check_all(&[case]);
}

/// SDWA on the double and an inline integer read as one each refuse a
/// store of the result, by reason.
#[test]
fn refuses_doubles_it_does_not_take() {
    let refusals = [
        (
            vec![
                vop1("v_cvt_f32_f64", STORED, SDWA),
                sdwa(LOADED, [DWORD, 0], [DWORD, DWORD], 0),
            ],
            "SDWA on a 64-bit operand",
        ),
        (
            vec![vop1("v_cvt_f32_f64", STORED, int(1))],
            "a 64-bit float operand",
        ),
    ];
    for (body, reason) in refusals {
        let refusal = lowered(&program(&body), false).unwrap_err();
        assert_eq!(refusal.reason, reason, "{body:x?}");
    }
}
