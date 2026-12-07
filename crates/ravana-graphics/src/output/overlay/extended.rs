//! The extended figures on F3, for finding what holds a frame up, in the
//! full panel's look and beside it, compact: the frame and the submitting
//! thread's preparing of it, a bar of preparing's parts against the frame
//! with their names inside, a row for each of its longest parts, marked in
//! the part's colour, and the rest in one row, then the list threads'
//! applying and the card's busy time; where the card's memory goes, a bar
//! of its parts against the budget with the largest in rows of their own,
//! the copies against their line and those in the PC's memory against
//! theirs; then the submission line; what goes up to the card and comes
//! back, with the game's reading from disk; what held a frame; and the
//! draws and those left out. Each group ranked by how readily it goes when
//! the panel must be shorter: what held a frame first, then the traffic,
//! the line, the draws and the memory; the frame's split never. All
//! from the meter's once-a-second line and the lines that speak with it,
//! published by them while a panel of figures shows, and the process's own
//! counters.

use super::figures::{Lists, Memory};
use super::panel::{
    Colour, DIM, EMBER, GOLD, LABEL, MAROON, Panel, Part, SAND, SAPPHIRE, Span, VALUE, span, value,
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
const HELD_LONG_MS: f64 = 0.5;

/// Waiting for the line's room longer than this many milliseconds a frame
/// is ember.
const ROOM_LONG_MS: f64 = 1.0;

/// The ranks of the groups, each its own: the memory, the draws, the line,
/// the traffic, and what held a frame, which goes first.
const RANKS: [u8; 5] = [1, 2, 3, 4, 5];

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
    ("FLIGHTS", "FLIGHT WAITS", MAROON),
    ("CLEARING", "CLEARING THE WAY", [0x8C, 0xB4, 0x9A]),
    ("PLANS", "PLANS OF WRITES", [0x9A, 0x82, 0xC8]),
    ("AHEAD", "SENT AHEAD", [0x6E, 0xA8, 0xB8]),
    ("QUEUEING", "QUEUEING", [0xD8, 0xB0, 0x6A]),
    ("OTHER", "OTHER", DIM),
];

/// The memory split's budget left: a little lighter than the track.
const LEFT: Colour = [0x33, 0x29, 0x20];

/// The memory split's parts, in order: textures in the pool's blocks, the
/// room in those blocks, Ravana's buffers on the card, textures made apart
/// from the blocks, the rest of the card's use, and the budget left; the
/// name inside the bar, the row's title and the colour.
const MEMORY_PARTS: [(&str, &str, Colour); 6] = [
    ("TEX", "TEXTURES", GOLD),
    ("ROOM", "ROOM IN BLOCKS", [0x8C, 0x6E, 0x3C]),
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
/// and at its most, its thread's working milliseconds a frame, and the
/// milliseconds the title's threads waited for room.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Line {
    /// The average depth.
    pub depth: f64,
    /// The deepest.
    pub deepest: u64,
    /// Working milliseconds a frame.
    pub working: f64,
    /// Waiting milliseconds a frame.
    pub room: f64,
}

/// What the extended panel shows.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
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

/// A row of `title` marked in `colour` reading `right`.
fn marked(panel: &mut Panel, (title, colour): (&str, Colour), right: Vec<Span>) {
    panel.lines.push(super::panel::Line::Text {
        left: vec![span("● ", colour), span(title, LABEL)],
        right,
    });
}

/// Adds the frame's split: the frame and its preparing, a bar of
/// preparing's parts against the frame, a row for each of its longest parts
/// over a twentieth of a millisecond, marked in its colour, the rest in one
/// row, then a list thread's applying, the threads' time shared among
/// them, with a call's cost, and the card's busy time.
fn split(panel: &mut Panel, second: &Second, figures: &Figures) {
    panel.row("FRAME TIME", milliseconds(second.frame, VALUE));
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
        .filter(|&(_, ms)| ms >= ROW_LEAST_MS)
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
    if let Some(busy) = figures.busy {
        panel.row("GPU BUSY", milliseconds(busy / 100.0 * second.frame, VALUE));
    }
}

/// Adds where the card's memory goes, `memory` as told against `video`'s
/// budget: a bar of its parts, the largest in rows of their own, then the
/// card's memory spilled into the PC's, crimson with any, Ravana's own
/// memory in the PC's memory the card reads against that memory's use, and
/// the copies against their line on the card.
fn memory(panel: &mut Panel, memory: &Memory, video: Option<VideoMemory>) {
    panel.heading("WHERE MEMORY GOES");
    let mib = |bytes: u64| f64::from(u32::try_from(bytes >> 20).unwrap_or(u32::MAX));
    let used = video.map_or(memory.card, |video| mib(video.used).max(memory.card));
    let budget = video.map_or(memory.card_line, |video| mib(video.budget));
    let textures = (memory.blocks - memory.blocks_free).max(0.0);
    let known = textures + memory.blocks_free + memory.buffers + memory.apart;
    let figures = [
        textures,
        memory.blocks_free,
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

/// Adds the submission line: its depth on average and at its most, its
/// thread's working time and the time the game's threads waited for room,
/// ember when long.
fn line(panel: &mut Panel, line: &Line) {
    panel.heading("SUBMISSION LINE");
    panel.row(
        "LINE DEPTH",
        value(
            &format!("{:.1}", line.depth),
            VALUE,
            &format!(" / {}", line.deepest),
        ),
    );
    panel.row("LINE THREAD", milliseconds(line.working, VALUE));
    let colour = if line.room > ROOM_LONG_MS {
        EMBER
    } else {
        VALUE
    };
    panel.row("WAITS FOR ROOM", milliseconds(line.room, colour));
}

/// Adds what goes up to the card and comes back a frame, each its size and
/// its time, the game's reading from disk, and the card's waited-for time.
fn traffic(panel: &mut Panel, second: &Second, read: Option<f64>) {
    panel.heading("TRAFFIC");
    panel.row(
        "TITLE COPIES",
        traffic_value(second.copies.1, second.copies.0),
    );
    panel.row(
        "TEXTURE UPLOADS",
        traffic_value(second.textures.1, second.textures.0),
    );
    panel.row("BROUGHT BACK", traffic_value(second.back.1, second.back.0));
    if let Some(read) = read {
        panel.row(
            "READ FROM DISK",
            value(&format!("{read:.0}"), VALUE, " MB/S"),
        );
    }
    panel.row("CARD WAITED", milliseconds(second.card, VALUE));
}

/// Adds what held a frame: uploads, signals and pipelines, ember when long.
fn held(panel: &mut Panel, second: &Second) {
    panel.heading("HELD");
    let (uploads, signals, pipelines) = second.held;
    for (title, ms) in [
        ("UPLOADS", uploads),
        ("SIGNALS", signals),
        ("PIPELINES", pipelines),
    ] {
        let colour = if ms > HELD_LONG_MS { EMBER } else { VALUE };
        panel.row(title, milliseconds(ms, colour));
    }
}

/// Adds the draws a frame, those left out, ember with any, with how many
/// of those had their pipeline being made, and the indirect executions.
fn draws(panel: &mut Panel, second: &Second) {
    panel.heading("DRAWS");
    let (draws, left_out, being_made, indirect) = second.draws;
    panel.row(
        "DRAWS A FRAME",
        value(&super::status::thousands(count(draws)), VALUE, ""),
    );
    let left_out = count(left_out);
    let colour = if left_out == 0 { VALUE } else { EMBER };
    panel.row(
        "LEFT OUT",
        value(
            &left_out.to_string(),
            colour,
            &format!(" · {} BEING MADE", count(being_made)),
        ),
    );
    panel.row("INDIRECT", value(&count(indirect).to_string(), VALUE, ""));
}

/// The extended panel of `figures`.
pub(super) fn panel(figures: &Figures) -> Panel {
    let mut panel = Panel::new(COLUMNS);
    let Some(second) = figures.second else {
        panel.note("WAITING FOR THE FIRST SECOND", LABEL);
        panel.foot();
        return panel;
    };
    split(&mut panel, &second, figures);
    if let Some(told) = figures.memory {
        panel.rank(RANKS[0]);
        memory(&mut panel, &told, figures.video);
    }
    if let Some(submission) = figures.line {
        panel.rank(RANKS[2]);
        line(&mut panel, &submission);
    }
    panel.rank(RANKS[3]);
    traffic(&mut panel, &second, figures.read);
    panel.rank(RANKS[4]);
    held(&mut panel, &second);
    panel.rank(RANKS[1]);
    draws(&mut panel, &second);
    panel.rank(0);
    panel.foot();
    panel
}

#[cfg(test)]
mod tests {
    use super::{COLUMNS, Figures, Line, PART_NAMES, PARTS, Second, panel};
    use crate::output::overlay::figures::{Lists, Memory};
    use crate::output::overlay::panel::{
        CRIMSON, DIM, EMBER, GOLD, LABEL, Line as Row, MAROON, Panel, SAND, Span, VALUE,
    };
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
                room: 0.0,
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
        }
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
        let waiting = panel(&Figures::default());
        let Row::Text { left, .. } = &waiting.lines[0] else {
            panic!("a row");
        };
        assert_eq!(
            (joined(left), left[0].colour),
            (String::from("WAITING FOR THE FIRST SECOND"), LABEL)
        );
        let panel = panel(&figures());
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
                (String::from("● FLIGHT WAITS"), String::from("9.0 MS")),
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
                "WHERE MEMORY GOES",
                "SUBMISSION LINE",
                "TRAFFIC",
                "HELD",
                "DRAWS"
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
        assert_eq!(right_of(&panel, "LEFT OUT")[0].colour, EMBER);
        assert_eq!(joined(right_of(&panel, "LEFT OUT")), "12 · 3 BEING MADE");
        let mut calm = figures();
        calm.second = Some(Second {
            draws: (3_400.0, 0.0, 0.0, 40.0),
            ..second()
        });
        calm.line = None;
        calm.memory = None;
        calm.lists = None;
        calm.busy = None;
        let calm = super::panel(&calm);
        assert_eq!(right_of(&calm, "LEFT OUT")[0].colour, VALUE);
        assert!(calm.lines.iter().all(|line| !matches!(
            line,
            Row::Heading(title) if title == "SUBMISSION LINE" || title == "WHERE MEMORY GOES"
        )));
        assert!(calm.lines.iter().all(|line| !matches!(
            line,
            Row::Text { left, .. } if joined(left) == "A LIST THREAD" || joined(left) == "GPU BUSY"
        )));
    }

    /// Where memory goes is a bar of textures, the room in their blocks,
    /// Ravana's buffers, what was made apart and the rest of the card's use
    /// on a scale of the use where it is over the budget, nothing left of
    /// it; the two largest in rows of their own, the spill crimson, Ravana's
    /// own memory in the PC's against that memory's use, and the copies
    /// against their line crimson over it.
    #[test]
    fn tells_where_memory_goes() {
        let panel = panel(&figures());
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
                (String::from("● TEXTURES"), String::from("3.0 GB")),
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

    /// The groups go in their order when the panel must be shorter: what
    /// held a frame first, then the traffic, the line, the draws and the
    /// memory, never the frame's split nor Ravana's name.
    #[test]
    fn ranks_its_groups() {
        let panel = panel(&figures());
        let titles = |panel: &Panel| -> Vec<String> {
            panel
                .lines
                .iter()
                .filter_map(|line| match line {
                    Row::Heading(title) => Some(title.clone()),
                    _ => None,
                })
                .collect()
        };
        assert_eq!(panel.least_useful(), 5);
        assert_eq!(
            titles(&panel.without(5)),
            ["WHERE MEMORY GOES", "SUBMISSION LINE", "TRAFFIC", "DRAWS"]
        );
        assert_eq!(
            titles(&panel.without(4)),
            ["WHERE MEMORY GOES", "SUBMISSION LINE", "DRAWS"]
        );
        assert_eq!(titles(&panel.without(2)), ["WHERE MEMORY GOES"]);
        let shortest = panel.without(1);
        assert_eq!(titles(&shortest), Vec::<String>::new());
        assert!(matches!(
            shortest.lines.last(),
            Some(Row::Foot { left, .. }) if joined(left) == ravana_core::panel::BRAND
        ));
        assert_eq!(joined(right_of(&shortest, "FRAME TIME")), "40.0 MS");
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
