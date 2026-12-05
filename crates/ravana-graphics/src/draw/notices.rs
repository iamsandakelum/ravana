//! Memory notices into due slots, spec 05 3.19. The watch tells of ranges
//! of title memory mapped anew, about to be unmapped, changed with no
//! descriptor written (the card's bytes landed there, through the title's
//! address or another view, the runtime's own writes and the kernel's),
//! and written behind the guards' back; each is kept here, a range outside
//! every placed texture span left out, joined with the last where they
//! touch, and all dropped, counted, past 32,768. The texture pass takes
//! them: the slots whose textures lie in a range mapped, unmapped or
//! changed are due the next frame; those written behind the guards are
//! due two frames on when
//! `RAVANA_PAGE_WRITES` makes placed textures due again (`1`, `slots`,
//! `all`), and are otherwise kept for decoration bakes, whose pass makes
//! them due in the frame it bakes in. A slot a table read lately is left
//! to its draws, and a write makes due only a slot uploaded before: out of
//! the backlog, or partly uploaded, or fingerprinted.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

use ravana_core::switches::Text;
use ravana_watch::hooks::Told;

use super::backlog::Backlog;
use super::footprints::{Footprints, within_noted};
use super::stamps::{Stamps, Switches};

/// The ranges of each kind kept before all are dropped.
const MOST: usize = 32_768;

/// The ranges kept for decoration bakes before the oldest are dropped.
const MOST_FOR_BAKES: usize = 16_384;

/// The ranges kept for decoration bakes past which they are joined.
const JOIN_FOR_BAKES: usize = 256;

/// The frames a slot written behind the guards waits before it is due:
/// the levels of one texture come in a few writes.
const WRITES_WAIT: u64 = 2;

/// What makes placed textures due again on writes behind the guards:
/// `RAVANA_PAGE_WRITES` of `1`, `slots` or `all`.
static PAGE_WRITES: Text = Text::new("RAVANA_PAGE_WRITES");

/// The ranges kept, as starts and ends of title memory.
#[derive(Debug)]
struct Kept {
    /// Ranges mapped anew or about to be unmapped.
    maps: Vec<(u64, u64)>,
    /// Ranges written behind the guards' back.
    writes: Vec<(u64, u64)>,
    /// Ranges written behind the guards' back kept for decoration bakes.
    bakes: Vec<(u64, u64)>,
}

/// The ranges kept for the texture pass, for every heap: the heap whose
/// pass runs first takes them.
static KEPT: Mutex<Kept> = Mutex::new(Kept {
    maps: Vec::new(),
    writes: Vec::new(),
    bakes: Vec::new(),
});

/// Ranges noted.
static NOTED: AtomicU64 = AtomicU64::new(0);

/// Ranges dropped past [`MOST`] or [`MOST_FOR_BAKES`].
static DROPPED: AtomicU64 = AtomicU64::new(0);

/// A slot a notice makes due.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Due {
    /// The slot.
    pub slot: u32,
    /// The frame it is due in.
    pub frame: u64,
    /// Whether it is due only when uploaded before.
    pub uploaded_before: bool,
}

/// What the watch tells, `told` of `[at, at + len)`: a range mapped anew,
/// about to be unmapped or changed, whose placed textures may have come,
/// gone or changed with no descriptor written, and one written behind the
/// guards' back, are kept; nothing else. Called with the watch's locks
/// held: it locks one mutex and calls nothing.
pub fn told(told: Told, at: usize, len: usize) {
    let start = u64::try_from(at).unwrap_or(u64::MAX);
    let end = start.saturating_add(u64::try_from(len).unwrap_or(u64::MAX));
    match told {
        Told::Remapped | Told::Unmapping | Told::Changed => note(start, end, false),
        Told::PagesWritten => note(start, end, true),
        _ => {}
    }
}

/// Keeps `[start, end)` among the writes behind the guards when `write`,
/// else among the maps: left out outside every span ever noted, joined
/// with the last when it ends where this starts, and all of its kind
/// dropped, counted, past [`MOST`].
fn note(start: u64, end: u64, write: bool) {
    if start >= end || !within_noted(start, end) {
        return;
    }
    NOTED.fetch_add(1, Ordering::Relaxed);
    let mut kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
    let ranges = if write {
        &mut kept.writes
    } else {
        &mut kept.maps
    };
    if let Some(last) = ranges.last_mut()
        && last.1 == start
    {
        last.1 = end;
        return;
    }
    if ranges.len() >= MOST {
        DROPPED.fetch_add(ranges.len() as u64, Ordering::Relaxed);
        ranges.clear();
    }
    ranges.push((start, end));
}

/// Whether writes behind the guards make placed textures due again.
fn writes_due() -> bool {
    matches!(PAGE_WRITES.get(), Some("1" | "slots" | "all"))
}

/// `ranges` sorted and those that touch or overlap joined.
pub fn joined(mut ranges: Vec<(u64, u64)>) -> Vec<(u64, u64)> {
    ranges.sort_unstable();
    let mut out: Vec<(u64, u64)> = Vec::with_capacity(ranges.len());
    for (start, end) in ranges {
        match out.last_mut() {
            Some(last) if start <= last.1 => last.1 = last.1.max(end),
            _ => out.push((start, end)),
        }
    }
    out
}

/// Keeps `writes` for decoration bakes: joined once more than
/// [`JOIN_FOR_BAKES`] are kept, the oldest dropped past
/// [`MOST_FOR_BAKES`].
fn keep_for_bakes(bakes: &mut Vec<(u64, u64)>, writes: Vec<(u64, u64)>) {
    bakes.extend(writes);
    if bakes.len() > JOIN_FOR_BAKES {
        *bakes = joined(std::mem::take(bakes));
    }
    if bakes.len() > MOST_FOR_BAKES {
        let over = bakes.len() - MOST_FOR_BAKES;
        DROPPED.fetch_add(over as u64, Ordering::Relaxed);
        bakes.drain(..over);
    }
}

/// Takes the notices kept for the texture pass of `frame` over a heap
/// whose placed textures `footprints` places and whose table stamps are
/// `stamps`, its bakes' kept writes too when `baking`: the slots made due
/// and when, each once at its earliest, a slot a table read lately left
/// out. Writes behind the guards are kept for bakes instead when they do
/// not make textures due.
pub fn take(footprints: &Footprints, stamps: &Stamps, frame: u64, baking: bool) -> Vec<Due> {
    let (maps, writes, bakes) = {
        let mut kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
        let maps = std::mem::take(&mut kept.maps);
        let mut writes = std::mem::take(&mut kept.writes);
        if !writes_due() {
            keep_for_bakes(&mut kept.bakes, std::mem::take(&mut writes));
        }
        let bakes = if baking {
            std::mem::take(&mut kept.bakes)
        } else {
            Vec::new()
        };
        (maps, writes, bakes)
    };
    let switches = Switches::chosen();
    let mut due: Vec<Due> = Vec::new();
    let mut add = |slots: Vec<u32>, when: u64, uploaded_before: bool| {
        for slot in slots {
            if !stamps.lately(slot, frame, switches) {
                due.push(Due {
                    slot,
                    frame: when,
                    uploaded_before,
                });
            }
        }
    };
    for (start, end) in writes {
        add(
            footprints.slots_written(start, end),
            frame + WRITES_WAIT,
            true,
        );
    }
    for (start, end) in joined(maps) {
        add(footprints.slots_in(start, end), frame + 1, false);
    }
    for (start, end) in joined(bakes) {
        add(footprints.slots_written(start, end), frame, true);
    }
    merged(due)
}

/// `due` with each slot once: due at its earliest, and only when uploaded
/// before when every notice of it says so; in the order of the slots.
pub fn merged(mut due: Vec<Due>) -> Vec<Due> {
    due.sort_unstable_by_key(|due| due.slot);
    let mut out: Vec<Due> = Vec::with_capacity(due.len());
    for next in due {
        match out.last_mut() {
            Some(last) if last.slot == next.slot => {
                last.frame = last.frame.min(next.frame);
                last.uploaded_before &= next.uploaded_before;
            }
            _ => out.push(next),
        }
    }
    out
}

/// Makes the slots `due` due in `backlog` in `frame`, their memory
/// changed; one due only when uploaded before is left while it waits
/// queued, never uploaded. The slots made due.
pub fn queue(backlog: &mut Backlog, due: &[Due], frame: u64) -> usize {
    let mut made = 0;
    for due in due {
        let never_uploaded = backlog.queued(due.slot)
            && backlog.print(due.slot).is_none()
            && backlog.mapped(due.slot).is_none();
        if due.uploaded_before && never_uploaded {
            continue;
        }
        backlog.memory_changed(due.slot, frame, due.frame);
        made += 1;
    }
    made
}

/// Ranges noted and dropped so far.
pub fn counts() -> (u64, u64) {
    (
        NOTED.load(Ordering::Relaxed),
        DROPPED.load(Ordering::Relaxed),
    )
}

#[cfg(test)]
mod tests;
