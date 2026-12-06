//! The launch screen drawn as Ravana's other views are, with the sheet
//! kit: the title with the game's build and the console, a header of the
//! card, the display, the game and its saves, then the settings and the
//! downloads under them, the saves page or the log page, what the row
//! chosen does, and the keys, each a section of the frame. Text wraps
//! rather than being cut and every line is as wide as the frame, which is
//! as wide as the console allows; a console too narrow for the frame gets
//! the compact form, and a low one loses the header, then what the row
//! does, then the page's list, keeping the credits, which go only when not
//! even the row chosen and the keys fit with them. The frame takes the
//! console's height too: the page's list grows by empty rows, so that the
//! keys and the credits sit on its last rows.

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
/// row free, cut only on a console too low for its least. A frame fills
/// every row above that last one, the page's list growing by the rows the
/// rest leaves.
pub(crate) fn render(
    screen: &Screen,
    columns: usize,
    rows: usize,
    palette: &Palette,
) -> Vec<String> {
    let room = rows.saturating_sub(1).max(1);
    let width = panel::frame_width(columns);
    let inner = width.map_or_else(|| columns.saturating_sub(1).max(1), |width| width - 4);
    let draw = |parts: Parts, credits: bool, spare: usize| {
        let sheet = sheet(screen, parts, inner, spare).credits(credits);
        if width.is_some() {
            sheet.framed(columns, palette)
        } else {
            sheet.compact(columns, palette)
        }
    };
    let mut lines = Vec::new();
    for (parts, credits) in [
        (Parts::All, true),
        (Parts::Lower, true),
        (Parts::Bare, true),
        (Parts::Least, true),
        (Parts::Least, false),
    ] {
        lines = draw(parts, credits, 0);
        if lines.len() <= room {
            return match width {
                Some(_) if lines.len() < room => draw(parts, credits, room - lines.len()),
                _ => lines,
            };
        }
    }
    lines.truncate(room);
    lines
}

/// The screen as a sheet of `parts`, its text `inner` columns wide, the
/// page's list, its last block that holds any row, grown by `spare` empty
/// rows.
fn sheet(screen: &Screen, parts: Parts, inner: usize, spare: usize) -> Sheet {
    let (words, header, mut blocks) = match screen.page {
        Page::Settings => (
            "ready to play",
            settings_header(screen),
            setting_blocks(screen, parts),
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
    blocks.retain(|rows| !rows.is_empty());
    if let Some(list) = blocks.last_mut() {
        list.extend(std::iter::repeat_n(Row::text(Vec::new()), spare));
    }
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

/// The settings, then the downloads in a block of their own; for
/// [`Parts::Least`], the row chosen alone in its block and the other block
/// empty.
fn setting_blocks(screen: &Screen, parts: Parts) -> Vec<Vec<Row>> {
    let here = screen.here();
    let mut blocks = vec![Vec::new(), Vec::new()];
    for (index, &row) in Setting::ALL.iter().enumerate() {
        let chosen = index == screen.row;
        if parts == Parts::Least && !chosen {
            continue;
        }
        let shown = model::shown(row, &screen.config, here);
        let block = usize::from(matches!(row, Setting::Get(_)));
        blocks[block].push(setting_row(row, chosen, &shown));
    }
    blocks
}

/// The row of `row`, which reads as `shown`: a mark when `chosen`, the
/// name, the value, and what it comes to quietly on the right. A chosen
/// setting's value sits between marks that say the arrows change it; a
/// chosen download's is bold, as Enter acts on it and the arrows do not;
/// what this build cannot honour yet is quiet and has no marks.
fn setting_row(row: Setting, chosen: bool, shown: &model::Shown) -> Row {
    let name = format!("{:<NAME$}", row.label());
    let mut text = vec![if chosen {
        piece(Tone::Accent, "» ")
    } else {
        piece(Tone::Plain, "  ")
    }];
    match (chosen, row.honoured(), matches!(row, Setting::Get(_))) {
        (true, true, false) => {
            text.push(piece(Tone::Bold, name));
            text.push(piece(Tone::Accent, format!("< {} >", shown.value)));
        }
        (true, true, true) => {
            text.push(piece(Tone::Bold, name));
            text.push(piece(Tone::Bold, format!("  {}", shown.value)));
        }
        (false, true, _) => {
            text.push(piece(Tone::Plain, name));
            text.push(piece(Tone::Plain, format!("  {}", shown.value)));
        }
        (_, false, _) => {
            text.push(piece(Tone::Quiet, name));
            text.push(piece(Tone::Quiet, format!("  {}", shown.value)));
        }
    }
    Row::line(text, &shown.note)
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
/// quietly on the right. On the settings page Enter fetches the download
/// chosen when its files are not here, and the arrows change no
/// download.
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
                key(
                    "Enter",
                    if screen.fetches().is_some() {
                        "fetch"
                    } else {
                        "play"
                    },
                    false,
                ),
                key("Esc", "quit", false),
                key("S", "saves", false),
                key("L", "log", false),
                key("R", "reset", true),
            ]
            .concat(),
            match Setting::ALL.get(screen.row) {
                Some(Setting::Get(_)) => "arrows choose",
                _ => "arrows choose and change",
            },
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
        COLOURED, Glyphs, NARROWEST, PLAIN, square_glyph, stray_glyphs, visible_width,
    };
    use ravana_sys::clock::Local;

    use super::{Parts, abouts, day_words, log_words, render};
    use crate::get::Extra;
    use crate::guard::widths;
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
    /// to 128 and at each wider one [`widths`] gives, framed or compact.
    fn drawn_whole(screen: &Screen, texts: &[String]) {
        let words: Vec<&str> = texts
            .iter()
            .flat_map(|text| text.split(' '))
            .filter(|word| !word.is_empty())
            .collect();
        for columns in (40..NARROWEST).chain(widths()) {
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

    /// The settings page of the laptop this was tested on, 80 columns wide,
    /// at its own height and without colour.
    const DRAWN: &str = "\
╭──────────────────────────────────────────────────────────────────────────────╮
│ RAVANA 1.0.0 · ready to play                         1.0.2.1 · Xbox Series X │
├──────────────────────────────────────────────────────────────────────────────┤
│ graphics  NVIDIA GeForce RTX 5070 Laptop GPU · 8 GB · driver 591.44          │
│ display   2560x1600 · 240 Hz                                                 │
│ game      D:\\Games\\MyDump                                                    │
│ saves     none yet: the game makes them as it plays                          │
├──────────────────────────────────────────────────────────────────────────────┤
│   preset              as the console                   not in this build yet │
│ » upscaling         < the game's own >                                       │
│   frame generation    off                                                    │
│   frame rate          30 a second                             as the console │
│   display             fullscreen                                             │
│   output              auto                        2560x1440 for this display │
│   textures            auto                             not in this build yet │
│   card memory         auto                                 8 GB on this card │
│   dark areas          0.8                                   Ravana's default │
│   console             Xbox Series X                                          │
│   pipelines           built before play                                      │
├──────────────────────────────────────────────────────────────────────────────┤
│   get DLSS            not here                Enter fetches it (about 67 MB) │
│   get FSR             not here                Enter fetches it (about 83 MB) │
│   get D3D12           not here                 Enter fetches it (about 3 MB) │
├──────────────────────────────────────────────────────────────────────────────┤
│ DLSS draws the scene smaller and NVIDIA's model rebuilds the detail at the   │
│ output's size; the game's own upscaler is the one the console uses.          │
├──────────────────────────────────────────────────────────────────────────────┤
│ Enter play · Esc quit · S saves · L log · R reset   arrows choose and change │
├──────────────────────────────────────────────────────────────────────────────┤
│ Released under GPL-3.0 license                      Made with ♥ in Sri Lanka │
╰──────────────────────────────────────────────────────────────────────────────╯";

    /// The settings page of [`DRAWN`] with DLSS fetched and the row that
    /// fetches FSR chosen: what FSR is, and Enter fetching it.
    const FETCHING: &str = "\
╭──────────────────────────────────────────────────────────────────────────────╮
│ RAVANA 1.0.0 · ready to play                         1.0.2.1 · Xbox Series X │
├──────────────────────────────────────────────────────────────────────────────┤
│ graphics  NVIDIA GeForce RTX 5070 Laptop GPU · 8 GB · driver 591.44          │
│ display   2560x1600 · 240 Hz                                                 │
│ game      D:\\Games\\MyDump                                                    │
│ saves     none yet: the game makes them as it plays                          │
├──────────────────────────────────────────────────────────────────────────────┤
│   preset              as the console                   not in this build yet │
│   upscaling           the game's own                                         │
│   frame generation    off                                                    │
│   frame rate          30 a second                             as the console │
│   display             fullscreen                                             │
│   output              auto                        2560x1440 for this display │
│   textures            auto                             not in this build yet │
│   card memory         auto                                 8 GB on this card │
│   dark areas          0.8                                   Ravana's default │
│   console             Xbox Series X                                          │
│   pipelines           built before play                                      │
├──────────────────────────────────────────────────────────────────────────────┤
│   get DLSS            ready                              Streamline v2.14.16 │
│ » get FSR             not here                Enter fetches it (about 83 MB) │
│   get D3D12           not here                 Enter fetches it (about 3 MB) │
├──────────────────────────────────────────────────────────────────────────────┤
│ AMD FSR Upscaling and Frame Generation for any card, machine-learned on      │
│ recent Radeon cards, checked by AMD's signature. Nothing uses it yet.        │
├──────────────────────────────────────────────────────────────────────────────┤
│ Enter fetch · Esc quit · S saves · L log · R reset             arrows choose │
├──────────────────────────────────────────────────────────────────────────────┤
│ Released under GPL-3.0 license                      Made with ♥ in Sri Lanka │
╰──────────────────────────────────────────────────────────────────────────────╯";

    /// `screen` with DLSS fetched and the row that fetches `chosen` chosen.
    fn fetching(mut screen: Screen, chosen: Extra) -> Screen {
        screen.kept = vec![Extra::Dlss];
        screen.row = super::Setting::ALL
            .iter()
            .position(|row| *row == super::Setting::Get(chosen))
            .unwrap();
        screen
    }

    /// The settings page is drawn whole on a console just tall enough for
    /// it: the header, every setting with what it comes to, what this build
    /// lacks quiet, the one chosen marked, the downloads under them with
    /// what Enter fetches, what the setting chosen does, the keys and the
    /// credits. On a taller console empty rows follow the downloads, as
    /// many as it has rows more, and the rest is as it was.
    #[test]
    fn draws_the_settings_page() {
        let lines = render(&screen(), 81, 32, &PLAIN);
        assert_eq!(lines.join("\n"), DRAWN);
        let drawn: Vec<&str> = DRAWN.lines().collect();
        let tall = render(&screen(), 81, 44, &PLAIN);
        assert_eq!(tall.len(), 43);
        assert_eq!(tall[..23], drawn[..23]);
        let empty = format!("│{}│", " ".repeat(78));
        assert!(tall[23..35].iter().all(|line| *line == empty), "{tall:#?}");
        assert_eq!(tall[35..], drawn[23..]);
    }

    /// With a download's row chosen the page is drawn as [`FETCHING`] has
    /// it at 80 columns: the download fetched reads ready with its
    /// release, the one chosen is marked without the marks of a value the
    /// arrows change, what it is replaces what the setting does, and the
    /// keys say Enter fetches it and the arrows only choose. On a fetched
    /// download's row Enter plays again; and once a fetch ends, its news
    /// takes the place of what the row does.
    #[test]
    fn draws_the_downloads() {
        let chosen = fetching(screen(), Extra::Fsr);
        assert_eq!(render(&chosen, 81, 32, &PLAIN).join("\n"), FETCHING);
        let ready = fetching(screen(), Extra::Dlss);
        let text = render(&ready, 81, 32, &PLAIN).join("\n");
        assert!(
            text.contains(
                "│ » get DLSS            ready                              Streamline v2.14.16 │"
            ),
            "{text}"
        );
        assert!(
            text.contains(
                "│ Enter play · Esc quit · S saves · L log · R reset              arrows choose │"
            ),
            "{text}"
        );
        assert!(
            text.contains(
                "│ NVIDIA DLSS for any RTX card, frame generation for RTX 40 and 50 cards"
            ),
            "{text}"
        );
        let mut told = chosen;
        told.news = Some((
            ravana_core::panel::Tone::Done,
            String::from(
                "DLSS is ready: 8 files kept, each signed by NVIDIA; NVIDIA's licences are saved beside them.",
            ),
        ));
        let lines = render(&told, 81, 32, &PLAIN);
        assert_eq!(lines.len(), 31, "{lines:#?}");
        assert!(
            lines[24].starts_with("│ DLSS is ready: 8 files kept, each signed by NVIDIA;"),
            "{lines:#?}"
        );
        assert!(lines[25].contains("saved beside them."), "{lines:#?}");
    }

    /// On a console 160 columns wide and 50 rows high the settings page is
    /// as wide and as tall as the console allows: every line 159 columns,
    /// 49 of them, what each setting comes to and the keys' hint on the
    /// frame's right edge, the settings followed by the downloads and those
    /// by empty rows, and the keys and the credits on the console's last
    /// rows.
    #[test]
    fn fills_a_wide_tall_console() {
        let lines = render(&screen(), 160, 50, &PLAIN);
        assert_eq!(lines.len(), 49);
        for line in &lines {
            assert_eq!(visible_width(line), 159, "{line}");
        }
        let starts = |at: usize, text: &str| assert!(lines[at].starts_with(text), "{}", lines[at]);
        let ends = |at: usize, text: &str| assert!(lines[at].ends_with(text), "{}", lines[at]);
        ends(1, " 1.0.2.1 · Xbox Series X │");
        ends(13, " 2560x1440 for this display │");
        starts(18, "│   pipelines ");
        starts(19, "├");
        starts(20, "│   get DLSS            not here ");
        ends(22, " Enter fetches it (about 3 MB) │");
        let empty = format!("│{}│", " ".repeat(157));
        assert!(
            lines[23..42].iter().all(|line| *line == empty),
            "{lines:#?}"
        );
        starts(43, "│ DLSS draws the scene smaller");
        starts(45, "│ Enter play · Esc quit");
        ends(45, " arrows choose and change │");
        ends(47, " Made with ♥ in Sri Lanka │");
        starts(48, "╰");
    }

    /// On a console as wide and tall with a download's row chosen, its
    /// release or what Enter fetches sits on the frame's right edge, what
    /// it is takes one line, and the keys say Enter fetches it, the arrows'
    /// hint on the right edge too.
    #[test]
    fn draws_the_downloads_wide() {
        let lines = render(&fetching(screen(), Extra::D3d12), 160, 50, &PLAIN);
        assert_eq!(lines.len(), 49);
        for line in &lines {
            assert_eq!(visible_width(line), 159, "{line}");
        }
        let starts = |at: usize, text: &str| assert!(lines[at].starts_with(text), "{}", lines[at]);
        let ends = |at: usize, text: &str| assert!(lines[at].ends_with(text), "{}", lines[at]);
        starts(20, "│   get DLSS            ready ");
        ends(20, " Streamline v2.14.16 │");
        ends(21, " Enter fetches it (about 83 MB) │");
        starts(22, "│ » get D3D12           not here ");
        ends(22, " Enter fetches it (about 3 MB) │");
        starts(
            43,
            "│ Microsoft's newer Direct3D 12 runtime, from nuget.org",
        );
        assert!(
            lines[43].contains(" Windows 11 has a current one already. "),
            "{}",
            lines[43]
        );
        starts(45, "│ Enter fetch · Esc quit · S saves · L log · R reset ");
        ends(45, " arrows choose │");
        starts(48, "╰");
    }

    /// Every line of `screen` is the frame's width at each width [`widths`]
    /// gives, coloured or not, and keeps to the glyphs every console font
    /// has once drawn in the square set.
    fn aligned(screen: &Screen) {
        for width in widths() {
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
    /// page empty and with each of its logs chosen, the settings page with
    /// each download's row chosen, fetched or not, and with a fetch's news;
    /// and the sources draw only glyphs of the rounded set.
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
        for extra in Extra::ALL {
            let mut chosen = fetching(screen(), extra);
            aligned(&chosen);
            chosen.news = Some((
                ravana_core::panel::Tone::Failed,
                String::from(
                    "Not fetched: nvngx_dlss.dll is not validly signed by NVIDIA (no valid signature); not kept",
                ),
            ));
            aligned(&chosen);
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
    /// what the row chosen does, is on the screen at each width
    /// [`drawn_whole`] draws, framed or compact, as is every word of each
    /// log's row and of what opening the one chosen does: text wraps and is
    /// never cut.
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

    /// The lines `screen`'s sheet of `parts` takes at its own height in a
    /// frame 80 columns wide, its credits shown when `credits`.
    fn own_height(screen: &Screen, parts: Parts, credits: bool) -> usize {
        super::sheet(screen, parts, 76, 0)
            .credits(credits)
            .framed(81, &PLAIN)
            .len()
    }

    /// A console too narrow for a frame gets the compact form, unframed and
    /// clear of its last column, on every page. A framed screen fills every
    /// row of the console but its last, at every height, on the settings
    /// page with a setting or a download chosen, the saves and the log
    /// page: a console too low for the whole frame loses the header first,
    /// then what the row does, then the settings, the saves page's actions
    /// or the logs, keeping the row chosen, the keys and the credits, and
    /// loses the credits only when those three do not fit, keeping its plain
    /// bottom edge, cut below the least of them; a taller console grows the
    /// page's list by empty rows, so that the keys and the frame's end sit
    /// on its last rows.
    #[test]
    fn fits_the_console() {
        let logged = logged(screen());
        let mut saves = screen();
        saves.page = Page::Saves;
        let fetching = fetching(screen(), Extra::Fsr);
        let screen = screen();
        for columns in 30..=64 {
            for line in [&screen, &fetching, &saves, &logged]
                .into_iter()
                .flat_map(|page| render(page, columns, 60, &COLOURED))
            {
                assert!(visible_width(&line) < columns, "{columns}: {line}");
                assert!(!line.contains('│') && !line.contains('╭'), "{line}");
            }
        }
        let pages = [
            (
                &screen,
                [
                    "graphics  ",
                    "NVIDIA's model",
                    "pipelines",
                    "< the game's own >",
                ],
                "Enter play",
            ),
            (
                &fetching,
                [
                    "graphics  ",
                    "Nothing uses it yet",
                    "pipelines",
                    "» get FSR             not here",
                ],
                "Enter fetch",
            ),
            (
                &saves,
                [
                    "backups   ",
                    "Copies the game's saves",
                    "open the saves folder",
                    "» back up the saves now",
                ],
                "Enter do",
            ),
            (
                &logged,
                [
                    r"Ravana\logs",
                    "in Notepad",
                    "open the logs folder",
                    "» open today",
                ],
                "Enter open",
            ),
        ];
        for (page, [header, about, list, chosen], keys) in pages {
            let forms = [
                own_height(page, Parts::All, true),
                own_height(page, Parts::Lower, true),
                own_height(page, Parts::Bare, true),
                own_height(page, Parts::Least, true),
                own_height(page, Parts::Least, false),
            ];
            assert_eq!(forms[4], 7);
            let least = render(page, 81, forms[4] + 1, &PLAIN);
            for rows in 2..=60 {
                let lines = render(page, 81, rows, &PLAIN);
                assert_eq!(lines.len(), rows - 1, "{rows}: {lines:#?}");
                let shows = |text: &str| lines.iter().any(|line| line.contains(text));
                let Some(form) = forms.iter().position(|&height| height < rows) else {
                    assert_eq!(lines, least[..rows - 1], "{rows}");
                    continue;
                };
                assert_eq!(shows("Released under"), form < 4, "{rows}");
                assert_eq!(shows(header), form < 1, "{rows}: {header}");
                assert_eq!(shows(about), form < 2, "{rows}: {about}");
                assert_eq!(shows(list), form < 3, "{rows}: {list}");
                assert!(shows(chosen) && shows(keys), "{rows}: {lines:#?}");
                let ending = if form < 4 { 4 } else { 2 };
                assert!(
                    lines[rows - 1 - ending].contains(keys),
                    "{rows}: {lines:#?}"
                );
                assert!(lines[rows - 2].starts_with('╰'), "{rows}: {lines:#?}");
            }
        }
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
