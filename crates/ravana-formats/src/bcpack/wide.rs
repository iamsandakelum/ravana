//! The rANS lanes stepped side by side, eight to a register, on a processor
//! with AVX2. The lanes stay in registers while they fill records: each
//! round steps every lane that is not stalled at once, looks its symbols
//! up in tables a word a run of 256 slots by gathers, places the round's
//! bytes in the hungry lanes by their ranks among them, and gathers the
//! symbols handed over into a record, bit for bit as
//! [`super::lanes::Schedule`] does lane by lane, which stays the oracle.

use std::arch::x86_64::{
    __m128i, __m256i, _mm_and_si128, _mm_blendv_epi8, _mm_cmpeq_epi8, _mm_cvtsi32_si128,
    _mm_cvtsi64_si128, _mm_setr_epi8, _mm_setzero_si128, _mm_shuffle_epi8, _mm_storeu_si128,
    _mm_unpackhi_epi8, _mm_unpacklo_epi8, _mm256_add_epi32, _mm256_and_si256, _mm256_andnot_si256,
    _mm256_blendv_epi8, _mm256_castsi256_ps, _mm256_castsi256_si128, _mm256_cmpeq_epi32,
    _mm256_cmpgt_epi32, _mm256_cvtepu8_epi32, _mm256_i32gather_epi32, _mm256_loadu_si256,
    _mm256_movemask_ps, _mm256_mul_epu32, _mm256_mullo_epi32, _mm256_or_si256, _mm256_packus_epi16,
    _mm256_packus_epi32, _mm256_permutevar8x32_epi32, _mm256_set1_epi32, _mm256_setr_epi32,
    _mm256_setzero_si256, _mm256_slli_epi32, _mm256_srai_epi32, _mm256_srli_epi32,
    _mm256_srli_epi64, _mm256_storeu_si256, _mm256_sub_epi32, _mm256_testz_si256, _mm256_xor_si256,
};

use super::Error;
use super::tables::{Bucket, Model};

/// The models, as the decoder takes them.
const MODELS: u32 = 128;

/// Buckets per model.
const BUCKETS: u32 = 9;

/// Runs of 256 slots per model.
const RUNS: u32 = 256;

/// The lanes a stream has at the most.
const LANES: usize = 16;

/// The state rANS keeps at or above; below it a lane takes a byte.
const LOW: u32 = 1 << 24;

/// The bytes the lanes take between them in one round.
const ROUND: u32 = 8;

/// Rounds without a byte taken or a symbol handed over before the stream
/// counts as ended.
const IDLE_ROUNDS: u32 = 3;

/// The header bit that resets the state when the fragment ends.
const RESET: u32 = 0x10;

/// The header bit that makes the length two bytes.
const LONG: u32 = 0x20;

/// A latch or a symbol holding nothing.
const NONE: u32 = 0x100;

/// The phase of a lane reading a fragment's header byte.
const HEADER: u32 = 0;

/// The phase of a lane reading a fragment's length or its low byte.
const LENGTH: u32 = 1;

/// The phase of a lane reading a fragment's length's high byte.
const LONG_LENGTH: u32 = 2;

/// The phase of a lane reading a fragment's payload.
const PAYLOAD: u32 = 3;

/// The bit of a run's or a bucket's word saying that the bucket's
/// reciprocal is 2^32: a symbol a slot.
const UNIT: u32 = 1 << 31;

/// Where a run's word keeps the first slot of the run, its low byte, that
/// lies past its first slot's bucket: 256 where none does.
const BEYOND_AT: i32 = 8;

/// Where a run's word keeps its first slot's bucket.
const BUCKET_AT: i32 = 20;

/// For each set of eight lanes, a byte a lane: how many lanes of the set
/// lie below it.
const RANKS: [u64; 256] = ranks();

/// The models' tables laid out a word an entry for gathers.
#[derive(Debug)]
pub(super) struct WideTables {
    /// Each model's runs of 256 slots: the first symbol of the bucket of
    /// the run's first slot, [`UNIT`], from [`BEYOND_AT`] the low byte of
    /// the run's first slot past that bucket and from [`BUCKET_AT`] the
    /// bucket.
    run: Box<[u32]>,
    /// The first slot of each run's first slot's bucket, and its symbols'
    /// frequency from bit 16.
    run_start_frequency: Box<[u32]>,
    /// That bucket's reciprocal's low word.
    run_reciprocal: Box<[u32]>,
    /// Each model's buckets' last slots.
    last: Box<[u32]>,
    /// Their first slots, and their symbols' frequencies from bit 16.
    start_frequency: Box<[u32]>,
    /// Their reciprocals' low words.
    reciprocal: Box<[u32]>,
    /// Their first symbols, and [`UNIT`].
    first_unit: Box<[u32]>,
}

impl WideTables {
    /// The tables of `models`.
    pub(super) fn of(models: &[Model; MODELS as usize]) -> Self {
        let buckets = || models.iter().flat_map(|model| model.buckets.iter());
        let words =
            |field: &dyn Fn(&Bucket) -> u32| -> Box<[u32]> { buckets().map(field).collect() };
        let runs = || {
            models.iter().flat_map(|model| {
                (0..RUNS).zip(model.window).map(|(run, at)| {
                    let bucket = &model.buckets[usize::from(at)];
                    (run, u32::from(at), bucket)
                })
            })
        };
        Self {
            run: runs()
                .map(|(run, at, bucket)| {
                    let first = run << 8;
                    let beyond = if bucket.last < first {
                        0
                    } else {
                        (bucket.last - first + 1).min(256)
                    };
                    first_unit(bucket) | beyond << BEYOND_AT | at << BUCKET_AT
                })
                .collect(),
            run_start_frequency: runs()
                .map(|(_, _, bucket)| start_frequency(bucket))
                .collect(),
            run_reciprocal: runs().map(|(_, _, bucket)| reciprocal(bucket)).collect(),
            last: words(&|bucket| bucket.last),
            start_frequency: words(&start_frequency),
            reciprocal: words(&reciprocal),
            first_unit: words(&first_unit),
        }
    }
}

/// A bucket's first slot, and its symbols' frequency from bit 16.
fn start_frequency(bucket: &Bucket) -> u32 {
    bucket.start | bucket.frequency << 16
}

/// A bucket's reciprocal's low word: 0 for 2^32.
fn reciprocal(bucket: &Bucket) -> u32 {
    u32::try_from(bucket.reciprocal).unwrap_or(0)
}

/// A bucket's first symbol, and [`UNIT`] where its reciprocal is 2^32.
fn first_unit(bucket: &Bucket) -> u32 {
    bucket.first
        | if bucket.reciprocal > u64::from(u32::MAX) {
            UNIT
        } else {
            0
        }
}

/// The ranks of every set of eight lanes, as [`RANKS`] holds them.
const fn ranks() -> [u64; 256] {
    let mut table = [0; 256];
    let mut set = 0;
    while set < 256 {
        let (mut lane, mut below, mut word) = (0, 0_u64, 0_u64);
        while lane < 8 {
            word |= below << (8 * lane);
            if set >> lane & 1 == 1 {
                below += 1;
            }
            lane += 1;
        }
        table[set] = word;
        set += 1;
    }
    table
}

/// A lane's words of one field, 16 lanes.
type Words = [u32; LANES];

/// The lanes of one stream stepped side by side, and the stream.
#[derive(Debug)]
pub(super) struct Wide<'s> {
    /// The lanes there are.
    count: usize,
    /// Each lane's symbols' bits less one at the full alphabet.
    width: Words,
    /// What each reads next: [`HEADER`], [`LENGTH`], [`LONG_LENGTH`] or
    /// [`PAYLOAD`].
    phase: Words,
    /// Each fragment's model, times 256.
    model: Words,
    /// Each fragment's header byte.
    header: Words,
    /// Each rANS state.
    state: Words,
    /// Payload bytes each fragment has left.
    left: Words,
    /// The byte each took and has not used, [`NONE`] for none.
    latch: Words,
    /// The symbol each decoded and has not handed over, [`NONE`] for none.
    symbol: Words,
    /// The lanes wanting a byte, a bit each.
    hungry: u32,
    /// The lanes sitting out the next round, a bit each.
    stalled: u32,
    /// The stream.
    bytes: &'s [u8],
    /// The next byte of it to hand out.
    at: usize,
}

/// Eight lanes in registers.
#[derive(Debug, Clone, Copy)]
struct Eight {
    /// What each reads next.
    phase: __m256i,
    /// Each fragment's model, times 256: where its runs start.
    model: __m256i,
    /// Each fragment's header byte.
    header: __m256i,
    /// Each rANS state.
    state: __m256i,
    /// Payload bytes each fragment has left.
    left: __m256i,
    /// The byte each took and has not used, [`NONE`] for none.
    latch: __m256i,
    /// The symbol each decoded and has not handed over, [`NONE`] for none.
    symbol: __m256i,
    /// All ones in each lane wanting a byte.
    hungry: __m256i,
}

impl<'s> Wide<'s> {
    /// The lanes of `widths` at the start of `bytes`; none for more than
    /// 16 lanes.
    pub(super) fn new(widths: &[u8], bytes: &'s [u8]) -> Option<Self> {
        if widths.len() > LANES {
            return None;
        }
        let mut width = [0; LANES];
        for (word, &lane) in width.iter_mut().zip(widths) {
            *word = u32::from(lane);
        }
        let count = widths.len();
        Some(Self {
            count,
            width,
            phase: [HEADER; LANES],
            model: [0; LANES],
            header: [0; LANES],
            state: [0; LANES],
            left: [0; LANES],
            latch: [NONE; LANES],
            symbol: [NONE; LANES],
            hungry: lanes_of(count),
            stalled: 0,
            bytes,
            at: 0,
        })
    }

    /// The eight lanes from `from`, into registers.
    #[target_feature(enable = "avx2")]
    fn eight(&self, from: usize) -> Eight {
        Eight {
            phase: load(&self.phase, from),
            model: load(&self.model, from),
            header: load(&self.header, from),
            state: load(&self.state, from),
            left: load(&self.left, from),
            latch: load(&self.latch, from),
            symbol: load(&self.symbol, from),
            hungry: mask_of(self.hungry >> from & 0xFF),
        }
    }

    /// The eight lanes from `from` back from registers, but for their
    /// hungry bits.
    #[target_feature(enable = "avx2")]
    fn keep(&mut self, from: usize, eight: &Eight) {
        store(&mut self.phase, from, eight.phase);
        store(&mut self.model, from, eight.model);
        store(&mut self.header, from, eight.header);
        store(&mut self.state, from, eight.state);
        store(&mut self.left, from, eight.left);
        store(&mut self.latch, from, eight.latch);
        store(&mut self.symbol, from, eight.symbol);
    }

    /// Fills each of `records` with one block's symbols: `PER` from each
    /// lane in turn, lane `j`'s at `j * PER` on, as
    /// [`super::lanes::Schedule::fill`] fills them, a record that fails
    /// holding the symbols handed over to it.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Stream`] when the stream ends before the records
    /// are full.
    ///
    /// # Safety
    ///
    /// The processor has AVX2.
    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn fill<const PER: usize, const STRIDE: usize>(
        &mut self,
        tables: &WideTables,
        records: &mut [[u8; STRIDE]],
    ) -> Result<(), Error> {
        let all = lanes_of(self.count);
        let widths = [load(&self.width, 0), load(&self.width, 8)];
        let mut eights = [self.eight(0), self.eight(8)];
        let (mut stalled, mut at) = (self.stalled, self.at);
        let mut got = [_mm_setzero_si128(); PER];
        let (mut block, mut pass, mut done, mut idle) = (0, 0, 0_u32, 0);
        let ended = loop {
            if block == records.len() {
                break false;
            }
            let active = all & !stalled;
            for ((eight, &width), half) in eights.iter_mut().zip(&widths).zip(0..) {
                let lanes = active >> (8 * half) & 0xFF;
                if lanes != 0 {
                    unsafe { eight.step(lanes, width, tables) };
                }
            }
            let held = held_of(&eights) & all;
            let hungry = (bits_of(eights[0].hungry) | bits_of(eights[1].hungry) << 8) & all;
            let waiting = held & done;
            let eligible = hungry & !waiting;
            let room = self.bytes.len() - at;
            let (takers, late) = if room >= ROUND as usize {
                let first = lowest_eight(eligible);
                let late = if first == eligible {
                    0
                } else {
                    hungry & !(u32::MAX >> first.leading_zeros())
                };
                (first, late)
            } else {
                (lowest(eligible, u32::try_from(room).unwrap_or(0)), 0)
            };
            if takers != 0 {
                place(&mut eights, takers, next_bytes(&self.bytes[at..]));
            }
            let taken = takers.count_ones();
            at += taken as usize;
            stalled = late | waiting;
            let handed = held & !stalled;
            if handed != 0 {
                got[pass] = _mm_blendv_epi8(got[pass], symbols_of(&eights), byte_mask(handed));
                for (eight, half) in eights.iter_mut().zip(0..) {
                    let lanes = handed >> (8 * half) & 0xFF;
                    if lanes != 0 {
                        eight.symbol = pick(mask_of(lanes), splat(NONE), eight.symbol);
                    }
                }
            }
            done |= handed;
            let mut moved = handed != 0;
            if done == all {
                done = 0;
                moved = true;
                pass += 1;
                if pass == PER {
                    put(&mut records[block], &got, self.count * PER);
                    pass = 0;
                    block += 1;
                }
            }
            idle = if taken > 0 || moved { 0 } else { idle + 1 };
            if idle > IDLE_ROUNDS {
                break true;
            }
        };
        if ended && let Some(record) = records.get_mut(block) {
            put_partial(record, &got, (self.count, pass, done));
        }
        self.keep(0, &eights[0]);
        self.keep(8, &eights[1]);
        self.hungry = (bits_of(eights[0].hungry) | bits_of(eights[1].hungry) << 8) & all;
        self.stalled = stalled;
        self.at = at;
        if ended { Err(Error::Stream) } else { Ok(()) }
    }
}

impl Eight {
    /// One step of the lanes `active` holds, as a lane of [`super::lanes`]
    /// steps: a byte it took read as a fragment's header or length, or in
    /// its payload the byte taken while its state is low and at most one
    /// symbol decoded. `width` holds the lanes' widths.
    ///
    /// # Safety
    ///
    /// The processor has AVX2.
    #[target_feature(enable = "avx2")]
    unsafe fn step(&mut self, active: u32, width: __m256i, tables: &WideTables) {
        let lanes = mask_of(active);
        let none = splat(NONE);
        let latched = not(_mm256_cmpeq_epi32(self.latch, none));
        let payload = _mm256_cmpeq_epi32(self.phase, splat(PAYLOAD));
        let paying = _mm256_and_si256(lanes, payload);
        let framing = _mm256_and_si256(lanes, _mm256_andnot_si256(payload, latched));
        let byte = _mm256_and_si256(self.latch, splat(0xFF));
        let low = below(self.state, splat(LOW));
        let shifting = _mm256_and_si256(paying, _mm256_and_si256(low, latched));
        let left = _mm256_add_epi32(self.left, shifting);
        let shifted = pick(
            shifting,
            _mm256_or_si256(_mm256_slli_epi32::<8>(self.state), byte),
            self.state,
        );
        let latch = pick(shifting, none, self.latch);
        let decoding = _mm256_and_si256(paying, below(splat(LOW), shifted));
        let empty = _mm256_cmpeq_epi32(left, _mm256_setzero_si256());
        let going = _mm256_andnot_si256(decoding, _mm256_andnot_si256(empty, paying));
        let ending = _mm256_andnot_si256(decoding, _mm256_and_si256(paying, empty));
        let mut state = pick(going, shifted, self.state);
        if any(decoding) {
            let (decoded, next) = unsafe { decode(tables, self.model, shifted, decoding) };
            state = pick(decoding, next, state);
            self.symbol = pick(decoding, decoded, self.symbol);
        }
        if any(ending) {
            let reset = _mm256_and_si256(self.header, splat(RESET));
            let resetting =
                _mm256_andnot_si256(_mm256_cmpeq_epi32(reset, _mm256_setzero_si256()), ending);
            state = _mm256_andnot_si256(resetting, state);
            self.phase = pick(ending, splat(HEADER), self.phase);
        }
        let still_none = _mm256_cmpeq_epi32(latch, none);
        let hungry = _mm256_andnot_si256(_mm256_and_si256(empty, decoding), still_none);
        self.hungry = pick(paying, hungry, self.hungry);
        self.state = state;
        self.left = left;
        self.latch = latch;
        if any(framing) {
            self.frame(framing, width, byte);
        }
    }

    /// The lanes `framing` holds read `byte` as a fragment's header or
    /// length, with their widths `width`: a header byte names the
    /// fragment's model, a length the payload bytes left. Each wants a byte
    /// after.
    #[target_feature(enable = "avx2")]
    fn frame(&mut self, framing: __m256i, width: __m256i, byte: __m256i) {
        let at_header = _mm256_cmpeq_epi32(self.phase, splat(HEADER));
        let at_length = _mm256_cmpeq_epi32(self.phase, splat(LENGTH));
        let long = not(_mm256_cmpeq_epi32(
            _mm256_and_si256(self.header, splat(LONG)),
            _mm256_setzero_si256(),
        ));
        let group = _mm256_and_si256(
            _mm256_sub_epi32(width, _mm256_srli_epi32::<6>(byte)),
            splat(7),
        );
        let model = _mm256_or_si256(
            _mm256_slli_epi32::<12>(group),
            _mm256_slli_epi32::<8>(_mm256_and_si256(byte, splat(15))),
        );
        let long_length = _mm256_and_si256(at_length, long);
        let short_length = _mm256_andnot_si256(long, at_length);
        let high = _mm256_add_epi32(
            _mm256_or_si256(_mm256_slli_epi32::<8>(byte), self.left),
            splat(257),
        );
        let left = pick(
            at_header,
            _mm256_setzero_si256(),
            pick(
                long_length,
                byte,
                pick(short_length, _mm256_add_epi32(byte, splat(1)), high),
            ),
        );
        let phase = pick(
            at_header,
            splat(LENGTH),
            pick(long_length, splat(LONG_LENGTH), splat(PAYLOAD)),
        );
        let heading = _mm256_and_si256(framing, at_header);
        self.model = pick(heading, model, self.model);
        self.header = pick(heading, byte, self.header);
        self.phase = pick(framing, phase, self.phase);
        self.left = pick(framing, left, self.left);
        self.latch = pick(framing, splat(NONE), self.latch);
        self.hungry = _mm256_or_si256(self.hungry, framing);
    }
}

/// Each lane's symbol and next state for `state` under the model whose
/// runs start at `model`, as a model's decode gives them: the bucket of
/// the slot's run's first slot, or for the lanes `decoding` holds whose
/// slot lies past it the buckets after it walked to the first whose last
/// slot is not below the slot.
///
/// # Safety
///
/// The processor has AVX2.
#[target_feature(enable = "avx2")]
unsafe fn decode(
    tables: &WideTables,
    model: __m256i,
    state: __m256i,
    decoding: __m256i,
) -> (__m256i, __m256i) {
    let slot = _mm256_and_si256(state, splat(0xFFFF));
    let entry = _mm256_or_si256(model, _mm256_srli_epi32::<8>(slot));
    let mut word = unsafe { gather(&tables.run, entry) };
    let mut start_frequency = unsafe { gather(&tables.run_start_frequency, entry) };
    let mut reciprocal = unsafe { gather(&tables.run_reciprocal, entry) };
    let beyond = _mm256_and_si256(splat(0x1FF), _mm256_srli_epi32::<BEYOND_AT>(word));
    let past = _mm256_andnot_si256(below(_mm256_and_si256(slot, splat(0xFF)), beyond), decoding);
    if any(past) {
        let at = _mm256_and_si256(splat(15), _mm256_srli_epi32::<BUCKET_AT>(word));
        let moving = _mm256_and_si256(past, below(at, splat(BUCKETS - 1)));
        if any(moving) {
            let index = unsafe { walk(tables, model, slot, at, moving) };
            word = pick(moving, unsafe { gather(&tables.first_unit, index) }, word);
            start_frequency = pick(
                moving,
                unsafe { gather(&tables.start_frequency, index) },
                start_frequency,
            );
            reciprocal = pick(
                moving,
                unsafe { gather(&tables.reciprocal, index) },
                reciprocal,
            );
        }
    }
    let start = _mm256_and_si256(start_frequency, splat(0xFFFF));
    let frequency = _mm256_srli_epi32::<16>(start_frequency);
    let unit = _mm256_srai_epi32::<31>(word);
    let first = _mm256_and_si256(word, splat(0xFF));
    let offset = _mm256_sub_epi32(slot, start);
    let even = _mm256_srli_epi64::<32>(_mm256_mul_epu32(offset, reciprocal));
    let odd = _mm256_mul_epu32(
        _mm256_srli_epi64::<32>(offset),
        _mm256_srli_epi64::<32>(reciprocal),
    );
    let high_odd = _mm256_andnot_si256(splat_low(), odd);
    let step = pick(unit, offset, _mm256_or_si256(even, high_odd));
    let symbol = _mm256_and_si256(_mm256_add_epi32(first, step), splat(0xFF));
    let next = _mm256_sub_epi32(
        _mm256_add_epi32(
            _mm256_mullo_epi32(_mm256_srli_epi32::<16>(state), frequency),
            offset,
        ),
        _mm256_mullo_epi32(step, frequency),
    );
    (symbol, next)
}

/// The place in the bucket tables of the bucket each lane `moving` holds
/// comes to past bucket `at` of the model whose runs start at `model`:
/// the first after `at` whose last slot is not below `slot`, the ninth at
/// the most.
///
/// # Safety
///
/// The processor has AVX2.
#[target_feature(enable = "avx2")]
unsafe fn walk(
    tables: &WideTables,
    model: __m256i,
    slot: __m256i,
    at: __m256i,
    moving: __m256i,
) -> __m256i {
    let index = _mm256_srli_epi32::<8>(model);
    let base = _mm256_add_epi32(_mm256_slli_epi32::<3>(index), index);
    let mut at = _mm256_sub_epi32(at, moving);
    let mut walking = moving;
    loop {
        let index = _mm256_add_epi32(base, at);
        let short = below(unsafe { gather(&tables.last, index) }, slot);
        walking = _mm256_and_si256(
            walking,
            _mm256_and_si256(short, below(at, splat(BUCKETS - 1))),
        );
        if !any(walking) {
            break index;
        }
        at = _mm256_sub_epi32(at, walking);
    }
}

/// The first eight bytes of `bytes`, the first lowest, with zeros past
/// its end.
fn next_bytes(bytes: &[u8]) -> u64 {
    if let Some(eight) = bytes.first_chunk::<8>() {
        u64::from_le_bytes(*eight)
    } else {
        bytes
            .iter()
            .rev()
            .fold(0, |next, &byte| next << 8 | u64::from(byte))
    }
}

/// Places the stream's next bytes, `next` with the first lowest, in the
/// lanes `takers` holds, the lowest first.
#[target_feature(enable = "avx2")]
fn place(eights: &mut [Eight; 2], takers: u32, next: u64) {
    let source = _mm256_cvtepu8_epi32(_mm_cvtsi64_si128(next.cast_signed()));
    let mut base = 0;
    for (eight, half) in eights.iter_mut().zip(0..) {
        let lanes = takers >> (8 * half) & 0xFF;
        if lanes != 0 {
            let ranks = RANKS[lanes as usize].cast_signed();
            let ranks =
                _mm256_add_epi32(_mm256_cvtepu8_epi32(_mm_cvtsi64_si128(ranks)), splat(base));
            let placed = _mm256_permutevar8x32_epi32(source, ranks);
            eight.latch = pick(mask_of(lanes), placed, eight.latch);
        }
        base += lanes.count_ones();
    }
}

/// The low bytes of the 16 lanes' symbols.
#[target_feature(enable = "avx2")]
fn symbols_of(eights: &[Eight; 2]) -> __m128i {
    let words = _mm256_packus_epi32(eights[0].symbol, eights[1].symbol);
    let bytes = _mm256_packus_epi16(words, words);
    let order = _mm256_setr_epi32(0, 4, 1, 5, 0, 4, 1, 5);
    _mm256_castsi256_si128(_mm256_permutevar8x32_epi32(bytes, order))
}

/// All ones in each byte of the 16 whose bit `bits` sets.
#[target_feature(enable = "avx2")]
fn byte_mask(bits: u32) -> __m128i {
    let halves = _mm_setr_epi8(0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 1, 1, 1, 1);
    let spread = _mm_shuffle_epi8(_mm_cvtsi32_si128(bits.cast_signed()), halves);
    let each = _mm_setr_epi8(1, 2, 4, 8, 16, 32, 64, -128, 1, 2, 4, 8, 16, 32, 64, -128);
    _mm_cmpeq_epi8(_mm_and_si128(spread, each), each)
}

/// The bytes of `got`, a pass's symbols a lane each.
#[target_feature(enable = "avx2")]
fn bytes_of<const PER: usize>(got: &[__m128i; PER]) -> [[u8; LANES]; PER] {
    let mut bytes = [[0; LANES]; PER];
    for (into, &pass) in bytes.iter_mut().zip(got) {
        let into: &mut [u8; LANES] = into;
        unsafe { _mm_storeu_si128(into.as_mut_ptr().cast(), pass) };
    }
    bytes
}

/// Writes the first `used` symbols of a block's record from the passes'
/// symbols `got`, `PER` a lane, lane `j`'s at `j * PER` on.
#[target_feature(enable = "avx2")]
fn put<const PER: usize, const STRIDE: usize>(
    record: &mut [u8; STRIDE],
    got: &[__m128i; PER],
    used: usize,
) {
    let mut flat = [0_u8; 2 * LANES];
    let (low, high) = flat.split_at_mut(LANES);
    let (low, high): (&mut [u8], &mut [u8]) = (low, high);
    if PER == 2 {
        let (first, second) = (
            _mm_unpacklo_epi8(got[0], got[1]),
            _mm_unpackhi_epi8(got[0], got[1]),
        );
        unsafe { _mm_storeu_si128(low.as_mut_ptr().cast(), first) };
        unsafe { _mm_storeu_si128(high.as_mut_ptr().cast(), second) };
    } else if PER == 1 {
        unsafe { _mm_storeu_si128(low.as_mut_ptr().cast(), got[0]) };
    }
    if PER <= 2 && used == STRIDE && STRIDE <= flat.len() {
        record.copy_from_slice(&flat[..STRIDE]);
    } else {
        let bytes = bytes_of(got);
        for (place, slot) in record.iter_mut().zip(0..).take(used) {
            *place = bytes[slot % PER][slot / PER];
        }
    }
}

/// Writes the symbols handed over to a block's record that fails: every
/// lane's of the passes before `pass` and of it those of the lanes `done`
/// holds, of `count` lanes.
#[target_feature(enable = "avx2")]
fn put_partial<const PER: usize, const STRIDE: usize>(
    record: &mut [u8; STRIDE],
    got: &[__m128i; PER],
    (count, pass, done): (usize, usize, u32),
) {
    let bytes = bytes_of(got);
    for (place, slot) in record.iter_mut().zip(0..).take(count * PER) {
        let (lane, of) = (slot / PER, slot % PER);
        if of < pass || of == pass && done >> lane & 1 == 1 {
            *place = bytes[of][lane];
        }
    }
}

/// A bit for each of the 16 lanes holding a symbol.
#[target_feature(enable = "avx2")]
fn held_of(eights: &[Eight; 2]) -> u32 {
    let none = splat(NONE);
    let low = bits_of(not(_mm256_cmpeq_epi32(eights[0].symbol, none)));
    let high = bits_of(not(_mm256_cmpeq_epi32(eights[1].symbol, none)));
    low | high << 8
}

/// The words of `table` at each lane's `index`.
///
/// # Safety
///
/// The processor has AVX2, and every lane of `index` is below the length
/// of `table`.
#[target_feature(enable = "avx2")]
unsafe fn gather(table: &[u32], index: __m256i) -> __m256i {
    unsafe { _mm256_i32gather_epi32::<4>(table.as_ptr().cast(), index) }
}

/// The eight words of `words` from `from`.
#[target_feature(enable = "avx2")]
fn load(words: &Words, from: usize) -> __m256i {
    let eight: &[u32; 8] = words[from..from + 8].try_into().unwrap_or(&[0; 8]);
    unsafe { _mm256_loadu_si256(eight.as_ptr().cast()) }
}

/// Puts `value`'s eight words into `words` from `from`.
#[target_feature(enable = "avx2")]
fn store(words: &mut Words, from: usize, value: __m256i) {
    if let Ok(eight) = <&mut [u32; 8]>::try_from(&mut words[from..from + 8]) {
        unsafe { _mm256_storeu_si256(eight.as_mut_ptr().cast(), value) };
    }
}

/// Whether any lane of `mask` is set.
#[target_feature(enable = "avx2")]
fn any(mask: __m256i) -> bool {
    _mm256_testz_si256(mask, mask) == 0
}

/// `value` in every lane.
#[target_feature(enable = "avx2")]
fn splat(value: u32) -> __m256i {
    _mm256_set1_epi32(value.cast_signed())
}

/// The low words of each 64-bit pair set, the high ones clear.
#[target_feature(enable = "avx2")]
fn splat_low() -> __m256i {
    _mm256_setr_epi32(-1, 0, -1, 0, -1, 0, -1, 0)
}

/// Every bit of `value` turned over.
#[target_feature(enable = "avx2")]
fn not(value: __m256i) -> __m256i {
    _mm256_xor_si256(value, splat(u32::MAX))
}

/// `if_set` in the lanes `mask` sets, `otherwise` in the rest.
#[target_feature(enable = "avx2")]
fn pick(mask: __m256i, if_set: __m256i, otherwise: __m256i) -> __m256i {
    _mm256_blendv_epi8(otherwise, if_set, mask)
}

/// All ones in each lane where `a` is below `b` as unsigned words.
#[target_feature(enable = "avx2")]
fn below(a: __m256i, b: __m256i) -> __m256i {
    let sign = splat(0x8000_0000);
    _mm256_cmpgt_epi32(_mm256_xor_si256(b, sign), _mm256_xor_si256(a, sign))
}

/// All ones in the lanes of the eight whose bits `bits` sets.
#[target_feature(enable = "avx2")]
fn mask_of(bits: u32) -> __m256i {
    let each = _mm256_setr_epi32(1, 2, 4, 8, 16, 32, 64, 128);
    _mm256_cmpeq_epi32(_mm256_and_si256(splat(bits), each), each)
}

/// A bit for each of the eight lanes `mask` sets.
#[target_feature(enable = "avx2")]
fn bits_of(mask: __m256i) -> u32 {
    _mm256_movemask_ps(_mm256_castsi256_ps(mask)).cast_unsigned() & 0xFF
}

/// The bits of the first `count` lanes.
const fn lanes_of(count: usize) -> u32 {
    if count >= 32 {
        u32::MAX
    } else {
        (1 << count) - 1
    }
}

/// The lowest eight bits `bits` sets.
const fn lowest_eight(bits: u32) -> u32 {
    let mut rest = bits;
    let mut cleared = 0;
    while cleared < ROUND {
        rest &= rest.wrapping_sub(1);
        cleared += 1;
    }
    bits & !rest
}

/// The lowest `count` bits `bits` sets.
fn lowest(bits: u32, count: u32) -> u32 {
    let mut rest = bits;
    for _ in 0..count {
        rest &= rest.wrapping_sub(1);
    }
    bits & !rest
}

/// Whether the processor has AVX2.
pub(super) fn usable() -> bool {
    std::arch::is_x86_feature_detected!("avx2")
}
