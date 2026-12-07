//! The card's share of host builds a frame. The title asks for whole areas'
//! bottom levels at once as they stream in, thousands a call at the start
//! of play, and a submission holding them all keeps the card busy for
//! seconds; once the game's window leaves the front Windows asks the card
//! to give way within its two seconds and, past them, takes the card back.
//! So a frame gives the card at most `RAVANA_RT_BUILDS_PER_FRAME` builds
//! and rehydrates of bottom levels, 256 unless set (0 gives every one at
//! once, as before), with at most 64 MiB of the indices and positions they
//! read, and at most 2,048 updates, at least one build always given so no
//! build waits for ever; the rest wait, oldest first, for the next calls of
//! a later frame, and the instances naming a bottom level that waits name
//! none meanwhile, as for any not built. A build asked again for the same
//! address replaces the one waiting there, memory the title gives back
//! takes the builds waiting in it, and a copy of a bottom level that waits
//! has it built at once. Top levels are never held: they are few and the
//! frame's rays need them.

use std::collections::VecDeque;
use std::sync::{Mutex, PoisonError};

use ravana_core::switches::Number;

use super::{Inputs, Job, UPDATE, index_format};

/// `RAVANA_RT_BUILDS_PER_FRAME`: the builds and rehydrates of bottom
/// levels a frame gives the card, 0 for all.
static BUILDS: Number = Number::new("RAVANA_RT_BUILDS_PER_FRAME");

/// The builds a frame gives unless set.
const BUILDS_UNSET: u32 = 256;

/// The bytes of the indices and positions a frame's builds read, at most.
const BYTES: u64 = 64 << 20;

/// The updates a frame gives, at most.
const REFITS: u32 = 2048;

/// What a frame gives at most.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Caps {
    /// Builds and rehydrates.
    pub(super) builds: u32,
    /// Bytes their inputs hold.
    pub(super) bytes: u64,
    /// Updates.
    pub(super) refits: u32,
}

/// What a frame gives as the switch says: none where it asks for all.
pub(super) fn caps() -> Option<Caps> {
    let builds = BUILDS
        .get()
        .and_then(|value| u32::try_from(value).ok())
        .unwrap_or(BUILDS_UNSET);
    (builds > 0).then_some(Caps {
        builds,
        bytes: BYTES,
        refits: REFITS,
    })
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

    /// Whether `job` fits in what `caps` leaves, counted when it does; a
    /// frame's first build always fits.
    fn admit(&mut self, job: &Job, caps: Caps) -> bool {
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
            },
            waiting: VecDeque::new(),
            held: 0,
        }
    }

    /// What a call at `frame` asking `jobs`, rehydrates when `rehydrate`,
    /// gives the card under `caps`: the builds waiting that now fit, oldest
    /// first, each with whether it is a rehydrate, then this call's jobs
    /// that fit, its top levels and refused jobs among them; the rest
    /// wait. A job asked for an address replaces one waiting there.
    pub(super) fn split(
        &mut self,
        frame: u64,
        (jobs, rehydrate): (Vec<Job>, bool),
        caps: Caps,
    ) -> (Vec<(Job, bool)>, Vec<Job>) {
        self.given.roll(frame);
        self.waiting.retain(|(waiting, _)| {
            !jobs
                .iter()
                .any(|job| job.destination == waiting.destination)
        });
        let mut earlier = Vec::new();
        while let Some((job, _)) = self.waiting.front() {
            if !self.given.admit(job, caps) {
                break;
            }
            earlier.extend(self.waiting.pop_front());
        }
        let mut now = Vec::with_capacity(jobs.len());
        for job in jobs {
            if !held(&job) || (self.waiting.is_empty() && self.given.admit(&job, caps)) {
                now.push(job);
            } else {
                self.held += 1;
                self.waiting.push_back((job, rehydrate));
            }
        }
        (earlier, now)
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
/// this frame, as [`Queue::split`] tells; every job where the switch asks
/// for all.
pub(super) fn split(jobs: Vec<Job>, rehydrate: bool) -> (Vec<(Job, bool)>, Vec<Job>) {
    let Some(caps) = caps() else {
        return (Vec::new(), jobs);
    };
    QUEUE.lock().unwrap_or_else(PoisonError::into_inner).split(
        crate::frames_begun(),
        (jobs, rehydrate),
        caps,
    )
}

/// Takes out the build waiting at `destination`, to be given at once.
pub(super) fn take(destination: u64) -> Option<(Job, bool)> {
    QUEUE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take(destination)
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
    use super::{Caps, Queue, input_bytes};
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

    /// A top level at `destination`.
    fn top(destination: u64) -> Job {
        Job {
            inputs: Ok(Inputs::Top(Instances::default())),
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
    };

    /// A bottom level's bytes are its indices' and its positions'.
    #[test]
    fn a_build_reads_its_indices_and_positions() {
        assert_eq!(input_bytes(&bottom(0, 6, false)), 6 * 2 + 12 * 16);
        assert_eq!(input_bytes(&top(0)), 0);
    }

    /// A frame gives its builds and updates up to the caps and holds the
    /// rest in order; top levels and refused jobs are never held; the next
    /// frame gives the oldest first, a call's own after them.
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
            top(0x40),
            bottom(0x50, 3, true),
            refused,
        ];
        let (earlier, now) = queue.split(1, (jobs, true), CAPS);
        assert_eq!(earlier.len(), 0);
        assert_eq!(at(&now), [0x10, 0x20, 0x40, 0x60]);
        assert_eq!(queue.figures(), (2, 2));
        let (earlier, now) = queue.split(1, (vec![bottom(0x70, 3, false)], false), CAPS);
        assert!(earlier.is_empty() && now.is_empty());
        let (earlier, now) = queue.split(2, (vec![bottom(0x80, 3, false)], false), CAPS);
        let earlier: Vec<(u64, bool)> = earlier
            .into_iter()
            .map(|(job, rehydrate)| (job.destination, rehydrate))
            .collect();
        assert_eq!(earlier, [(0x30, true), (0x50, true), (0x70, false)]);
        assert_eq!(now.len(), 0);
        assert_eq!(queue.figures(), (1, 4));
    }

    /// A frame's first build is given whatever its bytes, so none waits for
    /// ever; past it the bytes cap holds.
    #[test]
    fn the_first_build_of_a_frame_always_goes() {
        let mut queue = Queue::new();
        let caps = Caps { bytes: 64, ..CAPS };
        let (_, now) = queue.split(
            5,
            (
                vec![bottom(0x10, 300, false), bottom(0x20, 3, false)],
                false,
            ),
            caps,
        );
        assert_eq!(at(&now), [0x10]);
    }

    /// A build asked again for an address replaces the one waiting there;
    /// a copy takes out the one it copies; memory given back takes those
    /// in it.
    #[test]
    fn waiting_builds_are_replaced_taken_and_forgotten() {
        let mut queue = Queue::new();
        let jobs = (1..=6).map(|at| bottom(at * 0x10, 3, false)).collect();
        let (_, now) = queue.split(1, (jobs, false), CAPS);
        assert_eq!(at(&now), [0x10, 0x20]);
        assert_eq!(queue.figures().0, 4);
        let (_, now) = queue.split(1, (vec![bottom(0x30, 6, false)], false), CAPS);
        assert_eq!(now.len(), 0);
        assert_eq!(queue.figures().0, 4);
        assert_eq!(queue.take(0x40).map(|(job, _)| job.destination), Some(0x40));
        assert_eq!(queue.take(0x40), None);
        assert_eq!(queue.forget(0x50, 0x60), 1);
        assert_eq!(queue.figures().0, 2);
    }
}
