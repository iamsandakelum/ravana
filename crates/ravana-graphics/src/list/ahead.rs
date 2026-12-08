//! The write log's questions asked ahead of a submission's preparation,
//! `RAVANA_ASK_AHEAD` on unless 0 (`ravana_watch::ask::ahead`). The game's
//! submit takes a stamp of the log's counter, kept by every list of the
//! submission; once every list has given its side, with none cut at a
//! wait, what the lists refresh, with what their ended heap buffer pass
//! jobs found, is asked on the thread asking ahead. A wait leaving the line
//! takes a stamp for its queue, and a submission the line takes out, or
//! takes along, lifts its lists' stamps to its queue's. As it is prepared,
//! the submission's question is answered from the answers begun after
//! those stamps, the rest asked there and then, in place of the question
//! begun as its preparation starts.

use std::sync::{Mutex, PoisonError};

use ravana_core::switches::{Flag, Rule};
use ravana_watch::ask::Wanted;

use super::handoff::{Run, Side};
use super::host::HostList;
use super::wait::ValueWait;

/// Whether questions are asked ahead: `RAVANA_ASK_AHEAD`, on unless 0.
#[cfg_attr(
    test,
    expect(dead_code, reason = "tests ask ahead only as each test says")
)]
static ASK_AHEAD: Flag = Flag::new("RAVANA_ASK_AHEAD", Rule::OnUnlessZero);

#[cfg(test)]
thread_local! {
    /// What the tests take [`on`] to say on their thread.
    pub(crate) static TESTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Per queue, by address, the write log's stamp of the last of its waits
/// that left the line.
static WENT: Mutex<Vec<(usize, u64)>> = Mutex::new(Vec::new());

/// Whether questions are asked ahead, `RAVANA_ASK_AHEAD` on unless 0; in
/// tests only as the test on the thread says.
pub fn on() -> bool {
    #[cfg(test)]
    {
        TESTED.get()
    }
    #[cfg(not(test))]
    {
        ASK_AHEAD.on()
    }
}

/// A stamp of the write log's counter for the game's submit of a
/// submission, when questions are asked ahead; 0 otherwise.
pub fn submitted() -> u64 {
    if on() { ravana_watch::ask::stamp() } else { 0 }
}

/// Asks ahead, for the submission whose submit took `stamp`, what `lists`
/// refresh and what their ended heap buffer pass jobs found; nothing for
/// stamp 0.
pub fn ask(stamp: u64, lists: &[&HostList]) {
    if stamp == 0 {
        return;
    }
    ravana_watch::ask::ahead(stamp, super::pending::asked_ahead(lists));
}

/// Notes `stamp`, the game's submit's, on every list of a submission put
/// whole as `run` and `parts`, and asks ahead what `run` refreshes when no
/// part stands behind a wait; nothing for stamp 0.
pub fn given(stamp: u64, run: &mut Run, parts: &mut [(Vec<ValueWait>, Run)]) {
    if stamp == 0 {
        return;
    }
    let sides = run
        .sides
        .iter_mut()
        .chain(parts.iter_mut().flat_map(|(_, part)| part.sides.iter_mut()));
    for side in sides {
        side.host.given_at(stamp);
    }
    if parts.is_empty() && !run.is_empty() {
        let lists: Vec<&HostList> = run.sides.iter().map(|side| &side.host).collect();
        ask(stamp, &lists);
    }
}

/// A wait of the queue at `queue` leaves the line: noted under a new stamp
/// when questions are asked ahead.
pub fn wait_went(queue: usize) {
    if !on() {
        return;
    }
    let stamp = ravana_watch::ask::stamp();
    let mut went = WENT.lock().unwrap_or_else(PoisonError::into_inner);
    match went.iter_mut().find(|(owner, _)| *owner == queue) {
        Some((_, last)) => *last = stamp,
        None => went.push((queue, stamp)),
    }
}

/// The stamp of the last wait of the queue at `queue` that left the line;
/// 0 for none.
pub fn went(queue: usize) -> u64 {
    WENT.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .find(|&&(owner, _)| owner == queue)
        .map_or(0, |&(_, stamp)| stamp)
}

/// The question to the write log of a preparation of `sides`, whose lists
/// in their order are `lists`, answered from the questions asked ahead as
/// far as they go, the rest asked here (`ravana_watch::ask::cover`).
pub fn cover(sides: &[Side], lists: &[&HostList]) {
    let wanted: Vec<Wanted> = sides
        .iter()
        .map(|side| {
            let (put, after) = side.host.ask_stamps();
            Wanted {
                put,
                after,
                ranges: super::pending::asked_quietly(&[&side.host]),
            }
        })
        .collect();
    ravana_watch::ask::cover(&wanted, &super::pending::asked(lists));
}
