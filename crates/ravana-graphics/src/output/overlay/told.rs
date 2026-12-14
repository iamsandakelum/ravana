//! What the once-a-second lines beside the meter's hand the panels while
//! the full panel or the extended figures show: the write log's questions
//! asked ahead of submissions, the pacing of ray-tracing structure work,
//! the host's two queues, the sends ahead of a submission's lists and the
//! passes promised to submissions, the fed heap's copies before and after
//! merging, the title's barriers by kind with the GPU time at them, the
//! slots kept on their old pictures, the texture views standing in for
//! uploads to come, the held slots made again, the missed slots and the
//! blank streamed-texture slots that submissions met, the staged views
//! found and made, the scratch slots refused, the
//! clamps' buffers kept, the levels streamed textures are asked below the
//! game's choice with what their drop earned, the level drops' textures
//! made ahead of the drain and left to it, and the work beside the line:
//! the write watch's kernel calls outside the submissions' queries with the
//! caller that took most, the heap buffer passes, the read-back objects'
//! landings, the relay's and the sweep's waits, the room's sweeps and the
//! kept heaps made and let go, the console instructions emulated for the
//! game, and the audio workers' time; and the submission line's gaps, the
//! card idle between flights and what freed the line; each set written
//! whole by the line that counts it, a few stores once a second, and read
//! whole by the overlay's thread. The ray-tracing structures' counts and
//! the workers a hold of the title added are read where they are kept,
//! atomics and the card's tally, never under a lock.

use super::whole::Whole;
use crate::list::barrier::counts::COUNTED;
use crate::list::barrier::scopes::MOVE_KINDS;
use crate::queue::line::{FREED, STANDINGS};

/// The questions asked ahead, a frame: the spans that stood as covered,
/// those asked there, and the milliseconds waited for answers.
static ASKED: Whole<3> = Whole::new();

/// The pacing of structure work: the most found in the air and the
/// milliseconds a frame waited for room.
static PACING: Whole<2> = Whole::new();

/// The host's two queues, a frame: runs on the main and the second queue,
/// compute runs whose own sends went on the main one, then the waits put
/// for the other queue by reason.
static QUEUES: Whole<8> = Whole::new();

/// The milliseconds a frame the buffer objects' and the fed heap's sends
/// took ahead of a submission's lists.
static SENDS: Whole<2> = Whole::new();

/// The passes of sends promised to submissions, a frame.
static PROMISED: Whole<1> = Whole::new();

/// Fed heap copies per frame: taken by sends, and uploaded after merging.
static FED: Whole<2> = Whole::new();

/// Title barrier counts per frame, in the order of
/// [`crate::list::barrier::counts::Counted`].
static BARRIERS: Whole<COUNTED> = Whole::new();

/// GPU milliseconds per frame at the title's barriers, between work and
/// before a list's first work, from the card-time stamps.
static BARRIER_GPU: Whole<2> = Whole::new();

/// The textures the lists moved by legacy barriers per frame, in the order
/// of [`MOVE_KINDS`].
static MOVES: Whole<MOVE_KINDS> = Whole::new();

/// Ravana's barriers for records run as made per frame: right behind one
/// of the title's, and alone among work.
static MADE: Whole<2> = Whole::new();

/// The slots kept on what they showed now.
static HOLDS: Whole<1> = Whole::new();

/// Per frame: texture views standing in for uploads and held slots made
/// again. Per submission: missed slots on average and at most, and blank
/// slots of streamed textures on average. Per frame again: slots the game
/// gave to another streamed texture while one alike showed there.
static STANDING: Whole<6> = Whole::new();

/// The staged views made, found and ended, those ended idle and those ended
/// as the memory table's answers moved, a frame.
static STAGED: Whole<5> = Whole::new();

/// The scratch slots' takes refused and those that waited, in the last
/// minute.
static SCRATCH: Whole<2> = Whole::new();

/// The mebibytes of the clamps' buffers kept for the next lists.
static CLAMPS: Whole<1> = Whole::new();

/// The write watch's kernel calls outside the submissions' queries, a
/// frame: their milliseconds, and the place among [`WATCH_CALLERS`] of the
/// caller whose calls took most, past the last for one not named there.
static WATCH: Whole<2> = Whole::new();

/// The heap buffer passes, a frame: their milliseconds whole and the slots
/// they looked at; then the moves of the memory table's answers over all
/// memory a second.
static PASSES: Whole<3> = Whole::new();

/// The write locks' closes on buffer objects handed to helpers per frame,
/// then the milliseconds per frame the game's threads and the submissions
/// spent taking or waiting for them.
static CLOSES: Whole<3> = Whole::new();

/// Lists queued per frame: all of them and the lead-ins. Then the queue
/// calls per frame.
static QUEUED: Whole<3> = Whole::new();

/// Present age: the mean milliseconds from the title's present call until
/// the work before it had landed, then the most in the second.
static AGES: Whole<2> = Whole::new();

/// Lead-in staging per frame: milliseconds, checks on the wide helpers,
/// and the longest check of the second in milliseconds.
static STAGING: Whole<3> = Whole::new();

/// Milliseconds per frame the staging checks spent in the write-log
/// check.
static CHECKS: Whole<1> = Whole::new();

/// The read-back objects' landings a frame and their milliseconds, then
/// the closes of locks on them the game's threads judged a frame and their
/// milliseconds.
static LANDINGS: Whole<4> = Whole::new();

/// The relay's milliseconds a frame landing flights, the milliseconds from
/// its taking a batch to a signal of it set, on average, the milliseconds
/// a frame the line waited while the flights held as many lists as it
/// lets fly, those it waited for them to land for the sweep, and the
/// objects let go and not dropped yet.
static RELAY: Whole<5> = Whole::new();

/// The figures [`GAPS`] holds: the card's gaps' milliseconds and the
/// longest, the line's stands' milliseconds by what freed them, those
/// within the card's gaps, and the mixed parks' milliseconds under each
/// standing.
const GAP_FIGURES: usize = 2 + 2 * FREED + STANDINGS;

/// The submission line's gaps, a frame, as [`GAP_FIGURES`] lists them.
static GAPS: Whole<GAP_FIGURES> = Whole::new();

/// The room's sweeps a second, a sweep's milliseconds, their milliseconds
/// a frame, and the part that took most by its place among
/// [`SWEEP_PARTS`], past them for none.
static SWEEP: Whole<4> = Whole::new();

/// The kept heaps buffers are cut from made a second, and those let go.
static HEAPS: Whole<2> = Whole::new();

/// The state sets of the binds and the title's fixed-function calls a
/// frame, and those left unsent as the list held them already.
static STATES: Whole<2> = Whole::new();

/// The parts of the room's sweep as the panels name them, in the order
/// the sweep times them.
pub(super) const SWEEP_PARTS: [&str; 8] = [
    "FIGURES", "BLOCKS", "COPIES", "REGISTRY", "WINDOWS", "POOLS", "HEAPS", "LINES",
];

/// The callers of the write watch's kernel calls the panels name: as each
/// names itself asking, and as the panels show it.
pub(super) const WATCH_CALLERS: [(&str, &str); 10] = [
    ("round", "DESCRIPTOR ROUNDS"),
    ("address", "ADDRESSES"),
    ("merge", "MERGES"),
    ("refresh", "REFRESHES"),
    ("uploaded", "UPLOADS"),
    ("ahead read", "READS AHEAD"),
    ("ahead check", "AHEAD CHECKS"),
    ("texture due", "TEXTURES DUE"),
    ("staged batch", "STAGED BATCHES"),
    ("refresh batch", "REFRESH BATCHES"),
];

/// Takes the room's `sweeps` a second, a sweep's milliseconds, `each`,
/// their milliseconds a `frame`, and the part that took most, `top`, by
/// its place in the sweep's order, none for none.
#[expect(clippy::cast_precision_loss, reason = "a place among eight parts")]
pub fn sweep_second(sweeps: f64, each: f64, frame: f64, top: Option<usize>) {
    if super::figures_shown() {
        let place = top.map_or(f64::from(u8::MAX), |at| at as f64);
        SWEEP.write(&[sweeps, each, frame, place]);
    }
}

/// Takes the state sets of the binds and the title's fixed-function calls
/// a frame, `sets`, and those left unsent as the list held them already.
pub fn states_second(sets: f64, unsent: f64) {
    if super::figures_shown() {
        STATES.write(&[sets, unsent]);
    }
}

/// Takes the kept heaps buffers are cut from `made` in the meter's second
/// and those let go, `gone`.
#[expect(clippy::cast_precision_loss, reason = "a second's heaps are few")]
pub fn heaps_second(made: u64, gone: u64) {
    if super::figures_shown() {
        HEAPS.write(&[made as f64, gone as f64]);
    }
}

/// The levels streamed textures are asked below the game's choice and the
/// mebibytes their drop earned.
static DETAIL: Whole<2> = Whole::new();

/// The level drops' textures made ahead of the drain and those left to it,
/// a second.
static DROPS: Whole<2> = Whole::new();

/// Console instructions emulated for the game, per frame: faults and
/// handler milliseconds.
static CONSOLE: Whole<2> = Whole::new();

/// Takes the console instructions emulated per frame: `faults` and the
/// handler's `milliseconds`.
pub fn console_second(faults: f64, milliseconds: f64) {
    if super::figures_shown() {
        CONSOLE.write(&[faults, milliseconds]);
    }
}

/// The audio workers in the last second: busy milliseconds and late DSP
/// blocks.
static AUDIO: Whole<2> = Whole::new();

/// Takes the audio workers' busy `milliseconds` in the last second and the
/// DSP blocks that completed `late`.
#[expect(clippy::cast_precision_loss, reason = "a second's late blocks are few")]
pub fn audio_second(milliseconds: f64, late: u64) {
    if super::figures_shown() {
        AUDIO.write(&[milliseconds, late as f64]);
    }
}

/// Takes the questions asked ahead of submissions, a frame: the spans that
/// stood as `covered`, those asked `there`, and the milliseconds `waited`
/// for answers still being asked.
pub fn asked_second(covered: f64, there: f64, waited: f64) {
    if super::figures_shown() {
        ASKED.write(&[covered, there, waited]);
    }
}

/// Takes the pacing of ray-tracing structure work: the most found `in_air`
/// before a submission and the milliseconds a frame `waited` for room.
pub fn pacing_second(in_air: f64, waited: f64) {
    if super::figures_shown() {
        PACING.write(&[in_air, waited]);
    }
}

/// Takes the host's two queues a frame, `counts` in the order their line
/// tells them: runs on the main and the second queue, compute runs whose
/// own sends went on the main one, and the waits for the other queue for
/// a compute run behind the main queue, a main run meeting a compute run,
/// a memory wait passed, a game queue's order and Ravana's own work.
pub fn queues_second(counts: &[f64; 8]) {
    if super::figures_shown() {
        QUEUES.write(counts);
    }
}

/// Takes the milliseconds a frame the buffer objects' sends, or their
/// sweep alone, and the fed heap's, or the promise of the sender's next
/// pass, took ahead of a submission's lists.
pub fn sends_second(objects: f64, feed: f64) {
    if super::figures_shown() {
        SENDS.write(&[objects, feed]);
    }
}

/// Takes the passes of sends promised to submissions, a frame.
pub fn promised_second(promised: f64) {
    if super::figures_shown() {
        PROMISED.write(&[promised]);
    }
}

/// Stores fed heap copies per frame: `taken` by sends, and `sent` after
/// merging.
pub fn fed_second(taken: f64, sent: f64) {
    if super::figures_shown() {
        FED.write(&[taken, sent]);
    }
}

/// Stores the title barrier counts per frame, `per`.
pub fn barriers_second(per: [f64; COUNTED]) {
    if super::figures_shown() {
        BARRIERS.write(&per);
    }
}

/// Stores the GPU milliseconds per frame at the title's barriers:
/// `between` work and before a list's `first` work.
pub fn barrier_gpu_second(between: f64, first: f64) {
    if super::figures_shown() {
        BARRIER_GPU.write(&[between, first]);
    }
}

/// Stores the textures the lists moved by legacy barriers per frame, `per`
/// in the order of [`MOVE_KINDS`].
pub fn moves_second(per: [f64; MOVE_KINDS]) {
    if super::figures_shown() {
        MOVES.write(&per);
    }
}

/// Stores Ravana's barriers for records run as made per frame: `behind`
/// one of the title's, and `alone` among work.
pub fn made_second(behind: f64, alone: f64) {
    if super::figures_shown() {
        MADE.write(&[behind, alone]);
    }
}

/// Takes the slots kept on their old pictures while their new copies wait
/// to be filled, `held` now.
pub fn holds_second(held: f64) {
    if super::figures_shown() {
        HOLDS.write(&[held]);
    }
}

/// Takes the texture views made a frame over copies not on the card where
/// other lists may read them, `shown`, which the slots waiting for their
/// copies keep at none, the held slots made again a frame once their
/// copies were on the card, `made_again`, the slots the game gave a frame
/// to another streamed texture while one alike showed there, `others`,
/// and `blank`: the missed slots a submission met, on average and at
/// most, and the blank slots of streamed textures it met, on average.
pub fn standing_second((shown, made_again, others): (f64, f64, f64), blank: (f64, f64, f64)) {
    if super::figures_shown() {
        STANDING.write(&[shown, made_again, blank.0, blank.1, blank.2, others]);
    }
}

/// Takes the staged views `made` and `found` a frame for the tables read
/// through lists, and those ended: all of them, those no list asked for in
/// eight frames and those whose memory table answers moved.
pub fn staged_second(made: f64, found: f64, [ended, idle, moved]: [f64; 3]) {
    if super::figures_shown() {
        STAGED.write(&[made, found, ended, idle, moved]);
    }
}

/// Takes the scratch slots' takes `refused` and those that `waited` for
/// slots to come back, in the last minute.
pub fn scratch_minute(refused: f64, waited: f64) {
    if super::figures_shown() {
        SCRATCH.write(&[refused, waited]);
    }
}

/// Takes the `bytes` of the clamps' buffers kept for the next lists.
#[expect(
    clippy::cast_precision_loss,
    reason = "the kept mebibytes are far below 2^52"
)]
pub fn clamps_kept(bytes: u64) {
    if super::figures_shown() {
        CLAMPS.write(&[(bytes >> 20) as f64]);
    }
}

/// Takes the write watch's kernel calls outside the submissions' queries,
/// a frame: their milliseconds `ms`, and `top`, the name of the caller
/// whose calls took most as it named itself asking, empty for none.
#[expect(clippy::cast_precision_loss, reason = "a place among ten callers")]
pub fn watch_second(ms: f64, top: &str) {
    if super::figures_shown() {
        let place = WATCH_CALLERS
            .iter()
            .position(|&(name, _)| name == top)
            .unwrap_or(WATCH_CALLERS.len());
        WATCH.write(&[ms, place as f64]);
    }
}

/// Takes the heap buffer passes a frame: their milliseconds whole `ms`
/// and the `slots` they looked at; and the moves of the memory table's
/// answers over all memory a second, `everywhere`.
pub fn passes_second(ms: f64, slots: f64, everywhere: f64) {
    if super::figures_shown() {
        PASSES.write(&[ms, slots, everywhere]);
    }
}

/// Takes the write locks' closes on buffer objects handed to helpers per
/// frame, `aside`, and the milliseconds per frame the game's threads and
/// the submissions spent taking or waiting for them, `(game_ms, line_ms)`.
pub fn closes_second(aside: f64, (game_ms, line_ms): (f64, f64)) {
    if super::figures_shown() {
        CLOSES.write(&[aside, game_ms, line_ms]);
    }
}

/// Takes the lists queued per frame, `all`, the lead-ins among them,
/// `leads`, and the queue calls per frame, `calls`.
pub fn queued_second(all: f64, leads: f64, calls: f64) {
    if super::figures_shown() {
        QUEUED.write(&[all, leads, calls]);
    }
}

/// Takes the present age: the mean milliseconds `mean` from the title's
/// present call until the work before it had landed, and the most `most`.
pub fn ages_second(mean: f64, most: f64) {
    if super::figures_shown() {
        AGES.write(&[mean, most]);
    }
}

/// Takes the lead-in staging milliseconds per frame `ms`, the checks per
/// frame on the wide helpers `checks`, and the longest check of the
/// second in milliseconds `longest`.
pub fn staging_second(ms: f64, checks: f64, longest: f64) {
    if super::figures_shown() {
        STAGING.write(&[ms, checks, longest]);
    }
}

/// Takes the milliseconds per frame the staging checks spent in the
/// write-log check.
pub fn checks_second(due_ms: f64) {
    if super::figures_shown() {
        CHECKS.write(&[due_ms]);
    }
}

/// Takes the read-back objects' landings a frame and their milliseconds,
/// `(landings, ms)`, and the closes of locks on them the game's threads
/// judged a frame and their milliseconds, `(closes, close_ms)`.
pub fn landings_second((landings, ms): (f64, f64), (closes, close_ms): (f64, f64)) {
    if super::figures_shown() {
        LANDINGS.write(&[landings, ms, closes, close_ms]);
    }
}

/// Takes the relay's milliseconds a frame `landing` flights, the `lag`
/// from its taking a batch to a signal of it set, on average, the
/// milliseconds a frame the line waited while the flights held as many
/// lists as it lets fly, `crowded`, those it waited for them to land for
/// the sweep, `sweep`, and the objects let go and not dropped yet,
/// `to_free`.
pub fn relay_second(landing: f64, lag: f64, crowded: f64, sweep: f64, to_free: f64) {
    if super::figures_shown() {
        RELAY.write(&[landing, lag, crowded, sweep, to_free]);
    }
}

/// Takes the submission line's gaps a frame: the card's gaps' `idle`
/// milliseconds and the `longest` gap's, the line's stands' milliseconds
/// by what `freed` them, those within the card's gaps, `freed_card`, and
/// the `mixed` parks' milliseconds under each standing among their
/// queues' first entries.
pub fn gaps_second(
    (idle, longest): (f64, f64),
    freed: [f64; FREED],
    freed_card: [f64; FREED],
    mixed: [f64; STANDINGS],
) {
    if super::figures_shown() {
        let mut figures = [0.0; GAP_FIGURES];
        let all = [idle, longest]
            .into_iter()
            .chain(freed)
            .chain(freed_card)
            .chain(mixed);
        for (slot, value) in figures.iter_mut().zip(all) {
            *slot = value;
        }
        GAPS.write(&figures);
    }
}

/// Takes the level drops' textures made ahead of the drain in the last
/// second, `ahead`, and those left to it, `left`.
pub fn drops_second(ahead: f64, left: f64) {
    if super::figures_shown() {
        DROPS.write(&[ahead, left]);
    }
}

/// Takes the `quarters` of a level streamed textures are asked below the
/// game's choice, four for each whole level, and the mebibytes `earned` by
/// their drop, the fall of the card's use or what it emptied inside the
/// blocks textures are cut from.
pub fn detail_second(quarters: u32, earned: u64) {
    if super::figures_shown() {
        DETAIL.write(&[
            f64::from(quarters) / 4.0,
            f64::from(u32::try_from(earned >> 20).unwrap_or(u32::MAX)),
        ]);
    }
}

/// Ravana's own holders of the PC's memory, in mebibytes, as the line on
/// the process's private memory tells them every ten seconds: its heap's
/// blocks alive, the streamed arena handed out, and the rest of
/// [`RamTold`] in its order.
static RAM: Whole<7> = Whole::new();

/// The streamed memory's pool in mebibytes: the game's own budget and the
/// budget it was given, set once before the game hands anything out.
static POOL: Whole<2> = Whole::new();

/// The streamed buffers' allotments: the memory their buffers hold, a
/// reserved buffer's tiles with memory, and the buffers whole, in
/// mebibytes.
static ALLOTMENTS: Whole<2> = Whole::new();

/// What ray tracing off lowers of the game's qualities, 1 where it does:
/// the structures', the global illumination's and the reflections'.
static RAYS_OFF: Whole<3> = Whole::new();

/// The pad in use by its place among [`Pad`]'s kinds, and 1 where it is
/// wireless.
static PAD: Whole<2> = Whole::new();

/// What the pad in use is, as the panel names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pad {
    /// The keyboard and mouse, no pad.
    Keyboard,
    /// An Xbox pad, or any XInput pad.
    Xbox,
    /// A DualShock 4.
    DualShock4,
    /// A DualSense or DualSense Edge.
    DualSense,
}

impl Pad {
    /// The kinds, in the order their places are told.
    const ALL: [Self; 4] = [
        Self::Keyboard,
        Self::Xbox,
        Self::DualShock4,
        Self::DualSense,
    ];

    /// The kind at `place` among [`Pad::ALL`]; none past them.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a place among four, told whole"
    )]
    fn at(place: f64) -> Option<Self> {
        Self::ALL.get(place as usize).copied()
    }

    /// Its place among [`Pad::ALL`].
    fn place(self) -> f64 {
        f64::from(self as u8)
    }
}

/// The mebibytes in `bytes`.
fn mib(bytes: u64) -> f64 {
    f64::from(u32::try_from(bytes >> 20).unwrap_or(u32::MAX))
}

/// 1 for `flag`, else 0.
fn one(flag: bool) -> f64 {
    f64::from(u8::from(flag))
}

/// Ravana's own holders of the PC's memory as the line on the process's
/// private memory tells them, in bytes; what lies in the working set is 0
/// where it was not looked at.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RamTold {
    /// Its heap's blocks alive.
    pub alive: u64,
    /// The streamed arena handed out.
    pub arena: u64,
    /// What its heap holds committed.
    pub committed: u64,
    /// The process's working set.
    pub resident: u64,
    /// What of its heap lies in the working set.
    pub resident_heap: u64,
    /// What of its kept heaps of the PC's memory does.
    pub resident_pc: u64,
    /// What of the streamed arena does.
    pub resident_arena: u64,
}

/// Takes Ravana's own holders of the PC's memory, `told`, as the line on
/// the process's private memory tells them.
pub fn ram_told(told: RamTold) {
    RAM.write(&[
        mib(told.alive),
        mib(told.arena),
        mib(told.committed),
        mib(told.resident),
        mib(told.resident_heap),
        mib(told.resident_pc),
        mib(told.resident_arena),
    ]);
}

/// Takes the streamed memory's pool: the game's `own` budget and the
/// `budget` it was given, in bytes.
pub fn pool_told(own: u64, budget: u64) {
    POOL.write(&[mib(own), mib(budget)]);
}

/// Takes the bytes the streamed buffers' allotments `held` in memory, a
/// reserved buffer's tiles with memory, and their buffers `whole`.
pub fn allotments_second(held: u64, whole: u64) {
    if super::figures_shown() {
        ALLOTMENTS.write(&[mib(held), mib(whole)]);
    }
}

/// Takes what ray tracing off lowers of the game's qualities to their
/// lowest: the `structures`', the global `illumination`'s and the
/// `reflections`'.
pub fn rays_off(structures: bool, illumination: bool, reflections: bool) {
    RAYS_OFF.write(&[one(structures), one(illumination), one(reflections)]);
}

/// Takes the pad in use, `pad`, wireless where `wireless`.
pub fn pad_told(pad: Pad, wireless: bool) {
    PAD.write(&[pad.place(), one(wireless)]);
}

/// What ray tracing off lowers of the game's qualities, as last told;
/// none before it was.
pub(super) fn rays_lowered() -> Option<Lowered> {
    RAYS_OFF
        .read()
        .map(|[structures, illumination, reflections]| Lowered {
            structures: structures > 0.5,
            illumination: illumination > 0.5,
            reflections: reflections > 0.5,
        })
}

/// The pad in use and whether it is wireless, as last told; none before
/// it was.
pub(super) fn pad() -> Option<(Pad, bool)> {
    PAD.read()
        .and_then(|[place, wireless]| Pad::at(place).map(|pad| (pad, wireless > 0.5)))
}

/// What ray tracing off lowers of the game's qualities to their lowest.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Lowered {
    /// The structures'.
    pub structures: bool,
    /// The global illumination's.
    pub illumination: bool,
    /// The reflections'.
    pub reflections: bool,
}

/// Ravana's own holders of the PC's memory, in mebibytes.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Ram {
    /// Its heap's blocks alive.
    pub alive: f64,
    /// The streamed arena handed out.
    pub arena: f64,
    /// The shader containers and translations its heap holds.
    pub shaders: f64,
    /// What its heap holds committed; 0 where unknown.
    pub committed: f64,
    /// The process's working set; 0 where it was not looked at.
    pub resident: f64,
    /// What of its heap lies in the working set.
    pub resident_heap: f64,
    /// What of its kept heaps of the PC's memory does.
    pub resident_pc: f64,
    /// What of the streamed arena does.
    pub resident_arena: f64,
}

/// The streamed memory's pool, in mebibytes.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct StreamPool {
    /// The game's own budget.
    pub own: f64,
    /// The budget it was given.
    pub budget: f64,
}

/// The streamed buffers' allotments, in mebibytes.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Allotments {
    /// The memory their buffers hold, a reserved buffer's tiles with memory.
    pub held: f64,
    /// The buffers whole.
    pub whole: f64,
}

/// Ravana's own holders as last told, with the shader table's holding now.
fn read_ram() -> Option<Ram> {
    let kept = crate::pipeline::kept();
    RAM.read().map(
        |[
            alive,
            arena,
            committed,
            resident,
            resident_heap,
            resident_pc,
            resident_arena,
        ]| Ram {
            alive,
            arena,
            shaders: mib(kept.container_bytes.saturating_add(kept.translation_bytes)),
            committed,
            resident,
            resident_heap,
            resident_pc,
            resident_arena,
        },
    )
}

/// The questions asked ahead of submissions, a frame.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Asked {
    /// The spans that stood as covered by an answer asked ahead.
    pub covered: f64,
    /// Those asked there and then.
    pub there: f64,
    /// The milliseconds waited for answers still being asked.
    pub waited: f64,
}

impl Asked {
    /// The share of the spans an answer asked ahead covered, in percent;
    /// none without spans.
    pub(super) fn covered_share(&self) -> Option<f64> {
        let spans = self.covered + self.there;
        (spans > 0.0).then(|| self.covered / spans * 100.0)
    }
}

/// The pacing of ray-tracing structure work.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Pacing {
    /// The most found in the air before a submission, in milliseconds.
    pub in_air: f64,
    /// The milliseconds a frame waited for room.
    pub waited: f64,
}

/// The host's two queues, a frame.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Queues {
    /// Runs on the main queue.
    pub main: f64,
    /// Runs on the second queue.
    pub second: f64,
    /// The waits for the other queue by reason, in the order of
    /// [`WHY_NAMES`].
    pub waits: [f64; 5],
}

/// The reasons a run waited for the other queue, as the panels name them:
/// a compute run behind the main queue, a main run meeting a compute run,
/// a memory wait passed, a game queue's order and Ravana's own work.
pub(super) const WHY_NAMES: [&str; 5] = ["BEHIND", "MET", "PASSED", "ORDER", "OWN"];

impl Queues {
    /// The waits for the other queue, a frame, of every reason.
    pub(super) fn all_waits(&self) -> f64 {
        self.waits.iter().sum()
    }
}

/// Title barriers per frame.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Barriers {
    /// Barrier calls and syncs.
    pub calls: f64,
    /// UAV waits.
    pub uav: f64,
    /// Transitions.
    pub transitions: f64,
    /// Aliasing barriers.
    pub aliasing: f64,
    /// Full barriers.
    pub full: f64,
    /// Calls merged into held barriers.
    pub merged: f64,
    /// Entries dropped as ordering nothing, and cache syncs passed over.
    pub dropped: f64,
    /// Barrier calls recorded on the PC lists.
    pub recorded: f64,
    /// Held barriers that met a state call before any work.
    pub after_state: f64,
    /// Calls merged into held barriers after a state call.
    pub past_state: f64,
    /// GPU milliseconds at barriers between work and before a list's first
    /// work, when the card-time stamps are on.
    pub gpu: Option<(f64, f64)>,
    /// The textures moved by legacy barriers.
    pub moves: Option<Moves>,
    /// Ravana's barriers for records run as made.
    pub made: Option<Made>,
}

/// The textures the lists moved by legacy barriers, a frame.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Moves {
    /// Every move.
    pub all: f64,
    /// Those at a use of Ravana's after work of the title's recorded since
    /// its last barrier.
    pub late: f64,
    /// Those at the point of the move before them, nothing but state calls
    /// and barriers recorded between.
    pub joined: f64,
}

/// Ravana's barriers for records run as made, a frame.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Made {
    /// Those right behind a barrier of the title's, no work of the title's
    /// recorded between.
    pub behind: f64,
    /// Those alone among work.
    pub alone: f64,
}

/// Fed heap copies per frame, before and after merging.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Fed {
    /// Copies taken by sends.
    pub taken: f64,
    /// Copies uploaded after merging.
    pub sent: f64,
}

/// The sends ahead of a submission's lists and the passes promised.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Sends {
    /// The buffer objects' milliseconds a frame.
    pub objects: f64,
    /// The fed heap's milliseconds a frame.
    pub feed: f64,
    /// The passes promised a frame; none before the copy queue told any.
    pub promised: Option<f64>,
}

/// The slots kept on their old pictures.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Holds {
    /// Those kept now.
    pub held: f64,
}

/// The texture views standing in for uploads to come, a frame.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Standing {
    /// Views made over copies not on the card where other lists may read
    /// them.
    pub shown: f64,
    /// Held slots made again once their copies were on the card.
    pub made_again: f64,
    /// Slots a submission met showing nothing while they wait for a texture
    /// copy, on average.
    pub blank: f64,
    /// The most such slots one submission met.
    pub blank_most: f64,
    /// Slots of streamed textures with no texture made yet that a
    /// submission met, on average, counted apart from the misses.
    pub blank_tokens: f64,
    /// Slots the game gave to another streamed texture a frame while one
    /// alike showed there, before the new one was ahead of every reader.
    pub others: f64,
}

/// The levels streamed textures are asked below the game's choice, while
/// the card's memory asks for fewer.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Detail {
    /// The levels taken off.
    pub below: f64,
    /// The mebibytes the drop earned.
    pub earned: f64,
}

/// The level drops' textures, a second.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Drops {
    /// Made ahead of the drain on the drops' thread.
    pub ahead: f64,
    /// Left to the drain.
    pub left: f64,
}

/// The staged views of the tables read through lists, a frame.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Staged {
    /// Made into the staged region.
    pub made: f64,
    /// Found standing there.
    pub found: f64,
    /// Ended, for any reason.
    pub ended: f64,
    /// Ended as no list asked for them in eight frames.
    pub idle: f64,
    /// Found standing no more as the memory table's answers moved.
    pub moved: f64,
}

/// The scratch slots' takes in the last minute.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Scratch {
    /// Refused, a table not made.
    pub refused: f64,
    /// Waited for slots to come back.
    pub waited: f64,
}

/// The host's ray-tracing structures, since the start.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Rays {
    /// The card's measured time over the estimate, learnt, 1 at least.
    pub learnt: f64,
    /// The chunks of structure work measured past 100 ms.
    pub slow: u64,
    /// Of those, the chunks measured past 250 ms.
    pub stuck: u64,
    /// The addresses never built again after a build past 250 ms.
    pub quarantined: u64,
    /// The instances that named a bottom level the card had not built yet
    /// in its order.
    pub unbuilt: u64,
}

/// The write watch's kernel calls outside the submissions' queries, a
/// frame.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Watch {
    /// Their milliseconds.
    pub ms: f64,
    /// The caller whose calls took most, as the panels name it; none for
    /// one not named there.
    pub top: Option<&'static str>,
}

/// The heap buffer passes, a frame.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Passes {
    /// Their milliseconds whole.
    pub ms: f64,
    /// The slots they looked at.
    pub slots: f64,
    /// The moves of the memory table's answers over all memory, a second.
    pub everywhere: f64,
}

/// Present age: from the title's present call until the work before it
/// had landed.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Ages {
    /// The mean, in milliseconds.
    pub mean: f64,
    /// The most in the second, in milliseconds.
    pub most: f64,
}

/// Lead-in staging, per frame.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Staging {
    /// Milliseconds staging.
    pub ms: f64,
    /// Checks on the wide helpers.
    pub checks: f64,
    /// The longest check of the second, in milliseconds.
    pub longest: f64,
    /// Milliseconds in the write-log check; 0 until told.
    pub due_ms: f64,
}

/// Lists queued and queue calls, per frame.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Queued {
    /// All lists queued.
    pub all: f64,
    /// The lead-in lists among them.
    pub leads: f64,
    /// The queue calls.
    pub calls: f64,
}

/// The write locks' closes on buffer objects handed to helpers, a frame.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Closes {
    /// The closes handed to helpers.
    pub aside: f64,
    /// The game's threads' milliseconds taking or waiting for them at a
    /// lock or a release.
    pub game_ms: f64,
    /// The submissions' milliseconds taking or waiting for them before
    /// their sends.
    pub line_ms: f64,
}

/// The read-back objects' landings and the closes of locks on them, a
/// frame.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Landings {
    /// The landings.
    pub count: f64,
    /// Their milliseconds.
    pub ms: f64,
    /// The closes the game's threads judged.
    pub closes: f64,
    /// Their milliseconds.
    pub close_ms: f64,
}

/// The room's sweeps.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Sweep {
    /// The sweeps a second.
    pub sweeps: f64,
    /// A sweep's milliseconds.
    pub each: f64,
    /// Their milliseconds a frame.
    pub frame: f64,
    /// The part that took most, as the panels name it.
    pub top: Option<&'static str>,
}

/// The state sets of the binds and the title's fixed-function calls, a
/// frame.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct States {
    /// The sets.
    pub sets: f64,
    /// Those left unsent as the list held them already.
    pub unsent: f64,
}

impl States {
    /// The share of the sets left unsent, in percent; none without sets.
    pub(super) fn unsent_share(&self) -> Option<f64> {
        (self.sets > 0.0).then(|| self.unsent / self.sets * 100.0)
    }
}

/// The kept heaps buffers are cut from, a second.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct KeptHeaps {
    /// Those made.
    pub made: f64,
    /// Those let go.
    pub gone: f64,
}

/// The relay's landing of flights, a frame.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Relay {
    /// Its milliseconds landing.
    pub landing: f64,
    /// The milliseconds from its taking a batch to a signal of it set, on
    /// average.
    pub lag: f64,
    /// The milliseconds the line waited while the flights held as many
    /// lists as it lets fly.
    pub crowded: f64,
    /// The milliseconds the line waited for the flights to land for the
    /// sweep.
    pub sweep: f64,
    /// The objects let go and not dropped yet, on the releasing thread.
    pub to_free: f64,
}

/// The submission line's gaps, a frame.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Gaps {
    /// The card's gaps between flights, in milliseconds.
    pub idle: f64,
    /// The longest of them.
    pub longest: f64,
    /// The line's stands' milliseconds by what freed them, by
    /// [`crate::queue::line::Standing::slot`], new work put last.
    pub freed: [f64; FREED],
    /// The same within the card's gaps.
    pub freed_card: [f64; FREED],
    /// The mixed parks' milliseconds under each standing.
    pub mixed: [f64; STANDINGS],
}

impl Gaps {
    /// The gaps of `figures` as [`GAP_FIGURES`] lists them.
    fn of(figures: &[f64; GAP_FIGURES]) -> Self {
        let at = |slot: usize| figures.get(slot).copied().unwrap_or(0.0);
        Self {
            idle: at(0),
            longest: at(1),
            freed: std::array::from_fn(|slot| at(2 + slot)),
            freed_card: std::array::from_fn(|slot| at(2 + FREED + slot)),
            mixed: std::array::from_fn(|slot| at(2 + 2 * FREED + slot)),
        }
    }

    /// The two bins of `bins` with the most milliseconds, most first, each
    /// with its word as [`crate::queue::line::Standing::freed_word`] gives
    /// it; none under a twentieth of a millisecond.
    pub(super) fn most(bins: &[f64]) -> Vec<(&'static str, f64)> {
        let mut named: Vec<(&'static str, f64)> = bins
            .iter()
            .enumerate()
            .filter(|&(_, &ms)| ms >= 0.05)
            .map(|(slot, &ms)| (crate::queue::line::Standing::freed_word(slot), ms))
            .collect();
        named.sort_by(|one, other| other.1.total_cmp(&one.1));
        named.truncate(2);
        named
    }
}

/// The audio workers in the last second.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct AudioWork {
    /// Busy milliseconds.
    pub ms: f64,
    /// DSP blocks that completed late.
    pub late: f64,
}

/// Console instructions emulated for the game, per frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Console {
    /// The faults handled.
    pub faults: f64,
    /// The handler's milliseconds.
    pub ms: f64,
}

/// What the lines told and the counters kept give the panels, each part
/// once told.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Told {
    /// The questions asked ahead.
    pub asked: Option<Asked>,
    /// The pacing of structure work.
    pub pacing: Option<Pacing>,
    /// The host's two queues.
    pub queues: Option<Queues>,
    /// The sends ahead of the lists.
    pub sends: Option<Sends>,
    /// Fed heap copies before and after merging.
    pub fed: Option<Fed>,
    /// The title's barriers.
    pub barriers: Option<Barriers>,
    /// The slots kept on their old pictures.
    pub holds: Option<Holds>,
    /// The texture views standing in for uploads to come.
    pub standing: Option<Standing>,
    /// The staged views.
    pub staged: Option<Staged>,
    /// The scratch slots refused.
    pub scratch: Option<Scratch>,
    /// The clamps' buffers kept, in mebibytes.
    pub clamps: Option<f64>,
    /// The write watch's calls outside the submissions' queries.
    pub watch: Option<Watch>,
    /// The heap buffer passes.
    pub passes: Option<Passes>,
    /// The write locks' closes on buffer objects handed to helpers.
    pub closes: Option<Closes>,
    /// Lists queued and queue calls.
    pub queued: Option<Queued>,
    /// Lead-in staging.
    pub staging: Option<Staging>,
    /// Present age.
    pub ages: Option<Ages>,
    /// The read-back objects' landings.
    pub landings: Option<Landings>,
    /// The relay's landing of flights.
    pub relay: Option<Relay>,
    /// The submission line's gaps.
    pub gaps: Option<Gaps>,
    /// The room's sweeps.
    pub sweep: Option<Sweep>,
    /// The kept heaps made and let go.
    pub heaps: Option<KeptHeaps>,
    /// The state sets of the binds and fixed-function calls.
    pub states: Option<States>,
    /// The streamed textures' levels below the game's choice.
    pub detail: Option<Detail>,
    /// The level drops' textures made ahead and left to the drain.
    pub drops: Option<Drops>,
    /// The console instructions emulated for the game.
    pub console: Option<Console>,
    /// The audio workers.
    pub audio: Option<AudioWork>,
    /// Ravana's own holders of the PC's memory.
    pub ram: Option<Ram>,
    /// The streamed memory's pool.
    pub pool: Option<StreamPool>,
    /// The streamed buffers' allotments.
    pub allotments: Option<Allotments>,
    /// The ray-tracing structures, while host structures are built.
    pub rays: Option<Rays>,
    /// The workers a hold of the title added, running now.
    pub workers: usize,
    /// Whether the host has a second queue for the game's compute work.
    pub second_queue: bool,
}

/// What the lines last told and the counters kept give now.
pub(super) fn gather() -> Told {
    Told {
        asked: ASKED.read().map(|[covered, there, waited]| Asked {
            covered,
            there,
            waited,
        }),
        pacing: PACING
            .read()
            .map(|[in_air, waited]| Pacing { in_air, waited }),
        queues: QUEUES.read().map(|counts| Queues {
            main: counts[0],
            second: counts[1],
            waits: [counts[3], counts[4], counts[5], counts[6], counts[7]],
        }),
        sends: SENDS.read().map(|[objects, feed]| Sends {
            objects,
            feed,
            promised: PROMISED.read().map(|[promised]| promised),
        }),
        fed: FED.read().map(|[taken, sent]| Fed { taken, sent }),
        barriers: BARRIERS.read().map(|counts| Barriers {
            calls: counts[0],
            uav: counts[1],
            transitions: counts[2],
            aliasing: counts[3],
            full: counts[4],
            merged: counts[5],
            dropped: counts[6],
            recorded: counts[7],
            after_state: counts[8],
            past_state: counts[9],
            gpu: BARRIER_GPU.read().map(|[between, first]| (between, first)),
            moves: MOVES
                .read()
                .map(|[all, _, late, joined]| Moves { all, late, joined }),
            made: MADE.read().map(|[behind, alone]| Made { behind, alone }),
        }),
        holds: HOLDS.read().map(|[held]| Holds { held }),
        standing: STANDING.read().map(
            |[shown, made_again, blank, blank_most, blank_tokens, others]| Standing {
                shown,
                made_again,
                blank,
                blank_most,
                blank_tokens,
                others,
            },
        ),
        staged: read_staged(),
        scratch: SCRATCH
            .read()
            .map(|[refused, waited]| Scratch { refused, waited }),
        clamps: CLAMPS.read().map(|[mib]| mib),
        watch: WATCH.read().map(|[ms, place]| Watch {
            ms,
            top: caller_at(place),
        }),
        passes: PASSES.read().map(|[ms, slots, everywhere]| Passes {
            ms,
            slots,
            everywhere,
        }),
        closes: read_closes(),
        queued: read_queued(),
        ages: AGES.read().map(|[mean, most]| Ages { mean, most }),
        staging: read_staging(),
        landings: read_landings(),
        relay: read_relay(),
        gaps: GAPS.read().map(|figures| Gaps::of(&figures)),
        sweep: SWEEP.read().map(|[sweeps, each, frame, place]| Sweep {
            sweeps,
            each,
            frame,
            top: part_at(place),
        }),
        heaps: HEAPS.read().map(|[made, gone]| KeptHeaps { made, gone }),
        states: STATES.read().map(|[sets, unsent]| States { sets, unsent }),
        detail: DETAIL
            .read()
            .map(|[below, earned]| Detail { below, earned }),
        drops: DROPS.read().map(|[ahead, left]| Drops { ahead, left }),
        console: CONSOLE.read().map(|[faults, ms]| Console { faults, ms }),
        audio: AUDIO.read().map(|[ms, late]| AudioWork { ms, late }),
        ram: read_ram(),
        pool: POOL.read().map(|[own, budget]| StreamPool { own, budget }),
        allotments: ALLOTMENTS
            .read()
            .map(|[held, whole]| Allotments { held, whole }),
        rays: rays(),
        workers: crate::pipeline::build_queue::hold_workers(),
        second_queue: crate::host::made().is_some_and(crate::host::Host::has_second),
    }
}

/// The write-lock closes handed to the helpers, as last told.
fn read_closes() -> Option<Closes> {
    CLOSES.read().map(|[aside, game_ms, line_ms]| Closes {
        aside,
        game_ms,
        line_ms,
    })
}

/// The staged views made, found and ended a frame, as last told.
fn read_staged() -> Option<Staged> {
    STAGED
        .read()
        .map(|[made, found, ended, idle, moved]| Staged {
            made,
            found,
            ended,
            idle,
            moved,
        })
}

/// The lists queued a frame, the lead-ins among them and the queue calls,
/// as last told.
fn read_queued() -> Option<Queued> {
    QUEUED
        .read()
        .map(|[all, leads, calls]| Queued { all, leads, calls })
}

/// The lead-in staging and its checks, as last told.
fn read_staging() -> Option<Staging> {
    STAGING.read().map(|[ms, checks, longest]| Staging {
        ms,
        checks,
        longest,
        due_ms: CHECKS.read().map_or(0.0, |[due_ms]| due_ms),
    })
}

/// The read-back landings and their lock closes, as last told.
fn read_landings() -> Option<Landings> {
    LANDINGS
        .read()
        .map(|[count, ms, closes, close_ms]| Landings {
            count,
            ms,
            closes,
            close_ms,
        })
}

/// The relay's landing figures, as last told.
fn read_relay() -> Option<Relay> {
    RELAY
        .read()
        .map(|[landing, lag, crowded, sweep, to_free]| Relay {
            landing,
            lag,
            crowded,
            sweep,
            to_free,
        })
}

/// The panels' name of the write watch's caller at `place` among
/// [`WATCH_CALLERS`]; none past them.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a place among ten callers, whole and not negative"
)]
fn caller_at(place: f64) -> Option<&'static str> {
    WATCH_CALLERS
        .get(place.max(0.0) as usize)
        .map(|&(_, shown)| shown)
}

/// The panels' name of the room's sweep's part at `place` among
/// [`SWEEP_PARTS`]; none past them.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a place among eight parts, whole and not negative"
)]
fn part_at(place: f64) -> Option<&'static str> {
    SWEEP_PARTS.get(place.max(0.0) as usize).copied()
}

/// The host's ray-tracing structures' counts, while they are built on the
/// host; none otherwise.
fn rays() -> Option<Rays> {
    let counts = crate::structures::panel_counts()?;
    Some(Rays {
        learnt: counts.learnt,
        slow: counts.slow,
        stuck: counts.stuck,
        quarantined: counts.quarantined,
        unbuilt: counts.unbuilt,
    })
}

#[cfg(test)]
mod tests {
    use super::{Asked, Queues, WATCH_CALLERS, caller_at};

    /// The share an answer asked ahead covered comes of the spans covered
    /// and asked there, none without any; the waits for the other queue
    /// add up across their reasons.
    #[test]
    fn works_out_shares_and_sums() {
        let asked = Asked {
            covered: 9.0,
            there: 3.0,
            waited: 0.2,
        };
        assert_eq!(asked.covered_share(), Some(75.0));
        assert_eq!(Asked::default().covered_share(), None);
        let queues = Queues {
            main: 30.0,
            second: 12.0,
            waits: [1.0, 0.5, 0.25, 0.0, 0.25],
        };
        assert!((queues.all_waits() - 2.0).abs() < 1e-9);
    }

    /// The write watch's callers come back by their places as the panels
    /// name them, none past the last.
    #[test]
    fn names_the_write_watch_callers() {
        assert_eq!(caller_at(0.0), Some("DESCRIPTOR ROUNDS"));
        assert_eq!(caller_at(3.0), Some("REFRESHES"));
        assert_eq!(caller_at(9.0), Some("REFRESH BATCHES"));
        assert_eq!(caller_at(10.0), None);
        assert!(
            WATCH_CALLERS
                .iter()
                .all(|&(name, shown)| !name.is_empty() && shown.len() <= 18)
        );
    }
}
