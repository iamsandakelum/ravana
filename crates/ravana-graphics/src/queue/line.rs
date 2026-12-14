//! The submission line: one line of work for every title queue, in the
//! order of the title's calls, served by one thread. Each queue's work
//! goes in its own order; across queues the oldest work that is free goes
//! first; a present goes only once everything before it, in every queue,
//! has gone; and when nothing is free while a present waits, the oldest
//! wait is passed by force, as the title would otherwise stand at its
//! present for ever: at once, or, on a patient line, never while a landing
//! still to come may meet it and only once it has stood for the line's
//! patience, from the first look that found it the oldest with nothing
//! else free and a present behind it, as the line may come to a wait
//! before the title's processor stores the value it asks for and the
//! console's queue waits for that store. A submission takes along what
//! follows it of its own queue, and, when the work says so, the first
//! entries of other queues that are free submissions given before the
//! first present in the line, each queue it took from counted as being
//! done until the group is, so that a signal or mapping put meanwhile goes
//! behind it. The rules live here, generic over the work, so that tests
//! can run them on a kind of work of their own.

use std::cell::Cell;
use std::collections::VecDeque;
use std::ops::{Deref, DerefMut};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError, TryLockError};
use std::time::{Duration, Instant};

/// How long the serving thread waits for work before it looks again
/// anyway: memory values the processor writes wake nobody.
const RELOOK: Duration = Duration::from_millis(1);

thread_local! {
    /// Whether this thread must never wait for the line: the line's own
    /// thread and the threads it waits for.
    static NEVER_DRAIN: Cell<bool> = const { Cell::new(false) };

    /// Whether this thread serves a line.
    static SERVING: Cell<bool> = const { Cell::new(false) };

    /// How many lines' locks this thread holds, counted in builds with
    /// debug assertions.
    static HOLDING: Cell<u32> = const { Cell::new(0) };
}

/// Whether the calling thread holds a line's lock, as builds with debug
/// assertions count it. Nothing done under that lock may wait for the
/// relay, the lander, a landing or a scratch take: the relay wakes the
/// line through it, and a wait there would stand the line still for the
/// landing besides.
pub fn holds_line() -> bool {
    HOLDING.get() > 0
}

/// The calling thread marked as holding a line's lock while this lives,
/// in builds with debug assertions.
#[derive(Debug)]
struct Holding;

impl Holding {
    /// The mark, counted on the calling thread.
    fn mark() -> Self {
        if cfg!(debug_assertions) {
            HOLDING.set(HOLDING.get().saturating_add(1));
        }
        Self
    }
}

impl Drop for Holding {
    /// The mark taken back.
    fn drop(&mut self) {
        if cfg!(debug_assertions) {
            HOLDING.set(HOLDING.get().saturating_sub(1));
        }
    }
}

/// Whether the calling thread serves a line, whose work it alone does.
pub fn serves_here() -> bool {
    SERVING.get()
}

/// Marks the calling thread as one that never waits for the line: a
/// drain asked on it returns at once.
pub fn never_drain_here() {
    NEVER_DRAIN.set(true);
}

/// Whether the calling thread may wait for the line: not the line's own
/// thread, nor one the line waits for.
pub fn drains_here() -> bool {
    !NEVER_DRAIN.get()
}

/// Why the serving thread waits, read from the first entries of its
/// queues once a look found nothing more to do, for the line's gaps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Park {
    /// Nothing in the line.
    Empty,
    /// A submission's lists still being gathered.
    Gathering,
    /// A memory wait only a landing can meet: flights in the air may write
    /// its place, or write it with a value not known before they land.
    Landing,
    /// A memory wait its writer, not sent yet, or the processor meets.
    Writer,
    /// A wait for a title fence.
    Fence,
    /// Presents alone, behind older work of other queues.
    Presents,
    /// Queues standing for different reasons.
    Mixed,
}

/// How many reasons the serving thread waits for.
pub const PARKS: usize = 7;

impl Park {
    /// Every reason, in the order the counts say them.
    pub const ALL: [Self; PARKS] = [
        Self::Empty,
        Self::Gathering,
        Self::Landing,
        Self::Writer,
        Self::Fence,
        Self::Presents,
        Self::Mixed,
    ];

    /// Its place among the counts.
    pub const fn slot(self) -> usize {
        match self {
            Self::Empty => 0,
            Self::Gathering => 1,
            Self::Landing => 2,
            Self::Writer => 3,
            Self::Fence => 4,
            Self::Presents => 5,
            Self::Mixed => 6,
        }
    }

    /// Its word in the counts' lines.
    pub const fn word(self) -> &'static str {
        match self {
            Self::Empty => "empty",
            Self::Gathering => "gathering",
            Self::Landing => "landing",
            Self::Writer => "writer",
            Self::Fence => "fence",
            Self::Presents => "presents",
            Self::Mixed => "mixed",
        }
    }
}

/// What a queue's first entry stood at as the serving thread parked, for
/// the split of its mixed parks and of what freed it: a memory wait its
/// writer meets is told by where that writer is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Standing {
    /// A submission's lists still being gathered.
    Gathering,
    /// A memory wait whose writer is a submission of another queue in the
    /// line, not sent yet.
    Unsent,
    /// A memory wait nothing in the line or in the air writes while a
    /// submission of another queue in the line is still being gathered,
    /// whose lists may.
    Ungathered,
    /// A memory wait only a landing can meet: flights in the air may write
    /// its place, or write it with a value not known before they land.
    Landing,
    /// A memory wait nothing in the line or in the air writes: the
    /// processor's store, or work the title has not given yet.
    Unseen,
    /// A wait for a title fence.
    Fence,
}

/// How many standings a queue's first entry is told by.
pub const STANDINGS: usize = 6;

/// How many bins what freed the line splits into: each standing, then new
/// work put.
pub const FREED: usize = STANDINGS + 1;

/// The bin of what freed the line for new work put.
pub const FREED_BY_PUT: usize = STANDINGS;

impl Standing {
    /// Every standing, in the order the counts say them.
    pub const ALL: [Self; STANDINGS] = [
        Self::Gathering,
        Self::Unsent,
        Self::Ungathered,
        Self::Landing,
        Self::Unseen,
        Self::Fence,
    ];

    /// Its place among the counts.
    pub const fn slot(self) -> usize {
        match self {
            Self::Gathering => 0,
            Self::Unsent => 1,
            Self::Ungathered => 2,
            Self::Landing => 3,
            Self::Unseen => 4,
            Self::Fence => 5,
        }
    }

    /// Its word in the counts' lines.
    pub const fn word(self) -> &'static str {
        match self {
            Self::Gathering => "gathering",
            Self::Unsent => "unsent",
            Self::Ungathered => "ungathered",
            Self::Landing => "landing",
            Self::Unseen => "unseen",
            Self::Fence => "fence",
        }
    }

    /// The word of what freed the line in the bin `slot`: a standing's,
    /// or `put` for new work.
    pub fn freed_word(slot: usize) -> &'static str {
        Self::ALL
            .get(slot)
            .map_or("put", |standing| standing.word())
    }

    /// What a first entry parking the line for `park` stands at:
    /// `brought` when a submission of another queue in the line writes
    /// what it waits for, `gathering` when another queue's submission in
    /// the line is still being gathered.
    pub const fn of(park: Park, (brought, gathering): (bool, bool)) -> Self {
        match park {
            Park::Gathering => Self::Gathering,
            Park::Landing => Self::Landing,
            Park::Fence => Self::Fence,
            Park::Writer | Park::Empty | Park::Presents | Park::Mixed => {
                if brought {
                    Self::Unsent
                } else if gathering {
                    Self::Ungathered
                } else {
                    Self::Unseen
                }
            }
        }
    }

    /// Its bit among the standings of a park.
    const fn bit(self) -> u8 {
        1 << self.slot()
    }
}

/// What the serving thread does, as the line's gaps split its time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Doing {
    /// Work it found free, from the first step that found some to the look
    /// that found nothing more.
    Working,
    /// Looking for work, or about to park.
    Looking,
    /// Parked and asked to look, not looking yet.
    Woken,
    /// Parked, for the reason given.
    Parked(Park),
}

/// How many bins the line's gaps split time into: working, looking, woken,
/// then parked for each reason.
pub const DOINGS: usize = 3 + PARKS;

impl Doing {
    /// Its bin.
    pub const fn slot(self) -> usize {
        match self {
            Self::Working => 0,
            Self::Looking => 1,
            Self::Woken => 2,
            Self::Parked(park) => 3 + park.slot(),
        }
    }

    /// What holding a frame its time counts as: nothing in the line,
    /// lists still gathering, working, or waits of any other kind.
    pub const fn held(self) -> ravana_core::held::Held {
        use ravana_core::held::Held;
        match self {
            Self::Working | Self::Looking | Self::Woken => Held::LineWorking,
            Self::Parked(Park::Empty) => Held::LineEmpty,
            Self::Parked(Park::Gathering) => Held::LineGathering,
            Self::Parked(_) => Held::LineWaiting,
        }
    }

    /// The word of the bin `slot`, a park's by its reason.
    pub fn word(slot: usize) -> &'static str {
        match slot {
            0 => "working",
            1 => "looking",
            2 => "woken",
            _ => Park::ALL.get(slot - 3).map_or("parked", |park| park.word()),
        }
    }
}

/// The line standing with nothing it can do, from the first park after
/// work to the step that next finds some.
#[derive(Debug)]
struct Stood {
    /// When it began.
    since: Instant,
    /// Its microseconds within the card's gaps.
    card: u64,
    /// What each queue's first entry stood at, by number, at its last
    /// park.
    heads: Vec<(u64, Standing)>,
}

/// The serving thread's time split by what it does, and the card's gap
/// open now, its time split the same way.
#[derive(Debug)]
struct Clock {
    /// What the thread does now.
    doing: Doing,
    /// When the split was last brought up to date; none before the first
    /// time.
    last: Option<Instant>,
    /// When the card's gap open now began; none while none is.
    opened: Option<Instant>,
    /// Since the last take, the thread's microseconds by what it did.
    line: [u64; DOINGS],
    /// Since the last take, the card's gaps' microseconds by what the
    /// thread did in them.
    card: [u64; DOINGS],
    /// Since the last take, the card's gaps that ended, and the longest of
    /// them in microseconds.
    gaps: [u64; 2],
    /// The standings among the first entries of the mixed park now, a bit
    /// each; none while the thread is not parked for a mix.
    mixed_now: u8,
    /// Since the last take, the mixed parks' microseconds under each
    /// standing among their first entries.
    mixed: [u64; STANDINGS],
    /// The same within the card's gaps.
    mixed_card: [u64; STANDINGS],
    /// Since the last take, the first entries of mixed parks by standing.
    mixed_heads: [u64; STANDINGS],
    /// The stand open now, if any.
    stood: Option<Stood>,
    /// Since the last take, the stands' microseconds by what freed them,
    /// by [`Standing::slot`] and then [`FREED_BY_PUT`].
    freed: [u64; FREED],
    /// The same within the card's gaps.
    freed_card: [u64; FREED],
    /// Since the last take, the stands by what freed them.
    freed_count: [u64; FREED],
}

impl Clock {
    /// Nothing counted, the thread looking.
    const fn new() -> Self {
        Self {
            doing: Doing::Looking,
            last: None,
            opened: None,
            line: [0; DOINGS],
            card: [0; DOINGS],
            gaps: [0; 2],
            mixed_now: 0,
            mixed: [0; STANDINGS],
            mixed_card: [0; STANDINGS],
            mixed_heads: [0; STANDINGS],
            stood: None,
            freed: [0; FREED],
            freed_card: [0; FREED],
            freed_count: [0; FREED],
        }
    }

    /// Brings the split up to `now`: the time since it was last brought up
    /// to date goes to what the thread does, to each standing of a mixed
    /// park, and to the card's gap and the stand open too while they are.
    fn advance(&mut self, now: Instant) {
        if let Some(last) = self.last {
            let spent = micros(now.saturating_duration_since(last));
            let slot = self.doing.slot();
            self.line[slot] = self.line[slot].saturating_add(spent);
            ravana_core::held::add(self.doing.held(), spent);
            let open = self.opened.is_some();
            for standing in Standing::ALL {
                if self.mixed_now & standing.bit() != 0 {
                    let at = standing.slot();
                    self.mixed[at] = self.mixed[at].saturating_add(spent);
                    if open {
                        self.mixed_card[at] = self.mixed_card[at].saturating_add(spent);
                    }
                }
            }
            if open {
                self.card[slot] = self.card[slot].saturating_add(spent);
                ravana_core::held::add(ravana_core::held::Held::CardIdle, spent);
                if let Some(stood) = self.stood.as_mut() {
                    stood.card = stood.card.saturating_add(spent);
                }
            }
        }
        self.last = Some(now);
    }

    /// Notes at `now` that the thread parks for `park`, its queues' first
    /// entries standing at `heads`: a mixed park's standings are counted,
    /// and a stand begins unless one is open, which takes the heads; one
    /// that stood with no such entries ends, freed by new work put, as
    /// such entries are there now.
    fn park(&mut self, park: Park, heads: Vec<(u64, Standing)>, now: Instant) {
        self.advance(now);
        self.doing = Doing::Parked(park);
        self.mixed_now = 0;
        if park == Park::Mixed {
            for &(_, standing) in &heads {
                self.mixed_now |= standing.bit();
                let at = standing.slot();
                self.mixed_heads[at] = self.mixed_heads[at].saturating_add(1);
            }
        }
        if !heads.is_empty()
            && self
                .stood
                .as_ref()
                .is_some_and(|stood| stood.heads.is_empty())
        {
            self.close(FREED_BY_PUT, now);
        }
        match self.stood.as_mut() {
            Some(stood) => stood.heads = heads,
            None => {
                self.stood = Some(Stood {
                    since: now,
                    card: 0,
                    heads,
                });
            }
        }
    }

    /// Ends the stand open, if any, at `now`, freed by the entry numbered
    /// `number`: its time goes to what that entry stood at, or to new work
    /// put where it was no first entry the stand knew.
    fn free(&mut self, number: u64, now: Instant) {
        let Some(stood) = self.stood.as_ref() else {
            return;
        };
        let at = stood
            .heads
            .iter()
            .find(|&&(head, _)| head == number)
            .map_or(FREED_BY_PUT, |&(_, standing)| standing.slot());
        self.advance(now);
        self.close(at, now);
    }

    /// Ends the stand open, if any, at `now`, its time, on the line and
    /// within the card's gaps, going to the bin `at` of what freed it; the
    /// split brought up to `now` before.
    fn close(&mut self, at: usize, now: Instant) {
        let Some(stood) = self.stood.take() else {
            return;
        };
        let spent = micros(now.saturating_duration_since(stood.since));
        if let (Some(line), Some(card), Some(count)) = (
            self.freed.get_mut(at),
            self.freed_card.get_mut(at),
            self.freed_count.get_mut(at),
        ) {
            *line = line.saturating_add(spent);
            *card = card.saturating_add(stood.card);
            *count = count.saturating_add(1);
        }
    }
}

/// What the serving thread's waits came to, counted while the line's gaps
/// are asked for.
#[derive(Debug)]
struct Gaps {
    /// Whether they are counted.
    on: bool,
    /// Waits that ran out their relook, and of the looks after them those
    /// that did work.
    relooks: [AtomicU64; 2],
    /// Wakes of the parked thread by an ask, their microseconds from the
    /// ask to the end of the wait, summed, and the longest.
    woken: [AtomicU64; 3],
    /// The thread's time and the card's gaps, split by what it does.
    clock: Mutex<Clock>,
}

impl Gaps {
    /// None counted, counting `on` or not.
    const fn new(on: bool) -> Self {
        Self {
            on,
            relooks: [const { AtomicU64::new(0) }; 2],
            woken: [const { AtomicU64::new(0) }; 3],
            clock: Mutex::new(Clock::new()),
        }
    }
}

/// The serving thread's waits and the card's gaps since the last take, as
/// [`SubmitLine::take_gaps`] gives them.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct GapCounts {
    /// The thread's microseconds by what it did, by [`Doing::slot`].
    pub line: [u64; DOINGS],
    /// The card's gaps' microseconds by what the thread did in them.
    pub card: [u64; DOINGS],
    /// The card's gaps that ended.
    pub gaps: u64,
    /// The longest of them, in microseconds.
    pub longest: u64,
    /// Waits that ran out their relook.
    pub relooks: u64,
    /// Of the looks after them, those that did work: what freed a wait
    /// with nothing to tell the line, a value the processor wrote.
    pub relooks_found: u64,
    /// Wakes of the parked thread by an ask.
    pub wakes: u64,
    /// Their microseconds from the ask to the end of the wait, summed.
    pub woken: u64,
    /// The longest of them.
    pub woken_longest: u64,
    /// The mixed parks' microseconds under each standing among their
    /// first entries, by [`Standing::slot`]: a park counts under each, so
    /// these add up to more than the mixed parks.
    pub mixed: [u64; STANDINGS],
    /// The same within the card's gaps.
    pub mixed_card: [u64; STANDINGS],
    /// The first entries of mixed parks by standing.
    pub mixed_heads: [u64; STANDINGS],
    /// The stands', from the first park after work to the step that next
    /// found some, microseconds by what freed them: the standing of the
    /// first entry that went, or [`FREED_BY_PUT`] for new work put.
    pub freed: [u64; FREED],
    /// The same within the card's gaps.
    pub freed_card: [u64; FREED],
    /// The stands by what freed them.
    pub freed_count: [u64; FREED],
}

/// Microseconds in `elapsed`, at most `u64::MAX`.
fn micros(elapsed: Duration) -> u64 {
    u64::try_from(elapsed.as_micros()).unwrap_or(u64::MAX)
}

/// What the line needs of the work it holds.
pub trait LineWork: Send + Sized {
    /// What a job may stand at: a fence and a value, a memory wait, or
    /// recordings being translated.
    type Condition: Clone + Send;

    /// What the job stands at, if anything.
    fn condition(&self) -> Option<Self::Condition> {
        None
    }

    /// Whether `condition` holds now; it may block briefly.
    fn is_met(condition: &Self::Condition) -> bool;

    /// Why the line waits while a job stands at `condition`, for its gaps:
    /// for its writer unless the work says.
    fn parks_at(_condition: &Self::Condition) -> Park {
        Park::Writer
    }

    /// Whether a landing still to come may meet `condition`, which a
    /// patient line never passes by force: none unless the work says.
    fn lands(_condition: &Self::Condition) -> bool {
        false
    }

    /// Whether doing the job may bring `condition` about: a submission
    /// writing what a memory wait stands at, a signal of a fence a fence
    /// wait stands at to its value or past; none unless the work says.
    fn brings(&self, _condition: &Self::Condition) -> bool {
        false
    }

    /// Whether the job is a present.
    fn is_present(&self) -> bool;

    /// Whether the job counts toward the submission bound.
    fn is_submission(&self) -> bool;

    /// Whether the job stands for jobs not known yet: a translation.
    fn is_placeholder(&self) -> bool {
        false
    }

    /// The jobs a placeholder becomes, in order.
    fn expand(self) -> Vec<Self> {
        vec![self]
    }

    /// Blocks until a placeholder's `condition` holds; drains use it.
    fn wait_until_free(_condition: &Self::Condition) {}

    /// Absorbs `next`, the following job of the same queue, or gives it
    /// back; whether a submission was absorbed.
    ///
    /// # Errors
    ///
    /// `next` itself, given back, when it cannot be taken along.
    fn take_along(&mut self, next: Self) -> Result<bool, Self> {
        Err(next)
    }

    /// Whether this submission is offered, once what follows it of its own
    /// queue is taken, the first entries of other queues that are free
    /// submissions, [`LineWork::take_along`] deciding each.
    fn joins_queues(&self) -> bool {
        false
    }

    /// Does the job; `forced` when what it stood at was not met.
    fn run(self, forced: bool);

    /// The heap-sync mark a batch with a submission takes when it is put.
    fn mark_now() -> u64 {
        0
    }

    /// The mark a wait that goes now raises its queue's floor to.
    fn mark_later() -> u64 {
        0
    }

    /// Whether passing what the job stands at lifts its queue's floor.
    fn raises(&self) -> bool {
        true
    }

    /// Tells a submission the mark it needs, just before it is done.
    fn marked(&mut self, _mark: u64) {}

    /// Tells the job a step took it out of the line to be done, before
    /// anything is taken along into it.
    fn taken_out(&mut self) {}
}

/// One entry of the line.
#[derive(Debug)]
struct Entry<W> {
    /// Its number, in the order of the title's calls.
    number: u64,
    /// The queue it was given to.
    queue: usize,
    /// The work.
    work: W,
    /// The heap-sync mark taken when it was put.
    mark: u64,
}

/// What a step knows of a queue's first entry.
#[derive(Debug)]
struct Head<C> {
    /// The entry's number.
    number: u64,
    /// What it stands at.
    condition: Option<C>,
    /// Whether it is a present.
    present: bool,
    /// Whether it is a translation.
    placeholder: bool,
}

/// A queue's first entry with whether a submission of another queue in the
/// line brings what it stands at and whether one of another queue is
/// still being gathered.
type Headed<C> = (Head<C>, (bool, bool));

/// The line's state, under its lock.
#[derive(Debug)]
struct State<W> {
    /// The entries, in number order.
    entries: VecDeque<Entry<W>>,
    /// The next entry's number.
    next: u64,
    /// The queues whose entries are being done now: the one whose entry
    /// was chosen, and those whose entries its group took along.
    running: Vec<usize>,
    /// Looks asked for.
    asked: u64,
    /// The last ask a whole look has followed.
    served: u64,
    /// Presents in the line or being done.
    presents: usize,
    /// Submissions in the line or being done.
    submissions: usize,
    /// Per queue, the highest mark taken when one of its waits went.
    floors: Vec<(usize, u64)>,
    /// Whether the serving thread is parked waiting for an ask, while the
    /// line's gaps are counted.
    parked: bool,
    /// When the first ask came while it was parked.
    asked_at: Option<Instant>,
    /// On a patient line, the oldest wait a present stands behind, by its
    /// number, and since when: the first look that found it the oldest,
    /// nothing else free and no landing to come that may meet it. Work of
    /// other queues taken out meanwhile leaves the stand as it is; a
    /// landing to come that may meet the wait ends it, as does the wait
    /// taken out.
    stuck: Option<(u64, Instant)>,
}

impl<W: LineWork> State<W> {
    /// Gives `work` for `queue` the next number and appends it with
    /// `mark`, counted.
    fn append(&mut self, queue: usize, work: W, mark: u64) {
        self.presents += usize::from(work.is_present());
        self.submissions += usize::from(work.is_submission());
        let number = self.next;
        self.next += 1;
        self.entries.push_back(Entry {
            number,
            queue,
            work,
            mark,
        });
    }

    /// `queue`'s floor.
    fn floor(&self, queue: usize) -> u64 {
        self.floors
            .iter()
            .find(|&&(owner, _)| owner == queue)
            .map_or(0, |&(_, mark)| mark)
    }

    /// The highest floor of the queues being done.
    fn running_floor(&self) -> u64 {
        self.running
            .iter()
            .map(|&queue| self.floor(queue))
            .max()
            .unwrap_or(0)
    }

    /// Whether `queue`'s work is being done.
    fn runs(&self, queue: usize) -> bool {
        self.running.contains(&queue)
    }

    /// Raises `queue`'s floor to at least `mark`.
    fn raise(&mut self, queue: usize, mark: u64) {
        match self.floors.iter_mut().find(|(owner, _)| *owner == queue) {
            Some((_, floor)) => *floor = (*floor).max(mark),
            None => self.floors.push((queue, mark)),
        }
    }

    /// The place of the entry a group joining other queues is offered
    /// next: the first, in the line's order, numbered below `limit` and
    /// before the first present in the line, that is the first entry of
    /// its queue, of no queue in `passed`, and a free submission; a done
    /// translation met on the way is turned into its parts first, and a
    /// queue whose first entry is anything else joins `passed`.
    fn head_to_offer(&mut self, limit: u64, passed: &mut Vec<usize>) -> Option<usize> {
        loop {
            let mut heads: Vec<usize> = Vec::new();
            let mut done = None;
            let mut found = None;
            for (index, entry) in self.entries.iter().enumerate() {
                if entry.number >= limit || entry.work.is_present() {
                    break;
                }
                if heads.contains(&entry.queue) {
                    continue;
                }
                heads.push(entry.queue);
                if passed.contains(&entry.queue) {
                    continue;
                }
                let condition = entry.work.condition();
                if entry.work.is_placeholder() {
                    if condition.is_some_and(|condition| W::is_met(&condition)) {
                        done = Some(index);
                        break;
                    }
                    passed.push(entry.queue);
                    continue;
                }
                if entry.work.is_submission() && condition.is_none() {
                    found = Some(index);
                    break;
                }
                passed.push(entry.queue);
            }
            let Some(index) = done else {
                return found;
            };
            let entry = self.entries.remove(index)?;
            self.expand_at(index, entry);
        }
    }

    /// Puts the parts the translation `placeholder` becomes where it was,
    /// at `index`, each with its number, queue and mark, and counts them
    /// in its place.
    fn expand_at(&mut self, index: usize, placeholder: Entry<W>) {
        let Entry {
            number,
            queue,
            work,
            mark,
        } = placeholder;
        self.submissions -= usize::from(work.is_submission());
        for (offset, part) in work.expand().into_iter().enumerate() {
            self.presents += usize::from(part.is_present());
            self.submissions += usize::from(part.is_submission());
            let entry = Entry {
                number,
                queue,
                work: part,
                mark,
            };
            self.entries.insert(index + offset, entry);
        }
    }
}

/// Whether `work` is a translation still being gathered.
fn still_gathered<W: LineWork>(work: &W) -> bool {
    work.is_placeholder()
        && !work
            .condition()
            .is_some_and(|condition| W::is_met(&condition))
}

/// The line's state locked, the calling thread marked as holding the lock
/// while it is, and while it waits on a condition, when nothing runs on it.
#[derive(Debug)]
struct Locked<'a, W> {
    /// The state, under its lock.
    guard: MutexGuard<'a, State<W>>,
    /// The mark, let go once the lock is.
    _held: Holding,
}

impl<W> Deref for Locked<'_, W> {
    type Target = State<W>;

    /// The state.
    fn deref(&self) -> &State<W> {
        &self.guard
    }
}

impl<W> DerefMut for Locked<'_, W> {
    /// The state, to change.
    fn deref_mut(&mut self) -> &mut State<W> {
        &mut self.guard
    }
}

impl<W> Locked<'_, W> {
    /// Waits on `condition`, the lock let go meanwhile and taken again.
    fn wait(self, condition: &Condvar) -> Self {
        let guard = condition
            .wait(self.guard)
            .unwrap_or_else(PoisonError::into_inner);
        Self { guard, ..self }
    }

    /// Waits on `condition` for `most` at the longest, the lock let go
    /// meanwhile and taken again: whether the time ran out.
    fn wait_for(self, condition: &Condvar, most: Duration) -> (Self, bool) {
        let (guard, waited) = condition
            .wait_timeout(self.guard, most)
            .unwrap_or_else(PoisonError::into_inner);
        (Self { guard, ..self }, waited.timed_out())
    }
}

/// The line, its lock and the two conditions threads wait on. Nothing done
/// under its lock may wait for the relay, the lander, a landing or a
/// scratch take ([`holds_line`]).
#[derive(Debug)]
pub struct SubmitLine<W> {
    /// The state.
    state: Mutex<State<W>>,
    /// Wakes the serving thread: something to look at.
    work: Condvar,
    /// Wakes waiting title threads: something moved.
    moved: Condvar,
    /// Whether the oldest wait is passed by force when a present waits.
    forcing: bool,
    /// How long the oldest wait stands with a present behind it, from the
    /// first look that found nothing else free, no landing to come that
    /// may meet it then or since, before it is passed by force; none
    /// passes it at once.
    patience: Option<Duration>,
    /// Whether the serving thread is doing work it found free, from a step
    /// that found some to a look that found nothing more.
    busy: AtomicBool,
    /// Where the serving thread waits, counted when asked for.
    gaps: Gaps,
}

impl<W: LineWork> SubmitLine<W> {
    /// An empty line; `forcing` passes the oldest wait by force, at once,
    /// when nothing is free while a present waits.
    pub const fn new(forcing: bool) -> Self {
        Self {
            state: Mutex::new(State {
                entries: VecDeque::new(),
                next: 0,
                running: Vec::new(),
                asked: 0,
                served: 0,
                presents: 0,
                submissions: 0,
                floors: Vec::new(),
                parked: false,
                asked_at: None,
                stuck: None,
            }),
            work: Condvar::new(),
            moved: Condvar::new(),
            forcing,
            patience: None,
            busy: AtomicBool::new(false),
            gaps: Gaps::new(false),
        }
    }

    /// The line, patient when given `patience`: the oldest wait is passed
    /// by force never while a landing still to come may meet it, and only
    /// once it has stood that long with a present behind it, from the first
    /// look that found nothing else free, work of other queues going
    /// meanwhile; none passes it at once whenever nothing is free while a
    /// present waits.
    #[must_use]
    pub const fn patient(mut self, patience: Option<Duration>) -> Self {
        self.patience = patience;
        self
    }

    /// How long the oldest wait stands with a present behind it before it
    /// is passed by force; none at once.
    #[cfg(test)]
    pub(crate) const fn patience(&self) -> Option<Duration> {
        self.patience
    }

    /// The line, its serving thread's waits counted when `on`: its time
    /// split by what it does, parked by reason among it, the relooks and
    /// those that found work, how long a parked thread takes from an ask
    /// to its look, and the card's gaps it is told of, split the same way.
    #[must_use]
    pub const fn measured(mut self, on: bool) -> Self {
        self.gaps.on = on;
        self
    }

    /// Whether the serving thread's waits are counted.
    pub fn gaps_on(&self) -> bool {
        self.gaps.on
    }

    /// The clock of the line's gaps, locked.
    fn clock(&self) -> MutexGuard<'_, Clock> {
        self.gaps
            .clock
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Notes that the serving thread does `doing` from now, while its waits
    /// are counted: no longer parked for a mix, if it was.
    fn change(&self, doing: Doing) {
        if !self.gaps.on {
            return;
        }
        let mut clock = self.clock();
        if clock.doing != doing {
            clock.advance(Instant::now());
            clock.doing = doing;
            clock.mixed_now = 0;
        }
    }

    /// Notes, while the line's waits are counted, that the serving thread
    /// parks for `park`, its queues' first entries standing at `heads`, as
    /// [`Clock::park`] counts it.
    fn park(&self, park: Park, heads: Vec<(u64, Standing)>) {
        if self.gaps.on {
            self.clock().park(park, heads, Instant::now());
        }
    }

    /// Notes, while the line's waits are counted, that a step found the
    /// entry numbered `number` to do, which ends the stand open, as
    /// [`Clock::free`] counts it.
    fn freed(&self, number: u64) {
        if self.gaps.on {
            self.clock().free(number, Instant::now());
        }
    }

    /// Notes, while the line's gaps are counted, that the card has run
    /// everything it was sent as far as is known: a gap opens unless one
    /// is open, its time split by what the serving thread does until the
    /// card is sent more.
    pub fn card_idle(&self) {
        if !self.gaps.on {
            return;
        }
        let mut clock = self.clock();
        if clock.opened.is_none() {
            let now = Instant::now();
            clock.advance(now);
            clock.opened = Some(now);
        }
    }

    /// Notes, while the line's gaps are counted, that lists went to the
    /// card: the gap open, if any, ends, counted with its length.
    pub fn card_fed(&self) {
        if !self.gaps.on {
            return;
        }
        let mut clock = self.clock();
        let Some(opened) = clock.opened else {
            return;
        };
        let now = Instant::now();
        clock.advance(now);
        clock.opened = None;
        clock.gaps[0] = clock.gaps[0].saturating_add(1);
        clock.gaps[1] = clock.gaps[1].max(micros(now.saturating_duration_since(opened)));
    }

    /// The serving thread's waits and the card's gaps since the last take,
    /// taken, the split brought up to now so that a long wait or gap is
    /// counted in the takes it spans; none while they are not counted.
    pub fn take_gaps(&self) -> GapCounts {
        if !self.gaps.on {
            return GapCounts::default();
        }
        let take = |count: &AtomicU64| count.swap(0, Ordering::Relaxed);
        let [wakes, woken, woken_longest] = self.gaps.woken.each_ref().map(take);
        let [relooks, relooks_found] = self.gaps.relooks.each_ref().map(take);
        let mut clock = self.clock();
        clock.advance(Instant::now());
        let [gaps, longest] = std::mem::take(&mut clock.gaps);
        GapCounts {
            line: std::mem::take(&mut clock.line),
            card: std::mem::take(&mut clock.card),
            gaps,
            longest,
            relooks,
            relooks_found,
            wakes,
            woken,
            woken_longest,
            mixed: std::mem::take(&mut clock.mixed),
            mixed_card: std::mem::take(&mut clock.mixed_card),
            mixed_heads: std::mem::take(&mut clock.mixed_heads),
            freed: std::mem::take(&mut clock.freed),
            freed_card: std::mem::take(&mut clock.freed_card),
            freed_count: std::mem::take(&mut clock.freed_count),
        }
    }

    /// Whether the line has work it can do without waiting for anything
    /// more: its thread is doing work it found free, and has not yet
    /// looked and found nothing more.
    pub fn busy(&self) -> bool {
        self.busy.load(Ordering::Acquire)
    }

    /// The state, locked, the calling thread marked as holding it.
    fn lock(&self) -> Locked<'_, W> {
        Locked {
            guard: self.state.lock().unwrap_or_else(PoisonError::into_inner),
            _held: Holding::mark(),
        }
    }

    /// Counts one more ask in `state`; the first while the serving thread
    /// is parked, which it only is while its waits are counted, is timed
    /// and wakes it.
    fn count_ask(&self, state: &mut State<W>) {
        state.asked += 1;
        if state.parked && state.asked_at.is_none() {
            state.asked_at = Some(Instant::now());
            self.change(Doing::Woken);
        }
    }

    /// Counts one more ask and wakes the serving thread.
    fn ask(&self, mut state: Locked<'_, W>) {
        self.count_ask(&mut state);
        drop(state);
        self.work.notify_one();
    }

    /// Puts `jobs` for `queue`, in order, each with the one mark the batch
    /// takes when it holds a submission; the mark is taken before the lock.
    pub fn put(&self, queue: usize, jobs: Vec<W>) {
        let mark = if jobs.iter().any(W::is_submission) {
            W::mark_now()
        } else {
            0
        };
        let mut state = self.lock();
        for work in jobs {
            state.append(queue, work, mark);
        }
        self.ask(state);
    }

    /// Puts `job` behind `queue`'s work, with no mark, when `always`, or
    /// when that queue's work is being done or waits in the line;
    /// otherwise runs `now` at once, under the lock, so that nothing of the
    /// queue can come in between.
    pub fn put_behind(&self, queue: usize, job: W, always: bool, now: impl FnOnce()) {
        let mut state = self.lock();
        let behind =
            always || state.runs(queue) || state.entries.iter().any(|entry| entry.queue == queue);
        if behind {
            state.append(queue, job, 0);
        } else {
            now();
        }
        self.ask(state);
    }

    /// Puts the job `make` makes of `held` behind `queue`'s work, with no
    /// mark, when that work is being done or waits in the line; otherwise
    /// gives `held` back, for the caller to do at once.
    pub fn put_behind_or_back<T>(
        &self,
        queue: usize,
        held: T,
        make: impl FnOnce(T) -> W,
    ) -> Option<T> {
        let mut state = self.lock();
        let behind = state.runs(queue) || state.entries.iter().any(|entry| entry.queue == queue);
        if !behind {
            return Some(held);
        }
        state.append(queue, make(held), 0);
        self.ask(state);
        None
    }

    /// Wakes the serving thread when the line holds anything.
    pub fn wake(&self) {
        let state = self.lock();
        if !state.entries.is_empty() {
            self.ask(state);
        }
    }

    /// Wakes the serving thread as [`SubmitLine::wake`] does, unless the
    /// line's lock is held, which it never waits for: whether it was free.
    pub fn try_wake(&self) -> bool {
        let guard = match self.state.try_lock() {
            Ok(guard) => guard,
            Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
            Err(TryLockError::WouldBlock) => return false,
        };
        let state = Locked {
            guard,
            _held: Holding::mark(),
        };
        if !state.entries.is_empty() {
            self.ask(state);
        }
        true
    }

    /// Takes along into `work`, the submission of `queue` being done, the
    /// entries of that queue below `limit` that follow it, one by one, until
    /// one is given back: each taken out under the lock `state` and offered
    /// to `work` with it let go, so the title's threads may put work
    /// meanwhile, and put back where it was when it is given back, as only
    /// this thread takes entries out; a translation that is done is turned
    /// into its parts first, and one that is not stops the taking. The lock
    /// again, the highest of `mark` and the marks taken, and the submissions
    /// taken along.
    fn join<'a>(
        &'a self,
        mut state: Locked<'a, W>,
        (queue, limit): (usize, u64),
        work: &mut W,
        mut mark: u64,
    ) -> (Locked<'a, W>, u64, usize) {
        let mut submissions = 0;
        while let Some(next) = state
            .entries
            .iter()
            .position(|entry| entry.queue == queue && entry.number < limit)
        {
            let Some(entry) = state.entries.remove(next) else {
                break;
            };
            if entry.work.is_placeholder() {
                let done = entry
                    .work
                    .condition()
                    .is_some_and(|condition| W::is_met(&condition));
                if !done {
                    state.entries.insert(next, entry);
                    break;
                }
                state.expand_at(next, entry);
                continue;
            }
            let Entry {
                number,
                work: taken,
                mark: taken_mark,
                ..
            } = entry;
            let raises = taken.condition().is_some() && taken.raises();
            drop(state);
            let outcome = work.take_along(taken);
            state = self.lock();
            match outcome {
                Ok(took_submission) => {
                    mark = mark.max(taken_mark);
                    submissions += usize::from(took_submission);
                    if raises {
                        state.raise(queue, W::mark_later());
                    }
                }
                Err(back) => {
                    let entry = Entry {
                        number,
                        queue,
                        work: back,
                        mark: taken_mark,
                    };
                    state.entries.insert(next, entry);
                    break;
                }
            }
        }
        (state, mark, submissions)
    }

    /// Takes along into `work`, the submission of `queue` being done, once
    /// what follows it of its own queue is taken, the first entries of
    /// other queues that are free submissions, as
    /// [`State::head_to_offer`] finds them, one by one in the line's order,
    /// until none is left: each taken out under the lock `state`, its
    /// queue counted among those being done before the lock is let go for
    /// the offer, so a signal or mapping put for it meanwhile goes behind
    /// it; given back, it is put back where it was, its queue counted no
    /// more unless it was before, and its queue passed over from then on.
    /// The lock again, the highest of `mark` and the marks taken, and the
    /// submissions taken along.
    fn join_across<'a>(
        &'a self,
        mut state: Locked<'a, W>,
        (queue, limit): (usize, u64),
        work: &mut W,
        mut mark: u64,
    ) -> (Locked<'a, W>, u64, usize) {
        let mut submissions = 0;
        let mut passed = vec![queue];
        while let Some(next) = state.head_to_offer(limit, &mut passed) {
            let Some(entry) = state.entries.remove(next) else {
                break;
            };
            let Entry {
                number,
                queue: from,
                work: taken,
                mark: taken_mark,
            } = entry;
            let counted = state.runs(from);
            if !counted {
                state.running.push(from);
            }
            drop(state);
            let outcome = work.take_along(taken);
            state = self.lock();
            match outcome {
                Ok(took_submission) => {
                    mark = mark.max(taken_mark);
                    submissions += usize::from(took_submission);
                }
                Err(back) => {
                    if !counted {
                        state.running.retain(|&running| running != from);
                    }
                    let entry = Entry {
                        number,
                        queue: from,
                        work: back,
                        mark: taken_mark,
                    };
                    state.entries.insert(next, entry);
                    passed.push(from);
                }
            }
        }
        (state, mark, submissions)
    }

    /// Waits until everything in the line that is free to run has been
    /// done; work put after the call may not be. Translations still going
    /// are waited for first, outside the lock. Returns at once on a thread
    /// that must never wait for the line.
    pub fn drain(&self) {
        if NEVER_DRAIN.get() {
            return;
        }
        let translating: Vec<W::Condition> = self
            .lock()
            .entries
            .iter()
            .filter(|entry| entry.work.is_placeholder())
            .filter_map(|entry| entry.work.condition())
            .collect();
        for condition in &translating {
            W::wait_until_free(condition);
        }
        let mut state = self.lock();
        if state.entries.is_empty() && state.running.is_empty() {
            return;
        }
        self.count_ask(&mut state);
        let ticket = state.asked;
        self.work.notify_one();
        while state.served < ticket {
            state = state.wait(&self.moved);
        }
    }

    /// Waits while more than `most` presents are in the line or being
    /// done.
    pub fn wait_for_presents(&self, most: usize) {
        let mut state = self.lock();
        while state.presents > most {
            state = state.wait(&self.moved);
        }
    }

    /// Waits while more than `most` submissions are in the line and the
    /// line has not followed every ask: when everything left stands at
    /// something, a title thread whose later work would meet it is never
    /// kept waiting.
    pub fn wait_for_room(&self, most: usize) {
        let mut state = self.lock();
        while state.submissions > most && state.served < state.asked {
            state = state.wait(&self.moved);
        }
    }

    /// The number the next entry will get: a look's limit.
    pub fn limit(&self) -> u64 {
        self.lock().next
    }

    /// Presents, submissions and entries in the line now.
    pub fn counts(&self) -> (usize, usize, usize) {
        let state = self.lock();
        (state.presents, state.submissions, state.entries.len())
    }

    /// Looks: steps among the entries numbered below `limit` until a step
    /// finds nothing to do, the line busy from the first step that finds
    /// work until then. Only one thread looks.
    pub fn look(&self, limit: u64) {
        self.look_found(limit);
    }

    /// Looks as [`SubmitLine::look`] does: whether a step did anything.
    fn look_found(&self, limit: u64) -> bool {
        let mut found = false;
        while self.step(limit) {
            found = true;
        }
        self.busy.store(false, Ordering::Release);
        self.change(Doing::Looking);
        found
    }

    /// Why the line would wait now, from the first entry of each queue
    /// below `limit`: nothing there, or of the heads that are not
    /// presents, a translation being gathered or what each stands at, by
    /// [`LineWork::parks_at`], one reason when all give it; presents alone
    /// when every head is one. With it what each of those heads stands
    /// at, by its number, as [`Standing::of`] tells it from where the
    /// writer of what it waits for is.
    fn parking(&self, limit: u64) -> (Park, Vec<(u64, Standing)>) {
        let heads = self.heads_and_writers(limit);
        if heads.is_empty() {
            return (Park::Empty, Vec::new());
        }
        let mut parks = Vec::new();
        let mut standings = Vec::new();
        for (head, writers) in &heads {
            if head.present {
                continue;
            }
            let park = if head.placeholder {
                Some(Park::Gathering)
            } else {
                head.condition.as_ref().map(W::parks_at)
            };
            if let Some(park) = park {
                parks.push(park);
                standings.push((head.number, Standing::of(park, *writers)));
            }
        }
        let Some(&first) = parks.first() else {
            return (Park::Presents, standings);
        };
        let park = if parks.iter().all(|&reason| reason == first) {
            first
        } else {
            Park::Mixed
        };
        (park, standings)
    }

    /// What the first entry of each queue in the line now stands at, by
    /// its number, as the serving thread would park for it.
    #[cfg(test)]
    pub(crate) fn standings(&self) -> Vec<(u64, Standing)> {
        self.parking(self.limit()).1
    }

    /// The first entry of each queue below `limit`, each with whether a
    /// submission of another queue in the line brings what it stands at,
    /// [`LineWork::brings`], a gathered one not turned into its parts yet
    /// among them, and whether one of another queue is still being
    /// gathered; both false for presents and translations.
    fn heads_and_writers(&self, limit: u64) -> Vec<Headed<W::Condition>> {
        let state = self.lock();
        let mut seen: Vec<usize> = Vec::new();
        let mut heads = Vec::new();
        for entry in state
            .entries
            .iter()
            .take_while(|entry| entry.number < limit)
        {
            if seen.contains(&entry.queue) {
                continue;
            }
            seen.push(entry.queue);
            let condition = entry.work.condition();
            let present = entry.work.is_present();
            let placeholder = entry.work.is_placeholder();
            let writers = match &condition {
                Some(condition) if !present && !placeholder => state
                    .entries
                    .iter()
                    .filter(|other| other.queue != entry.queue)
                    .fold((false, false), |(brought, gathering), other| {
                        (
                            brought || other.work.brings(condition),
                            gathering || still_gathered(&other.work),
                        )
                    }),
                _ => (false, false),
            };
            let head = Head {
                number: entry.number,
                condition,
                present,
                placeholder,
            };
            heads.push((head, writers));
        }
        heads
    }

    /// The first entry of each queue below `limit`, whether a present is
    /// among the entries below it, and whether a head is a translation.
    fn heads(&self, limit: u64) -> (Vec<Head<W::Condition>>, bool) {
        let state = self.lock();
        let mut seen: Vec<usize> = Vec::new();
        let mut heads = Vec::new();
        let mut present = false;
        for entry in state
            .entries
            .iter()
            .take_while(|entry| entry.number < limit)
        {
            present |= entry.work.is_present();
            if seen.contains(&entry.queue) {
                continue;
            }
            seen.push(entry.queue);
            heads.push(Head {
                number: entry.number,
                condition: entry.work.condition(),
                present: entry.work.is_present(),
                placeholder: entry.work.is_placeholder(),
            });
        }
        (heads, present)
    }

    /// The number of the entry a step does, and whether by force; `None`
    /// when nothing is to be done.
    fn choose(&self, heads: &[Head<W::Condition>], present_waits: bool) -> Option<(u64, bool)> {
        let oldest = heads.first()?;
        let free = heads.iter().find(|head| match &head.condition {
            Some(condition) => W::is_met(condition),
            None => !(self.forcing && head.present && head.number != oldest.number),
        });
        if let Some(head) = free {
            return Some((head.number, false));
        }
        if heads.iter().any(|head| head.placeholder) || !self.forcing || !present_waits {
            return None;
        }
        self.passes(oldest).then_some((oldest.number, true))
    }

    /// Whether `oldest`, the oldest head, a wait nothing has met while
    /// nothing else is free and a present waits behind it, is passed by
    /// force now: at once on a line that is not patient; on a patient one
    /// never while a landing still to come may meet it, which ends its
    /// stand, and else once it has stood for the line's patience, its stand
    /// begun at the first look that found it so and kept while work of
    /// other queues goes; another wait, the parts of a translation sharing
    /// its number among them, begins its own once this one is taken out.
    fn passes(&self, oldest: &Head<W::Condition>) -> bool {
        let Some(patience) = self.patience else {
            return true;
        };
        let landing = oldest.condition.as_ref().is_some_and(W::lands);
        let mut state = self.lock();
        if landing {
            state.stuck = None;
            return false;
        }
        let since = match state.stuck {
            Some((stood, since)) if stood == oldest.number => since,
            _ => {
                let now = Instant::now();
                state.stuck = Some((oldest.number, now));
                now
            }
        };
        since.elapsed() >= patience
    }

    /// One step: the first free head is taken out and done, a translation
    /// turned into its parts, a submission joined with what follows it of
    /// its queue and, when it joins other queues, with their first entries
    /// that are free submissions; whether anything was done. The wait a
    /// present stands behind, taken out, met or passed, ends its stand;
    /// the head found to do ends the line's stand, counted by what it
    /// stood at while the line's waits are counted.
    fn step(&self, limit: u64) -> bool {
        let (heads, present_waits) = self.heads(limit);
        let Some((number, forced)) = self.choose(&heads, present_waits) else {
            return false;
        };
        self.freed(number);
        if !self.busy.swap(true, Ordering::AcqRel) {
            self.change(Doing::Working);
        }
        let mut state = self.lock();
        let Some(index) = state
            .entries
            .iter()
            .position(|entry| entry.number == number)
        else {
            return false;
        };
        let Some(entry) = state.entries.remove(index) else {
            return false;
        };
        if state.stuck.is_some_and(|(stood, _)| stood == number) {
            state.stuck = None;
        }
        if entry.work.is_placeholder() {
            state.expand_at(index, entry);
            drop(state);
            self.moved.notify_all();
            return true;
        }
        state.running.clear();
        state.running.push(entry.queue);
        let Entry {
            queue,
            mut work,
            mark,
            ..
        } = entry;
        work.taken_out();
        if work.condition().is_some() && work.raises() {
            state.raise(queue, W::mark_later());
        }
        let joining = work.is_submission() && !forced;
        let (state, mark, joined) = if joining {
            self.join(state, (queue, limit), &mut work, mark)
        } else {
            (state, mark, 0)
        };
        let (state, mark, across) = if joining && work.joins_queues() {
            self.join_across(state, (queue, limit), &mut work, mark)
        } else {
            (state, mark, 0)
        };
        let submissions = usize::from(work.is_submission()) + joined + across;
        let floor = state.running_floor();
        drop(state);
        if submissions > 0 {
            work.marked(mark.max(floor));
        }
        let presents = usize::from(work.is_present());
        work.run(forced);
        let mut state = self.lock();
        state.running.clear();
        state.presents -= presents;
        state.submissions -= submissions;
        drop(state);
        self.moved.notify_all();
        true
    }

    /// Serves the line on the calling thread for ever: waits for asks (or
    /// a millisecond while the line holds anything), looks as far as the
    /// line went when it woke, then marks the asks it followed and wakes
    /// the title threads waiting; with its waits counted, a relook whose
    /// look did work is counted too.
    pub fn serve(&self) -> ! {
        never_drain_here();
        SERVING.set(true);
        loop {
            let (asked, limit, relooked) = if self.gaps.on {
                self.wait_counted()
            } else {
                let (asked, limit) = self.wait_for_ask();
                (asked, limit, false)
            };
            let found = self.look_found(limit);
            if relooked && found {
                self.gaps.relooks[1].fetch_add(1, Ordering::Relaxed);
            }
            let mut state = self.lock();
            state.served = state.served.max(asked);
            drop(state);
            self.moved.notify_all();
        }
    }

    /// Waits until an ask comes that no look has followed, or a
    /// millisecond while the line holds anything: the asks then and the
    /// line's next number, a look's limit.
    fn wait_for_ask(&self) -> (u64, u64) {
        let mut state = self.lock();
        while state.asked == state.served {
            if state.entries.is_empty() {
                state = state.wait(&self.work);
            } else {
                let (locked, timed_out) = state.wait_for(&self.work, RELOOK);
                state = locked;
                if timed_out {
                    break;
                }
            }
        }
        (state.asked, state.next)
    }

    /// [`SubmitLine::wait_for_ask`] with its waits counted: once no ask is
    /// left to follow, why the line waits is read from its heads, with what
    /// each stands at, outside the wait, and if still no ask has come the
    /// thread parks for that reason, a wait that ran out counted as a
    /// relook and the time from the first ask meanwhile to the end of the
    /// wait as a wake.
    fn wait_counted(&self) -> (u64, u64, bool) {
        let limit = {
            let state = self.lock();
            if state.asked != state.served {
                return (state.asked, state.next, false);
            }
            state.next
        };
        let (park, heads) = self.parking(limit);
        let mut state = self.lock();
        if state.asked != state.served {
            return (state.asked, state.next, false);
        }
        state.parked = true;
        state.asked_at = None;
        self.park(park, heads);
        let mut relooked = false;
        while state.asked == state.served {
            if state.entries.is_empty() {
                state = state.wait(&self.work);
            } else {
                let (locked, timed_out) = state.wait_for(&self.work, RELOOK);
                state = locked;
                if timed_out {
                    relooked = true;
                    break;
                }
            }
        }
        state.parked = false;
        self.change(Doing::Looking);
        let asked_at = state.asked_at.take();
        let gaps = &self.gaps;
        if relooked {
            gaps.relooks[0].fetch_add(1, Ordering::Relaxed);
        }
        if let Some(asked_at) = asked_at {
            let woken = micros(asked_at.elapsed());
            gaps.woken[0].fetch_add(1, Ordering::Relaxed);
            gaps.woken[1].fetch_add(woken, Ordering::Relaxed);
            gaps.woken[2].fetch_max(woken, Ordering::Relaxed);
        }
        (state.asked, state.next, relooked)
    }
}
