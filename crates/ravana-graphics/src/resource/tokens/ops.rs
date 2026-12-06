//! What a drain sends for the tokens, in the order queued, and the texture
//! each token shows. A token's new texture that no drain has sent waits
//! behind the one it shows until the drain that sends its copies, so a slot
//! made meanwhile shows a texture whose copies are ahead of every list sent
//! after it; one sent before, or the first at its token, shows at once.
//! The entry and the ops a completion queues are put in together, under
//! the queue's one lock, so a drain takes both or neither.

use std::collections::HashMap;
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
        /// The upload memory holding the pieces.
        staging: Staging,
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

/// A token's entry: the texture its slots show, and the textures exchanged
/// after it that no drain has sent yet, oldest first.
#[derive(Debug)]
struct Entry {
    /// The texture its slots show.
    shown: Showing,
    /// Textures waiting for the drain that sends their copies.
    waiting: Vec<Showing>,
}

/// The ops waiting for the next drain, and every token's entry.
#[derive(Debug, Default)]
pub(super) struct Queue {
    /// The ops, in the order queued.
    ops: Vec<Op>,
    /// The entries, by token.
    entries: HashMap<u64, Entry>,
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
            self.entries.insert(
                token,
                Entry {
                    shown: showing,
                    waiting: Vec::new(),
                },
            );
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

    /// Whether ops are waiting.
    pub(super) fn has_ops(&self) -> bool {
        !self.ops.is_empty()
    }

    /// A drain sent the copies of `levels`: waiting behind `token`'s entry,
    /// it is the entry now, and those that waited before it are passed
    /// over; one waiting after it stays for the drain that sends it.
    /// Whether the entry changed.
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
        match ahead.pop() {
            Some(showing) => {
                entry.shown = showing;
                true
            }
            None => false,
        }
    }

    /// `token` was released: its entry, and the textures waiting behind
    /// it, leave.
    pub(super) fn released(&mut self, token: u64) {
        self.entries.remove(&token);
    }

    /// The texture `token`'s slots show.
    pub(super) fn shown(&self, token: u64) -> Option<Showing> {
        self.entries.get(&token).map(|entry| entry.shown.clone())
    }

    /// Textures waiting behind entries for their drains.
    pub(super) fn waiting(&self) -> usize {
        self.entries.values().map(|entry| entry.waiting.len()).sum()
    }
}
