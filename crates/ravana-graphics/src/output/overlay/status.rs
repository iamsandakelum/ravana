//! What the panels show, in the look the panel module describes. The
//! counter: the frame rate the game draws, to a tenth, in cyan, and under
//! it the rate frame generation shows, in green, only while it makes
//! frames. The full panel: the frames; the console and the game's build;
//! how the picture is made; the card's work; the game's and the card's
//! memory; the processors, the PC's memory and the pipelines left to make;
//! the machine in small dim lines; history strips of the frame rate, the
//! processors and both memories; two stacked bars, of where a frame's time
//! goes and of what fills the card's memory; and Ravana's name at its
//! foot.

use std::collections::VecDeque;

use ravana_core::graphics::{DlssMode, FrameGeneration, RayTracing, Upscaling};

use super::figures::{Figures, Machine, Pool};
use super::frames::Summary;
use super::panel::{
    AMBER, CYAN, Colour, DIM, GREEN, Line, PINK, Panel, Part, RED, Size, Span, VALUE, span, value,
};
use super::sheets::Output;

/// The counter's least width, in its letters: room for "FPS: 999.9".
pub(super) const COUNTER: u16 = 10;

/// The full panel's least width, in the rows' letters.
pub(super) const FULL: u16 = 26;

/// The values a history strip keeps.
pub(super) const HISTORY: usize = 120;

/// The frame rate at the frame-rate strip's top at the least, the
/// console's, and the step its scale takes beyond that.
const RATE_STEP: f64 = 30.0;

/// How far past a step of that scale the highest rate kept may go before
/// the scale takes the next step.
const RATE_SLACK: f64 = 10.0;

/// The PC's free memory under this share of it is low.
const FREE_LOW: f64 = 0.10;

/// Memory and page file left under this many bytes is low, and under the
/// second short.
const COMMIT_LOW: (u64, u64) = (4 << 30, 1 << 30);

/// The card's use over this share of its budget is near it.
const NEAR_BUDGET: f64 = 0.9;

/// The frame split's parts: asking the write log, the lead-ins, waiting for
/// flights to land, refreshing copies, the rest of preparing, and the
/// card's work.
const FRAME_PARTS: [(&str, Colour); 6] = [
    ("WATCH", [0xFF, 0x9F, 0x5A]),
    ("LEAD-INS", PINK),
    ("FLIGHTS", AMBER),
    ("REFRESH", GREEN),
    ("OTHER", [0x6E, 0x6E, 0x86]),
    ("GPU", CYAN),
];

/// The card memory split's parts: textures with the free room in their
/// blocks, copies of title memory, the fed graphics heap, ray tracing,
/// frame generation, descriptor heaps, what no pool names, and the budget
/// left.
const MEMORY_PARTS: [(&str, Colour); 8] = [
    ("TEX", [0xFF, 0x9F, 0x5A]),
    ("COPIES", GREEN),
    ("HEAP", [0xFF, 0xD1, 0x66]),
    ("RT", PINK),
    ("FG", [0xB4, 0x8C, 0xFF]),
    ("DESC", [0x5F, 0x9B, 0xFF]),
    ("OTHER", [0x6E, 0x6E, 0x86]),
    ("FREE", [0x34, 0x34, 0x48]),
];

/// What the history strips hold, oldest first: a value each drawing of the
/// full panel.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct History {
    /// The frame rate.
    rates: VecDeque<f64>,
    /// The PC's processors' busy share, 255 for all.
    processors: VecDeque<u8>,
    /// The PC's memory in use, 255 for all.
    memory: VecDeque<u8>,
    /// The card's memory in use against its budget, 255 for all of it.
    video: VecDeque<u8>,
}

/// `share` of 1 as a strip's value, 255 for the whole.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a value clamped to 0 to 255"
)]
fn level(share: f64) -> u8 {
    (share * 255.0).round().clamp(0.0, 255.0) as u8
}

/// `share` of 1 as a bar part's length, 65,535 for the whole.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a length clamped to 0 to 65,535"
)]
fn length(share: f64) -> u16 {
    (share * f64::from(u16::MAX))
        .round()
        .clamp(0.0, f64::from(u16::MAX)) as u16
}

/// `bytes` in gibibytes.
#[expect(
    clippy::cast_precision_loss,
    reason = "memory sizes are far below 2^52 bytes"
)]
fn gib(bytes: u64) -> f64 {
    bytes as f64 / f64::from(1_u32 << 30)
}

/// `bytes` in whole gibibytes, rounded, as memory is sold.
const fn whole_gib(bytes: u64) -> u64 {
    (bytes + (1 << 29)) >> 30
}

/// `part` of `whole` bytes as a share.
fn bytes_share(part: u64, whole: u64) -> f64 {
    if whole == 0 {
        0.0
    } else {
        gib(part) / gib(whole)
    }
}

impl History {
    /// Adds what `summary` and `figures` give now, keeping the last
    /// [`HISTORY`] of each.
    pub(super) fn add(&mut self, summary: &Summary, figures: &Figures) {
        let push = |values: &mut VecDeque<u8>, value: u8| {
            values.push_back(value);
            if values.len() > HISTORY {
                values.pop_front();
            }
        };
        self.rates
            .push_back(summary.rate.map_or(0.0, |(rate, _)| rate));
        if self.rates.len() > HISTORY {
            self.rates.pop_front();
        }
        let processors = figures.processors.map_or(0.0, |(_, pc)| pc / 100.0);
        push(&mut self.processors, level(processors));
        let memory = figures.pc.map_or(0.0, |pc| {
            bytes_share(
                pc.total_physical.saturating_sub(pc.available_physical),
                pc.total_physical,
            )
        });
        push(&mut self.memory, level(memory));
        let video = figures
            .video
            .map_or(0.0, |video| bytes_share(video.used, video.budget));
        push(&mut self.video, level(video));
    }

    /// The frame-rate strip's top, the console's 30 or the step of 30 the
    /// highest rate kept reaches, and the rates as strip values against
    /// it.
    fn rate_levels(&self) -> (f64, Vec<u8>) {
        let highest = self.rates.iter().copied().fold(0.0, f64::max);
        let steps = ((highest - RATE_SLACK) / RATE_STEP).ceil().max(1.0);
        let top = RATE_STEP * steps;
        let levels = self.rates.iter().map(|&rate| level(rate / top)).collect();
        (top, levels)
    }
}

/// `count` with a comma between each three figures.
fn thousands(count: u64) -> String {
    let figures = count.to_string();
    let mut out = String::with_capacity(figures.len() + figures.len() / 3);
    for (at, figure) in figures.chars().enumerate() {
        if at > 0 && (figures.len() - at).is_multiple_of(3) {
            out.push(',');
        }
        out.push(figure);
    }
    out
}

/// `count`, a figure a frame, rounded to a whole one.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "counts a frame are far below 2^52"
)]
fn whole(count: f64) -> u64 {
    count.round().max(0.0) as u64
}

/// A dash, dim, for a figure not known yet.
fn dash() -> Vec<Span> {
    value("-", DIM, "")
}

/// `ms` milliseconds to a tenth, or a dash.
fn milliseconds(ms: Option<f64>) -> Vec<Span> {
    ms.map_or_else(dash, |ms| value(&format!("{ms:.1}"), VALUE, " MS"))
}

/// `share` percent, whole, or a dash.
fn percent(share: Option<f64>) -> Vec<Span> {
    share.map_or_else(dash, |share| value(&format!("{share:.0}"), VALUE, "%"))
}

/// `used` of `of` bytes in gigabytes to a tenth, `used` in `colour` and
/// the whole dim after a stroke.
fn of_gb(used: u64, of: u64, colour: Colour) -> Vec<Span> {
    value(
        &format!("{:.1}", gib(used)),
        colour,
        &format!("/{:.1} GB", gib(of)),
    )
}

/// The counter: the frame rate the game draws, to a tenth, in cyan, and
/// under it the rate frame generation shows in green while `generated`
/// gives the frames it showed for each the game drew; a dash before any
/// frame.
pub(super) fn counter(summary: &Summary, generated: Option<f64>) -> Panel {
    let mut panel = Panel::new(COUNTER, Size::Large);
    let Some((rate, _)) = summary.rate else {
        panel.note(Size::Large, "FPS: -", CYAN);
        return panel;
    };
    panel.note(Size::Large, &format!("FPS: {rate:.1}"), CYAN);
    if let Some(per_frame) = generated {
        panel.note(Size::Large, &format!("FG: {:.1}", rate * per_frame), GREEN);
    }
    panel
}

/// Adds the frames: the rate in cyan, the mean frame time and the
/// longest frame of the last second.
fn frames(panel: &mut Panel, summary: &Summary) {
    let rate = summary
        .rate
        .map_or_else(dash, |(rate, _)| value(&format!("{rate:.1}"), CYAN, ""));
    panel.row("FPS", rate);
    panel.row("FRAME", milliseconds(summary.rate.map(|(_, mean)| mean)));
    let longest = summary
        .longest
        .map_or_else(dash, |ms| value(&format!("{ms:.0}"), VALUE, " MS"));
    panel.row("LONGEST", longest);
}

/// The console's name as the panel gives it: without the family's name.
fn console_name(name: &str) -> String {
    name.trim_start_matches("Xbox ").to_uppercase()
}

/// Adds the console the game believes it runs on and the game's build.
fn console(panel: &mut Panel, machine: &Machine) {
    panel.row("CONSOLE", value(&console_name(machine.console), VALUE, ""));
    let build = machine.build.map_or_else(
        || value("UNKNOWN", DIM, ""),
        |build| value(build, VALUE, ""),
    );
    panel.row("BUILD", build);
}

/// A DLSS mode's name on the panel.
const fn mode_name(mode: DlssMode) -> &'static str {
    match mode {
        DlssMode::Dlaa => "DLAA",
        DlssMode::Quality => "QUALITY",
        DlssMode::Balanced => "BALANCED",
        DlssMode::Performance => "PERFORMANCE",
        DlssMode::UltraPerformance => "ULTRA PERF",
    }
}

/// The DLSS row's value for `setting`: its mode and the size DLSS was last
/// asked to draw from, of `sizes`; off, the game's own upscaling.
fn upscaling(setting: Upscaling, sizes: Option<([u32; 2], [u32; 2])>) -> Vec<Span> {
    match setting {
        Upscaling::Game => value("OFF", VALUE, " · GAME'S OWN"),
        Upscaling::Dlss(mode) => {
            let size = sizes.map_or_else(String::new, |(render, _)| {
                format!(" {}X{}", render[0], render[1])
            });
            value(mode_name(mode), VALUE, &size)
        }
        Upscaling::Fsr(mode) => value("FSR", VALUE, &format!(" {}", mode.name().to_uppercase())),
    }
}

/// The name of a frame generation setting on the panel.
fn generation(setting: FrameGeneration) -> String {
    match setting {
        FrameGeneration::Off => String::from("OFF"),
        FrameGeneration::DlssDynamic => String::from("DLSS DYNAMIC"),
        other => {
            let maker = other.key().split('-').next().unwrap_or_default();
            format!("{} {}X", maker.to_uppercase(), other.count())
        }
    }
}

/// The name of a ray tracing setting on the panel.
const fn tracing_name(setting: RayTracing) -> &'static str {
    match setting {
        RayTracing::Off => "OFF",
        RayTracing::Software => "SHADER CORES",
        RayTracing::Hardware => "RAY CORES",
    }
}

/// Adds how the picture is made: the output, DLSS and the size it draws
/// from, frame generation with the rate it shows while it makes frames,
/// of `shown`, and ray tracing.
fn picture(panel: &mut Panel, output: Option<Output>, shown: Option<f64>) {
    let effective = crate::effective::effective();
    let size = output.map_or_else(dash, |output| {
        value(&format!("{}X{}", output.width, output.height), VALUE, "")
    });
    panel.row("OUTPUT", size);
    panel.row(
        "DLSS",
        upscaling(effective.upscaling.runs, crate::upscale::record::sizes()),
    );
    let rate = shown.map_or_else(String::new, |shown| format!(" {shown:.0} FPS"));
    panel.row(
        "FRAME GEN",
        value(&generation(effective.frame_generation.runs), VALUE, &rate),
    );
    panel.row(
        "RAY TRACING",
        value(tracing_name(effective.ray_tracing.runs), VALUE, ""),
    );
}

/// The milliseconds a frame the card was busy: its 3D engine's share of
/// the frame time.
fn card_busy(figures: &Figures, summary: &Summary) -> Option<f64> {
    let (busy, (_, mean)) = figures.busy.zip(summary.rate)?;
    Some(busy / 100.0 * mean)
}

/// Adds the card's work: the milliseconds a frame its 3D engine was busy,
/// with that share of the time after them, and the submitting thread
/// waited for it, the draws a frame and those dropped, green with none and
/// amber with any.
fn card(panel: &mut Panel, figures: &Figures, summary: &Summary) {
    let busy = card_busy(figures, summary)
        .zip(figures.busy)
        .map_or_else(dash, |(ms, share)| {
            value(&format!("{ms:.1}"), VALUE, &format!(" MS · {share:.0}%"))
        });
    panel.row("GPU BUSY", busy);
    let waits = figures.preparing.map(|preparing| preparing.flights);
    panel.row("WAITS FOR GPU", milliseconds(waits));
    let (draws, dropped) = match figures.draws {
        Some((draws, dropped)) => {
            let dropped = whole(dropped);
            let colour = if dropped == 0 { GREEN } else { AMBER };
            (
                value(&thousands(whole(draws)), VALUE, ""),
                value(&thousands(dropped), colour, ""),
            )
        }
        None => (dash(), dash()),
    };
    panel.row("DRAWS", draws);
    panel.row("DROPPED", dropped);
}

/// Adds the game's memory and the card's: its use of its budget, red near
/// or over it, and of the PC's memory it reaches, red over it.
fn memory(panel: &mut Panel, figures: &Figures) {
    panel.row(
        "GAME RAM",
        value(&format!("{:.1}", gib(figures.ram)), VALUE, " GB"),
    );
    let Some(video) = figures.video else {
        panel.row("VRAM", dash());
        panel.row("SHARED", dash());
        return;
    };
    let near = bytes_share(video.used, video.budget) > NEAR_BUDGET;
    let colour = if near { RED } else { VALUE };
    panel.row("VRAM", of_gb(video.used, video.budget, colour));
    let over = video.shared_used > video.shared_budget;
    let colour = if over { RED } else { VALUE };
    panel.row(
        "SHARED",
        of_gb(video.shared_used, video.shared_budget, colour),
    );
}

/// Adds the processors and the PC's memory: the game's and the PC's share
/// of the processors, the memory free, amber under a tenth, the memory and
/// page file left, smaller and dim, amber under 4 GiB and red under one,
/// and the pipelines: ready, or how many are left to make.
fn pc(panel: &mut Panel, figures: &Figures) {
    let (game, busy) = figures
        .processors
        .map_or((None, None), |(game, busy)| (Some(game), Some(busy)));
    panel.row("CPU GAME", percent(game));
    panel.row("CPU PC", percent(busy));
    match figures.pc {
        Some(pc) => {
            let low = bytes_share(pc.available_physical, pc.total_physical) < FREE_LOW;
            let colour = if low { AMBER } else { VALUE };
            panel.row(
                "FREE RAM",
                of_gb(pc.available_physical, pc.total_physical, colour),
            );
            let left = pc.commit_available;
            let colour = if left < COMMIT_LOW.1 {
                RED
            } else if left < COMMIT_LOW.0 {
                AMBER
            } else {
                DIM
            };
            panel.lines.push(Line::Text {
                size: Size::Small,
                left: vec![span("RAM + PAGE FILE LEFT", DIM)],
                right: value(&format!("{:.1}", gib(left)), colour, " GB"),
            });
        }
        None => panel.row("FREE RAM", dash()),
    }
    let shaders = if figures.left == 0 {
        value("READY", VALUE, "")
    } else {
        vec![
            span("BUILDING ", DIM),
            span(&thousands(figures.left), AMBER),
        ]
    };
    panel.row("SHADERS", shaders);
}

/// The memory's line: its size, its speed and its modules where the
/// firmware lists them, else the size Windows sees.
fn memory_line(machine: &Machine) -> String {
    let Some(modules) = machine.modules else {
        return format!("{:.1} GB", gib(machine.memory));
    };
    let bytes = if modules.bytes > 0 {
        modules.bytes
    } else {
        machine.memory
    };
    let mut parts = vec![format!("{} GB", whole_gib(bytes))];
    if let Some(speed) = modules.speed {
        parts.push(format!("{speed} MT/S"));
    }
    parts.push(if modules.count == 1 {
        String::from("1 STICK")
    } else {
        format!("{} STICKS", modules.count)
    });
    parts.join(" · ")
}

/// Adds the machine in small dim lines: the processor and its cores, its
/// clock and threads, the memory, and the card and its memory.
fn machine(panel: &mut Panel, machine: &Machine) {
    let mut lines = Vec::new();
    if !machine.processor.is_empty() {
        lines.push(if machine.cores > 0 {
            format!("{} · {} CORES", machine.processor, machine.cores)
        } else {
            machine.processor.clone()
        });
    }
    let threads = format!("{} THREADS", machine.threads);
    lines.push(machine.megahertz.map_or(threads.clone(), |megahertz| {
        format!("{:.1} GHZ · {threads}", f64::from(megahertz) / 1_000.0)
    }));
    lines.push(memory_line(machine));
    if !machine.card.is_empty() {
        lines.push(format!(
            "{} · {} GB",
            machine.card,
            whole_gib(machine.card_memory)
        ));
    }
    for line in lines {
        panel.note(Size::Small, &line.to_uppercase(), DIM);
    }
}

/// Adds the history strips: the frame rate against its top, the PC's
/// processors, its memory and the card's.
fn strips(panel: &mut Panel, history: &History) {
    let (top, rates) = history.rate_levels();
    panel.strip(&format!("FPS/{top:.0}"), rates, CYAN);
    let kept = |values: &VecDeque<u8>| values.iter().copied().collect();
    panel.strip("CPU", kept(&history.processors), PINK);
    panel.strip("RAM/PC", kept(&history.memory), AMBER);
    panel.strip("VRAM", kept(&history.video), GREEN);
}

/// The parts of `lengths` named by `names`, each a share of `scale`, the
/// empty ones left out.
fn parts(names: &[(&'static str, Colour)], lengths: &[f64], scale: f64) -> Vec<Part> {
    names
        .iter()
        .zip(lengths)
        .filter(|&(_, &length)| length > 0.0 && scale > 0.0)
        .map(|(&(name, colour), &part)| Part {
            share: length(part / scale),
            colour,
            name,
        })
        .collect()
}

/// The frame split: the submitting thread's preparing a frame in its parts,
/// then the card's busy time, on a scale of the frame time or of the two
/// together where they take longer.
fn frame_split(figures: &Figures, summary: &Summary) -> Vec<Part> {
    let preparing = figures.preparing.unwrap_or_default();
    let lengths = [
        preparing.watch,
        preparing.lead_ins,
        preparing.flights,
        preparing.refresh,
        preparing.other(),
        card_busy(figures, summary).unwrap_or(0.0),
    ];
    let frame = summary.rate.map_or(0.0, |(_, mean)| mean);
    let scale = lengths.iter().sum::<f64>().max(frame);
    parts(&FRAME_PARTS, &lengths, scale)
}

/// The card memory split: what each pool holds, what none names and the
/// budget left, on a scale of the budget or of the use where it is over.
#[expect(
    clippy::cast_precision_loss,
    reason = "memory sizes are far below 2^52 bytes"
)]
fn memory_split(figures: &Figures) -> Vec<Part> {
    let Some(video) = figures.video else {
        return Vec::new();
    };
    let held = |pool: Pool| {
        figures
            .pools
            .iter()
            .find(|&&(named, _)| named == pool)
            .map_or(0, |&(_, bytes)| bytes)
    };
    let lengths = [
        held(Pool::Textures) + held(Pool::BlocksFree),
        held(Pool::TitleCopies),
        held(Pool::FedHeap),
        held(Pool::RayTracing),
        held(Pool::FrameGeneration),
        held(Pool::DescriptorHeaps),
        held(Pool::Unnamed),
        video.budget.saturating_sub(video.used),
    ];
    let scale = lengths.iter().sum::<u64>().max(video.budget);
    let lengths = lengths.map(|bytes| bytes as f64);
    parts(&MEMORY_PARTS, &lengths, scale as f64)
}

/// What the full panel is drawn from.
#[derive(Debug, Clone, Copy)]
pub(super) struct Sources<'a> {
    /// The frames.
    pub summary: &'a Summary,
    /// The frames shown for each drawn while frame generation makes them.
    pub generated: Option<f64>,
    /// The figures last gathered.
    pub figures: &'a Figures,
    /// The machine.
    pub machine: &'a Machine,
    /// The history strips.
    pub history: &'a History,
    /// The output the panels go to.
    pub output: Option<Output>,
}

/// The full panel of `sources`.
pub(super) fn full(sources: Sources<'_>) -> Panel {
    let mut panel = Panel::new(FULL, Size::Plain);
    let summary = sources.summary;
    frames(&mut panel, summary);
    panel.rule();
    console(&mut panel, sources.machine);
    panel.rule();
    let shown = summary
        .rate
        .zip(sources.generated)
        .map(|((rate, _), per_frame)| rate * per_frame);
    picture(&mut panel, sources.output, shown);
    panel.rule();
    card(&mut panel, sources.figures, summary);
    panel.rule();
    memory(&mut panel, sources.figures);
    panel.rule();
    pc(&mut panel, sources.figures);
    panel.rule();
    machine(&mut panel, sources.machine);
    panel.rule();
    strips(&mut panel, sources.history);
    panel.rule();
    panel.bar(frame_split(sources.figures, summary));
    panel.bar(memory_split(sources.figures));
    panel.note(Size::Small, ravana_core::panel::BRAND, DIM);
    panel
}

#[cfg(test)]
mod tests {
    use ravana_sys::machine::Modules;
    use ravana_sys::memory::MemoryStatus;

    use super::{
        COUNTER, FULL, History, Sources, counter, full, generation, memory_line, thousands,
        upscaling,
    };
    use crate::output::overlay::figures::{Figures, Machine, Pool, Preparing};
    use crate::output::overlay::frames::Summary;
    use crate::output::overlay::panel::{
        AMBER, CYAN, DIM, GREEN, LABEL, Line, PINK, Panel, RED, Size, Span, VALUE,
    };
    use crate::output::overlay::sheets::Output;
    use crate::video::VideoMemory;
    use ravana_core::graphics::{DlssMode, FrameGeneration, Upscaling};

    /// The text of `spans`, joined.
    fn joined(spans: &[Span]) -> String {
        spans.iter().map(|span| span.text.as_str()).collect()
    }

    /// The text lines of `panel`, each its left and right joined by a
    /// stroke, with their size.
    fn texts(panel: &Panel) -> Vec<(Size, String)> {
        panel
            .lines
            .iter()
            .filter_map(|line| match line {
                Line::Text { size, left, right } => {
                    Some((*size, format!("{}|{}", joined(left), joined(right))))
                }
                Line::Rule | Line::Strip { .. } | Line::Bar(_) => None,
            })
            .collect()
    }

    /// The right side of `panel`'s row labelled `label`.
    fn right_of<'a>(panel: &'a Panel, label: &str) -> &'a [Span] {
        panel
            .lines
            .iter()
            .find_map(|line| match line {
                Line::Text { left, right, .. } if joined(left) == label => Some(right.as_slice()),
                _ => None,
            })
            .unwrap()
    }

    /// Some thirty frames a second.
    fn summary() -> Summary {
        Summary {
            rate: Some((31.6, 31.6)),
            longest: Some(96.4),
        }
    }

    /// Counts take commas.
    #[test]
    fn writes_counts() {
        assert_eq!(thousands(4_942), "4,942");
        assert_eq!(thousands(51_894_123), "51,894,123");
        assert_eq!(thousands(12), "12");
    }

    /// The counter is the rate to a tenth in large cyan capitals, and the
    /// generated rate under it in green only while frame generation makes
    /// frames; a dash before any frame.
    #[test]
    fn counts_frames() {
        let plain = counter(&summary(), None);
        assert_eq!((plain.columns, plain.size), (COUNTER, Size::Large));
        assert_eq!(
            plain.lines,
            [Line::Text {
                size: Size::Large,
                left: vec![Span {
                    text: String::from("FPS: 31.6"),
                    colour: CYAN
                }],
                right: Vec::new(),
            }]
        );
        let generated = counter(&summary(), Some(2.0));
        assert_eq!(
            texts(&generated),
            [
                (Size::Large, String::from("FPS: 31.6|")),
                (Size::Large, String::from("FG: 63.2|"))
            ]
        );
        let Line::Text { left, .. } = &generated.lines[1] else {
            panic!("a line of text");
        };
        assert_eq!(left[0].colour, GREEN);
        assert_eq!(
            texts(&counter(&Summary::default(), None)),
            [(Size::Large, String::from("FPS: -|"))]
        );
    }

    /// The figures of a busy card over its budget, the memory and page file
    /// left low.
    fn figures() -> Figures {
        Figures {
            busy: Some(97.2),
            draws: Some((3_412.0, 0.0)),
            preparing: Some(Preparing {
                all: 12.0,
                watch: 2.0,
                lead_ins: 3.0,
                flights: 4.1,
                refresh: 1.0,
            }),
            ram: 11_700 << 20,
            pc: Some(MemoryStatus {
                total_physical: 32 << 30,
                available_physical: 13 << 30,
                commit_limit: 64 << 30,
                commit_available: 3 << 30,
            }),
            processors: Some((22.4, 51.0)),
            video: Some(VideoMemory {
                budget: 9 << 30,
                used: 10 << 30,
                shared_budget: 30 << 30,
                shared_used: 1 << 30,
            }),
            pools: vec![
                (Pool::BlocksFree, 1 << 30),
                (Pool::Textures, 2 << 30),
                (Pool::TitleCopies, 1 << 30),
                (Pool::FedHeap, 0),
                (Pool::RayTracing, 8 << 20),
                (Pool::FrameGeneration, 73 << 20),
                (Pool::DescriptorHeaps, 200 << 20),
                (Pool::Unnamed, 5 << 30),
            ],
            left: 0,
        }
    }

    /// The reference laptop as the panel names it.
    fn machine() -> Machine {
        Machine {
            console: "Xbox Series X",
            build: Some("1.0.2.1"),
            processor: String::from("Core i9-14900HX"),
            cores: 24,
            megahertz: Some(2_200),
            threads: 32,
            memory: 34_000_000_000,
            modules: Some(Modules {
                count: 2,
                bytes: 32 << 30,
                speed: Some(5_600),
            }),
            card: String::from("RTX 5070 Laptop GPU"),
            card_memory: 8_151 << 20,
        }
    }

    /// The full panel of [`figures`] and [`machine`] with two drawings of
    /// history, for an output of 2560 by 1600.
    fn panel() -> Panel {
        let (figures, machine) = (figures(), machine());
        let mut history = History::default();
        history.add(&summary(), &figures);
        history.add(&summary(), &figures);
        full(Sources {
            summary: &summary(),
            generated: None,
            figures: &figures,
            machine: &machine,
            history: &history,
            output: Some(Output {
                width: 2560,
                height: 1600,
                format: 28,
            }),
        })
    }

    /// The full panel's rows in the reference's order, labels at the left
    /// and values at the right: the frame rate cyan, the console and the
    /// build, the output, the card's busy time worked from its engines'
    /// share of the frame, the submitting thread's waits for it, the draws
    /// with none dropped green, the card's memory red over its budget, the
    /// memory and page file left small and amber, and the pipelines ready;
    /// then the machine in small dim lines and Ravana's name at the foot.
    #[test]
    fn lays_out_the_full_panel() {
        let panel = panel();
        assert_eq!((panel.columns, panel.size), (FULL, Size::Plain));
        let rows: Vec<String> = texts(&panel)
            .into_iter()
            .filter(|(size, _)| *size == Size::Plain)
            .map(|(_, text)| text)
            .collect();
        let labels: Vec<&str> = rows
            .iter()
            .map(|row| row.split('|').next().unwrap())
            .collect();
        assert_eq!(
            labels,
            [
                "FPS",
                "FRAME",
                "LONGEST",
                "CONSOLE",
                "BUILD",
                "OUTPUT",
                "DLSS",
                "FRAME GEN",
                "RAY TRACING",
                "GPU BUSY",
                "WAITS FOR GPU",
                "DRAWS",
                "DROPPED",
                "GAME RAM",
                "VRAM",
                "SHARED",
                "CPU GAME",
                "CPU PC",
                "FREE RAM",
                "SHADERS",
            ]
        );
        let row = |label: &str| joined(right_of(&panel, label));
        assert_eq!(row("FPS"), "31.6");
        assert_eq!(right_of(&panel, "FPS")[0].colour, CYAN);
        assert_eq!(row("FRAME"), "31.6 MS");
        assert_eq!(right_of(&panel, "FRAME")[1].colour, DIM);
        assert_eq!(row("LONGEST"), "96 MS");
        assert_eq!(row("CONSOLE"), "SERIES X");
        assert_eq!(row("BUILD"), "1.0.2.1");
        assert_eq!(row("OUTPUT"), "2560X1600");
        assert_eq!(row("GPU BUSY"), "30.7 MS · 97%");
        assert_eq!(row("WAITS FOR GPU"), "4.1 MS");
        assert_eq!(row("DRAWS"), "3,412");
        assert_eq!(right_of(&panel, "DROPPED")[0].colour, GREEN);
        assert_eq!(row("GAME RAM"), "11.4 GB");
        assert_eq!(row("VRAM"), "10.0/9.0 GB");
        assert_eq!(right_of(&panel, "VRAM")[0].colour, RED);
        assert_eq!(row("SHARED"), "1.0/30.0 GB");
        assert_eq!(row("CPU GAME"), "22%");
        assert_eq!(row("CPU PC"), "51%");
        assert_eq!(row("FREE RAM"), "13.0/32.0 GB");
        assert_eq!(right_of(&panel, "FREE RAM")[0].colour, VALUE);
        assert_eq!(row("RAM + PAGE FILE LEFT"), "3.0 GB");
        assert_eq!(right_of(&panel, "RAM + PAGE FILE LEFT")[0].colour, AMBER);
        assert_eq!(row("SHADERS"), "READY");
        let Line::Text { left, .. } = &panel.lines[0] else {
            panic!("a row");
        };
        assert_eq!(left[0].colour, LABEL);
        let small: Vec<String> = texts(&panel)
            .into_iter()
            .filter(|(size, _)| *size == Size::Small)
            .map(|(_, text)| text)
            .collect();
        assert_eq!(
            small,
            [
                "RAM + PAGE FILE LEFT|3.0 GB",
                "CORE I9-14900HX · 24 CORES|",
                "2.2 GHZ · 32 THREADS|",
                "32 GB · 5600 MT/S · 2 STICKS|",
                "RTX 5070 LAPTOP GPU · 8 GB|",
                &format!("{}|", ravana_core::panel::BRAND),
            ]
        );
    }

    /// The panel's lower part: four strips, each with its label and colour,
    /// then the frame split, its parts in order with the card's busy time
    /// last, and the card memory split with textures and their blocks'
    /// free room together, the empty heap left out and nothing left of a
    /// budget the use is over.
    #[test]
    fn lays_out_strips_and_splits() {
        let panel = panel();
        let strips: Vec<(String, usize, [u8; 3])> = panel
            .lines
            .iter()
            .filter_map(|line| match line {
                Line::Strip {
                    label,
                    values,
                    colour,
                } => Some((label.clone(), values.len(), *colour)),
                _ => None,
            })
            .collect();
        assert_eq!(
            strips,
            [
                (String::from("FPS/30"), 2, CYAN),
                (String::from("CPU"), 2, PINK),
                (String::from("RAM/PC"), 2, AMBER),
                (String::from("VRAM"), 2, GREEN),
            ]
        );
        let bars: Vec<Vec<(&'static str, u16)>> = panel
            .lines
            .iter()
            .filter_map(|line| match line {
                Line::Bar(parts) => {
                    Some(parts.iter().map(|part| (part.name, part.share)).collect())
                }
                _ => None,
            })
            .collect();
        let names =
            |bar: &[(&'static str, u16)]| bar.iter().map(|&(name, _)| name).collect::<Vec<_>>();
        assert_eq!(
            names(&bars[0]),
            ["WATCH", "LEAD-INS", "FLIGHTS", "REFRESH", "OTHER", "GPU"]
        );
        let total: u32 = bars[0].iter().map(|&(_, share)| u32::from(share)).sum();
        assert!((65_530..=65_540).contains(&total), "{total}");
        assert_eq!(
            names(&bars[1]),
            ["TEX", "COPIES", "RT", "FG", "DESC", "OTHER"]
        );
        let tex = u32::from(bars[1][0].1);
        assert!((21_150..21_250).contains(&tex), "{tex}");
    }

    /// The frame-rate strip's top is the console's 30 until a rate more
    /// than 10 past it is kept, a game at 30 with the odd quick second
    /// staying on it, then the step of 30 the highest rate reaches less 10.
    #[test]
    fn scales_the_frame_rate_strip() {
        let figures = figures();
        let mut history = History::default();
        let at = |rate: f64| Summary {
            rate: Some((rate, 1_000.0 / rate)),
            longest: None,
        };
        history.add(&at(38.5), &figures);
        assert_eq!(history.rate_levels(), (30.0, vec![255]));
        history.add(&at(15.0), &figures);
        assert_eq!(history.rate_levels().1, vec![255, 128]);
        history.add(&at(45.0), &figures);
        assert_eq!(history.rate_levels().0, 60.0);
        history.add(&at(200.0), &figures);
        assert_eq!(history.rate_levels().0, 210.0);
    }

    /// The picture's names: DLSS's mode with the size it draws from, off
    /// with the game's own, and frame generation's kind and count.
    #[test]
    fn names_the_picture() {
        let named = |spans: Vec<Span>| joined(&spans);
        assert_eq!(
            named(upscaling(
                Upscaling::Dlss(DlssMode::Balanced),
                Some(([1484, 835], [2560, 1440]))
            )),
            "BALANCED 1484X835"
        );
        assert_eq!(
            named(upscaling(Upscaling::Dlss(DlssMode::UltraPerformance), None)),
            "ULTRA PERF"
        );
        assert_eq!(named(upscaling(Upscaling::Game, None)), "OFF · GAME'S OWN");
        assert_eq!(generation(FrameGeneration::Dlss4x), "DLSS 4X");
        assert_eq!(generation(FrameGeneration::Off), "OFF");
    }

    /// The memory's line gives the modules' size, speed and count, one
    /// module a stick, or the size Windows sees without them.
    #[test]
    fn describes_the_memory() {
        let mut machine = machine();
        assert_eq!(memory_line(&machine), "32 GB · 5600 MT/S · 2 STICKS");
        machine.modules = Some(Modules {
            count: 1,
            bytes: 0,
            speed: None,
        });
        assert_eq!(memory_line(&machine), "32 GB · 1 STICK");
        machine.modules = None;
        assert_eq!(memory_line(&machine), "31.7 GB");
    }
}
