//! The copy queue that takes bytes the processor sends up to buffers on
//! the card ahead of submissions. A send's copies go in the order their
//! bytes were taken: a copy all of whose bytes later copies of the send
//! write is left out, as those hold later bytes, and the rest go as runs
//! whose copies write no byte another of the run writes, each run a list
//! and a call of its own, or all in one list and call with a barrier
//! between each run and the next where the device takes enhanced barriers
//! (`RAVANA_COPIES_ONE_LIST`), so a byte two runs write is written by the
//! later run last. Within a run, a copy that goes on where the one before it
//! ended, in the buffer it writes and in the upload buffer it reads, joins
//! it as one copy, as the fed heap takes its write-backs' bytes in order
//! and the game writes many back side by side. The queue's fence is
//! signalled behind each send, or once behind a pass of sends, and every
//! list put on the host's queue afterwards goes behind what was sent
//! before it, the host's queue waiting on that fence unless it was told to
//! wait for as much already or the fence has passed it. A submission can
//! instead be promised the value the next pass signals, which takes all
//! that was cut before the promise: its lists then wait on the card for a
//! pass the sender makes, and nothing waits on the processor. A send's lists,
//! their allocators, the upload buffers of its own the copies read and the
//! buffers they write are kept until the fence has passed it, as the
//! owners of the buffers written may let them go as soon as it is made.
//! A send may map tiles of reserved buffers first, on this queue, ahead
//! of its copies: a copy queue takes tile mappings, so the copies into a
//! tile and every list after them find it mapped, and the reserved
//! buffers are kept until the fence has passed the send. A send records
//! and closes its lists before it takes the lock of sends, which it holds
//! only to hand its value out, map its tiles, put the lists on the queue
//! and signal, so sends of other memories wait for no recording
//! (`RAVANA_COPIES_RECORDED_UNLOCKED`); the waits for the lock are counted.
//!
//! The queue has two lanes, each with a fence, values, a lock of sends and
//! what its sends keep, its own: the fed heap's passes go in a lane of
//! their own where they are promised to submissions
//! (`RAVANA_FEED_PROMISED`), every other send in the shared one. A pass of
//! that lane is handed its value as it begins, the value promised to the
//! next pass where one is owed, so a submission's lists wait on the card
//! for exactly the pass promised to them while every other list waits for
//! the lane's passes already on the queue. The lanes' copies write buffers
//! apart, so neither lane's sends wait for the other's.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Instant;

use ravana_core::switches::{Flag, Rule};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMMAND_LIST_TYPE_COPY, D3D12_COMMAND_QUEUE_DESC, D3D12_FENCE_FLAG_NONE,
    D3D12_TILE_MAPPING_FLAG_NONE, D3D12_TILE_RANGE_FLAG_NONE, D3D12_TILE_RANGE_FLAG_NULL,
    D3D12_TILE_REGION_SIZE, D3D12_TILED_RESOURCE_COORDINATE, ID3D12CommandAllocator,
    ID3D12CommandList, ID3D12CommandQueue, ID3D12Device, ID3D12Fence, ID3D12GraphicsCommandList,
    ID3D12Heap, ID3D12Resource,
};
use windows::core::Interface;

use super::factory::Buffer;
use crate::host::Host;

mod plan;

/// Whether the copy queue's runs and the fed heap's merges are planned over
/// sorted copies and marks rather than maps: `RAVANA_COPY_PLANS_SORTED`, on
/// unless 0.
static SORTED: Flag = Flag::new("RAVANA_COPY_PLANS_SORTED", Rule::OnUnlessZero);

thread_local! {
    /// The planner of the runs of this thread's sends.
    static PLANNER: RefCell<plan::Planner> = RefCell::new(plan::Planner::default());
}

#[cfg(test)]
thread_local! {
    /// The calls the last send of this thread made, for the tests.
    static LAST_CALLS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Whether a send's runs go in one list, a barrier between each and the
/// next, where the device takes enhanced barriers: `RAVANA_COPIES_ONE_LIST`,
/// on unless 0.
static ONE_LIST: Flag = Flag::new("RAVANA_COPIES_ONE_LIST", Rule::OnUnlessZero);

/// Whether a send's lists are recorded before it takes the lock of sends:
/// `RAVANA_COPIES_RECORDED_UNLOCKED`, on unless 0.
static UNLOCKED: Flag = Flag::new("RAVANA_COPIES_RECORDED_UNLOCKED", Rule::OnUnlessZero);

/// Whether copies are planned sorted, [`SORTED`].
pub(super) fn sorted_plans() -> bool {
    SORTED.on()
}

/// A copy the copy queue makes: `length` bytes from `offset` of upload
/// buffer `from` to `at` of buffer `to` on the card, both borrowed from the
/// sender for the send, so a copy costs no reference counting.
#[derive(Debug, Clone, Copy)]
pub struct Up<'a> {
    /// The buffer written.
    pub to: &'a ID3D12Resource,
    /// Where in it.
    pub at: u64,
    /// The upload buffer read.
    pub from: &'a ID3D12Resource,
    /// Where in it.
    pub offset: u64,
    /// The bytes.
    pub length: u64,
}

/// A tile mapping the copy queue makes ahead of a send's copies: tile
/// `tile` of the reserved buffer `resource` mapped to a tile of a heap, or
/// to no memory.
#[derive(Debug, Clone)]
pub struct Tile {
    /// The reserved buffer.
    pub resource: ID3D12Resource,
    /// The tile of the buffer it maps.
    pub at: u32,
    /// The heap and its tile the buffer's tile maps to; none to map it to
    /// no memory.
    pub memory: Option<(ID3D12Heap, u32)>,
}

/// A lane of the copy queue, with a fence of its own signalled behind the
/// sends that go in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lane {
    /// Every send but the fed heap's passes promised to submissions.
    Shared = 0,
    /// The fed heap's passes, where they are promised to submissions.
    Fed = 1,
}

impl Lane {
    /// Its name, as a line tells it.
    const fn word(self) -> &'static str {
        match self {
            Self::Shared => "shared",
            Self::Fed => "fed heap's",
        }
    }
}

/// The copy queue and its lanes' fences, made at the first send.
#[derive(Debug)]
struct Queue {
    /// The queue.
    queue: ID3D12CommandQueue,
    /// The fence of each lane, by [`Lane`], signalled behind its sends.
    fences: [ID3D12Fence; 2],
}

impl Queue {
    /// The fence of `lane`.
    const fn fence(&self, lane: Lane) -> &ID3D12Fence {
        &self.fences[lane as usize]
    }
}

/// The copy queue, made once; none where the device made none.
static QUEUE: OnceLock<Option<Queue>> = OnceLock::new();

/// The device the copy queue and its fence were made on, by address; 0
/// before. Only a queue of that device can be told to wait for the fence.
static DEVICE: AtomicUsize = AtomicUsize::new(0);

/// A lane's values handed out, under its lock.
#[derive(Debug)]
struct Handing {
    /// The last value handed out.
    last: u64,
    /// The value promised to the next pass of sends; none while nothing
    /// is promised.
    promised: Option<u64>,
    /// When the value promised was first promised.
    promised_at: Option<Instant>,
}

impl Handing {
    /// None handed out.
    const fn new() -> Self {
        Self {
            last: 0,
            promised: None,
            promised_at: None,
        }
    }

    /// A new value, above every one handed out before.
    const fn hand(&mut self) -> u64 {
        self.last += 1;
        self.last
    }

    /// The value promised to the next pass, handed out now, the time
    /// noted, when none is.
    fn promise(&mut self) -> u64 {
        if let Some(value) = self.promised {
            return value;
        }
        let value = self.hand();
        self.promised = Some(value);
        self.promised_at = Some(Instant::now());
        value
    }

    /// The value of a pass beginning now, and when a submission was
    /// promised it: the value promised to the next pass, taken, or a new
    /// one.
    fn begin_timed(&mut self) -> (u64, Option<Instant>) {
        match self.promised.take() {
            Some(value) => (
                value,
                Some(self.promised_at.take().unwrap_or_else(Instant::now)),
            ),
            None => (self.hand(), None),
        }
    }

    /// [`Handing::begin_timed`], with whether a submission was promised
    /// the value.
    fn begin(&mut self) -> (u64, bool) {
        let (value, promised) = self.begin_timed();
        (value, promised.is_some())
    }
}

/// What a lane of the copy queue holds.
#[derive(Debug)]
struct Track {
    /// The value of its fence signalled behind its last send or pass.
    sent: AtomicU64,
    /// Taken around a send's or a pass's lists and signal, so the lane's
    /// lists and signals go in order.
    sending: Mutex<()>,
    /// Its values handed out.
    handing: Mutex<Handing>,
    /// The value promised to its next pass while one is owed, 0 while
    /// none: read without the lock.
    owed: AtomicU64,
    /// The lists kept for later sends, each with its allocator and the
    /// value of the send it went in.
    lists: Mutex<Vec<Kept>>,
    /// For each send, the upload buffers of its own its copies read and,
    /// once each, the buffers they write, kept with the send's value until
    /// the lane's fence passes it.
    held: Mutex<Vec<(u64, ID3D12Resource)>>,
}

impl Track {
    /// A lane with nothing sent.
    const fn new() -> Self {
        Self {
            sent: AtomicU64::new(0),
            sending: Mutex::new(()),
            handing: Mutex::new(Handing::new()),
            owed: AtomicU64::new(0),
            lists: Mutex::new(Vec::new()),
            held: Mutex::new(Vec::new()),
        }
    }
}

/// The lanes, by [`Lane`].
static TRACKS: [Track; 2] = [Track::new(), Track::new()];

/// The track of `lane`.
fn track(lane: Lane) -> &'static Track {
    &TRACKS[lane as usize]
}

/// The highest value promised to a pass of the shared lane, which the
/// host's queue waits for as for the last send's.
static PROMISED: AtomicU64 = AtomicU64::new(0);

/// A pass of sends the fence is signalled behind once, at its end.
#[derive(Debug)]
pub struct Pass {
    /// Its value.
    value: u64,
    /// Whether a submission was promised its value.
    owed: bool,
    /// Whether it put anything on the queue.
    sent: bool,
}

impl Pass {
    /// Its value, which what it sends is kept under until the fence passes
    /// it.
    pub const fn value(&self) -> u64 {
        self.value
    }
}

/// The value of each lane's fence each of the host's queues was told to
/// wait for last, by the queue's address.
static WAITED: Mutex<Vec<(usize, [u64; 2])>> = Mutex::new(Vec::new());

/// Since the meter last spoke: sends, copies, bytes, calls, waits of the
/// host's queues, copies joined to the one before them, values promised,
/// passes that signalled a promised value with nothing to send, the
/// microseconds sends and passes waited for a lock of sends; then of the
/// fed heap's lane the passes signalled, the promises asked for, the passes
/// promised with nothing to send and the waits of the host's queues.
static COUNTS: [AtomicU64; 13] = [const { AtomicU64::new(0) }; 13];

/// Where [`COUNTS`] counts the fed heap's lane's passes signalled.
const FED_PASSES: usize = 9;

/// Where it counts the promises of that lane asked for.
const FED_PROMISED: usize = 10;

/// Where it counts that lane's promised passes with nothing to send.
const FED_OWED_EMPTY: usize = 11;

/// Where it counts the waits for that lane the host's queues were told,
/// the fence short of them.
const FED_WAITS: usize = 12;

/// The buckets of [`PROMISE_TIMES`].
const BUCKETS: usize = 80;

/// Since the meter last spoke, the times from a promise of the fed heap's
/// lane to the signal of the pass promised, counted by [`bucket`].
static PROMISE_TIMES: [AtomicU64; BUCKETS] = [const { AtomicU64::new(0) }; BUCKETS];

/// Every value the fed heap's lane signalled, in the order signalled, for
/// the tests.
#[cfg(test)]
pub(crate) static FED_SIGNALS_TESTED: Mutex<Vec<u64>> = Mutex::new(Vec::new());

/// Whether the line was given to the meter.
static SPEAKING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// A list of the copy queue's kept for a later send: the value of the send
/// it went in, its allocator and the list.
type Kept = (u64, ID3D12CommandAllocator, ID3D12GraphicsCommandList);

/// A list of the copy queue's with its allocator.
type Open = (ID3D12CommandAllocator, ID3D12GraphicsCommandList);

/// A send's copies recorded on lists, closed and not yet put on the queue,
/// with the copies, their bytes and the copies joined.
#[derive(Debug)]
struct Recorded {
    /// The lists, in the order they go on the queue.
    lists: Vec<Open>,
    /// The copies, their bytes and the copies joined.
    tally: [u64; 3],
}

/// The microseconds since `since`.
fn micros(since: Instant) -> u64 {
    u64::try_from(since.elapsed().as_micros()).unwrap_or(u64::MAX)
}

/// The lock of sends of `lane`, the wait for it counted.
fn sending(lane: Lane) -> MutexGuard<'static, ()> {
    let began = Instant::now();
    let sending = track(lane)
        .sending
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    COUNTS[8].fetch_add(micros(began), Ordering::Relaxed);
    sending
}

/// `ups` recorded on `host`'s lists, [`record_runs`], and the lock of
/// sends of `lane` taken: after the recording with
/// `RAVANA_COPIES_RECORDED_UNLOCKED`, else before it.
fn recorded_in_turn(
    host: &Host,
    ups: &[Up<'_>],
    lane: Lane,
) -> (Option<Recorded>, MutexGuard<'static, ()>) {
    if UNLOCKED.on() {
        let recorded = record_runs(host, ups);
        (recorded, sending(lane))
    } else {
        let sending = sending(lane);
        (record_runs(host, ups), sending)
    }
}

/// The copy queue of `host`'s device, made the first time with a fence
/// for each lane; none where the device makes no queue or fence.
fn queue(host: &Host) -> Option<&'static Queue> {
    QUEUE
        .get_or_init(|| {
            let device = host.device();
            let description = D3D12_COMMAND_QUEUE_DESC {
                Type: D3D12_COMMAND_LIST_TYPE_COPY,
                ..Default::default()
            };
            let queue: ID3D12CommandQueue =
                unsafe { device.CreateCommandQueue(&raw const description) }.ok()?;
            crate::removal::name(&queue, || String::from("the copy queue of bytes sent up"));
            let shared: ID3D12Fence =
                unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.ok()?;
            let fed: ID3D12Fence = unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.ok()?;
            DEVICE.store(device.as_raw().addr(), Ordering::Release);
            Some(Queue {
                queue,
                fences: [shared, fed],
            })
        })
        .as_ref()
}

/// The value of `lane`'s fence the card has passed: every send of the
/// lane up to it has run.
pub fn finished_on(lane: Lane) -> u64 {
    QUEUE
        .get()
        .and_then(Option::as_ref)
        .map_or(0, |queue| unsafe { queue.fence(lane).GetCompletedValue() })
}

/// The value of the shared lane's fence the card has passed: every send
/// up to it has run.
pub fn finished() -> u64 {
    finished_on(Lane::Shared)
}

/// The value of `lane`'s fence signalled behind its last send or pass.
pub fn sent_on(lane: Lane) -> u64 {
    track(lane).sent.load(Ordering::Acquire)
}

/// The copy queue's lanes as a wait for the card that stands long tells
/// them: of each, the last value handed out, the value promised to its
/// next pass and for how long, the fed heap's lane's value owed, the value
/// signalled behind its last send or pass and the value the card has run;
/// the highest value promised to the shared lane's passes; and the values
/// of each lane each of the host's queues was told to wait for last. No
/// lock waited for.
pub(crate) fn told() -> String {
    let lanes: Vec<String> = [Lane::Shared, Lane::Fed]
        .into_iter()
        .map(|lane| {
            let track = track(lane);
            let handed = crate::card_waits::unless_busy(
                &track.handing,
                |handing| {
                    let promised = handing.promised.map_or_else(
                        || String::from("none"),
                        |value| {
                            let since =
                                handing.promised_at.map_or(0, |at| at.elapsed().as_millis());
                            format!("{value} {since} ms ago")
                        },
                    );
                    format!("handed {}, promised {promised}", handing.last)
                },
                String::from("its values' lock held"),
            );
            let owed = if lane == Lane::Fed {
                format!(", owed {}", track.owed.load(Ordering::Acquire))
            } else {
                String::new()
            };
            format!(
                "{} lane {handed}{owed}, sent {}, run {}",
                lane.word(),
                sent_on(lane),
                finished_on(lane)
            )
        })
        .collect();
    let told = crate::card_waits::unless_busy(
        &WAITED,
        |waited| {
            if waited.is_empty() {
                return String::from("nothing");
            }
            waited
                .iter()
                .map(|&(_, told)| format!("shared {} fed {}", told[0], told[1]))
                .collect::<Vec<String>>()
                .join(", ")
        },
        String::from("? (its lock held)"),
    );
    format!(
        "{}; shared passes promised up to {}; the host's queues told to wait for {told}",
        lanes.join("; "),
        PROMISED.load(Ordering::Acquire)
    )
}

/// Sends `ups` on `host`'s copy queue in the order given, the order their
/// bytes were taken, as the module says, keeping `held` and the buffers
/// the copies write until they have run: the value of the fence signalled
/// behind them, a new one, which every list put on the host's queue
/// afterwards waits for; none when there is nothing to send or no queue,
/// `held` let go at once then.
pub fn send(host: &Host, ups: &[Up<'_>], held: Vec<Buffer>) -> Option<u64> {
    send_mapped(host, &[], ups, held)
}

/// [`send`], `tiles` mapped on the queue ahead of the copies, so the
/// copies and every list put on the host's queue after them find the
/// tiles mapped; the reserved buffers are kept until the fence passes the
/// send. A send of mappings alone signals the fence too.
pub fn send_mapped(host: &Host, tiles: &[Tile], ups: &[Up<'_>], held: Vec<Buffer>) -> Option<u64> {
    if ups.is_empty() && tiles.is_empty() {
        return None;
    }
    let queue = queue(host)?;
    let (recorded, _sending) = recorded_in_turn(host, ups, Lane::Shared);
    let value = track(Lane::Shared)
        .handing
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .hand();
    map(queue, tiles, value);
    if let Some(recorded) = recorded {
        put(queue, recorded, held, ups, (Lane::Shared, value));
    }
    signal(queue, Lane::Shared, value);
    Some(value)
}

/// Promises a submission on `host` the value of the next pass of sends,
/// which takes everything cut before now: handed out once for that pass,
/// and waited for by every list put on the host's queue from now on, as
/// the last send's value is, the copy queue made first. Never waits for a
/// send. Only while every send goes in a pass, so no value but the pass's
/// own is signalled past it. None where there is no copy queue, and so no
/// pass.
pub fn promise(host: &Host) -> Option<u64> {
    queue(host)?;
    let value = track(Lane::Shared)
        .handing
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .promise();
    PROMISED.fetch_max(value, Ordering::AcqRel);
    if !SPEAKING.swap(true, Ordering::Relaxed) {
        crate::output::meter::add_speaker(speak);
    }
    COUNTS[6].fetch_add(1, Ordering::Relaxed);
    Some(value)
}

/// The highest value of `lane`'s fence any of the host's queues was told
/// to wait for last.
#[cfg(test)]
pub(crate) fn waited_on(lane: Lane) -> u64 {
    WAITED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .map(|&(_, told)| told[lane as usize])
        .max()
        .unwrap_or(0)
}

/// The highest value of the shared lane's fence any of the host's queues
/// was told to wait for last.
#[cfg(test)]
pub(crate) fn waited() -> u64 {
    waited_on(Lane::Shared)
}

/// A pass of sends on `host`'s copy queue: `sends` puts each memory's
/// copies on the queue in it, [`send_in`], and the fence is signalled
/// behind them once, at the end, to the value promised to the next pass,
/// taken as the pass begins, or else a new one; with nothing sent it is
/// signalled only when promised. The value signalled, if any.
pub fn pass(host: &Host, sends: impl FnOnce(&mut Pass)) -> Option<u64> {
    let (value, owed) = track(Lane::Shared)
        .handing
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .begin();
    let mut pass = Pass {
        value,
        owed,
        sent: false,
    };
    sends(&mut pass);
    if !(pass.sent || pass.owed) {
        return None;
    }
    let queue = queue(host)?;
    let _sending = sending(Lane::Shared);
    if !pass.sent {
        COUNTS[7].fetch_add(1, Ordering::Relaxed);
    }
    signal(queue, Lane::Shared, pass.value);
    Some(pass.value)
}

/// Puts `ups` on `host`'s copy queue in `pass`, as [`send`] does but with
/// no signal of their own, keeping `held` and the buffers they write under
/// the pass's value; whether anything went.
pub fn send_in(pass: &mut Pass, host: &Host, ups: &[Up<'_>], held: Vec<Buffer>) -> bool {
    send_in_mapped(pass, host, &[], ups, held)
}

/// [`send_in`], `tiles` mapped on the queue ahead of the copies, as
/// [`send_mapped`] maps them, the reserved buffers kept under the pass's
/// value; a pass that maps tiles alone signals.
pub fn send_in_mapped(
    pass: &mut Pass,
    host: &Host,
    tiles: &[Tile],
    ups: &[Up<'_>],
    held: Vec<Buffer>,
) -> bool {
    if ups.is_empty() && tiles.is_empty() {
        return false;
    }
    let Some(queue) = queue(host) else {
        return false;
    };
    let (recorded, _sending) = recorded_in_turn(host, ups, Lane::Shared);
    map(queue, tiles, pass.value);
    if let Some(recorded) = recorded {
        put(queue, recorded, held, ups, (Lane::Shared, pass.value));
    }
    pass.sent = true;
    true
}

/// A pass of the fed heap's lane begun: its value, and when a submission
/// was promised it, where one was.
#[derive(Debug, Clone, Copy)]
pub struct Begun {
    /// Its value.
    value: u64,
    /// When its value was first promised, where it was.
    promised: Option<Instant>,
}

impl Begun {
    /// Its value, which what it sends is kept under until the lane's fence
    /// passes it.
    pub const fn value(&self) -> u64 {
        self.value
    }

    /// Whether a submission was promised its value, which it then signals
    /// whatever it sends.
    pub const fn owed(&self) -> bool {
        self.promised.is_some()
    }
}

/// Begins a pass of the fed heap's lane on `host`'s copy queue, in the fed
/// heap's turn of sends, which holds every pass of the lane from its
/// beginning to its signal so the lane's values are signalled in the
/// order handed out: its value is the one promised to the next pass,
/// taken, where one is owed, else a new one; none where there is no copy
/// queue.
pub fn begin_fed(host: &Host) -> Option<Begun> {
    queue(host)?;
    let track = track(Lane::Fed);
    let mut handing = track.handing.lock().unwrap_or_else(PoisonError::into_inner);
    let (value, promised) = handing.begin_timed();
    track.owed.store(0, Ordering::Release);
    drop(handing);
    Some(Begun { value, promised })
}

/// Puts `ups` on `host`'s copy queue in the fed heap's pass `begun`,
/// recorded before the lane's lock of sends is taken where
/// `RAVANA_COPIES_RECORDED_UNLOCKED` says, keeping `held` and the buffers
/// they write under its value until the lane's fence passes it, and
/// signals the lane's fence to its value behind them where anything went
/// or a submission was promised it, the time since the promise counted:
/// the value signalled. None where nothing went and nothing was promised,
/// the value then never signalled, as the next pass's passes it.
pub fn put_fed(host: &Host, begun: Begun, ups: &[Up<'_>], held: Vec<Buffer>) -> Option<u64> {
    if ups.is_empty() && !begun.owed() {
        return None;
    }
    let queue = queue(host)?;
    let (recorded, _sending) = recorded_in_turn(host, ups, Lane::Fed);
    if let Some(recorded) = recorded {
        put(queue, recorded, held, ups, (Lane::Fed, begun.value));
    } else {
        COUNTS[FED_OWED_EMPTY].fetch_add(1, Ordering::Relaxed);
    }
    signal(queue, Lane::Fed, begun.value);
    if !SPEAKING.swap(true, Ordering::Relaxed) {
        crate::output::meter::add_speaker(speak);
    }
    COUNTS[FED_PASSES].fetch_add(1, Ordering::Relaxed);
    if let Some(promised) = begun.promised {
        PROMISE_TIMES[bucket(micros(promised))].fetch_add(1, Ordering::Relaxed);
    }
    Some(begun.value)
}

/// Promises a submission on `host` the value of the fed heap's lane's
/// next pass, which takes every copy cut before now: handed out once for
/// that pass, the same while it is owed, for that submission's lists to
/// wait for, [`behind_for`]. Never waits for a pass. None where there is
/// no copy queue.
pub fn promise_fed(host: &Host) -> Option<u64> {
    queue(host)?;
    let track = track(Lane::Fed);
    let mut handing = track.handing.lock().unwrap_or_else(PoisonError::into_inner);
    let value = handing.promise();
    track.owed.store(value, Ordering::Release);
    drop(handing);
    if !SPEAKING.swap(true, Ordering::Relaxed) {
        crate::output::meter::add_speaker(speak);
    }
    COUNTS[FED_PROMISED].fetch_add(1, Ordering::Relaxed);
    Some(value)
}

/// The value promised to the fed heap's lane's next pass while one is
/// owed, no pass having begun with it yet; 0 while none is.
pub fn owed_fed() -> u64 {
    track(Lane::Fed).owed.load(Ordering::Acquire)
}

/// Puts `tiles` on `queue`, one call for the tiles of each reserved buffer
/// mapped to one heap, or to no memory, and keeps each buffer until the
/// shared lane's fence passes `value`. Under the turn of sends.
fn map(queue: &Queue, tiles: &[Tile], value: u64) {
    if tiles.is_empty() {
        return;
    }
    let key = |tile: &Tile| {
        (
            tile.resource.as_raw().addr(),
            tile.memory
                .as_ref()
                .map_or(0, |(heap, _)| heap.as_raw().addr()),
        )
    };
    let mut order: Vec<&Tile> = tiles.iter().collect();
    order.sort_by_key(|tile| key(tile));
    for group in order.chunk_by(|one, other| key(one) == key(other)) {
        let Some(first) = group.first() else {
            continue;
        };
        let coordinates: Vec<D3D12_TILED_RESOURCE_COORDINATE> = group
            .iter()
            .map(|tile| D3D12_TILED_RESOURCE_COORDINATE {
                X: tile.at,
                Y: 0,
                Z: 0,
                Subresource: 0,
            })
            .collect();
        let one = D3D12_TILE_REGION_SIZE {
            NumTiles: 1,
            UseBox: false.into(),
            Width: 1,
            Height: 1,
            Depth: 1,
        };
        let sizes = vec![one; group.len()];
        let flag = if first.memory.is_some() {
            D3D12_TILE_RANGE_FLAG_NONE
        } else {
            D3D12_TILE_RANGE_FLAG_NULL
        };
        let flags = vec![flag; group.len()];
        let starts: Vec<u32> = group
            .iter()
            .map(|tile| tile.memory.as_ref().map_or(0, |&(_, at)| at))
            .collect();
        let counts = vec![1_u32; group.len()];
        let regions = u32::try_from(group.len()).unwrap_or(u32::MAX);
        unsafe {
            queue.queue.UpdateTileMappings(
                &first.resource,
                regions,
                Some(coordinates.as_ptr()),
                Some(sizes.as_ptr()),
                first.memory.as_ref().map(|(heap, _)| heap),
                regions,
                Some(flags.as_ptr()),
                Some(starts.as_ptr()),
                Some(counts.as_ptr()),
                D3D12_TILE_MAPPING_FLAG_NONE,
            );
        }
    }
    crate::failure::if_lost(|| String::from("tile mappings on the copy queue of bytes sent up"));
    let mut kept = HashSet::new();
    track(Lane::Shared)
        .held
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .extend(
            tiles
                .iter()
                .filter(|tile| kept.insert(tile.resource.as_raw().addr()))
                .map(|tile| (value, tile.resource.clone())),
        );
}

/// The value of the shared lane's fence signalled behind the last send or
/// pass.
#[cfg(test)]
pub(crate) fn sent() -> u64 {
    sent_on(Lane::Shared)
}

/// Records `ups` on `host`'s lists of the copy queue as runs and closes
/// them, none where there is no copy: with `RAVANA_COPIES_ONE_LIST`, where
/// the device takes enhanced barriers, the runs go in one list, a barrier
/// between each run's copies and the next run's; otherwise each run is a
/// list of its own.
fn record_runs(host: &Host, ups: &[Up<'_>]) -> Option<Recorded> {
    if ups.is_empty() {
        return None;
    }
    let places: Vec<(usize, u64, u64)> = ups
        .iter()
        .map(|up| (up.to.as_raw().addr(), up.at, up.length))
        .collect();
    let runs = if sorted_plans() {
        PLANNER.with_borrow_mut(|planner| planner.runs(&places))
    } else {
        plan::Runs::from(runs(&places))
    };
    let one_list = ONE_LIST.on();
    let mut recorded = Recorded {
        lists: Vec::new(),
        tally: [0; 3],
    };
    let mut open: Option<Open> = None;
    for run in runs.each() {
        let (allocator, list) = match open.take() {
            Some((allocator, list))
                if crate::list::barrier::copies_after_copies(host.device(), &list) =>
            {
                (allocator, list)
            }
            Some(done) => {
                recorded.lists.push(closed(done));
                fresh_or_fail(host)
            }
            None => fresh_or_fail(host),
        };
        record(&list, run, ups, &mut recorded.tally);
        if one_list {
            open = Some((allocator, list));
        } else {
            recorded.lists.push(closed((allocator, list)));
        }
    }
    if let Some(last) = open {
        recorded.lists.push(closed(last));
    }
    Some(recorded)
}

/// Puts the lists of `recorded`, the runs of `ups`, on `queue`, each in a
/// call of its own and kept under the value of `lane` of `at`, and `held`
/// and the buffers the copies write kept under it until the lane's fence
/// passes it; counted once for the send. Under the lane's lock of sends.
fn put(queue: &Queue, recorded: Recorded, held: Vec<Buffer>, ups: &[Up<'_>], at: (Lane, u64)) {
    let Recorded {
        lists,
        tally: [copies, bytes, joined],
    } = recorded;
    let calls = u64::try_from(lists.len()).unwrap_or(u64::MAX);
    for list in lists {
        execute(queue, list, at);
    }
    keep(at, held, ups);
    if !SPEAKING.swap(true, Ordering::Relaxed) {
        crate::output::meter::add_speaker(speak);
    }
    #[cfg(test)]
    LAST_CALLS.set(calls);
    COUNTS[0].fetch_add(1, Ordering::Relaxed);
    COUNTS[1].fetch_add(copies, Ordering::Relaxed);
    COUNTS[2].fetch_add(bytes, Ordering::Relaxed);
    COUNTS[3].fetch_add(calls, Ordering::Relaxed);
    COUNTS[5].fetch_add(joined, Ordering::Relaxed);
}

/// A list of the copy queue's open on its allocator, [`fresh_list`]; the
/// run ends where none can be had.
fn fresh_or_fail(host: &Host) -> Open {
    let Some(fresh) = fresh_list(host) else {
        crate::failure::fail("no list for the copy queue of bytes sent up");
    };
    fresh
}

/// The list of `open` closed, with its allocator; the run ends where it
/// cannot be closed.
fn closed(open: Open) -> Open {
    if let Err(error) = unsafe { open.1.Close() } {
        crate::failure::fail(&format!(
            "copies could not be sent on the copy queue of bytes sent up: {error}"
        ));
    }
    open
}

/// Records on `list` the copies of `ups` at the places `run` gives, those
/// that go on where the one before ended joined; the copies, their bytes
/// and the copies joined added to `tally`.
fn record(list: &ID3D12GraphicsCommandList, run: &[usize], ups: &[Up<'_>], tally: &mut [u64; 3]) {
    let taken: Vec<&Up<'_>> = run.iter().filter_map(|&index| ups.get(index)).collect();
    let shapes: Vec<Shape> = taken.iter().map(|up| shape(up)).collect();
    let joins = joins(&shapes);
    for &(first, length) in &joins {
        let Some(up) = taken.get(first) else {
            continue;
        };
        unsafe { list.CopyBufferRegion(up.to, up.at, up.from, up.offset, length) };
        tally[0] += 1;
        tally[1] += length;
    }
    tally[2] += u64::try_from(taken.len() - joins.len()).unwrap_or(0);
}

/// Puts the closed list of `open` on `queue` in a call of its own, kept
/// with its allocator under the value of the lane of `at`. The run ends
/// where it cannot be put there.
fn execute(queue: &Queue, (allocator, list): Open, (lane, value): (Lane, u64)) {
    match list.cast::<ID3D12CommandList>() {
        Ok(sent) => unsafe { queue.queue.ExecuteCommandLists(&[Some(sent)]) },
        Err(error) => crate::failure::fail(&format!(
            "copies could not be sent on the copy queue of bytes sent up: {error}"
        )),
    }
    crate::failure::if_lost(|| String::from("a list of the copy queue of bytes sent up"));
    track(lane)
        .lists
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push((value, allocator, list));
}

/// Keeps `held`, the upload buffers of their own a send's copies read, and
/// each buffer `ups` write once, under the send's value of the lane of
/// `at` until the lane's fence passes it.
fn keep((lane, value): (Lane, u64), held: Vec<Buffer>, ups: &[Up<'_>]) {
    let kept = held
        .into_iter()
        .map(|buffer| buffer.resource)
        .chain(written(ups).into_iter().cloned());
    track(lane)
        .held
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .extend(kept.map(|resource| (value, resource)));
}

/// The buffers `ups` write, each once: a copy writing the buffer the one
/// before it wrote is passed over at once, as a send's copies mostly write
/// one buffer, and the rest are sorted and their repeats dropped.
fn written<'a>(ups: &[Up<'a>]) -> Vec<&'a ID3D12Resource> {
    let mut written: Vec<&'a ID3D12Resource> = Vec::new();
    for up in ups {
        if written
            .last()
            .is_some_and(|last| last.as_raw() == up.to.as_raw())
        {
            continue;
        }
        written.push(up.to);
    }
    written.sort_unstable_by_key(|resource| resource.as_raw().addr());
    written.dedup_by_key(|resource| resource.as_raw().addr());
    written
}

/// Signals the fence of `lane` of `queue` to `value` behind what it was
/// given, the lane's last send's value from then on. Under the lane's lock
/// of sends.
fn signal(queue: &Queue, lane: Lane, value: u64) {
    if let Err(error) = unsafe { queue.queue.Signal(queue.fence(lane), value) } {
        crate::failure::fail(&format!(
            "the fence of the copy queue of bytes sent up could not be signalled: {error}"
        ));
    }
    track(lane).sent.fetch_max(value, Ordering::AcqRel);
    #[cfg(test)]
    if lane == Lane::Fed {
        FED_SIGNALS_TESTED
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(value);
    }
}

/// Makes the host's queue `queue` of `device` run nothing put on it from
/// now on before the copy queue has run what it waits for: in the shared
/// lane every send so far and every pass promised, the higher of the
/// fence's value of the last send and the last value promised, which a
/// pass not begun yet signals; in the fed heap's lane every pass so far,
/// [`behind_for`]. A queue of another device than the copy queue's, as a
/// host made on WARP beside the card's is, is left as it is: its device
/// would refuse the wait, and nothing sent up is in its memory. Called
/// under the host's submission lock, as lists are put on its queue, so
/// whatever goes there after it is behind the copies. Whether a wait was
/// put.
pub fn behind(device: &ID3D12Device, queue: &ID3D12CommandQueue) -> bool {
    behind_for(device, queue, None)
}

/// [`behind`], the fed heap's lane waited for to `need`, the value of the
/// pass a submission's lists were promised or its own pass signalled,
/// where one is given: those lists then wait for that pass and not for one
/// promised to a later submission. Each lane's wait is put unless the
/// queue was told to wait for as much of it already, `tell`, or its
/// fence has passed it; the waits for the fed heap's lane are counted.
/// Whether a wait was put.
pub fn behind_for(device: &ID3D12Device, queue: &ID3D12CommandQueue, need: Option<u64>) -> bool {
    let needs = needs_of(
        (sent_on(Lane::Shared), PROMISED.load(Ordering::Acquire)),
        need,
        sent_on(Lane::Fed),
    );
    if needs == [0, 0] {
        return false;
    }
    let Some(copies) = QUEUE.get().and_then(Option::as_ref) else {
        return false;
    };
    if DEVICE.load(Ordering::Acquire) != device.as_raw().addr() {
        return false;
    }
    let mut waited = WAITED.lock().unwrap_or_else(PoisonError::into_inner);
    let key = queue.as_raw().addr();
    let place = if let Some(place) = waited.iter().position(|&(queue, _)| queue == key) {
        place
    } else {
        waited.push((key, [0, 0]));
        waited.len() - 1
    };
    let Some((_, told)) = waited.get_mut(place) else {
        return false;
    };
    let mut put = false;
    let waits = to_wait(told, needs, |lane| unsafe {
        copies.fence(lane).GetCompletedValue()
    });
    for (lane, wait) in [Lane::Shared, Lane::Fed].into_iter().zip(waits) {
        let Some(value) = wait else {
            continue;
        };
        if let Err(error) = unsafe { queue.Wait(copies.fence(lane), value) } {
            crate::failure::fail(&format!(
                "the host's queue could not be told to wait for the copy queue of bytes sent up: {error}"
            ));
        }
        COUNTS[4].fetch_add(1, Ordering::Relaxed);
        if lane == Lane::Fed {
            COUNTS[FED_WAITS].fetch_add(1, Ordering::Relaxed);
        }
        put = true;
    }
    put
}

/// What lists queued now wait for of each lane, by [`Lane`]: of the shared
/// lane the higher of the value signalled behind its last send and the
/// last promised to a pass, `shared`; of the fed heap's lane the value of
/// the pass the lists `need`, where one is given, else every pass of the
/// lane so far, whose last signalled `fed`.
fn needs_of(shared: (u64, u64), need: Option<u64>, fed: u64) -> [u64; 2] {
    [shared.0.max(shared.1), need.unwrap_or(fed)]
}

/// Of each lane, by [`Lane`], the value a host's queue that was told
/// `told` must now be told to wait for so it waits for `needs`: none where
/// it was told as much of the lane already, or the lane's fence has passed
/// it, as `passed` reads it, asked only where the queue was not told as
/// much; `told` raised to each need either way.
fn to_wait(told: &mut [u64; 2], needs: [u64; 2], passed: impl Fn(Lane) -> u64) -> [Option<u64>; 2] {
    let mut waits = [None; 2];
    for ((lane, value), wait) in [Lane::Shared, Lane::Fed]
        .into_iter()
        .zip(needs)
        .zip(&mut waits)
    {
        if tell(told, lane, value) && passed(lane) < value {
            *wait = Some(value);
        }
    }
    waits
}

/// Whether a host's queue told, of each lane, the values `told` must be
/// told to wait for `value` of `lane`: where it is above what the queue was
/// told of that lane, which it then becomes.
fn tell(told: &mut [u64; 2], lane: Lane, value: u64) -> bool {
    let Some(at) = told.get_mut(lane as usize) else {
        return false;
    };
    if value <= *at {
        return false;
    }
    *at = value;
    true
}

/// A list of the copy queue's, open on its allocator: one whose send has
/// run, reset, or a new one; the buffers held for sends that have run let
/// go on the way. None where the device makes none.
fn fresh_list(host: &Host) -> Option<(ID3D12CommandAllocator, ID3D12GraphicsCommandList)> {
    let mut kept = None;
    for lane in [Lane::Shared, Lane::Fed] {
        let done = finished_on(lane);
        let track = track(lane);
        track
            .held
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|&(value, _)| value > done);
        if kept.is_none() {
            let mut lists = track.lists.lock().unwrap_or_else(PoisonError::into_inner);
            kept = lists
                .iter()
                .position(|&(value, ..)| value <= done)
                .map(|place| lists.swap_remove(place));
        }
    }
    if let Some((_, allocator, list)) = kept {
        let reset =
            unsafe { allocator.Reset() }.and_then(|()| unsafe { list.Reset(&allocator, None) });
        if reset.is_ok() {
            return Some((allocator, list));
        }
    }
    let device = host.device();
    let allocator: ID3D12CommandAllocator =
        unsafe { device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_COPY) }.ok()?;
    let list: ID3D12GraphicsCommandList =
        unsafe { device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_COPY, &allocator, None) }
            .ok()?;
    crate::removal::name(&list, || {
        String::from("a list of the copy queue of bytes sent up")
    });
    Some((allocator, list))
}

/// Ranges `[from, to)` of one buffer apart, by their start, those that
/// touch joined.
#[derive(Debug, Default)]
pub(super) struct Spans(BTreeMap<u64, u64>);

impl Spans {
    /// Whether one range holds all of `[from, to)`.
    fn covers(&self, from: u64, to: u64) -> bool {
        self.0
            .range(..=from)
            .next_back()
            .is_some_and(|(_, &end)| end >= to)
    }

    /// Whether a range shares a byte with `[from, to)`.
    pub(super) fn meets(&self, from: u64, to: u64) -> bool {
        self.0
            .range(..to)
            .next_back()
            .is_some_and(|(_, &end)| end > from)
    }

    /// Takes `[from, to)` in, joined with the ranges it touches.
    pub(super) fn add(&mut self, from: u64, to: u64) {
        let (mut from, mut to) = (from, to);
        if let Some((&start, &end)) = self.0.range(..=from).next_back()
            && end >= from
        {
            from = start;
            to = to.max(end);
        }
        let inside: Vec<u64> = self.0.range(from..=to).map(|(&start, _)| start).collect();
        for start in inside {
            if let Some(end) = self.0.remove(&start) {
                to = to.max(end);
            }
        }
        self.0.insert(from, to);
    }
}

/// The copies `copies`, each the buffer it writes by its address, the
/// offset there and its bytes, in the order their bytes were taken, as the
/// copy queue's runs: places in `copies`, in order. A copy all of whose
/// bytes later copies write is left out; a copy that writes a byte an
/// earlier copy of the run writes begins the next run.
pub fn runs(copies: &[(usize, u64, u64)]) -> Vec<Vec<usize>> {
    let mut later: HashMap<usize, Spans> = HashMap::new();
    let mut kept = vec![false; copies.len()];
    for (index, &(to, at, length)) in copies.iter().enumerate().rev() {
        let spans = later.entry(to).or_default();
        if !spans.covers(at, at + length) {
            kept[index] = true;
            spans.add(at, at + length);
        }
    }
    let mut runs: Vec<Vec<usize>> = Vec::new();
    let mut run: HashMap<usize, Spans> = HashMap::new();
    for (index, &(to, at, length)) in copies.iter().enumerate().filter(|&(index, _)| kept[index]) {
        if runs.is_empty()
            || run
                .get(&to)
                .is_some_and(|spans| spans.meets(at, at + length))
        {
            runs.push(Vec::new());
            run.clear();
        }
        run.entry(to).or_default().add(at, at + length);
        if let Some(last) = runs.last_mut() {
            last.push(index);
        }
    }
    runs
}

/// What joining needs of a copy: the buffer it writes by its address and
/// where, the upload buffer it reads by its address and where, and its
/// bytes.
pub type Shape = (usize, u64, usize, u64, u64);

/// The shape of `up`.
fn shape(up: &Up<'_>) -> Shape {
    (
        up.to.as_raw().addr(),
        up.at,
        up.from.as_raw().addr(),
        up.offset,
        up.length,
    )
}

/// The copies of a run, `copies` in order, joined: each that goes on where
/// the one before it ended, in the buffer it writes and in the upload
/// buffer it reads, is part of the same copy. Each joined copy as the
/// place of its first copy in `copies` and its bytes.
pub fn joins(copies: &[Shape]) -> Vec<(usize, u64)> {
    let mut joined: Vec<(usize, u64)> = Vec::new();
    let mut last: Option<Shape> = None;
    for (index, &copy) in copies.iter().enumerate() {
        let (to, at, from, offset, length) = copy;
        let goes_on = last.is_some_and(|(was_to, was_at, was_from, was_offset, was_length)| {
            was_to == to
                && was_from == from
                && was_at.checked_add(was_length) == Some(at)
                && was_offset.checked_add(was_length) == Some(offset)
        });
        match joined.last_mut() {
            Some((_, bytes)) if goes_on => *bytes += length,
            _ => joined.push((index, length)),
        }
        last = Some(copy);
    }
    joined
}

/// The bucket of [`PROMISE_TIMES`] `micros` falls in: each microsecond to
/// 4, then four a doubling, the last holding every time above.
fn bucket(micros: u64) -> usize {
    if micros < 4 {
        return usize::try_from(micros).unwrap_or(0);
    }
    let power = u64::from(micros.ilog2());
    let quarter = (micros >> (power - 2)) & 3;
    usize::try_from(4 * (power - 1) + quarter)
        .unwrap_or(BUCKETS - 1)
        .min(BUCKETS - 1)
}

/// The microseconds the times of bucket `at` of [`PROMISE_TIMES`] reach up
/// to.
fn bucket_top(at: usize) -> u64 {
    let at = u64::try_from(at).unwrap_or(u64::MAX);
    if at < 4 {
        return at + 1;
    }
    (5 + at % 4) << (at / 4 - 1)
}

/// The microseconds below which `percent` of the times counted in `times`
/// lie, as the bucket reaching them bounds them; 0 where none is counted.
fn percentile(times: &[u64; BUCKETS], percent: u64) -> u64 {
    let total: u64 = times.iter().sum();
    if total == 0 {
        return 0;
    }
    let wanted = total.saturating_mul(percent).div_ceil(100);
    let mut seen = 0;
    for (at, &count) in times.iter().enumerate() {
        seen += count;
        if seen >= wanted {
            return bucket_top(at);
        }
    }
    bucket_top(BUCKETS - 1)
}

/// Tells what the copy queue sent in the last second, when it sent
/// anything or was promised a pass: sends, copies, kibibytes, calls, the
/// waits of the host's queues behind them, the copies joined to the one
/// before them, the values promised to passes, the passes that signalled
/// a promised value with nothing to send, and the milliseconds a frame of
/// the second's `frames` sends and passes waited for a lock of sends; of
/// the fed heap's lane, the passes signalled, the promises asked for, the
/// promised passes with nothing to send, the waits the host's queues were
/// told while the fence was short of them, and the milliseconds from a
/// promise to its pass's signal half and 99 in 100 stayed within; the
/// passes promised a frame handed to Ravana's panels while one shows.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's passes and microseconds are far below 2^52"
)]
fn speak(frames: u64, _long: bool) {
    let [
        sends,
        copies,
        bytes,
        calls,
        waits,
        joined,
        promised,
        owed_empty,
        sending_waited,
        fed_passes,
        fed_promised,
        fed_owed_empty,
        fed_waits,
    ] = COUNTS
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed));
    let times: [u64; BUCKETS] = PROMISE_TIMES
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed));
    crate::output::overlay::promised_second(
        (promised + fed_promised) as f64 / frames.max(1) as f64,
    );
    if sends == 0 && promised == 0 && fed_promised == 0 {
        return;
    }
    let ms = |micros: u64| format!("{:.2}", micros as f64 / 1_000.0);
    let sending_waited_ms = format!(
        "{:.2}",
        sending_waited as f64 / 1_000.0 / frames.max(1) as f64
    );
    tracing::info!(target: "d3d12", sends, copies, kib = bytes >> 10, calls, waits, joined, promised, owed_empty, sending_waited_ms = %sending_waited_ms, fed_passes, fed_promised, fed_owed_empty, fed_waits, promise_p50_ms = %ms(percentile(&times, 50)), promise_p99_ms = %ms(percentile(&times, 99)), "bytes sent up on the copy queue in the last second, the passes of sends promised to submissions (RAVANA_SENDS_ASIDE), the milliseconds a frame sends waited for a lock of sends, and of the fed heap's lane of passes promised to submissions (RAVANA_FEED_PROMISED) the passes signalled, the promises asked for, the promised passes with nothing to send, the waits of the host's queues for it while short, and the milliseconds from a promise to its pass's signal at the half and at 99 in 100");
}

#[cfg(test)]
mod tests;
