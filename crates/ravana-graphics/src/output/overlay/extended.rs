//! The extended figures on F3, for finding what holds a frame up, in the
//! full panel's look and beside it, compact, every figure in one home: the
//! rows the full panel shows left out while both show, as the frame time
//! and the card's busy time, which stand here only under the counter
//! alone, and every figure read from the counter the full panel reads it
//! from. The frame and the submitting
//! thread's preparing of it, a bar of preparing's parts against the frame
//! with their names inside, a row for each of its longest parts, marked in
//! the part's colour, and the rest in one row, then the list threads'
//! applying and the card's busy time; the card's clocks, heat and power
//! as its driver last told them, with what holds its clocks down, ember
//! while something does, blank for cards not NVIDIA's; where the card's
//! memory goes, a bar
//! of its parts against the budget, the pieces resting until the card is
//! past them among them, with the largest in rows of their own, the
//! clamps' buffers kept, the copies against their line and those in the
//! PC's memory against theirs, and Ravana's own share of the PC's memory:
//! the streamed pool against its budget, the memory the allotments hold
//! against their buffers whole, and its heap with the shaders it holds;
//! then the submission
//! line, a bar of its
//! thread's time by the kind of job against the frame, the card idle
//! between flights with what most freed the line in it and what its mixed
//! waits most stood at, and how much the
//! questions asked ahead covered; the work off the line, the write watch's
//! kernel calls outside the submissions' queries with the caller that
//! took most, the heap buffer passes, the read-back objects' landings and
//! the relay's, with the line's waits while the flights held as many lists
//! as it lets fly; the host's two queues, a bar of their
//! runs and the waits for each other; what goes up to the card and comes
//! back, with the texture views standing in for uploads to come, the slots
//! missed and the blank streamed-texture slots submissions met, the sends ahead of the lists and the game's reading from disk; what held a frame, the workers a hold added and the slots kept on
//! their old pictures; the draws, those left out, the staged views and the
//! scratch slots refused; and, while the title's ray-tracing structures are
//! built on the host, their work in the air and what the card's clock
//! taught. Each group ranked by how readily it goes when the panel must be
//! shorter: the ray tracing first, then the work off the line, the
//! traffic, the draws, the two queues, what held a frame, the line, the
//! card's clocks and the memory; the frame's split never. All from the meter's once-a-second line and the lines that speak
//! with it, published by them while a panel of figures shows, and counters
//! kept already.

use std::fmt::Write as _;

use ravana_sys::nvml::Reading;

use super::figures::{Lists, Memory};
use super::panel::{
    Colour, DIM, EMBER, GOLD, LABEL, MAROON, Panel, Part, SAND, SAPPHIRE, Span, VALUE, span, value,
};
use super::screen::Screen;
use super::told::{
    Asked, Barriers, Detail, Drops, Fed, Gaps, Holds, KeptHeaps, Pacing, Queued, Queues, Rays,
    Scratch, Sends, Staged, Staging, Standing, States, Sweep, Told, WHY_NAMES,
};
use crate::output::costs::PARTS;
use crate::video::VideoMemory;

/// The panel's least width, in the rows' letters.
pub(super) const COLUMNS: u16 = 44;

/// A part with less than this many milliseconds a frame has no row.
const ROW_LEAST_MS: f64 = 0.05;

/// The parts of preparing with a row of their own, the longest; the rest
/// share one.
const PART_ROWS: usize = 3;

/// The memory parts with a row of their own, the largest.
const MEMORY_ROWS: usize = 2;

/// A hold longer than this many milliseconds a frame is ember.
pub(super) const HELD_LONG_MS: f64 = 0.5;

/// Texture views standing in for uploads to come, a frame, from which the
/// figure, told to a tenth, is ember.
const STANDING_SHOWN: f64 = 0.05;

/// Waiting for the line's room longer than this many milliseconds a frame
/// is ember.
const ROOM_LONG_MS: f64 = 1.0;

/// The card idle between flights longer than this many milliseconds a
/// frame is ember.
const IDLE_LONG_MS: f64 = 5.0;

/// Work off the line longer than this many milliseconds a frame is ember.
const OFF_LONG_MS: f64 = 2.0;

/// The room's sweeps longer than this many milliseconds a frame are ember.
const SWEEP_LONG_MS: f64 = 2.0;

/// Handler milliseconds per frame above which the console faults row is
/// ember.
const CONSOLE_LONG_MS: f64 = 0.5;

/// The ranks of the groups, each its own: the memory, the card's clocks,
/// the line, what held a frame, the two queues, the draws, the traffic,
/// the work off the line, and the ray tracing, which goes first.
const RANKS: [u8; 9] = [1, 2, 3, 4, 5, 6, 7, 8, 9];

/// The barrier group's rank: it goes before the ray tracing, after the
/// picture.
const BARRIERS_RANK: u8 = 10;

/// The picture group's rank: the first to go, as it tells where frames go
/// rather than what holds one up.
const PICTURE_RANK: u8 = 11;

/// The submission line's thread's time by the kind of job, in its line's
/// order, then its other work: the name inside the bar and the colour.
const LINE_KINDS: [(&str, Colour); 5] = [
    ("RUNS", SAPPHIRE),
    ("PRESENTS", GOLD),
    ("MAPS", SAND),
    ("FENCES", MAROON),
    ("OTHER", DIM),
];

/// The host's two queues in the bar of their runs: the name inside it and
/// the colour.
const QUEUE_PARTS: [(&str, Colour); 2] = [("MAIN", GOLD), ("SECOND", SAPPHIRE)];

/// The reasons the waits for the other queue name, the most waited for
/// first.
const WAIT_REASONS: usize = 2;

/// The parts of the submitting thread's preparing, in the meter's order,
/// the time in none of them last: the name inside the bar, the row's title
/// and the colour.
pub(super) const PART_NAMES: [(&str, &str, Colour); PARTS + 1] = [
    ("SWEEP", "THE ROOM'S SWEEP", [0xA8, 0x9C, 0x8C]),
    ("WATCH", "WATCH ASKS", GOLD),
    ("REFRESH", "REFRESHES", SAND),
    ("COPIES", "TITLE COPIES", [0xFF, 0xDD, 0x8A]),
    ("FILLS", "FILLS", [0x4A, 0x6A, 0xB8]),
    ("ROUNDS", "DESCRIPTOR ROUNDS", [0xA8, 0xC2, 0xFF]),
    ("SENDS", "SENDS", SAPPHIRE),
    ("REHASH", "REHASHES", [0xC8, 0x5A, 0x7A]),
    ("SNAPS", "SNAPSHOTS", [0xB0, 0x96, 0x64]),
    ("LEAD-INS", "LEAD-INS", EMBER),
    ("REMAKES", "SLOT REMAKES", [0xC8, 0x5A, 0x1E]),
    ("FLIGHTS", "WAITS FOR GPU", MAROON),
    ("CLEARING", "CLEARING THE WAY", [0x8C, 0xB4, 0x9A]),
    ("PLANS", "PLANS OF WRITES", [0x9A, 0x82, 0xC8]),
    ("AHEAD", "SENT AHEAD", [0x6E, 0xA8, 0xB8]),
    ("QUEUEING", "QUEUEING", [0xD8, 0xB0, 0x6A]),
    ("OTHER", "OTHER", DIM),
];

/// The memory split's budget left: a little lighter than the track.
const LEFT: Colour = [0x33, 0x29, 0x20];

/// The memory split's parts, in order: textures in the pool's blocks, the
/// room lying free in those blocks, the pieces resting there until the
/// card is past them, Ravana's buffers on the card, textures made apart
/// from the blocks, the rest of the card's use, and the budget left; the
/// name inside the bar, the row's title and the colour.
const MEMORY_PARTS: [(&str, &str, Colour); 7] = [
    ("TEX", "TEXTURES IN BLOCKS", GOLD),
    ("ROOM", "FREE IN BLOCKS", [0x8C, 0x6E, 0x3C]),
    ("RESTING", "RESTING IN BLOCKS", [0x5C, 0x48, 0x2C]),
    ("BUFS", "CARD BUFFERS", EMBER),
    ("APART", "MADE APART", SAND),
    ("REST", "THE REST", DIM),
    ("FREE", "BUDGET LEFT", LEFT),
];

/// The meter's figures of a second, a frame each, as the extended panel
/// reads them.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Second {
    /// Milliseconds a frame.
    pub frame: f64,
    /// Milliseconds preparing in all.
    pub preparing: f64,
    /// Milliseconds of each part of preparing, the time in none last.
    pub parts: [f64; PARTS + 1],
    /// Copies of title memory: milliseconds and megabytes.
    pub copies: (f64, f64),
    /// Textures staged: milliseconds and megabytes.
    pub textures: (f64, f64),
    /// Milliseconds the card ran waited-for work.
    pub card: f64,
    /// Bringing back what shaders wrote: milliseconds and megabytes.
    pub back: (f64, f64),
    /// Draws, those left out, of those how many had their pipeline being
    /// made, and indirect executions.
    pub draws: (f64, f64, f64, f64),
    /// Milliseconds held by uploads, signals and pipelines.
    pub held: (f64, f64, f64),
}

/// The submission line's last second: its depth at each put on average
/// and at its most, its thread's working milliseconds a frame, the
/// milliseconds the title's threads waited for room, and of its thread's
/// those on submissions, presents, page mappings and fences.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Line {
    /// The average depth.
    pub depth: f64,
    /// The deepest.
    pub deepest: u64,
    /// Working milliseconds a frame.
    pub working: f64,
    /// Milliseconds a frame its thread ran on a processor.
    pub running: f64,
    /// Waiting milliseconds a frame.
    pub room: f64,
    /// Its thread's milliseconds a frame on submissions, presents, page
    /// mappings and fences.
    pub kinds: [f64; 4],
}

/// What the extended panel shows.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct Figures {
    /// The meter's last second, once told.
    pub second: Option<Second>,
    /// The line's last second, once told.
    pub line: Option<Line>,
    /// Megabytes a second the game read from disk, over the last look.
    pub read: Option<f64>,
    /// The list threads' last second, once told.
    pub lists: Option<Lists>,
    /// Where memory goes, once told.
    pub memory: Option<Memory>,
    /// The card's memory as Windows budgets it.
    pub video: Option<VideoMemory>,
    /// How busy the card's 3D engine was, in percent.
    pub busy: Option<f64>,
    /// The frame time the full panel shows, from the presents' moments;
    /// the meter's where none is known.
    pub frame: Option<f64>,
    /// What the lines beside the meter's told.
    pub told: Told,
    /// The display frames go to, as the route last looked at it.
    pub screen: Option<Screen>,
    /// The game's output, its width and height in pixels, once known.
    pub output: Option<(u32, u32)>,
    /// The card's clocks, heat and power as its driver last told them;
    /// none on cards not NVIDIA's.
    pub card_state: Option<Reading>,
    /// What NVIDIA Reflex comes to; none on cards not NVIDIA's.
    pub reflex: Option<crate::reflex::Shown>,
}

/// `share` of `whole` as 65,535ths of a bar.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a value clamped to 0 to 65,535"
)]
fn length(share: f64, whole: f64) -> u16 {
    if whole <= 0.0 {
        return 0;
    }
    (share / whole * f64::from(u16::MAX))
        .round()
        .clamp(0.0, f64::from(u16::MAX)) as u16
}

/// `ms` milliseconds to a tenth, in `colour`.
fn milliseconds(ms: f64, colour: Colour) -> Vec<Span> {
    value(&format!("{ms:.1}"), colour, " MS")
}

/// `mb` megabytes to a tenth and `ms` milliseconds after it, dim.
fn traffic_value(mb: f64, ms: f64) -> Vec<Span> {
    value(&format!("{mb:.1}"), VALUE, &format!(" MB · {ms:.1} MS"))
}

/// Adds the title's barriers per frame, `title`: calls with the PC barrier
/// calls recorded for them, UAV waits, transitions, full and aliasing
/// barriers, calls merged, entries dropped and cache syncs passed over,
/// held barriers that met a state call with the calls merged into them
/// after it, and the GPU time at barriers when the card-time stamps are on;
/// then the textures the lists moved by legacy barriers, with those late
/// among the title's work and those at the point of the move before, and
/// Ravana's barriers for records run as made, with those right behind one
/// of the title's; a dash for each not told.
fn barriers(panel: &mut Panel, title: &Barriers) {
    panel.heading("BARRIERS");
    let whole = |figure: f64| super::status::thousands(count(figure));
    panel.row(
        "TITLE CALLS",
        value(
            &whole(title.calls),
            VALUE,
            &format!(" A FRAME · {} RECORDED", whole(title.recorded)),
        ),
    );
    panel.row("UAV WAITS", value(&whole(title.uav), VALUE, ""));
    panel.row("TRANSITIONS", value(&whole(title.transitions), VALUE, ""));
    panel.row(
        "FULL",
        value(
            &whole(title.full),
            VALUE,
            &format!(" · {} ALIASING", whole(title.aliasing)),
        ),
    );
    panel.row(
        "MERGED",
        value(
            &whole(title.merged),
            VALUE,
            &format!(" · {} DROPPED", whole(title.dropped)),
        ),
    );
    panel.row(
        "STATE IN BETWEEN",
        value(
            &whole(title.after_state),
            VALUE,
            &format!(" · {} MERGED ACROSS", whole(title.past_state)),
        ),
    );
    let gpu = title.gpu.map_or_else(dash, |(between, first)| {
        value(
            &format!("{between:.2}"),
            VALUE,
            &format!(" MS · {first:.2} BEFORE WORK"),
        )
    });
    panel.row("GPU AT BARRIERS", gpu);
    let moves = title.moves.map_or_else(dash, |moves| {
        value(
            &whole(moves.all),
            VALUE,
            &format!(
                " · {} LATE · {} JOINED",
                whole(moves.late),
                whole(moves.joined)
            ),
        )
    });
    panel.row("MOVES", moves);
    let made = title.made.map_or_else(dash, |made| {
        value(
            &whole(made.behind + made.alone),
            VALUE,
            &format!(" · {} BEHIND", whole(made.behind)),
        )
    });
    panel.row("MADE BARRIERS", made);
}

/// `milliwatts` in whole watts.
fn whole_watts(milliwatts: u32) -> String {
    format!("{:.0}", f64::from(milliwatts) / 1_000.0)
}

/// Adds the card's clocks, heat and power as its driver last told them,
/// `reading`: the graphics clock with the memory clock and the performance
/// state after it, what NVIDIA Reflex comes to, `reflex`, with its mean
/// sleep dim after it while the sleep runs, the temperature, the power
/// drawn against the limit the driver holds it to with the share of the
/// driver's last sample period the card ran work after it, near 100 where
/// the card limits the frame rate, and what holds the
/// clocks down, ember while anything does; a dash for each figure not
/// told, every one on cards not NVIDIA's, which have no Reflex row.
fn card(panel: &mut Panel, reading: Option<Reading>, reflex: Option<crate::reflex::Shown>) {
    panel.heading("GPU");
    let reading = reading.unwrap_or_default();
    let shown = |figure: Option<u32>| figure.map_or_else(|| String::from("-"), |n| n.to_string());
    let clock = if reading.clock.is_none() && reading.memory_clock.is_none() {
        dash()
    } else {
        let state = reading
            .performance_state
            .map_or_else(String::new, |state| format!(" · P{state}"));
        value(
            &shown(reading.clock),
            VALUE,
            &format!(" MHZ · {} MHZ MEM{state}", shown(reading.memory_clock)),
        )
    };
    panel.row("CLOCK", clock);
    if let Some(reflex) = reflex {
        let sleep = reflex
            .sleep_ms
            .map_or_else(String::new, |ms| format!(" · {ms:.1} MS SLEEP"));
        panel.row("REFLEX", value(reflex.standing.shown(), VALUE, &sleep));
    }
    let heat = reading
        .celsius
        .map_or_else(dash, |celsius| value(&celsius.to_string(), VALUE, " C"));
    panel.row("TEMP", heat);
    let power = reading.milliwatts.map_or_else(dash, |drawn| {
        let limit = reading
            .limit_milliwatts
            .map_or_else(String::new, |limit| format!(" OF {} W", whole_watts(limit)));
        let busy = reading
            .busy
            .map_or_else(String::new, |percent| format!(" · {percent}% BUSY"));
        value(&whole_watts(drawn), VALUE, &format!(" W{limit}{busy}"))
    });
    panel.row("POWER", power);
    let held = reading.reasons.map_or_else(dash, |reasons| {
        let names = crate::output::card_state::held_names(reasons);
        if names.is_empty() {
            value("NONE", VALUE, "")
        } else {
            value(&names.join(", "), EMBER, "")
        }
    });
    panel.row("THROTTLED BY", held);
}

/// `mib` mebibytes in gigabytes to a tenth.
fn gigabytes(mib: f64) -> String {
    format!("{:.1}", mib / 1_024.0)
}

/// `used` of `of` mebibytes in gigabytes, `used` crimson over `of` and the
/// whole dim after a stroke.
fn of_gb(used: f64, of: f64) -> Vec<Span> {
    let colour = if used > of {
        super::panel::CRIMSON
    } else {
        VALUE
    };
    value(&gigabytes(used), colour, &format!("/{} GB", gigabytes(of)))
}

/// A whole count, a figure a frame.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "counts a frame are far below 2^52"
)]
fn count(figure: f64) -> u64 {
    figure.round().max(0.0) as u64
}

/// A dash, dim, for a figure not told yet.
fn dash() -> Vec<Span> {
    value("-", DIM, "")
}

/// A row of `title` marked in `colour` reading `right`.
fn marked(panel: &mut Panel, (title, colour): (&str, Colour), right: Vec<Span>) {
    panel.lines.push(super::panel::Line::Text {
        left: vec![span("● ", colour), span(title, LABEL)],
        right,
    });
}

/// Adds the frame's split: the frame, as the full panel reads it, and its
/// preparing, a bar of preparing's parts against the frame, a row for each
/// of its longest parts over a twentieth of a millisecond that the full
/// panel does not show, `beside`, marked in its colour, the rest in one
/// row, then a list thread's applying, the threads' time shared among
/// them, with a call's cost, the console instructions emulated per frame
/// with the handler time (ember above [`CONSOLE_LONG_MS`]) when reported,
/// and the GPU's busy time. Last, the present age where told: the mean and
/// the most time from the title's present call until the work before it
/// had landed.
fn split(panel: &mut Panel, second: &Second, figures: &Figures, beside: &[String]) {
    let frame = figures.frame.unwrap_or(second.frame);
    panel.row("FRAME TIME", milliseconds(frame, VALUE));
    panel.row("PREPARING", milliseconds(second.preparing, VALUE));
    let scale = second.frame.max(second.preparing);
    let parts = PART_NAMES
        .iter()
        .zip(second.parts)
        .filter(|&(_, ms)| ms > 0.0)
        .map(|(&(name, _, colour), ms)| Part {
            share: length(ms, scale),
            colour,
            name,
        })
        .collect();
    panel.bar(parts);
    let mut rows: Vec<(&str, Colour, f64)> = PART_NAMES
        .iter()
        .zip(second.parts)
        .filter(|&(&(_, title, _), ms)| {
            ms >= ROW_LEAST_MS && !beside.iter().any(|shown| shown == title)
        })
        .map(|(&(_, title, colour), ms)| (title, colour, ms))
        .collect();
    rows.sort_by(|a, b| b.2.total_cmp(&a.2));
    let rest: Vec<f64> = rows.iter().skip(PART_ROWS).map(|&(_, _, ms)| ms).collect();
    for &(title, colour, ms) in rows.iter().take(PART_ROWS) {
        marked(panel, (title, colour), milliseconds(ms, VALUE));
    }
    if !rest.is_empty() {
        let title = format!("{} MORE", rest.len());
        marked(panel, (&title, DIM), milliseconds(rest.iter().sum(), VALUE));
    }
    if let Some(lists) = figures.lists {
        let mut right = milliseconds(lists.per_thread(), VALUE);
        if let Some(each) = lists.per_call() {
            right.push(span(&format!(" · {each:.2} A CALL"), DIM));
        }
        panel.row("A LIST THREAD", right);
    }
    if let Some(console) = figures.told.console {
        let colour = if console.ms > CONSOLE_LONG_MS {
            EMBER
        } else {
            VALUE
        };
        panel.row(
            "CONSOLE FAULTS",
            value(
                &format!("{:.1}", console.faults),
                colour,
                &format!(" A FRAME · {:.2} MS", console.ms),
            ),
        );
    }
    if let Some(busy) = figures.busy {
        panel.row("GPU BUSY", milliseconds(busy / 100.0 * frame, VALUE));
    }
    if let Some(ages) = figures.told.ages {
        panel.row(
            "PRESENT AGE",
            value(
                &format!("{:.1}", ages.mean),
                VALUE,
                &format!(" MS · MOST {:.1} MS", ages.most),
            ),
        );
    }
}

/// Adds where the card's memory goes, `memory` as told against `video`'s
/// budget: a bar of its parts, the largest in rows of their own, the
/// clamps' buffers kept, `clamps` mebibytes, where told, the levels
/// streamed textures are asked below the game's choice with what their
/// drop earned, `detail`, ember with any, where told, the level drops'
/// textures made ahead of the drain a second and those left to it,
/// `drops`, where told, then the card's
/// memory spilled into the PC's, crimson with any, Ravana's own memory in
/// the PC's memory the card reads against that memory's use, and the
/// copies against their line on the card.
fn memory(
    panel: &mut Panel,
    memory: &Memory,
    video: Option<VideoMemory>,
    (clamps, detail, drops): (Option<f64>, Option<Detail>, Option<Drops>),
) {
    panel.heading("WHERE MEMORY GOES");
    let mib = |bytes: u64| f64::from(u32::try_from(bytes >> 20).unwrap_or(u32::MAX));
    let used = video.map_or(memory.card, |video| mib(video.used).max(memory.card));
    let budget = video.map_or(memory.card_line, |video| mib(video.budget));
    let textures = (memory.blocks - memory.blocks_free).max(0.0);
    let resting = memory.resting.clamp(0.0, memory.blocks_free);
    let known = textures + memory.blocks_free + memory.buffers + memory.apart;
    let figures = [
        textures,
        memory.blocks_free - resting,
        resting,
        memory.buffers,
        memory.apart,
        (used - known).max(0.0),
        (budget - used).max(0.0),
    ];
    let scale = used.max(budget);
    let parts = MEMORY_PARTS
        .iter()
        .zip(figures)
        .filter(|&(_, mib)| mib > 0.0)
        .map(|(&(name, _, colour), mib)| Part {
            share: length(mib, scale),
            colour,
            name,
        })
        .collect();
    panel.bar(parts);
    let mut largest: Vec<(&str, Colour, f64)> = MEMORY_PARTS
        .iter()
        .zip(figures)
        .take(MEMORY_PARTS.len() - 1)
        .filter(|&(_, mib)| mib > 0.0)
        .map(|(&(_, title, colour), mib)| (title, colour, mib))
        .collect();
    largest.sort_by(|a, b| b.2.total_cmp(&a.2));
    for &(title, colour, mib) in largest.iter().take(MEMORY_ROWS) {
        marked(panel, (title, colour), value(&gigabytes(mib), VALUE, " GB"));
    }
    if let Some(clamps) = clamps {
        panel.row("CLAMPS KEPT", value(&format!("{clamps:.0}"), VALUE, " MB"));
    }
    if let Some(detail) = detail {
        panel.row("TEXTURE DETAIL", detail_value(detail));
    }
    if let Some(drops) = drops {
        panel.row(
            "LEVEL DROPS",
            value(
                &format!("{:.0}", drops.ahead),
                VALUE,
                &format!(" MADE AHEAD · {:.0} LEFT", drops.left),
            ),
        );
    }
    let spilled = if memory.spilled >= 1.0 {
        super::panel::CRIMSON
    } else {
        VALUE
    };
    panel.row(
        "SPILLED TO PC",
        value(&gigabytes(memory.spilled), spilled, " GB"),
    );
    panel.row(
        "PC BY DESIGN",
        value(
            &gigabytes(memory.pc_own),
            VALUE,
            &format!("/{} GB", gigabytes(memory.pc)),
        ),
    );
    panel.row("COPIES' LINE", of_gb(memory.card, memory.card_line));
}

/// Adds how the room is kept, as the lines told it, where told: the room's
/// sweeps a second with a sweep's milliseconds and the part that took
/// most, ember past [`SWEEP_LONG_MS`] a frame; and the kept heaps buffers
/// are cut from made and let go a second, ember while both come.
fn upkeep(panel: &mut Panel, sweep: Option<Sweep>, heaps: Option<KeptHeaps>) {
    if let Some(sweep) = sweep {
        let colour = if sweep.frame > SWEEP_LONG_MS {
            EMBER
        } else {
            VALUE
        };
        let mut right = value(
            &format!("{:.1}", sweep.sweeps),
            colour,
            &format!(" A SECOND · {:.1} MS", sweep.each),
        );
        if let Some(top) = sweep.top.filter(|_| sweep.each > 0.0) {
            right.push(span(&format!(" · {top}"), DIM));
        }
        panel.row("SWEEPS", right);
    }
    if let Some(heaps) = heaps {
        let colour = if heaps.made >= 1.0 && heaps.gone >= 1.0 {
            EMBER
        } else {
            VALUE
        };
        panel.row(
            "HEAPS MADE",
            value(
                &format!("{:.1}", heaps.made),
                colour,
                &format!(" A SECOND · {:.1} LET GO", heaps.gone),
            ),
        );
    }
}

/// Adds Ravana's own share of the PC's memory, each where told: the
/// streamed arena handed out against the pool's budget, crimson over it,
/// and the game's own budget after it, dim, where the pool was lowered;
/// the memory the streamed buffers' allotments hold against their buffers
/// whole;
/// Ravana's heap's blocks alive, what it holds committed where known, and
/// the shader containers and translations among them, dim; and the
/// process's working set with what of Ravana's heap, its kept heaps of the
/// PC's memory and the arena lies in it, where it was looked at.
fn pc_memory(panel: &mut Panel, told: &Told) {
    match (told.pool, told.ram) {
        (Some(pool), ram) => {
            let mut right = match ram {
                Some(ram) => of_gb(ram.arena, pool.budget),
                None => value(&gigabytes(pool.budget), VALUE, " GB"),
            };
            if pool.budget + 0.5 < pool.own {
                right.push(span(&format!(" · GAME {}", gigabytes(pool.own)), DIM));
            }
            panel.row("STREAM POOL", right);
        }
        (None, Some(ram)) => {
            panel.row("STREAM POOL", value(&gigabytes(ram.arena), VALUE, " GB"));
        }
        (None, None) => {}
    }
    if let Some(allotments) = told.allotments {
        panel.row(
            "ALLOTMENTS",
            value(
                &format!("{:.0}", allotments.held),
                VALUE,
                &format!("/{:.0} MB", allotments.whole),
            ),
        );
    }
    if let Some(ram) = told.ram {
        let mut right = value(&gigabytes(ram.alive), VALUE, " GB");
        if ram.committed > 0.0 {
            right.push(span(
                &format!(" · {} COMMITTED", gigabytes(ram.committed)),
                DIM,
            ));
        }
        right.push(span(&format!(" · SHADERS {:.0} MB", ram.shaders), DIM));
        panel.row("RAVANA HEAP", right);
        if ram.resident > 0.0 {
            let mut right = value(&gigabytes(ram.resident), VALUE, " GB");
            right.push(span(
                &format!(
                    " · HEAP {} · PC {} · ARENA {}",
                    gigabytes(ram.resident_heap),
                    gigabytes(ram.resident_pc),
                    gigabytes(ram.resident_arena)
                ),
                DIM,
            ));
            panel.row("RESIDENT", right);
        }
    }
}

/// The texture detail's value: every level the game chose while none is
/// taken off, else the levels down, quarters as hundredths, ember, and the
/// mebibytes their drop earned where it earned any, none for levels taken
/// off from the start.
fn detail_value(detail: Detail) -> Vec<Span> {
    if detail.below < 0.125 {
        return value("ALL", VALUE, " LEVELS");
    }
    let levels = if detail.below < 1.125 {
        "LEVEL"
    } else {
        "LEVELS"
    };
    let shown = if (detail.below - detail.below.round()).abs() < 0.125 {
        format!("{:.0}", detail.below)
    } else {
        format!("{:.2}", detail.below)
    };
    let mut right = value(&shown, EMBER, &format!(" {levels} DOWN"));
    if detail.earned >= 0.5 {
        right.push(span(&format!(" · {:.0} MB", detail.earned), DIM));
    }
    right
}

/// Adds the submission line: a bar of its thread's time by the kind of
/// job against the `frame`, its depth on average and at its most, its
/// thread's working time and the processor time it had meanwhile, the
/// time the game's threads waited for room,
/// ember when long, and, from `gaps` where told, the card's idle time
/// between flights with its longest gap, the two things that most freed
/// the line in it and the two standings its mixed parks most stood at,
/// as [`gaps`] adds them; then the share of the spans the questions asked
/// ahead covered with the time waited for their answers, `asked`, where
/// told. Then the lists queued per frame with the lead-ins among them and
/// the queue calls, from `queued`. Then
/// the lead-in staging time with its checks, and the checks' time in the
/// write-log check with the longest check, from `staging`.
fn line(
    panel: &mut Panel,
    line: &Line,
    frame: f64,
    (asked, queued, staging, idle): (Option<Asked>, Option<Queued>, Option<Staging>, Option<Gaps>),
) {
    panel.heading("SUBMISSION LINE");
    let named: f64 = line.kinds.iter().sum();
    let [runs, presents, maps, fences] = line.kinds;
    let figures = [
        runs,
        presents,
        maps,
        fences,
        (line.working - named).max(0.0),
    ];
    let scale = frame.max(line.working).max(named);
    let parts = LINE_KINDS
        .iter()
        .zip(figures)
        .filter(|&(_, ms)| ms > 0.0)
        .map(|(&(name, colour), ms)| Part {
            share: length(ms, scale),
            colour,
            name,
        })
        .collect();
    panel.bar(parts);
    panel.row(
        "LINE DEPTH",
        value(
            &format!("{:.1}", line.depth),
            VALUE,
            &format!(" / {}", line.deepest),
        ),
    );
    panel.row(
        "LINE THREAD",
        value(
            &format!("{:.1}", line.working),
            VALUE,
            &format!(" MS · {:.1} MS RUNNING", line.running),
        ),
    );
    let colour = if line.room > ROOM_LONG_MS {
        EMBER
    } else {
        VALUE
    };
    panel.row("WAITS FOR ROOM", milliseconds(line.room, colour));
    if let Some(idle) = idle {
        gaps(panel, &idle);
    }
    let covered = asked.and_then(|asked| Some((asked.covered_share()?, asked.waited)));
    let right = covered.map_or_else(dash, |(share, waited)| {
        value(
            &format!("{share:.0}%"),
            VALUE,
            &format!(" COVERED · {waited:.1} MS WAITED"),
        )
    });
    panel.row("ASKED AHEAD", right);
    let lists = queued.map_or_else(dash, |queued| {
        value(
            &super::status::thousands(count(queued.all)),
            VALUE,
            &format!(
                " · {} LEAD-INS · {} CALLS",
                count(queued.leads),
                count(queued.calls)
            ),
        )
    });
    panel.row("LISTS A FRAME", lists);
    let staged = staging.map_or_else(dash, |staging| {
        value(
            &format!("{:.1}", staging.ms),
            VALUE,
            &format!(" MS · {} CHECKS", count(staging.checks)),
        )
    });
    panel.row("LEAD-IN STAGING", staged);
    let checks = staging.map_or_else(dash, |staging| {
        value(
            &format!("{:.1}", staging.due_ms),
            VALUE,
            &format!(" MS DUE · LONGEST {:.1} MS", staging.longest),
        )
    });
    panel.row("STAGING CHECKS", checks);
}

/// Adds the submission line's gaps from `idle`: the card's idle time
/// between flights a frame with the longest gap, ember past
/// [`IDLE_LONG_MS`], and the two things that most freed the line within
/// the card's gaps, each with its milliseconds a frame. What the line's
/// mixed parks stood at is in the log only, as the panel has no room for
/// it beside the memory rows.
fn gaps(panel: &mut Panel, idle: &Gaps) {
    let colour = if idle.idle > IDLE_LONG_MS {
        EMBER
    } else {
        VALUE
    };
    panel.row(
        "GPU IDLE",
        value(
            &format!("{:.1}", idle.idle),
            colour,
            &format!(" MS · LONGEST {:.1}", idle.longest),
        ),
    );
    panel.row("IDLE ENDED", most(&Gaps::most(&idle.freed_card)));
}

/// The bins `named` with their milliseconds, joined, a dash for none.
fn most(named: &[(&'static str, f64)]) -> Vec<Span> {
    if named.is_empty() {
        return dash();
    }
    let mut spans = Vec::new();
    for (place, &(word, ms)) in named.iter().enumerate() {
        if place > 0 {
            spans.push(span(" · ", DIM));
        }
        spans.push(span(&format!("{} ", word.to_uppercase()), DIM));
        spans.push(span(&format!("{ms:.1}"), VALUE));
    }
    spans
}

/// Adds the host's two queues: a bar of their runs, the runs a frame on
/// each, and the waits a frame for the other queue with the reasons most
/// waited for.
fn queues(panel: &mut Panel, queues: &Queues) {
    panel.heading("ASYNC COMPUTE");
    let all = queues.main + queues.second;
    let parts = QUEUE_PARTS
        .iter()
        .zip([queues.main, queues.second])
        .filter(|&(_, runs)| runs > 0.0)
        .map(|(&(name, colour), runs)| Part {
            share: length(runs, all),
            colour,
            name,
        })
        .collect();
    panel.bar(parts);
    panel.row(
        "RUNS A FRAME",
        value(
            &format!("{:.0}", queues.main),
            VALUE,
            &format!(" MAIN · {:.0} SECOND", queues.second),
        ),
    );
    let mut reasons: Vec<(&str, f64)> = WHY_NAMES
        .iter()
        .copied()
        .zip(queues.waits)
        .filter(|&(_, waits)| waits > 0.0)
        .collect();
    reasons.sort_by(|a, b| b.1.total_cmp(&a.1));
    let named =
        reasons
            .iter()
            .take(WAIT_REASONS)
            .fold(String::new(), |mut named, (name, waits)| {
                let _ = write!(named, " · {name} {waits:.1}");
                named
            });
    panel.row(
        "WAITS A FRAME",
        value(&format!("{:.1}", queues.all_waits()), VALUE, &named),
    );
}

/// Adds what goes up to the card and comes back a frame, each its size and
/// its time, the fed heap's copies per frame after and before merging,
/// `fed`, where told, the texture views standing in for uploads to come a
/// frame, ember with any, with the held slots made again once their copies
/// were on the card, the missed slots a submission met, on average and at
/// most, ember once one met any, the blank streamed-texture slots counted
/// apart, and the slots the game gave to another streamed texture a frame
/// while one alike showed there, `standing`, where told; the game's
/// reading from disk, the card's waited-for time, and the sends set aside,
/// `sends`, where told: the sender's passes promised to submissions and
/// the milliseconds the submitting thread still spent on the buffer
/// objects' sweep and the promise.
fn traffic(
    panel: &mut Panel,
    second: &Second,
    read: Option<f64>,
    (sends, standing, fed): (Option<Sends>, Option<Standing>, Option<Fed>),
) {
    panel.heading("TRAFFIC");
    panel.row(
        "MEMORY SENT UP",
        traffic_value(second.copies.1, second.copies.0),
    );
    let right = fed.map_or_else(dash, |fed| {
        value(
            &super::status::thousands(count(fed.sent)),
            VALUE,
            &format!(
                " A FRAME FROM {}",
                super::status::thousands(count(fed.taken))
            ),
        )
    });
    panel.row("FED COPIES", right);
    panel.row(
        "TEXTURE UPLOADS",
        traffic_value(second.textures.1, second.textures.0),
    );
    let right = standing.map_or_else(dash, |standing| {
        let colour = if standing.shown >= STANDING_SHOWN {
            EMBER
        } else {
            VALUE
        };
        value(
            &format!("{:.1}", standing.shown),
            colour,
            &format!(" A FRAME · {:.1} MADE AGAIN", standing.made_again),
        )
    });
    panel.row("STANDING IN", right);
    let blank = standing.map_or_else(dash, |standing| {
        let colour = if standing.blank_most >= 1.0 {
            EMBER
        } else {
            VALUE
        };
        value(
            &format!("{:.1}", standing.blank),
            colour,
            &format!(" A SUBMISSION · {:.0} MOST", standing.blank_most),
        )
    });
    panel.row("LEFT BLANK", blank);
    let tokens = standing.map_or_else(dash, |standing| {
        value(
            &format!("{:.1}", standing.blank_tokens),
            VALUE,
            " A SUBMISSION",
        )
    });
    panel.row("BLANK TOKENS", tokens);
    let others = standing.map_or_else(dash, |standing| {
        value(&format!("{:.1}", standing.others), VALUE, " A FRAME")
    });
    panel.row("OTHER TEXTURES", others);
    panel.row("BROUGHT BACK", traffic_value(second.back.1, second.back.0));
    if let Some(read) = read {
        panel.row(
            "READ FROM DISK",
            value(&format!("{read:.0}"), VALUE, " MB/S"),
        );
    }
    panel.row("CARD WAITED", milliseconds(second.card, VALUE));
    let right = sends.map_or_else(dash, |sends| {
        value(
            &format!("{:.1}", sends.promised.unwrap_or(0.0)),
            VALUE,
            &format!(" PASSES · {:.1} MS SWEEP", sends.objects + sends.feed),
        )
    });
    panel.row("SENDS ASIDE", right);
}

/// Adds what held a frame: uploads, signals and pipelines, ember when long,
/// with the `workers` a hold of the title added while any run; and the
/// slots kept on their old pictures while their new copies wait, `holds`,
/// where told.
fn held(panel: &mut Panel, second: &Second, workers: usize, holds: Option<Holds>) {
    panel.heading("HELD");
    let (uploads, signals, pipelines) = second.held;
    for (title, ms) in [
        ("UPLOADS", uploads),
        ("SIGNALS", signals),
        ("PIPELINES", pipelines),
    ] {
        let colour = if ms > HELD_LONG_MS { EMBER } else { VALUE };
        let mut right = milliseconds(ms, colour);
        if title == "PIPELINES" && workers > 0 {
            right.push(span(&format!(" · {workers} WORKERS"), DIM));
        }
        panel.row(title, right);
    }
    let right = holds.map_or_else(dash, |holds| {
        value(&count(holds.held).to_string(), VALUE, " SLOTS")
    });
    panel.row("OLD PICTURES", right);
}

/// Adds the draws a frame, those dropped, ember with any, with how many
/// of those had their pipeline being made, the indirect executions, the
/// state sets of the binds and fixed-function calls a frame with the share
/// left unsent as the list held them already, `states`, while told, the
/// staged views found and made a frame, with those ended, ended idle and
/// ended as the memory table's answers moved, `staged`, while told, and the
/// scratch slots' takes refused in the last minute, ember with any, with
/// those that waited, `scratch`, where told.
fn draws(
    panel: &mut Panel,
    second: &Second,
    (states, staged, scratch): (Option<States>, Option<Staged>, Option<Scratch>),
) {
    panel.heading("DRAWS");
    let (draws, left_out, being_made, indirect) = second.draws;
    panel.row(
        "DRAWS A FRAME",
        value(&super::status::thousands(count(draws)), VALUE, ""),
    );
    let left_out = count(left_out);
    let colour = if left_out == 0 { VALUE } else { EMBER };
    panel.row(
        "DROPPED A FRAME",
        value(
            &left_out.to_string(),
            colour,
            &format!(" · {} BEING MADE", count(being_made)),
        ),
    );
    panel.row("INDIRECT", value(&count(indirect).to_string(), VALUE, ""));
    if let Some(states) = states {
        panel.row(
            "STATE SETS",
            value(
                &super::status::thousands(count(states.sets)),
                VALUE,
                &format!(" · {:.0}% UNSENT", states.unsent_share().unwrap_or(0.0)),
            ),
        );
    }
    if let Some(staged) = staged {
        panel.row(
            "STAGED VIEWS",
            value(
                &super::status::thousands(count(staged.found)),
                VALUE,
                &format!(" FOUND · {} MADE", count(staged.made)),
            ),
        );
        panel.row(
            "STAGED ENDED",
            value(
                &count(staged.ended).to_string(),
                VALUE,
                &format!(
                    " · {} IDLE · {} MOVED",
                    count(staged.idle),
                    count(staged.moved)
                ),
            ),
        );
    }
    let right = scratch.map_or_else(dash, |scratch| {
        let refused = count(scratch.refused);
        let colour = if refused == 0 { VALUE } else { EMBER };
        value(
            &refused.to_string(),
            colour,
            &format!(" A MINUTE · {} WAITED", count(scratch.waited)),
        )
    });
    panel.row("SCRATCH REFUSED", right);
}

/// Adds the work off the line, as the lines that count it told it, a dash
/// for each not told: the write watch's kernel calls outside the
/// submissions' queries, milliseconds a frame with the caller whose calls
/// took most; the heap buffer passes' milliseconds a frame with the slots
/// they looked at, and the memory table's moves over all memory a second,
/// after each of which a pass by events looks at a sixteenth; the write
/// locks' closes on buffer objects handed to helpers a frame with the
/// milliseconds the game's threads and the submissions took or waited for
/// them; the read-back objects' landings a
/// frame and their
/// milliseconds, and the closes of locks on them the game's threads judged
/// a frame with theirs; the relay's milliseconds a frame landing flights with the
/// lag to their signals; the line's milliseconds a frame waiting while
/// the flights held as many lists as it lets fly; and those it waited for
/// them to land for the sweep, with the objects let go and not dropped
/// yet. Milliseconds over [`OFF_LONG_MS`] are ember. Last come the audio
/// workers' busy milliseconds a second and the DSP blocks they completed
/// late, ember with any, when reported.
fn off_line(panel: &mut Panel, told: &Told) {
    panel.heading("OFF THE LINE");
    let tone = |ms: f64| if ms > OFF_LONG_MS { EMBER } else { VALUE };
    let watch = told.watch.map_or_else(dash, |watch| {
        let mut right = milliseconds(watch.ms, tone(watch.ms));
        if let Some(top) = watch.top.filter(|_| watch.ms > 0.0) {
            right.push(span(&format!(" · {top}"), DIM));
        }
        right
    });
    panel.row("WRITE WATCH", watch);
    let passes = told.passes.map_or_else(dash, |passes| {
        let mut right = milliseconds(passes.ms, tone(passes.ms));
        right.push(span(
            &format!(" · {} SLOTS", super::status::thousands(count(passes.slots))),
            DIM,
        ));
        right
    });
    panel.row("BUFFER PASS", passes);
    let everywhere = told.passes.map_or_else(dash, |passes| {
        value(&format!("{:.1}", passes.everywhere), VALUE, " A SECOND")
    });
    panel.row("MOVES EVERYWHERE", everywhere);
    let aside = told.closes.map_or_else(dash, |closes| {
        let mut right = value(&format!("{:.1}", closes.aside), VALUE, " · GAME ");
        right.push(span(
            &format!("{:.1}", closes.game_ms),
            tone(closes.game_ms),
        ));
        right.push(span(&format!(" · LINE {:.1} MS", closes.line_ms), DIM));
        right
    });
    panel.row("CLOSES ASIDE", aside);
    let landings = told.landings.map_or_else(dash, |landings| {
        value(
            &format!("{:.1}", landings.count),
            VALUE,
            &format!(" A FRAME · {:.1} MS", landings.ms),
        )
    });
    panel.row("READ-BACKS", landings);
    let closes = told.landings.map_or_else(dash, |landings| {
        value(
            &format!("{:.1}", landings.closes),
            tone(landings.close_ms),
            &format!(" A FRAME · {:.1} MS", landings.close_ms),
        )
    });
    panel.row("READ-BACK CLOSES", closes);
    let relay = told.relay.map_or_else(dash, |relay| {
        let mut right = milliseconds(relay.landing, tone(relay.landing));
        right.push(span(&format!(" · LAG {:.1} MS", relay.lag), DIM));
        right
    });
    panel.row("RELAY LANDING", relay);
    let crowded = told.relay.map_or_else(dash, |relay| {
        milliseconds(relay.crowded, tone(relay.crowded))
    });
    panel.row("CROWDED WAITS", crowded);
    let sweep = told.relay.map_or_else(dash, |relay| {
        let mut right = milliseconds(relay.sweep, tone(relay.sweep));
        right.push(span(
            &format!(
                " · {} TO FREE",
                super::status::thousands(count(relay.to_free))
            ),
            DIM,
        ));
        right
    });
    panel.row("SWEEP WAITS", sweep);
    if let Some(audio) = told.audio {
        let colour = if audio.late >= 1.0 { EMBER } else { VALUE };
        panel.row(
            "AUDIO WORKERS",
            value(
                &format!("{:.1}", audio.ms),
                colour,
                &format!(" MS A SECOND · {} LATE", count(audio.late)),
            ),
        );
    }
}

/// Adds the title's ray-tracing structures built on the host: the most
/// structure work found in the air before a submission with the time
/// waited for room, `pacing`, where told; the card's measured time over the
/// estimate as learnt; the chunks measured past 100 ms, ember with any,
/// with those past 250 ms and the addresses quarantined; and the instances
/// that named a bottom level not built yet.
fn rays(panel: &mut Panel, rays: &Rays, pacing: Option<Pacing>) {
    panel.heading("RT STRUCTURES");
    if let Some(pacing) = pacing {
        panel.row(
            "MOST IN THE AIR",
            value(
                &format!("{:.1}", pacing.in_air),
                VALUE,
                &format!(" MS · {:.1} MS WAITED", pacing.waited),
            ),
        );
    }
    panel.row(
        "MEASURED COST",
        value(&format!("{:.2}", rays.learnt), VALUE, "X ESTIMATED"),
    );
    let colour = if rays.slow == 0 { VALUE } else { EMBER };
    panel.row(
        "SLOW CHUNKS",
        value(
            &rays.slow.to_string(),
            colour,
            &format!(
                " · {} OVER 250 MS · {} QUARANTINED",
                rays.stuck, rays.quarantined
            ),
        ),
    );
    panel.row(
        "NAMED BEFORE BUILT",
        value(&super::status::thousands(rays.unbuilt), VALUE, ""),
    );
}

/// The extended panel of `figures`, beside the full panel showing the rows
/// labelled `beside`, which it leaves out; none under the counter alone.
pub(super) fn panel(figures: &Figures, beside: &[String]) -> Panel {
    let mut panel = Panel::new(COLUMNS);
    let Some(second) = figures.second else {
        panel.note("WAITING FOR THE FIRST SECOND", LABEL);
        panel.foot();
        return panel;
    };
    split(&mut panel, &second, figures, beside);
    panel.rank(RANKS[1]);
    card(&mut panel, figures.card_state, figures.reflex);
    let told = &figures.told;
    if let Some(memory_told) = figures.memory {
        panel.rank(RANKS[0]);
        memory(
            &mut panel,
            &memory_told,
            figures.video,
            (told.clamps, told.detail, told.drops),
        );
        upkeep(&mut panel, told.sweep, told.heaps);
        pc_memory(&mut panel, told);
    }
    if let Some(submission) = figures.line {
        panel.rank(RANKS[2]);
        let frame = figures.frame.unwrap_or(second.frame);
        line(
            &mut panel,
            &submission,
            frame,
            (told.asked, told.queued, told.staging, told.gaps),
        );
    }
    if told.watch.is_some()
        || told.passes.is_some()
        || told.closes.is_some()
        || told.landings.is_some()
        || told.relay.is_some()
        || told.audio.is_some()
    {
        panel.rank(RANKS[7]);
        off_line(&mut panel, told);
    }
    if let Some(two) = told.queues {
        panel.rank(RANKS[4]);
        queues(&mut panel, &two);
    }
    panel.rank(RANKS[6]);
    traffic(
        &mut panel,
        &second,
        figures.read,
        (told.sends, told.standing, told.fed),
    );
    panel.rank(RANKS[3]);
    held(&mut panel, &second, told.workers, told.holds);
    panel.rank(RANKS[5]);
    draws(
        &mut panel,
        &second,
        (told.states, told.staged, told.scratch),
    );
    if let Some(title) = told.barriers {
        panel.rank(BARRIERS_RANK);
        barriers(&mut panel, &title);
    }
    if let Some(structures) = told.rays {
        panel.rank(RANKS[8]);
        rays(&mut panel, &structures, told.pacing);
    }
    if !beside.iter().any(|shown| shown == "MONITOR") {
        panel.rank(PICTURE_RANK);
        panel.heading("PICTURE");
        super::screen::rows(&mut panel, figures.screen.as_ref(), figures.output);
    }
    panel.rank(0);
    panel.foot();
    if beside.is_empty() {
        panel
    } else {
        panel.without_rows(beside)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        COLUMNS, Figures, KeptHeaps, Line, PART_NAMES, PARTS, Second, Sweep, length, panel,
    };
    use crate::output::overlay::figures::{Lists, Memory};
    use crate::output::overlay::panel::{
        CRIMSON, DIM, EMBER, GOLD, LABEL, Line as Row, MAROON, Panel, SAND, Span, VALUE, label_of,
    };
    use crate::output::overlay::scenes;
    use crate::output::overlay::told::{AudioWork, Console, Told};
    use crate::video::VideoMemory;

    /// The text of `spans`, joined.
    fn joined(spans: &[Span]) -> String {
        spans.iter().map(|span| span.text.as_str()).collect()
    }

    /// The right side of `panel`'s row whose left reads `title`.
    fn right_of<'a>(panel: &'a Panel, title: &str) -> &'a [Span] {
        panel
            .lines
            .iter()
            .find_map(|line| match line {
                Row::Text { left, right, .. } if joined(left).ends_with(title) => {
                    Some(right.as_slice())
                }
                _ => None,
            })
            .unwrap()
    }

    /// Whether `panel` has a row whose left reads `title`.
    fn rows_named(panel: &Panel, title: &str) -> bool {
        panel
            .lines
            .iter()
            .any(|line| matches!(line, Row::Text { left, .. } if joined(left).ends_with(title)))
    }

    /// A frame of 40 ms, 30 of them preparing: watch asks 12, flight waits
    /// 9, refreshes 6, 3 in none, fills 0.5, the rest under a tenth of a
    /// millisecond.
    fn second() -> Second {
        let mut parts = [0.0; PART_NAMES.len()];
        parts[1] = 12.0;
        parts[11] = 9.0;
        parts[2] = 6.0;
        parts[PARTS] = 3.0;
        parts[4] = 0.5;
        Second {
            frame: 40.0,
            preparing: 30.0,
            parts,
            copies: (2.5, 1.2),
            textures: (0.8, 4.0),
            card: 18.0,
            back: (0.3, 0.1),
            draws: (3_400.0, 12.0, 3.0, 40.0),
            held: (0.2, 2.0, 0.0),
        }
    }

    /// Where memory goes: 4 GiB of blocks with 1 free, 1 of Ravana's
    /// buffers, a quarter made apart, 6.5 GiB of copies against a line of
    /// 6, half a GiB spilled, and 2 in the PC's memory, 1.5 of it Ravana's.
    fn memory() -> Memory {
        Memory {
            card: 6_656.0,
            card_line: 6_144.0,
            pc: 2_048.0,
            pc_line: 11_264.0,
            blocks: 4_096.0,
            blocks_free: 1_024.0,
            apart: 256.0,
            buffers: 1_024.0,
            spilled: 512.0,
            pc_own: 1_536.0,
            resting: 0.0,
        }
    }

    /// The figures of a busy second with every part told.
    fn figures() -> Figures {
        Figures {
            second: Some(second()),
            line: Some(Line {
                depth: 1.4,
                deepest: 3,
                working: 6.5,
                running: 5.9,
                room: 0.0,
                kinds: [4.1, 1.2, 0.3, 0.1],
            }),
            read: Some(120.0),
            lists: Some(Lists {
                applied: 560.0,
                applying: 252.0,
                threads: 8.0,
            }),
            memory: Some(memory()),
            video: Some(VideoMemory {
                budget: 7 << 30,
                used: 7_500 << 20,
                shared_budget: 0,
                shared_used: 0,
            }),
            busy: Some(50.0),
            frame: None,
            told: Told::default(),
            screen: None,
            output: None,
            card_state: None,
            reflex: None,
        }
    }

    /// The figures of [`figures`] with every line beside the meter's told,
    /// as the scenes tell them.
    fn told_figures() -> Figures {
        Figures {
            told: scenes::told(),
            ..figures()
        }
    }

    /// The titles of `panel`'s sections, top down.
    fn titles(panel: &Panel) -> Vec<String> {
        panel
            .lines
            .iter()
            .filter_map(|line| match line {
                Row::Heading(title) => Some(title.clone()),
                _ => None,
            })
            .collect()
    }

    /// The names of the parts of the bar right under the section titled
    /// `title` in `panel`.
    fn bar_under(panel: &Panel, title: &str) -> Vec<&'static str> {
        let at = panel
            .lines
            .iter()
            .position(|line| matches!(line, Row::Heading(heading) if heading == title))
            .unwrap();
        let Row::Bar(parts) = &panel.lines[at + 1] else {
            panic!("a bar under {title}");
        };
        parts.iter().map(|part| part.name).collect()
    }

    /// The rows of `panel` from `from` to before `to`, their left and right
    /// joined.
    fn rows(panel: &Panel, from: usize, to: usize) -> Vec<(String, String)> {
        panel.lines[from..to]
            .iter()
            .map(|line| match line {
                Row::Text { left, right, .. } => (joined(left), joined(right)),
                _ => (String::from("?"), String::new()),
            })
            .collect()
    }

    /// Before the meter's first second the panel says it waits; then the
    /// frame's split: the frame and its preparing, a bar of the parts
    /// against the frame, a row for each of the three longest parts, marked
    /// in its colour, the rest in one, a list thread's time, the eight
    /// threads' shared among them, with a call's cost, and the card's busy
    /// time; every other section under its title.
    #[test]
    fn lays_out_the_extended_panel() {
        let waiting = panel(&Figures::default(), &[]);
        let Row::Text { left, .. } = &waiting.lines[0] else {
            panic!("a row");
        };
        assert_eq!(
            (joined(left), left[0].colour),
            (String::from("WAITING FOR THE FIRST SECOND"), LABEL)
        );
        let panel = panel(&figures(), &[]);
        assert_eq!(panel.columns, COLUMNS);
        assert_eq!(joined(right_of(&panel, "FRAME TIME")), "40.0 MS");
        assert_eq!(joined(right_of(&panel, "PREPARING")), "30.0 MS");
        let Row::Bar(parts) = &panel.lines[2] else {
            panic!("a bar");
        };
        let names: Vec<&str> = parts.iter().map(|part| part.name).collect();
        assert_eq!(names, ["WATCH", "REFRESH", "FILLS", "FLIGHTS", "OTHER"]);
        assert_eq!(parts[0].share, 19_661);
        assert_eq!(
            rows(&panel, 3, 9),
            [
                (String::from("● WATCH ASKS"), String::from("12.0 MS")),
                (String::from("● WAITS FOR GPU"), String::from("9.0 MS")),
                (String::from("● REFRESHES"), String::from("6.0 MS")),
                (String::from("● 2 MORE"), String::from("3.5 MS")),
                (
                    String::from("A LIST THREAD"),
                    String::from("31.5 MS · 0.45 A CALL")
                ),
                (String::from("GPU BUSY"), String::from("20.0 MS")),
            ]
        );
        let Row::Text { left, .. } = &panel.lines[3] else {
            panic!("a row");
        };
        assert_eq!((left[0].colour, left[1].colour), (GOLD, LABEL));
        let titles: Vec<&str> = panel
            .lines
            .iter()
            .filter_map(|line| match line {
                Row::Heading(title) => Some(title.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(
            titles,
            [
                "GPU",
                "WHERE MEMORY GOES",
                "SUBMISSION LINE",
                "TRAFFIC",
                "HELD",
                "DRAWS",
                "PICTURE"
            ]
        );
        assert_eq!(joined(right_of(&panel, "LINE DEPTH")), "1.4 / 3");
        assert_eq!(
            joined(right_of(&panel, "TEXTURE UPLOADS")),
            "4.0 MB · 0.8 MS"
        );
        assert_eq!(joined(right_of(&panel, "READ FROM DISK")), "120 MB/S");
        assert_eq!(right_of(&panel, "SIGNALS")[0].colour, EMBER);
        assert_eq!(right_of(&panel, "UPLOADS")[0].colour, VALUE);
        assert_eq!(joined(right_of(&panel, "DRAWS A FRAME")), "3,400");
        assert_eq!(right_of(&panel, "DROPPED A FRAME")[0].colour, EMBER);
        assert_eq!(
            joined(right_of(&panel, "DROPPED A FRAME")),
            "12 · 3 BEING MADE"
        );
        let mut calm = figures();
        calm.second = Some(Second {
            draws: (3_400.0, 0.0, 0.0, 40.0),
            ..second()
        });
        calm.line = None;
        calm.memory = None;
        calm.lists = None;
        calm.busy = None;
        let calm = super::panel(&calm, &[]);
        assert_eq!(right_of(&calm, "DROPPED A FRAME")[0].colour, VALUE);
        assert!(calm.lines.iter().all(|line| !matches!(
            line,
            Row::Heading(title) if title == "SUBMISSION LINE" || title == "WHERE MEMORY GOES"
        )));
        assert!(calm.lines.iter().all(|line| !matches!(
            line,
            Row::Text { left, .. } if joined(left) == "A LIST THREAD" || joined(left) == "GPU BUSY"
        )));
    }

    /// Before the lines beside the meter's told anything, their rows read a
    /// dim dash, the clamps' buffers, the staged views and the level drops
    /// have no row and neither the two queues nor the ray tracing have a
    /// section.
    #[test]
    fn untold_figures_read_as_dashes() {
        let panel = panel(&figures(), &[]);
        for untold in [
            "ASKED AHEAD",
            "FED COPIES",
            "SENDS ASIDE",
            "STANDING IN",
            "LEFT BLANK",
            "BLANK TOKENS",
            "OTHER TEXTURES",
            "OLD PICTURES",
            "SCRATCH REFUSED",
        ] {
            assert_eq!(
                (
                    joined(right_of(&panel, untold)),
                    right_of(&panel, untold)[0].colour
                ),
                (String::from("-"), DIM),
                "{untold}"
            );
        }
        assert!(panel.lines.iter().all(|line| !matches!(
            line,
            Row::Text { left, .. } if joined(left) == "CLAMPS KEPT"
                || joined(left) == "STAGED VIEWS"
                || joined(left) == "STAGED ENDED"
                || joined(left) == "LEVEL DROPS"
        )));
        let titles = titles(&panel);
        assert!(
            !titles
                .iter()
                .any(|title| title == "ASYNC COMPUTE" || title == "RT STRUCTURES")
        );
    }

    /// Where memory goes is a bar of textures, the room in their blocks,
    /// Ravana's buffers, what was made apart and the rest of the card's use
    /// on a scale of the use where it is over the budget, nothing left of
    /// it; the two largest in rows of their own, the spill crimson, Ravana's
    /// own memory in the PC's against that memory's use, and the copies
    /// against their line crimson over it.
    #[test]
    fn tells_where_memory_goes() {
        let panel = panel(&figures(), &[]);
        let at = panel
            .lines
            .iter()
            .position(|line| matches!(line, Row::Heading(title) if title == "WHERE MEMORY GOES"))
            .unwrap();
        let Row::Bar(parts) = &panel.lines[at + 1] else {
            panic!("a bar");
        };
        let names: Vec<&str> = parts.iter().map(|part| part.name).collect();
        assert_eq!(names, ["TEX", "ROOM", "BUFS", "APART", "REST"]);
        let total: u32 = parts.iter().map(|part| u32::from(part.share)).sum();
        assert!((65_530..=65_540).contains(&total), "{total}");
        assert_eq!(
            rows(&panel, at + 2, at + 7),
            [
                (String::from("● TEXTURES IN BLOCKS"), String::from("3.0 GB")),
                (String::from("● THE REST"), String::from("2.1 GB")),
                (String::from("SPILLED TO PC"), String::from("0.5 GB")),
                (String::from("PC BY DESIGN"), String::from("1.5/2.0 GB")),
                (String::from("COPIES' LINE"), String::from("6.5/6.0 GB")),
            ]
        );
        assert_eq!(right_of(&panel, "SPILLED TO PC")[0].colour, CRIMSON);
        assert_eq!(right_of(&panel, "PC BY DESIGN")[0].colour, VALUE);
        assert_eq!(right_of(&panel, "COPIES' LINE")[0].colour, CRIMSON);
    }

    /// The groups go in their order when the panel must be shorter: the
    /// picture first, then the barriers, the ray tracing, the work off the
    /// line, the traffic, the draws, the two queues, what held a frame, the
    /// line, the card's clocks and the memory, never the frame's split nor
    /// Ravana's name.
    #[test]
    fn ranks_its_groups() {
        let panel = panel(&told_figures(), &[]);
        let all = [
            "GPU",
            "WHERE MEMORY GOES",
            "SUBMISSION LINE",
            "OFF THE LINE",
            "ASYNC COMPUTE",
            "TRAFFIC",
            "HELD",
            "DRAWS",
            "BARRIERS",
            "RT STRUCTURES",
            "PICTURE",
        ];
        assert_eq!(titles(&panel), all);
        assert_eq!(panel.least_useful(), 11);
        assert_eq!(titles(&panel.without(11)), all[..10]);
        assert_eq!(
            titles(&panel.without(10)),
            [&all[..8], &all[9..10]].concat()
        );
        assert_eq!(titles(&panel.without(9)), all[..8]);
        assert_eq!(
            titles(&panel.without(8)),
            [
                "GPU",
                "WHERE MEMORY GOES",
                "SUBMISSION LINE",
                "ASYNC COMPUTE",
                "TRAFFIC",
                "HELD",
                "DRAWS"
            ]
        );
        assert_eq!(
            titles(&panel.without(6)),
            [
                "GPU",
                "WHERE MEMORY GOES",
                "SUBMISSION LINE",
                "ASYNC COMPUTE",
                "HELD"
            ]
        );
        assert_eq!(
            titles(&panel.without(4)),
            ["GPU", "WHERE MEMORY GOES", "SUBMISSION LINE"]
        );
        assert_eq!(titles(&panel.without(3)), ["GPU", "WHERE MEMORY GOES"]);
        assert_eq!(titles(&panel.without(2)), ["WHERE MEMORY GOES"]);
        let shortest = panel.without(1);
        assert_eq!(titles(&shortest), Vec::<String>::new());
        assert!(matches!(
            shortest.lines.last(),
            Some(Row::Foot { left, .. }) if joined(left) == ravana_core::panel::BRAND
        ));
        assert_eq!(joined(right_of(&shortest, "FRAME TIME")), "40.0 MS");
    }

    /// The barrier group shows the title's calls with the PC calls
    /// recorded, each kind, merged and dropped, the held barriers that met
    /// a state call with the calls merged across one, the GPU time at
    /// barriers when stamped, the textures moved with those late and
    /// joined, and Ravana's barriers for records run as made with those
    /// right behind the title's; a dash for each not told.
    #[test]
    fn shows_the_title_s_barriers() {
        let shown = panel(&told_figures(), &[]);
        let read = |title: &str| joined(right_of(&shown, title));
        assert_eq!(read("TITLE CALLS"), "655 A FRAME · 512 RECORDED");
        assert_eq!(read("UAV WAITS"), "410");
        assert_eq!(read("TRANSITIONS"), "61");
        assert_eq!(read("FULL"), "23 · 0 ALIASING");
        assert_eq!(read("MERGED"), "130 · 140 DROPPED");
        assert_eq!(read("STATE IN BETWEEN"), "37 · 21 MERGED ACROSS");
        assert_eq!(read("GPU AT BARRIERS"), "1.98 MS · 0.31 BEFORE WORK");
        assert_eq!(read("MOVES"), "212 · 38 LATE · 120 JOINED");
        assert_eq!(read("MADE BARRIERS"), "47 · 41 BEHIND");
        let mut unstamped = told_figures();
        if let Some(title) = unstamped.told.barriers.as_mut() {
            title.gpu = None;
            title.moves = None;
            title.made = None;
        }
        let unstamped = panel(&unstamped, &[]);
        for title in ["GPU AT BARRIERS", "MOVES", "MADE BARRIERS"] {
            assert_eq!(joined(right_of(&unstamped, title)), "-", "{title}");
        }
        assert!(!titles(&panel(&figures(), &[])).contains(&String::from("BARRIERS")));
    }

    /// FED COPIES shows the copies uploaded per frame after merging, then
    /// the copies taken before merging.
    #[test]
    fn shows_the_fed_heaps_copies() {
        let panel = panel(&told_figures(), &[]);
        assert_eq!(
            joined(right_of(&panel, "FED COPIES")),
            "1,903 A FRAME FROM 9,858"
        );
        assert_eq!(right_of(&panel, "FED COPIES")[0].colour, VALUE);
    }

    /// The card's clocks, heat and power read as its driver told them: the
    /// graphics clock with the memory clock and the performance state dim
    /// after it, the state left out where the driver gives none, NVIDIA
    /// Reflex's mode with its mean sleep dim after it, the mode alone with
    /// no sleep, the degrees, the watts drawn of the limit with the percent
    /// busy, the power alone where neither is told, and what holds
    /// the clocks down named in ember, NONE where nothing does; each row a
    /// dash where the driver told nothing, as on cards not NVIDIA's, which
    /// have no Reflex row.
    #[test]
    fn shows_the_card_clocks_heat_and_power() {
        let held = Figures {
            card_state: Some(scenes::card_state()),
            reflex: Some(scenes::reflex()),
            ..figures()
        };
        let shown = panel(&held, &[]);
        let read = |title: &str| {
            (
                joined(right_of(&shown, title)),
                right_of(&shown, title)[0].colour,
            )
        };
        assert_eq!(
            read("CLOCK"),
            (String::from("2130 MHZ · 12001 MHZ MEM · P0"), VALUE)
        );
        assert_eq!(right_of(&shown, "CLOCK")[1].colour, DIM);
        assert_eq!(
            read("REFLEX"),
            (String::from("ON + BOOST · 0.4 MS SLEEP"), VALUE)
        );
        assert_eq!(right_of(&shown, "REFLEX")[1].colour, DIM);
        assert_eq!(read("TEMP"), (String::from("87 C"), VALUE));
        assert_eq!(
            read("POWER"),
            (String::from("115 W OF 115 W · 97% BUSY"), VALUE)
        );
        assert_eq!(
            read("THROTTLED BY"),
            (String::from("POWER, HEAT, SLOWDOWN"), EMBER)
        );
        let mut cool = scenes::card_state();
        cool.reasons = Some(ravana_sys::nvml::Reasons(0x1));
        cool.limit_milliwatts = None;
        cool.performance_state = None;
        cool.busy = None;
        let cool = panel(
            &Figures {
                card_state: Some(cool),
                ..figures()
            },
            &[],
        );
        assert_eq!(joined(right_of(&cool, "THROTTLED BY")), "NONE");
        assert_eq!(right_of(&cool, "THROTTLED BY")[0].colour, VALUE);
        assert_eq!(joined(right_of(&cool, "POWER")), "115 W");
        assert_eq!(joined(right_of(&cool, "CLOCK")), "2130 MHZ · 12001 MHZ MEM");
        let boost = panel(
            &Figures {
                reflex: Some(crate::reflex::Shown {
                    standing: crate::reflex::Standing::Boost,
                    sleep_ms: None,
                }),
                ..figures()
            },
            &[],
        );
        assert_eq!(joined(right_of(&boost, "REFLEX")), "BOOST");
        let blank = panel(&figures(), &[]);
        assert!(!rows_named(&blank, "REFLEX"));
        for title in ["CLOCK", "TEMP", "POWER", "THROTTLED BY"] {
            assert_eq!(
                (
                    joined(right_of(&blank, title)),
                    right_of(&blank, title)[0].colour
                ),
                (String::from("-"), DIM),
                "{title}"
            );
        }
    }

    /// How the room is kept as its lines told it, under where memory goes:
    /// the sweeps a second with a sweep's milliseconds and the part that
    /// took most, ember past two milliseconds a frame, and the kept heaps
    /// made and let go a second, ember while both come; neither row while
    /// not told.
    #[test]
    fn shows_how_the_room_is_kept() {
        let told = panel(&told_figures(), &[]);
        assert_eq!(
            joined(right_of(&told, "SWEEPS")),
            "2.0 A SECOND · 9.8 MS · LINES"
        );
        assert_eq!(right_of(&told, "SWEEPS")[0].colour, VALUE);
        assert_eq!(
            joined(right_of(&told, "HEAPS MADE")),
            "0.2 A SECOND · 0.0 LET GO"
        );
        assert_eq!(right_of(&told, "HEAPS MADE")[0].colour, VALUE);
        let mut busy = told_figures();
        busy.told.sweep = Some(Sweep {
            sweeps: 4.0,
            each: 19.8,
            frame: 6.2,
            top: Some("COPIES"),
        });
        busy.told.heaps = Some(KeptHeaps {
            made: 5.8,
            gone: 5.8,
        });
        let busy = panel(&busy, &[]);
        assert_eq!(
            joined(right_of(&busy, "SWEEPS")),
            "4.0 A SECOND · 19.8 MS · COPIES"
        );
        assert_eq!(right_of(&busy, "SWEEPS")[0].colour, EMBER);
        assert_eq!(right_of(&busy, "HEAPS MADE")[0].colour, EMBER);
        let quiet = rows_titled(&panel(&figures(), &[]));
        assert!(
            !quiet
                .iter()
                .any(|title| title == "SWEEPS" || title == "HEAPS MADE")
        );
    }

    /// The console faults row shows faults per frame and handler time. It
    /// follows the list thread row, turns ember above half a millisecond,
    /// and is absent when nothing is reported.
    #[test]
    fn shows_the_console_faults() {
        let mut told = figures();
        told.told.console = Some(Console {
            faults: 4.2,
            ms: 0.03,
        });
        let shown = panel(&told, &[]);
        assert_eq!(
            joined(right_of(&shown, "CONSOLE FAULTS")),
            "4.2 A FRAME · 0.03 MS"
        );
        assert_eq!(right_of(&shown, "CONSOLE FAULTS")[0].colour, VALUE);
        let titles = rows_titled(&shown);
        let at = |title: &str| titles.iter().position(|each| each == title);
        assert!(at("A LIST THREAD") < at("CONSOLE FAULTS"));
        told.told.console = Some(Console {
            faults: 980.0,
            ms: 1.6,
        });
        let busy = panel(&told, &[]);
        assert_eq!(right_of(&busy, "CONSOLE FAULTS")[0].colour, EMBER);
        assert!(
            !rows_titled(&panel(&figures(), &[]))
                .iter()
                .any(|title| title == "CONSOLE FAULTS")
        );
    }

    /// The state sets a frame with the share left unsent as the list held
    /// them, under the indirect executions, while told.
    #[test]
    fn shows_the_state_sets() {
        let told = panel(&told_figures(), &[]);
        assert_eq!(joined(right_of(&told, "STATE SETS")), "31,402 · 58% UNSENT");
        let quiet = rows_titled(&panel(&figures(), &[]));
        assert!(!quiet.iter().any(|title| title == "STATE SETS"));
    }

    /// The left sides of `panel`'s rows.
    fn rows_titled(panel: &Panel) -> Vec<String> {
        panel
            .lines
            .iter()
            .filter_map(|line| match line {
                Row::Text { left, .. } => Some(joined(left)),
                _ => None,
            })
            .collect()
    }

    /// The work off the line as its lines told it: the write watch's calls
    /// with the caller that took most, the buffer passes with their slots,
    /// the buffer objects' closes handed to helpers with the helpers' time
    /// and the game's and the submissions' waits for them,
    /// the read-back landings and closes a frame with their milliseconds,
    /// the relay's
    /// landing with the lag to its signals, the waits with the most lists
    /// in the air, and the sweep's waits with the objects let go and not
    /// dropped yet, ember past two milliseconds; a dash for each part not
    /// told, and no group while none is.
    #[test]
    fn shows_the_work_off_the_line() {
        let told = panel(&told_figures(), &[]);
        assert_eq!(
            joined(right_of(&told, "WRITE WATCH")),
            "4.6 MS · DESCRIPTOR ROUNDS"
        );
        assert_eq!(
            joined(right_of(&told, "BUFFER PASS")),
            "31.5 MS · 45,757 SLOTS"
        );
        assert_eq!(joined(right_of(&told, "MOVES EVERYWHERE")), "0.4 A SECOND");
        assert_eq!(
            joined(right_of(&told, "CLOSES ASIDE")),
            "68.2 · GAME 0.4 · LINE 0.6 MS"
        );
        assert_eq!(
            joined(right_of(&told, "READ-BACKS")),
            "20.4 A FRAME · 1.3 MS"
        );
        assert_eq!(
            joined(right_of(&told, "READ-BACK CLOSES")),
            "17.2 A FRAME · 0.4 MS"
        );
        assert_eq!(
            joined(right_of(&told, "RELAY LANDING")),
            "2.4 MS · LAG 0.3 MS"
        );
        assert_eq!(joined(right_of(&told, "CROWDED WAITS")), "0.0 MS");
        assert_eq!(
            joined(right_of(&told, "SWEEP WAITS")),
            "0.0 MS · 214 TO FREE"
        );
        assert_eq!(right_of(&told, "WRITE WATCH")[0].colour, EMBER);
        assert_eq!(right_of(&told, "CROWDED WAITS")[0].colour, VALUE);
        let mut swept = told_figures();
        if let Some(relay) = swept.told.relay.as_mut() {
            relay.sweep = 23.5;
            relay.to_free = 1_812.0;
        }
        let swept = panel(&swept, &[]);
        assert_eq!(
            joined(right_of(&swept, "SWEEP WAITS")),
            "23.5 MS · 1,812 TO FREE"
        );
        assert_eq!(right_of(&swept, "SWEEP WAITS")[0].colour, EMBER);
        let mut one = figures();
        one.told.passes = scenes::told().passes;
        let one = panel(&one, &[]);
        assert_eq!(joined(right_of(&one, "WRITE WATCH")), "-");
        assert_eq!(joined(right_of(&one, "RELAY LANDING")), "-");
        assert_eq!(joined(right_of(&one, "SWEEP WAITS")), "-");
        assert!(!titles(&panel(&figures(), &[])).contains(&String::from("OFF THE LINE")));
    }

    /// The frame's split ends with the present age: the mean and the most
    /// time from the title's present call until the work before it had
    /// landed.
    #[test]
    fn shows_the_present_age() {
        let panel = panel(&told_figures(), &[]);
        assert_eq!(
            joined(right_of(&panel, "PRESENT AGE")),
            "61.4 MS · MOST 98.2 MS"
        );
    }

    /// The texture views standing in for uploads to come, plain at none and
    /// ember with any, beside the held slots made again; the slots blank
    /// for want of a copy that submissions met, on average and at most,
    /// plain at none and ember once one met any, with the tokens' among
    /// them; and the slots the game gave to another streamed texture a
    /// frame while one alike showed there.
    #[test]
    fn tells_what_stood_in_and_what_was_blank() {
        let told = told_figures();
        let panel = panel(&told, &[]);
        assert_eq!(
            (
                joined(right_of(&panel, "STANDING IN")),
                right_of(&panel, "STANDING IN")[0].colour
            ),
            (String::from("0.0 A FRAME · 2.1 MADE AGAIN"), VALUE)
        );
        assert_eq!(
            (
                joined(right_of(&panel, "LEFT BLANK")),
                right_of(&panel, "LEFT BLANK")[0].colour
            ),
            (String::from("0.0 A SUBMISSION · 0 MOST"), VALUE)
        );
        assert_eq!(joined(right_of(&panel, "BLANK TOKENS")), "0.0 A SUBMISSION");
        assert_eq!(joined(right_of(&panel, "OTHER TEXTURES")), "0.0 A FRAME");
        let mut standing = told;
        standing.told.standing = Some(super::Standing {
            shown: 2.1,
            made_again: 2.1,
            blank: 0.3,
            blank_most: 2.0,
            blank_tokens: 0.2,
            others: 0.4,
        });
        let standing = super::panel(&standing, &[]);
        assert_eq!(
            (
                joined(right_of(&standing, "STANDING IN")),
                right_of(&standing, "STANDING IN")[0].colour
            ),
            (String::from("2.1 A FRAME · 2.1 MADE AGAIN"), EMBER)
        );
        assert_eq!(
            (
                joined(right_of(&standing, "LEFT BLANK")),
                right_of(&standing, "LEFT BLANK")[0].colour
            ),
            (String::from("0.3 A SUBMISSION · 2 MOST"), EMBER)
        );
        assert_eq!(
            joined(right_of(&standing, "BLANK TOKENS")),
            "0.2 A SUBMISSION"
        );
        assert_eq!(joined(right_of(&standing, "OTHER TEXTURES")), "0.4 A FRAME");
    }

    /// The audio workers' row closes the work off the line: busy
    /// milliseconds a second and late DSP blocks, ember with any late. The
    /// group shows with the audio workers alone.
    #[test]
    fn shows_the_audio_workers() {
        let told = panel(&told_figures(), &[]);
        assert_eq!(
            joined(right_of(&told, "AUDIO WORKERS")),
            "312.0 MS A SECOND · 0 LATE"
        );
        assert_eq!(right_of(&told, "AUDIO WORKERS")[0].colour, VALUE);
        let mut alone = figures();
        alone.told.audio = Some(AudioWork {
            ms: 40.5,
            late: 3.0,
        });
        let alone = panel(&alone, &[]);
        assert!(titles(&alone).contains(&String::from("OFF THE LINE")));
        assert_eq!(
            joined(right_of(&alone, "AUDIO WORKERS")),
            "40.5 MS A SECOND · 3 LATE"
        );
        assert_eq!(right_of(&alone, "AUDIO WORKERS")[0].colour, EMBER);
    }

    /// The submission line shows the card idle between flights a frame,
    /// ember past five milliseconds, with its longest gap, and the two
    /// things that most freed the line in the card's gaps, each with its
    /// milliseconds; dashes where nothing was told, no row of the mixed
    /// waits, and no such rows before the gaps are told.
    #[test]
    fn shows_the_card_idle_and_what_freed_the_line() {
        let shown = panel(&told_figures(), &[]);
        assert_eq!(
            joined(right_of(&shown, "GPU IDLE")),
            "24.2 MS · LONGEST 42.2"
        );
        assert_eq!(right_of(&shown, "GPU IDLE")[0].colour, EMBER);
        assert_eq!(
            joined(right_of(&shown, "IDLE ENDED")),
            "UNGATHERED 13.4 · UNSENT 4.2"
        );
        assert!(!rows_named(&shown, "LINE MIXED"));
        let mut quiet = told_figures();
        quiet.told.gaps = Some(crate::output::overlay::told::Gaps {
            idle: 1.0,
            longest: 1.0,
            ..Default::default()
        });
        let quiet = panel(&quiet, &[]);
        assert_eq!(right_of(&quiet, "GPU IDLE")[0].colour, VALUE);
        assert_eq!(joined(right_of(&quiet, "IDLE ENDED")), "-");
        let mut untold = told_figures();
        untold.told.gaps = None;
        let untold = panel(&untold, &[]);
        assert!(!rows_named(&untold, "GPU IDLE"));
        assert!(!rows_named(&untold, "IDLE ENDED"));
    }

    /// The submission line shows the lists queued per frame with the
    /// lead-ins and queue calls, the lead-in staging with its checks, and
    /// the checks' time in the write-log check with the longest check.
    #[test]
    fn shows_the_lists_queued_and_the_staging() {
        let panel = panel(&told_figures(), &[]);
        assert_eq!(
            joined(right_of(&panel, "LISTS A FRAME")),
            "236 · 49 LEAD-INS · 32 CALLS"
        );
        assert_eq!(
            joined(right_of(&panel, "LEAD-IN STAGING")),
            "9.1 MS · 24 CHECKS"
        );
        assert_eq!(
            joined(right_of(&panel, "STAGING CHECKS")),
            "6.2 MS DUE · LONGEST 6.6 MS"
        );
    }

    /// What the lines beside the meter's told: a bar of the line thread's
    /// time by kind against the frame, its work outside them last; the share
    /// the questions asked ahead covered; the two queues as a bar of their
    /// runs, the runs on each and the waits with the two reasons most waited
    /// for; the sends ahead with the passes promised; the hold's workers
    /// beside the pipelines' hold, ember; the slots on their old pictures;
    /// the scratch takes refused, plain with none; the pieces resting in the
    /// memory's bar, the clamps' buffers kept and the level drops made ahead
    /// of the drain; and the structures' work
    /// in the air, their cost learnt and the slow chunks, ember with any.
    #[test]
    fn shows_what_the_lines_told() {
        let mut told = told_figures();
        if let Some(memory) = told.memory.as_mut() {
            memory.resting = 256.0;
        }
        told.second = Some(Second {
            held: (0.2, 2.0, 1.4),
            ..second()
        });
        let panel = panel(&told, &[]);
        assert_eq!(
            bar_under(&panel, "SUBMISSION LINE"),
            ["RUNS", "PRESENTS", "MAPS", "FENCES", "OTHER"]
        );
        let at = panel
            .lines
            .iter()
            .position(|line| matches!(line, Row::Heading(title) if title == "SUBMISSION LINE"))
            .unwrap();
        let Row::Bar(parts) = &panel.lines[at + 1] else {
            panic!("a bar");
        };
        assert_eq!(parts[0].share, length(4.1, 40.0));
        assert_eq!(parts[4].share, length(0.8, 40.0));
        assert_eq!(
            joined(right_of(&panel, "ASKED AHEAD")),
            "87% COVERED · 0.4 MS WAITED"
        );
        assert_eq!(bar_under(&panel, "ASYNC COMPUTE"), ["MAIN", "SECOND"]);
        assert_eq!(
            joined(right_of(&panel, "RUNS A FRAME")),
            "34 MAIN · 11 SECOND"
        );
        assert_eq!(
            joined(right_of(&panel, "WAITS A FRAME")),
            "12.9 · BEHIND 11.0 · MET 1.2"
        );
        assert_eq!(
            joined(right_of(&panel, "SENDS ASIDE")),
            "1.0 PASSES · 0.4 MS SWEEP"
        );
        assert_eq!(joined(right_of(&panel, "PIPELINES")), "1.4 MS · 16 WORKERS");
        assert_eq!(right_of(&panel, "PIPELINES")[0].colour, EMBER);
        assert_eq!(joined(right_of(&panel, "OLD PICTURES")), "14 SLOTS");
        assert_eq!(
            joined(right_of(&panel, "STAGED VIEWS")),
            "1,412 FOUND · 3 MADE"
        );
        assert_eq!(
            joined(right_of(&panel, "STAGED ENDED")),
            "5 · 2 IDLE · 1 MOVED"
        );
        assert_eq!(
            (
                joined(right_of(&panel, "SCRATCH REFUSED")),
                right_of(&panel, "SCRATCH REFUSED")[0].colour
            ),
            (String::from("0 A MINUTE · 4 WAITED"), VALUE)
        );
        assert_eq!(
            bar_under(&panel, "WHERE MEMORY GOES"),
            ["TEX", "ROOM", "RESTING", "BUFS", "APART", "REST"]
        );
        assert_eq!(joined(right_of(&panel, "CLAMPS KEPT")), "58 MB");
        assert_eq!(
            joined(right_of(&panel, "LEVEL DROPS")),
            "12 MADE AHEAD · 0 LEFT"
        );
        assert_eq!(
            joined(right_of(&panel, "MOST IN THE AIR")),
            "18.5 MS · 0.9 MS WAITED"
        );
        assert_eq!(joined(right_of(&panel, "MEASURED COST")), "1.42X ESTIMATED");
        assert_eq!(
            (
                joined(right_of(&panel, "SLOW CHUNKS")),
                right_of(&panel, "SLOW CHUNKS")[0].colour
            ),
            (String::from("2 · 1 OVER 250 MS · 0 QUARANTINED"), EMBER)
        );
        assert_eq!(joined(right_of(&panel, "NAMED BEFORE BUILT")), "1,284");
    }

    /// Every figure has one home: drawn together, the full panel and the
    /// extended figures beside it repeat no row's label nor what the full
    /// panel's cut first names, which the extended figures leave out with
    /// the frame time, the card's busy time, the waits for it and the draws;
    /// neither panel repeats a label of its own; under the counter alone the
    /// extended figures keep the frame time and the card's busy time, read
    /// as the full panel reads them, and the waits for the card among the
    /// longest parts of preparing.
    #[test]
    fn no_figure_has_two_homes() {
        let output = crate::output::overlay::sheets::Output {
            width: 2560,
            height: 1600,
            format: 28,
        };
        let full = scenes::full(output);
        let facts = crate::output::overlay::status::facts(&full);
        let beside = scenes::more_beside(&facts);
        let alone = scenes::more();
        let labels = |panel: &Panel| -> Vec<String> {
            panel
                .lines
                .iter()
                .filter_map(|line| match line {
                    Row::Text { left, .. } => Some(label_of(left)),
                    _ => None,
                })
                .collect()
        };
        for (name, panel) in [("full", &full), ("beside", &beside), ("alone", &alone)] {
            let own = labels(panel);
            for (at, label) in own.iter().enumerate() {
                assert!(!own[at + 1..].contains(label), "{name}: {label}");
            }
        }
        assert!(facts.contains(&String::from("TEXTURES")), "{facts:?}");
        for label in labels(&beside) {
            assert!(!facts.contains(&label), "{label} in both");
        }
        let (alone, beside) = (labels(&alone), labels(&beside));
        for context in ["FRAME TIME", "GPU BUSY", "WAITS FOR GPU", "DRAWS A FRAME"] {
            assert!(alone.iter().any(|label| label == context), "{context}");
            assert!(!beside.iter().any(|label| label == context), "{context}");
        }
        assert_eq!(
            joined(right_of(&scenes::more(), "FRAME TIME")),
            joined(right_of(&full, "FRAME TIME"))
        );
        assert_eq!(
            joined(right_of(&scenes::more(), "GPU BUSY")),
            joined(right_of(&full, "GPU BUSY"))
        );
    }

    /// The parts keep the full panel's colours where they share a name, and
    /// every part has one of its own.
    #[test]
    fn colours_the_parts() {
        let colour_of = |name: &str| {
            PART_NAMES
                .iter()
                .find(|(short, _, _)| *short == name)
                .unwrap()
                .2
        };
        assert_eq!(colour_of("WATCH"), GOLD);
        assert_eq!(colour_of("REFRESH"), SAND);
        assert_eq!(colour_of("FLIGHTS"), MAROON);
        assert_eq!(colour_of("OTHER"), DIM);
        for (index, (_, _, colour)) in PART_NAMES.iter().enumerate() {
            assert!(
                PART_NAMES[index + 1..]
                    .iter()
                    .all(|(_, _, other)| other != colour),
                "{index}"
            );
        }
    }
}
