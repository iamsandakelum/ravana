//! The host's second queue beside the main one, `RAVANA_ASYNC_COMPUTE`: the
//! game's compute queues' runs go there, beside its graphics queue's on the
//! main queue, as they run on the console. A run to the second queue goes
//! behind every submission to the main queue numbered before it; a run to
//! the main queue goes behind a second-queue submission the card may still
//! run where the two meet: a texture both name, title memory both reach,
//! or a memory wait of the game's passed because that submission writes
//! the value. A game queue's runs that went to different queues keep their
//! order, and Ravana's own work on the main queue goes behind every
//! second-queue submission. Ravana's own sends ahead of a compute queue's
//! run, the registry's, the streamed levels' and taken buffers' copies,
//! go on the main queue, and the run behind them. A run holding
//! ray-tracing structure work, builds, updates, copies and the snapshots
//! of held builds' inputs, goes to the main queue whatever its game queue,
//! as a structure is read by later work in the one queue's order, and two
//! runs holding structure work meet, so one goes behind the other where
//! they lie on different queues. A line a second tells the runs on each
//! queue, those kept on the main queue for their structure work, and the
//! waits put, by reason.

use std::cell::Cell;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use ravana_core::switches::{Flag, Rule};

use super::host::{HostList, Step};
use crate::host::{Host, HostQueue};

/// Whether the game's compute queues' runs go to the host's second queue:
/// `RAVANA_ASYNC_COMPUTE`, on unless 0.
static ASYNC_COMPUTE: Flag = Flag::new("RAVANA_ASYNC_COMPUTE", Rule::OnUnlessZero);

/// The list type of the game's compute queues.
const COMPUTE: u32 = 2;

/// Whether the host is made with a second queue: `RAVANA_ASYNC_COMPUTE`.
pub fn wanted() -> bool {
    ASYNC_COMPUTE.on()
}

thread_local! {
    /// The game's queue whose run this thread prepares, by its address, and
    /// the host queue the line chose for it.
    static ROUTED: Cell<(usize, HostQueue)> = const { Cell::new((0, HostQueue::Main)) };
}

/// Runs `run`, which prepares and sends a run of the game's queue at
/// `title` on the host queue `which`, with them noted for the handoff.
pub fn routed<R>(title: usize, which: HostQueue, run: impl FnOnce() -> R) -> R {
    let was = ROUTED.replace((title, which));
    let ran = run();
    ROUTED.set(was);
    ran
}

/// The game's queue whose run this thread prepares, 0 for none, and the
/// host queue chosen for it.
pub fn routing() -> (usize, HostQueue) {
    ROUTED.get()
}

/// The host queue the runs of the game's queue at `title` go to on `host`:
/// the second for a compute queue's where the host has one, else the main.
pub fn queue_for(host: &Host, title: usize) -> HostQueue {
    let compute = crate::queue::registry::kind(title) == Some(COMPUTE);
    if compute && host.has_second() {
        HostQueue::Second
    } else {
        HostQueue::Main
    }
}

/// What a submission reaches: the textures its lists name, by the address
/// of their copy, the title memory its lists, steps and shaders reach,
/// sorted and joined, and whether its lists hold ray-tracing structure
/// work.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reach {
    /// The textures, sorted, each once.
    textures: Vec<usize>,
    /// The title memory, sorted and joined.
    memory: Vec<(u64, u64)>,
    /// Whether its lists hold ray-tracing structure work.
    structures: bool,
}

impl Reach {
    /// What `lists` reach, beside `written`, the title memory their
    /// submission's shaders may write: the textures they name, the title
    /// memory their refreshes, copies, fills and title copies on the card
    /// reach, their declared writes and the buffer objects they use, and
    /// whether any holds ray-tracing structure work.
    pub fn of<'a>(lists: impl Iterator<Item = &'a HostList>, written: &[(u64, u64)]) -> Self {
        let mut textures = Vec::new();
        let mut memory = written.to_vec();
        let mut structures = false;
        for list in lists {
            structures |= list.structure_work().0 > 0;
            textures.extend(
                list.noted()
                    .iter()
                    .map(|noted| Arc::as_ptr(&noted.copy).addr()),
            );
            for step in list.steps() {
                match step {
                    Step::Refresh { from, to, .. } => memory.push((*from, *to)),
                    Step::Copy { to, from, length } => {
                        memory.push((*from, from.saturating_add(*length)));
                        memory.push((*to, to.saturating_add(*length)));
                    }
                    Step::Fill { from, length, .. } => {
                        memory.push((*from, from.saturating_add(*length)));
                    }
                    Step::Placed(placed) => {
                        memory.push((placed.from, placed.from.saturating_add(placed.length)));
                        memory.push((placed.to, placed.to.saturating_add(placed.length)));
                    }
                    Step::Expand(_) => {}
                }
            }
            for (copy, from, to) in list.declared() {
                let start = copy.range().0;
                memory.push((start.saturating_add(*from), start.saturating_add(*to)));
            }
            for object in list.open_uses() {
                let (start, length) = object.range();
                let start = u64::try_from(start).unwrap_or(u64::MAX);
                let length = u64::try_from(length).unwrap_or(0);
                memory.push((start, start.saturating_add(length)));
            }
        }
        let mut reach = Self::new(textures, memory);
        reach.structures = structures;
        reach
    }

    /// It holding ray-tracing structure work too.
    #[must_use]
    pub fn with_structures(mut self) -> Self {
        self.structures = true;
        self
    }

    /// Whether its lists hold ray-tracing structure work.
    pub const fn holds_structures(&self) -> bool {
        self.structures
    }

    /// A reach of `textures` and `memory`, sorted, the memory joined.
    pub fn new(mut textures: Vec<usize>, mut memory: Vec<(u64, u64)>) -> Self {
        textures.sort_unstable();
        textures.dedup();
        memory.retain(|&(from, to)| from < to);
        memory.sort_unstable();
        let mut joined: Vec<(u64, u64)> = Vec::with_capacity(memory.len());
        for (from, to) in memory {
            match joined.last_mut() {
                Some(last) if from <= last.1 => last.1 = last.1.max(to),
                _ => joined.push((from, to)),
            }
        }
        Self {
            textures,
            memory: joined,
            structures: false,
        }
    }

    /// Whether it meets `other`: both holding ray-tracing structure work, a
    /// texture both name, or title memory both reach.
    pub fn meets(&self, other: &Self) -> bool {
        if self.structures && other.structures {
            return true;
        }
        let textures = self
            .textures
            .iter()
            .any(|texture| other.textures.binary_search(texture).is_ok());
        textures
            || self.memory.iter().any(|&(from, to)| {
                let at = other.memory.partition_point(|&(_, end)| end <= from);
                other.memory.get(at).is_some_and(|&(start, _)| start < to)
            })
    }
}

/// A second-queue submission the card may still run, as the order keeps
/// it.
#[derive(Debug)]
struct Flown {
    /// Its number.
    number: u64,
    /// What it reaches.
    reach: Reach,
}

/// What the order between the host's queues keeps.
#[derive(Debug, Default)]
struct Order {
    /// The second-queue submissions the card may still run, in order.
    second: VecDeque<Flown>,
    /// By game queue, the number of its last run and the host queue it went
    /// to.
    last: Vec<(usize, u64, HostQueue)>,
    /// By game queue, the number of the second-queue submission a memory
    /// wait it passed relies on.
    passed: Vec<(usize, u64)>,
}

/// The order between the host's queues.
static ORDER: Mutex<Order> = Mutex::new(Order {
    second: VecDeque::new(),
    last: Vec::new(),
    passed: Vec::new(),
});

/// Why a run waits for the other queue, the waits counted by it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// A second-queue run behind the main queue's submissions before it.
    Before = 0,
    /// A main run meeting a second-queue submission's texture or memory.
    Met = 1,
    /// A main run behind the second-queue submission a passed memory wait
    /// relies on.
    Passed = 2,
    /// A run behind its game queue's last run on the other queue.
    Queue = 3,
    /// Ravana's own work on the main queue.
    Own = 4,
}

/// The counts a second: runs to the main and the second queue, compute runs
/// whose own sends ahead went on the main queue, then waits by [`Why`], then
/// compute runs kept on the main queue for their structure work.
static COUNTS: [AtomicU64; 9] = [const { AtomicU64::new(0) }; 9];

/// Where [`COUNTS`] counts compute runs kept on the main queue for their
/// structure work.
const KEPT_FOR_STRUCTURES: usize = 8;

/// Whether the line was given to the meter.
static SPEAKING: AtomicBool = AtomicBool::new(false);

/// Counts one at `at` of [`COUNTS`].
fn count(at: usize) {
    if !SPEAKING.swap(true, Ordering::Relaxed) {
        crate::output::meter::add_speaker(speak);
    }
    COUNTS[at].fetch_add(1, Ordering::Relaxed);
}

/// Counts a compute queue's run whose own sends ahead of it went on the
/// main queue.
pub fn ahead_on_main() {
    count(2);
}

/// Counts a wait put for `why`.
pub fn waited(why: Why) {
    count(3 + why as usize);
}

/// The host queue a run the line `routed` to a host queue goes to, reaching
/// `reach`: the main queue for one holding ray-tracing structure work, as a
/// structure built, updated, copied or snapshotted there is read by later
/// work in the one queue's order, counted; else the queue routed.
pub fn placed(routed: HostQueue, reach: &Reach) -> HostQueue {
    if routed == HostQueue::Second && reach.holds_structures() {
        count(KEPT_FOR_STRUCTURES);
        return HostQueue::Main;
    }
    routed
}

/// Tells, a frame over the second's `frames`, the runs on each queue, the
/// compute runs whose own sends went on the main one, those kept on the
/// main queue for their structure work and the waits put by reason, when
/// there were any; all but those kept handed to Ravana's panels too while
/// one shows.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's counts are far below 2^52"
)]
fn speak(frames: u64, _long: bool) {
    let counts: [u64; 9] = std::array::from_fn(|at| COUNTS[at].swap(0, Ordering::Relaxed));
    let frames = frames.max(1) as f64;
    crate::output::overlay::queues_second(&std::array::from_fn(|at| counts[at] as f64 / frames));
    if counts.iter().all(|&amount| amount == 0) {
        return;
    }
    let per = |at: usize| format!("{:.1}", counts[at] as f64 / frames);
    tracing::info!(target: "host", main = per(0), second = per(1), sends_on_main = per(2), kept_for_structures = per(KEPT_FOR_STRUCTURES), behind_main = per(3), met = per(4), passed = per(5), game_queue = per(6), own = per(7), "the host's two queues a frame: runs on the main and the second queue, compute runs whose own sends went on the main one ahead of them, compute runs kept on the main queue for their ray-tracing structure work, and the waits put for the other queue by reason (RAVANA_ASYNC_COMPUTE)");
}

impl Order {
    /// Forgets the second-queue submissions numbered up to `finished`.
    fn forget_run(&mut self, finished: u64) {
        while self
            .second
            .front()
            .is_some_and(|flown| flown.number <= finished)
        {
            self.second.pop_front();
        }
    }

    /// As [`behind`], the host having finished every submission up to
    /// `finished` and given the main queue its last at `main`.
    fn behind(
        &mut self,
        (finished, main): (u64, u64),
        which: HostQueue,
        title: usize,
        reach: &Reach,
    ) -> (u64, Option<Why>) {
        self.forget_run(finished);
        let mut need: (u64, Option<Why>) = (0, None);
        let mut raise = |number: u64, why: Why| {
            if number > need.0 && number > finished {
                need = (number, Some(why));
            }
        };
        if let Some(&(_, number, went)) = self.last.iter().find(|&&(queue, _, _)| queue == title)
            && went != which
        {
            raise(number, Why::Queue);
        }
        match which {
            HostQueue::Second => raise(main, Why::Before),
            HostQueue::Main => {
                if let Some(place) = self.passed.iter().position(|&(queue, _)| queue == title) {
                    let (_, number) = self.passed.swap_remove(place);
                    raise(number, Why::Passed);
                }
                if let Some(flown) = self
                    .second
                    .iter()
                    .rev()
                    .find(|flown| flown.reach.meets(reach))
                {
                    raise(flown.number, Why::Met);
                }
            }
        }
        need
    }

    /// As [`sent`], uncounted.
    fn sent(&mut self, title: usize, number: u64, which: HostQueue, reach: Reach) {
        match self.last.iter_mut().find(|(queue, _, _)| *queue == title) {
            Some(last) => *last = (title, number, which),
            None => self.last.push((title, number, which)),
        }
        if which == HostQueue::Second {
            self.second.push_back(Flown { number, reach });
        }
    }

    /// As [`passed`].
    fn passed(&mut self, title: usize, number: u64) {
        if number == 0 || !self.second.iter().any(|flown| flown.number == number) {
            return;
        }
        match self.passed.iter_mut().find(|(queue, _)| *queue == title) {
            Some(passed) => passed.1 = passed.1.max(number),
            None => self.passed.push((title, number)),
        }
    }
}

/// The number of the other queue's submission a run of the game's queue at
/// `title` going to `which` on `host`, reaching `reach`, waits for, 0 for
/// none, with why: on the second queue, the main queue's last submission;
/// on the main queue, the newest second-queue submission the card may
/// still run that it meets, and the one a memory wait its game queue passed
/// relies on, taken; either way its game queue's last run where that went
/// to the other queue. Nothing where the host has no second queue.
pub fn behind(host: &Host, which: HostQueue, title: usize, reach: &Reach) -> (u64, Option<Why>) {
    if !host.has_second() {
        return (0, None);
    }
    let finished = host.finished();
    let main = host.last_on(HostQueue::Main);
    ORDER.lock().unwrap_or_else(PoisonError::into_inner).behind(
        (finished, main),
        which,
        title,
        reach,
    )
}

/// Notes the run of the game's queue at `title` numbered `number`, sent to
/// `which`, reaching `reach`, and counts it.
pub fn sent(title: usize, number: u64, which: HostQueue, reach: Reach) {
    count(which as usize);
    ORDER
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .sent(title, number, which, reach);
}

/// Notes that the game's queue at `title` passed a memory wait because the
/// submission numbered `number` writes the value: its next run on the main
/// queue goes behind it, where that one went to the second queue and the
/// card may still run it.
pub fn passed(title: usize, number: u64) {
    ORDER
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .passed(title, number);
}

/// Forgets the game's queue at `title`, let go.
pub fn forget(title: usize) {
    let mut order = ORDER.lock().unwrap_or_else(PoisonError::into_inner);
    order.last.retain(|&(queue, _, _)| queue != title);
    order.passed.retain(|&(queue, _)| queue != title);
}

#[cfg(test)]
mod tests;
