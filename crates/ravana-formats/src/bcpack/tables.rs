//! The format's constant tables, as Microsoft's decoder keeps them in one
//! file: 128 rANS models, five index rank tables, 512 BC7 control words,
//! then 255 dictionary entries per format. Little-endian, no padding.
//!
//! ```text
//! models    128 x 9 u16: per bucket, the frequency of each of its symbols
//! ranks     BC1 256 B, BC3 alpha 64 B, BC3 colour 256 B, BC4 64 B, BC5 64 B
//! controls  512 u16 BC7 control words
//! BC1       255 x (6 endpoint B, 16 index B)
//! BC3       255 x (8 endpoint B, 32 index B)
//! BC4       255 x (2 endpoint B, 16 index B)
//! BC5       255 x (4 endpoint B, 32 index B)
//! BC6H      255 x (u8, 12 u16 endpoints, u8 mode, 16 i16 indices)
//! BC7       255 x (u16 control, 24 u16 endpoints, 2 u8 index bits, 32 i16 indices)
//! ```
//!
//! A BC7 entry's index words start right after its index bits, as
//! Microsoft's decoder reads them: the first word, a copy of the bits in
//! every entry but the first, is pixel 0, and the last lands in the
//! second set, which no entry uses.

use super::Error;

/// The rANS models.
const MODELS: usize = 128;

/// Buckets per model: bucket 0 holds symbol 0, bucket `b` the `2^(b-1)`
/// symbols from `2^(b-1)`.
const BUCKETS: usize = 9;

/// Entries in each format's dictionary.
pub(super) const ENTRIES: usize = 255;

/// The slots a model's frequencies tile.
const SLOTS: u32 = 1 << 16;

/// Bytes of the table file.
pub const TABLES_BYTES: usize = MODELS * BUCKETS * 2
    + 256
    + 64
    + 256
    + 64
    + 64
    + 512 * 2
    + ENTRIES * (22 + 40 + 18 + 36 + 58 + 116);

/// One bucket of a model, as decoding takes it.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Bucket {
    /// Its first slot; 1 for bucket 0, whose slot 0 no symbol has.
    pub(super) start: u32,
    /// Its symbols' frequency.
    pub(super) frequency: u32,
    /// `ceil(2^32 / frequency)`, which divides offsets below 2^16 exactly;
    /// 0 for bucket 0, which holds one symbol.
    pub(super) reciprocal: u64,
    /// Its first symbol.
    pub(super) first: u32,
    /// Its last slot.
    pub(super) last: u32,
}

/// One rANS model.
#[derive(Debug, Clone, Copy)]
pub(super) struct Model {
    /// The buckets, unused ones ending at the last slot.
    pub(super) buckets: [Bucket; BUCKETS],
    /// The bucket of the first slot of each run of 256 slots.
    pub(super) window: [u8; 256],
}

impl Model {
    /// The symbol whose slots hold state `state`'s low 16 bits, and the
    /// state after it.
    #[inline]
    pub(super) fn decode(&self, state: u32) -> (u8, u32) {
        let slot = state & 0xFFFF;
        let mut at = usize::from(self.window[(slot >> 8) as usize]);
        while at + 1 < BUCKETS && self.buckets[at].last < slot {
            at += 1;
        }
        let bucket = &self.buckets[at];
        let offset = slot.wrapping_sub(bucket.start);
        let step = (u64::from(offset) * bucket.reciprocal) >> 32;
        let step = u32::try_from(step).unwrap_or(0);
        let symbol = bucket.first + step;
        let next = (state >> 16)
            .wrapping_mul(bucket.frequency)
            .wrapping_add(offset)
            .wrapping_sub(step.wrapping_mul(bucket.frequency));
        (u8::try_from(symbol & 0xFF).unwrap_or(0), next)
    }
}

/// A BC1 block as BCPack keeps it: six endpoint fields and 16 two-bit
/// indices, pixel `p` at bit `2p`.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Bc1Entry {
    /// R0 G0 B0 R1 G1 B1.
    pub(super) endpoints: [u8; 6],
    /// The indices.
    pub(super) indices: u32,
}

/// A BC3 block: eight endpoint fields, the alpha indices (three bits,
/// pixel `p` at bit `3p`) and the colour indices (two bits).
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Bc3Entry {
    /// R0 G0 B0 R1 G1 B1 A0 A1.
    pub(super) endpoints: [u8; 8],
    /// The alpha indices.
    pub(super) alpha: u64,
    /// The colour indices.
    pub(super) colour: u32,
}

/// A BC4 block: two endpoints and 16 three-bit indices.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Bc4Entry {
    /// The endpoints, 128 below the stored ones.
    pub(super) endpoints: [u8; 2],
    /// The indices.
    pub(super) indices: u64,
}

/// A BC5 block: two channels of a BC4 block each.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Bc5Entry {
    /// Red's endpoints, then green's.
    pub(super) endpoints: [u8; 4],
    /// Red's indices.
    pub(super) red: u64,
    /// Green's indices.
    pub(super) green: u64,
}

/// A BC6H block: four endpoints of three channels, left-aligned with the
/// top bit flipped, its mode and its 16 signed indices.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Bc6Entry {
    /// Endpoints 0 to 3, R G B each.
    pub(super) endpoints: [[u16; 3]; 4],
    /// The mode, 1 to 14.
    pub(super) mode: u8,
    /// The indices, centred on 0.
    pub(super) indices: [i16; 16],
}

/// A BC7 block: its control word, three subsets' endpoint rows
/// (R0 R1 G0 G1 B0 B1 A0 A1, left-aligned) and two index sets.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Bc7Entry {
    /// The control word: mode, rotation, index selection, subsets and
    /// partition.
    pub(super) control: u16,
    /// The endpoint rows.
    pub(super) rows: [[u16; 8]; 3],
    /// Index bits of each set.
    pub(super) bits: [u8; 2],
    /// The index sets.
    pub(super) indices: [[i16; 16]; 2],
}

/// The format's constant tables.
pub struct Tables {
    /// The rANS models.
    pub(super) models: Box<[Model; MODELS]>,
    /// The same laid out a word an entry for lanes stepped side by side.
    pub(super) wide: super::wide::WideTables,
    /// BC1 colour index quads by symbol.
    pub(super) bc1_quads: [u8; 256],
    /// BC3 alpha index pairs by symbol.
    pub(super) bc3_pairs: [u8; 64],
    /// BC3 colour index quads by symbol.
    pub(super) bc3_quads: [u8; 256],
    /// BC4 index pairs by symbol.
    pub(super) bc4_pairs: [u8; 64],
    /// BC5 index pairs by symbol.
    pub(super) bc5_pairs: [u8; 64],
    /// BC7 control words by code; 0 for codes no block uses.
    pub(super) controls: Box<[u16; 512]>,
    /// The BC1 dictionary.
    pub(super) bc1: Vec<Bc1Entry>,
    /// The BC3 dictionary.
    pub(super) bc3: Vec<Bc3Entry>,
    /// The BC4 dictionary.
    pub(super) bc4: Vec<Bc4Entry>,
    /// The BC5 dictionary.
    pub(super) bc5: Vec<Bc5Entry>,
    /// The BC6H dictionary.
    pub(super) bc6: Vec<Bc6Entry>,
    /// The BC7 dictionary.
    pub(super) bc7: Vec<Bc7Entry>,
}

impl std::fmt::Debug for Tables {
    /// Names the tables without their contents.
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Tables")
    }
}

/// Reads the table file in order.
struct Reader<'a> {
    /// What is left of it.
    rest: &'a [u8],
}

impl Reader<'_> {
    /// The next `N` bytes.
    fn bytes<const N: usize>(&mut self) -> [u8; N] {
        let (head, rest) = self.rest.split_at(N.min(self.rest.len()));
        self.rest = rest;
        let mut out = [0; N];
        out[..head.len()].copy_from_slice(head);
        out
    }

    /// The next byte.
    fn byte(&mut self) -> u8 {
        self.bytes::<1>()[0]
    }

    /// The next little-endian `u16`.
    fn word(&mut self) -> u16 {
        u16::from_le_bytes(self.bytes())
    }

    /// The next little-endian `i16`.
    fn signed(&mut self) -> i16 {
        i16::from_le_bytes(self.bytes())
    }
}

/// Packs 16 two-bit values, pixel `p` at bit `2p`.
fn twos(values: &[u8]) -> u32 {
    (0..).zip(values).fold(0, |packed, (pixel, &value)| {
        packed | u32::from(value & 3) << (2 * pixel)
    })
}

/// Packs 16 three-bit values, pixel `p` at bit `3p`.
fn threes(values: &[u8]) -> u64 {
    (0..).zip(values).fold(0, |packed, (pixel, &value)| {
        packed | u64::from(value & 7) << (3 * pixel)
    })
}

/// Reads model `index`'s frequencies and makes its buckets: model
/// `16 g + n` has `g + 2` buckets, which must tile the slots.
///
/// # Errors
///
/// Returns [`Error::Tables`] for an empty bucket or slots left over.
fn model(reader: &mut Reader<'_>, index: usize) -> Result<Model, Error> {
    let frequencies: [u32; BUCKETS] = std::array::from_fn(|_| u32::from(reader.word()));
    let used = index / 16 + 2;
    let mut buckets = [Bucket {
        last: SLOTS - 1,
        ..Bucket::default()
    }; BUCKETS];
    let mut starts = [SLOTS; BUCKETS + 1];
    let mut at = 0;
    for (bucket, &frequency) in frequencies.iter().enumerate().take(used) {
        if frequency == 0 {
            return Err(Error::Tables("a model has an empty bucket"));
        }
        starts[bucket] = at;
        at += frequency << bucket.saturating_sub(1);
    }
    if at != SLOTS {
        return Err(Error::Tables("a model does not tile its slots"));
    }
    for bucket in 0..used {
        let frequency = frequencies[bucket];
        buckets[bucket] = if bucket == 0 {
            Bucket {
                start: 1,
                frequency: frequency - 1,
                reciprocal: 0,
                first: 0,
                last: starts[1] - 1,
            }
        } else {
            Bucket {
                start: starts[bucket],
                frequency,
                reciprocal: (1_u64 << 32).div_ceil(u64::from(frequency)),
                first: 1 << (bucket - 1),
                last: starts[bucket + 1] - 1,
            }
        };
    }
    let window = std::array::from_fn(|run| {
        let first = u32::try_from(run).unwrap_or(0) << 8;
        let before = starts[1..=BUCKETS].iter().filter(|&&start| start <= first);
        u8::try_from(before.count().min(BUCKETS - 1)).unwrap_or(0)
    });
    Ok(Model { buckets, window })
}

/// Reads one dictionary of `ENTRIES` entries with `entry`.
fn dictionary<T>(reader: &mut Reader<'_>, mut entry: impl FnMut(&mut Reader<'_>) -> T) -> Vec<T> {
    (0..ENTRIES).map(|_| entry(reader)).collect()
}

impl Tables {
    /// Reads the table file `bytes`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Tables`] when it has the wrong size or a model does
    /// not tile its slots.
    pub fn parse(bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() != TABLES_BYTES {
            return Err(Error::Tables("the table file has the wrong size"));
        }
        let mut reader = Reader { rest: bytes };
        let mut models = Vec::with_capacity(MODELS);
        for index in 0..MODELS {
            models.push(model(&mut reader, index)?);
        }
        let models: Box<[Model; MODELS]> = models
            .into_boxed_slice()
            .try_into()
            .map_err(|_| Error::Tables("the models do not read"))?;
        let bc1_quads = reader.bytes();
        let bc3_pairs = reader.bytes();
        let bc3_quads = reader.bytes();
        let bc4_pairs = reader.bytes();
        let bc5_pairs = reader.bytes();
        let controls: Vec<u16> = (0..512).map(|_| reader.word()).collect();
        let controls: Box<[u16; 512]> = controls
            .into_boxed_slice()
            .try_into()
            .map_err(|_| Error::Tables("the control words do not read"))?;
        let bc1 = dictionary(&mut reader, |reader| {
            let endpoints = reader.bytes();
            let indices: [u8; 16] = reader.bytes();
            Bc1Entry {
                endpoints,
                indices: twos(&indices),
            }
        });
        let bc3 = dictionary(&mut reader, |reader| {
            let endpoints = reader.bytes();
            let indices: [u8; 32] = reader.bytes();
            Bc3Entry {
                endpoints,
                alpha: threes(&indices[..16]),
                colour: twos(&indices[16..]),
            }
        });
        let bc4 = dictionary(&mut reader, |reader| {
            let endpoints = reader.bytes();
            let indices: [u8; 16] = reader.bytes();
            Bc4Entry {
                endpoints,
                indices: threes(&indices),
            }
        });
        let bc5 = dictionary(&mut reader, |reader| {
            let endpoints = reader.bytes();
            let indices: [u8; 32] = reader.bytes();
            Bc5Entry {
                endpoints,
                red: threes(&indices[..16]),
                green: threes(&indices[16..]),
            }
        });
        let bc6 = dictionary(&mut reader, |reader| {
            reader.byte();
            let endpoints = std::array::from_fn(|_| std::array::from_fn(|_| reader.word()));
            let mode = reader.byte();
            let indices = std::array::from_fn(|_| reader.signed());
            Bc6Entry {
                endpoints,
                mode,
                indices,
            }
        });
        let bc7 = dictionary(&mut reader, |reader| {
            let control = reader.word();
            let rows = std::array::from_fn(|_| std::array::from_fn(|_| reader.word()));
            let bits = [reader.byte(), reader.byte()];
            let indices = std::array::from_fn(|_| std::array::from_fn(|_| reader.signed()));
            Bc7Entry {
                control,
                rows,
                bits,
                indices,
            }
        });
        let wide = super::wide::WideTables::of(&models);
        Ok(Self {
            models,
            wide,
            bc1_quads,
            bc3_pairs,
            bc3_quads,
            bc4_pairs,
            bc5_pairs,
            controls,
            bc1,
            bc3,
            bc4,
            bc5,
            bc6,
            bc7,
        })
    }
}
