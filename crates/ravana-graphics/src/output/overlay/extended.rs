//! The extended figures on F3, for finding what holds a frame up, in the
//! full panel's look and beside it: a row for each fact under its full
//! title. The frame and the submitting thread's preparing of it, a bar of
//! preparing's parts against the frame with their names inside, and a row
//! for each part that takes time, longest first, its mark in the part's
//! colour; then the submission line; what goes up to the card and comes
//! back, with the game's reading from disk; what held a frame; and the
//! draws and those left out. All from the meter's once-a-second line and
//! the lines that speak with it, published by them while this panel shows,
//! and the process's own counters.

use super::panel::{
    Colour, DIM, EMBER, GOLD, LABEL, MAROON, Panel, Part, SAND, SAPPHIRE, VALUE, span, value,
};
use crate::output::costs::PARTS;

/// The panel's least width, in the rows' letters.
pub(super) const COLUMNS: u16 = 44;

/// A part with less than this many milliseconds a frame has no row.
const ROW_LEAST_MS: f64 = 0.05;

/// A hold longer than this many milliseconds a frame is ember.
const HELD_LONG_MS: f64 = 0.5;

/// Waiting for the line's room longer than this many milliseconds a frame
/// is ember.
const ROOM_LONG_MS: f64 = 1.0;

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
fn milliseconds(ms: f64, colour: Colour) -> Vec<super::panel::Span> {
    value(&format!("{ms:.1}"), colour, " MS")
}

/// `mb` megabytes to a tenth.
fn megabytes(mb: f64) -> Vec<super::panel::Span> {
    value(&format!("{mb:.1}"), VALUE, " MB")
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

/// Adds the frame and its preparing: the two times, a bar of preparing's
/// parts against the frame, and a row for each part that takes time,
/// longest first, marked in its colour.
fn preparing(panel: &mut Panel, second: &Second) {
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
    for (title, colour, ms) in rows {
        panel.lines.push(super::panel::Line::Text {
            left: vec![span("● ", colour), span(title, LABEL)],
            right: milliseconds(ms, VALUE),
        });
    }
}

/// Adds the submission line: its depth on average and at its most, its
/// thread's working time and the time the game's threads waited for room,
/// ember when long.
fn line(panel: &mut Panel, line: &Line) {
    panel.heading("SUBMISSION LINE");
    panel.row(
        "LINE DEPTH",
        value(&format!("{:.1}", line.depth), VALUE, ""),
    );
    panel.row("DEEPEST", value(&line.deepest.to_string(), VALUE, ""));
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
    panel.row("TITLE COPIES", megabytes(second.copies.1));
    panel.row("COPY TIME", milliseconds(second.copies.0, VALUE));
    panel.row("TEXTURE UPLOADS", megabytes(second.textures.1));
    panel.row("UPLOAD TIME", milliseconds(second.textures.0, VALUE));
    panel.row("BROUGHT BACK", megabytes(second.back.1));
    panel.row("BRING-BACK TIME", milliseconds(second.back.0, VALUE));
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

/// Adds the draws a frame, those left out, ember with any, of those how
/// many had their pipeline being made, and the indirect executions.
fn draws(panel: &mut Panel, second: &Second) {
    panel.heading("DRAWS");
    let (draws, left_out, being_made, indirect) = second.draws;
    panel.row(
        "DRAWS A FRAME",
        value(&super::status::thousands(count(draws)), VALUE, ""),
    );
    let left_out = count(left_out);
    let colour = if left_out == 0 { VALUE } else { EMBER };
    panel.row("LEFT OUT", value(&left_out.to_string(), colour, ""));
    panel.row(
        "BEING MADE",
        value(&count(being_made).to_string(), VALUE, ""),
    );
    panel.row("INDIRECT", value(&count(indirect).to_string(), VALUE, ""));
}

/// The extended panel of `figures`.
pub(super) fn panel(figures: &Figures) -> Panel {
    let mut panel = Panel::new(COLUMNS);
    let Some(second) = figures.second else {
        panel.note("WAITING FOR THE FIRST SECOND", LABEL);
        panel.note(ravana_core::panel::BRAND, SAND);
        return panel;
    };
    preparing(&mut panel, &second);
    if let Some(submission) = figures.line {
        line(&mut panel, &submission);
    }
    traffic(&mut panel, &second, figures.read);
    held(&mut panel, &second);
    draws(&mut panel, &second);
    panel.note(ravana_core::panel::BRAND, SAND);
    panel
}

#[cfg(test)]
mod tests {
    use super::{COLUMNS, Figures, Line, PART_NAMES, PARTS, Second, panel};
    use crate::output::overlay::panel::{
        DIM, EMBER, GOLD, LABEL, Line as Row, MAROON, Panel, SAND, Span, VALUE,
    };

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
    /// 9, refreshes 6, 3 in none, the rest under a tenth of a millisecond.
    fn second() -> Second {
        let mut parts = [0.0; PART_NAMES.len()];
        parts[1] = 12.0;
        parts[11] = 9.0;
        parts[2] = 6.0;
        parts[PARTS] = 3.0;
        parts[4] = 0.01;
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

    /// Before the meter's first second the panel says it waits; then the
    /// frame and its preparing, a bar of the parts against the frame, a row
    /// for each part over a twentieth of a millisecond, longest first and
    /// marked in its colour, the line, the traffic with the disk, what held
    /// the frame, ember over half a millisecond, and the draws, those left
    /// out ember; every section under its title.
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
        let figures = Figures {
            second: Some(second()),
            line: Some(Line {
                depth: 1.4,
                deepest: 3,
                working: 6.5,
                room: 0.0,
            }),
            read: Some(120.0),
        };
        let panel = panel(&figures);
        assert_eq!(panel.columns, COLUMNS);
        assert_eq!(joined(right_of(&panel, "FRAME TIME")), "40.0 MS");
        assert_eq!(joined(right_of(&panel, "PREPARING")), "30.0 MS");
        let Row::Bar(parts) = &panel.lines[2] else {
            panic!("a bar");
        };
        let names: Vec<&str> = parts.iter().map(|part| part.name).collect();
        assert_eq!(names, ["WATCH", "REFRESH", "FILLS", "FLIGHTS", "OTHER"]);
        assert_eq!(parts[0].share, 19_661);
        let rows: Vec<(String, String)> = panel.lines[3..7]
            .iter()
            .map(|line| match line {
                Row::Text { left, right, .. } => (joined(left), joined(right)),
                _ => panic!("a row"),
            })
            .collect();
        assert_eq!(
            rows,
            [
                (String::from("● WATCH ASKS"), String::from("12.0 MS")),
                (String::from("● FLIGHT WAITS"), String::from("9.0 MS")),
                (String::from("● REFRESHES"), String::from("6.0 MS")),
                (String::from("● OTHER"), String::from("3.0 MS")),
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
        assert_eq!(titles, ["SUBMISSION LINE", "TRAFFIC", "HELD", "DRAWS"]);
        assert_eq!(joined(right_of(&panel, "LINE DEPTH")), "1.4");
        assert_eq!(joined(right_of(&panel, "DEEPEST")), "3");
        assert_eq!(joined(right_of(&panel, "TEXTURE UPLOADS")), "4.0 MB");
        assert_eq!(joined(right_of(&panel, "UPLOAD TIME")), "0.8 MS");
        assert_eq!(joined(right_of(&panel, "READ FROM DISK")), "120 MB/S");
        assert_eq!(right_of(&panel, "SIGNALS")[0].colour, EMBER);
        assert_eq!(right_of(&panel, "UPLOADS")[0].colour, VALUE);
        assert_eq!(joined(right_of(&panel, "DRAWS A FRAME")), "3,400");
        assert_eq!(right_of(&panel, "LEFT OUT")[0].colour, EMBER);
        assert_eq!(joined(right_of(&panel, "BEING MADE")), "3");
        let mut calm = second();
        calm.draws = (3_400.0, 0.0, 0.0, 40.0);
        let calm = super::panel(&Figures {
            second: Some(calm),
            line: None,
            read: None,
        });
        assert_eq!(right_of(&calm, "LEFT OUT")[0].colour, VALUE);
        assert!(
            calm.lines
                .iter()
                .all(|line| !matches!(line, Row::Heading(title) if title == "SUBMISSION LINE"))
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
