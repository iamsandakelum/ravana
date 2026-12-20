//! The game's descriptor tables as its fills tell them, unless
//! `RAVANA_TABLE_FILLS=0`: a flush that needs a table fills it whole in
//! one call and binds it on the same thread in the same flush, and nothing
//! writes it after, so the runtime's code after each fill leaves a note on
//! its thread, the table's address and its layout, which the bind of that
//! very address takes. A bind with no note is a table bound again, or one
//! of the game's persistent tables, written through calls Ravana hears.
//! Unless `RAVANA_TABLE_FILLS_ROUNDS=0`, each table a bind found its
//! note for is told to the next round of the placed descriptor heaps, which
//! leaves its slots to the draws that read it: they make each slot they
//! read, and nothing writes the table again. With `RAVANA_TABLE_FILLS_SEEN`
//! the round reads the table's records with the rest of their pages and
//! takes them as seen, so no later round finds them new. A line a frame
//! counts the fills, the binds that took a note and those that found none,
//! and the tables and slots left to the draws, each thread holding its
//! counts and adding them in batches (`RAVANA_FILL_COUNTS_HELD`). A table
//! filled in a heap whose image is its own is marked there whole
//! (`super::heap_image`), its slots named with their records' image
//! handles first with `RAVANA_IMAGE_HANDLES=1` (`super::image_handles`),
//! as no round reads them.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use ravana_core::switches::{Flag, Rule};

/// Whether the game's table fills are heard: `RAVANA_TABLE_FILLS`, on
/// unless 0.
static TABLE_FILLS: Flag = Flag::new("RAVANA_TABLE_FILLS", Rule::OnUnlessZero);

/// Whether rounds leave the slots of tables the fills told to the draws:
/// `RAVANA_TABLE_FILLS_ROUNDS`, on unless 0, with the fills heard.
static ROUNDS: Flag = Flag::new("RAVANA_TABLE_FILLS_ROUNDS", Rule::OnUnlessZero);

/// Whether the fills and binds are counted on each thread and added to the
/// line's totals in batches, the line's speaker asked for with a look
/// first: `RAVANA_FILL_COUNTS_HELD`, on unless 0.
static COUNTS_HELD: Flag = Flag::new("RAVANA_FILL_COUNTS_HELD", Rule::OnUnlessZero);

/// The offset in a layout of its slot count, two bytes, as the runtime
/// gives it from the hook table.
static COUNT_AT: AtomicUsize = AtomicUsize::new(8);

/// The tables told since the last round, by address and slot count: each
/// thread's own, so binds on different threads do not wait on each other.
type Told = Arc<Mutex<Vec<(u64, u32)>>>;

/// Every thread's [`Told`], drained by the rounds.
static THREADS: Mutex<Vec<Told>> = Mutex::new(Vec::new());

thread_local! {
    /// The thread's last fill no bind has taken: the table's address and
    /// its layout's; (0, 0) for none.
    static NOTE: Cell<(u64, u64)> = const { Cell::new((0, 0)) };

    /// This thread's counts not yet added to [`COUNTS`].
    static HELD: crate::output::tally::Held<COUNTED> = const { crate::output::tally::Held::new() };

    /// The tables this thread's binds told since the last round.
    static MINE: Told = {
        let mine = Told::default();
        THREADS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(Arc::clone(&mine));
        mine
    };
}

/// What [`COUNTS`] counts, in order.
#[derive(Debug, Clone, Copy)]
enum Counted {
    /// Fills heard.
    Fills = 0,
    /// Binds that took their thread's note.
    Noted = 1,
    /// Binds that found none for their address.
    Unnoted = 2,
    /// Notes a later fill replaced before a bind took them.
    Replaced = 3,
    /// Tables told to the rounds.
    Told = 4,
    /// Slots the rounds left to the draws.
    Left = 5,
}

/// How many kinds [`COUNTS`] counts.
const COUNTED: usize = 6;

/// What was counted since the meter last spoke.
static COUNTS: [AtomicU64; COUNTED] = [const { AtomicU64::new(0) }; COUNTED];

/// Whether the line was given to the meter.
static SPEAKING: AtomicBool = AtomicBool::new(false);

/// Counts `amount` of `what`: with `RAVANA_FILL_COUNTS_HELD` on this
/// thread, added to the totals at every [`crate::output::tally::batch`]th
/// count of its own, the line's speaker asked for once a look finds none,
/// where every count wrote the shared totals and the speaker's mark, lines
/// of memory every thread filling and binding tables meets on.
fn tally(what: Counted, amount: u64) {
    if !counts_held() {
        if !SPEAKING.swap(true, Ordering::Relaxed) {
            crate::output::meter::add_speaker(speak);
        }
        COUNTS[what as usize].fetch_add(amount, Ordering::Relaxed);
        return;
    }
    if !SPEAKING.load(Ordering::Relaxed) && !SPEAKING.swap(true, Ordering::Relaxed) {
        crate::output::meter::add_speaker(speak);
    }
    crate::output::tally::add_many(&HELD, &COUNTS, what as usize, amount);
}

#[cfg(test)]
thread_local! {
    /// What [`counts_held`] says on this test thread; as the switch says
    /// where none.
    pub(crate) static HELD_TESTED: Cell<Option<bool>> = const { Cell::new(None) };
}

/// Whether the fills and binds are counted on each thread,
/// `RAVANA_FILL_COUNTS_HELD`; in tests the test thread's word first.
fn counts_held() -> bool {
    #[cfg(test)]
    if let Some(tested) = HELD_TESTED.get() {
        return tested;
    }
    COUNTS_HELD.on()
}

/// Whether the game's table fills are heard: `RAVANA_TABLE_FILLS`.
pub fn wanted() -> bool {
    TABLE_FILLS.on()
}

/// Whether rounds leave the slots of tables the fills told to the draws.
pub fn rounds_leave() -> bool {
    wanted() && ROUNDS.on()
}

/// Gives the offset in a layout of its slot count, from the hook table;
/// called before the game runs.
pub fn layouts(count_at: usize) {
    COUNT_AT.store(count_at, Ordering::Relaxed);
}

/// Tells the next round of the table at `table` a bind found its fill's
/// note for, its slot count read from its layout at `layout`.
pub fn describe(table: u64, layout: u64) {
    let Some(count) = slots(layout) else {
        return;
    };
    MINE.with(|mine| {
        mine.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((table, count));
    });
    tally(Counted::Told, 1);
}

/// The slot count of the layout at `layout`, read without faulting; none
/// for a count of 0 or a layout that cannot be read.
pub fn slots(layout: u64) -> Option<u32> {
    let at = usize::try_from(layout).ok()?;
    let mut count = [0_u8; 2];
    if !ravana_sys::safe::read(at + COUNT_AT.load(Ordering::Relaxed), &mut count) {
        return None;
    }
    let count = u32::from(u16::from_le_bytes(count));
    (count != 0).then_some(count)
}

/// Every table told since the last round, by address and slot count, the
/// lists emptied.
pub fn take_described() -> Vec<(u64, u32)> {
    let threads = THREADS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    let mut tables = Vec::new();
    for told in threads {
        tables.append(&mut told.lock().unwrap_or_else(PoisonError::into_inner));
    }
    tables
}

/// `runs`, ranges of memory in address order, less the ranges `cut`, in
/// any order: what is left, in address order, and the bytes taken out.
pub fn cut(runs: &[(u64, u64)], cut: &[(u64, u64)]) -> (Vec<(u64, u64)>, u64) {
    let mut taken: Vec<(u64, u64)> = cut
        .iter()
        .copied()
        .filter(|&(from, to)| from < to)
        .collect();
    taken.sort_unstable();
    let mut left = Vec::with_capacity(runs.len());
    let mut bytes = 0;
    for &(from, to) in runs {
        let mut at = from;
        for &(start, end) in &taken {
            if end <= at || start >= to {
                continue;
            }
            if start > at {
                left.push((at, start));
            }
            bytes += end.min(to) - start.max(at);
            at = at.max(end);
            if at >= to {
                break;
            }
        }
        if at < to {
            left.push((at, to));
        }
    }
    (left, bytes)
}

/// Counts `slots` a round left to the draws.
pub fn left(slots: u64) {
    if slots > 0 {
        tally(Counted::Left, slots);
    }
}

/// The game filled the table at processor address `table` whole, as the
/// layout at `layout` lays it out: the thread's note, replacing one no
/// bind took, the table's slots named with their records' image handles
/// where slots name them and no round reads them, and the table marked in
/// its heap's image where that is one of its own. Called on the filling
/// thread after the fill returned.
pub fn filled(table: u64, layout: u64) {
    tally(Counted::Fills, 1);
    let (left, _) = NOTE.replace((table, layout));
    if left != 0 {
        tally(Counted::Replaced, 1);
    }
    super::image_handles::filled(table, layout);
    super::buffer_handles::filled(table, layout);
    if super::heap_image::on() {
        super::heap_image::table_filled(table, layout);
    }
}

/// The layout of the calling thread's last fill when it filled the table
/// at `table`, which the thread binds now, the note taken; none when the
/// thread's last fill was another table's or there was none, counted
/// either way.
pub fn noted(table: u64) -> Option<u64> {
    let (at, layout) = NOTE.get();
    if at == table && layout != 0 {
        NOTE.set((0, 0));
        tally(Counted::Noted, 1);
        Some(layout)
    } else {
        tally(Counted::Unnoted, 1);
        None
    }
}

/// Tells, a frame over the second's `frames`, the fills and binds counted,
/// when there were any.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's counts are far below 2^52"
)]
fn speak(frames: u64, _long: bool) {
    let counts: [u64; COUNTED] = std::array::from_fn(|at| COUNTS[at].swap(0, Ordering::Relaxed));
    if counts.iter().all(|&amount| amount == 0) {
        return;
    }
    let frames = frames.max(1) as f64;
    let per = |what: Counted| format!("{:.1}", counts[what as usize] as f64 / frames);
    tracing::info!(
        target: "host",
        fills = %per(Counted::Fills),
        binds_noted = %per(Counted::Noted),
        binds_unnoted = %per(Counted::Unnoted),
        replaced = %per(Counted::Replaced),
        told = %per(Counted::Told),
        left = %per(Counted::Left),
        "descriptor table fills per frame (RAVANA_TABLE_FILLS)"
    );
}

#[cfg(test)]
mod tests;
