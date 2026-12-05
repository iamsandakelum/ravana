//! Upload memory for `AllocateFromCommandAllocatorX`: blocks of 64 KiB
//! from arenas of 4 MiB reserved between 4 GiB and 2^37, committed,
//! write-watched and zeroed, kept for the process; a request of more than
//! an arena gets one of its own, taken again by a later request it holds
//! once given back. Freed blocks are taken again, zeroed on the way. Every
//! arena is registered with the copies of title memory as a buffer covering
//! all of it, so the card sees what the title writes there through its
//! copy, the same copy for an address for good. The console's GPU
//! addresses have 40 bits and translated programs that read by address
//! have no more: memory above 2^40 was read at another address, as zeros.
//! Room for arenas is kept at start, below 2^37 and above anything the
//! title places there, before a driver can take that range: the
//! upscaler's driver reserving tens of gigabytes left no room for an arena
//! at the story's start. Past the room, arenas are found between 4 GiB
//! and 2^37, then, said, below 2^40 or anywhere, so the title is never
//! answered with nothing. `RAVANA_UPLOAD_LOW=0` takes memory anywhere.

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

/// `MEM_RESERVE | MEM_WRITE_WATCH`: arenas committed in it later are
/// write-watched as the title's own pools are.
const RESERVE_WATCHED: u32 = 0x2000 | 0x20_0000;

/// `MEM_COMMIT`.
const COMMIT: u32 = 0x1000;

/// The room kept for arenas at start: 512 MiB, where the most a run
/// was seen to hold is 56 MiB.
const ROOM: usize = 512 << 20;

/// The highest address an arena may end at past 2^37, where translated
/// programs no longer read it by address.
const WIDEST: usize = (1 << 40) - 1;

/// `PAGE_READWRITE`.
const READ_WRITE: u32 = 0x04;

/// Whether arenas lie low, between 4 GiB and 2^37.
static UPLOAD_LOW: Flag = Flag::new("RAVANA_UPLOAD_LOW", Rule::OnUnlessZero);

/// The room kept for arenas at start: its first byte, its bytes and the
/// bytes of it arenas took, lowest first; nothing kept while its first
/// byte is 0.
static KEPT: Mutex<(usize, usize, usize)> = Mutex::new((0, 0, 0));

/// Arenas Windows refused so far, for the warnings.
static REFUSED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// The arenas, each its first byte, its bytes and its blocks taken, one
/// bit each.
static ARENAS: Mutex<Vec<Arena>> = Mutex::new(Vec::new());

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

/// Keeps [`ROOM`] bytes for arenas between 4 GiB and 2^37, as high as
/// they fit short of the last block, reserved and write-watched before
/// anything else of the process's can take that range; once.
pub fn keep_room() {
    if !UPLOAD_LOW.on() {
        return;
    }
    let mut kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
    if kept.0 != 0 {
        return;
    }
    let placement = Placement {
        lowest: LOWEST,
        highest: HIGHEST - BLOCK,
        alignment: BLOCK,
        top_down: true,
    };
    match vm::allocate(None, ROOM, RESERVE_WATCHED, READ_WRITE, placement) {
        Ok(start) => {
            *kept = (start, ROOM, 0);
            tracing::info!(target: "d3d12", start = format_args!("{start:#x}"), mib = ROOM >> 20, "room kept for the title's upload memory, where translated programs read it by address");
        }
        Err(error) => {
            tracing::warn!(target: "d3d12", mib = ROOM >> 20, %error, "no room could be kept for the title's upload memory; arenas are found as they are needed");
        }
    }
}

/// The room kept at start: its first byte and its bytes, for the tests.
#[cfg(test)]
pub(crate) fn kept() -> Option<(usize, usize)> {
    let kept = *KEPT.lock().unwrap_or_else(PoisonError::into_inner);
    (kept.0 != 0).then_some((kept.0, kept.1))
}

/// `bytes` committed from the room kept at start, while it has them.
fn from_kept(bytes: usize) -> Option<usize> {
    let mut kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
    let (start, room, used) = *kept;
    if start == 0 || room - used < bytes {
        return None;
    }
    let at = start + used;
    vm::allocate(Some(at), bytes, COMMIT, READ_WRITE, Placement::ANYWHERE).ok()?;
    kept.2 += bytes;
    Some(at)
}

/// Arenas between `lowest` and `highest`, any 64 KiB.
fn between(lowest: usize, highest: usize) -> Placement {
    Placement {
        lowest,
        highest,
        alignment: BLOCK,
        top_down: false,
    }
}

/// The arenas `arenas` hold: how many and their bytes.
fn held(arenas: &[Arena]) -> (usize, usize) {
    (arenas.len(), arenas.iter().map(|arena| arena.bytes).sum())
}

/// A new arena of `bytes` (a multiple of 64 KiB) where upload memory may
/// lie, beside the arenas `held`: from the room kept at start while it
/// lasts, else found between 4 GiB and 2^37, else, the refusal said,
/// below 2^40 or anywhere; registered with the copies of title memory as
/// a buffer covering all of it, keyed by its first byte, and told.
fn reserve(bytes: usize, held: (usize, usize)) -> Option<usize> {
    let watched =
        |placement| vm::allocate(None, bytes, RESERVE_COMMIT_WATCHED, READ_WRITE, placement);
    let (start, from) = if !UPLOAD_LOW.on() {
        (watched(Placement::ANYWHERE).ok()?, "anywhere")
    } else if let Some(start) = from_kept(bytes) {
        (start, "the room kept at start")
    } else {
        let low = between(LOWEST, HIGHEST);
        match watched(low) {
            Ok(start) => (start, "below 2^37"),
            Err(error) => {
                refused(bytes, low, &error, held);
                let start = watched(between(LOWEST, WIDEST))
                    .or_else(|_| watched(Placement::ANYWHERE))
                    .ok()?;
                (
                    start,
                    "past 2^37, where translated programs do not read it by address",
                )
            }
        }
    };
    crate::memory::table::register(start as u64, bytes as u64, start);
    tracing::info!(target: "d3d12", start = format_args!("{start:#x}"), bytes, arenas = held.0 + 1, from, "an arena of upload memory for the title's lists");
    Some(start)
}

/// Says, the first 8 times and then at powers of two, that Windows refused
/// an arena of `bytes` within `placement` with `error`, with the arenas
/// `held`, and the first time what holds the most of the range.
fn refused(bytes: usize, placement: Placement, error: &ravana_sys::SysError, held: (usize, usize)) {
    let count = REFUSED.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
    if count > 8 && !count.is_power_of_two() {
        return;
    }
    let most: Vec<String> = if count == 1 {
        let mut holders = vm::holders(placement.lowest, placement.highest);
        holders.sort_unstable_by_key(|(_, bytes)| std::cmp::Reverse(*bytes));
        holders
            .iter()
            .take(6)
            .map(|(who, bytes)| format!("{who} {} MiB", bytes >> 20))
            .collect()
    } else {
        Vec::new()
    };
    tracing::warn!(target: "d3d12", count, bytes, arenas = held.0, held_mib = held.1 >> 20, %error, holders = most.join(", "), "upload memory for the title's lists was refused below 2^37");
}

/// `bytes` of upload memory, zeroed: a run of blocks of an arena, or an
/// arena of its own for more than an arena holds.
pub fn take(bytes: usize) -> Option<Blocks> {
    let length = bytes.max(1).checked_next_multiple_of(BLOCK)?;
    let mut arenas = ARENAS.lock().unwrap_or_else(PoisonError::into_inner);
    if length > ARENA {
        if let Some(arena) = arenas
            .iter_mut()
            .find(|arena| arena.bytes != ARENA && arena.bytes >= length && arena.taken == 0)
        {
            arena.taken = u64::MAX;
            let bytes = std::ptr::with_exposed_provenance_mut::<u8>(arena.start);
            unsafe { std::ptr::write_bytes(bytes, 0, length) };
            return Some(Blocks {
                start: arena.start,
                bytes: length,
            });
        }
        let start = reserve(length, held(&arenas))?;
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
    let start = reserve(ARENA, held(&arenas))?;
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
