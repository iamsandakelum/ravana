//! What submissions cost, for spec 03 3.16's frame-rate line: the
//! processor time a submission takes before its lists go to the card,
//! within it the copies of title memory brought up and sent to card sides
//! and the textures staged for upload with their bytes, the time the card
//! takes to run the lists, and the time and bytes of bringing back what
//! shaders wrote, with the indirect executions recorded; and what held a
//! frame: the staging of uploads a submission waited for, the work queues
//! held for signals, and the draws and dispatches held for their
//! pipelines. Each is counted where it happens and taken by the line once
//! a second. The preparing is told again in its parts, on a line of its
//! own, so a slow frame names what the submitting thread spent it on.

use std::cell::Cell;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use super::meter::Figures;

/// A kind of cost.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cost {
    /// A submission on the processor before its lists go to the card.
    Preparing,
    /// Title memory brought up into its copies and sent to card sides.
    Copies,
    /// Textures staged for upload.
    Textures,
    /// The card running the lists, waited for.
    Card,
    /// What shaders wrote brought back to title memory.
    CopyBack,
    /// Work a queue held for a signal, from held to let go.
    SignalHold,
    /// Draws and dispatches held for their pipelines, summed over the
    /// threads that waited, so a frame's may pass the frame's length.
    PipelineHold,
}

/// The kinds counted.
const KINDS: usize = 7;

/// A part of a submission's preparing, on the submitting thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    /// The sweep of the card's room.
    Sweep,
    /// The write log asked about what the lists bring up to date, and its
    /// standing answer ended.
    WatchAsk,
    /// Copies brought up to date from title memory.
    Refresh,
    /// The title's own copies of its memory.
    TitleCopies,
    /// Fills and expansions the lists asked for.
    Fills,
    /// The descriptor records' rounds, waited for, or run here when they
    /// are not aside.
    RoundWait,
    /// What changed on PC sides sent to card sides.
    Send,
    /// Pieces hashed anew after the send, and copies first declared
    /// written hashed whole.
    Rehash,
    /// The declared ranges of copies without card sides kept as they were.
    Snapshots,
    /// The lead-in lists, with their uploads staged.
    LeadIns,
    /// Slots made again for textures that came in or stood in.
    Remakes,
    /// Waits for flights in the air to land: for what a submission reads,
    /// for stale bytes under their writes, and for the sweep.
    FlightWaits,
    /// Clearing the way for the lists, its flight waits left out: what the
    /// submission reaches worked out, and the steps on the card planned
    /// and recorded.
    Clearing,
    /// The plans of what the lists' shaders write, their sends, rehashes
    /// and snapshots left out, with the read-back objects' copies behind
    /// the lists.
    Plans,
    /// What goes ahead of the lists: the clamps' budgets, the buffer
    /// objects used under open locks, the registry's and the streamed
    /// levels' sends and the takes' overlays.
    Ahead,
    /// The lists put on the queue with their stamps and compares, and the
    /// submission sent into the flights' line.
    Queueing,
}

/// The parts counted.
pub const PARTS: usize = 16;

thread_local! {
    /// The microseconds of preparing's parts counted on this thread, which
    /// a part around them leaves out, [`timed_outer`].
    static PARTED: Cell<u64> = const { Cell::new(0) };
}

#[cfg(test)]
thread_local! {
    /// What was counted on this thread since the last [`take_own`], the
    /// microseconds and bytes of each kind and the microseconds of each
    /// part of preparing, for a test that must see only its own.
    static OWN: Cell<Taken> = const {
        Cell::new(Taken {
            micros: [0; KINDS],
            bytes: [0; KINDS],
            parts: [0; PARTS],
            indirect: 0,
        })
    };
}

/// Microseconds counted of each kind since the last take.
static MICROS: [AtomicU64; KINDS] = [const { AtomicU64::new(0) }; KINDS];

/// Bytes counted of each kind since the last take.
static BYTES: [AtomicU64; KINDS] = [const { AtomicU64::new(0) }; KINDS];

/// Microseconds counted of each part of preparing since the last take.
static PART_MICROS: [AtomicU64; PARTS] = [const { AtomicU64::new(0) }; PARTS];

/// The indirect executions recorded as of the last take.
static INDIRECT_TAKEN: AtomicU64 = AtomicU64::new(0);

/// `elapsed` in whole microseconds.
fn micros(elapsed: Duration) -> u64 {
    u64::try_from(elapsed.as_micros()).unwrap_or(u64::MAX)
}

/// Counts `elapsed` and `bytes` of `cost`, on this thread too in tests.
pub fn add(cost: Cost, elapsed: Duration, bytes: u64) {
    let at = cost as usize;
    let spent = micros(elapsed);
    if spent != 0 {
        MICROS[at].fetch_add(spent, Ordering::Relaxed);
        if cost == Cost::PipelineHold {
            ravana_core::held::add(ravana_core::held::Held::Pipelines, spent);
        }
    }
    if bytes != 0 {
        BYTES[at].fetch_add(bytes, Ordering::Relaxed);
    }
    #[cfg(test)]
    OWN.with(|own| {
        let mut counted = own.get();
        counted.micros[at] = counted.micros[at].saturating_add(spent);
        counted.bytes[at] = counted.bytes[at].saturating_add(bytes);
        own.set(counted);
    });
}

/// Counts `elapsed` of preparing's `part`.
pub fn add_part(part: Part, elapsed: Duration) {
    add_part_micros(part, micros(elapsed));
}

/// Counts `spent` microseconds of preparing's `part`, on this thread too.
fn add_part_micros(part: Part, spent: u64) {
    if spent != 0 {
        PART_MICROS[part as usize].fetch_add(spent, Ordering::Relaxed);
        PARTED.with(|parted| parted.set(parted.get().saturating_add(spent)));
        #[cfg(test)]
        OWN.with(|own| {
            let mut counted = own.get();
            counted.parts[part as usize] = counted.parts[part as usize].saturating_add(spent);
            own.set(counted);
        });
    }
}

/// What was counted on this thread since the last call, the microseconds
/// and bytes of each kind and the microseconds of each part of preparing,
/// what other threads count and take left out; it starts again from
/// nothing.
#[cfg(test)]
pub(crate) fn take_own() -> Taken {
    OWN.with(|own| own.replace(Taken::default()))
}

/// Runs `work`, counting as preparing's `part` its time less the parts
/// counted within it on this thread, so a part around others counts only
/// its own; its result.
pub fn timed_outer<T>(part: Part, work: impl FnOnce() -> T) -> T {
    let started = Instant::now();
    let before = PARTED.with(Cell::get);
    let result = work();
    let within = PARTED.with(Cell::get).saturating_sub(before);
    add_part_micros(part, micros(started.elapsed()).saturating_sub(within));
    result
}

/// Runs `work`, counting its time as preparing's `part`; its result.
pub fn timed<T>(part: Part, work: impl FnOnce() -> T) -> T {
    let started = Instant::now();
    let result = work();
    add_part(part, started.elapsed());
    result
}

/// The microseconds and bytes of each kind counted between two takes, in
/// the order of [`Cost`], the microseconds of each part of preparing, in
/// the order of [`Part`], and the indirect executions recorded between
/// them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Taken {
    /// Microseconds of each kind.
    pub micros: [u64; KINDS],
    /// Bytes of each kind.
    pub bytes: [u64; KINDS],
    /// Microseconds of each part of preparing.
    pub parts: [u64; PARTS],
    /// Indirect executions.
    pub indirect: u64,
}

/// What was counted since the last take, the counts starting again.
pub fn take() -> Taken {
    let indirect = crate::draw::run::indirect_executions();
    let swap = |count: &AtomicU64| count.swap(0, Ordering::Relaxed);
    Taken {
        micros: MICROS.each_ref().map(swap),
        bytes: BYTES.each_ref().map(swap),
        parts: PART_MICROS.each_ref().map(swap),
        indirect: indirect.saturating_sub(INDIRECT_TAKEN.swap(indirect, Ordering::Relaxed)),
    }
}

impl Taken {
    /// The milliseconds and megabytes a frame of `cost` over `frames`
    /// frames; nothing over none.
    #[expect(
        clippy::cast_precision_loss,
        reason = "a second's microseconds and bytes are far below 2^52"
    )]
    pub fn per_frame(&self, cost: Cost, frames: u64) -> (f64, f64) {
        if frames == 0 {
            return (0.0, 0.0);
        }
        let at = cost as usize;
        let frames = frames as f64;
        (
            self.micros[at] as f64 / 1_000.0 / frames,
            self.bytes[at] as f64 / f64::from(1_u32 << 20) / frames,
        )
    }

    /// Fills the cost figures of `figures` for `frames` frames: preparing
    /// and its parts, copies, textures, the card, copying back, the
    /// indirect executions and what held a frame, uploads by their
    /// staging, signals and pipelines, each a frame.
    #[expect(
        clippy::cast_precision_loss,
        reason = "a second's microseconds and indirect executions are far below 2^52"
    )]
    pub fn fill(&self, figures: &mut Figures, frames: u64) {
        figures.preparing = self.per_frame(Cost::Preparing, frames).0;
        figures.copies = self.per_frame(Cost::Copies, frames);
        figures.textures = self.per_frame(Cost::Textures, frames);
        figures.card = self.per_frame(Cost::Card, frames).0;
        figures.copying_back = self.per_frame(Cost::CopyBack, frames);
        figures.held = (
            self.per_frame(Cost::Textures, frames).0,
            self.per_frame(Cost::SignalHold, frames).0,
            self.per_frame(Cost::PipelineHold, frames).0,
        );
        if frames == 0 {
            figures.parts = [0.0; PARTS];
            figures.indirect = 0.0;
            return;
        }
        let frames = frames as f64;
        figures.parts = self.parts.map(|micros| micros as f64 / 1_000.0 / frames);
        figures.indirect = self.indirect as f64 / frames;
    }
}
