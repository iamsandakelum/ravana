//! Tests of BCPack unpacking against streams packed here, with tables of
//! uniform models, rank tables that pass residuals through and
//! dictionaries chosen by each test.

use std::collections::VecDeque;

use super::lanes::{Schedule, Source, Stream};
use super::tables::TABLES_BYTES;
use super::wide::Wide;
use super::{Error, Packing, Tables, bc6, bc7, plain, unpack};

/// The state a lane's rANS starts and ends a fragment at.
const LOW: u32 = 1 << 24;

/// Where the BC4 dictionary starts in the table file.
const BC4_DICTIONARY: usize = 128 * 9 * 2 + 704 + 1024 + 255 * 22 + 255 * 40;

/// Where the BC7 dictionary starts in the table file.
const BC7_DICTIONARY: usize = BC4_DICTIONARY + 255 * 18 + 255 * 36 + 255 * 58;

/// BC1 codes of the positions along the line.
const BC1_CODES: [u64; 4] = [0, 2, 3, 1];

/// BC4 codes of the positions along the line.
const BC4_CODES: [u64; 8] = [0, 2, 3, 4, 5, 6, 7, 1];

/// The zigzag code of `value`.
fn zigzag(value: i32) -> u32 {
    if value >= 0 {
        value.unsigned_abs() * 2
    } else {
        value.unsigned_abs() * 2 - 1
    }
}

/// The zigzag code of `value` as a lane symbol.
fn symbol(value: i32) -> u8 {
    u8::try_from(zigzag(value)).unwrap()
}

/// A table file of uniform models, rank tables that pass residuals
/// through, `controls` as (code, word) and zero dictionaries.
fn table_bytes(controls: &[(usize, u16)]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(TABLES_BYTES);
    for model in 0..128_u32 {
        let group = model / 16;
        for bucket in 0..9 {
            let frequency: u16 = if bucket < group + 2 {
                1 << (15 - group)
            } else {
                0
            };
            bytes.extend(frequency.to_le_bytes());
        }
    }
    let pairs: Vec<u8> = (0..64_u8)
        .map(|value| (value & 7) | (value >> 3 & 7) << 4)
        .collect();
    bytes.extend(0..=255_u8);
    bytes.extend(&pairs);
    bytes.extend(0..=255_u8);
    bytes.extend(&pairs);
    bytes.extend(&pairs);
    let mut words = [0_u16; 512];
    for &(code, word) in controls {
        words[code] = word;
    }
    bytes.extend(words.iter().flat_map(|word| word.to_le_bytes()));
    bytes.resize(TABLES_BYTES, 0);
    bytes
}

/// One fragment carrying `symbols` with the uniform model of a lane of
/// `width`: rANS from 2^24 back to it, encoded last symbol first.
fn fragment(width: u8, symbols: &[u8]) -> Vec<u8> {
    let unit = 1_u32 << (15 - u32::from(width));
    let mut state = LOW;
    let mut payload = Vec::new();
    for &code in symbols.iter().rev() {
        let (frequency, start) = if code == 0 {
            (unit - 1, 1)
        } else {
            (unit, u32::from(code) * unit)
        };
        while state >= frequency << 16 {
            payload.push(u8::try_from(state & 0xFF).unwrap());
            state >>= 8;
        }
        state = ((state / frequency) << 16) + state % frequency + start;
    }
    payload.extend(state.to_le_bytes());
    payload.reverse();
    let length = payload.len();
    let mut out = if length > 256 {
        let rest = u16::try_from(length - 257).unwrap().to_le_bytes();
        vec![0x20, rest[0], rest[1]]
    } else {
        vec![0, u8::try_from(length - 1).unwrap()]
    };
    out.extend(payload);
    out
}

/// Each lane's bytes, handed out as the schedule asks and recorded in the
/// order taken.
#[derive(Debug)]
struct Queues {
    /// What each lane has left.
    lanes: Vec<VecDeque<u8>>,
    /// The bytes taken, in order: the packed stream.
    order: Vec<u8>,
}

impl Source for Queues {
    /// Lane `lane`'s next byte, recorded.
    fn next(&mut self, lane: usize) -> Option<u8> {
        let byte = self.lanes[lane].pop_front()?;
        self.order.push(byte);
        Some(byte)
    }
}

/// Packs `records` for lanes of `widths`, `PER` symbols a lane a block:
/// each lane one fragment, then a filler that leaves it parked with a byte
/// in hand. Checks that the lanes give the records back from the queues
/// and from the stream.
fn pack<const N: usize, const PER: usize, const STRIDE: usize>(
    widths: [u8; N],
    records: &[[u8; STRIDE]],
    tables: &Tables,
) -> Vec<u8> {
    let lanes = widths
        .iter()
        .enumerate()
        .map(|(lane, &width)| {
            let symbols: Vec<u8> = records
                .iter()
                .flat_map(|record| record[lane * PER..(lane + 1) * PER].iter().copied())
                .collect();
            let mut bytes = fragment(width, &symbols);
            bytes.extend([0, 1, 0, 0]);
            VecDeque::from(bytes)
        })
        .collect();
    let queues = Queues {
        lanes,
        order: Vec::new(),
    };
    let mut schedule = Schedule::new(widths, queues);
    let mut back = vec![[0_u8; STRIDE]; records.len()];
    schedule
        .fill::<PER, STRIDE>(&tables.models, &mut back)
        .unwrap();
    assert_eq!(back, records);
    let order = schedule.into_source().order;
    let mut again = vec![[0_u8; STRIDE]; records.len()];
    Schedule::new(widths, Stream::new(&order))
        .fill::<PER, STRIDE>(&tables.models, &mut again)
        .unwrap();
    assert_eq!(again, records);
    order
}

/// The 16 bytes of the bit fields `fields` as (value, bits), lowest first.
fn block(fields: &[(u64, u32)]) -> [u8; 16] {
    let (value, at) = fields
        .iter()
        .fold((0_u128, 0), |(value, at), &(field, bits)| {
            (
                value | u128::from(field & ((1 << bits) - 1)) << at,
                at + bits,
            )
        });
    assert_eq!(at, 128);
    value.to_le_bytes()
}

/// Two 4-bit zigzag codes in one residual byte, `even`'s on the even bits.
fn nibble_pair(even: i32, odd: i32) -> u8 {
    let spread = |code: u32| (0..4).fold(0, |out, bit| out | (code >> bit & 1) << (2 * bit));
    u8::try_from(spread(zigzag(even)) | spread(zigzag(odd)) << 1).unwrap()
}

/// The eight residual bytes of an index set whose pixel `p` is
/// `index(p)`, below 16, built on zero: pixel `2k` on the odd bits of byte
/// `k` in the first six, on the even bits after.
fn index_bytes(index: impl Fn(u64) -> u64) -> [u8; 8] {
    let residual = |pixel: u64| {
        let value = i32::try_from(index(pixel)).unwrap();
        if value >= 8 { value - 16 } else { value }
    };
    std::array::from_fn(|pair| {
        let pixel = u64::try_from(2 * pair).unwrap();
        let (first, second) = (residual(pixel), residual(pixel + 1));
        if pair < 6 {
            nibble_pair(second, first)
        } else {
            nibble_pair(first, second)
        }
    })
}

/// The eight pair symbols of three-bit positions `index(p)`.
fn pair_symbols(index: impl Fn(u64) -> u64) -> [u8; 8] {
    std::array::from_fn(|pair| {
        let pixel = u64::try_from(2 * pair).unwrap();
        u8::try_from(index(pixel) | index(pixel + 1) << 3).unwrap()
    })
}

/// The four quad symbols of two-bit positions `index(p)`.
fn quad_symbols(index: impl Fn(u64) -> u64) -> [u8; 4] {
    [0_u64, 2, 8, 10].map(|first| {
        let pixels = [first, first + 1, first + 4, first + 5];
        let symbol = pixels
            .iter()
            .zip(0..)
            .fold(0, |symbol, (&pixel, at)| symbol | index(pixel) << (2 * at));
        u8::try_from(symbol).unwrap()
    })
}

/// A BC4 block of endpoints `first` and `second`, as kept, and positions
/// `index(p)`.
fn bc4_block(first: u8, second: u8, index: impl Fn(u64) -> u64) -> [u8; 8] {
    let codes = (0..16_u64).fold(0, |codes, pixel| {
        codes | BC4_CODES[usize::try_from(index(pixel)).unwrap()] << (16 + 3 * pixel)
    });
    (u64::from(first ^ 0x80) | u64::from(second ^ 0x80) << 8 | codes).to_le_bytes()
}

/// A BC1 block of 5-6-5 endpoints `first` and `second` and positions
/// `index(p)`.
fn bc1_block(first: [u64; 3], second: [u64; 3], index: impl Fn(u64) -> u64) -> [u8; 8] {
    let colour = |[red, green, blue]: [u64; 3]| red << 11 | green << 5 | blue;
    let codes = (0..16_u64).fold(0, |codes, pixel| {
        codes | BC1_CODES[usize::try_from(index(pixel)).unwrap()] << (32 + 2 * pixel)
    });
    (colour(first) | colour(second) << 16 | codes).to_le_bytes()
}

/// Hundreds of BC4 blocks: each lane's payload takes two length bytes,
/// and the records fill a strip at a time.
#[test]
fn long_streams_unpack_in_strips() {
    let tables = Tables::parse(&table_bytes(&[])).unwrap();
    let first = |block: u64| i32::try_from(block % 200).unwrap() - 100;
    let second = |block: u64| i32::try_from(block * 7 % 256).unwrap() - 128;
    let index = |block: u64| move |pixel: u64| (block + 3 * pixel) % 8;
    let records: Vec<[u8; 12]> = (0..400)
        .map(|block| {
            let mut record = [0; 12];
            record[2] = symbol(first(block));
            record[3] = symbol(second(block));
            record[4..].copy_from_slice(&pair_symbols(index(block)));
            record
        })
        .collect();
    let packed = pack::<12, 1, 12>(plain::BC4_LANES, &records, &tables);
    let mut blocks = vec![0_u8; 400 * 8];
    unpack(Packing::Bc4, &packed, &mut blocks, &tables).unwrap();
    let endpoint = |value: i32| u8::try_from(value.rem_euclid(256)).unwrap();
    for (block, out) in (0..).zip(blocks.as_chunks::<8>().0) {
        let expected = bc4_block(
            endpoint(first(block)),
            endpoint(second(block)),
            index(block),
        );
        assert_eq!(*out, expected);
    }
}

/// BC4 blocks build on the blocks they name: endpoints add modulo 256,
/// indices modulo 8.
#[test]
fn bc4_blocks_build_on_earlier_blocks() {
    let tables = Tables::parse(&table_bytes(&[])).unwrap();
    let mut first = [0, 0, symbol(10), symbol(-3), 0, 0, 0, 0, 0, 0, 0, 0];
    first[4..].copy_from_slice(&pair_symbols(|pixel| pixel % 8));
    let mut second = [0, 1, symbol(1), symbol(1), 0, 0, 0, 0, 0, 0, 0, 0];
    second[4..].copy_from_slice(&pair_symbols(|_| 1));
    let packed = pack::<12, 1, 12>(plain::BC4_LANES, &[first, second], &tables);
    let mut blocks = [0_u8; 16];
    unpack(Packing::Bc4, &packed, &mut blocks, &tables).unwrap();
    assert_eq!(blocks[..8], bc4_block(10, 253, |pixel| pixel % 8));
    assert_eq!(blocks[8..], bc4_block(11, 254, |pixel| (pixel + 1) % 8));
}

/// A reference past the first block names an entry of the dictionary.
#[test]
fn early_references_name_the_dictionary() {
    let mut bytes = table_bytes(&[]);
    let entry = BC4_DICTIONARY + 18;
    bytes[entry..entry + 2].copy_from_slice(&[100, 200]);
    for pixel in 0..16 {
        bytes[entry + 2 + pixel] = u8::try_from((15 - pixel) % 8).unwrap();
    }
    let tables = Tables::parse(&bytes).unwrap();
    let record = [0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    let packed = pack::<12, 1, 12>(plain::BC4_LANES, &[record], &tables);
    let mut blocks = [0_u8; 8];
    unpack(Packing::Bc4, &packed, &mut blocks, &tables).unwrap();
    assert_eq!(blocks, bc4_block(100, 200, |pixel| (15 - pixel) % 8));
}

/// A BC1 block: 5-6-5 endpoints wrapping at their widths, and one symbol
/// per 2x2 quad of positions.
#[test]
fn bc1_blocks() {
    let tables = Tables::parse(&table_bytes(&[])).unwrap();
    let mut record = [0_u8; 12];
    record[2..8].copy_from_slice(&[-12, 30, 10, 5, 6, 7].map(symbol));
    record[8..].copy_from_slice(&quad_symbols(|pixel| pixel % 4));
    let packed = pack::<12, 1, 12>(plain::BC1_LANES, &[record], &tables);
    let mut blocks = [0_u8; 8];
    unpack(Packing::Bc1, &packed, &mut blocks, &tables).unwrap();
    assert_eq!(
        blocks,
        bc1_block([20, 30, 10], [5, 6, 7], |pixel| pixel % 4)
    );
}

/// A BC3 block: the alpha half from its endpoints and pairs, the colour
/// half from endpoints a channel's two to a lane and quads.
#[test]
fn bc3_blocks() {
    let tables = Tables::parse(&table_bytes(&[])).unwrap();
    let mut record = [0_u8; 24];
    record[4..6].copy_from_slice(&[symbol(100), symbol(-100)]);
    record[6..14].copy_from_slice(&pair_symbols(|pixel| pixel / 2));
    record[14..20].copy_from_slice(&[3, -4, 30, -31, 15, 0].map(symbol));
    record[20..].copy_from_slice(&quad_symbols(|pixel| 3 - pixel % 4));
    let packed = pack::<12, 2, 24>(plain::BC3_LANES, &[record], &tables);
    let mut blocks = [0_u8; 16];
    unpack(Packing::Bc3, &packed, &mut blocks, &tables).unwrap();
    assert_eq!(blocks[..8], bc4_block(100, 156, |pixel| pixel / 2));
    let colour = bc1_block([3, 30, 15], [28, 33, 0], |pixel| 3 - pixel % 4);
    assert_eq!(blocks[8..], colour);
}

/// A BC5 block: red's endpoints and pairs, then green's.
#[test]
fn bc5_blocks() {
    let tables = Tables::parse(&table_bytes(&[])).unwrap();
    let mut record = [0_u8; 24];
    record[4..8].copy_from_slice(&[10, -20, 30, -40].map(symbol));
    record[8..16].copy_from_slice(&pair_symbols(|pixel| pixel % 8));
    record[16..].copy_from_slice(&pair_symbols(|pixel| 7 - pixel % 8));
    let packed = pack::<12, 2, 24>(plain::BC5_LANES, &[record], &tables);
    let mut blocks = [0_u8; 16];
    unpack(Packing::Bc5, &packed, &mut blocks, &tables).unwrap();
    assert_eq!(blocks[..8], bc4_block(10, 236, |pixel| pixel % 8));
    assert_eq!(blocks[8..], bc4_block(30, 216, |pixel| 7 - pixel % 8));
}

/// A BC7 mode 6 block: red keeps the p-bit as its lowest bit, which goes
/// after the endpoints, and pixel 0's index loses its top bit.
#[test]
fn bc7_mode_6_blocks() {
    let tables = Tables::parse(&table_bytes(&[(5, 6 | 1 << 6)])).unwrap();
    let mut record = [0_u8; 32];
    record[4..12].copy_from_slice(&[-127, 66, 16, 32, 48, 64, 127, 0].map(symbol));
    record[22..30].copy_from_slice(&index_bytes(|pixel| pixel));
    record[30] = 5;
    let packed = pack::<16, 2, 32>(bc7::LANES, &[record], &tables);
    let mut blocks = [0_u8; 16];
    unpack(Packing::Bc7, &packed, &mut blocks, &tables).unwrap();
    let mut fields = vec![(1 << 6, 7), (0x40, 7), (0x21, 7)];
    fields.extend([0x10, 0x20, 0x30, 0x40, 0x7F, 0].map(|value| (value, 7)));
    fields.extend([(1, 1), (0, 1), (0, 3)]);
    fields.extend((1..16).map(|pixel| (pixel, 4)));
    assert_eq!(blocks, block(&fields));
}

/// A BC7 mode 5 block with alpha swapped into red: the rows keep red at
/// alpha's precision and write it in alpha's place, and the colour indices
/// come before the alpha ones.
#[test]
fn bc7_mode_5_blocks_rotate() {
    let tables = Tables::parse(&table_bytes(&[(7, 5 | 1 << 3 | 1 << 6)])).unwrap();
    let mut record = [0_u8; 32];
    record[4..12].copy_from_slice(&[-56, 17, 5, 6, 7, 8, 100, 101].map(symbol));
    let alpha = index_bytes(|pixel| pixel / 4);
    record[12..18].copy_from_slice(&alpha[..6]);
    record[20..22].copy_from_slice(&alpha[6..]);
    record[22..30].copy_from_slice(&index_bytes(|pixel| pixel % 4));
    record[30] = 7;
    let packed = pack::<16, 2, 32>(bc7::LANES, &[record], &tables);
    let mut blocks = [0_u8; 16];
    unpack(Packing::Bc7, &packed, &mut blocks, &tables).unwrap();
    let mut fields = vec![(1 << 5, 6), (1, 2)];
    fields.extend([100, 101, 5, 6, 7, 8].map(|value| (value, 7)));
    fields.extend([(200, 8), (17, 8), (0, 1)]);
    fields.extend((1..16).map(|pixel| (pixel % 4, 2)));
    fields.push((0, 1));
    fields.extend((1..16).map(|pixel| (pixel / 4, 2)));
    assert_eq!(blocks, block(&fields));
}

/// BC7 dictionary entries read their index words from right after their
/// index bits: a block copying entry 0 gets the first word as pixel 0.
#[test]
fn bc7_dictionary_indices_start_after_their_bits() {
    let word = 6_u16 | 1 << 6;
    let mut bytes = table_bytes(&[(5, word)]);
    let entry = BC7_DICTIONARY;
    bytes[entry..entry + 2].copy_from_slice(&word.to_le_bytes());
    bytes[entry + 50] = 4;
    for pixel in 0..16 {
        bytes[entry + 52 + 2 * pixel] = u8::try_from(pixel % 8).unwrap();
    }
    let tables = Tables::parse(&bytes).unwrap();
    let mut record = [0_u8; 32];
    record[2] = 1;
    record[30] = 5;
    let packed = pack::<16, 2, 32>(bc7::LANES, &[record], &tables);
    let mut blocks = [0_u8; 16];
    unpack(Packing::Bc7, &packed, &mut blocks, &tables).unwrap();
    let mut fields = vec![(1 << 6, 7)];
    fields.extend([0; 8].map(|value| (value, 7)));
    fields.extend([(0, 1), (0, 1), (0, 3)]);
    fields.extend((1..16).map(|pixel| (pixel % 8, 4)));
    assert_eq!(blocks, block(&fields));
}

/// A BC6H mode 11 block: endpoints at ten bits, kept left-aligned with the
/// top bit flipped, and indices kept centred on 0.
#[test]
fn bc6_mode_11_blocks() {
    let tables = Tables::parse(&table_bytes(&[])).unwrap();
    let fields: [u16; 6] = [0x123, 0x0F0, 0x3FF, 0x001, 0x200, 0x155];
    let indices: [u64; 16] = [5, 0, 15, 8, 7, 9, 1, 14, 3, 12, 6, 10, 2, 13, 4, 11];
    let gather = |code: u32| (0..8).fold(0, |out, bit| out | (code >> (2 * bit) & 1) << bit);
    let mut record = [0_u8; 32];
    for (at, &field) in fields.iter().enumerate() {
        let code = zigzag((i32::from(field ^ 0x200) + 512) % 1024 - 512);
        record[4 + 2 * at] = u8::try_from(gather(code)).unwrap();
        record[5 + 2 * at] = u8::try_from(gather(code >> 1)).unwrap();
    }
    let centred = |pixel: u64| (indices[usize::try_from(pixel).unwrap()] + 8) % 16;
    record[22..30].copy_from_slice(&index_bytes(centred));
    record[30] = 10;
    let packed = pack::<16, 2, 32>(bc6::LANES, &[record], &tables);
    let mut blocks = [0_u8; 16];
    unpack(Packing::Bc6, &packed, &mut blocks, &tables).unwrap();
    let mut expected = vec![(3, 5)];
    expected.extend(fields.map(|field| (u64::from(field), 10)));
    expected.push((indices[0], 3));
    expected.extend(indices[1..].iter().map(|&index| (index, 4)));
    assert_eq!(blocks, block(&expected));
}

/// Streams that end early, destinations of part blocks, control codes the
/// tables leave unused and BC6H modes that do not exist are refused.
#[test]
fn refuses_what_does_not_unpack() {
    let tables = Tables::parse(&table_bytes(&[])).unwrap();
    let records = [[0, 0, 2, 2, 0, 0, 0, 0, 0, 0, 0, 0]; 2];
    let packed = pack::<12, 1, 12>(plain::BC4_LANES, &records, &tables);
    let refusal = |packed: &[u8], blocks: &mut [u8]| unpack(Packing::Bc4, packed, blocks, &tables);
    assert_eq!(refusal(&packed, &mut [0; 24]), Err(Error::Stream));
    assert_eq!(refusal(&packed[..10], &mut [0; 16]), Err(Error::Stream));
    assert_eq!(refusal(&packed, &mut [0; 12]), Err(Error::Blocks));
    assert_eq!(refusal(&packed, &mut []), Err(Error::Blocks));
    let mut record = [0_u8; 32];
    record[30] = 9;
    let packed = pack::<16, 2, 32>(bc7::LANES, &[record], &tables);
    let control = unpack(Packing::Bc7, &packed, &mut [0; 16], &tables);
    assert_eq!(control, Err(Error::Control));
    record[30] = 14;
    let packed = pack::<16, 2, 32>(bc6::LANES, &[record], &tables);
    let mode = unpack(Packing::Bc6, &packed, &mut [0; 16], &tables);
    assert_eq!(mode, Err(Error::Mode));
}

/// Table files of the wrong size, or with a model whose bucket is empty or
/// whose frequencies do not tile its slots, are refused.
#[test]
fn refuses_tables_that_do_not_read() {
    assert!(Tables::parse(&[0; 16]).is_err());
    let mut untiled = table_bytes(&[]);
    untiled[0] = 1;
    assert!(Tables::parse(&untiled).is_err());
    let mut empty = table_bytes(&[]);
    empty[..2].copy_from_slice(&[0, 0]);
    assert!(Tables::parse(&empty).is_err());
}

/// BC numbers name the formats BCPack packs, BC2 none.
#[test]
fn formats_by_number() {
    assert_eq!(Packing::from_number(7), Some(Packing::Bc7));
    assert_eq!(Packing::from_number(2), None);
    assert_eq!(Packing::from_number(1).map(Packing::block_bytes), Some(8));
    assert_eq!(Packing::from_number(6).map(Packing::block_bytes), Some(16));
}

/// Not a check: how fast streams unpack, `cargo test --release -p
/// ravana-formats -- --ignored --nocapture unpacking_speed`. A stream of
/// 65,536 BC4 blocks and one of 16,384 BC7 mode 6 blocks, as many as one
/// fragment a lane holds, packed here with uniform models, each unpacked
/// 25 times: the median megabytes of blocks a second and nanoseconds a
/// block.
#[test]
#[ignore = "a bench: run with --ignored --nocapture, in release"]
#[expect(clippy::print_stdout, reason = "a bench tells its figures")]
fn unpacking_speed() {
    const BLOCKS: u64 = 65_536;
    const BC7_BLOCKS: u64 = 16_384;
    const RUNS: usize = 25;
    let timed = |name: &str, (packing, count): (Packing, u64), packed: &[u8], tables: &Tables| {
        let bytes = usize::try_from(count).unwrap() * packing.block_bytes();
        let mut blocks = vec![0_u8; bytes];
        let mut taken: Vec<f64> = (0..RUNS)
            .map(|_| {
                let began = std::time::Instant::now();
                unpack(packing, packed, &mut blocks, tables).unwrap();
                began.elapsed().as_secs_f64()
            })
            .collect();
        taken.sort_by(f64::total_cmp);
        let median = taken[RUNS / 2];
        #[expect(clippy::cast_precision_loss, reason = "a bench's figures")]
        let (megabytes, nanos) = (bytes as f64 / median / 1e6, median * 1e9 / count as f64);
        println!(
            "{name}: {megabytes:.0} MB/s of blocks, {nanos:.0} ns a block, from {} packed bytes",
            packed.len()
        );
    };
    let tables = Tables::parse(&table_bytes(&[])).unwrap();
    let records: Vec<[u8; 12]> = (0..BLOCKS)
        .map(|block| {
            let mut record = [0; 12];
            record[2] = symbol(i32::try_from(block % 200).unwrap() - 100);
            record[3] = symbol(i32::try_from(block * 7 % 256).unwrap() - 128);
            record[4..].copy_from_slice(&pair_symbols(|pixel| (block + 3 * pixel) % 8));
            record
        })
        .collect();
    let packed = pack::<12, 1, 12>(plain::BC4_LANES, &records, &tables);
    timed("BC4", (Packing::Bc4, BLOCKS), &packed, &tables);
    let tables = Tables::parse(&table_bytes(&[(5, 6 | 1 << 6)])).unwrap();
    let records: Vec<[u8; 32]> = (0..BC7_BLOCKS)
        .map(|block| {
            let mut record = [0_u8; 32];
            let shift = i32::try_from(block % 64).unwrap();
            record[4..12]
                .copy_from_slice(&[-127 + shift, 66, 16, 32, 48, 64, 127 - shift, 0].map(symbol));
            record[22..30].copy_from_slice(&index_bytes(|pixel| (pixel + block) % 16));
            record[30] = 5;
            record
        })
        .collect();
    let packed = pack::<16, 2, 32>(bc7::LANES, &records, &tables);
    timed("BC7", (Packing::Bc7, BC7_BLOCKS), &packed, &tables);
}

/// A generator of numbers for the tests that are not cases by hand:
/// xorshift, from a seed of the test's.
struct Draws(u64);

impl Draws {
    /// The next number.
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    /// A number below `bound`.
    fn below(&mut self, bound: u64) -> u64 {
        self.next() % bound.max(1)
    }
}

/// Tables whose models have frequencies drawn from `draws`, each tiling
/// its slots, the rest as [`table_bytes`] makes them.
fn drawn_tables(draws: &mut Draws) -> Tables {
    let mut bytes = table_bytes(&[]);
    for model in 0..128_usize {
        let used = model / 16 + 2;
        let mut frequencies = [0_u64; 9];
        let mut taken = 0;
        for (bucket, frequency) in frequencies.iter_mut().enumerate().take(used).skip(1) {
            *frequency = 1 + draws.below(256);
            taken += *frequency << (bucket - 1);
        }
        frequencies[0] = 65_536 - taken;
        for (bucket, frequency) in frequencies.iter().enumerate() {
            let at = (model * 9 + bucket) * 2;
            let word = u16::try_from(*frequency).unwrap();
            bytes[at..at + 2].copy_from_slice(&word.to_le_bytes());
        }
    }
    Tables::parse(&bytes).unwrap()
}

/// The records lanes of `widths` fill from `stream` with `tables`, `PER`
/// symbols a lane a block, in strips of `strips` blocks, lane by lane and
/// side by side: each way's records and whether each strip filled.
fn both_ways<const N: usize, const PER: usize, const STRIDE: usize>(
    widths: [u8; N],
    stream: &[u8],
    tables: &Tables,
    strips: &[usize],
) -> [(Vec<[u8; STRIDE]>, Vec<bool>); 2] {
    let mut schedule = Schedule::new(widths, Stream::new(stream));
    let mut beside = Wide::new(&widths, stream).unwrap();
    let mut ways: [(Vec<[u8; STRIDE]>, Vec<bool>); 2] = Default::default();
    for &count in strips {
        let mut one = vec![[0_u8; STRIDE]; count];
        let filled = schedule
            .fill::<PER, STRIDE>(&tables.models, &mut one)
            .is_ok();
        ways[0].0.extend(one);
        ways[0].1.push(filled);
        let mut other = vec![[0_u8; STRIDE]; count];
        let filled = unsafe { beside.fill::<PER, STRIDE>(&tables.wide, &mut other) }.is_ok();
        ways[1].0.extend(other);
        ways[1].1.push(filled);
        if !filled {
            break;
        }
    }
    ways
}

/// On a processor with AVX2, lanes stepped side by side fill the records
/// the lane-by-lane schedule fills, bit for bit, strip after strip, and
/// fail where it fails: from drawn tables, for the lanes of each format, on
/// streams of drawn bytes, which decode symbols into thousands of records
/// before they fail, and on packed streams whole, which fill every record,
/// cut short or with drawn bytes changed.
#[test]
fn lanes_side_by_side_fill_what_the_schedule_fills() {
    if !super::wide::usable() {
        return;
    }
    let mut draws = Draws(0x9E37_79B9_7F4A_7C15);
    let mut decoded = 0;
    for case in 0..400_u64 {
        let tables = drawn_tables(&mut draws);
        let length = usize::try_from(draws.below(6000)).unwrap();
        let noise: Vec<u8> = (0..length)
            .map(|_| u8::try_from(draws.below(256)).unwrap())
            .collect();
        let strips: Vec<usize> = (0..3)
            .map(|_| 1 + usize::try_from(draws.below(300)).unwrap())
            .collect();
        let [one, other] = both_ways::<16, 2, 32>(bc7::LANES, &noise, &tables, &strips);
        assert_eq!(one, other, "case {case}: BC7 lanes on drawn bytes");
        decoded += one
            .0
            .iter()
            .filter(|record| record.iter().any(|&symbol| symbol != 0))
            .count();
        let [one, other] = both_ways::<16, 2, 32>(bc6::LANES, &noise, &tables, &strips);
        assert_eq!(one, other, "case {case}: BC6 lanes on drawn bytes");
        let [one, other] = both_ways::<12, 1, 12>(plain::BC1_LANES, &noise, &tables, &strips);
        assert_eq!(one, other, "case {case}: BC1 lanes on drawn bytes");
        let [one, other] = both_ways::<12, 1, 12>(plain::BC4_LANES, &noise, &tables, &strips);
        assert_eq!(one, other, "case {case}: BC4 lanes on drawn bytes");
        let [one, other] = both_ways::<12, 2, 24>(plain::BC3_LANES, &noise, &tables, &strips);
        assert_eq!(one, other, "case {case}: BC3 lanes on drawn bytes");
    }
    assert!(decoded > 1000, "{decoded} records with a symbol decoded");
    let tables = Tables::parse(&table_bytes(&[])).unwrap();
    for case in 0..60_u64 {
        let count = 1 + usize::try_from(draws.below(700)).unwrap();
        let records: Vec<[u8; 12]> = (0..count)
            .map(|_| {
                let mut record = [0_u8; 12];
                for (lane, symbol) in record.iter_mut().enumerate() {
                    let width = u32::from(plain::BC4_LANES[lane]) + 1;
                    *symbol = u8::try_from(draws.below(1 << width)).unwrap();
                }
                record
            })
            .collect();
        let mut packed = pack::<12, 1, 12>(plain::BC4_LANES, &records, &tables);
        let half = count / 2 + 1;
        let strips = [half, count - half];
        let [one, other] = both_ways::<12, 1, 12>(plain::BC4_LANES, &packed, &tables, &strips);
        assert_eq!(one, other, "case {case}: a packed stream");
        assert!(
            one.1.iter().all(|&filled| filled),
            "case {case}: a packed stream fills"
        );
        let cut = usize::try_from(draws.below(packed.len() as u64)).unwrap();
        let [one, other] =
            both_ways::<12, 1, 12>(plain::BC4_LANES, &packed[..cut], &tables, &strips);
        assert_eq!(one, other, "case {case}: a packed stream cut at {cut}");
        for _ in 0..4 {
            let at = usize::try_from(draws.below(packed.len() as u64)).unwrap();
            packed[at] = u8::try_from(draws.below(256)).unwrap();
        }
        let [one, other] = both_ways::<12, 1, 12>(plain::BC4_LANES, &packed, &tables, &strips);
        assert_eq!(
            one, other,
            "case {case}: a packed stream with bytes changed"
        );
    }
}

/// The FNV-1a 64 digest of `bytes`.
fn digest(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xCBF2_9CE4_8422_2325, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01B3)
    })
}

/// `count` records of drawn symbols for lanes of `widths`, `PER` a lane,
/// each below its lane's alphabet, the last but one set below `last`.
fn drawn_records<const N: usize, const PER: usize, const STRIDE: usize>(
    draws: &mut Draws,
    widths: [u8; N],
    (count, last): (usize, u64),
) -> Vec<[u8; STRIDE]> {
    (0..count)
        .map(|_| {
            let mut record = [0; STRIDE];
            for (place, symbol) in record.iter_mut().enumerate() {
                let width = u32::from(widths[place / PER]) + 1;
                *symbol = u8::try_from(draws.below(1 << width)).unwrap();
            }
            record[STRIDE - 2] = u8::try_from(draws.below(last)).unwrap();
            record
        })
        .collect()
}

/// BC7 and BC6H blocks made from drawn records, with a drawn control word
/// for every code and dictionaries of drawn bytes, so every mode,
/// rotation, partition and subset count and words no encoder writes, keep
/// the bytes this decoder has written: their digests.
#[test]
fn drawn_bc7_and_bc6_blocks_keep_their_bytes() {
    let mut draws = Draws(0x2545_F491_4F6C_DD1D);
    let controls: Vec<(usize, u16)> = (0..512)
        .map(|code| (code, 1 + u16::try_from(draws.below(0xFFFF)).unwrap()))
        .collect();
    let mut bytes = table_bytes(&controls);
    for byte in &mut bytes[BC4_DICTIONARY + 255 * 18 + 255 * 36..] {
        *byte = u8::try_from(draws.below(256)).unwrap();
    }
    let tables = Tables::parse(&bytes).unwrap();
    let mut digests = Vec::new();
    for (packing, lanes, last) in [
        (Packing::Bc7, bc7::LANES, 32),
        (Packing::Bc6, bc6::LANES, 14),
    ] {
        let records = drawn_records::<16, 2, 32>(&mut draws, lanes, (3000, last));
        let packed = pack::<16, 2, 32>(lanes, &records, &tables);
        let mut blocks = vec![0; 16 * records.len()];
        unpack(packing, &packed, &mut blocks, &tables).unwrap();
        digests.push(digest(&blocks));
    }
    assert_eq!(
        digests,
        [0x6DD0_2B4A_5118_62F6, 0x423F_B385_7993_2526],
        "{digests:x?}"
    );
}
