//! The inverse transform of a subframe, the middle half of an inverse MDCT,
//! worked out as a DCT-IV through a complex FFT of a quarter of the
//! window's length in doubles; and the sine windows that overlap each
//! block with the one before. The order of every float operation is fixed,
//! so a stream always decodes to the same samples.

use std::f64::consts::PI;
use std::sync::OnceLock;

/// The shortest transform, in coefficients.
const SHORTEST: usize = 128;

/// Points of the longest FFT: half the longest transform.
const MOST_POINTS: usize = 256;

/// What the transform of one length needs, worked out once.
#[derive(Debug)]
struct Plan {
    /// The rotation of each point before the FFT, `exp(-iπk/n)`.
    before: Vec<(f64, f64)>,
    /// The rotation of each point after it, `exp(-iπ(4k+1)/4n)`.
    after: Vec<(f64, f64)>,
    /// Where the FFT's bit-reversed order puts each point.
    order: Vec<usize>,
    /// The rotations of the butterflies, stage by stage: the stage with
    /// `half` butterflies to a block starts at `half - 1`, each the running
    /// product of the stage's step.
    turns: Vec<(f64, f64)>,
}

impl Plan {
    /// The plan of the transform of `length` coefficients.
    fn new(length: u32) -> Self {
        let points = length / 2;
        let extent = f64::from(length);
        let before = (0..points)
            .map(|k| {
                let (sine, cosine) = (-PI * f64::from(k) / extent).sin_cos();
                (cosine, sine)
            })
            .collect();
        let after = (0..points)
            .map(|k| {
                let (sine, cosine) = (-PI * f64::from(4 * k + 1) / (4.0 * extent)).sin_cos();
                (cosine, sine)
            })
            .collect();
        let width = points.trailing_zeros();
        let order = (0..points)
            .map(|k| (k.reverse_bits() >> (u32::BITS - width)) as usize)
            .collect();
        let mut turns = Vec::new();
        let mut span = 2;
        while span <= points {
            let (step_sine, step_cosine) = (-2.0 * PI / f64::from(span)).sin_cos();
            let (mut real, mut imaginary) = (1.0, 0.0);
            for _ in 0..span / 2 {
                turns.push((real, imaginary));
                (real, imaginary) = (
                    real * step_cosine - imaginary * step_sine,
                    real * step_sine + imaginary * step_cosine,
                );
            }
            span *= 2;
        }
        Self {
            before,
            after,
            order,
            turns,
        }
    }
}

/// The plans of the transforms of 128, 256 and 512 coefficients.
fn plans() -> &'static [Plan; 3] {
    static PLANS: OnceLock<[Plan; 3]> = OnceLock::new();
    PLANS.get_or_init(|| [Plan::new(128), Plan::new(256), Plan::new(512)])
}

/// The inverse transform of the `n` coefficients of `input`, 128, 256 or
/// 512 of them, into the `n` samples of `output`, scaled by `scale`.
#[expect(
    clippy::cast_possible_truncation,
    reason = "the transform's doubles come back as the floats of the samples"
)]
pub(super) fn inverse(input: &[f32], output: &mut [f32], scale: f32) {
    let n = input.len();
    let Some(plan) = plans().get((n / SHORTEST).trailing_zeros() as usize) else {
        return;
    };
    let points = n / 2;
    let (mut real, mut imaginary) = ([0_f64; MOST_POINTS], [0_f64; MOST_POINTS]);
    for (k, (&(cosine, sine), &to)) in plan.before.iter().zip(&plan.order).enumerate() {
        let (even, odd) = (f64::from(input[2 * k]), f64::from(input[n - 1 - 2 * k]));
        real[to] = even * cosine - odd * sine;
        imaginary[to] = even * sine + odd * cosine;
    }
    butterflies(plan, &mut real[..points], &mut imaginary[..points]);
    for (k, &(cosine, sine)) in plan.after.iter().enumerate() {
        let (point_real, point_imaginary) = (real[k], imaginary[k]);
        let turned_real = point_real * cosine - point_imaginary * sine;
        let turned_imaginary = point_real * sine + point_imaginary * cosine;
        output[n - 1 - 2 * k] = (turned_real as f32) * scale;
        output[2 * k] = -(turned_imaginary as f32) * scale;
    }
}

/// The butterfly stages of a radix-2 DFT, `exp(-2πi·jk/N)`, done in place
/// on points already in bit-reversed order.
fn butterflies(plan: &Plan, real: &mut [f64], imaginary: &mut [f64]) {
    let points = real.len();
    let mut half = 1;
    while half < points {
        let turns = &plan.turns[half - 1..2 * half - 1];
        let blocks = real
            .chunks_exact_mut(2 * half)
            .zip(imaginary.chunks_exact_mut(2 * half));
        for (real, imaginary) in blocks {
            let (real_a, real_b) = real.split_at_mut(half);
            let (imaginary_a, imaginary_b) = imaginary.split_at_mut(half);
            let lanes = real_a
                .iter_mut()
                .zip(imaginary_a)
                .zip(real_b.iter_mut().zip(imaginary_b))
                .zip(turns);
            for (((a_real, a_imaginary), (b_real, b_imaginary)), &(turn_real, turn_imaginary)) in
                lanes
            {
                let product_real = *b_real * turn_real - *b_imaginary * turn_imaginary;
                let product_imaginary = *b_real * turn_imaginary + *b_imaginary * turn_real;
                *b_real = *a_real - product_real;
                *b_imaginary = *a_imaginary - product_imaginary;
                *a_real += product_real;
                *a_imaginary += product_imaginary;
            }
        }
        half *= 2;
    }
}

/// The rising half of a sine window of `length` samples, worked out in
/// doubles.
#[expect(
    clippy::cast_possible_truncation,
    reason = "the window is worked out in doubles and kept as floats"
)]
fn rising(length: u32) -> Vec<f32> {
    let size = f64::from(length);
    (0..length)
        .map(|i| ((f64::from(i) + 0.5) * PI / (2.0 * size)).sin() as f32)
        .collect()
}

/// The sine windows of 128, 256 and 512 samples.
fn windows() -> &'static [Vec<f32>; 3] {
    static WINDOWS: OnceLock<[Vec<f32>; 3]> = OnceLock::new();
    WINDOWS.get_or_init(|| [rising(128), rising(256), rising(512)])
}

/// Overlaps `block`'s first half, the tail of the block before, with its
/// second half, the head of the new block, through the sine window as long
/// as `block`: 128, 256 or 512 samples.
pub(super) fn overlap(block: &mut [f32]) {
    let length = block.len();
    let Some(window) = windows().get((length / SHORTEST).trailing_zeros() as usize) else {
        return;
    };
    for i in 0..length / 2 {
        let j = length - 1 - i;
        let (tail, head) = (block[i], block[j]);
        let (rising, falling) = (window[i], window[j]);
        block[i] = tail * falling - head * rising;
        block[j] = tail * rising + head * falling;
    }
}
