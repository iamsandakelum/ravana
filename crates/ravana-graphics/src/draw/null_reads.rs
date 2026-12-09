//! A diagnostic, `RAVANA_NULL_READS=1`, off by default: the table and list
//! entries the title's programs read that show the null view on the PC,
//! counted at each stage bind by the stage's program and by why the slot
//! shows nothing. The PC heap keeps a reason for each of its slots while
//! the switch is on, set where a slot is made: the copy did not fit the
//! view or the PC refused it; the heap pass found the slot stale or its
//! memory away; the slot holds on for its copy with nothing to show yet;
//! the title slot lies past the PC heap; or the title never wrote the slot.
//! The first few entries read null are told in full. A line a second tells
//! the entries read and those read null a frame, by why, and the programs
//! that read the most. Run it at a spot with black patches to see whether
//! the programs drawing them read nulls.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, Once, PoisonError};

use ravana_core::switches::{Flag, Rule};

/// Whether the entries read as null views are counted:
/// `RAVANA_NULL_READS`, only with 1.
static NULL_READS: Flag = Flag::new("RAVANA_NULL_READS", Rule::OnlyIfOne);

/// The copy did not fit the view, or the PC refused the view.
pub const UNFIT: u8 = 1;

/// The heap pass found the slot stale or its memory away, or its object
/// was let go.
pub const STALE: u8 = 2;

/// The slot holds on for its copy and has nothing to show yet.
pub const HELD: u8 = 3;

/// The title slot lies past the PC heap.
pub const PAST: u8 = 4;

/// The title never wrote the slot.
pub const UNWRITTEN: u8 = 5;

/// The reasons, 0 for a slot that shows a view.
const REASONS: usize = 6;

/// Each reason's name, by its number.
const NAMES: [&str; REASONS] = [
    "",
    "unfit copy",
    "stale or away",
    "held for its copy",
    "past the PC heap",
    "never written",
];

/// The entries told in full before only the lines a second tell them.
const TOLD_FIRST: u32 = 16;

/// The programs a line names.
const PROGRAMS_TOLD: usize = 8;

/// Since the last line, the entries read.
static READ: AtomicU64 = AtomicU64::new(0);

/// Since the last line, the entries read null, by reason.
static NULLS: [AtomicU64; REASONS] = [const { AtomicU64::new(0) }; REASONS];

/// Since the last line, the entries read null by each program's short
/// hash, by reason.
static BY_PROGRAM: Mutex<Option<HashMap<String, [u64; REASONS]>>> = Mutex::new(None);

/// The entries told in full so far.
static TOLD: AtomicU32 = AtomicU32::new(0);

/// Whether the entries read as null views are counted.
pub fn on() -> bool {
    NULL_READS.on()
}

/// Why a slot shows the null view once a making has `made` a view or not,
/// of a title slot `recorded` or not, that `waits` for its copy or not: 0
/// for one made, never written for one not recorded, held for one waiting,
/// else an unfit copy.
pub const fn why(made: bool, recorded: bool, waits: bool) -> u8 {
    if made {
        0
    } else if !recorded {
        UNWRITTEN
    } else if waits {
        HELD
    } else {
        UNFIT
    }
}

/// Notes that the stage of program `short` read the entry at dword
/// `offset` of the table of root slot `slot`, from title `handle`, which
/// shows the null view for `why`, 0 for one that shows a view. Counted;
/// the first few told in full.
pub fn note(short: &str, (slot, offset): (u8, u32), handle: u64, why: u8) {
    static SPEAKER: Once = Once::new();
    SPEAKER.call_once(|| crate::output::meter::add_speaker(speak));
    READ.fetch_add(1, Ordering::Relaxed);
    let Some(count) = NULLS.get(usize::from(why)).filter(|_| why != 0) else {
        return;
    };
    count.fetch_add(1, Ordering::Relaxed);
    {
        let mut programs = BY_PROGRAM.lock().unwrap_or_else(PoisonError::into_inner);
        programs
            .get_or_insert_with(HashMap::new)
            .entry(short.to_owned())
            .or_insert([0; REASONS])[usize::from(why)] += 1;
    }
    if TOLD.fetch_add(1, Ordering::Relaxed) < TOLD_FIRST {
        tracing::info!(target: "d3d12", program = short, slot, offset, handle = format_args!("{handle:#x}"), why = NAMES[usize::from(why)], "a program read a table entry that shows the null view (RAVANA_NULL_READS)");
    }
}

/// The `most` programs of `programs` that read the most null entries,
/// most first, each with its count and its reasons as told.
fn worst(programs: &HashMap<String, [u64; REASONS]>, most: usize) -> Vec<(String, u64, String)> {
    let mut ranked: Vec<(String, u64, String)> = programs
        .iter()
        .map(|(short, reasons)| {
            let told = reasons
                .iter()
                .enumerate()
                .filter(|&(_, &count)| count != 0)
                .map(|(reason, count)| format!("{count} {}", NAMES[reason]))
                .collect::<Vec<_>>()
                .join(", ");
            (short.clone(), reasons.iter().sum(), told)
        })
        .collect();
    ranked.sort_unstable_by(|left, right| right.1.cmp(&left.1).then_with(|| left.0.cmp(&right.0)));
    ranked.truncate(most);
    ranked
}

/// Says after the frame line, for a second of `frames` frames, the entries
/// read and those read null a frame, by why, and the programs that read the
/// most null entries; nothing for a second with nothing read.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's entries and frames are far below 2^52"
)]
fn speak(frames: u64, _long: bool) {
    let read = READ.swap(0, Ordering::Relaxed);
    let nulls: [u64; REASONS] =
        std::array::from_fn(|reason| NULLS[reason].swap(0, Ordering::Relaxed));
    let programs = BY_PROGRAM
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()
        .unwrap_or_default();
    if frames == 0 || read == 0 {
        return;
    }
    let rate = |count: u64| format!("{:.1}", count as f64 / frames as f64);
    let named = worst(&programs, PROGRAMS_TOLD)
        .into_iter()
        .map(|(short, count, told)| format!("{short} {count} ({told})"))
        .collect::<Vec<_>>()
        .join("; ");
    tracing::info!(
        target: "d3d12",
        read = %rate(read),
        null = %rate(nulls.iter().sum()),
        unfit = %rate(nulls[usize::from(UNFIT)]),
        stale = %rate(nulls[usize::from(STALE)]),
        held = %rate(nulls[usize::from(HELD)]),
        past = %rate(nulls[usize::from(PAST)]),
        unwritten = %rate(nulls[usize::from(UNWRITTEN)]),
        programs = if named.is_empty() { "none" } else { named.as_str() },
        "table entries programs read, and those that show the null view by why, a frame (RAVANA_NULL_READS)"
    );
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::{HELD, PAST, REASONS, UNFIT, UNWRITTEN, why, worst};

    /// A slot made shows a view; one not made is never written without a
    /// record, held while it waits for its copy, else unfit.
    #[test]
    fn tells_why_a_slot_shows_nothing() {
        assert_eq!(why(true, true, true), 0);
        assert_eq!(why(true, false, false), 0);
        assert_eq!(why(false, false, true), UNWRITTEN);
        assert_eq!(why(false, true, true), HELD);
        assert_eq!(why(false, true, false), UNFIT);
    }

    /// The programs reading the most null entries come first, ties by
    /// name, each with its reasons, and only as many as asked.
    #[test]
    fn names_the_programs_reading_the_most() {
        let mut programs = HashMap::new();
        let counts = |pairs: &[(u8, u64)]| {
            let mut reasons = [0; REASONS];
            for &(reason, count) in pairs {
                reasons[usize::from(reason)] = count;
            }
            reasons
        };
        programs.insert(String::from("00000000000000aa"), counts(&[(UNFIT, 2)]));
        programs.insert(
            String::from("00000000000000bb"),
            counts(&[(HELD, 3), (PAST, 4)]),
        );
        programs.insert(String::from("00000000000000cc"), counts(&[(UNWRITTEN, 2)]));
        let ranked = worst(&programs, 2);
        assert_eq!(ranked.len(), 2);
        assert_eq!(ranked[0].0, "00000000000000bb");
        assert_eq!(ranked[0].1, 7);
        assert_eq!(ranked[0].2, "3 held for its copy, 4 past the PC heap");
        assert_eq!(ranked[1].0, "00000000000000aa");
        assert_eq!(ranked[1].2, "2 unfit copy");
    }
}
