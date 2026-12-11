//! How the menu looks: a panel of the family the full panel and the
//! extended figures are, drawn by their painter with their letters, sizes,
//! colours and spacing, every line as large as a row and in capitals. Its
//! lines, top down: the pages in tabs over a rule, the open tab framed,
//! gold and joined to the page, a key cap at either end for turning the
//! page, the tabs scrolled to keep the open one in view where they do not
//! all fit, a mark at each cut end; the search line, open with what is
//! typed and a cursor, shut with what it found, or the key that opens it,
//! with how many rows it found or, in a list longer than shows, which row
//! of how many is chosen; on a page of groups the title of the group its
//! top row falls under; the rows, each its name at the left and its value
//! at the right, then when a change takes hold in the quiet colour, the
//! chosen row marked at its left and its value gold, between arrows where
//! it can change, the groups under titles of their own; under a rule what
//! the chosen row does and the parts of its note the row does not say
//! already, or the line the last change left; the keys at the right; and
//! at the foot Ravana's name with, where it fits, where Ravana is made at
//! the right, as on the other panels. It is as wide as its tabs, its keys,
//! Ravana's name or the widest row of every page, so it keeps its width
//! from page to page, no wider than the output, and as tall as the page
//! needs; the keys and the foot each have a line of their own, so neither
//! widens it past its rows. What lies where is kept for the pointer.

use ravana_sys::font::Letters;

use super::super::paint::{Look, Picture, paint};
use super::super::panel::{
    CRIMSON, Colour, DIM, GOLD, LABEL, Line, Panel, Span, Tab, TabKind, VALUE, span,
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

/// The lines of text beside the tabs, the list's rows, a group's title
/// and the words: the search, the rule over the words, the room over the
/// keys, the keys and the foot.
const TEXT_LINES: usize = 5;

/// The marker before the chosen row's name, and the room it takes before
/// the other rows'.
const CHOSEN: (&str, &str) = ("» ", "  ");

/// The keys on a keyboard the foot names: each key and what it does.
const KEYBOARD_KEYS: [(&str, &str); 4] = [
    ("UP DOWN", "CHOOSE"),
    ("LEFT RIGHT", "CHANGE"),
    ("/", "SEARCH"),
    ("ESC", "CLOSE"),
];

/// The keys on a pad it names.
const PAD_KEYS: [(&str, &str); 4] = [
    ("UP DOWN", "CHOOSE"),
    ("LEFT RIGHT", "CHANGE"),
    ("Y", "SEARCH"),
    ("B", "CLOSE"),
];

/// The key that opens the search on a keyboard and on a pad.
const SEARCH_KEYS: (&str, &str) = ("/", "Y");

/// The key caps at the ends of the tabs on a keyboard, back and on.
const KEYBOARD_CAPS: (&str, &str) = ("Q", "E");

/// The key caps on a pad.
const PAD_CAPS: (&str, &str) = ("LB", "RB");

/// The marks at the cut ends of tabs that do not all fit.
const CUT: (&str, &str) = ("«", "»");

/// What keeps the menu's size from row to row and page to page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in super::super) struct Shape {
    /// Its width, in letters.
    columns: usize,
    /// The lines what the chosen row does and its note are given.
    words: usize,
    /// Whether a group's title stands over the list.
    titled: bool,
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
    /// The tabs and key caps, each with what it is for the pointer, its
    /// first column and the column past its last.
    Strip(Vec<(Spot, usize, usize)>),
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
    /// The pages' tabs, each with its place.
    tabs: Vec<(usize, Rect)>,
    /// The key caps, each with whether it turns back.
    turns: Vec<(bool, Rect)>,
    /// The row of tabs.
    strip: Option<Rect>,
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
        if let Some(&(back, _)) = self.turns.iter().find(|(_, rect)| inside(point, *rect)) {
            return Some(Spot::Turn(back));
        }
        if self.search.is_some_and(|rect| inside(point, rect)) {
            return Some(Spot::Search);
        }
        if self.strip.is_some_and(|rect| inside(point, rect)) {
            return Some(Spot::Strip);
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

/// The key caps at the ends of `menu`'s tabs: a pad's while the last press
/// came from a pad.
const fn caps(menu: &Menu) -> (&'static str, &'static str) {
    if menu.by_pad() {
        PAD_CAPS
    } else {
        KEYBOARD_CAPS
    }
}

/// The letters a tab or a key cap of `text` takes: its own and one of room
/// on either side.
fn tab_width(text: &str) -> usize {
    count(text) + 2
}

/// The letters the tabs of `menu`'s pages take between their key caps.
fn tabs_width(menu: &Menu) -> usize {
    menu.pages()
        .iter()
        .map(|(page, _)| tab_width(&page.title))
        .sum()
}

/// The letters the whole row of `menu`'s tabs takes with key caps `caps`,
/// each a letter apart from the tabs.
fn strip_width(menu: &Menu, caps: (&str, &str)) -> usize {
    tab_width(caps.0) + 1 + tabs_width(menu) + 1 + tab_width(caps.1)
}

/// The first and last of tabs `widths` letters wide that fit `room`
/// letters with the tab at `keep` among them: all of them when they fit,
/// else the most that fit with two letters for a mark at each cut end, the
/// earliest such; none without tabs.
fn window(widths: &[usize], keep: usize, room: usize) -> Option<(usize, usize)> {
    let last = widths.len().checked_sub(1)?;
    let keep = keep.min(last);
    if widths.iter().sum::<usize>() <= room {
        return Some((0, last));
    }
    let mut best = (keep, keep);
    for first in 0..=keep {
        for end in keep..=last {
            let marks = 2 * (usize::from(first > 0) + usize::from(end < last));
            let wide = widths[first..=end].iter().sum::<usize>() + marks;
            if wide <= room && end - first > best.1 - best.0 {
                best = (first, end);
            }
        }
    }
    Some(best)
}

/// The letters `keys` take, each key and what it does, two spaces between.
fn keys_width(keys: &[(&str, &str)]) -> usize {
    keys.iter()
        .map(|(key, does)| count(key) + 1 + count(does) + 2)
        .sum::<usize>()
        .saturating_sub(2)
}

/// The shape of `menu` on an output with room for `most` letters across:
/// as wide as its tabs with either key caps, either line of keys, Ravana's
/// name and the widest of its rows chosen, the tabs and rows at most
/// [`MOST_COLUMNS`], and never wider than `most`; its words given as many
/// lines as the longest words and note of the rows its list holds take at
/// that width, within [`WORDS`]; titled on a page of groups while no
/// search is typed.
pub(in super::super) fn shape(menu: &Menu, most: usize) -> Shape {
    let pages = menu.pages();
    let strip = strip_width(menu, KEYBOARD_CAPS)
        .max(strip_width(menu, PAD_CAPS))
        .min(MOST_COLUMNS);
    let foot = keys_width(&KEYBOARD_KEYS)
        .max(keys_width(&PAD_KEYS))
        .max(count(ravana_core::panel::BRAND));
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
    let columns = rows.max(strip).max(foot).min(most.max(1));
    let list = menu.list();
    let words = list
        .iter()
        .filter_map(|&place| menu.row(place))
        .filter(|row| !row.applies.heading())
        .map(|row| wrapped(&row.about, columns).len() + wrapped(&note(row), columns).len())
        .max()
        .unwrap_or(0)
        .clamp(WORDS.0, WORDS.1);
    let titled = list_title(menu, &list).is_some();
    Shape {
        columns,
        words,
        titled,
    }
}

/// The letters across `menu` takes with all the room it wants.
pub(in super::super) fn columns(menu: &Menu) -> usize {
    shape(menu, usize::MAX).columns
}

/// How many of the list's rows fit an output `height` pixels high with
/// `look`, the menu `at` from its top and bottom and of `shape`: within
/// [`LEAST_ROWS`] and [`MOST_ROWS`].
pub(in super::super) fn rows_fit(look: &Look, height: u32, at: u32, shape: Shape) -> usize {
    let room = height
        .saturating_sub(2 * at)
        .saturating_sub(look.frame())
        .saturating_sub(look.tabs());
    let lines = usize::try_from(room / look.line().max(1)).unwrap_or(0);
    lines
        .saturating_sub(TEXT_LINES + usize::from(shape.titled) + shape.words)
        .clamp(LEAST_ROWS, MOST_ROWS)
}

/// The row of `menu`'s tabs across `columns` letters: a key cap for
/// turning back at the left and one for turning on at the right; between
/// them the pages' tabs, the open one gold while no search is typed, one
/// the pointer is over in the labels' colour and the rest dim, scrolled to
/// keep the open page's tab in view where they do not all fit, with a mark
/// at each cut end; and where each tab and key cap lies.
fn strip(menu: &Menu, columns: usize) -> (Line, Part) {
    let (back, on) = caps(menu);
    let lit = |spot: Spot| {
        if menu.hover() == Some(spot) {
            VALUE
        } else {
            LABEL
        }
    };
    let right = columns.saturating_sub(tab_width(on));
    let start = tab_width(back) + 1;
    let room = right.saturating_sub(1).saturating_sub(start);
    let mut tabs = vec![Tab {
        at: 0,
        span: span(back, lit(Spot::Turn(true))),
        kind: TabKind::Cap,
    }];
    let mut places = vec![(Spot::Turn(true), 0, tab_width(back))];
    let pages = menu.pages();
    let widths: Vec<usize> = pages
        .iter()
        .map(|(page, _)| tab_width(&page.title))
        .collect();
    let piece = |at: usize, text: &str, colour, kind| Tab {
        at: u32::try_from(at).unwrap_or(u32::MAX),
        span: span(text, colour),
        kind,
    };
    if let Some((first, last)) = window(&widths, menu.page(), room) {
        let mut column = start;
        if first > 0 {
            tabs.push(piece(column, CUT.0, DIM, TabKind::Mark));
            column += 2;
        }
        for (index, (page, _)) in pages.iter().enumerate().take(last + 1).skip(first) {
            let open = menu.searching().is_none() && index == menu.page();
            let (colour, kind) = if open {
                (GOLD, TabKind::Open)
            } else if menu.hover() == Some(Spot::Tab(index)) {
                (LABEL, TabKind::Shut)
            } else {
                (DIM, TabKind::Shut)
            };
            tabs.push(piece(column, &page.title, colour, kind));
            places.push((Spot::Tab(index), column, column + widths[index]));
            column += widths[index];
        }
        if last + 1 < pages.len() {
            tabs.push(piece(right.saturating_sub(2), CUT.1, DIM, TabKind::Mark));
        }
    }
    tabs.push(piece(right, on, lit(Spot::Turn(false)), TabKind::Cap));
    places.push((Spot::Turn(false), right, right + tab_width(on)));
    (Line::Tabs(tabs), Part::Strip(places))
}

/// The search's line of `menu`: open, what is typed and a cursor; shut,
/// what it found, or the key that opens it, a pad's while the last press
/// came from a pad; at the right, when `list` holds more rows than `fits`,
/// which of them is chosen, else how many a search found.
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
    let key = if menu.by_pad() {
        SEARCH_KEYS.1
    } else {
        SEARCH_KEYS.0
    };
    let typed = menu.searching().unwrap_or_default();
    let left = if menu.typing() {
        vec![span("SEARCH ", LABEL), span(&format!("{typed}_"), VALUE)]
    } else if typed.is_empty() {
        vec![span(&format!("PRESS {key} TO SEARCH EVERY PAGE"), hint)]
    } else {
        vec![span("SEARCH ", LABEL), span(typed, VALUE)]
    };
    let right = if right.is_empty() {
        Vec::new()
    } else {
        vec![span(&right, DIM)]
    };
    Line::Text { left, right }
}

/// The title over `menu`'s list on a page of groups while no search is
/// typed: the top row itself where it is a group's title, or that of the
/// group the top row falls under, the page's above the first group; and
/// whether the top row is that title, then not shown again under it.
fn list_title(menu: &Menu, list: &[Place]) -> Option<(String, bool)> {
    let grouped = list
        .iter()
        .any(|&place| menu.row(place).is_some_and(|row| row.applies.heading()));
    if menu.searching().is_some() || !grouped {
        return None;
    }
    let top = list.get(menu.top()).copied();
    if let Some(row) = top
        .and_then(|place| menu.row(place))
        .filter(|row| row.applies.heading())
    {
        return Some((row.label.clone(), true));
    }
    let group = top.and_then(|place| menu.heading_of(place));
    let page = menu
        .pages()
        .get(menu.page())
        .map(|(page, _)| page.title.as_str());
    Some((group.or(page).unwrap_or_default().to_owned(), false))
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
/// before a column of when where `timed`, cut to `columns` letters, a
/// value too long for them cut too, its arrows then left out; with what it
/// is for the pointer.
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
    let (mut right, mut arrows) = right_of(menu, row, index, timed);
    let most = columns.saturating_sub(count(CHOSEN.0) + 2);
    if letters_of(&right) > most {
        cut(&mut right, most);
        arrows = None;
    }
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

/// The lines of the chosen row of `menu` in `shape`: a rule over what it
/// does, then the line the last change left or the parts of its note those
/// words do not hold, `shape.words` lines in all, what it does cut short
/// where the two need more.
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
    let mut lines = vec![Line::Heading(String::new())];
    lines.extend(about.iter().map(|text| note_line(text, LABEL)));
    lines.extend(tail.iter().map(|text| note_line(text, colour)));
    lines.extend((filled..shape.words).map(|_| note_line("", LABEL)));
    lines
}

/// The keys within `columns` letters, at the right, a pad's while the last
/// press came from a pad; where they do not all fit, the first keys go.
fn keys(menu: &Menu, columns: usize) -> Line {
    let named: &[(&str, &str)] = if menu.by_pad() {
        &PAD_KEYS
    } else {
        &KEYBOARD_KEYS
    };
    let mut first = 0;
    while first + 1 < named.len() && keys_width(&named[first..]) > columns {
        first += 1;
    }
    let mut right = Vec::new();
    for (key, does) in &named[first..] {
        if !right.is_empty() {
            right.push(span("  ", DIM));
        }
        right.push(span(key, LABEL));
        right.push(span(&format!(" {does}"), DIM));
    }
    Line::Text {
        left: Vec::new(),
        right,
    }
}

/// `menu`'s panel in `shape` with `fits` of its list's rows, and what each
/// of its lines is for the pointer.
fn panel(menu: &Menu, shape: Shape, fits: usize) -> (Panel, Vec<Part>) {
    let list = menu.list();
    let mut panel = Panel::new(u16::try_from(shape.columns).unwrap_or(u16::MAX));
    let mut parts = Vec::new();
    let (line, part) = strip(menu, shape.columns);
    panel.lines.push(line);
    parts.push(part);
    panel.lines.push(search(menu, &list, fits));
    parts.push(Part::Search);
    let mut shown = false;
    if let Some((title, top)) = list_title(menu, &list) {
        panel.heading(&title);
        parts.push(Part::Other);
        shown = top;
    }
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
    panel.lines.push(keys(menu, shape.columns));
    parts.push(Part::Other);
    panel.foot();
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
            Part::Strip(pieces) => {
                layout.strip = Some([left, top, right, bottom]);
                for &(spot, from, to) in pieces {
                    let rect = [left + px(from), top, left + px(to), bottom];
                    match spot {
                        Spot::Tab(page) => layout.tabs.push((page, rect)),
                        Spot::Turn(back) => layout.turns.push((back, rect)),
                        _ => {}
                    }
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
        window, wrapped,
    };
    use crate::output::overlay::menu::state::{Menu, Spot};
    use crate::output::overlay::menu::{Applies, Outcome, Page, Press, Row};
    use crate::output::overlay::paint::{Look, Picture};
    use crate::output::overlay::panel::{
        CRIMSON, DIM, EDGE, GOLD, LABEL, Line, SAND, STRIP, Span, TRACK, TabKind, VALUE, span,
    };

    /// Room for any width.
    const WIDE: usize = 1_000;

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
                "NVIDIA GeForce RTX 5070 Laptop GPU · 8 GB of GDDR7 VRAM",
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
    /// a hash; a row of tabs with each key cap in square brackets and the
    /// open tab in angle brackets.
    fn read(line: &Line) -> (String, String) {
        match line {
            Line::Text { left, right } => (text(left), text(right)),
            Line::Foot { left, credit } => (text(left), text(credit)),
            Line::Heading(title) => (format!("# {title}"), String::new()),
            Line::Tabs(tabs) => {
                let pieces: Vec<String> = tabs
                    .iter()
                    .map(|tab| match tab.kind {
                        TabKind::Cap => format!("[{}]", tab.span.text),
                        TabKind::Open => format!("<{}>", tab.span.text),
                        TabKind::Shut | TabKind::Mark => tab.span.text.clone(),
                    })
                    .collect();
                (pieces.join(" "), String::new())
            }
            Line::Strip { .. } | Line::Bar(_) | Line::Meter { .. } => {
                (String::from("?"), String::new())
            }
        }
    }

    /// The lines of `menu`'s panel in its shape with `fits` rows, read.
    fn shown(menu: &Menu, fits: usize) -> Vec<(String, String)> {
        let (panel, _) = panel(menu, shape(menu, WIDE), fits);
        panel.lines.iter().map(read).collect()
    }

    /// The colour of the span of `line` whose text is `piece`.
    fn colour_of(line: &Line, piece: &str) -> Option<[u8; 3]> {
        match line {
            Line::Text { left, right } => left
                .iter()
                .chain(right)
                .find(|span| span.text == piece)
                .map(|span| span.colour),
            Line::Foot { left, credit } => left
                .iter()
                .chain(credit)
                .find(|span| span.text == piece)
                .map(|span| span.colour),
            Line::Tabs(tabs) => tabs
                .iter()
                .find(|tab| tab.span.text == piece)
                .map(|tab| tab.span.colour),
            _ => None,
        }
    }

    /// The when column's text for `word`.
    fn column(word: &str) -> String {
        format!("  {word:<10}")
    }

    /// The keys a keyboard's line of keys names.
    const KEYS: &str = "UP DOWN CHOOSE  LEFT RIGHT CHANGE  / SEARCH  ESC CLOSE";

    /// Where Ravana is made, as the foot credits it.
    const CREDIT: &str = "MADE WITH ♥ IN SRI LANKA";

    /// The letters the menu keeps for its keys and its foot: the keyboard's
    /// keys, the widest line of keys, which Ravana's name on the foot's
    /// line never passes.
    fn foot() -> usize {
        KEYS.len().max(ravana_core::panel::BRAND.chars().count())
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

    /// The menu is a panel of the panels' kind: the pages in tabs between
    /// the key caps that turn them, the open one joined to the page and
    /// gold, the others dim; the key that opens the search; the page's
    /// rows with no
    /// title repeating its name, the chosen one marked and its value gold
    /// between arrows, every value before a column of when its change takes
    /// hold in the quiet colour; under a rule what the chosen row does with
    /// the note's parts those words do not hold; after a line's room the
    /// keys at the right; and at the foot Ravana's name with where it is
    /// made at the right, the heart crimson.
    #[test]
    fn lays_out_a_page() {
        let menu = menu(10);
        let shape = shape(&menu, WIDE);
        let (panel, parts) = panel(&menu, shape, 10);
        assert_eq!(parts.len(), panel.lines.len());
        let lines: Vec<(String, String)> = panel.lines.iter().map(read).collect();
        let expected = [
            ("[Q] <Display> Game About [E]", String::new()),
            ("PRESS / TO SEARCH EVERY PAGE", String::new()),
            (
                "» Display",
                format!("< Fullscreen >{}", column("NEXT START")),
            ),
            ("  Output", format!("Auto{}", column("FIXED"))),
            ("  Frame rate", format!("30{}", column("LIVE"))),
            ("# ", String::new()),
            (
                "Fullscreen sends frames straight to the display, so a laptop's panel",
                String::new(),
            ),
            ("can switch to the graphics card.", String::new()),
            ("240 Hz", String::new()),
            ("", String::new()),
            ("", String::from(KEYS)),
            (ravana_core::panel::BRAND, String::from(CREDIT)),
        ];
        assert_eq!(lines.len(), expected.len());
        for (at, (left, right)) in expected.iter().enumerate() {
            assert_eq!(lines[at], ((*left).to_owned(), right.clone()), "line {at}");
        }
        assert_eq!(colour_of(&panel.lines[0], "Display"), Some(GOLD));
        assert_eq!(colour_of(&panel.lines[0], "Game"), Some(DIM));
        assert_eq!(colour_of(&panel.lines[0], "Q"), Some(LABEL));
        assert_eq!(colour_of(&panel.lines[2], "Display"), Some(VALUE));
        assert_eq!(colour_of(&panel.lines[2], "< "), Some(GOLD));
        assert_eq!(colour_of(&panel.lines[2], "Fullscreen"), Some(GOLD));
        assert_eq!(colour_of(&panel.lines[3], "Output"), Some(LABEL));
        assert_eq!(colour_of(&panel.lines[3], "Auto"), Some(VALUE));
        assert_eq!(colour_of(&panel.lines[3], &column("FIXED")), Some(DIM));
        assert_eq!(colour_of(&panel.lines[6], &lines[6].0), Some(LABEL));
        assert_eq!(colour_of(&panel.lines[8], "240 Hz"), Some(DIM));
        assert_eq!(
            colour_of(&panel.lines[11], ravana_core::panel::BRAND),
            Some(SAND)
        );
        assert_eq!(colour_of(&panel.lines[11], "♥"), Some(CRIMSON));
        assert_eq!(colour_of(&panel.lines[11], "MADE WITH "), Some(DIM));
    }

    /// The menu keeps one width from page to page: as wide as the widest
    /// row chosen of any page, its tabs or its foot, a row never over the
    /// most and the whole never wider than the output has room for; its
    /// words are as many lines as the longest of the shown rows' need,
    /// never under the least; a page of groups is titled.
    #[test]
    fn keeps_its_shape() {
        let mut menu = menu(10);
        assert_eq!(
            shape(&menu, WIDE),
            Shape {
                columns: 2 + 13 + 1 + 55,
                words: 3,
                titled: false
            }
        );
        assert_eq!(shape(&menu, 40).columns, 40);
        menu.press(Press::NextPage, false, None, Instant::now());
        assert_eq!(
            (shape(&menu, WIDE).words, shape(&menu, WIDE).titled),
            (2, true)
        );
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
            shape(&menu, WIDE)
        };
        let long = "A setting with a name far longer than any the menu holds now";
        assert_eq!(page(long, "").columns, MOST_COLUMNS);
        assert_eq!(page("Water", "").columns, foot());
        let fair = page("Texture distance, lone detailed models", "console");
        assert_eq!(
            fair,
            Shape {
                columns: 2 + 38 + 1 + 8 + 10 + 12,
                words: 2,
                titled: false
            }
        );
    }

    /// Given less room than it wants, the menu keeps within it: rows and
    /// a value too long for it cut, the tabs scrolled, and the first keys
    /// gone where they do not all fit; the foot keeps Ravana's name.
    #[test]
    fn keeps_within_its_room() {
        let letters = blocks((10, 20));
        let look = Look::of(&letters);
        let mut menu = menu(10);
        let narrow = shape(&menu, 50);
        let (panel, _) = panel(&menu, narrow, 10);
        assert_eq!(look.size(&panel).0, 2 * look.margin() + 500);
        let keys = read(&panel.lines[panel.lines.len() - 2]);
        assert_eq!(
            (keys.0.as_str(), keys.1.as_str()),
            ("", "LEFT RIGHT CHANGE  / SEARCH  ESC CLOSE")
        );
        let foot = read(panel.lines.last().unwrap());
        assert_eq!(
            (foot.0.as_str(), foot.1.as_str()),
            (ravana_core::panel::BRAND, CREDIT)
        );
        for _ in 0..2 {
            menu.press(Press::NextPage, false, None, Instant::now());
        }
        let (panel, _) = super::panel(&menu, narrow, 10);
        assert_eq!(
            look.size(&panel).0,
            2 * look.margin() + 500,
            "a long value cut"
        );
        let tight = shape(&menu, 20);
        let (panel, _) = super::panel(&menu, tight, 10);
        let keys = read(&panel.lines[panel.lines.len() - 2]);
        assert_eq!(
            (keys.0.as_str(), keys.1.as_str()),
            ("", "/ SEARCH  ESC CLOSE")
        );
        let foot = read(panel.lines.last().unwrap());
        assert_eq!(foot.0, ravana_core::panel::BRAND);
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
    /// than fits; a search opens no tab and has no title, its open line
    /// showing what is typed and a cursor and its shut one what it found,
    /// tells each row's group and how many rows hold it, or that none does.
    #[test]
    fn titles_groups_and_searches() {
        let mut menu = menu(3);
        let now = Instant::now();
        menu.press(Press::NextPage, false, None, now);
        let lines = shown(&menu, 3);
        assert_eq!(lines[0].0, "[Q] Display <Game> About [E]");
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
        menu.press(Press::Search, false, None, now);
        for letter in "sha".chars() {
            menu.press(Press::Letter(letter), false, None, now);
        }
        let lines = shown(&menu, 3);
        assert_eq!(lines[0].0, "[Q] Display Game About [E]");
        assert_eq!(
            lines[1],
            (String::from("SEARCH sha_"), String::from("2 FOUND"))
        );
        assert_eq!(lines[2].0, "» Sun shadows  Shadows");
        assert_eq!(lines[3].0, "  Local shadows  Shadows");
        menu.press(Press::Accept, false, None, now);
        assert_eq!(shown(&menu, 3)[1].0, "SEARCH sha");
        menu.press(Press::Search, false, None, now);
        menu.press(Press::Letter('z'), false, None, now);
        let lines = shown(&menu, 3);
        assert_eq!(lines[2].0, "NOTHING ON ANY PAGE HOLDS THAT");
        assert_eq!(lines[3].0, "# ");
    }

    /// Tabs that do not all fit scroll to keep the open one in view, the
    /// most that fit shown with a mark at each cut end, the earliest such;
    /// all of them when they fit.
    #[test]
    fn scrolls_the_tabs() {
        let titles = [
            "Display",
            "Graphics",
            "Lighting",
            "Performance",
            "Game",
            "Stats",
            "About",
        ];
        let pages: Vec<(Page, usize)> = titles
            .iter()
            .map(|title| {
                let page = Page {
                    title: (*title).to_owned(),
                    rows: vec![row("Setting", "On", Applies::NextStart)],
                };
                (page, 0)
            })
            .collect();
        let mut menu = Menu::default();
        menu.set_pages(pages);
        menu.fit(5);
        let tabs = |menu: &Menu| {
            let (panel, _) = panel(menu, shape(menu, 40), 5);
            read(&panel.lines[0]).0
        };
        assert_eq!(tabs(&menu), "[Q] <Display> Graphics Lighting » [E]");
        for _ in 0..4 {
            menu.press(Press::Letter('e'), false, None, Instant::now());
        }
        assert_eq!(tabs(&menu), "[Q] « Performance <Game> Stats » [E]");
        assert_eq!(window(&[9, 10, 10, 13, 6, 7, 7], 6, 32), Some((4, 6)));
        assert_eq!(window(&[9, 10], 1, 32), Some((0, 1)));
        assert_eq!(window(&[], 0, 32), None);
    }

    /// The line a change leaves takes the note's place in its colour, gold
    /// or crimson, what the row does cut short where both need more than
    /// the words' lines; the pad's key caps and keys show while a pad is
    /// used.
    #[test]
    fn tells_what_a_change_did() {
        let mut menu = menu(10);
        let now = Instant::now();
        menu.done(
            Outcome::Changed(String::from(
                "Display: Fullscreen, from the next start. Saved to ravana.toml, which the launch screen reads too.",
            )),
            now,
        );
        let (panel, _) = panel(&menu, shape(&menu, WIDE), 10);
        let lines: Vec<(String, String)> = panel.lines.iter().map(read).collect();
        assert_eq!(
            lines[6].0,
            "Fullscreen sends frames straight to the display, so a laptop's panel..."
        );
        assert_eq!(
            lines[7].0,
            "Display: Fullscreen, from the next start. Saved to ravana.toml, which"
        );
        assert_eq!(lines[8].0, "the launch screen reads too.");
        assert_eq!(colour_of(&panel.lines[7], &lines[7].0), Some(GOLD));
        menu.press(Press::Down, true, None, now);
        menu.press(Press::Right, true, None, now);
        let (panel, _) = super::panel(&menu, shape(&menu, WIDE), 10);
        let lines: Vec<(String, String)> = panel.lines.iter().map(read).collect();
        assert_eq!(lines[0].0, "[LB] <Display> Game About [RB]");
        assert_eq!(lines[1].0, "PRESS Y TO SEARCH EVERY PAGE");
        assert_eq!(lines[6].0, "What Output does.");
        assert_eq!(lines[7].0, "Output is fixed: RAVANA_OUTPUT sets it.");
        assert_eq!(colour_of(&panel.lines[7], &lines[7].0), Some(CRIMSON));
        assert_eq!(lines[9].0, "");
        assert_eq!(
            lines[10].1,
            "UP DOWN CHOOSE  LEFT RIGHT CHANGE  Y SEARCH  B CLOSE"
        );
    }

    /// As many rows show as fit the output under the tabs and the menu's
    /// other lines, a group's title among them when there is one, never
    /// fewer than the least nor more than the most.
    #[test]
    fn fits_rows_to_the_output() {
        let letters = blocks((10, 20));
        let look = Look::of(&letters);
        let mut shape = Shape {
            columns: 60,
            words: 3,
            titled: false,
        };
        let lines = (700 - 2 * 16 - look.frame() - look.tabs()) / look.line();
        let lines = usize::try_from(lines).unwrap();
        assert_eq!(rows_fit(&look, 700, 16, shape), lines - 8);
        shape.titled = true;
        assert_eq!(rows_fit(&look, 700, 16, shape), lines - 9);
        assert_eq!(rows_fit(&look, 100, 16, shape), LEAST_ROWS);
        assert_eq!(rows_fit(&look, 4_000, 16, shape), MOST_ROWS);
    }

    /// Drawn, the menu is an opaque panel with the panels' strip along its
    /// top; the open tab is framed and filled over the rule, which runs
    /// under the other tabs; the pointer finds a tab, a key cap, the rest
    /// of the row of tabs, a row, the chosen row's arrows, the search, the
    /// rest of the panel and nothing outside it; a tab the pointer is over
    /// is drawn in the labels' colour.
    #[test]
    fn draws_and_finds_what_lies_where() {
        let letters = blocks((10, 20));
        let look = Look::of(&letters);
        let mut menu = menu(10);
        let shape = shape(&menu, WIDE);
        let mut picture = Picture::default();
        let layout = draw(&menu, (shape, 10), &letters, &look, &mut picture);
        assert_eq!(picture.width, 2 * look.margin() + 710);
        assert!(picture.alpha.is_empty(), "opaque, as the panels are");
        assert_eq!(picture.pixels[0], STRIP[0]);
        let width = picture.width;
        let pixel = |picture: &Picture, x: u32, y: u32| {
            picture.pixels[usize::try_from(y * width + x).unwrap()]
        };
        assert_eq!(
            (layout.tabs.len(), layout.turns.len(), layout.rows.len()),
            (3, 2, 3)
        );
        let open = layout.tabs[0].1;
        let rule = open[3] - 4;
        assert_eq!(
            pixel(&picture, open[0], open[1] + 10),
            EDGE,
            "the open tab's side"
        );
        assert_eq!(
            pixel(&picture, open[0] + 5, open[1] + 10),
            TRACK,
            "its fill"
        );
        assert_eq!(
            pixel(&picture, open[0] + 11, open[1] + 10),
            GOLD,
            "its name"
        );
        assert_eq!(
            pixel(&picture, open[0] + 5, rule),
            TRACK,
            "no rule under it"
        );
        let shut = layout.tabs[1].1;
        assert_eq!(
            pixel(&picture, shut[0] + 5, rule),
            EDGE,
            "the rule under a shut tab"
        );
        let middle = |rect: [u32; 4]| {
            (
                u32::midpoint(rect[0], rect[2]),
                u32::midpoint(rect[1], rect[3]),
            )
        };
        assert_eq!(layout.spot(middle(layout.tabs[2].1)), Some(Spot::Tab(2)));
        assert_eq!(
            layout.spot(middle(layout.turns[0].1)),
            Some(Spot::Turn(true))
        );
        assert_eq!(
            layout.spot(middle(layout.turns[1].1)),
            Some(Spot::Turn(false))
        );
        assert_eq!(layout.spot((400, open[1] + 10)), Some(Spot::Strip));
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
        let about = layout.tabs[2].1;
        assert_eq!(pixel(&picture, about[0] + 11, about[1] + 10), LABEL);
    }
}
