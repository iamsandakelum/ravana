//! Replays, on the card, of the structure work of the hardware ray-tracing
//! runs the card was lost in on the 7th, rebuilt from what their logs
//! tell, as the logs of the time hold no record of each call: every
//! stretch between two of the structures' lines, its frames and the
//! bottom levels built, rehydrated and updated, the copies, the top levels
//! with their instances and the structures ended as their memory went back
//! in it, spread over its frames. A frame's work goes on a few lists,
//! recorded one after another through the entries the game's calls reach,
//! bottom levels first and top levels last, as at the stops, then sent in
//! an order of their own, as the game's threads record lists and submit
//! them; its work names structures built in earlier frames, built again in
//! this one on another list, held back, or never built. Every read of a
//! structure, an update's or a copy's source, is judged against the work
//! of the lists sent before it and its own list's before it (`ledger`),
//! and the card counts the instances naming a bottom level it had not
//! built yet in its order; a removal of the card, a word of the debug
//! layer, or a chunk measured past 250 ms fails a replay. The stress draws
//! its frames instead, whole sends shuffled, bursts of great builds held
//! with their inputs filling the ring, and the game's compute queue's
//! lists offered to the host's second queue beside work of Ravana's own
//! there.

use std::collections::HashSet;
use std::sync::PoisonError;

use windows::Win32::Graphics::Direct3D12::{D3D12_FENCE_FLAG_NONE, ID3D12CommandList, ID3D12Fence};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

use super::book::{UNORDERED_TESTED, submitted};
use super::decode::{self, Read, Unpack};
use super::{
    ALLOW_COMPACTION, ALLOW_UPDATE, Inputs, Instances, Job, OWN_TESTED, Triangles, UPDATE,
    block_made, budget, called, given_back, instances, ledger, record_copy, released, timing,
};
use crate::host::{Host, HostQueue};
use crate::list::beside::{Reach, placed};
use crate::list::host::HostList;
use crate::memory::factory::{self, Buffer, Kind};

#[cfg(test)]
mod tests;

/// What a run's log told of a stretch of its structure work: its frames,
/// and the bottom levels built, rehydrated and updated, the copies, the
/// top levels with their instances, and the structures ended as their
/// memory went back in it.
#[derive(Debug, Clone, Copy)]
pub(super) struct Stretch {
    /// The frames.
    pub(super) frames: u32,
    /// Bottom levels built whole.
    pub(super) builds: u32,
    /// Bottom levels rehydrated.
    pub(super) rehydrates: u32,
    /// Bottom levels updated.
    pub(super) updates: u32,
    /// Copies, clones and compactions.
    pub(super) copies: u32,
    /// Top levels built.
    pub(super) tops: u32,
    /// The instances of those top levels.
    pub(super) instances: u32,
    /// Structures ended as the title gave their memory back.
    pub(super) given_back: u32,
}

/// The stretch of `frames` frames with the counts given, in the order of
/// [`Stretch`]'s fields after its frames.
pub(super) const fn stretch(frames: u32, counts: [u32; 7]) -> Stretch {
    let [
        builds,
        rehydrates,
        updates,
        copies,
        tops,
        instances,
        given_back,
    ] = counts;
    Stretch {
        frames,
        builds,
        rehydrates,
        updates,
        copies,
        tops,
        instances,
        given_back,
    }
}

/// The runs lost on the 7th whose logs told their structure work, each by
/// its stretches to the stop, the last at the rates of the one before:
/// the card stopped in list 894 at its first build of a level, right after
/// the pass writing top levels' instances; in list 717 likewise, 370
/// operations from its end as in the first; and in list 684 within a
/// second of the first world frame, 704 bottom levels then waiting.
pub(super) const RUNS: [(&str, &[Stretch]); 3] = [
    (
        "list 894",
        &[
            stretch(30, [140, 154, 0, 108, 24, 7_732, 219]),
            stretch(34, [209, 14, 0, 8, 192, 63_820, 19]),
            stretch(118, [714, 22, 9, 30, 396, 143_527, 52]),
            stretch(60, [363, 11, 5, 15, 201, 72_900, 26]),
        ],
    ),
    (
        "list 717",
        &[
            stretch(30, [157, 167, 0, 122, 32, 9_704, 244]),
            stretch(65, [359, 16, 0, 10, 328, 101_950, 31]),
            stretch(134, [637, 12, 0, 11, 304, 96_991, 355]),
            stretch(55, [261, 5, 0, 5, 125, 39_800, 146]),
        ],
    ),
    ("list 684", &[stretch(30, [177, 115, 0, 0, 10, 9_546, 0])]),
];

/// How a replay runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Mode {
    /// As Ravana runs now, every list run on the card.
    Ordered,
    /// Names resolved as the work is recorded, as before ordered names,
    /// with only builds and top levels, which the card's stamps keep from
    /// reading what it has not built: run on the card.
    UnorderedOnCard,
    /// Names resolved as the work is recorded, with every kind of work,
    /// judged by the ledger alone: nothing run on the card, as an update or
    /// a copy reading what the card has not built could truly stop it.
    UnorderedJudged,
}

/// How a replay's frames are sent and what the stress adds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Sending {
    /// Whether every frame's lists go in a shuffled order; else each
    /// neighbouring pair swaps by a chance in four.
    pub(super) shuffled: bool,
    /// Whether the lists of the game's compute queue, about one in two,
    /// are offered to the host's second queue, beside work of Ravana's own
    /// there.
    pub(super) beside: bool,
    /// Whether a frame may bring a burst, by a chance in eight, led by one
    /// heavy build that spends the frame's share.
    pub(super) heavy: bool,
    /// The wide builds of a burst, whose inputs fill the ring once held.
    pub(super) wide: usize,
    /// How long a chunk may keep the card before the replay fails.
    pub(super) watch: Watch,
}

/// How long a chunk may keep the card before a replay fails.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Watch {
    /// A second: the card's clock also counts other processes' work
    /// time-sliced into a chunk, so a chunk past 250 ms is only told.
    Loose,
    /// 250 ms, for runs by hand that hold every heavy slot.
    Strict,
}

/// What a replay found.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) struct Found {
    /// Frames replayed.
    pub(super) frames: u32,
    /// Lists recorded.
    pub(super) lists: u32,
    /// Reads of a structure no list sent before, nor the reader's own list
    /// before it, built.
    pub(super) unbuilt_reads: u32,
    /// Instances the card found naming a bottom level it had not built yet
    /// in its order.
    pub(super) named_before_built: u32,
    /// Chunks the card took past 250 ms over.
    pub(super) stuck_chunks: u64,
    /// Bottom levels held for a later frame by the budget.
    pub(super) held: u64,
    /// Lists holding structure work offered to the second queue, and those
    /// of them the rule kept on the main queue.
    pub(super) offered: [u32; 2],
    /// Lists run on the second queue.
    pub(super) beside: u32,
    /// The most card memory host structures took after a frame ran, in
    /// MiB: their buffers, their copies of triangles and their scratch.
    pub(super) card_mib: u64,
}

/// A small generator of numbers, the same for the same seed.
pub(super) struct Dice(u64);

impl Dice {
    /// A generator from `seed`.
    pub(super) const fn new(seed: u64) -> Self {
        Self(seed | 1)
    }

    /// The next number.
    pub(super) fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    /// A number below `bound`, 0 for a bound of 0.
    pub(super) fn below(&mut self, bound: u64) -> u64 {
        if bound == 0 { 0 } else { self.next() % bound }
    }

    /// A place below `bound`.
    pub(super) fn place(&mut self, bound: usize) -> usize {
        usize::try_from(self.below(u64::try_from(bound).unwrap_or(0))).unwrap_or(0)
    }

    /// Whether a chance of `percent` in a hundred came up.
    pub(super) fn chance(&mut self, percent: u64) -> bool {
        self.below(100) < percent
    }
}

/// A geometry in the test's own memory, read as title memory: positions
/// of three floats or four 16-bit signed norms, 16-bit indices.
pub(super) struct Mesh {
    /// Positions as three floats.
    floats: Vec<f32>,
    /// Positions as four 16-bit signed norms.
    norms: Vec<i16>,
    /// The indices.
    indices: Vec<u16>,
    /// Whether the build reads the norms, in place.
    plain: bool,
}

impl Mesh {
    /// A mesh of `triangles` triangles over a strip of vertices, plain or
    /// of floats as `plain` says, its positions from `dice`.
    pub(super) fn new(dice: &mut Dice, triangles: u32, plain: bool) -> Self {
        let vertices = (triangles + 2).min(60_000);
        let count = usize::try_from(vertices).unwrap_or(0);
        let mut floats = Vec::with_capacity(3 * count);
        let mut norms = Vec::with_capacity(4 * count);
        for _ in 0..vertices {
            for _ in 0..3 {
                let drawn = i64::try_from(dice.below(60_000)).unwrap_or(0) - 30_000;
                let value = i16::try_from(drawn).unwrap_or(0);
                floats.push(f32::from(value) / 3_000.0);
                norms.push(value);
            }
            norms.push(0);
        }
        let indices = (0..triangles)
            .flat_map(|at| {
                let first = at % (vertices - 2);
                [first, first + 1, first + 2].map(|index| u16::try_from(index).unwrap_or(0))
            })
            .collect();
        Self {
            floats,
            norms,
            indices,
            plain,
        }
    }

    /// A wide mesh: 60,000 vertices whose bytes a build reads whole, and
    /// 2,000 triangles over its first vertices, plain or of floats as
    /// `plain` says, its positions from `dice`.
    pub(super) fn wide(dice: &mut Dice, plain: bool) -> Self {
        let mut mesh = Self::new(dice, 59_998, plain);
        mesh.indices.truncate(3 * 2_000);
        mesh
    }

    /// Its triangles.
    fn triangle_count(&self) -> u32 {
        u32::try_from(self.indices.len() / 3).unwrap_or(u32::MAX)
    }

    /// The triangles a build of it is given.
    pub(super) fn triangles(&self) -> Triangles {
        let (vertex_format, vertex_buffer, stride, vertices) = if self.plain {
            (13, address(&self.norms), 8, self.norms.len() / 4)
        } else {
            (6, address(&self.floats), 12, self.floats.len() / 3)
        };
        Triangles {
            flags: 1,
            index_format: 57,
            vertex_format,
            indices: u32::try_from(self.indices.len()).unwrap_or(0),
            vertices: u32::try_from(vertices).unwrap_or(0),
            index_buffer: address(&self.indices),
            vertex_buffer,
            stride,
            ..Triangles::default()
        }
    }

    /// Brings its copies on the card up to date with its memory, as a
    /// submission does.
    pub(super) fn bring_up(&self, host: &Host) {
        if self.plain {
            brought_up(host, address(&self.norms), bytes(&self.norms));
        } else {
            brought_up(host, address(&self.floats), bytes(&self.floats));
        }
        brought_up(host, address(&self.indices), bytes(&self.indices));
    }
}

/// The title address of the memory of `items`.
fn address<T>(items: &[T]) -> u64 {
    u64::try_from(items.as_ptr().expose_provenance()).unwrap_or(0)
}

/// The bytes of the memory of `items`.
fn bytes<T>(items: &[T]) -> u64 {
    u64::try_from(size_of_val(items)).unwrap_or(0)
}

/// Brings the copies on the card holding the `bytes` bytes of the test's
/// memory at `at` up to date, as a submission does, each copy holding part
/// of them in turn.
pub(super) fn brought_up(host: &Host, mut at: u64, bytes: u64) {
    let end = at + bytes;
    while at < end {
        let Some(copy) = crate::memory::table::find(host, at, end - at) else {
            return;
        };
        let done = copy.refresh(at, end - at);
        if done == 0 {
            return;
        }
        at += done;
    }
}

/// A piece of work a list records.
enum Call {
    /// Jobs asked at one call, rehydrates when the flag says so.
    Jobs(Vec<Job>, bool),
    /// A copy to the first address from the second, a compaction when the
    /// flag says so.
    Copy(u64, u64, bool),
    /// The block of structure memory at the address given back, and made
    /// again ([`whole_block_back`]).
    GiveBack(u64),
    /// A top level whose instances name the bottom levels given in turn, as
    /// a trace recorded them.
    Named(Job, Vec<u64>),
    /// Structure memory given back at the address, as a trace recorded it.
    Freed(u64),
    /// A block of structure memory made at the address, of the bytes, as a
    /// trace recorded it.
    Made(u64, u64),
    /// Streamed memory released at the address, of the bytes, as a trace
    /// recorded it.
    Released(u64, u64),
}

/// The blocks of the title's structure memory the replay builds in.
const BLOCKS: u64 = 64;

/// The bytes of a block of structure memory.
const BLOCK_BYTES: u64 = 1 << 24;

/// The structures a block holds at most, 64 KiB apart.
const PER_BLOCK: u64 = 256;

/// The title address of the first block.
const FIRST_BLOCK: u64 = 0x7F00_0000_0000;

/// The bottom levels a trace's replay builds ahead a frame, few enough
/// that the frame's share holds none of them back.
const AHEAD: usize = 64;

/// The nanoseconds a chunk may keep the card before a replay that is not
/// strict fails.
const LONGEST_NANOS: u64 = 1_000_000_000;

/// The title address of the first of the eight top levels built again
/// frame after frame.
const FIRST_TOP: u64 = 0x7E80_0000_0000;

/// A bottom level the replay asked for, and how.
#[derive(Clone, Copy)]
struct Bottom {
    /// Its title address.
    at: u64,
    /// The mesh it is built from.
    mesh: usize,
    /// The console's flags it is built with.
    flags: u32,
}

/// Work of Ravana's own for the host's second queue: bytes copied between
/// two buffers of the card's memory, and the fence its runs signal.
struct Beside {
    /// The buffer read.
    from: Buffer,
    /// The buffer written.
    into: Buffer,
    /// The fence the second queue's runs signal.
    fence: ID3D12Fence,
    /// The value signalled last.
    value: u64,
}

/// The bytes each piece of work beside copies.
const BESIDE_BYTES: u64 = 4 << 20;

impl Beside {
    /// The work on `host`; none where its buffers or fence cannot be had.
    fn new(host: &Host) -> Option<Self> {
        let from = factory::make(host, Kind::Unordered, BESIDE_BYTES)?;
        let into = factory::make(host, Kind::Unordered, BESIDE_BYTES)?;
        let fence = unsafe { host.device().CreateFence(0, D3D12_FENCE_FLAG_NONE) }.ok()?;
        Some(Self {
            from,
            into,
            fence,
            value: 0,
        })
    }

    /// Records on `list` of `host` `count` copies of the bytes.
    fn record(&self, host: &Host, list: &HostList, count: usize) {
        let read = Read {
            at: self.from.gpu,
            len: BESIDE_BYTES,
        };
        let copies: Vec<(Unpack, u64)> = (0..count)
            .filter_map(|_| Unpack::copied_bytes(read).map(|copy| (copy, self.into.gpu)))
            .collect();
        decode::record(host, list.list(), &copies);
    }

    /// Sends `lists` to the second queue of `host`, signalled when done.
    fn send(&mut self, host: &Host, lists: &[Option<ID3D12CommandList>]) {
        let queue = host.queue_on(HostQueue::Second);
        crate::output::card_times::between::sending(queue, HostQueue::Second, lists);
        unsafe { queue.ExecuteCommandLists(lists) };
        self.value += 1;
        let _ = unsafe { queue.Signal(&self.fence, self.value) };
    }

    /// Waits until the second queue has run all sent to it, at most five
    /// seconds; whether it has.
    fn waited(&self) -> bool {
        if unsafe { self.fence.GetCompletedValue() } >= self.value {
            return true;
        }
        let Ok(event) = (unsafe { CreateEventW(None, false, false, None) }) else {
            return false;
        };
        if unsafe { self.fence.SetEventOnCompletion(self.value, event) }.is_ok() {
            let _ = unsafe { WaitForSingleObject(event, 5_000) };
        }
        let _ = unsafe { windows::Win32::Foundation::CloseHandle(event) };
        (unsafe { self.fence.GetCompletedValue() }) >= self.value
    }
}

/// A replay: its meshes, the bottom levels it asked for, and what it found.
pub(super) struct Replay<'a> {
    /// The host.
    host: &'a Host,
    /// How it runs.
    mode: Mode,
    /// How its frames are sent and what the stress adds.
    sending: Sending,
    /// The numbers it draws.
    dice: Dice,
    /// The meshes bottom levels are built from, the burst's last.
    meshes: &'a [Mesh],
    /// The burst's meshes, the heavy one then the wide ones; none without.
    great: usize,
    /// The bottom levels asked for, standing as far as the replay knows.
    bottoms: Vec<Bottom>,
    /// The next address in each block.
    next: Vec<u64>,
    /// The bottom levels the frame asked to build so far, which its
    /// updates and copies read by a chance in two, from another list.
    built_now: Vec<Bottom>,
    /// The meshes the frame's calls build from, brought up before it runs.
    used: HashSet<usize>,
    /// The stamps the lists sent so far wrote.
    built: HashSet<u32>,
    /// Work of Ravana's own on the second queue, with the stress.
    beside: Option<Beside>,
    /// The counts as the replay began: instances named before built, the
    /// chunks weighed on its thread past 250 ms, bottom levels held, and the
    /// longest chunk weighed on its thread.
    began: (u32, u64, u64, u64),
    /// What it found.
    found: Found,
}

impl<'a> Replay<'a> {
    /// A replay on `host` in `mode`, sent as `sending` says, of bottom
    /// levels built from `meshes`, the last `great` of them the burst's,
    /// drawing from `seed`, with the blocks of structure memory made.
    pub(super) fn new(
        host: &'a Host,
        (mode, sending): (Mode, Sending),
        (meshes, great): (&'a [Mesh], usize),
        seed: u64,
    ) -> Self {
        afresh();
        Self {
            host,
            mode,
            sending,
            dice: Dice::new(seed),
            meshes,
            great,
            bottoms: Vec::new(),
            next: vec![0; usize::try_from(BLOCKS).unwrap_or(0)],
            built: HashSet::new(),
            used: HashSet::new(),
            built_now: Vec::new(),
            beside: sending.beside.then(|| Beside::new(host)).flatten(),
            began: (
                instances::unbuilt(),
                timing::here().0,
                budget::figures().1,
                timing::here().1,
            ),
            found: Found::default(),
        }
    }

    /// Replays `stretches`; what it found, or why a frame failed. A replay
    /// judged by its ledger alone, which runs nothing on the card, weighs
    /// its builds by their estimates alone, what earlier work on the card
    /// taught the budget set aside meanwhile (`timing::Lesson`), so what it
    /// holds and finds follows its draws alone.
    pub(super) fn run(mut self, stretches: &[Stretch]) -> Result<Found, String> {
        let _untaught = (self.mode == Mode::UnorderedJudged).then(timing::Lesson::untaught);
        for stretch in stretches {
            let spread = Spread::new(*stretch);
            for frame in 0..stretch.frames {
                self.frame(spread.frame(frame))?;
            }
        }
        Ok(self.end())
    }

    /// Replays the trace's `records` (`record`), frame by frame: each
    /// list's calls in the order recorded, its bottom levels built from the
    /// mesh nearest their triangles and its top levels naming the bottom
    /// levels recorded, the lists sent in the order recorded; the bottom
    /// levels it reads or names before building them built first, a
    /// trace begun in play finding them built ([`Replay::built_before`]),
    /// [`AHEAD`] a frame; what it found, or why a frame failed.
    pub(super) fn traced(mut self, records: &[super::record::Record]) -> Result<Found, String> {
        let before = self.built_before(records);
        for jobs in before.chunks(AHEAD) {
            crate::frame_begun();
            self.frame_of(vec![vec![Call::Jobs(jobs.to_vec(), false)]], Some(vec![0]))?;
        }
        let mut at = 0;
        while at < records.len() {
            let frame = frame_of_record(&records[at]);
            let end = records[at..]
                .iter()
                .position(|record| frame_of_record(record) != frame)
                .map_or(records.len(), |len| at + len);
            let (placed_calls, order) = self.traced_frame(&records[at..end]);
            if !placed_calls.is_empty() {
                crate::frame_begun();
                self.frame_of(placed_calls, Some(order))?;
            }
            at = end;
        }
        Ok(self.end())
    }

    /// One frame's `records` as a list's calls each, in the order of the
    /// lists' first records, and the order the lists were sent in: those
    /// recorded sent first, in their order, then the rest.
    fn traced_frame(&mut self, records: &[super::record::Record]) -> (Vec<Vec<Call>>, Vec<usize>) {
        use super::record::Record;
        let mut numbers: Vec<u64> = Vec::new();
        let mut placed_calls: Vec<Vec<Call>> = Vec::new();
        let mut sent = Vec::new();
        for record in records {
            let (list, call) = match record {
                Record::Builds(_, list, rehydrate, jobs) => {
                    (*list, self.traced_calls(jobs, *rehydrate))
                }
                Record::Copy(_, list, to, from, compact) => {
                    (*list, vec![Call::Copy(*to, *from, *compact)])
                }
                Record::GivenBack(_, memory) => (0, vec![Call::Freed(*memory)]),
                Record::Block(_, memory, size) => (0, vec![Call::Made(*memory, *size)]),
                Record::Released(_, start, bytes) => (0, vec![Call::Released(*start, *bytes)]),
                Record::Sent(_, list, _) => {
                    sent.push(*list);
                    continue;
                }
            };
            let place = numbers
                .iter()
                .position(|&number| number == list)
                .unwrap_or_else(|| {
                    numbers.push(list);
                    placed_calls.push(Vec::new());
                    numbers.len() - 1
                });
            placed_calls[place].extend(call);
        }
        let mut order: Vec<usize> = sent
            .iter()
            .filter_map(|list| numbers.iter().position(|number| number == list))
            .collect();
        order.dedup();
        for place in 0..numbers.len() {
            if !order.contains(&place) {
                order.push(place);
            }
        }
        (placed_calls, order)
    }

    /// The calls of a recorded call asking `jobs`, rehydrates when
    /// `rehydrate`: its bottom levels as one call of jobs on the meshes
    /// nearest their triangles, each top level a call of its own naming the
    /// bottom levels recorded; refused jobs left out.
    fn traced_calls(&mut self, jobs: &[super::record::Traced], rehydrate: bool) -> Vec<Call> {
        let mut bottoms = Vec::new();
        let mut calls = Vec::new();
        for traced in jobs {
            match &traced.inputs {
                Some(Ok(geometries)) => {
                    let mesh = self.nearest(triangles_of(geometries));
                    self.used.insert(mesh);
                    let mut job = bottom_job(traced.destination, traced.flags, &self.meshes[mesh]);
                    job.source = traced.source;
                    job.span = traced.span;
                    bottoms.push(job);
                }
                Some(Err((count, _, names))) => {
                    let mut job = top_job(traced.destination, (*count).max(1));
                    job.flags = traced.flags;
                    job.span = traced.span;
                    calls.push(Call::Named(job, names.clone()));
                }
                None => {}
            }
        }
        if !bottoms.is_empty() {
            calls.insert(0, Call::Jobs(bottoms, rehydrate));
        }
        calls
    }

    /// The bottom levels `records` read or name before any of their calls
    /// builds them: those top levels' instances name, an update's source,
    /// on the mesh nearest the update's triangles and with its flags but
    /// the update's own, and a copy's source; the named and the copied on
    /// the smallest mesh. A trace begun in play finds them built.
    fn built_before(&mut self, records: &[super::record::Record]) -> Vec<Job> {
        use super::record::Record;
        let mut built = HashSet::new();
        let mut ahead = HashSet::new();
        let mut wanted: Vec<(u64, u32, u32)> = Vec::new();
        for record in records {
            match record {
                Record::Builds(_, _, _, jobs) => {
                    for traced in jobs {
                        let reads: Vec<(u64, u32, u32)> = match &traced.inputs {
                            Some(Ok(geometries)) => vec![(
                                traced.source,
                                traced.flags & !UPDATE,
                                triangles_of(geometries),
                            )],
                            Some(Err((_, _, names))) => {
                                names.iter().map(|&name| (name, 0, 0)).collect()
                            }
                            None => Vec::new(),
                        };
                        for read in reads {
                            if read.0 != 0 && !built.contains(&read.0) && ahead.insert(read.0) {
                                wanted.push(read);
                            }
                        }
                        built.insert(traced.destination);
                    }
                }
                Record::Copy(_, _, to, from, _) => {
                    if *from != 0 && !built.contains(from) && ahead.insert(*from) {
                        wanted.push((*from, 0, 0));
                    }
                    built.insert(*to);
                }
                _ => {}
            }
        }
        wanted
            .into_iter()
            .map(|(at, flags, triangles)| {
                let mesh = self.nearest(triangles);
                self.used.insert(mesh);
                bottom_job(at, flags, &self.meshes[mesh])
            })
            .collect()
    }

    /// The mesh whose triangles are nearest `triangles`.
    fn nearest(&self, triangles: u32) -> usize {
        (0..self.meshes.len())
            .min_by_key(|&at| self.meshes[at].triangle_count().abs_diff(triangles))
            .unwrap_or(0)
    }

    /// Replays frames drawn from the dice for `seconds` seconds, each like
    /// one of the runs' busiest; what it found, or why a frame failed.
    pub(super) fn stress(mut self, seconds: u64) -> Result<Found, String> {
        let until = std::time::Instant::now() + std::time::Duration::from_secs(seconds);
        while std::time::Instant::now() < until {
            let work = [
                u32::try_from(self.dice.below(24)).unwrap_or(0),
                u32::try_from(self.dice.below(3)).unwrap_or(0),
                u32::try_from(self.dice.below(3)).unwrap_or(0),
                u32::try_from(self.dice.below(3)).unwrap_or(0),
                1 + u32::try_from(self.dice.below(5)).unwrap_or(0),
                300 + u32::try_from(self.dice.below(800)).unwrap_or(0),
                u32::try_from(self.dice.below(20)).unwrap_or(0),
            ];
            self.frame(work)?;
        }
        Ok(self.end())
    }

    /// What the replay found once over: its counts against the card's as it
    /// began, its held builds let go.
    fn end(mut self) -> Found {
        budget::forget(FIRST_BLOCK, FIRST_BLOCK + BLOCKS * BLOCK_BYTES);
        afresh();
        let (unbuilt, stuck, held, _) = self.began;
        self.found.named_before_built = instances::unbuilt().wrapping_sub(unbuilt);
        self.found.stuck_chunks = timing::here().0 - stuck;
        self.found.held = budget::figures().1 - held;
        self.found
    }

    /// Records, sends and, as the mode says, runs one frame of `work`,
    /// judging what its lists read.
    fn frame(&mut self, work: [u32; 7]) -> Result<(), String> {
        crate::frame_begun();
        let calls = self.calls(work);
        let count = 2 + self.dice.place(4);
        let placed_calls = self.spread_calls(calls, count);
        self.frame_of(placed_calls, None)
    }

    /// Records `placed_calls`, a list's each, sends the lists in `order` or
    /// one drawn from the dice, and runs them as the mode says, judging what
    /// they read.
    fn frame_of(
        &mut self,
        placed_calls: Vec<Vec<Call>>,
        order: Option<Vec<usize>>,
    ) -> Result<(), String> {
        let count = placed_calls.len();
        let mut lists: Vec<HostList> = (0..count)
            .map(|_| HostList::fresh(self.host).map_err(|error| error.to_string()))
            .collect::<Result<_, _>>()?;
        ledger::start();
        let mut arrays: Vec<Vec<[u8; 64]>> = Vec::new();
        for (list, calls) in lists.iter_mut().zip(placed_calls) {
            for call in calls {
                self.record(list, call, &mut arrays);
            }
        }
        let pieces = 1 + self.dice.place(8);
        let filler = match &self.beside {
            Some(beside) => {
                let list = HostList::fresh(self.host).map_err(|error| error.to_string())?;
                beside.record(self.host, &list, pieces);
                Some(list)
            }
            None => None,
        };
        for list in &mut lists {
            list.close().map_err(|error| error.to_string())?;
        }
        let order = order.unwrap_or_else(|| self.order(count));
        for &at in &order {
            submitted(&mut lists[at]);
        }
        self.judge(&lists, &order);
        ledger::stop();
        self.found.frames += 1;
        self.found.lists += u32::try_from(count).unwrap_or(0);
        if self.mode != Mode::UnorderedJudged {
            self.ran(&lists, &order, filler, &arrays)?;
        }
        for list in lists {
            list.recycle();
        }
        self.found.card_mib = self.found.card_mib.max(super::card_bytes() >> 20);
        let (stuck_here, longest) = timing::here();
        let stuck = self.sending.watch == Watch::Strict && stuck_here > self.began.1;
        if stuck || (longest > LONGEST_NANOS && longest > self.began.3) {
            return Err(format!(
                "a chunk kept the card past {} ms in frame {}, the longest {} ms, host structures at {} MiB",
                if stuck {
                    250
                } else {
                    LONGEST_NANOS / 1_000_000
                },
                self.found.frames,
                longest / 1_000_000,
                super::card_bytes() >> 20
            ));
        }
        Ok(())
    }

    /// Spreads `calls` over `count` lists: each bottom level's call and
    /// copy on one drawn from the dice, the top levels together on one.
    fn spread_calls(&mut self, calls: Vec<Call>, count: usize) -> Vec<Vec<Call>> {
        let mut tops = Vec::new();
        let mut placed_calls: Vec<Vec<Call>> = (0..count).map(|_| Vec::new()).collect();
        for call in calls {
            match call {
                Call::Jobs(jobs, false) if jobs.iter().all(is_top) => tops.extend(jobs),
                other => {
                    let at = self.dice.place(count);
                    placed_calls[at].push(other);
                }
            }
        }
        let last = self.dice.place(count);
        placed_calls[last].push(Call::Jobs(tops, false));
        placed_calls
    }

    /// Runs `lists` on the card in `order`, the title memory the frame
    /// reads brought up first, from the arrays of instances `arrays`: with
    /// the stress beside, each list of the game's compute queue offered to
    /// the second queue and placed by the rule for structure work, and the
    /// work of Ravana's own `filler` on the second queue; failed on a
    /// removal of the card or a second queue that never ends.
    fn ran(
        &mut self,
        lists: &[HostList],
        order: &[usize],
        filler: Option<HostList>,
        arrays: &[Vec<[u8; 64]>],
    ) -> Result<(), String> {
        for mesh in std::mem::take(&mut self.used) {
            self.meshes[mesh].bring_up(self.host);
        }
        for array in arrays {
            brought_up(self.host, address(array), bytes(array));
        }
        let mut main = Vec::new();
        let mut second = Vec::new();
        for &at in order {
            let offered = self.beside.is_some() && self.dice.chance(50);
            let holds = lists[at].structure_work().0 > 0;
            let routed = if offered {
                HostQueue::Second
            } else {
                HostQueue::Main
            };
            let queue = placed(routed, &Reach::of(std::iter::once(&lists[at]), &[]));
            if offered && holds {
                self.found.offered[0] += 1;
                if queue == HostQueue::Main {
                    self.found.offered[1] += 1;
                }
            }
            if queue == HostQueue::Second {
                second.push(lists[at].command_list());
            } else {
                main.push(lists[at].command_list());
            }
        }
        let mut filler = filler;
        if let Some(list) = filler.as_mut() {
            list.close().map_err(|error| error.to_string())?;
            second.push(list.command_list());
        }
        if let Some(beside) = self.beside.as_mut().filter(|_| !second.is_empty()) {
            self.found.beside += u32::try_from(second.len()).unwrap_or(0);
            beside.send(self.host, &second);
        }
        if !main.is_empty() {
            self.host
                .run_now(&main)
                .map_err(|error| error.to_string())?;
        }
        if self.beside.as_ref().is_some_and(|beside| !beside.waited()) {
            return Err(String::from(
                "the second queue did not end within five seconds",
            ));
        }
        if let Some(list) = filler {
            list.recycle();
        }
        match self.host.removed() {
            Some(why) => Err(format!("the card was removed: {why:#x}")),
            None => Ok(()),
        }
    }

    /// Records `call` on `list`, the instance arrays its top levels read
    /// kept in `arrays` until the frame ran.
    fn record(&mut self, list: &mut HostList, call: Call, arrays: &mut Vec<Vec<[u8; 64]>>) {
        match call {
            Call::Jobs(jobs, rehydrate) => {
                let jobs: Vec<Job> = jobs
                    .into_iter()
                    .map(|job| self.laid_out(job, arrays))
                    .collect();
                if !jobs.is_empty() {
                    called(self.host, list, jobs, rehydrate);
                }
            }
            Call::Copy(to, from, compact) => {
                record_copy(self.host, list, (to, from), (compact, None), None);
            }
            Call::GiveBack(block) => {
                whole_block_back(block);
                block_made(block, BLOCK_BYTES);
            }
            Call::Named(job, names) => {
                let job = named_out(job, &names, arrays);
                called(self.host, list, vec![job], false);
            }
            Call::Freed(memory) => given_back(memory),
            Call::Made(memory, size) => block_made(memory, size),
            Call::Released(start, bytes) => released(start, bytes),
        }
    }

    /// `job` with a top level's instances laid out in an array of its own
    /// kept in `arrays`, each naming a bottom level the replay asked for,
    /// an address in a block where nothing stands, or none, as the runs'
    /// instances named; a bottom level's as it is.
    fn laid_out(&mut self, job: Job, arrays: &mut Vec<Vec<[u8; 64]>>) -> Job {
        let Ok(Inputs::Top(Instances { count, .. })) = &job.inputs else {
            return job;
        };
        let count = *count;
        let array: Vec<[u8; 64]> = (0..count)
            .map(|_| {
                let named = match self.dice.below(10) {
                    0 => 0,
                    1..=3 => FIRST_BLOCK + self.dice.below(BLOCKS) * BLOCK_BYTES + 0x8000,
                    _ => self.any_bottom().map_or(0, |bottom| bottom.at),
                };
                instance(named)
            })
            .collect();
        let at = address(&array);
        arrays.push(array);
        Job {
            inputs: Ok(Inputs::Top(Instances {
                at,
                count,
                read: Vec::new(),
            })),
            ..job
        }
    }

    /// The calls of a frame asking `work`: the builds, with the stress by a
    /// chance in eight where the sending asks, a burst of one heavy build
    /// that spends the frame's share and the wide ones it asks, held with
    /// their inputs filling the
    /// ring, rehydrates, updates, copies, top levels with their instances,
    /// and a block of structures ended, as [`Spread::frame`] counts them.
    fn calls(&mut self, work: [u32; 7]) -> Vec<Call> {
        let [
            builds,
            rehydrates,
            updates,
            copies,
            tops,
            instances,
            given_back,
        ] = work;
        self.built_now.clear();
        let mut calls = Vec::new();
        let mut jobs = Vec::new();
        for _ in 0..builds {
            let mesh = self.dice.place(self.meshes.len() - self.great);
            jobs.push(self.build(false, mesh));
            if self.dice.chance(25) {
                calls.push(Call::Jobs(std::mem::take(&mut jobs), false));
            }
        }
        let bursting = self.sending.heavy || self.sending.wide > 0;
        if bursting && self.great > 1 && self.dice.chance(12) {
            let heavy = self.meshes.len() - self.great;
            if self.sending.heavy {
                jobs.push(self.build(false, heavy));
            }
            for _ in 0..self.sending.wide {
                let wide = heavy + 1 + self.dice.place(self.great - 1);
                jobs.push(self.build(false, wide));
            }
        }
        calls.push(Call::Jobs(std::mem::take(&mut jobs), false));
        let rebuilt: Vec<Job> = (0..rehydrates)
            .map(|_| {
                let mesh = self.dice.place(self.meshes.len() - self.great);
                self.build(true, mesh)
            })
            .collect();
        calls.push(Call::Jobs(rebuilt, true));
        if self.mode != Mode::UnorderedOnCard {
            for _ in 0..updates {
                if let Some(job) = self.update() {
                    calls.push(Call::Jobs(vec![job], false));
                }
            }
            for _ in 0..copies {
                if let Some((to, from, compact)) = self.copy() {
                    calls.push(Call::Copy(to, from, compact));
                }
            }
        }
        if given_back > 0 && self.dice.chance(u64::from(given_back.min(100))) {
            let block = self.dice.below(BLOCKS);
            let at = FIRST_BLOCK + block * BLOCK_BYTES;
            self.bottoms
                .retain(|bottom| bottom.at < at || bottom.at >= at + BLOCK_BYTES);
            self.next[usize::try_from(block).unwrap_or(0)] = 0;
            calls.push(Call::GiveBack(at));
        }
        let each = instances.checked_div(tops).unwrap_or(0);
        let tops: Vec<Job> = (0..tops)
            .map(|at| top_job(FIRST_TOP + u64::from(at % 8) * 0x10_0000, each.max(1)))
            .collect();
        calls.push(Call::Jobs(tops, false));
        calls
    }

    /// A bottom level to build of the mesh at `mesh`, at a new address or,
    /// by a chance in five and for every rehydrate, again at one asked for
    /// before; built for updates by a chance in three and to be compacted by
    /// one in four.
    fn build(&mut self, rehydrate: bool, mesh: usize) -> Job {
        let flags = match self.dice.below(12) {
            0..=3 => ALLOW_UPDATE,
            4..=6 => ALLOW_COMPACTION,
            _ => 0,
        };
        let again = (rehydrate || self.dice.chance(20)) && !self.bottoms.is_empty();
        let at = if again {
            self.any_bottom().map_or(0, |bottom| bottom.at)
        } else {
            self.fresh_address()
        };
        self.bottoms.retain(|bottom| bottom.at != at);
        self.bottoms.push(Bottom { at, mesh, flags });
        self.built_now.push(Bottom { at, mesh, flags });
        self.used.insert(mesh);
        bottom_job(at, flags, &self.meshes[mesh])
    }

    /// An update of a bottom level asked for built for updates, in place by
    /// a chance in two, else into a new address; none where there is none.
    fn update(&mut self) -> Option<Job> {
        let source = self.source(|bottom| bottom.flags & ALLOW_UPDATE != 0)?;
        let at = if self.dice.chance(50) {
            source.at
        } else {
            self.fresh_address()
        };
        self.used.insert(source.mesh);
        let mut job = bottom_job(at, ALLOW_UPDATE | UPDATE, &self.meshes[source.mesh]);
        job.source = source.at;
        if at != source.at {
            self.bottoms.push(Bottom { at, ..source });
        }
        Some(job)
    }

    /// A copy of a bottom level asked for into a new address, a compaction
    /// where it was built to be compacted; none where there is none.
    fn copy(&mut self) -> Option<(u64, u64, bool)> {
        let from = self.source(|_| true)?;
        let to = self.fresh_address();
        self.bottoms.push(Bottom { at: to, ..from });
        Some((to, from.at, from.flags & ALLOW_COMPACTION != 0))
    }

    /// A bottom level `fits` takes for an update's or a copy's source: by a
    /// chance in two one the frame asked to build so far, which another
    /// list may build, else one asked for at any time; none where none
    /// fits.
    fn source(&mut self, fits: impl Fn(&Bottom) -> bool) -> Option<Bottom> {
        let now = self.dice.chance(50);
        let pool = if now { &self.built_now } else { &self.bottoms };
        let candidates: Vec<Bottom> = pool.iter().copied().filter(|bottom| fits(bottom)).collect();
        let at = self.dice.place(candidates.len());
        candidates.get(at).copied()
    }

    /// One of the bottom levels asked for.
    fn any_bottom(&mut self) -> Option<Bottom> {
        let at = self.dice.place(self.bottoms.len());
        self.bottoms.get(at).copied()
    }

    /// A title address in a block drawn from the dice, the next there since
    /// the block was last given back, or round again once it is full.
    fn fresh_address(&mut self) -> u64 {
        let block = self.dice.place(self.next.len());
        let next = self.next[block];
        self.next[block] = (next + 1) % PER_BLOCK;
        FIRST_BLOCK + u64::try_from(block).unwrap_or(0) * BLOCK_BYTES + next * 0x1_0000
    }

    /// The send order of `count` lists: all shuffled where the sending asks
    /// it, else each neighbouring pair swapped by a chance in four.
    fn order(&mut self, count: usize) -> Vec<usize> {
        let mut order: Vec<usize> = (0..count).collect();
        if self.sending.shuffled {
            for at in (1..count).rev() {
                let other = self.dice.place(at + 1);
                order.swap(at, other);
            }
        } else {
            for at in 1..count {
                if self.dice.chance(25) {
                    order.swap(at - 1, at);
                }
            }
        }
        order
    }

    /// Judges what `lists` read, sent in `order`: each read of a structure
    /// a list sent before, or its own list before it, built; the rest
    /// counted.
    fn judge(&mut self, lists: &[HostList], order: &[usize]) {
        let noted = ledger::take();
        for &at in order {
            let number = lists[at].number();
            for access in noted.iter().filter(|access| access.list == number) {
                if access.write {
                    self.built.insert(access.stamp);
                } else if !self.built.contains(&access.stamp) {
                    self.found.unbuilt_reads += 1;
                }
            }
        }
    }
}

/// Spreads a stretch's counts over its frames, each frame taking its share.
struct Spread {
    /// The stretch.
    stretch: Stretch,
}

impl Spread {
    /// The spread of `stretch`.
    const fn new(stretch: Stretch) -> Self {
        Self { stretch }
    }

    /// The counts of frame `frame`: builds, rehydrates, updates, copies,
    /// top levels, their instances and structures ended.
    fn frame(&self, frame: u32) -> [u32; 7] {
        let frames = self.stretch.frames.max(1);
        let share = |total: u32| -> u32 {
            let at = |frame: u32| u64::from(total) * u64::from(frame) / u64::from(frames);
            u32::try_from(at(frame + 1) - at(frame)).unwrap_or(0)
        };
        let tops = share(self.stretch.tops);
        let each = self
            .stretch
            .instances
            .checked_div(self.stretch.tops)
            .unwrap_or(0);
        [
            share(self.stretch.builds),
            share(self.stretch.rehydrates),
            share(self.stretch.updates),
            share(self.stretch.copies),
            tops,
            tops * each,
            share(self.stretch.given_back),
        ]
    }
}

/// `job`, a top level, with its instances laid out in an array of its own
/// kept in `arrays`, naming `names` in turn, as a trace recorded them; a
/// bottom level's as it is.
fn named_out(job: Job, names: &[u64], arrays: &mut Vec<Vec<[u8; 64]>>) -> Job {
    let Ok(Inputs::Top(Instances { count, .. })) = &job.inputs else {
        return job;
    };
    let count = *count;
    let array: Vec<[u8; 64]> = (0..count)
        .map(|at| {
            let place = usize::try_from(at).unwrap_or(0) % names.len().max(1);
            instance(names.get(place).copied().unwrap_or(0))
        })
        .collect();
    let at = address(&array);
    arrays.push(array);
    Job {
        inputs: Ok(Inputs::Top(Instances {
            at,
            count,
            read: Vec::new(),
        })),
        ..job
    }
}

/// The triangles of a trace's bottom level of `geometries`.
fn triangles_of(geometries: &[super::record::Geometry]) -> u32 {
    geometries
        .iter()
        .map(|&(_, index_format, _, indices, vertices, ..)| {
            if index_format == 0 {
                vertices / 3
            } else {
                indices / 3
            }
        })
        .fold(0, u32::saturating_add)
}

/// The frame a trace's `record` was made in.
fn frame_of_record(record: &super::record::Record) -> u64 {
    use super::record::Record;
    match record {
        Record::Builds(frame, ..)
        | Record::Copy(frame, ..)
        | Record::Block(frame, ..)
        | Record::GivenBack(frame, ..)
        | Record::Sent(frame, ..)
        | Record::Released(frame, ..) => *frame,
    }
}

/// Whether `job` builds a top level.
fn is_top(job: &Job) -> bool {
    matches!(job.inputs, Ok(Inputs::Top(_)))
}

/// A bottom level at `destination` with the console's `flags`, of `mesh`.
fn bottom_job(destination: u64, flags: u32, mesh: &Mesh) -> Job {
    Job {
        destination,
        span: 4096,
        flags,
        source: 0,
        inputs: Ok(Inputs::Bottom(vec![mesh.triangles()])),
    }
}

/// A top level at `destination` of `count` instances, laid out when
/// recorded.
fn top_job(destination: u64, count: u32) -> Job {
    Job {
        destination,
        span: 4096,
        flags: 0,
        source: 0,
        inputs: Ok(Inputs::Top(Instances {
            at: 0,
            count,
            read: Vec::new(),
        })),
    }
}

/// An instance of the bottom level at title address `bottom`, with the
/// identity transform and every mask bit.
fn instance(bottom: u64) -> [u8; 64] {
    let mut instance = [0_u8; 64];
    for at in [0, 20, 40] {
        instance[at..at + 4].copy_from_slice(&1.0_f32.to_le_bytes());
    }
    instance[51] = 0xFF;
    instance[56..].copy_from_slice(&bottom.to_le_bytes());
    instance
}

/// The meshes of a replay from `seed`: `count` of up to a few hundred
/// triangles, one in eight of up to 32,000, a third read in place; then,
/// for the stress's bursts where `wide` is not 0, one heavy mesh of 200,000
/// triangles and `wide` meshes of 2,000 triangles over 60,000 vertices,
/// whose inputs are large and builds quick.
pub(super) fn meshes(seed: u64, count: usize, wide: usize) -> Vec<Mesh> {
    let mut dice = Dice::new(seed);
    let mut made: Vec<Mesh> = (0..count)
        .map(|at| {
            let triangles = if at % 8 == 0 {
                4_096 + u32::try_from(dice.below(28_000)).unwrap_or(0)
            } else {
                8 + u32::try_from(dice.below(500)).unwrap_or(0)
            };
            Mesh::new(&mut dice, triangles, at % 3 == 0)
        })
        .collect();
    if wide > 0 {
        made.push(Mesh::new(&mut dice, 200_000, false));
        made.extend((0..wide).map(|at| Mesh::wide(&mut dice, at % 2 == 0)));
    }
    made
}

/// The replay's blocks of structure memory given back, ending every
/// structure an earlier replay left in them, the held builds there let go,
/// and made again.
fn afresh() {
    for block in 0..BLOCKS {
        let at = FIRST_BLOCK + block * BLOCK_BYTES;
        block_made(at, BLOCK_BYTES);
        whole_block_back(at);
        block_made(at, BLOCK_BYTES);
    }
}

/// Gives back the block of structure memory at `block` with every
/// structure in it, as the title's arena does: the range standing at the
/// block's own address first, where one stands while the block holds
/// more, then the block, so the replay's blocks end whole as before
/// `RAVANA_RT_FIRST_RANGES` took the first apart; a block with nothing
/// there goes at the first, and the second then gives back nothing.
fn whole_block_back(block: u64) {
    given_back(block);
    given_back(block);
}

/// Tells the card's failure `text` on the tests' error output, the loss
/// report with it, and ends the process, as no test can go on without the
/// card.
#[expect(
    clippy::print_stderr,
    reason = "a test process has no log to tell the loss report in"
)]
fn told_and_ended(text: &str) -> ! {
    eprintln!("the card failed: {text}");
    std::process::exit(102)
}

/// Runs `replay` in `mode` on the card's host in the tests' turn at it,
/// with Ravana's own compactions asked and names resolved as `mode` says;
/// the debug layer's words, when it is on and said any, fail it; none
/// without a card that answers DXR 1.1.
pub(super) fn on_the_card(
    mode: Mode,
    replay: impl FnOnce(&Host) -> Result<Found, String>,
) -> Option<Result<Found, String>> {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let host = crate::host::host()?;
    crate::rays::dxr_1_1()?;
    let _ = crate::failure::on_failure(told_and_ended);
    OWN_TESTED.set(true);
    UNORDERED_TESTED.set(mode != Mode::Ordered);
    let found = replay(host);
    UNORDERED_TESTED.set(false);
    OWN_TESTED.set(false);
    if let Some(words) = crate::removal::layer_messages(host.device()) {
        return Some(Err(format!("the debug layer said: {words}")));
    }
    Some(found)
}
