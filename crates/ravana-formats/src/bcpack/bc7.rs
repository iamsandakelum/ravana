//! BC7: a block's control word, which a table maps from a 9-bit code,
//! gives its mode, rotation, index selection, subset count and partition.
//! Endpoints are kept left-aligned at 16 bits, red with the mode's p-bit
//! as its lowest bit, and residuals add at each channel's precision. A
//! subset the referenced block lacks builds on its first. The rotation is
//! a field of modes 4 and 5 only.

use super::tables::{Bc7Entry, Tables};
use super::{
    Bits, Error, HISTORY, anchors, fields, index_field, index_set, pick, records, references,
    zigzag16,
};

/// Symbol bits less one of the lanes.
pub(super) const LANES: [u8; 16] = [3, 3, 7, 7, 7, 7, 7, 6, 6, 4, 5, 7, 7, 7, 7, 4];

/// The anchors of the second and third subsets of three, by partition.
pub(super) const ANCHORS_OF_THREE: [[u8; 2]; 64] = [
    [3, 15],
    [3, 8],
    [15, 8],
    [15, 3],
    [8, 15],
    [3, 15],
    [15, 3],
    [15, 8],
    [8, 15],
    [8, 15],
    [6, 15],
    [6, 15],
    [6, 15],
    [5, 15],
    [3, 15],
    [3, 8],
    [3, 15],
    [3, 8],
    [8, 15],
    [15, 3],
    [3, 15],
    [3, 8],
    [6, 15],
    [10, 8],
    [5, 3],
    [8, 15],
    [8, 6],
    [6, 10],
    [8, 15],
    [5, 15],
    [15, 10],
    [15, 8],
    [8, 15],
    [15, 3],
    [3, 15],
    [5, 10],
    [6, 10],
    [10, 8],
    [8, 9],
    [15, 10],
    [15, 6],
    [3, 15],
    [15, 8],
    [5, 15],
    [15, 3],
    [15, 6],
    [15, 6],
    [15, 8],
    [3, 15],
    [15, 3],
    [5, 15],
    [5, 15],
    [5, 15],
    [8, 15],
    [5, 15],
    [10, 15],
    [5, 15],
    [10, 15],
    [8, 15],
    [13, 15],
    [15, 3],
    [12, 15],
    [3, 15],
    [3, 8],
];

/// Endpoint bits of R G B A by mode, before p-bits and rotation.
const ENDPOINT_BITS: [[u8; 4]; 8] = [
    [4, 4, 4, 0],
    [6, 6, 6, 0],
    [5, 5, 5, 0],
    [7, 7, 7, 0],
    [5, 5, 5, 6],
    [7, 7, 7, 8],
    [7, 7, 7, 7],
    [5, 5, 5, 5],
];

/// Index bits of the first and second sets by mode.
const INDEX_BITS: [[u8; 2]; 8] = [
    [3, 0],
    [3, 0],
    [2, 0],
    [2, 0],
    [3, 2],
    [2, 2],
    [4, 0],
    [2, 0],
];

/// A control word's fields.
#[derive(Debug, Clone, Copy)]
struct Control {
    /// The word.
    word: u16,
    /// The mode, 0 to 7.
    mode: u16,
    /// The channel swapped with alpha, 1 to 3, or 0.
    rotation: u16,
    /// Subsets, 1 to 3.
    subsets: u16,
    /// The partition.
    partition: u16,
    /// Each channel's precision, red's with the p-bit, after rotation.
    precision: [u8; 4],
}

impl Control {
    /// The fields of `word`.
    fn of(word: u16) -> Self {
        let mode = word & 7;
        let rotation = if matches!(mode, 4 | 5) {
            word >> 3 & 3
        } else {
            0
        };
        let mut precision = ENDPOINT_BITS[usize::from(mode)];
        if rotation != 0 {
            precision.swap(3, usize::from(rotation - 1));
        } else if has_p_bits(mode) {
            precision[0] += 1;
        }
        Self {
            word,
            mode,
            rotation,
            subsets: (word & 0xFF) >> 6,
            partition: word >> 8 & 63,
            precision,
        }
    }
}

/// Whether mode `mode` has p-bits.
const fn has_p_bits(mode: u16) -> bool {
    matches!(mode, 0 | 1 | 3 | 6 | 7)
}

/// The endpoint rows of the block of `control` from `record`'s residuals
/// and the rows of the referenced block `base`.
fn rows(control: &Control, record: &[u8; 32], base: &Bc7Entry) -> [[u16; 8]; 3] {
    let subsets = usize::from(control.subsets);
    let common = subsets.min(usize::from((base.control & 0xFF) >> 6));
    let columns = if control.precision[3] > 0 { 8 } else { 6 };
    let stored: [[u8; 8]; 3] = if subsets == 3 {
        [
            [
                record[4], record[5], record[6], record[7], record[8], record[9], 0, 0,
            ],
            [
                record[12], record[13], record[14], record[15], record[16], record[17], 0, 0,
            ],
            [
                record[20], record[21], record[10], record[11], record[18], record[19], 0, 0,
            ],
        ]
    } else {
        [
            std::array::from_fn(|at| record[4 + at]),
            std::array::from_fn(|at| record[12 + at]),
            [0; 8],
        ]
    };
    let mut rows = [[0_u16; 8]; 3];
    for (row, out) in rows.iter_mut().enumerate().take(subsets.min(3)) {
        let from = if row < common { row } else { 0 };
        for column in 0..columns {
            let bits = control.precision[column / 2];
            if bits == 0 {
                continue;
            }
            let shift = 16 - u32::from(bits);
            let mask = 0xFFFF_u16 << shift;
            let step = zigzag16(u16::from(stored[row][column])) << shift;
            out[column] = (base.rows[from][column] & mask).wrapping_add(step);
        }
    }
    rows
}

/// Writes the block of `control`, `rows` and index sets `indices` of
/// `bits` bits.
fn pack(
    control: &Control,
    rows: &[[u16; 8]; 3],
    bits: [u8; 2],
    indices: &[[i16; 16]; 2],
) -> [u8; 16] {
    let mode = control.mode;
    let subsets = usize::from(control.subsets).min(3);
    let mut out = Bits::default();
    out.put(1 << mode, u32::from(mode) + 1);
    match mode {
        0 => out.put(u64::from(control.partition), 4),
        1 | 2 | 3 | 7 => out.put(u64::from(control.partition), 6),
        4 => {
            out.put(u64::from(control.rotation), 2);
            out.put(u64::from(control.word >> 5 & 1), 1);
        }
        5 => out.put(u64::from(control.rotation), 2),
        _ => {}
    }
    let mut order = [0, 1, 2, 3];
    if control.rotation != 0 {
        order.swap(3, usize::from(control.rotation - 1));
    }
    for channel in order {
        let bits = u32::from(control.precision[channel]);
        if bits == 0 {
            continue;
        }
        let dropped = u32::from(channel == 0 && has_p_bits(mode));
        let ends = rows
            .iter()
            .take(subsets)
            .flat_map(|row| [row[2 * channel], row[2 * channel + 1]]);
        let (field, width) = fields(
            ends.map(|end| u64::from(end >> (16 - bits + dropped))),
            bits - dropped,
        );
        out.put(field, width);
    }
    let red = 16 - u32::from(control.precision[0]);
    let ends = if mode == 1 {
        1
    } else if has_p_bits(mode) {
        2
    } else {
        0
    };
    let p_bits = rows
        .iter()
        .take(subsets)
        .flat_map(|row| row.iter().take(ends))
        .map(|&end| u64::from(end >> red & 1));
    let (field, width) = fields(p_bits, 1);
    out.put(field, width);
    let anchors = anchors(control.subsets, usize::from(control.partition));
    let sets: &[usize] = match mode {
        4 => &[1, 0],
        5 => &[0, 1],
        _ => &[0],
    };
    for &set in sets {
        let values = indices[set]
            .iter()
            .map(|&index| u64::from(index.cast_unsigned()));
        let (field, width) = index_field(values, u32::from(bits[set]), anchors);
        out.put(field, width);
    }
    out.bytes()
}

/// Unpacks BC7: paired references, endpoint residuals, the second index
/// set where the mode has one, the first set, and the control code.
///
/// # Errors
///
/// Returns [`Error::Control`] for a control code the tables leave unused,
/// or the stream's [`Error`].
pub(super) fn unpack(packed: &[u8], blocks: &mut [u8], tables: &Tables) -> Result<(), Error> {
    let mut history = vec![Bc7Entry::default(); HISTORY];
    let history: &mut [Bc7Entry; HISTORY] = history
        .as_mut_slice()
        .try_into()
        .map_err(|_| Error::Stream)?;
    let none = Bc7Entry::default();
    records::<16, 2, 32>(LANES, packed, (blocks, 16), tables, |index, record, out| {
        let (to_endpoints, to_indices) = references(record, true);
        let code = usize::from(record[31] & 15) << 5 | usize::from(record[30] & 31);
        let word = tables.controls[code];
        if word == 0 {
            return Err(Error::Control);
        }
        let control = Control::of(word);
        let base = pick(index, to_endpoints, history, &tables.bc7, &none);
        let rows = rows(&control, record, base);
        let reference = pick(index, to_indices, history, &tables.bc7, &none);
        let bits = INDEX_BITS[usize::from(control.mode)];
        let mut indices = [[0_i16; 16]; 2];
        let sources = [
            [
                record[22], record[23], record[24], record[25], record[26], record[27], record[28],
                record[29],
            ],
            [
                record[12], record[13], record[14], record[15], record[16], record[17], record[20],
                record[21],
            ],
        ];
        for set in 0..2 {
            if bits[set] != 0 {
                indices[set] = index_set(
                    sources[set],
                    bits[set],
                    &reference.indices[set],
                    reference.bits[set],
                );
            }
        }
        history[index % HISTORY] = Bc7Entry {
            control: word,
            rows,
            bits,
            indices,
        };
        out.copy_from_slice(&pack(&control, &rows, bits, &indices));
        Ok(())
    })
}
