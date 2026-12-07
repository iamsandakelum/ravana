//! Title slots past those a PC view heap shows. Where the title's view
//! heap is larger than the card's, the title slots past the mirrored ones
//! have no slot of their own, and every read of them goes to the null
//! slot: a table reaching them is made afresh, one starting past them that
//! cannot be is read as the null slot, the entries past them of one read
//! where it lies and the views a program picks there by index read the
//! null slot in the translated program. The tables of each kind are
//! counted, by program, and said once a second when there were any, so a
//! play shows whether the game's draws go there and which programs do;
//! and beside them the tables read from the mirrored slots that a heap
//! keeping the scratch the spec keeps on a capped card would not show,
//! the evidence either sizing needs.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, Once, PoisonError};
use std::time::{Duration, Instant};

/// What a table reaching title slots past the mirrored ones was made as,
/// or that it reaches those a smaller mirror would not show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Past {
    /// Made afresh in scratch slots, its views made from the title's.
    Afresh,
    /// Read as the null slot, starting past the mirrored slots.
    Null,
    /// Read where it lies across them, its entries past them as the null
    /// slot.
    InPlace,
    /// Read from the mirrored slots, reaching past those a heap keeping
    /// [`SPEC_SCRATCH`] scratch slots would show.
    Between,
}

/// The kinds of [`Past`].
const KINDS: usize = 4;

/// The scratch slots the spec keeps on a capped card, where a view heap
/// shows the title slots below 606,783 alone.
pub const SPEC_SCRATCH: u32 = 393_216;

/// The programs the line names at most.
const NAMED: usize = 8;

/// The notes a thread holds by program before it adds them to the shared
/// counts.
const BATCH: u32 = if cfg!(test) { 1 } else { 64 };

/// How long a thread holds notes by program at most, as long as it notes.
const HOLD: Duration = Duration::from_millis(250);

/// The tables of each kind since the last line.
static TOTALS: [AtomicU64; KINDS] = [const { AtomicU64::new(0) }; KINDS];

/// The tables of each kind since the last line, by program, as the
/// threads have handed them on.
static BY_PROGRAM: Mutex<Option<HashMap<u64, [u64; KINDS]>>> = Mutex::new(None);

/// A thread's notes by program not handed on yet, how many and since when.
#[derive(Debug, Default)]
struct Held {
    /// The tables of each kind by program.
    counts: HashMap<u64, [u64; KINDS]>,
    /// The notes held.
    notes: u32,
    /// When the first of them was taken.
    since: Option<Instant>,
}

thread_local! {
    /// This thread's notes by program.
    static HELD: RefCell<Held> = RefCell::new(Held::default());
}

/// Where the tables of [`Past::Between`] begin on a card whose view heaps
/// have their null slot at `null` and mirror `mirrored` title slots: the
/// slots a heap keeping [`SPEC_SCRATCH`] scratch slots would show; none
/// on a card that does not cap its heaps, or where that is not below the
/// mirrored slots.
pub fn between_from(null: u32, mirrored: u32) -> Option<u32> {
    let from = ravana_programs::emit::binding::title_slots(null, Some(SPEC_SCRATCH));
    (from > 0 && from < mirrored).then_some(from)
}

/// The program named by the short hash `short`, as a number; 0 for none.
fn program_key(short: &str) -> u64 {
    u64::from_str_radix(short, 16).unwrap_or(0)
}

/// Notes a table of the program of short hash `program` that reached
/// title slots past the mirrored ones, or past those a smaller mirror
/// would show, as `kind` says.
pub fn note(program: &str, kind: Past) {
    static SPEAKING: Once = Once::new();
    SPEAKING.call_once(|| crate::output::meter::add_speaker(speak));
    TOTALS[kind as usize].fetch_add(1, Ordering::Relaxed);
    let key = program_key(program);
    HELD.with_borrow_mut(|held| {
        held.counts.entry(key).or_default()[kind as usize] += 1;
        held.notes += 1;
        let since = *held.since.get_or_insert_with(Instant::now);
        if held.notes >= BATCH || since.elapsed() >= HOLD {
            hand_on(held);
        }
    });
}

/// Adds what `held` holds to the shared counts by program, holding none.
fn hand_on(held: &mut Held) {
    let mut shared = BY_PROGRAM.lock().unwrap_or_else(PoisonError::into_inner);
    let counts = shared.get_or_insert_with(HashMap::new);
    for (key, kinds) in held.counts.drain() {
        let total = counts.entry(key).or_default();
        for (into, count) in total.iter_mut().zip(kinds) {
            *into += count;
        }
    }
    held.notes = 0;
    held.since = None;
}

/// The tables of each kind since the last taking, and the programs that
/// made the most of them, most first, eight at most; the counts begin
/// again.
pub fn take() -> ([u64; KINDS], Vec<(u64, [u64; KINDS])>) {
    let totals = TOTALS
        .each_ref()
        .map(|total| total.swap(0, Ordering::Relaxed));
    let mut programs: Vec<(u64, [u64; KINDS])> = BY_PROGRAM
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()
        .map_or_else(Vec::new, |counts| counts.into_iter().collect());
    programs
        .sort_unstable_by_key(|&(key, kinds)| (std::cmp::Reverse(kinds.iter().sum::<u64>()), key));
    programs.truncate(NAMED);
    (totals, programs)
}

/// The programs `programs` as the line names them: each short hash with
/// its tables of each kind in [`Past`]'s order.
fn named(programs: &[(u64, [u64; KINDS])]) -> String {
    programs
        .iter()
        .map(|&(key, [afresh, null, in_place, between])| {
            format!("{key:016x} {afresh}/{null}/{in_place}/{between}")
        })
        .collect::<Vec<String>>()
        .join(", ")
}

/// Says, once a meter second with any, the tables of each kind and the
/// programs that made the most of them.
fn speak(_frames: u64, _long: bool) {
    let ([afresh, null, in_place, between], programs) = take();
    if afresh + null + in_place + between == 0 {
        return;
    }
    tracing::info!(target: "d3d12", afresh, null, in_place, between, programs = named(&programs), "tables at title slots past those the view heap shows, in the last second: made afresh, read as the null slot, and read where they lie with their entries past them read as the null slot; and those read from the mirrored slots past the 606,783 a heap keeping 393,216 scratch slots would show; by program, most first, afresh/null/in place/between");
}

#[cfg(test)]
mod tests {
    use super::{Past, between_from, named, note, take};

    /// Tables are counted by kind and by program, each program named by
    /// its short hash with its counts, most first; a taking begins the
    /// counts again.
    #[test]
    fn counts_tables_by_kind_and_program() {
        note("00000000000000a1", Past::Afresh);
        note("00000000000000a1", Past::Afresh);
        note("00000000000000a1", Past::Null);
        note("00000000000000b2", Past::InPlace);
        note("00000000000000b2", Past::Between);
        let (totals, programs) = take();
        assert!(
            totals
                .iter()
                .zip([2, 1, 1, 1])
                .all(|(&total, least)| total >= least)
        );
        let mine: Vec<(u64, [u64; 4])> = programs
            .iter()
            .filter(|&&(key, _)| key == 0xA1 || key == 0xB2)
            .copied()
            .collect();
        assert_eq!(mine, [(0xA1, [2, 1, 0, 0]), (0xB2, [0, 0, 1, 1])]);
        assert_eq!(
            named(&mine),
            "00000000000000a1 2/1/0/0, 00000000000000b2 0/0/1/1"
        );
        let (_, again) = take();
        assert!(again.iter().all(|&(key, _)| key != 0xA1 && key != 0xB2));
    }

    /// The tables between the two sizings begin at the 606,783 slots a
    /// capped card's heap keeping the spec's scratch would show, below the
    /// 737,855 it mirrors; there are none where the mirror is no larger,
    /// nor on an uncapped card.
    #[test]
    fn between_the_two_sizings() {
        assert_eq!(between_from(999_999, 737_855), Some(606_783));
        assert_eq!(between_from(999_999, 606_783), None);
        assert_eq!(between_from(2_097_151, 1_835_007), None);
    }
}
