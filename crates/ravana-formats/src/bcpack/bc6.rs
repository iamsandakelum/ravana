//! BC6H: endpoints are kept left-aligned at 16 bits with the top bit
//! flipped, and each residual adds at the mode's precision for it, the sum
//! cut back to that precision. One-subset modes keep the deltas of
//! endpoints 2 and 3 as endpoint 0 at the delta precision and endpoint 1.
//! Indices are kept centred on 0. The header follows the public layout of
//! each mode, except that modes 13 and 14 write endpoint 0's high bits in
//! ascending order, as the console does.

use super::tables::{Bc6Entry, Tables};
use super::{
    Bits, Error, HISTORY, anchors, index_set, interleave_wide, pick, records, references, zigzag16,
};

/// Symbol bits less one of the lanes.
pub(super) const LANES: [u8; 16] = [3, 3, 7, 7, 7, 4, 4, 4, 5, 5, 5, 7, 7, 7, 7, 4];

/// Bits of endpoint 0, then of the other endpoints' R G B, by mode.
const PRECISION: [[u8; 4]; 15] = [
    [0; 4],
    [10, 5, 5, 5],
    [7, 6, 6, 6],
    [11, 5, 4, 4],
    [11, 4, 5, 4],
    [11, 4, 4, 5],
    [9, 5, 5, 5],
    [8, 6, 5, 5],
    [8, 5, 6, 5],
    [8, 5, 5, 6],
    [6, 6, 6, 6],
    [10, 10, 10, 10],
    [11, 9, 9, 9],
    [12, 8, 8, 8],
    [16, 4, 4, 4],
];

/// Each mode's code and its bits.
const CODES: [(u64, u32); 15] = [
    (0, 0),
    (0, 2),
    (1, 2),
    (2, 5),
    (6, 5),
    (10, 5),
    (14, 5),
    (18, 5),
    (22, 5),
    (26, 5),
    (30, 5),
    (3, 5),
    (7, 5),
    (11, 5),
    (15, 5),
];

/// A run of a header: `bits` bits from bit `low` of channel `channel` of
/// endpoint `endpoint`, or with `channel` 3 the partition.
#[derive(Debug, Clone, Copy)]
struct Run {
    /// The endpoint: 0 w, 1 x, 2 y, 3 z.
    endpoint: u8,
    /// The channel: 0 R, 1 G, 2 B, 3 the partition.
    channel: u8,
    /// The lowest bit written.
    low: u8,
    /// How many bits.
    bits: u8,
}

/// A run of `bits` bits from bit `low` of `channel` of `endpoint`.
const fn run(endpoint: u8, channel: u8, low: u8, bits: u8) -> Run {
    Run {
        endpoint,
        channel,
        low,
        bits,
    }
}

/// Endpoint w.
const W: u8 = 0;

/// Endpoint x.
const X: u8 = 1;

/// Endpoint y.
const Y: u8 = 2;

/// Endpoint z.
const Z: u8 = 3;

/// Red.
const R: u8 = 0;

/// Green.
const G: u8 = 1;

/// Blue.
const B: u8 = 2;

/// The partition's five bits.
const D: Run = run(0, 3, 0, 5);

/// The header after each mode's code.
#[rustfmt::skip]
const LAYOUTS: [&[Run]; 15] = [
    &[],
    &[
        run(Y, G, 4, 1), run(Y, B, 4, 1), run(Z, B, 4, 1), run(W, R, 0, 10), run(W, G, 0, 10),
        run(W, B, 0, 10), run(X, R, 0, 5), run(Z, G, 4, 1), run(Y, G, 0, 4), run(X, G, 0, 5),
        run(Z, B, 0, 1), run(Z, G, 0, 4), run(X, B, 0, 5), run(Z, B, 1, 1), run(Y, B, 0, 4),
        run(Y, R, 0, 5), run(Z, B, 2, 1), run(Z, R, 0, 5), run(Z, B, 3, 1), D,
    ],
    &[
        run(Y, G, 5, 1), run(Z, G, 4, 1), run(Z, G, 5, 1), run(W, R, 0, 7), run(Z, B, 0, 1),
        run(Z, B, 1, 1), run(Y, B, 4, 1), run(W, G, 0, 7), run(Y, B, 5, 1), run(Z, B, 2, 1),
        run(Y, G, 4, 1), run(W, B, 0, 7), run(Z, B, 3, 1), run(Z, B, 5, 1), run(Z, B, 4, 1),
        run(X, R, 0, 6), run(Y, G, 0, 4), run(X, G, 0, 6), run(Z, G, 0, 4), run(X, B, 0, 6),
        run(Y, B, 0, 4), run(Y, R, 0, 6), run(Z, R, 0, 6), D,
    ],
    &[
        run(W, R, 0, 10), run(W, G, 0, 10), run(W, B, 0, 10), run(X, R, 0, 5), run(W, R, 10, 1),
        run(Y, G, 0, 4), run(X, G, 0, 4), run(W, G, 10, 1), run(Z, B, 0, 1), run(Z, G, 0, 4),
        run(X, B, 0, 4), run(W, B, 10, 1), run(Z, B, 1, 1), run(Y, B, 0, 4), run(Y, R, 0, 5),
        run(Z, B, 2, 1), run(Z, R, 0, 5), run(Z, B, 3, 1), D,
    ],
    &[
        run(W, R, 0, 10), run(W, G, 0, 10), run(W, B, 0, 10), run(X, R, 0, 4), run(W, R, 10, 1),
        run(Z, G, 4, 1), run(Y, G, 0, 4), run(X, G, 0, 5), run(W, G, 10, 1), run(Z, G, 0, 4),
        run(X, B, 0, 4), run(W, B, 10, 1), run(Z, B, 1, 1), run(Y, B, 0, 4), run(Y, R, 0, 4),
        run(Z, B, 0, 1), run(Z, B, 2, 1), run(Z, R, 0, 4), run(Y, G, 4, 1), run(Z, B, 3, 1), D,
    ],
    &[
        run(W, R, 0, 10), run(W, G, 0, 10), run(W, B, 0, 10), run(X, R, 0, 4), run(W, R, 10, 1),
        run(Y, B, 4, 1), run(Y, G, 0, 4), run(X, G, 0, 4), run(W, G, 10, 1), run(Z, B, 0, 1),
        run(Z, G, 0, 4), run(X, B, 0, 5), run(W, B, 10, 1), run(Y, B, 0, 4), run(Y, R, 0, 4),
        run(Z, B, 1, 1), run(Z, B, 2, 1), run(Z, R, 0, 4), run(Z, B, 4, 1), run(Z, B, 3, 1), D,
    ],
    &[
        run(W, R, 0, 9), run(Y, B, 4, 1), run(W, G, 0, 9), run(Y, G, 4, 1), run(W, B, 0, 9),
        run(Z, B, 4, 1), run(X, R, 0, 5), run(Z, G, 4, 1), run(Y, G, 0, 4), run(X, G, 0, 5),
        run(Z, B, 0, 1), run(Z, G, 0, 4), run(X, B, 0, 5), run(Z, B, 1, 1), run(Y, B, 0, 4),
        run(Y, R, 0, 5), run(Z, B, 2, 1), run(Z, R, 0, 5), run(Z, B, 3, 1), D,
    ],
    &[
        run(W, R, 0, 8), run(Z, G, 4, 1), run(Y, B, 4, 1), run(W, G, 0, 8), run(Z, B, 2, 1),
        run(Y, G, 4, 1), run(W, B, 0, 8), run(Z, B, 3, 1), run(Z, B, 4, 1), run(X, R, 0, 6),
        run(Y, G, 0, 4), run(X, G, 0, 5), run(Z, B, 0, 1), run(Z, G, 0, 4), run(X, B, 0, 5),
        run(Z, B, 1, 1), run(Y, B, 0, 4), run(Y, R, 0, 6), run(Z, R, 0, 6), D,
    ],
    &[
        run(W, R, 0, 8), run(Z, B, 0, 1), run(Y, B, 4, 1), run(W, G, 0, 8), run(Y, G, 5, 1),
        run(Y, G, 4, 1), run(W, B, 0, 8), run(Z, G, 5, 1), run(Z, B, 4, 1), run(X, R, 0, 5),
        run(Z, G, 4, 1), run(Y, G, 0, 4), run(X, G, 0, 6), run(Z, G, 0, 4), run(X, B, 0, 5),
        run(Z, B, 1, 1), run(Y, B, 0, 4), run(Y, R, 0, 5), run(Z, B, 2, 1), run(Z, R, 0, 5),
        run(Z, B, 3, 1), D,
    ],
    &[
        run(W, R, 0, 8), run(Z, B, 1, 1), run(Y, B, 4, 1), run(W, G, 0, 8), run(Y, B, 5, 1),
        run(Y, G, 4, 1), run(W, B, 0, 8), run(Z, B, 5, 1), run(Z, B, 4, 1), run(X, R, 0, 5),
        run(Z, G, 4, 1), run(Y, G, 0, 4), run(X, G, 0, 5), run(Z, B, 0, 1), run(Z, G, 0, 4),
        run(X, B, 0, 6), run(Y, B, 0, 4), run(Y, R, 0, 5), run(Z, B, 2, 1), run(Z, R, 0, 5),
        run(Z, B, 3, 1), D,
    ],
    &[
        run(W, R, 0, 6), run(Z, G, 4, 1), run(Z, B, 0, 1), run(Z, B, 1, 1), run(Y, B, 4, 1),
        run(W, G, 0, 6), run(Y, G, 5, 1), run(Y, B, 5, 1), run(Z, B, 2, 1), run(Y, G, 4, 1),
        run(W, B, 0, 6), run(Z, G, 5, 1), run(Z, B, 3, 1), run(Z, B, 5, 1), run(Z, B, 4, 1),
        run(X, R, 0, 6), run(Y, G, 0, 4), run(X, G, 0, 6), run(Z, G, 0, 4), run(X, B, 0, 6),
        run(Y, B, 0, 4), run(Y, R, 0, 6), run(Z, R, 0, 6), D,
    ],
    &[
        run(W, R, 0, 10), run(W, G, 0, 10), run(W, B, 0, 10), run(X, R, 0, 10), run(X, G, 0, 10),
        run(X, B, 0, 10),
    ],
    &[
        run(W, R, 0, 10), run(W, G, 0, 10), run(W, B, 0, 10), run(X, R, 0, 9), run(W, R, 10, 1),
        run(X, G, 0, 9), run(W, G, 10, 1), run(X, B, 0, 9), run(W, B, 10, 1),
    ],
    &[
        run(W, R, 0, 10), run(W, G, 0, 10), run(W, B, 0, 10), run(X, R, 0, 8), run(W, R, 10, 2),
        run(X, G, 0, 8), run(W, G, 10, 2), run(X, B, 0, 8), run(W, B, 10, 2),
    ],
    &[
        run(W, R, 0, 10), run(W, G, 0, 10), run(W, B, 0, 10), run(X, R, 0, 4), run(W, R, 10, 6),
        run(X, G, 0, 4), run(W, G, 10, 6), run(X, B, 0, 4), run(W, B, 10, 6),
    ],
];

/// Index bits of mode `mode`: 3 with two subsets, 4 with one, 0 for no
/// mode.
const fn index_bits(mode: u8) -> u8 {
    match mode {
        1..=10 => 3,
        11..=14 => 4,
        _ => 0,
    }
}

/// The endpoints of the block of mode `mode` from `record`'s residuals and
/// the referenced block's `base`.
fn endpoints(mode: u8, record: &[u8; 32], base: &[[u16; 3]; 4]) -> [[u16; 3]; 4] {
    let shifts = PRECISION[usize::from(mode)].map(|bits| 16 - u32::from(bits));
    let wide = |at: usize| zigzag16(interleave_wide(record[at], record[at + 1]));
    let narrow = |at: usize| zigzag16(u16::from(record[at]));
    let residuals: [[u16; 3]; 4] = [
        [wide(4), wide(6), wide(8)],
        [wide(10), wide(12), wide(14)],
        [narrow(16), narrow(18), narrow(20)],
        [narrow(17), narrow(19), narrow(21)],
    ];
    let two = mode < 11;
    let mut out = [[0_u16; 3]; 4];
    for endpoint in 0..if two { 4 } else { 2 } {
        for channel in 0..3 {
            let shift = if endpoint == 0 {
                shifts[0]
            } else {
                shifts[1 + channel]
            };
            let sum = base[endpoint][channel].wrapping_add(residuals[endpoint][channel] << shift);
            out[endpoint][channel] = sum & 0xFFFF << shift;
        }
    }
    if !two {
        out[2] = out[0].map(|value| value >> shifts[0] << shifts[1]);
        out[3] = out[1];
    }
    out
}

/// Writes the block of mode `mode`, `endpoints`, partition `partition`
/// and `indices`.
fn pack(mode: u8, endpoints: &[[u16; 3]; 4], partition: u8, indices: &[i16; 16]) -> [u8; 16] {
    let shifts = PRECISION[usize::from(mode)].map(|bits| 16 - u32::from(bits));
    let field = |endpoint: usize, channel: usize| {
        let shift = if endpoint == 0 {
            shifts[0]
        } else {
            shifts[1 + channel]
        };
        u64::from((endpoints[endpoint][channel] ^ 0x8000) >> shift)
    };
    let mut out = Bits::default();
    let (code, code_bits) = CODES[usize::from(mode)];
    out.put(code, code_bits);
    for piece in LAYOUTS[usize::from(mode)] {
        if piece.channel == 3 {
            out.put(u64::from(partition), 5);
        } else {
            let value = field(usize::from(piece.endpoint), usize::from(piece.channel));
            out.put(value >> piece.low, u32::from(piece.bits));
        }
    }
    let bits = index_bits(mode);
    let anchors = anchors(if mode < 11 { 2 } else { 1 }, usize::from(partition));
    let centre = 1_u16 << (bits - 1);
    for (pixel, &index) in indices.iter().enumerate() {
        let short = u32::from(anchors >> pixel & 1);
        let value = index.cast_unsigned().wrapping_add(centre);
        out.put(u64::from(value), u32::from(bits) - short);
    }
    out.bytes()
}

/// Unpacks BC6H: paired references, the endpoint residuals (endpoints 0
/// and 1 a channel's two 8-bit symbols interleaved, endpoints 2 and 3 one
/// symbol each), the index pairs, the mode and the partition.
///
/// # Errors
///
/// Returns [`Error::Mode`] for a mode outside 1 to 14, or the stream's
/// [`Error`].
pub(super) fn unpack(packed: &[u8], blocks: &mut [u8], tables: &Tables) -> Result<(), Error> {
    let mut history = vec![Bc6Entry::default(); HISTORY];
    let history: &mut [Bc6Entry; HISTORY] = history
        .as_mut_slice()
        .try_into()
        .map_err(|_| Error::Stream)?;
    let none = Bc6Entry {
        mode: 11,
        ..Bc6Entry::default()
    };
    records::<16, 2, 32>(LANES, packed, (blocks, 16), tables, |index, record, out| {
        let (to_endpoints, to_indices) = references(record, true);
        let mode = record[30].wrapping_add(1);
        if !(1..=14).contains(&mode) {
            return Err(Error::Mode);
        }
        let base = pick(index, to_endpoints, history, &tables.bc6, &none);
        let endpoints = endpoints(mode, record, &base.endpoints);
        let reference = pick(index, to_indices, history, &tables.bc6, &none);
        let residuals = [
            record[22], record[23], record[24], record[25], record[26], record[27], record[28],
            record[29],
        ];
        let indices = index_set(
            residuals,
            index_bits(mode),
            &reference.indices,
            index_bits(reference.mode),
        );
        history[index % HISTORY] = Bc6Entry {
            endpoints,
            mode,
            indices,
        };
        out.copy_from_slice(&pack(mode, &endpoints, record[31] & 31, &indices));
        Ok(())
    })
}
