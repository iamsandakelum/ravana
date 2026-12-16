//! The card's share of host builds a frame. The title asks for whole areas'
//! bottom levels at once as they stream in, thousands a call at the start
//! of play, and a submission holding them all keeps the card busy for
//! seconds; once the game's window leaves the front Windows asks the card
//! to give way within its two seconds and, past them, takes the card back.
//! So a frame gives the card at most 6 ms of the time its structure work
//! is estimated to take (`cost`), top levels counted though never held,
//! updates counted as updates only where the structure standing at their
//! source is one they update, built for updates with their flags and the
//! geometries their call names; a bottom level past what is left waits,
//! unless no bottom level went yet that frame, when one of up to 250 ms
//! goes alone; one past 250 ms is never built, refused. Such an update goes
//! at its call unless `RAVANA_RT_UPDATES_AT_CALL=0`, whatever is left of
//! the share and whatever waits, counted, as top levels go: in place, where
//! it takes no memory, or where the memory bound leaves room. Held, an
//! update waited behind every build waiting, asked again each frame in
//! place of the one before, so while an area's builds drained every top
//! level named its structure as it stood, a moving character or vehicle
//! staying where it was in every traced ray. A moving thing's bottom level
//! that would wait goes at its call too unless
//! `RAVANA_RT_MOVING_AT_CALL=0`, counted, where host structures' own memory
//! takes it: an update out of place of one built for updates, a build
//! where one built for updates stands, and one built for updates where any
//! stands, rehydrates aside; the game's updates of moving things are out of
//! place, and each such build waiting left every top level naming the
//! older shape standing at its address. With
//! `RAVANA_RT_COST_BUDGET=0` a frame gives instead at most
//! `RAVANA_RT_BUILDS_PER_FRAME` builds and rehydrates of bottom levels,
//! 256 unless set, with at most 64 MiB of the indices and positions they
//! read, and at most 2,048 updates, at least one build always given;
//! `RAVANA_RT_BUILDS_PER_FRAME=0` gives every one at once either way. What
//! waits goes at the next calls of a later frame, in order of need unless
//! `RAVANA_RT_WANTED_FIRST=0`: first, oldest first, the bottom levels top
//! levels' instances named and found unbuilt since the last frame began
//! (`instances`) and those waiting 30 frames or more, so none waits for
//! ever, then the rest oldest first; the instances naming a bottom level
//! that waits name none meanwhile, as for any not built. Those wanted are
//! read from the card's sample of what instances named and found none at,
//! each such instance's address written in turn over its 4,096 places. A
//! bottom level held keeps the bytes it reads as they were
//! at its call (`frozen`): one the ring has no room for goes at its call
//! past the share, counted; one whose call's list is not sent yet is passed
//! over, and one whose list was let go unsent is dropped, counted. A build
//! asked again for the same address replaces the one waiting there, memory
//! the title gives back takes the builds waiting in it, and those its
//! calls asked before it there as they come, unless
//! `RAVANA_RT_GIVE_BACKS_WIN=0` (`order`), and a copy of a
//! bottom level that waits has it built at once, as one of a bottom level
//! given on another list not sent yet has it built again
//! (`RAVANA_RT_COPY_SOURCES_AGAIN`). The title's copies and
//! Ravana's own compactions always go, their bytes' estimate counted
//! against the frame's share. Unless `RAVANA_RT_MEMORY_BOUND=0`, a bottom
//! level whose memory, reckoned at 128 bytes a triangle and 64 KiB, would
//! take the card past its target or host structures past a quarter of it
//! waits for a later frame whatever the share, its inputs kept, and builds
//! waiting stay while that holds, each counted, so structures never grow
//! the card into paging long enough to pass the two seconds Windows
//! allows; a waiting one that goes first, named or waiting long, stays
//! only while host structures' own quarter would not take it, unless
//! `RAVANA_RT_NAMED_PAST_TARGET=0`, as the game's textures alone can keep
//! the card past its target for good; one whose inputs cannot be kept,
//! the ring full or snapshots off, goes at its call past the bound,
//! counted, as a build from inputs the
//! game has since written again would stand wrong where a short overshoot
//! is only paged through. With `RAVANA_RT_AT_CALL` on none of this holds:
//! every job of a call goes at the call, whatever the share and the
//! memory, those in memory given back after their call dropped and, with
//! the cost budget, those past 250 ms refused as before ([`at_call`]).

use std::collections::VecDeque;
use std::sync::{Mutex, PoisonError};

use ravana_core::switches::{Flag, Number, Rule};

use super::frozen::{self, Frozen, Usable};
use super::{Inputs, Job, UPDATE, cost, index_format, order, timing};

/// `RAVANA_RT_BUILDS_PER_FRAME`: the builds and rehydrates of bottom
/// levels a frame gives the card, 0 for all.
static BUILDS: Number = Number::new("RAVANA_RT_BUILDS_PER_FRAME");

/// Whether a frame's share is counted in the card's time its work is
/// estimated to take: `RAVANA_RT_COST_BUDGET`, on unless 0.
static COSTED: Flag = Flag::new("RAVANA_RT_COST_BUDGET", Rule::OnUnlessZero);

/// Whether the builds top levels named unbuilt, and those waiting long, go
/// before the rest: `RAVANA_RT_WANTED_FIRST`, on unless 0.
static WANTED_FIRST: Flag = Flag::new("RAVANA_RT_WANTED_FIRST", Rule::OnUnlessZero);

/// Whether an update of a structure built for updates standing at its
/// source goes at its call, never held: `RAVANA_RT_UPDATES_AT_CALL`, on
/// unless 0.
static UPDATES_AT_CALL: Flag = Flag::new("RAVANA_RT_UPDATES_AT_CALL", Rule::OnUnlessZero);

/// Whether a waiting bottom level top levels named unbuilt, or one waiting
/// long, goes once host structures' own memory takes it, whatever the
/// card's use: `RAVANA_RT_NAMED_PAST_TARGET`, on unless 0.
static NAMED_PAST_TARGET: Flag = Flag::new("RAVANA_RT_NAMED_PAST_TARGET", Rule::OnUnlessZero);

/// Whether a moving thing's bottom level that would wait goes at its call
/// where host structures' own memory takes it: `RAVANA_RT_MOVING_AT_CALL`,
/// on unless 0.
static MOVING_AT_CALL: Flag = Flag::new("RAVANA_RT_MOVING_AT_CALL", Rule::OnUnlessZero);

#[cfg(test)]
thread_local! {
    /// Whether a test on this thread holds a waiting build that goes first
    /// by the card's use too, as `RAVANA_RT_NAMED_PAST_TARGET=0` has it;
    /// off for every other test.
    pub(super) static NAMED_HELD_TESTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Whether a test on this thread holds a moving thing's bottom level as
    /// any build, as `RAVANA_RT_MOVING_AT_CALL=0` has it; off for every
    /// other test.
    pub(super) static MOVING_HELD_TESTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The frames a build waits before it goes with those wanted.
const AGED: u64 = 30;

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
#[expect(
    clippy::struct_excessive_bools,
    reason = "each is a switch of its own the frame's share follows"
)]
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
    /// Whether the builds top levels named unbuilt, and those waiting long,
    /// go before the rest.
    pub(super) wanted: bool,
    /// Whether an update of a structure built for updates standing at its
    /// source goes at its call, never held.
    pub(super) updates: bool,
    /// Whether a waiting build that goes first, as top levels named it
    /// unbuilt or as it waited long, is bound by host structures' own
    /// memory alone, not by the card's use.
    pub(super) named: bool,
    /// Whether a moving thing's bottom level that would wait goes at its
    /// call where host structures' own memory takes it.
    pub(super) moving: bool,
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
        wanted: WANTED_FIRST.on(),
        updates: UPDATES_AT_CALL.on(),
        named: named_past_target(),
        moving: moving_at_call(),
    })
}

/// Whether a waiting build that goes first is bound by host structures'
/// own memory alone: the switch, and in a test unless its thread turned it
/// off.
fn named_past_target() -> bool {
    #[cfg(test)]
    if NAMED_HELD_TESTED.get() {
        return false;
    }
    NAMED_PAST_TARGET.on()
}

/// Whether a moving thing's bottom level that would wait goes at its call:
/// the switch, and in a test unless its thread turned it off.
fn moving_at_call() -> bool {
    #[cfg(test)]
    if MOVING_HELD_TESTED.get() {
        return false;
    }
    MOVING_AT_CALL.on()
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

    /// Counts a bottom level going at its call, estimated at `nanos`, an
    /// update when `refit`, whatever the frame has left.
    fn take(&mut self, nanos: u64, refit: bool) {
        self.spent = self.spent.saturating_add(nanos);
        if refit {
            self.refits = self.refits.saturating_add(1);
        } else {
            self.builds = self.builds.saturating_add(1);
        }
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

/// A job held: the job, whether it is a rehydrate, and its inputs as they
/// were at its call where they were kept (`frozen`).
pub(super) type Held = (Job, bool, Option<Frozen>);

/// What a call gives the card: the builds waiting that now fit, the call's
/// own jobs that go now, and those refused as estimated past
/// [`MOST_NANOS`].
pub(super) type Split = (Vec<Held>, Vec<Job>, Vec<Job>);

/// What a job about to be held is kept as.
pub(super) enum Keeping {
    /// Its inputs as they are at its call.
    Frozen(Frozen),
    /// Nothing: it reads the title's memory once recorded.
    Plain,
    /// Nothing, for want of room: it is not held but goes at its call.
    NoRoom,
}

/// How a call's jobs are weighed and kept, on the list it records on.
pub(super) trait Ways {
    /// The estimate of `job`'s card time and whether it runs as an update.
    fn weigh(&self, job: &Job) -> (u64, bool);

    /// What `job`, about to be held for a later frame, is kept as.
    fn keep(&mut self, job: &Job) -> Keeping;

    /// The number of the list the call records on.
    fn list(&self) -> u64;

    /// The number of the title's call recorded now (`order`); 0 for none.
    fn call(&self) -> u64;

    /// Whether memory given back or released after the call numbered
    /// `asked` holds title address `at`, so a bottom level that call asked
    /// there never stands (`order`).
    fn given_back(&self, at: u64, asked: u64) -> bool;

    /// The addresses top levels' instances named and found no structure at
    /// since the sample's places written stood at `seen`, with `seen` moved
    /// on (`instances`).
    fn named_since(&self, seen: &mut u32) -> Vec<u64>;

    /// Whether `bytes` more of host structures' memory stay within their
    /// bound.
    fn room(&self, bytes: u64) -> bool;

    /// Whether `bytes` more of host structures' memory stay within their
    /// own share of the card's target, whatever the card's use.
    fn own_room(&self, bytes: u64) -> bool;

    /// Whether `job` asks a moving thing's bottom level, as the list finds
    /// what stands at its addresses: an update of one built for updates, a
    /// build where one built for updates stands, or one built for updates
    /// where any stands.
    fn moving(&self, job: &Job) -> bool;

    /// The builds again of the bottom levels let go for room at the
    /// addresses `wanted`, which top levels named and found no structure at
    /// (`evict`).
    fn revived(&self, wanted: &[u64]) -> Vec<Held>;
}

/// The builds waiting and what the frame gave.
#[derive(Debug, Default)]
pub(super) struct Queue {
    /// What the current frame gave.
    given: Given,
    /// The bottom levels waiting, oldest first, each with the frame it was
    /// held at and the number of the title's call that asked it, 0 for
    /// none.
    waiting: VecDeque<(Held, u64, u64)>,
    /// Builds and updates held for a later frame since the start.
    held: u64,
    /// The addresses top levels named and found no structure at, read as
    /// the frame began, sorted.
    wanted: Vec<u64>,
    /// The sample's places written as they were last read.
    seen: u32,
    /// Waiting builds given first since the start: as top levels wanted
    /// them, and as they had waited [`AGED`] frames.
    first: [u64; 2],
    /// Since the start: bottom levels held as their memory would pass its
    /// bound, frames whose waiting builds stayed for it, bottom levels
    /// that went past it at their call, their inputs not to be kept, and
    /// waiting ones given past the card's target as top levels named them
    /// or as they waited long.
    memory: [u64; 4],
    /// Bottom levels dropped since the start as memory given back or
    /// released after the call that asked them holds their address.
    gone: u64,
    /// Moving things' bottom levels given at their call since the start
    /// where they would have waited.
    moving: u64,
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
            wanted: Vec::new(),
            seen: 0,
            first: [0; 2],
            memory: [0; 4],
            gone: 0,
            moving: 0,
        }
    }

    /// What a call at `frame` asking `jobs`, rehydrates when `rehydrate`,
    /// gives the card under `caps`, weighed and kept in the `ways` given,
    /// the bottom levels let go for room that top levels named since the
    /// last frame waiting first as they are read where `caps` asks
    /// ([`Ways::revived`]):
    /// the builds waiting that now fit, oldest first, each held with its
    /// inputs as they were at its call where they were kept, then this
    /// call's jobs that fit, its top levels, counted, and refused jobs
    /// among them; where `caps` asks, its updates of structures built for
    /// updates, in place or within the memory bound, counted, whatever is
    /// left and whatever waits, and its other bottom levels of moving
    /// things that would wait, rehydrates aside, within the memory bound or
    /// host structures' own memory, counted apart; with an estimate, the
    /// bottom levels past [`MOST_NANOS`] apart, refused; the rest wait,
    /// each kept as it is about to be held, or going now, past the share
    /// and counted, where there is no room to keep it. The builds waiting
    /// are given as [`Queue::release`] tells,
    /// the addresses top levels named unbuilt read as a frame begins where
    /// `caps` asks it. A job asked for an address replaces one waiting
    /// there, and a bottom level whose call memory given back or released
    /// after it holds the address of is dropped, counted.
    pub(super) fn split(
        &mut self,
        frame: u64,
        (jobs, rehydrate): (Vec<Job>, bool),
        caps: Caps,
        ways: &mut dyn Ways,
    ) -> Split {
        if frame != self.given.frame {
            self.wanted.clear();
            if caps.wanted {
                self.wanted = ways.named_since(&mut self.seen);
                self.wanted.sort_unstable();
                self.wanted.dedup();
                let since = frame.saturating_sub(AGED);
                for held in ways.revived(&self.wanted) {
                    self.waiting.push_front((held, since, 0));
                }
            }
        }
        self.given.roll(frame);
        self.waiting.retain(|((waiting, _, _), _, _)| {
            !jobs
                .iter()
                .any(|job| job.destination == waiting.destination)
        });
        let costed = caps.nanos.is_some();
        let earlier = self.release(frame, caps, ways);
        let mut now = Vec::with_capacity(jobs.len());
        let mut refused = Vec::new();
        let asked = ways.call();
        for job in jobs {
            if held(&job) && ways.given_back(job.destination, asked) {
                self.gone += 1;
                continue;
            }
            let (nanos, refit) = ways.weigh(&job);
            if !held(&job) {
                if costed {
                    self.given.spent = self.given.spent.saturating_add(nanos);
                }
                now.push(job);
            } else if costed && nanos > MOST_NANOS {
                refused.push(job);
            } else {
                let bytes = memory_of(&job);
                let roomy = ways.room(bytes);
                if caps.updates && refit && (roomy || job.destination == job.source) {
                    self.given.take(nanos, true);
                    now.push(job);
                    continue;
                }
                if roomy && self.waiting.is_empty() && self.given.admit(&job, caps, (nanos, refit))
                {
                    now.push(job);
                    continue;
                }
                if caps.moving && !rehydrate && (roomy || ways.own_room(bytes)) && ways.moving(&job)
                {
                    self.given.take(nanos, refit);
                    self.moving += 1;
                    now.push(job);
                    continue;
                }
                let kept = match ways.keep(&job) {
                    Keeping::Frozen(kept) => Some(kept),
                    Keeping::Plain if roomy => None,
                    Keeping::NoRoom | Keeping::Plain => {
                        if roomy {
                            frozen::went_past();
                        } else {
                            self.memory[2] += 1;
                        }
                        self.given.spent = self.given.spent.saturating_add(nanos);
                        now.push(job);
                        continue;
                    }
                };
                if !roomy {
                    self.memory[0] += 1;
                }
                self.held += 1;
                self.waiting
                    .push_back(((job, rehydrate, kept), frame, asked));
            }
        }
        (earlier, now, refused)
    }

    /// The builds waiting that fit what `caps` leaves of the frame `frame`,
    /// weighed in the `ways` given: first, oldest first, those that go
    /// first ([`Queue::first_for`]), then the rest, oldest first; none past
    /// the first that does not fit. A waiting build whose inputs' list is
    /// not sent yet is passed over, unless the call records on that very
    /// list, and one whose list was let go unsent is dropped, counted. One
    /// that goes first is bound, where `caps` asks, by host structures' own
    /// memory alone, counted where the card's use would have held it: the
    /// card stays past its target for good once the game's textures fill
    /// it, and the builds the game names then would never go. One whose
    /// address memory given back or released after its call holds is
    /// dropped as it would be given, counted.
    fn release(&mut self, frame: u64, caps: Caps, ways: &dyn Ways) -> Vec<Held> {
        let list = ways.list();
        let mut earlier = Vec::new();
        for first in [true, false] {
            let mut place = 0;
            while let Some(((job, _, kept), since, asked)) = self.waiting.get(place) {
                let why = self.first_for(job.destination, frame.saturating_sub(*since), caps);
                if why.is_some() != first {
                    place += 1;
                    continue;
                }
                match kept
                    .as_ref()
                    .map_or(Usable::Yes, |kept| kept.usable_on(list))
                {
                    Usable::NotYet => {
                        place += 1;
                        continue;
                    }
                    Usable::Never => {
                        frozen::dropped();
                        self.waiting.remove(place);
                        continue;
                    }
                    Usable::Yes => {}
                }
                if ways.given_back(job.destination, *asked) {
                    self.waiting.remove(place);
                    self.gone += 1;
                    continue;
                }
                let bytes = memory_of(job);
                let past = !ways.room(bytes);
                if past && !(first && caps.named && ways.own_room(bytes)) {
                    self.memory[1] += 1;
                    return earlier;
                }
                if !self.given.admit(job, caps, ways.weigh(job)) {
                    return earlier;
                }
                if past {
                    self.memory[3] += 1;
                }
                if let Some(why) = why {
                    self.first[why] += 1;
                }
                earlier.extend(self.waiting.remove(place).map(|(held, _, _)| held));
            }
        }
        earlier
    }

    /// Whether the build waiting at `destination` for `waited` frames goes
    /// before the others, as `caps` asks: as top levels named it and found
    /// none there since the last frame, 0, or as it waited [`AGED`] frames
    /// or more, 1, so none waits for ever behind those wanted; none for
    /// neither.
    fn first_for(&self, destination: u64, waited: u64, caps: Caps) -> Option<usize> {
        if !caps.wanted {
            None
        } else if self.wanted.binary_search(&destination).is_ok() {
            Some(0)
        } else {
            (waited >= AGED).then_some(1)
        }
    }

    /// Takes out the build waiting at `destination`, to be given at once on
    /// the list numbered `list`: where its inputs' list is another not sent
    /// yet, without them, made ready from the title's memory as recorded;
    /// none, the build dropped and counted, where that list was let go
    /// unsent, or where `gone` says memory given back after the call
    /// numbered as the one that asked it holds its address.
    pub(super) fn take(
        &mut self,
        (destination, list): (u64, u64),
        gone: impl FnOnce(u64) -> bool,
    ) -> Option<Held> {
        let place = self
            .waiting
            .iter()
            .position(|((job, _, _), _, _)| job.destination == destination)?;
        let ((job, rehydrate, kept), _, asked) = self.waiting.remove(place)?;
        if gone(asked) {
            self.gone += 1;
            return None;
        }
        match kept
            .as_ref()
            .map_or(Usable::Yes, |kept| kept.usable_on(list))
        {
            Usable::Yes => Some((job, rehydrate, kept)),
            Usable::NotYet => Some((job, rehydrate, None)),
            Usable::Never => {
                frozen::dropped();
                None
            }
        }
    }

    /// Drops the builds waiting at addresses from `start` up to `end`, the
    /// memory the title gave back; how many.
    pub(super) fn forget(&mut self, start: u64, end: u64) -> usize {
        self.forget_before(start, end, u64::MAX)
    }

    /// Drops the builds waiting at addresses from `start` up to `end` that
    /// calls numbered before `number` asked, memory the title gave back or
    /// released; how many.
    pub(super) fn forget_before(&mut self, start: u64, end: u64, number: u64) -> usize {
        let before = self.waiting.len();
        self.waiting.retain(|((job, _, _), _, asked)| {
            job.destination < start || job.destination >= end || *asked >= number
        });
        before - self.waiting.len()
    }

    /// Whether a build waits at an address from `start` up to `end`.
    pub(super) fn waits_within(&self, start: u64, end: u64) -> bool {
        self.waiting
            .iter()
            .any(|((job, _, _), _, _)| (start..end).contains(&job.destination))
    }

    /// The builds waiting now, those held since the start, and those given
    /// first since the start as top levels wanted them and as they waited
    /// long.
    pub(super) fn figures(&self) -> (usize, u64, [u64; 2]) {
        (self.waiting.len(), self.held, self.first)
    }

    /// The bottom levels dropped since the start as memory given back or
    /// released after the call that asked them holds their address.
    pub(super) const fn gone(&self) -> u64 {
        self.gone
    }

    /// Moving things' bottom levels given at their call since the start
    /// where they would have waited.
    pub(super) const fn moving(&self) -> u64 {
        self.moving
    }
    /// What a call asking `jobs` gives the card with `RAVANA_RT_AT_CALL` on,
    /// weighed in the `ways` given: every job at once, nothing held for a
    /// later frame and nothing counted against the frame's share. A bottom
    /// level is dropped, counted as gone, where memory given back or
    /// released after its call holds its address, and with the cost budget,
    /// `costed`, one estimated past [`MOST_NANOS`] goes apart, to be
    /// refused.
    pub(super) fn at_call(
        &mut self,
        jobs: Vec<Job>,
        costed: bool,
        ways: &dyn Ways,
    ) -> (Vec<Job>, Vec<Job>) {
        let asked = ways.call();
        let mut now = Vec::with_capacity(jobs.len());
        let mut refused = Vec::new();
        for job in jobs {
            if held(&job) && ways.given_back(job.destination, asked) {
                self.gone += 1;
            } else if costed && held(&job) && ways.weigh(&job).0 > MOST_NANOS {
                refused.push(job);
            } else {
                now.push(job);
            }
        }
        (now, refused)
    }
}

/// The run's queue.
static QUEUE: Mutex<Queue> = Mutex::new(Queue::new());

/// What a call asking `jobs`, rehydrates when `rehydrate`, gives the card
/// this frame, weighed and kept in the `ways` given, as [`Queue::split`]
/// tells; every job where the switch asks for all.
pub(super) fn split((jobs, rehydrate): (Vec<Job>, bool), ways: &mut dyn Ways) -> Split {
    let Some(caps) = caps() else {
        return (Vec::new(), jobs, Vec::new());
    };
    QUEUE.lock().unwrap_or_else(PoisonError::into_inner).split(
        crate::frames_begun(),
        (jobs, rehydrate),
        caps,
        ways,
    )
}

/// What a call asking `jobs` gives the card with `RAVANA_RT_AT_CALL` on,
/// as [`Queue::at_call`] tells, the cost budget as its switch says.
pub(super) fn at_call(jobs: Vec<Job>, ways: &dyn Ways) -> (Vec<Job>, Vec<Job>) {
    QUEUE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .at_call(jobs, costed(), ways)
}

/// The estimate of `job`'s card time, an update where `refit`, times the
/// ratio the card's measured time taught (`timing`), and `refit`.
pub(super) fn weighed(job: &Job, refit: bool) -> (u64, bool) {
    (timing::learnt(cost::of_job(job, refit)), refit)
}

/// Takes out the build waiting at `destination`, to be given at once on
/// the list numbered `list` for the title's call numbered `call`, as
/// [`Queue::take`] tells: none, dropped, where memory given back or
/// released after the call that asked it and before `call` holds its
/// address (`order`).
pub(super) fn take(destination: u64, list: u64, call: u64) -> Option<Held> {
    QUEUE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take((destination, list), |asked| {
            order::given_back_after(destination, asked, call)
        })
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

/// Drops the builds waiting in memory from `start` up to `end` that calls
/// numbered before `number` asked, counted.
pub(super) fn forget_before(start: u64, end: u64, number: u64) {
    let mut queue = QUEUE.lock().unwrap_or_else(PoisonError::into_inner);
    let dropped = queue.forget_before(start, end, number);
    queue.gone += u64::try_from(dropped).unwrap_or(0);
}

/// The bottom levels dropped since the start as memory given back or
/// released after the call that asked them holds their address.
pub(super) fn gone() -> u64 {
    QUEUE.lock().unwrap_or_else(PoisonError::into_inner).gone()
}

/// Moving things' bottom levels given at their call since the start where
/// they would have waited.
pub(super) fn moving() -> u64 {
    QUEUE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .moving()
}

/// Whether a build waits in memory from `start` up to `end`.
pub(super) fn waits_within(start: u64, end: u64) -> bool {
    QUEUE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .waits_within(start, end)
}

/// Since the start: bottom levels held as their memory would pass its
/// bound, frames whose waiting builds stayed for it, bottom levels that
/// went past it at their call as their inputs could not be kept, and
/// waiting ones given past the card's target as top levels named them or
/// as they waited long.
pub(super) fn memory_figures() -> [u64; 4] {
    QUEUE.lock().unwrap_or_else(PoisonError::into_inner).memory
}

/// The bytes of card memory a bottom level of `job` is reckoned to take
/// once built: 128 a triangle, its structure and its copy of triangles,
/// and 64 KiB; none for another job.
pub(super) fn memory_of(job: &Job) -> u64 {
    let Ok(Inputs::Bottom(geometries)) = &job.inputs else {
        return 0;
    };
    let triangles: u64 = geometries
        .iter()
        .map(|triangles| {
            let indexed = triangles.index_format != 0;
            u64::from(if indexed {
                triangles.indices
            } else {
                triangles.vertices
            }) / 3
        })
        .sum();
    triangles * 128 + (64 << 10)
}

/// The builds waiting now, those held since the start, and those given
/// first since the start as top levels wanted them and as they waited
/// long.
pub(super) fn figures() -> (usize, u64, [u64; 2]) {
    QUEUE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .figures()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::{Caps, FRAME_NANOS, Held, Keeping, MOST_NANOS, Queue, input_bytes};
    use crate::structures::frozen::{Frozen, Snapshot, Witness};
    use crate::structures::{Inputs, Instances, Job, Ready, Refusal, Triangles, UPDATE};

    /// A call's ways for the tests: each job weighed by `weigh`, kept by
    /// `keep`, on the list numbered `list` for the call numbered `call`,
    /// top levels having named `named` unbuilt, memory given back holding
    /// the addresses `gone` tells.
    struct Calls<'a> {
        /// Each job's estimate and whether it runs as an update.
        weigh: fn(&Job) -> (u64, bool),
        /// What a job about to be held is kept as.
        keep: Box<dyn FnMut(&Job) -> Keeping + 'a>,
        /// The list.
        list: u64,
        /// The addresses top levels named and found no structure at.
        named: Vec<u64>,
        /// Whether host structures' memory has room.
        room: bool,
        /// Whether host structures' own share of the card's target has
        /// room.
        own: bool,
        /// The number of the call recorded.
        call: u64,
        /// Each address memory given back holds, with the give-back's
        /// number.
        gone: Vec<(u64, u64)>,
        /// The addresses where a moving thing's bottom level stands.
        moving: Vec<u64>,
    }

    impl super::Ways for Calls<'_> {
        fn weigh(&self, job: &Job) -> (u64, bool) {
            (self.weigh)(job)
        }

        fn keep(&mut self, job: &Job) -> Keeping {
            (self.keep)(job)
        }

        fn list(&self) -> u64 {
            self.list
        }

        fn call(&self) -> u64 {
            self.call
        }

        fn given_back(&self, at: u64, asked: u64) -> bool {
            self.gone
                .iter()
                .any(|&(address, number)| address == at && number > asked)
        }

        fn named_since(&self, seen: &mut u32) -> Vec<u64> {
            *seen = seen.wrapping_add(1);
            self.named.clone()
        }

        fn room(&self, _: u64) -> bool {
            self.room
        }

        fn own_room(&self, _: u64) -> bool {
            self.own
        }

        fn moving(&self, job: &Job) -> bool {
            self.moving.contains(&job.destination)
        }

        fn revived(&self, _: &[u64]) -> Vec<Held> {
            Vec::new()
        }
    }

    /// Ways weighing each job by `weigh` and keeping nothing, on list 1,
    /// top levels having named nothing unbuilt, no moving thing standing.
    fn plainly(weigh: fn(&Job) -> (u64, bool)) -> Calls<'static> {
        Calls {
            weigh,
            keep: Box::new(|_| Keeping::Plain),
            list: 1,
            named: Vec::new(),
            room: true,
            own: true,
            call: 0,
            gone: Vec::new(),
            moving: Vec::new(),
        }
    }

    /// Ways weighing each job as [`flagged`] does and keeping each job
    /// about to be held in a snapshot copied on list `list`, its witness
    /// put in `witnesses`.
    fn freezing(witnesses: &mut Vec<Witness>, list: u64) -> Calls<'_> {
        Calls {
            weigh: flagged,
            keep: Box::new(move |_| {
                let (snapshot, witness) = Snapshot::written(Vec::new(), list);
                witnesses.push(witness);
                Keeping::Frozen(Frozen {
                    snapshot: Arc::new(snapshot),
                    made: Ready::default(),
                })
            }),
            list,
            named: Vec::new(),
            room: true,
            own: true,
            call: 0,
            gone: Vec::new(),
            moving: Vec::new(),
        }
    }

    /// The addresses of `held` and whether each kept its inputs.
    fn kept(held: &[Held]) -> Vec<(u64, bool)> {
        held.iter()
            .map(|(job, _, frozen)| (job.destination, frozen.is_some()))
            .collect()
    }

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

    /// Two builds and one update a frame, room for any bytes, updates and
    /// moving things waiting as builds do.
    const CAPS: Caps = Caps {
        builds: 2,
        bytes: 1 << 20,
        refits: 1,
        nanos: None,
        wanted: true,
        updates: false,
        named: true,
        moving: false,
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
        let ways = &mut plainly(flagged);
        let (earlier, now, _) = queue.split(1, (jobs, true), CAPS, ways);
        assert_eq!(earlier.len(), 0);
        assert_eq!(at(&now), [0x10, 0x20, 0x40, 0x60]);
        assert_eq!(queue.figures(), (2, 2, [0, 0]));
        let (earlier, now, _) = queue.split(1, (vec![bottom(0x70, 3, false)], false), CAPS, ways);
        assert!(earlier.is_empty() && now.is_empty());
        let (earlier, now, _) = queue.split(2, (vec![bottom(0x80, 3, false)], false), CAPS, ways);
        let earlier: Vec<(u64, bool)> = earlier
            .into_iter()
            .map(|(job, rehydrate, _)| (job.destination, rehydrate))
            .collect();
        assert_eq!(earlier, [(0x30, true), (0x50, true), (0x70, false)]);
        assert_eq!(now.len(), 0);
        assert_eq!(queue.figures(), (1, 4, [0, 0]));
    }

    /// By the counts, a frame's first build is given whatever its bytes,
    /// so none waits for ever; past it the bytes cap holds.
    #[test]
    fn the_first_build_of_a_frame_always_goes() {
        let mut queue = Queue::new();
        let caps = Caps { bytes: 64, ..CAPS };
        let jobs = vec![bottom(0x10, 300, false), bottom(0x20, 3, false)];
        let (_, now, _) = queue.split(5, (jobs, false), caps, &mut plainly(flagged));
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
        let (earlier, now, refused) = queue.split(1, (jobs, false), COSTED, &mut plainly(flagged));
        assert!(earlier.is_empty() && refused.is_empty());
        assert_eq!(at(&now), [0x10, 0x20, 0x30, 0x40]);
        assert_eq!(queue.figures(), (2, 2, [0, 0]));
        let updates = || (1..=4).map(|at| bottom(at * 0x100, big, true)).collect();
        let (_, now, _) = Queue::new().split(1, (updates(), false), COSTED, &mut plainly(flagged));
        assert_eq!(now.len(), 4);
        let as_builds: fn(&Job) -> (u64, bool) =
            |job| (crate::structures::cost::of_job(job, false), false);
        let (_, now, _) =
            Queue::new().split(1, (updates(), false), COSTED, &mut plainly(as_builds));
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
        let ways = &mut plainly(flagged);
        let (_, now, refused) = queue.split(1, (jobs, false), COSTED, ways);
        assert_eq!(at(&now), [0x10, 0x20]);
        assert_eq!(at(&refused), [0x40]);
        assert_eq!(queue.figures().0, 1);
        let (earlier, now, _) =
            queue.split(1, (vec![bottom(0x50, great, false)], false), COSTED, ways);
        assert!(earlier.is_empty() && now.is_empty());
        let (earlier, _, _) = queue.split(2, (Vec::new(), false), COSTED, ways);
        assert_eq!(kept(&earlier), [(0x30, false)]);
        let (earlier, _, _) = queue.split(3, (Vec::new(), false), COSTED, ways);
        assert_eq!(kept(&earlier), [(0x50, false)]);
        assert_eq!(queue.figures().0, 0);
    }

    /// With `RAVANA_RT_AT_CALL` on every job of a call goes at once,
    /// however much of the frame's share it takes and whatever room is
    /// left, and nothing waits; a bottom level whose address memory given
    /// back after its call holds is dropped, counted as gone; with the cost
    /// budget one estimated past what the card may run at once goes apart
    /// to be refused, and without it that one goes too.
    #[test]
    fn jobs_at_their_call_all_go_at_once() {
        let great = 3 * 1_000_000;
        let greater = 3 * u32::try_from(MOST_NANOS / 20).unwrap_or(u32::MAX);
        let jobs = || {
            vec![
                top(0x10, 10),
                bottom(0x20, great, false),
                bottom(0x30, great, true),
                bottom(0x40, greater, false),
                bottom(0x50, 3, false),
                bottom(0x60, 3, false),
            ]
        };
        let mut ways = plainly(flagged);
        ways.room = false;
        ways.own = false;
        ways.call = 5;
        ways.gone = vec![(0x50, 6), (0x60, 4)];
        let mut queue = Queue::new();
        let (now, refused) = queue.at_call(jobs(), true, &ways);
        assert_eq!(at(&now), [0x10, 0x20, 0x30, 0x60]);
        assert_eq!(at(&refused), [0x40]);
        assert_eq!((queue.figures(), queue.gone()), ((0, 0, [0, 0]), 1));
        let (now, refused) = queue.at_call(jobs(), false, &ways);
        assert_eq!(at(&now), [0x10, 0x20, 0x30, 0x40, 0x60]);
        assert_eq!(at(&refused), Vec::<u64>::new());
        assert_eq!(queue.gone(), 2);
        assert_eq!(queue.given, Queue::new().given);
    }

    /// A build asked again for an address replaces the one waiting there;
    /// a copy takes out the one it copies; memory given back takes those
    /// in it; the builds left are found waiting in the memory they lie in
    /// and none elsewhere.
    #[test]
    fn waiting_builds_are_replaced_taken_and_forgotten() {
        let mut queue = Queue::new();
        let ways = &mut plainly(flagged);
        let jobs = (1..=6).map(|at| bottom(at * 0x10, 3, false)).collect();
        let (_, now, _) = queue.split(1, (jobs, false), CAPS, ways);
        assert_eq!(at(&now), [0x10, 0x20]);
        assert_eq!(queue.figures().0, 4);
        let (_, now, _) = queue.split(1, (vec![bottom(0x30, 6, false)], false), CAPS, ways);
        assert_eq!(now.len(), 0);
        assert_eq!(queue.figures().0, 4);
        let taken = queue
            .take((0x40, 1), |_| false)
            .map(|(job, _, _)| job.destination);
        assert_eq!(taken, Some(0x40));
        assert!(queue.take((0x40, 1), |_| false).is_none());
        assert_eq!(queue.forget(0x50, 0x60), 1);
        assert_eq!(queue.figures().0, 2);
        let found = [(0x30, 0x31), (0x31, 0x60), (0x60, 0x61), (0x40, 0x60)]
            .map(|(start, end)| queue.waits_within(start, end));
        assert_eq!(found, [true, false, true, false]);
    }

    /// A bottom level whose address memory given back after its call
    /// holds is dropped, counted: as its call is applied, as a later call
    /// reaches it waiting, and as a copy called after the give-back would
    /// take it; one a call after the give-back asked waits and goes, and a
    /// copy takes one where it may.
    #[test]
    fn builds_asked_before_memory_given_back_are_dropped() {
        let mut queue = Queue::new();
        let mut asked = Calls {
            call: 5,
            ..plainly(flagged)
        };
        let jobs = (1..=5).map(|at| bottom(at * 0x10, 3, false)).collect();
        let (_, now, _) = queue.split(1, (jobs, false), CAPS, &mut asked);
        assert_eq!(at(&now), [0x10, 0x20]);
        asked.gone = vec![(0x60, 6), (0x30, 6), (0x40, 4)];
        let (_, now, _) = queue.split(1, (vec![bottom(0x60, 3, false)], false), CAPS, &mut asked);
        assert_eq!(now.len(), 0);
        assert_eq!((queue.figures().0, queue.gone()), (2, 2));
        let (earlier, _, _) = queue.split(2, (Vec::new(), false), CAPS, &mut asked);
        assert_eq!(kept(&earlier), [(0x40, false), (0x50, false)]);
        assert_eq!((queue.figures().0, queue.gone()), (0, 2));
        asked.call = 7;
        let jobs = [0x60, 0x70, 0x80].map(|at| bottom(at, 3, false)).to_vec();
        let (_, now, _) = queue.split(2, (jobs, false), CAPS, &mut asked);
        assert_eq!(now.len(), 0);
        assert!(queue.take((0x70, 1), |asked| asked == 7).is_none());
        let taken = queue.take((0x80, 1), |_| false);
        assert_eq!(taken.map(|(job, _, _)| job.destination), Some(0x80));
        assert_eq!((queue.figures().0, queue.gone()), (1, 3));
        assert!(queue.waits_within(0x60, 0x61));
    }

    /// A build held keeps its inputs where they are kept: it waits until
    /// the list that copied them is sent, passed over meanwhile by a call
    /// on another list but given to one on that list, and is dropped where
    /// the list is let go unsent; a build with no room to keep its inputs
    /// goes at its call past the frame's share instead, counted.
    #[test]
    fn held_builds_wait_for_the_list_that_kept_their_inputs() {
        let mut queue = Queue::new();
        let mut witnesses = Vec::new();
        let jobs = (1..=4).map(|at| bottom(at * 0x10, 3, false)).collect();
        let (_, now, _) = queue.split(1, (jobs, false), CAPS, &mut freezing(&mut witnesses, 7));
        assert_eq!(at(&now), [0x10, 0x20]);
        assert_eq!((queue.figures().0, witnesses.len()), (2, 2));
        let (earlier, _, _) = queue.split(2, (Vec::new(), false), CAPS, &mut plainly(flagged));
        assert_eq!(earlier.len(), 0);
        let (earlier, _, _) = queue.split(
            2,
            (Vec::new(), false),
            CAPS,
            &mut freezing(&mut Vec::new(), 7),
        );
        assert_eq!(kept(&earlier), [(0x30, true), (0x40, true)]);
        let jobs = (5..=7).map(|at| bottom(at * 0x10, 3, false)).collect();
        let mut later = Vec::new();
        let (_, now, _) = queue.split(3, (jobs, false), CAPS, &mut freezing(&mut later, 8));
        assert_eq!(at(&now), [0x50, 0x60]);
        let mut unsent = Vec::new();
        let jobs = vec![bottom(0x80, 3, false)];
        let (_, now, _) = queue.split(3, (jobs, false), CAPS, &mut freezing(&mut unsent, 9));
        assert_eq!(now.len(), 0);
        assert_eq!(queue.figures().0, 2);
        drop(unsent);
        let (earlier, _, _) = queue.split(4, (Vec::new(), false), CAPS, &mut plainly(flagged));
        assert_eq!(earlier.len(), 0);
        assert_eq!(queue.figures().0, 1);
        later.iter().for_each(Witness::sent);
        let (earlier, _, _) = queue.split(4, (Vec::new(), false), CAPS, &mut plainly(flagged));
        assert_eq!(kept(&earlier), [(0x70, true)]);
        let mut full = plainly(flagged);
        full.keep = Box::new(|_| Keeping::NoRoom);
        let great = 3 * 1_000_000;
        let jobs = vec![
            bottom(0x90, great, false),
            bottom(0xA0, great, false),
            bottom(0xB0, 3, false),
        ];
        let ([_, before, _], _) = crate::structures::frozen::figures();
        let (_, now, _) = queue.split(5, (jobs, false), COSTED, &mut full);
        let ([_, after, _], _) = crate::structures::frozen::figures();
        assert_eq!(at(&now), [0x90, 0xA0, 0xB0]);
        assert_eq!(queue.figures().0, 0);
        assert!(after >= before + 2);
    }

    /// A build taken for a copy keeps its inputs on their own list or once
    /// that list is sent, is made ready from the title's memory where that
    /// list is another not sent yet, and is dropped where it was let go
    /// unsent.
    #[test]
    fn a_held_build_taken_keeps_its_inputs_where_it_may() {
        let mut queue = Queue::new();
        let mut witnesses = Vec::new();
        let jobs = (1..=5).map(|at| bottom(at * 0x10, 3, false)).collect();
        let (_, now, _) = queue.split(1, (jobs, false), CAPS, &mut freezing(&mut witnesses, 7));
        assert_eq!(at(&now), [0x10, 0x20]);
        let taken =
            |held: Option<Held>| held.map(|(job, _, frozen)| (job.destination, frozen.is_some()));
        assert_eq!(taken(queue.take((0x30, 7), |_| false)), Some((0x30, true)));
        assert_eq!(taken(queue.take((0x40, 8), |_| false)), Some((0x40, false)));
        witnesses.clear();
        assert_eq!(taken(queue.take((0x50, 8), |_| false)), None);
        assert_eq!(queue.figures().0, 0);
    }

    /// Builds at addresses top levels named and found unbuilt go first,
    /// oldest first among them, and so do those waiting 30 frames or more,
    /// so none waits for ever behind them; the rest go oldest first. With
    /// the switch off all go oldest first.
    #[test]
    fn builds_top_levels_want_go_first() {
        let waiting = || {
            let mut queue = Queue::new();
            let jobs = (1..=5).map(|at| bottom(at * 0x10, 3, false)).collect();
            queue.split(1, (jobs, false), CAPS, &mut plainly(flagged));
            let jobs = vec![bottom(0x60, 3, false), bottom(0x70, 3, false)];
            let (earlier, now, _) = queue.split(2, (jobs, false), CAPS, &mut plainly(flagged));
            assert_eq!(
                (kept(&earlier), now.len()),
                (vec![(0x30, false), (0x40, false)], 0)
            );
            queue
        };
        let unbuilt = |named: Vec<u64>| Calls {
            named,
            ..plainly(flagged)
        };
        let mut queue = waiting();
        let (earlier, _, _) = queue.split(
            30,
            (Vec::new(), false),
            CAPS,
            &mut unbuilt(vec![0x70, 0x9999]),
        );
        assert_eq!(kept(&earlier), [(0x70, false), (0x50, false)]);
        assert_eq!(queue.figures().2, [1, 0]);
        let mut queue = waiting();
        let (earlier, _, _) = queue.split(31, (Vec::new(), false), CAPS, &mut unbuilt(vec![0x70]));
        assert_eq!(kept(&earlier), [(0x50, false), (0x70, false)]);
        assert_eq!(queue.figures().2, [1, 1]);
        let mut queue = waiting();
        let plain = Caps {
            wanted: false,
            ..CAPS
        };
        let (earlier, _, _) = queue.split(30, (Vec::new(), false), plain, &mut unbuilt(vec![0x70]));
        assert_eq!(kept(&earlier), [(0x50, false), (0x60, false)]);
        assert_eq!(queue.figures().2, [0, 0]);
    }

    /// With no room left under the memory bound a bottom level whose inputs
    /// are kept waits whatever the frame's share, counted, and waiting
    /// builds stay, counted, until there is room again; one whose inputs
    /// cannot be kept goes at its call past the bound, counted, as a build
    /// from inputs written again would stand wrong; top levels go as ever.
    #[test]
    fn builds_past_the_memory_bound_wait() {
        let mut queue = Queue::new();
        let mut witnesses = Vec::new();
        let mut full = Calls {
            room: false,
            ..freezing(&mut witnesses, 1)
        };
        let jobs = vec![bottom(0x10, 3, false), top(0x20, 4), bottom(0x30, 3, false)];
        let (_, now, _) = queue.split(1, (jobs, false), CAPS, &mut full);
        assert_eq!(at(&now), [0x20]);
        assert_eq!((queue.figures().0, queue.memory), (2, [2, 0, 0, 0]));
        let (earlier, _, _) = queue.split(2, (Vec::new(), false), CAPS, &mut full);
        assert_eq!(earlier.len(), 0);
        assert_eq!(queue.memory, [2, 1, 0, 0]);
        let (earlier, _, _) = queue.split(3, (Vec::new(), false), CAPS, &mut plainly(flagged));
        assert_eq!(kept(&earlier), [(0x10, true), (0x30, true)]);
        assert_eq!(queue.figures().0, 0);
        let mut unkept = Calls {
            room: false,
            ..plainly(flagged)
        };
        unkept.keep = Box::new(|_| Keeping::NoRoom);
        let (_, now, _) = queue.split(4, (vec![bottom(0x40, 3, false)], false), CAPS, &mut unkept);
        assert_eq!(at(&now), [0x40]);
        assert_eq!(queue.memory, [2, 1, 1, 0]);
    }

    /// With the card past its target and host structures' own memory with
    /// room, a waiting bottom level top levels named unbuilt goes, counted,
    /// and so do those waiting 30 frames; the rest wait. With no room left
    /// in that own memory, or with `RAVANA_RT_NAMED_PAST_TARGET=0`, all
    /// wait, as before.
    #[test]
    fn builds_top_levels_name_go_past_the_cards_target() {
        let given = |frame: u64, (own, named): (bool, Vec<u64>), caps: Caps| {
            let mut queue = Queue::new();
            let mut witnesses = Vec::new();
            let mut over = Calls {
                room: false,
                own,
                ..freezing(&mut witnesses, 1)
            };
            let jobs = vec![bottom(0x10, 3, false), bottom(0x30, 3, false)];
            queue.split(1, (jobs, false), caps, &mut over);
            over.named = named;
            let (earlier, _, _) = queue.split(frame, (Vec::new(), false), caps, &mut over);
            (kept(&earlier), queue.figures().0, queue.memory[3])
        };
        assert_eq!(
            given(2, (true, vec![0x30]), CAPS),
            (vec![(0x30, true)], 1, 1)
        );
        assert_eq!(
            given(31, (true, Vec::new()), CAPS),
            (vec![(0x10, true), (0x30, true)], 0, 2)
        );
        assert_eq!(given(2, (false, vec![0x30]), CAPS), (Vec::new(), 2, 0));
        let held = Caps {
            named: false,
            ..CAPS
        };
        assert_eq!(given(2, (true, vec![0x30]), held), (Vec::new(), 2, 0));
        assert_eq!(given(31, (true, Vec::new()), held), (Vec::new(), 2, 0));
    }

    /// Where the caps ask, an update of a structure built for updates goes
    /// at its call behind builds waiting and past the frame's estimate,
    /// counted against it, and past the counts; in place it goes with no
    /// room under the memory bound, out of place it waits there, its
    /// inputs kept; one that runs as a build waits as builds do. Without
    /// it an update waits behind the builds as a build does.
    #[test]
    fn updates_go_at_their_call() {
        let at_call = Caps {
            updates: true,
            ..COSTED
        };
        let big = 90_000 * 3;
        let jobs = || {
            vec![
                bottom(0x10, big, false),
                bottom(0x20, big, false),
                bottom(0x30, big, false),
                bottom(0x40, big, false),
                bottom(0x50, big, true),
                bottom(0x60, 3, false),
                bottom(0x70, 3, true),
            ]
        };
        let mut queue = Queue::new();
        let (_, now, _) = queue.split(1, (jobs(), false), at_call, &mut plainly(flagged));
        assert_eq!(at(&now), [0x10, 0x20, 0x30, 0x50, 0x70]);
        assert_eq!(queue.figures(), (2, 2, [0, 0]));
        let (_, now, _) = queue.split(
            1,
            (vec![bottom(0x80, 3, false)], false),
            at_call,
            &mut plainly(flagged),
        );
        assert_eq!(now.len(), 0);
        let mut queue = Queue::new();
        let (_, now, _) = queue.split(1, (jobs(), false), COSTED, &mut plainly(flagged));
        assert_eq!(at(&now), [0x10, 0x20, 0x30]);
        assert_eq!(queue.figures().0, 4);
        let counted = Caps {
            updates: true,
            ..CAPS
        };
        let updates = vec![
            bottom(0x10, 3, true),
            bottom(0x20, 3, true),
            bottom(0x30, 3, true),
        ];
        let (_, now, _) = Queue::new().split(1, (updates, false), counted, &mut plainly(flagged));
        assert_eq!(at(&now), [0x10, 0x20, 0x30]);
        let mut witnesses = Vec::new();
        let mut full = Calls {
            room: false,
            ..freezing(&mut witnesses, 1)
        };
        let moved = Job {
            source: 0x90,
            ..bottom(0xA0, 3, true)
        };
        let mut queue = Queue::new();
        let (_, now, _) = queue.split(
            1,
            (vec![bottom(0xB0, 3, true), moved], false),
            at_call,
            &mut full,
        );
        assert_eq!(at(&now), [0xB0]);
        assert_eq!((queue.figures().0, queue.memory[0]), (1, 1));
        let as_builds: fn(&Job) -> (u64, bool) =
            |job| (crate::structures::cost::of_job(job, false), false);
        let mut queue = Queue::new();
        let (_, now, _) = queue.split(1, (jobs(), false), at_call, &mut plainly(as_builds));
        assert_eq!(at(&now), [0x10, 0x20, 0x30]);
        assert_eq!(queue.figures().0, 4);
    }

    /// Where the caps ask, a moving thing's bottom level that would wait,
    /// behind a waiting build or past the memory bound, goes at its call,
    /// counted, within the bound or host structures' own memory; a
    /// rehydrate of one waits, as does any other build, and one with no
    /// room in that own memory. Without the caps' word it waits as before.
    #[test]
    fn moving_things_go_at_their_call() {
        let big = 90_000 * 3;
        let moving = Caps {
            updates: true,
            moving: true,
            ..COSTED
        };
        let mut queue = Queue::new();
        let mut witnesses = Vec::new();
        let mut ways = Calls {
            moving: vec![0x50, 0x70, 0x80, 0x90],
            ..freezing(&mut witnesses, 1)
        };
        let filling = (1..=4).map(|at| bottom(at * 0x10, big, false)).collect();
        let (_, now, _) = queue.split(1, (filling, false), moving, &mut ways);
        assert_eq!(at(&now), [0x10, 0x20, 0x30]);
        assert_eq!(queue.figures().0, 1);
        let asked = vec![bottom(0x50, 3, false), bottom(0x60, 3, false)];
        let (_, now, _) = queue.split(1, (asked, false), moving, &mut ways);
        assert_eq!(at(&now), [0x50]);
        assert_eq!((queue.figures().0, queue.moving()), (2, 1));
        let (_, now, _) = queue.split(1, (vec![bottom(0x50, 3, false)], true), moving, &mut ways);
        assert_eq!(now.len(), 0);
        ways.room = false;
        ways.own = false;
        let (_, now, _) = queue.split(1, (vec![bottom(0x70, 3, false)], false), moving, &mut ways);
        assert_eq!(now.len(), 0);
        ways.own = true;
        let moved = Job {
            source: 0x88,
            ..bottom(0x80, 3, true)
        };
        let (_, now, _) = queue.split(1, (vec![moved], false), moving, &mut ways);
        assert_eq!(at(&now), [0x80]);
        assert_eq!(queue.moving(), 2);
        let held = Caps {
            moving: false,
            ..moving
        };
        let (_, now, _) = queue.split(1, (vec![bottom(0x90, 3, false)], false), held, &mut ways);
        assert_eq!(now.len(), 0);
        assert_eq!((queue.figures().0, queue.moving()), (5, 2));
    }
}
