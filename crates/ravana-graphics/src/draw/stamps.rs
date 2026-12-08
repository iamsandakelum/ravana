//! Table stamps, spec 05 3.16, and the pick backlog's change on a slot
//! write, spec 05 3.17.1: for each title slot of a view heap, the frame a
//! draw last made or read it through a table, with a bit for a read. A
//! title that builds a table per draw writes thousands of texture views a
//! frame into slots only tables read; a draw reading such a slot brings
//! its texture up to date itself, so the slot leaves the pick backlog,
//! and a write of it within 240 frames of a table's read waits 8 frames
//! there. `RAVANA_TABLED_TEXTURES=1` keeps tabled slots queued. A slot a
//! table reads again in a frame is taken out again, as the title writes
//! tables' slots while it records and a slot written after the frame's
//! first read is made by the draws that read it, not by the pass 8 frames
//! later; `RAVANA_TABLED_REREAD=0` takes it out at the first read only.
//! Unless `RAVANA_TABLED_MARKS=0` a slot leaves by a mark in the shadow, and
//! with `RAVANA_TABLED_MARKS_CHECK=1` one marked in 16 is found again the
//! locked way, the backlog held and what it holds of the slot compared
//! with what the shadow says, a difference counted and said; a line a
//! second tells the slots marked a frame, those checked and those that
//! differed.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

use ravana_core::switches::{Flag, Rule};

use super::backlog::{Backlog, Batch, Shadow, marks_checked, marks_on};

/// Keeps slots tables read in the backlog: `RAVANA_TABLED_TEXTURES=1`.
static TABLED_TEXTURES: Flag = Flag::new("RAVANA_TABLED_TEXTURES", Rule::OnlyIfOne);

/// Takes a slot read again in a frame out again: `RAVANA_TABLED_REREAD`,
/// on unless 0.
static TABLED_REREAD: Flag = Flag::new("RAVANA_TABLED_REREAD", Rule::OnUnlessZero);

/// The bit of a stamp that says a table read the slot in its frame.
pub const READ: u32 = 0x8000_0000;

/// The frames after a table's read a slot counts as a table's lately.
const LATELY: u32 = 240;

/// The frames a write of a table's slot lately waits in the backlog.
const GRACE: u64 = 8;

/// Changes on a write that changed nothing, writes held back by the
/// grace, and slots taken out as a table read them, then of those on a
/// reread, by [`NOT_TAKEN`], [`GRACED`] and [`TAKEN_OUT`].
static COUNTS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// The place in [`COUNTS`] of changes on a write that changed nothing.
const NOT_TAKEN: usize = 0;

/// The place in [`COUNTS`] of writes held back by the grace.
const GRACED: usize = 1;

/// The place in [`COUNTS`] of slots taken out as a table read them; the
/// next, of those on a reread.
const TAKEN_OUT: usize = 2;

thread_local! {
    /// This thread's counts not yet added to [`COUNTS`].
    static HELD: crate::output::tally::Held<4> = const { std::cell::Cell::new(([0; 4], 0)) };
}

/// Counts one at `which` of [`COUNTS`], held on this thread a while.
fn count(which: usize) {
    crate::output::tally::add(&HELD, &COUNTS, which);
}

/// Slots marked taken, those found again the locked way, and those the
/// backlog held otherwise, by [`MARKED`], [`CHECKED`] and [`DIFFERED`].
static MARK_COUNTS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// The place in [`MARK_COUNTS`] of slots marked taken.
const MARKED: usize = 0;

/// The place in [`MARK_COUNTS`] of marked slots found again the locked
/// way.
const CHECKED: usize = 1;

/// The place in [`MARK_COUNTS`] of marked slots the backlog held otherwise.
const DIFFERED: usize = 2;

/// One marked slot in this many is found again the locked way.
const CHECKED_ONE_IN: u32 = 16;

thread_local! {
    /// This thread's mark counts not yet added to [`MARK_COUNTS`].
    static MARK_HELD: crate::output::tally::Held<3> = const { std::cell::Cell::new(([0; 3], 0)) };

    /// This thread's slots marked since its last check.
    static MARKED_HERE: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
thread_local! {
    /// What this thread's marks counted, for the tests.
    static MARKS_COUNTED: std::cell::Cell<[u64; 3]> = const { std::cell::Cell::new([0; 3]) };
}

/// Whether the marks' line was given to the meter.
static MARKS_SPEAKING: AtomicBool = AtomicBool::new(false);

/// Marked slots said to differ so far.
static MARKS_SAID: AtomicU64 = AtomicU64::new(0);

/// The most marked slots said to differ.
const MOST_SAID: u64 = 16;

/// Counts one at `which` of [`MARK_COUNTS`], the line given to the meter
/// the first time.
fn count_mark(which: usize) {
    if !MARKS_SPEAKING.load(Ordering::Relaxed) && !MARKS_SPEAKING.swap(true, Ordering::Relaxed) {
        crate::output::meter::add_speaker(speak_marks);
    }
    crate::output::tally::add(&MARK_HELD, &MARK_COUNTS, which);
    #[cfg(test)]
    MARKS_COUNTED.with(|counted| {
        let mut now = counted.get();
        now[which] += 1;
        counted.set(now);
    });
}

/// What this thread's marks counted so far: slots marked, checked and
/// found to differ, for the tests.
#[cfg(test)]
pub(crate) fn marks_counted() -> [u64; 3] {
    MARKS_COUNTED.get()
}

/// Slot `slot` was marked taken at write `write`: counted, and the first
/// of every [`CHECKED_ONE_IN`] this thread marks found again the locked
/// way with `RAVANA_TABLED_MARKS_CHECK=1`, what the backlog of `queue`
/// holds of it compared with what the shadow says, a difference counted
/// and said.
fn marked(slot: u32, write: u64, queue: &Mutex<Backlog>) {
    count_mark(MARKED);
    let due = marks_checked()
        && MARKED_HERE.with(|marked| {
            let turn = marked.get();
            marked.set(turn.wrapping_add(1));
            turn % CHECKED_ONE_IN == 0
        });
    if !due {
        return;
    }
    count_mark(CHECKED);
    let backlog = queue.lock().unwrap_or_else(PoisonError::into_inner);
    let agrees = backlog.agrees(slot);
    let held = backlog.write_of(slot);
    drop(backlog);
    if agrees {
        return;
    }
    count_mark(DIFFERED);
    if MARKS_SAID.fetch_add(1, Ordering::Relaxed) < MOST_SAID {
        tracing::warn!(target: "d3d12", slot, marked_at = write, held_at = ?held, "a slot marked taken: the backlog holds it otherwise than its shadow says");
    }
}

/// The marks' line each meter second: slots marked taken a frame, and
/// those found again the locked way and those the backlog held otherwise.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's counts are far below 2^52"
)]
fn speak_marks(frames: u64, _long: bool) {
    let frames = frames.max(1) as f64;
    let [marked, checked, differed] = MARK_COUNTS
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed));
    if marked == 0 {
        return;
    }
    tracing::info!(target: "d3d12", marked = format_args!("{:.1}", marked as f64 / frames), checked, differed, "slots marked taken as tables read them, a frame (RAVANA_TABLED_MARKS)");
}

/// The switches the stamps follow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Switches {
    /// Slots tables read stay queued.
    pub kept: bool,
    /// A slot read again in a frame is taken out again.
    pub reread: bool,
}

impl Switches {
    /// As `RAVANA_TABLED_TEXTURES` and `RAVANA_TABLED_REREAD` say.
    pub fn chosen() -> Self {
        Self {
            kept: TABLED_TEXTURES.on(),
            reread: TABLED_REREAD.on(),
        }
    }
}

/// The stamp of `frame`: the frame plus one in 31 bits.
pub fn now(frame: u64) -> u32 {
    u32::try_from(frame & u64::from(!READ))
        .unwrap_or(0)
        .wrapping_add(1)
        & !READ
}

/// Whether `stamp` lies within 240 frames before `current`.
const fn within(stamp: u32, current: u32) -> bool {
    stamp != 0 && current.wrapping_sub(stamp & !READ) & !READ <= LATELY
}

/// The table stamps of a view heap's title slots.
#[derive(Debug)]
pub struct Stamps {
    /// Each slot's stamp: 0 for never.
    stamps: Box<[AtomicU32]>,
}

impl Stamps {
    /// The stamps of a heap of `slots` slots, all never.
    pub fn new(slots: u32) -> Self {
        Self {
            stamps: (0..slots).map(|_| AtomicU32::new(0)).collect(),
        }
    }

    /// `slot`'s stamp; 0 for a slot past the heap.
    pub fn of(&self, slot: u32) -> u32 {
        usize::try_from(slot)
            .ok()
            .and_then(|slot| self.stamps.get(slot))
            .map_or(0, |stamp| stamp.load(Ordering::Acquire))
    }

    /// Stores `stamp` as `slot`'s.
    fn set(&self, slot: u32, stamp: u32) {
        if let Some(place) = usize::try_from(slot)
            .ok()
            .and_then(|slot| self.stamps.get(slot))
        {
            place.store(stamp, Ordering::Release);
        }
    }

    /// [`Stamps::table`] with the slot's way out of the backlog held in
    /// `batch`, applied with the others under one lock: taken out only
    /// while still at the write it was found queued at, so one written
    /// again since stays queued.
    pub fn table_held(
        &self,
        (slot, frame, read): (u32, u64, bool),
        (shadow, batch): (&Shadow, &mut Batch<'_>),
        switches: Switches,
    ) {
        let current = now(frame);
        let stamp = self.of(slot);
        if !read {
            if stamp & !READ != current {
                self.set(slot, current);
            }
            return;
        }
        let first = stamp != current | READ;
        if first {
            self.set(slot, current | READ);
        }
        if switches.kept || (!first && !switches.reread) {
            return;
        }
        match shadow.untaken(slot) {
            Some(0) => count(NOT_TAKEN),
            Some(write) => {
                if marks_on() && shadow.mark_taken(slot, write) {
                    marked(slot, write, batch.backlog());
                } else {
                    batch.remove_if(slot, write);
                }
                count(TAKEN_OUT + usize::from(!first));
            }
            None => batch.remove(slot),
        }
    }

    /// Whether `slot` is a table's lately in `frame`: tabled slots are
    /// taken out and a table made or read it within 240 frames.
    pub fn lately(&self, slot: u32, frame: u64, switches: Switches) -> bool {
        !switches.kept && within(self.of(slot), now(frame))
    }

    /// A draw in `frame` made slot `slot` through a table, or read it when
    /// `read`, spec 05 3.16: the stamp moves to the frame, a read marking
    /// it; the first read in a frame takes the slot out of the backlog of
    /// `queue` and `shadow` unless tabled slots stay queued, and with
    /// rereads on so does a later read in the frame.
    pub fn table(
        &self,
        (slot, frame, read): (u32, u64, bool),
        (queue, shadow): (&Mutex<Backlog>, &Shadow),
        switches: Switches,
    ) {
        let current = now(frame);
        let stamp = self.of(slot);
        if !read {
            if stamp & !READ != current {
                self.set(slot, current);
            }
            return;
        }
        let first = stamp != current | READ;
        if first {
            self.set(slot, current | READ);
        }
        if switches.kept || (!first && !switches.reread) {
            return;
        }
        match shadow.untaken(slot) {
            Some(0) => {
                count(NOT_TAKEN);
                return;
            }
            Some(write) if marks_on() && shadow.mark_taken(slot, write) => {
                marked(slot, write, queue);
                count(TAKEN_OUT + usize::from(!first));
                return;
            }
            _ => {}
        }
        let taken = queue
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(slot);
        if taken {
            count(TAKEN_OUT + usize::from(!first));
        }
    }

    /// The pick backlog's change as slot `slot` is made in `frame`, spec
    /// 05 3.17.1: queued when it shows a texture the title fills, unless a
    /// draw or pass made it (`seen`) in a frame a table read it; due after
    /// 8 frames when the title wrote it within 240 frames of a table's
    /// read; taken out when it shows no such texture. Nothing when the
    /// shadow says it stands so already. Through `batch` when given, else
    /// under the backlog's lock.
    pub fn change(
        &self,
        (slot, texture, seen): (u32, bool, bool),
        frame: u64,
        (queue, shadow): (&Mutex<Backlog>, &Shadow),
        (batch, switches): (Option<&mut Batch<'_>>, Switches),
    ) {
        let current = now(frame);
        let stamp = if switches.kept { 0 } else { self.of(slot) };
        let read_now = seen && stamp == current | READ;
        let keeps = texture && !read_now;
        let queued = shadow.untaken(slot);
        if (keeps && seen && queued.is_some_and(|write| write != 0))
            || (!keeps && queued == Some(0))
        {
            count(NOT_TAKEN);
            return;
        }
        let due = if keeps && !seen && within(stamp, current) {
            count(GRACED);
            frame + GRACE
        } else {
            0
        };
        if !keeps
            && let Some(write) = queued
            && marks_on()
            && shadow.mark_taken(slot, write)
        {
            marked(slot, write, queue);
            return;
        }
        if let Some(batch) = batch {
            if keeps {
                batch.write(slot, frame, due, seen);
                return;
            }
            if let Some(write) = queued {
                batch.remove_if(slot, write);
                return;
            }
        }
        let mut backlog = queue.lock().unwrap_or_else(PoisonError::into_inner);
        if keeps {
            backlog.write(slot, frame, due, seen);
        } else {
            backlog.remove(slot);
        }
    }
}

/// The counts so far: changes that changed nothing, writes held back by
/// the grace, slots taken out as tables read them and of those on a
/// reread.
pub fn counts() -> [u64; 4] {
    COUNTS.each_ref().map(|count| count.load(Ordering::Relaxed))
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::{READ, Stamps, Switches, marks_counted, now};
    use crate::draw::backlog::{Backlog, MARKS_CHECK_TESTED, MARKS_TESTED, Shadow, serve};

    /// The switches by default.
    const PLAIN: Switches = Switches {
        kept: false,
        reread: false,
    };

    /// A backlog of 64 slots and its shadow.
    fn queue() -> (Mutex<Backlog>, Arc<Shadow>) {
        let shadow = Arc::new(Shadow::new(64));
        (Mutex::new(Backlog::new(Arc::clone(&shadow))), shadow)
    }

    /// The slots the backlog serves in `frame`.
    fn due(queue: &Mutex<Backlog>, frame: u64) -> Vec<u32> {
        let scan = queue.lock().unwrap().scan(frame);
        serve(scan, 64).iter().map(|due| due.slot).collect()
    }

    /// Spec 05 case 43: two texture slots written are due newest first; a
    /// table's read takes one out, and a draw's write in the read frame
    /// leaves it out; the title's write the next frame waits 8 frames, and
    /// another read takes it out; a table's making keeps a slot queued and
    /// its write the next frame waits too; 300 frames on a write is due at
    /// once; writes of other views and reads of slots not queued change
    /// nothing, and another view written over a queued slot takes it out.
    #[test]
    fn stamps_tables() {
        let (queue, shadow) = queue();
        let stamps = Stamps::new(64);
        let backlog = (&queue, &*shadow);
        let write = |slot, texture, seen, frame| {
            stamps.change((slot, texture, seen), frame, backlog, (None, PLAIN));
        };
        write(2, true, false, 10);
        write(3, true, false, 10);
        assert_eq!(due(&queue, 10), [3, 2]);
        stamps.table((3, 10, true), backlog, PLAIN);
        assert_eq!(stamps.of(3), now(10) | READ);
        assert_eq!(due(&queue, 10), [2]);
        write(3, true, true, 10);
        assert_eq!(due(&queue, 10), [2]);
        write(3, true, false, 11);
        assert_eq!(due(&queue, 18), [2]);
        assert_eq!(due(&queue, 19), [3, 2]);
        stamps.table((3, 11, true), backlog, PLAIN);
        assert_eq!(due(&queue, 19), [2]);
        stamps.table((2, 11, false), backlog, PLAIN);
        assert_eq!(due(&queue, 19), [2]);
        write(2, true, false, 12);
        assert_eq!(due(&queue, 19).len(), 0);
        assert_eq!(due(&queue, 20), [2]);
        write(2, true, false, 312);
        assert_eq!(due(&queue, 312), [2]);
        write(5, false, false, 312);
        stamps.table((6, 312, true), backlog, PLAIN);
        assert_eq!(due(&queue, 312), [2]);
        write(2, false, false, 313);
        assert_eq!(due(&queue, 313).len(), 0);
    }

    /// Spec 05 case 44: a slot read and then written in the frame is due 8
    /// frames on; read again in the frame it stays, unless rereads are
    /// on; a slot read twice and never written stays out.
    #[test]
    fn rereads() {
        let (queue, shadow) = queue();
        let stamps = Stamps::new(64);
        let backlog = (&queue, &*shadow);
        stamps.table((4, 20, true), backlog, PLAIN);
        stamps.change((4, true, false), 20, backlog, (None, PLAIN));
        assert_eq!(due(&queue, 27).len(), 0);
        assert_eq!(due(&queue, 28), [4]);
        stamps.table((4, 20, true), backlog, PLAIN);
        assert_eq!(due(&queue, 28), [4]);
        let reread = Switches {
            reread: true,
            ..PLAIN
        };
        stamps.table((4, 20, true), backlog, reread);
        assert_eq!(due(&queue, 28).len(), 0);
        stamps.table((7, 21, true), backlog, PLAIN);
        stamps.table((7, 21, true), backlog, reread);
        assert_eq!(due(&queue, 30).len(), 0);
        assert!(stamps.lately(7, 30, PLAIN));
        assert!(!stamps.lately(7, 30 + 241, PLAIN));
        let kept = Switches {
            kept: true,
            ..PLAIN
        };
        assert!(!stamps.lately(7, 30, kept));
    }

    /// With marks and their check: tables reading 32 queued slots mark
    /// each taken, so none is due, and two of the marks found again the
    /// locked way agree with the backlog; slots written over with no
    /// texture are marked too.
    #[test]
    fn marks_are_found_again_the_locked_way() {
        MARKS_TESTED.set(true);
        MARKS_CHECK_TESTED.set(true);
        let (queue, shadow) = queue();
        let stamps = Stamps::new(64);
        let backlog = (&queue, &*shadow);
        let before = marks_counted();
        for slot in 0..32 {
            stamps.change((slot, true, false), 40, backlog, (None, PLAIN));
        }
        assert_eq!(due(&queue, 40).len(), 32);
        for slot in 0..32 {
            stamps.table((slot, 41, true), backlog, PLAIN);
        }
        assert_eq!(due(&queue, 41).len(), 0);
        let after = marks_counted();
        assert_eq!(after[0] - before[0], 32);
        assert_eq!(after[1] - before[1], 2);
        assert_eq!(after[2], before[2]);
        stamps.change((40, true, false), 42, backlog, (None, PLAIN));
        stamps.change((40, false, false), 43, backlog, (None, PLAIN));
        assert_eq!(marks_counted()[0] - after[0], 1);
        assert_eq!(due(&queue, 43).len(), 0);
        MARKS_TESTED.set(false);
        MARKS_CHECK_TESTED.set(false);
    }
}
