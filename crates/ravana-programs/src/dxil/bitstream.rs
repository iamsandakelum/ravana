//! LLVM's bitstream: bits packed into little-endian 32-bit words, with
//! variable-width numbers, nested blocks that state their length, and
//! records. Every record is written unabbreviated, which every reader takes.

/// The abbreviation id that ends a block.
const END_BLOCK: u64 = 0;

/// The abbreviation id that starts a nested block.
const ENTER_SUBBLOCK: u64 = 1;

/// The abbreviation id of a record written in full.
const UNABBREVIATED: u64 = 3;

/// The abbreviation width at the top level.
const TOP_WIDTH: u32 = 2;

/// A bitstream being written.
#[derive(Debug, Default)]
pub(crate) struct Bitstream {
    /// The words written so far.
    words: Vec<u32>,
    /// Bits not yet making up a word, lowest first.
    pending: u64,
    /// How many bits `pending` holds.
    filled: u32,
    /// Per open block: its abbreviation width and the index of its length
    /// word.
    blocks: Vec<(u32, usize)>,
}

impl Bitstream {
    /// A stream starting with the four bytes `magic`.
    pub(crate) fn new(magic: [u8; 4]) -> Self {
        Self {
            words: vec![u32::from_le_bytes(magic)],
            ..Self::default()
        }
    }

    /// The abbreviation width of the innermost open block.
    fn width(&self) -> u32 {
        self.blocks.last().map_or(TOP_WIDTH, |&(width, _)| width)
    }

    /// Writes the low `width` bits of `value`; `width` is at most 32.
    fn fixed(&mut self, value: u64, width: u32) {
        self.pending |= (value & ((1 << width) - 1)) << self.filled;
        self.filled += width;
        if self.filled >= 32 {
            let bytes = self.pending.to_le_bytes();
            self.words
                .push(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]));
            self.pending >>= 32;
            self.filled -= 32;
        }
    }

    /// Writes `value` in chunks of `width - 1` bits, each but the last with
    /// its top bit set.
    fn vbr(&mut self, mut value: u64, width: u32) {
        let limit = 1 << (width - 1);
        while value >= limit {
            self.fixed((value & (limit - 1)) | limit, width);
            value >>= width - 1;
        }
        self.fixed(value, width);
    }

    /// Pads with zero bits to the next word.
    fn align(&mut self) {
        if self.filled > 0 {
            let rest = 32 - self.filled;
            self.fixed(0, rest);
        }
    }

    /// Opens block `id` whose abbreviations are `width` bits wide.
    pub(crate) fn enter(&mut self, id: u64, width: u32) {
        self.fixed(ENTER_SUBBLOCK, self.width());
        self.vbr(id, 8);
        self.vbr(u64::from(width), 4);
        self.align();
        self.words.push(0);
        let length = self.words.len() - 1;
        self.blocks.push((width, length));
    }

    /// Closes the innermost block, filling in its length.
    pub(crate) fn exit(&mut self) {
        self.fixed(END_BLOCK, self.width());
        self.align();
        if let Some((_, length)) = self.blocks.pop() {
            let words = self.words.len() - length - 1;
            if let Some(slot) = self.words.get_mut(length) {
                *slot = u32::try_from(words).unwrap_or(u32::MAX);
            }
        }
    }

    /// Writes record `code` with `operands`.
    pub(crate) fn record(&mut self, code: u64, operands: &[u64]) {
        self.fixed(UNABBREVIATED, self.width());
        self.vbr(code, 6);
        self.vbr(operands.len() as u64, 6);
        for &operand in operands {
            self.vbr(operand, 6);
        }
    }

    /// The stream's bytes, its blocks closed.
    pub(crate) fn finish(mut self) -> Vec<u8> {
        while !self.blocks.is_empty() {
            self.exit();
        }
        self.align();
        self.words
            .iter()
            .flat_map(|word| word.to_le_bytes())
            .collect()
    }
}

/// `value` as LLVM writes signed numbers: magnitude shifted left, sign in
/// the lowest bit.
pub(crate) const fn signed(value: i64) -> u64 {
    if value < 0 {
        (value.unsigned_abs() << 1) | 1
    } else {
        value.unsigned_abs() << 1
    }
}

/// The characters of `text` as record operands.
pub(crate) fn characters(text: &str) -> Vec<u64> {
    text.bytes().map(u64::from).collect()
}

#[cfg(test)]
mod tests {
    use super::{Bitstream, signed};

    /// Fixed fields pack lowest bit first across word boundaries.
    #[test]
    fn packs_bits() {
        let mut stream = Bitstream::new(*b"BC\xC0\xDE");
        stream.fixed(0b101, 3);
        stream.fixed(0x1FFF_FFFF, 29);
        stream.fixed(0b11, 2);
        let bytes = stream.finish();
        assert_eq!(&bytes[..4], b"BC\xC0\xDE");
        assert_eq!(
            u32::from_le_bytes(bytes[4..8].try_into().unwrap()),
            0xFFFF_FFFD
        );
        assert_eq!(u32::from_le_bytes(bytes[8..12].try_into().unwrap()), 0b11);
    }

    /// Variable-width numbers continue in chunks.
    #[test]
    fn writes_vbr() {
        let mut stream = Bitstream::new([0; 4]);
        stream.vbr(5, 6);
        stream.vbr(100, 6);
        let bytes = stream.finish();
        let word = u32::from_le_bytes(bytes[4..8].try_into().unwrap());
        assert_eq!(word & 0x3F, 5);
        assert_eq!((word >> 6) & 0x3F, 0b10_0100);
        assert_eq!((word >> 12) & 0x3F, 0b00_0011);
    }

    /// Blocks state their length in words.
    #[test]
    fn measures_blocks() {
        let mut stream = Bitstream::new([0; 4]);
        stream.enter(8, 3);
        stream.record(1, &[1]);
        stream.exit();
        let bytes = stream.finish();
        let words: Vec<u32> = bytes
            .chunks(4)
            .map(|chunk| u32::from_le_bytes(chunk.try_into().unwrap()))
            .collect();
        assert_eq!(words.len(), 4);
        assert_eq!(words[2], 1);
        assert_eq!(signed(-3), 7);
        assert_eq!(signed(2), 4);
    }
}
