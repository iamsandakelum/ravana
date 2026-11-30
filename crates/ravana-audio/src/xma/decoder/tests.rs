use std::f64::consts::PI;

use super::codes::{Bits, Book, books};
use super::{Decoder, FRAME_SAMPLES, tables, transform};

/// Bits written most significant first.
#[derive(Debug, Default)]
struct Writer {
    /// The bytes so far.
    bytes: Vec<u8>,
    /// Bits written.
    count: usize,
}

impl Writer {
    /// Writes the low `count` bits of `value`.
    fn put(&mut self, value: u32, count: u32) {
        for index in (0..count).rev() {
            if self.count.is_multiple_of(8) {
                self.bytes.push(0);
            }
            if value >> index & 1 != 0 {
                let last = self.bytes.len() - 1;
                self.bytes[last] |= 0x80 >> (self.count % 8);
            }
            self.count += 1;
        }
    }

    /// Writes the code of `symbol` in `pairs`, a code book's (symbol,
    /// length) list in canonical order.
    fn code(&mut self, pairs: &[(u16, u8)], symbol: u16) {
        let mut next = 0_u64;
        for &(each, length) in pairs {
            if each == symbol {
                let code = u32::try_from(next >> (32 - u32::from(length))).unwrap();
                self.put(code, length.into());
                return;
            }
            next += 1 << (32 - u32::from(length));
        }
        panic!("no code for {symbol}");
    }

    /// The frame written after a 15-bit length field left zero, with the
    /// field set to the bits written, and that count.
    fn frame(self) -> (Vec<u8>, usize) {
        let (mut bytes, bits) = (self.bytes, self.count);
        let length = u16::try_from(bits).unwrap();
        bytes[0] = u8::try_from(length >> 7).unwrap();
        bytes[1] = (bytes[1] & 1) | u8::try_from((length & 0x7F) << 1).unwrap();
        (bytes, bits)
    }
}

/// A code book's (symbol, length) list, the book, and the offset of its
/// symbols.
type Case<'a> = (&'a [(u16, u8)], &'a Book, i32);

/// `value` as a double.
fn float(value: usize) -> f64 {
    f64::from(u32::try_from(value).unwrap())
}

/// Each code book's codes fill the code space exactly, and every code reads
/// back as its own symbol, moved by the book's offset, after its own length.
#[test]
fn code_books_are_complete_and_read_back() {
    let books = books();
    let cases: [Case<'_>; 7] = [
        (&tables::SCALE_CODES, &books.scales, -60),
        (&tables::SCALE_RUN_CODES, &books.scale_runs, 0),
        (&tables::COEFFICIENT_CODES_0, &books.coefficients[0], 0),
        (&tables::COEFFICIENT_CODES_1, &books.coefficients[1], 0),
        (&tables::QUAD_CODES, &books.quads, -1),
        (&tables::PAIR_CODES, &books.pairs, -1),
        (&tables::SINGLE_CODES, &books.singles, 0),
    ];
    for (pairs, book, offset) in cases {
        let space: u64 = pairs
            .iter()
            .map(|&(_, length)| 1_u64 << (32 - u32::from(length)))
            .sum();
        assert_eq!(space, 1 << 32, "the codes fill the code space");
        for &(symbol, length) in pairs {
            let mut writer = Writer::default();
            writer.code(pairs, symbol);
            writer.put(0x5A5A, 16);
            let mut bits = Bits::new(&writer.bytes, writer.count);
            assert_eq!(book.read(&mut bits), i32::from(symbol) + offset);
            assert_eq!(bits.position, usize::from(length));
        }
    }
}

/// Sample `j` of the middle half of the inverse MDCT of `input`, summed
/// directly.
fn direct(input: &[f32], j: usize) -> f64 {
    let n = float(input.len());
    let t = float(j) + n + 0.5;
    input
        .iter()
        .enumerate()
        .map(|(k, &x)| f64::from(x) * (PI / n * t * (float(k) + 0.5)).cos())
        .sum()
}

/// The inverse transform is the middle half of the inverse MDCT, negated
/// and scaled, as its direct sum gives it.
#[test]
fn transforms_as_the_direct_sum() {
    for n in [128_usize, 256, 512] {
        let input: Vec<f32> = (0..n)
            .map(|k| f32::from(u16::try_from(k * 37 % 101).unwrap()) - 50.0)
            .collect();
        let mut fast = vec![0_f32; n];
        transform::inverse(&input, &mut fast, 0.5);
        for (j, &value) in fast.iter().enumerate() {
            let expected = -0.5 * direct(&input, j);
            let error = (f64::from(value) - expected).abs();
            assert!(error < 1e-3 * (1.0 + expected.abs()), "{n}: {j}");
        }
    }
}

/// A mono frame at 48 kHz of one 512-sample subframe, uncoded or, when
/// `coefficient` names one, with scale factors all 45 and that single
/// coefficient a 1; damaged by its reserved bit when `damaged`.
fn mono_frame(coefficient: Option<u16>, damaged: bool) -> (Vec<u8>, usize) {
    let mut writer = Writer::default();
    for (value, count) in [(0, 15), (1, 1), (0, 1), (0, 8), (0, 1), (0, 1)] {
        writer.put(value, count);
    }
    writer.put(u32::from(damaged), 1);
    writer.put(u32::from(coefficient.is_some()), 1);
    if let Some(position) = coefficient {
        for (value, count) in [(1, 1), (0, 8), (0, 6), (0, 2)] {
            writer.put(value, count);
        }
        for _ in 0..Decoder::new(1, 48_000).layout.bands[0] {
            writer.code(&tables::SCALE_CODES, 60);
        }
        writer.put(0, 1);
        writer.code(&tables::COEFFICIENT_CODES_0, position + 2);
        writer.put(1, 1);
        writer.code(&tables::COEFFICIENT_CODES_0, 1);
    }
    writer.frame()
}

/// A frame with one coefficient decodes to the windowed first half of that
/// coefficient's inverse transform, within a 16-bit step; the frame after
/// it overlaps the second half.
#[test]
fn decodes_a_coefficient_into_its_transform() {
    let (bytes, bits) = mono_frame(Some(5), false);
    let mut decoder = Decoder::new(1, 48_000);
    let mut pcm = Vec::new();
    decoder.decode(&bytes, bits, &mut pcm).unwrap();
    assert_eq!(pcm.len(), FRAME_SAMPLES);
    let mut coefficients = vec![0_f32; FRAME_SAMPLES];
    coefficients[5] = 10_f32.powf(4.5);
    let scale = 2.0 / 512.0 / 32_768.0;
    let block: Vec<f64> = (0..FRAME_SAMPLES)
        .map(|j| -scale * direct(&coefficients, j))
        .collect();
    let window = |i: usize| ((float(i) + 0.5) * PI / 1024.0).sin();
    for i in 0..FRAME_SAMPLES / 2 {
        let head = block[FRAME_SAMPLES / 2 - 1 - i];
        let last = FRAME_SAMPLES - 1 - i;
        for (at, value) in [(i, -head * window(i)), (last, head * window(last))] {
            let got = f64::from(pcm[at]);
            let expected = value * 32_768.0;
            assert!(
                (got - expected).abs() <= 1.0,
                "{at}: {got} against {expected}"
            );
        }
    }
    assert!(pcm.iter().any(|&sample| sample.unsigned_abs() > 50));
    let (quiet, quiet_bits) = mono_frame(None, false);
    let mut after = Vec::new();
    decoder.decode(&quiet, quiet_bits, &mut after).unwrap();
    assert!(
        after.iter().any(|&sample| sample.unsigned_abs() > 50),
        "the kept half overlaps"
    );
}

/// A damaged frame says so, gives silence and forgets the blocks before;
/// an uncoded frame gives silence, mono or stereo.
#[test]
fn damaged_and_uncoded_frames_give_silence() {
    let mut decoder = Decoder::new(1, 48_000);
    let mut pcm = Vec::new();
    let (bytes, bits) = mono_frame(Some(9), false);
    decoder.decode(&bytes, bits, &mut pcm).unwrap();
    let (damaged, damaged_bits) = mono_frame(Some(9), true);
    pcm.clear();
    assert!(decoder.decode(&damaged, damaged_bits, &mut pcm).is_err());
    assert!(pcm.iter().all(|&sample| sample == 0));
    let (quiet, quiet_bits) = mono_frame(None, false);
    pcm.clear();
    decoder.decode(&quiet, quiet_bits, &mut pcm).unwrap();
    assert!(pcm.iter().all(|&sample| sample == 0));
    let mut writer = Writer::default();
    let fields = [
        (0, 15),
        (1, 1),
        (0, 1),
        (0, 1),
        (0, 8),
        (0, 1),
        (0, 1),
        (0, 1),
        (0, 1),
        (1, 1),
        (0, 1),
        (0, 1),
        (0, 1),
    ];
    for (value, count) in fields {
        writer.put(value, count);
    }
    let (stereo, stereo_bits) = writer.frame();
    pcm.clear();
    Decoder::new(2, 44_100)
        .decode(&stereo, stereo_bits, &mut pcm)
        .unwrap();
    assert_eq!(pcm.len(), 2 * FRAME_SAMPLES);
    assert!(pcm.iter().all(|&sample| sample == 0));
}

/// Ending a stream gives what a frame of silence after it would give, and
/// the decoder starts over.
#[test]
fn ends_a_stream_as_a_frame_of_silence_would() {
    let (bytes, bits) = mono_frame(Some(5), false);
    let (quiet, quiet_bits) = mono_frame(None, false);
    let mut ending = Decoder::new(1, 48_000);
    let mut going = Decoder::new(1, 48_000);
    let (mut tail, mut after) = (Vec::new(), Vec::new());
    ending.decode(&bytes, bits, &mut tail).unwrap();
    going.decode(&bytes, bits, &mut after).unwrap();
    tail.clear();
    after.clear();
    ending.flush(&mut tail);
    going.decode(&quiet, quiet_bits, &mut after).unwrap();
    assert_eq!(tail, after);
    assert!(tail.iter().any(|&sample| sample.unsigned_abs() > 50));
    tail.clear();
    ending.decode(&quiet, quiet_bits, &mut tail).unwrap();
    assert!(tail.iter().all(|&sample| sample == 0), "started over");
}

/// A decoder that goes on from another's carry gives the samples the first
/// would have given; a decoder of other channels does not take it.
#[test]
fn goes_on_from_another_decoders_carry() {
    let frames = [
        mono_frame(Some(5), false),
        mono_frame(Some(40), false),
        mono_frame(Some(9), false),
        mono_frame(None, false),
    ];
    let mut first = Decoder::new(1, 48_000);
    let mut whole = Decoder::new(1, 48_000);
    let (mut got, mut expected) = (Vec::new(), Vec::new());
    for (bytes, bits) in &frames[..2] {
        first.decode(bytes, *bits, &mut got).unwrap();
        whole.decode(bytes, *bits, &mut expected).unwrap();
    }
    let carry = first.carry();
    assert!(!Decoder::new(2, 48_000).resume(&carry));
    let mut second = Decoder::new(1, 48_000);
    assert!(second.resume(&carry));
    got.clear();
    expected.clear();
    for (bytes, bits) in &frames[2..] {
        second.decode(bytes, *bits, &mut got).unwrap();
        whole.decode(bytes, *bits, &mut expected).unwrap();
    }
    assert_eq!(got, expected);
    assert!(got.iter().any(|&sample| sample.unsigned_abs() > 50));
}
