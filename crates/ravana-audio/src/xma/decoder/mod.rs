//! The frames of an XMA2 stream: WMA Pro frames of 512 samples a channel,
//! mono or stereo, each cut into subframes of 512, 256 or 128 samples a
//! channel. A subframe's coefficients come as vectors of small values and
//! then runs and levels, are scaled band by band, go through the inverse
//! transform and overlap the block before. The decoding follows `FFmpeg`'s
//! WMA Pro decoder in what XMA2 asks of it.

mod codes;
mod tables;
mod transform;

use std::sync::OnceLock;

use codes::{Bits, Books, books};

/// Samples a channel of a frame.
pub(super) const FRAME_SAMPLES: usize = 512;

/// Samples a channel of the shortest subframe.
const SHORTEST: usize = 128;

/// Subframe lengths: 512, 256 and 128.
const LENGTHS: usize = 3;

/// Scale factor bands at most.
const BANDS: usize = 29;

/// Subframes of a channel in a frame at most.
const SUBFRAMES: usize = 32;

/// Bits of a frame's length field.
const LENGTH_BITS: u32 = 15;

/// The quantisation exponent of the first precomputed step.
const LOWEST_STEP: i32 = -64;

/// Precomputed quantisation steps.
const STEPS: usize = 320;

/// The scale of bands a stereo subframe does not transform.
const UNTRANSFORMED: f32 = 181.0 / 128.0;

/// Samples a channel keeps for the frame after: half a frame.
const KEPT: usize = FRAME_SAMPLES / 2;

/// One channel's state.
#[derive(Debug, Clone)]
struct Channel {
    /// The length of the last block, which the next one overlaps.
    previous: usize,
    /// Whether the subframe being decoded carries coefficients.
    coded: bool,
    /// The lengths of the frame's subframes.
    lengths: [usize; SUBFRAMES],
    /// How many subframes the frame has.
    subframes: usize,
    /// The subframe being decoded.
    current: usize,
    /// Samples of the frame decoded so far.
    decoded: usize,
    /// The quantisation step.
    step: i32,
    /// Whether scale factors sent earlier in the frame may be resampled.
    reuse: bool,
    /// The step between scale factor values.
    scale_step: i32,
    /// The largest scale factor in use.
    largest: i32,
    /// Two sets of scale factors: the last sent, and one resampled from it.
    scales: [[i32; BANDS]; 2],
    /// The set last sent.
    sent: usize,
    /// The set in use.
    using: usize,
    /// The subframe length the sent set was for, as an index.
    sent_length: usize,
    /// Coefficients coded as vectors.
    vectors: usize,
    /// The subframe's coefficients.
    coefficients: [f32; FRAME_SAMPLES],
    /// The frame's samples, then half a frame overlapping the next one.
    out: [f32; FRAME_SAMPLES + KEPT],
}

impl Channel {
    /// A channel at a stream's start.
    const fn new() -> Self {
        Self {
            previous: FRAME_SAMPLES,
            coded: false,
            lengths: [0; SUBFRAMES],
            subframes: 0,
            current: 0,
            decoded: 0,
            step: 0,
            reuse: false,
            scale_step: 1,
            largest: 0,
            scales: [[0; BANDS]; 2],
            sent: 0,
            using: 0,
            sent_length: 0,
            vectors: 0,
            coefficients: [0.0; FRAME_SAMPLES],
            out: [0.0; FRAME_SAMPLES + KEPT],
        }
    }
}

/// The scale factor bands of each subframe length at a sample rate.
#[derive(Debug, Clone)]
struct Layout {
    /// Bands of each length.
    bands: [usize; LENGTHS],
    /// Each band's first coefficient, then the length, for each length.
    edges: [[usize; BANDS + 1]; LENGTHS],
    /// For a subframe of each length taking scale factors sent for each
    /// length, the band each of its bands takes its factor from.
    resampled: [[[usize; BANDS]; LENGTHS]; LENGTHS],
}

impl Layout {
    /// The bands at `rate` samples a second.
    fn new(rate: u32) -> Self {
        let rate = match rate {
            rate if rate > 44_100 => 48_000,
            rate if rate > 32_000 => 44_100,
            rate if rate > 24_000 => 32_000,
            _ => 24_000,
        };
        let mut bands = [0; LENGTHS];
        let mut edges = [[0; BANDS + 1]; LENGTHS];
        for (size, (count, edges)) in bands.iter_mut().zip(&mut edges).enumerate() {
            let length = FRAME_SAMPLES >> size;
            let mut band = 1;
            for &frequency in tables::CRITICAL_FREQUENCIES.iter().take(BANDS - 1) {
                if edges[band - 1] >= length {
                    break;
                }
                let edge = ((length * 2 * usize::from(frequency)) / rate + 2) & !3;
                if edge > edges[band - 1] {
                    edges[band] = edge;
                    band += 1;
                }
                if edge >= length {
                    break;
                }
            }
            edges[band - 1] = length;
            *count = band - 1;
        }
        let mut resampled = [[[0; BANDS]; LENGTHS]; LENGTHS];
        for (size, by_sent) in resampled.iter_mut().enumerate() {
            for band in 0..bands[size] {
                let middle = ((edges[size][band] + edges[size][band + 1] - 1) << size) >> 1;
                for (sent, from) in by_sent.iter_mut().enumerate() {
                    let mut taken = 0;
                    while taken + 1 < BANDS && (edges[sent][taken + 1] << sent) < middle {
                        taken += 1;
                    }
                    from[band] = taken;
                }
            }
        }
        Self {
            bands,
            edges,
            resampled,
        }
    }
}

/// What the subframe being decoded holds.
#[derive(Debug, Clone, Copy)]
struct Subframe {
    /// Samples a channel.
    length: usize,
    /// Its length as an index: 0 for 512, 1 for 256, 2 for 128.
    size: usize,
    /// Scale factor bands.
    bands: usize,
    /// The channels it holds, by number.
    members: [usize; 2],
    /// How many channels it holds.
    count: usize,
    /// Bits of an escaped run of zero coefficients.
    escape_bits: u32,
    /// Whether the number of coefficients coded as vectors was sent.
    counted: bool,
    /// Whether a stereo subframe's bands are transformed, mid and side.
    joined: bool,
    /// Which bands are.
    joined_bands: [bool; BANDS],
}

/// What a decoder carries from its last frame into the next: each channel's
/// state, the half frame still to be overlapped and the scale factors a
/// later frame may take up again among it.
#[derive(Debug, Clone)]
pub(super) struct Carry {
    /// Channels: 1 or 2.
    channels: usize,
    /// Each channel's state.
    state: [Channel; 2],
}

/// Decodes the frames of one mono or stereo XMA2 stream, in order.
#[derive(Debug, Clone)]
pub(super) struct Decoder {
    /// Channels: 1 or 2.
    channels: usize,
    /// The scale factor bands.
    layout: Layout,
    /// Each channel's state.
    state: [Channel; 2],
}

impl Decoder {
    /// A decoder of `channels` channels, 1 or 2, at `rate` samples a second.
    pub(super) fn new(channels: usize, rate: u32) -> Self {
        Self {
            channels: channels.clamp(1, 2),
            layout: Layout::new(rate),
            state: [Channel::new(), Channel::new()],
        }
    }

    /// Channels: 1 or 2.
    pub(super) const fn channels(&self) -> usize {
        self.channels
    }

    /// What the decoder carries into its next frame, for a stream another
    /// decoder goes on with.
    pub(super) fn carry(&self) -> Carry {
        Carry {
            channels: self.channels,
            state: self.state.clone(),
        }
    }

    /// Goes on from what a decoder of the same channels carried, as if it
    /// had decoded its frames; false, changing nothing, for one of other
    /// channels.
    pub(super) fn resume(&mut self, carry: &Carry) -> bool {
        if carry.channels != self.channels {
            return false;
        }
        self.state.clone_from(&carry.state);
        true
    }

    /// Ends the stream: appends what a frame of silence after the last one
    /// would give, the last block fading out, and starts over.
    pub(super) fn flush(&mut self, pcm: &mut Vec<i16>) {
        let silence = Subframe {
            length: FRAME_SAMPLES,
            size: 0,
            bands: 0,
            members: [0, 1],
            count: self.channels,
            escape_bits: 0,
            counted: false,
            joined: false,
            joined_bands: [false; BANDS],
        };
        self.reconstruct(&silence, KEPT, false);
        self.emit(pcm);
        self.state = [Channel::new(), Channel::new()];
    }

    /// Decodes the frame `data`, `bits` bits from its length field on, and
    /// appends its `FRAME_SAMPLES` samples a channel to `pcm`, interleaved.
    /// A damaged frame gives silence and forgets the blocks before, keeping
    /// the stream's timing.
    ///
    /// # Errors
    ///
    /// Says what was damaged.
    pub(super) fn decode(
        &mut self,
        data: &[u8],
        bits: usize,
        pcm: &mut Vec<i16>,
    ) -> Result<(), &'static str> {
        let mut reader = Bits::new(data, bits);
        let length = reader.read(LENGTH_BITS) as usize;
        let result = self.frame(&mut reader, length);
        if result.is_err() {
            for channel in &mut self.state[..self.channels] {
                channel.out = [0.0; FRAME_SAMPLES + KEPT];
            }
        }
        self.emit(pcm);
        result
    }

    /// Appends the frame's samples to `pcm`, interleaved, and keeps the half
    /// frame after them for the next.
    fn emit(&mut self, pcm: &mut Vec<i16>) {
        let channels = self.channels;
        pcm.reserve(FRAME_SAMPLES * channels);
        for index in 0..FRAME_SAMPLES {
            for channel in &self.state[..channels] {
                pcm.push(sample(channel.out[index]));
            }
        }
        for channel in &mut self.state[..channels] {
            channel.out.copy_within(FRAME_SAMPLES.., 0);
        }
    }

    /// Decodes a frame `length` bits long into the channels' output.
    fn frame(&mut self, bits: &mut Bits<'_>, length: usize) -> Result<(), &'static str> {
        self.tiles(bits)?;
        if self.channels > 1 && bits.bit() && bits.bit() {
            bits.skip(self.channels * self.channels * 4);
        }
        bits.skip(8);
        if bits.bit() {
            for _ in 0..2 {
                if bits.bit() {
                    bits.skip(10);
                }
            }
        }
        for channel in &mut self.state[..self.channels] {
            channel.decoded = 0;
            channel.current = 0;
            channel.reuse = false;
        }
        while !self.subframe(bits)? {}
        if bits.overread() || bits.position > length {
            return Err("a frame read past its end");
        }
        Ok(())
    }

    /// Reads how the frame is cut into subframes, channel by channel.
    fn tiles(&mut self, bits: &mut Bits<'_>) -> Result<(), &'static str> {
        let mut filled = [0; 2];
        let mut holds = [false; 2];
        let mut sharing = self.channels;
        let mut shortest = 0;
        for channel in &mut self.state[..self.channels] {
            channel.subframes = 0;
        }
        let fixed = bits.bit();
        loop {
            for (holds, &filled) in holds.iter_mut().zip(&filled).take(self.channels) {
                *holds = filled == shortest
                    && (fixed
                        || sharing == 1
                        || shortest == FRAME_SAMPLES - SHORTEST
                        || bits.bit());
            }
            let length = subframe_length(bits, shortest)?;
            shortest += length;
            for (index, channel) in self.state[..self.channels].iter_mut().enumerate() {
                if holds[index] {
                    let Some(slot) = channel.lengths.get_mut(channel.subframes) else {
                        return Err("too many subframes");
                    };
                    *slot = length;
                    channel.subframes += 1;
                    filled[index] += length;
                    if filled[index] > FRAME_SAMPLES {
                        return Err("a channel longer than its frame");
                    }
                } else if filled[index] <= shortest {
                    if filled[index] < shortest {
                        sharing = 0;
                        shortest = filled[index];
                    }
                    sharing += 1;
                }
            }
            if shortest >= FRAME_SAMPLES || bits.overread() {
                break;
            }
        }
        if bits.overread() {
            return Err("a damaged tile header");
        }
        Ok(())
    }

    /// Decodes the frame's next subframe; true once it was the last.
    fn subframe(&mut self, bits: &mut Bits<'_>) -> Result<bool, &'static str> {
        let (offset, mut subframe, last) = self.next_subframe()?;
        if bits.bit() {
            let mut fill = bits.read(2) as usize;
            if fill == 0 {
                let count = bits.read(4);
                fill = bits.read(count) as usize + 1;
            }
            bits.skip(fill);
        }
        if bits.bit() {
            return Err("a reserved bit set");
        }
        self.joining(bits, &mut subframe)?;
        let mut coded = false;
        for &member in &subframe.members[..subframe.count] {
            self.state[member].coded = bits.bit();
            coded |= self.state[member].coded;
        }
        if coded {
            self.steps(bits, &mut subframe)?;
            self.scale_factors(bits, &subframe)?;
        }
        for &member in &subframe.members[..subframe.count] {
            if self.state[member].coded && bits.position < bits.end {
                self.coefficients(bits, member, &subframe)?;
            } else {
                self.state[member].coefficients[..subframe.length].fill(0.0);
            }
        }
        self.reconstruct(&subframe, offset + KEPT, coded);
        for &member in &subframe.members[..subframe.count] {
            let channel = &mut self.state[member];
            if channel.current >= channel.subframes {
                return Err("a subframe past the channel's last");
            }
            channel.current += 1;
        }
        if bits.overread() {
            return Err("a subframe read past the frame");
        }
        Ok(last)
    }

    /// Where the next subframe starts, what it holds, and whether it is the
    /// frame's last.
    fn next_subframe(&mut self) -> Result<(usize, Subframe, bool), &'static str> {
        let mut offset = FRAME_SAMPLES;
        let mut length = FRAME_SAMPLES;
        for channel in &self.state[..self.channels] {
            if offset > channel.decoded {
                offset = channel.decoded;
                length = channel.lengths[channel.current.min(SUBFRAMES - 1)];
            }
        }
        let mut members = [0; 2];
        let mut count = 0;
        let mut left = FRAME_SAMPLES * self.channels;
        for (index, channel) in self.state[..self.channels].iter_mut().enumerate() {
            left = left.saturating_sub(channel.decoded);
            if offset == channel.decoded
                && channel.current < channel.subframes
                && length == channel.lengths[channel.current]
            {
                left = left.saturating_sub(length);
                channel.decoded += length;
                members[count] = index;
                count += 1;
            }
        }
        if count == 0 {
            return Err("a subframe of no channel");
        }
        let size = (FRAME_SAMPLES / length).trailing_zeros() as usize;
        let subframe = Subframe {
            length,
            size,
            bands: self.layout.bands[size],
            members,
            count,
            escape_bits: (length - 1).checked_ilog2().unwrap_or(0) + 1,
            counted: false,
            joined: false,
            joined_bands: [false; BANDS],
        };
        Ok((offset, subframe, left == 0))
    }

    /// Reads whether a stereo subframe's channels are coded as mid and side,
    /// and in which bands.
    fn joining(&self, bits: &mut Bits<'_>, subframe: &mut Subframe) -> Result<(), &'static str> {
        if self.channels == 1 {
            return Ok(());
        }
        if bits.bit() {
            return Err("a channel transform bit set");
        }
        if subframe.count == 2 {
            if bits.bit() {
                if bits.bit() {
                    return Err("an unknown channel transform");
                }
            } else {
                subframe.joined = true;
            }
        }
        if subframe.joined {
            if bits.bit() {
                subframe.joined_bands = [true; BANDS];
            } else {
                for band in &mut subframe.joined_bands[..subframe.bands] {
                    *band = bits.bit();
                }
            }
        }
        Ok(())
    }

    /// Reads how many coefficients come as vectors and the channels'
    /// quantisation steps.
    fn steps(&mut self, bits: &mut Bits<'_>, subframe: &mut Subframe) -> Result<(), &'static str> {
        let members = &subframe.members[..subframe.count];
        subframe.counted = bits.bit();
        if subframe.counted {
            let width = subframe.length.div_ceil(4).ilog2() + 1;
            for &member in members {
                let vectors = (bits.read(width) << 2) as usize;
                if vectors > subframe.length {
                    return Err("more vector coefficients than the subframe holds");
                }
                self.state[member].vectors = vectors;
            }
        } else {
            for &member in members {
                self.state[member].vectors = subframe.length;
            }
        }
        let mut step = 90;
        let mut change = bits.signed(6);
        step += change;
        if change == -32 || change == 31 {
            let negative = change == -32;
            let mut more = 0;
            while bits.position + 5 < bits.end {
                change = bits.read(5).cast_signed();
                if change != 31 {
                    break;
                }
                more += 31;
            }
            step += if negative {
                -(more + change)
            } else {
                more + change
            };
        }
        if let [only] = members {
            self.state[*only].step = step;
        } else {
            let width = bits.read(3);
            for &member in members {
                let channel = &mut self.state[member];
                channel.step = step;
                if bits.bit() {
                    channel.step += if width > 0 {
                        bits.read(width).cast_signed() + 1
                    } else {
                        1
                    };
                }
            }
        }
        Ok(())
    }

    /// Reads the scale factors of the subframe's channels: new ones, or
    /// changes to those sent before, resampled to this subframe's bands.
    fn scale_factors(
        &mut self,
        bits: &mut Bits<'_>,
        subframe: &Subframe,
    ) -> Result<(), &'static str> {
        let books = books();
        for &member in &subframe.members[..subframe.count] {
            let resampled = self.layout.resampled[subframe.size][self.state[member].sent_length];
            let channel = &mut self.state[member];
            let target = 1 - channel.sent;
            channel.using = target;
            if channel.reuse {
                let from = channel.scales[channel.sent];
                for (factor, &band) in channel.scales[target][..subframe.bands]
                    .iter_mut()
                    .zip(&resampled)
                {
                    *factor = from[band];
                }
            }
            if channel.current == 0 || bits.bit() {
                if channel.reuse {
                    changes(bits, &mut channel.scales[target][..subframe.bands])?;
                } else {
                    channel.scale_step = bits.read(2).cast_signed() + 1;
                    let mut value = 45 / channel.scale_step;
                    for factor in &mut channel.scales[target][..subframe.bands] {
                        value += books.scales.read(bits);
                        *factor = value;
                    }
                }
                channel.sent = target;
                channel.sent_length = subframe.size;
                channel.reuse = true;
            }
            channel.largest = channel.scales[channel.using][..subframe.bands]
                .iter()
                .copied()
                .max()
                .unwrap_or(0);
        }
        Ok(())
    }

    /// Reads channel `member`'s coefficients: vectors of small values while
    /// they come, then runs of zeros and levels.
    fn coefficients(
        &mut self,
        bits: &mut Bits<'_>,
        member: usize,
        subframe: &Subframe,
    ) -> Result<(), &'static str> {
        let books = books();
        let book = usize::from(bits.bit());
        let channel = &mut self.state[member];
        let length = subframe.length;
        let mut at = 0;
        let mut zeros = 0;
        let mut runs = false;
        while (subframe.counted || !runs) && at + 3 < channel.vectors {
            for value in quad(bits, books) {
                if value == 0 {
                    channel.coefficients[at] = 0.0;
                    zeros += 1;
                    runs |= zeros > length >> 8;
                } else {
                    channel.coefficients[at] = signed(bits, magnitude(value));
                    zeros = 0;
                }
                at += 1;
            }
            if bits.overread() {
                return Err("vector coefficients read past the frame");
            }
        }
        if at < length {
            channel.coefficients[at..length].fill(0.0);
            run_levels(
                bits,
                book,
                &mut channel.coefficients[..length],
                at,
                subframe.escape_bits,
            )?;
        }
        Ok(())
    }

    /// Turns the subframe's coefficients into samples at `at` of each of its
    /// channels' output, or silence where none were coded, and overlaps
    /// them with the blocks before.
    fn reconstruct(&mut self, subframe: &Subframe, at: usize, coded: bool) {
        let length = subframe.length;
        let members = &subframe.members[..subframe.count];
        if coded {
            self.unjoin(subframe);
            let scale = 2.0 / length_float(length) / 32_768.0;
            let edges = &self.layout.edges[subframe.size];
            for &member in members {
                let channel = &mut self.state[member];
                let factors = channel.scales[channel.using];
                let mut scaled = [0_f32; FRAME_SAMPLES];
                for band in 0..subframe.bands {
                    let (start, end) = (edges[band], edges[band + 1].min(length));
                    let exponent =
                        channel.step - (channel.largest - factors[band]) * channel.scale_step;
                    let quantum = quantum(exponent);
                    for (out, &coefficient) in scaled[start..end]
                        .iter_mut()
                        .zip(&channel.coefficients[start..end])
                    {
                        *out = coefficient * quantum;
                    }
                }
                transform::inverse(&scaled[..length], &mut channel.out[at..at + length], scale);
            }
        } else {
            for &member in members {
                self.state[member].out[at..at + length].fill(0.0);
            }
        }
        for &member in members {
            let channel = &mut self.state[member];
            let mut window = channel.previous;
            let mut start = at - window / 2;
            if length < window {
                start += (window - length) / 2;
                window = length;
            }
            transform::overlap(&mut channel.out[start..start + window]);
            channel.previous = length;
        }
    }

    /// Undoes the mid and side coding of a stereo subframe's coefficients.
    fn unjoin(&mut self, subframe: &Subframe) {
        if !subframe.joined || subframe.count != 2 {
            return;
        }
        let edges = &self.layout.edges[subframe.size];
        let [left, right] = &mut self.state;
        for band in 0..subframe.bands {
            let range = edges[band]..edges[band + 1].min(subframe.length);
            let (left, right) = (
                &mut left.coefficients[range.clone()],
                &mut right.coefficients[range],
            );
            if subframe.joined_bands[band] {
                for (mid, side) in left.iter_mut().zip(right) {
                    (*mid, *side) = (*mid - *side, *mid + *side);
                }
            } else {
                for value in left.iter_mut().chain(right) {
                    *value *= UNTRANSFORMED;
                }
            }
        }
    }
}

/// The length of a subframe that may follow `offset` samples of its
/// channel: 512, 256 or 128 samples.
fn subframe_length(bits: &mut Bits<'_>, offset: usize) -> Result<usize, &'static str> {
    if offset == FRAME_SAMPLES - SHORTEST {
        return Ok(SHORTEST);
    }
    let shift = if bits.bit() { 1 + bits.read(1) } else { 0 };
    let length = FRAME_SAMPLES >> shift;
    if length < SHORTEST {
        return Err("a subframe too short");
    }
    Ok(length)
}

/// Reads changes to resampled scale factors as runs and levels.
fn changes(bits: &mut Bits<'_>, factors: &mut [i32]) -> Result<(), &'static str> {
    let book = &books().scale_runs;
    let mut band = 0;
    while band < factors.len() {
        let symbol = book.read(bits);
        let (skip, level, negative) = match usize::try_from(symbol) {
            Ok(0) => {
                let code = bits.read(14);
                ((code & 0x3F) >> 1, (code >> 6).cast_signed(), code & 1 == 0)
            }
            Ok(1) => break,
            Ok(index) => {
                let run = tables::SCALE_RUNS.get(index).copied().unwrap_or(0);
                let level = tables::SCALE_LEVELS.get(index).copied().unwrap_or(0);
                (u32::from(run), i32::from(level), !bits.bit())
            }
            Err(_) => return Err("a scale factor change past the code book"),
        };
        band += skip as usize;
        let Some(factor) = factors.get_mut(band) else {
            return Err("a scale factor change past the bands");
        };
        *factor += if negative { -level } else { level };
        band += 1;
    }
    Ok(())
}

/// Reads four coefficient magnitudes coded as a vector: one code for all
/// four, two for two each, or one each with large values escaped.
fn quad(bits: &mut Bits<'_>, books: &Books) -> [u32; 4] {
    let symbol = books.quads.read(bits);
    if let Ok(packed) = u32::try_from(symbol) {
        return [
            packed >> 12,
            (packed >> 8) & 0xF,
            (packed >> 4) & 0xF,
            packed & 0xF,
        ];
    }
    let mut values = [0; 4];
    for pair in values.as_chunks_mut::<2>().0 {
        match u32::try_from(books.pairs.read(bits)) {
            Ok(packed) => {
                pair[0] = packed >> 4;
                pair[1] = packed & 0xF;
            }
            Err(_) => {
                for value in pair {
                    let single = books.singles.read(bits).cast_unsigned();
                    *value = if single as usize == tables::SINGLE_CODES.len() - 1 {
                        single + bits.large()
                    } else {
                        single
                    };
                }
            }
        }
    }
    values
}

/// Reads the run-level coded coefficients of `coefficients` from `at` on
/// with code book `book`; an escaped run of zeros takes `escape_bits` bits.
fn run_levels(
    bits: &mut Bits<'_>,
    book: usize,
    coefficients: &mut [f32],
    at: usize,
    escape_bits: u32,
) -> Result<(), &'static str> {
    let books = books();
    let (code_book, runs, levels): (_, &[u16], &[f32]) = if book == 1 {
        (
            &books.coefficients[1],
            &tables::COEFFICIENT_RUNS_1,
            &tables::COEFFICIENT_LEVELS_1,
        )
    } else {
        (
            &books.coefficients[0],
            &tables::COEFFICIENT_RUNS_0,
            &tables::COEFFICIENT_LEVELS_0,
        )
    };
    let mask = coefficients.len() - 1;
    let mut offset = at;
    while offset < coefficients.len() {
        let symbol = code_book.read(bits);
        match usize::try_from(symbol) {
            Ok(1) => break,
            Ok(index @ 2..) => {
                offset += usize::from(runs.get(index).copied().unwrap_or(0));
                let level = levels.get(index).copied().unwrap_or(0.0);
                coefficients[offset & mask] = signed(bits, level);
            }
            _ => {
                let level = magnitude(bits.large());
                if bits.bit() {
                    if bits.bit() {
                        if bits.bit() {
                            break;
                        }
                        offset += bits.read(escape_bits) as usize + 4;
                    } else {
                        offset += bits.read(2) as usize + 1;
                    }
                }
                coefficients[offset & mask] = signed(bits, level);
            }
        }
        if bits.overread() {
            return Err("run-level coefficients read past the frame");
        }
        offset += 1;
    }
    Ok(())
}

/// `level`, negative where the next bit is clear.
fn signed(bits: &mut Bits<'_>, level: f32) -> f32 {
    if bits.bit() { level } else { -level }
}

/// A coefficient magnitude as a float, rounded to nearest where it has more
/// than 24 bits.
#[expect(
    clippy::cast_precision_loss,
    reason = "a magnitude past 24 bits rounds as the console's decoder rounds it"
)]
const fn magnitude(value: u32) -> f32 {
    value as f32
}

/// A subframe length as a float.
#[expect(
    clippy::cast_precision_loss,
    reason = "subframes are at most 512 samples"
)]
const fn length_float(length: usize) -> f32 {
    length as f32
}

/// The quantisation step of exponent `exponent`: `10^(exponent / 20)`.
fn quantum(exponent: i32) -> f32 {
    static STEPS_TABLE: OnceLock<[f32; STEPS]> = OnceLock::new();
    let table = STEPS_TABLE.get_or_init(|| {
        std::array::from_fn(|index| {
            let exponent = i32::try_from(index).unwrap_or(0) + LOWEST_STEP;
            power(exponent)
        })
    });
    usize::try_from(exponent - LOWEST_STEP)
        .ok()
        .and_then(|index| table.get(index))
        .copied()
        .unwrap_or_else(|| power(exponent))
}

/// `10^(exponent / 20)` in floats.
#[expect(clippy::cast_precision_loss, reason = "exponents are small integers")]
fn power(exponent: i32) -> f32 {
    10_f32.powf(exponent as f32 / 20.0)
}

/// A sample of the output, from a float in `-1..1`, rounded half away from
/// zero and clamped to 16 bits.
#[expect(
    clippy::cast_possible_truncation,
    reason = "the value is rounded and clamped to 16 bits first"
)]
fn sample(value: f32) -> i16 {
    (value * 32_768.0).round().clamp(-32_768.0, 32_767.0) as i16
}

#[cfg(test)]
mod tests;
