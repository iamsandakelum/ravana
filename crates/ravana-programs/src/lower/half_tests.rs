//! The vector ALU's 16-bit and packed tests: every 16-bit and packed
//! operation gives in each lane what a model of the ISA gives, on WARP and
//! on the card, lowered for a host with none of the float forms; lowered
//! for an NVIDIA host it gives the same on an NVIDIA card, and lowered for
//! an RDNA host the validator takes it. A float half is computed in floats
//! as the host computes it and rounded by the host's conversion, toward
//! zero or to nearest even, or to nearest even alone where the switch says
//! so, a packed or mixed one always by the host's; the host's reciprocals,
//! roots, logarithms, powers, sines and cosines are near. They cover
//! sources from either half by `op_sel` and SDWA, float inline constants as
//! halves, results to either half with the other kept or cleared, every
//! modifier, packed halves picked, negated and clamped, packed integers
//! seeing a float constant's bits, 1/(2π) in packed sums as the card
//! cases give it, an output modifier scaling a sum before clamp, the mixed
//! multiply-adds of floats and halves, packing, the integer operations
//! folded, and what is refused, by reason.

use super::card::{LOADED, MINUS_ONE, STORED, lowered};
use super::checks::{
    A, B, C, Case, GROUP, HALF_SIGN, HalfWant, INTEGER_MODIFIERS, INTEGER_RESULT, Mods, Want,
    check_all, check_folded, extreme, half_nearest, half_toward_zero, medians, narrow, program,
    turned, widened,
};
use super::options::LowerSwitches;
use crate::encode::{Random, SDWA, int, sdwa, vgpr, vop1, vop2, vop3, vop3_three, vop3p};

/// The inline constant 0.5, the half 0x3800.
const INLINE_HALF: u32 = 240;

/// The inline constant 1.0, the half 0x3C00.
const INLINE_ONE: u32 = 242;

/// The inline constant 2.0, the half 0x4000.
const INLINE_TWO: u32 = 244;

/// The inline constant -2.0, the half 0xC000.
const INLINE_MINUS_TWO: u32 = 245;

/// The inline constant 4.0, the half 0x4400.
const INLINE_FOUR: u32 = 246;

/// The inline constant -4.0, the half 0xC400.
const INLINE_MINUS_FOUR: u32 = 247;

/// The inline constant 1/(2π), the half 0x3118.
const INLINE_TURN: u32 = 248;

/// The bits of the float inline constants from source code 240 on.
const FLOATS: [u32; 9] = [
    0x3F00_0000,
    0xBF00_0000,
    0x3F80_0000,
    0xBF80_0000,
    0x4000_0000,
    0xC000_0000,
    0x4080_0000,
    0xC080_0000,
    0x3E22_F983,
];

/// The halves of the float inline constants from source code 240 on.
const HALVES: [u32; 9] = [
    0x3800, 0xB800, 0x3C00, 0xBC00, 0x4000, 0xC000, 0x4400, 0xC400, 0x3118,
];

/// The SDWA selection of a dword's first byte.
const FIRST_BYTE: u32 = 0;

/// The SDWA selection of a dword's second byte.
const SECOND_BYTE: u32 = 1;

/// The SDWA selection of a dword's low word.
const LOW_WORD: u32 = 4;

/// The SDWA selection of a dword's high word.
const HIGH_WORD: u32 = 5;

/// The SDWA selection of the whole dword.
const DWORD: u32 = 6;

/// The SDWA destination fill with zeros.
const PAD: u32 = 0;

/// The SDWA destination fill with the field's sign.
const SEXT: u32 = 1;

/// The SDWA destination fill keeping the register's other bits.
const PRESERVE: u32 = 2;

/// The SDWA bit clamping the result.
const SDWA_CLAMP: u32 = 1 << 13;

/// The SDWA output modifier doubling the result.
const SDWA_DOUBLE: u32 = 1 << 14;

/// The SDWA output modifier halving the result.
const SDWA_HALVE: u32 = 3 << 14;

/// The SDWA bit negating source 0.
const SDWA_NEGATE_FIRST: u32 = 1 << 20;

/// The SDWA bit taking source 1's absolute value.
const SDWA_ABS_SECOND: u32 = 1 << 29;

/// The `op_sel` bit putting a 16-bit result in the destination's high
/// half.
const HIGH_RESULT: u32 = 1 << 3;

/// The bits of the float halfway between the largest half below 1 and 1.
const HALF_ROUNDS_UP: u32 = 0x3F7F_F000;

/// The bits of the largest half below 1, as a float.
const HALF_BELOW_ONE: u32 = 0x3F7F_E000;

/// How far, relatively, the host's reciprocal, root, logarithm or power
/// may be from the true one before its rounding to a half.
const HOST_ERROR: f32 = 1.0 / 262_144.0;

/// Why an SDWA selection of a byte of a 16-bit operand is refused.
const BYTE_OPERAND: &str = "a byte of a 16-bit operand";

/// Why an SDWA destination of a byte of a 16-bit result is refused.
const BYTE_RESULT: &str = "a byte of a 16-bit result";

/// The float operations of one half.
const ONE_SOURCE: [&str; 12] = [
    "v_rcp_f16",
    "v_sqrt_f16",
    "v_rsq_f16",
    "v_log_f16",
    "v_exp_f16",
    "v_fract_f16",
    "v_trunc_f16",
    "v_floor_f16",
    "v_ceil_f16",
    "v_rndne_f16",
    "v_sin_f16",
    "v_cos_f16",
];

/// The halves lanes are made of: zeros, ones, halves and other short
/// numbers, a tenth and a third, 255, 100 and 1000, the halves either side
/// of 1 and one three steps past it, the largest half, its negation and
/// 32768, the least normal half, subnormals, infinities and NaNs.
const POOL: [u32; 34] = [
    0x0000, 0x8000, 0x3C00, 0xBC00, 0x3800, 0x4000, 0x3E00, 0x4200, 0xC100, 0x2E66, 0x3555, 0x4700,
    0x5BF8, 0x63D0, 0x5640, 0xD640, 0x4B00, 0x3C01, 0x3BFF, 0x3C03, 0x7BFF, 0xFBFF, 0x7800, 0x0400,
    0x03FF, 0x0001, 0x8001, 0x0200, 0x1400, 0x7C00, 0xFC00, 0x7E00, 0x7C01, 0xFE00,
];

/// Lanes whose halves are edges of the 16-bit integers, 0, 1, the largest
/// and the sign bit and those beside them, shifts past 15, and of halves.
const EDGES: [[u32; 4]; 8] = [
    [0x0000_0000, 0xFFFF_FFFF, 0x8000_7FFF, 0x0001_0010],
    [0xFFFF_0001, 0x0011_000F, 0x7FFF_8000, 0x1234_ABCD],
    [0x8000_8000, 0x0010_001F, 0xFFFF_0000, 0x0000_FFFF],
    [0x7FFF_7FFF, 0x8001_FFFE, 0x0003_0005, 0xFEDC_BA98],
    [0x3C00_BC00, 0x7C00_FC00, 0x7E00_0001, 0x03FF_0400],
    [0x3BFF_3C01, 0x3800_B800, 0x7BFF_FBFF, 0x5640_D640],
    [0x0001_8001, 0x4000_C000, 0x0200_8200, 0x7C01_FE00],
    [0x3555_2E66, 0x4700_4B00, 0x63D0_5BF8, 0x1400_9400],
];

/// Floats about the halves' range: the largest half, below and at halfway
/// past it, 2^16 and 10^10; the least half, half of it, a tie and below it,
/// the least normal half, the largest subnormal one and halfway past it;
/// 1 and ties beside it, one just past a tie, a negative tie, halfway from
/// the largest half below 1, a tenth, a third, a tie by 3; -65520, zeros,
/// infinities and NaNs.
const FLOAT_EDGES: [u32; 28] = [
    0x477F_E000,
    0x477F_EFFF,
    0x477F_F000,
    0x4780_0000,
    0x5015_02F9,
    0x3380_0000,
    0x3300_0000,
    0x3340_0000,
    0x32FF_FFFF,
    0x3880_0000,
    0x387F_C000,
    0x387F_E000,
    0x3F80_0000,
    0x3F80_1000,
    0x3F80_3000,
    0x3F80_1001,
    0xBF80_1000,
    0x3F7F_F000,
    0x3DCC_CCCD,
    0x3EAA_AAAB,
    0x4040_3000,
    0xC77F_F000,
    0x0000_0000,
    0x8000_0000,
    0x7F80_0000,
    0xFF80_0000,
    0x7FC0_0000,
    0xFFC0_0001,
];

/// Lanes of halves: `edges` first, then each pair of the pool's halves
/// low in the first two dwords with others about them, then seeded random
/// dwords, to a whole number of groups.
fn lanes(edges: &[[u32; 4]]) -> Vec<[u32; 4]> {
    let mut lanes = edges.to_vec();
    let count = POOL.len();
    for (index, &first) in POOL.iter().enumerate() {
        for (other, &second) in POOL.iter().enumerate() {
            let third = POOL[(index * 7 + other * 3 + 5) % count];
            let fourth = POOL[(index * 13 + other * 5 + 1) % count];
            lanes.push([
                first | (third << 16),
                second | (fourth << 16),
                third | (first << 16),
                fourth | (second << 16),
            ]);
        }
    }
    let mut random = Random(0x9E37_79B9_7F4A_7C15);
    while lanes.len() < count * count + 4 * GROUP || !lanes.len().is_multiple_of(GROUP) {
        lanes.push([0; 4].map(|_: u32| u32::try_from(random.next() >> 32).unwrap()));
    }
    lanes
}

/// Lanes of floats about the halves' range: the edges in turn, then
/// seeded random floats from 2^-30 to 2^18 of both signs, to four groups.
fn float_lanes() -> Vec<[u32; 4]> {
    let count = FLOAT_EDGES.len();
    let mut lanes: Vec<[u32; 4]> = (0..count)
        .map(|index| std::array::from_fn(|place| FLOAT_EDGES[(index + place * 7) % count]))
        .collect();
    let mut random = Random(0xD1B5_4A32_D192_ED03);
    while lanes.len() < 4 * GROUP || !lanes.len().is_multiple_of(GROUP) {
        lanes.push([0; 4].map(|_: u32| {
            let bits = u32::try_from(random.next() >> 32).unwrap();
            let exponent = 97 + random.below(49_u32);
            (bits & 0x807F_FFFF) | (exponent << 23)
        }));
    }
    lanes
}

/// The modifiers `abs` and `neg`, clamp where `clamp`, and the output
/// modifier `omod`.
const fn mods(abs: u32, neg: u32, clamp: bool, omod: u32) -> Mods {
    Mods {
        abs,
        neg,
        clamp,
        omod,
    }
}

/// The half in the low half of `dword`, or in its high half when `high`.
const fn half_of(dword: u32, high: bool) -> u32 {
    if high { dword >> 16 } else { dword & 0xFFFF }
}

/// The 16-bit integer `x` extended by its sign.
const fn signed(x: u32) -> i32 {
    (x << 16).cast_signed() >> 16
}

/// The dword the source field `field` gives in `lane`: a lane dword, an
/// inline integer, or an inline float, as its half where `halves`, else
/// as its float's bits.
fn operand(field: u32, lane: [u32; 4], halves: bool) -> u32 {
    let at = |base: u32| usize::try_from(field - base).unwrap();
    match field {
        128..=192 => field - 128,
        193..=208 => (192 - field.cast_signed()).cast_unsigned(),
        240..=248 if halves => HALVES[at(240)],
        240..=248 => FLOATS[at(240)],
        _ => lane[at(A)],
    }
}

/// What the float results `made` of a 16-bit operation may be as a half:
/// each finished as `mods` say, then rounded toward zero or to nearest
/// even by the host's conversion, or to nearest even alone when
/// `nearest`.
fn rounded(mods: Mods, made: &[f32], nearest: bool) -> HalfWant {
    let mut halves = Vec::new();
    for &x in made {
        for bits in mods.finished(x) {
            let value = f32::from_bits(bits);
            let even = half_nearest(value);
            let ways = if nearest {
                [even, even]
            } else {
                [half_toward_zero(value), even]
            };
            for way in ways {
                if !halves.contains(&way) {
                    halves.push(way);
                }
            }
        }
    }
    HalfWant::among(&halves)
}

/// The dword `old` with the half `made` in its high half when `high`, else
/// in its low half, its other half kept.
fn placed(old: u32, made: HalfWant, high: bool) -> Want {
    let kept = |bits: u32| HalfWant::Exact(bits & 0xFFFF);
    Want::Halves(if high {
        [kept(old), made]
    } else {
        [made, kept(old >> 16)]
    })
}

/// The half `half` with its absolute value and then its negation taken on
/// its bits, as `mods` say of source `index`.
const fn signs(mods: Mods, half: u32, index: usize) -> u32 {
    let size = if (mods.abs >> index) & 1 == 1 {
        half & 0x7FFF
    } else {
        half
    };
    if (mods.neg >> index) & 1 == 1 {
        size ^ HALF_SIGN
    } else {
        size
    }
}

/// How many sources the 16-bit operation `name` reads.
fn reads(name: &str) -> usize {
    if matches!(
        name,
        "v_fma_f16" | "v_max3_f16" | "v_min3_f16" | "v_med3_f16"
    ) {
        3
    } else if name.starts_with("v_cvt_") || ONE_SOURCE.contains(&name) {
        1
    } else {
        2
    }
}

/// The console's fraction of the widened half `x`: a NaN for an infinity
/// or a NaN, and below 1 as a half, those from halfway to 1 on held to the
/// largest half below it.
fn half_fraction(x: f32) -> f32 {
    if !x.is_finite() {
        return f32::NAN;
    }
    let made = x - x.floor();
    if made >= f32::from_bits(HALF_ROUNDS_UP) {
        f32::from_bits(HALF_BELOW_ONE)
    } else {
        made
    }
}

/// What the exact float operation `name` of halves, plain or packed, gives
/// the widened operands `[a, b, c]` as the host computes it: sums,
/// differences and products rounded once, a multiply-add's exact product
/// rounded with its sum, and the console's maxima, minima, medians,
/// roundings and fractions.
fn exactly(name: &str, [a, b, c]: [f32; 3]) -> Vec<f32> {
    let made = match name.replace("v_pk_", "v_").as_str() {
        "v_add_f16" => a + b,
        "v_sub_f16" => a - b,
        "v_subrev_f16" => b - a,
        "v_mul_f16" => a * b,
        "v_max_f16" => extreme(true, a, b),
        "v_min_f16" => extreme(false, a, b),
        "v_max3_f16" => extreme(true, extreme(true, a, b), c),
        "v_min3_f16" => extreme(false, extreme(false, a, b), c),
        "v_med3_f16" => return medians([a, b, c]),
        "v_fma_f16" | "v_fmac_f16" => a * b + c,
        "v_trunc_f16" => a.trunc(),
        "v_floor_f16" => a.floor(),
        "v_ceil_f16" => a.ceil(),
        "v_rndne_f16" => a.round_ties_even(),
        "v_fract_f16" => half_fraction(a),
        _ => panic!("{name}"),
    };
    vec![made]
}

/// What the host's approximation of the float operation `name` of the
/// widened half `a` may give as a half, if it is one: near the true one,
/// a zero of either sign for a zero; a sine or cosine exact where the
/// console's is, rounded to nearest even alone when `nearest`.
fn approximate(name: &str, a: f32, nearest: bool) -> Option<HalfWant> {
    let x = f64::from(a);
    let near = |made: f64, by: fn(f32) -> f32| {
        let made = narrow(made);
        if made == 0.0 {
            HalfWant::among(&[0, HALF_SIGN])
        } else {
            HalfWant::Within(made, by(made))
        }
    };
    let relative: fn(f32) -> f32 = |made| made.abs() * HOST_ERROR;
    Some(match name {
        "v_rcp_f16" => near(1.0 / x, relative),
        "v_sqrt_f16" => near(x.sqrt(), relative),
        "v_rsq_f16" => near(1.0 / x.sqrt(), relative),
        "v_exp_f16" => near(x.exp2(), relative),
        "v_log_f16" => near(x.log2(), |made| made.abs().max(1.0) * HOST_ERROR),
        "v_sin_f16" | "v_cos_f16" => {
            let (made, error) = turned(a, name == "v_cos_f16");
            if error == 0.0 {
                rounded(Mods::NONE, &[made], nearest)
            } else {
                HalfWant::Within(made, error)
            }
        }
        _ => return None,
    })
}

/// The widened half `x` as a 16-bit integer, signed or not: clamped to
/// the integer's range, toward zero, a NaN as 0.
#[expect(
    clippy::cast_possible_truncation,
    reason = "clamped to the integer's range first"
)]
fn whole(x: f32, signed: bool) -> u32 {
    if x.is_nan() {
        return 0;
    }
    let (least, most) = if signed {
        (-32_768.0, 32_767.0)
    } else {
        (0.0, 65_535.0)
    };
    (x.clamp(least, most) as i32).cast_unsigned() & 0xFFFF
}

/// The half `half` as a normalized 16-bit integer, signed or not: its size
/// up to 1 times the scale, rounded to nearest even, negated where it is
/// negative, or 0 for an unsigned one; a NaN as 0.
#[expect(
    clippy::cast_possible_truncation,
    reason = "a whole number of at most 16 bits"
)]
fn normalized(half: u32, signed: bool) -> u32 {
    let x = widened(half);
    if x.is_nan() {
        return 0;
    }
    let scale = if signed { 32_767.0 } else { 65_535.0 };
    let size = (f64::from(x.abs()).min(1.0) * scale).round_ties_even();
    let made = match (x.is_sign_negative(), signed) {
        (false, _) => size,
        (true, true) => -size,
        (true, false) => 0.0,
    };
    (made as i32).cast_unsigned() & 0xFFFF
}

/// What the 16-bit integer operation `name`, plain or packed, gives `a`,
/// `b` and `c`, in a half.
fn short(name: &str, [a, b, c]: [u32; 3]) -> u32 {
    let operation = name
        .strip_prefix("v_pk_")
        .or_else(|| name.strip_prefix("v_"))
        .unwrap();
    let made = match operation {
        "add_nc_u16" | "add_u16" | "add_i16" => a.wrapping_add(b),
        "sub_nc_u16" | "sub_u16" | "sub_i16" => a.wrapping_sub(b),
        "mul_lo_u16" => a.wrapping_mul(b),
        "mad_u16" | "mad_i16" => a.wrapping_mul(b).wrapping_add(c),
        "lshlrev_b16" => b << (a & 15),
        "lshrrev_b16" => b >> (a & 15),
        "ashrrev_i16" => (signed(b) >> (a & 15)).cast_unsigned(),
        "max_u16" => a.max(b),
        "min_u16" => a.min(b),
        "max_i16" => signed(a).max(signed(b)).cast_unsigned(),
        "min_i16" => signed(a).min(signed(b)).cast_unsigned(),
        _ => panic!("{name}"),
    };
    made & 0xFFFF
}

/// A 16-bit operation of a case: its name and source fields, and in the
/// long encoding its modifiers and `op_sel`; short without them.
#[derive(Debug, Clone, Copy)]
struct Narrow {
    /// Its name.
    name: &'static str,
    /// Its source fields.
    sources: [u32; 3],
    /// Its modifiers and `op_sel` in the long encoding.
    long: Option<(Mods, u32)>,
}

/// What a 16-bit operation makes: a half, placed as the operation says,
/// or a whole dword.
#[derive(Debug, Clone, Copy)]
enum Made {
    /// A half.
    Half(HalfWant),
    /// A dword.
    Dword(Want),
}

impl Narrow {
    /// `name` of the lane's first three dwords, short.
    const fn short(name: &'static str) -> Self {
        Self {
            name,
            sources: [A, B, C],
            long: None,
        }
    }

    /// `name` of the lane's first three dwords, long with `mods` and
    /// `opsel`.
    const fn long(name: &'static str, mods: Mods, opsel: u32) -> Self {
        Self {
            name,
            sources: [A, B, C],
            long: Some((mods, opsel)),
        }
    }

    /// The same operation of `sources`.
    const fn of(self, sources: [u32; 3]) -> Self {
        Self { sources, ..self }
    }

    /// Its words, writing VGPR `to`.
    fn words(self, to: u32) -> Vec<u32> {
        let count = reads(self.name);
        let [first, second, third] = self.sources;
        let Some((mods, opsel)) = self.long else {
            return vec![if count == 1 {
                vop1(self.name, to, first)
            } else {
                vop2(self.name, to, first, second - vgpr(0))
            }];
        };
        let read = |index: usize, field: u32| if count > index { field } else { 0 };
        let [head, tail] = vop3_three(self.name, to, first, read(1, second), read(2, third));
        mods.on([head | (opsel << 11), tail])
    }

    /// Its modifiers and `op_sel`, none when short.
    fn modifiers(self) -> (Mods, u32) {
        self.long.unwrap_or((Mods::NONE, 0))
    }

    /// Whether its result goes to the destination's high half.
    fn high(self) -> bool {
        self.modifiers().1 & HIGH_RESULT != 0
    }

    /// The half source `index` reads in `lane`, the high one where `op_sel`
    /// says.
    fn half(self, lane: [u32; 4], index: usize) -> u32 {
        let high = (self.modifiers().1 >> index) & 1 == 1;
        half_of(operand(self.sources[index], lane, true), high)
    }

    /// Source `index` read in `lane` as a half widened, its absolute value
    /// taken and negated as the modifiers say.
    fn float(self, lane: [u32; 4], index: usize) -> f32 {
        let at = u32::try_from(index).unwrap();
        self.modifiers()
            .0
            .source(widened(self.half(lane, index)), at)
    }

    /// What it makes in `lane`, a float half rounded to nearest even alone
    /// when `nearest`.
    fn made(self, lane: [u32; 4], nearest: bool) -> Made {
        let (mods, _) = self.modifiers();
        let first = self.half(lane, 0);
        Made::Half(match self.name {
            "v_cvt_f32_f16" => return Made::Dword(mods.plain(self.float(lane, 0))),
            "v_pack_b32_f16" => {
                let packed =
                    [0, 1].map(|index| HalfWant::Exact(signs(mods, self.half(lane, index), index)));
                return Made::Dword(Want::Halves(packed));
            }
            "v_cvt_f16_u16" => rounded(mods, &[f32::from(u16::try_from(first).unwrap())], nearest),
            "v_cvt_f16_i16" => {
                let integer = i16::try_from(signed(first)).unwrap();
                rounded(mods, &[f32::from(integer)], nearest)
            }
            "v_cvt_f16_f32" => {
                let float = f32::from_bits(operand(self.sources[0], lane, false));
                rounded(mods, &[mods.source(float, 0)], nearest)
            }
            "v_cvt_u16_f16" => HalfWant::Exact(whole(self.float(lane, 0), false)),
            "v_cvt_i16_f16" => HalfWant::Exact(whole(self.float(lane, 0), true)),
            "v_cvt_norm_u16_f16" => HalfWant::Exact(normalized(signs(mods, first, 0), false)),
            "v_cvt_norm_i16_f16" => HalfWant::Exact(normalized(signs(mods, first, 0), true)),
            name if name.ends_with("_f16") => self.float_made(lane, nearest),
            name => HalfWant::Exact(short(name, [first, self.half(lane, 1), 0])),
        })
    }

    /// What it makes in `lane` as a float operation of halves, rounded to
    /// nearest even alone when `nearest`.
    fn float_made(self, lane: [u32; 4], nearest: bool) -> HalfWant {
        let mut x = [0.0; 3];
        for (index, value) in x.iter_mut().enumerate().take(reads(self.name)) {
            *value = self.float(lane, index);
        }
        if self.name == "v_fmac_f16" {
            x[2] = widened(half_of(lane[3], self.high()));
        }
        approximate(self.name, x[0], nearest)
            .unwrap_or_else(|| rounded(self.modifiers().0, &exactly(self.name, x), nearest))
    }

    /// What it leaves in `lane` in its destination, which held the lane's
    /// fourth dword.
    fn expected(self, lane: [u32; 4], nearest: bool) -> Want {
        match self.made(lane, nearest) {
            Made::Half(made) => placed(lane[3], made, self.high()),
            Made::Dword(want) => want,
        }
    }
}

/// The case `label` of four 16-bit operations writing VGPRs 6 to 9 in
/// `lanes`, float halves rounded to nearest even alone, and lowered so,
/// when `nearest`.
fn narrow_case(label: &'static str, ops: [Narrow; 4], lanes: Vec<[u32; 4]>, nearest: bool) -> Case {
    let body = (STORED..)
        .zip(ops)
        .flat_map(|(to, op)| op.words(to))
        .collect();
    let case = Case::dwords(label, body, lanes, move |lane| {
        ops.map(|op| op.expected(lane, nearest))
    });
    if nearest {
        case.with(LowerSwitches {
            f16_nearest: true,
            ..LowerSwitches::default()
        })
    } else {
        case
    }
}

/// A 16-bit operation of a case in sub-dword addressing, of the lane's
/// first two dwords: its name, its destination's selection and fill, its
/// sources' selections, and the bits of its modifiers in the SDWA dword.
#[derive(Debug, Clone, Copy)]
struct Addressed {
    /// Its name.
    name: &'static str,
    /// Its destination's selection and fill.
    destination: [u32; 2],
    /// Its sources' selections.
    selections: [u32; 2],
    /// The bits of its modifiers in the SDWA dword.
    extra: u32,
}

impl Addressed {
    /// Its words, writing VGPR `to`.
    fn words(self, to: u32) -> Vec<u32> {
        let head = if reads(self.name) == 1 {
            vop1(self.name, to, SDWA)
        } else {
            vop2(self.name, to, SDWA, LOADED + 1)
        };
        vec![
            head,
            sdwa(LOADED, self.destination, self.selections, 0) | self.extra,
        ]
    }

    /// The same operation in the long encoding: the high word selections
    /// as `op_sel` and the SDWA modifiers as the long encoding's.
    fn long(self) -> Narrow {
        let bit = |at: u32| (self.extra >> at) & 1;
        let high = |index: usize| u32::from(self.selections[index] == HIGH_WORD);
        let modifiers = mods(
            bit(21) | (bit(29) << 1),
            bit(20) | (bit(28) << 1),
            bit(13) == 1,
            (self.extra >> 14) & 3,
        );
        Narrow::long(self.name, modifiers, high(0) | (high(1) << 1))
    }

    /// What it leaves in `lane` in its destination, which held the lane's
    /// fourth dword: a half in the word its selection names, the other
    /// word kept where the fill preserves it, else 0.
    fn expected(self, lane: [u32; 4]) -> Want {
        match self.long().made(lane, false) {
            Made::Dword(want) => want,
            Made::Half(made) => {
                let [selection, fill] = self.destination;
                let keep = fill == PRESERVE && selection != DWORD;
                let other = |bits: u32| HalfWant::Exact(if keep { bits & 0xFFFF } else { 0 });
                Want::Halves(if selection == HIGH_WORD {
                    [other(lane[3]), made]
                } else {
                    [made, other(lane[3] >> 16)]
                })
            }
        }
    }
}

/// The case `label` of four 16-bit operations in sub-dword addressing
/// writing VGPRs 6 to 9.
fn addressed_case(label: &'static str, ops: [Addressed; 4]) -> Case {
    let body = (STORED..)
        .zip(ops)
        .flat_map(|(to, op)| op.words(to))
        .collect();
    Case::dwords(label, body, lanes(&EDGES), move |lane| {
        ops.map(|op| op.expected(lane))
    })
}

/// A packed operation or a mixed multiply-add of a case: its name and
/// source fields, its `op_sel`, `op_sel_hi`, neg and `neg_hi` bits, and
/// whether it clamps.
#[derive(Debug, Clone, Copy)]
struct Packed {
    /// Its name.
    name: &'static str,
    /// Its source fields.
    sources: [u32; 3],
    /// Its `op_sel`, `op_sel_hi`, neg and `neg_hi` bits.
    bits: [u32; 4],
    /// Whether it clamps.
    clamp: bool,
}

impl Packed {
    /// `name` of `sources` with `bits`, not clamped.
    const fn new(name: &'static str, sources: [u32; 3], bits: [u32; 4]) -> Self {
        Self {
            name,
            sources,
            bits,
            clamp: false,
        }
    }

    /// The same operation, clamped.
    const fn clamped(self) -> Self {
        Self {
            clamp: true,
            ..self
        }
    }

    /// Its words, writing VGPR `to`.
    fn words(self, to: u32) -> Vec<u32> {
        let [opsel, opsel_hi, neg, neg_hi] = self.bits;
        let [head, tail] = vop3p(self.name, to, self.sources, [opsel, opsel_hi, neg_hi]);
        vec![head | (u32::from(self.clamp) << 15), tail | (neg << 29)]
    }

    /// The modifiers its result is finished with: clamp or none.
    const fn finish(self) -> Mods {
        if self.clamp { Mods::CLAMP } else { Mods::NONE }
    }

    /// What it leaves in `lane` in its destination, which held the lane's
    /// fourth dword.
    fn expected(self, lane: [u32; 4]) -> Want {
        if self.name.starts_with("v_fma_mix") {
            self.mixed(lane)
        } else {
            Want::Halves([false, true].map(|high| self.half_made(lane, high)))
        }
    }

    /// The high half of its result in `lane` when `high`, else the low:
    /// each source's half that `op_sel_hi`, or `op_sel`, picks, a float one
    /// widened and negated where `neg_hi`, or neg, says, the result clamped
    /// where it says and rounded by the host's conversion.
    fn half_made(self, lane: [u32; 4], high: bool) -> HalfWant {
        let [opsel, opsel_hi, neg, neg_hi] = self.bits;
        let float = self.name.ends_with("_f16");
        let three = self.name.contains("_fma_") || self.name.contains("_mad_");
        let picks = if high { opsel_hi } else { opsel };
        let negations = if high { neg_hi } else { neg };
        let halves: [u32; 3] = std::array::from_fn(|index| {
            if index == 2 && !three {
                0
            } else {
                half_of(
                    operand(self.sources[index], lane, float),
                    (picks >> index) & 1 == 1,
                )
            }
        });
        if !float {
            return HalfWant::Exact(short(self.name, halves));
        }
        let x = std::array::from_fn(|index| {
            let wide = widened(halves[index]);
            if (negations >> index) & 1 == 1 {
                -wide
            } else {
                wide
            }
        });
        rounded(self.finish(), &exactly(self.name, x), false)
    }

    /// What a mixed multiply-add leaves in `lane`: of three floats, each a
    /// source's dword or, where `op_sel_hi` says, the half `op_sel` picks
    /// widened, its absolute value taken where `neg_hi` says and negated
    /// where neg says; the host's multiply-add, rounded once or twice, as
    /// a float, or clamped where it says and rounded by the host's
    /// conversion into the low or high half, the other kept.
    fn mixed(self, lane: [u32; 4]) -> Want {
        let [opsel, opsel_hi, neg, neg_hi] = self.bits;
        let [a, b, c]: [f32; 3] = std::array::from_fn(|index| {
            let bit = 1 << index;
            let float = if opsel_hi & bit == 0 {
                f32::from_bits(operand(self.sources[index], lane, false))
            } else {
                widened(half_of(
                    operand(self.sources[index], lane, true),
                    opsel & bit != 0,
                ))
            };
            let size = if neg_hi & bit == 0 {
                float
            } else {
                float.abs()
            };
            if neg & bit == 0 { size } else { -size }
        });
        let made = [a.mul_add(b, c), a * b + c];
        match self.name {
            "v_fma_mixlo_f16" => placed(lane[3], rounded(self.finish(), &made, false), false),
            "v_fma_mixhi_f16" => placed(lane[3], rounded(self.finish(), &made, false), true),
            _ => self.finish().either(made[0], made[1]),
        }
    }
}

/// The case `label` of four packed operations or mixed multiply-adds
/// writing VGPRs 6 to 9 in `lanes`.
fn packed_case(label: &'static str, ops: [Packed; 4], lanes: Vec<[u32; 4]>) -> Case {
    let body = (STORED..)
        .zip(ops)
        .flat_map(|(to, op)| op.words(to))
        .collect();
    Case::dwords(label, body, lanes, move |lane| {
        ops.map(|op| op.expected(lane))
    })
}

/// `v_pk_fmac_f16` of pairs of the lane's dwords into VGPRs 6 to 9, each
/// half the multiply-add of the sources' same halves and the
/// destination's, rounded by the host's conversion.
fn accumulated() -> Case {
    let pairs: [(u32, u32); 4] = [(0, 1), (2, 0), (1, 1), (3, 3)];
    let body = (STORED..)
        .zip(pairs)
        .map(|(to, (first, second))| vop2("v_pk_fmac_f16", to, A + first, LOADED + second))
        .collect();
    Case::dwords(
        "packed multiply-adds into the destination",
        body,
        lanes(&EDGES),
        move |lane| {
            pairs.map(|pair| {
                let [first, second] = [pair.0, pair.1].map(|at| lane[usize::try_from(at).unwrap()]);
                Want::Halves([false, true].map(|high| {
                    let [a, b, c] =
                        [first, second, lane[3]].map(|dword| widened(half_of(dword, high)));
                    rounded(Mods::NONE, &[a * b + c], false)
                }))
            })
        },
    )
}

/// Sums, differences, products, maxima, minima, medians and multiply-adds
/// of halves, short and long, with every modifier, sources from either
/// half, results to either half, accumulators from either, and float
/// inline constants as halves, the high half of one 0.
#[test]
fn float_halves() {
    check_all(&[
        narrow_case(
            "16-bit sums and products",
            [
                Narrow::short("v_add_f16"),
                Narrow::long("v_sub_f16", mods(1, 2, false, 0), 0b0001),
                Narrow::long("v_subrev_f16", mods(0, 0, false, 1), 0b1010),
                Narrow::long("v_mul_f16", Mods::CLAMP, 0b0011),
            ],
            lanes(&EDGES),
            false,
        ),
        narrow_case(
            "16-bit maxima, minima and medians",
            [
                Narrow::short("v_max_f16"),
                Narrow::long("v_min_f16", mods(0, 1, false, 0), 0b1001),
                Narrow::long("v_max3_f16", mods(4, 0, false, 0), 0b0110),
                Narrow::long("v_med3_f16", mods(0, 2, false, 3), 0),
            ],
            lanes(&EDGES),
            false,
        ),
        narrow_case(
            "16-bit multiply-adds",
            [
                Narrow::long("v_fma_f16", Mods::NONE, 0),
                Narrow::long("v_fma_f16", mods(1, 4, true, 0), 0b1111),
                Narrow::short("v_fmac_f16"),
                Narrow::long("v_fmac_f16", mods(0, 0, false, 2), 0b1000),
            ],
            lanes(&EDGES),
            false,
        ),
        narrow_case(
            "16-bit minima of three and inline halves",
            [
                Narrow::long("v_min3_f16", Mods::NONE, 0b0001),
                Narrow::short("v_add_f16").of([INLINE_HALF, B, C]),
                Narrow::long("v_mul_f16", Mods::NONE, 0b0001).of([A, INLINE_MINUS_TWO, C]),
                Narrow::long("v_fma_f16", Mods::NONE, 0b0001).of([A, INLINE_FOUR, INLINE_TURN]),
            ],
            lanes(&EDGES),
            false,
        ),
        narrow_case(
            "16-bit maxima, minima and differences of inline halves' high halves",
            [
                Narrow::long("v_max_f16", Mods::NONE, 0b0010).of([A, INLINE_FOUR, C]),
                Narrow::long("v_min_f16", Mods::NONE, 0b1011).of([A, INLINE_MINUS_TWO, C]),
                Narrow::long("v_max3_f16", Mods::NONE, 0b0100).of([A, B, INLINE_HALF]),
                Narrow::long("v_sub_f16", Mods::NONE, 0b0010).of([A, INLINE_TWO, C]),
            ],
            lanes(&EDGES),
            false,
        ),
    ]);
}

/// Reciprocals, roots, logarithms, powers, sines and cosines of halves
/// near the true ones, roundings and fractions exact, with source
/// modifiers, output modifiers on the exact ones, and either half.
#[test]
fn one_source_halves() {
    check_all(&[
        narrow_case(
            "16-bit reciprocals, roots and logarithms",
            [
                Narrow::short("v_rcp_f16"),
                Narrow::long("v_sqrt_f16", mods(1, 0, false, 0), 0b0001),
                Narrow::long("v_rsq_f16", Mods::NONE, 0b1000),
                Narrow::short("v_log_f16"),
            ],
            lanes(&EDGES),
            false,
        ),
        narrow_case(
            "16-bit powers, sines and cosines",
            [
                Narrow::short("v_exp_f16"),
                Narrow::long("v_exp_f16", mods(0, 1, false, 0), 0b1001),
                Narrow::short("v_sin_f16"),
                Narrow::long("v_cos_f16", Mods::NONE, 0b0001),
            ],
            lanes(&EDGES),
            false,
        ),
        narrow_case(
            "16-bit roundings",
            [
                Narrow::short("v_trunc_f16"),
                Narrow::long("v_floor_f16", mods(0, 1, false, 0), 0b0001),
                Narrow::long("v_ceil_f16", mods(0, 0, false, 1), 0b1000),
                Narrow::long("v_rndne_f16", Mods::CLAMP, 0b1001),
            ],
            lanes(&EDGES),
            false,
        ),
        narrow_case(
            "16-bit fractions",
            [
                Narrow::short("v_fract_f16"),
                Narrow::long("v_fract_f16", mods(0, 1, false, 0), 0b0001),
                Narrow::long("v_fract_f16", mods(1, 0, false, 1), 0b1000),
                Narrow::long("v_fract_f16", Mods::CLAMP, 0b1001),
            ],
            lanes(&EDGES),
            false,
        ),
    ]);
}

/// Halves of 16-bit integers and of floats, floats of halves, and 16-bit
/// integers of halves, plain and normalized, with the modifiers each
/// takes and either half; the normalized ones folded.
#[test]
fn conversions() {
    let integers = narrow_case(
        "16-bit integers of halves",
        [
            Narrow::short("v_cvt_u16_f16"),
            Narrow::long("v_cvt_i16_f16", mods(0, 1, false, 0), 0b1001),
            Narrow::short("v_cvt_norm_u16_f16"),
            Narrow::long("v_cvt_norm_i16_f16", mods(1, 1, false, 0), 0b0001),
        ],
        lanes(&EDGES),
        false,
    );
    check_folded(&integers, &[2, 3]);
    check_all(&[
        integers,
        narrow_case(
            "halves of 16-bit integers and floats of halves",
            [
                Narrow::short("v_cvt_f16_u16"),
                Narrow::long("v_cvt_f16_i16", mods(0, 0, true, 3), 0b1001),
                Narrow::long("v_cvt_f16_u16", mods(0, 0, false, 1), 0b0001),
                Narrow::long("v_cvt_f32_f16", mods(1, 0, false, 1), 0b1001),
            ],
            lanes(&EDGES),
            false,
        ),
        narrow_case(
            "halves of floats",
            [
                Narrow::short("v_cvt_f16_f32"),
                Narrow::long("v_cvt_f16_f32", mods(0, 1, false, 2), 0b1001),
                Narrow::long("v_cvt_f16_f32", mods(1, 0, true, 0), 0).of([B, A, C]),
                Narrow::short("v_cvt_f32_f16").of([C, A, B]),
            ],
            float_lanes(),
            false,
        ),
    ]);
}

/// The 16-bit integer operations of either half into either half, inline
/// integers as halves, folded and run.
#[test]
fn short_integers() {
    let cases = [
        narrow_case(
            "16-bit sums, differences and products",
            [
                Narrow::long("v_add_nc_u16", Mods::NONE, 0),
                Narrow::long("v_sub_nc_u16", Mods::NONE, 0b1011),
                Narrow::long("v_mul_lo_u16", Mods::NONE, 0b0010),
                Narrow::long("v_add_nc_u16", Mods::NONE, 0b1001).of([A, int(64), C]),
            ],
            lanes(&EDGES),
            false,
        ),
        narrow_case(
            "16-bit shifts",
            [
                Narrow::long("v_lshlrev_b16", Mods::NONE, 0).of([int(4), A, C]),
                Narrow::long("v_lshrrev_b16", Mods::NONE, 0b0011).of([B, A, C]),
                Narrow::long("v_ashrrev_i16", Mods::NONE, 0b1000),
                Narrow::long("v_ashrrev_i16", Mods::NONE, 0b0011).of([B, A, C]),
            ],
            lanes(&EDGES),
            false,
        ),
        narrow_case(
            "16-bit maxima and minima",
            [
                Narrow::long("v_max_u16", Mods::NONE, 0),
                Narrow::long("v_min_u16", Mods::NONE, 0b1000).of([A, MINUS_ONE, C]),
                Narrow::long("v_max_i16", Mods::NONE, 0b0001),
                Narrow::long("v_min_i16", Mods::NONE, 0b1010),
            ],
            lanes(&EDGES),
            false,
        ),
    ];
    for case in &cases {
        check_folded(case, &[0, 1, 2, 3]);
    }
    check_all(&cases);
}

/// 16-bit operations reading words by SDWA and writing either word, the
/// other kept or cleared, with SDWA's modifiers, and a float made from a
/// word.
#[test]
fn sub_dword_addressing() {
    let on = |name, destination, selections, extra| Addressed {
        name,
        destination,
        selections,
        extra,
    };
    check_all(&[
        addressed_case(
            "16-bit operations on words",
            [
                on("v_add_f16", [HIGH_WORD, PRESERVE], [HIGH_WORD, LOW_WORD], 0),
                on(
                    "v_mul_f16",
                    [LOW_WORD, PAD],
                    [DWORD, HIGH_WORD],
                    SDWA_NEGATE_FIRST,
                ),
                on(
                    "v_max_f16",
                    [HIGH_WORD, PAD],
                    [LOW_WORD, HIGH_WORD],
                    SDWA_CLAMP | SDWA_ABS_SECOND,
                ),
                on(
                    "v_cvt_f16_u16",
                    [DWORD, SEXT],
                    [HIGH_WORD, DWORD],
                    SDWA_HALVE,
                ),
            ],
        ),
        addressed_case(
            "16-bit conversions on words",
            [
                on(
                    "v_cvt_u16_f16",
                    [HIGH_WORD, PRESERVE],
                    [HIGH_WORD, DWORD],
                    SDWA_NEGATE_FIRST,
                ),
                on(
                    "v_cvt_f32_f16",
                    [DWORD, PRESERVE],
                    [HIGH_WORD, DWORD],
                    SDWA_DOUBLE,
                ),
                on(
                    "v_cvt_norm_i16_f16",
                    [LOW_WORD, PRESERVE],
                    [HIGH_WORD, DWORD],
                    0,
                ),
                on(
                    "v_sub_f16",
                    [LOW_WORD, SEXT],
                    [LOW_WORD, HIGH_WORD],
                    SDWA_DOUBLE,
                ),
            ],
        ),
    ]);
}

/// Packed float operations of halves `op_sel` and `op_sel_hi` pick, negated
/// by neg and `neg_hi`, clamped, of float inline constants as halves, and
/// the packed multiply-add into the destination.
#[test]
fn packed_floats() {
    check_all(&[
        packed_case(
            "packed float halves",
            [
                Packed::new("v_pk_add_f16", [A, B, 0], [0, 0b11, 0, 0]),
                Packed::new("v_pk_mul_f16", [A, B, 0], [0b01, 0b10, 0b01, 0b10]).clamped(),
                Packed::new("v_pk_fma_f16", [A, B, C], [0b100, 0b011, 0b100, 0b001]),
                Packed::new("v_pk_max_f16", [A, INLINE_TWO, 0], [0, 0b11, 0, 0b01]),
            ],
            lanes(&EDGES),
        ),
        packed_case(
            "packed float minima and constants",
            [
                Packed::new("v_pk_min_f16", [A, B, 0], [0b11, 0, 0b10, 0b01]),
                Packed::new("v_pk_add_f16", [INLINE_HALF, B, 0], [0, 0b11, 0, 0]).clamped(),
                Packed::new(
                    "v_pk_fma_f16",
                    [A, INLINE_FOUR, INLINE_TURN],
                    [0, 0b001, 0b110, 0b001],
                ),
                Packed::new("v_pk_mul_f16", [A, A, 0], [0b10, 0b01, 0, 0]),
            ],
            lanes(&EDGES),
        ),
        accumulated(),
    ]);
}

/// Packed 16-bit integer operations of halves `op_sel` and `op_sel_hi`
/// pick, inline integers and a float constant's bits, folded and run.
#[test]
fn packed_integers() {
    let cases = [
        packed_case(
            "packed 16-bit sums, differences and products",
            [
                Packed::new("v_pk_add_u16", [A, B, 0], [0, 0b11, 0, 0]),
                Packed::new("v_pk_sub_i16", [A, B, 0], [0b11, 0, 0, 0]),
                Packed::new("v_pk_mad_u16", [A, B, C], [0b101, 0b011, 0, 0]),
                Packed::new("v_pk_mul_lo_u16", [A, B, 0], [0b10, 0b01, 0, 0]),
            ],
            lanes(&EDGES),
        ),
        packed_case(
            "packed 16-bit shifts",
            [
                Packed::new("v_pk_lshlrev_b16", [int(3), B, 0], [0, 0b11, 0, 0]),
                Packed::new("v_pk_lshrrev_b16", [A, B, 0], [0, 0b11, 0, 0]),
                Packed::new("v_pk_ashrrev_i16", [A, B, 0], [0b01, 0b10, 0, 0]),
                Packed::new("v_pk_ashrrev_i16", [B, A, 0], [0, 0b11, 0, 0]),
            ],
            lanes(&EDGES),
        ),
        packed_case(
            "packed 16-bit maxima, minima and constants",
            [
                Packed::new("v_pk_max_i16", [A, INLINE_ONE, 0], [0, 0b11, 0, 0]),
                Packed::new("v_pk_min_u16", [A, B, 0], [0b10, 0b01, 0, 0]),
                Packed::new("v_pk_max_u16", [A, B, 0], [0, 0b11, 0, 0]),
                Packed::new("v_pk_min_i16", [A, MINUS_ONE, 0], [0b01, 0b11, 0, 0]),
            ],
            lanes(&EDGES),
        ),
        packed_case(
            "packed signed 16-bit sums and multiply-adds",
            [
                Packed::new("v_pk_add_i16", [A, B, 0], [0b01, 0b10, 0, 0]),
                Packed::new("v_pk_sub_u16", [A, B, 0], [0, 0b11, 0, 0]),
                Packed::new("v_pk_mad_i16", [A, B, C], [0b011, 0b100, 0, 0]),
                Packed::new("v_pk_mad_u16", [A, int(5), MINUS_ONE], [0, 0b111, 0, 0]),
            ],
            lanes(&EDGES),
        ),
    ];
    for case in &cases {
        check_folded(case, &[0, 1, 2, 3]);
    }
    check_all(&cases);
}

/// The inline constant 1/(2π) in packed sums with 0, as the card cases
/// give it: a float sum reads the half 0x3118 with 0 above, so `op_sel_hi`
/// makes the high result 0x3118 or 0; an integer one reads the float's
/// bits 0x3E22F983 as halves. The integer sums fold.
#[test]
fn packed_inverse_turns() {
    let ops = [
        Packed::new("v_pk_add_f16", [INLINE_TURN, int(0), 0], [0, 0, 0, 0]),
        Packed::new("v_pk_add_f16", [INLINE_TURN, int(0), 0], [0, 0b11, 0, 0]),
        Packed::new("v_pk_add_u16", [INLINE_TURN, int(0), 0], [0, 0b11, 0, 0]),
        Packed::new("v_pk_add_u16", [INLINE_TURN, int(0), 0], [0, 0, 0, 0]),
    ];
    let body = (STORED..)
        .zip(ops)
        .flat_map(|(to, op)| op.words(to))
        .collect();
    let case = Case::dwords("packed 1/(2π)", body, lanes(&EDGES), |_| {
        [0x3118_3118, 0x0000_3118, 0x3E22_F983, 0xF983_F983].map(Want::Bits)
    });
    check_folded(&case, &[2, 3]);
    check_all(&[case]);
}

/// An output modifier scales a sum, difference or product of halves before
/// clamp takes it into [0, 1]: 1.5 and 1.5 summed and halved clamp to 1.0,
/// -0.5 and -0.5 to 0; in lanes of every pair of halves about the clamp's
/// ends, low and high.
#[test]
fn scaled_before_clamped() {
    let pool = [
        0x3E00, 0xB800, 0x3C00, 0x3800, 0x3A00, 0xBC00, 0x4000, 0x3400,
    ];
    let mut lanes = Vec::new();
    for (index, &first) in pool.iter().enumerate() {
        for (other, &second) in pool.iter().enumerate() {
            let third = pool[(index + 3 * other + 1) % pool.len()];
            let fourth = pool[(5 * index + other + 2) % pool.len()];
            lanes.push([first | (third << 16), second | (fourth << 16), 0, 0]);
        }
    }
    check_all(&[narrow_case(
        "scaled before clamped",
        [
            Narrow::long("v_add_f16", mods(0, 0, true, 3), 0),
            Narrow::long("v_sub_f16", mods(0, 0, true, 1), 0),
            Narrow::long("v_mul_f16", mods(0, 0, true, 2), 0b0011),
            Narrow::long("v_add_f16", mods(0, 3, true, 3), 0b1000),
        ],
        lanes,
        false,
    )]);
}

/// Mixed multiply-adds of floats and halves, picked, with absolute values,
/// negations and clamp, of inline constants as floats and as halves, into
/// a float or either half.
#[test]
fn mixed_multiply_adds() {
    check_all(&[
        packed_case(
            "mixed multiply-adds",
            [
                Packed::new("v_fma_mix_f32", [A, B, C], [0, 0, 0, 0]),
                Packed::new("v_fma_mix_f32", [A, B, C], [0b010, 0b011, 0b100, 0b001]).clamped(),
                Packed::new("v_fma_mixlo_f16", [A, B, C], [0b100, 0b111, 0b001, 0]),
                Packed::new("v_fma_mixhi_f16", [A, B, C], [0, 0b101, 0, 0b010]).clamped(),
            ],
            float_lanes(),
        ),
        packed_case(
            "mixed multiply-adds of constants",
            [
                Packed::new("v_fma_mix_f32", [A, INLINE_HALF, C], [0, 0b010, 0, 0]),
                Packed::new("v_fma_mix_f32", [A, INLINE_HALF, C], [0, 0, 0, 0]),
                Packed::new(
                    "v_fma_mixlo_f16",
                    [INLINE_TURN, B, INLINE_FOUR],
                    [0b010, 0b111, 0, 0],
                ),
                Packed::new(
                    "v_fma_mixhi_f16",
                    [A, B, INLINE_MINUS_TWO],
                    [0, 0b011, 0b100, 0],
                ),
            ],
            float_lanes(),
        ),
    ]);
}

/// Two halves packed from either half, a float constant as a half and its
/// high half 0, with absolute values and negations on their bits, folded
/// and run.
#[test]
fn packing() {
    let case = narrow_case(
        "halves packed",
        [
            Narrow::long("v_pack_b32_f16", Mods::NONE, 0),
            Narrow::long("v_pack_b32_f16", mods(1, 2, false, 0), 0b0011),
            Narrow::long("v_pack_b32_f16", mods(0, 2, false, 0), 0b0010).of([
                INLINE_HALF,
                INLINE_MINUS_FOUR,
                C,
            ]),
            Narrow::long("v_pack_b32_f16", mods(2, 3, false, 0), 0b0001),
        ],
        lanes(&EDGES),
        false,
    );
    check_folded(&case, &[0, 1, 2, 3]);
    check_all(&[case]);
}

/// With the switch, 16-bit float results round to nearest even, as the
/// console's do, whatever the host's conversion does: a sum at a tie,
/// products, multiply-adds and halves of integers and of floats.
#[test]
fn halves_to_nearest_even() {
    let edges = [
        [0x0000_3C03, 0x0000_4000, 0x3C00_3C00, 0x1234_5678],
        [0x3C01_3C03, 0xC000_4000, 0x3C03_0001, 0x0000_FFFF],
    ];
    check_all(&[
        narrow_case(
            "16-bit results to nearest even",
            [
                Narrow::short("v_add_f16"),
                Narrow::long("v_mul_f16", mods(0, 0, false, 3), 0b1011),
                Narrow::long("v_fma_f16", Mods::NONE, 0b0111),
                Narrow::long("v_cvt_f16_u16", Mods::NONE, 0b1001),
            ],
            lanes(&edges),
            true,
        ),
        narrow_case(
            "floats to nearest even halves",
            [
                Narrow::short("v_cvt_f16_f32"),
                Narrow::long("v_cvt_f16_f32", mods(0, 1, false, 0), 0b1000),
                Narrow::long("v_cvt_f16_f32", mods(1, 0, true, 0), 0).of([B, A, C]),
                Narrow::long("v_cvt_f16_f32", mods(0, 0, false, 1), 0b1000).of([C, A, B]),
            ],
            float_lanes(),
            true,
        ),
    ]);
}

/// Instructions the 16-bit and packed table refuses, and why.
fn refusals() -> Vec<(Vec<u32>, &'static str)> {
    let on = |name: &str, destination: [u32; 2], selections: [u32; 2]| {
        vec![
            vop2(name, STORED, SDWA, LOADED + 1),
            sdwa(LOADED, destination, selections, 0),
        ]
    };
    let two = |name: &str, mods: Mods| mods.on(vop3(name, STORED, A, B));
    let one = |name: &str, mods: Mods| mods.on(vop3(name, STORED, A, 0));
    vec![
        (
            on("v_add_f16", [LOW_WORD, PRESERVE], [SECOND_BYTE, LOW_WORD]),
            BYTE_OPERAND,
        ),
        (
            on("v_mul_f16", [LOW_WORD, PRESERVE], [LOW_WORD, FIRST_BYTE]),
            BYTE_OPERAND,
        ),
        (
            on("v_max_f16", [SECOND_BYTE, PRESERVE], [LOW_WORD, LOW_WORD]),
            BYTE_RESULT,
        ),
        (two("v_add_nc_u16", Mods::CLAMP), INTEGER_RESULT),
        (one("v_cvt_u16_f16", mods(0, 0, false, 1)), INTEGER_RESULT),
        (one("v_cvt_norm_i16_f16", Mods::CLAMP), INTEGER_RESULT),
        (two("v_pack_b32_f16", Mods::CLAMP), INTEGER_RESULT),
        (two("v_pack_b32_f16", mods(0, 0, false, 1)), INTEGER_RESULT),
        (two("v_max_i16", mods(0, 1, false, 0)), INTEGER_MODIFIERS),
        (
            two("v_lshlrev_b16", mods(2, 0, false, 0)),
            INTEGER_MODIFIERS,
        ),
        (
            one("v_cvt_f16_i16", mods(0, 1, false, 0)),
            INTEGER_MODIFIERS,
        ),
        (
            Packed::new("v_pk_add_u16", [A, B, 0], [0, 0b11, 0, 0])
                .clamped()
                .words(STORED),
            INTEGER_RESULT,
        ),
        (
            Packed::new("v_pk_max_i16", [A, B, 0], [0, 0b11, 0, 0b01]).words(STORED),
            INTEGER_MODIFIERS,
        ),
        (
            Packed::new("v_pk_mad_u16", [A, B, C], [0, 0b111, 0b100, 0]).words(STORED),
            INTEGER_MODIFIERS,
        ),
        (
            vec![vop2("v_pk_fmac_f16", STORED, INLINE_HALF, LOADED + 1)],
            "v_pk_fmac_f16",
        ),
        (
            vec![vop2("v_ldexp_f16", STORED, A, LOADED + 1)],
            "v_ldexp_f16",
        ),
        (
            vec![vop1("v_frexp_mant_f16", STORED, A)],
            "v_frexp_mant_f16",
        ),
        (two("v_add_nc_i16", Mods::NONE), "v_add_nc_i16"),
        (
            vop3_three("v_mad_u16", STORED, A, B, C).to_vec(),
            "v_mad_u16",
        ),
        (
            vop3_three("v_max3_i16", STORED, A, B, C).to_vec(),
            "v_max3_i16",
        ),
        (
            vop3p("v_dot2_f32_f16", STORED, [A, B, C], [0, 0b111, 0]).to_vec(),
            "v_dot2_f32_f16",
        ),
    ]
}

/// What the table refuses, by reason: a byte of a 16-bit operand or
/// result, integer modifiers, a constant accumulated into, and the
/// operations it does not take, by name.
#[test]
fn refuses_what_it_does_not_take() {
    for (body, reason) in refusals() {
        let refusal = lowered(&program(&body), false).unwrap_err();
        assert_eq!(refusal.reason, reason, "{body:x?}");
    }
}
