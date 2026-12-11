//! A recording run's progress, shared without a lock: the recording's
//! driver says each step it starts and how long it lasts where it knows,
//! and whether it went on without seeing the game's first screen; the book
//! counts the pipelines it holds and learns, when the render phases are
//! made and when it is recorded; and the cover over the picture and the
//! file beside the book read it all as one [`Snapshot`], the share of the
//! bar shown only ever moving forward. A step said after a later one is
//! passed over, so the step never goes back either.

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, Ordering};
use std::time::Duration;

use ravana_core::recording::{FILE, Snapshot, Step};

use super::{ADDED, LAST_NEW, STARTED, phases_at};

/// The step under way, when it began and how long it lasts, as one word:
/// the step's number in its low 8 bits, its length in tenths of a second
/// in the 16 above, 0 where not known, and when it began in milliseconds
/// into the run above them; 0 before the first step is said.
static STEP: AtomicU64 = AtomicU64::new(0);

/// The share of the bar shown, in thousandths.
static SHOWN: AtomicU16 = AtomicU16::new(0);

/// The most pipelines the book was counted to hold.
static HOLDS: AtomicU64 = AtomicU64::new(0);

/// Whether the driver went on from the first screen without the logo's
/// look seeing it.
static UNSEEN: AtomicBool = AtomicBool::new(false);

/// The pipelines the book held when it was last said whole, plus one; 0
/// while not known.
static EXPECTED: AtomicU64 = AtomicU64::new(0);

/// The bits of [`STEP`] that hold the step's number.
const NUMBER: u64 = 0xFF;

/// Where [`STEP`] holds the step's length.
const LASTS_AT: u32 = 8;

/// Where [`STEP`] holds when the step began.
const BEGAN_AT: u32 = 24;

/// The word [`STEP`] holds for `step`, begun `began` into the run and
/// lasting `lasts` where known.
fn word(step: Step, lasts: Option<Duration>, began: Duration) -> u64 {
    let tenths = lasts.map_or(0, |lasts| {
        u64::try_from(lasts.as_millis().div_ceil(100))
            .unwrap_or(u64::MAX)
            .clamp(1, u64::from(u16::MAX))
    });
    let began = u64::try_from(began.as_millis())
        .unwrap_or(u64::MAX)
        .min((1 << (64 - BEGAN_AT)) - 1);
    u64::from(step.number()) | (tenths << LASTS_AT) | (began << BEGAN_AT)
}

/// The step, its length where known and when it began that `word` holds;
/// the first step, begun at the start, for 0.
fn unword(word: u64) -> (Step, Option<Duration>, Duration) {
    let step = u8::try_from(word & NUMBER)
        .ok()
        .and_then(Step::from_number)
        .unwrap_or(Step::Starting);
    let tenths = (word >> LASTS_AT) & u64::from(u16::MAX);
    let lasts = (tenths != 0).then(|| Duration::from_millis(tenths * 100));
    (step, lasts, Duration::from_millis(word >> BEGAN_AT))
}

/// Says the run starts `step` now, lasting `lasts` where known; nothing
/// when it is at that step or a later one.
pub fn step(step: Step, lasts: Option<Duration>) {
    let said = word(step, lasts, STARTED.elapsed());
    let _ = STEP.try_update(Ordering::AcqRel, Ordering::Acquire, |now| {
        (u64::from(step.number()) > now & NUMBER).then_some(said)
    });
}

/// Says the driver goes on from the first screen without the logo's look
/// having seen it; said before that step, so a reader of the step reads
/// this too.
pub fn unseen() {
    UNSEEN.store(true, Ordering::Release);
}

/// Counts `count` pipelines in the book, the most counted kept: a run's
/// book only grows, so a count taken from its files as the run starts
/// never takes back one the open book gave.
pub(super) fn holds(count: usize) {
    HOLDS.fetch_max(u64::try_from(count).unwrap_or(u64::MAX), Ordering::Relaxed);
}

/// Says a whole book held `count` pipelines when it was last counted.
pub(super) fn expect(count: u64) {
    EXPECTED.store(count.saturating_add(1), Ordering::Relaxed);
}

/// The run's progress now.
pub fn snapshot() -> Snapshot {
    let (step, lasts, began) = unword(STEP.load(Ordering::Acquire));
    Snapshot {
        step,
        elapsed: STARTED.elapsed(),
        began,
        lasts,
        learned: ADDED.load(Ordering::Relaxed),
        book: HOLDS.load(Ordering::Relaxed),
        expected: EXPECTED.load(Ordering::Relaxed).checked_sub(1),
        phases: phases_at(),
        last_new: Duration::from_millis(LAST_NEW.load(Ordering::Relaxed)),
        unseen: UNSEEN.load(Ordering::Acquire),
    }
}

/// The share of the bar to show for `snapshot`, in thousandths: what it
/// reached, or what was shown before where that is further on.
pub fn shown(snapshot: &Snapshot) -> u16 {
    let reached = snapshot.reached();
    SHOWN.fetch_max(reached, Ordering::AcqRel).max(reached)
}

/// Tells the run's progress now in [`FILE`] in `folder`, its one line
/// written over the last, which a reader that meets it cut short refuses;
/// nothing when the write fails.
pub(super) fn tell(folder: &Path) {
    let now = snapshot();
    let _ = std::fs::write(folder.join(FILE), now.line(shown(&now)));
}

/// Takes away the progress told in [`FILE`] in `folder`, as a recording
/// run ends itself or a later start finds what one ended before it could
/// left; nothing where there is none.
pub fn forget(folder: &Path) {
    let _ = std::fs::remove_file(folder.join(FILE));
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use ravana_core::recording::{FILE, Snapshot, Step};

    use super::{forget, holds, shown, snapshot, step, tell, unseen, unword, word};

    /// A step's word holds its number, its length to a tenth of a second
    /// rounded up and when it began to the millisecond; a step of no known
    /// length reads back as one, and the word before any step as the first
    /// step from the start.
    #[test]
    fn packs_a_step_in_one_word() {
        let packed = word(
            Step::Notices,
            Some(Duration::from_millis(10_050)),
            Duration::from_millis(9_123),
        );
        assert_eq!(
            unword(packed),
            (
                Step::Notices,
                Some(Duration::from_millis(10_100)),
                Duration::from_millis(9_123)
            )
        );
        let open = word(Step::Phases, None, Duration::from_secs(30));
        assert_eq!(unword(open), (Step::Phases, None, Duration::from_secs(30)));
        assert_eq!(unword(0), (Step::Starting, None, Duration::ZERO));
        let long = word(
            Step::Boxes,
            Some(Duration::from_secs(100_000)),
            Duration::ZERO,
        );
        assert_eq!(unword(long).1, Some(Duration::from_millis(6_553_500)));
    }

    /// The step only moves forward: one said after a later one is passed
    /// over, and the same step said again keeps when it began and its
    /// length; the bar shown keeps the furthest share reached, as a new
    /// pipeline in the settling takes the share reached back.
    #[test]
    fn the_step_and_the_bar_move_forward() {
        step(Step::Notices, Some(Duration::from_secs(10)));
        let notices = snapshot();
        step(Step::FirstScreen, Some(Duration::from_secs(2)));
        step(Step::Notices, None);
        let now = snapshot();
        assert_eq!(now.step, Step::Notices);
        assert_eq!(now.began, notices.began);
        assert_eq!(now.lasts, Some(Duration::from_secs(10)));
        step(Step::Boxes, None);
        assert_eq!(snapshot().step, Step::Boxes);
        let settling = |last_new: u64, elapsed: u64| Snapshot {
            step: Step::Settling,
            began: Duration::from_secs(40),
            elapsed: Duration::from_secs(elapsed),
            phases: Some(Duration::from_secs(40)),
            last_new: Duration::from_secs(last_new),
            ..Snapshot::start()
        };
        assert_eq!(shown(&settling(40, 55)), 760);
        assert!(settling(56, 57).reached() < 760);
        assert_eq!(shown(&settling(56, 57)), 760);
        assert_eq!(shown(&settling(56, 80)), 937);
    }

    /// The book's count keeps the most counted, so a smaller count said
    /// after a larger one, as the files counted at the start may be after
    /// the open book's, never takes it back; the first screen read as not
    /// seen once the driver says so.
    #[test]
    fn keeps_the_most_counted() {
        holds(60_486);
        holds(12);
        assert!(snapshot().book >= 60_486);
        holds(60_490);
        assert!(snapshot().book >= 60_490);
        unseen();
        assert!(snapshot().unseen);
    }

    /// The progress told beside the book reads back as a whole line, and is
    /// taken away again; taking away what is not there does nothing.
    #[test]
    fn tells_and_takes_away() {
        let folder = std::env::temp_dir().join(format!("ravana-progress-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        tell(&folder);
        let told = std::fs::read_to_string(folder.join(FILE)).unwrap();
        assert!(Snapshot::read(&told).is_some(), "{told}");
        forget(&folder);
        assert!(!folder.join(FILE).exists());
        forget(&folder);
        let _ = std::fs::remove_dir_all(&folder);
    }
}
