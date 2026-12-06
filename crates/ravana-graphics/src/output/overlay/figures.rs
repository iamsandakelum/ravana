//! The figures the full panel shows besides the frames, gathered on the
//! overlay's thread from what is kept already and never under a lock a
//! busy thread takes: the meter's last second as it published it, the
//! process's private memory and the PC's, the processor time the game and
//! the PC spent, the card's memory as Windows budgets it, how busy the
//! card's engines were from the kernel's statistics, the card memory each
//! of Ravana's pools holds from its own counters, the pipelines made, and
//! once, the machine's processor, memory and card.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use ravana_sys::cpu::Times;
use ravana_sys::memory::MemoryStatus;
use windows::Win32::Graphics::Dxgi::IDXGIAdapter3;

use super::panel::Colour;
use crate::host::Host;
use crate::output::meter;
use crate::video::VideoMemory;

/// Where [`SECOND`] holds the megabytes of title memory a frame copied up
/// and staged as textures.
const COPIED: usize = 0;

/// Where it holds the draws a frame.
const DRAWS: usize = 1;

/// Where it holds the draws a frame dropped without a pipeline.
const DROPPED: usize = 2;

/// The figures the meter publishes once a second, a frame each, as f64
/// bits, NaN before the first.
static SECOND: [AtomicU64; 3] = [const { AtomicU64::new(u64::MAX) }; 3];

/// Takes the meter's figures of a second, `figures`, a frame each: a few
/// stores on the meter's own once-a-second path.
pub fn second(figures: &meter::Figures) {
    let copied = figures.copies.1 + figures.textures.1;
    for (at, value) in [
        (COPIED, copied),
        (DRAWS, figures.draws),
        (DROPPED, figures.dropped.0),
    ] {
        SECOND[at].store(value.to_bits(), Ordering::Relaxed);
    }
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

    /// Its name on the panel.
    pub(super) const fn name(self) -> &'static str {
        match self {
            Self::BlocksFree => "free in blocks",
            Self::Textures => "texture copies",
            Self::TitleCopies => "title memory copies",
            Self::FedHeap => "fed graphics heap",
            Self::RayTracing => "ray tracing",
            Self::FrameGeneration => "frame generation",
            Self::DescriptorHeaps => "descriptor heaps",
            Self::Unnamed => "named by no pool",
        }
    }

    /// Its colour, apart from the others' on the panel's ground.
    pub(super) const fn colour(self) -> Colour {
        match self {
            Self::BlocksFree => [92, 112, 142],
            Self::Textures => [242, 144, 82],
            Self::TitleCopies => [118, 196, 112],
            Self::FedHeap => [222, 196, 88],
            Self::RayTracing => [234, 106, 132],
            Self::FrameGeneration => [208, 126, 220],
            Self::DescriptorHeaps => [96, 168, 236],
            Self::Unnamed => [76, 84, 102],
        }
    }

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

/// What does not change while the game runs: the console it believes it
/// runs on, the PC's processor and threads, its memory, and the card.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Machine {
    /// The console's name.
    pub console: &'static str,
    /// The processor's name, its maker's marks left out.
    pub processor: String,
    /// The processor's threads.
    pub threads: usize,
    /// The PC's memory in all, in bytes.
    pub memory: u64,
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

/// The card the figures are of: its adapter, its engines and their running
/// times at the last look, and the processor times then.
#[derive(Debug)]
pub(super) struct Card {
    /// The adapter, for its memory budget.
    adapter: Option<IDXGIAdapter3>,
    /// Its locally unique id.
    luid: (u32, i32),
    /// Its engines.
    engines: u32,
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
        let engines = described
            .and_then(|_| ravana_sys::engines::engines(luid))
            .unwrap_or(0);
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
            processor: ravana_sys::cpu::brand()
                .map_or_else(String::new, |brand| short_name(&brand)),
            threads: ravana_sys::cpu::core_layout().map_or(0, |layout| layout.logical),
            memory: ravana_sys::memory::status().map_or(0, |status| status.total_physical),
            card,
            card_memory: described.map_or(0, |described| {
                u64::try_from(described.DedicatedVideoMemory).unwrap_or(0)
            }),
        };
        Self {
            adapter,
            luid,
            engines,
            last: None,
            times: None,
            machine,
        }
    }

    /// How busy the busiest engine was since the last look, in percent;
    /// none at the first look or when the kernel does not say.
    fn busy(&mut self, now: Instant) -> Option<f64> {
        let times: Option<Vec<u64>> = (0..self.engines)
            .map(|engine| ravana_sys::engines::running_time(self.luid, engine))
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

/// What the full panel shows besides the frames and the machine.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct Figures {
    /// How busy the card's busiest engine was, in percent.
    pub busy: Option<f64>,
    /// The megabytes of title memory a frame copied.
    pub copied: Option<f64>,
    /// The draws a frame and those dropped without a pipeline.
    pub draws: Option<(f64, f64)>,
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
    /// Pipelines made or loaded so far.
    pub pipelines: u64,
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
    let pipelines = crate::pipeline::library::opened().map_or_else(
        crate::pipeline::build_queue::made_so_far,
        |library| {
            let counts = library.counts();
            counts.loaded + counts.made
        },
    );
    let draws = published(DRAWS).map(|draws| (draws, published(DROPPED).unwrap_or(0.0)));
    Figures {
        busy: card.busy(now),
        copied: published(COPIED),
        draws,
        ram: ravana_sys::memory::process().private,
        pc: ravana_sys::memory::status().ok(),
        processors: card.processors(),
        video,
        pools,
        pipelines,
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
