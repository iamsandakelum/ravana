//! What the cover over a run recording the book of pipelines says, and the
//! letters it is drawn in: that the run is not play and what Ravana does,
//! the recording's progress as its counters give it, a bar in the colours
//! of the strip along the panel's top with its percentage, the step, the
//! pipelines learned, the book's count, the render phases and the time,
//! then that the player's input goes nowhere and the sound is off, and the
//! foot. The letters are twice the panels' where the panel fits the
//! output, smaller where it does not.

use ravana_core::overlay::PanelSize;
use ravana_core::panel::{clock, grouped};
use ravana_core::recording::{Snapshot, percent};
use ravana_sys::font::Letters;

use super::paint::Look;
use super::panel::{DIM, LABEL, Line, Panel, VALUE, span, value};
use super::sheets::Output;
use super::worker::{LEAST_HEIGHT, letter_height, letters_for};

/// The cover's panel at `progress`, `shown` thousandths of its bar shown:
/// that it is not play and what Ravana does; the bar with its percentage,
/// set as wide as 100 per cent so the bar keeps its length, the step and
/// what the run does in it, the pipelines learned, the book's count
/// against a whole book's where [`Snapshot::against`] gives one, whether
/// the render phases are made, the time taken and the time left; that the
/// player's input goes nowhere and the sound is off, that it ends by
/// itself, and the foot.
pub(super) fn panel(progress: &Snapshot, shown: u16) -> Panel {
    let mut panel = Panel::new(52);
    panel.heading("PREPARING THE GAME'S PIPELINES");
    panel.note("This is not gameplay.", VALUE);
    panel.note("Ravana plays the game's first screens by itself,", LABEL);
    panel.note("once, to learn every pipeline it makes.", LABEL);
    panel.meter(shown, vec![span(&format!("{:>3}%", percent(shown)), VALUE)]);
    panel.lines.push(Line::Text {
        left: vec![
            span(&progress.place(), VALUE),
            span(" · ", DIM),
            span(&progress.doing(), LABEL),
        ],
        right: Vec::new(),
    });
    panel.row(
        "Pipelines learned",
        value(&grouped(progress.learned), VALUE, ""),
    );
    let against = progress
        .against()
        .map_or_else(String::new, |against| format!(" {against}"));
    panel.row(
        "In the book",
        value(&grouped(progress.book), VALUE, &against),
    );
    panel.row(
        "Render phases made",
        value(progress.phases_made(), VALUE, ""),
    );
    panel.lines.push(Line::Text {
        left: vec![
            span(&clock(progress.elapsed, false), VALUE),
            span(" elapsed", DIM),
        ],
        right: vec![span(&progress.left().words(), LABEL)],
    });
    panel.note(
        "Your keys, mouse and pads are ignored; the sound is off.",
        DIM,
    );
    panel.note("This window closes by itself, then the game starts.", DIM);
    panel.foot();
    panel
}

/// The letters' height the cover's `panel` is drawn at in `output`, on a
/// display at `dpi` dots per inch with panels of `size`, the letters drawn
/// into `kept`: twice the panels' height, a fifth smaller at a time until
/// the panel fits the output, down to [`LEAST_HEIGHT`]; none when Windows
/// draws no letters.
pub(super) fn height(
    kept: &mut Vec<(u32, Letters)>,
    (dpi, size): (u32, PanelSize),
    panel: &Panel,
    output: Output,
) -> Option<u32> {
    let mut height = letter_height(dpi, size).saturating_mul(2);
    while height > LEAST_HEIGHT {
        let (width, tall) = Look::of(letters_for(kept, height)?).size(panel);
        if width <= output.width && tall <= output.height {
            break;
        }
        height = (height.saturating_mul(4) / 5).max(LEAST_HEIGHT);
    }
    Some(height)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::time::Duration;

    use ravana_core::overlay::PanelSize;
    use ravana_core::recording::{Snapshot, Step};

    use super::{height, panel};
    use crate::output::overlay::paint::{Look, Picture, cover, paint};
    use crate::output::overlay::panel::{GOLD, GROUND, Line, Panel, Span, TRACK};
    use crate::output::overlay::sheets::Output;
    use crate::output::overlay::worker::letters_for;

    /// The outputs the cover is drawn on: the user's own panel, 1920 by
    /// 1080, 1280 by 720 and a 21:9 display.
    const COVERED: [(u32, u32); 4] = [(2_560, 1_600), (1_920, 1_080), (1_280, 720), (3_440, 1_440)];

    /// `seconds` as a duration.
    const fn at(seconds: u64) -> Duration {
        Duration::from_secs(seconds)
    }

    /// The recording at each of its stages, with the thousandths of the bar
    /// shown and counts as long as a book's: at its start; past the legal
    /// notices; waiting for the render phases, a whole book's count known;
    /// settling at its longest, near the run's limit; done; and going on
    /// from a first screen the driver never saw.
    fn stages() -> Vec<(Snapshot, u16)> {
        let start = Snapshot {
            elapsed: at(3),
            ..Snapshot::start()
        };
        let unseen = Snapshot {
            step: Step::FirstScreen,
            elapsed: at(17),
            began: at(16),
            lasts: Some(at(2)),
            learned: 123_456,
            book: 160_012,
            expected: Some(188_798),
            unseen: true,
            ..Snapshot::start()
        };
        let notices = Snapshot {
            step: Step::Notices,
            elapsed: at(14),
            began: at(9),
            lasts: Some(at(10)),
            learned: 41_234,
            book: 41_234,
            ..Snapshot::start()
        };
        let phases = Snapshot {
            step: Step::Phases,
            elapsed: at(72),
            began: at(30),
            learned: 123_456,
            book: 160_012,
            expected: Some(188_798),
            ..Snapshot::start()
        };
        let settling = Snapshot {
            step: Step::Settling,
            elapsed: at(299),
            began: at(270),
            phases: Some(at(270)),
            last_new: at(287),
            ..phases
        };
        let done = Snapshot {
            step: Step::Done,
            elapsed: at(300),
            ..settling
        };
        [start, notices, phases, settling, done, unseen]
            .into_iter()
            .map(|snapshot| (snapshot, snapshot.reached()))
            .collect()
    }

    /// The text of `spans`, joined.
    fn joined(spans: &[Span]) -> String {
        spans.iter().map(|span| span.text.as_str()).collect()
    }

    /// The text of each of `panel`'s lines, its left and right joined by a
    /// stroke; a meter's figure after a stroke, a title after a hash.
    fn texts(panel: &Panel) -> Vec<String> {
        panel
            .lines
            .iter()
            .map(|line| match line {
                Line::Text { left, right } => format!("{}|{}", joined(left), joined(right)),
                Line::Foot { left, credit } => format!("{}|{}", joined(left), joined(credit)),
                Line::Meter { reached, right } => format!("{reached}|{}", joined(right)),
                Line::Heading(title) => format!("# {title}"),
                Line::Strip { .. } | Line::Bar(_) | Line::Tabs(_) => String::from("?"),
            })
            .collect()
    }

    /// The cover says what the recording does as its counters give it:
    /// under the lines that say it is not play, the bar at the share shown
    /// with its percentage, always four letters wide, the step and what the
    /// run does in it, the pipelines learned, the book's count, alone or
    /// against a whole book's, whether the render phases are made, the time
    /// taken and the time left, then the lines on the input and the end,
    /// and the foot. The settling at its end reads 99 per cent, and only
    /// the last step 100; a first screen the driver never saw is told so.
    #[test]
    fn says_the_progress() {
        let stages = stages();
        let (phases, shown) = stages[2];
        let said = texts(&panel(&phases, shown));
        let credit = "MADE WITH ♥ IN SRI LANKA";
        assert_eq!(
            said,
            [
                String::from("# PREPARING THE GAME'S PIPELINES"),
                String::from("This is not gameplay.|"),
                String::from("Ravana plays the game's first screens by itself,|"),
                String::from("once, to learn every pipeline it makes.|"),
                format!("{shown}| {}%", shown / 10),
                String::from("step 6 of 8 · waiting for the render phases|"),
                String::from("Pipelines learned|123,456"),
                String::from("In the book|160,012 of about 188,798"),
                String::from("Render phases made|not yet"),
                String::from("1:12 elapsed|at most 3:48 left"),
                String::from("Your keys, mouse and pads are ignored; the sound is off.|"),
                String::from("This window closes by itself, then the game starts.|"),
                format!("{}|{credit}", ravana_core::panel::BRAND),
            ]
        );
        let (notices, _) = stages[1];
        let early = texts(&panel(&notices, 85));
        assert_eq!(early[4], "85|  8%");
        assert_eq!(texts(&panel(&notices, 185))[4], "185| 18%");
        assert_eq!(early[5], "step 3 of 8 · passing any legal notices|");
        assert_eq!(early[7], "In the book|41,234");
        let (settling, shown) = stages[3];
        let late = texts(&panel(&settling, shown));
        assert_eq!(late[5], "step 7 of 8 · settling: nothing new for 0:12|");
        assert_eq!(late[8], "Render phases made|yes");
        assert_eq!(late[9], "4:59 elapsed|about 0:01 left");
        let ended = Snapshot {
            elapsed: at(317),
            ..settling
        };
        assert_eq!(texts(&panel(&ended, ended.reached()))[4], "999| 99%");
        let (unseen, shown) = stages[5];
        let going_on = texts(&panel(&unseen, shown));
        assert_eq!(
            going_on[5],
            "step 2 of 8 · first screen not seen: going on|"
        );
        let (done, shown) = stages[4];
        let closing = texts(&panel(&done, shown));
        assert_eq!(closing[4], "1000|100%");
        for shown in [0, 9, 99, 100, 999, 1_000] {
            let figure = texts(&panel(&done, shown))[4]
                .split('|')
                .nth(1)
                .map(str::len);
            assert_eq!(figure, Some(4), "the bar keeps its length at {shown}");
        }
        assert_eq!(closing[5], "step 8 of 8 · done, closing the game|");
        assert_eq!(closing[9], "5:00 elapsed|closing");
    }

    /// The cover at every stage of the recording fits each output, at the
    /// user's display's scale, at a laptop's and at a desktop's, at every
    /// size: the panel inside the output and laid in its middle, nothing of
    /// its lines in its margins, the bar gold at its left wherever any of
    /// it is filled and the track there while none is.
    #[test]
    fn fits_every_output_at_every_stage() {
        let mut kept = Vec::new();
        let mut card = Picture::default();
        let mut sheet = Picture::default();
        for (width, tall) in COVERED {
            let output = Output {
                width,
                height: tall,
                format: 28,
            };
            for (dpi, size) in [168, 144, 96]
                .into_iter()
                .flat_map(|dpi| PanelSize::ALL.map(|size| (dpi, size)))
            {
                for (progress, shown) in stages() {
                    let shown_panel = panel(&progress, shown);
                    let letters = height(&mut kept, (dpi, size), &shown_panel, output).unwrap();
                    let glyphs = letters_for(&mut kept, letters).unwrap();
                    let look = Look::of(glyphs);
                    let case =
                        format!("{width}x{tall} at {dpi} dpi, {size:?}, {:?}", progress.step);
                    let (wide, high) = look.size(&shown_panel);
                    assert!(wide <= width && high <= tall, "{case}: {wide}x{high}");
                    paint(&shown_panel, glyphs, &look, &mut card);
                    assert_eq!((card.width, card.height), (wide, high), "{case}");
                    let margin = look.margin();
                    for row in margin..high - 1 {
                        for column in (1..margin).chain(wide - margin..wide - 1) {
                            let pixel = card.pixels[usize::try_from(row * wide + column).unwrap()];
                            assert_eq!(pixel, GROUND, "{case}: ink at {column}, {row}");
                        }
                    }
                    let (top, band) = look.bands(&shown_panel).nth(4).unwrap();
                    let start: Vec<[u8; 3]> = (top..top + band)
                        .map(|row| card.pixels[usize::try_from(row * wide + margin).unwrap()])
                        .collect();
                    let filled = if shown > 0 { GOLD } else { TRACK };
                    assert!(start.contains(&filled), "{case}: the bar's start");
                    cover(&card, (width, tall), &mut sheet);
                    let left = (width - wide) / 2;
                    let first = usize::try_from(((tall - high) / 2) * width + left).unwrap();
                    assert_eq!(sheet.pixels[first], card.pixels[0], "{case}: in the middle");
                }
            }
        }
    }

    /// The cover as each output shows it at each stage of the recording,
    /// for a look by eye: with `RAVANA_PREVIEW_DIR` set, each is written
    /// there as `cover-<width>x<height>-step<n>.png` at 150 per cent, or
    /// the dots an inch `RAVANA_PREVIEW_DPI` names, and the medium size.
    #[test]
    fn previews_the_cover() {
        let Some(folder) = std::env::var_os("RAVANA_PREVIEW_DIR").map(PathBuf::from) else {
            return;
        };
        let dpi = std::env::var("RAVANA_PREVIEW_DPI")
            .ok()
            .and_then(|text| text.trim().parse::<u32>().ok())
            .unwrap_or(144);
        let mut kept = Vec::new();
        let mut card = Picture::default();
        let mut sheet = Picture::default();
        for (width, tall) in COVERED {
            let output = Output {
                width,
                height: tall,
                format: 28,
            };
            for (progress, shown) in stages() {
                let shown_panel = panel(&progress, shown);
                let letters =
                    height(&mut kept, (dpi, PanelSize::Medium), &shown_panel, output).unwrap();
                let glyphs = letters_for(&mut kept, letters).unwrap();
                paint(&shown_panel, glyphs, &Look::of(glyphs), &mut card);
                cover(&card, (width, tall), &mut sheet);
                let rgb: Vec<u8> = sheet.pixels.iter().flatten().copied().collect();
                let png = crate::output::capture::pixels::png(width, tall, &rgb);
                let name = format!("cover-{width}x{tall}-step{}.png", progress.step.number());
                std::fs::write(folder.join(name), png).unwrap();
            }
        }
    }
}
