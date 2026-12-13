//! What a drain sends for the tokens, in the order queued, and the texture
//! each token shows. A token's new texture that no drain has sent waits
//! behind the one it shows until the drain that sends its copies, so a slot
//! made meanwhile shows a texture whose copies are ahead of every list sent
//! after it; one sent before, or the first at its token, shows at once. A
//! slot only lists recorded from now on read may show the newest texture,
//! sent or not, as the drain ahead of their submission sends its copies.
//! The entry and the ops a completion queues are put in together, under
//! the queue's one lock, so a drain takes both or neither. A slot shows a
//! token's texture only once its copies are ahead of every list that can
//! read the slot: sent, and every submission before its drain's finished;
//! until then it shows the texture shown before, and the slots of a token
//! whose texture changed are made again once the new one is so.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use super::super::sizes::Placed;
use super::detile::{Levels, Staging};

/// What a drain puts on the queue for the tokens.
#[derive(Debug)]
pub enum Op {
    /// Detiled pieces into a change's texture.
    Upload {
        /// The texture.
        into: Arc<Levels>,
        /// The upload memory holding the pieces, shared with a loaded
        /// token's readers until a drain sends it.
        staging: Arc<Staging>,
        /// Per host subresource, its footprint in the upload memory.
        copies: Vec<(u32, Placed)>,
    },
    /// Levels a change keeps, from the texture its token showed into the
    /// change's own.
    Copy {
        /// The texture the token showed.
        from: Arc<Levels>,
        /// The change's texture.
        into: Arc<Levels>,
        /// The source and destination subresources.
        pairs: Vec<(u32, u32)>,
    },
    /// The token shows `levels` from now on, after the copies before it.
    Shows {
        /// The token.
        token: u64,
        /// Its texture from now on.
        levels: Arc<Levels>,
    },
}

/// A texture a token shows: the first title level it holds once complete,
/// and the texture.
#[derive(Debug, Clone)]
pub struct Showing {
    /// The first title level the change that made it holds.
    pub first: u32,
    /// The texture.
    pub levels: Arc<Levels>,
}

/// Whether the copies into `levels` are ahead of every list that can read
/// a slot made now, the card having finished every submission to
/// `finished`: sent, and every submission before its drain's finished.
pub fn ahead_of_readers(levels: &Levels, finished: u64) -> bool {
    let sent = levels.sent();
    sent != 0 && finished.saturating_add(1) >= sent
}

/// A token's entry: the texture its slots show once it is ahead of their
/// readers, those shown before it that slots may still show, and the
/// textures exchanged after it that no drain has sent yet, oldest first.
#[derive(Debug)]
struct Entry {
    /// The texture its slots show.
    shown: Showing,
    /// Textures shown before it, newest last, until its slots are made
    /// again.
    before: Vec<Showing>,
    /// Textures waiting for the drain that sends their copies.
    waiting: Vec<Showing>,
}

/// The ops waiting for the next drain, every token's entry, and the tokens
/// whose slots are to be made again once their texture is ahead of their
/// readers.
#[derive(Debug, Default)]
pub(super) struct Queue {
    /// The ops, in the order queued.
    ops: Vec<Op>,
    /// The entries, by token.
    entries: HashMap<u64, Entry>,
    /// The tokens whose slots wait to be made again.
    due: HashSet<u64>,
}

impl Queue {
    /// `showing` is `token`'s texture from now on, after `ops`: the entry
    /// first, then the ops and the [`Op::Shows`] that ends them. A texture
    /// no drain has sent waits behind an entry the token has; one sent
    /// before, or the first at the token, is its entry at once, those
    /// waiting before it passed over. Whether it waits.
    pub(super) fn exchange(&mut self, token: u64, showing: Showing, mut ops: Vec<Op>) -> bool {
        ops.push(Op::Shows {
            token,
            levels: Arc::clone(&showing.levels),
        });
        let waits = showing.levels.sent() == 0 && self.entries.contains_key(&token);
        if waits {
            if let Some(entry) = self.entries.get_mut(&token) {
                entry.waiting.push(showing);
            }
        } else {
            let before = self.entries.remove(&token).map_or_else(Vec::new, |old| {
                let mut before = old.before;
                before.push(old.shown);
                before
            });
            self.entries.insert(
                token,
                Entry {
                    shown: showing,
                    before,
                    waiting: Vec::new(),
                },
            );
            self.due.insert(token);
        }
        self.ops.extend(ops);
        waits
    }

    /// Queues `op` after those waiting.
    pub(super) fn push(&mut self, op: Op) {
        self.ops.push(op);
    }

    /// Takes the ops waiting, in their order.
    pub(super) fn take(&mut self) -> Vec<Op> {
        std::mem::take(&mut self.ops)
    }

    /// Takes the first ops waiting, in their order: at least `most` of
    /// them where as many wait, and on to the end of the exchange the last
    /// belongs to, its [`Op::Shows`], so a texture is never shown apart
    /// from the copies before it.
    pub(super) fn take_front(&mut self, most: usize) -> Vec<Op> {
        let mut end = most.min(self.ops.len());
        while end < self.ops.len() && end > 0 && !matches!(self.ops[end - 1], Op::Shows { .. }) {
            end += 1;
        }
        self.ops.drain(..end).collect()
    }

    /// Puts `ops`, taken by a drain that could not send them, back ahead of
    /// those queued since, in their order.
    pub(super) fn put_back(&mut self, ops: Vec<Op>) {
        let newer = std::mem::replace(&mut self.ops, ops);
        self.ops.extend(newer);
    }

    /// Whether ops are waiting.
    pub(super) fn has_ops(&self) -> bool {
        !self.ops.is_empty()
    }

    /// A drain sent the copies of `levels`: waiting behind `token`'s entry,
    /// it is the entry now, the texture shown before it kept for the slots
    /// that show it until they are made again, and those that waited
    /// before it are passed over; one waiting after it stays for the drain
    /// that sends it. Whether the entry changed.
    pub(super) fn sent(&mut self, token: u64, levels: &Arc<Levels>) -> bool {
        let Some(entry) = self.entries.get_mut(&token) else {
            return false;
        };
        let Some(at) = entry
            .waiting
            .iter()
            .position(|waiting| Arc::ptr_eq(&waiting.levels, levels))
        else {
            return false;
        };
        let mut ahead: Vec<Showing> = entry.waiting.drain(..=at).collect();
        let Some(showing) = ahead.pop() else {
            return false;
        };
        let old = std::mem::replace(&mut entry.shown, showing);
        entry.before.push(old);
        self.due.insert(token);
        true
    }

    /// `token` was released: its entry, and the textures waiting behind
    /// it, leave.
    pub(super) fn released(&mut self, token: u64) {
        self.entries.remove(&token);
        self.due.remove(&token);
    }

    /// The texture `token`'s slots show.
    pub(super) fn shown(&self, token: u64) -> Option<Showing> {
        self.entries.get(&token).map(|entry| entry.shown.clone())
    }

    /// The texture a slot of `token` made now shows, the card having
    /// finished every submission to `finished`: the newest of the one its
    /// entry shows and those shown before it whose copies are ahead of
    /// every reader; none while none is.
    pub(super) fn readable(&self, token: u64, finished: u64) -> Option<Showing> {
        let entry = self.entries.get(&token)?;
        std::iter::once(&entry.shown)
            .chain(entry.before.iter().rev())
            .find(|showing| ahead_of_readers(&showing.levels, finished))
            .cloned()
    }

    /// For a slot of `token` read only by lists recorded from now on: its
    /// newest texture, the last waiting for the drain that sends its copies
    /// or else the one its entry shows, whose copies are queued for, or sent
    /// by, a drain ahead of those lists; and, should that one have no host
    /// texture, the newest of the one its entry shows and those shown
    /// before it that has one.
    pub(super) fn newest(&self, token: u64) -> Option<(Showing, Option<Showing>)> {
        let entry = self.entries.get(&token)?;
        let newest = entry.waiting.last().unwrap_or(&entry.shown).clone();
        let made = std::iter::once(&entry.shown)
            .chain(entry.before.iter().rev())
            .find(|showing| showing.levels.made().is_some())
            .cloned();
        Some((newest, made))
    }

    /// The tokens whose slots are to be made again now, the card having
    /// finished every submission to `finished`: those whose shown texture
    /// is ahead of every reader, each with the textures shown before it,
    /// which their slots may show, let go by the entry.
    pub(super) fn due(&mut self, finished: u64) -> Vec<(u64, Vec<Showing>)> {
        let mut ready = Vec::new();
        let entries = &mut self.entries;
        self.due.retain(|token| {
            let Some(entry) = entries.get_mut(token) else {
                return false;
            };
            if !ahead_of_readers(&entry.shown.levels, finished) {
                return true;
            }
            ready.push((*token, std::mem::take(&mut entry.before)));
            false
        });
        ready
    }

    /// Textures waiting behind entries for their drains.
    pub(super) fn waiting(&self) -> usize {
        self.entries.values().map(|entry| entry.waiting.len()).sum()
    }
}
