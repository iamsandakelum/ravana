//! Handing title lists to a queue: each list's PC side is taken out and a
//! fresh one, left open for the title's next reset, put in its place. A
//! list cut at its waits gives its parts in order, the waits before each;
//! submitted lists become runs of PC lists done in order, each part
//! behind the waits gathered before it. A run done gives its lists' writes
//! when they have run, its upload memory back, and its PC lists to the
//! pool.

use std::sync::atomic::{AtomicBool, Ordering};

use super::host::{HostList, Noted};
use super::object::List;
use super::upload::{self, Blocks};
use super::wait::ValueWait;
use crate::host::Host;
use crate::resource::copies::transition;

/// Whether a list named twice whose second naming was dropped was said.
static DROPPED_SAID: AtomicBool = AtomicBool::new(false);

/// Whether a lead-in list that could not be made was said.
static LEAD_REFUSED_SAID: AtomicBool = AtomicBool::new(false);

/// A list's PC side taken out for a submission: the PC list and the
/// upload memory its commands read.
#[derive(Debug)]
pub struct Side {
    /// The PC list, closed.
    pub host: HostList,
    /// The upload memory it reads, given back once it has run.
    pub uploads: Vec<Blocks>,
}

/// PC lists to run in an order, a list named twice running twice.
#[derive(Debug, Default)]
pub struct Run {
    /// The sides.
    pub sides: Vec<Side>,
    /// The order they run in, by index.
    pub order: Vec<usize>,
}

impl Run {
    /// Whether nothing is to run.
    pub fn is_empty(&self) -> bool {
        self.order.is_empty()
    }

    /// Runs the lists in order on `host`'s queue and waits for them, the
    /// title's own writes into its placed descriptor heaps followed and
    /// the copies' changes sent before them and what shaders wrote brought
    /// back after them; then each does the writes it deferred, gives its
    /// upload memory back and goes to the pool. A signal or event the card
    /// refuses is logged and the submission goes on, as nothing waits for
    /// it then.
    pub fn run(self, host: &Host) {
        crate::descriptor::round::round(host);
        let plan = crate::memory::back::before(host);
        for side in &self.sides {
            side.host.submitting();
        }
        let mut leads = Vec::new();
        let mut lists = Vec::new();
        for side in self.order.iter().filter_map(|&index| self.sides.get(index)) {
            if let Some(lead) = lead_in(host, side.host.noted()) {
                lists.push(lead.command_list());
                leads.push(lead);
            }
            lists.push(side.host.command_list());
        }
        if let Err(error) = host.run_now(&lists) {
            tracing::warn!(target: "d3d12", %error, lists = lists.len(), "a submission was not waited for");
        }
        for lead in leads {
            lead.recycle();
        }
        crate::memory::back::after(host, &plan);
        for &index in &self.order {
            if let Some(side) = self.sides.get(index) {
                side.host.finish();
            }
        }
        for side in self.sides {
            for blocks in side.uploads {
                upload::give_back(blocks);
            }
            side.host.recycle();
        }
    }
}

/// The lead-in list of a PC list that moves the `noted` copies, spec 03:
/// a fresh PC list, closed, moving each copy from the state the lists
/// submitted before it leave it in to the state this list takes it in;
/// none when no copy moves, or, said once, when no list could be made.
/// Each copy's tracked state is then the state this list leaves it in.
fn lead_in(host: &Host, noted: &[Noted]) -> Option<HostList> {
    let moves: Vec<_> = noted
        .iter()
        .map(|noted| (noted, noted.copy.state()))
        .filter(|&(noted, real)| real != noted.start)
        .collect();
    let lead = if moves.is_empty() {
        None
    } else {
        let made = HostList::fresh(host).ok().and_then(|mut lead| {
            for &(noted, real) in &moves {
                transition(lead.list(), noted.copy.texture(), real, noted.start);
            }
            lead.close().ok().map(|()| lead)
        });
        if made.is_none() && !LEAD_REFUSED_SAID.swap(true, Ordering::Relaxed) {
            tracing::warn!(target: "d3d12", "a lead-in list could not be made: copies are left where the lists before left them");
        }
        made
    };
    for noted in noted {
        noted.copy.swap_state(noted.end);
    }
    lead
}

/// Swaps a fresh PC list, left open, for the list's current one, closing
/// the current one when it was left open itself (a list submitted again
/// without a reset): the current one, or `None` without a PC list or a
/// fresh one.
fn swap_out(current: &mut Option<HostList>, host: &Host) -> Option<HostList> {
    let held = current.as_mut()?;
    let mut fresh = HostList::fresh(host).ok()?;
    fresh.leave_open().ok()?;
    let mut taken = std::mem::replace(held, fresh);
    if taken.is_left_open() && taken.close().is_err() {
        return None;
    }
    Some(taken)
}

/// Whether the list at `list` was cut at a wait: it has parts before its
/// current one, or waits before the current one's work.
pub fn is_cut(list: &List) -> bool {
    let state = list.lock();
    !state.earlier.is_empty() || !state.gate.is_empty()
}

/// The PC side of `list` taken out for a submission of it whole, a fresh
/// one put in its place; `None` when it has no PC list or none is fresh.
pub fn detach(list: &List, host: &Host) -> Option<Side> {
    let mut state = list.lock();
    let taken = swap_out(&mut state.host, host)?;
    let uploads = std::mem::take(&mut state.uploads);
    Some(Side {
        host: taken,
        uploads,
    })
}

/// The parts of `list` in order, each with the waits before it: its
/// earlier parts, then its current PC list with the waits gathered before
/// its work and the upload memory, a fresh one put in its place.
pub fn detach_parts(list: &List, host: &Host) -> Vec<(Vec<ValueWait>, Side)> {
    let mut state = list.lock();
    let mut parts: Vec<(Vec<ValueWait>, Side)> = state
        .earlier
        .drain(..)
        .map(|part| {
            let side = Side {
                host: part.host,
                uploads: Vec::new(),
            };
            (part.waits, side)
        })
        .collect();
    let gate = std::mem::take(&mut state.gate);
    let uploads = std::mem::take(&mut state.uploads);
    if let Some(taken) = swap_out(&mut state.host, host) {
        parts.push((
            gate,
            Side {
                host: taken,
                uploads,
            },
        ));
    } else {
        drop(state);
        for blocks in uploads {
            upload::give_back(blocks);
        }
    }
    parts
}

/// A run of `lists` whole, in order, a list named again running again:
/// what the queue runs at once.
pub fn whole(lists: &[&List], host: &Host) -> Run {
    let mut run = Run::default();
    let mut named: Vec<(usize, usize)> = Vec::new();
    for list in lists {
        let address = std::ptr::from_ref(*list).addr();
        if let Some(&(_, index)) = named.iter().find(|&&(seen, _)| seen == address) {
            run.order.push(index);
            continue;
        }
        if let Some(side) = detach(list, host) {
            named.push((address, run.sides.len()));
            run.order.push(run.sides.len());
            run.sides.push(side);
        }
    }
    run
}

/// A list named in a submission: where its last part went and how many
/// parts it gave.
#[derive(Debug, Clone, Copy)]
struct Named {
    /// The list's address.
    address: usize,
    /// The entry its last part went to.
    entry: usize,
    /// Its last part's side in that entry's run.
    side: usize,
    /// How many parts it gave.
    parts: usize,
}

/// The entries of `lists` cut at their waits: each the waits before it
/// and a run; a new entry starts at every part with waits, parts without
/// join the entry before them. A list named again runs again only when it
/// had one part, in the entry being filled; else the second naming is
/// dropped, said once. Empty entries are left out.
pub fn in_parts(lists: &[&List], host: &Host) -> Vec<(Vec<ValueWait>, Run)> {
    let mut entries: Vec<(Vec<ValueWait>, Run)> = Vec::new();
    let mut named: Vec<Named> = Vec::new();
    for list in lists {
        let address = std::ptr::from_ref(*list).addr();
        if let Some(seen) = named.iter().find(|seen| seen.address == address) {
            if seen.parts == 1 && seen.entry + 1 == entries.len() {
                if let Some((_, run)) = entries.last_mut() {
                    run.order.push(seen.side);
                }
            } else if !DROPPED_SAID.swap(true, Ordering::Relaxed) {
                tracing::warn!(target: "d3d12", "a list named twice in one submission across its waits runs once");
            }
            continue;
        }
        let parts = detach_parts(list, host);
        let count = parts.len();
        let mut last = None;
        for (waits, side) in parts {
            if !waits.is_empty() || entries.is_empty() {
                entries.push((waits, Run::default()));
            }
            if let Some((_, run)) = entries.last_mut() {
                last = Some(run.sides.len());
                run.order.push(run.sides.len());
                run.sides.push(side);
            }
        }
        if let Some(side) = last {
            named.push(Named {
                address,
                entry: entries.len() - 1,
                side,
                parts: count,
            });
        }
    }
    entries.retain(|(waits, run)| !waits.is_empty() || !run.is_empty());
    entries
}
