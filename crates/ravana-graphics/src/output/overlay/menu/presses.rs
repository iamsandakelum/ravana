//! Presses for the menu on their way to the overlay's thread: each is
//! stored as a word in a ring of fixed size, one atomic step to claim a
//! slot and one to fill it, tagged with its number, so the overlay's
//! thread reads each once, in order, and never one half written; a reader
//! a whole ring behind skips to the oldest still kept.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use super::Press;

/// Slots in the ring: far more presses than come between two wakes.
const SLOTS: usize = 64;

/// The bits of a word that hold the press; the low bits of its number go
/// above them.
const PRESS_BITS: u32 = 40;

/// The press's bits of a word.
const PRESS_MASK: u64 = (1 << PRESS_BITS) - 1;

/// The number's bits of a word, once shifted down.
const TAG_MASK: u64 = (1 << (64 - PRESS_BITS)) - 1;

/// The bit of a press's word set when a pad made it.
const BY_PAD: u64 = 1 << 5;

/// Where a press's own value starts in its word, above its kind and the
/// pad's bit.
const VALUE_SHIFT: u32 = 6;

/// The presses that carry no value, by their kind less one.
const PLAIN: [Press; 13] = [
    Press::Up,
    Press::Down,
    Press::Left,
    Press::Right,
    Press::PageUp,
    Press::PageDown,
    Press::Home,
    Press::End,
    Press::Accept,
    Press::Back,
    Press::NextPage,
    Press::PreviousPage,
    Press::Erase,
];

/// The kinds of the presses that carry a value.
const LETTER: u64 = 14;

/// The kind of a pointer's move.
const POINT: u64 = 15;

/// The kind of a click.
const CLICK: u64 = 16;

/// The kind of a turn of the wheel.
const WHEEL: u64 = 17;

/// The kind of a character typed into a box of text.
const TYPED: u64 = 18;

/// `press`, made by a pad when `by_pad`, as the low bits of a word.
fn word(press: Press, by_pad: bool) -> u64 {
    let place = |x: u16, y: u16| u64::from(x) | (u64::from(y) << 16);
    let (kind, value) = match press {
        Press::Letter(c) => (LETTER, u64::from(u32::from(c))),
        Press::Typed(c) => (TYPED, u64::from(u32::from(c))),
        Press::Point(x, y) => (POINT, place(x, y)),
        Press::Click(x, y) => (CLICK, place(x, y)),
        Press::Wheel(turn) => (WHEEL, u64::from(turn.cast_unsigned())),
        plain => (
            PLAIN
                .iter()
                .position(|&known| known == plain)
                .map_or(0, |index| u64::try_from(index + 1).unwrap_or(0)),
            0,
        ),
    };
    kind | if by_pad { BY_PAD } else { 0 } | (value << VALUE_SHIFT)
}

/// The press the low bits of a word hold, and whether a pad made it; none
/// for a word of no press.
fn from_word(word: u64) -> Option<(Press, bool)> {
    let kind = word & (BY_PAD - 1);
    let value = (word & PRESS_MASK) >> VALUE_SHIFT;
    let half = |shift: u32| u16::try_from((value >> shift) & 0xFFFF).unwrap_or(0);
    let press = match kind {
        LETTER => Press::Letter(char::from_u32(u32::try_from(value).ok()?)?),
        TYPED => Press::Typed(char::from_u32(u32::try_from(value).ok()?)?),
        POINT => Press::Point(half(0), half(16)),
        CLICK => Press::Click(half(0), half(16)),
        WHEEL => Press::Wheel(u8::try_from(value & 0xFF).ok()?.cast_signed()),
        plain => *PLAIN.get(usize::try_from(plain).ok()?.checked_sub(1)?)?,
    };
    Some((press, word & BY_PAD != 0))
}

/// The slot of press number `at`.
const fn slot(at: usize) -> usize {
    at % SLOTS
}

/// The tag of press number `at`: its number's low bits, from 1.
fn tag(at: usize) -> u64 {
    u64::try_from(at.wrapping_add(1)).unwrap_or(0) & TAG_MASK
}

/// A ring of presses.
#[derive(Debug)]
pub(in super::super) struct Ring {
    /// The words of the presses, each tagged with its number.
    words: [AtomicU64; SLOTS],
    /// Presses stored so far.
    next: AtomicUsize,
}

impl Ring {
    /// An empty ring.
    pub(in super::super) const fn new() -> Self {
        Self {
            words: [const { AtomicU64::new(0) }; SLOTS],
            next: AtomicUsize::new(0),
        }
    }

    /// Stores `press`, made by a pad when `by_pad`.
    pub(in super::super) fn send(&self, press: Press, by_pad: bool) {
        let at = self.next.fetch_add(1, Ordering::Relaxed);
        self.words[slot(at)].store(
            (tag(at) << PRESS_BITS) | word(press, by_pad),
            Ordering::Release,
        );
    }

    /// The presses stored so far.
    fn sent(&self) -> usize {
        self.next.load(Ordering::Acquire)
    }
}

/// A reader of a ring: the number of the next press it reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in super::super) struct Taker {
    /// The next press to read.
    next: usize,
}

impl Taker {
    /// A reader from a ring's first press on.
    pub(in super::super) const fn from_start() -> Self {
        Self { next: 0 }
    }

    /// Adds to `out` the presses of `ring` stored since the last reading,
    /// oldest first, each with whether a pad made it. A slot claimed but
    /// not filled yet ends the reading, to be read the next time; a reader
    /// a whole ring behind starts again from the oldest still kept.
    pub(in super::super) fn take(&mut self, ring: &Ring, out: &mut Vec<(Press, bool)>) {
        let end = ring.sent();
        if end.wrapping_sub(self.next) > SLOTS {
            self.next = end - SLOTS;
        }
        while self.next != end {
            let word = ring.words[slot(self.next)].load(Ordering::Acquire);
            if word >> PRESS_BITS != tag(self.next) {
                break;
            }
            if let Some(press) = from_word(word & PRESS_MASK) {
                out.push(press);
            }
            self.next = self.next.wrapping_add(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;

    use super::{PLAIN, PRESS_BITS, Press, Ring, SLOTS, Taker, from_word, slot, tag, word};

    /// Every press reads back as it was stored, with whether a pad made
    /// it.
    #[test]
    fn words_keep_presses() {
        let mut every: Vec<Press> = PLAIN.to_vec();
        every.extend([
            Press::Letter('a'),
            Press::Letter('9'),
            Press::Letter(' '),
            Press::Typed('É'),
            Press::Point(0, 65_535),
            Press::Click(32_768, 12),
            Press::Wheel(-3),
            Press::Wheel(2),
        ]);
        for press in every {
            for by_pad in [false, true] {
                assert_eq!(from_word(word(press, by_pad)), Some((press, by_pad)));
            }
        }
        assert_eq!(from_word(0), None);
    }

    /// Presses read once each, in order; a slot claimed but not filled
    /// waits for the next reading; a reader a whole ring behind reads the
    /// presses still kept.
    #[test]
    fn reads_presses_once_in_order() {
        let ring = Ring::new();
        let mut taker = Taker::from_start();
        let mut out = Vec::new();
        ring.send(Press::Down, false);
        ring.send(Press::Letter('f'), false);
        ring.send(Press::Accept, true);
        taker.take(&ring, &mut out);
        assert_eq!(
            out,
            [
                (Press::Down, false),
                (Press::Letter('f'), false),
                (Press::Accept, true)
            ]
        );
        out.clear();
        taker.take(&ring, &mut out);
        assert_eq!(out, Vec::new());
        let claimed = ring.next.fetch_add(1, Ordering::Relaxed);
        ring.send(Press::Up, false);
        taker.take(&ring, &mut out);
        assert_eq!(out, Vec::new(), "a claimed slot not filled waits");
        ring.words[slot(claimed)].store(
            (tag(claimed) << PRESS_BITS) | word(Press::Home, false),
            Ordering::Release,
        );
        taker.take(&ring, &mut out);
        assert_eq!(out, [(Press::Home, false), (Press::Up, false)]);
        out.clear();
        for _ in 0..SLOTS * 2 {
            ring.send(Press::Right, false);
        }
        ring.send(Press::Back, false);
        taker.take(&ring, &mut out);
        assert_eq!(out.len(), SLOTS);
        assert_eq!(out.last(), Some(&(Press::Back, false)));
    }
}
