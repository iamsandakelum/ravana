//! Upload memory for `AllocateFromCommandAllocatorX`: blocks of 64 KiB
//! from arenas of 4 MiB reserved between 4 GiB and 2^37, committed,
//! write-watched and zeroed, kept for the process; a request of more than
//! an arena gets one of its own. Freed blocks are taken again, zeroed on
//! the way. The console's GPU addresses have 40 bits and translated
//! programs that read by address have no more: memory above 2^40 was read
//! at another address, as zeros. `RAVANA_UPLOAD_LOW=0` takes the process
//! heap's memory instead.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};

use ravana_core::switches::{Flag, Rule};
use ravana_sys::vm::{self, Placement};

/// A block's bytes.
pub const BLOCK: usize = 1 << 16;

/// An arena's bytes: 64 blocks.
pub const ARENA: usize = 1 << 22;

/// The lowest address an arena may start at.
const LOWEST: usize = 1 << 32;

/// The highest address an arena may end at.
const HIGHEST: usize = (1 << 37) - 1;

/// `MEM_RESERVE | MEM_COMMIT | MEM_WRITE_WATCH`.
const RESERVE_COMMIT_WATCHED: u32 = 0x2000 | 0x1000 | 0x20_0000;

/// `PAGE_READWRITE`.
const READ_WRITE: u32 = 0x04;

/// Whether arenas lie low, between 4 GiB and 2^37.
static UPLOAD_LOW: Flag = Flag::new("RAVANA_UPLOAD_LOW", Rule::OnUnlessZero);

/// The arenas, each its first byte, its bytes and its blocks taken, one
/// bit each.
static ARENAS: Mutex<Vec<Arena>> = Mutex::new(Vec::new());

/// Whether the missing card side of upload memory was said.
static CARD_SIDE_SAID: AtomicBool = AtomicBool::new(false);

/// An arena of upload memory.
#[derive(Debug, Clone, Copy)]
struct Arena {
    /// Its first byte.
    start: usize,
    /// Its bytes: [`ARENA`], or more for one request of its own.
    bytes: usize,
    /// Its blocks taken, one bit each; all of them for an arena of one
    /// request's own while that request holds it.
    taken: u64,
}

/// A run of blocks handed out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Blocks {
    /// The first byte.
    pub start: usize,
    /// The bytes.
    pub bytes: usize,
}

/// The first of `count` free blocks side by side in `taken`'s 64, if
/// any.
pub fn free_run(taken: u64, count: u32) -> Option<u32> {
    if count == 0 || count > 64 {
        return None;
    }
    let run = if count == 64 {
        u64::MAX
    } else {
        (1_u64 << count) - 1
    };
    (0..=64 - count).find(|&first| taken & (run << first) == 0)
}

/// A new arena of `bytes` (a multiple of 64 KiB) where upload memory may
/// lie; the first says the card does not see it yet.
fn reserve(bytes: usize) -> Option<usize> {
    let placement = if UPLOAD_LOW.on() {
        Placement {
            lowest: LOWEST,
            highest: HIGHEST,
            alignment: BLOCK,
            top_down: false,
        }
    } else {
        Placement::ANYWHERE
    };
    let start = vm::allocate(None, bytes, RESERVE_COMMIT_WATCHED, READ_WRITE, placement).ok()?;
    if !CARD_SIDE_SAID.swap(true, Ordering::Relaxed) {
        tracing::warn!(target: "d3d12", "the card's side of title memory is not written yet: the card does not see lists' upload memory");
    }
    Some(start)
}

/// `bytes` of upload memory, zeroed: a run of blocks of an arena, or an
/// arena of its own for more than an arena holds.
pub fn take(bytes: usize) -> Option<Blocks> {
    let length = bytes.max(1).checked_next_multiple_of(BLOCK)?;
    let mut arenas = ARENAS.lock().unwrap_or_else(PoisonError::into_inner);
    if length > ARENA {
        let start = reserve(length)?;
        arenas.push(Arena {
            start,
            bytes: length,
            taken: u64::MAX,
        });
        return Some(Blocks {
            start,
            bytes: length,
        });
    }
    let count = u32::try_from(length / BLOCK).ok()?;
    let found = arenas
        .iter_mut()
        .filter(|arena| arena.bytes == ARENA)
        .find_map(|arena| free_run(arena.taken, count).map(|first| (arena, first)));
    if let Some((arena, first)) = found {
        return mark(arena, first, count, length);
    }
    let start = reserve(ARENA)?;
    arenas.push(Arena {
        start,
        bytes: ARENA,
        taken: 0,
    });
    mark(arenas.last_mut()?, 0, count, length)
}

/// Takes `count` blocks of `arena` from block `first` on, `length` bytes
/// zeroed.
fn mark(arena: &mut Arena, first: u32, count: u32, length: usize) -> Option<Blocks> {
    let run = if count == 64 {
        u64::MAX
    } else {
        ((1_u64 << count) - 1) << first
    };
    arena.taken |= run;
    let start = arena.start + usize::try_from(first).ok()? * BLOCK;
    let bytes = std::ptr::with_exposed_provenance_mut::<u8>(start);
    unsafe { std::ptr::write_bytes(bytes, 0, length) };
    Some(Blocks {
        start,
        bytes: length,
    })
}

/// Gives `blocks` back for taking again.
pub fn give_back(blocks: Blocks) {
    let mut arenas = ARENAS.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(arena) = arenas
        .iter_mut()
        .find(|arena| (arena.start..arena.start + arena.bytes).contains(&blocks.start))
    else {
        return;
    };
    if arena.bytes != ARENA {
        arena.taken = 0;
        return;
    }
    let first = (blocks.start - arena.start) / BLOCK;
    let count = blocks.bytes / BLOCK;
    let run = if count >= 64 {
        u64::MAX
    } else {
        (1_u64 << count) - 1
    };
    arena.taken &= !(run << first);
}
