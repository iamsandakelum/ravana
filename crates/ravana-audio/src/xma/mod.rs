//! The XMA decoder of the audio hardware. The game describes each voice in
//! a 64-byte context of the XMA array: up to two input buffers of packets,
//! an output ring of 256-byte blocks of 16-bit samples, loop points and
//! subframes to skip. Enabled voices are decoded on a thread of Ravana's
//! into their rings as far as the game has read them, as the hardware
//! does, each voice's frames by a decoder of its own that carries the
//! overlap of one frame into the next across its inputs. A voice that runs
//! out of input with an overlap buffer leaves what its decoder carries for
//! the context the game points at the same buffer next, which goes on from
//! it without a seam; one without ends with its last block fading out.
//!
//! The context's words, as the game writes them:
//! 0: input 0 packets (bits 0-11), loops left (12-19, 255 for ever), valid
//!    inputs (20-21), ring blocks (22-26), the write block (27-31);
//! 1: input 1 packets (0-11), the loop end's subframe (12-13), loop start
//!    subframes to skip (17-19), first subframes to skip (24-26), the
//!    sample rate (27-28), stereo (29), output writable (31);
//! 2: the read position in bits (0-25), the error status (26-30), error
//!    (31);
//! 3: the loop start in bits (0-25); 4: the loop end in bits (0-25), the
//!    current input (31); 5 and 6: the inputs' device addresses; 7: the
//!    ring's; 8: the overlap buffer's; 9: the read block (0-4).
//!
//! Ravana's fields share words with the game's: the write block and the
//! loops left with the valid inputs, output writable with input 1's
//! packets. With `RAVANA_XMA_FIELDS` a field is written by compare and
//! exchange, so a write the game makes to the word between Ravana's read
//! and write, an input refilled and marked valid among them, is kept.
//!
//! With `RAVANA_XMA_PENDING` the game's enable or disable of a voice never
//! waits for the decoding pass: it is left with the voice's slot and
//! carried out at once while no other thread holds the slot, else by the
//! pass before it lets the slot go, the pass ending the voice's filling as
//! soon as one is left. Without, the game's thread waits for the slot while
//! the pass decodes frames into the voice's ring.

mod decoder;
mod stream;

use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError, RwLock, TryLockError};
use std::thread::Thread;
use std::time::{Duration, Instant};

use ravana_core::switches::{Flag, Rule};

use crate::{heap, stats};
use decoder::{Carry, Decoder, FRAME_SAMPLES};
use stream::PACKET_BYTES;

/// Samples per channel of a subframe, the unit of skips and loop ends.
const SUBFRAME_SAMPLES: usize = 128;

/// Bytes of an output block.
const BLOCK_BYTES: usize = 256;

/// Samples of an output block.
const BLOCK_SAMPLES: usize = BLOCK_BYTES / 2;

/// Bytes of a context.
const CONTEXT_BYTES: usize = 64;

/// Error status: the input ran out.
const INPUT_INVALID: u32 = 4;

/// Enable one voice.
const ENABLE: u32 = 5;

/// Enable the voices of a bit mask.
const ENABLE_MANY: u32 = 6;

/// Disable one voice.
const DISABLE: u32 = 7;

/// Disable the voices of a bit mask.
const DISABLE_MANY: u32 = 8;

/// Move a voice's read block on.
const ADVANCE_READ: u32 = 18;

/// How long the decoding thread sleeps between passes; a block lasts
/// 2.7 ms at 48 kHz.
const PASS: Duration = Duration::from_millis(2);

/// The sample rates of the context's rate field.
const RATES: [u32; 4] = [24_000, 32_000, 44_100, 48_000];

/// The tag Ravana writes at an overlap buffer's start, before the key of
/// the carry it keeps for it.
const CARRY_TAG: [u8; 4] = *b"RXO1";

/// Bytes of the tag and the key.
const CARRY_BYTES: usize = 8;

/// The most carries kept at once; the oldest goes first.
const CARRIES_KEPT: usize = 256;

/// What voices that ran out of input carry for the contexts after them, by
/// the key in their overlap buffers.
static CARRIES: Mutex<BTreeMap<u32, Carry>> = Mutex::new(BTreeMap::new());

/// The key of the next carry kept.
static NEXT_CARRY: AtomicU32 = AtomicU32::new(1);

/// `RAVANA_XMA_FIELDS`, on unless 0.
static FIELDS: Flag = Flag::new("RAVANA_XMA_FIELDS", Rule::OnUnlessZero);

/// `RAVANA_XMA_PENDING`, on unless 0: the game's enable and disable of a
/// voice are left with its slot, never waiting for the decoding pass.
static PENDING: Flag = Flag::new("RAVANA_XMA_PENDING", Rule::OnUnlessZero);

/// A voice's context words in audio memory, 64-byte aligned.
#[derive(Debug, Clone, Copy)]
struct Context(*mut u32);

impl Context {
    /// Word `index`, which the game writes too.
    fn word<'a>(self, index: usize) -> &'a AtomicU32 {
        unsafe { AtomicU32::from_ptr(self.0.wrapping_add(index)) }
    }

    /// Word `index`.
    fn get(self, index: usize) -> u32 {
        self.word(index).load(Ordering::Acquire)
    }

    /// The `bits` bits of word `index` from bit `shift` on.
    fn field(self, index: usize, shift: u32, bits: u32) -> u32 {
        (self.get(index) >> shift) & ((1 << bits) - 1)
    }

    /// Sets the `bits` bits of word `index` from bit `shift` on, keeping
    /// the others as the game left them, `RAVANA_XMA_FIELDS`.
    fn set_field(self, index: usize, shift: u32, bits: u32, value: u32) {
        let mask = ((1_u32 << bits) - 1) << shift;
        let put = |old: u32| (old & !mask) | ((value << shift) & mask);
        if update(self.word(index), FIELDS.on(), put) {
            stats::field_kept();
        }
    }

    /// Channels: 1 or 2.
    fn channels(self) -> usize {
        1 + self.field(1, 29, 1) as usize
    }

    /// Samples a second.
    fn rate(self) -> u32 {
        RATES[self.field(1, 27, 2) as usize]
    }
}

/// A voice being decoded.
#[derive(Debug)]
struct Voice {
    /// The decoder of its frames: made at its first frame, or at its start
    /// to go on from a voice before it.
    decoder: Option<Box<Decoder>>,
    /// Frames that did not decode, which play as silence.
    damaged: u32,
    /// Samples decoded and not yet written to the ring, interleaved.
    pcm: VecDeque<i16>,
    /// Samples per channel still to drop from the start of what is decoded.
    skip: usize,
    /// Whether both inputs ran out.
    ended: bool,
}

/// A context's voice behind its own lock, and the enable or disable the
/// game left with it.
#[derive(Debug)]
struct Slot {
    /// The voice, while it is enabled.
    voice: Mutex<Option<Voice>>,
    /// [`ENABLE`] or [`DISABLE`], left and not carried out yet; 0 for none.
    pending: AtomicU32,
}

impl Slot {
    /// A slot with no voice and nothing left.
    const fn new() -> Self {
        Self {
            voice: Mutex::new(None),
            pending: AtomicU32::new(0),
        }
    }

    /// The voice, locked, when no other thread holds it.
    fn try_voice(&self) -> Option<MutexGuard<'_, Option<Voice>>> {
        match self.voice.try_lock() {
            Ok(voice) => Some(voice),
            Err(TryLockError::Poisoned(poisoned)) => Some(poisoned.into_inner()),
            Err(TryLockError::WouldBlock) => None,
        }
    }
}

/// The XMA array and its voices.
#[derive(Debug)]
struct Voices {
    /// The array's host address.
    array: usize,
    /// Each context's slot.
    slots: Vec<Slot>,
}

/// The XMA array, set when the context arrays are made.
static VOICES: RwLock<Voices> = RwLock::new(Voices {
    array: 0,
    slots: Vec::new(),
});

/// The decoding thread, once started.
static THREAD: OnceLock<Thread> = OnceLock::new();

/// A slot's voice, locked.
fn lock(slot: &Mutex<Option<Voice>>) -> MutexGuard<'_, Option<Voice>> {
    slot.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Takes the XMA array of `count` contexts at host address `array`.
pub(crate) fn attach(array: usize, count: u32) {
    let mut voices = VOICES.write().unwrap_or_else(PoisonError::into_inner);
    voices.array = array;
    voices.slots = (0..count).map(|_| Slot::new()).collect();
}

/// Lets go of the XMA array.
pub(crate) fn detach() {
    let mut voices = VOICES.write().unwrap_or_else(PoisonError::into_inner);
    voices.array = 0;
    voices.slots.clear();
}

impl Voices {
    /// Context `index`, when the array holds it.
    fn context(&self, index: u32) -> Option<Context> {
        let index = index as usize;
        (self.array != 0 && index < self.slots.len()).then(|| {
            Context(std::ptr::with_exposed_provenance_mut(
                self.array + index * CONTEXT_BYTES,
            ))
        })
    }

    /// Starts voice `index` from its context, as `RAVANA_XMA_PENDING` has
    /// it.
    fn enable(&self, index: u32) {
        self.enable_as(index, PENDING.on());
    }

    /// Starts voice `index` from its context: with `pending` left with its
    /// slot ([`leave`]), else once the slot is free.
    fn enable_as(&self, index: u32, pending: bool) {
        let (Some(context), Some(slot)) = (self.context(index), self.slots.get(index as usize))
        else {
            return;
        };
        context.set_field(2, 26, 6, 0);
        stats::voice_started();
        if pending {
            leave(index, context, slot, ENABLE);
        } else {
            *stats::lock(&slot.voice) = Some(start(index, context));
        }
        wake();
    }

    /// Stops voice `index`, as `RAVANA_XMA_PENDING` has it.
    fn disable(&self, index: u32) {
        self.disable_as(index, PENDING.on());
    }

    /// Stops voice `index`: with `pending` left with its slot
    /// ([`leave`]), else once the slot is free.
    fn disable_as(&self, index: u32, pending: bool) {
        let (Some(context), Some(slot)) = (self.context(index), self.slots.get(index as usize))
        else {
            return;
        };
        if pending {
            leave(index, context, slot, DISABLE);
        } else {
            *stats::lock(&slot.voice) = None;
        }
    }

    /// Moves voice `index`'s read block on by `blocks`, which frees ring
    /// space, counting a read that took every block written.
    fn advance(&self, index: u32, blocks: u32) {
        let (Some(context), Some(slot)) = (self.context(index), self.slots.get(index as usize))
        else {
            return;
        };
        let guard = stats::lock(&slot.voice);
        let size = context.field(0, 22, 5).max(1);
        let read = context.field(9, 0, 5) % size;
        let write = context.field(0, 27, 5) % size;
        let written = unread(read, write, size, context.field(1, 31, 1) == 1);
        context.set_field(9, 0, 5, (read + blocks % size) % size);
        if blocks > 0 {
            if guard.is_some() && blocks >= written {
                stats::ran_dry();
            }
            stats::blocks_read(blocks.min(size));
            context.set_field(1, 31, 1, 1);
        }
        drop(guard);
        wake();
    }

    /// Fills every enabled voice's ring as far as there is room, carrying
    /// out the enable or disable left with its slot before and after.
    fn pump(&self) {
        for (index, slot) in (0_u32..).zip(&self.slots) {
            let Some(context) = self.context(index) else {
                continue;
            };
            let mut voice = lock(&slot.voice);
            settle(index, context, slot, &mut voice);
            if let Some(playing) = voice.as_mut() {
                fill(context, playing, &slot.pending);
            }
            settle(index, context, slot, &mut voice);
        }
    }
}

/// Leaves `command`, [`ENABLE`] or [`DISABLE`], with voice `index`'s
/// `slot`, of `context`, and carries it out at once when no other thread
/// holds the slot; else the decoding pass holding it carries it out before
/// it lets the slot go, counted.
fn leave(index: u32, context: Context, slot: &Slot, command: u32) {
    slot.pending.store(command, Ordering::Release);
    match slot.try_voice() {
        Some(mut voice) => settle(index, context, slot, &mut voice),
        None => stats::left_for_pass(),
    }
}

/// Carries out the enable or disable left with voice `index`'s `slot` on
/// its `voice`, held: a voice started from `context`, or none.
fn settle(index: u32, context: Context, slot: &Slot, voice: &mut Option<Voice>) {
    match slot.pending.swap(0, Ordering::AcqRel) {
        ENABLE => *voice = Some(start(index, context)),
        DISABLE => *voice = None,
        _ => {}
    }
}

/// Voice `index` started from `context`, going on from what a voice before
/// kept for its overlap buffer.
fn start(index: u32, context: Context) -> Voice {
    let decoder = carried(context);
    if decoder.is_some() {
        tracing::debug!(target: "audio", index, "an XMA voice goes on from its overlap buffer");
    }
    Voice {
        decoder,
        damaged: 0,
        pcm: VecDeque::new(),
        skip: context.field(1, 24, 3) as usize * SUBFRAME_SAMPLES,
        ended: false,
    }
}

/// Blocks written and not yet read in a ring of `size` blocks, from its
/// read and write blocks and whether it takes more.
fn unread(read: u32, write: u32, size: u32, writable: bool) -> u32 {
    if !writable && read == write {
        size
    } else {
        (write + size - read) % size
    }
}

/// Writes `change` of `word` into it; true when a write of the game's came
/// between the read and the write. With `exchange` by compare and
/// exchange, changing the word as it then stands until none comes between,
/// so the game's write is kept; without, by a plain read and write, which
/// loses it.
fn update(word: &AtomicU32, exchange: bool, mut change: impl FnMut(u32) -> u32) -> bool {
    let mut old = word.load(Ordering::Acquire);
    if !exchange {
        word.store(change(old), Ordering::Release);
        return false;
    }
    let mut met = false;
    loop {
        match word.compare_exchange_weak(old, change(old), Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => return met,
            Err(now) => {
                met |= now != old;
                old = now;
            }
        }
    }
}

/// Voices enabled now; one being filled or read at the moment counts.
pub(crate) fn enabled() -> usize {
    let voices = VOICES.read().unwrap_or_else(PoisonError::into_inner);
    voices
        .slots
        .iter()
        .filter(|slot| !matches!(slot.voice.try_lock(), Ok(voice) if voice.is_none()))
        .count()
}

/// Carries out an XMA command; false for one that is not an XMA command.
pub(crate) fn command(command: u32, word: &impl Fn(usize) -> Option<u32>) -> bool {
    let voices = VOICES.read().unwrap_or_else(PoisonError::into_inner);
    match command {
        ENABLE => voices.enable(word(0).unwrap_or(u32::MAX)),
        DISABLE => voices.disable(word(0).unwrap_or(u32::MAX)),
        ENABLE_MANY | DISABLE_MANY => {
            for index in 0..u32::try_from(voices.slots.len()).unwrap_or(0) {
                let mask = word(index as usize / 32).unwrap_or(0);
                if mask & (1 << (index % 32)) != 0 {
                    if command == ENABLE_MANY {
                        voices.enable(index);
                    } else {
                        voices.disable(index);
                    }
                }
            }
        }
        ADVANCE_READ => voices.advance(word(0).unwrap_or(u32::MAX), word(1).unwrap_or(0)),
        _ => return false,
    }
    true
}

/// Starts the decoding thread the first time, and has it pass now.
fn wake() {
    THREAD
        .get_or_init(|| {
            std::thread::Builder::new()
                .name(String::from("ravana XMA"))
                .spawn(|| {
                    loop {
                        let started = Instant::now();
                        VOICES.read().unwrap_or_else(PoisonError::into_inner).pump();
                        stats::passed(started);
                        std::thread::park_timeout(PASS);
                    }
                })
                .map_or_else(|_| std::thread::current(), |handle| handle.thread().clone())
        })
        .unpark();
}

/// Writes whole blocks of `voice` into its ring while there is room and
/// no enable or disable is left with its slot, `pending`.
fn fill(context: Context, voice: &mut Voice, pending: &AtomicU32) {
    let size = context.field(0, 22, 5);
    if size == 0 {
        return;
    }
    while context.field(1, 31, 1) == 1 && pending.load(Ordering::Acquire) == 0 {
        for _ in 0..8 {
            if voice.pcm.len() >= BLOCK_SAMPLES || !decode(context, voice) {
                break;
            }
        }
        if voice.pcm.is_empty() || (voice.pcm.len() < BLOCK_SAMPLES && !voice.ended) {
            return;
        }
        let write = context.field(0, 27, 5) % size;
        let address = context
            .get(7)
            .wrapping_add(write * u32::try_from(BLOCK_BYTES).unwrap_or(0));
        let Some(target) = heap::host(address, BLOCK_BYTES) else {
            return;
        };
        let mut block = [0_u8; BLOCK_BYTES];
        for pair in block.as_chunks_mut::<2>().0 {
            pair.copy_from_slice(&voice.pcm.pop_front().unwrap_or(0).to_le_bytes());
        }
        unsafe { target.copy_from_nonoverlapping(block.as_ptr(), BLOCK_BYTES) };
        let write = (write + 1) % size;
        context.set_field(0, 27, 5, write);
        if write == context.field(9, 0, 5) % size {
            context.set_field(1, 31, 1, 0);
        }
    }
}

/// Decodes the next frame of the current input into `voice`; false when
/// nothing is left to decode.
fn decode(context: Context, voice: &mut Voice) -> bool {
    let valid = context.field(0, 20, 2);
    if voice.ended {
        if valid == 0 {
            return false;
        }
        voice.ended = false;
        if context.field(2, 26, 5) == INPUT_INVALID {
            context.set_field(2, 26, 6, 0);
        }
    }
    let channels = context.channels();
    let mut current = context.field(4, 31, 1);
    if valid & (1 << current) == 0 {
        if valid & (1 << (1 - current)) == 0 {
            if let Some(decoder) = voice.decoder.as_mut()
                && !keep(context, decoder)
            {
                let mut tail = Vec::with_capacity(FRAME_SAMPLES * channels);
                decoder.flush(&mut tail);
                voice.pcm.extend(tail);
            }
            voice.ended = true;
            context.set_field(2, 26, 5, INPUT_INVALID);
            context.set_field(2, 31, 1, 1);
            return !voice.pcm.is_empty();
        }
        current = 1 - current;
        context.set_field(4, 31, 1, current);
        context.set_field(2, 0, 26, 0);
    }
    let (address, packets) = if current == 0 {
        (context.get(5), context.field(0, 0, 12))
    } else {
        (context.get(6), context.field(1, 0, 12))
    };
    let length = packets as usize * PACKET_BYTES;
    let Some(start) = heap::host(address & !0x7FF, length) else {
        context.set_field(0, 20 + current, 1, 0);
        return true;
    };
    let input = unsafe { std::slice::from_raw_parts(start.cast_const(), length) };
    let mut at = context.field(2, 0, 26) as usize;
    if at < 32 {
        at = stream::first_frame(input, 0).unwrap_or(32);
    }
    let Some(frame) = stream::read_frame(input, at) else {
        context.set_field(0, 20 + current, 1, 0);
        return true;
    };
    let rate = context.rate();
    let decoder = voice
        .decoder
        .get_or_insert_with(|| Box::new(Decoder::new(channels, rate)));
    if decoder.channels() != channels {
        **decoder = Decoder::new(channels, rate);
    }
    let mut pcm = Vec::with_capacity(FRAME_SAMPLES * channels);
    if let Err(damage) = decoder.decode(&frame.data, frame.bits, &mut pcm) {
        voice.damaged += 1;
        if voice.damaged == 1 {
            tracing::debug!(target: "audio", at, bits = frame.bits, damage, "an XMA frame did not decode; it plays as silence");
        }
    }
    let mut next = frame.next;
    let loops = context.field(0, 12, 8);
    let loop_end = context.field(4, 0, 26) as usize;
    let ends_loop = loop_end != 0
        && (frame.start == loop_end
            || (frame.start < loop_end && frame.next.is_none_or(|after| loop_end < after)));
    let looping = loops > 0 && ends_loop;
    if looping {
        pcm.truncate((context.field(1, 12, 2) as usize + 1) * SUBFRAME_SAMPLES * channels);
        next = Some(context.field(3, 0, 26) as usize);
        if loops != 255 {
            context.set_field(0, 12, 8, loops - 1);
        }
    }
    let skipped = (voice.skip * channels).min(pcm.len());
    voice.skip -= skipped / channels;
    voice.pcm.extend(pcm.get(skipped..).unwrap_or_default());
    if looping {
        voice.skip = context.field(1, 17, 3) as usize * SUBFRAME_SAMPLES;
    }
    if next.is_none() {
        context.set_field(0, 20 + current, 1, 0);
    }
    context.set_field(2, 0, 26, u32::try_from(next.unwrap_or(0)).unwrap_or(0));
    true
}

/// Keeps what `decoder` carries for the context the game points at this
/// one's overlap buffer next; false when it has none.
fn keep(context: Context, decoder: &Decoder) -> bool {
    let Some(buffer) = heap::host_in_block(context.get(8), CARRY_BYTES) else {
        return false;
    };
    let key = NEXT_CARRY.fetch_add(1, Ordering::Relaxed);
    let mut carries = CARRIES.lock().unwrap_or_else(PoisonError::into_inner);
    if carries.len() >= CARRIES_KEPT {
        carries.pop_first();
    }
    carries.insert(key, decoder.carry());
    drop(carries);
    let mut bytes = [0_u8; CARRY_BYTES];
    bytes[..4].copy_from_slice(&CARRY_TAG);
    bytes[4..].copy_from_slice(&key.to_le_bytes());
    unsafe { buffer.copy_from_nonoverlapping(bytes.as_ptr(), CARRY_BYTES) };
    true
}

/// A decoder that goes on from what a voice before kept for the context's
/// overlap buffer, once.
fn carried(context: Context) -> Option<Box<Decoder>> {
    let buffer = heap::host_in_block(context.get(8), CARRY_BYTES)?;
    let mut bytes = [0_u8; CARRY_BYTES];
    unsafe { buffer.copy_to_nonoverlapping(bytes.as_mut_ptr(), CARRY_BYTES) };
    let [tag @ .., k0, k1, k2, k3] = bytes;
    if tag != CARRY_TAG {
        return None;
    }
    unsafe { buffer.write_bytes(0, CARRY_TAG.len()) };
    let carry = CARRIES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(&u32::from_le_bytes([k0, k1, k2, k3]))?;
    let mut decoder = Box::new(Decoder::new(context.channels(), context.rate()));
    decoder.resume(&carry).then_some(decoder)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use std::sync::mpsc::channel;
    use std::time::Duration;

    use super::{Slot, Voices, settle, unread, update};

    /// The write block's bits in word 0.
    const WRITE_BLOCK: u32 = 0x1F << 27;

    /// A ring holds what was written past the read block, all of it when
    /// it takes no more, and none when the game read up to the write block.
    #[test]
    fn counts_unread_blocks() {
        assert_eq!(unread(1, 5, 8, true), 4);
        assert_eq!(unread(6, 2, 8, true), 4);
        assert_eq!(unread(3, 3, 8, true), 0);
        assert_eq!(unread(3, 3, 8, false), 8);
        assert_eq!(unread(0, 0, 1, true), 0);
    }

    /// The write block is written over a valid input the game marks between
    /// the read and the write: by exchange the mark stays and the write is
    /// told met; by a plain read and write the mark is lost.
    #[test]
    fn a_field_write_keeps_a_mark_made_meanwhile() {
        for exchange in [true, false] {
            let word = AtomicU32::new(3 << 27);
            let mut first = true;
            let met = update(&word, exchange, |old| {
                if std::mem::take(&mut first) {
                    word.fetch_or(1 << 20, Ordering::Relaxed);
                }
                (old & !WRITE_BLOCK) | (5 << 27)
            });
            let now = word.load(Ordering::Relaxed);
            assert_eq!(now >> 27, 5);
            assert_eq!(now & (1 << 20) != 0, exchange);
            assert_eq!(met, exchange);
        }
    }

    /// Voices of two contexts laid out in `words`.
    fn voices(words: &mut [u32; 32]) -> Voices {
        Voices {
            array: words.as_mut_ptr().expose_provenance(),
            slots: vec![Slot::new(), Slot::new()],
        }
    }

    /// While the decoding pass holds a voice's slot, the game's enable and
    /// disable return at once, left for the pass, which carries them out
    /// before it lets the slot go; with the slot free they are carried out
    /// at once.
    #[test]
    fn enables_wait_for_no_pass() {
        let mut words = [0_u32; 32];
        let voices = voices(&mut words);
        let (context, slot) = (voices.context(0).unwrap(), &voices.slots[0]);
        std::thread::scope(|scope| {
            let mut pass = slot.voice.lock().unwrap();
            for (enable, started) in [(true, true), (false, false)] {
                let (told, heard) = channel();
                let game = &voices;
                scope.spawn(move || {
                    if enable {
                        game.enable_as(0, true);
                    } else {
                        game.disable_as(0, true);
                    }
                    told.send(()).unwrap();
                });
                heard.recv_timeout(Duration::from_secs(5)).unwrap();
                assert_eq!(pass.is_some(), !started);
                settle(0, context, slot, &mut pass);
                assert_eq!(pass.is_some(), started);
            }
        });
        voices.enable_as(0, true);
        assert!(slot.voice.lock().unwrap().is_some());
        voices.disable_as(0, true);
        assert!(slot.voice.lock().unwrap().is_none());
    }

    /// Without leaving them with the slot, the game's enable waits for the
    /// decoding pass to let the slot go.
    #[test]
    fn enables_wait_for_the_pass_without_leaving() {
        let mut words = [0_u32; 32];
        let voices = voices(&mut words);
        let slot = &voices.slots[1];
        std::thread::scope(|scope| {
            let pass = slot.voice.lock().unwrap();
            let (told, heard) = channel();
            let game = &voices;
            scope.spawn(move || {
                game.enable_as(1, false);
                told.send(()).unwrap();
            });
            assert!(heard.recv_timeout(Duration::from_millis(100)).is_err());
            drop(pass);
            heard.recv_timeout(Duration::from_secs(5)).unwrap();
        });
        assert!(slot.voice.lock().unwrap().is_some());
    }

    /// A thread flipping input 1's valid bit 100,000 times while another
    /// writes the write block over and over loses none of its flips.
    #[test]
    fn field_writes_lose_no_flip() {
        let word = AtomicU32::new(0);
        let done = AtomicBool::new(false);
        let lost = std::thread::scope(|scope| {
            scope.spawn(|| {
                let mut block = 0;
                while !done.load(Ordering::Relaxed) {
                    block = (block + 1) % 32;
                    update(&word, true, |old| (old & !WRITE_BLOCK) | (block << 27));
                }
            });
            let mut set = false;
            let mut lost = 0;
            for _ in 0..100_000 {
                let before = word.fetch_xor(1 << 21, Ordering::AcqRel) & (1 << 21) != 0;
                lost += u32::from(before != set);
                set = !before;
            }
            done.store(true, Ordering::Relaxed);
            lost
        });
        assert_eq!(lost, 0);
    }
}
