//! The vector ALU's float tests: every float operation gives in each lane
//! what a model of the ISA gives, on WARP and on the card, lowered for a
//! host with none of the float forms; lowered for an NVIDIA host it gives
//! the same on an NVIDIA card, and lowered for an RDNA host the validator
//! takes it. Sums, products, roundings, conversions and the forms spelled
//! out are exact; the host's reciprocals, roots, logarithms, powers, sines
//! and cosines near. A multiply-add of the host may round once or twice,
//! WARP rounds an unsigned dword of 2^31 or more twice, and a zero clamped
//! may keep its sign. They cover both encodings, source and
//! output modifiers, SDWA, a select by a carry mask and the division
//! helpers with the mask they make, folded where they fold, what the host
//! forms save, and what is refused, by reason.

use std::f64::consts::TAU;

use ravana_d3d::Gpu;
use ravana_d3d::probe::Vendor;

use super::LowerOutput;
use super::card::{
    LANES, LOADED, STORED, UAV_VIEW, gpus, lane_program, lanes_ran, lowered, lowered_for,
    validated_for, viewing,
};
use super::options::HostFacts;
use super::options::float_forms::{FRACT, LEGACY, MAX_MIN, MED3, ZERO_SIGN};
use super::tests::{constant_of, walked_on};
use crate::encode::{
    Random, SDWA, find, int, sdwa, sop1, vgpr, vop1, vop2, vop3, vop3_carry, vop3_three, vop3p,
};
use crate::isa::effects::Register;
use crate::native;

/// The float forms an NVIDIA host's operations stand for.
const NVIDIA: u32 = MAX_MIN | LEGACY | MED3 | ZERO_SIGN;

/// The float forms an RDNA host's operations stand for.
const RDNA: u32 = MAX_MIN | LEGACY | MED3 | FRACT;

/// The lanes of one group.
const GROUP: usize = LANES as usize;

/// The lanes of a case whose stores are folded.
const FOLDED: usize = 20;

/// The source field of a lane's first dword.
const A: u32 = vgpr(LOADED);

/// The source field of a lane's second dword.
const B: u32 = vgpr(LOADED + 1);

/// The source field of a lane's third dword.
const C: u32 = vgpr(LOADED + 2);

/// The source field of a lane's fourth dword.
const D: u32 = vgpr(LOADED + 3);

/// The first VGPR of those a case writes and does not store.
const SCRATCH: u32 = 12;

/// The SGPR a carry mask goes to.
const CARRY: u32 = 20;

/// The SGPR code of `vcc_lo`.
const VCC_LO: u32 = 106;

/// The inline constant 0.5.
const INLINE_HALF: u32 = 240;

/// The inline constant 1.0.
const INLINE_ONE: u32 = 242;

/// The inline constant 2.0.
const INLINE_TWO: u32 = 244;

/// The inline constant 4.0.
const INLINE_FOUR: u32 = 246;

/// The SDWA selection of the high word.
const HIGH_WORD: u32 = 5;

/// The SDWA selection of the whole dword.
const DWORD: u32 = 6;

/// The SDWA destination fill keeping the register's other bits.
const PRESERVE: u32 = 2;

/// The SDWA bit clamping the result.
const SDWA_CLAMP: u32 = 1 << 13;

/// The SDWA output modifier doubling the result.
const SDWA_DOUBLE: u32 = 1 << 14;

/// The SDWA bit negating source 0.
const SDWA_NEGATE_FIRST: u32 = 1 << 20;

/// The SDWA bit taking source 1's absolute value.
const SDWA_ABS_SECOND: u32 = 1 << 29;

/// The bits of -0.0.
const NEGATIVE_ZERO: u32 = 0x8000_0000;

/// The bits of a quiet NaN, standing for any NaN.
const QUIET_NAN: u32 = 0x7FC0_0000;

/// The bits of the largest float below 1.
const BELOW_ONE: u32 = 0x3F7F_FFFF;

/// The bits of 2^64.
const SCALE_UP: u32 = 0x5F80_0000;

/// The bits of 2^-64.
const SCALE_DOWN: u32 = 0x1F80_0000;

/// How far a sine or cosine may be from the true one.
const TURN_ERROR: f32 = 3.8e-6;

/// Why an integer source with modifiers is refused.
const INTEGER_MODIFIERS: &str = "integer operand modifiers";

/// Why an integer result with modifiers is refused.
const INTEGER_RESULT: &str = "integer result modifiers";

/// Why a lane mask held as a number is refused.
const OPAQUE_MASK: &str = "a lane mask held as a number";

/// The floats lanes are made of: zeros, ones, halves and other short
/// numbers, large and small ones, the largest half and one past it, 1 and
/// the floats either side of it, infinities and NaNs.
const POOL: [f32; 37] = [
    0.0,
    -0.0,
    1.0,
    -1.0,
    0.5,
    -0.5,
    2.0,
    1.5,
    -2.5,
    3.75,
    0.25,
    255.25,
    255.5,
    1e30,
    -1e30,
    f32::INFINITY,
    f32::NEG_INFINITY,
    f32::NAN,
    -f32::NAN,
    1e-10,
    -1e-8,
    65_504.0,
    70_000.0,
    10_000.125,
    123.456,
    -7.25,
    3.5,
    0.75,
    1e10,
    5.0,
    100.0,
    -0.75,
    0.125,
    f32::from_bits(0x3F80_0001),
    f32::from_bits(BELOW_ONE),
    1e-5,
    -3.0,
];

/// The value, denominator and numerator of `v_div_scale_f32` and the
/// addend of `v_div_fmas_f32` in a lane: ordinary operands, tiny and huge
/// ones, numerators far below their denominators, zeros, infinities and
/// NaNs.
const DIVISIONS: [[f32; 4]; 20] = [
    [2.0, 2.0, 3.0, 0.25],
    [3.0, 2.0, 3.0, 4.0],
    [1e-35, 1e-35, 1.0, 0.25],
    [1.0, 1e-35, 1.0, 4.0],
    [1e37, 1e37, 1.0, 4.0],
    [1e-10, 1e20, 1e-10, 0.0],
    [1e20, 1e20, 1e-10, 0.0],
    [0.0, 0.0, 1.0, 1.0],
    [1.0, 1.0, 0.0, 1.0],
    [f32::INFINITY, f32::INFINITY, 1.0, 2.0],
    [f32::NAN, 1.0, f32::NAN, 2.0],
    [-1e-35, -1e-35, 2.0, -8.0],
    [5.0, 3.0, 5.0, 0.5],
    [1e-36, 1e-36, 1e-36, 0.0],
    [-0.0, 1.0, -0.0, 1.0],
    [1.0, -0.0, 1.0, 1.0],
    [6.0, f32::NEG_INFINITY, 6.0, 1.0],
    [f32::INFINITY, 2.0, f32::INFINITY, 1.0],
    [1.5, f32::NAN, 1.5, 1.0],
    [-1e38, -1e38, 1e-30, 3.0],
];

/// What a lane must store in a dword.
#[derive(Debug, Clone, Copy)]
enum Want {
    /// These bits, any NaN for a NaN.
    Bits(u32),
    /// Any of these, any NaN for a NaN: where the host may round once or
    /// twice, or a zero clamped keep its sign.
    Among([u32; 4]),
    /// A float at most this many steps from this one: a NaN for a NaN, an
    /// infinity for itself and either zero for a zero.
    Near(f32, u32),
    /// A float at most this far from this one: a NaN for a NaN and an
    /// infinity for itself.
    Within(f32, f32),
    /// Two halves, each these bits or any NaN for a NaN.
    Halves(u32),
}

impl Want {
    /// The float `x`, any NaN for a NaN.
    fn of(x: f32) -> Self {
        Self::Bits(x.to_bits())
    }

    /// Whether the dword `got` is as wanted.
    fn takes(self, got: u32) -> bool {
        match self {
            Self::Bits(bits) => got == bits || is_nan(bits) && is_nan(got),
            Self::Among(values) => values.into_iter().any(|bits| Self::Bits(bits).takes(got)),
            Self::Near(want, steps) => near(want, f32::from_bits(got), |made| {
                ordered(want).abs_diff(ordered(made)) <= u64::from(steps)
            }),
            Self::Within(want, by) => {
                near(want, f32::from_bits(got), |made| (made - want).abs() <= by)
            }
            Self::Halves(bits) => [0, 16].into_iter().all(|at| {
                let [wanted, made] = [bits, got].map(|dword| (dword >> at) & 0xFFFF);
                wanted == made || is_half_nan(wanted) && is_half_nan(made)
            }),
        }
    }
}

/// Whether `got` is `want` when both are numbers and `close` takes it: a
/// NaN only for a NaN and an infinity only for itself.
fn near(want: f32, got: f32, close: impl Fn(f32) -> bool) -> bool {
    if want.is_nan() || got.is_nan() {
        return want.is_nan() && got.is_nan();
    }
    if want.is_infinite() || got.is_infinite() {
        return want.to_bits() == got.to_bits();
    }
    close(got)
}

/// The place of `x` among the floats, both zeros at 0.
fn ordered(x: f32) -> i64 {
    let magnitude = i64::from(x.to_bits() & 0x7FFF_FFFF);
    if x.is_sign_negative() {
        -magnitude
    } else {
        magnitude
    }
}

/// Whether the float bits `bits` are a NaN.
fn is_nan(bits: u32) -> bool {
    bits & 0x7FFF_FFFF > 0x7F80_0000
}

/// Whether the half bits `bits` are a NaN.
fn is_half_nan(bits: u32) -> bool {
    bits & 0x7FFF > 0x7C00
}

/// Any of `values`, one to four of them.
fn among(values: &[u32]) -> Want {
    if let [one] = *values {
        return Want::Bits(one);
    }
    let mut four = [values[0]; 4];
    for (place, &value) in four.iter_mut().zip(values) {
        *place = value;
    }
    Want::Among(four)
}

/// The modifiers of a long encoding.
#[derive(Debug, Clone, Copy, Default)]
struct Mods {
    /// The sources whose absolute value is taken, one bit each.
    abs: u32,
    /// The sources negated after that, one bit each.
    neg: u32,
    /// Whether the result is clamped to [0, 1].
    clamp: bool,
    /// The output modifier: ×2, ×4 or ×0.5 for 1, 2 or 3.
    omod: u32,
}

impl Mods {
    /// No modifiers.
    const NONE: Self = Self {
        abs: 0,
        neg: 0,
        clamp: false,
        omod: 0,
    };

    /// Clamp alone.
    const CLAMP: Self = Self {
        clamp: true,
        ..Self::NONE
    };

    /// The words of a long encoding with these modifiers set: abs from bit
    /// 8 and clamp at bit 15 of the first; the output modifier from bit 27
    /// and neg from bit 29 of the second.
    fn on(self, [head, tail]: [u32; 2]) -> Vec<u32> {
        vec![
            head | (self.abs << 8) | (u32::from(self.clamp) << 15),
            tail | (self.omod << 27) | (self.neg << 29),
        ]
    }

    /// The float `x` as source `index` reads it: its absolute value, then
    /// negated.
    fn source(self, x: f32, index: u32) -> f32 {
        let size = if (self.abs >> index) & 1 == 1 {
            x.abs()
        } else {
            x
        };
        if (self.neg >> index) & 1 == 1 {
            -size
        } else {
            size
        }
    }

    /// What the result `x` may become: scaled by the output modifier,
    /// then clamped, a NaN to 0 and a zero with either sign.
    fn finished(self, x: f32) -> Vec<u32> {
        let scaled = match self.omod {
            1 => x * 2.0,
            2 => x * 4.0,
            3 => x * 0.5,
            _ => x,
        };
        if !self.clamp {
            vec![scaled.to_bits()]
        } else if scaled.is_nan() {
            vec![0]
        } else if scaled == 0.0 {
            vec![0, NEGATIVE_ZERO]
        } else {
            vec![scaled.clamp(0.0, 1.0).to_bits()]
        }
    }

    /// What the result `x` must become, as [`Mods::finished`] says.
    fn plain(self, x: f32) -> Want {
        among(&self.finished(x))
    }

    /// What the host's multiply-add of `a`, `b` and `c` may give, rounded
    /// once or twice, then finished.
    fn fused(self, a: f32, b: f32, c: f32) -> Want {
        self.either(a.mul_add(b, c), a * b + c)
    }

    /// What the result `x` or `y` may become, each finished.
    fn either(self, x: f32, y: f32) -> Want {
        let mut values = self.finished(x);
        for value in self.finished(y) {
            if !values.contains(&value) {
                values.push(value);
            }
        }
        among(&values)
    }
}

/// What the instructions a case runs must store in a lane, from its
/// dwords.
type Expect = Box<dyn Fn([u32; 4]) -> [Want; 4]>;

/// Instructions run once a lane's four dwords are in VGPRs 2 to 5 and
/// VGPRs 6 to 9 hold the fourth, the lanes they run in, and what each must
/// then store from VGPRs 6 to 9.
struct Case {
    /// What it checks.
    label: &'static str,
    /// Its instructions.
    body: Vec<u32>,
    /// Each lane's dwords.
    lanes: Vec<[u32; 4]>,
    /// What a lane stores.
    expect: Expect,
}

impl Case {
    /// The case `label` running `body` in `lanes`, each storing what
    /// `expect` says of its dwords.
    fn dwords(
        label: &'static str,
        body: Vec<u32>,
        lanes: Vec<[u32; 4]>,
        expect: impl Fn([u32; 4]) -> [Want; 4] + 'static,
    ) -> Self {
        Self {
            label,
            body,
            lanes,
            expect: Box::new(expect),
        }
    }

    /// The case `label` running `body` in `lanes`, each storing what
    /// `expect` says of its dwords taken as floats.
    fn new(
        label: &'static str,
        body: Vec<u32>,
        lanes: Vec<[u32; 4]>,
        expect: impl Fn([f32; 4]) -> [Want; 4] + 'static,
    ) -> Self {
        Self::dwords(label, body, lanes, move |lane| {
            expect(lane.map(f32::from_bits))
        })
    }
}

/// The dwords of four floats.
fn floats(lane: [f32; 4]) -> [u32; 4] {
    lane.map(f32::to_bits)
}

/// `edges`, then lanes of `pool`'s floats in other and other orders, up to
/// two groups at least and a whole number of them.
fn lanes_of(pool: &[f32], edges: &[[f32; 4]]) -> Vec<[u32; 4]> {
    let mut lanes: Vec<[u32; 4]> = edges.iter().map(|&edge| floats(edge)).collect();
    let mut index = 0;
    while lanes.len() < 2 * GROUP || !lanes.len().is_multiple_of(GROUP) {
        let pick = |step: usize, start: usize| pool[(index * step + start) % pool.len()];
        lanes.push(floats([pick(1, 0), pick(7, 3), pick(13, 5), pick(17, 1)]));
        index += 1;
    }
    lanes
}

/// `edges`, then lanes of the pool's floats.
fn lanes(edges: &[[f32; 4]]) -> Vec<[u32; 4]> {
    lanes_of(&POOL, edges)
}

/// Lanes whose first dword is each of `values` and whose others are 0.
fn firsts(values: &[f32]) -> Vec<[f32; 4]> {
    values.iter().map(|&value| [value, 0.0, 0.0, 0.0]).collect()
}

/// Lanes of integers: edges first, then seeded random dwords.
fn integer_lanes() -> Vec<[u32; 4]> {
    let edges = [
        0,
        u32::MAX,
        0x8000_0000,
        0x7FFF_FFFF,
        0x0100_0001,
        0x0100_0003,
        0x00FF_FFFF,
        5,
        8,
        15,
        0x1234_5678,
        0xFEDC_BA98,
        0xFFFF_FF80,
        0x7F,
        0x80,
        0xFF00,
    ];
    let mut lanes: Vec<[u32; 4]> = edges.iter().map(|&edge| [edge, 0, 0, 0]).collect();
    let mut random = Random(0x2545_F491_4F6C_DD1D);
    while lanes.len() < 2 * GROUP {
        lanes.push([0; 4].map(|_: u32| u32::try_from(random.next() >> 32).unwrap()));
    }
    lanes
}

/// The console's maximum, or minimum, of `x` and `y`: a NaN loses to a
/// number, and -0 orders below +0.
fn extreme(max: bool, x: f32, y: f32) -> f32 {
    if x.is_nan() {
        return y;
    }
    if y.is_nan() {
        return x;
    }
    if x == 0.0 && y == 0.0 {
        let negative = if max {
            x.is_sign_negative() && y.is_sign_negative()
        } else {
            x.is_sign_negative() || y.is_sign_negative()
        };
        return if negative { -0.0 } else { 0.0 };
    }
    if max { x.max(y) } else { x.min(y) }
}

/// The console's median of `three`: with NaNs among them the least of the
/// others, a NaN when all are; else the middle one; a zero of either sign
/// where zeros of both signs meet.
fn median(three: [f32; 3]) -> Want {
    let mut numbers: Vec<f32> = three.into_iter().filter(|value| !value.is_nan()).collect();
    numbers.sort_by(f32::total_cmp);
    let made = match numbers.len() {
        0 => f32::NAN,
        3 => numbers[1],
        _ => numbers[0],
    };
    let signs = [0, NEGATIVE_ZERO].map(|zero| three.iter().any(|value| value.to_bits() == zero));
    if made == 0.0 && signs == [true, true] {
        among(&[0, NEGATIVE_ZERO])
    } else {
        Want::of(made)
    }
}

/// The legacy product of `x` and `y`: +0 where either is 0.
fn legacy(x: f32, y: f32) -> f32 {
    if x == 0.0 || y == 0.0 { 0.0 } else { x * y }
}

/// What the float operation `name` of two sources gives `x` and `y`.
fn arithmetic(name: &str, x: f32, y: f32) -> f32 {
    match name {
        "v_add_f32" => x + y,
        "v_sub_f32" => x - y,
        "v_subrev_f32" => y - x,
        "v_mul_f32" => x * y,
        "v_mul_legacy_f32" => legacy(x, y),
        "v_max_f32" => extreme(true, x, y),
        "v_min_f32" => extreme(false, x, y),
        _ => panic!("{name}"),
    }
}

/// The console's fraction of `x`: below 1, a NaN for an infinity or a
/// NaN.
fn fraction(x: f32) -> f32 {
    if x.is_finite() {
        (x - x.floor()).min(f32::from_bits(BELOW_ONE))
    } else {
        f32::NAN
    }
}

/// The console's sine, or cosine, of `x` turns: whole turns taken off
/// exactly, a zero kept; exactly +0 at half a turn for the sine or a
/// quarter for the cosine, and the sine of a zero that zero.
fn turns(x: f32, cosine: bool) -> Want {
    if !x.is_finite() {
        return Want::Bits(QUIET_NAN);
    }
    let part = if x == 0.0 { x } else { x - x.round_ties_even() };
    let exact: f32 = if cosine { 0.25 } else { 0.5 };
    if part.abs().to_bits() == exact.to_bits() {
        return Want::Bits(0);
    }
    if x == 0.0 && !cosine {
        return Want::of(x);
    }
    let angle = f64::from(part) * TAU;
    let made = if cosine { angle.cos() } else { angle.sin() };
    Want::Within(narrow(made), TURN_ERROR)
}

/// The double `x` rounded to a float.
#[expect(clippy::cast_possible_truncation, reason = "a double to a float")]
fn narrow(x: f64) -> f32 {
    x as f32
}

/// The base-2 logarithm of `x`, near enough.
fn logarithm(x: f32) -> Want {
    let made = narrow(f64::from(x).log2());
    Want::Within(made, made.abs().max(1.0) / 1_048_576.0)
}

/// What the conversions to integers give `x`: signed, unsigned, rounded
/// down and rounded half up; each saturating, a NaN to 0.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the conversions saturate as the ISA's do"
)]
fn converted(x: f32) -> [u32; 4] {
    [
        (x as i32).cast_unsigned(),
        x as u32,
        (x.floor() as i32).cast_unsigned(),
        ((x + 0.5).floor() as i32).cast_unsigned(),
    ]
}

/// The dword `a` taken as signed, as a float rounded to nearest even.
#[expect(
    clippy::cast_precision_loss,
    reason = "the conversion rounds as the ISA's does"
)]
fn signed_float(a: u32) -> f32 {
    a.cast_signed() as f32
}

/// What the dword `a` may become as a float, then finished by `mods`:
/// rounded to nearest even or, as WARP converts it, its low 31 bits
/// rounded and 2^31 added after.
#[expect(
    clippy::cast_precision_loss,
    reason = "the conversions round as the ISA's and WARP's do"
)]
fn unsigned_float(a: u32, mods: Mods) -> Want {
    let low = (a & 0x7FFF_FFFF) as f32;
    let twice = if a >> 31 == 1 {
        low + 2_147_483_648.0
    } else {
        low
    };
    mods.either(a as f32, twice)
}

/// The half nearest `x` toward zero, as bits: an overflow the largest
/// half, an infinity one and a NaN one.
fn half_toward_zero(x: f32) -> u32 {
    let bits = x.to_bits();
    let sign = (bits >> 16) & 0x8000;
    let magnitude = bits & 0x7FFF_FFFF;
    if magnitude > 0x7F80_0000 {
        return sign | 0x7E00;
    }
    if magnitude == 0x7F80_0000 {
        return sign | 0x7C00;
    }
    let exponent = (magnitude >> 23).cast_signed() - 127;
    let mantissa = (magnitude & 0x7F_FFFF) | 0x80_0000;
    let half = if exponent > 15 {
        0x7BFF
    } else if exponent >= -14 {
        ((exponent + 15).cast_unsigned() << 10) | ((magnitude >> 13) & 0x3FF)
    } else if exponent >= -24 {
        mantissa >> (-exponent - 1).cast_unsigned()
    } else {
        0
    };
    sign | half
}

/// `held` with byte `picker & 3` the float `x` rounded to nearest even
/// and clamped to [0, 255], a NaN as 0.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a whole number from 0 to 255"
)]
fn byte_written(x: f32, picker: u32, held: u32) -> u32 {
    let byte = if x.is_nan() {
        0
    } else {
        x.round_ties_even().clamp(0.0, 255.0) as u32
    };
    let at = (picker & 3) * 8;
    (held & !(0xFF << at)) | (byte << at)
}

/// What the cube face functions give the direction `x`, `y`, `z`: the
/// face, the coordinates across and down it, and twice the major axis.
fn cube([x, y, z]: [f32; 3]) -> [f32; 4] {
    if z.abs() >= x.abs() && z.abs() >= y.abs() {
        let below = z < 0.0;
        [
            if below { 5.0 } else { 4.0 },
            if below { -x } else { x },
            -y,
            2.0 * z,
        ]
    } else if y.abs() >= x.abs() {
        let below = y < 0.0;
        [
            if below { 3.0 } else { 2.0 },
            x,
            if below { -z } else { z },
            2.0 * y,
        ]
    } else {
        let below = x < 0.0;
        [
            if below { 1.0 } else { 0.0 },
            if below { z } else { -z },
            -y,
            2.0 * x,
        ]
    }
}

/// The exponent field of the float bits `bits`.
fn exponent_of(bits: u32) -> u32 {
    (bits >> 23) & 0xFF
}

/// Whether the float bits `bits` are a zero of either sign.
fn is_zero(bits: u32) -> bool {
    bits << 1 == 0
}

/// `v_div_scale_f32` of the bits of a value, a denominator and a
/// numerator: the value's bits, scaled for the division, and the lane's
/// bit of VCC.
fn divide_scale(value: u32, denominator: u32, numerator: u32) -> (u32, bool) {
    let [under, over] = [denominator, numerator].map(exponent_of);
    let zero = is_zero(denominator) || is_zero(numerator);
    let special = under == 0xFF || over == 0xFF || zero;
    let for_denominator = value == denominator;
    let gap = under.cast_signed() - over.cast_signed();
    let tiny_under = under <= 23;
    let huge_under = under >= 232;
    let tiny_over = over <= 23 || gap >= 96 && !huge_under;
    let huge_over = over >= 232;
    let (up, down, flag) = if for_denominator {
        (
            tiny_under,
            huge_under,
            tiny_under != tiny_over || huge_under != huge_over,
        )
    } else {
        (tiny_over, huge_over, tiny_over)
    };
    let factor = if special {
        1.0
    } else if up {
        f32::from_bits(SCALE_UP)
    } else if down {
        f32::from_bits(SCALE_DOWN)
    } else {
        1.0
    };
    let made = if zero {
        QUIET_NAN
    } else {
        (f32::from_bits(value) * factor).to_bits()
    };
    (made, flag && !special)
}

/// What `v_div_fmas_f32` may give `a`, `b` and `c` where the lane's bit of
/// VCC is `scaled`: the host's multiply-add, rounded once or twice, scaled
/// by 2^64 where `c`'s exponent field is 128 or more and by 2^-64 below.
fn divide_fused(a: f32, b: f32, c: f32, scaled: bool) -> Want {
    let factor = if !scaled {
        1.0
    } else if exponent_of(c.to_bits()) >= 128 {
        f32::from_bits(SCALE_UP)
    } else {
        f32::from_bits(SCALE_DOWN)
    };
    let values = [a.mul_add(b, c), a * b + c].map(|made| (made * factor).to_bits());
    among(&values)
}

/// `v_div_fixup_f32` of the bits of a quotient, a denominator and a
/// numerator, the sign the operands' signs differing: a NaN numerator,
/// then a NaN denominator, quieted; -NaN for two zeros or two infinities;
/// infinity for an infinite numerator, a zero denominator or a NaN
/// quotient; zero for a zero numerator or an infinite denominator; else
/// the quotient's magnitude.
fn divide_fixup(quotient: u32, denominator: u32, numerator: u32) -> u32 {
    let sign = (numerator ^ denominator) & NEGATIVE_ZERO;
    let infinite = |bits: u32| bits & 0x7FFF_FFFF == 0x7F80_0000;
    if is_nan(numerator) {
        numerator | 0x0040_0000
    } else if is_nan(denominator) {
        denominator | 0x0040_0000
    } else if is_zero(numerator) && is_zero(denominator)
        || infinite(numerator) && infinite(denominator)
    {
        0xFFC0_0000
    } else if infinite(numerator) || is_zero(denominator) || is_nan(quotient) {
        sign | 0x7F80_0000
    } else if is_zero(numerator) || infinite(denominator) {
        sign
    } else {
        sign | (quotient & 0x7FFF_FFFF)
    }
}

/// The facts of a host whose operations stand for the float forms
/// `forms`.
fn host(forms: u32) -> HostFacts {
    HostFacts {
        float_forms: forms,
        ..HostFacts::default()
    }
}

/// The lane program running `body` and storing VGPRs 6 to 9.
fn program(body: &[u32]) -> native::Program {
    viewing(&lane_program(body, &[STORED], None), UAV_VIEW, LANES)
}

/// Checks each case: lowered for a host without float forms, every lane
/// stores what it must on WARP and the card; lowered for an NVIDIA host,
/// the same on an NVIDIA card; lowered for an RDNA host, the validator
/// takes it.
fn check_all(cases: &[Case]) {
    let mut gpus = gpus();
    let vendors: Vec<Option<Vendor>> = gpus.iter().map(|gpu| gpu.vendor().ok()).collect();
    for case in cases {
        let native = program(&case.body);
        let plain = validated_for(&native, host(0));
        let forms = validated_for(&native, host(NVIDIA));
        validated_for(&native, host(RDNA));
        for (gpu, &vendor) in gpus.iter_mut().zip(&vendors) {
            check_ran(case, gpu, &plain, (vendor, ""));
            let nvidia = vendor == Some(Vendor::Nvidia);
            if nvidia && forms.finished.container != plain.finished.container {
                check_ran(case, gpu, &forms, (vendor, ", NVIDIA forms"));
            }
        }
    }
}

/// Checks that every lane of `case` stores what it must when `output`
/// runs on `gpu`, made by `vendor` and lowered with the forms `forms`
/// names.
fn check_ran(
    case: &Case,
    gpu: &mut Gpu,
    output: &LowerOutput,
    (vendor, forms): (Option<Vendor>, &str),
) {
    let stored = lanes_ran(gpu, output, [0; 4], &case.lanes, 1);
    let wrong: Vec<String> = stored
        .iter()
        .zip(&case.lanes)
        .enumerate()
        .filter_map(|(index, (stored, &lane))| {
            let expected = (case.expect)(lane);
            let taken = expected
                .iter()
                .zip(stored)
                .all(|(expected, &got)| expected.takes(got));
            (!taken).then(|| format!("lane {index} {lane:x?}: {stored:x?} for {expected:x?}"))
        })
        .collect();
    assert!(
        wrong.is_empty(),
        "{} on {vendor:?}{forms}:\n{}",
        case.label,
        wrong.join("\n")
    );
}

/// Checks that each of the first lanes of `case`, its dwords constants,
/// stores at each index of `folding` the constant it must.
fn check_folded(case: &Case, folding: &[usize]) {
    for &lane in &case.lanes[..FOLDED] {
        let words = lane_program(&case.body, &[STORED], Some((lane, [0; 4])));
        let stored = walked_on(&viewing(&words, UAV_VIEW, LANES), |prepared, attempt| {
            let program = &prepared.program;
            let op = program.op(find(program, "buffer_store_dwordx4", 0));
            (STORED..STORED + 4)
                .map(|register| {
                    let register = Register::vector(u16::try_from(register).unwrap());
                    let value = op.read(register).unwrap();
                    constant_of(attempt, attempt.values[value.0 as usize])
                })
                .collect::<Vec<_>>()
        });
        let expected = (case.expect)(lane);
        for &index in folding {
            let Want::Bits(bits) = expected[index] else {
                panic!("{} folds only exact bits", case.label);
            };
            assert_eq!(
                stored[index],
                Some(Ok(bits)),
                "{} {lane:x?} dword {index}",
                case.label
            );
        }
    }
}

/// The words of the float operation `name` of two sources writing VGPR
/// `to` from the lane's first two dwords: short without modifiers, long
/// with them.
fn encoded(name: &str, to: u32, mods: Option<Mods>) -> Vec<u32> {
    match mods {
        None => vec![vop2(name, to, A, LOADED + 1)],
        Some(mods) => mods.on(vop3(name, to, A, B)),
    }
}

/// The case `label` of four float operations of two sources, with their
/// modifiers in the long encoding, writing VGPRs 6 to 9 in lanes from
/// `edges`.
fn two_sources(
    label: &'static str,
    ops: [(&'static str, Option<Mods>); 4],
    edges: &[[f32; 4]],
) -> Case {
    let body = (STORED..)
        .zip(ops)
        .flat_map(|(to, (name, mods))| encoded(name, to, mods))
        .collect();
    Case::new(label, body, lanes(edges), move |[a, b, _, _]| {
        ops.map(|(name, mods)| {
            let mods = mods.unwrap_or(Mods::NONE);
            mods.plain(arithmetic(name, mods.source(a, 0), mods.source(b, 1)))
        })
    })
}

/// Lanes pairing zeros, infinities, NaNs and numbers.
fn pairs() -> Vec<[f32; 4]> {
    let special = [0.0, -0.0, f32::INFINITY, f32::NEG_INFINITY, f32::NAN, 1.5];
    special
        .iter()
        .flat_map(|&first| special.iter().map(move |&second| [first, second, 0.0, 0.0]))
        .collect()
}

/// Sums, differences and products of two sources, short and long, with
/// source modifiers, the output modifier and clamp.
#[test]
fn sums_and_products() {
    let edges = [
        [65_504.0, -70_000.0, 0.0, 0.0],
        [1e30, 1e30, 0.0, 0.0],
        [0.75, 0.75, 0.0, 0.0],
    ];
    let all = [edges.to_vec(), pairs()].concat();
    let long = |abs, neg, clamp, omod| {
        Some(Mods {
            abs,
            neg,
            clamp,
            omod,
        })
    };
    check_all(&[
        two_sources(
            "sums and products",
            [
                ("v_add_f32", None),
                ("v_sub_f32", None),
                ("v_subrev_f32", None),
                ("v_mul_f32", None),
            ],
            &all,
        ),
        two_sources(
            "long sums and products",
            [
                ("v_add_f32", long(1, 2, false, 0)),
                ("v_mul_f32", long(1, 1, false, 1)),
                ("v_sub_f32", long(0, 0, true, 0)),
                ("v_subrev_f32", long(2, 0, true, 3)),
            ],
            &all,
        ),
        two_sources(
            "output modifiers before clamp",
            [
                ("v_add_f32", long(0, 0, true, 3)),
                ("v_sub_f32", long(0, 0, false, 2)),
                ("v_mul_f32", long(0, 0, true, 1)),
                ("v_add_f32", Some(Mods::NONE)),
            ],
            &[[1.5, 1.5, 0.0, 0.0], [-0.5, 0.5, 0.0, 0.0]],
        ),
    ]);
}

/// Legacy products, maxima and minima of two, short and long: a zero
/// times anything is +0, a NaN loses to a number and -0 orders below +0.
#[test]
fn legacy_products_maxima_and_minima() {
    let long = |abs, neg, clamp, omod| {
        Some(Mods {
            abs,
            neg,
            clamp,
            omod,
        })
    };
    check_all(&[
        two_sources(
            "legacy products, maxima and minima",
            [
                ("v_mul_legacy_f32", None),
                ("v_max_f32", None),
                ("v_min_f32", None),
                ("v_mul_legacy_f32", Some(Mods::NONE)),
            ],
            &pairs(),
        ),
        two_sources(
            "long legacy products, maxima and minima",
            [
                ("v_max_f32", long(0, 2, false, 1)),
                ("v_min_f32", long(3, 0, false, 0)),
                ("v_mul_legacy_f32", long(1, 2, true, 0)),
                ("v_max_f32", long(0, 1, true, 0)),
            ],
            &pairs(),
        ),
        three_way(),
        same_value(),
    ]);
}

/// Maxima, minima and medians of three, and a median of a value and two
/// constants.
fn three_way() -> Case {
    let mut edges = vec![
        [f32::NAN, 1.0, 2.0, 0.0],
        [1.0, f32::NAN, f32::NEG_INFINITY, 0.0],
        [f32::NAN, f32::NAN, 3.0, 0.0],
        [f32::NAN, f32::NAN, f32::NAN, 0.0],
        [0.0, -0.0, -1.0, 0.0],
        [-0.0, 0.0, 1.0, 0.0],
        [-0.0, -0.0, 0.0, 0.0],
        [f32::NAN, 0.0, -0.0, 0.0],
        [2.0, 1.0, 3.0, 0.0],
        [3.0, 2.0, 1.0, 0.0],
        [5.0, 5.0, 1.0, 0.0],
        [f32::INFINITY, f32::NEG_INFINITY, f32::NAN, 0.0],
    ];
    edges.extend(firsts(&[0.5, 4.5, -0.0, 1.0, 4.0, f32::INFINITY]));
    let body = [
        vop3_three("v_max3_f32", STORED, A, B, C),
        vop3_three("v_min3_f32", STORED + 1, A, B, C),
        vop3_three("v_med3_f32", STORED + 2, A, B, C),
        vop3_three("v_med3_f32", STORED + 3, A, INLINE_ONE, INLINE_FOUR),
    ]
    .concat();
    Case::new(
        "maxima, minima and medians of three",
        body,
        lanes(&edges),
        |[a, b, c, _]| {
            [
                Want::of(extreme(true, extreme(true, a, b), c)),
                Want::of(extreme(false, extreme(false, a, b), c)),
                median([a, b, c]),
                median([a, 1.0, 4.0]),
            ]
        },
    )
}

/// A value's legacy product with itself, and medians, maxima and minima
/// of three with modifiers.
fn same_value() -> Case {
    let body = [
        vec![vop2("v_mul_legacy_f32", STORED, A, LOADED)],
        Mods {
            neg: 1,
            abs: 4,
            ..Mods::NONE
        }
        .on(vop3_three("v_med3_f32", STORED + 1, A, B, C)),
        Mods {
            omod: 1,
            ..Mods::NONE
        }
        .on(vop3_three("v_max3_f32", STORED + 2, A, B, C)),
        Mods {
            neg: 2,
            clamp: true,
            ..Mods::NONE
        }
        .on(vop3_three("v_min3_f32", STORED + 3, A, B, C)),
    ]
    .concat();
    Case::new(
        "a value times itself, long three-way forms",
        body,
        lanes(&pairs()),
        |[a, b, c, _]| {
            [
                Want::of(legacy(a, a)),
                median([-a, b, c.abs()]),
                Mods {
                    omod: 1,
                    ..Mods::NONE
                }
                .plain(extreme(true, extreme(true, a, b), c)),
                Mods::CLAMP.plain(extreme(false, extreme(false, a, -b), c)),
            ]
        },
    )
}

/// Multiply-adds: the host's rounds once or twice, the others twice, the
/// legacy ones after a legacy product; with the accumulator, a literal,
/// source modifiers, the output modifier and clamp.
#[test]
fn multiply_adds() {
    let telltale = f32::from_bits(0x3F80_0800);
    let edges = [
        [telltale, telltale, -1.0, -1.0],
        [0.0, f32::INFINITY, 1.0, 2.0],
        [f32::NAN, 0.0, 2.0, 3.0],
        [-0.0, f32::NEG_INFINITY, -0.0, 1.0],
        [1e30, 1e30, f32::NEG_INFINITY, 1.0],
        [f32::INFINITY, 0.0, 1.0, 1.0],
    ];
    let lanes = lanes(&edges);
    check_all(&[
        rounded_adds(lanes.clone()),
        legacy_adds(lanes.clone()),
        literal_adds(lanes.clone()),
        long_accumulators(lanes),
    ]);
}

/// `v_fma_f32`, `v_mad_f32`, `v_fmac_f32` and `v_mac_f32`.
fn rounded_adds(lanes: Vec<[u32; 4]>) -> Case {
    let body = [
        vop3_three("v_fma_f32", STORED, A, B, C).to_vec(),
        vop3_three("v_mad_f32", STORED + 1, A, B, C).to_vec(),
        vec![
            vop2("v_fmac_f32", STORED + 2, A, LOADED + 1),
            vop2("v_mac_f32", STORED + 3, A, LOADED + 1),
        ],
    ]
    .concat();
    Case::new("multiply-adds", body, lanes, |[a, b, c, d]| {
        [
            Mods::NONE.fused(a, b, c),
            Want::of(a * b + c),
            Mods::NONE.fused(a, b, d),
            Want::of(a * b + d),
        ]
    })
}

/// The legacy multiply-adds, `v_fmaak_f32` and `v_madmk_f32`.
fn legacy_adds(lanes: Vec<[u32; 4]>) -> Case {
    let constant = 0.75_f32;
    let body = [
        vop3_three("v_fma_legacy_f32", STORED, A, B, C).to_vec(),
        vec![
            vop2("v_fmac_legacy_f32", STORED + 1, A, LOADED + 1),
            vop2("v_fmaak_f32", STORED + 2, A, LOADED + 1),
            constant.to_bits(),
            vop2("v_madmk_f32", STORED + 3, A, LOADED + 1),
            constant.to_bits(),
        ],
    ]
    .concat();
    Case::new(
        "legacy multiply-adds and literals",
        body,
        lanes,
        move |[a, b, c, d]| {
            [
                Want::of(legacy(a, b) + c),
                Want::of(legacy(a, b) + d),
                Mods::NONE.fused(a, b, constant),
                Want::of(a * constant + b),
            ]
        },
    )
}

/// `v_fmamk_f32`, `v_madak_f32` and the long forms with source and output
/// modifiers.
fn literal_adds(lanes: Vec<[u32; 4]>) -> Case {
    let constant = -2.5_f32;
    let signed = Mods {
        abs: 1,
        neg: 4,
        ..Mods::NONE
    };
    let scaled = Mods {
        neg: 2,
        omod: 2,
        ..Mods::NONE
    };
    let body = [
        vec![
            vop2("v_fmamk_f32", STORED, A, LOADED + 1),
            constant.to_bits(),
            vop2("v_madak_f32", STORED + 1, A, LOADED + 1),
            constant.to_bits(),
        ],
        signed.on(vop3_three("v_fma_f32", STORED + 2, A, B, C)),
        scaled.on(vop3_three("v_mad_f32", STORED + 3, A, B, C)),
    ]
    .concat();
    Case::new(
        "multiply-adds with literals and modifiers",
        body,
        lanes,
        move |[a, b, c, _]| {
            [
                Mods::NONE.fused(a, constant, b),
                Want::of(a * b + constant),
                Mods::NONE.fused(signed.source(a, 0), b, signed.source(c, 2)),
                scaled.plain(a * scaled.source(b, 1) + c),
            ]
        },
    )
}

/// The accumulating forms in the long encoding, with source and output
/// modifiers.
fn long_accumulators(lanes: Vec<[u32; 4]>) -> Case {
    let doubled = Mods {
        omod: 1,
        ..Mods::NONE
    };
    let negated = Mods {
        neg: 1,
        ..Mods::NONE
    };
    let sizes = Mods {
        abs: 3,
        ..Mods::NONE
    };
    let body = [
        Mods::CLAMP.on(vop3("v_fmac_f32", STORED, A, B)),
        doubled.on(vop3("v_mac_f32", STORED + 1, A, B)),
        negated.on(vop3("v_fmac_legacy_f32", STORED + 2, A, B)),
        sizes.on(vop3_three("v_fma_legacy_f32", STORED + 3, A, B, C)),
    ]
    .concat();
    Case::new(
        "long accumulating multiply-adds",
        body,
        lanes,
        move |[a, b, c, d]| {
            [
                Mods::CLAMP.fused(a, b, d),
                doubled.plain(a * b + d),
                Want::of(legacy(-a, b) + d),
                Want::of(legacy(a.abs(), b.abs()) + c),
            ]
        },
    )
}

/// Reciprocals, roots, logarithms and powers near the true ones, and
/// roundings exact.
#[test]
fn reciprocals_roots_logarithms_and_powers() {
    let lanes = lanes(&firsts(&[
        -0.0,
        0.0,
        f32::INFINITY,
        f32::NEG_INFINITY,
        -4.0,
        1e-30,
        0.999_999_9,
    ]));
    let roots = vec![
        vop1("v_rcp_f32", STORED, A),
        vop1("v_rsq_f32", STORED + 1, A),
        vop1("v_sqrt_f32", STORED + 2, A),
        vop1("v_log_f32", STORED + 3, A),
    ];
    let powers = vec![
        vop1("v_exp_f32", STORED, A),
        vop1("v_rcp_iflag_f32", STORED + 1, A),
        vop1("v_trunc_f32", STORED + 2, A),
        vop1("v_floor_f32", STORED + 3, A),
    ];
    check_all(&[
        Case::new(
            "reciprocals, roots and logarithms",
            roots,
            lanes.clone(),
            |[a, ..]| {
                let x = f64::from(a);
                [
                    Want::Near(narrow(1.0 / x), 2),
                    Want::Near(narrow(1.0 / x.sqrt()), 3),
                    Want::Near(narrow(x.sqrt()), 3),
                    logarithm(a),
                ]
            },
        ),
        Case::new("powers and roundings", powers, lanes, |[a, ..]| {
            [
                Want::Near(narrow(f64::from(a).exp2()), 3),
                Want::Near(narrow(1.0 / f64::from(a)), 2),
                Want::of(a.trunc()),
                Want::of(a.floor()),
            ]
        }),
    ]);
}

/// Roundings, the fraction below 1 and sines and cosines of turns, with
/// source modifiers.
#[test]
fn roundings_fractions_sines_and_cosines() {
    let lanes = lanes(&firsts(&[
        -1e-10,
        1e-10,
        -0.0,
        1.0,
        -1.0,
        0.25,
        -0.25,
        255.0,
        255.5,
        255.25,
        -255.25,
        10_000.125,
        65_504.0,
        f32::from_bits(0x3EFF_FFFF),
        -2.5,
    ]));
    let fractions = [
        vec![
            vop1("v_ceil_f32", STORED, A),
            vop1("v_rndne_f32", STORED + 1, A),
            vop1("v_fract_f32", STORED + 2, A),
        ],
        Mods {
            neg: 1,
            ..Mods::NONE
        }
        .on(vop3("v_fract_f32", STORED + 3, A, 0)),
    ]
    .concat();
    let sines = [
        vec![
            vop1("v_sin_f32", STORED, A),
            vop1("v_cos_f32", STORED + 1, A),
        ],
        Mods {
            neg: 1,
            ..Mods::NONE
        }
        .on(vop3("v_sin_f32", STORED + 2, A, 0)),
        Mods {
            abs: 1,
            ..Mods::NONE
        }
        .on(vop3("v_cos_f32", STORED + 3, A, 0)),
    ]
    .concat();
    check_all(&[
        Case::new(
            "roundings and fractions",
            fractions,
            lanes.clone(),
            |[a, ..]| {
                [
                    Want::of(a.ceil()),
                    Want::of(a.round_ties_even()),
                    Want::of(fraction(a)),
                    Want::of(fraction(-a)),
                ]
            },
        ),
        Case::new("sines and cosines of turns", sines, lanes, |[a, ..]| {
            [
                turns(a, false),
                turns(a, true),
                turns(-a, false),
                turns(a.abs(), true),
            ]
        }),
    ]);
}

/// Conversions from floats to integers, saturating; from integers and
/// their bytes and low nibble to floats; and to halves toward zero and
/// bytes.
#[test]
fn conversions() {
    let to_integers = vec![
        vop1("v_cvt_i32_f32", STORED, A),
        vop1("v_cvt_u32_f32", STORED + 1, A),
        vop1("v_cvt_flr_i32_f32", STORED + 2, A),
        vop1("v_cvt_rpi_i32_f32", STORED + 3, A),
    ];
    let integer_edges = firsts(&[
        2_147_483_520.0,
        2_147_483_648.0,
        4_294_967_040.0,
        4_294_967_296.0,
        -2_147_483_648.0,
        -2_147_483_904.0,
        f32::from_bits(0x3EFF_FFFF),
        -0.5,
        2.5,
        -2.5,
        -1.5,
        f32::from_bits(0xBEFF_FFFF),
        -1e10,
    ]);
    let to_floats = vec![
        vop1("v_cvt_f32_i32", STORED, A),
        vop1("v_cvt_f32_u32", STORED + 1, A),
        vop1("v_cvt_f32_ubyte1", STORED + 2, A),
        vop1("v_cvt_off_f32_i4", STORED + 3, A),
    ];
    let halved = Mods {
        omod: 3,
        ..Mods::NONE
    };
    let bytes = [
        vec![
            vop1("v_cvt_f32_ubyte0", STORED, A),
            vop1("v_cvt_f32_ubyte2", STORED + 1, A),
            vop1("v_cvt_f32_ubyte3", STORED + 2, A),
        ],
        halved.on(vop3("v_cvt_f32_u32", STORED + 3, A, 0)),
    ]
    .concat();
    check_all(&[
        Case::new(
            "conversions to integers",
            to_integers,
            lanes(&integer_edges),
            |[a, ..]| converted(a).map(Want::Bits),
        ),
        Case::dwords(
            "conversions to floats",
            to_floats,
            integer_lanes(),
            |[a, ..]| {
                let nibble = f32::from(i8::try_from((a << 28).cast_signed() >> 28).unwrap());
                [
                    Want::of(signed_float(a)),
                    unsigned_float(a, Mods::NONE),
                    Want::of(f32::from(a.to_le_bytes()[1])),
                    Want::of(nibble * 0.0625),
                ]
            },
        ),
        Case::dwords("bytes to floats", bytes, integer_lanes(), move |[a, ..]| {
            let [first, _, third, fourth] = a.to_le_bytes();
            [
                Want::of(f32::from(first)),
                Want::of(f32::from(third)),
                Want::of(f32::from(fourth)),
                unsigned_float(a, halved),
            ]
        }),
        halves_and_bytes(),
    ]);
}

/// Floats packed as halves toward zero, short and long with modifiers,
/// and as bytes written into a dword at the byte a constant or the lane
/// picks.
fn halves_and_bytes() -> Case {
    let signed = Mods {
        abs: 1,
        neg: 3,
        ..Mods::NONE
    };
    let body = [
        vec![vop2("v_cvt_pkrtz_f16_f32", STORED, A, LOADED + 1)],
        vop3_three("v_cvt_pk_u8_f32", STORED + 1, A, int(1), D).to_vec(),
        vop3_three("v_cvt_pk_u8_f32", STORED + 2, B, C, D).to_vec(),
        signed.on(vop3("v_cvt_pkrtz_f16_f32", STORED + 3, A, B)),
    ]
    .concat();
    let picker = |index: u32| f32::from_bits(index);
    let held = f32::from_bits(0x1234_5678);
    let edges = [
        [65_504.0, 70_000.0, picker(1), held],
        [65_520.0, -65_519.0, picker(2), held],
        [1e-5, -1e-8, picker(3), held],
        [f32::INFINITY, f32::NEG_INFINITY, picker(0), held],
        [f32::NAN, 0.1, picker(1), held],
        [254.5, 255.5, picker(2), held],
        [-0.5, 300.0, picker(3), held],
        [0.5, 1.5, picker(1), held],
        [2.5, -3.0, picker(2), held],
        [127.49, f32::NAN, picker(3), held],
        [1.0 / 3.0, -0.0, picker(0), held],
    ];
    Case::dwords(
        "halves toward zero and bytes",
        body,
        lanes(&edges),
        move |[a, b, c, d]| {
            let [first, second] = [a, b].map(f32::from_bits);
            let pair = |low: f32, high: f32| {
                Want::Halves(half_toward_zero(low) | (half_toward_zero(high) << 16))
            };
            [
                pair(first, second),
                Want::Bits(byte_written(first, 1, d)),
                Want::Bits(byte_written(second, c, d)),
                pair(signed.source(first, 0), signed.source(second, 1)),
            ]
        },
    )
}

/// The cube face functions of directions along and between the axes,
/// with zeros, infinities and NaNs.
#[test]
fn cube_faces() {
    let body = [
        vop3_three("v_cubeid_f32", STORED, A, B, C),
        vop3_three("v_cubesc_f32", STORED + 1, A, B, C),
        vop3_three("v_cubetc_f32", STORED + 2, A, B, C),
        vop3_three("v_cubema_f32", STORED + 3, A, B, C),
    ]
    .concat();
    let edges = [
        [1.0, 0.0, 0.0, 0.0],
        [-1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, -1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, -1.0, 0.0],
        [1.0, 1.0, 1.0, 0.0],
        [1.0, 1.0, 0.5, 0.0],
        [-2.0, 2.0, 1.0, 0.0],
        [2.0, -2.0, -2.0, 0.0],
        [-0.0, -0.0, -0.0, 0.0],
        [-3.0, 0.5, 2.5, 0.0],
        [0.25, -0.75, 0.5, 0.0],
        [f32::NAN, 1.0, 0.5, 0.0],
        [f32::INFINITY, 1.0, f32::NEG_INFINITY, 0.0],
    ];
    check_all(&[Case::new(
        "cube faces",
        body,
        lanes(&edges),
        |[a, b, c, _]| cube([a, b, c]).map(Want::of),
    )]);
}

/// Moves of floats with source and output modifiers, a select of floats
/// by a carry mask, and SDWA on float operations: source modifiers,
/// clamp, an output modifier and a result placed in the high word.
#[test]
fn moves_selects_and_sub_dword_addressing() {
    let clamped = Mods {
        abs: 1,
        clamp: true,
        ..Mods::NONE
    };
    let moves = [
        Mods {
            neg: 1,
            ..Mods::NONE
        }
        .on(vop3("v_mov_b32", STORED, A, 0)),
        clamped.on(vop3("v_mov_b32", STORED + 1, B, 0)),
        vop3_carry("v_add_co_u32", SCRATCH, CARRY, [C, D, 0]).to_vec(),
        Mods {
            neg: 1,
            abs: 2,
            ..Mods::NONE
        }
        .on(vop3_three("v_cndmask_b32", STORED + 2, A, B, CARRY)),
        Mods {
            omod: 3,
            ..Mods::NONE
        }
        .on(vop3("v_mov_b32", STORED + 3, A, 0)),
    ]
    .concat();
    let whole = sdwa(LOADED, [DWORD, 0], [DWORD, DWORD], 0);
    let addressed = vec![
        vop2("v_add_f32", STORED, SDWA, LOADED + 1),
        whole | SDWA_NEGATE_FIRST | SDWA_ABS_SECOND,
        vop2("v_mul_f32", STORED + 1, SDWA, LOADED + 1),
        whole | SDWA_CLAMP,
        vop2("v_sub_f32", STORED + 2, SDWA, LOADED + 1),
        whole | SDWA_DOUBLE,
        vop2("v_add_f32", STORED + 3, SDWA, LOADED + 1),
        sdwa(LOADED, [HIGH_WORD, PRESERVE], [DWORD, DWORD], 0),
    ];
    let finite: Vec<f32> = POOL.into_iter().filter(|x| x.is_finite()).collect();
    check_all(&[
        Case::dwords(
            "moves and selects of floats",
            moves,
            lanes(&pairs()),
            move |lane| {
                let [a, b, ..] = lane.map(f32::from_bits);
                let carried = lane[2].checked_add(lane[3]).is_none();
                [
                    Want::of(-a),
                    clamped.plain(b.abs()),
                    Want::of(if carried { b.abs() } else { -a }),
                    Want::of(a * 0.5),
                ]
            },
        ),
        Case::new(
            "SDWA float operations",
            addressed,
            lanes_of(&finite, &[]),
            |[a, b, _, d]| {
                [
                    Want::of(-a + b.abs()),
                    Mods::CLAMP.plain(a * b),
                    Want::of((a - b) * 2.0),
                    Want::Bits((d.to_bits() & 0xFFFF) | ((a + b).to_bits() << 16)),
                ]
            },
        ),
    ]);
}

/// The division helpers: `v_div_scale_f32` scales and sets VCC for tiny
/// and huge operands, `v_div_fmas_f32` scales where VCC says, and
/// `v_div_fixup_f32` gives the special quotients; the flag and the fixup
/// fold on constants.
#[test]
fn division_helpers() {
    let body = [
        vop3_carry("v_div_scale_f32", STORED, VCC_LO, [A, B, C]),
        vop3_three("v_cndmask_b32", STORED + 1, int(0), int(1), VCC_LO),
        vop3_three("v_div_fmas_f32", STORED + 2, B, C, D),
        vop3_three("v_div_fixup_f32", STORED + 3, A, B, C),
    ]
    .concat();
    let ordinary = [1.0, 2.0, 3.0, 0.5, -1.5, 4.0, 10.0, 100.0, -7.25, 0.75, 6.0];
    let mut lanes: Vec<[u32; 4]> = DIVISIONS.iter().map(|&lane| floats(lane)).collect();
    let mut index = 0;
    while lanes.len() < GROUP {
        let pick = |step: usize| ordinary[(index * step + step) % ordinary.len()];
        let [denominator, numerator, addend] = [pick(1), pick(3), pick(5)];
        let value = if index % 2 == 0 {
            denominator
        } else {
            numerator
        };
        lanes.push(floats([value, denominator, numerator, addend]));
        index += 1;
    }
    let case = Case::dwords("division helpers", body, lanes, |lane| {
        let [value, denominator, numerator, addend] = lane;
        let (scaled, flag) = divide_scale(value, denominator, numerator);
        let [under, over, plus] = [denominator, numerator, addend].map(f32::from_bits);
        [
            Want::Bits(scaled),
            Want::Bits(u32::from(flag)),
            divide_fused(under, over, plus, flag),
            Want::Bits(divide_fixup(value, denominator, numerator)),
        ]
    });
    check_folded(&case, &[1, 3]);
    check_all(&[case]);
}

/// The host forms make shorter programs where they stand in: an NVIDIA
/// host's maximum, median of a value and two constants and product of a
/// value with itself; an RDNA host's fraction and legacy product of two
/// bounded factors or with a nonzero constant, where an NVIDIA host keeps
/// the zero test that gives +0.
#[test]
fn host_forms_are_shorter() {
    let size = |body: &[u32], forms: u32| {
        let output = lowered_for(&program(body), false, host(forms)).unwrap();
        output.finished.container.len()
    };
    let nvidia = [
        vec![vop2("v_max_f32", STORED, A, LOADED + 1)],
        vop3_three("v_med3_f32", STORED, A, INLINE_ONE, INLINE_FOUR).to_vec(),
        vec![vop2("v_mul_legacy_f32", STORED, A, LOADED)],
    ];
    for body in &nvidia {
        assert!(size(body, NVIDIA) < size(body, 0), "{body:x?}");
    }
    let bounded = [
        vop3_three("v_med3_f32", SCRATCH, A, INLINE_ONE, INLINE_FOUR).to_vec(),
        vop3_three("v_med3_f32", SCRATCH + 1, B, INLINE_HALF, INLINE_TWO).to_vec(),
        vec![vop2("v_mul_legacy_f32", STORED, vgpr(SCRATCH), SCRATCH + 1)],
    ]
    .concat();
    let rdna = [
        vec![vop1("v_fract_f32", STORED, A)],
        bounded,
        vec![vop2("v_mul_legacy_f32", STORED, INLINE_HALF, LOADED)],
    ];
    for body in &rdna {
        assert!(size(body, RDNA) < size(body, NVIDIA), "{body:x?}");
    }
}

/// Float operations with modifiers their integer sources or results
/// cannot take, selects and divisions by a lane mask held as a number,
/// and the float operations not taken yet, with the reasons they refuse a
/// store of the result.
fn refusals() -> Vec<(Vec<u32>, &'static str)> {
    let carry = vop3_carry("v_add_co_u32", SCRATCH, CARRY, [A, B, 0]).to_vec();
    vec![
        (
            Mods::CLAMP.on(vop3("v_cvt_i32_f32", STORED, A, 0)),
            INTEGER_RESULT,
        ),
        (
            Mods {
                abs: 1,
                ..Mods::NONE
            }
            .on(vop3("v_cvt_f32_i32", STORED, A, 0)),
            INTEGER_MODIFIERS,
        ),
        (
            Mods {
                omod: 1,
                ..Mods::NONE
            }
            .on(vop3("v_cvt_pkrtz_f16_f32", STORED, A, B)),
            INTEGER_RESULT,
        ),
        (
            Mods {
                neg: 2,
                ..Mods::NONE
            }
            .on(vop3_three("v_cvt_pk_u8_f32", STORED, A, B, C)),
            INTEGER_MODIFIERS,
        ),
        (
            [
                carry,
                Mods::CLAMP.on(vop3_three("v_cndmask_b32", STORED, A, B, CARRY)),
            ]
            .concat(),
            INTEGER_RESULT,
        ),
        (
            [
                vec![sop1("s_mov_b32", CARRY, int(0))],
                Mods {
                    neg: 1,
                    ..Mods::NONE
                }
                .on(vop3_three("v_cndmask_b32", STORED, A, B, CARRY)),
            ]
            .concat(),
            OPAQUE_MASK,
        ),
        (
            [
                vec![sop1("s_mov_b32", VCC_LO, int(0))],
                vop3_three("v_div_fmas_f32", STORED, A, B, C).to_vec(),
            ]
            .concat(),
            OPAQUE_MASK,
        ),
        (
            vop3p("v_fma_mix_f32", STORED, [A, B, C], [0, 0, 0]).to_vec(),
            "v_fma_mix_f32",
        ),
        (vec![vop1("v_cvt_f32_f64", STORED, A)], "v_cvt_f32_f64"),
        (vec![vop1("v_cvt_f16_f32", STORED, A)], "v_cvt_f16_f32"),
        (vop3("v_ldexp_f32", STORED, A, B).to_vec(), "v_ldexp_f32"),
        (
            vop3("v_pack_b32_f16", STORED, A, B).to_vec(),
            "v_pack_b32_f16",
        ),
    ]
}

/// Modifiers an integer source or result cannot take, a lane mask held as
/// a number and the float operations not taken yet each refuse a store of
/// the result, by reason.
#[test]
fn refuses_float_forms_it_does_not_take() {
    for (body, reason) in refusals() {
        let refusal = lowered(&program(&body), false).unwrap_err();
        assert_eq!(refusal.reason, reason, "{body:x?}");
    }
}
