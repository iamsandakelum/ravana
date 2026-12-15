//! BCPack: the console's lossless packing of BC1 and BC3 to BC7 block
//! streams, which its DirectStorage hardware unpacks. Microsoft's decoder
//! tables are not part of Ravana: the user imports them, and
//! [`Tables::parse`] reads them.
//!
//! A packed stream has no header. It interleaves 12 or 16 rANS lanes
//! whose symbols make one record per block, in turn: two back
//! references, each naming one of the last 256 blocks or, before the
//! first block, an entry of the format's dictionary, then the residuals of
//! the block's endpoints and indices against the blocks they name. The
//! records make blocks bit for bit as the console's hardware writes them.
//! Unless `RAVANA_BCPACK_LANES` is 0, a processor with AVX2 steps the lanes
//! side by side, eight to a register (`wide`), as the lane-by-lane
//! schedule does them one after another.

mod bc6;
mod bc7;
mod lanes;
mod plain;
mod tables;
mod wide;

pub use tables::{TABLES_BYTES, Tables};

use std::sync::OnceLock;

use lanes::{Schedule, Stream};

/// The name of the table file in Ravana's data folder.
pub const TABLES_FILE: &str = "bcpack-tables.bin";

/// The SHA-256 of the table file this decoder is written against.
pub const TABLES_SHA256: &str = "1F1D4760419202BB5672F0C428CE51E456B5D08FBAEC8F371D043FD94E01C36B";

/// Blocks a reference reaches back.
const HISTORY: usize = 256;

/// Whether the lanes are stepped side by side: `RAVANA_BCPACK_LANES` not
/// 0, on a processor with AVX2.
fn side_by_side() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("RAVANA_BCPACK_LANES").as_deref() != Ok("0") && wide::usable())
}

/// Blocks whose records the lanes fill at a time.
const STRIP: usize = 256;

/// A block format BCPack packs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Packing {
    /// BC1: colour.
    Bc1,
    /// BC3: colour and alpha.
    Bc3,
    /// BC4: one channel.
    Bc4,
    /// BC5: two channels.
    Bc5,
    /// BC6H: high dynamic range colour.
    Bc6,
    /// BC7: colour and alpha in eight modes.
    Bc7,
}

impl Packing {
    /// The format of BC number `number`, as DirectStorage requests name
    /// it; `None` for BC2 and numbers of no format.
    pub const fn from_number(number: u8) -> Option<Self> {
        Some(match number {
            1 => Self::Bc1,
            3 => Self::Bc3,
            4 => Self::Bc4,
            5 => Self::Bc5,
            6 => Self::Bc6,
            7 => Self::Bc7,
            _ => return None,
        })
    }

    /// Bytes per block.
    pub const fn block_bytes(self) -> usize {
        match self {
            Self::Bc1 | Self::Bc4 => 8,
            _ => 16,
        }
    }
}

/// Why a stream does not unpack.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// The tables do not read.
    #[error("the BCPack tables do not read: {0}")]
    Tables(&'static str),
    /// The destination does not hold a whole number of blocks.
    #[error("the destination is not a whole number of blocks")]
    Blocks,
    /// The stream ends before every block, or is damaged.
    #[error("the BCPack stream ends early or is damaged")]
    Stream,
    /// A BC7 block names a control code the tables leave unused.
    #[error("a BC7 block names an unused control code")]
    Control,
    /// A BC6H block names a mode outside 1 to 14.
    #[error("a BC6H block names a mode that does not exist")]
    Mode,
}

/// Unpacks the BCPack stream `packed` of `format` into `blocks`, whose
/// length gives the block count. The stream carries no size: bytes after
/// the last the lanes need are left alone.
///
/// # Errors
///
/// Returns an [`Error`] when `blocks` is not a whole number of blocks or
/// the stream ends early or is damaged.
pub fn unpack(
    format: Packing,
    packed: &[u8],
    blocks: &mut [u8],
    tables: &Tables,
) -> Result<(), Error> {
    if blocks.is_empty() || !blocks.len().is_multiple_of(format.block_bytes()) {
        return Err(Error::Blocks);
    }
    match format {
        Packing::Bc1 => plain::bc1(packed, blocks, tables),
        Packing::Bc3 => plain::bc3(packed, blocks, tables),
        Packing::Bc4 => plain::bc4(packed, blocks, tables),
        Packing::Bc5 => plain::bc5(packed, blocks, tables),
        Packing::Bc6 => bc6::unpack(packed, blocks, tables),
        Packing::Bc7 => bc7::unpack(packed, blocks, tables),
    }
}

/// Runs the lanes of `widths` over `packed` and hands each block's record
/// of `STRIDE` symbols, `PER` from each lane, with the block's number and
/// its `size` bytes in `blocks` to `each`.
///
/// # Errors
///
/// Returns the stream's [`Error`] or the first of `each`.
fn records<const N: usize, const PER: usize, const STRIDE: usize>(
    widths: [u8; N],
    packed: &[u8],
    (blocks, size): (&mut [u8], usize),
    tables: &Tables,
    mut each: impl FnMut(usize, &[u8; STRIDE], &mut [u8]) -> Result<(), Error>,
) -> Result<(), Error> {
    let mut lanes = Schedule::new(widths, Stream::new(packed));
    let mut beside = wide::Wide::new(&widths, packed).filter(|_| side_by_side());
    let mut strip = [[0_u8; STRIDE]; STRIP];
    let mut first = 0;
    for out in blocks.chunks_mut(STRIP * size) {
        let count = out.len() / size;
        let filled = &mut strip[..count];
        match beside.as_mut() {
            Some(beside) => unsafe { beside.fill::<PER, STRIDE>(&tables.wide, filled) }?,
            None => lanes.fill::<PER, STRIDE>(&tables.models, filled)?,
        }
        for (offset, (record, block)) in filled.iter().zip(out.chunks_exact_mut(size)).enumerate() {
            each(first + offset, record, block)?;
        }
        first += count;
    }
    Ok(())
}

/// The entry reference `back` of block `index` names: `none` for 0, the
/// block `back` before it while there is one, before the first block the
/// dictionary's entry `back - index - 1`.
fn pick<'a, T>(
    index: usize,
    back: usize,
    history: &'a [T; HISTORY],
    dictionary: &'a [T],
    none: &'a T,
) -> &'a T {
    if back == 0 {
        none
    } else if back <= index {
        &history[(index - back) % HISTORY]
    } else {
        dictionary.get(back - index - 1).unwrap_or(none)
    }
}

/// `value`'s zigzag code, 0 -1 1 -2 2 ..., in two's complement.
const fn zigzag(value: u8) -> u8 {
    (value >> 1) ^ (value & 1).wrapping_neg()
}

/// `value`'s zigzag code at 16 bits.
const fn zigzag16(value: u16) -> u16 {
    (value >> 1) ^ (value & 1).wrapping_neg()
}

/// The low eight bits of `value` at the even positions of 16.
const fn spread(value: u16) -> u16 {
    let value = value & 0x00FF;
    let value = (value | value << 4) & 0x0F0F;
    let value = (value | value << 2) & 0x3333;
    (value | value << 1) & 0x5555
}

/// Two 4-bit symbols interleaved, the first on the even bits.
fn interleave(first: u8, second: u8) -> u8 {
    let both = spread(u16::from(first & 15)) | spread(u16::from(second & 15)) << 1;
    u8::try_from(both & 0xFF).unwrap_or(0)
}

/// Two 8-bit symbols interleaved, the first on the even bits.
fn interleave_wide(first: u8, second: u8) -> u16 {
    spread(u16::from(first)) | spread(u16::from(second)) << 1
}

/// The endpoint and index references of `record`: its first two symbols,
/// or with `paired` its first four, interleaved two by two. The endpoint
/// reference is the index reference moved by a zigzag delta.
fn references(record: &[u8], paired: bool) -> (usize, usize) {
    let (delta, index) = if paired {
        (
            interleave(record[0], record[1]),
            interleave(record[2], record[3]),
        )
    } else {
        (record[0], record[1])
    };
    (
        usize::from(index.wrapping_add(zigzag(delta))),
        usize::from(index),
    )
}

/// Each byte's even and odd bits as two zigzag-coded 4-bit residuals.
const NIBBLES: [[i16; 2]; 256] = nibble_table();

/// The residuals [`NIBBLES`] holds.
const fn nibble_table() -> [[i16; 2]; 256] {
    let mut table = [[0; 2]; 256];
    let mut byte: u8 = 0;
    loop {
        let mut half: usize = 0;
        while half < 2 {
            let mut value = 0_u8;
            let mut at: usize = 0;
            while at < 4 {
                value |= (byte >> (2 * at + half) & 1) << at;
                at += 1;
            }
            table[byte as usize][half] = zigzag(value).cast_signed() as i16;
            half += 1;
        }
        if byte == u8::MAX {
            break table;
        }
        byte += 1;
    }
}

/// `values` as one field, the first lowest, each cut to `width` bits,
/// below 64 with their bits in all: the field and its bits, as one write
/// takes it.
fn fields(values: impl Iterator<Item = u64>, width: u32) -> (u64, u32) {
    let mask = (1 << width.min(63)) - 1;
    values.fold((0, 0), |(field, at), value| {
        (field | (value & mask) << at, at + width)
    })
}

/// The 16 `values` as one field, pixel 0's lowest, each cut to `bits`
/// bits, at most 4, and those `anchors` sets to one fewer: the field and
/// its bits, as one write takes it.
fn index_field(values: impl Iterator<Item = u64>, bits: u32, anchors: u16) -> (u64, u32) {
    let mut field = 0;
    let mut at = 0;
    for (pixel, value) in values.enumerate().take(16) {
        let width = bits.min(4).saturating_sub(u32::from(anchors >> pixel & 1));
        field |= (value & ((1 << width) - 1)) << at;
        at += width;
    }
    (field, at)
}

/// A set of 16 indices of `bits` bits from its eight residual bytes,
/// two pixels each (odd bits first in the first six bytes, even bits
/// first in the last two), against the reference set `reference` of
/// `reference_bits` bits. Both are left-aligned to 16 bits before they
/// add; the sum is cut to `bits` bits, signed.
fn index_set(bytes: [u8; 8], bits: u8, reference: &[i16; 16], reference_bits: u8) -> [i16; 16] {
    let shift = 16 - u32::from(bits.clamp(1, 16));
    let reference_shift = (1..=16)
        .contains(&reference_bits)
        .then(|| 16 - u32::from(reference_bits));
    let mut set = [0_i16; 16];
    for (pair, &byte) in bytes.iter().enumerate() {
        let [even, odd] = NIBBLES[usize::from(byte)];
        let (first, second) = if pair < 6 { (odd, even) } else { (even, odd) };
        for (pixel, residual) in [(2 * pair, first), (2 * pair + 1, second)] {
            let mut sum = (residual.cast_unsigned()) << shift;
            if let Some(reference_shift) = reference_shift {
                sum = sum.wrapping_add(reference[pixel].cast_unsigned() << reference_shift);
            }
            set[pixel] = sum.cast_signed() >> shift;
        }
    }
    set
}

/// Writes a 128-bit block from its lowest bit up.
#[derive(Debug, Default)]
struct Bits {
    /// The bits written.
    value: u128,
    /// How many.
    at: u32,
}

impl Bits {
    /// Appends the low `count` bits of `value`.
    fn put(&mut self, value: u64, count: u32) {
        if count > 0 && self.at < 128 {
            let mask = if count >= 64 {
                u64::MAX
            } else {
                (1 << count) - 1
            };
            self.value |= u128::from(value & mask) << self.at;
        }
        self.at += count;
    }

    /// The block's bytes.
    const fn bytes(&self) -> [u8; 16] {
        self.value.to_le_bytes()
    }
}

/// BC7's anchor pixels: the second subset's of two subsets, by partition.
const ANCHORS_OF_TWO: [u8; 64] = [
    15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 2, 8, 2, 2, 8, 8, 15, 2, 8,
    2, 2, 8, 8, 2, 2, 15, 15, 6, 8, 2, 8, 15, 15, 2, 8, 2, 2, 2, 15, 15, 6, 6, 2, 6, 8, 15, 15, 2,
    2, 15, 15, 15, 15, 15, 2, 2, 15,
];

/// The pixels without their top index bit: pixel 0, and the anchors of
/// the other subsets of `subsets` subsets in partition `partition`.
fn anchors(subsets: u16, partition: usize) -> u16 {
    let partition = partition % 64;
    match subsets {
        2 => 1 | 1 << ANCHORS_OF_TWO[partition],
        3 => {
            1 | 1 << bc7::ANCHORS_OF_THREE[partition][0] | 1 << bc7::ANCHORS_OF_THREE[partition][1]
        }
        _ => 1,
    }
}

#[cfg(test)]
mod tests;
