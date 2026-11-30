//! BC1, BC3, BC4 and BC5: endpoints and indices are small unsigned
//! fields, each the reference's plus a zigzag residual modulo the field's
//! width. Index residuals come through rank tables: BC1 and BC3's colour
//! one symbol per 2x2 quad of two-bit indices, the three-bit indices one
//! symbol per two pixels in raster order. A block's indices are stored as
//! positions along the line between its endpoints, which the block's codes
//! put in the order BC1 and BC4 decoders read.

use super::tables::{Bc1Entry, Bc3Entry, Bc4Entry, Bc5Entry, Tables};
use super::{Error, HISTORY, pick, records, references, zigzag};

/// Symbol bits less one of the BC1 lanes.
pub(super) const BC1_LANES: [u8; 12] = [7, 7, 4, 5, 4, 4, 5, 4, 7, 7, 7, 7];

/// Of the BC3 lanes.
pub(super) const BC3_LANES: [u8; 12] = [3, 3, 7, 5, 5, 5, 5, 4, 5, 4, 7, 7];

/// Of the BC4 lanes.
pub(super) const BC4_LANES: [u8; 12] = [7, 7, 7, 7, 5, 5, 5, 5, 5, 5, 5, 5];

/// Of the BC5 lanes.
pub(super) const BC5_LANES: [u8; 12] = [3, 3, 7, 7, 5, 5, 5, 5, 5, 5, 5, 5];

/// Bit masks of the colour endpoint fields: 5-6-5 twice.
const COLOUR_MASKS: [u8; 6] = [0x1F, 0x3F, 0x1F, 0x1F, 0x3F, 0x1F];

/// The low bit of each two-bit field of 16.
const TWOS_LOW: u32 = 0x5555_5555;

/// The low two bits of each three-bit field of 16.
const THREES_LOW: u64 = 0o3333_3333_3333_3333;

/// The high bit of each three-bit field of 16.
const THREES_HIGH: u64 = 0o4444_4444_4444_4444;

/// The low bit of each three-bit field of 16.
const THREES_ONE: u64 = 0o1111_1111_1111_1111;

/// Each two-bit field of `a` plus `b`'s, modulo 4.
const fn add_twos(a: u32, b: u32) -> u32 {
    let low = (a & TWOS_LOW) + (b & TWOS_LOW);
    low ^ ((a ^ b) & !TWOS_LOW)
}

/// Each three-bit field of `a` plus `b`'s, modulo 8.
const fn add_threes(a: u64, b: u64) -> u64 {
    let low = (a & THREES_LOW) + (b & THREES_LOW);
    low ^ ((a ^ b) & THREES_HIGH)
}

/// Two-bit positions along the line as BC1 codes: 0 2 3 1.
const fn colour_codes(indices: u32) -> u32 {
    (indices >> 1 & TWOS_LOW) | ((indices ^ indices << 1) & !TWOS_LOW)
}

/// Three-bit positions along the line as BC4 codes: 0 2 3 4 5 6 7 1.
const fn alpha_codes(indices: u64) -> u64 {
    let nonzero = (indices | indices >> 1 | indices >> 2) & THREES_ONE;
    let seven = indices & indices >> 1 & indices >> 2 & THREES_ONE;
    add_threes(indices, nonzero + seven)
}

/// Two-bit index residuals of four 2x2 quads from their rank symbols.
fn quads(ranks: &[u8; 256], symbols: &[u8]) -> u32 {
    symbols
        .iter()
        .zip([0, 2, 8, 10])
        .fold(0, |indices, (&symbol, first)| {
            let rank = u32::from(ranks[usize::from(symbol)]);
            indices | (rank & 15) << (2 * first) | (rank >> 4) << (2 * (first + 4))
        })
}

/// Three-bit index residuals of 16 pixels from eight rank symbols, two
/// pixels each.
fn pairs(ranks: &[u8; 64], symbols: &[u8]) -> u64 {
    symbols.iter().zip(0..).fold(0, |indices, (&symbol, pair)| {
        let rank = u64::from(ranks[usize::from(symbol & 63)]);
        indices | (rank & 7) << (6 * pair) | (rank >> 4 & 7) << (6 * pair + 3)
    })
}

/// Writes a BC1 colour block of endpoints `endpoints` and positions
/// `indices`.
fn colour_block(endpoints: &[u8], indices: u32, out: &mut [u8]) {
    let colour = |at: usize| {
        u64::from(endpoints[at]) << 11
            | u64::from(endpoints[at + 1]) << 5
            | u64::from(endpoints[at + 2])
    };
    let block = colour(0) | colour(3) << 16 | u64::from(colour_codes(indices)) << 32;
    out[..8].copy_from_slice(&block.to_le_bytes());
}

/// Writes a BC4 block of endpoints `first` and `second`, kept 128 below
/// their stored values, and positions `indices`.
fn alpha_block(first: u8, second: u8, indices: u64, out: &mut [u8]) {
    let block =
        u64::from(first ^ 0x80) | u64::from(second ^ 0x80) << 8 | alpha_codes(indices) << 16;
    out[..8].copy_from_slice(&block.to_le_bytes());
}

/// Unpacks BC1: references, six colour endpoint residuals, four quad
/// symbols.
///
/// # Errors
///
/// Returns the stream's [`Error`].
pub(super) fn bc1(packed: &[u8], blocks: &mut [u8], tables: &Tables) -> Result<(), Error> {
    let mut history = [Bc1Entry::default(); HISTORY];
    let none = Bc1Entry::default();
    records::<12, 1, 12>(
        BC1_LANES,
        packed,
        (blocks, 8),
        tables,
        |index, record, out| {
            let (to_endpoints, to_indices) = references(record, false);
            let base = pick(index, to_endpoints, &history, &tables.bc1, &none).endpoints;
            let base_indices = pick(index, to_indices, &history, &tables.bc1, &none).indices;
            let endpoints: [u8; 6] = std::array::from_fn(|at| {
                base[at].wrapping_add(zigzag(record[2 + at])) & COLOUR_MASKS[at]
            });
            let indices = add_twos(base_indices, quads(&tables.bc1_quads, &record[8..12]));
            history[index % HISTORY] = Bc1Entry { endpoints, indices };
            colour_block(&endpoints, indices, out);
            Ok(())
        },
    )
}

/// Unpacks BC3: paired references, the alpha endpoints and eight alpha
/// pair symbols, the colour endpoints a channel's two to a lane, and four
/// colour quad symbols.
///
/// # Errors
///
/// Returns the stream's [`Error`].
pub(super) fn bc3(packed: &[u8], blocks: &mut [u8], tables: &Tables) -> Result<(), Error> {
    let mut history = [Bc3Entry::default(); HISTORY];
    let none = Bc3Entry::default();
    let stored = [14, 16, 18, 15, 17, 19, 4, 5];
    records::<12, 2, 24>(
        BC3_LANES,
        packed,
        (blocks, 16),
        tables,
        |index, record, out| {
            let (to_endpoints, to_indices) = references(record, true);
            let base = pick(index, to_endpoints, &history, &tables.bc3, &none).endpoints;
            let reference = pick(index, to_indices, &history, &tables.bc3, &none);
            let endpoints: [u8; 8] = std::array::from_fn(|at| {
                let mask = COLOUR_MASKS.get(at).copied().unwrap_or(0xFF);
                base[at].wrapping_add(zigzag(record[stored[at]])) & mask
            });
            let alpha = add_threes(reference.alpha, pairs(&tables.bc3_pairs, &record[6..14]));
            let colour = add_twos(reference.colour, quads(&tables.bc3_quads, &record[20..24]));
            history[index % HISTORY] = Bc3Entry {
                endpoints,
                alpha,
                colour,
            };
            alpha_block(endpoints[6], endpoints[7], alpha, &mut out[..8]);
            colour_block(&endpoints, colour, &mut out[8..]);
            Ok(())
        },
    )
}

/// Unpacks BC4: references, two endpoint residuals, eight pair symbols.
///
/// # Errors
///
/// Returns the stream's [`Error`].
pub(super) fn bc4(packed: &[u8], blocks: &mut [u8], tables: &Tables) -> Result<(), Error> {
    let mut history = [Bc4Entry::default(); HISTORY];
    let none = Bc4Entry::default();
    records::<12, 1, 12>(
        BC4_LANES,
        packed,
        (blocks, 8),
        tables,
        |index, record, out| {
            let (to_endpoints, to_indices) = references(record, false);
            let base = pick(index, to_endpoints, &history, &tables.bc4, &none).endpoints;
            let base_indices = pick(index, to_indices, &history, &tables.bc4, &none).indices;
            let endpoints = [
                base[0].wrapping_add(zigzag(record[2])),
                base[1].wrapping_add(zigzag(record[3])),
            ];
            let indices = add_threes(base_indices, pairs(&tables.bc4_pairs, &record[4..12]));
            history[index % HISTORY] = Bc4Entry { endpoints, indices };
            alpha_block(endpoints[0], endpoints[1], indices, out);
            Ok(())
        },
    )
}

/// Unpacks BC5: paired references, four endpoint residuals, eight pair
/// symbols for red and eight for green.
///
/// # Errors
///
/// Returns the stream's [`Error`].
pub(super) fn bc5(packed: &[u8], blocks: &mut [u8], tables: &Tables) -> Result<(), Error> {
    let mut history = [Bc5Entry::default(); HISTORY];
    let none = Bc5Entry::default();
    records::<12, 2, 24>(
        BC5_LANES,
        packed,
        (blocks, 16),
        tables,
        |index, record, out| {
            let (to_endpoints, to_indices) = references(record, true);
            let base = pick(index, to_endpoints, &history, &tables.bc5, &none).endpoints;
            let reference = pick(index, to_indices, &history, &tables.bc5, &none);
            let endpoints: [u8; 4] =
                std::array::from_fn(|at| base[at].wrapping_add(zigzag(record[4 + at])));
            let red = add_threes(reference.red, pairs(&tables.bc5_pairs, &record[8..16]));
            let green = add_threes(reference.green, pairs(&tables.bc5_pairs, &record[16..24]));
            history[index % HISTORY] = Bc5Entry {
                endpoints,
                red,
                green,
            };
            alpha_block(endpoints[0], endpoints[1], red, &mut out[..8]);
            alpha_block(endpoints[2], endpoints[3], green, &mut out[8..]);
            Ok(())
        },
    )
}
