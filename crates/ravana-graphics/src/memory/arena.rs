//! Upload memory for bytes the processor sends to buffers on the card:
//! a user cuts a piece of `n` bytes, writes its bytes into it and queues a
//! copy out of it, and the submission that takes the copy marks the piece
//! taken by its number. Pieces are cut on 16 bytes from arenas of 16 MiB,
//! and an arena is cut from again once nothing waits in it and the highest
//! submission that took a piece of it has finished; a piece of more than
//! 4 MiB is an upload buffer of its own, which the caller keeps until the
//! submission that took its copy has finished. Each user keeps its arenas
//! behind its own lock, the only place they are written. The host's call
//! that makes upload memory is made with no lock held, as the submitting
//! thread waits for the users' locks: a cut never makes memory but says
//! what is wanted, which the user has made with its lock let go before it
//! takes the lock again and cuts from what was made. Arenas are added as
//! cuts want them, one a thread made while another's overtook it staying a
//! spare; on a PC of 16 GiB of memory or less the last arenas nothing
//! waits in, idle ten seconds, go, two kept.

use super::factory::{self, Buffer, Kind};
use crate::host::Host;

/// An arena's bytes.
pub const ARENA: u64 = 16 << 20;

/// The most bytes a piece cut from an arena takes: more is a buffer of
/// its own.
pub const MOST_IN_ARENA: u64 = 4 << 20;

/// The step pieces are cut on.
const STEP: u64 = 16;

/// Upload memory cut for one copy: the processor writes it, and the copy
/// of the submission that takes it reads it.
#[derive(Debug)]
pub struct Piece {
    /// The upload buffer it lies in, an arena or a buffer of its own.
    pub buffer: Buffer,
    /// Where it begins in the buffer.
    pub offset: u64,
    /// The arena it was cut from, by place; none for a buffer of its own.
    pub arena: Option<usize>,
}

impl Piece {
    /// Where the processor writes it.
    pub fn cpu(&self) -> usize {
        self.buffer.cpu + usize::try_from(self.offset).unwrap_or(0)
    }

    /// Copies `bytes` into it from its start; the caller cut it at least
    /// that long.
    pub fn fill(&self, bytes: &[u8]) {
        let into = std::ptr::with_exposed_provenance_mut::<u8>(self.cpu());
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), into, bytes.len()) };
    }
}

/// One arena of upload memory.
#[derive(Debug)]
struct Arena {
    /// Its upload buffer.
    buffer: Buffer,
    /// The bytes cut since it was last begun again.
    used: u64,
    /// The pieces cut and not yet taken by a submission.
    waiting: u32,
    /// The highest submission that took a piece of it.
    sent_in: u64,
    /// When a piece was last cut from it or it was made, by the room's
    /// clock.
    used_at: u64,
}

/// A user's arenas.
#[derive(Debug)]
pub struct Arenas {
    /// The arenas, by place.
    arenas: Vec<Arena>,
    /// The arena pieces are cut from now.
    current: Option<usize>,
}

impl Arenas {
    /// No arenas yet.
    pub const fn new() -> Self {
        Self {
            arenas: Vec::new(),
            current: None,
        }
    }

    /// The arenas made so far.
    pub fn count(&self) -> usize {
        self.arenas.len()
    }

    /// Upload memory for `length` bytes from an arena, with the submissions
    /// up to `finished` done: the current one while it has room, else the
    /// first other whose pieces were all taken by submissions finished,
    /// begun again.
    ///
    /// # Errors
    ///
    /// What is wanted where that takes memory not made yet: an arena, or a
    /// buffer of its own for more than [`MOST_IN_ARENA`] bytes.
    pub fn cut(&mut self, length: u64, finished: u64) -> Result<Piece, Want> {
        if length > MOST_IN_ARENA {
            return Err(Want { length, own: true });
        }
        let piece = length.max(1).next_multiple_of(STEP);
        let place = if let Some(place) = self.with_room(piece) {
            place
        } else {
            let current = self.current;
            let free = self
                .arenas
                .iter()
                .enumerate()
                .position(|(place, arena)| {
                    Some(place) != current && arena.waiting == 0 && arena.sent_in <= finished
                })
                .ok_or(Want { length, own: false })?;
            self.arenas[free].used = 0;
            self.current = Some(free);
            free
        };
        Ok(self.cut_at(place, piece))
    }

    /// Upload memory for `length` bytes from `made`, a [`Want`]'s made with
    /// no lock held: a buffer of its own is the piece; an arena joins the
    /// arenas, becomes the current one when that has no room, and the piece
    /// is cut from the current one.
    ///
    /// # Errors
    ///
    /// `made` given back, nothing changed, where it cannot hold the piece:
    /// an arena for more than [`MOST_IN_ARENA`] bytes, or a buffer of its
    /// own shorter than `length`. Never for the length its [`Want`] was
    /// made for.
    pub fn cut_with(&mut self, length: u64, made: Made) -> Result<Piece, Made> {
        if made.own {
            if made.buffer.size < length {
                return Err(made);
            }
            return Ok(Piece {
                buffer: made.buffer,
                offset: 0,
                arena: None,
            });
        }
        if length > MOST_IN_ARENA {
            return Err(made);
        }
        let piece = length.max(1).next_multiple_of(STEP);
        self.arenas.push(Arena {
            buffer: made.buffer,
            used: 0,
            waiting: 0,
            sent_in: 0,
            used_at: crate::resource::room::now_ms(),
        });
        let added = self.arenas.len() - 1;
        let place = self.with_room(piece).unwrap_or(added);
        self.current = Some(place);
        Ok(self.cut_at(place, piece))
    }

    /// A piece of `length` bytes from `made` where there is some and it
    /// holds it, else as [`Arenas::cut`] cuts with the submissions up to
    /// `finished` done; what of `made` is not used stays in it, for the
    /// caller to drop with its lock let go.
    ///
    /// # Errors
    ///
    /// What is wanted, as [`Arenas::cut`] says.
    pub fn cut_from(
        &mut self,
        length: u64,
        made: &mut Option<Made>,
        finished: u64,
    ) -> Result<Piece, Want> {
        match made.take().map(|made| self.cut_with(length, made)) {
            Some(Ok(piece)) => Ok(piece),
            Some(Err(back)) => {
                *made = Some(back);
                self.cut(length, finished)
            }
            None => self.cut(length, finished),
        }
    }

    /// Notes a piece cut from the arena at `arena`, a [`Piece`]'s, taken
    /// by submission `number`: the arena is cut from again once that one
    /// has finished. Nothing for a buffer of its own.
    pub fn taken(&mut self, arena: Option<usize>, number: u64) {
        if let Some(arena) = arena.and_then(|place| self.arenas.get_mut(place)) {
            arena.waiting = arena.waiting.saturating_sub(1);
            arena.sent_in = arena.sent_in.max(number);
        }
    }

    /// Takes out the last arenas nothing waits in, whose submissions up to
    /// `finished` are done and which were idle `idle` milliseconds at
    /// `now`, while more than `keep` stand, none the current one: their
    /// buffers, for the caller to let go with its lock let go. Only the last
    /// go, so every arena's place, which pieces name, stays.
    pub fn trim(&mut self, finished: u64, now: u64, (idle, keep): (u64, usize)) -> Vec<Buffer> {
        let mut gone = Vec::new();
        while self.arenas.len() > keep {
            let last = self.arenas.len() - 1;
            let idle_now = self.arenas.last().is_some_and(|arena| {
                arena.waiting == 0
                    && arena.sent_in <= finished
                    && now.saturating_sub(arena.used_at) >= idle
            });
            if !idle_now || self.current == Some(last) {
                break;
            }
            if let Some(arena) = self.arenas.pop() {
                gone.push(arena.buffer);
            }
        }
        gone
    }

    /// The highest submission that took a piece of each arena, by place,
    /// for the tests.
    #[cfg(test)]
    pub fn sent_in(&self) -> Vec<u64> {
        self.arenas.iter().map(|arena| arena.sent_in).collect()
    }

    /// The current arena when it has room for `piece` bytes.
    fn with_room(&self, piece: u64) -> Option<usize> {
        self.current
            .filter(|&place| self.arenas[place].used + piece <= ARENA)
    }

    /// A piece of `piece` bytes, on the step, from the arena at `place`,
    /// which has room for it.
    fn cut_at(&mut self, place: usize, piece: u64) -> Piece {
        let arena = &mut self.arenas[place];
        let offset = arena.used;
        arena.used += piece;
        arena.waiting += 1;
        arena.used_at = crate::resource::room::now_ms();
        Piece {
            buffer: arena.buffer.clone(),
            offset,
            arena: Some(place),
        }
    }
}

impl Default for Arenas {
    /// No arenas yet.
    fn default() -> Self {
        Self::new()
    }
}

/// Upload memory a cut wants made: an arena, or a buffer of its own of
/// `length` bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Want {
    /// The bytes of the piece.
    pub length: u64,
    /// Whether it is a buffer of its own.
    pub own: bool,
}

impl Want {
    /// Makes it on `host`, with no lock of the user's held, as the host's
    /// call may wait: an arena of [`ARENA`] bytes or a buffer of its own;
    /// none where the host made no upload buffer.
    pub fn make(self, host: &Host) -> Option<Made> {
        let bytes = if self.own { self.length } else { ARENA };
        let buffer = factory::make_for_lists(host, Kind::Upload, bytes)?;
        crate::removal::name(&buffer.resource, || {
            String::from(if self.own {
                "an upload buffer of a copy of its own"
            } else {
                "an upload arena"
            })
        });
        Some(Made {
            buffer,
            own: self.own,
        })
    }
}

/// Upload memory made for a [`Want`].
#[derive(Debug)]
pub struct Made {
    /// The upload buffer.
    buffer: Buffer,
    /// Whether it is a buffer of its own.
    own: bool,
}

#[cfg(test)]
mod tests;
