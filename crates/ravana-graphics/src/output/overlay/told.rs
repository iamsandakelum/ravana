//! What the once-a-second lines beside the meter's hand the panels while
//! the full panel or the extended figures show: the write log's questions
//! asked ahead of submissions, the pacing of ray-tracing structure work,
//! the host's two queues, the sends ahead of a submission's lists and the
//! passes promised to submissions, the slots kept on their old pictures,
//! the staged views found and made, the scratch slots refused, the
//! clamps' buffers kept, and the levels streamed textures are asked below
//! the game's choice with what their drop earned; each set written
//! whole by the line that counts it, a few stores once a second, and read
//! whole by the overlay's thread. The ray-tracing structures' counts and
//! the workers a hold of the title added are read where they are kept,
//! atomics and the card's tally, never under a lock.

use super::whole::Whole;

/// The questions asked ahead, a frame: the spans that stood as covered,
/// those asked there, and the milliseconds waited for answers.
static ASKED: Whole<3> = Whole::new();

/// The pacing of structure work: the most found in the air and the
/// milliseconds a frame waited for room.
static PACING: Whole<2> = Whole::new();

/// The host's two queues, a frame: runs on the main and the second queue,
/// compute runs whose own sends went on the main one, then the waits put
/// for the other queue by reason.
static QUEUES: Whole<8> = Whole::new();

/// The milliseconds a frame the buffer objects' and the fed heap's sends
/// took ahead of a submission's lists.
static SENDS: Whole<2> = Whole::new();

/// The passes of sends promised to submissions, a frame.
static PROMISED: Whole<1> = Whole::new();

/// The slots kept on what they showed now.
static HOLDS: Whole<1> = Whole::new();

/// The staged views made and found, a frame.
static STAGED: Whole<2> = Whole::new();

/// The scratch slots' takes refused and those that waited, in the last
/// minute.
static SCRATCH: Whole<2> = Whole::new();

/// The mebibytes of the clamps' buffers kept for the next lists.
static CLAMPS: Whole<1> = Whole::new();

/// The levels streamed textures are asked below the game's choice and the
/// mebibytes their drop earned.
static DETAIL: Whole<2> = Whole::new();

/// Takes the questions asked ahead of submissions, a frame: the spans that
/// stood as `covered`, those asked `there`, and the milliseconds `waited`
/// for answers still being asked.
pub fn asked_second(covered: f64, there: f64, waited: f64) {
    if super::figures_shown() {
        ASKED.write(&[covered, there, waited]);
    }
}

/// Takes the pacing of ray-tracing structure work: the most found `in_air`
/// before a submission and the milliseconds a frame `waited` for room.
pub fn pacing_second(in_air: f64, waited: f64) {
    if super::figures_shown() {
        PACING.write(&[in_air, waited]);
    }
}

/// Takes the host's two queues a frame, `counts` in the order their line
/// tells them: runs on the main and the second queue, compute runs whose
/// own sends went on the main one, and the waits for the other queue for
/// a compute run behind the main queue, a main run meeting a compute run,
/// a memory wait passed, a game queue's order and Ravana's own work.
pub fn queues_second(counts: &[f64; 8]) {
    if super::figures_shown() {
        QUEUES.write(counts);
    }
}

/// Takes the milliseconds a frame the buffer objects' sends, or their
/// sweep alone, and the fed heap's, or the promise of the sender's next
/// pass, took ahead of a submission's lists.
pub fn sends_second(objects: f64, feed: f64) {
    if super::figures_shown() {
        SENDS.write(&[objects, feed]);
    }
}

/// Takes the passes of sends promised to submissions, a frame.
pub fn promised_second(promised: f64) {
    if super::figures_shown() {
        PROMISED.write(&[promised]);
    }
}

/// Takes the slots kept on their old pictures while their new copies wait
/// to be filled, `held` now.
pub fn holds_second(held: f64) {
    if super::figures_shown() {
        HOLDS.write(&[held]);
    }
}

/// Takes the staged views `made` and `found` a frame for the tables read
/// through lists.
pub fn staged_second(made: f64, found: f64) {
    if super::figures_shown() {
        STAGED.write(&[made, found]);
    }
}

/// Takes the scratch slots' takes `refused` and those that `waited` for
/// slots to come back, in the last minute.
pub fn scratch_minute(refused: f64, waited: f64) {
    if super::figures_shown() {
        SCRATCH.write(&[refused, waited]);
    }
}

/// Takes the `bytes` of the clamps' buffers kept for the next lists.
#[expect(
    clippy::cast_precision_loss,
    reason = "the kept mebibytes are far below 2^52"
)]
pub fn clamps_kept(bytes: u64) {
    if super::figures_shown() {
        CLAMPS.write(&[(bytes >> 20) as f64]);
    }
}

/// Takes the levels streamed textures are asked `below` the game's choice
/// and the mebibytes `earned` by their drop, the fall of the card's use or
/// what it emptied inside the blocks textures are cut from.
pub fn detail_second(below: u32, earned: u64) {
    if super::figures_shown() {
        DETAIL.write(&[
            f64::from(below),
            f64::from(u32::try_from(earned >> 20).unwrap_or(u32::MAX)),
        ]);
    }
}

/// The questions asked ahead of submissions, a frame.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Asked {
    /// The spans that stood as covered by an answer asked ahead.
    pub covered: f64,
    /// Those asked there and then.
    pub there: f64,
    /// The milliseconds waited for answers still being asked.
    pub waited: f64,
}

impl Asked {
    /// The share of the spans an answer asked ahead covered, in percent;
    /// none without spans.
    pub(super) fn covered_share(&self) -> Option<f64> {
        let spans = self.covered + self.there;
        (spans > 0.0).then(|| self.covered / spans * 100.0)
    }
}

/// The pacing of ray-tracing structure work.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Pacing {
    /// The most found in the air before a submission, in milliseconds.
    pub in_air: f64,
    /// The milliseconds a frame waited for room.
    pub waited: f64,
}

/// The host's two queues, a frame.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Queues {
    /// Runs on the main queue.
    pub main: f64,
    /// Runs on the second queue.
    pub second: f64,
    /// The waits for the other queue by reason, in the order of
    /// [`WHY_NAMES`].
    pub waits: [f64; 5],
}

/// The reasons a run waited for the other queue, as the panels name them:
/// a compute run behind the main queue, a main run meeting a compute run,
/// a memory wait passed, a game queue's order and Ravana's own work.
pub(super) const WHY_NAMES: [&str; 5] = ["BEHIND", "MET", "PASSED", "ORDER", "OWN"];

impl Queues {
    /// The waits for the other queue, a frame, of every reason.
    pub(super) fn all_waits(&self) -> f64 {
        self.waits.iter().sum()
    }
}

/// The sends ahead of a submission's lists and the passes promised.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Sends {
    /// The buffer objects' milliseconds a frame.
    pub objects: f64,
    /// The fed heap's milliseconds a frame.
    pub feed: f64,
    /// The passes promised a frame; none before the copy queue told any.
    pub promised: Option<f64>,
}

/// The slots kept on their old pictures.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Holds {
    /// Those kept now.
    pub held: f64,
}

/// The levels streamed textures are asked below the game's choice, while
/// the card's memory asks for fewer.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Detail {
    /// The levels taken off.
    pub below: f64,
    /// The mebibytes the drop earned.
    pub earned: f64,
}

/// The staged views of the tables read through lists, a frame.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Staged {
    /// Made into the staged region.
    pub made: f64,
    /// Found standing there.
    pub found: f64,
}

/// The scratch slots' takes in the last minute.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Scratch {
    /// Refused, a table not made.
    pub refused: f64,
    /// Waited for slots to come back.
    pub waited: f64,
}

/// The host's ray-tracing structures, since the start.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Rays {
    /// The card's measured time over the estimate, learnt, 1 at least.
    pub learnt: f64,
    /// The chunks of structure work measured past 100 ms.
    pub slow: u64,
    /// Of those, the chunks measured past 250 ms.
    pub stuck: u64,
    /// The addresses never built again after a build past 250 ms.
    pub quarantined: u64,
    /// The instances that named a bottom level the card had not built yet
    /// in its order.
    pub unbuilt: u64,
}

/// What the lines told and the counters kept give the panels, each part
/// once told.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Told {
    /// The questions asked ahead.
    pub asked: Option<Asked>,
    /// The pacing of structure work.
    pub pacing: Option<Pacing>,
    /// The host's two queues.
    pub queues: Option<Queues>,
    /// The sends ahead of the lists.
    pub sends: Option<Sends>,
    /// The slots kept on their old pictures.
    pub holds: Option<Holds>,
    /// The staged views.
    pub staged: Option<Staged>,
    /// The scratch slots refused.
    pub scratch: Option<Scratch>,
    /// The clamps' buffers kept, in mebibytes.
    pub clamps: Option<f64>,
    /// The streamed textures' levels below the game's choice.
    pub detail: Option<Detail>,
    /// The ray-tracing structures, while host structures are built.
    pub rays: Option<Rays>,
    /// The workers a hold of the title added, running now.
    pub workers: usize,
    /// Whether the host has a second queue for the game's compute work.
    pub second_queue: bool,
}

/// What the lines last told and the counters kept give now.
pub(super) fn gather() -> Told {
    Told {
        asked: ASKED.read().map(|[covered, there, waited]| Asked {
            covered,
            there,
            waited,
        }),
        pacing: PACING
            .read()
            .map(|[in_air, waited]| Pacing { in_air, waited }),
        queues: QUEUES.read().map(|counts| Queues {
            main: counts[0],
            second: counts[1],
            waits: [counts[3], counts[4], counts[5], counts[6], counts[7]],
        }),
        sends: SENDS.read().map(|[objects, feed]| Sends {
            objects,
            feed,
            promised: PROMISED.read().map(|[promised]| promised),
        }),
        holds: HOLDS.read().map(|[held]| Holds { held }),
        staged: STAGED.read().map(|[made, found]| Staged { made, found }),
        scratch: SCRATCH
            .read()
            .map(|[refused, waited]| Scratch { refused, waited }),
        clamps: CLAMPS.read().map(|[mib]| mib),
        detail: DETAIL
            .read()
            .map(|[below, earned]| Detail { below, earned }),
        rays: rays(),
        workers: crate::pipeline::build_queue::hold_workers(),
        second_queue: crate::host::made().is_some_and(crate::host::Host::has_second),
    }
}

/// The host's ray-tracing structures' counts, while they are built on the
/// host; none otherwise.
fn rays() -> Option<Rays> {
    let counts = crate::structures::panel_counts()?;
    Some(Rays {
        learnt: counts.learnt,
        slow: counts.slow,
        stuck: counts.stuck,
        quarantined: counts.quarantined,
        unbuilt: counts.unbuilt,
    })
}

#[cfg(test)]
mod tests {
    use super::{Asked, Queues};

    /// The share an answer asked ahead covered comes of the spans covered
    /// and asked there, none without any; the waits for the other queue
    /// add up across their reasons.
    #[test]
    fn works_out_shares_and_sums() {
        let asked = Asked {
            covered: 9.0,
            there: 3.0,
            waited: 0.2,
        };
        assert_eq!(asked.covered_share(), Some(75.0));
        assert_eq!(Asked::default().covered_share(), None);
        let queues = Queues {
            main: 30.0,
            second: 12.0,
            waits: [1.0, 0.5, 0.25, 0.0, 0.25],
        };
        assert!((queues.all_waits() - 2.0).abs() < 1e-9);
    }
}
