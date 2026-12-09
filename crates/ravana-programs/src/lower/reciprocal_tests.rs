//! The reciprocal a rounding reads. On the bits, a quotient a few ULP off
//! is moved to the rounded reciprocal, the width that went wrong among
//! them, and zero, subnormals, infinities, NaNs and the largest exponents
//! keep it. The walk takes a reciprocal a rounding reads directly or
//! through one carrier, and not one a move hands on unrounded, one two
//! carriers away from the rounding, the integer divide's estimate, one a
//! rounding only overwrites under a narrowed EXEC, or one a multiply-add
//! only accumulates into. On WARP and the card a reciprocal a rounding
//! reads is the rounded one, and the rounding takes it.

use super::card::{
    LANES, LOADED, STORED, UAV_VIEW, gpus, lane_program, lanes_ran, validated, viewing,
};
use super::reciprocal::{quantized_reciprocals, rounded_bits};
use crate::encode::{int, vgpr, vop1, vop2, vopc};
use crate::prepare::prepare;

/// The rounded reciprocal of `x`, through 64-bit floats: rounding twice is
/// exact here, 53 bits being more than twice 24 and two.
fn rounded(x: f32) -> u32 {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "rounding to 32 bits is the point"
    )]
    let narrowed = (1.0 / f64::from(x)) as f32;
    narrowed.to_bits()
}

/// The values the bit tests take: the width that went wrong, 984, and its
/// neighbours, powers of two and their neighbours, where the reciprocal's
/// ULP changes, the ends of the range, and a spread of others.
fn values() -> Vec<f32> {
    let mut values = vec![984.0_f32, 992.0, 1000.0, 1.0, 2.0, 0.5, 3.0, 0.1, -7.3];
    values.extend([1.0_f32.next_up(), 2.0_f32.next_down(), 2.0_f32.next_up()]);
    values.extend([
        f32::MIN_POSITIVE,
        f32::MIN_POSITIVE * 1.5,
        2.0_f32.powi(124) * 1.7,
    ]);
    let mut state = 0x1234_5678_u32;
    for _ in 0..20_000 {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        let field = 1 + state % 251;
        values.push(f32::from_bits((state & 0x807F_FFFF) | (field << 23)));
    }
    values
}

/// Every normal quotient within 2.5 ULP of `1 / x`, the ULP taken at
/// `1 / x`, is moved to the rounded reciprocal; 1/984 one ULP high among
/// them.
#[test]
fn quotients_a_few_ulps_off_move_to_the_rounded_reciprocal() {
    for x in values() {
        let want = rounded(x);
        let exact = 1.0 / f64::from(x);
        let ulp = f64::from_bits(exact.abs().to_bits() >> 52 << 52) / f64::from(1_u32 << 23);
        for off in -6_i32..=6 {
            let r = want.wrapping_add_signed(off);
            let error = (f64::from(f32::from_bits(r)) - exact).abs();
            if r & 0x7F80_0000 != 0 && error <= 2.5 * ulp {
                assert_eq!(rounded_bits(x.to_bits(), r), want, "1/{x:e}, {off} off");
            }
        }
    }
    assert_eq!(rounded_bits(984.0_f32.to_bits(), 0x3A85_3409), 0x3A85_3408);
    assert_eq!(rounded_bits(2.0_f32.to_bits(), 0x3EFF_FFFB), 0x3F00_0000);
}

/// Zero, subnormals, infinities, NaNs and exponents past the largest the
/// correction takes keep the quotient as it is, even one a step off.
#[test]
fn the_edges_keep_the_quotient() {
    let edges = [
        0.0_f32,
        -0.0,
        f32::from_bits(0x0001_0000),
        f32::INFINITY,
        f32::NAN,
        2.0_f32.powi(125),
        f32::MAX,
    ];
    for x in edges {
        let r = (1.0 / x).to_bits();
        assert_eq!(rounded_bits(x.to_bits(), r), r, "1/{x:e}");
    }
    let x = 1.5 * 2.0_f32.powi(125);
    let r = rounded(x) + 1;
    assert_eq!(rounded_bits(x.to_bits(), r), r, "1/{x:e}, one off");
}

/// Whether the walk takes the reciprocal `reciprocal` of the lane's first
/// dword into v6, followed by `then`, in a lane program.
fn walked(reciprocal: &str, then: &[u32]) -> bool {
    let body = [vec![vop1(reciprocal, STORED, vgpr(LOADED))], then.to_vec()].concat();
    let words = lane_program(&body, &[STORED], None);
    let prepared = prepare(&viewing(&words, UAV_VIEW, LANES)).unwrap();
    !quantized_reciprocals(&prepared.program).is_empty()
}

/// A reciprocal a ceiling reads directly or after one multiply is taken;
/// one a move hands on after a multiply, one two multiplies away from the
/// ceiling, and the integer divide's estimate are not.
#[test]
fn the_walk_takes_a_rounding_one_carrier_away() {
    let multiply = vop2("v_mul_f32", STORED, vgpr(LOADED + 1), STORED);
    let ceiling = vop1("v_ceil_f32", STORED + 1, vgpr(STORED));
    let moved = vop1("v_mov_b32", STORED + 1, vgpr(STORED));
    assert!(walked("v_rcp_f32", &[multiply, ceiling]));
    assert!(walked("v_rcp_f32", &[ceiling]));
    assert!(!walked("v_rcp_f32", &[multiply, moved]));
    assert!(!walked("v_rcp_f32", &[multiply, multiply, ceiling]));
    assert!(!walked("v_rcp_iflag_f32", &[multiply, ceiling]));
}

/// A ceiling that writes the reciprocal's register under a narrowed EXEC
/// reads it only as the old value the other lanes keep, and a multiply-add
/// reads it only as its accumulator: neither is taken.
#[test]
fn the_walk_follows_source_operands_alone() {
    let narrowed = vopc("v_cmpx_lt_f32", int(0), LOADED + 1);
    let overwritten = vop1("v_ceil_f32", STORED, vgpr(LOADED + 2));
    let accumulated = vop2("v_fmac_f32", STORED, vgpr(LOADED + 1), LOADED + 2);
    let ceiling = vop1("v_ceil_f32", STORED + 1, vgpr(STORED));
    assert!(!walked("v_rcp_f32", &[narrowed, overwritten]));
    assert!(!walked("v_rcp_f32", &[accumulated, ceiling]));
    assert!(walked("v_rcp_f32", &[narrowed, ceiling]));
}

/// The widths of the card test's lanes: the one that went wrong, 984, and
/// others, each lane taking the ceiling of twice the width over the width.
const WIDTHS: [f32; 32] = [
    984.0, 1968.0, 3.0, 7.0, 0.1, 1000.0, 1.0, 2.0, 10.0, 100.0, 4093.0, 0.3, 1.5, 6.0, 12.0, 24.0,
    48.0, 96.0, 1023.0, 2047.0, 4095.0, 8191.0, 1.0e6, 1.0e-3, 33.0, 65.0, 129.0, 257.0, 513.0,
    1025.0, 2049.0, 4097.0,
];

/// On WARP and the card each lane stores the reciprocal of its width, which
/// a ceiling reads after a multiply, and that ceiling of twice the width
/// times the reciprocal: the rounded reciprocal, and a ceiling of 2 for the
/// width that went wrong.
#[test]
fn a_reciprocal_a_rounding_reads_is_the_rounded_one() {
    let body = [
        vop1("v_rcp_f32", STORED, vgpr(LOADED)),
        vop2("v_mul_f32", STORED + 1, vgpr(LOADED + 1), STORED),
        vop1("v_ceil_f32", STORED + 1, vgpr(STORED + 1)),
    ];
    let output = validated(&viewing(
        &lane_program(&body, &[STORED], None),
        UAV_VIEW,
        LANES,
    ));
    let lanes: Vec<[u32; 4]> = WIDTHS
        .iter()
        .map(|&width| [width.to_bits(), (2.0 * width).to_bits(), 0, 0])
        .collect();
    for mut gpu in gpus() {
        let ran = lanes_ran(&mut gpu, &output, [0; 4], &lanes, 1);
        for (got, &width) in ran.iter().zip(&WIDTHS) {
            let reciprocal = rounded(width);
            let ceiling = (f32::from_bits(reciprocal) * (2.0 * width)).ceil();
            let expected = vec![reciprocal, ceiling.to_bits(), 0, 0];
            assert_eq!(got, &expected, "width {width}");
        }
    }
    let wrong = (f32::from_bits(rounded(984.0)) * 1968.0).ceil();
    assert!((wrong - 2.0).abs() < f32::EPSILON);
}
