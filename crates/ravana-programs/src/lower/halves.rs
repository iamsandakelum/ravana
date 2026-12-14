//! Console waves of 64 lanes on a host whose waves have 32: each console
//! wave runs as two host waves, its halves. The form decision takes two
//! host waves when nothing ties the halves, or when every LDS access whose
//! order matters sits in a block every lane runs or the halves can meet
//! around the regions of blocks that do not; otherwise the program keeps
//! waves of 64 lanes. A host need not give a host wave consecutive thread
//! ids, so the host waves claim console thread numbers 32 at a time from a
//! counter the group shares, and a program reading other lanes has its
//! thread ids taken from them; so do the host waves of a program in waves
//! of 32 lanes reading other lanes whose group has more than 32 threads,
//! which runs outside halves. Where the halves exchange, each host wave
//! gives a value the same in its lanes, both store it in their console
//! wave's pair of shared dwords, the group meets, both read the pair, and
//! the group meets again so the pair can be used anew. Where the console
//! waves of a group take wave-wide branches each its own way, each console
//! wave's halves meet on their own, on a counter of their console wave,
//! and exchange through two buffers of four dwords taken in turn, one
//! meeting an exchange. Where a console wave alone in its group adds to or
//! subtracts from two or more counters in LDS for the places their old
//! values give, its halves take turns at each, the lower half first: two
//! host waves racing reach two counters in different orders, so one lane
//! would get places of different ranks, where the console's wave reaches
//! every counter in one order.

use std::collections::BTreeSet;

use super::attempt::Attempt;
use super::lds::{SHARED_FENCE, WAIT};
use super::options::LowerSwitches;
use super::order::{ATOMICS_AS_WRITES, Atomics, MeetingPlan, meeting_plan, orders};
use super::scalar::field;
use crate::dxil::op::Operation;
use crate::dxil::{self, Atomic, Binary, Block, Predicate};
use crate::emit::binding::GIVEN_UP;
use crate::emit::program::Program as Builder;
use crate::front::ir::{Op, Program, Site};
use crate::hash::FastSet;
use crate::lanes::form::{Decision, LaneExit, LaneForm};
use crate::lanes::regions::{Regions, Variant};

/// The lanes of a console wave run as two host waves.
pub(super) const WIDE: u32 = 64;

/// The lanes of each of its halves.
pub(super) const HALF: u32 = 32;

/// The dwords of memory the host gives a thread group to share.
const SHARED_DWORDS: u32 = 8192;

/// The LDS atomics that give back what they found and count: the old
/// value each lane gets is what the lanes before it added.
const COUNTERS: [&str; 2] = ["ds_add_rtn_u32", "ds_sub_rtn_u32"];

/// The fewest of [`COUNTERS`] in a program whose halves take turns at
/// them: one counter alone gives each lane a place of some order.
const TURNS_FROM: usize = 2;

/// What a program whose halves take turns at its LDS counters may give a
/// lane otherwise than the console where a counter lies in a block not
/// every lane runs: its halves cannot meet there, and reach it in either
/// order.
pub(super) const COUNTERS_EITHER_ORDER: &str =
    "LDS counters a console wave's halves reach in either order where not every lane runs";

/// The shared dwords each console wave's halves meeting on their own take:
/// a counter and two buffers of four.
const PAIR_DWORDS: u32 = 9;

/// The times a host wave reads its console wave's counter waiting for the
/// other half before it goes on without it.
const POLLS: u32 = 4096;

/// Why a program whose halves' shared dwords pass what the host gives a
/// group is refused.
const PAST_SHARED: &str = "LDS for the console waves' halves past 32 KiB";

/// Why a lane read where not every lane of the console wave runs is
/// refused.
const LANE_READ: &str = "a lane read where not every lane runs";

/// Why a first-lane read where not every lane of the console wave runs is
/// refused.
const FIRST_LANE: &str = "a first-lane read where not every lane runs";

/// Why a branch the whole console wave takes, where not every lane runs or
/// the halves cannot exchange, is refused.
const WIDE_BRANCH: &str = "a wave-wide branch where not every lane runs";

/// Why a lane read in local waves, without every lane read taken per host
/// wave, is refused.
const LOCAL_READ: &str = "a lane read in a half-wave";

/// Why a lane write in local waves, without every lane write taken per
/// host wave, is refused.
pub(super) const LOCAL_WRITE: &str = "a lane write in a half-wave";

/// What a compute program's first-lane read in a console wave of 64 takes
/// where its halves do not exchange: the host wave's own first lane, the
/// console wave's only where both halves hold the same value.
pub(crate) const HALF_FIRST_LANE: &str =
    "a first-lane read of a value that may differ between the halves of a console wave";

/// What a program in waves of 32 lanes reading other lanes, its group past
/// 32 threads, takes where the memory the host gives a group has no dword
/// left for the counter its host waves would claim their numbers from:
/// console thread numbers from the flat ids, right only where each host
/// wave holds a run of 32 of them starting at a multiple of 32.
pub(crate) const FLAT_NUMBERS: &str =
    "console thread numbers from flat ids, no shared dword left for their counter";

/// How a console wave of 64 lanes runs as two host waves of 32.
#[derive(Debug, Clone)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent facts about how the halves run"
)]
pub(super) struct Halves {
    /// The first of the shared dwords the halves exchange values through,
    /// two a console wave, or where they meet on their own the first of
    /// their counters; none where nothing ties them.
    pub(super) exchange: Option<u32>,
    /// Where each console wave's halves meet on their own; none where the
    /// group meets.
    pub(super) pairs: Option<Pairs>,
    /// Whether the group has at most 32 threads, so no console wave has an
    /// upper half.
    pub(super) small: bool,
    /// Whether only first-lane reads tie the halves, so one where not
    /// every lane runs takes the host wave's own first lane instead of
    /// refusing, as the program lowered before its first-lane reads tied
    /// them.
    pub(super) lone_first_lanes: bool,
    /// Whether every lane of the console wave runs each block; none where
    /// a block leaves by an address in registers.
    pub(super) every: Option<Vec<bool>>,
    /// The shared dword the host waves claim console thread numbers from.
    pub(super) counter: u32,
    /// The threads of its group.
    pub(super) group: u32,
    /// Whether the halves meet before LDS accesses: the group shares LDS
    /// and has more than 32 threads.
    pub(super) split: bool,
    /// Where they meet around the regions of blocks not every lane runs.
    pub(super) plan: Option<MeetingPlan>,
    /// Whether they take turns at the LDS counters, the lower half first:
    /// the group is one console wave whose halves share LDS, and its code
    /// holds two or more of them.
    pub(super) turns: bool,
    /// The thread's console thread number, its console lane, its console
    /// wave and its half, made in the entry block once asked for.
    pub(super) numbers: Option<Numbers>,
}

/// A thread's place among the console's threads, made in the entry block.
#[derive(Debug, Clone, Copy)]
pub(super) struct Numbers {
    /// Its console thread number.
    pub(super) thread: dxil::Value,
    /// Its lane in its console wave.
    pub(super) lane: dxil::Value,
    /// Its console wave in the group.
    pub(super) wave: dxil::Value,
    /// Its half: 0 for the lower lanes, 1 for the upper.
    pub(super) half: dxil::Value,
}

/// Where the host waves of a program in waves of 32 lanes reading other
/// lanes, outside halves, claim the bases of their console thread numbers:
/// its group has more than 32 threads, and a host need not give a host wave
/// a run of them starting at a multiple of 32.
#[derive(Debug, Clone, Copy)]
pub(super) struct WaveBases {
    /// The shared dword they claim from.
    pub(super) counter: u32,
    /// The threads of its group.
    pub(super) group: u32,
    /// The thread's console thread number, made in the entry block once
    /// asked for.
    pub(super) thread: Option<dxil::Value>,
}

/// Where the halves of each console wave of a group meet on their own: a
/// counter of each console wave, then each console wave's two buffers of
/// four dwords, the lower half's two dwords and then the upper half's.
#[derive(Debug, Clone, Copy)]
pub(super) struct Pairs {
    /// The first counter's shared dword.
    pub(super) first: u32,
    /// The console waves of the group.
    pub(super) waves: u32,
}

impl Halves {
    /// Whether every lane of the console wave runs `block`; not where that
    /// is unknown.
    pub(super) fn every_lane(&self, block: usize) -> bool {
        self.every
            .as_ref()
            .is_some_and(|every| every.get(block).copied().unwrap_or(false))
    }

    /// Whether the halves exchange values: the program reads other lanes
    /// and its group has an upper half.
    pub(super) const fn exchanging(&self) -> bool {
        self.exchange.is_some() && !self.small
    }
}

/// What the form decision weighs of a program in waves of 64 lanes.
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent facts about the program weighed"
)]
pub(super) struct Weighed<'a> {
    /// Its program form.
    pub(super) ir: &'a Program,
    /// Its lane form.
    pub(super) lanes: &'a LaneForm,
    /// The threads of its group.
    pub(super) group: u32,
    /// Whether something ties its halves: a lane count, a lane read or
    /// write, a permute, a mask read as a number, a mask held as a number,
    /// or a branch the whole wave takes.
    pub(super) crosses: bool,
    /// Whether it reads a value's first lane where no waterfall loop serves
    /// the read.
    pub(super) first_lanes: bool,
    /// Whether it reads or writes LDS.
    pub(super) shares: bool,
    /// The LDS accesses that need no meeting.
    pub(super) unordered: &'a FastSet<Site>,
    /// Whether each console wave's halves meet on their own.
    pub(super) pairs: bool,
    /// Whether a block closing a loop each lane leaves on its own counts as
    /// one not every lane runs, with or without the halves meeting on their
    /// own.
    pub(super) lane_loops: bool,
    /// Whether the group's own barriers order its LDS, the halves never
    /// meeting around it nor exchanging.
    pub(super) own_barriers: bool,
    /// Whether the last resort's forms are taken: a region the halves
    /// cannot meet around while its atomics count as reads is met around
    /// with them counted as writes alone.
    pub(super) last_resort: bool,
    /// Whether a region ends where the lanes of its branch join again.
    pub(super) bounded: bool,
    /// Whether its halves would take turns at its LDS counters where they
    /// share LDS: their switch is on and its code holds two or more.
    pub(super) counters: bool,
}

/// The form a program in waves of 64 lanes takes on a host whose waves
/// have 32, its dwords reserved in `out`: two host waves when nothing ties
/// the halves and its LDS is not shared past 32 threads; else, with every
/// block's lanes known, when every LDS access whose order matters sits in
/// a block every lane runs, or the halves can meet around the regions of
/// the blocks that do not; where they cannot, those blocks go to `needs`.
/// None where the program keeps waves of 64 lanes.
///
/// # Errors
///
/// Refuses a program whose shared dwords pass what the host gives a group.
pub(super) fn decide(
    out: &mut Builder,
    weighed: &Weighed<'_>,
    needs: &mut BTreeSet<usize>,
) -> Result<Option<Halves>, &'static str> {
    let small = weighed.group <= HALF;
    let variant = Variant {
        group: false,
        pairs: weighed.pairs || weighed.lane_loops,
        bounded: weighed.bounded,
    };
    let every: Option<Vec<bool>> = Regions::of(weighed.ir, weighed.lanes, variant).map(|regions| {
        (0..weighed.ir.blocks.len())
            .map(|block| regions.every_lane(block))
            .collect()
    });
    let split = weighed.shares && !small && !weighed.own_barriers;
    let mut plan = None;
    let crosses = weighed.crosses || weighed.first_lanes;
    if crosses || split {
        let Some(every) = &every else {
            return Ok(None);
        };
        let matter: Vec<Site> = weighed
            .ir
            .blocks
            .iter()
            .enumerate()
            .flat_map(|(block, body)| {
                body.ops
                    .iter()
                    .enumerate()
                    .filter(|(_, op)| orders(op))
                    .map(move |(op, _)| Site { block, op })
            })
            .filter(|site| !weighed.unordered.contains(site))
            .collect();
        let outside = |site: &&Site| !every.get(site.block).copied().unwrap_or(false);
        if split && matter.iter().any(|site| outside(&site)) {
            let planned = |atomics| {
                meeting_plan(
                    weighed.ir,
                    &weighed.lanes.exits,
                    every,
                    weighed.unordered,
                    atomics,
                )
            };
            plan = planned(Atomics::Both);
            if plan.is_none() && weighed.last_resort {
                plan = planned(Atomics::Writes);
                if plan.is_some() {
                    out.inexact.insert(ATOMICS_AS_WRITES);
                }
            }
            if plan.is_none() {
                needs.extend(matter.iter().filter(outside).map(|site| site.block));
                return Ok(None);
            }
        }
    }
    let waves = weighed.group.div_ceil(WIDE);
    let pairs = if weighed.pairs && !small && (crosses || split) {
        Some(Pairs {
            first: reserve(out, PAIR_DWORDS * waves)?,
            waves,
        })
    } else {
        None
    };
    let exchange = match (crosses, pairs) {
        (false, _) => None,
        (true, None) if weighed.own_barriers => None,
        (true, Some(pairs)) => Some(pairs.first),
        (true, None) => Some(reserve(out, 2 * waves)?),
    };
    let counter = reserve(out, 1)?;
    Ok(Some(Halves {
        exchange,
        pairs,
        small,
        lone_first_lanes: weighed.first_lanes && !weighed.crosses,
        every,
        counter,
        group: weighed.group,
        split,
        plan,
        turns: weighed.counters && split && weighed.group <= WIDE,
        numbers: None,
    }))
}

/// Whether the halves of a program of `ir` would take turns at its LDS
/// counters where they share LDS, as `switches` say: their switch is on
/// and its code holds at least [`TURNS_FROM`] of [`COUNTERS`].
pub(super) fn takes_turns(ir: &Program, switches: &LowerSwitches) -> bool {
    switches.counter_turns
        && ir
            .blocks
            .iter()
            .flat_map(|block| &block.ops)
            .filter(|op| COUNTERS.contains(&op.machine.name()))
            .count()
            >= TURNS_FROM
}

/// The first of `dwords` shared dwords reserved in `out` past those it has.
///
/// # Errors
///
/// Refuses dwords past what the host gives a group.
pub(super) fn reserve(out: &mut Builder, dwords: u32) -> Result<u32, &'static str> {
    let first = out.reserve_shared(dwords).ok_or(PAST_SHARED)?;
    if out.shared_dwords() > SHARED_DWORDS {
        return Err(PAST_SHARED);
    }
    Ok(first)
}

/// The counter the host waves of a program in waves of 32 lanes reading
/// other lanes, outside halves, claim their bases from, reserved in `out`
/// where its group of `group` threads has more than 32; none for a smaller
/// group, one host wave whose flat ids are its console wave's. Where the
/// memory the host gives a group has no dword left, none either, and the
/// program is named inexact: its numbers come from its flat ids.
pub(super) fn reserve_bases(out: &mut Builder, group: u32) -> Option<WaveBases> {
    if group <= HALF {
        return None;
    }
    if out.shared_dwords() >= SHARED_DWORDS {
        out.inexact.insert(FLAT_NUMBERS);
        return None;
    }
    let counter = out.reserve_shared(1)?;
    Some(WaveBases {
        counter,
        group,
        thread: None,
    })
}

impl Attempt<'_> {
    /// The thread's place among the console's threads, made once in the
    /// entry block, which every thread runs and which branches nowhere:
    /// every thread zeroes the counter, and where the halves meet on their
    /// own the counter of the console wave its flat id names, the last
    /// past them; the host wave claims its base from the counter as
    /// [`Attempt::claimed_number`] says. Its console thread is the base
    /// plus its host lane; its console wave and lane are that number over
    /// and modulo 64, its half bit 5 of it. None where the program does not
    /// run in halves.
    pub(super) fn numbers(&mut self) -> Option<Numbers> {
        let halves = self.halves.as_ref()?;
        if let Some(numbers) = halves.numbers {
            return Some(numbers);
        }
        let counter = halves.counter;
        let pairs = halves.pairs;
        let group = halves.group;
        let entry = self.out.entry;
        let pointer = self.zeroed_counter(counter);
        if let Some(pairs) = pairs {
            let shared = self.out.shared();
            let zero = self.out.module.i32(0);
            let flat = self.flat_id();
            let last = self.out.module.i32(pairs.waves - 1);
            let past = self.out.module.compare(entry, Predicate::UGt, flat, last);
            let wave = self.out.module.select(entry, past, last, flat);
            let first = self.out.module.i32(pairs.first);
            let at = self.out.module.binary(entry, Binary::Add, first, wave);
            let pointer = self.out.module.element(entry, shared, &[zero, at]);
            self.out.module.store(entry, pointer, zero);
        }
        let thread = self.claimed_number(pointer, group);
        let lanes = self.out.module.i32(WIDE - 1);
        let console_lane = self.out.module.binary(entry, Binary::And, thread, lanes);
        let six = self.out.module.i32(6);
        let wave = self.out.module.binary(entry, Binary::LShr, thread, six);
        let five = self.out.module.i32(5);
        let above = self.out.module.binary(entry, Binary::LShr, thread, five);
        let one = self.out.module.i32(1);
        let half = self.out.module.binary(entry, Binary::And, above, one);
        let numbers = Numbers {
            thread,
            lane: console_lane,
            wave,
            half,
        };
        if let Some(halves) = self.halves.as_mut() {
            halves.numbers = Some(numbers);
        }
        Some(numbers)
    }

    /// The thread's console thread number where the host waves of a
    /// program outside halves claim their bases, made once in the entry
    /// block: every thread zeroes the counter and the host wave claims its
    /// base from it as [`Attempt::claimed_number`] says. None where they do
    /// not claim.
    pub(super) fn claimed_thread(&mut self) -> Option<dxil::Value> {
        let bases = self.bases?;
        if let Some(thread) = bases.thread {
            return Some(thread);
        }
        let pointer = self.zeroed_counter(bases.counter);
        let thread = self.claimed_number(pointer, bases.group);
        self.bases = Some(WaveBases {
            thread: Some(thread),
            ..bases
        });
        Some(thread)
    }

    /// The shared dword `counter` with every thread storing 0 in it, in the
    /// entry block.
    fn zeroed_counter(&mut self, counter: u32) -> dxil::Value {
        let entry = self.out.entry;
        let shared = self.out.shared();
        let zero = self.out.module.i32(0);
        let at = self.out.module.i32(counter);
        let pointer = self.out.module.element(entry, shared, &[zero, at]);
        self.out.module.store(entry, pointer, zero);
        pointer
    }

    /// The thread's console thread number in a group of `group` threads,
    /// its host wave's base claimed from the zeroed counter at `pointer`,
    /// in the entry block: the group meets, each host wave's lane 0 adds 32
    /// to the counter and the others 0, and the host wave's first lane's
    /// old value is its base. In a group of more than 32 threads that are
    /// not a whole number of 32, one host wave holds fewer than 32 lanes:
    /// only a host wave whose lanes all run claims, and the partial one
    /// takes the last numbers, from the group's threads rounded down to 32,
    /// so no console thread is left out for a claim it could not fill. The
    /// number is the base plus the host lane.
    fn claimed_number(&mut self, pointer: dxil::Value, group: u32) -> dxil::Value {
        let entry = self.out.entry;
        let zero = self.out.module.i32(0);
        self.barrier_in(entry, self.meeting_mode());
        let lane = self.wave_value_in(entry, Operation::WaveGetLaneIndex, &[]);
        let first = self.out.module.compare(entry, Predicate::Eq, lane, zero);
        let partial = group > HALF && !group.is_multiple_of(HALF);
        let whole = partial.then(|| self.whole_host_wave(entry));
        let claims = match whole {
            Some(whole) => self.out.module.binary(entry, Binary::And, first, whole),
            None => first,
        };
        let step = self.out.module.i32(HALF);
        let added = self.out.module.select(entry, claims, step, zero);
        let old = self.out.module.atomic(entry, Atomic::Add, pointer, added);
        let claimed = self.wave_value_in(entry, Operation::WaveReadLaneFirst, &[old]);
        let base = match whole {
            Some(whole) => {
                let last = self.out.module.i32(group & !(HALF - 1));
                self.out.module.select(entry, whole, claimed, last)
            }
            None => claimed,
        };
        self.out.module.binary(entry, Binary::Add, base, lane)
    }

    /// The barrier mode the halves meet with: the group waits and fences
    /// the memory it shares, or only fences where barriers do not wait.
    pub(super) const fn meeting_mode(&self) -> u32 {
        if self.switches.group_sync.waits() {
            WAIT | SHARED_FENCE
        } else {
            SHARED_FENCE
        }
    }

    /// The halves meet: the group's barrier in the current block, or where
    /// each console wave's halves meet on their own, their meeting.
    pub(super) fn meet(&mut self) {
        if let Some(pairs) = self.halves.as_ref().and_then(|halves| halves.pairs) {
            if let Some(numbers) = self.numbers() {
                self.pair_meeting(pairs, numbers);
            }
            return;
        }
        let mode = self.meeting_mode();
        self.barrier_in(self.current, mode);
    }

    /// The halves of the console wave of `numbers` meet on their own,
    /// lowering going on in a block after: the shared memory fenced; where
    /// barriers wait, the host wave's first lane adds 1 to its console
    /// wave's counter, and the host wave reads the counter until it reaches
    /// the next even count past the one it found, both halves counted in,
    /// or until it has read it 4096 times, fencing before each read and
    /// after the last. A host wave that stopped reading short of the count
    /// gave the meeting up, which its first lane reports where the program
    /// reports its events.
    fn pair_meeting(&mut self, pairs: Pairs, numbers: Numbers) {
        self.barrier_in(self.current, SHARED_FENCE);
        if !self.switches.group_sync.waits() {
            return;
        }
        let counter = self.pair_counter(pairs, numbers);
        let lane = self.lane_index();
        let first = self.wave_value_in(self.current, Operation::WaveReadLaneFirst, &[lane]);
        let leads = self.compare(Predicate::Eq, lane, first);
        let zero = self.int(0);
        let one = self.int(1);
        let added = self.guarded_value(Some(leads), zero, |attempt| {
            attempt
                .out
                .module
                .atomic(attempt.current, Atomic::Add, counter, one)
        });
        let old = self.wave_value_in(self.current, Operation::WaveReadLaneFirst, &[added]);
        let even = self.masked(old, !1);
        let two = self.int(2);
        let target = self.binary(Binary::Add, even, two);
        let int = self.out.types.int;
        let before = self.current;
        let poll = self.out.module.block();
        let after = self.out.module.block();
        self.out.module.jump(before, poll);
        self.current = poll;
        let polls = self.out.module.phi(poll, int);
        self.barrier_in(poll, SHARED_FENCE);
        let count = self.out.module.load(poll, counter, true);
        let count = self.wave_value_in(poll, Operation::WaveReadLaneFirst, &[count]);
        let ahead = self.binary(Binary::Sub, count, target);
        let short = self.compare(Predicate::SLt, ahead, zero);
        let next = self.binary(Binary::Add, polls, one);
        let limit = self.int(POLLS);
        let more = self.compare(Predicate::ULt, next, limit);
        let again = self.binary(Binary::And, short, more);
        self.out.module.incoming(polls, zero, before);
        self.out.module.incoming(polls, next, poll);
        self.out.module.branch(poll, again, poll, after);
        self.current = after;
        self.barrier_in(after, SHARED_FENCE);
        if self.reports_events() {
            let stopped = self.not(more);
            let gave_up = self.binary(Binary::And, short, stopped);
            let reports = self.binary(Binary::And, gave_up, leads);
            self.report_event(after, GIVEN_UP, Some(reports));
        }
    }

    /// The shared dword of the counter the halves of the console wave of
    /// `numbers` meet on, in the current block.
    fn pair_counter(&mut self, pairs: Pairs, numbers: Numbers) -> dxil::Value {
        let shared = self.out.shared();
        let zero = self.int(0);
        let first = self.int(pairs.first);
        let at = self.binary(Binary::Add, first, numbers.wave);
        self.out.module.element(self.current, shared, &[zero, at])
    }

    /// The first dword of the buffer the halves of the console wave of
    /// `numbers` exchange through at their next meeting, in the current
    /// block: of the console wave's two, the one the count of meetings so
    /// far, read from the counter before the meeting, picks.
    fn pair_buffer(&mut self, pairs: Pairs, numbers: Numbers) -> dxil::Value {
        let counter = self.pair_counter(pairs, numbers);
        let count = self.out.module.load(self.current, counter, true);
        let count = self.wave_value_in(self.current, Operation::WaveReadLaneFirst, &[count]);
        let one = self.int(1);
        let meetings = self.binary(Binary::LShr, count, one);
        let buffer = self.masked(meetings, 1);
        let two = self.int(2);
        let offset = self.binary(Binary::Shl, buffer, two);
        let three = self.int(3);
        let wave = self.binary(Binary::Shl, numbers.wave, three);
        let buffers = self.int(pairs.first + pairs.waves);
        let base = self.binary(Binary::Add, buffers, wave);
        self.binary(Binary::Add, base, offset)
    }

    /// The values the lower and the upper half give for each of `mine`,
    /// dwords the same in each host wave's lanes, through the buffer of a
    /// meeting of the console wave's halves on their own: each half stores
    /// its two at its two dwords of the buffer, they meet once, and both
    /// read the buffer.
    pub(super) fn pair_exchange(
        &mut self,
        pairs: Pairs,
        numbers: Numbers,
        mine: [dxil::Value; 2],
    ) -> [[dxil::Value; 2]; 2] {
        let buffer = self.pair_buffer(pairs, numbers);
        let shared = self.out.shared();
        let zero = self.int(0);
        let one = self.int(1);
        let half = self.binary(Binary::Shl, numbers.half, one);
        let own = self.binary(Binary::Add, buffer, half);
        let next = self.binary(Binary::Add, own, one);
        for (at, value) in [own, next].into_iter().zip(mine) {
            let pointer = self.out.module.element(self.current, shared, &[zero, at]);
            self.out.module.store(self.current, pointer, value);
        }
        self.pair_meeting(pairs, numbers);
        [0, 1].map(|word| {
            [0, 2].map(|side| {
                let index = self.int(word + side);
                let at = self.binary(Binary::Add, buffer, index);
                let pointer = self.out.module.element(self.current, shared, &[zero, at]);
                self.out.module.load(self.current, pointer, false)
            })
        })
    }

    /// A barrier of the mode bits `mode` in `block`, a meeting of the
    /// region it stands in.
    pub(super) fn barrier_in(&mut self, block: Block, mode: u32) {
        self.met(block);
        let int = self.out.types.int;
        let void = self.out.types.void;
        let function = self
            .out
            .module
            .operation(Operation::Barrier, void, void, &[int]);
        let mode = self.out.module.i32(mode);
        self.out
            .module
            .call_operation(block, function, Operation::Barrier, &[mode]);
    }

    /// The wave operation `operation` of the dwords `arguments`, in
    /// `block`.
    fn wave_value_in(
        &mut self,
        block: Block,
        operation: Operation,
        arguments: &[dxil::Value],
    ) -> dxil::Value {
        let int = self.out.types.int;
        let parameters = vec![int; arguments.len()];
        let function = self.out.module.operation(operation, int, int, &parameters);
        self.out
            .module
            .call_operation(block, function, operation, arguments)
    }

    /// Whether all 32 lanes of the host wave run, in `block`: its ballot of
    /// every running lane holds each of them.
    fn whole_host_wave(&mut self, block: Block) -> dxil::Value {
        let types = self.out.types;
        let four = self.out.module.four_type();
        let function =
            self.out
                .module
                .operation(Operation::WaveActiveBallot, types.void, four, &[types.bit]);
        let every = self.out.module.bool(true);
        let ballot =
            self.out
                .module
                .call_operation(block, function, Operation::WaveActiveBallot, &[every]);
        let running = self.out.module.extract(block, ballot, 0);
        let all = self.out.module.i32(u32::MAX);
        self.out.module.compare(block, Predicate::Eq, running, all)
    }

    /// The values the lower and the upper half give for `mine`, a dword the
    /// same in each host wave's lanes, in the current block: in a group
    /// without an upper half, or a program whose halves do not exchange
    /// outside local waves, this host wave's and 0; in local waves this
    /// host wave's for its own half and 0 for the other, with shared dwords
    /// for exchanges or without; else stored in the console wave's pair of
    /// shared dwords, the group meeting before both are read and again
    /// after.
    pub(super) fn exchange(&mut self, mine: dxil::Value) -> [dxil::Value; 2] {
        let zero = self.int(0);
        let Some(area) = self
            .halves
            .as_ref()
            .filter(|halves| !halves.small)
            .map(|halves| halves.exchange)
        else {
            return [mine, zero];
        };
        if area.is_none() && !self.modes.local {
            return [mine, zero];
        }
        let Some(numbers) = self.numbers() else {
            return [mine, zero];
        };
        if self.modes.local {
            let lower = self.compare(Predicate::Eq, numbers.half, zero);
            let low = self.select(lower, mine, zero);
            let high = self.select(lower, zero, mine);
            return [low, high];
        }
        let Some(first) = area else {
            return [mine, zero];
        };
        if let Some(pairs) = self.halves.as_ref().and_then(|halves| halves.pairs) {
            let [values, _] = self.pair_exchange(pairs, numbers, [mine, zero]);
            return values;
        }
        let shared = self.out.shared();
        let first = self.int(first);
        let two = self.int(2);
        let pair = self.binary(Binary::Mul, numbers.wave, two);
        let pair = self.binary(Binary::Add, first, pair);
        let own = self.binary(Binary::Add, pair, numbers.half);
        let pointer = self.out.module.element(self.current, shared, &[zero, own]);
        self.out.module.store(self.current, pointer, mine);
        self.meet();
        let one = self.int(1);
        let upper = self.binary(Binary::Add, pair, one);
        let [low, high] = [pair, upper].map(|index| {
            let pointer = self
                .out
                .module
                .element(self.current, shared, &[zero, index]);
            self.out.module.load(self.current, pointer, false)
        });
        self.meet();
        [low, high]
    }
}

impl Attempt<'_> {
    /// Records `block` as one where code needed every lane of a console
    /// wave and did not have them, and gives `reason` to refuse with.
    pub(super) fn need(&mut self, block: usize, reason: &'static str) -> &'static str {
        self.needs.insert(block);
        reason
    }

    /// Whether every lane of the console wave runs `block`, as the regions
    /// of the branches each lane takes its own way say, a branch closing a
    /// loop lying in its own region where a mesh program's halves meet on
    /// their own; not where a block leaves by an address in registers.
    pub(super) fn every_lane(&self, block: usize) -> bool {
        if let Some(halves) = &self.halves {
            return halves.every_lane(block);
        }
        self.lane_regions()
            .is_some_and(|regions| regions.every_lane(block))
    }

    /// The regions of the branches each lane takes its own way, made once,
    /// a branch closing a loop lying in its own region where a mesh
    /// program's halves meet on their own or the switch for loops each lane
    /// leaves on its own is on; none where a block leaves by an address in
    /// registers.
    pub(super) fn lane_regions(&self) -> Option<&Regions> {
        let (ir, lanes) = (self.ir, self.lanes);
        let variant = Variant {
            group: false,
            pairs: self.mesh_pairs.is_some() || self.switches.lane_loops,
            bounded: self.modes.bounded,
        };
        self.regions
            .get_or_init(|| Regions::of(ir, lanes, variant))
            .as_ref()
    }

    /// The thread's lane in its console wave: its console thread modulo 64
    /// where the console wave runs in halves, else its host lane.
    pub(super) fn console_lane(&mut self) -> dxil::Value {
        match self.numbers() {
            Some(numbers) => numbers.lane,
            None => self.lane_index(),
        }
    }

    /// Lowers `v_readlane_b32` `op` of a program in halves: the value
    /// source 0 holds in the console lane source 1 names, modulo 64, into
    /// an SGPR without a guard. In local waves, with every lane read taken
    /// per host wave, the host wave's lane of that index modulo 32; in a
    /// group without an upper half, the host wave's lane; else the named
    /// lane stores its value in its console wave's first exchange dword,
    /// the halves meet, every lane loads it, and they meet again; where the
    /// halves meet on their own, the dword is the first of the buffer of
    /// their next meeting, and they meet once.
    ///
    /// # Errors
    ///
    /// Refuses a lane read in local waves without every lane read taken
    /// per host wave, and one where not every lane runs, its block needed;
    /// returns why a source is missing.
    pub(super) fn halves_read_lane(&mut self, op: &Op) -> Result<(), &'static str> {
        let value = self.dword(op, field(op, 0)?, 0)?;
        let named = self.dword(op, field(op, 1)?, 0)?;
        let named = self.masked(named, WIDE - 1);
        let (small, first) = match &self.halves {
            Some(halves) => (halves.small, halves.exchange),
            None => (true, None),
        };
        let read = if self.modes.local {
            if !self.modes.local_any {
                return Err(LOCAL_READ);
            }
            let own = self.masked(named, HALF - 1);
            self.read_at(value, own)
        } else if small || first.is_none() {
            self.read_at(value, named)
        } else if !self.every_lane(self.site.block) {
            return Err(self.need(self.site.block, LANE_READ));
        } else {
            let numbers = self.numbers().ok_or(LANE_READ)?;
            let pairs = self.halves.as_ref().and_then(|halves| halves.pairs);
            let slot = if let Some(pairs) = pairs {
                self.pair_buffer(pairs, numbers)
            } else {
                let first = self.int(first.unwrap_or(0));
                let two = self.int(2);
                let pair = self.binary(Binary::Mul, numbers.wave, two);
                self.binary(Binary::Add, first, pair)
            };
            let shared = self.out.shared();
            let zero = self.int(0);
            let pointer = self.out.module.element(self.current, shared, &[zero, slot]);
            let named_lane = self.compare(Predicate::Eq, numbers.lane, named);
            self.guarded(Some(named_lane), |attempt| {
                attempt.out.module.store(attempt.current, pointer, value);
            });
            self.meet();
            let read = self.out.module.load(self.current, pointer, false);
            if pairs.is_none() {
                self.meet();
            }
            read
        };
        self.write_scalars(op, read);
        Ok(())
    }

    /// Lowers `v_readfirstlane_b32` `op` of a program in halves, of a
    /// value not alike in every lane: where the halves exchange, the
    /// console wave's first lane under the guard; unguarded, with the
    /// first-lane shortcut, the lower half's first lane, which runs; else
    /// the lower half's where it has a lane under the guard, the upper
    /// half's where only it has one, lane 0's where neither has one, both
    /// answers exchanged at one meeting where the halves meet on their own
    /// ([`Attempt::first_of_halves`]). Where not every lane runs, the host
    /// wave's own first lane, named inexact, when the switch says so or
    /// only first-lane reads tie the halves. In local waves, or where the
    /// halves do not exchange, the host wave's own.
    ///
    /// # Errors
    ///
    /// Refuses a read where not every lane runs, its block needed, unless
    /// the switch takes the host wave's own; returns why the source or the
    /// guard is missing.
    pub(super) fn halves_first_lane(&mut self, op: &Op) -> Result<(), &'static str> {
        let value = self.dword(op, field(op, 0)?, 0)?;
        let guard = self.guard()?;
        let (mine, any) = self.first_under(value, guard);
        let exchanging = !self.modes.local && self.halves.as_ref().is_some_and(Halves::exchanging);
        let read = if !exchanging {
            mine
        } else if !self.every_lane(self.site.block) {
            let lone = self
                .halves
                .as_ref()
                .is_some_and(|halves| halves.lone_first_lanes);
            if !self.switches.firstlane_own && !lone {
                return Err(self.need(self.site.block, FIRST_LANE));
            }
            self.out.inexact.insert(HALF_FIRST_LANE);
            mine
        } else if guard.is_none() && self.switches.optimisation.first_lane_shortcut() {
            self.exchange(mine)[0]
        } else {
            let has = self.widen(any);
            let pairs = self.halves.as_ref().and_then(|halves| halves.pairs);
            let numbers = self.numbers();
            let [held, firsts] = match (pairs, numbers) {
                (Some(pairs), Some(numbers)) => self.pair_exchange(pairs, numbers, [has, mine]),
                _ => [self.exchange(has), self.exchange(mine)],
            };
            self.first_of_halves(held, firsts)
        };
        self.write_scalars(op, read);
        Ok(())
    }

    /// The console wave's first lane under the guard, from whether each of
    /// its halves has a lane under it, `held`, and each half's first lane,
    /// `firsts`, lower first: the lower half's where it has one, and the
    /// upper half's where only it has one; where neither has one, the
    /// lower half's first lane, the console wave's lane 0, as the console
    /// reads lane 0 with no lane in `EXEC`, or with the switch off the upper
    /// half's.
    pub(super) fn first_of_halves(
        &mut self,
        [lower_has, upper_has]: [dxil::Value; 2],
        [lower, upper]: [dxil::Value; 2],
    ) -> dxil::Value {
        let zero = self.int(0);
        let lower_held = self.compare(Predicate::Ne, lower_has, zero);
        let lower_read = if self.switches.first_lane_empty {
            let upper_empty = self.compare(Predicate::Eq, upper_has, zero);
            self.binary(Binary::Or, lower_held, upper_empty)
        } else {
            lower_held
        };
        self.select(lower_read, lower, upper)
    }

    /// The value `value` holds in the host wave's first lane under
    /// `guard`, or in its first lane where the guard holds in none, and
    /// whether it holds in some lane, in the current block. Where the guard
    /// holds in none the read at a lane is not taken, so it reads the
    /// lane's own; in lane pairs lane 0, which every thread holds, so that
    /// the read is one value for the whole console wave.
    pub(super) fn first_under(
        &mut self,
        value: dxil::Value,
        guard: Option<dxil::Value>,
    ) -> (dxil::Value, dxil::Value) {
        let first = self.wave_value_in(self.current, Operation::WaveReadLaneFirst, &[value]);
        let Some(guard) = guard else {
            let every = self.out.module.bool(true);
            return (first, every);
        };
        let [low, high] = self.ballot_words(guard);
        let none = self.int(0);
        let in_low = self.compare(Predicate::Ne, low, none);
        let words = self.binary(Binary::Or, low, high);
        let any = self.compare(Predicate::Ne, words, none);
        let lowest = self.unary(Operation::FirstbitLo, low);
        let highest = self.unary(Operation::FirstbitLo, high);
        let past = self.int(HALF);
        let highest = self.binary(Binary::Add, highest, past);
        let lowest = self.select(in_low, lowest, highest);
        let own = if self.modes.lane_pairs {
            self.int(0)
        } else {
            self.lane_index()
        };
        let lane = self.select(any, lowest, own);
        let read = self.read_at(value, lane);
        (self.select(any, read, first), any)
    }

    /// The value `value` holds in host lane `lane`, read in the current
    /// block.
    pub(super) fn read_at(&mut self, value: dxil::Value, lane: dxil::Value) -> dxil::Value {
        self.wave_value_in(self.current, Operation::WaveReadLaneAt, &[value, lane])
    }

    /// The bit saying whether a branch of `from` on the lane condition
    /// `condition` the whole console wave takes together is taken, as the
    /// console takes it by `decision`: where some lane's condition holds,
    /// or where every lane's does. A branch each host wave takes for its
    /// own lanes, or one of a console wave a host wave holds whole, asks
    /// the host wave; one of a program whose halves exchange asks each half
    /// and exchanges the answers.
    ///
    /// # Errors
    ///
    /// Refuses a branch in local waves, or of halves that do not exchange,
    /// and one where not every lane runs, its block needed.
    pub(super) fn wave_taken(
        &mut self,
        from: usize,
        condition: dxil::Value,
        decision: Decision,
    ) -> Result<dxil::Value, &'static str> {
        let any = decision == Decision::Any;
        let host = self.lanes.host.contains(&from);
        if host || (self.halves.is_none() && self.console_lanes) {
            let operation = if any {
                Operation::WaveAnyTrue
            } else {
                Operation::WaveAllTrue
            };
            return Ok(self.wave_bit(operation, condition));
        }
        let exchanging = self.halves.as_ref().is_some_and(Halves::exchanging);
        if self.modes.local || !exchanging {
            return Err(WIDE_BRANCH);
        }
        if !self.every_lane(from) {
            return Err(self.need(from, WIDE_BRANCH));
        }
        let set = if any { condition } else { self.not(condition) };
        let some = self.wave_bit(Operation::WaveAnyTrue, set);
        let some = self.widen(some);
        let [lower, upper] = self.exchange(some);
        let either = self.binary(Binary::Or, lower, upper);
        let zero = self.int(0);
        Ok(if any {
            self.compare(Predicate::Ne, either, zero)
        } else {
            self.compare(Predicate::Eq, either, zero)
        })
    }

    /// The wave operation `operation` of the bit `bit`, a bit, in the
    /// current block.
    pub(super) fn wave_bit(&mut self, operation: Operation, bit: dxil::Value) -> dxil::Value {
        let types = self.out.types;
        let function = self
            .out
            .module
            .operation(operation, types.bit, types.bit, &[types.bit]);
        self.out
            .module
            .call_operation(self.current, function, operation, &[bit])
    }

    /// Before the LDS access `op` of a program whose halves share LDS: the
    /// halves meet, in a block every lane runs or anywhere without a
    /// meeting plan, unless its order needs no meeting; an atomic of a loop
    /// no plain access leads into takes a fence instead.
    pub(super) fn split_meeting(&mut self, op: &Op) {
        let Some(halves) = &self.halves else {
            return;
        };
        let site = self.site;
        let planned = halves.plan.is_some();
        if !halves.split
            || !orders(op)
            || (planned && !halves.every_lane(site.block))
            || self.order.unordered.contains(&site)
        {
            return;
        }
        if self.order.looped.contains(&site) {
            self.barrier_in(self.current, SHARED_FENCE);
        } else {
            self.meet();
        }
    }

    /// Whether the title's barrier in `block` only fences where barriers
    /// wait partly: the flow has a backward jump, a loop a lane can be cut
    /// out of at its limit; the blocks every lane runs are unknown; or not
    /// every lane runs this one, a branch the whole wave takes counted as
    /// each lane's when the halves meet on their own.
    pub(super) fn fence_only(&self, block: usize) -> bool {
        let place = |block: usize| {
            self.place
                .get(block)
                .copied()
                .filter(|&at| at != usize::MAX)
        };
        let backward = self.lanes.exits.iter().enumerate().any(|(from, exit)| {
            let LaneExit::Jump(to) = *exit else {
                return false;
            };
            matches!((place(from), place(to)), (Some(from), Some(to)) if to <= from)
        });
        let variant = Variant {
            group: self.modes.pairs,
            pairs: self.modes.pairs,
            bounded: self.modes.bounded,
        };
        backward
            || Regions::of(self.ir, self.lanes, variant)
                .is_none_or(|regions| !regions.every_lane(block))
    }

    /// Where the halves take turns at the LDS counter `op`: the bit of the
    /// lower half, whose lanes go first, made in the current block; none
    /// where they do not. The lower half is the host wave holding the
    /// console wave's lanes 0 to 31 as the program numbers its threads: by
    /// the console numbers its host waves claimed where it takes them, else
    /// by the flat id of the host wave's first lane. Where they would take
    /// turns but not every lane runs the counter's block, they cannot meet
    /// there, and the program is named inexact for it.
    pub(super) fn counter_turn(&mut self, op: &Op) -> Option<dxil::Value> {
        let turns = self.halves.as_ref().is_some_and(|halves| halves.turns);
        if !turns || !COUNTERS.contains(&op.machine.name()) {
            return None;
        }
        if !self.every_lane(self.site.block) {
            self.out.inexact.insert(COUNTERS_EITHER_ORDER);
            return None;
        }
        let half = if self.console_lanes {
            self.numbers()?.half
        } else {
            let flat = self.system(Operation::FlattenedThreadIdInGroup, None);
            let first = self.wave_value_in(self.current, Operation::WaveReadLaneFirst, &[flat]);
            self.masked(first, HALF)
        };
        let zero = self.int(0);
        Some(self.compare(Predicate::Eq, half, zero))
    }

    /// Whether the meeting plan has the halves meet at the start of
    /// `block`, when `start`, or before its exit.
    pub(super) fn planned_meeting(&self, block: usize, start: bool) -> bool {
        self.halves
            .as_ref()
            .and_then(|halves| halves.plan.as_ref())
            .is_some_and(|plan| {
                let marks = if start { &plan.start } else { &plan.exit };
                marks.get(block).copied().unwrap_or(false)
            })
    }
}
