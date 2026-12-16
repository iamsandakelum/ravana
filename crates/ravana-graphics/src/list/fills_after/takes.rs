//! Fills of constants over buffers taken as the card's,
//! `RAVANA_FILLS_OVER_TAKES`, on unless 0. A buffer the card writes that
//! `crate::memory::taken` takes holds in title memory only what the
//! processor wrote: its copy on the card is the buffer, and what shaders
//! write stays there, never brought back. A fill taken from title memory
//! over one read the processor's bytes, the buffer's first or those of the
//! processor's last close, never the value the card worked out, where the
//! console's card reads what it wrote. With the switch such a fill is
//! copied by the card at its bind out of the take's copy, as a fill after
//! a write of its own list is: it reads what the card wrote there before
//! it, in its list, an earlier list of its submission or an earlier
//! submission. The fill goes to the card at the bind, so no step of the
//! submission takes it again: where a write of its own list meets the
//! bytes, the copy after that write serves it first.
//!
//! A line every ten seconds tells, a frame, the fills so copied and the
//! programs reading them the most.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

use ravana_core::switches::{Flag, Rule};

/// Whether a fill whose bytes a buffer taken as the card's holds is copied
/// by the card at its bind out of the take's copy:
/// `RAVANA_FILLS_OVER_TAKES`, on unless 0.
static OVER_TAKES: Flag = Flag::new("RAVANA_FILLS_OVER_TAKES", Rule::OnUnlessZero);

#[cfg(test)]
thread_local! {
    /// A test's word, for its own thread alone, on the switch: none as it
    /// says.
    static FORCED: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// The programs the line names at most.
const NAMED: usize = 6;

/// The meter's longer lines between two of this line's.
const LONGER_LINES: u64 = 2;

/// Since the line, the fills over takes copied on the card.
static COPIED: AtomicU64 = AtomicU64::new(0);

/// Since the line, the fills over takes copied on the card by the short
/// hash of the program reading them.
static READERS: Mutex<BTreeMap<u64, u64>> = Mutex::new(BTreeMap::new());

/// Whether the line was given to the meter.
static SPEAKING: AtomicBool = AtomicBool::new(false);

/// The meter's longer lines seen, to speak every [`LONGER_LINES`] of them.
static LONGER: AtomicU64 = AtomicU64::new(0);

/// Whether a fill whose bytes a buffer taken as the card's holds is copied
/// by the card at its bind: `RAVANA_FILLS_OVER_TAKES`, or a test's word.
pub fn on() -> bool {
    #[cfg(test)]
    if let Some(forced) = FORCED.get() {
        return forced;
    }
    OVER_TAKES.on()
}

/// Has the calling test's fills over takes copied by the card at their
/// bind, or not, whatever `RAVANA_FILLS_OVER_TAKES` says; none goes back to
/// it.
#[cfg(test)]
pub fn force(on: Option<bool>) {
    FORCED.set(on);
}

/// Counts a fill over a take copied on the card for the program of short
/// hash `reader`, the line given to the meter the first time.
pub fn copied(reader: u64) {
    if !SPEAKING.swap(true, Ordering::Relaxed) {
        crate::output::meter::add_speaker(speak);
    }
    COPIED.fetch_add(1, Ordering::Relaxed);
    *READERS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .entry(reader)
        .or_default() += 1;
}

/// `count` a frame of `frames` frames.
#[expect(
    clippy::cast_precision_loss,
    reason = "counts and frames stay far below 2^52"
)]
fn per_frame(count: u64, frames: u64) -> f64 {
    count as f64 / frames.max(1) as f64
}

/// The programs of `held`, by short hash, with their fills, the most first,
/// at most [`NAMED`], each as its hash and its fills, a comma between.
fn named(held: BTreeMap<u64, u64>) -> String {
    let mut readers: Vec<(u64, u64)> = held.into_iter().collect();
    readers.sort_by_key(|&(reader, fills)| (std::cmp::Reverse(fills), reader));
    readers
        .iter()
        .take(NAMED)
        .map(|&(reader, fills)| format!("{reader:016x}:{fills}"))
        .collect::<Vec<String>>()
        .join(",")
}

/// Tells every second longer line of the meter, a frame of `frames` frames
/// since it last spoke, the fills over takes copied on the card and the
/// programs reading them the most, each with its fills.
fn speak(frames: u64, long: bool) {
    static FRAMES: AtomicU64 = AtomicU64::new(0);
    let frames = FRAMES.fetch_add(frames, Ordering::Relaxed) + frames;
    if !long || LONGER.fetch_add(1, Ordering::Relaxed) % LONGER_LINES != LONGER_LINES - 1 {
        return;
    }
    FRAMES.store(0, Ordering::Relaxed);
    let copied = COPIED.swap(0, Ordering::Relaxed);
    let readers = named(std::mem::take(
        &mut *READERS.lock().unwrap_or_else(PoisonError::into_inner),
    ));
    tracing::info!(target: "host", over_takes = format_args!("{:.2}", per_frame(copied, frames)), take_readers = readers.as_str(), "constant fills a frame over buffers taken as the card's, copied by the card at their bind out of the take's copy, with the programs reading them the most (RAVANA_FILLS_OVER_TAKES)");
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::named;

    /// The line names the programs with the most fills first, a hash
    /// breaking ties, at most six.
    #[test]
    fn names_the_programs_reading_the_most() {
        let held: BTreeMap<u64, u64> = (1..=8).map(|reader| (reader, reader % 3)).collect();
        assert_eq!(
            named(held),
            "0000000000000002:2,0000000000000005:2,0000000000000008:2,0000000000000001:1,\
             0000000000000004:1,0000000000000007:1"
        );
    }
}
