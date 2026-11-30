//! The DSP's convolution, worked out on the CPU. The game hands each
//! impulse response over already laid out for the hardware: blocks of 2048
//! floats, each the 2048-point transform of a 2048-sample window of the
//! response that starts one block (1024 samples) before the block's own
//! samples, its bins 0 to 1023 as interleaved real and imaginary parts (no
//! Nyquist bin), and maybe a last block, starting with the word
//! `0xFFFF_ACE1`, that is the hardware's schedule. With windows like that,
//! each output block is the second half of the inverse transform of the sum
//! of every window times the transform of the input block that many blocks
//! back. The transforms are of real signals, so each runs as a 1024-point
//! complex one.

use std::f64::consts::PI;
use std::sync::OnceLock;

/// Points of the hardware's transform.
const POINTS: usize = 2048;

/// Samples of a block, and bins of a window.
pub(super) const BLOCK: usize = POINTS / 2;

/// Points of the complex transform the real ones run on.
const HALF: usize = POINTS / 2;

/// The word that starts the hardware's schedule after the windows.
const SCHEDULE: u32 = 0xFFFF_ACE1;

/// The complex transform of [`HALF`] points and the rotations that turn it
/// into real ones.
#[derive(Debug)]
struct Fft {
    /// Where each point goes in bit-reversed order.
    reversed: Vec<u16>,
    /// `exp(-2πik/HALF)`, cosine and sine, for the butterflies.
    twiddles: Vec<(f32, f32)>,
    /// `exp(-2πik/POINTS)`, cosine and sine, for splitting real transforms.
    splits: Vec<(f32, f32)>,
}

/// The rotation `exp(-2πi k/n)`, cosine and sine.
#[expect(
    clippy::cast_precision_loss,
    reason = "indices and sizes are far below 2^52"
)]
#[expect(
    clippy::cast_possible_truncation,
    reason = "a unit rotation's parts fit an f32"
)]
fn rotation(k: usize, n: usize) -> (f32, f32) {
    let (sine, cosine) = (-2.0 * PI * k as f64 / n as f64).sin_cos();
    (cosine as f32, sine as f32)
}

/// The one transform.
fn fft() -> &'static Fft {
    static FFT: OnceLock<Fft> = OnceLock::new();
    FFT.get_or_init(|| {
        let bits = HALF.trailing_zeros();
        Fft {
            reversed: (0..HALF)
                .map(|index| {
                    u16::try_from(index.reverse_bits() >> (usize::BITS - bits)).unwrap_or(0)
                })
                .collect(),
            twiddles: (0..HALF / 2).map(|k| rotation(k, HALF)).collect(),
            splits: (0..HALF).map(|k| rotation(k, POINTS)).collect(),
        }
    })
}

impl Fft {
    /// The complex transform of `re` and `im` in place, unscaled; `inverse`
    /// turns the rotations the other way.
    fn complex(&self, re: &mut [f32; HALF], im: &mut [f32; HALF], inverse: bool) {
        for (index, &other) in self.reversed.iter().enumerate() {
            let other = usize::from(other);
            if index < other {
                re.swap(index, other);
                im.swap(index, other);
            }
        }
        let sign = if inverse { -1.0 } else { 1.0 };
        let mut length = 2;
        while length <= HALF {
            let half = length / 2;
            let step = HALF / length;
            for start in (0..HALF).step_by(length) {
                for k in 0..half {
                    let (cosine, sine) = self.twiddles[k * step];
                    let sine = sign * sine;
                    let (a, b) = (start + k, start + k + half);
                    let (br, bi) = (re[b] * cosine - im[b] * sine, re[b] * sine + im[b] * cosine);
                    re[b] = re[a] - br;
                    im[b] = im[a] - bi;
                    re[a] += br;
                    im[a] += bi;
                }
            }
            length *= 2;
        }
    }

    /// Bins 0 to `BLOCK - 1` of the transform of real `samples`.
    fn forward(&self, samples: &[f32; POINTS], re: &mut [f32; BLOCK], im: &mut [f32; BLOCK]) {
        let mut zr = [0.0_f32; HALF];
        let mut zi = [0.0_f32; HALF];
        for (k, &[even, odd]) in samples.as_chunks::<2>().0.iter().enumerate() {
            zr[k] = even;
            zi[k] = odd;
        }
        self.complex(&mut zr, &mut zi, false);
        for k in 0..HALF {
            let j = (HALF - k) % HALF;
            let (even_re, even_im) = (f32::midpoint(zr[k], zr[j]), 0.5 * (zi[k] - zi[j]));
            let (odd_re, odd_im) = (f32::midpoint(zi[k], zi[j]), -0.5 * (zr[k] - zr[j]));
            let (cosine, sine) = self.splits[k];
            re[k] = even_re + odd_re * cosine - odd_im * sine;
            im[k] = even_im + odd_re * sine + odd_im * cosine;
        }
    }

    /// `POINTS` times the real signal whose bins 0 to `BLOCK - 1` are `re`
    /// and `im`, its Nyquist bin zero.
    fn inverse(&self, re: &[f32; BLOCK], im: &[f32; BLOCK], samples: &mut [f32; POINTS]) {
        let mut zr = [0.0_f32; HALF];
        let mut zi = [0.0_f32; HALF];
        for k in 0..HALF {
            let (xr, xi) = (re[k], im[k]);
            let (yr, yi) = if k == 0 {
                (0.0, 0.0)
            } else {
                (re[HALF - k], -im[HALF - k])
            };
            let (sum_re, sum_im) = (xr + yr, xi + yi);
            let (dr, di) = (xr - yr, xi - yi);
            let (cosine, sine) = self.splits[k];
            let (odd_re, odd_im) = (dr * cosine + di * sine, di * cosine - dr * sine);
            zr[k] = sum_re - odd_im;
            zi[k] = sum_im + odd_re;
        }
        self.complex(&mut zr, &mut zi, true);
        for (k, pair) in samples.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            *pair = [zr[k], zi[k]];
        }
    }
}

/// `value`, or zero when it is not a number.
fn finite(value: f32) -> f32 {
    if value.is_finite() { value } else { 0.0 }
}

/// One mono convolution stream.
#[derive(Debug)]
pub(super) struct Convolver {
    /// The response's windows, `parts` blocks of `BLOCK` bins: real parts.
    response_re: Vec<f32>,
    /// Their imaginary parts.
    response_im: Vec<f32>,
    /// Windows of the response.
    parts: usize,
    /// The transforms of the last `parts` input blocks, a ring: real parts.
    input_re: Vec<f32>,
    /// Their imaginary parts.
    input_im: Vec<f32>,
    /// The ring's newest block.
    newest: usize,
    /// Silent input blocks in a row.
    quiet: usize,
}

impl Convolver {
    /// A stream for the response `layout` as the game hands it over; `None`
    /// for one not laid out so.
    pub(super) fn new(layout: &[f32]) -> Option<Self> {
        if layout.is_empty() || !layout.len().is_multiple_of(POINTS) {
            return None;
        }
        let mut windows = layout.len() / POINTS;
        if layout[(windows - 1) * POINTS].to_bits() == SCHEDULE {
            windows -= 1;
        }
        while windows > 1
            && layout[(windows - 1) * POINTS..windows * POINTS]
                .iter()
                .all(|&value| value == 0.0)
        {
            windows -= 1;
        }
        let parts = windows.max(1);
        let mut response_re = vec![0.0_f32; parts * BLOCK];
        let mut response_im = vec![0.0_f32; parts * BLOCK];
        for (window, bins) in layout
            .as_chunks::<POINTS>()
            .0
            .iter()
            .take(windows)
            .enumerate()
        {
            for (bin, &[re, im]) in bins.as_chunks::<2>().0.iter().enumerate() {
                response_re[window * BLOCK + bin] = finite(re);
                response_im[window * BLOCK + bin] = finite(im);
            }
        }
        Some(Self {
            response_re,
            response_im,
            parts,
            input_re: vec![0.0; parts * BLOCK],
            input_im: vec![0.0; parts * BLOCK],
            newest: 0,
            quiet: usize::MAX,
        })
    }

    /// One block: `input` convolved into `output`, times `gain`.
    pub(super) fn process(&mut self, input: &[f32; BLOCK], output: &mut [f32; BLOCK], gain: f32) {
        let silent = input.iter().all(|&sample| finite(sample) == 0.0);
        self.quiet = if silent {
            self.quiet.saturating_add(1)
        } else {
            0
        };
        self.newest = (self.newest + 1) % self.parts;
        let slot = self.newest * BLOCK..(self.newest + 1) * BLOCK;
        if silent {
            self.input_re[slot.clone()].fill(0.0);
            self.input_im[slot].fill(0.0);
            if self.quiet >= self.parts {
                output.fill(0.0);
                return;
            }
        } else {
            let mut samples = [0.0_f32; POINTS];
            for (to, &from) in samples.iter_mut().zip(input) {
                *to = finite(from);
            }
            let mut re = [0.0_f32; BLOCK];
            let mut im = [0.0_f32; BLOCK];
            fft().forward(&samples, &mut re, &mut im);
            self.input_re[slot.clone()].copy_from_slice(&re);
            self.input_im[slot].copy_from_slice(&im);
        }
        let mut sum_re = [0.0_f32; BLOCK];
        let mut sum_im = [0.0_f32; BLOCK];
        for part in 0..self.parts {
            let block = (self.newest + self.parts - part) % self.parts;
            let x = block * BLOCK..(block + 1) * BLOCK;
            let h = part * BLOCK..(part + 1) * BLOCK;
            let lanes = sum_re
                .iter_mut()
                .zip(sum_im.iter_mut())
                .zip(self.input_re[x.clone()].iter().zip(&self.input_im[x]))
                .zip(self.response_re[h.clone()].iter().zip(&self.response_im[h]));
            for (((sr, si), (&xr, &xi)), (&hr, &hi)) in lanes {
                *sr += xr * hr - xi * hi;
                *si += xr * hi + xi * hr;
            }
        }
        sum_im[0] = 0.0;
        let mut samples = [0.0_f32; POINTS];
        fft().inverse(&sum_re, &sum_im, &mut samples);
        let scale = gain / 2048.0;
        for (to, &from) in output.iter_mut().zip(&samples[BLOCK..]) {
            *to = from * scale;
        }
    }
}

/// A response laid out as the game hands it over: window k is the
/// transform of samples (k-1)*BLOCK to (k+1)*BLOCK, then the schedule.
#[cfg(test)]
pub(super) fn layout(response: &[f32]) -> Vec<f32> {
    let windows = response.len().div_ceil(BLOCK) + 1;
    let mut out = vec![0.0_f32; (windows + 1) * POINTS];
    for k in 0..windows {
        let mut samples = [0.0_f32; POINTS];
        for (i, sample) in samples.iter_mut().enumerate() {
            if let Some(&value) = (k * BLOCK + i)
                .checked_sub(BLOCK)
                .and_then(|t| response.get(t))
            {
                *sample = value;
            }
        }
        let (mut re, mut im) = ([0.0_f32; BLOCK], [0.0_f32; BLOCK]);
        fft().forward(&samples, &mut re, &mut im);
        for bin in 0..BLOCK {
            out[k * POINTS + 2 * bin] = re[bin];
            out[k * POINTS + 2 * bin + 1] = if bin == 0 { 0.0 } else { im[bin] };
        }
    }
    out[windows * POINTS] = f32::from_bits(SCHEDULE);
    out
}

#[cfg(test)]
mod tests {
    use std::f64::consts::PI;

    use super::{BLOCK, Convolver, POINTS, fft, layout};

    /// A test signal of `count` samples between -0.7 and 0.7.
    fn signal(count: usize, step: usize) -> Vec<f32> {
        (0..count)
            .map(|i| f32::from(u16::try_from(i * step % 29).unwrap()) / 20.0 - 0.7)
            .collect()
    }

    /// The real transform agrees with the direct sum.
    #[test]
    fn transforms_real_signals() {
        let samples: [f32; POINTS] = signal(POINTS, 31).try_into().unwrap();
        let (mut re, mut im) = ([0.0_f32; BLOCK], [0.0_f32; BLOCK]);
        fft().forward(&samples, &mut re, &mut im);
        for bin in [0, 1, 7, 100, 511, 1023] {
            let (mut want_re, mut want_im) = (0.0_f64, 0.0_f64);
            for (n, &sample) in samples.iter().enumerate() {
                let angle = -2.0 * PI * f64::from(u32::try_from(bin * n).unwrap()) / 2048.0;
                want_re += f64::from(sample) * angle.cos();
                want_im += f64::from(sample) * angle.sin();
            }
            assert!((f64::from(re[bin]) - want_re).abs() < 2e-2, "bin {bin}");
            assert!((f64::from(im[bin]) - want_im).abs() < 2e-2, "bin {bin}");
        }
    }

    /// The inverse gives the signal back, times the points, less what the
    /// Nyquist bin held.
    #[test]
    fn inverts() {
        let samples: [f32; POINTS] = signal(POINTS, 13).try_into().unwrap();
        let (mut re, mut im) = ([0.0_f32; BLOCK], [0.0_f32; BLOCK]);
        fft().forward(&samples, &mut re, &mut im);
        let nyquist: f32 = samples
            .iter()
            .enumerate()
            .map(|(n, &sample)| if n % 2 == 0 { sample } else { -sample })
            .sum();
        let mut back = [0.0_f32; POINTS];
        fft().inverse(&re, &im, &mut back);
        for (n, (&got, &sample)) in back.iter().zip(&samples).enumerate() {
            let sign = if n % 2 == 0 { 1.0 } else { -1.0 };
            let want = sample - sign * nyquist / 2048.0;
            assert!((got / 2048.0 - want).abs() < 1e-4, "sample {n}");
        }
    }

    /// Block by block, the convolution matches the direct one, across
    /// blocks and windows.
    #[test]
    fn convolves() {
        let response: Vec<f32> = signal(2500, 37)
            .iter()
            .enumerate()
            .map(|(i, &value)| value / 4.0 * (-f32::from(u16::try_from(i).unwrap()) / 900.0).exp())
            .collect();
        let mut convolver = Convolver::new(&layout(&response)).unwrap();
        let input = signal(BLOCK * 5, 13);
        let mut got = vec![0.0_f32; BLOCK * 5];
        let blocks = input.as_chunks::<BLOCK>().0.iter();
        for (block, out) in blocks.zip(got.as_chunks_mut::<BLOCK>().0.iter_mut()) {
            convolver.process(block, out, 1.0);
        }
        for n in 0..BLOCK * 5 {
            let want: f32 = (0..=n)
                .filter(|&m| n - m < response.len())
                .map(|m| input[m] * response[n - m])
                .sum();
            assert!(
                (got[n] - want).abs() < 2e-3,
                "sample {n}: {} for {want}",
                got[n]
            );
        }
    }

    /// Once the ring holds only silence, a block costs nothing and is
    /// silent; responses not laid out as blocks are refused.
    #[test]
    fn silence_and_refusals() {
        let mut convolver = Convolver::new(&layout(&[1.0, 0.5])).unwrap();
        let mut output = [1.0_f32; BLOCK];
        for _ in 0..4 {
            convolver.process(&[0.0; BLOCK], &mut output, 1.0);
        }
        assert!(output.iter().all(|&sample| sample == 0.0));
        assert!(Convolver::new(&[]).is_none());
        assert!(Convolver::new(&[0.0; 100]).is_none());
    }
}
