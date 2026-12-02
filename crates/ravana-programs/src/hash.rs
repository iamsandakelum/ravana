//! A fast hasher for tables the translator keys with its own small
//! integers: the boolean store's node and memo tables, its meet cache and
//! the lane form's maps. Each word is mixed in by a rotate, an exclusive
//! or and a multiply. The standard hasher's resistance to chosen keys buys
//! nothing for keys the translator makes itself, and its cost dominated
//! the lane form.

use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasherDefault, Hasher};

/// The multiplier: odd, with well-spread bits.
const SPREAD: u64 = 0x517C_C1B7_2722_0A95;

/// The hasher's state.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct Mixer(u64);

impl Mixer {
    /// Mixes in one word.
    const fn add(&mut self, word: u64) {
        self.0 = (self.0.rotate_left(5) ^ word).wrapping_mul(SPREAD);
    }
}

impl Hasher for Mixer {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        let (words, rest) = bytes.as_chunks::<8>();
        for word in words {
            self.add(u64::from_le_bytes(*word));
        }
        for &byte in rest {
            self.add(u64::from(byte));
        }
    }

    fn write_u8(&mut self, value: u8) {
        self.add(u64::from(value));
    }

    fn write_u16(&mut self, value: u16) {
        self.add(u64::from(value));
    }

    fn write_u32(&mut self, value: u32) {
        self.add(u64::from(value));
    }

    fn write_u64(&mut self, value: u64) {
        self.add(value);
    }

    fn write_usize(&mut self, value: usize) {
        self.add(value as u64);
    }
}

/// A hash map keyed through [`Mixer`].
pub(crate) type FastMap<K, V> = HashMap<K, V, BuildHasherDefault<Mixer>>;

/// A hash set keyed through [`Mixer`].
pub(crate) type FastSet<K> = HashSet<K, BuildHasherDefault<Mixer>>;
