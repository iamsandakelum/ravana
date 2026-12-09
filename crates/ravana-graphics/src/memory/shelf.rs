//! Small copies cut from shared buffers, unless `RAVANA_SMALL_COPIES=0`.
//! A copy of a buffer object (`super::uploaded`) or of a buffer taken as
//! the card's (`super::taken`) was a buffer of its own, and the card takes
//! a buffer's memory in steps of 64 KiB: in play 2,965 objects' copies
//! held 72 MiB in 240 MiB and 3,316 takes' copies 270 MiB in 463 MiB. A
//! copy of 512 KiB or less is now a piece of a 4 MiB buffer of its shelf
//! instead, its bytes rounded up to 256, a constant view's step, and its
//! start a multiple of 1,536: so a
//! placed footprint's 512 bytes, a constant view's 256, a raw view's 16 and
//! a typed view's element, twelve bytes at the widest that is no power of
//! two, fall where they fell in a buffer of its own. The last 64 KiB of
//! each buffer go to no piece, so a root constant view, which reads 64 KiB
//! wherever it starts, binds in place in any piece as it did in a buffer of
//! the copy's own, reading the bytes after the copy there where it read
//! zeros. A piece goes on the first buffer with room for it, a buffer
//! made for it where none has; one let go rests until the card has
//! finished every submission given a value by then, and a buffer left with
//! no piece goes, but for one kept empty for the next. A piece of bytes no
//! piece held before holds the zeros its buffer was made with, as a buffer
//! of its own would; any other holds what the last one there left, which
//! its maker writes over before anything reads it.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use ravana_core::switches::{Flag, Rule};

use super::factory::{self, Buffer, Kind};
use crate::host::Host;
use crate::resource::pool::Ranges;

/// The bytes of each buffer of a shelf.
pub const BLOCK: u64 = 4 << 20;

/// The bytes at the end of each buffer no piece takes: a root constant
/// view's 64 KiB from anywhere in a piece stays in the buffer.
const TAIL: u64 = 64 << 10;

/// The most bytes a copy cut from a shelf asks for.
const MOST: u64 = 512 << 10;

/// The step a piece's start is on: a multiple of 512 and of 12.
const ALIGN: u64 = 1536;

/// The step a piece's bytes are rounded up to: a constant view's.
const STEP: u64 = 256;

/// Whether small copies are cut from shelves: `RAVANA_SMALL_COPIES`, on
/// unless 0.
static ON: Flag = Flag::new("RAVANA_SMALL_COPIES", Rule::OnUnlessZero);

/// Whether a copy of `length` bytes is cut from a shelf: small copies on,
/// and from one byte to 512 KiB.
pub fn takes(length: u64) -> bool {
    ON.on() && length != 0 && length <= MOST
}

/// Buffers of one kind that small copies are cut from.
#[derive(Debug)]
pub struct Shelf {
    /// The kind of its buffers.
    kind: Kind,
    /// Its buffers and the pieces resting.
    held: Mutex<Held>,
}

/// A shelf's buffers, by place, and the pieces given back resting, in the
/// order given.
#[derive(Debug)]
struct Held {
    /// Each buffer with its free ranges; none at a place let go.
    blocks: Vec<Option<Block>>,
    /// The pieces given back, not cut again yet.
    resting: VecDeque<Rest>,
}

/// One of a shelf's buffers, its free ranges and how far pieces reached.
#[derive(Debug)]
struct Block {
    /// The buffer.
    buffer: Buffer,
    /// Its free ranges.
    free: Ranges,
    /// The end of the furthest piece ever cut from it: past it the buffer
    /// still holds the zeros it was made with.
    reached: u64,
}

/// A piece given back: its buffer's place, start and bytes, and the value
/// of the submission the card must have finished before it is cut again.
#[derive(Debug, Clone, Copy)]
struct Rest {
    /// Its buffer's place.
    block: usize,
    /// Its first byte in the buffer.
    start: u64,
    /// Its bytes.
    len: u64,
    /// The submission's value.
    stamp: u64,
}

/// A piece's hold on its place in a shelf's buffer: given back to rest
/// once the last clone of its [`Buffer`] is gone.
pub struct Lease {
    /// The shelf.
    shelf: &'static Shelf,
    /// Its buffer's place.
    block: usize,
    /// Its first byte in the buffer.
    start: u64,
    /// Its bytes.
    len: u64,
}

impl std::fmt::Debug for Lease {
    /// The piece's buffer place, start and bytes, not the whole shelf.
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Lease")
            .field("block", &self.block)
            .field("start", &self.start)
            .field("len", &self.len)
            .finish_non_exhaustive()
    }
}

impl Drop for Lease {
    /// Gives the piece back to rest until the card has finished every
    /// submission given a value by now.
    fn drop(&mut self) {
        self.shelf.give(Rest {
            block: self.block,
            start: self.start,
            len: self.len,
            stamp: crate::host::numbered(),
        });
    }
}

impl Shelf {
    /// A shelf of buffers of `kind`, none made yet.
    pub const fn new(kind: Kind) -> Self {
        Self {
            kind,
            held: Mutex::new(Held {
                blocks: Vec::new(),
                resting: VecDeque::new(),
            }),
        }
    }

    /// A piece of `length` bytes on `host` for a copy, its card and
    /// processor addresses and bytes the piece's, its start in the shelf's
    /// buffer kept as its `at`, and whether it holds zeros, no piece having
    /// held its bytes before; a buffer made for it where none has room,
    /// counted in the ledger at the caller's line. None while
    /// `RAVANA_SMALL_COPIES=0`, for nothing or more than 512 KiB, or
    /// where no buffer can be made: the caller then makes its own.
    #[track_caller]
    pub fn cut(&'static self, host: &Host, length: u64) -> Option<(Buffer, bool)> {
        if !takes(length) {
            return None;
        }
        let len = length.next_multiple_of(STEP);
        let finished = host.finished();
        {
            let mut held = self.lock();
            held.reclaim(finished);
            if let Some((block, start)) = held.place(len) {
                return held.piece(self, block, (start, len));
            }
        }
        let made = factory::make(host, self.kind, BLOCK)?;
        let mut held = self.lock();
        let block = held.add(made);
        let start = held
            .blocks
            .get_mut(block)?
            .as_mut()?
            .free
            .take(len, ALIGN)?;
        held.piece(self, block, (start, len))
    }

    /// Its buffers, the bytes its pieces hold and the bytes resting.
    pub fn figures(&self) -> [u64; 3] {
        let held = self.lock();
        let buffers = u64::try_from(held.blocks.iter().flatten().count()).unwrap_or(u64::MAX);
        let free: u64 = held
            .blocks
            .iter()
            .flatten()
            .map(|block| block.free.bytes())
            .sum();
        let resting: u64 = held.resting.iter().map(|rest| rest.len).sum();
        [
            buffers,
            (buffers * (BLOCK - TAIL)).saturating_sub(free + resting),
            resting,
        ]
    }

    /// Takes `rest`, a piece let go, to rest.
    fn give(&self, rest: Rest) {
        self.lock().resting.push_back(rest);
    }

    /// Its buffers and resting pieces, locked.
    fn lock(&self) -> MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Held {
    /// Frees the pieces whose rest is over, the card having finished every
    /// submission up to the value `finished`, and lets go of the buffers
    /// left with no piece but the first, on the releasing thread.
    fn reclaim(&mut self, finished: u64) {
        let mut emptied = false;
        while let Some(rest) = self
            .resting
            .front()
            .copied()
            .filter(|rest| rest.stamp <= finished)
        {
            self.resting.pop_front();
            if let Some(block) = self.blocks.get_mut(rest.block).and_then(Option::as_mut) {
                block.free.give(rest.start, rest.len);
                emptied |= block.free.whole(BLOCK - TAIL);
            }
        }
        if !emptied {
            return;
        }
        let mut kept = false;
        let mut gone = Vec::new();
        for place in &mut self.blocks {
            if !place
                .as_ref()
                .is_some_and(|block| block.free.whole(BLOCK - TAIL))
            {
                continue;
            }
            if kept {
                gone.extend(place.take().map(|block| block.buffer));
            }
            kept = true;
        }
        if !gone.is_empty() {
            crate::resource::release::elsewhere(gone);
        }
    }

    /// The first buffer with room for `len` bytes on [`ALIGN`], the room
    /// taken: its place and the piece's start.
    fn place(&mut self, len: u64) -> Option<(usize, u64)> {
        self.blocks.iter_mut().enumerate().find_map(|(at, block)| {
            let start = block.as_mut()?.free.take(len, ALIGN)?;
            Some((at, start))
        })
    }

    /// Adds `buffer`, all of it free, at the first place none holds: its
    /// place.
    fn add(&mut self, buffer: Buffer) -> usize {
        let block = Some(Block {
            buffer,
            free: Ranges::new(BLOCK - TAIL),
            reached: 0,
        });
        if let Some(at) = self.blocks.iter().position(Option::is_none) {
            self.blocks[at] = block;
            return at;
        }
        self.blocks.push(block);
        self.blocks.len() - 1
    }

    /// The piece of `len` bytes at `start` in the buffer at `block` of
    /// `owner`, holding its place there, and whether it holds zeros: none
    /// of its bytes reached before.
    fn piece(
        &mut self,
        owner: &'static Shelf,
        block: usize,
        (start, len): (u64, u64),
    ) -> Option<(Buffer, bool)> {
        let found = self.blocks.get_mut(block)?.as_mut()?;
        let zeroed = start >= found.reached;
        found.reached = found.reached.max(start + len);
        let buffer = &found.buffer;
        let piece = Buffer {
            resource: buffer.resource.clone(),
            at: start,
            gpu: buffer.gpu + start,
            cpu: if buffer.cpu == 0 {
                0
            } else {
                buffer.cpu + usize::try_from(start).ok()?
            },
            size: len,
            lease: Some(Arc::new(Lease {
                shelf: owner,
                block,
                start,
                len,
            })),
        };
        Some((piece, zeroed))
    }
}

#[cfg(test)]
mod tests;
