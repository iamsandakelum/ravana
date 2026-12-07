//! The figures the full panel shows besides the frames, gathered on the
//! overlay's thread from what is kept already and never under a lock a
//! busy thread takes: the meter's last second as it published it, the
//! process's private memory and the PC's, the processor time the game and
//! the PC spent, the card's memory as Windows budgets it, how busy the
//! card's 3D engine was from the kernel's statistics, the compute and copy
//! engines left out as Ravana's keep-awake work runs on a compute engine
//! of its own and would show the card busy however idle the frames leave
//! it, the card memory each of Ravana's pools holds from its own counters,
//! the pipelines left to make, and once, the machine: the console and the
//! game's build, the processor's cores, clock and threads, the memory and
//! its modules, and the card. While the full panel or the extended figures
//! show, the lines that count them publish whole the meter's second, the
//! list threads' second and where memory goes.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use ravana_sys::cpu::Times;
use ravana_sys::machine::Modules;
use ravana_sys::memory::MemoryStatus;
use windows::Win32::Graphics::Dxgi::IDXGIAdapter3;

use super::extended::{Line, Second};
use super::whole::Whole;
use crate::host::Host;
use crate::output::costs::{PARTS, Part};
use crate::output::meter;
use crate::video::VideoMemory;

/// Where [`SECOND`] holds the draws a frame.
const DRAWS: usize = 0;

/// Where it holds the draws a frame dropped without a pipeline.
const DROPPED: usize = 1;

/// Where it holds the milliseconds a frame the submitting thread spent
/// preparing.
const PREPARING: usize = 2;

/// Where it holds those of preparing's parts the panel names, in the
/// order of [`NAMED`].
const PARTS_FROM: usize = 3;

/// The parts of preparing the panel names: asking the write log, the
/// lead-ins, waiting for flights to land and refreshing copies.
const NAMED: [Part; 4] = [
    Part::WatchAsk,
    Part::LeadIns,
    Part::FlightWaits,
    Part::Refresh,
];

/// The figures [`SECOND`] holds.
const HELD: usize = PARTS_FROM + NAMED.len();

/// The figures the meter publishes once a second, a frame each, as f64
/// bits, NaN before the first.
static SECOND: [AtomicU64; HELD] = [const { AtomicU64::new(u64::MAX) }; HELD];

/// The figures [`WHOLE_SECOND`] holds: the frame's milliseconds and
/// preparing's, each part's and the time in none, then the copies', the
/// textures', the card's, the bringing back's, the draws' and the holds'.
const WHOLE_FIGURES: usize = 2 + PARTS + 1 + 2 + 2 + 1 + 2 + 4 + 3;

/// The meter's whole second for the extended figures, written while they
/// show.
static WHOLE_SECOND: Whole<WHOLE_FIGURES> = Whole::new();

/// The submission line's last second: its depth on average and at its
/// most, its thread's working milliseconds and the milliseconds waited for
/// room, a frame each.
static LINE: Whole<4> = Whole::new();

/// The list threads' last second: the game's list calls they applied and
/// their milliseconds applying them, a frame each.
static LISTS: Whole<2> = Whole::new();

/// The figures where memory goes is told in, in mebibytes: the copies'
/// use of the card and their line there, of the PC's memory the card
/// reads and their line there, the texture pool's blocks on the card and
/// the room in them, the textures made apart from them, Ravana's buffers
/// on the card, the card's memory spilled into the PC's, and Ravana's own
/// memory in the PC's memory the card reads.
pub(crate) const MEMORY_FIGURES: usize = 10;

/// Where memory goes as last told.
static MEMORY: Whole<MEMORY_FIGURES> = Whole::new();

/// Takes the meter's figures of a second, `figures`, a frame each, the
/// frame `milliseconds` long: a few stores on the meter's own
/// once-a-second path, and the whole second while the extended figures
/// show.
pub fn second(figures: &meter::Figures, milliseconds: f64) {
    let head = [figures.draws, figures.dropped.0, figures.preparing];
    let parts = NAMED.map(|part| figures.part(part));
    for (slot, value) in SECOND.iter().zip(head.into_iter().chain(parts)) {
        slot.store(value.to_bits(), Ordering::Relaxed);
    }
    if !super::figures_shown() {
        return;
    }
    let head = [milliseconds, figures.preparing];
    let tail = [
        figures.unparted(),
        figures.copies.0,
        figures.copies.1,
        figures.textures.0,
        figures.textures.1,
        figures.card,
        figures.copying_back.0,
        figures.copying_back.1,
        figures.draws,
        figures.dropped.0,
        figures.dropped.1,
        figures.indirect,
        figures.held.0,
        figures.held.1,
        figures.held.2,
    ];
    let mut whole = [0.0; WHOLE_FIGURES];
    for (slot, value) in whole
        .iter_mut()
        .zip(head.into_iter().chain(figures.parts).chain(tail))
    {
        *slot = value;
    }
    WHOLE_SECOND.write(&whole);
}

/// Takes the submission line's last second while the extended figures
/// show: its `depth` on average and at its `deepest`, its thread's
/// `working` milliseconds and the milliseconds waited for `room`, a frame
/// each.
#[expect(
    clippy::cast_precision_loss,
    reason = "the line's depth is far below 2^52"
)]
pub fn line_second(depth: f64, deepest: u64, working: f64, room: f64) {
    if super::extended() {
        LINE.write(&[depth, deepest as f64, working, room]);
    }
}

/// Takes the list threads' last second while the full panel or the
/// extended figures show: the game's list calls they `applied` and their
/// `applying` milliseconds, a frame each.
pub fn lists_second(applied: f64, applying: f64) {
    if super::figures_shown() {
        LISTS.write(&[applied, applying]);
    }
}

/// Takes where memory goes as told, `figures` as `MEMORY_FIGURES` lists
/// them, while the full panel or the extended figures show.
pub fn memory_told(figures: &[u64; MEMORY_FIGURES]) {
    if super::figures_shown() {
        MEMORY.write(&figures.map(|mib| f64::from(u32::try_from(mib).unwrap_or(u32::MAX))));
    }
}

/// The list threads' last second; none before the first told while a
/// panel of figures showed.
pub(super) fn lists() -> Option<Lists> {
    let [applied, applying] = LISTS.read()?;
    Some(Lists { applied, applying })
}

/// Where memory goes as last told; none before the first told while a
/// panel of figures showed.
pub(super) fn memory() -> Option<Memory> {
    let [
        card,
        card_line,
        pc,
        pc_line,
        blocks,
        blocks_free,
        apart,
        buffers,
        spilled,
        pc_own,
    ] = MEMORY.read()?;
    Some(Memory {
        card,
        card_line,
        pc,
        pc_line,
        blocks,
        blocks_free,
        apart,
        buffers,
        spilled,
        pc_own,
    })
}

/// The list threads' second, a frame each.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Lists {
    /// The game's list calls applied.
    pub applied: f64,
    /// The milliseconds applying them, on all the threads.
    pub applying: f64,
}

impl Lists {
    /// The milliseconds a call took; none without calls.
    pub(super) fn per_call(&self) -> Option<f64> {
        (self.applied > 0.0).then(|| self.applying / self.applied)
    }
}

/// Where memory goes, in mebibytes.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Memory {
    /// The copies' use of the card.
    pub card: f64,
    /// Their line on the card.
    pub card_line: f64,
    /// Their use of the PC's memory the card reads.
    pub pc: f64,
    /// Their line there.
    pub pc_line: f64,
    /// The texture pool's blocks on the card.
    pub blocks: f64,
    /// The room in those blocks no texture holds.
    pub blocks_free: f64,
    /// Textures made on the card apart from the blocks.
    pub apart: f64,
    /// Ravana's buffers on the card.
    pub buffers: f64,
    /// The card's memory the system moved to the PC's for want of
    /// budget, which the card reads over the bus.
    pub spilled: f64,
    /// Ravana's own memory in the PC's memory the card reads.
    pub pc_own: f64,
}

/// The meter's last whole second as the extended figures read it; none
/// before the first written while they showed.
pub(super) fn extended_second() -> Option<Second> {
    let whole = WHOLE_SECOND.read()?;
    let at = |index: usize| whole.get(index).copied().unwrap_or(0.0);
    let tail = 2 + PARTS + 1;
    Some(Second {
        frame: at(0),
        preparing: at(1),
        parts: std::array::from_fn(|index| at(2 + index)),
        copies: (at(tail), at(tail + 1)),
        textures: (at(tail + 2), at(tail + 3)),
        card: at(tail + 4),
        back: (at(tail + 5), at(tail + 6)),
        draws: (at(tail + 7), at(tail + 8), at(tail + 9), at(tail + 10)),
        held: (at(tail + 11), at(tail + 12), at(tail + 13)),
    })
}

/// The submission line's last second as the extended figures read it;
/// none before the first written while they showed.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the deepest the line went, written from a whole number"
)]
pub(super) fn extended_line() -> Option<Line> {
    let [depth, deepest, working, room] = LINE.read()?;
    Some(Line {
        depth,
        deepest: deepest.max(0.0) as u64,
        working,
        room,
    })
}

/// The meter's figure at `at` of its last second; none before its first.
fn published(at: usize) -> Option<f64> {
    let value = f64::from_bits(SECOND[at].load(Ordering::Relaxed));
    (!value.is_nan()).then_some(value)
}

/// A part of the card's memory the panel names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Pool {
    /// Free space in the blocks textures are cut from.
    BlocksFree,
    /// Copies of the title's textures.
    Textures,
    /// Copies of title memory on the card.
    TitleCopies,
    /// The title's graphics heap fed to one buffer.
    FedHeap,
    /// Host ray-tracing structures.
    RayTracing,
    /// Frame generation's own memory, as it estimates it.
    FrameGeneration,
    /// The card's descriptor heaps.
    DescriptorHeaps,
    /// What no pool names: the card's use less the pools'.
    Unnamed,
}

impl Pool {
    /// The pools counted, then what none names.
    pub(super) const ALL: [Self; 8] = [
        Self::BlocksFree,
        Self::Textures,
        Self::TitleCopies,
        Self::FedHeap,
        Self::RayTracing,
        Self::FrameGeneration,
        Self::DescriptorHeaps,
        Self::Unnamed,
    ];

    /// The bytes it holds on the card now, from its own counters; what
    /// none names is worked out by the caller.
    fn bytes(self) -> u64 {
        match self {
            Self::BlocksFree => crate::resource::pool::card_free(),
            Self::Textures => crate::resource::room::texture_bytes(),
            Self::TitleCopies => {
                let (sides, windows, _, _) = crate::memory::card::totals();
                sides.saturating_add(windows)
            }
            Self::FedHeap => crate::memory::feed::card_bytes(),
            Self::RayTracing => crate::structures::card_bytes(),
            Self::FrameGeneration => crate::upscale::generation::card_bytes(),
            Self::DescriptorHeaps => crate::descriptor::pc::heap_bytes(),
            Self::Unnamed => 0,
        }
    }
}

/// What does not change while the game runs: the console the game
/// believes it runs on and its build, the PC's processor, memory and card.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Machine {
    /// The console's name.
    pub console: &'static str,
    /// The game's build, when Ravana knows it.
    pub build: Option<&'static str>,
    /// The processor's name, its maker's marks left out.
    pub processor: String,
    /// The processor's physical cores; 0 when not known.
    pub cores: usize,
    /// Its base clock in megahertz, when known.
    pub megahertz: Option<u32>,
    /// Its logical processors.
    pub threads: usize,
    /// The PC's memory in all as Windows sees it, in bytes.
    pub memory: u64,
    /// The memory modules fitted, when the firmware lists them.
    pub modules: Option<Modules>,
    /// The card's name, its maker's names left out.
    pub card: String,
    /// The card's memory of its own, in bytes.
    pub card_memory: u64,
}

/// `name` without the makers' marks and words a panel has no room for.
fn short_name(name: &str) -> String {
    let mut short = name.to_owned();
    for word in [
        "(R)",
        "(TM)",
        "(tm)",
        "NVIDIA ",
        "GeForce ",
        "AMD ",
        "Radeon(TM) ",
        "Intel ",
        " CPU",
        " Processor",
        " Graphics",
    ] {
        short = short.replace(word, " ");
    }
    if let Some(at) = short.find(" @") {
        short.truncate(at);
    }
    short.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The card the figures are of: its adapter, its 3D engines and their
/// running times at the last look, and the processor times then.
#[derive(Debug)]
pub(super) struct Card {
    /// The adapter, for its memory budget.
    adapter: Option<IDXGIAdapter3>,
    /// Its locally unique id.
    luid: (u32, i32),
    /// Its 3D engines, by the number their running times are read under:
    /// the engines the frames' draws and dispatches run on.
    graphics: Vec<u32>,
    /// When the engines were last read and their running times then, in
    /// units of 100 nanoseconds.
    last: Option<(Instant, Vec<u64>)>,
    /// The processor times at the last look.
    times: Option<Times>,
    /// What does not change.
    pub machine: Machine,
}

impl Card {
    /// The card of `host`, and the machine it is in.
    pub(super) fn of(host: &Host) -> Self {
        let adapter = host.adapter().cloned();
        let described = adapter
            .as_ref()
            .and_then(|adapter| unsafe { adapter.GetDesc1() }.ok());
        let luid = described.map_or((0, 0), |described| {
            (
                described.AdapterLuid.LowPart,
                described.AdapterLuid.HighPart,
            )
        });
        let graphics = described
            .and_then(|_| ravana_sys::engines::described(luid))
            .map_or_else(Vec::new, |engines| {
                (0_u32..)
                    .zip(engines)
                    .filter(|(_, engine)| engine.kind == ravana_sys::engines::Kind::Graphics)
                    .map(|(at, _)| at)
                    .collect()
            });
        let card = described.map_or_else(String::new, |described| {
            let length = described
                .Description
                .iter()
                .position(|&unit| unit == 0)
                .unwrap_or(described.Description.len());
            short_name(&String::from_utf16_lossy(&described.Description[..length]))
        });
        let machine = Machine {
            console: crate::console().name(),
            build: crate::build(),
            processor: ravana_sys::cpu::brand()
                .map_or_else(String::new, |brand| short_name(&brand)),
            cores: ravana_sys::cpu::cores().unwrap_or(0),
            megahertz: ravana_sys::cpu::base_megahertz(),
            threads: ravana_sys::cpu::core_layout().map_or(0, |layout| layout.logical),
            memory: ravana_sys::memory::status().map_or(0, |status| status.total_physical),
            modules: ravana_sys::machine::memory_modules(),
            card,
            card_memory: described.map_or(0, |described| {
                u64::try_from(described.DedicatedVideoMemory).unwrap_or(0)
            }),
        };
        Self {
            adapter,
            luid,
            graphics,
            last: None,
            times: None,
            machine,
        }
    }

    /// How busy the busiest 3D engine was since the last look, in percent;
    /// none at the first look or when the kernel does not say.
    fn busy(&mut self, now: Instant) -> Option<f64> {
        let times: Option<Vec<u64>> = self
            .graphics
            .iter()
            .map(|&engine| ravana_sys::engines::running_time(self.luid, engine))
            .collect();
        let times = times.filter(|times| !times.is_empty())?;
        let last = self.last.replace((now, times.clone()));
        let (then, before) = last?;
        let wall = now.saturating_duration_since(then).as_nanos() / 100;
        let wall = u64::try_from(wall).ok().filter(|&wall| wall > 0)?;
        let ran = times
            .iter()
            .zip(&before)
            .map(|(now, then)| now.saturating_sub(*then))
            .max()?;
        Some((share(ran, wall) * 100.0).min(100.0))
    }

    /// The share of the PC's processor time the game took and the share
    /// the PC was busy since the last look, in percent; none at the first.
    fn processors(&mut self) -> Option<(f64, f64)> {
        let now = ravana_sys::cpu::times()?;
        let before = self.times.replace(now)?;
        let total = now.total.saturating_sub(before.total);
        (total > 0).then(|| {
            (
                (share(now.process.saturating_sub(before.process), total) * 100.0).min(100.0),
                (share(now.busy.saturating_sub(before.busy), total) * 100.0).min(100.0),
            )
        })
    }
}

/// `part` over `whole`, both far below 2^52.
#[expect(
    clippy::cast_precision_loss,
    reason = "counts of 100 ns units over seconds are far below 2^52"
)]
fn share(part: u64, whole: u64) -> f64 {
    part as f64 / whole as f64
}

/// The milliseconds a frame the submitting thread spent preparing, in all
/// and in the parts the panel names.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Preparing {
    /// In all.
    pub all: f64,
    /// Asking the write log what the lists bring up to date.
    pub watch: f64,
    /// The lead-in lists, their uploads staged.
    pub lead_ins: f64,
    /// Waiting for flights in the air to land.
    pub flights: f64,
    /// Bringing copies up to date from title memory.
    pub refresh: f64,
}

impl Preparing {
    /// What the meter published last; none before its first second.
    fn published() -> Option<Self> {
        let part = |at: usize| published(PARTS_FROM + at).unwrap_or(0.0);
        Some(Self {
            all: published(PREPARING)?,
            watch: part(0),
            lead_ins: part(1),
            flights: part(2),
            refresh: part(3),
        })
    }
}

/// What the full panel shows besides the frames and the machine.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct Figures {
    /// How busy the card's 3D engine was, in percent.
    pub busy: Option<f64>,
    /// The draws a frame and those dropped without a pipeline.
    pub draws: Option<(f64, f64)>,
    /// The submitting thread's preparing a frame.
    pub preparing: Option<Preparing>,
    /// The process's private bytes.
    pub ram: u64,
    /// The PC's memory.
    pub pc: Option<MemoryStatus>,
    /// The game's and the PC's share of the processors, in percent.
    pub processors: Option<(f64, f64)>,
    /// The card's memory as Windows budgets it.
    pub video: Option<VideoMemory>,
    /// The bytes each pool holds, what none names last.
    pub pools: Vec<(Pool, u64)>,
    /// Pipelines queued and not made yet.
    pub left: u64,
}

/// The figures now of `card`.
pub(super) fn gather(card: &mut Card, now: Instant) -> Figures {
    let video = card.adapter.as_ref().and_then(crate::video::video_memory);
    let mut pools: Vec<(Pool, u64)> = Pool::ALL[..Pool::ALL.len() - 1]
        .iter()
        .map(|&pool| (pool, pool.bytes()))
        .collect();
    let named: u64 = pools.iter().map(|&(_, bytes)| bytes).sum();
    let unnamed = video.map_or(0, |video| video.used.saturating_sub(named));
    pools.push((Pool::Unnamed, unnamed));
    let draws = published(DRAWS).map(|draws| (draws, published(DROPPED).unwrap_or(0.0)));
    Figures {
        busy: card.busy(now),
        draws,
        preparing: Preparing::published(),
        ram: ravana_sys::memory::process().private,
        pc: ravana_sys::memory::status().ok(),
        processors: card.processors(),
        video,
        pools,
        left: crate::pipeline::build_queue::left_to_make(),
    }
}

#[cfg(test)]
mod tests {
    use super::short_name;

    /// Names lose their makers' marks and words, and a clock.
    #[test]
    fn shortens_names() {
        assert_eq!(
            short_name("Intel(R) Core(TM) i9-14900HX"),
            "Core i9-14900HX"
        );
        assert_eq!(
            short_name("NVIDIA GeForce RTX 5070 Laptop GPU"),
            "RTX 5070 Laptop GPU"
        );
        assert_eq!(
            short_name("AMD Ryzen 9 7950X 16-Core Processor"),
            "Ryzen 9 7950X 16-Core"
        );
        assert_eq!(
            short_name("Intel(R) Core(TM) i7-4790 CPU @ 3.60GHz"),
            "Core i7-4790"
        );
    }
}
