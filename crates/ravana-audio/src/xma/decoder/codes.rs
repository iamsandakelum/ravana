//! A frame's bits, most significant first, and the prefix codes of its code
//! books, looked up eleven bits at a time, with a second level for codes
//! longer than that.

use std::sync::OnceLock;

use super::tables;

/// Bits a first-level lookup reads.
const FIRST_BITS: u32 = 11;

/// The flag of a first-level entry that names a second-level table.
const SECOND_LEVEL: u32 = 1 << 31;

/// The bias keeping an entry's symbol, some symbols being negative, above
/// zero.
const SYMBOL_BIAS: i32 = 128;

/// The low 24 bits of an entry: its biased symbol or where its second level
/// starts.
const ENTRY_VALUE: u32 = 0x00FF_FFFF;

/// The bits of a frame from the top bit of its first byte; past its data
/// every bit reads zero.
#[derive(Debug)]
pub(super) struct Bits<'a> {
    /// The frame's bytes.
    data: &'a [u8],
    /// The next bit.
    pub(super) position: usize,
    /// How many bits the frame holds.
    pub(super) end: usize,
}

impl<'a> Bits<'a> {
    /// The first `end` bits of `data`.
    pub(super) fn new(data: &'a [u8], end: usize) -> Self {
        Self {
            data,
            position: 0,
            end: end.min(data.len().saturating_mul(8)),
        }
    }

    /// The next 32 bits, left where they are.
    fn peek(&self) -> u32 {
        let byte = self.position / 8;
        let window = self
            .data
            .get(byte..byte + 8)
            .and_then(|bytes| <[u8; 8]>::try_from(bytes).ok())
            .map_or_else(|| self.tail(byte), u64::from_be_bytes);
        ((window << (self.position % 8)) >> 32) as u32
    }

    /// The eight bytes from `byte` on, zeros past the data.
    #[cold]
    fn tail(&self, byte: usize) -> u64 {
        let mut bytes = [0_u8; 8];
        let rest = self.data.get(byte..).unwrap_or_default();
        let count = rest.len().min(8);
        bytes[..count].copy_from_slice(&rest[..count]);
        u64::from_be_bytes(bytes)
    }

    /// The next `count` bits, at most 32, as a number.
    pub(super) fn read(&mut self, count: u32) -> u32 {
        if count == 0 {
            return 0;
        }
        let value = self.peek() >> (32 - count);
        self.position += count as usize;
        value
    }

    /// The next bit.
    pub(super) fn bit(&mut self) -> bool {
        self.read(1) != 0
    }

    /// The next `count` bits, at least 1, as a two's complement number.
    pub(super) fn signed(&mut self, count: u32) -> i32 {
        (self.read(count) << (32 - count)).cast_signed() >> (32 - count)
    }

    /// Steps over `count` bits.
    pub(super) const fn skip(&mut self, count: usize) {
        self.position += count;
    }

    /// Whether more bits were read than the frame holds.
    pub(super) const fn overread(&self) -> bool {
        self.position > self.end
    }

    /// A number coded in 8, 16, 24 or 31 bits after a prefix of up to three
    /// ones saying which.
    pub(super) fn large(&mut self) -> u32 {
        let mut count = 8;
        if self.bit() {
            count += 8;
            if self.bit() {
                count += 8;
                if self.bit() {
                    count += 7;
                }
            }
        }
        self.read(count)
    }
}

/// A code book: an entry for each first `FIRST_BITS` bits a code can start
/// with, giving its symbol and length, or naming a second-level table read
/// with the bits after them.
#[derive(Debug)]
pub(super) struct Book {
    /// The first-level entries: the length in the top byte and the biased
    /// symbol, or `SECOND_LEVEL`, the second level's bits from bit 24 and
    /// where it starts.
    first: Box<[u32; 1 << FIRST_BITS]>,
    /// The second-level tables, one after another.
    second: Vec<u32>,
}

/// A code, left-aligned in 32 bits, its length and its symbol.
type Code = (u64, u8, i32);

impl Book {
    /// The book of `pairs`, each a symbol and its code length in the order
    /// of the canonical codes, with `offset` added to each symbol.
    fn new(pairs: impl Iterator<Item = (u16, u8)>, offset: i32) -> Self {
        let mut next = 0_u64;
        let codes: Vec<Code> = pairs
            .map(|(symbol, length)| {
                let code = (next, length, i32::from(symbol) + offset);
                next += 1 << (32 - u32::from(length));
                code
            })
            .collect();
        let span = 1_u64 << (32 - FIRST_BITS);
        let mut first = Box::new([0; 1 << FIRST_BITS]);
        let mut second = Vec::new();
        for (index, entry) in (0_u64..).zip(first.iter_mut()) {
            let low = index * span;
            let inside: Vec<Code> = codes
                .iter()
                .copied()
                .filter(|&(code, length, _)| {
                    code < low + span && code + (1 << (32 - u32::from(length))) > low
                })
                .collect();
            *entry = match inside.as_slice() {
                [] => leaf(0, 32),
                &[(_, length, symbol)] if u32::from(length) <= FIRST_BITS => leaf(symbol, length),
                many => {
                    let start = u32::try_from(second.len()).unwrap_or(0);
                    let longest = many.iter().map(|code| u32::from(code.1)).max();
                    let extra =
                        longest.map_or(1, |longest| longest.saturating_sub(FIRST_BITS).max(1));
                    second.extend(table(many, low, extra));
                    SECOND_LEVEL | (extra << 24) | start
                }
            };
        }
        Self { first, second }
    }

    /// Reads one symbol.
    pub(super) fn read(&self, bits: &mut Bits<'_>) -> i32 {
        let window = bits.peek();
        let mut entry = self.first[(window >> (32 - FIRST_BITS)) as usize];
        if entry & SECOND_LEVEL != 0 {
            let extra = (entry >> 24) & 0x7F;
            let index = ((window << FIRST_BITS) >> (32 - extra)) as usize;
            entry = self
                .second
                .get((entry & ENTRY_VALUE) as usize + index)
                .copied()
                .unwrap_or(0);
        }
        bits.skip((entry >> 24) as usize);
        (entry & ENTRY_VALUE).cast_signed() - SYMBOL_BIAS
    }
}

/// The entry of `symbol`, coded in `length` bits.
fn leaf(symbol: i32, length: u8) -> u32 {
    (u32::from(length) << 24) | ((symbol + SYMBOL_BIAS).cast_unsigned() & ENTRY_VALUE)
}

/// The second-level table, read with `extra` bits after the first level's,
/// of the codes `inside` that start with the first-level bits of `low`.
fn table(inside: &[Code], low: u64, extra: u32) -> Vec<u32> {
    let shift = 32 - FIRST_BITS - extra;
    (0..1_u64 << extra)
        .map(|index| {
            let at = low + (index << shift);
            inside
                .iter()
                .rev()
                .find(|&&(code, _, _)| code <= at)
                .map_or(leaf(0, 32), |&(_, length, symbol)| leaf(symbol, length))
        })
        .collect()
}

/// The code books of the frames.
#[derive(Debug)]
pub(super) struct Books {
    /// Differences between scale factors.
    pub(super) scales: Book,
    /// Runs and levels of changes to resampled scale factors.
    pub(super) scale_runs: Book,
    /// Run-level coded coefficients, by the book a subframe picks.
    pub(super) coefficients: [Book; 2],
    /// Four coefficients at once.
    pub(super) quads: Book,
    /// Two coefficients at once.
    pub(super) pairs: Book,
    /// One coefficient.
    pub(super) singles: Book,
}

/// The code books, built once.
pub(super) fn books() -> &'static Books {
    static BOOKS: OnceLock<Books> = OnceLock::new();
    BOOKS.get_or_init(|| Books {
        scales: Book::new(tables::SCALE_CODES.iter().copied(), -60),
        scale_runs: Book::new(tables::SCALE_RUN_CODES.iter().copied(), 0),
        coefficients: [
            Book::new(tables::COEFFICIENT_CODES_0.iter().copied(), 0),
            Book::new(tables::COEFFICIENT_CODES_1.iter().copied(), 0),
        ],
        quads: Book::new(tables::QUAD_CODES.iter().copied(), -1),
        pairs: Book::new(tables::PAIR_CODES.iter().copied(), -1),
        singles: Book::new(tables::SINGLE_CODES.iter().copied(), 0),
    })
}
