//! The status panels. The counter: the frame rate the game draws, alone and
//! large, with the rate frame generation shows in brackets only while it
//! makes frames. The full panel, in Ravana's look, framed with the accent along
//! its top under a title band naming Ravana and the console, its sections
//! between thin rules, labels quiet at the left and values plain at the
//! right, colour only where a figure means something: the frames, with a
//! graph of the last ones and the long ones warm, the slowest hundredth
//! and thousandth of the last minute's and its longest; how the picture is
//! made; the card's work; the game's and the PC's memory and processors;
//! the card's memory used, budgeted and in all, a bar of what each of
//! Ravana's pools holds and a row for each that holds much; history
//! strips of the frame rate, the processors and both memories; and the
//! pipelines and the machine.

use std::collections::VecDeque;

use ravana_core::graphics::{FrameGeneration, RayTracing, Upscaling};

use super::figures::{Figures, Machine, Pool};
use super::frames::Summary;
use super::panel::{ACCENT, Colour, DONE, FAILED, Kind, PLAIN, Panel, QUIET, WARNING, piece};
use super::sheets::Output;

/// The counter's width without frame generation's rate: three figures
/// large and "fps".
pub(super) const COUNTER: u16 = 10;

/// The counter's width with it: room for the rate in brackets.
pub(super) const COUNTER_GENERATED: u16 = 17;

/// The full panel's width.
pub(super) const FULL: u16 = 32;

/// A pool with less than this on the card has no row of its own.
const ROW_LEAST: u64 = 16 << 20;

/// The frame time at the graph's top at the least, a frame at 30 a second.
const GRAPH_TOP_MS: f64 = 1_000.0 / 30.0;

/// A frame longer than this many times the graph's middle one is warm.
const LONG: f64 = 1.5;

/// The values a history strip keeps.
pub(super) const HISTORY: usize = 120;

/// The column a history strip's values start at.
const STRIP_FROM: u16 = 6;

/// The frame rate at a history strip's top at the least.
const RATE_TOP: f64 = 60.0;

/// The history strips' colours: the frame rate, the processors, the PC's
/// memory and the card's.
const STRIPS: [Colour; 4] = [ACCENT, [182, 136, 240], [214, 162, 112], [104, 196, 166]];

/// The PC's free memory under this share of it is low.
const FREE_LOW: f64 = 0.10;

/// Commit left under this many bytes is low, and under the second short.
const COMMIT_LOW: (u64, u64) = (4 << 30, 1 << 30);

/// The card's use over this share of its budget is near it.
const NEAR_BUDGET: f64 = 0.9;

/// What the history strips hold: each a value of 0 to 255 a drawing of
/// the full panel, oldest first.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct History {
    /// The frame rate against the larger of 60 and the strip's highest.
    rates: VecDeque<f64>,
    /// The PC's processors' busy share.
    processors: VecDeque<u8>,
    /// The PC's memory in use.
    memory: VecDeque<u8>,
    /// The card's memory in use against its budget.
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

    /// The frame rates as strip values, against the larger of 60 and the
    /// highest kept.
    fn rate_levels(&self) -> Vec<u8> {
        let top = self.rates.iter().copied().fold(RATE_TOP, f64::max);
        self.rates.iter().map(|&rate| level(rate / top)).collect()
    }
}

/// `bytes` as a pool's row gives it: GB with a tenth from 1 GiB, else MB.
fn size(bytes: u64) -> String {
    if bytes >= 1 << 30 {
        format!("{:.1} GB", gib(bytes))
    } else {
        format!("{} MB", bytes >> 20)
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

/// A frame time as the rate it makes and itself, in the columns every such
/// row shares: a tenth of a millisecond under 100 ms.
fn rate_and_time(ms: f64) -> String {
    let time = if ms < 99.95 {
        format!("{ms:.1}")
    } else {
        format!("{ms:.0}")
    };
    format!("{:>3.0} fps {time:>6} ms", 1_000.0 / ms.max(0.001))
}

/// Adds the head line: the rate large, the generated rate in brackets when
/// frame generation runs, "fps", and the mean frame time at the right when
/// `timed`; a dash before a frame.
fn head(panel: &mut Panel, summary: &Summary, generated: Option<f64>, timed: bool) {
    let mut pieces = Vec::new();
    let Some((rate, mean)) = summary.rate else {
        pieces.push(piece(0, "-", ACCENT));
        pieces.push(piece(3, "fps", QUIET));
        panel.push(Kind::Head, pieces);
        return;
    };
    let large = format!("{rate:.0}");
    let mut after = u16::try_from(large.len() * 2 + 1).unwrap_or(u16::MAX);
    pieces.push(piece(0, &large, ACCENT));
    if let Some(per_frame) = generated {
        let shown = format!("({:.0})", rate * per_frame);
        let width = u16::try_from(shown.len()).unwrap_or(u16::MAX);
        pieces.push(piece(after, &shown, DONE));
        after += width + 1;
    }
    pieces.push(piece(after, "fps", QUIET));
    if timed {
        let time = format!("{mean:.1} ms");
        pieces.push(piece(panel.right(&time), &time, PLAIN));
    }
    panel.push(Kind::Head, pieces);
}

/// The counter: the frame rate the game draws, large, with frame
/// generation's in brackets when `generated` gives the frames it showed for
/// each drawn.
pub(super) fn counter(summary: &Summary, generated: Option<f64>) -> Panel {
    let columns = if generated.is_some() {
        COUNTER_GENERATED
    } else {
        COUNTER
    };
    let mut panel = Panel::new(columns, false);
    head(&mut panel, summary, generated, false);
    panel
}

/// The graph of `times`, in milliseconds, oldest first: its top the
/// longest and at least a frame at 30 a second, a frame longer than half
/// again the middle one warm.
fn graph(times: &[f64]) -> Vec<(u8, Colour)> {
    let mut sorted = times.to_vec();
    sorted.sort_by(f64::total_cmp);
    let middle = sorted.get(sorted.len() / 2).copied().unwrap_or(0.0);
    let top = sorted.last().copied().unwrap_or(0.0).max(GRAPH_TOP_MS);
    times
        .iter()
        .map(|&ms| {
            let colour = if ms > LONG * middle { WARNING } else { ACCENT };
            (level(ms / top), colour)
        })
        .collect()
}

/// `bytes` as a share of `scale`, in 65,535ths.
fn part(bytes: u64, scale: u64) -> u16 {
    let share = u128::from(bytes) * u128::from(u16::MAX) / u128::from(scale.max(1));
    u16::try_from(share).unwrap_or(u16::MAX)
}

/// The name of an upscaling setting on the panel.
fn upscaling(setting: Upscaling) -> String {
    match setting {
        Upscaling::Game => String::from("the game's own"),
        Upscaling::Dlss(mode) => format!("DLSS {}", mode.name()),
        Upscaling::Fsr(mode) => format!("FSR {}", mode.name()),
    }
}

/// The name of a frame generation setting on the panel.
fn generation(setting: FrameGeneration) -> String {
    match setting {
        FrameGeneration::Off => String::from("off"),
        FrameGeneration::DlssDynamic => String::from("DLSS, as it chooses"),
        other => {
            let maker = other
                .key()
                .split('-')
                .next()
                .unwrap_or_default()
                .to_uppercase();
            format!("{maker} {}x", other.count())
        }
    }
}

/// The name of a ray tracing setting on the panel.
const fn tracing_name(setting: RayTracing) -> &'static str {
    match setting {
        RayTracing::Off => "off",
        RayTracing::Software => "on the shader cores",
        RayTracing::Hardware => "on the ray cores",
    }
}

/// Adds how the picture is made: the output, the upscaling, the frame
/// generation and the ray tracing that run.
fn picture(panel: &mut Panel, output: Option<Output>) {
    let effective = crate::effective::effective();
    let size = output.map_or_else(
        || String::from("-"),
        |output| format!("{}x{}", output.width, output.height),
    );
    panel.row("output", &size, PLAIN);
    panel.row("upscaling", &upscaling(effective.upscaling.runs), PLAIN);
    panel.row(
        "frame gen",
        &generation(effective.frame_generation.runs),
        PLAIN,
    );
    panel.row(
        "ray tracing",
        tracing_name(effective.ray_tracing.runs),
        PLAIN,
    );
}

/// Adds the card's work: how busy it was, what a frame copied up, the
/// draws a frame and those dropped, green with none.
fn card(panel: &mut Panel, figures: &Figures) {
    let dash = || String::from("-");
    panel.row(
        "card busy",
        &figures.busy.map_or_else(dash, |busy| format!("{busy:.0}%")),
        PLAIN,
    );
    panel.row(
        "copied",
        &figures
            .copied
            .map_or_else(dash, |copied| format!("{copied:.0} MB a frame")),
        PLAIN,
    );
    let (draws, dropped) = figures.draws.unwrap_or((0.0, 0.0));
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "draws a frame are far below 2^52"
    )]
    let draws = draws.round().max(0.0) as u64;
    panel.row("draws", &format!("{} a frame", thousands(draws)), PLAIN);
    let dropped_colour = if dropped < 0.5 { DONE } else { WARNING };
    panel.row("dropped", &format!("{dropped:.0} a frame"), dropped_colour);
}

/// Adds the game's and the PC's memory and processors: the game's private
/// memory, the PC's free memory, low under a tenth, the commit left, low
/// under 4 GiB and short under 1 GiB, and the processors' shares.
fn pc(panel: &mut Panel, figures: &Figures) {
    panel.row("game RAM", &format!("{:.1} GB", gib(figures.ram)), PLAIN);
    if let Some(pc) = figures.pc {
        let free = bytes_share(pc.available_physical, pc.total_physical);
        let colour = if free < FREE_LOW { WARNING } else { PLAIN };
        let text = format!(
            "{:.1} of {:.1} GB free",
            gib(pc.available_physical),
            gib(pc.total_physical)
        );
        panel.row("PC RAM", &text, colour);
        let left = pc.commit_available;
        let colour = if left < COMMIT_LOW.1 {
            FAILED
        } else if left < COMMIT_LOW.0 {
            WARNING
        } else {
            PLAIN
        };
        panel.row("commit left", &format!("{:.1} GB", gib(left)), colour);
    }
    let processors = figures.processors.map_or_else(
        || String::from("-"),
        |(game, pc)| format!("game {game:.0}% · PC {pc:.0}%"),
    );
    panel.row("CPU", &processors, PLAIN);
}

/// Adds the card's memory: the use, the budget and the card's own in all,
/// amber near the budget and red over it; a bar of the pools stacked
/// largest first, what no pool names last, on a scale of the largest of
/// those figures, marked at the budget; a row with a mark of its colour for
/// each pool holding 16 MiB or more, largest first; then the shared memory.
fn memory(panel: &mut Panel, figures: &Figures, own: u64) {
    let Some(video) = figures.video else {
        return;
    };
    let used = bytes_share(video.used, video.budget);
    let colour = if used > 1.0 {
        FAILED
    } else if used > NEAR_BUDGET {
        WARNING
    } else {
        PLAIN
    };
    let triple = format!(
        "{:.1} / {:.1} / {:.1} GB",
        gib(video.used),
        gib(video.budget),
        gib(own)
    );
    panel.row("VRAM", &triple, colour);
    let mut pools: Vec<(Pool, u64)> = figures
        .pools
        .iter()
        .copied()
        .filter(|&(_, bytes)| bytes > 0)
        .collect();
    pools.sort_by_key(|&(pool, bytes)| (pool == Pool::Unnamed, std::cmp::Reverse(bytes)));
    let named: u64 = pools.iter().map(|&(_, bytes)| bytes).sum();
    let scale = own.max(video.used).max(video.budget).max(named);
    let parts = pools
        .iter()
        .map(|&(pool, bytes)| (part(bytes, scale), pool.colour()))
        .collect();
    panel.bar(parts, Some(part(video.budget, scale)), 2);
    pools.sort_by_key(|&(_, bytes)| std::cmp::Reverse(bytes));
    for (pool, bytes) in pools.into_iter().filter(|&(_, bytes)| bytes >= ROW_LEAST) {
        panel.swatch(pool.colour(), pool.name(), &size(bytes));
    }
    let shared = format!(
        "{:.1} / {:.1} GB",
        gib(video.shared_used),
        gib(video.shared_budget)
    );
    let colour = if video.shared_used > video.shared_budget {
        FAILED
    } else {
        PLAIN
    };
    panel.row("shared", &shared, colour);
}

/// Adds the history strips: the frame rate, the PC's processors, its
/// memory and the card's.
fn strips(panel: &mut Panel, history: &History) {
    let rows = [
        ("fps", history.rate_levels()),
        ("cpu", history.processors.iter().copied().collect()),
        ("ram", history.memory.iter().copied().collect()),
        ("vram", history.video.iter().copied().collect()),
    ];
    for ((label, values), colour) in rows.into_iter().zip(STRIPS) {
        panel.push(
            Kind::Strip {
                values,
                colour,
                from: STRIP_FROM,
            },
            vec![piece(0, label, QUIET)],
        );
    }
}

/// Adds the pipelines and the machine, quiet: its processor, threads and
/// memory, and its card.
fn machine(panel: &mut Panel, figures: &Figures, machine: &Machine) {
    panel.row(
        "pipelines",
        &format!("{} ready", thousands(figures.pipelines)),
        PLAIN,
    );
    if !machine.processor.is_empty() {
        panel.note(&machine.processor, QUIET);
    }
    panel.note(
        &format!(
            "{} threads · {:.1} GB",
            machine.threads,
            gib(machine.memory)
        ),
        QUIET,
    );
    if !machine.card.is_empty() {
        panel.note(
            &format!("{} · {:.1} GB", machine.card, gib(machine.card_memory)),
            QUIET,
        );
    }
}

/// What the full panel is drawn from.
#[derive(Debug, Clone, Copy)]
pub(super) struct Sources<'a> {
    /// The frames.
    pub summary: &'a Summary,
    /// The frames shown for each drawn while frame generation runs.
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
    let mut panel = Panel::new(FULL, true);
    let console = sources.machine.console;
    panel.push(
        Kind::Title,
        vec![
            piece(0, ravana_core::panel::BRAND, ACCENT),
            piece(panel.right(console), console, QUIET),
        ],
    );
    head(&mut panel, sources.summary, sources.generated, true);
    panel.push(Kind::Graph(graph(&sources.summary.graph)), Vec::new());
    let labels = ["1% low", "0.1% low", "longest"];
    match sources.summary.lows {
        Some(lows) => {
            for (label, ms) in labels.into_iter().zip(lows) {
                panel.row(label, &rate_and_time(ms), PLAIN);
            }
        }
        None => {
            for label in labels {
                panel.row(label, "-", QUIET);
            }
        }
    }
    panel.rule();
    picture(&mut panel, sources.output);
    panel.rule();
    card(&mut panel, sources.figures);
    panel.rule();
    pc(&mut panel, sources.figures);
    panel.rule();
    memory(&mut panel, sources.figures, sources.machine.card_memory);
    panel.rule();
    strips(&mut panel, sources.history);
    panel.rule();
    machine(&mut panel, sources.figures, sources.machine);
    panel
}

#[cfg(test)]
mod tests {
    use ravana_sys::memory::MemoryStatus;

    use super::{
        COUNTER, COUNTER_GENERATED, FULL, History, Sources, counter, full, rate_and_time, size,
        thousands,
    };
    use crate::output::overlay::figures::{Figures, Machine, Pool};
    use crate::output::overlay::frames::Summary;
    use crate::output::overlay::panel::{ACCENT, DONE, FAILED, Kind, Panel, QUIET, WARNING};
    use crate::output::overlay::sheets::Output;
    use crate::video::VideoMemory;

    /// The text of `panel`'s line `line`, its pieces joined by spaces.
    fn text(panel: &Panel, line: usize) -> String {
        panel.lines[line]
            .pieces
            .iter()
            .map(|piece| piece.text.as_str())
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// The first line of `panel` whose first piece reads `label`.
    fn line_of(panel: &Panel, label: &str) -> usize {
        panel
            .lines
            .iter()
            .position(|line| line.pieces.first().is_some_and(|piece| piece.text == label))
            .unwrap()
    }

    /// Some thirty frames a second, with lows.
    fn summary() -> Summary {
        Summary {
            rate: Some((31.6, 31.6)),
            graph: vec![33.0, 33.0, 80.0, 33.0],
            lows: Some([72.5, 88.8, 96.4]),
        }
    }

    /// Sizes read in GB from a gibibyte and in MB under; counts take
    /// commas; a frame time gives its rate and itself in fixed columns.
    #[test]
    fn writes_sizes_counts_and_times() {
        assert_eq!(size(3 << 30), "3.0 GB");
        assert_eq!(size(350 << 20), "350 MB");
        assert_eq!(thousands(4_942), "4,942");
        assert_eq!(thousands(51_894_123), "51,894,123");
        assert_eq!(thousands(12), "12");
        assert_eq!(rate_and_time(72.5), " 14 fps   72.5 ms");
        assert_eq!(rate_and_time(125.0), "  8 fps    125 ms");
    }

    /// The counter holds the head alone: the rate large in the accent,
    /// then "fps", or the generated rate in brackets first, green and
    /// wider, while frame generation runs; a dash before any frame.
    #[test]
    fn counts_frames() {
        let plain = counter(&summary(), None);
        assert_eq!(plain.columns, COUNTER);
        assert!(!plain.framed);
        assert_eq!(plain.lines.len(), 1);
        assert_eq!(plain.lines[0].kind, Kind::Head);
        assert_eq!(text(&plain, 0), "32 fps");
        assert_eq!(plain.lines[0].pieces[0].colour, ACCENT);
        assert_eq!(plain.lines[0].pieces[1].column, 5);
        let generated = counter(&summary(), Some(2.0));
        assert_eq!(generated.columns, COUNTER_GENERATED);
        assert_eq!(text(&generated, 0), "32 (63) fps");
        assert_eq!(generated.lines[0].pieces[1].colour, DONE);
        assert_eq!(generated.lines[0].pieces[2].column, 10);
        assert_eq!(text(&counter(&Summary::default(), None), 0), "- fps");
    }

    /// The figures of a busy card over its budget, the commit left low.
    fn figures() -> Figures {
        Figures {
            busy: Some(97.2),
            copied: Some(0.4),
            draws: Some((3_412.0, 0.0)),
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
                (Pool::BlocksFree, 3 << 30),
                (Pool::Textures, 2 << 30),
                (Pool::TitleCopies, 1 << 30),
                (Pool::FedHeap, 0),
                (Pool::RayTracing, 8 << 20),
                (Pool::FrameGeneration, 73 << 20),
                (Pool::DescriptorHeaps, 200 << 20),
                (Pool::Unnamed, (3 << 30) + (1 << 29)),
            ],
            pipelines: 4_942,
        }
    }

    /// The reference laptop as the panel names it.
    fn machine() -> Machine {
        Machine {
            console: "Xbox Series X",
            processor: String::from("Core i9-14900HX"),
            threads: 32,
            memory: 32 << 30,
            card: String::from("RTX 5070 Laptop GPU"),
            card_memory: 8 << 30,
        }
    }

    /// The full panel of [`figures`] and [`machine`] with two drawings
    /// of history, for an output of 2560 by 1600.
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

    /// The full panel's top: framed, the title band naming Ravana and the
    /// console, the head with the frame time, the graph with the long frame
    /// amber, the lows, then after a rule the picture, the card with no draws
    /// dropped green, and the memories with the commit left low amber;
    /// values end at the right edge.
    #[test]
    fn lays_out_the_full_panel() {
        let panel = panel();
        assert_eq!(panel.columns, FULL);
        assert!(panel.framed);
        assert_eq!(panel.lines[0].kind, Kind::Title);
        assert_eq!(text(&panel, 0), "RAVANA 1.0.0 Xbox Series X");
        assert_eq!(text(&panel, 1), "32 fps 31.6 ms");
        let Kind::Graph(bars) = &panel.lines[2].kind else {
            panic!("a graph");
        };
        assert_eq!(bars[2], (255, WARNING));
        assert_eq!(text(&panel, 3), "1% low  14 fps   72.5 ms");
        assert_eq!(text(&panel, 5), "longest  10 fps   96.4 ms");
        assert_eq!(panel.lines[6].kind, Kind::Rule);
        let row = |label: &str| text(&panel, line_of(&panel, label));
        assert_eq!(row("output"), "output 2560x1600");
        assert_eq!(row("card busy"), "card busy 97%");
        assert_eq!(row("copied"), "copied 0 MB a frame");
        assert_eq!(row("draws"), "draws 3,412 a frame");
        assert_eq!(
            panel.lines[line_of(&panel, "dropped")].pieces[1].colour,
            DONE
        );
        assert_eq!(row("game RAM"), "game RAM 11.4 GB");
        assert_eq!(row("PC RAM"), "PC RAM 13.0 of 32.0 GB free");
        assert_eq!(
            panel.lines[line_of(&panel, "commit left")].pieces[1].colour,
            WARNING
        );
        assert_eq!(row("CPU"), "CPU game 22% · PC 51%");
        for line in &panel.lines {
            if let [first, value] = line.pieces.as_slice()
                && first.column == 0
                && line.kind == Kind::Text
            {
                let end = usize::from(value.column) + value.text.chars().count();
                assert_eq!(end, usize::from(FULL), "{}", value.text);
            }
        }
    }

    /// The full panel's lower half: the card's memory red over its budget
    /// with its bar marked at the budget and a row with a mark of its colour
    /// for each pool of 16 MiB or more, largest first, the shared memory, the
    /// history strips, and the pipelines and the machine, quiet.
    #[test]
    fn lays_out_memory_history_and_machine() {
        let panel = panel();
        let vram = line_of(&panel, "VRAM");
        assert_eq!(text(&panel, vram), "VRAM 10.0 / 9.0 / 8.0 GB");
        assert_eq!(panel.lines[vram].pieces[1].colour, FAILED);
        let Kind::Bar { parts, mark, thick } = &panel.lines[vram + 1].kind else {
            panic!("a bar");
        };
        assert_eq!((*thick, parts.len()), (2, 7));
        assert_eq!(parts[0].1, Pool::BlocksFree.colour());
        assert_eq!(parts[6].1, Pool::Unnamed.colour());
        assert_eq!(*mark, Some(u16::try_from(65_535_u64 * 9 / 10).unwrap()));
        let rows: Vec<String> = (vram + 2..vram + 8)
            .map(|line| text(&panel, line))
            .collect();
        assert_eq!(
            rows,
            [
                "● named by no pool 3.5 GB",
                "● free in blocks 3.0 GB",
                "● texture copies 2.0 GB",
                "● title memory copies 1.0 GB",
                "● descriptor heaps 200 MB",
                "● frame generation 73 MB",
            ]
        );
        assert_eq!(
            panel.lines[vram + 2].pieces[0].colour,
            Pool::Unnamed.colour()
        );
        assert_eq!(text(&panel, vram + 8), "shared 1.0 / 30.0 GB");
        let strip = line_of(&panel, "fps");
        let Kind::Strip {
            values,
            colour,
            from,
        } = &panel.lines[strip].kind
        else {
            panic!("a strip");
        };
        assert_eq!((values.len(), *colour, *from), (2, ACCENT, 6));
        assert_eq!(text(&panel, strip + 3), "vram");
        let pipelines = line_of(&panel, "pipelines");
        assert_eq!(text(&panel, pipelines), "pipelines 4,942 ready");
        assert_eq!(text(&panel, pipelines + 1), "Core i9-14900HX");
        assert_eq!(text(&panel, pipelines + 2), "32 threads · 32.0 GB");
        assert_eq!(text(&panel, pipelines + 3), "RTX 5070 Laptop GPU · 8.0 GB");
        assert_eq!(panel.lines[pipelines + 3].pieces[0].colour, QUIET);
    }
}
