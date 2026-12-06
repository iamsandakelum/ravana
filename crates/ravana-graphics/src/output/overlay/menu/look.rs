//! How the menu looks: a translucent warm sheet in the middle of the
//! picture, its corners round, a gold hairline along its edge and a soft
//! shadow under it; Ravana's name and the menu's over a strip of gold,
//! ember and maroon, the search at the right; the pages down the left, the
//! chosen one lit with a gold mark; the rows beside them, each a name, a
//! value and a badge saying when a change takes hold, the chosen row lit,
//! arrows round its value, a long page's groups under gold headings with a
//! rule running on from them; and at the foot what the chosen row does, its
//! note or the line the last change left, and the keys, a pad's while a
//! pad is in use. Its measures are given for a display at 125 per cent and
//! follow the display's scale and the panels' size, as text there does,
//! smaller when the menu would not fit; its letters and its sheet's ground
//! are drawn once a size and kept.

use ravana_core::overlay::PanelSize;
use ravana_sys::font::{Cut, Glyphs, glyphs};

use super::super::paint::Picture;
use super::super::panel::{
    CRIMSON, DIM, EDGE, EMBER, GOLD, GROUND, LABEL, SAND, STRIP, TRACK, VALUE,
};
use super::super::sheets::Output;
use super::brush::{self, Rect, Sheet};
use super::state::{Menu, Spot};
use super::{Applies, Outcome};

/// The dots per inch the measures below are given for: 120, a display at
/// 125 per cent, where the rows' text is some eleven points.
const DESIGN_DPI: u32 = 120;

/// The least the measures are made, in thousandths of the design's, so the
/// letters stay readable.
const LEAST_MILLI: u32 = 500;

/// The sheet's width and height.
const SIZE: (u32, u32) = (1_120, 760);

/// The room round the sheet for its shadow.
const ROOM: u32 = 20;

/// The least room between the menu and the output's edges.
const CLEAR: u32 = 12;

/// The sheet's corners' radius.
const RADIUS: u32 = 18;

/// How far the shadow falls below the sheet.
const FALL: u32 = 6;

/// The room inside the sheet's edges.
const PAD: u32 = 28;

/// The title's band's height.
const TITLE: u32 = 78;

/// The strip's height.
const STRIP_HIGH: u32 = 3;

/// The room under the strip.
const UNDER_STRIP: u32 = 18;

/// The pages' column's width.
const TABS: u32 = 272;

/// A page's tab's height, the gap under it included.
const TAB: u32 = 50;

/// A row's height, the gap under it included.
const ROW: u32 = 54;

/// The gap under a tab or a row.
const GAP: u32 = 6;

/// The foot's height.
const FOOT: u32 = 150;

/// A badge's width and height.
const BADGE: (u32, u32) = (144, 30);

/// The search's width and height.
const SEARCH: (u32, u32) = (360, 46);

/// The title's letters' cell height.
const BIG: u32 = 34;

/// The rows' letters' cell height.
const TEXT: u32 = 25;

/// The foot's letters' cell height.
const SMALL: u32 = 22;

/// The badges' and keys' letters' cell height.
const TINY: u32 = 19;

/// The rounding of tabs, rows and the scroll bar.
const ROUND: u32 = 10;

/// The width of the gold mark of the chosen tab and row.
const MARK: u32 = 4;

/// The sheet's ground, hairline and shadow.
const LAID: Sheet = Sheet {
    ground: GROUND,
    cover: 0.9,
    line: GOLD,
    line_cover: 0.28,
    shadow: 0.42,
};

/// The cover of what the pointer is over.
const HOVER_COVER: f32 = 0.5;

/// The cover of a badge's ground.
const BADGE_COVER: f32 = 0.16;

/// The keys' line on a keyboard: each key and what it does.
const KEYBOARD_KEYS: [(&str, &str); 5] = [
    ("↑ ↓", "Choose"),
    ("◄ ►", "Change"),
    ("Tab", "Page"),
    ("Type", "to search"),
    ("Esc", "Close"),
];

/// The keys' line on a pad.
const PAD_KEYS: [(&str, &str); 5] = [
    ("↑ ↓", "Choose"),
    ("◄ ►", "Change"),
    ("LB RB", "Page"),
    ("A", "Change"),
    ("B", "Close"),
];

/// `value` of the design's pixels at `milli` thousandths of the design's
/// size.
const fn px(value: u32, milli: u32) -> u32 {
    (value * milli + 500) / 1_000
}

/// The thousandths of the design's size the menu is drawn at on `output`
/// for a display at `dpi` dots per inch and panels of `size`: the
/// display's scale, smaller when the menu would not fit, never below
/// [`LEAST_MILLI`].
fn scale(output: Output, dpi: u32, size: PanelSize) -> u32 {
    let wanted = dpi * 1_000 / DESIGN_DPI * size.twentieths() / 20;
    let fit = |have: u32, need: u32| have.saturating_sub(2 * CLEAR) * 1_000 / need;
    wanted
        .min(fit(output.width, SIZE.0 + 2 * ROOM))
        .min(fit(output.height, SIZE.1 + 2 * ROOM))
        .max(LEAST_MILLI)
}

/// Friendly letters at one size and where their capitals sit.
#[derive(Debug)]
struct Face {
    /// The letters.
    glyphs: Glyphs,
    /// The rows of a cell an H's ink takes.
    caps: (u32, u32),
}

impl Face {
    /// The letters of `cut` at a cell `height` pixels high; none when
    /// Windows draws none.
    fn new(height: u32, cut: Cut) -> Option<Self> {
        let glyphs = glyphs(height, cut)?;
        let caps = brush::capitals(&glyphs);
        Some(Self { glyphs, caps })
    }

    /// Where a cell's top goes for the capitals to sit in the middle of
    /// the band from `top`, `height` high.
    const fn set_in(&self, top: u32, height: u32) -> u32 {
        brush::set_in(self.caps, top, height)
    }

    /// The width of `text`.
    fn width(&self, text: &str) -> u32 {
        self.glyphs.width(text)
    }
}

/// The menu's letters at one size.
#[derive(Debug)]
struct Letters {
    /// The title's, semibold.
    big: Face,
    /// The rows', semibold.
    text: Face,
    /// The foot's, regular.
    small: Face,
    /// The foot's, semibold.
    small_bold: Face,
    /// The badges', semibold.
    tiny: Face,
    /// The keys', regular.
    tiny_light: Face,
}

/// Where a row's value goes: its text, the row's place in the list, where
/// the row's name ends, the value's right edge, the row's top and bottom,
/// the top of its letters' cells, and whether the row is chosen and its
/// value can change.
#[derive(Debug, Clone, Copy)]
struct Value<'a> {
    /// The value's text.
    text: &'a str,
    /// The quiet word before it; empty for none.
    mark: &'a str,
    /// The row's place in the list.
    index: usize,
    /// Where the row's name ends.
    from: u32,
    /// The value's right edge.
    right: u32,
    /// The row's top and bottom.
    band: (u32, u32),
    /// The top of its letters' cells.
    top: u32,
    /// Whether the row is chosen.
    chosen: bool,
    /// Whether arrows go on either side of it.
    arrows: bool,
}

/// What lies where on the menu as last drawn, in the picture's pixels.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(in super::super) struct Layout {
    /// The sheet.
    sheet: Rect,
    /// The pages' tabs, in order.
    tabs: Vec<Rect>,
    /// The rows shown, each with its place in the list.
    rows: Vec<(usize, Rect)>,
    /// The chosen row's arrows, before and after its value, with its place
    /// in the list.
    arrows: Option<(usize, Rect, Rect)>,
    /// The search.
    search: Rect,
}

/// Whether `point` lies in `rect`.
const fn inside(point: (u32, u32), rect: Rect) -> bool {
    point.0 >= rect[0] && point.0 < rect[2] && point.1 >= rect[1] && point.1 < rect[3]
}

impl Layout {
    /// What lies at `point` of the picture.
    pub(in super::super) fn spot(&self, point: (u32, u32)) -> Option<Spot> {
        if let Some((place, before, after)) = self.arrows {
            if inside(point, before) {
                return Some(Spot::Arrow(place, true));
            }
            if inside(point, after) {
                return Some(Spot::Arrow(place, false));
            }
        }
        if let Some(&(place, _)) = self.rows.iter().find(|(_, rect)| inside(point, *rect)) {
            return Some(Spot::Row(place));
        }
        if let Some(page) = self.tabs.iter().position(|rect| inside(point, *rect)) {
            return Some(Spot::Tab(page));
        }
        if inside(point, self.search) {
            return Some(Spot::Search);
        }
        inside(point, self.sheet).then_some(Spot::Sheet)
    }
}

/// The menu's look at one size: the thousandths of the design's size it
/// is drawn at, its letters and its sheet's ground.
#[derive(Debug)]
pub(in super::super) struct Look {
    /// The thousandths of the design's size it is drawn at.
    milli: u32,
    /// The letters.
    letters: Letters,
    /// The sheet with its shadow and nothing on it.
    ground: Picture,
}

impl Look {
    /// The look for `output` on a display at `dpi` dots per inch, for
    /// panels of `size`; none when Windows draws no letters.
    pub(in super::super) fn new(output: Output, dpi: u32, size: PanelSize) -> Option<Self> {
        let milli = scale(output, dpi, size);
        let face = |height: u32, cut: Cut| Face::new(px(height, milli).max(8), cut);
        let letters = Letters {
            big: face(BIG, Cut::Semibold)?,
            text: face(TEXT, Cut::Semibold)?,
            small: face(SMALL, Cut::Regular)?,
            small_bold: face(SMALL, Cut::Semibold)?,
            tiny: face(TINY, Cut::Semibold)?,
            tiny_light: face(TINY, Cut::Regular)?,
        };
        let mut ground = Picture::default();
        let room = px(ROOM, milli);
        let (width, height) = (px(SIZE.0, milli), px(SIZE.1, milli));
        brush::clear(&mut ground, (width + 2 * room, height + 2 * room));
        brush::sheet(
            &mut ground,
            [room, room, room + width, room + height],
            brush::float(px(RADIUS, milli)),
            (brush::float(px(FALL, milli)), brush::float(room)),
            LAID,
        );
        Some(Self {
            milli,
            letters,
            ground,
        })
    }

    /// Whether it is the look for `output` on a display at `dpi` dots per
    /// inch, for panels of `size`.
    pub(in super::super) fn fits(&self, output: Output, dpi: u32, size: PanelSize) -> bool {
        scale(output, dpi, size) == self.milli
    }

    /// `value` of the design's pixels at its size.
    const fn px(&self, value: u32) -> u32 {
        px(value, self.milli)
    }

    /// The sheet's place in the picture.
    const fn sheet(&self) -> Rect {
        let room = self.px(ROOM);
        [room, room, room + self.px(SIZE.0), room + self.px(SIZE.1)]
    }

    /// The top of the pages and rows, and the top of the foot.
    const fn body(&self) -> (u32, u32) {
        let sheet = self.sheet();
        (
            sheet[1] + self.px(TITLE) + self.px(STRIP_HIGH) + self.px(UNDER_STRIP),
            sheet[3] - self.px(FOOT),
        )
    }

    /// How many rows the list shows at once.
    pub(in super::super) fn rows_fit(&self) -> usize {
        let (top, foot) = self.body();
        usize::try_from(foot.saturating_sub(top) / self.px(ROW).max(1))
            .unwrap_or(1)
            .max(1)
    }

    /// Draws `menu` into `picture`; what lies where.
    pub(in super::super) fn paint(&self, menu: &Menu, picture: &mut Picture) -> Layout {
        picture.width = self.ground.width;
        picture.height = self.ground.height;
        picture.pixels.clone_from(&self.ground.pixels);
        picture.alpha.clone_from(&self.ground.alpha);
        let mut layout = Layout {
            sheet: self.sheet(),
            ..Layout::default()
        };
        self.title(menu, picture, &mut layout);
        self.tabs(menu, picture, &mut layout);
        self.list(menu, picture, &mut layout);
        self.foot(menu, picture);
        layout
    }

    /// The title's band: Ravana's name and the menu's, the search at the
    /// right and the strip under them.
    fn title(&self, menu: &Menu, picture: &mut Picture, layout: &mut Layout) {
        let sheet = self.sheet();
        let letters = &self.letters;
        let band = self.px(TITLE);
        let left = sheet[0] + self.px(PAD);
        let top = letters.big.set_in(sheet[1], band);
        let end = brush::text(
            picture,
            &letters.big.glyphs,
            "RAVANA",
            (left, top),
            GOLD,
            sheet[2],
        );
        brush::text(
            picture,
            &letters.big.glyphs,
            "Settings",
            (end + self.px(14), top),
            VALUE,
            sheet[2],
        );
        let (wide, high) = (self.px(SEARCH.0), self.px(SEARCH.1));
        let right = sheet[2] - self.px(PAD);
        let search_top = sheet[1] + band.saturating_sub(high) / 2;
        let search = [right - wide, search_top, right, search_top + high];
        layout.search = search;
        let round = brush::float(high / 2);
        brush::fill(picture, search, round, TRACK, 1.0);
        let (line, line_cover) = match (menu.searching(), menu.hover()) {
            (Some(_), _) => (GOLD, 0.7),
            (None, Some(Spot::Search)) => (LABEL, 0.5),
            (None, _) => (EDGE, 1.0),
        };
        brush::ring(picture, search, round, line, line_cover);
        let inner = search[0] + self.px(20);
        let limit = search[2] - self.px(20);
        if let Some(typed) = menu.searching() {
            let face = &letters.small_bold;
            let at = face.set_in(search[1], high);
            let shown = brush::fitted(&face.glyphs, typed, limit - inner);
            let end = brush::text(picture, &face.glyphs, &shown, (inner, at), VALUE, limit);
            let caret = [
                end + self.px(2),
                at + face.caps.0,
                end + self.px(2) + self.px(2).max(1),
                at + face.caps.1,
            ];
            brush::fill(picture, caret, 0.0, GOLD, 1.0);
        } else {
            let face = &letters.small;
            let at = face.set_in(search[1], high);
            brush::text(
                picture,
                &face.glyphs,
                "Type to search",
                (inner, at),
                DIM,
                limit,
            );
        }
        let strip_top = sheet[1] + band;
        brush::strip(
            picture,
            [
                left,
                strip_top,
                right,
                strip_top + self.px(STRIP_HIGH).max(2),
            ],
            STRIP,
        );
    }

    /// The pages' tabs down the left, the chosen one lit, and the line
    /// between them and the rows.
    fn tabs(&self, menu: &Menu, picture: &mut Picture, layout: &mut Layout) {
        let sheet = self.sheet();
        let (top, foot) = self.body();
        let face = &self.letters.text;
        let left = sheet[0] + self.px(16);
        let right = left + self.px(TABS);
        let (tall, gap) = (self.px(TAB), self.px(GAP));
        let round = brush::float(self.px(ROUND));
        let searching = menu.searching().is_some();
        for (index, (page, _)) in menu.pages().iter().enumerate() {
            let at = top
                + u32::try_from(index)
                    .unwrap_or(u32::MAX)
                    .saturating_mul(tall);
            if at + tall > foot {
                break;
            }
            let rect = [left, at, right, at + tall - gap];
            let chosen = !searching && index == menu.page();
            if chosen {
                brush::fill(picture, rect, round, TRACK, 1.0);
                self.mark(picture, rect);
            } else if menu.hover() == Some(Spot::Tab(index)) {
                brush::fill(picture, rect, round, TRACK, HOVER_COVER);
            }
            let colour = match (chosen, searching) {
                (true, _) => VALUE,
                (false, false) => LABEL,
                (false, true) => DIM,
            };
            let x = rect[0] + self.px(22);
            let limit = rect[2] - self.px(10);
            let title = brush::fitted(&face.glyphs, &page.title, limit - x);
            let y = face.set_in(rect[1], tall - gap);
            brush::text(picture, &face.glyphs, &title, (x, y), colour, limit);
            layout.tabs.push(rect);
        }
        let line = right + self.px(14);
        brush::fill(
            picture,
            [
                line,
                top,
                line + self.px(1).max(1),
                foot.saturating_sub(self.px(14)),
            ],
            0.0,
            EDGE,
            1.0,
        );
    }

    /// A group's `title` in gold at the rows' size over `rect`, a thin rule
    /// running on from it to the right, level with its capitals' middle.
    fn heading(&self, picture: &mut Picture, title: &str, rect: Rect) {
        let face = &self.letters.text;
        let x = rect[0] + self.px(22);
        let y = face.set_in(rect[1], rect[3] - rect[1]);
        let end = brush::text(picture, &face.glyphs, title, (x, y), GOLD, rect[2]);
        let level = y + u32::midpoint(face.caps.0, face.caps.1);
        let from = end + self.px(16);
        let to = rect[2].saturating_sub(self.px(14));
        if from < to {
            brush::fill(
                picture,
                [from, level, to, level + self.px(1).max(1)],
                0.0,
                EDGE,
                1.0,
            );
        }
    }

    /// The gold mark at the left of a lit `rect`.
    fn mark(&self, picture: &mut Picture, rect: Rect) {
        let inset = self.px(10);
        brush::fill(
            picture,
            [
                rect[0],
                rect[1] + inset,
                rect[0] + self.px(MARK).max(2),
                rect[3].saturating_sub(inset),
            ],
            brush::float(self.px(2)),
            GOLD,
            1.0,
        );
    }

    /// The list's rows beside the tabs, the chosen one lit with arrows
    /// round its value, and a scroll bar when they do not all show.
    fn list(&self, menu: &Menu, picture: &mut Picture, layout: &mut Layout) {
        let sheet = self.sheet();
        let (top, _) = self.body();
        let left = sheet[0] + self.px(16) + self.px(TABS) + self.px(32);
        let right = sheet[2] - self.px(PAD);
        let list = menu.list();
        let fits = self.rows_fit();
        let (tall, gap) = (self.px(ROW), self.px(GAP));
        if list.is_empty() {
            let words = menu.searching().map_or_else(
                || String::from("Nothing on this page yet"),
                |typed| format!("Nothing matches \"{typed}\""),
            );
            let face = &self.letters.text;
            let y = face.set_in(top, tall - gap);
            brush::text(
                picture,
                &face.glyphs,
                &words,
                (left + self.px(20), y),
                DIM,
                right,
            );
            return;
        }
        let scrolls = list.len() > fits;
        let rows_right = if scrolls { right - self.px(16) } else { right };
        for (shown, (index, place)) in list
            .iter()
            .enumerate()
            .skip(menu.top())
            .take(fits)
            .enumerate()
        {
            let at = top + u32::try_from(shown).unwrap_or(0) * tall;
            let rect = [left, at, rows_right, at + tall - gap];
            if let Some(row) = menu.row(*place).filter(|row| row.applies.heading()) {
                self.heading(picture, &row.label, rect);
                continue;
            }
            self.row(menu, picture, layout, (index, *place), rect);
            layout.rows.push((index, rect));
        }
        if scrolls {
            let rail = [
                right - self.px(6),
                top,
                right - self.px(2),
                top + u32::try_from(fits).unwrap_or(1) * tall - gap,
            ];
            let round = brush::float(self.px(2));
            brush::fill(picture, rail, round, TRACK, 1.0);
            let height = rail[3] - rail[1];
            let count = u32::try_from(list.len()).unwrap_or(u32::MAX);
            let share = |part: usize| u32::try_from(part).unwrap_or(0) * height / count;
            let thumb_top = rail[1] + share(menu.top());
            let thumb = [
                rail[0],
                thumb_top,
                rail[2],
                (thumb_top + share(fits).max(self.px(12))).min(rail[3]),
            ];
            brush::fill(picture, thumb, round, SAND, 1.0);
        }
    }

    /// The row at `place` of the list, at `index` in it, in `rect`.
    fn row(
        &self,
        menu: &Menu,
        picture: &mut Picture,
        layout: &mut Layout,
        (index, place): (usize, (usize, usize)),
        rect: Rect,
    ) {
        let Some(row) = menu.row(place) else {
            return;
        };
        let letters = &self.letters;
        let face = &letters.text;
        let chosen = index == menu.cursor();
        let hovered =
            matches!(menu.hover(), Some(Spot::Row(at) | Spot::Arrow(at, _)) if at == index);
        let round = brush::float(self.px(ROUND));
        if chosen {
            brush::fill(picture, rect, round, TRACK, 1.0);
            self.mark(picture, rect);
        } else if hovered {
            brush::fill(picture, rect, round, TRACK, HOVER_COVER);
        }
        let height = rect[3] - rect[1];
        let y = face.set_in(rect[1], height);
        let x = rect[0] + self.px(22);
        let label_colour = if chosen { VALUE } else { LABEL };
        let mut label_end = brush::text(
            picture,
            &face.glyphs,
            &row.label,
            (x, y),
            label_colour,
            rect[2],
        );
        if menu.searching().is_some()
            && let Some((page, _)) = menu.pages().get(place.0)
        {
            let small = &letters.small;
            let at = small.set_in(rect[1], height);
            let under = menu.heading_of(place).unwrap_or(&page.title);
            label_end = brush::text(
                picture,
                &small.glyphs,
                under,
                (label_end + self.px(14), at),
                DIM,
                rect[2],
            );
        }
        let inner_right = rect[2] - self.px(14);
        let value_right = match self.badge(
            picture,
            &row.applies,
            [inner_right, rect[1], inner_right, rect[3]],
        ) {
            Some(left) => left - self.px(18),
            None => inner_right,
        };
        self.value(
            menu,
            picture,
            layout,
            &Value {
                text: &row.value,
                mark: &row.mark,
                index,
                from: label_end,
                right: value_right,
                band: (rect[1], rect[3]),
                top: y,
                chosen,
                arrows: chosen && row.applies.steps(),
            },
        );
    }

    /// The value of a row, as `value` places it: right-aligned before its
    /// badge, gold on the chosen row with arrows on either side of it when
    /// it can change, cut to fit after its row's name.
    fn value(&self, menu: &Menu, picture: &mut Picture, layout: &mut Layout, value: &Value<'_>) {
        let face = &self.letters.text;
        let pointer = face.width("◄") + self.px(12);
        let arrows_room = if value.arrows { 2 * pointer } else { 0 };
        let room = value
            .right
            .saturating_sub(value.from + self.px(28) + arrows_room);
        let shown = brush::fitted(&face.glyphs, value.text, room);
        let wide = face.width(&shown);
        let colour = if value.chosen { GOLD } else { VALUE };
        let after = value.right - face.width("►");
        let left = if value.arrows {
            after - self.px(12) - wide
        } else {
            value.right - wide
        };
        let end = value.right + 1;
        brush::text(
            picture,
            &face.glyphs,
            &shown,
            (left, value.top),
            colour,
            end,
        );
        let before = left.saturating_sub(pointer);
        self.quiet(picture, value, if value.arrows { before } else { left });
        if !value.arrows {
            return;
        }
        let lit = |back: bool| {
            if menu.hover() == Some(Spot::Arrow(value.index, back)) {
                VALUE
            } else {
                GOLD
            }
        };
        brush::text(
            picture,
            &face.glyphs,
            "◄",
            (before, value.top),
            lit(true),
            left,
        );
        brush::text(
            picture,
            &face.glyphs,
            "►",
            (after, value.top),
            lit(false),
            end,
        );
        let (top, bottom) = value.band;
        layout.arrows = Some((
            value.index,
            [before.saturating_sub(self.px(8)), top, left, bottom],
            [left + wide, top, value.right + self.px(8), bottom],
        ));
    }

    /// The quiet word of `value` in the dim colour, ending a little before
    /// `right`; left out where it would reach the row's name.
    fn quiet(&self, picture: &mut Picture, value: &Value<'_>, right: u32) {
        if value.mark.is_empty() {
            return;
        }
        let face = &self.letters.small;
        let end = right.saturating_sub(self.px(16));
        let Some(start) = end.checked_sub(face.width(value.mark)) else {
            return;
        };
        if start < value.from + self.px(20) {
            return;
        }
        let (top, bottom) = value.band;
        let y = face.set_in(top, bottom - top);
        brush::text(picture, &face.glyphs, value.mark, (start, y), DIM, end);
    }

    /// The badge saying when a change of a row that applies as `applies`
    /// takes hold, its right edge at `rect`'s right and in the middle of
    /// its height; its left edge, none for a fact.
    fn badge(&self, picture: &mut Picture, applies: &Applies, rect: Rect) -> Option<u32> {
        let (word, colour, filled) = match applies {
            Applies::Now => ("LIVE", GOLD, true),
            Applies::Reset => ("AT RESET", SAND, true),
            Applies::NextStart => ("NEXT START", DIM, false),
            Applies::Fixed(_) => ("FIXED", EMBER, true),
            Applies::NotYet => ("NOT YET", DIM, false),
            Applies::Fact | Applies::Heading => return None,
        };
        let (wide, high) = (self.px(BADGE.0), self.px(BADGE.1));
        let top = rect[1] + (rect[3] - rect[1]).saturating_sub(high) / 2;
        let badge = [rect[2] - wide, top, rect[2], top + high];
        let round = brush::float(high / 2);
        if filled {
            brush::fill(picture, badge, round, colour, BADGE_COVER);
        } else {
            brush::ring(picture, badge, round, colour, 0.8);
        }
        let face = &self.letters.tiny;
        let x = badge[0] + wide.saturating_sub(face.width(word)) / 2;
        let y = face.set_in(badge[1], high);
        brush::text(picture, &face.glyphs, word, (x, y), colour, badge[2]);
        Some(badge[0])
    }

    /// The foot: what the chosen row does, its note or the line the last
    /// change left, and the keys.
    fn foot(&self, menu: &Menu, picture: &mut Picture) {
        let sheet = self.sheet();
        let (_, foot) = self.body();
        let letters = &self.letters;
        let left = sheet[0] + self.px(PAD);
        let right = sheet[2] - self.px(PAD);
        brush::fill(
            picture,
            [left, foot, right, foot + self.px(1).max(1)],
            0.0,
            EDGE,
            1.0,
        );
        let pitch = letters.small.glyphs.cell.1 + self.px(4);
        let mut at = foot + self.px(16);
        let chosen = menu.chosen().map(|(_, row)| row);
        if let Some(row) = chosen {
            for line in brush::wrapped(&letters.small.glyphs, &row.about, right - left, 2) {
                brush::text(
                    picture,
                    &letters.small.glyphs,
                    &line,
                    (left, at),
                    LABEL,
                    right,
                );
                at += pitch;
            }
        }
        let (face, words, colour) = match menu.line() {
            Some(Outcome::Changed(words)) => (&letters.small_bold, words.as_str(), GOLD),
            Some(Outcome::Refused(words)) => (&letters.small_bold, words.as_str(), CRIMSON),
            Some(Outcome::Same) | None => (
                &letters.small,
                chosen.map_or("", |row| row.note.as_str()),
                DIM,
            ),
        };
        let shown = brush::fitted(&face.glyphs, words, right - left);
        brush::text(picture, &face.glyphs, &shown, (left, at), colour, right);
        let keys = if menu.by_pad() {
            PAD_KEYS
        } else {
            KEYBOARD_KEYS
        };
        let band = self.px(36);
        let top = letters
            .tiny_light
            .set_in(sheet[3] - self.px(14) - band, band);
        let mut x = left;
        for (key, does) in keys {
            x = brush::text(picture, &letters.tiny.glyphs, key, (x, top), SAND, right);
            x = brush::text(
                picture,
                &letters.tiny_light.glyphs,
                " ",
                (x, top),
                DIM,
                right,
            );
            x = brush::text(
                picture,
                &letters.tiny_light.glyphs,
                does,
                (x, top),
                DIM,
                right,
            );
            x += self.px(28);
        }
    }
}

#[cfg(test)]
mod tests {
    use ravana_core::overlay::PanelSize;

    use super::{LEAST_MILLI, Look, px, scale};
    use crate::output::overlay::menu::state::{Menu, Spot};
    use crate::output::overlay::menu::{Applies, Page, Press, Row};
    use crate::output::overlay::paint::Picture;
    use crate::output::overlay::sheets::Output;

    /// An output of `width` by `height`.
    const fn output(width: u32, height: u32) -> Output {
        Output {
            width,
            height,
            format: 87,
        }
    }

    /// The measures follow the display's scale and the panels' size, the
    /// design's at 125 per cent, smaller when the menu would not fit,
    /// never below the least.
    #[test]
    fn sizes_for_the_display() {
        let laptop = output(2_560, 1_600);
        assert_eq!(scale(laptop, 120, PanelSize::Medium), 1_000);
        assert_eq!(scale(laptop, 168, PanelSize::Medium), 1_400);
        assert_eq!(scale(laptop, 168, PanelSize::Large), 1_680);
        assert_eq!(scale(laptop, 168, PanelSize::Small), 1_190);
        assert_eq!(scale(output(1_920, 1_080), 144, PanelSize::Medium), 1_200);
        assert_eq!(scale(output(1_000, 1_600), 168, PanelSize::Medium), 841);
        assert_eq!(scale(output(320, 200), 96, PanelSize::Medium), LEAST_MILLI);
        assert_eq!(px(1_120, 1_000), 1_120);
        assert_eq!(px(1_120, 1_400), 1_568);
    }

    /// A menu of a settings page and a page of facts.
    fn menu() -> Menu {
        let row = |key: &str, label: &str, value: &str, applies: Applies| Row {
            key: key.to_owned(),
            label: label.to_owned(),
            value: value.to_owned(),
            note: String::from("A quiet note"),
            mark: String::new(),
            about: String::from("What the setting does, in a sentence or two."),
            applies,
        };
        let mut menu = Menu::default();
        menu.set_pages(vec![
            (
                Page {
                    title: String::from("Display"),
                    rows: vec![
                        row("rate", "Frame rate", "30", Applies::NextStart),
                        row("mode", "Display", "Fullscreen", Applies::Now),
                        row("size", "Output", "Auto", Applies::Reset),
                    ],
                },
                0,
            ),
            (
                Page {
                    title: String::from("About"),
                    rows: vec![row("card", "Graphics card", "RTX 5070", Applies::Fact)],
                },
                1,
            ),
        ]);
        menu
    }

    /// The menu draws as a covered picture of its sheet and shadow, its
    /// rows where its layout says, the chosen row's arrows on either side
    /// of its value, the pages' tabs down the left; what lies under the
    /// pointer is found from the layout.
    #[test]
    fn draws_the_menu() {
        let laptop = output(2_560, 1_600);
        let look = Look::new(laptop, 120, PanelSize::Medium).unwrap();
        assert!(look.fits(laptop, 120, PanelSize::Medium));
        assert!(!look.fits(laptop, 168, PanelSize::Medium));
        assert!(!look.fits(laptop, 120, PanelSize::Large));
        let mut menu = menu();
        menu.fit(look.rows_fit());
        let mut picture = Picture::default();
        let layout = look.paint(&menu, &mut picture);
        assert_eq!((picture.width, picture.height), (1_160, 800));
        assert_eq!(picture.alpha.len(), 1_160 * 800);
        assert_eq!(picture.alpha[0], 0, "the corner is clear");
        let middle = 400 * 1_160 + 580;
        assert!(picture.alpha[middle] >= 220, "the sheet is nearly opaque");
        assert_eq!(layout.tabs.len(), 2);
        assert_eq!(layout.rows.len(), 3);
        let (place, before, after) = layout.arrows.unwrap();
        assert_eq!(place, 0);
        assert!(before[2] <= after[0]);
        let in_row = |rect: [u32; 4]| {
            (
                u32::midpoint(rect[0], rect[2]) - 200,
                u32::midpoint(rect[1], rect[3]),
            )
        };
        assert_eq!(layout.spot(in_row(layout.rows[1].1)), Some(Spot::Row(1)));
        let tab = layout.tabs[1];
        assert_eq!(layout.spot((tab[0] + 4, tab[1] + 4)), Some(Spot::Tab(1)));
        assert_eq!(
            layout.spot((before[0] + 2, before[1] + 4)),
            Some(Spot::Arrow(0, true))
        );
        assert_eq!(
            layout.spot((after[2] - 2, after[1] + 4)),
            Some(Spot::Arrow(0, false))
        );
        assert_eq!(layout.spot((2, 2)), None);
        assert_eq!(layout.spot((30, 770)), Some(Spot::Sheet));
        let now = std::time::Instant::now();
        menu.press(Press::Letter('z'), false, None, now);
        let empty = look.paint(&menu, &mut picture);
        assert_eq!(empty.rows.len(), 0);
    }

    /// A row's quiet mark is drawn before its value, between the row's
    /// name and the value, and nowhere else.
    #[test]
    fn marks_a_value() {
        let laptop = output(2_560, 1_600);
        let look = Look::new(laptop, 120, PanelSize::Medium).unwrap();
        let plain = menu();
        let mut marked = menu();
        let mut pages = marked.pages().to_vec();
        pages[0].0.rows[1].mark = String::from("console");
        marked.set_pages(pages);
        let (mut before, mut after) = (Picture::default(), Picture::default());
        let layout = look.paint(&plain, &mut before);
        look.paint(&marked, &mut after);
        let rect = layout.rows[1].1;
        let width = usize::try_from(before.width).unwrap();
        let changed: Vec<(usize, usize)> = (0..before.pixels.len())
            .filter(|&at| before.pixels[at] != after.pixels[at])
            .map(|at| (at % width, at / width))
            .collect();
        assert_ne!(changed, Vec::new());
        let left = usize::try_from(rect[0]).unwrap() + 100;
        let right = usize::try_from(rect[2]).unwrap();
        let (top, bottom) = (
            usize::try_from(rect[1]).unwrap(),
            usize::try_from(rect[3]).unwrap(),
        );
        assert!(
            changed
                .iter()
                .all(|&(x, y)| x > left && x < right && y >= top && y < bottom),
            "only inside the row, after its name"
        );
    }

    /// A heading is drawn in gold across its row's band and is no row the
    /// pointer can land on; the rows under it are.
    #[test]
    fn draws_headings() {
        let laptop = output(2_560, 1_600);
        let look = Look::new(laptop, 120, PanelSize::Medium).unwrap();
        let row = |key: &str, applies: Applies| Row {
            key: key.to_owned(),
            label: key.to_owned(),
            value: String::from("High"),
            note: String::new(),
            mark: String::new(),
            about: String::new(),
            applies,
        };
        let mut menu = Menu::default();
        menu.set_pages(vec![(
            Page {
                title: String::from("Game"),
                rows: vec![
                    row("Shadows", Applies::Heading),
                    row("Sun shadows", Applies::NextStart),
                    row("Water", Applies::Heading),
                    row("Waves", Applies::NextStart),
                ],
            },
            0,
        )]);
        menu.fit(look.rows_fit());
        let mut picture = Picture::default();
        let layout = look.paint(&menu, &mut picture);
        let places: Vec<usize> = layout.rows.iter().map(|(place, _)| *place).collect();
        assert_eq!(places, [1, 3], "the headings are no rows");
        let first = layout.rows[0].1;
        let heading_band = (first[1] - (first[3] - first[1]) - 6, first[1]);
        let width = picture.width;
        let gold = (heading_band.0..heading_band.1).any(|y| {
            (first[0]..first[0] + 200).any(|x| {
                let [red, green, blue] = picture.pixels[usize::try_from(y * width + x).unwrap()];
                red > 200 && green > 140 && blue < 120
            })
        });
        assert!(gold, "the heading's gold title");
    }
}
