//! The tables a list reads through lists, `RAVANA_TABLE_LISTS`: the list it
//! made of each table, a heap slot for each of the table's descriptors, kept
//! by the table's records until the list is reset, and the words of each
//! call's lists written into the list's upload memory for the card to read,
//! cut a few at a time from one piece, the words of the call before found
//! again where a call's are the same; and the lists the latest bind took,
//! by root slot, for the passes that bind what a call's tables hold. With
//! `RAVANA_THIN_COSTS=1` it also keeps the place each list was made for, by
//! the table's records, so the parts line can count lists made again for
//! the same records at another place.

use std::collections::HashMap;
use std::hash::BuildHasherDefault;
use std::sync::Arc;

use super::scratch::{Piece, Scratch};
use super::tables::{FreshKey, ReadyAt};
use crate::host::Host;
use crate::list::host::Spread;

/// The bytes of upload memory a list takes at a time for its calls' lists.
const PIECE_BYTES: u64 = 4096;

/// What the card address of a call's lists is a multiple of.
const WORDS_ALIGNMENT: u64 = 16;

/// A piece of upload memory a list's calls' lists go into: the piece, the
/// bytes of it used and its bytes.
#[derive(Debug, Clone, Copy)]
struct WordsPiece {
    /// The piece.
    piece: Piece,
    /// The bytes of it used.
    used: u64,
    /// Its bytes.
    size: u64,
}

/// A table's list, with what its views were last made readable at.
type Made = (Arc<[u32]>, Option<ReadyAt>);

/// The tables a list read through lists and the words of its calls' lists,
/// until it is reset.
#[derive(Debug, Default)]
pub struct Listed {
    /// Each table's list, with what its views were last made readable at,
    /// by the table's key, hashed in a few multiplications as each table a
    /// call reads through its list is looked up.
    made: HashMap<FreshKey, Made, BuildHasherDefault<Spread>>,
    /// The piece the words go into.
    piece: Option<WordsPiece>,
    /// The words written last.
    last: Vec<u32>,
    /// Where the words written last lie on the card.
    last_at: u64,
    /// The lists the latest bind took, by root slot.
    latest: Vec<(u8, Arc<[u32]>)>,
    /// With `RAVANA_THIN_COSTS=1`, the place of the table each list was
    /// made for last, by the table's count, records' hash and the list's
    /// writes of title memory.
    by_records: HashMap<(u32, u64, u64), u64>,
}

impl Listed {
    /// The list of the table `key` names, with what its views were last
    /// made readable at, when the list made one.
    pub fn get(&self, key: &FreshKey) -> Option<(Arc<[u32]>, Option<ReadyAt>)> {
        self.made
            .get(key)
            .map(|(words, ready)| (Arc::clone(words), *ready))
    }

    /// Notes `words`, the list of the table `key` names, its views not made
    /// readable yet.
    pub fn insert(&mut self, key: FreshKey, words: Arc<[u32]>) {
        self.made.insert(key, (words, None));
    }

    /// Notes that the views of the table `key` names were made readable at
    /// `ready`.
    pub fn readied(&mut self, key: &FreshKey, ready: ReadyAt) {
        if let Some(entry) = self.made.get_mut(key) {
            entry.1 = Some(ready);
        }
    }

    /// The card address of `words` written for a call to read, into
    /// `scratch`, the list's upload memory on `host`: where the words written
    /// last lie when they are the same, else cut on 16 bytes from the piece
    /// in use, a piece of 4 KiB or of the words' bytes taken when it has no
    /// room. None when no memory can be had.
    pub fn place(&mut self, host: &Host, scratch: &mut Scratch, words: &[u32]) -> Option<u64> {
        if !self.last.is_empty() && self.last == words {
            return Some(self.last_at);
        }
        let bytes = u64::try_from(words.len()).ok()?.checked_mul(4)?;
        let room = self
            .piece
            .filter(|piece| piece.size.saturating_sub(piece.used) >= bytes);
        let mut held = if let Some(held) = room {
            held
        } else {
            let size = bytes.max(PIECE_BYTES);
            WordsPiece {
                piece: scratch.take(host, size)?,
                used: 0,
                size,
            }
        };
        write_words(
            held.piece
                .cpu
                .checked_add(usize::try_from(held.used).ok()?)?,
            words,
        );
        let at = held.piece.gpu + held.used;
        held.used = (held.used + bytes)
            .next_multiple_of(WORDS_ALIGNMENT)
            .min(held.size);
        self.piece = Some(held);
        self.last.clear();
        self.last.extend_from_slice(words);
        self.last_at = at;
        Some(at)
    }

    /// Notes the place of the table `key` names, a list just made for it,
    /// by its records alone, with `RAVANA_THIN_COSTS=1`: whether this list
    /// made a list for the same records at another place before.
    pub fn made_elsewhere(&mut self, key: &FreshKey) -> bool {
        self.by_records
            .insert((key.count, key.hash, key.written), key.handle)
            .is_some_and(|handle| handle != key.handle)
    }

    /// Begins a bind: no list taken yet.
    pub fn begin_bind(&mut self) {
        self.latest.clear();
    }

    /// Notes that the bind took `words` as the list of the table of root
    /// slot `slot`.
    pub fn took(&mut self, slot: u8, words: Arc<[u32]>) {
        self.latest.push((slot, words));
    }

    /// The list of the table of root slot `slot` the latest bind took, when
    /// it took one.
    pub fn taken(&self, slot: u8) -> Option<&[u32]> {
        self.latest
            .iter()
            .find(|&&(root, _)| root == slot)
            .map(|(_, words)| &**words)
    }

    /// Forgets every list and the piece in use, as the list's upload memory
    /// goes back.
    pub fn reset(&mut self) {
        self.made.clear();
        self.piece = None;
        self.last.clear();
        self.latest.clear();
        self.by_records.clear();
    }
}

/// Writes `words` into the upload memory at processor address `at`.
fn write_words(at: usize, words: &[u32]) {
    let out = std::ptr::with_exposed_provenance_mut::<u32>(at);
    unsafe { std::ptr::copy_nonoverlapping(words.as_ptr(), out, words.len()) };
}

#[cfg(test)]
mod tests;
