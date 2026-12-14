//! What the panels show, in the look the panel module describes. The
//! counter: one line for the pill, "30 FPS", the frame rate the game draws
//! in gold, and only while frame generation makes frames ", 61 FG (x2)",
//! the rate it shows in sapphire and the frames it shows for each drawn as
//! set, with the colour of the dot before it. The
//! full panel: a row for each fact, its title in full at the left and one
//! value at the right, in sections under gold titles: the frames, what holds
//! their rate down and what to cut first in it; the console and the game's
//! build and the pad in use; how the picture is made, with what ray
//! tracing off lowers and the fill light; the card's work; the game's own
//! memory and the card's; the processors, the PC's memory and the
//! pipelines left to make; the machine in lines of its own; history strips
//! of the frame rate, the processors and both memories across the panel;
//! and Ravana's name at its foot. The sections go when the panel must be
//! shorter, the machine first, then the history, the game, the picture, the
//! system, the memory and the card's work; the frames and the limit never.

use std::collections::VecDeque;

use ravana_core::graphics::{DlssMode, FrameGeneration, RayTracing, Upscaling};

use super::extended::Second;
use super::figures::{Figures, Lists, Machine};
use super::frames::Summary;
use super::limit::{Inputs, Limit, judge};
use super::panel::{
    CRIMSON, Colour, DIM, EMBER, GOLD, LABEL, Line, Panel, SAND, SAPPHIRE, Span, VALUE, label_of,
    span, value,
};
use super::screen::Screen;
use super::sheets::Output;
use super::told::{Gaps, Lowered, Pad};
use crate::draw::fill_light::Amount;
use crate::output::costs::Part;
use crate::output::shapes::{Plane, Shapes};

/// The full panel's least width, in the rows' letters: about half as wide
/// as it is tall.
pub(super) const FULL: u16 = 48;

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
pub(super) fn thousands(count: u64) -> String {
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

/// The frames frame generation shows for each the game draws as `setting`
/// sets it, as the counter gives it: "(x2)" to "(x6)", or "(auto)" where
/// DLSS chooses.
fn frames_set(setting: FrameGeneration) -> String {
    if setting.dynamic() {
        String::from("(auto)")
    } else {
        format!("(x{})", setting.count())
    }
}

/// The counter's line: its pieces in their colours, and the colour of the
/// dot before them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Counter {
    /// The pieces, left to right.
    pub pieces: Vec<Span>,
    /// The dot's colour, by the frame rate; none before a frame.
    pub dot: Option<Colour>,
}

/// The counter: the frame rate the game draws rounded and in gold,
/// "30 FPS", and while `generated` gives the frames frame generation showed
/// for each the game drew, ", 61 FG (x2)", the rate it shows in sapphire
/// and the frames for each drawn as `setting` sets them; the dot by the
/// frame rate; a dash and no dot before any frame.
pub(super) fn counter(
    summary: &Summary,
    generated: Option<f64>,
    setting: FrameGeneration,
) -> Counter {
    let Some((rate, _)) = summary.rate else {
        return Counter {
            pieces: vec![span("-", GOLD), span(" FPS", LABEL)],
            dot: None,
        };
    };
    let mut pieces = vec![span(&format!("{rate:.0}"), GOLD), span(" FPS", LABEL)];
    if let Some(per_frame) = generated {
        pieces.extend([
            span(", ", LABEL),
            span(&format!("{:.0}", rate * per_frame), SAPPHIRE),
            span(" FG ", LABEL),
            span(&frames_set(setting), DIM),
        ]);
    }
    Counter {
        pieces,
        dot: Some(super::pill::dot_for(rate)),
    }
}

/// Adds the frames: the rate in gold, the mean frame time and the
/// longest frame of the last second, and the session's 1% and 0.2% lows
/// of play.
fn frames(panel: &mut Panel, summary: &Summary) {
    let rate = summary
        .rate
        .map_or_else(dash, |(rate, _)| value(&format!("{rate:.1}"), GOLD, ""));
    panel.row("FPS", rate);
    panel.row(
        "FRAME TIME",
        milliseconds(summary.rate.map(|(_, mean)| mean)),
    );
    let longest = summary
        .longest
        .map_or_else(dash, |ms| value(&format!("{ms:.0}"), VALUE, " MS"));
    panel.row("LONGEST FRAME", longest);
    let lows = summary.lows.map_or_else(dash, |(one, fifth)| {
        value(&format!("{one:.1}"), VALUE, &format!(" / {fifth:.1} FPS"))
    });
    panel.row("LOWS 1% / 0.2%", lows);
}

/// The console's name as the panel gives it: without the family's name.
fn console_name(name: &str) -> String {
    name.trim_start_matches("Xbox ").to_uppercase()
}

/// The ranks of the sections, each its own: the card's work, the memory,
/// the system, the picture, the game, the history, and the machine, which
/// goes first.
const RANKS: [u8; 7] = [1, 2, 3, 4, 5, 6, 7];

/// Adds what holds the frame rate down, ember while something does, and
/// what to cut first in it, by `sources`.
fn limit(panel: &mut Panel, sources: &Sources<'_>) {
    let figures = sources.figures;
    let drawn = match crate::effective::effective().upscaling.runs {
        Upscaling::Dlss(_) | Upscaling::Fsr(_) => {
            crate::upscale::record::sizes().map(|(render, _)| render)
        }
        Upscaling::Game => None,
    };
    let inputs = Inputs {
        rate: sources.summary.rate,
        busy: figures.busy,
        second: sources.second,
        lists: sources.lists,
        video: figures.video,
        pc: figures.pc,
        pools: &figures.pools,
        ram: figures.ram,
        drawn,
        relay: sources.relay,
        idle: sources
            .gaps
            .map(|gaps| (gaps.idle, Gaps::most(&gaps.freed_card).first().copied())),
        held: figures.card_state.and_then(|state| state.reasons),
    };
    let Some((limit, cut)) = judge(&inputs) else {
        panel.row("LIMIT", dash());
        panel.row("CUT FIRST", dash());
        return;
    };
    let colour = if limit == Limit::Held { VALUE } else { EMBER };
    panel.row("LIMIT", value(limit.name(), colour, ""));
    let cut = cut.map_or_else(dash, |cut| {
        let mut spans = vec![
            span(&cut.name, VALUE),
            span(&format!(" {}", cut.figure), VALUE),
        ];
        if !cut.unit.is_empty() {
            spans.push(span(cut.unit, DIM));
        }
        spans
    });
    panel.row("CUT FIRST", cut);
}

/// What `panel`, the full panel, shows: the labels of its rows, and the
/// name of what its cut first names, which the extended figures beside it
/// leave out.
pub(super) fn facts(panel: &Panel) -> Vec<String> {
    let mut facts = Vec::new();
    for line in &panel.lines {
        if let Line::Text { left, right } = line {
            let label = label_of(left);
            if label == "CUT FIRST"
                && right.len() > 1
                && let Some(named) = right.first()
            {
                facts.push(named.text.clone());
            }
            facts.push(label);
        }
    }
    facts
}

/// Adds the console the game believes it runs on, the game's build and
/// the pad in use, `pad`, as told.
fn console(panel: &mut Panel, machine: &Machine, pad: Option<(Pad, bool)>) {
    panel.row("CONSOLE", value(&console_name(machine.console), VALUE, ""));
    let build = machine.build.map_or_else(
        || value("UNKNOWN", DIM, ""),
        |build| value(build, VALUE, ""),
    );
    panel.row("BUILD", build);
    panel.row("PAD", pad_value(pad));
}

/// The pad in use on the panel: the keyboard and mouse, or the pad with
/// how it is joined after it, dim, a Sony pad's wireless way being
/// Bluetooth; a dash before one was told.
fn pad_value(pad: Option<(Pad, bool)>) -> Vec<Span> {
    let Some((pad, wireless)) = pad else {
        return dash();
    };
    let (name, way) = match pad {
        Pad::Keyboard => return value("KEYBOARD & MOUSE", VALUE, ""),
        Pad::Xbox => ("XBOX", if wireless { "WIRELESS" } else { "USB" }),
        Pad::DualShock4 => ("DUALSHOCK 4", if wireless { "BLUETOOTH" } else { "USB" }),
        Pad::DualSense => ("DUALSENSE", if wireless { "BLUETOOTH" } else { "USB" }),
    };
    value(name, VALUE, &format!(" {way}"))
}

/// The global illumination's quality while ray tracing is off: the game's
/// own, or its lowest where ray tracing off lowers it too.
fn illumination_value(lowered: Lowered) -> Vec<Span> {
    let quality = if lowered.illumination {
        "LOWEST"
    } else {
        "GAME'S OWN"
    };
    value(quality, VALUE, "")
}

/// What ray tracing off lowers of the game's qualities besides its global
/// illumination: its structures and its reflections, or none.
fn lowered_value(lowered: Lowered) -> Vec<Span> {
    let parts: Vec<&str> = [
        (lowered.structures, "STRUCTS"),
        (lowered.reflections, "REFLECTIONS"),
    ]
    .into_iter()
    .filter_map(|(lower, name)| lower.then_some(name))
    .collect();
    if parts.is_empty() {
        return value("NONE", VALUE, "");
    }
    value(&parts.join(", "), VALUE, "")
}

/// The fill light's amount on the panel: off, its share of the estimate,
/// or an even level.
fn fill_value(amount: Amount) -> Vec<Span> {
    match amount {
        Amount::Off => value("OFF", VALUE, ""),
        Amount::Estimate(share) => value(&format!("{share:.1}"), VALUE, ""),
        Amount::Even(level) => value("EVEN", VALUE, &format!(" {level:.2}")),
    }
}

/// A DLSS mode's name on the panel.
const fn mode_name(mode: DlssMode) -> &'static str {
    match mode {
        DlssMode::Dlaa => "DLAA",
        DlssMode::Quality => "QUALITY",
        DlssMode::Balanced => "BALANCED",
        DlssMode::Performance => "PERFORMANCE",
        DlssMode::UltraPerformance => "ULTRA PERFORMANCE",
    }
}

/// The upscaler that runs for `setting`: the game's own, DLAA, or DLSS or
/// FSR in a mode.
fn upscaler(setting: Upscaling) -> String {
    match setting {
        Upscaling::Game => String::from("GAME'S OWN"),
        Upscaling::Dlss(DlssMode::Dlaa) => String::from("DLAA"),
        Upscaling::Dlss(mode) => format!("DLSS {}", mode_name(mode)),
        Upscaling::Fsr(mode) => format!("FSR {}", mode.name().to_uppercase()),
    }
}

/// The size the scene is drawn at for `setting`: the size DLSS or FSR was
/// last asked to draw from, of `sizes`; a dash for the game's own, whose
/// size the game chooses.
fn drawn(setting: Upscaling, sizes: Option<([u32; 2], [u32; 2])>) -> Vec<Span> {
    match (setting, sizes) {
        (Upscaling::Dlss(_) | Upscaling::Fsr(_), Some((render, _))) => {
            value(&format!("{}X{}", render[0], render[1]), VALUE, "")
        }
        _ => dash(),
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
        RayTracing::Hardware => "RT CORES",
    }
}

/// Adds how the picture is made and where it goes: the output and its
/// shape, the monitor frames go to, its mode and their route, as `screen`
/// last told it, the upscaler that runs and the size it draws the scene
/// at, frame generation and ray tracing, with while it is off what it
/// lowers of the game's qualities and the global illumination's quality,
/// and the fill light, as `applied` has them, one fact a row; then the
/// shapes the game makes it in, `shapes`: the view's width
/// over its height, the HUD's stage and where the scene and interface
/// planes go; last, on an AMD card, what AMD Radeon Anti-Lag 2 comes to,
/// and on an NVIDIA card what NVIDIA Reflex does, as `applied` has it.
fn picture(
    panel: &mut Panel,
    (output, screen): (Option<Output>, Option<&Screen>),
    shapes: Shapes,
    applied: Applied,
) {
    let effective = crate::effective::effective();
    let size = output.map_or_else(dash, |output| {
        value(&format!("{}X{}", output.width, output.height), VALUE, "")
    });
    panel.row("OUTPUT", size);
    super::screen::rows(
        panel,
        screen,
        output.map(|output| (output.width, output.height)),
    );
    let upscaling = effective.upscaling.runs;
    panel.row("UPSCALER", value(&upscaler(upscaling), VALUE, ""));
    panel.row(
        "RESOLUTION DRAWN",
        drawn(upscaling, crate::upscale::record::sizes()),
    );
    panel.row(
        "FRAME GENERATION",
        value(&generation(effective.frame_generation.runs), VALUE, ""),
    );
    let runs = effective.ray_tracing.runs;
    panel.row("RAY TRACING", value(tracing_name(runs), VALUE, ""));
    if let (RayTracing::Off, Some(lowered)) = (runs, applied.lowered) {
        panel.row("RT LOWERED", lowered_value(lowered));
        panel.row("GI", illumination_value(lowered));
    }
    panel.row("FILL LIGHT", fill_value(applied.fill));
    let view = shapes
        .view
        .map_or_else(dash, |view| value(&format!("{view:.2}"), VALUE, ""));
    panel.row("VIEW SHAPE", view);
    let stage = shapes.stage.map_or_else(dash, |(width, height)| {
        value(&format!("{width}X{height}"), VALUE, "")
    });
    panel.row("HUD STAGE", stage);
    panel.row("SCENE PLACE", place(shapes.scene));
    panel.row("UI PLACE", place(shapes.interface));
    if crate::host::amd_card() {
        panel.row(
            "ANTI-LAG 2",
            value(anti_lag_name(crate::antilag::standing()), VALUE, ""),
        );
    }
    if let Some(reflex) = applied.reflex {
        panel.row("REFLEX", value(reflex.shown(), VALUE, ""));
    }
}

/// Where a plane goes over the picture: whole, or its width and height as
/// shares of the picture's; a dash before a present gave it.
fn place(plane: Option<Plane>) -> Vec<Span> {
    match plane {
        None => dash(),
        Some(Plane::Whole) => value("WHOLE", VALUE, ""),
        Some(Plane::Placed(width, height)) => value(
            &format!("{}%X{}%", (width + 5) / 10, (height + 5) / 10),
            VALUE,
            "",
        ),
    }
}

/// What Anti-Lag 2 comes to, on an AMD card's panel.
const fn anti_lag_name(standing: crate::antilag::Standing) -> &'static str {
    use crate::antilag::Standing;
    match standing {
        Standing::On => "ON",
        Standing::Generating => "OFF WITH FG",
        Standing::Off => "OFF",
        Standing::Absent => "NOT OFFERED",
    }
}

/// The milliseconds a frame the card was busy: its 3D engine's share of
/// the frame time.
fn card_busy(figures: &Figures, summary: &Summary) -> Option<f64> {
    let (busy, (_, mean)) = figures.busy.zip(summary.rate)?;
    Some(busy / 100.0 * mean)
}

/// Adds the card's work: the milliseconds a frame its 3D engine was busy
/// and that share of the time, the milliseconds the submitting thread
/// waited for it, and the draws a frame and those dropped, ember with any;
/// the waits and the draws from the meter's whole `second`, the counter the
/// extended figures read, where it is known.
fn card(panel: &mut Panel, figures: &Figures, summary: &Summary, second: Option<&Second>) {
    panel.row("GPU BUSY", milliseconds(card_busy(figures, summary)));
    panel.row("GPU LOAD", percent(figures.busy));
    let waits = second
        .map(|second| second.parts[Part::FlightWaits as usize])
        .or_else(|| figures.preparing.map(|preparing| preparing.flights));
    panel.row("WAITS FOR GPU", milliseconds(waits));
    let draws = second
        .map(|second| (second.draws.0, second.draws.1))
        .or(figures.draws);
    let (draws, dropped) = match draws {
        Some((draws, dropped)) => {
            let dropped = whole(dropped);
            let colour = if dropped == 0 { VALUE } else { EMBER };
            (
                value(&thousands(whole(draws)), VALUE, ""),
                value(&thousands(dropped), colour, ""),
            )
        }
        None => (dash(), dash()),
    };
    panel.row("DRAWS A FRAME", draws);
    panel.row("DROPPED A FRAME", dropped);
}

/// Adds the game's memory and the card's: the game's own memory in the
/// PC, the card's memory Windows counts in its commit left out, the card's
/// use of its budget, crimson near or over it, and of the PC's memory it
/// reaches, crimson over it.
fn memory(panel: &mut Panel, figures: &Figures) {
    let ram = super::figures::game_ram(figures.ram, figures.video);
    panel.row("GAME RAM", value(&format!("{:.1}", gib(ram)), VALUE, " GB"));
    let Some(video) = figures.video else {
        panel.row("VRAM", dash());
        panel.row("SHARED GPU MEMORY", dash());
        return;
    };
    let near = bytes_share(video.used, video.budget) > NEAR_BUDGET;
    let colour = if near { CRIMSON } else { VALUE };
    panel.row("VRAM", of_gb(video.used, video.budget, colour));
    let over = video.shared_used > video.shared_budget;
    let colour = if over { CRIMSON } else { VALUE };
    panel.row(
        "SHARED GPU MEMORY",
        of_gb(video.shared_used, video.shared_budget, colour),
    );
}

/// Adds the processors and the PC's memory: the game's and the PC's share
/// of the processors, the memory free, ember under a tenth, the memory and
/// page file left to commit, ember under 4 GiB and crimson under one, and
/// the pipelines: how many are left to make, else the records the warm
/// beside the game has left while it runs, else ready.
fn pc(panel: &mut Panel, figures: &Figures) {
    let (game, busy) = figures
        .processors
        .map_or((None, None), |(game, busy)| (Some(game), Some(busy)));
    panel.row("CPU GAME", percent(game));
    panel.row("CPU PC", percent(busy));
    if let Some(pc) = figures.pc {
        let low = bytes_share(pc.available_physical, pc.total_physical) < FREE_LOW;
        let colour = if low { EMBER } else { VALUE };
        panel.row(
            "PC RAM FREE",
            of_gb(pc.available_physical, pc.total_physical, colour),
        );
        let left = pc.commit_available;
        let colour = if left < COMMIT_LOW.1 {
            CRIMSON
        } else if left < COMMIT_LOW.0 {
            EMBER
        } else {
            VALUE
        };
        panel.row(
            "COMMIT LEFT",
            value(&format!("{:.1}", gib(left)), colour, " GB"),
        );
    } else {
        panel.row("PC RAM FREE", dash());
        panel.row("COMMIT LEFT", dash());
    }
    let shaders = match (figures.left, figures.warming) {
        (0, None) => value("READY", VALUE, ""),
        (0, Some(left)) => vec![
            span("WARMING ", DIM),
            span(&thousands(left), EMBER),
            span(" LEFT", DIM),
        ],
        (left, _) => vec![span("BUILDING ", DIM), span(&thousands(left), EMBER)],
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

/// Adds the machine in lines of its own, as large as the rows and in the
/// labels' colour: the processor and its cores, its clock and threads, the
/// memory, and the card and its memory.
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
        panel.note(&line.to_uppercase(), LABEL);
    }
}

/// Adds the history strips: the frame rate against its top, the PC's
/// processors, its memory and the card's.
fn strips(panel: &mut Panel, history: &History) {
    let (top, rates) = history.rate_levels();
    panel.strip(&format!("FPS/{top:.0}"), rates, GOLD);
    let kept = |values: &VecDeque<u8>| values.iter().copied().collect();
    panel.strip("CPU", kept(&history.processors), EMBER);
    panel.strip("RAM/PC", kept(&history.memory), SAND);
    panel.strip("VRAM", kept(&history.video), SAPPHIRE);
}

/// What the full panel is drawn from.
#[derive(Debug, Clone, Copy)]
pub(super) struct Sources<'a> {
    /// The frames.
    pub summary: &'a Summary,
    /// The figures last gathered.
    pub figures: &'a Figures,
    /// The machine.
    pub machine: &'a Machine,
    /// The history strips.
    pub history: &'a History,
    /// The output the panels go to.
    pub output: Option<Output>,
    /// The meter's last whole second.
    pub second: Option<&'a Second>,
    /// The list threads' last second.
    pub lists: Option<Lists>,
    /// The relay's milliseconds a frame landing flights, when told.
    pub relay: Option<f64>,
    /// The submission line's gaps, when told.
    pub gaps: Option<&'a Gaps>,
    /// The shapes the picture is made in.
    pub shapes: Shapes,
    /// What the run applied beside the figures.
    pub applied: Applied,
}

/// What the run applied beside the figures, for the game's and the
/// picture's sections: the pad in use and whether it is wireless, and what
/// ray tracing off lowers of the game's qualities, each as told, none
/// before; and the fill light's amount.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Applied {
    /// The pad in use and whether it is wireless.
    pub pad: Option<(Pad, bool)>,
    /// What ray tracing off lowers.
    pub lowered: Option<Lowered>,
    /// The fill light's amount.
    pub fill: Amount,
    /// What NVIDIA Reflex comes to, on an NVIDIA card.
    pub reflex: Option<crate::reflex::Standing>,
}

impl Applied {
    /// As told now, the fill light's amount as its settings ask.
    pub(super) fn now() -> Self {
        Self {
            pad: super::told::pad(),
            lowered: super::told::rays_lowered(),
            fill: crate::draw::fill_light::settings().amount,
            reflex: crate::reflex::shown().map(|shown| shown.standing),
        }
    }
}

/// The full panel of `sources`.
pub(super) fn full(sources: Sources<'_>) -> Panel {
    let mut panel = Panel::new(FULL);
    let summary = sources.summary;
    frames(&mut panel, summary);
    limit(&mut panel, &sources);
    panel.rank(RANKS[4]);
    panel.heading("GAME");
    console(&mut panel, sources.machine, sources.applied.pad);
    panel.rank(RANKS[3]);
    panel.heading("PICTURE");
    picture(
        &mut panel,
        (sources.output, sources.figures.screen.as_ref()),
        sources.shapes,
        sources.applied,
    );
    panel.rank(RANKS[0]);
    panel.heading("GPU");
    card(&mut panel, sources.figures, summary, sources.second);
    panel.rank(RANKS[1]);
    panel.heading("MEMORY");
    memory(&mut panel, sources.figures);
    panel.rank(RANKS[2]);
    panel.heading("SYSTEM");
    pc(&mut panel, sources.figures);
    panel.rank(RANKS[6]);
    panel.heading("MACHINE");
    machine(&mut panel, sources.machine);
    panel.rank(RANKS[5]);
    panel.heading("HISTORY");
    strips(&mut panel, sources.history);
    panel.rank(0);
    panel.foot();
    panel
}

#[cfg(test)]
mod tests {
    use ravana_core::graphics::{DlssMode, FrameGeneration, Upscaling};
    use ravana_sys::machine::Modules;
    use ravana_sys::memory::MemoryStatus;

    use super::{
        Applied, Counter, FULL, History, Sources, counter, drawn, fill_value, full, generation,
        illumination_value, lowered_value, memory_line, pad_value, thousands, upscaler,
    };
    use crate::draw::fill_light::Amount;
    use crate::output::overlay::figures::{Figures, Machine, Pool, Preparing};
    use crate::output::overlay::frames::Summary;
    use crate::output::overlay::panel::{
        CRIMSON, Colour, DIM, EMBER, GOLD, LABEL, Line, Panel, SAND, SAPPHIRE, STRIP, Span, VALUE,
    };
    use crate::output::overlay::sheets::Output;
    use crate::output::overlay::told::{Gaps, Lowered, Pad};
    use crate::output::shapes::Shapes;
    use crate::video::VideoMemory;

    /// Nothing told of the pad or ray tracing off, the fill light off.
    const NOTHING_TOLD: Applied = Applied {
        pad: None,
        lowered: None,
        fill: Amount::Off,
        reflex: None,
    };

    /// The pad's row names the keyboard and mouse, or the pad and how it is
    /// joined, a Sony pad's wireless way Bluetooth and an Xbox pad's
    /// wireless; a dash before one was told. While ray tracing is off, what
    /// it lowers reads in a row and the global illumination's quality in
    /// another, the game's own or its lowest; the fill light reads its
    /// share, an even level or off.
    #[test]
    fn names_the_pad_ray_tracing_off_and_the_fill_light() {
        let pad = |told| joined(&pad_value(told));
        assert_eq!(pad(None), "-");
        assert_eq!(pad(Some((Pad::Keyboard, false))), "KEYBOARD & MOUSE");
        assert_eq!(pad(Some((Pad::Xbox, true))), "XBOX WIRELESS");
        assert_eq!(pad(Some((Pad::DualSense, true))), "DUALSENSE BLUETOOTH");
        assert_eq!(pad(Some((Pad::DualShock4, false))), "DUALSHOCK 4 USB");
        let kept = Lowered {
            structures: true,
            illumination: false,
            reflections: true,
        };
        assert_eq!(joined(&lowered_value(kept)), "STRUCTS, REFLECTIONS");
        assert_eq!(joined(&lowered_value(Lowered::default())), "NONE");
        assert_eq!(joined(&illumination_value(kept)), "GAME'S OWN");
        let low = Lowered {
            illumination: true,
            ..kept
        };
        assert_eq!(joined(&illumination_value(low)), "LOWEST");
        assert_eq!(joined(&fill_value(Amount::Estimate(0.8))), "0.8");
        assert_eq!(joined(&fill_value(Amount::Even(0.25))), "EVEN 0.25");
        assert_eq!(joined(&fill_value(Amount::Off)), "OFF");
    }

    /// The text of `spans`, joined.
    fn joined(spans: &[Span]) -> String {
        spans.iter().map(|span| span.text.as_str()).collect()
    }

    /// The text lines of `panel`, each its left and right joined by a
    /// stroke, the foot by its left alone.
    fn texts(panel: &Panel) -> Vec<String> {
        panel
            .lines
            .iter()
            .filter_map(|line| match line {
                Line::Text { left, right } => Some(format!("{}|{}", joined(left), joined(right))),
                Line::Foot { left, .. } => Some(format!("{}|", joined(left))),
                Line::Heading(_)
                | Line::Strip { .. }
                | Line::Bar(_)
                | Line::Tabs(_)
                | Line::Meter { .. } => None,
            })
            .collect()
    }

    /// The right side of `panel`'s row titled `label`.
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

    /// Every colour `panel` draws its text, strips and bars in.
    fn colours(panel: &Panel) -> Vec<Colour> {
        panel
            .lines
            .iter()
            .flat_map(|line| match line {
                Line::Text { left, right, .. } => {
                    left.iter().chain(right).map(|span| span.colour).collect()
                }
                Line::Foot { left, credit } => {
                    left.iter().chain(credit).map(|span| span.colour).collect()
                }
                Line::Strip { colour, .. } => vec![*colour],
                Line::Bar(parts) => parts.iter().map(|part| part.colour).collect(),
                Line::Meter { right, .. } => right.iter().map(|span| span.colour).collect(),
                Line::Heading(_) | Line::Tabs(_) => Vec::new(),
            })
            .collect()
    }

    /// Some thirty frames a second.
    fn summary() -> Summary {
        Summary {
            rate: Some((31.6, 31.6)),
            longest: Some(96.4),
            lows: Some((24.3, 21.0)),
        }
    }

    /// Counts take commas.
    #[test]
    fn writes_counts() {
        assert_eq!(thousands(4_942), "4,942");
        assert_eq!(thousands(51_894_123), "51,894,123");
        assert_eq!(thousands(12), "12");
    }

    /// The counter is one line: the rate rounded in gold and "FPS", and
    /// while frame generation makes frames, after a comma, the rate it shows
    /// rounded in sapphire, "FG" and the frames it shows for each drawn as
    /// set, or auto where DLSS chooses; the dot gold at 30; a dash and no
    /// dot before any frame.
    #[test]
    fn counts_frames() {
        let line = |counter: &Counter| joined(&counter.pieces);
        let plain = counter(&summary(), None, FrameGeneration::Off);
        assert_eq!(line(&plain), "32 FPS");
        assert_eq!(plain.dot, Some(GOLD));
        let generated = counter(&summary(), Some(1.93), FrameGeneration::Dlss2x);
        assert_eq!(line(&generated), "32 FPS, 61 FG (x2)");
        let tones: Vec<Colour> = generated.pieces.iter().map(|span| span.colour).collect();
        assert_eq!(tones, [GOLD, LABEL, LABEL, SAPPHIRE, LABEL, DIM]);
        let chosen = counter(&summary(), Some(3.0), FrameGeneration::DlssDynamic);
        assert_eq!(line(&chosen), "32 FPS, 95 FG (auto)");
        let none = counter(&Summary::default(), None, FrameGeneration::Off);
        assert_eq!((line(&none), none.dot), (String::from("- FPS"), None));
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
            warming: None,
            screen: None,
            card_state: None,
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
            figures: &figures,
            machine: &machine,
            history: &history,
            output: Some(Output {
                width: 2560,
                height: 1600,
                format: 28,
            }),
            second: None,
            lists: None,
            relay: None,
            gaps: None,
            shapes: Shapes::default(),
            applied: NOTHING_TOLD,
        })
    }

    /// The full panel is a row for each fact, its title in full at the left
    /// and one value at the right, never two facts in one, in sections under
    /// gold titles.
    #[test]
    fn lays_out_the_full_panel() {
        let panel = panel();
        assert_eq!(panel.columns, FULL);
        let rows: Vec<String> = texts(&panel)
            .into_iter()
            .filter(|text| !text.ends_with('|'))
            .collect();
        let labels: Vec<&str> = rows
            .iter()
            .map(|row| row.split('|').next().unwrap())
            .collect();
        assert_eq!(
            labels,
            [
                "FPS",
                "FRAME TIME",
                "LONGEST FRAME",
                "LOWS 1% / 0.2%",
                "LIMIT",
                "CUT FIRST",
                "CONSOLE",
                "BUILD",
                "PAD",
                "OUTPUT",
                "SHAPE",
                "MONITOR",
                "MODE",
                "ROUTE",
                "UPSCALER",
                "RESOLUTION DRAWN",
                "FRAME GENERATION",
                "RAY TRACING",
                "FILL LIGHT",
                "VIEW SHAPE",
                "HUD STAGE",
                "SCENE PLACE",
                "UI PLACE",
                "GPU BUSY",
                "GPU LOAD",
                "WAITS FOR GPU",
                "DRAWS A FRAME",
                "DROPPED A FRAME",
                "GAME RAM",
                "VRAM",
                "SHARED GPU MEMORY",
                "CPU GAME",
                "CPU PC",
                "PC RAM FREE",
                "COMMIT LEFT",
                "SHADERS",
            ]
        );
        assert!(rows.iter().all(|row| !row.contains('·')), "{rows:#?}");
        let headings: Vec<&str> = panel
            .lines
            .iter()
            .filter_map(|line| match line {
                Line::Heading(title) => Some(title.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(
            headings,
            [
                "GAME", "PICTURE", "GPU", "MEMORY", "SYSTEM", "MACHINE", "HISTORY",
            ]
        );
    }

    /// The full panel's values: the frame rate in gold, the console and the
    /// build, the output, the card's busy time worked from its 3D engine's
    /// share of the frame and that share apart, the waits for it, the draws
    /// with none dropped plain, the card's memory crimson over its budget,
    /// the memory and page file left ember, the pipelines ready; the machine
    /// in lines of its own in the labels' colour and Ravana's name at the
    /// foot in sand.
    #[test]
    fn gives_one_value_a_row() {
        let panel = panel();
        let row = |label: &str| joined(right_of(&panel, label));
        let tone = |label: &str| right_of(&panel, label)[0].colour;
        assert_eq!((row("FPS"), tone("FPS")), (String::from("31.6"), GOLD));
        assert_eq!(row("FRAME TIME"), "31.6 MS");
        assert_eq!(right_of(&panel, "FRAME TIME")[1].colour, DIM);
        assert_eq!(row("LONGEST FRAME"), "96 MS");
        assert_eq!(row("LOWS 1% / 0.2%"), "24.3 / 21.0 FPS");
        assert_eq!((row("LIMIT"), tone("LIMIT")), (String::from("NONE"), VALUE));
        assert_eq!(
            (row("CUT FIRST"), tone("CUT FIRST")),
            (String::from("-"), DIM)
        );
        assert_eq!(row("CONSOLE"), "SERIES X");
        assert_eq!(row("BUILD"), "1.0.2.1");
        assert_eq!(row("OUTPUT"), "2560X1600");
        assert_eq!(row("GPU BUSY"), "30.7 MS");
        assert_eq!(row("GPU LOAD"), "97%");
        assert_eq!(row("WAITS FOR GPU"), "4.1 MS");
        assert_eq!(row("DRAWS A FRAME"), "3,412");
        assert_eq!(
            (row("DROPPED A FRAME"), tone("DROPPED A FRAME")),
            (String::from("0"), VALUE)
        );
        assert_eq!(row("GAME RAM"), "1.4 GB");
        assert_eq!(
            (row("VRAM"), tone("VRAM")),
            (String::from("10.0/9.0 GB"), CRIMSON)
        );
        assert_eq!(row("SHARED GPU MEMORY"), "1.0/30.0 GB");
        assert_eq!(row("CPU GAME"), "22%");
        assert_eq!(row("CPU PC"), "51%");
        assert_eq!(
            (row("PC RAM FREE"), tone("PC RAM FREE")),
            (String::from("13.0/32.0 GB"), VALUE)
        );
        assert_eq!(
            (row("COMMIT LEFT"), tone("COMMIT LEFT")),
            (String::from("3.0 GB"), EMBER)
        );
        assert_eq!(row("SHADERS"), "READY");
        let shaders = |left: u64, warming: Option<u64>| {
            let figures = Figures {
                left,
                warming,
                ..figures()
            };
            let (summary, machine, history) = (summary(), machine(), History::default());
            let panel = full(Sources {
                summary: &summary,
                figures: &figures,
                machine: &machine,
                history: &history,
                output: None,
                second: None,
                lists: None,
                relay: None,
                gaps: None,
                shapes: Shapes::default(),
                applied: NOTHING_TOLD,
            });
            joined(right_of(&panel, "SHADERS"))
        };
        assert_eq!(shaders(0, Some(1_234)), "WARMING 1,234 LEFT");
        assert_eq!(shaders(12, Some(1_234)), "BUILDING 12");
        let Line::Text { left, .. } = &panel.lines[0] else {
            panic!("a row");
        };
        assert_eq!(left[0].colour, LABEL);
        let notes: Vec<String> = texts(&panel)
            .into_iter()
            .filter(|text| text.ends_with('|'))
            .collect();
        let note_colours: Vec<Colour> = panel
            .lines
            .iter()
            .filter_map(|line| match line {
                Line::Text { left, right } if right.is_empty() => Some(left[0].colour),
                Line::Foot { left, .. } => Some(left[0].colour),
                _ => None,
            })
            .collect();
        assert_eq!(note_colours, [LABEL, LABEL, LABEL, LABEL, SAND]);
        assert_eq!(
            notes,
            [
                "CORE I9-14900HX · 24 CORES|",
                "2.2 GHZ · 32 THREADS|",
                "32 GB · 5600 MT/S · 2 STICKS|",
                "RTX 5070 LAPTOP GPU · 8 GB|",
                &format!("{}|", ravana_core::panel::BRAND),
            ]
        );
    }

    /// With the meter's whole second known, the waits for the card and the
    /// draws come from it, the counter the extended figures read, not from
    /// the figures gathered apart; the full panel's facts are its rows'
    /// labels and what its cut first names.
    #[test]
    fn reads_one_counter_for_each_figure() {
        let (figures, machine) = (figures(), machine());
        let history = History::default();
        let second = crate::output::overlay::scenes::second();
        let panel = full(Sources {
            summary: &summary(),
            figures: &figures,
            machine: &machine,
            history: &history,
            output: None,
            second: Some(&second),
            lists: None,
            relay: None,
            gaps: None,
            shapes: Shapes::default(),
            applied: NOTHING_TOLD,
        });
        assert_eq!(joined(right_of(&panel, "WAITS FOR GPU")), "6.5 MS");
        assert_eq!(joined(right_of(&panel, "DRAWS A FRAME")), "3,412");
        assert_eq!(
            (
                joined(right_of(&panel, "DROPPED A FRAME")),
                right_of(&panel, "DROPPED A FRAME")[0].colour
            ),
            (String::from("12"), EMBER)
        );
        let facts = super::facts(&panel);
        assert!(facts.contains(&String::from("WAITS FOR GPU")));
        assert!(facts.contains(&String::from("CUT FIRST")));
    }

    /// At 18 frames a second, the card's memory within its budget, where
    /// the line's gaps are told and the card stood idle between flights
    /// for more than a fifth of the frame, what
    /// holds the frame rate down is the card standing idle, and what to cut
    /// first is what most freed the line in its gaps, with its
    /// milliseconds; without the gaps, or with the card idle less, the
    /// card's work as before.
    #[test]
    fn names_the_card_standing_idle() {
        let (mut figures, machine) = (figures(), machine());
        figures.video = None;
        let history = History::default();
        let slow = crate::output::overlay::scenes::summary();
        let built = |gaps| {
            full(Sources {
                summary: &slow,
                figures: &figures,
                machine: &machine,
                history: &history,
                output: None,
                second: None,
                lists: None,
                relay: None,
                gaps,
                shapes: Shapes::default(),
                applied: NOTHING_TOLD,
            })
        };
        let told = crate::output::overlay::scenes::gaps();
        let idle = built(Some(&told));
        assert_eq!(joined(right_of(&idle, "LIMIT")), "GPU IDLE");
        assert_eq!(joined(right_of(&idle, "CUT FIRST")), "UNGATHERED 13.4 MS");
        let calm = Gaps {
            idle: 2.0,
            ..Gaps::default()
        };
        let busy = built(Some(&calm));
        let untold = built(None);
        assert_eq!(
            joined(right_of(&busy, "LIMIT")),
            joined(right_of(&untold, "LIMIT"))
        );
        assert_ne!(joined(right_of(&untold, "LIMIT")), "GPU IDLE");
    }

    /// The panel's lower part: four strips, each with its label and colour.
    #[test]
    fn lays_out_strips() {
        let panel = panel();
        let strips: Vec<(String, usize, Colour)> = panel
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
                (String::from("FPS/30"), 2, GOLD),
                (String::from("CPU"), 2, EMBER),
                (String::from("RAM/PC"), 2, SAND),
                (String::from("VRAM"), 2, SAPPHIRE),
            ]
        );
        assert!(panel.lines.iter().all(|line| !matches!(line, Line::Bar(_))));
    }

    /// The sections go in their order when the panel must be shorter: the
    /// machine first, then the history, the game, the picture, the system,
    /// the memory and the card's work; the frames, the limit and Ravana's
    /// name never.
    #[test]
    fn ranks_its_sections() {
        let panel = panel();
        let headings = |panel: &Panel| -> Vec<String> {
            panel
                .lines
                .iter()
                .filter_map(|line| match line {
                    Line::Heading(title) => Some(title.clone()),
                    _ => None,
                })
                .collect()
        };
        assert_eq!(panel.least_useful(), 7);
        assert_eq!(
            headings(&panel.without(7)),
            ["GAME", "PICTURE", "GPU", "MEMORY", "SYSTEM", "HISTORY"]
        );
        assert_eq!(
            headings(&panel.without(5)),
            ["PICTURE", "GPU", "MEMORY", "SYSTEM"]
        );
        assert_eq!(headings(&panel.without(3)), ["GPU", "MEMORY"]);
        let shortest = panel.without(1);
        assert_eq!(headings(&shortest), Vec::<String>::new());
        let labels: Vec<String> = texts(&shortest)
            .into_iter()
            .map(|text| text.split('|').next().unwrap_or_default().to_owned())
            .collect();
        assert_eq!(
            labels,
            [
                "FPS",
                "FRAME TIME",
                "LONGEST FRAME",
                "LOWS 1% / 0.2%",
                "LIMIT",
                "CUT FIRST",
                ravana_core::panel::BRAND
            ]
        );
    }

    /// No colour of the references' is drawn: not their cyan, green, pink,
    /// red, amber, blue or ground, in the counter, the full panel or the
    /// strip along the top.
    #[test]
    fn keeps_to_ravanas_own_colours() {
        let theirs: [Colour; 8] = [
            [0x4F, 0xD6, 0xE8],
            [0x3D, 0xDC, 0x97],
            [0xE8, 0x60, 0x9F],
            [0x5F, 0x9B, 0xFF],
            [0xFF, 0x6F, 0xB1],
            [0xFF, 0x5C, 0x6C],
            [0xFF, 0xB3, 0x47],
            [0x15, 0x15, 0x1F],
        ];
        let counted = counter(&summary(), Some(2.0), FrameGeneration::Dlss2x);
        let drawn: Vec<Colour> = colours(&panel())
            .into_iter()
            .chain(counted.pieces.iter().map(|piece| piece.colour))
            .chain(counted.dot)
            .chain(STRIP)
            .collect();
        for colour in drawn {
            assert!(!theirs.contains(&colour), "{colour:02X?}");
        }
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
            lows: None,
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

    /// The picture's names: the upscaler apart from the size it draws at,
    /// the size known only for DLSS, and frame generation's kind and count.
    #[test]
    fn names_the_picture() {
        assert_eq!(upscaler(Upscaling::Game), "GAME'S OWN");
        assert_eq!(
            upscaler(Upscaling::Dlss(DlssMode::Balanced)),
            "DLSS BALANCED"
        );
        assert_eq!(upscaler(Upscaling::Dlss(DlssMode::Dlaa)), "DLAA");
        let sizes = Some(([1484, 835], [2560, 1440]));
        assert_eq!(
            joined(&drawn(Upscaling::Dlss(DlssMode::Balanced), sizes)),
            "1484X835"
        );
        assert_eq!(joined(&drawn(Upscaling::Game, sizes)), "-");
        assert_eq!(drawn(Upscaling::Game, sizes)[0].colour, DIM);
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

    /// The picture's shapes come in its group: the view's width over its
    /// height to two places, the stage the HUD is laid out on, and each
    /// plane's place, whole or its width and height as shares of the
    /// picture's; dashes before the game gave them.
    #[test]
    fn shows_the_shapes_of_the_picture() {
        let output = Output {
            width: 3440,
            height: 1440,
            format: 28,
        };
        let shaped = crate::output::overlay::scenes::full(output);
        assert_eq!(joined(right_of(&shaped, "VIEW SHAPE")), "2.39");
        assert_eq!(joined(right_of(&shaped, "HUD STAGE")), "5160X2160");
        assert_eq!(joined(right_of(&shaped, "SCENE PLACE")), "WHOLE");
        assert_eq!(joined(right_of(&shaped, "UI PLACE")), "75%X100%");
        let plain = panel();
        assert_eq!(joined(right_of(&plain, "VIEW SHAPE")), "-");
        assert_eq!(joined(right_of(&plain, "HUD STAGE")), "-");
        assert_eq!(joined(right_of(&plain, "SCENE PLACE")), "-");
        assert_eq!(joined(right_of(&plain, "UI PLACE")), "-");
        assert_eq!(Shapes::default().view, None);
    }
}
