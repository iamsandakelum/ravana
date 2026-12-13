//! The bottom levels the title asks for, as its calls ask them: the job of
//! the last build, rehydrate or copy asked at each title address, kept
//! until the title gives that memory back or releases the streamed memory
//! it lies in, the oldest forgotten past [`KEPT`]. An update in place
//! leaves the job its structure was built from. A copy takes, at its
//! call, the job asked at its source before it, and where, as its list
//! records it, no structure the list may read stands at the source and no
//! build waits there, it builds the source first on its own list from that
//! job, unless `RAVANA_RT_COPY_SOURCES_ASKED=0`. Ravana's list threads
//! apply the title's calls after it makes them, several lists at once,
//! and what a list builds is seen by the others once it is sent (`book`),
//! so a copy recorded while the list building its source was not applied
//! or not sent yet found no source, as did one recorded after the build
//! that waited for a later frame went as the title gave its memory back,
//! the copy's call made before the give-back.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use ravana_core::switches::{Flag, Rule};

use super::{Inputs, Job, Rebuild, UPDATE, retargeted};

/// Whether a copy finding no source builds it from the job the title asked
/// there before the copy: `RAVANA_RT_COPY_SOURCES_ASKED`, on unless 0.
static SOURCES_ASKED: Flag = Flag::new("RAVANA_RT_COPY_SOURCES_ASKED", Rule::OnUnlessZero);

#[cfg(test)]
thread_local! {
    /// Whether a test on this thread keeps no job asked, as
    /// `RAVANA_RT_COPY_SOURCES_ASKED=0` has it; off for every other test.
    pub(super) static UNASKED_TESTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The jobs kept at most; past it the oldest are forgotten.
const KEPT: usize = 1 << 16;

/// The jobs asked, each the last at its title address.
struct Asked {
    /// Each job by title address, with the turn it was asked at.
    by_address: BTreeMap<u64, (Arc<Rebuild>, u64)>,
    /// The addresses by the turn each job was asked at.
    by_turn: BTreeMap<u64, u64>,
    /// The last turn given.
    turn: u64,
}

impl Asked {
    /// Keeps `job` as the last asked at `at`, the oldest forgotten past
    /// [`KEPT`].
    fn put(&mut self, at: u64, job: Arc<Rebuild>) {
        self.turn += 1;
        if let Some((_, turn)) = self.by_address.insert(at, (job, self.turn)) {
            self.by_turn.remove(&turn);
        }
        self.by_turn.insert(self.turn, at);
        while self.by_address.len() > KEPT {
            let Some((_, oldest)) = self.by_turn.pop_first() else {
                break;
            };
            self.by_address.remove(&oldest);
        }
    }

    /// Forgets the jobs asked from `start` up to `end`.
    fn forget(&mut self, start: u64, end: u64) {
        let gone: Vec<(u64, u64)> = self
            .by_address
            .range(start..end)
            .map(|(&at, (_, turn))| (at, *turn))
            .collect();
        for (at, turn) in gone {
            self.by_address.remove(&at);
            self.by_turn.remove(&turn);
        }
    }
}

/// The run's jobs asked.
static ASKED: Mutex<Asked> = Mutex::new(Asked {
    by_address: BTreeMap::new(),
    by_turn: BTreeMap::new(),
    turn: 0,
});

/// The jobs asked, locked.
fn locked() -> MutexGuard<'static, Asked> {
    ASKED.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether jobs asked are kept for copies: the switch, and in a test
/// unless its thread turned it off.
pub(super) fn on() -> bool {
    #[cfg(test)]
    if UNASKED_TESTED.get() {
        return false;
    }
    SOURCES_ASKED.on()
}

/// Whether `job` is kept as asked at its address: a bottom level the card
/// would build, other than an update in place.
fn kept(job: &Job) -> bool {
    matches!(job.inputs, Ok(Inputs::Bottom(_)))
        && !(job.flags & UPDATE != 0 && job.source == job.destination)
}

/// Keeps the bottom levels among `jobs` the title asks now, rehydrates
/// when `rehydrate`, each as the last asked at its address.
pub(super) fn asked(jobs: &[Job], rehydrate: bool) {
    if !on() {
        return;
    }
    let noted: Vec<(u64, Arc<Rebuild>)> = jobs
        .iter()
        .filter(|job| kept(job))
        .map(|job| (job.destination, Arc::new((job.clone(), rehydrate))))
        .collect();
    if noted.is_empty() {
        return;
    }
    let mut asked = locked();
    for (at, job) in noted {
        asked.put(at, job);
    }
}

/// The job asked at `from` before a copy of it to `to` the title asks now,
/// the copy kept as asked at `to`, spanning `span` there where the arena
/// told it, else its source's span; none, and nothing kept at `to`, where
/// none was asked at `from`, or with the switch at 0.
pub(super) fn copied((to, from): (u64, u64), span: Option<u64>) -> Option<Arc<Rebuild>> {
    if !on() {
        return None;
    }
    let mut asked = locked();
    let source = asked.by_address.get(&from).map(|(job, _)| Arc::clone(job));
    match source
        .as_deref()
        .and_then(|job| retargeted(Some(job), (to, span.unwrap_or(job.0.span))))
    {
        Some(copy) => asked.put(to, copy),
        None => asked.forget(to, to.saturating_add(1)),
    }
    source
}

/// Forgets the jobs asked from `start` up to `end`, memory the title gave
/// back or released.
pub(super) fn forget(start: u64, end: u64) {
    locked().forget(start, end);
}

/// The job asked last at `at`, for a test.
#[cfg(test)]
pub(super) fn at(at: u64) -> Option<Arc<Rebuild>> {
    locked().by_address.get(&at).map(|(job, _)| Arc::clone(job))
}

#[cfg(test)]
mod tests;
