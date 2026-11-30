//! The rANS lanes and the schedule that hands them the stream's bytes.
//!
//! Each lane reads fragments: a header byte (bits 7-6 shrink the lane's
//! alphabet, bits 3-0 pick one of its 16 models, bit 4 resets the state at
//! the fragment's end, bit 5 makes the length two bytes), a length, then
//! that many payload bytes, which a state below 2^24 takes one at a time.
//! A state above 2^24 decodes a symbol; one at exactly 2^24 waits.
//!
//! Each round the lanes step in order, and those wanting a byte take the
//! stream's next ones, eight at most between them; a lane that wanted one
//! after the eighth waits a round. A lane holding a symbol hands it over
//! unless it has already handed one over in this pass; once every lane has,
//! the pass ends and the next starts.

use super::Error;
use super::tables::Model;

/// The state rANS keeps at or above; below it a lane takes a byte.
const LOW: u32 = 1 << 24;

/// The bytes the lanes take between them in one round.
const ROUND: usize = 8;

/// Rounds without a byte taken or a symbol handed over before the stream
/// counts as ended.
const IDLE_ROUNDS: u32 = 3;

/// The header bit that resets the state when the fragment ends.
const RESET: u8 = 0x10;

/// The header bit that makes the length two bytes.
const LONG: u8 = 0x20;

/// What a lane reads next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// A fragment's header byte.
    Header,
    /// Its length, or its length's low byte.
    Length,
    /// Its length's high byte.
    LongLength,
    /// Its payload.
    Payload,
}

/// One lane.
#[derive(Debug, Clone, Copy)]
struct Lane {
    /// Its symbols' bits less one at the full alphabet.
    width: u8,
    /// What it reads next.
    phase: Phase,
    /// The fragment's model.
    model: u8,
    /// The fragment's header byte: bit 4 resets the state when the
    /// fragment ends, bit 5 makes its length two bytes.
    header: u8,
    /// The rANS state.
    state: u32,
    /// Payload bytes the fragment has left.
    left: u32,
    /// The byte it took and has not used.
    latch: Option<u8>,
    /// The symbol it decoded and has not handed over.
    symbol: Option<u8>,
    /// Whether it wants a byte.
    hungry: bool,
    /// Whether it sits out the next round.
    stalled: bool,
}

impl Lane {
    /// A lane of `width` at the stream's start.
    const fn new(width: u8) -> Self {
        Self {
            width,
            phase: Phase::Header,
            model: 0,
            header: 0,
            state: 0,
            left: 0,
            latch: None,
            symbol: None,
            hungry: true,
            stalled: false,
        }
    }

    /// One step: uses the byte it took for the fragment's header or
    /// length, or in its payload takes the byte while the state is low and
    /// decodes at most one symbol.
    #[inline]
    fn step(&mut self, models: &[Model; 128]) {
        if self.phase != Phase::Payload {
            let Some(byte) = self.latch.take() else {
                return;
            };
            self.hungry = true;
            match self.phase {
                Phase::Header => {
                    let group = self.width.wrapping_sub(byte >> 6) & 7;
                    self.model = group * 16 + (byte & 15);
                    self.header = byte;
                    self.left = 0;
                    self.phase = Phase::Length;
                }
                Phase::Length if self.header & LONG != 0 => {
                    self.left = u32::from(byte);
                    self.phase = Phase::LongLength;
                }
                Phase::Length => {
                    self.left = u32::from(byte) + 1;
                    self.phase = Phase::Payload;
                }
                Phase::LongLength | Phase::Payload => {
                    self.left = (u32::from(byte) << 8 | self.left) + 257;
                    self.phase = Phase::Payload;
                }
            }
            return;
        }
        let mut state = self.state;
        if state < LOW
            && let Some(byte) = self.latch.take()
        {
            self.left = self.left.wrapping_sub(1);
            state = state << 8 | u32::from(byte);
        }
        self.hungry = self.left != 0 && self.latch.is_none();
        if state > LOW {
            let (symbol, next) = models[usize::from(self.model & 127)].decode(state);
            self.state = next;
            self.symbol = Some(symbol);
        } else if self.left != 0 {
            self.state = state;
        } else {
            self.phase = Phase::Header;
            self.hungry = self.latch.is_none();
            if self.header & RESET != 0 {
                self.state = 0;
            }
        }
    }
}

/// Where the schedule takes the bytes it hands to the lanes.
pub(super) trait Source {
    /// The next byte, for lane `lane`; `None` once the stream ends.
    fn next(&mut self, lane: usize) -> Option<u8>;
}

/// A whole stream in memory, read in order.
#[derive(Debug)]
pub(super) struct Stream<'s> {
    /// The stream.
    bytes: &'s [u8],
    /// The next byte of it to hand out.
    at: usize,
}

impl<'s> Stream<'s> {
    /// The stream `bytes` from its start.
    pub(super) const fn new(bytes: &'s [u8]) -> Self {
        Self { bytes, at: 0 }
    }
}

impl Source for Stream<'_> {
    /// The next byte of the stream, whichever lane takes it.
    #[inline]
    fn next(&mut self, _lane: usize) -> Option<u8> {
        let byte = self.bytes.get(self.at).copied();
        self.at += usize::from(byte.is_some());
        byte
    }
}

/// The lanes of one stream, and where the schedule takes their bytes.
#[derive(Debug)]
pub(super) struct Schedule<S, const N: usize> {
    /// The lanes.
    lanes: [Lane; N],
    /// Where the bytes come from.
    source: S,
}

impl<S: Source, const N: usize> Schedule<S, N> {
    /// The lanes of `widths` at the start of `source`.
    pub(super) fn new(widths: [u8; N], source: S) -> Self {
        Self {
            lanes: widths.map(Lane::new),
            source,
        }
    }

    /// Where the bytes come from.
    #[cfg(test)]
    pub(super) fn into_source(self) -> S {
        self.source
    }

    /// Fills each of `records` with one block's symbols: `PER` from each
    /// lane in turn, lane `j`'s at `j * PER` on.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Stream`] when the stream ends before the records
    /// are full.
    pub(super) fn fill<const PER: usize, const STRIDE: usize>(
        &mut self,
        models: &[Model; 128],
        records: &mut [[u8; STRIDE]],
    ) -> Result<(), Error> {
        let full = (1_u32 << N) - 1;
        let (mut block, mut pass, mut done, mut idle) = (0, 0, 0_u32, 0);
        while block < records.len() {
            let mut taken = 0;
            let mut moved = false;
            for (lane, at) in self.lanes.iter_mut().zip(0..) {
                let bit = 1_u32 << at;
                let before = taken;
                if !lane.stalled {
                    lane.step(models);
                }
                let waiting = lane.symbol.is_some() && done & bit != 0;
                if lane.hungry
                    && !waiting
                    && taken < ROUND
                    && let Some(byte) = self.source.next(at)
                {
                    lane.latch = Some(byte);
                    taken += 1;
                }
                lane.stalled = (lane.hungry && before >= ROUND) || waiting;
                if !lane.stalled
                    && let Some(symbol) = lane.symbol.take()
                {
                    records[block][at * PER + pass] = symbol;
                    done |= bit;
                    moved = true;
                }
            }
            if done == full {
                done = 0;
                moved = true;
                pass += 1;
                if pass == PER {
                    pass = 0;
                    block += 1;
                }
            }
            idle = if taken > 0 || moved { 0 } else { idle + 1 };
            if idle > IDLE_ROUNDS {
                return Err(Error::Stream);
            }
        }
        Ok(())
    }
}
