//! The card's share of host builds a frame. The title asks for whole areas'
//! bottom levels at once as they stream in, thousands a call at the start
//! of play, and a submission holding them all keeps the card busy for
//! seconds; once the game's window leaves the front Windows asks the card
//! to give way within its two seconds and, past them, takes the card back.
//! So a frame gives the card at most 6 ms of the time its structure work
//! is estimated to take (`cost`), top levels counted though never held,
//! updates counted as updates only where a structure built for updates
//! stands at their source; a bottom level past what is left waits, unless
//! no bottom level went yet that frame, when one of up to 250 ms goes alone;
//! one past 250 ms is never built, refused. With
//! `RAVANA_RT_COST_BUDGET=0` a frame gives instead at most
//! `RAVANA_RT_BUILDS_PER_FRAME` builds and rehydrates of bottom levels,
//! 256 unless set, with at most 64 MiB of the indices and positions they
//! read, and at most 2,048 updates, at least one build always given;
//! `RAVANA_RT_BUILDS_PER_FRAME=0` gives every one at once either way. What
//! waits goes, oldest first, at the next calls of a later frame, and the
//! instances naming a bottom level that waits name none meanwhile, as for
//! any not built. A build asked again for the same address replaces the
//! one waiting there, memory the title gives back takes the builds waiting
//! in it, and a copy of a bottom level that waits has it built at once.
//! The title's copies and Ravana's own compactions always go, their bytes'
//! estimate counted against the frame's share.

use std::collections::VecDeque;
use std::sync::{Mutex, PoisonError};

use ravana_core::switches::{Flag, Number, Rule};

use super::{Inputs, Job, UPDATE, cost, index_format, timing};

/// `RAVANA_RT_BUILDS_PER_FRAME`: the builds and rehydrates of bottom
/// levels a frame gives the card, 0 for all.
static BUILDS: Number = Number::new("RAVANA_RT_BUILDS_PER_FRAME");

/// Whether a frame's share is counted in the card's time its work is
/// estimated to take: `RAVANA_RT_COST_BUDGET`, on unless 0.
static COSTED: Flag = Flag::new("RAVANA_RT_COST_BUDGET", Rule::OnUnlessZero);

/// The builds a frame gives unless set.
const BUILDS_UNSET: u32 = 256;

/// The bytes of the indices and positions a frame's builds read, at most.
const BYTES: u64 = 64 << 20;

/// The updates a frame gives, at most.
const REFITS: u32 = 2048;

/// The nanoseconds of estimate a frame gives structure work.
const FRAME_NANOS: u64 = 6_000_000;

/// The nanoseconds of estimate past which a bottom level is never built.
pub(super) const MOST_NANOS: u64 = 250_000_000;

/// The nanoseconds of estimate past which an item of structure work goes
/// to the card only alone, the submission line waiting for every other's
/// to land first (`HostList::structure_work`).
pub(super) const ALONE_NANOS: u64 = 50_000_000;

/// What a frame gives at most.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Caps {
    /// Builds and rehydrates.
    pub(super) builds: u32,
    /// Bytes their inputs hold.
    pub(super) bytes: u64,
    /// Updates.
    pub(super) refits: u32,
    /// The nanoseconds of estimate, which stand for the three counts above
    /// where they are given.
    pub(super) nanos: Option<u64>,
}

/// What a frame gives as the switches say: none where they ask for all.
pub(super) fn caps() -> Option<Caps> {
    let builds = BUILDS
        .get()
        .and_then(|value| u32::try_from(value).ok())
        .unwrap_or(BUILDS_UNSET);
    (builds > 0).then_some(Caps {
        builds,
        bytes: BYTES,
        refits: REFITS,
        nanos: costed().then(|| {
            if timing::halved() {
                FRAME_NANOS / 2
            } else {
                FRAME_NANOS
            }
        }),
    })
}

/// Whether the frame's share is counted in estimated time, as
/// `RAVANA_RT_COST_BUDGET` says, the chunks of a level's builds cut by it
/// too.
pub(super) fn costed() -> bool {
    COSTED.on()
}

/// What a frame has given so far.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct Given {
    /// The frame.
    frame: u64,
    /// Builds and rehydrates given.
    builds: u32,
    /// Bytes their inputs hold.
    bytes: u64,
    /// Updates given.
    refits: u32,
    /// The nanoseconds of estimate given, top levels' among them.
    spent: u64,
}

impl Given {
    /// Starts afresh at `frame` when it is another than this one's.
    fn roll(&mut self, frame: u64) {
        if frame != self.frame {
            *self = Self {
                frame,
                ..Self::default()
            };
        }
    }

    /// Whether `job`, estimated at `nanos` and an update when `refit`,
    /// fits in what `caps` leaves, counted when it does: within the
    /// frame's estimate, or alone where no bottom level went yet that
    /// frame; without an estimate, within the counts, a frame's first
    /// build always fitting.
    fn admit(&mut self, job: &Job, caps: Caps, (nanos, refit): (u64, bool)) -> bool {
        if let Some(frame) = caps.nanos {
            let fits =
                self.spent.saturating_add(nanos) <= frame || (self.builds == 0 && self.refits == 0);
            if fits {
                self.spent = self.spent.saturating_add(nanos);
                if refit {
                    self.refits += 1;
                } else {
                    self.builds += 1;
                }
            }
            return fits;
        }
        if job.flags & UPDATE != 0 {
            let fits = self.refits < caps.refits;
            self.refits += u32::from(fits);
            return fits;
        }
        let bytes = input_bytes(job);
        let fits = self.builds == 0
            || (self.builds < caps.builds && self.bytes.saturating_add(bytes) <= caps.bytes);
        if fits {
            self.builds += 1;
            self.bytes = self.bytes.saturating_add(bytes);
        }
        fits
    }
}

/// The bytes of the indices and positions `job` reads: a bottom level's
/// geometries', none for another.
pub(super) fn input_bytes(job: &Job) -> u64 {
    let Ok(Inputs::Bottom(geometries)) = &job.inputs else {
        return 0;
    };
    geometries
        .iter()
        .map(|triangles| {
            let index = index_format(triangles.index_format).map_or(2, |(_, bytes)| bytes);
            u64::from(triangles.indices) * index + u64::from(triangles.vertices) * triangles.stride
        })
        .sum()
}

/// Whether `job` waits its turn: a bottom level the card would build; a
/// top level, or a job refused already, is never held.
fn held(job: &Job) -> bool {
    matches!(job.inputs, Ok(Inputs::Bottom(_)))
}

/// What a call gives the card: the builds waiting that now fit, each with
/// whether it is a rehydrate, the call's own jobs that go now, and those
/// refused as estimated past [`MOST_NANOS`].
pub(super) type Split = (Vec<(Job, bool)>, Vec<Job>, Vec<Job>);

/// The builds waiting and what the frame gave.
#[derive(Debug, Default)]
pub(super) struct Queue {
    /// What the current frame gave.
    given: Given,
    /// The bottom levels waiting, oldest first, each with whether it is a
    /// rehydrate.
    waiting: VecDeque<(Job, bool)>,
    /// Builds and updates held for a later frame since the start.
    held: u64,
}

impl Queue {
    /// A queue with nothing waiting.
    pub(super) const fn new() -> Self {
        Self {
            given: Given {
                frame: 0,
                builds: 0,
                bytes: 0,
                refits: 0,
                spent: 0,
            },
            waiting: VecDeque::new(),
            held: 0,
        }
    }

    /// What a call at `frame` asking `jobs`, rehydrates when `rehydrate`,
    /// gives the card under `caps`, `weigh` telling each job's estimate and
    /// whether it runs as an update:
    /// the builds waiting that now fit, oldest first, each with whether it
    /// is a rehydrate, then this call's jobs that fit, its top levels,
    /// counted, and refused jobs among them; with an estimate, the bottom
    /// levels past [`MOST_NANOS`] apart, refused; the rest wait. A job
    /// asked for an address replaces one waiting there.
    pub(super) fn split(
        &mut self,
        frame: u64,
        (jobs, rehydrate): (Vec<Job>, bool),
        caps: Caps,
        weigh: &dyn Fn(&Job) -> (u64, bool),
    ) -> Split {
        self.given.roll(frame);
        self.waiting.retain(|(waiting, _)| {
            !jobs
                .iter()
                .any(|job| job.destination == waiting.destination)
        });
        let costed = caps.nanos.is_some();
        let mut earlier = Vec::new();
        while let Some((job, _)) = self.waiting.front() {
            if !self.given.admit(job, caps, weigh(job)) {
                break;
            }
            earlier.extend(self.waiting.pop_front());
        }
        let mut now = Vec::with_capacity(jobs.len());
        let mut refused = Vec::new();
        for job in jobs {
            let (nanos, refit) = weigh(&job);
            if !held(&job) {
                if costed {
                    self.given.spent = self.given.spent.saturating_add(nanos);
                }
                now.push(job);
            } else if costed && nanos > MOST_NANOS {
                refused.push(job);
            } else if self.waiting.is_empty() && self.given.admit(&job, caps, (nanos, refit)) {
                now.push(job);
            } else {
                self.held += 1;
                self.waiting.push_back((job, rehydrate));
            }
        }
        (earlier, now, refused)
    }

    /// Takes out the build waiting at `destination`, to be given at once.
    pub(super) fn take(&mut self, destination: u64) -> Option<(Job, bool)> {
        let place = self
            .waiting
            .iter()
            .position(|(job, _)| job.destination == destination)?;
        self.waiting.remove(place)
    }

    /// Drops the builds waiting at addresses from `start` up to `end`, the
    /// memory the title gave back; how many.
    pub(super) fn forget(&mut self, start: u64, end: u64) -> usize {
        let before = self.waiting.len();
        self.waiting
            .retain(|(job, _)| job.destination < start || job.destination >= end);
        before - self.waiting.len()
    }

    /// The builds waiting now and those held since the start.
    pub(super) fn figures(&self) -> (usize, u64) {
        (self.waiting.len(), self.held)
    }
}

/// The run's queue.
static QUEUE: Mutex<Queue> = Mutex::new(Queue::new());

/// What a call asking `jobs`, rehydrates when `rehydrate`, gives the card
/// this frame, `refits` telling which run as updates, each estimate times
/// the ratio the card's measured time taught (`timing`), as
/// [`Queue::split`] tells; every job where the switch asks for all.
pub(super) fn split(jobs: Vec<Job>, rehydrate: bool, refits: &dyn Fn(&Job) -> bool) -> Split {
    let Some(caps) = caps() else {
        return (Vec::new(), jobs, Vec::new());
    };
    let weigh = |job: &Job| {
        let refit = refits(job);
        (timing::learnt(cost::of_job(job, refit)), refit)
    };
    QUEUE.lock().unwrap_or_else(PoisonError::into_inner).split(
        crate::frames_begun(),
        (jobs, rehydrate),
        caps,
        &weigh,
    )
}

/// Takes out the build waiting at `destination`, to be given at once.
pub(super) fn take(destination: u64) -> Option<(Job, bool)> {
    QUEUE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take(destination)
}

/// Counts `nanos` of estimate against the frame's share for work that
/// always goes, a title's copy or a compaction of Ravana's own, with the
/// cost budget.
pub(super) fn spend(nanos: u64) {
    if !costed() {
        return;
    }
    let mut queue = QUEUE.lock().unwrap_or_else(PoisonError::into_inner);
    queue.given.roll(crate::frames_begun());
    queue.given.spent = queue.given.spent.saturating_add(nanos);
}

/// Drops the builds waiting in memory from `start` up to `end`.
pub(super) fn forget(start: u64, end: u64) {
    QUEUE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .forget(start, end);
}

/// The builds waiting now and those held since the start.
pub(super) fn figures() -> (usize, u64) {
    QUEUE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .figures()
}

#[cfg(test)]
mod tests {
    use super::{Caps, FRAME_NANOS, MOST_NANOS, Queue, input_bytes};
    use crate::structures::{Inputs, Instances, Job, Refusal, Triangles, UPDATE};

    /// A bottom level of one geometry of `indices` 16-bit indices and 12
    /// vertices 16 bytes apart at `destination`, an update when `update`.
    fn bottom(destination: u64, indices: u32, update: bool) -> Job {
        Job {
            destination,
            span: 4096,
            flags: if update { UPDATE } else { 0 },
            source: destination,
            inputs: Ok(Inputs::Bottom(vec![Triangles {
                index_format: 57,
                vertex_format: 6,
                indices,
                vertices: 12,
                stride: 16,
                ..Triangles::default()
            }])),
        }
    }

    /// A top level of `count` instances at `destination`.
    fn top(destination: u64, count: u32) -> Job {
        Job {
            inputs: Ok(Inputs::Top(Instances {
                count,
                ..Instances::default()
            })),
            ..bottom(destination, 3, false)
        }
    }

    /// The addresses of `jobs`.
    fn at(jobs: &[Job]) -> Vec<u64> {
        jobs.iter().map(|job| job.destination).collect()
    }

    /// Two builds and one update a frame, room for any bytes.
    const CAPS: Caps = Caps {
        builds: 2,
        bytes: 1 << 20,
        refits: 1,
        nanos: None,
    };

    /// The frame's estimate given in place of the counts.
    const COSTED: Caps = Caps {
        nanos: Some(FRAME_NANOS),
        ..CAPS
    };

    /// Each job's estimate, an update running as one where flagged so.
    fn flagged(job: &Job) -> (u64, bool) {
        let refit = job.flags & UPDATE != 0;
        (crate::structures::cost::of_job(job, refit), refit)
    }

    /// A bottom level's bytes are its indices' and its positions'.
    #[test]
    fn a_build_reads_its_indices_and_positions() {
        assert_eq!(input_bytes(&bottom(0, 6, false)), 6 * 2 + 12 * 16);
        assert_eq!(input_bytes(&top(0, 1)), 0);
    }

    /// By the counts, a frame gives its builds and updates up to the caps
    /// and holds the rest in order; top levels and refused jobs are never
    /// held; the next frame gives the oldest first, a call's own after
    /// them.
    #[test]
    fn builds_past_the_frame_wait_for_the_next() {
        let mut queue = Queue::new();
        let refused = Job {
            inputs: Err(Refusal::Empty),
            ..bottom(0x60, 3, false)
        };
        let jobs = vec![
            bottom(0x10, 3, false),
            bottom(0x20, 3, false),
            bottom(0x30, 3, false),
            top(0x40, 1),
            bottom(0x50, 3, true),
            refused,
        ];
        let (earlier, now, _) = queue.split(1, (jobs, true), CAPS, &flagged);
        assert_eq!(earlier.len(), 0);
        assert_eq!(at(&now), [0x10, 0x20, 0x40, 0x60]);
        assert_eq!(queue.figures(), (2, 2));
        let (earlier, now, _) =
            queue.split(1, (vec![bottom(0x70, 3, false)], false), CAPS, &flagged);
        assert!(earlier.is_empty() && now.is_empty());
        let (earlier, now, _) =
            queue.split(2, (vec![bottom(0x80, 3, false)], false), CAPS, &flagged);
        let earlier: Vec<(u64, bool)> = earlier
            .into_iter()
            .map(|(job, rehydrate)| (job.destination, rehydrate))
            .collect();
        assert_eq!(earlier, [(0x30, true), (0x50, true), (0x70, false)]);
        assert_eq!(now.len(), 0);
        assert_eq!(queue.figures(), (1, 4));
    }

    /// By the counts, a frame's first build is given whatever its bytes,
    /// so none waits for ever; past it the bytes cap holds.
    #[test]
    fn the_first_build_of_a_frame_always_goes() {
        let mut queue = Queue::new();
        let caps = Caps { bytes: 64, ..CAPS };
        let jobs = vec![bottom(0x10, 300, false), bottom(0x20, 3, false)];
        let (_, now, _) = queue.split(5, (jobs, false), caps, &flagged);
        assert_eq!(at(&now), [0x10]);
    }

    /// By the estimate, a frame gives bottom levels while 6 ms of it is
    /// left, top levels counted first and never held, and holds the rest
    /// in order, a small build behind a held one held too; an update is
    /// counted as one only where it runs as one.
    #[test]
    fn a_frame_gives_its_estimate() {
        let mut queue = Queue::new();
        let big = 90_000 * 3;
        let jobs = vec![
            top(0x10, 20_000),
            bottom(0x20, big, false),
            bottom(0x30, big, false),
            bottom(0x40, big, true),
            bottom(0x50, big, false),
            bottom(0x60, 3, false),
        ];
        let (earlier, now, refused) = queue.split(1, (jobs, false), COSTED, &flagged);
        assert!(earlier.is_empty() && refused.is_empty());
        assert_eq!(at(&now), [0x10, 0x20, 0x30, 0x40]);
        assert_eq!(queue.figures(), (2, 2));
        let updates = || (1..=4).map(|at| bottom(at * 0x100, big, true)).collect();
        let (_, now, _) = Queue::new().split(1, (updates(), false), COSTED, &flagged);
        assert_eq!(now.len(), 4);
        let as_builds = |job: &Job| (crate::structures::cost::of_job(job, false), false);
        let (_, now, _) = Queue::new().split(1, (updates(), false), COSTED, &as_builds);
        assert_eq!(now.len(), 3);
    }

    /// By the estimate, a bottom level past the frame's whole share goes
    /// alone where no bottom level went yet that frame, top levels before
    /// it or not, and waits for such a frame otherwise, oldest first; one
    /// past 250 ms is refused at once.
    #[test]
    fn a_great_build_goes_alone_and_a_greater_one_never() {
        let mut queue = Queue::new();
        let great = 3 * 1_000_000;
        let greater = 3 * u32::try_from(MOST_NANOS / 20).unwrap_or(u32::MAX);
        let jobs = vec![
            top(0x10, 10),
            bottom(0x20, great, false),
            bottom(0x30, 3, false),
            bottom(0x40, greater, false),
        ];
        let (_, now, refused) = queue.split(1, (jobs, false), COSTED, &flagged);
        assert_eq!(at(&now), [0x10, 0x20]);
        assert_eq!(at(&refused), [0x40]);
        assert_eq!(queue.figures().0, 1);
        let (earlier, now, _) = queue.split(
            1,
            (vec![bottom(0x50, great, false)], false),
            COSTED,
            &flagged,
        );
        assert!(earlier.is_empty() && now.is_empty());
        let waited = |given: Vec<(Job, bool)>| -> Vec<u64> {
            given.into_iter().map(|(job, _)| job.destination).collect()
        };
        let (earlier, _, _) = queue.split(2, (Vec::new(), false), COSTED, &flagged);
        assert_eq!(waited(earlier), [0x30]);
        let (earlier, _, _) = queue.split(3, (Vec::new(), false), COSTED, &flagged);
        assert_eq!(waited(earlier), [0x50]);
        assert_eq!(queue.figures().0, 0);
    }

    /// A build asked again for an address replaces the one waiting there;
    /// a copy takes out the one it copies; memory given back takes those
    /// in it.
    #[test]
    fn waiting_builds_are_replaced_taken_and_forgotten() {
        let mut queue = Queue::new();
        let jobs = (1..=6).map(|at| bottom(at * 0x10, 3, false)).collect();
        let (_, now, _) = queue.split(1, (jobs, false), CAPS, &flagged);
        assert_eq!(at(&now), [0x10, 0x20]);
        assert_eq!(queue.figures().0, 4);
        let (_, now, _) = queue.split(1, (vec![bottom(0x30, 6, false)], false), CAPS, &flagged);
        assert_eq!(now.len(), 0);
        assert_eq!(queue.figures().0, 4);
        assert_eq!(queue.take(0x40).map(|(job, _)| job.destination), Some(0x40));
        assert_eq!(queue.take(0x40), None);
        assert_eq!(queue.forget(0x50, 0x60), 1);
        assert_eq!(queue.figures().0, 2);
    }
}
