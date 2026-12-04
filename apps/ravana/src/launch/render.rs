//! The launch screen drawn as Ravana's other views are, with the sheet
//! kit: the title with the game's build and the console, a header of the
//! card, the display, the game and its saves, then the settings, the saves
//! page or the log page, what the row chosen does, and the keys, each a
//! section of the frame. Text wraps rather than being cut and every line is
//! as wide as the frame; a console too narrow for the frame gets the
//! compact form, and a low one loses the frame's credits, then the header,
//! then what the row does, before the rest.

use std::time::SystemTime;

use ravana_core::panel::{self, Mark, Palette, Piece, Tone};
use ravana_core::sheet::{Row, Sheet};
use ravana_sys::clock::Local;

use super::logs::{Count, Log};
use super::model::{self, Row as Setting};
use super::saves::{self, Backup};
use super::{Action, Build, Opening, Page, Screen};

/// The columns of a setting's name, the space after it included.
const NAME: usize = 18;

/// Saves listed on the saves page, at most.
const SAVES_SHOWN: usize = 4;

/// What the log page says when the logs folder holds no log of the game's
/// starts.
const NO_LOGS: &str = "none yet: each start of the game writes one";

/// The months' short names.
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// How much of the screen is drawn, the most first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Parts {
    /// Every section.
    All,
    /// Every section but the header.
    Lower,
    /// The settings or the saves page's actions, and the keys.
    Bare,
    /// The row chosen and the keys.
    Least,
}

/// A piece of text in a tone.
fn piece(tone: Tone, text: impl Into<String>) -> Piece {
    (tone, text.into())
}

/// The quiet dot between facts on one line.
fn dot() -> Piece {
    piece(Tone::Quiet, " · ")
}

/// The screen's lines for a console `columns` wide and `rows` high:
/// framed, or in the compact form on a console of [`panel::NARROWEST`]
/// columns or fewer; the most of the screen that leaves the console's last
/// row free, cut only on a console too low for its least.
pub(crate) fn render(
    screen: &Screen,
    columns: usize,
    rows: usize,
    palette: &Palette,
) -> Vec<String> {
    let room = rows.saturating_sub(1).max(1);
    let width = panel::frame_width(columns);
    let inner = width.map_or_else(|| columns.saturating_sub(1).max(1), |width| width - 4);
    let draw = |parts: Parts, credits: bool| {
        let sheet = sheet(screen, parts, inner).credits(credits);
        if width.is_some() {
            sheet.framed(columns, palette)
        } else {
            sheet.compact(columns, palette)
        }
    };
    let mut lines = Vec::new();
    for (parts, credits) in [
        (Parts::All, true),
        (Parts::All, false),
        (Parts::Lower, false),
        (Parts::Bare, false),
        (Parts::Least, false),
    ] {
        lines = draw(parts, credits);
        if lines.len() <= room {
            return lines;
        }
    }
    lines.truncate(room);
    lines
}

/// The screen as a sheet of `parts`, its text `inner` columns wide.
fn sheet(screen: &Screen, parts: Parts, inner: usize) -> Sheet {
    let (words, header, blocks) = match screen.page {
        Page::Settings => (
            "ready to play",
            settings_header(screen),
            vec![setting_rows(screen, parts)],
        ),
        Page::Saves => (
            "saves",
            saves_header(screen),
            match parts {
                Parts::All | Parts::Lower => vec![saves_rows(screen), action_rows(screen, parts)],
                Parts::Bare | Parts::Least => vec![action_rows(screen, parts)],
            },
        ),
        Page::Log => (
            "logs",
            log_header(screen),
            match parts {
                Parts::All | Parts::Lower if screen.logs.listed.is_empty() => vec![
                    vec![Row::item(Mark::Waiting, NO_LOGS, "")],
                    opening_rows(screen, parts),
                ],
                Parts::All | Parts::Lower | Parts::Bare | Parts::Least => {
                    vec![opening_rows(screen, parts)]
                }
            },
        ),
    };
    let mut sheet = Sheet::new(words).context(&context(screen));
    if parts == Parts::All {
        for (label, value) in header {
            sheet = sheet.label(label, value);
        }
    }
    for rows in blocks {
        sheet = sheet.block(rows);
    }
    if matches!(parts, Parts::All | Parts::Lower) {
        sheet = sheet.block(about_rows(screen, inner));
    }
    sheet.block(vec![keys(screen)])
}

/// The title's context: the game's build once read, and the console.
fn context(screen: &Screen) -> String {
    let build = match &screen.build {
        Build::Read { words, .. } => words.as_str(),
        Build::Reading | Build::Unread => "",
    };
    [build, screen.config.console.name()]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" · ")
}

/// The settings page's header: the card, the display, the game and its
/// saves.
fn settings_header(screen: &Screen) -> Vec<(&'static str, Vec<Piece>)> {
    let pc = &screen.pc;
    let graphics = match &pc.card {
        Some(card) => {
            let mut value = vec![piece(Tone::Plain, card.as_str())];
            if let Some(gigabytes) = pc.card_gigabytes() {
                value.push(dot());
                value.push(piece(Tone::Plain, format!("{gigabytes} GB")));
            }
            if let Some(driver) = &pc.driver {
                value.push(dot());
                value.push(piece(Tone::Plain, format!("driver {driver}")));
            }
            value
        }
        None => vec![piece(Tone::Quiet, "no graphics card found")],
    };
    let display = match (pc.display, pc.refresh) {
        (Some((width, height)), Some(hertz)) => vec![
            piece(Tone::Plain, format!("{width}x{height}")),
            dot(),
            piece(Tone::Plain, format!("{hertz:.0} Hz")),
        ],
        (Some((width, height)), None) => vec![piece(Tone::Plain, format!("{width}x{height}"))],
        (None, _) => vec![piece(Tone::Quiet, "none found")],
    };
    let game = match &screen.game {
        Some(game) => vec![piece(Tone::Plain, game.folder.as_str())],
        None => vec![piece(
            Tone::Warning,
            format!("none found: {}", crate::words::FIX),
        )],
    };
    let saves = match screen.shelf.saves.first() {
        Some(newest) => {
            let count = u64::try_from(screen.shelf.saves.len()).unwrap_or(u64::MAX);
            let mut value = vec![piece(Tone::Plain, panel::counted(count, "save", "saves"))];
            if let Some(when) = newest
                .written
                .and_then(|written| when_words(written, screen.today))
            {
                value.push(dot());
                value.push(piece(Tone::Plain, format!("last written {when}")));
            }
            value
        }
        None if screen.game.is_none() => vec![piece(Tone::Quiet, "none: the game was not found")],
        None => vec![piece(
            Tone::Quiet,
            "none yet: the game makes them as it plays",
        )],
    };
    vec![
        ("graphics", graphics),
        ("display", display),
        ("game", game),
        ("saves", saves),
    ]
}

/// The settings, or the one chosen alone for [`Parts::Least`]: a mark when
/// chosen, the name, the value between marks that say it changes when
/// chosen, and what it comes to quietly on the right; what this build
/// cannot honour yet is quiet and has no marks.
fn setting_rows(screen: &Screen, parts: Parts) -> Vec<Row> {
    let here = screen.here();
    Setting::ALL
        .iter()
        .enumerate()
        .filter(|&(index, _)| parts != Parts::Least || index == screen.row)
        .map(|(index, &row)| {
            let chosen = index == screen.row;
            let honoured = row.honoured(screen.runtime);
            let shown = model::shown(row, &screen.config, here);
            let name = format!("{:<NAME$}", row.label());
            let mut text = vec![if chosen {
                piece(Tone::Accent, "» ")
            } else {
                piece(Tone::Plain, "  ")
            }];
            match (chosen, honoured) {
                (true, true) => {
                    text.push(piece(Tone::Bold, name));
                    text.push(piece(Tone::Accent, format!("< {} >", shown.value)));
                }
                (false, true) => {
                    text.push(piece(Tone::Plain, name));
                    text.push(piece(Tone::Plain, format!("  {}", shown.value)));
                }
                (_, false) => {
                    text.push(piece(Tone::Quiet, name));
                    text.push(piece(Tone::Quiet, format!("  {}", shown.value)));
                }
            }
            Row::line(text, &shown.note)
        })
        .collect()
}

/// What the row chosen does, or the news when there is any, each line of
/// it a row of its own so that it runs flush, as many lines as the longest
/// of what the page's rows do takes `inner` columns wide, so the frame
/// keeps its height as the choice moves.
fn about_rows(screen: &Screen, inner: usize) -> Vec<Row> {
    let (chosen, texts) = abouts(screen);
    let (tone, text) = match &screen.news {
        Some((tone, text)) => (*tone, text.as_str()),
        None => (Tone::Quiet, chosen.as_str()),
    };
    let tallest = texts
        .iter()
        .chain([&chosen])
        .map(|text| panel::wrap(text, inner).len())
        .max()
        .unwrap_or(1);
    let lines = panel::wrap(text, inner);
    let taken = lines.len();
    let mut rows: Vec<Row> = lines
        .into_iter()
        .map(|line| Row::text(vec![piece(tone, line)]))
        .collect();
    if rows.is_empty() {
        rows.push(Row::text(vec![piece(tone, text)]));
    }
    rows.extend((taken..tallest).map(|_| Row::text(Vec::new())));
    rows
}

/// What the row chosen on the page shown does, and what each of the
/// page's rows does; on the log page, each log's also as it reads while
/// it is counted, so the frame keeps its height as the counts come.
fn abouts(screen: &Screen) -> (String, Vec<String>) {
    match screen.page {
        Page::Settings => (
            Setting::ALL
                .get(screen.row)
                .map_or_else(String::new, |row| row.about().to_owned()),
            Setting::ALL
                .iter()
                .map(|row| row.about().to_owned())
                .collect(),
        ),
        Page::Saves => {
            let actions = screen.actions();
            (
                actions
                    .get(screen.action)
                    .map_or_else(String::new, |action| {
                        action_about(*action, screen.armed.is_some()).to_owned()
                    }),
                actions
                    .iter()
                    .map(|action| action_about(*action, false).to_owned())
                    .collect(),
            )
        }
        Page::Log => {
            let openings = screen.openings();
            let counting = screen
                .logs
                .listed
                .iter()
                .map(|log| log_about(log, &Count::Counting));
            (
                openings
                    .get(screen.opening)
                    .map_or_else(String::new, |opening| opening_about(screen, *opening)),
                openings
                    .iter()
                    .map(|opening| opening_about(screen, *opening))
                    .chain(counting)
                    .collect(),
            )
        }
    }
}

/// The keys at the foot: those that do the most first, and how to move
/// quietly on the right.
fn keys(screen: &Screen) -> Row {
    let key = |name: &str, does: &str, last: bool| {
        [
            piece(Tone::Bold, name),
            piece(
                Tone::Quiet,
                if last {
                    format!(" {does}")
                } else {
                    format!(" {does} · ")
                },
            ),
        ]
    };
    match screen.page {
        Page::Settings => Row::line(
            [
                key("Enter", "play", false),
                key("Esc", "quit", false),
                key("S", "saves", false),
                key("L", "log", false),
                key("R", "reset", true),
            ]
            .concat(),
            "arrows choose and change",
        ),
        Page::Saves => Row::line(
            [key("Enter", "do", false), key("Esc", "back", true)].concat(),
            "arrows choose",
        ),
        Page::Log => Row::line(
            [key("Enter", "open", false), key("Esc", "back", true)].concat(),
            "arrows choose",
        ),
    }
}

/// A row of a page's list: marked when `chosen`, its `text` bold then,
/// and `detail` quietly on the right.
fn choice(chosen: bool, text: String, detail: &str) -> Row {
    let pieces = if chosen {
        vec![piece(Tone::Accent, "» "), piece(Tone::Bold, text)]
    } else {
        vec![piece(Tone::Plain, "  "), piece(Tone::Plain, text)]
    };
    Row::line(pieces, detail)
}

/// The log page's header: the folder the logs are in.
fn log_header(screen: &Screen) -> Vec<(&'static str, Vec<Piece>)> {
    vec![(
        "logs",
        vec![piece(
            Tone::Plain,
            crate::words::shown_path(&screen.config.logs_dir()),
        )],
    )]
}

/// What the log page offers, or the one chosen alone for
/// [`Parts::Least`]: each log listed to open, by when it was written, with
/// its size on the right, and the logs folder.
fn opening_rows(screen: &Screen, parts: Parts) -> Vec<Row> {
    screen
        .openings()
        .iter()
        .enumerate()
        .filter(|&(index, _)| parts != Parts::Least || index == screen.opening)
        .map(|(index, opening)| {
            let (text, detail) = match opening {
                Opening::Log(at) => screen
                    .logs
                    .listed
                    .get(*at)
                    .map_or_else(Default::default, |log| log_words(log, screen.today)),
                Opening::Folder => (String::from("open the logs folder"), String::new()),
            };
            choice(index == screen.opening, text, &detail)
        })
        .collect()
}

/// A log as the log page lists it: when it was written, or its name when
/// that is not known, and its size.
fn log_words(log: &Log, today: Option<Local>) -> (String, String) {
    let when = log
        .written
        .and_then(|written| when_words(written, today))
        .unwrap_or_else(|| log.name());
    (format!("open {when}"), panel::bytes(log.size))
}

/// What `opening` on the log page does: for a log, with its warnings and
/// errors as far as they are counted.
fn opening_about(screen: &Screen, opening: Opening) -> String {
    match opening {
        Opening::Log(at) => screen
            .logs
            .listed
            .get(at)
            .map_or_else(String::new, |log| log_about(log, &log.count)),
        Opening::Folder => String::from("Opens the folder of Ravana's logs in File Explorer."),
    }
}

/// What opening `log` does, and its warnings and errors as `count` has
/// them.
fn log_about(log: &Log, count: &Count) -> String {
    let held = match count {
        Count::Counting => String::from("Its warnings and errors are being counted."),
        Count::Counted {
            warnings: 0,
            errors: 0,
        } => String::from("It holds no warnings or errors."),
        Count::Counted { warnings, errors } => format!(
            "It holds {} and {}.",
            panel::counted(*warnings, "warning", "warnings"),
            panel::counted(*errors, "error", "errors")
        ),
        Count::Unread(why) => format!("Its warnings and errors were not counted: {why}."),
    };
    format!("Opens {} in Notepad. {held}", log.name())
}

/// The saves page's header: where the saves, the game's storage and the
/// backups are.
fn saves_header(screen: &Screen) -> Vec<(&'static str, Vec<Piece>)> {
    if screen.game.is_none() {
        return vec![(
            "saves",
            vec![piece(Tone::Warning, "none: the game was not found")],
        )];
    }
    let shown = |path: &std::path::Path| piece(Tone::Plain, crate::words::shown_path(path));
    let places = &screen.shelf.places;
    places
        .parts
        .iter()
        .map(|part| (part.name, vec![shown(&part.folder)]))
        .chain(std::iter::once(("backups", vec![shown(&places.backups)])))
        .collect()
}

/// The saves now, newest first: their names, and their sizes and when they
/// were written on the right.
fn saves_rows(screen: &Screen) -> Vec<Row> {
    let saves = &screen.shelf.saves;
    if saves.is_empty() {
        return vec![Row::item(
            Mark::Waiting,
            "none yet: the game makes them as it plays",
            "",
        )];
    }
    let mut rows: Vec<Row> = saves
        .iter()
        .take(SAVES_SHOWN)
        .map(|save| {
            let mut detail = panel::bytes(save.size);
            if let Some(when) = save
                .written
                .and_then(|written| when_words(written, screen.today))
            {
                detail.push_str(" · ");
                detail.push_str(&when);
            }
            Row::item(Mark::Done, &save.name, &detail)
        })
        .collect();
    if saves.len() > SAVES_SHOWN {
        rows.push(Row::text(vec![piece(
            Tone::Quiet,
            format!("  and {} more", saves.len() - SAVES_SHOWN),
        )]));
    }
    rows
}

/// What the saves page offers, or the one chosen alone for
/// [`Parts::Least`]: backing up, each backup to bring back with how it was
/// made, and the saves' folder.
fn action_rows(screen: &Screen, parts: Parts) -> Vec<Row> {
    screen
        .actions()
        .iter()
        .enumerate()
        .filter(|&(index, _)| parts != Parts::Least || index == screen.action)
        .map(|(index, action)| {
            let (text, detail) = match action {
                Action::BackUp => (String::from("back up the saves now"), String::new()),
                Action::BringBack(at) => screen
                    .shelf
                    .copies
                    .get(*at)
                    .map_or_else(Default::default, |backup| {
                        backup_words(backup, screen.today)
                    }),
                Action::Open => (String::from("open the saves folder"), String::new()),
            };
            choice(index == screen.action, text, &detail)
        })
        .collect()
}

/// What `action` on the saves page does; for a backup to bring back,
/// asking for Enter again once `armed`.
fn action_about(action: Action, armed: bool) -> &'static str {
    match action {
        Action::BackUp => {
            "Copies the game's saves and settings to a new dated backup. Nothing is removed."
        }
        Action::BringBack(_) if armed => {
            "Press Enter again to bring this backup back. The saves there now are backed up first."
        }
        Action::BringBack(_) => {
            "Puts this backup's saves and settings in place of the game's. What is there now is backed up first."
        }
        Action::Open => "Opens the folder of the game's saves in File Explorer.",
    }
}

/// A backup as the saves page lists it: when it was made, then how and
/// with how many saves.
fn backup_words(backup: &Backup, today: Option<Local>) -> (String, String) {
    let how = match backup.how.as_str() {
        saves::AUTOMATIC => "before a start",
        saves::BEFORE => "before one was brought back",
        _ => "asked for",
    };
    let count = u64::try_from(backup.saves).unwrap_or(u64::MAX);
    (
        format!("bring back {}", day_words(backup.made, today)),
        format!("{how} · {}", panel::counted(count, "save", "saves")),
    )
}

/// When `moment` was, as people say it: today 14:37, yesterday 18:02, 2
/// Dec 14:37, or 2 Dec 2025 in another year.
fn when_words(moment: SystemTime, today: Option<Local>) -> Option<String> {
    ravana_sys::clock::local(moment).map(|at| day_words(at, today))
}

/// The days from a fixed day to `at`'s, on the calendar people use.
fn day_number(at: Local) -> i64 {
    let month = i64::from(at.month);
    let year = i64::from(at.year) - i64::from(month <= 2);
    let era = year.div_euclid(400);
    let of_era = year - era * 400;
    let of_year = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + i64::from(at.day) - 1;
    era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year
}

/// `at` in words against `today`.
fn day_words(at: Local, today: Option<Local>) -> String {
    let time = format!("{:02}:{:02}", at.hour, at.minute);
    let month = MONTHS
        .get(usize::from(at.month.saturating_sub(1)))
        .copied()
        .unwrap_or("");
    let days = today.map(|today| day_number(today) - day_number(at));
    match (today, days) {
        (_, Some(0)) => format!("today {time}"),
        (_, Some(1)) => format!("yesterday {time}"),
        (Some(today), _) if today.year == at.year => format!("{} {month} {time}", at.day),
        _ => format!("{} {month} {}", at.day, at.year),
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, UNIX_EPOCH};

    use ravana_core::panel::{
        COLOURED, Glyphs, NARROWEST, PLAIN, WIDEST, square_glyph, stray_glyphs, visible_width,
    };
    use ravana_sys::clock::Local;

    use super::{abouts, day_words, log_words, render};
    use crate::launch::logs::{Count, Log, Logs};
    use crate::launch::tests::screen;
    use crate::launch::{Build, Page, Screen};

    /// A moment in December 2026, on `day` at `hour`.
    fn on(day: u16, hour: u16) -> Local {
        Local {
            year: 2026,
            month: 12,
            day,
            hour,
            minute: 7,
            second: 0,
        }
    }

    /// `line` without its colour codes.
    fn visible(line: &str) -> String {
        let mut out = String::new();
        let mut escaped = false;
        for glyph in line.chars() {
            match (escaped, glyph) {
                (false, '\x1b') => escaped = true,
                (true, glyph) if glyph.is_ascii_alphabetic() => escaped = false,
                (true, _) => {}
                (false, glyph) => out.push(glyph),
            }
        }
        out
    }

    /// `screen` on its log page, today the day the newest of its three
    /// logs was written: that one counted, the next being counted, and the
    /// oldest unread for a reason long enough to wrap.
    fn logged(mut screen: Screen) -> Screen {
        let at = |seconds: u64| Some(UNIX_EPOCH + Duration::from_secs(seconds));
        let folder = screen.config.logs_dir();
        let log = |name: &str, size: u64, seconds: u64, count: Count| Log {
            path: folder.join(name),
            size,
            written: at(seconds),
            count,
        };
        screen.page = Page::Log;
        screen.today = at(1_796_202_279).and_then(ravana_sys::clock::local);
        screen.logs = Logs::shown(vec![
            log(
                "game-1796202279.log",
                1_234_567,
                1_796_202_279,
                Count::Counted {
                    warnings: 3,
                    errors: 1,
                },
            ),
            log(
                "game-1796115000.log",
                48_213,
                1_796_115_000,
                Count::Counting,
            ),
            log(
                "game-1795000000.log",
                512,
                1_795_000_000,
                Count::Unread(String::from(
                    "The process cannot access the file because it is being used by another process. (os error 32)",
                )),
            ),
        ]);
        screen
    }

    /// Every word of `texts` is on `screen` at every width from 40 columns
    /// to 110, framed or compact.
    fn drawn_whole(screen: &Screen, texts: &[String]) {
        let words: Vec<&str> = texts
            .iter()
            .flat_map(|text| text.split(' '))
            .filter(|word| !word.is_empty())
            .collect();
        for columns in 40..=110 {
            let drawn: String = render(screen, columns, 80, &PLAIN)
                .iter()
                .map(|line| visible(line))
                .collect::<Vec<_>>()
                .join(" ");
            for word in &words {
                assert!(drawn.contains(word), "{columns}: {word}");
            }
        }
    }

    /// The settings page of the laptop this was tested on, 80 columns wide
    /// and without colour.
    const DRAWN: &str = "\
╭──────────────────────────────────────────────────────────────────────────────╮
│ RAVANA 1.0.0 · ready to play                         1.0.2.1 · Xbox Series X │
├──────────────────────────────────────────────────────────────────────────────┤
│ graphics  NVIDIA GeForce RTX 5070 Laptop GPU · 8 GB · driver 591.44          │
│ display   2560x1600 · 240 Hz                                                 │
│ game      D:\\Games\\MyDump                                                    │
│ saves     none yet: the game makes them as it plays                          │
├──────────────────────────────────────────────────────────────────────────────┤
│   preset              recommended                      not in this build yet │
│   upscaling           auto                             not in this build yet │
│   frame generation    off                              not in this build yet │
│   frame rate          30 a second                      not in this build yet │
│ » display           < fullscreen >                                           │
│   output              auto                        2560x1440 for this display │
│   textures            auto                       on demand on this 8 GB card │
│   card memory         auto                                 8 GB on this card │
│   dark areas          0.8                                   Ravana's default │
│   console             Xbox Series X                                          │
│   pipelines           built before play                                      │
├──────────────────────────────────────────────────────────────────────────────┤
│ Fullscreen sends frames straight to the display, so a laptop's panel can     │
│ switch to the graphics card. A window keeps the desktop around the game.     │
├──────────────────────────────────────────────────────────────────────────────┤
│ Enter play · Esc quit · S saves · L log · R reset   arrows choose and change │
├──────────────────────────────────────────────────────────────────────────────┤
│ Released under GPL-3.0 license                      Made with ♥ in Sri Lanka │
╰──────────────────────────────────────────────────────────────────────────────╯";

    /// The settings page is drawn whole: the header, every setting with
    /// what it comes to, what this build lacks quiet, the one chosen
    /// marked, what it does, the keys and the credits.
    #[test]
    fn draws_the_settings_page() {
        let lines = render(&screen(), 81, 40, &PLAIN);
        assert_eq!(lines.join("\n"), DRAWN);
    }

    /// Every line of `screen` is the frame's width at every width a frame
    /// takes, coloured or not, and keeps to the glyphs every console font
    /// has once drawn in the square set.
    fn aligned(screen: &Screen) {
        for width in NARROWEST..=WIDEST {
            for palette in [&COLOURED, &PLAIN] {
                for line in &render(screen, width + 1, 60, palette) {
                    assert_eq!(visible_width(line), width, "{width}: {line}");
                    let square = Glyphs::Square.draw(&visible(line));
                    assert!(square.chars().all(square_glyph), "{square}");
                }
            }
        }
    }

    /// Every page's lines align, read or still reading the build, the log
    /// page empty and with each of its logs chosen; and the sources draw
    /// only glyphs of the rounded set.
    #[test]
    fn lines_align() {
        for page in [Page::Settings, Page::Saves, Page::Log] {
            for reading in [false, true] {
                let mut screen = screen();
                screen.page = page;
                if reading {
                    screen.build = Build::Reading;
                    screen.news = Some((
                        ravana_core::panel::Tone::Failed,
                        String::from(
                            "Not saved: a reason long enough to take more than one line at the narrowest frame",
                        ),
                    ));
                }
                aligned(&screen);
            }
        }
        let mut logged = logged(screen());
        for opening in 0..logged.openings().len() {
            logged.opening = opening;
            aligned(&logged);
        }
        for source in [
            include_str!("mod.rs"),
            include_str!("logs.rs"),
            include_str!("model.rs"),
            include_str!("render.rs"),
            include_str!("saves.rs"),
        ] {
            assert_eq!(stray_glyphs(source), Vec::<char>::new());
        }
    }

    /// Every word of every setting, its value and what it comes to, and of
    /// what the row chosen does, is on the screen at every width, framed or
    /// compact, as is every word of each log's row and of what opening the
    /// one chosen does: text wraps and is never cut.
    #[test]
    fn never_cuts() {
        let mut screen = screen();
        for row in 0..super::Setting::ALL.len() {
            screen.row = row;
            let setting = super::Setting::ALL[row];
            let shown = super::model::shown(setting, &screen.config, screen.here());
            let texts =
                [setting.label(), &shown.value, &shown.note, setting.about()].map(str::to_owned);
            drawn_whole(&screen, &texts);
        }
        let mut screen = logged(screen);
        for opening in 0..screen.openings().len() {
            screen.opening = opening;
            let mut texts = vec![abouts(&screen).0];
            for log in &screen.logs.listed {
                let (text, size) = log_words(log, screen.today);
                texts.extend([text, size]);
            }
            drawn_whole(&screen, &texts);
        }
    }

    /// A console too narrow for a frame gets the compact form, unframed and
    /// clear of its last column, on every page; a low one loses the frame's
    /// credits first, keeping its plain bottom edge, then the header, then
    /// what the row does, and keeps the settings or the logs, and the keys.
    #[test]
    fn fits_the_console() {
        let logged = logged(screen());
        let screen = screen();
        for columns in 30..=64 {
            for line in render(&screen, columns, 60, &COLOURED)
                .into_iter()
                .chain(render(&logged, columns, 60, &COLOURED))
            {
                assert!(visible_width(&line) < columns, "{columns}: {line}");
                assert!(!line.contains('│') && !line.contains('╭'), "{line}");
            }
        }
        let credited = |lines: &[String]| lines.iter().any(|line| line.contains("Released under"));
        let full = render(&screen, 81, 40, &PLAIN);
        assert_eq!(full.len(), 27);
        assert!(credited(&full));
        let whole = render(&screen, 81, 27, &PLAIN);
        assert_eq!(whole.len(), 25);
        assert!(!credited(&whole));
        assert_eq!(whole[..24], full[..24]);
        assert_eq!(whole.last(), full.last());
        let lower = render(&screen, 81, 25, &PLAIN);
        assert_eq!(lower.len(), 20);
        assert!(!lower.iter().any(|line| line.contains("graphics  ")));
        assert!(lower.iter().any(|line| line.contains("laptop's panel")));
        assert!(!credited(&lower));
        let bare = render(&screen, 81, 20, &PLAIN);
        assert_eq!(bare.len(), 17);
        assert!(bare.iter().any(|line| line.contains("pipelines")));
        assert!(bare.iter().any(|line| line.contains("Enter play")));
        let least = render(&screen, 81, 9, &PLAIN);
        assert_eq!(least.len(), 7);
        assert!(least.iter().any(|line| line.contains("< fullscreen >")));
        let full = render(&logged, 81, 40, &PLAIN);
        assert!(full.iter().any(|line| line.contains(r"Ravana\logs")));
        let whole = render(&logged, 81, full.len(), &PLAIN);
        assert_eq!(whole.len(), full.len() - 2);
        assert!(whole.iter().any(|line| line.contains(r"Ravana\logs")));
        assert!(!credited(&whole));
        let lower = render(&logged, 81, whole.len(), &PLAIN);
        assert_eq!(lower.len(), whole.len() - 2);
        assert!(!lower.iter().any(|line| line.contains(r"Ravana\logs")));
        assert!(lower.iter().any(|line| line.contains("in Notepad")));
        let bare = render(&logged, 81, lower.len(), &PLAIN);
        assert!(!bare.iter().any(|line| line.contains("in Notepad")));
        assert!(
            bare.iter()
                .any(|line| line.contains("open the logs folder"))
        );
        assert!(bare.iter().any(|line| line.contains("Enter open")));
        let least = render(&logged, 81, bare.len(), &PLAIN);
        assert_eq!(least.len(), 7);
        assert!(least.iter().any(|line| line.contains("» open today")));
        assert!(!least.iter().any(|line| line.contains("logs folder")));
    }

    /// The log page lists the newest logs by when they were written, with
    /// their sizes and the logs folder after them; says what the log chosen
    /// holds of warnings and errors, and what its keys do; and with no log,
    /// says none is there yet.
    #[test]
    fn draws_the_log_page() {
        let mut empty = screen();
        empty.page = Page::Log;
        let mut screen = logged(screen());
        let text = render(&screen, 81, 40, &PLAIN).join("\n");
        assert!(text.contains("RAVANA 1.0.0 · logs"), "{text}");
        assert!(text.contains(r"Ravana\logs"), "{text}");
        let listed: Vec<(String, String)> = screen
            .logs
            .listed
            .iter()
            .map(|log| log_words(log, screen.today))
            .collect();
        assert!(listed[0].0.starts_with("open today "), "{listed:?}");
        assert_eq!(
            listed
                .iter()
                .map(|(_, size)| size.as_str())
                .collect::<Vec<_>>(),
            ["1.2 MiB", "47.1 KiB", "512 B"]
        );
        assert!(text.contains(&format!("» {}", listed[0].0)), "{text}");
        for (when, size) in &listed {
            assert!(text.contains(when.as_str()), "{text}");
            assert!(text.contains(&format!("{size} │")), "{text}");
        }
        assert!(text.contains("  open the logs folder"), "{text}");
        assert!(
            text.contains("Opens game-1796202279.log in Notepad. It holds 3 warnings and 1 error."),
            "{text}"
        );
        assert!(text.contains("Enter open · Esc back"), "{text}");
        screen.opening = 1;
        assert!(abouts(&screen).0.ends_with("are being counted."));
        screen.opening = 3;
        assert_eq!(
            abouts(&screen).0,
            "Opens the folder of Ravana's logs in File Explorer."
        );
        let text = render(&empty, 81, 40, &PLAIN).join("\n");
        assert!(
            text.contains("· none yet: each start of the game writes one"),
            "{text}"
        );
        assert!(text.contains("» open the logs folder"), "{text}");
    }

    /// The saves page lists the saves, what can be done, and asks for a
    /// second Enter before a backup is brought back.
    #[test]
    fn draws_the_saves_page() {
        let mut screen = screen();
        screen.page = Page::Saves;
        let lines: Vec<String> = render(&screen, 81, 40, &PLAIN);
        let text = lines.join("\n");
        assert!(text.contains("RAVANA 1.0.0 · saves"), "{text}");
        assert!(
            text.contains("· none yet: the game makes them as it plays"),
            "{text}"
        );
        assert!(text.contains("» back up the saves now"), "{text}");
        assert!(text.contains("open the saves folder"), "{text}");
        assert!(text.contains("backups   "), "{text}");
        assert!(text.contains("Enter do · Esc back"), "{text}");
    }

    /// Days read as people say them, across the turn of a month and a
    /// year.
    #[test]
    fn says_when() {
        assert_eq!(day_words(on(2, 14), Some(on(2, 20))), "today 14:07");
        assert_eq!(day_words(on(1, 9), Some(on(2, 20))), "yesterday 09:07");
        assert_eq!(day_words(on(28, 9), Some(on(2, 20))), "28 Dec 09:07");
        let new_year = Local {
            year: 2027,
            month: 1,
            day: 1,
            ..on(1, 8)
        };
        assert_eq!(day_words(on(31, 23), Some(new_year)), "yesterday 23:07");
        assert_eq!(day_words(on(30, 23), Some(new_year)), "30 Dec 2026");
        let march = Local {
            month: 3,
            day: 1,
            ..on(1, 8)
        };
        let february = Local {
            month: 2,
            day: 28,
            ..on(1, 8)
        };
        assert_eq!(day_words(february, Some(march)), "yesterday 08:07");
        assert_eq!(day_words(on(2, 14), None), "2 Dec 2026");
    }
}
