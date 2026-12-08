//! What the vector ALU's lane tests share: what a lane must store, in a
//! dword or in each half of one; the modifiers of the long encoding and
//! what they make of a float result; halves widened and rounded both ways;
//! and cases of instructions run in lanes, checked on WARP and the card
//! lowered for hosts with and without the float forms, and folded on
//! constants.

use std::f64::consts::TAU;

use ravana_d3d::Gpu;
use ravana_d3d::probe::Vendor;

use super::LowerOutput;
use super::card::{
    LANES, LOADED, STORED, UAV_VIEW, gpus, lane_program, lanes_ran, validated_with, viewing,
};
use super::options::float_forms::{FRACT, LEGACY, MAX_MIN, MED3, ZERO_SIGN};
use super::options::{HostFacts, LowerSwitches};
use super::tests::{constant_in, walked_on};
use crate::encode::{find, vgpr};
use crate::isa::effects::Register;
use crate::native;

/// The float forms an NVIDIA host's operations stand for.
pub(super) const NVIDIA: u32 = MAX_MIN | LEGACY | MED3 | ZERO_SIGN;

/// The float forms an RDNA host's operations stand for.
pub(super) const RDNA: u32 = MAX_MIN | LEGACY | MED3 | FRACT;

/// The lanes of one group.
pub(super) const GROUP: usize = LANES as usize;

/// The lanes of a case whose stores are folded.
const FOLDED: usize = 20;

/// The source field of a lane's first dword.
pub(super) const A: u32 = vgpr(LOADED);

/// The source field of a lane's second dword.
pub(super) const B: u32 = vgpr(LOADED + 1);

/// The source field of a lane's third dword.
pub(super) const C: u32 = vgpr(LOADED + 2);

/// The source field of a lane's fourth dword.
pub(super) const D: u32 = vgpr(LOADED + 3);

/// The bits of -0.0.
pub(super) const NEGATIVE_ZERO: u32 = 0x8000_0000;

/// The bit of a half's sign.
pub(super) const HALF_SIGN: u32 = 0x8000;

/// The bits of the largest half.
pub(super) const LARGEST_HALF: u32 = 0x7BFF;

/// The bits of a half's infinity.
pub(super) const HALF_INFINITY: u32 = 0x7C00;

/// The bits of a quiet half NaN.
const HALF_NAN: u32 = 0x7E00;

/// The bits of 2^-24, the least half.
const LEAST_HALF: u32 = 0x3380_0000;

/// Why an integer source with modifiers is refused.
pub(super) const INTEGER_MODIFIERS: &str = "integer operand modifiers";

/// Why an integer result with modifiers is refused.
pub(super) const INTEGER_RESULT: &str = "integer result modifiers";

/// How far the host's sine or cosine may be from the true one.
const TURN_ERROR: f32 = 3.8e-6;

/// What a lane must store in a dword.
#[derive(Debug, Clone, Copy)]
pub(super) enum Want {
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
    /// The low half, then the high half, each as wanted.
    Halves([HalfWant; 2]),
    /// These bits, or the second where the host flushes subnormal floats
    /// to zero; folded, the first.
    Flushed(u32, u32),
}

impl Want {
    /// The float `x`, any NaN for a NaN.
    pub(super) fn of(x: f32) -> Self {
        Self::Bits(x.to_bits())
    }

    /// The halves of `dword`, each these bits or any NaN for a NaN.
    pub(super) fn halves(dword: u32) -> Self {
        Self::Halves([dword & 0xFFFF, dword >> 16].map(HalfWant::is))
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
            Self::Halves([low, high]) => low.takes(got & 0xFFFF) && high.takes(got >> 16),
            Self::Flushed(exact, flushed) => {
                Self::Bits(exact).takes(got) || Self::Bits(flushed).takes(got)
            }
        }
    }

    /// The one dword taken, where one alone is or one is folded: bits, or
    /// halves each one half.
    fn exact(self) -> Option<u32> {
        match self {
            Self::Bits(bits) | Self::Flushed(bits, _) => Some(bits),
            Self::Halves([low, high]) => Some(low.exact()? | (high.exact()? << 16)),
            Self::Among(_) | Self::Near(..) | Self::Within(..) => None,
        }
    }
}

/// What a lane must store in a half.
#[derive(Debug, Clone, Copy)]
pub(super) enum HalfWant {
    /// Exactly these bits.
    Exact(u32),
    /// Any of these, any NaN for a NaN.
    Among([u32; 4]),
    /// A half at most this far from this float and a step of the halves
    /// there: a NaN for a NaN and an infinity for itself; past the largest
    /// half, the largest half or an infinity, of its sign.
    Within(f32, f32),
}

impl HalfWant {
    /// These bits, any NaN for a NaN.
    pub(super) const fn is(bits: u32) -> Self {
        Self::Among([bits; 4])
    }

    /// Any of `values`, one to four of them, any NaN for a NaN.
    pub(super) fn among(values: &[u32]) -> Self {
        assert!(values.len() <= 4, "{values:x?}");
        let mut four = [values[0]; 4];
        for (place, &value) in four.iter_mut().zip(values) {
            *place = value;
        }
        Self::Among(four)
    }

    /// Whether the half `got` is as wanted.
    fn takes(self, got: u32) -> bool {
        match self {
            Self::Exact(bits) => got == bits,
            Self::Among(values) => values
                .into_iter()
                .any(|bits| got == bits || is_half_nan(bits) && is_half_nan(got)),
            Self::Within(want, by) => {
                let made = widened(got);
                if want.is_nan() || made.is_nan() {
                    return want.is_nan() && made.is_nan();
                }
                let sign = if want.is_sign_negative() {
                    HALF_SIGN
                } else {
                    0
                };
                if want.is_infinite() {
                    return got == sign | HALF_INFINITY;
                }
                if want.abs() > widened(LARGEST_HALF) {
                    return got == sign | LARGEST_HALF || got == sign | HALF_INFINITY;
                }
                made.is_finite() && (made - want).abs() <= by + half_step(want)
            }
        }
    }

    /// The one half taken, where one alone is.
    fn exact(self) -> Option<u32> {
        match self {
            Self::Exact(bits) => Some(bits),
            Self::Among(values) => values
                .iter()
                .all(|&bits| bits == values[0])
                .then_some(values[0]),
            Self::Within(..) => None,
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
pub(super) fn is_nan(bits: u32) -> bool {
    bits & 0x7FFF_FFFF > 0x7F80_0000
}

/// Whether the half bits `bits` are a NaN.
pub(super) fn is_half_nan(bits: u32) -> bool {
    bits & 0x7FFF > HALF_INFINITY
}

/// Any of `values`, one to four of them.
pub(super) fn among(values: &[u32]) -> Want {
    if let [one] = *values {
        return Want::Bits(one);
    }
    let mut four = [values[0]; 4];
    for (place, &value) in four.iter_mut().zip(values) {
        *place = value;
    }
    Want::Among(four)
}

/// The console's maximum, or minimum, of `x` and `y`: a NaN loses to a
/// number, and -0 orders below +0.
pub(super) fn extreme(max: bool, x: f32, y: f32) -> f32 {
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

/// The console's median of `three`, as the floats it may be: with NaNs
/// among them the least of the others, a NaN when all are; else the
/// middle one; a zero of either sign where zeros of both signs meet.
pub(super) fn medians(three: [f32; 3]) -> Vec<f32> {
    let mut numbers: Vec<f32> = three.into_iter().filter(|value| !value.is_nan()).collect();
    numbers.sort_by(f32::total_cmp);
    let made = match numbers.len() {
        0 => f32::NAN,
        3 => numbers[1],
        _ => numbers[0],
    };
    let signs = [0, NEGATIVE_ZERO].map(|zero| three.iter().any(|value| value.to_bits() == zero));
    if made == 0.0 && signs == [true, true] {
        vec![0.0, -0.0]
    } else {
        vec![made]
    }
}

/// The console's sine, or cosine, of `x` turns, and how far the host's
/// may be from it: whole turns taken off exactly, a zero kept; exactly +0
/// at half a turn for the sine or a quarter for the cosine, the sine of a
/// zero that zero and a NaN for an infinity or a NaN, each exact.
pub(super) fn turned(x: f32, cosine: bool) -> (f32, f32) {
    if !x.is_finite() {
        return (f32::NAN, 0.0);
    }
    let part = if x == 0.0 { x } else { x - x.round_ties_even() };
    let exact: f32 = if cosine { 0.25 } else { 0.5 };
    if part.abs().to_bits() == exact.to_bits() {
        return (0.0, 0.0);
    }
    if x == 0.0 && !cosine {
        return (x, 0.0);
    }
    let angle = f64::from(part) * TAU;
    let made = if cosine { angle.cos() } else { angle.sin() };
    (narrow(made), TURN_ERROR)
}

/// The double `x` rounded to a float.
#[expect(clippy::cast_possible_truncation, reason = "a double to a float")]
pub(super) fn narrow(x: f64) -> f32 {
    x as f32
}

/// The half `bits` widened to a float, exactly.
pub(super) fn widened(bits: u32) -> f32 {
    let sign = (bits & HALF_SIGN) << 16;
    let exponent = (bits >> 10) & 0x1F;
    let mantissa = bits & 0x3FF;
    let magnitude = match exponent {
        0 => (f32::from(u16::try_from(mantissa).unwrap()) * f32::from_bits(LEAST_HALF)).to_bits(),
        0x1F => 0x7F80_0000 | (mantissa << 13),
        _ => ((exponent + 112) << 23) | (mantissa << 13),
    };
    f32::from_bits(sign | magnitude)
}

/// The step between the halves around `x`: 2^-24 below the least normal
/// half, else a unit in the last place of a half as large as `x`.
pub(super) fn half_step(x: f32) -> f32 {
    let exponent = ((x.to_bits() >> 23) & 0xFF).cast_signed() - 127;
    f32::from_bits((exponent.clamp(-14, 15) + 117).cast_unsigned() << 23)
}

/// The half nearest `x`, ties to even, as bits: from halfway past the
/// largest half an infinity, a NaN one.
pub(super) fn half_nearest(x: f32) -> u32 {
    let bits = x.to_bits();
    let sign = (bits >> 16) & HALF_SIGN;
    let magnitude = bits & 0x7FFF_FFFF;
    if magnitude > 0x7F80_0000 {
        return sign | HALF_NAN;
    }
    let exponent = (magnitude >> 23).cast_signed() - 127;
    let significand = if magnitude >> 23 == 0 {
        magnitude
    } else {
        (magnitude & 0x7F_FFFF) | 0x80_0000
    };
    let unit = exponent.max(-14) - 10;
    let shift = (unit - exponent + 23).cast_unsigned();
    if shift > 24 {
        return sign;
    }
    let units = significand >> shift;
    let rest = significand & ((1 << shift) - 1);
    let midway = 1 << (shift - 1);
    let rounded = if rest > midway || rest == midway && units & 1 == 1 {
        units + 1
    } else {
        units
    };
    sign | (((unit + 24).cast_unsigned() << 10) + rounded).min(HALF_INFINITY)
}

/// The half nearest `x` toward zero, as bits: an overflow the largest
/// half, an infinity one and a NaN one.
pub(super) fn half_toward_zero(x: f32) -> u32 {
    let bits = x.to_bits();
    let sign = (bits >> 16) & HALF_SIGN;
    let magnitude = bits & 0x7FFF_FFFF;
    if magnitude > 0x7F80_0000 {
        return sign | HALF_NAN;
    }
    if magnitude == 0x7F80_0000 {
        return sign | HALF_INFINITY;
    }
    let exponent = (magnitude >> 23).cast_signed() - 127;
    let mantissa = (magnitude & 0x7F_FFFF) | 0x80_0000;
    let half = if exponent > 15 {
        LARGEST_HALF
    } else if exponent >= -14 {
        ((exponent + 15).cast_unsigned() << 10) | ((magnitude >> 13) & 0x3FF)
    } else if exponent >= -24 {
        mantissa >> (-exponent - 1).cast_unsigned()
    } else {
        0
    };
    sign | half
}

/// The modifiers of a long encoding.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Mods {
    /// The sources whose absolute value is taken, one bit each.
    pub(super) abs: u32,
    /// The sources negated after that, one bit each.
    pub(super) neg: u32,
    /// Whether the result is clamped to [0, 1].
    pub(super) clamp: bool,
    /// The output modifier: ×2, ×4 or ×0.5 for 1, 2 or 3.
    pub(super) omod: u32,
}

impl Mods {
    /// No modifiers.
    pub(super) const NONE: Self = Self {
        abs: 0,
        neg: 0,
        clamp: false,
        omod: 0,
    };

    /// Clamp alone.
    pub(super) const CLAMP: Self = Self {
        clamp: true,
        ..Self::NONE
    };

    /// The words of a long encoding with these modifiers set: abs from bit
    /// 8 and clamp at bit 15 of the first; the output modifier from bit 27
    /// and neg from bit 29 of the second.
    pub(super) fn on(self, [head, tail]: [u32; 2]) -> Vec<u32> {
        vec![
            head | (self.abs << 8) | (u32::from(self.clamp) << 15),
            tail | (self.omod << 27) | (self.neg << 29),
        ]
    }

    /// The float `x` as source `index` reads it: its absolute value, then
    /// negated.
    pub(super) fn source(self, x: f32, index: u32) -> f32 {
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
    pub(super) fn finished(self, x: f32) -> Vec<u32> {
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
    pub(super) fn plain(self, x: f32) -> Want {
        among(&self.finished(x))
    }

    /// What the host's multiply-add of `a`, `b` and `c` may give, rounded
    /// once or twice, then finished.
    pub(super) fn fused(self, a: f32, b: f32, c: f32) -> Want {
        self.either(a.mul_add(b, c), a * b + c)
    }

    /// What the result `x` or `y` may become, each finished.
    pub(super) fn either(self, x: f32, y: f32) -> Want {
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
/// VGPRs 6 to 9 hold the fourth, the lanes they run in, what each must
/// then store from VGPRs 6 to 9, and the switches they are lowered with.
pub(super) struct Case {
    /// What it checks.
    pub(super) label: &'static str,
    /// Its instructions.
    pub(super) body: Vec<u32>,
    /// Each lane's dwords.
    pub(super) lanes: Vec<[u32; 4]>,
    /// What a lane stores.
    expect: Expect,
    /// The switches it is lowered with.
    switches: LowerSwitches,
}

impl Case {
    /// The case `label` running `body` in `lanes`, each storing what
    /// `expect` says of its dwords.
    pub(super) fn dwords(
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
            switches: LowerSwitches::default(),
        }
    }

    /// The case `label` running `body` in `lanes`, each storing what
    /// `expect` says of its dwords taken as floats.
    pub(super) fn new(
        label: &'static str,
        body: Vec<u32>,
        lanes: Vec<[u32; 4]>,
        expect: impl Fn([f32; 4]) -> [Want; 4] + 'static,
    ) -> Self {
        Self::dwords(label, body, lanes, move |lane| {
            expect(lane.map(f32::from_bits))
        })
    }

    /// The case lowered with `switches`.
    pub(super) fn with(self, switches: LowerSwitches) -> Self {
        Self { switches, ..self }
    }
}

/// The dwords of four floats.
pub(super) fn floats(lane: [f32; 4]) -> [u32; 4] {
    lane.map(f32::to_bits)
}

/// The facts of a host whose operations stand for the float forms
/// `forms`.
pub(super) fn host(forms: u32) -> HostFacts {
    HostFacts {
        float_forms: forms,
        ..HostFacts::default()
    }
}

/// The lane program running `body` and storing VGPRs 6 to 9.
pub(super) fn program(body: &[u32]) -> native::Program {
    viewing(&lane_program(body, &[STORED], None), UAV_VIEW, LANES)
}

/// Checks each case: lowered for a host without float forms, every lane
/// stores what it must on WARP and the card; lowered for an NVIDIA host,
/// the same on an NVIDIA card; lowered for an RDNA host, the validator
/// takes it.
pub(super) fn check_all(cases: &[Case]) {
    let mut gpus = gpus();
    let vendors: Vec<Option<Vendor>> = gpus.iter().map(|gpu| gpu.vendor().ok()).collect();
    for case in cases {
        let native = program(&case.body);
        let plain = validated_with(&native, host(0), case.switches);
        let forms = validated_with(&native, host(NVIDIA), case.switches);
        validated_with(&native, host(RDNA), case.switches);
        for (gpu, &vendor) in gpus.iter_mut().zip(&vendors) {
            check_ran(case, gpu, &plain, (vendor, ""));
            let nvidia = vendor == Some(Vendor::Nvidia);
            if nvidia && forms.finished.container != plain.finished.container {
                check_ran(case, gpu, &forms, (vendor, ", NVIDIA forms"));
            }
        }
    }
}

/// Checks each case on the NVIDIA cards alone, whose multiply-add rounds
/// once: lowered for a host without float forms and for an NVIDIA host,
/// every lane stores what it must; nothing without such a card.
pub(super) fn check_nvidia(cases: &[Case]) {
    let nvidia = Some(Vendor::Nvidia);
    let mut cards: Vec<Gpu> = gpus()
        .into_iter()
        .filter(|gpu| gpu.vendor().ok() == nvidia)
        .collect();
    for case in cases {
        let native = program(&case.body);
        let plain = validated_with(&native, host(0), case.switches);
        let forms = validated_with(&native, host(NVIDIA), case.switches);
        for card in &mut cards {
            check_ran(case, card, &plain, (nvidia, ""));
            check_ran(case, card, &forms, (nvidia, ", NVIDIA forms"));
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
pub(super) fn check_folded(case: &Case, folding: &[usize]) {
    folded(case, folding, false);
}

/// As [`check_folded`], in a wave of 64 lanes.
pub(super) fn check_folded_wide(case: &Case, folding: &[usize]) {
    folded(case, folding, true);
}

/// Checks that each of the first lanes of `case`, its dwords constants,
/// stores at each index of `folding` the constant it must, in a wave of
/// 64 lanes when `wave64`.
fn folded(case: &Case, folding: &[usize], wave64: bool) {
    let threads = if wave64 { 2 * LANES } else { LANES };
    for &lane in &case.lanes[..FOLDED] {
        let words = lane_program(&case.body, &[STORED], Some((lane, [0; 4])));
        let mut native = viewing(&words, UAV_VIEW, threads);
        native.wave64 = wave64;
        let stored = walked_on(&native, |prepared, attempt| {
            let program = &prepared.program;
            let op = program.op(find(program, "buffer_store_dwordx4", 0));
            (STORED..STORED + 4)
                .map(|register| {
                    let register = Register::vector(u16::try_from(register).unwrap());
                    let value = op.read(register).unwrap();
                    constant_in(attempt, attempt.values[value.0 as usize])
                })
                .collect::<Vec<_>>()
        });
        let expected = (case.expect)(lane);
        for &index in folding {
            let Some(bits) = expected[index].exact() else {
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
