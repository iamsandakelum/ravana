//! How the menu looks: a panel of the family the full panel and the
//! extended figures are, drawn by their painter with their letters, sizes,
//! colours and spacing, every line as large as a row and in capitals. Its
//! lines, top down: the pages, the open one in gold; the search, or that
//! typing searches, with how many rows it found or, in a list longer than
//! shows, which row of how many is chosen; the list's title, the page's or
//! that of the group its top row falls under; the rows, each its name at
//! the left and its value at the right, then when a change takes hold in
//! the quiet colour, the chosen row marked at its left and its value gold,
//! between arrows where it can change, a long page's groups under titles
//! of their own; the chosen row's name as a title over what it does and
//! the parts of its note the row does not say already, or the line the
//! last change left; and at the foot Ravana's name with the keys at the
//! right. It is as wide as its foot or the widest row of every page, so it
//! keeps its width from page to page, and as tall as the page needs. What
//! lies where is kept for the pointer.

use ravana_sys::font::Letters;

use super::super::paint::{Look, Picture, paint};
use super::super::panel::{
    CRIMSON, Colour, DIM, GOLD, LABEL, Line, Panel, SAND, Span, VALUE, span,
};
use super::state::{Menu, Place, Spot};
use super::{Applies, Outcome, Row};

/// The most letters wide the menu grows to hold its rows.
const MOST_COLUMNS: usize = 72;

/// The fewest rows the list shows.
const LEAST_ROWS: usize = 3;

/// The most rows it shows.
const MOST_ROWS: usize = 24;

/// The fewest and the most lines what the chosen row does and its note
/// are given.
const WORDS: (usize, usize) = (2, 6);

/// The letters the word of when a change takes hold is given.
const WHEN_LETTERS: usize = 10;

/// The lines beside the list's rows and the words: the pages, the search,
/// the list's title, the chosen row's name, the room over the foot and the
/// foot.
const FIXED_LINES: usize = 6;

/// The marker before the chosen row's name, and the room it takes before
/// the other rows'.
const CHOSEN: (&str, &str) = ("» ", "  ");

/// The keys on a keyboard the foot names: each key and what it does.
const KEYBOARD_KEYS: [(&str, &str); 3] =
    [("LEFT RIGHT", "CHANGE"), ("TAB", "PAGE"), ("ESC", "CLOSE")];

/// The keys on a pad it names.
const PAD_KEYS: [(&str, &str); 3] = [("LEFT RIGHT", "CHANGE"), ("LB RB", "PAGE"), ("B", "CLOSE")];

/// The fewest letters between Ravana's name and the keys at the foot.
const FOOT_GAP: usize = 4;

/// What keeps the menu's size from row to row and page to page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in super::super) struct Shape {
    /// Its width, in letters.
    columns: usize,
    /// The lines what the chosen row does and its note are given.
    words: usize,
}

/// Where a chosen row's arrows are, in letters from the start of the
/// right of its line, and that right's length.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Arrows {
    /// The letters at the right of the line.
    length: usize,
    /// The arrow back's.
    back: usize,
    /// The arrow on's.
    on: usize,
}

/// What a line of the menu is, for the pointer.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Part {
    /// The pages, each with its place, its first column and the column
    /// past its last.
    Pages(Vec<(usize, usize, usize)>),
    /// The search.
    Search,
    /// A row of the list, by its place in it, with its arrows when it shows
    /// them.
    Row(usize, Option<Arrows>),
    /// Anything else.
    Other,
}

/// A rectangle: left, top, right and bottom, in pixels.
type Rect = [u32; 4];

/// What lies where on the menu as last drawn, in the picture's pixels.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(in super::super) struct Layout {
    /// The panel.
    sheet: Rect,
    /// The pages' names, each with its place.
    tabs: Vec<(usize, Rect)>,
    /// The rows shown, each with its place in the list.
    rows: Vec<(usize, Rect)>,
    /// The chosen row's arrows, back and on, with its place in the list.
    arrows: Option<(usize, Rect, Rect)>,
    /// The search.
    search: Option<Rect>,
}

/// Whether `point` lies in `rect`.
const fn inside(point: (u32, u32), rect: Rect) -> bool {
    point.0 >= rect[0] && point.0 < rect[2] && point.1 >= rect[1] && point.1 < rect[3]
}

impl Layout {
    /// What lies at `point` of the picture.
    pub(in super::super) fn spot(&self, point: (u32, u32)) -> Option<Spot> {
        if let Some((place, back, on)) = self.arrows {
            if inside(point, back) {
                return Some(Spot::Arrow(place, true));
            }
            if inside(point, on) {
                return Some(Spot::Arrow(place, false));
            }
        }
        if let Some(&(place, _)) = self.rows.iter().find(|(_, rect)| inside(point, *rect)) {
            return Some(Spot::Row(place));
        }
        if let Some(&(page, _)) = self.tabs.iter().find(|(_, rect)| inside(point, *rect)) {
            return Some(Spot::Tab(page));
        }
        if self.search.is_some_and(|rect| inside(point, rect)) {
            return Some(Spot::Search);
        }
        inside(point, self.sheet).then_some(Spot::Sheet)
    }
}

/// The letters of `text`.
fn count(text: &str) -> usize {
    text.chars().count()
}

/// The letters `spans` hold.
fn letters_of(spans: &[Span]) -> usize {
    spans.iter().map(|piece| count(&piece.text)).sum()
}

/// A line of `text` in `colour` from the left.
fn note_line(text: &str, colour: Colour) -> Line {
    Line::Text {
        left: vec![span(text, colour)],
        right: Vec::new(),
    }
}

/// The word a change of a row that applies as `applies` takes hold with;
/// empty for a fact or a heading.
const fn when(applies: &Applies) -> &'static str {
    match applies {
        Applies::Now => "LIVE",
        Applies::Reset => "AT RESET",
        Applies::NextStart => "NEXT START",
        Applies::Fixed(_) => "FIXED",
        Applies::NotYet => "NOT YET",
        Applies::Fact | Applies::Heading => "",
    }
}

/// Whether any of `rows` says when a change takes hold, the values of all
/// then set before a column of those words.
fn timed<'a>(mut rows: impl Iterator<Item = &'a Row>) -> bool {
    rows.any(|row| !when(&row.applies).is_empty())
}

/// The letters the right of `row`'s line takes: its mark, its value,
/// between arrows when `arrows`, and the column of when where `timed`.
fn right_width(row: &Row, arrows: bool, timed: bool) -> usize {
    let mark = if row.mark.is_empty() {
        0
    } else {
        count(&row.mark) + 1
    };
    let arrows = if arrows { 4 } else { 0 };
    let column = if timed { 2 + WHEN_LETTERS } else { 0 };
    mark + count(&row.value) + arrows + column
}

/// The parts of `row`'s note, after why it is fixed, that neither what it
/// does, its mark nor the word of when it takes hold says already, joined
/// by dots.
fn note(row: &Row) -> String {
    let said = row.about.to_lowercase();
    let word = when(&row.applies);
    let fixed = match &row.applies {
        Applies::Fixed(why) => Some(why.as_str()),
        _ => None,
    };
    let parts: Vec<&str> = fixed
        .into_iter()
        .chain(row.note.split(" · "))
        .map(str::trim)
        .filter(|part| {
            !part.is_empty()
                && !part.eq_ignore_ascii_case(word)
                && !part.eq_ignore_ascii_case(&row.mark)
                && !said.contains(&part.to_lowercase())
        })
        .collect();
    parts.join(" · ")
}

/// `text` broken at spaces into lines of at most `width` letters, a word
/// longer than that cut.
fn wrapped(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        if !line.is_empty() && count(&line) + 1 + count(word) > width {
            lines.push(std::mem::take(&mut line));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.extend(word.chars().take(width));
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}

/// The first `most` of `lines`, the last of them ending in dots within
/// `width` letters when some are left out.
fn kept(mut lines: Vec<String>, most: usize, width: usize) -> Vec<String> {
    if lines.len() > most {
        lines.truncate(most);
        if let Some(last) = lines.last_mut() {
            let short: String = last.chars().take(width.saturating_sub(3)).collect();
            *last = format!("{}...", short.trim_end());
        }
    }
    lines
}

/// Cuts `spans` to at most `room` letters, those past it left out.
fn cut(spans: &mut Vec<Span>, room: usize) {
    let mut left = room;
    spans.retain_mut(|piece| {
        if left == 0 {
            return false;
        }
        let wide = count(&piece.text);
        if wide > left {
            piece.text = piece.text.chars().take(left).collect();
        }
        left = left.saturating_sub(wide);
        true
    });
}

/// The letters `keys` take, each key and what it does, two spaces between.
fn keys_width(keys: &[(&str, &str)]) -> usize {
    keys.iter()
        .map(|(key, does)| count(key) + 1 + count(does) + 2)
        .sum::<usize>()
        .saturating_sub(2)
}

/// The shape of `menu`: as wide as its pages' names, its foot and the
/// widest of its rows chosen, the rows at most [`MOST_COLUMNS`]; its words
/// given as many lines as the longest words and note of the rows its list
/// holds take at that width, within [`WORDS`].
pub(in super::super) fn shape(menu: &Menu) -> Shape {
    let pages = menu.pages();
    let names = pages
        .iter()
        .map(|(page, _)| count(&page.title) + 2)
        .sum::<usize>()
        .saturating_sub(2);
    let foot = count(ravana_core::panel::BRAND)
        + FOOT_GAP
        + keys_width(&KEYBOARD_KEYS).max(keys_width(&PAD_KEYS));
    let rows = pages
        .iter()
        .flat_map(|(page, _)| {
            let timed = timed(page.rows.iter());
            page.rows
                .iter()
                .filter(|row| !row.applies.heading())
                .map(move |row| {
                    let right = right_width(row, row.applies.steps(), timed);
                    count(CHOSEN.0) + count(&row.label) + 1 + right
                })
        })
        .max()
        .unwrap_or(0)
        .min(MOST_COLUMNS);
    let columns = rows.max(names).max(foot);
    let words = menu
        .list()
        .into_iter()
        .filter_map(|place| menu.row(place))
        .filter(|row| !row.applies.heading())
        .map(|row| wrapped(&row.about, columns).len() + wrapped(&note(row), columns).len())
        .max()
        .unwrap_or(0)
        .clamp(WORDS.0, WORDS.1);
    Shape { columns, words }
}

/// How many of the list's rows fit an output `height` pixels high with
/// `look`, the menu `at` from its top and bottom and of `shape`: within
/// [`LEAST_ROWS`] and [`MOST_ROWS`].
pub(in super::super) fn rows_fit(look: &Look, height: u32, at: u32, shape: Shape) -> usize {
    let room = height.saturating_sub(2 * at).saturating_sub(look.frame());
    let lines = usize::try_from(room / look.line().max(1)).unwrap_or(0);
    lines
        .saturating_sub(FIXED_LINES + shape.words)
        .clamp(LEAST_ROWS, MOST_ROWS)
}

/// The pages' line of `menu`: each page's name, the open one gold while
/// no search is typed and one the pointer is over white; with where each
/// lies.
fn pages(menu: &Menu) -> (Line, Part) {
    let mut left = Vec::new();
    let mut places = Vec::new();
    let mut column = 0;
    for (index, (page, _)) in menu.pages().iter().enumerate() {
        if index > 0 {
            left.push(span("  ", DIM));
            column += 2;
        }
        let colour = if menu.searching().is_none() && index == menu.page() {
            GOLD
        } else if menu.hover() == Some(Spot::Tab(index)) {
            VALUE
        } else {
            DIM
        };
        let wide = count(&page.title);
        places.push((index, column, column + wide));
        left.push(span(&page.title, colour));
        column += wide;
    }
    let line = Line::Text {
        left,
        right: Vec::new(),
    };
    (line, Part::Pages(places))
}

/// The search's line of `menu`: what is typed, or that typing searches;
/// at the right, when `list` holds more rows than `fits`, which of them
/// is chosen, else how many a search found.
fn search(menu: &Menu, list: &[Place], fits: usize) -> Line {
    let choosable = |place: &&Place| menu.row(**place).is_some_and(|row| !row.applies.heading());
    let total = list.iter().filter(choosable).count();
    let right = if list.len() > fits {
        let number = list
            .iter()
            .take(menu.cursor() + 1)
            .filter(choosable)
            .count();
        format!("{number} OF {total}")
    } else if menu.searching().is_some() {
        format!("{total} FOUND")
    } else {
        String::new()
    };
    let hint = if menu.hover() == Some(Spot::Search) {
        LABEL
    } else {
        DIM
    };
    let left = menu.searching().map_or_else(
        || vec![span("TYPE TO SEARCH EVERY PAGE", hint)],
        |typed| vec![span("SEARCH ", LABEL), span(&format!("{typed}_"), VALUE)],
    );
    let right = if right.is_empty() {
        Vec::new()
    } else {
        vec![span(&right, DIM)]
    };
    Line::Text { left, right }
}

/// The title over `menu`'s list: the search's, that of the group the top
/// row falls under, the top row itself where it is a group's title, or the
/// page's; and whether the top row is that title, then not shown again
/// under it.
fn list_title(menu: &Menu, list: &[Place]) -> (String, bool) {
    if menu.searching().is_some() {
        return (String::from("FOUND"), false);
    }
    let top = list.get(menu.top()).copied();
    if let Some(row) = top
        .and_then(|place| menu.row(place))
        .filter(|row| row.applies.heading())
    {
        return (row.label.clone(), true);
    }
    let group = top.and_then(|place| menu.heading_of(place));
    let page = menu
        .pages()
        .get(menu.page())
        .map(|(page, _)| page.title.as_str());
    (group.or(page).unwrap_or_default().to_owned(), false)
}

/// The right of the line of `row`, at `index` of `menu`'s list: its mark,
/// its value, gold and between arrows where it is chosen and can change,
/// then when a change takes hold where `timed`; with where its arrows are.
fn right_of(menu: &Menu, row: &Row, index: usize, timed: bool) -> (Vec<Span>, Option<Arrows>) {
    let chosen = index == menu.cursor();
    let mut right = Vec::new();
    if !row.mark.is_empty() {
        right.push(span(&format!("{} ", row.mark), DIM));
    }
    let before = letters_of(&right);
    let steps = chosen && row.applies.steps();
    if steps {
        let lit = |back: bool| {
            if menu.hover() == Some(Spot::Arrow(index, back)) {
                VALUE
            } else {
                GOLD
            }
        };
        right.push(span("< ", lit(true)));
        right.push(span(&row.value, GOLD));
        right.push(span(" >", lit(false)));
    } else {
        right.push(span(&row.value, if chosen { GOLD } else { VALUE }));
    }
    if timed {
        let word = when(&row.applies);
        let pad = " ".repeat(WHEN_LETTERS.saturating_sub(count(word)));
        right.push(span(&format!("  {word}{pad}"), DIM));
    }
    let arrows = steps.then(|| Arrows {
        length: letters_of(&right),
        back: before,
        on: before + 2 + count(&row.value) + 1,
    });
    (right, arrows)
}

/// The line of `menu`'s row at `index` of its list, at `place`, its value
/// before a column of when where `timed`, cut to `columns` letters; with
/// what it is for the pointer.
fn row_line(
    menu: &Menu,
    (index, place): (usize, Place),
    (timed, columns): (bool, usize),
) -> Option<(Line, Part)> {
    let row = menu.row(place)?;
    if row.applies.heading() {
        return Some((Line::Heading(row.label.clone()), Part::Other));
    }
    let chosen = index == menu.cursor();
    let lit =
        chosen || matches!(menu.hover(), Some(Spot::Row(at) | Spot::Arrow(at, _)) if at == index);
    let (right, arrows) = right_of(menu, row, index, timed);
    let room = columns.saturating_sub(letters_of(&right) + 1);
    let mut left = vec![
        span(if chosen { CHOSEN.0 } else { CHOSEN.1 }, GOLD),
        span(&row.label, if lit { VALUE } else { LABEL }),
    ];
    if menu.searching().is_some() {
        let under = menu
            .heading_of(place)
            .or_else(|| {
                menu.pages()
                    .get(place.0)
                    .map(|(page, _)| page.title.as_str())
            })
            .unwrap_or_default();
        let under = format!("  {under}");
        if letters_of(&left) + count(&under) <= room {
            left.push(span(&under, DIM));
        }
    }
    cut(&mut left, room);
    Some((Line::Text { left, right }, Part::Row(index, arrows)))
}

/// The lines of the chosen row of `menu` in `shape`: its name as a title
/// over what it does, then the line the last change left or the parts of
/// its note those words do not hold, `shape.words` lines in all, what it
/// does cut short where the two need more.
fn words(menu: &Menu, shape: Shape) -> Vec<Line> {
    let chosen = menu.chosen().map(|(_, row)| row);
    let width = shape.columns;
    let (tail, colour) = match menu.line() {
        Some(Outcome::Changed(said)) => (wrapped(said, width), GOLD),
        Some(Outcome::Refused(said)) => (wrapped(said, width), CRIMSON),
        Some(Outcome::Same) | None => (
            chosen.map_or_else(Vec::new, |row| wrapped(&note(row), width)),
            DIM,
        ),
    };
    let tail = kept(tail, shape.words, width);
    let about = chosen.map_or_else(Vec::new, |row| wrapped(&row.about, width));
    let about = kept(about, shape.words - tail.len(), width);
    let filled = about.len() + tail.len();
    let mut lines = vec![Line::Heading(
        chosen.map_or_else(String::new, |row| row.label.clone()),
    )];
    lines.extend(about.iter().map(|text| note_line(text, LABEL)));
    lines.extend(tail.iter().map(|text| note_line(text, colour)));
    lines.extend((filled..shape.words).map(|_| note_line("", LABEL)));
    lines
}

/// The foot: Ravana's name, and at the right the keys, a pad's while the
/// last press came from a pad.
fn foot(menu: &Menu) -> Line {
    let named = if menu.by_pad() {
        &PAD_KEYS
    } else {
        &KEYBOARD_KEYS
    };
    let mut right = Vec::new();
    for (key, does) in named {
        if !right.is_empty() {
            right.push(span("  ", DIM));
        }
        right.push(span(key, LABEL));
        right.push(span(&format!(" {does}"), DIM));
    }
    Line::Text {
        left: vec![span(ravana_core::panel::BRAND, SAND)],
        right,
    }
}

/// `menu`'s panel in `shape` with `fits` of its list's rows, and what each
/// of its lines is for the pointer.
fn panel(menu: &Menu, shape: Shape, fits: usize) -> (Panel, Vec<Part>) {
    let list = menu.list();
    let mut panel = Panel::new(u16::try_from(shape.columns).unwrap_or(u16::MAX));
    let mut parts = Vec::new();
    let (line, part) = pages(menu);
    panel.lines.push(line);
    parts.push(part);
    panel.lines.push(search(menu, &list, fits));
    parts.push(Part::Search);
    let (title, shown) = list_title(menu, &list);
    panel.heading(&title);
    parts.push(Part::Other);
    if list.is_empty() {
        let empty = if menu.searching().is_some() {
            "NOTHING ON ANY PAGE HOLDS THAT"
        } else {
            "NOTHING ON THIS PAGE"
        };
        panel.note(empty, DIM);
        parts.push(Part::Other);
    }
    let timed = timed(list.iter().filter_map(|&place| menu.row(place)));
    let first = menu.top() + usize::from(shown);
    for (index, &place) in list.iter().enumerate().skip(first).take(fits) {
        if let Some((line, part)) = row_line(menu, (index, place), (timed, shape.columns)) {
            panel.lines.push(line);
            parts.push(part);
        }
    }
    for line in words(menu, shape) {
        panel.lines.push(line);
        parts.push(Part::Other);
    }
    panel.lines.push(note_line("", LABEL));
    parts.push(Part::Other);
    panel.lines.push(foot(menu));
    parts.push(Part::Other);
    (panel, parts)
}

/// What lies where on `panel`, whose lines are `parts`, painted with `look`
/// into `picture`.
fn layout(panel: &Panel, parts: &[Part], look: &Look, picture: &Picture) -> Layout {
    let advance = look.advance();
    let px = |letters: usize| {
        u32::try_from(letters)
            .unwrap_or(u32::MAX)
            .saturating_mul(advance)
    };
    let (left, right) = (look.margin(), picture.width.saturating_sub(look.margin()));
    let mut layout = Layout {
        sheet: [0, 0, picture.width, picture.height],
        ..Layout::default()
    };
    for (part, (top, tall)) in parts.iter().zip(look.bands(panel)) {
        let bottom = top + tall;
        match part {
            Part::Pages(pages) => {
                for &(page, from, to) in pages {
                    let rect = [left + px(from), top, left + px(to), bottom];
                    layout.tabs.push((page, rect));
                }
            }
            Part::Search => layout.search = Some([left, top, right, bottom]),
            Part::Row(place, arrows) => {
                layout.rows.push((*place, [left, top, right, bottom]));
                if let Some(arrows) = arrows {
                    let start = right.saturating_sub(px(arrows.length));
                    let hit = |column: usize| {
                        let at = start + px(column);
                        [at.saturating_sub(advance), top, at + 2 * advance, bottom]
                    };
                    layout.arrows = Some((*place, hit(arrows.back), hit(arrows.on)));
                }
            }
            Part::Other => {}
        }
    }
    layout
}

/// Draws `menu` in `shape` with `fits` of its list's rows into `picture`
/// with `letters` spaced as `look` says; what lies where.
pub(in super::super) fn draw(
    menu: &Menu,
    (shape, fits): (Shape, usize),
    letters: &Letters,
    look: &Look,
    picture: &mut Picture,
) -> Layout {
    let (panel, parts) = panel(menu, shape, fits);
    paint(&panel, letters, look, picture);
    layout(&panel, &parts, look, picture)
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use ravana_sys::font::Letters;

    use super::{
        LEAST_ROWS, MOST_COLUMNS, MOST_ROWS, Shape, cut, draw, kept, note, panel, rows_fit, shape,
        wrapped,
    };
    use crate::output::overlay::menu::state::{Menu, Spot};
    use crate::output::overlay::menu::{Applies, Outcome, Page, Press, Row};
    use crate::output::overlay::paint::{Look, Picture};
    use crate::output::overlay::panel::{
        CRIMSON, DIM, GOLD, GROUND, LABEL, Line, SAND, STRIP, Span, VALUE, span,
    };

    /// A row named `label` reading `value` that applies as `applies`.
    fn row(label: &str, value: &str, applies: Applies) -> Row {
        Row {
            key: label.to_lowercase(),
            label: label.to_owned(),
            value: value.to_owned(),
            note: String::new(),
            mark: String::new(),
            about: format!("What {label} does."),
            applies,
        }
    }

    /// A group's title.
    fn heading(label: &str) -> Row {
        row(label, "", Applies::Heading)
    }

    /// A menu of a settings page, a page of groups and a page of facts,
    /// showing `fits` rows.
    fn menu(fits: usize) -> Menu {
        let display = Page {
            title: String::from("Display"),
            rows: vec![
                Row {
                    note: String::from("straight to the display · 240 Hz"),
                    about: String::from(
                        "Fullscreen sends frames straight to the display, so a laptop's panel can switch to the graphics card.",
                    ),
                    ..row("Display", "Fullscreen", Applies::NextStart)
                },
                row(
                    "Output",
                    "Auto",
                    Applies::Fixed(String::from("RAVANA_OUTPUT sets it")),
                ),
                row("Frame rate", "30", Applies::Now),
            ],
        };
        let game = Page {
            title: String::from("Game"),
            rows: vec![
                heading("Shadows"),
                Row {
                    mark: String::from("console"),
                    ..row("Sun shadows", "High", Applies::Reset)
                },
                row("Local shadows", "High", Applies::NextStart),
                heading("Water"),
                row("Waves", "Medium", Applies::NextStart),
                row("Foam", "On", Applies::NextStart),
            ],
        };
        let about = Page {
            title: String::from("About"),
            rows: vec![row(
                "Graphics card",
                "NVIDIA GeForce RTX 5070 Laptop GPU · 8 GB",
                Applies::Fact,
            )],
        };
        let mut menu = Menu::default();
        menu.set_pages(vec![(display, 0), (game, 0), (about, 1)]);
        menu.fit(fits);
        menu
    }

    /// The text of `spans`, joined.
    fn text(spans: &[Span]) -> String {
        spans.iter().map(|piece| piece.text.as_str()).collect()
    }

    /// The left and right of a line of text, joined; a title's text after
    /// a hash.
    fn read(line: &Line) -> (String, String) {
        match line {
            Line::Text { left, right } => (text(left), text(right)),
            Line::Heading(title) => (format!("# {title}"), String::new()),
            Line::Strip { .. } | Line::Bar(_) => (String::from("?"), String::new()),
        }
    }

    /// The lines of `menu`'s panel in its shape with `fits` rows, read.
    fn shown(menu: &Menu, fits: usize) -> Vec<(String, String)> {
        let (panel, _) = panel(menu, shape(menu), fits);
        panel.lines.iter().map(read).collect()
    }

    /// The colour of the span of `line` whose text is `piece`.
    fn colour_of(line: &Line, piece: &str) -> Option<[u8; 3]> {
        let Line::Text { left, right } = line else {
            return None;
        };
        left.iter()
            .chain(right)
            .find(|span| span.text == piece)
            .map(|span| span.colour)
    }

    /// The when column's text for `word`.
    fn column(word: &str) -> String {
        format!("  {word:<10}")
    }

    /// The keys a keyboard's foot names.
    const KEYS: &str = "LEFT RIGHT CHANGE  TAB PAGE  ESC CLOSE";

    /// The letters of the foot: Ravana's name, four letters' room and the
    /// keys.
    fn foot() -> usize {
        ravana_core::panel::BRAND.chars().count() + 4 + KEYS.len()
    }

    /// Letters of a `cell` whose every character is a solid block.
    fn blocks(cell: (u32, u32)) -> Letters {
        Letters {
            face: String::from("blocks"),
            cell,
            baseline: cell.1 * 3 / 4,
            coverage: vec![
                255;
                ravana_sys::font::COUNT * usize::try_from(cell.0 * cell.1).unwrap()
            ],
        }
    }

    /// The menu is a panel of the panels' kind: the pages with the open one
    /// gold, the search's hint, the page's title, its rows with the chosen
    /// one marked and its value gold between arrows, every value before a
    /// column of when its change takes hold in the quiet colour, what the
    /// chosen row does with the note's parts those words do not hold, and
    /// after a line's room Ravana's name with the keys at the right.
    #[test]
    fn lays_out_a_page() {
        let menu = menu(10);
        let shape = shape(&menu);
        let (panel, parts) = panel(&menu, shape, 10);
        assert_eq!(parts.len(), panel.lines.len());
        let lines: Vec<(String, String)> = panel.lines.iter().map(read).collect();
        let expected = [
            ("Display  Game  About", String::new()),
            ("TYPE TO SEARCH EVERY PAGE", String::new()),
            ("# Display", String::new()),
            (
                "» Display",
                format!("< Fullscreen >{}", column("NEXT START")),
            ),
            ("  Output", format!("Auto{}", column("FIXED"))),
            ("  Frame rate", format!("30{}", column("LIVE"))),
            ("# Display", String::new()),
            (
                "Fullscreen sends frames straight to the display, so a",
                String::new(),
            ),
            (
                "laptop's panel can switch to the graphics card.",
                String::new(),
            ),
            ("240 Hz", String::new()),
            ("", String::new()),
            (ravana_core::panel::BRAND, String::from(KEYS)),
        ];
        assert_eq!(lines.len(), expected.len());
        for (at, (left, right)) in expected.iter().enumerate() {
            assert_eq!(lines[at], ((*left).to_owned(), right.clone()), "line {at}");
        }
        assert_eq!(colour_of(&panel.lines[0], "Display"), Some(GOLD));
        assert_eq!(colour_of(&panel.lines[0], "Game"), Some(DIM));
        assert_eq!(colour_of(&panel.lines[3], "Display"), Some(VALUE));
        assert_eq!(colour_of(&panel.lines[3], "< "), Some(GOLD));
        assert_eq!(colour_of(&panel.lines[3], "Fullscreen"), Some(GOLD));
        assert_eq!(colour_of(&panel.lines[4], "Output"), Some(LABEL));
        assert_eq!(colour_of(&panel.lines[4], "Auto"), Some(VALUE));
        assert_eq!(colour_of(&panel.lines[4], &column("FIXED")), Some(DIM));
        assert_eq!(colour_of(&panel.lines[7], &lines[7].0), Some(LABEL));
        assert_eq!(colour_of(&panel.lines[9], "240 Hz"), Some(DIM));
        assert_eq!(
            colour_of(&panel.lines[11], ravana_core::panel::BRAND),
            Some(SAND)
        );
    }

    /// The menu keeps one width from page to page: as wide as the widest
    /// row chosen of any page or its foot, a row never over the most; its
    /// words are as many lines as the longest of the shown rows' need,
    /// never under the least.
    #[test]
    fn keeps_its_shape() {
        let mut menu = menu(10);
        assert_eq!(
            shape(&menu),
            Shape {
                columns: 2 + 13 + 1 + 41,
                words: 3
            }
        );
        menu.press(Press::NextPage, false, None, Instant::now());
        assert_eq!(shape(&menu).words, 2);
        let page = |label: &str, mark: &str| {
            let mut menu = Menu::default();
            let row = Row {
                mark: mark.to_owned(),
                ..row(label, "Medium", Applies::NextStart)
            };
            let rows = vec![row];
            menu.set_pages(vec![(
                Page {
                    title: String::from("Game"),
                    rows,
                },
                0,
            )]);
            shape(&menu)
        };
        let long = "A setting with a name far longer than any the menu holds now";
        assert_eq!(page(long, "").columns, MOST_COLUMNS);
        assert_eq!(page("Water", "").columns, foot());
        let fair = page("Texture distance, lone detailed models", "console");
        assert_eq!(
            fair,
            Shape {
                columns: 2 + 38 + 1 + 8 + 10 + 12,
                words: 2
            }
        );
    }

    /// Words break at spaces within the width, a longer word cut; kept to
    /// a number of lines, the last ends in dots; a note keeps a fixed
    /// row's reason first and leaves out the parts its row's words, its
    /// mark or the word of when it takes hold say; spans are cut to the
    /// room left.
    #[test]
    fn wraps_and_cuts() {
        assert_eq!(wrapped("one two three", 7), ["one two", "three"]);
        assert_eq!(wrapped("abcdefghij k", 4), ["abcd", "k"]);
        assert_eq!(wrapped("  ", 10), Vec::<String>::new());
        let lines = kept(wrapped("one two three four", 7), 2, 7);
        assert_eq!(lines, ["one two", "thre..."]);
        assert_eq!(kept(vec![String::from("a")], 0, 7), Vec::<String>::new());
        let fixed = Row {
            note: String::from("held · what it does"),
            about: String::from("What it does, in short."),
            ..row(
                "Output",
                "Auto",
                Applies::Fixed(String::from("A switch sets it")),
            )
        };
        assert_eq!(note(&fixed), "A switch sets it · held");
        let later = Row {
            note: String::from("not yet · read as set"),
            ..row("Preset", "Quality", Applies::NotYet)
        };
        assert_eq!(note(&later), "read as set");
        let marked = Row {
            note: String::from("console · read as set"),
            mark: String::from("console"),
            ..row("Sun shadows", "High", Applies::Now)
        };
        assert_eq!(note(&marked), "read as set");
        let mut spans = vec![span("» ", GOLD), span("Long name", LABEL), span(" x", DIM)];
        cut(&mut spans, 6);
        assert_eq!(text(&spans), "» Long");
        assert_eq!(spans.len(), 2);
    }

    /// A page of groups: the list's title is the group its top row falls
    /// under, that group's own title not shown again under it, and the
    /// chosen row's number among the rows shows while the list is longer
    /// than fits; a search titles its list as found, tells each row's
    /// group and how many rows hold it, or that none does.
    #[test]
    fn titles_groups_and_searches() {
        let mut menu = menu(3);
        let now = Instant::now();
        menu.press(Press::NextPage, false, None, now);
        let lines = shown(&menu, 3);
        assert_eq!(lines[1].1, "1 OF 4");
        assert_eq!(lines[2].0, "# Shadows");
        assert_eq!(lines[3].0, "» Sun shadows");
        assert_eq!(
            lines[3].1,
            format!("console < High >{}", column("AT RESET"))
        );
        assert_eq!(lines[4].0, "  Local shadows");
        assert_eq!(lines[5].0, "# Water");
        for _ in 0..3 {
            menu.press(Press::Down, false, None, now);
        }
        let lines = shown(&menu, 3);
        assert_eq!(lines[1].1, "4 OF 4");
        assert_eq!(lines[2].0, "# Water");
        assert_eq!(lines[3].0, "  Waves");
        assert_eq!(lines[4].0, "» Foam");
        for letter in "sha".chars() {
            menu.press(Press::Letter(letter), false, None, now);
        }
        let (panel, _) = panel(&menu, shape(&menu), 3);
        assert_eq!(colour_of(&panel.lines[0], "Game"), Some(DIM));
        let lines = shown(&menu, 3);
        assert_eq!(
            lines[1],
            (String::from("SEARCH sha_"), String::from("2 FOUND"))
        );
        assert_eq!(lines[2].0, "# FOUND");
        assert_eq!(lines[3].0, "» Sun shadows  Shadows");
        assert_eq!(lines[4].0, "  Local shadows  Shadows");
        menu.press(Press::Letter('z'), false, None, now);
        let lines = shown(&menu, 3);
        assert_eq!(lines[3].0, "NOTHING ON ANY PAGE HOLDS THAT");
        assert_eq!(lines[4].0, "# ");
    }

    /// The line a change leaves takes the note's place in its colour, gold
    /// or crimson, what the row does cut short where both need more than
    /// the words' lines; the pad's keys show while a pad is used.
    #[test]
    fn tells_what_a_change_did() {
        let mut menu = menu(10);
        let now = Instant::now();
        menu.done(
            Outcome::Changed(String::from(
                "Display: Fullscreen, from the next start. Saved to ravana.toml.",
            )),
            now,
        );
        let (panel, _) = panel(&menu, shape(&menu), 10);
        let lines: Vec<(String, String)> = panel.lines.iter().map(read).collect();
        assert_eq!(
            lines[7].0,
            "Fullscreen sends frames straight to the display, so a..."
        );
        assert_eq!(
            lines[8].0,
            "Display: Fullscreen, from the next start. Saved to"
        );
        assert_eq!(lines[9].0, "ravana.toml.");
        assert_eq!(colour_of(&panel.lines[8], &lines[8].0), Some(GOLD));
        menu.press(Press::Down, true, None, now);
        menu.press(Press::Right, true, None, now);
        let (panel, _) = super::panel(&menu, shape(&menu), 10);
        let lines: Vec<(String, String)> = panel.lines.iter().map(read).collect();
        assert_eq!(lines[7].0, "What Output does.");
        assert_eq!(lines[8].0, "Output is fixed: RAVANA_OUTPUT sets it.");
        assert_eq!(colour_of(&panel.lines[8], &lines[8].0), Some(CRIMSON));
        assert_eq!(lines[10].0, "");
        assert_eq!(lines[11].1, "LEFT RIGHT CHANGE  LB RB PAGE  B CLOSE");
    }

    /// As many rows show as fit the output under the menu's other lines,
    /// never fewer than the least nor more than the most.
    #[test]
    fn fits_rows_to_the_output() {
        let letters = blocks((10, 20));
        let look = Look::of(&letters);
        let shape = Shape {
            columns: 60,
            words: 3,
        };
        let lines = (700 - 2 * 16 - look.frame()) / look.line();
        assert_eq!(
            rows_fit(&look, 700, 16, shape),
            usize::try_from(lines).unwrap() - 9
        );
        assert_eq!(rows_fit(&look, 100, 16, shape), LEAST_ROWS);
        assert_eq!(rows_fit(&look, 4_000, 16, shape), MOST_ROWS);
    }

    /// Drawn, the menu is an opaque panel with the panels' strip along its
    /// top and its open page's name in gold; the pointer finds a page's
    /// name, a row, the chosen row's arrows, the search, the rest of the
    /// panel and nothing outside it; a page's name the pointer is over is
    /// drawn white.
    #[test]
    fn draws_and_finds_what_lies_where() {
        let letters = blocks((10, 20));
        let look = Look::of(&letters);
        let mut menu = menu(10);
        let shape = shape(&menu);
        let mut picture = Picture::default();
        let layout = draw(&menu, (shape, 10), &letters, &look, &mut picture);
        assert_eq!(picture.width, 2 * look.margin() + 570);
        assert!(picture.alpha.is_empty(), "opaque, as the panels are");
        assert_eq!(picture.pixels[0], STRIP[0]);
        let width = picture.width;
        let pixel = |picture: &Picture, x: u32, y: u32| {
            picture.pixels[usize::try_from(y * width + x).unwrap()]
        };
        let tab = layout.tabs[0].1;
        assert_eq!(pixel(&picture, tab[0] + 1, tab[1] + 10), GOLD);
        assert_eq!(pixel(&picture, tab[0] + 75, tab[1] + 10), GROUND);
        assert_eq!((layout.tabs.len(), layout.rows.len()), (3, 3));
        let middle = |rect: [u32; 4]| {
            (
                u32::midpoint(rect[0], rect[2]),
                u32::midpoint(rect[1], rect[3]),
            )
        };
        assert_eq!(layout.spot(middle(layout.tabs[2].1)), Some(Spot::Tab(2)));
        assert_eq!(layout.spot(middle(layout.rows[1].1)), Some(Spot::Row(1)));
        let (place, back, on) = layout.arrows.unwrap();
        assert_eq!(place, 0);
        assert_eq!(back[2] - back[0], 30);
        assert!(back[2] <= on[0]);
        assert_eq!(layout.spot(middle(back)), Some(Spot::Arrow(0, true)));
        assert_eq!(layout.spot(middle(on)), Some(Spot::Arrow(0, false)));
        let right = width - look.margin();
        assert_eq!(on[2], right - 12 * 10 - 10 + 20, "a letter past the arrow");
        let search = layout.search.unwrap();
        assert_eq!(layout.spot(middle(search)), Some(Spot::Search));
        assert_eq!(layout.spot((2, picture.height - 3)), Some(Spot::Sheet));
        assert_eq!(layout.spot((width, 5)), None);
        menu.press(
            Press::Point(1, 1),
            false,
            Some(Spot::Tab(2)),
            Instant::now(),
        );
        draw(&menu, (shape, 10), &letters, &look, &mut picture);
        let tab = layout.tabs[2].1;
        assert_eq!(pixel(&picture, tab[0] + 1, tab[1] + 10), VALUE);
    }
}
