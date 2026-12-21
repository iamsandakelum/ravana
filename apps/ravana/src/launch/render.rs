//! The launch screen drawn as Ravana's other views are, with the sheet kit,
//! as a dashboard of two panes: the title with the game's build and the
//! console; a band of the PC's and the game's facts, lined up with the
//! panes; the page's list on the left, on the settings page the settings
//! as a table with each note right after its value and the downloads under
//! them; on the right the row chosen with every choice and what it comes to
//! on this PC, then what Enter will do, step by step; what the row does in
//! a band under the panes, each thing it says on a line of its own that
//! fills the band's width before it wraps; the keys; the credits. On the
//! settings page, while the textures are not in `larp mode`, a box under
//! the facts says in the accent that Ravana keeps the console's picture by
//! default and how to trade texture detail for frames. The frame
//! is as tall as its content and never padded: rows the console has to
//! spare go to the facts first, then to what the row does and the line
//! under it, then on the settings page to the newest saves; on a lower
//! console the panes shorten, the list scrolling
//! around the row chosen and the right pane leaving out its last steps
//! first, and the credits go only when not even the row chosen and the keys
//! fit with them. Below 94 columns the right pane folds under the list; a
//! console too narrow for a frame gets the same in the compact form. Text
//! wraps rather than being cut, a note leaves out its last parts whole and
//! a step its advice.

use std::time::SystemTime;

use ravana_core::graphics::TextureDetail;
use ravana_core::panel::{self, DIVIDER, Mark, Palette, Piece, Tone};
use ravana_core::sheet::{self, Fact, Row, Sheet};
use ravana_sys::clock::Local;

use super::logs::{Count, Log};
use ravana_core::choices::{self, Choice, Handed, Shown};

use super::model::{self, Row as Item};
use super::plan::{self, Plan, Step, Topic};
use super::saves::{self, Backup};
use super::{Action, Build, Opening, Page, Screen};
use crate::get::Extra;

/// The columns of a setting's name, the space after it included.
const NAME: usize = 18;

/// The left pane's columns on a console of [`WIDE`] columns or fewer.
const LEFT: usize = 50;

/// The most columns the left pane grows to.
const LEFT_MOST: usize = 68;

/// The console's columns past which the left pane grows, a column for every
/// two more.
const WIDE: usize = 118;

/// The narrowest right pane: with less, the right pane folds under the
/// list.
const RIGHT_LEAST: usize = 36;

/// The newest saves the band under the facts lists, at most.
const SAVES_BAND: usize = 4;

/// Saves the saves page lists, at most.
const SAVES_SHOWN: usize = 4;

/// The columns a game setting's value and its note take in the list, beside
/// its name.
const GAME_VALUE: usize = 20;

/// The rows a long list keeps when folded before the section of the row
/// chosen under it shortens: as many as the settings page lists.
const LIST_LEAST: usize = 15;

/// The rows a long list keeps when folded while the screen has news, which
/// the section under it shows whole first: the row chosen, and a row each
/// side saying how many more there are.
const NEWS_LIST_LEAST: usize = 3;

/// The choices a right pane keeps at the least, as many as the longest of
/// the game's scales lists with the game's own; a longer list narrows
/// around the one set.
const CHOICES_LEAST: usize = 8;

/// The lines of a frame besides its panes and keys: the top, the title, the
/// rules above and under the panes, the credits with their rule, and the
/// bottom.
const FRAME_LINES: usize = 7;

/// The notice the settings page shows under its facts while the textures
/// are not in `larp mode`, from its longest lines to its shortest: Ravana
/// keeps the console's picture by default and gets its frame rate from
/// doing the work efficiently, and a player who prefers frames over texture
/// detail sets the textures to `larp mode`, which lowers them by the GPU's
/// memory as other builds do.
const NOTICES: [&[&str]; 6] = [
    &[
        "Ravana keeps the console's picture by default and gets its frame rate from doing the work efficiently.",
        "If you prefer frames over texture detail, set textures to larp mode: it lowers them by your GPU's memory, as other builds do.",
    ],
    &[
        "Ravana keeps the console's picture by default: its frame rate comes from doing the work efficiently.",
        "Prefer frames over texture detail? Set textures to larp mode, lowered by GPU memory as other builds do.",
    ],
    &[
        "Ravana keeps the console's picture and gets its frame rate from efficient work.",
        "Prefer frames? Set textures to larp mode, lowered by GPU memory as other builds do.",
    ],
    &[
        "Ravana keeps the console's picture by default.",
        "Prefer frames? Set textures to larp mode,",
        "lowered by GPU memory as other builds do.",
    ],
    &[
        "Ravana keeps the console's picture.",
        "For more frames, set textures",
        "to larp mode, as other builds do.",
    ],
    &["Prefer frames?", "Set textures to larp mode."],
];

/// What the log page says when the logs folder holds no log of the game's
/// starts.
const NO_LOGS: &str = "none yet: each start of the game writes one";

/// The months' short names.
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// An entry of the left pane's list.
#[derive(Debug, Clone)]
enum Entry {
    /// A row.
    Row(Row),
    /// A rule across the pane between two blocks.
    Rule,
}

/// The right pane of a page, or its section under the list when folded.
#[derive(Debug, Clone)]
struct Pane {
    /// The row chosen, bold, with what it is by default or holds on its
    /// right.
    heading: Row,
    /// The choices of the row chosen, or what the page lists, a row each.
    choices: Vec<Row>,
    /// The choice set, kept in view as the choices narrow.
    current: Option<usize>,
    /// The choices on one line, the one set in accent, for the folded
    /// form; none where they stay a row each.
    inline: Option<Vec<Piece>>,
    /// What Enter does.
    plans: Vec<Plan>,
    /// Whether the pane is shown whole, the panes as tall as it needs, as
    /// for a page with few steps; else what Enter does fills the panes'
    /// height, as many steps as it leaves room for.
    whole: bool,
}

/// A page as the layouts place it, its rows made for the widths of its
/// panes.
#[derive(Debug, Clone)]
struct View {
    /// The title's words.
    words: &'static str,
    /// The title's context: the game's build and the console.
    context: String,
    /// The facts, two to a line, the left ones under the left pane and the
    /// right ones under the right.
    facts: Vec<(Fact, Fact)>,
    /// The newest saves, a row each, for the band past the full frame.
    saves: Vec<Row>,
    /// The left pane's list.
    list: Vec<Entry>,
    /// The entry of the list chosen.
    chosen: usize,
    /// The right pane.
    pane: Pane,
    /// What the row chosen does, or the news when there is any, in its
    /// tone, for the right pane when it has no band of its own.
    about: (Tone, String),
    /// What the band under the panes says of the row chosen, the news in
    /// place of its first line.
    band: Band,
    /// What the band says of each of the page's rows, for its height.
    bands: Vec<Band>,
    /// The keys.
    keys: Row,
    /// What the step of the setting chosen tells of, kept among the steps.
    topic: Option<Topic>,
    /// The right pane of each of the page's rows, for the panes' height,
    /// which is the same whichever row is chosen.
    held: Vec<Held>,
    /// The keys as each of the page's rows has them, for their height.
    every_keys: Vec<Row>,
}

/// The right pane of one row of a page, for a frame laid out the same
/// whichever row is chosen.
#[derive(Debug, Clone)]
struct Held {
    /// The row's right pane.
    pane: Pane,
    /// What the row does, in the right pane while the frame has no band.
    about: (Tone, String),
    /// What the row's step tells of.
    topic: Option<Topic>,
}

impl Held {
    /// The least and the most lines its right pane takes `width` columns
    /// wide, with what the row does in it when `about`: a pane shown whole
    /// takes all it has at the least.
    fn lines(&self, width: usize, about: bool) -> (usize, usize) {
        let about = if about {
            about_rows(&self.about, width).len()
        } else {
            0
        };
        let full = right_full(&self.pane, about, width);
        let least = if self.pane.whole {
            full
        } else {
            right_least(&self.pane, about, width, self.topic)
        };
        (least, full)
    }
}

/// The lines the right panes of `held`, every row of a page, take `width`
/// columns wide, with what each row does in them when `about`: the most any
/// row takes at the least, then the most any takes, a pane shown whole
/// taking all it has at the least.
fn every_row(held: &[Held], width: usize, about: bool) -> (usize, usize) {
    held.iter()
        .map(|held| held.lines(width, about))
        .fold((0, 0), |(least, full), (row_least, row_full)| {
            (least.max(row_least), full.max(row_full))
        })
}

/// The lines the keys take `width` columns wide whichever row is chosen:
/// the most any row's keys take.
fn keys_height(view: &View, width: usize) -> usize {
    view.every_keys
        .iter()
        .map(|keys| keys.height(width))
        .chain(std::iter::once(view.keys.height(width)))
        .max()
        .unwrap_or(1)
}

/// `rows`, `width` columns wide, made `height` lines tall: rows past the
/// height left out, and empty lines added under them where they take
/// fewer, so a block keeps its height whichever row is chosen.
fn held_to(rows: Vec<Row>, height: usize, width: usize) -> Vec<Row> {
    let mut kept = Vec::with_capacity(height);
    let mut lines = 0;
    for row in rows {
        let taken = row.height(width);
        if lines + taken > height {
            break;
        }
        lines += taken;
        kept.push(row);
    }
    kept.extend((lines..height).map(|_| Row::text(Vec::new())));
    kept
}

/// What the band under the panes says of a row: texts of their own, each
/// starting a line and filling the band's whole width before it wraps, the
/// first `kept` always shown and the rest where the band has the lines.
#[derive(Debug, Clone, Default)]
struct Band {
    /// The texts in their order, each in its tone.
    texts: Vec<(Tone, String)>,
    /// How many of the texts, from the first, are always shown.
    kept: usize,
}

impl Band {
    /// A band of `text` alone.
    fn one(text: (Tone, String)) -> Self {
        Self {
            texts: vec![text],
            kept: 1,
        }
    }

    /// The lines it takes `width` columns wide: its kept texts', or with
    /// `all` every text's.
    fn lines(&self, width: usize, all: bool) -> usize {
        let shown = if all { self.texts.len() } else { self.kept };
        self.texts
            .iter()
            .take(shown)
            .map(|(_, text)| text_lines(text, width))
            .sum()
    }

    /// Its rows `width` columns wide in `height` lines: the kept texts
    /// whatever they take, then each text after them that still fits.
    fn rows(&self, width: usize, height: usize) -> Vec<Row> {
        let mut rows = Vec::new();
        for (index, (tone, text)) in self.texts.iter().enumerate() {
            if text.is_empty() {
                continue;
            }
            let lines = panel::wrap(text, width);
            if index >= self.kept && rows.len() + lines.len() > height {
                break;
            }
            rows.extend(
                lines
                    .into_iter()
                    .map(|line| Row::text(vec![piece(*tone, line)])),
            );
        }
        rows
    }
}

/// The lines `text` wraps to `width` columns wide; none for no text.
fn text_lines(text: &str, width: usize) -> usize {
    if text.is_empty() {
        0
    } else {
        panel::wrap(text, width).len()
    }
}

/// The band's lines for every row of `bands`, `width` columns wide, so the
/// frame keeps its height as the choice moves: the most any row's kept
/// texts take, or with `all` the most any row's texts take.
fn band_height(bands: &[Band], width: usize, all: bool) -> usize {
    bands
        .iter()
        .map(|band| band.lines(width, all))
        .max()
        .unwrap_or(0)
}

/// How a frame of two panes is filled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Layout {
    /// The lines it takes.
    height: usize,
    /// The facts' lines of pairs shown.
    facts: usize,
    /// Whether the facts go on in the title's section.
    joined: bool,
    /// The band under the panes: none, its kept texts, or all its texts,
    /// in that order of how much it shows.
    band: usize,
    /// The newest saves in their band.
    saves: usize,
    /// The panes' height.
    panes: usize,
    /// Whether the credits are shown.
    credits: bool,
}

/// A piece of text in a tone.
fn piece(tone: Tone, text: impl Into<String>) -> Piece {
    (tone, text.into())
}

/// The screen's lines for a console `columns` wide and `rows` high: two
/// panes on a console of 94 columns or more, the right pane folded under
/// the list on a narrower frame, the compact form on a console of
/// [`panel::NARROWEST`] columns or fewer; never more lines than leave the
/// console's last row free.
pub(crate) fn render(
    screen: &Screen,
    columns: usize,
    rows: usize,
    palette: &Palette,
) -> Vec<String> {
    let room = rows.saturating_sub(1).max(1);
    let mut lines = match panel::frame_width(columns) {
        Some(width) => {
            let inner = width - 4;
            let left = page_left(screen, columns, inner);
            if inner >= left + DIVIDER + RIGHT_LEAST {
                two_panes(screen, inner, left, room).framed(columns, palette)
            } else {
                folded(screen, inner, room, true).framed(columns, palette)
            }
        }
        None => {
            folded(screen, columns.saturating_sub(1).max(1), room, false).compact(columns, palette)
        }
    };
    lines.truncate(room);
    lines
}

/// The left pane's width on a console `columns` wide: [`LEFT`] to
/// [`WIDE`] columns, then a column more for every two, to [`LEFT_MOST`].
fn left_width(columns: usize) -> usize {
    LEFT + (columns.saturating_sub(WIDE) / 2).min(LEFT_MOST - LEFT)
}

/// The left pane's width for the page `screen` shows on a console
/// `columns` wide, its frame `inner` columns wide inside: the game settings
/// page's as wide as its longest name and a value need, while the right
/// pane keeps its least; every other page's as [`left_width`] gives.
fn page_left(screen: &Screen, columns: usize, inner: usize) -> usize {
    match screen.page {
        Page::Game => {
            let longest = screen
                .offered
                .iter()
                .map(|setting| setting.label.chars().count())
                .max()
                .unwrap_or(0);
            (2 + longest + GAME_VALUE)
                .min(inner.saturating_sub(DIVIDER + RIGHT_LEAST))
                .max(LEFT)
        }
        Page::Settings | Page::Saves | Page::Log => left_width(columns),
    }
}

/// The screen as two panes in a frame `inner` columns wide inside, the left
/// pane `left` of them, at most `room` lines tall, laid out by the console's
/// size and the page alone, never by the row chosen: the layout that takes
/// the most lines with the facts and the band its rows need, ties going to
/// more facts and a fuller band, where the panes hold the least of every
/// row's right pane, its band as tall for every row, the newest saves past
/// them; or the panes shortened on a console too low for that. The panes
/// are as tall as the list, or as the most any row's pane takes at the
/// least where the list is shorter, a pane shown whole as all it has, and
/// never taller than the room left; the list scrolls in them, and the row
/// chosen's right pane, band and keys fit their fixed heights, cut where
/// they are longer and padded where they are shorter. The notice, while the
/// settings page shows one, goes in a box of its own under the facts: the
/// band keeps what it has without it, the panes give it only the rows they
/// gain from a console the box's rows taller, and the facts above it the
/// rest, so on a console that much taller the frame is the one without it
/// with the box added; where they cannot give it its rows, it is left out.
fn two_panes(screen: &Screen, inner: usize, left: usize, room: usize) -> Sheet {
    let right = inner - left - DIVIDER;
    let view = View::of(screen, left, right);
    let pairs: Vec<usize> = view
        .facts
        .iter()
        .map(|(first, second)| sheet::pair_height(first, second, left, inner))
        .collect();
    let keys = keys_height(&view, inner);
    let bands = band_choices(&view, inner);
    let in_pane = about_rows(&view.about, right);
    let whole = view.held.iter().any(|held| held.pane.whole);
    let rows_need = [
        every_row(&view.held, right, true),
        every_row(&view.held, right, false),
    ];
    let panes_for = |about: bool, others: usize, room: usize| {
        let (least, full) = rows_need[usize::from(!about)];
        let wanted = view.list.len().max(if whole { full } else { least });
        let panes = wanted.min(room.checked_sub(others)?);
        (panes >= least.max(1)).then_some(panes)
    };
    let search = |room: usize, boxed: usize, keep: Option<(usize, usize)>| {
        let mut best: Option<Layout> = None;
        for facts in 0..=pairs.len() {
            for joined in [false, true] {
                if joined && facts != 1 {
                    continue;
                }
                for (band, (lines, _)) in bands.iter().enumerate() {
                    let others = FRAME_LINES
                        + keys
                        + boxed
                        + pairs[..facts].iter().sum::<usize>()
                        + usize::from(facts > 0 && !joined)
                        + if band > 0 { lines + 1 } else { 0 };
                    let Some(panes) = panes_for(band == 0, others, room) else {
                        continue;
                    };
                    if keep.is_some_and(|(least, banded)| panes < least || band != banded) {
                        continue;
                    }
                    let height = others + panes;
                    let better = best.is_none_or(|best| {
                        (height, facts, band, !joined)
                            > (best.height, best.facts, best.band, !best.joined)
                    });
                    if height <= room && better {
                        best = Some(Layout {
                            height,
                            facts,
                            joined,
                            band,
                            saves: 0,
                            panes,
                            credits: true,
                        });
                    }
                }
            }
        }
        best.map(|mut layout| {
            let spare = room - layout.height;
            if layout.facts == pairs.len() && layout.band > 0 && spare > 1 {
                layout.saves = (spare - 1).min(view.saves.len()).min(SAVES_BAND);
            }
            layout
        })
    };
    let mut notice = notice(screen, inner);
    let boxed = notice.len() + usize::from(!notice.is_empty());
    let (layout, given) = boxed_layout(search, (room, keys), boxed);
    if !given {
        notice.clear();
    }
    let mut sheet = Sheet::new(view.words).context(&view.context);
    if layout.facts > 0 {
        sheet = sheet.pairs(view.facts[..layout.facts].to_vec(), left);
        if layout.joined {
            sheet = sheet.joined();
        }
    }
    sheet = sheet.block(notice);
    if layout.saves > 0 {
        sheet = sheet.block(view.saves[..layout.saves].to_vec());
    }
    let about: &[Row] = if layout.band > 0 { &[] } else { &in_pane };
    let right_side = right_rows(&view.pane, about, layout.panes, right, view.topic);
    sheet = sheet.panes(
        left_blocks(&view.list, view.chosen, layout.panes),
        held_to(right_side, layout.panes, right),
        left,
    );
    if layout.band > 0 {
        let (lines, rows) = &bands[layout.band];
        sheet = sheet.block(held_to(rows.clone(), *lines, inner));
    }
    sheet
        .block(held_to(vec![view.keys], keys, inner))
        .credits(layout.credits)
}

/// The layout of a frame of two panes `room` lines tall, its keys `keys`
/// lines, that `search` finds for the notice's box of `boxed` rows, and
/// whether it gives the box: the band as the frame has it without the box
/// and the panes as tall as without it there or on a console the box's
/// rows lower, whichever is less, the facts giving the rest; else the
/// frame without the box, or the shortened one where nothing fits.
/// `search` takes the console's lines, the box's rows and the panes and the
/// band a layout must keep, and finds the best layout.
fn boxed_layout(
    search: impl Fn(usize, usize, Option<(usize, usize)>) -> Option<Layout>,
    (room, keys): (usize, usize),
    boxed: usize,
) -> (Layout, bool) {
    let plain = search(room, 0, None);
    let lower = room
        .checked_sub(boxed)
        .and_then(|lower| search(lower, 0, None));
    let kept = plain.filter(|_| boxed > 0).map(|plain| {
        let panes = lower.map_or(plain.panes, |lower| lower.panes.min(plain.panes));
        (panes, plain.band)
    });
    match kept.and_then(|kept| search(room, boxed, Some(kept))) {
        Some(layout) => (layout, true),
        None => (plain.unwrap_or_else(|| shortened(room, keys)), false),
    }
}

/// The notice's rows `width` columns wide on `screen`: on the settings page
/// while its textures are not in `larp mode`, the longest of [`NOTICES`]
/// whose every line fits the width, a row a line in the accent; none on
/// another page, in `larp mode`, or where no lines fit.
fn notice(screen: &Screen, width: usize) -> Vec<Row> {
    if screen.page != Page::Settings
        || screen.config.graphics.texture_detail == TextureDetail::ByCard
    {
        return Vec::new();
    }
    NOTICES
        .iter()
        .find(|lines| lines.iter().all(|line| line.chars().count() <= width))
        .map_or_else(Vec::new, |lines| {
            lines
                .iter()
                .map(|line| Row::text(vec![piece(Tone::Accent, *line)]))
                .collect()
        })
}

/// The bands `view` can have under its panes, `inner` columns wide, each
/// with the lines a layout gives it and the row chosen's rows: none, its
/// kept texts, and all its texts where they take more lines, each as tall
/// for every row of the page, the row chosen's news cut to those lines.
fn band_choices(view: &View, inner: usize) -> Vec<(usize, Vec<Row>)> {
    let mut bands: Vec<(usize, Vec<Row>)> = vec![(0, Vec::new())];
    for all in [false, true] {
        let lines = band_height(&view.bands, inner, all);
        if lines > bands.last().map_or(0, |(lines, _)| *lines) {
            bands.push((lines, view.band.rows(inner, lines)));
        }
    }
    bands
}

/// The layout of a console `room` lines tall, too low for the panes' own
/// height, its keys `keys` lines: the panes as tall as the rest leaves,
/// the credits kept while the panes keep a row.
fn shortened(room: usize, keys: usize) -> Layout {
    let with_credits = room.saturating_sub(FRAME_LINES + keys);
    let (panes, credits) = if with_credits >= 1 {
        (with_credits, true)
    } else {
        (room.saturating_sub(FRAME_LINES - 2 + keys).max(1), false)
    };
    Layout {
        height: room,
        facts: 0,
        joined: false,
        band: 0,
        saves: 0,
        panes,
        credits,
    }
}

/// The screen with its right pane folded under the list, `inner` columns
/// wide, framed when `framed` and compact otherwise, at most `room` lines
/// tall: the facts a row each, as many as fit once the right pane has its
/// least, then the rest of its steps; on a lower console the right pane
/// shortens, then goes, then the list scrolls, then the credits go. While
/// the screen has news, the right pane shortens only to the lines that
/// show the news whole, [`news_least`], and the list scrolls below its
/// floor to [`NEWS_LIST_LEAST`] rows to keep them, before the news goes.
/// The notice, while the settings page shows one, goes in a section of its
/// own under the facts, its rows taken from rows the console has to spare
/// and then from the facts, never from the list or the right pane, which
/// keep what they have without it; where the facts cannot give it its
/// rows, it is left out.
fn folded(screen: &Screen, inner: usize, room: usize, framed: bool) -> Sheet {
    let mut view = View::of(screen, inner, inner);
    inline_rows(&mut view.pane, inner);
    for held in &mut view.held {
        inline_rows(&mut held.pane, inner);
    }
    let facts: Vec<Fact> = view
        .facts
        .iter()
        .map(|(first, _)| first)
        .chain(view.facts.iter().map(|(_, second)| second))
        .filter(|fact| !fact.is_empty())
        .cloned()
        .collect();
    let heights: Vec<usize> = facts.iter().map(|fact| fact.height(inner)).collect();
    let keys = keys_height(&view, inner);
    let about = about_rows(&view.about, inner);
    let list = view.list.len();
    let (least, full) = every_row(&view.held, inner, true);
    let news = news_least(screen, &view.pane, about.len(), inner);
    let least = least.max(news);
    let full = full.max(least);
    let lines_of = |sections: &[usize], credits: bool| {
        let count = sections.iter().filter(|&&lines| lines > 0).count();
        let sum: usize = sections.iter().sum();
        if framed {
            2 + sum + count - 1 + 2 * usize::from(credits)
        } else {
            sum + count - 2
        }
    };
    let floor = list.min(LIST_LEAST);
    let kept = news.max(1);
    let total = |facts: usize, list: usize, right: usize, credits: bool| {
        lines_of(&[1, facts, list, right, keys], credits)
    };
    let facts_lines = |shown: usize| heights[..shown].iter().sum::<usize>();
    let (shown, list, right, credits) = if total(0, list, least, framed) <= room {
        let shown = (0..=facts.len())
            .rev()
            .find(|&shown| total(facts_lines(shown), list, least, framed) <= room)
            .unwrap_or(0);
        let spare = room - total(facts_lines(shown), list, least, framed);
        (shown, list, (least + spare).min(full), framed)
    } else if let Some(rows) = (floor..list)
        .rev()
        .find(|&rows| total(0, rows, least, framed) <= room)
    {
        (0, rows, least, framed)
    } else if let Some(right) = (kept..least)
        .rev()
        .find(|&right| total(0, floor, right, framed) <= room)
    {
        (0, floor, right, framed)
    } else if news > 0
        && let Some(rows) = (list.min(NEWS_LIST_LEAST)..floor)
            .rev()
            .find(|&rows| total(0, rows, news, framed) <= room)
    {
        (0, rows, news, framed)
    } else if let Some(right) = (1..kept.min(least))
        .rev()
        .find(|&right| total(0, floor, right, framed) <= room)
    {
        (0, floor, right, framed)
    } else if total(0, floor, 0, framed) <= room {
        (0, floor, 0, framed)
    } else {
        let credits = framed && total(0, 1, 0, true) <= room;
        let least = total(0, 1, 0, credits);
        (0, (room + 1).saturating_sub(least).max(1), 0, credits)
    };
    let notice = notice(screen, inner);
    let boxed = |shown: usize| {
        lines_of(
            &[1, facts_lines(shown), notice.len(), list, right, keys],
            credits,
        )
    };
    let (shown, notice) = match (0..=shown).rev().find(|&kept| boxed(kept) <= room) {
        Some(kept) if !notice.is_empty() => (kept, notice),
        _ => (shown, Vec::new()),
    };
    let mut sheet = Sheet::new(view.words).context(&view.context);
    for fact in &facts[..shown] {
        sheet = sheet.label(&fact.label, fact.value.clone());
    }
    sheet = sheet.block(notice);
    for block in left_blocks(&view.list, view.chosen, list) {
        sheet = sheet.block(block);
    }
    if right > 0 {
        let rows = right_rows(&view.pane, &about, right, inner, view.topic);
        sheet = sheet.block(held_to(rows, right, inner));
    }
    sheet
        .block(held_to(vec![view.keys], keys, inner))
        .credits(credits)
}

/// The least lines the folded section of the row chosen, its pane `pane`,
/// takes `width` columns wide to show `screen`'s news whole, the news
/// `about` lines: its heading, the news, and a line of what follows, as
/// [`right_rows`] keeps the news only with a line after it; none without
/// news.
fn news_least(screen: &Screen, pane: &Pane, about: usize, width: usize) -> usize {
    if screen.news.is_some() {
        pane.heading.height(width) + about + 1
    } else {
        0
    }
}

/// `pane`'s choices, when it has them on one line, wrapped `width` columns
/// wide into rows of their own, the one set kept in view.
fn inline_rows(pane: &mut Pane, width: usize) {
    if let Some(inline) = pane.inline.take() {
        let lines = panel::wrap_pieces(&inline, width, width);
        pane.current = lines
            .iter()
            .position(|line| line.iter().any(|(_, text)| text.contains('●')));
        pane.choices = lines.into_iter().map(Row::text).collect();
    }
}

/// The least lines of the right pane `width` columns wide with `about`
/// lines of what the row does in it: its heading, those lines, every
/// choice up to [`CHOICES_LEAST`], the first heading of what Enter does and
/// the step of the setting chosen, which tells of `topic`, with its advice.
fn right_least(pane: &Pane, about: usize, width: usize, topic: Option<Topic>) -> usize {
    let first = pane.plans.first().map_or(0, |plan| {
        1 + plan
            .steps
            .iter()
            .find(|step| topic.is_some() && step.topic == topic)
            .map_or(0, |step| step_rows(step, width, true).len())
    });
    pane.heading.height(width) + about + pane.choices.len().min(CHOICES_LEAST) + first
}

/// The most lines the right pane `width` columns wide takes with `about`
/// lines of what the row does in it: all it has, every step with its
/// advice.
fn right_full(pane: &Pane, about: usize, width: usize) -> usize {
    let plans: usize = pane
        .plans
        .iter()
        .map(|plan| {
            1 + plan
                .steps
                .iter()
                .map(|step| step_rows(step, width, true).len())
                .sum::<usize>()
        })
        .sum();
    pane.heading.height(width) + about + pane.choices.len() + plans
}

/// The right pane's rows for `height` lines, `width` columns wide, with
/// `about`'s rows of what the row does: its heading, those rows, the
/// choices and what Enter does, as many steps as fit, the step telling of
/// `topic` always among them. With too few lines the steps' advice goes
/// first, then the steps, the last first, then their headings, then the
/// choices narrow around the one set, then what the row does goes.
fn right_rows(
    pane: &Pane,
    about: &[Row],
    height: usize,
    width: usize,
    topic: Option<Topic>,
) -> Vec<Row> {
    let mut budget = height.saturating_sub(pane.heading.height(width));
    let choices = pane.choices.len();
    let (about, shown) = if budget >= about.len() + choices {
        (about, choices)
    } else if budget > about.len() {
        (about, budget - about.len())
    } else {
        (&about[..0], choices.min(budget))
    };
    budget -= about.len() + shown;
    let mut rows = vec![pane.heading.clone()];
    rows.extend(about.iter().cloned());
    rows.extend(window(&pane.choices, pane.current, shown));
    rows.extend(plan_rows(&pane.plans, budget, width, topic));
    rows
}

/// `shown` rows of `rows` around the one at `current`, or from the first:
/// all of them when they fit, else as the list scrolls, with a quiet row
/// at each end cut saying how many are left out there.
fn window(rows: &[Row], current: Option<usize>, shown: usize) -> Vec<Row> {
    if shown >= rows.len() {
        return rows.to_vec();
    }
    let entries: Vec<Entry> = rows.iter().cloned().map(Entry::Row).collect();
    scrolled(&entries, current.unwrap_or(0), shown)
        .into_iter()
        .filter_map(|entry| match entry {
            Entry::Row(row) => Some(row),
            Entry::Rule => None,
        })
        .collect()
}

/// The rows of `plans` in `budget` lines, `width` columns wide: each
/// plan's heading, then its steps in their order, those that fit, each
/// with its advice where that fits too, the step telling of `topic` kept
/// first; the last plan's steps go before an earlier one's.
fn plan_rows(plans: &[Plan], budget: usize, width: usize, topic: Option<Topic>) -> Vec<Row> {
    let mut budget = budget;
    let mut rows = Vec::new();
    let chosen = |step: &Step| topic.is_some() && step.topic == topic;
    for plan in plans {
        if budget == 0 {
            break;
        }
        rows.push(plan_heading(plan));
        budget -= 1;
        let mut kept = plan
            .steps
            .iter()
            .find(|step| chosen(step))
            .and_then(|step| fitted(step, budget, width));
        budget -= kept.as_ref().map_or(0, Vec::len);
        for step in &plan.steps {
            if chosen(step)
                && let Some(lines) = kept.take()
            {
                rows.extend(lines);
            } else if let Some(lines) = fitted(step, budget, width) {
                budget -= lines.len();
                rows.extend(lines);
            }
        }
    }
    rows
}

/// `step`'s rows `width` columns wide in at most `budget` lines: with its
/// advice where they fit, else without it; none where neither fits.
fn fitted(step: &Step, budget: usize, width: usize) -> Option<Vec<Row>> {
    [true, false]
        .into_iter()
        .map(|advised| step_rows(step, width, advised))
        .find(|lines| lines.len() <= budget)
}

/// The heading of what Enter does: the key in bold and what it does.
fn plan_heading(plan: &Plan) -> Row {
    let mut pieces = Vec::new();
    if plan.then {
        pieces.push(piece(Tone::Plain, "then "));
    }
    pieces.push(piece(Tone::Bold, "Enter"));
    pieces.push(piece(Tone::Plain, format!(" {}", plan.does)));
    Row::text(pieces)
}

/// A step's rows `width` columns wide: a quiet mark, then what it says in
/// its tone, its advice too when `advised`, wrapped under itself.
fn step_rows(step: &Step, width: usize, advised: bool) -> Vec<Row> {
    panel::wrap(&step.says(advised), width.saturating_sub(2).max(1))
        .into_iter()
        .enumerate()
        .map(|(index, line)| {
            let mark = if index == 0 { "· " } else { "  " };
            Row::text(vec![piece(Tone::Quiet, mark), piece(step.tone, line)])
        })
        .collect()
}

/// What the row does, or the news, wrapped `width` columns wide, a row
/// to a line.
fn about_rows(about: &(Tone, String), width: usize) -> Vec<Row> {
    let (tone, text) = about;
    panel::wrap(text, width)
        .into_iter()
        .map(|line| Row::text(vec![piece(*tone, line)]))
        .collect()
}

/// The left pane's blocks for `height` lines: the list whole when it fits,
/// else scrolled around the entry `chosen`, a block between each two rules.
fn left_blocks(list: &[Entry], chosen: usize, height: usize) -> Vec<Vec<Row>> {
    let mut blocks = vec![Vec::new()];
    for entry in scrolled(list, chosen, height) {
        match entry {
            Entry::Rule => blocks.push(Vec::new()),
            Entry::Row(row) => {
                if let Some(block) = blocks.last_mut() {
                    block.push(row);
                }
            }
        }
    }
    blocks
}

/// `list` in `height` lines: whole when it fits; else the entries around
/// `chosen`, kept in view, with a quiet row at each end cut saying how many
/// rows are left out there.
fn scrolled(list: &[Entry], chosen: usize, height: usize) -> Vec<Entry> {
    let total = list.len();
    if height >= total {
        return list.to_vec();
    }
    let chosen = chosen.min(total.saturating_sub(1));
    if height <= 1 {
        return list.get(chosen).cloned().into_iter().collect();
    }
    let (first, count, above) = if chosen < height - 1 {
        (0, height - 1, false)
    } else if chosen >= total - (height - 1) {
        (total - (height - 1), height - 1, true)
    } else if height >= 3 {
        (chosen + 3 - height, height - 2, true)
    } else {
        (chosen, 1, false)
    };
    let rows = |entries: &[Entry]| {
        entries
            .iter()
            .filter(|entry| matches!(entry, Entry::Row(_)))
            .count()
    };
    let mut shown = Vec::with_capacity(height);
    if above {
        shown.push(more(rows(&list[..first]), " above"));
    }
    shown.extend(list[first..first + count].iter().cloned());
    let after = &list[first + count..];
    if !after.is_empty() {
        shown.push(more(rows(after), ""));
    }
    shown
}

/// A quiet row saying `count` more rows are left out, `place` saying
/// where.
fn more(count: usize, place: &str) -> Entry {
    Entry::Row(Row::text(vec![piece(
        Tone::Quiet,
        format!("  and {count} more{place}"),
    )]))
}

/// `shown`'s note after its value, behind a quiet dot, in `room` columns
/// with the dot. It shows as many parts as fit, in `tone`, or in the
/// warning tone where the note warns; else its brief; else nothing.
fn note(shown: &Shown, room: usize, tone: Tone) -> Vec<Piece> {
    let tone = if shown.warning { Tone::Warning } else { tone };
    let room = room.saturating_sub(3);
    let parts: Vec<Piece> = shown
        .note
        .iter()
        .map(|part| piece(tone, part.clone()))
        .collect();
    let mut fitted = panel::fit_parts(&parts, room);
    if fitted.is_empty() {
        if shown.brief.is_empty() || shown.brief.chars().count() > room {
            return Vec::new();
        }
        fitted = vec![piece(tone, shown.brief.clone())];
    }
    let mut pieces = vec![piece(Tone::Quiet, " · ")];
    pieces.extend(fitted);
    pieces
}

/// The row of setting `row` in the table, which reads as `shown`, `width`
/// columns wide: a mark when `chosen`, the name, the value, and its note
/// right after it. A chosen setting's value sits between marks that say
/// the arrows change it where it `steps`, having another value to go to;
/// a chosen download's is bold, as Enter acts on it and the arrows do not,
/// and so is a chosen setting's with nothing to step to; what a start does
/// not honour, `honoured` false, is quiet. A note that warns uses the
/// warning tone where the value is honoured.
fn setting_row(
    row: Item,
    (chosen, steps): (bool, bool),
    honoured: bool,
    shown: &Shown,
    width: usize,
) -> Row {
    let get = matches!(row, Item::Get(_) | Item::Tables);
    let (name_tone, value_tone, value) = match (chosen, honoured, get) {
        (true, true, false) if steps => (Tone::Bold, Tone::Accent, format!("< {} >", shown.value)),
        (true, true, _) => (Tone::Bold, Tone::Bold, format!("  {}", shown.value)),
        (false, true, _) => (Tone::Plain, Tone::Plain, format!("  {}", shown.value)),
        (_, false, _) => (Tone::Quiet, Tone::Quiet, format!("  {}", shown.value)),
    };
    let mut pieces = vec![
        mark(chosen),
        piece(name_tone, format!("{:<NAME$}", row.label())),
        piece(value_tone, value),
    ];
    let used = panel::pieces_width(&pieces);
    let room = width.saturating_sub(used);
    pieces.extend(if honoured {
        note(shown, room, Tone::Quiet)
    } else {
        quiet_note(shown, room)
    });
    Row::text(pieces)
}

/// `shown`'s note as [`note`] draws it, but quiet even where it warns,
/// for a value a start does not honour.
fn quiet_note(shown: &Shown, room: usize) -> Vec<Piece> {
    let quiet = Shown {
        warning: false,
        ..shown.clone()
    };
    note(&quiet, room, Tone::Quiet)
}

/// The mark at the start of a row of a list: the accent's when `chosen`.
fn mark(chosen: bool) -> Piece {
    if chosen {
        piece(Tone::Accent, "» ")
    } else {
        piece(Tone::Plain, "  ")
    }
}

/// A row of a list with `text`, its words, and `note` after it: marked
/// when `chosen`, its words bold then.
fn listed(chosen: bool, text: String, shown: &Shown, width: usize) -> Row {
    let mut pieces = vec![
        mark(chosen),
        piece(if chosen { Tone::Bold } else { Tone::Plain }, text),
    ];
    let used = panel::pieces_width(&pieces);
    pieces.extend(note(shown, width.saturating_sub(used), Tone::Quiet));
    Row::text(pieces)
}

/// The row of `choice` among choices whose words take `column` columns,
/// `width` columns wide. The value set is marked and in the accent, its
/// note plain. Other values are plain, their notes quiet. A note that
/// warns uses the warning tone. A value a start does not honour is
/// quiet.
fn choice_row(choice: &Choice, column: usize, width: usize) -> Row {
    let (mark_tone, words_tone, note_tone) = match (choice.current, choice.honoured) {
        (true, true) => (Tone::Accent, Tone::Accent, Tone::Plain),
        (false, true) => (Tone::Plain, Tone::Plain, Tone::Quiet),
        (_, false) => (Tone::Quiet, Tone::Quiet, Tone::Quiet),
    };
    let note_tone = if choice.honoured && choice.shown.warning {
        Tone::Warning
    } else {
        note_tone
    };
    let mark = if choice.current { "● " } else { "  " };
    let words = format!("{:<column$}", choice.shown.value);
    let room = width.saturating_sub(2 + column);
    let parts: Vec<Piece> = choice
        .shown
        .note
        .iter()
        .map(|part| piece(note_tone, part.clone()))
        .collect();
    let mut pieces = vec![piece(mark_tone, mark), piece(words_tone, words)];
    let fitted = panel::fit_parts(&parts, room);
    if !fitted.is_empty() {
        pieces.extend(fitted);
    } else if !choice.shown.brief.is_empty() && choice.shown.brief.chars().count() <= room {
        pieces.push(piece(note_tone, choice.shown.brief.clone()));
    }
    Row::text(pieces)
}

/// The choices of `listed` on one line, each glued, the one set marked and
/// in accent, quiet dots between.
fn inline_choices(listed: &[Choice]) -> Vec<Piece> {
    let parts: Vec<Piece> = listed
        .iter()
        .map(|choice| {
            if choice.current {
                piece(
                    if choice.honoured {
                        Tone::Accent
                    } else {
                        Tone::Quiet
                    },
                    format!("● {}", choice.shown.value),
                )
            } else {
                piece(
                    if choice.honoured {
                        Tone::Plain
                    } else {
                        Tone::Quiet
                    },
                    choice.shown.value.clone(),
                )
            }
        })
        .collect();
    panel::glued_parts(&parts)
}

/// A row of plain text `width` columns wide, a row to a line, set in two
/// columns, in `tone`.
fn text_rows(text: &str, tone: Tone, width: usize) -> Vec<Row> {
    panel::wrap(text, width.saturating_sub(2).max(1))
        .into_iter()
        .map(|line| Row::text(vec![piece(tone, format!("  {line}"))]))
        .collect()
}

impl View {
    /// The page `screen` shows, its left pane `left` columns wide and its
    /// right pane `right`.
    fn of(screen: &Screen, left: usize, right: usize) -> Self {
        match screen.page {
            Page::Settings => settings_view(screen, left, right),
            Page::Saves => saves_view(screen, left, right),
            Page::Log => log_view(screen, left, right),
            Page::Game => game_view(screen, left, right),
        }
    }
}

/// The about of `screen`: its news when there is any, else `text` quietly.
fn about_of(screen: &Screen, text: String) -> (Tone, String) {
    screen.news.clone().unwrap_or((Tone::Quiet, text))
}

/// The settings page: the facts, the settings and the downloads, and the
/// setting chosen with its choices and what Enter does.
fn settings_view(screen: &Screen, left: usize, right: usize) -> View {
    let here = screen.here();
    let mut list = Vec::new();
    let mut chosen = 0;
    for (index, &row) in Item::ALL.iter().enumerate() {
        if matches!(row, Item::Get(_) | Item::Tables)
            && !list.iter().any(|entry| matches!(entry, Entry::Rule))
        {
            list.push(Entry::Rule);
        }
        if index == screen.row {
            chosen = list.len();
        }
        let shown = model::shown(row, &screen.config, here);
        let chosen = index == screen.row;
        let steps = chosen && model::choices(row, &screen.config, here).len() > 1;
        list.push(Entry::Row(setting_row(
            row,
            (chosen, steps),
            model::honoured(row, &screen.config, here),
            &shown,
            left,
        )));
    }
    let row = Item::ALL
        .get(screen.row)
        .copied()
        .unwrap_or(Item::Setting(choices::Setting::Upscaling));
    View {
        words: "ready to play",
        context: context(screen),
        facts: settings_facts(screen),
        saves: saves_band(screen),
        list,
        chosen,
        pane: settings_pane(screen, row, right),
        about: about_of(screen, row.about().to_owned()),
        band: Band {
            texts: vec![
                about_of(screen, row.about().to_owned()),
                (Tone::Quiet, settings_note(screen, row)),
            ],
            kept: 1,
        },
        bands: Item::ALL
            .iter()
            .map(|&row| Band {
                texts: vec![
                    (Tone::Quiet, row.about().to_owned()),
                    (Tone::Quiet, settings_note(screen, row)),
                ],
                kept: 1,
            })
            .collect(),
        keys: keys(screen),
        topic: Topic::of(row),
        held: Item::ALL
            .iter()
            .map(|&row| Held {
                pane: settings_pane(screen, row, right),
                about: (Tone::Quiet, row.about().to_owned()),
                topic: Topic::of(row),
            })
            .collect(),
        every_keys: (0..Item::ALL.len())
            .map(|row| keys_at(screen, row))
            .collect(),
    }
}

/// What the settings page's `row` is by default, or why a start does not
/// honour it; for a download its release, and what the BCPack tables are.
fn settings_detail(screen: &Screen, row: Item) -> String {
    let here = screen.here();
    match (row, model::why_not(row, &screen.config, here)) {
        (Item::Get(extra), _) => extra.release(),
        (Item::Tables, _) => String::from(crate::tables::WHAT),
        (Item::Setting(_), Some(why)) => why.to_owned(),
        (Item::Setting(_), None) => {
            model::default_words(row, &screen.config, here).unwrap_or_default()
        }
    }
}

/// The band's line under what the settings page's `row` does: what it is
/// by default or why a start does not honour it, as its right pane's
/// heading says; for a download, or the BCPack tables, whether its files
/// are here, with their release, what they are, or how much it fetches.
fn settings_note(screen: &Screen, row: Item) -> String {
    let words = match row {
        Item::Get(_) | Item::Tables => {
            let shown = model::shown(row, &screen.config, screen.here());
            format!("{}: {}", shown.value, shown.note_text())
        }
        Item::Setting(_) => settings_detail(screen, row),
    };
    model::sentence(&words)
}

/// The right pane of the setting `row`, `width` columns wide: its name and
/// what it is by default, why a start does not honour it, or for a
/// download the release; every choice with what it comes to; and what
/// Enter does. A download that is here says where it is kept and what
/// uses it.
fn settings_pane(screen: &Screen, row: Item, width: usize) -> Pane {
    let here = screen.here();
    let detail = settings_detail(screen, row);
    let heading = Row::line(vec![piece(Tone::Bold, row.label())], &detail);
    let listed = model::choices(row, &screen.config, here);
    let column = listed
        .iter()
        .map(|choice| choice.shown.value.chars().count())
        .max()
        .unwrap_or(0)
        + 2;
    let mut choices: Vec<Row> = listed
        .iter()
        .map(|choice| choice_row(choice, column, width))
        .collect();
    let said: &[&str] = match row {
        Item::Get(extra) if screen.kept.contains(&extra) => {
            &["ready: kept in Ravana's data folder", uses(extra)]
        }
        Item::Tables if screen.tables => &[
            "ready: checked and kept in Ravana's data folder",
            "the game's streamed textures use them",
        ],
        Item::Tables => &["not here: faces, bodies and much of the world draw black"],
        Item::Get(Extra::D3d12) => match screen.here().d3d12_needless() {
            Some(std::cmp::Ordering::Equal) => &[
                "not needed: Windows has it, its own Direct3D 12 as new as the Agility runtime",
                "Enter still fetches it",
            ],
            Some(_) => &[
                "not needed: Windows has it, its own Direct3D 12 newer than the Agility runtime",
                "Enter still fetches it",
            ],
            None => &[],
        },
        _ => &[],
    };
    for text in said {
        choices.extend(text_rows(text, Tone::Plain, width));
    }
    Pane {
        heading,
        current: listed.iter().position(|choice| choice.current),
        inline: (!listed.is_empty()).then(|| inline_choices(&listed)),
        choices,
        plans: plan::settings(screen),
        whole: false,
    }
}

/// What uses `extra` once its files are here.
const fn uses(extra: Extra) -> &'static str {
    match extra {
        Extra::Dlss => "DLSS upscaling and frame generation use it",
        Extra::Fsr => "FSR upscaling and frame generation use it",
        Extra::D3d12 => "used where Windows' own is older",
    }
}

/// The settings page's facts, two to a line: the card and the display the
/// game goes on, named where there are several, at the mode chosen, the
/// card's memory and driver, warned of when the driver is older than the
/// oldest Ravana is known to work with, and hardware-accelerated GPU
/// scheduling warned of where it keeps DLSS's frames from being made; and
/// the saves, the game and the backups, the settings file and the logs of
/// the last start.
fn settings_facts(screen: &Screen) -> Vec<(Fact, Fact)> {
    let pc = &screen.pc;
    let card = match &pc.card {
        Some(card) => vec![piece(Tone::Plain, card.as_str())],
        None => vec![piece(Tone::Quiet, "no graphics card found")],
    };
    let context = screen.here().context();
    let mut shown = Vec::new();
    if pc.monitors.len() > 1
        && let Some(monitor) = choices::placement(&screen.config, context.monitors).monitor
    {
        shown.push(piece(Tone::Plain, choices::monitor_name(monitor)));
    }
    let display = match choices::screen_mode(&screen.config, context) {
        (Some((width, height)), hertz) => {
            shown.push(piece(Tone::Plain, format!("{width}x{height}")));
            shown.extend(hertz.map(|hertz| piece(Tone::Plain, format!("{hertz:.0} Hz"))));
            panel::glued_parts(&shown)
        }
        (None, _) => vec![piece(Tone::Quiet, "none found")],
    };
    let mut memory = Vec::new();
    if let Some(gigabytes) = pc.card_gigabytes() {
        memory.push(piece(Tone::Plain, format!("{gigabytes} GB")));
    }
    if let Some(driver) = &pc.driver {
        if pc.driver_old {
            memory.push(piece(Tone::Warning, format!("driver {driver}")));
            memory.push(piece(
                Tone::Warning,
                format!("update to {}", crate::words::NVIDIA_LEAST),
            ));
        } else {
            memory.push(piece(Tone::Plain, format!("driver {driver}")));
        }
    }
    if pc.scheduling_off().is_some() {
        memory.push(piece(Tone::Warning, "scheduling off"));
    }
    let game = match &screen.game {
        Some(game) => vec![piece(Tone::Plain, panel::glued(&game.folder))],
        None => vec![piece(
            Tone::Warning,
            format!("none found: {}", crate::words::FIX),
        )],
    };
    let mut facts = vec![
        (Fact::new("graphics", card), Fact::new("display", display)),
        (
            Fact::new("", panel::glued_parts(&memory)),
            Fact::new("saves", saves_fact(screen)),
        ),
        (
            Fact::new("game", game),
            Fact::new("backups", backups_fact(screen)),
        ),
        (
            Fact::new("settings", settings_fact(screen)),
            Fact::new("logs", logs_fact(screen)),
        ),
    ];
    if !screen.mods.is_empty() {
        facts.push((
            Fact::new("mods", mods_fact(&screen.mods)),
            Fact::new("", Vec::new()),
        ));
    }
    facts
}

/// The mods' fact: off, or the script extender, the files a start would
/// load by name, those a plugin host loads and those skipped for a name an
/// earlier folder held.
fn mods_fact(mods: &super::Mods) -> Vec<Piece> {
    let loading = mods.loading();
    if mods.off {
        let found = loading.len() + mods.hosted() + usize::from(mods.extender);
        return vec![piece(
            Tone::Quiet,
            format!(
                "off (RAVANA_MODS=0): {} found",
                panel::counted(u64::try_from(found).unwrap_or(u64::MAX), "mod", "mods")
            ),
        )];
    }
    let mut parts = Vec::new();
    if mods.extender {
        parts.push(piece(Tone::Plain, "script extender"));
    }
    if !loading.is_empty() {
        parts.push(piece(
            Tone::Plain,
            format!("{} to load: {}", loading.len(), loading.join(", ")),
        ));
    }
    if mods.hosted() > 0 {
        parts.push(piece(
            Tone::Quiet,
            format!("{} left to their host", mods.hosted()),
        ));
    }
    if mods.skipped() > 0 {
        parts.push(piece(
            Tone::Warning,
            format!("{} skipped, same name", mods.skipped()),
        ));
    }
    panel::glued_parts(&parts)
}

/// The saves' fact: how many and when the newest was written; or none yet,
/// or none without the game.
fn saves_fact(screen: &Screen) -> Vec<Piece> {
    let saves = &screen.shelf.saves;
    let Some(newest) = saves.first() else {
        return vec![piece(
            Tone::Quiet,
            if screen.game.is_none() {
                "none: the game was not found"
            } else {
                "none yet: the game makes them as it plays"
            },
        )];
    };
    let count = u64::try_from(saves.len()).unwrap_or(u64::MAX);
    let mut parts = vec![piece(Tone::Plain, panel::counted(count, "save", "saves"))];
    if let Some(when) = newest
        .written
        .and_then(|written| when_words(written, screen.today))
    {
        parts.push(piece(Tone::Plain, format!("last written {when}")));
    }
    panel::glued_parts(&parts)
}

/// The backups' fact: how many and when the newest was made, or none yet.
fn backups_fact(screen: &Screen) -> Vec<Piece> {
    let copies = &screen.shelf.copies;
    let Some(newest) = copies.first() else {
        return vec![piece(Tone::Quiet, "none yet")];
    };
    let count = u64::try_from(copies.len()).unwrap_or(u64::MAX);
    panel::glued_parts(&[
        piece(Tone::Plain, panel::counted(count, "backup", "backups")),
        piece(
            Tone::Plain,
            format!("last made {}", day_words(newest.made, screen.today)),
        ),
    ])
}

/// The settings file's fact: where changes go, or the file read when
/// Ravana may not write it.
fn settings_fact(screen: &Screen) -> Vec<Piece> {
    match (&screen.file, &screen.config.source) {
        (Some(file), _) => vec![piece(
            Tone::Plain,
            panel::glued(&crate::words::shown_path(file)),
        )],
        (None, Some(source)) => panel::glued_parts(&[
            piece(Tone::Plain, crate::words::shown_path(source)),
            piece(Tone::Quiet, "read only"),
        ]),
        (None, None) => vec![piece(Tone::Quiet, "none: changes last for this start")],
    }
}

/// The logs' fact: when the last start was and its warnings and errors as
/// far as they are counted, or none yet.
fn logs_fact(screen: &Screen) -> Vec<Piece> {
    let Some(newest) = screen.logs.listed.first() else {
        return vec![piece(Tone::Quiet, "none yet: each start writes one")];
    };
    let when = newest
        .written
        .and_then(|written| when_words(written, screen.today))
        .unwrap_or_else(|| newest.name());
    let mut parts = vec![piece(Tone::Plain, format!("last start {when}"))];
    match &newest.count {
        Count::Counting => parts.push(piece(Tone::Quiet, "counting")),
        Count::Counted {
            warnings: 0,
            errors: 0,
        } => parts.push(piece(Tone::Quiet, "no warnings or errors")),
        Count::Counted { warnings, errors } => {
            if *errors > 0 {
                parts.push(piece(
                    Tone::Failed,
                    panel::counted(*errors, "error", "errors"),
                ));
            }
            if *warnings > 0 {
                parts.push(piece(
                    Tone::Warning,
                    panel::counted(*warnings, "warning", "warnings"),
                ));
            }
        }
        Count::Unread(_) => parts.push(piece(Tone::Quiet, "not counted")),
    }
    panel::glued_parts(&parts)
}

/// The newest saves, a row each under one label: the name, its size and
/// when it was written.
fn saves_band(screen: &Screen) -> Vec<Row> {
    screen
        .shelf
        .saves
        .iter()
        .take(SAVES_BAND)
        .enumerate()
        .map(|(index, save)| {
            let label = if index == 0 { "newest" } else { "" };
            let mut pieces = vec![
                piece(Tone::Quiet, format!("{label:<10}")),
                piece(Tone::Plain, save.name.clone()),
                piece(Tone::Quiet, " · "),
                piece(Tone::Plain, panel::bytes(save.size)),
            ];
            if let Some(when) = save
                .written
                .and_then(|written| when_words(written, screen.today))
            {
                pieces.push(piece(Tone::Quiet, " · "));
                pieces.push(piece(Tone::Plain, format!("written {when}")));
            }
            Row::text(pieces)
        })
        .collect()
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

/// The keys at the foot for the row chosen: [`keys_at`] that row.
fn keys(screen: &Screen) -> Row {
    keys_at(screen, screen.row)
}

/// The keys at the foot with the settings page's row `row` chosen: those
/// that do the most first, and how to move quietly on the right. On the
/// settings page Enter fetches the download chosen when its files are not
/// here and gets the BCPack tables when their row is chosen and they are
/// not, D fetches the files of the upscaler the card lacks, DLSS's on an
/// RTX card and AMD FSR's on an AMD card, and the arrows change no
/// download.
fn keys_at(screen: &Screen, row: usize) -> Row {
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
        Page::Settings => {
            let enter = if screen.imports_at(row) {
                "get"
            } else if screen.fetches_at(row).is_some() {
                "fetch"
            } else {
                "play"
            };
            let upscaler = screen.missing_upscaler().map(|extra| {
                let get = if extra == Extra::Fsr {
                    "get FSR"
                } else {
                    "get DLSS"
                };
                key("D", get, false)
            });
            Row::line(
                std::iter::once(key("Enter", enter, false))
                    .chain(upscaler)
                    .chain([
                        key("Esc", "quit", false),
                        key("G", "game", false),
                        key("S", "saves", false),
                        key("L", "log", false),
                        key("R", "reset", true),
                    ])
                    .flatten()
                    .collect(),
                match Item::ALL.get(row) {
                    Some(Item::Get(_) | Item::Tables) => "arrows choose",
                    _ => "arrows choose and change",
                },
            )
        }
        Page::Saves => Row::line(
            [key("Enter", "do", false), key("Esc", "back", true)].concat(),
            "arrows choose",
        ),
        Page::Log => Row::line(
            [key("Enter", "open", false), key("Esc", "back", true)].concat(),
            "arrows choose",
        ),
        Page::Game => Row::line(
            [
                key("Enter", "play", false),
                key("Esc", "back", false),
                key("R", "reset all", true),
            ]
            .concat(),
            "arrows choose and change",
        ),
    }
}

/// The game settings page: how many of the game's own settings there are
/// and how many the file sets, how many Series X values are known; the
/// settings under their groups on the left, each with its value, the
/// console's noted; and the one chosen on the right with what it changes,
/// when that takes effect, every value and what Enter does.
fn game_view(screen: &Screen, left: usize, right: usize) -> View {
    let settings = &screen.offered;
    let column = settings
        .iter()
        .map(|setting| setting.label.chars().count())
        .max()
        .unwrap_or(0)
        .min(left.saturating_sub(2 + GAME_VALUE));
    let mut list = Vec::new();
    let mut chosen = 0;
    let mut group = "";
    for (index, setting) in settings.iter().enumerate() {
        if setting.group != group {
            group = setting.group;
            list.push(Entry::Row(Row::text(vec![piece(Tone::Bold, group)])));
        }
        if index == screen.game_row {
            chosen = list.len();
        }
        let set = screen.game_values.get(setting.key).map(String::as_str);
        list.push(Entry::Row(game_row(
            setting,
            set,
            index == screen.game_row,
            column,
            left,
        )));
    }
    let setting = settings.get(screen.game_row);
    View {
        words: "game settings",
        context: context(screen),
        facts: game_facts(screen),
        saves: Vec::new(),
        list,
        chosen,
        pane: game_pane(screen, setting, right),
        about: about_of(screen, setting.map_or_else(String::new, game_about)),
        band: Band {
            texts: vec![
                about_of(
                    screen,
                    setting.map_or_else(String::new, |setting| setting.about.to_owned()),
                ),
                (Tone::Quiet, setting.map_or("", takes).to_owned()),
            ],
            kept: 2,
        },
        bands: settings.iter().map(game_band).collect(),
        keys: keys(screen),
        topic: None,
        held: settings
            .iter()
            .map(|setting| Held {
                pane: game_pane(screen, Some(setting), right),
                about: (Tone::Quiet, game_about(setting)),
                topic: None,
            })
            .collect(),
        every_keys: Vec::new(),
    }
}

/// When a change to `setting` made while the game runs takes effect.
const fn takes(setting: &Handed) -> &'static str {
    if setting.at_once {
        "A change takes effect at once."
    } else {
        "A change takes effect when the game next resets its picture, a short pause."
    }
}

/// What `setting` changes, and when a change made while the game runs
/// takes effect, in one text.
fn game_about(setting: &Handed) -> String {
    format!(
        "{}. {}",
        setting.about.trim_end_matches('.'),
        takes(setting)
    )
}

/// What the band says of `setting`: what it changes, and on a line of its
/// own when a change takes effect, both always shown.
fn game_band(setting: &Handed) -> Band {
    Band {
        texts: vec![
            (Tone::Quiet, setting.about.to_owned()),
            (Tone::Quiet, takes(setting).to_owned()),
        ],
        kept: 2,
    }
}

/// The row of the game's own `setting` in the list, `width` columns wide,
/// its value `set` in the file or none for the game's own: a mark when
/// `chosen`, its name in `column` columns, cut there when longer, its value
/// between the arrows' marks when chosen, and the console's noted.
fn game_row(setting: &Handed, set: Option<&str>, chosen: bool, column: usize, width: usize) -> Row {
    let shown = setting.shown(set);
    let name = format!("{:<column$}", panel::clip(setting.label, column));
    let (name_tone, value_tone, value) = if chosen {
        (Tone::Bold, Tone::Accent, format!("< {} >", shown.value))
    } else {
        (Tone::Plain, Tone::Plain, format!("  {}", shown.value))
    };
    let mut pieces = vec![
        mark(chosen),
        piece(name_tone, name),
        piece(value_tone, value),
    ];
    let used = panel::pieces_width(&pieces);
    pieces.extend(note(&shown, width.saturating_sub(used), Tone::Quiet));
    Row::text(pieces)
}

/// The game settings page's right pane for `setting`, `width` columns
/// wide: its name and the value the game gives it as a Series X, every
/// value it offers with the one set marked and the console's noted, and
/// what Enter does.
fn game_pane(screen: &Screen, setting: Option<&Handed>, width: usize) -> Pane {
    let Some(setting) = setting else {
        return Pane {
            heading: Row::line(vec![piece(Tone::Bold, "game settings")], ""),
            choices: Vec::new(),
            current: None,
            inline: None,
            plans: plan::game_page(screen),
            whole: false,
        };
    };
    let set = screen.game_values.get(setting.key).map(String::as_str);
    let console = setting.console.map_or_else(
        || String::from("Series X: not known yet"),
        |value| format!("Series X: {value}"),
    );
    let heading = Row::line(vec![piece(Tone::Bold, setting.label)], &console);
    let listed = setting.choices(set);
    let column = listed
        .iter()
        .map(|choice| choice.shown.value.chars().count())
        .max()
        .unwrap_or(0)
        + 2;
    Pane {
        heading,
        choices: listed
            .iter()
            .map(|choice| choice_row(choice, column, width))
            .collect(),
        current: listed.iter().position(|choice| choice.current),
        inline: Some(inline_choices(&listed)),
        plans: plan::game_page(screen),
        whole: false,
    }
}

/// The game settings page's facts: how many of the game's own settings
/// Ravana offers and how many the file sets; how many Series X values are
/// known.
fn game_facts(screen: &Screen) -> Vec<(Fact, Fact)> {
    let count = |items: usize| u64::try_from(items).unwrap_or(u64::MAX);
    let offered = count(screen.offered.len());
    let known = count(
        screen
            .offered
            .iter()
            .filter(|setting| setting.console.is_some())
            .count(),
    );
    let set = count(screen.game_values.len());
    vec![(
        Fact::new(
            "settings",
            panel::glued_parts(&[
                piece(Tone::Plain, format!("{offered} of the game's own")),
                piece(Tone::Plain, format!("{set} set here")),
            ]),
        ),
        Fact::new(
            "Series X",
            panel::glued_parts(&series_x_parts(offered, known)),
        ),
    )]
}

/// How many of the `offered` settings' Series X values are known: the
/// `known` ones, and those not yet while there are any.
fn series_x_parts(offered: u64, known: u64) -> Vec<Piece> {
    let mut parts = vec![piece(Tone::Plain, format!("{known} values known"))];
    if known < offered {
        parts.push(piece(Tone::Plain, format!("{} not yet", offered - known)));
    }
    parts
}

/// The saves page: where the saves, the game's storage and the backups
/// are; what it offers; and the saves now with what Enter does.
fn saves_view(screen: &Screen, left: usize, right: usize) -> View {
    let actions = screen.actions();
    let list: Vec<Entry> = actions
        .iter()
        .enumerate()
        .map(|(index, &action)| {
            Entry::Row(action_row(screen, action, index == screen.action, left))
        })
        .collect();
    let action = actions
        .get(screen.action)
        .copied()
        .unwrap_or(Action::BackUp);
    let bands = actions
        .iter()
        .flat_map(|&action| [action_about(action, false), action_about(action, true)])
        .map(|about| Band::one((Tone::Quiet, about.to_owned())))
        .collect();
    let about = about_of(
        screen,
        action_about(action, screen.armed.is_some()).to_owned(),
    );
    View {
        words: "saves",
        context: context(screen),
        facts: saves_facts(screen),
        saves: Vec::new(),
        chosen: screen.action.min(list.len().saturating_sub(1)),
        list,
        pane: saves_pane(screen, action, right),
        band: Band::one(about.clone()),
        about,
        bands,
        keys: keys(screen),
        topic: None,
        held: actions
            .iter()
            .flat_map(|&action| {
                [false, true].map(|armed| Held {
                    pane: saves_pane(screen, action, right),
                    about: (Tone::Quiet, action_about(action, armed).to_owned()),
                    topic: None,
                })
            })
            .collect(),
        every_keys: Vec::new(),
    }
}

/// The saves page's facts, a line each, as folders are long: the folders
/// of the saves and the game's storage, and of the backups.
fn saves_facts(screen: &Screen) -> Vec<(Fact, Fact)> {
    if screen.game.is_none() {
        return vec![(
            Fact::new(
                "saves",
                vec![piece(Tone::Warning, "none: the game was not found")],
            ),
            Fact::default(),
        )];
    }
    let shown = |path: &std::path::Path| {
        vec![piece(
            Tone::Plain,
            panel::glued(&crate::words::shown_path(path)),
        )]
    };
    let places = &screen.shelf.places;
    places
        .parts
        .iter()
        .map(|part| Fact::new(part.name, shown(&part.folder)))
        .chain(std::iter::once(Fact::new(
            "backups",
            shown(&places.backups),
        )))
        .map(|fact| (fact, Fact::default()))
        .collect()
}

/// The row of `action` on the saves page, `width` columns wide: marked when
/// `chosen`, a backup with how it was made and its saves after it.
fn action_row(screen: &Screen, action: Action, chosen: bool, width: usize) -> Row {
    let none = Shown {
        value: String::new(),
        note: Vec::new(),
        brief: String::new(),
        warning: false,
    };
    match action {
        Action::BackUp => listed(chosen, String::from("back up the saves now"), &none, width),
        Action::BringBack(at) => match screen.shelf.copies.get(at) {
            Some(backup) => {
                let (text, shown) = backup_words(backup, screen.today);
                listed(chosen, text, &shown, width)
            }
            None => listed(chosen, String::from("bring back"), &none, width),
        },
        Action::Open => listed(chosen, String::from("open the saves folder"), &none, width),
    }
}

/// The saves page's right pane, `width` columns wide: the saves newest
/// first, their sizes and when they were written, and what Enter does
/// with `action`.
fn saves_pane(screen: &Screen, action: Action, width: usize) -> Pane {
    let saves = &screen.shelf.saves;
    let count = u64::try_from(saves.len()).unwrap_or(u64::MAX);
    let heading = Row::line(
        vec![piece(Tone::Bold, "saves")],
        &if saves.is_empty() {
            String::new()
        } else {
            format!("{} · newest first", panel::counted(count, "save", "saves"))
        },
    );
    let mut choices: Vec<Row> = if saves.is_empty() {
        text_rows(
            if screen.game.is_none() {
                "none: the game was not found"
            } else {
                "none yet: the game makes them as it plays"
            },
            Tone::Quiet,
            width,
        )
    } else {
        let column = saves
            .iter()
            .take(SAVES_SHOWN)
            .map(|save| save.name.chars().count())
            .max()
            .unwrap_or(0)
            + 2;
        saves
            .iter()
            .take(SAVES_SHOWN)
            .map(|save| {
                let mut parts = vec![panel::bytes(save.size)];
                parts.extend(
                    save.written
                        .and_then(|written| when_words(written, screen.today)),
                );
                let choice = Choice {
                    shown: Shown {
                        value: save.name.clone(),
                        note: parts,
                        brief: String::new(),
                        warning: false,
                    },
                    current: false,
                    honoured: true,
                };
                choice_row(&choice, column, width)
            })
            .collect()
    };
    if saves.len() > SAVES_SHOWN {
        choices.extend(text_rows(
            &format!("and {} more", saves.len() - SAVES_SHOWN),
            Tone::Quiet,
            width,
        ));
    }
    Pane {
        heading,
        choices,
        current: None,
        inline: None,
        plans: plan::saves_page(screen, action),
        whole: true,
    }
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
fn backup_words(backup: &Backup, today: Option<Local>) -> (String, Shown) {
    let how = match backup.how.as_str() {
        saves::AUTOMATIC => "before a start",
        saves::BEFORE => "before one was brought back",
        _ => "asked for",
    };
    let count = u64::try_from(backup.saves).unwrap_or(u64::MAX);
    (
        format!("bring back {}", day_words(backup.made, today)),
        Shown {
            value: String::new(),
            note: vec![how.to_owned(), panel::counted(count, "save", "saves")],
            brief: String::new(),
            warning: false,
        },
    )
}

/// The log page: the logs folder, the logs of the last starts to open, and
/// the one chosen with its size and its warnings and errors.
fn log_view(screen: &Screen, left: usize, right: usize) -> View {
    let openings = screen.openings();
    let mut list = Vec::new();
    if screen.logs.listed.is_empty() {
        list.push(Entry::Row(Row::item(Mark::Waiting, NO_LOGS, "")));
    }
    let first = list.len();
    for (index, &opening) in openings.iter().enumerate() {
        list.push(Entry::Row(opening_row(
            screen,
            opening,
            index == screen.opening,
            left,
        )));
    }
    let opening = openings
        .get(screen.opening)
        .copied()
        .unwrap_or(Opening::Folder);
    View {
        words: "logs",
        context: context(screen),
        facts: vec![(
            Fact::new(
                "logs",
                vec![piece(
                    Tone::Plain,
                    panel::glued(&crate::words::shown_path(&screen.config.logs_dir())),
                )],
            ),
            Fact::default(),
        )],
        saves: Vec::new(),
        chosen: first + screen.opening.min(openings.len().saturating_sub(1)),
        list,
        pane: log_pane(screen, opening, right),
        about: about_of(screen, opening_about(screen, opening)),
        band: Band::one(about_of(screen, opening_about(screen, opening))),
        bands: openings
            .iter()
            .map(|&opening| Band::one((Tone::Quiet, opening_about(screen, opening))))
            .collect(),
        keys: keys(screen),
        topic: None,
        held: openings
            .iter()
            .map(|&opening| Held {
                pane: log_pane(screen, opening, right),
                about: (Tone::Quiet, opening_about(screen, opening)),
                topic: None,
            })
            .collect(),
        every_keys: Vec::new(),
    }
}

/// The row of `opening` on the log page, `width` columns wide: a log by
/// when it was written with its size after it, or the logs folder.
fn opening_row(screen: &Screen, opening: Opening, chosen: bool, width: usize) -> Row {
    let (text, size) = match opening {
        Opening::Log(at) => screen
            .logs
            .listed
            .get(at)
            .map_or_else(Default::default, |log| log_words(log, screen.today)),
        Opening::Folder => (String::from("open the logs folder"), String::new()),
    };
    let shown = Shown {
        value: String::new(),
        brief: size.clone(),
        note: if size.is_empty() {
            Vec::new()
        } else {
            vec![size]
        },
        warning: false,
    };
    listed(chosen, text, &shown, width)
}

/// The log page's right pane, `width` columns wide: the log chosen by name
/// with its size, its warnings and errors as far as they are counted, and
/// what Enter does; or the logs folder.
fn log_pane(screen: &Screen, opening: Opening, width: usize) -> Pane {
    let log = match opening {
        Opening::Log(at) => screen.logs.listed.get(at),
        Opening::Folder => None,
    };
    let (heading, choices) = match log {
        Some(log) => (
            Row::line(vec![piece(Tone::Bold, log.name())], &panel::bytes(log.size)),
            count_rows(&log.count, width),
        ),
        None => (
            Row::line(vec![piece(Tone::Bold, "the logs folder")], ""),
            text_rows(
                &crate::words::shown_path(&screen.config.logs_dir()),
                Tone::Plain,
                width,
            ),
        ),
    };
    Pane {
        heading,
        choices,
        current: None,
        inline: None,
        plans: plan::log_page(opening),
        whole: true,
    }
}

/// A log's warnings and errors as `count` has them, a row each, `width`
/// columns wide.
fn count_rows(count: &Count, width: usize) -> Vec<Row> {
    match count {
        Count::Counting => text_rows(
            "its warnings and errors are being counted",
            Tone::Quiet,
            width,
        ),
        Count::Counted { warnings, errors } => {
            let row = |count: u64, one: &str, many: &str, tone: Tone| {
                if count == 0 {
                    text_rows(&format!("no {many}"), Tone::Quiet, width)
                } else {
                    text_rows(&panel::counted(count, one, many), tone, width)
                }
            };
            let mut rows = row(*warnings, "warning", "warnings", Tone::Warning);
            rows.extend(row(*errors, "error", "errors", Tone::Failed));
            rows
        }
        Count::Unread(why) => text_rows(&format!("not counted: {why}"), Tone::Quiet, width),
    }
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

/// What `opening` on the log page does: a log opens in Notepad, its
/// warnings and errors told beside it, and the folder in File Explorer.
fn opening_about(screen: &Screen, opening: Opening) -> String {
    match opening {
        Opening::Log(at) => screen.logs.listed.get(at).map_or_else(String::new, |log| {
            format!(
                "Opens {} in Notepad, the log of that start of the game.",
                log.name()
            )
        }),
        Opening::Folder => String::from("Opens the folder of Ravana's logs in File Explorer."),
    }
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
    use std::path::PathBuf;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use ravana_core::choices;
    use ravana_core::graphics::{FrameGeneration, RayTracing, TextureDetail};
    use ravana_core::panel::{
        COLOURED, Glyphs, NARROWEST, PLAIN, Tone, square_glyph, stray_glyphs, visible_width,
    };
    use ravana_sys::clock::Local;
    use ravana_sys::scheduling::{Scheduling, Standing};

    use super::{NOTICES, day_words, left_width, render};
    use crate::get::Extra;
    use crate::guard::widths;
    use crate::launch::logs::{Count, Log, Logs};
    use crate::launch::model::tests::UNSCHEDULED;
    use crate::launch::model::{self, Row as Item};
    use crate::launch::saves::{AUTOMATIC, Backup, Places, Save, Shelf};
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

    /// The day of a moment in December 2026 on the PC's clock, and the
    /// moment `days` days from it at `hour`:`minute`.
    fn clock_at(days: i64, hour: u64, minute: u64) -> (Local, SystemTime) {
        let base = UNIX_EPOCH + Duration::from_secs(1_796_202_279);
        let now = ravana_sys::clock::local(base).unwrap();
        let since = u64::from(now.hour) * 3600 + u64::from(now.minute) * 60 + u64::from(now.second);
        let at = base - Duration::from_secs(since) + Duration::from_secs(hour * 3600 + minute * 60);
        let shift = Duration::from_secs(days.unsigned_abs() * 86_400);
        (now, if days < 0 { at - shift } else { at + shift })
    }

    /// The screen the design draws: the upscaling left to Ravana, DLSS
    /// Balanced on the laptop's RTX card, and its row chosen, every
    /// download here, four saves the newest written yesterday at 23:12 and
    /// changed since the six backups, the newest made today at 13:50, and
    /// the log of the last start, today at 14:02, holding two warnings;
    /// Ravana's home shown where it is on any PC.
    fn designed() -> Screen {
        let mut screen = screen();
        let home = PathBuf::from(r"%LOCALAPPDATA%\Ravana");
        screen.config.home = home.clone();
        screen.file = Some(home.join("ravana.toml"));
        screen.row = row_of(choices::Setting::Upscaling);
        screen.kept = Extra::ALL.to_vec();
        let (today, newest) = clock_at(-1, 23, 12);
        screen.today = Some(today);
        let save = |name: &str, size: u64, written: SystemTime| Save {
            name: name.to_owned(),
            size,
            written: Some(written),
        };
        let places = Places::of(&home.join("data"), None, "7952987A");
        screen.shelf = Shelf {
            saves: vec![
                save("Story", 1_310_720, newest),
                save("Settings", 2_048, newest - Duration::from_mins(10)),
                save("Profile", 40_960, newest - Duration::from_hours(24)),
                save("Photos", 524_288, newest - Duration::from_hours(48)),
            ],
            copies: (0..6_u16)
                .map(|step| Backup {
                    folder: places.backups.join(format!("backup {step}")),
                    made: Local {
                        hour: 13 - step,
                        minute: 50,
                        second: 0,
                        ..today
                    },
                    how: String::from(AUTOMATIC),
                    saves: 4,
                })
                .collect(),
            changed: true,
            places,
        };
        let (_, started) = clock_at(0, 14, 2);
        screen.logs = Logs::shown(vec![Log {
            path: home.join("logs").join("game-1796202279.log"),
            size: 1_234_567,
            written: Some(started),
            count: Count::Counted {
                warnings: 2,
                errors: 0,
            },
        }]);
        screen
    }

    /// The design's wide screen, 118 columns by 35 rows, its 32 and the
    /// notice's box's three, as drawn without colour.
    const DESIGNED_WIDE: &str = "\
╭───────────────────────────────────────────────────────────────────────────────────────────────────────────────────╮
│ RAVANA 0.9.0-beta2 · ready to play                                                        1.0.2.1 · Xbox Series X │
├───────────────────────────────────────────────────────────────────────────────────────────────────────────────────┤
│ graphics  NVIDIA GeForce RTX 5070 Laptop GPU         display   2560x1600 · 240 Hz                                 │
│           8 GB · driver 621.47                       saves     4 saves · last written yesterday 23:12             │
│ game      D:\\Games\\MyDump                            backups   6 backups · last made today 13:50                  │
│ settings  %LOCALAPPDATA%\\Ravana\\ravana.toml          logs      last start today 14:02 · 2 warnings                │
├───────────────────────────────────────────────────────────────────────────────────────────────────────────────────┤
│ Ravana keeps the console's picture by default: its frame rate comes from doing the work efficiently.              │
│ Prefer frames over texture detail? Set textures to larp mode, lowered by GPU memory as other builds do.           │
├────────────────────────────────────────────────────┬──────────────────────────────────────────────────────────────┤
│   preset              performance                  │ upscaling                                    auto by default │
│ » upscaling         < auto > · DLSS Performance    │ ● auto                       DLSS Performance · 1280x800     │
│   DLSS model          auto · M                     │   the game's own             as the console                  │
│   sharpening          auto · off · as the console  │   DLAA                       2560x1600 · every pixel         │
│   frame generation    off                          │   DLSS Quality               1696x1056 · 44% of the pixels   │
│   ray tracing         DXR hardware acceleration    │   DLSS Balanced              1472x928 · 33% of the pixels    │
│   frame rate          30 a second · as the console │   DLSS Performance           1280x800 · 25% of the pixels    │
│   display             fullscreen                   │   DLSS Ultra Performance     853x533 · 11% of the pixels     │
│   monitor             NE160QDM-NZC                 │   AMD FSR Native AA          2560x1600 · every pixel         │
│   resolution          auto · 2560x1600             │   AMD FSR Quality            1696x1056 · 44% of the pixels   │
│   refresh rate        auto · 240 Hz                │   AMD FSR Balanced           1504x928 · 34% of the pixels    │
│   output              auto · 2560x1600             │   AMD FSR Performance        1280x800 · 25% of the pixels    │
│   and 10 more                                      │   AMD FSR Ultra Performance  848x528 · 11% of the pixels     │
├────────────────────────────────────────────────────┴──────────────────────────────────────────────────────────────┤
│ DLSS draws the scene smaller and NVIDIA's model rebuilds the detail at the output's size; the game's own upscaler │
│ is the one the console uses.                                                                                      │
│ Auto by default.                                                                                                  │
│                                                                                                                   │
├───────────────────────────────────────────────────────────────────────────────────────────────────────────────────┤
│ Enter play · Esc quit · G game · S saves · L log · R reset                               arrows choose and change │
├───────────────────────────────────────────────────────────────────────────────────────────────────────────────────┤
│ Released under GPL-3.0 license                                                           Made with ♥ in Sri Lanka │
╰───────────────────────────────────────────────────────────────────────────────────────────────────────────────────╯";

    /// The design's narrow screen, 96 columns by 29 rows, its 26 and the
    /// notice's box's three, as drawn without colour.
    const DESIGNED_NARROW: &str = "\
╭─────────────────────────────────────────────────────────────────────────────────────────────╮
│ RAVANA 0.9.0-beta2 · ready to play                                  1.0.2.1 · Xbox Series X │
│ graphics  NVIDIA GeForce RTX 5070 Laptop GPU         display   2560x1600 · 240 Hz           │
├─────────────────────────────────────────────────────────────────────────────────────────────┤
│ Ravana keeps the console's picture and gets its frame rate from efficient work.             │
│ Prefer frames? Set textures to larp mode, lowered by GPU memory as other builds do.         │
├────────────────────────────────────────────────────┬────────────────────────────────────────┤
│   preset              performance                  │ upscaling              auto by default │
│ » upscaling         < auto > · DLSS Performance    │ ● auto                                 │
│   DLSS model          auto · M                     │   the game's own                       │
│   sharpening          auto · off · as the console  │   DLAA                       2560x1600 │
│   frame generation    off                          │   DLSS Quality               1696x1056 │
│   ray tracing         DXR hardware acceleration    │   DLSS Balanced              1472x928  │
│   frame rate          30 a second · as the console │   DLSS Performance           1280x800  │
│   display             fullscreen                   │   DLSS Ultra Performance     853x533   │
│   monitor             NE160QDM-NZC                 │   AMD FSR Native AA          2560x1600 │
│   resolution          auto · 2560x1600             │   AMD FSR Quality            1696x1056 │
│   refresh rate        auto · 240 Hz                │   AMD FSR Balanced           1504x928  │
│   and 11 more                                      │   and 2 more                           │
├────────────────────────────────────────────────────┴────────────────────────────────────────┤
│ DLSS draws the scene smaller and NVIDIA's model rebuilds the detail at the output's size;   │
│ the game's own upscaler is the one the console uses.                                        │
│ Auto by default.                                                                            │
├─────────────────────────────────────────────────────────────────────────────────────────────┤
│ Enter play · Esc quit · G game · S saves · L log · R reset         arrows choose and change │
├─────────────────────────────────────────────────────────────────────────────────────────────┤
│ Released under GPL-3.0 license                                     Made with ♥ in Sri Lanka │
╰─────────────────────────────────────────────────────────────────────────────────────────────╯";

    /// The screen the design draws comes out as its two mockups, each on a
    /// console the notice's box's three rows taller, the box under the facts
    /// and the rest as the design: 118 columns by 35 rows with every fact,
    /// the whole list and what the row does in the right pane, and 96 by 29
    /// with no facts, the list scrolled around the row chosen and what the
    /// row does in the right pane.
    #[test]
    fn draws_the_design() {
        let screen = designed();
        assert_eq!(render(&screen, 118, 35, &PLAIN).join("\n"), DESIGNED_WIDE);
        assert_eq!(render(&screen, 96, 29, &PLAIN).join("\n"), DESIGNED_NARROW);
    }

    /// The monitor's row with one, two and three made-up monitors: the one
    /// monitor by its name, bold with nothing to step to; auto, Windows'
    /// main display, then each monitor with its desktop's mode and the
    /// route its frames take from the card the game draws on, the display
    /// fact naming the monitor the game goes on; a saved monitor that is not
    /// connected read as auto, its resolution kept for it, and what Enter
    /// does saying so.
    #[test]
    fn draws_the_monitors() {
        use crate::launch::model::tests::{desk, panel, studio};
        use ravana_core::monitor::{Resolution, Wanted};
        let mut screen = designed();
        screen.row = row_of(choices::Setting::Monitor);
        let one = render(&screen, 118, 32, &PLAIN).join("\n");
        assert!(
            one.contains("│ » monitor             NE160QDM-NZC "),
            "{one}"
        );
        assert!(
            one.contains("│ ● NE160QDM-NZC  2560x1600 @ 240 Hz "),
            "{one}"
        );
        screen.pc.monitors = vec![panel(), studio()];
        let two = render(&screen, 118, 32, &PLAIN).join("\n");
        assert!(
            two.contains("│ » monitor           < auto > · main display "),
            "{two}"
        );
        assert!(
            two.contains("│   Studio 27     3440x1440 @ 100 Hz · straight from the card "),
            "{two}"
        );
        screen.pc.monitors = vec![panel(), studio(), desk()];
        screen.config.monitor = Some(Wanted::Id(
            "Desk 24 (DEF5678@5&20b&0&UID8)".parse().unwrap(),
        ));
        let three = render(&screen, 160, 40, &PLAIN).join("\n");
        assert!(
            three.contains("│ ● Desk 24       1920x1080 @ 75 Hz · through another card "),
            "{three}"
        );
        assert!(
            three.contains("display   Desk 24 · 1920x1080 · 75 Hz "),
            "{three}"
        );
        assert!(
            three.contains("· fullscreen on Desk 24 at 1920x1080 @ 75 Hz: through another card"),
            "{three}"
        );
        screen.config.monitor = Some(Wanted::Id("Gone 27 (GHI1111#S9)".parse().unwrap()));
        screen.config.resolution = Some(Resolution {
            width: 1920,
            height: 1080,
        });
        screen.row = row_of(choices::Setting::Resolution);
        let gone = render(&screen, 160, 40, &PLAIN).join("\n");
        assert!(
            gone.contains("< auto > · 2560x1600 · kept for Gone 27"),
            "{gone}"
        );
        assert!(gone.contains("the saved Gone 27 is not"), "{gone}");
        aligned(&screen);
    }

    /// A driver older than the oldest Ravana is known to work with is
    /// shown as a warning beside the card's memory, with the release to
    /// update to, and the frame keeps its size.
    #[test]
    fn warns_of_an_old_driver() {
        let mut screen = designed();
        screen.pc.driver = Some(String::from("617.14"));
        screen.pc.driver_old = true;
        let drawn = render(&screen, 118, 32, &PLAIN);
        assert_eq!(drawn.len(), render(&designed(), 118, 32, &PLAIN).len());
        let text = drawn.join("\n");
        assert!(
            text.contains("8 GB · driver 617.14 · update to 621.47 "),
            "{text}"
        );
        let coloured = render(&screen, 118, 32, &COLOURED).join("\n");
        assert!(coloured.contains("\x1b[33mdriver"), "{coloured}");
    }

    /// With mods in the folders a row names them: the script extender, the
    /// files a start loads by name, those left to their host and those
    /// skipped; with none there is no row, and with `RAVANA_MODS=0` it says
    /// they are off and how many were found.
    #[test]
    fn lists_the_mods_a_start_loads() {
        use ravana_core::mods::Event;
        let mut screen = designed();
        let without = render(&screen, 118, 32, &PLAIN).join("\n");
        assert!(!without.contains("│ mods "), "{without}");
        screen.mods = super::super::Mods {
            off: false,
            planned: vec![
                Event::Loaded(PathBuf::from(r"C:\Ravana\mods\host.dll")),
                Event::Loaded(PathBuf::from(r"C:\Ravana\mods\camera.asi")),
                Event::LeftToHost {
                    file: PathBuf::from(r"C:\Ravana\mods\trainer.asi"),
                    host: PathBuf::from(r"C:\Ravana\mods\host.dll"),
                },
                Event::Skipped(PathBuf::from(r"C:\Ravana\mods\camera.asi")),
            ],
            extender: true,
        };
        let text = render(&screen, 118, 40, &PLAIN).join("\n");
        assert!(
            text.contains(
                "mods      script extender · 2 to load: host.dll, camera.asi · 1 left to their host · 1 skipped, same name"
            ),
            "{text}"
        );
        screen.mods.off = true;
        let off = render(&screen, 118, 40, &PLAIN).join("\n");
        assert!(
            off.contains("mods      off (RAVANA_MODS=0): 4 mods found"),
            "{off}"
        );
    }

    /// Whether the line of `lines`, drawn in colour, that shows `text` is
    /// drawn in the warning tone.
    fn warned(lines: &[String], text: &str) -> bool {
        lines
            .iter()
            .find(|line| visible(line).contains(text))
            .is_some_and(|line| line.contains("\x1b[33m"))
    }

    /// The screen the design draws with hardware-accelerated GPU
    /// scheduling off on the RTX card, as it opens, the news warning of it.
    fn unscheduled() -> Screen {
        let mut screen = designed();
        screen.pc.scheduling = Some(UNSCHEDULED);
        screen.news = model::opening_news(&screen.pc);
        screen
    }

    /// With hardware-accelerated GPU scheduling off on the RTX card, the
    /// screen opens with the warning in the band, in the warning tone in
    /// place of what the row does, and scheduling off beside the driver in
    /// the warning tone too, the frame as the design's; once a key takes
    /// the news away, the fact stays and the band says what the row does.
    #[test]
    fn opens_warning_that_scheduling_is_off() {
        let screen = unscheduled();
        let (_, news) = screen.news.clone().unwrap();
        let drawn = render(&screen, 118, 32, &PLAIN);
        assert_eq!(shape(&drawn), shape(&render(&designed(), 118, 32, &PLAIN)));
        assert_eq!(
            band_of(&drawn).join(" "),
            format!("{news} Auto by default.")
        );
        let text = drawn.join("\n");
        assert!(
            text.contains("│           8 GB · driver 621.47 · scheduling off   "),
            "{text}"
        );
        let coloured = render(&screen, 118, 32, &COLOURED);
        assert!(warned(
            &coloured,
            "Hardware-accelerated GPU scheduling is off"
        ));
        assert!(warned(&coloured, "Turn it on in Windows"));
        assert!(
            coloured.join("\n").contains("\x1b[33mscheduling"),
            "{coloured:#?}"
        );
        let mut later = screen;
        later.news = None;
        let drawn = render(&later, 118, 32, &PLAIN);
        assert!(drawn.join("\n").contains("· scheduling off"));
        assert_eq!(
            band_of(&drawn),
            band_of(&render(&designed(), 118, 32, &PLAIN))
        );
    }

    /// With scheduling off, frame generation chosen lists each of DLSS's
    /// frames as needing GPU scheduling, in the warning tone; asking for
    /// DLSS's frames, its row warns that GPU scheduling is off, short where
    /// chosen, and at the sizes consoles open at, the designs' and the
    /// README's, its pane keeps every choice, then what Enter does with the
    /// step saying no frames are generated and why, as with scheduling on,
    /// and how to turn it on whole or not at all; at the README's size and
    /// Windows' own console size the step says how. On a console tall
    /// enough the step says how at every width, folded and compact too;
    /// chosen or not, the lines align at every width.
    #[test]
    fn frame_generation_says_why_without_scheduling() {
        let mut screen = unscheduled();
        screen.news = None;
        screen.row = row_of(choices::Setting::FrameGeneration);
        let drawn = render(&screen, 118, 40, &PLAIN);
        assert!(
            drawn
                .iter()
                .any(|line| line.contains("DLSS 2x ") && line.contains("needs GPU scheduling")),
            "{drawn:#?}"
        );
        assert!(warned(
            &render(&screen, 118, 40, &COLOURED),
            "needs GPU scheduling"
        ));
        screen.config.graphics.frame_generation = FrameGeneration::Dlss2x;
        let text = render(&screen, 118, 40, &PLAIN).join("\n");
        assert!(
            text.contains("│ » frame generation  < DLSS 2x > · scheduling off "),
            "{text}"
        );
        let brief = "· no frames generated: GPU scheduling is off";
        let step = format!("{brief}; {}", crate::words::SCHEDULING_ON);
        let mut on = designed();
        on.row = screen.row;
        on.config.graphics.frame_generation = FrameGeneration::Dlss2x;
        for (columns, rows) in
            SIZES
                .into_iter()
                .chain([(120, 30), (118, 30), (120, 28), (100, 30), (96, 27)])
        {
            let lines = render(&screen, columns, rows, &PLAIN);
            let right = right_pane(&lines, columns);
            assert!(
                right_pane(&render(&on, columns, rows, &PLAIN), columns)
                    .contains("Enter starts the game")
            );
            assert!(
                right.contains("Enter starts the game") && right.contains("AMD FSR 2x"),
                "{columns}x{rows}: {right}"
            );
            assert!(
                (1..Item::ALL.len()).all(|left| !right.contains(&format!("and {left} more"))),
                "{columns}x{rows}: {right}"
            );
            let right = flowed(&right);
            assert!(right.contains(brief), "{columns}x{rows}: {right}");
            assert!(
                right.contains(&step) || !right.contains(&format!("{brief};")),
                "{columns}x{rows}: {right}"
            );
        }
        for (columns, rows) in [(96, 27), (120, 30)] {
            let right = flowed(&right_pane(
                &render(&screen, columns, rows, &PLAIN),
                columns,
            ));
            assert!(right.contains(&step), "{columns}x{rows}: {right}");
        }
        for columns in (40..=NARROWEST).chain(widths().map(|width| width + 1)) {
            let lines = render(&screen, columns, 60, &PLAIN);
            let drawn = if columns >= 94 {
                right_pane(&lines, columns)
            } else {
                lines
                    .iter()
                    .map(|line| visible(line).replace('│', " "))
                    .collect::<Vec<_>>()
                    .join(" ")
            };
            assert!(flowed(&drawn).contains(&step), "{columns}: {drawn}");
        }
        aligned(&screen);
        screen.row = 0;
        let text = render(&screen, 118, 40, &PLAIN).join("\n");
        assert!(
            text.contains("│   frame generation    DLSS 2x · GPU scheduling off "),
            "{text}"
        );
        aligned(&screen);
    }

    /// Every word of the warning the screen opens with is drawn at every
    /// width from 40 columns to 300, framed, folded or compact, with each
    /// row chosen, on consoles from 22 rows up, the folded list scrolling to
    /// keep it, as the news is never cut; so too the warnings of a restart
    /// to come and of a switch Windows kept off, at 22 rows; and their
    /// lines align at every width.
    #[test]
    fn the_scheduling_warning_never_cuts() {
        let off = |switch| {
            let mut screen = designed();
            screen.pc.scheduling = Some(Scheduling::Supported {
                on: false,
                by_default: false,
                switch,
            });
            screen.news = model::opening_news(&screen.pc);
            screen
        };
        let rows_chosen = [0, row_of(choices::Setting::RayTracing), Item::ALL.len() - 1];
        for (mut screen, rows_chosen, heights) in [
            (
                off(Standing::Agrees),
                &rows_chosen[..],
                &[22, 25, 30, 80][..],
            ),
            (off(Standing::Restart), &rows_chosen[..1], &[22][..]),
            (off(Standing::Unheeded), &rows_chosen[..1], &[22][..]),
        ] {
            let (_, news) = screen.news.clone().unwrap();
            for &row in rows_chosen {
                screen.row = row;
                for columns in (40..=NARROWEST).chain(widths().map(|width| width + 1)) {
                    for &rows in heights {
                        let drawn: String = render(&screen, columns, rows, &PLAIN)
                            .iter()
                            .map(|line| visible(line))
                            .collect::<Vec<_>>()
                            .join(" ");
                        for word in news.split(' ') {
                            assert!(drawn.contains(word), "{columns}x{rows} {row}: {word}");
                        }
                    }
                }
            }
            aligned(&screen);
        }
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

    /// `screen` with DLSS fetched and the row that fetches FSR chosen.
    fn fetching(mut screen: Screen) -> Screen {
        screen.kept = vec![Extra::Dlss];
        screen.row = Item::ALL
            .iter()
            .position(|row| *row == Item::Get(Extra::Fsr))
            .unwrap();
        screen
    }

    /// `screen` on `page`.
    fn on_page(mut screen: Screen, page: Page) -> Screen {
        screen.page = page;
        screen
    }

    /// `screen` on the game settings page with sun shadows set to ultra and
    /// gamma to 17 in the file.
    fn game_page(mut screen: Screen) -> Screen {
        screen.page = Page::Game;
        screen
            .game_values
            .insert(String::from("sun_shadows"), String::from("ultra"));
        screen
            .game_values
            .insert(String::from("gamma"), String::from("17"));
        screen
    }

    /// The game settings page, 118 columns by 32 rows and 96 by 26: how
    /// many of the game's own settings there are, how many the file sets
    /// and how many Series X values are known in the facts band; the
    /// settings under their groups on the left, the list scrolling past
    /// what fits, each with the value the file sets or the game's own, the
    /// console's noted; on the right the setting chosen with its Series X
    /// value, every value it offers and what Enter does; what it changes
    /// and when in the band under the panes.
    #[test]
    fn draws_the_game_page() {
        let screen = game_page(designed());
        assert_eq!(render(&screen, 118, 32, &PLAIN).join("\n"), GAME_WIDE);
        assert_eq!(render(&screen, 96, 26, &PLAIN).join("\n"), GAME_NARROW);
    }

    /// The game settings page lists every one of the game's own settings
    /// under the table's groups, in their order, and every word of what
    /// each changes, of when that takes effect and of its name is drawn at
    /// every width with it chosen, framed, folded or compact.
    #[test]
    fn game_page_never_cuts() {
        let mut screen = game_page(designed());
        let groups: Vec<&str> = ravana_title::hooks::Group::ALL
            .into_iter()
            .map(ravana_title::hooks::Group::name)
            .collect();
        let mut seen: Vec<&str> = Vec::new();
        for setting in &screen.offered {
            if seen.last() != Some(&setting.group) {
                seen.push(setting.group);
            }
        }
        assert_eq!(seen, groups);
        assert_eq!(screen.offered.len(), ravana_title::hooks::offered().len());
        for row in (0..screen.offered.len()).step_by(9) {
            screen.game_row = row;
            let setting = screen.offered[row].clone();
            let about = super::game_about(&setting);
            for columns in (40..=NARROWEST).chain(widths().step_by(4).map(|width| width + 1)) {
                let drawn: String = render(&screen, columns, 60, &PLAIN)
                    .iter()
                    .map(|line| visible(line))
                    .collect::<Vec<_>>()
                    .join(" ");
                for word in about.split(' ').chain([setting.label]) {
                    assert!(drawn.contains(word), "{columns} {}: {word}", setting.key);
                }
            }
        }
    }

    /// With ray tracing on the RT cores, where the game's rays bring the
    /// light the dark areas' fill light stands in for, the ray tracing row
    /// reads DXR hardware acceleration and the dark areas row is greyed like
    /// the rows this build lacks and reads not with ray tracing, the rest
    /// of the list as the design draws it at a height that shows the whole
    /// list; chosen, its right pane says it takes effect only with ray
    /// tracing off and what Enter does says the game's rays light shaded
    /// places; chosen or not, the lines align at every width.
    #[test]
    fn dark_areas_step_aside_for_ray_tracing() {
        let mut screen = designed();
        screen.config.graphics.ray_tracing = RayTracing::Hardware;
        let lines = render(&screen, 118, 41, &PLAIN);
        let design = render(&designed(), 118, 41, &PLAIN);
        let at = |label: &str| design.iter().position(|line| line.contains(label)).unwrap();
        let (row, rays) = (at("dark areas"), at("ray tracing"));
        let left = |line: &str| line.chars().take(54).collect::<String>();
        assert_eq!(
            left(&lines[row]),
            "│   dark areas          0.8 · not with ray tracing   │"
        );
        assert_eq!(
            left(&lines[rays]),
            "│   ray tracing         DXR hardware acceleration    │"
        );
        for (index, line) in lines
            .iter()
            .enumerate()
            .filter(|&(index, _)| index != row && index != rays)
        {
            assert_eq!(left(line), left(&design[index]), "{index}");
        }
        let coloured = render(&screen, 118, 41, &COLOURED);
        assert!(
            coloured[row].contains("\x1b[90mdark areas"),
            "{}",
            coloured[row]
        );
        screen.row = Item::ALL
            .iter()
            .position(|item| *item == Item::Setting(choices::Setting::DarkAreas))
            .unwrap();
        let chosen = render(&screen, 118, 32, &PLAIN).join("\n");
        assert!(chosen.contains("» dark areas"), "{chosen}");
        assert!(chosen.contains("only with ray tracing off │"), "{chosen}");
        assert!(
            chosen.contains("· the game's rays light shaded places"),
            "{chosen}"
        );
        aligned(&screen);
        screen.row = 0;
        aligned(&screen);
    }

    /// The saves page, the log page, and the settings page with a download
    /// chosen whose files are not here, drawn 118 columns by 32 rows: the
    /// saves page's folders a line each, its actions on the left and the
    /// saves newest first with what Enter does on the right; the log page's
    /// folder, its logs on the left and the one chosen with its size and
    /// counts on the right; and Enter fetching the download, how much from
    /// where, checked and kept, then starting the game.
    #[test]
    fn draws_the_pages() {
        let draw = |screen: &Screen| render(screen, 118, 32, &PLAIN).join("\n");
        assert_eq!(draw(&on_page(designed(), Page::Saves)), SAVES);
        assert_eq!(draw(&on_page(designed(), Page::Log)), LOGS);
        assert_eq!(
            render(&fetching(designed()), 118, 35, &PLAIN).join("\n"),
            FETCHING
        );
    }

    /// Whether `line`, drawn without colour, is a row of the frame with
    /// nothing on it: blank between its edges, or blank in both panes.
    fn empty(line: &str) -> bool {
        let line = visible(line);
        let glyphs: Vec<char> = line.chars().collect();
        glyphs.first() == Some(&'│')
            && glyphs.len() > 2
            && glyphs[1..glyphs.len() - 1]
                .iter()
                .all(|&glyph| glyph == ' ' || glyph == '│')
    }

    /// Whether `line`, drawn without colour, is a rule across the whole
    /// frame, which opens, parts or closes its sections.
    fn across(line: &str) -> bool {
        visible(line)
            .chars()
            .all(|glyph| "╭╮╰╯├┤┬┴┼─".contains(glyph))
    }

    /// At every height from 2 rows to 60 and every width [`widths`] gives,
    /// no row between the frame's edges is empty but the lines a section
    /// keeps its height with whichever row is chosen, which come after all
    /// it shows, on every page, with a download chosen, with long news, with
    /// the warning the screen opens with where GPU scheduling is off, and
    /// without the game's facts; no frame takes the console's last row, and
    /// every line is the frame's width.
    #[test]
    fn no_row_is_empty() {
        let mut told = designed();
        told.news = Some((
            Tone::Failed,
            String::from(
                "Not fetched: reading the release archive: the server answered 503 to a part request, and the next try did the same",
            ),
        ));
        let screens = [
            designed(),
            screen(),
            fetching(designed()),
            on_page(designed(), Page::Saves),
            on_page(designed(), Page::Log),
            game_page(designed()),
            Screen {
                game_row: 40,
                ..game_page(screen())
            },
            told,
            unscheduled(),
        ];
        for screen in &screens {
            for width in widths() {
                for rows in 2..=60 {
                    let lines = render(screen, width + 1, rows, &PLAIN);
                    assert!(lines.len() < rows.max(2), "{width}x{rows}: {lines:#?}");
                    let mut padding = false;
                    let mut first = true;
                    for line in &lines {
                        assert_eq!(visible_width(line), width, "{width}x{rows}: {line}");
                        if across(line) {
                            padding = false;
                            first = true;
                            continue;
                        }
                        let blank = empty(line);
                        assert!(
                            !(blank && first) && (blank || !padding),
                            "{width}x{rows}: {lines:#?}"
                        );
                        padding |= blank;
                        first = false;
                    }
                }
            }
        }
    }

    /// At 118 columns the frame takes the console's rows as the layout every
    /// row of the page shares packs them: the panes and the keys to 22
    /// lines, the one line of facts in the title's section at 23, with the
    /// band and what the row is by default at 24, then with a rule of their
    /// own two lines of facts at 25, three at 26 and all four from 27, the
    /// band and the default again from 28, the whole list from 41, then the
    /// newest saves a line each, after which the frame ends at its last row.
    /// On a lower console the list scrolls around the row chosen, the keys
    /// stay, and the credits go only below nine lines. The textures are in
    /// `larp mode`, so no notice takes rows of its own.
    #[test]
    fn fits_the_console() {
        let mut screen = designed();
        screen.config.graphics.texture_detail = TextureDetail::ByCard;
        let facts = [
            "│ graphics  ",
            "│           8 GB",
            "│ game      ",
            "│ settings  ",
        ];
        for room in 2..=60_usize {
            let lines = render(&screen, 118, room + 1, &PLAIN);
            let shows = |text: &str| lines.iter().any(|line| line.starts_with(text));
            let has = |text: &str| lines.iter().any(|line| line.contains(text));
            let height = match room {
                42 => 41,
                47.. => 46,
                _ => room,
            };
            assert_eq!(lines.len(), height, "{room}: {lines:#?}");
            let (expected, band, default, saves) = match room {
                ..=22 => (0, false, false, 0),
                23 => (1, false, false, 0),
                24 => (1, true, true, 0),
                25..=27 => (room - 23, false, false, 0),
                28..=42 => (4, true, true, 0),
                43..=46 => (4, true, true, room - 42),
                _ => (4, true, true, 4),
            };
            let seen = facts.iter().filter(|fact| shows(fact)).count();
            assert_eq!(seen, expected, "{room}: {lines:#?}");
            assert_eq!(
                shows("│ DLSS draws the scene smaller and NVIDIA's model rebuilds the detail"),
                band,
                "{room}"
            );
            assert_eq!(shows("│ Auto by default.  "), default, "{room}: {lines:#?}");
            let listed = lines
                .iter()
                .filter(|line| line.contains(" · written "))
                .count();
            assert_eq!(listed, saves, "{room}: {lines:#?}");
            if room == 23 || room == 24 {
                assert!(lines[2].starts_with("│ graphics"), "{lines:#?}");
            }
            if room >= 7 {
                assert!(
                    has("» upscaling") && has("Enter play"),
                    "{room}: {lines:#?}"
                );
                assert!(lines[lines.len() - 1].starts_with('╰'), "{room}");
                assert_eq!(has("Released under"), room >= 9, "{room}");
                assert_eq!(
                    has(" more"),
                    room == 8 || (10..41).contains(&room),
                    "{room}: {lines:#?}"
                );
            }
        }
    }

    /// The notice's lines in `lines`, drawn without colour, each as one of
    /// its wordings has it; none where it is not shown.
    fn notice_of(lines: &[String]) -> Vec<String> {
        let worded: Vec<&str> = NOTICES
            .iter()
            .flat_map(|wording| wording.iter().copied())
            .collect();
        lines
            .iter()
            .map(|line| {
                visible(line)
                    .trim_matches(|glyph: char| glyph == '│' || glyph == ' ')
                    .to_owned()
            })
            .filter(|text| worded.contains(&text.as_str()))
            .collect()
    }

    /// The panes' height in `lines`, a frame drawn without colour: the rows
    /// between the rule they open under and the rule they close on; none
    /// for a frame without two panes.
    fn panes_of(lines: &[String]) -> Option<usize> {
        let top = lines.iter().position(|line| line.contains('┬'))?;
        let bottom = lines.iter().position(|line| line.contains('┴'))?;
        Some(bottom - top - 1)
    }

    /// While the textures are not in `larp mode` the settings page shows
    /// the notice in a box under the facts, one of its wordings whole, a
    /// line each; in `larp mode` it shows none, at any size. At every width
    /// the tests draw and every height to 60 rows, a frame with the box
    /// keeps the band the frame without it has, and its panes no lower than
    /// the frame without it has there or on a console the box's rows lower,
    /// the facts above giving the box the rest. The design's sizes, the
    /// README's, the user's console and a 2560x1600 one show it.
    #[test]
    fn the_notice_takes_no_rows_from_below_it() {
        let shown = designed();
        let mut larp = designed();
        larp.config.graphics.texture_detail = TextureDetail::ByCard;
        let whole = |notice: &[String]| {
            NOTICES.iter().any(|wording| {
                wording
                    .iter()
                    .copied()
                    .eq(notice.iter().map(String::as_str))
            })
        };
        for width in widths() {
            for rows in 2..=60 {
                let with = render(&shown, width + 1, rows, &PLAIN);
                let without = render(&larp, width + 1, rows, &PLAIN);
                assert!(notice_of(&without).is_empty(), "{width}x{rows}");
                let notice = notice_of(&with);
                if notice.is_empty() {
                    continue;
                }
                assert!(whole(&notice), "{width}x{rows}: {notice:#?}");
                assert_eq!(
                    band_of(&with),
                    band_of(&without),
                    "{width}x{rows}: {with:#?}"
                );
                let lower = render(
                    &larp,
                    width + 1,
                    rows.saturating_sub(notice.len() + 1),
                    &PLAIN,
                );
                if let (Some(panes), Some(plain), Some(lower)) =
                    (panes_of(&with), panes_of(&without), panes_of(&lower))
                {
                    assert!(panes >= plain.min(lower), "{width}x{rows}: {with:#?}");
                }
            }
        }
        for columns in 40..=NARROWEST {
            for rows in [20, 40, 60] {
                assert_eq!(
                    notice_of(&render(&larp, columns, rows, &PLAIN)),
                    Vec::<String>::new()
                );
                let notice = notice_of(&render(&shown, columns, rows, &PLAIN));
                assert!(notice.is_empty() || whole(&notice), "{columns}x{rows}");
            }
        }
        for (columns, rows) in [(118, 35), (96, 29), (96, 30), (119, 30), (182, 50)] {
            assert!(
                !notice_of(&render(&shown, columns, rows, &PLAIN)).is_empty(),
                "{columns}x{rows}"
            );
        }
    }

    /// The place of `setting`'s row among the settings page's rows.
    fn row_of(setting: choices::Setting) -> usize {
        Item::ALL
            .iter()
            .position(|item| *item == Item::Setting(setting))
            .unwrap()
    }

    /// The text of the band under the panes of `lines`, a frame of two
    /// panes, a line each, the empty lines it keeps its height with left
    /// out; none when the frame has no band.
    fn band_of(lines: &[String]) -> Vec<String> {
        let Some(start) = lines.iter().position(|line| line.contains('┴')) else {
            return Vec::new();
        };
        let section: Vec<String> = lines[start + 1..]
            .iter()
            .take_while(|line| !line.starts_with('├'))
            .map(|line| {
                let glyphs: Vec<char> = visible(line).chars().collect();
                glyphs[2..glyphs.len() - 2]
                    .iter()
                    .collect::<String>()
                    .trim_end()
                    .to_owned()
            })
            .collect();
        if section.iter().any(|line| line.contains(" · Esc ")) {
            return Vec::new();
        }
        let said = section.len()
            - section
                .iter()
                .rev()
                .take_while(|line| line.is_empty())
                .count();
        section[..said].to_vec()
    }

    /// The band under the panes starts each of its texts on a line of its
    /// own and fills every line left to right at its whole width, a line
    /// ending short only where a text ends: on the settings page what the
    /// row does, then what it is by default or why a start leaves it, where
    /// the band has the line; on the game page what the setting changes,
    /// then when a change takes effect; on every page, at every width with
    /// two panes; the settings page's on consoles with the notice's box's
    /// three rows besides.
    #[test]
    fn band_fills_its_lines() {
        let mut settings = designed();
        settings.row = row_of(choices::Setting::Preset);
        assert_eq!(
            band_of(&render(&settings, 118, 36, &PLAIN)),
            [choices::Setting::Preset.about(), "Performance by default."]
        );
        settings.row = row_of(choices::Setting::Output);
        assert_eq!(
            band_of(&render(&settings, 118, 36, &PLAIN)),
            [choices::Setting::Output.about(), "Auto by default."]
        );
        settings.row = row_of(choices::Setting::Upscaling);
        let upscaling = [
            "DLSS draws the scene smaller and NVIDIA's model rebuilds the detail at the output's size; the game's own upscaler",
            "is the one the console uses.",
        ];
        let mut taller = upscaling.to_vec();
        taller.push("Auto by default.");
        assert_eq!(band_of(&render(&settings, 118, 36, &PLAIN)), taller);
        assert_eq!(band_of(&render(&settings, 118, 43, &PLAIN)), taller);
        assert_eq!(
            band_of(&render(&settings, 118, 28, &PLAIN)),
            Vec::<String>::new()
        );
        let mut game = game_page(designed());
        game.game_row = game
            .offered
            .iter()
            .position(|setting| setting.key == "parallax")
            .unwrap();
        for (columns, rows) in [(118, 32), (96, 26)] {
            assert_eq!(
                band_of(&render(&game, columns, rows, &PLAIN)),
                [
                    "Depth of bumpy surfaces such as brick and cobbles.",
                    "A change takes effect at once."
                ],
                "{columns}x{rows}"
            );
        }
        let mut screens: Vec<Screen> = (0..Item::ALL.len())
            .map(|row| Screen { row, ..designed() })
            .collect();
        screens.extend((0..game.offered.len()).step_by(5).map(|game_row| Screen {
            game_row,
            ..game_page(designed())
        }));
        screens.push(on_page(designed(), Page::Saves));
        screens.push(on_page(designed(), Page::Log));
        for screen in &screens {
            for columns in [94, 96, 100, 118, 128, 160, 200, 300] {
                let inner = ravana_core::panel::frame_width(columns).unwrap() - 4;
                for rows in [26, 32, 45] {
                    let band = band_of(&render(screen, columns, rows, &PLAIN));
                    for pair in band.windows(2) {
                        let next = pair[1].split(' ').next().unwrap_or_default();
                        assert!(
                            pair[0].ends_with('.')
                                || pair[0].chars().count() + 1 + next.chars().count() > inner,
                            "{columns}x{rows}: {band:#?}"
                        );
                    }
                }
            }
        }
    }

    /// The frame keeps its height as the choice moves through every row of
    /// the settings page, the band as tall for each, a row with less to say
    /// giving its line to the panes; and through every one of the game's own
    /// settings, the band saying what each changes, wrapped only where it is
    /// longer than the band, then when a change takes effect, and the list,
    /// longer than the panes, filling the room they have.
    #[test]
    fn band_keeps_its_height() {
        for (columns, rows) in [(118, 32), (118, 40), (160, 45)] {
            let heights: Vec<usize> = (0..Item::ALL.len())
                .map(|row| render(&Screen { row, ..designed() }, columns, rows, &PLAIN).len())
                .collect();
            assert!(
                heights.iter().all(|&height| height == heights[0]),
                "{columns}x{rows}: {heights:?}"
            );
        }
        let game = game_page(designed());
        for (columns, rows) in [(118, 32), (96, 26), (160, 45)] {
            let mut heights = Vec::new();
            for (game_row, setting) in game.offered.iter().enumerate() {
                let screen = Screen {
                    game_row,
                    ..game_page(designed())
                };
                let lines = render(&screen, columns, rows, &PLAIN);
                let band = band_of(&lines);
                let (takes, changes) = band.split_last().unwrap_or_else(|| panic!("{lines:#?}"));
                assert_eq!(takes, super::takes(setting), "{columns}x{rows}: {lines:#?}");
                assert_eq!(
                    changes.join(" "),
                    setting.about,
                    "{columns}x{rows}: {lines:#?}"
                );
                heights.push(lines.len());
            }
            assert!(
                heights.iter().all(|&height| height == heights[0]),
                "{columns}x{rows}: {heights:?}"
            );
        }
    }

    /// The shape of the frame of `lines`: how tall it is, and each line
    /// that opens, parts or closes its sections across the whole frame,
    /// with where it stands; the rule the list draws between its blocks
    /// scrolls with the list and is not one of them.
    fn shape(lines: &[String]) -> (usize, Vec<(usize, String)>) {
        let rules = lines
            .iter()
            .enumerate()
            .map(|(index, line)| (index, visible(line)))
            .filter(|(_, line)| line.chars().all(|glyph| "╭╮╰╯├┤┬┴┼─".contains(glyph)))
            .collect();
        (lines.len(), rules)
    }

    /// The sizes the frame is checked at: the narrow and wide designs, a
    /// line taller, a large console and the user's own.
    const SIZES: [(usize, usize); 5] = [(96, 26), (118, 32), (118, 33), (162, 40), (119, 30)];

    /// At each size the frame is laid out by the console alone: with every
    /// row chosen in turn, on every page, with the warning the screen opens
    /// with where GPU scheduling is off too, and with DLSS's frames asked
    /// for while it is off, the frame is as tall and the rules between its
    /// sections stand on the same lines, so the facts, the panes, the band
    /// and the keys keep their heights whichever row is chosen; at the
    /// user's console the settings page shows all four lines of facts and
    /// the band in `larp mode`, and otherwise the notice's two lines in their
    /// box with the same band, the facts giving it their rows.
    #[test]
    fn the_frame_never_moves_with_the_row_chosen() {
        let saves = on_page(designed(), Page::Saves);
        let log = on_page(designed(), Page::Log);
        let game = game_page(designed());
        let asking = |row| {
            let mut screen = Screen {
                row,
                ..unscheduled()
            };
            screen.news = None;
            screen.config.graphics.frame_generation = FrameGeneration::Dlss2x;
            screen
        };
        let pages: Vec<Vec<Screen>> = vec![
            (0..Item::ALL.len())
                .map(|row| Screen { row, ..designed() })
                .collect(),
            (0..Item::ALL.len())
                .map(|row| Screen {
                    row,
                    ..unscheduled()
                })
                .collect(),
            (0..Item::ALL.len()).map(asking).collect(),
            (0..game.offered.len())
                .map(|game_row| Screen {
                    game_row,
                    ..game_page(designed())
                })
                .collect(),
            (0..saves.actions().len())
                .map(|action| Screen {
                    action,
                    ..on_page(designed(), Page::Saves)
                })
                .collect(),
            (0..log.openings().len())
                .map(|opening| Screen {
                    opening,
                    ..on_page(designed(), Page::Log)
                })
                .collect(),
        ];
        for screens in &pages {
            for (columns, rows) in SIZES {
                let first = shape(&render(&screens[0], columns, rows, &PLAIN));
                for screen in &screens[1..] {
                    let lines = render(screen, columns, rows, &PLAIN);
                    assert_eq!(shape(&lines), first, "{columns}x{rows}: {lines:#?}");
                }
            }
        }
        for row in 0..Item::ALL.len() {
            let mut larp = Screen { row, ..designed() };
            larp.config.graphics.texture_detail = TextureDetail::ByCard;
            let lines = render(&larp, 119, 30, &PLAIN);
            let facts = [
                "│ graphics  ",
                "│           8 GB",
                "│ game      ",
                "│ settings  ",
            ];
            let seen = facts
                .iter()
                .filter(|fact| lines.iter().any(|line| line.starts_with(*fact)))
                .count();
            assert_eq!(seen, 4, "{row}: {lines:#?}");
            assert!(!band_of(&lines).is_empty(), "{row}: {lines:#?}");
            let noticed = render(&Screen { row, ..designed() }, 119, 30, &PLAIN);
            assert_eq!(notice_of(&noticed).len(), 2, "{row}: {noticed:#?}");
            assert_eq!(band_of(&noticed), band_of(&lines), "{row}: {noticed:#?}");
        }
    }

    /// The text of the right pane of `lines`, drawn for a console `columns`
    /// wide, its lines joined by spaces.
    fn right_pane(lines: &[String], columns: usize) -> String {
        let at = left_width(columns) + 3;
        lines
            .iter()
            .map(|line| visible(line))
            .filter_map(|line| {
                let glyphs: Vec<char> = line.chars().collect();
                matches!(glyphs.get(at), Some('│' | '┤'))
                    .then(|| glyphs[at + 2..glyphs.len() - 2].iter().collect::<String>())
            })
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// `text` with each run of spaces made one, so a text wrapped over
    /// lines reads as one line.
    fn flowed(text: &str) -> String {
        text.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    /// Every word of what the row chosen does and its name is drawn at every
    /// width from 40 columns to 300, framed, folded or compact, on a console
    /// tall enough, as wrapped text is never cut; and with two panes the
    /// note the list gives the row chosen is in the right pane whole.
    #[test]
    fn never_cuts() {
        let mut screen = designed();
        for row in 0..Item::ALL.len() {
            screen.row = row;
            let setting = Item::ALL[row];
            let shown = model::shown(setting, &screen.config, screen.here());
            let words: Vec<&str> = setting
                .about()
                .split(' ')
                .chain(setting.label().split(' '))
                .collect();
            for columns in (40..=NARROWEST).chain(widths().map(|width| width + 1)) {
                let lines = render(&screen, columns, 80, &PLAIN);
                let drawn: String = lines
                    .iter()
                    .map(|line| visible(line))
                    .collect::<Vec<_>>()
                    .join(" ");
                for word in &words {
                    assert!(drawn.contains(word), "{columns}: {word}");
                }
                if columns >= 94 {
                    let right = right_pane(&lines, columns);
                    for word in shown.brief.split(' ').filter(|word| !word.is_empty()) {
                        assert!(
                            right.contains(word),
                            "{columns} {setting:?}: {word} in {right}"
                        );
                    }
                }
            }
        }
    }

    /// Every line of `screen` is the frame's width at each width [`widths`]
    /// gives, coloured or not, and keeps to the glyphs every console font
    /// has once drawn in the square set.
    fn aligned(screen: &Screen) {
        for width in widths() {
            for palette in [&COLOURED, &PLAIN] {
                for line in &render(screen, width + 1, 40, palette) {
                    assert_eq!(visible_width(line), width, "{width}: {line}");
                    let square = Glyphs::Square.draw(&visible(line));
                    assert!(square.chars().all(square_glyph), "{square}");
                }
            }
        }
    }

    /// Every page's lines align, read or still reading the build, with
    /// each download's row chosen and with a fetch's news, the log page with
    /// each log chosen; and the sources draw only glyphs of the rounded set.
    #[test]
    fn lines_align() {
        for page in [Page::Settings, Page::Game, Page::Saves, Page::Log] {
            let mut screen = on_page(designed(), page);
            aligned(&screen);
            screen.build = Build::Reading;
            screen.news = Some((
                Tone::Failed,
                String::from(
                    "Not saved: a reason long enough to take more than one line at the narrowest frame",
                ),
            ));
            aligned(&screen);
        }
        for extra in Extra::ALL {
            let mut chosen = designed();
            chosen.kept = Vec::new();
            chosen.row = Item::ALL
                .iter()
                .position(|row| *row == Item::Get(extra))
                .unwrap();
            aligned(&chosen);
        }
        for source in [
            include_str!("mod.rs"),
            include_str!("logs.rs"),
            include_str!("model.rs"),
            include_str!("plan.rs"),
            include_str!("render.rs"),
            include_str!("saves.rs"),
        ] {
            assert_eq!(stray_glyphs(source), Vec::<char>::new());
        }
    }

    /// The README shows the launch screen exactly as the design draws it,
    /// 96 columns by 30 rows, its 27 and the notice's box's three, without
    /// colour, so it fits a page with the whole list.
    #[test]
    fn readme_shows_the_launch_screen() {
        let block = render(&designed(), 96, 30, &PLAIN).join("\n");
        let readme = include_str!("../../../../README.md").replace("\r\n", "\n");
        assert!(
            readme.contains(&block),
            "README.md should show the launch screen as drawn:\n{block}"
        );
    }

    /// The saves page of the screen the design draws, 118 columns by 32
    /// rows, as drawn without colour.
    const SAVES: &str = "\
╭───────────────────────────────────────────────────────────────────────────────────────────────────────────────────╮
│ RAVANA 0.9.0-beta2 · saves                                                                1.0.2.1 · Xbox Series X │
├───────────────────────────────────────────────────────────────────────────────────────────────────────────────────┤
│ saves     %LOCALAPPDATA%\\Ravana\\data\\7952987A\\saves                                                               │
│ storage   %LOCALAPPDATA%\\Ravana\\data\\7952987A\\storage                                                             │
│ backups   %LOCALAPPDATA%\\Ravana\\data\\save-backups                                                                 │
├────────────────────────────────────────────────────┬──────────────────────────────────────────────────────────────┤
│ » back up the saves now                            │ saves                                 4 saves · newest first │
│   bring back today 13:50 · before a start          │   Story     1.2 MiB · yesterday 23:12                        │
│   bring back today 12:50 · before a start          │   Settings  2.0 KiB · yesterday 23:02                        │
│   bring back today 11:50 · before a start          │   Profile   40.0 KiB · 30 Nov 23:12                          │
│   bring back today 10:50 · before a start          │   Photos    512.0 KiB · 29 Nov 23:12                         │
│   bring back today 09:50 · before a start          │ Enter backs the saves up                                     │
│   open the saves folder                            │ · a new dated backup of the saves and storage                │
│                                                    │ · in the backups folder                                      │
│                                                    │ · nothing is removed                                         │
├────────────────────────────────────────────────────┴──────────────────────────────────────────────────────────────┤
│ Copies the game's saves and settings to a new dated backup. Nothing is removed.                                   │
├───────────────────────────────────────────────────────────────────────────────────────────────────────────────────┤
│ Enter do · Esc back                                                                                 arrows choose │
├───────────────────────────────────────────────────────────────────────────────────────────────────────────────────┤
│ Released under GPL-3.0 license                                                           Made with ♥ in Sri Lanka │
╰───────────────────────────────────────────────────────────────────────────────────────────────────────────────────╯";

    /// The log page of the screen the design draws, 118 columns by 32 rows,
    /// as drawn without colour.
    const LOGS: &str = "\
╭───────────────────────────────────────────────────────────────────────────────────────────────────────────────────╮
│ RAVANA 0.9.0-beta2 · logs                                                                 1.0.2.1 · Xbox Series X │
├───────────────────────────────────────────────────────────────────────────────────────────────────────────────────┤
│ logs      %LOCALAPPDATA%\\Ravana\\logs                                                                              │
├────────────────────────────────────────────────────┬──────────────────────────────────────────────────────────────┤
│ » open today 14:02 · 1.2 MiB                       │ game-1796202279.log                                  1.2 MiB │
│   open the logs folder                             │   2 warnings                                                 │
│                                                    │   no errors                                                  │
│                                                    │ Enter opens it in Notepad                                    │
│                                                    │ · Notepad shows every line of it                             │
├────────────────────────────────────────────────────┴──────────────────────────────────────────────────────────────┤
│ Opens game-1796202279.log in Notepad, the log of that start of the game.                                          │
├───────────────────────────────────────────────────────────────────────────────────────────────────────────────────┤
│ Enter open · Esc back                                                                               arrows choose │
├───────────────────────────────────────────────────────────────────────────────────────────────────────────────────┤
│ Released under GPL-3.0 license                                                           Made with ♥ in Sri Lanka │
╰───────────────────────────────────────────────────────────────────────────────────────────────────────────────────╯";

    /// The settings page of the screen the design draws with DLSS alone
    /// fetched and the row that fetches FSR chosen, 118 columns by 35 rows,
    /// the notice's box under the facts, as drawn without colour.
    const FETCHING: &str = "\
╭───────────────────────────────────────────────────────────────────────────────────────────────────────────────────╮
│ RAVANA 0.9.0-beta2 · ready to play                                                        1.0.2.1 · Xbox Series X │
├───────────────────────────────────────────────────────────────────────────────────────────────────────────────────┤
│ graphics  NVIDIA GeForce RTX 5070 Laptop GPU         display   2560x1600 · 240 Hz                                 │
│           8 GB · driver 621.47                       saves     4 saves · last written yesterday 23:12             │
│ game      D:\\Games\\MyDump                            backups   6 backups · last made today 13:50                  │
│ settings  %LOCALAPPDATA%\\Ravana\\ravana.toml          logs      last start today 14:02 · 2 warnings                │
├───────────────────────────────────────────────────────────────────────────────────────────────────────────────────┤
│ Ravana keeps the console's picture by default: its frame rate comes from doing the work efficiently.              │
│ Prefer frames over texture detail? Set textures to larp mode, lowered by GPU memory as other builds do.           │
├────────────────────────────────────────────────────┬──────────────────────────────────────────────────────────────┤
│   and 11 more above                                │ get FSR                                   AMD FSR SDK v2.4.0 │
│   output              auto · 2560x1600             │ Enter fetches FSR                                            │
│   HUD and menus       wide · to the edges          │ · about 83 MB from AMD's GitHub                              │
│   textures            auto · on demand             │ · every file checked by AMD's signature                      │
│   card memory         auto · 8 GB on this card     │ · kept in Ravana's data folder                               │
│   dark areas          0.8 · not with ray tracing   │ · then back here saying what was kept                        │
│   console             Xbox Series X                │ then Enter starts the game                                   │
│   pipelines           built before play            │ · the 4 saves are backed up first                            │
├────────────────────────────────────────────────────┤ · the first start on the RT cores builds several thousand    │
│   get BCPack          ready · tables checked       │   pipelines before play: it takes a while                    │
│   get DLSS            ready · Streamline v2.14.16  │ · DLSS rebuilds 1280x800 to 2560x1600 with model M           │
│ » get FSR             not here · about 83 MB       │ · DLSS's picture is not sharpened                            │
│   get D3D12           not here · about 3 MB        │ · 30 frames a second, each shown 8 times                     │
├────────────────────────────────────────────────────┴──────────────────────────────────────────────────────────────┤
│ AMD FSR Upscaling and Frame Generation for any card, machine-learned on recent Radeon cards, checked by AMD's     │
│ signature. Both FSR settings use it.                                                                              │
│ Not here: about 83 MB.                                                                                            │
│                                                                                                                   │
├───────────────────────────────────────────────────────────────────────────────────────────────────────────────────┤
│ Enter fetch · Esc quit · G game · S saves · L log · R reset                                         arrows choose │
├───────────────────────────────────────────────────────────────────────────────────────────────────────────────────┤
│ Released under GPL-3.0 license                                                           Made with ♥ in Sri Lanka │
╰───────────────────────────────────────────────────────────────────────────────────────────────────────────────────╯";

    /// The game settings page of the screen the design draws, sun shadows
    /// and gamma set, 118 columns by 32 rows, as drawn without colour.
    const GAME_WIDE: &str = "\
╭───────────────────────────────────────────────────────────────────────────────────────────────────────────────────╮
│ RAVANA 0.9.0-beta2 · game settings                                                        1.0.2.1 · Xbox Series X │
├───────────────────────────────────────────────────────────────────────────────────────────────────────────────────┤
│ settings  76 of the game's own · 2 set here                    Series X  76 values known                          │
├──────────────────────────────────────────────────────────────┬────────────────────────────────────────────────────┤
│ Shadows                                                      │ Sun shadows                         Series X: high │
│ » Sun shadows                           < ultra >            │   low                                              │
│   Shadows of local lights                 high · console     │   medium                                           │
│   Screen-space sun shadows                0 · console        │   high    console                                  │
│   Shadows of see-through surfaces         medium · console   │ ● ultra                                            │
│   Tinted shadows                          on · console       │ Enter starts the game                              │
│   Grass shadows                           medium · console   │ · the game is handed 2 of its settings as set here │
│   Long shadows                            off · console      │ · the 4 saves are backed up first                  │
│   Particle shadows                        on · console       │ · the first start on the RT cores builds several   │
│   Soft shadows                            high · console     │   thousand pipelines before play: it takes a while │
│   Height-map shadows                      0 · console        │ · DLSS rebuilds 1280x800 to 2560x1600 with model M │
│ Lighting                                                     │ · DLSS's picture is not sharpened                  │
│   Gamma                                   17                 │ · fullscreen on NE160QDM-NZC at 2560x1600 @ 240    │
│   Lighting                                medium · console   │   Hz: Advanced Optimus hands it to the card        │
│   Fog and light shafts                    max · console      │ · 30 frames a second, each shown 8 times           │
│   Light through thin surfaces             high · console     │ · 13.5 GiB of memory, as on a Series X             │
│   Lighting of fog                         medium · console   │ · this window becomes the game's panel             │
│   and 69 more                                                │ · no frames generated between the game's           │
├──────────────────────────────────────────────────────────────┴────────────────────────────────────────────────────┤
│ Detail and reach of the shadows the sun casts.                                                                    │
│ A change takes effect when the game next resets its picture, a short pause.                                       │
├───────────────────────────────────────────────────────────────────────────────────────────────────────────────────┤
│ Enter play · Esc back · R reset all                                                      arrows choose and change │
├───────────────────────────────────────────────────────────────────────────────────────────────────────────────────┤
│ Released under GPL-3.0 license                                                           Made with ♥ in Sri Lanka │
╰───────────────────────────────────────────────────────────────────────────────────────────────────────────────────╯";

    /// The game settings page as [`GAME_WIDE`] has it, 96 columns by 26
    /// rows.
    const GAME_NARROW: &str = "\
╭─────────────────────────────────────────────────────────────────────────────────────────────╮
│ RAVANA 0.9.0-beta2 · game settings                                  1.0.2.1 · Xbox Series X │
├─────────────────────────────────────────────────────────────────────────────────────────────┤
│ settings  76 of the game's own · 2 set here            Series X  76 values known            │
├──────────────────────────────────────────────────────┬──────────────────────────────────────┤
│ Shadows                                              │ Sun shadows           Series X: high │
│ » Sun shadows                   < ultra >            │   low                                │
│   Shadows of local lights         high · console     │   medium                             │
│   Screen-space sun shadows        0 · console        │   high    console                    │
│   Shadows of see-through surfac…  medium · console   │ ● ultra                              │
│   Tinted shadows                  on · console       │ Enter starts the game                │
│   Grass shadows                   medium · console   │ · the game is handed 2 of its        │
│   Long shadows                    off · console      │   settings as set here               │
│   Particle shadows                on · console       │ · the 4 saves are backed up first    │
│   Soft shadows                    high · console     │ · DLSS rebuilds 1280x800 to          │
│   and 76 more                                        │   2560x1600 with model M             │
├──────────────────────────────────────────────────────┴──────────────────────────────────────┤
│ Detail and reach of the shadows the sun casts.                                              │
│ A change takes effect when the game next resets its picture, a short pause.                 │
│                                                                                             │
├─────────────────────────────────────────────────────────────────────────────────────────────┤
│ Enter play · Esc back · R reset all                                arrows choose and change │
├─────────────────────────────────────────────────────────────────────────────────────────────┤
│ Released under GPL-3.0 license                                     Made with ♥ in Sri Lanka │
╰─────────────────────────────────────────────────────────────────────────────────────────────╯";
}
